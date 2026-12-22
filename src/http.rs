use std::ffi::c_void;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL, WINHTTP_PROTOCOL_FLAG_HTTP2,
    WINHTTP_QUERY_CONTENT_TYPE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Cooperative + immediate-handle-close cancellation token for blocking WinHTTP calls.
#[derive(Clone, Default)]
pub struct CancelToken {
    inner: Arc<CancelInner>,
}

#[derive(Default)]
struct CancelInner {
    cancelled: AtomicBool,
    active_req: Mutex<usize>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    pub fn abort(&self) {
        self.inner.cancelled.store(true, Ordering::Release);
        if let Ok(mut slot) = self.inner.active_req.lock()
            && *slot != 0
        {
            let h = *slot as *mut c_void;
            *slot = 0;
            // SAFETY: Taking ownership of the active handle ensures `WinHttpCloseHandle` runs once
            // and immediately unblocks any in-flight WinHTTP I/O call.
            unsafe {
                let _ = WinHttpCloseHandle(h);
            }
        }
    }

    fn attach(&self, handle: *mut c_void) -> bool {
        let Ok(mut slot) = self.inner.active_req.lock() else {
            return false;
        };
        if self.inner.cancelled.load(Ordering::Acquire) {
            return false;
        }
        *slot = handle as usize;
        true
    }

    /// Returns `true` if the caller still owns closing the handle, `false` if `abort()` already closed it.
    fn detach(&self, handle: *mut c_void) -> bool {
        let Ok(mut slot) = self.inner.active_req.lock() else {
            return true;
        };
        if *slot == handle as usize {
            *slot = 0;
            true
        } else {
            false
        }
    }
}

struct HandleGuard {
    handle: *mut c_void,
    cancel: Option<CancelToken>,
}

impl HandleGuard {
    fn new(handle: *mut c_void) -> Self {
        Self {
            handle,
            cancel: None,
        }
    }

    fn with_cancel(handle: *mut c_void, cancel: Option<&CancelToken>) -> Result<Self, String> {
        if let Some(tok) = cancel {
            if !tok.attach(handle) {
                // SAFETY: Handle was just created and never exposed elsewhere.
                unsafe {
                    let _ = WinHttpCloseHandle(handle);
                }
                return Err("request cancelled".to_string());
            }
            Ok(Self {
                handle,
                cancel: Some(tok.clone()),
            })
        } else {
            Ok(Self {
                handle,
                cancel: None,
            })
        }
    }
}

impl Drop for HandleGuard {
    fn drop(&mut self) {
        let should_close = match &self.cancel {
            Some(tok) => tok.detach(self.handle),
            None => true,
        };
        if should_close && !self.handle.is_null() {
            // SAFETY: Handle ownership was verified via `detach` or exclusive ownership.
            unsafe {
                let _ = WinHttpCloseHandle(self.handle);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub is_https: bool,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

pub fn parse_url(raw: &str) -> Result<ParsedUrl, String> {
    let trimmed = raw.trim();
    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let (is_https, rest) = if let Some(r) = without_fragment.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = without_fragment.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!("unsupported URL scheme in '{trimmed}'"));
    };

    let (authority, path_and_query) = match rest.find(['/', '?']) {
        Some(idx) => {
            let (a, p) = rest.split_at(idx);
            let pq = if p.starts_with('?') {
                format!("/{p}")
            } else {
                p.to_string()
            };
            (a, pq)
        }
        None => (rest, "/".to_string()),
    };

    if authority.is_empty() {
        return Err(format!("missing host in '{trimmed}'"));
    }

    let (host, port) = parse_host_port(authority, if is_https { 443 } else { 80 })?;
    Ok(ParsedUrl {
        is_https,
        host,
        port,
        path_and_query,
    })
}

fn parse_host_port(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .ok_or_else(|| format!("unclosed IPv6 bracket in '{authority}'"))?;
        let host = after_open[..close].to_string();
        let rem = &after_open[close + 1..];
        let port = if let Some(p) = rem.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| format!("invalid port in '{authority}'"))?
        } else if rem.is_empty() {
            default_port
        } else {
            return Err(format!("invalid authority '{authority}'"));
        };
        return Ok((host, port));
    }

    if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| format!("invalid port in '{authority}'"))?;
        if h.is_empty() {
            return Err(format!("missing host in '{authority}'"));
        }
        Ok((h.to_string(), port))
    } else {
        Ok((authority.to_string(), default_port))
    }
}

