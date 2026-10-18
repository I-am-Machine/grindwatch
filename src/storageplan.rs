//! Plans the storage runs: when to empty which inventories so that the player has to come to
//! the PC as rarely as possible, and never while asleep.
//!
//! Every hunting character's inventory fills at its own rate and counts as full at the
//! autohunt's limit. A run is due at the latest when the first inventory gets full. At a run any
//! set of characters can be emptied; an emptied inventory fills again from what it keeps after
//! storage. The planner searches the choices run by run over the next day and picks the plan
//! with the fewest runs, then the fewest inventories to empty. At each run it compares emptying
//! only the full ones, the full ones with each further one in the order they get full (the plain
//! rule takes every one that would otherwise force an earlier next run), and everyone at once,
//! which puts all characters on the same rhythm.
//!
//! Sleep: no run falls into the night. A run that would be due at night happens right before
//! going to bed instead, and empties everyone who would otherwise be full before getting up;
//! whoever fills up faster than the night lasts is named.
//!
//! Each run comes with a time window: emptying anywhere in it gives no more runs over the day.

/// One hunting character's inventory, in seconds from now.
#[derive(Clone, Debug, PartialEq)]
pub struct Inventory {
    pub name: String,
    /// Seconds until it is full (0: full already).
    pub full_in: f64,
    /// Seconds an emptied inventory takes to fill up again.
    pub refill: f64,
    /// Weight share now (0..1), for the messages.
    pub share: f64,
}

/// One storage run, in seconds from now: empty `chars` between `from` and `until`.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub from: f64,
    pub until: f64,
    pub chars: Vec<String>,
    /// All hunting characters are emptied to start a common rhythm.
    pub everyone: bool,
    /// The last run before going to bed, or before a War of Emperium.
    pub before_sleep: bool,
    pub before_woe: bool,
    /// The last run before a time away from the PC (work, out).
    pub before_away: bool,
    /// Characters that will still be full before getting up or before the WoE is over (they
    /// fill faster than the break lasts), with seconds from now.
    pub full_at_night: Vec<(String, f64)>,
}

impl Run {
    /// "Inventar" for one character, "Inventare" for more, for the texts about the run (in the
    /// player's language, with the article where the language needs one: "the inventory").
    pub fn inventories(&self) -> &'static str {
        if self.chars.len() == 1 {
            crate::tr!("Inventar")
        } else {
            crate::tr!("Inventare")
        }
    }
}

/// Inventories full within this much of the run count as full at it.
const SAME_RUN: f64 = 60.0;
/// The plan looks this far ahead.
pub const HORIZON: f64 = 36.0 * 3600.0;
/// Longest window offered before the deadline.
const MAX_WINDOW: f64 = 3.0 * 3600.0;
/// Runs searched with all choices (deeper runs are counted with the plain rule).
const MAX_DEPTH: usize = 6;

/// A time without storage runs, in seconds from now: the night, or a War of Emperium. A run due
/// in it comes right before it (for a WoE in the hour before), or by `resume` after it (for a
/// WoE within half an hour after its end).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub start: f64,
    pub end: f64,
    pub resume: f64,
    pub woe: bool,
    /// A time away from the PC set by the player (work, out); like a night otherwise.
    pub away: bool,
}

/// One weekly War of Emperium in server time (UTC): weekday (0 = Monday), start and end in
/// minutes after midnight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Woe {
    pub weekday: u32,
    pub start_min: u32,
    pub end_min: u32,
}

/// The run before a WoE comes in the hour before it; the one after it within half an hour.
pub const WOE_BEFORE: f64 = 3600.0;
pub const WOE_AFTER: f64 = 1800.0;

/// Ragnarok Zero Global's War of Emperium, every Wednesday and Sunday (official schedule, UTC):
/// EU 19:00 to 20:00, SEA 14:00 to 15:00.
pub fn official_woe(sea: bool) -> Vec<Woe> {
    let (start, end) = if sea { (14 * 60, 15 * 60) } else { (19 * 60, 20 * 60) };
    [2, 6].iter().map(|&weekday| Woe { weekday, start_min: start, end_min: end }).collect()
}

