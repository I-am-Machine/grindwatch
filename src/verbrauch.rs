//! Potions and converters used while hunting, kept across sessions per character: how many
//! pieces an hour the autopot drinks and the autohunt takes, by map once enough was watched
//! there. Before, the pace came from the uses of the running session alone, so after a start
//! of the tracker (or a character change on a client) "reicht ~" stood empty or rested on the
//! first two uses, and the warnings came late. The logged pace stands in until the live uses
//! outweigh it (see `pots::apply_prior`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Hunting seconds watched before a logged pace counts.
pub const MIN_SECS: f64 = 900.0;
/// Seconds of logged pace the live uses are weighed against: potions are drunk every few
/// seconds, so half an hour of live uses outweighs the log; a converter lasts 20 minutes, so
/// the log keeps its weight for a few hours.
pub const PRIOR_POTS: f64 = 1800.0;
pub const PRIOR_CONV: f64 = 5400.0;

/// The kinds logged: the autopot's SP and HP items, the autohunt's converters.
pub const SP: &str = "sp";
pub const HP: &str = "hp";
pub const CONV: &str = "conv";

/// Seconds of logged pace a kind's live uses are weighed against.
pub fn prior_secs(kind: &str) -> f64 {
    if kind == CONV {
        PRIOR_CONV
    } else {
        PRIOR_POTS
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct UsageStat {
    /// Seconds of hunting in which the counts were watched (inventory open on the potions).
    pub secs: f64,
    /// Pieces used in that time.
    pub used: f64,
}

impl UsageStat {
    /// Pieces per hour, once enough was watched.
    pub fn per_hour(&self) -> Option<f64> {
        (self.secs >= MIN_SECS).then(|| self.used / self.secs * 3600.0)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct UsageLog {
    /// Per character and kind: all maps together.
    pub chars: BTreeMap<String, BTreeMap<String, UsageStat>>,
    /// Per character, kind and map.
    #[serde(default)]
    pub maps: BTreeMap<String, BTreeMap<String, BTreeMap<String, UsageStat>>>,
}

impl UsageLog {
    pub fn load(path: &Path) -> Self {
        crate::config::load_json_or_keep(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, path)
    }

    /// Adds `dt` watched hunting seconds of `char` on `map` with `used` pieces of `kind` gone in
    /// them. Returns false when there was nothing to add.
    pub fn add(&mut self, char: &str, kind: &str, map: Option<&str>, dt: f64, used: u32) -> bool {
        if dt <= 0.0 || char.is_empty() {
            return false;
        }
        let total = self.chars.entry(char.to_string()).or_default().entry(kind.to_string()).or_default();
        total.secs += dt;
        total.used += used as f64;
        if let Some(map) = map.filter(|m| !m.is_empty()) {
            let s = self.maps.entry(char.to_string()).or_default().entry(kind.to_string()).or_default().entry(map.to_string()).or_default();
            s.secs += dt;
            s.used += used as f64;
        }
        true
    }

    /// The pace logged for the character: on this map once enough was watched there, else over
    /// all its maps. With the seconds behind it and whether it is the map's own.
    pub fn rate(&self, char: &str, kind: &str, map: Option<&str>) -> Option<(f64, f64, bool)> {
        let on_map = map.and_then(|m| self.maps.get(char)?.get(kind)?.get(m)).and_then(|s| Some((s.per_hour()?, s.secs, true)));
        on_map.or_else(|| self.chars.get(char)?.get(kind).and_then(|s| Some((s.per_hour()?, s.secs, false))))
    }

    /// What was logged for the character of the kind, all maps together.
    pub fn get(&self, char: &str, kind: &str) -> Option<UsageStat> {
        self.chars.get(char)?.get(kind).copied()
    }

    pub fn reset_all(&mut self) {
        self.chars.clear();
        self.maps.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pace_needs_a_quarter_of_an_hour_and_prefers_the_map() {
        let mut log = UsageLog::default();
        // Ten minutes of Blue Herbs on one map: not enough yet.
        for _ in 0..20 {
            assert!(log.add("JustSage", SP, Some("Nordfeld Cave 2F"), 30.0, 2));
        }
        assert_eq!(log.rate("JustSage", SP, Some("Nordfeld Cave 2F")), None);
        assert_eq!(log.get("JustSage", SP), Some(UsageStat { secs: 600.0, used: 40.0 }));
        // Another map brings the character's total over the quarter of an hour: its pace counts
        // for every map, the map's own once it has enough itself.
        for _ in 0..40 {
            log.add("JustSage", SP, Some("Sograt Desert"), 30.0, 1);
        }
        let (r, secs, own) = log.rate("JustSage", SP, Some("Nordfeld Cave 2F")).unwrap();
        assert!((r - 80.0 / 1800.0 * 3600.0).abs() < 1e-9 && secs == 1800.0 && !own);
        let (r, secs, own) = log.rate("JustSage", SP, Some("Sograt Desert")).unwrap();
        assert!((r - 120.0).abs() < 1e-9 && secs == 1200.0 && own);
        assert_eq!(log.rate("JustSage", SP, None).map(|r| r.2), Some(false));
        // Other kinds and characters stay apart; nothing is logged without time.
        assert_eq!(log.rate("JustSage", CONV, None), None);
        assert_eq!(log.rate("Bandito", SP, None), None);
        assert!(!log.add("JustSage", SP, None, 0.0, 1));
        assert!(!log.add("", SP, None, 10.0, 1));
        log.reset_all();
        assert_eq!(log.rate("JustSage", SP, None), None);
    }

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("grindwatch_verbrauch_{}", std::process::id()));
        let path = dir.join("verbrauch.json");
        let mut log = UsageLog::default();
        log.add("Sinx", CONV, Some("Payon Cave 1F"), 1200.0, 1);
        log.save(&path).unwrap();
        assert_eq!(UsageLog::load(&path), log);
        let _ = std::fs::remove_dir_all(dir);
    }
}
