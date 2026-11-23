//! Loot value from the battle log: with item messages enabled the client writes
//! "You got Fly Wing (1)." for every pickup (a German client "Flügel einer Fliege x 1 erhalten",
//! see [`PICKUP_LINES`]). Each item is valued at its NPC sell price, so the sum is what the loot
//! would bring at an NPC vendor (no Overcharge, no player market).
//!
//! The price list (`assets/npc_sell.tsv`, name and NPC sell price) is generated from the rAthena
//! renewal item database: sell price = the database's Sell value, else half the Buy value.

use regex::Regex;
use std::collections::HashMap;
use std::sync::OnceLock;

const TABLE: &str = include_str!("../assets/npc_sell.tsv");
/// Every item name of the Ragnarok Zero client (from its item info, one per line).
const GAME_ITEMS: &str = include_str!("../assets/roz_items.txt");
/// The item names of the client in its other languages (`tools/item_names.py`): English name, language, name.
const FOREIGN_ITEMS: &str = include_str!("../assets/roz_items_lang.tsv");
/// Similarity needed to map an OCR'd item name onto a known one.
const MIN_SIMILARITY: f64 = 0.9;

/// Lower-case letters and digits only, for matching OCR'd names. A short name of this PC's client
/// (`crate::kurznamen`, "BluePot") keys as the item it stands for ("bluepotion"): every lookup
/// here takes it for that item, and gives the game's name.
fn key(name: &str) -> String {
    let k: String = name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    match crate::kurznamen::get().full_key(&k) {
        Some(full) => full.to_string(),
        None => k,
    }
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

/// `loose` with two letters merged where the OCR read them for one: "rn" for an "m"
/// ("[Costurne] Ternari Candy Hair", 17916_panel.png) and "tl" for an "h" ("Hair Brustl",
/// 20418_panel.png). After the look-alikes, so that a "tl" whose "l" came as an "I" or a "1"
/// ("Empty BottIe") merges just like the true name's. It brings names together that are not the
/// same ("Bottle" and "Bohe"), so it only comes after `loose` (see [`fuzzy`]).
fn merged(k: &str) -> String {
    loose(k).replace("rn", "m").replace("tl", "h")
}

/// An item [`closest`] found.
struct Near<V> {
    item: V,
    /// How alike its key and the OCR'd one are, 1.0: the same.
    alike: f64,
    /// Another item is as close.
    tied: bool,
}

/// The item of `names` (by key) whose key is closest to the OCR'd key `k`, both folded by `fold`:
/// at least [`MIN_SIMILARITY`] alike and at most two letters longer or shorter (the same key twice
/// is one item).
fn closest<'a, V>(k: &str, names: impl Iterator<Item = (&'a str, V)>, fold: fn(&str) -> String) -> Option<Near<V>> {
    let fk = fold(k);
    let mut best: Option<(&str, Near<V>)> = None;
    for (other, item) in names {
        if other.len().abs_diff(k.len()) > 2 {
            continue;
        }
        let alike = strsim::normalized_levenshtein(&fk, &fold(other));
        if alike < MIN_SIMILARITY {
            continue;
        }
        match &mut best {
            Some((bk, b)) if alike < b.alike || (alike == b.alike && *bk == other) => {}
            Some((_, b)) if alike == b.alike => b.tied = true,
            _ => best = Some((other, Near { item, alike, tied: false })),
        }
    }
    best.map(|(_, n)| n)
}

/// The item of `names` (made anew for each look) an OCR'd key `k` that is no item's key names:
/// the one it is with the look-alikes merged ([`loose`]); else the one it is with the letter pairs
/// merged as well ([`merged`]: "Helm of Faittl (Summoner)" is Helm of Faith (Summoner), not
/// Helm of Faith II (Summoner) two letters off); else the closest with the look-alikes merged;
/// else the closest with the letter pairs merged as well. Never where another item is as close:
/// which of them it is would be chance ("BIue 1 Card": Blue 1 Card or Blue I Card).
fn fuzzy<'a, V, I: Iterator<Item = (&'a str, V)>>(k: &str, names: impl Fn() -> I) -> Option<V> {
    let one = |n: Near<V>| (!n.tied).then_some(n.item);
    let near = closest(k, names(), loose);
    if near.as_ref().is_some_and(|n| n.alike == 1.0) {
        return near.and_then(one);
    }
    match (near, closest(k, names(), merged)) {
        (_, Some(m)) if m.alike == 1.0 && !m.tied => Some(m.item),
        (Some(n), _) => one(n),
        (None, m) => m.and_then(one),
    }
}

/// The OCR drops a thin letter now and then ("Muffer" for Muffler), which in a short name is more
/// than the fuzzy match allows: the keys `k` is with one "l" or "i" put in.
fn with_a_thin_letter(k: &str) -> impl Iterator<Item = String> + '_ {
    (0..=k.len()).filter(|&i| k.is_char_boundary(i)).flat_map(move |i| ['l', 'i'].map(|c| format!("{}{}{}", &k[..i], c, &k[i..])))
}

