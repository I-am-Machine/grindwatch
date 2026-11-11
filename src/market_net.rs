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
    /// The bytes a second it sends them at (`debugreq::PACE_HEADER`).
    pub pace: Option<u64>,
    /// Seconds left of the operator's request to update (`update::WANTED_HEADER`).
    pub wanted: Option<u64>,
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
    transport::request("GET", &u, headers, None, timeout, None, true, None)
}

/// `get` through this address instead of the one the name resolves to, like curl's
/// `--resolve`: the name still goes into the Host header and the TLS handshake (SNI and the
/// certificate). No proxy. For the Funnel watch (`funnel::check`), which has to ask a Tailscale
/// ingress the way a player does, past MagicDNS. Windows only (WinHTTP's
/// `WINHTTP_OPTION_RESOLUTION_HOSTNAME`); elsewhere always `Offline`.
pub fn get_via(url: &str, addr: std::net::IpAddr, headers: &[(&str, &str)], timeout: Duration) -> Result<Reply, NetError> {
    let u = parse_url(url).ok_or(NetError::BadUrl)?;
    transport::request("GET", &u, headers, None, timeout, Some(addr), true, None)
}

pub fn post_json(url: &str, headers: &[(&str, &str)], body: &[u8], timeout: Duration) -> Result<Reply, NetError> {
    let u = parse_url(url).ok_or(NetError::BadUrl)?;
    let mut h: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
    h.extend_from_slice(headers);
    transport::request("POST", &u, &h, Some(body), timeout, None, true, None)
}

/// `post_json` that follows no redirect: the answer is the one of this address, a redirect comes
/// back as it is (3xx). For the market's feed to other sites (`partnerfeed`), whose batches must
/// reach the address set up and no other.
pub fn post_json_direct(url: &str, headers: &[(&str, &str)], body: &[u8], timeout: Duration) -> Result<Reply, NetError> {
    let u = parse_url(url).ok_or(NetError::BadUrl)?;
    let mut h: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
    h.extend_from_slice(headers);
    transport::request("POST", &u, &h, Some(body), timeout, None, false, None)
}

/// A debug upload (`debugreq`). To a market server that names a pace (from 1.3.227) it goes
/// packed with gzip, and with `paced` piece by piece at that pace, one such upload of this tracker
/// at a time; without `paced` (a small report, sent on the market's own thread) at once, counted
/// against the pace. To a server that names none, as `post_json`.
pub fn post_debug(url: &str, headers: &[(&str, &str)], body: &[u8], timeout: Duration, paced: bool) -> Result<Reply, NetError> {
    post_packed(url, headers, body, timeout, crate::debugreq::pace(), &crate::debugreq::PACER, paced)
}

/// `post_debug` at `rate` (`None`: as `post_json`) on `pacer`.
pub fn post_packed(url: &str, headers: &[(&str, &str)], body: &[u8], timeout: Duration, rate: Option<u64>, pacer: &crate::debugreq::Pacer, paced: bool) -> Result<Reply, NetError> {
    let Some(rate) = rate else { return post_json(url, headers, body, timeout) };
    let u = parse_url(url).ok_or(NetError::BadUrl)?;
    let packed = gzip(body);
    let mut h: Vec<(&str, &str)> = vec![("Content-Type", "application/json"), ("Content-Encoding", "gzip")];
    h.extend_from_slice(headers);
    if !paced {
        pacer.wait(packed.len(), rate, std::time::Instant::now());
        return transport::request("POST", &u, &h, Some(&packed), timeout, None, true, None);
    }
    let _turn = pacer.turn();
    let mut pace = |n: usize| {
        let w = pacer.wait(n, rate, std::time::Instant::now());
        if !w.is_zero() {
            std::thread::sleep(w);
        }
    };
    transport::request("POST", &u, &h, Some(&packed), timeout, None, true, Some((&mut pace, crate::debugreq::piece(rate))))
}

/// `body` packed with gzip.
pub fn gzip(body: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(body.len() / 2), flate2::Compression::default());
    let _ = enc.write_all(body);
    enc.finish().unwrap_or_default()
}

/// The pace of a body sent piece by piece: called with each piece's length before it goes, and
/// the piece's size.
type Pace<'a> = Option<(&'a mut dyn FnMut(usize), usize)>;

#[cfg(windows)]
mod transport {
    use super::{NetError, Pace, Reply, Url, MAX_BODY};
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

    pub fn request(method: &str, u: &Url, headers: &[(&str, &str)], body: Option<&[u8]>, timeout: Duration, via: Option<std::net::IpAddr>, redirects: bool, pace: Pace) -> Result<Reply, NetError> {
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
            // Answers packed with gzip (the market server's lists from 1.3.228): WinHTTP asks for
            // them and unpacks by itself (Windows 8.1 and newer; older ones get them unpacked).
            let _ = WinHttpSetOption(Some(req.0 as *const c_void), WINHTTP_OPTION_DECOMPRESSION, Some(&(WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE).to_ne_bytes()));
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
            match (body, pace) {
                (Some(b), Some((pace, piece))) => {
                    // The length first, then the body a piece at a time as the pace allows.
                    WinHttpSendRequest(req.0, hdrs, None, 0, b.len() as u32, 0).map_err(map)?;
                    for part in b.chunks(piece.max(1)) {
                        pace(part.len());
                        let mut at = 0;
                        while at < part.len() {
                            let mut n = 0u32;
                            WinHttpWriteData(req.0, Some(part[at..].as_ptr() as *const c_void), (part.len() - at) as u32, &mut n).map_err(map)?;
                            if n == 0 {
                                return Err(NetError::Offline);
                            }
                            at += n as usize;
                        }
                    }
                }
                (Some(b), None) => {
                    let len = b.len() as u32;
                    WinHttpSendRequest(req.0, hdrs, Some(b.as_ptr() as *const c_void), len, len, 0).map_err(map)?
                }
                (None, _) => WinHttpSendRequest(req.0, hdrs, None, 0, 0, 0).map_err(map)?,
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
            let pace = crate::debugreq::parse_header(text_header(req.0, crate::debugreq::PACE_HEADER).as_deref());
            let wanted = crate::debugreq::parse_header(text_header(req.0, crate::update::WANTED_HEADER).as_deref());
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
            Ok(Reply { status: status as u16, body: String::from_utf8_lossy(&out).into_owned(), retry_after, version, tested, debug, pace, wanted })
        }
    }
}

