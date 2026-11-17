//! What the market server's answers and the requests to it weigh, per kind of request: one line
//! per ten minutes and kind in `zugriffe/verkehr-<year-month>.csv` next to the database. Until
//! 1.3.231 only the program's downloads were logged, and what the players send and fetch all day
//! could only be guessed from the line's counters (20.10.2026: 6.5 KB/s through Funnel with 21
//! trackers, nobody could say of what).
//!
//! Line: `time;kind;from;requests;bytes_in;bytes_out`, e.g.
//! `2026-10-21 14:20;GET /api/v1/update/wait;Funnel;23;9200;7400`. `time` is the start of the ten
//! minutes, `from` "Funnel" for requests from outside (Tailscale names them, `X-Forwarded-For`)
//! and "lokal" for this PC. The bytes are those of the requests and answers as the server reads
//! and writes them (an answer packed with gzip as sent); the encryption on the way is not in
//! them (a new connection's TLS handshake is 6.5 KB, but a tracker's WinHTTP keeps one connection
//! for all its requests: five requests of a tracker went over one, 21.10.2026).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

/// Seconds per line.
pub const SLOT_SECS: i64 = 600;
/// Months of lines kept.
const KEEP_MONTHS: usize = 13;
/// The kinds counted by name; anything else (scanners asking for `/wp-login.php`) is "andere",
/// so no path a stranger makes up ends up in the file.
const KNOWN: [&str; 24] = [
    "/api/v1/observations",
    "/api/v1/prices",
    "/api/v1/prices/batch",
    "/api/v1/history",
    "/api/v1/offers",
    "/api/v1/affixes",
    "/api/v1/items",
    "/api/v1/maps",
    "/api/v1/maps/detail",
    "/api/v1/name-report",
    "/api/v1/market-report",
    "/api/v1/market-recording",
    "/api/v1/log-report",
    "/api/v1/diag-report",
    "/api/v1/update/wait",
    "/api/v1/update",
    "/api/v1/health",
    "/download",
    "/download/Grindwatch.exe",
    "/download/Grindwatch.exe.sha256",
    "/download/Grindwatch.exe.patch",
    "/",
    "/favicon.ico",
    "/robots.txt",
];

/// The kind of a request for the file: method and path when the path is one of the server's.
pub fn kind(method: &str, path: &str) -> String {
    let p = path.trim_end_matches('/');
    let p = if p.is_empty() { "/" } else { p };
    if KNOWN.contains(&p) {
        format!("{} {}", method.chars().filter(char::is_ascii_uppercase).take(7).collect::<String>(), p)
    } else if p.starts_with("/download/") && p.ends_with("-source.zip") {
        format!("{} /download/<quellcode>", method.chars().filter(char::is_ascii_uppercase).take(7).collect::<String>())
    } else {
        "andere".into()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sum {
    pub requests: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// The ten minutes being counted: their start (Unix seconds) and the sums by kind and whether
/// from outside.
#[derive(Default)]
struct Slot {
    start: i64,
    sums: BTreeMap<(String, bool), Sum>,
}

pub struct Tally {
    dir: PathBuf,
    slot: Mutex<Slot>,
}

impl Tally {
    pub fn new(dir: PathBuf) -> Tally {
        Tally { dir, slot: Mutex::new(Slot::default()) }
    }

    /// One request at `unix` with its bytes. The ten minutes before go to the file once a request
    /// of later ones comes (or at `flush`): no timer.
    pub fn count(&self, unix: i64, kind: &str, outside: bool, bytes_in: usize, bytes_out: usize) {
        let start = unix - unix.rem_euclid(SLOT_SECS);
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.start != start {
            let done = std::mem::replace(&mut *slot, Slot { start, sums: BTreeMap::new() });
            self.write(&done);
        }
        let s = slot.sums.entry((kind.to_string(), outside)).or_default();
        s.requests += 1;
        s.bytes_in += bytes_in as u64;
        s.bytes_out += bytes_out as u64;
    }

    /// Writes what is counted so far (the server stopping).
    pub fn flush(&self) {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        let done = std::mem::take(&mut *slot);
        self.write(&done);
    }

    fn write(&self, slot: &Slot) {
        if slot.sums.is_empty() {
            return;
        }
        use chrono::TimeZone;
        let Some(at) = chrono::Local.timestamp_opt(slot.start, 0).single() else { return };
        let mut text = String::new();
        for ((kind, outside), s) in &slot.sums {
            text.push_str(&format!("{};{};{};{};{};{}\n", at.format("%Y-%m-%d %H:%M"), kind, if *outside { "Funnel" } else { "lokal" }, s.requests, s.bytes_in, s.bytes_out));
        }
        let _ = std::fs::create_dir_all(&self.dir);
        let file = self.dir.join(format!("verkehr-{}.csv", at.format("%Y-%m")));
        let new = !file.exists();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
            if new {
                let _ = f.write_all(b"Zeit;Art;Woher;Anfragen;Bytes rein;Bytes raus\n");
                self.drop_old();
            }
            let _ = f.write_all(text.as_bytes());
        }
    }

    /// Only the last `KEEP_MONTHS` months stay.
    fn drop_old(&self) {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.dir)
            .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("verkehr-"))).collect())
            .unwrap_or_default();
        files.sort();
        while files.len() > KEEP_MONTHS {
            let _ = std::fs::remove_file(files.remove(0));
        }
    }
}

