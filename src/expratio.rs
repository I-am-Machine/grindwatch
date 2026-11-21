//! How much of the EXP the battle log's lines show, measured against the EXP bar.
//!
//! A small battle log (four lines in a window of its own) cannot keep up with a party: two EXP
//! lines per kill, and the same values again and again, so lines scroll by unread or look just
//! like the ones before. The lines then show only part of the EXP (about half on the user's party
//! clients), while the bar, read through the EXP table, shows all of it, though in coarse steps
//! (at level 66 one pixel is 780,000 EXP, a few minutes of party hunting) and with gaps (the chat
//! window covers the end of the fill on many clients). So the lines give the rate's shape and the
//! bar its size.
//!
//! Samples of both totals are taken right when the bar steps to its next pixel: then the bar total
//! sits on a pixel boundary, and the EXP between two samples is known to the pixel, without the
//! up to two pixels of error a sample at any moment has. The samples of the last hour (longer
//! while the bar moves slowly, until it moved `TARGET_PX`) are cut into segments of at least ten
//! minutes, each with bar EXP and line EXP. A segment with a misread bar (a false level-up adds a
//! whole level) gives an absurd ratio or one far off the others and is left out; the ratio is the
//! bar EXP of the rest over their line EXP.

use std::collections::VecDeque;

/// Seconds between samples at least.
pub const SAMPLE_EVERY: f64 = 30.0;
/// Shortest segment, and the bar pixels it must have moved.
pub const SEGMENT: f64 = 600.0;
pub const SEG_PX: f64 = 3.0;
/// Bar time looked at: this much, and further back until the bar moved `TARGET_PX` pixels in it,
/// at most `HISTORY_MAX`.
pub const HISTORY: f64 = 3600.0;
pub const TARGET_PX: f64 = 30.0;
pub const HISTORY_MAX: f64 = 4.0 * 3600.0;
/// Before the first whole segment: a first estimate once this much time and bar lies behind.
pub const FIRST_SECS: f64 = 300.0;
pub const FIRST_PX: f64 = 6.0;
/// Pixels of error left in the bar's EXP of the segments together (sampled on steps).
pub const PX_ERR: f64 = 1.0;
/// Ratios outside this range are misreads (a false level-up, a bar read through another window),
/// and so is a segment further than `OUTLIER` times off the median of the others.
pub const RATIO_MAX: f64 = 4.0;
pub const RATIO_MIN: f64 = 0.25;
pub const OUTLIER: f64 = 1.5;

/// What the bar says about the lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Share {
    /// Bar EXP per line EXP.
    pub ratio: f64,
    pub segments: usize,
    /// Relative uncertainty of the bar's side.
    pub unc: f64,
    /// The line EXP and the bar EXP of the segments it rests on.
    pub lines: f64,
    pub bar: f64,
    /// The bars it was measured on: 1 for a character's own, more for characters that share EXP
    /// (`pool`).
    pub bars: usize,
}

/// A character whose bar is this far off the median of the others that share EXP with it is left
/// out of their `pool` (a bar misread through another window, a level table off for its level).
pub const POOL_OUTLIER: f64 = 1.25;

/// Whether a character's own share agrees with the one pooled for its party (`pool`) within the
/// pixel uncertainty of both and the tolerance: then its battle log misses what the party's miss,
/// and the pool sizes its lines. A character whose bar shows clearly more than the party's misses
/// lines the partners' battle logs did not make up for (its EXP/h runs on its own share then):
/// Mafioso on 21.11.2026, +31 % EXP, whose lines no partner's made up for until 1.3.303, his bar
/// 13 % over his lines, the party's within 5 %.
pub fn agrees(own: &Share, pooled: &Share, tolerance_pct: f64) -> bool {
    (own.ratio - pooled.ratio).abs() <= own.unc + pooled.unc + tolerance_pct / 100.0
}

