//! HTTP GET for the update: the release info from the GitHub API and the files of a release.
//! Same clients as the Telegram notifications (`crate::telegram`): WinHTTP from the system on
//! Windows (its proxy settings and certificate store, no extra DLL), `ureq` with rustls on the
//! Linux development builds. Unlike Telegram this needs GET, redirects (GitHub serves release
//! files from another host) and bodies far larger than one message, so the body is streamed.

use super::UpdError;
use std::time::Duration;

/// What the update reads from an answer besides the body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub etag: Option<String>,
    /// `Retry-After` (seconds).
    pub retry_after: Option<u64>,
    /// `X-RateLimit-Remaining` and `X-RateLimit-Reset` (Unix time) of the GitHub API.
    pub rate_remaining: Option<u64>,
    pub rate_reset: Option<u64>,
    /// The start of the body of an answer that is no success, for GitHub's error message.
    pub error_body: String,
}

/// Largest error body kept.
const ERROR_BODY: usize = 16 * 1024;

/// A URL split for WinHTTP: scheme, host, port, path with query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub https: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn split_url(url: &str) -> Option<Target> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else {
        (false, url.strip_prefix("http://")?)
    };
    let (host_port, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (host_port, if https { 443 } else { 80 }),
    };
    let ok = !host.is_empty() && !host.contains(['@', ' ', '?', '#']) && !path.contains([' ', '\r', '\n']);
    ok.then(|| Target { https, host: host.to_string(), port, path: path.to_string() })
}

fn header_u64(v: Option<&str>) -> Option<u64> {
    v.and_then(|s| s.trim().parse().ok())
}

/// GET `url` with extra request headers. A 2xx body goes to `sink` piece by piece (at most
/// `limit` bytes, more is an error); any other answer keeps its start in `Reply::error_body`.
/// Redirects are followed. `timeout` is the longest wait for any single step (connect, answer,
/// next piece of the body), so a slow but steady download never times out.
pub fn get(url: &str, headers: &[(&str, &str)], timeout: Duration, limit: u64, sink: &mut dyn FnMut(&[u8]) -> Result<(), UpdError>) -> Result<Reply, UpdError> {
    let t = split_url(url).ok_or(UpdError::BadAnswer)?;
    transport::get(url, &t, headers, timeout, limit, sink)
}

#[cfg(windows)]
mod transport {
    use super::{header_u64, Reply, Target, UpdError, ERROR_BODY};
    use std::ffi::c_void;
    use std::time::Duration;
    use windows::core::{w, HSTRING, PCWSTR};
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

    fn map_code(code: u32) -> UpdError {
        match code {
            ERROR_WINHTTP_TIMEOUT => UpdError::Timeout,
            ERROR_WINHTTP_SECURE_FAILURE | ERROR_WINHTTP_SECURE_FAILURE_PROXY => UpdError::Tls,
            _ => UpdError::Offline,
        }
    }

    fn map(e: windows::core::Error) -> UpdError {
        map_code(e.code().0 as u32 & 0xFFFF)
    }

    fn last() -> UpdError {
        map_code(unsafe { windows::Win32::Foundation::GetLastError().0 })
    }

    /// A response header of the open request `req` as text (`WINHTTP_QUERY_CUSTOM` with its
    /// name), if present.
    fn header(req: *mut c_void, name: &str) -> Option<String> {
        let name = HSTRING::from(name);
        let mut buf = vec![0u16; 256];
        let mut size = (buf.len() * 2) as u32;
        let mut index = 0u32;
        unsafe {
            WinHttpQueryHeaders(req, WINHTTP_QUERY_CUSTOM, &name, Some(buf.as_mut_ptr() as *mut c_void), &mut size, &mut index).ok()?;
        }
        let n = (size as usize / 2).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]))
    }

    pub fn get(_url: &str, t: &Target, headers: &[(&str, &str)], timeout: Duration, limit: u64, sink: &mut dyn FnMut(&[u8]) -> Result<(), UpdError>) -> Result<Reply, UpdError> {
        unsafe {
            let agent = HSTRING::from(super::super::user_agent());
            // The system's proxy settings (automatic since Windows 8.1, else the WinHTTP ones).
            let mut s = WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            if s.is_null() {
                s = WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            }
            let session = Handle(s);
            if session.0.is_null() {
                return Err(last());
            }
            let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            // The receive timeout counts per read, so it never cuts off a steady download.
            let _ = WinHttpSetTimeouts(session.0, ms, ms, ms, ms);
            let host = HSTRING::from(t.host.as_str());
            let conn = Handle(WinHttpConnect(session.0, &host, t.port, 0));
            if conn.0.is_null() {
                return Err(last());
            }
            let path = HSTRING::from(t.path.as_str());
            let flags = if t.https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let req = Handle(WinHttpOpenRequest(conn.0, w!("GET"), &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
            if req.0.is_null() {
                return Err(last());
            }
            let _ = WinHttpSetTimeouts(req.0, ms, ms, ms, ms);
            let _ = WinHttpSetOption(Some(req.0 as *const c_void), WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, Some(&(ms as u32).to_ne_bytes()));
            // The market server packs the program with gzip from 1.3.228 (10.8 MB instead of
            // 27.1): WinHTTP asks for it and unpacks by itself, so the checksum and the sizes hold
            // for the program as it is (Windows 8.1 and newer; older ones get it unpacked).
            let _ = WinHttpSetOption(Some(req.0 as *const c_void), WINHTTP_OPTION_DECOMPRESSION, Some(&(WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE).to_ne_bytes()));
            // Redirects: WinHTTP follows them by itself, except from HTTPS down to HTTP.
            let extra: String = headers.iter().map(|(k, v)| format!("{}: {}\r\n", k, v)).collect();
            let extra: Vec<u16> = extra.encode_utf16().collect();
            WinHttpSendRequest(req.0, if extra.is_empty() { None } else { Some(&extra) }, None, 0, 0, 0).map_err(map)?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(map)?;
            let mut status: u32 = 0;
            let mut size = std::mem::size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut size,
                std::ptr::null_mut(),
            )
            .map_err(map)?;
            let mut reply = Reply {
                status: status as u16,
                etag: header(req.0, "ETag"),
                retry_after: header_u64(header(req.0, "Retry-After").as_deref()),
                rate_remaining: header_u64(header(req.0, "X-RateLimit-Remaining").as_deref()),
                rate_reset: header_u64(header(req.0, "X-RateLimit-Reset").as_deref()),
                error_body: String::new(),
            };
            let ok = (200..300).contains(&reply.status);
            let mut got: u64 = 0;
            let mut err = Vec::new();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut n = 0u32;
                WinHttpReadData(req.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut n).map_err(map)?;
                if n == 0 {
                    break;
                }
                let piece = &buf[..n as usize];
                if ok {
                    got += n as u64;
                    if got > limit {
                        return Err(UpdError::TooLarge);
                    }
                    sink(piece)?;
                } else {
                    err.extend_from_slice(piece);
                    if err.len() >= ERROR_BODY {
                        break;
                    }
                }
            }
            reply.error_body = String::from_utf8_lossy(&err[..err.len().min(ERROR_BODY)]).into_owned();
            Ok(reply)
        }
    }
}

