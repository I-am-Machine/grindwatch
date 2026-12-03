//! The names of the game's maps, as the client shows them (`assets/roz_maps.tsv`, written by
//! `tools/map_names.py` from the client's mapInfo tables), and the name a read stands for.
//!
//! The name field under the minimap shows about 16 characters ("Prontera Market S" for Prontera
//! Market Street, "Northern Cave Lu"), and OCR slips now and then ("Wrontera Market"). `canonical`
//! takes such a read to the map's full name, and only when exactly one map fits: a price or a
//! hunt must never land on a wrong map.
//!
//! A client in another language shows the map in it ("Sograt-Wüste", "Rue du marché de
//! Prontera"; `assets/roz_maps_lang.tsv`, from the same tool), and the read keeps only the
//! letters of ASCII ("Sograt-W ste", `hud::clean_map_name`). Such a read stands for the map's
//! English name too, the one the market server and the logs keep. The box read from its pixels
//! (`hud::read_map_label`) keeps the letters and the client's cut ("Nordfeld-Höhle 2....") and
//! takes the same way.
//!
//! Several fields share one name: "Prontera Field" is each of prt_fild00 to prt_fild11. Only the
//! minimap tells them apart (`maptex::Bank::field`), and Grindwatch then names the field with
//! its code: "Prontera Field (prt_fild08)" (`with_field`), a name `canonical` keeps as it is.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const TABLE: &str = include_str!("../assets/roz_maps.tsv");
/// The same maps under their names in the client's other languages: code, language, name.
const OTHER_LANGUAGES: &str = include_str!("../assets/roz_maps_lang.tsv");

/// A name read shorter than this is no basis for completing it.
const MIN_PREFIX: usize = 6;

struct Maps {
    /// Every English name once, with its key (`key`) and its kind (village, field, dungeon, ...).
    names: Vec<(String, &'static str, &'static str)>,
    by_key: HashMap<String, usize>,
    /// Every name the client shows, in any of its languages, by its key, with the English names
    /// (indexes into `names`) it stands for: more than one when maps share a name in a language
    /// ("Westhöhle Karu" is West Cave Karu and Western Cave Karu).
    shown: Vec<(String, Vec<usize>)>,
    by_shown: HashMap<String, usize>,
    /// Every map code, with its English name (an index into `names`).
    by_code: HashMap<&'static str, usize>,
    /// For every name (an index into `names`), the name of its map (`place`): itself, or the
    /// other English name of a map the client shows under two.
    place: Vec<usize>,
}

fn maps() -> &'static Maps {
    static M: OnceLock<Maps> = OnceLock::new();
    M.get_or_init(|| Maps::new(TABLE, OTHER_LANGUAGES))
}

impl Maps {
    /// The maps of `table` (code, English name, kind) with their names in `other` (code,
    /// language, name).
    fn new(table: &'static str, other: &'static str) -> Maps {
        let mut m = Maps { names: Vec::new(), by_key: HashMap::new(), shown: Vec::new(), by_shown: HashMap::new(), by_code: HashMap::new(), place: Vec::new() };
        let mut by_code: HashMap<&'static str, usize> = HashMap::new();
        for line in table.lines().filter(|l| !l.starts_with('#')) {
            let mut f = line.split('\t');
            let (Some(code), Some(name)) = (f.next(), f.next()) else { continue };
            let kind = f.next().unwrap_or("").trim();
            let k = key(name);
            match m.by_key.get(&k) {
                // The same name for several codes (instances, variants): one entry, a known kind.
                Some(&i) => {
                    if m.names[i].2.is_empty() {
                        m.names[i].2 = kind;
                    }
                    by_code.insert(code.trim(), i);
                }
                None if !k.is_empty() => {
                    by_code.insert(code.trim(), m.names.len());
                    m.by_key.insert(k.clone(), m.names.len());
                    m.names.push((k, name.trim(), kind));
                }
                None => {}
            }
        }
        for i in 0..m.names.len() {
            let k = m.names[i].0.clone();
            m.show(k, i);
        }
        for line in other.lines().filter(|l| !l.starts_with('#')) {
            let mut f = line.split('\t');
            let (Some(code), Some(_lang), Some(name)) = (f.next(), f.next(), f.next()) else { continue };
            let Some(&i) = by_code.get(code.trim()) else { continue };
            // As the read keeps it ("Sograt-W ste"), and as an OCR that knows no "ü" reads it.
            // Not where that is the English name of another map: the game's own language goes
            // first, and its reads stay what they were ("Prontera", not Turkish "Prontera - İç"
            // for Inside Prontera; Thai "West Cave Karu" for Western Cave Karu).
            for k in [key(name), key(&plain_letters(name))] {
                if m.by_key.get(&k).is_none_or(|&e| e == i) {
                    m.show(k, i);
                }
            }
        }
        m.place = m.places(&by_code, other);
        m.by_code = by_code;
        m
    }

