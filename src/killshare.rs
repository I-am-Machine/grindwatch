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
/// Seconds of messages kept per character.
pub const KEEP_SECS: f64 = WINDOW + 60.0;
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

/// A partner's line is taken over only once it is this old: a line may stay on screen for over a
/// minute before its own battle log is done reading it (72 s seen in a recording of the user's
/// party on 17.10.2026), and taken before that it would count twice.
pub const MISSED_AFTER: f64 = 90.0;
/// The same value read further apart than `PAIR_SECS` is still the same line up to this far: one
/// battle log read late.
pub const LATE_SECS: f64 = 15.0;
/// The character shares EXP around a line when the two battle logs' lines pair up within this
/// before and after it (it was not dead, away or out of range then).
pub const AROUND_SECS: f64 = 12.0;

/// One to one, the nearest in time first, within `tol`, of the lines in `a` and `b` not paired yet
/// (`pa`, `pb`) for which `fits` holds; the pairs it made. The nearest first: a line read late must
/// not take the copy of the next kill with the same EXP and leave that kill's line without its
/// partner.
fn pair_up(a: &[(f64, u64)], b: &[(f64, u64)], pa: &mut [bool], pb: &mut [bool], tol: f64, fits: impl Fn(u64, u64) -> bool) -> Vec<(usize, usize)> {
    let mut cand: Vec<(f64, usize, usize)> = Vec::new();
    for (i, x) in a.iter().enumerate().filter(|(i, _)| !pa[*i]) {
        for (j, y) in b.iter().enumerate().filter(|(j, _)| !pb[*j]) {
            let d = (x.0 - y.0).abs();
            if d <= tol && fits(x.1, y.1) {
                cand.push((d, i, j));
            }
        }
    }
    cand.sort_by(|p, q| p.0.total_cmp(&q.0));
    let mut made = Vec::new();
    for (_, i, j) in cand {
        if !pa[i] && !pb[j] {
            (pa[i], pb[j]) = (true, true);
            made.push((i, j));
        }
    }
    made
}

/// Values below this are left out when the factor between two characters is looked for: the game
/// rounds every line to a whole EXP, and on 46 EXP one EXP is 2 %.
const FACTOR_MIN_EXP: u64 = 200;
/// Ratios within this of each other are the same factor (the rounding of lines from 200 EXP on).
const FACTOR_SPREAD: f64 = 0.005;
/// A factor this close to 1 is none: both get the same values, and they pair only as equal.
const FACTOR_ONE: f64 = 0.003;

/// The constant factor between the lines of two characters that share EXP, `own` per `other`'s:
/// 1 without an EXP bonus between them, 1.0667 for one with +6.67 % against one without (the game
/// gives each the party's EXP of a kill times its own bonus). The median of the densest cluster of
/// the ratios of lines read within `PAIR_SECS` of each other, refined over the lines it pairs up;
/// `None` while no lines are near each other.
fn factor(own: &[(f64, u64)], other: &[(f64, u64)]) -> Option<f64> {
    let big = |l: &[(f64, u64)]| -> Vec<(f64, u64)> { l.iter().copied().filter(|m| m.1 >= FACTOR_MIN_EXP).collect() };
    let (own, other) = (big(own), big(other));
    let mut ratios: Vec<f64> = own.iter().flat_map(|x| other.iter().filter(move |y| (x.0 - y.0).abs() <= PAIR_SECS).map(move |y| x.1 as f64 / y.1 as f64)).collect();
    if ratios.is_empty() {
        return None;
    }
    ratios.sort_by(f64::total_cmp);
    let (mut best, mut lo) = ((0usize, 1.0f64), 0usize);
    for hi in 0..ratios.len() {
        while ratios[hi] > ratios[lo] * (1.0 + FACTOR_SPREAD) {
            lo += 1;
        }
        if hi + 1 - lo > best.0 {
            best = (hi + 1 - lo, ratios[(lo + hi) / 2]);
        }
    }
    let r = best.1;
    if (r - 1.0).abs() <= FACTOR_ONE {
        return Some(1.0);
    }
    // The cluster's median is as exact as the spread allows; the lines it pairs up tell the factor
    // to a few EXP on the largest of them.
    let (mut po, mut pm) = (vec![false; other.len()], vec![false; own.len()]);
    let rough = |y: u64, x: u64| (x as f64 - r * y as f64).abs() <= x as f64 * FACTOR_SPREAD;
    let pairs = pair_up(&other, &own, &mut po, &mut pm, PAIR_SECS, rough);
    let (sy, sx) = pairs.iter().fold((0.0, 0.0), |a, &(j, i)| (a.0 + other[j].1 as f64, a.1 + own[i].1 as f64));
    Some(if sy > 0.0 { sx / sy } else { r })
}

