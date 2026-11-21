//! Forecasts against what then happened. "Inventar voll in", "reicht ~" of the potions and
//! "Level-Up in" are noted every few minutes; when the inventory gets full, the potions run out
//! or the level comes, every note is matched with the time it really took. (The converters
//! last as long as the game says, `pots::CONVERTER_SECS`: nothing to learn about them.) Each
//! match goes to `prognose-protokoll.csv`, and per character and kind the last events are kept
//! with their ratio of real to forecast time. Its median corrects the next forecasts of that
//! kind: a character whose potions always ran out sooner than said gets a shorter "reicht ~",
//! and the correction grows more certain with every event.
//!
//! A forecast says "at the pace of the last while, hunting on": a note is dropped when the
//! hunt stops (for `VOID_AFTER`: a teleport's loading screen is no stop), the inventory is
//! emptied or the potions are refilled before the event comes, and when the event stays away far
//! longer than said (something unseen happened). Each note keeps what it rested on, for the
//! protocol: a forecast gone wrong can be traced to its reading.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// What a forecast is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Full,
    Sp,
    Hp,
    Conv,
    Level,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Full, Kind::Sp, Kind::Hp, Kind::Conv, Kind::Level];

    /// Key in the files (the same as `verbrauch`'s kinds for the potions and converters).
    pub fn key(self) -> &'static str {
        match self {
            Kind::Full => "voll",
            Kind::Sp => "sp",
            Kind::Hp => "hp",
            Kind::Conv => "conv",
            Kind::Level => "level",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Full => "Inventar voll",
            Kind::Sp => "SP-Pots leer",
            Kind::Hp => "HP-Pots leer",
            Kind::Conv => "Converter leer",
            Kind::Level => "Level-Up",
        }
    }

    pub fn index(self) -> usize {
        Kind::ALL.iter().position(|k| *k == self).unwrap_or(0)
    }
}

/// A forecast is noted this often per character and kind at most.
pub const NOTE_EVERY: f64 = 600.0;
/// Forecasts shorter than this are not judged (they are about to come true anyway), nor longer
/// than this (a day away, too much changes meanwhile).
pub const MIN_HORIZON: f64 = 120.0;
pub const MAX_HORIZON: f64 = 24.0 * 3600.0;
/// Events kept per character and kind.
pub const KEEP: usize = 30;
/// Events needed before they correct the next forecasts; the correction stays in this range.
pub const MIN_SAMPLES: usize = 5;
pub const FACTOR_MIN: f64 = 0.5;
pub const FACTOR_MAX: f64 = 2.0;
/// A note whose event has not come after this many times the forecast plus this much is
/// dropped: the inventory was emptied unseen, the potions refilled, the character gone.
pub const STALE_TIMES: f64 = 3.0;
pub const STALE_PLUS: f64 = 7200.0;
/// The hunt counts as stopped, and its notes as void, once it was off this long: not hunting for
/// a moment (a teleport's loading screen, a tick without the autohunt icon) is no stop. Dropping
/// the notes at every loading screen left only the last one before the event to be judged, the
/// one closest to it and so the least exact: the one level-up forecast judged on 15.10.2026 was
/// such a note, made a few seconds after a teleport.
pub const VOID_AFTER: f64 = 120.0;
/// A level shown one higher is the level-up only while the bar stands at the start of the level,
/// up to this share: the header showed the old level for hours after the level-up now and then
/// (Khabib_Normagomedov 72 → 73 on 20.11.2026 about 12 h late, Holycashcow 73 → 74 on 21.11.2026
/// about 10 h, the bar half into the new level when it switched), and judged against such a
/// switch, the forecast before it said hours for an event that came in seconds.
pub const LEVEL_UP_FILL: f64 = 0.1;
/// Level-up events that came in less than this share of their forecast, from before
/// `LEVEL_UP_FILL`: such switches seconds after a forecast of hours (ratios 0.0 and 0.00006 in the
/// user's file of 21.11.2026). They go when the log is loaded, before they correct anything.
pub const LEVEL_IMPLAUSIBLE: f64 = 0.05;

/// One event: the ratio of real to forecast time over the notes before it (median), the
/// longest forecast among them in seconds, and when it came (unix time).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub ratio: f64,
    pub horizon: f64,
    pub at: i64,
}

