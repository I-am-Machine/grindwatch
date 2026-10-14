//! Loot per map, kept across sessions: how much NPC value a character picks up per hour of
//! hunting on each map, and what. Every client also feeds a per-map total for characters that
//! have no data of their own there yet. The learned rates give the Zeny/h on a map from the
//! first minute, before the live measurement of the current visit is long enough.

use crate::pricebook::PriceBook;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Gaps between two updates longer than this are not counted as hunting time.
pub const MAX_GAP: f64 = 90.0;
/// Observed hunting time on a map before its rate is used.
pub const MIN_SECS: f64 = 600.0;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct MapLoot {
    /// Seconds of hunting observed (battle log readable, autohunt on).
    pub secs: f64,
    /// NPC value of everything picked up in that time.
    pub zeny: u64,
    /// Item -> (amount, NPC value).
    pub items: BTreeMap<String, (u64, u64)>,
}

impl MapLoot {
    /// Value of everything picked up, at the player's own prices where set.
    pub fn value(&self, book: &PriceBook) -> u64 {
        self.items.iter().map(|(item, (n, npc))| book.value(item, *n, *npc)).sum()
    }

    /// Value per hour, once enough time was observed.
    pub fn per_hour(&self, book: &PriceBook) -> Option<f64> {
        (self.secs >= MIN_SECS).then(|| self.value(book) as f64 / self.secs * 3600.0)
    }
}

/// When the recording started, as shown: "11.10.2026 01:05".
pub const SINCE_FORMAT: &str = "%d.%m.%Y %H:%M";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct LootLog {
    /// Day and time the recording started ("11.10.2026 01:05"; older files have the day only).
    #[serde(default)]
    pub since: Option<String>,
    /// All characters together, per map.
    pub maps: BTreeMap<String, MapLoot>,
    /// Per character, per map.
    pub chars: BTreeMap<String, BTreeMap<String, MapLoot>>,
    /// Per character, all maps together, since the Zeny total was last set to 0 (the per-map data
    /// above keeps everything). Files of earlier versions lack it: it starts as the sum of `chars`.
    #[serde(default)]
    pub totals: Option<BTreeMap<String, MapLoot>>,
    /// Day and time the Zeny total started; `since` until it is first set to 0.
    #[serde(default)]
    pub totals_since: Option<String>,
}

fn merge(into: &mut MapLoot, from: &MapLoot) {
    into.secs += from.secs;
    into.zeny += from.zeny;
    for (item, (n, z)) in &from.items {
        let e = into.items.entry(item.clone()).or_default();
        e.0 += n;
        e.1 += z;
    }
}

impl LootLog {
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

    /// Older files kept only the day the recording started. The pickup protocol
    /// (`loot-protokoll.csv`, "Datum;Uhrzeit;…") has the time of the first pickup that day,
    /// which is taken as the start. Returns whether `since` was completed.
    pub fn complete_since(&mut self, protocol: &str) -> bool {
        let Some(day) = self.since.clone().filter(|s| !s.contains(':')) else { return false };
        let time = protocol.lines().skip(1).find_map(|line| {
            let mut f = line.split(';');
            (f.next()?.trim() == day).then(|| f.next()).flatten().map(|t| t.trim().get(..5).unwrap_or(t.trim()).to_string())
        });
        match time.filter(|t| t.len() == 5 && t.as_bytes()[2] == b':') {
            Some(t) => {
                self.since = Some(format!("{} {}", day, t));
                true
            }
            None => false,
        }
    }

    /// The per-character totals, built from the per-map data the first time.
    fn totals_mut(&mut self) -> &mut BTreeMap<String, MapLoot> {
        if self.totals.is_none() {
            let mut t: BTreeMap<String, MapLoot> = BTreeMap::new();
            for (char, maps) in &self.chars {
                let e = t.entry(char.clone()).or_default();
                for m in maps.values() {
                    merge(e, m);
                }
            }
            self.totals = Some(t);
            if self.totals_since.is_none() {
                self.totals_since = self.since.clone();
            }
        }
        self.totals.get_or_insert_with(BTreeMap::new)
    }

    fn all(&mut self, char: &str, map: &str) -> [&mut MapLoot; 3] {
        let now = chrono::Local::now().format(SINCE_FORMAT).to_string();
        if self.since.is_none() {
            self.since = Some(now.clone());
        }
        self.totals_mut();
        if self.totals_since.is_none() {
            self.totals_since = Some(now);
        }
        let Self { maps, chars, totals, .. } = self;
        [
            maps.entry(map.to_string()).or_default(),
            chars.entry(char.to_string()).or_default().entry(map.to_string()).or_default(),
            totals.get_or_insert_with(BTreeMap::new).entry(char.to_string()).or_default(),
        ]
    }

