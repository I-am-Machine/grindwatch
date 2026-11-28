//! Damage per second of the own character, from the battle log's lines about the damage it
//! deals (`hits::parse_hit`, the game's `MSI_I_GAVE_DAMAGE`): something the game does not show.
//!
//! The lines arrive as the battle log is read, several at once now and then: the own hits of one
//! read are one batch at the moment of that read. A fight's time is the time between its
//! batches; a pause of more than `FIGHT_GAP` without an own hit ends the fight (walking to the
//! next monster on a busy map stays inside it, a long walk or a rest does not count). The first
//! batch of a fight only starts its clock: its hits fell before any time that was measured
//! (counting them made a kill of three hits half as hard again as it was). So the rate is the
//! damage of a fight's later batches ÷ the seconds from its first to its last batch.
//!
//! Two rates: the last `WINDOW` seconds (how hard the character hits now), and the whole
//! measurement (since "Messung neu starten", a map change or another character), to compare
//! gear. The game shows the lines only while its battle message settings show the damage
//! dealt; the Spanish, Portuguese and Turkish clients write damage dealt and taken with the same
//! words, so they give no rate (see `hits`).

use crate::hits::Hit;
use std::collections::VecDeque;

/// Seconds back the recent rate looks.
pub const WINDOW: f64 = 300.0;
/// A longer pause between two own hits ends the fight: it is neither fighting time nor does the
/// next hit count (it opens the next fight). Long enough for a cast of a few seconds and for a
/// battle log that is read only every second or two with ten clients.
pub const FIGHT_GAP: f64 = 5.0;
/// Seconds of fighting and hits a rate needs before it shows.
pub const MIN_SECS: f64 = 5.0;
pub const MIN_HITS: u32 = 3;

/// A rate over some fighting time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rate {
    /// Damage per second of fighting.
    pub dps: f64,
    /// Own hits per second of fighting.
    pub hits_per_sec: f64,
    /// Seconds of fighting, and the damage and hits counted in them.
    pub secs: f64,
    pub damage: u64,
    pub hits: u32,
    /// Every own hit read, those that opened a fight too: the average and the hardest.
    pub per_hit: f64,
    pub max_hit: u32,
}

/// What the overview shows of a character's damage.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DpsView {
    /// The last `WINDOW` seconds; `None` until there is enough fighting in them.
    pub recent: Option<Rate>,
    /// The whole measurement.
    pub session: Option<Rate>,
    /// Seconds since the last own hit was read in this measurement.
    pub last_hit_ago: Option<f64>,
    /// Own hits read in this measurement.
    pub hits_seen: u32,
    /// The client's battle log showed an own hit since the tracker started (kept across
    /// measurements: a new map is no reason to doubt the game's settings).
    pub dealt_ever: bool,
    /// It showed damage the character took but never one it dealt: the game shows only that half.
    pub taken_only: bool,
}

/// The own hits of one read.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Batch {
    at: f64,
    /// Seconds since the batch before, when it continues that fight; `None` when it opens one.
    gap: Option<f64>,
    damage: u64,
    hits: u32,
    max: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sum {
    secs: f64,
    damage: u64,
    hits: u32,
    all_damage: u64,
    all_hits: u32,
    max: u32,
}

impl Sum {
    fn add(&mut self, b: &Batch) {
        if let Some(gap) = b.gap {
            self.secs += gap;
            self.damage += b.damage;
            self.hits += b.hits;
        }
        self.all_damage += b.damage;
        self.all_hits += b.hits;
        self.max = self.max.max(b.max);
    }

    fn rate(&self) -> Option<Rate> {
        if self.secs < MIN_SECS || self.hits < MIN_HITS {
            return None;
        }
        Some(Rate {
            dps: self.damage as f64 / self.secs,
            hits_per_sec: self.hits as f64 / self.secs,
            secs: self.secs,
            damage: self.damage,
            hits: self.hits,
            per_hit: self.all_damage as f64 / self.all_hits.max(1) as f64,
            max_hit: self.max,
        })
    }
}