/// A note matched with its event, for the protocol file.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub char: String,
    pub kind: Kind,
    /// When the forecast was made (unix time).
    pub noted_at: i64,
    /// What the plain calculation said, what was shown (corrected), what it really took.
    pub predicted: f64,
    pub shown: f64,
    pub actual: f64,
    /// What the forecast rested on ("Füllung 420/421 px, Tempo 60 min Jagdzeit"), if said.
    pub basis: String,
}

/// How the forecasts of one kind did for a character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    /// Events judged.
    pub n: usize,
    /// Typical deviation of the real time from the forecast, in per cent (median).
    pub err_pct: f64,
    /// The correction in use, once there are enough events.
    pub factor: Option<f64>,
}

#[derive(Clone, Debug)]
struct Pending {
    at: f64,
    unix: i64,
    predicted: f64,
    shown: f64,
    basis: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ForecastLog {
    /// Per character and kind (`Kind::key`): the last events.
    pub samples: BTreeMap<String, BTreeMap<String, Vec<Sample>>>,
    #[serde(skip)]
    pending: HashMap<(String, Kind), Vec<Pending>>,
    #[serde(skip)]
    last_note: HashMap<(String, Kind), f64>,
    /// Since when each character is not hunting.
    #[serde(skip)]
    off_since: HashMap<String, f64>,
    #[serde(skip)]
    pub dirty: bool,
}

fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

impl ForecastLog {
    pub fn load(path: &Path) -> Self {
        let mut log: Self = crate::config::load_json_or_keep(path);
        log.drop_implausible();
        log
    }

    /// Drops the level-up events that came in less than `LEVEL_IMPLAUSIBLE` of their forecast (a
    /// level shown late, see `LEVEL_UP_FILL`).
    fn drop_implausible(&mut self) {
        for kinds in self.samples.values_mut() {
            if let Some(level) = kinds.get_mut(Kind::Level.key()) {
                let before = level.len();
                level.retain(|s| s.ratio >= LEVEL_IMPLAUSIBLE);
                self.dirty |= level.len() != before;
            }
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, path)
    }

    /// Notes a forecast made now (`unix`: the wall clock): the plain calculation `predicted`
    /// and the corrected time `shown`, both in seconds, and what it rested on. At most one every
    /// `NOTE_EVERY` seconds per character and kind.
    #[allow(clippy::too_many_arguments)]
    pub fn note(&mut self, now: f64, unix: i64, char: &str, kind: Kind, predicted: f64, shown: f64, basis: &str) {
        if char.is_empty() || !(MIN_HORIZON..=MAX_HORIZON).contains(&predicted) || !shown.is_finite() {
            return;
        }
        let key = (char.to_string(), kind);
        if self.last_note.get(&key).is_some_and(|t| now - t < NOTE_EVERY) {
            return;
        }
        self.last_note.insert(key.clone(), now);
        self.pending.entry(key).or_default().push(Pending { at: now, unix, predicted, shown, basis: basis.to_string() });
    }

    /// The event came now: every note of the character and kind is matched with the time it
    /// really took, and the event joins the character's samples. Returns the matches.
    pub fn resolve(&mut self, now: f64, char: &str, kind: Kind) -> Vec<Resolved> {
        let key = (char.to_string(), kind);
        self.last_note.remove(&key);
        let Some(notes) = self.pending.remove(&key) else { return Vec::new() };
        let mut out = Vec::new();
        for p in notes {
            let actual = now - p.at;
            if actual > 0.0 {
                out.push(Resolved { char: char.to_string(), kind, noted_at: p.unix, predicted: p.predicted, shown: p.shown, actual, basis: p.basis });
            }
        }
        if out.is_empty() {
            return out;
        }
        let mut ratios: Vec<f64> = out.iter().map(|r| r.actual / r.predicted).collect();
        let ratio = median(&mut ratios).unwrap_or(1.0);
        let horizon = out.iter().map(|r| r.predicted).fold(0.0, f64::max);
        let at = out.iter().map(|r| r.noted_at).max().unwrap_or(0);
        let list = self.samples.entry(char.to_string()).or_default().entry(kind.key().to_string()).or_default();
        list.push(Sample { ratio, horizon, at });
        while list.len() > KEEP {
            list.remove(0);
        }
        self.dirty = true;
        out
    }

