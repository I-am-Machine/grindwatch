//! The descriptions of the items as the game's item window shows them ("Physical Damage to
//! Demi-Human Enemies +20%." for a Hydra Card, then type, slot and weight), with the game's
//! colours, for the market's piece card. Like the icons (see `itemicons`) none of this text is
//! shipped: it is read at run time from the player's own client, `System\iteminfo_enUS.lub`
//! (names and descriptions) and `System\itemInfo_data.lub` (card slots), in the background on
//! first use, and stays current when the game is patched. Without the client there are no
//! descriptions and nothing else changes.

use crate::lub::{self, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The names of the enchantments (from `tools/enchants.py`), the list `market_ocr` takes them
/// from an item window with: an affix spelled exactly like one of them is an enchantment.
const ENCHANTS: &str = include_str!("../assets/roz_enchants.txt");
/// Without the client found, the folders are looked at again this often (a game window started
/// later shows where the game is).
const RETRY_EVERY: Duration = Duration::from_secs(10);

/// A colour of the game: `^RRGGBB` in a description.
pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Item,
    Card,
    Enchant,
}

/// One description of an item; a name can have several (different ids of the same name).
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    /// The first id of the client with this text.
    pub id: u32,
    /// The lines, cleaned up (see `clean`), with the game's colour codes kept.
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub kind: Kind,
    /// The card slots, when every id of the name has the same number.
    pub slots: Option<u8>,
    /// The different descriptions in id order; the first is the usual one. Empty when the client
    /// has no text for the item.
    pub texts: Vec<Text>,
}

/// The descriptions of one client, by name.
#[derive(Debug, Default)]
pub struct Descriptions {
    by_name: HashMap<String, Arc<Item>>,
}

/// The name as the table keys it: lower case, without the refine in front ("+7 Blade") and the
/// slots behind ("Blade [3]"), as the market writes names.
fn key(name: &str) -> String {
    let base = crate::market::split_refine(name).1.trim();
    let base = match base.rsplit_once(" [") {
        Some((head, slots)) if slots.strip_suffix(']').is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())) => head.trim_end(),
        _ => base,
    };
    base.to_lowercase()
}

impl Descriptions {
    /// From the contents of `iteminfo_enUS.lub` (table `tbl_string`) and, for the slots,
    /// `itemInfo_data.lub` (table `tbl_data`). `None` when the first is no such file.
    pub fn parse(info: &[u8], data: Option<&[u8]>) -> Option<Descriptions> {
        let globals = lub::globals(info)?;
        let strings = globals.get("tbl_string")?.as_table()?;
        let data = data.and_then(lub::globals);
        let table = data.as_ref().and_then(|d| d.get("tbl_data")).and_then(Value::as_table);
        let mut ids: Vec<(u32, &lub::Table)> = strings
            .iter()
            .filter_map(|(k, v)| match k {
                lub::Key::Int(i) => Some((u32::try_from(*i).ok()?, v.as_table()?)),
                _ => None,
            })
            .collect();
        ids.sort_by_key(|x| x.0);
        // Per name: the item so far and the slots of each id.
        let mut by: HashMap<String, (Item, Vec<Option<u8>>)> = HashMap::new();
        for (id, t) in ids {
            let Some(name) = t.field("identifiedDisplayName").and_then(Value::as_text) else { continue };
            // A short name of this PC's client (`crate::kurznamen`): the game's name.
            let name = crate::kurznamen::get().full(name.trim()).unwrap_or(&name).trim();
            if name.is_empty() {
                continue;
            }
            let raw: Vec<String> = t.field("identifiedDescriptionName").and_then(Value::as_table).map(|d| d.list().into_iter().filter_map(Value::as_text).collect()).unwrap_or_default();
            let lines = clean(&raw);
            let slots = table
                .and_then(|tb| tb.index(id as i64))
                .and_then(Value::as_table)
                .and_then(|e| e.field("slotCount"))
                .and_then(Value::as_num)
                .filter(|n| (0.0..=8.0).contains(n))
                .map(|n| n as u8);
            let card = name.ends_with(" Card");
            // The enchant list (tools/enchants.py) decides: its id ranges plus every item whose text
            // only describes a bonus (the eggs of the Taming Ring, footprint effects).
            let enchant = !card && is_enchant(name);
            let kind = if card { Kind::Card } else if enchant { Kind::Enchant } else { Kind::Item };
            let (item, all_slots) = by.entry(key(name)).or_insert_with(|| (Item { name: name.to_string(), kind, slots: None, texts: Vec::new() }, Vec::new()));
            if kind == Kind::Enchant {
                item.kind = Kind::Enchant;
            }
            all_slots.push(slots);
            if !lines.is_empty() && !item.texts.iter().any(|x| x.lines == lines) {
                item.texts.push(Text { id, lines });
            }
        }
        let by_name = by
            .into_iter()
            .map(|(k, (mut item, slots))| {
                item.slots = slots.first().copied().flatten().filter(|first| slots.iter().all(|s| *s == Some(*first)));
                (k, Arc::new(item))
            })
            .collect();
        Some(Descriptions { by_name })
    }

    /// The client in this game folder, with the game's names also where Grindwatch shortened them
    /// (`kurznamen_spiel::games_item_file`).
    pub fn read(game_dir: &Path) -> Option<Descriptions> {
        let system = game_dir.join("System");
        let info = crate::kurznamen_spiel::games_item_file(game_dir)?;
        let data = std::fs::read(system.join("itemInfo_data.lub")).ok();
        Self::parse(&info, data.as_deref()).filter(|d| !d.is_empty())
    }

