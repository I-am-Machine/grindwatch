//! Every chat window of a client, each read with a memory of its own.
//!
//! A client can show several chat windows: the chat itself ("Allgemeine Nachricht": item pickups,
//! party buffs, broadcasts) and the battle log dragged out into a window of its own
//! ("Kampfmeldung", often only a few lines tall), see `chatbox::find_chat_boxes`. Each window
//! found keeps its own `LineTracker`, so lines of one window are never taken for lines of
//! another, and a window seen for the first time (or again after it was gone or moved) only sets
//! where its count starts: nothing it shows at that moment counts.
//!
//! What a window delivers is learned from its reads: EXP lines, item pickups ("You got …"), or
//! neither. EXP counts from one window only, the one with the most EXP lines lately (the battle
//! log and a chat tab that also shows battle messages show the same kills), and pickups likewise.
//! A window with EXP lines is read often, a small one every tick (a party's EXP lines run through
//! four lines in a few seconds); one with pickups only now and then, and only its newest lines; a
//! window with neither is looked at every `QUIET_EVERY` seconds. An unchanged picture needs no
//! new OCR (see `want_ocr`).

use crate::character::vote;
use crate::chatbox::{line_slots, READ_SLOTS, READ_W};
use crate::lines::{LineTracker, UpdateOut};
use crate::loot;
use crate::parser::ExpParser;
use std::collections::VecDeque;

/// Message area of a chat window in client pixels: (x, y, w, h).
pub type Rect = (i32, i32, u32, u32);

/// A window found again within this many pixels (position and size) is the same one.
const SAME_PX: i32 = 8;
/// Full scans without a window before it is dropped (damage numbers and skill bubbles cover its
/// frame lines for a moment all the time).
pub const KEEP_SCANS: u32 = 6;
/// Seconds between reads: a window with EXP lines (and a new one, to learn what it shows); one
/// with EXP lines and at most `FAST_SLOTS` lines (every tick); one with pickups only; one with
/// neither.
pub const READ_EVERY: f64 = 2.0;
pub const FAST_EVERY: f64 = 0.7;
pub const FAST_SLOTS: usize = 8;
pub const ITEM_EVERY: f64 = 4.0;
pub const QUIET_EVERY: f64 = 45.0;
/// A new window is read at `READ_EVERY` for this long before it counts as showing nothing.
pub const LEARN_SECS: f64 = 60.0;
/// What a window showed counts for this long: its kind, and its lines when choosing the window
/// that counts.
pub const LATELY: f64 = 600.0;
/// OCR upscale factors used in turn; misreads depend on the factor, so the line tracker's votes
/// over several readings cancel them out.
pub const SCALES: [u32; 3] = [3, 4, 2];
/// Readings of one unchanged picture at most (one per scale), and how long it must stand before
/// it is read again: a small EXP window's picture changes with every kill and its lines are
/// soon gone; in a big one, and in a pickup window, lines stay for many pictures and collect
/// their readings from those.
const MAX_READS: u32 = 3;
const REREAD_FAST: f64 = 1.4;
const REREAD_SLOW: f64 = 6.0;
/// What is read of a window with EXP lines (but more than `FAST_SLOTS`): its newest lines; of one
/// with pickups and no EXP lines: fewer. Less to read costs the OCR less (the whole chat took
/// 48 ms a read on the user's PC, its newest ten lines take about two thirds of that).
pub const EXP_SLOTS: u32 = 10;
pub const ITEM_SLOTS: u32 = 6;
/// Another window takes over a count once it had at least this many lines lately, and this many
/// times as many as the window counting now (and two more).
const SWITCH_MIN: usize = 4;
const SWITCH_SHARE: f64 = 1.1;

/// What a window shows, as far as its reads tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// New, nothing seen yet.
    Learning,
    /// EXP lines lately (maybe pickups too).
    Exp,
    /// Pickups lately, no EXP lines.
    Items,
    /// Neither, for a while.
    Quiet,
}

/// What to grab of a window and how much of it to read (see `chatbox::read_part_n`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadPlan {
    pub rect: Rect,
    /// Pixels of width to grab, and line slots to read at most.
    pub w: u32,
    pub slots: u32,
}

