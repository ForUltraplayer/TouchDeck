// @file ops.rs
// @brief Domain operations for touchdeck-cli: config, page, tile (with nested deck folders),
//        icon, and backup management sharing config.rs and stock.rs schemas directly.

use crate::cli::backup;
use crate::config::{
    self, ButtonAction, ButtonItem, DeckConfig, DeckPage, MultiStep, MAX_FOLDER_DEPTH,
};
use crate::i18n;
use crate::stock;
use crate::win_media;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const EXIT_OK: i32 = 0;
pub const EXIT_RUNTIME: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_VALIDATION: i32 = 3;
pub const EXIT_NOT_FOUND: i32 = 4;
pub const EXIT_CONFLICT: i32 = 5;

const ALLOWED_ICON_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "ico", "bmp", "gif", "svg"];
const ALLOWED_MEDIA_CMDS: &[&str] = &["play_pause", "next", "prev", "stop"];
const ALLOWED_VOLUME_CMDS: &[&str] = &["up", "down", "mute"];
const ALLOWED_VOLUME_TARGETS: &[&str] = &["speaker", "mic"];
const ALLOWED_DISCORD_CMDS: &[&str] = &["mute", "deaf", "disconnect"];
const ALLOWED_BG_TYPES: &[&str] = &["solid", "gradient", "image"];
const ALLOWED_BUTTON_STYLES: &[&str] = &["solid", "glass", "transparent"];

static ID_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct CliError {
    pub exit_code: i32,
    pub code: &'static str,
    pub message: String,
    pub details: Option<Value>,
}

impl CliError {
    pub fn usage(msg: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_USAGE,
            code: "USAGE_ERROR",
            message: msg.into(),
            details: None,
        }
    }

    pub fn validation(msg: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_VALIDATION,
            code: "VALIDATION_ERROR",
            message: msg.into(),
            details: None,
        }
    }

    pub fn validation_with(msg: impl Into<String>, details: Value) -> Self {
        Self {
            exit_code: EXIT_VALIDATION,
            code: "VALIDATION_ERROR",
            message: msg.into(),
            details: Some(details),
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_NOT_FOUND,
            code: "NOT_FOUND",
            message: msg.into(),
            details: None,
        }
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_CONFLICT,
            code: "CONFLICT",
            message: msg.into(),
            details: None,
        }
    }

    pub fn runtime(msg: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_RUNTIME,
            code: "RUNTIME_ERROR",
            message: msg.into(),
            details: None,
        }
    }
}

pub struct ExecContext {
    pub config_path: PathBuf,
    pub is_portable: bool,
    pub dry_run: bool,
}

impl ExecContext {
    pub fn data_dir(&self) -> PathBuf {
        self.config_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    }
}

pub struct OpOutcome {
    pub command: String,
    pub backup_path: Option<String>,
    pub data: Value,
    pub human: String,
    pub exit_code: i32,
}

#[derive(Debug, Clone)]
pub struct ParsedArgs {
    pub positionals: Vec<String>,
    flags: Map<String, Value>,
    multi_flags: HashMap<String, Vec<String>>,
}

impl ParsedArgs {
    pub fn new(
        positionals: Vec<String>,
        flags: HashMap<String, Vec<String>>,
    ) -> Self {
        let mut obj = Map::new();
        for (k, vals) in &flags {
            if let Some(last) = vals.last() {
                obj.insert(k.clone(), Value::String(last.clone()));
            }
        }
        Self {
            positionals,
            flags: obj,
            multi_flags: flags,
        }
    }

    pub fn has(&self, key: &str) -> bool {
        self.flags.contains_key(key)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        self.flags.get(key).and_then(Value::as_str)
    }

    pub fn multi(&self, key: &str) -> &[String] {
        self.multi_flags.get(key).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn flag_bool(&self, key: &str) -> Result<Option<bool>, CliError> {
        let Some(raw) = self.str(key) else {
            return Ok(None);
        };
        if raw.is_empty() {
            return Ok(Some(true));
        }
        match raw.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(Some(true)),
            "false" | "0" | "no" | "off" => Ok(Some(false)),
            _ => Err(CliError::usage(format!(
                "invalid boolean for --{key}: {raw} (expected true/false)"
            ))),
        }
    }

    pub fn parse_u32(&self, key: &str) -> Result<Option<u32>, CliError> {
        match self.str(key) {
            None => Ok(None),
            Some(v) => v
                .parse::<u32>()
                .map(Some)
                .map_err(|_| CliError::usage(format!("invalid integer for --{key}: {v}"))),
        }
    }

    pub fn parse_u8(&self, key: &str) -> Result<Option<u8>, CliError> {
        match self.str(key) {
            None => Ok(None),
            Some(v) => v
                .parse::<u8>()
                .map(Some)
                .map_err(|_| CliError::usage(format!("invalid integer (0..255) for --{key}: {v}"))),
        }
    }

    pub fn parse_i32(&self, key: &str) -> Result<Option<i32>, CliError> {
        match self.str(key) {
            None => Ok(None),
            Some(v) => v
                .parse::<i32>()
                .map(Some)
                .map_err(|_| CliError::usage(format!("invalid integer for --{key}: {v}"))),
        }
    }

    pub fn parse_usize(&self, key: &str) -> Result<Option<usize>, CliError> {
        match self.str(key) {
            None => Ok(None),
            Some(v) => v
                .parse::<usize>()
                .map(Some)
                .map_err(|_| CliError::usage(format!("invalid non-negative integer for --{key}: {v}"))),
        }
    }

    pub fn reject_unknown(&self, allowed: &[&str]) -> Result<(), CliError> {
        for key in self.flags.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(CliError::usage(format!("unknown option: --{key}")));
            }
        }
        Ok(())
    }
}

fn new_id(prefix: &str) -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{ms}-{seq}")
}

fn read_config_strict(path: &Path) -> Result<(Vec<u8>, DeckConfig), CliError> {
    if !path.exists() {
        return Err(CliError::not_found(format!(
            "config file not found: {}",
            path.display()
        )));
    }
    config::read_config_raw_at(path).map_err(|e| {
        if e.contains("config file not found") {
            CliError::not_found(e)
        } else {
            CliError::validation(e)
        }
    })
}

fn mutate_config<F>(ctx: &ExecContext, command: &str, f: F) -> Result<(Option<String>, Value), CliError>
where
    F: FnOnce(&mut DeckConfig) -> Result<Value, CliError>,
{
    let (_, mut cfg) = read_config_strict(&ctx.config_path)?;
    let data = f(&mut cfg)?;
    let sanitized = config::sanitize_config_value(cfg);
    if ctx.dry_run {
        return Ok((None, data));
    }
    let bak = backup::create_backup(&ctx.config_path, "auto", None)
        .map_err(|e| CliError::runtime(format!("auto-backup failed before {command}: {e}")))?;
    config::write_config_atomic_at(&ctx.config_path, &sanitized).map_err(CliError::runtime)?;
    Ok((Some(bak.path), data))
}

fn sorted_slot_keys(slots: &HashMap<String, ButtonItem>) -> Vec<String> {
    let mut keys: Vec<String> = slots.keys().cloned().collect();
    keys.sort_by_key(|k| (k.parse::<u64>().unwrap_or(u64::MAX), k.clone()));
    keys
}

fn first_free_slot(slots: &HashMap<String, ButtonItem>, total: usize) -> Option<usize> {
    (0..total).find(|i| !slots.contains_key(&i.to_string()))
}

fn grid_capacity(cfg: &DeckConfig) -> usize {
    (cfg.grid.columns as usize).saturating_mul(cfg.grid.rows as usize)
}

fn resolve_page_index(pages: &[DeckPage], spec: &str) -> Result<usize, CliError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(CliError::usage("page specifier must not be empty"));
    }
    if let Some(idx) = pages.iter().position(|p| p.id == trimmed) {
        return Ok(idx);
    }
    if let Ok(idx) = trimmed.parse::<usize>() {
        if idx < pages.len() {
            return Ok(idx);
        }
        return Err(CliError::not_found(format!(
            "page index {idx} out of range (page count: {})",
            pages.len()
        )));
    }
    let exact: Vec<usize> = pages
        .iter()
        .enumerate()
        .filter(|(_, p)| p.name == trimmed)
        .map(|(i, _)| i)
        .collect();
    match exact.len() {
        1 => return Ok(exact[0]),
        n if n > 1 => {
            return Err(CliError::usage(format!(
                "page name '{trimmed}' is ambiguous ({n} matches); specify page id or index"
            )));
        }
        _ => {}
    }
    let lower = trimmed.to_lowercase();
    let fold: Vec<usize> = pages
        .iter()
        .enumerate()
        .filter(|(_, p)| p.name.to_lowercase() == lower)
        .map(|(i, _)| i)
        .collect();
    match fold.len() {
        1 => Ok(fold[0]),
        n if n > 1 => Err(CliError::usage(format!(
            "page name '{trimmed}' is ambiguous ({n} matches); specify page id or index"
        ))),
        _ => Err(CliError::not_found(format!("page not found: '{trimmed}'"))),
    }
}

fn parse_folder_segments(spec: Option<&str>) -> Vec<String> {
    let Some(raw) = spec else {
        return Vec::new();
    };
    raw.split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn resolve_folder_slot_key(
    slots: &HashMap<String, ButtonItem>,
    seg: &str,
) -> Result<String, CliError> {
    if let Some(item) = slots.get(seg) {
        if matches!(item.action, ButtonAction::DeckFolder { .. }) {
            return Ok(seg.to_string());
        }
        return Err(CliError::validation(format!(
            "slot '{seg}' is not a deck_folder tile"
        )));
    }
    let matches: Vec<&String> = slots
        .iter()
        .filter(|(_, item)| {
            item.id == seg && matches!(item.action, ButtonAction::DeckFolder { .. })
        })
        .map(|(k, _)| k)
        .collect();
    match matches.len() {
        1 => Ok(matches[0].clone()),
        n if n > 1 => Err(CliError::usage(format!(
            "folder id '{seg}' is ambiguous ({n} matches); use slot key"
        ))),
        _ => Err(CliError::not_found(format!("folder not found: '{seg}'"))),
    }
}

fn resolve_folder_path(
    page: &DeckPage,
    raw_folder: Option<&str>,
) -> Result<Vec<String>, CliError> {
    let segs = parse_folder_segments(raw_folder);
    let mut cur = &page.slots;
    let mut resolved = Vec::with_capacity(segs.len());
    for seg in segs {
        let key = resolve_folder_slot_key(cur, &seg)?;
        let Some(ButtonAction::DeckFolder { slots, .. }) = cur.get(&key).map(|i| &i.action) else {
            return Err(CliError::not_found(format!("folder not found: '{seg}'")));
        };
        resolved.push(key);
        cur = slots;
    }
    Ok(resolved)
}

fn slots_at<'a>(
    page: &'a DeckPage,
    path: &[String],
) -> Result<&'a HashMap<String, ButtonItem>, CliError> {
    let mut cur = &page.slots;
    for key in path {
        match cur.get(key).map(|i| &i.action) {
            Some(ButtonAction::DeckFolder { slots, .. }) => cur = slots,
            _ => return Err(CliError::not_found(format!("folder slot not found: '{key}'"))),
        }
    }
    Ok(cur)
}

fn slots_at_mut<'a>(
    page: &'a mut DeckPage,
    path: &[String],
) -> Result<&'a mut HashMap<String, ButtonItem>, CliError> {
    let mut cur = &mut page.slots;
    for key in path {
        match cur.get_mut(key).map(|i| &mut i.action) {
            Some(ButtonAction::DeckFolder { slots, .. }) => cur = slots,
            _ => return Err(CliError::not_found(format!("folder slot not found: '{key}'"))),
        }
    }
    Ok(cur)
}

fn folder_height(item: &ButtonItem) -> usize {
    match &item.action {
        ButtonAction::DeckFolder { slots, .. } => {
            1 + slots.values().map(folder_height).max().unwrap_or(0)
        }
        _ => 0,
    }
}

fn fits_at_depth(item: &ButtonItem, depth: usize) -> bool {
    depth + folder_height(item) <= MAX_FOLDER_DEPTH
}

fn is_inside_own_tree(
    target_page: usize,
    target_path: &[String],
    src_page: usize,
    src_path: &[String],
    src_slot: &str,
) -> bool {
    if target_page != src_page || target_path.len() < src_path.len() + 1 {
        return false;
    }
    src_path
        .iter()
        .enumerate()
        .all(|(i, k)| target_path[i] == *k)
        && target_path[src_path.len()] == src_slot
}

