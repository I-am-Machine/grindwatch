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
    /// emptied inventory starts filling again. In pots mode without the autopot's potions.
    #[serde(default)]
    pub bases: BTreeMap<String, u32>,
    /// Per character in pots mode, per map: the change of its weight without the autopot's
    /// potions, which is what it picks up. Apart from `chars`: drinking takes off far more than
    /// the loot brings, and new potions come in while it hunts.
    #[serde(default)]
    pub loot: BTreeMap<String, BTreeMap<String, MapStat>>,
    /// Per character: when it last picked something up while hunting (Unix seconds). A
    /// character whose autohunt picks up cards only goes hours without a pickup; after a restart
    /// (an update) this keeps it from being called one that picks nothing up.
    #[serde(default)]
    pub looted: BTreeMap<String, i64>,
    /// 1 since the bases of characters in pots mode are kept without their potions and their
    /// drinking left the per-map totals (`without_pots`).
    #[serde(default)]
    pub version: u32,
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
        self.learn(false, char, map, dt, from, to, max)
    }

    /// Like `add` for a character in pots mode, `from` and `to` its weight without the
    /// autopot's potions: learnt apart from its full weight, and for the map as what it brings.
    pub fn add_loot(&mut self, char: &str, map: &str, dt: f64, from: u32, to: u32, max: u32) -> bool {
        self.learn(true, char, map, dt, from, to, max)
    }

    #[allow(clippy::too_many_arguments)]
    fn learn(&mut self, pots: bool, char: &str, map: &str, dt: f64, from: u32, to: u32, max: u32) -> bool {
        let delta = to as f64 - from as f64;
        if dt <= 0.0 || dt > MAX_GAP || delta < -(max as f64 * BIG_DROP) || delta > max as f64 * BIG_JUMP {
            return false;
        }
        let own = if pots { &mut self.loot } else { &mut self.chars };
        for s in [self.maps.entry(map.to_string()).or_default(), own.entry(char.to_string()).or_default().entry(map.to_string()).or_default()] {
            s.secs += dt;
            s.gain += delta;
        }
        true
    }

    /// The character's own rate on the map once it has enough data, else the map's total.
    /// `pots`: of its weight without the autopot's potions (pots mode). The flag tells whether
    /// the character's own data was used.
    pub fn rate(&self, char: &str, map: &str, pots: bool) -> Option<(f64, bool)> {
        self.rate_with_secs(char, map, pots).map(|(r, _, own)| (r, own))
    }

    /// Like `rate`, with the seconds of data behind it.
    pub fn rate_with_secs(&self, char: &str, map: &str, pots: bool) -> Option<(f64, f64, bool)> {
        let chars = if pots { &self.loot } else { &self.chars };
        let own = chars.get(char).and_then(|m| m.get(map)).and_then(|s| Some((s.per_hour()?, s.secs, true)));
        own.or_else(|| self.maps.get(map).and_then(|s| Some((s.per_hour()?, s.secs, false))))
    }

    /// Once: the characters in pots mode (`potter`) lose their storage base, taken with the
    /// potions they had just taken out, and their full weight leaves the per-map totals: what
    /// they drank pulled the map's rate down for every character (one drinking 190 Blue Herbs an
    /// hour took Nordfeld Cave 2F from 170 to 68 per hour). Their own data stays. Returns
    /// whether anything changed.
    pub fn without_pots(&mut self, potter: impl Fn(&str) -> bool) -> bool {
        if self.version >= 1 {
            return false;
        }
        self.version = 1;
        for name in self.char_names().into_iter().filter(|n| potter(n)) {
            self.bases.remove(&name);
            for (map, s) in self.chars.get(&name).into_iter().flatten() {
                if let Some(t) = self.maps.get_mut(map) {
                    t.secs -= s.secs;
                    t.gain -= s.gain;
                }
            }
        }
        self.maps.retain(|_, s| s.secs >= 1.0);
        true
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
        for maps in self.chars.values_mut().chain(self.loot.values_mut()) {
            fix(maps);
        }
        changed
    }

    /// Forgets every map's weight values; the characters' storage bases stay (they are how the
    /// inventory is packed, not data of a hunt).
    pub fn reset_all(&mut self) {
        self.maps.clear();
        self.chars.clear();
        self.loot.clear();
    }

    pub fn reset_map(&mut self, map: &str) {
        self.maps.remove(map);
        for m in self.chars.values_mut().chain(self.loot.values_mut()) {
            m.remove(map);
        }
        self.chars.retain(|_, m| !m.is_empty());
        self.loot.retain(|_, m| !m.is_empty());
    }

    pub fn get(&self, map: &str) -> Option<MapStat> {
        self.maps.get(map).copied()
    }

    /// Characters with data of their own (per map or a storage base).
    pub fn char_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.chars.keys().chain(self.loot.keys()).chain(self.bases.keys()).cloned().collect();
        v.sort();
        v.dedup();
        v
    }

    /// Moves what was logged under `from` (a misread of the name) to `into`. The per-map totals
    /// of all characters stay as they are: the weight was real.
    pub fn merge_char(&mut self, from: &str, into: &str) {
        for chars in [&mut self.chars, &mut self.loot] {
            if let Some(maps) = chars.remove(from) {
                let target = chars.entry(into.to_string()).or_default();
                for (map, s) in maps {
                    let t = target.entry(map).or_default();
                    t.secs += s.secs;
                    t.gain += s.gain;
                }
            }
        }
        if let Some(base) = self.bases.remove(from) {
            self.bases.entry(into.to_string()).or_insert(base);
        }
        if let Some(at) = self.looted.remove(from) {
            let t = self.looted.entry(into.to_string()).or_insert(at);
            *t = (*t).max(at);
        }
    }

    /// Forgets the character's own data (the per-map totals stay).
    pub fn drop_char(&mut self, name: &str) {
        self.chars.remove(name);
        self.loot.remove(name);
        self.bases.remove(name);
        self.looted.remove(name);
    }

    /// Notes that `char` picked something up while hunting at `at` (Unix seconds). Returns
    /// whether that is news: a minute or more after the time noted.
    pub fn note_looted(&mut self, char: &str, at: i64) -> bool {
        match self.looted.get_mut(char) {
            Some(t) if at < *t + 60 => false,
            Some(t) => {
                *t = at;
                true
            }
            None => {
                self.looted.insert(char.to_string(), at);
                true
            }
        }
    }

    /// When `char` last picked something up while hunting (Unix seconds), as noted.
    pub fn looted(&self, char: &str) -> Option<i64> {
        self.looted.get(char).copied()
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
        assert_eq!(log.rate("Lisel_Hexe", "Nordfeld Cave 2F", false).map(|r| r.1), Some(true));
        assert_eq!(log.rate("Bandito", "Nordfeld Cave 2F", false).map(|r| r.1), Some(false));
        assert_eq!(log.rate("Bandito", "Undersea Cave 1F", false), None);
        assert_eq!(MapStat { secs: 300.0, gain: 50.0 }.per_hour(), None);
        // One map reset: gone for every character, the others stay.
        log.add("Lisel_Hexe", "Undersea Cave 1F", 60.0, 300, 310, 5800);
        log.bases.insert("Lisel_Hexe".into(), 300);
        log.reset_map("Nordfeld Cave 2F");
        assert_eq!(log.get("Nordfeld Cave 2F"), None);
        assert_eq!(log.rate("Lisel_Hexe", "Nordfeld Cave 2F", false), None);
        assert_eq!(log.get_char("Lisel_Hexe", "Undersea Cave 1F").map(|s| s.secs), Some(60.0));
        assert_eq!(log.bases["Lisel_Hexe"], 300);
    }

    #[test]
    fn pots_mode_learns_the_loot_apart() {
        let mut log = WeightLog::default();
        // Before pots mode: ten minutes of the full weight, drinking more than it picks up.
        for k in 0..10 {
            assert!(log.add("I-Farm-Everything", "Nordfeld Cave 2F", 60.0, 2000 - 9 * k, 1991 - 9 * k, 5500));
            assert!(log.add("Anna", "Nordfeld Cave 2F", 60.0, 1000 + 3 * k, 1003 + 3 * k, 5800));
        }
        log.bases.insert("I-Farm-Everything".into(), 4874);
        log.bases.insert("Anna".into(), 400);
        // Pots mode: 20 minutes of the weight without the potions, +60 an hour.
        for k in 0..20 {
            assert!(log.add_loot("I-Farm-Everything", "Nordfeld Cave 2F", 60.0, 1000 + k, 1001 + k, 5500));
        }
        let (loot, own) = log.rate("I-Farm-Everything", "Nordfeld Cave 2F", true).unwrap();
        assert!(own && (loot - 60.0).abs() < 1e-9, "{loot}");
        let (full, _) = log.rate("I-Farm-Everything", "Nordfeld Cave 2F", false).unwrap();
        assert!((full + 540.0).abs() < 1e-9, "{full}");
        // Without loot data of its own: the map's total.
        assert_eq!(log.rate("Anna", "Nordfeld Cave 2F", true).map(|r| r.1), Some(false));
        // Once: its drinking leaves the map's total and its base goes, the others stay.
        assert!(log.without_pots(|n| n == "I-Farm-Everything"));
        let map = log.get("Nordfeld Cave 2F").unwrap();
        assert_eq!((map.secs, map.gain), (1800.0, 50.0));
        assert_eq!(log.bases.get("I-Farm-Everything"), None);
        assert_eq!(log.bases["Anna"], 400);
        assert_eq!(log.get_char("I-Farm-Everything", "Nordfeld Cave 2F").map(|s| s.gain), Some(-90.0));
        log.bases.insert("I-Farm-Everything".into(), 700);
        assert!(!log.without_pots(|n| n == "I-Farm-Everything"));
        assert_eq!(log.bases["I-Farm-Everything"], 700);
        // A map only a character in pots mode was on leaves the totals.
        let mut log = WeightLog::default();
        log.add("OnlySage", "Sograt Desert", 60.0, 2000, 1970, 4800);
        assert!(log.without_pots(|n| n == "OnlySage"));
        assert_eq!(log.get("Sograt Desert"), None);
        // Names merge and drop with their loot data.
        log.add_loot("0nlySage", "Sograt Desert", 60.0, 200, 210, 4800);
        log.merge_char("0nlySage", "OnlySage");
        assert_eq!(log.loot["OnlySage"]["Sograt Desert"].gain, 10.0);
        assert_eq!(log.char_names(), ["OnlySage"]);
        log.drop_char("OnlySage");
        assert!(log.loot.is_empty());
    }

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("grindwatch_wlog_{}", std::process::id()));
        let path = dir.join("gewicht-maps.json");
        let mut log = WeightLog::default();
        log.add("Sinx", "Payon Cave 1F", 60.0, 100, 130, 3000);
        assert!(log.note_looted("ThisIsNuts!", 1_762_204_000));
        log.save(&path).unwrap();
        assert_eq!(WeightLog::load(&path), log);
        assert_eq!(WeightLog::load(&path).looted("ThisIsNuts!"), Some(1_762_204_000));
        // A file of an earlier version, without the pickups.
        std::fs::write(&path, r#"{"maps":{},"chars":{}}"#).unwrap();
        assert_eq!(WeightLog::load(&path).looted("ThisIsNuts!"), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn last_pickups_are_noted_per_character() {
        let mut log = WeightLog::default();
        assert!(log.note_looted("ThisIsNuts!", 1000));
        assert!(!log.note_looted("ThisIsNuts!", 1059), "within the minute: nothing new to save");
        assert!(!log.note_looted("ThisIsNuts!", 900), "older");
        assert!(log.note_looted("ThisIsNuts!", 1060));
        assert_eq!(log.looted("ThisIsNuts!"), Some(1060));
        // A misread name merges into the right one with the newer time; dropped with the rest.
        log.note_looted("ThisIsNutsl", 5000);
        log.merge_char("ThisIsNutsl", "ThisIsNuts!");
        assert_eq!((log.looted("ThisIsNuts!"), log.looted("ThisIsNutsl")), (Some(5000), None));
        log.drop_char("ThisIsNuts!");
        assert_eq!(log.looted("ThisIsNuts!"), None);
    }
}