/// A finalized line, as its readings voted.
#[derive(Clone, Debug, PartialEq)]
enum LineKind {
    Exp,
    Item(String, u32),
    Other,
}

/// One read waiting for `ChatWins::settle`.
struct Read {
    raw: Vec<String>,
    out: UpdateOut,
    kinds: Vec<LineKind>,
}

pub struct ChatWin {
    pub id: u64,
    pub rect: Rect,
    lines: LineTracker,
    pub found_at: f64,
    missed: u32,
    /// Whether its first tab is the open one (`chatbox::first_tab_open`), once that could be told.
    pub first_tab: Option<bool>,
    next_read: f64,
    /// Fingerprint of the text read last, how often it was read and when last.
    fp: Option<u64>,
    fp_reads: u32,
    fp_at: f64,
    turn: usize,
    /// Last read that showed an EXP line or a pickup.
    exp_seen: Option<f64>,
    items_seen: Option<f64>,
    /// First sight of each EXP and pickup line finalized lately.
    exp_lines: VecDeque<f64>,
    item_lines: VecDeque<f64>,
    last_read: Option<f64>,
    read: Option<Read>,
    /// OCR reads of this window.
    pub ocr_reads: u64,
}

impl ChatWin {
    fn new(id: u64, rect: Rect, now: f64, first_tab: Option<bool>) -> Self {
        Self {
            id,
            rect,
            lines: LineTracker::default(),
            found_at: now,
            missed: 0,
            first_tab,
            next_read: now,
            fp: None,
            fp_reads: 0,
            fp_at: f64::NEG_INFINITY,
            turn: 0,
            exp_seen: None,
            items_seen: None,
            exp_lines: VecDeque::new(),
            item_lines: VecDeque::new(),
            last_read: None,
            read: None,
            ocr_reads: 0,
        }
    }

    pub fn kind(&self, now: f64) -> Kind {
        let lately = |t: Option<f64>| t.is_some_and(|t| now - t < LATELY);
        if lately(self.exp_seen) {
            Kind::Exp
        } else if lately(self.items_seen) {
            Kind::Items
        } else if now - self.found_at < LEARN_SECS {
            Kind::Learning
        } else {
            Kind::Quiet
        }
    }

    /// Lines the window shows (whole ones).
    pub fn slots(&self) -> usize {
        line_slots(self.rect.3)
    }

    fn fast(&self, now: f64) -> bool {
        self.kind(now) == Kind::Exp && self.slots() <= FAST_SLOTS
    }

    /// Seconds between reads.
    pub fn every(&self, now: f64) -> f64 {
        match self.kind(now) {
            _ if self.fast(now) => FAST_EVERY,
            Kind::Exp | Kind::Learning => READ_EVERY,
            Kind::Items => ITEM_EVERY,
            Kind::Quiet => QUIET_EVERY,
        }
    }

    /// Seconds an unchanged picture stands before it is read again (at the next scale).
    fn reread(&self, now: f64) -> f64 {
        match self.kind(now) {
            _ if self.fast(now) => REREAD_FAST,
            Kind::Learning => 0.0,
            Kind::Exp | Kind::Items => REREAD_SLOW,
            Kind::Quiet => f64::INFINITY,
        }
    }

    /// EXP and pickup lines finalized in the last `LATELY` seconds.
    pub fn counts(&self, now: f64) -> (usize, usize) {
        let n = |v: &VecDeque<f64>| v.iter().filter(|t| now - **t < LATELY).count();
        (n(&self.exp_lines), n(&self.item_lines))
    }
}

/// The window a count comes from, and from which first sight on its lines count.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Source {
    id: u64,
    from: f64,
    last_read: Option<f64>,
}

/// What the chat windows brought in one tick.
#[derive(Debug, Default)]
pub struct ChatTick {
    /// The EXP window's read: its OCR lines, and what its line memory made of them (finalized
    /// lines only from where its count starts).
    pub exp: Option<(Vec<String>, UpdateOut)>,
    /// Pickups finalized in the pickup window.
    pub items: Vec<(String, u32)>,
    /// Some window went through the OCR.
    pub read: bool,
}