fn remap_page_actions<F>(cfg: &mut DeckConfig, f: &F)
where
    F: Fn(usize) -> usize,
{
    fn visit_action<F: Fn(usize) -> usize>(action: &mut ButtonAction, f: &F) {
        match action {
            ButtonAction::Page { page_index } => *page_index = f(*page_index),
            ButtonAction::Multi { steps } => {
                for step in steps {
                    visit_action(&mut step.action, f);
                }
            }
            ButtonAction::DeckFolder { slots, .. } => {
                for item in slots.values_mut() {
                    visit_action(&mut item.action, f);
                }
            }
            _ => {}
        }
    }
    for page in &mut cfg.pages {
        for item in page.slots.values_mut() {
            visit_action(&mut item.action, f);
        }
    }
    for item in &mut cfg.vault {
        visit_action(&mut item.action, f);
    }
    if let Some(active) = cfg.active_page {
        cfg.active_page = Some(f(active));
    }
}

fn parse_slot_index(raw: &str, capacity: usize) -> Result<usize, CliError> {
    let idx = raw
        .parse::<usize>()
        .map_err(|_| CliError::usage(format!("invalid slot index: '{raw}'")))?;
    if idx >= capacity {
        return Err(CliError::usage(format!(
            "slot index {idx} out of range (valid: 0..{})",
            capacity.saturating_sub(1)
        )));
    }
    Ok(idx)
}

fn format_folder_path(path: &[String]) -> Option<String> {
    if path.is_empty() {
        None
    } else {
        Some(path.join("/"))
    }
}

#[derive(Debug, Clone)]
struct TileLocation {
    page_index: usize,
    folder_path: Vec<String>,
    slot_key: String,
}

fn find_tile_by_id_in_slots(
    slots: &HashMap<String, ButtonItem>,
    target_id: &str,
    page_index: usize,
    cur_path: &mut Vec<String>,
    out: &mut Vec<TileLocation>,
) {
    for key in sorted_slot_keys(slots) {
        let item = &slots[&key];
        if item.id == target_id {
            out.push(TileLocation {
                page_index,
                folder_path: cur_path.clone(),
                slot_key: key.clone(),
            });
        }
        if let ButtonAction::DeckFolder { slots: inner, .. } = &item.action {
            cur_path.push(key);
            find_tile_by_id_in_slots(inner, target_id, page_index, cur_path, out);
            cur_path.pop();
        }
    }
}

fn locate_tile(cfg: &DeckConfig, args: &ParsedArgs) -> Result<TileLocation, CliError> {
    let slot_opt = args.str("slot");
    let id_opt = args.str("id");
    match (slot_opt, id_opt) {
        (Some(_), Some(_)) => {
            return Err(CliError::usage("specify either --slot or --id, not both"));
        }
        (None, None) => {
            return Err(CliError::usage("missing required tile selector: --slot <n> or --id <tile-id>"));
        }
        _ => {}
    }

    if let Some(slot_raw) = slot_opt {
        let page_spec = args
            .str("page")
            .ok_or_else(|| CliError::usage("--page is required when using --slot"))?;
        let page_index = resolve_page_index(&cfg.pages, page_spec)?;
        let folder_path = resolve_folder_path(&cfg.pages[page_index], args.str("folder"))?;
        let slot_idx = parse_slot_index(slot_raw, grid_capacity(cfg))?;
        let slot_key = slot_idx.to_string();
        let slots = slots_at(&cfg.pages[page_index], &folder_path)?;
        if !slots.contains_key(&slot_key) {
            return Err(CliError::not_found(format!(
                "tile not found at page {page_index}{} slot {slot_key}",
                format_folder_path(&folder_path)
                    .map(|p| format!(" folder {p}"))
                    .unwrap_or_default()
            )));
        }
        return Ok(TileLocation {
            page_index,
            folder_path,
            slot_key,
        });
    }

    let tile_id = id_opt.unwrap();
    let mut matches = Vec::new();
    if let Some(page_spec) = args.str("page") {
        let page_index = resolve_page_index(&cfg.pages, page_spec)?;
        let folder_path = resolve_folder_path(&cfg.pages[page_index], args.str("folder"))?;
        let slots = slots_at(&cfg.pages[page_index], &folder_path)?;
        for key in sorted_slot_keys(slots) {
            if slots[&key].id == tile_id {
                matches.push(TileLocation {
                    page_index,
                    folder_path: folder_path.clone(),
                    slot_key: key,
                });
            }
        }
        if matches.is_empty() && args.str("folder").is_none() {
            let mut cur_path = Vec::new();
            find_tile_by_id_in_slots(
                &cfg.pages[page_index].slots,
                tile_id,
                page_index,
                &mut cur_path,
                &mut matches,
            );
        }
    } else {
        for (page_index, page) in cfg.pages.iter().enumerate() {
            let mut cur_path = Vec::new();
            find_tile_by_id_in_slots(&page.slots, tile_id, page_index, &mut cur_path, &mut matches);
        }
    }

    match matches.len() {
        1 => Ok(matches.remove(0)),
        0 => Err(CliError::not_found(format!("tile id not found: '{tile_id}'"))),
        n => Err(CliError::usage(format!(
            "tile id '{tile_id}' is ambiguous ({n} matches); pass --page/--folder/--slot"
        ))),
    }
}

fn action_type_name(action: &ButtonAction) -> String {
    match action {
        ButtonAction::App { .. } => "app".into(),
        ButtonAction::Folder { .. } => "folder".into(),
        ButtonAction::Url { .. } => "url".into(),
        ButtonAction::Media { .. } => "media".into(),
        ButtonAction::Volume { .. } => "volume".into(),
        ButtonAction::AudioDevice { .. } => "audio_device".into(),
        ButtonAction::Hotkey { .. } => "hotkey".into(),
        ButtonAction::Page { .. } => "page".into(),
        ButtonAction::Multi { .. } => "multi".into(),
        ButtonAction::Discord { .. } => "discord".into(),
        ButtonAction::Widget { .. } => "widget".into(),
        ButtonAction::DeckFolder { .. } => "deck_folder".into(),
        ButtonAction::Unsupported(raw) => raw
            .get("type")
            .and_then(Value::as_str)
            .map(|t| format!("unsupported:{t}"))
            .unwrap_or_else(|| "unsupported".into()),
    }
}

fn tile_summary_json(
    page: &DeckPage,
    page_index: usize,
    folder_path: &[String],
    slot_key: &str,
    item: &ButtonItem,
) -> Value {
    let slot_num = slot_key.parse::<usize>().ok();
    let folder_count = match &item.action {
        ButtonAction::DeckFolder { slots, .. } => Some(slots.len()),
        _ => None,
    };
    json!({
        "pageIndex": page_index,
        "pageId": page.id,
        "pageName": page.name,
        "folder": format_folder_path(folder_path),
        "slot": slot_num.map(Value::from).unwrap_or_else(|| Value::String(slot_key.to_string())),
        "type": action_type_name(&item.action),
        "folderItemCount": folder_count,
        "item": item,
    })
}

fn parse_stock_pair(args: &ParsedArgs) -> Result<(String, String), CliError> {
    if let Some(spec) = args.str("stock") {
        let Some((m, s)) = spec.split_once(':') else {
            return Err(CliError::usage(format!(
                "invalid --stock format '{spec}' (expected <market>:<symbol>, e.g. ufut:NQ or krx:005930)"
            )));
        };
        let market = m.trim().to_ascii_lowercase();
        let symbol = s.trim().to_ascii_uppercase();
        if !stock::is_valid_target(&market, &symbol) {
            return Err(CliError::validation(format!(
                "invalid stock target '{market}:{symbol}'; supported markets: {}",
                stock::supported_markets().join(", ")
            )));
        }
        return Ok((market, symbol));
    }
    let market = args
        .str("market")
        .ok_or_else(|| CliError::usage("stock requires --stock <market:symbol> or --market + --symbol"))?
        .trim()
        .to_ascii_lowercase();
    let symbol = args
        .str("symbol")
        .ok_or_else(|| CliError::usage("stock requires --stock <market:symbol> or --market + --symbol"))?
        .trim()
        .to_ascii_uppercase();
    if !stock::is_valid_target(&market, &symbol) {
        return Err(CliError::validation(format!(
            "invalid stock target '{market}:{symbol}'; supported markets: {}",
            stock::supported_markets().join(", ")
        )));
    }
    Ok((market, symbol))
}

fn parse_hotkey_keys(args: &ParsedArgs) -> Result<Vec<String>, CliError> {
    let mut keys = Vec::new();
    for v in args.multi("key") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            keys.push(trimmed.to_string());
        }
    }
    if let Some(raw) = args.str("keys") {
        for part in raw.split(|c| c == ',' || c == '+') {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                keys.push(trimmed.to_string());
            }
        }
    }
    if keys.is_empty() {
        return Err(CliError::usage(
            "hotkey requires --keys <Ctrl+Shift+M|Ctrl,Shift,M> or repeatable --key <k>",
        ));
    }
    Ok(keys)
}

fn validate_icon_source(file_path: &str) -> Result<&Path, CliError> {
    let p = Path::new(file_path);
    if !p.exists() {
        return Err(CliError::not_found(format!("icon file not found: {file_path}")));
    }
    if !p.is_file() {
        return Err(CliError::usage(format!("icon path is not a file: {file_path}")));
    }
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !ALLOWED_ICON_EXTS.contains(&ext.as_str()) {
        return Err(CliError::usage(format!(
            "unsupported icon extension '.{ext}' (allowed: {})",
            ALLOWED_ICON_EXTS.join(", ")
        )));
    }
    Ok(p)
}

fn resolve_icon_for_write(
    ctx: &ExecContext,
    raw: &str,
) -> Result<String, CliError> {
    let p = Path::new(raw);
    if !p.is_absolute() && (raw.starts_with("assets/") || raw.starts_with("assets\\")) {
        let rel = raw.replace('\\', "/");
        if !ctx.data_dir().join(&rel).is_file() {
            return Err(CliError::not_found(format!("asset not found: {rel}")));
        }
        return Ok(rel);
    }
    validate_icon_source(raw)?;
    if ctx.dry_run {
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        return Ok(format!("assets/icon_dryrun.{ext}"));
    }
    config::copy_image_to_assets_in(&ctx.data_dir(), raw, "icon").map_err(CliError::runtime)
}

