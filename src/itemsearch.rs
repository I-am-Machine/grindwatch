//! Item search for the market page: every item name the game knows (the rAthena list the
//! tracker carries for NPC prices), ranked while typing. "elu" finds Elunium, Rough Elunium,
//! Enriched Elunium … with the best matches first: the whole name, then names starting with the
//! text, then a word starting with it, then the text anywhere, then the letters in order (a typo
//! or a missing letter), shorter and better known names first within each.

use std::sync::OnceLock;

const TABLE: &str = include_str!("../assets/npc_sell.tsv");

/// The item names, cleaned of the list's notes, without duplicates.
pub fn catalog() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for line in TABLE.lines() {
            let name = line.split('\t').next().unwrap_or("");
            let name = name.split('#').next().unwrap_or("").trim();
            if name.len() < 2 {
                continue;
            }
            if seen.insert(norm(name)) {
                out.push(name.to_string());
            }
        }
        out
    })
}

/// Lower case letters and digits only, words separated by single spaces.
pub fn norm(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

/// How well `name` matches the typed text `q` (both as given), higher is better; `None`: no
/// match. `known`: how many prices the market has for it (well known items first on a tie).
pub fn score(q: &str, name: &str, known: u64) -> Option<i64> {
    let (q, n) = (norm(q), norm(name));
    if q.is_empty() {
        return None;
    }
    // Shorter names and fewer words first: the plain item before its boxes and packages.
    let len_penalty = 2 * n.len() as i64 + 15 * (n.split(' ').count() as i64 - 1);
    let bonus = if known > 0 { 40 + (known as f64).log2().min(20.0) as i64 } else { 0 };
    let compact_q: String = q.split(' ').collect();
    let compact_n: String = n.split(' ').collect();
    let base = if n == q {
        10_000
    } else if n.starts_with(&q) {
        8_000
    } else if let Some(pos) = word_start(&n, &q) {
        6_000 - pos as i64 * 2
    } else if let Some(pos) = n.find(&q) {
        4_000 - pos as i64 * 5
    } else if q.split(' ').count() > 1 && q.split(' ').all(|w| n.split(' ').any(|nw| nw.starts_with(w))) {
        // Several words typed, each the start of a word of the name ("enr elu").
        3_500
    } else if compact_n.contains(&compact_q) {
        3_000
    } else if q.len() >= 3 && n.split(' ').any(|w| prefix_one_typo(w, &q)) {
        2_000
    } else if q.len() >= 3 && subsequence(&compact_n, &compact_q) {
        1_000
    } else {
        return None;
    };
    Some(base + bonus - len_penalty)
}

/// Where a word of `n` starts with `q` (character position), if one does.
fn word_start(n: &str, q: &str) -> Option<usize> {
    let mut pos = 0;
    for w in n.split(' ') {
        if w.starts_with(q) || (q.contains(' ') && n[pos..].starts_with(q)) {
            return Some(pos);
        }
        pos += w.len() + 1;
    }
    None
}

/// Whether `w` starts with `q` but for one wrong, missing or extra letter.
fn prefix_one_typo(w: &str, q: &str) -> bool {
    let (w, q): (Vec<char>, Vec<char>) = (w.chars().collect(), q.chars().collect());
    // Compare q with the start of w of the same length (wrong letter) or one longer/shorter.
    for len in [q.len(), q.len() + 1, q.len().saturating_sub(1)] {
        if len == 0 || len > w.len() {
            continue;
        }
        if edit_distance(&w[..len], &q) <= 1 {
            return true;
        }
    }
    false
}

fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + (ca != cb) as usize).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Whether all letters of `q` appear in `n` in order.
fn subsequence(n: &str, q: &str) -> bool {
    let mut it = n.chars();
    q.chars().all(|c| it.any(|x| x == c))
}

/// The best `limit` names for `q`: the catalog and the names the market knows (with their number
/// of prices), ranked by `score`.
pub fn search(q: &str, market: &[(String, u64)], limit: usize) -> Vec<(String, u64)> {
    let mut hits: Vec<(i64, String, u64)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (name, count) in market {
        if let Some(s) = score(q, name, *count) {
            if seen.insert(norm(name)) {
                hits.push((s, name.clone(), *count));
            }
        }
    }
    for name in catalog() {
        if seen.contains(&norm(name)) {
            continue;
        }
        if let Some(s) = score(q, name, 0) {
            seen.insert(norm(name));
            hits.push((s, name.clone(), 0));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())).then_with(|| a.1.cmp(&b.1)));
    hits.into_iter().take(limit).map(|(_, n, c)| (n, c)).collect()
}