pub struct Prices {
    by_key: HashMap<String, (String, u32)>,
    cache: HashMap<String, Option<(String, u32)>>,
    /// `game_item`'s fuzzy matches, by key.
    game_cache: HashMap<String, Option<String>>,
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
        Self { by_key, cache: HashMap::new(), game_cache: HashMap::new() }
    }

    /// The known item spelled `name` (case, spaces and signs aside) and its NPC sell price; no
    /// guessing, for names that come from other programs rather than from OCR.
    pub fn exact(&self, name: &str) -> Option<(String, u32)> {
        self.by_key.get(&key(name)).cloned()
    }

    /// The known item an OCR'd name refers to and its NPC sell price (see [`fuzzy`]).
    pub fn lookup(&mut self, name: &str) -> Option<(String, u32)> {
        let k = key(name);
        if k.len() < 3 {
            return None;
        }
        if let Some(hit) = self.cache.get(&k) {
            return hit.clone();
        }
        let hit = self.by_key.get(&k).or_else(|| fuzzy(&k, || self.by_key.iter().map(|(o, v)| (o.as_str(), v)))).cloned();
        self.cache.insert(k, hit.clone());
        hit
    }

    /// An item of Ragnarok Zero an OCR'd name refers to, as the game client names it: an item
    /// name of the client (`assets/roz_items.txt`, what its windows show). Only the name; no
    /// price comes with it.
    ///
    /// The name exactly (signs aside) comes first. Else the closest name of the client (see
    /// [`fuzzy`]), and only where no other item is as close: names of the game that differ in a
    /// digit or a letter ("Armor +7 Refinement Guarantee Ticket", "Armor +8 …") are all as far
    /// from an OCR slip in that place ("Armor +B …"), and none of them is the one.
    ///
    /// Never a name of the NPC price table the client does not have: that list is rAthena's, and
    /// 25,379 of its 27,172 names are no item of Ragnarok Zero ("Hunter's Cap"). Up to 1.3.274 it
    /// was looked through as well, and the client's Hunter’s Cape (new with the patch of
    /// 29.10.2026, which the client's list here did not have yet) came out as "Hunter's Cap", a
    /// letter off: 290 offers up to 06.11.2026, 141 of them without the item window a garment
    /// needs (a hat of the NPC list was no gear). A name the client's list here lacks is no item
    /// now, never another one.
    pub fn game_item(&mut self, name: &str) -> Option<String> {
        let k = key(name);
        if k.len() < 3 {
            return None;
        }
        if let Some(n) = client_name(name) {
            return Some(n.to_string());
        }
        if let Some(hit) = self.game_cache.get(&k) {
            return hit.clone();
        }
        let hit = fuzzy(&k, || game_names().iter().map(|(o, n)| (o.as_str(), *n))).map(str::to_string);
        self.game_cache.insert(k, hit.clone());
        hit
    }

    /// The one item of the game an OCR'd name is with a thin letter it lost put back ("Muffer":
    /// Muffler); for names of five letters and more, which `game_item` did not find. Only the
    /// client's names, as there.
    pub fn game_item_thin(&self, name: &str) -> Option<String> {
        let k = key(name);
        if k.len() < 5 {
            return None;
        }
        let mut hits: Vec<String> = with_a_thin_letter(&k).filter_map(|t| game_names().get(&t).map(|n| n.to_string())).collect();
        hits.sort_by_key(|n| key(n));
        hits.dedup_by_key(|n| key(n));
        match hits.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// The one item of the game whose name starts with `start` (a name a window cut short,
    /// "Gakkung B"); `None` when none or several do ([`game_items_starting`](Self::game_items_starting)).
    pub fn game_item_starting(&mut self, start: &str) -> Option<String> {
        match self.game_items_starting(start).as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// The items of the game whose names start with `start` (a name a window cut short:
    /// "Subjugation Team" is the start of Subjugation Team Boots, Subjugation Team's Armor, Ring
    /// and Shoulder Belt), each once, in the order of their names; none for a start of under
    /// four letters and digits.
    pub fn game_items_starting(&self, start: &str) -> Vec<String> {
        self.game_items_starting_from(start, 4)
    }

    /// [`Prices::game_items_starting`] for a start of `least` letters and digits or more: a
    /// shorter start ("Gl" of a forged "...SellroysGl...") names more items, for a caller that
    /// tells them apart by something else (the row's icon, `market_ocr::row_icon_item`).
    pub fn game_items_starting_from(&self, start: &str, least: usize) -> Vec<String> {
        let k = key(start);
        if k.len() < least.max(1) {
            return Vec::new();
        }
        // A name the game starts with a sign ("★ Stiletto Forging Token") shows it in front: a
        // start without one is none of these (the key leaves signs out).
        let start_signed = signed(start.trim_start());
        // The client's names only, as in `game_item`.
        let mut hits: Vec<&str> = game_names().iter().filter(|(other, n)| other.starts_with(&k) && (start_signed || !signed(n))).map(|(_, n)| *n).collect();
        // A short name of this PC's client cut so ("SubjTeam..."): the items whose short names go on.
        hits.extend(crate::kurznamen::get().starting(&k).filter_map(client_name).filter(|n| start_signed || !signed(n)));
        hits.sort_by_key(|n| key(n));
        hits.dedup_by_key(|n| key(n));
        hits.into_iter().map(str::to_string).collect()
    }

    /// The items a name that a window cut short may stand for: those of the client's list (what
    /// its windows show, see [`Prices::client_item`]) whose names go on past `start`, without the
    /// bound ones (no store sells those). "[Costume] Black Witch Hat..." is "[Costume] Black
    /// Witch Hat with Earflaps": the NPC list's "Costume Black Witch Hat" and "... with Ears" are
    /// no items of this game, "... (Bound)" no item of a store (NyaruVT, 16.10.2026, stored as
    /// "Costume Black Witch Hat" without its item window). Also the item named `start` itself
    /// where its slots may follow its name, which the window then cut: the Shop Search shows
    /// "Subjugation Team's Armor [1]" as "Subjugation Team's Armor..." (17.10.2026 14:51, 14 rows
    /// over two pages, none read). Not an item the client gives no slots: nothing follows its name.
    pub fn items_cut_from(&self, start: &str) -> Vec<String> {
        let k = key(start);
        let slotted = |n: &str| crate::itemdesc::get(n).is_none_or(|i| i.slots != Some(0));
        let english: Vec<String> = self.game_items_starting(start).into_iter().filter(|n| (key(n) != k || slotted(n)) && self.client_item(n) && !n.ends_with(" (Bound)")).collect();
        if !english.is_empty() || k.len() < 4 {
            return english;
        }
        // A name cut in another language of the client ("Nordfeld-Platinh..." of a German
        // client's Shop Search): the items whose name there goes on so, or is so where its slots
        // may follow, under their English names; only where no English name goes on so, which
        // stay as they were.
        let mut out: Vec<String> = foreign_names()
            .iter()
            .filter(|(f, en)| f.starts_with(&k) && (f.len() > k.len() || slotted(en)))
            .map(|(_, en)| en.to_string())
            .filter(|n| self.client_item(n) && !n.ends_with(" (Bound)"))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The one item of [`Prices::items_cut_from`].
    pub fn item_cut_from(&self, start: &str) -> Option<String> {
        match self.items_cut_from(start).as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// Whether the game client names an item so (refine in front aside): a name of its list
    /// (`assets/roz_items.txt`), which is what its windows show. The price table and the NPC
    /// list name some items otherwise ("Subjugation Team's Boots" for the client's "Subjugation
    /// Team Boots"): items all the same, but not names a window shows.
    pub fn client_item(&self, name: &str) -> bool {
        game_names().contains_key(&key(crate::market::split_refine(name).1))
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

    /// `exact` for any item of the game, as the client names it: an item name of the client
    /// (case, spaces and signs aside), never one only the NPC price table has (see
    /// [`Prices::game_item`]): the server keeps no offer under a name the game's windows never
    /// show, from a tracker of 1.3.274 or older either ("Hunter's Cap").
    pub fn exact_game_item(&self, name: &str) -> Option<String> {
        client_name(name).map(str::to_string)
    }

    /// The English name of an item named in another language of the client, spelled `name`
    /// (case, spaces and signs aside; see [`foreign_names`]): a German client's store shows
    /// "Nordfeld-Bier" for Nordfeld Beer. No guessing.
    pub fn foreign_item(&self, name: &str) -> Option<String> {
        if self.exact(name).is_some() {
            return None;
        }
        foreign_names().get(&key(name)).map(|n| n.to_string())
    }
}

/// The item names of the client's other languages (`assets/roz_items_lang.tsv`, from its
/// `iteminfo_<ll><CC>.lub`), by `key`, each with its English name: only names that tell one item
/// and are no English name of the game (those stay the English item).
fn foreign_names() -> &'static HashMap<String, &'static str> {
    static NAMES: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut by: HashMap<String, Option<&'static str>> = HashMap::new();
        for l in FOREIGN_ITEMS.lines().filter(|l| !l.starts_with('#')) {
            let mut f = l.split('\t');
            let (Some(en), Some(_), Some(name)) = (f.next(), f.next(), f.next()) else { continue };
            let k = key(name);
            if k.len() < 3 || game_names().contains_key(&k) {
                continue;
            }
            let e = by.entry(k).or_insert(Some(en));
            *e = one_item(*e, en);
        }
        by.into_iter().filter_map(|(k, e)| e.map(|e| (k, e))).collect()
    })
}

/// The item a name of another language stands for, `named` so far (`None`: two items), now also
/// found for `en`.
fn one_item(named: Option<&'static str>, en: &'static str) -> Option<&'static str> {
    match named {
        // A star weapon's name is its plain weapon's with the star ("★ Kurzer Speer"): the plain
        // weapon keeps it (see `game_names`), else a German store's Short Spear would be two items.
        Some(o) if o != en && key(o) == key(en) && signed(o) != signed(en) => Some(if signed(o) { en } else { o }),
        Some(o) if o != en => None,
        other => other,
    }
}

/// Whether the game starts this name with a sign ("★ Stiletto Forging Token"), other than the "["
/// of a tag and the "+" of a refine.
fn signed(name: &str) -> bool {
    name.starts_with(|c: char| !c.is_alphanumeric() && c != '[' && c != '+')
}

/// An item's name as the game client spells it: the client's name with the same letters and
/// digits, else `name` as it is. The NPC price table comes from rAthena and spells 408 items of
/// the client otherwise: "VIT Exchange Stone(Lower)" for the client's "VIT Exchange Stone
/// (Lower)", "Costume Pig Nose" for "[Costume] Pig Nose", "Tri Joint Card" for "Tri-Joint Card".
/// Up to 1.3.234 the market kept the table's spelling for these (122 offers of 26 items on
/// 22.10.2026), the user: "auf die Schreibweise des Spiels umstellen". Never a star weapon's
/// name for a plain one (see [`game_names`]).
pub fn as_in_game(name: &str) -> String {
    match game_names().get(&key(name)) {
        Some(n) if signed(n) == signed(name) => n.to_string(),
        _ => name.to_string(),
    }
}

/// The client's name of the item spelled `name` (case, spaces and signs aside; a plain weapon
/// keeps its name over its star weapon's, see [`game_names`]).
fn client_name(name: &str) -> Option<&'static str> {
    game_names().get(&key(name)).copied()
}

