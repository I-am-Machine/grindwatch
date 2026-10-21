//! The download log of the market server: one line per download of the program in
//! `zugriffe/<year-month>.csv` next to the database, and the downloads per day.
//!
//! No IP address is kept. Who asked is a short hash of the address and a random value that
//! changes every day (`salz.txt`): the same caller counts once per day, and nobody can be told
//! from one day to the next or traced back.
//!
//! Line: `time;method;path;what;status;bytes;client;caller`, e.g.
//! `2026-10-14 15:03:02;GET;/download/Grindwatch.exe;download;200;18239488;a1b2c3d4;Browser`.
//! `caller` is the tracker's version ("Grindwatch 1.3.11", from its User-Agent) or "Browser".

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Months of lines kept.
const KEEP_MONTHS: usize = 13;

pub struct AccessLog {
    dir: PathBuf,
    /// The day and its random value.
    salt: Mutex<(String, String)>,
}

/// What a request was, for the day's sums.
pub fn what(method: &str, path: &str) -> &'static str {
    match (method, path) {
        // The difference to the running version (`crate::delta`) is an update download too.
        ("GET", p) if p == format!("/download/{}", crate::update::EXE_ASSET) || p == format!("/download/{}", crate::update::PATCH_ASSET) => "download",
        ("GET", "/download" | "/download/") => "seite",
        ("GET", "/api/v1/update") => "update",
        ("POST", "/api/v1/observations") => "preise-gesendet",
        ("POST", "/api/v1/maps") => "maps-gesendet",
        ("GET", p) if p.starts_with("/api/v1/") => "abfrage",
        _ => "andere",
    }
}

/// The caller as the User-Agent names it: "Grindwatch 1.3.11", else "Browser" or "andere".
pub fn caller(user_agent: Option<&str>) -> String {
    let ua = user_agent.unwrap_or("").trim();
    if let Some(v) = ua.strip_prefix("Grindwatch/") {
        let v: String = v.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).take(20).collect();
        return format!("Grindwatch {}", v);
    }
    if ua.contains("Mozilla") {
        "Browser".into()
    } else {
        "andere".into()
    }
}

fn day_now() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// A random value: the system's random hasher seeded per process, mixed with the time.
fn random_hex() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for k in 0..4u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(k);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

impl AccessLog {
    pub fn new(dir: PathBuf) -> Self {
        AccessLog { dir, salt: Mutex::new((String::new(), String::new())) }
    }

    /// The day's random value: from `salz.txt` when it is of today (a restart counts on), else a
    /// new one, written there.
    fn salt(&self) -> String {
        let today = day_now();
        let mut s = self.salt.lock().unwrap_or_else(|e| e.into_inner());
        if s.0 != today {
            let file = self.dir.join("salz.txt");
            let kept = std::fs::read_to_string(&file).ok().and_then(|t| t.split_once(';').filter(|(d, _)| *d == today).map(|(_, v)| v.trim().to_string()));
            let value = kept.unwrap_or_else(|| {
                let v = random_hex();
                let _ = std::fs::create_dir_all(&self.dir);
                let _ = std::fs::write(&file, format!("{};{}", today, v));
                v
            });
            *s = (today, value);
        }
        s.1.clone()
    }

    /// The caller's mark for today: 8 hex digits of SHA-256(day value, address).
    fn client(&self, ip: IpAddr) -> String {
        let mut h = crate::update::sha256::Sha256::new();
        h.update(self.salt().as_bytes());
        h.update(ip.to_string().as_bytes());
        crate::update::sha256::hex(&h.finish())[..8].to_string()
    }

