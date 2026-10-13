//! A minimal client for the DevTools protocol of a Chromium browser (Edge, Chrome) that the
//! tracker started itself for the calculator window: plain HTTP for the list of pages and a
//! WebSocket to one page, both to 127.0.0.1 only. Just enough to add a script to the page, run
//! JavaScript in it and read the result; no crate needed for it.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

const CONNECT: Duration = Duration::from_millis(1500);

fn addr(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// GET `path` from the browser's DevTools HTTP server; the body.
pub fn http_get(port: u16, path: &str) -> Result<String, String> {
    let mut s = TcpStream::connect_timeout(&addr(port), CONNECT).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    s.set_write_timeout(Some(Duration::from_secs(5))).ok();
    write!(s, "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", path, port).map_err(|e| e.to_string())?;
    // The browser keeps the connection open after the answer: read as far as Content-Length says.
    let mut raw = Vec::new();
    let mut buf = [0u8; 16384];
    loop {
        let n = match s.read(&mut buf) {
            Ok(n) => n,
            Err(e) if raw.is_empty() => return Err(e.to_string()),
            Err(_) => 0,
        };
        raw.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&raw);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let lower = head.to_ascii_lowercase();
            let len = lower.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok());
            let complete = match len {
                Some(len) => body.len() >= len,
                None => n == 0 || (lower.contains("chunked") && body.ends_with("0\r\n\r\n")),
            };
            if complete {
                if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
                    return Err(head.lines().next().unwrap_or("").to_string());
                }
                if lower.contains("transfer-encoding: chunked") {
                    return Ok(dechunk(body));
                }
                return Ok(match len {
                    Some(len) => String::from_utf8_lossy(&body.as_bytes()[..len.min(body.len())]).into_owned(),
                    None => body.to_string(),
                });
            }
        }
        if n == 0 {
            return Err("keine HTTP-Antwort".into());
        }
    }
}

fn dechunk(mut body: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = body.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 || rest.len() < n {
            break;
        }
        out.push_str(&rest[..n]);
        body = rest[n..].trim_start_matches("\r\n");
    }
    out
}

/// One page of the browser.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub id: String,
    pub url: String,
    pub title: String,
    pub ws: String,
}

