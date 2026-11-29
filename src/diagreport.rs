//! Diagnostic pictures from the trackers to the market server: the whole picture of a game
//! window at a moment the tracker's reading of it looks wrong, with a sheet of what each reader
//! saw in that very picture and what the tracker knew of the client. Every tracker makes them and
//! keeps the newest [`QUEUE_MAX`]; they go only while the market server asks it for its debug
//! data (`debugreq`), as the logs do (`logreport`): until 1.3.225 they went without asking, over a
//! gigabyte a day. Only pictures of the game itself: none of a window read from the screen
//! (another program may lie in front), none of a login screen.
//!
//! Why: on 17.10.2026 Zantetzu's hunting character showed "Nicht im Spiel" in a dark cave. His
//! logs told when, never why; the one picture that told it was a screenshot he sent by hand, and
//! even after the fix (1.3.184) his log showed short "Lobby-Bild" moments nothing explained. With
//! players on every client size, look and layout, each has a slightly different problem; the
//! pictures have to come by themselves.
//!
//! Reasons ([`REASONS`]): a window taken for a lobby or loading screen for a moment while its
//! character played (`REASON_BLIP`), a window counted out of the game for a minute although its
//! screen's words tell no lobby screen (`REASON_OUT`), a character farming without EXP
//! (`REASON_EXP`), and one on the highest level farming without a kill seen (`REASON_KILLS`):
//! only when something looks wrong; and while asked, a sample of the damage per second
//! (`REASON_DPS`). Up to 1.3.226 also once a day per character a
//! picture of it playing (`REASON_DAY`, 441 MB from all trackers on 19.10.2026); none is made any
//! more, and one still waiting is dropped instead of sent.
//!
//! The engine puts a report into a queue in the data folder ([`queue`], the picture is made off
//! its thread); the market worker sends what waits ([`send`]) while asked. The server keeps them in
//! `diagnose-meldungen/<installation>/<day>/<time>_<window>_<reason>.png/.txt` next to its
//! database, at most [`CAP`] bytes and [`DAYS`] days; nothing of it goes to other players.

use crate::namereport::{base64_decode, base64_encode};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where they go on the server.
pub const PATH: &str = "/api/v1/diag-report";
/// Largest body the server takes on [`PATH`]: a picture of 2560 x 1440 as PNG and in base64.
pub const BODY: usize = 16 << 20;
/// Largest picture (PNG bytes).
pub const MAX_PICTURE: usize = 11 << 20;
/// The sheet: lines and their length.
pub const MAX_LINES: usize = 120;
pub const MAX_LINE: usize = 600;
/// The server's folder of them, next to its database.
pub const DIR: &str = "diagnose-meldungen";
/// What the server keeps of all of them.
pub const CAP: u64 = 6 << 30;
pub const DAYS: i64 = 30;
/// The queue in the tracker's data folder, and how many reports wait there at most (the oldest
/// go first: a tracker nobody asks keeps the newest few, not a disk full).
pub const QUEUE: &str = "debug/diagnose";
pub const QUEUE_MAX: usize = 12;
/// How long one sending may take.
pub const TIMEOUT: Duration = Duration::from_secs(180);