/// The chat windows of one client.
#[derive(Default)]
pub struct ChatWins {
    pub wins: Vec<ChatWin>,
    next_id: u64,
    /// Full scans in a row that found no chat window at all.
    pub scans_failed: u32,
    exp_src: Option<Source>,
    item_src: Option<Source>,
}

fn same(a: Rect, b: Rect) -> bool {
    (a.0 - b.0).abs() <= SAME_PX && (a.1 - b.1).abs() <= SAME_PX && (a.2 as i32 - b.2 as i32).abs() <= SAME_PX && (a.3 as i32 - b.3 as i32).abs() <= SAME_PX
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.0 < b.0 + b.2 as i32 && b.0 < a.0 + a.2 as i32 && a.1 < b.1 + b.3 as i32 && b.1 < a.1 + a.3 as i32
}

/// The window to count from: the counting one while it is there, unless another had clearly more
/// lines lately; the one with the most lines when none counts yet. A window that takes over
/// counts lines it saw first one read interval after the moment it took over (or after the last
/// read of a window that is gone): a line it saw earlier may have been counted already. A few
/// lines can get lost that way, none counts twice.
fn choose(wins: &[ChatWin], cur: Option<Source>, now: f64, count: impl Fn(&ChatWin) -> usize) -> Option<Source> {
    let best = wins.iter().filter(|w| count(w) > 0).max_by_key(|w| (count(w), std::cmp::Reverse(w.id)));
    let here = cur.and_then(|c| wins.iter().find(|w| w.id == c.id).map(|w| (c, w)));
    let take = |b: &ChatWin, since: Option<f64>| Some(Source { id: b.id, from: since.map_or(f64::NEG_INFINITY, |t| t + b.every(now)), last_read: None });
    match (here, best) {
        (Some((c, w)), Some(b)) if b.id != c.id && count(b) >= SWITCH_MIN && count(b) as f64 > count(w) as f64 * SWITCH_SHARE + 2.0 => take(b, Some(now)),
        (Some((c, _)), _) => Some(c),
        (None, Some(b)) => take(b, cur.and_then(|c| c.last_read)),
        // Gone, and no other window to count from yet: its last read still matters.
        (None, None) => cur,
    }
}

impl ChatWins {
    /// Takes the chat windows a full scan found; `tab` tells for each whether its first tab is
    /// open.
    pub fn scan(&mut self, now: f64, found: &[Rect], tab: impl Fn(Rect) -> Option<bool>) {
        self.scans_failed = if found.is_empty() { self.scans_failed + 1 } else { 0 };
        let mut matched = vec![false; self.wins.len()];
        let mut new = Vec::new();
        for &r in found {
            match (0..self.wins.len()).find(|&i| !matched[i] && same(self.wins[i].rect, r)) {
                Some(i) => {
                    matched[i] = true;
                    let w = &mut self.wins[i];
                    w.rect = r;
                    w.missed = 0;
                    w.first_tab = tab(r).or(w.first_tab);
                }
                None => new.push(r),
            }
        }
        for (w, m) in self.wins.iter_mut().zip(&matched) {
            if !m {
                w.missed += 1;
            }
        }
        // A window not found where another one is now has moved or changed its size.
        self.wins.retain(|w| w.missed == 0 || (w.missed < KEEP_SCANS && !new.iter().any(|n| overlaps(*n, w.rect))));
        for r in new {
            self.next_id += 1;
            self.wins.push(ChatWin::new(self.next_id, r, now, tab(r)));
        }
    }

    /// Forgets every window (another character on the client).
    pub fn clear(&mut self) {
        *self = Self { next_id: self.next_id, ..Self::default() };
    }

    pub fn found(&self) -> bool {
        !self.wins.is_empty()
    }

    /// Whether a window shows its first tab: yes if any does, no if one does not.
    pub fn first_tab(&self) -> Option<bool> {
        let tabs = self.wins.iter().filter_map(|w| w.first_tab);
        tabs.clone().any(|t| t).then_some(true).or_else(|| tabs.clone().next().map(|_| false))
    }

    /// The window EXP counts from.
    pub fn exp_window(&self) -> Option<&ChatWin> {
        self.exp_src.and_then(|s| self.wins.iter().find(|w| w.id == s.id))
    }