/// The base EXP lines `other`'s battle log read that `own` lacks, from a character that shares EXP
/// with it: the game gave every one of them to both, and the window of `own` let them scroll by or
/// showed them only as a repeat. `own` holds all the character has of its own (read, estimated and
/// taken over before), `other` what the partner's battle log read itself (time first read, base
/// EXP). Lines since `from`, at least `MISSED_AFTER` old.
///
/// An EXP bonus on one side (or a different one on each) makes the values of the two a constant
/// factor apart (`factor`): the lines pair up by it, and a line taken over comes in at the value
/// this character got for that kill (the partner's times the factor). Without a bonus they pair
/// only as equal.
///
/// The two are paired one to one: the same value within `PAIR_SECS`, then within `LATE_SECS` (one
/// read late); a line left on each side within `PAIR_SECS` is the same line read differently on
/// one side (a garbled digit in a burst of lines), not a missed one. What stays of `other` is
/// missed by `own`, where the two pair up within `AROUND_SECS` before and after it (sharing then).
/// Nothing while fewer than `SHARE_MATCH` of the partner's lines pair up by value: no sharing.
/// Both are kept for `KEEP_SECS`: a partner's line whose copy here is just dropped from the end is
/// not taken.
pub fn missed(own: &[(f64, u64)], other: &[(f64, u64)], from: f64, now: f64) -> Vec<(f64, u64)> {
    let from = from.max(now - KEEP_SECS + 2.0 * LATE_SECS);
    let o: Vec<(f64, u64)> = other.iter().copied().filter(|m| m.0 >= from && m.0 <= now - MISSED_AFTER && m.1 > 0).collect();
    let mine: Vec<(f64, u64)> = own.iter().copied().filter(|m| m.0 >= from - LATE_SECS && m.1 > 0).collect();
    if o.is_empty() {
        return Vec::new();
    }
    let Some(r) = factor(&mine, &o) else { return Vec::new() };
    // The partner's value `y` and this one's `x` of the same kill: equal without a bonus, else
    // the partner's times the factor, give or take the rounding of each to a whole EXP.
    let same = |y: u64, x: u64| if r == 1.0 { x == y } else { (x as f64 - r * y as f64).abs() <= 2.0 + x as f64 * 0.0003 };
    let (mut po, mut pm) = (vec![false; o.len()], vec![false; mine.len()]);
    let paired = pair_up(&o, &mine, &mut po, &mut pm, PAIR_SECS, same).len();
    if (paired as f64) < SHARE_MATCH * o.len() as f64 {
        return Vec::new();
    }
    let at: Vec<f64> = o.iter().zip(&po).filter(|(_, p)| **p).map(|(m, _)| m.0).collect();
    pair_up(&o, &mine, &mut po, &mut pm, LATE_SECS, same);
    pair_up(&o, &mine, &mut po, &mut pm, PAIR_SECS, |_, _| true);
    let sharing = |t: f64| at.iter().any(|a| (t - AROUND_SECS..=t).contains(a)) && at.iter().any(|a| (t..=t + AROUND_SECS).contains(a));
    o.iter().zip(&po).filter(|(m, p)| !**p && sharing(m.0)).map(|(m, _)| (m.0, if r == 1.0 { m.1 } else { (m.1 as f64 * r).round() as u64 })).collect()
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

    /// A kill every 2 s for 4 minutes, values of four monsters.
    fn party() -> Vec<(f64, u64)> {
        let vals = [12523u64, 3066, 7276, 415, 9811, 4954];
        (0..120).map(|i| (10.0 + i as f64 * 2.0, vals[(i * 7 + i / 3) % vals.len()])).collect()
    }

    #[test]
    fn a_line_the_partner_read_is_added() {
        let all = party();
        // Both read the same lines, the partner up to 1.5 s later; this one missed three of them
        // (scrolled by in a burst), the partner one other.
        let own: Vec<(f64, u64)> = all.iter().enumerate().filter(|(i, _)| ![30, 31, 77].contains(i)).map(|(_, m)| *m).collect();
        let other: Vec<(f64, u64)> = all.iter().enumerate().filter(|(i, _)| *i != 50).map(|(i, m)| (m.0 + (i % 4) as f64 * 0.5, m.1)).collect();
        let now = 300.0;
        let got = missed(&own, &other, 0.0, now);
        assert_eq!(got.iter().map(|m| m.1).collect::<Vec<_>>(), [all[30].1, all[31].1, all[77].1]);
        // Taken over, they are this one's lines: never again.
        let mut have = own.clone();
        have.extend(&got);
        assert!(missed(&have, &other, 0.0, now).is_empty());
        // The partner gets the one it missed.
        assert_eq!(missed(&other, &own, 0.0, now).iter().map(|m| m.1).collect::<Vec<_>>(), [all[50].1]);
        // Not before it is `MISSED_AFTER` old: this battle log may still be reading it.
        assert_eq!(missed(&own, &other, 0.0, all[77].0 + MISSED_AFTER - 1.0).len(), 2);
    }

    #[test]
    fn a_line_read_late_or_read_differently_is_not_missed() {
        let all = party();
        let mut own = all.clone();
        // Read 12 s late (the OCR had much to do), and one digit garbled in a burst.
        own[40].0 += 12.0;
        own[60].1 = 7111;
        assert!(missed(&own, &all, 0.0, 300.0).is_empty());
        assert!(missed(&all, &own, 0.0, 300.0).is_empty());
    }

    #[test]
    fn a_partner_with_an_exp_bonus_gives_and_gets_its_lines_at_the_factor() {
        // Khabib_Normagomedov has +6.67 % EXP: the game gives him every kill of the party times
        // 1.0667, rounded down, his battle log read up to a second later.
        let all = party();
        let bonus: Vec<(f64, u64)> = all.iter().map(|(t, v)| (*t + 0.4, (*v as f64 * 1.0667) as u64)).collect();
        // The one without bonus missed four lines (two in a burst), the bonus one three others.
        let (gone_own, gone_khabib) = ([20usize, 21, 63, 92], [40usize, 77, 85]);
        let own: Vec<(f64, u64)> = all.iter().enumerate().filter(|(i, _)| !gone_own.contains(i)).map(|(_, m)| *m).collect();
        let khabib: Vec<(f64, u64)> = bonus.iter().enumerate().filter(|(i, _)| !gone_khabib.contains(i)).map(|(_, m)| *m).collect();
        let now = 300.0;
        // From him: the lines at this one's values, within a single EXP of the rounding.
        let got = missed(&own, &khabib, 0.0, now);
        let want: Vec<u64> = gone_own.iter().map(|&i| all[i].1).collect();
        assert_eq!(got.len(), want.len(), "{got:?}");
        assert!(got.iter().zip(&want).all(|(g, w)| g.1.abs_diff(*w) <= 1), "{got:?} {want:?}");
        // For him: this one's lines times his bonus, which is what the game gave him.
        let got = missed(&khabib, &own, 0.0, now);
        let want: Vec<u64> = gone_khabib.iter().map(|&i| bonus[i].1).collect();
        assert_eq!(got.len(), want.len(), "{got:?}");
        assert!(got.iter().zip(&want).all(|(g, w)| g.1.abs_diff(*w) <= 1), "{got:?} {want:?}");
        // Taken over, they are his: never again.
        let mut have = khabib.clone();
        have.extend(&got);
        assert!(missed(&have, &own, 0.0, now).is_empty());
    }

    #[test]
    fn nothing_from_a_partner_while_not_sharing() {
        let all = party();
        // Values of another party: nothing pairs up at any factor.
        let strangers: Vec<(f64, u64)> = all.iter().enumerate().map(|(i, (t, v))| (*t + 0.7, v * 3 / 2 + (i as u64 * 977) % 1300)).collect();
        let own: Vec<(f64, u64)> = all.iter().enumerate().filter(|(i, _)| i % 10 != 0).map(|(_, m)| *m).collect();
        assert!(missed(&own, &strangers, 0.0, 300.0).is_empty());
        // Dead (or away) for a minute: none of the lines then were its.
        let away: Vec<(f64, u64)> = all.iter().copied().filter(|m| !(100.0..160.0).contains(&m.0)).collect();
        assert!(missed(&away, &all, 0.0, 300.0).is_empty());
        // Only since both were on the map.
        let own: Vec<(f64, u64)> = all.iter().enumerate().filter(|(i, _)| *i != 20).map(|(_, m)| *m).collect();
        assert_eq!(missed(&own, &all, 0.0, 300.0).len(), 1);
        assert!(missed(&own, &all, all[20].0 + 1.0, 300.0).is_empty());
    }

    #[test]
    fn unclear_is_not_decided() {
        // Half of the messages pair up (values misread, several kills read at once): neither.
        let a: Vec<(f64, u64)> = (0..12).map(|i| (10.0 + i as f64 * 3.0, 1000 + i as u64 * 37)).collect();
        let b: Vec<(f64, u64)> = a.iter().enumerate().map(|(i, (t, v))| (t + 0.8, if i % 2 == 0 { *v } else { v + 500 })).collect();
        assert_eq!(shares(&a, &b, 0.0, 60.0), None);
    }
}