    /// The name of each name's map (`place`). Two English names are one map when every other
    /// language of the client names a code of each alike (a code without a name of its own in
    /// a language shows the English one there, as the Thai client does; the French client names
    /// some of Culvert 1F's copies "Égouts – SS1", others "Égouts – Sous-sol 1"). Of the two,
    /// the map keeps the name of its one original code (beach_dun3 "East Cave Mao"), not the one
    /// of its channel copies (bea_d03_a to _z "Eastern Cave Mao"), whose picture is the
    /// original's.
    fn places(&self, by_code: &HashMap<&'static str, usize>, other: &'static str) -> Vec<usize> {
        let mut own: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
        let mut langs = std::collections::BTreeSet::new();
        for line in other.lines().filter(|l| !l.starts_with('#')) {
            let mut f = line.split('\t');
            let (Some(code), Some(lang), Some(name)) = (f.next(), f.next(), f.next()) else { continue };
            own.entry(code.trim()).or_default().insert(lang.trim(), name.trim());
            langs.insert(lang.trim());
        }
        let mut place: Vec<usize> = (0..self.names.len()).collect();
        if langs.is_empty() {
            return place;
        }
        // The English names of the codes shown alike in all other languages, and how many codes
        // each name has.
        let mut alike: HashMap<Vec<&str>, Vec<usize>> = HashMap::new();
        let mut count = vec![0usize; self.names.len()];
        for (code, &i) in by_code {
            let shown: Vec<&str> = langs.iter().map(|l| own.get(code).and_then(|o| o.get(l)).copied().unwrap_or(self.names[i].1)).collect();
            let names = alike.entry(shown).or_default();
            if !names.contains(&i) {
                names.push(i);
            }
            count[i] += 1;
        }
        for names in alike.values().filter(|n| n.len() > 1) {
            let fewest = names.iter().map(|&i| count[i]).min().unwrap_or(0);
            if let [original] = names.iter().copied().filter(|&i| count[i] == fewest).collect::<Vec<_>>()[..] {
                for &i in names {
                    place[i] = original;
                }
            }
        }
        place
    }

    /// The client shows the map `names[i]` under a name with key `k`.
    fn show(&mut self, k: String, i: usize) {
        if k.is_empty() {
            return;
        }
        match self.by_shown.get(&k) {
            Some(&s) if !self.shown[s].1.contains(&i) => self.shown[s].1.push(i),
            Some(_) => {}
            None => {
                self.by_shown.insert(k.clone(), self.shown.len());
                self.shown.push((k, vec![i]));
            }
        }
    }
}

/// The name with its accented letters as the plain ones: "Sograt-Wüste" → "Sograt-Wuste",
/// "Prontera-Marktstraße" → "Prontera-Marktstrasse". Other letters outside ASCII stay.
fn plain_letters(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => "a".to_string(),
            'ç' | 'Ç' => "c".to_string(),
            'è' | 'é' | 'ê' | 'ë' | 'É' => "e".to_string(),
            'ì' | 'í' | 'î' | 'ï' | 'ı' | 'Î' | 'İ' => "i".to_string(),
            'ñ' => "n".to_string(),
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => "o".to_string(),
            'ù' | 'ú' | 'û' | 'ü' => "u".to_string(),
            'ğ' => "g".to_string(),
            'ş' | 'Ş' => "s".to_string(),
            'ß' => "ss".to_string(),
            c => c.to_string(),
        })
        .collect()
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

/// The English name the client shows for the map `code`: "prt_fild08" → "Prontera Field".
pub fn name_of_code(code: &str) -> Option<&'static str> {
    maps().by_code.get(code).map(|&i| maps().names[i].1)
}

/// The name Grindwatch keeps for the map the client shows under the English name `name`: the
/// name itself, but for a map the client shows under two English names the original's. Comodo's
/// caves and Prontera's sewer are each one map whose channel copies (bea_d03_a to _z, prt_d01_a
/// ...) the English client names otherwise: "Eastern Cave Mao" is East Cave Mao, "West Cave
/// Karu" Western Cave Karu, "Culvert 1F" Sewer Tunnel 1F. They share the original's minimap
/// picture, and every other language names them alike ("Osthöhle: Mao"). `None` for a name of
/// no map.
pub fn place(name: &str) -> Option<&'static str> {
    let m = maps();
    m.by_key.get(&key(name)).map(|&i| m.names[m.place[i]].1)
}

/// The name of one field among several of one name: "Prontera Field (prt_fild08)".
pub fn with_field(name: &str, code: &str) -> String {
    format!("{name} ({code})")
}

/// A name and the code of its field, if it names one: "Prontera Field (prt_fild08)" →
/// ("Prontera Field", Some("prt_fild08")), "Prontera Field" → ("Prontera Field", None). Only a
/// code of the game counts: "Payon Cave 4F (Abandoned Village)" is a name as it is.
pub fn split_field(name: &str) -> (&str, Option<&str>) {
    let code = name.strip_suffix(')').and_then(|n| n.rsplit_once(" (")).filter(|(base, code)| !base.trim().is_empty() && name_of_code(code).is_some());
    match code {
        Some((base, code)) => (base, Some(code)),
        None => (name, None),
    }
}

/// The name without the code of its field: "Prontera Field (prt_fild08)" → "Prontera Field".
pub fn base(name: &str) -> &str {
    split_field(name).0
}

/// Whether `new` is `old` with its field told: "Prontera Field" → "Prontera Field
/// (prt_fild08)". The character stays where it was; only the name got more exact.
pub fn refines(old: &str, new: &str) -> bool {
    match (split_field(old), split_field(new)) {
        ((old, None), (new, Some(_))) => key(old) == key(new) || canonical(old).is_some_and(|o| key(&o) == key(new)),
        _ => false,
    }
}

