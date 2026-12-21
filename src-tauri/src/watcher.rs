// @file watcher.rs
// @brief Watches config.json for external edits (such as touchdeck-cli), debounces bursts,
//        suppresses self-saves and identical semantic payloads, ignores invalid JSON without
//        touching disk, and emits live reload events to the running TouchDeck window.

use crate::config::{self, DeckConfig};
use crate::i18n;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use windows::core::HSTRING;
use windows::Win32::Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
};
use windows::Win32::System::Threading::WaitForSingleObject;

const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(150);
const DEFAULT_MAX_WAIT: Duration = Duration::from_millis(500);
const IDLE_POLL_MS: u32 = 100;
const FALLBACK_POLL: Duration = Duration::from_millis(250);

struct WatcherState {
    last_raw: Option<Vec<u8>>,
    last_canonical: Option<Vec<u8>>,
}

impl WatcherState {
    fn from_dir(dir: &Path) -> Self {
        let Some(raw) = read_config_bytes(dir) else {
            return Self {
                last_raw: None,
                last_canonical: None,
            };
        };
        let last_canonical = parse_and_canonicalize(dir, &raw).map(|(_, canon)| canon);
        Self {
            last_raw: Some(raw),
            last_canonical,
        }
    }
}

fn read_config_bytes(dir: &Path) -> Option<Vec<u8>> {
    let path = dir.join("config.json");
    let mut tries = 0u8;
    loop {
        match fs::read(&path) {
            Ok(bytes) => return Some(bytes),
            Err(e) if e.kind() == ErrorKind::NotFound => return None,
            Err(_) if tries < 3 => {
                tries += 1;
                thread::sleep(Duration::from_millis(30));
            }
            Err(_) => return None,
        }
    }
}

fn canonicalize_value(val: serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::Object(map) => {
            let mut sorted: std::collections::BTreeMap<String, serde_json::Value> =
                std::collections::BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k, canonicalize_value(v));
            }
            let mut out = serde_json::Map::new();
            for (k, v) in sorted {
                out.insert(k, v);
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(canonicalize_value).collect())
        }
        other => other,
    }
}

fn parse_and_canonicalize(dir: &Path, raw: &[u8]) -> Option<(DeckConfig, Vec<u8>)> {
    let mut cfg: DeckConfig = serde_json::from_slice(raw).ok()?;
    if !cfg.discord.client_id.is_empty()
        && cfg.discord.client_secret.is_empty()
        && cfg.discord.access_token.is_empty()
        && cfg.discord.refresh_token.is_empty()
    {
        config::fill_discord_secrets_in(dir, &mut cfg.discord);
    }
    let sanitized = config::sanitize_config_value(cfg);
    // HashMap slot iteration order is randomized per map instance; sort keys via BTreeMap
    // so identical semantic configs always compare equal.
    let val = canonicalize_value(serde_json::to_value(&sanitized).ok()?);
    let canon = serde_json::to_vec(&val).ok()?;
    Some((sanitized, canon))
}

fn evaluate_change(dir: &Path, state: &mut WatcherState) -> Option<DeckConfig> {
    let raw = read_config_bytes(dir)?;
    if state.last_raw.as_deref() == Some(raw.as_slice()) {
        return None;
    }

    if config::consume_self_saved_if_matches(dir, &raw) {
        state.last_raw = Some(raw.clone());
        if let Some((_, canon)) = parse_and_canonicalize(dir, &raw) {
            state.last_canonical = Some(canon);
        }
        return None;
    }

    // Invalid or half-written JSON is ignored without modifying disk so the UI keeps running.
    let (cfg, canon) = parse_and_canonicalize(dir, &raw)?;
    state.last_raw = Some(raw);
    if state.last_canonical.as_deref() == Some(canon.as_slice()) {
        return None;
    }
    state.last_canonical = Some(canon);
    Some(cfg)
}

