//! The tracker's own logs to the market server: the end of the market log
//! (`debug/markt-protokoll.txt`) and of the logs that tell what the tracker made of each client
//! meanwhile (weight and map every minute, names, lobby screens, autohunt, updates, level-ups, MVP
//! lines).
//! They go only while the market server asks this tracker for its debug data (`debugreq`): at
//! once when that begins, as they are, then whenever one of them changed, at most every
//! [`EVERY`].
//!
//! On 17.10.2026 a player opened more than 200 stores; his tracker sent the first 14 (11:10 to
//! 11:11), then no price, no record of the market and no report, while it kept sending map values.
//! Whether it stopped reading his window or read nothing in it is only in the logs on his PC, and
//! the players will not walk the market again to find out. Until 1.3.225 the logs went from every
//! tracker without asking; with the pictures and records that was gigabytes a day through the
//! server PC's line (20.10.2026), so now they wait for the operator's question. They hold what the
//! game showed (characters, maps, merchants, items, prices) and nothing of the PC.
//!
//! The server keeps them in `protokoll-meldungen/<installation>/<day>/<time>_<log>` next to its
//! database, at most [`CAP`] bytes and [`DAYS`] days; nothing of it goes to other players.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Where they go on the server.
pub const PATH: &str = "/api/v1/log-report";
/// Largest body the server takes on [`PATH`].
pub const BODY: usize = 3 << 20;
/// The server's folder of them, next to its database.
pub const DIR: &str = "protokoll-meldungen";
/// The logs (paths in the data folder) and how much of the end of each goes.
pub const FILES: &[(&str, usize)] = &[
    ("debug/markt-protokoll.txt", 320 * 1024),
    ("gewicht-protokoll.csv", 256 * 1024),
    ("debug/namen-protokoll.txt", 256 * 1024),
    ("debug/lobby-protokoll.txt", 64 * 1024),
    ("autohunt-protokoll.csv", 32 * 1024),
    ("update-verlauf.txt", 32 * 1024),
    // One line per level-up: the EXP counted for the level against the game's table, the battle
    // log's lines and estimates apart (NinaAckermann, 19.10.2026: whether her repeating battle
    // log lost kills was only on her PC).
    ("levelup-protokoll.csv", 32 * 1024),
    // Every line the MVP timer read, with what it made of it (`mvp::log_path`): what a player's
    // chat says when MVPs appear or die is only on their PC (the server's wording was never
    // known; 28.11.2026: "mit den Bossen geht seit dem vorletzten Update nichts mehr").
    ("mvp-ansagen.csv", 64 * 1024),
];
/// The newest time of change of the logs when they last went (Unix seconds), in the data folder.
pub const MARKER: &str = "debug/protokolle-gesendet.txt";
/// The first look after the start, and then how often while the server asks for them.
pub const FIRST_AFTER: Duration = Duration::from_secs(120);
pub const EVERY: Duration = Duration::from_secs(900);
/// A market log older than this when no logs went yet is not sent (a tracker updated long after
/// its last market).
pub const FRESH_SECS: i64 = 2 * 86_400;
/// What the server keeps of all of them.
pub const CAP: u64 = 2 << 30;
pub const DAYS: i64 = 30;
/// How long one sending may take.
pub const TIMEOUT: Duration = Duration::from_secs(120);

/// One log: the file's name (as in [`FILES`], without its folder) and the end of its text.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct LogFile {
    pub name: String,
    pub text: String,
}

/// The logs of one tracker (`POST` [`PATH`]).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct LogReport {
    pub install: String,
    pub client: String,
    pub files: Vec<LogFile>,
}

/// The name a log goes under: its file name.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The last `max` bytes of the file, from the start of a line on.
fn tail(path: &Path, max: usize) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let from = bytes.len().saturating_sub(max);
    let from = if from == 0 { 0 } else { bytes[from..].iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| from + i + 1) };
    Some(String::from_utf8_lossy(&bytes[from..]).replace('\0', ""))
}

/// The newest time of change of the logs, Unix seconds (the market log alone until 1.3.225: a
/// tracker hunting without a store sent no EXP or weight log).
fn changed(data: &Path) -> Option<i64> {
    FILES
        .iter()
        .filter_map(|(p, _)| std::fs::metadata(data.join(p)).ok()?.modified().ok())
        .filter_map(|m| Some(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64))
        .max()
}

