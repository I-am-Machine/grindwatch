//! What a tracker reports to the market server when a character's name stays unreadable: the
//! name log of that client (`debug/namen-protokoll.txt`, see the engine's `name_log`) and a
//! picture of what it read there (the Basic Information window, or the strip with the line over
//! the HP bar). A name the reader misses ("Hödr" of a player on 2026-10-16, his card stuck at
//! "Name wird erkannt…") is then seen on the server PC without asking the player for files.
//!
//! The server keeps each report as a picture and a text file in `namen-meldungen/` next to its
//! database ([`store`]), at most [`KEEP`] of them; nothing of it goes to other players. A report
//! names the random installation id of the tracker, never an address.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Seconds a client goes without a name, from when it was first seen, before it reports.
pub const AFTER_SECS: f64 = 180.0;
/// Reports a tracker sends per run (one per client at most).
pub const PER_RUN: usize = 3;
/// What a report may carry: log lines, the length of one, the picture's bytes.
pub const MAX_LINES: usize = 60;
pub const MAX_LINE: usize = 600;
pub const MAX_PICTURE: usize = 256 * 1024;
/// The server's folder of reports, next to its database.
pub const DIR: &str = "namen-meldungen";
/// Reports the server keeps; beyond, the oldest go.
pub const KEEP: usize = 500;

/// One report (`POST /api/v1/name-report`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct NameReport {
    /// The tracker's installation id (the market worker sets it).
    pub install: String,
    /// The tracker's version.
    pub client: String,
    /// The game window's client size.
    pub window: (u32, u32),
    /// What the picture shows: "fenster" (Basic Information) or "zeile" (the line over the HP
    /// bar).
    pub what: String,
    /// The client's last lines of the name log, oldest first.
    pub log: Vec<String>,
    /// The picture as PNG, base64.
    pub png: String,
}

impl NameReport {
    /// A report of the picture `png` (PNG bytes; empty for none, when the game window was read
    /// from the visible screen) and the log `lines`, cut to the limits (the last `MAX_LINES`
    /// lines, each to `MAX_LINE` characters).
    pub fn new(window: (u32, u32), what: &str, lines: &[String], png: &[u8]) -> NameReport {
        let log = lines[lines.len().saturating_sub(MAX_LINES)..].iter().map(|l| l.chars().take(MAX_LINE).collect()).collect();
        NameReport { install: String::new(), client: env!("CARGO_PKG_VERSION").to_string(), window, what: what.to_string(), log, png: base64_encode(png) }
    }

    /// Whether the server keeps it: a proper installation id and version, a known kind of
    /// picture, the log within its limits, no picture or a PNG within its size. The picture's
    /// bytes (empty without one).
    pub fn check(&self) -> Result<Vec<u8>, &'static str> {
        if !(8..=64).contains(&self.install.len()) || !self.install.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("bad install id");
        }
        if self.client.is_empty() || self.client.len() > 20 || !self.client.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Err("bad client version");
        }
        if !["fenster", "zeile"].contains(&self.what.as_str()) {
            return Err("bad picture kind");
        }
        if self.log.len() > MAX_LINES || self.log.iter().any(|l| l.chars().count() > MAX_LINE || l.chars().any(|c| c.is_control())) {
            return Err("bad log");
        }
        if self.png.is_empty() {
            return Ok(Vec::new());
        }
        if self.png.len() > MAX_PICTURE * 4 / 3 + 4 {
            return Err("picture too large");
        }
        let png = base64_decode(&self.png).ok_or("bad picture")?;
        if png.len() > MAX_PICTURE || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("bad picture");
        }
        Ok(png)
    }
}

