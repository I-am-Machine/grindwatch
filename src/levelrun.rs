//! Every level a character goes through, with what the tracker counted for it: the check of the
//! EXP counting against what really happens in the game. A level is a fixed amount of base EXP
//! (`exptable`), so the EXP counted from one level-up to the next should come to that amount; how
//! far it is off is how far EXP/h is off.
//!
//! A run starts at a level-up the tracker sees (or, without one, when it first watches the
//! character at that level) and ends at the next. In between it adds up the base EXP of the
//! battle log's lines (read and estimated apart), the total EXP/h rests on (the lines scaled by the
//! bar where the battle log misses some), the bar's own EXP, hunting time and the wall time the
//! tracker watched the character. Runs are kept across restarts of the tracker (`level-laeufe.json`);
//! the time it did not run counts as not watched. Each level that ends goes as one line to
//! `levelup-protokoll.csv`. Only a level seen from start to end is complete, and only a complete
//! one watched (nearly) all the time is a check: EXP gained while the tracker was not looking is
//! missing from its count.
//!
//! What it checks: "Gezählt" is what EXP/h rests on. Where the battle log misses lines, they are
//! scaled up by the bar, and the bar is read through the table, so then the count comes back to
//! the table by itself: it checks that nothing is lost on the way (gaps, level-ups, the factor),
//! not the table. The battle log alone ("Kampflog Abweichung", read and estimated lines) is
//! independent of the table; it can only show less than the level holds (missed lines), never
//! more. `needbook` compares the two per bar pixel.

use crate::exptable::{need, ExpTable};
use crate::{tr, trf};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Longest pause between two looks at a character that still counts as watched (a teleport's
/// loading screen, a slow tick); a longer one (minimized, character select, the tracker not
/// running) is time the tracker did not watch.
pub const WATCH_GAP: f64 = 30.0;
/// A level-up counts as seen when the level before it was seen at most this long before.
pub const SEEN_GAP: f64 = 120.0;
/// A complete level is a check when the tracker missed at most this much of it, or this share of
/// a long one.
pub const CHECK_UNWATCHED: f64 = 300.0;
pub const CHECK_UNWATCHED_SHARE: f64 = 0.01;
/// Complete levels kept per character for the tooltip.
pub const RECENT: usize = 3;

/// What one engine tick counted for a character.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Delta {
    /// Base EXP of the battle log's lines read, of the lines estimated (kills the window could
    /// only show as repeats), the total EXP/h rests on, and the bar's (negative when the bar takes
    /// back a level-up it misread).
    pub read: f64,
    pub estimated: f64,
    pub counted: f64,
    pub bar: f64,
    /// Hunting seconds (the session's active time).
    pub active: f64,
    /// The end of the Base fill was covered (the chat window over it): "Level-Up in" rested on
    /// the last visible fill carried forward with the EXP counted since.
    pub covered: bool,
    /// A stretch of the bar finished in this tick, for the EXP table (`needbook::Probe`): level,
    /// line EXP, share of the level.
    pub stretch: Option<(u32, f64, f64)>,
    /// A span of the bar finished in this tick, for the market server (`needbook::Span`).
    pub span: Option<crate::needbook::Span>,
}

/// One level of a character, as far as the tracker saw it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub level: u32,
    /// Unix time it began (or watching it began), and of the last look at it.
    pub since: i64,
    pub last: i64,
    /// The level-up into it was seen: the run holds the whole level.
    pub from_start: bool,
    pub read: f64,
    pub estimated: f64,
    pub counted: f64,
    pub bar: f64,
    /// Seconds: hunting time, wall time watched, wall time with the end of the fill covered.
    pub active: f64,
    pub watched: f64,
    pub covered: f64,
}

/// A level that ended.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Done {
    pub run: Run,
    /// Unix time of the level-up (when the header's readings agreed on the next level).
    pub ended: i64,
    /// The level-up was seen as it came, not found after a gap.
    pub end_seen: bool,
    /// Base EXP of the level by the table, if it has the level.
    pub need: Option<u64>,
}

impl Done {
    pub fn wall(&self) -> f64 {
        (self.ended - self.run.since).max(0) as f64
    }

    pub fn unwatched(&self) -> f64 {
        (self.wall() - self.run.watched).max(0.0)
    }