pub fn form_urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
    out
}

pub fn append_query_pairs(base: &str, pairs: &[(&str, &str)]) -> String {
    let mut out = base.to_string();
    let mut has_q = base.contains('?');
    for (k, v) in pairs {
        out.push(if has_q { '&' } else { '?' });
        has_q = true;
        out.push_str(&form_urlencode(k));
        out.push('=');
        out.push_str(&form_urlencode(v));
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProxyConfig {
    System,
    Http(String),
    Socks5 { host: String, port: u16 },
}

fn parse_proxy_config(raw: Option<&str>) -> Result<ProxyConfig, String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(ProxyConfig::System);
    };
    if let Some(rest) = s
        .strip_prefix("socks5h://")
        .or_else(|| s.strip_prefix("socks5://"))
    {
        let authority = rest.split('/').next().unwrap_or("");
        if authority.is_empty() || authority.contains(char::is_whitespace) {
            return Err(format!("invalid proxy URL '{s}'"));
        }
        let (host, port) = parse_host_port(authority, 1080)?;
        return Ok(ProxyConfig::Socks5 { host, port });
    }
    if let Some(rest) = s
        .strip_prefix("http://")
        .or_else(|| s.strip_prefix("https://"))
    {
        let authority = rest.split('/').next().unwrap_or("");
        if authority.is_empty() || authority.contains(char::is_whitespace) {
            return Err(format!("invalid proxy URL '{s}'"));
        }
        let (host, port) = parse_host_port(authority, 8080)?;
        return Ok(ProxyConfig::Http(format!("{host}:{port}")));
    }
    Err(format!("invalid proxy URL '{s}'"))
}

/// Lightweight loopback HTTP CONNECT / HTTP-forward bridge to an upstream SOCKS5h proxy
/// (e.g. Reticle's managed `ssh -D 127.0.0.1:1080` tunnel), spawned lazily on first request.
struct Socks5Bridge {
    local_addr: String,
    stop: Arc<AtomicBool>,
}

impl Drop for Socks5Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(&self.local_addr);
    }
}

impl Socks5Bridge {
    fn start(socks_host: String, socks_port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("failed to bind SOCKS5 bridge: {e}"))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| format!("bridge local_addr: {e}"))?
            .to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        std::thread::Builder::new()
            .name("reticle-socks-bridge".to_string())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(client) = incoming else {
                        continue;
                    };
                    let sh = socks_host.clone();
                    let _ = std::thread::spawn(move || {
                        let _ = handle_bridge_conn(client, &sh, socks_port);
                    });
                }
            })
            .map_err(|e| format!("failed to spawn SOCKS5 bridge: {e}"))?;

        Ok(Self { local_addr, stop })
    }
}

fn socks5h_connect(
    socks_host: &str,
    socks_port: u16,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    let mut upstream = TcpStream::connect((socks_host, socks_port))
        .map_err(|e| format!("SOCKS5 connect to {socks_host}:{socks_port} failed: {e}"))?;
    let _ = upstream.set_nodelay(true);
    let _ = upstream.set_read_timeout(Some(Duration::from_secs(45)));
    let _ = upstream.set_write_timeout(Some(Duration::from_secs(45)));

    // Greeting: SOCKS5, 1 method, no auth
    upstream
        .write_all(&[0x05, 0x01, 0x00])
        .map_err(|e| format!("SOCKS5 greeting write: {e}"))?;
    let mut resp = [0u8; 2];
    upstream
        .read_exact(&mut resp)
        .map_err(|e| format!("SOCKS5 greeting read: {e}"))?;
    if resp != [0x05, 0x00] {
        return Err(format!("SOCKS5 auth rejected: {resp:?}"));
    }

    // CONNECT request with ATYP=0x03 (domain name resolved remotely by SOCKS5h)
    let host_bytes = target_host.as_bytes();
    if host_bytes.len() > 255 {
        return Err("target host too long for SOCKS5".to_string());
    }
    let mut req = Vec::with_capacity(7 + host_bytes.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&target_port.to_be_bytes());
    upstream
        .write_all(&req)
        .map_err(|e| format!("SOCKS5 connect write: {e}"))?;

    let mut hdr = [0u8; 4];
    upstream
        .read_exact(&mut hdr)
        .map_err(|e| format!("SOCKS5 reply read: {e}"))?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(format!("SOCKS5 connect error code {}", hdr[1]));
    }
    match hdr[3] {
        0x01 => {
            let mut skip = [0u8; 6];
            upstream.read_exact(&mut skip).map_err(|e| e.to_string())?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            upstream.read_exact(&mut len).map_err(|e| e.to_string())?;
            let mut skip = vec![0u8; len[0] as usize + 2];
            upstream.read_exact(&mut skip).map_err(|e| e.to_string())?;
        }
        0x04 => {
            let mut skip = [0u8; 18];
            upstream.read_exact(&mut skip).map_err(|e| e.to_string())?;
        }
        other => return Err(format!("SOCKS5 unknown ATYP {other}")),
    }

    Ok(upstream)
}

