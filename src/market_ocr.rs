//! Store windows in a client picture: finding them, reading their item rows, telling a vending
//! shop from a buying store, and a privacy-safe picture of them for tuning.
//!
//! The reading is built on captures of real store windows and kept defensive:
//! - Windows of the client are light panels with dark text (the inventory, the equipment and the
//!   status window are), most with a light blue title bar. [`find_panels`] finds light panels with
//!   text on a coarse grid of cells, which costs no OCR; only a panel whose pixels changed is read.
//! - A row of a store is an item name followed by a price ("1,250,000 z", "1.250.000 Zeny") and
//!   usually an amount ("5 ea", "x5", "Menge: 5"); the name may also stand on the line above.
//!   Only names that are items of the game count (see `market::market_item`).
//! - The kind comes from words of the window in the English and the German client ("Vending",
//!   "Buying Store", "Kaufladen", "Verkaufsstand", "Price limit" …), else from its button: "Buy"
//!   in another player's vending shop, "Sell" in a buying store, when the rows carry amounts (an
//!   NPC shop's rows have none).
//! - NPC windows are left out: an NPC sells and buys at the item's NPC price (with Discount and
//!   Overcharge at most 24 % off), so a window whose prices are mostly that is an NPC's.
//!
//! - The title bar of another player's vending window names the merchant ("Merchant Shop -
//!   Name"); it goes with the prices. The store's own title is only on the sign above the
//!   merchant, which the window does not tie to it. The player's own store stays private.
//! - The picked row is drawn white and green on blue, which a read for dark text misses: it is
//!   read on its own ([`picked_band`]).
//! - An item window opened on a row (picture, name and description, and below it boxes with the
//!   piece's random options) adds those options to the picked row, or to the only row of that
//!   item ([`parse_item_info`]).
//!
//! When something looks like a store, the engine saves one picture of it now and then
//! (`debug/shop_<time>.png` with the read lines) to tune this with. Only rows of known items and
//! lines made of window words stay readable in it; every other text (the shop title, names, the
//! title bar) is painted over, and so is dark text the OCR did not even see.

use crate::imageops::Rgba;
use crate::loot::Prices;
use crate::market::{market_piece, merchant_in_title, split_refine, StoreKind, MAX_AMOUNT, MAX_PRICE};
use crate::TextLine;

// ---------------------------------------------------------------------------------------
// Panels

/// Grid cell of the panel search, in pixels.
pub const CELL: u32 = 16;
/// Smallest panel in cells (a store window is wider and taller), and the largest area read.
const MIN_CELLS: (u32, u32) = (12, 5);
const MAX_AREA: (u32, u32) = (1300, 1100);
/// Title bar of the client's windows: a light blue gradient 14 rows high, measured on the
/// inventory and the equipment window. Rows 9, 11 and 13 of it identify it.
const TITLE_ROWS: [(u32, [u8; 3]); 3] = [(9, [206, 222, 255]), (11, [222, 247, 255]), (13, [214, 239, 255])];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panel {
    pub rect: Rect,
    /// Top row of the window's title bar, when it has the client's.
    pub title: Option<u32>,
}

fn is_light(p: [u8; 4]) -> bool {
    p[0].min(p[1]).min(p[2]) >= 170
}

fn is_ink(p: [u8; 4]) -> bool {
    p[0].max(p[1]).max(p[2]) < 90
}

