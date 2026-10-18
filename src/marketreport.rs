//! What a tracker reports to the market server when its market reading saw stores but not one
//! store row went out: that client's lines of the market log (`debug/markt-protokoll.txt`, what
//! was read and why it waited or went nowhere), what it knew of the map, and its newest tuning
//! picture of a store window (every text but item rows and window words painted over, see
//! `market_ocr::tuning_picture`). Rows held back on a player's PC never reach the server, so
//! without this the server PC sees nothing at all (16.10.2026: a colleague walked the market for
//! hours, not one store row came, and nothing told why).
//!
//! The same report comes for another reason (`REASON_MAP`): a client that read no map name for
//! minutes after a loading screen, with what each map reader saw and the top right corner of its
//! picture. On 16.10.2026 a player's tracker (a picture of 1920 x 1113) kept the town it had
//! left for three hours, and no picture of it ever came to tell why its name box was not read.
//!
//! And for a third (`REASON_LOOT`): a hunting character that picks things up (its weight rises)
//! while not one item message is read, with its chat windows.
//!
//! And for a fourth (`REASON_DISPLAY`): a game with its UI scaling on (it draws smaller and
//! stretches the picture, see `uiscale`), with pieces of its picture where the readers look.
//!
//! The server keeps each report as a text file, with the picture beside it when there is one, in
//! `markt-meldungen/` next to its database ([`store`]), the map reports in `map-meldungen/`, the
//! loot reports in `loot-meldungen/`, the display reports in `anzeige-meldungen/`, at most
//! [`KEEP`] of each; nothing of it goes to other
//! players. A report names the random
//! installation id of the tracker, never an address.

use crate::namereport::{base64_decode, base64_encode};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Seconds from a client's first market note without one store row going out, before it reports.
pub const AFTER_SECS: f64 = 180.0;
/// Reports a tracker sends per run (one per client at most).
pub const PER_RUN: usize = 2;
/// What a report may carry: lines of the state and of the log, the length of one, the picture's
/// bytes. All of it within the server's 512 KB of a request.
pub const MAX_STATE: usize = 12;
pub const MAX_LINES: usize = 120;
pub const MAX_LINE: usize = 600;
pub const MAX_PICTURE: usize = 200 * 1024;
/// Lines of the Shop Search kept in the log: it notes every page several times a second and
/// would push the store's lines out.
pub const SEARCH_LINES: usize = 20;
/// The top right corner of the game window sent while the map is not known: the minimap, the
/// map box under it and the coordinates, also where they sit lower than usual.
pub const CORNER: (u32, u32) = (180, 250);
/// What the picture shows: a store window, or that corner.
pub const PICTURE_STORE: &str = "laden";
pub const PICTURE_CORNER: &str = "ecke";
/// The server's folder of reports, next to its database.
pub const DIR: &str = "markt-meldungen";
/// Why a report came: its market reading sent no store row (empty, as in every report before
/// there were map reports), or no map name was read for `MAP_AFTER_SECS` after a loading
/// screen; the server's folder of those.
pub const REASON_MAP: &str = "map";
pub const MAP_DIR: &str = "map-meldungen";
/// Seconds after the last loading screen without a map read before a client reports.
pub const MAP_AFTER_SECS: f64 = 180.0;
/// A third reason (`REASON_LOOT`): a hunting character's weight rose and its battle log showed
/// not one item message ("You got …"), so it has no Zeny/h. The report carries the client's
/// chat windows (`PICTURE_CHAT`) and what was read in them; the server keeps it in `LOOT_DIR`.
/// On 17.10.2026 NinaAckermann looted on Geffen Field for five hours with not one line read,
/// and no picture told whether her item messages were off or not read.
pub const REASON_LOOT: &str = "loot";
pub const LOOT_DIR: &str = "loot-meldungen";
pub const PICTURE_CHAT: &str = "chat";
/// A fourth reason (`REASON_DISPLAY`): the game's UI scaling is on, so its picture is stretched
/// and has to be undone before the readers, which know its letters and bars at their real size,
/// find anything (`uiscale`). The report carries pieces of the picture as the game stretched it
/// (`PICTURE_UI`), to check on the server PC that undoing it works on that PC too; the server
/// keeps it in `DISPLAY_DIR`. On 17.10.2026 Helly played at 130 %: his tracker never read a name
/// and sent no picture.
pub const REASON_DISPLAY: &str = "anzeige";
pub const DISPLAY_DIR: &str = "anzeige-meldungen";
pub const PICTURE_UI: &str = "oberflaeche";
/// Reports the server keeps; beyond, the oldest go.
pub const KEEP: usize = 500;