/// A refine typed in front ("+9 subju"): the refine and the rest of the search.
fn typed_refine(q: &str) -> (Option<u8>, &str) {
    let t = q.trim_start();
    if let Some(rest) = t.strip_prefix('+') {
        let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if (1..=2).contains(&digits) {
            if let Ok(r) = rest[..digits].parse::<u8>() {
                return (Some(r), rest[digits..].trim_start());
            }
        }
    }
    (None, q)
}

/// Only the given names (the items the market has prices of), ranked by `score`. A refine typed
/// in front counts exactly ("+9 subju": the +9 pieces only, never +19); the rest of the search is
/// matched against the name without its refine.
pub fn rank_in(q: &str, items: &[(String, u64)], limit: usize) -> Vec<(String, u64)> {
    let (want, rest) = typed_refine(q);
    let mut hits: Vec<(i64, &String, u64)> = items
        .iter()
        .filter_map(|(n, c)| match want {
            None => score(q, n, *c).map(|s| (s, n, *c)),
            Some(r) => {
                let (refine, base) = crate::market::split_refine(n);
                if refine != Some(r) {
                    return None;
                }
                if rest.trim().is_empty() {
                    return Some((*c as i64, n, *c));
                }
                score(rest, base, *c).map(|s| (s, n, *c))
            }
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())).then_with(|| a.1.cmp(b.1)));
    hits.into_iter().take(limit).map(|(_, n, c)| (n.clone(), c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(q: &str) -> Vec<String> {
        search(q, &[], 12).into_iter().map(|h| h.0).collect()
    }

    #[test]
    fn refine_and_part_of_the_name() {
        let market: Vec<(String, u64)> = ["Subjugation Team's Armor", "+7 Subjugation Team's Armor", "+9 Subjugation Team's Armor", "+9 Subjugation Team's Ring", "+19 Subjugation Team's Armor", "Armor 9 Refinement Guarantee Ticket", "+9 Stiletto"]
            .iter()
            .map(|n| (n.to_string(), 1))
            .collect();
        let hits: Vec<String> = rank_in("+9 subju", &market, 10).into_iter().map(|h| h.0).collect();
        assert_eq!(hits, vec!["+9 Subjugation Team's Ring".to_string(), "+9 Subjugation Team's Armor".to_string()], "{:?}", hits);
        // Without the refine: every piece of that name, refined or not.
        let all: Vec<String> = rank_in("subju armor", &market, 10).into_iter().map(|h| h.0).collect();
        assert_eq!(all.len(), 4, "{:?}", all);
    }

    #[test]
    fn elu_finds_all_elunium_best_first() {
        let hits = names("Elu");
        assert_eq!(hits[0], "Elunium", "{:?}", hits);
        assert!(hits.iter().take(6).any(|h| h == "Rough Elunium"), "{:?}", hits);
        assert!(hits.iter().any(|h| h.contains("Enriched Elunium")), "{:?}", hits);
        assert!(hits.iter().all(|h| norm(h).contains("elu") || norm(h).split(' ').any(|w| w.starts_with("el"))), "{:?}", hits);
    }

    #[test]
    fn typos_word_starts_and_known_items() {
        assert_eq!(names("elunium")[0], "Elunium");
        // A wrong letter still finds it.
        assert!(names("elumium").iter().any(|h| h == "Elunium"), "{:?}", names("elumium"));
        // Words in any order of their starts.
        assert!(names("rou elu").iter().any(|h| h == "Rough Elunium"), "{:?}", names("rou elu"));
        // An item with market prices comes before an equally good one without.
        let market = vec![("Rough Elunium".to_string(), 50u64)];
        let hits = search("elu", &market, 5);
        let rough = hits.iter().position(|h| h.0 == "Rough Elunium").unwrap();
        let enriched = hits.iter().position(|h| h.0.contains("Enriched Elunium")).unwrap_or(99);
        assert!(rough < enriched, "{:?}", hits);
        assert!(names("").is_empty());
        assert!(names("zzqx").is_empty());
    }

    #[test]
    fn only_items_with_prices() {
        let market = vec![("Rough Elunium".to_string(), 12u64), ("Elunium".to_string(), 40), ("Oridecon".to_string(), 9)];
        let hits = rank_in("elu", &market, 10);
        assert_eq!(hits.iter().map(|h| h.0.as_str()).collect::<Vec<_>>(), vec!["Elunium", "Rough Elunium"]);
        assert_eq!(rank_in("elumium", &market, 10)[0].0, "Elunium");
        assert!(rank_in("zzz", &market, 10).is_empty());
    }

    #[test]
    fn catalog_is_clean() {
        let c = catalog();
        assert!(c.len() > 5000);
        assert!(c.iter().all(|n| !n.contains('#') && n.trim() == n));
    }
}
