use std::collections::VecDeque;

/// A character that picks up loot without EXP waits this long at least for the next pickup.
/// Not every monster drops, so pickups come unevenly: on 16.10.2026 Fiese_Hexe's in Western Cave
/// Karu came a median 22 s apart, but 2 to 3 minutes several times.
pub const LOOT_QUIET_MIN: f64 = 300.0;
/// Loot picked up this long after the last EXP shows the hunt went on: "no EXP" counts from that
/// pickup. A stalled autohunt picks up its last drops within seconds of its last kill.
pub const LOOT_AFTER_EXP: f64 = 20.0;

/// A fight is seen from the HUD alone, without any log: the HP (hits taken) or the SP (skills
/// cast) fell at least `FIGHT_FALLS` times within `FIGHT_WINDOW` seconds. A character standing
/// idle only regenerates (its bars rise), and an autohunt that recasts a buff every few minutes
/// falls once, not three times a minute. HolyMorningStar on 14.12.2026: long fights without a kill
/// were told "keine Beute und keine Bewegung mehr".
pub const FIGHT_FALLS: usize = 3;
pub const FIGHT_WINDOW: f64 = 60.0;

/// The HP and SP falls of one character (see `FIGHT_FALLS`).
#[derive(Default, Debug)]
pub struct FightSigns {
    last: Option<(u32, u32, u32, u32)>,
    falls: VecDeque<f64>,
}

impl FightSigns {
    /// This tick's HUD reading (none: unread, nothing changes). Whether the character fights now.
    pub fn look(&mut self, now: f64, hp: Option<crate::vitals::Vital>, sp: Option<crate::vitals::Vital>) -> bool {
        if let (Some(h), Some(s)) = (hp, sp) {
            let cur = (h.cur, h.max, s.cur, s.max);
            if let Some((hc, hm, sc, sm)) = self.last {
                // The same maximum (a level up or buff changes it): a lower value is a fall.
                if (hm == cur.1 && cur.0 < hc) || (sm == cur.3 && cur.2 < sc) {
                    self.falls.push_back(now);
                }
            }
            self.last = Some(cur);
        }
        while self.falls.front().is_some_and(|t| now - t > FIGHT_WINDOW) {
            self.falls.pop_front();
        }
        self.falls.len() >= FIGHT_FALLS
    }