pub struct ConfigWatcher {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ConfigWatcher {
    pub fn start_with_callback(
        dir: PathBuf,
        debounce: Duration,
        on_reload: impl Fn(DeckConfig) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let max_wait = DEFAULT_MAX_WAIT.max(debounce);

        let handle = thread::spawn(move || {
            let mut state = WatcherState::from_dir(&dir);
            let filter = FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_LAST_WRITE
                | FILE_NOTIFY_CHANGE_SIZE;
            let watch_path = HSTRING::from(dir.as_os_str());
            let notif = unsafe { FindFirstChangeNotificationW(&watch_path, false, filter) };

            let Ok(handle) = notif else {
                // Fallback polling for filesystems where directory change notifications fail.
                while !stop_flag.load(Ordering::Relaxed) {
                    thread::sleep(FALLBACK_POLL);
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Some(cfg) = evaluate_change(&dir, &mut state) {
                        on_reload(cfg);
                    }
                }
                return;
            };

            if handle.is_invalid() || handle == INVALID_HANDLE_VALUE {
                while !stop_flag.load(Ordering::Relaxed) {
                    thread::sleep(FALLBACK_POLL);
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Some(cfg) = evaluate_change(&dir, &mut state) {
                        on_reload(cfg);
                    }
                }
                return;
            }

            let mut first_change: Option<Instant> = None;
            let mut last_change: Option<Instant> = None;

            while !stop_flag.load(Ordering::Relaxed) {
                let wait_ms = match (first_change, last_change) {
                    (Some(first), Some(last)) => {
                        let rem_debounce = debounce.saturating_sub(last.elapsed());
                        let rem_max = max_wait.saturating_sub(first.elapsed());
                        rem_debounce
                            .min(rem_max)
                            .as_millis()
                            .clamp(1, IDLE_POLL_MS as u128) as u32
                    }
                    _ => IDLE_POLL_MS,
                };

                let waited = unsafe { WaitForSingleObject(handle, wait_ms) };
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }

                if waited == WAIT_OBJECT_0 {
                    let now = Instant::now();
                    if first_change.is_none() {
                        first_change = Some(now);
                    }
                    last_change = Some(now);
                    if unsafe { FindNextChangeNotification(handle) }.is_err() {
                        break;
                    }
                }

                if let (Some(first), Some(last)) = (first_change, last_change) {
                    if last.elapsed() >= debounce || first.elapsed() >= max_wait {
                        first_change = None;
                        last_change = None;
                        if let Some(cfg) = evaluate_change(&dir, &mut state) {
                            on_reload(cfg);
                        }
                    }
                }
            }

            let _ = unsafe { FindCloseChangeNotification(handle) };
        });

        Self {
            stop,
            handle: Some(handle),
        }
    }

    pub fn start_for_app(app: AppHandle) -> Option<Self> {
        let dir = config::get_data_dir().ok()?;
        Some(Self::start_with_callback(dir, DEFAULT_DEBOUNCE, move |cfg| {
            i18n::set_current(cfg.language.as_deref());
            crate::refresh_tray_labels(&app);
            let _ = app.emit("config-reloaded", &cfg);
        }))
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "touchdeck_watcher_test_{name}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_cfg(dir: &Path, cfg: &DeckConfig) -> Vec<u8> {
        config::write_config_atomic_at(&dir.join("config.json"), cfg).unwrap()
    }