    /// Whether the character's hunt counts as stopped, told at every look whether it hunts:
    /// once it has not hunted for `VOID_AFTER`.
    pub fn stopped(&mut self, char: &str, now: f64, hunting: bool) -> bool {
        if hunting {
            self.off_since.remove(char);
            return false;
        }
        let since = *self.off_since.entry(char.to_string()).or_insert(now);
        now - since >= VOID_AFTER
    }

    /// The notes of the character and kind say nothing any more (the hunt stopped, the
    /// inventory was emptied, the potions refilled).
    pub fn void(&mut self, char: &str, kind: Kind) {
        let key = (char.to_string(), kind);
        self.pending.remove(&key);
        self.last_note.remove(&key);
    }

    pub fn void_all(&mut self, char: &str) {
        for k in Kind::ALL {
            self.void(char, k);
        }
    }

    /// Drops notes whose event stayed away far longer than they said.
    pub fn expire(&mut self, now: f64) {
        for notes in self.pending.values_mut() {
            notes.retain(|p| now - p.at <= p.predicted * STALE_TIMES + STALE_PLUS);
        }
        self.pending.retain(|_, n| !n.is_empty());
    }

    /// Notes waiting for their event (for tests and the debug dump).
    pub fn pending_count(&self, char: &str, kind: Kind) -> usize {
        self.pending.get(&(char.to_string(), kind)).map_or(0, |n| n.len())
    }

    fn events(&self, char: &str, kind: Kind) -> &[Sample] {
        self.samples.get(char).and_then(|m| m.get(kind.key())).map_or(&[], |v| v.as_slice())
    }

    /// Real time per forecast time of the character's events of the kind (median), once there
    /// are enough of them; the next forecasts are multiplied with it.
    pub fn factor(&self, char: &str, kind: Kind) -> Option<f64> {
        let ev = self.events(char, kind);
        if ev.len() < MIN_SAMPLES {
            return None;
        }
        let mut ratios: Vec<f64> = ev.iter().map(|s| s.ratio).collect();
        median(&mut ratios).map(|m| m.clamp(FACTOR_MIN, FACTOR_MAX))
    }

    /// How the forecasts of the kind did for the character, once one event was judged.
    pub fn quality(&self, char: &str, kind: Kind) -> Option<Quality> {
        let ev = self.events(char, kind);
        if ev.is_empty() {
            return None;
        }
        let mut errs: Vec<f64> = ev.iter().map(|s| (s.ratio - 1.0).abs() * 100.0).collect();
        Some(Quality { n: ev.len(), err_pct: median(&mut errs).unwrap_or(0.0), factor: self.factor(char, kind) })
    }

    /// How the forecasts of the kind did over all characters (median deviation of every event).
    pub fn quality_all(&self, kind: Kind) -> Option<Quality> {
        let mut errs: Vec<f64> = self.samples.values().filter_map(|m| m.get(kind.key())).flatten().map(|s| (s.ratio - 1.0).abs() * 100.0).collect();
        let n = errs.len();
        median(&mut errs).map(|err_pct| Quality { n, err_pct, factor: None })
    }

