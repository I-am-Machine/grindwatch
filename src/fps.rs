//! Frame rate of the game clients, from the times Windows' capture saw each client show a new
//! picture (`win::wgc`, `SystemRelativeTime` of every frame): pictures per second, the worst
//! whole second, and gaps (Aussetzer), stretches in which a watched client showed nothing.
//!
//! A minimized client shows nothing and is not watched: the time until its next picture is no
//! gap. The capture only delivers a picture when the window changed; Ragnarok draws its scene
//! (animated sprites, the cursor) all the time, so a pause there is the client not drawing.

use std::collections::{BTreeMap, VecDeque};

/// Clock of the frame times: 100 ns (the performance counter, as Windows' capture gives it).
pub const SEC: i64 = 10_000_000;
/// A pause of at least this long between two pictures is a gap: at 60 pictures a second, eight
/// missing ones, a jerk one sees.
pub const GAP: i64 = 150 * SEC / 1000;
/// How far back the display looks for gaps.
pub const RECENT: i64 = 60 * SEC;
/// A client that showed nothing for this long is shown as standing still.
pub const FROZEN: i64 = SEC;
/// Pictures counted for the rate the display shows.
const RATE_SPAN: i64 = 5 * SEC;

/// The pictures a game window showed since the last look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameTimes {
    pub hwnd: isize,
    /// When each picture was shown, in [`SEC`] units of [`clock`].
    pub times: Vec<i64>,
    /// The capture of this window is new (opened, or reopened after an error).
    pub fresh: bool,
    /// The window is minimized: it shows nothing, and that is no gap.
    pub minimized: bool,
}

/// The clock of the frame times: the performance counter in 100 ns.
#[cfg(windows)]
pub fn clock() -> i64 {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut c, mut f) = (0i64, 0i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    if f <= 0 {
        return 0;
    }
    (c as i128 * SEC as i128 / f as i128) as i64
}

#[cfg(not(windows))]
pub fn clock() -> i64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    (START.get_or_init(Instant::now).elapsed().as_nanos() / 100) as i64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap {
    /// The last picture before the gap.
    pub start: i64,
    /// The first picture after it.
    pub end: i64,
}

impl Gap {
    pub fn len(&self) -> i64 {
        self.end - self.start
    }
}

/// One closed stretch of time (a minute) of one client.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// Pictures shown.
    pub frames: u32,
    /// Seconds watched: from the client's pictures to its next ones, minimized time left out.
    pub watched: f64,
    /// Fewest pictures in one whole watched second.
    pub worst: Option<u32>,
    pub gaps: u32,
    /// The longest gap ([`SEC`] units), 0 without one.
    pub longest: i64,
}

impl Summary {
    /// Pictures per second, once a second was watched.
    pub fn fps(&self) -> Option<f64> {
        (self.watched >= 1.0).then(|| self.frames as f64 / self.watched)
    }
}

/// What the display shows of one client.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Recent {
    /// Pictures per second over the last seconds of pictures.
    pub fps: Option<f64>,
    /// Gaps in the last minute, and the longest of them.
    pub gaps: u32,
    pub longest: i64,
    /// How long the client has shown nothing, from [`FROZEN`] on.
    pub frozen: Option<i64>,
}

/// The frame rate of one client.
#[derive(Clone, Debug, Default)]
pub struct Meter {
    /// The last picture; None before the first and after a pause.
    last: Option<i64>,
    /// Stretches watched since `closed`, one per run of pictures without a pause:
    /// (first picture or `closed`, last picture). The last is still running while `last` is set.
    runs: Vec<(i64, i64)>,
    /// Pictures since `closed`.
    times: Vec<i64>,
    /// Gaps not yet in a summary.
    gaps: Vec<Gap>,
    /// Everything before this is in a summary.
    closed: i64,
    /// The last seconds of pictures and the last minute of gaps, for the display.
    recent_times: VecDeque<i64>,
    recent_gaps: VecDeque<Gap>,
}

impl Meter {
    /// Adds pictures (ascending times); returns the gaps of at least `min_gap` they end.
    pub fn add(&mut self, times: &[i64], min_gap: i64) -> Vec<Gap> {
        let mut new = Vec::new();
        for &t in times {
            match self.last {
                Some(l) if t <= l => continue,
                Some(l) => {
                    if t - l >= min_gap {
                        let g = Gap { start: l, end: t };
                        self.gaps.push(g);
                        self.recent_gaps.push_back(g);
                        new.push(g);
                    }
                    if let Some(run) = self.runs.last_mut() {
                        run.1 = t;
                    }
                }
                None => self.runs.push((t.max(self.closed), t)),
            }
            self.last = Some(t);
            if t >= self.closed {
                self.times.push(t);
            }
            self.recent_times.push_back(t);
        }
        if let Some(l) = self.last {
            while self.recent_times.front().is_some_and(|t| *t < l - RATE_SPAN) {
                self.recent_times.pop_front();
            }
            while self.recent_gaps.front().is_some_and(|g| g.end < l - RECENT) {
                self.recent_gaps.pop_front();
            }
        }
        new
    }