    /// Seen from the level-up into it to the level-up out of it.
    pub fn complete(&self) -> bool {
        self.run.from_start && self.end_seen
    }

    /// Complete and watched (nearly) all the time: its count against the table is the check.
    pub fn checked(&self) -> bool {
        self.complete() && self.unwatched() <= CHECK_UNWATCHED.max(self.wall() * CHECK_UNWATCHED_SHARE)
    }

    /// The EXP counted against the table (-0.02: two per cent short).
    pub fn deviation(&self) -> Option<f64> {
        self.need.filter(|n| *n > 0).map(|n| self.run.counted / n as f64 - 1.0)
    }

    pub fn bar_deviation(&self) -> Option<f64> {
        self.need.filter(|n| *n > 0).map(|n| self.run.bar / n as f64 - 1.0)
    }

    /// The battle log's own lines (read and estimated, not scaled by the bar) against the table.
    pub fn lines_deviation(&self) -> Option<f64> {
        self.need.filter(|n| *n > 0).map(|n| (self.run.read + self.run.estimated) / n as f64 - 1.0)
    }

    /// For the "Level-Up in" tooltip: the last complete level of the character against the table.
    pub fn summary(&self) -> Option<String> {
        let dev = self.deviation()?;
        let shown = |v: f64| crate::i18n::decimal(&format!("{:.1}", v));
        let watched = if self.checked() {
            tr!("ganz beobachtet").to_string()
        } else {
            trf!("{} h davon nicht beobachtet", shown(self.unwatched() / 3600.0))
        };
        Some(trf!(
            "Lv. {} bis {} in {} h ({}): gezählt {} % der EXP-Tabelle, Kampflog allein {} %.",
            self.run.level,
            self.run.level + 1,
            shown(self.wall() / 3600.0),
            watched,
            shown((1.0 + dev) * 100.0),
            shown((1.0 + self.lines_deviation().unwrap_or(-1.0)) * 100.0)
        ))
    }

    /// One line of `levelup-protokoll.csv` (see `CSV_HEADER`).
    pub fn csv_line(&self, char: &str) -> String {
        let at = |t: i64| chrono::DateTime::from_timestamp(t, 0).map(|t| t.with_timezone(&chrono::Local));
        let end = at(self.ended);
        let begin = at(self.run.since).map_or(String::new(), |t| t.format("%d.%m.%Y %H:%M:%S").to_string());
        let pct = |v: Option<f64>| v.map_or(String::new(), |d| de1(d * 100.0));
        let int = |v: f64| format!("{:.0}", v.max(0.0));
        let whole = match (self.run.from_start, self.end_seen) {
            (true, true) => "ja",
            (false, _) => "nein: Anfang nicht gesehen",
            (true, false) => "nein: Level-Up in einer Lücke",
        };
        format!(
            "{};{};{};{} → {};{};{};{};{};{};{};{};{};{};{};{};{};{};{};{}\r\n",
            end.map_or(String::new(), |t| t.format("%d.%m.%Y").to_string()),
            end.map_or(String::new(), |t| t.format("%H:%M:%S").to_string()),
            char.replace(';', ","),
            self.run.level,
            self.run.level + 1,
            whole,
            if self.checked() { "ja" } else { "nein" },
            begin,
            de2(self.wall() / 3600.0),
            de2(self.run.active / 3600.0),
            de2(self.unwatched() / 3600.0),
            de2(self.run.covered / 3600.0),
            self.need.map_or(String::new(), |n| n.to_string()),
            int(self.run.counted),
            pct(self.deviation()),
            int(self.run.read),
            int(self.run.estimated),
            int(self.run.bar),
            pct(self.bar_deviation()),
            pct(self.lines_deviation()),
        )
    }
}

pub const CSV_HEADER: &str = "Datum;Uhrzeit;Charakter;Level;Ganz gesehen;Prüfung;Level begann;Wandzeit (h);Jagdzeit (h);Nicht beobachtet (h);\
Füllung verdeckt (h);Tabelle (EXP);Gezählt (EXP);Abweichung (%);Kampflog gelesen (EXP);Kampflog geschätzt (EXP);Balken (EXP);Balken Abweichung (%);\
Kampflog Abweichung (%)\r\n";

fn de1(v: f64) -> String {
    format!("{:.1}", v).replace('.', ",")
}

fn de2(v: f64) -> String {
    format!("{:.2}", v).replace('.', ",")
}

