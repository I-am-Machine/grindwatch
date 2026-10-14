//! Loot value from the battle log: with item messages enabled the client writes
//! "You got Fly Wing (1)." for every pickup. Each item is valued at its NPC sell price, so the
//! sum is what the loot would bring at an NPC vendor (no Overcharge, no player market).
//!
//! The price list (`assets/npc_sell.tsv`, name and NPC sell price) is generated from the rAthena
//! renewal item database: sell price = the database's Sell value, else half the Buy value.

use regex::Regex;
use std::collections::HashMap;
use std::sync::OnceLock;

const TABLE: &str = include_str!("../assets/npc_sell.tsv");
/// Every item name of the Ragnarok Zero client (from its item info, one per line).
const GAME_ITEMS: &str = include_str!("../assets/roz_items.txt");
/// Similarity needed to map an OCR'd item name onto a known one.
const MIN_SIMILARITY: f64 = 0.9;

/// Lower-case letters and digits only, for matching OCR'd names.
fn key(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// `key` with the usual OCR look-alikes merged, for the fuzzy match.
fn loose(k: &str) -> String {
    k.chars()
        .map(|c| match c {
            '1' | 'i' | '|' => 'l',
            '0' => 'o',
            c => c,
        })
        .collect()
}

pub struct Prices {
    by_key: HashMap<String, (String, u32)>,
    cache: HashMap<String, Option<(String, u32)>>,
}

impl Prices {
    pub fn embedded() -> Self {
        let by_key = TABLE
            .lines()
            .filter_map(|l| {
                let (name, sell) = l.split_once('\t')?;
                Some((key(name), (name.to_string(), sell.trim().parse().ok()?)))
            })
            .collect();
        Self { by_key, cache: HashMap::new() }
    }

    /// The known item spelled `name` (case, spaces and signs aside) and its NPC sell price; no
    /// guessing, for names that come from other programs rather than from OCR.
    pub fn exact(&self, name: &str) -> Option<(String, u32)> {
        self.by_key.get(&key(name)).cloned()
    }

    /// The known item an OCR'd name refers to and its NPC sell price.
    pub fn lookup(&mut self, name: &str) -> Option<(String, u32)> {
        let k = key(name);
        if k.len() < 3 {
            return None;
        }
        if let Some(hit) = self.cache.get(&k) {
            return hit.clone();
        }
        let hit = self.by_key.get(&k).cloned().or_else(|| {
            let lk = loose(&k);
            self.by_key
                .iter()
                .filter(|(other, _)| other.len().abs_diff(k.len()) <= 2)
                .map(|(other, v)| (strsim::normalized_levenshtein(&lk, &loose(other)), v))
                .filter(|(s, _)| *s >= MIN_SIMILARITY)
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, v)| v.clone())
        });
        self.cache.insert(k, hit.clone());
        hit
    }

    /// An item of Ragnarok Zero an OCR'd name refers to: the NPC price table first, else the item
    /// names of the game client (`assets/roz_items.txt`), which also hold the game's own gear
    /// ("Hill Patrol Boots") the table lacks. Only the name; no price comes with it.
    pub fn game_item(&mut self, name: &str) -> Option<String> {
        if let Some((n, _)) = self.lookup(name) {
            return Some(n);
        }
        let k = key(name);
        if k.len() < 3 {
            return None;
        }
        if let Some(n) = game_names().get(&k) {
            return Some(n.to_string());
        }
        let lk = loose(&k);
        game_names()
            .iter()
            .filter(|(other, _)| other.len().abs_diff(k.len()) <= 2)
            .map(|(other, n)| (strsim::normalized_levenshtein(&lk, &loose(other)), n))
            .filter(|(s, _)| *s >= MIN_SIMILARITY)
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, n)| n.to_string())
    }

    /// The one item of the game whose name starts with `start` (a name a window cut short,
    /// "Gakkung B"); `None` when none or several do.
    pub fn game_item_starting(&mut self, start: &str) -> Option<String> {
        let k = key(start);
        if k.len() < 4 {
            return None;
        }
        let mut hits: Vec<&str> = game_names().iter().filter(|(other, _)| other.starts_with(&k)).map(|(_, n)| *n).collect();
        hits.extend(self.by_key.iter().filter(|(other, _)| other.starts_with(&k)).map(|(_, (n, _))| n.as_str()));
        hits.sort_by_key(|n| key(n));
        hits.dedup_by_key(|n| key(n));
        match hits.as_slice() {
            [one] => Some(one.to_string()),
            _ => None,
        }
    }

    /// Whether an OCR'd name is rather an item of the game named "<Someone>'s <item>" (its
    /// apostrophe and space lost or misread) than a crafted piece of `item` ("GuardsBoots" is
    /// Guard's Boots, "Subiugation TearnsRing" Subjugation Team's Ring, not Boots and Ring).
    pub fn possessive_item_like(&self, name: &str, item: &str) -> bool {
        let (k, tail) = (loose(&key(name)), key(item));
        let close = |other: &str| {
            other.len() > tail.len() + 1 && other.ends_with(&tail) && other.as_bytes()[other.len() - tail.len() - 1] == b's' && strsim::normalized_levenshtein(&k, &loose(other)) >= 0.75
        };
        game_names().keys().any(|o| close(o)) || self.by_key.keys().any(|o| close(o))
    }

    /// `exact` for any item of the game: the table, else the client's item names.
    pub fn exact_game_item(&self, name: &str) -> Option<String> {
        self.exact(name).map(|(n, _)| n).or_else(|| game_names().get(&key(name)).map(|n| n.to_string()))
    }
}