fn build_action_from_args(
    cfg: &DeckConfig,
    args: &ParsedArgs,
    folder_depth: usize,
) -> Result<ButtonAction, CliError> {
    if let Some(raw_json) = args.str("action-json") {
        let action: ButtonAction = serde_json::from_str(raw_json)
            .map_err(|e| CliError::validation(format!("invalid --action-json: {e}")))?;
        if matches!(action, ButtonAction::DeckFolder { .. }) && folder_depth >= MAX_FOLDER_DEPTH {
            return Err(CliError::conflict(format!(
                "maximum folder depth ({MAX_FOLDER_DEPTH}) reached"
            )));
        }
        if let ButtonAction::Page { page_index } = &action {
            if *page_index >= cfg.pages.len() {
                return Err(CliError::validation(format!(
                    "page action target pageIndex {page_index} out of range (count: {})",
                    cfg.pages.len()
                )));
            }
        }
        return Ok(action);
    }

    let raw_type = args
        .str("type")
        .ok_or_else(|| CliError::usage("missing required --type (or --action-json / --item-json)"))?
        .trim()
        .to_ascii_lowercase();

    match raw_type.as_str() {
        "app" => {
            let exe = args
                .str("exe")
                .ok_or_else(|| CliError::usage("app requires --exe <path>"))?;
            if exe.trim().is_empty() {
                return Err(CliError::usage("app --exe must not be empty"));
            }
            Ok(ButtonAction::App {
                exe: exe.to_string(),
                args: args.str("args").unwrap_or("").to_string(),
                work_dir: args.str("work-dir").unwrap_or("").to_string(),
                proc_name: args.str("proc-name").unwrap_or("").to_string(),
                class_hint: args.str("class-hint").unwrap_or("").to_string(),
                title_hint: args.str("title-hint").unwrap_or("").to_string(),
                toggle_minimize: args.flag_bool("toggle-minimize")?.unwrap_or(false),
                no_window_wait: args.flag_bool("no-window-wait")?.unwrap_or(false),
            })
        }
        "folder" => {
            let path = args
                .str("path")
                .ok_or_else(|| CliError::usage("folder requires --path <dir>"))?;
            if path.trim().is_empty() {
                return Err(CliError::usage("folder --path must not be empty"));
            }
            Ok(ButtonAction::Folder {
                path: path.to_string(),
            })
        }
        "url" => {
            let url = args
                .str("url")
                .ok_or_else(|| CliError::usage("url requires --url <url>"))?;
            if url.trim().is_empty() {
                return Err(CliError::usage("url --url must not be empty"));
            }
            Ok(ButtonAction::Url {
                url: url.to_string(),
            })
        }
        "media" => {
            let cmd = args
                .str("command")
                .ok_or_else(|| CliError::usage("media requires --command play_pause|next|prev|stop"))?
                .to_ascii_lowercase();
            if !ALLOWED_MEDIA_CMDS.contains(&cmd.as_str()) {
                return Err(CliError::validation(format!(
                    "invalid media command '{cmd}' (allowed: {})",
                    ALLOWED_MEDIA_CMDS.join(", ")
                )));
            }
            Ok(ButtonAction::Media { command: cmd })
        }
        "volume" => {
            let cmd = args
                .str("command")
                .ok_or_else(|| CliError::usage("volume requires --command up|down|mute"))?
                .to_ascii_lowercase();
            if !ALLOWED_VOLUME_CMDS.contains(&cmd.as_str()) {
                return Err(CliError::validation(format!(
                    "invalid volume command '{cmd}' (allowed: {})",
                    ALLOWED_VOLUME_CMDS.join(", ")
                )));
            }
            let target = args
                .str("target")
                .unwrap_or("speaker")
                .to_ascii_lowercase();
            if !ALLOWED_VOLUME_TARGETS.contains(&target.as_str()) {
                return Err(CliError::validation(format!(
                    "invalid volume target '{target}' (allowed: {})",
                    ALLOWED_VOLUME_TARGETS.join(", ")
                )));
            }
            let default_step = if cmd == "mute" { 0 } else { 5 };
            let step = args.parse_u8("step")?.unwrap_or(default_step);
            Ok(ButtonAction::Volume {
                command: cmd,
                step,
                target,
            })
        }
        "audio_device" => Ok(ButtonAction::AudioDevice {
            device_id: args
                .str("device-id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        }),
        "hotkey" => Ok(ButtonAction::Hotkey {
            keys: parse_hotkey_keys(args)?,
        }),
        "page" => {
            let target = args
                .str("target-page")
                .ok_or_else(|| CliError::usage("page action requires --target-page <id|index|name>"))?;
            let page_index = resolve_page_index(&cfg.pages, target)?;
            Ok(ButtonAction::Page { page_index })
        }
        "multi" => {
            let raw_steps = args
                .str("steps-json")
                .ok_or_else(|| CliError::usage("multi requires --steps-json <json-array> or --action-json"))?;
            let steps: Vec<MultiStep> = serde_json::from_str(raw_steps)
                .map_err(|e| CliError::validation(format!("invalid --steps-json: {e}")))?;
            Ok(ButtonAction::Multi { steps })
        }
        "discord" => {
            let cmd = args
                .str("command")
                .ok_or_else(|| CliError::usage("discord requires --command mute|deaf|disconnect"))?
                .to_ascii_lowercase();
            if !ALLOWED_DISCORD_CMDS.contains(&cmd.as_str()) {
                return Err(CliError::validation(format!(
                    "invalid discord command '{cmd}' (allowed: {})",
                    ALLOWED_DISCORD_CMDS.join(", ")
                )));
            }
            Ok(ButtonAction::Discord { command: cmd })
        }
        "deck_folder" => {
            if folder_depth >= MAX_FOLDER_DEPTH {
                return Err(CliError::conflict(format!(
                    "maximum folder depth ({MAX_FOLDER_DEPTH}) reached"
                )));
            }
            Ok(ButtonAction::DeckFolder {
                slots: HashMap::new(),
                extra: Map::new(),
            })
        }
        "widget" | "clock" | "sys_stats" | "now_playing" | "stock" | "data" => {
            let kind = if raw_type == "widget" {
                args.str("kind")
                    .ok_or_else(|| CliError::usage("widget requires --kind clock|sys_stats|now_playing|stock|data"))?
                    .to_ascii_lowercase()
            } else {
                raw_type
            };
            if !config::known_widget_kinds().contains(&kind.as_str()) {
                return Err(CliError::validation(format!(
                    "unknown widget kind '{kind}' (allowed: {})",
                    config::known_widget_kinds().join(", ")
                )));
            }
            let metrics = match args.str("metrics") {
                Some(raw) => raw
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
                None if kind == "sys_stats" => vec!["cpu_pct".into(), "ram_pct".into()],
                None => Vec::new(),
            };
            let (market, symbol) = if kind == "stock" {
                let (m, s) = parse_stock_pair(args)?;
                (Some(m), Some(s))
            } else {
                (None, None)
            };
            let mut extra = Map::new();
            if kind == "data" {
                if let Some(raw_rows) = args.str("rows-json") {
                    let rows: Value = serde_json::from_str(raw_rows)
                        .map_err(|e| CliError::validation(format!("invalid --rows-json: {e}")))?;
                    if !rows.is_array() {
                        return Err(CliError::validation("--rows-json must be a JSON array"));
                    }
                    extra.insert("rows".into(), rows);
                } else {
                    extra.insert("rows".into(), Value::Array(Vec::new()));
                }
                let interval = args.parse_u32("interval-ms")?.unwrap_or(2500);
                extra.insert("intervalMs".into(), Value::from(interval));
                let confirmed = args.flag_bool("confirmed")?.unwrap_or(false);
                extra.insert("confirmed".into(), Value::Bool(confirmed));
            }
            Ok(ButtonAction::Widget {
                kind,
                metrics,
                market,
                symbol,
                extra,
            })
        }
        other => Err(CliError::usage(format!(
            "unknown tile type '{other}' (allowed: {}, clock, sys_stats, now_playing, stock, data)",
            config::known_action_types().join(", ")
        ))),
    }
}

fn has_action_patch_flags(args: &ParsedArgs) -> bool {
    [
        "exe",
        "args",
        "work-dir",
        "proc-name",
        "class-hint",
        "title-hint",
        "toggle-minimize",
        "no-window-wait",
        "path",
        "url",
        "command",
        "step",
        "target",
        "device-id",
        "clear-device-id",
        "keys",
        "key",
        "target-page",
        "steps-json",
        "kind",
        "metrics",
        "stock",
        "market",
        "symbol",
        "rows-json",
        "interval-ms",
        "confirmed",
    ]
    .iter()
    .any(|k| args.has(k))
}

fn patch_existing_action(
    action: &mut ButtonAction,
    cfg: &DeckConfig,
    args: &ParsedArgs,
) -> Result<(), CliError> {
    match action {
        ButtonAction::App {
            exe,
            args: app_args,
            work_dir,
            proc_name,
            class_hint,
            title_hint,
            toggle_minimize,
            no_window_wait,
        } => {
            if let Some(v) = args.str("exe") {
                if v.trim().is_empty() {
                    return Err(CliError::usage("app --exe must not be empty"));
                }
                *exe = v.to_string();
            }
            if let Some(v) = args.str("args") {
                *app_args = v.to_string();
            }
            if let Some(v) = args.str("work-dir") {
                *work_dir = v.to_string();
            }
            if let Some(v) = args.str("proc-name") {
                *proc_name = v.to_string();
            }
            if let Some(v) = args.str("class-hint") {
                *class_hint = v.to_string();
            }
            if let Some(v) = args.str("title-hint") {
                *title_hint = v.to_string();
            }
            if let Some(v) = args.flag_bool("toggle-minimize")? {
                *toggle_minimize = v;
            }
            if let Some(v) = args.flag_bool("no-window-wait")? {
                *no_window_wait = v;
            }
            Ok(())
        }
        ButtonAction::Folder { path } => {
            if let Some(v) = args.str("path") {
                if v.trim().is_empty() {
                    return Err(CliError::usage("folder --path must not be empty"));
                }
                *path = v.to_string();
            }
            Ok(())
        }
        ButtonAction::Url { url } => {
            if let Some(v) = args.str("url") {
                if v.trim().is_empty() {
                    return Err(CliError::usage("url --url must not be empty"));
                }
                *url = v.to_string();
            }
            Ok(())
        }
        ButtonAction::Media { command } => {
            if let Some(v) = args.str("command") {
                let cmd = v.to_ascii_lowercase();
                if !ALLOWED_MEDIA_CMDS.contains(&cmd.as_str()) {
                    return Err(CliError::validation(format!(
                        "invalid media command '{cmd}' (allowed: {})",
                        ALLOWED_MEDIA_CMDS.join(", ")
                    )));
                }
                *command = cmd;
            }
            Ok(())
        }
        ButtonAction::Volume {
            command,
            step,
            target,
        } => {
            if let Some(v) = args.str("command") {
                let cmd = v.to_ascii_lowercase();
                if !ALLOWED_VOLUME_CMDS.contains(&cmd.as_str()) {
                    return Err(CliError::validation(format!(
                        "invalid volume command '{cmd}' (allowed: {})",
                        ALLOWED_VOLUME_CMDS.join(", ")
                    )));
                }
                *command = cmd;
            }
            if let Some(v) = args.parse_u8("step")? {
                *step = v;
            }
            if let Some(v) = args.str("target") {
                let t = v.to_ascii_lowercase();
                if !ALLOWED_VOLUME_TARGETS.contains(&t.as_str()) {
                    return Err(CliError::validation(format!(
                        "invalid volume target '{t}' (allowed: {})",
                        ALLOWED_VOLUME_TARGETS.join(", ")
                    )));
                }
                *target = t;
            }
            Ok(())
        }
        ButtonAction::AudioDevice { device_id } => {
            if args.flag_bool("clear-device-id")?.unwrap_or(false) {
                *device_id = None;
            } else if let Some(v) = args.str("device-id") {
                *device_id = if v.trim().is_empty() {
                    None
                } else {
                    Some(v.to_string())
                };
            }
            Ok(())
        }
        ButtonAction::Hotkey { keys } => {
            if args.has("keys") || args.has("key") {
                *keys = parse_hotkey_keys(args)?;
            }
            Ok(())
        }
        ButtonAction::Page { page_index } => {
            if let Some(target) = args.str("target-page") {
                *page_index = resolve_page_index(&cfg.pages, target)?;
            }
            Ok(())
        }
        ButtonAction::Multi { steps } => {
            if let Some(raw_steps) = args.str("steps-json") {
                *steps = serde_json::from_str(raw_steps)
                    .map_err(|e| CliError::validation(format!("invalid --steps-json: {e}")))?;
            }
            Ok(())
        }
        ButtonAction::Discord { command } => {
            if let Some(v) = args.str("command") {
                let cmd = v.to_ascii_lowercase();
                if !ALLOWED_DISCORD_CMDS.contains(&cmd.as_str()) {
                    return Err(CliError::validation(format!(
                        "invalid discord command '{cmd}' (allowed: {})",
                        ALLOWED_DISCORD_CMDS.join(", ")
                    )));
                }
                *command = cmd;
            }
            Ok(())
        }
        ButtonAction::Widget {
            kind,
            metrics,
            market,
            symbol,
            extra,
        } => {
            if let Some(v) = args.str("kind") {
                let k = v.to_ascii_lowercase();
                if !config::known_widget_kinds().contains(&k.as_str()) {
                    return Err(CliError::validation(format!("unknown widget kind '{k}'")));
                }
                *kind = k;
            }
            if let Some(raw) = args.str("metrics") {
                *metrics = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            if args.has("stock") || args.has("market") || args.has("symbol") {
                if let Some(spec) = args.str("stock") {
                    let Some((m, s)) = spec.split_once(':') else {
                        return Err(CliError::usage(format!(
                            "invalid --stock format '{spec}' (expected <market>:<symbol>)"
                        )));
                    };
                    let mk = m.trim().to_ascii_lowercase();
                    let sy = s.trim().to_ascii_uppercase();
                    if !stock::is_valid_target(&mk, &sy) {
                        return Err(CliError::validation(format!(
                            "invalid stock target '{mk}:{sy}'"
                        )));
                    }
                    *market = Some(mk);
                    *symbol = Some(sy);
                } else {
                    let mk = args
                        .str("market")
                        .map(|s| s.trim().to_ascii_lowercase())
                        .or_else(|| market.clone())
                        .ok_or_else(|| CliError::usage("stock update requires --market or --stock"))?;
                    let sy = args
                        .str("symbol")
                        .map(|s| s.trim().to_ascii_uppercase())
                        .or_else(|| symbol.clone())
                        .ok_or_else(|| CliError::usage("stock update requires --symbol or --stock"))?;
                    if !stock::is_valid_target(&mk, &sy) {
                        return Err(CliError::validation(format!(
                            "invalid stock target '{mk}:{sy}'"
                        )));
                    }
                    *market = Some(mk);
                    *symbol = Some(sy);
                }
            }
            if let Some(raw_rows) = args.str("rows-json") {
                let rows: Value = serde_json::from_str(raw_rows)
                    .map_err(|e| CliError::validation(format!("invalid --rows-json: {e}")))?;
                if !rows.is_array() {
                    return Err(CliError::validation("--rows-json must be a JSON array"));
                }
                extra.insert("rows".into(), rows);
            }
            if let Some(interval) = args.parse_u32("interval-ms")? {
                extra.insert("intervalMs".into(), Value::from(interval));
            }
            if let Some(confirmed) = args.flag_bool("confirmed")? {
                extra.insert("confirmed".into(), Value::Bool(confirmed));
            }
            Ok(())
        }
        ButtonAction::DeckFolder { .. } => Err(CliError::usage(
            "cannot patch deck_folder action fields directly; pass --type/--action-json to replace",
        )),
        ButtonAction::Unsupported(_) => Err(CliError::usage(
            "unsupported future action cannot be patched in place; update visual fields only or pass --type/--action-json",
        )),
    }
}

fn apply_visual_flags(
    ctx: &ExecContext,
    item: &mut ButtonItem,
    args: &ParsedArgs,
) -> Result<(), CliError> {
    if let Some(v) = args.str("id") {
        if v.trim().is_empty() {
            return Err(CliError::usage("--id must not be empty"));
        }
        item.id = v.to_string();
    }
    if let Some(v) = args.str("label") {
        item.label = v.to_string();
    }
    if let Some(v) = args.flag_bool("show-label")? {
        item.show_label = v;
    }
    if let Some(v) = args.parse_u32("font-size")? {
        item.font_size = v;
    }
    if let Some(v) = args.str("text-color") {
        item.text_color = v.to_string();
    }
    if args.flag_bool("clear-bg-color")?.unwrap_or(false) {
        item.bg_color = None;
    } else if let Some(v) = args.str("bg-color") {
        item.bg_color = if v.trim().is_empty() { None } else { Some(v.to_string()) };
    }
    if args.flag_bool("clear-bg-opacity")?.unwrap_or(false) {
        item.bg_opacity = None;
    } else if let Some(v) = args.parse_u8("bg-opacity")? {
        if v > 100 {
            return Err(CliError::validation("--bg-opacity must be 0..=100"));
        }
        item.bg_opacity = Some(v);
    }
    if args.flag_bool("clear-badge")?.unwrap_or(false) {
        item.badge = None;
    } else if let Some(v) = args.str("badge") {
        item.badge = if v.trim().is_empty() { None } else { Some(v.to_string()) };
    }
    if args.flag_bool("clear-accent-color")?.unwrap_or(false) {
        item.accent_color = None;
    } else if let Some(v) = args.str("accent-color") {
        item.accent_color = if v.trim().is_empty() { None } else { Some(v.to_string()) };
    }
    if args.flag_bool("clear-icon")?.unwrap_or(false) {
        item.icon_path = None;
    } else if let Some(raw_icon) = args.str("icon") {
        item.icon_path = Some(resolve_icon_for_write(ctx, raw_icon)?);
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ValidationIssue {
    level: &'static str, // "error" | "warning"
    path: String,
    message: String,
}

fn validate_action(
    action: &ButtonAction,
    path: &str,
    page_count: usize,
    depth: usize,
    issues: &mut Vec<ValidationIssue>,
) {
    match action {
        ButtonAction::App { exe, .. } => {
            if exe.trim().is_empty() {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.exe"),
                    message: "app exe must not be empty".into(),
                });
            }
        }
        ButtonAction::Folder { path: folder_p } => {
            if folder_p.trim().is_empty() {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.path"),
                    message: "folder path must not be empty".into(),
                });
            }
        }
        ButtonAction::Url { url } => {
            if url.trim().is_empty() {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.url"),
                    message: "url must not be empty".into(),
                });
            }
        }
        ButtonAction::Media { command } => {
            if !ALLOWED_MEDIA_CMDS.contains(&command.as_str()) {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.command"),
                    message: format!("unknown media command: {command}"),
                });
            }
        }
        ButtonAction::Volume { command, target, .. } => {
            if !ALLOWED_VOLUME_CMDS.contains(&command.as_str()) {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.command"),
                    message: format!("unknown volume command: {command}"),
                });
            }
            if !ALLOWED_VOLUME_TARGETS.contains(&target.as_str()) {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.target"),
                    message: format!("unknown volume target: {target}"),
                });
            }
        }
        ButtonAction::AudioDevice { .. } => {}
        ButtonAction::Hotkey { keys } => {
            if keys.is_empty() || keys.iter().all(|k| k.trim().is_empty()) {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.keys"),
                    message: "hotkey keys must not be empty".into(),
                });
            }
            let unsupported: Vec<&str> = keys
                .iter()
                .map(|k| k.trim())
                .filter(|k| !k.is_empty() && !win_media::is_supported_key(k))
                .collect();
            if !unsupported.is_empty() {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.keys"),
                    message: format!("unsupported hotkey keys: {}", unsupported.join(", ")),
                });
            }
        }
        ButtonAction::Page { page_index } => {
            if *page_index >= page_count {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.pageIndex"),
                    message: format!("pageIndex {page_index} out of range (page count: {page_count})"),
                });
            }
        }
        ButtonAction::Multi { steps } => {
            for (idx, step) in steps.iter().enumerate() {
                validate_action(
                    &step.action,
                    &format!("{path}.steps[{idx}].action"),
                    page_count,
                    depth,
                    issues,
                );
            }
        }
        ButtonAction::Discord { command } => {
            if !ALLOWED_DISCORD_CMDS.contains(&command.as_str()) {
                issues.push(ValidationIssue {
                    level: "error",
                    path: format!("{path}.command"),
                    message: format!("unknown discord command: {command}"),
                });
            }
        }
        ButtonAction::Widget {
            kind,
            market,
            symbol,
            ..
        } => {
            if kind == "stock" {
                match (market.as_deref(), symbol.as_deref()) {
                    (Some(m), Some(s)) if stock::is_valid_target(m, s) => {}
                    _ => issues.push(ValidationIssue {
                        level: "error",
                        path: path.to_string(),
                        message: format!(
                            "invalid stock target: {}:{}",
                            market.as_deref().unwrap_or(""),
                            symbol.as_deref().unwrap_or("")
                        ),
                    }),
                }
            }
        }
        ButtonAction::DeckFolder { slots, .. } => {
            let next_depth = depth + 1;
            if next_depth > MAX_FOLDER_DEPTH {
                issues.push(ValidationIssue {
                    level: "error",
                    path: path.to_string(),
                    message: format!("folder depth {next_depth} exceeds MAX_FOLDER_DEPTH ({MAX_FOLDER_DEPTH})"),
                });
            }
            for key in sorted_slot_keys(slots) {
                validate_action(
                    &slots[&key].action,
                    &format!("{path}.slots.{key}.action"),
                    page_count,
                    next_depth,
                    issues,
                );
            }
        }
        ButtonAction::Unsupported(raw) => {
            let t = raw.get("type").and_then(Value::as_str).unwrap_or("unknown");
            issues.push(ValidationIssue {
                level: "warning",
                path: path.to_string(),
                message: format!("unsupported future action type '{t}' preserved as-is"),
            });
        }
    }
}

