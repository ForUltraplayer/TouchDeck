// @file net.rs
// @brief Blocking WinHTTP GET for the network tiles. Host, port, TLS, proxy use, timeouts,
//        redirects, extra headers and the body size cap are chosen per call; the caller owns
//        any policy about which hosts may be asked.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetStatusCallback, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
    WINHTTP_CALLBACK_STATUS_CONNECTED_TO_SERVER, WINHTTP_CALLBACK_STATUS_REQUEST_SENT,
    WINHTTP_CALLBACK_STATUS_SENDING_REQUEST, WINHTTP_DISABLE_COOKIES,
    WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_AUTOLOGON_POLICY,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const ERROR_WINHTTP_TIMEOUT: u32 = 12002;
// WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT: wait for the response headers (90 s by default).
const OPTION_RECEIVE_RESPONSE_TIMEOUT: u32 = 7;

pub struct Get<'a> {
    pub host: &'a str,
    pub port: u16,
    /// Path and query, already percent-encoded.
    pub path: &'a str,
    pub secure: bool,
    /// false = never use a proxy, not even the system one.
    pub use_proxy: bool,
    pub follow_redirects: bool,
    /// true = WinHTTP's default logon policy, so a proxy or intranet server may get the Windows
    /// logon; false = never answer an auth challenge with it, only explicit headers are sent.
    pub windows_logon: bool,
    /// From the call until the TCP connection stands (name resolution included).
    pub connect_timeout: Duration,
    /// Deadline for the whole request, from the call to the last body byte.
    pub total_timeout: Duration,
    pub max_bytes: usize,
    /// Extra request headers, each line ending in "\r\n".
    pub headers: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NetError {
    /// The server could not be reached: refused, unresolved, connect timeout, or the request
    /// could not be sent.
    Connect(String),
    /// Connected, but the response did not complete before the deadline.
    Timeout,
    /// The request went out, then the answer broke off: the server closed or reset the
    /// connection, or sent something that is not HTTP. Something listens there.
    Dropped(String),
    /// Any status other than 200 (redirects too when they are not followed).
    Status(u32),
    TooLarge,
}

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

// The notifications that prove the server took the connection. WinHTTP reuses an idle keep-alive
// connection to the same server, even across session handles, and then reports no new connect:
// sending the request on it is the proof instead.
const CONNECTED_NOTIFICATIONS: u32 = WINHTTP_CALLBACK_STATUS_CONNECTED_TO_SERVER
    | WINHTTP_CALLBACK_STATUS_SENDING_REQUEST
    | WINHTTP_CALLBACK_STATUS_REQUEST_SENT;

// WinHTTP calls this on the requesting thread in synchronous mode; `context` is the request's
// `connected` flag, which outlives the request handle.
unsafe extern "system" fn on_status(_: *mut core::ffi::c_void, context: usize, status: u32, _: *mut core::ffi::c_void, _: u32) {
    if status & CONNECTED_NOTIFICATIONS != 0 && context != 0 {
        (*(context as *const AtomicBool)).store(true, Ordering::Release);
    }
}

fn is_timeout(e: &windows::core::Error) -> bool {
    e.code() == windows::core::HRESULT::from_win32(ERROR_WINHTTP_TIMEOUT)
}

struct Owned {
    host: String,
    port: u16,
    path: String,
    secure: bool,
    use_proxy: bool,
    follow_redirects: bool,
    windows_logon: bool,
    connect_ms: i32,
    timeout_ms: i32,
    max_bytes: usize,
    headers: String,
}