/// Light panels with dark text: candidate windows, the largest first (at most four). A cell
/// counts when most of it is light and the rest is mostly dark (text); the game world is neither
/// (even snow has shades between). Neighbouring cells make one panel.
pub fn find_panels(frame: &Rgba) -> Vec<Panel> {
    let (gw, gh) = (frame.w / CELL, frame.h / CELL);
    if gw < MIN_CELLS.0 || gh < MIN_CELLS.1 {
        return Vec::new();
    }
    // 0: no panel, 1: panel, 2: panel with text.
    let mut grid = vec![0u8; (gw * gh) as usize];
    for cy in 0..gh {
        for cx in 0..gw {
            let (mut light, mut ink, mut n) = (0u32, 0u32, 0u32);
            for yy in (0..CELL).step_by(2) {
                for xx in (0..CELL).step_by(2) {
                    let p = frame.px(cx * CELL + xx, cy * CELL + yy);
                    light += is_light(p) as u32;
                    ink += is_ink(p) as u32;
                    n += 1;
                }
            }
            if light * 100 >= n * 55 && (light + ink) * 100 >= n * 85 {
                grid[(cy * gw + cx) as usize] = if ink * 100 >= n * 6 { 2 } else { 1 };
            }
        }
    }
    let mut seen = vec![false; grid.len()];
    let mut out = Vec::new();
    for start in 0..grid.len() {
        if grid[start] == 0 || seen[start] {
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        let (mut cells, mut text) = (0u32, 0u32);
        let mut stack = vec![start];
        seen[start] = true;
        while let Some(i) = stack.pop() {
            let (cx, cy) = (i as u32 % gw, i as u32 / gw);
            (x0, y0, x1, y1) = (x0.min(cx), y0.min(cy), x1.max(cx), y1.max(cy));
            cells += 1;
            text += (grid[i] == 2) as u32;
            let mut push = |nx: u32, ny: u32| {
                let j = (ny * gw + nx) as usize;
                if grid[j] != 0 && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if cx > 0 {
                push(cx - 1, cy);
            }
            if cx + 1 < gw {
                push(cx + 1, cy);
            }
            if cy > 0 {
                push(cx, cy - 1);
            }
            if cy + 1 < gh {
                push(cx, cy + 1);
            }
        }
        let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
        if bw >= MIN_CELLS.0 && bh >= MIN_CELLS.1 && cells * 10 >= bw * bh * 4 && text >= 3 {
            let rect = Rect { x: x0 * CELL, y: y0 * CELL, w: bw * CELL, h: bh * CELL };
            out.push(Panel { rect, title: title_bar(frame, rect) });
        }
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.rect.w * p.rect.h));
    out.truncate(4);
    out
}

/// The top row of a title bar of the client's windows just above or at the top of `r`.
fn title_bar(frame: &Rgba, r: Rect) -> Option<u32> {
    let xs: Vec<u32> = (r.x..(r.x + r.w).min(frame.w)).step_by(3).collect();
    let row_is = |y: u32, c: [u8; 3]| xs.iter().filter(|&&x| crate::pixel::same(&frame.px(x, y), c)).count() * 10 >= xs.len() * 6;
    let from = r.y.saturating_sub(40);
    let to = (r.y + 24).min(frame.h.saturating_sub(14));
    (from..to).find(|&y| y >= TITLE_ROWS[0].0 && TITLE_ROWS.iter().all(|(dy, c)| row_is(y - TITLE_ROWS[0].0 + dy, *c))).map(|y| y - TITLE_ROWS[0].0)
}

/// The area of a panel that is read: the panel with a small margin and, above it, the title bar
/// (or room for one); `None` when it is too big to be a store window.
pub fn read_area(frame: &Rgba, p: &Panel) -> Option<Rect> {
    let x0 = p.rect.x.saturating_sub(6);
    let y0 = p.title.unwrap_or(p.rect.y.saturating_sub(24)).min(p.rect.y);
    let x1 = (p.rect.x + p.rect.w + 6).min(frame.w);
    let y1 = (p.rect.y + p.rect.h + 6).min(frame.h);
    let r = Rect { x: x0, y: y0, w: x1.saturating_sub(x0), h: y1.saturating_sub(y0) };
    (r.w <= MAX_AREA.0 && r.h <= MAX_AREA.1 && r.w > 0 && r.h > 0).then_some(r)
}

// ---------------------------------------------------------------------------------------
// Prices and rows

/// Lower case, umlauts folded (OCR often drops their dots), signs to spaces, single spaces.
pub fn fold(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        match c {
            'ä' => out.push('a'),
            'ö' => out.push('o'),
            'ü' => out.push('u'),
            'ß' => out.push_str("ss"),
            c if c.is_alphanumeric() => out.push(c),
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Mends OCR slips in numbers: in a run of digits, separators and look-alikes (O, o, l, I, |)
/// with at least two digits and no more look-alikes than digits, the look-alikes become 0 and 1.
/// Words ("Elunium", "Illusion") have no digits in such a run and stay as they are.
pub fn mend_digits(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let numberish = |c: char| c.is_ascii_digit() || matches!(c, 'O' | 'o' | 'l' | 'I' | '|' | '.' | ',' | '\'');
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if !numberish(chars[i]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && numberish(chars[i]) {
            i += 1;
        }
        // A run glued to letters ("Lv1", "1st", "Bolt") is part of a word.
        let glued = (start > 0 && chars[start - 1].is_alphabetic()) || (i < chars.len() && chars[i].is_alphabetic() && !matches!(chars[i], 'z' | 'Z' | 'k' | 'K' | 'm' | 'M' | 'x'));
        let run = &chars[start..i];
        let digits = run.iter().filter(|c| c.is_ascii_digit()).count();
        let slips = run.iter().filter(|c| matches!(c, 'O' | 'o' | 'l' | 'I' | '|')).count();
        let mend = !glued && run.len() >= 2 && digits >= 1 && slips <= 2 * digits + 1;
        for &c in run {
            out.push(match c {
                'O' | 'o' if mend => '0',
                'l' | 'I' | '|' if mend => '1',
                c => c,
            });
        }
    }
    // Spaces OCR puts into a grouped number: "1 ,250,000", "1, 250,000 z".
    static GAPS: std::sync::OnceLock<(regex::Regex, regex::Regex)> = std::sync::OnceLock::new();
    let (before_sep, after_sep) = GAPS.get_or_init(|| {
        (
            regex::Regex::new(r"(\d) +([.,]\d{3})").unwrap(),
            regex::Regex::new(r"(?i)(\d[.,]) +(\d{3}(?:[.,]\d{3})* ?(?:zeny|z)\b)").unwrap(),
        )
    });
    let out = before_sep.replace_all(&out, "$1$2");
    let out = after_sep.replace_all(&out, "$1$2");
    // An amount after an x: "xl" is x1, "x l0" is x10.
    static X_AMOUNT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let x_amount = X_AMOUNT.get_or_init(|| regex::Regex::new(r"(^|\s)([xX×]) ?([0-9lIoO|]{1,5})(\s|$)").unwrap());
    x_amount
        .replace_all(&out, |c: &regex::Captures| {
            let n: String = c[3].chars().map(|ch| match ch {
                'l' | 'I' | '|' => '1',
                'o' | 'O' => '0',
                ch => ch,
            }).collect();
            format!("{}{}{}{}", &c[1], &c[2], n, &c[4])
        })
        .into_owned()
}

/// The value of "1,250,000", "1.250.000", "1250000", "1,5" (with a factor: 1,5k), and whether it
/// was written with thousands separators.
fn number_value(t: &str, mult: u64) -> Option<(u64, bool)> {
    let seps: Vec<usize> = t.char_indices().filter(|(_, c)| matches!(c, '.' | ',' | '\'')).map(|(i, _)| i).collect();
    if seps.is_empty() {
        return Some((t.parse::<u64>().ok()?.checked_mul(mult)?, false));
    }
    if mult > 1 && seps.len() == 1 {
        let (int, frac) = (&t[..seps[0]], &t[seps[0] + 1..]);
        if (1..=2).contains(&frac.len()) {
            let v: f64 = format!("{}.{}", int, frac).parse().ok()?;
            return Some(((v * mult as f64).round() as u64, false));
        }
    }
    let groups: Vec<&str> = t.split(['.', ',', '\'']).collect();
    let ok = (1..=3).contains(&groups[0].len()) && groups[1..].iter().all(|g| g.len() == 3);
    if !ok {
        return None;
    }
    Some((groups.concat().parse::<u64>().ok()?.checked_mul(mult)?, true))
}

/// A number in a row and what stands around it.
#[derive(Clone, Debug, PartialEq)]
struct Num {
    /// Byte range in the row text, with the marks that belong to it ("x" before, "z"/"ea" after).
    start: usize,
    end: usize,
    value: u64,
    grouped: bool,
    /// Followed by "z" or "Zeny".
    unit: bool,
    /// Written with k or m.
    mult: bool,
    /// Marked as an amount: "5 ea", "x5", "(5)", "5 Stk".
    amount: bool,
    /// Right after "Price:" / "Preis:", or "Amount:" / "Menge:".
    price_label: bool,
    amount_label: bool,
}

const PRICE_LABELS: &[&str] = &["price", "preis", "einzelpreis", "stuckpreis", "kosten", "unit price"];
const AMOUNT_LABELS: &[&str] = &["amount", "qty", "quantity", "count", "menge", "anzahl", "stuck", "stk", "stuckzahl"];
const AMOUNT_MARKS: &[&str] = &["ea", "stk", "stuck", "stück", "stueck", "pcs", "pc", "x"];

/// The word right after byte `i` (letters only, lower case), and where it ends.
fn word_at(t: &str, i: usize) -> (String, usize) {
    let n: usize = t[i..].chars().take_while(|c| c.is_alphabetic()).map(char::len_utf8).sum();
    (t[i..i + n].to_lowercase(), i + n)
}

fn skip_spaces(t: &str, i: usize) -> usize {
    i + t[i..].chars().take_while(|c| *c == ' ').count()
}

/// The numbers of a row (refines "+7" and slots "[4]" are part of the name, not numbers).
fn numbers(t: &str) -> Vec<Num> {
    let b = t.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    let mut prev_end = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'[' => depth += 1,
            b']' => depth = (depth - 1).max(0),
            _ => {}
        }
        // "x5": the x of an amount.
        let after_x = i >= 1 && matches!(b[i - 1], b'x' | b'X') && (i == 1 || matches!(b[i - 2], b' ' | b'|' | b'('));
        let word_start = i == 0 || after_x || (!(b[i - 1] as char).is_alphanumeric() && b[i - 1] != b'+');
        if !c.is_ascii_digit() || depth > 0 || !word_start {
            i += 1;
            continue;
        }
        let start = i;
        let mut j = i;
        while j < b.len() && (b[j].is_ascii_digit() || (matches!(b[j], b'.' | b',' | b'\'') && j + 1 < b.len() && b[j + 1].is_ascii_digit())) {
            j += 1;
        }
        let digits = &t[start..j];
        // Glued to letters right after ("1st", "2nd"): a word.
        if j < b.len() && (b[j] as char).is_alphabetic() {
            let (w, wend) = word_at(t, j);
            if !matches!(w.as_str(), "z" | "zeny" | "k" | "kk" | "m" | "mio" | "ea" | "x" | "stk" | "pcs" | "pc") {
                i = wend.max(j + 1);
                continue;
            }
        }
        let mut end = j;
        let mut k = skip_spaces(t, j);
        let mut mult = 1u64;
        let (w, wend) = word_at(t, k);
        match w.as_str() {
            "k" => mult = 1_000,
            "kk" | "m" | "mio" => mult = 1_000_000,
            _ => {}
        }
        if mult > 1 {
            end = wend;
            k = skip_spaces(t, wend);
        }
        let (w, wend) = word_at(t, k);
        let unit = matches!(w.as_str(), "z" | "zeny");
        if unit {
            end = wend;
            k = skip_spaces(t, wend);
        }
        let mut amount = false;
        if !unit && mult == 1 {
            let (w, wend) = word_at(t, k);
            if AMOUNT_MARKS.contains(&w.as_str()) {
                amount = true;
                end = wend;
            }
        }
        let mut s = start;
        // "x5", "x 5": the x belongs to it.
        let before = t[..start].trim_end_matches(' ');
        if before.ends_with(['x', 'X', '×']) {
            let x_at = before.len() - before.chars().last().map_or(1, char::len_utf8);
            if x_at == 0 || t[..x_at].ends_with([' ', '|', '(']) {
                amount = true;
                s = x_at;
            }
        }
        if before.ends_with('(') && t[end..].trim_start().starts_with(')') {
            amount = true;
            s = before.len() - 1;
            end = end + (t[end..].len() - t[end..].trim_start().len()) + 1;
        }
        // "Preis: 140.000", "Menge 4": the word in front says what it is (not the mark of the
        // number before, as in "20 Stk 9.500").
        let from = prev_end.min(start);
        let lab_src = t[from..start].trim_end_matches([':', ' ', '.', '=']);
        let label = fold(lab_src.rsplit(|c: char| !c.is_alphabetic() && c != ' ').next().unwrap_or(""));
        let words: Vec<&str> = label.split(' ').filter(|w| !w.is_empty()).collect();
        let last = |n: usize| if words.len() >= n { words[words.len() - n..].join(" ") } else { String::new() };
        let price2 = PRICE_LABELS.contains(&last(2).as_str());
        let price_label = price2 || PRICE_LABELS.contains(&last(1).as_str());
        let amount_label = AMOUNT_LABELS.contains(&last(1).as_str());
        if price_label || amount_label {
            // The label belongs to the number, not to the name before it.
            let mut cut = lab_src;
            for _ in 0..if price2 { 2 } else { 1 } {
                cut = cut.trim_end_matches(|c: char| c.is_alphabetic()).trim_end();
            }
            s = s.min(from + cut.len());
        }
        // "9,5002z": OCR doubled the z as a 2 in front of it; the grouping tells.
        let value = number_value(digits, mult).or_else(|| match digits.strip_suffix('2') {
            Some(d) if unit && d.contains([',', '.']) => number_value(d, mult).filter(|v| v.1),
            _ => None,
        });
        if let Some((value, grouped)) = value {
            out.push(Num { start: s, end, value, grouped, unit, mult: mult > 1, amount, price_label, amount_label });
            prev_end = end;
        }
        i = end.max(j);
    }
    out
}

/// A price as a store window or a player writes it: "1,250,000 z", "1.250.000 Zeny", "980z",
/// "1250000", "1,5m", "150k", "2kk", OCR slips in the digits mended. The whole text must be the
/// price. `None` for anything else, 0 and more than a store can ask.
pub fn parse_price(text: &str) -> Option<u64> {
    let t = mend_digits(text.trim());
    let n = numbers(&t);
    let [one] = n.as_slice() else { return None };
    let rest = t[..one.start].trim().is_empty() && t[one.end..].trim().is_empty();
    (rest && !one.amount && (1..=MAX_PRICE).contains(&one.value)).then_some(one.value)
}

/// One item row of a store.
#[derive(Clone, Debug, PartialEq)]
pub struct StoreRow {
    /// The market name ("+7 Blade").
    pub item: String,
    pub price: u64,
    pub amount: Option<u32>,
    /// The OCR lines it was read from.
    pub lines: Vec<usize>,
    /// Random options of the piece, from its item window.
    pub affixes: Vec<String>,
    /// The cards in the piece, from its name (see `market::market_piece`).
    pub cards: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoreScan {
    pub kind: Option<StoreKind>,
    /// The player's own store being set up (shop name field, "Open").
    pub own: bool,
    /// The prices are an NPC's.
    pub npc: bool,
    /// Title of another player's store.
    pub title: Option<String>,
    /// The merchant of another player's store, from the window's title.
    pub merchant: Option<String>,
    /// The row picked in the window (drawn white on blue).
    pub selected: Option<usize>,
    /// Rows of known items.
    pub rows: Vec<StoreRow>,
    /// Rows with a price, known item or not.
    pub priced: usize,
    /// Store words found, for the tuning text.
    pub words: Vec<&'static str>,
    /// Lines that may stay readable in a tuning picture: rows of known items and lines of window
    /// words only.
    pub keep: Vec<usize>,
}

impl StoreScan {
    /// A store whose prices count.
    pub fn usable(&self) -> bool {
        self.kind.is_some() && !self.npc && !self.rows.is_empty()
    }

    /// Looks like a store window: worth a tuning picture.
    pub fn store_like(&self) -> bool {
        self.priced >= 2 || (self.priced >= 1 && (self.kind.is_some() || !self.words.is_empty()))
    }
}

/// Words of the windows, folded (see [`fold`]).
const BUYING_WORDS: &[&str] = &[
    "buying store", "buyingstore", "buying shop", "buying booth", "price limit", "zeny limit", "purchase limit", "kaufladen", "ankauf", "einkaufsladen",
    "kaufshop", "kauf shop", "kaufstand", "kaufgesuch", "preislimit", "kauflimit", "einkaufsliste",
];
const VENDING_WORDS: &[&str] = &["vending", "vend shop", "verkaufsstand", "verkaufsladen", "verkaufsshop", "verkaufs shop", "handelsstand"];
const OWN_WORDS: &[&str] = &["shop name", "shop title", "store name", "shopname", "ladenname", "shoptitel", "ladentitel", "open shop", "shop offnen", "shop eroffnen", "laden offnen", "laden eroffnen"];
/// Another player's vending shop opens a purchase list next to its items ("Buying Items" over Buy
/// and Cancel). Its own title is the shop's name, so this list is what tells it apart; the
/// window shows no amounts per row.
const CART_WORDS: &[&str] = &["buying items"];
/// The NPC shop window has a purchase list too, below its "Shop Items".
const NPC_SHOP_WORDS: &[&str] = &["shop items"];
const BUY_BUTTONS: &[&str] = &["buy", "kaufen", "purchase", "einkaufen"];
const SELL_BUTTONS: &[&str] = &["sell", "verkaufen"];
/// Words a line of a store window may consist of without saying anything about anybody.
const UI_WORDS: &[&str] = &[
    "buy", "sell", "kaufen", "verkaufen", "einkaufen", "purchase", "cancel", "close", "ok", "abbrechen", "schliessen", "schlie", "item", "items", "name", "price",
    "preis", "amount", "menge", "anzahl", "qty", "quantity", "count", "total", "gesamt", "summe", "zeny", "z", "ea", "stk", "stuck", "each", "unit", "einzelpreis",
    "stuckpreis", "limit", "price limit", "vending", "buying", "store", "shop", "open", "offnen", "eroffnen", "list", "liste", "weight", "gewicht", "x", "k", "m",
    "kaufladen", "verkaufsstand", "ankauf", "verkauf", "your", "dein", "deine", "available", "verfugbar", "max",
];
/// A row whose "name" is one of these is a sum or a field, no item.
const NOT_ITEMS: &[&str] = &[
    "total", "gesamt", "summe", "limit", "zeny", "guthaben", "balance", "kosten", "cost", "weight", "gewicht", "price", "preis", "amount", "menge", "anzahl", "preislimit",
    "kauflimit",
];

/// The OCR lines grouped into visual rows (top to bottom, each left to right).
fn visual_rows(lines: &[TextLine]) -> Vec<Vec<usize>> {
    let mut idx: Vec<usize> = (0..lines.len()).filter(|&i| !lines[i].text.trim().is_empty()).collect();
    idx.sort_by(|&a, &b| (lines[a].y + lines[a].h / 2.0).total_cmp(&(lines[b].y + lines[b].h / 2.0)));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for i in idx {
        let cy = lines[i].y + lines[i].h / 2.0;
        let joined = rows.last_mut().filter(|r| {
            let (ry, rh) = r.iter().fold((0.0f32, 0.0f32), |(s, h), &j| (s + lines[j].y + lines[j].h / 2.0, h.max(lines[j].h)));
            let rc = ry / r.len() as f32;
            (cy - rc).abs() <= rh.max(lines[i].h) * 0.5
        });
        match joined {
            Some(r) => r.push(i),
            None => rows.push(vec![i]),
        }
    }
    for r in &mut rows {
        r.sort_by(|&a, &b| lines[a].x.total_cmp(&lines[b].x));
    }
    rows
}

/// The name part of a row: stray marks of icons and separators off its ends.
fn clean_name(s: &str) -> String {
    let t = s.trim_matches(|c: char| !(c.is_alphanumeric() || matches!(c, '+' | '[' | ']' | '\'' | ')' | '(')));
    let t = t.trim_end_matches(['(', '+']).trim();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn ui_line(text: &str) -> bool {
    let f = fold(&mend_digits(text));
    !f.is_empty() && f.split(' ').all(|w| UI_WORDS.contains(&w) || w.chars().all(|c| c.is_ascii_digit()))
}

/// Reads the item rows and the kind of a store from the OCR lines of a window.
pub fn parse_store(lines: &[TextLine], db: &mut Prices) -> StoreScan {
    let mut scan = StoreScan::default();
    let all = lines.iter().map(|l| fold(&l.text)).collect::<Vec<_>>().join(" | ");
    let has = |words: &'static [&'static str], scan: &mut StoreScan| {
        let found: Vec<&'static str> = words.iter().copied().filter(|w| all.split(" | ").any(|l| format!(" {} ", l).contains(&format!(" {} ", w)))).collect();
        scan.words.extend(&found);
        !found.is_empty()
    };
    let buying = has(BUYING_WORDS, &mut scan);
    let vending = has(VENDING_WORDS, &mut scan);
    scan.own = has(OWN_WORDS, &mut scan);
    let cart = has(CART_WORDS, &mut scan);
    let npc_shop = has(NPC_SHOP_WORDS, &mut scan);
    let npc_word = npc_shop || all.split(" | ").any(|l| l.split(' ').any(|w| w == "npc"));
    let button = |words: &[&str]| lines.iter().any(|l| ui_line(&l.text) && fold(&l.text).split(' ').any(|w| words.contains(&w)));
    let (buy_btn, sell_btn) = (button(BUY_BUTTONS), button(SELL_BUTTONS));

    let rows = visual_rows(lines);
    let mut used_as_name: Vec<usize> = Vec::new();
    for (ri, row) in rows.iter().enumerate() {
        let text = mend_digits(&row.iter().map(|&i| lines[i].text.trim()).collect::<Vec<_>>().join("  "));
        let nums = numbers(&text);
        let is_price = |n: &Num| (n.unit || n.price_label || (n.grouped && n.value >= 1000)) && !n.amount && !n.amount_label;
        let Some(pi) = nums.iter().position(is_price) else { continue };
        let price = nums[pi].value;
        if !(1..=MAX_PRICE).contains(&price) {
            continue;
        }
        let amount_tok = nums.iter().enumerate().find(|(i, n)| *i != pi && (n.amount || n.amount_label) && (1..=MAX_AMOUNT as u64).contains(&n.value));
        // Without a mark, a single other plain number is the amount.
        let amount_tok = amount_tok.or_else(|| {
            let plain: Vec<(usize, &Num)> = nums.iter().enumerate().filter(|(i, n)| *i != pi && !is_price(n) && !n.mult).collect();
            match plain.as_slice() {
                [(i, n)] if (1..=MAX_AMOUNT as u64).contains(&n.value) => Some((*i, *n)),
                _ => None,
            }
        });
        let name_end = nums.iter().map(|n| n.start).min().unwrap_or(text.len());
        let mut name = clean_name(&text[..name_end]);
        let mut row_lines = row.clone();
        // The name on the line above (a layout with the price below the name).
        if name.chars().filter(|c| c.is_alphabetic()).count() < 3 && ri > 0 {
            let prev = &rows[ri - 1];
            let prev_text = prev.iter().map(|&i| lines[i].text.trim()).collect::<Vec<_>>().join(" ");
            let gap = lines[row[0]].y - lines[prev[0]].y;
            let h = lines[row[0]].h.max(lines[prev[0]].h);
            if numbers(&mend_digits(&prev_text)).is_empty() && gap > 0.0 && gap <= h * 2.4 {
                name = clean_name(&prev_text);
                row_lines.extend(prev.iter().copied());
                used_as_name.extend(prev.iter().copied());
            }
        }
        let folded = fold(&name);
        if folded.is_empty() || NOT_ITEMS.iter().any(|w| folded == *w || folded.starts_with(&format!("{} ", w))) {
            continue;
        }
        scan.priced += 1;
        let Some((item, cards)) = market_piece(&name, db) else { continue };
        let amount = amount_tok.map(|(_, n)| n.value as u32);
        scan.keep.extend(row_lines.iter().copied());
        scan.rows.push(StoreRow { item, price, amount, lines: row_lines, affixes: Vec::new(), cards });
    }
    for (i, l) in lines.iter().enumerate() {
        if ui_line(&l.text) && !used_as_name.contains(&i) && !scan.keep.contains(&i) {
            scan.keep.push(i);
        }
    }
    scan.keep.sort_unstable();
    scan.keep.dedup();

    // NPC prices: the shop of an NPC (Discount: up to 24 % off twice the sell price) or the
    // sale to one (Overcharge: up to 24 % on top of the sell price).
    let (mut known, mut npc_like) = (0, 0);
    for r in &scan.rows {
        let (_, base) = split_refine(&r.item);
        if let Some((_, sell)) = db.exact(base).filter(|(_, s)| *s > 0) {
            known += 1;
            let s = sell as u64;
            if (s..=s * 124 / 100).contains(&r.price) || (2 * s * 76 / 100..=2 * s).contains(&r.price) {
                npc_like += 1;
            }
        }
    }
    scan.npc = npc_word || (npc_like > 0 && npc_like * 2 >= known);
    if !scan.own && !scan.npc {
        // The window's title names the merchant ("Merchant Shop - Name"); a line at that place
        // that says something else is the store's title.
        let top = scan.rows.iter().flat_map(|r| r.lines.iter()).map(|&i| lines[i].y).fold(f32::MAX, f32::min);
        scan.merchant = lines.iter().filter(|l| l.y < top).filter_map(|l| merchant_in_title(&l.text).map(|n| (l.y, n))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1);
        scan.title = store_title(lines, &scan.rows).filter(|t| merchant_in_title(t).is_none());
    }

    scan.kind = match (vending, buying) {
        (true, false) => Some(StoreKind::Vending),
        (false, true) => Some(StoreKind::Buying),
        (true, true) => None,
        (false, false) if cart && !npc_shop => Some(StoreKind::Vending),
        (false, false) => {
            let with_amount = scan.rows.iter().filter(|r| r.amount.is_some()).count();
            if scan.rows.is_empty() || with_amount * 2 < scan.rows.len() {
                None
            } else {
                match (buy_btn, sell_btn) {
                    (true, false) => Some(StoreKind::Vending),
                    (false, true) => Some(StoreKind::Buying),
                    _ => None,
                }
            }
        }
    };
    scan
}

/// Longest store title kept (the client allows fewer characters; OCR may run on).
const MAX_TITLE: usize = 80;

/// The store's title: the line at the top left of the window, above the first row and left of
/// the item names, that is no window word, price or row.
fn store_title(lines: &[TextLine], rows: &[StoreRow]) -> Option<String> {
    let first = rows.iter().flat_map(|r| r.lines.iter().copied()).min_by(|&a, &b| lines[a].y.total_cmp(&lines[b].y))?;
    let names_x = rows.iter().flat_map(|r| r.lines.iter()).map(|&i| lines[i].x).fold(f32::MAX, f32::min);
    let top = lines[first].y;
    let in_rows: Vec<usize> = rows.iter().flat_map(|r| r.lines.iter().copied()).collect();
    lines
        .iter()
        .enumerate()
        .filter(|(i, l)| {
            !in_rows.contains(i)
                && l.y < top - 4.0
                && l.y >= top - 48.0
                && l.x + 8.0 < names_x
                && !ui_line(&l.text)
                && numbers(&mend_digits(&l.text)).iter().all(|n| !(n.unit || n.price_label || n.grouped))
        })
        .min_by(|a, b| a.1.y.total_cmp(&b.1.y))
        .map(|(_, l)| l.text.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| {
            let f = fold(t);
            t.chars().filter(|c| c.is_alphanumeric()).count() >= 2
                && ![BUYING_WORDS, VENDING_WORDS, CART_WORDS, NPC_SHOP_WORDS].iter().any(|ws| ws.iter().any(|w| f.contains(w)))
        })
        .map(|t| t.chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect())
}

// ---------------------------------------------------------------------------------------
// The picked row and the item window

/// The client draws the picked row of a store white on this blue.
const PICKED: [u8; 3] = [115, 156, 239];

fn is_picked(p: [u8; 4]) -> bool {
    (0..3).all(|i| (p[i] as i32 - PICKED[i] as i32).abs() <= 10)
}

/// The band of the picked row in a store window `crop`: rows that are mostly that blue over a
/// row's width, 16 to 40 of them in a block.
pub fn picked_band(crop: &Rgba) -> Option<Rect> {
    let mut hits: Vec<(u32, u32, u32)> = Vec::new();
    for y in 0..crop.h {
        let (mut n, mut first, mut last) = (0u32, u32::MAX, 0u32);
        for x in 0..crop.w {
            if is_picked(crop.px(x, y)) {
                n += 1;
                first = first.min(x);
                last = x;
            }
        }
        // The white text breaks the blue: it still covers well over half the row.
        if n >= 90 && last >= first + 150 && n * 10 >= (last - first) * 5 {
            hits.push((y, first, last));
        }
    }
    let mut best: Option<Rect> = None;
    let mut i = 0;
    while i < hits.len() {
        let mut j = i;
        while j + 1 < hits.len() && hits[j + 1].0 == hits[j].0 + 1 {
            j += 1;
        }
        let h = hits[j].0 - hits[i].0 + 1;
        if (16..=40).contains(&h) {
            let x0 = hits[i..=j].iter().map(|r| r.1).min().unwrap_or(0);
            let x1 = hits[i..=j].iter().map(|r| r.2).max().unwrap_or(0);
            let r = Rect { x: x0, y: hits[i].0, w: x1 - x0 + 1, h };
            if best.is_none_or(|b| r.w * r.h > b.w * b.h) {
                best = Some(r);
            }
        }
        i = j + 1;
    }
    best
}

/// The picked row as dark text on white for the OCR: the blue goes white, everything else (the
/// name in light grey, the price in green, their black shadow) black.
pub fn picked_for_ocr(crop: &Rgba, band: Rect) -> Rgba {
    let mut out = crop.crop(band.x as i32, band.y as i32, band.w, band.h);
    for px in out.data.chunks_exact_mut(4) {
        let near = (0..3).map(|i| (px[i] as i32 - PICKED[i] as i32).abs()).sum::<i32>() <= 60;
        let v = if near { 255 } else { 0 };
        px.copy_from_slice(&[v, v, v, 255]);
    }
    out
}

/// Prices the game draws in colour (green from a million on, with a dark rim): the read for dark
/// text loses their digits ("2,cm z"). The cell is drawn black on white: coloured and dark
/// pixels become ink, the rest paper.
pub fn colored_for_ocr(crop: &Rgba, r: Rect) -> Rgba {
    let mut out = crop.crop(r.x as i32, r.y as i32, r.w, r.h);
    for px in out.data.chunks_exact_mut(4) {
        let (lo, hi) = (px[0].min(px[1]).min(px[2]), px[0].max(px[1]).max(px[2]));
        let v = if hi - lo >= 120 || hi < 90 { 0 } else { 255 };
        px.copy_from_slice(&[v, v, v, 255]);
    }
    out
}

/// Lines that look like a price cell ("… z") but give no price: most likely a coloured price.
pub fn unread_prices(lines: &[TextLine]) -> Vec<usize> {
    lines
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            let t = l.text.trim();
            t.ends_with(['z', 'Z']) && t.chars().any(|c| c.is_ascii_digit()) && t.chars().filter(|c| c.is_alphabetic()).count() <= 4 && parse_price(t).is_none()
        })
        .map(|(i, _)| i)
        .collect()
}

