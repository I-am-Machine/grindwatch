use crate::parser::ExpGain;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Waiting,
    Running,
    AutoPaused,
    Paused,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub state: State,
    pub active_secs: f64,
    last_tick: Option<f64>,
    pub base: u64,
    pub job: u64,
    pub lines: u64,
    pub events: Vec<(f64, u64, u64)>,
    pub last_event: Option<f64>,
    pub started_at: Option<f64>,
    /// Of `base`, `job` and `lines`, what was estimated instead of read: kills the battle log
    /// could only show as a repeat of lines already on screen (see `chatwins`), and (active
    /// seconds, base EXP) of each such line.
    pub est_base: u64,
    pub est_job: u64,
    pub est_lines: u64,
    pub est_events: Vec<(f64, u64)>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            state: State::Waiting,
            active_secs: 0.0,
            last_tick: None,
            base: 0,
            job: 0,
            lines: 0,
            events: Vec::new(),
            last_event: None,
            started_at: None,
            est_base: 0,
            est_job: 0,
            est_lines: 0,
            est_events: Vec::new(),
        }
    }
}

impl Session {
    pub fn crediting(&self) -> bool {
        self.state == State::Running
    }

    pub fn tick(&mut self, now: f64, idle_secs: f64) {
        if let Some(lt) = self.last_tick {
            if self.state == State::Running {
                self.active_secs += (now - lt).max(0.0);
            }
        }
        self.last_tick = Some(now);
        if self.state == State::Running && idle_secs > 0.0 {
            if let Some(le) = self.last_event {
                let idle = now - le;
                if idle > idle_secs {
                    self.active_secs = (self.active_secs - idle).max(0.0);
                    self.state = State::AutoPaused;
                }
            }
        }
    }

    pub fn add(&mut self, now: f64, g: ExpGain) -> bool {
        match self.state {
            State::Paused => return false,
            State::Waiting => {
                self.state = State::Running;
                self.started_at.get_or_insert(now);
            }
            State::AutoPaused => self.state = State::Running,
            State::Running => {}
        }
        self.last_tick = Some(now);
        self.base += g.base;
        self.job += g.job;
        self.lines += 1;
        self.last_event = Some(now);
        self.events.push((self.active_secs, g.base, g.job));
        true
    }

    /// Like `add`, for a line estimated instead of read; it counts like a read one and is kept
    /// apart in the `est_` totals.
    pub fn add_estimated(&mut self, now: f64, g: ExpGain) -> bool {
        if !self.add(now, g) {
            return false;
        }
        self.est_base += g.base;
        self.est_job += g.job;
        self.est_lines += 1;
        self.est_events.push((self.active_secs, g.base));
        true
    }

    /// Share of the base EXP of the last `window` active seconds that was estimated (`None`
    /// without any).
    pub fn estimated_share(&self, window: f64) -> Option<f64> {
        let from = self.active_secs - window;
        let all: u64 = self.events.iter().filter(|e| e.0 >= from).map(|e| e.1).sum();
        let est: u64 = self.est_events.iter().filter(|e| e.0 >= from).map(|e| e.1).sum();
        (all > 0).then(|| est as f64 / all as f64)
    }

    /// Notes hunting seen now (an EXP line, a bar that grew): starts a waiting session, resumes
    /// an auto-paused one and keeps a running one from pausing as idle. One paused by hand stays
    /// paused.
    pub fn activity(&mut self, now: f64) {
        if self.state == State::Paused {
            return;
        }
        self.wake(now);
        self.last_event = Some(now);
    }

    pub fn wake(&mut self, now: f64) {
        match self.state {
            State::Waiting => {
                self.state = State::Running;
                self.started_at.get_or_insert(now);
            }
            State::AutoPaused => self.state = State::Running,
            _ => return,
        }
        self.last_tick = Some(now);
        self.last_event = Some(now);
    }

    pub fn start(&mut self, now: f64) {
        if self.state != State::Running {
            self.state = State::Running;
            self.started_at.get_or_insert(now);
            self.last_tick = Some(now);
            self.last_event = Some(now);
        }
    }

    pub fn pause(&mut self) {
        self.state = State::Paused;
    }

    pub fn reset(&mut self) {
        *self = Session::default();
    }

    pub fn per_hour(&self, total: f64) -> Option<f64> {
        if self.active_secs < 20.0 {
            None
        } else {
            Some(total / self.active_secs * 3600.0)
        }
    }