    /// After a loading screen or the lobby the bars start anew.
    pub fn forget(&mut self) {
        self.last = None;
        self.falls.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncidentKind {
    NoExp,
    Death,
    RateDrop,
    NotVisible,
    /// A character hunting without EXP (only picking up loot) stopped picking up.
    NoLoot,
}

impl IncidentKind {
    /// The label in the player's language, for the alert banner (`label` stays German: the
    /// autohunt protocol).
    pub fn shown(&self) -> &'static str {
        use crate::tr;
        match self {
            IncidentKind::NoExp => tr!("Keine EXP mehr"),
            IncidentKind::Death => tr!("Tod erkannt"),
            IncidentKind::RateDrop => tr!("EXP/h eingebrochen"),
            IncidentKind::NotVisible => tr!("Spiel nicht sichtbar"),
            IncidentKind::NoLoot => tr!("Keine Beute mehr (jagt ohne EXP)"),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            IncidentKind::NoExp => "Keine EXP mehr",
            IncidentKind::Death => "Tod erkannt",
            IncidentKind::RateDrop => "EXP/h eingebrochen",
            IncidentKind::NotVisible => "Spiel nicht sichtbar",
            IncidentKind::NoLoot => "Keine Beute mehr (jagt ohne EXP)",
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
    /// Hunts without EXP: no EXP for longer than usual, but the loot keeps coming.
    Looting,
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
    /// At the highest base level: no EXP comes any more, the loot shows the hunt.
    pub max_level: bool,
}

#[derive(Default)]
pub struct HuntMonitor {
    /// At the highest base level (see `HuntInput::max_level`).
    max_level: bool,
    gains: VecDeque<f64>,
    pub last_gain: Option<f64>,
    /// Loot picked up while autohunt runs (see `loot`).
    pickups: VecDeque<f64>,
    pub last_loot: Option<f64>,
    /// Last tick the HUD showed a fight (see `FightSigns`).
    pub last_fight: Option<f64>,
    /// The first pickup since the last EXP.
    loot_since: Option<f64>,
    pub incidents: Vec<Incident>,
    unreadable_since: Option<f64>,
    pub new_problem: Option<IncidentKind>,
}

/// The median gap between `times`, times the gap factor, at least `min`.
fn gap_threshold(times: &VecDeque<f64>, cfg: &HuntConfig, min: f64) -> f64 {
    if times.len() < 4 {
        return min;
    }
    let mut gaps: Vec<f64> = times.iter().zip(times.iter().skip(1)).map(|(a, b)| b - a).collect();
    gaps.sort_by(|a, b| a.total_cmp(b));
    let med = gaps[gaps.len() / 2];
    (med * cfg.gap_factor).max(min)
}

impl HuntMonitor {
    pub fn threshold(&self, cfg: &HuntConfig) -> f64 {
        gap_threshold(&self.gains, cfg, cfg.min_alarm_secs)
    }

    /// How long a character hunting without EXP may go without a pickup.
    pub fn loot_threshold(&self, cfg: &HuntConfig) -> f64 {
        gap_threshold(&self.pickups, cfg, LOOT_QUIET_MIN.max(cfg.min_alarm_secs))
    }

    /// Hunts without EXP: loot was picked up when the EXP was already overdue (after the last
    /// EXP, or the first pickup, by more than the usual EXP pause). A character whose autohunt
    /// stalls picks up the last drops seconds after its last kill, never that late. At the
    /// highest level from the first pickup on.
    pub fn looting(&self, cfg: &HuntConfig) -> bool {
        match (self.loot_since, self.last_loot) {
            (Some(first), Some(last)) => self.max_level || last - self.last_gain.unwrap_or(first) > self.threshold(cfg),
            _ => false,
        }
    }

    /// The last sign of hunting: EXP, loot picked up, or a fight seen on the HUD.
    pub fn last_sign(&self) -> Option<f64> {
        [self.last_gain, self.last_loot, self.last_fight].into_iter().flatten().reduce(f64::max)
    }

    /// Back from the lobby: EXP and loot count from the return.
    pub fn forget_signs(&mut self) {
        self.last_gain = None;
        self.last_loot = None;
        self.last_fight = None;
        self.loot_since = None;
    }

    /// The HUD shows a fight at `now` (see `FightSigns`): a long fight without a kill is no stop.
    /// "No EXP" and "no loot" count from its end.
    pub fn fight(&mut self, now: f64) {
        self.last_fight = Some(now);
        self.close(IncidentKind::NoExp, now);
        self.close(IncidentKind::NoLoot, now);
    }

    /// Loot picked up at `now` while autohunt runs. On a map that gives no EXP (Fiese_Hexe on
    /// 16.10.2026 in Western Cave Karu, picking up Organization's Honor and Guild Flames) that is
    /// what shows the hunt goes on.
    pub fn loot(&mut self, now: f64, cfg: &HuntConfig) {
        self.pickups.push_back(now);
        while self.pickups.len() > 30 {
            self.pickups.pop_front();
        }
        self.last_loot = Some(now);
        self.loot_since.get_or_insert(now);
        if self.looting(cfg) {
            self.close(IncidentKind::NoExp, now);
            self.close(IncidentKind::NoLoot, now);
            self.close(IncidentKind::RateDrop, now);
        }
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
        for k in [IncidentKind::NoExp, IncidentKind::Death, IncidentKind::RateDrop, IncidentKind::NotVisible, IncidentKind::NoLoot] {
            self.close(k, at);
        }
    }

    pub fn update(&mut self, inp: HuntInput, cfg: &HuntConfig) {
        self.new_problem = None;
        self.max_level = inp.max_level;
        if inp.max_level {
            // No EXP to miss: "no EXP" and its rate say nothing (Khabib_Normagomedov and -Sandra-
            // at level 70 on 2026-10-20, told every few minutes for hours).
            self.close(IncidentKind::NoExp, inp.now);
            self.close(IncidentKind::RateDrop, inp.now);
        }
        if !cfg.enabled || !inp.active {
            self.close_all(inp.now);
            self.unreadable_since = None;
            if !inp.active {
                self.last_gain = None;
                self.gains.clear();
                self.last_loot = None;
                self.last_fight = None;
                self.loot_since = None;
                self.pickups.clear();
            }
            return;
        }
        if inp.gained {
            self.gains.push_back(inp.now);
            while self.gains.len() > 30 {
                self.gains.pop_front();
            }
            self.last_gain = Some(inp.now);
            self.loot_since = None;
            self.close(IncidentKind::NoExp, inp.now);
            self.close(IncidentKind::NoLoot, inp.now);
            self.close(IncidentKind::Death, inp.now);
        }
        if inp.death && self.last_gain.is_some() {
            self.start(IncidentKind::Death, inp.now);
        }
        if inp.readable {
            self.unreadable_since = None;
            self.close(IncidentKind::NotVisible, inp.now);
        } else if self.last_sign().is_some() {
            let since = *self.unreadable_since.get_or_insert(inp.now);
            if inp.now - since >= cfg.not_visible_secs {
                self.start(IncidentKind::NotVisible, since);
            }
        }
        let looting = self.looting(cfg);
        if looting {
            // Hunting without EXP: as long as the loot keeps coming.
            if let Some(ll) = self.last_loot.filter(|ll| inp.readable && inp.now - ll.max(self.last_fight.unwrap_or(0.0)) > self.loot_threshold(cfg)) {
                self.start(IncidentKind::NoLoot, ll);
            }
        } else if let Some(lg) = self.last_gain.filter(|_| !inp.max_level) {
            // Loot well after the last EXP: the hunt goes on, its EXP only not to be seen (a
            // battle log that shows one kill again and again), and the pause counts from there.
            // A fight seen on the HUD too.
            let from = self.last_loot.filter(|l| *l - lg >= LOOT_AFTER_EXP).unwrap_or(lg).max(self.last_fight.unwrap_or(lg));
            if inp.readable && inp.now - from > self.threshold(cfg) {
                self.start(IncidentKind::NoExp, lg);
            }
        }
        match (inp.rate_recent, inp.rate_avg) {
            // Without EXP on purpose, the EXP rate tells nothing.
            _ if looting || inp.max_level => self.close(IncidentKind::RateDrop, inp.now),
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
        for k in [IncidentKind::NotVisible, IncidentKind::Death, IncidentKind::NoExp, IncidentKind::NoLoot] {
            if let Some(i) = self.open(k) {
                return HuntStatus::Problem(k, self.incidents[i].start);
            }
        }
        if self.looting(cfg) {
            return HuntStatus::Looting;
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

    fn v(cur: u32, max: u32) -> Option<crate::vitals::Vital> {
        Some(crate::vitals::Vital { cur, max })
    }

    /// Hits taken or skills cast, three times a minute: a fight. Regeneration, a buff recast now
    /// and then, or a level up (new maximum) are none.
    #[test]
    fn fight_from_hp_and_sp_falls() {
        let mut f = FightSigns::default();
        assert!(!f.look(0.0, v(1000, 1000), v(300, 300)));
        // Standing idle: the bars rise or stay.
        assert!(!f.look(1.0, v(1000, 1000), v(300, 300)));
        // One buff recast: one fall.
        assert!(!f.look(2.0, v(1000, 1000), v(280, 300)));
        assert!(!f.look(3.0, v(1000, 1000), v(290, 300)));
        // A level up: higher maximum, lower share, no fall.
        assert!(!f.look(4.0, v(1000, 1100), v(290, 320)));
        // Fighting: hits and skills.
        assert!(!f.look(10.0, v(900, 1100), v(290, 320)));
        assert!(f.look(11.0, v(900, 1100), v(250, 320)));
        // Unread ticks keep it.
        assert!(f.look(12.0, None, None));
        // A minute after the last falls it is over.
        assert!(!f.look(72.0, v(1100, 1100), v(320, 320)));
    }

    /// A long fight without a kill (a boss) keeps "no EXP" away; once the fight ends it counts
    /// from there.
    #[test]
    fn a_long_fight_is_no_stop() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        m.update(inp(0.0, true), &cfg);
        for t in (10..600).step_by(10) {
            m.fight(t as f64);
            m.update(inp(t as f64, false), &cfg);
            assert!(!matches!(m.status(&cfg), HuntStatus::Problem(..)), "at {t}");
        }
        assert_eq!(m.last_sign(), Some(590.0));
        // Over 2 minutes (the alarm at the least) after the fight: "no EXP".
        m.update(inp(800.0, false), &cfg);
        assert!(matches!(m.status(&cfg), HuntStatus::Problem(IncidentKind::NoExp, _)));
    }

    /// At the highest level no EXP comes (Khabib_Normagomedov and -Sandra- at 70 on 2026-10-20):
    /// no "no EXP", the loot shows the hunt, and a stop of the loot is told.
    #[test]
    fn at_the_highest_level_the_loot_is_the_hunt() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        for t in 0..100 {
            m.update(inp(t as f64, t % 10 == 0), &cfg);
        }
        let top = |now: f64| HuntInput { max_level: true, ..inp(now, false) };
        for t in 100..2000 {
            if t % 60 == 0 {
                m.loot(t as f64, &cfg);
            }
            m.update(top(t as f64), &cfg);
        }
        assert_eq!(m.status(&cfg), HuntStatus::Looting);
        assert!(m.incidents.iter().all(|i| i.kind != IncidentKind::NoExp), "{:?}", m.incidents);
        for t in 2000..3000 {
            m.update(top(t as f64), &cfg);
        }
        assert!(matches!(m.status(&cfg), HuntStatus::Problem(IncidentKind::NoLoot, _)), "{:?}", m.status(&cfg));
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

    /// Fiese_Hexe on 16.10.2026: EXP until 20:29, from 20:33 on in Western Cave Karu only
    /// Organization's Honor and Guild Flames, a median 22 s apart, once 7 minutes none.
    #[test]
    fn loot_without_exp_is_hunting() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        let mut alerts = Vec::new();
        for t in 0..=2400 {
            let now = t as f64;
            let gained = t <= 300 && t % 10 == 0;
            // Pickups every 30 s from 450 on, none between 1200 and 1640.
            let loot = t >= 450 && t % 30 == 0 && !(1200 < t && t < 1640);
            let rate = if t <= 300 { 100.0 } else { 0.0 };
            m.update(HuntInput { rate_recent: Some(rate), rate_avg: Some(100.0), active_secs: 1500.0 + now, ..inp(now, gained) }, &cfg);
            if loot {
                m.loot(now, &cfg);
            }
            alerts.extend(m.new_problem);
            match t {
                // No EXP, nothing picked up yet: that is an incident.
                440 => assert_eq!(m.status(&cfg), HuntStatus::Problem(IncidentKind::NoExp, 300.0)),
                // Loot when the EXP is long overdue: hunting without EXP.
                450 | 1000 | 1450 | 2400 => assert_eq!(m.status(&cfg), HuntStatus::Looting, "{}", t),
                // Five minutes without a pickup.
                1520 => assert_eq!(m.status(&cfg), HuntStatus::Problem(IncidentKind::NoLoot, 1200.0)),
                _ => {}
            }
        }
        assert_eq!(alerts, vec![IncidentKind::NoExp, IncidentKind::NoLoot]);
        let spans: Vec<(IncidentKind, f64, Option<f64>)> = m.incidents.iter().filter(|i| i.kind.is_problem()).map(|i| (i.kind, i.start, i.end)).collect();
        assert_eq!(spans, vec![(IncidentKind::NoExp, 300.0, Some(450.0)), (IncidentKind::NoLoot, 1200.0, Some(1650.0))]);
        // EXP again: back to normal.
        m.update(inp(2401.0, true), &cfg);
        assert_eq!(m.status(&cfg), HuntStatus::Ok);
        assert!(!m.looting(&cfg));
    }

    /// A stalled autohunt picks up the last drop seconds after its last kill: that keeps
    /// nothing going.
    #[test]
    fn last_drop_after_a_stall_is_no_hunting() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        for t in 0..=600 {
            let now = t as f64;
            m.update(inp(now, t <= 300 && t % 10 == 0), &cfg);
            if t == 304 || t == 306 {
                m.loot(now, &cfg);
            }
            if t == 421 {
                assert_eq!(m.status(&cfg), HuntStatus::Problem(IncidentKind::NoExp, 300.0));
            }
        }
        assert!(!m.looting(&cfg));
        assert_eq!(m.status(&cfg), HuntStatus::Problem(IncidentKind::NoExp, 300.0));
    }

    /// NinaAckermann on 18.10.2026 18:22–18:47 in Geffen Field: her battle log showed one kill
    /// again and again, so EXP came only with her bar's pixel steps (minutes apart), while her
    /// weight rose almost every minute (what she picked up, read once a minute in her weight
    /// log). Eight times "Keine EXP mehr" then; with the weight one.
    #[test]
    fn loot_between_rare_exp_keeps_the_hunt_going() {
        let cfg = HuntConfig::default();
        let clock = |hms: &str| {
            let v: Vec<f64> = hms.split(':').map(|x| x.parse().unwrap()).collect();
            v[0] * 3600.0 + v[1] * 60.0 + v[2]
        };
        let gains: Vec<f64> = ["18:25:41", "18:29:25", "18:33:04", "18:34:44", "18:37:10", "18:39:45", "18:41:54", "18:44:22", "18:46:29"].iter().map(|t| clock(t)).collect();
        let weights: Vec<(f64, u32)> = [
            ("18:22:28", 475), ("18:23:31", 479), ("18:24:34", 521), ("18:25:37", 535), ("18:26:40", 539), ("18:27:43", 551), ("18:28:46", 554),
            ("18:29:49", 561), ("18:30:52", 574), ("18:31:55", 580), ("18:32:58", 589), ("18:34:01", 656), ("18:35:04", 735), ("18:36:07", 747),
            ("18:37:10", 756), ("18:38:13", 763), ("18:39:16", 774), ("18:40:19", 782), ("18:41:22", 791), ("18:42:25", 800), ("18:43:28", 759),
            ("18:44:31", 767), ("18:45:34", 759), ("18:46:37", 765),
        ]
        .iter()
        .map(|(t, w)| (clock(t), *w))
        .collect();
        let play = |with_weight: bool| {
            let mut m = HuntMonitor::default();
            let start = clock("18:22:28") - 600.0;
            let mut alerts = 0;
            let mut last_w: Option<u32> = None;
            let mut t = start;
            while t <= clock("18:47:00") {
                // Before: a kill every 6.4 s, as long as the kill thread saw her monsters die.
                let gained = if t < clock("18:22:28") { ((t - start) / 6.4).fract() < 1.0 / 6.4 } else { gains.iter().any(|g| (t - g).abs() < 0.5) };
                m.update(inp(t, gained), &cfg);
                if let Some(&(_, w)) = weights.iter().find(|(wt, _)| (t - wt).abs() < 0.5) {
                    if with_weight && last_w.is_some_and(|l| w > l) {
                        m.loot(t, &cfg);
                    }
                    last_w = Some(w);
                }
                alerts += m.new_problem.is_some() as u32;
                t += 1.0;
            }
            (alerts, m.status(&cfg))
        };
        assert_eq!(play(false).0, 8, "nur EXP: wie im Spiel achtmal „Keine EXP mehr“");
        // One is left: 18:46:23, six seconds before her next EXP; the weight log's one row
        // since the EXP before came 9 s after it (the tracker reads the weight every few
        // seconds, the log keeps one read a minute).
        let (alerts, status) = play(true);
        assert_eq!(alerts, 1);
        assert_eq!(status, HuntStatus::Ok);
    }

    /// Without any EXP since the start: loot over more than two minutes is hunting too.
    #[test]
    fn loot_only_from_the_start() {
        let cfg = HuntConfig::default();
        let mut m = HuntMonitor::default();
        for t in 0..=200 {
            let now = t as f64;
            m.update(inp(now, false), &cfg);
            if t % 40 == 0 {
                m.loot(now, &cfg);
            }
            if t == 100 {
                assert_eq!(m.status(&cfg), HuntStatus::Unknown);
            }
        }
        assert_eq!(m.status(&cfg), HuntStatus::Looting);
        assert!(m.incidents.is_empty());
    }
}