    /// The client is not watched (minimized, capture reopened): its next picture starts anew.
    pub fn pause(&mut self) {
        self.last = None;
        self.recent_times.clear();
    }

    /// The pictures before `until` (on a whole second) since the last summary; None when the
    /// client was not watched in that time. A gap counts in the first summary after it ended.
    pub fn summary(&mut self, until: i64) -> Option<Summary> {
        let from = self.closed;
        if until <= from {
            return None;
        }
        let mut per_sec: BTreeMap<i64, u32> = BTreeMap::new();
        let mut frames = 0;
        for &t in self.times.iter().filter(|t| **t < until) {
            frames += 1;
            *per_sec.entry(t.div_euclid(SEC)).or_default() += 1;
        }
        let watched: i64 = self.runs.iter().map(|&(a, b)| (b.min(until) - a.max(from)).max(0)).sum();
        // Whole seconds within one run: a second without a picture in it counts with 0.
        let first = from.div_euclid(SEC) + i64::from(from.rem_euclid(SEC) != 0);
        let worst = (first..until.div_euclid(SEC))
            .filter(|s| self.runs.iter().any(|&(a, b)| a <= s * SEC && (s + 1) * SEC <= b))
            .map(|s| per_sec.get(&s).copied().unwrap_or(0))
            .min();
        let (done, open): (Vec<Gap>, Vec<Gap>) = self.gaps.iter().partition(|g| g.start < until);
        self.gaps = open;
        self.times.retain(|t| *t >= until);
        let running = self.last.is_some();
        let n = self.runs.len();
        let runs = std::mem::take(&mut self.runs);
        for (i, (a, b)) in runs.into_iter().enumerate() {
            if running && i + 1 == n {
                self.runs.push((a.max(until), b.max(until)));
            } else if b > until {
                self.runs.push((a.max(until), b));
            }
        }
        self.closed = until;
        if frames == 0 && watched == 0 && done.is_empty() {
            return None;
        }
        Some(Summary {
            frames,
            watched: watched as f64 / SEC as f64,
            worst,
            gaps: done.len() as u32,
            longest: done.iter().map(Gap::len).max().unwrap_or(0),
        })
    }

    /// The display's view at `now`.
    pub fn recent(&self, now: i64) -> Recent {
        let fps = match (self.recent_times.front(), self.recent_times.back()) {
            (Some(&a), Some(&b)) if b - a >= SEC => Some((self.recent_times.len() - 1) as f64 * SEC as f64 / (b - a) as f64),
            _ => None,
        };
        let gaps: Vec<&Gap> = self.recent_gaps.iter().filter(|g| g.end >= now - RECENT).collect();
        Recent {
            fps,
            gaps: gaps.len() as u32,
            longest: gaps.iter().map(|g| g.len()).max().unwrap_or(0),
            frozen: self.last.map(|l| now - l).filter(|d| *d >= FROZEN),
        }
    }
}

/// A rectangle on the screen: left, top, right, bottom (right and bottom outside).
pub type Area = (i32, i32, i32, i32);

/// The share (0..1) of `area` that none of the windows `above` covers. Windows shows the
/// pictures of a fully covered game window rarely or not at all, so its pauses say nothing
/// about the client.
pub fn visible_share(area: Area, above: &[Area]) -> f32 {
    let (l, t, r, b) = area;
    if r <= l || b <= t {
        return 0.0;
    }
    let cut: Vec<Area> = above.iter().map(|&(cl, ct, cr, cb)| (cl.max(l), ct.max(t), cr.min(r), cb.min(b))).filter(|c| c.0 < c.2 && c.1 < c.3).collect();
    let mut xs: Vec<i32> = cut.iter().flat_map(|c| [c.0, c.2]).chain([l, r]).collect();
    xs.sort_unstable();
    xs.dedup();
    let mut covered = 0i64;
    for x in xs.windows(2) {
        let mut ys: Vec<(i32, i32)> = cut.iter().filter(|c| c.0 <= x[0] && x[1] <= c.2).map(|c| (c.1, c.3)).collect();
        ys.sort_unstable();
        let (mut len, mut end) = (0i64, i32::MIN);
        for (y0, y1) in ys {
            let y0 = y0.max(end);
            if y1 > y0 {
                len += (y1 - y0) as i64;
            }
            end = end.max(y1);
        }
        covered += len * (x[1] - x[0]) as i64;
    }
    1.0 - covered as f32 / ((r - l) as i64 * (b - t) as i64) as f32
}

