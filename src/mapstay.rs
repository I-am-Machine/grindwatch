//! What a character got on the map it farms now: its kills and its loot since it came there, the
//! "Gesamt" line of its row in the overview. A short visit to another map (storage, a death,
//! buying potions) leaves the stay as it is, and what happens there does not count. Once the
//! character has been away from the map for `AWAY_SECS`, a longer map change, the stay starts
//! over on the map it is on then, with what it got there since it arrived. Kept across restarts
//! of the tracker (`map-gesamt.json`, one stay per character).

use crate::lootlog::MapLoot;
use crate::pricebook::PriceBook;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Away from the map this long: a longer map change, the stay starts over.
pub const AWAY_SECS: f64 = 600.0;

/// A character's stay on one map.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Stay {
    pub map: String,
    /// When it came to the map (Unix seconds).
    pub since: i64,
    /// Its own kills there, and the seconds they were counted in.
    pub kills: u64,
    pub kill_secs: f64,
    /// What it picked up there, with the seconds of hunting (as in `lootlog`).
    pub loot: MapLoot,
    /// Its own damage there, the seconds of fighting it was dealt in and its hits, as the damage
    /// per second counts them (`dps::Fought`). Missing in files from before 1.3.318.
    #[serde(default)]
    pub dmg: u64,
    #[serde(default)]
    pub dmg_secs: f64,
    #[serde(default)]
    pub dmg_hits: u64,
}

impl Stay {
    fn new(map: &str, since: i64) -> Self {
        Stay { map: map.to_string(), since, ..Default::default() }
    }

    /// Nothing counted yet: no kill, no pickup, no damage.
    fn is_empty(&self) -> bool {
        self.kills == 0 && self.loot.items.is_empty() && self.dmg_hits == 0
    }

    /// Damage per second over the stay, once there is enough fighting in it (`dps::rate_of`).
    pub fn dps(&self) -> Option<f64> {
        crate::dps::rate_of(self.dmg_secs, self.dmg, self.dmg_hits)
    }

    /// Value of the loot, at the player's own prices where set.
    pub fn zeny(&self, book: &PriceBook) -> u64 {
        self.loot.value(book)
    }
}

