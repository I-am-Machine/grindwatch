//! What the calculator needs from the game, read from the player's own windows by OCR: the
//! item names of the equipment window (Alt+Q) and the six stats of the status window (Alt+A).
//!
//! The equipment window lists the items in two columns of five slots beside the character
//! preview (see `portrait::equip_panel`). Long names wrap onto a second line in the middle of a
//! word and are cut ("…") when they need a third; a refine shows as "+7 " in front of the name.
//! Cards are not shown there at all.
//!
//! The calculator (Landgris RO Calculator) has no item database of its own: every item in it is
//! one the player entered, with its effects, in the calculator's equipment list. So an item read
//! here is matched by name against that list ([`best_match`]); one that is not in it yet goes
//! into its slot by name only, for the player to fill in once.

use crate::TextLine;
use serde::{Deserialize, Serialize};

/// Rows of the equipment window per column, and their height in pixels (the window is drawn at
/// a fixed size whatever the client size).
pub const ROWS: usize = 5;
pub const ROW_H: f32 = 26.0;
/// Text area of a column relative to the preview border: the left column's text ends a few
/// pixels before the left border (its icon sits further left), the right column's text starts
/// right after the right border (its icon sits at the far right).
pub const LEFT_TEXT: (i32, u32) = (-84, 80);
pub const RIGHT_TEXT: (i32, u32) = (58, 80);

/// The equipment window around the preview's left border column and the top of the item list
/// (`portrait::equip_panel`), measured on tests/fixtures/portrait_equip0.png and
/// portrait_equip3.png: its left and right border columns, the first row of its title bar
/// ("Equipped Items", `TITLE_H` rows, rounded at the top corners) and its bottom border row.
/// The window is drawn at a fixed size whatever the client size: 280 x 194 pixels.
pub const WINDOW_LEFT: i32 = -113;
pub const WINDOW_RIGHT: i32 = 166;
pub const WINDOW_TOP: i32 = -37;
pub const WINDOW_BOTTOM: i32 = 156;
pub const TITLE_H: i32 = 16;

/// The tab strip of the equipment window ("Normal Eq…", "Special Eq…", "Title", "Damage Di…"):
/// four tabs of this width from the window's left edge (`WINDOW_LEFT`). A line of this grey runs
/// under the tabs, except under the open one.
const TAB_W: i32 = 70;
const TAB_LINE: [u8; 3] = [0xce; 3];

/// The whole equipment window, title bar included, as (x, y, w, h) in the picture's pixels, from
/// `portrait::equip_panel`'s `bx` and `top`.
pub fn window_rect(bx: u32, top: u32) -> (i32, i32, i32, i32) {
    (bx as i32 + WINDOW_LEFT, top as i32 + WINDOW_TOP, WINDOW_RIGHT - WINDOW_LEFT + 1, WINDOW_BOTTOM - WINDOW_TOP + 1)
}

/// The title of the character's own equipment window, "Equipped Items", as the client draws it
/// (crisp 1 px letters, dark on the light title bar): rows 2 to 13 of the window, from 18 px
/// right of its left edge. Another player's equipment (opened from the party list) comes in the
/// same window with that player's name in the title: its preview and its items are not this
/// character's.
const OWN_TITLE: [&str; 12] = [
    ".................................................#.......................................",
    "######...............#...........................#.....###..#............................",
    "#................................................#......#...#............................",
    "#.......#####.#....#.#.#.###..#.###...####...#####......#..####..####..####.###...###....",
    "#......#....#.#....#.#.##...#.##...#.#....#.#....#......#...#...#....#.#...#...#.#.......",
    "######.#....#.#....#.#.#....#.#....#.#....#.#....#......#...#...#....#.#...#...#.#.......",
    "#......#....#.#....#.#.#....#.#....#.######.#....#......#...#...######.#...#...#..##.....",
    "#......#....#.#....#.#.#....#.#....#.#......#....#......#...#...#......#...#...#....#....",
    "#......#...##.#...##.#.#....#.#....#.#....#.#...##......#...#...#....#.#...#...#....#....",
    "######..###.#..###.#.#.#####..#####...####...###.#.....###...##..####..#...#...#.###.....",
    "............#..........#......#..........................................................",
    "............#..........#......#..........................................................",
];
const OWN_TITLE_AT: (i32, i32) = (18, 2);
/// Pixels of the title that may differ (the cursor passing by).
const OWN_TITLE_MAX_MISS: usize = 6;

/// Whether the equipment window at `bx`, `top` (see `portrait::equip_panel`) is the character's
/// own: its title reads "Equipped Items". False as well where the title bar is out of the picture.
pub fn own_window(frame: &crate::imageops::Rgba, bx: u32, top: u32) -> bool {
    let (x0, y0) = (bx as i32 + WINDOW_LEFT + OWN_TITLE_AT.0, top as i32 + WINDOW_TOP + OWN_TITLE_AT.1);
    let mut miss = 0;
    for (dy, row) in OWN_TITLE.iter().enumerate() {
        for (dx, c) in row.bytes().enumerate() {
            let (x, y) = (x0 + dx as i32, y0 + dy as i32);
            if x < 0 || y < 0 || x as u32 >= frame.w || y as u32 >= frame.h {
                return false;
            }
            let p = frame.px(x as u32, y as u32);
            let dark = p[0].max(p[1]).max(p[2]) < 120;
            if dark != (c == b'#') {
                miss += 1;
                if miss > OWN_TITLE_MAX_MISS {
                    return false;
                }
            }
        }
    }
    true
}

