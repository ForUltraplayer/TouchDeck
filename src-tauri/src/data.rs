// @file data.rs
// @brief Data tiles: values read from local HTTP JSON (loopback hosts only, plain GET, no proxy,
//        no redirects), the built-in source definitions that turn a program's sensor list into
//        tile rows, the per-URL cache with the worker that fetches each watched URL once per
//        interval, and the DPAPI store of Basic auth credentials per loopback port.

use crate::config;
use crate::net::{self, NetError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(1);
// The sensor list is one larger response, read only when the editor asks for it.
const LIST_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_BYTES: usize = 1024 * 1024;
const MAX_TEXT_CHARS: usize = 32;

/// DPAPI-encrypted Basic auth credentials, next to config.json in the data folder.
pub const DATA_SECRETS_FILE: &str = "data_secrets.dat";
const DPAPI_ENTROPY: &[u8] = b"TouchDeck.data";

// Each file describes one program's local HTTP JSON. Program knowledge lives in these files, not
// in code: the list and value parts are read by the generic interpreter below.
const BUILTIN_SOURCES: &[&str] = &[include_str!("sources/lhm.json")];

const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

// ---------------------------------------------------------------------------
// URLs, pointers and values (pure)
// ---------------------------------------------------------------------------

/// A URL the data tiles may request: `http`, one of the three loopback host spellings, a port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalUrl {
    host: &'static str,
    port: u16,
    /// Path and query, starting with '/'.
    path: String,
}

impl LocalUrl {
    /// The only place a tile URL is checked. Anything but plain ASCII without spaces, backslashes,
    /// fragments or userinfo is refused, so only the parsed parts ever reach WinHTTP.
    pub fn parse(text: &str) -> Option<LocalUrl> {
        if text.bytes().any(|b| b <= b' ' || b >= 0x7f || b == b'\\' || b == b'#') {
            return None;
        }
        let rest = text.get(..7).filter(|s| s.eq_ignore_ascii_case("http://")).map(|_| &text[7..])?;
        let (authority, tail) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        if authority.contains('@') {
            return None;
        }
        let (host, port) = if authority.starts_with('[') {
            authority.split_at(authority.find(']')? + 1)
        } else {
            authority.split_at(authority.find(':').unwrap_or(authority.len()))
        };
        let host = *LOOPBACK_HOSTS.iter().find(|h| h.eq_ignore_ascii_case(host))?;
        let port = match port.strip_prefix(':') {
            None if port.is_empty() => 80,
            Some(p) if (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()) => {
                p.parse::<u16>().ok().filter(|&n| n != 0)?
            }
            _ => return None,
        };
        let path = if tail.starts_with('/') { tail.to_string() } else { format!("/{tail}") };
        Some(LocalUrl { host, port, path })
    }

    fn with_path(&self, path: &str) -> LocalUrl {
        LocalUrl { host: self.host, port: self.port, path: path.into() }
    }

    // Backoff after a refused connection covers every URL of the same server.
    fn origin(&self) -> Origin {
        (self.host, self.port)
    }
}

/// Host spelling and port. A spelling can fail while another reaches the server (`localhost`
/// tries `[::1]` first), so reachability is kept per origin.
type Origin = (&'static str, u16);

impl std::fmt::Display for LocalUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "http://{}:{}{}", self.host, self.port, self.path)
    }
}

// RFC 6901: the whole document or a path of '/'-prefixed tokens.
fn valid_pointer(pointer: &str) -> bool {
    pointer.is_empty() || pointer.starts_with('/')
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Scalar {
    Number(f64),
    Bool(bool),
    Text(String),
}

// "-12", "51.9": a dot-decimal number written as text. Exponents, "NaN" and "inf" stay text.
fn is_plain_number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (int, frac) = digits.split_once('.').unwrap_or((digits, "0"));
    !int.is_empty() && !frac.is_empty() && int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
}

fn scalar_of(value: &Value) -> Result<Scalar, Fail> {
    match value {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()).map(Scalar::Number).ok_or(Fail::Missing),
        Value::Bool(b) => Ok(Scalar::Bool(*b)),
        // Hundreds of digits parse to infinity, which JSON cannot carry: not a value to show.
        Value::String(s) if is_plain_number(s.trim()) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|f| f.is_finite())
            .map(Scalar::Number)
            .ok_or_else(|| Fail::Format("number out of range".into())),
        Value::String(s) => Ok(Scalar::Text(s.chars().take(MAX_TEXT_CHARS).collect())),
        // LibreHardwareMonitor writes a NaN reading as null: the sensor has no value right now.
        Value::Null => Err(Fail::Missing),
        Value::Array(_) | Value::Object(_) => Err(Fail::Format("not a single value".into())),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    /// Not fetched yet.
    Pending,
    /// Nothing answered: not running, wrong port, connection refused or timed out, or the
    /// server broke the answer off.
    Unreachable,
    /// The server answered, but the pointer finds nothing (or the source says the item is gone).
    Missing,
    /// Not JSON, over 1 MiB, an HTTP status other than 200, 401 and 403, or not a single value.
    Format,
    /// The URL or pointer breaks the rules (not loopback, not http, ...): never requested.
    Invalid,
    /// HTTP 401 or 403: the server wants a (different) login. Tiles and the editor both report it.
    Auth,
}

#[derive(Debug, Clone, PartialEq)]
enum Fail {
    /// Nothing listens: every URL of the server backs off together.
    Unreachable(String),
    Timeout,
    /// The server took the request and broke the answer off: this URL alone backs off.
    Dropped(String),
    Missing,
    Format(String),
    /// HTTP status, 401 or 403.
    Auth(u32),
}

impl From<NetError> for Fail {
    fn from(e: NetError) -> Fail {
        match e {
            NetError::Connect(m) => Fail::Unreachable(m),
            NetError::Timeout => Fail::Timeout,
            NetError::Dropped(m) => Fail::Dropped(m),
            NetError::Status(s @ (401 | 403)) => Fail::Auth(s),
            NetError::Status(s) => Fail::Format(format!("HTTP {s}")),
            NetError::TooLarge => Fail::Format("response over 1 MiB".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DataValue {
    pub status: Status,
    pub value: Option<Scalar>,
    pub message: Option<String>,
    /// Hardware-node temperature [warn, crit] thresholds when the source exposes High Limit and
    /// Critical High Limit (DDR5 DIMM) or Warning / Critical Temperature (NVMe) sensors on the
    /// same hardware node.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<[f64; 2]>,
}

impl DataValue {
    fn status(status: Status, message: Option<String>) -> DataValue {
        DataValue { status, value: None, message, limits: None }
    }

    fn of_fail(fail: &Fail) -> DataValue {
        match fail {
            Fail::Unreachable(m) => DataValue::status(Status::Unreachable, Some(m.clone())),
            Fail::Timeout => DataValue::status(Status::Unreachable, Some("timeout".into())),
            Fail::Dropped(m) => DataValue::status(Status::Unreachable, Some(m.clone())),
            Fail::Missing => DataValue::status(Status::Missing, None),
            Fail::Format(m) => DataValue::status(Status::Format, Some(m.clone())),
            Fail::Auth(s) => DataValue::status(Status::Auth, Some(format!("HTTP {s}"))),
        }
    }

    fn of_body(body: &Value, pointer: &str) -> DataValue {
        match body.pointer(pointer).map(scalar_of) {
            None => DataValue::status(Status::Missing, None),
            Some(Ok(v)) => DataValue { status: Status::Ok, value: Some(v), message: None, limits: None },
            Some(Err(f)) => DataValue::of_fail(&f),
        }
    }

    fn with_limits(mut self, limits: Option<[f64; 2]>) -> DataValue {
        self.limits = limits;
        self
    }
}

// Retry delay after `failures` consecutive failures: base, 2x, 4x, ... up to cap (5, 10, 20, 30 s).
fn backoff(failures: u32, base: Duration, cap: Duration) -> Duration {
    base.saturating_mul(1u32 << failures.saturating_sub(1).min(16)).min(cap)
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    bytes
        .chunks(3)
        .flat_map(|c| {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            (0..4).map(move |i| if i <= c.len() { ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' })
        })
        .collect()
}

// Query values keep only unreserved characters and '/'; everything else, '%' included, is
// escaped, so an id that already holds "%7B" reaches the server as "%7B" after one decode.
fn encode_query(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn fetch_json(url: &LocalUrl, auth: Option<&str>, total: Duration) -> Result<Value, Fail> {
    let headers = auth.map(|token| format!("Authorization: Basic {token}\r\n")).unwrap_or_default();
    let body = net::get(&net::Get {
        host: url.host,
        port: url.port,
        path: &url.path,
        secure: false,
        use_proxy: false,
        follow_redirects: false,
        windows_logon: false,
        connect_timeout: CONNECT_TIMEOUT,
        total_timeout: total,
        max_bytes: MAX_BYTES,
        headers: &headers,
    })?;
    serde_json::from_slice(&body).map_err(|_| Fail::Format("not JSON".into()))
}

// ---------------------------------------------------------------------------
// Source definitions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceDef {
    pub id: String,
    pub name: String,
    /// Name on the source card when the full name is long; the full name stays in the setup text.
    #[serde(default)]
    pub short_name: Option<String>,
    pub version: u32,
    #[serde(default)]
    pub requires: String,
    pub homepage: String,
    pub download: String,
    /// UI text keys of the setup steps and warnings shown on the source card.
    #[serde(default)]
    pub setup: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub base_url: String,
    /// "basic" when the program can require HTTP Basic auth.
    #[serde(default)]
    pub auth: Option<String>,
    /// Path that answers whenever the program runs. A value request that times out while this
    /// answers means the item is gone (LibreHardwareMonitor never answers an unknown id).
    #[serde(default)]
    pub health: Option<String>,
    #[serde(default)]
    pub list: Option<ListDef>,
    pub value: ValueDef,
    /// Device filter of the sensor picker: an item belongs to the first device whose group id
    /// prefix matches its group id.
    #[serde(default)]
    pub devices: Vec<DeviceDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceDef {
    /// UI text key suffix (data.device.<key>).
    pub key: String,
    /// Group id prefixes, each matching the id itself or the id followed by '/'.
    pub groups: Vec<String>,
}

/// How to read the item list: a tree of objects, each holding its children in `children`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListDef {
    pub url: String,
    pub children: String,
    /// Key of an item's id; a node with a non-empty string here is an item.
    pub id: String,
    pub label: String,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    /// Key of the value as the program formats it ("51.9 °C"); unit and decimals come from it.
    #[serde(default)]
    pub value: Option<String>,
    /// Key that marks a group node; items take the label of the nearest such ancestor.
    #[serde(default)]
    pub group: Option<String>,
}

/// Request for one item's value: `{id}` in `url` is replaced by the escaped item id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValueDef {
    pub url: String,
    pub pointer: String,
}

pub fn sources() -> &'static [SourceDef] {
    static SOURCES: OnceLock<Vec<SourceDef>> = OnceLock::new();
    SOURCES.get_or_init(|| BUILTIN_SOURCES.iter().filter_map(|s| serde_json::from_str(s).ok()).collect())
}

fn source_by_id(id: &str) -> Option<&'static SourceDef> {
    sources().iter().find(|s| s.id == id)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceItem {
    pub id: String,
    pub label: String,
    pub kind: Option<String>,
    pub group_id: String,
    pub group: String,
    /// The value as the program formats it, for the list only.
    pub display: Option<String>,
    pub unit: Option<String>,
    pub decimals: Option<u8>,
    /// Resolved value request a tile row stores.
    pub url: String,
    pub pointer: String,
    /// Hardware-node temperature [warn, crit] thresholds when present on the same hardware node.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<[f64; 2]>,
}

// "51.9 °C" -> (°C, 1), "52.349" -> (none, 3), "-" -> nothing. A comma decimal counts too.
fn split_display(text: &str) -> (Option<String>, Option<u8>) {
    let t = text.trim();
    let end = t
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || c == ',' || (i == 0 && c == '-')))
        .map_or(t.len(), |(i, _)| i);
    let number = &t[..end];
    if !number.bytes().any(|b| b.is_ascii_digit()) {
        return (None, None);
    }
    let decimals = number.rfind(['.', ',']).map_or(0, |i| number.len() - i - 1).min(3) as u8;
    let unit = t[end..].trim();
    ((!unit.is_empty()).then(|| unit.to_string()), Some(decimals))
}

// Leading finite number from a formatted sensor reading ("55.0 °C", "55,0 °C" -> 55.0).
fn parse_display_number(text: &str) -> Option<f64> {
    let t = text.trim();
    let end = t
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || c == ',' || (i == 0 && c == '-')))
        .map_or(t.len(), |(i, _)| i);
    let number = &t[..end];
    if !number.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    number.replace(',', ".").parse::<f64>().ok().filter(|f| f.is_finite())
}

// Only Celsius (or absent unit when LHM omits it) matches our °C thresholds; °F / K are excluded.
fn is_celsius_item(item: &SourceItem) -> bool {
    match item.unit.as_deref().map(str::trim) {
        Some(u) if !u.is_empty() => u.eq_ignore_ascii_case("°c") || u == "℃",
        _ => item.kind.as_deref().is_some_and(|k| k.eq_ignore_ascii_case("temperature")),
    }
}

#[derive(Clone, Copy)]
enum TempLimitRole {
    High,
    CriticalHigh,
    Warning,
    Critical,
}

// Matches LHM hardware limit sensors: DDR5 DIMM "Thermal Sensor High Limit" /
// "Thermal Sensor Critical High Limit" and NVMe "Warning Temperature" / "Critical Temperature".
// Low limits are ignored.
fn temp_limit_role(label: &str) -> Option<TempLimitRole> {
    let lower = label.trim().to_ascii_lowercase();
    if lower.contains("critical high limit") {
        Some(TempLimitRole::CriticalHigh)
    } else if lower.contains("high limit") && !lower.contains("critical") {
        Some(TempLimitRole::High)
    } else if lower == "warning temperature" {
        Some(TempLimitRole::Warning)
    } else if lower == "critical temperature" {
        Some(TempLimitRole::Critical)
    } else {
        None
    }
}

