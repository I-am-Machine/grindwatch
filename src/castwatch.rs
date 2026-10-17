//! The character's own casts, and the kills they make that no monster HP bar shows.
//!
//! A caster who kills with one cast (OnlySage: Earth Spike, 5 hits of about 2000 on a Steel
//! Chonchon of 3368 HP) leaves no HP bar to see dying: the monster is dead before the bar is
//! drawn. The kill thread's deaths (`killwatch`) then miss most kills, and the battle log, which
//! shows one kill's EXP pair again and again, cannot show them either (see
//! `chatwins::ChatWins::mob_kills`).
//!
//! What every such kill does show is the character's SP: each cast costs the same SP (30 for
//! OnlySage's Earth Spike), read from the Basic Information window every tick. The cost is
//! learned from the drops themselves: the drop seen most often lately, if it is at least half of
//! all drops (a buff now and then costs something else and counts for nothing). An SP item taken
//! right after a cast (the game's autohunt drinks one when SP falls under its limit) hides the
//! drop in the same read: SP goes up, weight goes down. Such a read holds a cast when the SP
//! before it was not yet under the limit, i.e. at least the lowest SP that stood for two reads
//! lately (an SP under the limit never stands: the item follows at once).
//!
//! A cast is a kill only together with what the kill thread sees: a monster seen dying within
//! `HOLD` seconds is the same kill (counted once); a monster that got an HP bar and is still
//! alive was not killed by the cast; a cast after which no bar showed at all killed in one go.
//! Such one-cast kills count only for a character that shares EXP with none of the others here
//! (a healer in a party loses SP all the time while the party's kills move its bars), and only
//! while the EXP bars move right after the casts (each bar step of the last minutes came in the
//! tick of a cast or the one after it): then the casts are what brings the EXP.
//!
//! Measured on a recording of OnlySage (17.10.2026, 60 s, a picture every 0.2 s): 21 casts of
//! 30 SP, 4 of them hidden by an SP item in the same picture; the job bar moved 5 times, each
//! time 0.4 to 0.6 s after one of the casts.

use std::collections::VecDeque;