/// Every item name of the game client, each once, sorted (case aside): what can be chosen for a
/// message when it is picked up, found already or not (every card of the game among them).
pub fn game_item_names() -> &'static [&'static str] {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: Vec<&'static str> = GAME_ITEMS.lines().map(str::trim).filter(|n| !n.is_empty()).collect();
        names.sort_by_cached_key(|n| n.to_lowercase());
        names.dedup();
        names
    })
}

/// The item names of the game client, by `key`. A star weapon ("★ Short Spear") has the key of
/// its plain weapon, which keeps it: the client lists 17 star weapons, none of them is in the
/// game yet (17.10.2026), and with the star's name later in the list a store's plain Short Spear
/// was stored as "★ Short Spear" (Xar'koth-SoulForger, 17.10.2026). The weapons in the NPC price
/// table were safe, [`Prices::game_item`] looks there first; Short Spear and Hora are not in it.
fn game_names() -> &'static HashMap<String, &'static str> {
    static NAMES: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: HashMap<String, &'static str> = HashMap::new();
        for n in GAME_ITEMS.lines().map(str::trim).filter(|n| key(n).len() >= 3) {
            let k = key(n);
            if !(signed(n) && names.get(&k).is_some_and(|other| !signed(other))) {
                names.insert(k, n);
            }
        }
        names
    })
}

/// The pickup line in every language of the client written in Latin letters (`MSI_GET_ITEM` in
/// its `data\msgstringtable_ml.csv`; `#` the amount), with the language its item names are in
/// (see [`lang_names`]). A German client writes "Hochrangiges Zeichen des Felsenzwergs x 1
/// erhalten" (seen live, I-Farm-Everything 17.10.2026); no capture of the others exists. The
/// client's files hold no Portuguese item names; Latin American Spanish takes Spain's.
const PICKUP_LINES: [(&str, &str); 8] = [
    // "You got %s (%d)."
    ("en", r"\W*y\s*o\s*u\s*g\s*o\s*t\s+(.+?)\s*[(\[{]\s*(#)\s*[)\]}]"),
    // "%s x %d erhalten"
    ("de", r"(.+?)\s+[x×]\s*(#)\s+erhalten"),
    // "Obtenu : %s ×%d"
    ("fr", r"\W*obtenu\s*:\s*(.+?)\s*[x×]\s*(#)"),
    // "Has obtenido %s (%d)."
    ("es", r"\W*has\s+obtenido\s+(.+?)\s*[(\[{]\s*(#)\s*[)\]}]"),
    // "Mendapatkan %s (%d)"
    ("id", r"\W*mendapatkan\s+(.+?)\s*[(\[{]\s*(#)\s*[)\]}]"),
    // "%s %d adet elde ettin."
    ("tr", r"(.+?)\s+(#)\s+adet\s+elde\s+ettin"),
    // "%s %d obtido(s)"
    ("pt", r"(.+?)\s+(#)\s+obtido\s*[(\[{]\s*s\s*[)\]}]"),
    // Latin American Spanish: "%s %d obtenidos"
    ("es", r"(.+?)\s+(#)\s+obtenidos"),
];

