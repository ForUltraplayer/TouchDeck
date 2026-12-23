use crate::i18n::{detail, t, Text};
use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use tauri::AppHandle;
use windows::core::HSTRING;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const REPO_OWNER: &str = "ForUltraplayer";
const REPO_NAME: &str = "TouchDeck";
const CREATE_NO_WINDOW: u32 = 0x08000000;
const CLI_EXE_NAME: &str = "touchdeck-cli.exe";
const PORTABLE_FLAG_NAME: &str = "portable.flag";
const UNINSTALLER_NAME: &str = "uninstall.exe";
const UPDATE_NOTICE_FILE: &str = ".touchdeck_update_notice";
const MIN_MAIN_EXE_BYTES: usize = 1_000_000;
const MAX_CLI_EXE_BYTES: usize = 64 * 1024 * 1024;

static UPDATE_NOTICE: Mutex<Option<CliUpdateNotice>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliUpdateNotice {
    AssetMissing,
    DownloadFailed,
    ChecksumMismatch,
    Locked,
}

impl CliUpdateNotice {
    fn code(self) -> &'static str {
        match self {
            CliUpdateNotice::AssetMissing => "cli_asset_missing",
            CliUpdateNotice::DownloadFailed => "cli_download_failed",
            CliUpdateNotice::ChecksumMismatch => "cli_checksum_mismatch",
            CliUpdateNotice::Locked => "cli_locked",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        match code.trim() {
            "cli_asset_missing" => Some(CliUpdateNotice::AssetMissing),
            "cli_download_failed" => Some(CliUpdateNotice::DownloadFailed),
            "cli_checksum_mismatch" => Some(CliUpdateNotice::ChecksumMismatch),
            "cli_locked" => Some(CliUpdateNotice::Locked),
            _ => None,
        }
    }

    fn text(self) -> Text {
        match self {
            CliUpdateNotice::AssetMissing => Text::CliUpdateAssetMissing,
            CliUpdateNotice::DownloadFailed => Text::CliUpdateDownloadFailed,
            CliUpdateNotice::ChecksumMismatch => Text::CliUpdateChecksumMismatch,
            CliUpdateNotice::Locked => Text::CliUpdateLocked,
        }
    }
}

fn read_and_clear_notice_in(dir: &Path) -> Option<CliUpdateNotice> {
    let path = dir.join(UPDATE_NOTICE_FILE);
    if !path.is_file() {
        return None;
    }
    let content = fs::read_to_string(&path).ok();
    let _ = fs::remove_file(&path);
    content.as_deref().and_then(CliUpdateNotice::from_code)
}

/// Reads and deletes any pending CLI update notice written by the updater script.
pub fn load_pending_update_notice() -> Option<String> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let notice = read_and_clear_notice_in(&exe_dir)?;
    *UPDATE_NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(notice);
    Some(t(notice.text()).to_string())
}

/// Returns the pending CLI update notice loaded at startup, if any, and clears it.
pub fn take_update_notice() -> Option<String> {
    UPDATE_NOTICE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .map(|n| t(n.text()).to_string())
}

fn should_sync_cli(exe_dir: &Path) -> bool {
    exe_dir.join(CLI_EXE_NAME).is_file()
        || exe_dir.join(PORTABLE_FLAG_NAME).is_file()
        || exe_dir.join(UNINSTALLER_NAME).is_file()
}

fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['/', '\\', '?', '#'])
        && !name.contains("..")
        && !name.to_ascii_lowercase().contains("%2e")
}

fn is_cli_exe_asset_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".exe")
        && lower.contains("cli")
        && !lower.contains("setup")
        && !lower.contains("installer")
}

fn find_cli_checksum(sums: &str) -> Option<(String, String)> {
    sums.trim_start_matches('\u{feff}').lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if parts.next().is_some() {
            return None;
        }
        (is_safe_asset_name(name)
            && is_cli_exe_asset_name(name)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| (name.to_string(), hash.to_ascii_lowercase()))
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub download_url: Option<String>,
    pub notes: String,
}

fn parse_url_parts(raw_url: &str) -> Result<(String, u16, String, bool), String> {
    let https = raw_url.starts_with("https://");
    let stripped = raw_url
        .strip_prefix("https://")
        .or_else(|| raw_url.strip_prefix("http://"))
        .ok_or_else(|| detail(Text::UnsupportedUrl, raw_url))?;

    let (authority, path_query) = match stripped.find('/') {
        Some(idx) => (&stripped[..idx], &stripped[idx..]),
        None => (stripped, "/"),
    };
    let (host, port) = match authority.find(':') {
        Some(idx) => {
            let p: u16 = authority[idx + 1..].parse().unwrap_or(if https { 443 } else { 80 });
            (&authority[..idx], p)
        }
        None => (authority, if https { 443 } else { 80 }),
    };
    Ok((host.to_string(), port, path_query.to_string(), https))
}

