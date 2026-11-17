use crate::bar::{BarEvent, BarTracker};
use crate::exptable::{need, ExpTable};
use crate::hunt::{HuntConfig, HuntInput, HuntMonitor};
use crate::lines::{LineTracker, UpdateOut};
use crate::parser::{fix_ocr_digits, ExpGain, ExpParser};
use crate::session::Session;
use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    NoBar,
    NoTable(u32),
    Collecting { progress: f64 },
    Confirmed { dev: f64, allowed: f64 },
    Mismatch { dev: f64, allowed: f64, level_hint: Option<u32> },
}

/// Combines the OCR readings of one chat line into its EXP gain, or `None` if it has none or the
/// readings do not support one reliably.
pub fn vote(parser: &ExpParser, readings: &[String]) -> Option<ExpGain> {
    // One reading that looks like player chat vetoes the line, unless most readings are battle log.
    let chat = readings.iter().any(|r| parser.is_ignored(r));
    if chat && readings.iter().filter(|r| parser.is_battle_log(r)).count() * 2 <= readings.len() {
        return None;
    }
    let parsed: Vec<Option<ExpGain>> = readings.iter().map(|r| parser.parse(r)).collect();
    let some: Vec<ExpGain> = parsed.iter().flatten().copied().collect();
    if some.is_empty() || some.len() * 3 < parsed.len() {
        return None;
    }
    // Digits of the readings the parser rejected (e.g. stray text around the line) still back the
    // value they show, so they can outvote a misread number.
    let unparsed: Vec<String> = readings
        .iter()
        .zip(&parsed)
        .filter(|(_, p)| p.is_none())
        .map(|(r, _)| fix_ocr_digits(r).chars().filter(char::is_ascii_digit).collect())
        .collect();
    let plurality = |vals: Vec<u64>| -> u64 {
        let support = |v: u64| vals.iter().filter(|x| **x == v).count() + unparsed.iter().filter(|d| **d == v.to_string()).count();
        let mut best: Option<(u64, usize)> = None;
        for v in &vals {
            let c = support(*v);
            if best.map_or(true, |(_, bc)| c > bc) {
                best = Some((*v, c));
            }
        }
        best.map_or(0, |b| b.0)
    };
    // A field only counts when most readings report it: one reading that mistakes a job line for a
    // base line (or picks up a neighbour's value) must not add a second gain.
    let majority = |vals: Vec<u64>| if vals.len() * 2 > some.len() { plurality(vals) } else { 0 };
    let base = majority(some.iter().map(|g| g.base).filter(|v| *v > 0).collect());
    let job = majority(some.iter().map(|g| g.job).filter(|v| *v > 0).collect());
    if base + job == 0 {
        None
    } else {
        Some(ExpGain { base, job })
    }
}

pub struct TickInput<'a> {
    pub now: f64,
    pub ocr_lines: Option<&'a [String]>,
    pub bar: Option<(f64, u32)>,
}

#[derive(Default)]
pub struct CharRuntime {
    pub lines: LineTracker,
    pub session: Session,
    pub bar: BarTracker,
    pub last_ocr: Vec<(String, Option<ExpGain>)>,
    pub recent: VecDeque<(String, ExpGain)>,
    pub last_fraction: Option<f64>,
    pub last_error: Option<String>,
    pub last_bar_event: Option<BarEvent>,
    /// When the bar last fell (two readings agreeing), not yet taken by the caller: with dead HP
    /// read around it, the death penalty (see `notify::CharWatch::exp_drop`).
    pub bar_drop: Option<f64>,
    pub last_finalized: Vec<(Vec<String>, Option<ExpGain>)>,
    /// Of these, the base EXP messages: when each was first read, and its base EXP.
    pub last_exp: Vec<(f64, u64)>,
    /// Of these, on the highest base level (`max_level`), the job EXP messages that come alone:
    /// when each was first read, and its job EXP. The game prints no base EXP there, so each is a
    /// monster killed (until the job level is full too). Below it, every kill's job line follows
    /// its base line and is not one more.
    pub last_job: Vec<(f64, u64)>,
    /// Base EXP lines estimated in the last read (kills the window could only show as a repeat,
    /// see `chatwins`): when the monster's HP bar was counted, and the base EXP.
    pub last_estimated: Vec<(f64, u64)>,
    pub hunt: HuntMonitor,
    pub bar_epoch: (f64, f64),
    /// The character window shows the highest base level (no bar, no EXP any more): the game is
    /// read all the same, and no EXP is missed (see `basicinfo::base_bar_left_out`).
    pub max_level: bool,
}