fn validate_item_icon(item: &ButtonItem, path: &str, data_dir: &Path, issues: &mut Vec<ValidationIssue>) {
    if let Some(icon) = &item.icon_path {
        let resolved = config::resolve_asset_path_in(data_dir, icon);
        if !resolved.is_file() {
            issues.push(ValidationIssue {
                level: "warning",
                path: format!("{path}.iconPath"),
                message: format!("icon file missing: {}", resolved.display()),
            });
        }
    }
    if let ButtonAction::DeckFolder { slots, .. } = &item.action {
        for key in sorted_slot_keys(slots) {
            validate_item_icon(&slots[&key], &format!("{path}.slots.{key}"), data_dir, issues);
        }
    }
}

fn validate_config(cfg: &DeckConfig, data_dir: &Path) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    if cfg.pages.is_empty() {
        issues.push(ValidationIssue {
            level: "error",
            path: "pages".into(),
            message: "config must contain at least one page".into(),
        });
    }
    if !(2..=10).contains(&cfg.grid.columns) {
        issues.push(ValidationIssue {
            level: "error",
            path: "grid.columns".into(),
            message: format!("columns {} out of range (2..=10)", cfg.grid.columns),
        });
    }
    if !(1..=8).contains(&cfg.grid.rows) {
        issues.push(ValidationIssue {
            level: "error",
            path: "grid.rows".into(),
            message: format!("rows {} out of range (1..=8)", cfg.grid.rows),
        });
    }
    if !(60..=200).contains(&cfg.grid.cell_size) {
        issues.push(ValidationIssue {
            level: "error",
            path: "grid.cellSize".into(),
            message: format!("cellSize {} out of range (60..=200)", cfg.grid.cell_size),
        });
    }
    if cfg.grid.gap > 32 {
        issues.push(ValidationIssue {
            level: "error",
            path: "grid.gap".into(),
            message: format!("gap {} out of range (0..=32)", cfg.grid.gap),
        });
    }
    if !ALLOWED_BG_TYPES.contains(&cfg.theme.background_type.as_str()) {
        issues.push(ValidationIssue {
            level: "error",
            path: "theme.backgroundType".into(),
            message: format!("invalid backgroundType '{}'", cfg.theme.background_type),
        });
    }
    if !ALLOWED_BUTTON_STYLES.contains(&cfg.theme.button_style.as_str()) {
        issues.push(ValidationIssue {
            level: "error",
            path: "theme.buttonStyle".into(),
            message: format!("invalid buttonStyle '{}'", cfg.theme.button_style),
        });
    }
    if cfg.theme.background_opacity > 100 {
        issues.push(ValidationIssue {
            level: "error",
            path: "theme.backgroundOpacity".into(),
            message: format!("backgroundOpacity {} out of range (0..=100)", cfg.theme.background_opacity),
        });
    }
    if cfg.theme.background_dim > 100 {
        issues.push(ValidationIssue {
            level: "error",
            path: "theme.backgroundDim".into(),
            message: format!("backgroundDim {} out of range (0..=100)", cfg.theme.background_dim),
        });
    }
    if cfg.theme.default_button_opacity > 100 {
        issues.push(ValidationIssue {
            level: "error",
            path: "theme.defaultButtonOpacity".into(),
            message: format!(
                "defaultButtonOpacity {} out of range (0..=100)",
                cfg.theme.default_button_opacity
            ),
        });
    }
    if let Some(lang) = &cfg.language {
        if i18n::Lang::from_code(lang).is_none() {
            issues.push(ValidationIssue {
                level: "error",
                path: "language".into(),
                message: format!("unsupported language code '{lang}' (allowed: ko, en, ja)"),
            });
        }
    }
    if let Some(active) = cfg.active_page {
        if active >= cfg.pages.len() {
            issues.push(ValidationIssue {
                level: "error",
                path: "activePage".into(),
                message: format!("activePage {active} out of range (page count: {})", cfg.pages.len()),
            });
        }
    }
    if let Some(bg_img) = &cfg.theme.background_image {
        let resolved = config::resolve_asset_path_in(data_dir, bg_img);
        if !resolved.is_file() {
            issues.push(ValidationIssue {
                level: "warning",
                path: "theme.backgroundImage".into(),
                message: format!("background image missing: {}", resolved.display()),
            });
        }
    }

    let capacity = grid_capacity(cfg);
    for (p_idx, page) in cfg.pages.iter().enumerate() {
        for key in sorted_slot_keys(&page.slots) {
            let item = &page.slots[&key];
            let p = format!("pages[{p_idx}].slots.{key}");
            if let Ok(slot_num) = key.parse::<usize>() {
                if slot_num >= capacity {
                    issues.push(ValidationIssue {
                        level: "warning",
                        path: p.clone(),
                        message: format!("slot {slot_num} is outside current grid capacity ({capacity})"),
                    });
                }
            }
            validate_action(&item.action, &format!("{p}.action"), cfg.pages.len(), 0, &mut issues);
            validate_item_icon(item, &p, data_dir, &mut issues);
        }
    }
    for (v_idx, item) in cfg.vault.iter().enumerate() {
        let p = format!("vault[{v_idx}]");
        validate_action(&item.action, &format!("{p}.action"), cfg.pages.len(), 0, &mut issues);
        validate_item_icon(item, &p, data_dir, &mut issues);
    }
    issues
}