/// A visit away from the stay's map: when the character left it (engine seconds), and what it got
/// on the map it is on now.
#[derive(Clone, Debug, PartialEq)]
struct Away {
    left: f64,
    here: Stay,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Stays {
    chars: BTreeMap<String, Stay>,
    /// Not kept: after a restart a visit elsewhere starts anew.
    #[serde(skip)]
    away: BTreeMap<String, Away>,
    #[serde(skip)]
    pub dirty: bool,
}

impl Stays {
    pub fn load(path: &Path) -> Self {
        crate::config::load_json_or_keep(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::config::save_json(path, self)
    }

    /// The character is on `map` (engine seconds `now`, Unix seconds `unix`; `same`: whether two
    /// names are one map). Its first map starts its stay. Back on the stay's map, the visit
    /// elsewhere is forgotten. Away from it for `AWAY_SECS`, the stay starts over on the map it
    /// is on, with what it got there; a stay with nothing in it gives way at once.
    pub fn visit(&mut self, char: &str, map: &str, now: f64, unix: i64, same: impl Fn(&str, &str) -> bool) {
        let Some(stay) = self.chars.get_mut(char) else {
            self.chars.insert(char.to_string(), Stay::new(map, unix));
            self.dirty = true;
            return;
        };
        if same(&stay.map, map) {
            self.away.remove(char);
            return;
        }
        // Its field told ("Prontera Field" → "Prontera Field (prt_fild08)"): the same stay.
        if crate::mapnames::refines(&stay.map, map) {
            stay.map = map.to_string();
            self.away.remove(char);
            self.dirty = true;
            return;
        }
        if stay.is_empty() {
            *stay = Stay::new(map, unix);
            self.away.remove(char);
            self.dirty = true;
            return;
        }
        let away = self.away.entry(char.to_string()).or_insert_with(|| Away { left: now, here: Stay::new(map, unix) });
        if crate::mapnames::refines(&away.here.map, map) {
            away.here.map = map.to_string();
        } else if !same(&away.here.map, map) {
            away.here = Stay::new(map, unix);
        }
        if now - away.left >= AWAY_SECS {
            if let Some(a) = self.away.remove(char) {
                *stay = a.here;
                self.dirty = true;
            }
        }
    }

    /// Where what the character does now goes: its stay, or the visit elsewhere.
    fn current(&mut self, char: &str) -> Option<(&mut Stay, bool)> {
        match self.away.get_mut(char) {
            Some(a) => Some((&mut a.here, false)),
            None => self.chars.get_mut(char).map(|s| (s, true)),
        }
    }

    /// Own kills of the character, counted in `secs` seconds.
    pub fn add_kills(&mut self, char: &str, kills: u64, secs: f64) {
        if kills == 0 && secs <= 0.0 {
            return;
        }
        let Some((s, kept)) = self.current(char) else { return };
        s.kills += kills;
        s.kill_secs += secs.max(0.0);
        self.dirty |= kept;
    }

    /// Own damage of the character: what one read of its battle log added to its damage per
    /// second (`dps::Fought`).
    pub fn add_damage(&mut self, char: &str, f: crate::dps::Fought) {
        if f.hits == 0 {
            return;
        }
        let Some((s, kept)) = self.current(char) else { return };
        s.dmg += f.damage;
        s.dmg_secs += f.secs.max(0.0);
        s.dmg_hits += f.hits as u64;
        self.dirty |= kept;
    }

    /// Seconds of hunting with the item messages read.
    pub fn add_time(&mut self, char: &str, dt: f64) {
        if dt <= 0.0 || dt > crate::lootlog::MAX_GAP {
            return;
        }
        let Some((s, kept)) = self.current(char) else { return };
        s.loot.secs += dt;
        self.dirty |= kept;
    }

    /// A pickup worth `zeny` at the NPC.
    pub fn add_pickup(&mut self, char: &str, item: &str, amount: u32, zeny: u64) {
        let Some((s, kept)) = self.current(char) else { return };
        s.loot.zeny += zeny;
        let e = s.loot.items.entry(item.to_string()).or_default();
        e.0 += amount as u64;
        e.1 += zeny;
        self.dirty |= kept;
    }

    /// The character's stay, and how long it has been away from that map (seconds) while it
    /// visits another one.
    pub fn get(&self, char: &str, now: f64) -> Option<(&Stay, Option<f64>)> {
        let s = self.chars.get(char)?;
        Some((s, self.away.get(char).map(|a| (now - a.left).max(0.0))))
    }

    /// Forgets every stay ("Alle Daten löschen").
    pub fn reset_all(&mut self) {
        self.chars.clear();
        self.away.clear();
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &str, b: &str) -> bool {
        a == b
    }

    /// `secs` seconds of hunting on `map` from `t` on, one kill and one Jellopy (3 z) every 10 s,
    /// and 4 seconds of fighting with 5 hits of 1.000 in them.
    fn hunt(s: &mut Stays, map: &str, t: &mut f64, secs: f64) {
        let end = *t + secs;
        while *t < end {
            *t += 10.0;
            s.visit("Sinx", map, *t, 1_760_000_000 + *t as i64, same);
            s.add_kills("Sinx", 1, 10.0);
            s.add_time("Sinx", 10.0);
            s.add_pickup("Sinx", "Jellopy", 1, 3);
            s.add_damage("Sinx", crate::dps::Fought { secs: 4.0, damage: 5_000, hits: 5 });
        }
    }

    /// `secs` seconds on `map` without a kill or a pickup (a town).
    fn stand(s: &mut Stays, map: &str, t: &mut f64, secs: f64) {
        let end = *t + secs;
        while *t < end {
            *t += 10.0;
            s.visit("Sinx", map, *t, 1_760_000_000 + *t as i64, same);
        }
    }

    fn kills(s: &Stays, t: f64) -> (String, u64, Option<f64>) {
        let (stay, away) = s.get("Sinx", t).unwrap();
        (stay.map.clone(), stay.kills, away)
    }

    #[test]
    fn a_storage_run_keeps_the_totals_of_the_map() {
        let (mut s, mut t) = (Stays::default(), 0.0);
        hunt(&mut s, "Payon Cave 1F", &mut t, 600.0);
        assert_eq!(kills(&s, t), ("Payon Cave 1F".into(), 60, None));
        // Five minutes in town: the totals stay those of the cave, the town is the visit.
        stand(&mut s, "Payon", &mut t, 300.0);
        let (map, n, away) = kills(&s, t);
        assert_eq!((map.as_str(), n), ("Payon Cave 1F", 60));
        assert!(away.is_some_and(|a| (a - 290.0).abs() < 1e-9), "{away:?}");
        // Back in the cave: they go on.
        hunt(&mut s, "Payon Cave 1F", &mut t, 100.0);
        assert_eq!(kills(&s, t), ("Payon Cave 1F".into(), 70, None));
        let (stay, _) = s.get("Sinx", t).unwrap();
        assert_eq!(stay.zeny(&PriceBook::default()), 70 * 3);
        assert_eq!(stay.loot.secs, 700.0);
        assert_eq!(stay.kill_secs, 700.0);
        assert_eq!(stay.since, 1_760_000_010);
        // The damage goes on the same way: 70 times 4 s with 5.000.
        assert_eq!((stay.dmg, stay.dmg_secs, stay.dmg_hits), (70 * 5_000, 280.0, 350));
        assert_eq!(stay.dps(), Some(1_250.0));
    }

    #[test]
    fn a_longer_map_change_starts_over_with_what_was_got_there() {
        let (mut s, mut t) = (Stays::default(), 0.0);
        hunt(&mut s, "Payon Cave 1F", &mut t, 600.0);
        // Another farm map: for ten minutes the cave's totals show, then the new map's, counted
        // from the arrival.
        let arrived = t + 10.0;
        hunt(&mut s, "Payon Cave 2F", &mut t, 600.0);
        assert_eq!(kills(&s, t), ("Payon Cave 1F".into(), 60, Some(590.0)));
        hunt(&mut s, "Payon Cave 2F", &mut t, 10.0);
        let (stay, away) = s.get("Sinx", t).unwrap();
        assert_eq!((stay.map.as_str(), stay.kills, away), ("Payon Cave 2F", 61, None));
        assert_eq!(stay.since, 1_760_000_000 + arrived as i64);
        assert_eq!(stay.zeny(&PriceBook::default()), 61 * 3);
        // Back to the first map later: that is a change again.
        hunt(&mut s, "Payon Cave 1F", &mut t, 610.0);
        assert_eq!(kills(&s, t), ("Payon Cave 1F".into(), 61, None));
    }

    #[test]
    fn time_away_counts_across_maps() {
        let (mut s, mut t) = (Stays::default(), 0.0);
        hunt(&mut s, "Payon Cave 1F", &mut t, 300.0);
        // Eight minutes in town, then to another farm map: the change counts from leaving the
        // cave, what was got on the new map from arriving there.
        stand(&mut s, "Payon", &mut t, 480.0);
        hunt(&mut s, "Payon Forest", &mut t, 120.0);
        assert_eq!(kills(&s, t), ("Payon Cave 1F".into(), 30, Some(590.0)));
        hunt(&mut s, "Payon Forest", &mut t, 10.0);
        assert_eq!(kills(&s, t), ("Payon Forest".into(), 13, None));
    }

    #[test]
    fn a_visit_elsewhere_does_not_count_for_the_map() {
        let (mut s, mut t) = (Stays::default(), 0.0);
        hunt(&mut s, "Payon Cave 1F", &mut t, 300.0);
        // Three minutes on another map with kills, then back: those kills belong to neither.
        hunt(&mut s, "Payon Cave 2F", &mut t, 180.0);
        hunt(&mut s, "Payon Cave 1F", &mut t, 10.0);
        assert_eq!(kills(&s, t), ("Payon Cave 1F".into(), 31, None));
        assert_eq!(s.get("Sinx", t).unwrap().0.dmg_hits, 31 * 5);
    }

    /// A stay of a tracker before 1.3.318 has no damage: it loads with none.
    #[test]
    fn a_stay_from_before_the_damage_loads() {
        let old = r#"{"chars": {"Sinx": {"map": "Payon Cave 1F", "since": 1760000010, "kills": 60, "kill_secs": 600.0, "loot": {"items": {}, "zeny": 0, "secs": 600.0}}}}"#;
        let s: Stays = serde_json::from_str(old).unwrap();
        let (stay, _) = s.get("Sinx", 0.0).unwrap();
        assert_eq!((stay.kills, stay.dmg, stay.dmg_hits, stay.dps()), (60, 0, 0, None));
    }

    #[test]
    fn the_field_told_later_keeps_the_stay() {
        let (mut s, mut t) = (Stays::default(), 0.0);
        hunt(&mut s, "Prontera Field", &mut t, 300.0);
        // The minimap tells which field: the totals go on under the exact name.
        hunt(&mut s, "Prontera Field (prt_fild08)", &mut t, 100.0);
        assert_eq!(kills(&s, t), ("Prontera Field (prt_fild08)".into(), 40, None));
        // Another field of the name is another map.
        hunt(&mut s, "Prontera Field (prt_fild07)", &mut t, 100.0);
        assert_eq!(kills(&s, t), ("Prontera Field (prt_fild08)".into(), 40, Some(90.0)));
    }

    #[test]
    fn an_empty_stay_gives_way_at_once() {
        let (mut s, mut t) = (Stays::default(), 0.0);
        // The tracker starts while the character stands in town, then it goes hunting.
        stand(&mut s, "Payon", &mut t, 60.0);
        hunt(&mut s, "Payon Cave 1F", &mut t, 30.0);
        assert_eq!(kills(&s, t), ("Payon Cave 1F".into(), 3, None));
    }

    #[test]
    fn nothing_counts_before_the_first_map() {
        let mut s = Stays::default();
        s.add_kills("Sinx", 5, 10.0);
        s.add_pickup("Sinx", "Jellopy", 1, 3);
        assert!(s.get("Sinx", 0.0).is_none());
        assert!(!s.dirty);
    }

    #[test]
    fn survives_a_restart_without_the_visit() {
        let dir = std::env::temp_dir().join(format!("grindwatch_mapstay_{}", std::process::id()));
        let path = dir.join("map-gesamt.json");
        let (mut s, mut t) = (Stays::default(), 0.0);
        hunt(&mut s, "Payon Cave 1F", &mut t, 100.0);
        stand(&mut s, "Payon", &mut t, 60.0);
        assert!(s.dirty);
        s.save(&path).unwrap();
        let back = Stays::load(&path);
        assert_eq!(back.chars, s.chars);
        assert!(back.away.is_empty() && !back.dirty);
        assert_eq!(back.get("Sinx", 0.0).map(|(st, away)| (st.kills, away)), Some((10, None)));
        let _ = std::fs::remove_dir_all(dir);
        s.reset_all();
        assert!(s.get("Sinx", t).is_none());
    }
}