/// A window taken for a lobby or loading screen while its character played, back in the game
/// within seconds: the picture that looked like no game.
pub const REASON_BLIP: &str = "lobby-kurz";
/// A window out of the game for a minute although its screen's words tell no login, server list
/// or character select: perhaps the game, misread.
pub const REASON_OUT: &str = "nicht-im-spiel";
/// Once a day per character: the window while it plays, the player's layout. Made up to 1.3.226
/// only; the server still knows it for those trackers.
pub const REASON_DAY: &str = "tagesbild";
/// A character farming for 10 minutes without one EXP line read or estimated, while its weight
/// rose, monsters were hit or its EXP bar moved: the battle log and what the kill thread sees.
pub const REASON_EXP: &str = "exp-fehlt";
/// A character on the highest level (the game gives no EXP lines there, its kills come from the
/// monster bars alone) farming for 10 minutes while the kill thread saw no monster hit: the
/// window and how often and how fast the kill thread looked at it.
pub const REASON_KILLS: &str = "kills-fehlen";
/// While the market server asks the tracker for its debug data, once per client and run, a
/// character hitting monsters: the battle log as the game draws it and what the damage per second
/// made of its last reads (29.11.2026, Artjom: "sein sage macht 50-60k hits aber die dps ist
/// low"; what the lines of a caster look like and whether some scroll by unread was known only on
/// his PC). Made only while asked: nothing looks wrong, so none would be wanted otherwise.
pub const REASON_DPS: &str = "dps-stichprobe";
/// Every reason with what it means, for the server's sheet.
pub const REASONS: &[(&str, &str)] = &[
    (REASON_BLIP, "für einen Moment als Lobby- oder Ladebild gezählt, kurz danach wieder im Spiel"),
    (REASON_OUT, "seit einer Minute als „nicht im Spiel“ gezählt, die Texte des Bildes sagen aber keinen Login und keine Char-Auswahl"),
    (REASON_DAY, "Tagesbild: der Char beim Spielen, einmal am Tag"),
    (REASON_EXP, "jagt seit 10 Minuten mit Autohunt, aber keine EXP kam an (weder gelesen noch geschätzt), obwohl das Gewicht stieg, Monster getroffen wurden oder der EXP-Balken wuchs"),
    (REASON_KILLS, "Höchststufe (keine EXP-Zeilen, Kills nur aus den Monster-Balken), seit 10 Minuten Autohunt an, aber der Kill-Thread sah kein getroffenes Monster"),
    (REASON_DPS, "Stichprobe der DPS während der Fehlersuche: der Char trifft Monster, die Kampfmeldung im Bild und was die DPS aus ihren letzten Lesungen machte"),
];

/// One report (`POST` [`PATH`]).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct DiagReport {
    /// The tracker's installation id (set when it is sent).
    pub install: String,
    /// The tracker's version.
    pub client: String,
    /// One of [`REASONS`].
    pub reason: String,
    /// The window's number in the tracker (1 = the first client).
    pub window: u32,
    /// The picture's size.
    pub size: (u32, u32),
    /// What the readers saw in the picture and what the tracker knew of the client.
    pub lines: Vec<String>,
    /// The picture as PNG, base64; empty without one (a window read from the screen).
    pub png: String,
}

impl DiagReport {
    /// A report for `reason` of window `window` (a picture of `size`) with the sheet `lines`, cut
    /// to the limits, without a picture yet.
    pub fn new(reason: &str, window: u32, size: (u32, u32), lines: &[String]) -> DiagReport {
        DiagReport {
            install: String::new(),
            client: env!("CARGO_PKG_VERSION").to_string(),
            reason: reason.to_string(),
            window,
            size,
            lines: lines.iter().take(MAX_LINES).map(|l| l.chars().filter(|c| !c.is_control()).take(MAX_LINE).collect()).collect(),
            png: String::new(),
        }
    }