/// One report (`POST /api/v1/market-report`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct MarketReport {
    /// The tracker's installation id (the market worker sets it).
    pub install: String,
    /// The tracker's version.
    pub client: String,
    /// The game window's client size.
    pub window: (u32, u32),
    /// What the tracker knew when it reported (the map and its reads, rows read, sent, waiting).
    pub state: Vec<String>,
    /// The client's last lines of the market log, oldest first.
    pub log: Vec<String>,
    /// A picture as PNG, base64; empty without one.
    pub png: String,
    /// What it shows: `PICTURE_STORE` (empty from 1.3.94) or `PICTURE_CORNER`.
    pub picture: String,
    /// Why it came: empty for the market reading, `REASON_MAP`.
    pub reason: String,
}

/// The last `max` lines, each cut to `MAX_LINE` characters.
fn cut(lines: &[String], max: usize) -> Vec<String> {
    lines[lines.len().saturating_sub(max)..].iter().map(|l| l.chars().take(MAX_LINE).collect()).collect()
}

impl MarketReport {
    /// A report of the `state`, the log `lines` and the picture `png` (PNG bytes, may be none),
    /// cut to the limits; a picture beyond `MAX_PICTURE` stays out.
    pub fn new(window: (u32, u32), state: &[String], lines: &[String], png: Option<&[u8]>) -> MarketReport {
        MarketReport {
            install: String::new(),
            client: env!("CARGO_PKG_VERSION").to_string(),
            window,
            state: cut(state, MAX_STATE),
            log: cut(lines, MAX_LINES),
            png: png.filter(|p| p.len() <= MAX_PICTURE).map(base64_encode).unwrap_or_default(),
            picture: String::new(),
            reason: String::new(),
        }
    }

    /// Whether it tells of a map not read after a loading screen.
    pub fn of_map(&self) -> bool {
        self.reason == REASON_MAP
    }

    /// Whether it tells of loot without item messages.
    pub fn of_loot(&self) -> bool {
        self.reason == REASON_LOOT
    }

    /// Whether it tells of an interface drawn larger than 1:1.
    pub fn of_display(&self) -> bool {
        self.reason == REASON_DISPLAY
    }

    /// The server's folder for it, next to its database's folder `base`.
    pub fn folder(&self, base: &Path) -> std::path::PathBuf {
        base.join(match self.reason.as_str() {
            REASON_MAP => MAP_DIR,
            REASON_LOOT => LOOT_DIR,
            REASON_DISPLAY => DISPLAY_DIR,
            _ => DIR,
        })
    }