/// Runs the request on its own thread and keeps the deadlines here. WinHTTP's own timeouts did
/// not hold at these values on Windows 11 (measured 2026-12-07): a refused loopback connect took
/// about 2 s of SYN retries whatever the connect timeout, and a server that accepted but never
/// answered held a 1 s request for 2 to 4 s. A request past its deadline is left to finish on
/// its thread, bounded by WinHTTP's own timeouts; its result is dropped.
pub fn get(req: &Get) -> Result<Vec<u8>, NetError> {
    let start = Instant::now();
    let ms = |d: Duration| d.as_millis().clamp(1, i32::MAX as u128) as i32;
    let owned = Owned {
        host: req.host.into(),
        port: req.port,
        path: req.path.into(),
        secure: req.secure,
        use_proxy: req.use_proxy,
        follow_redirects: req.follow_redirects,
        windows_logon: req.windows_logon,
        connect_ms: ms(req.connect_timeout),
        timeout_ms: ms(req.total_timeout),
        max_bytes: req.max_bytes,
        headers: req.headers.into(),
    };
    // Set once the TCP connection stands. A server that takes the request but stays silent keeps
    // WinHttpSendRequest from returning, so the connect callback is what tells the two apart.
    let connected = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let flag = Arc::clone(&connected);
    thread::Builder::new()
        .name("touchdeck-http".into())
        .spawn(move || {
            let _ = tx.send(get_blocking(&owned, &flag));
        })
        .map_err(|e| NetError::Connect(e.to_string()))?;
    let connect_by = start + req.connect_timeout;
    let deadline = start + req.total_timeout;
    loop {
        let until = if connected.load(Ordering::Acquire) { deadline } else { connect_by.min(deadline) };
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Disconnected) => return Err(NetError::Connect("request thread ended".into())),
            Err(RecvTimeoutError::Timeout) if !connected.load(Ordering::Acquire) => {
                return Err(NetError::Connect("connect timeout".into()))
            }
            Err(RecvTimeoutError::Timeout) if Instant::now() >= deadline => return Err(NetError::Timeout),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn get_blocking(req: &Owned, connected: &AtomicBool) -> Result<Vec<u8>, NetError> {
    let ms = req.timeout_ms;
    let connect = |what: &str, e: windows::core::Error| NetError::Connect(format!("{what}: {}", e.message()));
    // Once the server has taken the connection, a timeout means it did not answer and anything
    // else that it broke off. A server that reads the request and closes is reported by
    // WinHttpSendRequest or WinHttpReceiveResponse depending on timing, so the `connected` flag
    // decides, not the call. A stopped server never counts as connected: WinHTTP connects anew
    // rather than reuse a connection the server closed, and that connect fails (data.rs test
    // a_dropped_answer_is_told_from_a_stopped_server, 2026-12-08). WinHTTP's own error texts are
    // not in the system message table, hence the code.
    let receive = |what: &str, e: windows::core::Error| {
        if is_timeout(&e) {
            NetError::Timeout
        } else {
            NetError::Dropped(format!("{what}: {:#010X} {}", e.code().0, e.message()).trim_end().to_string())
        }
    };
    unsafe {
        let ua = HSTRING::from(format!("TouchDeck/{}", env!("CARGO_PKG_VERSION")));
        let access = if req.use_proxy {
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY
        } else {
            WINHTTP_ACCESS_TYPE_NO_PROXY
        };
        let session = Handle(WinHttpOpen(&ua, access, None, None, 0));
        if session.0.is_null() {
            return Err(NetError::Connect("WinHttpOpen failed".into()));
        }
        // Only a backstop for a request the caller already gave up on; see `get`. Name resolution
        // and connect each get the connect limit, sending and receiving the whole one.
        let _ = WinHttpSetTimeouts(session.0, req.connect_ms, req.connect_ms, ms, ms);

        let conn = Handle(WinHttpConnect(session.0, &HSTRING::from(req.host.as_str()), req.port, 0));
        if conn.0.is_null() {
            return Err(NetError::Connect("WinHttpConnect failed".into()));
        }
        let flags = if req.secure { WINHTTP_FLAG_SECURE } else { Default::default() };
        let request = Handle(WinHttpOpenRequest(
            conn.0,
            &HSTRING::from("GET"),
            &HSTRING::from(req.path.as_str()),
            None,
            None,
            std::ptr::null(),
            flags,
        ));
        if request.0.is_null() {
            return Err(NetError::Connect("WinHttpOpenRequest failed".into()));
        }
        let mut disabled = WINHTTP_DISABLE_COOKIES;
        if !req.follow_redirects {
            disabled |= WINHTTP_DISABLE_REDIRECTS;
        }
        // A refused redirect or logon block must stop the request, not let it go out without one;
        // the cookie switch alone is not worth failing over.
        let features = WinHttpSetOption(Some(request.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&disabled.to_le_bytes()));
        if !req.follow_redirects {
            features.map_err(|e| connect("WinHttpSetOption(disable redirects)", e))?;
        }
        if !req.windows_logon {
            WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_AUTOLOGON_POLICY,
                Some(&WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH.to_le_bytes()),
            )
            .map_err(|e| connect("WinHttpSetOption(autologon policy)", e))?;
        }
        let _ = WinHttpSetOption(Some(request.0), OPTION_RECEIVE_RESPONSE_TIMEOUT, Some(&(ms as u32).to_le_bytes()));

        let headers = HSTRING::from(format!("Accept: application/json\r\n{}", req.headers));
        WinHttpSetStatusCallback(request.0, Some(on_status), CONNECTED_NOTIFICATIONS, 0);
        let context = connected as *const AtomicBool as usize;
        WinHttpSendRequest(request.0, Some(headers.as_wide()), None, 0, 0, context).map_err(|e| {
            if connected.load(Ordering::Acquire) {
                receive("WinHttpSendRequest", e)
            } else {
                connect("WinHttpSendRequest", e)
            }
        })?;
        connected.store(true, Ordering::Release);
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|e| receive("WinHttpReceiveResponse", e))?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        // Without a status there is no answer to judge; HTTP 0 would read as a server's verdict.
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some(&mut status as *mut _ as *mut _),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|e| receive("WinHttpQueryHeaders", e))?;
        if status != 200 {
            return Err(NetError::Status(status));
        }

        let mut out = Vec::new();
        let mut buf = vec![0u8; 65536];
        loop {
            let mut avail: u32 = 0;
            WinHttpQueryDataAvailable(request.0, &mut avail).map_err(|e| receive("WinHttpQueryDataAvailable", e))?;
            if avail == 0 {
                break;
            }
            let chunk = (avail as usize).min(buf.len());
            let mut read = 0u32;
            WinHttpReadData(request.0, buf.as_mut_ptr() as *mut _, chunk as u32, &mut read)
                .map_err(|e| receive("WinHttpReadData", e))?;
            if read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
            if out.len() > req.max_bytes {
                return Err(NetError::TooLarge);
            }
        }
        Ok(out)
    }
}