/// Rows of the same piece in one store (item, price, cards and options alike) as one row with
/// their pieces added up: the server keeps one row per offer and hour.
pub fn merge_same(rows: Vec<StoreRow>) -> Vec<StoreRow> {
    let mut out: Vec<StoreRow> = Vec::new();
    for r in rows {
        match out.iter_mut().find(|o| o.item == r.item && o.price == r.price && o.cards == r.cards && o.affixes == r.affixes) {
            Some(o) => {
                o.amount = Some(o.amount.unwrap_or(1).saturating_add(r.amount.unwrap_or(1)));
                o.lines.extend(r.lines);
            }
            None => out.push(r),
        }
    }
    out
}

/// The picked row when its name came out a little off ("are Wand"): the same as another row's
/// item in the store, with its price. Added to the scan's rows.
fn picked_row(lines: &[TextLine], band: &[usize], scan: &mut StoreScan) -> Option<usize> {
    let text = mend_digits(&band.iter().map(|&i| lines[i].text.trim()).collect::<Vec<_>>().join("  "));
    let nums = numbers(&text);
    let p = nums.iter().find(|n| (n.unit || (n.grouped && n.value >= 1000)) && !n.amount)?;
    if !(1..=MAX_PRICE).contains(&p.value) {
        return None;
    }
    let raw = clean_name(&text[..nums.iter().map(|n| n.start).min().unwrap_or(text.len())]);
    // The rows hold the item without its cards; so is the name compared.
    let (refine, rest) = split_refine(&raw);
    let bare = crate::cards::split(rest).1;
    let name = fold(&format!("{}{}", refine.filter(|r| *r > 0).map(|r| format!("+{} ", r)).unwrap_or_default(), bare));
    let (item, cards) = scan
        .rows
        .iter()
        .map(|r| (strsim::normalized_levenshtein(&fold(&r.item), &name), r.item.clone(), r.cards.clone()))
        .filter(|(sim, _, _)| *sim >= 0.75)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i, c)| (i, c))?;
    scan.rows.push(StoreRow { item, price: p.value, amount: None, lines: band.to_vec(), affixes: Vec::new(), cards });
    Some(scan.rows.len() - 1)
}

