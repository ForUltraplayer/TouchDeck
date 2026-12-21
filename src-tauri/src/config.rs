use crate::i18n::{self, detail, t, Text};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

/// DPAPI-encrypted Discord secrets, next to config.json in the data folder.
pub const DISCORD_SECRETS_FILE: &str = "discord_secrets.dat";
const DPAPI_ENTROPY: &[u8] = b"TouchDeck.discord";

static CONFIG_LOCK: Mutex<()> = Mutex::new(());
// User-facing message left by a config reset, handed to the UI once.
static CONFIG_NOTICE: Mutex<Option<String>> = Mutex::new(None);
// Last config bytes written by this process per normalized data directory, so the
// file watcher ignores our own saves without suppressing later external changes.
static SELF_SAVED: OnceLock<Mutex<HashMap<PathBuf, Vec<u8>>>> = OnceLock::new();
static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

fn normalize_dir_key(dir: &Path) -> PathBuf {
    fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

pub(crate) fn record_self_saved(dir: &Path, bytes: &[u8]) {
    let key = normalize_dir_key(dir);
    let map = SELF_SAVED.get_or_init(|| Mutex::new(HashMap::new()));
    map.lock().unwrap_or_else(|e| e.into_inner()).insert(key, bytes.to_vec());
}

pub(crate) fn clear_self_saved(dir: &Path) {
    let key = normalize_dir_key(dir);
    if let Some(map) = SELF_SAVED.get() {
        map.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
    }
}

pub(crate) fn consume_self_saved_if_matches(dir: &Path, bytes: &[u8]) -> bool {
    let key = normalize_dir_key(dir);
    let Some(map) = SELF_SAVED.get() else {
        return false;
    };
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    let matches = guard.get(&key).is_some_and(|saved| saved == bytes);
    if matches {
        guard.remove(&key);
    }
    matches
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowConfig {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub always_on_top: bool,
    pub desktop_layer: bool,
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GridConfig {
    pub columns: u32,
    pub rows: u32,
    pub cell_size: u32,
    pub gap: u32,
    pub border_radius: u32,
}

fn default_button_style() -> String {
    "solid".into()
}

fn default_true() -> bool {
    true
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeConfig {
    pub background_type: String, // "solid" | "gradient" | "image"
    pub background_color: String,
    pub background_opacity: u8, // 0..=100
    pub gradient_end_color: String,
    pub background_image: Option<String>,
    pub background_blur: u32,
    pub background_dim: u8, // 0..=100
    pub font_family: String,
    pub default_button_color: String,
    pub default_button_opacity: u8,
    #[serde(default = "default_button_style")]
    pub button_style: String, // "solid" | "glass" | "transparent"
    #[serde(default = "default_true")]
    pub auto_font_size: bool,
    #[serde(default = "default_true")]
    pub icon_rounded: bool,
}

// The secrets still deserialize so that plaintext values in older config.json
// files can be migrated, but they are never serialized: config.json, its backups,
// exports and the webview only get the client id and whether a secret is stored.
// They live in DISCORD_SECRETS_FILE, encrypted for the current Windows user.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordConfig {
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
}

impl Serialize for DiscordConfig {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut out = serializer.serialize_struct("DiscordConfig", 2)?;
        out.serialize_field("clientId", &self.client_id)?;
        out.serialize_field("clientSecretSet", &!self.client_secret.is_empty())?;
        out.end()
    }
}

impl DiscordConfig {
    fn has_secrets(&self) -> bool {
        !self.client_secret.is_empty() || !self.access_token.is_empty() || !self.refresh_token.is_empty()
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiscordSecrets {
    client_secret: String,
    access_token: String,
    refresh_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiStep {
    pub action: Box<ButtonAction>,
    #[serde(default)]
    pub delay_ms: u32,
}

// Action types and widget kinds this version understands. An action outside them (a type or
// widget kind from a newer version, or a multi tile with such a step) loads as Unsupported, so
// one tile from a newer config never resets the whole file. src/actionCompat.ts keeps the same lists.
const KNOWN_ACTION_TYPES: &[&str] = &[
    "app", "folder", "url", "media", "volume", "audio_device", "hotkey", "page", "multi", "discord", "widget",
    "deck_folder",
];

/// Levels of tile folders below a page (or the vault): a folder on a page is level 1, and a
/// folder at this level holds no further folders. sanitize_config moves deeper ones to the vault.
/// Each level nests the JSON three deeper (tile, action, slots), so the limit keeps a config well
/// inside serde_json's recursion limit (128); without one a deep file would fail to parse and
/// reset. src/deckFolder.ts holds the same number (checked by tests/deckFolder.test.ts).
pub const MAX_FOLDER_DEPTH: usize = 20;
// Schema version: v1 (<= 0.4.0) stored unused "#FFFFFF" on sys_stats tiles; v2 (0.4.1+)
// migrates those once to "" (default grey #94A3B8) so later explicit white picks stay white.
const CURRENT_CONFIG_VERSION: u32 = 2;
const KNOWN_WIDGET_KINDS: &[&str] = &["clock", "sys_stats", "now_playing", "stock", "data"];

fn is_unknown_action(raw: &serde_json::Value) -> bool {
    let text = |key: &str| raw.get(key).and_then(serde_json::Value::as_str);
    match text("type") {
        Some("widget") => text("kind").is_some_and(|kind| !KNOWN_WIDGET_KINDS.contains(&kind)),
        Some("multi") => raw
            .get("steps")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|steps| steps.iter().filter_map(|s| s.get("action")).any(is_unknown_action)),
        Some(kind) => !KNOWN_ACTION_TYPES.contains(&kind),
        // No type, or not text: left to the derived parser, which reports it as broken
        None => false,
    }
}

// The derive below (remote = "Self") gives inherent serialize/deserialize functions; the trait
// impls after the enum route Unsupported around them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self", tag = "type", rename_all = "snake_case")]
pub enum ButtonAction {
    App {
        exe: String,
        #[serde(default)]
        args: String,
        #[serde(default, rename = "workDir")]
        work_dir: String,
        #[serde(default, rename = "procName")]
        proc_name: String,
        #[serde(default, rename = "classHint")]
        class_hint: String,
        #[serde(default, rename = "titleHint")]
        title_hint: String,
        #[serde(default, rename = "toggleMinimize")]
        toggle_minimize: bool,
        #[serde(default, rename = "noWindowWait", skip_serializing_if = "is_false")]
        no_window_wait: bool,
    },
    Folder {
        path: String,
    },
    Url {
        url: String,
    },
    Media {
        command: String, // "play_pause" | "next" | "prev" | "stop"
    },
    Volume {
        command: String, // "up" | "down" | "mute"
        #[serde(default = "default_step")]
        step: u8,
        #[serde(default = "default_speaker")]
        target: String, // "speaker" | "mic"
    },
    AudioDevice {
        #[serde(default, rename = "deviceId")]
        device_id: Option<String>, // None = cycle output devices
    },
    Hotkey {
        keys: Vec<String>,
    },
    Page {
        #[serde(rename = "pageIndex")]
        page_index: usize,
    },
    Multi {
        steps: Vec<MultiStep>,
    },
    Discord {
        command: String, // "mute" | "deaf" | "disconnect"
    },
    Widget {
        kind: String, // "clock" | "sys_stats" | "now_playing" | "stock" | "data"
        #[serde(default)]
        metrics: Vec<String>,
        // Stock tiles only; validated by the stock module, so an unknown value never fails the config.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        market: Option<String>, // "krx" | "nas" | "nys" | "ams"
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symbol: Option<String>,
        // Data tile settings (rows, intervalMs, confirmed) and fields written by newer versions.
        // The frontend owns their shape; the data module validates every URL before a request,
        // so a malformed value here never fails the config and is written back unchanged.
        #[serde(flatten)]
        extra: serde_json::Map<String, serde_json::Value>,
    },
    /// A tile folder: a grid of its own tiles, opened in place on the deck (not to be confused
    /// with Folder, which opens a folder in Explorer). Tiles inside load like page tiles, so an
    /// unknown one stays Unsupported on its own and never fails the folder.
    DeckFolder {
        #[serde(default)]
        slots: HashMap<String, ButtonItem>,
        // Fields written by newer versions, kept and written back unchanged.
        #[serde(flatten)]
        extra: serde_json::Map<String, serde_json::Value>,
    },
    /// An action from a newer version, kept exactly as read (as a JSON value) and written back
    /// unchanged. It never runs; the UI shows it as a tile this version does not support.
    #[serde(skip)]
    Unsupported(serde_json::Value),
}

impl Serialize for ButtonAction {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ButtonAction::Unsupported(raw) => raw.serialize(serializer),
            known => ButtonAction::serialize(known, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ButtonAction {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        if is_unknown_action(&raw) {
            return Ok(ButtonAction::Unsupported(raw));
        }
        // A known type with broken fields still fails, as before
        ButtonAction::deserialize(raw).map_err(serde::de::Error::custom)
    }
}

/// A data tile from an imported file may point at URLs the user never saw. LibreHardwareMonitor
/// changes sensors and resets min/max on plain GETs, so imported data tiles stay stopped until
/// the user confirms their URLs in the editor; a missing flag already counts as unconfirmed.
pub fn unconfirm_data_tiles(cfg: &mut DeckConfig) {
    // A tile from a newer version (a folder of slots, say) may hold data tiles of its own; they
    // are found by shape so that version too sees them unconfirmed.
    fn visit_raw(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                let is_data_tile = map.get("type").and_then(serde_json::Value::as_str) == Some("widget")
                    && map.get("kind").and_then(serde_json::Value::as_str) == Some("data");
                if is_data_tile {
                    map.insert("confirmed".into(), false.into());
                }
                map.values_mut().for_each(visit_raw);
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(visit_raw),
            _ => {}
        }
    }
    fn visit(action: &mut ButtonAction) {
        match action {
            ButtonAction::Widget { kind, extra, .. } if kind == "data" => {
                extra.insert("confirmed".into(), false.into());
            }
            ButtonAction::Multi { steps } => steps.iter_mut().for_each(|s| visit(&mut s.action)),
            ButtonAction::DeckFolder { slots, .. } => slots.values_mut().for_each(|item| visit(&mut item.action)),
            ButtonAction::Unsupported(raw) => visit_raw(raw),
            _ => {}
        }
    }
    cfg.pages
        .iter_mut()
        .flat_map(|p| p.slots.values_mut())
        .chain(cfg.vault.iter_mut())
        .for_each(|item| visit(&mut item.action));
}

fn default_step() -> u8 {
    5
}

fn default_speaker() -> String {
    "speaker".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ButtonItem {
    pub id: String,
    pub label: String,
    pub show_label: bool,
    pub font_size: u32,
    pub text_color: String,
    pub bg_color: Option<String>,
    pub bg_opacity: Option<u8>,
    pub icon_path: Option<String>,
    #[serde(default)]
    pub badge: Option<String>,
    #[serde(default)]
    pub accent_color: Option<String>,
    pub action: ButtonAction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeckPage {
    pub id: String,
    pub name: String,
    pub slots: HashMap<String, ButtonItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeckConfig {
    pub version: u32,
    pub window: WindowConfig,
    pub grid: GridConfig,
    pub theme: ThemeConfig,
    pub pages: Vec<DeckPage>,
    #[serde(default)]
    pub vault: Vec<ButtonItem>,
    #[serde(default)]
    pub discord: DiscordConfig,
    #[serde(default = "default_true")]
    pub auto_check_update: bool,
    #[serde(default)]
    pub language: Option<String>, // "ko" | "en" | "ja"; None = follow Windows
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostart: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_page: Option<usize>,
}

impl Default for DeckConfig {
    fn default() -> Self {
        let mut page2_slots = HashMap::new();
        page2_slots.insert(
            "0".to_string(),
            ButtonItem {
                id: "btn-vol-down".into(),
                label: t(Text::LabelVolumeDown).into(),
                show_label: true,
                font_size: 13,
                text_color: "#FFFFFF".into(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::Volume {
                    command: "down".into(),
                    step: 5,
                    target: "speaker".into(),
                },
            },
        );
        page2_slots.insert(
            "1".to_string(),
            ButtonItem {
                id: "btn-vol-mute".into(),
                label: t(Text::LabelMute).into(),
                show_label: true,
                font_size: 13,
                text_color: "#FFFFFF".into(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::Volume {
                    command: "mute".into(),
                    step: 0,
                    target: "speaker".into(),
                },
            },
        );
        page2_slots.insert(
            "2".to_string(),
            ButtonItem {
                id: "btn-vol-up".into(),
                label: t(Text::LabelVolumeUp).into(),
                show_label: true,
                font_size: 13,
                text_color: "#FFFFFF".into(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::Volume {
                    command: "up".into(),
                    step: 5,
                    target: "speaker".into(),
                },
            },
        );
        page2_slots.insert(
            "3".to_string(),
            ButtonItem {
                id: "btn-mic-mute".into(),
                label: t(Text::LabelMic).into(),
                show_label: true,
                font_size: 13,
                text_color: "#FFFFFF".into(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::Volume {
                    command: "mute".into(),
                    step: 0,
                    target: "mic".into(),
                },
            },
        );
        page2_slots.insert(
            "4".to_string(),
            ButtonItem {
                id: "btn-audio-dev".into(),
                label: t(Text::LabelSwitchOutput).into(),
                show_label: true,
                font_size: 13,
                text_color: "#FFFFFF".into(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::AudioDevice { device_id: None },
            },
        );
        page2_slots.insert(
            "5".to_string(),
            ButtonItem {
                id: "btn-media-prev".into(),
                label: t(Text::LabelPrevTrack).into(),
                show_label: true,
                font_size: 13,
                text_color: "#FFFFFF".into(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::Media {
                    command: "prev".into(),
                },
            },
        );
        page2_slots.insert(
            "6".to_string(),
            ButtonItem {
                id: "btn-media-play".into(),
                label: t(Text::LabelPlayPause).into(),
                show_label: true,
                font_size: 13,
                text_color: "#FFFFFF".into(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::Media {
                    command: "play_pause".into(),
                },
            },
        );
        page2_slots.insert(
            "7".to_string(),
            ButtonItem {
                id: "btn-media-next".into(),
                label: t(Text::LabelNextTrack).into(),
                show_label: true,
                font_size: 13,
                text_color: "#FFFFFF".into(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::Media {
                    command: "next".into(),
                },
            },
        );
        page2_slots.insert(
            "8".to_string(),
            ButtonItem {
                id: "btn-widget-sys".into(),
                label: t(Text::LabelSystem).into(),
                show_label: true,
                font_size: 13,
                text_color: String::new(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::Widget {
                    kind: "sys_stats".into(),
                    metrics: vec!["cpu_pct".into(), "ram_pct".into()],
                    market: None,
                    symbol: None,
                    extra: Default::default(),
                },
            },
        );
        page2_slots.insert(
            "9".to_string(),
            ButtonItem {
                id: "btn-widget-clock".into(),
                label: t(Text::LabelClock).into(),
                show_label: true,
                font_size: 13,
                text_color: "#FFFFFF".into(),
                bg_color: None,
                bg_opacity: None,
                icon_path: None,
                badge: None,
                accent_color: None,
                action: ButtonAction::Widget {
                    kind: "clock".into(),
                    metrics: Vec::new(),
                    market: None,
                    symbol: None,
                    extra: Default::default(),
                },
            },
        );

        Self {
            version: CURRENT_CONFIG_VERSION,
            window: WindowConfig {
                x: None,
                y: None,
                always_on_top: false,
                desktop_layer: false,
                locked: false,
            },
            grid: GridConfig {
                columns: 5,
                rows: 4,
                cell_size: 128,
                gap: 10,
                border_radius: 14,
            },
            theme: ThemeConfig {
                background_type: "solid".into(),
                background_color: "#222429".into(),
                background_opacity: 84,
                gradient_end_color: "#14161B".into(),
                background_image: None,
                background_blur: 8,
                background_dim: 35,
                font_family: "Pretendard".into(),
                default_button_color: "#32353D".into(),
                default_button_opacity: 88,
                button_style: "solid".into(),
                auto_font_size: true,
                icon_rounded: true,
            },
            pages: vec![
                DeckPage {
                    id: "page-1".into(),
                    name: t(Text::PageMain).into(),
                    slots: HashMap::new(),
                },
                DeckPage {
                    id: "page-2".into(),
                    name: t(Text::PageMedia).into(),
                    slots: page2_slots,
                },
            ],
            vault: Vec::new(),
            discord: DiscordConfig::default(),
            auto_check_update: true,
            language: None,
            autostart: None,
            active_page: None,
        }
    }
}

pub fn resolve_default_config_path() -> Result<(PathBuf, bool), String> {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let portable_dir = exe_dir.join("data");
            let portable_flag = exe_dir.join("portable.flag");
            if portable_dir.exists() || portable_flag.exists() {
                return Ok((portable_dir.join("config.json"), true));
            }
        }
    }

    let appdata = std::env::var("APPDATA").map_err(|_| "APPDATA env not set".to_string())?;
    Ok((PathBuf::from(appdata).join("TouchDeck").join("config.json"), false))
}

pub fn get_data_dir() -> Result<PathBuf, String> {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let portable_dir = exe_dir.join("data");
            let portable_flag = exe_dir.join("portable.flag");
            if portable_dir.exists() || portable_flag.exists() {
                fs::create_dir_all(portable_dir.join("assets")).map_err(|e| e.to_string())?;
                return Ok(portable_dir);
            }
        }
    }

    let appdata = std::env::var("APPDATA").map_err(|_| "APPDATA env not set".to_string())?;
    let dir = PathBuf::from(appdata).join("TouchDeck");
    fs::create_dir_all(dir.join("assets")).map_err(|e| e.to_string())?;
    Ok(dir)
}

pub fn is_portable_mode() -> bool {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            return exe_dir.join("data").exists() || exe_dir.join("portable.flag").exists();
        }
    }
    false
}

// `slots` belong to a container at `depth` (0 = a page or the vault). A folder that would sit
// below MAX_FOLDER_DEPTH is taken out whole, with its tiles, and pushed to `lifted`.
fn lift_deep_folders(slots: &mut HashMap<String, ButtonItem>, depth: usize, lifted: &mut Vec<ButtonItem>) {
    // Slot keys in grid order, so moved folders land in the vault in a stable order
    let mut keys: Vec<String> = slots.keys().cloned().collect();
    keys.sort_by_key(|k| (k.parse::<u64>().unwrap_or(u64::MAX), k.clone()));
    for key in keys {
        if !matches!(slots[&key].action, ButtonAction::DeckFolder { .. }) {
            continue;
        }
        if depth >= MAX_FOLDER_DEPTH {
            lifted.extend(slots.remove(&key));
        } else if let Some(ButtonAction::DeckFolder { slots: inner, .. }) = slots.get_mut(&key).map(|i| &mut i.action) {
            lift_deep_folders(inner, depth + 1, lifted);
        }
    }
}

// Folders nested deeper than MAX_FOLDER_DEPTH (a hand-edited file, or a newer version that
// allows more) are neither a reason to reset the config nor dropped: each one moves to the
// vault with everything inside, where it counts from level 1 again and is checked in turn.
fn limit_folder_depth(cfg: &mut DeckConfig) {
    let mut lifted = Vec::new();
    for page in &mut cfg.pages {
        lift_deep_folders(&mut page.slots, 0, &mut lifted);
    }
    cfg.vault.append(&mut lifted);
    let mut i = 0;
    while i < cfg.vault.len() {
        if let ButtonAction::DeckFolder { slots, .. } = &mut cfg.vault[i].action {
            lift_deep_folders(slots, 1, &mut lifted);
        }
        cfg.vault.append(&mut lifted);
        i += 1;
    }
}

// One-time v1 -> v2 migration: v0.4.0 and earlier initialized sys_stats tiles with unused
// "#FFFFFF" textColor. Clear it to "" so titles keep the v0.4.0 grey (#94A3B8) default; a user
// who explicitly picks white in v0.4.1+ saves under version 2 and keeps "#FFFFFF".
fn migrate_v1_sys_stats_title_color(cfg: &mut DeckConfig) {
    fn visit(item: &mut ButtonItem) {
        match &mut item.action {
            ButtonAction::Widget { kind, .. } if kind == "sys_stats" => {
                let c = item.text_color.trim();
                if c.eq_ignore_ascii_case("#FFFFFF") || c.eq_ignore_ascii_case("#FFF") {
                    item.text_color.clear();
                }
            }
            ButtonAction::DeckFolder { slots, .. } => slots.values_mut().for_each(visit),
            _ => {}
        }
    }
    if cfg.version < CURRENT_CONFIG_VERSION {
        cfg.pages
            .iter_mut()
            .flat_map(|p| p.slots.values_mut())
            .chain(cfg.vault.iter_mut())
            .for_each(visit);
        cfg.version = CURRENT_CONFIG_VERSION;
    }
}

fn sanitize_config(mut cfg: DeckConfig) -> DeckConfig {
    cfg.grid.columns = cfg.grid.columns.clamp(2, 10);
    cfg.grid.rows = cfg.grid.rows.clamp(1, 8);
    cfg.grid.cell_size = cfg.grid.cell_size.clamp(60, 200);
    cfg.grid.gap = cfg.grid.gap.clamp(0, 32);
    if cfg.pages.is_empty() {
        cfg.pages = DeckConfig::default().pages;
    } else if cfg.pages[0].id.trim().is_empty() {
        cfg.pages[0].id = "page-1".into();
    }
    cfg.language = cfg
        .language
        .filter(|code| i18n::Lang::from_code(code).is_some());
    cfg.active_page = cfg
        .active_page
        .map(|idx| idx.min(cfg.pages.len().saturating_sub(1)));
    limit_folder_depth(&mut cfg);
    migrate_v1_sys_stats_title_color(&mut cfg);
    cfg
}

pub fn sanitize_config_value(cfg: DeckConfig) -> DeckConfig {
    sanitize_config(cfg)
}

pub fn strip_secrets_for_backup(bytes: &[u8]) -> Vec<u8> {
    strip_backup_secrets(bytes)
}

pub fn current_config_version() -> u32 {
    CURRENT_CONFIG_VERSION
}

pub fn known_action_types() -> &'static [&'static str] {
    KNOWN_ACTION_TYPES
}

pub fn known_widget_kinds() -> &'static [&'static str] {
    KNOWN_WIDGET_KINDS
}

pub(crate) fn write_file_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    // Per-process and per-write temp name so concurrent threads/processes never collide.
    let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!("{name}.{}.{seq}.tmp", std::process::id()));
    let dst_path = dir.join(name);
    let created = fs::File::create(&tmp_path).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = created {
        let _ = fs::remove_file(&tmp_path);
        return Err(e.to_string());
    }
    let mut attempt = 0u8;
    loop {
        match fs::rename(&tmp_path, &dst_path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let retryable = e.kind() == ErrorKind::PermissionDenied
                    || matches!(e.raw_os_error(), Some(5 | 32));
                if retryable && attempt < 5 {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    continue;
                }
                let _ = fs::remove_file(&tmp_path);
                return Err(e.to_string());
            }
        }
    }
}

// DPAPI with the current-user scope: only this Windows account on this PC can decrypt.
// `entropy` keeps one store's blobs from being decrypted as another's.
pub(crate) fn dpapi(input: &[u8], protect: bool, entropy: &[u8]) -> Result<Vec<u8>, String> {
    let data_in = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr() as *mut u8,
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy.len() as u32,
        pbData: entropy.as_ptr() as *mut u8,
    };
    let mut data_out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if protect {
            CryptProtectData(
                &data_in,
                PCWSTR::null(),
                Some(&entropy as *const _),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        } else {
            CryptUnprotectData(
                &data_in,
                None,
                Some(&entropy as *const _),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        }
        .map_err(|e| e.to_string())?;
        let out = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(data_out.pbData as _));
        Ok(out)
    }
}

// Without any secret the file is removed, so a cleared authorization leaves nothing behind.
fn save_discord_secrets(dir: &Path, dc: &DiscordConfig) -> Result<(), String> {
    if !dc.has_secrets() {
        return match fs::remove_file(dir.join(DISCORD_SECRETS_FILE)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let json = serde_json::to_vec(&DiscordSecrets {
        client_secret: dc.client_secret.clone(),
        access_token: dc.access_token.clone(),
        refresh_token: dc.refresh_token.clone(),
    })
    .map_err(|e| e.to_string())?;
    write_file_atomic(dir, DISCORD_SECRETS_FILE, &dpapi(&json, true, DPAPI_ENTROPY)?)
}

// A missing or undecryptable file (another Windows user or PC, e.g. a copied
// portable folder) leaves the secrets empty: Discord then needs a new
// authorization, and the rest of the config still loads.
pub(crate) fn fill_discord_secrets_in(dir: &Path, dc: &mut DiscordConfig) {
    let secrets = fs::read(dir.join(DISCORD_SECRETS_FILE))
        .ok()
        .and_then(|blob| dpapi(&blob, false, DPAPI_ENTROPY).ok())
        .and_then(|json| serde_json::from_slice::<DiscordSecrets>(&json).ok())
        .unwrap_or_default();
    dc.client_secret = secrets.client_secret;
    dc.access_token = secrets.access_token;
    dc.refresh_token = secrets.refresh_token;
}

fn fill_discord_secrets(dir: &Path, dc: &mut DiscordConfig) {
    fill_discord_secrets_in(dir, dc);
}

pub fn read_config_raw_at(path: &Path) -> Result<(Vec<u8>, DeckConfig), String> {
    let mut tries = 0u8;
    let bytes = loop {
        match fs::read(path) {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Err(format!("config file not found: {}", path.display()));
            }
            Err(e) => {
                let retryable = e.kind() == ErrorKind::PermissionDenied
                    || matches!(e.raw_os_error(), Some(5 | 32));
                if retryable && tries < 3 {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    continue;
                }
                return Err(detail(Text::ConfigReadFailed, e));
            }
        }
    };
    let mut cfg: DeckConfig =
        serde_json::from_slice(&bytes).map_err(|e| detail(Text::InvalidConfigJson, e))?;
    if !cfg.discord.has_secrets() && !cfg.discord.client_id.is_empty() {
        if let Some(dir) = path.parent() {
            fill_discord_secrets_in(dir, &mut cfg.discord);
        }
    }
    Ok((bytes, cfg))
}

pub fn write_config_atomic_at(path: &Path, cfg: &DeckConfig) -> Result<Vec<u8>, String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("invalid config file name: {}", path.display()))?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    write_file_atomic(dir, file_name, &json)?;
    Ok(json)
}

fn save_config_to_dir(dir: &Path, cfg: &DeckConfig) -> Result<(), String> {
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    // Secrets first: config.json no longer carries them, so a failed encryption
    // must stop the save before config.json is rewritten.
    save_discord_secrets(dir, &cfg.discord)?;
    record_self_saved(dir, json.as_bytes());
    if let Err(e) = write_file_atomic(dir, "config.json", json.as_bytes()) {
        clear_self_saved(dir);
        return Err(e);
    }
    Ok(())
}

// Backups accumulate next to config.json, so the plaintext Discord secrets of an
// older config.json are left out of them. Bytes that are not JSON at all cannot
// be redacted and are kept as they are.
fn strip_backup_secrets(bytes: &[u8]) -> Vec<u8> {
    let Ok(mut val) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return bytes.to_vec();
    };
    let Some(discord) = val.get_mut("discord").and_then(|d| d.as_object_mut()) else {
        return bytes.to_vec();
    };
    let removed = ["clientSecret", "accessToken", "refreshToken"]
        .iter()
        .filter(|key| discord.remove(**key).is_some())
        .count();
    if removed == 0 {
        return bytes.to_vec();
    }
    serde_json::to_vec_pretty(&val).unwrap_or_default()
}

// Writes `bytes` next to config.json as `config.json.<tag>-<unix_secs>`; an
// existing backup is never overwritten (same-second names get a numeric suffix).
fn write_config_backup(dir: &Path, tag: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut n = 0u32;
    loop {
        let path = dir.join(if n == 0 {
            format!("config.json.{tag}-{secs}")
        } else {
            format!("config.json.{tag}-{secs}-{n}")
        });
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(bytes)
                    .and_then(|_| f.sync_all())
                    .map_err(|e| e.to_string())?;
                return Ok(path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.to_string()),
        }
    }
}

// Returns the config plus a user-facing notice when a corrupt file was reset.
// A read failure on an existing file is an error and never overwrites it.
fn load_or_recover_config_in(dir: &Path) -> Result<(DeckConfig, Option<String>), String> {
    let cfg_path = dir.join("config.json");
    let mut tries = 0;
    let bytes = loop {
        match fs::read(&cfg_path) {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let def = DeckConfig::default();
                save_config_to_dir(dir, &def)?;
                return Ok((def, None));
            }
            Err(e) => {
                tries += 1;
                if tries >= 6 {
                    return Err(detail(Text::ConfigReadFailed, e));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    };
    match serde_json::from_slice::<DeckConfig>(&bytes) {
        Ok(mut cfg) => {
            let had_secrets = cfg.discord.has_secrets();
            let migrated = cfg.version < CURRENT_CONFIG_VERSION;
            if had_secrets {
                // config.json from before the encrypted store: move the plaintext secrets
                // into it and rewrite config.json without them. On failure the file stays
                // as it was and the secrets are still used from memory.
                let cfg = sanitize_config(cfg);
                let _ = save_config_to_dir(dir, &cfg);
                return Ok((cfg, None));
            }
            fill_discord_secrets(dir, &mut cfg.discord);
            let cfg = sanitize_config(cfg);
            if migrated {
                // Persist the v1 -> v2 schema bump without touching discord_secrets.dat.
                if let Ok(json) = serde_json::to_string_pretty(&cfg) {
                    record_self_saved(dir, json.as_bytes());
                    if write_file_atomic(dir, "config.json", json.as_bytes()).is_err() {
                        clear_self_saved(dir);
                    }
                }
            }
            Ok((cfg, None))
        }
        Err(_) => {
            let bak_path = write_config_backup(dir, "corrupt", &strip_backup_secrets(&bytes))
                .map_err(|e| detail(Text::ConfigCorruptBackupFailed, e))?;
            let def = DeckConfig::default();
            save_config_to_dir(dir, &def)?;
            Ok((def, Some(i18n::config_reset_notice(&bak_path))))
        }
    }
}

fn save_config_unlocked(cfg: &DeckConfig) -> Result<(), String> {
    let dir = get_data_dir()?;
    save_config_to_dir(&dir, cfg)
}

fn load_config_unlocked() -> Result<DeckConfig, String> {
    let dir = get_data_dir()?;
    let (cfg, notice) = load_or_recover_config_in(&dir)?;
    if let Some(notice) = notice {
        *CONFIG_NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(notice);
    }
    Ok(cfg)
}

pub fn load_config() -> Result<DeckConfig, String> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = load_config_unlocked()?;
    i18n::set_current(cfg.language.as_deref());
    Ok(cfg)
}

// Raw save without the UI merge; currently has no caller (imports go through
// `import_config_with_backup`, the UI through `save_config_from_ui`).
#[allow(dead_code)]
pub fn save_config(cfg: &DeckConfig) -> Result<(), String> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    save_config_unlocked(cfg)
}

pub fn save_config_from_ui(cfg: &DeckConfig) -> Result<(), String> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut merged = sanitize_config(cfg.clone());
    // An unreadable disk config aborts the save: writing without it would drop
    // the stored Discord secrets.
    let disk = load_config_unlocked()?;
    // The webview never receives the Discord secrets and changes this section only
    // through the Discord commands, so the stored section always wins.
    merged.discord = disk.discord;
    // Autostart is managed by its dedicated command, so UI saves never clobber it.
    merged.autostart = disk.autostart;
    save_config_unlocked(&merged)?;
    i18n::set_current(merged.language.as_deref());
    Ok(())
}