/// Which tab of the equipment window is open, from the line under the tab strip (a few rows above
/// the item list at `top`). `Some(true)`: the first tab, the worn equipment; `Some(false)`:
/// another tab (costumes, shadow gear, titles), whose names are no gear for the calculator;
/// `None`: the line is not to be seen (covered, another skin), so nothing can be told.
pub fn normal_tab(frame: &crate::imageops::Rgba, bx: u32, top: u32) -> Option<bool> {
    let left = bx as i32 + WINDOW_LEFT;
    for y in (top as i32 - 6).max(0)..top as i32 {
        // Share of line pixels under each tab, without its edge columns.
        let shares: Vec<f32> = (0..4)
            .map(|t| {
                let xs = (left + t * TAB_W + 3..left + (t + 1) * TAB_W - 3).filter(|x| *x >= 0 && (*x as u32) < frame.w);
                let (n, hit) = xs.fold((0, 0), |(n, hit), x| (n + 1, hit + crate::pixel::near(&frame.px(x as u32, y as u32), TAB_LINE, 8) as u32));
                if n == 0 {
                    0.0
                } else {
                    hit as f32 / n as f32
                }
            })
            .collect();
        let gaps: Vec<usize> = (0..4).filter(|&t| shares[t] < 0.2).collect();
        if gaps.len() == 1 && shares.iter().filter(|&&v| v > 0.8).count() == 3 {
            return Some(gaps[0] == 0);
        }
    }
    None
}

/// A slot of the equipment window. Order: left column top to bottom, then the right column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Slot {
    HeadTop,
    HeadLow,
    Weapon,
    Garment,
    AccLeft,
    HeadMid,
    Armor,
    Shield,
    Shoes,
    AccRight,
}

impl Slot {
    pub const ALL: [Slot; 10] =
        [Slot::HeadTop, Slot::HeadLow, Slot::Weapon, Slot::Garment, Slot::AccLeft, Slot::HeadMid, Slot::Armor, Slot::Shield, Slot::Shoes, Slot::AccRight];

    /// The slot at `row` (0..5) of the left (`right == false`) or right column.
    pub fn at(right: bool, row: usize) -> Option<Slot> {
        (row < ROWS).then(|| Self::ALL[row + if right { ROWS } else { 0 }])
    }

    /// Index of the slot in the calculator's `equipspartlist`, and its id there.
    pub fn calc(self) -> (usize, &'static str) {
        match self {
            Slot::Weapon => (0, "weaponr"),
            Slot::Shield => (1, "weaponl"),
            Slot::HeadTop => (2, "helm"),
            Slot::HeadMid => (3, "helm1"),
            Slot::HeadLow => (4, "helm2"),
            Slot::Armor => (5, "armor"),
            Slot::Garment => (6, "robe"),
            Slot::Shoes => (7, "shoes"),
            Slot::AccLeft => (8, "acc1"),
            Slot::AccRight => (9, "acc2"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Slot::HeadTop => "Kopf oben",
            Slot::HeadMid => "Kopf Mitte",
            Slot::HeadLow => "Kopf unten",
            Slot::Armor => "Rüstung",
            Slot::Weapon => "Waffe",
            Slot::Shield => "Schild",
            Slot::Garment => "Umhang",
            Slot::Shoes => "Schuhe",
            Slot::AccLeft => "Accessoire 1",
            Slot::AccRight => "Accessoire 2",
        }
    }

    /// Slots an item saved in the calculator for this one may come from: the three head slots
    /// (a headgear covering two shows in both), both accessories, both hands.
    fn group(id: &str) -> u8 {
        match id {
            "helm" | "helm1" | "helm2" => 1,
            "acc1" | "acc2" => 2,
            "weaponr" | "weaponl" => 3,
            "armor" => 4,
            "robe" => 5,
            "shoes" => 6,
            _ => 0,
        }
    }

    pub fn fits(self, calc_id: &str) -> bool {
        let g = Self::group(calc_id);
        g != 0 && g == Self::group(self.calc().1)
    }
}

/// One item of the equipment window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EquipItem {
    pub slot: Slot,
    /// The name without the refine, as read (joined over its two lines, "…" removed).
    pub name: String,
    pub refine: Option<u8>,
    /// The name was cut by the game (ended in "…"): only its start is known.
    pub cut: bool,
}

impl EquipItem {
    /// The name as the game shows it, with the refine.
    pub fn shown(&self) -> String {
        let mut s = match self.refine {
            Some(r) => format!("+{} {}", r, self.name),
            None => self.name.clone(),
        };
        if self.cut {
            s.push('…');
        }
        s
    }
}