fn pickup_res() -> &'static [(&'static str, Regex)] {
    static R: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    R.get_or_init(|| {
        PICKUP_LINES.iter().map(|&(lang, p)| (lang, Regex::new(&format!(r"(?i)^{}\s*[.,:;]?\s*$", p.replace('#', "[0-9OoIl]{1,5}"))).unwrap())).collect()
    })
}

/// Parses a pickup line ("You got Fly Wing (1).", a German client's "Flügel einer Fliege x 1
/// erhalten") into the item's English name and the amount (see [`PICKUP_LINES`],
/// [`english_name`]).
pub fn parse_pickup(line: &str) -> Option<(String, u32)> {
    let line = line.trim();
    let (lang, c) = pickup_res().iter().find_map(|(lang, re)| re.captures(line).map(|c| (*lang, c)))?;
    let n: String = c[2].chars().map(|ch| match ch {
        'O' | 'o' => '0',
        'I' | 'l' => '1',
        d => d,
    }).collect();
    let n: u32 = n.parse().ok().filter(|n| *n > 0)?;
    let name = c[1].trim();
    (!name.is_empty()).then(|| (english_name(name, lang), n))
}

/// The English name of an item a pickup line in language `lang` names `name`: in another
/// language the item named so there ([`lang_names`]), else the one whose name there is closest
/// where no other is as close (an OCR slip, see [`fuzzy`]); `name` itself in English, where it
/// is an English name of the game (many names are the same in all languages: "Elunium") and
/// where no item is named so.
fn english_name(name: &str, lang: &str) -> String {
    // A short name of this PC's client: the item's name in the game; also one the OCR read with
    // a slip, where it is no name of the game ("FlyWinq"). Without the list (every client with the
    // game's names) nothing of this.
    let short = crate::kurznamen::get();
    if let Some(full) = short.full(name) {
        return as_in_game(full);
    }
    let k = key(name);
    if !game_names().contains_key(&k) {
        if let Some(full) = short.full_near(name) {
            return as_in_game(full);
        }
    }
    let Some(names) = lang_names(lang).filter(|_| !game_names().contains_key(&k)) else { return name.to_string() };
    names.get(&k).copied().or_else(|| fuzzy(&k, || names.iter().map(|(o, en)| (o.as_str(), *en)))).map_or_else(|| name.to_string(), str::to_string)
}

/// The item names of the client in language `lang` (`assets/roz_items_lang.tsv`, from its
/// `iteminfo_<ll><CC>.lub`), by `key`, each with its English name: only names that tell one
/// item there and are no English name of the game. `None` for English and languages without
/// names of their own.
fn lang_names(lang: &str) -> Option<&'static HashMap<String, &'static str>> {
    static NAMES: OnceLock<HashMap<&'static str, HashMap<String, &'static str>>> = OnceLock::new();
    NAMES
        .get_or_init(|| {
            let mut by: HashMap<&'static str, HashMap<String, Option<&'static str>>> = HashMap::new();
            for l in FOREIGN_ITEMS.lines().filter(|l| !l.starts_with('#')) {
                let mut f = l.split('\t');
                let (Some(en), Some(lang), Some(name)) = (f.next(), f.next(), f.next()) else { continue };
                let k = key(name);
                if k.len() < 3 || game_names().contains_key(&k) {
                    continue;
                }
                let e = by.entry(lang).or_default().entry(k).or_insert(Some(en));
                *e = one_item(*e, en);
            }
            by.into_iter().map(|(lang, names)| (lang, names.into_iter().filter_map(|(k, e)| e.map(|e| (k, e))).collect())).collect()
        })
        .get(lang)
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
///
/// Others pick up only a few items: an autohunt set to pick up cards only (ThisIsNuts!, 3./4.11.
/// 2026: +1 weight at 22:07 and at 23:46, nothing else in 812 kills). Such a character loots,
/// but its inventory does not fill either: it is `rare`, which keeps it from the forecast like
/// one that picks nothing up, and keeps its pickups apart from those of a non-looter.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LootWatch {
    /// The quiet span: when it began and the weight then.
    since: Option<(f64, u32)>,
    /// The last weight read.
    last: Option<(f64, u32)>,
    /// Monsters killed around the character within the span, and when the last one died.
    kills: u64,
    last_kill: Option<f64>,
    /// When it last picked something up while hunting (an item message, or the weight rose),
    /// and when the pickups up to it began (each within `NO_LOOT_SECS` of the one before).
    /// Kept while the autohunt pauses: what its autohunt picks up stays the same.
    looted: Option<f64>,
    burst: Option<f64>,
    /// It picks up only now and then: a pickup came after a quiet span long enough to count as
    /// not looting, and no pickups at a steady pace since.
    rare: bool,
}

/// An item message and the weight read that shows the item, or the items of one kill, come
/// within this many seconds of each other: one pickup.
pub const ONE_PICKUP: f64 = 60.0;

impl LootWatch {
    /// Not hunting (autohunt off, out of the game, another map): nothing is claimed, and the
    /// evidence starts over. What it picked up so far stays (another character: a new watch).
    pub fn reset(&mut self) {
        *self = Self { looted: self.looted, burst: self.burst, rare: self.rare, ..Self::default() };
    }

    /// A weight read while hunting.
    pub fn weight(&mut self, now: f64, cur: u32) {
        if self.last.is_some_and(|(t, w)| cur > w && now - t <= NO_LOOT_GAP) {
            self.picked(now);
        }
        let quiet = self.since.is_some() && self.last.is_some_and(|(t, w)| cur <= w && now - t <= NO_LOOT_GAP);
        if !quiet {
            self.since = Some((now, cur));
            self.kills = 0;
        }
        self.last = Some((now, cur));
    }