    /// The item of this name (refine in front and slots behind aside, any case).
    pub fn get(&self, name: &str) -> Option<Arc<Item>> {
        self.by_name.get(&key(name)).cloned()
    }

    /// Every item, in no order.
    pub fn items(&self) -> impl Iterator<Item = &Arc<Item>> {
        self.by_name.values()
    }

    /// Whether the name of an item starts with `start` (letters and digits only, any case): a
    /// title the window cut short may be the start of it.
    pub fn any_starting(&self, start: &str) -> bool {
        let s = name_key(start);
        !s.is_empty() && self.by_name.values().any(|i| starts_so(&i.name, &s))
    }

    /// The item whose description an item window shows ([`Fit`]): `shown` are the window's
    /// description lines as read (OCR, top down, the item's name not among them), `start` what the
    /// item's name starts with ("" for any: a title cut short before the item), `cards` how many
    /// cards the title names (an item with fewer slots is none of them). Only items of `Kind::Item`
    /// with a text. `None` unless one text fits best by far and fits well (see [`Fit::good`]);
    /// several items of that text are one only when the others are its bound twins
    /// ("[Costume] Monochrome Cap (Bound)": the same item, bound to the account, which no store
    /// sells), then it is the tradable one.
    pub fn identify(&self, shown: &[&str], start: &str, cards: usize) -> Option<Arc<Item>> {
        let window: Vec<String> = shown.iter().flat_map(|l| text_words(l)).collect();
        if window.len() < MIN_SHOWN {
            return None;
        }
        let start = name_key(start);
        // Per item its best text: (words matched in order, words of the text).
        let mut fits: Vec<(Fit, Arc<Item>, Vec<String>)> = Vec::new();
        for item in self.by_name.values() {
            if item.kind != Kind::Item || item.texts.is_empty() || !starts_so(&item.name, &start) || item.slots.is_some_and(|s| (s as usize) < cards) {
                continue;
            }
            let best = item
                .texts
                .iter()
                .map(|t| t.lines.iter().filter(|l| !is_rule(l)).flat_map(|l| text_words(&plain(l))).collect::<Vec<String>>())
                // Cheap first: many of the window's words must be words of the text.
                .filter(|text| {
                    let of_text: std::collections::HashSet<&str> = text.iter().map(String::as_str).collect();
                    window.iter().filter(|w| of_text.contains(w.as_str())).count() * 5 >= window.len() * 2
                })
                .map(|text| (Fit { matched: in_order(&window, &text), shown: window.len(), words: text.len() }, text))
                .max_by(|a, b| a.0.matched.cmp(&b.0.matched).then(b.0.words.cmp(&a.0.words)));
            if let Some((fit, text)) = best {
                fits.push((fit, item.clone(), text));
            }
        }
        fits.sort_by(|a, b| b.0.matched.cmp(&a.0.matched).then_with(|| a.1.name.cmp(&b.1.name)));
        // The best text that fits well; any other text that could be the window's and fits
        // nearly as well leaves it open.
        let (top, _, text) = fits.iter().find(|f| f.0.good())?;
        let (same, other): (Vec<_>, Vec<_>) = fits.iter().partition(|f| f.2 == *text);
        if other.iter().any(|o| o.0.plausible() && o.0.matched + top.margin() > top.matched) {
            return None;
        }
        let names: Vec<&Arc<Item>> = same.iter().map(|f| &f.1).collect();
        let tradable: Vec<&&Arc<Item>> = names.iter().filter(|i| !i.name.strip_suffix(" (Bound)").is_some_and(|base| names.iter().any(|o| o.name == base))).collect();
        match tradable.as_slice() {
            [one] => Some((**one).clone()),
            _ => None,
        }
    }

    /// Whether an item window shows the start of `name`'s description: a text longer than the
    /// window (set bonuses) is drawn from its top with a scroll bar, its "Type" line and what
    /// follows out of sight. Three of four words the window shows are words of a text of the item
    /// in their order (the OCR slips, see [`Fit::good`]), among as many of the text's first words
    /// as the window shows and half again, and the window shows [`MIN_SHOWN`] words at least.
    pub fn shows_start(&self, name: &str, shown: &[&str]) -> bool {
        let Some(item) = self.get(name).filter(|i| i.kind == Kind::Item) else { return false };
        let window: Vec<String> = shown.iter().flat_map(|l| text_words(l)).collect();
        if window.len() < MIN_SHOWN {
            return false;
        }
        item.texts.iter().any(|t| {
            let text: Vec<String> = t.lines.iter().filter(|l| !is_rule(l)).flat_map(|l| text_words(&plain(l))).collect();
            let head = &text[..text.len().min(window.len() + window.len() / 2)];
            in_order(&window, head) * 4 >= window.len() * 3
        })
    }

    pub fn len(&self) -> usize {
        self.by_name.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }
}

// ---------------------------------------------------------------------------------------
// The text of a description

/// The colour code at the start of `s` (after its "^"): six hex digits.
fn code(s: &str) -> Option<Rgb> {
    let h = s.get(..6)?;
    if !h.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// The pieces of a description line in their colours. `^RRGGBB` switches the colour, and it
/// stays until the next code, also into the next line, as in the game: `colour` is the one the
/// line starts with (`None`: the window's own text colour), and the one it ends with comes back
/// for the next line.
pub fn spans(line: &str, mut colour: Option<Rgb>) -> (Vec<(Option<Rgb>, &str)>, Option<Rgb>) {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b'^' {
            if let Some(c) = code(&line[i + 1..]) {
                if i > start {
                    out.push((colour, &line[start..i]));
                }
                colour = Some(c);
                i += 7;
                start = i;
                continue;
            }
        }
        i += 1;
    }
    if start < b.len() {
        out.push((colour, &line[start..]));
    }
    (out, colour)
}