/// Splits "+7 Hill Patrol Boots" into the refine and the name.
pub fn split_refine(s: &str) -> (Option<u8>, String) {
    let t = s.trim();
    let rest = t.strip_prefix('+').or_else(|| t.strip_prefix('＋'));
    if let Some(rest) = rest {
        let rest = rest.trim_start();
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && digits.len() <= 2 {
            let name = rest[digits.len()..].trim_start();
            if name.chars().next().is_some_and(|c| c.is_alphabetic()) {
                return (digits.parse().ok(), name.to_string());
            }
        }
    }
    (None, t.to_string())
}

/// Joins the two lines of a wrapped name. The game breaks inside words ("Nordfeld Plati" +
/// "num Helm"), so a second line starting in lower case continues the word; one starting with a
/// capital, a digit or a sign is the next word.
pub fn join_wrapped(a: &str, b: &str) -> String {
    let (a, b) = (a.trim_end(), b.trim_start());
    if a.is_empty() {
        return b.to_string();
    }
    if b.is_empty() {
        return a.to_string();
    }
    let a_letter = a.chars().last().is_some_and(|c| c.is_alphabetic());
    let b_lower = b.chars().next().is_some_and(|c| c.is_lowercase());
    if a_letter && b_lower {
        format!("{}{}", a, b)
    } else {
        format!("{} {}", a, b)
    }
}

/// Removes the cut mark and OCR crumbs at the ends; tells whether the name was cut.
pub fn clean_name(s: &str) -> (String, bool) {
    let mut t = s.trim().to_string();
    let mut cut = false;
    loop {
        let before = t.len();
        for tail in ["…", "...", "..", ",.", ".,", ",,"] {
            if let Some(x) = t.strip_suffix(tail) {
                t = x.trim_end().to_string();
                cut = true;
            }
        }
        if t.len() == before {
            break;
        }
    }
    // Stray marks OCR makes of icon edges and separators.
    let t = t.trim_matches(|c: char| matches!(c, '|' | '_' | '-' | '~' | '\'' | '"' | '`' | '©' | '®' | '•' | '·' | '»' | '«' | ':' | ';') || c.is_whitespace());
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    (t, cut)
}

/// The items of one column from its OCR lines. `lines` are in pixels relative to the top of the
/// item list (the top of the preview border), so line centres fall into rows of [`ROW_H`].
pub fn parse_column(lines: &[TextLine], right: bool) -> Vec<EquipItem> {
    let mut rows: Vec<Vec<&TextLine>> = vec![Vec::new(); ROWS];
    for l in lines {
        if l.text.trim().is_empty() {
            continue;
        }
        let cy = l.y + l.h / 2.0;
        if cy < 0.0 {
            continue;
        }
        let r = (cy / ROW_H) as usize;
        if r < ROWS {
            rows[r].push(l);
        }
    }
    let mut out = Vec::new();
    for (r, mut ls) in rows.into_iter().enumerate() {
        ls.sort_by(|a, b| a.y.total_cmp(&b.y));
        let joined = ls.iter().fold(String::new(), |acc, l| join_wrapped(&acc, &l.text));
        let (refine, rest) = split_refine(&joined);
        let (name, cut) = clean_name(&rest);
        // A name has letters; an empty slot shows only a faint placeholder (OCR crumbs).
        if name.chars().filter(|c| c.is_alphabetic()).count() < 3 {
            continue;
        }
        if let Some(slot) = Slot::at(right, r) {
            out.push(EquipItem { slot, name, refine, cut });
        }
    }
    out
}

/// Both columns together; an item covering two slots (a headgear on top and middle, a
/// two-handed weapon in both hands) shows in each of them but counts once, in its first slot.
pub fn parse_window(left: &[TextLine], right: &[TextLine]) -> Vec<EquipItem> {
    let mut items = parse_column(left, false);
    items.extend(parse_column(right, true));
    let mut out: Vec<EquipItem> = Vec::new();
    for it in items {
        let twin = out.iter().any(|o| {
            let pair = matches!(
                (o.slot, it.slot),
                (Slot::HeadTop, Slot::HeadMid) | (Slot::HeadTop, Slot::HeadLow) | (Slot::HeadMid, Slot::HeadLow) | (Slot::Weapon, Slot::Shield)
            );
            pair && norm(&o.name) == norm(&it.name)
        });
        if !twin {
            out.push(it);
        }
    }
    out.sort_by_key(|i| i.slot.calc().0);
    out
}

/// Lower-case letters and digits only, with the characters OCR confuses folded together (0/o,
/// 1/i/l/|, 5/s): what is compared when matching names. Both sides are folded the same way.
pub fn norm(s: &str) -> String {
    let (_, name) = split_refine(s);
    let name = strip_slots(&name);
    name.chars()
        .map(|c| match c {
            '|' | '!' => 'l',
            c => c,
        })
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            '0' => 'o',
            '1' | 'i' => 'l',
            '5' => 's',
            c => c,
        })
        .collect()
}

/// "Quick Hood [1]" → "Quick Hood".
fn strip_slots(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// An item of the player's equipment list in the calculator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbItem {
    pub uuid: String,
    /// Slot id in the calculator (`helm`, `weaponr`, …).
    pub part: String,
    pub name: String,
}