fn apply_temp_limits(items: &mut [SourceItem]) {
    // Per hardware node: [High, Critical High, Warning, Critical], first reading of each wins.
    let mut per_node: HashMap<String, [Option<f64>; 4]> = HashMap::new();
    for item in items.iter().filter(|i| is_celsius_item(i) && !i.group_id.trim().is_empty()) {
        let Some(role) = temp_limit_role(&item.label) else { continue };
        let Some(val) = item.display.as_deref().and_then(parse_display_number) else { continue };
        let slot = &mut per_node.entry(item.group_id.clone()).or_default()[role as usize];
        if slot.is_none() {
            *slot = Some(val);
        }
    }
    let valid = |warn: Option<f64>, crit: Option<f64>| match (warn, crit) {
        (Some(w), Some(c)) if w < c => Some([w, c]),
        _ => None,
    };
    // A node with both kinds uses High Limit / Critical High Limit.
    let resolved: HashMap<String, [f64; 2]> = per_node
        .into_iter()
        .filter_map(|(group, [high, crit_high, warning, critical])| {
            valid(high, crit_high).or_else(|| valid(warning, critical)).map(|pair| (group, pair))
        })
        .collect();
    if resolved.is_empty() {
        return;
    }
    for item in items.iter_mut() {
        if is_celsius_item(item)
            && !item.group_id.trim().is_empty()
            && !item.label.to_ascii_lowercase().contains("limit")
            && temp_limit_role(&item.label).is_none()
        {
            if let Some(&pair) = resolved.get(&item.group_id) {
                item.limits = Some(pair);
            }
        }
    }
}

fn limits_map(items: &[SourceItem]) -> HashMap<String, [f64; 2]> {
    items.iter().filter_map(|i| i.limits.map(|lim| (i.url.clone(), lim))).collect()
}

fn list_items(def: &SourceDef, list: &ListDef, base: &LocalUrl, body: &Value) -> Vec<SourceItem> {
    fn text<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
        node.get(key).and_then(Value::as_str)
    }
    fn walk(node: &Value, group: (&str, &str), ctx: &(&SourceDef, &ListDef, &LocalUrl), out: &mut Vec<SourceItem>) {
        let (def, list, base) = *ctx;
        let label = text(node, &list.label).unwrap_or("");
        let group = match list.group.as_deref().and_then(|key| text(node, key)) {
            Some(group_id) => (group_id, label),
            None => group,
        };
        if let Some(id) = text(node, &list.id).filter(|id| !id.is_empty()) {
            let display = list.value.as_deref().and_then(|key| text(node, key)).map(str::to_string);
            let (unit, decimals) = display.as_deref().map_or((None, None), split_display);
            out.push(SourceItem {
                id: id.into(),
                label: label.into(),
                kind: list.kind.as_deref().and_then(|key| text(node, key)).map(str::to_string),
                group_id: group.0.into(),
                group: group.1.into(),
                display,
                unit,
                decimals,
                url: base.with_path(&def.value.url.replace("{id}", &encode_query(id))).to_string(),
                pointer: def.value.pointer.clone(),
                limits: None,
            });
        }
        for child in node.get(&list.children).and_then(Value::as_array).into_iter().flatten() {
            walk(child, group, ctx, out);
        }
    }
    let mut out = Vec::new();
    walk(body, ("", ""), &(def, list, base), &mut out);
    // A source can repeat an id (LHM 0.9.6 gives an NVIDIA card's "GPU Memory" and "GPU Bus" loads
    // the same SensorId); its value address then answers for the first one in tree order only, so
    // the later ones cannot be read and are left out.
    let mut seen = std::collections::HashSet::new();
    out.retain(|item| seen.insert(item.id.clone()));
    apply_temp_limits(&mut out);
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceProbe {
    pub status: Status,
    pub message: Option<String>,
    pub items: Vec<SourceItem>,
}

// ---------------------------------------------------------------------------
// Credentials (DPAPI, keyed by loopback port)
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Credential {
    username: String,
    password: String,
}

// Never print the password, should a credential ever reach a log or a failed assertion.
impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential").field("username", &self.username).field("password", &"***").finish()
    }
}

// The three loopback spellings reach the same program, so a port names one server.
type Credentials = HashMap<u16, Credential>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CredentialInfo {
    pub port: u16,
    pub username: String,
}

// A missing or undecryptable file (another Windows user or PC) yields no credentials.
fn load_credentials(dir: &Path) -> Credentials {
    std::fs::read(dir.join(DATA_SECRETS_FILE))
        .ok()
        .and_then(|blob| config::dpapi(&blob, false, DPAPI_ENTROPY).ok())
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

fn save_credentials(dir: &Path, creds: &Credentials) -> Result<(), String> {
    if creds.is_empty() {
        return match std::fs::remove_file(dir.join(DATA_SECRETS_FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let json = serde_json::to_vec(creds).map_err(|e| e.to_string())?;
    config::write_file_atomic(dir, DATA_SECRETS_FILE, &config::dpapi(&json, true, DPAPI_ENTROPY)?)
}

// ---------------------------------------------------------------------------
// Cache and worker
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataTarget {
    pub url: String,
    #[serde(default)]
    pub pointer: String,
    #[serde(default)]
    pub interval_ms: Option<u64>,
    /// Built-in source the row was made from, for its health check.
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct Timing {
    min_interval: Duration,
    max_interval: Duration,
    backoff_base: Duration,
    backoff_cap: Duration,
    /// A URL no tile asked for within this long is no longer fetched (tile off screen, tray).
    watch_ttl: Duration,
    forget_after: Duration,
    /// Re-read hardware-node limits after this long so fast restarts without disconnects refresh.
    limits_ttl: Duration,
}

const TIMING: Timing = Timing {
    min_interval: Duration::from_millis(2500),
    max_interval: Duration::from_secs(30),
    backoff_base: Duration::from_secs(5),
    backoff_cap: Duration::from_secs(30),
    watch_ttl: Duration::from_secs(20),
    forget_after: Duration::from_secs(5 * 60),
    limits_ttl: Duration::from_secs(5 * 60),
};

struct Entry {
    url: LocalUrl,
    health: Option<String>,
    interval: Duration,
    watched_until: Instant,
    next_due: Instant,
    failures: u32,
    /// A request for this URL is out; it is not sent again until that one lands.
    in_flight: bool,
    /// When the login of this URL's port was last saved: a failed request sent before that is
    /// not counted, the save already asked for the URL again.
    creds_saved: Option<Instant>,
    result: Option<Result<Value, Fail>>,
}

impl Entry {
    fn answered(&self) -> bool {
        matches!(self.result, Some(Ok(_)))
    }
}

/// What the answers so far say about one origin. An origin with no state yet is asked with one
/// URL first, like a stopped one: a program that is not running costs one refused connection,
/// not one per URL.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Host {
    /// Answered (anything but a refused connection): its URLs go out side by side.
    Up,
    /// Refused `failures` times in a row, the last time at `since`. One URL tries again at
    /// `retry_at`, the others wait for its answer.
    Down { failures: u32, retry_at: Instant, since: Instant },
}

/// Per-origin hardware-node temperature limits read from a source's item list (e.g. LHM
/// `/data.json`). Refreshes on probe, credential save, reconnect, TTL expiry, or with backoff
/// after a failed fetch. `gen` drops any in-flight result that started before an invalidation.
struct LimitCache {
    source_id: String,
    list_url: LocalUrl,
    limits: HashMap<String, [f64; 2]>,
    gen: u64,
    loaded: bool,
    loaded_at: Option<Instant>,
    in_flight: bool,
    failures: u32,
    retry_at: Instant,
    touched_at: Instant,
}

impl LimitCache {
    fn invalidate(&mut self, now: Instant) {
        self.gen = self.gen.wrapping_add(1);
        self.limits.clear();
        self.loaded = false;
        self.loaded_at = None;
        self.failures = 0;
        self.retry_at = now;
    }

    fn is_due(&self, now: Instant, ttl: Duration) -> bool {
        if self.in_flight {
            return false;
        }
        if self.loaded {
            self.loaded_at.is_some_and(|at| now.saturating_duration_since(at) >= ttl)
        } else {
            now >= self.retry_at
        }
    }

    fn next_due(&self, ttl: Duration) -> Option<Instant> {
        if self.in_flight {
            return None;
        }
        if self.loaded {
            self.loaded_at.map(|at| at + ttl)
        } else {
            Some(self.retry_at)
        }
    }
}

fn origin_needs_auth(entries: &HashMap<String, Entry>, origin: Origin) -> bool {
    entries
        .values()
        .any(|e| e.url.origin() == origin && matches!(e.result, Some(Err(Fail::Auth(_)))))
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    hosts: HashMap<Origin, Host>,
    limits: HashMap<Origin, LimitCache>,
}

struct Shared {
    /// Watched URLs and server states under one lock, never held during a request.
    state: Mutex<State>,
    wake: Condvar,
    creds: Mutex<Credentials>,
    /// Folder of the credentials file, asked on every save: switching to portable mode moves the
    /// data folder while the app runs (the file is copied over first).
    dir: DataDir,
}

type DataDir = Box<dyn Fn() -> Option<PathBuf> + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn auth_for(&self, port: u16) -> Option<String> {
        lock(&self.creds).get(&port).map(|c| base64(format!("{}:{}", c.username, c.password).as_bytes()))
    }
}

#[derive(Clone)]
pub struct DataService {
    shared: Arc<Shared>,
    timing: Timing,
}

impl DataService {
    pub fn start() -> DataService {
        DataService::start_in(TIMING, Box::new(|| config::get_data_dir().ok()))
    }

    #[cfg(test)]
    fn start_with(timing: Timing, dir: Option<PathBuf>) -> DataService {
        DataService::start_in(timing, Box::new(move || dir.clone()))
    }

    fn start_in(timing: Timing, dir: DataDir) -> DataService {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            creds: Mutex::new(dir().as_deref().map(load_credentials).unwrap_or_default()),
            dir,
        });
        let bg = Arc::clone(&shared);
        thread::spawn(move || run_worker(bg, timing));
        DataService { shared, timing }
    }

    /// Cached value of each target, in order. Asking keeps a URL on the fetch schedule for
    /// `watch_ttl`; targets sharing a URL share one entry and one request.
    pub fn values(&self, targets: &[DataTarget]) -> Vec<DataValue> {
        let now = Instant::now();
        let parsed: Vec<Option<LocalUrl>> = targets
            .iter()
            .map(|t| LocalUrl::parse(&t.url).filter(|_| valid_pointer(&t.pointer)))
            .collect();
        // The URL, shortest interval, health path, and source id asked for each URL in this call.
        struct Asked<'a> {
            url: &'a LocalUrl,
            interval: Duration,
            health: Option<&'a String>,
            source_id: Option<&'a str>,
        }
        let mut asked: HashMap<String, Asked<'_>> = HashMap::new();
        for (t, url) in targets.iter().zip(&parsed) {
            let Some(url) = url else { continue };
            let interval = t
                .interval_ms
                .map_or(self.timing.min_interval, Duration::from_millis)
                .clamp(self.timing.min_interval, self.timing.max_interval);
            let source_def = t.source.as_deref().and_then(source_by_id);
            let health = source_def.and_then(|s| s.health.as_ref());
            let source_id = source_def.filter(|s| s.list.is_some()).map(|s| s.id.as_str());
            let slot = asked.entry(url.to_string()).or_insert(Asked { url, interval, health: None, source_id: None });
            slot.interval = slot.interval.min(interval);
            slot.health = slot.health.or(health);
            slot.source_id = slot.source_id.or(source_id);
        }

        let mut wake = false;
        let mut state = lock(&self.shared.state);
        for (key, Asked { url, interval, health, source_id }) in asked {
            let e = state.entries.entry(key).or_insert_with(|| Entry {
                url: url.clone(),
                health: None,
                interval,
                watched_until: now,
                next_due: now,
                failures: 0,
                in_flight: false,
                creds_saved: None,
                result: None,
            });
            wake |= e.watched_until <= now;
            e.watched_until = now + self.timing.watch_ttl;
            // A shorter interval counts from the last fetch, not after the longer wait already
            // planned; a URL backing off keeps its retry time.
            if interval < e.interval && e.failures == 0 {
                e.next_due = e.next_due.checked_sub(e.interval - interval).unwrap_or(now);
                wake = true;
            }
            e.interval = interval;
            e.health = health.cloned();
            if let Some(sid) = source_id.and_then(source_by_id) {
                if let Some(list) = &sid.list {
                    let origin = url.origin();
                    let host_up = matches!(state.hosts.get(&origin), Some(Host::Up));
                    let auth_blocked = origin_needs_auth(&state.entries, origin);
                    let cache = state.limits.entry(origin).or_insert_with(|| LimitCache {
                        source_id: sid.id.clone(),
                        list_url: url.with_path(&list.url),
                        limits: HashMap::new(),
                        gen: 0,
                        loaded: false,
                        loaded_at: None,
                        in_flight: false,
                        failures: 0,
                        retry_at: now,
                        touched_at: now,
                    });
                    cache.touched_at = now;
                    if host_up && !auth_blocked && cache.is_due(now, self.timing.limits_ttl) {
                        wake = true;
                    }
                }
            }
        }
        let State { entries, limits, .. } = &*state;
        let out = targets
            .iter()
            .zip(&parsed)
            .map(|(t, url)| match url {
                None => DataValue::status(Status::Invalid, None),
                Some(url) => {
                    let url_str = url.to_string();
                    let row_limits = limits.get(&url.origin()).and_then(|c| c.limits.get(&url_str)).copied();
                    match entries.get(&url_str).and_then(|e| e.result.as_ref()) {
                        None => DataValue::status(Status::Pending, None),
                        Some(Ok(body)) => DataValue::of_body(body, &t.pointer).with_limits(row_limits),
                        Some(Err(f)) => DataValue::of_fail(f),
                    }
                }
            })
            .collect();
        drop(state);
        if wake {
            self.shared.wake.notify_one();
        }
        out
    }

    /// One uncached request for the editor's preview.
    pub fn test_url(&self, url: &str, pointer: &str, source: Option<&str>) -> DataValue {
        let Some(url) = LocalUrl::parse(url).filter(|_| valid_pointer(pointer)) else {
            return DataValue::status(Status::Invalid, None);
        };
        let health = source.and_then(source_by_id).and_then(|s| s.health.as_deref());
        let row_limits = lock(&self.shared.state)
            .limits
            .get(&url.origin())
            .and_then(|c| c.limits.get(&url.to_string()))
            .copied();
        match fetch_checked(&self.shared, &url, health) {
            Ok(body) => DataValue::of_body(&body, pointer).with_limits(row_limits),
            Err(f) => DataValue::of_fail(&f),
        }
    }

    /// Reads a source's item list for the editor ("check connection").
    pub fn probe_source(&self, source: &str, base_url: &str) -> SourceProbe {
        let probe = |status, message: Option<&str>| SourceProbe { status, message: message.map(str::to_string), items: Vec::new() };
        let (Some(def), Some(base)) = (source_by_id(source), LocalUrl::parse(base_url)) else {
            return probe(Status::Invalid, None);
        };
        let Some(list) = &def.list else {
            return probe(Status::Invalid, None);
        };
        let auth = self.shared.auth_for(base.port);
        match fetch_json(&base.with_path(&list.url), auth.as_deref(), LIST_TIMEOUT) {
            Ok(body) => {
                let items = list_items(def, list, &base, &body);
                let map = limits_map(&items);
                let now = Instant::now();
                let mut st = lock(&self.shared.state);
                let next_gen = st.limits.get(&base.origin()).map_or(0, |c| c.gen.wrapping_add(1));
                st.limits.insert(
                    base.origin(),
                    LimitCache {
                        source_id: def.id.clone(),
                        list_url: base.with_path(&list.url),
                        limits: map,
                        gen: next_gen,
                        loaded: true,
                        loaded_at: Some(now),
                        in_flight: false,
                        failures: 0,
                        retry_at: now,
                        touched_at: now,
                    },
                );
                SourceProbe { status: Status::Ok, message: None, items }
            }
            Err(f) => {
                let v = DataValue::of_fail(&f);
                SourceProbe { status: v.status, message: v.message, items: Vec::new() }
            }
        }
    }

    pub fn credentials(&self) -> Vec<CredentialInfo> {
        let mut out: Vec<CredentialInfo> = lock(&self.shared.creds)
            .iter()
            .map(|(port, c)| CredentialInfo { port: *port, username: c.username.clone() })
            .collect();
        out.sort_by_key(|c| c.port);
        out
    }

    /// Stores (or with an empty username and password, removes) the credentials of a port.
    /// The webview sends the password here once and never gets it back.
    pub fn set_credentials(&self, port: u16, username: &str, password: &str) -> Result<(), String> {
        if port == 0 {
            return Err("port 0 is not a server".into());
        }
        // Basic auth splits "user:password" at the first colon.
        if username.contains(':') {
            return Err("the user name cannot contain a colon".into());
        }
        let dir = (self.shared.dir)().ok_or("data folder unavailable")?;
        let mut creds = lock(&self.shared.creds);
        let mut next = creds.clone();
        if username.is_empty() && password.is_empty() {
            next.remove(&port);
        } else {
            next.insert(port, Credential { username: username.into(), password: password.into() });
        }
        save_credentials(&dir, &next)?;
        *creds = next;
        drop(creds);
        // Credentials change what a server answers: fetch every URL of that port again now, also
        // where the server was backing off (it may have been started for this save).
        let now = Instant::now();
        let mut state = lock(&self.shared.state);
        state.hosts.retain(|origin, _| origin.1 != port);
        for (origin, c) in &mut state.limits {
            if origin.1 == port {
                c.invalidate(now);
            }
        }
        for e in state.entries.values_mut().filter(|e| e.url.port == port) {
            e.next_due = now;
            e.failures = 0;
            e.creds_saved = Some(now);
        }
        drop(state);
        self.shared.wake.notify_one();
        Ok(())
    }
}