    pub fn window_per_hour(&self, window: f64) -> Option<(f64, f64)> {
        if self.active_secs < 20.0 {
            return None;
        }
        let from = self.active_secs - window;
        let (b, j) = self
            .events
            .iter()
            .filter(|e| e.0 >= from)
            .fold((0u64, 0u64), |a, e| (a.0 + e.1, a.1 + e.2));
        let span = window.min(self.active_secs);
        Some((b as f64 / span * 3600.0, j as f64 / span * 3600.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(b: u64, j: u64) -> ExpGain {
        ExpGain { base: b, job: j }
    }

    #[test]
    fn auto_start_and_rate() {
        let mut s = Session::default();
        s.tick(0.0, 300.0);
        s.tick(10.0, 300.0);
        assert_eq!(s.active_secs, 0.0);
        assert!(s.add(10.0, g(1000, 500)));
        assert_eq!(s.state, State::Running);
        for t in 1..=36 {
            s.tick(10.0 + t as f64 * 100.0, 300.0);
            if t % 2 == 0 {
                s.add(10.0 + t as f64 * 100.0, g(1000, 500));
            }
        }
        assert!((s.active_secs - 3600.0).abs() < 1e-6);
        assert_eq!(s.base, 19_000);
        assert!((s.per_hour(s.base as f64).unwrap() - 19_000.0).abs() < 1e-6);
    }

    #[test]
    fn idle_auto_pause_excludes_idle_time() {
        let mut s = Session::default();
        s.add(0.0, g(100, 0));
        s.tick(0.0, 300.0);
        s.tick(100.0, 300.0);
        s.add(100.0, g(100, 0));
        for t in (110..=600).step_by(10) {
            s.tick(t as f64, 300.0);
        }
        assert_eq!(s.state, State::AutoPaused);
        assert!((s.active_secs - 100.0).abs() < 1e-6, "{}", s.active_secs);
        s.tick(900.0, 300.0);
        assert!((s.active_secs - 100.0).abs() < 1e-6);
        s.add(900.0, g(100, 0));
        s.tick(950.0, 300.0);
        assert_eq!(s.state, State::Running);
        assert!((s.active_secs - 150.0).abs() < 1e-6, "{}", s.active_secs);
    }

    #[test]
    fn manual_pause_blocks_counting() {
        let mut s = Session::default();
        s.start(0.0);
        s.tick(0.0, 0.0);
        s.tick(60.0, 0.0);
        s.pause();
        assert!(!s.add(70.0, g(5, 5)));
        s.tick(500.0, 0.0);
        assert!((s.active_secs - 60.0).abs() < 1e-6);
        s.start(500.0);
        s.tick(560.0, 0.0);
        assert!((s.active_secs - 120.0).abs() < 1e-6);
        assert_eq!(s.base, 0);
    }

    #[test]
    fn wake_starts_and_resumes() {
        let mut s = Session::default();
        s.wake(5.0);
        assert_eq!(s.state, State::Running);
        s.tick(10.0, 3.0);
        assert_eq!(s.state, State::AutoPaused);
        s.wake(20.0);
        assert_eq!(s.state, State::Running);
        s.pause();
        s.wake(30.0);
        assert_eq!(s.state, State::Paused);
    }

    #[test]
    fn activity_keeps_the_session_running() {
        let mut s = Session::default();
        s.activity(0.0);
        assert_eq!(s.state, State::Running);
        // Something seen every 4 minutes with a 5-minute idle pause: no pause, all time counts.
        for t in (10..=2400).step_by(10) {
            s.tick(t as f64, 300.0);
            if t % 240 == 0 {
                s.activity(t as f64);
            }
        }
        assert_eq!(s.state, State::Running);
        assert!((s.active_secs - 2400.0).abs() < 1e-6, "{}", s.active_secs);
        // Nothing for 10 minutes: paused, the idle time taken off; the next activity resumes.
        for t in (2410..=3000).step_by(10) {
            s.tick(t as f64, 300.0);
        }
        assert_eq!(s.state, State::AutoPaused);
        assert!((s.active_secs - 2400.0).abs() < 1e-6, "{}", s.active_secs);
        s.activity(3000.0);
        s.tick(3010.0, 300.0);
        assert_eq!(s.state, State::Running);
        assert!((s.active_secs - 2410.0).abs() < 1e-6, "{}", s.active_secs);
        // Paused by hand: activity changes nothing.
        s.pause();
        s.activity(3020.0);
        assert_eq!(s.state, State::Paused);
    }

    #[test]
    fn estimated_lines_count_and_stay_apart() {
        let mut s = Session::default();
        s.start(0.0);
        for t in 1..=10 {
            s.tick(t as f64 * 60.0, 0.0);
            if t <= 5 {
                s.add(t as f64 * 60.0, g(1000, 200));
            } else {
                s.add_estimated(t as f64 * 60.0, g(1000, 200));
            }
        }
        assert_eq!((s.base, s.job, s.lines), (10_000, 2_000, 10));
        assert_eq!((s.est_base, s.est_job, s.est_lines), (5_000, 1_000, 5));
        assert_eq!(s.estimated_share(250.0), Some(1.0));
        assert_eq!(s.estimated_share(600.0), Some(0.5));
        s.pause();
        assert!(!s.add_estimated(700.0, g(1000, 200)));
        assert_eq!((s.base, s.est_base), (10_000, 5_000));
        assert_eq!(Session::default().estimated_share(600.0), None);
    }

    #[test]
    fn rolling_window() {
        let mut s = Session::default();
        s.start(0.0);
        for t in 0..=1200 {
            s.tick(t as f64, 0.0);
            if t % 60 == 0 && t > 0 {
                s.add(t as f64, g(if t <= 600 { 100 } else { 300 }, 0));
            }
        }
        let (b, _) = s.window_per_hour(600.0).unwrap();
        assert!((b - 3100.0 * 6.0).abs() < 1e-6, "{}", b);
    }
}
