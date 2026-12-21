// @file stock.rs
// @brief Stock quote tiles: stock, index, KOSPI 200 futures and exchange-rate quotes from Naver
//        Finance's unofficial APIs, Nasdaq 100 futures and WTI from Yahoo Finance's public chart
//        API, Bitcoin and Ether from Upbit's public API, symbol search, the quote cache and the
//        background worker that fetches each visible symbol once.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::net::{self, NetError};

// Unofficial endpoints behind finance.naver.com; they may change or stop without notice, which
// is why a body that no longer parses is reported as its own error kind.
const QUOTE_HOST: &str = "polling.finance.naver.com";
// Exchange rates are not on the polling host.
const MARKET_INDEX_HOST: &str = "api.stock.naver.com";
const SEARCH_HOST: &str = "ac.stock.naver.com";
// Upbit's public quotation API (no key; 10 requests per second per IP for the ticker group).
const UPBIT_HOST: &str = "api.upbit.com";
// Yahoo Finance's public chart API (no key), for the CME Group futures Naver stopped serving
// without a login (2026-12: NQcv1 answered empty datas, CLcv1 masked its change as "-").
const YAHOO_HOST: &str = "query1.finance.yahoo.com";
// Yahoo's chart meta carries no delay field. CME futures on Yahoo are taken as 10-minute delayed
// quotes, as Naver's were [unverified: the market was closed when this was written].
const YAHOO_DELAY_MINUTES: u32 = 10;
const HTTPS_PORT: u16 = 443;
const SEARCH_MAX_CHARS: usize = 50;

const OPEN_INTERVAL: Duration = Duration::from_secs(10);
// Yahoo's quotes are delayed and a weekday 1-minute chart body runs to about 50 KB, so its symbols
// are polled once a minute, which is also the chart's bar size.
const YAHOO_OPEN_INTERVAL: Duration = Duration::from_secs(60);
const CLOSED_INTERVAL: Duration = Duration::from_secs(30 * 60);
const GLOBAL_BACKOFF_CAP: Duration = Duration::from_secs(10 * 60);
const NOT_FOUND_BACKOFF_CAP: Duration = Duration::from_secs(30 * 60);
// Spacing between consecutive requests of one round.
const REQUEST_GAP: Duration = Duration::from_millis(150);
// The UI polls every 2.5 s while visible; a symbol no longer asked for stops being fetched.
const WATCH_TTL: Duration = Duration::from_secs(20);
const FORGET_AFTER: Duration = Duration::from_secs(30 * 60);
// How long an extended-session price may stay after its block went missing (keep_extended).
const KEEP_EXTENDED_FOR_MICROS: i64 = 12 * 3600 * 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Market {
    Krx,
    Nas,
    Nys,
    Ams,
    // Korean index (KOSPI, KOSDAQ)
    Kidx,
    // KOSPI 200 futures, nearest month
    Kfut,
    // US index (NASDAQ Composite, S&P 500, Dow Jones)
    Uidx,
    // Won exchange rate as posted by Hana Bank
    Fx,
    // US index futures, nearest contract (Nasdaq 100 futures)
    Ufut,
    // Energy futures, nearest contract (WTI crude oil)
    Energy,
    // Crypto against the won on Upbit (Bitcoin, Ether)
    Crypto,
}

impl Market {
    fn parse(code: &str) -> Option<Market> {
        match code.trim().to_ascii_lowercase().as_str() {
            "krx" => Some(Market::Krx),
            "nas" => Some(Market::Nas),
            "nys" => Some(Market::Nys),
            "ams" => Some(Market::Ams),
            "kidx" => Some(Market::Kidx),
            "kfut" => Some(Market::Kfut),
            "uidx" => Some(Market::Uidx),
            "fx" => Some(Market::Fx),
            "ufut" => Some(Market::Ufut),
            "energy" => Some(Market::Energy),
            "crypto" => Some(Market::Crypto),
            _ => None,
        }
    }

    fn code(self) -> &'static str {
        match self {
            Market::Krx => "krx",
            Market::Nas => "nas",
            Market::Nys => "nys",
            Market::Ams => "ams",
            Market::Kidx => "kidx",
            Market::Kfut => "kfut",
            Market::Uidx => "uidx",
            Market::Fx => "fx",
            Market::Ufut => "ufut",
            Market::Energy => "energy",
            Market::Crypto => "crypto",
        }
    }

    // CME Group futures, quoted from Yahoo Finance; search still finds them through Naver.
    fn from_yahoo(self) -> bool {
        matches!(self, Market::Ufut | Market::Energy)
    }
}

// Index, futures, exchange-rate, oil and crypto symbols a tile can show, each checked against a
// live response. Nasdaq 100 futures and WTI come from Yahoo as delayed quotes; the tile says so.
const FIXED_SYMBOLS: &[(Market, &str)] = &[
    (Market::Kidx, "KOSPI"),
    (Market::Kidx, "KOSDAQ"),
    (Market::Kfut, "FUT"),
    (Market::Uidx, "IXIC"),
    (Market::Uidx, "INX"),
    (Market::Uidx, "DJI"),
    (Market::Fx, "USDKRW"),
    (Market::Fx, "JPYKRW"),
    (Market::Ufut, "NQ"),
    (Market::Energy, "CL"),
    (Market::Crypto, "BTC"),
    (Market::Crypto, "ETH"),
];

/// Tile setting as stored in the config; validated here, not in the config.
#[derive(Debug, Clone, Deserialize)]
pub struct StockTarget {
    pub market: String,
    pub symbol: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Ticker {
    market: Market,
    symbol: String,
}

impl Ticker {
    fn parse(market: &str, symbol: &str) -> Option<Ticker> {
        let market = Market::parse(market)?;
        let symbol = symbol.trim().to_ascii_uppercase();
        let valid = match market {
            // 6-character code; newer listings mix in letters.
            Market::Krx => symbol.len() == 6 && symbol.chars().all(|c| c.is_ascii_alphanumeric()),
            Market::Nas | Market::Nys | Market::Ams => {
                (1..=12).contains(&symbol.len())
                    && symbol.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            }
            Market::Kidx | Market::Kfut | Market::Uidx | Market::Fx | Market::Ufut | Market::Energy | Market::Crypto => {
                FIXED_SYMBOLS.contains(&(market, symbol.as_str()))
            }
        };
        valid.then_some(Ticker { market, symbol })
    }

    // Naver keys US stocks and indices by Reuters code: NASDAQ tickers carry ".O", NYSE and
    // NYSE American tickers are used as they are, US indices start with a dot. Futures keep their
    // Naver code here because the symbol search still matches its hits against it.
    fn reuters_code(&self) -> String {
        match self.market {
            Market::Nas => format!("{}.O", self.symbol),
            Market::Uidx => format!(".{}", self.symbol),
            Market::Fx => format!("FX_{}", self.symbol),
            // Continuous nearest contract: NQcv1, CLcv1.
            Market::Ufut | Market::Energy => format!("{}cv1", self.symbol),
            Market::Crypto => format!("KRW-{}", self.symbol),
            Market::Krx | Market::Nys | Market::Ams | Market::Kidx | Market::Kfut => self.symbol.clone(),
        }
    }

    fn url(&self) -> (&'static str, String) {
        let code = self.reuters_code();
        match self.market {
            Market::Krx => (QUOTE_HOST, format!("/api/realtime/domestic/stock/{code}")),
            Market::Nas | Market::Nys | Market::Ams => (QUOTE_HOST, format!("/api/realtime/worldstock/stock/{code}")),
            // KOSPI 200 futures sits under the domestic index path.
            Market::Kidx | Market::Kfut => (QUOTE_HOST, format!("/api/realtime/domestic/index/{code}")),
            Market::Uidx => (QUOTE_HOST, format!("/api/realtime/worldstock/index/{code}")),
            Market::Fx => (MARKET_INDEX_HOST, format!("/marketindex/exchange/{code}")),
            // Yahoo's continuous front-month contract of a CME Group future: NQ=F, CL=F.
            Market::Ufut | Market::Energy => (
                YAHOO_HOST,
                format!("/v8/finance/chart/{}?interval=1m&range=1d", percent_encode(&format!("{}=F", self.symbol))),
            ),
            // Crypto tickers are fetched together; see fetch_crypto.
            Market::Crypto => (UPBIT_HOST, format!("/v1/ticker?markets={code}")),
        }
    }
}

/// Key of one symbol in the quote map; the UI builds the same key from its tile settings.
pub fn cache_key(market: &str, symbol: &str) -> String {
    format!("{}:{}", market.trim().to_ascii_lowercase(), symbol.trim().to_ascii_uppercase())
}

/// Validates a stock tile's market and symbol using the exact same rules as the poller.
pub fn is_valid_target(market: &str, symbol: &str) -> bool {
    Ticker::parse(market, symbol).is_some()
}

/// Supported market codes for stock quote tiles.
pub fn supported_markets() -> &'static [&'static str] {
    &["krx", "nas", "nys", "ams", "kidx", "kfut", "uidx", "fx", "ufut", "energy", "crypto"]
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub name: String,
    pub price: f64,
    /// Signed change against the previous close.
    pub change: f64,
    pub change_pct: f64,
    pub decimals: u8,
    pub currency: String,
    /// Minutes the source delays the quote by (0 = realtime as far as the source says).
    pub delay_minutes: u32,
    /// NXT session the price comes from; None for the regular (KRX) price.
    pub session: Option<Session>,
    /// Unix milliseconds of the successful fetch.
    pub fetched_at: u64,
    /// Unix microseconds of the trade the price comes from (localTradedAt of the block for an
    /// extended-session price, of the top level otherwise), when the source gives it.
    #[serde(skip)]
    pub traded_at: Option<i64>,
    /// The response carried no extended-session block at all (null or absent).
    #[serde(skip)]
    pub block_missing: bool,
    /// Top-level marketStatus was OPEN (the regular session, or the KRX break during the NXT
    /// after-market).
    #[serde(skip)]
    pub regular_open: bool,
    /// Top-level marketStatus was CLOSE: the trading day is over, and the top-level time is the
    /// session end (20:00 KST, 16:00 ET in live responses), not the time of the response.
    #[serde(skip)]
    pub regular_closed: bool,
}

/// Session outside the regular one that the price comes from: NXT (Nextrade) pre-market
/// (08:00-08:50; its last price stays until the KRX session opens) and after-market (15:30-20:00)
/// of a Korean stock, or the overnight (21:00-04:00 ET, daytime in Korea), pre-market
/// (04:00-09:30 ET) and after-market (16:00-20:00 ET) of a US stock. Extended is a session
/// value Naver may add later (Nasdaq's 23-hour trading, say): its price is still shown, with a
/// neutral label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Session {
    Overnight,
    Pre,
    After,
    Extended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    NotFound,
    Network,
    Api,
    Format,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StockError {
    pub kind: ErrorKind,
    pub message: Option<String>,
}

/// What a tile shows: the last good quote, kept across later failures, and the latest error.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TileState {
    pub quote: Option<Quote>,
    pub error: Option<StockError>,
}

#[derive(Debug, Clone, PartialEq)]
enum Failure {
    NotFound,
    // HTTP error status from the quote server.
    Api(String),
    // The body no longer has the expected shape: the unofficial API changed.
    Format(String),
    Network(String),
}

impl Failure {
    fn to_error(&self) -> StockError {
        let (kind, message) = match self {
            Failure::NotFound => (ErrorKind::NotFound, None),
            Failure::Api(m) => (ErrorKind::Api, Some(m.clone())),
            Failure::Format(m) => (ErrorKind::Format, Some(m.clone())),
            Failure::Network(m) => (ErrorKind::Network, Some(m.clone())),
        };
        StockError { kind, message }
    }
}

// ---------------------------------------------------------------------------
// Response parsing (pure, unit tested with bodies captured from the live API)
// ---------------------------------------------------------------------------

