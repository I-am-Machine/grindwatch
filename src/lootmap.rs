//! Where loot was picked up, by what it is: every monster of Ragnarok Zero Global with what it
//! drops and the maps it spawns on (`assets/roz_monsters.tsv`, from midgardhub.com by
//! `tools/monster_drops.py`; its item names are the Global client's, item for item).
//!
//! The name box under the minimap is not always read. A tracker of another player kept "Al De
//! Baran, the Border City" for three hours (16.10.2026), the box of the town it had left, while
//! its character farmed Mantis Scythes and Solid Shells, and "Comodo, the Beach Town" for an
//! hour of kills; nobody hunts in a town. And "Geffen Field" is fifteen fields. Hunting put on a
//! town, or on such a name without its field, takes the map its loot names, when the loot names
//! exactly one; a town whose loot names none is no map at all.
//!
//! The table comes from the Taiwanese server and is not complete for Global: Nordfeld Cave 2F
//! gives Blue Herbs, Honey and Shoes, Western Cave Karu Gills, and it lists no monster there
//! that drops them. Read on their own, 88 pieces of Nordfeld Cave 2F looked like Geffen Field. So:
//! - only an item that comes from three kinds of monster at most and fell three times or more
//!   decides (Mantis Scythe: the Mantis); a herb never does;
//! - an item seen on a farm map whose monsters do not drop it by the table (`contradicted`, the
//!   market server collects them from the pieces with their map read) counts for nothing;
//! - every item that fell twice or more has to drop on the map, often enough for the kills
//!   ("18 Solid Shells in 112 kills" are no Mantis's at 1.25 %, they are a Hunter Fly's);
//! - of several maps that have it all, the one where clearly fewer kinds of monster left no loot
//!   (Mt. Mjolnir Northern Foot: Dustiness of 3, Labyrinth Forest 3F: 8 of 11), else none.
//!
//! A map read from the box is never overruled: the table may lack its monsters.
//!
//! Maps are taken as the client names them (`mapnames`). Several fields of one name are told by
//! their code, as the minimap tells them ("Geffen Field (gef_fild06)", `mapnames::with_field`);
//! the channel copies of a map ("mjo_f12_a" of mjolnir_12, "maz_d03_b" of Labyrinth Forest 3F)
//! are that map.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const TABLE: &str = include_str!("../assets/roz_monsters.tsv");

/// An item decides when it fell this often…
const ANCHOR_MIN: u64 = 3;
/// …and comes from this many kinds of monster at most (champions aside).
const ANCHOR_KINDS: usize = 3;
/// An item that fell this often has to drop on the map.
const NEED_MIN: u64 = 2;
/// The rates are the Taiwanese server's: a count up to this many times what the kills give
/// may still be Global's.
const RATE_SLACK: f64 = 3.0;
/// A count less likely than this at the slackened rate does not come from that monster.
const P_MIN: f64 = 0.001;
/// Of several maps, one wins with this many fewer kinds of monster that left no loot.
const KINDS_GAP: usize = 2;

/// One map as the loot tells it.
struct Place {
    /// Its name, with the field's code where several fields share the name.
    name: String,
    /// The name the client shows ("Geffen Field" for every Geffen field).
    shown: &'static str,
    /// Indexes into `Book::monsters`, sorted.
    monsters: Vec<usize>,
}

struct Monster {
    /// A champion ("C4 DUSTINESS"): a rare stronger copy, no kind of its own.
    champion: bool,
    /// On a map of the game.
    spawns: bool,
}

struct Book {
    monsters: Vec<Monster>,
    /// Item key (`key`) -> the monsters that drop it, with the rate (a share; `None` unknown).
    drops: HashMap<String, Vec<(usize, Option<f64>)>>,
    places: Vec<Place>,
    /// Names with an instance among their maps ("1@nraid", Nordfeld Defense Battle, a "village"
    /// full of monsters the table does not know).
    instanced: HashSet<&'static str>,
}

fn book() -> &'static Book {
    static B: OnceLock<Book> = OnceLock::new();
    B.get_or_init(|| Book::new(TABLE))
}