    pub fn reset_all(&mut self) {
        self.samples.clear();
        self.pending.clear();
        self.last_note.clear();
        self.off_since.clear();
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_matched_with_the_event_and_correct_the_next_forecasts() {
        let mut log = ForecastLog::default();
        // Every ten minutes "full in 2 h, 1 h 47, ..."; the inventory is full after 1 h 30:
        // every forecast was too long by a third.
        for k in 0..6 {
            let t = k as f64 * 600.0;
            log.note(t, 1000 + k, "Sinx", Kind::Full, (5400.0 - t) * 4.0 / 3.0, (5400.0 - t) * 4.0 / 3.0, "");
            // Within the ten minutes nothing more is noted.
            log.note(t + 60.0, 1000, "Sinx", Kind::Full, 1.0e9, 1.0e9, "");
        }
        assert_eq!(log.pending_count("Sinx", Kind::Full), 6);
        assert_eq!(log.factor("Sinx", Kind::Full), None);
        let done = log.resolve(5400.0, "Sinx", Kind::Full);
        assert_eq!(done.len(), 6);
        assert_eq!((done[0].noted_at, done[0].predicted, done[0].actual), (1000, 7200.0, 5400.0));
        assert_eq!(log.pending_count("Sinx", Kind::Full), 0);
        let s = log.samples["Sinx"]["voll"][0];
        assert!((s.ratio - 0.75).abs() < 1e-9, "{:?}", s);
        assert_eq!(s.horizon, 7200.0);
        assert!(log.dirty);
        // Four more such events: the correction kicks in, in the range.
        for e in 1..5 {
            let t0 = 10000.0 * e as f64;
            log.note(t0, 2000, "Sinx", Kind::Full, 4000.0, 4000.0, "");
            log.resolve(t0 + 2000.0, "Sinx", Kind::Full);
        }
        let q = log.quality("Sinx", Kind::Full).unwrap();
        assert_eq!(q.n, 5);
        assert_eq!(log.factor("Sinx", Kind::Full), Some(0.5));
        assert_eq!(q.factor, Some(0.5));
        assert!((q.err_pct - 50.0).abs() < 1.0);
        // Over all characters: one more, well forecast, and the median moves.
        log.note(0.0, 1, "Bandito", Kind::Full, 1000.0, 1000.0, "");
        log.resolve(1000.0, "Bandito", Kind::Full);
        let all = log.quality_all(Kind::Full).unwrap();
        assert_eq!(all.n, 6);
        assert!((all.err_pct - 50.0).abs() < 1.0 && all.factor.is_none(), "{all:?}");
        assert_eq!(log.quality_all(Kind::Level), None);
        // Other kinds and characters know nothing of it.
        assert_eq!(log.factor("Sinx", Kind::Sp), None);
        assert_eq!(log.quality("Bandito", Kind::Sp), None);
        assert!(log.resolve(1.0, "Bandito", Kind::Full).is_empty());
    }

    #[test]
    fn only_forecasts_in_range_are_noted_and_voided_ones_are_gone() {
        let mut log = ForecastLog::default();
        log.note(0.0, 1, "Sinx", Kind::Sp, 60.0, 60.0, "");
        log.note(0.0, 1, "Sinx", Kind::Sp, 2.0 * 86400.0, 2.0 * 86400.0, "");
        log.note(0.0, 1, "", Kind::Sp, 600.0, 600.0, "");
        assert_eq!(log.pending_count("Sinx", Kind::Sp), 0);
        log.note(0.0, 1, "Sinx", Kind::Sp, 600.0, 500.0, "");
        assert_eq!(log.pending_count("Sinx", Kind::Sp), 1);
        // The potions were refilled: the note says nothing, and a new one may come at once.
        log.void("Sinx", Kind::Sp);
        assert_eq!(log.pending_count("Sinx", Kind::Sp), 0);
        log.note(1.0, 2, "Sinx", Kind::Sp, 600.0, 500.0, "");
        assert_eq!(log.pending_count("Sinx", Kind::Sp), 1);
        // The event stays away far too long: dropped.
        log.expire(600.0 * STALE_TIMES + STALE_PLUS + 2.0);
        assert_eq!(log.pending_count("Sinx", Kind::Sp), 0);
        assert!(log.samples.is_empty() && !log.dirty);
        // The shown (corrected) time is what the protocol reports next to the calculation.
        log.note(2.0, 3, "Sinx", Kind::Level, 3600.0, 1800.0, "");
        let done = log.resolve(1802.0, "Sinx", Kind::Level);
        assert_eq!((done[0].predicted, done[0].shown, done[0].actual), (3600.0, 1800.0, 1800.0));
        assert!((log.samples["Sinx"]["level"][0].ratio - 0.5).abs() < 1e-9);
    }

    /// "Level-Up in" noted while the autohunt teleports now and then, each time with four seconds
    /// of loading screen, the last one 700 s before the level comes. `void_at_once`: drop the
    /// notes at every look without hunting (before `VOID_AFTER`). Returns the notes judged.
    fn teleporting_hunt(void_at_once: bool) -> Vec<Resolved> {
        let mut log = ForecastLog::default();
        let level_at = 3854.0;
        let teleports = [170.0, 650.0, 1100.0, 1700.0, 2300.0, 3000.0, 3150.0];
        let mut t = 0.0;
        while t < level_at {
            let hunting = !teleports.iter().any(|tp| (*tp..tp + 4.0).contains(&t));
            let stopped = log.stopped("Khabib", t, hunting);
            if hunting {
                log.note(t, t as i64, "Khabib", Kind::Level, level_at - t, level_at - t, "Füllung 300/421 px, Tempo 60 min Jagdzeit");
            } else if stopped || void_at_once {
                log.void("Khabib", Kind::Level);
            }
            t += 1.0;
        }
        log.resolve(level_at, "Khabib", Kind::Level)
    }

    #[test]
    fn a_teleport_does_not_drop_the_notes() {
        // Khabib_Normagomedov on 15.10.2026: the one level-up forecast judged was noted 14
        // minutes before the level, seconds after a teleport. Dropping the notes at every
        // loading screen left only the note after the last teleport: the shortest and least
        // exact one.
        let old = teleporting_hunt(true);
        assert_eq!(old.iter().map(|r| r.noted_at).collect::<Vec<_>>(), vec![3154]);
        // Now all of them are judged, ten minutes apart, with what they rested on.
        let all = teleporting_hunt(false);
        assert_eq!(all.iter().map(|r| r.noted_at).collect::<Vec<_>>(), vec![0, 600, 1200, 1800, 2400, 3004, 3604]);
        assert!(all.iter().all(|r| r.basis.starts_with("Füllung 300/421 px")));
        // A hunt that really stops counts as stopped after `VOID_AFTER`.
        let mut log = ForecastLog::default();
        assert!(!log.stopped("Sinx", 0.0, false));
        assert!(!log.stopped("Sinx", VOID_AFTER - 1.0, false));
        assert!(log.stopped("Sinx", VOID_AFTER, false));
        assert!(!log.stopped("Sinx", VOID_AFTER + 1.0, true));
        assert!(!log.stopped("Sinx", VOID_AFTER + 2.0, false), "wieder von vorn");
        assert!(!log.stopped("Bandito", VOID_AFTER + 2.0, false));
    }

    #[test]
    fn the_correction_stays_in_range_and_survives_a_restart() {
        let mut log = ForecastLog::default();
        for e in 0..MIN_SAMPLES {
            let t0 = 100000.0 * e as f64;
            log.note(t0, 7, "Sinx", Kind::Conv, 1000.0, 1000.0, "");
            log.resolve(t0 + 9000.0, "Sinx", Kind::Conv);
        }
        assert_eq!(log.factor("Sinx", Kind::Conv), Some(FACTOR_MAX));
        let dir = std::env::temp_dir().join(format!("grindwatch_prognosen_{}", std::process::id()));
        let path = dir.join("prognosen.json");
        log.save(&path).unwrap();
        let again = ForecastLog::load(&path);
        assert_eq!(again.samples, log.samples);
        assert_eq!(again.factor("Sinx", Kind::Conv), Some(FACTOR_MAX));
        assert_eq!(again.pending_count("Sinx", Kind::Conv), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The user's level samples of 21.11.2026: Knechtus_Maximus 0.786, 0.0, 0.0 and -Sandra-
    /// 0.513, 0.00006, 1.137, the zeros from a level shown hours late (`LEVEL_UP_FILL`). They go
    /// at the load and the file is written again; the plausible ones and other kinds stay.
    #[test]
    fn level_ups_shown_late_are_dropped_at_the_load() {
        let s = |ratio| Sample { ratio, horizon: 70000.0, at: 1 };
        let mut log = ForecastLog::default();
        log.samples.entry("Knechtus_Maximus".into()).or_default().insert("level".into(), vec![s(0.786), s(0.0), s(0.0)]);
        log.samples.entry("-Sandra-".into()).or_default().insert("level".into(), vec![s(0.513), s(0.000_06), s(1.137)]);
        log.samples.entry("-Sandra-".into()).or_default().insert("voll".into(), vec![s(0.01)]);
        let dir = std::env::temp_dir().join(format!("grindwatch_prognosen_spaet_{}", std::process::id()));
        let path = dir.join("prognosen.json");
        log.save(&path).unwrap();
        let again = ForecastLog::load(&path);
        assert_eq!(again.samples["Knechtus_Maximus"]["level"], vec![s(0.786)]);
        assert_eq!(again.samples["-Sandra-"]["level"], vec![s(0.513), s(1.137)]);
        assert_eq!(again.samples["-Sandra-"]["voll"], vec![s(0.01)]);
        assert!(again.dirty);
        let _ = std::fs::remove_dir_all(dir);
    }
}