// A value request that times out is told apart by the source's health path: answered means the
// item is gone, not answered means the program is stuck or gone.
fn fetch_checked(shared: &Shared, url: &LocalUrl, health: Option<&str>) -> Result<Value, Fail> {
    let auth = shared.auth_for(url.port);
    match (fetch_json(url, auth.as_deref(), TOTAL_TIMEOUT), health) {
        (Err(Fail::Timeout), Some(path)) => match fetch_json(&url.with_path(path), auth.as_deref(), TOTAL_TIMEOUT) {
            Ok(_) => Err(Fail::Missing),
            // The program answers but wants a login: say so, not that it stopped.
            Err(f @ Fail::Auth(_)) => Err(f),
            Err(_) => Err(Fail::Timeout),
        },
        (result, _) => result,
    }
}

// Requests out at once to one port (the three loopback spellings reach one program). A missing
// LibreHardwareMonitor sensor holds its request for the whole limit, so the rows of a server no
// longer wait for each other in turn.
const HOST_PARALLEL: usize = 4;

// Requests out at once over all ports. Each holds one or two threads (three with a health check),
// and a missing sensor holds its request for the whole limit; eight lets two servers use their
// full HOST_PARALLEL side by side.
const GLOBAL_PARALLEL: usize = 8;

/// URLs to request now, marked in flight. Per port at most HOST_PARALLEL requests are out, and
/// URLs whose last answer was not a value (never asked yet, failed, or gone) hold at most
/// HOST_PARALLEL - 1 of them, so a row that answered keeps a slot however many items of its
/// server are gone. The same rule holds over all ports with GLOBAL_PARALLEL. An origin not known
/// to be up gets one request at a time, after its retry time if it refused.
fn take_due(state: &mut State, now: Instant) -> Vec<(String, LocalUrl, Option<String>)> {
    let State { entries, hosts, .. } = state;
    // Per port: requests out, and how many of them are for URLs not known to answer
    let mut busy: HashMap<u16, (usize, usize)> = HashMap::new();
    // The same over all ports
    let mut total = (0, 0);
    let mut asking: HashSet<Origin> = HashSet::new();
    for e in entries.values().filter(|e| e.in_flight) {
        let b = busy.entry(e.url.port).or_default();
        b.0 += 1;
        b.1 += usize::from(!e.answered());
        total.0 += 1;
        total.1 += usize::from(!e.answered());
        asking.insert(e.url.origin());
    }
    let mut due: Vec<(&String, &mut Entry)> = entries
        .iter_mut()
        .filter(|(_, e)| !e.in_flight && e.watched_until > now && now >= e.next_due)
        .collect();
    due.sort_by_key(|(_, e)| e.next_due);
    let mut out = Vec::new();
    for (key, e) in due {
        let origin = e.url.origin();
        let one_at_a_time = match hosts.get(&origin) {
            Some(Host::Up) => false,
            Some(Host::Down { retry_at, .. }) if now < *retry_at => continue,
            _ => true,
        };
        let b = busy.entry(e.url.port).or_default();
        let unproven = !e.answered();
        if (one_at_a_time && asking.contains(&origin))
            || b.0 >= HOST_PARALLEL
            || (unproven && b.1 >= HOST_PARALLEL - 1)
            || total.0 >= GLOBAL_PARALLEL
            || (unproven && total.1 >= GLOBAL_PARALLEL - 1)
        {
            continue;
        }
        b.0 += 1;
        b.1 += usize::from(unproven);
        total.0 += 1;
        total.1 += usize::from(unproven);
        asking.insert(origin);
        e.in_flight = true;
        out.push((key.clone(), e.url.clone(), e.health.clone()));
    }
    out
}

/// Stores the answer to a request sent at `sent` and what it says about its server.
fn land(state: &mut State, timing: &Timing, key: &str, url: &LocalUrl, sent: Instant, result: Result<Value, Fail>, now: Instant) {
    let State { entries, hosts, limits } = state;
    if let Some(e) = entries.get_mut(key) {
        e.in_flight = false;
        // Sent with the login from before a save: its failure says nothing about the new one,
        // and the save already set this URL to go again at once.
        if result.is_err() && e.creds_saved.is_some_and(|at| sent < at) {
            return;
        }
    }
    let origin = url.origin();
    if let Err(Fail::Unreachable(m)) = &result {
        // Nothing listens there: every URL of that server waits for the same retry. Requests that
        // were out together when it stopped count as one refusal.
        if let Some(c) = limits.get_mut(&origin) {
            c.invalidate(now);
        }
        let retry_at = match hosts.get(&origin).copied() {
            Some(Host::Down { retry_at, since, .. }) if since >= sent => retry_at,
            prev => {
                let failures = match prev {
                    Some(Host::Down { failures, .. }) => failures + 1,
                    _ => 1,
                };
                let retry_at = now + backoff(failures, timing.backoff_base, timing.backoff_cap);
                hosts.insert(origin, Host::Down { failures, retry_at, since: now });
                retry_at
            }
        };
        for e in entries.values_mut().filter(|e| e.url.origin() == origin) {
            e.result = Some(Err(Fail::Unreachable(m.clone())));
            e.next_due = retry_at;
        }
        return;
    }
    // Anything else proves the server is up; a timeout or bad answer backs off this URL alone,
    // so one wrong sensor id never holds back the other rows.
    hosts.insert(origin, Host::Up);
    let Some(e) = entries.get_mut(key) else { return };
    match result {
        Ok(body) => {
            e.failures = 0;
            e.next_due = now + e.interval;
            e.result = Some(Ok(body));
        }
        Err(f) => {
            e.failures += 1;
            // First Missing after sensors were working can mean LHM restarted and re-enumerated:
            // trigger a single limit refresh rather than waiting for the full TTL.
            if matches!(f, Fail::Missing) && e.failures == 1 {
                if let Some(c) = limits.get_mut(&origin) {
                    if c.loaded {
                        c.invalidate(now);
                    }
                }
            }
            e.next_due = now + backoff(e.failures, timing.backoff_base, timing.backoff_cap);
            e.result = Some(Err(f));
        }
    }
}

/// A request that never started (no thread for it): this URL alone waits for its next try. Nothing
/// reached the server, so what is known about it stays as it was.
fn give_back(state: &mut State, timing: &Timing, key: &str, fail: Fail, now: Instant) {
    if let Some(e) = state.entries.get_mut(key) {
        e.in_flight = false;
        e.failures += 1;
        e.next_due = now + backoff(e.failures, timing.backoff_base, timing.backoff_cap);
        e.result = Some(Err(fail));
    }
}