/// The item names of the game client, by `key`.
fn game_names() -> &'static HashMap<String, &'static str> {
    static NAMES: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    NAMES.get_or_init(|| GAME_ITEMS.lines().map(str::trim).filter(|n| key(n).len() >= 3).map(|n| (key(n), n)).collect())
}

fn pickup_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)^\W*y\s*o\s*u\s*g\s*o\s*t\s+(.+?)\s*[(\[{]\s*([0-9OoIl]{1,5})\s*[)\]}]\s*[.,:;]?\s*$").unwrap())
}

/// Parses "You got Fly Wing (1)." into the item name and amount.
pub fn parse_pickup(line: &str) -> Option<(String, u32)> {
    let c = pickup_re().captures(line.trim())?;
    let n: String = c[2].chars().map(|ch| match ch {
        'O' | 'o' => '0',
        'I' | 'l' => '1',
        d => d,
    }).collect();
    let name = c[1].trim().to_string();
    (!name.is_empty()).then_some((name, n.parse().ok()?)).filter(|(_, n)| *n > 0)
}

/// Combines the OCR readings of one chat line into a pickup, if most readings agree.
pub fn vote_pickup(readings: &[String]) -> Option<(String, u32)> {
    let parsed: Vec<(String, u32)> = readings.iter().filter_map(|r| parse_pickup(r)).collect();
    if parsed.len() * 2 <= readings.len() {
        return None;
    }
    let mut counts: HashMap<(String, u32), usize> = HashMap::new();
    for p in &parsed {
        *counts.entry((key(&p.0), p.1)).or_default() += 1;
    }
    let ((k, n), _) = counts.into_iter().max_by_key(|(_, c)| *c)?;
    parsed.into_iter().find(|p| key(&p.0) == k && p.1 == n)
}

/// Hunting this long (seconds of weight reads) with the weight never rising and no item message,
/// and this many monsters killed around the character meanwhile, before it counts as not
/// looting. Most monsters drop something every few kills; the kills keep a character that loots
/// a rarely dropping monster from being called a non-looter.
pub const NO_LOOT_SECS: f64 = 600.0;
pub const NO_LOOT_KILLS: u64 = 100;
/// Weight reads further apart than this (inventory closed, window minimized) may hide a pickup:
/// the span starts over. A last read older than this, or a last kill older than
/// `NO_LOOT_IDLE`, says nothing about now.
pub const NO_LOOT_GAP: f64 = 120.0;
pub const NO_LOOT_IDLE: f64 = 180.0;
/// The lightest potion weighs about this much per piece (for potions whose weight is not known).
pub const MIN_POT_WEIGHT: f64 = 1.0;
/// Potions drunk take weight off: when the weight fell by less than this share of what they
/// took (with `POT_SLACK` for rounding), something came in to make up for it.
const POT_SHARE: f64 = 0.5;
const POT_SLACK: f64 = 3.0;

/// Whether a hunting character picks anything up at all. Some farm with the autohunt's item
/// pickup switched off: their weight never rises, so their inventory never gets full.
///
/// The weight only ever rises when an item comes in (the autopot's potions only take weight
/// off), so the evidence is a quiet span: it starts with a weight read while hunting and lasts
/// as long as no read is higher than the one before and no item message ("You got …") comes.
/// A rise, a pickup or a gap in the reads starts it over; anything but hunting ends it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LootWatch {
    /// The quiet span: when it began and the weight then.
    since: Option<(f64, u32)>,
    /// The last weight read.
    last: Option<(f64, u32)>,
    /// Monsters killed around the character within the span, and when the last one died.
    kills: u64,
    last_kill: Option<f64>,
}