/// Lower case, ASCII letters and digits, single spaces: "Morroc, the Desert City" → "morroc the
/// desert city". Other letters part words as the read does: "Sograt-Wüste" → "sograt w ste".
fn key(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' })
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

/// The full (English) name of the map `read` stands for: the same name (case and signs aside),
/// in any language of the client, else the one map whose name it is the start of (cut off by the
/// field), else the one map whose name starts with it but for an OCR slip or two. `None` when
/// nothing fits or several maps would. A field named with its code ("Prontera Field
/// (prt_fild08)", `with_field`) stays as it is when the code is one of that map.
pub fn canonical(read: &str) -> Option<String> {
    // The market reading asks for the same few names at every scan, the server for every row.
    static SEEN: std::sync::Mutex<Option<HashMap<String, Option<String>>>> = std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashMap::new);
    if let Some(full) = seen.get(read) {
        return full.clone();
    }
    if seen.len() >= 1000 {
        seen.clear();
    }
    let full = maps().canonical(read);
    seen.insert(read.to_string(), full.clone());
    full
}

impl Maps {
    fn canonical(&self, read: &str) -> Option<String> {
        if let (base, Some(code)) = split_field(read.trim()) {
            let full = self.canonical(base)?;
            let own = self.by_code.get(code).map(|&i| self.names[i].1);
            return (own == Some(full.as_str())).then(|| with_field(&full, code));
        }
        let m = self;
        let r = key(read.trim_end_matches(['.', '…', ' ']));
        if r.is_empty() {
            return None;
        }
        // The map all `hits` (indexes into `shown`) stand for, if it is one: the German
        // "Osthöhle: Mao" is East Cave Mao and Eastern Cave Mao, one map (`place`).
        let only = |hits: &mut dyn Iterator<Item = usize>| -> Option<String> {
            let mut maps: Vec<usize> = hits.flat_map(|s| m.shown[s].1.iter().copied()).collect();
            maps.sort_unstable();
            maps.dedup();
            let mut places: Vec<usize> = maps.iter().map(|&i| m.place[i]).collect();
            places.sort_unstable();
            places.dedup();
            match (maps.as_slice(), places.as_slice()) {
                ([i], _) | (_, [i]) => Some(m.names[*i].1.to_string()),
                _ => None,
            }
        };
        // The English names first, the game's own language: what an English client's read
        // stood for, it still stands for.
        if let Some(&i) = m.by_key.get(&r) {
            return Some(m.names[i].1.to_string());
        }
        if r.chars().count() < MIN_PREFIX {
            return None;
        }
        // Cut off: the names it starts, English ones first.
        let english: Vec<usize> = (0..m.names.len()).filter(|&i| m.names[i].0.starts_with(&r)).collect();
        match english.as_slice() {
            [i] => return Some(m.names[*i].1.to_string()),
            [_, _, ..] => return None,
            [] => {}
        }
        let starts: Vec<usize> = (0..m.shown.len()).filter(|&s| m.shown[s].0.starts_with(&r)).collect();
        if !starts.is_empty() {
            return only(&mut starts.into_iter());
        }
        // Misread: the names whose start (as long as the read) is a slip or two away; only the
        // closest count, and only when one map is closest.
        let len = r.chars().count();
        let allowed = slips(len);
        if allowed == 0 {
            return None;
        }
        let mut best: Vec<(usize, usize)> = Vec::new();
        for (s, (k, _)) in m.shown.iter().enumerate() {
            let head: String = k.chars().take(len).collect();
            // A whole name shorter than the read compares as a whole.
            let d = strsim::levenshtein(&r, &head);
            if d <= allowed {
                best.push((d, s));
            }
        }
        let min = best.iter().map(|b| b.0).min()?;
        only(&mut best.into_iter().filter(|b| b.0 == min).map(|b| b.1))
    }
}

/// The full English name of a map, if `name` is one (case and signs aside): "sograt desert" →
/// "Sograt Desert". Unlike `canonical` it never completes, corrects or translates.
pub fn full_name(name: &str) -> Option<String> {
    let (name, code) = split_field(name);
    let full = maps().by_key.get(&key(name)).map(|&i| maps().names[i].1)?;
    match code {
        Some(c) => (name_of_code(c) == Some(full)).then(|| with_field(full, c)),
        None => Some(full.to_string()),
    }
}

/// The kind of a map by its full name: "village", "field", "dungeon", "siege", "noname" or ""
/// (unknown, or not said in the client).
pub fn kind(name: &str) -> &'static str {
    maps().by_key.get(&key(base(name))).map_or("", |&i| maps().names[i].2)
}

/// Whether the map `name` (a read, slips and all) belongs to the War of Emperium: its 20 castles
/// and the 3 guild realms around them (kind "siege" in the client's table).
pub fn is_siege(name: &str) -> bool {
    canonical(name).is_some_and(|full| kind(&full) == "siege")
}

/// Whether the map is a town (Prontera, Prontera Market Street, Morroc, ...).
pub fn is_town(name: &str) -> bool {
    kind(name) == "village"
}

/// Whether nobody hunts on the map `name` (a confirmed read, slips and all: "Pronteva Market
/// S"): a town (`is_town`), or a map of the client without a kind (the insides of the towns,
/// job change rooms, the prison; no monster of `roz_monsters.tsv` spawns on any of them), but
/// no instance: the client counts the Nordfeld Defense Battle (1@nraid), fought in, among its
/// towns.
pub fn no_hunting(name: &str) -> bool {
    static INSTANCED: OnceLock<HashSet<&'static str>> = OnceLock::new();
    let instanced = INSTANCED.get_or_init(|| codes().filter(|(c, _)| c.contains('@')).map(|(_, n)| n).collect());
    canonical(name).is_some_and(|full| matches!(kind(&full), "village" | "") && !instanced.contains(base(&full)))
}