fn merge_json_value(dst: &mut Value, patch: &Value) {
    match (dst, patch) {
        (Value::Object(dst_map), Value::Object(patch_map)) => {
            for (k, v) in patch_map {
                merge_json_value(dst_map.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (dst_val, patch_val) => *dst_val = patch_val.clone(),
    }
}

// ---------------------------------------------------------------------------
// Command handlers
// ---------------------------------------------------------------------------

pub fn handle_config(ctx: &ExecContext, sub: &str, args: &ParsedArgs) -> Result<OpOutcome, CliError> {
    match sub {
        "path" => {
            args.reject_unknown(&[])?;
            let data_dir = ctx.data_dir();
            let assets_dir = data_dir.join("assets");
            let backups_dir = backup::backups_dir_for(&ctx.config_path);
            let exists = ctx.config_path.exists();
            let data = json!({
                "configPath": ctx.config_path.to_string_lossy(),
                "dataDir": data_dir.to_string_lossy(),
                "assetsDir": assets_dir.to_string_lossy(),
                "backupsDir": backups_dir.to_string_lossy(),
                "exists": exists,
                "isPortable": ctx.is_portable,
            });
            let human = format!(
                "config: {}\ndataDir: {}\nassetsDir: {}\nbackupsDir: {}\nexists: {}\nportable: {}",
                ctx.config_path.display(),
                data_dir.display(),
                assets_dir.display(),
                backups_dir.display(),
                exists,
                ctx.is_portable
            );
            Ok(OpOutcome {
                command: "config path".into(),
                backup_path: None,
                data,
                human,
                exit_code: EXIT_OK,
            })
        }
        "show" => {
            args.reject_unknown(&["section"])?;
            let (_, cfg) = read_config_strict(&ctx.config_path)?;
            let section = args.str("section").unwrap_or("all").to_ascii_lowercase();
            let val = match section.as_str() {
                "all" => serde_json::to_value(&cfg).map_err(|e| CliError::runtime(e.to_string()))?,
                "window" => serde_json::to_value(&cfg.window).map_err(|e| CliError::runtime(e.to_string()))?,
                "grid" => serde_json::to_value(&cfg.grid).map_err(|e| CliError::runtime(e.to_string()))?,
                "theme" => serde_json::to_value(&cfg.theme).map_err(|e| CliError::runtime(e.to_string()))?,
                "pages" => serde_json::to_value(&cfg.pages).map_err(|e| CliError::runtime(e.to_string()))?,
                "vault" => serde_json::to_value(&cfg.vault).map_err(|e| CliError::runtime(e.to_string()))?,
                "discord" => serde_json::to_value(&cfg.discord).map_err(|e| CliError::runtime(e.to_string()))?,
                "meta" => json!({
                    "version": cfg.version,
                    "activePage": cfg.active_page,
                    "language": cfg.language,
                    "autoCheckUpdate": cfg.auto_check_update,
                    "autostart": cfg.autostart,
                    "pageCount": cfg.pages.len(),
                    "vaultCount": cfg.vault.len(),
                }),
                other => {
                    return Err(CliError::usage(format!(
                        "unknown --section '{other}' (allowed: all, window, grid, theme, pages, vault, discord, meta)"
                    )));
                }
            };
            let human = serde_json::to_string_pretty(&val).unwrap_or_default();
            Ok(OpOutcome {
                command: "config show".into(),
                backup_path: None,
                data: val,
                human,
                exit_code: EXIT_OK,
            })
        }
        "validate" => {
            args.reject_unknown(&["strict"])?;
            let strict = args.flag_bool("strict")?.unwrap_or(false);
            let (_, cfg) = read_config_strict(&ctx.config_path)?;
            let issues = validate_config(&cfg, &ctx.data_dir());
            let errors = issues.iter().filter(|i| i.level == "error").count();
            let warnings = issues.iter().filter(|i| i.level == "warning").count();
            let valid = errors == 0 && (!strict || warnings == 0);
            let data = json!({
                "valid": valid,
                "strict": strict,
                "version": cfg.version,
                "currentVersion": config::current_config_version(),
                "errorCount": errors,
                "warningCount": warnings,
                "issues": issues,
            });
            let mut human = format!(
                "valid: {valid} (errors: {errors}, warnings: {warnings}, version: {})",
                cfg.version
            );
            for issue in &issues {
                human.push_str(&format!("\n  [{}] {}: {}", issue.level, issue.path, issue.message));
            }
            Ok(OpOutcome {
                command: "config validate".into(),
                backup_path: None,
                data,
                human,
                exit_code: if valid { EXIT_OK } else { EXIT_VALIDATION },
            })
        }
        "init" => {
            args.reject_unknown(&["force"])?;
            let force = args.flag_bool("force")?.unwrap_or(false);
            if ctx.config_path.exists() && !force {
                return Err(CliError::conflict(format!(
                    "config already exists at {}; pass --force to overwrite",
                    ctx.config_path.display()
                )));
            }
            let def = DeckConfig::default();
            let mut backup_path = None;
            if !ctx.dry_run {
                if ctx.config_path.exists() {
                    let bak = backup::create_backup(&ctx.config_path, "auto", None)
                        .map_err(|e| CliError::runtime(format!("auto-backup failed: {e}")))?;
                    backup_path = Some(bak.path);
                }
                config::write_config_atomic_at(&ctx.config_path, &def).map_err(CliError::runtime)?;
            }
            let data = json!({
                "initialized": !ctx.dry_run,
                "version": def.version,
                "pageCount": def.pages.len(),
            });
            Ok(OpOutcome {
                command: "config init".into(),
                backup_path,
                data,
                human: format!(
                    "{} config at {}",
                    if ctx.dry_run { "would initialize" } else { "initialized" },
                    ctx.config_path.display()
                ),
                exit_code: EXIT_OK,
            })
        }
        "set" => {
            args.reject_unknown(&[
                "columns",
                "rows",
                "cell-size",
                "gap",
                "border-radius",
                "bg-type",
                "bg-color",
                "bg-opacity",
                "gradient-end-color",
                "bg-image",
                "clear-bg-image",
                "bg-blur",
                "bg-dim",
                "font-family",
                "button-color",
                "button-opacity",
                "button-style",
                "auto-font-size",
                "icon-rounded",
                "window-x",
                "window-y",
                "clear-window-pos",
                "always-on-top",
                "desktop-layer",
                "locked",
                "language",
                "auto-check-update",
                "patch-json",
            ])?;
            let (backup_path, data) = mutate_config(ctx, "config set", |cfg| {
                let mut changed = Vec::new();
                if let Some(patch_raw) = args.str("patch-json") {
                    let patch_val: Value = serde_json::from_str(patch_raw)
                        .map_err(|e| CliError::validation(format!("invalid --patch-json: {e}")))?;
                    if !patch_val.is_object() {
                        return Err(CliError::validation("--patch-json must be a JSON object"));
                    }
                    let saved_discord = cfg.discord.clone();
                    let saved_autostart = cfg.autostart;
                    let mut cur_val = serde_json::to_value(&*cfg)
                        .map_err(|e| CliError::runtime(e.to_string()))?;
                    merge_json_value(&mut cur_val, &patch_val);
                    let mut next_cfg: DeckConfig = serde_json::from_value(cur_val)
                        .map_err(|e| CliError::validation(format!("patch produced invalid config: {e}")))?;
                    // Never allow --patch-json to clobber DPAPI Discord secrets.
                    next_cfg.discord.client_secret = saved_discord.client_secret;
                    next_cfg.discord.access_token = saved_discord.access_token;
                    next_cfg.discord.refresh_token = saved_discord.refresh_token;
                    if patch_val.get("autostart").is_none() {
                        next_cfg.autostart = saved_autostart;
                    }
                    *cfg = next_cfg;
                    changed.push("patchJson");
                }
                if let Some(v) = args.parse_u32("columns")? {
                    if !(2..=10).contains(&v) {
                        return Err(CliError::validation("--columns must be 2..=10"));
                    }
                    cfg.grid.columns = v;
                    changed.push("grid.columns");
                }
                if let Some(v) = args.parse_u32("rows")? {
                    if !(1..=8).contains(&v) {
                        return Err(CliError::validation("--rows must be 1..=8"));
                    }
                    cfg.grid.rows = v;
                    changed.push("grid.rows");
                }
                if let Some(v) = args.parse_u32("cell-size")? {
                    if !(60..=200).contains(&v) {
                        return Err(CliError::validation("--cell-size must be 60..=200"));
                    }
                    cfg.grid.cell_size = v;
                    changed.push("grid.cellSize");
                }
                if let Some(v) = args.parse_u32("gap")? {
                    if v > 32 {
                        return Err(CliError::validation("--gap must be 0..=32"));
                    }
                    cfg.grid.gap = v;
                    changed.push("grid.gap");
                }
                if let Some(v) = args.parse_u32("border-radius")? {
                    cfg.grid.border_radius = v;
                    changed.push("grid.borderRadius");
                }
                if let Some(v) = args.str("bg-type") {
                    let s = v.to_ascii_lowercase();
                    if !ALLOWED_BG_TYPES.contains(&s.as_str()) {
                        return Err(CliError::validation(format!(
                            "invalid --bg-type '{s}' (allowed: solid, gradient, image)"
                        )));
                    }
                    cfg.theme.background_type = s;
                    changed.push("theme.backgroundType");
                }
                if let Some(v) = args.str("bg-color") {
                    cfg.theme.background_color = v.to_string();
                    changed.push("theme.backgroundColor");
                }
                if let Some(v) = args.parse_u8("bg-opacity")? {
                    if v > 100 {
                        return Err(CliError::validation("--bg-opacity must be 0..=100"));
                    }
                    cfg.theme.background_opacity = v;
                    changed.push("theme.backgroundOpacity");
                }
                if let Some(v) = args.str("gradient-end-color") {
                    cfg.theme.gradient_end_color = v.to_string();
                    changed.push("theme.gradientEndColor");
                }
                if args.flag_bool("clear-bg-image")?.unwrap_or(false) {
                    cfg.theme.background_image = None;
                    changed.push("theme.backgroundImage");
                } else if let Some(v) = args.str("bg-image") {
                    cfg.theme.background_image = Some(resolve_icon_for_write(ctx, v)?);
                    changed.push("theme.backgroundImage");
                }
                if let Some(v) = args.parse_u32("bg-blur")? {
                    cfg.theme.background_blur = v;
                    changed.push("theme.backgroundBlur");
                }
                if let Some(v) = args.parse_u8("bg-dim")? {
                    if v > 100 {
                        return Err(CliError::validation("--bg-dim must be 0..=100"));
                    }
                    cfg.theme.background_dim = v;
                    changed.push("theme.backgroundDim");
                }
                if let Some(v) = args.str("font-family") {
                    cfg.theme.font_family = v.to_string();
                    changed.push("theme.fontFamily");
                }
                if let Some(v) = args.str("button-color") {
                    cfg.theme.default_button_color = v.to_string();
                    changed.push("theme.defaultButtonColor");
                }
                if let Some(v) = args.parse_u8("button-opacity")? {
                    if v > 100 {
                        return Err(CliError::validation("--button-opacity must be 0..=100"));
                    }
                    cfg.theme.default_button_opacity = v;
                    changed.push("theme.defaultButtonOpacity");
                }
                if let Some(v) = args.str("button-style") {
                    let s = v.to_ascii_lowercase();
                    if !ALLOWED_BUTTON_STYLES.contains(&s.as_str()) {
                        return Err(CliError::validation(format!(
                            "invalid --button-style '{s}' (allowed: solid, glass, transparent)"
                        )));
                    }
                    cfg.theme.button_style = s;
                    changed.push("theme.buttonStyle");
                }
                if let Some(v) = args.flag_bool("auto-font-size")? {
                    cfg.theme.auto_font_size = v;
                    changed.push("theme.autoFontSize");
                }
                if let Some(v) = args.flag_bool("icon-rounded")? {
                    cfg.theme.icon_rounded = v;
                    changed.push("theme.iconRounded");
                }
                if args.flag_bool("clear-window-pos")?.unwrap_or(false) {
                    cfg.window.x = None;
                    cfg.window.y = None;
                    changed.push("window.x");
                    changed.push("window.y");
                } else {
                    if let Some(v) = args.parse_i32("window-x")? {
                        cfg.window.x = Some(v);
                        changed.push("window.x");
                    }
                    if let Some(v) = args.parse_i32("window-y")? {
                        cfg.window.y = Some(v);
                        changed.push("window.y");
                    }
                }
                if let Some(v) = args.flag_bool("always-on-top")? {
                    cfg.window.always_on_top = v;
                    changed.push("window.alwaysOnTop");
                }
                if let Some(v) = args.flag_bool("desktop-layer")? {
                    cfg.window.desktop_layer = v;
                    changed.push("window.desktopLayer");
                }
                if let Some(v) = args.flag_bool("locked")? {
                    cfg.window.locked = v;
                    changed.push("window.locked");
                }
                if let Some(v) = args.str("language") {
                    let s = v.to_ascii_lowercase();
                    if s == "auto" || s == "system" || s == "null" {
                        cfg.language = None;
                    } else if i18n::Lang::from_code(&s).is_some() {
                        cfg.language = Some(s);
                    } else {
                        return Err(CliError::validation(format!(
                            "invalid --language '{s}' (allowed: ko, en, ja, auto)"
                        )));
                    }
                    changed.push("language");
                }
                if let Some(v) = args.flag_bool("auto-check-update")? {
                    cfg.auto_check_update = v;
                    changed.push("autoCheckUpdate");
                }
                if changed.is_empty() {
                    return Err(CliError::usage("config set requires at least one option"));
                }
                Ok(json!({
                    "changedFields": changed,
                    "grid": cfg.grid,
                    "theme": cfg.theme,
                    "window": cfg.window,
                    "language": cfg.language,
                    "autoCheckUpdate": cfg.auto_check_update,
                }))
            })?;
            Ok(OpOutcome {
                command: "config set".into(),
                backup_path,
                data,
                human: format!(
                    "{} config settings",
                    if ctx.dry_run { "would update" } else { "updated" }
                ),
                exit_code: EXIT_OK,
            })
        }
        other => Err(CliError::usage(format!("unknown config subcommand: '{other}'"))),
    }
}

pub fn handle_page(ctx: &ExecContext, sub: &str, args: &ParsedArgs) -> Result<OpOutcome, CliError> {
    match sub {
        "list" => {
            args.reject_unknown(&[])?;
            let (_, cfg) = read_config_strict(&ctx.config_path)?;
            let pages: Vec<Value> = cfg
                .pages
                .iter()
                .enumerate()
                .map(|(idx, p)| {
                    json!({
                        "index": idx,
                        "id": p.id,
                        "name": p.name,
                        "tileCount": p.slots.len(),
                        "active": cfg.active_page == Some(idx),
                    })
                })
                .collect();
            let mut human = format!("pages ({}):", cfg.pages.len());
            for (idx, p) in cfg.pages.iter().enumerate() {
                let mark = if cfg.active_page == Some(idx) { "*" } else { " " };
                human.push_str(&format!(
                    "\n  {mark}[{idx}] {} ({}) - {} tiles",
                    p.name,
                    p.id,
                    p.slots.len()
                ));
            }
            Ok(OpOutcome {
                command: "page list".into(),
                backup_path: None,
                data: json!({ "activePage": cfg.active_page, "pages": pages }),
                human,
                exit_code: EXIT_OK,
            })
        }
        "add" => {
            args.reject_unknown(&["id", "index", "set-active"])?;
            let name = args
                .positionals
                .first()
                .ok_or_else(|| CliError::usage("page add requires <name>"))?;
            if name.trim().is_empty() {
                return Err(CliError::usage("page name must not be empty"));
            }
            let set_active = args.flag_bool("set-active")?.unwrap_or(false);
            let req_id = args.str("id").map(str::to_string);
            let req_idx = args.parse_usize("index")?;

            let (backup_path, data) = mutate_config(ctx, "page add", |cfg| {
                let id = req_id.unwrap_or_else(|| new_id("page"));
                if cfg.pages.iter().any(|p| p.id == id) {
                    return Err(CliError::conflict(format!("page id already exists: '{id}'")));
                }
                let insert_idx = req_idx.unwrap_or(cfg.pages.len());
                if insert_idx > cfg.pages.len() {
                    return Err(CliError::usage(format!(
                        "--index {insert_idx} out of range (0..={})",
                        cfg.pages.len()
                    )));
                }
                if insert_idx < cfg.pages.len() {
                    remap_page_actions(cfg, &|pi| if pi >= insert_idx { pi + 1 } else { pi });
                }
                cfg.pages.insert(
                    insert_idx,
                    DeckPage {
                        id: id.clone(),
                        name: name.clone(),
                        slots: HashMap::new(),
                    },
                );
                if set_active {
                    cfg.active_page = Some(insert_idx);
                }
                Ok(json!({
                    "index": insert_idx,
                    "id": id,
                    "name": name,
                    "activePage": cfg.active_page,
                }))
            })?;
            Ok(OpOutcome {
                command: "page add".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} page '{}' at index {}",
                    if ctx.dry_run { "would add" } else { "added" },
                    name,
                    data["index"]
                ),
                exit_code: EXIT_OK,
            })
        }
        "rename" => {
            args.reject_unknown(&[])?;
            if args.positionals.len() < 2 {
                return Err(CliError::usage("page rename requires <page> <new-name>"));
            }
            let spec = &args.positionals[0];
            let new_name = &args.positionals[1];
            if new_name.trim().is_empty() {
                return Err(CliError::usage("new page name must not be empty"));
            }
            let (backup_path, data) = mutate_config(ctx, "page rename", |cfg| {
                let idx = resolve_page_index(&cfg.pages, spec)?;
                let old_name = std::mem::replace(&mut cfg.pages[idx].name, new_name.clone());
                Ok(json!({
                    "index": idx,
                    "id": cfg.pages[idx].id,
                    "oldName": old_name,
                    "newName": new_name,
                }))
            })?;
            Ok(OpOutcome {
                command: "page rename".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} page [{}]: '{}' -> '{}'",
                    if ctx.dry_run { "would rename" } else { "renamed" },
                    data["index"],
                    data["oldName"].as_str().unwrap_or(""),
                    new_name
                ),
                exit_code: EXIT_OK,
            })
        }
        "remove" => {
            args.reject_unknown(&[])?;
            let spec = args
                .positionals
                .first()
                .ok_or_else(|| CliError::usage("page remove requires <page>"))?;
            let (backup_path, data) = mutate_config(ctx, "page remove", |cfg| {
                if cfg.pages.len() <= 1 {
                    return Err(CliError::conflict("cannot remove the last remaining page"));
                }
                let idx = resolve_page_index(&cfg.pages, spec)?;
                let removed = cfg.pages.remove(idx);
                let new_len = cfg.pages.len();
                remap_page_actions(cfg, &|pi| {
                    if pi == idx {
                        idx.min(new_len - 1)
                    } else if pi > idx {
                        pi - 1
                    } else {
                        pi
                    }
                });
                Ok(json!({
                    "removedIndex": idx,
                    "removedId": removed.id,
                    "removedName": removed.name,
                    "removedTileCount": removed.slots.len(),
                    "pageCount": cfg.pages.len(),
                    "activePage": cfg.active_page,
                }))
            })?;
            Ok(OpOutcome {
                command: "page remove".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} page '{}' [{}]",
                    if ctx.dry_run { "would remove" } else { "removed" },
                    data["removedName"].as_str().unwrap_or(""),
                    data["removedIndex"]
                ),
                exit_code: EXIT_OK,
            })
        }
        "move" => {
            args.reject_unknown(&["to"])?;
            let spec = args
                .positionals
                .first()
                .ok_or_else(|| CliError::usage("page move requires <page> --to <index>"))?;
            let to_idx = args
                .parse_usize("to")?
                .ok_or_else(|| CliError::usage("page move requires --to <index>"))?;
            let (backup_path, data) = mutate_config(ctx, "page move", |cfg| {
                let from_idx = resolve_page_index(&cfg.pages, spec)?;
                if to_idx >= cfg.pages.len() {
                    return Err(CliError::usage(format!(
                        "--to {to_idx} out of range (0..={})",
                        cfg.pages.len().saturating_sub(1)
                    )));
                }
                if from_idx != to_idx {
                    let page = cfg.pages.remove(from_idx);
                    cfg.pages.insert(to_idx, page);
                    remap_page_actions(cfg, &|pi| {
                        if pi == from_idx {
                            to_idx
                        } else if from_idx < to_idx && pi > from_idx && pi <= to_idx {
                            pi - 1
                        } else if to_idx < from_idx && pi >= to_idx && pi < from_idx {
                            pi + 1
                        } else {
                            pi
                        }
                    });
                }
                Ok(json!({
                    "id": cfg.pages[to_idx].id,
                    "name": cfg.pages[to_idx].name,
                    "fromIndex": from_idx,
                    "toIndex": to_idx,
                    "activePage": cfg.active_page,
                }))
            })?;
            Ok(OpOutcome {
                command: "page move".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} page '{}' from {} to {}",
                    if ctx.dry_run { "would move" } else { "moved" },
                    data["name"].as_str().unwrap_or(""),
                    data["fromIndex"],
                    data["toIndex"]
                ),
                exit_code: EXIT_OK,
            })
        }
        "set-active" => {
            args.reject_unknown(&[])?;
            let spec = args
                .positionals
                .first()
                .ok_or_else(|| CliError::usage("page set-active requires <page>"))?;
            let (backup_path, data) = mutate_config(ctx, "page set-active", |cfg| {
                let idx = resolve_page_index(&cfg.pages, spec)?;
                cfg.active_page = Some(idx);
                Ok(json!({
                    "activePage": idx,
                    "id": cfg.pages[idx].id,
                    "name": cfg.pages[idx].name,
                }))
            })?;
            Ok(OpOutcome {
                command: "page set-active".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} active page to [{}] '{}'",
                    if ctx.dry_run { "would set" } else { "set" },
                    data["activePage"],
                    data["name"].as_str().unwrap_or("")
                ),
                exit_code: EXIT_OK,
            })
        }
        other => Err(CliError::usage(format!("unknown page subcommand: '{other}'"))),
    }
}

