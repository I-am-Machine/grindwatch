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

#[cfg(test)]
mod tests {
    use super::*;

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