/// A line without its colour codes.
pub fn plain(line: &str) -> String {
    spans(line, None).0.into_iter().map(|(_, t)| t).collect()
}

/// A line of dashes: the game's rule between the text and the item's data.
pub fn is_rule(line: &str) -> bool {
    let p = plain(line);
    let t = p.trim();
    t.chars().count() >= 3 && t.chars().all(|c| matches!(c, '-' | '─' | '=' | '_'))
}

/// One line as the item window shows it: the links' targets (`<INFO>…</INFO>`) and the tags
/// around them (`<NAVI>`, `<TIPBOX>`) out, so "[Stylist]" stays; a "{" left behind before a
/// colour code or at the end ("Siege-Exclusive Option{") out; "─", which the window's fonts
/// lack, as "-"; and "_", the game's empty line (white on white), as an empty line.
fn clean_line(line: &str) -> String {
    let mut s = line.to_string();
    while let Some(at) = s.find("<INFO>") {
        let end = s[at..].find("</INFO>").map_or(s.len(), |e| at + e + "</INFO>".len());
        s.replace_range(at..end, "");
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let name = after.strip_prefix('/').unwrap_or(after);
        let len = name.bytes().take_while(|c| c.is_ascii_uppercase() || *c == b'_').count();
        if (1..=16).contains(&len) && name[len..].starts_with('>') {
            rest = &name[len + 1..];
        } else {
            out.push('<');
            rest = after;
        }
    }
    out.push_str(rest);
    let out = out.replace('─', "-");
    let mut cleaned = String::with_capacity(out.len());
    for (at, c) in out.char_indices() {
        let tail = out[at + c.len_utf8()..].trim_end();
        if c == '{' && (tail.is_empty() || (tail.starts_with('^') && code(&tail[1..]).is_some())) {
            continue;
        }
        cleaned.push(c);
    }
    let cleaned = cleaned.trim_end().to_string();
    if plain(&cleaned).trim() == "_" {
        return String::new();
    }
    cleaned
}

/// The lines of a description as the item window shows them (see `clean_line`), without empty
/// lines at the start and the end.
pub fn clean(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = lines.iter().map(|l| clean_line(l)).collect();
    while out.last().is_some_and(|l| plain(l).trim().is_empty()) {
        out.pop();
    }
    let first = out.iter().position(|l| !plain(l).trim().is_empty()).unwrap_or(out.len());
    out.drain(..first);
    out
}

/// What a colour of the game stands for. The game's item window is white, the tracker's dark, so
/// the colours are taken by their role: black is the text, grey the quiet labels and values,
/// blue, red and green the highlights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Text,
    Muted,
    Blue,
    Red,
    Green,
}

pub fn tone(colour: Option<Rgb>) -> Tone {
    let Some([r, g, b]) = colour else { return Tone::Text };
    if r == g && g == b {
        // 777777 and its like; black and white (the links' "^FFFFFF") are plain text here.
        return if (0x40..0xe0).contains(&r) { Tone::Muted } else { Tone::Text };
    }
    if b > r && b > g {
        Tone::Blue
    } else if r > g && r > b {
        Tone::Red
    } else if g > r && g > b {
        Tone::Green
    } else {
        Tone::Text
    }
}

/// Words of the "Type" line of the pieces that can carry random options or enchantments: weapons
/// ("Two-Handed Axe", "Bow", "Instrument"), armour, shields, garments, shoes, headgear ("Helm",
/// "Headgear") and accessories ("Accessory (Left)"), and the Taming Ring ("Special Equipment").
const EQUIPMENT_WORDS: &[&str] = &[
    "sword", "dagger", "axe", "spear", "staff", "mace", "bow", "katar", "knuckle", "whip", "book", "instrument", "gun", "rifle", "revolver", "shotgun", "launcher", "shuriken",
    "weapon", "armor", "armour", "shield", "garment", "shoes", "footgear", "headgear", "helm", "helmet", "accessory", "equipment",
];
/// Words of the "Type" line of what is none such: a costume ("Costume", "Costume Position :
/// Upper"), ammunition, eggs, taming items, the pets' own gear.
const NO_EQUIPMENT_WORDS: &[&str] = &["costume", "card", "arrow", "bullet", "ammunition", "egg", "pet", "taming", "getporing"];

impl Item {
    /// Whether this is a piece of equipment that can carry random options or enchantments
    /// (weapons, armour, shields, garments, shoes, headgear, accessories), as its description
    /// says: its "Type" line ("Type : Shoes"; a costume, a card, an egg is none), or without one
    /// an "Equippable by" line. Cards and enchantments never are. `None` without a description.
    pub fn equipment(&self) -> Option<bool> {
        if self.kind != Kind::Item {
            return Some(false);
        }
        let lines: Vec<String> = self.texts.first()?.lines.iter().map(|l| plain(l).trim().to_lowercase()).collect();
        let ty = lines.iter().find_map(|l| l.strip_prefix("type").filter(|r| r.trim_start().starts_with(':')).map(|r| r.trim_start()[1..].trim().to_string()));
        match ty {
            Some(ty) => {
                let words: Vec<&str> = ty.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).collect();
                Some(!words.iter().any(|w| NO_EQUIPMENT_WORDS.contains(w)) && words.iter().any(|w| EQUIPMENT_WORDS.contains(w)))
            }
            None => Some(lines.iter().any(|l| l.starts_with("equippable by"))),
        }
    }
}

