//! The EXP table checked against the battle log, and learnt where it has no entry.
//!
//! A level is a fixed amount of base EXP, and the bar shows the share of it gained. The base EXP
//! of the battle log's lines over the share the bar gained meanwhile is that amount, as far as
//! the lines show every kill: a small battle log in a party misses some and shows less, none
//! shows more. So per level and character the tracker adds up stretches of at least
//! `STRETCH_PX` pixels, each from one moment the bar steps to its next pixel to another (then
//! the share is exact), read without a break and without estimated lines in them (those are
//! bounded by the table itself). The battle log counts on while the bar's end is covered, so a
//! cover is no break as long as the bar shows the same pixel after it (since 22.10.2026; before,
//! any cover longer than `GAP` was one). The most any character's lines show per level is the level's
//! EXP as the battle log knows it:
//! - more than `TOL` above the table: the table contradicts what the game gave;
//! - within `TOL`: the table is confirmed;
//! - below: not confirmed (lines missing, or the table too large);
//! - a level the table lacks (above 109 since 1.3.217, below 50 before) gets the amount measured, once one character's lines
//!   covered `LEARN_FRAC` of it.
//!
//! Kept in `exp-tabelle-gelernt.json`. Not to be confused with the bar's factor for EXP/h
//! (`expratio`): that one takes the table as given and sizes the lines by it.
//!
//! Besides, such a reading goes to the market server in spans (`Span`, `mapshare::Stretch`, with
//! the map values): level, pixels from and to, the lines' base EXP in between. Each begins and
//! ends where the bar stepped, as the stretches do, so spans read one after another add up to the
//! stretch they make, and where one begins after a break, it is off by at most one kill at either
//! end, as likely too much as too little. A span ends at the first step `SHARE_SECS` after it
//! began, however few pixels that is: the Basic Information window draws a level in 110 pixels,
//! and at level 67 one of them is some 3.6 M EXP, about 36 minutes of hunting at 6 M EXP/h
//! (OnlyAutoHunt, 22.10.2026), yet a single one is some 1,200 kills, so off by 0.2 % at most.
//! In 1.3.236 a span needed 10 pixels, six hours of such a bar without a break, and none came.
//! The server adds them up per character and level over all trackers (`tools/exptabelle.py`).
//! They were meant to measure a new EXP table (22.10.2026), but the game's table had not changed:
//! held against it, they show how well the trackers read bar, level and battle log. A battle log
//! missing lines shows less; more than the table only a level shown wrong (checked 23.10.2026:
//! one install's characters measured three levels 1.2 times too large, each after a level-up
//! shown late, the rest of 24 level-ups and 1,654 spans as expected).

use crate::exptable::{need, ExpTable};
use crate::trf;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Pixels of the bar a stretch spans at least (the strip has 421 per level).
pub const STRETCH_PX: u32 = 40;
/// Longest time between two looks at the character within a stretch, and between two looks at
/// its bar across which the bar may step.
pub const GAP: f64 = 30.0;
/// Share of a level a character's lines must cover to count for it, and to teach a level the
/// table lacks.
pub const MIN_FRAC: f64 = 0.1;
pub const LEARN_FRAC: f64 = 0.2;
/// How far the measured amount may lie from the table and still confirm it.
pub const TOL: f64 = 0.03;
/// Seconds a span for the market server lasts at least (it ends at the next step of the bar).
pub const SHARE_SECS: f64 = 300.0;

/// The lines' base EXP and the share of the level the bar gained meanwhile, over the stretches
/// of one character at one level.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Obs {
    pub lines: f64,
    pub frac: f64,
    pub stretches: u32,
    /// Unix seconds of the newest stretch.
    pub last: i64,
}

impl Obs {
    /// The level's base EXP as these lines show it.
    pub fn need(&self) -> f64 {
        self.lines / self.frac
    }
}

