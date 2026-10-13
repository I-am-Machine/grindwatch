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
    }

    pub fn forget(&mut self) {
        self.settled = None;
        self.candidate = None;
        self.peak = None;
        self.undo = None;
    }

    pub fn update(&mut self, f: f64, width: u32, credit: bool, table: &ExpTable, level: &mut u32) -> BarEvent {
        if self.width != width {
            self.width = width;
        }
        let noise = self.noise();
        let Some(settled) = self.settled else {
            match self.candidate {
                Some(c) if (c - f).abs() <= noise => {
                    self.settled = Some(f);
                    self.peak = Some(f);
                    self.candidate = None;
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
        let delta = f - settled;
        if delta > 0.0 {
            // Straight back up to where it was before a level-up: that level-up was a misread.
            if let Some(u) = self.undo.take().filter(|u| f >= u.settled - UNDO_NEAR && delta >= UNDO_RISE) {
                self.gained = u.gained;
                self.levelups = u.levelups;
                self.missing_level = u.missing_level;
                *level = u.level;
                self.peak = Some(u.peak);
                self.false_levelups += 1;
            }
            // Only what lies above the highest fill of this level is new EXP.
            let peak = self.peak.unwrap_or(settled).max(settled);
            self.peak = Some(peak.max(f));
            match need(table, *level) {
                Some(n) => {
                    let g = (f - peak).max(0.0) * n as f64;
                    if credit {
                        self.gained += g;
                    }
                    BarEvent::Gain(g)
                }
                None => {
                    if credit {
                        self.missing_level = Some(*level);
                    }
                    BarEvent::NoTable(*level)
                }
            }
        } else if delta < -0.5 || (settled >= 0.6 && f < settled - 0.3) {
            if self.undo.is_none() {
                let peak = self.peak.unwrap_or(settled).max(settled);
                self.undo = Some(LevelUndo { settled, peak, gained: self.gained, levelups: self.levelups, missing_level: self.missing_level, level: *level });
            }
            let a = need(table, *level);
            // The rest of the old level counts from its highest fill.
            let from = self.peak.unwrap_or(settled).max(settled);
            *level += 1;
            let b = need(table, *level);
            self.peak = Some(f);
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
        let n60 = 110_222_400f64;
        let n61 = 132_266_800f64;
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
        let mut lvl = 80u32;
        for f in [0.70, 0.70, 0.30, 0.30] {
            bt.update(f, 200, true, &t, &mut lvl);
        }
        assert_eq!(lvl, 81);
        let mut bt = BarTracker::default();
        let mut lvl = 80u32;
        for f in [0.70, 0.70, 0.60, 0.60] {
            bt.update(f, 200, true, &t, &mut lvl);
        }
        assert_eq!(lvl, 80);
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
        let mut lvl = 40u32;
        bt.update(0.3, 200, true, &t, &mut lvl);
        bt.update(0.3, 200, true, &t, &mut lvl);
        bt.update(0.4, 200, true, &t, &mut lvl);
        assert_eq!(bt.update(0.4, 200, true, &t, &mut lvl), BarEvent::NoTable(40));
        assert_eq!(bt.missing_level, Some(40));
    }
}