/// Whether the item of this name (refine and slots aside) is a piece of equipment that can carry
/// random options or enchantments (see [`Item::equipment`]), once the client is read; `None` for
/// a name the client does not know, without the client, and while it is being read.
pub fn equipment(name: &str) -> Option<bool> {
    get(name)?.equipment()
}

/// Whether an affix of a piece is an enchantment (and no random option): spelled exactly like
/// one of the game's enchantments, as the market keeps them.
pub fn is_enchant(affix: &str) -> bool {
    static LIST: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    let list = LIST.get_or_init(|| ENCHANTS.lines().map(str::trim).filter(|l| !l.starts_with('#') && !l.is_empty()).map(str::to_lowercase).collect());
    list.contains(&affix.trim().to_lowercase())
}

// ---------------------------------------------------------------------------------------
// An item by its description

/// Fewer words of a description than this read say too little about the item.
const MIN_SHOWN: usize = 12;

/// How well the description lines an item window shows fit a text of the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    /// Words of the window that are words of the text, in its order.
    pub matched: usize,
    /// Words the window shows.
    pub shown: usize,
    /// Words of the text.
    pub words: usize,
}

impl Fit {
    /// Three of four words the window shows are the text's (the OCR slips and loses the grey
    /// values, "Type : Daguer", "Weight :"), and the window shows seven of ten of the text's: a
    /// text with more lines than the window ("★ Stiletto", the Stiletto's text and four lines of
    /// bonuses) is another item's.
    pub fn good(&self) -> bool {
        self.matched * 4 >= self.shown * 3 && self.matched * 10 >= self.words * 7
    }

    /// Whether the window may show this text at all: half of its words or more are read.
    pub fn plausible(&self) -> bool {
        self.matched * 2 >= self.words
    }

    /// How many words more than any other text the best one must fit: three, or a tenth of the
    /// window's for a long description.
    pub fn margin(&self) -> usize {
        (self.shown / 10).max(3)
    }
}