/// The blocked times of the weekly WoEs, for now = `weekday` (0 = Monday) at `now_min`, both
/// in UTC like the schedule.
pub fn woe_blocks(woes: &[Woe], weekday: u32, now_min: f64) -> Vec<Block> {
    let mut out = Vec::new();
    for w in woes {
        for week in [-7i64, 0, 7] {
            let day = w.weekday as i64 - weekday as i64 + week;
            let start = (day as f64 * 1440.0 + w.start_min as f64 - now_min) * 60.0;
            let mut end = (day as f64 * 1440.0 + w.end_min as f64 - now_min) * 60.0;
            if end <= start {
                end += 86400.0;
            }
            if end + WOE_AFTER > 0.0 && start < HORIZON + 86400.0 {
                out.push(Block { start, end, resume: end + WOE_AFTER, woe: true, away: false });
            }
        }
    }
    out
}

/// Nights and WoEs together, in time order.
pub fn blocks(nights: &[(f64, f64)], woes: Vec<Block>) -> Vec<Block> {
    let mut out: Vec<Block> = nights.iter().map(|&(start, end)| Block { start, end, resume: end, woe: false, away: false }).chain(woes).collect();
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

/// A regular time away from the PC (work, out) in local time: from `start_min` to `end_min`
/// (minutes after midnight; an end before the start is on the next day) on the weekdays set in
/// `days` (bit 0 = Monday).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Away {
    pub start_min: u32,
    pub end_min: u32,
    pub days: u8,
}

/// The blocked times away from the PC, for now = local `weekday` (0 = Monday) at `now_min`.
pub fn away_blocks(away: &Away, weekday: u32, now_min: f64) -> Vec<Block> {
    let mut len = away.end_min as f64 - away.start_min as f64;
    if len <= 0.0 {
        len += 1440.0;
    }
    let mut out = Vec::new();
    for d in -1i64..=2 {
        let wd = (weekday as i64 + d).rem_euclid(7) as u32;
        if away.days & (1 << wd) == 0 {
            continue;
        }
        let start = (d as f64 * 1440.0 + away.start_min as f64 - now_min) * 60.0;
        let end = start + len * 60.0;
        if end > 0.0 && start < HORIZON + 86400.0 {
            out.push(Block { start, end, resume: end, woe: false, away: true });
        }
    }
    out
}

/// The setting: the time to go to bed (minutes after midnight) and hours of sleep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sleep {
    pub start_min: u32,
    pub hours: f64,
}

/// Nights as (start, end) in seconds from now, for `now_min` local time in minutes after
/// midnight, covering the horizon.
pub fn nights(sleep: Option<Sleep>, now_min: f64) -> Vec<(f64, f64)> {
    let Some(s) = sleep.filter(|s| s.hours > 0.0) else { return Vec::new() };
    let len = s.hours.min(20.0) * 3600.0;
    (-1..=2)
        .map(|d| (d as f64 * 1440.0 + s.start_min as f64 - now_min) * 60.0)
        .map(|start| (start, start + len))
        .filter(|(start, end)| *end > 0.0 && *start < HORIZON + 86400.0)
        .collect()
}

/// What a plan costs, compared in this order: runs (trips to the PC) within the horizon,
/// minutes inventories stand full (no loot), how soon the first run after the horizon comes
/// (minutes, negative: later is better; with equal runs, the plan that leaves more time after
/// the horizon saves runs later), inventories to empty.
type Score = (usize, u64, i64, usize);

struct Ctx<'a> {
    refill: &'a [f64],
    nights: &'a [Block],
    /// How long an inventory may stand full before it forces a run (fewer runs for some loot).
    wait: f64,
}