    /// Notes one request.
    pub fn record(&self, ip: IpAddr, method: &str, path: &str, status: u16, bytes: usize, user_agent: Option<&str>) {
        let now = chrono::Local::now();
        let clean = |s: &str| s.chars().filter(|c| !c.is_control() && *c != ';').take(120).collect::<String>();
        let line = format!(
            "{};{};{};{};{};{};{};{}\n",
            now.format("%Y-%m-%d %H:%M:%S"),
            clean(method),
            clean(path),
            what(method, path),
            status,
            bytes,
            self.client(ip),
            caller(user_agent)
        );
        let _ = std::fs::create_dir_all(&self.dir);
        let file = self.dir.join(format!("{}.csv", now.format("%Y-%m")));
        let new = !file.exists();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
            if new {
                let _ = f.write_all(b"Zeit;Methode;Pfad;Was;Status;Bytes;Besucher;Aufrufer\n");
                self.drop_old();
            }
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// Only the last `KEEP_MONTHS` months stay.
    fn drop_old(&self) {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.dir)
            .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "csv")).collect())
            .unwrap_or_default();
        files.sort();
        while files.len() > KEEP_MONTHS {
            let _ = std::fs::remove_file(files.remove(0));
        }
    }
}

/// One day of the log, added up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    pub date: String,
    /// Downloads of the program that went through (status 200).
    pub downloads: u32,
    /// Different callers among them.
    pub people: u32,
}

/// The last `days` days of the log in `dir`, newest first (days without downloads left out).
pub fn summary(dir: &Path, days: usize) -> Vec<Day> {
    let today = chrono::Local::now().date_naive();
    let from = (today - chrono::Duration::days(days.saturating_sub(1) as i64)).format("%Y-%m-%d").to_string();
    let mut by_day: BTreeMap<String, (u32, BTreeSet<String>)> = BTreeMap::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "csv")).collect())
        .unwrap_or_default();
    files.sort();
    for f in files.iter().rev().take(2) {
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        for line in text.lines().skip(1) {
            let p: Vec<&str> = line.split(';').collect();
            let [time, _, _, what, status, _, client, _] = p[..] else { continue };
            let date = time.get(..10).unwrap_or("").to_string();
            if date < from || what != "download" || status != "200" {
                continue;
            }
            let e = by_day.entry(date).or_default();
            e.0 += 1;
            e.1.insert(client.to_string());
        }
    }
    by_day.into_iter().rev().map(|(date, (downloads, who))| Day { date, downloads, people: who.len() as u32 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_without_addresses_and_adds_up() {
        let dir = std::env::temp_dir().join(format!("grindwatch_access_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log = AccessLog::new(dir.clone());
        let a: IpAddr = "100.64.1.2".parse().unwrap();
        let b: IpAddr = "100.64.9.9".parse().unwrap();
        let browser = Some("Mozilla/5.0 (Windows NT 10.0)");
        log.record(a, "GET", "/download/Grindwatch.exe", 200, 18_000_000, browser);
        log.record(a, "GET", "/download/Grindwatch.exe", 200, 18_000_000, browser);
        log.record(b, "GET", "/download/Grindwatch.exe", 200, 18_000_000, browser);
        log.record(b, "GET", "/download/Grindwatch.exe", 499, 4_000_000, browser);
        let file = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "csv")).unwrap();
        let text = std::fs::read_to_string(file).unwrap();
        assert!(!text.contains("100.64"), "no addresses: {text}");
        assert_eq!(text.lines().count(), 5, "a header and a line per download");
        let days = summary(&dir, 7);
        assert_eq!(days.len(), 1);
        // The one broken off does not count.
        assert_eq!((days[0].downloads, days[0].people), (3, 2));
        // Another day value: the same address is another caller.
        let first = log.client(a);
        std::fs::write(dir.join("salz.txt"), "2000-01-01;x").unwrap();
        *log.salt.lock().unwrap() = (String::new(), String::new());
        assert_ne!(log.client(a), first);
        assert_eq!(what("GET", "/api/v1/prices"), "abfrage");
        assert_eq!(caller(Some("curl/8")), "andere");
        let _ = std::fs::remove_dir_all(dir);
    }
}