pub fn targets(port: u16) -> Result<Vec<Target>, String> {
    let v: Value = serde_json::from_str(&http_get(port, "/json/list")?).map_err(|e| e.to_string())?;
    Ok(v.as_array()
        .map(|a| {
            a.iter()
                .filter(|t| t["type"] == "page")
                .filter_map(|t| {
                    Some(Target {
                        id: t["id"].as_str()?.to_string(),
                        url: t["url"].as_str().unwrap_or("").to_string(),
                        title: t["title"].as_str().unwrap_or("").to_string(),
                        ws: t["webSocketDebuggerUrl"].as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(data: &[u8]) -> String {
    let mut out = String::new();
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Not for secrets: the WebSocket key and the frame masks only have to vary.
fn noise(state: &mut u64) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state >> 16) as u32
}

/// A client frame: final, masked (clients must mask), with `opcode`.
pub fn encode_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut f = vec![0x80 | opcode];
    let n = payload.len();
    if n < 126 {
        f.push(0x80 | n as u8);
    } else if n <= 0xFFFF {
        f.push(0x80 | 126);
        f.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        f.push(0x80 | 127);
        f.extend_from_slice(&(n as u64).to_be_bytes());
    }
    f.extend_from_slice(&mask);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    f
}

/// A frame from `r`: (final, opcode, payload); masked frames are unmasked.
pub fn read_frame(r: &mut impl Read) -> std::io::Result<(bool, u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    r.read_exact(&mut h)?;
    let (fin, op, masked) = (h[0] & 0x80 != 0, h[0] & 0x0F, h[1] & 0x80 != 0);
    let mut n = (h[1] & 0x7F) as u64;
    if n == 126 {
        let mut b = [0u8; 2];
        r.read_exact(&mut b)?;
        n = u16::from_be_bytes(b) as u64;
    } else if n == 127 {
        let mut b = [0u8; 8];
        r.read_exact(&mut b)?;
        n = u64::from_be_bytes(b);
    }
    if n > 256 << 20 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut mask = [0u8; 4];
    if masked {
        r.read_exact(&mut mask)?;
    }
    let mut p = vec![0u8; n as usize];
    r.read_exact(&mut p)?;
    if masked {
        for (i, b) in p.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Ok((fin, op, p))
}

/// A DevTools session with one page.
pub struct Session {
    s: TcpStream,
    next_id: u64,
    rng: u64,
}

impl Session {
    pub fn connect(ws_url: &str) -> Result<Session, String> {
        let rest = ws_url.strip_prefix("ws://").ok_or("keine ws-Adresse")?;
        let (host, path) = rest.split_once('/').ok_or("keine ws-Adresse")?;
        let port: u16 = host.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).ok_or("kein Port")?;
        // Only the browser on this PC.
        if !(host.starts_with("127.0.0.1:") || host.starts_with("localhost:")) {
            return Err("nur 127.0.0.1".into());
        }
        let mut s = TcpStream::connect_timeout(&addr(port), CONNECT).map_err(|e| e.to_string())?;
        s.set_nodelay(true).ok();
        s.set_write_timeout(Some(Duration::from_secs(5))).ok();
        s.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        let mut rng = clock ^ (std::process::id() as u64) << 32 ^ 0x9E37_79B9_7F4A_7C15;
        let key: Vec<u8> = (0..4).flat_map(|_| noise(&mut rng).to_le_bytes()).collect();
        // No Origin header: the browser takes connections without one from local programs.
        write!(
            s,
            "GET /{} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\r\n",
            path,
            host,
            base64(&key)
        )
        .map_err(|e| e.to_string())?;
        // The answer's head, byte by byte: the first frame may follow right behind it.
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut b).map_err(|e| e.to_string())?;
            head.push(b[0]);
            if head.len() > 8192 {
                return Err("Antwort zu lang".into());
            }
        }
        let head = String::from_utf8_lossy(&head);
        if !head.starts_with("HTTP/1.1 101") {
            return Err(head.lines().next().unwrap_or("").to_string());
        }
        Ok(Session { s, next_id: 1, rng })
    }

    fn send(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mask = noise(&mut self.rng).to_le_bytes();
        self.s.write_all(&encode_frame(opcode, payload, mask)).map_err(|e| e.to_string())
    }

    /// The next text message; answers pings, ends with Err when the page is gone.
    fn recv(&mut self, deadline: Instant) -> Result<String, String> {
        let mut msg = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("Zeitüberschreitung".into());
            }
            self.s.set_read_timeout(Some(left)).ok();
            let (fin, op, p) = read_frame(&mut self.s).map_err(|e| e.to_string())?;
            match op {
                0x1 | 0x0 => {
                    msg.extend_from_slice(&p);
                    if fin {
                        return Ok(String::from_utf8_lossy(&msg).into_owned());
                    }
                }
                0x8 => return Err("geschlossen".into()),
                0x9 => self.send(0xA, &p)?,
                _ => {}
            }
        }
    }

    /// Calls `method` and waits for its answer; events in between are dropped.
    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({ "id": id, "method": method, "params": params }).to_string();
        self.send(0x1, msg.as_bytes())?;
        let deadline = Instant::now() + timeout;
        loop {
            let text = self.recv(deadline)?;
            let v: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if v["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(e) = v.get("error") {
                return Err(e["message"].as_str().unwrap_or("Fehler").to_string());
            }
            return Ok(v["result"].clone());
        }
    }

    /// Runs `expr` in the page; its value (strings come back as strings).
    pub fn eval(&mut self, expr: &str) -> Result<Value, String> {
        let r = self.call("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true }), Duration::from_secs(8))?;
        if let Some(ex) = r.get("exceptionDetails") {
            let text = ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or("Fehler im Skript");
            return Err(text.lines().next().unwrap_or("").to_string());
        }
        Ok(r["result"]["value"].clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_like_the_rfc() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0u8; 16]).len(), 24);
    }

    #[test]
    fn frames_round_trip() {
        for n in [0usize, 5, 125, 126, 300, 70_000] {
            let payload: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
            let f = encode_frame(0x1, &payload, [1, 2, 3, 4]);
            let (fin, op, p) = read_frame(&mut &f[..]).unwrap();
            assert!(fin);
            assert_eq!(op, 1);
            assert_eq!(p, payload);
        }
    }

    #[test]
    fn chunked_bodies() {
        assert_eq!(dechunk("5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"), "hello world");
    }
}