fn relay_bidirectional(mut a: TcpStream, mut b: TcpStream) {
    // Clear handshake-phase socket timeouts so long SSE streams and pooled keep-alive/HTTP2
    // tunnels are governed by WinHTTP's own request timeouts and CancelToken::abort().
    let _ = a.set_read_timeout(None);
    let _ = a.set_write_timeout(None);
    let _ = b.set_read_timeout(None);
    let _ = b.set_write_timeout(None);

    let (Ok(mut a_r), Ok(mut b_w)) = (a.try_clone(), b.try_clone()) else {
        return;
    };
    let t = std::thread::spawn(move || {
        let _ = std::io::copy(&mut a_r, &mut b_w);
        let _ = b_w.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut b, &mut a);
    let _ = a.shutdown(Shutdown::Write);
    let _ = t.join();
}

fn handle_bridge_conn(
    mut client: TcpStream,
    socks_host: &str,
    socks_port: u16,
) -> Result<(), String> {
    let _ = client.set_nodelay(true);
    let _ = client.set_read_timeout(Some(Duration::from_secs(45)));

    // Read HTTP request header up to \r\n\r\n
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        let n = client.read(&mut tmp).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 64 * 1024 {
            return Err("proxy header too large".to_string());
        }
    };

    let head_str = String::from_utf8_lossy(&buf[..header_end]);
    let first_line = head_str.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = parse_host_port(target, 443)?;
        match socks5h_connect(socks_host, socks_port, &host, port) {
            Ok(upstream) => {
                let _ = client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
                let _ = client.flush();
                relay_bidirectional(client, upstream);
            }
            Err(_) => {
                let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
            }
        }
    } else if let Ok(parsed) = parse_url(target) {
        // Plain HTTP request forwarded through SOCKS5h
        match socks5h_connect(socks_host, socks_port, &parsed.host, parsed.port) {
            Ok(mut upstream) => {
                let rest_headers = head_str
                    .split_once("\r\n")
                    .map(|(_, r)| r)
                    .unwrap_or("\r\n");
                let rewritten = format!("{method} {} {version}\r\n{rest_headers}", parsed.path_and_query);
                let _ = upstream.write_all(rewritten.as_bytes());
                if header_end < buf.len() {
                    let _ = upstream.write_all(&buf[header_end..]);
                }
                let _ = upstream.flush();
                relay_bidirectional(client, upstream);
            }
            Err(_) => {
                let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
            }
        }
    } else {
        let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
    }
    Ok(())
}

struct WinHttpSession {
    handle: *mut c_void,
    _bridge: Option<Socks5Bridge>,
}

// SAFETY: WinHTTP HINTERNET session handles are thread-safe per Win32 documentation.
unsafe impl Send for WinHttpSession {}
unsafe impl Sync for WinHttpSession {}

impl Drop for WinHttpSession {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: Exclusive session ownership on final `Arc` drop.
            unsafe {
                let _ = WinHttpCloseHandle(self.handle);
            }
        }
    }
}

struct HttpClientInner {
    proxy: ProxyConfig,
    timeout_ms: i32,
    session: OnceLock<Result<WinHttpSession, String>>,
}

/// Lightweight native Windows WinHTTP client with lazy session init, HTTP/2, SSE streaming,
/// immediate `CancelToken` abort, and automatic loopback SOCKS5h bridge for SSH tunnels.
#[derive(Clone)]
pub struct HttpClient {
    inner: Arc<HttpClientInner>,
}