/// Seconds over which the cast cost, the SP limit and the bar steps are looked at.
pub const LATELY: f64 = 600.0;
/// Drops of one size needed before it counts as the cast cost.
const COST_MIN: usize = 3;
/// Seconds a cast waits for the kill thread to see its monster dying (or getting a bar).
pub const HOLD: f64 = 1.5;
/// A bar step this soon after a cast came with that cast (the tick of the cast or the next).
const STEP_AFTER: f64 = 1.6;
/// Bar steps needed, and the share of them that must have come right after a cast, before
/// casts without a seen death count as kills.
const GATE_STEPS: usize = 4;
const GATE_SHARE: f64 = 0.8;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Read {
    sp: u32,
    weight: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct CastWatch {
    prev: Option<Read>,
    /// SP values that stood for two reads in a row, with when.
    stood: VecDeque<(f64, u32)>,
    /// SP drops without an SP item in the same read.
    drops: VecDeque<(f64, u32)>,
    /// Casts counted, with when (the last `LATELY` seconds).
    casts: VecDeque<f64>,
    /// EXP bar steps (base or job bar a pixel further) and whether a cast came right before.
    steps: VecDeque<(f64, bool)>,
    bars: Option<(u32, u32)>,
    /// Casts waiting for the kill thread (`HOLD`): when, and its monsters hit at that moment.
    pending: VecDeque<(f64, u64)>,
    /// The kill thread's counts at the last look.
    died: Option<u64>,
    hit: Option<u64>,
    /// Kills so far: monsters seen dying plus casts that killed without a bar.
    kills: u64,
    /// Of these, the casts that killed without a bar (for the log).
    pub cast_kills: u64,
}

impl CastWatch {
    /// The SP one cast costs, as far as the drops of the last `LATELY` seconds tell.
    pub fn cost(&self) -> Option<u32> {
        let mut counts = std::collections::HashMap::<u32, usize>::new();
        for &(_, d) in &self.drops {
            *counts.entry(d).or_default() += 1;
        }
        let (d, n) = counts.into_iter().max_by_key(|&(d, n)| (n, std::cmp::Reverse(d)))?;
        (n >= COST_MIN && n * 2 >= self.drops.len()).then_some(d)
    }

    /// The lowest SP that stood for two reads lately: the autohunt's SP item comes below it.
    fn floor(&self) -> Option<u32> {
        self.stood.iter().map(|&(_, s)| s).min()
    }

    /// One tick's reading: SP (current), weight (current) and the EXP bars' filled pixels
    /// (base, job), each `None` where not read. Returns the casts this read showed.
    pub fn read(&mut self, now: f64, sp: Option<u32>, weight: Option<u32>, bars: Option<(u32, u32)>) -> u32 {
        while self.stood.front().is_some_and(|&(t, _)| now - t > LATELY) {
            self.stood.pop_front();
        }
        while self.drops.front().is_some_and(|&(t, _)| now - t > LATELY) {
            self.drops.pop_front();
        }
        while self.casts.front().is_some_and(|&t| now - t > LATELY) {
            self.casts.pop_front();
        }
        while self.steps.front().is_some_and(|&(t, _)| now - t > LATELY) {
            self.steps.pop_front();
        }
        let mut new = 0;
        if let Some(sp) = sp {
            let read = Read { sp, weight };
            if let Some(p) = self.prev {
                let item = matches!((p.weight, weight), (Some(a), Some(b)) if b < a) && sp > p.sp;
                if item {
                    // An SP item: a cast in the same read when SP was not yet under the limit.
                    if self.cost().is_some() && self.floor().is_some_and(|f| p.sp >= f) {
                        new = 1;
                    }
                } else if sp < p.sp && weight == p.weight {
                    let d = p.sp - sp;
                    self.drops.push_back((now, d));
                    if let Some(c) = self.cost() {
                        // Two or three casts between two reads after a gap (window covered).
                        if d % c == 0 && d / c <= 3 {
                            new = d / c;
                        }
                    }
                } else if sp == p.sp {
                    self.stood.push_back((now, sp));
                }
            }
            self.prev = Some(read);
        }
        for _ in 0..new {
            self.casts.push_back(now);
            self.pending.push_back((now, self.hit.unwrap_or(0)));
        }
        if let Some(b) = bars {
            if let Some(p) = self.bars {
                // A level up starts a bar from nothing: no step.
                if (b.0 > p.0 && b.1 >= p.1) || (b.1 > p.1 && b.0 >= p.0) {
                    let after = self.casts.back().is_some_and(|&t| now - t <= STEP_AFTER);
                    self.steps.push_back((now, after));
                }
            }
            self.bars = Some(b);
        }
        new
    }

    /// Whether the EXP bars lately moved right after the casts.
    pub fn exp_follows(&self) -> bool {
        let n = self.steps.len();
        let after = self.steps.iter().filter(|s| s.1).count();
        n >= GATE_STEPS && after as f64 >= GATE_SHARE * n as f64
    }

    /// Takes the kill thread's counts for this window (monsters seen dying, monsters hit, bars
    /// visible now; `None` while it has none) and whether the character shares EXP with nobody
    /// here, and gives the kills so far: each death once, and each cast after which no bar
    /// showed while the character hunts alone and the EXP follows the casts.
    pub fn kills(&mut self, now: f64, died: Option<u64>, hit: Option<u64>, visible: usize, alone: bool) -> Option<u64> {
        let new_deaths = match (died, self.died) {
            (Some(d), Some(seen)) => d.saturating_sub(seen),
            _ => 0,
        };
        if died.is_some() {
            self.died = died;
        }
        if hit.is_some() {
            // Casts waiting keep the count of monsters hit at their moment.
            if self.hit.is_none() {
                for p in self.pending.iter_mut() {
                    p.1 = hit.unwrap_or(0);
                }
            }
            self.hit = hit;
        }
        for _ in 0..new_deaths {
            // The death of a cast's monster: one kill.
            self.pending.pop_front();
            self.kills += 1;
        }
        let gate = alone && self.exp_follows();
        while let Some(&(t, hit_then)) = self.pending.front() {
            if now - t < HOLD {
                break;
            }
            self.pending.pop_front();
            // A monster hit since the cast that is not dead: the cast did not kill it.
            let barred = self.hit.unwrap_or(0) > hit_then || visible > 0;
            if gate && !barred {
                self.kills += 1;
                self.cast_kills += 1;
            }
        }
        (died.is_some() || self.kills > 0).then_some(self.kills)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OnlySage, 17.10.2026: (picture, SP, weight) at each change, a picture every 0.2 s; the job
    /// bar moved at pictures 24, 83, 178, 210 and 261.
    const REC: &[(u32, u32, u32)] = &[
        (0, 185, 3961), (2, 155, 3961), (3, 238, 3954), (11, 208, 3954), (21, 178, 3954), (31, 198, 3947), (41, 168, 3947),
        (42, 227, 3940), (59, 197, 3940), (68, 167, 3940), (69, 253, 3933), (81, 223, 3933), (102, 193, 3933), (112, 228, 3926),
        (125, 198, 3926), (163, 168, 3926), (164, 215, 3919), (176, 185, 3919), (186, 211, 3912), (196, 181, 3912),
        (208, 210, 3905), (219, 180, 3905), (228, 150, 3905), (229, 218, 3898), (239, 188, 3898), (258, 158, 3898),
        (259, 226, 3891), (273, 196, 3891),
    ];
    const STEPS: &[u32] = &[24, 83, 178, 210, 261];

    fn at(f: u32) -> (u32, u32, (u32, u32)) {
        let &(_, sp, w) = REC.iter().rev().find(|r| r.0 <= f).unwrap();
        let job = 53 + STEPS.iter().filter(|&&s| s <= f).count() as u32;
        (sp, w, (54, job))
    }

    /// Plays the recording twice (the cost and the SP limit are learned in the first round),
    /// reading every `every` pictures; returns the casts of the second round.
    fn play(every: u32) -> (u32, CastWatch) {
        let mut cw = CastWatch::default();
        let mut second = 0;
        for round in 0..2u32 {
            let mut f = 0;
            while f < 298 {
                let (sp, w, bars) = at(f);
                let now = (round * 298 + f) as f64 * 0.2;
                // The second round's bars go on from the first's.
                let bars = (bars.0, bars.1 + round * 5);
                let n = cw.read(now, Some(sp), Some(w), Some(bars));
                if round == 1 {
                    second += n;
                }
                f += every;
            }
        }
        (second, cw)
    }

    #[test]
    fn counts_every_cast_of_the_recording() {
        let (casts, cw) = play(1);
        assert_eq!(cw.cost(), Some(30));
        // 17 clean drops of 30 and 4 hidden behind an SP item.
        assert_eq!(casts, 21);
        assert!(cw.exp_follows());
    }

    #[test]
    fn counts_the_casts_at_the_trackers_tick() {
        // Every fourth picture (0.8 s) as the tracker reads.
        let (casts, cw) = play(4);
        assert_eq!(cw.cost(), Some(30));
        assert_eq!(casts, 21);
        assert!(cw.exp_follows());
    }

    #[test]
    fn a_cast_and_a_seen_death_are_one_kill() {
        let mut cw = CastWatch::default();
        for (i, sp) in [300, 270, 240, 210, 180].into_iter().enumerate() {
            cw.read(i as f64 * 3.0, Some(sp), Some(100), None);
        }
        // Cost learned after three drops; the fourth drop is a cast.
        assert_eq!(cw.cost(), Some(30));
        assert_eq!(cw.kills(12.0, Some(0), Some(0), 0, true), Some(0));
        cw.read(13.0, Some(150), Some(100), None);
        // Its monster seen dying a moment later: one kill, not two.
        assert_eq!(cw.kills(13.5, Some(1), Some(1), 0, true), Some(1));
        assert_eq!(cw.kills(16.0, Some(1), Some(1), 0, true), Some(1));
    }

    #[test]
    fn a_cast_without_a_bar_kills_only_while_exp_follows() {
        let mut cw = CastWatch::default();
        let mut sp = 600;
        let mut job = 10;
        cw.kills(0.0, Some(0), Some(0), 0, true);
        for i in 0..12 {
            let now = i as f64 * 3.0;
            sp -= 30;
            // The job bar moves right after every second cast.
            if i % 2 == 1 {
                job += 1;
            }
            cw.read(now, Some(sp), Some(100), Some((5, job)));
            cw.kills(now + 0.1, Some(0), Some(0), 0, true);
        }
        // The first three drops teach the cost, the casts before four bar steps are not trusted.
        let before = cw.kills(40.0, Some(0), Some(0), 0, true).unwrap();
        assert!(cw.exp_follows());
        cw.read(42.0, Some(sp - 30), Some(100), None);
        assert_eq!(cw.kills(44.0, Some(0), Some(0), 0, true), Some(before + 1));
        // A cast whose monster got a bar and lives on is no kill.
        cw.read(45.0, Some(sp - 60), Some(100), None);
        assert_eq!(cw.kills(47.0, Some(0), Some(1), 1, true), Some(before + 1));
        // Sharing EXP with another character here: casts kill nothing on their own.
        cw.read(48.0, Some(sp - 90), Some(100), None);
        assert_eq!(cw.kills(50.0, Some(0), Some(1), 0, false), Some(before + 1));
    }

    #[test]
    fn bar_steps_without_casts_count_nothing() {
        // A party member's kills move the bars; this character's casts do not come before them.
        let mut cw = CastWatch::default();
        let mut sp = 600;
        cw.kills(0.0, Some(0), Some(0), 0, true);
        for i in 0..10 {
            let now = i as f64 * 3.0;
            sp -= 30;
            cw.read(now, Some(sp), Some(100), Some((5, 10 + i)));
            cw.read(now + 1.8, Some(sp), Some(100), Some((5, 10 + i + 1)));
        }
        assert!(!cw.exp_follows());
        cw.read(40.0, Some(sp - 30), Some(100), None);
        assert_eq!(cw.kills(42.0, Some(0), Some(0), 0, true), Some(0));
    }
}