fn winhttp_get(raw_url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let (host, port, path_query, https) = parse_url_parts(raw_url)?;
    unsafe {
        let ua = format!("TouchDeck/{}", env!("CARGO_PKG_VERSION"));
        let session = WinHttpOpen(
            &HSTRING::from(ua),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            None,
            None,
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".into());
        }
        struct HGuard(*mut core::ffi::c_void);
        impl Drop for HGuard {
            fn drop(&mut self) {
                unsafe {
                    if !self.0.is_null() {
                        let _ = WinHttpCloseHandle(self.0);
                    }
                }
            }
        }
        let _sg = HGuard(session);
        let _ = WinHttpSetTimeouts(session, 5000, 5000, 10000, 30000);

        let conn = WinHttpConnect(session, &HSTRING::from(host.as_str()), port, 0);
        if conn.is_null() {
            return Err("WinHttpConnect failed".into());
        }
        let _cg = HGuard(conn);

        let flags = if https {
            WINHTTP_FLAG_SECURE
        } else {
            windows::Win32::Networking::WinHttp::WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let req = WinHttpOpenRequest(
            conn,
            &HSTRING::from("GET"),
            &HSTRING::from(path_query.as_str()),
            None,
            None,
            std::ptr::null(),
            flags,
        );
        if req.is_null() {
            return Err("WinHttpOpenRequest failed".into());
        }
        let _rg = HGuard(req);

        let headers = HSTRING::from("Accept: application/vnd.github+json\r\n");
        WinHttpSendRequest(req, Some(headers.as_wide()), None, 0, 0, 0)
            .map_err(|e| format!("WinHttpSendRequest: {e}"))?;
        WinHttpReceiveResponse(req, std::ptr::null_mut())
            .map_err(|e| format!("WinHttpReceiveResponse: {e}"))?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some(&mut status as *mut _ as *mut _),
            &mut status_len,
            std::ptr::null_mut(),
        );
        if status >= 400 {
            return Err(detail(Text::HttpErrorStatus, status));
        }

        let mut out = Vec::new();
        loop {
            let mut avail: u32 = 0;
            WinHttpQueryDataAvailable(req, &mut avail)
                .map_err(|e| format!("WinHttpQueryDataAvailable: {e}"))?;
            if avail == 0 {
                break;
            }
            let chunk = avail.min(65536) as usize;
            let mut buf = vec![0u8; chunk];
            let mut read = 0u32;
            WinHttpReadData(req, buf.as_mut_ptr() as *mut _, chunk as u32, &mut read)
                .map_err(|e| format!("WinHttpReadData: {e}"))?;
            if read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
            if out.len() > max_bytes {
                return Err(t(Text::DownloadTooLarge).into());
            }
        }
        Ok(out)
    }
}

