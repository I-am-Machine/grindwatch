//! Debug data only while the operator looks for a fault together with a player: the trackers
//! keep their diagnostic pictures (at most `diagreport::QUEUE_MAX`) and reports at home and send
//! them, their logs and the records of the market reading only while the market server asks for
//! it. Prices, map values and updates go as always.
//!
//! Why: on 19.10.2026 the trackers sent the server PC 1.15 GB of diagnostic pictures and 1.41 GB
//! of market records; on 20.10. right after a restart 137 MB of pictures came in ten minutes, all
//! of it through Tailscale's relay, and the server PC's FRITZ!Box answered its own ping in 433 ms
//! instead of 7 ms (the other devices at home in 1 to 4 ms), the operator's game lagging with it.
//! The user: "hier muss garnicht soviel traffic entstehen außer wir machen aktives bugfixing
//! zusammen".
//!
//! How: the operator names an installation (or the first 8 or more characters of its id, or
//! [`ALL`]) with the end of the search in [`FILE`] next to the database, by hand or with
//! `tools/spieler.py <Char> --anfordern`. The server names the seconds left in [`HEADER`] on the
//! tracker's update line (`market_server::wait_for_release`, at once when it changes); the
//! tracker sends until then ([`requested`]), also when the line breaks off meanwhile. A server
//! that does not know it (before 1.3.226) names nothing: nothing goes. The player's switch
//! "Diagnose" still decides whether any of it is made at all (`market::diagnostics`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

/// The header of the update line's answer: seconds the tracker sends its debug data; missing
/// while none is asked for.
pub const HEADER: &str = "X-Grindwatch-Debug";
/// The operator's list next to the database: `{"<installation or its start>": "2026-10-20 04:30"}`,
/// local time.
pub const FILE: &str = "fehlersuche.json";
/// The key for every tracker.
pub const ALL: &str = "alle";
/// Longest search a tracker believes in: a typo in the year never leaves it sending for good.
pub const MAX_SECS: i64 = 7 * 86_400;

/// What the operator asked for: keys (lower case) and the end of each, Unix seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wishes {
    entries: Vec<(String, i64)>,
}

impl Wishes {
    /// The list as [`FILE`] holds it; keys that are no installation (fewer than 8 letters and
    /// digits) and times that are none are left out, a broken file asks for nothing.
    pub fn parse(text: &str) -> Wishes {
        let map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default();
        let entries = map
            .into_iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_ascii_lowercase();
                let install = key.len() >= 8 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
                (key == ALL || install).then_some(())?;
                Some((key, end_of(v.as_str()?)?))
            })
            .collect();
        Wishes { entries }
    }

    /// Seconds left of the search for installation `install` at `now` (Unix seconds), when one is
    /// asked for (the longest of those naming it).
    pub fn left(&self, install: &str, now: i64) -> Option<u64> {
        let install = install.trim().to_ascii_lowercase();
        if install.is_empty() {
            return None;
        }
        self.entries
            .iter()
            .filter(|(k, _)| k == ALL || install.starts_with(k.as_str()))
            .map(|(_, end)| end - now)
            .filter(|s| *s > 0)
            .max()
            .map(|s| s.min(MAX_SECS) as u64)
    }
}

/// "2026-10-20 04:30" (seconds may follow), local time, as Unix seconds.
fn end_of(text: &str) -> Option<i64> {
    let t = text.trim();
    let naive = chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S").or_else(|_| chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M")).ok()?;
    naive.and_local_timezone(chrono::Local).earliest().map(|d| d.timestamp())
}

/// The server's view of [`FILE`]: read again whenever the file changed (its time or its size: two
/// writes within one tick of the clock keep the time), so the operator's edit counts at once and
/// the many questions of the update lines cost a look at the file's entry.
#[derive(Debug, Default)]
pub struct Book {
    path: Option<PathBuf>,
    seen: Mutex<Option<(Option<(SystemTime, u64)>, Wishes)>>,
}

impl Book {
    /// The list in the folder `dir` (the database's).
    pub fn new(dir: Option<&Path>) -> Book {
        Book { path: dir.map(|d| d.join(FILE)), seen: Mutex::new(None) }
    }

    /// Seconds left of the search for `install` now, when one is asked for.
    pub fn left(&self, install: &str) -> Option<u64> {
        self.left_at(install, chrono::Utc::now().timestamp())
    }

    pub fn left_at(&self, install: &str, now: i64) -> Option<u64> {
        let path = self.path.as_ref()?;
        let changed = std::fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if seen.as_ref().is_none_or(|(at, _)| *at != changed) {
            let wishes = changed.and_then(|_| crate::textfile::read(path).ok()).map(|t| Wishes::parse(&t)).unwrap_or_default();
            *seen = Some((changed, wishes));
        }
        seen.as_ref().and_then(|(_, w)| w.left(install, now))
    }
}