fn collect_tiles_recursive(
    page: &DeckPage,
    page_index: usize,
    slots: &HashMap<String, ButtonItem>,
    folder_path: &mut Vec<String>,
    recursive: bool,
    out: &mut Vec<Value>,
) {
    for key in sorted_slot_keys(slots) {
        let item = &slots[&key];
        out.push(tile_summary_json(page, page_index, folder_path, &key, item));
        if recursive {
            if let ButtonAction::DeckFolder { slots: inner, .. } = &item.action {
                folder_path.push(key);
                collect_tiles_recursive(page, page_index, inner, folder_path, true, out);
                folder_path.pop();
            }
        }
    }
}

pub fn handle_tile(ctx: &ExecContext, sub: &str, args: &ParsedArgs) -> Result<OpOutcome, CliError> {
    match sub {
        "list" => {
            args.reject_unknown(&["page", "all-pages", "folder", "recursive"])?;
            let (_, cfg) = read_config_strict(&ctx.config_path)?;
            let all_pages = args.flag_bool("all-pages")?.unwrap_or(false);
            let recursive = args.flag_bool("recursive")?.unwrap_or(false);
            let mut tiles = Vec::new();
            if all_pages {
                if args.has("page") || args.has("folder") {
                    return Err(CliError::usage("--all-pages cannot be combined with --page or --folder"));
                }
                for (pi, page) in cfg.pages.iter().enumerate() {
                    let mut fp = Vec::new();
                    collect_tiles_recursive(page, pi, &page.slots, &mut fp, recursive, &mut tiles);
                }
            } else {
                let page_idx = match args.str("page") {
                    Some(spec) => resolve_page_index(&cfg.pages, spec)?,
                    None => cfg.active_page.unwrap_or(0).min(cfg.pages.len().saturating_sub(1)),
                };
                let page = &cfg.pages[page_idx];
                let mut fp = resolve_folder_path(page, args.str("folder"))?;
                let slots = slots_at(page, &fp)?;
                collect_tiles_recursive(page, page_idx, slots, &mut fp, recursive, &mut tiles);
            }
            let mut human = format!("tiles ({}):", tiles.len());
            for t in &tiles {
                let folder = t["folder"].as_str().map(|f| format!(" folder={f}")).unwrap_or_default();
                human.push_str(&format!(
                    "\n  p{} slot {}{folder} [{}] {} ({})",
                    t["pageIndex"],
                    t["slot"],
                    t["type"].as_str().unwrap_or(""),
                    t["item"]["label"].as_str().unwrap_or(""),
                    t["item"]["id"].as_str().unwrap_or("")
                ));
            }
            Ok(OpOutcome {
                command: "tile list".into(),
                backup_path: None,
                data: json!({ "count": tiles.len(), "tiles": tiles }),
                human,
                exit_code: EXIT_OK,
            })
        }
        "get" => {
            args.reject_unknown(&["page", "folder", "slot", "id"])?;
            let (_, cfg) = read_config_strict(&ctx.config_path)?;
            let loc = locate_tile(&cfg, args)?;
            let page = &cfg.pages[loc.page_index];
            let item = &slots_at(page, &loc.folder_path)?[&loc.slot_key];
            let data = tile_summary_json(page, loc.page_index, &loc.folder_path, &loc.slot_key, item);
            let human = serde_json::to_string_pretty(&data).unwrap_or_default();
            Ok(OpOutcome {
                command: "tile get".into(),
                backup_path: None,
                data,
                human,
                exit_code: EXIT_OK,
            })
        }
        "add" => {
            args.reject_unknown(&[
                "page",
                "folder",
                "slot",
                "force",
                "id",
                "label",
                "show-label",
                "font-size",
                "text-color",
                "bg-color",
                "clear-bg-color",
                "bg-opacity",
                "clear-bg-opacity",
                "badge",
                "clear-badge",
                "accent-color",
                "clear-accent-color",
                "icon",
                "clear-icon",
                "type",
                "action-json",
                "item-json",
                "exe",
                "args",
                "work-dir",
                "proc-name",
                "class-hint",
                "title-hint",
                "toggle-minimize",
                "no-window-wait",
                "path",
                "url",
                "command",
                "step",
                "target",
                "device-id",
                "keys",
                "key",
                "target-page",
                "steps-json",
                "kind",
                "metrics",
                "stock",
                "market",
                "symbol",
                "rows-json",
                "interval-ms",
                "confirmed",
            ])?;
            let page_spec = args
                .str("page")
                .ok_or_else(|| CliError::usage("tile add requires --page <id|index|name>"))?;
            let force = args.flag_bool("force")?.unwrap_or(false);

            let (backup_path, data) = mutate_config(ctx, "tile add", |cfg| {
                let page_idx = resolve_page_index(&cfg.pages, page_spec)?;
                let folder_path = resolve_folder_path(&cfg.pages[page_idx], args.str("folder"))?;
                let capacity = grid_capacity(cfg);

                let mut item = if let Some(raw_item) = args.str("item-json") {
                    let parsed: ButtonItem = serde_json::from_str(raw_item)
                        .map_err(|e| CliError::validation(format!("invalid --item-json: {e}")))?;
                    if !fits_at_depth(&parsed, folder_path.len()) {
                        return Err(CliError::conflict(format!(
                            "folder depth limit ({MAX_FOLDER_DEPTH}) exceeded"
                        )));
                    }
                    parsed
                } else {
                    let action = build_action_from_args(cfg, args, folder_path.len())?;
                    let is_sys_stats = matches!(
                        &action,
                        ButtonAction::Widget { kind, .. } if kind == "sys_stats"
                    );
                    let default_label = match &action {
                        ButtonAction::Url { url } => url.clone(),
                        ButtonAction::Folder { path } => Path::new(path)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(path)
                            .to_string(),
                        ButtonAction::App { exe, .. } => Path::new(exe)
                            .file_stem()
                            .and_then(|n| n.to_str())
                            .unwrap_or("App")
                            .to_string(),
                        ButtonAction::DeckFolder { .. } => "Folder".into(),
                        ButtonAction::Widget { kind, symbol, .. } => {
                            symbol.clone().unwrap_or_else(|| kind.clone())
                        }
                        _ => action_type_name(&action),
                    };
                    ButtonItem {
                        id: new_id("btn"),
                        label: default_label,
                        show_label: true,
                        font_size: 13,
                        text_color: if is_sys_stats {
                            String::new()
                        } else {
                            "#FFFFFF".into()
                        },
                        bg_color: None,
                        bg_opacity: None,
                        icon_path: None,
                        badge: None,
                        accent_color: None,
                        action,
                    }
                };
                apply_visual_flags(ctx, &mut item, args)?;

                let target_slots = slots_at_mut(&mut cfg.pages[page_idx], &folder_path)?;
                let slot_num = match args.str("slot") {
                    Some(raw) => parse_slot_index(raw, capacity)?,
                    None => first_free_slot(target_slots, capacity).ok_or_else(|| {
                        CliError::conflict(format!("no free slot in grid (capacity: {capacity})"))
                    })?,
                };
                let slot_key = slot_num.to_string();
                if target_slots.contains_key(&slot_key) && !force {
                    return Err(CliError::conflict(format!(
                        "slot {slot_key} is already occupied; pass --force to replace"
                    )));
                }
                let replaced = target_slots.insert(slot_key.clone(), item);
                let page = &cfg.pages[page_idx];
                let inserted = &slots_at(page, &folder_path)?[&slot_key];
                let mut summary = tile_summary_json(page, page_idx, &folder_path, &slot_key, inserted);
                if let Some(obj) = summary.as_object_mut() {
                    obj.insert("replaced".into(), Value::Bool(replaced.is_some()));
                }
                Ok(summary)
            })?;
            Ok(OpOutcome {
                command: "tile add".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} tile '{}' at page {} slot {}",
                    if ctx.dry_run { "would add" } else { "added" },
                    data["item"]["label"].as_str().unwrap_or(""),
                    data["pageIndex"],
                    data["slot"]
                ),
                exit_code: EXIT_OK,
            })
        }
        "update" => {
            args.reject_unknown(&[
                "page",
                "folder",
                "slot",
                "id",
                "label",
                "show-label",
                "font-size",
                "text-color",
                "bg-color",
                "clear-bg-color",
                "bg-opacity",
                "clear-bg-opacity",
                "badge",
                "clear-badge",
                "accent-color",
                "clear-accent-color",
                "icon",
                "clear-icon",
                "type",
                "action-json",
                "exe",
                "args",
                "work-dir",
                "proc-name",
                "class-hint",
                "title-hint",
                "toggle-minimize",
                "no-window-wait",
                "path",
                "url",
                "command",
                "step",
                "target",
                "device-id",
                "clear-device-id",
                "keys",
                "key",
                "target-page",
                "steps-json",
                "kind",
                "metrics",
                "stock",
                "market",
                "symbol",
                "rows-json",
                "interval-ms",
                "confirmed",
            ])?;
            let (backup_path, data) = mutate_config(ctx, "tile update", |cfg| {
                let loc = locate_tile(cfg, args)?;
                let mut updated_action = if args.has("type") || args.has("action-json") {
                    Some(build_action_from_args(cfg, args, loc.folder_path.len())?)
                } else {
                    None
                };
                // Clone immutable view for page-index resolution when patching in place.
                let cfg_snapshot = cfg.clone();
                let mut visual_args = args.clone();
                // --id is the selector in tile update, never overwritten accidentally.
                visual_args.flags.remove("id");

                let slots = slots_at_mut(&mut cfg.pages[loc.page_index], &loc.folder_path)?;
                let item = slots
                    .get_mut(&loc.slot_key)
                    .ok_or_else(|| CliError::not_found("tile disappeared during update"))?;
                if let Some(new_action) = updated_action.take() {
                    item.action = new_action;
                } else if has_action_patch_flags(args) {
                    patch_existing_action(&mut item.action, &cfg_snapshot, args)?;
                }
                apply_visual_flags(ctx, item, &visual_args)?;
                let page = &cfg.pages[loc.page_index];
                let saved = &slots_at(page, &loc.folder_path)?[&loc.slot_key];
                Ok(tile_summary_json(page, loc.page_index, &loc.folder_path, &loc.slot_key, saved))
            })?;
            Ok(OpOutcome {
                command: "tile update".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} tile '{}' at page {} slot {}",
                    if ctx.dry_run { "would update" } else { "updated" },
                    data["item"]["label"].as_str().unwrap_or(""),
                    data["pageIndex"],
                    data["slot"]
                ),
                exit_code: EXIT_OK,
            })
        }
        "remove" => {
            args.reject_unknown(&["page", "folder", "slot", "id", "to-vault"])?;
            let to_vault = args.flag_bool("to-vault")?.unwrap_or(false);
            let (backup_path, data) = mutate_config(ctx, "tile remove", |cfg| {
                let loc = locate_tile(cfg, args)?;
                let slots = slots_at_mut(&mut cfg.pages[loc.page_index], &loc.folder_path)?;
                let removed = slots
                    .remove(&loc.slot_key)
                    .ok_or_else(|| CliError::not_found("tile not found"))?;
                let label = removed.label.clone();
                let id = removed.id.clone();
                if to_vault {
                    cfg.vault.push(removed);
                }
                Ok(json!({
                    "pageIndex": loc.page_index,
                    "folder": format_folder_path(&loc.folder_path),
                    "slot": loc.slot_key.parse::<usize>().ok(),
                    "removedId": id,
                    "removedLabel": label,
                    "movedToVault": to_vault,
                }))
            })?;
            Ok(OpOutcome {
                command: "tile remove".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} tile '{}'{}",
                    if ctx.dry_run { "would remove" } else { "removed" },
                    data["removedLabel"].as_str().unwrap_or(""),
                    if to_vault { " (to vault)" } else { "" }
                ),
                exit_code: EXIT_OK,
            })
        }
        "move" => {
            args.reject_unknown(&[
                "from-page",
                "from-folder",
                "from-slot",
                "to-page",
                "to-folder",
                "to-slot",
                "force",
            ])?;
            let from_page_spec = args
                .str("from-page")
                .ok_or_else(|| CliError::usage("tile move requires --from-page <page>"))?;
            let from_slot_raw = args
                .str("from-slot")
                .ok_or_else(|| CliError::usage("tile move requires --from-slot <n>"))?;
            let force = args.flag_bool("force")?.unwrap_or(false);

            let (backup_path, data) = mutate_config(ctx, "tile move", |cfg| {
                let capacity = grid_capacity(cfg);
                let from_page = resolve_page_index(&cfg.pages, from_page_spec)?;
                let from_folder = resolve_folder_path(&cfg.pages[from_page], args.str("from-folder"))?;
                let from_slot = parse_slot_index(from_slot_raw, capacity)?.to_string();

                let to_page = match args.str("to-page") {
                    Some(spec) => resolve_page_index(&cfg.pages, spec)?,
                    None => from_page,
                };
                let to_folder = resolve_folder_path(&cfg.pages[to_page], args.str("to-folder"))?;

                if is_inside_own_tree(to_page, &to_folder, from_page, &from_folder, &from_slot) {
                    return Err(CliError::conflict("cannot move a folder inside itself"));
                }

                let item = slots_at(&cfg.pages[from_page], &from_folder)?
                    .get(&from_slot)
                    .cloned()
                    .ok_or_else(|| CliError::not_found(format!("source tile not found at slot {from_slot}")))?;
                if !fits_at_depth(&item, to_folder.len()) {
                    return Err(CliError::conflict(format!(
                        "moving tile here would exceed MAX_FOLDER_DEPTH ({MAX_FOLDER_DEPTH})"
                    )));
                }

                let same_container = from_page == to_page && from_folder == to_folder;
                let dest_slot_num = match args.str("to-slot") {
                    Some(raw) => parse_slot_index(raw, capacity)?,
                    None => {
                        let dest_slots = slots_at(&cfg.pages[to_page], &to_folder)?;
                        first_free_slot(dest_slots, capacity).ok_or_else(|| {
                            CliError::conflict(format!("target grid is full (capacity: {capacity})"))
                        })?
                    }
                };
                let dest_slot = dest_slot_num.to_string();

                if same_container && from_slot == dest_slot {
                    return Ok(json!({
                        "moved": false,
                        "pageIndex": to_page,
                        "folder": format_folder_path(&to_folder),
                        "slot": dest_slot_num,
                    }));
                }

                let dest_occupied = slots_at(&cfg.pages[to_page], &to_folder)?.contains_key(&dest_slot);
                if dest_occupied && !force {
                    return Err(CliError::conflict(format!(
                        "target slot {dest_slot} is already occupied; pass --force to replace"
                    )));
                }

                let src_slots = slots_at_mut(&mut cfg.pages[from_page], &from_folder)?;
                let moving = src_slots
                    .remove(&from_slot)
                    .ok_or_else(|| CliError::not_found("source tile missing"))?;
                let dst_slots = slots_at_mut(&mut cfg.pages[to_page], &to_folder)?;
                let replaced = dst_slots.insert(dest_slot.clone(), moving).is_some();

                Ok(json!({
                    "moved": true,
                    "fromPageIndex": from_page,
                    "fromFolder": format_folder_path(&from_folder),
                    "fromSlot": from_slot.parse::<usize>().ok(),
                    "toPageIndex": to_page,
                    "toFolder": format_folder_path(&to_folder),
                    "toSlot": dest_slot_num,
                    "replaced": replaced,
                }))
            })?;
            Ok(OpOutcome {
                command: "tile move".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} tile from p{} s{} to p{} s{}",
                    if ctx.dry_run { "would move" } else { "moved" },
                    data["fromPageIndex"],
                    data["fromSlot"],
                    data["toPageIndex"],
                    data["toSlot"]
                ),
                exit_code: EXIT_OK,
            })
        }
        "swap" => {
            args.reject_unknown(&["page", "folder", "slot-a", "slot-b", "page-b", "folder-b"])?;
            let page_a_spec = args
                .str("page")
                .ok_or_else(|| CliError::usage("tile swap requires --page <page>"))?;
            let slot_a_raw = args
                .str("slot-a")
                .ok_or_else(|| CliError::usage("tile swap requires --slot-a <n>"))?;
            let slot_b_raw = args
                .str("slot-b")
                .ok_or_else(|| CliError::usage("tile swap requires --slot-b <n>"))?;

            let (backup_path, data) = mutate_config(ctx, "tile swap", |cfg| {
                let capacity = grid_capacity(cfg);
                let page_a = resolve_page_index(&cfg.pages, page_a_spec)?;
                let folder_a = resolve_folder_path(&cfg.pages[page_a], args.str("folder"))?;
                let slot_a_num = parse_slot_index(slot_a_raw, capacity)?;
                let slot_a = slot_a_num.to_string();

                let page_b = match args.str("page-b") {
                    Some(spec) => resolve_page_index(&cfg.pages, spec)?,
                    None => page_a,
                };
                let folder_b = if args.has("folder-b") {
                    resolve_folder_path(&cfg.pages[page_b], args.str("folder-b"))?
                } else if args.has("page-b") {
                    Vec::new()
                } else {
                    folder_a.clone()
                };
                let slot_b_num = parse_slot_index(slot_b_raw, capacity)?;
                let slot_b = slot_b_num.to_string();

                if is_inside_own_tree(page_b, &folder_b, page_a, &folder_a, &slot_a)
                    || is_inside_own_tree(page_a, &folder_a, page_b, &folder_b, &slot_b)
                {
                    return Err(CliError::conflict("cannot swap a folder with a slot inside itself"));
                }

                let item_a = slots_at(&cfg.pages[page_a], &folder_a)?.get(&slot_a).cloned();
                let item_b = slots_at(&cfg.pages[page_b], &folder_b)?.get(&slot_b).cloned();
                if item_a.is_none() && item_b.is_none() {
                    return Err(CliError::not_found("both swap slots are empty"));
                }
                if let Some(ref a) = item_a {
                    if !fits_at_depth(a, folder_b.len()) {
                        return Err(CliError::conflict(format!(
                            "swap would exceed MAX_FOLDER_DEPTH ({MAX_FOLDER_DEPTH})"
                        )));
                    }
                }
                if let Some(ref b) = item_b {
                    if !fits_at_depth(b, folder_a.len()) {
                        return Err(CliError::conflict(format!(
                            "swap would exceed MAX_FOLDER_DEPTH ({MAX_FOLDER_DEPTH})"
                        )));
                    }
                }

                if page_a == page_b && folder_a == folder_b && slot_a == slot_b {
                    return Ok(json!({
                        "swapped": false,
                        "pageA": page_a,
                        "slotA": slot_a_num,
                        "pageB": page_b,
                        "slotB": slot_b_num,
                    }));
                }

                {
                    let slots_a = slots_at_mut(&mut cfg.pages[page_a], &folder_a)?;
                    match item_b {
                        Some(b) => {
                            slots_a.insert(slot_a.clone(), b);
                        }
                        None => {
                            slots_a.remove(&slot_a);
                        }
                    }
                }
                {
                    let slots_b = slots_at_mut(&mut cfg.pages[page_b], &folder_b)?;
                    match item_a {
                        Some(a) => {
                            slots_b.insert(slot_b.clone(), a);
                        }
                        None => {
                            slots_b.remove(&slot_b);
                        }
                    }
                }

                Ok(json!({
                    "swapped": true,
                    "pageA": page_a,
                    "folderA": format_folder_path(&folder_a),
                    "slotA": slot_a_num,
                    "pageB": page_b,
                    "folderB": format_folder_path(&folder_b),
                    "slotB": slot_b_num,
                }))
            })?;
            Ok(OpOutcome {
                command: "tile swap".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} p{} s{} <-> p{} s{}",
                    if ctx.dry_run { "would swap" } else { "swapped" },
                    data["pageA"],
                    data["slotA"],
                    data["pageB"],
                    data["slotB"]
                ),
                exit_code: EXIT_OK,
            })
        }
        other => Err(CliError::usage(format!("unknown tile subcommand: '{other}'"))),
    }
}

