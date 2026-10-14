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
/// The id ranges of the enchantments in the client (card-like items that are no cards), as in
/// `tools/enchants.py`.
const ENCHANT_IDS: [(u32, u32); 3] = [(4700, 4999), (29000, 29999), (310000, 311999)];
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
            let name = name.trim();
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
            let enchant = !card && ENCHANT_IDS.iter().any(|(a, b)| (*a..=*b).contains(&id));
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

    /// The client in this game folder.
    pub fn read(game_dir: &Path) -> Option<Descriptions> {
        let system = game_dir.join("System");
        let info = std::fs::read(system.join("iteminfo_enUS.lub")).ok()?;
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

/// Whether an affix of a piece is an enchantment (and no random option): spelled exactly like
/// one of the game's enchantments, as the market keeps them.
pub fn is_enchant(affix: &str) -> bool {
    static LIST: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    let list = LIST.get_or_init(|| ENCHANTS.lines().map(str::trim).filter(|l| !l.starts_with('#') && !l.is_empty()).map(str::to_lowercase).collect());
    list.contains(&affix.trim().to_lowercase())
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
        if std::thread::Builder::new().name("grindwatch-itemdesc".into()).spawn(load).is_err() {
            s.busy = false;
        }
    }
    None
}

/// Whether the client is being read (the window repaints a moment later).
pub fn pending() -> bool {
    store().busy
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
}