/// The maps the client's navigation knows (`assets/roz_navi_maps.tsv`, written by
/// `tools/navi_maps.py`: the maps in both of its lists in data.grf): code, width and height in
/// cells.
const NAVI_TABLE: &str = include_str!("../assets/roz_navi_maps.tsv");

struct Navi {
    /// Every map of the navigation by its code, with its size in cells.
    size: HashMap<&'static str, (u16, u16)>,
    /// The codes of the navigation's maps by the key of their English name.
    by_name: HashMap<String, Vec<&'static str>>,
}

fn navi() -> &'static Navi {
    static N: OnceLock<Navi> = OnceLock::new();
    N.get_or_init(|| {
        let size: HashMap<&'static str, (u16, u16)> = NAVI_TABLE
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let mut f = l.split('\t');
                Some((f.next()?.trim(), (f.next()?.trim().parse().ok()?, f.next()?.trim().parse().ok()?)))
            })
            .collect();
        let mut by_name: HashMap<String, Vec<&'static str>> = HashMap::new();
        for (code, name) in codes().filter(|(c, _)| size.contains_key(c)) {
            let codes = by_name.entry(key(name)).or_default();
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        Navi { size, by_name }
    })
}

/// The code the game's /navi takes for the map `name` ("Prontera Market Street" → "prt_mk_g1"):
/// the field's own code where the name tells it ("Prontera Field (prt_fild08)"), else the one
/// code of that name the client's navigation knows and the server runs ("prt_mk_g1", not
/// "prt_mk" and "prt_mk_g2", see tools/navi_maps.py). `None` where it knows none of them, or
/// several: a bare "Prontera Field" is any of twelve fields.
pub fn navi_code(name: &str) -> Option<&'static str> {
    let full = full_name(name)?;
    let n = navi();
    match split_field(&full) {
        (_, Some(code)) => n.size.get_key_value(code).map(|(c, _)| *c),
        (base, None) => match n.by_name.get(&key(base))?.as_slice() {
            [code] => Some(*code),
            _ => None,
        },
    }
}

/// The game's command that guides a character to the cell (`x`, `y`) of the map `name`:
/// "/navi prt_mk_g1 152/87" (the client's help: "/navi prontera 100/100 -> Map name, 100/100").
/// `None` where /navi knows no code for the map (`navi_code`) or the cell lies outside it.
pub fn navi_command(name: &str, x: u16, y: u16) -> Option<String> {
    let code = navi_code(name)?;
    let (w, h) = navi().size[code];
    (x < w && y < h).then(|| format!("/navi {code} {x}/{y}"))
}

/// The channels of the maps (`tools/channels.py`, from the client's resnametable.txt): Ragnarok
/// Zero Global runs most fields and dungeons as six channels a, b, c, d, y and z besides the
/// original map, each a map of its own code ("alde_d04_b" for "alde_dun04"). They look and are
/// named alike; nothing on the screen tells which one a character is on.
const CHANNEL_TABLE: &str = include_str!("../assets/roz_channels.tsv");

struct Channels {
    /// The map of every channel ("alde_d04_b" → "alde_dun04").
    base: HashMap<&'static str, &'static str>,
    /// A map's channels by their letter, in the order of the letters.
    of: HashMap<&'static str, Vec<(char, &'static str)>>,
}

fn channels() -> &'static Channels {
    static C: OnceLock<Channels> = OnceLock::new();
    C.get_or_init(|| {
        let mut c = Channels { base: HashMap::new(), of: HashMap::new() };
        for line in CHANNEL_TABLE.lines().filter(|l| !l.starts_with('#')) {
            let mut f = line.split('\t');
            let (Some(base), Some(list)) = (f.next().map(str::trim), f.next()) else { continue };
            let mut of: Vec<(char, &'static str)> = list.split_whitespace().filter_map(|code| Some((code.chars().last()?, code))).collect();
            of.sort();
            for (_, code) in &of {
                c.base.insert(*code, base);
            }
            c.of.insert(base, of);
        }
        c
    })
}

/// The map a channel belongs to ("alde_d04_b" → "alde_dun04"); any other code as it is.
pub fn base_code(code: &str) -> &str {
    channels().base.get(code).copied().unwrap_or(code)
}

/// The channels of the map `code` (or of the map of a channel) by their letter: `[('a',
/// "alde_d04_a"), ..]`, none for a map without channels.
pub fn channels_of(code: &str) -> &'static [(char, &'static str)] {
    channels().of.get(base_code(code)).map_or(&[], Vec::as_slice)
}

/// The one map a shown name stands for, by its code, channels counted as their map ("Clock Tower
/// B4F" → "alde_dun04"; "Prontera Field (prt_fild08)" → "prt_fild08"). `None` for a name of
/// several maps ("Prontera Field") or none.
pub fn map_code(name: &str) -> Option<&'static str> {
    let full = full_name(name)?;
    let (shown, field) = split_field(&full);
    let mut maps: Vec<&'static str> = match field {
        Some(code) => codes().filter(|(c, _)| *c == code).map(|(c, _)| base_code(c)).collect(),
        None => {
            let k = key(shown);
            codes().filter(|(_, n)| key(n) == k).map(|(c, _)| base_code(c)).collect()
        }
    };
    maps.sort_unstable();
    maps.dedup();
    match maps.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// The size in cells of the map `code` (a channel: of its map), where the game's navigation