pub fn handle_icon(ctx: &ExecContext, sub: &str, args: &ParsedArgs) -> Result<OpOutcome, CliError> {
    match sub {
        "set" => {
            args.reject_unknown(&["page", "folder", "slot", "id", "file", "asset"])?;
            let file_opt = args.str("file");
            let asset_opt = args.str("asset");
            match (file_opt, asset_opt) {
                (Some(_), Some(_)) => {
                    return Err(CliError::usage("specify either --file or --asset, not both"));
                }
                (None, None) => {
                    return Err(CliError::usage("icon set requires --file <path> or --asset <rel-path>"));
                }
                _ => {}
            }
            let (backup_path, data) = mutate_config(ctx, "icon set", |cfg| {
                let loc = locate_tile(cfg, args)?;
                let icon_path = if let Some(file) = file_opt {
                    resolve_icon_for_write(ctx, file)?
                } else {
                    let rel = asset_opt.unwrap().replace('\\', "/");
                    if !ctx.data_dir().join(&rel).is_file() {
                        return Err(CliError::not_found(format!("asset not found: {rel}")));
                    }
                    rel
                };
                let slots = slots_at_mut(&mut cfg.pages[loc.page_index], &loc.folder_path)?;
                let item = slots
                    .get_mut(&loc.slot_key)
                    .ok_or_else(|| CliError::not_found("tile not found"))?;
                item.icon_path = Some(icon_path.clone());
                Ok(json!({
                    "pageIndex": loc.page_index,
                    "folder": format_folder_path(&loc.folder_path),
                    "slot": loc.slot_key.parse::<usize>().ok(),
                    "id": item.id,
                    "iconPath": icon_path,
                    "copied": file_opt.is_some() && !ctx.dry_run,
                }))
            })?;
            Ok(OpOutcome {
                command: "icon set".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} icon for '{}' -> {}",
                    if ctx.dry_run { "would set" } else { "set" },
                    data["id"].as_str().unwrap_or(""),
                    data["iconPath"].as_str().unwrap_or("")
                ),
                exit_code: EXIT_OK,
            })
        }
        "clear" => {
            args.reject_unknown(&["page", "folder", "slot", "id"])?;
            let (backup_path, data) = mutate_config(ctx, "icon clear", |cfg| {
                let loc = locate_tile(cfg, args)?;
                let slots = slots_at_mut(&mut cfg.pages[loc.page_index], &loc.folder_path)?;
                let item = slots
                    .get_mut(&loc.slot_key)
                    .ok_or_else(|| CliError::not_found("tile not found"))?;
                let prev = item.icon_path.take();
                Ok(json!({
                    "pageIndex": loc.page_index,
                    "folder": format_folder_path(&loc.folder_path),
                    "slot": loc.slot_key.parse::<usize>().ok(),
                    "id": item.id,
                    "previousIconPath": prev,
                }))
            })?;
            Ok(OpOutcome {
                command: "icon clear".into(),
                backup_path,
                data: data.clone(),
                human: format!(
                    "{} icon for '{}'",
                    if ctx.dry_run { "would clear" } else { "cleared" },
                    data["id"].as_str().unwrap_or("")
                ),
                exit_code: EXIT_OK,
            })
        }
        other => Err(CliError::usage(format!("unknown icon subcommand: '{other}'"))),
    }
}