/// A champion of the table ("C2 HIGH ORC", its own name for a stronger copy).
fn champion(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() > 3 && b[0] == b'C' && (b'1'..=b'5').contains(&b[1]) && b[2] == b' '
}

/// The monsters that drop an item, with their level, in the table's order ("Cute Broom":
/// Erzsebet, 126; "Sieglouse Card": Sieglouse, 122), to tell items apart and find them by their
/// monster where they are chosen for messages. Champions only where no plain monster drops it.
pub fn droppers(item: &str) -> &'static [(&'static str, u32)] {
    static M: OnceLock<HashMap<String, Vec<(&'static str, u32)>>> = OnceLock::new();
    let by_item = M.get_or_init(|| {
        let mut m: HashMap<String, Vec<(&'static str, u32)>> = HashMap::new();
        for l in TABLE.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&'static str> = l.split('\t').collect();
            let (Some(name), Some(level), Some(drops)) = (f.get(1), f.get(2), f.get(4)) else { continue };
            let level = level.trim().parse().unwrap_or(0);
            for drop in drops.split('|').filter_map(|d| d.rsplit_once('=').map(|(i, _)| i.trim())).filter(|i| !i.is_empty()) {
                let by = m.entry(drop.to_lowercase()).or_default();
                if !by.iter().any(|(n, _)| n == name) {
                    by.push((*name, level));
                }
            }
        }
        for by in m.values_mut() {
            if by.iter().any(|(n, _)| !champion(n)) {
                by.retain(|(n, _)| !champion(n));
            }
        }
        m
    });
    by_item.get(&item.trim().to_lowercase()).map_or(&[], |v| v.as_slice())
}

/// The names of the monsters of the table, each once, champions ("C2 HIGH ORC", the table's own
/// name for a stronger copy, not what the game prints) left out.
pub fn monster_names() -> &'static [&'static str] {
    static N: OnceLock<Vec<&'static str>> = OnceLock::new();
    N.get_or_init(|| {
        let mut names: Vec<&'static str> = TABLE
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.split('\t').nth(1))
            .filter(|n| !champion(n))
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    })
}