/// The title bar of a store window as black text on white for the OCR: the client draws the
/// title black (with a white edge) on a blue gradient, which thins the letters for the OCR
/// ("Merc ant Shop"). Everything above `bottom` of the crop, the rows below are left out.
pub fn title_for_ocr(crop: &Rgba, bottom: u32) -> Rgba {
    let mut out = crop.crop(0, 0, crop.w, bottom.min(crop.h).max(1));
    for px in out.data.chunks_exact_mut(4) {
        let v = if px[0].max(px[1]).max(px[2]) < 70 { 0 } else { 255 };
        px.copy_from_slice(&[v, v, v, 255]);
    }
    out
}

/// What an item window shows of the piece: its name and its random options.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemInfo {
    /// The market name, as the store's row has it.
    pub item: String,
    pub affixes: Vec<String>,
    /// The cards named in its title.
    pub cards: Vec<String>,
}

/// Lines of the description that only item windows have.
const INFO_WORDS: &[&str] = &["type", "weight", "required level", "equippable by", "weapon level", "armor level", "slot", "gewicht", "typ"];

/// How far left of the item's name the boxes of its options start (about 80 px).
const AFFIX_LEFT: std::ops::Range<f32> = 30.0..110.0;

/// An item window (opened on a row of a store): the item's name at the top, right of its
/// picture, the description below it in the same column ("Type : Bow", "Weight : 110"), and
/// under the window the boxes with the piece's random options ("MATK +23", "Variable Casting
/// Time -10%"), which stand further left than the text. The panel read may hold other windows
/// (the inventory, the store, a second item window to compare): the name is the topmost item in
/// the column of the "Type" line, the options are those left of that column.
pub fn parse_item_info(lines: &[TextLine], db: &mut Prices) -> Option<ItemInfo> {
    let marked = lines.iter().filter(|l| {
        let f = fold(&l.text);
        INFO_WORDS.iter().any(|w| f == *w || f.starts_with(&format!("{} ", w)))
    });
    if marked.count() == 0 {
        return None;
    }
    let mut types: Vec<&TextLine> = lines.iter().filter(|l| fold(&l.text).starts_with("type ")).collect();
    types.sort_by(|a, b| a.x.total_cmp(&b.x));
    let (name, item) = types.iter().find_map(|t| {
        lines
            .iter()
            .filter(|l| (l.x - t.x).abs() <= 12.0 && l.y < t.y && l.y > t.y - 420.0)
            .filter_map(|l| market_piece(&clean_name(&l.text), db).map(|i| (l, i)))
            .min_by(|a, b| a.0.y.total_cmp(&b.0.y))
    })?;
    let mut affixes: Vec<(f32, String)> = lines
        .iter()
        .filter(|l| l.y > name.y + 80.0 && l.y < name.y + 700.0 && AFFIX_LEFT.contains(&(name.x - l.x)))
        .map(|l| (l.y, l.text.split_whitespace().collect::<Vec<_>>().join(" ")))
        .filter(|(_, t)| t.chars().any(|c| c.is_ascii_digit()) && t.chars().any(|c| matches!(c, '+' | '-' | '%' | '−')) && t.chars().filter(|c| c.is_alphabetic()).count() >= 2)
        .map(|(y, t)| (y, t.chars().filter(|c| !c.is_control()).take(60).collect()))
        .collect();
    // Enchantments in the slots: named ones ("Fighting Spirit Lv.4") have no sign of a number
    // option, so they are taken by their name, anywhere below the item's name.
    for l in lines.iter().filter(|l| l.y > name.y + 20.0 && l.y < name.y + 700.0) {
        if let Some(e) = enchant(&l.text) {
            if !affixes.iter().any(|(_, a)| fold(a) == fold(e)) {
                affixes.push((l.y, e.to_string()));
            }
        }
    }
    affixes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (item, cards) = item;
    Some(ItemInfo { item, cards, affixes: affixes.into_iter().map(|a| a.1).take(10).collect() })
}

/// The enchantments of the game client (`assets/roz_enchants.txt`, from `tools/enchants.py`).
const ENCHANTS: &str = include_str!("../assets/roz_enchants.txt");

/// The enchantment a line of an item window names, in the game's spelling: the same letters and
/// digits, or one OCR slip in a long name.
pub fn enchant(text: &str) -> Option<&'static str> {
    static LIST: std::sync::OnceLock<Vec<(String, &'static str)>> = std::sync::OnceLock::new();
    let list = LIST.get_or_init(|| ENCHANTS.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(|l| (fold(l), l.trim())).collect());
    let f = fold(text);
    if f.len() < 4 {
        return None;
    }
    if let Some((_, e)) = list.iter().find(|(k, _)| *k == f) {
        return Some(e);
    }
    // Only named ones: "STR +3" and the like differ in one digit from their neighbours.
    list.iter()
        .filter(|(k, _)| k.len() >= 10 && k.chars().filter(|c| c.is_alphabetic()).count() >= 8)
        .map(|(k, e)| (strsim::levenshtein(k, &f), *e))
        .filter(|(d, _)| *d <= 1)
        .min_by_key(|(d, _)| *d)
        .map(|(_, e)| e)
}

/// Whether a row of the store is the piece an item window shows (refine aside).
fn same_piece(row: &str, info: &str) -> bool {
    fold(split_refine(row).1) == fold(split_refine(info).1)
}

// ---------------------------------------------------------------------------------------
// Watching one client

/// A panel read before: where, its pixels, when, whether it was a store.
#[derive(Clone, Debug)]
struct Look {
    key: Rect,
    fp: u64,
    at: f64,
    store: bool,
}

/// The store window being looked at: what was handed on already, and (for the player's own
/// store) what waits for a second look.
#[derive(Clone, Debug)]
struct Session {
    key: Rect,
    kind: StoreKind,
    sent: Vec<(String, u64)>,
    pending: Vec<StoreRow>,
    fp: u64,
    at: f64,
    /// Who sells or buys, and the store's title.
    merchant: Option<String>,
    title: Option<String>,
    /// The rows last read and the one picked, for the options of an item window.
    rows: Vec<StoreRow>,
    picked: Option<StoreRow>,
    /// Rows whose options went out.
    affixed: Vec<(String, u64)>,
}

/// The same window as before: a cursor on its edge or a highlighted row moves the panel's edge
/// by a cell or two, which is no new window.
fn same_place(a: &Rect, b: &Rect) -> bool {
    let near = |p: u32, q: u32| p.abs_diff(q) <= 2 * CELL;
    near(a.x, b.x) && near(a.y, b.y) && near(a.x + a.w, b.x + b.w) && near(a.y + a.h, b.y + b.h)
}

/// A panel with changed pixels is read again after this long, unless it was a store (read at
/// once: the list scrolled, or another store opened in the same place).
const RECHECK_SECS: f64 = 12.0;
/// The player's own store counts once the same prices were seen this far apart: while a price
/// is being typed, it changes.
const CONFIRM_SECS: f64 = 2.0;

#[derive(Debug, Default)]
pub struct Outcome {
    pub kind: Option<StoreKind>,
    /// Title of the store the rows come from (another player's store only).
    pub shop: Option<String>,
    /// Its merchant, from the window's title.
    pub merchant: Option<String>,
    /// Rows to hand on now.
    pub rows: Vec<StoreRow>,
    /// A tuning picture and its text, when one was asked for and something looked like a store.
    pub capture: Option<(Rgba, String)>,
    /// An OCR read was made.
    pub read: bool,
    /// What was read and decided, one line each, for `debug/markt-protokoll.txt`.
    pub notes: Vec<String>,
    /// With `ShopWatch::dev`: every picture read and the lines the OCR gave (name, picture,
    /// lines), to build tests from.
    pub dev: Vec<(String, Rgba, String)>,
}