/// The logs of the tracker whose data folder is `data`, when one of them changed since they last
/// went (logs of the last [`FRESH_SECS`] when none went yet), or `all` the same as they are, with
/// their newest time of change for [`sent`].
pub fn collect(data: &Path, install: &str, now: i64, all: bool) -> Option<(LogReport, i64)> {
    let at = changed(data)?;
    let last = std::fs::read_to_string(data.join(MARKER)).ok().and_then(|s| s.trim().parse::<i64>().ok());
    match last {
        _ if all => {}
        Some(t) if at <= t => return None,
        None if now - at > FRESH_SECS => return None,
        _ => {}
    }
    let files = FILES.iter().filter_map(|(p, max)| tail(&data.join(p), *max).map(|text| LogFile { name: file_name(p).to_string(), text })).collect();
    Some((LogReport { install: install.to_string(), client: env!("CARGO_PKG_VERSION").to_string(), files }, at))
}

/// Notes that the logs went with the market log of time `at`.
pub fn sent(data: &Path, at: i64) {
    let p = data.join(MARKER);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, at.to_string());
}

/// Counts the logs as they are now as sent: with the diagnostic reports switched on again, the
/// logs go once something new is written, not for the time they were off.
pub fn skip(data: &Path) {
    if let Some(at) = changed(data) {
        sent(data, at);
    }
}

/// Sends the logs when they changed, or `all` as they are (see [`collect`]); whether the server
/// took them (also when nothing was to go).
pub fn send(data: &Path, url: &str, install: &str, key: &str, all: bool) -> bool {
    let Some((r, at)) = collect(data, install, chrono::Utc::now().timestamp(), all) else { return true };
    let body = serde_json::to_vec(&r).unwrap_or_default();
    let mut headers = Vec::new();
    if !key.is_empty() {
        headers.push((crate::market::KEY_HEADER, key));
    }
    let reply = crate::market_net::post_debug(&format!("{url}{PATH}"), &headers, &body, TIMEOUT, true);
    // Taken, or refused as wrong (sending it again would not make it right).
    let done = matches!(&reply, Ok(r) if r.status == 200 || r.status == 400 || r.status == 413);
    if done {
        sent(data, at);
    }
    done
}

impl LogReport {
    /// Whether the server keeps it: a proper installation and version, only the logs of
    /// [`FILES`], each once and within its size.
    pub fn check(&self) -> Result<(), &'static str> {
        if !(8..=64).contains(&self.install.len()) || !self.install.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("bad install id");
        }
        if self.client.is_empty() || self.client.len() > 20 || !self.client.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Err("bad client version");
        }
        if self.files.is_empty() {
            return Err("no logs");
        }
        for (i, f) in self.files.iter().enumerate() {
            let Some((_, max)) = FILES.iter().find(|(p, _)| file_name(p) == f.name) else { return Err("unknown log") };
            if self.files[..i].iter().any(|o| o.name == f.name) {
                return Err("log twice");
            }
            // Bytes the lossy reading may have turned into a replacement character take three.
            if f.text.len() > max * 3 || f.text.contains('\0') {
                return Err("log too large");
            }
        }
        Ok(())
    }
}