/// Lower case ASCII letters and digits, single spaces: how item names are compared.
pub fn key(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The number of a channel copy of a field or dungeon: "mjo_f04_a", "maz_d03_z" → "04".
fn copy_number(code: &str) -> Option<&str> {
    let b = code.as_bytes();
    let n = b.len();
    let shaped = n >= 8
        && b[n - 2] == b'_'
        && b[n - 1].is_ascii_lowercase()
        && b[n - 3].is_ascii_digit()
        && b[n - 4].is_ascii_digit()
        && b[n - 5].is_ascii_lowercase()
        && b[n - 6] == b'_'
        && b[..n - 6].iter().all(u8::is_ascii_lowercase);
    shaped.then(|| &code[n - 4..n - 2])
}

/// P(X >= n) for X Poisson with mean `lam`.
fn at_least(n: u64, lam: f64) -> f64 {
    if n == 0 {
        return 1.0;
    }
    if lam <= 0.0 {
        return 0.0;
    }
    let (mut term, mut below) = ((-lam).exp(), (-lam).exp());
    for k in 1..n {
        term *= lam / k as f64;
        below += term;
    }
    (1.0 - below).max(0.0)
}

impl Book {
    fn new(table: &str) -> Book {
        let mut monsters = Vec::new();
        let mut drops: HashMap<String, Vec<(usize, Option<f64>)>> = HashMap::new();
        let mut on: HashMap<&str, Vec<usize>> = HashMap::new();
        for line in table.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = line.split('\t').collect();
            let [_, name, _, maps, items, ..] = f.as_slice() else { continue };
            let m = monsters.len();
            let b = name.as_bytes();
            let champion = b.len() > 3 && b[0] == b'C' && (b'1'..=b'5').contains(&b[1]) && b[2] == b' ';
            monsters.push(Monster { champion, spawns: false });
            for code in maps.split_whitespace() {
                on.entry(code).or_default().push(m);
            }
            for d in items.split('|').filter(|d| !d.is_empty()) {
                let (item, rate) = d.rsplit_once('=').unwrap_or((d, "?"));
                let k = key(item);
                if k.is_empty() {
                    continue;
                }
                let e = drops.entry(k).or_default();
                if e.last().is_none_or(|l| l.0 != m) {
                    e.push((m, rate.parse::<f64>().ok().map(|r| r / 100.0)));
                }
            }
        }
        // The maps of each name: one place, or one per field where several share the name.
        let mut by_name: HashMap<&'static str, Vec<&'static str>> = HashMap::new();
        let mut instanced = HashSet::new();
        for (code, name) in crate::mapnames::codes() {
            by_name.entry(name).or_default().push(code);
            if code.contains('@') {
                instanced.insert(name);
            }
        }
        let mut names: Vec<&'static str> = by_name.keys().copied().collect();
        names.sort_unstable();
        let mut places: Vec<Place> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for name in names {
            let codes = &by_name[name];
            let mut fields: Vec<&str> = codes.iter().copied().filter(|c| copy_number(c).is_none()).collect();
            fields.sort_unstable();
            // Fields, as the minimap tells them (`maptex::Bank::field`); a dungeon's floor is one
            // map however many codes it has.
            let several = fields.len() >= 2 && crate::mapnames::kind(name) == "field";
            for &code in codes {
                let Some(ms) = on.get(code) else { continue };
                let label = match copy_number(code) {
                    _ if !several => name.to_string(),
                    None => crate::mapnames::with_field(name, code),
                    Some(num) => match fields.iter().filter(|f| f.ends_with(num)).collect::<Vec<_>>().as_slice() {
                        [f] => crate::mapnames::with_field(name, f),
                        _ => continue,
                    },
                };
                let i = *index.entry(label.clone()).or_insert_with(|| {
                    places.push(Place { name: label, shown: name, monsters: Vec::new() });
                    places.len() - 1
                });
                places[i].monsters.extend(ms.iter().copied());
            }
        }
        for p in &mut places {
            p.monsters.sort_unstable();
            p.monsters.dedup();
            for &m in &p.monsters {
                monsters[m].spawns = true;
            }
        }
        Book { monsters, drops, places, instanced }
    }

    /// The kinds of monster on maps of the game that drop the item (champions aside).
    fn kinds(&self, item: &str) -> usize {
        self.drops.get(item).map_or(0, |d| d.iter().filter(|(m, _)| self.monsters[*m].spawns && !self.monsters[*m].champion).count())
    }

    /// The places a shown name stands for: all fields of the name, or the one its code names.
    fn own(&self, shown: &str) -> Vec<usize> {
        let (base, code) = crate::mapnames::split_field(shown);
        let Some(full) = crate::mapnames::full_name(base) else { return Vec::new() };
        let coded = code.map(|c| crate::mapnames::with_field(&full, c));
        (0..self.places.len())
            .filter(|&i| self.places[i].shown == full && coded.as_ref().is_none_or(|c| *c == self.places[i].name || self.places[i].name == full))
            .collect()
    }

    /// Whether a monster of the place drops `item`, `n` of them plausible within `kills` (0: not
    /// counted, any number goes).
    fn drops_there(&self, p: &Place, item: &str, n: u64, kills: u64) -> bool {
        self.drops.get(item).is_some_and(|d| {
            d.iter().any(|&(m, rate)| {
                p.monsters.binary_search(&m).is_ok()
                    && match rate {
                        None => true,
                        Some(_) if kills == 0 => true,
                        Some(r) => at_least(n, r * kills as f64 * RATE_SLACK) >= P_MIN,
                    }
            })
        })
    }

    /// The one place of `pool` the loot names, if it names one.
    fn decide(&self, items: &[(String, u64)], kills: u64, pool: &[usize], distrust: &HashSet<String>) -> Option<usize> {
        let items: Vec<&(String, u64)> = items.iter().filter(|(i, n)| *n > 0 && self.kinds(i) > 0 && !distrust.contains(i)).collect();
        let anchored = items.iter().any(|(i, n)| *n >= ANCHOR_MIN && self.kinds(i) <= ANCHOR_KINDS);
        if !anchored {
            return None;
        }
        let needed: Vec<&&(String, u64)> = items.iter().filter(|(_, n)| *n >= NEED_MIN).collect();
        let fitting: Vec<usize> = pool.iter().copied().filter(|&p| needed.iter().all(|(i, n)| self.drops_there(&self.places[p], i, *n, kills))).collect();
        match fitting.as_slice() {
            [] => None,
            [p] => Some(*p),
            _ => {
                // Kinds of monster on the place none of whose drops came.
                let silent = |p: usize| {
                    self.places[p]
                        .monsters
                        .iter()
                        .filter(|&&m| !self.monsters[m].champion)
                        .filter(|&&m| !items.iter().any(|(i, _)| self.drops.get(i).is_some_and(|d| d.iter().any(|(x, _)| *x == m))))
                        .count()
                };
                let mut scored: Vec<(usize, usize)> = fitting.iter().map(|&p| (silent(p), p)).collect();
                scored.sort_unstable();
                (scored[0].0 + KINDS_GAP <= scored[1].0).then_some(scored[0].1)
            }
        }
    }
}