    /// Sets the Zeny total of every character to 0, starting now. The per-map data stays.
    pub fn reset_totals(&mut self) {
        self.totals = Some(BTreeMap::new());
        self.totals_since = Some(chrono::Local::now().format(SINCE_FORMAT).to_string());
    }

    /// Gives maps their full names (`full`: the full name of a map's name, `None` to keep it),
    /// adding up what was logged under both. Returns whether anything changed.
    pub fn rename_maps(&mut self, full: impl Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        let mut fix = |m: &mut BTreeMap<String, MapLoot>| {
            let names: Vec<String> = m.keys().cloned().collect();
            for old in names {
                if let Some(new) = full(&old).filter(|n| *n != old) {
                    let from = m.remove(&old).unwrap_or_default();
                    merge(m.entry(new).or_default(), &from);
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

    /// Forgets everything logged, on every map and in the Zeny total ("Alle Daten löschen"):
    /// the recording starts anew now.
    pub fn reset_all(&mut self) {
        let now = chrono::Local::now().format(SINCE_FORMAT).to_string();
        self.maps.clear();
        self.chars.clear();
        self.totals = Some(BTreeMap::new());
        self.totals_since = Some(now.clone());
        self.since = Some(now);
    }

    /// Forgets everything logged on `map` (all characters). The Zeny total stays as it is.
    pub fn reset_map(&mut self, map: &str) {
        self.totals_mut();
        self.maps.remove(map);
        for m in self.chars.values_mut() {
            m.remove(map);
        }
        self.chars.retain(|_, m| !m.is_empty());
    }

    /// When the Zeny total started.
    pub fn totals_since(&self) -> Option<String> {
        if self.totals.is_some() { self.totals_since.clone() } else { self.since.clone() }
    }

    /// Adds `dt` seconds of hunting of `char` on `map`. Returns false when the gap is too long.
    pub fn add_time(&mut self, char: &str, map: &str, dt: f64) -> bool {
        if dt <= 0.0 || dt > MAX_GAP {
            return false;
        }
        for s in self.all(char, map) {
            s.secs += dt;
        }
        true
    }

    /// Adds a pickup worth `zeny` at the NPC.
    pub fn add_pickup(&mut self, char: &str, map: &str, item: &str, amount: u32, zeny: u64) {
        for s in self.all(char, map) {
            s.zeny += zeny;
            let e = s.items.entry(item.to_string()).or_default();
            e.0 += amount as u64;
            e.1 += zeny;
        }
    }

    /// Takes back a pickup that was counted wrongly.
    pub fn remove_pickup(&mut self, char: &str, map: &str, item: &str, amount: u32, zeny: u64) {
        let Self { maps, chars, totals, .. } = self;
        let maps = [maps.get_mut(map), chars.get_mut(char).and_then(|m| m.get_mut(map)), totals.as_mut().and_then(|t| t.get_mut(char))];
        for s in maps.into_iter().flatten() {
            s.zeny = s.zeny.saturating_sub(zeny);
            if let Some(e) = s.items.get_mut(item) {
                e.0 = e.0.saturating_sub(amount as u64);
                e.1 = e.1.saturating_sub(zeny);
                if e.0 == 0 {
                    s.items.remove(item);
                }
            }
        }
    }

    /// Value of everything the character picked up since the Zeny total started, on all maps.
    pub fn char_total(&self, char: &str, book: &PriceBook) -> Option<u64> {
        match &self.totals {
            Some(t) => t.get(char).map(|s| s.value(book)),
            None => self.chars.get(char).map(|m| m.values().map(|s| s.value(book)).sum()),
        }
    }

    /// Seconds of hunting behind the character's Zeny total.
    pub fn char_total_secs(&self, char: &str) -> f64 {
        match &self.totals {
            Some(t) => t.get(char).map_or(0.0, |s| s.secs),
            None => self.char_secs(char),
        }
    }

    /// The Zeny total of all characters together.
    pub fn all_total(&self, book: &PriceBook) -> u64 {
        match &self.totals {
            Some(t) => t.values().map(|s| s.value(book)).sum(),
            None => self.chars.keys().filter_map(|n| self.char_total(n, book)).sum(),
        }
    }

    /// Seconds of hunting logged for the character on all maps since the recording started.
    pub fn char_secs(&self, char: &str) -> f64 {
        self.chars.get(char).map_or(0.0, |m| m.values().map(|s| s.secs).sum())
    }

    /// The character's own rate on the map once it has enough data, else the map's total, with
    /// the hours of data behind it and whether they are the character's own.
    pub fn rate(&self, char: &str, map: &str, book: &PriceBook) -> Option<(f64, f64, bool)> {
        let own = self.chars.get(char).and_then(|m| m.get(map)).and_then(|s| Some((s.per_hour(book)?, s.secs / 3600.0, true)));
        own.or_else(|| self.maps.get(map).and_then(|s| Some((s.per_hour(book)?, s.secs / 3600.0, false))))
    }

    /// Characters with data of their own (per map or in the Zeny total).
    pub fn char_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.chars.keys().chain(self.totals.iter().flat_map(|t| t.keys())).cloned().collect();
        v.sort();
        v.dedup();
        v
    }

    /// Moves what was logged under `from` (a misread of the name) to `into`. The per-map totals
    /// of all characters stay as they are: the loot was real.
    pub fn merge_char(&mut self, from: &str, into: &str) {
        if let Some(maps) = self.chars.remove(from) {
            let target = self.chars.entry(into.to_string()).or_default();
            for (map, l) in maps {
                merge(target.entry(map).or_default(), &l);
            }
        }
        if let Some(t) = self.totals.as_mut() {
            if let Some(l) = t.remove(from) {
                merge(t.entry(into.to_string()).or_default(), &l);
            }
        }
    }

    /// Forgets the character's own data (the per-map totals stay).
    pub fn drop_char(&mut self, name: &str) {
        self.chars.remove(name);
        if let Some(t) = self.totals.as_mut() {
            t.remove(name);
        }
    }

    /// Every item found so far: amount and NPC value, all characters and maps together.
    pub fn items(&self) -> BTreeMap<String, (u64, u64)> {
        let mut all: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for m in self.maps.values() {
            for (item, (n, z)) in &m.items {
                let e = all.entry(item.clone()).or_default();
                e.0 += n;
                e.1 += z;
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_zeny_per_map() {
        let mut log = LootLog::default();
        for _ in 0..20 {
            assert!(log.add_time("Lisel_Hexe", "Nordfeld Cave 2F", 30.0));
        }
        assert!(!log.add_time("Lisel_Hexe", "Nordfeld Cave 2F", 900.0), "Pause zählt nicht");
        log.add_pickup("Lisel_Hexe", "Nordfeld Cave 2F", "Fly Wing", 4, 500);
        log.add_pickup("Lisel_Hexe", "Nordfeld Cave 2F", "Jellopy", 10, 30);
        let book = PriceBook::default();
        let (r, h, own) = log.rate("Lisel_Hexe", "Nordfeld Cave 2F", &book).unwrap();
        assert!((r - 530.0 / 600.0 * 3600.0).abs() < 1e-6);
        assert!((h - 600.0 / 3600.0).abs() < 1e-9);
        assert!(own);
        // Another character without own data there gets the map's total.
        assert_eq!(log.rate("Bandito", "Nordfeld Cave 2F", &book).map(|r| r.2), Some(false));
        assert_eq!(log.rate("Bandito", "Undersea Cave 1F", &book), None);
        assert_eq!(log.maps["Nordfeld Cave 2F"].items["Fly Wing"], (4, 500));
        log.add_pickup("Lisel_Hexe", "Undersea Cave 1F", "Fly Wing", 1, 125);
        assert_eq!(log.char_total("Lisel_Hexe", &book), Some(655), "alle Maps zusammen");
        assert_eq!(log.char_total("Bandito", &book), None);
        // An own price for Fly Wing: 5 pieces at 400 instead of 125.
        let mut own = PriceBook::default();
        own.custom.insert("Fly Wing".into(), 400);
        assert_eq!(log.char_total("Lisel_Hexe", &own), Some(5 * 400 + 30));
        assert_eq!(log.items()["Fly Wing"], (5, 625));
        assert!(log.since.is_some());
        // A wrongly counted pickup is taken back.
        log.remove_pickup("Lisel_Hexe", "Undersea Cave 1F", "Fly Wing", 1, 125);
        assert_eq!(log.char_total("Lisel_Hexe", &book), Some(530));
        assert!(!log.maps["Undersea Cave 1F"].items.contains_key("Fly Wing"));
        // Too little time: no rate yet.
        log.add_time("Sinx", "Payon Cave 1F", 60.0);
        assert_eq!(log.rate("Sinx", "Payon Cave 1F", &book), None);
    }

    #[test]
    fn total_resets_without_touching_the_maps() {
        let book = PriceBook::default();
        // A file of an earlier version: no totals yet, they start as the sum of the maps.
        let mut log = LootLog::default();
        log.add_time("Sinx", "Payon Cave 1F", 60.0);
        log.add_pickup("Sinx", "Payon Cave 1F", "Fly Wing", 1, 125);
        log.add_pickup("Sinx", "Payon Cave 2F", "Jellopy", 2, 6);
        let mut old: LootLog = serde_json::from_str(&serde_json::to_string(&LootLog { totals: None, totals_since: None, ..log.clone() }).unwrap()).unwrap();
        assert_eq!(old.totals, None);
        assert_eq!(old.char_total("Sinx", &book), Some(131));
        assert_eq!(old.totals_since(), old.since);
        old.add_pickup("Sinx", "Payon Cave 1F", "Fly Wing", 1, 125);
        assert_eq!(old.char_total("Sinx", &book), Some(256), "kept and continued");
        assert_eq!(old.totals_since(), old.since);
        // Set to 0: the total starts over, the maps keep everything.
        let maps = log.maps.clone();
        let chars = log.chars.clone();
        log.reset_totals();
        assert_eq!(log.char_total("Sinx", &book), None);
        assert_eq!(log.all_total(&book), 0);
        assert!(log.totals_since().is_some());
        assert_eq!(log.maps, maps);
        assert_eq!(log.chars, chars);
        assert_eq!(log.char_secs("Sinx"), 60.0, "known-character data stays");
        log.add_time("Sinx", "Payon Cave 1F", 30.0);
        log.add_pickup("Sinx", "Payon Cave 1F", "Fly Wing", 1, 125);
        assert_eq!(log.char_total("Sinx", &book), Some(125));
        assert_eq!(log.char_total_secs("Sinx"), 30.0);
        assert_eq!(log.maps["Payon Cave 1F"].items["Fly Wing"], (2, 250));
        log.remove_pickup("Sinx", "Payon Cave 1F", "Fly Wing", 1, 125);
        assert_eq!(log.char_total("Sinx", &book), Some(0));
        assert_eq!(log.maps["Payon Cave 1F"].zeny, 125);
    }

    #[test]
    fn one_map_resets_alone() {
        let book = PriceBook::default();
        let mut log = LootLog::default();
        for _ in 0..30 {
            log.add_time("Sinx", "Payon Cave 1F", 30.0);
            log.add_time("Bandito", "Payon Cave 1F", 30.0);
            log.add_time("Sinx", "Payon Forest", 30.0);
        }
        log.add_pickup("Sinx", "Payon Cave 1F", "Fly Wing", 1, 125);
        log.add_pickup("Bandito", "Payon Cave 1F", "Jellopy", 2, 6);
        log.add_pickup("Sinx", "Payon Forest", "Jellopy", 1, 3);
        // An older file without totals: they are kept from before the reset.
        log.totals = None;
        log.reset_map("Payon Cave 1F");
        assert!(!log.maps.contains_key("Payon Cave 1F"));
        assert_eq!(log.rate("Sinx", "Payon Cave 1F", &book), None);
        assert_eq!(log.rate("Bandito", "Payon Cave 1F", &book), None);
        assert!(!log.chars.contains_key("Bandito"), "no empty entries left");
        assert_eq!(log.maps["Payon Forest"].secs, 900.0, "other maps stay");
        assert_eq!(log.char_total("Sinx", &book), Some(128), "the Zeny total stays");
        assert_eq!(log.char_total("Bandito", &book), Some(6));
        assert_eq!(log.all_total(&book), 134);
    }

    #[test]
    fn since_has_day_and_time() {
        let mut log = LootLog::default();
        log.add_time("Sinx", "Payon Cave 1F", 30.0);
        let since = log.since.clone().unwrap();
        assert!(chrono::NaiveDateTime::parse_from_str(&since, SINCE_FORMAT).is_ok(), "{since}");
        // Nothing to complete on a new file.
        assert!(!log.complete_since("Datum;Uhrzeit\r\n11.10.2026;01:05:22;A;B;C;1;25\r\n"));
        // An older file with the day only takes the first pickup of that day.
        let mut old = LootLog { since: Some("11.10.2026".into()), ..Default::default() };
        let csv = "Datum;Uhrzeit;Charakter;Map;Item;Menge;NPC-Wert (Zeny)\r\n10.10.2026;23:59:01;A;M;I;1;5\r\n11.10.2026;01:05:22;Lisel_Hexe;Nordfeld Cave 2F;Iron Ore;1;25\r\n11.10.2026;01:05:23;X;M;I;1;25\r\n";
        assert!(old.complete_since(csv));
        assert_eq!(old.since.as_deref(), Some("11.10.2026 01:05"));
        assert!(!old.complete_since(csv), "only once");
        // No pickup that day: the day stays.
        let mut none = LootLog { since: Some("09.10.2026".into()), ..Default::default() };
        assert!(!none.complete_since(csv));
        assert_eq!(none.since.as_deref(), Some("09.10.2026"));
    }

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("grindwatch_lootlog_{}", std::process::id()));
        let path = dir.join("loot-maps.json");
        let mut log = LootLog::default();
        log.add_time("Sinx", "Payon Cave 1F", 60.0);
        log.add_pickup("Sinx", "Payon Cave 1F", "Fly Wing", 1, 125);
        log.save(&path).unwrap();
        assert_eq!(LootLog::load(&path), log);
        let _ = std::fs::remove_dir_all(dir);
    }
}