impl CharRuntime {
    pub fn tick(&mut self, inp: TickInput, parser: &ExpParser, table: &ExpTable, idle_secs: f64, level: &mut u32) {
        self.tick_with(inp, parser, table, idle_secs, level, &HuntConfig::default());
    }

    pub fn tick_with(
        &mut self,
        inp: TickInput,
        parser: &ExpParser,
        table: &ExpTable,
        idle_secs: f64,
        level: &mut u32,
        hunt_cfg: &HuntConfig,
    ) {
        let read = inp.ocr_lines.map(|lines| (lines, self.lines.update(lines, inp.now)));
        self.tick_chat(inp.now, read, inp.bar, parser, table, idle_secs, level, hunt_cfg);
    }

    /// Like `tick_with`, for a chat read whose lines a line tracker of its own (one per chat
    /// window, see `chatwins`) has already followed: the OCR lines and what the tracker made of
    /// them.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_chat(
        &mut self,
        now: f64,
        read: Option<(&[String], UpdateOut)>,
        bar: Option<(f64, u32)>,
        parser: &ExpParser,
        table: &ExpTable,
        idle_secs: f64,
        level: &mut u32,
        hunt_cfg: &HuntConfig,
    ) {
        let inp = TickInput { now, ocr_lines: read.as_ref().map(|r| r.0), bar };
        self.session.tick(inp.now, idle_secs);
        let lines_before = self.session.lines;
        let mut fresh_exp = false;
        if let Some((lines, out)) = read {
            self.last_ocr = lines.iter().map(|l| (l.clone(), parser.parse(l))).collect();
            if out.fresh.iter().any(|l| parser.parse(l).is_some()) {
                fresh_exp = true;
                self.session.wake(inp.now);
            }
            self.last_finalized.clear();
            self.last_exp.clear();
            self.last_job.clear();
            for f in out.finalized {
                let v = vote(parser, &f.readings).filter(|g| !self.implausible(g));
                self.last_finalized.push((f.readings.clone(), v));
                if let Some(g) = v.filter(|g| g.base > 0) {
                    self.last_exp.push((f.first_seen, g.base));
                }
                if let Some(g) = v.filter(|g| self.max_level && g.base == 0 && g.job > 0) {
                    self.last_job.push((f.first_seen, g.job));
                }
                if let Some(g) = v {
                    if self.session.add(inp.now, g) {
                        self.recent.push_front((f.readings[0].clone(), g));
                        self.recent.truncate(15);
                    }
                }
            }
            // Repeats of a kill the window could not show: the same voting, counted as estimated,
            // as far as the bar has room for them.
            self.last_estimated.clear();
            let mut room = self.estimate_room(table, *level);
            // A kill the bar has no room for goes with its job EXP line.
            let mut refused = false;
            for f in out.estimated {
                let Some(g) = vote(parser, &f.readings).filter(|g| !self.implausible(g)) else { continue };
                if g.base > 0 {
                    refused = room.is_some_and(|r| g.base as f64 > r);
                }
                if refused {
                    continue;
                }
                if let Some(r) = &mut room {
                    *r -= g.base as f64;
                }
                if g.base > 0 {
                    self.last_estimated.push((f.first_seen, g.base));
                }
                if self.session.add_estimated(inp.now, g) {
                    self.recent.push_front((format!("≈ {}", f.readings[0]), g));
                    self.recent.truncate(15);
                }
            }
        }
        let mut bar_gain = false;
        if let Some((f, w)) = inp.bar {
            self.last_fraction = Some(f);
            if let Some(prev) = self.bar.settled {
                let moved = f > prev + self.bar.noise() || f < prev - 0.3;
                if moved && self.session.state != crate::session::State::Paused {
                    self.session.wake(inp.now);
                }
            }
            let credit = self.session.crediting();
            let ev = self.bar.update(f, w, credit, table, level);
            match ev {
                BarEvent::None => {}
                BarEvent::Baseline => self.bar_epoch = (self.session.base as f64, self.session.active_secs),
                BarEvent::Gain(_) | BarEvent::LevelUp | BarEvent::NoTable(_) => {
                    bar_gain = true;
                    self.session.activity(inp.now);
                }
                // A shrinking bar alone is no death: teleports, loading screens and covered bars
                // produce the same picture. With dead HP read around it, it is the death penalty.
                BarEvent::Drop(_) => self.bar_drop = Some(inp.now),
            }
            if ev != BarEvent::None {
                self.last_bar_event = Some(ev);
            }
        }
        let readable = inp.ocr_lines.map_or(false, |l| !l.is_empty()) || inp.bar.is_some() || self.max_level;
        let hi = HuntInput {
            now: inp.now,
            gained: fresh_exp || bar_gain || self.session.lines > lines_before,
            death: false,
            readable,
            active: self.session.state != crate::session::State::Paused,
            rate_recent: self.session.window_per_hour(600.0).map(|r| r.0),
            rate_avg: self.session.per_hour(self.session.base as f64),
            active_secs: self.session.active_secs,
            max_level: self.max_level,
        };
        self.hunt.update(hi, hunt_cfg);
    }

    pub fn reset(&mut self) {
        self.session.reset();
        self.bar.reset_counters();
        self.recent.clear();
        self.hunt.reset();
        self.bar_epoch = (0.0, 0.0);
    }

    pub fn implausible(&self, g: &ExpGain) -> bool {
        let ev = &self.session.events;
        if ev.len() < 5 || g.base == 0 {
            return false;
        }
        let mut b: Vec<u64> = ev.iter().rev().take(50).map(|e| e.1).filter(|v| *v > 0).collect();
        if b.len() < 5 {
            return false;
        }
        b.sort_unstable();
        let med = b[b.len() / 2];
        med >= g.base.saturating_mul(1000)
    }

    pub fn rebase_bar(&mut self) {
        self.bar.forget();
        self.bar.reset_counters();
    }

    pub fn bar_per_hour(&self) -> Option<f64> {
        if self.bar.settled.is_none() {
            return None;
        }
        let secs = self.session.active_secs - self.bar_epoch.1;
        if secs < 20.0 {
            None
        } else {
            Some(self.bar.gained / secs * 3600.0)
        }
    }

    pub fn log_base_since_bar(&self) -> f64 {
        (self.session.base as f64 - self.bar_epoch.0).max(0.0)
    }

    /// Base EXP that estimated lines may still add (`None`: no bar or no table for the level, no
    /// limit): what counted since the bar's baseline, read and estimated, stays within what the
    /// bar gained and two pixels more (one for each end of the bar's reading). Estimates stand
    /// for kills the battle log could not show, so the bar must have room for them; a window
    /// frozen on old lines (the chat scrolled up, EXP messages switched off) while other
    /// monsters die adds no more than that.
    pub fn estimate_room(&self, table: &ExpTable, level: u32) -> Option<f64> {
        self.bar.settled?;
        let px = need(table, level)? as f64 / self.bar.width.max(1) as f64;
        Some(self.bar.gained + 2.0 * px - self.log_base_since_bar())
    }

    pub fn verdict(&self, table: &ExpTable, level: u32, tolerance_pct: f64) -> Verdict {
        if let Some(l) = self.bar.missing_level {
            return Verdict::NoTable(l);
        }
        if self.bar.settled.is_none() {
            return Verdict::NoBar;
        }
        if need(table, level).is_none() {
            return Verdict::NoTable(level);
        }
        let unc = self.bar.uncertainty(table, level).max(1.0);
        let bar = self.bar.gained;
        let log = self.log_base_since_bar();
        let needed = 5.0 * unc;
        let seen = bar.max(log);
        if seen < needed {
            return Verdict::Collecting { progress: (seen / needed).clamp(0.0, 1.0) };
        }
        let allowed = (unc / bar.max(1.0)).max(tolerance_pct / 100.0);
        let dev = if bar > 0.0 { (log - bar) / bar } else { f64::INFINITY };
        if dev.abs() <= allowed {
            return Verdict::Confirmed { dev, allowed };
        }
        let level_hint = if bar > 0.0 && log > 0.0 && self.bar.levelups == 0 {
            let implied = log / (bar / need(table, level).unwrap_or(1) as f64);
            table
                .iter()
                .filter(|(l, n)| **l != level && ((**n as f64 - implied) / implied).abs() < 0.03)
                .map(|(l, _)| *l)
                .next()
        } else {
            None
        };
        Verdict::Mismatch { dev, allowed, level_hint }
    }

    pub fn eta_levelup(&self, table: &ExpTable, level: u32) -> Option<f64> {
        let f = self.last_fraction?;
        let n = need(table, level)? as f64;
        let rate = self.session.per_hour(self.session.base as f64).filter(|r| *r > 0.0)?;
        Some((1.0 - f) * n / rate * 3600.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exptable::default_base_table;
    use crate::parser::ParserConfig;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn log_and_bar_agree() {
        let table = default_base_table();
        let parser = ExpParser::new(&ParserConfig::default()).unwrap();
        let mut c = CharRuntime::default();
        let mut level = 60u32;
        let n = need(&table, 60).unwrap() as f64;
        let per_kill = 551_112u64;
        let mut chat: Vec<String> = lines(&["Welcome to Ragnarok", "Picked up Jellopy", "Server notice", "Hi"]);
        let mut frac = 0.20f64;
        let mut t = 0.0;
        for tick in 0..2000 {
            t = tick as f64 * 0.5;
            if tick % 20 == 10 {
                chat.push(format!("You gained {} Base EXP and 1,000 Job EXP", crate::util::fmt_int(per_kill).replace('.', ",")));
                chat.push(if tick % 40 == 10 { "Picked up Jellopy".into() } else { "Picked up Sticky Mucus".into() });
                frac += per_kill as f64 / n;
                if chat.len() > 8 {
                    let k = chat.len() - 8;
                    chat.drain(..k);
                }
            }
            let px = (frac * 200.0).floor() / 200.0;
            c.tick(TickInput { now: t, ocr_lines: Some(&chat), bar: Some((px, 200)) }, &parser, &table, 300.0, &mut level);
        }
        assert_eq!(c.session.lines, 100);
        assert_eq!(c.session.base, 100 * per_kill);
        assert_eq!(c.session.job, 100_000);
        let bar = c.bar.gained;
        let rel = (bar - c.session.base as f64).abs() / c.session.base as f64;
        assert!(rel < 0.02, "bar {} log {}", bar, c.session.base);
        match c.verdict(&table, level, 3.0) {
            Verdict::Confirmed { .. } => {}
            v => panic!("{:?}", v),
        }
        assert!(t > 990.0);
        let r = c.session.per_hour(c.session.base as f64).unwrap();
        assert!(r > 0.0);
    }

    #[test]
    fn missed_lines_are_flagged_by_bar() {
        let table = default_base_table();
        let parser = ExpParser::new(&ParserConfig::default()).unwrap();
        let mut c = CharRuntime::default();
        let mut level = 60u32;
        let n = need(&table, 60).unwrap() as f64;
        let mut frac = 0.05;
        let mut chat = lines(&["a first line", "b second line"]);
        for tick in 0..400 {
            if tick % 4 == 2 {
                frac += 1_000_000.0 / n;
                if tick % 8 == 2 {
                    chat.push(format!("You gained 1,000,000 Base EXP #{}", tick));
                    if chat.len() > 6 {
                        chat.remove(0);
                    }
                }
            }
            let px = (frac * 200.0).floor() / 200.0;
            c.tick(TickInput { now: tick as f64, ocr_lines: Some(&chat), bar: Some((px, 200)) }, &parser, &table, 0.0, &mut level);
        }
        match c.verdict(&table, level, 3.0) {
            Verdict::Mismatch { dev, level_hint, .. } => {
                assert!(dev < -0.4 && dev > -0.6, "{}", dev);
                assert_eq!(level_hint, None);
            }
            v => panic!("{:?}", v),
        }
    }

    #[test]
    fn wrong_level_gets_hint() {
        let table = default_base_table();
        let mut c = CharRuntime::default();
        c.bar.settled = Some(0.5);
        c.bar.width = 200;
        let n66 = need(&table, 66).unwrap() as f64;
        let n68 = need(&table, 68).unwrap() as f64;
        c.session.base = (0.2 * n68) as u64;
        c.bar.gained = 0.2 * n66;
        match c.verdict(&table, 66, 3.0) {
            Verdict::Mismatch { level_hint, .. } => assert_eq!(level_hint, Some(68)),
            v => panic!("{:?}", v),
        }
    }

    #[test]
    fn voting_prefers_majority() {
        let p = ExpParser::new(&ParserConfig::default()).unwrap();
        let r = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let g = |b, j| Some(ExpGain { base: b, job: j });
        assert_eq!(vote(&p, &r(&["You gained 48,215,300 Base EXP", "You gained 489215.300 Base EXP", "You gained 48,215,300 Base EXP"])), g(48_215_300, 0));
        assert_eq!(vote(&p, &r(&["You gained 48,215,800 Base EXP", "You gained 48,215,300 Base EXP", "You gained 48,215,300 Base EXP"])), g(48_215_300, 0));
        assert_eq!(vote(&p, &r(&["You gained 489215.300 Base EXP", "garbled", "You gained 48,215,300 Base EXP"])), g(48_215_300, 0));
        assert_eq!(vote(&p, &r(&["Picked up Jellopy", "Picked up Jellopy", "Picked up Jellopy"])), None);
        assert_eq!(vote(&p, &r(&["You gained 5 Base EXP"])), g(5, 0));
        assert_eq!(
            vote(&p, &r(&["You gained 48,215,300 Base EXP and 31,204,100 JomEXP.", "You gained 48,215,300 Base EXP and 31,204,100 gob EXP.", "You gained 48,215,300 Base EXP and 31,204,100 Job EXP."])),
            g(48_215_300, 31_204_100)
        );
        assert_eq!(vote(&p, &r(&["Sinx: need exp 1234 base", "Sinx : need exp 1234 base", "Sinx: need exp 1234 base"])), None);
    }

    #[test]
    fn voting_on_ro_zero_lines() {
        let p = ExpParser::new(&ParserConfig::default()).unwrap();
        let r = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let g = |b, j| Some(ExpGain { base: b, job: j });
        // A reading the parser rejects still backs the number it shows.
        assert_eq!(vote(&p, &r(&["'118' Job EXP received", "Y '168' Job EXP received", "'168' Job EXP received"])), g(0, 168));
        // One reading that takes a job line for a base line adds nothing.
        assert_eq!(vote(&p, &r(&["'212' Job EXP received", "212' EXP received", "'212' Job EXP received"])), g(0, 212));
        assert_eq!(vote(&p, &r(&["'212' Job EXP received", "212' EXP received"])), None);
        // A stray " :" does not make a battle-log line chat.
        assert_eq!(vote(&p, &r(&["Y '416' Job EXP received :", "'416' Job EXP received", "'416' Job EXP received"])), g(0, 416));
        assert_eq!(vote(&p, &r(&["'O74' Job EXP received", "'974' Job EXP received", "'974' Job EXP received"])), g(0, 974));
    }

    #[test]
    fn bar_rebase_mid_session_compares_from_new_baseline() {
        let table = default_base_table();
        let parser = ExpParser::new(&ParserConfig::default()).unwrap();
        let mut c = CharRuntime::default();
        let mut level = 60u32;
        let n = need(&table, 60).unwrap() as f64;
        let mut frac = 0.1;
        let mut chat = lines(&["a first line", "b second line"]);
        for tick in 0..600 {
            if tick == 300 {
                c.rebase_bar();
            }
            if tick % 6 == 3 {
                frac += 1_000_000.0 / n;
                chat.push(format!("You gained 1,000,000 Base EXP #{}", tick));
                if chat.len() > 6 {
                    chat.remove(0);
                }
            }
            let px = (frac * 200.0).floor() / 200.0;
            c.tick(TickInput { now: tick as f64, ocr_lines: Some(&chat), bar: Some((px, 200)) }, &parser, &table, 0.0, &mut level);
        }
        assert!(c.session.base >= 99_000_000);
        match c.verdict(&table, level, 3.0) {
            Verdict::Confirmed { dev, .. } => assert!(dev.abs() < 0.08, "{}", dev),
            v => panic!("{:?} log_since {} bar {}", v, c.log_base_since_bar(), c.bar.gained),
        }
        let r_log = c.session.per_hour(c.session.base as f64).unwrap();
        let r_bar = c.bar_per_hour().unwrap();
        assert!((r_log - r_bar).abs() / r_log < 0.08, "{} {}", r_log, r_bar);
        assert_eq!(c.hunt.status(&HuntConfig::default()), crate::hunt::HuntStatus::Ok);
    }

    #[test]
    fn hunt_stall_from_pipeline() {
        let table = default_base_table();
        let parser = ExpParser::new(&ParserConfig::default()).unwrap();
        let mut c = CharRuntime::default();
        let mut level = 60u32;
        let mut chat = lines(&["a first line", "b second line"]);
        for tick in 0..400 {
            if tick < 100 && tick % 5 == 0 {
                chat.push(format!("You gained 1,000 Base EXP #{}", tick));
                if chat.len() > 6 {
                    chat.remove(0);
                }
            }
            c.tick(TickInput { now: tick as f64, ocr_lines: Some(&chat), bar: None }, &parser, &table, 0.0, &mut level);
        }
        match c.hunt.status(&HuntConfig::default()) {
            crate::hunt::HuntStatus::Problem(crate::hunt::IncidentKind::NoExp, since) => assert!(since > 90.0 && since < 100.0, "{}", since),
            s => panic!("{:?}", s),
        }
    }

    #[test]
    fn tiny_player_chat_number_is_rejected() {
        let table = default_base_table();
        let parser = ExpParser::new(&ParserConfig::default()).unwrap();
        let mut c = CharRuntime::default();
        let mut level = 85u32;
        let mut chat = lines(&["a first line", "b second line"]);
        let push = |chat: &mut Vec<String>, l: String| {
            chat.push(l);
            if chat.len() > 6 {
                chat.remove(0);
            }
        };
        for tick in 0..80 {
            if tick % 5 == 0 && tick < 60 {
                push(&mut chat, format!("You gained 48,215,300 Base EXP and 31,204,100 Job EXP #{}", tick));
            }
            if tick == 62 {
                push(&mut chat, "Priestess oneed party exp 1234 base pls".into());
            }
            c.tick(TickInput { now: tick as f64, ocr_lines: Some(&chat), bar: None }, &parser, &table, 0.0, &mut level);
        }
        for f in c.lines.flush() {
            if let Some(g) = vote(&parser, &f.readings).filter(|g| !c.implausible(g)) {
                c.session.add(80.0, g);
            }
        }
        assert_eq!(c.session.base, 11 * 48_215_300);
    }

    /// Deterministic xorshift generator for the simulated battle logs.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }

        fn chance(&mut self, pct: u64) -> bool {
            self.below(100) < pct
        }
    }

    /// (Base, Job) EXP per kill as shown in the Kampfmeldung tab of the user's party clients.
    const RO_KILLS: [(u64, u64); 16] = [
        (1056, 212), (1972, 395), (1982, 397), (3449, 690), (617, 124), (2643, 529), (837, 168), (1826, 366),
        (2267, 414), (2279, 416), (3965, 724), (708, 130), (3039, 555), (961, 176), (2099, 384), (5333, 974),
    ];

    /// One chat line as the game prints it, plus whether its one wrong-number reading was used up.
    struct LogLine {
        text: String,
        misread: bool,
    }

    impl LogLine {
        fn new(text: String) -> Self {
            Self { text, misread: false }
        }
    }

    /// How OCR renders one line in one frame: mostly right, sometimes with the slips tesseract shows
    /// on the real frames, rarely unreadable, and at most once per line with a wrong number.
    fn ocr_reading(rng: &mut Rng, line: &mut LogLine) -> String {
        let t = &line.text;
        match rng.below(100) {
            0 => t.replacen('\'', "‘'", 1),
            1 => t.replacen("' ", "\" ", 1),
            2 => t.trim_start_matches('\'').to_string(),
            3 => t.replace("received", "recieved"),
            4 => t.replace("Job", "lob"),
            5 => format!("{t} :"),
            6 => t.replacen(|c: char| c.is_ascii_digit(), "O", 1),
            7 => "~ ;".to_string(),
            8 if !line.misread && t.contains("EXP") => {
                line.misread = true;
                let pos = t.find(|c: char| c.is_ascii_digit()).unwrap() + 1;
                let mut s = t.clone();
                if s.as_bytes()[pos].is_ascii_digit() {
                    let d = (s.as_bytes()[pos] - b'0' + 1 + rng.below(8) as u8) % 10 + b'0';
                    s.replace_range(pos..pos + 1, &(d as char).to_string());
                }
                s
            }
            _ => t.clone(),
        }
    }

    /// A simulated party hunt as the OCR sees it.
    struct Hunt {
        /// OCR output of the Kampfmeldung box, one entry per read (every 2 s).
        frames: Vec<Vec<String>>,
        /// Lines the game added since the previous read.
        added: Vec<usize>,
        base: u64,
        job: u64,
    }

    /// Simulates a party hunt: kills with repeated (even-share) values, a 16-line Kampfmeldung box
    /// read every 2 s and, with `noisy`, OCR slips, stray text and missed lines.
    fn simulate_ro_zero_hunt(seed: u64, kills: usize, noisy: bool) -> Hunt {
        const VISIBLE: usize = 16;
        let mut rng = Rng(seed);
        let mut log: Vec<LogLine> = (0..VISIBLE).map(|i| LogLine::new(format!("{}' EXP received", 100 + i))).collect();
        let mut hunt = Hunt { frames: Vec::new(), added: Vec::new(), base: 0, job: 0 };
        let (mut done, mut next_kill, mut mob, mut run, mut t) = (0, 1.0, 0usize, 0, 0.0);
        while done < kills || t < next_kill + 40.0 {
            let before = log.len();
            while done < kills && next_kill <= t {
                // Same value up to 4 times in a row; longer runs fill the box with one repeating
                // pair, which no text-based tracker can follow (see `periodic_box_never_overcounts`).
                if run == 4 || (run > 0 && rng.chance(50)) {
                    mob = (mob + 1 + rng.below(RO_KILLS.len() as u64 - 1) as usize) % RO_KILLS.len();
                    run = 0;
                }
                run += 1;
                let (b, j) = RO_KILLS[mob];
                log.push(LogLine::new(format!("{b}' EXP received")));
                log.push(LogLine::new(format!("'{j}' Job EXP received")));
                if rng.chance(3) {
                    log.push(LogLine::new("System Message: Vending View feature is currently ON. (/showshop)".into()));
                }
                hunt.base += b;
                hunt.job += j;
                done += 1;
                next_kill += 0.8 + rng.below(40) as f64 / 10.0;
            }
            let first = log.len() - VISIBLE;
            // The first read is the baseline, whose newest line has to be readable: it cannot tell
            // an unreadable line from an empty slot of a chat that is not full yet.
            let noisy = noisy && !hunt.frames.is_empty();
            let mut frame: Vec<String> = log[first..].iter_mut().map(|l| if noisy { ocr_reading(&mut rng, l) } else { l.text.clone() }).collect();
            // Lines are sorted into their fixed slots (`chatbox::slot_lines`): a missed line leaves
            // an empty slot, stray OCR text joins the line it overlaps.
            if noisy && rng.chance(4) {
                frame[rng.below(VISIBLE as u64) as usize].clear();
            }
            if noisy && rng.chance(4) {
                frame[rng.below(VISIBLE as u64) as usize].insert_str(0, "Y ");
            }
            hunt.frames.push(frame);
            hunt.added.push(log.len() - before);
            t += 2.0;
        }
        hunt
    }

    #[test]
    fn tracker_reports_exactly_the_added_lines() {
        for noisy in [false, true] {
            for seed in 1..=16u64 {
                let hunt = simulate_ro_zero_hunt(seed * 0x9e37_79b9, 400, noisy);
                let mut t = LineTracker::new(1);
                for (i, frame) in hunt.frames.iter().enumerate() {
                    let fresh = t.update(frame, i as f64).fresh.len();
                    let want = if i == 0 { 0 } else { hunt.added[i] };
                    assert_eq!(fresh, want, "seed {seed} noisy {noisy} read {i}: {frame:?}");
                }
            }
        }
    }

    #[test]
    fn ro_zero_party_hunt_counts_every_line_once() {
        let parser = ExpParser::new(&ParserConfig::default()).unwrap();
        let table = default_base_table();
        for seed in 1..=16u64 {
            let hunt = simulate_ro_zero_hunt(seed * 0x9e37_79b9, 400, true);
            let mut c = CharRuntime::default();
            let mut level = 60u32;
            for (i, frame) in hunt.frames.iter().enumerate() {
                c.tick(TickInput { now: i as f64 * 2.0, ocr_lines: Some(frame), bar: None }, &parser, &table, 0.0, &mut level);
            }
            assert_eq!((c.session.base, c.session.job), (hunt.base, hunt.job), "seed {seed}");
            assert_eq!(c.session.lines, 800, "seed {seed}");
        }
    }

    /// SchwengelSchwinger (Priest, base level 70, 03.11.2026): his battle log showed a
    /// "'2162' Job EXP received" line for every kill and no base EXP, and the tracker counted no
    /// kill for 45 minutes of looting. On the highest base level each job EXP line that comes alone
    /// is a kill's message; below it a kill's job line follows its base line and is no more.
    #[test]
    fn job_lines_alone_are_the_kills_on_the_highest_level() {
        let table = default_base_table();
        let parser = ExpParser::new(&ParserConfig::default()).unwrap();
        let finalized = |now: f64, ls: &[&str]| UpdateOut { finalized: ls.iter().map(|l| crate::lines::Finalized { id: 0, readings: vec![l.to_string()], first_seen: now }).collect(), ..UpdateOut::default() };
        let shown = lines(&["'2162' Job EXP received", "You got White Herb (1)", "'1626' Job EXP received"]);
        let mut top = CharRuntime { max_level: true, ..CharRuntime::default() };
        let mut level = 70u32;
        top.tick_chat(10.0, Some((&shown[..], finalized(9.0, &["'2162' Job EXP received", "You got White Herb (1)", "'1626' Job EXP received"]))), None, &parser, &table, 0.0, &mut level, &HuntConfig::default());
        assert_eq!(top.last_job, vec![(9.0, 2162), (9.0, 1626)]);
        assert!(top.last_exp.is_empty(), "no base EXP on the highest level");
        let mut below = CharRuntime::default();
        let mut level = 60u32;
        let pair = lines(&["1056' EXP received", "'211' Job EXP received"]);
        below.tick_chat(10.0, Some((&pair[..], finalized(9.0, &["1056' EXP received", "'211' Job EXP received"]))), None, &parser, &table, 0.0, &mut level, &HuntConfig::default());
        assert_eq!(below.last_exp, vec![(9.0, 1056)], "one kill");
        assert!(below.last_job.is_empty(), "its job line is no second kill");
    }

    #[test]
    fn estimated_lines_count_apart() {
        // Repeats of a kill the battle log could not show, as `ChatWins::settle` hands them out
        // (the window's lines unchanged): they count, voted like read lines, marked estimated.
        let table = default_base_table();
        let parser = ExpParser::new(&ParserConfig::default()).unwrap();
        let mut c = CharRuntime::default();
        let mut level = 60u32;
        let shown = lines(&["1056' EXP received", "'211' Job EXP received", "1056' EXP received", "'211' Job EXP received"]);
        for k in 0..400 {
            let now = k as f64;
            let estimated = if k % 4 == 0 {
                shown[2..].iter().map(|l| crate::lines::Finalized { id: 0, readings: vec![l.clone()], first_seen: now - 10.0 }).collect()
            } else {
                Vec::new()
            };
            c.tick_chat(now, Some((&shown[..], UpdateOut { estimated, ..UpdateOut::default() })), None, &parser, &table, 0.0, &mut level, &HuntConfig::default());
            if k % 4 == 0 {
                assert_eq!(c.last_estimated, vec![(now - 10.0, 1056)]);
                assert!(c.last_exp.is_empty());
            }
        }
        let s = &c.session;
        assert_eq!((s.base, s.job, s.lines), (100 * 1056, 100 * 211, 200));
        assert_eq!((s.est_base, s.est_job, s.est_lines), (s.base, s.job, s.lines));
        assert_eq!(c.hunt.status(&HuntConfig::default()), crate::hunt::HuntStatus::Ok, "EXP kommt an");
    }

    #[test]
    fn estimates_stay_within_the_bar() {
        // The battle log froze on one kill's lines (the chat scrolled up) while monsters worth
        // 300 EXP die, each handed out as that kill again: no more is estimated than the bar
        // gained and two pixels more. With the bar keeping up, every estimate counts.
        let table = default_base_table();
        let parser = ExpParser::new(&ParserConfig::default()).unwrap();
        let n = need(&table, 60).unwrap() as f64;
        let px = n / 421.0;
        let shown = lines(&["1056' EXP received", "'211' Job EXP received", "1056' EXP received", "'211' Job EXP received"]);
        for (per_kill, kills) in [(300.0, 2000), (1056.0, 600)] {
            let mut c = CharRuntime::default();
            let mut level = 60u32;
            let mut frac = 0.2;
            for k in 0..kills + 2 {
                let now = k as f64 * 3.0;
                let estimated = if k >= 2 { shown[2..].iter().map(|l| crate::lines::Finalized { id: 0, readings: vec![l.clone()], first_seen: now }).collect() } else { Vec::new() };
                if k >= 2 {
                    frac += per_kill / n;
                }
                let bar = (frac * 421.0).floor() / 421.0;
                c.tick_chat(now, Some((&shown[..], UpdateOut { estimated, ..UpdateOut::default() })), Some((bar, 421)), &parser, &table, 300.0, &mut level, &HuntConfig::default());
            }
            let (est, truth) = (c.session.est_base as f64, per_kill * kills as f64);
            if per_kill < 1056.0 {
                assert!(est <= truth + 2.0 * px + 1056.0 && est > truth, "{est} bei {truth}");
            } else {
                assert_eq!(est, truth);
            }
            // A kill left out goes with its job EXP.
            assert_eq!(c.session.est_job * 1056, c.session.est_base * 211);
        }
    }

    #[test]
    fn verdict_states() {
        let table = default_base_table();
        let c = CharRuntime::default();
        assert_eq!(c.verdict(&table, 60, 3.0), Verdict::NoBar);
        let mut c = CharRuntime::default();
        c.bar.settled = Some(0.3);
        c.bar.width = 200;
        assert_eq!(c.verdict(&table, 110, 3.0), Verdict::NoTable(110));
        match c.verdict(&table, 60, 3.0) {
            Verdict::Collecting { progress } => assert_eq!(progress, 0.0),
            v => panic!("{:?}", v),
        }
    }
}
