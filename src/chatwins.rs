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
//! four lines in a few seconds), and the one EXP counts from every tick while a pack of monsters
//! dies; one with pickups only now and then, and only its newest lines; a
//! window with neither is looked at every `QUIET_EVERY` seconds. An unchanged picture needs no
//! new OCR (see `want_ocr`).
//!
//! A window that shows the damage between the own character and monsters ("[Orc Archer]
//! inflicted '345' damage.", "[Orc Archer] received '5940' damage.", see `hits`) is read every
//! tick, however big it is: such lines come several a second, and a read every two seconds of a
//! big window's newest lines would let them run past. The hits of its new lines go to the
//! character's death watch at first sight (`ChatTick::hits`), from one window only, the one with
//! the most such lines lately. A line seen once may be misread; a death's message cannot wait for
//! the votes of later reads.
//!
//! RO Zero's EXP lines name no monster and no time: killing the same monster again and again
//! without anything else in between fills the window with one kill's lines, and from then on
//! another such kill leaves its picture as it is (a solo hunt of one monster without loot, or
//! the same pickup after each kill). No line memory can see those kills. While the window shows
//! nothing but such repeats, the monsters the kill thread sees dying stand in for them, each
//! with that kill's EXP, marked as estimated (see `ChatWins::mob_kills`).

use crate::character::vote;
use crate::chatbox::{line_slots, READ_SLOTS, READ_W};
use crate::hits::{parse_hit, parse_slain, Hit};
use crate::lines::{Finalized, LineTracker, Picture, UpdateOut};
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
/// Seconds a monster's death waits for the EXP lines of its kill. Lines and death come
/// together, but the window is read every 0.7 or 2 s, later when the OCR has much to do, and
/// the kill thread may see the dying bar a moment before or after the lines show (in a
/// recording of the old engine, reading every 2 s, a solo hunter's lines were first read up to
/// 7 s after its monster was seen dying). A death whose lines did not show by then, where the
/// window showed nothing but repeats of one kill when first looked at after it, was one more
/// such kill. What can still count too much: a monster dying that gives no EXP (another
/// player's kill), a kill whose lines show later than that (they take the next death to come
/// instead, see `CREDIT_SECS`), lines that come in but are not taken for a kill at first sight
/// (base and job line both garbled), and a window frozen on repeats (the chat scrolled up, EXP
/// messages switched off) while other monsters die; `character` caps the estimates against
/// the EXP bar.
pub const REPEAT_HOLD: f64 = 10.0;
/// Seconds a kill whose lines showed while no death waited takes the next death to come: the
/// kill thread saw the dying monster later than the lines were read.
const CREDIT_SECS: f64 = 4.0;
/// Seconds after a death before a look at the window tells whether it could show its kill:
/// the kill thread may see the dying bar a moment before the lines are drawn.
const LINES_LAG: f64 = 1.0;
/// Seconds after its hold a death is dropped when the window was not looked at since (the
/// client minimized, the OCR busy elsewhere): what it showed then is not known.
const STALE_SECS: f64 = 30.0;
/// EXP lines a window remembers for telling a fragment of one at first sight (`kills_in`).
const KNOWN_LINES: usize = 8;
/// Lines of one kill at most that a window may show again and again (base EXP, job EXP, a
/// pickup); a unit of several kills (two monsters in turn, a pickup after every other kill)
/// twice that, and only where the window shows it twice in full.
const UNIT_MAX: usize = 4;
/// A pack of monsters dying: one read of the window EXP counts from shows this many kills first,
/// or a reading fits nothing of the picture before (all its lines new), or the kill thread sees
/// this many monsters die in one tick. The window is read every tick for `BUSY_SECS` then.
const BUSY_KILLS: usize = 3;
const BUSY_SECS: f64 = 15.0;

/// What a window shows, as far as its reads tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// New, nothing seen yet.
    Learning,
    /// EXP lines lately (maybe pickups too).
    Exp,
    /// Lines of damage the character took lately, no EXP lines.
    Hits,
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
    /// Kills whose lines it showed first (see `kills_in`).
    kills: usize,
    /// Hits the character took that its new lines tell (see `hits::parse_hit`).
    hits: Vec<Hit>,
    /// Players its new lines say the character knocked down (see `hits::parse_slain`).
    slain: Vec<String>,
    /// Its new lines that name an MVP (see `mvp::read`), with what they say.
    mvp: Vec<(String, crate::mvp::Sighting)>,
    /// Its new lines about hiding (see `leech::hide_line`).
    hide: Vec<(Option<String>, bool)>,
    /// How it fitted the frame before (see `HitRead`).
    resynced: bool,
    pending: bool,
}