/// Keeps a checked report in `root/<installation>/<day>/` as `<time>_<log>` files; past [`CAP`]
/// the oldest days go. The folder.
pub fn store(root: &Path, r: &LogReport, now: chrono::DateTime<chrono::Local>) -> std::io::Result<std::path::PathBuf> {
    let dir = root.join(&r.install).join(now.format("%Y-%m-%d").to_string());
    std::fs::create_dir_all(&dir)?;
    let stamp = now.format("%H%M%S").to_string();
    std::fs::write(dir.join(format!("{stamp}_version.txt")), format!("Gekommen: {}\r\nVersion: {}\r\nInstallation: {}\r\n", now.format("%d.%m.%Y %H:%M:%S"), r.client, r.install))?;
    for f in &r.files {
        std::fs::write(dir.join(format!("{stamp}_{}", f.name)), &f.text)?;
    }
    if crate::marketrec::dir_bytes(root) > CAP {
        crate::marketrec::prune(root, CAP / 10 * 9, DAYS, now.date_naive());
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gw-logreport-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("debug")).unwrap();
        d
    }

    /// The logs go once one of them changed, cut at a line start, and not again until one
    /// changes, unless the server's question just began (`all`); the server keeps them per
    /// installation and day and refuses other files.
    #[test]
    fn logs_go_when_the_market_log_changed() {
        let data = folder("data");
        let now = chrono::Utc::now().timestamp();
        assert!(collect(&data, "b382af6668ba9c4b", now, true).is_none(), "no log, nothing to send");
        let long: String = (0..40_000).map(|i| format!("17.10. 11:{:02}:{:02}  Kasuu (Prontera Market Street)  Verkaufsstand {i}\r\n", i / 60 % 60, i % 60)).collect();
        std::fs::write(data.join("debug/markt-protokoll.txt"), &long).unwrap();
        std::fs::write(data.join("gewicht-protokoll.csv"), "17.10.2026;11:12:00;Kasuu;Prontera Market Street;aus;100;5800;1,7\r\n").unwrap();
        let (r, at) = collect(&data, "b382af6668ba9c4b", now, false).expect("a fresh market log goes");
        assert_eq!(r.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["markt-protokoll.txt", "gewicht-protokoll.csv"]);
        let market = &r.files[0].text;
        assert!(market.len() <= 320 * 1024 && market.starts_with("17.10. ") && market.ends_with("Verkaufsstand 39999\r\n"), "{}", &market[..80]);
        assert_eq!(r.check(), Ok(()));
        sent(&data, at);
        assert!(collect(&data, "b382af6668ba9c4b", now, false).is_none(), "unchanged since it went");
        assert!(collect(&data, "b382af6668ba9c4b", now, true).is_some(), "asked anew: as they are");
        std::fs::write(data.join(MARKER), (at - 1).to_string()).unwrap();
        assert!(collect(&data, "b382af6668ba9c4b", now, false).is_some(), "changed since");
        let _ = std::fs::remove_file(data.join(MARKER));
        assert!(collect(&data, "b382af6668ba9c4b", now + FRESH_SECS + 60, false).is_none(), "old logs when none went yet");
        // Hunting without a store: the weight log alone changed.
        let hunt = folder("hunt");
        std::fs::write(hunt.join("gewicht-protokoll.csv"), "20.10.2026;01:12:00;Kasuu;Nordfeld Cave 2F;an;100;5800;1,7\r\n").unwrap();
        assert!(collect(&hunt, "b382af6668ba9c4b", now, false).is_some(), "another log than the market's changed");
        let _ = std::fs::remove_dir_all(&hunt);

        let mut bad = r.clone();
        bad.files.push(LogFile { name: "config.json".into(), text: "{}".into() });
        assert_eq!(bad.check(), Err("unknown log"));
        let mut bad = r.clone();
        bad.files.push(r.files[0].clone());
        assert_eq!(bad.check(), Err("log twice"));
        let mut bad = r.clone();
        bad.install = "../x".into();
        assert_eq!(bad.check(), Err("bad install id"));

        let root = folder("server");
        let when = chrono::Local::now();
        let dir = store(&root, &r, when).unwrap();
        assert!(dir.starts_with(root.join("b382af6668ba9c4b")));
        let stamp = when.format("%H%M%S").to_string();
        assert_eq!(std::fs::read_to_string(dir.join(format!("{stamp}_gewicht-protokoll.csv"))).unwrap(), r.files[1].text);
        assert!(std::fs::read_to_string(dir.join(format!("{stamp}_version.txt"))).unwrap().contains(env!("CARGO_PKG_VERSION")));
        let _ = std::fs::remove_dir_all(&data);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The lines the MVP timer read go along (a player whose timers stay empty: what did their
    /// chat say?), and the server keeps them.
    #[test]
    fn the_mvp_lines_go_along() {
        let data = folder("mvp");
        let csv = "Datum;Uhrzeit;Charakter;MVP;Art;Zeile\n23.11.2026;15:16:20;Knechtus_Maximus;Baphomet;erwähnt;DeLapidis's Shout: T> Giant Schyte of Baphomet\n";
        std::fs::write(data.join("mvp-ansagen.csv"), csv).unwrap();
        let now = chrono::Utc::now().timestamp();
        let (r, _) = collect(&data, "3e6f8a44aa", now, true).expect("asked: the MVP lines go");
        assert_eq!(r.files.iter().map(|f| (f.name.as_str(), f.text.as_str())).collect::<Vec<_>>(), [("mvp-ansagen.csv", csv)]);
        assert_eq!(r.check(), Ok(()), "the server takes them");
        let root = folder("mvp-server");
        let when = chrono::Local::now();
        let dir = store(&root, &r, when).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(format!("{}_mvp-ansagen.csv", when.format("%H%M%S")))).unwrap(), csv);
        let _ = std::fs::remove_dir_all(&data);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// With the diagnostic reports switched on again, the logs wait for a new line of the market
    /// log instead of going at once.
    #[test]
    fn switched_on_again_the_logs_wait_for_the_market_log() {
        let data = folder("skip");
        std::fs::write(data.join(FILES[0].0), "13:00 Verkaufsstand: Laden\n").unwrap();
        let now = chrono::Utc::now().timestamp();
        assert!(collect(&data, "abcdefgh", now, false).is_some(), "a fresh market log goes");
        skip(&data);
        assert!(collect(&data, "abcdefgh", now, false).is_none(), "nothing new since switching on");
        let _ = std::fs::remove_dir_all(&data);
    }
}