    /// Whether the server keeps it: a proper installation id and version, a known reason, the
    /// sheet within its limits, no picture or a PNG within its size. The picture's bytes (empty
    /// without one).
    pub fn check(&self) -> Result<Vec<u8>, &'static str> {
        if !(8..=64).contains(&self.install.len()) || !self.install.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("bad install id");
        }
        if self.client.is_empty() || self.client.len() > 20 || !self.client.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Err("bad client version");
        }
        if !REASONS.iter().any(|(r, _)| *r == self.reason) {
            return Err("bad reason");
        }
        if !(1..=64).contains(&self.window) {
            return Err("bad window");
        }
        if self.lines.is_empty() || self.lines.len() > MAX_LINES || self.lines.iter().any(|l| l.chars().count() > MAX_LINE || l.chars().any(|c| c.is_control())) {
            return Err("bad sheet");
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

/// Puts `r` with the picture `png` (none for a window read from the screen) into the queue in the
/// data folder `data`; beyond [`QUEUE_MAX`] the oldest waiting go. A picture beyond
/// [`MAX_PICTURE`] stays out (the sheet says so).
pub fn queue(data: &Path, mut r: DiagReport, png: Option<&[u8]>, now: chrono::DateTime<chrono::Local>) -> std::io::Result<PathBuf> {
    let dir = data.join(QUEUE);
    std::fs::create_dir_all(&dir)?;
    match png {
        Some(p) if p.len() <= MAX_PICTURE => r.png = base64_encode(p),
        Some(p) => r.lines.push(format!("Bild zu groß für die Meldung ({} KB)", p.len() / 1024)),
        None => {}
    }
    // Named so that the names sort as the reports came, also several in one millisecond.
    let stamp = now.format("%Y%m%d-%H%M%S%.3f").to_string();
    let n = queued(data).iter().filter(|p| p.file_name().is_some_and(|f| f.to_string_lossy().starts_with(&stamp))).count();
    let path = dir.join(format!("{stamp}-{n:03}_{}_{}.json", r.window, r.reason));
    std::fs::write(&path, serde_json::to_vec(&r).unwrap_or_default())?;
    let mut waiting = queued(data);
    while waiting.len() > QUEUE_MAX {
        let _ = std::fs::remove_file(waiting.remove(0));
    }
    Ok(path)
}

/// The reports waiting in the queue, oldest first.
pub fn queued(data: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(data.join(QUEUE)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    files
}

/// Empties the queue: the player switched the diagnostic reports off, and nothing made before
/// may go later.
pub fn clear(data: &Path) {
    for path in queued(data) {
        let _ = std::fs::remove_file(path);
    }
}

/// Sends the waiting reports as installation `install`, oldest first, packed and at the pace the
/// server names (`market_net::post_debug`); each one the server took (or refused as wrong, which
/// sending again would not change) leaves the queue, a day picture left from 1.3.226 goes unsent.
/// Whether none is left waiting.
pub fn send(data: &Path, url: &str, install: &str, key: &str) -> bool {
    let mut headers = Vec::new();
    if !key.is_empty() {
        headers.push((crate::market::KEY_HEADER, key));
    }
    for path in queued(data) {
        let Some(mut r) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<DiagReport>(&b).ok()).filter(|r| r.reason != REASON_DAY) else {
            let _ = std::fs::remove_file(&path);
            continue;
        };
        r.install = install.to_string();
        let body = serde_json::to_vec(&r).unwrap_or_default();
        match crate::market_net::post_debug(&format!("{url}{PATH}"), &headers, &body, TIMEOUT, true) {
            Ok(reply) if matches!(reply.status, 200 | 400 | 413) => {
                let _ = std::fs::remove_file(&path);
            }
            _ => return false,
        }
    }
    true
}

/// Keeps a checked report in `root/<installation>/<day>/` as `<time>_<window>_<reason>.txt` (when
/// it came, version, installation, window, reason, then the sheet) and `.png` beside it; past
/// [`CAP`] the oldest days go. The path of the text.
pub fn store(root: &Path, r: &DiagReport, png: &[u8], now: chrono::DateTime<chrono::Local>) -> std::io::Result<PathBuf> {
    let dir = root.join(&r.install).join(now.format("%Y-%m-%d").to_string());
    std::fs::create_dir_all(&dir)?;
    let base = format!("{}_{}_{}", now.format("%H%M%S"), r.window, r.reason);
    let mut stem = base.clone();
    let mut n = 2;
    while dir.join(format!("{stem}.txt")).exists() {
        stem = format!("{base}_{n}");
        n += 1;
    }
    if !png.is_empty() {
        std::fs::write(dir.join(format!("{stem}.png")), png)?;
    }
    let why = REASONS.iter().find(|(k, _)| *k == r.reason).map_or("", |(_, t)| *t);
    let mut text = format!(
        "Gekommen: {}\r\nVersion: {}\r\nInstallation: {}\r\nFenster: {} ({} x {})\r\nAnlass: {}\r\nBild: {}\r\n\r\n",
        now.format("%d.%m.%Y %H:%M:%S"),
        r.client,
        r.install,
        r.window,
        r.size.0,
        r.size.1,
        why,
        if png.is_empty() { "keins" } else { "das ganze Spielfenster" }
    );
    for l in &r.lines {
        text.push_str(l);
        text.push_str("\r\n");
    }
    std::fs::write(dir.join(format!("{stem}.txt")), text)?;
    if crate::marketrec::dir_bytes(root) > CAP {
        crate::marketrec::prune(root, CAP / 10 * 9, DAYS, now.date_naive());
    }
    Ok(dir.join(format!("{stem}.txt")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gw-diagreport-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn png() -> Vec<u8> {
        crate::imageops::png_bytes_rgba(2, 2, &[10u8; 16]).unwrap()
    }

    /// A report waits in the queue with its picture until it is sent, the queue keeps the newest
    /// [`QUEUE_MAX`], and the server keeps each per installation and day with its sheet and picture,
    /// refusing what is not one.
    #[test]
    fn reports_wait_go_and_are_kept_with_their_picture() {
        let data = folder("data");
        let now = chrono::Local::now();
        let lines = vec!["Char: Zanstealzu".to_string(), "Autohunt-Knöpfe irgendwo im Bild: nein".to_string()];
        let r = DiagReport::new(REASON_BLIP, 2, (1920, 993), &lines);
        let path = queue(&data, r.clone(), Some(&png()), now).unwrap();
        assert_eq!(queued(&data), vec![path.clone()]);
        let waiting: DiagReport = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(base64_decode(&waiting.png), Some(png()));
        for i in 0..QUEUE_MAX + 3 {
            queue(&data, DiagReport::new(REASON_EXP, 1, (800, 600), &[format!("{i}")]), None, now).unwrap();
        }
        assert_eq!(queued(&data).len(), QUEUE_MAX, "the oldest go");
        assert!(!queued(&data).contains(&path));
        // Nothing listens there: nothing leaves the queue.
        assert!(!send(&data, "http://127.0.0.1:9", "cbedea42f6efa6f2", ""));
        assert_eq!(queued(&data).len(), QUEUE_MAX);
        // A day picture left from 1.3.226 goes unsent, the picture of a fault after it waits.
        let old = folder("old");
        let day = queue(&old, DiagReport::new(REASON_DAY, 1, (800, 600), &["Char: Tester".to_string()]), Some(&png()), now).unwrap();
        let fault = queue(&old, DiagReport::new(REASON_BLIP, 1, (800, 600), &["Char: Tester".to_string()]), Some(&png()), now).unwrap();
        assert!(!send(&old, "http://127.0.0.1:9", "cbedea42f6efa6f2", ""));
        assert_eq!(queued(&old), vec![fault], "{day:?} dropped");

        let mut sent = waiting.clone();
        sent.install = "cbedea42f6efa6f2e2be2a0129dcad20".into();
        assert_eq!(sent.check(), Ok(png()));
        let mut bad = sent.clone();
        bad.reason = "irgendwas".into();
        assert_eq!(bad.check(), Err("bad reason"));
        let mut bad = sent.clone();
        bad.install = "../x".into();
        assert_eq!(bad.check(), Err("bad install id"));
        let mut bad = sent.clone();
        bad.png = base64_encode(b"not a png");
        assert_eq!(bad.check(), Err("bad picture"));
        let mut bad = sent.clone();
        bad.lines = vec!["a\nb".into()];
        assert_eq!(bad.check(), Err("bad sheet"));

        let root = folder("server");
        let text = store(&root, &sent, &png(), now).unwrap();
        assert!(text.starts_with(root.join("cbedea42f6efa6f2e2be2a0129dcad20").join(now.format("%Y-%m-%d").to_string())));
        let sheet = std::fs::read_to_string(&text).unwrap();
        assert!(sheet.contains("Char: Zanstealzu") && sheet.contains("Fenster: 2 (1920 x 993)") && sheet.contains("kurz danach wieder im Spiel"), "{sheet}");
        assert_eq!(std::fs::read(text.with_extension("png")).unwrap(), png());
        let again = store(&root, &sent, &[], now).unwrap();
        assert_ne!(again, text, "two in the same second both kept");
        assert!(!again.with_extension("png").exists());
        let _ = std::fs::remove_dir_all(&data);
        let _ = std::fs::remove_dir_all(&root);
    }
}