/// What the loot says about the map a piece of hunting was put on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The map stays: read from the box, or the loot does not tell.
    Same,
    /// The loot names this map: the one where it all drops.
    Map(String),
    /// Put on a town without monsters, and the loot names no map: it belongs nowhere.
    Unknown,
}

/// Where `items` (item, amount) picked up in `kills` kills (0: not counted) were, for hunting put
/// on the map `shown` (its full name, as `mapnames::canonical` gives it):
/// - on a town without monsters: the map the loot names, else `Unknown`;
/// - on a name several fields share without its field ("Geffen Field"): the field the loot names
///   ("Geffen Field (gef_fild06)"), else the name as it is;
/// - on any other map: that map.
///
/// `distrust`: item keys the table lacks a dropper for somewhere (`contradicted`).
pub fn verdict<'a>(shown: &str, items: impl IntoIterator<Item = (&'a str, u64)>, kills: u64, distrust: &HashSet<String>) -> Verdict {
    let b = book();
    let own = b.own(shown);
    let several_open = own.len() > 1 && crate::mapnames::split_field(shown).1.is_none();
    let town = own.is_empty() && crate::mapnames::is_town(shown) && crate::mapnames::full_name(shown).is_none_or(|f| !b.instanced.contains(f.as_str()));
    if !several_open && !town {
        return Verdict::Same;
    }
    let mut loot: Vec<(String, u64)> = Vec::new();
    for (i, n) in items {
        let k = key(i);
        match loot.iter_mut().find(|(x, _)| *x == k) {
            Some(e) => e.1 += n,
            None => loot.push((k, n)),
        }
    }
    let pool: Vec<usize> = if town { (0..b.places.len()).collect() } else { own };
    match (b.decide(&loot, kills, &pool, distrust), town) {
        (Some(p), _) => Verdict::Map(b.places[p].name.clone()),
        (None, true) => Verdict::Unknown,
        (None, false) => Verdict::Same,
    }
}