/// knows it.
pub fn navi_size(code: &str) -> Option<(u16, u16)> {
    navi().size.get(base_code(code)).copied()
}

/// The floor of the map named `name` that the minimap drew at `side` cells (the arrow's measure,
/// `minimap::map_side`; sizes agree within `agree` of the navigation's), where the name stands
/// for another floor: "Clock Tower 1F" measured at 320 cells is "Clock Tower B1F" (alde_dun01,
/// 320), not 1F (c_tower1, 400). Up to 1.3.322 the tracker took B1F for "1F" read with a slip (see
/// `same_map`), and a mini boss mark saved then still carries the floor above (HolyMorningStar's
/// Sieglouse, 29.11.2026): no character's map was that any more, so its ring and card line stayed
/// away. Only the letters before a floor's number may differ; `None` where the name fits the
/// size, or not exactly one other floor does.
pub fn floor_by_size(name: &str, side: f32, agree: f32) -> Option<&'static str> {
    let (shown, field) = split_field(name);
    if field.is_some() {
        return None;
    }
    let fits = |n: &str| map_code(n).and_then(navi_size).filter(|(w, h)| w == h).is_some_and(|(w, _)| (side - f32::from(w)).abs() <= agree * f32::from(w));
    if fits(shown) {
        return None;
    }
    // The name with the letters before each floor's number left out: "clock tower 1f".
    let floorless = |s: &str| key(s).split(' ').map(|t| t.find(|c: char| c.is_ascii_digit()).map_or(t, |i| &t[i..])).collect::<Vec<_>>().join(" ");
    let (own, want) = (key(shown), floorless(shown));
    if !want.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut found = maps().names.iter().filter(|n| n.0 != own && floorless(n.1) == want && fits(n.1)).map(|n| n.1);
    let one = found.next()?;
    found.next().is_none().then_some(one)
}

/// The game's command that guides a character to the cell (`x`, `y`) of the map or channel
/// `code`: "/navi alde_d04_b 243/192". The navigation knows every channel as a map of its own
/// (the client's navi_map.lub); a character on a channel is not guided to a place on the original
/// map (the user, 29.11.2026: "das nav klappt nicht"). `None` where the navigation does not know
/// the map or the cell lies outside it.
pub fn navi_command_code(code: &str, x: u16, y: u16) -> Option<String> {
    let (w, h) = navi_size(code)?;
    (x < w && y < h).then(|| format!("/navi {code} {x}/{y}"))
}