fn num(obj: &Value, key: &str) -> Option<f64> {
    match obj.get(key)? {
        Value::String(s) => s.trim().replace(',', "").parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

// The first of `keys` that holds a number; the `...Raw` fields come without thousands separators.
fn first_num(obj: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| num(obj, k))
}

// Sign codes: 1 upper limit, 2 up, 3 unchanged, 4 lower limit, 5 down. The direction comes from
// the code so it holds whether or not the amount itself carries a minus sign.
fn signed(code: Option<&str>, value: f64) -> f64 {
    match code.map(str::trim) {
        Some("1") | Some("2") => value.abs(),
        Some("4") | Some("5") => -value.abs(),
        Some("3") => 0.0,
        _ => value,
    }
}

#[derive(Debug, Clone, PartialEq)]
struct RawQuote {
    name: String,
    price: f64,
    change: f64,
    change_pct: f64,
    currency: String,
    delay_minutes: u32,
    session: Option<Session>,
}

fn delay_of(obj: &Value, pointer: &str) -> u32 {
    obj.pointer(pointer).and_then(Value::as_u64).map_or(0, |m| m.min(24 * 60) as u32)
}

// An empty `datas` list is how an unknown symbol shows up; anything else missing means the
// response format changed.
fn parse_quote(body: &Value) -> Result<RawQuote, Failure> {
    let datas = body
        .get("datas")
        .and_then(Value::as_array)
        .ok_or_else(|| Failure::Format("missing datas".into()))?;
    let Some(d) = datas.first() else {
        return Err(Failure::NotFound);
    };
    let field = |what: &str| Failure::Format(format!("missing {what}"));
    // Stocks and Korean indices carry stockName, US indices indexName, futures futuresName.
    let name = ["stockName", "indexName", "futuresName"]
        .iter()
        .find_map(|k| d.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
        .ok_or_else(|| field("stockName"))?;
    let price = first_num(d, &["closePriceRaw", "closePrice"])
        .filter(|p| *p > 0.0)
        .ok_or_else(|| field("closePrice"))?;
    let change = first_num(d, &["compareToPreviousClosePriceRaw", "compareToPreviousClosePrice"])
        .ok_or_else(|| field("compareToPreviousClosePrice"))?;
    let change_pct = first_num(d, &["fluctuationsRatioRaw", "fluctuationsRatio"])
        .ok_or_else(|| field("fluctuationsRatio"))?;
    let sign = d.pointer("/compareToPreviousPrice/code").and_then(Value::as_str);
    let currency = d
        .pointer("/currencyType/code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok(RawQuote {
        name: name.to_string(),
        price,
        change: signed(sign, change),
        change_pct: signed(sign, change_pct),
        currency,
        // KOSPI 200 futures carries the KOSPI venue's block here (0); NQcv1 says 10.
        delay_minutes: delay_of(d, "/stockExchangeType/delayTime"),
        session: None,
    })
}

// Korean stocks traded on NXT carry its pre- and after-market trades in `overMarketPriceInfo`
// while the top-level fields keep the KRX price (before 09:00 Naver's base price). While that
// session is open its last trade replaces the KRX price, with Naver's change and rate as they are;
// the block has its own sign code and no `...Raw` fields. ETFs and stocks not traded on NXT
// carry the block as null, and a block that is closed or does not parse leaves the KRX price.
// Live 2026-12-07: PRE_MARKET / OPEN from 08:00 and still at 09:00:13 with the 08:50 price after
// the KRX session had opened (top-level marketStatus OPEN), then REGULAR_MARKET / OPEN with the
// NXT main-market price from 09:02. After the KRX close (live 15:41) marketStatus stayed OPEN
// (marketStatusDetailType "break") while the block said AFTER_MARKET / OPEN with the NXT trades.
// So marketStatus alone cannot tell a stale block from a live one; with the times it can: an open
// block is dropped only while marketStatus is OPEN and its localTradedAt is older than the
// top-level one (09:00:13 had 08:50:00 against 09:00:26). Before the KRX open the top-level time
// follows the response, so from 08:50 to 09:00 the block's frozen 08:50 price stays (live 08:52).
// The domestic block's time also follows the response while its session trades.
// Without both times the fallback is marketStatus: an after-market block is taken whatever it
// says, any other block only while it is not OPEN. REGULAR_MARKET (the NXT main market) is never
// taken; a session value this code does not know is taken as Extended under the same rules, and a
// marketStatus other than OPEN counts as not open, so neither drops the quote. The times carry
// their UTC offset, so comparing them holds across midnight and across ET and KST dates.
// US stocks carry the same block: live 2026-12-07 13:00-13:25 KST, OVERNIGHT / OPEN with realtime
// trades (delayTime 0) while marketStatus was CLOSE and the top level held Friday's close; the
// change is against that close. Their pre- and after-market are assumed to differ only in
// tradingSessionType, as in Naver's web front end; the polling host leaves out the `...Raw`
// fields the stock/basic host adds.
fn traded_at(v: &Value) -> Option<i64> {
    v.get("localTradedAt").and_then(Value::as_str).and_then(iso_micros)
}

fn apply_over_market(body: &Value, raw: RawQuote) -> RawQuote {
    let top = body.pointer("/datas/0").filter(|d| d.is_object());
    let regular_open = top.and_then(|d| d.get("marketStatus")).and_then(Value::as_str) == Some("OPEN");
    let top_at = top.and_then(traded_at);
    let over = |o: &Value| -> Option<RawQuote> {
        if o.get("overMarketStatus")?.as_str()? != "OPEN" {
            return None;
        }
        let session = match o.get("tradingSessionType")?.as_str()?.trim() {
            "OVERNIGHT" => Session::Overnight,
            "PRE_MARKET" => Session::Pre,
            "AFTER_MARKET" => Session::After,
            "REGULAR_MARKET" | "" => return None,
            _ => Session::Extended,
        };
        let current = match (top_at, traded_at(o)) {
            (Some(top), Some(at)) => !regular_open || at >= top,
            _ => session == Session::After || !regular_open,
        };
        if !current {
            return None;
        }
        let sign = o.pointer("/compareToPreviousPrice/code").and_then(Value::as_str);
        Some(RawQuote {
            price: first_num(o, &["overPriceRaw", "overPrice"]).filter(|p| *p > 0.0)?,
            change: signed(sign, first_num(o, &["compareToPreviousClosePriceRaw", "compareToPreviousClosePrice"])?),
            change_pct: signed(sign, first_num(o, &["fluctuationsRatioRaw", "fluctuationsRatio"])?),
            session: Some(session),
            ..raw.clone()
        })
    };
    body.pointer("/datas/0/overMarketPriceInfo").and_then(over).unwrap_or(raw)
}

// Unix microseconds of an ISO 8601 time with a UTC offset, as Naver writes localTradedAt
// ("2026-12-07T15:41:46.733459+09:00", "2026-12-06T23:25:04-05:00"); None for any other form.
fn iso_micros(text: &str) -> Option<i64> {
    let (date, rest) = text.trim().split_once('T')?;
    let mut ymd = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, mo, d) = (ymd.next()??, ymd.next()??, ymd.next()??);
    let (time, offset) = rest.split_at(rest.rfind(['+', '-'])?);
    let (oh, om) = offset[1..].split_once(':')?;
    let offset = (oh.parse::<i64>().ok()? * 3600 + om.parse::<i64>().ok()? * 60) * if offset.starts_with('-') { -1 } else { 1 };
    let (hms, frac) = time.split_once('.').unwrap_or((time, ""));
    let mut parts = hms.splitn(3, ':').map(|p| p.parse::<i64>().ok());
    let (h, mi, sec) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || frac.len() > 9 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let micros = format!("{frac:0<6}")[..6].parse::<i64>().ok()?;
    Some((days_from_civil(y, mo as u32, d as u32) * 86400 + h * 3600 + mi * 60 + sec - offset) * 1_000_000 + micros)
}

// Exchange rates and energy come from the market index API: change without a Raw field, the
// rate wrapped in `exchangeInfo`, energy at the top level. Energy (CLcv1) is quoted from Yahoo now
// that Naver masks its change without a login; its parsing stays for the captured responses.
// For exchange rates `fullName` says "일본 JPY 100" where `name` only says "일본 JPY", so it is
// preferred to keep the 100-yen basis visible; for oil `name` ("WTI") is the short one.
fn parse_market_index(body: &Value, market: Market) -> Result<RawQuote, Failure> {
    let (d, name_keys) = match market {
        Market::Fx => (
            body.get("exchangeInfo")
                .filter(|v| v.is_object())
                .ok_or_else(|| Failure::Format("missing exchangeInfo".into()))?,
            ["fullName", "name"],
        ),
        _ => (body, ["name", "fullName"]),
    };
    let field = |what: &str| Failure::Format(format!("missing {what}"));
    let name = name_keys
        .iter()
        .find_map(|k| d.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
        .ok_or_else(|| field("name"))?;
    let price = first_num(d, &["closePrice", "calcPrice"])
        .filter(|p| *p > 0.0)
        .ok_or_else(|| field("closePrice"))?;
    let change = num(d, "fluctuations").ok_or_else(|| field("fluctuations"))?;
    let change_pct = num(d, "fluctuationsRatio").ok_or_else(|| field("fluctuationsRatio"))?;
    let sign = d.pointer("/fluctuationsType/code").and_then(Value::as_str);
    Ok(RawQuote {
        name: name.to_string(),
        price,
        change: signed(sign, change),
        change_pct: signed(sign, change_pct),
        currency: d.get("unit").and_then(Value::as_str).unwrap_or("").to_string(),
        delay_minutes: delay_of(d, "/delayTime").max(delay_of(d, "/stockExchangeType/delayTime")),
        session: None,
    })
}

// Upbit answers a list of tickers; the daily change is against the previous close at 00:00 UTC
// (09:00 KST). Rates come as fractions (0.015 = 1.5 %). Symbols missing from the list are
// format errors of their own.
fn parse_upbit(body: &Value) -> Result<HashMap<String, Result<RawQuote, Failure>>, Failure> {
    let list = body.as_array().ok_or_else(|| Failure::Format("ticker list expected".into()))?;
    Ok(list
        .iter()
        .filter_map(|t| {
            let symbol = t.get("market")?.as_str()?.strip_prefix("KRW-")?.to_string();
            let field = |what: &str| Failure::Format(format!("missing {what}"));
            let quote = (|| {
                Ok(RawQuote {
                    name: match symbol.as_str() {
                        "BTC" => "비트코인",
                        "ETH" => "이더리움",
                        other => other,
                    }
                    .to_string(),
                    price: num(t, "trade_price").filter(|p| *p > 0.0).ok_or_else(|| field("trade_price"))?,
                    change: num(t, "signed_change_price").ok_or_else(|| field("signed_change_price"))?,
                    change_pct: num(t, "signed_change_rate").ok_or_else(|| field("signed_change_rate"))? * 100.0,
                    currency: "KRW".into(),
                    delay_minutes: 0,
                    session: None,
                })
            })();
            Some((symbol, quote))
        })
        .collect())
}

// Tile names of the Yahoo-quoted futures, as Naver named them (WTI as the preset list does);
// any other symbol takes Yahoo's English short name.
fn yahoo_name(symbol: &str) -> Option<&'static str> {
    match symbol {
        "NQ" => Some("나스닥 100 선물"),
        "CL" => Some("WTI 유가"),
        _ => None,
    }
}

fn round2(v: f64) -> f64 {
    // Adding 0.0 turns a rounded -0.0 into 0.0, so an unchanged price shows no direction.
    (v * 100.0).round() / 100.0 + 0.0
}

// Yahoo's chart API keeps the quote in `chart.result[0].meta`; the 1-minute bars beside it are
// not read (they are empty over the weekend). The change is against `previousClose`, the prior
// session's settlement that Yahoo's own change uses; `chartPreviousClose` is the fallback
// (live 2026-12-20, both 27,668 for NQ=F; interval=1d answers carry only the latter). Outside the
// session regularMarketPrice keeps the last trade. A symbol Yahoo does not know comes back as
// `result: null` with error code "Not Found" (with HTTP 404, see yahoo_net_failure).
fn parse_yahoo(body: &Value, symbol: &str) -> Result<RawQuote, Failure> {
    let format = |what: &str| Failure::Format(format!("Yahoo Finance: {what}"));
    let chart = body.get("chart").filter(|c| c.is_object()).ok_or_else(|| format("missing chart"))?;
    let Some(meta) = chart.pointer("/result/0/meta") else {
        let error = chart.get("error").filter(|e| e.is_object());
        let code = error.and_then(|e| e.get("code")).and_then(Value::as_str).unwrap_or("");
        return match (chart.get("result"), error) {
            (Some(Value::Array(list)), _) if list.is_empty() => Err(Failure::NotFound),
            (_, Some(_)) if code == "Not Found" => Err(Failure::NotFound),
            (_, Some(e)) => Err(Failure::Api(format!(
                "Yahoo Finance: {}",
                e.get("description").and_then(Value::as_str).filter(|d| !d.is_empty()).unwrap_or(code)
            ))),
            _ => Err(format("missing result")),
        };
    };
    let price = num(meta, "regularMarketPrice")
        .filter(|p| *p > 0.0)
        .ok_or_else(|| format("missing regularMarketPrice"))?;
    let previous = first_num(meta, &["previousClose", "chartPreviousClose"])
        .filter(|p| *p > 0.0)
        .ok_or_else(|| format("missing previousClose"))?;
    let name = yahoo_name(symbol)
        .map(str::to_string)
        .or_else(|| meta.get("shortName").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
        .unwrap_or_else(|| symbol.to_string());
    Ok(RawQuote {
        name,
        price,
        change: round2(price - previous),
        change_pct: round2((price - previous) / previous * 100.0),
        // Left empty so to_quote keeps points for index futures and USD/BBL for oil.
        currency: String::new(),
        delay_minutes: YAHOO_DELAY_MINUTES,
        session: None,
    })
}

/// One pick from the symbol search, in the same market + symbol form a tile stores.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchHit {
    pub market: String,
    pub symbol: String,
    pub name: String,
}

// Keeps only hits a tile can show: Korean and US stocks whose Reuters code the quote path can be
// built from, and the fixed index, futures and exchange-rate symbols. Many NYSE Arca ETFs come
// back as "SCHD.K", and the realtime API answers empty for the bare ticker, so those are stored
// by their Reuters code (NYSE and AMEX symbols are used as the code as they are). BRK.B comes back
// as "BRKb", which a stored (uppercased) symbol cannot spell, and is dropped.
fn parse_search(body: &Value) -> Result<Vec<SearchHit>, Failure> {
    let items = body
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| Failure::Format("missing items".into()))?;
    Ok(items
        .iter()
        .filter_map(|it| {
            let s = |k: &str| it.get(k).and_then(Value::as_str).unwrap_or("").trim();
            let (code, reuters) = (s("code"), s("reutersCode"));
            let market = match s("typeCode") {
                "KOSPI" | "KOSDAQ" => Market::Krx,
                "NASDAQ" => Market::Nas,
                "NYSE" => Market::Nys,
                "AMEX" => Market::Ams,
                "INDEX" => Market::Kidx,
                "FUTURES" => Market::Kfut,
                "WORLD_INDEX" => Market::Uidx,
                "WORLD_FUTURES" => Market::Ufut,
                "exchange" => Market::Fx,
                "energy" => Market::Energy,
                _ => return None,
            };
            // Stocks are stored by ticker; fixed symbols are found by their Reuters code.
            let symbol = FIXED_SYMBOLS
                .iter()
                .filter(|(m, _)| *m == market)
                .map(|(_, sym)| *sym)
                .find(|sym| Ticker { market, symbol: sym.to_string() }.reuters_code() == reuters)
                .unwrap_or(code);
            let ticker = [symbol, reuters]
                .into_iter()
                .filter_map(|sym| Ticker::parse(market.code(), sym))
                .find(|t| t.reuters_code() == reuters)?;
            let name = s("name");
            (!name.is_empty()).then(|| SearchHit {
                market: market.code().to_string(),
                symbol: ticker.symbol,
                name: name.to_string(),
            })
        })
        .collect())
}

// Query string encoding of UTF-8 text: unreserved characters as they are, every other byte as %XX.
fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Market sessions (pure functions over unix seconds; no holiday calendar)
// ---------------------------------------------------------------------------

// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn year_of_days(days: i64) -> i64 {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    yoe + era * 400 + if mp >= 10 { 1 } else { 0 }
}