/// Pieces of work of the tracker in a stretch of time, summed by kind: "Vollbild 180 ms,
/// Kills 4 ms (3×)". `work` holds (kind, overlap in [`SEC`] units).
pub fn work_text<'a>(work: impl IntoIterator<Item = (&'a str, i64)>) -> String {
    let mut by: Vec<(&str, i64, u32)> = Vec::new();
    for (kind, d) in work {
        match by.iter_mut().find(|(k, _, _)| *k == kind) {
            Some(e) => {
                e.1 += d;
                e.2 += 1;
            }
            None => by.push((kind, d, 1)),
        }
    }
    by.sort_by(|a, b| b.1.cmp(&a.1));
    by.iter()
        .map(|(k, d, n)| {
            let ms = *d as f64 / 1e4;
            let ms = if ms >= 10.0 { format!("{:.0}", ms) } else { format!("{:.1}", ms).replace('.', ",") };
            if *n > 1 {
                format!("{} {} ms ({}×)", k, ms, n)
            } else {
                format!("{} {} ms", k, ms)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = SEC / 1000;

    /// Pictures every `step` ms from `from` ms on, `n` of them.
    fn frames(from: i64, step: i64, n: i64) -> Vec<i64> {
        (0..n).map(|i| (from + i * step) * MS).collect()
    }

    #[test]
    fn steady_pictures_have_their_rate_and_no_gap() {
        let mut m = Meter::default();
        // 60 per second for a minute: one every 16 2/3 ms.
        let t: Vec<i64> = (0..3600).map(|i| i * SEC / 60).collect();
        assert!(m.add(&t, GAP).is_empty());
        let s = m.summary(60 * SEC).unwrap();
        assert_eq!(s.frames, 3600);
        assert_eq!(s.gaps, 0);
        assert!((s.fps().unwrap() - 60.0).abs() < 0.1, "{:?}", s);
        // The last second is not whole yet (its last picture is at 59.983 s).
        assert_eq!(s.worst, Some(60));
    }

    #[test]
    fn a_pause_between_two_pictures_is_a_gap_with_its_length() {
        let mut m = Meter::default();
        let mut t = frames(0, 20, 50); // up to 980 ms
        t.extend(frames(1800, 20, 50)); // 820 ms nothing
        let gaps = m.add(&t, GAP);
        assert_eq!(gaps, vec![Gap { start: 980 * MS, end: 1800 * MS }]);
        let s = m.summary(3 * SEC).unwrap();
        assert_eq!((s.gaps, s.longest), (1, 820 * MS));
        // The second from 1 s to 2 s lies in the gap and had 10 pictures (1800..2000 ms).
        assert_eq!(s.worst, Some(10));
    }

    #[test]
    fn a_whole_second_without_a_picture_is_the_worst_with_none() {
        let mut m = Meter::default();
        let mut t = frames(0, 20, 50);
        t.extend(frames(3100, 20, 50));
        m.add(&t, GAP);
        let s = m.summary(5 * SEC).unwrap();
        assert_eq!(s.worst, Some(0));
        assert_eq!(s.longest, 2120 * MS);
    }

    #[test]
    fn pauses_shorter_than_the_limit_are_no_gaps() {
        let mut m = Meter::default();
        let t: Vec<i64> = [0, 100, 249, 390, 400].iter().map(|ms| ms * MS).collect();
        assert!(m.add(&t, GAP).is_empty());
        assert_eq!(m.add(&[550 * MS], GAP).len(), 1);
    }

    #[test]
    fn a_minimized_client_has_no_gap_until_its_next_picture() {
        let mut m = Meter::default();
        m.add(&frames(0, 20, 50), GAP);
        m.pause();
        let gaps = m.add(&frames(30_000, 20, 50), GAP);
        assert!(gaps.is_empty());
        let s = m.summary(60 * SEC).unwrap();
        // Watched: the two stretches of pictures, not the 29 s in between.
        assert!((s.watched - 1.96).abs() < 0.01, "{:?}", s);
        assert_eq!(s.gaps, 0);
        assert!((s.fps().unwrap() - 100.0 / 1.96).abs() < 0.1);
    }

    #[test]
    fn pictures_come_in_batches_and_the_gap_spans_two_of_them() {
        let mut m = Meter::default();
        assert!(m.add(&frames(0, 16, 40), GAP).is_empty());
        assert!(m.add(&[], GAP).is_empty());
        let gaps = m.add(&frames(1000, 16, 40), GAP);
        assert_eq!(gaps, vec![Gap { start: 624 * MS, end: 1000 * MS }]);
        // Repeated or older pictures (a batch read twice) change nothing.
        assert!(m.add(&[500 * MS, 1000 * MS], GAP).is_empty());
        assert_eq!(m.summary(2 * SEC).unwrap().frames, 80);
    }

    #[test]
    fn minutes_split_the_pictures_and_the_runs_go_on() {
        let mut m = Meter::default();
        let t: Vec<i64> = (0..120 * 50).map(|i| i * SEC / 50).collect(); // two minutes at 50/s
        m.add(&t[..3010], GAP); // up to 60.18 s
        let a = m.summary(60 * SEC).unwrap();
        assert_eq!(a.frames, 3000);
        assert!((a.watched - 60.0).abs() < 1e-6);
        m.add(&t[3010..], GAP);
        let b = m.summary(120 * SEC).unwrap();
        assert_eq!(b.frames, 3000);
        assert!((b.watched - 59.98).abs() < 1e-6, "{:?}", b);
        assert_eq!(b.worst, Some(50));
        // Nothing since: no line.
        assert_eq!(m.summary(180 * SEC), None);
    }

    #[test]
    fn an_unwatched_minute_gives_no_summary() {
        let mut m = Meter::default();
        assert_eq!(m.summary(60 * SEC), None);
        m.add(&frames(61_000, 20, 10), GAP);
        m.pause();
        assert!(m.summary(120 * SEC).is_some());
        assert_eq!(m.summary(180 * SEC), None);
    }

    #[test]
    fn a_gap_ending_after_the_minute_counts_in_the_next() {
        let mut m = Meter::default();
        m.add(&frames(58_000, 20, 50), GAP); // up to 58.98 s
        let a = m.summary(60 * SEC).unwrap();
        assert_eq!(a.gaps, 0);
        m.add(&frames(61_500, 20, 10), GAP);
        let b = m.summary(120 * SEC).unwrap();
        assert_eq!((b.gaps, b.longest), (1, 2520 * MS));
        // The new minute watched from its start to its last picture.
        assert!((b.watched - 1.68).abs() < 1e-6, "{:?}", b);
        // 60..61 s had no picture, and the run covers it.
        assert_eq!(b.worst, Some(0));
    }

    #[test]
    fn the_display_shows_the_rate_the_gaps_of_the_last_minute_and_a_freeze() {
        let mut m = Meter::default();
        m.add(&frames(0, 20, 100), GAP); // 50/s up to 1.98 s
        assert!((m.recent(2000 * MS).fps.unwrap() - 50.0).abs() < 1e-9);
        m.add(&frames(2500, 20, 100), GAP); // gap 520 ms, then to 4.48 s
        let r = m.recent(4500 * MS);
        // The last five seconds hold the gap: 199 steps in 4.48 s.
        assert!((r.fps.unwrap() - 199.0 / 4.48).abs() < 1e-9, "{:?}", r);
        assert_eq!((r.gaps, r.longest, r.frozen), (1, 520 * MS, None));
        // Two seconds later nothing came: frozen for 2.02 s.
        assert_eq!(m.recent(6500 * MS).frozen, Some(2020 * MS));
        // A minute after the gap it is no longer shown.
        assert_eq!(m.recent(64_000 * MS).gaps, 0);
    }

    #[test]
    fn the_visible_share_leaves_out_what_windows_above_cover() {
        let area = (0, 0, 100, 100);
        assert_eq!(visible_share(area, &[]), 1.0);
        assert_eq!(visible_share(area, &[(-50, -50, 200, 200)]), 0.0);
        // Two overlapping windows over the left half and the top quarter: 50 + 12.5 %.
        assert_eq!(visible_share(area, &[(0, 0, 50, 100), (25, 0, 100, 25)]), 0.375);
        // The same window twice, and one beside the area, count once and not at all.
        assert_eq!(visible_share(area, &[(0, 0, 50, 50), (0, 0, 50, 50), (100, 0, 200, 100)]), 0.75);
        assert_eq!(visible_share((10, 10, 10, 50), &[]), 0.0);
    }

    #[test]
    fn work_is_summed_by_kind_longest_first() {
        let t = work_text([("Kills", 20_000), ("Vollbild", 1_800_000), ("Kills", 25_000), ("OCR Chat", 400_000)]);
        assert_eq!(t, "Vollbild 180 ms, OCR Chat 40 ms, Kills 4,5 ms (2×)");
        assert_eq!(work_text([]), "");
    }
}
