//! Rough EXP rate from the Base bar alone, for characters whose battle log shows no EXP.
//!
//! At high levels one pixel of the bar is a lot of EXP (Lv 66: about 780.000), so the bar moves
//! a pixel every few minutes. The fill between two pixel steps is unknown, but from one step to
//! the next exactly one pixel's worth of EXP was gained. The rate is therefore measured between
//! the first and the last step seen: (pixels between them) x (EXP per pixel) / (time between them).
//!
//! The bar comes from the EXP strip, or from the Basic Information window on ticks the strip
//! cannot be read (a tooltip over it): two lengths of the same bar. Each length keeps its own
//! steps, so a reading of the other one in between does not start the count over.

use std::collections::VecDeque;
use std::sync::Mutex;

/// The characters whose EXP/h comes from these steps although their battle log shows EXP lines
/// (`AppConfig::exp_from_bar`, a click on their EXP/h switches it). Twenty monsters of one kind
/// killed at once leave twenty alike lines, and the battle log shows only as many as it has
/// lines: a pack of them can never be counted from it, the bar takes in every kill. The small
/// character window ("Exp. 78.4 %") steps every 0.1 %, the strip every pixel (about 0.9 %).
static BY_BAR: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn set_by_bar(names: Vec<String>) {
    *BY_BAR.lock().unwrap_or_else(|e| e.into_inner()) = names;
}

/// Whether character `name`'s EXP/h comes from the bar's steps.
pub fn by_bar(name: &str) -> bool {
    BY_BAR.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|n| n == name)
}

/// Switches character `name` between the bar and its battle log; the names switched to the bar.
pub fn toggle_by_bar(name: &str) -> Vec<String> {
    let mut v = BY_BAR.lock().unwrap_or_else(|e| e.into_inner());
    match v.iter().position(|n| n == name) {
        Some(i) => {
            v.remove(i);
        }
        None => v.push(name.to_string()),
    }
    v.clone()
}

/// Steps needed before a rate is given (two full intervals).
pub const NEEDED: usize = 3;
/// One full interval this long is enough for a first rate: a pixel that takes minutes is
/// dozens of kills or more, so it measures the rate about as well as two shorter ones, and at
/// high levels a second one takes as long again.
const ONE_STEP_SECS: f64 = 300.0;
/// Steps kept: the estimate follows changes in hunting speed.
const KEEP: usize = 12;
/// A drop of more than this many pixels is a level-up (the bar starts over).
const LEVEL_UP_DROP: u32 = 20;
/// Bar lengths followed at once.
const LENGTHS: usize = 3;

/// The steps of one bar length.
#[derive(Debug, Clone, Default)]
struct Track {
    len: u32,
    last: Option<u32>,
    /// A changed pixel count must be read twice before it counts (one-frame glitches).
    pending: Option<u32>,
    cum: u32,
    /// (time, pixels gained since the first step) at every step.
    steps: VecDeque<(f64, u32)>,
}

impl Track {
    fn new(len: u32) -> Self {
        Self { len, ..Self::default() }
    }

    /// Feeds one reading; true on a level-up (the bar dropped and starts over).
    fn update(&mut self, now: f64, filled: u32) -> bool {
        let Some(last) = self.last else {
            self.last = Some(filled);
            return false;
        };
        if filled == last {
            self.pending = None;
            return false;
        }
        if self.pending != Some(filled) {
            self.pending = Some(filled);
            return false;
        }
        self.pending = None;
        if filled > last && filled - last < LEVEL_UP_DROP {
            self.cum += filled - last;
            self.steps.push_back((now, self.cum));
            while self.steps.len() > KEEP {
                self.steps.pop_front();
            }
            self.last = Some(filled);
        } else if filled >= last + LEVEL_UP_DROP {
            // Too far up for the steps since: this length was not read for a long time (the
            // other one was), or it was misread before. Its steps start over from here; kept
            // as they were, the length would stay stuck below until the next level-up.
            *self = Track::new(self.len);
            self.last = Some(filled);
        } else if filled + LEVEL_UP_DROP < last {
            // Level-up: the pixel value of EXP changes, start over.
            *self = Track::new(self.len);
            self.last = Some(filled);
            return true;
        }
        // A pixel less is a misread or a death penalty; it is not counted as gain.
        false
    }

    /// Whether the steps are enough for a rate.
    fn enough(&self) -> bool {
        match (self.steps.front(), self.steps.back()) {
            (Some(a), Some(b)) => self.steps.len() >= NEEDED || (self.steps.len() == 2 && b.0 - a.0 >= ONE_STEP_SECS),
            _ => false,
        }
    }

    /// Seconds per pixel between the first and the last step, and when the last one was.
    fn pace(&self) -> Option<(f64, f64)> {
        let (&(t0, c0), &(t1, c1)) = (self.steps.front()?, self.steps.back()?);
        (c1 > c0 && t1 > t0).then(|| ((t1 - t0) / (c1 - c0) as f64, t1))
    }