    /// An item picked up while farming (a "You got …" line).
    pub fn pickup(&mut self, now: f64) {
        self.picked(now);
        self.since = self.last.map(|(_, w)| (now, w));
        self.kills = 0;
    }

    /// A pickup, before the quiet span starts over: after a span long enough to count as not
    /// looting it picks up only now and then (`rare`), until pickups come at a steady pace again
    /// (one more within `NO_LOOT_SECS`, apart from the same pickup).
    fn picked(&mut self, now: f64) {
        if !self.looted.is_some_and(|t| now - t < NO_LOOT_SECS) {
            self.rare |= self.quiet_long();
            self.burst = Some(now);
        } else if self.burst.is_some_and(|b| now - b > ONE_PICKUP) {
            self.rare = false;
        }
        self.looted = Some(now);
    }

    /// The quiet span covers `NO_LOOT_SECS` of weight reads and `NO_LOOT_KILLS` kills.
    fn quiet_long(&self) -> bool {
        matches!((self.since, self.last), (Some((t0, _)), Some((t1, _))) if t1 - t0 >= NO_LOOT_SECS) && self.kills >= NO_LOOT_KILLS
    }

    /// When it last picked something up while hunting.
    pub fn looted(&self) -> Option<f64> {
        self.looted
    }

    /// Whether it picks up only now and then (see `rare`).
    pub fn rare(&self) -> bool {
        self.rare
    }

    /// Monsters killed around it (its own, or its party's EXP messages).
    pub fn kills(&mut self, now: f64, n: u64) {
        if n > 0 && self.since.is_some() {
            self.kills += n;
            self.last_kill = Some(now);
        }
    }