impl HttpClient {
    pub fn new(proxy_url: Option<&str>) -> Result<Self, String> {
        Self::with_timeout(proxy_url, Duration::from_secs(45))
    }

    pub fn with_timeout(proxy_url: Option<&str>, timeout: Duration) -> Result<Self, String> {
        let proxy = parse_proxy_config(proxy_url)?;
        Ok(Self {
            inner: Arc::new(HttpClientInner {
                proxy,
                timeout_ms: timeout.as_millis().clamp(1000, 120_000) as i32,
                session: OnceLock::new(),
            }),
        })
    }

    fn session(&self) -> Result<*mut c_void, String> {
        let res = self.inner.session.get_or_init(|| {
            let ua_w = to_wide_nul(DEFAULT_USER_AGENT);
            let (access_type, proxy_w_opt, bypass_w_opt, bridge) = match &self.inner.proxy {
                ProxyConfig::System => (WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, None),
                ProxyConfig::Http(hp) => (
                    WINHTTP_ACCESS_TYPE_NAMED_PROXY,
                    Some(to_wide_nul(hp)),
                    Some(to_wide_nul("localhost;127.0.0.1;[::1];<local>")),
                    None,
                ),
                ProxyConfig::Socks5 { host, port } => {
                    let b = Socks5Bridge::start(host.clone(), *port)?;
                    let addr_w = to_wide_nul(&b.local_addr);
                    (
                        WINHTTP_ACCESS_TYPE_NAMED_PROXY,
                        Some(addr_w),
                        Some(to_wide_nul("localhost;127.0.0.1;[::1];<local>")),
                        Some(b),
                    )
                }
            };

            let proxy_ptr = proxy_w_opt
                .as_ref()
                .map(|w| PCWSTR(w.as_ptr()))
                .unwrap_or(PCWSTR::null());
            let bypass_ptr = bypass_w_opt
                .as_ref()
                .map(|w| PCWSTR(w.as_ptr()))
                .unwrap_or(PCWSTR::null());

            // SAFETY: Valid NUL-terminated UTF-16 strings stay alive across `WinHttpOpen`.
            let handle =
                unsafe { WinHttpOpen(PCWSTR(ua_w.as_ptr()), access_type, proxy_ptr, bypass_ptr, 0) };
            if handle.is_null() {
                return Err(format!(
                    "WinHttpOpen failed: {}",
                    std::io::Error::last_os_error()
                ));
            }

            let connect_ms = self.inner.timeout_ms.min(10_000);
            // SAFETY: `handle` is a valid WinHTTP session handle.
            unsafe {
                let _ = WinHttpSetTimeouts(
                    handle,
                    connect_ms,
                    connect_ms,
                    self.inner.timeout_ms,
                    self.inner.timeout_ms,
                );
                let http2_flag: u32 = WINHTTP_PROTOCOL_FLAG_HTTP2;
                let _ = WinHttpSetOption(
                    Some(handle),
                    WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
                    Some(&http2_flag.to_ne_bytes()),
                );
            }

            Ok(WinHttpSession {
                handle,
                _bridge: bridge,
            })
        });

        match res {
            Ok(s) => Ok(s.handle),
            Err(e) => Err(e.clone()),
        }
    }