// 0 = Sunday; 1970-01-01 was a Thursday.
fn weekday(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

fn nth_sunday(year: i64, month: u32, n: i64) -> i64 {
    let first = days_from_civil(year, month, 1);
    first + (7 - weekday(first)) % 7 + 7 * (n - 1)
}

// US Eastern offset: daylight time from 02:00 EST on the second Sunday of March to
// 02:00 EDT on the first Sunday of November.
fn us_eastern_offset(utc: i64) -> i64 {
    let year = year_of_days(utc.div_euclid(86400));
    let start = nth_sunday(year, 3, 2) * 86400 + 7 * 3600;
    let end = nth_sunday(year, 11, 1) * 86400 + 6 * 3600;
    if (start..end).contains(&utc) {
        -4 * 3600
    } else {
        -5 * 3600
    }
}

// Regular session plus a short grace period so the closing price is picked up, weekdays only:
// - Korean stocks 08:00-20:00 KST (+10 min): NXT pre-market, the KRX session and NXT
//   after-market; ETFs share the market code and are polled the same way
// - Korean indices 09:00-15:30 KST (+10 min)
// - KOSPI 200 futures 08:45-15:45 KST (+10 min); the night session is not polled as open
// - exchange rate 09:00-02:00 KST next day (+10 min), the onshore won market's hours; Hana
//   Bank's posting rounds themselves were not confirmed
// - US stocks Sunday 21:00 to Friday 20:00 Eastern (+10 min), with a daily break 20:00-21:00:
//   the overnight (21:00-04:00), pre-market (04:00-09:30), regular (09:30-16:00) and
//   after-market (16:00-20:00) sessions, as Naver's marketOperatingTimeInfo gave them on
//   2026-12-07 (stock/basic host only; the polling host the quotes come from does not carry it)
// - US indices 09:30-16:00 Eastern (+10 min)
// - CME Globex futures (Nasdaq 100, WTI) Sunday 17:00 to Friday 16:00 Central (+10 min), with a
//   daily break 16:00-17:00 Central
// - crypto always
// A session past midnight belongs to the weekday it started on.
fn session_open(market: Market, utc: i64) -> bool {
    const KST: i64 = 9 * 3600;
    let (offset, open, close) = match market {
        Market::Crypto => return true,
        Market::Ufut | Market::Energy => return globex_open(utc),
        Market::Nas | Market::Nys | Market::Ams => return us_stock_open(utc),
        Market::Krx => (KST, 8 * 60, 20 * 60 + 10),
        Market::Kidx => (KST, 9 * 60, 15 * 60 + 40),
        Market::Kfut => (KST, 8 * 60 + 45, 15 * 60 + 55),
        Market::Fx => (KST, 9 * 60, 24 * 60 + 2 * 60 + 10),
        Market::Uidx => (us_eastern_offset(utc), 9 * 60 + 30, 16 * 60 + 10),
    };
    let local = utc + offset;
    let day = local.div_euclid(86400);
    let minute = local.rem_euclid(86400) / 60;
    [(day, minute), (day - 1, minute + 24 * 60)]
        .iter()
        .any(|&(d, m)| (1..=5).contains(&weekday(d)) && (open..close).contains(&m))
}

fn globex_open(utc: i64) -> bool {
    // Central time is Eastern minus one hour, with the same DST dates.
    weekly_open(utc + us_eastern_offset(utc) - 3600, 17 * 60, 16 * 60 + 10)
}

fn us_stock_open(utc: i64) -> bool {
    weekly_open(utc + us_eastern_offset(utc), 21 * 60, 20 * 60 + 10)
}

// A week that opens Sunday at `resume` and closes Friday at `pause` (local minutes), with a daily
// break from `pause` to `resume`.
fn weekly_open(local: i64, resume: i64, pause: i64) -> bool {
    let minute = local.rem_euclid(86400) / 60;
    match weekday(local.div_euclid(86400)) {
        0 => minute >= resume,
        1..=4 => !(pause..resume).contains(&minute),
        5 => minute < pause,
        _ => false,
    }
}

// Retry delay after `failures` consecutive failures: 15 s, 30 s, 60 s, ... up to `cap`.
fn backoff(failures: u32, cap: Duration) -> Duration {
    let exp = failures.saturating_sub(1).min(16);
    Duration::from_secs(15u64 << exp).min(cap)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// HTTPS transport (net.rs)
// ---------------------------------------------------------------------------

// The same bounds as the WinHTTP timeouts this module used before net.rs: 5 s each for name
// resolution and connect, 10 s each for sending and receiving.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY_BYTES: usize = 1024 * 1024;

fn http_get(host: &str, path: &str) -> Result<Vec<u8>, NetError> {
    net::get(&net::Get {
        host,
        port: HTTPS_PORT,
        path,
        secure: true,
        use_proxy: true,
        follow_redirects: true,
        // As before net.rs: a proxy that authenticates with the Windows logon keeps working.
        windows_logon: true,
        connect_timeout: CONNECT_TIMEOUT,
        total_timeout: TOTAL_TIMEOUT,
        max_bytes: MAX_BODY_BYTES,
        headers: "",
    })
}

fn net_failure(e: NetError) -> Failure {
    match e {
        NetError::Connect(m) => Failure::Network(m),
        NetError::Timeout => Failure::Network("timeout".into()),
        // As before the split: a broken-off answer from a quote server backs the host off too.
        NetError::Dropped(m) => Failure::Network(m),
        NetError::Status(code) => Failure::Api(format!("HTTP {code}")),
        NetError::TooLarge => Failure::Format("response too large".into()),
    }
}

fn parse_json(body: &[u8]) -> Result<Value, Failure> {
    serde_json::from_slice(body).map_err(|_| Failure::Format("response is not JSON".into()))
}

fn http_get_json(host: &str, path: &str) -> Result<Value, Failure> {
    parse_json(&http_get(host, path).map_err(net_failure)?)
}

// net.rs drops the body of a non-200 answer, so a Yahoo failure is told by its status alone:
// 404 is the unknown-symbol answer (as Naver's empty datas), 429 the rate limit, which backs the
// symbol off like any server error. Every message names Yahoo so the tile's tooltip tells it
// from a Naver failure.
fn yahoo_net_failure(e: NetError) -> Failure {
    match e {
        NetError::Status(404) => Failure::NotFound,
        NetError::Status(429) => Failure::Api("Yahoo Finance: HTTP 429 too many requests".into()),
        e => match net_failure(e) {
            Failure::Api(m) => Failure::Api(format!("Yahoo Finance: {m}")),
            Failure::Format(m) => Failure::Format(format!("Yahoo Finance: {m}")),
            Failure::Network(m) => Failure::Network(format!("Yahoo Finance: {m}")),
            Failure::NotFound => Failure::NotFound,
        },
    }
}

fn to_quote(market: Market, raw: RawQuote) -> Quote {
    // Indices and futures are in points and carry no currency.
    let currency = match market {
        Market::Kidx | Market::Kfut | Market::Uidx | Market::Ufut => String::new(),
        _ if !raw.currency.is_empty() => raw.currency,
        Market::Krx | Market::Fx | Market::Crypto => "KRW".to_string(),
        Market::Energy => "USD/BBL".to_string(),
        Market::Nas | Market::Nys | Market::Ams => "USD".to_string(),
    };
    Quote {
        name: raw.name,
        price: raw.price,
        change: raw.change,
        change_pct: raw.change_pct,
        decimals: if matches!(market, Market::Krx | Market::Crypto) { 0 } else { 2 },
        currency,
        delay_minutes: raw.delay_minutes,
        session: raw.session,
        fetched_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        traded_at: None,
        block_missing: false,
        regular_open: false,
        regular_closed: false,
    }
}

// A Korean or US stock with its extended-session block applied, plus what keep_extended needs:
// the time of the trade shown and whether the block was there at all.
fn stock_quote(market: Market, body: &Value) -> Result<Quote, Failure> {
    let raw = apply_over_market(body, parse_quote(body)?);
    let top = body.pointer("/datas/0");
    let block = top.and_then(|d| d.get("overMarketPriceInfo")).filter(|b| !b.is_null());
    let shown = if raw.session.is_some() { block } else { top };
    let status = top.and_then(|d| d.get("marketStatus")).and_then(Value::as_str);
    Ok(Quote {
        traded_at: shown.and_then(traded_at),
        block_missing: block.is_none(),
        regular_open: status == Some("OPEN"),
        regular_closed: status == Some("CLOSE"),
        ..to_quote(market, raw)
    })
}

// A stock's block can be null between sessions: live 2026-12-07, KO had an overnight block at
// 13:42 KST but none from 04:00 ET pre-market until at least 04:23, and JPM and XOM got theirs
// only with their first pre-market trade. While the block is missing, the extended-session quote
// received last stays as it was (session label and fetch time included) for at most
// KEEP_EXTENDED_FOR after its trade, until the regular session is open (marketStatus OPEN) with a
// newer trade, or an open one gives no time to compare, or until the day is closed (marketStatus
// CLOSE) with a close newer than the kept trade: a pre-market price kept through a gap must not
// outlive that day's close. The times alone cannot decide: before the KRX open the top-level time
// follows the response (see apply_over_market); a closed day's time is its session end. A block that is there
// but closed or stale (apply_over_market) is never overridden. 12 hours spans every gap between
// extended sessions of one trading day (NXT 20:00 to 08:00 is the longest) but no weekend.
fn keep_extended(prev: Option<&Quote>, new: Quote, now_micros: i64) -> Quote {
    let Some(p) = prev.filter(|p| new.block_missing && new.session.is_none() && p.session.is_some()) else {
        return new;
    };
    let Some(p_at) = p.traded_at else {
        return new;
    };
    let regular_newer = (new.regular_open && new.traded_at.is_none_or(|at| at > p_at))
        || (new.regular_closed && new.traded_at.is_some_and(|at| at > p_at));
    if regular_newer || now_micros - p_at > KEEP_EXTENDED_FOR_MICROS {
        new
    } else {
        p.clone()
    }
}

// The only place that knows the quote sources' URLs and fields.
fn fetch_quote(ticker: &Ticker) -> Result<Quote, Failure> {
    let (host, path) = ticker.url();
    if ticker.market.from_yahoo() {
        let body = http_get(host, &path).map_err(yahoo_net_failure)?;
        let body = parse_json(&body).map_err(|_| Failure::Format("Yahoo Finance: response is not JSON".into()))?;
        return Ok(to_quote(ticker.market, parse_yahoo(&body, &ticker.symbol)?));
    }
    let body = http_get_json(host, &path)?;
    let raw = match ticker.market {
        Market::Fx => parse_market_index(&body, ticker.market)?,
        // US indices and futures have no such block.
        Market::Krx | Market::Nas | Market::Nys | Market::Ams => return stock_quote(ticker.market, &body),
        _ => parse_quote(&body)?,
    };
    Ok(to_quote(ticker.market, raw))
}

// All due crypto tickers in one Upbit request; one result per ticker, in order.
fn fetch_crypto(tickers: &[Ticker]) -> Vec<Result<Quote, Failure>> {
    let markets: Vec<String> = tickers.iter().map(Ticker::reuters_code).collect();
    let path = format!("/v1/ticker?markets={}", markets.join(","));
    match http_get_json(UPBIT_HOST, &path).and_then(|body| parse_upbit(&body)) {
        Err(failure) => tickers.iter().map(|_| Err(failure.clone())).collect(),
        Ok(mut by_symbol) => tickers
            .iter()
            .map(|t| {
                by_symbol
                    .remove(&t.symbol)
                    .unwrap_or_else(|| Err(Failure::Format(format!("missing {}", t.reuters_code()))))
                    .map(|raw| to_quote(Market::Crypto, raw))
            })
            .collect(),
    }
}

/// Symbols matching a name or ticker ("삼성", "엔비디아", "AAPL"), from Naver's autocomplete.
/// Blocking; called off the UI thread. An empty or overlong query returns nothing.
pub fn search(query: &str) -> Result<Vec<SearchHit>, ErrorKind> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > SEARCH_MAX_CHARS {
        return Ok(Vec::new());
    }
    let path = format!("/ac?q={}&target=stock,index,marketindicator", percent_encode(query));
    http_get_json(SEARCH_HOST, &path)
        .and_then(|body| parse_search(&body))
        .map_err(|f| f.to_error().kind)
}

// ---------------------------------------------------------------------------
// Quote cache and worker
// ---------------------------------------------------------------------------

struct Entry {
    ticker: Ticker,
    state: TileState,
    watched_until: Instant,
    next_due: Instant,
    failures: u32,
    // Whether the last attempt happened during the session; a closed-market schedule is
    // pulled in as soon as the session opens.
    attempted_open: bool,
}

impl Entry {
    fn is_due(&self, now: Instant, open_now: bool) -> bool {
        now >= self.next_due || (open_now && !self.attempted_open && self.failures == 0)
    }
}

#[derive(Clone)]
pub struct StockService {
    shared: Arc<(Mutex<HashMap<String, Entry>>, Condvar)>,
}

fn lock(m: &Mutex<HashMap<String, Entry>>) -> MutexGuard<'_, HashMap<String, Entry>> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl StockService {
    pub fn start() -> StockService {
        let shared = Arc::new((Mutex::new(HashMap::new()), Condvar::new()));
        let bg = Arc::clone(&shared);
        thread::spawn(move || run_worker(bg));
        StockService { shared }
    }

    /// Cached state of each target, keyed by `cache_key`. Asking for a symbol keeps it on the
    /// fetch schedule for WATCH_TTL; tiles sharing a symbol share one entry and one fetch.
    pub fn quotes(&self, targets: &[StockTarget]) -> HashMap<String, TileState> {
        let (m, cvar) = &*self.shared;
        let now = Instant::now();
        let mut wake = false;
        let mut entries = lock(m);
        let out = targets
            .iter()
            .map(|tg| {
                let key = cache_key(&tg.market, &tg.symbol);
                let state = match Ticker::parse(&tg.market, &tg.symbol) {
                    None => TileState {
                        quote: None,
                        error: Some(Failure::NotFound.to_error()),
                    },
                    Some(ticker) => {
                        let entry = entries.entry(key.clone()).or_insert_with(|| Entry {
                            ticker,
                            state: TileState::default(),
                            watched_until: now,
                            next_due: now,
                            failures: 0,
                            attempted_open: false,
                        });
                        wake |= entry.watched_until <= now;
                        entry.watched_until = now + WATCH_TTL;
                        entry.state.clone()
                    }
                };
                (key, state)
            })
            .collect();
        drop(entries);
        if wake {
            cvar.notify_one();
        }
        out
    }
}

// Network backoff of one host: a host that cannot be reached holds back only its own symbols,
// so a Naver outage does not stop the Upbit tiles and the other way round.
#[derive(Clone, Copy)]
struct HostBackoff {
    failures: u32,
    retry_at: Instant,
}