/// Whether two reads of a map's name are the same map: equal but for case and signs, a few
/// letters cut off or misread, the digits of floors and levels the same and one field of a
/// shared name ("Prontera Field (prt_fild08)") that field only.
pub fn same_map(a: &str, b: &str) -> bool {
    let ((a, field_a), (b, field_b)) = (split_field(a), split_field(b));
    if field_a != field_b {
        return false;
    }
    // The letters a floor's number starts with must match: "B1F" is the basement under "1F". Up
    // to 1.3.322 "Clock Tower B1F" counted as "Clock Tower 1F" read with a slip (same digits, 92 %
    // alike), and a character that went down the stairs kept the floor above for hours
    // (HolyMorningStar, 29.11.2026, classic look). A slip after the number ("1E") is a slip.
    let floors = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|t| t.chars().any(|c| c.is_ascii_digit()))
            .map(|t| t.chars().take_while(|c| !c.is_ascii_digit()).flat_map(char::to_lowercase).collect())
            .collect()
    };
    if floors(a) != floors(b) {
        return false;
    }
    let key = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let (a, b) = (key(a), key(b));
    if a == b {
        return true;
    }
    // Floors and levels differ in their digits only: those must match exactly.
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    if digits(&a) != digits(&b) {
        return false;
    }
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    (short.len() >= 6 && long.starts_with(short.as_str()) && long.len() - short.len() <= 3) || strsim::normalized_levenshtein(&a, &b) >= 0.88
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
        // Reads of the own tracker that are no map (15.10.2026): never sent, never kept.
        assert_eq!(canonical("Proht a Market S"), None);
        assert_eq!(canonical("Como the Bea"), None);
        assert_eq!(canonical("Cave 2F"), None);
    }

    #[test]
    fn reads_of_clients_in_other_languages() {
        // As the market server got them from German clients (16.10.2026), the umlauts dropped by
        // the read (`hud::clean_map_name`).
        assert_eq!(canonical("Nordfeld-H hle 2").as_deref(), Some("Nordfeld Cave 2F"));
        assert_eq!(canonical("Sograt-W ste").as_deref(), Some("Sograt Desert"));
        assert_eq!(canonical("Prontera-Marktst").as_deref(), Some("Prontera Market Street"));
        // An OCR that reads "ü" as "u", "ß" as "ss".
        assert_eq!(canonical("Sograt-Wuste").as_deref(), Some("Sograt Desert"));
        assert_eq!(canonical("Nordfeld-Hohle 2").as_deref(), Some("Nordfeld Cave 2F"));
        assert_eq!(canonical("Prontera-Marktstrasse").as_deref(), Some("Prontera Market Street"));
        // French, Spanish.
        assert_eq!(canonical("Rue du march de Pr").as_deref(), Some("Prontera Market Street"));
        assert_eq!(canonical("D sert de Sograt").as_deref(), Some("Sograt Desert"));
        assert_eq!(canonical("Desierto Sograt").as_deref(), Some("Sograt Desert"));
        // One name for two maps: cut off before the town or the floor, or two maps under one
        // German name.
        assert_eq!(canonical("Rue du march de"), None, "Payon or Prontera");
        assert_eq!(canonical("Nordfeld-H hle"), None, "1. or 2. Ebene");
        // One map under two English names (the original and its channel copies): the German
        // name of both is that map.
        assert_eq!(canonical("Westh hle Karu").as_deref(), Some("Western Cave Karu"));
        assert_eq!(canonical("Osth hle: Mao").as_deref(), Some("East Cave Mao"));
        assert_eq!(canonical("Unterirdischer Wasserweg U1").as_deref(), Some("Sewer Tunnel 1F"));
        // English reads stay as they were.
        assert_eq!(canonical("Western Cave Karu").as_deref(), Some("Western Cave Karu"));
        assert_eq!(canonical("West Cave Karu").as_deref(), Some("West Cave Karu"));
        assert_eq!(canonical("Eastern Cave Mao").as_deref(), Some("Eastern Cave Mao"));
    }

    /// The client names one map with two English names in six cases: Comodo's west and east
    /// caves and Prontera's sewer 1F to 4F, the original code under one name and its channel
    /// copies under the other; every other language names both alike. Maps whose names differ
    /// anywhere else stay apart: the guild dungeons' floors, the tutorial fields on Prontera
    /// Field's picture.
    #[test]
    fn one_map_under_two_english_names() {
        for (copy, original) in [("Eastern Cave Mao", "East Cave Mao"), ("West Cave Karu", "Western Cave Karu"), ("Culvert 1F", "Sewer Tunnel 1F"), ("Culvert 4F", "Sewer Tunnel 4F")] {
            assert_eq!(place(copy), Some(original), "{copy}");
            assert_eq!(place(original), Some(original), "{original}");
        }
        let m = maps();
        let two: Vec<&str> = (0..m.names.len()).filter(|&i| m.place[i] != i).map(|i| m.names[i].1).collect();
        assert_eq!(two.len(), 6, "{two:?}");
        for apart in ["Greenwood Lake Dungeon 2F", "Criatura Region", "Prontera Field", "Northern Cave Luanda", "Sograt Desert"] {
            assert_eq!(place(apart), Some(apart), "{apart}");
        }
        assert_eq!(place("nirgendwo"), None);
        // Without the other languages nothing tells that two names are one map.
        let english = Maps::new(TABLE, "");
        assert!((0..english.names.len()).all(|i| english.place[i] == i));
    }

    /// Every name of the client, in every language, cut as the field shows it and with the
    /// letters the read drops: its own map or none, never another one.
    #[test]
    fn no_name_reads_as_another_map() {
        let english: HashMap<&str, &str> = TABLE.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t')).map(|(c, rest)| (c, rest.split('\t').next().unwrap_or("").trim())).collect();
        let read = |name: &str, n: usize| -> String { name.chars().take(n).map(|c| if c.is_ascii() { c } else { ' ' }).collect() };
        // Per language: names, and those that name their map cut to 16 characters.
        let mut known: std::collections::BTreeMap<&str, (usize, usize)> = Default::default();
        let other = OTHER_LANGUAGES.lines().filter(|l| !l.starts_with('#')).filter_map(|l| {
            let mut f = l.split('\t');
            Some((f.next()?, f.next()?, f.next()?))
        });
        let m = maps();
        // The maps whose own name (in some language) the read is: cut to "Orc Underground Cave",
        // "Orc Underground Cave 2F" is that map, nothing tells them apart.
        let named = |r: &str| -> Vec<&str> {
            let k = key(r);
            let shown = m.by_shown.get(&k).map(|&s| m.shown[s].1.clone()).unwrap_or_default();
            m.by_key.get(&k).into_iter().copied().chain(shown).map(|i| m.names[i].1).collect()
        };
        // What an English client's read stands for goes first: Turkish "Alberta - İç" (Inside
        // Alberta) reads "Alberta -", the start of Alberta, the Port City, as it always did.
        let only_english = Maps::new(TABLE, "");
        let mut english_first = 0;
        let mut seen = std::collections::HashSet::new();
        for (code, lang, name) in english.iter().map(|(c, n)| (*c, "en", *n)).chain(other) {
            let want = english[code];
            if !seen.insert((lang, name)) {
                continue;
            }
            let mut ok = false;
            for n in [12, 16, 20, usize::MAX] {
                for r in [read(name, n), read(&plain_letters(name), n)] {
                    let other_map = named(&r);
                    if !other_map.is_empty() && !other_map.contains(&want) {
                        continue;
                    }
                    if only_english.canonical(&r).is_some_and(|e| e != want) {
                        english_first += 1;
                        continue;
                    }
                    match canonical(&r) {
                        // The map's other English name is the same map (`place`).
                        Some(got) if got != want && place(&got) != place(want) => panic!("{name:?} read as {r:?} gave {got:?}, is {want:?}"),
                        Some(_) => ok |= n == 16,
                        None => {}
                    }
                }
            }
            let k = known.entry(lang).or_default();
            (k.0, k.1) = (k.0 + 1, k.1 + ok as usize);
        }
        println!("named cut to 16 characters (names, of them their map): {known:?}; {english_first} reads are an English name's");
        // English names cut to 16 characters mostly name their map, as before (162 of 203 names
        // on 16.10.2026; the rest are cut before the floor or the town that tells them apart).
        assert!(known["en"].1 * 4 >= known["en"].0 * 3, "{:?}", known["en"]);
    }

    /// The other languages change no read of an English client: every English name, cut
    /// anywhere, and the misreads above, give exactly what the English names alone give.
    #[test]
    fn english_reads_stay_as_they_were() {
        let english = Maps::new(TABLE, "");
        let mut reads: Vec<String> = ["Wrontera Market", "wrontera market", "Morroc the Deser", "Northern Cave Lu", "Nordfeld Cave", "Proht a Market S", "Como the Bea"].map(String::from).to_vec();
        for (_, name) in codes() {
            let chars: Vec<char> = name.chars().collect();
            reads.extend((MIN_PREFIX..=chars.len()).map(|n| chars[..n].iter().collect::<String>()));
            // A slip in the first letter, as "Wrontera".
            reads.push(std::iter::once('W').chain(chars.iter().skip(1).take(15).copied()).collect());
        }
        let mut same = 0;
        for r in &reads {
            match english.canonical(r) {
                Some(was) => {
                    assert_eq!(canonical(r).as_deref(), Some(was.as_str()), "{r:?}");
                    same += 1;
                }
                // A read the English names leave open stays open: Turkish "Payon - İç" (Inside
                // Payon) reads "Payon", which an English client shows of no map.
                None => assert_eq!(canonical(r), None, "{r:?}"),
            }
        }
        assert!(same > 5_000, "{same}");
    }

    /// One field of several of one name keeps its code, when the code is one of that map.
    #[test]
    fn fields_with_their_code() {
        assert_eq!(name_of_code("prt_fild08"), Some("Prontera Field"));
        assert_eq!(name_of_code("moc_fild13"), Some("Sograt Desert"));
        assert_eq!(name_of_code("nirgendwo"), None);
        let field = with_field("Prontera Field", "prt_fild08");
        assert_eq!(field, "Prontera Field (prt_fild08)");
        assert_eq!(split_field(&field), ("Prontera Field", Some("prt_fild08")));
        assert_eq!(split_field("Prontera Field"), ("Prontera Field", None));
        assert_eq!(split_field("Payon Cave 4F (Abandoned Village)"), ("Payon Cave 4F (Abandoned Village)", None));
        assert_eq!(base(&field), "Prontera Field");
        assert_eq!(canonical(&field).as_deref(), Some(field.as_str()));
        assert_eq!(canonical("Sograt Desert (moc_fild13)").as_deref(), Some("Sograt Desert (moc_fild13)"));
        // Not a code of that map: no map at all, never the field of another.
        assert_eq!(canonical("Prontera Field (moc_fild13)"), None);
        assert_eq!(canonical("Prontera (prt_fild08)"), None);
        assert_eq!(canonical("Payon Cave 4F (Abandoned Village)").as_deref(), Some("Payon Cave 4F (Abandoned Village)"));
        assert_eq!(full_name(&field).as_deref(), Some(field.as_str()));
        assert_eq!(full_name("prontera field (prt_fild08)").as_deref(), Some(field.as_str()));
        assert_eq!(full_name("Prontera Field (moc_fild13)"), None);
        assert_eq!(kind(&field), "field");
        assert!(!is_town(&field));
        assert!(refines("Prontera Field", &field));
        assert!(refines("prontera field", &field));
        assert!(!refines("Prontera Field (prt_fild07)", &field));
        assert!(!refines(&field, "Prontera Field"));
        assert!(!refines("Prontera", &field));
        assert!(!refines("Sograt Desert", &field));
    }

    #[test]
    fn towns_and_fields() {
        assert!(is_town("Prontera Market Street") && is_town("Prontera"));
        assert!(!is_town("Sograt Desert") && !is_town("Nordfeld Cave 2F"));
        assert_eq!(kind("Sograt Desert"), "field");
        assert_eq!(kind("Nordfeld Cave 2F"), "dungeon");
        assert_eq!(kind("Nirgendwo"), "");
    }

    /// Where nobody hunts: towns, read with slips or in another language, never an instance.
    #[test]
    fn maps_without_hunting() {
        for m in ["Prontera", "Prontera Market Street", "Prontera Market S", "Pronteva Market S", "Morroc, the Desert City", "Nordfeld", "Inside Prontera", "Inside Prontera Castle", "Prontera-Marktstraße"] {
            assert!(no_hunting(m), "{m}");
        }
        for m in ["Nordfeld Defense Battle", "Nordfeld Cave 2F", "Geffen Dungeon B3F", "Prontera Field (prt_fild08)", "Sograt Desert", "Northern Cave Luanda", "", "Nirgendwo"] {
            assert!(!no_hunting(m), "{m}");
        }
    }

    /// The maps of the War of Emperium: the castles by their names in the client, the guild
    /// realms; nothing else.
    #[test]
    fn maps_of_the_war_of_emperium() {
        for m in ["Neuschwanstein", "Bright Arbor", "Repherion", "Mersetzdeitz", "Kriemhild", "Greenwood Lake"] {
            assert!(is_siege(m), "{m}");
        }
        for m in ["Prontera", "Glast Heim Castle 1F", "Prontera Castle B1F", "Nordfeld Cave 2F", "Sograt Desert", "", "Nirgendwo"] {
            assert!(!is_siege(m), "{m}");
        }
    }

    /// /navi takes the map's code, the one of its name the client's navigation knows.
    /// Floors: the basement is another map than the floor of the same number above it; a slip
    /// after the number is a slip.
    #[test]
    fn a_basement_is_no_slip_of_the_floor_above() {
        assert!(!same_map("Clock Tower B1F", "Clock Tower 1F"));
        assert!(!same_map("Clock Tower 1F", "Clock Tower B1F"));
        assert!(same_map("Clock Tower B1F", "clock tower b1f"));
        assert!(same_map("Undersea Cave 1F", "Undersea Cave 1E"));
        assert!(same_map("Northern Cave Lu", "Northern Cave Lut"));
        assert!(!same_map("Clock Tower B2F", "Clock Tower B1F"));
    }

    /// A floor named wrongly, told by the size the minimap drew it at: HolyMorningStar's mark of
    /// 29.11.2026 said "Clock Tower 1F" (400 cells) with the arrow's 320.6, that is B1F.
    #[test]
    fn the_size_tells_the_floor_a_name_missed() {
        assert_eq!(floor_by_size("Clock Tower 1F", 320.62457, 0.04), Some("Clock Tower B1F"));
        assert_eq!(floor_by_size("Clock Tower B1F", 401.0, 0.04), Some("Clock Tower 1F"));
        // The name fits: nothing to change (2F and B2F both have 300 cells).
        assert_eq!(floor_by_size("Clock Tower 1F", 399.0, 0.04), None);
        assert_eq!(floor_by_size("Clock Tower B1F", 320.0, 0.04), None);
        assert_eq!(floor_by_size("Clock Tower 2F", 300.0, 0.04), None);
        // No floor of that size, a name without a floor, a field of a shared name.
        assert_eq!(floor_by_size("Clock Tower 1F", 250.0, 0.04), None);
        assert_eq!(floor_by_size("Sograt Desert", 320.0, 0.04), None);
        assert_eq!(floor_by_size("Prontera Field (prt_fild08)", 320.0, 0.04), None);
    }

    /// The channels of the client's resnametable: six per map, its letter last; Zero's own copies
    /// of the classic Clock Tower 1F are its channels (tow_d01_a draws with c_tower1).
    #[test]
    fn channels_are_maps_of_their_own() {
        assert_eq!(base_code("alde_d04_b"), "alde_dun04");
        assert_eq!(base_code("tow_d01_z"), "c_tower1");
        assert_eq!(base_code("prt_fild08"), "prt_fild08");
        let letters: String = channels_of("alde_dun04").iter().map(|(c, _)| *c).collect();
        assert_eq!(letters, "abcdyz");
        assert_eq!(channels_of("alde_d04_c")[1], ('b', "alde_d04_b"));
        assert!(channels_of("prt_mk_g1").is_empty());
        assert_eq!(map_code("Clock Tower B4F"), Some("alde_dun04"));
        assert_eq!(map_code("Clock Tower 1F"), Some("c_tower1"));
        assert_eq!(map_code("Prontera Field (prt_fild08)"), Some("prt_fild08"));
        assert_eq!(map_code("Prontera Field"), None);
        assert_eq!(navi_size("alde_d04_b"), Some((300, 300)));
        assert_eq!(navi_command_code("alde_d04_b", 243, 192).as_deref(), Some("/navi alde_d04_b 243/192"));
        assert_eq!(navi_command_code("alde_d04_b", 300, 192), None);
    }

    #[test]
    fn navi_commands() {
        // The market keeps its maps in lower case. The server's market is the copy prt_mk_g1:
        // "/navi prt_mk ..." leads nowhere there (the user, 23.10.2026).
        assert_eq!(navi_code("prontera market street"), Some("prt_mk_g1"));
        // pay_mk is in only one of the client's two lists (see tools/navi_maps.py).
        assert_eq!(navi_code("Payon Market Street"), None);
        assert_eq!(navi_code("Prontera"), Some("prontera"));
        assert_eq!(navi_code("Payon, the Mountain Village"), Some("payon"));
        assert_eq!(navi_code("Morroc, the Desert City"), Some("morocc"));
        assert_eq!(navi_code("Prontera Field (prt_fild08)"), Some("prt_fild08"));
        // Twelve fields of one name: none of them.
        assert_eq!(navi_code("Prontera Field"), None);
        assert_eq!(navi_code("Nirgendwo"), None);
        assert_eq!(navi_code(""), None);
        assert_eq!(navi_command("prontera market street", 152, 87).as_deref(), Some("/navi prt_mk_g1 152/87"));
        assert_eq!(navi_command("Prontera Field (prt_fild08)", 170, 375).as_deref(), Some("/navi prt_fild08 170/375"));
        // Prontera Market Street is 320 x 320 cells.
        assert_eq!(navi_command("prontera market street", 319, 0).as_deref(), Some("/navi prt_mk_g1 319/0"));
        assert_eq!(navi_command("prontera market street", 320, 87), None);
        assert_eq!(navi_command("prontera market street", 152, 999), None);
        assert_eq!(navi_command("Prontera Field", 152, 87), None);
    }
}
