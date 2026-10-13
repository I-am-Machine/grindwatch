use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncidentKind {
    NoExp,
    Death,
    RateDrop,
    NotVisible,
}

impl IncidentKind {
    pub fn label(&self) -> &'static str {
        match self {
            IncidentKind::NoExp => "Keine EXP mehr",
            IncidentKind::Death => "Tod erkannt",
            IncidentKind::RateDrop => "EXP/h eingebrochen",
            IncidentKind::NotVisible => "Spiel nicht sichtbar",
        }
    }

    pub fn is_problem(&self) -> bool {
        !matches!(self, IncidentKind::RateDrop)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Incident {
    pub kind: IncidentKind,
    pub start: f64,
    pub end: Option<f64>,
    pub logged: bool,
}

impl Incident {
    pub fn duration(&self, now: f64) -> f64 {
        self.end.unwrap_or(now) - self.start
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HuntStatus {
    Unknown,
    Ok,
    Warning(IncidentKind, f64),
    Problem(IncidentKind, f64),
    Off,
}

#[derive(Clone, Copy, Debug)]
pub struct HuntConfig {
    pub enabled: bool,
    pub min_alarm_secs: f64,
    pub gap_factor: f64,
    pub rate_drop_ratio: f64,
    pub not_visible_secs: f64,
}

impl Default for HuntConfig {
    fn default() -> Self {
        Self { enabled: true, min_alarm_secs: 120.0, gap_factor: 6.0, rate_drop_ratio: 0.4, not_visible_secs: 30.0 }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HuntInput {
    pub now: f64,
    pub gained: bool,
    pub death: bool,
    pub readable: bool,
    pub active: bool,
    pub rate_recent: Option<f64>,
    pub rate_avg: Option<f64>,
    pub active_secs: f64,
}

#[derive(Default)]
pub struct HuntMonitor {
    gains: VecDeque<f64>,
    pub last_gain: Option<f64>,
    pub incidents: Vec<Incident>,
    unreadable_since: Option<f64>,
    pub new_problem: Option<IncidentKind>,
}

impl HuntMonitor {
    pub fn threshold(&self, cfg: &HuntConfig) -> f64 {
        if self.gains.len() < 4 {
            return cfg.min_alarm_secs;
        }
        let mut gaps: Vec<f64> = self.gains.iter().zip(self.gains.iter().skip(1)).map(|(a, b)| b - a).collect();
        gaps.sort_by(|a, b| a.total_cmp(b));
        let med = gaps[gaps.len() / 2];
        (med * cfg.gap_factor).max(cfg.min_alarm_secs)
    }

    fn open(&self, kind: IncidentKind) -> Option<usize> {
        self.incidents.iter().position(|i| i.kind == kind && i.end.is_none())
    }

    fn start(&mut self, kind: IncidentKind, at: f64) {
        if self.open(kind).is_none() {
            self.incidents.push(Incident { kind, start: at, end: None, logged: false });
            if kind.is_problem() {
                self.new_problem = Some(kind);
            }
        }
    }

    fn close(&mut self, kind: IncidentKind, at: f64) {
        if let Some(i) = self.open(kind) {
            self.incidents[i].end = Some(at.max(self.incidents[i].start));
        }
    }

    fn close_all(&mut self, at: f64) {
        for k in [IncidentKind::NoExp, IncidentKind::Death, IncidentKind::RateDrop, IncidentKind::NotVisible] {
            self.close(k, at);
        }
    }

    pub fn update(&mut self, inp: HuntInput, cfg: &HuntConfig) {
        self.new_problem = None;
        if !cfg.enabled || !inp.active {
            self.close_all(inp.now);
            self.unreadable_since = None;
            if !inp.active {
                self.last_gain = None;
                self.gains.clear();
            }
            return;
        }
        if inp.gained {
            self.gains.push_back(inp.now);
            while self.gains.len() > 30 {
                self.gains.pop_front();
            }
            self.last_gain = Some(inp.now);
            self.close(IncidentKind::NoExp, inp.now);
            self.close(IncidentKind::Death, inp.now);
        }
        if inp.death && self.last_gain.is_some() {
            self.start(IncidentKind::Death, inp.now);
        }
        if inp.readable {
            self.unreadable_since = None;
            self.close(IncidentKind::NotVisible, inp.now);
        } else if self.last_gain.is_some() {
            let since = *self.unreadable_since.get_or_insert(inp.now);
            if inp.now - since >= cfg.not_visible_secs {
                self.start(IncidentKind::NotVisible, since);
            }
        }
        if let Some(lg) = self.last_gain {
            if inp.readable && inp.now - lg > self.threshold(cfg) {
                self.start(IncidentKind::NoExp, lg);
            }
        }
        match (inp.rate_recent, inp.rate_avg) {
            (Some(r), Some(a)) if a > 0.0 && inp.active_secs >= 1200.0 => {
                if r < cfg.rate_drop_ratio * a {
                    self.start(IncidentKind::RateDrop, inp.now);
                } else if r > (cfg.rate_drop_ratio + 0.15) * a {
                    self.close(IncidentKind::RateDrop, inp.now);
                }
            }
            _ => {}
        }
    }

    pub fn status(&self, cfg: &HuntConfig) -> HuntStatus {
        if !cfg.enabled {
            return HuntStatus::Off;
        }
        for k in [IncidentKind::NotVisible, IncidentKind::Death, IncidentKind::NoExp] {
            if let Some(i) = self.open(k) {
                return HuntStatus::Problem(k, self.incidents[i].start);
            }
        }
        if let Some(i) = self.open(IncidentKind::RateDrop) {
            return HuntStatus::Warning(IncidentKind::RateDrop, self.incidents[i].start);
        }
        if self.last_gain.is_none() {
            HuntStatus::Unknown
        } else {
            HuntStatus::Ok
        }
    }

    pub fn downtime(&self, now: f64) -> (f64, usize) {
        let mut spans: Vec<(f64, f64)> = self
            .incidents
            .iter()
            .filter(|i| i.kind.is_problem())
            .map(|i| (i.start, i.end.unwrap_or(now)))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut total = 0.0;
        let mut cur: Option<(f64, f64)> = None;
        for (s, e) in spans.iter().copied() {
            cur = match cur {
                Some((cs, ce)) if s <= ce => Some((cs, ce.max(e))),
                Some((cs, ce)) => {
                    total += ce - cs;
                    Some((s, e))
                }
                None => Some((s, e)),
            };
        }
        if let Some((cs, ce)) = cur {
            total += ce - cs;
        }
        (total, self.incidents.iter().filter(|i| i.kind.is_problem()).count())
    }

    pub fn reset(&mut self) {
        *self = HuntMonitor::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inp(now: f64, gained: bool) -> HuntInput {
        HuntInput { now, gained, readable: true, active: true, ..Default::default() }
    }

    #[test]
    fn unknown_until_first_gain_then_ok() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        for t in 0..1000 {
            m.update(inp(t as f64, false), &cfg);
        }
        assert_eq!(m.status(&cfg), HuntStatus::Unknown);
        assert!(m.incidents.is_empty());
        m.update(inp(1000.0, true), &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Ok);
    }

    #[test]
    fn stall_detected_retroactively_and_recovers() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        let mut alerts = 0;
        for t in 0..=600 {
            let gained = t <= 300 && t % 10 == 0;
            m.update(inp(t as f64, gained), &cfg);
            if m.new_problem.is_some() {
                alerts += 1;
            }
        }
        assert_eq!(m.threshold(&cfg), 120.0);
        assert_eq!(m.status(&cfg), HuntStatus::Problem(IncidentKind::NoExp, 300.0));
        assert_eq!(alerts, 1);
        m.update(inp(700.0, true), &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Ok);
        assert_eq!(m.incidents.len(), 1);
        assert_eq!(m.incidents[0].duration(9999.0), 400.0);
        assert_eq!(m.downtime(800.0), (400.0, 1));
    }

    #[test]
    fn threshold_adapts_to_slow_killing() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        for k in 0..10 {
            m.update(inp(k as f64 * 40.0, true), &cfg);
        }
        assert_eq!(m.threshold(&cfg), 240.0);
        m.update(inp(360.0 + 200.0, false), &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Ok);
        m.update(inp(360.0 + 250.0, false), &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Problem(IncidentKind::NoExp, 360.0));
    }

    #[test]
    fn death_and_not_visible() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        m.update(inp(0.0, true), &cfg);
        m.update(HuntInput { death: true, ..inp(5.0, false) }, &cfg);
        assert_eq!(m.new_problem, Some(IncidentKind::Death));
        assert_eq!(m.status(&cfg), HuntStatus::Problem(IncidentKind::Death, 5.0));
        m.update(inp(20.0, true), &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Ok);
        for t in 21..=60 {
            m.update(HuntInput { readable: false, ..inp(t as f64, false) }, &cfg);
        }
        assert_eq!(m.status(&cfg), HuntStatus::Problem(IncidentKind::NotVisible, 21.0));
        assert!(m.open(IncidentKind::NoExp).is_none());
        m.update(inp(61.0, true), &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Ok);
    }

    #[test]
    fn rate_drop_warning_with_hysteresis() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        m.update(inp(0.0, true), &cfg);
        let r = |now: f64, recent: f64| HuntInput { rate_recent: Some(recent), rate_avg: Some(100.0), active_secs: 1500.0, ..inp(now, true) };
        m.update(r(1.0, 30.0), &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Warning(IncidentKind::RateDrop, 1.0));
        assert_eq!(m.new_problem, None);
        m.update(r(2.0, 45.0), &cfg);
        assert!(matches!(m.status(&cfg), HuntStatus::Warning(..)));
        m.update(r(3.0, 60.0), &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Ok);
    }

    #[test]
    fn manual_pause_closes_and_silences() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        m.update(inp(0.0, true), &cfg);
        m.update(inp(500.0, false), &cfg);
        assert!(matches!(m.status(&cfg), HuntStatus::Problem(..)));
        m.update(HuntInput { active: false, ..inp(510.0, false) }, &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Unknown);
        for t in 511..2000 {
            m.update(HuntInput { active: false, ..inp(t as f64, false) }, &cfg);
        }
        assert_eq!(m.incidents.len(), 1);
        assert_eq!(m.incidents[0].end, Some(510.0));
    }
}