/// What one read of the battle log added to the rate: the seconds of fighting and the damage and
/// hits counted in them. A read that opens a fight adds none (it only starts the clock).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fought {
    pub secs: f64,
    pub damage: u64,
    pub hits: u32,
}

/// Damage per second of `damage` dealt with `hits` hits in `secs` seconds of fighting, once there
/// is enough of it to show (`MIN_SECS`, `MIN_HITS`): the rate of totals summed from `Fought`
/// elsewhere (the "Map gesamt" line).
pub fn rate_of(secs: f64, damage: u64, hits: u64) -> Option<f64> {
    (secs >= MIN_SECS && hits >= MIN_HITS as u64).then(|| damage as f64 / secs)
}

/// The damage of one character in the current measurement.
#[derive(Clone, Debug, Default)]
pub struct DpsMeter {
    /// The batches of the last `WINDOW` seconds, oldest first.
    batches: VecDeque<Batch>,
    /// When the last batch came.
    last: Option<f64>,
    session: Sum,
    /// Since the tracker started (not reset with the measurement): own hits and hits taken seen.
    dealt_ever: bool,
    taken_ever: bool,
}

impl DpsMeter {
    /// Takes the hits of one read of the battle log at `now` (seconds, rising). Returns what the
    /// read added to the rate, for totals kept elsewhere; `None` when it opened a fight or held no
    /// own hit.
    pub fn add(&mut self, now: f64, hits: &[Hit]) -> Option<Fought> {
        self.taken_ever |= hits.iter().any(|h| h.taken);
        let own: Vec<u32> = hits.iter().filter(|h| !h.taken).map(|h| h.dmg).collect();
        if own.is_empty() {
            return None;
        }
        self.dealt_ever = true;
        let gap = self.last.map(|t| now - t).filter(|g| (0.0..=FIGHT_GAP).contains(g));
        let b = Batch { at: now, gap, damage: own.iter().map(|&d| d as u64).sum(), hits: own.len() as u32, max: own.iter().copied().max().unwrap_or(0) };
        self.last = Some(now);
        self.session.add(&b);
        self.batches.push_back(b);
        while self.batches.front().is_some_and(|b| now - b.at > WINDOW) {
            self.batches.pop_front();
        }
        gap.map(|secs| Fought { secs, damage: b.damage, hits: b.hits })
    }

    /// A new measurement: no hit of before counts; what the battle log is known to show stays.
    pub fn reset(&mut self) {
        *self = Self { dealt_ever: self.dealt_ever, taken_ever: self.taken_ever, ..Self::default() };
    }