fn run_worker(shared: Arc<(Mutex<HashMap<String, Entry>>, Condvar)>) {
    let (m, cvar) = &*shared;
    let mut hosts: HashMap<&'static str, HostBackoff> = HashMap::new();
    let host_of = |t: &Ticker| t.url().0;
    loop {
        let due: Vec<(String, Ticker)> = {
            let mut entries = lock(m);
            loop {
                let now = Instant::now();
                let unix = unix_now() as i64;
                let retry_at = |t: &Ticker| hosts.get(host_of(t)).map_or(now, |h| h.retry_at);
                entries.retain(|_, e| now.saturating_duration_since(e.watched_until) < FORGET_AFTER);
                let watched = || entries.iter().filter(|(_, e)| e.watched_until > now);
                let due: Vec<_> = watched()
                    .filter(|(_, e)| now >= retry_at(&e.ticker) && e.is_due(now, session_open(e.ticker.market, unix)))
                    .map(|(k, e)| (k.clone(), e.ticker.clone()))
                    .collect();
                if !due.is_empty() {
                    break due;
                }
                // Wake for the next due entry, but at least every 30 s to notice a session opening.
                let wait = watched()
                    .map(|(_, e)| e.next_due.max(retry_at(&e.ticker)))
                    .min()
                    .map(|at| at.saturating_duration_since(now))
                    .unwrap_or(Duration::from_secs(60))
                    .clamp(Duration::from_millis(200), Duration::from_secs(30));
                entries = cvar.wait_timeout(entries, wait).map(|r| r.0).unwrap_or_else(|e| e.into_inner().0);
            }
        };

        // Crypto tickers share one request; every other symbol is a request of its own.
        let (crypto, single): (Vec<_>, Vec<_>) = due.into_iter().partition(|(_, t)| t.market == Market::Crypto);
        let jobs: Vec<Vec<(String, Ticker)>> =
            single.into_iter().map(|d| vec![d]).chain((!crypto.is_empty()).then_some(crypto)).collect();
        let mut down: Vec<&'static str> = Vec::new();
        for (i, job) in jobs.iter().enumerate() {
            let host = host_of(&job[0].1);
            // This host already failed this round; its symbols were stamped then.
            if down.contains(&host) {
                continue;
            }
            if i > 0 {
                thread::sleep(REQUEST_GAP);
            }
            let tickers: Vec<Ticker> = job.iter().map(|(_, t)| t.clone()).collect();
            let results = if tickers[0].market == Market::Crypto {
                fetch_crypto(&tickers)
            } else {
                vec![fetch_quote(&tickers[0])]
            };
            for (j, ((key, ticker), result)) in job.iter().zip(results).enumerate() {
                let now = Instant::now();
                let unix = unix_now() as i64;
                let open = session_open(ticker.market, unix);
                let mut entries = lock(m);
                let Some(e) = entries.get_mut(key) else {
                    continue;
                };
                e.attempted_open = open;
                match result {
                    Ok(quote) => {
                        hosts.remove(host);
                        e.failures = 0;
                        let quote = keep_extended(e.state.quote.as_ref(), quote, unix * 1_000_000);
                        e.state = TileState { quote: Some(quote), error: None };
                        e.next_due = now
                            + match (open, ticker.market.from_yahoo()) {
                                (false, _) => CLOSED_INTERVAL,
                                (true, true) => YAHOO_OPEN_INTERVAL,
                                (true, false) => OPEN_INTERVAL,
                            };
                    }
                    // Server and format errors can be specific to one symbol (an odd instrument, a
                    // null field), so they back off per entry and the round goes on; a real format
                    // change still backs every tile off the same way.
                    Err(failure @ (Failure::NotFound | Failure::Api(_) | Failure::Format(_))) => {
                        let cap = if failure == Failure::NotFound { NOT_FOUND_BACKOFF_CAP } else { GLOBAL_BACKOFF_CAP };
                        e.state.error = Some(failure.to_error());
                        e.failures += 1;
                        // A Yahoo symbol (a 429 above all) never retries sooner than it polls.
                        let floor = if ticker.market.from_yahoo() { YAHOO_OPEN_INTERVAL } else { Duration::ZERO };
                        e.next_due = now + backoff(e.failures, cap).max(floor);
                    }
                    Err(failure @ Failure::Network(_)) => {
                        // A network problem hits every symbol of the host alike: back the host off,
                        // and its symbols left in this round (the rest of the batch and the requests
                        // not yet made) show the same error.
                        let error = Some(failure.to_error());
                        let failures = hosts.get(host).map_or(0, |h| h.failures) + 1;
                        let retry_at = now + backoff(failures, GLOBAL_BACKOFF_CAP);
                        hosts.insert(host, HostBackoff { failures, retry_at });
                        let pending = job[j..].iter().chain(jobs[i + 1..].iter().flatten());
                        for (other, t) in pending.filter(|(_, t)| host_of(t) == host) {
                            if let Some(o) = entries.get_mut(other) {
                                o.state.error = error.clone();
                                o.next_due = retry_at;
                                o.attempted_open = session_open(t.market, unix);
                            }
                        }
                        down.push(host);
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn utc(y: i64, mo: u32, d: u32, h: i64, mi: i64) -> i64 {
        days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60
    }

    #[test]
    fn civil_date_helpers_match_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
        assert_eq!(year_of_days(days_from_civil(2026, 12, 31)), 2026);
        assert_eq!(year_of_days(days_from_civil(2027, 1, 1)), 2027);
        // 2026-12-07 is a Monday.
        assert_eq!(weekday(days_from_civil(2026, 12, 7)), 1);
        assert_eq!(nth_sunday(2026, 3, 2), days_from_civil(2026, 3, 8));
        assert_eq!(nth_sunday(2026, 11, 1), days_from_civil(2026, 11, 1));
        assert_eq!(nth_sunday(2027, 3, 2), days_from_civil(2027, 3, 14));
    }

    #[test]
    fn us_dst_switches_at_two_am_local() {
        // 2026: DST from Sun 03-08 07:00 UTC to Sun 11-01 06:00 UTC.
        assert_eq!(us_eastern_offset(utc(2026, 3, 8, 6, 59)), -5 * 3600);
        assert_eq!(us_eastern_offset(utc(2026, 3, 8, 7, 0)), -4 * 3600);
        assert_eq!(us_eastern_offset(utc(2026, 11, 1, 5, 59)), -4 * 3600);
        assert_eq!(us_eastern_offset(utc(2026, 11, 1, 6, 0)), -5 * 3600);
        assert_eq!(us_eastern_offset(utc(2026, 1, 15, 12, 0)), -5 * 3600);
        assert_eq!(us_eastern_offset(utc(2026, 7, 15, 12, 0)), -4 * 3600);
    }

    #[test]
    fn krx_session_is_weekday_0800_to_2010_kst() {
        // Mon 2026-12-07 in KST = UTC + 9; NXT pre-market opens at 08:00, after-market ends 20:00.
        assert!(!session_open(Market::Krx, utc(2026, 12, 6, 22, 59))); // 07:59 KST
        assert!(session_open(Market::Krx, utc(2026, 12, 6, 23, 0))); // 08:00 KST
        assert!(session_open(Market::Krx, utc(2026, 12, 7, 6, 40))); // 15:40 KST
        assert!(session_open(Market::Krx, utc(2026, 12, 7, 11, 9))); // 20:09 KST
        assert!(!session_open(Market::Krx, utc(2026, 12, 7, 11, 10))); // 20:10 KST
        // Saturday 2026-12-05 10:00 KST.
        assert!(!session_open(Market::Krx, utc(2026, 12, 5, 1, 0)));
    }

    #[test]
    fn us_index_session_follows_eastern_time_and_dst() {
        // Winter (EST, UTC-5): 09:30 ET = 14:30 UTC.
        assert!(!session_open(Market::Uidx, utc(2026, 12, 7, 14, 29)));
        assert!(session_open(Market::Uidx, utc(2026, 12, 7, 14, 30)));
        assert!(session_open(Market::Uidx, utc(2026, 12, 7, 21, 9))); // 16:09 ET
        assert!(!session_open(Market::Uidx, utc(2026, 12, 7, 21, 10))); // 16:10 ET
        // Summer (EDT, UTC-4): 09:30 ET = 13:30 UTC.
        assert!(session_open(Market::Uidx, utc(2026, 7, 15, 13, 30)));
        assert!(!session_open(Market::Uidx, utc(2026, 7, 15, 13, 29)));
        // Friday afternoon ET; Saturday stays closed.
        assert!(session_open(Market::Uidx, utc(2026, 12, 11, 20, 0)));
        assert!(!session_open(Market::Uidx, utc(2026, 12, 12, 15, 0)));
    }

    #[test]
    fn us_stock_sessions_run_from_sunday_overnight_to_friday_after_market() {
        // Winter (EST, UTC-5). Sunday 2026-12-06 21:00 ET = Monday 02:00 UTC opens the week.
        assert!(!session_open(Market::Nas, utc(2026, 12, 7, 1, 59))); // Sun 20:59 ET
        assert!(session_open(Market::Nas, utc(2026, 12, 7, 2, 0))); // Sun 21:00 ET overnight
        // Monday 13:20 KST (Sun 23:20 ET), when the overnight quotes were captured.
        assert!(session_open(Market::Nys, utc(2026, 12, 7, 4, 20)));
        assert!(session_open(Market::Ams, utc(2026, 12, 7, 14, 29))); // Mon 09:29 ET pre-market
        // Daily break: after-market ends 20:00 ET (+10 min), overnight resumes 21:00 ET.
        assert!(session_open(Market::Nas, utc(2026, 12, 8, 1, 9))); // Mon 20:09 ET
        assert!(!session_open(Market::Nas, utc(2026, 12, 8, 1, 10))); // Mon 20:10 ET
        assert!(session_open(Market::Nas, utc(2026, 12, 8, 2, 0))); // Mon 21:00 ET
        // Friday 20:10 ET closes the week; Saturday and Sunday daytime stay closed.
        assert!(session_open(Market::Nas, utc(2026, 12, 12, 1, 9))); // Fri 20:09 ET
        assert!(!session_open(Market::Nas, utc(2026, 12, 12, 1, 10))); // Fri 20:10 ET
        assert!(!session_open(Market::Nas, utc(2026, 12, 12, 15, 0))); // Sat 10:00 ET
        assert!(!session_open(Market::Nas, utc(2026, 12, 13, 15, 0))); // Sun 10:00 ET
        // Summer (EDT, UTC-4): Sunday 2026-07-12 21:00 ET = Monday 01:00 UTC.
        assert!(!session_open(Market::Nas, utc(2026, 7, 13, 0, 59)));
        assert!(session_open(Market::Nas, utc(2026, 7, 13, 1, 0)));
    }

    #[test]
    fn backoff_doubles_from_15s_up_to_the_cap() {
        let cap = Duration::from_secs(600);
        assert_eq!(backoff(1, cap), Duration::from_secs(15));
        assert_eq!(backoff(2, cap), Duration::from_secs(30));
        assert_eq!(backoff(3, cap), Duration::from_secs(60));
        assert_eq!(backoff(6, cap), Duration::from_secs(480));
        assert_eq!(backoff(7, cap), cap);
        assert_eq!(backoff(u32::MAX, cap), cap);
        assert_eq!(backoff(0, cap), Duration::from_secs(15));
    }

    // Trimmed from the live response of /api/realtime/domestic/stock/005930 (2026-12-06).
    fn krx_body() -> Value {
        json!({"pollingInterval": 70000, "datas": [{
            "itemCode": "005930", "stockName": "삼성전자",
            "closePrice": "190,900", "compareToPreviousClosePrice": "-10,100",
            "compareToPreviousPrice": {"code": "5", "text": "하락", "name": "FALLING"},
            "fluctuationsRatio": "-5.02", "marketStatus": "CLOSE",
            "localTradedAt": "2026-12-04T20:00:00+09:00", "symbolCode": "005930",
            "currencyType": {"code": "KRW", "text": "Republic of Korea won", "name": "KRW"},
            "closePriceRaw": "190900", "compareToPreviousClosePriceRaw": "-10100",
            "fluctuationsRatioRaw": "-5.02"}], "time": "20261206234947"})
    }

    // Trimmed from the live response of /api/realtime/worldstock/stock/AAPL.O (2026-12-06).
    fn aapl_body() -> Value {
        json!({"pollingInterval": 70000, "datas": [{
            "reutersCode": "AAPL.O", "symbolCode": "AAPL", "stockName": "애플",
            "closePrice": "345.87", "compareToPreviousClosePrice": "-0.98",
            "compareToPreviousPrice": {"code": "5", "text": "하락", "name": "FALLING"},
            "fluctuationsRatio": "-0.28", "marketStatus": "CLOSE",
            "localTradedAt": "2026-12-04T16:00:00-05:00",
            "currencyType": {"code": "USD", "text": "US dollar", "name": "USD"},
            "closePriceRaw": "345.87", "compareToPreviousClosePriceRaw": "-0.98",
            "fluctuationsRatioRaw": "-0.28"}], "time": "20261206235008"})
    }

    #[test]
    fn parses_live_domestic_and_us_responses() {
        assert_eq!(
            parse_quote(&krx_body()).unwrap(),
            RawQuote {
                name: "삼성전자".into(),
                price: 190900.0,
                change: -10100.0,
                change_pct: -5.02,
                currency: "KRW".into(),
                delay_minutes: 0,
                session: None,
            }
        );
        assert_eq!(
            parse_quote(&aapl_body()).unwrap(),
            RawQuote {
                name: "애플".into(),
                price: 345.87,
                change: -0.98,
                change_pct: -0.28,
                currency: "USD".into(),
                delay_minutes: 0,
                session: None,
            }
        );
    }

    #[test]
    fn falls_back_to_formatted_fields_and_trusts_the_sign_code() {
        let mut body = krx_body();
        let d = body["datas"][0].as_object_mut().unwrap();
        for k in ["closePriceRaw", "compareToPreviousClosePriceRaw", "fluctuationsRatioRaw"] {
            d.remove(k);
        }
        // Unsigned amounts still go down with sign code 5.
        d.insert("compareToPreviousClosePrice".into(), json!("10,100"));
        d.insert("fluctuationsRatio".into(), json!("5.02"));
        let q = parse_quote(&body).unwrap();
        assert_eq!((q.price, q.change, q.change_pct), (190900.0, -10100.0, -5.02));

        let mut up = aapl_body();
        up["datas"][0]["compareToPreviousPrice"]["code"] = json!("2");
        up["datas"][0]["compareToPreviousClosePriceRaw"] = json!("0.98");
        up["datas"][0]["fluctuationsRatioRaw"] = json!("0.28");
        let q = parse_quote(&up).unwrap();
        assert_eq!((q.change, q.change_pct), (0.98, 0.28));

        let mut flat = aapl_body();
        flat["datas"][0]["compareToPreviousPrice"]["code"] = json!("3");
        assert_eq!(parse_quote(&flat).unwrap().change, 0.0);
    }

    // Trimmed from the live response of /api/realtime/domestic/stock/005930 during the NXT
    // pre-market (2026-12-07 08:09 KST): the top level holds Naver's base price, 188,800, which is
    // not Friday's KRX close (190,900); the block's change is against the same base.
    fn krx_pre_market_body() -> Value {
        json!({"pollingInterval": 7000, "datas": [{
            "itemCode": "005930", "stockName": "삼성전자",
            "closePrice": "188,800", "compareToPreviousClosePrice": "0",
            "compareToPreviousPrice": {"code": "3", "text": "보합", "name": "UNCHANGED"},
            "fluctuationsRatio": "0.00", "marketStatus": "PREOPEN",
            "localTradedAt": "2026-12-07T08:09:15.546083+09:00",
            "overMarketPriceInfo": {
                "tradingSessionType": "PRE_MARKET", "overMarketStatus": "OPEN",
                "overPrice": "192,300", "openPrice": "191,000", "highPrice": "193,000", "lowPrice": "190,500",
                "compareToPreviousPrice": {"code": "2", "text": "상승", "name": "RISING"},
                "compareToPreviousClosePrice": "3,500", "fluctuationsRatio": "1.85",
                "localTradedAt": "2026-12-07T08:09:15.546097+09:00"},
            "integratedPriceInfo": {"openPrice": "191,000", "highPrice": "193,000", "lowPrice": "190,500",
                "accumulatedTradingVolumeRaw": "673802"},
            "currencyType": {"code": "KRW", "text": "Republic of Korea won", "name": "KRW"},
            "marketSessionType": null,
            "closePriceRaw": "188800", "compareToPreviousClosePriceRaw": "0", "fluctuationsRatioRaw": "0.00"}],
            "time": "20261207080915"})
    }

    fn with_over_market(body: Value) -> RawQuote {
        apply_over_market(&body, parse_quote(&body).unwrap())
    }

    #[test]
    fn nxt_pre_market_price_replaces_the_base_price() {
        assert_eq!(
            with_over_market(krx_pre_market_body()),
            RawQuote {
                name: "삼성전자".into(),
                price: 192300.0,
                change: 3500.0,
                change_pct: 1.85,
                currency: "KRW".into(),
                delay_minutes: 0,
                session: Some(Session::Pre),
            }
        );
        // Falling trades go down by the block's own sign code.
        let mut down = krx_pre_market_body();
        let over = &mut down["datas"][0]["overMarketPriceInfo"];
        over["compareToPreviousPrice"]["code"] = json!("5");
        over["overPrice"] = json!("185,000");
        let q = with_over_market(down);
        assert_eq!((q.price, q.change, q.change_pct), (185000.0, -3500.0, -1.85));
    }

    // Trimmed from the live response of /api/realtime/domestic/stock/005930 during the NXT
    // after-market (2026-12-07 15:41 KST): the top level holds the KRX close and still says OPEN.
    fn krx_after_market_body() -> Value {
        json!({"pollingInterval": 7000, "datas": [{
            "itemCode": "005930", "stockName": "삼성전자",
            "closePrice": "185,500", "compareToPreviousClosePrice": "-3,300",
            "compareToPreviousPrice": {"code": "5", "text": "하락", "name": "FALLING"},
            "fluctuationsRatio": "-1.75", "marketStatus": "OPEN", "marketStatusDetailType": "break",
            "localTradedAt": "2026-12-07T15:30:00+09:00",
            "overMarketPriceInfo": {
                "tradingSessionType": "AFTER_MARKET", "overMarketStatus": "OPEN", "overPrice": "185,800",
                "compareToPreviousPrice": {"code": "5", "text": "하락", "name": "FALLING"},
                "compareToPreviousClosePrice": "-3,000", "fluctuationsRatio": "-1.59",
                "localTradedAt": "2026-12-07T15:41:46.733459+09:00"},
            "currencyType": {"code": "KRW", "text": "Republic of Korea won", "name": "KRW"},
            "marketSessionType": "regularMarket",
            "closePriceRaw": "185500", "compareToPreviousClosePriceRaw": "-3300", "fluctuationsRatioRaw": "-1.75"}],
            "time": "20261207154133"})
    }

    #[test]
    fn nxt_after_market_price_replaces_the_krx_close_while_marketstatus_stays_open() {
        let q = with_over_market(krx_after_market_body());
        assert_eq!((q.price, q.change, q.change_pct, q.session), (185800.0, -3000.0, -1.59, Some(Session::After)));
        // A closed after-market block (assumed after 20:00) leaves the KRX close.
        let mut closed = krx_after_market_body();
        closed["datas"][0]["overMarketPriceInfo"]["overMarketStatus"] = json!("CLOSE");
        let q = with_over_market(closed);
        assert_eq!((q.price, q.session), (185500.0, None));
    }

    // Trimmed from the live response of /api/realtime/domestic/stock/005930 at 09:00:13 KST: the
    // KRX session had opened while the block still held the 08:50 pre-market price as OPEN.
    fn krx_opening_body() -> Value {
        json!({"pollingInterval": 7000, "datas": [{
            "itemCode": "005930", "stockName": "삼성전자",
            "closePrice": "193,500", "compareToPreviousClosePrice": "4,700",
            "compareToPreviousPrice": {"code": "2", "text": "상승", "name": "RISING"},
            "fluctuationsRatio": "2.49", "marketStatus": "OPEN", "marketStatusDetailType": "open",
            "localTradedAt": "2026-12-07T09:00:26.005314+09:00",
            "overMarketPriceInfo": {
                "tradingSessionType": "PRE_MARKET", "overMarketStatus": "OPEN", "overPrice": "193,700",
                "compareToPreviousPrice": {"code": "2", "text": "상승", "name": "RISING"},
                "compareToPreviousClosePrice": "4,900", "fluctuationsRatio": "2.60",
                "localTradedAt": "2026-12-07T08:50:00.000000+09:00"},
            "currencyType": {"code": "KRW", "text": "Republic of Korea won", "name": "KRW"},
            "marketSessionType": "regularMarket",
            "closePriceRaw": "193500", "compareToPreviousClosePriceRaw": "4700", "fluctuationsRatioRaw": "2.49"}],
            "time": "20261207090013"})
    }

    #[test]
    fn frozen_pre_market_price_stays_until_the_krx_open() {
        // Live 08:52:54 KST: the pre-market had closed at 08:50 but the block still said OPEN, and
        // the top-level time followed the response.
        let mut body = krx_opening_body();
        let d = &mut body["datas"][0];
        d["marketStatus"] = json!("PREOPEN");
        d["marketStatusDetailType"] = json!("preopen");
        d["localTradedAt"] = json!("2026-12-07T08:52:54.178836+09:00");
        d["closePriceRaw"] = json!("188800");
        d["compareToPreviousClosePriceRaw"] = json!("0");
        d["fluctuationsRatioRaw"] = json!("0.00");
        let q = with_over_market(body);
        assert_eq!((q.price, q.change, q.session), (193700.0, 4900.0, Some(Session::Pre)));
    }

    #[test]
    fn stale_pre_market_block_gives_way_to_the_opened_krx_session() {
        let q = with_over_market(krx_opening_body());
        assert_eq!((q.price, q.change, q.session), (193500.0, 4700.0, None));
        // From 09:02 the block said REGULAR_MARKET, which is never taken.
        let mut main = krx_opening_body();
        main["datas"][0]["overMarketPriceInfo"]["tradingSessionType"] = json!("REGULAR_MARKET");
        main["datas"][0]["overMarketPriceInfo"]["localTradedAt"] = json!("2026-12-07T09:05:27.330309+09:00");
        assert_eq!(with_over_market(main).session, None);
    }

    #[test]
    fn without_both_times_marketstatus_decides() {
        let drop_time = |mut body: Value, at: &str| {
            body.pointer_mut(at).unwrap().as_object_mut().unwrap().remove("localTradedAt");
            with_over_market(body)
        };
        // OPEN hides a pre-market block but not an after-market one.
        assert_eq!(drop_time(krx_opening_body(), "/datas/0").session, None);
        assert_eq!(drop_time(krx_opening_body(), "/datas/0/overMarketPriceInfo").session, None);
        assert_eq!(drop_time(krx_after_market_body(), "/datas/0").session, Some(Session::After));
        assert_eq!(drop_time(krx_pre_market_body(), "/datas/0").session, Some(Session::Pre));
        // An unparsable time counts as missing.
        let mut odd = krx_opening_body();
        odd["datas"][0]["localTradedAt"] = json!("20261207090026");
        assert_eq!(with_over_market(odd).session, None);
        let mut odd = krx_after_market_body();
        odd["datas"][0]["overMarketPriceInfo"]["localTradedAt"] = json!("soon");
        assert_eq!(with_over_market(odd).session, Some(Session::After));
    }

    #[test]
    fn parses_naver_trade_times() {
        assert_eq!(iso_micros("1970-01-01T09:00:00+09:00"), Some(0));
        assert_eq!(iso_micros("1970-01-01T00:00:01.5+00:00"), Some(1_500_000));
        // 08:09 pre-market: the block time is 14 microseconds after the top-level one.
        let top = iso_micros("2026-12-07T08:09:15.546083+09:00").unwrap();
        assert_eq!(iso_micros("2026-12-07T08:09:15.546097+09:00").unwrap() - top, 14);
        // The same instant in New York and Seoul.
        assert_eq!(iso_micros("2026-12-06T23:25:04-05:00"), iso_micros("2026-12-07T13:25:04+09:00"));
        for bad in ["", "2026-12-07", "2026-12-07T09:00:26", "2026-12-07T09:00:26Z", "2026-13-07T09:00:00+09:00", "2026-12-07T09:00:00.x+09:00"] {
            assert_eq!(iso_micros(bad), None, "{bad}");
        }
    }

    #[test]
    fn krx_price_stays_without_an_open_nxt_session() {
        let regular = parse_quote(&krx_pre_market_body()).unwrap();
        assert_eq!((regular.price, regular.change, regular.session), (188800.0, 0.0, None));
        let with = |edit: &dyn Fn(&mut Value)| {
            let mut body = krx_pre_market_body();
            edit(&mut body["datas"][0]);
            with_over_market(body)
        };
        // Session closed, NXT main market (live from 09:02), null block (ETFs, stocks not on NXT),
        // missing block (indices), and an open block without a trade yet.
        for q in [
            with(&|d| d["overMarketPriceInfo"]["overMarketStatus"] = json!("CLOSE")),
            with(&|d| d["overMarketPriceInfo"]["tradingSessionType"] = json!("REGULAR_MARKET")),
            with(&|d| d["overMarketPriceInfo"] = Value::Null),
            with(&|d| {
                d.as_object_mut().unwrap().remove("overMarketPriceInfo");
            }),
            with(&|d| d["overMarketPriceInfo"]["overPrice"] = json!("-")),
            with(&|d| {
                d["overMarketPriceInfo"].as_object_mut().unwrap().remove("fluctuationsRatio");
            }),
        ] {
            assert_eq!(q, regular);
        }
        assert_eq!(with_over_market(kospi_body()).session, None);
        // The session reaches the quote the UI gets.
        assert_eq!(to_quote(Market::Krx, with_over_market(krx_pre_market_body())).session, Some(Session::Pre));
        assert_eq!(serde_json::to_value(Session::After).unwrap(), json!("after"));
    }

    // Trimmed from the live batch response of /api/realtime/worldstock/stock/NVDA.O,...,KO during
    // the US overnight session (2026-12-07 13:25 KST = 23:25 ET Sunday); pollingInterval 7000.
    fn us_overnight_body(code: &str) -> Value {
        let (name, exch, close, close_chg, close_pct, close_sign, over, chg, pct, sign, at) = match code {
            "KO" => ("코카콜라", "NYS", "95.72", "0.87", "0.92", "2", "95.87", "0.15", "0.15", "2", "2026-12-06T23:08:33-05:00"),
            _ => ("엔비디아", "NSQ", "138.81", "-11.76", "-7.81", "5", "136.14", "-2.67", "-1.92", "5", "2026-12-06T23:25:04-05:00"),
        };
        let word = |c: &str| if c == "2" { "RISING" } else { "FALLING" };
        json!({"pollingInterval": 7000, "datas": [{
            "reutersCode": code, "stockName": name,
            "stockExchangeType": {"code": exch, "zoneId": "EST5EDT", "delayTime": 0, "startTime": "0930", "endTime": "1600"},
            "closePrice": close, "compareToPreviousClosePrice": close_chg,
            "compareToPreviousPrice": {"code": close_sign, "name": word(close_sign)},
            "fluctuationsRatio": close_pct, "marketStatus": "CLOSE", "localTradedAt": "2026-12-04T16:00:00-05:00",
            "overMarketPriceInfo": {"tradingSessionType": "OVERNIGHT", "overMarketStatus": "OPEN", "overPrice": over,
                "compareToPreviousPrice": {"code": sign, "name": word(sign)},
                "compareToPreviousClosePrice": chg, "fluctuationsRatio": pct, "localTradedAt": at},
            "currencyType": {"code": "USD", "text": "US dollar", "name": "USD"},
            "closePriceRaw": close, "compareToPreviousClosePriceRaw": close_chg, "fluctuationsRatioRaw": close_pct}],
            "time": "20261207132511"})
    }

    #[test]
    fn us_overnight_price_replaces_the_previous_close() {
        let q = with_over_market(us_overnight_body("NVDA.O"));
        assert_eq!(
            (q.name.as_str(), q.price, q.change, q.change_pct, q.session, q.delay_minutes),
            ("엔비디아", 136.14, -2.67, -1.92, Some(Session::Overnight), 0)
        );
        // NYSE: the change is against Friday's close (95.87 - 95.72).
        let q = with_over_market(us_overnight_body("KO"));
        assert_eq!((q.price, q.change, q.change_pct, q.session), (95.87, 0.15, 0.15, Some(Session::Overnight)));
        // The stock/basic host adds Raw fields, which win over the formatted ones.
        let mut raw = us_overnight_body("NVDA.O");
        raw["datas"][0]["overMarketPriceInfo"]["overPriceRaw"] = json!("136.48");
        assert_eq!(with_over_market(raw).price, 136.48);
        // Pre- and after-market: same block, other tradingSessionType [assumed].
        for (kind, session) in [("PRE_MARKET", Session::Pre), ("AFTER_MARKET", Session::After)] {
            let mut body = us_overnight_body("NVDA.O");
            body["datas"][0]["overMarketPriceInfo"]["tradingSessionType"] = json!(kind);
            assert_eq!(with_over_market(body).session, Some(session));
        }
        // A regular-session trade newer than the block, and a closed block, keep the regular price.
        let mut regular = us_overnight_body("NVDA.O");
        regular["datas"][0]["marketStatus"] = json!("OPEN");
        regular["datas"][0]["localTradedAt"] = json!("2026-12-07T09:31:00-05:00");
        assert_eq!(with_over_market(regular).price, 138.81);
        // A weekday night whose marketStatus lingers OPEN still shows the newer overnight trade
        // [assumed; only a Sunday night was observed].
        let mut lingering = us_overnight_body("NVDA.O");
        lingering["datas"][0]["marketStatus"] = json!("OPEN");
        assert_eq!(with_over_market(lingering).session, Some(Session::Overnight));
        let mut closed = us_overnight_body("KO");
        closed["datas"][0]["overMarketPriceInfo"]["overMarketStatus"] = json!("CLOSE");
        assert_eq!(with_over_market(closed).session, None);
        assert_eq!(serde_json::to_value(Session::Overnight).unwrap(), json!("overnight"));
    }

    #[test]
    fn unknown_session_values_still_show_the_extended_price() {
        // A tradingSessionType Naver may add (Nasdaq 23-hour trading) keeps the price, labelled
        // neutrally; REGULAR_MARKET and an empty value stay ignored.
        let with_kind = |kind: &str| {
            let mut body = us_overnight_body("NVDA.O");
            body["datas"][0]["overMarketPriceInfo"]["tradingSessionType"] = json!(kind);
            with_over_market(body)
        };
        let q = with_kind("NIGHT_MARKET");
        assert_eq!((q.price, q.change, q.session), (136.14, -2.67, Some(Session::Extended)));
        assert_eq!(serde_json::to_value(Session::Extended).unwrap(), json!("extended"));
        assert_eq!(to_quote(Market::Nas, q).session, Some(Session::Extended));
        assert_eq!(with_kind(" OVERNIGHT ").session, Some(Session::Overnight));
        for ignored in ["REGULAR_MARKET", ""] {
            assert_eq!((with_kind(ignored).price, with_kind(ignored).session), (138.81, None), "{ignored}");
        }
        // Without both times an unknown session follows the pre-market and overnight fallback:
        // taken only while marketStatus is not OPEN.
        let mut untimed = us_overnight_body("NVDA.O");
        untimed["datas"][0]["overMarketPriceInfo"]["tradingSessionType"] = json!("NIGHT_MARKET");
        untimed["datas"][0]["overMarketPriceInfo"].as_object_mut().unwrap().remove("localTradedAt");
        assert_eq!(with_over_market(untimed.clone()).session, Some(Session::Extended));
        untimed["datas"][0]["marketStatus"] = json!("OPEN");
        assert_eq!(with_over_market(untimed).session, None);
    }

    #[test]
    fn unknown_marketstatus_never_drops_the_quote() {
        for status in ["HALT", "PRE_OPEN_NIGHT", ""] {
            let mut body = us_overnight_body("NVDA.O");
            body["datas"][0]["marketStatus"] = json!(status);
            assert_eq!(with_over_market(body.clone()).session, Some(Session::Overnight), "{status}");
            body["datas"][0]["overMarketPriceInfo"] = Value::Null;
            let q = stock_quote(Market::Nas, &body).unwrap();
            assert_eq!((q.price, q.session, q.regular_open), (138.81, None, false), "{status}");
        }
        let mut missing = us_overnight_body("NVDA.O");
        missing["datas"][0].as_object_mut().unwrap().remove("marketStatus");
        assert_eq!(with_over_market(missing).session, Some(Session::Overnight));
    }

    #[test]
    fn night_session_reported_open_compares_trade_times_across_midnight() {
        let night = |status: &str, top_at: &str, block_at: &str| {
            let mut body = us_overnight_body("NVDA.O");
            body["datas"][0]["marketStatus"] = json!(status);
            body["datas"][0]["localTradedAt"] = json!(top_at);
            body["datas"][0]["overMarketPriceInfo"]["localTradedAt"] = json!(block_at);
            body
        };
        // Weekday night reported OPEN: Monday's close on top, a trade after midnight ET in the block.
        let q = with_over_market(night("OPEN", "2026-12-07T16:00:00-05:00", "2026-12-08T00:30:00-05:00"));
        assert_eq!(q.session, Some(Session::Overnight));
        // The same trade written in Korean time (already Tuesday afternoon) compares the same way.
        let q = with_over_market(night("OPEN", "2026-12-07T16:00:00-05:00", "2026-12-08T14:30:00+09:00"));
        assert_eq!(q.session, Some(Session::Overnight));
        // Tuesday's regular trade beats a block left from the night before, across the date change.
        let q = with_over_market(night("OPEN", "2026-12-08T09:31:00-05:00", "2026-12-08T03:59:00-05:00"));
        assert_eq!((q.price, q.session), (138.81, None));
        // A night where the top level follows the overnight trades: whichever trade is newer wins.
        let q = with_over_market(night("OPEN", "2026-12-08T00:31:00-05:00", "2026-12-08T00:30:00-05:00"));
        assert_eq!(q.session, None);

        // The kept price (16절) across midnight: a 23:50 ET overnight trade stays at 00:10 while the
        // block is missing and marketStatus says OPEN with Monday's close, and gives way to
        // Tuesday's regular session.
        let prev = stock_quote(Market::Nas, &night("OPEN", "2026-12-07T16:00:00-05:00", "2026-12-07T23:50:00-05:00")).unwrap();
        assert_eq!(prev.session, Some(Session::Overnight));
        let mut gone = night("OPEN", "2026-12-07T16:00:00-05:00", "2026-12-07T23:50:00-05:00");
        gone["datas"][0]["overMarketPriceInfo"] = Value::Null;
        let gone = stock_quote(Market::Nas, &gone).unwrap();
        assert_eq!(keep_extended(Some(&prev), gone, micros("2026-12-08T00:10:00-05:00")), prev);
        let mut open = night("OPEN", "2026-12-08T09:31:00-05:00", "2026-12-07T23:50:00-05:00");
        open["datas"][0]["overMarketPriceInfo"] = Value::Null;
        let open = stock_quote(Market::Nas, &open).unwrap();
        let q = keep_extended(Some(&prev), open, micros("2026-12-08T09:31:05-05:00"));
        assert_eq!((q.price, q.session), (138.81, None));
    }

    #[test]
    fn empty_datas_is_not_found() {
        // Live response for an unknown code (domestic 999999 and Q500001, NYSE KO with a ".N"
        // suffix, BRK.B).
        let body = json!({"pollingInterval": 70000, "datas": [], "time": "20261206235008"});
        assert_eq!(parse_quote(&body), Err(Failure::NotFound));
    }

    #[test]
    fn changed_shape_is_a_format_error() {
        assert!(matches!(parse_quote(&json!({"result": {}})), Err(Failure::Format(_))));
        assert!(matches!(parse_quote(&json!({"datas": {}})), Err(Failure::Format(_))));
        for key in ["stockName", "closePriceRaw", "compareToPreviousClosePriceRaw", "fluctuationsRatioRaw"] {
            let mut body = krx_body();
            let d = body["datas"][0].as_object_mut().unwrap();
            d.remove(key);
            d.remove(key.trim_end_matches("Raw"));
            assert!(
                matches!(parse_quote(&body), Err(Failure::Format(m)) if m.contains(key.trim_end_matches("Raw"))),
                "{key}"
            );
        }
        let mut zero = krx_body();
        zero["datas"][0]["closePriceRaw"] = json!("0");
        zero["datas"][0]["closePrice"] = json!("0");
        assert!(matches!(parse_quote(&zero), Err(Failure::Format(_))));
    }

    #[test]
    fn ticker_validation_paths_and_cache_key() {
        let path = |m: &str, s: &str| Ticker::parse(m, s).unwrap().url().1;
        let krx = Ticker::parse(" KRX ", " 005930 ").unwrap();
        assert_eq!(krx.url(), (QUOTE_HOST, "/api/realtime/domestic/stock/005930".to_string()));
        assert!(Ticker::parse("krx", "0088M0").is_some());
        // Live: Naver answers Q500001 with empty datas, so the 7-character form is refused.
        assert!(Ticker::parse("krx", "q500001").is_none());
        assert!(Ticker::parse("krx", "5930").is_none());
        assert!(Ticker::parse("krx", "005930&x=1").is_none());
        assert_eq!(path("nas", "aapl"), "/api/realtime/worldstock/stock/AAPL.O");
        assert_eq!(path("nys", "ko"), "/api/realtime/worldstock/stock/KO");
        assert_eq!(path("ams", "IMO"), "/api/realtime/worldstock/stock/IMO");
        assert!(Ticker::parse("nys", "BRK.B").is_some());
        assert!(Ticker::parse("nas", "AA PL").is_none());
        assert!(Ticker::parse("nas", "../x").is_none());
        assert!(Ticker::parse("tse", "7203").is_none());
        assert_eq!(cache_key(" NAS", "aapl "), "nas:AAPL");
    }

    #[test]
    fn index_futures_and_exchange_symbols_are_a_fixed_list() {
        let path = |m: &str, s: &str| Ticker::parse(m, s).unwrap().url();
        assert_eq!(path("kidx", "kospi"), (QUOTE_HOST, "/api/realtime/domestic/index/KOSPI".to_string()));
        assert_eq!(path("kidx", "KOSDAQ").1, "/api/realtime/domestic/index/KOSDAQ");
        assert_eq!(path("kfut", "FUT").1, "/api/realtime/domestic/index/FUT");
        assert_eq!(path("uidx", "ixic").1, "/api/realtime/worldstock/index/.IXIC");
        assert_eq!(path("uidx", "INX").1, "/api/realtime/worldstock/index/.INX");
        assert_eq!(path("uidx", "DJI").1, "/api/realtime/worldstock/index/.DJI");
        assert_eq!(path("fx", "usdkrw"), (MARKET_INDEX_HOST, "/marketindex/exchange/FX_USDKRW".to_string()));
        assert_eq!(path("fx", "JPYKRW").1, "/marketindex/exchange/FX_JPYKRW");
        // CME Group futures go to Yahoo; their Naver code stays for the symbol search.
        assert_eq!(path("ufut", "nq"), (YAHOO_HOST, "/v8/finance/chart/NQ%3DF?interval=1m&range=1d".to_string()));
        assert_eq!(path("energy", "CL"), (YAHOO_HOST, "/v8/finance/chart/CL%3DF?interval=1m&range=1d".to_string()));
        assert_eq!(Ticker::parse("ufut", "NQ").unwrap().reuters_code(), "NQcv1");
        assert_eq!(Ticker::parse("energy", "cl").unwrap().reuters_code(), "CLcv1");
        assert_eq!(Ticker::parse("crypto", "btc").unwrap().reuters_code(), "KRW-BTC");
        assert!(Ticker::parse("crypto", "ETH").is_some());
        assert!(Ticker::parse("crypto", "XRP").is_none());
        assert!(Ticker::parse("energy", "WTI").is_none());
        for (m, s) in [("kidx", "KPI200"), ("uidx", "NDX"), ("uidx", ".IXIC"), ("kfut", "NQCV1"), ("fx", "USDJPY"), ("fx", "DXY")] {
            assert!(Ticker::parse(m, s).is_none(), "{m}:{s}");
        }
    }

    #[test]
    fn sessions_of_index_futures_and_exchange_rate() {
        // Mon 2026-12-07 in KST = UTC + 9.
        assert!(!session_open(Market::Kidx, utc(2026, 12, 6, 23, 0))); // 08:00 KST, no NXT hours
        assert!(session_open(Market::Kidx, utc(2026, 12, 7, 0, 0))); // 09:00 KST
        assert!(!session_open(Market::Kidx, utc(2026, 12, 7, 6, 40))); // 15:40 KST
        assert!(!session_open(Market::Kfut, utc(2026, 12, 6, 23, 44))); // 08:44 KST
        assert!(session_open(Market::Kfut, utc(2026, 12, 6, 23, 45))); // 08:45 KST
        assert!(session_open(Market::Kfut, utc(2026, 12, 7, 6, 54))); // 15:54 KST
        assert!(!session_open(Market::Kfut, utc(2026, 12, 7, 6, 55))); // 15:55 KST
        // Exchange rate runs from 09:00 to 02:10 the next morning.
        assert!(!session_open(Market::Fx, utc(2026, 12, 6, 23, 59))); // Mon 08:59 KST
        assert!(session_open(Market::Fx, utc(2026, 12, 7, 0, 0))); // Mon 09:00 KST
        assert!(session_open(Market::Fx, utc(2026, 12, 7, 17, 9))); // Tue 02:09 KST
        assert!(!session_open(Market::Fx, utc(2026, 12, 7, 17, 10))); // Tue 02:10 KST
        // Friday's session reaches into Saturday morning; Saturday's does not exist.
        assert!(session_open(Market::Fx, utc(2026, 12, 11, 16, 0))); // Sat 01:00 KST
        assert!(!session_open(Market::Fx, utc(2026, 12, 12, 16, 0))); // Sun 01:00 KST
        assert!(!session_open(Market::Fx, utc(2026, 12, 12, 1, 0))); // Sat 10:00 KST
        // Monday 01:00 KST belongs to Sunday's (absent) session.
        assert!(!session_open(Market::Fx, utc(2026, 12, 6, 16, 0)));
        // US indices follow US stock hours.
        assert!(session_open(Market::Uidx, utc(2026, 12, 7, 14, 30)));
        assert!(!session_open(Market::Uidx, utc(2026, 12, 7, 21, 10)));
    }

    // Trimmed from live responses (2026-12-07 00:17 KST, markets closed).
    fn kospi_body() -> Value {
        json!({"pollingInterval": 70000, "datas": [{
            "itemCode": "KOSPI", "stockName": "코스피",
            "stockExchangeType": {"code": "KS", "delayTime": 0, "startTime": "0900", "endTime": "1530"},
            "closePrice": "5,241.55", "compareToPreviousClosePrice": "-276.72",
            "compareToPreviousPrice": {"code": "5", "text": "하락", "name": "FALLING"},
            "fluctuationsRatio": "-5.01", "marketStatus": "CLOSE",
            "localTradedAt": "2026-12-04T20:15:00+09:00", "symbolCode": "KOSPI",
            "closePriceRaw": "5241.55", "compareToPreviousClosePriceRaw": "-276.72",
            "fluctuationsRatioRaw": "-5.01"}], "time": "20261207001737"})
    }

    fn ixic_body() -> Value {
        json!({"pollingInterval": 70000, "datas": [{
            "reutersCode": ".IXIC", "indexName": "나스닥 종합",
            "stockExchangeType": {"code": "NSQ", "zoneId": "EST5EDT", "delayTime": 0},
            "closePrice": "24,186.78", "compareToPreviousClosePrice": "-586.24",
            "compareToPreviousPrice": {"code": "5", "text": "하락", "name": "FALLING"},
            "fluctuationsRatio": "-2.37", "marketStatus": "CLOSE",
            "localTradedAt": "2026-12-04T17:15:59-05:00", "symbolCode": "IXIC",
            "closePriceRaw": "24186.78", "compareToPreviousClosePriceRaw": "-586.24",
            "fluctuationsRatioRaw": "-2.37"}], "time": "20261207001738"})
    }

    fn fut_body() -> Value {
        json!({"pollingInterval": 70000, "datas": [{
            "itemCode": "FUT", "stockName": "코스피 200 선물",
            "stockExchangeType": {"code": "KS", "delayTime": 0, "startTime": "0900", "endTime": "1530"},
            "closePrice": "812.85", "compareToPreviousClosePrice": "-46.15",
            "compareToPreviousPrice": {"code": "5", "text": "하락", "name": "FALLING"},
            "fluctuationsRatio": "-5.37", "marketStatus": "CLOSE",
            "localTradedAt": "2026-12-04T15:34:59+09:00", "symbolCode": "FUT",
            "closePriceRaw": "812.85", "compareToPreviousClosePriceRaw": "-46.15",
            "fluctuationsRatioRaw": "-5.37"}], "time": "20261207001809"})
    }

    // From api.stock.naver.com/marketindex/exchange/FX_USDKRW and FX_JPYKRW.
    fn fx_body(code: &str) -> Value {
        let (name, full, price, change, pct, sign) = if code == "JPY" {
            ("일본 JPY", json!("일본 JPY 100"), "822.00", "0.51", "0.06", ("2", "RISING"))
        } else {
            ("미국 USD", Value::Null, "1,321.00", "0.00", "0.00", ("3", "UNCHANGED"))
        };
        json!({"exchangeInfo": {
            "stockExchangeType": {"code": "HANA", "delayTime": 0, "startTime": "", "endTime": ""},
            "categoryType": "exchange", "reutersCode": format!("FX_{code}KRW"), "symbolCode": code,
            "name": name, "fullName": full, "description": "하나은행 고시회차",
            "localTradedAt": "2026-12-06T17:35:49+09:00", "closePrice": price,
            "fluctuations": change, "fluctuationsRatio": pct,
            "fluctuationsType": {"code": sign.0, "name": sign.1},
            "marketStatus": "OPEN", "priceDataType": "NOTICE_ROUND", "unit": "KRW",
            "calcPrice": price.replace(',', "")},
            "nationTypeCode": "KOR"})
    }

    #[test]
    fn parses_live_index_and_futures_responses() {
        let q = parse_quote(&kospi_body()).unwrap();
        assert_eq!((q.name.as_str(), q.price, q.change, q.change_pct), ("코스피", 5241.55, -276.72, -5.01));
        assert_eq!(q.currency, "");
        // US indices name themselves with indexName.
        let q = parse_quote(&ixic_body()).unwrap();
        assert_eq!((q.name.as_str(), q.price, q.change, q.change_pct), ("나스닥 종합", 24186.78, -586.24, -2.37));
        let q = parse_quote(&fut_body()).unwrap();
        assert_eq!((q.name.as_str(), q.price, q.change, q.change_pct), ("코스피 200 선물", 812.85, -46.15, -5.37));
        // Futures responses (NQcv1) name themselves with futuresName.
        let mut nq = fut_body();
        let d = nq["datas"][0].as_object_mut().unwrap();
        d.remove("stockName");
        d.insert("futuresName".into(), json!("나스닥 100 선물"));
        assert_eq!(parse_quote(&nq).unwrap().name, "나스닥 100 선물");
    }

    #[test]
    fn parses_live_exchange_rate_responses() {
        assert_eq!(
            parse_market_index(&fx_body("USD"), Market::Fx).unwrap(),
            RawQuote {
                name: "미국 USD".into(),
                price: 1321.0,
                change: 0.0,
                change_pct: 0.0,
                currency: "KRW".into(),
                delay_minutes: 0,
                session: None,
            }
        );
        // The yen rate is per 100 yen, which only fullName says.
        assert_eq!(
            parse_market_index(&fx_body("JPY"), Market::Fx).unwrap(),
            RawQuote {
                name: "일본 JPY 100".into(),
                price: 822.0,
                change: 0.51,
                change_pct: 0.06,
                currency: "KRW".into(),
                delay_minutes: 0,
                session: None,
            }
        );
        // Falling rates go down by the sign code whether or not the amount carries a minus.
        let mut down = fx_body("JPY");
        down["exchangeInfo"]["fluctuationsType"]["code"] = json!("5");
        let q = parse_market_index(&down, Market::Fx).unwrap();
        assert_eq!((q.change, q.change_pct), (-0.51, -0.06));
        // Changed shapes are format errors.
        assert!(matches!(parse_market_index(&json!({"datas": []}), Market::Fx), Err(Failure::Format(_))));
        for key in ["closePrice", "fluctuations", "fluctuationsRatio"] {
            let mut body = fx_body("USD");
            let d = body["exchangeInfo"].as_object_mut().unwrap();
            d.remove(key);
            d.remove("calcPrice");
            assert!(matches!(parse_market_index(&body, Market::Fx), Err(Failure::Format(m)) if m.contains(key)), "{key}");
        }
    }

    // Trimmed from live ac.stock.naver.com/ac?q=...&target=stock,index,marketindicator responses
    // for "삼성", "엔비디아", "나스닥", "달러", "코스피", "SPY", "SCHD", "BRK" and "WTI" (2026-12-07).
    fn search_body() -> Value {
        let item = |code: &str, name: &str, type_code: &str, reuters: &str, category: &str| {
            json!({"code": code, "name": name, "typeCode": type_code, "reutersCode": reuters,
                   "category": category, "hasDiscussion": true})
        };
        json!({"query": "x", "items": [
            item("005930", "삼성전자", "KOSPI", "005930", "stock"),
            item("0126Z0", "삼성에피스홀딩스", "KOSPI", "0126Z0", "stock"),
            item("NVDA", "엔비디아", "NASDAQ", "NVDA.O", "stock"),
            item("DG", "달러 제너럴", "NYSE", "DG", "stock"),
            item("SPY", "State Street SPDR S&P 500 ETF Trust", "AMEX", "SPY", "stock"),
            item("SPYA", "Twin Oak Endure ETF", "AMEX", "SPYA.K", "stock"),
            item("SCHD", "Schwab US Dividend Equity ETF", "AMEX", "SCHD.K", "stock"),
            item("BRK B", "버크셔 해서웨이 Class B", "NYSE", "BRKb", "stock"),
            item("IXIC", "나스닥 종합", "WORLD_INDEX", ".IXIC", "index"),
            item("NDX", "나스닥 100", "WORLD_INDEX", ".NDX", "index"),
            item("NQcv1", "나스닥 100 선물", "WORLD_FUTURES", "NQcv1", "index"),
            item("CLcv1", "WTI", "energy", "CLcv1", "marketindicator"),
            item("KOSPI", "코스피", "INDEX", "KOSPI", "index"),
            item("KPI200", "코스피 200", "INDEX", "KPI200", "index"),
            item("FUT", "코스피 200 선물", "FUTURES", "FUT", "index"),
            item("USD", "미국 USD", "exchange", "FX_USDKRW", "marketindicator"),
            item("DXY", "달러인덱스", "exchange", ".DXY", "marketindicator"),
            item("USDJPY", "달러/일본 엔", "exchangeWorld", "USDJPY", "marketindicator"),
        ]})
    }

    #[test]
    fn search_keeps_only_symbols_a_tile_can_show() {
        let hit = |market: &str, symbol: &str, name: &str| SearchHit {
            market: market.into(),
            symbol: symbol.into(),
            name: name.into(),
        };
        assert_eq!(
            parse_search(&search_body()).unwrap(),
            vec![
                hit("krx", "005930", "삼성전자"),
                hit("krx", "0126Z0", "삼성에피스홀딩스"),
                hit("nas", "NVDA", "엔비디아"),
                hit("nys", "DG", "달러 제너럴"),
                hit("ams", "SPY", "State Street SPDR S&P 500 ETF Trust"),
                // NYSE Arca ETFs are stored by Reuters code; the quote API answers empty for "SCHD".
                hit("ams", "SPYA.K", "Twin Oak Endure ETF"),
                hit("ams", "SCHD.K", "Schwab US Dividend Equity ETF"),
                hit("uidx", "IXIC", "나스닥 종합"),
                hit("ufut", "NQ", "나스닥 100 선물"),
                hit("energy", "CL", "WTI"),
                hit("kidx", "KOSPI", "코스피"),
                hit("kfut", "FUT", "코스피 200 선물"),
                hit("fx", "USDKRW", "미국 USD"),
            ]
        );
        assert_eq!(
            Ticker::parse("ams", "SCHD.K").unwrap().url(),
            (QUOTE_HOST, "/api/realtime/worldstock/stock/SCHD.K".to_string())
        );
        assert_eq!(parse_search(&json!({"query": "zz", "items": []})).unwrap(), vec![]);
        assert!(matches!(parse_search(&json!({"result": []})), Err(Failure::Format(_))));
    }

    // Trimmed from the live response of api.upbit.com/v1/ticker?markets=KRW-BTC,KRW-ETH
    // (2026-12-07 00:40 KST).
    fn upbit_body() -> Value {
        json!([
            {"market": "KRW-BTC", "trade_date_kst": "20261207", "trade_time_kst": "004004",
             "trade_timestamp": 1796571604831u64, "opening_price": 59357000.0, "trade_price": 64002000.0,
             "prev_closing_price": 59357000.0, "change": "RISE", "change_price": 4645000.0,
             "change_rate": 0.0782553027, "signed_change_price": 4645000.0,
             "signed_change_rate": 0.0782553027, "timestamp": 1796571604886u64},
            {"market": "KRW-ETH", "trade_date_kst": "20261207", "trade_time_kst": "004000",
             "trade_timestamp": 1796571600541u64, "opening_price": 1833000.0, "trade_price": 1974000.0,
             "prev_closing_price": 1833000.0, "change": "RISE", "change_price": 141000.0,
             "change_rate": 0.0769230769, "signed_change_price": 141000.0,
             "signed_change_rate": 0.0769230769, "timestamp": 1796571600764u64}
        ])
    }

    #[test]
    fn parses_live_upbit_tickers() {
        let mut by_symbol = parse_upbit(&upbit_body()).unwrap();
        let btc = by_symbol.remove("BTC").unwrap().unwrap();
        assert_eq!((btc.name.as_str(), btc.price, btc.change, btc.currency.as_str()), ("비트코인", 64002000.0, 4645000.0, "KRW"));
        assert!((btc.change_pct - 7.82553027).abs() < 1e-9);
        let eth = by_symbol.remove("ETH").unwrap().unwrap();
        assert_eq!((eth.name.as_str(), eth.price, eth.change), ("이더리움", 1974000.0, 141000.0));
        assert_eq!(eth.delay_minutes, 0);
        // Falling prices carry the minus in signed_change_*.
        let mut down = upbit_body();
        down[0]["signed_change_price"] = json!(-4645000.0);
        down[0]["signed_change_rate"] = json!(-0.0782553027);
        let btc = parse_upbit(&down).unwrap().remove("BTC").unwrap().unwrap();
        assert!(btc.change < 0.0 && btc.change_pct < 0.0);
        // A missing field fails that symbol only; a non-list body fails the request.
        let mut broken = upbit_body();
        broken[1].as_object_mut().unwrap().remove("trade_price");
        let mut by_symbol = parse_upbit(&broken).unwrap();
        assert!(by_symbol.remove("BTC").unwrap().is_ok());
        assert!(matches!(by_symbol.remove("ETH").unwrap(), Err(Failure::Format(_))));
        assert!(matches!(parse_upbit(&json!({"error": {"name": "404"}})), Err(Failure::Format(_))));
    }

    // Trimmed from the live response of api.stock.naver.com/marketindex/energy/CLcv1 (2026-12-07).
    fn wti_body() -> Value {
        json!({"categoryType": "energy",
            "stockExchangeType": {"code": "NYM", "zoneId": "CST6CDT", "delayTime": 10,
                                  "startTime": "1700", "endTime": "1600"},
            "reutersCode": "CLcv1", "symbolCode": "CL", "name": "WTI", "fullName": "서부텍사스산 원유",
            "delayTime": 10, "delayTimeName": "10분 지연", "localTradedAt": "2026-12-04T16:00:00-06:00",
            "closePrice": "83.15", "fluctuations": "-1.21", "fluctuationsRatio": "-1.43",
            "fluctuationsType": {"code": "5", "text": "하락", "name": "FALLING"},
            "marketStatus": "CLOSE", "priceDataType": "DELAYED_PRICE", "unit": "USD/BBL", "month": "27.01."})
    }

    // Trimmed from the live response of /api/realtime/worldstock/futures/NQcv1 (2026-12-07).
    fn nq_body() -> Value {
        json!({"pollingInterval": 70000, "datas": [{
            "reutersCode": "NQcv1", "futuresName": "나스닥 100 선물",
            "stockExchangeType": {"code": "CME", "zoneId": "CST6CDT", "delayTime": 10,
                                  "startTime": "1700", "endTime": "1600"},
            "closePrice": "26,937.75", "compareToPreviousClosePrice": "-718.75",
            "compareToPreviousPrice": {"code": "5", "text": "하락", "name": "FALLING"},
            "fluctuationsRatio": "-2.60", "marketStatus": "CLOSE",
            "localTradedAt": "2026-12-04T16:00:00-06:00", "symbolCode": "NQcv1",
            "closePriceRaw": "26937.75", "compareToPreviousClosePriceRaw": "-718.75",
            "fluctuationsRatioRaw": "-2.60"}], "time": "20261207001806"})
    }

    #[test]
    fn parses_live_delayed_futures_responses() {
        assert_eq!(
            parse_market_index(&wti_body(), Market::Energy).unwrap(),
            RawQuote {
                name: "WTI".into(),
                price: 83.15,
                change: -1.21,
                change_pct: -1.43,
                currency: "USD/BBL".into(),
                delay_minutes: 10,
                session: None,
            }
        );
        let q = parse_quote(&nq_body()).unwrap();
        assert_eq!((q.name.as_str(), q.price, q.change, q.change_pct), ("나스닥 100 선물", 26937.75, -718.75, -2.6));
        assert_eq!(q.delay_minutes, 10);
        // Realtime sources report no delay.
        assert_eq!(parse_quote(&kospi_body()).unwrap().delay_minutes, 0);
        assert_eq!(to_quote(Market::Energy, parse_market_index(&wti_body(), Market::Energy).unwrap()).delay_minutes, 10);
    }

    // Live response of query1.finance.yahoo.com/v8/finance/chart/NQ=F?interval=1m&range=1d on
    // Sunday 2026-12-20 08:36 UTC (market closed; no bars), trimmed of the trading periods.
    fn yahoo_body(symbol: &str, price: f64, previous: f64) -> Value {
        json!({"chart": {"result": [{"meta": {
            "currency": "USD", "symbol": symbol, "exchangeName": "CME", "isCMEFuture": true,
            "instrumentType": "FUTURE", "regularMarketTime": 1797631199u64, "hasPrePostMarketData": false,
            "gmtoffset": -18000, "timezone": "EST", "exchangeTimezoneName": "America/New_York",
            "regularMarketPrice": price, "regularMarketChangePercent": 1.627,
            "shortName": "Nasdaq 100 Mar 27", "chartPreviousClose": previous, "previousClose": previous,
            "scale": 3, "priceHint": 2, "dataGranularity": "1m", "range": "1d"},
            "indicators": {"quote": [{}]}}], "error": null}})
    }

    #[test]
    fn parses_live_yahoo_futures_responses() {
        // NQ=F: 28,118.25 against 27,668 (Yahoo's own fulldayChange 450.25, 1.627 %).
        assert_eq!(
            parse_yahoo(&yahoo_body("NQ=F", 28118.25, 27668.0), "NQ").unwrap(),
            RawQuote {
                name: "나스닥 100 선물".into(),
                price: 28118.25,
                change: 450.25,
                change_pct: 1.63,
                currency: String::new(),
                delay_minutes: YAHOO_DELAY_MINUTES,
                session: None,
            }
        );
        // CL=F the same minute: 80.69 against 80.91 is -0.22, not -0.2199999.
        let q = parse_yahoo(&yahoo_body("CL=F", 80.69, 80.91), "CL").unwrap();
        assert_eq!((q.name.as_str(), q.price, q.change, q.change_pct), ("WTI 유가", 80.69, -0.22, -0.27));
        // Unchanged has no direction: 0.0, never -0.0.
        let q = parse_yahoo(&yahoo_body("CL=F", 80.91, 80.91), "CL").unwrap();
        assert_eq!((q.change, q.change_pct), (0.0, 0.0));
        assert!(q.change.is_sign_positive() && q.change_pct.is_sign_positive());
        // A future without a Korean name takes Yahoo's short name.
        assert_eq!(parse_yahoo(&yahoo_body("ES=F", 6000.0, 6000.0), "ES").unwrap().name, "Nasdaq 100 Mar 27");
    }

    #[test]
    fn yahoo_change_is_against_previous_close_then_chart_previous_close() {
        // previousClose wins when both are there and differ.
        let mut body = yahoo_body("NQ=F", 28118.25, 27668.0);
        body["chart"]["result"][0]["meta"]["chartPreviousClose"] = json!(27000.0);
        assert_eq!(parse_yahoo(&body, "NQ").unwrap().change, 450.25);
        // interval=1d answers (live, same minute) carry only chartPreviousClose.
        body["chart"]["result"][0]["meta"].as_object_mut().unwrap().remove("previousClose");
        assert_eq!(parse_yahoo(&body, "NQ").unwrap().change, 1118.25);
        // A zero or null previous close, or no price, is a format error naming Yahoo.
        for (key, value) in [("chartPreviousClose", json!(0)), ("chartPreviousClose", Value::Null), ("regularMarketPrice", Value::Null)] {
            let mut broken = body.clone();
            broken["chart"]["result"][0]["meta"][key] = value;
            assert!(matches!(parse_yahoo(&broken, "NQ"), Err(Failure::Format(m)) if m.starts_with("Yahoo Finance")), "{key}");
        }
        // Weekday bars beside the meta are not read.
        let mut weekday = yahoo_body("CL=F", 80.69, 80.91);
        weekday["chart"]["result"][0]["timestamp"] = json!([1797600000u64, 1797600060u64]);
        weekday["chart"]["result"][0]["indicators"] = json!({"quote": [{"close": [80.5, null], "volume": [10, 0]}]});
        assert_eq!(parse_yahoo(&weekday, "CL").unwrap().change, -0.22);
    }

    #[test]
    fn yahoo_errors_are_told_apart() {
        // Live answer for an unknown symbol (with HTTP 404).
        let unknown = json!({"chart": {"result": null, "error": {"code": "Not Found", "description": "No data found, symbol may be delisted"}}});
        assert_eq!(parse_yahoo(&unknown, "ZZ"), Err(Failure::NotFound));
        assert_eq!(parse_yahoo(&json!({"chart": {"result": [], "error": null}}), "NQ"), Err(Failure::NotFound));
        let other = json!({"chart": {"result": null, "error": {"code": "Bad Request", "description": "Invalid input"}}});
        assert_eq!(parse_yahoo(&other, "NQ"), Err(Failure::Api("Yahoo Finance: Invalid input".into())));
        for body in [json!({"finance": {"error": {}}}), json!({"chart": {"result": null, "error": null}}), json!([])] {
            assert!(matches!(parse_yahoo(&body, "NQ"), Err(Failure::Format(m)) if m.starts_with("Yahoo Finance")), "{body}");
        }
        // Statuses: 404 is an unknown symbol, 429 the rate limit; the rest keep their kind and
        // name Yahoo, so a tooltip tells them from Naver's.
        assert_eq!(yahoo_net_failure(NetError::Status(404)), Failure::NotFound);
        assert_eq!(yahoo_net_failure(NetError::Status(429)), Failure::Api("Yahoo Finance: HTTP 429 too many requests".into()));
        assert_eq!(yahoo_net_failure(NetError::Status(503)), Failure::Api("Yahoo Finance: HTTP 503".into()));
        assert_eq!(yahoo_net_failure(NetError::Timeout), Failure::Network("Yahoo Finance: timeout".into()));
        assert!(matches!(yahoo_net_failure(NetError::TooLarge), Failure::Format(_)));
        assert_eq!(net_failure(NetError::Status(404)), Failure::Api("HTTP 404".into()));
        assert_eq!(Failure::NotFound.to_error().kind, ErrorKind::NotFound);
    }

    #[test]
    fn nasdaq_futures_and_wti_keep_their_tile_names_and_units() {
        let nq = to_quote(Market::Ufut, parse_yahoo(&yahoo_body("NQ=F", 28118.25, 27668.0), "NQ").unwrap());
        assert_eq!((nq.name.as_str(), nq.currency.as_str(), nq.decimals, nq.delay_minutes), ("나스닥 100 선물", "", 2, 10));
        assert_eq!(nq.session, None);
        let cl = to_quote(Market::Energy, parse_yahoo(&yahoo_body("CL=F", 80.69, 80.91), "CL").unwrap());
        assert_eq!((cl.name.as_str(), cl.currency.as_str(), cl.decimals), ("WTI 유가", "USD/BBL", 2));
        // The stored settings route to Yahoo, every other market stays where it was.
        for (market, symbol) in [("ufut", "NQ"), ("energy", "CL")] {
            let t = Ticker::parse(market, symbol).unwrap();
            assert!(t.market.from_yahoo() && t.url().0 == YAHOO_HOST, "{market}:{symbol}");
        }
        for (market, symbol, host) in [
            ("krx", "005930", QUOTE_HOST),
            ("nas", "AAPL", QUOTE_HOST),
            ("kidx", "KOSPI", QUOTE_HOST),
            ("kfut", "FUT", QUOTE_HOST),
            ("uidx", "IXIC", QUOTE_HOST),
            ("fx", "USDKRW", MARKET_INDEX_HOST),
            ("crypto", "BTC", UPBIT_HOST),
        ] {
            let t = Ticker::parse(market, symbol).unwrap();
            assert!(!t.market.from_yahoo() && t.url().0 == host, "{market}:{symbol}");
        }
        assert_eq!(cache_key("ufut", "nq"), "ufut:NQ");
        assert_eq!(cache_key("energy", "CL"), "energy:CL");
    }

    #[test]
    fn globex_futures_and_crypto_sessions() {
        // Winter: Central = UTC-6. Sunday 2026-12-06 17:00 CT = Sunday 23:00 UTC.
        assert!(!session_open(Market::Ufut, utc(2026, 12, 6, 22, 59)));
        assert!(session_open(Market::Ufut, utc(2026, 12, 6, 23, 0)));
        // Daily break: Monday 16:10-17:00 CT = 22:10-23:00 UTC.
        assert!(session_open(Market::Energy, utc(2026, 12, 7, 22, 9)));
        assert!(!session_open(Market::Energy, utc(2026, 12, 7, 22, 10)));
        assert!(session_open(Market::Energy, utc(2026, 12, 7, 23, 0)));
        // Friday 16:10 CT closes the week; Saturday stays closed.
        assert!(session_open(Market::Ufut, utc(2026, 12, 11, 22, 9)));
        assert!(!session_open(Market::Ufut, utc(2026, 12, 11, 22, 10)));
        assert!(!session_open(Market::Ufut, utc(2026, 12, 12, 18, 0)));
        // Summer: Central = UTC-5, Sunday 2026-07-12 17:00 CT = 22:00 UTC.
        assert!(session_open(Market::Ufut, utc(2026, 7, 12, 22, 0)));
        assert!(!session_open(Market::Ufut, utc(2026, 7, 12, 21, 59)));
        // Crypto never closes.
        assert!(session_open(Market::Crypto, utc(2026, 12, 12, 18, 0)));
    }

    #[test]
    fn percent_encodes_utf8_queries() {
        assert_eq!(percent_encode("AAPL"), "AAPL");
        assert_eq!(percent_encode("삼성"), "%EC%82%BC%EC%84%B1");
        assert_eq!(percent_encode("S&P 500"), "S%26P%20500");
        assert_eq!(percent_encode("a/b?c=d#e"), "a%2Fb%3Fc%3Dd%23e");
    }

    #[test]
    fn closed_schedule_is_pulled_in_when_the_session_opens() {
        let now = Instant::now();
        let mut e = Entry {
            ticker: Ticker { market: Market::Krx, symbol: "005930".into() },
            state: TileState::default(),
            watched_until: now + WATCH_TTL,
            next_due: now + CLOSED_INTERVAL,
            failures: 0,
            attempted_open: false,
        };
        assert!(!e.is_due(now, false));
        assert!(e.is_due(now, true));
        e.attempted_open = true;
        assert!(!e.is_due(now, true));
        e.attempted_open = false;
        e.failures = 2;
        assert!(!e.is_due(now, true));
    }

    // Live call, run on demand: cargo test -- --ignored live_quotes --nocapture
    #[test]
    #[ignore]
    fn live_quotes() {
        for (market, symbol) in [("ufut", "NQ"), ("energy", "CL"), ("krx", "005930"), ("krx", "069500"), ("nas", "NVDA"), ("nys", "KO")] {
            let quote = fetch_quote(&Ticker::parse(market, symbol).unwrap()).unwrap();
            println!("{market}:{symbol} {}", serde_json::to_string(&quote).unwrap());
            assert!(quote.price > 0.0);
        }
        let crypto = [Ticker::parse("crypto", "BTC").unwrap(), Ticker::parse("crypto", "ETH").unwrap()];
        for quote in fetch_crypto(&crypto) {
            let quote = quote.unwrap();
            println!("crypto {}", serde_json::to_string(&quote).unwrap());
            assert!(quote.price > 0.0);
        }
    }

    // Live call, run on demand: cargo test -- --ignored live_search --nocapture
    #[test]
    #[ignore]
    fn live_search() {
        let hits = search("삼성").unwrap();
        println!("{hits:?}");
        assert!(hits.iter().any(|h| h.market == "krx" && h.symbol == "005930"));
    }

    // Shaped after KO (NYSE) on the polling host, 2026-12-07: Friday's close 95.72 on top, the
    // overnight block (95.87 at 23:08:33 ET, live 13:42 KST), then no block from the 04:00 ET
    // pre-market until its first trade (null live 18:11-18:23 KST, PRE_MARKET at 04:32:13 ET).
    fn ko_body(block: Value) -> Value {
        json!({"pollingInterval": 7000, "datas": [{
            "reutersCode": "KO", "symbolCode": "KO", "stockName": "코카콜라",
            "closePrice": "95.72", "compareToPreviousClosePrice": "0.40",
            "compareToPreviousPrice": {"code": "2", "text": "상승", "name": "RISING"},
            "fluctuationsRatio": "0.42", "marketStatus": "CLOSE",
            "localTradedAt": "2026-12-04T16:00:00-05:00",
            "overMarketPriceInfo": block,
            "currencyType": {"code": "USD", "text": "US dollar", "name": "USD"}}]})
    }

    fn ko_overnight_block() -> Value {
        json!({"tradingSessionType": "OVERNIGHT", "overMarketStatus": "OPEN", "overPrice": "95.87",
            "compareToPreviousPrice": {"code": "2", "text": "상승", "name": "RISING"},
            "compareToPreviousClosePrice": "0.15", "fluctuationsRatio": "0.16",
            "localTradedAt": "2026-12-06T23:08:33-05:00"})
    }

    fn micros(text: &str) -> i64 {
        iso_micros(text).unwrap()
    }

    #[test]
    fn extended_price_stays_while_the_block_is_missing() {
        let overnight = stock_quote(Market::Nys, &ko_body(ko_overnight_block())).unwrap();
        assert_eq!((overnight.price, overnight.session), (95.87, Some(Session::Overnight)));
        assert_eq!(overnight.traded_at, Some(micros("2026-12-06T23:08:33-05:00")));

        // Pre-market with no block yet: the overnight quote stays, label and fetch time included.
        let pre = stock_quote(Market::Nys, &ko_body(Value::Null)).unwrap();
        assert_eq!((pre.price, pre.session, pre.block_missing), (95.72, None, true));
        let now = micros("2026-12-07T04:23:12-05:00");
        let kept = keep_extended(Some(&overnight), pre.clone(), now);
        assert_eq!(kept, overnight);
        // It keeps staying on the next polls, and an absent block counts as missing too.
        let mut absent = ko_body(Value::Null);
        absent["datas"][0].as_object_mut().unwrap().remove("overMarketPriceInfo");
        let absent = stock_quote(Market::Nys, &absent).unwrap();
        assert_eq!(keep_extended(Some(&kept), absent, now + 60_000_000), overnight);

        // The first pre-market trade replaces it as usual.
        let mut first = ko_overnight_block();
        first["tradingSessionType"] = json!("PRE_MARKET");
        first["overPrice"] = json!("95.95");
        first["localTradedAt"] = json!("2026-12-07T04:25:00-05:00");
        let first = stock_quote(Market::Nys, &ko_body(first)).unwrap();
        assert_eq!(keep_extended(Some(&kept), first.clone(), now), first);
    }

    #[test]
    fn opened_regular_session_takes_over_from_a_kept_extended_price() {
        let overnight = stock_quote(Market::Nys, &ko_body(ko_overnight_block())).unwrap();
        let mut open = ko_body(Value::Null);
        open["datas"][0]["marketStatus"] = json!("OPEN");
        open["datas"][0]["closePrice"] = json!("96.00");
        open["datas"][0]["localTradedAt"] = json!("2026-12-07T09:31:00-05:00");
        let open = stock_quote(Market::Nys, &open).unwrap();
        let q = keep_extended(Some(&overnight), open, micros("2026-12-07T09:31:05-05:00"));
        assert_eq!((q.price, q.session), (96.00, None));
    }

    #[test]
    fn old_extended_prices_and_present_blocks_are_not_kept() {
        let overnight = stock_quote(Market::Nys, &ko_body(ko_overnight_block())).unwrap();
        let pre = stock_quote(Market::Nys, &ko_body(Value::Null)).unwrap();
        // More than 12 hours after its trade the extended price gives way to the regular close.
        let at = micros("2026-12-06T23:08:33-05:00");
        assert_eq!(keep_extended(Some(&overnight), pre.clone(), at + KEEP_EXTENDED_FOR_MICROS).session, Some(Session::Overnight));
        assert_eq!(keep_extended(Some(&overnight), pre.clone(), at + KEEP_EXTENDED_FOR_MICROS + 1), pre);
        // Without the extended trade's time nothing is kept, and an open regular session without
        // a time to compare takes over.
        let untimed = Quote { traded_at: None, ..overnight.clone() };
        assert_eq!(keep_extended(Some(&untimed), pre.clone(), at), pre);
        let open_untimed = Quote { traded_at: None, regular_open: true, ..pre.clone() };
        assert_eq!(keep_extended(Some(&overnight), open_untimed.clone(), at), open_untimed);
        // A block that is there but closed leaves the regular price, as in 0.3.5.
        let mut closed = ko_overnight_block();
        closed["overMarketStatus"] = json!("CLOSE");
        let closed = stock_quote(Market::Nys, &ko_body(closed)).unwrap();
        assert_eq!(keep_extended(Some(&overnight), closed.clone(), at), closed);
        // Nothing to keep: a regular quote before, or no quote at all.
        assert_eq!(keep_extended(Some(&pre), pre.clone(), at), pre);
        assert_eq!(keep_extended(None, pre.clone(), at), pre);
    }

    #[test]
    fn nxt_keeps_its_after_market_price_without_a_block_but_not_over_the_krx_open() {
        let after = stock_quote(Market::Krx, &krx_after_market_body()).unwrap();
        assert_eq!(after.session, Some(Session::After));
        // A null block during the after-market: 15:41 is newer than the 15:30 close, so it stays.
        let mut gone = krx_after_market_body();
        gone["datas"][0]["overMarketPriceInfo"] = Value::Null;
        let gone = stock_quote(Market::Krx, &gone).unwrap();
        assert_eq!(keep_extended(Some(&after), gone, micros("2026-12-07T15:45:00+09:00")), after);
        // Before the KRX open the top-level time follows the response, so it is later than any
        // trade; a pre-market block gone missing then still keeps its price (PREOPEN, live 08:52).
        let pre = stock_quote(Market::Krx, &krx_pre_market_body()).unwrap();
        let mut preopen = krx_pre_market_body();
        preopen["datas"][0]["overMarketPriceInfo"] = Value::Null;
        preopen["datas"][0]["localTradedAt"] = json!("2026-12-07T08:20:00.000000+09:00");
        let preopen = stock_quote(Market::Krx, &preopen).unwrap();
        assert!(preopen.traded_at > pre.traded_at && !preopen.regular_open);
        assert_eq!(keep_extended(Some(&pre), preopen, micros("2026-12-07T08:20:00+09:00")), pre);
        // 0.3.5's rule still wins while the block is there: at 09:00:13 the open KRX session drops
        // the stale 08:50 pre-market block, whatever was shown before.
        let opening = stock_quote(Market::Krx, &krx_opening_body()).unwrap();
        let q = keep_extended(Some(&pre), opening, micros("2026-12-07T09:00:13+09:00"));
        assert_eq!((q.price, q.session), (193500.0, None));
        // And a null block once the KRX session trades newer than the kept pre-market price.
        let mut open = krx_opening_body();
        open["datas"][0]["overMarketPriceInfo"] = Value::Null;
        let open = stock_quote(Market::Krx, &open).unwrap();
        let q = keep_extended(Some(&pre), open, micros("2026-12-07T09:00:30+09:00"));
        assert_eq!((q.price, q.session), (193500.0, None));
    }

    #[test]
    fn a_closed_day_with_a_newer_close_takes_over_from_a_kept_extended_price() {
        // KRX: the pre-market price kept through a gap, then the day's CLOSE response (its time is
        // the 20:00 session end, as in krx_body) with no block: the close wins.
        let pre = stock_quote(Market::Krx, &krx_pre_market_body()).unwrap();
        let mut closed = krx_pre_market_body();
        closed["datas"][0]["overMarketPriceInfo"] = Value::Null;
        closed["datas"][0]["marketStatus"] = json!("CLOSE");
        closed["datas"][0]["closePrice"] = json!("190,900");
        closed["datas"][0]["closePriceRaw"] = json!("190900");
        closed["datas"][0]["localTradedAt"] = json!("2026-12-07T20:00:00+09:00");
        let closed = stock_quote(Market::Krx, &closed).unwrap();
        assert!(closed.regular_closed && !closed.regular_open);
        let q = keep_extended(Some(&pre), closed, micros("2026-12-07T20:05:00+09:00"));
        assert_eq!((q.price, q.session), (190900.0, None));
        // US: a kept pre-market price gives way to the 16:00 close of the same day...
        let mut us_pre = ko_overnight_block();
        us_pre["tradingSessionType"] = json!("PRE_MARKET");
        us_pre["localTradedAt"] = json!("2026-12-07T09:29:00-05:00");
        let us_pre = stock_quote(Market::Nys, &ko_body(us_pre)).unwrap();
        let mut us_closed = ko_body(Value::Null);
        us_closed["datas"][0]["localTradedAt"] = json!("2026-12-07T16:00:00-05:00");
        let us_closed = stock_quote(Market::Nys, &us_closed).unwrap();
        let evening = micros("2026-12-07T17:00:00-05:00");
        assert_eq!(keep_extended(Some(&us_pre), us_closed.clone(), evening), us_closed);
        // ...but an after-market price newer than the close stays, and so does the overnight price
        // against the previous trading day's close (as in extended_price_stays_while_the_block_is_missing).
        let mut us_after = ko_overnight_block();
        us_after["tradingSessionType"] = json!("AFTER_MARKET");
        us_after["localTradedAt"] = json!("2026-12-07T19:59:00-05:00");
        let us_after = stock_quote(Market::Nys, &ko_body(us_after)).unwrap();
        assert_eq!(keep_extended(Some(&us_after), us_closed.clone(), micros("2026-12-07T20:30:00-05:00")), us_after);
        // A closed day without a time decides nothing.
        let untimed = Quote { traded_at: None, ..us_closed };
        assert_eq!(keep_extended(Some(&us_pre), untimed, evening), us_pre);
    }
}