impl Ctx<'_> {
    /// When inventory `i`, full at `t`, needs a run, the last run having been at `last`. At
    /// night: before going to bed if that keeps it from being full before getting up; if it
    /// would be full at night anyway (it fills faster than the night lasts), or the night is
    /// already on, after getting up.
    fn due(&self, i: usize, t: f64, last: f64) -> f64 {
        let late = t + self.wait;
        for b in self.nights {
            let (s, e) = (b.start, b.end);
            if late >= s && t < e {
                // Full only shortly before getting up: it waits for the morning.
                if b.resume - t <= self.wait {
                    return b.resume;
                }
                // Full shortly before going to bed: the run right before it.
                if t < s {
                    return s;
                }
                return if s > 0.0 && s > last + 1.0 && s + self.refill[i] >= b.resume { s } else { b.resume.min(t.max(e)) };
            }
        }
        late
    }

    /// The night or WoE that starts right after a run at `at` (a run before going to bed).
    fn night_after(&self, at: f64) -> Option<(f64, f64)> {
        self.block_after(at).map(|b| (b.start, b.resume))
    }

    fn block_after(&self, at: f64) -> Option<Block> {
        self.nights.iter().copied().find(|b| b.start > 0.0 && (b.start - at).abs() < 1.0)
    }

    /// Indices to empty at a run at `at` (the last one before having been at `last`): those
    /// due by then (before a night: everyone who would be full before getting up), and every
    /// other one that would be due before the next run their emptying allows.
    fn needed(&self, full: &[f64], at: f64, last: f64) -> Vec<usize> {
        let night = self.night_after(at);
        let mut empty: Vec<usize> = (0..full.len())
            .filter(|&i| self.due(i, full[i], last) <= at + SAME_RUN || full[i] <= at || night.is_some_and(|(_, e)| full[i] + self.wait < e))
            .collect();
        loop {
            let next = empty.iter().map(|&j| self.due(j, at + self.refill[j], at)).fold(f64::INFINITY, f64::min);
            let more: Vec<usize> = (0..full.len()).filter(|&i| !empty.contains(&i) && self.due(i, full[i], at) < next).collect();
            if more.is_empty() {
                return empty;
            }
            empty.extend(more);
        }
    }

    /// When the next run happens from this state, the last one having been at `last`.
    fn next_run(&self, full: &[f64], last: f64) -> f64 {
        (0..full.len()).map(|i| self.due(i, full[i], last)).fold(f64::INFINITY, f64::min)
    }

    /// (runs, minutes inventories stand full, inventories emptied) within the horizon from this
    /// state on, and the choice at the first run.
    fn search(&self, full: &[f64], last: f64, depth: usize) -> (Score, Option<Vec<usize>>) {
        let at = self.next_run(full, last);
        if !at.is_finite() || at > HORIZON {
            let tail = if at.is_finite() { -((at / 60.0) as i64) } else { i64::MIN / 4 };
            return ((0, 0, tail, 0), None);
        }
        let min_set = self.needed(full, at, last);
        let mut options = vec![min_set.clone()];
        if depth < MAX_DEPTH {
            // The inventories in the order they get full: the due ones must go, each further
            // one can go along. Near the start every cut is tried, further ahead only "as
            // needed" and "everyone".
            // The due ones always go; the others are added in the order they get full.
            let forced: Vec<usize> = (0..full.len()).filter(|&i| self.due(i, full[i], last) <= at + SAME_RUN || full[i] <= at).collect();
            let mut rest: Vec<usize> = (0..full.len()).filter(|i| !forced.contains(i)).collect();
            rest.sort_by(|a, b| full[*a].total_cmp(&full[*b]));
            let cuts: Vec<usize> = if depth < 2 { (0..=rest.len()).collect() } else { vec![rest.len()] };
            let mut seen = min_set.clone();
            seen.sort_unstable();
            let mut tried = vec![seen];
            for k in cuts {
                let mut o: Vec<usize> = forced.iter().copied().chain(rest[..k].iter().copied()).collect();
                if o.is_empty() {
                    continue;
                }
                o.sort_unstable();
                if !tried.contains(&o) {
                    tried.push(o.clone());
                    options.push(o);
                }
            }
        }
        let mut best: Option<(Score, Vec<usize>)> = None;
        for set in options {
            let mut next = full.to_vec();
            for &j in &set {
                next[j] = at + self.refill[j].max(SAME_RUN);
            }
            let ((runs, idle, tail, emptied), _) = self.search(&next, at, depth + 1);
            // Minutes the emptied ones stood full before this run (deferred past a night).
            let waited: u64 = set.iter().map(|&j| ((at - full[j]).max(0.0) / 60.0) as u64).sum();
            let score = (runs + 1, idle + waited, tail, emptied + set.len());
            if best.as_ref().map_or(true, |(b, _)| score < *b) {
                best = Some((score, set));
            }
        }
        let (score, set) = best.expect("at least one option");
        (score, Some(set))
    }
}

/// The next `runs` storage runs of the plan with the fewest runs over the next day; `nights`
/// from `nights()` (empty: no sleep set).
pub fn plan(invs: &[Inventory], runs: usize, nights: &[Block]) -> Vec<Run> {
    plan_with(invs, runs, nights, 0.0)
}

