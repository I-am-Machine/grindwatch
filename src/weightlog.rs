//! Weight gain while autohunting, kept across sessions, per character and map: how fast the
//! inventory fills depends on what drops on the map and on what the character's autohunt is set
//! to pick up. Every client hunting on a map also feeds a per-map total, which serves characters
//! that have no data of their own there yet. The learned rates drive the "inventory full in"
//! forecast before enough live data of the current session is available.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Gaps between two weight reads longer than this are not counted (window minimized, map
/// change, tracker closed).
pub const MAX_GAP: f64 = 90.0;
/// A drop larger than this share of the maximum is storage or selling, not consumption.
pub const BIG_DROP: f64 = 0.03;
/// A rise larger than this share of the maximum between two reads a few seconds apart is not a
/// pickup (trade, storage, or a misread number) and is not learned.
pub const BIG_JUMP: f64 = 0.05;
/// Observed time per map before its rate is used.
pub const MIN_SECS: f64 = 600.0;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct MapStat {
    /// Seconds of hunting observed on the map.
    pub secs: f64,
    /// Net weight change in that time (pickups minus consumed items).
    pub gain: f64,
}

impl MapStat {
    /// Weight per hour, once enough time was observed.
    pub fn per_hour(&self) -> Option<f64> {
        (self.secs >= MIN_SECS).then(|| self.gain / self.secs * 3600.0)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct WeightLog {
    /// All characters together, per map.
    pub maps: BTreeMap<String, MapStat>,
    /// Per character, per map.
    pub chars: BTreeMap<String, BTreeMap<String, MapStat>>,
    /// Per character: the weight it keeps after a storage run (equipment, potions), where an
    /// emptied inventory starts filling again.
    #[serde(default)]
    pub bases: BTreeMap<String, u32>,
}

impl WeightLog {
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

    /// Adds the change between two consecutive weight reads of `char` on `map`, `dt` seconds
    /// apart, while its autohunt was on. Returns false when the interval was not usable.
    pub fn add(&mut self, char: &str, map: &str, dt: f64, from: u32, to: u32, max: u32) -> bool {
        let delta = to as f64 - from as f64;
        if dt <= 0.0 || dt > MAX_GAP || delta < -(max as f64 * BIG_DROP) || delta > max as f64 * BIG_JUMP {
            return false;
        }
        for s in [self.maps.entry(map.to_string()).or_default(), self.chars.entry(char.to_string()).or_default().entry(map.to_string()).or_default()] {
            s.secs += dt;
            s.gain += delta;
        }
        true
    }

    /// The character's own rate on the map once it has enough data, else the map's total.
    /// The flag tells whether the character's own data was used.
    pub fn rate(&self, char: &str, map: &str) -> Option<(f64, bool)> {
        self.rate_with_secs(char, map).map(|(r, _, own)| (r, own))
    }

    /// Like `rate`, with the seconds of data behind it.
    pub fn rate_with_secs(&self, char: &str, map: &str) -> Option<(f64, f64, bool)> {
        let own = self.chars.get(char).and_then(|m| m.get(map)).and_then(|s| Some((s.per_hour()?, s.secs, true)));
        own.or_else(|| self.maps.get(map).and_then(|s| Some((s.per_hour()?, s.secs, false))))
    }

    /// Forgets the weight gain logged on `map` (all characters).
    /// Gives maps their full names (see `LootLog::rename_maps`), adding up what was logged under
    /// both. Returns whether anything changed.
    pub fn rename_maps(&mut self, full: impl Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        let mut fix = |m: &mut BTreeMap<String, MapStat>| {
            let names: Vec<String> = m.keys().cloned().collect();
            for old in names {
                if let Some(new) = full(&old).filter(|n| *n != old) {
                    let from = m.remove(&old).unwrap_or_default();
                    let t = m.entry(new).or_default();
                    t.secs += from.secs;
                    t.gain += from.gain;
                    changed = true;
                }
            }
        };
        fix(&mut self.maps);
        for maps in self.chars.values_mut() {
            fix(maps);
        }
        changed
    }

    /// Forgets every map's weight values; the characters' storage bases stay (they are how the
    /// inventory is packed, not data of a hunt).
    pub fn reset_all(&mut self) {
        self.maps.clear();
        self.chars.clear();
    }

    pub fn reset_map(&mut self, map: &str) {
        self.maps.remove(map);
        for m in self.chars.values_mut() {
            m.remove(map);
        }
        self.chars.retain(|_, m| !m.is_empty());
    }

    pub fn get(&self, map: &str) -> Option<MapStat> {
        self.maps.get(map).copied()
    }

    /// Characters with data of their own (per map or a storage base).
    pub fn char_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.chars.keys().chain(self.bases.keys()).cloned().collect();
        v.sort();
        v.dedup();
        v
    }

    /// Moves what was logged under `from` (a misread of the name) to `into`. The per-map totals
    /// of all characters stay as they are: the weight was real.
    pub fn merge_char(&mut self, from: &str, into: &str) {
        if let Some(maps) = self.chars.remove(from) {
            let target = self.chars.entry(into.to_string()).or_default();
            for (map, s) in maps {
                let t = target.entry(map).or_default();
                t.secs += s.secs;
                t.gain += s.gain;
            }
        }
        if let Some(base) = self.bases.remove(from) {
            self.bases.entry(into.to_string()).or_insert(base);
        }
    }

    /// Forgets the character's own data (the per-map totals stay).
    pub fn drop_char(&mut self, name: &str) {
        self.chars.remove(name);
        self.bases.remove(name);
    }

    pub fn get_char(&self, char: &str, map: &str) -> Option<MapStat> {
        self.chars.get(char).and_then(|m| m.get(map)).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_rate_per_map_and_skips_storage() {
        let mut log = WeightLog::default();
        // 20 minutes on one map, +10 weight per minute, one potion used (-2).
        let mut w = 1000;
        for k in 0..20 {
            let next = if k == 7 { w - 2 } else { w + 10 };
            assert!(log.add("Lisel_Hexe", "Nordfeld Cave 2F", 60.0, w, next, 5800));
            w = next;
        }
        // Storage run: big drop and a long gap are ignored, so is a jump no pickup explains.
        assert!(!log.add("Lisel_Hexe", "Nordfeld Cave 2F", 5.0, w, w + 1000, 5800));
        assert!(!log.add("Lisel_Hexe", "Nordfeld Cave 2F", 60.0, w, 200, 5800));
        assert!(!log.add("Lisel_Hexe", "Nordfeld Cave 2F", 900.0, 200, 400, 5800));
        let s = log.get("Nordfeld Cave 2F").unwrap();
        assert_eq!(s.secs, 1200.0);
        assert!((s.per_hour().unwrap() - (19.0 * 10.0 - 2.0) * 3.0).abs() < 1e-6);
        assert_eq!(log.get("Undersea Cave 1F"), None);
        assert_eq!(log.get_char("Lisel_Hexe", "Nordfeld Cave 2F"), Some(s));
        // Own data first, the map's total for a character without data there.
        assert_eq!(log.rate("Lisel_Hexe", "Nordfeld Cave 2F").map(|r| r.1), Some(true));
        assert_eq!(log.rate("Bandito", "Nordfeld Cave 2F").map(|r| r.1), Some(false));
        assert_eq!(log.rate("Bandito", "Undersea Cave 1F"), None);
        assert_eq!(MapStat { secs: 300.0, gain: 50.0 }.per_hour(), None);
        // One map reset: gone for every character, the others stay.
        log.add("Lisel_Hexe", "Undersea Cave 1F", 60.0, 300, 310, 5800);
        log.bases.insert("Lisel_Hexe".into(), 300);
        log.reset_map("Nordfeld Cave 2F");
        assert_eq!(log.get("Nordfeld Cave 2F"), None);
        assert_eq!(log.rate("Lisel_Hexe", "Nordfeld Cave 2F"), None);
        assert_eq!(log.get_char("Lisel_Hexe", "Undersea Cave 1F").map(|s| s.secs), Some(60.0));
        assert_eq!(log.bases["Lisel_Hexe"], 300);
    }

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("grindwatch_wlog_{}", std::process::id()));
        let path = dir.join("gewicht-maps.json");
        let mut log = WeightLog::default();
        log.add("Sinx", "Payon Cave 1F", 60.0, 100, 130, 3000);
        log.save(&path).unwrap();
        assert_eq!(WeightLog::load(&path), log);
        let _ = std::fs::remove_dir_all(dir);
    }
}
