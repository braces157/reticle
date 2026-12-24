use super::url::{parse_host_port, parse_url};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub(super) struct Socks5Bridge {
    pub(super) local_addr: String,
    stop: Arc<AtomicBool>,
}

impl Drop for Socks5Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(&self.local_addr);
    }
}

impl Socks5Bridge {
    pub(super) fn start(socks_host: String, socks_port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("failed to bind SOCKS5 bridge: {e}"))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| format!("bridge local_addr: {e}"))?
            .to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let socks_host: Arc<str> = socks_host.into();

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
                    let sh = Arc::clone(&socks_host);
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

pub(super) fn relay_bidirectional(mut a: TcpStream, mut b: TcpStream) {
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

    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        let n = client.read(&mut tmp).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        let start = buf.len().saturating_sub(3);
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf[start..].windows(4).position(|w| w == b"\r\n\r\n") {
            break start + pos + 4;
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

    let connect = method.eq_ignore_ascii_case("CONNECT");
    let (host, port, path) = if connect {
        let (host, port) = parse_host_port(target, 443)?;
        (host, port, None)
    } else if let Ok(parsed) = parse_url(target) {
        (parsed.host, parsed.port, Some(parsed.path_and_query))
    } else {
        let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        return Ok(());
    };
    let Ok(mut upstream) = socks5h_connect(socks_host, socks_port, &host, port) else {
        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
        return Ok(());
    };
    if let Some(path) = path {
        let rest = head_str
            .split_once("\r\n")
            .map(|(_, r)| r)
            .unwrap_or("\r\n");
        let _ = write!(upstream, "{method} {path} {version}\r\n{rest}");
    } else {
        let _ = client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
        let _ = client.flush();
    }
    if header_end < buf.len() {
        let _ = upstream.write_all(&buf[header_end..]);
    }
    let _ = upstream.flush();
    relay_bidirectional(client, upstream);
    Ok(())
}