    /// Whether its inventory does not fill while it hunts: it picks nothing up, or only now and
    /// then (`rare`; `looted` tells the two apart). Nothing up: the quiet span covers
    /// `NO_LOOT_SECS` of weight reads and `NO_LOOT_KILLS` kills, it still hunts, and the weight
    /// fell at least about as much as the potions it drank explain (`pots_per_h`: the weight
    /// they take off per hour, 0 when not known). Potions drunk while the weight stays put mean
    /// loot made up for them.
    pub fn not_looting(&self, now: f64, pots_per_h: f64) -> bool {
        let (Some((t0, w0)), Some((t1, w1))) = (self.since, self.last) else { return false };
        let hunting = self.last_kill.is_some_and(|t| now - t <= NO_LOOT_IDLE);
        if !hunting || now - t1 > NO_LOOT_GAP {
            return false;
        }
        if self.rare {
            return true;
        }
        if t1 - t0 < NO_LOOT_SECS || self.kills < NO_LOOT_KILLS {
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
    fn a_character_that_picks_up_cards_only_loots_now_and_then() {
        // ThisIsNuts! on 3.11.2026: its autohunt picks up cards only. 770 weight, a kill every
        // 30 s, +1 (a card) after 1 h 47 min and after 3 h 26 min, nothing else.
        let cards = |t: f64| 770 + (t >= 6420.0) as u32 + (t >= 12360.0) as u32;
        let mut w = LootWatch::default();
        hunt(&mut w, 0.0, 3000.0, 30.0, cards, &[]);
        assert!(w.not_looting(3000.0, 0.0) && w.looted().is_none(), "nichts aufgehoben gesehen: hebt nichts auf");
        hunt(&mut w, 3008.0, 3480.0, 30.0, cards, &[]);
        assert_eq!(w.looted(), Some(6424.0));
        assert!(w.rare() && w.not_looting(6488.0, 0.0), "die Karte nach langer Ruhe: hebt nur selten auf, das Inventar wird nicht voll");
        // The item message of the same card a few seconds later changes nothing.
        w.pickup(6430.0);
        assert!(w.rare() && w.not_looting(6488.0, 0.0));
        // Autohunt off for two minutes, then on again: the same autohunt, still rare.
        w.reset();
        hunt(&mut w, 6620.0, 5800.0, 30.0, cards, &[]);
        assert!(w.rare() && w.looted() == Some(12364.0) && w.not_looting(12420.0, 0.0));
        // Never before a kill: not hunting, nothing claimed.
        let mut v = LootWatch::default();
        hunt(&mut v, 0.0, 3000.0, 30.0, cards, &[]);
        v.reset();
        v.weight(3100.0, 770);
        assert!(!v.not_looting(3100.0, 0.0));
        // Two cards five minutes apart are pickups at a steady pace: it loots, measured again.
        let mut s = LootWatch::default();
        hunt(&mut s, 0.0, 3000.0, 30.0, |_| 770, &[3000.0]);
        assert!(s.rare());
        hunt(&mut s, 3008.0, 400.0, 30.0, |_| 770, &[3300.0]);
        assert!(!s.rare() && !s.not_looting(3408.0, 0.0));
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
        // Looting switched on: the first rise makes it one that loots now and then, pickups
        // going on for more than a minute a looter again.
        let mut l = LootWatch::default();
        hunt(&mut l, 0.0, 900.0, 5.0, |_| 1500, &[]);
        assert!(l.not_looting(900.0, 0.0) && l.looted().is_none());
        l.weight(908.0, 1501);
        assert!(l.not_looting(908.0, 0.0) && l.rare() && l.looted() == Some(908.0));
        hunt(&mut l, 916.0, 64.0, 5.0, |t| 1501 + ((t - 908.0) / 16.0) as u32, &[]);
        assert!(!l.not_looting(980.0, 0.0) && !l.rare());
        // So does an item message; autohunt going off ends the claim.
        let mut m = LootWatch::default();
        hunt(&mut m, 0.0, 900.0, 5.0, |_| 1500, &[]);
        m.pickup(905.0);
        assert!(m.rare() && m.looted() == Some(905.0));
        hunt(&mut m, 908.0, 90.0, 5.0, |_| 1500, &(0..9).map(|k| 910.0 + k as f64 * 10.0).collect::<Vec<_>>());
        assert!(!m.not_looting(998.0, 0.0) && !m.rare());
        let mut o = LootWatch::default();
        hunt(&mut o, 0.0, 900.0, 5.0, |_| 1500, &[]);
        o.reset();
        assert!(!o.not_looting(900.0, 0.0));
    }

    #[test]
    fn short_names_of_this_pcs_client_are_the_items_they_stand_for() {
        // tools/kurznamen.py shortened the client's names on this PC.
        let _t = crate::kurznamen::trial("BluePot\tBlue Potion\nSubjTeamArmor\tSubjugation Team's Armor\nSubjTeamBoots\tSubjugation Team Boots\nGlad\tGladius\nClockTowerGear\tClock Tower Gear\nFlyWing\tFly Wing\n");
        let mut db = Prices::embedded();
        assert_eq!(db.game_item("BluePot").as_deref(), Some("Blue Potion"));
        assert_eq!(db.exact_game_item("bluepot").as_deref(), Some("Blue Potion"));
        assert!(db.exact("Blue Potion").is_some());
        assert_eq!(db.lookup("BluePot"), db.exact("Blue Potion"), "priced as the item");
        assert!(db.client_item("+7 Glad"));
        assert_eq!(as_in_game("Glad"), "Gladius");
        assert_eq!(parse_pickup("You got BluePot (3)."), Some(("Blue Potion".into(), 3)));
        // Glued only, or read with a slip (the battle log, 22.11.2026): the game's name.
        assert_eq!(parse_pickup("You got ClockTowerGear (1)."), Some(("Clock Tower Gear".into(), 1)));
        assert_eq!(parse_pickup("You got FlyWinq (1)."), Some(("Fly Wing".into(), 1)));
        assert_eq!(parse_pickup("You got FlyVVing (2)."), Some(("Fly Wing".into(), 2)));
        // A short name a window cut: the items whose short names go on so.
        assert_eq!(db.game_items_starting("SubjTeam"), ["Subjugation Team Boots", "Subjugation Team's Armor"]);
        // The game's names are what they were.
        assert_eq!(db.game_item("Blue Potion").as_deref(), Some("Blue Potion"));
        assert_eq!(parse_pickup("You got Fly Wing (1)."), Some(("Fly Wing".into(), 1)));
    }

    #[test]
    fn a_client_with_the_games_names_reads_as_ever() {
        // No list of short names (every PC but the operator's): nothing guessed for a slip.
        assert!(crate::kurznamen::get().is_empty());
        assert_eq!(parse_pickup("You got FlyWinq (1)."), Some(("FlyWinq".into(), 1)));
        assert_eq!(parse_pickup("You got Clock Tower Gear (1)."), Some(("Clock Tower Gear".into(), 1)));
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

    /// The pickup lines of clients in other languages count under the item's English name, which
    /// its price and weight go by.
    #[test]
    fn pickup_lines_of_clients_in_other_languages() {
        let got = |line: &str| parse_pickup(line);
        let item = |name: &str, n: u32| Some((name.to_string(), n));
        // Read so by the OCR in I-Farm-Everything's chat (17.10.2026).
        assert_eq!(got("Hochrangiges Zeichen des Felsenzwergs x 1 erhalten"), item("Advanced Boulder Dwarf Token", 1));
        // A letter off: the one item named nearly so.
        assert_eq!(got("Hochrangiges Zeichen des Felsenzwerqs x 1 erhalten"), item("Advanced Boulder Dwarf Token", 1));
        assert_eq!(got("Zeichen des Felsenzwergs x 2 erhalten."), item("Boulder Dwarf Token", 2));
        assert_eq!(got("Flügel einer Fliege x l erhalten"), item("Fly Wing", 1));
        // The same name in German and English.
        assert_eq!(got("Elunium x 1 erhalten"), item("Elunium", 1));
        // No item of the game: counted as read (no price).
        assert_eq!(got("Qwxzy Bananarama x 1 erhalten"), item("Qwxzy Bananarama", 1));
        assert_eq!(got("Obtenu : Aile de mouche ×3"), item("Fly Wing", 3));
        assert_eq!(got("Obtenu : Pomme x1"), item("Apple", 1));
        assert_eq!(got("Has obtenido Poción roja (2)."), item("Red Potion", 2));
        assert_eq!(got("Erunio 1 obtenidos"), item("Elunium", 1));
        assert_eq!(got("Kırmızı İksir 4 adet elde ettin."), item("Red Potion", 4));
        assert_eq!(got("Mendapatkan Jellopy (1)"), item("Jellopy", 1));
        assert_eq!(got("Jellopy 5 obtido(s)"), item("Jellopy", 5));
        // Other lines of a German client's chat (I-Farm-Everything, 17.10.2026) are none.
        for line in [
            "3066' EXP erhalten.",
            "579' Job-EXP erhalten.",
            "[Rpm**] hat '[Kostüm] Hörner des Major Uros (Gebunden)' von [Minorous] erhalten.",
            "von Knechtus_Maximus Segen-Status aufgehoben.",
            "1.000 Zeny erhalten",
            "Obtenu : 3 objets",
        ] {
            assert_eq!(got(line), None, "{line}");
        }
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
    fn names_with_slips_of_the_ocr() {
        let mut p = Prices::embedded();
        // "rn" read for "m" (17916_panel.png).
        // The NPC table spells this costume without brackets; the same item (the same key), as
        // the client spells it.
        assert_eq!(p.game_item("[Costurne] Ternari Candy Hair").as_deref(), Some("[Costume] Temari Candy Hair"));
        // A thin letter lost: only the one item it gives, only for names of five letters and more.
        assert_eq!(p.game_item("Muffer"), None, "too far for the fuzzy match");
        assert_eq!(p.game_item_thin("Muffer").as_deref(), Some("Muffler"));
        assert_eq!(p.game_item_thin("Bade"), None);
        assert_eq!(p.game_item_thin("Qwxzyz"), None);
        assert_eq!(with_a_thin_letter("ab").collect::<Vec<_>>(), ["lab", "iab", "alb", "aib", "abl", "abi"]);
        // "tl" read for "h" (20418_panel.png).
        assert_eq!(p.game_item("Hair Brustl").as_deref(), Some("Hair Brush"));
        // The letter pairs merge only these names of the game that the look-alikes keep apart.
        // An OCR'd name that is two of them names neither.
        let mut by_merged: HashMap<String, Vec<&String>> = HashMap::new();
        for k in game_names().keys().chain(p.by_key.keys()) {
            by_merged.entry(merged(k)).or_default().push(k);
        }
        let mut together: Vec<Vec<&str>> = by_merged
            .values()
            .filter(|ks| ks.iter().any(|k| loose(k) != loose(ks[0])))
            .map(|ks| {
                let mut ks: Vec<&str> = ks.iter().map(|k| k.as_str()).collect();
                ks.sort_unstable();
                ks.dedup();
                ks
            })
            .collect();
        together.sort();
        assert_eq!(together, TOGETHER);
    }

    /// The names of the game [`merged`] makes one (see `names_with_slips_of_the_ocr`).
    const TOGETHER: &[&[&str]] = &[&["yam", "yarn"]];

    #[test]
    fn look_alikes_inside_the_letter_pairs() {
        let mut p = Prices::embedded();
        // The "l" of a "tl" read as an I or a 1: the item, the "tl" being no "h" read wrong.
        for (read, item) in [("Empty BottIe", "Empty Bottle"), ("Empty Bott1e", "Empty Bottle"), ("Acid BottIe", "Acid Bottle"), ("Bott1e Grenade", "Bottle Grenade"), ("Mant1e", "Mantle")] {
            assert_eq!(p.lookup(read).map(|x| x.0).as_deref(), Some(item), "{read}");
        }
        assert_eq!(p.game_item("Nordfeld MantIe").as_deref(), Some("Nordfeld Mantle"));
        // So for every item of the price table with a "tl" (none of them lost).
        let names: Vec<String> = p.by_key.values().map(|v| v.0.clone()).filter(|n| n.contains("tl")).collect();
        assert!(names.len() > 300, "{}", names.len());
        for (i, n) in names.iter().enumerate() {
            let read = n.replacen("tl", if i % 2 == 0 { "tI" } else { "t1" }, 1);
            assert_eq!(p.lookup(&read).map(|x| key(&x.0)), Some(key(n)), "{read}");
        }
    }

    #[test]
    fn a_merged_letter_pair_before_a_letter_more_or_less() {
        let mut p = Prices::embedded();
        // With the "h" read as "tl" the name is Helm of Faith's: Helm of Faith II, a letter off
        // with the look-alikes merged ("tl" for "I", "I" left over), is not the one.
        assert_eq!(p.lookup("Helm of Faittl (Summoner)").map(|x| x.0).as_deref(), Some("Helm of Faith (Summoner)"));
        // Only the NPC list has these helms: no item of the game's windows.
        assert_eq!(p.game_item("Helm of Faittl (Summoner)"), None);
        // "rn" read for "m": Capricorn Diadem, not Capricon Diadem.
        assert_eq!(p.lookup("Capricom Diadem").map(|x| x.0).as_deref(), Some("Capricorn Diadem"));
    }

    #[test]
    fn a_name_as_close_to_two_items_names_neither() {
        let mut p = Prices::embedded();
        // "I" and "1" look alike: the table has both Blue 1 Card and Blue I Card. Spelled right,
        // each is itself; read with a slip that leaves both as close, neither (which one the
        // lookup took was the order of a hash map, run by run).
        assert_eq!(p.lookup("Blue 1 Card").map(|x| x.0).as_deref(), Some("Blue 1 Card"));
        assert_eq!(p.lookup("Blue I Card").map(|x| x.0).as_deref(), Some("Blue I Card"));
        assert_eq!(p.lookup("BIue 1 Card"), None);
        assert_eq!(p.lookup("Lucky Silvervlne Fruit Box III(10)"), None, "III(10) or II(110)");
        assert_eq!(p.game_item("BIue 1 Card"), None);
        // One item that close: that one.
        assert_eq!(p.lookup("Jel1opy").map(|x| x.0).as_deref(), Some("Jellopy"));
    }

    #[test]
    fn a_slip_as_close_to_two_items_names_neither() {
        let mut p = Prices::embedded();
        assert_eq!(p.game_item("Armor +8 Refinement Guarantee Ticket").as_deref(), Some("Armor +8 Refinement Guarantee Ticket"));
        // "+B": as far from +5, +6, … +9 (and +18): none of them.
        assert_eq!(p.game_item("Armor +B Refinement Guarantee Ticket"), None);
        assert_eq!(p.game_item("Armor +B Refinement Guarantee Ticket"), None, "the same from the cache");
        // One slip, one item that close: that one.
        assert_eq!(p.game_item("Nordfeld Soldier's Arrnor").as_deref(), Some("Nordfeld Soldier's Armor"));
        assert_eq!(p.game_item("Hill Patrol Boats").as_deref(), Some("Hill Patrol Boots"));
    }

    #[test]
    fn names_cut_short_and_the_star_in_front() {
        let mut p = Prices::embedded();
        // 8569_panel.png: "+7 Double Bloody Fatal Boulder Stil...": the game's "★ Stiletto Forging
        // Token" would show its star in front.
        assert_eq!(p.game_item_starting("Stil").as_deref(), Some("Stiletto"));
        assert_eq!(p.game_item_starting("Chai"), None, "Chain or Chain Mail");
        assert_eq!(p.game_item_starting("★ Stiletto Forg").as_deref(), Some("★ Stiletto Forging Token"));
        assert_eq!(p.game_item_starting("Nordfeld Mant").as_deref(), Some("Nordfeld Mantle"));
        // 10001_panel.png: "Athletic Subjugation Team..." is the start of four items' names in
        // the client (the NPC list's "Subjugation Team's Boots" is none of the client's).
        assert_eq!(p.game_item_starting("Subjugation Team"), None);
        assert_eq!(p.game_items_starting("Subjugation Team"), ["Subjugation Team Boots", "Subjugation Team's Armor", "Subjugation Team's Ring", "Subjugation Team's Shoulder Belt"]);
        assert!(p.client_item("+9 Subjugation Team's Armor") && p.client_item("Subjugation Team Boots") && !p.client_item("Subjugation Team's Boots"));
        assert_eq!(p.game_items_starting("Subjugation Team's Ar"), ["Subjugation Team's Armor"]);
        // The whole name, cut before its slots ("Subjugation Team's Armor [1]").
        assert_eq!(p.items_cut_from("Subjugation Team's Armor"), ["Subjugation Team's Armor"]);
        assert_eq!(p.items_cut_from("Subjugation Team's Ar"), ["Subjugation Team's Armor"]);
        assert!(p.game_items_starting("Sub").is_empty(), "too short to tell");
    }

    #[test]
    fn a_plain_weapon_is_never_its_star_weapon() {
        let mut p = Prices::embedded();
        // Xar'koth-SoulForger's Short Spear (17.10.2026) was stored as "★ Short Spear": the
        // client's star weapon came later in its list and took the plain one's key.
        for n in ["Short Spear", "Hora", "Stiletto"] {
            assert_eq!(p.game_item(n).as_deref(), Some(n));
            assert_eq!(p.exact_game_item(n).as_deref(), Some(n));
            assert!(p.client_item(n), "{n}");
        }
        assert_eq!(p.game_item("Short Spcar").as_deref(), Some("Short Spear"));
        // Every star weapon of the client: its name without the star is the plain weapon.
        for star in GAME_ITEMS.lines().map(str::trim).filter(|n| n.starts_with('★') && !n.ends_with(" Token")) {
            let plain = star.trim_start_matches('★').trim();
            assert_eq!(p.game_item(plain).as_deref(), Some(plain), "{star}");
        }
        assert_eq!(p.game_item_starting("★ Short Spear Craf").as_deref(), Some("★ Short Spear Crafting Token"));
        // The other languages of the client: the plain weapon, not none of the two.
        for (n, en) in [("Kurzer Speer", "Short Spear"), ("Lance courte", "Short Spear"), ("Kısa Mızrak", "Short Spear"), ("Stilett", "Stiletto"), ("Estilete", "Stiletto")] {
            assert_eq!(p.foreign_item(n).as_deref(), Some(en), "{n}");
        }
    }

    /// The client's Hunter’s Cape (patch of 29.10.2026, its apostrophe a typographic one) is
    /// itself, read with any apostrophe or none; up to 1.3.274 the client's list here lacked it,
    /// and the market took the NPC list's "Hunter's Cap", a letter off, which Ragnarok Zero does
    /// not have. A name only that list has is no item of the market now; the loot keeps the list.
    #[test]
    fn items_of_the_client_only_never_one_of_the_npc_list_alone() {
        let mut p = Prices::embedded();
        for read in ["Hunter’s Cape", "Hunter's Cape", "Hunters Cape", "Hunter`s Cape", "Hunter's Cap"] {
            assert_eq!(p.game_item(read).as_deref(), Some("Hunter’s Cape"), "{read}");
        }
        assert_eq!(p.exact_game_item("Hunter's Cape").as_deref(), Some("Hunter’s Cape"));
        assert_eq!(p.exact_game_item("Hunter's Cap"), None, "no item of the game");
        assert_eq!(p.game_item("General's Cape").as_deref(), Some("General’s Cape"));
        assert_eq!(p.items_cut_from("Hunter’s Ca"), ["Hunter’s Cape"]);
        assert!(p.client_item("+7 Hunter's Cape") && !p.client_item("Hunter's Cap"));
        assert!(p.lookup("Hunter's Cap").is_some(), "the loot's list");
        // Every name the market takes is the client's: also for a slip close to one only the NPC
        // list has ("Mystery Wing", "Elemental Converter").
        for read in ["Mystery Wing", "Mystery Wlng", "Elemental Converter", "Concentration I", "Failed Engine"] {
            assert!(p.game_item(read).is_none_or(|n| p.client_item(&n)), "{read}");
            assert_eq!(p.exact_game_item(read), None, "{read}");
        }
        // New items of the patches up to 06.11.2026 are themselves, not the older ones beside them.
        for n in ["Budget Pack II", "Mid Powder", "[Event] CM Reward Box II", "Fashion Connoisseur Pack II", "[Costume] Ghost Bat"] {
            assert_eq!(p.game_item(n).as_deref(), Some(n));
        }
        assert_eq!(p.game_item("Costume Ghost Bat").as_deref(), Some("[Costume] Ghost Bat"));
    }

    /// The market names an item as the game's windows show it, not as the NPC price table from
    /// rAthena spells it: up to 1.3.234 the Exchange Stones of the Costume Enchant Master went in
    /// as "VIT Exchange Stone(Lower)" (97 offers on 22.10.2026), costumes as "Costume Pig Nose".
    /// The loot keeps the table's names, which its values go by.
    #[test]
    fn market_names_as_the_client_spells_them() {
        let mut p = Prices::embedded();
        for (read, game) in [
            ("VIT Exchange Stone(Lower)", "VIT Exchange Stone (Lower)"),
            ("VIT Exchange Stone (Lower)", "VIT Exchange Stone (Lower)"),
            ("DEX Exchange Stone(Middle)", "DEX Exchange Stone (Middle)"),
            ("Costume Pig Nose", "[Costume] Pig Nose"),
            ("[Costume] Pig Nose", "[Costume] Pig Nose"),
            ("Tri Joint Card", "Tri-Joint Card"),
            ("Def Stone(Middle)", "DEF Stone (Middle)"),
        ] {
            assert_eq!(p.game_item(read).as_deref(), Some(game), "{read}");
            assert_eq!(p.exact_game_item(read).as_deref(), Some(game), "{read}");
        }
        // An OCR slip in it, a thin letter lost.
        assert_eq!(p.game_item("VIT Exchange Stone(Lowor)").as_deref(), Some("VIT Exchange Stone (Lower)"));
        assert_eq!(p.game_item_thin("Tr-Joint Card").as_deref(), Some("Tri-Joint Card"));
        assert_eq!(p.lookup("Tri-Joint Card").map(|x| x.0).as_deref(), Some("Tri Joint Card"), "the loot's name");
        // Every name of the table is the client's where the client has one with its letters.
        for name in TABLE.lines().filter_map(|l| l.split_once('\t')).map(|(n, _)| n) {
            let g = as_in_game(name);
            assert_eq!(key(&g), key(name), "{name}");
            if game_names().contains_key(&key(name)) && !signed(game_names()[&key(name)]) {
                assert!(GAME_ITEMS.lines().any(|l| l.trim() == g), "{name} -> {g}");
            }
        }
    }

    #[test]
    fn readings_must_agree() {
        let r = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(vote_pickup(&r(&["You got Fly Wing (1).", "You got Fly Wlng (1).", "You got Fly Wing (1)."])), Some(("Fly Wing".into(), 1)));
        assert_eq!(vote_pickup(&r(&["You got Fly Wing (1).", "577' EXP received", "577' EXP received"])), None);
    }
}