    #[test]
    fn external_atomic_write_triggers_reload() {
        let dir = test_dir("external");
        let mut cfg = DeckConfig::default();
        write_cfg(&dir, &cfg);

        let (tx, rx) = mpsc::channel();
        let watcher = ConfigWatcher::start_with_callback(dir.clone(), Duration::from_millis(60), move |c| {
            let _ = tx.send(c);
        });
        thread::sleep(Duration::from_millis(120));

        cfg.pages[0].name = "Updated".into();
        write_cfg(&dir, &cfg);

        let reloaded = rx.recv_timeout(Duration::from_secs(3)).expect("expected reload");
        assert_eq!(reloaded.pages[0].name, "Updated");

        drop(watcher);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rapid_writes_debounce_to_latest_state() {
        let dir = test_dir("debounce");
        let mut cfg = DeckConfig::default();
        write_cfg(&dir, &cfg);

        let (tx, rx) = mpsc::channel();
        let watcher = ConfigWatcher::start_with_callback(dir.clone(), Duration::from_millis(120), move |c| {
            let _ = tx.send(c);
        });
        thread::sleep(Duration::from_millis(100));

        for idx in 1..=4 {
            cfg.pages[0].name = format!("Burst-{idx}");
            write_cfg(&dir, &cfg);
            thread::sleep(Duration::from_millis(20));
        }

        let first = rx.recv_timeout(Duration::from_secs(3)).expect("expected debounced reload");
        assert_eq!(first.pages[0].name, "Burst-4");
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());

        drop(watcher);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn self_save_is_suppressed_while_later_external_changes_and_reverts_fire() {
        let dir = test_dir("self_save");
        let mut cfg = DeckConfig::default();
        cfg.pages[0].name = "Initial".into();
        write_cfg(&dir, &cfg);

        let (tx, rx) = mpsc::channel();
        let watcher = ConfigWatcher::start_with_callback(dir.clone(), Duration::from_millis(60), move |c| {
            let _ = tx.send(c);
        });
        thread::sleep(Duration::from_millis(120));

        cfg.pages[0].name = "SelfSaved".into();
        let bytes = serde_json::to_vec_pretty(&cfg).unwrap();
        config::record_self_saved(&dir, &bytes);
        config::write_file_atomic(&dir, "config.json", &bytes).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(350)).is_err(), "self-save must be ignored");

        cfg.pages[0].name = "External".into();
        write_cfg(&dir, &cfg);
        let ext = rx.recv_timeout(Duration::from_secs(3)).expect("external edit must reload");
        assert_eq!(ext.pages[0].name, "External");

        cfg.pages[0].name = "SelfSaved".into();
        write_cfg(&dir, &cfg);
        let reverted = rx.recv_timeout(Duration::from_secs(3)).expect("revert must reload");
        assert_eq!(reverted.pages[0].name, "SelfSaved");

        drop(watcher);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_json_is_ignored_without_reset_and_recovers_on_valid_write() {
        let dir = test_dir("invalid");
        let mut cfg = DeckConfig::default();
        cfg.pages[0].name = "Good".into();
        write_cfg(&dir, &cfg);

        let (tx, rx) = mpsc::channel();
        let watcher = ConfigWatcher::start_with_callback(dir.clone(), Duration::from_millis(60), move |c| {
            let _ = tx.send(c);
        });
        thread::sleep(Duration::from_millis(120));

        fs::write(dir.join("config.json"), "{broken json").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(350)).is_err());
        assert_eq!(fs::read_to_string(dir.join("config.json")).unwrap(), "{broken json");

        cfg.pages[0].name = "Recovered".into();
        write_cfg(&dir, &cfg);
        let recovered = rx.recv_timeout(Duration::from_secs(3)).expect("recovery write must reload");
        assert_eq!(recovered.pages[0].name, "Recovered");

        drop(watcher);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn whitespace_only_change_does_not_reload() {
        let dir = test_dir("whitespace");
        let cfg = DeckConfig::default();
        write_cfg(&dir, &cfg);

        let (tx, rx) = mpsc::channel();
        let watcher = ConfigWatcher::start_with_callback(dir.clone(), Duration::from_millis(60), move |c| {
            let _ = tx.send(c);
        });
        thread::sleep(Duration::from_millis(120));

        let compact = serde_json::to_vec(&cfg).unwrap();
        config::write_file_atomic(&dir, "config.json", &compact).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(350)).is_err());

        drop(watcher);
        let _ = fs::remove_dir_all(&dir);
    }
}
