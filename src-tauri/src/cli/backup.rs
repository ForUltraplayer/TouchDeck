// @file backup.rs
// @brief Backup creation, rotation, listing, and restoration for touchdeck-cli.

use crate::config::{self, DeckConfig};
use serde::Serialize;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_AUTO_BACKUPS: usize = 30;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupEntry {
    pub id: String,
    pub path: String,
    pub kind: String,
    pub size_bytes: u64,
    pub created_at: String,
    pub created_at_unix: u64,
}

pub fn backups_dir_for(config_path: &Path) -> PathBuf {
    let parent = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.join("backups")
}

// Howard Hinnant's civil-from-days algorithm: converts Unix seconds to UTC calendar fields.
fn utc_timestamp_parts(now: SystemTime) -> (u64, String, String) {
    let dur = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs();
    let millis = dur.subsec_millis();
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }

    let file_stamp = format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}-{millis:03}");
    let iso_utc = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z");
    (secs, file_stamp, iso_utc)
}

fn sanitize_label(label: &str) -> String {
    label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(40)
        .collect()
}

fn parse_backup_kind(file_name: &str) -> String {
    let stem = file_name.strip_suffix(".json").unwrap_or(file_name);
    let body = stem.strip_prefix("config-").unwrap_or(stem);
    // Expected: YYYYMMDD-HHMMSS-mmm-<kind>[-<label>]
    let parts: Vec<&str> = body.splitn(4, '-').collect();
    let tail = parts.get(3).copied().unwrap_or(body);
    if tail == "auto" || tail.starts_with("auto-") {
        "auto".into()
    } else if tail == "manual" || tail.starts_with("manual-") {
        "manual".into()
    } else if tail == "before-restore" || tail.starts_with("before-restore-") {
        "before-restore".into()
    } else {
        "unknown".into()
    }
}

fn parse_created_at_from_name(file_name: &str) -> Option<String> {
    let stem = file_name.strip_suffix(".json")?;
    let body = stem.strip_prefix("config-")?;
    let mut parts = body.split('-');
    let date = parts.next()?;
    let time = parts.next()?;
    let ms = parts.next()?;
    if date.len() != 8 || time.len() != 6 || ms.len() != 3 {
        return None;
    }
    if !date.chars().all(|c| c.is_ascii_digit())
        || !time.chars().all(|c| c.is_ascii_digit())
        || !ms.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    Some(format!(
        "{}-{}-{}T{}:{}:{}.{}Z",
        &date[0..4],
        &date[4..6],
        &date[6..8],
        &time[0..2],
        &time[2..4],
        &time[4..6],
        ms
    ))
}

fn rotate_auto_backups(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut autos: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.is_file() {
                return None;
            }
            let name = p.file_name()?.to_str()?.to_string();
            if name.starts_with("config-") && name.ends_with(".json") && parse_backup_kind(&name) == "auto" {
                Some((name, p))
            } else {
                None
            }
        })
        .collect();
    // Lexicographical descending keeps newest YYYYMMDD-HHMMSS-mmm first.
    autos.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in autos.into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}

pub fn create_backup(config_path: &Path, kind: &str, label: Option<&str>) -> Result<BackupEntry, String> {
    let raw = fs::read(config_path).map_err(|e| format!("failed to read config for backup: {e}"))?;
    let redacted = config::strip_secrets_for_backup(&raw);
    let dir = backups_dir_for(config_path);
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create backups dir: {e}"))?;

    let (unix_secs, stamp, iso_utc) = utc_timestamp_parts(SystemTime::now());
    let clean_label = label.map(sanitize_label).filter(|s| !s.is_empty());
    let base = match clean_label {
        Some(lbl) => format!("config-{stamp}-{kind}-{lbl}"),
        None => format!("config-{stamp}-{kind}"),
    };

    let mut suffix = 0u32;
    let (file_name, out_path) = loop {
        let name = if suffix == 0 {
            format!("{base}.json")
        } else {
            format!("{base}-{suffix}.json")
        };
        let path = dir.join(&name);
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(&redacted)
                    .and_then(|_| f.sync_all())
                    .map_err(|e| format!("failed to write backup file: {e}"))?;
                break (name, path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => suffix += 1,
            Err(e) => return Err(format!("failed to create backup file: {e}")),
        }
    };

    if kind == "auto" {
        rotate_auto_backups(&dir, MAX_AUTO_BACKUPS);
    }

    Ok(BackupEntry {
        id: file_name,
        path: out_path.to_string_lossy().to_string(),
        kind: kind.into(),
        size_bytes: redacted.len() as u64,
        created_at: iso_utc,
        created_at_unix: unix_secs,
    })
}

pub fn list_backups(config_path: &Path) -> Result<Vec<BackupEntry>, String> {
    let dir = backups_dir_for(config_path);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| format!("failed to read backups dir: {e}"))?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
            continue;
        };
        if !name.ends_with(".json") {
            continue;
        }
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let (unix_secs, _, fallback_iso) = utc_timestamp_parts(modified);
        items.push(BackupEntry {
            kind: parse_backup_kind(&name),
            created_at: parse_created_at_from_name(&name).unwrap_or(fallback_iso),
            created_at_unix: unix_secs,
            size_bytes: meta.len(),
            path: path.to_string_lossy().to_string(),
            id: name,
        });
    }
    items.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(items)
}

pub fn resolve_backup_path(config_path: &Path, id_or_path: &str) -> Result<PathBuf, String> {
    let candidate = Path::new(id_or_path);
    if candidate.is_file() {
        return Ok(candidate.to_path_buf());
    }
    let dir = backups_dir_for(config_path);
    let direct = dir.join(id_or_path);
    if direct.is_file() {
        return Ok(direct);
    }
    if !id_or_path.ends_with(".json") {
        let with_ext = dir.join(format!("{id_or_path}.json"));
        if with_ext.is_file() {
            return Ok(with_ext);
        }
    }
    // Reject path traversal if user passed a bare id that didn't match.
    Err(format!("backup not found: {id_or_path}"))
}

pub fn restore_backup(
    config_path: &Path,
    id_or_path: &str,
    dry_run: bool,
) -> Result<(PathBuf, Option<BackupEntry>, DeckConfig), String> {
    let source = resolve_backup_path(config_path, id_or_path)?;
    let (_, raw_cfg) = config::read_config_raw_at(&source)
        .map_err(|e| format!("backup file is not a valid TouchDeck config: {e}"))?;
    let mut next_cfg = config::sanitize_config_value(raw_cfg);

    // Keep live Discord auth / autostart when restoring a redacted backup.
    if config_path.is_file() {
        if let Ok((_, disk_cfg)) = config::read_config_raw_at(config_path) {
            if next_cfg.discord.access_token.is_empty()
                && next_cfg.discord.refresh_token.is_empty()
                && !disk_cfg.discord.client_id.is_empty()
            {
                next_cfg.discord = disk_cfg.discord;
            }
            if next_cfg.autostart.is_none() {
                next_cfg.autostart = disk_cfg.autostart;
            }
        }
    }

    if dry_run {
        return Ok((source, None, next_cfg));
    }

    let pre_backup = if config_path.is_file() {
        Some(create_backup(config_path, "before-restore", None)?)
    } else {
        None
    };
    config::write_config_atomic_at(config_path, &next_cfg)?;
    Ok((source, pre_backup, next_cfg))
}