/// The open run of every character and the last complete level of each.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct LevelRuns {
    pub runs: BTreeMap<String, Run>,
    /// The last `RECENT` complete levels of each character, oldest first.
    #[serde(default)]
    pub recent: BTreeMap<String, Vec<Done>>,
    /// The game's highest base level as last seen: a character window without a bar on it (the
    /// same for every character of the server: -Sandra-'s window showed it while
    /// Khabib_Normagomedov's level row lay under his hotkey bar, 2026-10-20). Forgotten once a
    /// window shows a bar on that level.
    #[serde(default)]
    pub top_level: Option<u32>,
    /// (engine time, level) of the last look at each character in this run of the tracker.
    #[serde(skip)]
    seen: HashMap<String, (f64, u32)>,
    #[serde(skip)]
    pub dirty: bool,
}

impl LevelRuns {
    pub fn load(path: &Path) -> Self {
        let mut runs: Self = crate::config::load_json_or_keep(path);
        // A highest level noted before the game raised it (70 until 12.11.2026) is none any more:
        // every character on it would go on as if no EXP could come.
        if runs.top_level.is_some_and(|l| l < crate::exptable::TOP_LEVEL) {
            runs.top_level = None;
            runs.dirty = true;
        }
        runs
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, path)
    }

    /// The character was looked at now (`now`: engine seconds, `unix`: the wall clock) at
    /// `level` (`None` while the header's readings do not agree on one) and this tick counted
    /// `d`. Returns the level that ended when the level went up by one: seen as it came when the
    /// level before was looked at just before; after a gap (minimized, character select) its
    /// moment lies somewhere in the gap. A level-up while the tracker did not run, or any other
    /// change of the level (a misread, another character of that name), ends the run without a
    /// line.
    pub fn feed(&mut self, char: &str, level: Option<u32>, now: f64, unix: i64, d: &Delta, table: &ExpTable) -> Option<Done> {
        if char.is_empty() {
            return None;
        }
        let prev = self.seen.get(char).copied();
        let Some(lv) = level.or(prev.map(|p| p.1)).or(self.runs.get(char).map(|r| r.level)) else { return None };
        let fresh = |from_start: bool| Run { level: lv, since: unix, last: unix, from_start, ..Default::default() };
        let mut done = None;
        match self.runs.get(char) {
            Some(r) if r.level == lv => {}
            Some(r) if lv == r.level + 1 && prev.is_some_and(|p| p.1 == r.level) => {
                let end_seen = prev.is_some_and(|p| now - p.0 <= SEEN_GAP);
                let run = self.runs.remove(char).unwrap_or_default();
                let finished = Done { need: need(table, run.level), run, ended: unix, end_seen };
                if finished.complete() {
                    let v = self.recent.entry(char.to_string()).or_default();
                    v.push(finished.clone());
                    if v.len() > RECENT {
                        v.remove(0);
                    }
                }
                done = Some(finished);
                self.runs.insert(char.to_string(), fresh(end_seen));
            }
            _ => {
                self.runs.insert(char.to_string(), fresh(false));
            }
        }
        let r = self.runs.get_mut(char)?;
        if let Some((t, _)) = prev.filter(|p| now - p.0 <= WATCH_GAP && now >= p.0) {
            r.watched += now - t;
            if d.covered {
                r.covered += now - t;
            }
        }
        r.read += d.read;
        r.estimated += d.estimated;
        r.counted += d.counted;
        r.bar = (r.bar + d.bar).max(0.0);
        r.active += d.active.max(0.0);
        r.last = unix;
        self.seen.insert(char.to_string(), (now, lv));
        self.dirty = true;
        done
    }

    /// Forgets everything ("Alle Daten löschen").
    pub fn reset_all(&mut self) {
        self.runs.clear();
        self.recent.clear();
        self.seen.clear();
        self.dirty = true;
    }
}

