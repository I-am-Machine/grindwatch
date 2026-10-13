//! Which characters share EXP: party members on one map within sharing range each get an EXP
//! message for every monster any of them kills, all with the same base EXP (times a constant
//! factor when one of them has an EXP bonus). The messages of two characters that share thus
//! match one to one, a few seconds apart at most (each battle log is read every 2 s); those of
//! characters hunting apart match only now and then by chance.
//!
//! Measured on 10 clients (two parties on two maps, two characters hunting alone on one of
//! them): characters that share have the same number of messages and the same values in the
//! same order (one with a constant +15 %); characters on the same map that do not share differ
//! in count, and only a quarter of their messages find a partner by chance.

/// All kills of a character since the recording started, and the seconds they were counted in
/// (`kills-gesamt.json`, one per character).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct KillTotal {
    /// The character's own kills: its EXP messages while it shares EXP with nobody here, else
    /// the monster bars it saw.
    pub kills: u64,
    pub secs: f64,
    /// Kills and time recorded together (earlier versions kept the count without its time).
    #[serde(default)]
    pub timed: bool,
    /// Kills from its EXP messages, also those of its party while it shares EXP, and the seconds
    /// its battle log was read in.
    #[serde(default)]
    pub party: u64,
    #[serde(default)]
    pub party_secs: f64,
}

impl KillTotal {
    /// Adds the counts of `other`, kept under a misread of the same character's name. Counts
    /// without their time (earlier versions) never mix with timed ones.
    pub fn absorb(&mut self, other: &KillTotal) {
        if !other.timed {
            return;
        }
        if !self.timed {
            *self = *other;
            return;
        }
        self.kills += other.kills;
        self.secs += other.secs;
        self.party += other.party;
        self.party_secs += other.party_secs;
    }
}

/// Seconds of messages compared.
pub const WINDOW: f64 = 300.0;
/// The newest messages are left out: the other client may not have read its copy yet.
pub const SETTLE: f64 = 8.0;
/// How far apart in time the two copies of one message may be read.
pub const PAIR_SECS: f64 = 6.0;
/// Messages needed (on the busier side) before anything is said.
pub const MIN_LINES: usize = 6;
/// Share of the messages that must pair up for two characters to share EXP, and below which
/// they surely do not (in between nothing is said: a battle log read badly, many kills read
/// together).
pub const SHARE_MATCH: f64 = 0.6;
pub const APART_MATCH: f64 = 0.35;

/// Whether two characters on one map share EXP, from their base EXP messages (time, base EXP)
/// since `from` (both on the map, at most `WINDOW` back): `None` while there are too few
/// messages to tell.
pub fn shares(a: &[(f64, u64)], b: &[(f64, u64)], from: f64, now: f64) -> Option<bool> {
    let span = |l: &[(f64, u64)], from: f64, to: f64| -> Vec<(f64, u64)> { l.iter().copied().filter(|m| m.0 >= from && m.0 <= to && m.1 > 0).collect() };
    let (from, to) = (from.max(now - WINDOW), now - SETTLE);
    let aw = span(a, from, to);
    let bw = span(b, from, to);
    let (na, nb) = (aw.len(), bw.len());
    if na.max(nb) < MIN_LINES {
        return None;
    }
    // Sharing gives both one message per kill: very different counts rule it out.
    if na.min(nb) * 2 < na.max(nb) {
        return Some(false);
    }
    // Partners of the compared messages may lie just outside the window.
    let ball = span(b, from - PAIR_SECS, now);
    let mut ratios: Vec<f64> = aw.iter().flat_map(|x| ball.iter().filter(move |y| (x.0 - y.0).abs() <= PAIR_SECS).map(move |y| x.1 as f64 / y.1 as f64)).collect();
    if ratios.is_empty() {
        return Some(false);
    }
    // The factor most pairs agree on (1 without EXP bonus).
    ratios.sort_by(|p, q| p.total_cmp(q));
    let (mut best, mut lo) = ((0usize, 1.0f64), 0usize);
    for hi in 0..ratios.len() {
        while ratios[hi] > ratios[lo] * 1.02 {
            lo += 1;
        }
        if hi + 1 - lo > best.0 {
            best = (hi + 1 - lo, ratios[(lo + hi) / 2]);
        }
    }
    let r = best.1;
    let fits = |x: u64, y: u64| (x as f64 - r * y as f64).abs() <= x as f64 * 0.01 + 1.5;
    // One to one, nearest in time.
    let mut used = vec![false; ball.len()];
    let mut paired = 0usize;
    for x in &aw {
        let hit = ball
            .iter()
            .enumerate()
            .filter(|(j, y)| !used[*j] && (x.0 - y.0).abs() <= PAIR_SECS && fits(x.1, y.1))
            .min_by(|p, q| (x.0 - p.1 .0).abs().total_cmp(&(x.0 - q.1 .0).abs()))
            .map(|(j, _)| j);
        if let Some(j) = hit {
            used[j] = true;
            paired += 1;
        }
    }
    let share = paired as f64 / na.max(nb) as f64;
    if share >= SHARE_MATCH {
        Some(true)
    } else if share < APART_MATCH {
        Some(false)
    } else {
        None
    }
}