fn parse_semver(v: &str) -> (u32, u32, u32) {
    let clean = v.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next().unwrap_or(clean);
    let mut parts = core.split('.').map(|s| s.parse::<u32>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn pick_portable_exe_asset(val: &Value) -> Option<String> {
    let assets = val.get("assets").and_then(|v| v.as_array())?;
    for asset in assets {
        let name = asset
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.ends_with(".exe")
            && !name.contains("setup")
            && !name.contains("installer")
            && !name.contains("cli")
        {
            if let Some(u) = asset.get("browser_download_url").and_then(|v| v.as_str()) {
                return Some(u.to_string());
            }
        }
    }
    None
}

pub fn check_for_update() -> Result<UpdateInfo, String> {
    let api_url = format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest");
    let bytes = winhttp_get(&api_url, 2 * 1024 * 1024)?;
    let val: Value = serde_json::from_slice(&bytes).map_err(|e| detail(Text::JsonParseFailed, e))?;

    let tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| t(Text::ReleaseTagNotFound).to_string())?;
    let latest_version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    let current_version = env!("CARGO_PKG_VERSION").to_string();

    let has_update = parse_semver(&latest_version) > parse_semver(&current_version);
    let release_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let notes = val
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let download_url = pick_portable_exe_asset(&val);

    Ok(UpdateInfo {
        current_version,
        latest_version,
        has_update,
        release_url,
        download_url,
        notes,
    })
}

// The download URL arrives over IPC, so accept only assets of this repository's releases.
// GitHub treats owner/repo case-insensitively; dot segments could leave the repository path.
fn is_release_asset_url(url: &str) -> bool {
    let prefix = format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/download/");
    let lower = url.to_ascii_lowercase();
    lower.starts_with(&prefix.to_ascii_lowercase())
        && !lower.contains("..")
        && !lower.contains("%2e")
        && !lower.contains('\\')
}

// SHA256SUMS sits next to the exe in the same release. Releases published before
// the file existed have none, and their update is refused rather than applied unchecked.
fn checksum_url(download_url: &str) -> Option<(String, &str)> {
    let (base, asset_name) = download_url.rsplit_once('/')?;
    Some((format!("{base}/SHA256SUMS"), asset_name))
}

// Reads one line of `sha256sum` output ("<hex>  <name>", "*" marks binary mode).
fn expected_sha256(sums: &str, asset_name: &str) -> Option<String> {
    sums.trim_start_matches('\u{feff}').lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == asset_name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

fn sha256_hex(bytes: &[u8]) -> Result<String, String> {
    let mut digest = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut digest) }
        .ok()
        .map_err(|e| format!("BCryptHash: {e}"))?;
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

enum StagedCli {
    Skip,
    Ready(PathBuf),
    Notice(CliUpdateNotice),
}

struct ApplyPolicy {
    min_main_bytes: usize,
    pid: Option<u32>,
    retry_delay_pings: u32,
    main_retries: u32,
    cli_retries: u32,
    relaunch: bool,
    delete_self: bool,
}

impl ApplyPolicy {
    fn production() -> Self {
        Self {
            min_main_bytes: MIN_MAIN_EXE_BYTES,
            pid: Some(std::process::id()),
            retry_delay_pings: 2,
            main_retries: 8,
            cli_retries: 8,
            relaunch: true,
            delete_self: true,
        }
    }
}

struct PreparedUpdate {
    bat_path: PathBuf,
    main_tmp: PathBuf,
    cli_tmp: Option<PathBuf>,
}

impl PreparedUpdate {
    fn cleanup_temp_files(&self) {
        let _ = fs::remove_file(&self.main_tmp);
        if let Some(cli) = &self.cli_tmp {
            let _ = fs::remove_file(cli);
        }
        let _ = fs::remove_file(&self.bat_path);
    }
}

fn stage_cli<F>(
    release_base: &str,
    sums_text: &str,
    staging_dir: &Path,
    fetch: &mut F,
) -> StagedCli
where
    F: FnMut(&str, usize) -> Result<Vec<u8>, String>,
{
    let Some((cli_asset, cli_expected)) = find_cli_checksum(sums_text) else {
        return StagedCli::Notice(CliUpdateNotice::AssetMissing);
    };
    let cli_url = format!("{release_base}/{cli_asset}");
    if !is_release_asset_url(&cli_url) {
        return StagedCli::Notice(CliUpdateNotice::AssetMissing);
    }
    let Ok(cli_bytes) = fetch(&cli_url, MAX_CLI_EXE_BYTES) else {
        return StagedCli::Notice(CliUpdateNotice::DownloadFailed);
    };
    let Ok(actual_hash) = sha256_hex(&cli_bytes) else {
        return StagedCli::Notice(CliUpdateNotice::DownloadFailed);
    };
    if actual_hash != cli_expected {
        return StagedCli::Notice(CliUpdateNotice::ChecksumMismatch);
    }
    if !cli_bytes.starts_with(b"MZ") {
        return StagedCli::Notice(CliUpdateNotice::DownloadFailed);
    }
    let cli_tmp = staging_dir.join("touchdeck_update_cli_new.exe");
    if fs::write(&cli_tmp, &cli_bytes).is_err() {
        return StagedCli::Notice(CliUpdateNotice::DownloadFailed);
    }
    StagedCli::Ready(cli_tmp)
}

fn batch_path(path: &Path) -> String {
    path.to_string_lossy().replace('%', "%%")
}

fn build_update_script(
    cur_exe: &Path,
    main_tmp: &Path,
    staged_cli: &StagedCli,
    policy: &ApplyPolicy,
) -> String {
    let cur_dir = cur_exe.parent().unwrap_or_else(|| Path::new("."));
    let main_src = batch_path(main_tmp);
    let main_dst = batch_path(cur_exe);
    let cli_dst = batch_path(&cur_dir.join(CLI_EXE_NAME));
    let notice_s = batch_path(&cur_dir.join(UPDATE_NOTICE_FILE));
    let ping_n = policy.retry_delay_pings.max(1);
    let main_retries = policy.main_retries.max(1);
    let cli_retries = policy.cli_retries.max(1);

    let mut script = String::from("@echo off\r\nchcp 65001 >nul\r\n");
    if let Some(pid) = policy.pid {
        script.push_str(&format!(
            "set /a wait_tries=0\r\n\
             :wait\r\n\
             ping 127.0.0.1 -n 2 >nul\r\n\
             tasklist /FI \"PID eq {pid}\" 2>nul | find \"{pid}\" >nul\r\n\
             if errorlevel 1 goto copy_main_init\r\n\
             set /a wait_tries+=1\r\n\
             if %wait_tries% LSS 15 goto wait\r\n"
        ));
    }

    script.push_str(&format!(
        ":copy_main_init\r\n\
         set /a tries=0\r\n\
         :copytry\r\n\
         copy /y /b \"{main_src}\" \"{main_dst}\" >nul 2>&1\r\n\
         if not errorlevel 1 goto main_ok\r\n\
         set /a tries+=1\r\n\
         if %tries% GEQ {main_retries} goto main_fail\r\n\
         ping 127.0.0.1 -n {ping_n} >nul\r\n\
         goto copytry\r\n\
         :main_fail\r\n\
         del /q \"{main_src}\" >nul 2>&1\r\n"
    ));
    if let StagedCli::Ready(cli_tmp) = staged_cli {
        let cli_src = batch_path(cli_tmp);
        script.push_str(&format!("del /q \"{cli_src}\" >nul 2>&1\r\n"));
    }
    script.push_str("goto finish\r\n:main_ok\r\n");
    script.push_str(&format!("del /q \"{main_src}\" >nul 2>&1\r\n"));

    match staged_cli {
        StagedCli::Skip => {}
        StagedCli::Notice(notice) => {
            script.push_str(&format!(">\"{notice_s}\" echo {}\r\n", notice.code()));
        }
        StagedCli::Ready(cli_tmp) => {
            let cli_src = batch_path(cli_tmp);
            script.push_str(&format!(
                "set /a cli_tries=0\r\n\
                 :clicopytry\r\n\
                 copy /y /b \"{cli_src}\" \"{cli_dst}\" >nul 2>&1\r\n\
                 if not errorlevel 1 goto cli_ok\r\n\
                 set /a cli_tries+=1\r\n\
                 if %cli_tries% GEQ {cli_retries} goto cli_fail\r\n\
                 ping 127.0.0.1 -n {ping_n} >nul\r\n\
                 goto clicopytry\r\n\
                 :cli_ok\r\n\
                 del /q \"{notice_s}\" >nul 2>&1\r\n\
                 del /q \"{cli_src}\" >nul 2>&1\r\n\
                 goto finish\r\n\
                 :cli_fail\r\n\
                 >\"{notice_s}\" echo {}\r\n\
                 del /q \"{cli_src}\" >nul 2>&1\r\n",
                CliUpdateNotice::Locked.code()
            ));
        }
    }

    script.push_str(":finish\r\n");
    if policy.relaunch {
        script.push_str(&format!("start \"\" \"{main_dst}\"\r\n"));
    }
    if policy.delete_self {
        script.push_str("(goto) 2>nul & del \"%~f0\"\r\n");
    }
    script
}

fn prepare_update_with<F>(
    cur_exe: &Path,
    staging_dir: &Path,
    download_url: &str,
    policy: &ApplyPolicy,
    mut fetch: F,
) -> Result<PreparedUpdate, String>
where
    F: FnMut(&str, usize) -> Result<Vec<u8>, String>,
{
    if !is_release_asset_url(download_url) {
        return Err(t(Text::DownloadUrlNotAllowed).into());
    }

    let cur_dir = cur_exe
        .parent()
        .ok_or_else(|| t(Text::ExePathFailed).to_string())?;

    // Ensure current directory is writable before downloading
    let probe = cur_dir.join(".touchdeck_write_test");
    fs::write(&probe, b"1").map_err(|_| t(Text::InstallDirNotWritable).to_string())?;
    let _ = fs::remove_file(&probe);

    // Only the last path segment changes, so this stays inside the validated release.
    let (sums_url, asset_name) =
        checksum_url(download_url).ok_or_else(|| t(Text::DownloadUrlNotAllowed).to_string())?;
    let release_base = download_url
        .rsplit_once('/')
        .map(|(base, _)| base)
        .ok_or_else(|| t(Text::DownloadUrlNotAllowed).to_string())?;
    let sums = fetch(&sums_url, 64 * 1024).map_err(|e| detail(Text::ChecksumUnavailable, e))?;
    let sums_text = String::from_utf8_lossy(&sums);
    let expected = expected_sha256(&sums_text, asset_name)
        .ok_or_else(|| t(Text::ChecksumUnavailable).to_string())?;

    let bytes = fetch(download_url, 128 * 1024 * 1024)?;
    if bytes.len() < policy.min_main_bytes || !bytes.starts_with(b"MZ") {
        return Err(t(Text::DownloadedExeInvalid).into());
    }
    if sha256_hex(&bytes)? != expected {
        return Err(t(Text::ChecksumMismatch).into());
    }

    let main_tmp = staging_dir.join("touchdeck_update_new.exe");
    fs::write(&main_tmp, &bytes).map_err(|e| detail(Text::TempFileSaveFailed, e))?;

    let staged_cli = if should_sync_cli(cur_dir) {
        stage_cli(release_base, &sums_text, staging_dir, &mut fetch)
    } else {
        StagedCli::Skip
    };
    let cli_tmp = match &staged_cli {
        StagedCli::Ready(path) => Some(path.clone()),
        _ => None,
    };

    let bat_path = staging_dir.join("touchdeck_apply_update.cmd");
    let script = build_update_script(cur_exe, &main_tmp, &staged_cli, policy);
    if let Err(e) = fs::write(&bat_path, script.as_bytes()) {
        let _ = fs::remove_file(&main_tmp);
        if let Some(cli) = &cli_tmp {
            let _ = fs::remove_file(cli);
        }
        return Err(detail(Text::UpdateScriptFailed, e));
    }

    Ok(PreparedUpdate {
        bat_path,
        main_tmp,
        cli_tmp,
    })
}

pub fn download_and_apply_update(app: &AppHandle, download_url: &str) -> Result<(), String> {
    let cur_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let staging_dir = std::env::temp_dir();
    let prepared = prepare_update_with(
        &cur_exe,
        &staging_dir,
        download_url,
        &ApplyPolicy::production(),
        winhttp_get,
    )?;

    if let Err(e) = Command::new("cmd.exe")
        .args(["/c", &prepared.bat_path.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        prepared.cleanup_temp_files();
        return Err(detail(Text::UpdaterLaunchFailed, e));
    }

    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_semver_handles_prefix_and_prerelease() {
        assert_eq!(parse_semver("v0.2.7"), (0, 2, 7));
        assert_eq!(parse_semver("0.2.6-rc.1"), (0, 2, 6));
        assert!(parse_semver("v0.2.7") > parse_semver("0.2.6"));
    }

    #[test]
    fn pick_portable_exe_asset_skips_setup_installers() {
        let release = json!({
            "assets": [
                { "name": "TouchDeck_0.2.7_x64-setup.exe", "browser_download_url": "https://example.com/setup.exe" },
                { "name": "TouchDeck-v0.5.0-windows-x64-cli.exe", "browser_download_url": "https://example.com/cli-dashed.exe" },
                { "name": "TouchDeck-v0.2.7-windows-x64.exe", "browser_download_url": "https://example.com/portable.exe" },
                { "name": "TouchDeckCLI-v0.5.0-windows-x64.exe", "browser_download_url": "https://example.com/cli.exe" }
            ]
        });
        assert_eq!(
            pick_portable_exe_asset(&release).as_deref(),
            Some("https://example.com/portable.exe")
        );
    }

    #[test]
    fn checksum_url_points_at_the_same_release() {
        let base = format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/download/v0.3.4");
        let url = format!("{base}/TouchDeck-v0.3.4-windows-x64.exe");
        let (sums, name) = checksum_url(&url).unwrap();
        assert_eq!(sums, format!("{base}/SHA256SUMS"));
        assert!(is_release_asset_url(&sums));
        assert_eq!(name, "TouchDeck-v0.3.4-windows-x64.exe");
    }

    #[test]
    fn expected_sha256_reads_sha256sum_lines() {
        let exe = "TouchDeck-v0.3.4-windows-x64.exe";
        let hash = "e311a533277950c782312677fc20c72c56eddb9c003d3a31a996066497a0854c";
        let sums = format!(
            "\u{feff}{}  TouchDeck-v0.3.4-windows-x64-setup.exe\r\n{}  {exe}\r\n",
            "a".repeat(64),
            hash.to_ascii_uppercase()
        );
        assert_eq!(expected_sha256(&sums, exe).as_deref(), Some(hash));
        assert_eq!(expected_sha256(&format!("{hash} *{exe}\n"), exe).as_deref(), Some(hash));
        assert_eq!(expected_sha256(&sums, "TouchDeck.exe"), None);
        assert_eq!(expected_sha256(&format!("{}  {exe}\n", &hash[..63]), exe), None);
        assert_eq!(expected_sha256(&format!("{}g  {exe}\n", &hash[..63]), exe), None);
        assert_eq!(expected_sha256("", exe), None);
    }

    #[test]
    fn sha256_hex_matches_known_digests() {
        assert_eq!(
            sha256_hex(b"").unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn is_release_asset_url_accepts_only_this_repo_release_downloads() {
        let base = format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/download");
        assert!(is_release_asset_url(&format!(
            "{base}/v0.2.7/TouchDeck-v0.2.7-windows-x64.exe"
        )));
        assert!(is_release_asset_url(
            &format!("{base}/v0.2.7/TouchDeck.exe").to_ascii_lowercase()
        ));

        let insecure = format!("{base}/v0.2.7/TouchDeck.exe").replacen("https://", "http://", 1);
        assert!(!is_release_asset_url(&insecure));
        assert!(!is_release_asset_url(&format!(
            "https://github.com/{REPO_OWNER}/Other/releases/download/v1/TouchDeck.exe"
        )));
        assert!(!is_release_asset_url(&format!(
            "https://github.com.evil.tld/{REPO_OWNER}/{REPO_NAME}/releases/download/v1/TouchDeck.exe"
        )));
        assert!(!is_release_asset_url(&format!(
            "https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/tag/v0.2.7"
        )));
        assert!(!is_release_asset_url(&format!(
            "{base}/../../../../evil/repo/releases/download/v1/x.exe"
        )));
        assert!(!is_release_asset_url(&format!(
            "{base}/%2E%2e/%2e%2e/x.exe"
        )));
        assert!(!is_release_asset_url("https://example.com/portable.exe"));
        assert!(!is_release_asset_url(""));
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "touchdeck_updater_test_{}_{}_{}",
                std::process::id(),
                seq,
                label
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn subdir(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn test_policy() -> ApplyPolicy {
        ApplyPolicy {
            min_main_bytes: 2,
            pid: None,
            retry_delay_pings: 1,
            main_retries: 2,
            cli_retries: 2,
            relaunch: false,
            delete_self: true,
        }
    }

    fn run_prepared_script(prepared: &PreparedUpdate) {
        let status = Command::new("cmd.exe")
            .args(["/c", &prepared.bat_path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .unwrap();
        assert!(status.success(), "updater script exited with {status}");
        assert!(!prepared.main_tmp.exists(), "staged main exe should be deleted");
        if let Some(cli_tmp) = &prepared.cli_tmp {
            assert!(!cli_tmp.exists(), "staged cli exe should be deleted");
        }
        assert!(!prepared.bat_path.exists(), "updater script should delete itself");
    }

    fn release_urls() -> (String, String, String) {
        let base = format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/download/v0.5.2");
        (
            format!("{base}/SHA256SUMS"),
            format!("{base}/TouchDeck-v0.5.2-windows-x64.exe"),
            format!("{base}/TouchDeckCLI-v0.5.2-windows-x64.exe"),
        )
    }

    fn make_sums(main_bytes: &[u8], cli_bytes: Option<&[u8]>) -> Vec<u8> {
        let mut out = format!(
            "{}  TouchDeck-v0.5.2-windows-x64.exe\n",
            sha256_hex(main_bytes).unwrap()
        );
        if let Some(cli) = cli_bytes {
            out.push_str(&format!(
                "{}  TouchDeckCLI-v0.5.2-windows-x64.exe\n",
                sha256_hex(cli).unwrap()
            ));
        }
        out.into_bytes()
    }

    fn lock_file_read_only_share(path: &Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ (1) blocks overwrite/write just like a running executable.
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(path)
            .unwrap()
    }

    #[test]
    fn should_sync_cli_matches_install_portable_and_existing_cli_rules() {
        let root = TempDir::new("should_sync");

        let nsis_no_cli = root.subdir("nsis_no_cli");
        fs::write(nsis_no_cli.join(UNINSTALLER_NAME), b"u").unwrap();
        assert!(should_sync_cli(&nsis_no_cli));

        let nsis_with_cli = root.subdir("nsis_with_cli");
        fs::write(nsis_with_cli.join(UNINSTALLER_NAME), b"u").unwrap();
        fs::write(nsis_with_cli.join(CLI_EXE_NAME), b"c").unwrap();
        assert!(should_sync_cli(&nsis_with_cli));

        let portable_no_cli = root.subdir("portable_no_cli");
        fs::write(portable_no_cli.join(PORTABLE_FLAG_NAME), b"p").unwrap();
        assert!(should_sync_cli(&portable_no_cli));

        let portable_with_cli = root.subdir("portable_with_cli");
        fs::write(portable_with_cli.join(PORTABLE_FLAG_NAME), b"p").unwrap();
        fs::write(portable_with_cli.join(CLI_EXE_NAME), b"c").unwrap();
        assert!(should_sync_cli(&portable_with_cli));

        let standalone_empty = root.subdir("standalone_empty");
        assert!(!should_sync_cli(&standalone_empty));

        let standalone_data_only = root.subdir("standalone_data_only");
        fs::create_dir_all(standalone_data_only.join("data")).unwrap();
        assert!(!should_sync_cli(&standalone_data_only));

        let standalone_with_cli = root.subdir("standalone_with_cli");
        fs::write(standalone_with_cli.join(CLI_EXE_NAME), b"c").unwrap();
        assert!(should_sync_cli(&standalone_with_cli));
    }

    #[test]
    fn find_cli_checksum_reads_valid_cli_entries_and_rejects_unsafe_names() {
        let cli = "TouchDeckCLI-v0.5.2-windows-x64.exe";
        let hash = "e311a533277950c782312677fc20c72c56eddb9c003d3a31a996066497a0854c";
        let sums = format!(
            "\u{feff}{}  TouchDeck-v0.5.2-windows-x64-setup.exe\r\n\
             {}  TouchDeck-v0.5.2-windows-x64.exe\r\n\
             {}  {cli}\r\n",
            "a".repeat(64),
            "b".repeat(64),
            hash.to_ascii_uppercase()
        );
        assert_eq!(find_cli_checksum(&sums), Some((cli.to_string(), hash.to_string())));
        assert_eq!(
            find_cli_checksum(&format!("{hash} *{cli}\n")),
            Some((cli.to_string(), hash.to_string()))
        );
        assert_eq!(
            find_cli_checksum(&format!("{hash}  TouchDeck-v0.5.2-windows-x64.exe\n")),
            None
        );
        assert_eq!(
            find_cli_checksum(&format!("{hash}  TouchDeckCLI-v0.5.2-setup.exe\n")),
            None
        );
        assert_eq!(
            find_cli_checksum(&format!("{hash}  TouchDeckCLI-v0.5.2-installer.exe\n")),
            None
        );
        assert_eq!(find_cli_checksum(&format!("{}  {cli}\n", &hash[..63])), None);
        assert_eq!(find_cli_checksum(&format!("{hash}  {cli} extra\n")), None);
        assert_eq!(find_cli_checksum(&format!("{hash}  ../{cli}\n")), None);
        assert_eq!(find_cli_checksum(&format!("{hash}  sub/{cli}\n")), None);
        assert_eq!(find_cli_checksum(&format!("{hash}  sub\\{cli}\n")), None);
        assert_eq!(find_cli_checksum(&format!("{hash}  %2e%2e/{cli}\n")), None);
    }

    #[test]
    fn apply_nsis_install_creates_missing_cli_and_replaces_existing_cli() {
        let root = TempDir::new("nsis");
        let (sums_url, main_url, cli_url) = release_urls();
        let new_main = b"MZ-new-main-nsis";
        let new_cli = b"MZ-new-cli-nsis";
        let sums = make_sums(new_main, Some(new_cli));

        for (name, existing_cli) in [("missing", None), ("existing", Some(b"MZ-old-cli".as_slice()))] {
            let install = root.subdir(&format!("install_{name}"));
            let staging = root.subdir(&format!("stage_{name}"));
            let cur_exe = install.join("touchdeck.exe");
            fs::write(&cur_exe, b"MZ-old-main").unwrap();
            fs::write(install.join(UNINSTALLER_NAME), b"MZ-uninstall").unwrap();
            if let Some(old) = existing_cli {
                fs::write(install.join(CLI_EXE_NAME), old).unwrap();
            }

            let prepared = prepare_update_with(&cur_exe, &staging, &main_url, &test_policy(), |url, _| {
                if url == sums_url {
                    Ok(sums.clone())
                } else if url == main_url {
                    Ok(new_main.to_vec())
                } else if url == cli_url {
                    Ok(new_cli.to_vec())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            })
            .unwrap();

            run_prepared_script(&prepared);
            assert_eq!(fs::read(&cur_exe).unwrap(), new_main);
            assert_eq!(fs::read(install.join(CLI_EXE_NAME)).unwrap(), new_cli);
            assert_eq!(read_and_clear_notice_in(&install), None);
        }
    }

    #[test]
    fn apply_portable_flag_creates_missing_cli_and_replaces_existing_cli() {
        let root = TempDir::new("portable");
        let (sums_url, main_url, cli_url) = release_urls();
        let new_main = b"MZ-new-main-portable";
        let new_cli = b"MZ-new-cli-portable";
        let sums = make_sums(new_main, Some(new_cli));

        for (name, existing_cli) in [("missing", None), ("existing", Some(b"MZ-old-cli".as_slice()))] {
            let install = root.subdir(&format!("install_{name}"));
            let staging = root.subdir(&format!("stage_{name}"));
            let cur_exe = install.join("TouchDeck.exe");
            fs::write(&cur_exe, b"MZ-old-main").unwrap();
            fs::write(install.join(PORTABLE_FLAG_NAME), b"portable").unwrap();
            if let Some(old) = existing_cli {
                fs::write(install.join(CLI_EXE_NAME), old).unwrap();
            }

            let prepared = prepare_update_with(&cur_exe, &staging, &main_url, &test_policy(), |url, _| {
                if url == sums_url {
                    Ok(sums.clone())
                } else if url == main_url {
                    Ok(new_main.to_vec())
                } else if url == cli_url {
                    Ok(new_cli.to_vec())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            })
            .unwrap();

            run_prepared_script(&prepared);
            assert_eq!(fs::read(&cur_exe).unwrap(), new_main);
            assert_eq!(fs::read(install.join(CLI_EXE_NAME)).unwrap(), new_cli);
            assert_eq!(read_and_clear_notice_in(&install), None);
        }
    }

    #[test]
    fn apply_standalone_exe_updates_cli_only_when_already_present() {
        let root = TempDir::new("standalone");
        let (sums_url, main_url, cli_url) = release_urls();
        let new_main = b"MZ-new-main-standalone";
        let new_cli = b"MZ-new-cli-standalone";
        let sums = make_sums(new_main, Some(new_cli));

        // Without CLI beside standalone exe: CLI URL is never fetched and file is not created.
        let install_alone = root.subdir("install_alone");
        let staging_alone = root.subdir("stage_alone");
        let cur_alone = install_alone.join("TouchDeck-v0.5.1-windows-x64.exe");
        fs::write(&cur_alone, b"MZ-old-main").unwrap();
        let mut fetched_cli = false;
        let prepared_alone =
            prepare_update_with(&cur_alone, &staging_alone, &main_url, &test_policy(), |url, _| {
                if url == sums_url {
                    Ok(sums.clone())
                } else if url == main_url {
                    Ok(new_main.to_vec())
                } else if url == cli_url {
                    fetched_cli = true;
                    Ok(new_cli.to_vec())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            })
            .unwrap();
        assert!(!fetched_cli);
        run_prepared_script(&prepared_alone);
        assert_eq!(fs::read(&cur_alone).unwrap(), new_main);
        assert!(!install_alone.join(CLI_EXE_NAME).exists());
        assert_eq!(read_and_clear_notice_in(&install_alone), None);

        // With CLI beside standalone exe: both executables are replaced.
        let install_with = root.subdir("install_with");
        let staging_with = root.subdir("stage_with");
        let cur_with = install_with.join("TouchDeck-v0.5.1-windows-x64.exe");
        fs::write(&cur_with, b"MZ-old-main").unwrap();
        fs::write(install_with.join(CLI_EXE_NAME), b"MZ-old-cli").unwrap();
        let prepared_with =
            prepare_update_with(&cur_with, &staging_with, &main_url, &test_policy(), |url, _| {
                if url == sums_url {
                    Ok(sums.clone())
                } else if url == main_url {
                    Ok(new_main.to_vec())
                } else if url == cli_url {
                    Ok(new_cli.to_vec())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            })
            .unwrap();
        run_prepared_script(&prepared_with);
        assert_eq!(fs::read(&cur_with).unwrap(), new_main);
        assert_eq!(fs::read(install_with.join(CLI_EXE_NAME)).unwrap(), new_cli);
        assert_eq!(read_and_clear_notice_in(&install_with), None);
    }

    #[test]
    fn apply_cli_checksum_mismatch_updates_main_and_leaves_cli_unchanged_with_notice() {
        let root = TempDir::new("cli_mismatch");
        let (sums_url, main_url, cli_url) = release_urls();
        let new_main = b"MZ-new-main-mismatch";
        let expected_cli = b"MZ-expected-cli";
        let tampered_cli = b"MZ-tampered-cli";
        let sums = make_sums(new_main, Some(expected_cli));

        for (name, existing_cli) in [("existing", Some(b"MZ-old-cli".as_slice())), ("missing", None)] {
            let install = root.subdir(&format!("install_{name}"));
            let staging = root.subdir(&format!("stage_{name}"));
            let cur_exe = install.join("touchdeck.exe");
            fs::write(&cur_exe, b"MZ-old-main").unwrap();
            fs::write(install.join(UNINSTALLER_NAME), b"MZ-uninstall").unwrap();
            if let Some(old) = existing_cli {
                fs::write(install.join(CLI_EXE_NAME), old).unwrap();
            }

            let prepared = prepare_update_with(&cur_exe, &staging, &main_url, &test_policy(), |url, _| {
                if url == sums_url {
                    Ok(sums.clone())
                } else if url == main_url {
                    Ok(new_main.to_vec())
                } else if url == cli_url {
                    Ok(tampered_cli.to_vec())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            })
            .unwrap();

            run_prepared_script(&prepared);
            assert_eq!(fs::read(&cur_exe).unwrap(), new_main);
            match existing_cli {
                Some(old) => assert_eq!(fs::read(install.join(CLI_EXE_NAME)).unwrap(), old),
                None => assert!(!install.join(CLI_EXE_NAME).exists()),
            }
            assert_eq!(
                read_and_clear_notice_in(&install),
                Some(CliUpdateNotice::ChecksumMismatch)
            );
            assert!(!install.join(UPDATE_NOTICE_FILE).exists());
        }
    }

    #[test]
    fn apply_cli_missing_in_release_updates_main_with_notice() {
        let root = TempDir::new("cli_missing");
        let (sums_url, main_url, _) = release_urls();
        let new_main = b"MZ-new-main-no-cli";
        let sums = make_sums(new_main, None);
        let install = root.subdir("install");
        let staging = root.subdir("stage");
        let cur_exe = install.join("touchdeck.exe");
        fs::write(&cur_exe, b"MZ-old-main").unwrap();
        fs::write(install.join(UNINSTALLER_NAME), b"MZ-uninstall").unwrap();
        fs::write(install.join(CLI_EXE_NAME), b"MZ-old-cli").unwrap();

        let prepared = prepare_update_with(&cur_exe, &staging, &main_url, &test_policy(), |url, _| {
            if url == sums_url {
                Ok(sums.clone())
            } else if url == main_url {
                Ok(new_main.to_vec())
            } else {
                Err(format!("unexpected url: {url}"))
            }
        })
        .unwrap();

        run_prepared_script(&prepared);
        assert_eq!(fs::read(&cur_exe).unwrap(), new_main);
        assert_eq!(fs::read(install.join(CLI_EXE_NAME)).unwrap(), b"MZ-old-cli");
        assert_eq!(
            read_and_clear_notice_in(&install),
            Some(CliUpdateNotice::AssetMissing)
        );
    }

    #[test]
    fn apply_cli_download_failed_updates_main_with_notice() {
        let root = TempDir::new("cli_download_fail");
        let (sums_url, main_url, cli_url) = release_urls();
        let new_main = b"MZ-new-main-dl-fail";

        // Subcase A: CLI download fails.
        let sums_ok = make_sums(new_main, Some(b"MZ-expected-cli"));
        let install_err = root.subdir("install_err");
        let staging_err = root.subdir("stage_err");
        let cur_err = install_err.join("touchdeck.exe");
        fs::write(&cur_err, b"MZ-old-main").unwrap();
        fs::write(install_err.join(UNINSTALLER_NAME), b"MZ-uninstall").unwrap();
        fs::write(install_err.join(CLI_EXE_NAME), b"MZ-old-cli").unwrap();

        let prepared_err =
            prepare_update_with(&cur_err, &staging_err, &main_url, &test_policy(), |url, _| {
                if url == sums_url {
                    Ok(sums_ok.clone())
                } else if url == main_url {
                    Ok(new_main.to_vec())
                } else if url == cli_url {
                    Err("network error".into())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            })
            .unwrap();
        run_prepared_script(&prepared_err);
        assert_eq!(fs::read(&cur_err).unwrap(), new_main);
        assert_eq!(fs::read(install_err.join(CLI_EXE_NAME)).unwrap(), b"MZ-old-cli");
        assert_eq!(
            read_and_clear_notice_in(&install_err),
            Some(CliUpdateNotice::DownloadFailed)
        );

        // Subcase B: CLI payload matches hash but lacks MZ header.
        let non_mz_cli = b"NOT-AN-EXE";
        let sums_non_mz = make_sums(new_main, Some(non_mz_cli));
        let install_mz = root.subdir("install_mz");
        let staging_mz = root.subdir("stage_mz");
        let cur_mz = install_mz.join("touchdeck.exe");
        fs::write(&cur_mz, b"MZ-old-main").unwrap();
        fs::write(install_mz.join(UNINSTALLER_NAME), b"MZ-uninstall").unwrap();
        fs::write(install_mz.join(CLI_EXE_NAME), b"MZ-old-cli").unwrap();

        let prepared_mz =
            prepare_update_with(&cur_mz, &staging_mz, &main_url, &test_policy(), |url, _| {
                if url == sums_url {
                    Ok(sums_non_mz.clone())
                } else if url == main_url {
                    Ok(new_main.to_vec())
                } else if url == cli_url {
                    Ok(non_mz_cli.to_vec())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            })
            .unwrap();
        run_prepared_script(&prepared_mz);
        assert_eq!(fs::read(&cur_mz).unwrap(), new_main);
        assert_eq!(fs::read(install_mz.join(CLI_EXE_NAME)).unwrap(), b"MZ-old-cli");
        assert_eq!(
            read_and_clear_notice_in(&install_mz),
            Some(CliUpdateNotice::DownloadFailed)
        );
    }

    #[test]
    fn apply_cli_locked_updates_main_and_records_locked_notice() {
        let root = TempDir::new("cli_locked");
        let (sums_url, main_url, cli_url) = release_urls();
        let new_main = b"MZ-new-main-cli-locked";
        let new_cli = b"MZ-new-cli-locked";
        let sums = make_sums(new_main, Some(new_cli));
        let install = root.subdir("install");
        let staging = root.subdir("stage");
        let cur_exe = install.join("touchdeck.exe");
        let cli_exe = install.join(CLI_EXE_NAME);
        fs::write(&cur_exe, b"MZ-old-main").unwrap();
        fs::write(install.join(UNINSTALLER_NAME), b"MZ-uninstall").unwrap();
        fs::write(&cli_exe, b"MZ-old-cli-running").unwrap();

        let prepared = prepare_update_with(&cur_exe, &staging, &main_url, &test_policy(), |url, _| {
            if url == sums_url {
                Ok(sums.clone())
            } else if url == main_url {
                Ok(new_main.to_vec())
            } else if url == cli_url {
                Ok(new_cli.to_vec())
            } else {
                Err(format!("unexpected url: {url}"))
            }
        })
        .unwrap();

        let lock = lock_file_read_only_share(&cli_exe);
        run_prepared_script(&prepared);
        drop(lock);

        assert_eq!(fs::read(&cur_exe).unwrap(), new_main);
        assert_eq!(fs::read(&cli_exe).unwrap(), b"MZ-old-cli-running");
        assert_eq!(
            read_and_clear_notice_in(&install),
            Some(CliUpdateNotice::Locked)
        );
    }

    #[test]
    fn apply_main_failure_never_updates_cli_or_writes_notice() {
        let root = TempDir::new("main_fail");
        let (sums_url, main_url, cli_url) = release_urls();
        let new_main = b"MZ-new-main";
        let new_cli = b"MZ-new-cli";
        let sums = make_sums(new_main, Some(new_cli));

        // Subcase A: main checksum mismatch returns Err and never fetches CLI.
        let install_a = root.subdir("install_a");
        let staging_a = root.subdir("stage_a");
        let cur_a = install_a.join("touchdeck.exe");
        let cli_a = install_a.join(CLI_EXE_NAME);
        fs::write(&cur_a, b"MZ-old-main").unwrap();
        fs::write(install_a.join(UNINSTALLER_NAME), b"MZ-uninstall").unwrap();
        fs::write(&cli_a, b"MZ-old-cli").unwrap();
        let mut fetched_cli = false;
        let res = prepare_update_with(&cur_a, &staging_a, &main_url, &test_policy(), |url, _| {
            if url == sums_url {
                Ok(sums.clone())
            } else if url == main_url {
                Ok(b"MZ-bad-main".to_vec())
            } else if url == cli_url {
                fetched_cli = true;
                Ok(new_cli.to_vec())
            } else {
                Err(format!("unexpected url: {url}"))
            }
        });
        assert!(res.is_err());
        assert!(!fetched_cli);
        assert_eq!(fs::read(&cur_a).unwrap(), b"MZ-old-main");
        assert_eq!(fs::read(&cli_a).unwrap(), b"MZ-old-cli");
        assert!(!install_a.join(UPDATE_NOTICE_FILE).exists());

        // Subcase B: main exe locked while existing CLI is unlocked.
        let install_b = root.subdir("install_b");
        let staging_b = root.subdir("stage_b");
        let cur_b = install_b.join("touchdeck.exe");
        let cli_b = install_b.join(CLI_EXE_NAME);
        fs::write(&cur_b, b"MZ-old-main").unwrap();
        fs::write(install_b.join(UNINSTALLER_NAME), b"MZ-uninstall").unwrap();
        fs::write(&cli_b, b"MZ-old-cli").unwrap();
        let prepared_b =
            prepare_update_with(&cur_b, &staging_b, &main_url, &test_policy(), |url, _| {
                if url == sums_url {
                    Ok(sums.clone())
                } else if url == main_url {
                    Ok(new_main.to_vec())
                } else if url == cli_url {
                    Ok(new_cli.to_vec())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            })
            .unwrap();
        let lock_b = lock_file_read_only_share(&cur_b);
        run_prepared_script(&prepared_b);
        drop(lock_b);
        assert_eq!(fs::read(&cur_b).unwrap(), b"MZ-old-main");
        assert_eq!(fs::read(&cli_b).unwrap(), b"MZ-old-cli");
        assert!(!install_b.join(UPDATE_NOTICE_FILE).exists());

        // Subcase C: main exe locked in NSIS dir with missing CLI.
        let install_c = root.subdir("install_c");
        let staging_c = root.subdir("stage_c");
        let cur_c = install_c.join("touchdeck.exe");
        fs::write(&cur_c, b"MZ-old-main").unwrap();
        fs::write(install_c.join(UNINSTALLER_NAME), b"MZ-uninstall").unwrap();
        let prepared_c =
            prepare_update_with(&cur_c, &staging_c, &main_url, &test_policy(), |url, _| {
                if url == sums_url {
                    Ok(sums.clone())
                } else if url == main_url {
                    Ok(new_main.to_vec())
                } else if url == cli_url {
                    Ok(new_cli.to_vec())
                } else {
                    Err(format!("unexpected url: {url}"))
                }
            })
            .unwrap();
        let lock_c = lock_file_read_only_share(&cur_c);
        run_prepared_script(&prepared_c);
        drop(lock_c);
        assert_eq!(fs::read(&cur_c).unwrap(), b"MZ-old-main");
        assert!(!install_c.join(CLI_EXE_NAME).exists());
        assert!(!install_c.join(UPDATE_NOTICE_FILE).exists());
    }
}