/// Keeps a checked report in `dir`: `<date>_<time>_<install's first 8>.txt` (when it came,
/// version, installation, window size, picture, then the log) and `.png` beside it when there is
/// a picture. Beyond `KEEP` reports the oldest go. The stem of the files.
pub fn store(dir: &Path, r: &NameReport, png: &[u8], now: chrono::DateTime<chrono::Local>) -> std::io::Result<String> {
    std::fs::create_dir_all(dir)?;
    let base = format!("{}_{}", now.format("%Y-%m-%d_%H%M%S"), &r.install[..8.min(r.install.len())]);
    let mut stem = base.clone();
    let mut n = 2;
    while dir.join(format!("{stem}.txt")).exists() {
        stem = format!("{base}_{n}");
        n += 1;
    }
    if !png.is_empty() {
        std::fs::write(dir.join(format!("{stem}.png")), png)?;
    }
    let mut text = format!(
        "Gekommen: {}\r\nVersion: {}\r\nInstallation: {}\r\nSpielfenster: {} x {}\r\nBild: {}\r\n\r\n",
        now.format("%d.%m.%Y %H:%M:%S"),
        r.client,
        r.install,
        r.window.0,
        r.window.1,
        match (png.is_empty(), r.what.as_str()) {
            (true, _) => "keins",
            (false, "fenster") => "Fenster Basic Information",
            _ => "Zeile über der HP-Leiste",
        }
    );
    for l in &r.log {
        text.push_str(l);
        text.push_str("\r\n");
    }
    std::fs::write(dir.join(format!("{stem}.txt")), text)?;
    // The oldest beyond KEEP go (by name: the names start with the time).
    let mut stems: Vec<String> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".txt")).map(str::to_string))
        .collect();
    stems.sort();
    for old in &stems[..stems.len().saturating_sub(KEEP)] {
        let _ = std::fs::remove_file(dir.join(format!("{old}.txt")));
        let _ = std::fs::remove_file(dir.join(format!("{old}.png")));
    }
    Ok(stem)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { B64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Standard base64 with padding back to bytes; `None` for anything else.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.as_bytes();
    if s.len() % 4 != 0 {
        return None;
    }
    let val = |c: u8| B64.iter().position(|&b| b == c).map(|p| p as u32);
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for (k, q) in s.chunks(4).enumerate() {
        let last = k + 1 == s.len() / 4;
        let pad = q.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for &c in &q[..4 - pad] {
            n = n << 6 | val(c)?;
        }
        n <<= 6 * pad as u32;
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_both_ways() {
        for (raw, enc) in [(&b""[..], ""), (b"f", "Zg=="), (b"fo", "Zm8="), (b"foo", "Zm9v"), (b"foobar", "Zm9vYmFy")] {
            assert_eq!(base64_encode(raw), enc);
            assert_eq!(base64_decode(enc).as_deref(), Some(raw));
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(base64_decode(&base64_encode(&all)), Some(all));
        for bad in ["Zg=", "Z===", "Zg==Zg==", "Zm9*"] {
            assert_eq!(base64_decode(bad), None, "{bad}");
        }
    }

    /// A report as the tracker makes it is checked and kept as picture and text; a wrong one is
    /// refused; beyond `KEEP` the oldest go.
    #[test]
    fn reports_are_checked_and_kept() {
        let img = crate::imageops::Rgba { w: 4, h: 3, data: vec![200; 48] };
        let png = crate::imageops::png_bytes_rgba(img.w, img.h, &img.data).unwrap();
        let lines: Vec<String> = (0..70).map(|i| format!("Zeile {i}: Name aus den Pixeln „Hödr“")).collect();
        let mut r = NameReport::new((1024, 768), "fenster", &lines, &png);
        assert_eq!(r.log.len(), MAX_LINES);
        assert_eq!(r.log[0], "Zeile 10: Name aus den Pixeln „Hödr“");
        assert_eq!(r.check(), Err("bad install id"), "the market worker sets it");
        r.install = "a1b2c3d4-e5f6".into();
        assert_eq!(r.check().as_deref(), Ok(&png[..]));
        let dir = std::env::temp_dir().join(format!("grindwatch_namereport_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let now = chrono::Local::now();
        let stem = store(&dir, &r, &png, now).unwrap();
        assert!(stem.ends_with("_a1b2c3d4"), "{stem}");
        assert_eq!(std::fs::read(dir.join(format!("{stem}.png"))).unwrap(), png);
        let text = std::fs::read_to_string(dir.join(format!("{stem}.txt"))).unwrap();
        assert!(text.contains("Spielfenster: 1024 x 768") && text.contains("Fenster Basic Information") && text.contains("Zeile 69: Name aus den Pixeln „Hödr“"), "{text}");
        // The same second again: a second file, not over the first.
        let again = store(&dir, &r, &png, now).unwrap();
        assert_ne!(again, stem);
        // Without a picture (the game window read from the screen): the text alone.
        let bare = NameReport::new((1024, 768), "zeile", &lines, &[]);
        let bare = NameReport { install: r.install.clone(), ..bare };
        assert_eq!(bare.check(), Ok(Vec::new()));
        let alone = store(&dir, &bare, &[], now).unwrap();
        assert!(!dir.join(format!("{alone}.png")).exists());
        assert!(std::fs::read_to_string(dir.join(format!("{alone}.txt"))).unwrap().contains("Bild: keins"));
        // Refused: another kind of picture, no PNG, a control character in the log.
        for bad in [
            NameReport { what: "bild".into(), ..r.clone() },
            NameReport { png: base64_encode(b"GIF89a"), ..r.clone() },
            NameReport { log: vec!["a\u{7}b".into()], ..r.clone() },
            NameReport { client: "1.3; rm".into(), ..r.clone() },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