/// The words of a line for comparing: lower case letters and digits, everything else between.
fn text_words(line: &str) -> Vec<String> {
    line.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Letters and digits only, lower case.
fn name_key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Whether the game's name `name` or its short name on this PC's client (`crate::kurznamen`: a
/// window's title shows that one) starts with the key `start`.
fn starts_so(name: &str, start: &str) -> bool {
    name_key(name).starts_with(start) || crate::kurznamen::get().short(name).is_some_and(|s| name_key(s).starts_with(start))
}

/// A word read by the OCR as the word of the text: the same, or in a word of five letters and more
/// one letter off ("Daguer" for "Dagger", "gendert" for "gender").
fn same_word(read: &str, text: &str) -> bool {
    read == text || (read.chars().count() >= 5 && text.chars().count() >= 5 && read.chars().count().abs_diff(text.chars().count()) <= 1 && strsim::levenshtein(read, text) <= 1)
}

/// How many words of `read` are words of `text` in the same order (longest common subsequence).
fn in_order(read: &[String], text: &[String]) -> usize {
    let mut row = vec![0usize; text.len() + 1];
    for r in read {
        let mut diag = 0;
        for (j, t) in text.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = if same_word(r, t) { diag + 1 } else { up.max(row[j]) };
            diag = up;
        }
    }
    row[text.len()]
}

// ---------------------------------------------------------------------------------------
// Read once, in the background

#[derive(Default)]
struct Store {
    /// The descriptions read (empty: no client found); `None` before the first read.
    table: Option<Arc<Descriptions>>,
    busy: bool,
    /// The folders looked in last, and when.
    tried: Option<(Vec<PathBuf>, Instant)>,
}

fn store() -> MutexGuard<'static, Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The item of this name (refine in front and slots behind aside) with its descriptions, once
/// the client is read. The first call starts reading it in the background (the window asks
/// again on its next frame, see `pending`). `None` also for names the client does not know, and
/// without the client.
pub fn get(name: &str) -> Option<Arc<Item>> {
    let mut s = store();
    if let Some(found) = s.table.as_ref().and_then(|t| t.get(name)) {
        return Some(found);
    }
    if s.busy {
        return None;
    }
    let read = match &s.table {
        None => true,
        Some(t) if t.is_empty() && s.tried.as_ref().is_none_or(|(_, at)| at.elapsed() >= RETRY_EVERY) => {
            let dirs = crate::itemicons::game_dirs();
            let same = s.tried.as_ref().is_some_and(|(d, _)| *d == dirs);
            s.tried = Some((dirs, Instant::now()));
            !same
        }
        _ => false,
    };
    if read {
        s.busy = true;
        // The client's whole item table: below the game clients (`throttle`).
        if std::thread::Builder::new()
            .name("grindwatch-itemdesc".into())
            .spawn(|| {
                let _below = crate::throttle::background();
                load()
            })
            .is_err()
        {
            s.busy = false;
        }
    }
    None
}

/// All descriptions of the client, for a lookup over all of them (the market's item windows, see
/// [`Descriptions::identify`]): read in the background as for [`get`], waited for up to `wait`.
/// `None` without the client, and while it is still being read after that.
pub fn all_descriptions(wait: Duration) -> Option<Arc<Descriptions>> {
    let deadline = Instant::now() + wait;
    loop {
        if let Some(t) = store().table.clone().filter(|t| !t.is_empty()) {
            return Some(t);
        }
        // Starts the reading when it is due (see `get`).
        let _ = get("");
        if !pending() || Instant::now() >= deadline {
            return store().table.clone().filter(|t| !t.is_empty());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whether the client is being read (the window repaints a moment later).
pub fn pending() -> bool {
    store().busy
}

/// Whether the client was read (found or not): until then `get` and `equipment` say `None` for
/// every item, which tells nothing about it.
pub fn ready() -> bool {
    let s = store();
    !s.busy && s.table.is_some()
}

/// Whether the client was looked for and not found (no descriptions on this PC).
pub fn missing() -> bool {
    let s = store();
    !s.busy && s.table.as_ref().is_some_and(|t| t.is_empty())
}

fn load() {
    let dirs = crate::itemicons::game_dirs();
    let table = dirs.iter().find_map(|d| Descriptions::read(d)).unwrap_or_default();
    let mut s = store();
    s.table = Some(Arc::new(table));
    s.tried = Some((dirs, Instant::now()));
    s.busy = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREY: Option<Rgb> = Some([0x77, 0x77, 0x77]);
    const BLACK: Option<Rgb> = Some([0, 0, 0]);

    #[test]
    fn colour_spans() {
        let (s, end) = spans("Weight : ^7777771^000000", None);
        assert_eq!(s, vec![(None, "Weight : "), (GREY, "1")]);
        assert_eq!(end, BLACK);
        // The colour goes on into the next line, as in the game.
        let (s, end) = spans("Equipped : ^777777Poring Drops", None);
        assert_eq!(s, vec![(None, "Equipped : "), (GREY, "Poring Drops")]);
        let (s, end) = spans("Poporing^000000", end);
        assert_eq!(s, vec![(GREY, "Poporing")]);
        assert_eq!(end, BLACK);
        // No code: a lone "^", too few digits, or other signs.
        let (s, _) = spans("a ^ b ^12 c ^GGGGGG ×", None);
        assert_eq!(s, vec![(None, "a ^ b ^12 c ^GGGGGG ×")]);
        let (s, _) = spans("^FF0000※ Siege^000000", None);
        assert_eq!(s, vec![(Some([0xff, 0, 0]), "※ Siege")]);
        assert_eq!(plain("^777777--------------------------^000000"), "--------------------------");
        assert!(is_rule("^777777--------------------------^000000"));
        assert!(!is_rule("Type : ^777777Card^000000"));
    }

    #[test]
    fn game_colours_by_role() {
        assert_eq!(tone(None), Tone::Text);
        assert_eq!(tone(BLACK), Tone::Text);
        assert_eq!(tone(GREY), Tone::Muted);
        assert_eq!(tone(Some([0xff, 0xff, 0xff])), Tone::Text);
        for blue in [[0, 0, 0x88], [0, 0, 0xff], [0x4d, 0x4d, 0xff]] {
            assert_eq!(tone(Some(blue)), Tone::Blue);
        }
        for red in [[0xff, 0, 0], [0xcc, 0x3d, 0x3d], [0x99, 0, 0], [0x9c, 0x28, 0x39]] {
            assert_eq!(tone(Some(red)), Tone::Red);
        }
        for green in [[0, 0x64, 0], [0x32, 0xcd, 0x32], [0, 0xcc, 0]] {
            assert_eq!(tone(Some(green)), Tone::Green);
        }
        assert_eq!(tone(Some([0x80, 0, 0x80])), Tone::Text);
    }

    #[test]
    fn lines_as_the_window_shows_them() {
        let raw: Vec<String> = [
            "^FFFFFF_^000000",
            "A coupon that lets you dye Clothes.",
            "^FFFFFF_^000000",
            "^FFFFFF<NAVI>^4D4DFF[Stylist]^000000<INFO>itemmall,19,71,0,100,0,0</INFO></NAVI>^000000",
            "^FFFFFF<TIPBOX>[Usage Guide]<INFO>65</INFO></TIPBOX>^000000",
            "^FF0000※ Siege-Exclusive Option{^000000",
            "Option{",
            "a <b> c",
            "──────",
            "_",
            "",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let lines = clean(&raw);
        assert_eq!(lines.len(), 8, "{:?}", lines);
        assert_eq!(lines[0], "A coupon that lets you dye Clothes.");
        assert_eq!(lines[1], "");
        assert_eq!(plain(&lines[2]), "[Stylist]");
        assert_eq!(spans(&lines[2], None).0, vec![(Some([0x4d, 0x4d, 0xff]), "[Stylist]")]);
        assert_eq!(plain(&lines[3]), "[Usage Guide]");
        assert_eq!(plain(&lines[4]), "※ Siege-Exclusive Option");
        assert_eq!(lines[5], "Option");
        assert_eq!(lines[6], "a <b> c");
        assert_eq!(lines[7], "------");
    }

    #[test]
    fn names_as_the_market_writes_them() {
        assert_eq!(key("+7 Blade"), "blade");
        assert_eq!(key("Blade [3]"), "blade");
        assert_eq!(key("+10 Sword [4]"), "sword");
        assert_eq!(key("[Costume] Baby Shark Bag (Bound)"), "[costume] baby shark bag (bound)");
        assert_eq!(key("Force: Storm Gust Lv.1"), "force: storm gust lv.1");
    }

    #[test]
    fn enchants_by_name() {
        assert!(is_enchant("Fighting Spirit Lv.4"));
        assert!(is_enchant("STR +3"));
        assert!(is_enchant(" str +3 "));
        // Renamed by the client patch of 2026-10-08 ("HP +100" before).
        assert!(is_enchant("MHP +100"));
        assert!(!is_enchant("Hydra Card"));
        assert!(!is_enchant("Physical damage against Demi-Human +5%"));
    }

    #[test]
    fn equipment_by_its_type() {
        let item = |kind: Kind, lines: &[&str]| Item { name: "x".into(), kind, slots: None, texts: vec![Text { id: 1, lines: lines.iter().map(|l| l.to_string()).collect() }] };
        for ty in ["Shoes", "Two-Handed Axe", "Accessory (Left)", "Helm", "Headgear", "Armor", "Garment", "Shield", "Bow", "Instrument", "Special Equipment"] {
            assert_eq!(item(Kind::Item, &["Boots.", &format!("Type : ^777777{ty}^000000"), "Weight : 10"]).equipment(), Some(true), "{ty}");
        }
        for ty in ["Costume", "Costume Position : Upper", "Monster Egg", "Arrow", "Taming Item", "Pet Equipment", "Card"] {
            assert_eq!(item(Kind::Item, &[&format!("Type : {ty}"), "Equippable by : All Jobs"]).equipment(), Some(false), "{ty}");
        }
        // No "Type": an "Equippable by" says it.
        assert_eq!(item(Kind::Item, &["A box.", "Weight : 20"]).equipment(), Some(false));
        assert_eq!(item(Kind::Item, &["Equippable by : All Jobs"]).equipment(), Some(true));
        // A card with an "Equippable by" line, an enchantment: none.
        assert_eq!(item(Kind::Card, &["Equippable by : All Jobs"]).equipment(), Some(false));
        assert_eq!(item(Kind::Enchant, &["Type : Armor"]).equipment(), Some(false));
        assert_eq!(Item { name: "x".into(), kind: Kind::Item, slots: None, texts: Vec::new() }.equipment(), None);
    }

    /// With the game installed: what can carry options and enchantments, from the real client.
    #[test]
    fn equipment_in_the_installed_client() {
        let Some(d) = client() else { return };
        let eq = |name: &str| d.get(name).and_then(|i| i.equipment());
        for name in ["Nordfeld Soldier's Armor", "+7 Nordium Plate", "Subjugation Team's Ring", "Archeologist's Shoes", "Gladius", "Nordfeld Platinum Helm", "Taming Ring", "Two-Handed Axe"] {
            assert_eq!(eq(name), Some(true), "{name}");
        }
        for name in ["Hydra Card", "Peco Peco Egg", "[Costume] Monochrome Cap", "Elunium", "Old Blue Box", "Isis Egg Lv.2", "Fighting Spirit Lv.4"] {
            assert_eq!(eq(name), Some(false), "{name}");
        }
    }

    /// The client's folder on this PC, when it is installed (the tests below skip without it).
    fn client() -> Option<Descriptions> {
        crate::itemicons::game_dirs().iter().find_map(|d| Descriptions::read(d))
    }

    /// With the game installed: names, descriptions and slots out of the real client.
    #[test]
    fn descriptions_from_the_installed_client() {
        let Some(d) = client() else { return };
        assert!(d.len() > 3500, "{}", d.len());
        let hydra = d.get("Hydra Card").expect("Hydra Card");
        assert_eq!(hydra.kind, Kind::Card);
        assert_eq!(hydra.slots, Some(0));
        assert!(plain(&hydra.texts[0].lines[0]).contains("Demi-Human"), "{:?}", hydra.texts);
        assert!(hydra.texts[0].lines.iter().any(|l| plain(l) == "Weight : 1"), "{:?}", hydra.texts);
        let spirit = d.get("Fighting Spirit Lv.4").expect("Fighting Spirit Lv.4");
        assert_eq!(spirit.kind, Kind::Enchant);
        assert_eq!(spirit.texts[0].lines, ["ATK +15, HIT +5."]);
        let blade = d.get("+7 Blade").expect("Blade");
        assert_eq!(blade.name, "Blade");
        assert_eq!(blade.kind, Kind::Item);
        assert!(blade.texts[0].lines.iter().any(|l| plain(l).starts_with("Type : ")), "{:?}", blade.texts);
        let gust = d.get("Force: Storm Gust Lv.1").expect("Force: Storm Gust Lv.1");
        assert_eq!(plain(&gust.texts[0].lines[0]), "※ Siege-Exclusive Option");
        // Two enchantments of this name with different texts: both kept, the first id first.
        let atk = d.get("ATK +1%").expect("ATK +1%");
        assert!(atk.texts.len() >= 2, "{:?}", atk.texts);
        assert!(atk.texts.windows(2).all(|w| w[0].id < w[1].id));
        // Nothing of the markup is left.
        for item in d.by_name.values() {
            for t in &item.texts {
                for l in &t.lines {
                    let p = plain(l);
                    assert!(!p.contains("<INFO>") && !p.contains("<NAVI>") && !p.contains("</") && !p.contains('─'), "{}: {}", item.name, l);
                    assert!(p.trim() != "_", "{}", item.name);
                }
            }
        }
        // Every enchantment of the list is an enchantment of the client.
        for e in ENCHANTS.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            assert_eq!(d.get(e).map(|i| i.kind), Some(Kind::Enchant), "{}", e);
        }
    }

    /// With the game installed: the first call starts the reading, a later one has the item.
    #[test]
    fn read_in_the_background() {
        if client().is_none() {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        let item = loop {
            if let Some(item) = get("+7 Blade") {
                break item;
            }
            assert!(Instant::now() < deadline, "nicht gelesen");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(item.name, "Blade");
        assert!(!pending() && !missing());
        assert!(get("Kein Item").is_none());
    }

    /// An item for `table_of`: its name, slots and texts.
    type Entry<'a> = (&'a str, Option<u8>, &'a [&'a [&'a str]]);

    /// A table of these items, as `parse` makes it.
    fn table_of(items: &[Entry]) -> Descriptions {
        let by_name = items
            .iter()
            .map(|(name, slots, texts)| {
                let texts = texts.iter().enumerate().map(|(i, t)| Text { id: i as u32 + 1, lines: t.iter().map(|l| l.to_string()).collect() }).collect();
                (key(name), Arc::new(Item { name: name.to_string(), kind: Kind::Item, slots: *slots, texts }))
            })
            .collect();
        Descriptions { by_name }
    }

    // Texts made up for these tests in the shape of the client's: none of its text is kept here
    // either (the test with the client reads it).
    const RULE: &str = "^777777--------------------------^000000";
    const CLASSES: &str = "Equippable by : ^777777Novice Class, Thief Class, Merchant Class, Archer Class, Acolyte Class, Mage Class^000000";
    const STILETTO: &[&str] = &[
        "Slim test blade with a polished edge and a plain grip.",
        RULE,
        "Type : ^777777Dagger^000000",
        "ATK : ^77777760^000000",
        "Weight : ^77777750^000000",
        "Weapon Level : ^7777772^000000",
        "Required Level : ^77777710^000000",
        CLASSES,
        RULE,
    ];
    const STILETTO_OLD: &[&str] = &["An older test text for the same blade, written for another id of it.", RULE, "Type : Dagger", "ATK : 60", "Weight : 50", "Weapon Level : 2", "Required Level : 10", CLASSES, RULE];
    const STAR_STILETTO: &[&str] = &[
        "Slim test blade with a polished edge and a plain grip.",
        "ATK +10, MATK +30, FLEE -20.",
        "When refined to +5 : FLEE +5, CRIT +2.",
        "When refined to +8 : FLEE +6 additional, CRIT +4 additional.",
        "When refined to +10 : FLEE +8 additional, CRIT +9 additional.",
        RULE,
        "Type : Dagger",
        "ATK : 120",
        "Weight : 50",
        "Weapon Level : 2",
        "Required Level : 10",
        "Equippable by : Novice Class, Thief Class, Merchant Class, Archer Class, Acolyte Class, Mage Class, Ninja Class, Soul Linker Class",
        RULE,
    ];
    const DAGGER: &[&str] = &["A plain test knife.", RULE, "Type : Dagger", "ATK : 17", "Weight : 40", "Weapon Level : 1", "Required Level : 1", CLASSES, RULE];
    const COSTUME: &[&str] = &[
        "A copy of a test helm made for this check only. It looks like the real one but weighs nothing at all.",
        "Type : Costume",
        "DEF : 0",
        "Position : Upper",
        "Weight : 0",
        "Required Level : 1",
        "Equippable by : All Jobs",
    ];

    /// `STILETTO` as the OCR reads an item window's description (as in 18236_panel.txt: the
    /// window's wrapping, grey values lost or misread, a letter off here and there).
    const STILETTO_READ: &[&str] = &[
        "Slim test blade with a",
        "polished edge and a plain",
        "grip.",
        "Type : Daguer",
        "ATK :",
        "Weight : 513",
        "Weapon Level :",
        "Required Level : 10",
        "Equippable by : Novice Class,",
        "Thief Class, Merchant",
        "Class, Archer Class, Acolyle",
        "Class, Mage Class",
    ];

    #[test]
    fn an_item_by_its_description() {
        let d = table_of(&[("Stiletto", None, &[STILETTO_OLD, STILETTO]), ("★ Stiletto", Some(3), &[STAR_STILETTO]), ("Dagger", Some(3), &[DAGGER]), ("Main Gauche", Some(3), &[DAGGER])]);
        assert_eq!(d.identify(STILETTO_READ, "", 3).map(|i| i.name.clone()).as_deref(), Some("Stiletto"));
        assert_eq!(d.identify(STILETTO_READ, "Stil", 0).map(|i| i.name.clone()).as_deref(), Some("Stiletto"));
        // Not an item the title's start does not fit, nor one with fewer slots than cards.
        assert_eq!(d.identify(STILETTO_READ, "Main", 0), None);
        let two_slots = table_of(&[("Stiletto", Some(2), &[STILETTO]), ("Dagger", Some(3), &[DAGGER])]);
        assert_eq!(two_slots.identify(STILETTO_READ, "", 3), None);
        assert!(two_slots.identify(STILETTO_READ, "", 2).is_some());
        // The window shows the bonus lines and the longer list of classes: the other Stiletto.
        let mut star: Vec<&str> = STILETTO_READ.to_vec();
        star.splice(3..3, ["ATK +10, MATK +30, FLEE -20.", "When refined to +5 : FLEE +5,", "CRIT +2.", "When refined to +8 : FLEE +6", "additional, CRIT +4 additional.", "When refined to +10 : FLEE +8", "additional, CRIT +9 additional."]);
        star.push("Ninja Class, Soul Linker Class");
        assert_eq!(d.identify(&star, "", 3).map(|i| i.name.clone()).as_deref(), Some("★ Stiletto"));
        // Two items of one text (but no bound twins): none of them.
        let twins = table_of(&[("Stiletto", None, &[STILETTO]), ("Stiletto Replica", None, &[STILETTO])]);
        assert_eq!(twins.identify(STILETTO_READ, "", 0), None);
        // Two texts nearly as good (the values lost that tell them apart): none.
        let close: Vec<&str> = STILETTO.iter().map(|l| if l.starts_with("Slim test blade") { "Slim test blade with a polished edge and a plain hilt." } else { l }).collect();
        let near = table_of(&[("Stiletto", None, &[STILETTO]), ("Stiletto Edge", None, &[&close])]);
        assert_eq!(near.identify(STILETTO_READ, "", 0), None);
        // Half a description says too little; another window's text is no fit.
        assert_eq!(d.identify(&STILETTO_READ[..2], "", 0), None);
        assert_eq!(d.identify(&STILETTO_READ[3..], "", 0), None, "the first lines lost: every dagger is like it");
        let other = ["A small test hat for", "this check, cute in its own", "way and fine on anyone.", "Type : Costume", "DEF : 0"];
        assert_eq!(d.identify(&other, "", 0), None);
    }

    #[test]
    fn a_bound_twin_is_the_tradable_item() {
        // As in 28995_panel.png: "[Costume] Nordfeld Platinum ..." and its description; the
        // costume and its bound twin have the same text, no store sells the bound one.
        let d = table_of(&[
            ("[Costume] Nordfeld Platinum Helm", Some(1), &[COSTUME]),
            ("[Costume] Nordfeld Platinum Helm (Bound)", Some(1), &[COSTUME]),
            ("Nordfeld Platinum Helm", Some(1), &[&["A test helm of the northern guard.", "MHP + 100, MSP + 50.", "Type : Helm", "DEF : 6", "Position : Upper", "Weight : 30", "Required Level : 50", "Equippable by : All Jobs"]]),
        ]);
        let read = [
            "A copy of a test helm made",
            "for this check only. It looks",
            "like the real one but weighs",
            "nothing at all.",
            "Type : Costume",
            "DEF : O",
            "Position : Upper",
            "Weight :",
            "Required Level : 1",
            "Equippable by : All Jobs",
        ];
        assert_eq!(d.identify(&read, "[Costume] Nordfeld Platinum", 0).map(|i| i.name.clone()).as_deref(), Some("[Costume] Nordfeld Platinum Helm"));
        assert!(d.any_starting("[Costume] Nordfeld Plat") && !d.any_starting("Fatal Boulde") && !d.any_starting(""));
        // Only the bound one of that text: it.
        let bound = table_of(&[("[Costume] Nordfeld Platinum Helm (Bound)", Some(1), &[COSTUME])]);
        assert_eq!(bound.identify(&read, "[Costume]", 0).map(|i| i.name.clone()).as_deref(), Some("[Costume] Nordfeld Platinum Helm (Bound)"));
    }

    #[test]
    fn words_read_with_slips() {
        let w = |s: &str| text_words(s);
        assert_eq!(w("Equippable by : All -lobs"), ["equippable", "by", "all", "lobs"]);
        assert_eq!(w("Nordfeld's"), ["nordfeld", "s"]);
        assert!(same_word("daguer", "dagger") && same_word("gendert", "gender") && !same_word("lobs", "jobs") && !same_word("swordsrnan", "swordsman"));
        assert_eq!(in_order(&w("a b x c"), &w("a b c d")), 3);
        assert_eq!(in_order(&w("c b a"), &w("a b c")), 1);
    }

    /// What an item window shows of `text` as the OCR reads it (as in 18236_panel.txt): rows of
    /// at most 30 signs, no rules, the grey values of "ATK" and "Weapon Level" lost and the type's
    /// last letter misread ("Type : Daguer").
    fn as_read(text: &Text) -> Vec<String> {
        let mut rows = Vec::new();
        for l in text.lines.iter().filter(|l| !is_rule(l)) {
            let shown = plain(l);
            let shown = ["ATK :", "Weapon Level :"].into_iter().find(|label| shown.starts_with(label)).map_or(shown.as_str(), |label| label);
            let mut row = String::new();
            for w in shown.split_whitespace() {
                if !row.is_empty() && row.chars().count() + 1 + w.chars().count() > 30 {
                    rows.push(std::mem::take(&mut row));
                }
                if !row.is_empty() {
                    row.push(' ');
                }
                row.push_str(w);
            }
            if row.starts_with("Type : ") && row.split_whitespace().last().is_some_and(|w| w.chars().count() >= 5) {
                row.pop();
                row.push('x');
            }
            if !row.is_empty() {
                rows.push(row);
            }
        }
        rows
    }

    /// With the game installed: the items of the captures (18236 and 4541_panel.png) by their
    /// descriptions as the client has them, read as an item window shows them.
    #[test]
    fn items_by_their_description_in_the_installed_client() {
        let Some(d) = client() else { return };
        let stiletto = d.get("Stiletto").expect("Stiletto");
        assert!(!stiletto.texts.is_empty());
        for t in &stiletto.texts {
            let read = as_read(t);
            let read: Vec<&str> = read.iter().map(String::as_str).collect();
            assert_eq!(d.identify(&read, "", 3).map(|i| i.name.clone()).as_deref(), Some("Stiletto"), "{read:?}");
        }
        // The costume and its bound twin, the same text: the tradable one.
        let cap = d.get("[Costume] Monochrome Cap").expect("[Costume] Monochrome Cap");
        assert!(d.get("[Costume] Monochrome Cap (Bound)").is_some_and(|b| b.texts.iter().any(|t| cap.texts.iter().any(|c| c.lines == t.lines))));
        let read = as_read(&cap.texts[0]);
        let read: Vec<&str> = read.iter().map(String::as_str).collect();
        assert_eq!(d.identify(&read, "[Costume] Monochrome Cap", 0).map(|i| i.name.clone()).as_deref(), Some("[Costume] Monochrome Cap"), "{read:?}");
        // Without the name's start the hat's text is that of other items too.
        assert!(d.identify(&read, "", 0).is_none_or(|i| i.name == "[Costume] Monochrome Cap"));
    }
}