/// Until when this tracker sends its debug data (Unix seconds; 0: not now).
static UNTIL: AtomicI64 = AtomicI64::new(0);

/// What the server's answer on the update line named ([`HEADER`]: seconds left, `None` without).
pub fn heard(left: Option<u64>) {
    heard_at(left, chrono::Utc::now().timestamp());
}

pub fn heard_at(left: Option<u64>, now: i64) {
    UNTIL.store(left.map_or(0, |s| now + s.min(MAX_SECS as u64) as i64), Ordering::SeqCst);
}

/// Whether the market server asks this tracker for its debug data now.
pub fn requested() -> bool {
    requested_at(chrono::Utc::now().timestamp())
}

pub fn requested_at(now: i64) -> bool {
    now < UNTIL.load(Ordering::SeqCst)
}

/// The value of [`HEADER`] as the tracker reads it.
pub fn parse_header(value: Option<&str>) -> Option<u64> {
    value.and_then(|v| v.trim().parse::<u64>().ok()).filter(|s| *s > 0)
}

/// The update line cut down to the question for the debug data, for a run without updates
/// (`--testlauf`): asks the market server at `base` as `update::listen` does and takes its
/// answer, for good.
pub fn listen(base: &str, install: &str) {
    let mine = env!("CARGO_PKG_VERSION");
    let enc = crate::market_net::enc;
    loop {
        let before = requested();
        let asked = std::time::Instant::now();
        let q = format!("{base}/api/v1/update/wait?have={mine}&tested=&mine={mine}&install={}&auto=0&debug={}", enc(install), if before { 1 } else { 0 });
        let heard_now = match crate::market_net::get(&q, &[], crate::update::LINE_HOLD + std::time::Duration::from_secs(30)) {
            Ok(r) if r.status == 200 || r.status == 204 => {
                heard(r.debug);
                true
            }
            _ => false,
        };
        // An answer at once without news (a release on offer) must not turn into a request per
        // moment.
        if !heard_now || (requested() == before && asked.elapsed() < std::time::Duration::from_secs(2)) {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        end_of(text).unwrap()
    }

    #[test]
    fn the_operator_names_installations_by_their_start_or_all() {
        let w = Wishes::parse("\u{feff}{\"B382AF66\": \"2026-10-20 04:30\", \"alle\": \"2026-10-20 02:00\", \"x\": \"2026-10-20 09:00\", \"0123456789abcdef\": \"morgen\"}");
        let now = at("2026-10-20 01:00");
        assert_eq!(w.left("b382af6668ba9c4b0000", now), Some(3 * 3600 + 1800), "its start, any case, the longest search");
        assert_eq!(w.left("0123456789abcdef0000", now), Some(3600), "a time that is none: only „alle“");
        assert_eq!(w.left("0123456789abcdef0000", at("2026-10-20 02:00")), None, "over");
        assert_eq!(w.left("", now), None);
        let short = Wishes::parse(r#"{"b382": "2026-10-20 04:30"}"#);
        assert_eq!(short.left("b382af6668ba9c4b", now), None, "fewer than 8 characters name no one");
        assert_eq!(Wishes::parse("kaputt").left("b382af6668ba9c4b", now), None);
        let far = Wishes::parse(r#"{"alle": "2062-10-20 04:30"}"#);
        assert_eq!(far.left("b382af6668ba9c4b", now), Some(MAX_SECS as u64), "a typo in the year: a week at most");
    }

    #[test]
    fn the_server_reads_the_list_again_when_it_changed() {
        let dir = std::env::temp_dir().join(format!("grindwatch_debugreq_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let book = Book::new(Some(&dir));
        let now = at("2026-10-20 01:00");
        assert_eq!(book.left_at("b382af6668ba9c4b", now), None, "no file: nobody");
        std::fs::write(dir.join(FILE), r#"{"b382af66": "2026-10-20 01:10"}"#).unwrap();
        assert_eq!(book.left_at("b382af6668ba9c4b", now), Some(600));
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(dir.join(FILE), "{}").unwrap();
        assert_eq!(book.left_at("b382af6668ba9c4b", now), None, "taken back");
        assert_eq!(Book::new(None).left_at("b382af6668ba9c4b", now), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The only test that sets the tracker's own state (one static for the whole process).
    #[test]
    fn the_tracker_sends_until_the_time_it_heard() {
        assert_eq!((parse_header(Some(" 600 ")), parse_header(Some("0")), parse_header(Some("bald")), parse_header(None)), (Some(600), None, None, None));
        heard_at(Some(600), 1_000);
        assert!(requested_at(1_599) && !requested_at(1_600), "also when the line breaks off meanwhile");
        heard_at(Some(u64::MAX), 1_000);
        assert!(requested_at(1_000 + MAX_SECS - 1) && !requested_at(1_000 + MAX_SECS), "a week at most");
        heard_at(None, 1_000);
        assert!(!requested_at(1_000), "the server named none: over at once");
    }
}