/// For each of `n` characters on one map, the others it shares EXP with, directly or through a
/// third (a party in sharing range: one pair's check may fall short while both pair up with the
/// rest), or `None` while a check with someone outside its party could not tell yet.
pub fn share_groups(n: usize, pair: impl Fn(usize, usize) -> Option<bool>) -> Vec<Option<Vec<usize>>> {
    let mut checks = vec![vec![None; n]; n];
    let mut group: Vec<usize> = (0..n).collect();
    fn root(g: &mut [usize], i: usize) -> usize {
        let mut r = i;
        while g[r] != r {
            r = g[r];
        }
        g[i] = r;
        r
    }
    for i in 0..n {
        for j in i + 1..n {
            let c = pair(i, j);
            (checks[i][j], checks[j][i]) = (c, c);
            if c == Some(true) {
                let (a, b) = (root(&mut group, i), root(&mut group, j));
                group[a] = b;
            }
        }
    }
    let roots: Vec<usize> = (0..n).map(|i| root(&mut group, i)).collect();
    (0..n)
        .map(|i| {
            let others = (0..n).filter(|&j| j != i);
            let unknown = others.clone().any(|j| roots[j] != roots[i] && checks[i][j].is_none());
            (!unknown).then(|| others.filter(|&j| roots[j] == roots[i]).collect())
        })
        .collect()
}

/// Where the kill count shown for a character comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum KillSource {
    /// The monster HP bars it sees: one per monster it hit.
    #[default]
    Bars,
    /// Its own EXP messages: it shares EXP with no other character here, so every message is a
    /// monster it killed (also those that died from the first hit and never showed a bar).
    OwnExp,
    /// Its EXP messages while it shares EXP: every monster its party killed in sharing range.
    Party,
}

/// EXP messages (party kills) in the last minutes needed to compare a character's own hits
/// with its party's kills.
pub const PARTY_EVIDENCE: u64 = 10;
/// A character that shares EXP with `n - 1` others shows the party's kills when its own bar
/// kills stay below this part of an equal share (`party / n`): it supports and rarely hits, or
/// its fights are hidden. It goes back to its own kills from `OWN_AGAIN` of an equal share.
pub const PARTY_BELOW: f64 = 0.25;
pub const OWN_AGAIN: f64 = 0.4;

/// What is known about a character's kills right now.
#[derive(Clone, Copy, Debug, Default)]
pub struct KillSituation {
    /// Its battle log delivers EXP messages.
    pub exp_works: bool,
    /// The number of other characters it shares EXP with (`Some(0)`: checked, nobody), `None`
    /// while unknown.
    pub sharing: Option<usize>,
    /// Game windows cover the place where the bars of its monsters show.
    pub covered: bool,
    /// Its own bar kills and its EXP messages in the last `WINDOW` seconds.
    pub bars_recent: u64,
    pub exp_recent: u64,
}

/// The source of the kill count, given the one used so far.
pub fn kill_source(s: &KillSituation, _prev: KillSource) -> KillSource {
    // Only the character's own kills count, never the party's: its EXP messages when it shares
    // EXP with nobody (one message per monster it killed), otherwise the HP bars of the
    // monsters it hit.
    if s.exp_works && s.sharing == Some(0) {
        KillSource::OwnExp
    } else {
        KillSource::Bars
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_of_the_count() {
        let s = |sharing, covered, bars, exp| KillSituation { exp_works: true, sharing, covered, bars_recent: bars, exp_recent: exp };
        use KillSource::*;
        // Alone (or nobody here shares its EXP): its EXP messages are its kills.
        assert_eq!(kill_source(&s(Some(0), false, 0, 30), Bars), OwnExp);
        assert_eq!(kill_source(&KillSituation { exp_works: false, ..s(Some(0), false, 0, 0) }, OwnExp), Bars);
        // Unknown yet: the bars.
        assert_eq!(kill_source(&s(None, false, 3, 30), Bars), Bars);
        // Sharing EXP with others (a party): its own kills from the bars, never the party's.
        assert_eq!(kill_source(&s(Some(1), true, 10, 52), Bars), Bars);
        assert_eq!(kill_source(&s(Some(1), false, 0, 52), Bars), Bars);
        assert_eq!(kill_source(&s(Some(4), false, 0, 57), Bars), Bars);
        assert_eq!(kill_source(&s(Some(4), false, 6, 56), Party), Bars);
    }

    #[test]
    fn same_messages_are_shared() {
        let vals = [2370u64, 2370, 2262, 2091, 371, 2370, 2262, 4740 / 2, 1055, 2370];
        let a: Vec<(f64, u64)> = vals.iter().enumerate().map(|(i, v)| (10.0 + i as f64 * 3.3, *v)).collect();
        // Read up to two seconds later or earlier, one with a +15 % EXP bonus.
        let b: Vec<(f64, u64)> = a.iter().enumerate().map(|(i, (t, v))| (t + if i % 2 == 0 { 1.7 } else { -1.2 }, *v)).collect();
        let bonus: Vec<(f64, u64)> = a.iter().map(|(t, v)| (t + 0.4, (*v as f64 * 1.15) as u64)).collect();
        let now = 60.0;
        assert_eq!(shares(&a, &b, 0.0, now), Some(true));
        assert_eq!(shares(&b, &a, 0.0, now), Some(true));
        assert_eq!(shares(&a, &bonus, 0.0, now), Some(true));
        // Too few messages yet.
        assert_eq!(shares(&a[..4], &b[..4], 0.0, 30.0), None);
        // A character that gets no EXP while the other one does is not in its party.
        assert_eq!(shares(&a, &[], 0.0, now), Some(false));
        // Only the time both were on the map counts.
        assert_eq!(shares(&a, &b, 45.0, now), None);
    }

    #[test]
    fn unclear_is_not_decided() {
        // Half of the messages pair up (values misread, several kills read at once): neither.
        let a: Vec<(f64, u64)> = (0..12).map(|i| (10.0 + i as f64 * 3.0, 1000 + i as u64 * 37)).collect();
        let b: Vec<(f64, u64)> = a.iter().enumerate().map(|(i, (t, v))| (t + 0.8, if i % 2 == 0 { *v } else { v + 500 })).collect();
        assert_eq!(shares(&a, &b, 0.0, 60.0), None);
    }
}