/// One read of the window the hits come from, for the diagnostic picture of the damage per
/// second (`diagreport::REASON_DPS`): its new lines, and whether lines in between may be gone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HitRead {
    /// Its new lines, top first (all of them, not only the hits).
    pub fresh: Vec<String>,
    /// It fitted the frame before only by way of the read before, which fitted nothing of it:
    /// more lines came in than the window shows, those in between scrolled by unread.
    pub resynced: bool,
    /// It fitted nothing of the frame before and waits for the next read: its lines count later.
    pub pending: bool,
    /// Lines the window shows.
    pub slots: usize,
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
    /// When a fingerprint was last taken (read through the OCR or not): what `unit` and `moved`
    /// tell is known up to then.
    checked: f64,
    /// Fingerprint of the picture last read into the line memory.
    taken_fp: Option<u64>,
    turn: usize,
    /// Last read that showed an EXP line, a pickup, a hit the character took.
    exp_seen: Option<f64>,
    items_seen: Option<f64>,
    hits_seen: Option<f64>,
    /// First sight of each EXP and pickup line finalized lately, and of each new hit line.
    exp_lines: VecDeque<f64>,
    item_lines: VecDeque<f64>,
    hit_lines: VecDeque<f64>,
    last_read: Option<f64>,
    read: Option<Read>,
    /// OCR reads of this window.
    pub ocr_reads: u64,
    /// The OCR lines of the last read.
    raw: Vec<String>,
    /// The lines of each kill of the unit the last read showed nothing but repeats of, so
    /// another such unit cannot be seen (see `repeat_unit`); whether the picture changed since;
    /// and which of its kills the next death not to be seen stands for (they come in turn).
    unit: Option<Vec<Vec<String>>>,
    moved: bool,
    next_kill: usize,
    /// EXP lines read lately, the newest last (see `kills_in`).
    known: VecDeque<String>,
    /// Whether EXP counts from this window (as `ChatWins::settle` chose last), and until when a
    /// pack of monsters dying has it read every tick (see `fast`, `BUSY_KILLS`).
    counting: bool,
    busy_until: f64,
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
            checked: f64::NEG_INFINITY,
            taken_fp: None,
            turn: 0,
            exp_seen: None,
            items_seen: None,
            hits_seen: None,
            exp_lines: VecDeque::new(),
            item_lines: VecDeque::new(),
            hit_lines: VecDeque::new(),
            last_read: None,
            read: None,
            ocr_reads: 0,
            raw: Vec::new(),
            unit: None,
            moved: false,
            next_kill: 0,
            known: VecDeque::new(),
            counting: false,
            busy_until: f64::NEG_INFINITY,
        }
    }

    /// Whether the window shows nothing but repeats of one kill (as far as it was looked at).
    pub fn repeating(&self) -> bool {
        self.unit.is_some() && !self.moved
    }

    /// A small window with EXP lines or hits, or one with hits lately: its lines are soon gone,
    /// so it is read every tick and an unchanged picture again soon.
    fn small_fast(&self, now: f64) -> bool {
        (matches!(self.kind(now), Kind::Exp | Kind::Hits) && self.slots() <= FAST_SLOTS) || self.hits_seen.is_some_and(|t| now - t < LATELY)
    }

    pub fn kind(&self, now: f64) -> Kind {
        let lately = |t: Option<f64>| t.is_some_and(|t| now - t < LATELY);
        if lately(self.exp_seen) {
            Kind::Exp
        } else if lately(self.hits_seen) {
            Kind::Hits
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

    /// Read every tick: a small window (`small_fast`), and the window EXP counts from, however
    /// big, while a pack of monsters dies (`busy_until`): its lines come faster than a read every
    /// 2 s follows (a party's battle log of 12 lines lost some of 20 kills in 2 to 4 s between
    /// two reads). An unchanged picture of a big one is not read again sooner for that: only a
    /// new picture goes through the OCR. Not all the time: every first sight of a line is a
    /// chance for a garbled reading to pass for one more kill.
    fn fast(&self, now: f64) -> bool {
        self.small_fast(now) || (self.counting && now < self.busy_until && self.kind(now) == Kind::Exp)
    }

    /// A pack of monsters dies: read every tick for `BUSY_SECS`, from the next tick on (the read
    /// planned already was set at the slow pace).
    fn busy(&mut self, now: f64) {
        self.busy_until = now + BUSY_SECS;
        self.next_read = self.next_read.min(now + FAST_EVERY);
    }

    /// Seconds between reads.
    pub fn every(&self, now: f64) -> f64 {
        match self.kind(now) {
            _ if self.fast(now) => FAST_EVERY,
            Kind::Exp | Kind::Hits | Kind::Learning => READ_EVERY,
            Kind::Items => ITEM_EVERY,
            Kind::Quiet => QUIET_EVERY,
        }
    }

    /// Seconds an unchanged picture stands before it is read again (at the next scale).
    fn reread(&self, now: f64) -> f64 {
        match self.kind(now) {
            _ if self.small_fast(now) => REREAD_FAST,
            Kind::Learning => 0.0,
            Kind::Exp | Kind::Hits | Kind::Items => REREAD_SLOW,
            Kind::Quiet => f64::INFINITY,
        }
    }

    /// EXP and pickup lines finalized in the last `LATELY` seconds.
    pub fn counts(&self, now: f64) -> (usize, usize) {
        let n = |v: &VecDeque<f64>| v.iter().filter(|t| now - **t < LATELY).count();
        (n(&self.exp_lines), n(&self.item_lines))
    }

    /// New lines of hits the character took in the last `LATELY` seconds.
    pub fn hit_count(&self, now: f64) -> usize {
        self.hit_lines.iter().filter(|t| now - **t < LATELY).count()
    }

    /// The OCR lines of its last read, top first.
    pub fn last_lines(&self) -> &[String] {
        &self.raw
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
    /// lines only from where its count starts), with the repeats of a kill it could not show
    /// (`UpdateOut::estimated`); in a tick without a read but with such repeats, its last lines
    /// and the repeats alone.
    pub exp: Option<(Vec<String>, UpdateOut)>,
    /// Pickups finalized in the pickup window.
    pub items: Vec<(String, u32)>,
    /// Hits the character took, from the new lines of the window that shows them.
    pub hits: Vec<Hit>,
    /// The read of that window this tick, if it was read.
    pub hit_read: Option<HitRead>,
    /// Players the character knocked down, from the new lines of any window (each once).
    pub slain: Vec<String>,
    /// New lines of any window that name an MVP (an announcement of the server, the game's boss
    /// alarm), each once, with what they say (see `mvp::read`).
    pub mvp: Vec<(String, crate::mvp::Sighting)>,
    /// New lines of any window about hiding (Cloaking, Hiding: see `leech::hide_line`), in the
    /// order the windows were read: the name in brackets before one (a party member's), and
    /// whether hidden from then on.
    pub hide: Vec<(Option<String>, bool)>,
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
    /// A battle log with EXP lines whose right end another game window covers, as the last full
    /// scan saw it (`chatbox::find_covered_logs`): it cannot be read.
    pub covered: Option<Rect>,
    exp_src: Option<Source>,
    item_src: Option<Source>,
    hit_src: Option<Source>,
    /// The kill thread's count of monsters seen dying on the client's window, as last given.
    mobs: Option<u64>,
    /// A character in the leech mode (see `leech`): every window is read at least every
    /// `READ_EVERY` seconds, for the lines about its hiding, which the chat shows among the
    /// party's buffs (a window read every `QUIET_EVERY` seconds otherwise).
    watch: bool,
    /// Deaths counted lately whose kills' lines have not shown, oldest first. Each waits
    /// `REPEAT_HOLD` seconds for them.
    deaths: VecDeque<Death>,
    /// Kills whose lines showed while no death waited, when: each takes the next death to come
    /// within `CREDIT_SECS`.
    credits: VecDeque<f64>,
}

/// A monster the kill thread saw dying, waiting for the EXP lines of its kill.
#[derive(Clone, Debug)]
struct Death {
    at: f64,
    /// Whether the window was looked at since its kill's lines would show (`LINES_LAG`), and
    /// the lines of the kill it showed nothing but repeats of then: its kill may have been one
    /// more of those.
    looked: bool,
    unit: Option<Vec<String>>,
}

fn same(a: Rect, b: Rect) -> bool {
    (a.0 - b.0).abs() <= SAME_PX && (a.1 - b.1).abs() <= SAME_PX && (a.2 as i32 - b.2 as i32).abs() <= SAME_PX && (a.3 as i32 - b.3 as i32).abs() <= SAME_PX
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.0 < b.0 + b.2 as i32 && b.0 < a.0 + a.2 as i32 && a.1 < b.1 + b.3 as i32 && b.1 < a.1 + a.3 as i32
}

/// A line with base EXP, as the battle log prints one per kill.
fn base_line(parser: &ExpParser, l: &str) -> bool {
    parser.parse(l).is_some_and(|g| g.base > 0) && !parser.is_ignored(l)
}

/// Kills among new lines: one per base EXP line, and one per job EXP line without a base EXP
/// line right above it (the base line of a kill missed or misread at first sight; the game
/// prints both together). A line read cut short or with a word lost at first sight counts as
/// the EXP line of `known` (lines the window showed lately) it is a fragment of: a kill whose
/// lines are not taken for one would leave its death to be estimated, and count twice once its
/// lines are read in full.
fn kills_in(lines: &[String], parser: &ExpParser, known: &VecDeque<String>) -> usize {
    let mut kills = 0;
    let mut after_base = false;
    for l in lines {
        let g = parser.parse(l).filter(|_| !parser.is_ignored(l)).or_else(|| known.iter().find(|k| crate::lines::fragment_of(l, k)).and_then(|k| parser.parse(k)));
        if g.is_some_and(|g| g.base > 0 || !after_base) {
            kills += 1;
        }
        after_base = g.is_some_and(|g| g.base > 0);
    }
    kills
}

/// The lines of each kill of the unit the window's last frame shows nothing but repeats of: the
/// frame repeats itself with a short period (`LineTracker::repeat`) that holds one base EXP line
/// (one kill), or several where the frame shows the period twice in full. A kill of the same
/// monster (with the same pickup, if any), or the same kills in the same order, add the same
/// lines and leave such a picture unchanged. Each kill runs from its base EXP line to the next
/// one; lines above the first one came after the last kill of the unit before.
fn repeat_unit(lines: &LineTracker, parser: &ExpParser) -> Option<Vec<Vec<String>>> {
    (1..=2 * UNIT_MAX).find_map(|p| {
        let unit = lines.repeat(p)?;
        let starts: Vec<usize> = (0..unit.len()).filter(|&i| base_line(parser, &unit[i])).collect();
        let (&first, &last) = (starts.first()?, starts.last()?);
        if (starts.len() == 1 && p > UNIT_MAX) || (starts.len() > 1 && lines.frame_lines() < 2 * p) {
            return None;
        }
        let mut kills: Vec<Vec<String>> = starts.windows(2).map(|w| unit[w[0]..w[1]].to_vec()).collect();
        kills.push(unit[last..].iter().chain(&unit[..first]).cloned().collect());
        Some(kills)
    })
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

    /// The windows (by `ChatWin::id`) EXP and pickups count from.
    pub fn sources(&self) -> (Option<u64>, Option<u64>) {
        (self.exp_src.map(|s| s.id), self.item_src.map(|s| s.id))
    }

    /// The window the hits come from.
    pub fn hit_source(&self) -> Option<u64> {
        self.hit_src.map(|s| s.id)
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

    /// The last read in any window that showed an EXP line or an item line: the battle log is
    /// read. A character at the highest level gets no EXP lines; its item lines still show.
    pub fn log_seen(&self) -> Option<f64> {
        self.wins.iter().flat_map(|w| [w.exp_seen, w.items_seen]).flatten().max_by(f64::total_cmp)
    }

    /// The window repeated kills are looked for in: the one EXP counts from; while none does
    /// (or it is gone), the first one with EXP lines that shows nothing but repeats of one kill
    /// (a window that only ever showed such repeats never had a line to count).
    fn repeat_window(&self, now: f64) -> Option<usize> {
        self.exp_src
            .and_then(|s| self.wins.iter().position(|w| w.id == s.id))
            .or_else(|| self.wins.iter().position(|w| w.unit.is_some() && w.kind(now) == Kind::Exp))
    }

    /// Takes the kill thread's count of monsters seen dying on the client's window
    /// (`killwatch::WinKills::died`, `None` while it has none), once per tick before the windows
    /// are read. Not the count of monsters hit: a monster hit and left alive, or one that dies
    /// only after a long fight, would stand for a kill too early or for none at all. Each new
    /// death waits for the EXP lines of its kill: the lines of each new kill the window EXP
    /// counts from shows take one death off. A death left after `REPEAT_HOLD` seconds, when the
    /// window was looked at again after that, was most likely one more kill the window could
    /// not show if the window showed nothing but repeats of one kill when first looked at after
    /// it: `settle` hands it out as that kill's lines again, estimated. Kills whose lines do
    /// show (another monster, a pickup after it) count from their lines only; deaths whose
    /// lines were missed add nothing while the window shows other lines.
    pub fn mob_kills(&mut self, now: f64, died: Option<u64>) {
        let new = match (died, self.mobs) {
            (Some(t), Some(seen)) => t.saturating_sub(seen),
            _ => 0,
        };
        if died.is_some() {
            self.mobs = died;
        }
        if new >= BUSY_KILLS as u64 {
            for w in self.wins.iter_mut().filter(|w| w.counting) {
                w.busy(now);
            }
        }
        self.credits.retain(|t| now - t <= CREDIT_SECS);
        for _ in 0..new {
            if self.credits.pop_front().is_none() {
                self.deaths.push_back(Death { at: now, looked: false, unit: None });
            }
        }
    }

    /// Reads every window at least every `READ_EVERY` seconds while `on` (a leech, see `watch`),
    /// from now on.
    pub fn watch(&mut self, on: bool, now: f64) {
        if on && !self.watch {
            for w in &mut self.wins {
                w.next_read = w.next_read.min(now);
            }
        }
        self.watch = on;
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
        let every = w.every(now);
        w.next_read = now + if self.watch { every.min(READ_EVERY) } else { every };
        // Fewer lines than before read the newest of the same lines: the line memory follows.
        let slots = match w.kind(now) {
            Kind::Exp | Kind::Hits => EXP_SLOTS,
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
        w.checked = now;
        if w.fp == Some(fp) {
            // A reading that fitted nothing of the frame before (`LineTracker::unsure`) waits for
            // another one: at once. A pack killed in one go brings a picture of nothing but new
            // lines, and it waited 6 s for its second reading in a big window, its kills taken
            // for none of the monsters seen dying meanwhile.
            let wait = if w.lines.unsure() { 0.0 } else { w.reread(now) };
            if w.fp_reads >= MAX_READS || now - w.fp_at < wait {
                return None;
            }
            w.fp_reads += 1;
        } else {
            w.fp = Some(fp);
            w.fp_reads = 1;
            // Something changed: whether it still shows only repeats, its read tells.
            w.moved = true;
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
        // The same pixels as the last read: the same lines read again; other pixels: news.
        let picture = if w.fp.is_some() && w.taken_fp == w.fp { Picture::Same } else { Picture::Changed };
        w.taken_fp = w.fp;
        let resyncs = w.lines.resyncs;
        let out = w.lines.read(&raw, now, picture);
        let (resynced, pending) = (w.lines.resyncs > resyncs, w.lines.unsure());
        let unit = repeat_unit(&w.lines, parser);
        if unit != w.unit {
            w.next_kill = 0;
        }
        w.unit = unit;
        w.moved = false;
        w.raw = raw.clone();
        let kills = kills_in(&out.fresh, parser, &w.known);
        if w.counting && (kills >= BUSY_KILLS || w.lines.unsure()) {
            w.busy(now);
        }
        let hits: Vec<Hit> = out.fresh.iter().filter_map(|l| parse_hit(l)).collect();
        let slain: Vec<String> = out.fresh.iter().filter_map(|l| parse_slain(l)).collect();
        let mvp: Vec<(String, crate::mvp::Sighting)> = out.fresh.iter().filter_map(|l| crate::mvp::read(l).map(|s| (l.clone(), s))).collect();
        let hide: Vec<(Option<String>, bool)> = out.fresh.iter().filter_map(|l| crate::leech::hide_line(l)).collect();
        if !hits.is_empty() {
            w.hits_seen = Some(now);
            w.hit_lines.extend(std::iter::repeat_n(now, hits.len()));
        }
        while w.hit_lines.front().is_some_and(|t| now - *t >= LATELY) {
            w.hit_lines.pop_front();
        }
        for l in raw.iter().filter(|l| parser.parse(l).is_some() && !parser.is_ignored(l)) {
            if !w.known.contains(l) {
                w.known.push_back(l.clone());
                if w.known.len() > KNOWN_LINES {
                    w.known.pop_front();
                }
            }
        }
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
        w.read = Some(Read { raw, out, kinds, kills, hits, slain, mvp, hide, resynced, pending });
    }

    /// Chooses the windows EXP and pickups count from and hands out what they brought this tick.
    pub fn settle(&mut self, now: f64) -> ChatTick {
        self.exp_src = choose(&self.wins, self.exp_src, now, |w| w.counts(now).0);
        self.item_src = choose(&self.wins, self.item_src, now, |w| w.counts(now).1);
        self.hit_src = choose(&self.wins, self.hit_src, now, |w| w.hit_count(now));
        for w in &mut self.wins {
            w.counting = self.exp_src.is_some_and(|s| s.id == w.id);
        }
        // Kills whose lines showed this tick: in the window repeats are looked for in; without
        // one, in the window that showed most (windows with battle messages show the same kills).
        let counting = self.repeat_window(now).map(|i| self.wins[i].id);
        let mut kills = 0;
        let mut tick = ChatTick::default();
        for w in &mut self.wins {
            let Some(Read { raw, mut out, kinds, kills: k, hits, slain, mvp, hide, resynced, pending }) = w.read.take() else { continue };
            tick.hide.extend(hide);
            // The chat and the battle log may both show an announcement: each once.
            for (line, s) in mvp {
                if !tick.mvp.iter().any(|(l, _)| crate::lootmap::key(l) == crate::lootmap::key(&line)) {
                    tick.mvp.push((line, s));
                }
            }
            // A kill may show in more than one window (battle log and chat): each player once.
            for v in slain {
                if !tick.slain.iter().any(|t| crate::lootmap::key(t) == crate::lootmap::key(&v)) {
                    tick.slain.push(v);
                }
            }
            kills = match counting {
                Some(id) if id == w.id => k,
                Some(_) => kills,
                None => kills.max(k),
            };
            tick.read = true;
            if let Some(src) = self.hit_src.as_mut().filter(|s| s.id == w.id) {
                src.last_read = w.last_read;
                if now >= src.from {
                    tick.hits.extend(hits);
                    tick.hit_read = Some(HitRead { fresh: out.fresh.clone(), resynced, pending, slots: w.slots() });
                }
            }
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
        self.settle_deaths(now, kills, &mut tick);
        tick
    }

    /// Takes `kills` whose lines showed this tick off the waiting deaths (see `mob_kills`), and
    /// hands out the deaths that waited `REPEAT_HOLD` seconds, once the window EXP counts from
    /// was looked at after that, if the first look at it after the death's lines would show
    /// found nothing but repeats of one kill (or of a few in turn): each one more such kill,
    /// estimated. They come with the read of that window; without one this tick, with its last
    /// lines. A window that only ever showed repeats counts EXP from then on.
    fn settle_deaths(&mut self, now: f64, kills: usize, tick: &mut ChatTick) {
        // A kill's lines take the newest death of the last `CREDIT_SECS` that no look found the
        // window repeating after (its own: the lines show with the death, so a look after it
        // sees them), else the next to come. A death a look found the window repeating after is
        // one more kill it could not show, though another monster's lines may come after it;
        // an older one is another kill's.
        for _ in 0..kills {
            match self.deaths.iter().rposition(|d| d.unit.is_none() && now - d.at <= CREDIT_SECS) {
                Some(k) => {
                    self.deaths.remove(k);
                }
                None => self.credits.push_back(now),
            }
        }
        let win = self.repeat_window(now);
        // What the first look after a death's lines would show found: whether the window could
        // not show its kill. Not what it shows later: a pickup after a kill the window could not
        // show changes its picture, and the next kills show again; and a picture that repeats
        // only later tells nothing about that kill.
        // Not while its last reading waits for another one (`LineTracker::unsure`): what the
        // window shows is not known then, and a death looked at so would never stand for a kill.
        if let Some(w) = win.map(|i| &mut self.wins[i]).filter(|w| !w.lines.unsure()) {
            let repeating = w.repeating();
            let kills = w.unit.as_deref().unwrap_or_default();
            for d in self.deaths.iter_mut().filter(|d| !d.looked && w.checked >= d.at + LINES_LAG) {
                d.looked = true;
                if repeating && !kills.is_empty() {
                    d.unit = Some(kills[w.next_kill % kills.len()].clone());
                    w.next_kill += 1;
                }
            }
        }
        let mut kills = Vec::new();
        while let Some(d) = self.deaths.front() {
            let looked = win.is_some_and(|i| self.wins[i].checked >= d.at + REPEAT_HOLD);
            if !looked && now - d.at < REPEAT_HOLD + STALE_SECS {
                break;
            }
            let d = self.deaths.pop_front().expect("front");
            if looked {
                kills.extend(d.unit.map(|u| (d.at, u)));
            }
        }
        if kills.is_empty() {
            return;
        }
        let Some(i) = win else { return };
        let w = &mut self.wins[i];
        // Kills come in: the window delivers EXP, although its picture stands still.
        w.exp_seen = Some(now);
        if self.exp_src.map_or(true, |s| s.id != w.id) {
            let from = self.exp_src.and_then(|s| s.last_read).map_or(f64::NEG_INFINITY, |t| t + w.every(now));
            self.exp_src = Some(Source { id: w.id, from, last_read: w.last_read });
        }
        let estimated = kills.into_iter().flat_map(|(at, unit)| unit.into_iter().map(move |l| Finalized { id: 0, readings: vec![l], first_seen: at }));
        match &mut tick.exp {
            Some((_, out)) => out.estimated.extend(estimated),
            None => tick.exp = Some((w.raw.clone(), UpdateOut { estimated: estimated.collect(), ..UpdateOut::default() })),
        }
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
                let rep = if w.repeating() { " Wiederholung" } else { "" };
                let hits = if self.hit_src.is_some_and(|s| s.id == w.id) { " Treffer" } else { "" };
                format!("{:?} {:?}{}{}{} exp={} items={} treffer={} ocr={}", w.rect, w.kind(now), role(w), hits, rep, e, i, w.hit_count(now), w.ocr_reads)
            })
            .collect();
        let waiting = self.deaths.iter().filter(|d| d.unit.is_some()).count();
        format!("[{}] Monster gestorben={:?} wartend={}/{} vorgemerkt={}", parts.join("; "), self.mobs, waiting, self.deaths.len(), self.credits.len())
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

    /// The battle log of a party at Clock Tower B4F (580 x 181, 12 lines, as on the user's
    /// clients on 21.11.2026): a few kills of other monsters, then a pack of 20 monsters of one
    /// kind killed within `spread` seconds, each kill one line ("24308' EXP received") or, with
    /// `job`, two. What the windows count of it, ticks every 0.75 s.
    fn pack_counted(spread: f64, job: bool, mixed: bool, deaths: bool) -> (u64, u64) {
        const PARTY_LOG: Rect = (4, 1235, 580, 181);
        let p = parser();
        let mut s = Screen::default();
        let put = |s: &mut Screen, b: u64| {
            if job {
                kill(s, PARTY_LOG, b);
            } else {
                s.push(PARTY_LOG, format!("{b}' EXP received"));
            }
        };
        for b in [10806, 17609, 24308, 10806, 17609, 24308] {
            put(&mut s, b);
            s.push(PARTY_LOG, "You got Witch Standard (1).");
        }
        let mut events: Vec<(f64, u64)> = vec![(10.0, 17609), (13.0, 10806), (16.0, 17609)];
        // Clock Tower B4F's monsters as they come, or one kind.
        let kinds = [24308, 17609, 24308, 10806, 31275, 24308, 24308, 17609, 10806, 24308, 31275, 17609, 24308, 10806, 24308, 24308, 31275, 17609, 24308, 10806];
        events.extend((0..20).map(|i| (20.0 + spread * i as f64 / 19.0, if mixed { kinds[i] } else { 24308 })));
        let want = events.iter().map(|e| e.1).sum();
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[PARTY_LOG], |_| None);
        let (mut total, mut died) = (0, 0);
        for k in 0..100 {
            let now = k as f64 * 0.75;
            while events.first().is_some_and(|e| e.0 <= now) {
                put(&mut s, events.remove(0).1);
                died += 1;
            }
            // The kill thread's count of monsters seen dying, where it sees them.
            cw.mob_kills(now, deaths.then_some(died));
            let t = tick(&mut cw, &s, now, &p).0;
            total += base(&t, &p) + t.exp.as_ref().map_or(0, |(_, out)| out.estimated.iter().filter_map(|f| vote(&p, &f.readings)).map(|g| g.base).sum::<u64>());
        }
        (total, want)
    }

    /// A pack killed within a few seconds: every kill counts. Where it is one kind of monster,
    /// its lines all alike, the window shows only so many of them; the others count from the
    /// monsters the kill thread saw dying.
    #[test]
    fn a_pack_killed_within_seconds_counts_every_kill() {
        let mut table = Vec::new();
        for (mixed, deaths) in [(true, false), (false, false), (false, true)] {
            for job in [false, true] {
                for spread in [0.0, 1.0, 2.0, 3.0, 4.0, 6.0, 10.0] {
                    let (got, want) = pack_counted(spread, job, mixed, deaths);
                    let what = format!("{} {} {}", if mixed { "gemischt " } else { "eine Art " }, if deaths { "mit Toden " } else { "ohne Tode " }, if job { "Base+Job" } else { "Base    " });
                    table.push(format!("{what} {spread:>4.1} s: {got} von {want} ({:.1} Kills fehlen)", (want as f64 - got as f64) / 24308.0));
                }
            }
        }
        eprintln!("{}", table.join("\n"));
        // Measured before 1.3.301: one kind with every death seen lost 10 kills (15 with job
        // lines) killed in one go, and the mixed pack needed 6 s (10 s). A mixed pack faster
        // than that still loses what scrolls by before the first read sees it coming.
        let mut checks: Vec<(f64, bool, bool, bool)> = [0.0, 1.0, 2.0, 3.0, 10.0].iter().flat_map(|&s| [(s, false, false, true), (s, true, false, true)]).collect();
        checks.extend([(2.0, false, true, false), (6.0, false, true, false), (10.0, false, true, false), (10.0, true, true, false)]);
        for (spread, job, mixed, deaths) in checks {
            let (got, want) = pack_counted(spread, job, mixed, deaths);
            assert_eq!(got, want, "{spread} s, Job-Zeilen {job}, gemischt {mixed}, Tode {deaths}\n{}", table.join("\n"));
        }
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

    /// The battle log shows the damage the character takes and deals beside its EXP, and so does
    /// the chat: each hit goes out once, at first sight, from one window; the EXP counts as
    /// before; both windows are read every tick, the big chat too.
    #[test]
    fn hits_go_out_once_from_one_window() {
        let p = parser();
        let mut s = Screen::default();
        for r in [LOG, CHAT] {
            kill(&mut s, r, 5970);
        }
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[LOG, CHAT], |_| None);
        let (mut now, mut total, mut hits) = (0.0, 0, Vec::new());
        let ticks = |cw: &mut ChatWins, s: &Screen, now: &mut f64, total: &mut u64, hits: &mut Vec<Hit>| {
            for _ in 0..8 {
                *now += 0.75;
                let (t, _) = tick(cw, s, *now, &p);
                *total += base(&t, &p);
                hits.extend(t.hits);
            }
        };
        ticks(&mut cw, &s, &mut now, &mut total, &mut hits);
        for (r, l) in [(LOG, "[High Orc] inflicted '512' damage."), (CHAT, "[High Orc] inflicted '512' damage.")] {
            s.push(r, l);
        }
        ticks(&mut cw, &s, &mut now, &mut total, &mut hits);
        for r in [LOG, CHAT] {
            s.push(r, "[General Orc] inflicted '1,750' damage.");
            kill(&mut s, r, 2099);
            s.push(r, "[High Orc] received '800' damage.");
        }
        ticks(&mut cw, &s, &mut now, &mut total, &mut hits);
        let hit = |monster: &str, dmg: u32, taken: bool| Hit { monster: monster.into(), dmg, taken };
        assert_eq!(hits, vec![hit("High Orc", 512, true), hit("General Orc", 1750, true), hit("High Orc", 800, false)]);
        assert_eq!(total, 2099);
        assert_eq!((cw.wins[0].every(now), cw.wins[1].every(now)), (FAST_EVERY, FAST_EVERY));
        assert!(cw.wins[1].slots() > FAST_SLOTS);
    }

    /// The window the hits come from hands on each read's new lines (for the sample of the damage
    /// per second, `diagreport::REASON_DPS`), and tells when a burst of lines ran past it: the
    /// read that fits nothing of the frame before waits, the next one finds it again over it.
    #[test]
    fn the_hit_window_tells_its_new_lines_and_a_burst_that_ran_past() {
        let p = parser();
        let mut s = Screen::default();
        kill(&mut s, LOG, 5970);
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[LOG], |_| None);
        let mut now = 0.0;
        let mut reads: Vec<HitRead> = Vec::new();
        let step = |cw: &mut ChatWins, s: &Screen, now: &mut f64, reads: &mut Vec<HitRead>| {
            for _ in 0..4 {
                *now += 0.75;
                reads.extend(tick(cw, s, *now, &p).0.hit_read);
            }
        };
        step(&mut cw, &s, &mut now, &mut reads);
        s.push(LOG, "[Alarm] received '55,123' damage.");
        s.push(LOG, "[Alarm] received '54,980' damage.");
        step(&mut cw, &s, &mut now, &mut reads);
        let fresh: Vec<&String> = reads.iter().flat_map(|r| &r.fresh).collect();
        assert_eq!(fresh, ["[Alarm] received '55,123' damage.", "[Alarm] received '54,980' damage."]);
        assert!(reads.iter().all(|r| !r.resynced && !r.pending && r.slots == cw.wins[0].slots()));
        // A burst of more lines than the window shows between two reads.
        reads.clear();
        for k in 0..2 * cw.wins[0].slots() {
            s.push(LOG, format!("[Clock] received '{}' damage.", 40_000 + 137 * k));
        }
        step(&mut cw, &s, &mut now, &mut reads);
        assert!(reads.iter().any(|r| r.pending && r.fresh.is_empty()), "{reads:?}");
        let found = reads.iter().find(|r| r.resynced).expect("found again");
        assert_eq!(found.fresh.len(), cw.wins[0].slots(), "only what the window shows of the burst");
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

    /// A German client's chat (I-Farm-Everything, 17.10.2026): its pickups count, under the
    /// items' English names, and other players' finds do not.
    #[test]
    fn pickups_from_the_chat_of_a_german_client() {
        let p = parser();
        let mut s = Screen::default();
        for k in 0..16 {
            s.push(CHAT, format!("von Knechtus_Maximus Segen-Status aufgehoben. {k}"));
        }
        kill(&mut s, LOG, 100);
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[CHAT, LOG], |_| None);
        let (mut items, mut now) = (Vec::new(), 0.0);
        for k in 0..120 {
            if k % 3 == 1 {
                kill(&mut s, LOG, 3066);
            }
            if k % 7 == 3 {
                s.push(CHAT, format!("[Rpm**] hat '[Kostüm] Hörner des Major Uros (Gebunden)' von [Minorous] erhalten. {k}"));
            }
            if k % 20 == 10 {
                s.push(CHAT, format!("{} x {} erhalten", if k % 40 == 10 { "Hochrangiges Zeichen des Felsenzwergs" } else { "Flügel einer Fliege" }, 1 + k % 2));
            }
            for _ in 0..3 {
                now += 0.75;
                items.extend(tick(&mut cw, &s, now, &p).0.items);
            }
        }
        for _ in 0..8 {
            now += 0.75;
            items.extend(tick(&mut cw, &s, now, &p).0.items);
        }
        let want: Vec<(String, u32)> =
            (0..120).filter(|k| k % 20 == 10).map(|k| ((if k % 40 == 10 { "Advanced Boulder Dwarf Token" } else { "Fly Wing" }).to_string(), 1 + k as u32 % 2)).collect();
        assert_eq!(items, want);
        assert_eq!(cw.item_window().map(|w| w.rect), Some(CHAT));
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

    /// What happens in a window: a monster seen dying, a kill's two lines, another line, a game
    /// window over the chat (the OCR reads its text instead) or none.
    enum Ev {
        Death,
        Kill(u64),
        Line(&'static str),
        Cover(Option<&'static [&'static str]>),
    }

    /// A game client: its screen, the kill thread's count of monsters seen dying, the time.
    struct Game {
        s: Screen,
        died: u64,
        now: f64,
        cover: Option<&'static [&'static str]>,
    }

    impl Game {
        fn new(died: u64) -> Self {
            Self { s: Screen::default(), died, now: 0.0, cover: None }
        }

        /// Plays `events` (seconds from now) in window `r`, the engine ticking every 0.75 s with
        /// the count of deaths handed over first, for `secs` seconds. Returns the base EXP read
        /// and estimated, and the job EXP estimated.
        fn play(&mut self, cw: &mut ChatWins, r: Rect, events: &[(f64, Ev)], secs: f64, p: &ExpParser) -> (u64, u64, u64) {
            let (t0, mut next, mut read, mut est, mut est_job) = (self.now, 0, 0, 0, 0);
            while self.now < t0 + secs {
                self.now += 0.75;
                while next < events.len() && t0 + events[next].0 <= self.now {
                    match events[next].1 {
                        Ev::Death => self.died += 1,
                        Ev::Kill(b) => kill(&mut self.s, r, b),
                        Ev::Line(l) => self.s.push(r, l),
                        Ev::Cover(c) => self.cover = c,
                    }
                    next += 1;
                }
                cw.mob_kills(self.now, Some(self.died));
                for i in cw.due(self.now) {
                    let plan = cw.plan(i, self.now);
                    let lines = match self.cover {
                        Some(c) => c.iter().map(|l| l.to_string()).collect(),
                        None => self.s.shown(plan.rect, plan.slots),
                    };
                    if cw.want_ocr(i, hash(&lines), self.now).is_some() {
                        cw.take(i, self.now, lines, p);
                    }
                }
                let t = cw.settle(self.now);
                read += base(&t, p);
                for g in t.exp.iter().flat_map(|(_, out)| out.estimated.iter().filter_map(|f| vote(p, &f.readings))) {
                    est += g.base;
                    est_job += g.job;
                }
            }
            (read, est, est_job)
        }
    }

    /// A battle log of five lines that already shows nothing but one kill again and again.
    fn repeating_log(p: &ExpParser) -> (Game, ChatWins) {
        let mut g = Game::new(40);
        for _ in 0..3 {
            kill(&mut g.s, LOG, 1056);
        }
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[LOG], |_| None);
        assert_eq!(g.play(&mut cw, LOG, &[], 10.0, p), (0, 0, 0));
        assert!(cw.wins[0].repeating());
        (g, cw)
    }

    #[test]
    fn kills_the_window_cannot_show_count_from_the_deaths() {
        // Grindwatch started in the middle of a hunt of one monster without loot: no kill ever
        // changes the picture, the window never had a line to count.
        let p = parser();
        let (mut g, mut cw) = repeating_log(&p);
        let events: Vec<(f64, Ev)> = (0..10).flat_map(|k| [(k as f64 * 4.0 + 1.5, Ev::Kill(1056)), (k as f64 * 4.0 + 1.8, Ev::Death)]).collect();
        let (read, est, job) = g.play(&mut cw, LOG, &events, 60.0, &p);
        assert_eq!((read, est, job), (0, 10 * 1056, 10 * 211));
        assert_eq!(cw.exp_window().map(|w| w.rect), Some(LOG), "zählt jetzt aus diesem Fenster");
        assert!(cw.exp_seen().is_some_and(|t| g.now - t < 15.0), "liefert EXP, obwohl das Bild steht");
    }

    #[test]
    fn a_kill_that_shows_counts_once() {
        // One more of the same kill (not to be seen), then another monster and the first one
        // again (both seen): only the first is estimated. The kill thread sees the second
        // death a moment after its lines were read, the third one long before.
        let p = parser();
        let (mut g, mut cw) = repeating_log(&p);
        let events = [(1.5, Ev::Kill(1056)), (1.8, Ev::Death), (6.5, Ev::Kill(2099)), (9.5, Ev::Death), (10.0, Ev::Death), (14.0, Ev::Kill(1056))];
        let (read, est, _) = g.play(&mut cw, LOG, &events, 40.0, &p);
        assert_eq!((read, est), (2099 + 1056, 1056));
        assert!(!cw.wins[0].repeating());
    }

    #[test]
    fn a_pickup_after_a_repeat_counts_once() {
        // The repeat cannot be seen, the pickup after it changes the picture: the next kill
        // shows, and only the repeat is estimated.
        let p = parser();
        let (mut g, mut cw) = repeating_log(&p);
        let events = [(1.5, Ev::Kill(1056)), (1.6, Ev::Death), (2.5, Ev::Line("You got Jellopy (1).")), (7.5, Ev::Kill(1056)), (8.0, Ev::Death)];
        let (read, est, _) = g.play(&mut cw, LOG, &events, 40.0, &p);
        assert_eq!((read, est), (1056, 1056));
    }

    #[test]
    fn deaths_add_nothing_while_kills_show() {
        // Kills of different monsters, the kill thread seeing each death a moment before or
        // after its lines show, and now and then a monster dying that gave no EXP line (another
        // player's): the lines count, the deaths add nothing.
        let p = parser();
        let mut g = Game::new(0);
        kill(&mut g.s, LOG, 100);
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[LOG], |_| None);
        g.play(&mut cw, LOG, &[], 5.0, &p);
        let vals = [5970, 5917, 2099, 837, 3449];
        let mut events = Vec::new();
        for k in 0..40 {
            let t = k as f64 * 4.0;
            events.push((t + 1.5, Ev::Kill(vals[k % vals.len()])));
            events.push((t + [0.2, 1.4, 2.4][k % 3], Ev::Death));
            if k % 7 == 3 {
                events.push((t + 3.0, Ev::Death));
            }
        }
        events.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (read, est, _) = g.play(&mut cw, LOG, &events, 180.0, &p);
        assert_eq!((read, est), ((0..40).map(|k| vals[k % vals.len()]).sum(), 0));
    }

    #[test]
    fn a_long_fight_after_a_repeat_counts_once() {
        // Another monster dies after a fight of 15 s, its lines show with its death: read, not
        // estimated, and nothing else either.
        let p = parser();
        let (mut g, mut cw) = repeating_log(&p);
        let events = [(15.0, Ev::Kill(2099)), (15.3, Ev::Death)];
        assert_eq!(g.play(&mut cw, LOG, &events, 40.0, &p), (2099, 0, 0));
    }

    #[test]
    fn a_window_over_the_chat_hides_no_kills_to_estimate() {
        // The inventory over the battle log while two other monsters die: its reading fits
        // nowhere, so the window shows no repeat, and the kills count from their lines once it
        // is gone.
        const INVENTORY: &[&str] = &["Inventory", "Item Etc Equip", "Jellopy 12", "Fluff 3", "Weight 1200 / 4300"];
        let p = parser();
        let (mut g, mut cw) = repeating_log(&p);
        let events = [(1.0, Ev::Cover(Some(INVENTORY))), (4.0, Ev::Kill(2099)), (4.2, Ev::Death), (9.0, Ev::Kill(2099)), (9.2, Ev::Death), (18.0, Ev::Cover(None))];
        assert_eq!(g.play(&mut cw, LOG, &events, 40.0, &p), (2 * 2099, 0, 0));
    }

    #[test]
    fn deaths_while_the_window_is_not_looked_at_are_dropped() {
        // The engine stops reading the window (the client minimized) while monsters die: what
        // the window showed then is not known, nothing is estimated.
        let p = parser();
        let (mut g, mut cw) = repeating_log(&p);
        g.died += 3;
        cw.mob_kills(g.now + 0.75, Some(g.died));
        cw.settle(g.now + 0.75);
        assert!(cw.settle(g.now + 60.0).exp.is_none());
        assert_eq!(g.play(&mut cw, LOG, &[], 30.0, &p), (0, 0, 0));
    }

    #[test]
    fn standing_still_by_a_repeating_window_adds_nothing() {
        // Half an hour away from the keyboard: the picture stays, no monster dies.
        let p = parser();
        let (mut g, mut cw) = repeating_log(&p);
        let seen = cw.exp_seen();
        assert_eq!(g.play(&mut cw, LOG, &[], 1800.0, &p), (0, 0, 0));
        assert_eq!(cw.exp_seen(), seen, "keine EXP mehr gesehen");
    }

    #[test]
    fn a_battle_log_with_item_lines_only_is_read() {
        // Holycashcow at the highest level on 08.12.2026: no EXP lines, its pickups still show.
        let p = parser();
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[LOG], |_| None);
        assert_eq!(cw.log_seen(), None);
        cw.take(0, 5.0, vec!["You got WitchStar (1).".to_string()], &p);
        assert_eq!(cw.exp_seen(), None);
        assert_eq!(cw.log_seen(), Some(5.0));
    }

    #[test]
    fn two_monsters_in_turn_are_estimated_in_turn() {
        // The chat (ten lines read) shows two monsters killed in turn, five times each: another
        // pair between two reads leaves it as it is. Each death passes for the next kill of the
        // pair.
        let p = parser();
        let mut g = Game::new(0);
        for _ in 0..5 {
            kill(&mut g.s, CHAT, 2099);
            kill(&mut g.s, CHAT, 1056);
        }
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[CHAT], |_| None);
        assert_eq!(g.play(&mut cw, CHAT, &[], 20.0, &p), (0, 0, 0));
        assert!(cw.wins[0].repeating());
        let events: Vec<(f64, Ev)> = (0..4)
            .flat_map(|k| {
                let t = k as f64 * 8.0;
                [(t + 1.5, Ev::Kill(2099)), (t + 1.5, Ev::Kill(1056)), (t + 1.6, Ev::Death), (t + 1.6, Ev::Death)]
            })
            .collect();
        let (read, est, _) = g.play(&mut cw, CHAT, &events, 60.0, &p);
        assert_eq!((read, est), (0, 4 * (2099 + 1056)));
    }

    #[test]
    fn one_line_per_kill_repeated_counts_from_the_deaths() {
        // NinaAckermann (18.10.2026, Geffen Field): Job Lv. 50, so a kill prints only its base
        // line; her battle log shows three lines, all "1817' EXP received", a kill every 6.4 s.
        // No kill changes the picture: each death the kill thread sees stands for one.
        let p = parser();
        const NINA: Rect = (4, 840, 580, 55);
        let mut g = Game::new(0);
        for _ in 0..3 {
            g.s.push(NINA, "1817' EXP received");
        }
        let mut cw = ChatWins::default();
        cw.scan(0.0, &[NINA], |_| None);
        assert_eq!(g.play(&mut cw, NINA, &[], 10.0, &p), (0, 0, 0));
        assert!(cw.wins[0].repeating());
        let events: Vec<(f64, Ev)> = (0..50).flat_map(|k| [(k as f64 * 6.4 + 1.5, Ev::Line("1817' EXP received")), (k as f64 * 6.4 + 1.8, Ev::Death)]).collect();
        assert_eq!(g.play(&mut cw, NINA, &events, 340.0, &p), (0, 50 * 1817, 0));
        // Kills whose monsters the kill thread does not see die (behind a window) add nothing:
        // the picture stays as it is.
        let events: Vec<(f64, Ev)> = (0..20).map(|k| (k as f64 * 6.4 + 1.5, Ev::Line("1817' EXP received"))).collect();
        assert_eq!(g.play(&mut cw, NINA, &events, 140.0, &p), (0, 0, 0));
    }

    #[test]
    fn a_kill_read_cut_short_at_first_sight_is_a_kill() {
        // Its lines first read with something over them: fragments of lines the window showed.
        let p = parser();
        let known: VecDeque<String> = ["2099' EXP received", "'399' Job EXP received", "1056' EXP received", "'211' Job EXP received"].iter().map(|l| l.to_string()).collect();
        let lines = |v: &[&str]| v.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        assert_eq!(kills_in(&lines(&["2099' E", "'399' Job EXP received"]), &p, &known), 1);
        assert_eq!(kills_in(&lines(&["1056", "'211' J"]), &p, &known), 1);
        assert_eq!(kills_in(&lines(&["1056' received", "'211' Job received"]), &p, &known), 1);
        assert_eq!(kills_in(&lines(&["Weight 10 / Price 2,000z", "You got Jellopy (1)."]), &p, &known), 0);
        assert_eq!(kills_in(&lines(&["837' E"]), &p, &known), 0, "keine bekannte Zeile");
    }
}
