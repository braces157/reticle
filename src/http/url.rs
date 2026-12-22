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

pub(super) fn parse_host_port(authority: &str, default_port: u16) -> Result<(String, u16), String> {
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
pub(super) enum ProxyConfig {
    System,
    Http(String),
    Socks5 { host: String, port: u16 },
}

pub(super) fn parse_proxy_config(raw: Option<&str>) -> Result<ProxyConfig, String> {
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