/// One share for characters that share EXP (a party in sharing range, see `killshare`): the game
/// gives all of them every kill, and once the lines their partners read are in
/// (`killshare::missed`), their battle logs together miss the same lines. Their bars thus measure
/// the same share, each with its own pixel error, and add up: the bar EXP of all over their line
/// EXP. An EXP bonus is on a character's lines and its bar alike, so it changes nothing here. With
/// three or more, a character's share far off the median of all is left out (`POOL_OUTLIER`).
/// Pooled, the share is the same for all of them, and so are their EXP/h but for their bonus; two
/// characters sized each by its own bar alone would differ by their pixel errors.
pub fn pool(shares: &[Share]) -> Option<Share> {
    let mut ratios: Vec<f64> = shares.iter().map(|s| s.ratio).collect();
    ratios.sort_by(f64::total_cmp);
    let n = ratios.len();
    if n == 0 {
        return None;
    }
    let median = if n % 2 == 1 { ratios[n / 2] } else { (ratios[n / 2 - 1] + ratios[n / 2]) / 2.0 };
    let kept: Vec<&Share> = shares.iter().filter(|s| n < 3 || (median / POOL_OUTLIER..=median * POOL_OUTLIER).contains(&s.ratio)).collect();
    let (lines, bar) = kept.iter().fold((0.0, 0.0), |a, s| (a.0 + s.lines, a.1 + s.bar));
    if lines <= 0.0 || bar <= 0.0 {
        return None;
    }
    // The pixel errors of the bars are independent of each other.
    let err = kept.iter().map(|s| (s.unc * s.bar).powi(2)).sum::<f64>().sqrt();
    Some(Share { ratio: bar / lines, segments: kept.iter().map(|s| s.segments).sum(), unc: err / bar, lines, bar, bars: kept.iter().map(|s| s.bars).sum() })
}

impl Share {
    /// Allowed deviation before the lines count as wrong.
    pub fn allowed(&self, tolerance_pct: f64) -> f64 {
        (tolerance_pct / 100.0).max(self.unc)
    }

    /// The lines miss EXP: rates and totals from them are scaled by `ratio`.
    pub fn missing(&self, tolerance_pct: f64) -> bool {
        self.ratio > 1.0 + self.allowed(tolerance_pct)
    }

    /// The lines show more than the bar (likely a level table issue): they stay as they are.
    pub fn excess(&self, tolerance_pct: f64) -> bool {
        self.ratio < 1.0 - self.allowed(tolerance_pct)
    }

    /// The factor for line EXP: the ratio when lines are missing, else 1.
    pub fn factor(&self, tolerance_pct: f64) -> f64 {
        if self.missing(tolerance_pct) {
            self.ratio
        } else {
            1.0
        }
    }
}

/// (time, line EXP total, bar EXP total) samples of one character.
#[derive(Clone, Debug, Default)]
pub struct LineShare {
    samples: VecDeque<(f64, f64, f64)>,
}

impl LineShare {
    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// Takes a sample: call when the bar just stepped up (its total grew this moment), with the
    /// running totals of line EXP and bar EXP. At most one every `SAMPLE_EVERY` seconds; totals
    /// that went down (a restart of either count) start over.
    pub fn sample(&mut self, now: f64, lines: f64, bar: f64) {
        if let Some(&(t, l, b)) = self.samples.back() {
            if lines < l || bar < b {
                self.samples.clear();
            } else if now - t < SAMPLE_EVERY {
                return;
            }
        }
        self.samples.push_back((now, lines, bar));
        // The history is bar time: while the fill stays covered, the last samples still count.
        while self.samples.len() > 2 && self.samples[1].0 < now - HISTORY_MAX {
            self.samples.pop_front();
        }
    }

