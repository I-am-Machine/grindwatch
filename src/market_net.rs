//! A small HTTP client for the market server (see `market`): GET and POST with a few headers,
//! the status, the body and a Retry-After. Windows uses WinHTTP from the system (its proxy
//! settings and certificate store), like the Telegram client; other systems (development builds)
//! use `ureq`. Every answer brings the version on offer at the server along (`Reply::version`).
//! Errors are kinds only: the upload key travels in a header and must never end up in
//! an error text.

use crate::tr;
use std::time::Duration;

/// Largest answer read: a history of a year or a search stays far below.
const MAX_BODY: usize = 2 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum NetError {
    /// The address is no http(s) URL.
    BadUrl,
    /// No connection (offline, name not resolved, refused).
    Offline,
    Timeout,
    /// The secure connection failed (certificate, TLS interception).
    Tls,
}

impl NetError {
    /// What went wrong, in the player's language (for the market page).
    pub fn text(&self) -> String {
        match self {
            NetError::BadUrl => tr!("Die Adresse des Marktservers ist keine gültige http- oder https-Adresse").into(),
            NetError::Offline => tr!("Marktserver nicht erreichbar").into(),
            NetError::Timeout => tr!("Marktserver antwortet nicht").into(),
            NetError::Tls => tr!("Sichere Verbindung zum Marktserver fehlgeschlagen").into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: String,
    /// Seconds the server asks to wait (429).
    pub retry_after: Option<u64>,
    /// The version players can update to, as the market server names it in every answer
    /// (`update::VERSION_HEADER`); for `update::hint`.
    pub version: Option<String>,
    /// The same once it is tested on the server's PC (`update::READY_HEADER`), for automatic
    /// updates.
    pub tested: Option<String>,
    /// Seconds this tracker sends its debug data, as the update line's answer names them
    /// (`debugreq::HEADER`).
    pub debug: Option<u64>,
}

/// The parts of an http(s) URL WinHTTP wants separately.
#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    pub https: bool,
    pub host: String,
    pub port: u16,
    /// Path with the query, starting with '/'.
    pub path: String,
}

pub fn parse_url(url: &str) -> Option<Url> {
    let url = url.trim();
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else {
        (false, url.strip_prefix("http://")?)
    };
    let (host_port, path) = match rest.find(['/', '?']) {
        Some(i) if rest[i..].starts_with('/') => (&rest[..i], rest[i..].to_string()),
        Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
        None => (rest, "/".to_string()),
    };
    // "[::1]:8787" keeps its brackets for the host.
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(':') && (!h.starts_with('[') || h.ends_with(']')) => (h, p.parse().ok()?),
        _ => (host_port, if https { 443 } else { 80 }),
    };
    let ok = !host.is_empty() && !host.contains(['@', ' ', '\\']);
    ok.then(|| Url { https, host: host.to_string(), port, path })
}

/// Percent-encodes a query value (UTF-8; letters, digits and `-._~` stay).
pub fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn get(url: &str, headers: &[(&str, &str)], timeout: Duration) -> Result<Reply, NetError> {
    let u = parse_url(url).ok_or(NetError::BadUrl)?;
    transport::request("GET", &u, headers, None, timeout, None, true)
}

/// `get` through this address instead of the one the name resolves to, like curl's
/// `--resolve`: the name still goes into the Host header and the TLS handshake (SNI and the
/// certificate). No proxy. For the Funnel watch (`funnel::check`), which has to ask a Tailscale
/// ingress the way a player does, past MagicDNS. Windows only (WinHTTP's
/// `WINHTTP_OPTION_RESOLUTION_HOSTNAME`); elsewhere always `Offline`.
pub fn get_via(url: &str, addr: std::net::IpAddr, headers: &[(&str, &str)], timeout: Duration) -> Result<Reply, NetError> {
    let u = parse_url(url).ok_or(NetError::BadUrl)?;
    transport::request("GET", &u, headers, None, timeout, Some(addr), true)
}

pub fn post_json(url: &str, headers: &[(&str, &str)], body: &[u8], timeout: Duration) -> Result<Reply, NetError> {
    let u = parse_url(url).ok_or(NetError::BadUrl)?;
    let mut h: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
    h.extend_from_slice(headers);
    transport::request("POST", &u, &h, Some(body), timeout, None, true)
}

/// `post_json` that follows no redirect: the answer is the one of this address, a redirect comes
/// back as it is (3xx). For the market's feed to other sites (`partnerfeed`), whose batches must
/// reach the address set up and no other.
pub fn post_json_direct(url: &str, headers: &[(&str, &str)], body: &[u8], timeout: Duration) -> Result<Reply, NetError> {
    let u = parse_url(url).ok_or(NetError::BadUrl)?;
    let mut h: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
    h.extend_from_slice(headers);
    transport::request("POST", &u, &h, Some(body), timeout, None, false)
}

