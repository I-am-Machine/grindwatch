//! Rough EXP rate from the Base bar alone, for characters whose battle log shows no EXP.
//!
//! At high levels one pixel of the bar is a lot of EXP (Lv 66: about 780.000), so the bar moves
//! a pixel every few minutes. The fill between two pixel steps is unknown, but from one step to
//! the next exactly one pixel's worth of EXP was gained. The rate is therefore measured between
//! the first and the last step seen: (pixels between them) x (EXP per pixel) / (time between them).

use std::collections::VecDeque;

/// Steps needed before a rate is given (two full intervals).
pub const NEEDED: usize = 3;
/// Steps kept: the estimate follows changes in hunting speed.
const KEEP: usize = 12;
/// A drop of more than this many pixels is a level-up (the bar starts over).
const LEVEL_UP_DROP: u32 = 20;

#[derive(Debug, Clone, Default)]
pub struct BarSteps {
    len: u32,
    last: Option<u32>,
    /// A changed pixel count must be read twice before it counts (one-frame glitches).
    pending: Option<u32>,
    cum: u32,
    /// (time, pixels gained since the first step) at every step.
    steps: VecDeque<(f64, u32)>,
}

impl BarSteps {
    pub fn reset(&mut self) {
        *self = BarSteps::default();
    }

    /// Feeds one reading of the filled pixels of a bar `len` pixels long.
    pub fn update(&mut self, now: f64, filled: u32, len: u32) {
        if len != self.len {
            self.reset();
            self.len = len;
        }
        let Some(last) = self.last else {
            self.last = Some(filled);
            return;
        };
        if filled == last {
            self.pending = None;
            return;
        }
        if self.pending != Some(filled) {
            self.pending = Some(filled);
            return;
        }
        self.pending = None;
        if filled > last && filled - last < LEVEL_UP_DROP {
            self.cum += filled - last;
            self.steps.push_back((now, self.cum));
            while self.steps.len() > KEEP {
                self.steps.pop_front();
            }
            self.last = Some(filled);
        } else if filled + LEVEL_UP_DROP < last {
            // Level-up: the pixel value of EXP changes, start over.
            let len = self.len;
            self.reset();
            self.len = len;
            self.last = Some(filled);
        }
        // A pixel less is a misread or a death penalty; it is not counted as gain.
    }

    pub fn count(&self) -> usize {
        self.steps.len()
    }

    /// Base EXP per hour, once `NEEDED` steps were seen. A pause longer than the usual time per
    /// pixel lowers the estimate, so a character that stops hunting does not keep its old rate.
    pub fn per_hour(&self, exp_per_px: f64, now: f64) -> Option<f64> {
        if self.steps.len() < NEEDED || exp_per_px <= 0.0 {
            return None;
        }
        let (&(t0, c0), &(t1, c1)) = (self.steps.front()?, self.steps.back()?);
        let (px, dt) = ((c1 - c0) as f64, t1 - t0);
        if px <= 0.0 || dt <= 0.0 {
            return None;
        }
        let per_px = dt / px;
        let overdue = (now - t1 - per_px).max(0.0);
        Some(px * exp_per_px / (dt + overdue) * 3600.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds a bar that gains `px_per_min` pixels per minute, read every 5 s.
    fn run(b: &mut BarSteps, from: f64, minutes: f64, start_px: f64, px_per_min: f64) -> f64 {
        let mut t = from;
        while t < from + minutes * 60.0 {
            let px = start_px + (t - from) / 60.0 * px_per_min;
            b.update(t, px.floor() as u32, 421);
            t += 5.0;
        }
        t
    }

    #[test]
    fn rate_from_pixel_steps() {
        // Lv 66: 329.121.800 EXP for 421 px; 6 Mio/h is 7,7 px per hour.
        let exp_per_px = 329_121_800.0 / 421.0;
        let px_per_min = 6_000_000.0 / exp_per_px / 60.0;
        let mut b = BarSteps::default();
        let t = run(&mut b, 0.0, 10.0, 100.3, px_per_min);
        assert_eq!(b.per_hour(exp_per_px, t), None, "erst {} Schritte", b.count());
        let t = run(&mut b, t, 30.0, 100.3 + 10.0 * px_per_min, px_per_min);
        let r = b.per_hour(exp_per_px, t).expect("genug Schritte");
        assert!((r - 6_000_000.0).abs() / 6_000_000.0 < 0.12, "{}", r);
    }

    #[test]
    fn glitches_level_up_and_stall() {
        let mut b = BarSteps::default();
        b.update(0.0, 100, 421);
        b.update(5.0, 140, 421); // one-frame glitch
        b.update(10.0, 100, 421);
        assert_eq!(b.count(), 0);
        for (t, px) in [(60.0, 101), (65.0, 101), (120.0, 102), (125.0, 102), (180.0, 103), (185.0, 103)] {
            b.update(t, px, 421);
        }
        assert_eq!(b.count(), 3);
        let normal = b.per_hour(1000.0, 185.0).unwrap();
        // No step for a long time: the estimate drops.
        assert!(b.per_hour(1000.0, 1000.0).unwrap() < normal / 5.0);
        // Level-up: the bar starts at the left again.
        b.update(200.0, 2, 421);
        b.update(205.0, 2, 421);
        assert_eq!(b.count(), 0);
    }
}
