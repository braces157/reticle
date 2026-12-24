mod socks5;
mod url;

use socks5::Socks5Bridge;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::{ProxyConfig, parse_proxy_config};
pub use url::{append_query_pairs, form_urlencode, parse_url};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
    WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
    WINHTTP_PROTOCOL_FLAG_HTTP2, WINHTTP_QUERY_CONTENT_TYPE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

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
    session: Mutex<Option<Arc<WinHttpSession>>>,
}

pub struct HttpRequest<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
    pub cancel: Option<&'a CancelToken>,
}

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
                session: Mutex::new(None),
            }),
        })
    }

    #[cfg(test)]
    pub(crate) fn has_http_proxy(&self, expected_host_port: &str) -> bool {
        matches!(&self.inner.proxy, ProxyConfig::Http(hp) if hp == expected_host_port)
    }

    fn session(&self) -> Result<Arc<WinHttpSession>, String> {
        let mut guard = self
            .inner
            .session
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.as_ref() {
            return Ok(Arc::clone(existing));
        }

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
        let handle = unsafe {
            WinHttpOpen(PCWSTR(ua_w.as_ptr()), access_type, proxy_ptr, bypass_ptr, 0)
        };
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

        let session = Arc::new(WinHttpSession {
            handle,
            _bridge: bridge,
        });
        *guard = Some(Arc::clone(&session));
        Ok(session)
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
        let (status, _) = self.send_stream(method, url, headers, body, cancel, |chunk| {
            out.extend_from_slice(chunk);
            Ok(())
        })?;
        let body = String::from_utf8(out)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        Ok((status, body))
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
            HttpRequest {
                method,
                url,
                headers,
                body,
                cancel,
            },
            |_, _| (),
            |_, chunk| on_chunk(chunk),
        )?;
        Ok((status, ct))
    }

    pub fn send_stream_with_head<S, FH, FC>(
        &self,
        request: HttpRequest<'_>,
        on_head: FH,
        mut on_chunk: FC,
    ) -> Result<(u16, String, S), String>
    where
        FH: FnOnce(u16, &str) -> S,
        FC: FnMut(&mut S, &[u8]) -> Result<(), String>,
    {
        let HttpRequest {
            method,
            url,
            headers,
            body,
            cancel,
        } = request;
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err("request cancelled".to_string());
        }
        let parsed = parse_url(url)?;
        let session = self.session()?;

        let host_w = to_wide_nul(&parsed.host);
        let method_w = to_wide_nul(method);
        let path_w = to_wide_nul(&parsed.path_and_query);

        // SAFETY: The session outlives the connection and host_w is NUL-terminated.
        let conn_raw =
            unsafe { WinHttpConnect(session.handle, PCWSTR(host_w.as_ptr()), parsed.port, 0) };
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
        // SAFETY: The connection and NUL-terminated verb and path live through this call.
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
        let req = HandleGuard::with_cancel(req_raw, cancel)?;
        req.apply_request_headers(headers)?;
        req.send_body(body)?;
        let (status, content_type) = req.query_response_meta()?;
        let mut state = on_head(status, &content_type);
        req.read_response_stream(|chunk| on_chunk(&mut state, chunk))?;
        Ok((status, content_type, state))
    }
}

impl HandleGuard {
    fn error(&self, message: String) -> String {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            "request cancelled".to_string()
        } else {
            message
        }
    }

    fn apply_request_headers(&self, headers: &[(&str, &str)]) -> Result<(), String> {
        for (k, v) in headers {
            if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
                return Err(format!("invalid CR/LF character in HTTP header '{k}'"));
            }
            let line: Vec<u16> = format!("{k}: {v}\r\n").encode_utf16().collect();
            // SAFETY: The header slice remains valid for the synchronous call.
            unsafe {
                WinHttpAddRequestHeaders(
                    self.handle,
                    &line,
                    WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
                )
            }
            .map_err(|e| self.error(format!("WinHttpAddRequestHeaders({k}): {e}")))?;
        }
        Ok(())
    }

    fn send_body(&self, body: &[u8]) -> Result<(), String> {
        let ptr = (!body.is_empty()).then_some(body.as_ptr().cast());
        let len = body.len() as u32;
        // SAFETY: WinHTTP may access the body until WinHttpReceiveResponse returns.
        unsafe {
            WinHttpSendRequest(self.handle, None, ptr, len, len, 0)
                .and_then(|()| WinHttpReceiveResponse(self.handle, std::ptr::null_mut()))
        }
        .map_err(|e| self.error(format!("network error: {e}")))
    }

    fn query_response_meta(&self) -> Result<(u16, String), String> {
        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        // SAFETY: The numeric status buffer is a DWORD and status_len holds its byte size.
        unsafe {
            WinHttpQueryHeaders(
                self.handle,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut status).cast()),
                &mut status_len,
                std::ptr::null_mut(),
            )
            .map_err(|e| self.error(format!("failed to query HTTP status: {e}")))?;
        }

        let mut ct_buf = [0u16; 256];
        let mut ct_bytes = (ct_buf.len() * 2) as u32;
        // SAFETY: WinHTTP takes the UTF-16 buffer length in bytes.
        let content_type = unsafe {
            if WinHttpQueryHeaders(
                self.handle,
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

        Ok((status as u16, content_type))
    }

    fn read_response_stream(
        &self,
        mut on_chunk: impl FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut buf = [0u8; 4096];
        let read_error = |e| self.error(format!("stream read error: {e}"));
        loop {
            if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
                return Err("request cancelled".to_string());
            }
            let mut available = 0;
            // SAFETY: Synchronous WinHTTP writes the available byte count to this DWORD.
            unsafe { WinHttpQueryDataAvailable(self.handle, &mut available) }
                .map_err(read_error)?;
            if available == 0 {
                return Ok(());
            }
            let mut read = 0;
            // SAFETY: The read size is bounded by buf and both output pointers remain valid.
            unsafe {
                WinHttpReadData(
                    self.handle,
                    buf.as_mut_ptr().cast(),
                    available.min(buf.len() as u32),
                    &mut read,
                )
            }
            .map_err(read_error)?;
            if read == 0 {
                return Ok(());
            }
            on_chunk(&buf[..read as usize])?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::socks5::relay_bidirectional;
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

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
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let target_port = target.local_addr().unwrap().port();
        let t_srv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = target.accept() {
                let mut buf = [0u8; 64];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = s.write_all(&buf[..n]);
            }
        });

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