/// The sums of a file of `Tally` by kind and origin, over the lines from `from` on (text as the
/// file writes times, "2026-10-21 14:20"); for reading what went where.
pub fn summary(text: &str, from: &str) -> BTreeMap<(String, String), Sum> {
    let mut out: BTreeMap<(String, String), Sum> = BTreeMap::new();
    for line in text.lines().skip(1) {
        let p: Vec<&str> = line.split(';').collect();
        let [time, kind, origin, req, bin, bout] = p[..] else { continue };
        if time < from {
            continue;
        }
        let s = out.entry((kind.to_string(), origin.to_string())).or_default();
        s.requests += req.parse().unwrap_or(0);
        s.bytes_in += bin.parse().unwrap_or(0);
        s.bytes_out += bout.parse().unwrap_or(0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_name_only_the_servers_paths() {
        assert_eq!(kind("GET", "/api/v1/update/wait"), "GET /api/v1/update/wait");
        assert_eq!(kind("POST", "/api/v1/observations/"), "POST /api/v1/observations");
        assert_eq!(kind("GET", "/download/grindwatch-1.3.231-source.zip"), "GET /download/<quellcode>");
        assert_eq!(kind("GET", "/wp-login.php"), "andere");
        assert_eq!(kind("GET", "/api/v1/items;DROP"), "andere");
        assert_eq!(kind("GET", ""), "GET /");
    }

    /// Requests of ten minutes go to the file as one line per kind and origin once later ones
    /// come, the rest at `flush`; the sums read back.
    #[test]
    fn ten_minutes_per_line() {
        let dir = std::env::temp_dir().join(format!("grindwatch_traffic_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let t = Tally::new(dir.clone());
        let t0 = 1_792_560_000; // a multiple of ten minutes
        t.count(t0 + 5, "GET /api/v1/update/wait", true, 400, 300);
        t.count(t0 + 300, "GET /api/v1/update/wait", true, 400, 320);
        t.count(t0 + 301, "POST /api/v1/observations", false, 5000, 200);
        let file = || std::fs::read_dir(&dir).map(|d| d.flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains("verkehr-"))).ok().flatten();
        assert!(file().is_none(), "nothing written within the ten minutes");
        t.count(t0 + SLOT_SECS + 1, "GET /api/v1/items", true, 300, 17_000);
        let text = std::fs::read_to_string(file().unwrap()).unwrap();
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(text.lines().any(|l| l.ends_with(";GET /api/v1/update/wait;Funnel;2;800;620")), "{text}");
        assert!(text.lines().any(|l| l.ends_with(";POST /api/v1/observations;lokal;1;5000;200")), "{text}");
        t.flush();
        let text = std::fs::read_to_string(file().unwrap()).unwrap();
        let sums = summary(&text, "");
        assert_eq!(sums[&("GET /api/v1/items".to_string(), "Funnel".to_string())], Sum { requests: 1, bytes_in: 300, bytes_out: 17_000 });
        assert_eq!(sums.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