impl LootWatch {
    /// Not hunting (autohunt off, another character, out of the game): nothing is claimed, and
    /// the evidence starts over.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// A weight read while hunting.
    pub fn weight(&mut self, now: f64, cur: u32) {
        let quiet = self.since.is_some() && self.last.is_some_and(|(t, w)| cur <= w && now - t <= NO_LOOT_GAP);
        if !quiet {
            self.since = Some((now, cur));
            self.kills = 0;
        }
        self.last = Some((now, cur));
    }

    /// An item picked up while farming (a "You got …" line).
    pub fn pickup(&mut self, now: f64) {
        self.since = self.last.map(|(_, w)| (now, w));
        self.kills = 0;
    }

    /// Monsters killed around it (its own, or its party's EXP messages).
    pub fn kills(&mut self, now: f64, n: u64) {
        if n > 0 && self.since.is_some() {
            self.kills += n;
            self.last_kill = Some(now);
        }
    }

    /// Whether it picks nothing up: the quiet span covers `NO_LOOT_SECS` of weight reads and
    /// `NO_LOOT_KILLS` kills, it still hunts, and the weight fell at least about as much as the
    /// potions it drank explain (`pots_per_h`: the weight they take off per hour, 0 when not
    /// known). Potions drunk while the weight stays put mean loot made up for them.
    pub fn not_looting(&self, now: f64, pots_per_h: f64) -> bool {
        let (Some((t0, w0)), Some((t1, w1))) = (self.since, self.last) else { return false };
        let hunting = self.last_kill.is_some_and(|t| now - t <= NO_LOOT_IDLE);
        if !hunting || now - t1 > NO_LOOT_GAP || t1 - t0 < NO_LOOT_SECS || self.kills < NO_LOOT_KILLS {
            return false;
        }
        let fell = w0 as f64 - w1 as f64;
        fell + POT_SLACK >= pots_per_h.max(0.0) * (t1 - t0) / 3600.0 * POT_SHARE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `secs` of autohunt from `start`: a weight read every 8 s (`weight(t)`), a kill every
    /// `kill_every` seconds (0: none), a pickup message at the times `pickups`.
    fn hunt(w: &mut LootWatch, start: f64, secs: f64, kill_every: f64, weight: impl Fn(f64) -> u32, pickups: &[f64]) {
        let mut t = start;
        let mut next_kill = start + kill_every;
        while t <= start + secs {
            w.weight(t, weight(t));
            while kill_every > 0.0 && next_kill <= t {
                w.kills(next_kill, 1);
                next_kill += kill_every;
            }
            for p in pickups.iter().filter(|p| **p > t - 8.0 && **p <= t) {
                w.pickup(*p);
            }
            t += 8.0;
        }
    }

    #[test]
    fn a_character_without_pickups_is_found() {
        // Weight flat at 1500, a kill every 5 s: after 10 minutes (and 100 kills) it is clear.
        let mut w = LootWatch::default();
        hunt(&mut w, 0.0, 560.0, 5.0, |_| 1500, &[]);
        assert!(!w.not_looting(560.0, 0.0), "noch keine 10 Minuten");
        hunt(&mut w, 568.0, 40.0, 5.0, |_| 1500, &[]);
        assert!(w.not_looting(608.0, 0.0));
        // Its potions take weight off (7 every minute, 420 per hour): the weight falls as much
        // as they explain, so it still loots nothing.
        let mut p = LootWatch::default();
        hunt(&mut p, 0.0, 900.0, 5.0, |t| 2000 - (t / 60.0) as u32 * 7, &[]);
        assert!(p.not_looting(900.0, 420.0));
    }

    #[test]
    fn looting_characters_are_never_called_non_looters() {
        // Right after the start, while it is measured.
        let mut w = LootWatch::default();
        hunt(&mut w, 0.0, 300.0, 3.0, |_| 1500, &[]);
        assert!(!w.not_looting(300.0, 0.0));
        // A rarely dropping monster: one item (+1) every 80 kills, a kill every 6 s. Every pickup
        // starts the span over, so 10 minutes with 100 kills never come together.
        let mut r = LootWatch::default();
        hunt(&mut r, 0.0, 4.0 * 3600.0, 6.0, |t| 1500 + (t / 480.0) as u32, &[]);
        assert!(!r.not_looting(4.0 * 3600.0, 0.0));
        // The same with the item messages switched on, and a stack of 0.1-weight items that do
        // not show in the weight: the "You got" lines alone keep it a looter.
        let mut m = LootWatch::default();
        let lines: Vec<f64> = (1..30).map(|k| k as f64 * 480.0).collect();
        hunt(&mut m, 0.0, 4.0 * 3600.0, 6.0, |_| 1500, &lines);
        assert!(!m.not_looting(4.0 * 3600.0, 0.0));
        // Heavy potion use: the weight falls all the time (-1 per read), loot comes in now and
        // then (+3 between two reads): a looter.
        let mut h = LootWatch::default();
        let heavy = |t: f64| 3000 - (t / 8.0) as u32 + 4 * (t / 240.0) as u32;
        hunt(&mut h, 0.0, 3600.0, 5.0, heavy, &[]);
        assert!(!h.not_looting(3600.0, 450.0));
        // Loot hidden by potions between two reads (never a rise): the weight falls by far less
        // than the potions it drinks (900 per hour) take off.
        let mut q = LootWatch::default();
        hunt(&mut q, 0.0, 1800.0, 5.0, |t| 3000 - (t / 60.0) as u32, &[]);
        assert!(!q.not_looting(1800.0, 900.0));
        // Not hunting: no kills, or none lately (a hanging client keeps its weight).
        let mut n = LootWatch::default();
        hunt(&mut n, 0.0, 1800.0, 0.0, |_| 1500, &[]);
        assert!(!n.not_looting(1800.0, 0.0));
        let mut s = LootWatch::default();
        hunt(&mut s, 0.0, 900.0, 5.0, |_| 1500, &[]);
        hunt(&mut s, 908.0, 300.0, 0.0, |_| 1500, &[]);
        assert!(!s.not_looting(1208.0, 0.0), "seit 5 Minuten kein Kill");
    }

    #[test]
    fn unknown_weight_keeps_quiet_and_looting_again_clears_at_once() {
        // The inventory closed for 5 minutes in between: the reads before say nothing.
        let mut w = LootWatch::default();
        hunt(&mut w, 0.0, 400.0, 5.0, |_| 1500, &[]);
        hunt(&mut w, 700.0, 400.0, 5.0, |_| 1500, &[]);
        assert!(!w.not_looting(1100.0, 0.0));
        // No weight read lately: nothing is claimed.
        let mut v = LootWatch::default();
        hunt(&mut v, 0.0, 900.0, 5.0, |_| 1500, &[]);
        assert!(v.not_looting(900.0, 0.0));
        v.kills(1000.0, 1);
        assert!(!v.not_looting(1030.0, 0.0), "letztes Gewicht vor über 2 Minuten");
        // Looting switched on: the first rise ends it.
        let mut l = LootWatch::default();
        hunt(&mut l, 0.0, 900.0, 5.0, |_| 1500, &[]);
        assert!(l.not_looting(900.0, 0.0));
        l.weight(908.0, 1501);
        assert!(!l.not_looting(908.0, 0.0));
        // So does an item message, and autohunt going off.
        let mut m = LootWatch::default();
        hunt(&mut m, 0.0, 900.0, 5.0, |_| 1500, &[]);
        m.pickup(905.0);
        assert!(!m.not_looting(905.0, 0.0));
        let mut o = LootWatch::default();
        hunt(&mut o, 0.0, 900.0, 5.0, |_| 1500, &[]);
        o.reset();
        assert!(!o.not_looting(900.0, 0.0));
    }

    #[test]
    fn pickup_lines() {
        assert_eq!(parse_pickup("You got Fly Wing (1)."), Some(("Fly Wing".into(), 1)));
        assert_eq!(parse_pickup("You got Monster's Feed (1)."), Some(("Monster's Feed".into(), 1)));
        assert_eq!(parse_pickup("You got Jellopy (12)"), Some(("Jellopy".into(), 12)));
        assert_eq!(parse_pickup("Yougot Elunium (l)."), Some(("Elunium".into(), 1)));
        assert_eq!(parse_pickup("577' EXP received"), None);
        assert_eq!(parse_pickup("Guildsman Mixologist has connected."), None);
    }

    #[test]
    fn prices_with_ocr_slips() {
        let mut p = Prices::embedded();
        assert_eq!(p.lookup("Fly Wing"), Some(("Fly Wing".into(), 125)));
        assert_eq!(p.lookup("Monster's Feed"), Some(("Monster's Feed".into(), 30)));
        assert_eq!(p.lookup("Monsters Feed"), Some(("Monster's Feed".into(), 30)));
        assert_eq!(p.lookup("Jel1opy").map(|x| x.0), Some("Jellopy".into()));
        assert_eq!(p.lookup("Qwxzy Bananarama"), None);
    }

    #[test]
    fn readings_must_agree() {
        let r = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(vote_pickup(&r(&["You got Fly Wing (1).", "You got Fly Wlng (1).", "You got Fly Wing (1)."])), Some(("Fly Wing".into(), 1)));
        assert_eq!(vote_pickup(&r(&["You got Fly Wing (1).", "577' EXP received", "577' EXP received"])), None);
    }
}
