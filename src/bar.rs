use crate::exptable::{need, ExpTable};
use crate::imageops::Rgba;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct BarCalib {
    pub fill: [f32; 3],
    pub empty: [f32; 3],
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

pub fn column_colors(img: &Rgba) -> Vec<[f32; 3]> {
    let h = img.h;
    let (r0, r1) = if h <= 2 {
        (0, h)
    } else {
        let a = h / 4;
        let b = (h - h / 4).max(a + 1);
        (a, b)
    };
    (0..img.w)
        .map(|x| {
            let mut ch: [Vec<u8>; 3] = [vec![], vec![], vec![]];
            for y in r0..r1 {
                let p = img.px(x, y);
                for c in 0..3 {
                    ch[c].push(p[c]);
                }
            }
            let mut out = [0f32; 3];
            for c in 0..3 {
                ch[c].sort_unstable();
                out[c] = ch[c][ch[c].len() / 2] as f32;
            }
            out
        })
        .collect()
}

pub fn calibrate(img: &Rgba) -> Result<BarCalib, String> {
    if img.w < 20 || img.h < 1 {
        return Err("Balken-Bereich zu klein (mindestens 20 Pixel breit)".into());
    }
    let cols = column_colors(img);
    let lum = |c: &[f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let mut a = *cols.iter().min_by(|x, y| lum(x).total_cmp(&lum(y))).unwrap();
    let mut b = *cols.iter().max_by(|x, y| lum(x).total_cmp(&lum(y))).unwrap();
    let mut assign = vec![false; cols.len()];
    for _ in 0..20 {
        for (i, c) in cols.iter().enumerate() {
            assign[i] = dist2(*c, b) < dist2(*c, a);
        }
        let mean = |want: bool| {
            let sel: Vec<&[f32; 3]> = cols.iter().zip(&assign).filter(|(_, s)| **s == want).map(|(c, _)| c).collect();
            if sel.is_empty() {
                return None;
            }
            let mut m = [0f32; 3];
            for c in &sel {
                for k in 0..3 {
                    m[k] += c[k];
                }
            }
            Some(m.map(|v| v / sel.len() as f32))
        };
        match (mean(false), mean(true)) {
            (Some(na), Some(nb)) => {
                a = na;
                b = nb;
            }
            _ => break,
        }
    }
    if dist2(a, b).sqrt() < 30.0 {
        return Err("Balken hat zu wenig Kontrast. Kalibrieren, wenn der Balken teilweise gefüllt ist.".into());
    }
    let left = (cols.len() / 10).max(3).min(cols.len());
    let left_b = assign[..left].iter().filter(|s| **s).count();
    let fill_is_b = left_b * 2 >= left;
    let (fill, empty) = if fill_is_b { (b, a) } else { (a, b) };
    Ok(BarCalib { fill, empty })
}

pub fn column_fill(cols: &[[f32; 3]], cal: &BarCalib) -> Vec<Option<f32>> {
    let d: [f32; 3] = [cal.fill[0] - cal.empty[0], cal.fill[1] - cal.empty[1], cal.fill[2] - cal.empty[2]];
    let len2: f32 = d.iter().map(|v| v * v).sum();
    let len = len2.sqrt();
    cols.iter()
        .map(|c| {
            let v = [c[0] - cal.empty[0], c[1] - cal.empty[1], c[2] - cal.empty[2]];
            let t = (v[0] * d[0] + v[1] * d[1] + v[2] * d[2]) / len2;
            let proj = [d[0] * t, d[1] * t, d[2] * t];
            let perp = ((v[0] - proj[0]).powi(2) + (v[1] - proj[1]).powi(2) + (v[2] - proj[2]).powi(2)).sqrt();
            let tc = t.clamp(0.0, 1.0);
            let overshoot = if t < 0.0 { -t } else if t > 1.0 { t - 1.0 } else { 0.0 };
            if perp > 0.45 * len || overshoot > 0.6 {
                None
            } else {
                Some(tc)
            }
        })
        .collect()
}

pub fn measure(img: &Rgba, cal: &BarCalib) -> Option<f64> {
    let cols = column_colors(img);
    let t = column_fill(&cols, cal);
    let w = t.len();
    if w == 0 {
        return None;
    }
    let bad = t.iter().filter(|v| v.is_none()).count();
    if bad * 2 > w {
        return None;
    }
    let mut pre_fill_cost = vec![0f32; w + 1];
    let mut suf_empty_cost = vec![0f32; w + 1];
    for i in 0..w {
        pre_fill_cost[i + 1] = pre_fill_cost[i] + t[i].map_or(0.5, |v| 1.0 - v);
    }
    for i in (0..w).rev() {
        suf_empty_cost[i] = suf_empty_cost[i + 1] + t[i].unwrap_or(0.5);
    }
    let mut best_b = 0usize;
    let mut best = f32::MAX;
    for b in 0..=w {
        let c = pre_fill_cost[b] + suf_empty_cost[b];
        if c < best - 1e-6 {
            best = c;
            best_b = b;
        }
    }
    let k = 2usize;
    let lo = best_b.saturating_sub(k);
    let hi = (best_b + k).min(w);
    let mut p = lo as f32;
    for x in lo..hi {
        p += t[x].unwrap_or(if x < best_b { 1.0 } else { 0.0 });
    }
    Some((p as f64 / w as f64).clamp(0.0, 1.0))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BarEvent {
    None,
    Baseline,
    Gain(f64),
    LevelUp,
    Drop(f64),
    NoTable(u32),
}

/// A level-up taken from a shrinking bar, with what was counted before it: a bar that comes back
/// up to where it was with its next change was misread (a fade, a cover), not levelled up.
#[derive(Debug, Clone)]
struct LevelUndo {
    settled: f64,
    peak: f64,
    gained: f64,
    levelups: u32,
    missing_level: Option<u32>,
    level: u32,
}

/// The next change after a level-up that undoes it: back up to within this of the fill before.
const UNDO_NEAR: f64 = 0.05;
/// ... and at least this much higher than the fill after the level-up.
const UNDO_RISE: f64 = 0.2;
/// A fill this much below the one before is the next level, once the level is known to be at
/// least the fill before (the end of the fill was under a cover): a death takes off a hundredth
/// at most, and a bar that only read short comes back up and is undone.
const HIDDEN_DROP: f64 = 0.3;
/// Updates the header's level has to stay one above the levels seen before it counts as a
/// level-up the bar missed (about 15 s: a misread header flips back sooner).
const HEADER_HOLD: u32 = 20;
/// A drop this many updates before such a header level-up was the fill falling to the new
/// level (the header follows the bar by half a minute or so).
const DROP_RECENT: u32 = 120;

#[derive(Debug, Clone, Default)]
pub struct BarTracker {
    pub settled: Option<f64>,
    candidate: Option<f64>,
    pub gained: f64,
    pub lost: f64,
    pub levelups: u32,
    pub missing_level: Option<u32>,
    pub width: u32,
    /// Highest fill of this level so far: a bar that shrank (misread, partly covered) and grows
    /// back gains nothing until it is past it again. Without this, every misread that sank and
    /// came back added its height once more.
    peak: Option<f64>,
    undo: Option<LevelUndo>,
    /// Level-ups taken back because the bar came straight back up.
    pub false_levelups: u32,
    /// The end of the fill lay under a cover since the last reading (the chat window over the
    /// left part of the bar): the bar is at least as full as read last, so a reading far below
    /// it is the next level, however low the last one was. Set by the caller, cleared by the
    /// next settled reading.
    pub hidden: bool,
    /// The highest level the updates were given or the bar reached itself. The header one above
    /// it for `HEADER_HOLD` updates is a level-up the bar did not show (the fill end covered or
    /// the strip unreadable then): the rest of the old level is credited after the fact. The
    /// header's old level after the bar's own level-up is lag, not a correction.
    max_level: Option<u32>,
    /// The header's level one above `max_level`, and the updates it held for.
    raised: Option<(u32, u32)>,
    /// The last drop booked (the EXP taken off, updates since): a header level-up right after
    /// it was that drop, which is then taken back.
    last_drop: Option<(f64, u32)>,
    /// After a header level-up with no drop before it: the next settled reading is the new
    /// level's fill, counted from zero, not a change of the old one.
    fresh_level: bool,
}

impl BarTracker {
    pub fn noise(&self) -> f64 {
        0.6 / self.width.max(1) as f64
    }

    pub fn reset_counters(&mut self) {
        self.gained = 0.0;
        self.lost = 0.0;
        self.levelups = 0;
        self.missing_level = None;
        self.undo = None;
        self.last_drop = None;
    }

    pub fn forget(&mut self) {
        self.settled = None;
        self.candidate = None;
        self.peak = None;
        self.undo = None;
        self.hidden = false;
        self.fresh_level = false;
        self.last_drop = None;
    }

    /// Books `frac` of `level` as gained; without a table for the level, notes the level.
    fn book(&mut self, frac: f64, credit: bool, table: &ExpTable, level: u32) -> BarEvent {
        match need(table, level) {
            Some(n) => {
                let g = frac.max(0.0) * n as f64;
                if credit {
                    self.gained += g;
                }
                BarEvent::Gain(g)
            }
            None => {
                if credit {
                    self.missing_level = Some(level);
                }
                BarEvent::NoTable(level)
            }
        }
    }

    /// The header reports a level the bar did not show: the rest of the old level above its
    /// highest fill was gained unseen. A drop booked shortly before was the fill falling to the
    /// new level's, so it is taken back and the fill now stands at the new level. Without one
    /// the fill read last may still be the old level's: the next settled reading is the new
    /// level's.
    fn header_levelup(&mut self, credit: bool, table: &ExpTable, old: u32, new: u32) {
        let Some(settled) = self.settled else { return };
        let from = self.peak.unwrap_or(settled).max(settled);
        let drop = self.last_drop.take().filter(|d| d.1 <= DROP_RECENT);
        self.undo = None;
        self.candidate = None;
        if credit {
            self.levelups += 1;
            match need(table, old) {
                Some(a) => self.gained += (1.0 - from).max(0.0) * a as f64,
                None => self.missing_level = Some(old),
            }
            if let Some((l, _)) = drop {
                self.lost = (self.lost - l).max(0.0);
            }
        }
        if drop.is_some() {
            self.peak = Some(settled);
            self.book(settled, credit, table, new);
        } else {
            self.settled = None;
            self.peak = None;
            self.fresh_level = true;
        }
    }

    pub fn update(&mut self, f: f64, width: u32, credit: bool, table: &ExpTable, level: &mut u32) -> BarEvent {
        if self.width != width {
            self.width = width;
        }
        if let Some(d) = &mut self.last_drop {
            d.1 += 1;
        }
        // The header's level against the levels seen: one above them, held long enough, is a
        // level-up the bar missed; further above (a new character) is taken as it is; below is
        // the header lagging behind the bar's own level-up.
        let max = self.max_level.unwrap_or(*level);
        if *level == max + 1 {
            let held = match self.raised {
                Some((l, n)) if l == *level => n + 1,
                _ => 1,
            };
            self.raised = Some((*level, held));
            if held >= HEADER_HOLD {
                self.raised = None;
                self.max_level = Some(*level);
                self.header_levelup(credit, table, max, *level);
            }
        } else {
            self.raised = None;
            if *level > max {
                self.max_level = Some(*level);
            }
        }
        if self.max_level.is_none() {
            self.max_level = Some(*level);
        }
        let noise = self.noise();
        let Some(settled) = self.settled else {
            match self.candidate {
                Some(c) if (c - f).abs() <= noise => {
                    self.settled = Some(f);
                    self.peak = Some(f);
                    self.candidate = None;
                    self.hidden = false;
                    if std::mem::take(&mut self.fresh_level) {
                        // The fill of the level the header reported: gained since the level-up.
                        return self.book(f, credit, table, *level);
                    }
                    return BarEvent::Baseline;
                }
                _ => {
                    self.candidate = Some(f);
                    return BarEvent::None;
                }
            }
        };
        if (f - settled).abs() <= noise {
            self.candidate = None;
            self.hidden = false;
            return BarEvent::None;
        }
        match self.candidate {
            Some(c) if (c - f).abs() <= noise => {}
            _ => {
                self.candidate = Some(f);
                return BarEvent::None;
            }
        }
        self.candidate = None;
        self.settled = Some(f);
        let hidden = std::mem::take(&mut self.hidden);
        let delta = f - settled;
        if delta > 0.0 {
            // Straight back up to where it was before a level-up: that level-up was a misread.
            if let Some(u) = self.undo.take().filter(|u| f >= u.settled - UNDO_NEAR && delta >= UNDO_RISE) {
                self.gained = u.gained;
                self.levelups = u.levelups;
                self.missing_level = u.missing_level;
                *level = u.level;
                self.max_level = Some(u.level);
                self.raised = None;
                self.peak = Some(u.peak);
                self.false_levelups += 1;
            }
            // Only what lies above the highest fill of this level is new EXP.
            let peak = self.peak.unwrap_or(settled).max(settled);
            self.peak = Some(peak.max(f));
            self.book(f - peak, credit, table, *level)
        } else if delta < -0.5 || (settled >= 0.6 && f < settled - 0.3) || (hidden && f < settled - HIDDEN_DROP) {
            if self.undo.is_none() {
                let peak = self.peak.unwrap_or(settled).max(settled);
                self.undo = Some(LevelUndo { settled, peak, gained: self.gained, levelups: self.levelups, missing_level: self.missing_level, level: *level });
            }
            // The header may show the new level already (the strip was unreadable for a while):
            // then this is that level-up, not one more.
            if self.raised.take().is_none() {
                *level += 1;
            }
            self.max_level = Some(*level);
            let a = need(table, *level - 1);
            // The rest of the old level counts from its highest fill.
            let from = self.peak.unwrap_or(settled).max(settled);
            let b = need(table, *level);
            self.peak = Some(f);
            self.last_drop = None;
            if credit {
                self.levelups += 1;
                match (a, b) {
                    (Some(a), Some(b)) => self.gained += (1.0 - from).max(0.0) * a as f64 + f * b as f64,
                    _ => self.missing_level = Some(if a.is_none() { *level - 1 } else { *level }),
                }
            }
            BarEvent::LevelUp
        } else {
            let l = need(table, *level).map_or(0.0, |n| -delta * n as f64);
            if credit {
                self.lost += l;
            }
            self.last_drop = Some((if credit { l } else { 0.0 }, 0));
            BarEvent::Drop(l)
        }
    }

    pub fn uncertainty(&self, table: &ExpTable, level: u32) -> f64 {
        let px = 1.0 / self.width.max(1) as f64;
        let n = need(table, level).unwrap_or(0) as f64;
        2.0 * px * n * (1 + self.levelups) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exptable::default_base_table;

    pub fn bar_img(w: u32, h: u32, frac: f64, fill: [u8; 3], empty: [u8; 3]) -> Rgba {
        let mut img = Rgba::new(w, h);
        let p = frac * w as f64;
        for y in 0..h {
            for x in 0..w {
                let cov = (p - x as f64).clamp(0.0, 1.0);
                let i = ((y * w + x) * 4) as usize;
                for c in 0..3 {
                    img.data[i + c] = (fill[c] as f64 * cov + empty[c] as f64 * (1.0 - cov)).round() as u8;
                }
                img.data[i + 3] = 255;
            }
        }
        img
    }

    const FILL: [u8; 3] = [70, 140, 255];
    const EMPTY: [u8; 3] = [35, 35, 45];

    #[test]
    fn calibrate_and_measure() {
        let cal = calibrate(&bar_img(200, 6, 0.37, FILL, EMPTY)).unwrap();
        assert!(dist2(cal.fill, [70.0, 140.0, 255.0]) < 100.0, "{:?}", cal);
        for f in [0.0, 0.004, 0.25, 0.3712, 0.5, 0.731, 0.999, 1.0] {
            let m = measure(&bar_img(200, 6, f, FILL, EMPTY), &cal).unwrap();
            assert!((m - f).abs() < 0.003, "f={} m={}", f, m);
        }
    }

    #[test]
    fn calibrate_fill_darker_than_empty() {
        let cal = calibrate(&bar_img(150, 4, 0.6, [20, 60, 20], [200, 200, 200])).unwrap();
        let m = measure(&bar_img(150, 4, 0.2, [20, 60, 20], [200, 200, 200]), &cal).unwrap();
        assert!((m - 0.2).abs() < 0.005, "{}", m);
    }

    #[test]
    fn calibration_needs_contrast() {
        assert!(calibrate(&bar_img(200, 6, 0.0, FILL, EMPTY)).is_err());
        assert!(calibrate(&bar_img(10, 6, 0.5, FILL, EMPTY)).is_err());
    }

    #[test]
    fn robust_against_text_overlay_and_border() {
        let cal = calibrate(&bar_img(200, 9, 0.5, FILL, EMPTY)).unwrap();
        let mut img = bar_img(200, 9, 0.62, FILL, EMPTY);
        for y in 0..9 {
            for x in 90..110 {
                let i = ((y * 200 + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
            for x in [0u32, 199] {
                let i = ((y * 200 + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[150, 120, 60]);
            }
        }
        let m = measure(&img, &cal).unwrap();
        assert!((m - 0.62).abs() < 0.006, "{}", m);
    }

    #[test]
    fn covered_bar_returns_none() {
        let cal = calibrate(&bar_img(200, 6, 0.5, FILL, EMPTY)).unwrap();
        let mut img = Rgba::new(200, 6);
        for px in img.data.chunks_mut(4) {
            px.copy_from_slice(&[240, 20, 200, 255]);
        }
        assert_eq!(measure(&img, &cal), None);
    }

    #[test]
    fn tracker_gain_levelup_drop() {
        let t = default_base_table();
        let mut bt = BarTracker::default();
        let mut lvl = 60u32;
        let n60 = need(&t, 60).unwrap() as f64;
        let n61 = need(&t, 61).unwrap() as f64;
        assert_eq!(bt.update(0.50, 200, true, &t, &mut lvl), BarEvent::None);
        assert_eq!(bt.update(0.50, 200, true, &t, &mut lvl), BarEvent::Baseline);
        assert_eq!(bt.update(0.501, 200, true, &t, &mut lvl), BarEvent::None);
        assert_eq!(bt.update(0.60, 200, true, &t, &mut lvl), BarEvent::None);
        match bt.update(0.60, 200, true, &t, &mut lvl) {
            BarEvent::Gain(g) => assert!((g - 0.1 * n60).abs() < 1.0),
            e => panic!("{:?}", e),
        }
        assert_eq!(bt.update(0.95, 200, true, &t, &mut lvl), BarEvent::None);
        assert_eq!(bt.update(0.02, 200, true, &t, &mut lvl), BarEvent::None);
        assert_eq!(bt.update(0.02, 200, true, &t, &mut lvl), BarEvent::LevelUp);
        assert_eq!(lvl, 61);
        let expect = 0.1 * n60 + 0.4 * n60 + 0.02 * n61;
        assert!((bt.gained - expect).abs() < 1.0, "{} vs {}", bt.gained, expect);
        bt.update(0.01, 200, true, &t, &mut lvl);
        bt.update(0.01, 200, true, &t, &mut lvl);
        assert!((bt.lost - 0.01 * n61).abs() < 1.0);
        assert_eq!(bt.levelups, 1);
    }

    #[test]
    fn levelup_vs_death() {
        let t = default_base_table();
        let mut bt = BarTracker::default();
        let mut lvl = 60u32;
        for f in [0.70, 0.70, 0.30, 0.30] {
            bt.update(f, 200, true, &t, &mut lvl);
        }
        assert_eq!(lvl, 61);
        let mut bt = BarTracker::default();
        let mut lvl = 60u32;
        for f in [0.70, 0.70, 0.60, 0.60] {
            bt.update(f, 200, true, &t, &mut lvl);
        }
        assert_eq!(lvl, 60);
        assert!(bt.lost > 0.0);
    }

    #[test]
    fn tracker_ignores_single_glitch_and_uncredited() {
        let t = default_base_table();
        let mut bt = BarTracker::default();
        let mut lvl = 70u32;
        bt.update(0.3, 200, true, &t, &mut lvl);
        bt.update(0.3, 200, true, &t, &mut lvl);
        bt.update(0.9, 200, true, &t, &mut lvl);
        bt.update(0.3, 200, true, &t, &mut lvl);
        assert_eq!(bt.gained, 0.0);
        bt.update(0.4, 200, false, &t, &mut lvl);
        bt.update(0.4, 200, false, &t, &mut lvl);
        assert_eq!(bt.gained, 0.0);
        assert_eq!(bt.settled, Some(0.4));
    }

    #[test]
    fn a_bar_that_sinks_and_comes_back_gains_nothing() {
        // A partly covered or faded bar reads short for a moment: coming back is no EXP.
        let t = default_base_table();
        let n = need(&t, 66).unwrap() as f64;
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        for f in [0.50, 0.50, 0.45, 0.45, 0.50, 0.50, 0.45, 0.45, 0.50, 0.50] {
            bt.update(f, 421, true, &t, &mut lvl);
        }
        assert_eq!(bt.gained, 0.0);
        bt.update(0.52, 421, true, &t, &mut lvl);
        bt.update(0.52, 421, true, &t, &mut lvl);
        assert!((bt.gained - 0.02 * n).abs() < 1.0, "{}", bt.gained);
    }

    #[test]
    fn a_level_up_the_bar_takes_back_at_once_is_none() {
        // -Bianca-: the bar read nearly empty twice (a fade, a cover) and then full again. Taken
        // as a level-up it added a whole level of EXP.
        let t = default_base_table();
        let n = need(&t, 66).unwrap() as f64;
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        for f in [0.70, 0.70, 0.01, 0.01] {
            bt.update(f, 421, true, &t, &mut lvl);
        }
        assert_eq!((lvl, bt.levelups), (67, 1));
        assert_eq!(bt.update(0.70, 421, true, &t, &mut lvl), BarEvent::None);
        assert!(matches!(bt.update(0.70, 421, true, &t, &mut lvl), BarEvent::Gain(_)));
        assert_eq!((lvl, bt.levelups, bt.false_levelups, bt.gained), (66, 0, 1, 0.0));
        bt.update(0.71, 421, true, &t, &mut lvl);
        bt.update(0.71, 421, true, &t, &mut lvl);
        assert!((bt.gained - 0.01 * n).abs() < 1.0, "{}", bt.gained);
        // A real level-up: the bar grows on from where it starts again.
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        for f in [0.95, 0.95, 0.02, 0.02, 0.03, 0.03, 0.40, 0.40] {
            bt.update(f, 421, true, &t, &mut lvl);
        }
        let n67 = need(&t, 67).unwrap() as f64;
        assert_eq!((lvl, bt.levelups, bt.false_levelups), (67, 1, 0));
        assert!((bt.gained - (0.05 * n + 0.40 * n67)).abs() < 1.0, "{}", bt.gained);
    }

    #[test]
    fn tracker_reports_missing_table() {
        let t = default_base_table();
        let mut bt = BarTracker::default();
        let mut lvl = 110u32;
        bt.update(0.3, 200, true, &t, &mut lvl);
        bt.update(0.3, 200, true, &t, &mut lvl);
        bt.update(0.4, 200, true, &t, &mut lvl);
        assert_eq!(bt.update(0.4, 200, true, &t, &mut lvl), BarEvent::NoTable(110));
        assert_eq!(bt.missing_level, Some(110));
    }

    #[test]
    fn a_level_up_under_a_wide_cover_counts() {
        // A chat window over the bar from 45 % on: the fill end goes under it, and the next
        // reading is the new level near empty. Taken as a drop, that swallowed the rest of the
        // level and the new level's gains up to 45 %.
        let t = default_base_table();
        let (n66, n67) = (need(&t, 66).unwrap() as f64, need(&t, 67).unwrap() as f64);
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        for f in [0.40, 0.40, 0.45, 0.45] {
            bt.update(f, 421, true, &t, &mut lvl);
        }
        bt.hidden = true;
        assert_eq!(bt.update(0.02, 421, true, &t, &mut lvl), BarEvent::None);
        assert_eq!(bt.update(0.02, 421, true, &t, &mut lvl), BarEvent::LevelUp);
        assert_eq!((lvl, bt.levelups), (67, 1));
        let expect = 0.05 * n66 + 0.55 * n66 + 0.02 * n67;
        assert!((bt.gained - expect).abs() < 1.0, "{} vs {}", bt.gained, expect);
        assert!(!bt.hidden);
        // Without the cover the same drop stays a drop.
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        for f in [0.45, 0.45, 0.02, 0.02] {
            bt.update(f, 421, true, &t, &mut lvl);
        }
        assert_eq!((lvl, bt.levelups), (66, 0));
        assert!((bt.lost - 0.43 * n66).abs() < 1.0, "{}", bt.lost);
        // A reading at the same fill after the cover clears the flag.
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        bt.update(0.45, 421, true, &t, &mut lvl);
        bt.update(0.45, 421, true, &t, &mut lvl);
        bt.hidden = true;
        bt.update(0.45, 421, true, &t, &mut lvl);
        assert!(!bt.hidden);
    }

    #[test]
    fn a_level_up_the_header_reports_after_a_drop_is_booked() {
        // The strip was unreadable at the level-up: the bar then read 2 % against 45 % before
        // (a drop); half a minute later the header shows the new level.
        let t = default_base_table();
        let (n66, n67) = (need(&t, 66).unwrap() as f64, need(&t, 67).unwrap() as f64);
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        for f in [0.45, 0.45, 0.02, 0.02] {
            bt.update(f, 421, true, &t, &mut lvl);
        }
        assert_eq!(lvl, 66);
        assert!(bt.lost > 0.0);
        let mut hdr = 67u32;
        for _ in 0..HEADER_HOLD - 1 {
            assert_eq!(bt.update(0.02, 421, true, &t, &mut hdr), BarEvent::None);
        }
        assert_eq!(bt.levelups, 0);
        bt.update(0.02, 421, true, &t, &mut hdr);
        assert_eq!((hdr, bt.levelups), (67, 1));
        let expect = 0.55 * n66 + 0.02 * n67;
        assert!((bt.gained - expect).abs() < 1.0, "{} vs {}", bt.gained, expect);
        assert_eq!(bt.lost, 0.0);
        // Gains at the new level count from here.
        bt.update(0.03, 421, true, &t, &mut hdr);
        bt.update(0.03, 421, true, &t, &mut hdr);
        assert!((bt.gained - (expect + 0.01 * n67)).abs() < 1.0, "{}", bt.gained);
    }

    #[test]
    fn a_level_up_the_header_reports_with_a_stale_bar_starts_the_new_level() {
        // The strip was unreadable for an hour around the level-up; the fill reads 40 % before
        // and after. The header's new level: the rest of the old level, and the fill now is the
        // new level's.
        let t = default_base_table();
        let (n66, n67) = (need(&t, 66).unwrap() as f64, need(&t, 67).unwrap() as f64);
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        bt.update(0.40, 421, true, &t, &mut lvl);
        bt.update(0.40, 421, true, &t, &mut lvl);
        let mut hdr = 67u32;
        for _ in 0..HEADER_HOLD {
            bt.update(0.40, 421, true, &t, &mut hdr);
        }
        assert_eq!(bt.levelups, 1);
        assert!((bt.gained - 0.60 * n66).abs() < 1.0, "{}", bt.gained);
        // The next settled reading is the new level's fill, counted from zero.
        assert_eq!(bt.update(0.41, 421, true, &t, &mut hdr), BarEvent::None);
        assert!(matches!(bt.update(0.41, 421, true, &t, &mut hdr), BarEvent::Gain(_)));
        assert!((bt.gained - (0.60 * n66 + 0.41 * n67)).abs() < 1.0, "{}", bt.gained);
        bt.update(0.42, 421, true, &t, &mut hdr);
        bt.update(0.42, 421, true, &t, &mut hdr);
        assert!((bt.gained - (0.60 * n66 + 0.42 * n67)).abs() < 1.0, "{}", bt.gained);
    }

    #[test]
    fn the_header_lagging_behind_the_bars_level_up_adds_nothing() {
        let t = default_base_table();
        let (n66, n67) = (need(&t, 66).unwrap() as f64, need(&t, 67).unwrap() as f64);
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        for f in [0.95, 0.95, 0.02, 0.02] {
            bt.update(f, 421, true, &t, &mut lvl);
        }
        assert_eq!((lvl, bt.levelups), (67, 1));
        let expect = 0.05 * n66 + 0.02 * n67;
        // The header still says 66 for half a minute, then 67: no second level-up.
        for _ in 0..40 {
            let mut hdr = 66u32;
            bt.update(0.02, 421, true, &t, &mut hdr);
            assert_eq!(hdr, 66);
        }
        for _ in 0..2 * HEADER_HOLD {
            let mut hdr = 67u32;
            bt.update(0.02, 421, true, &t, &mut hdr);
        }
        assert_eq!(bt.levelups, 1);
        assert!((bt.gained - expect).abs() < 1.0, "{} vs {}", bt.gained, expect);
        // The header shows the new level before the bar's drop (the strip was unreadable for a
        // while): the drop is that level-up, not one more.
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        bt.update(0.95, 421, true, &t, &mut lvl);
        bt.update(0.95, 421, true, &t, &mut lvl);
        let mut hdr = 67u32;
        bt.update(0.02, 421, true, &t, &mut hdr);
        bt.update(0.02, 421, true, &t, &mut hdr);
        assert_eq!((hdr, bt.levelups), (67, 1));
        assert!((bt.gained - expect).abs() < 1.0, "{}", bt.gained);
    }

    #[test]
    fn a_header_level_that_flips_back_is_no_level_up() {
        let t = default_base_table();
        let mut bt = BarTracker::default();
        let mut lvl = 66u32;
        bt.update(0.40, 421, true, &t, &mut lvl);
        bt.update(0.40, 421, true, &t, &mut lvl);
        for _ in 0..HEADER_HOLD - 1 {
            let mut hdr = 67u32;
            bt.update(0.40, 421, true, &t, &mut hdr);
        }
        let mut hdr = 66u32;
        bt.update(0.40, 421, true, &t, &mut hdr);
        for _ in 0..HEADER_HOLD - 1 {
            let mut hdr = 67u32;
            bt.update(0.40, 421, true, &t, &mut hdr);
        }
        assert_eq!((bt.levelups, bt.gained), (0, 0.0));
        // A new character two levels up (the engine starts a new tracker, but even so).
        let mut hdr = 68u32;
        for _ in 0..2 * HEADER_HOLD {
            bt.update(0.40, 421, true, &t, &mut hdr);
        }
        assert_eq!((bt.levelups, bt.gained), (0, 0.0));
    }
}