pub fn set_autostart_preference(enabled: bool) -> Result<(), String> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = load_config_unlocked()?;
    if cfg.autostart == Some(enabled) {
        return Ok(());
    }
    cfg.autostart = Some(enabled);
    save_config_unlocked(&cfg)
}

pub fn update_discord_config<F: FnOnce(&mut DiscordConfig)>(f: F) -> Result<DiscordConfig, String> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = load_config_unlocked()?;
    f(&mut cfg.discord);
    save_config_unlocked(&cfg)?;
    Ok(cfg.discord)
}

/// Read-only view of the stored Discord section for polling callers. Never
/// recovers, rewrites or backs up config.json; any failure yields `None`.
pub fn read_discord_config() -> Option<DiscordConfig> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = get_data_dir().ok()?;
    let bytes = fs::read(dir.join("config.json")).ok()?;
    let mut discord = serde_json::from_slice::<DeckConfig>(&bytes).ok()?.discord;
    // Plaintext secrets of a not yet migrated config.json are used as they are;
    // without a client id there is nothing to decrypt for.
    if !discord.has_secrets() && !discord.client_id.is_empty() {
        fill_discord_secrets(&dir, &mut discord);
    }
    Some(discord)
}

/// Returns the pending config-reset notice, if any, and clears it.
pub fn take_config_notice() -> Option<String> {
    CONFIG_NOTICE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn import_config_in<F: FnOnce(DeckConfig) -> DeckConfig>(
    dir: &Path,
    disk: DeckConfig,
    f: F,
) -> Result<DeckConfig, String> {
    let mut next = sanitize_config(f(disk.clone()));
    // An import without tokens (e.g. an exported file) keeps the stored Discord auth.
    if next.discord.access_token.is_empty()
        && next.discord.refresh_token.is_empty()
        && !disk.discord.client_id.is_empty()
    {
        next.discord = disk.discord;
    }
    if next.autostart.is_none() {
        next.autostart = disk.autostart;
    }
    let current = fs::read(dir.join("config.json")).map_err(|e| e.to_string())?;
    write_config_backup(dir, "before-import", &strip_backup_secrets(&current))
        .map_err(|e| detail(Text::ImportBackupFailed, e))?;
    save_config_to_dir(dir, &next)?;
    Ok(next)
}

/// Replaces the stored config with `f(current)`. The current config.json is
/// first copied to `config.json.before-import-<unix_secs>`; if that backup
/// cannot be written nothing is replaced.
pub fn import_config_with_backup<F: FnOnce(DeckConfig) -> DeckConfig>(
    f: F,
) -> Result<DeckConfig, String> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let disk = load_config_unlocked()?;
    let next = import_config_in(&get_data_dir()?, disk, f)?;
    i18n::set_current(next.language.as_deref());
    Ok(next)
}