// Hands each due URL to a short-lived thread (no threads stay idle while no tile watches) and
// sleeps until the next due time or until a request lands.
fn run_worker(shared: Arc<Shared>, timing: Timing) {
    let mut state = lock(&shared.state);
    loop {
        let now = Instant::now();
        let State { entries, hosts, limits } = &mut *state;
        entries.retain(|_, e| now.saturating_duration_since(e.watched_until) < timing.forget_after);
        hosts.retain(|origin, _| entries.values().any(|e| e.url.origin() == *origin));
        limits.retain(|origin, c| {
            c.in_flight
                || now.saturating_duration_since(c.touched_at) < timing.forget_after
                || entries.values().any(|e| e.url.origin() == *origin)
        });
        let due = take_due(&mut state, now);
        // Fetch per-origin hardware limits when due (initial, retry after failure, or TTL refresh),
        // only while the server is proven up and not blocked on HTTP 401/403.
        let mut due_limits = Vec::new();
        {
            let State { entries, hosts, limits } = &mut *state;
            for (&origin, c) in limits.iter_mut() {
                if matches!(hosts.get(&origin), Some(Host::Up))
                    && !origin_needs_auth(entries, origin)
                    && c.is_due(now, timing.limits_ttl)
                {
                    c.in_flight = true;
                    due_limits.push((origin, c.gen, c.source_id.clone(), c.list_url.clone()));
                }
            }
        }
        if due.is_empty() && due_limits.is_empty() {
            // A due URL held back by the requests out waits for one of them to land, which
            // wakes this loop; only later times count here.
            let next_entry = state
                .entries
                .values()
                .filter(|e| !e.in_flight && e.watched_until > now)
                .map(|e| match state.hosts.get(&e.url.origin()) {
                    Some(Host::Down { retry_at, .. }) => e.next_due.max(*retry_at),
                    _ => e.next_due,
                })
                .filter(|&at| at > now)
                .min();
            let next_limit = state
                .limits
                .iter()
                .filter(|(&origin, _)| {
                    matches!(state.hosts.get(&origin), Some(Host::Up))
                        && !origin_needs_auth(&state.entries, origin)
                })
                .filter_map(|(_, c)| c.next_due(timing.limits_ttl))
                .filter(|&at| at > now)
                .min();
            let wait = [next_entry, next_limit]
                .into_iter()
                .flatten()
                .min()
                .map_or(Duration::from_secs(60), |at| at.saturating_duration_since(now))
                .clamp(Duration::from_millis(10), Duration::from_secs(5));
            state = shared.wake.wait_timeout(state, wait).map(|r| r.0).unwrap_or_else(|e| e.into_inner().0);
            continue;
        }
        drop(state);
        for (key, url, health) in due {
            let sent = Instant::now();
            let bg = Arc::clone(&shared);
            let (k, u) = (key.clone(), url.clone());
            let spawned = thread::Builder::new().name("touchdeck-data".into()).spawn(move || {
                let result = fetch_checked(&bg, &u, health.as_deref());
                land(&mut lock(&bg.state), &timing, &k, &u, sent, result, Instant::now());
                bg.wake.notify_one();
            });
            if let Err(e) = spawned {
                give_back(&mut lock(&shared.state), &timing, &key, Fail::Dropped(format!("worker thread: {e}")), Instant::now());
            }
        }
        for (origin, req_gen, source_id, list_url) in due_limits {
            let bg = Arc::clone(&shared);
            let spawned = thread::Builder::new().name("touchdeck-limits".into()).spawn(move || {
                let fetched = match source_by_id(&source_id).and_then(|def| def.list.as_ref().map(|l| (def, l))) {
                    Some((def, list)) => {
                        let auth = bg.auth_for(list_url.port);
                        fetch_json(&list_url, auth.as_deref(), LIST_TIMEOUT)
                            .map(|body| limits_map(&list_items(def, list, &list_url, &body)))
                    }
                    None => Err(Fail::Format("unknown source".into())),
                };
                let done_at = Instant::now();
                let mut st = lock(&bg.state);
                if let Some(c) = st.limits.get_mut(&origin) {
                    c.in_flight = false;
                    // Drop result if an invalidation (credentials, disconnect, probe) ran while in flight.
                    if c.gen == req_gen {
                        match fetched {
                            Ok(map) => {
                                c.limits = map;
                                c.loaded = true;
                                c.loaded_at = Some(done_at);
                                c.failures = 0;
                                c.touched_at = done_at;
                            }
                            Err(_) => {
                                c.limits.clear();
                                c.loaded = false;
                                c.loaded_at = None;
                                c.failures += 1;
                                c.retry_at = done_at + backoff(c.failures, timing.backoff_base, timing.backoff_cap);
                            }
                        }
                    }
                }
                drop(st);
                bg.wake.notify_one();
            });
            if spawned.is_err() {
                let failed_at = Instant::now();
                if let Some(c) = lock(&shared.state).limits.get_mut(&origin) {
                    c.in_flight = false;
                    if c.gen == req_gen {
                        c.loaded = false;
                        c.failures += 1;
                        c.retry_at = failed_at + backoff(c.failures, timing.backoff_base, timing.backoff_cap);
                    }
                }
            }
        }
        state = lock(&shared.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn only_plain_http_to_loopback_hosts_passes() {
        let ok = |s: &str| LocalUrl::parse(s).map(|u| u.to_string());
        assert_eq!(ok("http://127.0.0.1:8085/data.json").as_deref(), Some("http://127.0.0.1:8085/data.json"));
        assert_eq!(ok("HTTP://LocalHost:8085").as_deref(), Some("http://localhost:8085/"));
        assert_eq!(ok("http://[::1]:9000/a?b=c").as_deref(), Some("http://[::1]:9000/a?b=c"));
        assert_eq!(ok("http://127.0.0.1?x=1").as_deref(), Some("http://127.0.0.1:80/?x=1"));
        assert_eq!(ok("http://127.0.0.1:65535/").as_deref(), Some("http://127.0.0.1:65535/"));
        for bad in [
            "https://127.0.0.1:8085/",
            "ftp://127.0.0.1/",
            "127.0.0.1:8085/",
            "http://192.168.0.2:8085/",
            "http://127.0.0.2/",
            "http://localhost.example.com/",
            "http://127.0.0.1@evil.example/",
            "http://user:pw@127.0.0.1:8085/",
            "http://127.0.0.1:8085@evil.example/",
            "http://[::2]:80/",
            "http://[::1/",
            "http://127.0.0.1:/",
            "http://127.0.0.1:0/",
            "http://127.0.0.1:65536/",
            "http://127.0.0.1:80a/",
            "http://127.0.0.1:8085/a b",
            "http://127.0.0.1:8085/a\\b",
            "http://127.0.0.1:8085/#frag",
            "http://127.0.0.1:8085/\u{c628}",
            " http://127.0.0.1/",
            "http://",
            "",
        ] {
            assert_eq!(LocalUrl::parse(bad), None, "{bad} must be refused");
        }
    }

    // The same inputs as the editor's isLoopbackUrl test in tests/dataTile.test.ts.
    #[test]
    fn at_is_allowed_in_path_and_query_only() {
        assert!(LocalUrl::parse("http://127.0.0.1:8085/a@b?c=d@e").is_some());
        assert!(LocalUrl::parse("http://user@127.0.0.1:8085/").is_none());
        assert!(LocalUrl::parse("http://user:pw@127.0.0.1:8085/").is_none());
    }

    #[test]
    fn pointer_values_convert_numbers_text_and_gaps() {
        let body = serde_json::json!({
            "value": 67.2500076, "neg": "-3.5", "int": "42", "text": "51.9 °C", "flag": true,
            "nan": null, "obj": { "a": 1 }, "list": [1, 2], "exp": "1e5", "inf": "inf",
            "long": "x".repeat(100), "a/b": { "~c": 7 }
        });
        let v = |p: &str| DataValue::of_body(&body, p);
        assert_eq!(v("/value").value, Some(Scalar::Number(67.2500076)));
        assert_eq!(v("/neg").value, Some(Scalar::Number(-3.5)));
        assert_eq!(v("/int").value, Some(Scalar::Number(42.0)));
        assert_eq!(v("/text").value, Some(Scalar::Text("51.9 °C".into())));
        assert_eq!(v("/flag").value, Some(Scalar::Bool(true)));
        assert_eq!(v("/exp").value, Some(Scalar::Text("1e5".into())));
        assert_eq!(v("/inf").value, Some(Scalar::Text("inf".into())));
        assert_eq!(v("/long").value, Some(Scalar::Text("x".repeat(MAX_TEXT_CHARS))));
        assert_eq!(v("/a~1b/~0c").value, Some(Scalar::Number(7.0)));
        assert_eq!(v("/list/1").value, Some(Scalar::Number(2.0)));
        assert_eq!(v("/nan").status, Status::Missing);
        assert_eq!(v("/absent").status, Status::Missing);
        assert_eq!(v("/obj").status, Status::Format);
        assert_eq!(v("").status, Status::Format);
        assert!(valid_pointer("") && valid_pointer("/value") && !valid_pointer("value"));
        assert!(!is_plain_number("1.") && !is_plain_number(".5") && !is_plain_number("-") && is_plain_number("0.0"));
    }

    #[test]
    fn display_text_gives_unit_and_decimals() {
        assert_eq!(split_display("51.9 °C"), (Some("°C".into()), Some(1)));
        assert_eq!(split_display("0.469 V"), (Some("V".into()), Some(3)));
        assert_eq!(split_display("5225.0 MHz"), (Some("MHz".into()), Some(1)));
        assert_eq!(split_display("52.349"), (None, Some(3)));
        assert_eq!(split_display("1200 RPM"), (Some("RPM".into()), Some(0)));
        assert_eq!(split_display("-4,25 W"), (Some("W".into()), Some(2)));
        assert_eq!(split_display("-"), (None, None));
        assert_eq!(split_display(" %"), (None, None));
    }

    #[test]
    fn encodes_ids_and_basic_auth() {
        assert_eq!(encode_query("/amdcpu/0/temperature/2"), "/amdcpu/0/temperature/2");
        assert_eq!(encode_query("/nic/%7B0000-AB%7D/load/1"), "/nic/%257B0000-AB%257D/load/1");
        assert_eq!(encode_query("a b&c=d?é"), "a%20b%26c%3Dd%3F%C3%A9");
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
    }

    #[test]
    fn backoff_goes_5_10_20_then_stays_at_30() {
        let s = |n| backoff(n, TIMING.backoff_base, TIMING.backoff_cap).as_secs();
        assert_eq!([s(1), s(2), s(3), s(4), s(5), s(40)], [5, 10, 20, 30, 30, 30]);
    }

    // Shaped like a LibreHardwareMonitor 0.9.6 /data.json answer (keys and nesting as captured on
    // the owner's PC), written by hand: no PC name, adapter GUID or adapter name of a real system.
    fn lhm_fixture() -> Value {
        let sensor = |id: u32, text: &str, kind: &str, sid: &str, value: &str| {
            serde_json::json!({
                "id": id, "Text": text, "Min": value, "Value": value, "Max": value, "SensorId": sid,
                "Type": kind, "RawMin": value, "RawValue": value, "RawMax": value,
                "ImageURL": "images/transparent.png", "Children": []
            })
        };
        let folder = |id: u32, text: &str, children: Vec<Value>| {
            serde_json::json!({ "id": id, "Text": text, "Min": "", "Value": "", "Max": "", "ImageURL": "images_icon/load.png", "Children": children })
        };
        let hardware = |id: u32, text: &str, hid: &str, children: Vec<Value>| {
            serde_json::json!({ "id": id, "Text": text, "Min": "", "Value": "", "Max": "", "HardwareId": hid, "ImageURL": "images_icon/cpu.png", "Children": children })
        };
        serde_json::json!({
            "id": 0, "Text": "Sensor", "Min": "Min", "Value": "Value", "Max": "Max", "ImageURL": "",
            "Children": [{
                "id": 1, "Text": "TEST-PC", "Min": "", "Value": "", "Max": "", "ImageURL": "images_icon/computer.png",
                "Children": [
                    hardware(2, "Test CPU 8C", "/amdcpu/0", vec![
                        folder(3, "Clocks", vec![sensor(4, "Core #1", "Clock", "/amdcpu/0/clock/3", "5225.0 MHz")]),
                        folder(5, "Temperatures", vec![sensor(6, "Core (Tctl/Tdie)", "Temperature", "/amdcpu/0/temperature/2", "51.9 °C")]),
                        folder(7, "Factors", vec![sensor(8, "Core #1", "Factor", "/amdcpu/0/factor/0", "52.349")]),
                    ]),
                    hardware(9, "Test SSD", "/nvme/0", vec![folder(10, "Temperatures", vec![sensor(11, "Temperature", "Temperature", "/nvme/0/temperature/0", "40.0 °C")])]),
                    hardware(12, "Test SSD", "/nvme/1", vec![folder(13, "Temperatures", vec![sensor(14, "Temperature", "Temperature", "/nvme/1/temperature/0", "38.0 °C")])]),
                    hardware(15, "Ethernet", "/nic/%7B00000000-0000-0000-0000-000000000001%7D", vec![
                        folder(16, "Load", vec![sensor(17, "Network Utilization", "Load", "/nic/%7B00000000-0000-0000-0000-000000000001%7D/load/1", "0.1 %")]),
                    ]),
                    // LHM 0.9.6 gives these two the same SensorId.
                    hardware(22, "Test GPU", "/gpu-nvidia/0", vec![folder(23, "Load", vec![
                        sensor(24, "GPU Memory", "Load", "/gpu-nvidia/0/load/3", "17.8 %"),
                        sensor(25, "GPU Bus", "Load", "/gpu-nvidia/0/load/3", "0.0 %"),
                    ])]),
                    hardware(18, "Board", "/motherboard", vec![
                        hardware(19, "Test SuperIO", "/lpc/test/0", vec![folder(20, "Controls", vec![sensor(21, "Fan #1", "Control", "/lpc/test/0/control/0", "-")])]),
                    ]),
                ]
            }]
        })
    }

    #[test]
    fn builtin_source_turns_the_sensor_tree_into_rows() {
        let lhm = source_by_id("lhm").expect("lhm.json parses");
        assert_eq!(sources().len(), BUILTIN_SOURCES.len());
        assert_eq!(lhm.base_url, "http://127.0.0.1:8085");
        assert_eq!(lhm.short_name.as_deref(), Some("LHM"));
        // The picker's device tabs come from the definition; a typo in a field name would drop
        // the whole source, a missing list only the tabs.
        assert!(lhm.devices.iter().any(|d| d.key == "cpu" && d.groups.iter().any(|g| g == "/amdcpu")));
        assert!(LocalUrl::parse(&lhm.base_url).is_some());
        let base = LocalUrl::parse("http://127.0.0.1:18085").unwrap();
        let items = list_items(lhm, lhm.list.as_ref().unwrap(), &base, &lhm_fixture());
        assert_eq!(items.len(), 8);
        // A repeated id keeps only its first item, the one its value address answers for.
        let gpu: Vec<_> = items.iter().filter(|i| i.group == "Test GPU").map(|i| i.label.as_str()).collect();
        assert_eq!(gpu, ["GPU Memory"]);
        assert!(items.iter().all(|i| !i.label.is_empty() && i.pointer == "/value"));
        // The PC node is not a group; hardware with the same name stays apart by its id.
        let temp = items.iter().find(|i| i.id == "/amdcpu/0/temperature/2").unwrap();
        assert_eq!((temp.group.as_str(), temp.group_id.as_str()), ("Test CPU 8C", "/amdcpu/0"));
        assert_eq!((temp.kind.as_deref(), temp.unit.as_deref(), temp.decimals), (Some("Temperature"), Some("°C"), Some(1)));
        assert_eq!(temp.url, "http://127.0.0.1:18085/Sensor?action=Get&id=/amdcpu/0/temperature/2");
        let ssds: Vec<_> = items.iter().filter(|i| i.group == "Test SSD").map(|i| i.group_id.as_str()).collect();
        assert_eq!(ssds, ["/nvme/0", "/nvme/1"]);
        // Same label under one CPU, told apart by type.
        let core1: Vec<_> = items.iter().filter(|i| i.label == "Core #1").map(|i| i.kind.as_deref()).collect();
        assert_eq!(core1, [Some("Clock"), Some("Factor")]);
        let nic = items.iter().find(|i| i.group == "Ethernet").unwrap();
        assert!(nic.url.ends_with("id=/nic/%257B00000000-0000-0000-0000-000000000001%257D/load/1"));
        assert!(LocalUrl::parse(&nic.url).is_some());
        // Nested hardware is its own group; a value of "-" has no unit.
        let fan = items.iter().find(|i| i.label == "Fan #1").unwrap();
        assert_eq!((fan.group.as_str(), fan.unit.clone(), fan.decimals), ("Test SuperIO", None, None));
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "touchdeck_data_test_{name}_{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn credentials_are_stored_encrypted_and_removed_when_cleared() {
        let dir = test_dir("creds");
        let svc = DataService::start_with(TIMING, Some(dir.clone()));
        svc.set_credentials(8085, "deck-user", "s3cret-pass").unwrap();
        let blob = std::fs::read(dir.join(DATA_SECRETS_FILE)).unwrap();
        let text = String::from_utf8_lossy(&blob);
        assert!(!text.contains("deck-user") && !text.contains("s3cret-pass"));
        assert_eq!(svc.credentials(), [CredentialInfo { port: 8085, username: "deck-user".into() }]);
        // A new service (next start) reads them back; a blob of another store does not decrypt.
        let again = DataService::start_with(TIMING, Some(dir.clone()));
        assert_eq!(again.shared.auth_for(8085).as_deref(), Some(base64(b"deck-user:s3cret-pass").as_str()));
        assert!(config::dpapi(&blob, false, b"TouchDeck.discord").is_err());
        again.set_credentials(8085, "", "").unwrap();
        assert!(!dir.join(DATA_SECRETS_FILE).exists());
        assert!(again.credentials().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Switching to portable mode copies the credentials file to the new data folder and then
    // moves the folder while the app runs: later saves and removals must go to the new one.
    #[test]
    fn credentials_follow_the_data_folder_when_it_moves() {
        let (a, b) = (test_dir("creds_a"), test_dir("creds_b"));
        let current = Arc::new(Mutex::new(a.clone()));
        let seen = Arc::clone(&current);
        let svc = DataService::start_in(TIMING, Box::new(move || Some(lock(&seen).clone())));
        svc.set_credentials(8085, "deck-user", "pw-a").unwrap();
        let in_a = std::fs::read(a.join(DATA_SECRETS_FILE)).unwrap();
        std::fs::copy(a.join(DATA_SECRETS_FILE), b.join(DATA_SECRETS_FILE)).unwrap();
        *lock(&current) = b.clone();
        svc.set_credentials(9000, "other", "pw-b").unwrap();
        let ports = |dir: &Path| {
            let mut p: Vec<u16> = load_credentials(dir).into_keys().collect();
            p.sort();
            p
        };
        assert_eq!(ports(&b), [8085, 9000]);
        assert_eq!(std::fs::read(a.join(DATA_SECRETS_FILE)).unwrap(), in_a);
        svc.set_credentials(8085, "", "").unwrap();
        svc.set_credentials(9000, "", "").unwrap();
        assert!(!b.join(DATA_SECRETS_FILE).exists());
        assert_eq!(ports(&a), [8085]);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn credentials_refuse_port_0_and_a_colon_in_the_user_name() {
        let dir = test_dir("creds_bad");
        let svc = DataService::start_with(TIMING, Some(dir.clone()));
        assert!(svc.set_credentials(0, "deck-user", "pw").is_err());
        // Basic auth would split "a:b" + ":" + password at the first colon.
        assert!(svc.set_credentials(8085, "a:b", "pw").is_err());
        assert!(svc.credentials().is_empty() && !dir.join(DATA_SECRETS_FILE).exists());
        // A colon in the password is fine: only the first one splits.
        svc.set_credentials(8085, "deck-user", "p:w").unwrap();
        assert_eq!(svc.shared.auth_for(8085).as_deref(), Some(base64(b"deck-user:p:w").as_str()));
        let shown = format!("{:?}", lock(&svc.shared.creds).get(&8085).unwrap());
        assert!(shown.contains("deck-user") && !shown.contains("p:w"), "{shown}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_number_too_large_for_f64_is_a_format_error() {
        let body = serde_json::json!({ "big": format!("1{}", "0".repeat(310)), "ok": "1e5" });
        let v = DataValue::of_body(&body, "/big");
        assert_eq!((v.status, v.value), (Status::Format, None));
        assert_eq!(DataValue::of_body(&body, "/ok").value, Some(Scalar::Text("1e5".into())));
    }

    // ---- loopback mock server ----

    #[derive(Clone)]
    enum Reply {
        Json(u16, String),
        Raw(u16, Vec<u8>, &'static str),
        Hang,
        /// Reads the request and closes the connection without a word.
        Close,
    }

    #[derive(Clone, Debug)]
    struct Seen {
        path: String,
        auth: Option<String>,
        at: Instant,
    }

    struct Mock {
        port: u16,
        seen: Arc<Mutex<Vec<Seen>>>,
    }

    impl Mock {
        fn start(addr: &str, reply: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Option<Mock> {
            let listener = TcpListener::bind(addr).ok()?;
            let port = listener.local_addr().ok()?.port();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let log = Arc::clone(&seen);
            let reply = Arc::new(reply);
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let log = Arc::clone(&log);
                    let reply = Arc::clone(&reply);
                    thread::spawn(move || serve(stream, &log, &*reply));
                }
            });
            Some(Mock { port, seen })
        }

        fn hits(&self, path: &str) -> usize {
            lock(&self.seen).iter().filter(|s| s.path == path).count()
        }

        fn url(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }
    }

    // Keeps the connection open between answers, as http.sys (behind the LHM web server) does, so
    // WinHTTP can reuse it for the next request to the same server.
    fn serve(mut stream: TcpStream, log: &Mutex<Vec<Seen>>, reply: &dyn Fn(&str) -> Reply) {
        while serve_one(&mut stream, log, reply) {}
    }

    fn serve_one(stream: &mut TcpStream, log: &Mutex<Vec<Seen>>, reply: &dyn Fn(&str) -> Reply) -> bool {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return false,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let head = String::from_utf8_lossy(&buf).to_string();
        let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
        assert!(head.starts_with("GET "), "only GET is sent: {head}");
        let auth = head
            .lines()
            .find_map(|l| l.strip_prefix("Authorization: ").map(str::to_string));
        lock(log).push(Seen { path: path.clone(), auth, at: Instant::now() });
        let (status, body, kind) = match reply(&path) {
            Reply::Json(s, b) => (s, b.into_bytes(), "application/json"),
            Reply::Raw(s, b, k) => (s, b, k),
            Reply::Hang => {
                thread::sleep(Duration::from_secs(4));
                return false;
            }
            Reply::Close => return false,
        };
        let extra = if status == 302 { "Location: /moved\r\n" } else { "" };
        let _ = write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{extra}\r\n",
            body.len()
        );
        stream.write_all(&body).is_ok()
    }

    fn fast() -> Timing {
        Timing {
            min_interval: Duration::from_millis(50),
            max_interval: Duration::from_secs(30),
            backoff_base: Duration::from_millis(100),
            backoff_cap: Duration::from_millis(300),
            watch_ttl: Duration::from_millis(300),
            forget_after: Duration::from_secs(60),
            limits_ttl: Duration::from_secs(60),
        }
    }

    fn in_flight(svc: &DataService) -> usize {
        lock(&svc.shared.state).entries.values().filter(|e| e.in_flight).count()
    }

    fn target(url: &str, pointer: &str, interval_ms: u64) -> DataTarget {
        DataTarget { url: url.into(), pointer: pointer.into(), interval_ms: Some(interval_ms), source: None }
    }

    // Polls like the UI does until no value is pending, or gives up after `limit`.
    fn settle(svc: &DataService, targets: &[DataTarget], limit: Duration) -> Vec<DataValue> {
        let start = Instant::now();
        loop {
            let out = svc.values(targets);
            if out.iter().all(|v| v.status != Status::Pending) || start.elapsed() > limit {
                return out;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn tiles_sharing_a_url_share_one_request() {
        let mock = Mock::start("127.0.0.1:0", |path| match path {
            "/a" => Reply::Json(200, r#"{"x": 1.5, "y": "on"}"#.into()),
            _ => Reply::Json(200, r#"{"v": 7}"#.into()),
        })
        .unwrap();
        let svc = DataService::start_with(Timing { min_interval: Duration::from_secs(10), ..fast() }, None);
        let targets = [
            target(&mock.url("/a"), "/x", 10_000),
            target(&mock.url("/a"), "/y", 10_000),
            target(&mock.url("/b"), "/v", 10_000),
            target(&mock.url("/b"), "/nope", 10_000),
            target("http://10.0.0.1/", "/v", 10_000),
        ];
        let out = settle(&svc, &targets, Duration::from_secs(5));
        assert_eq!(out[0].value, Some(Scalar::Number(1.5)));
        assert_eq!(out[1].value, Some(Scalar::Text("on".into())));
        assert_eq!(out[2].value, Some(Scalar::Number(7.0)));
        assert_eq!(out[3].status, Status::Missing);
        assert_eq!(out[4].status, Status::Invalid);
        for _ in 0..5 {
            svc.values(&targets);
            thread::sleep(Duration::from_millis(30));
        }
        assert_eq!((mock.hits("/a"), mock.hits("/b")), (1, 1));
        assert!(lock(&mock.seen).iter().all(|s| s.auth.is_none()));
    }

    #[test]
    fn login_failures_are_auth_and_other_http_errors_keep_their_status() {
        let status = |e: NetError| {
            let v = DataValue::of_fail(&Fail::from(e));
            (v.status, v.message.unwrap_or_default())
        };
        assert_eq!(status(NetError::Status(401)), (Status::Auth, "HTTP 401".into()));
        assert_eq!(status(NetError::Status(403)), (Status::Auth, "HTTP 403".into()));
        assert_eq!(status(NetError::Status(404)), (Status::Format, "HTTP 404".into()));
        assert_eq!(status(NetError::Status(500)), (Status::Format, "HTTP 500".into()));
        assert_eq!(status(NetError::Status(302)), (Status::Format, "HTTP 302".into()));
        assert_eq!(status(NetError::TooLarge), (Status::Format, "response over 1 MiB".into()));
        assert_eq!(status(NetError::Timeout), (Status::Unreachable, "timeout".into()));
        assert_eq!(status(NetError::Connect("refused".into())), (Status::Unreachable, "refused".into()));
        assert_eq!(status(NetError::Dropped("cut".into())), (Status::Unreachable, "cut".into()));
        assert_eq!(serde_json::to_value(Status::Auth).unwrap(), "auth");
    }

    #[test]
    fn bad_answers_are_format_errors_and_redirects_are_not_followed() {
        let big = format!("[{}0]", "0,".repeat(MAX_BYTES / 2));
        let mock = Mock::start("127.0.0.1:0", move |path| match path {
            "/big" => Reply::Json(200, big.clone()),
            "/html" => Reply::Raw(200, b"<html></html>".to_vec(), "text/html"),
            "/redirect" => Reply::Json(302, "{}".into()),
            "/moved" => Reply::Json(200, r#"{"v": 1}"#.into()),
            "/auth" => Reply::Json(401, "{}".into()),
            "/forbidden" => Reply::Json(403, "{}".into()),
            _ => Reply::Json(404, "{}".into()),
        })
        .unwrap();
        let svc = DataService::start_with(fast(), None);
        let paths = ["/big", "/html", "/redirect", "/auth", "/forbidden", "/gone"];
        let targets: Vec<_> = paths.iter().map(|p| target(&mock.url(p), "/v", 50)).collect();
        let out = settle(&svc, &targets, Duration::from_secs(5));
        let got: Vec<_> = out.iter().map(|v| (v.status, v.message.clone().unwrap_or_default())).collect();
        assert_eq!(
            got,
            [
                (Status::Format, "response over 1 MiB".into()),
                (Status::Format, "not JSON".into()),
                (Status::Format, "HTTP 302".into()),
                (Status::Auth, "HTTP 401".into()),
                (Status::Auth, "HTTP 403".into()),
                (Status::Format, "HTTP 404".into()),
            ]
        );
        assert_eq!(mock.hits("/moved"), 0);
        // A tile and the editor's one-shot check name a login failure the same way.
        assert_eq!(svc.test_url(&mock.url("/auth"), "/v", None).status, Status::Auth);
    }

    #[test]
    fn a_closed_port_is_unreachable_quickly_and_backs_off_the_whole_server() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let url = LocalUrl::parse(&format!("http://127.0.0.1:{port}/x")).unwrap();
        let start = Instant::now();
        assert!(matches!(fetch_json(&url, None, TOTAL_TIMEOUT), Err(Fail::Unreachable(_))));
        assert!(start.elapsed() < Duration::from_millis(900), "took {:?}", start.elapsed());

        let svc = DataService::start_with(fast(), None);
        let targets = [target(&url.to_string(), "/v", 50), target(&url.with_path("/y").to_string(), "/v", 50)];
        let out = settle(&svc, &targets, Duration::from_secs(5));
        assert!(out.iter().all(|v| v.status == Status::Unreachable));
        let entries = &lock(&svc.shared.state).entries;
        // Both URLs wait for the one server retry, even the one never requested.
        let dues: Vec<_> = entries.values().map(|e| e.next_due).collect();
        assert_eq!(dues[0], dues[1]);
    }

    #[test]
    fn a_server_that_never_answers_times_out_within_the_total_limit() {
        let mock = Mock::start("127.0.0.1:0", |_| Reply::Hang).unwrap();
        let url = LocalUrl::parse(&mock.url("/slow")).unwrap();
        let start = Instant::now();
        assert_eq!(fetch_json(&url, None, TOTAL_TIMEOUT), Err(Fail::Timeout));
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(900) && took < Duration::from_millis(1500), "took {took:?}");
    }

    // Found against LHM on the owner's PC (2026-12-07): WinHTTP sent the request for a missing
    // sensor on the connection the previous answer left open, reported no new connect, and the
    // silent server was taken for a stopped one, which held back every row of that server.
    #[test]
    fn a_silent_answer_on_a_reused_connection_is_a_timeout_not_a_stopped_server() {
        let Some(mock) = Mock::start("127.0.0.1:0", |path| {
            if path == "/gone" { Reply::Hang } else { Reply::Json(200, r#"{"value":1}"#.into()) }
        }) else {
            return;
        };
        let ok = LocalUrl::parse(&mock.url("/ok")).unwrap();
        let gone = LocalUrl::parse(&mock.url("/gone")).unwrap();
        for _ in 0..3 {
            assert!(fetch_json(&ok, None, TOTAL_TIMEOUT).is_ok());
            let start = Instant::now();
            assert_eq!(fetch_json(&gone, None, TOTAL_TIMEOUT).map(|_| ()), Err(Fail::Timeout));
            assert!(start.elapsed() >= Duration::from_millis(900), "{:?}", start.elapsed());
        }
    }

    // A server that takes the request and closes without a word is up; one that stopped after
    // answering on a kept-alive connection is not, even though WinHTTP could have kept that
    // connection: it connects anew and the connect fails.
    #[test]
    fn a_dropped_answer_is_told_from_a_stopped_server() {
        let mock = Mock::start("127.0.0.1:0", |path| {
            if path == "/close" { Reply::Close } else { Reply::Json(200, r#"{"v":1}"#.into()) }
        })
        .unwrap();
        let close = LocalUrl::parse(&mock.url("/close")).unwrap();
        let ok = LocalUrl::parse(&mock.url("/ok")).unwrap();
        let dropped = |r: Result<Value, Fail>| {
            // Reported by WinHttpSendRequest or WinHttpReceiveResponse, depending on timing
            assert!(matches!(&r, Err(Fail::Dropped(m)) if m.contains(": 0x")), "{r:?}");
        };
        dropped(fetch_json(&close, None, TOTAL_TIMEOUT));
        assert!(fetch_json(&ok, None, TOTAL_TIMEOUT).is_ok());
        dropped(fetch_json(&close, None, TOTAL_TIMEOUT));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            serve_one(&mut stream, &Mutex::new(Vec::new()), &|_| Reply::Json(200, r#"{"v":1}"#.into()));
            drop(listener);
            thread::sleep(Duration::from_millis(100));
            drop(stream);
        });
        let url = LocalUrl::parse(&format!("http://127.0.0.1:{port}/x")).unwrap();
        assert!(fetch_json(&url, None, TOTAL_TIMEOUT).is_ok());
        srv.join().unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(matches!(fetch_json(&url, None, TOTAL_TIMEOUT), Err(Fail::Unreachable(_))));
    }

    // Fable 0.3.6 review L4: one URL the server drops must not stop the server's other rows.
    #[test]
    fn a_dropped_answer_backs_off_that_url_only() {
        let mock = Mock::start("127.0.0.1:0", |path| {
            if path == "/close" { Reply::Close } else { Reply::Json(200, r#"{"v":1}"#.into()) }
        })
        .unwrap();
        let svc = DataService::start_with(Timing { watch_ttl: Duration::from_secs(5), ..fast() }, None);
        let targets = [target(&mock.url("/close"), "/v", 50), target(&mock.url("/ok"), "/v", 50)];
        settle(&svc, &targets, Duration::from_secs(5));
        let before = mock.hits("/ok");
        thread::sleep(Duration::from_millis(1000));
        let out = svc.values(&targets);
        assert_eq!(out[0].status, Status::Unreachable);
        assert!(out[0].message.as_deref().is_some_and(|m| m.contains(": 0x")), "{:?}", out[0]);
        assert_eq!(out[1].value, Some(Scalar::Number(1.0)), "{:?}", out[1]);
        // 50 ms interval: about 20 in a second when nothing holds it back
        assert!(mock.hits("/ok") - before >= 8, "ok hits {}", mock.hits("/ok") - before);
    }

    // Neon 0.3.6 review M-6: rows of a sensor that no longer exists hang a second each; the
    // server's other rows keep their schedule meanwhile, and no more than HOST_PARALLEL
    // requests of a server are out at once.
    #[test]
    fn missing_items_do_not_hold_back_the_other_rows_of_their_server() {
        let mock = Mock::start("127.0.0.1:0", |path| {
            if path.starts_with("/gone") { Reply::Hang } else { Reply::Json(200, r#"{"v":1}"#.into()) }
        })
        .unwrap();
        let svc = DataService::start_with(Timing { watch_ttl: Duration::from_secs(10), ..fast() }, None);
        let mut targets: Vec<_> = (0..6).map(|i| target(&mock.url(&format!("/gone{i}")), "/v", 50)).collect();
        targets.push(target(&mock.url("/ok"), "/v", 50));
        let start = Instant::now();
        let mut peak = 0;
        while start.elapsed() < Duration::from_secs(3) {
            svc.values(&targets);
            peak = peak.max(in_flight(&svc));
            thread::sleep(Duration::from_millis(5));
        }
        assert!(peak <= HOST_PARALLEL, "peak {peak}");
        // Serially each round waits 6 s for the missing rows; side by side the healthy row keeps
        // its 50 ms interval once it has answered (about 50 in the 2.5 s after the first round).
        assert!(mock.hits("/ok") >= 15, "ok hits {}", mock.hits("/ok"));
        assert!((0..6).all(|i| mock.hits(&format!("/gone{i}")) >= 1));
    }

    fn idle_entry(spelling: &str, path: &str, answered: bool, now: Instant) -> Entry {
        Entry {
            url: LocalUrl::parse(&format!("http://{spelling}:9000{path}")).unwrap(),
            health: None,
            interval: Duration::from_millis(50),
            watched_until: now + Duration::from_secs(1),
            next_due: now,
            failures: 0,
            in_flight: false,
            creds_saved: None,
            result: answered.then_some(Ok(Value::Null)),
        }
    }

    // A stopped program costs one refused connection per backoff step, as when the worker asked
    // one URL after another; a server that answers gets up to HOST_PARALLEL requests at once.
    #[test]
    fn a_server_not_known_up_is_asked_once_and_an_up_one_up_to_the_cap() {
        let now = Instant::now();
        let origin = ("127.0.0.1", 9000);
        // The first `unproven` URLs have not answered with a value last time.
        let with = |unproven: usize, host: Option<Host>| {
            let mut s = State::default();
            for i in 0..6 {
                s.entries.insert(format!("u{i}"), idle_entry("127.0.0.1", &format!("/u{i}"), i >= unproven, now));
            }
            if let Some(h) = host {
                s.hosts.insert(origin, h);
            }
            s
        };
        // Never asked, or refused and its retry time come: one request, the rest wait for it.
        assert_eq!(take_due(&mut with(0, None), now).len(), 1);
        let down = |retry_at| Some(Host::Down { failures: 2, retry_at, since: now });
        assert_eq!(take_due(&mut with(0, down(now)), now).len(), 1);
        assert!(take_due(&mut with(0, down(now + Duration::from_secs(1))), now).is_empty());
        // Up: up to the cap, and nothing more while those are out.
        let mut up = with(0, Some(Host::Up));
        assert_eq!(take_due(&mut up, now).len(), HOST_PARALLEL);
        assert!(take_due(&mut up, now).is_empty());
        // Five URLs without a value take three slots at most; the one that answered gets the fourth.
        let mut mixed = with(5, Some(Host::Up));
        let picked = take_due(&mut mixed, now);
        assert_eq!(picked.len(), HOST_PARALLEL);
        assert!(picked.iter().any(|(k, ..)| k == "u5"));
        // Another spelling of the port shares its cap.
        let mut shared = with(0, Some(Host::Up));
        for i in 0..3 {
            let mut e = idle_entry("localhost", &format!("/l{i}"), true, now);
            e.in_flight = true;
            shared.entries.insert(format!("l{i}"), e);
        }
        assert_eq!(take_due(&mut shared, now).len(), 1);
    }

    #[test]
    fn refusals_of_requests_out_together_are_one_backoff_step() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let timing = fast();
        let mut s = State::default();
        for key in ["u0", "u1"] {
            let mut e = idle_entry("127.0.0.1", &format!("/{key}"), true, t0);
            e.in_flight = true;
            s.entries.insert(key.into(), e);
        }
        s.hosts.insert(("127.0.0.1", 9000), Host::Up);
        let url = |key: &str| s_url(key);
        let refused = || Err(Fail::Unreachable("refused".into()));
        land(&mut s, &timing, "u0", &url("u0"), t0, refused(), t0 + ms(10));
        land(&mut s, &timing, "u1", &url("u1"), t0, refused(), t0 + ms(20));
        let first = Host::Down { failures: 1, retry_at: t0 + ms(110), since: t0 + ms(10) };
        assert_eq!(s.hosts[&("127.0.0.1", 9000)], first);
        assert!(s.entries.values().all(|e| e.next_due == t0 + ms(110) && !e.in_flight));
        // The retry, sent after that, is the next step.
        land(&mut s, &timing, "u0", &url("u0"), t0 + ms(110), refused(), t0 + ms(120));
        assert!(matches!(s.hosts[&("127.0.0.1", 9000)], Host::Down { failures: 2, .. }));
        // Any answer ends it.
        land(&mut s, &timing, "u0", &url("u0"), t0 + ms(320), Err(Fail::Timeout), t0 + ms(330));
        assert_eq!(s.hosts[&("127.0.0.1", 9000)], Host::Up);
    }

    fn s_url(key: &str) -> LocalUrl {
        LocalUrl::parse(&format!("http://127.0.0.1:9000/{key}")).unwrap()
    }

    // 0.4.0 review (Neon M-1, Fable L4): a refusal of a request sent with the login before a save
    // neither starts a backoff nor marks the server down; one sent after the save still does.
    #[test]
    fn a_refusal_sent_before_a_login_save_does_not_back_off() {
        let dir = test_dir("creds_stale");
        let svc = DataService::start_with(fast(), Some(dir.clone()));
        let t0 = Instant::now();
        {
            let mut s = lock(&svc.shared.state);
            for key in ["u0", "u1"] {
                let mut e = idle_entry("127.0.0.1", &format!("/{key}"), true, t0);
                // Out of the worker's reach: only this test lands it
                e.watched_until = t0;
                e.in_flight = true;
                s.entries.insert(key.into(), e);
            }
        }
        thread::sleep(Duration::from_millis(5));
        svc.set_credentials(9000, "user", "pass").unwrap();
        let saved = Instant::now();
        let mut s = lock(&svc.shared.state);
        land(&mut s, &fast(), "u0", &s_url("u0"), t0, Err(Fail::Auth(401)), saved + Duration::from_millis(10));
        land(&mut s, &fast(), "u1", &s_url("u1"), t0, Err(Fail::Unreachable("refused".into())), saved + Duration::from_millis(20));
        assert!(s.hosts.is_empty(), "{:?}", s.hosts);
        for key in ["u0", "u1"] {
            let e = &s.entries[key];
            assert!(!e.in_flight && e.failures == 0 && e.next_due <= saved, "{key}: failures {} due later", e.failures);
        }
        // A request sent after the save tells about the new login.
        let after = saved + Duration::from_millis(30);
        land(&mut s, &fast(), "u0", &s_url("u0"), after, Err(Fail::Auth(401)), after + Duration::from_millis(10));
        assert_eq!(s.entries["u0"].failures, 1);
        assert!(s.entries["u0"].next_due > after);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 0.4.0 review (Neon M-2, Fable L10): requests out at once are capped over all ports, and URLs
    // that have not answered never take the last slot, so a row that answered still gets one.
    #[test]
    fn requests_out_at_once_are_capped_over_all_ports() {
        let now = Instant::now();
        let mut s = State::default();
        for port in 9001..9005u16 {
            for i in 0..4 {
                let mut e = idle_entry("127.0.0.1", &format!("/u{i}"), i == 3, now);
                e.url = LocalUrl::parse(&format!("http://127.0.0.1:{port}/u{i}")).unwrap();
                s.entries.insert(format!("{port}/u{i}"), e);
            }
            s.hosts.insert(("127.0.0.1", port), Host::Up);
        }
        let picked = take_due(&mut s, now);
        assert_eq!(picked.len(), GLOBAL_PARALLEL, "{:?}", picked.iter().map(|p| &p.0).collect::<Vec<_>>());
        let answered = picked.iter().filter(|(k, ..)| k.ends_with("/u3")).count();
        assert!(answered >= 1, "no slot for a row that answered");
        assert!(take_due(&mut s, now).is_empty());
    }

    // 0.4.0 review (Fable L7, Neon M-2): a request that could not start backs off its URL alone
    // and leaves the server's state as it was (it is not taken as an answer).
    #[test]
    fn a_request_that_never_started_leaves_the_server_state() {
        let now = Instant::now();
        let timing = fast();
        for host in [None, Some(Host::Down { failures: 2, retry_at: now, since: now })] {
            let mut s = State::default();
            let mut e = idle_entry("127.0.0.1", "/u0", false, now);
            e.in_flight = true;
            s.entries.insert("u0".into(), e);
            if let Some(h) = host {
                s.hosts.insert(("127.0.0.1", 9000), h);
            }
            give_back(&mut s, &timing, "u0", Fail::Dropped("worker thread: test".into()), now);
            assert_eq!(s.hosts.get(&("127.0.0.1", 9000)).copied(), host);
            let e = &s.entries["u0"];
            assert!(!e.in_flight && e.failures == 1 && e.next_due == now + timing.backoff_base);
            assert!(matches!(e.result, Some(Err(Fail::Dropped(_)))));
        }
    }

    // Neon 0.3.6 review M-7: a shorter interval counts from the last fetch, not after the longer
    // wait already planned.
    #[test]
    fn a_shorter_interval_applies_at_once() {
        let mock = Mock::start("127.0.0.1:0", |_| Reply::Json(200, r#"{"v":1}"#.into())).unwrap();
        let svc = DataService::start_with(fast(), None);
        let url = mock.url("/v");
        settle(&svc, &[target(&url, "/v", 30_000)], Duration::from_secs(5));
        thread::sleep(Duration::from_millis(100));
        assert_eq!(mock.hits("/v"), 1);
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(600) {
            svc.values(&[target(&url, "/v", 50)]);
            thread::sleep(Duration::from_millis(20));
        }
        assert!(mock.hits("/v") >= 4, "hits {}", mock.hits("/v"));
    }

    // Neon 0.3.6 review M-7: saving a login retries a server that was backing off at once, so a
    // program started together with the save shows its values without waiting out the backoff.
    #[test]
    fn saving_a_login_ends_the_backoff_of_its_server() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dir = test_dir("creds_backoff");
        let svc = DataService::start_with(
            Timing { backoff_base: Duration::from_secs(10), backoff_cap: Duration::from_secs(30), watch_ttl: Duration::from_secs(5), ..fast() },
            Some(dir.clone()),
        );
        let targets = [target(&format!("http://127.0.0.1:{port}/v"), "/v", 50)];
        assert_eq!(settle(&svc, &targets, Duration::from_secs(5))[0].status, Status::Unreachable);
        let Some(mock) = Mock::start(&format!("127.0.0.1:{port}"), |_| Reply::Json(200, r#"{"v":1}"#.into())) else {
            return;
        };
        svc.set_credentials(port, "user", "pass").unwrap();
        let start = Instant::now();
        let mut last = svc.values(&targets);
        while last[0].status != Status::Ok && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(20));
            last = svc.values(&targets);
        }
        assert_eq!(last[0].value, Some(Scalar::Number(1.0)), "{:?} after {:?}", last[0], start.elapsed());
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        // The refused request given up before the save may still reach the new server: WinHTTP
        // keeps retrying the connect for about 2 s on its own thread (see net::get).
        assert!(lock(&mock.seen).iter().any(|s| s.auth.as_deref() == Some("Basic dXNlcjpwYXNz")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failures_back_off_per_url_and_doubling_up_to_the_cap() {
        let mock = Mock::start("127.0.0.1:0", |path| match path {
            "/fail" => Reply::Json(500, "{}".into()),
            _ => Reply::Json(200, r#"{"v": 1}"#.into()),
        })
        .unwrap();
        let svc = DataService::start_with(Timing { watch_ttl: Duration::from_secs(5), ..fast() }, None);
        let targets = [target(&mock.url("/fail"), "/v", 50), target(&mock.url("/ok"), "/v", 50)];
        let start = Instant::now();
        while lock(&mock.seen).iter().filter(|s| s.path == "/fail").count() < 5 && start.elapsed() < Duration::from_secs(5) {
            svc.values(&targets);
            thread::sleep(Duration::from_millis(10));
        }
        let times: Vec<Instant> = lock(&mock.seen).iter().filter(|s| s.path == "/fail").map(|s| s.at).collect();
        let gaps: Vec<u128> = times.windows(2).map(|w| (w[1] - w[0]).as_millis()).collect();
        assert!(gaps.len() >= 4, "{gaps:?}");
        assert!(gaps[0] >= 90 && gaps[1] >= 190 && gaps[2] >= 290 && gaps[3] >= 290 && gaps[3] < 600, "{gaps:?}");
        // The healthy URL of the same server kept its own 50 ms schedule meanwhile.
        assert!(mock.hits("/ok") > 10, "ok hits {}", mock.hits("/ok"));
    }

    #[test]
    fn requests_stop_once_no_tile_asks() {
        let mock = Mock::start("127.0.0.1:0", |_| Reply::Json(200, r#"{"v": 1}"#.into())).unwrap();
        let svc = DataService::start_with(fast(), None);
        svc.values(&[target(&mock.url("/v"), "/v", 50)]);
        thread::sleep(Duration::from_millis(600));
        let after_ttl = mock.hits("/v");
        assert!(after_ttl >= 2, "polled {after_ttl}");
        thread::sleep(Duration::from_millis(400));
        assert_eq!(mock.hits("/v"), after_ttl);
    }

    #[test]
    fn source_health_tells_a_missing_item_from_a_stopped_program() {
        let mock = Mock::start("127.0.0.1:0", |path| {
            if path.starts_with("/Sensor?action=Get&id=/amdcpu/0/temperature/2") {
                Reply::Json(200, r#"{"value":67.2500076,"min":47.5000076,"max":67.2500076,"format":"{0:F1} °C"}"#.into())
            } else if path == "/data.json" {
                Reply::Json(200, lhm_fixture().to_string())
            } else {
                Reply::Hang
            }
        })
        .unwrap();
        let svc = DataService::start_with(fast(), None);
        let lhm = |id: &str| DataTarget {
            url: mock.url(&format!("/Sensor?action=Get&id={}", encode_query(id))),
            pointer: "/value".into(),
            interval_ms: Some(50),
            source: Some("lhm".into()),
        };
        let plain = DataTarget { source: None, ..lhm("/gone/0") };
        let targets = [lhm("/amdcpu/0/temperature/2"), lhm("/gone/1"), plain];
        let out = settle(&svc, &targets, Duration::from_secs(8));
        assert_eq!(out[0].value, Some(Scalar::Number(67.2500076)));
        assert_eq!(out[1].status, Status::Missing);
        // A row typed by hand has no health path: a silent server stays unreachable.
        assert_eq!(out[2].status, Status::Unreachable);
    }

    // The value request hangs and the health check is refused for a missing login: the row
    // says the program wants a login, not that it stopped.
    #[test]
    fn a_health_check_refused_for_a_login_is_auth_not_timeout() {
        let mock = Mock::start("127.0.0.1:0", |path| {
            if path == "/data.json" { Reply::Json(401, "{}".into()) } else { Reply::Hang }
        })
        .unwrap();
        let svc = DataService::start_with(fast(), None);
        let url = mock.url("/Sensor?action=Get&id=/amdcpu/0/temperature/2");
        let v = svc.test_url(&url, "/value", Some("lhm"));
        assert_eq!((v.status, v.message.as_deref()), (Status::Auth, Some("HTTP 401")));
        assert_eq!(svc.test_url(&url, "/value", None).status, Status::Unreachable);
    }

    #[test]
    fn source_probe_lists_items_and_sends_stored_credentials() {
        let mock = Mock::start("127.0.0.1:0", |path| match path {
            "/data.json" => Reply::Json(200, lhm_fixture().to_string()),
            _ => Reply::Json(404, "{}".into()),
        })
        .unwrap();
        let dir = test_dir("probe");
        let svc = DataService::start_with(fast(), Some(dir.clone()));
        let base = format!("http://127.0.0.1:{}", mock.port);
        let probe = svc.probe_source("lhm", &base);
        assert_eq!((probe.status, probe.items.len()), (Status::Ok, 8));
        assert_eq!(lock(&mock.seen)[0].auth, None);
        svc.set_credentials(mock.port, "user", "pass").unwrap();
        svc.probe_source("lhm", &base);
        assert_eq!(lock(&mock.seen)[1].auth.as_deref(), Some("Basic dXNlcjpwYXNz"));
        assert_eq!(svc.probe_source("nope", &base).status, Status::Invalid);
        assert_eq!(svc.probe_source("lhm", "http://example.com:8085").status, Status::Invalid);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn localhost_and_ipv6_loopback_reach_their_servers() {
        // Skipped where the machine has no IPv6 loopback.
        let Some(v6) = Mock::start("[::1]:0", |_| Reply::Json(200, r#"{"v": 6}"#.into())) else { return };
        let url = LocalUrl::parse(&format!("http://[::1]:{}/", v6.port)).unwrap();
        assert_eq!(fetch_json(&url, None, TOTAL_TIMEOUT).ok(), Some(serde_json::json!({ "v": 6 })));
        // A server on both stacks, like http.sys under LibreHardwareMonitor, answers `localhost`.
        let v4 = Mock::start(&format!("127.0.0.1:{}", v6.port), |_| Reply::Json(200, r#"{"v": 4}"#.into())).unwrap();
        let url = LocalUrl::parse(&format!("http://localhost:{}/", v4.port)).unwrap();
        let start = Instant::now();
        assert!(fetch_json(&url, None, TOTAL_TIMEOUT).is_ok());
        assert!(start.elapsed() < TOTAL_TIMEOUT, "took {:?}", start.elapsed());
        // Recorded, not asserted: a server on 127.0.0.1 only, asked as `localhost`.
        let only4 = Mock::start("127.0.0.1:0", |_| Reply::Json(200, "{}".into())).unwrap();
        let url = LocalUrl::parse(&format!("http://localhost:{}/", only4.port)).unwrap();
        let start = Instant::now();
        let r = fetch_json(&url, None, TOTAL_TIMEOUT);
        eprintln!("localhost to a 127.0.0.1-only server: {:?} after {:?}", r.map(|_| "ok"), start.elapsed());
    }

    #[test]
    fn hardware_node_high_and_critical_limits_apply_to_its_temperature_sensors_only() {
        let lhm = source_by_id("lhm").unwrap();
        let base = LocalUrl::parse("http://127.0.0.1:8085").unwrap();
        let sensor = |id: u32, text: &str, kind: &str, sid: &str, value: &str| {
            serde_json::json!({
                "id": id, "Text": text, "Min": value, "Value": value, "Max": value, "SensorId": sid,
                "Type": kind, "RawMin": value, "RawValue": value, "RawMax": value, "Children": []
            })
        };
        let tree = serde_json::json!({
            "id": 0, "Text": "Sensor", "Children": [{
                "id": 1, "Text": "TEST-PC", "Children": [
                    {
                        "id": 2, "Text": "DIMM #1", "HardwareId": "/memory/dimm/1",
                        "Children": [
                            { "id": 3, "Text": "Temperatures", "Children": [
                                sensor(4, "Thermal Sensor", "Temperature", "/memory/dimm/1/temperature/0", "42.5 °C"),
                                sensor(5, "Thermal Sensor High Limit", "Temperature", "/memory/dimm/1/temperature/1", "55.0 °C"),
                                sensor(6, "Thermal Sensor Critical High Limit", "Temperature", "/memory/dimm/1/temperature/2", "85.0 °C"),
                                sensor(7, "Thermal Sensor Low Limit", "Temperature", "/memory/dimm/1/temperature/3", "0.0 °C"),
                            ]},
                            { "id": 8, "Text": "Voltages", "Children": [
                                sensor(9, "VDD", "Voltage", "/memory/dimm/1/voltage/0", "1.350 V"),
                            ]}
                        ]
                    },
                    {
                        // Only High Limit, no Critical High Limit -> ignored
                        "id": 10, "Text": "DIMM #2", "HardwareId": "/memory/dimm/2",
                        "Children": [{ "id": 11, "Text": "Temperatures", "Children": [
                            sensor(12, "Thermal Sensor", "Temperature", "/memory/dimm/2/temperature/0", "41.0 °C"),
                            sensor(13, "Thermal Sensor High Limit", "Temperature", "/memory/dimm/2/temperature/1", "55.0 °C"),
                        ]}]
                    },
                    {
                        // Inverted limits (warn >= crit) -> ignored
                        "id": 14, "Text": "DIMM #3", "HardwareId": "/memory/dimm/3",
                        "Children": [{ "id": 15, "Text": "Temperatures", "Children": [
                            sensor(16, "Thermal Sensor", "Temperature", "/memory/dimm/3/temperature/0", "41.0 °C"),
                            sensor(17, "Thermal Sensor High Limit", "Temperature", "/memory/dimm/3/temperature/1", "90.0 °C"),
                            sensor(18, "Thermal Sensor Critical High Limit", "Temperature", "/memory/dimm/3/temperature/2", "85.0 °C"),
                        ]}]
                    }
                ]
            }]
        });
        let items = list_items(lhm, lhm.list.as_ref().unwrap(), &base, &tree);
        let lim = |sid: &str| items.iter().find(|i| i.id == sid).unwrap().limits;
        assert_eq!(lim("/memory/dimm/1/temperature/0"), Some([55.0, 85.0]));
        assert_eq!(lim("/memory/dimm/1/temperature/1"), None);
        assert_eq!(lim("/memory/dimm/1/temperature/2"), None);
        assert_eq!(lim("/memory/dimm/1/voltage/0"), None);
        assert_eq!(lim("/memory/dimm/2/temperature/0"), None);
        assert_eq!(lim("/memory/dimm/3/temperature/0"), None);
    }

    #[test]
    fn runtime_values_attach_lhm_hardware_limits_without_probing_first() {
        let tree = serde_json::json!({
            "id": 0, "Text": "Sensor", "Children": [{
                "id": 1, "Text": "TEST-PC", "Children": [{
                    "id": 2, "Text": "DIMM #1", "HardwareId": "/memory/dimm/1",
                    "Children": [{ "id": 3, "Text": "Temperatures", "Children": [
                        { "id": 4, "Text": "Thermal Sensor", "SensorId": "/memory/dimm/1/temperature/0", "Type": "Temperature", "Value": "58.0 °C", "Children": [] },
                        { "id": 5, "Text": "Thermal Sensor High Limit", "SensorId": "/memory/dimm/1/temperature/1", "Type": "Temperature", "Value": "55.0 °C", "Children": [] },
                        { "id": 6, "Text": "Thermal Sensor Critical High Limit", "SensorId": "/memory/dimm/1/temperature/2", "Type": "Temperature", "Value": "85.0 °C", "Children": [] },
                    ]}]
                }]
            }]
        });
        let mock = Mock::start("127.0.0.1:0", move |path| match path {
            "/data.json" => Reply::Json(200, tree.to_string()),
            p if p.starts_with("/Sensor?action=Get&id=/memory/dimm/1/temperature/0") => {
                Reply::Json(200, r#"{"value": 58.0}"#.into())
            }
            _ => Reply::Json(404, "{}".into()),
        })
        .unwrap();
        let svc = DataService::start_with(fast(), None);
        let targets = [DataTarget {
            url: mock.url("/Sensor?action=Get&id=/memory/dimm/1/temperature/0"),
            pointer: "/value".into(),
            interval_ms: Some(50),
            source: Some("lhm".into()),
        }];
        let start = Instant::now();
        let mut last = svc.values(&targets);
        while (last[0].status != Status::Ok || last[0].limits.is_none()) && start.elapsed() < Duration::from_secs(4) {
            thread::sleep(Duration::from_millis(20));
            last = svc.values(&targets);
        }
        assert_eq!(last[0].status, Status::Ok);
        assert_eq!(last[0].value, Some(Scalar::Number(58.0)));
        assert_eq!(last[0].limits, Some([55.0, 85.0]));
        assert_eq!(mock.hits("/data.json"), 1, "list fetched once per origin");
    }

    fn dimm_tree(warn: f64, crit: f64) -> String {
        serde_json::json!({
            "id": 0, "Text": "Sensor", "Children": [{
                "id": 1, "Text": "TEST-PC", "Children": [{
                    "id": 2, "Text": "DIMM #1", "HardwareId": "/memory/dimm/1",
                    "Children": [{ "id": 3, "Text": "Temperatures", "Children": [
                        { "id": 4, "Text": "Thermal Sensor", "SensorId": "/memory/dimm/1/temperature/0", "Type": "Temperature", "Value": "58.0 °C", "Children": [] },
                        { "id": 5, "Text": "Thermal Sensor High Limit", "SensorId": "/memory/dimm/1/temperature/1", "Type": "Temperature", "Value": format!("{warn:.1} °C"), "Children": [] },
                        { "id": 6, "Text": "Thermal Sensor Critical High Limit", "SensorId": "/memory/dimm/1/temperature/2", "Type": "Temperature", "Value": format!("{crit:.1} °C"), "Children": [] },
                    ]}]
                }]
            }]
        })
        .to_string()
    }

    // C-01: failed /data.json retries with backoff instead of locking loaded=true, and a failed
    // refresh clears stale limits rather than keeping old values.
    #[test]
    fn limits_retry_after_temporary_failure_and_clear_stale_limits_on_refresh_failure() {
        let mode = Arc::new(std::sync::atomic::AtomicU8::new(0)); // 0=500, 1=55/85, 2=500, 3=60/90
        let m = Arc::clone(&mode);
        let mock = Mock::start("127.0.0.1:0", move |path| match path {
            "/data.json" => match m.load(std::sync::atomic::Ordering::SeqCst) {
                0 | 2 => Reply::Json(500, "{}".into()),
                1 => Reply::Json(200, dimm_tree(55.0, 85.0)),
                _ => Reply::Json(200, dimm_tree(60.0, 90.0)),
            },
            p if p.starts_with("/Sensor?action=Get&id=/memory/dimm/1/temperature/0") => {
                Reply::Json(200, r#"{"value": 58.0}"#.into())
            }
            _ => Reply::Json(404, "{}".into()),
        })
        .unwrap();
        let svc = DataService::start_with(Timing { watch_ttl: Duration::from_secs(5), ..fast() }, None);
        let targets = [DataTarget {
            url: mock.url("/Sensor?action=Get&id=/memory/dimm/1/temperature/0"),
            pointer: "/value".into(),
            interval_ms: Some(50),
            source: Some("lhm".into()),
        }];

        // First /data.json fails with 500 -> value ok, limits None
        let start = Instant::now();
        while mock.hits("/data.json") < 1 && start.elapsed() < Duration::from_secs(3) {
            svc.values(&targets);
            thread::sleep(Duration::from_millis(20));
        }
        assert!(mock.hits("/data.json") >= 1);
        assert_eq!(svc.values(&targets)[0].limits, None);

        // Server recovers -> backoff retry loads [55, 85]
        mode.store(1, std::sync::atomic::Ordering::SeqCst);
        let start = Instant::now();
        let mut last = svc.values(&targets);
        while last[0].limits != Some([55.0, 85.0]) && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(20));
            last = svc.values(&targets);
        }
        assert_eq!(last[0].limits, Some([55.0, 85.0]));

        // Simulate disconnect invalidation while /data.json fails -> stale [55, 85] must clear
        mode.store(2, std::sync::atomic::Ordering::SeqCst);
        let before_fail = mock.hits("/data.json");
        let now = Instant::now();
        for c in lock(&svc.shared.state).limits.values_mut() {
            c.invalidate(now);
        }
        svc.shared.wake.notify_one();
        let start = Instant::now();
        while mock.hits("/data.json") <= before_fail && start.elapsed() < Duration::from_secs(3) {
            svc.values(&targets);
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(svc.values(&targets)[0].limits, None);

        // Recover with new limits [60, 90] -> retry loads updated limits
        mode.store(3, std::sync::atomic::Ordering::SeqCst);
        let start = Instant::now();
        let mut last = svc.values(&targets);
        while last[0].limits != Some([60.0, 90.0]) && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(20));
            last = svc.values(&targets);
        }
        assert_eq!(last[0].limits, Some([60.0, 90.0]));
    }

    // C-01 (iii) & (iv): in-flight limit fetch from an older generation is ignored when
    // set_credentials invalidates the cache mid-flight, and 401 value errors skip /data.json.
    #[test]
    fn in_flight_limit_fetch_discards_stale_result_after_set_credentials() {
        let dir = test_dir("limits_race");
        let saw_first_list = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let release_first_list = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw = Arc::clone(&saw_first_list);
        let rel = Arc::clone(&release_first_list);
        let authed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let auth_flag = Arc::clone(&authed);
        let mock = Mock::start("127.0.0.1:0", move |path| match path {
            "/data.json" => {
                if !saw.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    // First fetch blocks until set_credentials runs, then returns stale 55/85
                    let wait_start = Instant::now();
                    while !rel.load(std::sync::atomic::Ordering::SeqCst) && wait_start.elapsed() < Duration::from_secs(3) {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Reply::Json(200, dimm_tree(55.0, 85.0))
                } else {
                    auth_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    Reply::Json(200, dimm_tree(60.0, 90.0))
                }
            }
            p if p.starts_with("/Sensor?action=Get&id=/memory/dimm/1/temperature/0") => {
                Reply::Json(200, r#"{"value": 58.0}"#.into())
            }
            _ => Reply::Json(404, "{}".into()),
        })
        .unwrap();
        let svc = DataService::start_with(Timing { watch_ttl: Duration::from_secs(5), ..fast() }, Some(dir.clone()));
        let targets = [DataTarget {
            url: mock.url("/Sensor?action=Get&id=/memory/dimm/1/temperature/0"),
            pointer: "/value".into(),
            interval_ms: Some(50),
            source: Some("lhm".into()),
        }];

        // Wait until first /data.json request is in-flight
        let start = Instant::now();
        while !saw_first_list.load(std::sync::atomic::Ordering::SeqCst) && start.elapsed() < Duration::from_secs(3) {
            svc.values(&targets);
            thread::sleep(Duration::from_millis(15));
        }
        assert!(saw_first_list.load(std::sync::atomic::Ordering::SeqCst));

        // Invalidate mid-flight via set_credentials, then release the old in-flight response
        svc.set_credentials(mock.port, "u", "p").unwrap();
        release_first_list.store(true, std::sync::atomic::Ordering::SeqCst);

        // Fresh generation must run and land [60, 90], never stuck on the stale [55, 85]
        let start = Instant::now();
        let mut last = svc.values(&targets);
        while last[0].limits != Some([60.0, 90.0]) && start.elapsed() < Duration::from_secs(4) {
            thread::sleep(Duration::from_millis(20));
            last = svc.values(&targets);
        }
        assert_eq!(last[0].limits, Some([60.0, 90.0]));
        assert!(authed.load(std::sync::atomic::Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // C-01 (iv): while the server refuses with 401, /data.json is not fetched until auth succeeds.
    #[test]
    fn limits_wait_while_server_returns_auth_required() {
        let mock = Mock::start("127.0.0.1:0", |_| Reply::Json(401, "{}".into())).unwrap();
        let svc = DataService::start_with(fast(), None);
        let targets = [DataTarget {
            url: mock.url("/Sensor?action=Get&id=/memory/dimm/1/temperature/0"),
            pointer: "/value".into(),
            interval_ms: Some(50),
            source: Some("lhm".into()),
        }];
        let out = settle(&svc, &targets, Duration::from_secs(2));
        assert_eq!(out[0].status, Status::Auth);
        thread::sleep(Duration::from_millis(150));
        assert_eq!(mock.hits("/data.json"), 0);
    }

    // C-05: Fahrenheit limits (°F) and nodes with an empty HardwareId are never extracted or applied.
    #[test]
    fn fahrenheit_limits_and_empty_hardware_id_are_ignored() {
        let lhm = source_by_id("lhm").unwrap();
        let base = LocalUrl::parse("http://127.0.0.1:8085").unwrap();
        let sensor = |id: u32, text: &str, sid: &str, value: &str| {
            serde_json::json!({
                "id": id, "Text": text, "SensorId": sid, "Type": "Temperature", "Value": value, "Children": []
            })
        };
        let tree = serde_json::json!({
            "id": 0, "Text": "Sensor", "Children": [{
                "id": 1, "Text": "TEST-PC", "Children": [
                    {
                        "id": 2, "Text": "DIMM F", "HardwareId": "/memory/dimm/f",
                        "Children": [{ "id": 3, "Text": "Temperatures", "Children": [
                            sensor(4, "Thermal Sensor", "/memory/dimm/f/temperature/0", "110.0 °F"),
                            sensor(5, "Thermal Sensor High Limit", "/memory/dimm/f/temperature/1", "131.0 °F"),
                            sensor(6, "Thermal Sensor Critical High Limit", "/memory/dimm/f/temperature/2", "185.0 °F"),
                        ]}]
                    },
                    {
                        // Missing / empty HardwareId must not pool unrelated sensors together
                        "id": 7, "Text": "Loose Node", "HardwareId": "",
                        "Children": [{ "id": 8, "Text": "Temperatures", "Children": [
                            sensor(9, "Thermal Sensor", "/loose/temperature/0", "50.0 °C"),
                            sensor(10, "Thermal Sensor High Limit", "/loose/temperature/1", "55.0 °C"),
                            sensor(11, "Thermal Sensor Critical High Limit", "/loose/temperature/2", "85.0 °C"),
                        ]}]
                    }
                ]
            }]
        });
        let items = list_items(lhm, lhm.list.as_ref().unwrap(), &base, &tree);
        assert_eq!(items.iter().find(|i| i.id == "/memory/dimm/f/temperature/0").unwrap().limits, None);
        assert_eq!(items.iter().find(|i| i.id == "/loose/temperature/0").unwrap().limits, None);
    }

    // NVMe drives report limits as "Warning Temperature" / "Critical Temperature" (LHM 0.9.6),
    // shaped like the live dump of a Samsung T7 (51/55 °C) and a WD SN850X (89/93 °C).
    #[test]
    fn nvme_warning_and_critical_temperature_apply_as_limits() {
        let lhm = source_by_id("lhm").unwrap();
        let base = LocalUrl::parse("http://127.0.0.1:8085").unwrap();
        let sensor = |id: u32, text: &str, sid: &str, value: &str| {
            serde_json::json!({
                "id": id, "Text": text, "SensorId": sid, "Type": "Temperature", "Value": value, "Children": []
            })
        };
        let tree = serde_json::json!({
            "id": 0, "Text": "Sensor", "Children": [{
                "id": 1, "Text": "TEST-PC", "Children": [
                    {
                        "id": 2, "Text": "Samsung Portable SSD T7", "HardwareId": "/nvme/5",
                        "Children": [{ "id": 3, "Text": "Temperatures", "Children": [
                            sensor(4, "Composite Temperature", "/nvme/5/temperature/0", "54.0 °C"),
                            sensor(5, "Warning Temperature", "/nvme/5/temperature/10", "51.0 °C"),
                            sensor(6, "Critical Temperature", "/nvme/5/temperature/11", "55.0 °C"),
                        ]}]
                    },
                    {
                        "id": 7, "Text": "WD_BLACK SN850X 2000GB", "HardwareId": "/nvme/3",
                        "Children": [{ "id": 8, "Text": "Temperatures", "Children": [
                            sensor(9, "Composite Temperature", "/nvme/3/temperature/0", "48.0 °C"),
                            sensor(10, "Temperature #1", "/nvme/3/temperature/1", "43.9 °C"),
                            sensor(11, "Warning Temperature", "/nvme/3/temperature/10", "89.0 °C"),
                            sensor(12, "Critical Temperature", "/nvme/3/temperature/11", "93.0 °C"),
                        ]}]
                    },
                    {
                        // Warning only -> ignored
                        "id": 13, "Text": "NVMe W", "HardwareId": "/nvme/6",
                        "Children": [{ "id": 14, "Text": "Temperatures", "Children": [
                            sensor(15, "Composite Temperature", "/nvme/6/temperature/0", "40.0 °C"),
                            sensor(16, "Warning Temperature", "/nvme/6/temperature/10", "80.0 °C"),
                        ]}]
                    },
                    {
                        // Inverted (warn >= crit) and °F -> ignored
                        "id": 17, "Text": "NVMe X", "HardwareId": "/nvme/7",
                        "Children": [{ "id": 18, "Text": "Temperatures", "Children": [
                            sensor(19, "Composite Temperature", "/nvme/7/temperature/0", "40.0 °C"),
                            sensor(20, "Warning Temperature", "/nvme/7/temperature/10", "90.0 °C"),
                            sensor(21, "Critical Temperature", "/nvme/7/temperature/11", "85.0 °C"),
                        ]}]
                    },
                    {
                        "id": 22, "Text": "NVMe F", "HardwareId": "/nvme/8",
                        "Children": [{ "id": 23, "Text": "Temperatures", "Children": [
                            sensor(24, "Composite Temperature", "/nvme/8/temperature/0", "110.0 °F"),
                            sensor(25, "Warning Temperature", "/nvme/8/temperature/10", "185.0 °F"),
                            sensor(26, "Critical Temperature", "/nvme/8/temperature/11", "190.0 °F"),
                        ]}]
                    }
                ]
            }]
        });
        let items = list_items(lhm, lhm.list.as_ref().unwrap(), &base, &tree);
        let lim = |sid: &str| items.iter().find(|i| i.id == sid).unwrap().limits;
        assert_eq!(lim("/nvme/5/temperature/0"), Some([51.0, 55.0]));
        assert_eq!(lim("/nvme/3/temperature/0"), Some([89.0, 93.0]));
        assert_eq!(lim("/nvme/3/temperature/1"), Some([89.0, 93.0]));
        // The limit sensors themselves get no limits
        assert_eq!(lim("/nvme/5/temperature/10"), None);
        assert_eq!(lim("/nvme/5/temperature/11"), None);
        assert_eq!(lim("/nvme/6/temperature/0"), None);
        assert_eq!(lim("/nvme/7/temperature/0"), None);
        assert_eq!(lim("/nvme/8/temperature/0"), None);
    }

    // A node with both shapes uses High Limit / Critical High Limit; the NVMe shape is the
    // fallback when the High Limit pair is incomplete.
    #[test]
    fn high_limit_pair_wins_over_warning_critical_on_the_same_node() {
        let lhm = source_by_id("lhm").unwrap();
        let base = LocalUrl::parse("http://127.0.0.1:8085").unwrap();
        let sensor = |id: u32, text: &str, sid: &str, value: &str| {
            serde_json::json!({
                "id": id, "Text": text, "SensorId": sid, "Type": "Temperature", "Value": value, "Children": []
            })
        };
        let tree = serde_json::json!({
            "id": 0, "Text": "Sensor", "Children": [{
                "id": 1, "Text": "TEST-PC", "Children": [
                    {
                        "id": 2, "Text": "Both", "HardwareId": "/both/0",
                        "Children": [{ "id": 3, "Text": "Temperatures", "Children": [
                            sensor(4, "Warning Temperature", "/both/0/temperature/10", "80.0 °C"),
                            sensor(5, "Critical Temperature", "/both/0/temperature/11", "84.0 °C"),
                            sensor(6, "Temperature", "/both/0/temperature/0", "50.0 °C"),
                            sensor(7, "Thermal Sensor High Limit", "/both/0/temperature/1", "55.0 °C"),
                            sensor(8, "Thermal Sensor Critical High Limit", "/both/0/temperature/2", "85.0 °C"),
                        ]}]
                    },
                    {
                        "id": 9, "Text": "Half", "HardwareId": "/half/0",
                        "Children": [{ "id": 10, "Text": "Temperatures", "Children": [
                            sensor(11, "Temperature", "/half/0/temperature/0", "50.0 °C"),
                            sensor(12, "Thermal Sensor High Limit", "/half/0/temperature/1", "55.0 °C"),
                            sensor(13, "Warning Temperature", "/half/0/temperature/10", "80.0 °C"),
                            sensor(14, "Critical Temperature", "/half/0/temperature/11", "84.0 °C"),
                        ]}]
                    }
                ]
            }]
        });
        let items = list_items(lhm, lhm.list.as_ref().unwrap(), &base, &tree);
        let lim = |sid: &str| items.iter().find(|i| i.id == sid).unwrap().limits;
        assert_eq!(lim("/both/0/temperature/0"), Some([55.0, 85.0]));
        assert_eq!(lim("/half/0/temperature/0"), Some([80.0, 84.0]));
    }

    // C-08: probe_source cache survives worker sweeps when no active tile watches that origin.
    #[test]
    fn probe_source_limits_survive_worker_ticks_without_watched_tiles() {
        let mock = Mock::start("127.0.0.1:0", move |path| match path {
            "/data.json" => Reply::Json(200, dimm_tree(55.0, 85.0)),
            p if p.starts_with("/Sensor?action=Get&id=/memory/dimm/1/temperature/0") => {
                Reply::Json(200, r#"{"value": 58.0}"#.into())
            }
            _ => Reply::Json(404, "{}".into()),
        })
        .unwrap();
        let svc = DataService::start_with(fast(), None);
        let probe = svc.probe_source("lhm", &format!("http://127.0.0.1:{}", mock.port));
        assert_eq!(probe.status, Status::Ok);
        // Wake worker with an unrelated sweep so retain() runs while no tile watches mock.port
        svc.shared.wake.notify_one();
        thread::sleep(Duration::from_millis(120));
        let v = svc.test_url(&mock.url("/Sensor?action=Get&id=/memory/dimm/1/temperature/0"), "/value", Some("lhm"));
        assert_eq!(v.status, Status::Ok);
        assert_eq!(v.limits, Some([55.0, 85.0]));
        assert_eq!(mock.hits("/data.json"), 1);
    }

    // C-07: limits refresh after limits_ttl even when no disconnect occurred.
    #[test]
    fn limits_refresh_after_ttl_without_disconnect() {
        let phase = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let ph = Arc::clone(&phase);
        let mock = Mock::start("127.0.0.1:0", move |path| match path {
            "/data.json" => {
                if ph.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                    Reply::Json(200, dimm_tree(55.0, 85.0))
                } else {
                    Reply::Json(200, dimm_tree(60.0, 90.0))
                }
            }
            p if p.starts_with("/Sensor?action=Get&id=/memory/dimm/1/temperature/0") => {
                Reply::Json(200, r#"{"value": 58.0}"#.into())
            }
            _ => Reply::Json(404, "{}".into()),
        })
        .unwrap();
        let svc = DataService::start_with(
            Timing { limits_ttl: Duration::from_millis(180), watch_ttl: Duration::from_secs(5), ..fast() },
            None,
        );
        let targets = [DataTarget {
            url: mock.url("/Sensor?action=Get&id=/memory/dimm/1/temperature/0"),
            pointer: "/value".into(),
            interval_ms: Some(50),
            source: Some("lhm".into()),
        }];
        let start = Instant::now();
        let mut last = svc.values(&targets);
        while last[0].limits != Some([55.0, 85.0]) && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(20));
            last = svc.values(&targets);
        }
        assert_eq!(last[0].limits, Some([55.0, 85.0]));
        phase.store(1, std::sync::atomic::Ordering::SeqCst);
        let start = Instant::now();
        while last[0].limits != Some([60.0, 90.0]) && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(20));
            last = svc.values(&targets);
        }
        assert_eq!(last[0].limits, Some([60.0, 90.0]));
    }
}