#[cfg(windows)]
mod transport {
    use super::{NetError, Reply, Url, MAX_BODY};
    use std::ffi::c_void;
    use std::time::Duration;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Networking::WinHttp::*;

    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn map_code(code: u32) -> NetError {
        match code {
            ERROR_WINHTTP_TIMEOUT => NetError::Timeout,
            ERROR_WINHTTP_SECURE_FAILURE | ERROR_WINHTTP_SECURE_FAILURE_PROXY => NetError::Tls,
            _ => NetError::Offline,
        }
    }

    fn map(e: windows::core::Error) -> NetError {
        map_code(e.code().0 as u32 & 0xFFFF)
    }

    fn last() -> NetError {
        map_code(unsafe { windows::Win32::Foundation::GetLastError().0 })
    }

    /// A response header as text (`WINHTTP_QUERY_CUSTOM` with its name), if present.
    fn text_header(req: *mut c_void, name: &str) -> Option<String> {
        let name = HSTRING::from(name);
        let mut buf = vec![0u16; 128];
        let mut size = (buf.len() * 2) as u32;
        let mut index = 0u32;
        unsafe { WinHttpQueryHeaders(req, WINHTTP_QUERY_CUSTOM, &name, Some(buf.as_mut_ptr() as *mut c_void), &mut size, &mut index) }.ok()?;
        let n = (size as usize / 2).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]).trim().to_string()).filter(|v| !v.is_empty())
    }

    fn number_header(req: *mut c_void, level: u32) -> Option<u32> {
        let mut v: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        unsafe { WinHttpQueryHeaders(req, level | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut v as *mut u32 as *mut c_void), &mut size, std::ptr::null_mut()) }
            .ok()
            .map(|_| v)
    }

    pub fn request(method: &str, u: &Url, headers: &[(&str, &str)], body: Option<&[u8]>, timeout: Duration, via: Option<std::net::IpAddr>, redirects: bool) -> Result<Reply, NetError> {
        unsafe {
            let agent = HSTRING::from("Grindwatch");
            // Through a given address: a proxy would resolve the name itself.
            let mut s = if via.is_some() { WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_NO_PROXY, PCWSTR::null(), PCWSTR::null(), 0) } else { WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0) };
            if s.is_null() && via.is_none() {
                s = WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            }
            let session = Handle(s);
            if session.0.is_null() {
                return Err(last());
            }
            let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            let _ = WinHttpSetTimeouts(session.0, ms, ms, ms, ms);
            let host = HSTRING::from(u.host.trim_start_matches('[').trim_end_matches(']'));
            let conn = Handle(WinHttpConnect(session.0, &host, u.port, 0));
            if conn.0.is_null() {
                return Err(last());
            }
            let verb = HSTRING::from(method);
            let path = HSTRING::from(u.path.as_str());
            let flags = if u.https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let req = Handle(WinHttpOpenRequest(conn.0, &verb, &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
            if req.0.is_null() {
                return Err(last());
            }
            let _ = WinHttpSetTimeouts(req.0, ms, ms, ms, ms);
            let _ = WinHttpSetOption(Some(req.0 as *const c_void), WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, Some(&(ms as u32).to_ne_bytes()));
            if !redirects {
                // The 3xx itself is the answer.
                WinHttpSetOption(Some(req.0 as *const c_void), WINHTTP_OPTION_REDIRECT_POLICY, Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes())).map_err(map)?;
            }
            if let Some(addr) = via {
                // The address to connect to, resolved instead of the host name (Windows 10 2004
                // and newer); without it the request would go where the name points. The length
                // goes in bytes, but WinHTTP may read it as characters (it read past the end):
                // ended by NUL and padded to twice the length, both readings stay inside.
                let mut wide: Vec<u8> = addr.to_string().encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect();
                let len = wide.len();
                wide.resize(2 * len, 0);
                WinHttpSetOption(Some(req.0 as *const c_void), WINHTTP_OPTION_RESOLUTION_HOSTNAME, Some(&wide[..len])).map_err(map)?;
            }
            let text: String = headers.iter().map(|(k, v)| format!("{}: {}\r\n", k, v)).collect();
            let wide: Vec<u16> = text.encode_utf16().collect();
            let hdrs = (!wide.is_empty()).then_some(wide.as_slice());
            match body {
                Some(b) => {
                    let len = b.len() as u32;
                    WinHttpSendRequest(req.0, hdrs, Some(b.as_ptr() as *const c_void), len, len, 0).map_err(map)?
                }
                None => WinHttpSendRequest(req.0, hdrs, None, 0, 0, 0).map_err(map)?,
            }
            WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(map)?;
            let status = number_header(req.0, WINHTTP_QUERY_STATUS_CODE).ok_or(NetError::Offline)?;
            // As text: WinHTTP gives the Retry-After as no number (`WINHTTP_QUERY_FLAG_NUMBER`
            // failed for every answer), and a tracker held back by the server waited 300 s
            // instead of the seconds it was told (`market_server::tests::rate_limits`).
            let retry_after = text_header(req.0, "Retry-After").and_then(|v| v.parse().ok());
            let version = text_header(req.0, crate::update::VERSION_HEADER);
            let tested = text_header(req.0, crate::update::READY_HEADER);
            let debug = crate::debugreq::parse_header(text_header(req.0, crate::debugreq::HEADER).as_deref());
            let mut out = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let mut n = 0u32;
                WinHttpReadData(req.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut n).map_err(map)?;
                if n == 0 || out.len() > MAX_BODY {
                    break;
                }
                out.extend_from_slice(&buf[..n as usize]);
            }
            Ok(Reply { status: status as u16, body: String::from_utf8_lossy(&out).into_owned(), retry_after, version, tested, debug })
        }
    }
}