/// How well an item name read from the game fits a name in the calculator, 0..=1.
pub fn name_score(read: &str, cut: bool, cand: &str) -> f64 {
    let (a, b) = (norm(read), norm(cand));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    // A name the game cut (or one filling both lines, which may be cut without the mark) is the
    // start of the full name.
    if a.len() >= 8 && b.starts_with(&a) {
        return if cut { 0.97 } else { 0.93 };
    }
    let full = strsim::normalized_levenshtein(&a, &b);
    let prefix = if a.len() >= 8 && b.len() > a.len() {
        let head: String = b.chars().take(a.chars().count()).collect();
        strsim::normalized_levenshtein(&a, &head) * if cut { 0.95 } else { 0.9 }
    } else {
        0.0
    };
    full.max(prefix)
}

/// Lowest score taken as the same item: one or two OCR slips in a name of ordinary length.
pub const MATCH_MIN: f64 = 0.84;

/// The calculator item `item` is, if any: the best name fit among items saved for a fitting
/// slot. Among equally good names the one saved with the same refine in its name wins, then the
/// newest (the calculator keeps the newest first).
pub fn best_match<'a>(item: &EquipItem, db: &'a [DbItem]) -> Option<&'a DbItem> {
    let refine_tag = item.refine.map(|r| format!("+{}", r));
    let mut best: Option<(f64, &DbItem)> = None;
    for d in db.iter().filter(|d| item.slot.fits(&d.part)) {
        let mut s = name_score(&item.name, item.cut, &d.name);
        if s < MATCH_MIN {
            continue;
        }
        // An entry saved with the refine in its name is meant for that refine.
        let (r, _) = split_refine(&d.name);
        if let Some(r) = r {
            s += if Some(format!("+{}", r)) == refine_tag { 0.005 } else { -0.005 };
        }
        if best.map_or(true, |(b, _)| s > b) {
            best = Some((s, d));
        }
    }
    best.map(|(_, d)| d)
}

// ---------------------------------------------------------------------------------------
// Status window

pub const STATS: [&str; 6] = ["STR", "AGI", "VIT", "INT", "DEX", "LUK"];

/// The six stats as the status window shows them: (base, bonus).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusRead {
    pub stats: [Option<(u32, u32)>; 6],
}

impl StatusRead {
    pub fn found(&self) -> usize {
        self.stats.iter().filter(|s| s.is_some()).count()
    }
}

/// OCR lines on the same text row merged into one, left to right: a label and its value often
/// come as separate lines.
pub fn merge_rows(lines: &[TextLine]) -> Vec<TextLine> {
    let mut ls: Vec<TextLine> = lines.iter().filter(|l| !l.text.trim().is_empty()).cloned().collect();
    ls.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut rows: Vec<Vec<TextLine>> = Vec::new();
    for l in ls {
        let cy = l.y + l.h / 2.0;
        let row = rows.iter_mut().find(|r| {
            let last = r.last().unwrap();
            let rc = last.y + last.h / 2.0;
            let gap = l.x - (last.x + last.w);
            (rc - cy).abs() <= last.h.max(l.h) * 0.45 && gap < 70.0 && gap > -10.0
        });
        match row {
            Some(r) => r.push(l),
            None => rows.push(vec![l]),
        }
    }
    rows.into_iter()
        .map(|r| {
            let x = r.iter().map(|l| l.x).fold(f32::MAX, f32::min);
            let y = r.iter().map(|l| l.y).fold(f32::MAX, f32::min);
            let x1 = r.iter().map(|l| l.x + l.w).fold(f32::MIN, f32::max);
            let y1 = r.iter().map(|l| l.y + l.h).fold(f32::MIN, f32::max);
            TextLine { text: r.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" "), x, y, w: x1 - x, h: y1 - y }
        })
        .collect()
}

/// Which stat a word is, allowing the usual OCR slips (l/1/| for I, 0 for O, 5 for S).
fn stat_label(word: &str) -> Option<usize> {
    let mut c: Vec<char> = word
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '|')
        .map(|c| match c.to_ascii_uppercase() {
            '0' => 'O',
            '5' => 'S',
            u => u,
        })
        .collect();
    if c.len() != 3 {
        return None;
    }
    // An I read as l, 1 or | ("lnt", "Vlt", "Ag1"); the L of LUK stays.
    let is_i = |x: char| matches!(x, 'L' | '1' | '|');
    if is_i(c[0]) && c[1] == 'N' {
        c[0] = 'I';
    }
    if c[0] == 'V' && is_i(c[1]) {
        c[1] = 'I';
    }
    if c[0] == 'A' && c[1] == 'G' && is_i(c[2]) {
        c[2] = 'I';
    }
    let w: String = c.into_iter().collect();
    STATS.iter().position(|s| *s == w)
}

/// "90 + 12", "90+12", "90 +12 3" (the cost of the next point may follow), "90".
fn stat_value(rest: &str) -> Option<(u32, u32)> {
    let t: String = rest.chars().map(|c| match c {
        'O' | 'o' => '0',
        'l' | 'I' | '|' => '1',
        '＋' => '+',
        c => c,
    }).collect();
    let mut nums = Vec::new();
    let mut plus_at = None;
    let mut cur = String::new();
    for c in t.chars() {
        if c.is_ascii_digit() {
            cur.push(c);
            continue;
        }
        if !cur.is_empty() {
            nums.push(cur.parse::<u32>().ok()?);
            cur.clear();
        }
        if c == '+' && plus_at.is_none() {
            plus_at = Some(nums.len());
        }
        if c.is_alphabetic() {
            break;
        }
    }
    if !cur.is_empty() {
        nums.push(cur.parse::<u32>().ok()?);
    }
    let base = *nums.first()?;
    let bonus = match plus_at {
        Some(1) => nums.get(1).copied().unwrap_or(0),
        _ => 0,
    };
    ((1..=150).contains(&base) && bonus <= 300).then_some((base, bonus))
}