/// Like `plan`, letting an inventory stand full for up to `wait` seconds when that saves runs.
pub fn plan_with(invs: &[Inventory], runs: usize, nights: &[Block], wait: f64) -> Vec<Run> {
    let refill: Vec<f64> = invs.iter().map(|i| i.refill.max(SAME_RUN)).collect();
    let ctx = Ctx { refill: &refill, nights, wait: wait.max(0.0) };
    let mut full: Vec<f64> = invs.iter().map(|i| i.full_in.max(0.0)).collect();
    let mut out = Vec::new();
    let mut last = f64::NEG_INFINITY;
    for _ in 0..runs {
        let at = ctx.next_run(&full, last);
        if !at.is_finite() {
            break;
        }
        // Beyond the horizon only the plain next run is shown.
        let set = if at <= HORIZON { ctx.search(&full, last, 0).1.unwrap_or_default() } else { ctx.needed(&full, at, last) };
        // How much earlier this run could be without adding a run within the next day: the
        // window to empty in. It never reaches back into a night.
        let after = |shift: f64| {
            let mut next = full.clone();
            for &j in &set {
                next[j] = at - shift + refill[j];
            }
            ctx.search(&next, at - shift, 1).0 .0
        };
        let runs_then = after(0.0);
        let awake_since = nights.iter().filter(|b| b.end <= at).map(|b| b.end).fold(0.0f64, f64::max);
        let before_block = ctx.block_after(at);
        let (mut lo, mut hi) = (0.0, MAX_WINDOW.min(at - awake_since).max(0.0));
        if after(hi) <= runs_then {
            lo = hi;
        } else {
            for _ in 0..12 {
                let mid = (lo + hi) / 2.0;
                if after(mid) <= runs_then {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
        }
        let mut slack = (lo / 60.0).floor() * 60.0;
        // Before a WoE: in the hour before it, so the inventories are fresh when it starts.
        if before_block.is_some_and(|b| b.woe) {
            slack = slack.min(WOE_BEFORE);
        }
        let night = ctx.night_after(at);
        let before = ctx.block_after(at);
        let full_at_night: Vec<(String, f64)> = match night {
            Some((_, e)) => set.iter().filter(|&&j| at + refill[j] < e).map(|&j| (invs[j].name.clone(), at + refill[j])).collect(),
            None => Vec::new(),
        };
        let mut chars = set.clone();
        chars.sort_by(|a, b| full[*a].total_cmp(&full[*b]));
        out.push(Run {
            from: (at - slack).max(0.0),
            until: at,
            chars: chars.iter().map(|&i| invs[i].name.clone()).collect(),
            everyone: set.len() == invs.len() && set.len() > 1 && set.len() > ctx.needed(&full, at, last).len(),
            before_sleep: before.is_some_and(|b| !b.woe && !b.away),
            before_woe: before.is_some_and(|b| b.woe),
            before_away: before.is_some_and(|b| b.away),
            full_at_night,
        });
        for &j in &set {
            full[j] = at + refill[j];
        }
        last = at;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inv(name: &str, full_in_min: f64, refill_h: f64) -> Inventory {
        Inventory { name: name.into(), full_in: full_in_min * 60.0, refill: refill_h * 3600.0, share: 0.5 }
    }

    fn plain(invs: &[Inventory], runs: usize) -> Vec<Run> {
        plan(invs, runs, &[])
    }

    fn night(start_min: u32, hours: f64, now_min: f64) -> Vec<Block> {
        blocks(&nights(Some(Sleep { start_min, hours }), now_min), Vec::new())
    }

    #[test]
    fn one_run_takes_everyone_who_would_force_an_earlier_one() {
        // A is full in 30 min and refills in 6 h. B (full in 3 h) would force a run long before
        // A is full again: it goes along. C (full in 8 h) waits for the next run.
        let invs = [inv("A", 30.0, 6.0), inv("B", 180.0, 6.0), inv("C", 480.0, 10.0)];
        let p = plain(&invs, 2);
        assert_eq!(p[0].until, 1800.0);
        assert_eq!(p[0].chars, vec!["A", "B"]);
        assert_eq!(p[1].chars, vec!["A", "B", "C"]);
        assert_eq!(p[1].until, 1800.0 + 6.0 * 3600.0);
    }

    #[test]
    fn fast_and_slow_inventories() {
        // A fast one alone: emptying the slow one early would not save a run.
        let invs = [inv("Schnell", 20.0, 3.0), inv("Langsam", 600.0, 20.0)];
        let p = plain(&invs, 2);
        assert_eq!(p[0].chars, vec!["Schnell"]);
        assert_eq!(p[1].until, 1200.0 + 3.0 * 3600.0);
        assert!(plain(&[], 2).is_empty());
    }

    #[test]
    fn full_ones_are_due_now() {
        let invs = [inv("Voll", 0.0, 5.0), inv("Fast", 0.5, 5.0)];
        let p = plain(&invs, 1);
        assert_eq!(p[0].until, 0.0);
        assert_eq!(p[0].chars, vec!["Voll", "Fast"]);
    }

    #[test]
    fn no_run_while_away_from_the_pc() {
        // Work Monday to Friday 08:00 to 17:00. Monday 07:00: nothing at work, the run comes
        // before leaving.
        let work = Away { start_min: 8 * 60, end_min: 17 * 60, days: 0b001_1111 };
        let b = away_blocks(&work, 0, 7.0 * 60.0);
        assert!(b.iter().any(|x| x.start == 3600.0 && x.end == 10.0 * 3600.0 && x.away));
        // Saturday: no work.
        assert!(away_blocks(&work, 5, 7.0 * 60.0).iter().all(|x| x.start >= 40.0 * 3600.0));
        // Full at 12:00 and refills in 20 h: emptied right before leaving at 08:00.
        let p = plan(&[inv("A", 5.0 * 60.0, 20.0)], 1, &blocks(&[], b));
        assert_eq!(p[0].until, 3600.0);
        assert!(p[0].before_away && !p[0].before_sleep);
        // Over midnight: 22:00 to 06:00.
        let night_shift = Away { start_min: 22 * 60, end_min: 6 * 60, days: 0b111_1111 };
        let n = away_blocks(&night_shift, 2, 21.0 * 60.0);
        assert!(n.iter().any(|x| x.start == 3600.0 && x.end == 9.0 * 3600.0));
    }

    #[test]
    fn standing_full_briefly_saves_a_run() {
        // Night 23:00 to 08:00, now 22:00. X would be full at 07:40, 20 minutes before getting
        // up: without waiting it is emptied before bed, allowed to wait half an hour it waits
        // for the morning.
        let n = night(23 * 60, 9.0, 22.0 * 60.0);
        let invs = [inv("X", 9.0 * 60.0 + 40.0, 20.0)];
        let strict = plan_with(&invs, 1, &n, 0.0);
        assert!(strict[0].before_sleep);
        assert_eq!(strict[0].until, 3600.0);
        let relaxed = plan_with(&invs, 1, &n, 1800.0);
        assert!(!relaxed[0].before_sleep);
        assert_eq!(relaxed[0].until, 10.0 * 3600.0);
    }

    #[test]
    fn out_of_step_inventories_get_one_rhythm() {
        let invs = [inv("A", 60.0, 8.0), inv("B", 180.0, 8.0), inv("C", 300.0, 8.0), inv("D", 420.0, 8.0)];
        let p = plain(&invs, 3);
        assert_eq!(p[0].chars, vec!["A", "B", "C", "D"]);
        assert_eq!(p[1].until, 3600.0 + 8.0 * 3600.0);
        assert_eq!(p[2].until, 3600.0 + 16.0 * 3600.0);
    }

    #[test]
    fn never_more_runs_than_emptying_only_what_is_needed() {
        let mut seed = 7u64;
        let mut rnd = |lo: f64, hi: f64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            lo + (seed >> 11) as f64 / (1u64 << 53) as f64 * (hi - lo)
        };
        for with_night in [false, true] {
            let n = if with_night { night(23 * 60, 9.0, 15.0 * 60.0) } else { Vec::new() };
            for _ in 0..100 {
                let k = 2 + (rnd(0.0, 7.99) as usize);
                let invs: Vec<Inventory> = (0..k).map(|i| inv(&format!("C{}", i), rnd(0.0, 600.0), rnd(2.0, 30.0))).collect();
                let refill: Vec<f64> = invs.iter().map(|i| i.refill).collect();
                let ctx = Ctx { refill: &refill, nights: &n, wait: 0.0 };
                let mut full: Vec<f64> = invs.iter().map(|i| i.full_in).collect();
                let mut plain_runs = 0;
                let mut last = f64::NEG_INFINITY;
                loop {
                    let at = ctx.next_run(&full, last);
                    if at > HORIZON {
                        break;
                    }
                    for j in ctx.needed(&full, at, last) {
                        full[j] = at + refill[j];
                    }
                    last = at;
                    plain_runs += 1;
                }
                let full0: Vec<f64> = invs.iter().map(|i| i.full_in).collect();
                assert!(ctx.search(&full0, f64::NEG_INFINITY, 0).0 .0 <= plain_runs);
                // No run of the plan falls into a night.
                for r in plan(&invs, 4, &n) {
                    assert!(!n.iter().any(|b| r.until > b.start + 1.0 && r.until < b.end), "{:?} {:?}", r, n);
                }
            }
        }
    }

    #[test]
    fn window_before_the_deadline() {
        let invs = [inv("A", 120.0, 6.0), inv("B", 300.0, 6.0), inv("C", 600.0, 30.0)];
        let p = plain(&invs, 2);
        assert_eq!(p[0].chars, vec!["A", "B"]);
        assert_eq!(p[0].until, 7200.0);
        assert!(p[0].from <= 120.0, "{:?}", p[0]);
        let invs = [inv("Schnell", 120.0, 3.0)];
        let p = plain(&invs, 1);
        assert!(p[0].from > 0.0 && p[0].from < 7200.0, "{:?}", p[0]);
    }

    #[test]
    fn no_run_around_the_woe() {
        // Sunday 18:10 UTC now, WoE Sunday 19:00 to 20:00 UTC: no run during it.
        let woe = woe_blocks(&official_woe(false), 6, 18.0 * 60.0 + 10.0);
        let sunday = Block { start: 50.0 * 60.0, end: 110.0 * 60.0, resume: 140.0 * 60.0, woe: true, away: false };
        assert!(woe.contains(&sunday), "{:?}", woe);
        let b = blocks(&[], woe);
        // A full at 19:30, refilling in 8 h: emptied before the WoE, in the hour before it
        // (here: from now until 19:00).
        let p = plan(&[inv("A", 80.0, 8.0)], 1, &b);
        assert_eq!(p[0].until, 50.0 * 60.0);
        assert!(p[0].before_woe && !p[0].before_sleep);
        assert!(p[0].from >= 0.0 && p[0].from <= 50.0 * 60.0);
        // One that would be full during it anyway is emptied within half an hour after it.
        let p = plan(&[inv("A", 80.0, 0.5)], 1, &b);
        assert!(p[0].until >= 110.0 * 60.0 && p[0].until <= 140.0 * 60.0, "{:?}", p[0]);
    }

    #[test]
    fn nights_from_the_setting() {
        // 20:00 now, bed at 23:30 for 9 h: tonight from 3.5 h to 12.5 h from now.
        let n = nights(Some(Sleep { start_min: 23 * 60 + 30, hours: 9.0 }), 20.0 * 60.0);
        assert!(n.contains(&(3.5 * 3600.0, 12.5 * 3600.0)), "{:?}", n);
        // 02:00 now: the night is on, until 08:30.
        let n = nights(Some(Sleep { start_min: 23 * 60 + 30, hours: 9.0 }), 2.0 * 60.0);
        assert!(n.contains(&(-2.5 * 3600.0, 6.5 * 3600.0)), "{:?}", n);
        assert!(nights(None, 0.0).is_empty());
    }

    #[test]
    fn no_run_at_night_and_everyone_before_bed() {
        // Now 20:00, bed 23:30 to 08:30. A fills in 4 h (full at midnight), B in 6 h, C in 12 h;
        // all refill in 10 h.
        let n = night(23 * 60 + 30, 9.0, 20.0 * 60.0);
        let invs = [inv("A", 240.0, 10.0), inv("B", 360.0, 10.0), inv("C", 720.0, 10.0)];
        let p = plan(&invs, 2, &n);
        // The run due at midnight comes before bed, at 23:30, with everyone who would be full
        // before 08:30.
        assert_eq!(p[0].until, 3.5 * 3600.0);
        assert!(p[0].before_sleep);
        assert_eq!(p[0].chars, vec!["A", "B", "C"]);
        assert!(p[0].full_at_night.is_empty());
        // The next one after getting up.
        assert!(p[1].until >= 12.5 * 3600.0, "{:?}", p[1]);
        // One that fills in 7 h cannot last a 9 h night: a run before bed would not keep it from
        // being full at night, so there is none; it is emptied after getting up.
        let invs = [inv("A", 240.0, 7.0)];
        let p = plan(&invs, 2, &n);
        assert!(!p[0].before_sleep);
        assert!(p[0].until >= 12.5 * 3600.0 && p[0].from >= 12.5 * 3600.0, "no run and no window at night: {:?}", p[0]);
        // When another one needs the run before bed, it goes along and is named as full at night.
        let invs = [inv("A", 240.0, 7.0), inv("B", 300.0, 12.0)];
        let p = plan(&invs, 2, &n);
        assert!(p[0].before_sleep, "{:?}", p[0]);
        assert_eq!(p[0].chars, vec!["A", "B"]);
        assert_eq!(p[0].full_at_night.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), vec!["A"]);
    }
}
