//! The names of the game's maps, as the client shows them (`assets/roz_maps.tsv`, written by
//! `tools/map_names.py` from the client's mapInfo tables), and the name a read stands for.
//!
//! The name field under the minimap shows about 16 characters ("Prontera Market S" for Prontera
//! Market Street, "Northern Cave Lu"), and OCR slips now and then ("Wrontera Market"). `canonical`
//! takes such a read to the map's full name, and only when exactly one map fits: a price or a
//! hunt must never land on a wrong map.

use std::collections::HashMap;
use std::sync::OnceLock;

const TABLE: &str = include_str!("../assets/roz_maps.tsv");

/// A name read shorter than this is no basis for completing it.
const MIN_PREFIX: usize = 6;

struct Maps {
    /// Every name once, with its key (`key`) and its kind (village, field, dungeon, ...).
    names: Vec<(String, &'static str, &'static str)>,
    by_key: HashMap<String, usize>,
}

fn maps() -> &'static Maps {
    static M: OnceLock<Maps> = OnceLock::new();
    M.get_or_init(|| {
        let mut m = Maps { names: Vec::new(), by_key: HashMap::new() };
        for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
            let mut f = line.split('\t');
            let (Some(_code), Some(name)) = (f.next(), f.next()) else { continue };
            let kind = f.next().unwrap_or("").trim();
            let k = key(name);
            match m.by_key.get(&k) {
                // The same name for several codes (instances, variants): one entry, a known kind.
                Some(&i) => {
                    if m.names[i].2.is_empty() {
                        m.names[i].2 = kind;
                    }
                }
                None if !k.is_empty() => {
                    m.by_key.insert(k.clone(), m.names.len());
                    m.names.push((k, name.trim(), kind));
                }
                None => {}
            }
        }
        m
    })
}

/// Every map code of the client with the name it shows: ("moc_fild13", "Sograt Desert"), the
/// channel copies ("moc_f13_a") among them.
pub fn codes() -> impl Iterator<Item = (&'static str, &'static str)> {
    TABLE
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            Some((f.next()?.trim(), f.next()?.trim()))
        })
        .filter(|(c, n)| !c.is_empty() && !n.is_empty())
}

/// Lower case, letters and digits, single spaces: "Morroc, the Desert City" → "morroc the desert city".
fn key(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Edit distance a read of `len` characters may be from a name (OCR slips): one per six
/// characters, at most two.
fn slips(len: usize) -> usize {
    (len / 6).min(2)
}

/// The full name of the map `read` stands for: the same name (case and signs aside), else the
/// one name it is the start of (cut off by the field), else the one name whose start it is with
/// an OCR slip or two. `None` when nothing fits or several maps would.
pub fn canonical(read: &str) -> Option<String> {
    let m = maps();
    let r = key(read.trim_end_matches(['.', '…', ' ']));
    if r.is_empty() {
        return None;
    }
    if let Some(&i) = m.by_key.get(&r) {
        return Some(m.names[i].1.to_string());
    }
    if r.chars().count() < MIN_PREFIX {
        return None;
    }
    let only = |hits: Vec<usize>| -> Option<String> {
        match hits.as_slice() {
            [i] => Some(m.names[*i].1.to_string()),
            _ => None,
        }
    };
    // Cut off: the names it starts.
    let starts: Vec<usize> = (0..m.names.len()).filter(|&i| m.names[i].0.starts_with(&r)).collect();
    if !starts.is_empty() {
        return only(starts);
    }
    // Misread: the names whose start (as long as the read) is a slip or two away; only the
    // closest count, and only when one map is closest.
    let len = r.chars().count();
    let allowed = slips(len);
    if allowed == 0 {
        return None;
    }
    let mut best: Vec<(usize, usize)> = Vec::new();
    for (i, (k, _, _)) in m.names.iter().enumerate() {
        let head: String = k.chars().take(len).collect();
        // A whole name shorter than the read compares as a whole.
        let d = strsim::levenshtein(&r, &head);
        if d <= allowed {
            best.push((d, i));
        }
    }
    let min = best.iter().map(|b| b.0).min()?;
    only(best.into_iter().filter(|b| b.0 == min).map(|b| b.1).collect())
}

/// The kind of a map by its full name: "village", "field", "dungeon", "siege", "noname" or ""
/// (unknown, or not said in the client).
pub fn kind(name: &str) -> &'static str {
    maps().by_key.get(&key(name)).map_or("", |&i| maps().names[i].2)
}

/// Whether the map is a town (Prontera, Prontera Market Street, Morroc, ...).
pub fn is_town(name: &str) -> bool {
    kind(name) == "village"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_to_full_names() {
        // As the field under the minimap shows them, cut to about 16 characters.
        assert_eq!(canonical("Prontera Market S").as_deref(), Some("Prontera Market Street"));
        assert_eq!(canonical("Northern Cave Lu").as_deref(), Some("Northern Cave Luanda"));
        assert_eq!(canonical("Morroc the Deser").as_deref(), Some("Morroc, the Desert City"));
        assert_eq!(canonical("prontera market s...").as_deref(), Some("Prontera Market Street"));
        // OCR slips.
        assert_eq!(canonical("Wrontera Market").as_deref(), Some("Prontera Market Street"));
        assert_eq!(canonical("wrontera market").as_deref(), Some("Prontera Market Street"));
        assert_eq!(canonical("Nordfeld Cave 2F").as_deref(), Some("Nordfeld Cave 2F"));
        assert_eq!(canonical("Sograt Desert").as_deref(), Some("Sograt Desert"));
        assert_eq!(canonical("SOGRAT  desert").as_deref(), Some("Sograt Desert"));
        // A whole name stays itself, though longer ones start with it.
        assert_eq!(canonical("Prontera").as_deref(), Some("Prontera"));
        // Several maps fit, or none: no guess.
        assert_eq!(canonical("Nordfeld Cave"), None, "1F or 2F");
        assert_eq!(canonical("Pront"), None, "too short to complete");
        assert_eq!(canonical("Zzzzzzzzzzzz"), None);
        assert_eq!(canonical(""), None);
    }

    #[test]
    fn towns_and_fields() {
        assert!(is_town("Prontera Market Street") && is_town("Prontera"));
        assert!(!is_town("Sograt Desert") && !is_town("Nordfeld Cave 2F"));
        assert_eq!(kind("Sograt Desert"), "field");
        assert_eq!(kind("Nordfeld Cave 2F"), "dungeon");
        assert_eq!(kind("Nirgendwo"), "");
    }
}