#[cfg(not(windows))]
mod transport {
    use super::{header_u64, Reply, Target, UpdError, ERROR_BODY};
    use std::io::Read;
    use std::time::Duration;

    pub fn get(url: &str, t: &Target, headers: &[(&str, &str)], timeout: Duration, limit: u64, sink: &mut dyn FnMut(&[u8]) -> Result<(), UpdError>) -> Result<Reply, UpdError> {
        let mut cfg = ureq::Agent::config_builder()
            .timeout_connect(Some(timeout))
            .timeout_recv_response(Some(timeout))
            // ureq has no per-read timeout; a whole release file gets a generous one.
            .timeout_recv_body(Some(timeout * 60))
            .http_status_as_error(false)
            .max_redirects(5)
            .user_agent(super::super::user_agent());
        if !t.https {
            // Only a local test server is spoken to without TLS: no proxy for it.
            cfg = cfg.proxy(None);
        }
        let agent = ureq::Agent::new_with_config(cfg.build());
        let map = |e: ureq::Error| match e {
            ureq::Error::Timeout(_) => UpdError::Timeout,
            ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::Pem(_) => UpdError::Tls,
            ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut => UpdError::Timeout,
            _ => UpdError::Offline,
        };
        let mut req = agent.get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut resp = req.call().map_err(map)?;
        let h = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let mut reply = Reply {
            status: resp.status().as_u16(),
            etag: h("etag"),
            retry_after: header_u64(h("retry-after").as_deref()),
            rate_remaining: header_u64(h("x-ratelimit-remaining").as_deref()),
            rate_reset: header_u64(h("x-ratelimit-reset").as_deref()),
            error_body: String::new(),
        };
        let mut reader = resp.body_mut().as_reader();
        let mut buf = vec![0u8; 64 * 1024];
        if (200..300).contains(&reply.status) {
            let mut got: u64 = 0;
            loop {
                let n = reader.read(&mut buf).map_err(|e| if e.kind() == std::io::ErrorKind::TimedOut { UpdError::Timeout } else { UpdError::Offline })?;
                if n == 0 {
                    break;
                }
                got += n as u64;
                if got > limit {
                    return Err(UpdError::TooLarge);
                }
                sink(&buf[..n])?;
            }
        } else {
            let mut err = Vec::new();
            let _ = reader.take(ERROR_BODY as u64).read_to_end(&mut err);
            reply.error_body = String::from_utf8_lossy(&err).into_owned();
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(
            split_url("https://api.github.com/repos/I-am-Machine/grindwatch/releases/latest"),
            Some(Target { https: true, host: "api.github.com".into(), port: 443, path: "/repos/I-am-Machine/grindwatch/releases/latest".into() })
        );
        assert_eq!(
            split_url("http://127.0.0.1:8123/dl/Grindwatch.exe?x=1"),
            Some(Target { https: false, host: "127.0.0.1".into(), port: 8123, path: "/dl/Grindwatch.exe?x=1".into() })
        );
        assert_eq!(split_url("https://github.com").unwrap().path, "/");
        assert_eq!(split_url("ftp://x/y"), None);
        assert_eq!(split_url("https://:80/x"), None);
        assert_eq!(split_url("https://user@evil/x"), None);
        assert_eq!(split_url("http://h:notaport/x"), None);
    }
}