    pub fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        cancel: Option<&CancelToken>,
    ) -> Result<(u16, String), String> {
        self.send_collect("GET", url, headers, &[], cancel)
    }

    pub fn post_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        cancel: Option<&CancelToken>,
    ) -> Result<(u16, String), String> {
        self.send_collect("POST", url, headers, body, cancel)
    }

    fn send_collect(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        cancel: Option<&CancelToken>,
    ) -> Result<(u16, String), String> {
        let mut out = Vec::new();
        let (status, _) = self.send_stream(
            method,
            url,
            headers,
            body,
            cancel,
            |chunk| {
                out.extend_from_slice(chunk);
                Ok(())
            },
        )?;
        Ok((status, String::from_utf8_lossy(&out).into_owned()))
    }

    pub fn send_stream<F>(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        cancel: Option<&CancelToken>,
        mut on_chunk: F,
    ) -> Result<(u16, String), String>
    where
        F: FnMut(&[u8]) -> Result<(), String>,
    {
        let (status, ct, _) = self.send_stream_with_head(
            method,
            url,
            headers,
            body,
            cancel,
            |_, _| (),
            |_, chunk| on_chunk(chunk),
        )?;
        Ok((status, ct))
    }

    /// Streams headers first, lets `on_head` construct stream state `S` from `(status, content_type)`,
    /// and passes `(&mut S, chunk)` for each received body buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn send_stream_with_head<S, FH, FC>(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        cancel: Option<&CancelToken>,
        on_head: FH,
        mut on_chunk: FC,
    ) -> Result<(u16, String, S), String>
    where
        FH: FnOnce(u16, &str) -> S,
        FC: FnMut(&mut S, &[u8]) -> Result<(), String>,
    {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err("request cancelled".to_string());
        }
        let parsed = parse_url(url)?;
        let session = self.session()?;

        let host_w = to_wide_nul(&parsed.host);
        let method_w = to_wide_nul(method);
        let path_w = to_wide_nul(&parsed.path_and_query);

        let conn_raw = unsafe { WinHttpConnect(session, PCWSTR(host_w.as_ptr()), parsed.port, 0) };
        if conn_raw.is_null() {
            return Err(format!(
                "WinHttpConnect failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let _conn = HandleGuard::new(conn_raw);

        let flags = if parsed.is_https {
            WINHTTP_FLAG_SECURE
        } else {
            Default::default()
        };
        let req_raw = unsafe {
            WinHttpOpenRequest(
                conn_raw,
                PCWSTR(method_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            )
        };
        if req_raw.is_null() {
            return Err(format!(
                "WinHttpOpenRequest failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let _req = HandleGuard::with_cancel(req_raw, cancel)?;

        for (k, v) in headers {
            if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
                return Err(format!("invalid CR/LF character in HTTP header '{k}'"));
            }
            let line = format!("{k}: {v}\r\n");
            let line_w: Vec<u16> = line.encode_utf16().collect();
            unsafe {
                WinHttpAddRequestHeaders(
                    req_raw,
                    &line_w,
                    WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
                )
                .map_err(|e| {
                    if cancel.is_some_and(CancelToken::is_cancelled) {
                        "request cancelled".to_string()
                    } else {
                        format!("WinHttpAddRequestHeaders({k}): {e}")
                    }
                })?;
            }
        }

        let body_ptr = if body.is_empty() {
            None
        } else {
            Some(body.as_ptr() as *const c_void)
        };
        let body_len = body.len() as u32;

        unsafe {
            WinHttpSendRequest(req_raw, None, body_ptr, body_len, body_len, 0).map_err(|e| {
                if cancel.is_some_and(CancelToken::is_cancelled) {
                    "request cancelled".to_string()
                } else {
                    format!("network error: {e}")
                }
            })?;

            WinHttpReceiveResponse(req_raw, std::ptr::null_mut()).map_err(|e| {
                if cancel.is_some_and(CancelToken::is_cancelled) {
                    "request cancelled".to_string()
                } else {
                    format!("network error: {e}")
                }
            })?;
        }

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        unsafe {
            WinHttpQueryHeaders(
                req_raw,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut status).cast()),
                &mut status_len,
                std::ptr::null_mut(),
            )
            .map_err(|e| {
                if cancel.is_some_and(CancelToken::is_cancelled) {
                    "request cancelled".to_string()
                } else {
                    format!("failed to query HTTP status: {e}")
                }
            })?;
        }

        let mut ct_buf = [0u16; 256];
        let mut ct_bytes = (ct_buf.len() * 2) as u32;
        let content_type = unsafe {
            if WinHttpQueryHeaders(
                req_raw,
                WINHTTP_QUERY_CONTENT_TYPE,
                PCWSTR::null(),
                Some(ct_buf.as_mut_ptr().cast()),
                &mut ct_bytes,
                std::ptr::null_mut(),
            )
            .is_ok()
            {
                let units = (ct_bytes as usize / 2).min(ct_buf.len());
                String::from_utf16_lossy(&ct_buf[..units])
            } else {
                String::new()
            }
        };

        let mut state = on_head(status as u16, &content_type);

        let mut read_buf = [0u8; 4096];
        loop {
            if cancel.is_some_and(CancelToken::is_cancelled) {
                return Err("request cancelled".to_string());
            }
            let mut avail: u32 = 0;
            let q_res = unsafe { WinHttpQueryDataAvailable(req_raw, &mut avail) };
            if let Err(e) = q_res {
                if cancel.is_some_and(CancelToken::is_cancelled) {
                    return Err("request cancelled".to_string());
                }
                return Err(format!("stream read error: {e}"));
            }
            if avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(read_buf.len()) as u32;
            let mut bytes_read: u32 = 0;
            let res = unsafe {
                WinHttpReadData(
                    req_raw,
                    read_buf.as_mut_ptr().cast(),
                    to_read,
                    &mut bytes_read,
                )
            };
            if let Err(e) = res {
                if cancel.is_some_and(CancelToken::is_cancelled) {
                    return Err("request cancelled".to_string());
                }
                return Err(format!("stream read error: {e}"));
            }
            if bytes_read == 0 {
                break;
            }
            on_chunk(&mut state, &read_buf[..bytes_read as usize])?;
        }

        Ok((status as u16, content_type, state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_https_and_ipv6_urls() {
        let u = parse_url("https://api.openai.com/v1/chat/completions?foo=1").unwrap();
        assert!(u.is_https);
        assert_eq!(u.host, "api.openai.com");
        assert_eq!(u.port, 443);
        assert_eq!(u.path_and_query, "/v1/chat/completions?foo=1");

        let u2 = parse_url("http://127.0.0.1:8080/test#section").unwrap();
        assert!(!u2.is_https);
        assert_eq!(u2.host, "127.0.0.1");
        assert_eq!(u2.port, 8080);
        assert_eq!(u2.path_and_query, "/test");

        assert!(parse_url("ftp://example.com").is_err());
    }

    #[test]
    fn rejects_crlf_in_request_headers() {
        let client = HttpClient::new(None).unwrap();
        let err = client
            .get(
                "http://127.0.0.1:1/test",
                &[("Authorization", "Bearer abc\r\nX-Injected: 1")],
                None,
            )
            .expect_err("header with CR/LF must be rejected");
        assert!(err.contains("CR/LF"));
    }

    #[test]
    fn encodes_utf8_query_pairs() {
        let url = append_query_pairs(
            "https://clients5.google.com/translate_a/t",
            &[("q", "hello world & 你好"), ("tl", "en")],
        );
        assert!(url.contains("q=hello+world+%26+%E4%BD%A0%E5%A5%BD"));
        assert!(url.ends_with("&tl=en"));
    }

    #[test]
    fn socks5_bridge_relays_connect_tunnel() {
        // Mock target echo server
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let target_port = target.local_addr().unwrap().port();
        let t_srv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = target.accept() {
                let mut buf = [0u8; 64];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = s.write_all(&buf[..n]);
            }
        });

        // Mock SOCKS5h server
        let socks = TcpListener::bind("127.0.0.1:0").unwrap();
        let socks_port = socks.local_addr().unwrap().port();
        let s_srv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = socks.accept() {
                let mut greet = [0u8; 3];
                s.read_exact(&mut greet).unwrap();
                assert_eq!(greet, [0x05, 0x01, 0x00]);
                s.write_all(&[0x05, 0x00]).unwrap();

                let mut req_hdr = [0u8; 5];
                s.read_exact(&mut req_hdr).unwrap();
                assert_eq!(req_hdr[3], 0x03); // ATYP domain
                let dlen = req_hdr[4] as usize;
                let mut dom_port = vec![0u8; dlen + 2];
                s.read_exact(&mut dom_port).unwrap();
                let port = u16::from_be_bytes([dom_port[dlen], dom_port[dlen + 1]]);
                assert_eq!(port, target_port);

                let upstream = TcpStream::connect(("127.0.0.1", port)).unwrap();
                s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .unwrap();
                relay_bidirectional(s, upstream);
            }
        });

        let bridge = Socks5Bridge::start("127.0.0.1".to_string(), socks_port).unwrap();
        let mut client = TcpStream::connect(&bridge.local_addr).unwrap();
        write!(
            client,
            "CONNECT example.test:{target_port} HTTP/1.1\r\nHost: example.test:{target_port}\r\n\r\n"
        )
        .unwrap();
        let mut resp = [0u8; 64];
        let n = client.read(&mut resp).unwrap();
        assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 200"));
        client.write_all(b"ping").unwrap();
        let mut echo = [0u8; 4];
        client.read_exact(&mut echo).unwrap();
        assert_eq!(&echo, b"ping");
        drop(client);
        drop(bridge);
        let _ = t_srv.join();
        let _ = s_srv.join();
    }
}