    /// Whether the server keeps it: a proper installation id and version, the state and the log
    /// within their limits, no picture or a PNG within its size. The picture's bytes (empty
    /// without one).
    pub fn check(&self) -> Result<Vec<u8>, &'static str> {
        if !(8..=64).contains(&self.install.len()) || !self.install.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("bad install id");
        }
        if self.client.is_empty() || self.client.len() > 20 || !self.client.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Err("bad client version");
        }
        if !["", PICTURE_STORE, PICTURE_CORNER, PICTURE_CHAT, PICTURE_UI].contains(&self.picture.as_str()) {
            return Err("bad picture kind");
        }
        if !["", REASON_MAP, REASON_LOOT, REASON_DISPLAY].contains(&self.reason.as_str()) {
            return Err("bad reason");
        }
        let bad = |l: &Vec<String>, max: usize| l.len() > max || l.iter().any(|l| l.chars().count() > MAX_LINE || l.chars().any(|c| c.is_control()));
        if bad(&self.state, MAX_STATE) || bad(&self.log, MAX_LINES) || self.log.is_empty() {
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
/// version, installation, window size, the state, then the log) and `.png` beside it when there
/// is a picture. Beyond `KEEP` reports the oldest go. The stem of the files.
pub fn store(dir: &Path, r: &MarketReport, png: &[u8], now: chrono::DateTime<chrono::Local>) -> std::io::Result<String> {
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
        match (png.is_empty(), r.picture.as_str()) {
            (true, _) => "keins",
            (false, PICTURE_CORNER) => "rechte obere Ecke des Spielfensters (Minimap, Map-Kasten, Koordinaten)",
            (false, PICTURE_CHAT) => "Chatfenster des Spiels untereinander, zuletzt die linke untere Ecke",
            (false, PICTURE_UI) => "Stücke des Spielbilds untereinander: links oben, unten Mitte (EXP-Leiste), rechts oben (Minimap), links unten (Chat)",
            _ => "Ladenfenster (Texte außer Itemzeilen übermalt)",
        }
    );
    if r.of_map() {
        text.push_str(&format!("Anlass: nach dem Ladebildschirm {} min lang keine Map gelesen\r\n\r\n", (MAP_AFTER_SECS / 60.0).round()));
    }
    if r.of_loot() {
        text.push_str("Anlass: beim Farmen kam Gewicht dazu, aber keine einzige Item-Meldung („You got …“) wurde gelesen\r\n\r\n");
    }
    if r.of_display() {
        text.push_str("Anlass: die UI-Skalierung des Spiels ist an (es zeichnet kleiner und zieht das Bild auf das Fenster auf)\r\n\r\n");
    }
    for l in r.state.iter().chain([String::new()].iter()).chain(r.log.iter()) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A report as the tracker makes it is checked and kept as text, with its picture when it has
    /// one; a wrong one is refused.
    #[test]
    fn reports_are_checked_and_kept() {
        let img = crate::imageops::Rgba { w: 4, h: 3, data: vec![200; 48] };
        let png = crate::imageops::png_bytes_rgba(img.w, img.h, &img.data).unwrap();
        let state = vec!["Map: keine frisch gelesen (zuletzt Prontera Market Street)".to_string()];
        let lines: Vec<String> = (0..130).map(|i| format!("16.10. 18:{i:02}:00  (Prontera Market Street)  Map nicht frisch gelesen: {i} Zeilen warten auf sie")).collect();
        let mut r = MarketReport::new((1920, 1080), &state, &lines, Some(&png));
        assert_eq!(r.log.len(), MAX_LINES);
        assert!(r.log[0].contains("10 Zeilen warten"), "{}", r.log[0]);
        assert_eq!(r.check(), Err("bad install id"), "the market worker sets it");
        r.install = "d1aa89c6b2f902374ca2987ef5b2e443".into();
        assert_eq!(r.check().as_deref(), Ok(&png[..]));
        let dir = std::env::temp_dir().join(format!("grindwatch_marketreport_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let now = chrono::Local::now();
        let stem = store(&dir, &r, &png, now).unwrap();
        assert!(stem.ends_with("_d1aa89c6"), "{stem}");
        assert_eq!(std::fs::read(dir.join(format!("{stem}.png"))).unwrap(), png);
        let text = std::fs::read_to_string(dir.join(format!("{stem}.txt"))).unwrap();
        assert!(text.contains("Spielfenster: 1920 x 1080") && text.contains("Map: keine frisch gelesen") && text.contains("129 Zeilen warten"), "{text}");
        // Without a picture: the text alone.
        let bare = MarketReport::new((1920, 1080), &state, &lines, None);
        let bare = MarketReport { install: r.install.clone(), ..bare };
        assert_eq!(bare.check(), Ok(Vec::new()));
        let again = store(&dir, &bare, &[], now).unwrap();
        assert_ne!(again, stem, "the same second again: a second file, not over the first");
        assert!(dir.join(format!("{again}.txt")).exists() && !dir.join(format!("{again}.png")).exists());
        // The corner while the map is not known.
        let corner = MarketReport { picture: PICTURE_CORNER.into(), ..r.clone() };
        assert!(corner.check().is_ok());
        let third = store(&dir, &corner, &png, now).unwrap();
        assert!(std::fs::read_to_string(dir.join(format!("{third}.txt"))).unwrap().contains("Bild: rechte obere Ecke des Spielfensters"));
        // A map not read after a loading screen: said so on top.
        let map = MarketReport { picture: PICTURE_CORNER.into(), reason: REASON_MAP.into(), ..r.clone() };
        assert!(map.of_map() && map.check().is_ok());
        let fourth = store(&dir, &map, &png, now).unwrap();
        let text = std::fs::read_to_string(dir.join(format!("{fourth}.txt"))).unwrap();
        assert!(text.contains("Anlass: nach dem Ladebildschirm 3 min lang keine Map gelesen"), "{text}");
        assert!(!std::fs::read_to_string(dir.join(format!("{third}.txt"))).unwrap().contains("Anlass"));
        // An interface drawn larger: its own folder, said so on top.
        let display = MarketReport { picture: PICTURE_UI.into(), reason: REASON_DISPLAY.into(), ..r.clone() };
        assert!(display.of_display() && display.check().is_ok());
        assert!(display.folder(&dir).ends_with(DISPLAY_DIR));
        let fifth = store(&dir, &display, &png, now).unwrap();
        let text = std::fs::read_to_string(dir.join(format!("{fifth}.txt"))).unwrap();
        assert!(text.contains("Anlass: die UI-Skalierung des Spiels ist an") && text.contains("Bild: Stücke des Spielbilds"), "{text}");
        // Refused: no PNG, a control character, no log at all, a strange version, picture or reason.
        for bad in [
            MarketReport { reason: "alles".into(), ..r.clone() },
            MarketReport { picture: "bildschirm".into(), ..r.clone() },
            MarketReport { png: base64_encode(b"GIF89a"), ..r.clone() },
            MarketReport { log: vec!["a\u{7}b".into()], ..r.clone() },
            MarketReport { log: Vec::new(), ..r.clone() },
            MarketReport { client: "1.3; rm".into(), ..r.clone() },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