    /// The window pickups count from.
    pub fn item_window(&self) -> Option<&ChatWin> {
        self.item_src.and_then(|s| self.wins.iter().find(|w| w.id == s.id))
    }

    /// The last read in any window that showed an EXP line.
    pub fn exp_seen(&self) -> Option<f64> {
        self.wins.iter().filter_map(|w| w.exp_seen).max_by(f64::total_cmp)
    }

    /// Windows due for a read, the counting ones first.
    pub fn due(&self, now: f64) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.wins.len()).filter(|&i| now >= self.wins[i].next_read).collect();
        let rank = |i: &usize| {
            let id = self.wins[*i].id;
            if self.exp_src.is_some_and(|s| s.id == id) {
                0
            } else if self.item_src.is_some_and(|s| s.id == id) {
                1
            } else {
                2
            }
        };
        v.sort_by_key(rank);
        v
    }

    /// What to grab of window `i` now; its next read is set from here.
    pub fn plan(&mut self, i: usize, now: f64) -> ReadPlan {
        let w = &mut self.wins[i];
        w.next_read = now + w.every(now);
        // Fewer lines than before read the newest of the same lines: the line memory follows.
        let slots = match w.kind(now) {
            Kind::Exp => EXP_SLOTS,
            Kind::Items => ITEM_SLOTS,
            Kind::Learning | Kind::Quiet => READ_SLOTS,
        };
        ReadPlan { rect: w.rect, w: w.rect.2.min(READ_W), slots }
    }

    /// Whether the text of window `i` (fingerprint `fp` of its text mask) goes through the OCR
    /// now, and at which scale: a new picture always, an unchanged one again after a while, up
    /// to one reading per scale.
    pub fn want_ocr(&mut self, i: usize, fp: u64, now: f64) -> Option<u32> {
        let w = &mut self.wins[i];
        if w.fp == Some(fp) {
            if w.fp_reads >= MAX_READS || now - w.fp_at < w.reread(now) {
                return None;
            }
            w.fp_reads += 1;
        } else {
            w.fp = Some(fp);
            w.fp_reads = 1;
        }
        w.fp_at = now;
        let scale = SCALES[w.turn % SCALES.len()];
        w.turn += 1;
        Some(scale)
    }

    /// Takes the OCR lines of window `i` (its line slots, top first).
    pub fn take(&mut self, i: usize, now: f64, raw: Vec<String>, parser: &ExpParser) {
        let w = &mut self.wins[i];
        w.ocr_reads += 1;
        w.last_read = Some(now);
        if raw.iter().any(|l| parser.parse(l).is_some() && !parser.is_ignored(l)) {
            w.exp_seen = Some(now);
        }
        if raw.iter().any(|l| loot::parse_pickup(l).is_some()) {
            w.items_seen = Some(now);
        }
        let out = w.lines.update(&raw, now);
        let kinds: Vec<LineKind> = out
            .finalized
            .iter()
            .map(|f| match vote(parser, &f.readings) {
                Some(_) => LineKind::Exp,
                None => loot::vote_pickup(&f.readings).map_or(LineKind::Other, |(n, k)| LineKind::Item(n, k)),
            })
            .collect();
        for (f, k) in out.finalized.iter().zip(&kinds) {
            match k {
                LineKind::Exp => w.exp_lines.push_back(f.first_seen),
                LineKind::Item(..) => w.item_lines.push_back(f.first_seen),
                LineKind::Other => {}
            }
        }
        for v in [&mut w.exp_lines, &mut w.item_lines] {
            while v.front().is_some_and(|t| now - *t >= LATELY) {
                v.pop_front();
            }
        }
        w.read = Some(Read { raw, out, kinds });
    }

    /// Chooses the windows EXP and pickups count from and hands out what they brought this tick.
    pub fn settle(&mut self, now: f64) -> ChatTick {
        self.exp_src = choose(&self.wins, self.exp_src, now, |w| w.counts(now).0);
        self.item_src = choose(&self.wins, self.item_src, now, |w| w.counts(now).1);
        let mut tick = ChatTick::default();
        for w in &mut self.wins {
            let Some(Read { raw, mut out, kinds }) = w.read.take() else { continue };
            tick.read = true;
            if let Some(src) = self.item_src.as_mut().filter(|s| s.id == w.id) {
                src.last_read = w.last_read;
                for (f, k) in out.finalized.iter().zip(&kinds) {
                    if let (LineKind::Item(n, k), true) = (k, f.first_seen >= src.from) {
                        tick.items.push((n.clone(), *k));
                    }
                }
            }
            if let Some(src) = self.exp_src.as_mut().filter(|s| s.id == w.id) {
                src.last_read = w.last_read;
                out.finalized.retain(|f| f.first_seen >= src.from);
                tick.exp = Some((raw, out));
            }
        }
        tick
    }

    /// The windows for the debug dump.
    pub fn describe(&self, now: f64) -> String {
        let role = |w: &ChatWin| match (self.exp_src.is_some_and(|s| s.id == w.id), self.item_src.is_some_and(|s| s.id == w.id)) {
            (true, true) => " EXP+Items",
            (true, false) => " EXP",
            (false, true) => " Items",
            _ => "",
        };
        let parts: Vec<String> = self
            .wins
            .iter()
            .map(|w| {
                let (e, i) = w.counts(now);
                format!("{:?} {:?}{} exp={} items={} ocr={}", w.rect, w.kind(now), role(w), e, i, w.ocr_reads)
            })
            .collect();
        format!("[{}]", parts.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::ParserConfig;
    use std::collections::HashMap;

    const LOG: Rect = (16, 1036, 286, 77);
    const CHAT: Rect = (4, 1165, 580, 251);

    fn parser() -> ExpParser {
        ExpParser::new(&ParserConfig::default()).unwrap()
    }

    /// What the game shows in each window: all lines so far, the window shows its last ones.
    #[derive(Default)]
    struct Screen {
        lines: HashMap<Rect, Vec<String>>,
    }

    impl Screen {
        fn push(&mut self, r: Rect, l: impl Into<String>) {
            self.lines.entry(r).or_default().push(l.into());
        }

        /// The window's slots as the OCR returns them (the newest `slots` of them read).
        fn shown(&self, r: Rect, slots: u32) -> Vec<String> {
            let n = line_slots(r.3).min(slots as usize);
            let all = self.lines.get(&r).cloned().unwrap_or_default();
            let mut v: Vec<String> = all[all.len().saturating_sub(n)..].to_vec();
            v.resize(n, String::new());
            v
        }
    }

    fn hash(lines: &[String]) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        lines.hash(&mut h);
        h.finish()
    }

    /// One tick of the engine: due windows read (OCR when `want_ocr` says so), then settled.
    /// Returns what the tick brought and how many OCR reads it took.
    fn tick(cw: &mut ChatWins, screen: &Screen, now: f64, p: &ExpParser) -> (ChatTick, usize) {
        let mut ocr = 0;
        for i in cw.due(now) {
            let plan = cw.plan(i, now);
            let lines = screen.shown(plan.rect, plan.slots);
            if cw.want_ocr(i, hash(&lines), now).is_some() {
                ocr += 1;
                cw.take(i, now, lines, p);
            }
        }
        (cw.settle(now), ocr)
    }

    /// Base EXP of the finalized lines of a tick.
    fn base(t: &ChatTick, p: &ExpParser) -> u64 {
        t.exp.as_ref().map_or(0, |(_, out)| out.finalized.iter().filter_map(|f| vote(p, &f.readings)).map(|g| g.base).sum())
    }

    fn kill(s: &mut Screen, r: Rect, b: u64) {
        s.push(r, format!("{b}' EXP received"));
        s.push(r, format!("'{}' Job EXP received", b / 5));
    }

    #[test]
    fn a_window_seen_first_only_sets_where_its_count_starts() {
        let p = parser();
        let mut s = Screen::default();
        for b in [5970, 5917] {
            kill(&mut s, LOG, b);
        }
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[LOG], |_| None);
        let mut total = 0;
        for k in 0..20 {
            total += base(&tick(&mut cw, &s, k as f64 * 0.75, &p).0, &p);
        }
        assert_eq!(total, 0, "was beim ersten Blick zu sehen war, zählt nicht");
        assert_eq!(cw.wins[0].kind(15.0), Kind::Exp);
        assert_eq!(cw.wins[0].every(15.0), FAST_EVERY, "kleiner Kampflog: jeden Tick");
        kill(&mut s, LOG, 2099);
        for k in 20..40 {
            total += base(&tick(&mut cw, &s, k as f64 * 0.75, &p).0, &p);
        }
        assert_eq!(total, 2099);
        assert_eq!(cw.exp_window().map(|w| w.rect), Some(LOG));
    }

    /// Ticks of 0.75 s for `secs`, adding the base EXP counted to `total`.
    fn run(cw: &mut ChatWins, s: &Screen, now: &mut f64, secs: f64, total: &mut u64, p: &ExpParser) {
        let end = *now + secs;
        while *now < end {
            *now += 0.75;
            *total += base(&tick(cw, s, *now, p).0, p);
        }
    }

    #[test]
    fn a_window_back_after_a_moment_counts_nothing_twice() {
        let p = parser();
        let mut s = Screen::default();
        kill(&mut s, LOG, 5970);
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[LOG], |_| None);
        let (mut total, mut now) = (0, 0.0);
        run(&mut cw, &s, &mut now, 5.0, &mut total, &p);
        kill(&mut s, LOG, 2099);
        run(&mut cw, &s, &mut now, 5.0, &mut total, &p);
        assert_eq!(total, 2099);
        // Covered for three scans (a popup over its frame): kept, its lines are no news.
        for _ in 0..3 {
            cw.scan(now, &[], |_| None);
        }
        run(&mut cw, &s, &mut now, 5.0, &mut total, &p);
        cw.scan(now, &[LOG], |_| None);
        run(&mut cw, &s, &mut now, 30.0, &mut total, &p);
        assert_eq!(total, 2099);
        // Gone for good, then found again: a new window, its lines are where it starts.
        for _ in 0..KEEP_SCANS {
            cw.scan(now, &[], |_| None);
        }
        assert!(!cw.found());
        kill(&mut s, LOG, 837);
        cw.scan(now, &[LOG], |_| None);
        run(&mut cw, &s, &mut now, 30.0, &mut total, &p);
        assert_eq!(total, 2099);
        kill(&mut s, LOG, 3449);
        run(&mut cw, &s, &mut now, 10.0, &mut total, &p);
        assert_eq!(total, 2099 + 3449);
    }

    #[test]
    fn exp_from_the_battle_log_and_pickups_from_the_chat() {
        let p = parser();
        let mut s = Screen::default();
        for k in 0..16 {
            s.push(CHAT, format!("[Brutalus_Maximus]SP Recovery Speed has increased. {k}"));
        }
        kill(&mut s, LOG, 100);
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[CHAT, LOG], |_| None);
        let (mut exp, mut items, mut now) = (0, Vec::new(), 0.0);
        let vals = [5970, 5917, 2099, 837, 3449];
        for k in 0..200 {
            if k % 3 == 1 {
                kill(&mut s, LOG, vals[k % vals.len()]);
            }
            if k % 7 == 3 {
                s.push(CHAT, format!("[-Bianca-]Magnificat canceled. {k}"));
            }
            if k % 20 == 10 {
                s.push(CHAT, format!("You got Coal ({}).", 1 + k % 2));
            }
            for _ in 0..3 {
                now += 0.75;
                let (t, _) = tick(&mut cw, &s, now, &p);
                exp += base(&t, &p);
                items.extend(t.items);
            }
        }
        // The last kill's lines still need their readings.
        for _ in 0..8 {
            now += 0.75;
            let (t, _) = tick(&mut cw, &s, now, &p);
            exp += base(&t, &p);
            items.extend(t.items);
        }
        let want_exp: u64 = (0..200).filter(|k| k % 3 == 1).map(|k| vals[k % vals.len()]).sum();
        assert_eq!(exp, want_exp);
        let want_items: Vec<(String, u32)> = (0..200).filter(|k| k % 20 == 10).map(|k| ("Coal".to_string(), 1 + k as u32 % 2)).collect();
        assert_eq!(items, want_items);
        assert_eq!(cw.exp_window().map(|w| w.rect), Some(LOG));
        assert_eq!(cw.item_window().map(|w| w.rect), Some(CHAT));
        let chat = cw.wins.iter().find(|w| w.rect == CHAT).unwrap();
        assert_eq!(chat.kind(now), Kind::Items);
        assert_eq!(cw.plan(0, now).slots, ITEM_SLOTS, "vom Chat nur die neuesten Zeilen");
    }

    #[test]
    fn two_windows_with_the_same_exp_count_once() {
        // The chat's tab also shows battle messages: the same kills in both windows. The chat
        // keeps more of them (16 lines against 4), so it counts once it showed that.
        let p = parser();
        let mut s = Screen::default();
        let mut cw = ChatWins::default();
        kill(&mut s, LOG, 1);
        kill(&mut s, CHAT, 1);
        cw.scan(0.0, &[CHAT, LOG], |_| None);
        let (mut exp, mut now, mut want) = (0, 0.0, 0);
        let vals = [5970, 5917, 2099, 2099, 2099, 837, 3449];
        for k in 0..400 {
            // Bursts the small log cannot follow: three kills at once now and then.
            let n = if k % 9 == 4 { 3 } else { 1 };
            for j in 0..n {
                let b = vals[(k + j) % vals.len()];
                kill(&mut s, LOG, b);
                kill(&mut s, CHAT, b);
                want += b;
            }
            for _ in 0..3 {
                now += 0.75;
                exp += base(&tick(&mut cw, &s, now, &p).0, &p);
            }
        }
        assert!(exp <= want, "{exp} > {want}: doppelt gezählt");
        assert!(exp as f64 >= want as f64 * 0.95, "{exp} von {want}");
        assert_eq!(cw.exp_window().map(|w| w.rect), Some(CHAT));
    }

    #[test]
    fn a_quiet_window_is_looked_at_rarely_and_cheaply() {
        let p = parser();
        let mut s = Screen::default();
        for k in 0..16 {
            s.push(CHAT, format!("Welcome to Ragnarok Zero {k}"));
        }
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[CHAT], |_| Some(true));
        let (mut ocr, mut now) = (0, 0.0);
        while now < 600.0 {
            now += 0.75;
            ocr += tick(&mut cw, &s, now, &p).1;
        }
        assert_eq!(cw.wins[0].kind(now), Kind::Quiet);
        assert_eq!(ocr, 3, "ein unverändertes Bild: einmal je Maßstab");
        // Changing text: one OCR per look, every 45 s.
        let mut looks = 0;
        while now < 1200.0 {
            now += 0.75;
            s.push(CHAT, format!("[Goldpiggies]Speed has increased. {now}"));
            looks += tick(&mut cw, &s, now, &p).1;
        }
        assert!((13..=15).contains(&looks), "{looks}");
        assert_eq!(cw.first_tab(), Some(true));
        // It shows EXP lines from now on (the battle log tab opened): read every 2 s again.
        kill(&mut s, CHAT, 5970);
        while cw.wins[0].kind(now) != Kind::Exp {
            now += 0.75;
            tick(&mut cw, &s, now, &p);
            assert!(now < 1260.0);
        }
        assert_eq!(cw.wins[0].every(now), READ_EVERY);
    }

    #[test]
    fn a_moved_window_starts_over() {
        let p = parser();
        let mut s = Screen::default();
        kill(&mut s, LOG, 5970);
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[LOG], |_| None);
        let mut now = 0.0;
        for _ in 0..10 {
            now += 0.75;
            tick(&mut cw, &s, now, &p);
        }
        // Dragged 40 px to the right: the old place is dropped at once, the new one starts over.
        let moved = (LOG.0 + 40, LOG.1, LOG.2, LOG.3);
        s.lines.insert(moved, s.lines[&LOG].clone());
        cw.scan(now, &[moved], |_| None);
        assert_eq!(cw.wins.len(), 1);
        assert_eq!(cw.wins[0].rect, moved);
        let mut total = 0;
        for _ in 0..20 {
            now += 0.75;
            total += base(&tick(&mut cw, &s, now, &p).0, &p);
        }
        assert_eq!(total, 0);
        kill(&mut s, moved, 837);
        for _ in 0..20 {
            now += 0.75;
            total += base(&tick(&mut cw, &s, now, &p).0, &p);
        }
        assert_eq!(total, 837);
    }
}