/// The lines of an OCR read as text: position, size and text per line.
pub fn lines_text(lines: &[TextLine]) -> String {
    lines.iter().map(|l| format!("{:.0} {:.0} {:.0} {:.0} | {}\n", l.x, l.y, l.w, l.h, l.text)).collect()
}

fn zeny(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// Store windows of one client over time: which panels were read, and the store being looked at.
#[derive(Debug, Default)]
pub struct ShopWatch {
    looks: Vec<Look>,
    session: Option<Session>,
    /// What the last tuning picture showed (the same store is not saved twice).
    last_capture: Option<u64>,
    /// Keep every picture read and its lines in `Outcome::dev` (tests from real reads).
    pub dev: bool,
}

impl ShopWatch {
    /// Looks for store windows in `frame`; reads at most one panel by OCR (`ocr` takes the crop,
    /// returns lines in its pixels). `capture`: a tuning picture may be made.
    pub fn scan(&mut self, frame: &Rgba, now: f64, db: &mut Prices, capture: bool, ocr: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>) -> Outcome {
        let mut out = Outcome::default();
        self.looks.retain(|l| now - l.at < 600.0);
        for p in find_panels(frame) {
            let Some(area) = read_area(frame, &p) else { continue };
            let crop = frame.crop(area.x as i32, area.y as i32, area.w, area.h);
            let fp = crop.fingerprint();
            let li = self.looks.iter().position(|l| same_place(&l.key, &area));
            if li.is_some_and(|i| self.looks[i].fp == fp) {
                // Unchanged pixels: the same text. The player's own store gets its second look.
                if let Some(s) = self.session.as_mut().filter(|s| same_place(&s.key, &area) && s.fp == fp && now - s.at >= CONFIRM_SECS) {
                    for r in std::mem::take(&mut s.pending) {
                        if !s.sent.contains(&(r.item.clone(), r.price)) {
                            s.sent.push((r.item.clone(), r.price));
                            out.rows.push(r);
                        }
                    }
                    out.kind = Some(s.kind);
                }
                continue;
            }
            let due = li.is_none_or(|i| self.looks[i].store || now - self.looks[i].at >= RECHECK_SECS);
            if !due || out.read {
                continue;
            }
            let Some(mut lines) = ocr(&crop) else { continue };
            out.read = true;
            let stamp = format!("{:.0}", now * 10.0);
            if self.dev {
                out.dev.push((format!("{stamp}_panel"), crop.clone(), lines_text(&lines)));
            }
            // The picked row is white on blue, which the read for dark text misses: it is read
            // on its own and takes the place of what was read there.
            let band = picked_band(&crop);
            let mut band_lines: Vec<usize> = Vec::new();
            if let Some(b) = band {
                let pic = picked_for_ocr(&crop, b);
                let read = ocr(&pic);
                if self.dev {
                    out.dev.push((format!("{stamp}_markiert_{}_{}", b.x, b.y), pic, read.as_deref().map(lines_text).unwrap_or_default()));
                }
                if let Some(picked) = read {
                    lines.retain(|l| {
                        let cy = l.y + l.h / 2.0;
                        !(cy >= b.y as f32 && cy <= (b.y + b.h) as f32 && l.x + l.w > b.x as f32 && l.x < (b.x + b.w) as f32)
                    });
                    for l in picked {
                        band_lines.push(lines.len());
                        lines.push(TextLine { x: l.x + b.x as f32, y: l.y + b.y as f32, ..l });
                    }
                }
            }
            // Coloured prices (a million and more): each such cell read once more on its own.
            for i in unread_prices(&lines).into_iter().take(6) {
                let l = &lines[i];
                let (x0, y0) = ((l.x - 3.0).max(0.0) as u32, (l.y - 3.0).max(0.0) as u32);
                let (x1, y1) = (((l.x + l.w + 3.0) as u32).min(crop.w), ((l.y + l.h + 3.0) as u32).min(crop.h));
                if x1 < x0 + 8 || y1 < y0 + 6 {
                    continue;
                }
                let pic = colored_for_ocr(&crop, Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 });
                let read = ocr(&pic);
                if self.dev {
                    out.dev.push((format!("{stamp}_preis_{x0}_{y0}"), pic, read.as_deref().map(lines_text).unwrap_or_default()));
                }
                let text = read.map(|v| v.iter().map(|t| t.text.trim().to_string()).collect::<Vec<_>>().join(" "));
                if let Some(t) = text.filter(|t| parse_price(t).is_some()) {
                    lines[i].text = t;
                }
            }
            let mut scan = parse_store(&lines, db);
            scan.selected = scan.rows.iter().position(|r| r.lines.iter().any(|i| band_lines.contains(i)));
            if scan.selected.is_none() && !band_lines.is_empty() && scan.usable() {
                scan.selected = picked_row(&lines, &band_lines, &mut scan);
            }
            // The merchant from the title bar, read on its own: the gradient behind it costs the
            // OCR letters in the read of the whole window.
            if scan.usable() && !scan.own && !scan.npc {
                let top = scan.rows.iter().flat_map(|r| r.lines.iter()).map(|&i| lines[i].y).fold(f32::MAX, f32::min);
                if top > 14.0 && top < crop.h as f32 {
                    let pic = title_for_ocr(&crop, (top - 2.0) as u32);
                    let read = ocr(&pic);
                    if self.dev {
                        out.dev.push((format!("{stamp}_titel"), pic, read.as_deref().map(lines_text).unwrap_or_default()));
                    }
                    if let Some(m) = read.iter().flatten().filter_map(|l| merchant_in_title(&l.text).map(|m| (l.y, m))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1) {
                        scan.merchant = Some(m);
                    }
                }
            }
            let info = if scan.usable() { None } else { parse_item_info(&lines, db) };
            let look = Look { key: area, fp, at: now, store: scan.usable() || scan.store_like() || info.is_some() };
            match li {
                Some(i) => self.looks[i] = look,
                None => self.looks.push(look),
            }
            if let Some(kind) = scan.kind.filter(|_| scan.usable()) {
                let s = match self.session.take() {
                    // Another merchant's store in the same place is another store.
                    Some(s) if same_place(&s.key, &area) && s.kind == kind && (scan.merchant.is_none() || s.merchant.is_none() || s.merchant == scan.merchant) => s,
                    _ => Session {
                        key: area,
                        kind,
                        sent: Vec::new(),
                        pending: Vec::new(),
                        fp,
                        at: now,
                        merchant: None,
                        title: None,
                        rows: Vec::new(),
                        picked: None,
                        affixed: Vec::new(),
                    },
                };
                let mut s = Session { fp, key: area, ..s };
                // Only what this read showed: a merchant not read is none rather than the last.
                s.merchant = scan.merchant.clone();
                if scan.title.is_some() {
                    s.title = scan.title.clone();
                }
                s.rows = scan.rows.clone();
                s.picked = scan.selected.map(|i| scan.rows[i].clone());
                let fresh: Vec<StoreRow> = if scan.own {
                    // Prices that stayed since the last read count; the rest waits.
                    let stayed = scan.rows.iter().filter(|r| s.pending.iter().any(|p| p.item == r.item && p.price == r.price) && now - s.at >= CONFIRM_SECS).cloned().collect();
                    s.pending = scan.rows.clone();
                    s.at = now;
                    stayed
                } else {
                    s.pending.clear();
                    scan.rows.clone()
                };
                // The same piece several times in one store: one row with the number of pieces.
                for r in merge_same(fresh) {
                    if !s.sent.contains(&(r.item.clone(), r.price)) {
                        s.sent.push((r.item.clone(), r.price));
                        out.rows.push(r);
                    }
                }
                out.kind = Some(kind);
                out.shop = s.title.clone();
                out.merchant = s.merchant.clone();
                out.notes.push(format!(
                    "{}: Händler {}, {} Zeilen, {} neu{}",
                    if kind == StoreKind::Vending { "Verkaufsstand" } else { "Kauf-Shop" },
                    s.merchant.as_deref().unwrap_or("nicht gelesen"),
                    scan.rows.len(),
                    out.rows.len(),
                    s.picked.as_ref().map(|r| format!(", markiert: {} für {} z", r.item, zeny(r.price))).unwrap_or_default()
                ));
                self.session = Some(s);
            }
            // An item window over a store: the options of the piece go with its row, the picked
            // one, or the only row of that item.
            if let Some(i) = &info {
                let to = match (&self.session, i.affixes.is_empty()) {
                    (_, true) => "ohne Affixe".to_string(),
                    (None, false) => "kein Shop offen, nicht zugeordnet".to_string(),
                    (Some(s), false) => {
                        let same = s.rows.iter().filter(|r| same_piece(&r.item, &i.item)).count();
                        match &s.picked {
                            Some(r) if same_piece(&r.item, &i.item) => format!("an die markierte Zeile ({} z)", zeny(r.price)),
                            _ if same == 1 => "an die einzige Zeile dieses Items".to_string(),
                            Some(r) => format!("nicht zugeordnet: markiert ist {}, {} Zeilen {}", r.item, same, i.item),
                            None => format!("nicht zugeordnet: keine Zeile markiert, {} Zeilen {}", same, i.item),
                        }
                    }
                };
                out.notes.push(format!("Item-Fenster: {}, Affixe: {}, {}", i.item, if i.affixes.is_empty() { "-".to_string() } else { i.affixes.join(" | ") }, to));
            }
            if let (Some(info), Some(s)) = (info.filter(|i| !i.affixes.is_empty()), self.session.as_mut()) {
                let row = s.picked.clone().filter(|r| same_piece(&r.item, &info.item)).or_else(|| {
                    let same: Vec<&StoreRow> = s.rows.iter().filter(|r| same_piece(&r.item, &info.item)).collect();
                    (same.len() == 1).then(|| same[0].clone())
                });
                if let Some(mut row) = row.filter(|r| !s.affixed.contains(&(r.item.clone(), r.price))) {
                    s.affixed.push((row.item.clone(), row.price));
                    row.affixes = info.affixes;
                    // A name cut short in the store's list: the cards from the item window's title.
                    if row.cards.is_empty() {
                        row.cards = info.cards;
                    }
                    out.rows.push(row);
                    out.kind = Some(s.kind);
                    out.shop = s.title.clone();
                    out.merchant = s.merchant.clone();
                }
            }
            if capture && scan.store_like() {
                let sig = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    for r in &scan.rows {
                        (&r.item, r.price).hash(&mut h);
                    }
                    (scan.priced, scan.kind.map(|k| k.word())).hash(&mut h);
                    h.finish()
                };
                if self.last_capture != Some(sig) {
                    self.last_capture = Some(sig);
                    out.capture = Some(tuning_picture(&crop, &lines, &scan));
                }
            }
        }
        out
    }
}