#[cfg(not(windows))]
mod transport {
    use super::{NetError, Pace, Reply, Url, MAX_BODY};
    use std::time::Duration;

    /// `ureq` here never follows a redirect (`max_redirects(0)`), so `_redirects` changes nothing.
    /// A paced body waits for its pace as a whole, then goes at once.
    pub fn request(method: &str, u: &Url, headers: &[(&str, &str)], body: Option<&[u8]>, timeout: Duration, via: Option<std::net::IpAddr>, _redirects: bool, pace: Pace) -> Result<Reply, NetError> {
        if via.is_some() {
            return Err(NetError::Offline);
        }
        if let (Some(b), Some((pace, _))) = (body, pace) {
            pace(b.len());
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
        let pace = crate::debugreq::parse_header(header(crate::debugreq::PACE_HEADER).as_deref());
        let wanted = crate::debugreq::parse_header(header(crate::update::WANTED_HEADER).as_deref());
        let body = resp.body_mut().with_config().limit(MAX_BODY as u64).read_to_string().map_err(map)?;
        Ok(Reply { status, body, retry_after, version, tested, debug, pace, wanted })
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

    /// A debug upload to a server that names a pace goes packed with gzip and piece by piece at
    /// that pace: the server gets the length first and the body over the time the pace asks, and
    /// unpacks it to the very bytes. To a server that names none (before 1.3.227) it goes as before,
    /// whole and unpacked.
    #[cfg(windows)]
    #[test]
    fn a_paced_upload_comes_packed_and_slowly() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                let head_end = loop {
                    if let Some(p) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                    let n = s.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                };
                let head = String::from_utf8_lossy(&req[..head_end]).to_lowercase();
                let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).unwrap().trim().parse().unwrap();
                let first = std::time::Instant::now();
                while req.len() < head_end + len {
                    let n = s.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                }
                let came = first.elapsed();
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
                seen.push((head, req[head_end..].to_vec(), came));
            }
            seen
        });
        let mut x = 0x2545_f491u32;
        let body: Vec<u8> = (0..60_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        const RATE: u64 = 30_000;
        let url = format!("http://127.0.0.1:{port}/api/v1/diag-report");
        let pacer = crate::debugreq::Pacer::new();
        // Timed on the sending side: the server may wake late for pieces already waiting (under the
        // load of a release's tests it measured 3 % short, 21.10.2026).
        let t = std::time::Instant::now();
        assert_eq!(post_packed(&url, &[], &body, Duration::from_secs(30), Some(RATE), &pacer, true).unwrap().status, 200);
        let took = t.elapsed();
        assert_eq!(post_packed(&url, &[], &body, Duration::from_secs(30), None, &pacer, true).unwrap().status, 200);
        let seen = server.join().unwrap();
        let (head, got, _) = &seen[0];
        assert!(head.contains("content-encoding: gzip\r\n"), "{head}");
        let mut unpacked = Vec::new();
        flate2::read::GzDecoder::new(&got[..]).read_to_end(&mut unpacked).unwrap();
        assert_eq!(unpacked, body);
        let paced = Duration::from_secs_f64(got.len() as f64 / RATE as f64) - crate::debugreq::AHEAD - Duration::from_millis(100);
        assert!(took >= paced, "the body went in {took:?}, at the pace {paced:?}");
        let (head, got, _) = &seen[1];
        assert!(!head.contains("content-encoding"), "{head}");
        assert_eq!(got, &body);
    }

    /// The tracker asks for answers packed with gzip and unpacks them itself (WinHTTP): the market
    /// server's big lists cross the line in a fraction of their size.
    #[cfg(windows)]
    #[test]
    fn answers_come_packed_and_are_unpacked() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let list = br#"{"items":["Elunium","Oridecon","Red Potion"]}"#.repeat(40);
        let packed = gzip(&list);
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                req.extend_from_slice(&buf[..n]);
            }
            s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", packed.len()).as_bytes()).unwrap();
            s.write_all(&packed).unwrap();
            String::from_utf8_lossy(&req).to_lowercase()
        });
        let r = get(&format!("http://127.0.0.1:{port}/api/v1/items?q="), &[], Duration::from_secs(5)).unwrap();
        let head = server.join().unwrap();
        assert!(head.lines().any(|l| l.starts_with("accept-encoding:") && l.contains("gzip")), "{head}");
        assert_eq!(r.body.as_bytes(), &list[..]);
    }

    #[test]
    fn query_values() {
        assert_eq!(enc("Red Potion"), "Red%20Potion");
        assert_eq!(enc("+7 Blade"), "%2B7%20Blade");
        assert_eq!(enc("Monster's Feed"), "Monster%27s%20Feed");
        assert_eq!(enc("Ä"), "%C3%84");
    }
}