/// The result of looking for the status window in OCR lines of a whole client.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusScan {
    /// All six (or five of them, the window partly covered) stats with values in one column.
    pub read: Option<StatusRead>,
    /// Where stat labels were seen (left, top, right, bottom), even without readable values:
    /// the area a debug picture is cut from.
    pub area: Option<(f32, f32, f32, f32)>,
    /// How many different stat labels were seen.
    pub labels: usize,
}

/// Looks for the six stat rows of the status window: label words at the start of rows that
/// stand in one column, one below the other.
pub fn parse_status(lines: &[TextLine]) -> StatusScan {
    let rows = merge_rows(lines);
    let mut hits: Vec<(usize, &TextLine, Option<(u32, u32)>)> = Vec::new();
    for r in &rows {
        let t = r.text.trim();
        let mut words = t.split_whitespace();
        let Some(first) = words.next() else { continue };
        // "Str90" without a space.
        let (label, rest) = match stat_label(first) {
            Some(i) => (Some(i), t[first.len()..].to_string()),
            None if first.len() > 3 && first.is_char_boundary(3) => (stat_label(&first[..3]), t[3..].to_string()),
            None => (None, String::new()),
        };
        if let Some(i) = label {
            hits.push((i, r, stat_value(&rest)));
        }
    }
    let mut scan = StatusScan::default();
    if hits.is_empty() {
        return scan;
    }
    // The column with the most different labels: rows starting within a few pixels.
    let mut best: Vec<&(usize, &TextLine, Option<(u32, u32)>)> = Vec::new();
    for h in &hits {
        let col: Vec<_> = hits.iter().filter(|o| (o.1.x - h.1.x).abs() <= 12.0).collect();
        let distinct = |v: &Vec<&(usize, &TextLine, Option<(u32, u32)>)>| {
            let mut s: Vec<usize> = v.iter().map(|x| x.0).collect();
            s.sort();
            s.dedup();
            s.len()
        };
        if distinct(&col) > distinct(&best) {
            best = col;
        }
    }
    let mut labels: Vec<usize> = best.iter().map(|x| x.0).collect();
    labels.sort();
    labels.dedup();
    scan.labels = labels.len();
    let l = best.iter().map(|x| x.1.x).fold(f32::MAX, f32::min);
    let t = best.iter().map(|x| x.1.y).fold(f32::MAX, f32::min);
    let r = best.iter().map(|x| x.1.x + x.1.w).fold(f32::MIN, f32::max);
    let b = best.iter().map(|x| x.1.y + x.1.h).fold(f32::MIN, f32::max);
    if scan.labels >= 3 {
        scan.area = Some((l, t, r, b));
    }
    // In window order (STR at the top, LUK at the bottom) and evenly spaced: not six stray words.
    let mut ordered: Vec<_> = best.iter().filter(|x| x.2.is_some()).collect();
    ordered.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
    let in_order = ordered.windows(2).all(|w| w[0].0 < w[1].0);
    let mut read = StatusRead::default();
    for x in &ordered {
        read.stats[x.0] = x.2;
    }
    if in_order && read.found() >= 5 {
        let ys: Vec<f32> = ordered.iter().map(|x| x.1.y).collect();
        let steps: Vec<f32> = ys.windows(2).map(|w| w[1] - w[0]).collect();
        let min = steps.iter().copied().fold(f32::MAX, f32::min);
        let max = steps.iter().copied().fold(f32::MIN, f32::max);
        // A missing row doubles one step.
        if min > 4.0 && max <= min * 2.3 {
            scan.read = Some(read);
        }
    }
    scan
}