/// The picture of a store window for tuning, with every text painted over that is not a row of
/// a known item or made of window words, and the text that goes with it.
pub fn tuning_picture(crop: &Rgba, lines: &[TextLine], scan: &StoreScan) -> (Rgba, String) {
    let mut img = crop.clone();
    let boxes = |keep: bool| -> Vec<(i32, i32, i32, i32)> {
        lines
            .iter()
            .enumerate()
            .filter(|(i, _)| scan.keep.contains(i) == keep)
            .map(|(_, l)| ((l.x - 3.0) as i32, (l.y - 3.0) as i32, (l.x + l.w + 3.0) as i32, (l.y + l.h + 3.0) as i32))
            .collect()
    };
    let (kept, hidden) = (boxes(true), boxes(false));
    let inside = |b: &[(i32, i32, i32, i32)], x: i32, y: i32| b.iter().any(|&(x0, y0, x1, y1)| x >= x0 && x < x1 && y >= y0 && y < y1);
    const FILL: [u8; 4] = [225, 225, 225, 255];
    for y in 0..img.h {
        for x in 0..img.w {
            let (xi, yi) = (x as i32, y as i32);
            let i = ((y * img.w + x) * 4) as usize;
            let p = [img.data[i], img.data[i + 1], img.data[i + 2], img.data[i + 3]];
            let paint = if inside(&kept, xi, yi) {
                false
            } else {
                // A line that may hold a name goes as a whole; elsewhere dark pixels (text the
                // OCR did not see) go.
                inside(&hidden, xi, yi) || is_ink(p)
            };
            if paint {
                img.data[i..i + 4].copy_from_slice(&FILL);
            }
        }
    }
    let kind = match scan.kind {
        Some(StoreKind::Vending) => "Verkaufsstand",
        Some(StoreKind::Buying) => "Kauf-Shop",
        None => "unbekannt",
    };
    let mut text = format!(
        "Shopfenster: {}, eigener Shop: {}, NPC-Preise: {}, Zeilen mit Preis: {}, bekannte Items: {}, Fensterwörter: {:?}\n\n",
        kind,
        if scan.own { "ja" } else { "nein" },
        if scan.npc { "ja" } else { "nein" },
        scan.priced,
        scan.rows.len(),
        scan.words
    );
    for r in &scan.rows {
        text.push_str(&format!("Zeile: {} | {} z | Menge {}\n", r.item, r.price, r.amount.map_or("?".to_string(), |a| a.to_string())));
    }
    text.push('\n');
    for &i in &scan.keep {
        let l = &lines[i];
        text.push_str(&format!("{:>5.0} {:>5.0} {:>4.0}  {}\n", l.x, l.y, l.h, l.text));
    }
    let hidden_n = lines.len() - scan.keep.len();
    if hidden_n > 0 {
        text.push_str(&format!("\n{} weitere Zeilen ausgeblendet (Namen, Titel und Ähnliches bleiben privat)\n", hidden_n));
    }
    (img, text)
}

#[cfg(test)]
mod tests {