pub fn copy_image_to_assets_in(
    dir: &Path,
    source_path: &str,
    prefix: &str,
) -> Result<String, String> {
    let src = Path::new(source_path);
    if !src.exists() {
        return Err(detail(Text::FileDoesNotExist, source_path));
    }
    if !src.is_file() {
        return Err(format!("not a file: {source_path}"));
    }
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_lowercase();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let safe_prefix: String = prefix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let assets_dir = dir.join("assets");
    fs::create_dir_all(&assets_dir).map_err(|e| e.to_string())?;
    let mut n = 0u32;
    let name = loop {
        let candidate = if n == 0 {
            format!("{safe_prefix}_{stamp}.{ext}")
        } else {
            format!("{safe_prefix}_{stamp}_{n}.{ext}")
        };
        if !assets_dir.join(&candidate).exists() {
            break candidate;
        }
        n += 1;
    };
    let dest = assets_dir.join(&name);
    fs::copy(src, &dest).map_err(|e| e.to_string())?;
    Ok(format!("assets/{name}"))
}

pub fn copy_image_to_assets(source_path: &str, prefix: &str) -> Result<String, String> {
    copy_image_to_assets_in(&get_data_dir()?, source_path, prefix)
}

pub fn resolve_asset_path_in(dir: &Path, rel_or_abs: &str) -> PathBuf {
    let p = Path::new(rel_or_abs);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        dir.join(p)
    }
}