#[cfg(not(windows))]
mod transport {
    use super::{NetError, Reply, Url, MAX_BODY};
    use std::time::Duration;

    /// `ureq` here never follows a redirect (`max_redirects(0)`), so `_redirects` changes nothing.
    pub fn request(method: &str, u: &Url, headers: &[(&str, &str)], body: Option<&[u8]>, timeout: Duration, via: Option<std::net::IpAddr>, _redirects: bool) -> Result<Reply, NetError> {
        if via.is_some() {
            return Err(NetError::Offline);
        }
        let url = format!("{}://{}:{}{}", if u.https { "https" } else { "http" }, u.host, u.port, u.path);
        let mut cfg = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent("Grindwatch");
        if !u.https {
            // Plain http is the tracker's own server or a test server on this PC: no proxy.
            cfg = cfg.proxy(None);
        }
        let agent = ureq::Agent::new_with_config(cfg.build());
        let map = |e: ureq::Error| match e {
            ureq::Error::Timeout(_) => NetError::Timeout,
            ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::Pem(_) => NetError::Tls,
            ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut => NetError::Timeout,
            _ => NetError::Offline,
        };
        let resp = match (method, body) {
            ("POST", Some(b)) => {
                let mut r = agent.post(&url);
                for (k, v) in headers {
                    r = r.header(*k, *v);
                }
                r.send(b)
            }
            _ => {
                let mut r = agent.get(&url);
                for (k, v) in headers {
                    r = r.header(*k, *v);
                }
                r.call()
            }
        };
        let mut resp = resp.map_err(map)?;
        let status = resp.status().as_u16();
        let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse().ok());
        let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let (version, tested) = (header(crate::update::VERSION_HEADER), header(crate::update::READY_HEADER));
        let debug = crate::debugreq::parse_header(header(crate::debugreq::HEADER).as_deref());
        let body = resp.body_mut().with_config().limit(MAX_BODY as u64).read_to_string().map_err(map)?;
        Ok(Reply { status, body, retry_after, version, tested, debug })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(parse_url("https://markt.example.de"), Some(Url { https: true, host: "markt.example.de".into(), port: 443, path: "/".into() }));
        assert_eq!(
            parse_url("http://127.0.0.1:8787/api/v1/items?q=elu"),
            Some(Url { https: false, host: "127.0.0.1".into(), port: 8787, path: "/api/v1/items?q=elu".into() })
        );
        assert_eq!(parse_url("http://h?q=1").unwrap().path, "/?q=1");
        assert_eq!(parse_url("http://[::1]:9000/x").unwrap().host, "[::1]");
        assert_eq!(parse_url("ftp://x"), None);
        assert_eq!(parse_url("markt.example.de"), None);
        assert_eq!(parse_url("http://:80/"), None);
        assert_eq!(parse_url("http://user@host/"), None);
    }

    /// `get_via` goes to the given address and keeps the name for the Host header: a name that
    /// resolves nowhere reaches a server on this PC, every time (WinHTTP once read the address
    /// past its end, and only the first request of a process got through).
    #[cfg(windows)]
    #[test]
    fn through_a_given_address() {
        use std::io::{Read, Write};
        const TIMES: usize = 5;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..TIMES {
                let (mut s, _) = listener.accept().unwrap();
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = s.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&buf[..n]);
                }
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
                seen.push(String::from_utf8_lossy(&req).to_lowercase());
            }
            seen
        });
        let url = format!("http://grindwatch-probe.invalid:{}/api/v1/health", port);
        for _ in 0..TIMES {
            let r = get_via(&url, "127.0.0.1".parse().unwrap(), &[], Duration::from_secs(5)).unwrap();
            assert_eq!((r.status, r.body.as_str()), (200, "ok"));
        }
        for req in server.join().unwrap() {
            assert!(req.starts_with("get /api/v1/health "), "{}", req);
            assert!(req.contains(&format!("host: grindwatch-probe.invalid:{}\r\n", port)), "{}", req);
        }
        assert_eq!(get(&url, &[], Duration::from_secs(5)).map(|r| r.status), Err(NetError::Offline), "the name alone goes nowhere");
    }

    #[test]
    fn query_values() {
        assert_eq!(enc("Red Potion"), "Red%20Potion");
        assert_eq!(enc("+7 Blade"), "%2B7%20Blade");
        assert_eq!(enc("Monster's Feed"), "Monster%27s%20Feed");
        assert_eq!(enc("Ä"), "%C3%84");
    }
}