    #[test]
    fn green_prices_are_read_again() {
        let l = |t: &str| TextLine { text: t.into(), x: 193.0, y: 317.0, w: 69.0, h: 12.0 };
        let lines = vec![l("2,cm z"), l("400,000 z"), l("2,ff1) z"), l("Nordfeld Platinum He 400,000 Z"), l("Total : O Zeny")];
        assert_eq!(unread_prices(&lines), vec![0, 2]);
        // A green "2" with its dark rim on white: ink, the white stays paper.
        let mut img = Rgba::new(4, 1);
        img.data.copy_from_slice(&[0, 255, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255, 230, 230, 230, 255]);
        let out = colored_for_ocr(&img, Rect { x: 0, y: 0, w: 4, h: 1 });
        assert_eq!(out.data, vec![0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn the_same_piece_counts_as_pieces() {
        let r = |item: &str, price: u64| StoreRow { item: item.into(), price, amount: None, lines: vec![], affixes: vec![], cards: vec![] };
        let rows = vec![r("Guard's Boots", 400_000); 7].into_iter().chain([r("Nordfeld Platinum Helm", 550_000), r("Nordfeld Platinum Helm", 550_000), r("Nordfeld Platinum Helm", 400_000)]).collect();
        let m = merge_same(rows);
        let got: Vec<(&str, u64, Option<u32>)> = m.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        assert_eq!(got, vec![("Guard's Boots", 400_000, Some(7)), ("Nordfeld Platinum Helm", 550_000, Some(2)), ("Nordfeld Platinum Helm", 400_000, None)]);
    }


    #[test]
    fn enchantments_by_name() {
        assert_eq!(enchant("Fighting Spirit Lv.4"), Some("Fighting Spirit Lv.4"));
        assert_eq!(enchant("Fighting Spirlt Lv.4"), Some("Fighting Spirit Lv.4"));
        assert_eq!(enchant("Force: Storm Gust Lv.1"), Some("Force: Storm Gust Lv.1"));
        assert_eq!(enchant("archer's essence lv.2"), Some("Archer's Essence Lv.2"));
        assert_eq!(enchant("STR +3"), Some("STR +3"));
        assert_eq!(enchant("STR +8"), Some("STR +8"));
        assert_eq!(enchant("Weight : 120"), None);
        assert_eq!(enchant("Gakkung Bow"), None);
    }

    use super::*;

    fn line(text: &str, x: f32, y: f32) -> TextLine {
        TextLine { text: text.into(), x, y, w: 9.0 * text.chars().count() as f32, h: 14.0 }
    }

    /// A window's OCR lines: one entry per line, rows 20 px apart from y = 40.
    fn window(rows: &[&[(&str, f32)]]) -> Vec<TextLine> {
        rows.iter().enumerate().flat_map(|(r, ls)| ls.iter().map(move |(t, x)| line(t, *x, 40.0 + 20.0 * r as f32))).collect()
    }

    #[test]
    fn prices_as_the_windows_show_them() {
        assert_eq!(parse_price("1,250,000 z"), Some(1_250_000));
        assert_eq!(parse_price("1.250.000"), Some(1_250_000));
        assert_eq!(parse_price("1.250.000 Zeny"), Some(1_250_000));
        assert_eq!(parse_price("1'250'000z"), Some(1_250_000));
        assert_eq!(parse_price("980 z"), Some(980));
        assert_eq!(parse_price("980Z"), Some(980));
        assert_eq!(parse_price("1250000"), Some(1_250_000));
        assert_eq!(parse_price("1,5m"), Some(1_500_000));
        assert_eq!(parse_price("1.5M z"), Some(1_500_000));
        assert_eq!(parse_price("150k"), Some(150_000));
        assert_eq!(parse_price("2kk"), Some(2_000_000));
        assert_eq!(parse_price("1,2 Mio"), Some(1_200_000));
        // OCR slips in the digits.
        assert_eq!(parse_price("1,O00,000 z"), Some(1_000_000));
        assert_eq!(parse_price("l2,5OO z"), Some(12_500));
        assert_eq!(parse_price("9,5002z"), Some(9_500), "z read as 2z");
        assert_eq!(parse_price("95002z"), Some(95_002), "without grouping it cannot be told");
        // No prices.
        assert_eq!(parse_price("1,25 z"), None, "a decimal comma without k/m");
        assert_eq!(parse_price("12,34,567"), None, "groups of three");
        assert_eq!(parse_price("0 z"), None);
        assert_eq!(parse_price("2,000,000,000 z"), None, "more than a store can ask");
        assert_eq!(parse_price("5 ea"), None);
        assert_eq!(parse_price("Elunium"), None);
        assert_eq!(parse_price(""), None);
    }

    #[test]
    fn digit_slips_only_in_numbers() {
        assert_eq!(mend_digits("Elunium 1O0,000 z"), "Elunium 100,000 z");
        assert_eq!(mend_digits("Illusion Oridecon"), "Illusion Oridecon");
        assert_eq!(mend_digits("Lv1 1st"), "Lv1 1st");
        assert_eq!(mend_digits("Elunium 1 ,250,000 z"), "Elunium 1,250,000 z");
        assert_eq!(mend_digits("x 5  1, 250,000 z"), "x5  1,250,000 z");
        assert_eq!(mend_digits("5, 120 Stk"), "5, 120 Stk");
        assert_eq!(mend_digits("+7 Blade [4] xl 2,500,000 z"), "+7 Blade [4] x1 2,500,000 z");
        assert_eq!(mend_digits("Box x lO"), "Box x10");
        assert_eq!(mend_digits("Lexx lol"), "Lexx lol");
        assert_eq!(fold("Verkäufer: Öffnen!"), "verkaufer offnen");
    }

    #[test]
    fn another_players_vending_shop() {
        let mut db = Prices::embedded();
        // Name, amount and price in columns, read as separate lines; "Buy" and "Cancel" below.
        let lines = window(&[
            &[("Item", 40.0), ("Amount", 220.0), ("Price", 300.0)],
            &[("Elunium", 40.0), ("5 ea", 220.0), ("120,000 z", 300.0)],
            &[("Oridecon", 40.0), ("12 ea", 220.0), ("135.000 z", 300.0)],
            &[("+7 Blade [4]", 40.0), ("1 ea", 220.0), ("2,500,000 z", 300.0)],
            &[("Total", 40.0), ("0 z", 300.0)],
            &[("Buy", 200.0), ("Cancel", 260.0)],
        ]);
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.kind, Some(StoreKind::Vending));
        assert!(!s.npc && !s.own && s.usable());
        let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        assert_eq!(rows, vec![("Elunium", 120_000, Some(5)), ("Oridecon", 135_000, Some(12)), ("+7 Blade", 2_500_000, Some(1))]);
    }

    /// OCR lines (x, y, height) as the tracker read them from real store windows; the lines it
    /// painted over (shop title, item names it did not know) are left out.
    fn real(lines: &[(f32, f32, f32, &str)]) -> Vec<TextLine> {
        lines.iter().map(|&(x, y, h, t)| TextLine { text: t.into(), x, y, w: 7.0 * t.chars().count() as f32, h }).collect()
    }

    #[test]
    fn another_players_vending_shop_as_the_client_shows_it() {
        let mut db = Prices::embedded();
        // Item list on the left, the purchase list "Buying Items" next to it (Buy and Cancel
        // greyed out until something is picked); no amounts in the rows.
        let lines = real(&[
            (506.0, 81.0, 20.0, "(b Quest"),
            (205.0, 93.0, 12.0, "250,000 z"),
            (76.0, 96.0, 10.0, "Hammer"),
            (206.0, 125.0, 12.0, "100,000 z"),
            (206.0, 157.0, 12.0, "100,000 z"),
            (205.0, 189.0, 12.0, "250,000 z"),
            (76.0, 192.0, 10.0, "Hammer"),
            (205.0, 221.0, 12.0, "250,000 z"),
            (296.0, 226.0, 12.0, "Buying Items"),
            (205.0, 253.0, 12.0, "250,000 z"),
            (205.0, 285.0, 12.0, "200,000 z"),
            (76.0, 287.0, 11.0, "Chain"),
            (206.0, 317.0, 12.0, "150,000 z"),
            (76.0, 319.0, 11.0, "Chain"),
            (205.0, 349.0, 12.0, "350,000 z"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.kind, Some(StoreKind::Vending), "{:?}", s);
        assert!(!s.npc && !s.own && s.usable());
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert_eq!(rows, vec![("Hammer", 250_000), ("Hammer", 250_000), ("Chain", 200_000), ("Chain", 150_000)]);

        let lines = real(&[
            (112.0, 3.0, 10.0, "2644 264"),
            (76.0, 105.0, 16.0, "Elemental Converter (F 19,000 Z"),
            (212.0, 141.0, 12.0, "39,000 z"),
            (296.0, 242.0, 12.0, "Buying Items"),
            (504.0, 403.0, 11.0, "Cancel"),
            (459.0, 404.0, 12.0, "Buy"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.kind, Some(StoreKind::Vending), "{:?}", s);
        assert!(s.usable());
        assert_eq!(s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect::<Vec<_>>(), vec![("Elemental Converter", 19_000)]);
    }

    #[test]
    fn the_store_title_goes_with_the_prices() {
        let mut db = Prices::embedded();
        // Where the client puts it: top left, above the first row, left of the item names.
        let lines = real(&[
            (16.0, 69.0, 13.0, "Cheap  Hammers & Chains"),
            (205.0, 93.0, 12.0, "250,000 z"),
            (76.0, 96.0, 10.0, "Hammer"),
            (205.0, 285.0, 12.0, "200,000 z"),
            (76.0, 287.0, 11.0, "Chain"),
            (296.0, 226.0, 12.0, "Buying Items"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.kind, Some(StoreKind::Vending));
        assert_eq!(s.title.as_deref(), Some("Cheap Hammers & Chains"));
        // Without a line there, or with a window word there, there is no title.
        let s = parse_store(&lines[1..], &mut db);
        assert_eq!(s.title, None);
        let mut words = lines.clone();
        words[0].text = "Buying Items".into();
        assert_eq!(parse_store(&words, &mut db).title, None);
        // The player's own store keeps its title to itself.
        let own = window(&[&[("Shop Name", 40.0)], &[("My Shop", 40.0)], &[("Elunium", 60.0), ("120,000 z", 260.0), ("5 ea", 360.0)], &[("Open", 200.0)]]);
        assert_eq!(parse_store(&own, &mut db).title, None);
    }

    #[test]
    fn the_merchant_comes_from_the_window_title() {
        let mut db = Prices::embedded();
        // The vending window's title bar: "Merchant Shop - <name>"; OCR reads the hyphen as a dash.
        let lines = real(&[
            (16.0, 69.0, 13.0, "Merchant Shop—Shopkeeper_7"),
            (205.0, 93.0, 12.0, "510,000 z"),
            (76.0, 96.0, 10.0, "Hydra Card"),
            (206.0, 125.0, 12.0, "190,000 z"),
            (76.0, 127.0, 11.0, "Andre Card"),
            (296.0, 226.0, 12.0, "Buying Items"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.kind, Some(StoreKind::Vending));
        assert_eq!(s.merchant.as_deref(), Some("Shopkeeper_7"));
        assert_eq!(s.title, None, "the title bar is no store title");
        assert_eq!(s.rows.len(), 2);
    }

    #[test]
    fn the_picked_row_is_read_on_its_own() {
        crate::skip_without_fixtures!();
        // A vending window with the second row picked: white and green text on blue.
        let img = crate::imageops::load_png_rgba(&crate::testdata::path().join("shop_vending_picked.png")).unwrap();
        let band = picked_band(&img).expect("the picked row");
        assert_eq!(band, Rect { x: 72, y: 131, w: 191, h: 28 });
        let dark = picked_for_ocr(&img, band);
        let black = dark.data.chunks_exact(4).filter(|p| p[0] == 0).count();
        // Name and price (with their shadow) go black, the blue white.
        assert!(black > 300 && black * 4 < dark.data.len() / 4, "{black}");
        // Without a picked row: nothing.
        let none = img.crop(0, 200, img.w, 200);
        assert_eq!(picked_band(&none), None);
    }

    #[test]
    fn the_picked_row_with_a_name_a_little_off() {
        let mut db = Prices::embedded();
        let mut lines = real(&[(205.0, 93.0, 12.0, "2,899,999 z"), (76.0, 96.0, 10.0, "Arc Wand"), (205.0, 157.0, 12.0, "189,999 z"), (76.0, 159.0, 13.0, "Arc Wand"), (296.0, 226.0, 12.0, "Buying Items")]);
        let band = vec![lines.len(), lines.len() + 1];
        lines.extend(real(&[(75.0, 126.0, 11.0, "are Wand"), (193.0, 126.0, 12.0, "2,599,999 Z")]));
        let mut scan = parse_store(&lines, &mut db);
        assert_eq!(scan.rows.len(), 2, "the misread name is no item: {:?}", scan.rows);
        let i = picked_row(&lines, &band, &mut scan).expect("taken as the store's other Arc Wand");
        assert_eq!((scan.rows[i].item.as_str(), scan.rows[i].price), ("Arc Wand", 2_599_999));
        let mut scan = parse_store(&lines, &mut db);
        lines[band[0]].text = "Zzzq".into();
        assert_eq!(picked_row(&lines, &band, &mut scan), None, "nothing like a row of the store");
    }

    #[test]
    fn the_options_of_a_piece_in_its_item_window() {
        let mut db = Prices::embedded();
        // An item window as read (picture left, text right) with the boxes of the random options
        // below it, which start further left.
        let lines = real(&[
            (103.0, 30.0, 10.0, "Arc Wand"),
            (215.0, 32.0, 9.0, "Collection"),
            (107.0, 53.0, 11.0, "Magic staff retaining"),
            (107.0, 148.0, 11.0, "INT +3, Unbreakable."),
            (107.0, 166.0, 9.0, "MATK +95"),
            (107.0, 203.0, 11.0, "Type : One-Handed Staff"),
            (107.0, 221.0, 9.0, "ATK : 60"),
            (107.0, 239.0, 12.0, "Weight : 40"),
            (107.0, 277.0, 12.0, "Required Level : 24"),
            (25.0, 359.0, 9.0, "MATK +23"),
            (25.0, 388.0, 10.0, "Variable Casting Time -10%"),
            (25.0, 414.0, 10.0, "Magical Damage to Demon Monsters +10%"),
        ]);
        let info = parse_item_info(&lines, &mut db).expect("an item window");
        assert_eq!(info.item, "Arc Wand");
        assert_eq!(info.affixes, ["MATK +23", "Variable Casting Time -10%", "Magical Damage to Demon Monsters +10%"]);
        // Without options: the window, nothing to add.
        assert_eq!(parse_item_info(&lines[..9], &mut db).unwrap().affixes, Vec::<String>::new());
        // A store window or any other panel is no item window.
        let store = real(&[(205.0, 93.0, 12.0, "510,000 z"), (76.0, 96.0, 10.0, "Hydra Card"), (296.0, 226.0, 12.0, "Buying Items")]);
        assert_eq!(parse_item_info(&store, &mut db), None);
        assert!(same_piece("+7 Arc Wand", "Arc Wand") && !same_piece("Arc Wand", "Wand"));
    }

    /// Item windows as Windows OCR read them on the user's PC, inside a panel with other windows
    /// above and beside them: the name is not the topmost line of the panel.
    #[test]
    fn the_options_of_an_item_window_among_other_windows() {
        let mut db = Prices::embedded();
        // The bow of the user's PC: two cards in the name, which the window cuts short.
        let bow = real(&[
            (180.0, 0.0, 7.0, "L.'ldl y"),
            (343.0, 43.0, 11.0, "Gakkunds Discou..."),
            (145.0, 91.0, 11.0, "Gacha"),
            (168.0, 126.0, 13.0, "+9 Double Kingbird Gakkung B..."),
            (11.0, 141.0, 10.0, "Fire Convertf"),
            (172.0, 149.0, 13.0, "Composite bow modeled"),
            (172.0, 242.0, 12.0, "Type : Bow"),
            (172.0, 260.0, 10.0, "ATK : 100"),
            (172.0, 278.0, 13.0, "Weight :"),
            (10.0, 291.0, 11.0, "Books 7%"),
            (172.0, 335.0, 13.0, "Equippable by : Thief, Archer"),
            (90.0, 430.0, 10.0, "ATK +29"),
            (90.0, 459.0, 10.0, "FLEE +15"),
        ]);
        let info = parse_item_info(&bow, &mut db).expect("the bow's item window");
        assert_eq!((info.item.as_str(), info.cards.len(), info.affixes.clone()), ("+9 Gakkung Bow", 2, vec!["ATK +29".to_string(), "FLEE +15".to_string()]));
        let muffler = real(&[
            (79.0, 27.0, 10.0, "NEUTRAL JURS"),
            (168.0, 62.0, 11.0, "+7 Muffler"),
            (172.0, 85.0, 11.0, "Thick scarf worn to cover"),
            (11.0, 126.0, 10.0, "GEAR"),
            (172.0, 141.0, 12.0, "Type : Garment"),
            (172.0, 177.0, 13.0, "Weight :"),
            (10.0, 227.0, 11.0, "+7 Refineme"),
            (172.0, 215.0, 13.0, "Equippable by : All -lobs"),
            (90.0, 312.0, 10.0, "MHP +227"),
            (90.0, 341.0, 10.0, "FLEE +11"),
            (90.0, 370.0, 13.0, "Damage Taken from Demi-Human Monsters -7"),
            (126.0, 438.0, 20.0, "(E) Shopi Shopa"),
        ]);
        let info = parse_item_info(&muffler, &mut db).expect("the muffler's item window");
        assert_eq!(info.affixes, ["MHP +227", "FLEE +11", "Damage Taken from Demi-Human Monsters -7"]);
        // Two item windows side by side (comparing): the left one, with only its own options.
        let boots = real(&[
            (199.0, 20.0, 12.0, "O Inventory"),
            (100.0, 106.0, 11.0, "Hill Patrol Boots"),
            (380.0, 106.0, 11.0, "Hill Patrol Boots"),
            (104.0, 298.0, 12.0, "Type : Shoes"),
            (384.0, 298.0, 13.0, "Type : Shoes"),
            (22.0, 457.0, 10.0, "FLEE +13"),
            (302.0, 457.0, 13.0, "Item Healing Received +7%"),
        ]);
        let info = parse_item_info(&boots, &mut db).expect("the left item window");
        assert_eq!(info.affixes, ["FLEE +13"]);
    }

    #[test]
    fn the_npc_shop_window_is_no_player_store() {
        let mut db = Prices::embedded();
        // An NPC's shop: "Shop Items" above, the purchase list "Buying Items" and a total below.
        let lines = real(&[
            (16.0, 69.0, 13.0, "Shop Items"),
            (230.0, 128.0, 10.0, "250 z"),
            (76.0, 130.0, 13.0, "Fly Wing"),
            (220.0, 160.0, 12.0, "1,000 z"),
            (76.0, 162.0, 13.0, "Butterfly Wing"),
            (231.0, 192.0, 10.0, "150 z"),
            (220.0, 224.0, 12.0, "1,500 z"),
            (280.0, 226.0, 12.0, "—Buying Items"),
            (237.0, 256.0, 10.0, "50 z"),
            (76.0, 258.0, 13.0, "Empty Bottle"),
            (237.0, 288.0, 10.0, "60 z"),
            (76.0, 290.0, 11.0, "Blue Herb"),
            (230.0, 320.0, 10.0, "450 z"),
            (292.0, 324.0, 11.0, "Total :"),
            (350.0, 325.0, 12.0, "700 zeny"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert!(s.npc, "{:?}", s);
        assert!(!s.usable());
    }

    #[test]
    fn rows_in_one_line_and_two_line_layouts() {
        let mut db = Prices::embedded();
        // Windows OCR keeps a row together when the gaps are small.
        let one = window(&[&[("Elunium x3 125,000z", 40.0)], &[("Rough Elunium  20 Stk  9.500 Zeny", 40.0)], &[("Vending", 40.0)]]);
        let s = parse_store(&one, &mut db);
        let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        assert_eq!(rows, vec![("Elunium", 125_000, Some(3)), ("Rough Elunium", 9_500, Some(20))]);
        assert_eq!(s.kind, Some(StoreKind::Vending));
        // Price and amount below the name.
        let two = window(&[&[("Oridecon", 60.0)], &[("Preis: 140.000", 60.0), ("Menge: 4", 220.0)], &[("Verkaufsstand", 40.0)]]);
        let s = parse_store(&two, &mut db);
        assert_eq!(s.rows.len(), 1, "{:?}", s);
        assert_eq!((s.rows[0].item.as_str(), s.rows[0].price, s.rows[0].amount), ("Oridecon", 140_000, Some(4)));
        assert_eq!(s.kind, Some(StoreKind::Vending));
    }

    #[test]
    fn buying_stores() {
        let mut db = Prices::embedded();
        // Another player's buying store in the German client: "Verkaufen" is the button.
        let lines = window(&[
            &[("Kaufladen", 40.0)],
            &[("Preislimit: 5.000.000 z", 40.0)],
            &[("Elunium", 40.0), ("10", 220.0), ("95.000 z", 300.0)],
            &[("Poring Card", 40.0), ("1", 220.0), ("8.000 z", 300.0)],
            &[("Verkaufen", 200.0), ("Abbrechen", 280.0)],
        ]);
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.kind, Some(StoreKind::Buying));
        let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        assert_eq!(rows, vec![("Elunium", 95_000, Some(10)), ("Poring Card", 8_000, Some(1))]);
        // English client, no title word: the "Sell" button and amounts on every row.
        let lines = window(&[&[("Oridecon", 40.0), ("x 7", 220.0), ("90,000 z", 300.0)], &[("Sell", 200.0), ("Cancel", 260.0)]]);
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.kind, Some(StoreKind::Buying));
        assert_eq!(s.rows[0].amount, Some(7));
        // The own buying store being set up.
        let lines = window(&[&[("Buying Store", 40.0)], &[("Shop Name", 40.0)], &[("Elunium", 40.0), ("2", 220.0), ("100,000 z", 300.0)], &[("Open", 200.0)]]);
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.kind, Some(StoreKind::Buying));
        assert!(s.own);
    }

    #[test]
    fn npc_windows_and_other_windows_are_no_stores() {
        let mut db = Prices::embedded();
        // An NPC shop: twice the sell price (less Discount), no amounts.
        let shop = window(&[&[("Red Potion", 40.0), ("10 z", 300.0)], &[("Fly Wing", 40.0), ("190 z", 300.0)], &[("Buy", 200.0)]]);
        let s = parse_store(&shop, &mut db);
        assert!(s.npc && !s.usable(), "{:?}", s);
        // Selling loot to an NPC: amounts, a "Sell" button, but NPC sell prices (Overcharge).
        let sale = window(&[&[("Jellopy", 40.0), ("x 120", 220.0), ("3 z", 300.0)], &[("Fly Wing", 40.0), ("x 3", 220.0), ("155 z", 300.0)], &[("Sell", 200.0)]]);
        let s = parse_store(&sale, &mut db);
        assert!(s.npc && !s.usable(), "{:?}", s);
        // The inventory: "Zeny 255" and the weight are no prices.
        let inv = window(&[&[("Inventory", 40.0)], &[("Zeny", 40.0), ("1,234,567", 300.0)], &[("945 / 5650", 200.0)]]);
        let s = parse_store(&inv, &mut db);
        assert!(s.rows.is_empty() && s.priced == 0, "{:?}", s);
        // A shop title or a chat line with prices: no window words, no buttons.
        let chat = window(&[&[("S> Elu 100k, Ori 120k", 40.0)], &[("Elunium 100,000 z", 40.0)]]);
        let s = parse_store(&chat, &mut db);
        assert_eq!(s.kind, None);
        assert!(!s.usable());
        // Unknown names never become rows.
        let junk = window(&[&[("Qwxzy Gizmo", 40.0), ("1 ea", 220.0), ("100,000 z", 300.0)], &[("Vending", 40.0)]]);
        let s = parse_store(&junk, &mut db);
        assert!(s.rows.is_empty() && s.priced == 1 && s.store_like());
    }

    /// The game world: dark, a little noise.
    fn world() -> Rgba {
        let mut f = Rgba::new(800, 600);
        for (i, px) in f.data.chunks_mut(4).enumerate() {
            let v = 40 + (i * 7 % 23) as u8;
            px.copy_from_slice(&[v, v + 5, v / 2, 255]);
        }
        f
    }

    /// A client picture with a window of the client's look: title bar, white body, black rows.
    fn frame_with_window(x0: u32, y0: u32, w: u32, h: u32) -> Rgba {
        let mut f = world();
        let grad: [[u8; 3]; 14] = [
            [173, 189, 222], [206, 214, 239], [181, 198, 231], [181, 198, 239], [156, 173, 222], [165, 189, 231], [156, 181, 231], [189, 206, 247], [173, 198, 247],
            [206, 222, 255], [189, 222, 247], [222, 247, 255], [198, 222, 247], [214, 239, 255],
        ];
        let mut set = |x: u32, y: u32, c: [u8; 3]| {
            let i = ((y * f.w + x) * 4) as usize;
            f.data[i..i + 3].copy_from_slice(&c);
        };
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let dy = y - y0;
                let c = if dy < 14 {
                    grad[dy as usize]
                } else if dy == 14 {
                    [0, 0, 0]
                } else {
                    [255, 255, 255]
                };
                set(x, y, c);
            }
        }
        // Rows of "text": black strokes in the body.
        for r in 0..6 {
            let y = y0 + 30 + r * 22;
            for x in (x0 + 20..x0 + w - 30).filter(|x| x % 7 < 3) {
                for yy in y..y + 9 {
                    set(x, yy, [0, 0, 0]);
                }
            }
        }
        f
    }

    #[test]
    fn finds_the_window_and_its_title_bar() {
        let f = frame_with_window(200, 100, 320, 180);
        let panels = find_panels(&f);
        assert_eq!(panels.len(), 1, "{:?}", panels);
        let p = panels[0];
        assert!(p.rect.x <= 208 && p.rect.x + p.rect.w >= 510 && p.rect.y <= 130 && p.rect.y + p.rect.h >= 260, "{:?}", p);
        assert_eq!(p.title, Some(100));
        let area = read_area(&f, &p).unwrap();
        assert_eq!(area.y, 100, "the title is read too (store words)");
        // Nothing but game world: no panel.
        assert!(find_panels(&world()).is_empty());
    }

    #[test]
    fn watch_reads_once_and_hands_rows_on_once() {
        let mut db = Prices::embedded();
        let f = frame_with_window(200, 100, 320, 180);
        let lines = window(&[&[("Vending", 20.0)], &[("Elunium", 20.0), ("5 ea", 180.0), ("120,000 z", 240.0)], &[("Buy", 150.0)]]);
        let mut reads = 0;
        let mut ocr = |_: &Rgba| {
            reads += 1;
            Some(lines.clone())
        };
        let mut w = ShopWatch::default();
        let a = w.scan(&f, 10.0, &mut db, true, &mut ocr);
        assert_eq!(a.kind, Some(StoreKind::Vending));
        assert_eq!(a.rows.len(), 1);
        let (pic, text) = a.capture.expect("a tuning picture");
        let area = read_area(&f, &find_panels(&f)[0]).unwrap();
        assert_eq!((pic.w, pic.h), (area.w, area.h));
        assert!(text.contains("Elunium") && text.contains("Verkaufsstand"), "{}", text);
        // The same pixels again: no new read, nothing handed on twice, no second picture.
        let b = w.scan(&f, 15.0, &mut db, true, &mut ocr);
        assert!(!b.read && b.rows.is_empty() && b.capture.is_none());
        drop(ocr);
        assert_eq!(reads, 2, "the window and its title bar, once");
    }

    #[test]
    fn other_windows_are_read_now_and_then_only() {
        let mut db = Prices::embedded();
        let inventory = window(&[&[("Inventory", 20.0)], &[("Zeny", 20.0), ("255", 200.0)]]);
        let mut reads = 0;
        let mut ocr = |_: &Rgba| {
            reads += 1;
            Some(inventory.clone())
        };
        let mut w = ShopWatch::default();
        assert!(w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, true, &mut ocr).read);
        // Moved a little (or a cursor on its edge): the same window, not read again so soon.
        let moved = frame_with_window(216, 100, 320, 180);
        let b = w.scan(&moved, 14.0, &mut db, true, &mut ocr);
        assert!(!b.read && b.capture.is_none());
        assert!(w.scan(&moved, 30.0, &mut db, true, &mut ocr).read);
        drop(ocr);
        assert_eq!(reads, 2);
    }

    #[test]
    fn own_store_counts_after_a_second_look() {
        let mut db = Prices::embedded();
        let f = frame_with_window(200, 100, 320, 180);
        let lines = window(&[&[("Vending", 20.0)], &[("Shop Name", 20.0)], &[("Elunium", 20.0), ("5 ea", 180.0), ("120,000 z", 240.0)]]);
        let mut ocr = |_: &Rgba| Some(lines.clone());
        let mut w = ShopWatch::default();
        let a = w.scan(&f, 10.0, &mut db, false, &mut ocr);
        assert!(a.read && a.rows.is_empty(), "the price may still be typed");
        let b = w.scan(&f, 14.0, &mut db, false, &mut ocr);
        assert_eq!(b.rows.len(), 1);
        assert_eq!(b.rows[0].price, 120_000);
    }

    #[test]
    fn tuning_picture_hides_names_and_titles() {
        let mut db = Prices::embedded();
        let mut img = Rgba::new(300, 100);
        img.data.iter_mut().for_each(|b| *b = 255);
        // Black text everywhere: a title, a row, a stray name the OCR missed.
        for y in [5u32, 30, 70] {
            for x in 10..200 {
                let i = ((y * 300 + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        let lines = vec![
            TextLine { text: "Hans' Laden S>Elu".into(), x: 10.0, y: 2.0, w: 190.0, h: 8.0 },
            TextLine { text: "Elunium 5 ea 120,000 z".into(), x: 10.0, y: 27.0, w: 190.0, h: 8.0 },
        ];
        let scan = StoreScan { keep: vec![1], ..parse_store(&lines, &mut db) };
        let (pic, text) = tuning_picture(&img, &lines, &scan);
        let dark = |y: u32| (10..200).any(|x| pic.px(x, y)[0] < 90);
        assert!(!dark(5), "title painted over");
        assert!(dark(30), "item row readable");
        assert!(!dark(70), "unread text painted over");
        assert!(!text.contains("Hans"), "{}", text);
        assert!(text.contains("1 weitere Zeilen ausgeblendet"), "{}", text);
    }
}