/// Appends a finished level to the protocol file (with the header when the file is new; a file
/// written before its last columns came gets the new header, its old lines keep those columns
/// empty).
pub fn append_csv(path: &Path, char: &str, done: &Done) -> std::io::Result<()> {
    crate::csvlog::upgrade_header(path, CSV_HEADER);
    crate::csvlog::append(path, CSV_HEADER, &done.csv_line(char))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exptable::default_base_table;

    /// A tick of a party at level 62 hunting 3 M base EXP per hour: the lines show half of it,
    /// scaled by the bar to the whole.
    fn tick(secs: f64) -> Delta {
        let exp = 3_000_000.0 / 3600.0 * secs;
        Delta { read: exp / 2.0, estimated: 0.0, counted: exp, bar: exp, active: secs, covered: false, stretch: None, span: None }
    }

    /// The game's highest level survives saving and loading (a restart); a file written before it
    /// was noted loads all its runs, with no highest level. The 70 noted before the game raised
    /// the highest level to 80 (12.11.2026) loads as none.
    #[test]
    fn the_highest_level_is_kept_over_a_restart() {
        let dir = std::env::temp_dir().join(format!("grindwatch-levelrun-top-{}", std::process::id()));
        let path = dir.join("level-laeufe.json");
        let runs = LevelRuns { top_level: Some(80), ..Default::default() };
        runs.save(&path).unwrap();
        assert_eq!(LevelRuns::load(&path).top_level, Some(80));
        let before_the_patch = LevelRuns { top_level: Some(70), ..Default::default() };
        before_the_patch.save(&path).unwrap();
        assert_eq!(LevelRuns::load(&path).top_level, None);
        std::fs::write(&path, r#"{"runs":{"Khabib_Normagomedov":{"level":70,"since":1,"last":2,"from_start":true,"read":0.0,"estimated":0.0,"counted":0.0,"bar":0.0,"active":0.0,"watched":1.0,"covered":0.0}}}"#).unwrap();
        let old = LevelRuns::load(&path);
        assert_eq!((old.runs["Khabib_Normagomedov"].level, old.top_level), (70, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_level_seen_from_start_to_end_is_a_check() {
        let table = default_base_table();
        let need62 = need(&table, 62).unwrap() as f64;
        let mut runs = LevelRuns::default();
        let t0 = 1_800_000_000i64;
        // Watched at level 61 first: that run never began in sight.
        assert_eq!(runs.feed("Khabib", Some(61), 0.0, t0, &tick(0.0), &table), None);
        let done = runs.feed("Khabib", Some(62), 1.0, t0 + 1, &tick(1.0), &table).unwrap();
        assert!(!done.complete() && !done.checked());
        assert!(done.csv_line("Khabib").contains(";61 → 62;nein: Anfang nicht gesehen;nein;"), "{}", done.csv_line("Khabib"));
        assert!(runs.recent.is_empty());
        // Level 62 from its start: every 2 s a tick, until the table's EXP is in.
        let (mut now, mut unix, mut sum) = (1.0, t0 + 1, 0.0);
        while sum < need62 {
            now += 2.0;
            unix += 2;
            let d = tick(2.0);
            sum += d.counted;
            assert_eq!(runs.feed("Khabib", Some(62), now, unix, &d, &table), None);
        }
        let done = runs.feed("Khabib", Some(63), now + 2.0, unix + 2, &tick(0.0), &table).unwrap();
        assert!(done.complete() && done.checked(), "{done:?}");
        assert!(done.deviation().unwrap().abs() < 1e-4, "{:?}", done.deviation());
        assert!((done.run.read / done.run.counted - 0.5).abs() < 1e-9);
        assert!((done.wall() - done.run.watched).abs() <= 2.0, "{} {}", done.wall(), done.run.watched);
        let line = done.csv_line("Khabib");
        assert!(line.contains(";62 → 63;ja;ja;"), "{line}");
        assert!(line.contains(";158720100;"), "{line}");
        assert_eq!(line.split(';').count(), CSV_HEADER.split(';').count());
        assert_eq!(runs.recent["Khabib"], vec![done.clone()]);
        assert_eq!(done.summary().unwrap(), "Lv. 62 bis 63 in 52,9 h (ganz beobachtet): gezählt 100,0 % der EXP-Tabelle, Kampflog allein 50,0 %.");
        assert!((done.lines_deviation().unwrap() + 0.5).abs() < 1e-4);
        // The next level runs from the level-up on.
        assert!(runs.runs["Khabib"].from_start && runs.runs["Khabib"].level == 63);
    }

    #[test]
    fn gaps_and_restarts_are_not_watched() {
        let table = default_base_table();
        let need62 = need(&table, 62).unwrap() as f64;
        let mut runs = LevelRuns::default();
        let t0 = 1_800_000_000i64;
        runs.feed("Sinx", Some(61), 0.0, t0, &tick(0.0), &table);
        runs.feed("Sinx", Some(62), 1.0, t0 + 1, &tick(0.0), &table);
        // An hour watched, the end of the fill covered half of it.
        for k in 1..=1800 {
            let d = Delta { covered: k > 900, ..tick(2.0) };
            runs.feed("Sinx", Some(62), 1.0 + 2.0 * k as f64, t0 + 1 + 2 * k, &d, &table);
        }
        assert!((runs.runs["Sinx"].covered - 1800.0).abs() < 1e-6);
        // The tracker is restarted 3 hours later: the run goes on from the file, the 3 hours are
        // not watched.
        let dir = std::env::temp_dir().join(format!("grindwatch_levelruns_{}", std::process::id()));
        let path = dir.join("level-laeufe.json");
        runs.save(&path).unwrap();
        let mut again = LevelRuns::load(&path);
        assert_eq!(again.runs, runs.runs);
        let (mut now, mut unix) = (0.0, t0 + 3601 + 3 * 3600);
        let mut sum = runs.runs["Sinx"].counted;
        while sum < need62 {
            now += 2.0;
            unix += 2;
            sum += 3_000_000.0 / 1800.0;
            again.feed("Sinx", Some(62), now, unix, &tick(2.0), &table);
        }
        let done = again.feed("Sinx", Some(63), now + 2.0, unix + 2, &tick(0.0), &table).unwrap();
        assert!(done.complete() && !done.checked(), "{done:?}");
        assert!((done.unwatched() - 3.0 * 3600.0).abs() < 10.0, "{}", done.unwatched());
        assert!(done.deviation().unwrap().abs() < 0.001, "{:?}", done.deviation());
        assert!(done.summary().unwrap().contains("(3,0 h davon nicht beobachtet)"), "{:?}", done.summary());
        // Minimized for 10 minutes over the next level-up: its moment is not known.
        let (now, unix) = (now + 2.0, unix + 2);
        again.feed("Sinx", Some(63), now + 2.0, unix + 2, &tick(2.0), &table);
        let late = again.feed("Sinx", Some(64), now + 602.0, unix + 602, &tick(2.0), &table).unwrap();
        assert!(!late.end_seen && !late.complete());
        assert!(late.csv_line("Sinx").contains("nein: Level-Up in einer Lücke"));
        assert!(!again.runs["Sinx"].from_start, "der neue Level begann irgendwann in der Lücke");
        assert_eq!(again.recent["Sinx"], vec![done], "das letzte ganz gesehene Level bleibt");
        // A level-up while the tracker did not run gives no line; nor does a misread level.
        let mut fresh = LevelRuns::load(&path);
        assert_eq!(fresh.feed("Sinx", Some(63), 0.0, unix + 9999, &tick(2.0), &table), None);
        assert!(!fresh.runs["Sinx"].from_start);
        assert_eq!(fresh.feed("Sinx", Some(65), 2.0, unix + 10001, &tick(2.0), &table), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_file_gets_its_header_once() {
        let table = default_base_table();
        let dir = std::env::temp_dir().join(format!("grindwatch_levelup_csv_{}", std::process::id()));
        let path = dir.join("levelup-protokoll.csv");
        let _ = std::fs::remove_dir_all(&dir);
        let mut runs = LevelRuns::default();
        runs.feed("A", Some(70), 0.0, 1_800_000_000, &tick(0.0), &table);
        let d = runs.feed("A", Some(71), 1.0, 1_800_000_001, &tick(1.0), &table).unwrap();
        append_csv(&path, "A;B", &d).unwrap();
        append_csv(&path, "A;B", &d).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("Datum;Uhrzeit").count(), 1);
        assert_eq!(text.lines().count(), 3);
        assert!(text.lines().nth(1).unwrap().contains(";A,B;70 → 71;"));
        // A file with the header of 1.3.34 gets the new one, its lines stay.
        let old = CSV_HEADER.replace(";Kampflog Abweichung (%)", "");
        std::fs::write(&path, format!("{old}alt\r\n")).unwrap();
        append_csv(&path, "A", &d).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(&format!("\u{feff}{CSV_HEADER}")) && text.lines().nth(1) == Some("alt") && text.lines().count() == 3, "{text}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