    /// Enough steps, the last one not longer ago than `STALE_PACES` times the usual time per
    /// pixel: a length not read lately says nothing about the rate now.
    fn current(&self, now: f64) -> bool {
        self.enough() && self.pace().is_some_and(|(per_px, t1)| now - t1 <= STALE_PACES * per_px)
    }
}

/// A length whose last step lies this many times its usual time per pixel back is not used
/// in place of the one read now.
const STALE_PACES: f64 = 3.0;

#[derive(Debug, Clone, Default)]
pub struct BarSteps {
    /// Length of the bar fed last: what `per_hour`'s EXP per pixel is about.
    len: u32,
    /// One per bar length seen lately, the one fed last at the end.
    tracks: Vec<Track>,
}

impl BarSteps {
    pub fn reset(&mut self) {
        *self = BarSteps::default();
    }

    /// Feeds one reading of the filled pixels of a bar `len` pixels long.
    pub fn update(&mut self, now: f64, filled: u32, len: u32) {
        self.len = len;
        let i = match self.tracks.iter().position(|t| t.len == len) {
            Some(i) => i,
            None => {
                if self.tracks.len() >= LENGTHS {
                    self.tracks.remove(0);
                }
                self.tracks.push(Track::new(len));
                self.tracks.len() - 1
            }
        };
        let track = self.tracks.remove(i);
        self.tracks.push(track);
        if self.tracks.last_mut().is_some_and(|t| t.update(now, filled)) {
            // A level-up seen on one length: the others' steps were worth the old level's EXP.
            let n = self.tracks.len();
            for t in &mut self.tracks[..n - 1] {
                *t = Track::new(t.len);
            }
        }
    }

    /// Steps of the bar length fed last.
    pub fn count(&self) -> usize {
        self.tracks.last().map_or(0, |t| t.steps.len())
    }

    /// Like `rate`, with the EXP of one pixel of the length fed last.
    pub fn per_hour(&self, exp_per_px: f64, now: f64) -> Option<f64> {
        self.rate(exp_per_px * self.len as f64, now)
    }

    /// Base EXP per hour from the steps, `exp_per_bar` the EXP of the whole bar (the level's
    /// EXP to the next one): once `NEEDED` steps were seen on one bar length (or two a long
    /// time apart). From a length that stepped lately (`Track::current`): the strip read again
    /// after half an hour of the Basic Information window has no steps yet, the window's still
    /// tell the rate for a while, but not for long. A pause longer than the usual time per
    /// pixel lowers the estimate, so a character that stops hunting does not keep its old
    /// rate.
    pub fn rate(&self, exp_per_bar: f64, now: f64) -> Option<f64> {
        self.rate_parts(exp_per_bar, now).map(|(px, exp_per_px, secs)| px * exp_per_px / secs * 3600.0)
    }

