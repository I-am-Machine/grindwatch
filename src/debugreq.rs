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
//!
//! Slowly and packed: even asked, the data must not choke the server PC's line. The server names
//! each asked tracker its share of [`BUDGET`] in [`PACE_HEADER`]; the tracker packs its debug
//! uploads with gzip and sends the big ones piece by piece at that pace, one at a time
//! (`market_net::post_debug`). A server that names no pace (1.3.226) gets them as before.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// The header of the update line's answer: seconds the tracker sends its debug data; missing
/// while none is asked for.
pub const HEADER: &str = "X-Grindwatch-Debug";
/// Beside [`HEADER`]: the bytes a second this tracker sends its debug data at.
pub const PACE_HEADER: &str = "X-Grindwatch-Debug-Pace";
/// Bytes a second of debug data from all asked trackers together. Measured on 20.10.2026 with the
/// server PC on its cable: while about 45 KB/s came in through Tailscale the FRITZ!Box answered in
/// 5 ms, at about 350 KB/s (the pictures after a restart) in 433 ms. 40 KB/s are 144 MB an hour,
/// a tracker's twelve pictures waiting in a quarter of an hour.
pub const BUDGET: u64 = 40_000;
/// The least pace a tracker is given, however many are asked: its pieces still come well within
/// the server's 10 seconds of waiting for the next bytes.
pub const MIN_PACE: u64 = 2_000;
/// How far a tracker's uploads may run ahead of their pace: a sleep comes back late by up to a
/// timer tick, and the time lost so is made up.
pub(crate) const AHEAD: Duration = Duration::from_millis(250);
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

    /// Whether anything is asked at `now`.
    pub fn any(&self, now: i64) -> bool {
        self.entries.iter().any(|(_, end)| *end > now)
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
        Book::named(dir, FILE)
    }

    /// A list of the same kind under another name in `dir`: the operator's update requests
    /// (`update::WANTED_FILE`).
    pub fn named(dir: Option<&Path>, file: &str) -> Book {
        Book { path: dir.map(|d| d.join(file)), seen: Mutex::new(None) }
    }

    /// Seconds left of the search for `install` now, when one is asked for.
    pub fn left(&self, install: &str) -> Option<u64> {
        self.left_at(install, chrono::Utc::now().timestamp())
    }

    pub fn left_at(&self, install: &str, now: i64) -> Option<u64> {
        self.read(|w| w.left(install, now)).flatten()
    }

    /// Whether the list names anything not over at `now`: the update block (`updateblock`) asks
    /// with every request, and an empty list must cost no more than a look at the file's entry.
    pub fn any_at(&self, now: i64) -> bool {
        self.read(|w| w.any(now)).unwrap_or(false)
    }

    /// `f` on the list as the file holds it now; `None` without a folder.
    fn read<R>(&self, f: impl FnOnce(&Wishes) -> R) -> Option<R> {
        let path = self.path.as_ref()?;
        let changed = std::fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if seen.as_ref().is_none_or(|(at, _)| *at != changed) {
            let wishes = changed.and_then(|_| crate::textfile::read(path).ok()).map(|t| Wishes::parse(&t)).unwrap_or_default();
            *seen = Some((changed, wishes));
        }
        seen.as_ref().map(|(_, w)| f(w))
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

/// The value of [`HEADER`] as the tracker reads it; [`PACE_HEADER`]'s the same way.
pub fn parse_header(value: Option<&str>) -> Option<u64> {
    value.and_then(|v| v.trim().parse::<u64>().ok()).filter(|s| *s > 0)
}

/// The pace the server's last answer on the update line named (bytes a second; 0: none).
static PACE: AtomicU64 = AtomicU64::new(0);

/// What the update line's answer named in [`PACE_HEADER`].
pub fn heard_pace(pace: Option<u64>) {
    PACE.store(pace.map_or(0, |p| p.max(MIN_PACE)), Ordering::SeqCst);
}

/// The bytes a second this tracker sends its debug data at; `None` for a server that names none
/// (before 1.3.227), which takes them whole and unpacked.
pub fn pace() -> Option<u64> {
    Some(PACE.load(Ordering::SeqCst)).filter(|p| *p > 0)
}

/// The piece a paced upload sends at a time: about a quarter of a second's worth.
pub fn piece(rate: u64) -> usize {
    (rate / 4).clamp(1024, 16 * 1024) as usize
}

/// The pace of a tracker's debug uploads together: one paced upload at a time (pictures, logs
/// and the market's records each have their thread), every byte counted.
#[derive(Debug, Default)]
pub struct Pacer {
    /// When the uploads are through with the bytes handed out so far, at their pace.
    free_at: Mutex<Option<Instant>>,
    turn: Mutex<()>,
}

/// This tracker's (`market_net::post_debug`).
pub static PACER: Pacer = Pacer::new();

impl Pacer {
    pub const fn new() -> Pacer {
        Pacer { free_at: Mutex::new(None), turn: Mutex::new(()) }
    }

    /// How long `n` more bytes wait at `now` before they go at `rate`; they are counted as sent.
    pub fn wait(&self, n: usize, rate: u64, now: Instant) -> Duration {
        let mut free = self.free_at.lock().unwrap_or_else(|e| e.into_inner());
        let done = free.map_or(now, |f| f.max(now)) + Duration::from_secs_f64(n as f64 / rate.max(1) as f64);
        *free = Some(done);
        done.saturating_duration_since(now + AHEAD)
    }

    /// The turn of a paced upload: held while it is sent.
    pub fn turn(&self) -> std::sync::MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(|e| e.into_inner())
    }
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
                heard_pace(r.pace);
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

    /// One tracker's uploads at their pace: a burst of a quarter second's worth goes at once, then
    /// each piece in turn, whichever upload's it is; however many trackers are asked, a tracker's
    /// piece never waits near the 10 seconds after which the server gives up on a body.
    #[test]
    fn the_uploads_hold_their_pace_together() {
        let t0 = Instant::now();
        let pacer = Pacer::new();
        assert_eq!(pacer.wait(piece(BUDGET), BUDGET, t0), Duration::ZERO, "the first piece at once");
        let (mut now, mut sent) = (t0, piece(BUDGET));
        while sent < 3_000_000 {
            now += pacer.wait(piece(BUDGET), BUDGET, now);
            sent += piece(BUDGET);
        }
        let expected = sent as f64 / BUDGET as f64 - AHEAD.as_secs_f64();
        assert!(((now - t0).as_secs_f64() - expected).abs() < 0.05, "{:?} for {sent} bytes, {expected} s expected", now - t0);
        let slow = Pacer::new();
        let longest = (0..3).map(|_| slow.wait(piece(MIN_PACE), MIN_PACE, t0)).max().unwrap();
        assert!(longest < Duration::from_secs(2), "{longest:?}");
        assert_eq!((piece(MIN_PACE), piece(BUDGET), piece(10_000_000)), (1024, 10_000, 16 * 1024));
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