    /// Segments of the samples, newest first: (line EXP, bar EXP).
    fn segments(&self, px_exp: f64) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        let Some(&newest) = self.samples.back() else { return out };
        let (mut end, mut px) = (newest, 0.0);
        for &s in self.samples.iter().rev().skip(1) {
            let enough = newest.0 - end.0 >= HISTORY && px >= TARGET_PX;
            if enough || newest.0 - s.0 > HISTORY_MAX {
                break;
            }
            if end.0 - s.0 >= SEGMENT && end.2 - s.2 >= SEG_PX * px_exp {
                out.push((end.1 - s.1, end.2 - s.2));
                px += (end.2 - s.2) / px_exp;
                end = s;
            }
        }
        // Not one whole segment yet: everything since the first sample, once it is enough.
        let first = self.samples[0];
        if out.is_empty() && newest.0 - first.0 >= FIRST_SECS && newest.2 - first.2 >= FIRST_PX * px_exp {
            out.push((newest.1 - first.1, newest.2 - first.2));
        }
        out
    }

    /// The bar against the lines, once it moved enough. `px_exp`: EXP of one bar pixel at the
    /// current level.
    pub fn share(&self, px_exp: f64) -> Option<Share> {
        if px_exp <= 0.0 {
            return None;
        }
        let segs = self.segments(px_exp);
        let mut ratios: Vec<f64> = segs.iter().filter(|(l, _)| *l > 0.0).map(|(l, b)| b / l).filter(|r| (RATIO_MIN..=RATIO_MAX).contains(r)).collect();
        if ratios.is_empty() {
            return None;
        }
        ratios.sort_by(f64::total_cmp);
        let n = ratios.len();
        let median = if n % 2 == 1 { ratios[n / 2] } else { (ratios[n / 2 - 1] + ratios[n / 2]) / 2.0 };
        let kept: Vec<&(f64, f64)> = segs.iter().filter(|(l, b)| *l > 0.0 && (median / OUTLIER..=median * OUTLIER).contains(&(b / l))).collect();
        let (lines, bar) = kept.iter().fold((0.0, 0.0), |a, s| (a.0 + s.0, a.1 + s.1));
        if lines <= 0.0 || bar <= 0.0 {
            return None;
        }
        // Every segment left out breaks the run, and its ends add a pixel of error each.
        let left_out = segs.len() - kept.len();
        let unc = PX_ERR * (1 + left_out) as f64 / (bar / px_exp);
        Some(Share { ratio: bar / lines, segments: kept.len(), unc, lines, bar, bars: 1 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Level 66 (329 M EXP over 421 px), the user's party: about 3,150 EXP per second.
    const PX: f64 = 329_121_800.0 / 421.0;
    const PARTY: f64 = 3150.0;

    /// One second at a time for `secs`: lines show `seen` of the EXP, the bar all of it in whole
    /// pixels of `px` EXP (plus `extra` misread on top), sampled when it steps.
    struct Hunt {
        t: f64,
        exp: f64,
        extra: f64,
        px: f64,
        s: LineShare,
    }

    impl Hunt {
        fn new(px: f64) -> Self {
            Self { t: 0.0, exp: 0.0, extra: 0.0, px, s: LineShare::default() }
        }

        fn run(&mut self, secs: f64, per_s: f64, seen: f64) {
            let end = self.t + secs;
            while self.t < end {
                let before = (self.exp / self.px).floor();
                self.t += 1.0;
                self.exp += per_s;
                if (self.exp / self.px).floor() > before {
                    let bar = (self.exp / self.px).floor() * self.px + self.extra;
                    self.s.sample(self.t, self.exp * seen, bar);
                }
            }
        }

        fn share(&self) -> Option<Share> {
            self.s.share(self.px)
        }
    }

    #[test]
    fn half_the_lines_double_the_rate() {
        let mut h = Hunt::new(PX);
        h.run(600.0, PARTY, 0.52);
        assert_eq!(h.share(), None, "der Balken stand erst wenige Pixel weiter");
        h.run(7200.0, PARTY, 0.52);
        let sh = h.share().unwrap();
        assert!((sh.ratio - 1.0 / 0.52).abs() < 0.02, "{sh:?}");
        assert!(sh.unc < 0.04 && sh.missing(3.0), "{sh:?}");
        assert!((sh.factor(3.0) - sh.ratio).abs() < 1e-9);
    }

    #[test]
    fn a_fast_bar_gives_a_first_estimate_soon() {
        // Level 56: a pixel is 126,000 EXP, the party fills 25 px in ten minutes.
        let mut h = Hunt::new(53_155_200.0 / 421.0);
        h.run(420.0, PARTY, 0.5);
        let sh = h.share().unwrap();
        assert!((sh.ratio - 2.0).abs() < 0.1, "{sh:?}");
    }

    #[test]
    fn consistent_lines_stay_as_they_are() {
        let mut h = Hunt::new(PX);
        h.run(7200.0, PARTY, 1.0);
        let sh = h.share().unwrap();
        assert!((sh.ratio - 1.0).abs() < 0.02, "{sh:?}");
        assert!(!sh.missing(3.0) && !sh.excess(3.0), "{sh:?}");
        assert_eq!(sh.factor(3.0), 1.0);
        // Lines that show more than the bar (a level table off) stay too.
        let mut h = Hunt::new(PX);
        h.run(7200.0, PARTY, 1.3);
        let sh = h.share().unwrap();
        assert!(sh.excess(3.0) && sh.factor(3.0) == 1.0, "{sh:?}");
    }

    #[test]
    fn a_false_level_up_does_not_count() {
        // -Bianca-: one misread level-up adds a whole level (329 M) to the bar in one segment.
        let mut h = Hunt::new(PX);
        h.run(3000.0, PARTY, 0.55);
        h.extra += 329_121_800.0;
        h.run(4000.0, PARTY, 0.55);
        let sh = h.share().unwrap();
        assert!((sh.ratio - 1.0 / 0.55).abs() < 0.04, "{sh:?}");
        // A smaller misread (three pixels too many) is far off the other segments.
        let mut h = Hunt::new(PX);
        h.run(3000.0, PARTY, 0.55);
        h.extra += 3.0 * PX;
        h.run(4000.0, PARTY, 0.55);
        let sh = h.share().unwrap();
        assert!((sh.ratio - 1.0 / 0.55).abs() < 0.06, "{sh:?}");
    }

    #[test]
    fn a_covered_bar_keeps_the_last_samples() {
        // The end of the fill goes under the chat window: no samples for three hours while the
        // lines run on; the ratio seen before stays.
        let mut h = Hunt::new(PX);
        h.run(7200.0, PARTY, 0.5);
        let before = h.share().unwrap();
        let s = h.s.clone();
        h.s = LineShare::default();
        h.run(10_800.0, PARTY, 0.5);
        h.s = s;
        assert_eq!(h.share(), Some(before));
        // Visible again: the bar's EXP over the covered part (at the level-up) agrees with the
        // lines over the same time.
        h.run(900.0, PARTY, 0.5);
        let after = h.share().unwrap();
        assert!((after.ratio - 2.0).abs() < 0.04, "{after:?}");
    }

    #[test]
    fn a_restarted_count_starts_over() {
        let mut h = Hunt::new(PX);
        h.run(7200.0, PARTY, 0.5);
        h.s.sample(7300.0, 0.0, 0.0);
        assert_eq!(h.share(), None);
    }

    /// Three characters in one party, their battle logs together with the partners' lines show
    /// 55 % of the EXP; one has +6.67 % EXP (on his lines and his bar). Each bar alone measures
    /// the share to its pixels; pooled, all three get one share, closer to the truth than the
    /// worst one alone and surer than each.
    #[test]
    fn characters_sharing_exp_pool_their_bars() {
        let run = |px: f64, per_s: f64, secs: f64| {
            let mut h = Hunt::new(px);
            h.run(secs, per_s, 0.55);
            h.share().unwrap()
        };
        // A short hour on level 66: each bar moved some 14 px, a pixel is 7 % of that.
        let own = [run(PX, PARTY, 3600.0), run(PX, PARTY * 1.0667, 3600.0), run(PX * 1.02, PARTY, 3600.0)];
        let p = pool(&own).unwrap();
        let truth = 1.0 / 0.55;
        let worst = own.iter().map(|s| (s.ratio / truth - 1.0).abs()).fold(0.0, f64::max);
        eprintln!("einzeln {:?}, zusammen {:.4} (Wahrheit {truth:.4})", own.iter().map(|s| s.ratio).collect::<Vec<_>>(), p.ratio);
        assert!((p.ratio / truth - 1.0).abs() <= worst + 1e-9, "{p:?}");
        assert!(own.iter().all(|s| p.unc < s.unc), "{p:?} {own:?}");
        assert_eq!(p.bars, 3);
        // A bar misread far off the others does not pull the party's share.
        let mut off = own;
        off[2].ratio *= 1.6;
        off[2].bar *= 1.6;
        let q = pool(&off).unwrap();
        assert_eq!(q.bars, 2);
        assert!((q.ratio / truth - 1.0).abs() < 0.05, "{q:?}");
        // Alone, a character's own share is the pool.
        let one = pool(&own[..1]).unwrap();
        assert!(one.ratio == own[0].ratio && one.bars == 1 && (one.unc - own[0].unc).abs() < 1e-12, "{one:?}");
        assert_eq!(pool(&[]), None);
        // Each of the three agrees with the pool within the pixels; one whose battle log missed
        // 13 % more than the party's (Mafioso on 21.11.2026) does not, and keeps its own share.
        assert!(own.iter().all(|s| agrees(s, &p, 3.0)), "{own:?} {p:?}");
        let mut h = Hunt::new(PX);
        h.run(3600.0, PARTY, 0.55 * 0.87);
        let short = h.share().unwrap();
        assert!(!agrees(&short, &pool(&[own[0], own[1], short]).unwrap(), 3.0), "{short:?}");
    }

    #[test]
    fn a_still_bar_says_nothing() {
        let mut h = Hunt::new(PX);
        h.run(7200.0, 100.0, 0.5);
        assert_eq!(h.share(), None);
    }
}