pub fn handle_backup(ctx: &ExecContext, sub: &str, args: &ParsedArgs) -> Result<OpOutcome, CliError> {
    match sub {
        "list" => {
            args.reject_unknown(&[])?;
            let backups = backup::list_backups(&ctx.config_path).map_err(CliError::runtime)?;
            let mut human = format!("backups ({}):", backups.len());
            for b in &backups {
                human.push_str(&format!(
                    "\n  {} [{}] {} bytes {}",
                    b.id, b.kind, b.size_bytes, b.created_at
                ));
            }
            Ok(OpOutcome {
                command: "backup list".into(),
                backup_path: None,
                data: json!({
                    "backupsDir": backup::backups_dir_for(&ctx.config_path).to_string_lossy(),
                    "count": backups.len(),
                    "backups": backups,
                }),
                human,
                exit_code: EXIT_OK,
            })
        }
        "create" => {
            args.reject_unknown(&["label"])?;
            if !ctx.config_path.exists() {
                return Err(CliError::not_found(format!(
                    "config file not found: {}",
                    ctx.config_path.display()
                )));
            }
            if ctx.dry_run {
                return Ok(OpOutcome {
                    command: "backup create".into(),
                    backup_path: None,
                    data: json!({
                        "created": false,
                        "label": args.str("label"),
                    }),
                    human: "would create manual backup".into(),
                    exit_code: EXIT_OK,
                });
            }
            let entry = backup::create_backup(&ctx.config_path, "manual", args.str("label"))
                .map_err(CliError::runtime)?;
            let path = entry.path.clone();
            Ok(OpOutcome {
                command: "backup create".into(),
                backup_path: Some(path.clone()),
                data: serde_json::to_value(&entry).map_err(|e| CliError::runtime(e.to_string()))?,
                human: format!("created backup: {path}"),
                exit_code: EXIT_OK,
            })
        }
        "restore" => {
            args.reject_unknown(&[])?;
            let target = args
                .positionals
                .first()
                .ok_or_else(|| CliError::usage("backup restore requires <id-or-path>"))?;
            let (source, pre_backup, restored_cfg) =
                backup::restore_backup(&ctx.config_path, target, ctx.dry_run).map_err(|e| {
                    if e.contains("backup not found") {
                        CliError::not_found(e)
                    } else if e.contains("not a valid TouchDeck config") {
                        CliError::validation(e)
                    } else {
                        CliError::runtime(e)
                    }
                })?;
            let pre_path = pre_backup.map(|b| b.path);
            let data = json!({
                "restored": !ctx.dry_run,
                "sourcePath": source.to_string_lossy(),
                "pageCount": restored_cfg.pages.len(),
                "version": restored_cfg.version,
            });
            Ok(OpOutcome {
                command: "backup restore".into(),
                backup_path: pre_path,
                data,
                human: format!(
                    "{} config from {}",
                    if ctx.dry_run { "would restore" } else { "restored" },
                    source.display()
                ),
                exit_code: EXIT_OK,
            })
        }
        other => Err(CliError::usage(format!("unknown backup subcommand: '{other}'"))),
    }
}