    pub fn view(&self, now: f64) -> DpsView {
        let mut recent = Sum::default();
        for b in self.batches.iter().filter(|b| now - b.at <= WINDOW) {
            recent.add(b);
        }
        DpsView {
            recent: recent.rate(),
            session: self.session.rate(),
            last_hit_ago: self.last.map(|t| (now - t).max(0.0)),
            hits_seen: self.session.all_hits,
            dealt_ever: self.dealt_ever,
            taken_only: self.taken_ever && !self.dealt_ever,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dealt(dmg: u32) -> Hit {
        Hit { monster: "Orc Archer".into(), dmg, taken: false }
    }

    fn taken(dmg: u32) -> Hit {
        Hit { monster: "Orc Archer".into(), dmg, taken: true }
    }

    /// One hit of 1000 every second: 1000 per second, whether the hits come one by one or
    /// several at a time with a slow battle log; the fight's first read only starts the clock.
    #[test]
    fn steady_hits_give_their_rate_however_they_are_read() {
        let mut one = DpsMeter::default();
        for t in 0..20 {
            one.add(t as f64, &[dealt(1000)]);
        }
        let r = one.view(19.0).recent.unwrap();
        assert_eq!((r.dps, r.secs, r.hits, r.hits_per_sec, r.max_hit), (1000.0, 19.0, 19, 1.0, 1000));
        let mut batched = DpsMeter::default();
        for t in (0..20).step_by(2) {
            batched.add(t as f64 + 1.0, &[dealt(1000), dealt(1000)]);
        }
        let r = batched.view(19.0).recent.unwrap();
        assert_eq!((r.dps, r.secs), (1000.0, 18.0));
    }

    /// A pause longer than `FIGHT_GAP` is no fighting time, and the hit after it opens a fight.
    #[test]
    fn pauses_do_not_count() {
        let mut m = DpsMeter::default();
        for t in [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 30.0, 31.0, 32.0, 33.0] {
            m.add(t, &[dealt(500)]);
        }
        let r = m.view(33.0).recent.unwrap();
        assert_eq!((r.secs, r.damage, r.hits), (8.0, 4000, 8));
        assert_eq!(r.dps, 500.0);
        // Every hit read counts for the average and the hardest one.
        assert_eq!(r.per_hit, 500.0);
        assert_eq!(m.view(33.0).hits_seen, 10);
    }

    /// What the reads hand on adds up to the rate of the measurement: the totals of the "Map
    /// gesamt" line count the same fighting time and damage.
    #[test]
    fn what_the_reads_hand_on_adds_up_to_the_rate() {
        let mut m = DpsMeter::default();
        let mut sum = (0.0, 0u64, 0u64);
        for t in [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 30.0, 31.0, 32.0, 33.0] {
            if let Some(f) = m.add(t, &[dealt(500), dealt(300)]) {
                sum = (sum.0 + f.secs, sum.1 + f.damage, sum.2 + f.hits as u64);
            }
        }
        // The reads at 0 and 30 opened a fight: nothing handed on.
        assert_eq!(sum, (8.0, 8 * 800, 16));
        assert_eq!(rate_of(sum.0, sum.1, sum.2), Some(m.view(33.0).session.unwrap().dps));
        assert_eq!(m.add(40.0, &[taken(100)]), None);
        assert_eq!(rate_of(4.0, 4000, 8), None);
        assert_eq!(rate_of(5.0, 4000, 2), None);
    }

    #[test]
    fn too_little_fighting_gives_no_rate_yet() {
        let mut m = DpsMeter::default();
        m.add(0.0, &[dealt(9000)]);
        m.add(1.0, &[dealt(9000)]);
        let v = m.view(1.0);
        assert_eq!((v.recent, v.session, v.hits_seen, v.last_hit_ago), (None, None, 2, Some(0.0)));
    }

    /// The recent rate forgets what is older than `WINDOW`; the measurement keeps it until it
    /// starts over.
    #[test]
    fn the_recent_rate_follows_a_change_of_gear() {
        let mut m = DpsMeter::default();
        let mut t = 0.0;
        while t < 400.0 {
            m.add(t, &[dealt(if t < 200.0 { 1000 } else { 3000 })]);
            t += 1.0;
        }
        let v = m.view(399.0);
        let (recent, session) = (v.recent.unwrap(), v.session.unwrap());
        // Seconds 99 to 399: the hit at 99 continues the fight of 98, so its second counts.
        assert!((recent.dps - (101.0 * 1000.0 + 200.0 * 3000.0) / 301.0).abs() < 1.0, "{}", recent.dps);
        assert!((session.dps - (199.0 * 1000.0 + 200.0 * 3000.0) / 399.0).abs() < 1.0, "{}", session.dps);
        assert_eq!(session.max_hit, 3000);
        // Long after the last hit nothing is recent any more; the measurement still is.
        let later = m.view(399.0 + WINDOW + 1.0);
        assert_eq!(later.recent, None);
        assert!(later.session.is_some());
        // A new measurement forgets the hits, not that the battle log shows them.
        m.reset();
        assert_eq!(m.view(400.0), DpsView { dealt_ever: true, ..DpsView::default() });
    }

    #[test]
    fn damage_taken_is_no_damage_dealt() {
        let mut m = DpsMeter::default();
        for t in 0..10 {
            m.add(t as f64, &[taken(800)]);
        }
        let v = m.view(9.0);
        assert_eq!((v.recent, v.hits_seen, v.taken_only), (None, 0, true));
        for t in 10..20 {
            m.add(t as f64, &[taken(800), dealt(200)]);
        }
        let v = m.view(19.0);
        assert_eq!(v.recent.unwrap().dps, 200.0);
        assert!(!v.taken_only && v.dealt_ever);
    }
}