/// What the battle log says about a level's entry in the table.
#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    /// Within `TOL`: the character whose lines showed it, the deviation, the share of a level seen.
    Confirmed { char: String, dev: f64, frac: f64 },
    /// The lines show more than the table holds.
    Contradicted { char: String, measured: f64, dev: f64, frac: f64 },
    /// The lines show less: they miss kills, or the table is too large.
    Unconfirmed { char: String, dev: f64, frac: f64 },
    /// Not in the table: learnt from the lines.
    Learned { char: String, need: f64, frac: f64 },
}

/// A number for the tooltip, with the decimal mark of the player's language.
fn de(v: f64, digits: usize) -> String {
    crate::i18n::decimal(&format!("{:.*}", digits, v))
}

fn mio(v: f64) -> String {
    format!("{} M", de(v / 1e6, 1))
}

impl Check {
    /// One line for the "Level-Up in" tooltip.
    pub fn text(&self, level: u32) -> String {
        match self {
            Check::Confirmed { char, dev, frac } => trf!(
                "EXP-Tabelle Lv. {}: vom Kampflog bestätigt ({} %, {}, {} Level beobachtet).",
                level,
                de(dev * 100.0, 1).replacen('-', "−", 1),
                char,
                de(*frac, 2)
            ),
            Check::Contradicted { char, measured, dev, frac } => trf!(
                "EXP-Tabelle Lv. {} passt nicht zum Kampflog: {}s Zeilen zeigen {} pro Level, {} % mehr als die Tabelle ({} Level beobachtet).",
                level,
                char,
                mio(*measured),
                de(dev * 100.0, 1),
                de(*frac, 2)
            ),
            Check::Unconfirmed { char, dev, frac } => trf!(
                "EXP-Tabelle Lv. {} nicht bestätigt: der vollständigste Kampflog ({}) zeigt {} % weniger; ihm fehlen Zeilen, oder die Tabelle ist zu groß ({} Level beobachtet).",
                level,
                char,
                de(-dev * 100.0, 1),
                de(*frac, 2)
            ),
            Check::Learned { char, need, frac } => trf!(
                "Lv. {} steht nicht in der EXP-Tabelle: {} pro Level, gelernt aus dem Kampflog von {} ({} Level beobachtet).",
                level,
                mio(*need),
                char,
                de(*frac, 2)
            ),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct NeedBook {
    /// Level -> character -> what its lines showed.
    pub levels: BTreeMap<u32, BTreeMap<String, Obs>>,
    #[serde(skip)]
    pub dirty: bool,
}

impl NeedBook {
    pub fn load(path: &Path) -> Self {
        crate::config::load_json_or_keep(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::config::save_json(path, self)
    }

    /// A stretch of `char` at `level`: line EXP and the share of the level gained.
    pub fn add(&mut self, level: u32, char: &str, lines: f64, frac: f64, unix: i64) {
        if char.is_empty() || !(lines > 0.0 && frac > 0.0 && frac <= 1.0) {
            return;
        }
        let o = self.levels.entry(level).or_default().entry(char.to_string()).or_default();
        o.lines += lines;
        o.frac += frac;
        o.stretches += 1;
        o.last = o.last.max(unix);
        self.dirty = true;
    }

    /// The most any character's lines show per level, among those that covered `min_frac` of
    /// it: that character and its observations.
    pub fn measured(&self, level: u32, min_frac: f64) -> Option<(String, Obs)> {
        self.levels.get(&level)?.iter().filter(|(_, o)| o.frac >= min_frac).max_by(|a, b| a.1.need().total_cmp(&b.1.need())).map(|(c, o)| (c.clone(), *o))
    }

    /// What the battle log says about the level's entry in `table`.
    pub fn check(&self, level: u32, table: &ExpTable) -> Option<Check> {
        match need(table, level) {
            Some(t) => {
                let (char, o) = self.measured(level, MIN_FRAC)?;
                let dev = o.need() / t as f64 - 1.0;
                Some(if dev > TOL {
                    Check::Contradicted { char, measured: o.need(), dev, frac: o.frac }
                } else if dev >= -TOL {
                    Check::Confirmed { char, dev, frac: o.frac }
                } else {
                    Check::Unconfirmed { char, dev, frac: o.frac }
                })
            }
            None => self.measured(level, LEARN_FRAC).map(|(char, o)| Check::Learned { char, need: o.need(), frac: o.frac }),
        }
    }

    /// `table` with the levels it lacks as learnt.
    pub fn complete(&self, table: &ExpTable) -> ExpTable {
        let mut t = table.clone();
        for &level in self.levels.keys() {
            if need(table, level).is_none() {
                if let Some((_, o)) = self.measured(level, LEARN_FRAC) {
                    t.insert(level, o.need().round() as u64);
                }
            }
        }
        t
    }

    pub fn reset_all(&mut self) {
        self.levels.clear();
        self.dirty = true;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    t: f64,
    level: u32,
    px: u32,
    len: u32,
    lines: f64,
    est: f64,
}

/// A piece of a reading for the market server (see the module): at `level`, the bar stepped from
/// `from_px` (at `from_t`) to `to_px` (at `to_t`) of `len` pixels, and the battle log's lines in
/// between gave `lines` base EXP. Times in the engine's seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub level: u32,
    pub len: u32,
    pub from_px: u32,
    pub to_px: u32,
    pub lines: f64,
    pub from_t: f64,
    pub to_t: f64,
}

/// Follows one character's bar and battle log for stretches (see the module).
#[derive(Clone, Debug, Default)]
pub struct Probe {
    start: Option<Mark>,
    last: Option<Mark>,
    /// Where the span for the market server begins.
    share: Option<Mark>,
    /// The time of the last look, with the bar seen or not.
    looked: Option<f64>,
    /// The bar started over (`look`): the level shown before and the fill it had then.
    wrap: Option<(u32, u32)>,
    /// The span the last look finished, until taken.
    pub span: Option<Span>,
}

impl Probe {
    /// A look at the character at `t`: its level, the fill in whole pixels of `len` (`None`
    /// while its end is covered or the strip was not read), the base EXP of the lines read and
    /// estimated so far. Returns a finished stretch: (level, line EXP, share of the level); a
    /// finished span waits in `span`.
    pub fn look(&mut self, t: f64, level: u32, fill: Option<(u32, u32)>, lines: f64, est: f64) -> Option<(u32, f64, f64)> {
        self.span = None;
        let looked = self.looked.replace(t);
        let (px, len) = fill?;
        let m = Mark { t, level, px, len, lines, est };
        let same = |a: &Mark| a.level == level && a.len == len && px >= a.px && lines >= a.lines && est >= a.est;
        let prev = self.last.replace(m);
        // The bar started over (more than half of it gone at once is a level-up; a death takes
        // some tenth): nothing counts while the level shown is not above the one before, else the
        // new level's lines go to the one below, 1.2 times its EXP. The level shown follows a
        // level-up late at times, and for a tick the bar's own level-up shows before it does
        // (22./23.10.2026: one install's characters up to 2 h 20 one level too low). Back at
        // its old fill, the start over was a misread.
        if let Some(p) = prev.filter(|p| p.len == len && px + len / 2 < p.px) {
            self.wrap = Some((p.level, p.px));
        }
        if self.wrap.is_some_and(|(before, top)| level <= before && px < top) {
            self.start = None;
            self.share = None;
            return None;
        }
        // Not followed without a break since the last look at the bar (no look for a while,
        // another level, a restart of the count, a step while the bar was covered, so it is not
        // known when): start over at the next step.
        let Some(prev) = prev.filter(|p| same(p) && looked.is_some_and(|l| t - l <= GAP) && (t - p.t <= GAP || p.px == px)) else {
            self.start = None;
            self.share = None;
            return None;
        };
        if px == prev.px {
            return None;
        }
        // The bar just stepped to `px`. A span with an estimated line in it begins anew here.
        match self.share.filter(same) {
            Some(s) if est != s.est => self.share = Some(m),
            Some(s) if t - s.t >= SHARE_SECS => {
                self.share = Some(m);
                if lines > s.lines {
                    self.span = Some(Span { level, len, from_px: s.px, to_px: px, lines: lines - s.lines, from_t: s.t, to_t: t });
                }
            }
            Some(_) => {}
            None => self.share = Some(m),
        }
        match self.start.filter(same) {
            Some(s) if px - s.px >= STRETCH_PX => {
                self.start = Some(m);
                (est == s.est && lines > s.lines).then(|| (level, lines - s.lines, (px - s.px) as f64 / len as f64))
            }
            Some(_) => None,
            None => {
                self.start = Some(m);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exptable::default_base_table;

    /// A character at `level` for `secs`, a look every 0.75 s: kills of `per_kill` base EXP every
    /// `every` seconds, of which its battle log shows `seen`; the fill drawn in whole pixels of
    /// 421 (rounded up with `ceil`). `need`: the level's real EXP.
    fn hunt(p: &mut Probe, book: &mut NeedBook, char: &str, level: u32, need: f64, per_kill: f64, every: f64, seen: f64, secs: f64, ceil: bool) {
        let (mut t, mut exp, mut lines, mut next, mut shown) = (0.0, 0.1 * need, 0.0, every, 0.0);
        while t < secs {
            t += 0.75;
            while t >= next {
                next += every;
                exp += per_kill;
                shown += seen;
                if shown >= 1.0 {
                    shown -= 1.0;
                    lines += per_kill;
                }
            }
            let f = exp / need * 421.0;
            let px = if ceil { f.ceil() } else { f.floor() } as u32;
            if let Some((lv, l, fr)) = p.look(t, level, Some((px.min(421), 421)), lines, 0.0) {
                book.add(lv, char, l, fr, t as i64);
            }
        }
    }

    #[test]
    fn complete_lines_confirm_the_table_and_missing_ones_do_not() {
        let table = default_base_table();
        let n62 = need(&table, 62).unwrap() as f64;
        let mut book = NeedBook::default();
        // OnlySage alone: a kill every 6 s, every line read; a day at 3 M EXP/h is nearly half
        // of level 62.
        hunt(&mut Probe::default(), &mut book, "OnlySage", 62, n62, 5000.0, 6.0, 1.0, 24.0 * 3600.0, false);
        // Fiese_Hexe in the party: her battle log shows about half the kills.
        hunt(&mut Probe::default(), &mut book, "Fiese_Hexe", 62, n62, 6000.0, 1.9, 0.52, 6.0 * 3600.0, true);
        let sage = book.levels[&62]["OnlySage"];
        assert!(sage.frac >= 0.1 && sage.stretches >= 4, "{sage:?}");
        assert!((sage.need() / n62 - 1.0).abs() < 0.005, "{}", sage.need() / n62);
        assert!((book.levels[&62]["Fiese_Hexe"].need() / n62 - 0.52).abs() < 0.02);
        match book.check(62, &table).unwrap() {
            Check::Confirmed { char, dev, .. } => assert!(char == "OnlySage" && dev.abs() < 0.005),
            c => panic!("{c:?}"),
        }
        let text = book.check(62, &table).unwrap().text(62);
        assert!(text.starts_with("EXP-Tabelle Lv. 62: vom Kampflog bestätigt (") && text.contains(" %, OnlySage, 0,"), "{text}");
        // Only the party's log: not confirmed, and not called a contradiction.
        let mut party = NeedBook::default();
        party.levels.insert(62, [("Fiese_Hexe".to_string(), book.levels[&62]["Fiese_Hexe"])].into());
        assert!(matches!(party.check(62, &table), Some(Check::Unconfirmed { .. })));
        // A table entry 5 % too small: the complete log shows more than it holds.
        let mut small = table.clone();
        small.insert(62, (n62 / 1.05) as u64);
        match book.check(62, &small).unwrap() {
            Check::Contradicted { char, dev, .. } => assert!(char == "OnlySage" && (dev - 0.05).abs() < 0.01, "{dev}"),
            c => panic!("{c:?}"),
        }
        assert!(book.check(63, &table).is_none());
    }

    #[test]
    fn a_level_the_table_lacks_is_learnt() {
        // Level 48, taken out of the table here (until 1.3.217 the table began at 50); its real
        // EXP here 11.4 M. OnlySage at 3,600 EXP a kill every 5 s with every line read.
        let mut table = default_base_table();
        table.remove(&48);
        let real = 11_400_000.0;
        let mut book = NeedBook::default();
        let mut p = Probe::default();
        hunt(&mut p, &mut book, "OnlySage", 48, real, 3600.0, 5.0, 1.0, 1800.0, false);
        assert!(book.check(48, &table).is_none(), "zu wenig vom Level gesehen");
        assert_eq!(book.complete(&table).get(&48), None);
        hunt(&mut p, &mut book, "OnlySage", 48, real, 3600.0, 5.0, 1.0, 2.0 * 3600.0, false);
        let learnt = book.complete(&table);
        let n = *learnt.get(&48).unwrap() as f64;
        assert!((n / real - 1.0).abs() < 0.005, "{n}");
        assert_eq!(learnt.get(&62), table.get(&62), "Tabelleneinträge bleiben");
        assert!(book.check(48, &table).unwrap().text(48).starts_with("Lv. 48 steht nicht in der EXP-Tabelle: 11,4 M pro Level, gelernt aus dem Kampflog von OnlySage"));
        // Kept across a restart.
        let dir = std::env::temp_dir().join(format!("grindwatch_needbook_{}", std::process::id()));
        let path = dir.join("exp-tabelle-gelernt.json");
        book.save(&path).unwrap();
        assert_eq!(NeedBook::load(&path).levels, book.levels);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn breaks_and_estimates_end_a_stretch() {
        let mut p = Probe::default();
        // Steps at 100 (start) and 140 px: a stretch of 40 px.
        assert_eq!(p.look(0.0, 60, Some((99, 421)), 0.0, 0.0), None);
        assert_eq!(p.look(1.0, 60, Some((100, 421)), 1000.0, 0.0), None);
        let mut t = 1.0;
        for px in 101..=139 {
            t += 10.0;
            assert_eq!(p.look(t, 60, Some((px, 421)), 1000.0 + (px - 100) as f64 * 500.0, 0.0), None);
        }
        let got = p.look(t + 10.0, 60, Some((140, 421)), 21_000.0, 0.0).unwrap();
        assert_eq!(got, (60, 20_000.0, 40.0 / 421.0));
        // The fill under the chat window for a minute: the next stretch starts over.
        assert_eq!(p.look(t + 20.0, 60, None, 21_500.0, 0.0), None);
        assert_eq!(p.look(t + 90.0, 60, Some((142, 421)), 22_000.0, 0.0), None);
        assert_eq!(p.look(t + 91.0, 60, Some((143, 421)), 22_500.0, 0.0), None, "erster Schritt nach der Lücke: Anfang");
        let mut t2 = t + 91.0;
        for px in 144..183 {
            t2 += 10.0;
            assert_eq!(p.look(t2, 60, Some((px, 421)), 22_500.0 + (px - 143) as f64 * 500.0, 0.0), None);
        }
        assert!(p.look(t2 + 10.0, 60, Some((183, 421)), 42_500.0, 0.0).is_some());
        // A stretch with an estimated line in it gives nothing.
        let mut t3 = t2 + 10.0;
        for px in 184..223 {
            t3 += 10.0;
            assert_eq!(p.look(t3, 60, Some((px, 421)), 42_500.0 + (px - 183) as f64 * 500.0, if px > 200 { 500.0 } else { 0.0 }), None);
        }
        assert_eq!(p.look(t3 + 10.0, 60, Some((223, 421)), 62_500.0, 500.0), None);
    }

    /// The spans for the market server: one after another they join, and over three hours with
    /// the bar's end covered for two minutes every hour (each cover a break) their sum gives the
    /// level's EXP, whether the game draws the fill rounded down or up.
    #[test]
    fn spans_add_up_to_the_level_across_breaks() {
        let need: f64 = 44_296_000.0;
        for ceil in [false, true] {
            let mut p = Probe::default();
            let (mut t, mut exp, mut lines, mut next) = (0.0, 0.05 * need, 0.0, 4.0);
            let (mut sum_lines, mut sum_px, mut spans, mut joined) = (0.0, 0, 0, 0);
            let mut last_end = None;
            while t < 3.0 * 3600.0 {
                t += 0.75;
                while t >= next {
                    next += 4.0;
                    let kill = 9000.0 + (next % 7.0) * 1000.0;
                    exp += kill;
                    lines += kill;
                }
                let covered = t % 3600.0 > 1800.0 && t % 3600.0 < 1920.0;
                let f = exp / need * 421.0;
                let px = (if ceil { f.ceil() } else { f.floor() } as u32).min(421);
                p.look(t, 55, (!covered).then_some((px, 421)), lines, 0.0);
                if let Some(s) = p.span {
                    assert!(s.level == 55 && s.len == 421 && s.to_px > s.from_px && s.to_t - s.from_t >= SHARE_SECS, "{s:?}");
                    if last_end == Some((s.from_px, s.from_t)) {
                        joined += 1;
                    }
                    last_end = Some((s.to_px, s.to_t));
                    (sum_lines, sum_px, spans) = (sum_lines + s.lines, sum_px + s.to_px - s.from_px, spans + 1);
                }
            }
            let measured = sum_lines / (sum_px as f64 / 421.0);
            assert!(spans > 20 && joined + 4 >= spans, "{spans} {joined}");
            assert!((measured / need - 1.0).abs() < 0.003, "{measured} ceil={ceil}");
        }
    }

    /// The Basic Information window's bar: 110 pixels a level. OnlyAutoHunt at 67 (here 394.9 M EXP
    /// a level) with 2,900 EXP a kill every 1.7 s, about 6.1 M EXP an hour: a pixel every 36
    /// minutes. Over five hours with the window covered for a minute every 50 minutes, every step
    /// after the first gives a span (a cover without a step in it is no break; until it was, two
    /// of the seven came), and they come to the level's EXP within 0.5 %.
    #[test]
    fn the_small_bar_of_the_basic_window_gives_spans_too() {
        let need: f64 = 394_946_100.0;
        let mut p = Probe::default();
        let (mut t, mut exp, mut lines, mut next) = (0.0, 0.4 * need, 0.0, 1.7);
        let (mut sum_lines, mut sum_px, mut spans) = (0.0, 0, 0);
        while t < 5.0 * 3600.0 {
            t += 0.75;
            while t >= next {
                next += 1.7;
                exp += 2900.0;
                lines += 2900.0;
            }
            let covered = t % 3000.0 > 2900.0 && t % 3000.0 < 2960.0;
            let px = (exp / need * 110.0).floor() as u32;
            p.look(t, 67, (!covered).then_some((px, 110)), lines, 0.0);
            if let Some(s) = p.span {
                assert!(s.len == 110 && s.to_t - s.from_t >= SHARE_SECS, "{s:?}");
                (sum_lines, sum_px, spans) = (sum_lines + s.lines, sum_px + s.to_px - s.from_px, spans + 1);
            }
        }
        let measured = sum_lines / (sum_px as f64 / 110.0);
        assert!(spans >= 7, "{spans}");
        assert!((measured / need - 1.0).abs() < 0.005, "{measured} aus {spans} Strecken");
    }

    #[test]
    fn a_span_with_an_estimated_line_begins_anew() {
        // Looks every 10 s up to `until`, the bar at `px`: the spans they finished.
        fn hold(p: &mut Probe, t: &mut f64, until: f64, level: u32, px: u32, lines: f64, est: f64) -> Vec<Span> {
            let mut got = Vec::new();
            while *t < until {
                *t += 10.0;
                p.look(*t, level, Some((px, 421)), lines, est);
                got.extend(p.span);
            }
            got
        }
        let (mut p, mut t) = (Probe::default(), 0.0);
        hold(&mut p, &mut t, 10.0, 60, 99, 0.0, 0.0);
        hold(&mut p, &mut t, 120.0, 60, 100, 1000.0, 0.0);
        // An estimated line on the way to 105: the span begins there.
        assert_eq!(hold(&mut p, &mut t, 400.0, 60, 105, 3500.0, 500.0), vec![]);
        assert_eq!(hold(&mut p, &mut t, 430.0, 60, 114, 8000.0, 500.0), vec![], "erst 280 s seit dem Neubeginn");
        assert_eq!(hold(&mut p, &mut t, 440.0, 60, 115, 8500.0, 500.0), vec![Span { level: 60, len: 421, from_px: 105, to_px: 115, lines: 5000.0, from_t: 130.0, to_t: 440.0 }]);
        assert_eq!(hold(&mut p, &mut t, 800.0, 60, 115, 8600.0, 500.0), vec![], "ohne Schritt keine");
        // Another level: nothing across it.
        hold(&mut p, &mut t, 900.0, 61, 2, 9000.0, 500.0);
        assert_eq!(hold(&mut p, &mut t, 1300.0, 61, 11, 19_000.0, 500.0), vec![]);
    }

    /// A level-up shown late (one install's characters on 22./23.10.2026: up to 2 h 20 at the
    /// level before, and for one tick the bar's own level-up before that): the bar starts over at
    /// the old level, and nothing counts until the level shown is the new one. A death's tenth
    /// of the bar is no start over, and a fill misread as nearly empty for a moment ends nothing.
    #[test]
    fn a_level_up_shown_late_measures_nothing_for_the_level_before() {
        struct Game {
            p: Probe,
            t: f64,
            lines: f64,
            level: u32,
            exp: f64,
            up_at: f64,
            spans: Vec<Span>,
        }
        impl Game {
            fn need(&self, level: u32) -> f64 {
                need(&default_base_table(), level).unwrap() as f64
            }

            /// Ten seconds and a kill of 20,000 base EXP, its line read, and a look: the level
            /// shown the one before for 50 minutes after a level-up but at the look of it; the
            /// fill as drawn, or `read`.
            fn look(&mut self, read: Option<u32>) {
                self.t += 10.0;
                self.lines += 20_000.0;
                self.exp += 20_000.0;
                if self.exp >= self.need(self.level) {
                    self.exp -= self.need(self.level);
                    self.level += 1;
                    self.up_at = self.t;
                }
                let shown = if self.t > self.up_at && self.t - self.up_at < 3000.0 { self.level - 1 } else { self.level };
                let px = read.unwrap_or((self.exp / self.need(self.level) * 421.0) as u32);
                self.p.look(self.t, shown, Some((px, 421)), self.lines, 0.0);
                self.spans.extend(self.p.span);
            }

            /// The level's EXP as its spans show it.
            fn measured(&self, level: u32) -> f64 {
                let s = self.spans.iter().filter(|s| s.level == level);
                let (lines, px) = s.fold((0.0, 0), |(l, px), s| (l + s.lines, px + s.to_px - s.from_px));
                lines / (px as f64 / 421.0)
            }
        }
        let mut g = Game { p: Probe::default(), t: 0.0, lines: 0.0, level: 56, exp: 0.0, up_at: f64::NEG_INFINITY, spans: Vec::new() };
        g.exp = 0.7 * g.need(56);
        for _ in 0..100 {
            g.look(None);
        }
        // The fill misread as 1 px for a look: spans go on after it.
        g.look(Some(1));
        let n = g.spans.len();
        for _ in 0..200 {
            g.look(None);
        }
        assert!(g.spans.len() > n, "nach der Fehllesung weiter");
        while g.level == 56 {
            g.look(None);
        }
        // Two hours at 57, the first 50 minutes shown as 56.
        let up = g.up_at;
        while g.t < up + 7200.0 {
            g.look(None);
        }
        assert!(g.spans.iter().all(|s| s.level == 57 || s.to_t < up), "{:?}", g.spans.iter().find(|s| s.level == 56 && s.to_t >= up));
        for l in [56, 57] {
            let m = g.measured(l) / g.need(l) - 1.0;
            assert!(m.abs() < 0.01, "Lv {l}: {m:+.4}");
        }
        assert!(g.spans.iter().filter(|s| s.level == 57).count() >= 10);
        // A death (a tenth of the bar): spans go on after it.
        g.exp -= 0.1 * g.need(57);
        let n = g.spans.len();
        for _ in 0..200 {
            g.look(None);
        }
        assert!(g.spans.len() > n, "nach dem Tod weiter");
    }
}