    /// What `rate` rests on: the pixels the bar stepped, the EXP of one pixel and the seconds
    /// they took (a pause since the last step included).
    pub fn rate_parts(&self, exp_per_bar: f64, now: f64) -> Option<(f64, f64, f64)> {
        if exp_per_bar <= 0.0 || self.len == 0 {
            return None;
        }
        // Of the lengths stepping lately the one with the most steps (the strip, read every
        // tick), the one fed last on a tie; without one, the one fed last.
        let fed = |t: &Track| t.len == self.len;
        let t = self
            .tracks
            .iter()
            .filter(|t| t.current(now))
            .max_by_key(|t| (t.steps.len(), fed(t)))
            .or_else(|| self.tracks.iter().find(|t| fed(t) && t.enough()))?;
        let exp_per_px = exp_per_bar / t.len.max(1) as f64;
        let (&(t0, c0), &(t1, c1)) = (t.steps.front()?, t.steps.back()?);
        let (px, dt) = ((c1 - c0) as f64, t1 - t0);
        if px <= 0.0 || dt <= 0.0 {
            return None;
        }
        let per_px = dt / px;
        let overdue = (now - t1 - per_px).max(0.0);
        Some((px, exp_per_px, dt + overdue))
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
    fn one_long_interval_is_enough() {
        // Lv 66 at 6 Mio/h: the second step comes about 8 minutes after the first, and with it
        // a first rate, without waiting another 8 minutes for the third.
        let exp_per_px = 329_121_800.0 / 421.0;
        let px_per_min = 6_000_000.0 / exp_per_px / 60.0;
        let mut b = BarSteps::default();
        let t = run(&mut b, 0.0, 14.0, 100.3, px_per_min);
        assert_eq!(b.count(), 2);
        let r = b.per_hour(exp_per_px, t).expect("ein langes Intervall");
        assert!((r - 6_000_000.0).abs() / 6_000_000.0 < 0.12, "{}", r);
        // Two steps a minute apart (a low level) wait for the third.
        let mut b = BarSteps::default();
        for (t, px) in [(0.0, 10), (60.0, 11), (65.0, 11), (120.0, 12), (125.0, 12)] {
            b.update(t, px, 421);
        }
        assert_eq!((b.count(), b.per_hour(1000.0, 125.0)), (2, None));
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

    #[test]
    fn the_other_bar_in_between_does_not_start_over() {
        // The strip (421 px) and, on ticks a tooltip covers it, the Basic Information window
        // (1000 px) show the same bar.
        let mut b = BarSteps::default();
        let mut t = 0.0;
        let mut feed = |b: &mut BarSteps, frac: f64| {
            b.update(t, (frac * 421.0).floor() as u32, 421);
            if (t / 5.0) as u64 % 7 == 3 {
                b.update(t + 1.0, (frac * 1000.0).floor() as u32, 1000);
            }
            t += 5.0;
        };
        let mut frac = 0.30;
        while frac < 0.31 {
            feed(&mut b, frac);
            frac += 0.0001;
        }
        b.update(t, (frac * 421.0).floor() as u32, 421);
        assert!(b.count() >= 3, "{}", b.count());
        // 0.0001 of the bar per 5 s: 1000 EXP per strip pixel is 421.000 per bar, 30.312 per hour.
        let r = b.per_hour(1000.0, t).expect("Rate");
        assert!((r - 30_312.0).abs() / 30_312.0 < 0.1, "{r}");
        // From the window's length, the strip's steps are scaled to its pixels.
        b.update(t + 1.0, (frac * 1000.0).floor() as u32, 1000);
        let r2 = b.per_hour(421.0, t + 1.0).expect("Rate");
        assert!((r2 - r).abs() / r < 0.1, "{r2} {r}");
        // A level-up on one length starts both over.
        b.update(t + 2.0, 5, 1000);
        b.update(t + 3.0, 5, 1000);
        b.update(t + 4.0, 2, 421);
        assert_eq!(b.count(), 0);
        assert_eq!(b.per_hour(1000.0, t + 4.0), None);
    }

    #[test]
    fn a_length_back_after_a_long_time_starts_over() {
        // 1 px of the strip (421 px, 1000 EXP each) a minute: 60.000 EXP/h. Ten minutes of the
        // strip, half an hour of the Basic Information window only (1000 px), half an hour of
        // the strip again: its steps start over where it is now, the rate stays right.
        let per_bar = 421_000.0;
        let mut b = BarSteps::default();
        let (mut t, mut frac) = (0.0, 0.10f64);
        let per_s = 1.0 / 421.0 / 60.0;
        let mut rates = Vec::new();
        for (until, len) in [(600.0, 421u32), (2400.0, 1000), (4200.0, 421)] {
            while t < until {
                b.update(t, (frac * len as f64).floor() as u32, len);
                t += 5.0;
                frac += per_s * 5.0;
                if let Some(r) = b.rate(per_bar, t) {
                    rates.push((t, r));
                }
            }
            let r = b.rate(per_bar, t).expect("Rate");
            eprintln!("bis {until} s ({len} px): {r:.0} EXP/h");
            assert!((r - 60_000.0).abs() / 60_000.0 < 0.12, "bis {until} s: {r}");
        }
        // While the strip has no steps yet after its return, the window's last ones still give
        // the rate, until they are long ago.
        assert!(rates.iter().all(|(_, r)| (r - 60_000.0).abs() / 60_000.0 < 0.3), "{rates:?}");
        // The rate of one pixel's EXP for the length fed last is the same.
        assert_eq!(b.per_hour(per_bar / 421.0, t), b.rate(per_bar, t));
    }

    /// A click on a character's EXP/h switches it to the bar and back; the others stay.
    #[test]
    fn characters_switch_to_the_bar_one_by_one() {
        toggle_by_bar("BalkenTestA");
        assert!(by_bar("BalkenTestA") && !by_bar("BalkenTestB"));
        assert_eq!(toggle_by_bar("BalkenTestB"), ["BalkenTestA", "BalkenTestB"]);
        assert!(by_bar("BalkenTestB"));
        assert_eq!(toggle_by_bar("BalkenTestA"), ["BalkenTestB"]);
        assert!(!by_bar("BalkenTestA"));
        toggle_by_bar("BalkenTestB");
    }

    /// A pack of 20 monsters killed at once every 30 s (24,308 EXP each, Lv 76: 737,345,700 EXP
    /// to the next level) as the small character window shows it (0.1 % steps, read every 2 s):
    /// the rate from its steps comes within a few per cent after a quarter of an hour, however
    /// many died at once.
    #[test]
    fn packs_killed_at_once_come_in_through_the_share() {
        let per_bar: f64 = 737_345_700.0;
        let mut b = BarSteps::default();
        let (mut exp, mut t): (f64, f64) = (0.453 * per_bar, 0.0);
        while t < 900.0 {
            if (t as u64) % 30 == 0 && t.fract() == 0.0 {
                exp += 20.0 * 24_308.0;
            }
            b.update(t, (exp / per_bar * 1000.0).floor() as u32, 1000);
            t += 2.0;
        }
        let truth = 20.0 * 24_308.0 * 120.0;
        let r = b.rate(per_bar, t).expect("Rate");
        assert!((r - truth).abs() / truth < 0.05, "{r} statt {truth}");
    }
}