/// "Base Lv. 53  Job Lv. 54" (the label of the EXP strip) → 54. OCR mangles the small "Lv."
/// ("Ly,", "1v", "Lv.52"), so up to a few other characters may stand between "Job" and the number.
pub fn parse_job_level(text: &str) -> Option<u32> {
    let t = text.to_lowercase().replace("j0b", "job");
    let at = t.find("job")?;
    let rest: Vec<char> = t[at + 3..].chars().collect();
    let first = rest.iter().position(|c| c.is_ascii_digit())?;
    if first > 6 {
        return None;
    }
    let digits: String = rest[first..].iter().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok().filter(|l| (1..=70).contains(l))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_title_is_read_in_the_captures_only_where_it_stands() {
        assert!(OWN_TITLE.iter().all(|r| r.len() == OWN_TITLE[0].len()));
        crate::skip_without_fixtures!();
        for name in ["portrait_equip0.png", "portrait_equip3.png"] {
            let f = crate::imageops::load_png_rgba(&crate::testdata::path().join(name)).unwrap();
            let (bx, top) = crate::portrait::equip_panel(&f).unwrap();
            assert!(own_window(&f, bx, top), "{name}");
            // The title bar cut off, or another title (the letters wiped): not the own window.
            assert!(!own_window(&f, bx, top + 40), "{name}: shifted");
            let mut wiped = f.clone();
            let (x0, y0) = (bx as i32 + WINDOW_LEFT + OWN_TITLE_AT.0, top as i32 + WINDOW_TOP + OWN_TITLE_AT.1);
            for y in y0..y0 + OWN_TITLE.len() as i32 {
                for x in x0..x0 + OWN_TITLE[0].len() as i32 {
                    let i = ((y as u32 * wiped.w + x as u32) * 4) as usize;
                    wiped.data[i..i + 3].copy_from_slice(&[0xf4, 0xf4, 0xf4]);
                }
            }
            assert!(!own_window(&wiped, bx, top), "{name}: wiped");
            assert!(crate::portrait::from_equip_window(&wiped).is_none(), "{name}: portrait from another player's window");
        }
    }

    fn line(text: &str, x: f32, y: f32) -> TextLine {
        TextLine { text: text.into(), x, y, w: text.len() as f32 * 5.5, h: 9.0 }
    }

    /// Lines as Windows OCR gives them for tests/fixtures/portrait_equip0.png, relative to the
    /// top of the item list (two text lines per row at +4 and +14).
    fn equip0() -> (Vec<TextLine>, Vec<TextLine>) {
        let left = vec![
            line("Nordfeld Plati", 2.0, 4.0),
            line("num Helm", 2.0, 14.0),
            line("Clown Nose", 2.0, 35.0),
            line("Double Magic", 2.0, 56.0),
            line("Boulder Sag", 2.0, 66.0),
            line("Quick Hood", 2.0, 87.0),
            line("Teleport Clip", 2.0, 113.0),
        ];
        let right = vec![
            line("Nordium Plate", 1.0, 35.0),
            line("+4 Cranial Silv", 1.0, 56.0),
            line("er Guard", 1.0, 66.0),
            line("+7 Hill Patrol", 1.0, 82.0),
            line("Boots", 1.0, 92.0),
            line("Healing Clip", 1.0, 113.0),
        ];
        (left, right)
    }

    #[test]
    fn equipment_window_of_fixture_0() {
        let (l, r) = equip0();
        let items = parse_window(&l, &r);
        let got: Vec<(Slot, String, Option<u8>)> = items.iter().map(|i| (i.slot, i.name.clone(), i.refine)).collect();
        assert_eq!(
            got,
            vec![
                (Slot::Weapon, "Double Magic Boulder Sag".into(), None),
                (Slot::Shield, "Cranial Silver Guard".into(), Some(4)),
                (Slot::HeadTop, "Nordfeld Platinum Helm".into(), None),
                (Slot::HeadLow, "Clown Nose".into(), None),
                (Slot::Armor, "Nordium Plate".into(), None),
                (Slot::Garment, "Quick Hood".into(), None),
                (Slot::Shoes, "Hill Patrol Boots".into(), Some(7)),
                (Slot::AccLeft, "Teleport Clip".into(), None),
                (Slot::AccRight, "Healing Clip".into(), None),
            ]
        );
        assert_eq!(items[6].shown(), "+7 Hill Patrol Boots");
    }

    #[test]
    fn equipment_window_of_fixture_3_with_cut_names() {
        // tests/fixtures/portrait_equip3.png: empty slots, a cut weapon name, wrapped names.
        let left = vec![
            line("Nordfeld Plati", 2.0, 4.0),
            line("num Helm", 2.0, 14.0),
            line("+8 Triple Fata", 2.0, 56.0),
            line("l Boulder C...", 2.0, 66.0),
            line("+7 Baby Shar", 2.0, 82.0),
            line("k Muffler", 2.0, 92.0),
        ];
        let right = vec![line("Nordfeld Man", 1.0, 30.0), line("tle", 1.0, 40.0), line("Cranial Silver G", 1.0, 56.0), line("uard", 1.0, 66.0), line("+7 Hill Patrol", 1.0, 82.0), line("Boots", 1.0, 92.0)];
        let items = parse_window(&left, &right);
        let weapon = items.iter().find(|i| i.slot == Slot::Weapon).unwrap();
        assert_eq!((weapon.name.as_str(), weapon.refine, weapon.cut), ("Triple Fatal Boulder C", Some(8), true));
        assert_eq!(weapon.shown(), "+8 Triple Fatal Boulder C…");
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["Triple Fatal Boulder C", "Cranial Silver Guard", "Nordfeld Platinum Helm", "Nordfeld Mantle", "Baby Shark Muffler", "Hill Patrol Boots"]);
        assert!(items.iter().all(|i| i.slot != Slot::HeadLow && i.slot != Slot::AccLeft));
    }

    #[test]
    fn text_columns_of_the_real_windows() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path();
        for (name, at) in [("portrait_equip0.png", (132, 55)), ("portrait_equip3.png", (133, 60))] {
            let img = crate::imageops::load_png_rgba(&dir.join(name)).unwrap();
            let (bx, y) = crate::portrait::equip_panel(&img).unwrap();
            assert_eq!((bx, y), at, "{}", name);
            // Both text columns and all five rows lie inside the window.
            assert!(bx as i32 + LEFT_TEXT.0 > 0 && bx as i32 + RIGHT_TEXT.0 + RIGHT_TEXT.1 as i32 <= img.w as i32);
            assert!(y as f32 + ROWS as f32 * ROW_H <= img.h as f32);
        }
    }

    #[test]
    fn whole_window_of_the_real_windows() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path();
        let border = |p: [u8; 4]| crate::pixel::near(&[p[0], p[1], p[2]], [0xc6; 3], 4);
        // The title bar's blue, light at the top, and the game around the window: darker.
        let title = |p: [u8; 4]| p[2] > 190 && p[2] > p[0] + 20;
        let outside = |p: [u8; 4]| (p[0] as u32 + p[1] as u32 + p[2] as u32) < 300;
        for name in ["portrait_equip0.png", "portrait_equip3.png"] {
            let img = crate::imageops::load_png_rgba(&dir.join(name)).unwrap();
            let (bx, top) = crate::portrait::equip_panel(&img).unwrap();
            let (x, y, w, h) = window_rect(bx, top);
            assert_eq!((w, h), (280, 194), "{name}");
            let px = |x: i32, y: i32| img.px(x as u32, y as u32);
            // Border columns left and right, from the item list down to the bottom row.
            for yy in [top as i32 + 5, top as i32 + 40, y + h - 3] {
                assert!(border(px(x, yy)) && border(px(x + w - 1, yy)), "{name} {yy}");
                assert!(outside(px(x - 1, yy)) && outside(px(x + w, yy)), "{name} {yy}");
            }
            // The title bar starts on the first row (its corners are rounded), the game above it.
            for xx in [x + 10, x + 40, x + w - 40, x + w - 10] {
                assert!(title(px(xx, y)) && title(px(xx, y + TITLE_H - 1)), "{name} {xx}");
                assert!(outside(px(xx, y - 1)), "{name} {xx}");
            }
            // The bottom border row, the game below it.
            assert!(border(px(x + w / 2, y + h - 1)) && outside(px(x + 40, y + h)), "{name}");
        }
    }

    #[test]
    fn only_the_first_tab_is_gear() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path();
        let img = crate::imageops::load_png_rgba(&dir.join("portrait_equip0.png")).unwrap();
        let (bx, top) = crate::portrait::equip_panel(&img).unwrap();
        assert_eq!(normal_tab(&img, bx, top), Some(true));
        let img3 = crate::imageops::load_png_rgba(&dir.join("portrait_equip3.png")).unwrap();
        let (bx3, top3) = crate::portrait::equip_panel(&img3).unwrap();
        assert_eq!(normal_tab(&img3, bx3, top3), Some(true));
        // The second tab open: the line runs under the first tab and has its gap under the second.
        let mut other = img.clone();
        let y = top - 3;
        let left = (bx as i32 + WINDOW_LEFT) as u32;
        let paint = |img: &mut crate::imageops::Rgba, x0: u32, x1: u32, c: [u8; 3]| {
            for x in x0..x1 {
                let i = ((y * img.w + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&c);
            }
        };
        paint(&mut other, left + 1, left + 70, TAB_LINE);
        paint(&mut other, left + 71, left + 139, [255; 3]);
        assert_eq!(normal_tab(&other, bx, top), Some(false));
        // No line at all (covered): unknown.
        let mut none = img.clone();
        paint(&mut none, left, left + 280, [255; 3]);
        assert_eq!(normal_tab(&none, bx, top), None);
    }

    #[test]
    fn placeholders_and_crumbs_are_no_items() {
        let left = vec![line("©", 30.0, 30.0), line("_ -", 2.0, 60.0), line("|", 2.0, 87.0)];
        assert!(parse_column(&left, false).is_empty());
    }

    #[test]
    fn a_headgear_on_two_slots_counts_once() {
        let left = vec![line("Magician Hat", 2.0, 4.0)];
        let right = vec![line("Magician Hat", 1.0, 4.0)];
        let items = parse_window(&left, &right);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].slot, Slot::HeadTop);
    }

    #[test]
    fn refine_parsing() {
        assert_eq!(split_refine("+4 Cranial Silver Guard"), (Some(4), "Cranial Silver Guard".into()));
        assert_eq!(split_refine("+10Hill Patrol Boots"), (Some(10), "Hill Patrol Boots".into()));
        assert_eq!(split_refine("＋7 Quick Hood"), (Some(7), "Quick Hood".into()));
        assert_eq!(split_refine("Quick Hood"), (None, "Quick Hood".into()));
        // A plus without a number is not a refine.
        assert_eq!(split_refine("+ Quick Hood").0, None);
        assert_eq!(split_refine("+123 Item").0, None);
    }

    #[test]
    fn wrapped_names_are_joined_like_the_game_broke_them() {
        assert_eq!(join_wrapped("Nordfeld Plati", "num Helm"), "Nordfeld Platinum Helm");
        assert_eq!(join_wrapped("Double Magic", "Boulder Sag"), "Double Magic Boulder Sag");
        assert_eq!(join_wrapped("+7 Hill Patrol", "Boots"), "+7 Hill Patrol Boots");
        assert_eq!(clean_name("Boulder C..."), ("Boulder C".into(), true));
        assert_eq!(clean_name("Quick Hood …"), ("Quick Hood".into(), true));
        assert_eq!(clean_name("| Teleport Clip"), ("Teleport Clip".into(), false));
    }

    fn db() -> Vec<DbItem> {
        let d = |u: &str, p: &str, n: &str| DbItem { uuid: u.into(), part: p.into(), name: n.into() };
        vec![
            d("1", "helm", "Nordfeld Platinum Helm"),
            d("2", "robe", "Quick Hood [1]"),
            d("3", "shoes", "+7 Hill Patrol Boots"),
            d("4", "shoes", "Hill Patrol Boots"),
            d("5", "weaponr", "Double Magic Boulder Sage"),
            d("6", "acc1", "Teleport Clip"),
            d("7", "armor", "Nordium Plate"),
            d("8", "weaponl", "Cranial Silver Guard"),
            d("9", "robe", "Nordfeld Mantle"),
        ]
    }

    #[test]
    fn items_are_found_in_the_calculator_list() {
        let db = db();
        let item = |slot, name: &str, refine, cut| EquipItem { slot, name: name.into(), refine, cut };
        let find = |i: &EquipItem| best_match(i, &db).map(|d| d.uuid.clone());
        assert_eq!(find(&item(Slot::HeadTop, "Nordfeld Platinum Helm", None, false)), Some("1".into()));
        // OCR slips.
        assert_eq!(find(&item(Slot::HeadTop, "Nordfald Platinum Helm", None, false)), Some("1".into()));
        assert_eq!(find(&item(Slot::Garment, "Quick H00d", None, false)), Some("2".into()));
        // The same refine wins over the plain entry, the plain one serves any other refine.
        assert_eq!(find(&item(Slot::Shoes, "Hill Patrol Boots", Some(7), false)), Some("3".into()));
        assert_eq!(find(&item(Slot::Shoes, "Hill Patrol Boots", Some(4), false)), Some("4".into()));
        // Cut by the game: the start of the name.
        assert_eq!(find(&item(Slot::Weapon, "Double Magic Boulder Sag", None, false)), Some("5".into()));
        // Accessories fit either accessory slot, a shield the left hand.
        assert_eq!(find(&item(Slot::AccRight, "Teleport Clip", None, false)), Some("6".into()));
        assert_eq!(find(&item(Slot::Shield, "Cranial Silver Guard", Some(4), false)), Some("8".into()));
        // The slot must fit: a garment named like an armor is not that armor.
        assert_eq!(find(&item(Slot::Garment, "Nordium Plate", None, false)), None);
        // Different items stay apart.
        assert_eq!(find(&item(Slot::Garment, "Nordfeld Manteau", None, false)), None);
        assert_eq!(find(&item(Slot::AccLeft, "Healing Clip", None, false)), None);
    }

    #[test]
    fn status_window_rows() {
        // Labels and values as separate OCR lines, as Windows OCR splits wide gaps.
        let mut ls = Vec::new();
        for (i, (l, v)) in [("Str", "90 + 12"), ("Agi", "1 + 3"), ("Vit", "50+7"), ("lnt", "1 + 0"), ("Dex", "45 + 10 5"), ("Luk", "1 + 0")].iter().enumerate() {
            let y = 300.0 + i as f32 * 16.0;
            ls.push(line(l, 410.0, y));
            ls.push(line(v, 440.0, y + 1.0));
        }
        // Other text of the screen.
        ls.push(line("Atk 120 + 30", 520.0, 300.0));
        ls.push(line("str 5 in the chat", 10.0, 700.0));
        let scan = parse_status(&ls);
        let read = scan.read.expect("status read");
        assert_eq!(read.stats, [Some((90, 12)), Some((1, 3)), Some((50, 7)), Some((1, 0)), Some((45, 10)), Some((1, 0))]);
        assert_eq!(scan.labels, 6);
        let (l, t, _, b) = scan.area.unwrap();
        assert!(l <= 410.0 && t <= 300.0 && b >= 380.0);
    }

    #[test]
    fn stray_stat_words_are_no_status_window() {
        let ls = vec![line("Str 5", 10.0, 600.0), line("Int 9", 300.0, 610.0), line("Luk 2", 10.0, 200.0)];
        let scan = parse_status(&ls);
        assert!(scan.read.is_none());
        assert!(scan.area.is_none());
    }

    #[test]
    fn job_level_from_the_exp_strip_label() {
        assert_eq!(parse_job_level("Base Lv. 53  Job Lv. 54"), Some(54));
        assert_eq!(parse_job_level("Base Lv.53 Job Lv.7"), Some(7));
        assert_eq!(parse_job_level("Base Lv. 53 J0b Lv. 54"), Some(54));
        assert_eq!(parse_job_level("Base Lv. 53"), None);
        assert_eq!(parse_job_level("Ease ly, 53 JobLy, 52"), Some(52));
        assert_eq!(parse_job_level("Base Lv. 53 Job"), None);
        assert_eq!(parse_job_level("Job Lv. 99"), None);
    }
}