pub fn resolve_asset_path(rel_or_abs: &str) -> Result<PathBuf, String> {
    Ok(resolve_asset_path_in(&get_data_dir()?, rel_or_abs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_config_clamps_grid_and_restores_empty_pages() {
        let mut cfg = DeckConfig::default();
        cfg.grid.columns = 99;
        cfg.grid.rows = 0;
        cfg.grid.cell_size = 10;
        cfg.grid.gap = 99;
        cfg.pages.clear();

        let out = sanitize_config(cfg);
        assert_eq!(out.grid.columns, 10);
        assert_eq!(out.grid.rows, 1);
        assert_eq!(out.grid.cell_size, 60);
        assert_eq!(out.grid.gap, 32);
        assert!(!out.pages.is_empty());
    }

    fn discord_with_secrets() -> DiscordConfig {
        DiscordConfig {
            client_id: "cid".into(),
            client_secret: "csec-plain".into(),
            access_token: "acc-plain".into(),
            refresh_token: "ref-plain".into(),
        }
    }

    fn assert_no_secret_text(bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        for secret in ["csec-plain", "acc-plain", "ref-plain"] {
            assert!(!text.contains(secret), "{secret} leaked into {text}");
        }
    }

    #[test]
    fn serialized_config_carries_only_client_id_and_secret_flag() {
        let mut cfg = DeckConfig::default();
        cfg.discord = discord_with_secrets();
        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(
            json["discord"],
            serde_json::json!({ "clientId": "cid", "clientSecretSet": true })
        );
        assert_no_secret_text(&serde_json::to_vec(&cfg).unwrap());

        // What the webview sends back deserializes without secrets.
        let back: DeckConfig = serde_json::from_value(json).unwrap();
        assert_eq!(back.discord.client_id, "cid");
        assert!(!back.discord.has_secrets());
        cfg.discord.client_secret.clear();
        assert_eq!(serde_json::to_value(&cfg).unwrap()["discord"]["clientSecretSet"], false);
    }

    #[test]
    fn dpapi_round_trips_and_rejects_other_data() {
        let blob = dpapi(b"secret", true, DPAPI_ENTROPY).unwrap();
        assert!(!blob.windows(6).any(|w| w == b"secret"));
        assert_eq!(dpapi(&blob, false, DPAPI_ENTROPY).unwrap(), b"secret");
        assert!(dpapi(&blob, false, b"TouchDeck.other").is_err());
        assert!(dpapi(b"not a dpapi blob", false, DPAPI_ENTROPY).is_err());
    }

    #[test]
    fn plaintext_secrets_migrate_to_encrypted_file() {
        let dir = test_dir("migrate");
        let mut legacy = serde_json::to_value(DeckConfig::default()).unwrap();
        legacy["discord"] = serde_json::json!({
            "clientId": "cid",
            "clientSecret": "csec-plain",
            "accessToken": "acc-plain",
            "refreshToken": "ref-plain"
        });
        fs::write(dir.join("config.json"), serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

        let (loaded, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert_eq!(loaded.discord.client_secret, "csec-plain");
        assert_eq!(loaded.discord.access_token, "acc-plain");
        assert_eq!(loaded.discord.refresh_token, "ref-plain");
        assert_no_secret_text(&fs::read(dir.join("config.json")).unwrap());
        let blob = fs::read(dir.join(DISCORD_SECRETS_FILE)).unwrap();
        assert_no_secret_text(&blob);

        // The rewritten config.json loads its secrets back from the encrypted file.
        let (reloaded, _) = load_or_recover_config_in(&dir).unwrap();
        assert_eq!(reloaded.discord.client_id, "cid");
        assert_eq!(reloaded.discord.refresh_token, "ref-plain");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn undecryptable_secrets_file_loads_config_without_secrets() {
        let dir = test_dir("undecryptable");
        let mut cfg = DeckConfig::default();
        cfg.pages[0].name = "kept".into();
        cfg.discord.client_id = "cid".into();
        save_config_to_dir(&dir, &cfg).unwrap();
        fs::write(dir.join(DISCORD_SECRETS_FILE), b"copied from another PC").unwrap();

        let (loaded, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert_eq!(loaded.pages[0].name, "kept");
        assert_eq!(loaded.discord.client_id, "cid");
        assert!(!loaded.discord.has_secrets());
        assert!(backups_in(&dir, "corrupt").is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_all_secrets_removes_the_file() {
        let dir = test_dir("clear");
        let mut cfg = DeckConfig::default();
        cfg.discord = discord_with_secrets();
        save_config_to_dir(&dir, &cfg).unwrap();
        assert!(dir.join(DISCORD_SECRETS_FILE).exists());

        cfg.discord.access_token.clear();
        cfg.discord.refresh_token.clear();
        save_config_to_dir(&dir, &cfg).unwrap();
        let (loaded, _) = load_or_recover_config_in(&dir).unwrap();
        assert_eq!(loaded.discord.client_secret, "csec-plain");
        assert!(loaded.discord.access_token.is_empty());

        cfg.discord.client_secret.clear();
        save_config_to_dir(&dir, &cfg).unwrap();
        assert!(!dir.join(DISCORD_SECRETS_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backups_leave_out_plaintext_secrets() {
        let mut legacy = serde_json::to_value(DeckConfig::default()).unwrap();
        legacy["discord"] = serde_json::json!({
            "clientId": "cid",
            "clientSecret": "csec-plain",
            "accessToken": "acc-plain"
        });
        let stripped = strip_backup_secrets(&serde_json::to_vec(&legacy).unwrap());
        assert_no_secret_text(&stripped);
        let back: serde_json::Value = serde_json::from_slice(&stripped).unwrap();
        assert_eq!(back["discord"]["clientId"], "cid");
        assert_eq!(back["grid"], legacy["grid"]);

        // Unchanged when there is nothing to strip or nothing parseable.
        let clean = serde_json::to_vec_pretty(&DeckConfig::default()).unwrap();
        assert_eq!(strip_backup_secrets(&clean), clean);
        assert_eq!(strip_backup_secrets(b"{not valid json"), b"{not valid json");
    }

    #[test]
    fn language_is_optional_and_sanitized_to_supported_codes() {
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        assert!(json["language"].is_null());

        // A config written before the field existed keeps loading.
        json.as_object_mut().unwrap().remove("language");
        let old: DeckConfig = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(old.language, None);

        json["language"] = "ja".into();
        let ja: DeckConfig = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(sanitize_config(ja).language.as_deref(), Some("ja"));

        json["language"] = "fr".into();
        let other: DeckConfig = serde_json::from_value(json).unwrap();
        assert_eq!(sanitize_config(other).language, None);
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "touchdeck_cfg_test_{name}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn backups_in(dir: &Path, tag: &str) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&format!("config.json.{tag}-")))
            })
            .collect()
    }

    #[test]
    fn load_or_recover_backs_up_corrupted_json_and_returns_default() {
        let dir = test_dir("corrupt");
        fs::write(dir.join("config.json"), "{not valid json").unwrap();

        let (loaded, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(!loaded.pages.is_empty());
        let backups = backups_in(&dir, "corrupt");
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), "{not valid json");
        let backup_name = backups[0].file_name().unwrap().to_str().unwrap();
        assert!(notice.unwrap().contains(backup_name));
        assert!(serde_json::from_slice::<DeckConfig>(&fs::read(dir.join("config.json")).unwrap()).is_ok());

        // A second reset in the same second must not overwrite the first backup.
        fs::write(dir.join("config.json"), "second corruption").unwrap();
        load_or_recover_config_in(&dir).unwrap();
        assert_eq!(backups_in(&dir, "corrupt").len(), 2);
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), "{not valid json");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_or_recover_leaves_valid_and_absent_config_without_backup_or_notice() {
        let dir = test_dir("valid");
        let (created, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert!(dir.join("config.json").exists());

        let mut cfg = created;
        cfg.pages[0].name = "kept".into();
        save_config_to_dir(&dir, &cfg).unwrap();
        let (loaded, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert_eq!(loaded.pages[0].name, "kept");
        assert!(backups_in(&dir, "corrupt").is_empty());
        // The atomic save leaves no temp file behind.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_or_recover_errors_without_writing_when_config_is_locked() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = test_dir("locked");
        let cfg_path = dir.join("config.json");
        fs::write(&cfg_path, "{not valid json").unwrap();
        // Deny reads but share write + delete, so an overwrite attempt would succeed
        // and the assertions below would catch it.
        let deny_read = || {
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0x2 | 0x4)
                .open(&cfg_path)
                .unwrap()
        };

        let lock = deny_read();
        assert!(load_or_recover_config_in(&dir).is_err());
        drop(lock);
        assert_eq!(fs::read_to_string(&cfg_path).unwrap(), "{not valid json");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        // The same lock does not stop a replace, so the check above is meaningful.
        let lock = deny_read();
        assert!(fs::read(&cfg_path).is_err());
        fs::write(dir.join("probe"), "probe").unwrap();
        assert!(fs::rename(dir.join("probe"), &cfg_path).is_ok());
        drop(lock);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_backs_up_current_config_and_keeps_disk_discord() {
        let dir = test_dir("import");
        let mut disk = DeckConfig::default();
        disk.discord.client_id = "cid".into();
        disk.discord.client_secret = "csec".into();
        disk.discord.access_token = "acc".into();
        save_config_to_dir(&dir, &disk).unwrap();
        let before = fs::read(dir.join("config.json")).unwrap();

        let mut imported = DeckConfig::default();
        imported.grid.columns = 99;
        imported.discord.client_id = "cid".into();
        let saved = import_config_in(&dir, disk, |_| imported).unwrap();

        assert_eq!(saved.grid.columns, 10);
        assert_eq!(saved.discord.client_secret, "csec");
        assert_eq!(saved.discord.access_token, "acc");
        let backups = backups_in(&dir, "before-import");
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), before);
        let (reloaded, _) = load_or_recover_config_in(&dir).unwrap();
        assert_eq!(reloaded.discord.access_token, "acc");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_backup_of_legacy_config_leaves_out_secrets() {
        let dir = test_dir("import_legacy");
        let mut legacy = serde_json::to_value(DeckConfig::default()).unwrap();
        legacy["discord"] = serde_json::json!({
            "clientId": "cid",
            "clientSecret": "csec-plain",
            "accessToken": "acc-plain",
            "refreshToken": "ref-plain"
        });
        fs::write(dir.join("config.json"), serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();
        // Keep the plaintext on disk, as if the migration had failed.
        let disk: DeckConfig = serde_json::from_value(legacy).unwrap();

        let saved = import_config_in(&dir, disk, |_| DeckConfig::default()).unwrap();
        assert_eq!(saved.discord.refresh_token, "ref-plain");
        let backups = backups_in(&dir, "before-import");
        assert_eq!(backups.len(), 1);
        assert_no_secret_text(&fs::read(&backups[0]).unwrap());
        assert_no_secret_text(&fs::read(dir.join("config.json")).unwrap());
        let (reloaded, _) = load_or_recover_config_in(&dir).unwrap();
        assert_eq!(reloaded.discord.access_token, "acc-plain");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stock_widget_fields_round_trip_and_older_widgets_still_load() {
        let stock = serde_json::json!({
            "type": "widget", "kind": "stock", "metrics": [], "market": "krx", "symbol": "005930"
        });
        let action: ButtonAction = serde_json::from_value(stock.clone()).unwrap();
        assert_eq!(serde_json::to_value(&action).unwrap(), stock);

        // A widget saved before the fields existed loads and is written back without them.
        let clock = serde_json::json!({ "type": "widget", "kind": "clock" });
        let action: ButtonAction = serde_json::from_value(clock).unwrap();
        assert_eq!(
            serde_json::to_value(&action).unwrap(),
            serde_json::json!({ "type": "widget", "kind": "clock", "metrics": [] })
        );

        // An unknown market is kept as text and never fails the config.
        let odd = serde_json::json!({ "type": "widget", "kind": "stock", "market": "xyz", "symbol": "?" });
        assert!(serde_json::from_value::<ButtonAction>(odd).is_ok());
    }

    fn data_tile(confirmed: Option<bool>) -> serde_json::Value {
        let mut tile = serde_json::json!({
            "type": "widget", "kind": "data", "metrics": [], "intervalMs": 5000,
            "rows": [{
                "label": "C.TMP", "url": "http://127.0.0.1:8085/Sensor?action=Get&id=%2Famdcpu%2F0%2Ftemperature%2F2",
                "pointer": "/value", "unit": "°C", "decimals": 1, "color": "#F472B6",
                "preset": { "source": "lhm", "sensorId": "/amdcpu/0/temperature/2" }
            }]
        });
        if let Some(c) = confirmed {
            tile["confirmed"] = c.into();
        }
        tile
    }

    #[test]
    fn data_tiles_and_unknown_widget_fields_round_trip_unchanged() {
        let tile = data_tile(Some(true));
        let action: ButtonAction = serde_json::from_value(tile.clone()).unwrap();
        assert_eq!(serde_json::to_value(&action).unwrap(), tile);
        // A row color is optional: rows saved before it existed load and save unchanged.
        let mut plain = tile.clone();
        plain["rows"][0].as_object_mut().unwrap().remove("color");
        let action: ButtonAction = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(serde_json::to_value(&action).unwrap(), plain);
        // The tag stays the tag: it never lands in the extra map and is written once.
        let ButtonAction::Widget { extra, .. } = &action else { panic!("not a widget") };
        assert!(!extra.contains_key("type") && !extra.contains_key("kind"));

        // A widget from a newer version keeps fields this build does not know.
        let future = serde_json::json!({
            "type": "widget", "kind": "graph", "metrics": ["cpu_pct"], "market": "krx",
            "plugin": { "id": "x", "nested": [1, 2.5, null] }, "flag": true
        });
        let action: ButtonAction = serde_json::from_value(future.clone()).unwrap();
        assert_eq!(serde_json::to_value(&action).unwrap(), future);

        // Malformed data tile fields never fail the config.
        let odd = serde_json::json!({ "type": "widget", "kind": "data", "rows": "not a list", "confirmed": "yes" });
        assert!(serde_json::from_value::<ButtonAction>(odd).is_ok());
    }

    #[test]
    fn hardware_tiles_of_both_versions_round_trip_through_the_config() {
        // The editor shows both as one "hardware" type; on disk they stay two kinds. 0.3.5 saved
        // the basic tile like this (cpu_temp included), 0.3.6 adds data tiles with row colors.
        let basic = serde_json::json!({ "type": "widget", "kind": "sys_stats", "metrics": ["cpu_pct", "cpu_temp", "gpu_temp"] });
        let slot = |id: &str, action: serde_json::Value| {
            serde_json::json!({
                "id": id, "label": "hw", "showLabel": true, "fontSize": 13, "textColor": "#fff",
                "bgColor": null, "bgOpacity": null, "iconPath": null, "action": action
            })
        };
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        json["pages"][0]["slots"]["0"] = slot("h1", basic.clone());
        json["pages"][0]["slots"]["1"] = slot("h2", data_tile(Some(true)));
        let cfg: DeckConfig = serde_json::from_value(json).unwrap();
        let out = serde_json::to_value(&cfg).unwrap();
        assert_eq!(out["pages"][0]["slots"]["0"]["action"], basic);
        assert_eq!(out["pages"][0]["slots"]["1"]["action"], data_tile(Some(true)));
        // Loading the saved file again changes nothing.
        let again: DeckConfig = serde_json::from_value(out.clone()).unwrap();
        assert_eq!(serde_json::to_value(&again).unwrap(), out);
    }

    #[test]
    fn unconfirm_data_tiles_resets_pages_vault_and_multi_steps_only_for_data_tiles() {
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        json["pages"][0]["slots"]["0"] = serde_json::json!({
            "id": "d1", "label": "d", "showLabel": true, "fontSize": 13, "textColor": "#fff",
            "bgColor": null, "bgOpacity": null, "iconPath": null, "action": data_tile(Some(true))
        });
        json["pages"][0]["slots"]["1"] = serde_json::json!({
            "id": "d2", "label": "d", "showLabel": true, "fontSize": 13, "textColor": "#fff",
            "bgColor": null, "bgOpacity": null, "iconPath": null,
            "action": { "type": "multi", "steps": [{ "action": data_tile(Some(true)), "delayMs": 0 }] }
        });
        json["vault"] = serde_json::json!([{
            "id": "d3", "label": "d", "showLabel": true, "fontSize": 13, "textColor": "#fff",
            "bgColor": null, "bgOpacity": null, "iconPath": null, "action": data_tile(None)
        }]);
        let mut cfg: DeckConfig = serde_json::from_value(json).unwrap();
        unconfirm_data_tiles(&mut cfg);
        let out = serde_json::to_value(&cfg).unwrap();
        assert_eq!(out["pages"][0]["slots"]["0"]["action"]["confirmed"], false);
        assert_eq!(out["pages"][0]["slots"]["1"]["action"]["steps"][0]["action"]["confirmed"], false);
        assert_eq!(out["vault"][0]["action"]["confirmed"], false);
        // Everything else of the tile is kept, and other widgets get no flag.
        assert_eq!(out["vault"][0]["action"]["rows"], data_tile(None)["rows"]);
        assert!(out["pages"][1]["slots"]["8"]["action"].get("confirmed").is_none());
    }

    fn slot(id: &str, action: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "id": id, "label": id, "showLabel": true, "fontSize": 13, "textColor": "#FFFFFF",
            "bgColor": null, "bgOpacity": null, "iconPath": null, "badge": null, "accentColor": null,
            "action": action
        })
    }

    // What a newer version may write: a container tile of an unknown type holding its own slots
    // (one of them a data tile), a widget kind without metrics, and a multi tile with a step of an
    // unknown type. deck_folder was this example until 0.4.0 made it a known type.
    fn future_actions() -> [serde_json::Value; 3] {
        [
            serde_json::json!({
                "type": "deck_carousel", "name": "Tools", "depth": 1,
                "slots": { "0": slot("in1", serde_json::json!({ "type": "url", "url": "https://example.com" })),
                           "1": slot("in2", data_tile(Some(true))) },
                "ratio": 0.5
            }),
            serde_json::json!({ "type": "widget", "kind": "graph", "series": [1, 2] }),
            serde_json::json!({
                "type": "multi",
                "steps": [{ "action": { "type": "media", "command": "next" }, "delayMs": 0 },
                          { "action": { "type": "macro", "keys": ["A"] }, "delayMs": 10 }]
            }),
        ]
    }

    #[test]
    fn unknown_actions_load_without_a_reset_and_are_written_back_as_read() {
        let dir = test_dir("unknown_actions");
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        let [folder, graph, multi] = future_actions();
        json["pages"][0]["slots"]["0"] = slot("f", folder.clone());
        json["pages"][0]["slots"]["1"] = slot("g", graph.clone());
        json["pages"][0]["slots"]["2"] = slot("u", serde_json::json!({ "type": "url", "url": "https://a.b" }));
        json["vault"] = serde_json::json!([slot("m", multi.clone())]);
        fs::write(dir.join("config.json"), serde_json::to_vec_pretty(&json).unwrap()).unwrap();

        let (cfg, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert!(backups_in(&dir, "corrupt").is_empty());
        let slots = &cfg.pages[0].slots;
        assert!(matches!(slots["0"].action, ButtonAction::Unsupported(_)));
        assert!(matches!(slots["1"].action, ButtonAction::Unsupported(_)));
        assert!(matches!(slots["2"].action, ButtonAction::Url { .. }));
        assert!(matches!(cfg.vault[0].action, ButtonAction::Unsupported(_)));

        save_config_to_dir(&dir, &cfg).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(saved["pages"][0]["slots"]["0"]["action"], folder);
        assert_eq!(saved["pages"][0]["slots"]["1"]["action"], graph);
        assert_eq!(saved["vault"][0]["action"], multi);
        assert_eq!(saved, json);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_known_actions_and_invalid_json_still_count_as_corrupt() {
        // A known type with a wrong field, and an action without a type, still fail as before.
        for bad in [
            serde_json::json!({ "type": "url" }),
            serde_json::json!({ "type": "page", "pageIndex": "two" }),
            serde_json::json!({ "url": "https://a.b" }),
            serde_json::json!({ "type": 5 }),
        ] {
            assert!(serde_json::from_value::<ButtonAction>(bad.clone()).is_err(), "{bad}");
        }
        let dir = test_dir("unknown_but_broken");
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        json["pages"][0]["slots"]["0"] = slot("f", serde_json::json!({ "type": "page", "pageIndex": "two" }));
        fs::write(dir.join("config.json"), serde_json::to_vec(&json).unwrap()).unwrap();
        let (_, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_some());
        assert_eq!(backups_in(&dir, "corrupt").len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsupported_actions_never_run_and_imports_unconfirm_data_tiles_inside_them() {
        let [folder, ..] = future_actions();
        let action: ButtonAction = serde_json::from_value(folder.clone()).unwrap();
        assert!(matches!(action, ButtonAction::Unsupported(_)));
        let mut cfg = DeckConfig::default();
        cfg.vault = vec![serde_json::from_value(slot("f", folder)).unwrap()];
        unconfirm_data_tiles(&mut cfg);
        let out = serde_json::to_value(&cfg).unwrap();
        let inner = &out["vault"][0]["action"]["slots"]["1"]["action"];
        assert_eq!(inner["confirmed"], false);
        assert_eq!(inner["rows"], data_tile(None)["rows"]);
        // Nothing else of the unknown tile changes.
        assert_eq!(out["vault"][0]["action"]["slots"]["0"], future_actions()[0]["slots"]["0"]);
        assert_eq!(out["vault"][0]["action"]["ratio"], 0.5);
    }

    #[test]
    fn autostart_is_optional_and_preserved_on_import_when_absent() {
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        assert!(json.get("autostart").is_none());

        // Older config without the field loads cleanly.
        let old: DeckConfig = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(old.autostart, None);

        json["autostart"] = true.into();
        let enabled: DeckConfig = serde_json::from_value(json).unwrap();
        assert_eq!(enabled.autostart, Some(true));

        let dir = test_dir("autostart_import");
        let mut disk = DeckConfig::default();
        disk.autostart = Some(true);
        save_config_to_dir(&dir, &disk).unwrap();

        let imported = DeckConfig::default();
        assert_eq!(imported.autostart, None);
        let saved = import_config_in(&dir, disk, |_| imported).unwrap();
        assert_eq!(saved.autostart, Some(true));
        let _ = fs::remove_dir_all(&dir);
    }
    fn folder(slots: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "type": "deck_folder", "slots": slots })
    }

    // A chain of `levels` folders, each holding a URL tile in slot 0 and the next folder in slot 1.
    fn folder_chain(levels: usize) -> serde_json::Value {
        let mut inner = serde_json::json!({ "0": slot("leaf", serde_json::json!({ "type": "url", "url": "https://deep" })) });
        for level in (1..=levels).rev() {
            let f = folder(inner);
            inner = serde_json::json!({
                "0": slot(&format!("u{level}"), serde_json::json!({ "type": "url", "url": format!("https://l{level}") })),
                "1": slot(&format!("f{level}"), f),
            });
        }
        inner["1"].clone()
    }

    fn count_tiles(items: &mut dyn Iterator<Item = &ButtonItem>) -> usize {
        items
            .map(|item| match &item.action {
                ButtonAction::DeckFolder { slots, .. } => 1 + count_tiles(&mut slots.values()),
                _ => 1,
            })
            .sum()
    }

    // Levels of folders from `item` down (0 when it is not a folder).
    fn folder_height(item: &ButtonItem) -> usize {
        match &item.action {
            ButtonAction::DeckFolder { slots, .. } => 1 + slots.values().map(folder_height).max().unwrap_or(0),
            _ => 0,
        }
    }

    #[test]
    fn folders_round_trip_with_nested_tiles_unknown_tiles_and_unknown_fields() {
        let dir = test_dir("folder_round_trip");
        let [carousel, graph, _] = future_actions();
        let tree = serde_json::json!({
            "type": "deck_folder", "autoReturn": "off", "future": { "x": [1, 2] },
            "slots": {
                "0": slot("in-url", serde_json::json!({ "type": "url", "url": "https://example.com" })),
                "1": slot("in-data", data_tile(Some(true))),
                "2": slot("in-graph", graph.clone()),
                "3": slot("in-sub", folder(serde_json::json!({ "4": slot("in-carousel", carousel.clone()) }))),
                "7": slot("in-page", serde_json::json!({ "type": "page", "pageIndex": 1 }))
            }
        });
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        json["pages"][0]["slots"]["0"] = slot("folder", tree.clone());
        json["vault"] = serde_json::json!([slot("vault-folder", folder(serde_json::json!({})))]);
        fs::write(dir.join("config.json"), serde_json::to_vec_pretty(&json).unwrap()).unwrap();

        let (cfg, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert!(backups_in(&dir, "corrupt").is_empty());
        let ButtonAction::DeckFolder { slots, extra } = &cfg.pages[0].slots["0"].action else {
            panic!("folder did not load as a folder")
        };
        // The folder stays a folder; only the unknown tiles inside become Unsupported.
        assert!(matches!(slots["0"].action, ButtonAction::Url { .. }));
        assert!(matches!(slots["1"].action, ButtonAction::Widget { .. }));
        assert!(matches!(slots["2"].action, ButtonAction::Unsupported(_)));
        assert!(matches!(slots["7"].action, ButtonAction::Page { page_index: 1 }));
        let ButtonAction::DeckFolder { slots: sub, .. } = &slots["3"].action else { panic!("nested folder") };
        assert!(matches!(sub["4"].action, ButtonAction::Unsupported(_)));
        assert!(!extra.contains_key("type") && !extra.contains_key("slots"));
        assert_eq!(extra["autoReturn"], "off");

        save_config_to_dir(&dir, &cfg).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(saved["pages"][0]["slots"]["0"]["action"], tree);
        assert_eq!(saved, json);
        // A folder written without slots loads as an empty folder.
        let bare: ButtonAction = serde_json::from_value(serde_json::json!({ "type": "deck_folder" })).unwrap();
        assert!(matches!(bare, ButtonAction::DeckFolder { ref slots, .. } if slots.is_empty()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_folders_and_broken_tiles_inside_folders_still_count_as_corrupt() {
        for bad in [
            serde_json::json!({ "type": "deck_folder", "slots": "not a map" }),
            serde_json::json!({ "type": "deck_folder", "slots": [1, 2] }),
            folder(serde_json::json!({ "0": slot("b", serde_json::json!({ "type": "url" })) })),
            folder(serde_json::json!({ "0": slot("b", folder(serde_json::json!({ "0": { "id": "no-label" } }))) })),
        ] {
            assert!(serde_json::from_value::<ButtonAction>(bad.clone()).is_err(), "{bad}");
        }
        let dir = test_dir("broken_folder");
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        json["pages"][0]["slots"]["0"] = slot("f", folder(serde_json::json!({ "0": slot("b", serde_json::json!({ "type": "page", "pageIndex": "two" })) })));
        fs::write(dir.join("config.json"), serde_json::to_vec(&json).unwrap()).unwrap();
        let (_, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_some());
        assert_eq!(backups_in(&dir, "corrupt").len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn folders_deeper_than_the_limit_move_to_the_vault_with_every_tile() {
        let max = MAX_FOLDER_DEPTH;
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        // Past twice the limit on a page (its moved part is still too deep once), 2 past it in the vault
        json["pages"][0]["slots"]["0"] = folder_chain(2 * max + 2);
        json["vault"] = serde_json::json!([folder_chain(max + 2)]);
        let cfg: DeckConfig = serde_json::from_value(json).unwrap();
        let before = count_tiles(&mut cfg.pages.iter().flat_map(|p| p.slots.values()).chain(cfg.vault.iter()));

        let out = sanitize_config(cfg);
        let after = count_tiles(&mut out.pages.iter().flat_map(|p| p.slots.values()).chain(out.vault.iter()));
        assert_eq!(before, after, "no tile may be lost");
        assert_eq!(folder_height(&out.pages[0].slots["0"]), MAX_FOLDER_DEPTH);
        assert!(out.vault.iter().all(|item| folder_height(item) <= MAX_FOLDER_DEPTH));
        // The vault's own chain stays first (levels 1..max kept). Then come the page chain's level
        // max + 1, the vault chain's level max + 1, and the page chain's level 2 * max + 1 (level
        // max + 1 of the moved part).
        let ids: Vec<String> = out.vault.iter().map(|i| i.id.clone()).collect();
        assert_eq!(ids, ["f1".to_string(), format!("f{}", max + 1), format!("f{}", max + 1), format!("f{}", 2 * max + 1)]);
        // Within limits nothing changes, and a second pass is a no-op.
        let again = sanitize_config(out.clone());
        assert_eq!(serde_json::to_value(&again).unwrap(), serde_json::to_value(&out).unwrap());
    }

    // Nesting depth of a JSON value, counted the way serde_json's recursion limit counts it
    fn json_depth(v: &serde_json::Value) -> usize {
        match v {
            serde_json::Value::Array(a) => 1 + a.iter().map(json_depth).max().unwrap_or(0),
            serde_json::Value::Object(o) => 1 + o.values().map(json_depth).max().unwrap_or(0),
            _ => 0,
        }
    }

    #[test]
    fn a_file_with_folders_at_the_limit_loads_and_saves_and_one_level_more_moves_to_the_vault() {
        let max = MAX_FOLDER_DEPTH;
        for (levels, page_height, vault_len) in [(max, max, 0), (max + 1, max, 1)] {
            let dir = test_dir(&format!("folder_limit_{levels}"));
            let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
            json["pages"][0]["slots"]["0"] = folder_chain(levels);
            // The deepest file the app may meet, with the IPC wrapper of save_config_cmd on top,
            // stays well inside serde_json's limit of 128.
            assert!(json_depth(&serde_json::json!({ "config": json })) < 100, "{levels} levels");
            fs::write(dir.join("config.json"), serde_json::to_vec_pretty(&json).unwrap()).unwrap();

            let (cfg, notice) = load_or_recover_config_in(&dir).unwrap();
            assert!(notice.is_none(), "{levels} levels: no reset");
            assert!(backups_in(&dir, "corrupt").is_empty());
            assert_eq!(folder_height(&cfg.pages[0].slots["0"]), page_height);
            assert_eq!(cfg.vault.len(), vault_len);

            save_config_to_dir(&dir, &cfg).unwrap();
            let (again, notice) = load_or_recover_config_in(&dir).unwrap();
            assert!(notice.is_none());
            assert_eq!(serde_json::to_value(&again).unwrap(), serde_json::to_value(&cfg).unwrap());
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn imports_unconfirm_data_tiles_inside_folders_and_unknown_tiles_in_folders() {
        let [carousel, ..] = future_actions();
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        json["pages"][0]["slots"]["0"] = slot("f", folder(serde_json::json!({
            "0": slot("d", data_tile(Some(true))),
            "1": slot("sub", folder(serde_json::json!({ "2": slot("d2", data_tile(Some(true))) }))),
            "3": slot("c", carousel),
        })));
        json["vault"] = serde_json::json!([slot("vf", folder(serde_json::json!({ "0": slot("d3", data_tile(None)) })))]);
        let mut cfg: DeckConfig = serde_json::from_value(json).unwrap();
        unconfirm_data_tiles(&mut cfg);
        let out = serde_json::to_value(&cfg).unwrap();
        let f = &out["pages"][0]["slots"]["0"]["action"]["slots"];
        assert_eq!(f["0"]["action"]["confirmed"], false);
        assert_eq!(f["1"]["action"]["slots"]["2"]["action"]["confirmed"], false);
        assert_eq!(f["3"]["action"]["slots"]["1"]["action"]["confirmed"], false);
        assert_eq!(out["vault"][0]["action"]["slots"]["0"]["action"]["confirmed"], false);
        assert_eq!(f["0"]["action"]["rows"], data_tile(None)["rows"]);
    }

    #[test]
    fn imports_with_deep_folders_keep_every_tile_and_unconfirm_data_tiles_inside() {
        let dir = test_dir("import_folders");
        save_config_to_dir(&dir, &DeckConfig::default()).unwrap();
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        let mut chain = folder_chain(MAX_FOLDER_DEPTH + 2);
        // A data tile in the last level, past the limit
        let mut at = &mut chain;
        for _ in 0..MAX_FOLDER_DEPTH + 1 {
            at = &mut at["action"]["slots"]["1"];
        }
        at["action"]["slots"]["2"] = slot("deep-data", data_tile(Some(true)));
        json["pages"][0]["slots"]["0"] = chain;
        let mut file: DeckConfig = serde_json::from_value(json).unwrap();
        let before = count_tiles(&mut file.pages.iter().flat_map(|p| p.slots.values()).chain(file.vault.iter()));
        // What import_config_file does before handing the file over
        unconfirm_data_tiles(&mut file);
        let saved = import_config_in(&dir, DeckConfig::default(), |_| file).unwrap();

        let after = count_tiles(&mut saved.pages.iter().flat_map(|p| p.slots.values()).chain(saved.vault.iter()));
        assert_eq!(before, after);
        assert_eq!(folder_height(&saved.pages[0].slots["0"]), MAX_FOLDER_DEPTH);
        assert_eq!(saved.vault.len(), 1);
        let disk: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();
        // Level max + 1 moved to the vault as level 1; the data tile sat one level below, now level 2
        let deep = &disk["vault"][0]["action"]["slots"]["1"]["action"]["slots"]["2"]["action"];
        assert_eq!(deep["kind"], "data");
        assert_eq!(deep["confirmed"], false);
        assert_eq!(backups_in(&dir, "before-import").len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_config_written_by_0_3_6_loads_and_saves_unchanged() {
        // The shape 0.3.6 writes: version 1, no folders, a data tile, a tile of a type 0.3.6 kept
        // as unknown, and a page tile. 0.4.1 bumps version 1 -> 2 and migrates only the unused
        // "#FFFFFF" textColor on sys_stats tiles to ""; every other tile stays identical.
        let dir = test_dir("from_0_3_6");
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        json["version"] = 1.into();
        json["pages"][1]["slots"]["8"]["textColor"] = "#FFFFFF".into();
        json["pages"][0]["slots"]["0"] = slot("a", serde_json::json!({
            "type": "app", "exe": "C:\\Windows\\notepad.exe", "args": "", "workDir": "", "procName": "notepad",
            "classHint": "", "titleHint": "", "toggleMinimize": false
        }));
        json["pages"][0]["slots"]["1"] = slot("d", data_tile(Some(true)));
        json["pages"][0]["slots"]["2"] = slot("p", serde_json::json!({ "type": "page", "pageIndex": 1 }));
        json["pages"][0]["slots"]["3"] = slot("x", future_actions()[0].clone());
        json["vault"] = serde_json::json!([slot("v", serde_json::json!({ "type": "folder", "path": "C:\\" }))]);
        json["language"] = "ko".into();
        assert_eq!(json["version"], 1);
        fs::write(dir.join("config.json"), serde_json::to_vec_pretty(&json).unwrap()).unwrap();

        let (cfg, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert_eq!(cfg.version, CURRENT_CONFIG_VERSION);
        assert_eq!(cfg.pages[1].slots["8"].text_color, "");
        save_config_to_dir(&dir, &cfg).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();
        let mut expected = json;
        expected["version"] = CURRENT_CONFIG_VERSION.into();
        expected["pages"][1]["slots"]["8"]["textColor"] = "".into();
        assert_eq!(saved, expected);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sys_stats_white_text_color_migrates_once_and_keeps_later_white_choice() {
        let dir = test_dir("sys_stats_migration");
        let sys_action = serde_json::json!({ "type": "widget", "kind": "sys_stats", "metrics": ["cpu_pct", "ram_pct"] });
        let mut custom_sys = slot("s-custom", sys_action.clone());
        custom_sys["textColor"] = "#38BDF8".into();
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        json["version"] = 1.into();
        json["pages"][0]["slots"]["0"] = slot("s-white", sys_action.clone());
        json["pages"][0]["slots"]["1"] = custom_sys;
        json["pages"][0]["slots"]["2"] = slot("u-white", serde_json::json!({ "type": "url", "url": "https://a.b" }));
        json["pages"][0]["slots"]["3"] = slot("f", folder(serde_json::json!({ "0": slot("s-nested", sys_action.clone()) })));
        json["vault"] = serde_json::json!([slot("s-vault", sys_action)]);
        fs::write(dir.join("config.json"), serde_json::to_vec_pretty(&json).unwrap()).unwrap();

        // First load migrates v1 -> v2 and clears "#FFFFFF" on all sys_stats tiles (pages, folders, vault)
        let (mut cfg, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert_eq!(cfg.version, 2);
        assert_eq!(cfg.pages[0].slots["0"].text_color, "");
        assert_eq!(cfg.pages[0].slots["1"].text_color, "#38BDF8");
        assert_eq!(cfg.pages[0].slots["2"].text_color, "#FFFFFF");
        if let ButtonAction::DeckFolder { slots, .. } = &cfg.pages[0].slots["3"].action {
            assert_eq!(slots["0"].text_color, "");
        } else {
            panic!("expected folder");
        }
        assert_eq!(cfg.vault[0].text_color, "");

        // Migration was persisted on disk; user now picks white "#FFFFFF" on a v2 config and saves
        cfg.pages[0].slots.get_mut("0").unwrap().text_color = "#FFFFFF".into();
        save_config_to_dir(&dir, &cfg).unwrap();

        // Reloading v2 must keep the user's explicit white choice
        let (reloaded, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert_eq!(reloaded.version, 2);
        assert_eq!(reloaded.pages[0].slots["0"].text_color, "#FFFFFF");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_action_no_window_wait_defaults_and_round_trips() {
        // Legacy app action without noWindowWait defaults to false and omits the field on serialize.
        let legacy: ButtonAction = serde_json::from_value(serde_json::json!({
            "type": "app",
            "exe": "C:\\Windows\\notepad.exe"
        }))
        .unwrap();
        assert!(matches!(legacy, ButtonAction::App { no_window_wait: false, .. }));
        let legacy_json = serde_json::to_value(&legacy).unwrap();
        assert!(legacy_json.get("noWindowWait").is_none());

        // Explicit false also deserializes to false and omits noWindowWait on serialize.
        let explicit_false: ButtonAction = serde_json::from_value(serde_json::json!({
            "type": "app",
            "exe": "C:\\Windows\\notepad.exe",
            "noWindowWait": false
        }))
        .unwrap();
        assert!(matches!(explicit_false, ButtonAction::App { no_window_wait: false, .. }));
        assert!(serde_json::to_value(&explicit_false).unwrap().get("noWindowWait").is_none());

        // Explicit true preserves noWindowWait: true across serialization.
        let immediate: ButtonAction = serde_json::from_value(serde_json::json!({
            "type": "app",
            "exe": "C:\\tools\\tapo-toggle-silent.exe",
            "noWindowWait": true
        }))
        .unwrap();
        assert!(matches!(immediate, ButtonAction::App { no_window_wait: true, .. }));
        assert_eq!(serde_json::to_value(&immediate).unwrap()["noWindowWait"], true);

        // Full DeckConfig save/reload keeps both legacy and immediate-launch app tiles intact.
        let dir = test_dir("app_no_window_wait");
        let mut json = serde_json::to_value(DeckConfig::default()).unwrap();
        json["pages"][0]["slots"]["0"] = slot(
            "legacy-app",
            serde_json::json!({
                "type": "app",
                "exe": "C:\\Windows\\notepad.exe",
                "args": "",
                "workDir": "",
                "procName": "notepad",
                "classHint": "",
                "titleHint": "",
                "toggleMinimize": false
            }),
        );
        json["pages"][0]["slots"]["1"] = slot(
            "silent-app",
            serde_json::json!({
                "type": "app",
                "exe": "C:\\tools\\tapo-toggle-silent.exe",
                "args": "--toggle",
                "workDir": "",
                "procName": "",
                "classHint": "",
                "titleHint": "",
                "toggleMinimize": false,
                "noWindowWait": true
            }),
        );
        fs::write(dir.join("config.json"), serde_json::to_vec_pretty(&json).unwrap()).unwrap();

        let (cfg, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert!(backups_in(&dir, "corrupt").is_empty());
        assert!(matches!(
            cfg.pages[0].slots["0"].action,
            ButtonAction::App { no_window_wait: false, .. }
        ));
        assert!(matches!(
            cfg.pages[0].slots["1"].action,
            ButtonAction::App { no_window_wait: true, .. }
        ));

        save_config_to_dir(&dir, &cfg).unwrap();
        let (reloaded, notice) = load_or_recover_config_in(&dir).unwrap();
        assert!(notice.is_none());
        assert!(backups_in(&dir, "corrupt").is_empty());
        assert!(matches!(
            reloaded.pages[0].slots["0"].action,
            ButtonAction::App { no_window_wait: false, .. }
        ));
        assert!(matches!(
            reloaded.pages[0].slots["1"].action,
            ButtonAction::App { no_window_wait: true, .. }
        ));
        let disk: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("config.json")).unwrap()).unwrap();
        assert!(disk["pages"][0]["slots"]["0"]["action"].get("noWindowWait").is_none());
        assert_eq!(disk["pages"][0]["slots"]["1"]["action"]["noWindowWait"], true);
        let _ = fs::remove_dir_all(&dir);
    }
}