/// The items (keys) of a piece on the map `shown` that no monster there drops by the table,
/// though some monster elsewhere does: the table lacks something there (Gills in Western Cave
/// Karu), or the map was not read again (a box kept after a warp). Either way such an item says
/// nothing in `verdict`. Nothing for a map the table knows no monster on.
pub fn contradicted<'a>(shown: &str, items: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let b = book();
    let own = b.own(shown);
    if own.is_empty() {
        return Vec::new();
    }
    items
        .into_iter()
        .map(key)
        .filter(|i| b.drops.get(i).is_some_and(|d| !d.iter().any(|(m, _)| own.iter().any(|&p| b.places[p].monsters.binary_search(m).is_ok()))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    const NOTHING: [(&str, u64); 0] = [];

    /// The mini bosses of the Clock Tower by their cards and drops (as chosen for messages), and
    /// a plain monster over its champion.
    #[test]
    fn monsters_of_drops() {
        for (item, by) in [
            ("Sieglouse Card", ("Sieglouse", 122)),
            ("Shining Round Shell", ("Sieglouse", 122)),
            ("Erzsebet Card", ("Erzsebet", 126)),
            ("Cute Broom", ("Erzsebet", 126)),
            ("extra joker card", ("Extra Joker", 126)),
            ("Joker Claw", ("Extra Joker", 126)),
            ("Jeniffer Card", ("Jeniffer", 126)),
            ("Orc General Card", ("General Orc", 125)),
            ("Orc General Token", ("General Orc", 125)),
            ("Carat Card", ("Carat", 103)),
        ] {
            assert_eq!(droppers(item), [by], "{item}");
        }
        assert!(droppers("Jellopy").len() > 5, "dropped by many");
        assert!(droppers("Nothing Such").is_empty());
        for item in ["Sieglouse Card", "Erzsebet Card", "Extra Joker Card", "Jeniffer Card", "Orc General Card", "Orc General Token", "Cute Broom"] {
            assert!(crate::loot::game_item_names().contains(&item), "{item}");
        }
    }

    /// The other player's character of 16.10.2026, 20:08–23:23, its box at "Al De Baran, the
    /// Border City": quarter hours as the market server keeps them.
    const ALDEBARAN: &str = "Al De Baran, the Border City";

    #[test]
    fn mantis_and_hunter_fly_loot_put_on_al_de_baran_is_mt_mjolnir_northern_foot() {
        let quarter = [("Mantis Scythe", 36), ("Solid Shell", 18), ("Scell", 6), ("Zargon", 3), ("Dagger", 1)];
        assert_eq!(verdict(ALDEBARAN, quarter, 112, &none()), Verdict::Map("Mt. Mjolnir Northern Foot".into()));
        let quarter = [("Mantis Scythe", 29), ("Solid Shell", 18), ("Scell", 8), ("Zargon", 3), ("Emerald", 1), ("Steel", 1)];
        assert_eq!(verdict(ALDEBARAN, quarter, 122, &none()), Verdict::Map("Mt. Mjolnir Northern Foot".into()));
        // 12 Solid Shells in 142 kills may be the Mantis's: the Mt. Mjolnir North Side fields
        // have Mantis too, and none of them left fewer kinds without loot.
        let quarter = [("Mantis Scythe", 38), ("Solid Shell", 12), ("Scell", 9), ("Zargon", 9), ("Green Live", 1), ("Rough Elunium", 1)];
        assert_eq!(verdict(ALDEBARAN, quarter, 142, &none()), Verdict::Unknown);
        // Kills without loot, a Dagger alone: no map.
        assert_eq!(verdict(ALDEBARAN, NOTHING, 143, &none()), Verdict::Unknown);
        assert_eq!(verdict(ALDEBARAN, [("Dagger", 2)], 136, &none()), Verdict::Unknown);
    }

    #[test]
    fn a_map_read_from_the_box_stays() {
        let mantis = [("Mantis Scythe", 36), ("Solid Shell", 18), ("Scell", 6)];
        for map in ["Nordfeld Cave 2F", "Mjolnir Dead Pit 2F", "Geffen Field (gef_fild06)", "Mt. Mjolnir Northern Foot"] {
            assert_eq!(verdict(map, mantis, 112, &none()), Verdict::Same, "{map}");
        }
        // A map the table knows nothing of (an instance, a "village" of monsters), an unknown name.
        assert_eq!(verdict("Nordfeld Defense Battle", mantis, 112, &none()), Verdict::Same);
        assert_eq!(verdict("Gibt es nicht", mantis, 112, &none()), Verdict::Same);
    }

    /// Nordfeld Cave 2F's loot (the market server's pieces of 11.–16.10.2026): herbs, honey and
    /// shoes, which the table has no monster of that cave drop. Put on the village it names no
    /// map, rather than a Geffen field.
    #[test]
    fn common_loot_names_no_map() {
        let cave = [("Blue Herb", 6), ("White Herb", 3), ("Shoes", 1), ("Yellow Herb", 1)];
        assert_eq!(verdict("Nordfeld", cave, 82, &none()), Verdict::Unknown);
        let cave = [("Blue Herb", 5), ("Yellow Herb", 2), ("Coal", 1), ("Honey", 1), ("Shoes", 1)];
        assert_eq!(verdict("Nordfeld", cave, 129, &none()), Verdict::Unknown);
    }

    /// Gills fall in Western Cave Karu (five characters of the player, 16.10.2026), the table
    /// has them from Undersea Cave only. Once a piece of Western Cave Karu shows that, Gills
    /// name no map.
    #[test]
    fn an_item_the_table_lacks_somewhere_names_nothing() {
        let gills = [("Gill", 5)];
        assert!(matches!(verdict("Comodo, the Beach Town", gills, 2, &none()), Verdict::Map(m) if m.starts_with("Undersea Cave")));
        let distrust: HashSet<String> = contradicted("Western Cave Karu", ["Gill", "Organization's Honor (Iron)"]).into_iter().collect();
        assert_eq!(distrust, HashSet::from(["gill".to_string()]));
        assert_eq!(verdict("Comodo, the Beach Town", gills, 2, &distrust), Verdict::Unknown);
        // On its own map an item counts as it is; nothing for a town.
        assert!(contradicted("Undersea Cave 4F", ["Gill"]).is_empty());
        assert!(contradicted("Comodo, the Beach Town", ["Gill"]).is_empty());
    }

    #[test]
    fn several_fields_of_a_name_are_told_by_their_loot() {
        // Mantis on Geffen Field: gef_fild06 or gef_fild08; Petit's Dragon Canines are on both.
        let fields = [("Mantis Scythe", 6), ("Dragon Canine", 35), ("Snake Scale", 3), ("Shining Scale", 2)];
        assert_eq!(verdict("Geffen Field", fields, 150, &none()), Verdict::Map("Geffen Field (gef_fild06)".into()));
        // Nothing that tells: the name as it is, never "no map".
        assert_eq!(verdict("Geffen Field", [("Jellopy", 10)], 150, &none()), Verdict::Same);
        assert_eq!(verdict("Geffen Field", NOTHING, 150, &none()), Verdict::Same);
        // The field known already.
        assert_eq!(verdict("Geffen Field (gef_fild08)", fields, 150, &none()), Verdict::Same);
    }

    #[test]
    fn channel_copies_are_their_map() {
        assert_eq!(copy_number("mjo_f12_a"), Some("12"));
        assert_eq!(copy_number("maz_d03_z"), Some("03"));
        for code in ["mjolnir_12", "prt_maze03", "gef_fild06", "1@orcs", "nrd_dun02"] {
            assert_eq!(copy_number(code), None, "{code}");
        }
        let b = book();
        let names: Vec<&str> = b.places.iter().map(|p| p.name.as_str()).collect();
        assert!(names.contains(&"Mt. Mjolnir Northern Foot") && names.contains(&"Labyrinth Forest 3F"));
        assert!(names.contains(&"Mt. Mjolnir North Side (mjolnir_04)") && !names.iter().any(|n| n.starts_with("Labyrinth Forest 3F (")));
        assert!(names.contains(&"Geffen Field (gef_fild06)") && !names.iter().any(|n| n.contains("gef_f06")));
    }

    #[test]
    fn poisson_tail() {
        assert!((at_least(1, 1.0) - (1.0 - (-1.0f64).exp())).abs() < 1e-12);
        assert_eq!(at_least(0, 0.0), 1.0);
        assert_eq!(at_least(3, 0.0), 0.0);
        // 18 Solid Shells of 112 Mantis at 1.25 % (three times that): no.
        assert!(at_least(18, 0.0125 * 112.0 * 3.0) < P_MIN);
    }
}
