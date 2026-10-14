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
//!   Name"); it goes with the prices, and it is read once more on its own ([`read_window`]). The
//!   store's own title is only on the sign above the merchant, which the window does not tie to
//!   it. The player's own store stays private.
//! - Prices are drawn in colour by their size, most over a lighter copy of the glyph: the read
//!   takes the copies off ([`panel_for_ocr`]), and the prices are also read from their pixels
//!   ([`price_cells`]) where the OCR loses them. Another player's vending window draws the
//!   amounts over the items' icons ([`icon_count`]): they go into the read from the pixels too.
//! - A name too long for its line goes on in a second one, and one too long for two ends in
//!   "..." (`join_wrapped`); a second line the OCR did not read is told by its pixels.
//! - The picked row is drawn on blue, which a read for dark text takes for ink: its blue is made
//!   white for the read ([`picked_band`]).
//! - An item window opened on a row (picture, name and description, and below it boxes with the
//!   piece's random options) adds those options to the picked row, or to the only row of that
//!   piece, the same item with the same refine ([`parse_item_info`]). The window of the piece the
//!   character wears, opened beside it to compare, is left out (it is blue), and the option
//!   boxes are read a second time on their own ([`read_window`]). An enchantment's window opened
//!   from a slot of that item window adds the enchantment ([`parse_enchant_window`]).
//! - An item window whose title names no item by itself (cut short after the cards, "+7 Double
//!   Bloody Fatal Boulde...", or the start of a costume and its bound twin) is named by the
//!   description under the title, compared with the texts of the player's own client
//!   (`itemdesc`, read in the background, never waited for): only the one item whose text fits
//!   best by far, else none ([`parse_item_info`]).
//!
//! When something looks like a store, the engine saves one picture of it now and then
//! (`debug/shop_<time>.png` with the read lines) to tune this with. Only rows of known items and
//! lines made of window words stay readable in it; every other text (the shop title, names, the
//! title bar) is painted over, and so is dark text the OCR did not even see.

use crate::imageops::Rgba;
use crate::loot::Prices;
use crate::market::{market_piece, market_piece_in_row, merchant_in_title, split_refine, vending_title, StoreKind, MAX_AMOUNT, MAX_PRICE};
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
    // The client's price digits as the de-DE OCR reads them: the 9 as g (or q), the comma
    // between groups as "/", a space after it ("24,ggg Z", "1,950/000 z", "499, ggg Z"). Only in
    // the shape of a price, groups of three before z or Zeny, with a digit or a g in it, so names
    // ("Chonchon Egg", "Gakkungg, Kumt") stay. An "a" is no 9: it was a 3 in one window and an 8
    // in another ("agg,ggg Z", "ag,ggg Z"), and such a price stays unread.
    static PRICE_SHAPE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let shape = PRICE_SHAPE.get_or_init(|| regex::Regex::new(r"(^|[^\p{L}\p{N}_])([0-9gqOolI|]{1,3}(?:[.,/] ?[0-9gqOolI|]{3})+)( ?(?:[zZ]eny|[zZ])\b)").unwrap());
    let s = &shape.replace_all(s, |c: &regex::Captures| {
        if !c[2].chars().any(|ch| ch.is_ascii_digit() || matches!(ch, 'g' | 'q')) {
            return c[0].to_string();
        }
        let n: String = c[2]
            .chars()
            .filter(|&ch| ch != ' ')
            .map(|ch| match ch {
                'g' | 'q' => '9',
                'O' | 'o' => '0',
                'l' | 'I' | '|' => '1',
                '/' => ',',
                ch => ch,
            })
            .collect();
        format!("{}{}{}", &c[1], n, &c[3])
    });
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
        let slashed = i >= 2 && b[i - 1] == b'/' && b[i - 2].is_ascii_digit();
        if !c.is_ascii_digit() || depth > 0 || !word_start || slashed {
            i += 1;
            continue;
        }
        let start = i;
        let mut j = i;
        while j < b.len() && (b[j].is_ascii_digit() || (matches!(b[j], b'.' | b',' | b'\'') && j + 1 < b.len() && b[j + 1].is_ascii_digit())) {
            j += 1;
        }
        // Glued to a slash and more digits ("14,000/000" with its z lost, a weight "32/100"):
        // no number of its own, never 14,000 z.
        if j + 1 < b.len() && b[j] == b'/' && b[j + 1].is_ascii_digit() {
            i = j + 1;
            continue;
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
    /// Title of another player's store: never read. The client's vending window shows none (it
    /// is on the sign above the merchant); every line taken for one was the title bar misread.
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
/// and Cancel). Its title only names the merchant, so this list is what tells it apart; the
/// window writes no amounts in its rows: they are drawn over the item's icon ([`icon_count`]).
const CART_WORDS: &[&str] = &["buying items"];
/// The Shop Search window (searching the stores of the whole server): its title, its search
/// field and its count of searches left. Its result table has the column heads "Shop Name |
/// Item | Qty. | Price" (see [`search_area`]).
const SEARCH_WORDS: &[&str] = &["shop search", "contains word", "remaining searches", "search results"];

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

/// The purchase list's title a letter or two off, as the OCR reads it now and then: "Buyinq
/// Item", "Buying Item", "Buyinfltems". "Buying Store" and "Shop Items" are four and more off.
fn cart_line(text: &str) -> bool {
    let f: String = fold(text).chars().filter(|c| !c.is_whitespace()).collect();
    (9..=13).contains(&f.chars().count()) && strsim::levenshtein(&f, "buyingitems") <= 2
}

/// Where the Shop Search window lies in a read (x0, y0, x1, y1), found by its column heads: a
/// line "Shop Name" with "Price" or "Qty." right of it on its row. The window is often open
/// beside a store (opened from its results); its rows are offers of many stores and must not
/// mix into the store's rows (visual rows only go by height). Measured on the market walk: the
/// rank icons of its rows 54 px left of "Shop Name", its title 83 px above it, its "Previous"
/// 275 px below it, the prices up to 25 px right of "Price".
fn search_area(lines: &[TextLine]) -> Option<(f32, f32, f32, f32)> {
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    // "Shop Name" a letter off now and then ("S op Name").
    let shop_name = |t: &str| {
        let f: String = fold(t).chars().filter(|c| !c.is_whitespace()).collect();
        (6..=10).contains(&f.chars().count()) && strsim::levenshtein(&f, "shopname") <= 1
    };
    lines.iter().filter(|l| shop_name(&l.text)).find_map(|s| {
        let heads: Vec<&TextLine> = lines.iter().filter(|l| (cy(l) - cy(s)).abs() <= 6.0 && l.x > s.x && l.x < s.x + 450.0).collect();
        let column = |words: &[&str]| heads.iter().any(|l| words.contains(&fold(&l.text).as_str()));
        if !column(&["price", "preis", "qty", "quantity", "menge", "anzahl"]) {
            return None;
        }
        let right = heads.iter().map(|l| l.x + l.w).fold(s.x + s.w, f32::max);
        Some((s.x - 70.0, s.y - 100.0, right + 60.0, s.y + 300.0))
    })
}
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

/// A number of a row that is its price: with "z", a price label, or grouped and 1,000 or more.
fn is_price(n: &Num) -> bool {
    (n.unit || n.price_label || (n.grouped && n.value >= 1000)) && !n.amount && !n.amount_label
}

/// Where the name of a row's text is (byte range): up to its first number. The icon's count read
/// in front of the name ("96  Driller Card"): plain numbers before the first letter do not end the
/// name. A price or a labelled number there does.
fn name_span(text: &str, nums: &[Num]) -> (usize, usize) {
    let first = text.find(char::is_alphabetic).unwrap_or(text.len());
    let lead = nums.iter().take_while(|n| n.end <= first && !is_price(n) && !n.price_label && !n.amount_label).count();
    let start = if lead > 0 { nums[lead - 1].end } else { 0 };
    let end = nums[lead..].iter().map(|n| n.start).min().unwrap_or(text.len());
    (start, end.max(start))
}

/// How far below the line of a name (top to top) the client draws the rest of a name it wrapped:
/// 12 to 16 px on the captures of the market walk ("+9 Subjugation T" over "eam's Armor": 13),
/// where the name of the next row is 25 px and more below.
const WRAP_DY: std::ops::RangeInclusive<f32> = 8.0..=20.0;
/// How far left of the name's line the rest of it may start: the OCR reads the icon's count or a
/// bit of the icon into it ("1) earn's Armor", "2621 f Token": 17 to 32 px further left), or the
/// first letter of the name was lost (8 px).
const WRAP_DX: std::ops::RangeInclusive<f32> = -40.0..=12.0;

/// The name of a store row ([`clean_name`]), with the "..." of a name the window cut short kept:
/// the item is then the one whose name starts so (see `market::market_piece`).
fn row_name(raw: &str) -> String {
    let t = raw.trim_end();
    let name = clean_name(raw);
    if (t.ends_with("...") || t.ends_with('…')) && !name.is_empty() {
        format!("{name}...")
    } else {
        name
    }
}

/// The item a store row's name stands for, as [`parse_store`] takes it.
fn row_item(name: &str, db: &mut Prices) -> Option<(String, Vec<String>)> {
    market_piece_in_row(&row_name(name), db)
}

/// Names the client wrapped over two lines: the name breaks where the line is full, in the middle
/// of a word or at a space ("+9 Subjugation T" / "eam's Armor", "+5 Double Hurricane" / "Tsurugi",
/// "Boulder Dwarf Squad" / "Leader Card"), and a name too long for two lines ends in "..." on the
/// second ("Armor +7 Refinem" / "ent Guarante..."). The OCR reads each line as one of its own, so
/// the first line alone is no item and the second goes with no price.
///
/// A line right below a line with a name (see [`WRAP_DY`], [`WRAP_DX`]) and without a price of its
/// own is joined to the name, glued and with a space between, the second line also without its
/// first words where they are no letters ("1)", the icon's count) or where the line starts left of
/// the name with a word of one or two letters ("RI unny Cape"); a line read nowhere there
/// ([`UNREAD_TAIL`]) only says that the name goes on. A name of two lines that is no item is taken
/// as cut short ("...", which the OCR often loses): the one item whose name starts so. The first
/// line gets the text of both and the height of both (the price may stand at the second's), the
/// second is emptied, so the rows' line numbers stay those of `lines`.
///
/// The join counts when all the ways of it that are items of the game are the same item, and the
/// first line alone is no other. Where they name different items, or nothing names an item while
/// the first line alone is a whole item and the pixels show more of the name below it, the name
/// is in doubt: its row is left out. Returns the lines, the pairs (first, second) joined and the
/// lines in doubt.
fn join_wrapped(lines: &[TextLine], db: &mut Prices) -> (Vec<TextLine>, Vec<(usize, usize)>, Vec<usize>) {
    let mut out = lines.to_vec();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut doubtful: Vec<usize> = Vec::new();
    let letters = |s: &str| s.chars().filter(|c| c.is_alphabetic()).count();
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by(|&a, &b| lines[a].y.total_cmp(&lines[b].y));
    for &h in &order {
        if pairs.iter().any(|&(a, b)| a == h || b == h) || lines[h].text.trim().is_empty() {
            continue;
        }
        let head = mend_digits(lines[h].text.trim());
        let nums = numbers(&head);
        let (s, e) = name_span(&head, &nums);
        let name = clean_name(&head[s..e]);
        if letters(&name) < 4 {
            continue;
        }
        let tail = (0..lines.len())
            .filter(|&t| t != h && !pairs.iter().any(|&(a, b)| a == t || b == t))
            .filter(|&t| {
                let l = &lines[t];
                WRAP_DY.contains(&(l.y - lines[h].y)) && WRAP_DX.contains(&(l.x - lines[h].x)) && l.x + l.w > lines[h].x + 4.0 && (letters(&l.text) >= 1 || l.text == UNREAD_TAIL)
            })
            .filter(|&t| !numbers(&mend_digits(&lines[t].text)).iter().any(is_price))
            .min_by(|&a, &b| (lines[a].text == UNREAD_TAIL).cmp(&(lines[b].text == UNREAD_TAIL)).then(lines[a].y.total_cmp(&lines[b].y)));
        let Some(t) = tail else { continue };
        // The ways to join them; a second line the OCR did not read (see `with_unread_tails`)
        // leaves the name cut short. The second line also without what the OCR read of the icon
        // in front of it.
        let mut joins: Vec<String> = Vec::new();
        if lines[t].text == UNREAD_TAIL {
            joins.push(format!("{name}..."));
        } else {
            let words: Vec<&str> = lines[t].text.split_whitespace().collect();
            let lead = words.iter().take_while(|w| letters(w) == 0).count();
            let mut rests = vec![words.join(" "), words[lead..].join(" ")];
            if lines[t].x < lines[h].x - 4.0 && words.len() > lead + 1 && words[lead].chars().count() <= 2 {
                rests.push(words[lead + 1..].join(" "));
            }
            rests.dedup();
            for rest in rests.iter().filter(|r| letters(r) >= 1) {
                joins.extend(["", " "].map(|glue| format!("{name}{glue}{rest}")));
            }
        }
        // Every way that names an item, and that item; a long name also as cut short.
        let mut found: Vec<(String, (String, Vec<String>))> = Vec::new();
        for joined in joins {
            let long = joined.chars().filter(|c| c.is_alphanumeric()).count() >= 12;
            let cut = format!("{}...", joined.trim_end_matches(['.', '…', ' ']));
            let hit = row_item(&joined, db).map(|p| (joined.clone(), p)).filter(|_| lines[t].text != UNREAD_TAIL || long);
            found.extend(hit.or_else(|| if long { row_item(&cut, db).map(|p| (cut, p)) } else { None }));
        }
        let alone = row_item(&name, db);
        let Some((joined, piece)) = found.first().cloned() else {
            // The first line a whole item by its own name, more of the name below it.
            let whole = alone.as_ref().is_some_and(|(item, _)| name_key(split_refine(item).1) == name_key(&strip_refine(&name)));
            if lines[t].text == UNREAD_TAIL && whole {
                doubtful.push(h);
            }
            continue;
        };
        if found.iter().any(|(_, p)| *p != piece) || alone.is_some_and(|alone| alone != piece) {
            doubtful.push(h);
            continue;
        }
        let l = &mut out[h];
        l.text = format!("{}{}{}{}", &head[..s], joined, if e < head.len() { "  " } else { "" }, &head[e..]);
        l.h = (lines[t].y + lines[t].h - l.y).max(l.h);
        out[t].text.clear();
        pairs.push((h, t));
    }
    (out, pairs, doubtful)
}

/// Letters and digits of a name, lower case, without its slots.
fn name_key(name: &str) -> String {
    let mut depth = 0;
    name.chars()
        .filter(|&c| {
            match c {
                '[' => depth += 1,
                ']' => depth = (depth - 1).max(0),
                _ => {}
            }
            depth == 0 && c.is_alphanumeric()
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// A name without the refine in front ("+7 Hood": "Hood"), as OCR reads it ("+ 7", "+7Hood").
fn strip_refine(name: &str) -> String {
    let t = name.trim_start();
    match t.strip_prefix('+') {
        Some(rest) => rest.trim_start().trim_start_matches(|c: char| c.is_ascii_digit()).trim_start().to_string(),
        None => t.to_string(),
    }
}

/// Reads the item rows and the kind of a store from the OCR lines of a window.
pub fn parse_store(lines: &[TextLine], db: &mut Prices) -> StoreScan {
    let mut scan = StoreScan::default();
    // A Shop Search window in the read: its lines are no part of a store beside it. They are
    // emptied rather than dropped, so the rows' line numbers stay those of `lines`. Where its
    // column heads were not read, its words still say that "Shop Name" may be its column.
    let area = search_area(lines);
    let searching = area.is_none() && lines.iter().any(|l| SEARCH_WORDS.iter().any(|w| format!(" {} ", fold(&l.text)).contains(&format!(" {} ", w))));
    let emptied: Vec<TextLine>;
    let lines = match area {
        Some((x0, y0, x1, y1)) => {
            let inside = |l: &TextLine| (x0..=x1).contains(&(l.x + l.w / 2.0)) && (y0..=y1).contains(&(l.y + l.h / 2.0));
            emptied = lines.iter().map(|l| if inside(l) { TextLine { text: String::new(), ..l.clone() } } else { l.clone() }).collect();
            &emptied[..]
        }
        None => lines,
    };
    let all = lines.iter().map(|l| fold(&l.text)).collect::<Vec<_>>().join(" | ");
    let has = |words: &'static [&'static str], scan: &mut StoreScan| {
        let found: Vec<&'static str> = words.iter().copied().filter(|w| all.split(" | ").any(|l| format!(" {} ", l).contains(&format!(" {} ", w)))).collect();
        scan.words.extend(&found);
        !found.is_empty()
    };
    let buying = has(BUYING_WORDS, &mut scan);
    let vending = has(VENDING_WORDS, &mut scan);
    // The Shop Search's "Shop Name" is a column head, no field of the player's own store.
    scan.own = !searching && has(OWN_WORDS, &mut scan);
    let mut cart = has(CART_WORDS, &mut scan);
    let cart_lines: Vec<usize> = if cart { Vec::new() } else { (0..lines.len()).filter(|&i| cart_line(&lines[i].text)).collect() };
    if !cart_lines.is_empty() {
        cart = true;
        scan.words.push(CART_WORDS[0]);
        scan.keep.extend(&cart_lines);
    }
    let npc_shop = has(NPC_SHOP_WORDS, &mut scan);
    let npc_word = npc_shop || all.split(" | ").any(|l| l.split(' ').any(|w| w == "npc"));
    let button = |words: &[&str]| lines.iter().any(|l| ui_line(&l.text) && fold(&l.text).split(' ').any(|w| words.contains(&w)));
    let (buy_btn, sell_btn) = (button(BUY_BUTTONS), button(SELL_BUTTONS));

    // The purchase list beside another player's store ("Buying Items" over the pieces picked,
    // each with the store's price and the number picked, "Fly Wing 250 z" with its "x55"): no
    // rows of the store, which has them already. Its lines are no part of the rows (they stand at
    // the height of the store's rows), where the store's prices are left of it.
    let cart_area = lines
        .iter()
        .find(|l| cart_line(&l.text) || format!(" {} ", fold(&l.text)).contains(" buying items "))
        .map(|t| (t.x - 8.0, t.y - 4.0))
        .filter(|&(x0, _)| lines.iter().any(|l| l.x + l.w < x0 && numbers(&mend_digits(&l.text)).iter().any(is_price)));
    let in_cart = |l: &TextLine| cart_area.is_some_and(|(x0, y0)| l.x >= x0 && l.y + l.h / 2.0 >= y0);
    let listed: Vec<TextLine> = lines.iter().map(|l| if in_cart(l) { TextLine { text: String::new(), ..l.clone() } } else { l.clone() }).collect();
    // Names the client wrapped over two lines, each as one line (see `join_wrapped`).
    let (joined, tails, doubtful) = join_wrapped(&listed, db);
    let window = lines;
    let lines = &joined[..];
    let rows = visual_rows(lines);
    let mut used_as_name: Vec<usize> = Vec::new();
    for (ri, row) in rows.iter().enumerate() {
        let text = mend_digits(&row.iter().map(|&i| lines[i].text.trim()).collect::<Vec<_>>().join("  "));
        let nums = numbers(&text);
        let Some(pi) = nums.iter().position(is_price) else { continue };
        let price = nums[pi].value;
        if !(1..=MAX_PRICE).contains(&price) {
            continue;
        }
        // The row's amount stands before the next price of the row: a window beside the store at
        // the same height (the purchase list with a piece in it, "Fly Wing 250 z x55") has its
        // own prices and counts.
        let next_price = nums[pi + 1..].iter().find(|n| is_price(n)).map_or(text.len(), |n| n.start);
        let own = |n: &Num| n.start < next_price;
        let amount_tok = nums.iter().enumerate().find(|(i, n)| *i != pi && own(n) && (n.amount || n.amount_label) && (1..=MAX_AMOUNT as u64).contains(&n.value));
        // Without a mark, a single other plain number is the amount; not in another player's
        // vending window, which writes no amounts (the count is drawn over the item's icon, and
        // what the OCR makes of it is mostly wrong: "96" for 16, "45" for 152).
        let amount_tok = amount_tok.or_else(|| {
            let plain: Vec<(usize, &Num)> = nums.iter().enumerate().filter(|(i, n)| *i != pi && !is_price(n) && !n.mult).collect();
            match plain.as_slice() {
                [(i, n)] if !cart && own(n) && (1..=MAX_AMOUNT as u64).contains(&n.value) => Some((*i, *n)),
                _ => None,
            }
        });
        let (name_start, name_end) = name_span(&text, &nums);
        let mut name = row_name(&text[name_start..name_end]);
        let mut row_lines = row.clone();
        row_lines.extend(tails.iter().filter(|(h, _)| row.contains(h)).map(|(_, t)| *t));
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
        // A name in doubt (see `join_wrapped`) makes no row.
        if row_lines.iter().any(|i| doubtful.contains(i)) {
            continue;
        }
        let Some((item, cards)) = market_piece_in_row(&name, db) else { continue };
        let amount = amount_tok.map(|(_, n)| n.value as u32);
        scan.keep.extend(row_lines.iter().copied());
        scan.rows.push(StoreRow { item, price, amount, lines: row_lines, affixes: Vec::new(), cards });
    }
    for (i, l) in window.iter().enumerate() {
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
    let top = scan.rows.iter().flat_map(|r| r.lines.iter()).map(|&i| lines[i].y).fold(f32::MAX, f32::min);
    if !scan.own && !scan.npc {
        // The window's title names the merchant ("Merchant Shop - Name"). The store's own title
        // is not in the window, only on the sign above the merchant: anything else up there is
        // the title bar misread ("Merchant op—Lisel_Hexe", "Merc ant") or an icon's count over a
        // row ("7 • 1 f Token"), never the store's title.
        scan.merchant = lines.iter().filter(|l| l.y < top).filter_map(|l| merchant_in_title(&l.text).map(|n| (l.y, n))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1);
    }
    // That title is only another player's vending window's: it tells the window also where an
    // item or enchant window covers its purchase list (19926, 4257_panel.png).
    let titled = lines.iter().any(|l| l.y < top && vending_title(&l.text));

    scan.kind = match (vending, buying) {
        (true, false) => Some(StoreKind::Vending),
        (false, true) => Some(StoreKind::Buying),
        (true, true) => None,
        (false, false) if (cart || titled) && !npc_shop => Some(StoreKind::Vending),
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

// ---------------------------------------------------------------------------------------
// The picked row and the item window

/// The client draws the picked row of a store white on this blue.
const PICKED: [u8; 3] = [115, 156, 239];

fn is_picked(p: [u8; 4]) -> bool {
    (0..3).all(|i| (p[i] as i32 - PICKED[i] as i32).abs() <= 10)
}

/// The band of the picked row in a store window `crop`: rows that are mostly that blue over a
/// row's width, 16 to 40 of them in a block. Rows dense with text inside it (fewer blue pixels)
/// leave gaps of a few rows that do not split it (12152_panel.png: one band of 28 rows, not 17).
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
        while j + 1 < hits.len() && hits[j + 1].0 <= hits[j].0 + 4 {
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

/// The picked row as the OCR gets it, cut out of [`panel_for_ocr`]'s picture (for looking at it).
pub fn picked_for_ocr(crop: &Rgba, band: Rect) -> Rgba {
    panel_for_ocr(crop, Some(band)).crop(band.x as i32, band.y as i32, band.w, band.h)
}

/// The client draws a store's prices in colour by their size, most of them as a glyph with a
/// lighter copy of it one pixel to the right (the glyph is drawn over it). Pairs of the copy's
/// colour and the glyph's, measured on the captures of a market walk:
/// - from 1,000,000 z: black over green; from 100,000,000 z: black over yellow-grey;
/// - 1,000 to 9,999 z: red over yellow; below 1,000 z: blue over cyan.
///
/// 10,000 to 99,999 z (magenta), 100,000 to 999,999 z (blue) and 10,000,000 to 99,999,999 z
/// (red) have no copy.
const PRICE_COPIES: [([u8; 3], [u8; 3]); 4] = [([0, 255, 0], [0, 0, 0]), ([206, 206, 99], [0, 0, 0]), ([255, 255, 0], [255, 0, 0]), ([0, 255, 255], [0, 0, 255])];

fn near(p: [u8; 4], c: [u8; 3]) -> bool {
    (0..3).map(|i| (p[i] as i32 - c[i] as i32).abs()).sum::<i32>() <= 24
}

/// The store window as the OCR gets it, read once for every row:
/// - The light copies under the prices go (see [`PRICE_COPIES`]). The read for dark text
///   (`255 - min(r, g, b)`) takes both glyph and copy for ink, so the strokes come out two pixels
///   wide and run together: Windows OCR then drops the price or garbles it ("1,15),", "3,9ff)",
///   "2,cm z"). A pixel of a copy's colour right of a pixel of its glyph's goes white; the glyph
///   stays, one pixel wide like the prices without a copy, which read fine. Blackening both
///   instead merges the strokes.
/// - The blue of the picked row (`band`, see [`picked_band`]) goes white. The client draws that
///   row's text like any other row's (a black glyph over a light grey shadow), only the ground is
///   blue, which the read for dark text takes for ink. Only the band: the title bar's blue
///   gradient keeps the OCR's letters ("Merchant Shop").
pub fn panel_for_ocr(crop: &Rgba, band: Option<Rect>) -> Rgba {
    let mut img = crop.clone();
    if let Some(b) = band {
        for y in b.y..(b.y + b.h).min(img.h) {
            for x in b.x..(b.x + b.w).min(img.w) {
                let i = ((y * img.w + x) * 4) as usize;
                if (0..3).map(|c| (img.data[i + c] as i32 - PICKED[c] as i32).abs()).sum::<i32>() <= 60 {
                    img.data[i..i + 3].copy_from_slice(&[255, 255, 255]);
                }
            }
        }
    }
    let mut out = img.clone();
    for y in 0..img.h {
        for x in 1..img.w {
            if price_copy(&img, x, y) {
                let i = ((y * img.w + x) * 4) as usize;
                out.data[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
    }
    out
}

/// Whether the pixel at (x, y) is part of a price's copy: its colour, right of its glyph's.
fn price_copy(img: &Rgba, x: u32, y: u32) -> bool {
    x > 0 && {
        let (p, left) = (img.px(x, y), img.px(x - 1, y));
        PRICE_COPIES.iter().any(|&(copy, glyph)| near(p, copy) && near(left, glyph))
    }
}

/// A price of a store window read from its pixels: where its digits and "Z" are, and its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriceCell {
    pub rect: Rect,
    pub value: u64,
}

/// The "Z" after a price, 6 x 9 like the digits (`inventory::GLYPHS`, rows 3..12).
const PRICE_Z: [&str; 9] = ["######", ".....#", "....#.", "...#..", "..#...", "..#...", ".#....", "#.....", "######"];
/// The comma between groups: 2 wide, in rows 7..11 of a digit's 9.
const PRICE_COMMA: [&str; 4] = [".#", ".#", ".#", "#."];

/// Prices drawn in the client's 1 px digit font (the weight line's, `inventory::GLYPHS`), in
/// whatever colour: every price ends in " Z" and is read from there to the left, glyph by glyph,
/// without its copy (see [`PRICE_COPIES`]). A glyph that is no digit or comma (a cursor or a
/// tooltip over it) drops the whole price.
pub fn price_cells(crop: &Rgba) -> Vec<PriceCell> {
    use crate::inventory::GLYPHS;
    let (w, h) = (crop.w as i32, crop.h as i32);
    if w < 24 || h < 12 {
        return Vec::new();
    }
    let mut ink = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            ink[(y * w + x) as usize] = !is_light(crop.px(x as u32, y as u32)) && !price_copy(crop, x as u32, y as u32);
        }
    }
    let at = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && ink[(y * w + x) as usize];
    let fits = |x0: i32, y0: i32, rows: &[&str]| rows.iter().enumerate().all(|(dy, r)| r.bytes().enumerate().all(|(dx, c)| (c == b'#') == at(x0 + dx as i32, y0 + dy as i32)));
    let col = |x: i32, y: i32| (0..11).any(|d| at(x, y + d));
    let mut out = Vec::new();
    for y in 1..h - 10 {
        for x in 1..w - 7 {
            if !at(x, y) || !fits(x, y, &PRICE_Z) {
                continue;
            }
            if (0..9).any(|d| at(x - 1, y + d) || at(x + 6, y + d)) || (0..6).any(|d| at(x + d, y - 1) || at(x + d, y + 9)) {
                continue;
            }
            // The number: right of it a space of 2 to 8 columns, inside it gaps of at most 3.
            let mut cx = x - 1;
            let mut gap = 0;
            while cx >= 0 && !col(cx, y) {
                cx -= 1;
                gap += 1;
            }
            if !(2..=8).contains(&gap) {
                continue;
            }
            let mut text = String::new();
            let mut left = cx;
            let whole = loop {
                let end = cx;
                while cx >= 0 && col(cx, y) {
                    cx -= 1;
                }
                let start = cx + 1;
                let sw = end - start + 1;
                let clear = |rows: std::ops::Range<i32>| !(start..=end).any(|xx| rows.clone().any(|yy| at(xx, y + yy)));
                let ch = if sw == 2 && fits(start, y + 7, &PRICE_COMMA) && clear(0..7) {
                    Some(',')
                } else {
                    GLYPHS
                        .iter()
                        .filter(|(c, _)| c.is_ascii_digit())
                        .find(|(_, rows)| rows[3].len() as i32 == sw && fits(start, y, &rows[3..12]) && clear(9..11) && clear(-1..0))
                        .map(|(c, _)| *c)
                };
                let Some(ch) = ch else { break false };
                text.insert(0, ch);
                left = start;
                let mut g = 0;
                while cx >= 0 && !col(cx, y) {
                    cx -= 1;
                    g += 1;
                }
                if g >= 4 || cx < 0 {
                    break true;
                }
            };
            let value = if whole { number_value(&text, 1).filter(|&(v, grouped)| v > 0 && v <= MAX_PRICE && (grouped || v < 1000)) } else { None };
            if let Some((value, _)) = value {
                out.push(PriceCell { rect: Rect { x: left as u32, y: y as u32, w: (x + 6 - left) as u32, h: 11 }, value });
            }
        }
    }
    out
}

/// A word the OCR made of a price: digits in it, a lone z, or a few of the signs it reads the
/// thin digits as ("1,15),", "I,", "ggg", "3,9ff)").
fn priceish(word: &str) -> bool {
    word.chars().any(|c| c.is_ascii_digit())
        || matches!(word.to_lowercase().as_str(), "z" | "zeny")
        || (word.chars().count() <= 4 && word.chars().all(|c| ",.)(/|Il1fgqoO-—'`~:;zZ".contains(c)))
}

/// The prices read from the pixels ([`price_cells`]) put into the OCR's read of the window. A
/// price the OCR read the same stays as it was. One it missed or garbled ("1,15),", "ag,ggg Z",
/// a lone "z", "1,111,111" not seen at all) comes from the pixels: what the OCR made of that
/// cell goes (the words of a name before it stay), and the price stands at the height of the
/// name left of it, as the OCR read that name: Windows OCR reads some windows a little rotated
/// (its line boxes drift a few pixels from the top of the window to the bottom).
pub fn with_pixel_prices(lines: &mut Vec<TextLine>, cells: &[PriceCell]) {
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    let mut gone = vec![false; lines.len()];
    let mut add = Vec::new();
    for c in cells {
        let (x0, x1, ccy) = (c.rect.x as f32, (c.rect.x + c.rect.w) as f32, c.rect.y as f32 + 5.5);
        let on: Vec<usize> = (0..lines.len()).filter(|&i| !gone[i] && (cy(&lines[i]) - ccy).abs() <= 12.0 && lines[i].x < x1 + 4.0 && lines[i].x + lines[i].w > x0 - 2.0).collect();
        let agrees = on.iter().any(|&i| numbers(&mend_digits(&lines[i].text)).iter().any(|n| n.value == c.value && (n.unit || n.grouped) && !n.amount));
        if agrees {
            continue;
        }
        for &i in &on {
            let l = &mut lines[i];
            if l.x >= x0 - 8.0 {
                gone[i] = true;
                continue;
            }
            // A name with the price misread after it: only words as far right as the price may go.
            let right = ((l.x + l.w - x0) / l.w.max(1.0) * l.text.chars().count() as f32).ceil() as usize + 2;
            let mut words: Vec<&str> = l.text.split_whitespace().collect();
            let mut cut = 0;
            while let Some(w) = words.last() {
                if cut + w.chars().count() > right || !priceish(w) {
                    break;
                }
                cut += w.chars().count() + 1;
                words.pop();
            }
            l.text = words.join(" ");
            l.w = (x0 - 2.0 - l.x).max(1.0);
            gone[i] = l.text.is_empty();
        }
        let name = (0..lines.len())
            .filter(|&i| !gone[i])
            .map(|i| &lines[i])
            .filter(|l| l.x + l.w <= x0 + 2.0 && l.x >= x0 - 260.0 && (cy(l) - ccy).abs() <= 12.0 && l.text.chars().filter(|c| c.is_alphabetic()).count() >= 3 && !ui_line(&l.text))
            .min_by(|a, b| (cy(a) - ccy).abs().total_cmp(&(cy(b) - ccy).abs()));
        let (y, h) = name.map_or((c.rect.y as f32 - 1.0, 12.0), |l| (l.y, l.h));
        add.push(TextLine { text: format!("{} z", with_commas(c.value)), x: x0, y, w: c.rect.w as f32, h });
    }
    let mut i = 0;
    lines.retain(|_| {
        i += 1;
        !gone[i - 1]
    });
    lines.extend(add);
}

fn with_commas(v: u64) -> String {
    zeny(v).replace('.', ",")
}

/// A store window as read by [`read_window`].
#[derive(Clone, Debug, Default)]
pub struct WindowRead {
    /// The OCR's lines with the prices and counts from the pixels and the title read on its own
    /// put in.
    pub lines: Vec<TextLine>,
    /// The picked row's band.
    pub band: Option<Rect>,
    /// The prices read from the pixels.
    pub prices: Vec<PriceCell>,
    /// The picture of the title bar read on its own ([`title_for_ocr`]) and the lines the OCR gave
    /// for it, where the window shows rows of a store that may be another player's.
    pub title: Option<(Rgba, Vec<TextLine>)>,
}

/// Reads a store window through `ocr`: the picture [`panel_for_ocr`] makes of it, with the prices
/// and the stack counts from its pixels put in ([`with_pixel_prices`], [`with_pixel_counts`]).
/// The lines of the window of the piece the character wears (opened to compare, see
/// [`EQUIPPED`]) are left out: that piece is no offer. Where an item window is open, its option
/// boxes are read once more on their own ([`read_option_boxes`]). Where it shows rows of a store
/// that may be another player's, the part above them is read once more as black on white
/// ([`title_for_ocr`]): the gradient of the title bar costs the OCR letters of the merchant's
/// name in the read of the whole window (8 of 53 merchants on the captures of a market walk). A
/// merchant's title read so takes the place of the lines read there before. Not for an NPC's
/// shop or the player's own store, whose titles name nobody, nor for a window without rows (an
/// inventory's "Zeny 31,945,324" is a price to the pixels too): each read costs the tracker time.
pub fn read_window(crop: &Rgba, db: &mut Prices, ocr: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>) -> Option<WindowRead> {
    let band = picked_band(crop);
    let mut pic = panel_for_ocr(crop, band);
    let prices = price_cells(&pic);
    // The stack counts over the icons come from the pixels and leave the OCR's picture.
    let counts: Vec<(PriceCell, u32)> = prices
        .iter()
        .filter_map(|c| {
            let (v, digits) = icon_count_digits(crop, c)?;
            if digits.2.len() >= COUNT_OVER_NAME {
                erase_count(&mut pic, &digits);
            }
            Some((*c, v))
        })
        .collect();
    let mut lines = ocr(&pic)?;
    with_pixel_prices(&mut lines, &prices);
    let equipped = equipped_areas(crop);
    lines.retain(|l| !on_equipped(crop, &equipped, l));
    read_option_boxes(crop, &mut lines, ocr);
    with_pixel_counts(&mut lines, &counts);
    with_unread_tails(&pic, &mut lines, &prices);
    // Above the first price (and the name a wrapped row draws a little higher).
    let priced = |l: &&TextLine| numbers(&mend_digits(&l.text)).iter().any(|n| is_price(n) && n.value > 0);
    let top = prices.iter().map(|c| c.rect.y as f32).chain(lines.iter().filter(priced).map(|l| l.y)).fold(f32::MAX, f32::min) - TITLE_GAP;
    let mut title = None;
    if top > 14.0 && top < crop.h as f32 && others_store(&lines, db) {
        let pic = title_for_ocr(crop, top as u32);
        let read = ocr(&pic).unwrap_or_default();
        with_title(&mut lines, &read);
        title = Some((pic, read));
    }
    Some(WindowRead { lines, band, prices, title })
}

/// Whether the read of a window shows rows of a store that may be another player's: rows of items
/// with a price, no NPC's shop, not the player's own store.
fn others_store(lines: &[TextLine], db: &mut Prices) -> bool {
    let s = parse_store(lines, db);
    !s.rows.is_empty() && !s.own && !s.npc
}

/// How far above the first price the read of the title ends: a wrapped name's first line stands
/// up to 4 px above its price.
const TITLE_GAP: f32 = 6.0;

/// The merchant's title from the read of the title bar on its own (`title`, see [`read_window`])
/// in the place of what the read of the window made of it: the topmost line of `title` that names a
/// merchant goes in, every line of the window's read on it goes.
fn with_title(lines: &mut Vec<TextLine>, title: &[TextLine]) {
    let Some(t) = title.iter().filter(|l| merchant_in_title(&l.text).is_some()).min_by(|a, b| a.y.total_cmp(&b.y)) else { return };
    let cy = t.y + t.h / 2.0;
    lines.retain(|l| !((l.y + l.h / 2.0 - cy).abs() <= t.h.max(l.h) * 0.6 && l.x < t.x + t.w && l.x + l.w > t.x));
    lines.push(t.clone());
}

/// Where the name of the row whose price the pixels show at `price` starts (see [`COUNT_DX`]).
const NAME_DX: i32 = 185;
/// The text of a line put in where a name goes on in a second line the OCR did not read.
pub const UNREAD_TAIL: &str = "…";

/// A name the client wrapped over two lines, whose second line the OCR did not read at all (two
/// letters are often too little for it: "+7 Nordfeld Mant" over "le", "Concentration Poti" over
/// "on"), gets a line [`UNREAD_TAIL`] there, so the name counts as cut short (see
/// `join_wrapped`): the one item whose name starts so. Told by the pixels of the name's column
/// beside the row's price, measured on the 366 rows of the captures of a market walk: a name of
/// one line has its ink 2 to 13 px below the top of the price (13 with a "g"), the first of two
/// lines from 4 px above it, the second down to 18 px below it.
fn with_unread_tails(pic: &Rgba, lines: &mut Vec<TextLine>, prices: &[PriceCell]) {
    for c in prices {
        let (nx, top) = ((c.rect.x + c.rect.w) as i32 - NAME_DX, c.rect.y as i32);
        let ink = |dys: std::ops::RangeInclusive<i32>| {
            dys.flat_map(|dy| (nx + 3..nx + 40).map(move |x| (x, top + dy)))
                .filter(|&(x, y)| x >= 0 && y >= 0 && (x as u32) < pic.w && (y as u32) < pic.h && is_ink(pic.px(x as u32, y as u32)))
                .count()
        };
        if ink(-3..=-1) < 3 || ink(15..=18) < 2 {
            continue;
        }
        let read = lines.iter().any(|l| (top as f32 + 8.0..=top as f32 + 24.0).contains(&(l.y + l.h / 2.0)) && l.x < (nx + 40) as f32 && l.x + l.w > nx as f32);
        if !read {
            lines.push(TextLine { text: UNREAD_TAIL.into(), x: (nx + 3) as f32, y: (top + 9) as f32, w: 8.0, h: 10.0 });
        }
    }
}

/// The stack counts read from the pixels ([`icon_count`]) put into the OCR's read of the window,
/// marked as amounts ("x16"): each right of its row's price, at the height of the line that holds
/// that price (see [`with_pixel_prices`]).
pub fn with_pixel_counts(lines: &mut Vec<TextLine>, counts: &[(PriceCell, u32)]) {
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    for (c, n) in counts {
        let (x1, ccy) = ((c.rect.x + c.rect.w) as f32, c.rect.y as f32 + 5.5);
        let price = lines
            .iter()
            .filter(|l| (cy(l) - ccy).abs() <= 12.0 && l.x < x1 && l.x + l.w > x1 - 12.0)
            .filter(|l| numbers(&mend_digits(&l.text)).iter().any(|v| v.value == c.value && !v.amount))
            .min_by(|a, b| (cy(a) - ccy).abs().total_cmp(&(cy(b) - ccy).abs()));
        let (y, h) = price.map_or((c.rect.y as f32 - 1.0, 12.0), |l| (l.y, l.h));
        let text = format!("x{n}");
        lines.push(TextLine { w: 7.0 * text.len() as f32, text, x: x1 + 4.0, y, h });
    }
}

/// Another player's vending window draws each row's stack count over the lower left of the item's
/// icon, never as text: black digits of the inventory's font (`inventory::GLYPHS`, rows 3..12),
/// one every 7 pixels, a "1" at the right of its 6. Measured on the 905 counts of a market walk
/// against the row's price read from the pixels: their top 8 px below the price's, the first
/// digit's cell 203 px left of the price's right edge, 217 px with four digits; the name, 185 px
/// left of it, is drawn over the right two columns of a third digit.
const COUNT_DY: i32 = 8;
const COUNT_DX: i32 = 203;
const COUNT_DX_LONG: i32 = 217;
/// Dark pixels of the icon in a digit's box beside the digit's own.
const COUNT_EXTRA: u32 = 8;

/// The digit whose glyph (with all its pixels) is in the box at (x0, y0), its first `cols` columns
/// looked at; dark pixels of the icon around it count against it.
fn count_digit(img: &Rgba, x0: i32, y0: i32, cols: usize, max_extra: u32) -> Option<char> {
    use crate::inventory::GLYPHS;
    let ink = |x: i32, y: i32| x >= 0 && y >= 0 && (x as u32) < img.w && (y as u32) < img.h && {
        let p = img.px(x as u32, y as u32);
        p[0].max(p[1]).max(p[2]) < 70
    };
    let mut best: Option<(i32, char)> = None;
    for (ch, rows) in GLYPHS.iter().filter(|(c, _)| c.is_ascii_digit()) {
        let pad = 6 - rows[3].len();
        let (mut n, mut extra, mut missing) = (0i32, 0u32, 0u32);
        for y in 0..9 {
            let row = rows[3 + y].as_bytes();
            for x in 0..cols.min(6) {
                let want = x >= pad && row[x - pad] == b'#';
                match (want, ink(x0 + x as i32, y0 + y as i32)) {
                    (true, true) => n += 1,
                    (true, false) => missing += 1,
                    (false, true) => extra += 1,
                    _ => {}
                }
            }
        }
        if missing == 0 && extra <= max_extra && n >= 5 {
            let score = n - 2 * extra as i32;
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, *ch));
            }
        }
    }
    best.map(|b| b.1)
}

/// The stack count on the icon of the row whose price the pixels show at `price` (see
/// [`COUNT_DX`]); `None` where none is drawn (an NPC's shop, a buying store) or it cannot be read.
pub fn icon_count(img: &Rgba, price: &PriceCell) -> Option<u32> {
    icon_count_digits(img, price).map(|(v, _)| v)
}

/// [`icon_count`] and where its digits are: the box of the first one (each 6 x 9, one every 7
/// pixels), as the digits read.
fn icon_count_digits(img: &Rgba, price: &PriceCell) -> Option<(u32, (i32, i32, String))> {
    let (right, top) = ((price.rect.x + price.rect.w) as i32, price.rect.y as i32 + COUNT_DY);
    for (dx, least) in [(COUNT_DX_LONG, 4), (COUNT_DX, 1)] {
        let x0 = right - dx;
        // Not the middle of a longer count.
        if count_digit(img, x0 - 7, top, 6, COUNT_EXTRA).is_some() {
            continue;
        }
        let mut s = String::new();
        for k in 0..5 {
            let cx = x0 + 7 * k;
            match count_digit(img, cx, top, 6, COUNT_EXTRA) {
                Some(c) => s.push(c),
                None => {
                    // The name over the right two columns of a third digit: its first four.
                    if dx == COUNT_DX && k == 2 {
                        s.extend(count_digit(img, cx, top, 4, 2));
                    }
                    break;
                }
            }
        }
        if s.len() >= least {
            return s.parse::<u32>().ok().filter(|v| (1..=MAX_AMOUNT).contains(v)).map(|v| (v, (x0, top, s)));
        }
    }
    None
}

/// A count of three digits is drawn over the first letter of the row's name (see [`COUNT_DX`]),
/// one of four reaches up to it.
const COUNT_OVER_NAME: usize = 3;

/// Takes a stack count of three or more digits off the picture for the OCR. The last of three is
/// drawn over the first letter of the name ("200Oridecon", "412Lemon", "149Rough Wind"), and the
/// OCR reads it into the name ("Ub&ridecon", "44ernon", "M4$ough Wind"); with that digit's right
/// two columns left, the letter still comes out wrong ("Pridecon", "Blind of Verdure"). Four
/// digits end right before the name and are read into it as well ("7 • 1 f Token" for the
/// "f Token" of a wrapped "Advanced Boulder Dwarf Token"). The digits' own dark pixels go white.
/// Shorter counts stay: they keep off the name, and Windows OCR reads a whole window differently
/// for every pixel changed (28 rows with their "1" taken off lost the window's "Buying Items" and
/// title in one capture), so the picture changes no more than it must.
fn erase_count(pic: &mut Rgba, (x0, top, digits): &(i32, i32, String)) {
    use crate::inventory::GLYPHS;
    for (k, d) in digits.chars().enumerate() {
        let Some((_, rows)) = GLYPHS.iter().find(|(c, _)| *c == d) else { continue };
        let pad = 6 - rows[3].len() as i32;
        for (dy, row) in rows[3..12].iter().enumerate() {
            for (dx, b) in row.bytes().enumerate() {
                let (x, y) = (x0 + 7 * k as i32 + pad + dx as i32, top + dy as i32);
                if b != b'#' || x < 0 || y < 0 || x as u32 >= pic.w || y as u32 >= pic.h {
                    continue;
                }
                let i = ((y as u32 * pic.w + x as u32) * 4) as usize;
                if pic.data[i..i + 3].iter().all(|&v| v < 70) {
                    pic.data[i..i + 3].copy_from_slice(&[255, 255, 255]);
                }
            }
        }
    }
}

/// Rows of another player's vending window get their amount from the icon (see [`icon_count`]):
/// the count over the icon of the row whose price, read from the pixels, is the row's.
pub fn fill_icon_counts(img: &Rgba, lines: &[TextLine], prices: &[PriceCell], scan: &mut StoreScan) {
    for r in scan.rows.iter_mut().filter(|r| r.amount.is_none()) {
        let ys: Vec<f32> = r.lines.iter().map(|&i| lines[i].y + lines[i].h / 2.0).collect();
        let price = prices
            .iter()
            .filter(|c| c.value == r.price)
            .map(|c| (ys.iter().map(|y| (y - (c.rect.y as f32 + 5.5)).abs()).fold(f32::MAX, f32::min), c))
            .filter(|(d, _)| *d <= 12.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, c)| c);
        if let Some(c) = price {
            r.amount = icon_count(img, c);
        }
    }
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
    /// A forged or brewed piece (see `market::Crafted`): who made it, its star crumbs ("Very
    /// Strong") and its element ("Fire"), for its options text ("Geschmiedet von <Maker>").
    /// Such a window's options go with no store row: the rows hold plain pieces only.
    pub maker: Option<String>,
    pub stars: Option<String>,
    pub element: Option<String>,
}

/// Lines of the description that only item windows have.
const INFO_WORDS: &[&str] = &["type", "weight", "required level", "equippable by", "weapon level", "armor level", "slot", "gewicht", "typ"];

/// An item window's "Type" line: "Type : Bow", or "Type :" with its value read as a line of its
/// own (2749_panel.txt: "Type :" and "Helm"). The Shop Search's column head "Type" has no colon.
fn type_line(text: &str) -> bool {
    let f = fold(text);
    f.starts_with("type ") || f.starts_with("typ ") || (matches!(f.as_str(), "type" | "typ") && text.contains(':'))
}

/// The value of a "Type" line, folded ("bow", "card"): after its colon, or the line right of a
/// "Type :" read apart, on its row.
fn type_value(lines: &[TextLine], t: &TextLine) -> String {
    let f = fold(&t.text);
    let v = f.strip_prefix("type").or_else(|| f.strip_prefix("typ")).unwrap_or("").trim();
    if !v.is_empty() {
        return v.to_string();
    }
    let cy = t.y + t.h / 2.0;
    lines
        .iter()
        .filter(|l| l.x > t.x + t.w - 2.0 && l.x < t.x + t.w + 60.0 && (l.y + l.h / 2.0 - cy).abs() <= 6.0)
        .min_by(|a, b| a.x.total_cmp(&b.x))
        .map(|l| fold(&l.text))
        .unwrap_or_default()
}

/// The "Type" lines of item windows in a read, the rightmost first. A card's description
/// ("Type : Card", 39662_panel.png) is no item window: a card has no options of its own.
fn item_types(lines: &[TextLine]) -> Vec<&TextLine> {
    let mut types: Vec<&TextLine> = lines.iter().filter(|l| type_line(&l.text) && !matches!(type_value(lines, l).as_str(), "card" | "karte")).collect();
    types.sort_by(|a, b| b.x.total_cmp(&a.x));
    types
}

/// How far left of the item's name the boxes of its options start (about 80 px).
const AFFIX_LEFT: std::ops::Range<f32> = 30.0..110.0;
/// The client draws an item window's title 4 px left of its description (the "Type" line): a
/// line that far left of it above it may be the title, the description's own lines are not.
const TITLE_DX: std::ops::RangeInclusive<f32> = -12.0..=-1.0;
/// A title this wide may have been cut short by the window ("+9 Double Kingbird Gakkung B...")
/// with its dots lost by the OCR: whole titles of the captures are up to 150 px wide, the cut
/// ones 155 px and more ("[Costume] Monochrome Cap" of "[Costume] Monochrome Cap (...").
const TITLE_CUT_W: f32 = 140.0;

/// The piece an item window's title names: an item of the game (with refine and cards), a
/// forged or brewed one ("Lisel_HexesGladius"), or an item read one letter off. A title as wide
/// as a cut one is only the item whose name starts so when no other one does.
fn title_piece(l: &TextLine, db: &mut Prices) -> Option<(String, Vec<String>, Option<crate::market::Crafted>)> {
    let n = clean_name(&l.text);
    let wide = l.w >= TITLE_CUT_W;
    // A tag in brackets in front ("[Costume] Nordfeld Platinum Helm", 28995_panel.png) is part of
    // the name (`market_piece` takes brackets for slots and would make it the plain helm): the
    // item named so exactly, or, as wide as a cut title, the one whose name starts so.
    if n.starts_with('[') {
        let item = if wide { db.game_item_starting(&n) } else { db.exact_game_item(&n) };
        return item.map(|i| (i, Vec::new(), None));
    }
    let plain = if wide {
        market_piece(&format!("{n}..."), db).or_else(|| {
            market_piece(&n, db).filter(|(item, _)| {
                let base = split_refine(item).1;
                db.game_item_starting(base).is_some_and(|x| fold(&x) == fold(base))
            })
        })
    } else {
        market_piece(&n, db)
    };
    if let Some((item, cards)) = plain {
        return Some((item, cards, None));
    }
    if let Some(c) = crate::market::crafted_piece(&n, db) {
        return Some((c.item.clone(), Vec::new(), Some(c)));
    }
    if wide {
        return None;
    }
    crate::market::item_one_slip(&n, db).map(|item| (item, Vec::new(), None))
}

/// An item window (opened on a row of a store): the item's name at the top, right of its
/// picture, the description below it ("Type : Bow", "Weight : 110"), and under the window the
/// boxes with the piece's random options ("MATK +23", "Variable Casting Time -10%"), which stand
/// further left than the text. The panel read may hold other windows (the inventory, the store,
/// the window of the piece the character wears, opened left of it to compare): the window is the
/// rightmost one with a "Type" line, its name the topmost item in its title's column, the options
/// those of the boxes left of that column (see [`piece_options`]).
pub fn parse_item_info(lines: &[TextLine], db: &mut Prices) -> Option<ItemInfo> {
    let marked = lines.iter().filter(|l| {
        let f = fold(&l.text);
        type_line(&l.text) || INFO_WORDS.iter().any(|w| f.starts_with(&format!("{} ", w)) || (f == *w && !matches!(*w, "type" | "typ")))
    });
    if marked.count() == 0 {
        return None;
    }
    // Only the rightmost window: a title it does not show is no reason to take the one beside it
    // (the comparison's, the character's own piece).
    let t = *item_types(lines).first()?;
    let (name, (item, cards, crafted)) = lines
        .iter()
        .filter(|l| l.y < t.y && l.y > t.y - 420.0 && TITLE_DX.contains(&(l.x - t.x)))
        .filter_map(|l| title_piece(l, db).map(|p| (l, p)))
        .min_by(|a, b| a.0.y.total_cmp(&b.0.y))
        .or_else(|| piece_by_description(lines, t, db).map(|(l, item, cards)| (l, (item, cards, None))))?;
    let affixes = piece_options(lines, name);
    let (maker, stars, element) = crafted.map_or((None, None, None), |c| (Some(c.maker), c.stars, c.element));
    Some(ItemInfo { item, cards, affixes: affixes.into_iter().take(10).collect(), maker, stars, element })
}

/// The description lines of the item window whose "Type" line is `t` and whose title is `title`:
/// the lines starting in the column of its text (where the "Type" line starts; the title stands 4
/// px left of it), from the first one under the title down as long as one follows within four
/// rows (an empty line and a rule between the text and the data), each with what stands right of
/// it on its row ("Required Level :" and its grey "12"), top down.
fn description_lines(lines: &[TextLine], t: &TextLine, title: &TextLine) -> Vec<String> {
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    let in_column = |l: &TextLine| (-1.5..=2.5).contains(&(l.x - t.x));
    let mut col: Vec<&TextLine> = lines.iter().filter(|l| in_column(l) && l.y > title.y + 5.0).collect();
    col.sort_by(|a, b| a.y.total_cmp(&b.y));
    if !col.first().is_some_and(|f| (15.0..=32.0).contains(&(f.y - title.y))) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut last = col[0].y;
    for l in col {
        if l.y - last > 80.0 {
            break;
        }
        last = l.y;
        let mut row: Vec<&TextLine> = lines.iter().filter(|o| !in_column(o) && o.x >= l.x + l.w - 2.0 && o.x < t.x + 200.0 && (cy(o) - cy(l)).abs() <= 5.0).collect();
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
        out.push(std::iter::once(l).chain(row).map(|o| o.text.as_str()).collect::<Vec<_>>().join(" "));
    }
    out
}

/// The title of the item window whose "Type" line is `t` that [`piece_by_description`] goes by:
/// as wide as a cut one, in its column above the "Type" line, the description starting right
/// under it.
fn cut_title<'a>(lines: &'a [TextLine], t: &TextLine) -> Option<&'a TextLine> {
    lines
        .iter()
        .filter(|l| l.y < t.y && l.y > t.y - 420.0 && TITLE_DX.contains(&(l.x - t.x)) && l.w >= TITLE_CUT_W)
        .filter(|l| lines.iter().any(|d| (-1.5..=2.5).contains(&(d.x - t.x)) && (15.0..=32.0).contains(&(d.y - l.y))))
        .min_by(|a, b| a.y.total_cmp(&b.y))
}

/// The piece of an item window whose title names no item by itself (see [`title_piece`]), by the
/// description under it (`itemdesc::Descriptions::identify`, the client's texts): a title the
/// window cut short after the cards ("+7 Double Bloody Fatal Boulde...": two Hydra Cards, a
/// Boulder Dwarf Captain Card and an item the title does not show, 18236_panel.png, see
/// `cards::split_cut`), or the start of several items ("[Costume] Nordfeld Platinum ...", the
/// costume and its bound twin, 28995_panel.png). Only titles as wide as cut ones, only the item
/// the description names alone, never an item the start of the title does not fit. Returns the
/// title's line, the market name ("+7 Stiletto") and the cards of the title.
fn piece_by_description<'a>(lines: &'a [TextLine], t: &TextLine, db: &mut Prices) -> Option<(&'a TextLine, String, Vec<String>)> {
    let title = cut_title(lines, t)?;
    let n = clean_name(&title.text);
    let (refine, rest) = split_refine(&n);
    let (refine, base) = if rest.starts_with('[') { (refine, rest.to_string()) } else { crate::market::refine_and_base(&n) };
    if refine.is_some_and(|r| r > 20) || base.chars().filter(|c| c.is_alphabetic()).count() < 4 {
        return None;
    }
    let shown = description_lines(lines, t, title);
    // Never waited for (this runs on the engine's thread): the client is read in the background
    // from the first scan on (`ShopWatch::scan`), a fraction of a second; a window read before
    // that stays unnamed and is read again.
    let d = crate::itemdesc::all_descriptions(std::time::Duration::ZERO)?;
    // A tag in brackets in front ("[Costume]") is part of the name; otherwise the cards in front
    // and behind, and the end the start of a card word only where no item's name starts so. A
    // name that may end inside a card word two ways is no piece for sure.
    let (cards, start) = if base.starts_with('[') {
        (Vec::new(), base)
    } else {
        let cut = crate::cards::split_cut_title(&base)?;
        match crate::cards::split(&base) {
            (cards, rest) if d.any_starting(&rest) => (cards, rest),
            _ => cut,
        }
    };
    if !start.is_empty() && !d.any_starting(&start) {
        return None;
    }
    let shown: Vec<&str> = shown.iter().map(String::as_str).collect();
    let item = d.identify(&shown, &start, cards.len())?;
    // The market's name of it, which must be no other item's ("★ Stiletto" is "Stiletto" to the
    // market, which keeps letters and digits only): signs beyond ASCII ("★") must stay the same.
    let signs = |s: &str| s.chars().filter(|c| c.is_alphanumeric() || !c.is_ascii()).flat_map(char::to_lowercase).collect::<String>();
    let name = db.exact_game_item(&item.name).filter(|n| signs(n) == signs(&item.name))?;
    let item = match refine {
        Some(r) if r > 0 => format!("+{r} {name}"),
        _ => name,
    };
    Some((title, item, cards))
}

/// The options of the piece whose item window has the title `name`: the lines that start in the
/// column of its boxes ([`AFFIX_LEFT`] left of the title) with the rest of their row, each box's
/// rows joined (see [`join_option`]): boxes stand 29 px apart, the rows of a box 15 px.
fn piece_options(lines: &[TextLine], name: &TextLine) -> Vec<String> {
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    let mut starts: Vec<&TextLine> = lines.iter().filter(|l| l.y > name.y + 80.0 && l.y < name.y + 700.0 && AFFIX_LEFT.contains(&(name.x - l.x))).collect();
    // The leftmost of a row first: the row is it and what stands right of it.
    starts.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut rows: Vec<Vec<&TextLine>> = Vec::new();
    for s in &starts {
        if rows.iter().any(|r| r.iter().any(|l| std::ptr::eq(*l, *s))) {
            continue;
        }
        // The rest of its row, up to the box's right end (the window is 273 px wide).
        let mut row: Vec<&TextLine> = lines.iter().filter(|l| (cy(l) - cy(s)).abs() <= 5.0 && l.x >= s.x && l.x < s.x + 250.0).collect();
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
        rows.push(row);
    }
    rows.sort_by(|a, b| cy(a[0]).total_cmp(&cy(b[0])));
    // The boxes: rows 15 px apart go together. (top, one row of text only, the option)
    let mut boxes: Vec<(f32, bool, Option<String>)> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let mut j = i + 1;
        while j < rows.len() && cy(rows[j][0]) - cy(rows[j - 1][0]) <= 20.0 {
            j += 1;
        }
        // A line as tall as two rows is a box's whole text (see `read_option_boxes`).
        let single = j - i == 1 && rows[i].iter().all(|l| l.h < 20.0);
        boxes.push((rows[i][0].y, single, join_option(&rows[i..j])));
        i = j;
    }
    let mut out = Vec::new();
    for (k, (y, single, o)) in boxes.iter().enumerate() {
        // One row read, but the next option 44 px further down, not 29: this box has two rows
        // and the second was lost ("Magical Damage Taken from Earth Enemies -1" of "-10%", 4622).
        let lost_row = *single && boxes.get(k + 1).is_some_and(|next| next.2.is_some() && (38.0..=50.0).contains(&(next.0 - y)));
        if let Some(o) = o.as_ref().filter(|o| !lost_row && !out.contains(*o)) {
            out.push(o.clone());
        }
    }
    out
}

/// The text of one option box from its rows of OCR lines (each row left to right): `None` when
/// it is no option for sure. The pieces of a row the OCR split at a gap go together with a
/// space. A long option wraps where the box ends, also inside its value: "Physical Damage Taken
/// from Neutral Enemies" and "-8%" (19143_panel.png), "Magical Damage Taken from Earth Enemies
/// -1" and "0%" (4622_panel.png); a word broken over two rows cannot be told from two words and
/// makes none. The OCR reads "%" as "0/0" ("MSP +50/0" is MSP +5%). What is left must have the
/// shape of an option ("MHP +307", "ASPD +14% (After Attack Delay Reduction)") or be an
/// enchantment's name ([`enchant`]), and an option in percent must show its "%" (see
/// [`PERCENT_ONLY`]).
fn join_option(rows: &[Vec<&TextLine>]) -> Option<String> {
    option_text(rows).filter(|t| t.contains('%') || !PERCENT_ONLY.iter().any(|w| t.contains(w)))
}

/// Words of the random options that are always in percent: the damage to and taken from a race
/// or an element ("Damage Taken from Demon Monsters -3%", "Physical Damage to Angel Monsters
/// +5%"), "HP Recovery Rate", "SP Recovery Rate" and "Item Healing Received" (every such option
/// of the captures has its "%"). Without it the read lost it ("-7" of "-7%" wrapped to a row of
/// its own, 14248_panel.png), and the number alone is no such option.
const PERCENT_ONLY: &[&str] = &["Damage", "Recovery Rate", "Healing Received"];

/// [`join_option`] before the check of the "%": what a read of a box says, to be compared with
/// another read of it ([`read_option_boxes`]).
fn option_text(rows: &[Vec<&TextLine>]) -> Option<String> {
    let mut text = String::new();
    for row in rows {
        let line = row_text(row);
        if line.is_empty() {
            continue;
        }
        if text.is_empty() {
            text = line;
            continue;
        }
        let (a, b) = (text.chars().last()?, line.chars().next()?);
        if (b.is_ascii_digit() || b == '%') && (a.is_ascii_digit() || matches!(a, '+' | '-')) {
            text.push_str(&line);
        } else if matches!(b, '+' | '-' | '(') && (a.is_alphanumeric() || matches!(a, '%' | ')')) {
            text.push(' ');
            text.push_str(&line);
        } else {
            return None;
        }
    }
    static PERCENT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    // "0/0", also "0/o" ("+80/o" in the read of a two-row box as one row, 18236_panel.png).
    let percent = PERCENT.get_or_init(|| regex::Regex::new(r"([+-][0-9]+)0/[0o]\b").unwrap());
    let text = percent.replace_all(&text, "${1}%").into_owned();
    // A sentence of a description ("ATK +2.") is no option.
    if text.chars().count() > 60 || text.chars().any(char::is_control) || text.ends_with(['.', ',', ':']) {
        return None;
    }
    static SHAPE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let shape = SHAPE.get_or_init(|| regex::Regex::new(r"^[A-Za-z][A-Za-z'./ -]*[A-Za-z)] [+-][0-9]{1,5}%?(?: \([A-Za-z][A-Za-z ]*\))?$").unwrap());
    if shape.is_match(&text) {
        Some(text)
    } else {
        enchant(&text).map(String::from)
    }
}

/// The text of a row of OCR lines (left to right): the pieces the OCR split at a gap go together
/// with a space.
fn row_text(row: &[&TextLine]) -> String {
    let mut line = String::new();
    let mut end: Option<f32> = None;
    for l in row {
        let t = l.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.is_empty() {
            continue;
        }
        if end.is_some_and(|e| l.x - e >= 2.0) {
            line.push(' ');
        }
        line.push_str(&t);
        end = Some(l.x + l.w);
    }
    line.replace(['−', '–', '—'], "-")
}

/// The enchantments of the game client (`assets/roz_enchants.txt`, from `tools/enchants.py`).
const ENCHANTS: &str = include_str!("../assets/roz_enchants.txt");

/// The enchantment a line names, in the game's spelling: the same letters, digits and signs
/// ("DEF : 15" of a description is no "DEF +15"), or one OCR slip in a long name.
pub fn enchant(text: &str) -> Option<&'static str> {
    static LIST: std::sync::OnceLock<Vec<(String, String, &'static str)>> = std::sync::OnceLock::new();
    let signs = |s: &str| s.chars().filter(|c| matches!(c, '+' | '-' | '%' | ':')).collect::<String>();
    let list = LIST.get_or_init(|| ENCHANTS.lines().map(str::trim).filter(|l| !l.starts_with('#') && !l.is_empty()).map(|l| (fold(l), signs(l), l)).collect());
    let (f, s) = (fold(text), signs(text));
    if f.len() < 4 {
        return None;
    }
    if let Some((_, _, e)) = list.iter().find(|(k, ks, _)| *k == f && *ks == s) {
        return Some(e);
    }
    // Only named ones: "STR +3" and the like differ in one digit from their neighbours.
    list.iter()
        .filter(|(k, ks, _)| *ks == s && k.len() >= 10 && k.chars().filter(|c| c.is_alphabetic()).count() >= 8)
        .map(|(k, _, e)| (strsim::levenshtein(k, &f), *e))
        .filter(|(d, _)| *d <= 1)
        .min_by_key(|(d, _)| *d)
        .map(|(_, e)| e)
}

/// An enchantment's description window, opened from a slot of an item window: its name at the
/// top right of its picture ("Merchant's Essence Lv.1"), its description below it as an item
/// window has them (the first line 23 px under the name, 4 px further right, the next ones 19 px
/// apart), but no "Type" line (10001 and 4257_panel.png). Returns the enchantment as the game
/// spells it. A line of another window that is an enchantment's name too ("Critical" of the
/// status window, "Status Point" 13 px under it) has no such description under it.
pub fn parse_enchant_window(lines: &[TextLine]) -> Option<&'static str> {
    lines.iter().find_map(|t| {
        let e = enchant(&t.text)?;
        let mut col: Vec<&TextLine> = lines.iter().filter(|l| l.y > t.y + 5.0 && l.y < t.y + 320.0 && (2.0..=6.0).contains(&(l.x - t.x))).collect();
        col.sort_by(|a, b| a.y.total_cmp(&b.y));
        let opens = col.first().is_some_and(|f| (19.0..=27.0).contains(&(f.y - t.y)));
        let goes_on = col.get(1).is_some_and(|s| (14.0..=24.0).contains(&(s.y - col[0].y)));
        (opens && goes_on && !col.iter().any(|l| type_line(&l.text))).then_some(e)
    })
}

/// Whether a row of the store is the piece an item window shows: the same item with the same
/// refine. The store's list shows a piece's refine as the window's title does ("+7 Nordfeld
/// Mantle", 18955_panel.png), so a row without one is a piece of +0, and the window of a +7 one
/// is another piece, whose row was not read.
fn same_piece(row: &str, info: &str) -> bool {
    let ((r1, b1), (r2, b2)) = (split_refine(row), split_refine(info));
    fold(b1) == fold(b2) && r1.unwrap_or(0) == r2.unwrap_or(0)
}

/// The row of the store the item window shows: the picked one when it is that piece, else the
/// only row of that piece.
fn tied_row(s: &Session, info: &ItemInfo) -> Option<StoreRow> {
    s.picked.clone().filter(|r| same_piece(&r.item, &info.item)).or_else(|| {
        let same: Vec<&StoreRow> = s.rows.iter().filter(|r| same_piece(&r.item, &info.item)).collect();
        (same.len() == 1).then(|| same[0].clone())
    })
}

/// The store row the item window of a piece shows, as it goes out with the window: the
/// window's options, and the cards of the title where the store's list cut the name. The row
/// keeps its name: the server knows it by that (see [`same_piece`]).
fn with_window(mut row: StoreRow, info: &ItemInfo) -> StoreRow {
    row.affixes = info.affixes.clone();
    if row.cards.is_empty() {
        row.cards = info.cards.clone();
    }
    row
}

// ---------------------------------------------------------------------------------------
// The window of the equipped piece and the option boxes, from the pixels

/// The client draws the window of the piece the character wears (opened left of an item window
/// to compare, "Equipped" written in its title bar) and its option boxes on this light blue; the
/// item window of the piece on offer is white (28859, 36695 and 39865_panel.png). The Shop Search
/// draws its highlighted row in the same blue (3816 and 3885_panel.png): only the blue of such a
/// window counts ([`equipped_areas`]).
const EQUIPPED: [u8; 3] = [198, 222, 247];

fn equipped_blue(p: [u8; 4]) -> bool {
    (0..3).all(|i| (p[i] as i32 - EQUIPPED[i] as i32).abs() <= 6)
}

/// A patch of that blue this wide and high is the body of an equipped piece's window (273 px
/// wide, the description a few hundred px high); the Shop Search's highlighted row is 25 px
/// high, an option box at most 36 px.
const EQUIPPED_MIN: (usize, usize) = (150, 100);

/// The windows of pieces the character wears in a picture: each a patch of [`EQUIPPED`] blue of
/// at least [`EQUIPPED_MIN`], all its pixels joined side by side (the text and the picture are
/// holes in it), down to the end of the option boxes stacked under it (rows that are that blue
/// over nine tenths of the window's width, at most 15 px apart). In the captures exactly the 17
/// windows of equipped pieces are such patches.
fn equipped_areas(crop: &Rgba) -> Vec<Rect> {
    let (w, h) = (crop.w as usize, crop.h as usize);
    let blue: Vec<bool> = crop.data.chunks_exact(4).map(|p| equipped_blue([p[0], p[1], p[2], p[3]])).collect();
    let mut seen = vec![false; w * h];
    let mut stack: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for start in 0..w * h {
        if !blue[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            let next = [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)];
            for j in next.into_iter().flatten() {
                if blue[j] && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        let width = x1 + 1 - x0;
        if width < EQUIPPED_MIN.0 || y1 + 1 - y0 < EQUIPPED_MIN.1 {
            continue;
        }
        let covered = |y: usize| (x0..=x1).filter(|&x| blue[y * w + x]).count() * 10 >= width * 9;
        let mut bottom = y1;
        let mut y = y1 + 1;
        while y < h && y - bottom <= 15 {
            if covered(y) {
                bottom = y;
            }
            y += 1;
        }
        out.push(Rect { x: x0 as u32, y: y0 as u32, w: width as u32, h: (bottom + 1 - y0) as u32 });
    }
    out
}

/// Whether an OCR line stands on the blue of an equipped piece's window: in one of its
/// `areas` ([`equipped_areas`]), and a good part of its box (what is no text) is that blue.
fn on_equipped(crop: &Rgba, areas: &[Rect], l: &TextLine) -> bool {
    let (cx, cy) = (l.x + l.w / 2.0, l.y + l.h / 2.0);
    if !areas.iter().any(|a| cx >= a.x as f32 && cx < (a.x + a.w) as f32 && cy >= a.y as f32 && cy < (a.y + a.h) as f32) {
        return false;
    }
    let (x0, y0) = (l.x.max(0.0) as u32, l.y.max(0.0) as u32);
    let (x1, y1) = (((l.x + l.w).max(0.0) as u32).min(crop.w), ((l.y + l.h).max(0.0) as u32).min(crop.h));
    let (mut blue, mut n) = (0u32, 0u32);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = crop.px(x, y);
            n += 1;
            blue += equipped_blue(p) as u32;
        }
    }
    n > 0 && blue * 10 >= n * 3
}

/// The light grey frame of an item window and of the boxes under it (options, slots).
const BOX_BORDER: [u8; 3] = [198, 198, 198];
/// An item window is 273 px wide; its boxes' top and bottom borders run over 267 px of it.
const BOX_MIN_W: u32 = 200;
/// The inside of an option box starts this far left of the item window's description.
const BOX_DX: f32 = 90.0;

/// Boxes of that frame a few text rows high (option boxes: one row 21 px inside, two rows 36 px;
/// the slots' box), from their top and bottom border rows; the inside, without the frame.
fn small_boxes(crop: &Rgba) -> Vec<Rect> {
    let grey = |x: u32, y: u32| {
        let p = crop.px(x, y);
        (0..3).map(|i| (p[i] as i32 - BOX_BORDER[i] as i32).abs()).sum::<i32>() <= 30
    };
    let mut borders: Vec<(u32, u32, u32)> = Vec::new();
    for y in 0..crop.h {
        let mut x = 0;
        while x < crop.w {
            if !grey(x, y) {
                x += 1;
                continue;
            }
            let s = x;
            while x < crop.w && grey(x, y) {
                x += 1;
            }
            if x - s >= BOX_MIN_W {
                borders.push((y, s, x - 1));
            }
        }
    }
    let mut out = Vec::new();
    for (i, &(y, x0, x1)) in borders.iter().enumerate() {
        // Closed by the next border row with the same ends (the corners are rounded: the side
        // borders stand 2 px further out).
        if let Some(&(y2, _, _)) = borders[i + 1..].iter().find(|b| b.1.abs_diff(x0) <= 2 && b.2.abs_diff(x1) <= 2) {
            let h = y2 - y - 1;
            if (14..=60).contains(&h) {
                let bx = x0.saturating_sub(2);
                out.push(Rect { x: bx, y: y + 1, w: (x1 + 2).min(crop.w - 1) - bx + 1, h });
            }
        }
    }
    out
}

/// The OCR misses an option box now and then (19143_panel.png: "MHP +307" next to the status
/// window) or garbles one: the boxes of the item window on offer (the rightmost, see
/// [`parse_item_info`]) are read once more, on their own (everything around them white), and
/// each box's text is what the reads agree on: both the same, or one an option for sure and the
/// other nothing; a box whose reads differ, or that shows more rows than were read (an option
/// wrapped over two rows, its second row lost), gives none. The box's lines of the first read
/// make way for one line with that text.
fn read_option_boxes(crop: &Rgba, lines: &mut Vec<TextLine>, ocr: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>) {
    let Some(t) = item_types(lines).first().map(|t| (*t).clone()) else { return };
    let mut boxes: Vec<Rect> = small_boxes(crop).into_iter().filter(|b| b.y as f32 > t.y && b.y as f32 <= t.y + 400.0 && (t.x - b.x as f32 - BOX_DX).abs() <= 10.0).collect();
    boxes.sort_by_key(|b| b.y);
    // The boxes one under the other from the first: 9 px between them.
    let mut stack: Vec<Rect> = Vec::new();
    for b in boxes {
        if stack.last().is_none_or(|p| b.y <= p.y + p.h + 14 && b.y > p.y + p.h) {
            stack.push(b);
        } else {
            break;
        }
    }
    if stack.is_empty() {
        return;
    }
    const MARGIN: (u32, u32) = BOX_MARGIN;
    let x0 = stack.iter().map(|b| b.x).min().unwrap_or(0);
    let x1 = stack.iter().map(|b| b.x + b.w).max().unwrap_or(0);
    let (y0, y1) = (stack[0].y, stack[stack.len() - 1].y + stack[stack.len() - 1].h);
    let mut pic = Rgba::new(x1 - x0 + 2 * MARGIN.0, y1 - y0 + 2 * MARGIN.1);
    pic.data.fill(255);
    for b in &stack {
        for y in b.y..b.y + b.h {
            for x in b.x..b.x + b.w {
                let (i, j) = ((((y - y0 + MARGIN.1) * pic.w + x - x0 + MARGIN.0) * 4) as usize, ((y * crop.w + x) * 4) as usize);
                pic.data[i..i + 4].copy_from_slice(&crop.data[j..j + 4]);
            }
        }
    }
    let shift = |l: TextLine| TextLine { x: l.x + x0 as f32 - MARGIN.0 as f32, y: l.y + y0 as f32 - MARGIN.1 as f32, ..l };
    let again: Vec<TextLine> = ocr(&pic).unwrap_or_default().into_iter().map(shift).collect();
    let inside = |l: &TextLine, b: &Rect| {
        let (cx, cy) = (l.x + l.w / 2.0, l.y + l.h / 2.0);
        cx >= b.x as f32 && cx <= (b.x + b.w) as f32 && cy >= b.y as f32 && cy <= (b.y + b.h) as f32
    };
    let mut decided = Vec::new();
    for b in &stack {
        let rows_in = |read: &[TextLine]| -> Vec<Vec<TextLine>> {
            let mut pieces: Vec<&TextLine> = read.iter().filter(|l| inside(l, b) && !l.text.trim().is_empty()).collect();
            pieces.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)));
            let mut rows: Vec<Vec<TextLine>> = Vec::new();
            for p in pieces {
                match rows.last_mut().filter(|r| ((r[0].y + r[0].h / 2.0) - (p.y + p.h / 2.0)).abs() <= 5.0) {
                    Some(r) => r.push(p.clone()),
                    None => rows.push(vec![p.clone()]),
                }
            }
            for r in &mut rows {
                r.sort_by(|a, b| a.x.total_cmp(&b.x));
            }
            rows
        };
        // One row 21 px inside, two rows 36 px.
        let expected = ((b.h + 8) / 15) as usize;
        // (A read that lost the "%" of an option in percent still differs from one that has it:
        // `join_option` drops what is decided without it.)
        let text = |rows: &[Vec<TextLine>]| -> Option<String> {
            let refs: Vec<Vec<&TextLine>> = rows.iter().map(|r| r.iter().collect()).collect();
            (!rows.is_empty() && rows.len() == expected).then(|| option_text(&refs)).flatten()
        };
        let (first, second) = (rows_in(lines), rows_in(&again));
        let mut pick = match (text(&first), text(&second)) {
            (Some(a), Some(b)) => (a == b).then_some(a),
            (a, b) => a.or(b),
        };
        // Two rows, the second lost by both reads (a lone "0%" or "%" is hard for the OCR): read
        // once more as one row, the second row's text drawn right after the first's ("-1" and
        // "0%" as "-10%", 4622_panel.png). What it reads must start with the first row as read.
        let one_row = |rows: &[Vec<TextLine>]| (rows.len() == 1).then(|| row_text(&rows[0].iter().collect::<Vec<_>>()));
        let head = match (one_row(&first), one_row(&second), first.is_empty(), second.is_empty()) {
            (Some(a), Some(b), _, _) => (a == b).then_some(a),
            (Some(a), None, _, true) | (None, Some(a), true, _) => Some(a),
            _ => None,
        };
        if let (None, 2, Some(head)) = (&pick, expected, head) {
            let whole = box_as_one_row(crop, b).and_then(|p| ocr(&p)).map(|mut ls| {
                ls.sort_by(|a, b| a.x.total_cmp(&b.x));
                ls.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" ")
            });
            // The head's signs one by one, spaces aside; the rest is the second row.
            let rest = whole.and_then(|w| {
                let mut chars = w.chars().filter(|c| !c.is_whitespace());
                head.chars().filter(|c| !c.is_whitespace()).all(|c| chars.next() == Some(c)).then(|| chars.collect::<String>())
            });
            if let Some(rest) = rest.filter(|r| !r.is_empty()) {
                let row = |t: &str| TextLine { text: t.to_string(), x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
                let (a, z) = (row(&head), row(&rest));
                pick = join_option(&[vec![&a], vec![&z]]);
            }
        }
        if let Some(o) = pick {
            // Over the box's rows of text (two rows: 28 px high).
            decided.push(TextLine { w: 7.0 * o.chars().count() as f32, text: o, x: b.x as f32 + 8.0, y: b.y as f32 + 4.0, h: b.h as f32 - 8.0 });
        }
    }
    lines.retain(|l| !stack.iter().any(|b| inside(l, b)));
    lines.extend(decided);
}

/// White around the pictures of option boxes for the OCR: where the boxes' frames stand, and a
/// margin (the OCR loses a box's text close to the picture's edge).
const BOX_MARGIN: (u32, u32) = (15, 14);

/// A two-row option box (`b`, its inside) as one row for the OCR: the ink of its second row
/// (16 px under the first) drawn right after that of its first, on white.
fn box_as_one_row(crop: &Rgba, b: &Rect) -> Option<Rgba> {
    let dark = |x: u32, y: u32| {
        let p = crop.px(x, y);
        p[0].max(p[1]).max(p[2]) < 120
    };
    let band = |top: u32| -> Option<(u32, u32)> {
        let cols: Vec<u32> = (b.x..b.x + b.w).filter(|&x| (top..top + 16).any(|y| y < b.y + b.h && dark(x, y))).collect();
        Some((*cols.first()?, *cols.last()?))
    };
    let (_, e1) = band(b.y + 1)?;
    let (s2, e2) = band(b.y + 16)?;
    let (w1, w2) = (e1 + 1 - b.x, e2 + 1 - s2);
    let (mx, my) = BOX_MARGIN;
    let mut pic = Rgba::new(w1 + w2 + 2 * mx, 16 + 2 * my);
    pic.data.fill(255);
    for (from_x, from_y, w, to_x) in [(b.x, b.y + 1, w1, mx), (s2, b.y + 16, w2, mx + w1)] {
        for dy in 0..16 {
            for dx in 0..w {
                let (sx, sy) = (from_x + dx, from_y + dy);
                if sy < b.y + b.h {
                    let (i, j) = ((((my + dy) * pic.w + to_x + dx) * 4) as usize, ((sy * crop.w + sx) * 4) as usize);
                    pic.data[i..i + 4].copy_from_slice(&crop.data[j..j + 4]);
                }
            }
        }
    }
    Some(pic)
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
    /// The row the last item window read showed (as it went out with the window) and when; `None`
    /// once an item window showed a piece that is no row of the store. An enchantment's window
    /// opened from that item window's slot goes with it.
    last_piece: Option<(StoreRow, f64)>,
    /// Enchantments that went out with a row: item, price, enchantment.
    enchanted: Vec<(String, u64, String)>,
}

/// An enchantment's window goes with the piece of the item window read last only this soon after
/// it: later, another window may have opened it.
const ENCHANT_SECS: f64 = 60.0;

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
            // The client's item descriptions name item windows whose title does not
            // (`piece_by_description`): read in the background from the first window read on,
            // never waited for here.
            let described = crate::itemdesc::all_descriptions(std::time::Duration::ZERO).is_some();
            // One read for every row, the picked one too, the prices and counts from the pixels
            // and the merchant from the title bar read on its own put in (see `read_window`). The
            // fingerprint and the pictures kept for tests and tuning stay the window as it is; the
            // lines kept for tests are those parsed (`examples/panelparse`).
            let Some(WindowRead { lines, band, prices, title }) = read_window(&crop, db, ocr) else { continue };
            out.read = true;
            let stamp = format!("{:.0}", now * 10.0);
            if self.dev {
                out.dev.push((format!("{stamp}_panel"), crop.clone(), lines_text(&lines)));
                if let Some((pic, read)) = title {
                    out.dev.push((format!("{stamp}_titel"), pic, lines_text(&read)));
                }
            }
            let band_lines: Vec<usize> = band
                .map(|b| {
                    (0..lines.len())
                        .filter(|&i| {
                            let l = &lines[i];
                            let cy = l.y + l.h / 2.0;
                            cy >= b.y as f32 && cy <= (b.y + b.h) as f32 && l.x + l.w > b.x as f32 && l.x < (b.x + b.w) as f32
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut scan = parse_store(&lines, db);
            scan.selected = scan.rows.iter().position(|r| r.lines.iter().any(|i| band_lines.contains(i)));
            if scan.selected.is_none() && !band_lines.is_empty() && scan.usable() {
                scan.selected = picked_row(&lines, &band_lines, &mut scan);
            }
            // Another player's vending window: the amounts are the counts over the icons (those
            // `read_window` did not put in at the row's height).
            if scan.kind == Some(StoreKind::Vending) && !scan.own && !scan.npc && scan.words.contains(&CART_WORDS[0]) {
                fill_icon_counts(&crop, &lines, &prices, &mut scan);
            }
            let info = if scan.usable() { None } else { parse_item_info(&lines, db) };
            let look = Look { key: area, fp, at: now, store: scan.usable() || scan.store_like() || info.is_some() };
            // An item window its description would name, read before the client's descriptions
            // were there: read again on the next scan (its pixels not kept as read), unless the
            // client turned out to be missing.
            let unnamed = !described && info.is_none() && !scan.usable() && !crate::itemdesc::missing() && item_types(&lines).first().is_some_and(|t| cut_title(&lines, t).is_some());
            let look = if unnamed { Look { fp: 0, store: true, ..look } } else { look };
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
                        last_piece: None,
                        enchanted: Vec::new(),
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
            // An item window over a store: its piece is the picked row, or the only row of that
            // piece (the same item with the same refine), which goes out again with the window's
            // options and cards. A forged or brewed piece is no row: the store's rows are plain
            // pieces (a forged Gladius is no "Gladius [3]").
            if let Some(i) = &info {
                let row = self.session.as_ref().filter(|_| i.maker.is_none()).and_then(|s| tied_row(s, i));
                let to = match (&self.session, &row) {
                    _ if i.maker.is_some() => "hergestellt, keiner Zeile zugeordnet".to_string(),
                    (None, _) => "kein Shop offen, nicht zugeordnet".to_string(),
                    (Some(_), Some(_)) if i.affixes.is_empty() => "ohne Affixe".to_string(),
                    (Some(s), Some(r)) if s.picked.as_ref().is_some_and(|p| p.item == r.item && p.price == r.price) => format!("an die markierte Zeile ({} z)", zeny(r.price)),
                    (Some(_), Some(_)) => "an die einzige Zeile dieses Items".to_string(),
                    (Some(s), None) => {
                        let same = s.rows.iter().filter(|r| same_piece(&r.item, &i.item)).count();
                        match &s.picked {
                            Some(r) => format!("nicht zugeordnet: markiert ist {}, {} Zeilen {}", r.item, same, i.item),
                            None => format!("nicht zugeordnet: keine Zeile markiert, {} Zeilen {}", same, i.item),
                        }
                    }
                };
                let made = i.maker.as_ref().map(|m| {
                    let words: Vec<&str> = [i.stars.as_deref(), i.element.as_deref()].into_iter().flatten().collect();
                    format!(" (hergestellt von {m}{}{})", if words.is_empty() { "" } else { ", " }, words.join(", "))
                });
                out.notes.push(format!("Item-Fenster: {}{}, Affixe: {}, {}", i.item, made.unwrap_or_default(), if i.affixes.is_empty() { "-".to_string() } else { i.affixes.join(" | ") }, to));
                if let Some(s) = self.session.as_mut() {
                    s.last_piece = row.as_ref().map(|r| (with_window(r.clone(), i), now));
                    if let Some(r) = row.filter(|r| !i.affixes.is_empty() && !s.affixed.contains(&(r.item.clone(), r.price))) {
                        s.affixed.push((r.item.clone(), r.price));
                        out.rows.push(with_window(r, i));
                        out.kind = Some(s.kind);
                        out.shop = s.title.clone();
                        out.merchant = s.merchant.clone();
                    }
                }
            } else if let Some(s) = self.session.as_mut().filter(|_| !item_types(&lines).is_empty()) {
                // An item window whose piece was not read: what opens from it is not the last one's.
                s.last_piece = None;
            }
            // An enchantment's window (opened from a slot of an item window): the enchantment goes
            // with the piece of the item window read last, while that is recent; never by a guess.
            if let Some(e) = parse_enchant_window(&lines) {
                let piece = self.session.as_ref().and_then(|s| s.last_piece.clone()).filter(|(_, at)| now - at <= ENCHANT_SECS);
                let to = match (&self.session, &piece) {
                    (None, _) => "kein Shop offen, nicht zugeordnet".to_string(),
                    (Some(_), None) => "nicht zugeordnet: kein Item-Fenster einer Zeile davor".to_string(),
                    (Some(_), Some((r, _))) => format!("an {} ({} z)", r.item, zeny(r.price)),
                };
                out.notes.push(format!("Enchant-Fenster: {e}, {to}"));
                if let (Some(s), Some((mut row, at))) = (self.session.as_mut(), piece) {
                    if !s.enchanted.contains(&(row.item.clone(), row.price, e.to_string())) {
                        s.enchanted.push((row.item.clone(), row.price, e.to_string()));
                        if !row.affixes.iter().any(|a| a == e) {
                            row.affixes.push(e.to_string());
                        }
                        // The piece keeps it: the enchantment of another slot adds to it.
                        s.last_piece = Some((row.clone(), at));
                        out.rows.push(row);
                        out.kind = Some(s.kind);
                        out.shop = s.title.clone();
                        out.merchant = s.merchant.clone();
                    }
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

    /// A picture from rows of characters: '.' white, '#' black, the letters the colours of
    /// [`PRICE_COPIES`] and the window's own: g green, y yellow-grey, Y yellow, r red, c cyan,
    /// b blue, m magenta, s the light grey shadow of the names, p the picked row's blue.
    fn pixels(rows: &[&str]) -> Rgba {
        let mut img = Rgba::new(rows[0].len() as u32, rows.len() as u32);
        for (y, r) in rows.iter().enumerate() {
            for (x, c) in r.bytes().enumerate() {
                let rgb: [u8; 3] = match c {
                    b'#' => [0, 0, 0],
                    b'g' => [0, 255, 0],
                    b'y' => [206, 206, 99],
                    b'Y' => [255, 255, 0],
                    b'r' => [255, 0, 0],
                    b'c' => [0, 255, 255],
                    b'b' => [0, 0, 255],
                    b'm' => [255, 24, 255],
                    b's' => [231, 231, 231],
                    b'p' => [115, 156, 239],
                    _ => [255, 255, 255],
                };
                let i = (y * img.w as usize + x) * 4;
                img.data[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        img
    }

    fn chars(img: &Rgba) -> Vec<String> {
        (0..img.h)
            .map(|y| {
                (0..img.w)
                    .map(|x| match img.px(x, y) {
                        [0, 0, 0, _] => '#',
                        [255, 255, 255, _] => '.',
                        [0, 255, 0, _] => 'g',
                        [255, 0, 0, _] => 'r',
                        [0, 0, 255, _] => 'b',
                        _ => '?',
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn coloured_prices_lose_their_copy() {
        // Top rows of a "1" as the client draws it for 1,555,555 z (15521_panel.png: black over
        // green), for 1,588 z (11935_panel.png: red over yellow) and for 139,999,999 z
        // (1584_panel.png: black over yellow-grey), and of the "7" of 739 z (2401_panel.png:
        // blue over cyan). Only the glyph stays.
        let glyphs: [[&str; 4]; 4] = [
            ["..#g..", "###g..", "..#g..", "#####g"],
            ["..rY..", "rrrY..", "..rY..", "rrrrrY"],
            ["..#y..", "###y..", "..#y..", "#####y"],
            ["bbbbbbc", "....bc.", "...bc..", "..bc..."],
        ];
        let rows: Vec<String> = (0..4).map(|y| glyphs.iter().map(|g| format!("{}.", g[y])).collect()).collect();
        let img = pixels(&rows.iter().map(String::as_str).collect::<Vec<_>>());
        let want: Vec<String> = rows.iter().map(|r| r.replace(['g', 'Y', 'y', 'c'], ".")).collect();
        assert_eq!(chars(&panel_for_ocr(&img, None)), want);
        // A copy's colour without its glyph left of it, and the window's other colours (the
        // names' grey shadow, the picked row's blue, a magenta price) stay as they are.
        let img = pixels(&[".g#s#p#m#Y#crg", "g.bYrcy..s.gb."]);
        assert_eq!(panel_for_ocr(&img, None).data, img.data);
    }

    /// Draws a price in the client's price font (`inventory::GLYPHS`, the comma, the "Z"), each
    /// glyph pixel in `glyph` over a copy one pixel right in `copy`, spaced as the client does.
    fn draw_price(img: &mut Rgba, x: u32, y: u32, text: &str, glyph: [u8; 3], copy: Option<[u8; 3]>) {
        let mut ink: Vec<(u32, u32)> = Vec::new();
        let mut cx = x;
        let put = |cx: u32, dy: u32, rows: &[&str], ink: &mut Vec<(u32, u32)>| {
            for (r, row) in rows.iter().enumerate() {
                for (c, b) in row.bytes().enumerate() {
                    if b == b'#' {
                        ink.push((cx + c as u32, y + dy + r as u32));
                    }
                }
            }
        };
        for ch in text.chars() {
            match ch {
                ',' => {
                    put(cx, 7, &PRICE_COMMA, &mut ink);
                    cx += 4;
                }
                ' ' => cx += 5,
                'Z' => put(cx, 0, &PRICE_Z, &mut ink),
                d => {
                    let rows = &crate::inventory::GLYPHS.iter().find(|(c, _)| *c == d).unwrap().1[3..12];
                    put(cx, 0, rows, &mut ink);
                    cx += rows[0].len() as u32 + 1;
                }
            }
        }
        let mut set = |x: u32, y: u32, c: [u8; 3]| {
            let i = ((y * img.w + x) * 4) as usize;
            img.data[i..i + 3].copy_from_slice(&c);
        };
        if let Some(c) = copy {
            for &(x, y) in &ink {
                set(x + 1, y, c);
            }
        }
        for &(x, y) in &ink {
            set(x, y, glyph);
        }
    }

    #[test]
    fn prices_from_their_pixels() {
        let mut img = Rgba::new(120, 110);
        img.data.fill(255);
        // The client's colours: black over green (1,000,000 z and more), blue over cyan (below
        // 1,000 z), magenta without a copy (10,000 to 99,999 z).
        draw_price(&mut img, 10, 5, "1,950,000 Z", [0, 0, 0], Some([0, 255, 0]));
        draw_price(&mut img, 10, 25, "739 Z", [0, 0, 255], Some([0, 255, 255]));
        draw_price(&mut img, 10, 85, "12,345 Z", [255, 24, 255], None);
        // "Total : 0 Zeny" ends in a 0, and a price with a cursor's pixel in it is no price.
        draw_price(&mut img, 10, 45, "0 Z", [0, 0, 0], None);
        draw_price(&mut img, 10, 65, "450,000 Z", [0, 0, 255], None);
        let i = ((68 * img.w + 12) * 4) as usize;
        img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
        let cells: Vec<(u32, u32, u64)> = price_cells(&img).iter().map(|c| (c.rect.x, c.rect.y, c.value)).collect();
        assert_eq!(cells, [(10, 5, 1_950_000), (10, 25, 739), (10, 85, 12_345)]);
        // The window's text (black with a light grey shadow) and a word ending in Z are none.
        let mut text = Rgba::new(120, 30);
        text.data.fill(255);
        draw_price(&mut text, 10, 5, "12 Z", [0, 0, 0], Some([231, 231, 231]));
        assert_eq!(price_cells(&text).len(), 1, "a shadow of light grey is no ink");
    }

    /// Draws a stack count in the inventory's font as the client does over an item's icon: a
    /// digit every 7 pixels, a "1" at the right of its 6.
    fn draw_count(img: &mut Rgba, x0: i32, y0: i32, digits: &str) {
        for (k, d) in digits.chars().enumerate() {
            let rows = &crate::inventory::GLYPHS.iter().find(|(c, _)| *c == d).unwrap().1[3..12];
            let pad = 6 - rows[0].len() as i32;
            for (y, row) in rows.iter().enumerate() {
                for (x, b) in row.bytes().enumerate() {
                    if b == b'#' {
                        let i = (((y0 + y as i32) as u32 * img.w + (x0 + 7 * k as i32 + pad + x as i32) as u32) * 4) as usize;
                        img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
                    }
                }
            }
        }
    }

    #[test]
    fn the_stack_count_over_the_icon() {
        let mut img = Rgba::new(300, 230);
        img.data.fill(255);
        // A dull icon behind the counts: its pixels are no ink.
        for y in 0..230 {
            for x in 40..72 {
                let i = ((y * 300 + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[107, 99, 90]);
            }
        }
        for (k, p) in ["150,000 Z", "24,999 Z", "739 Z", "200,000 Z", "80,000 Z", "1,950,000 Z"].iter().enumerate() {
            draw_price(&mut img, 205, 10 + 32 * k as u32, p, [0, 0, 0], None);
        }
        let cells = price_cells(&img);
        assert_eq!(cells.len(), 6);
        let at = |c: &PriceCell, dx: i32| ((c.rect.x + c.rect.w) as i32 - dx, c.rect.y as i32 + COUNT_DY);
        // As measured: 8501 "16", 1584 "120" (the name over its 0), 2401 "2621" (four digits,
        // further left), 729 "1", and a row without a count.
        let (x, y) = at(&cells[0], COUNT_DX);
        draw_count(&mut img, x, y, "16");
        let (x, y) = at(&cells[1], COUNT_DX);
        draw_count(&mut img, x, y, "120");
        for yy in y - 2..y + 11 {
            for xx in [x + 18, x + 19] {
                let i = ((yy as u32 * 300 + xx as u32) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        let (x, y) = at(&cells[2], COUNT_DX_LONG);
        draw_count(&mut img, x, y, "2621");
        let (x, y) = at(&cells[3], COUNT_DX);
        draw_count(&mut img, x, y, "1");
        let (x, y) = at(&cells[5], COUNT_DX);
        draw_count(&mut img, x, y, "3");
        let counts: Vec<Option<u32>> = cells.iter().map(|c| icon_count(&img, c)).collect();
        assert_eq!(counts, [Some(16), Some(120), Some(2621), Some(1), None, Some(3)]);

        // The rows of the window get them, each from its own price's row.
        let lines = real(&[
            (76.0, 11.0, 11.0, "Driller Card"),
            (205.0, 9.0, 12.0, "150,000 z"),
            (76.0, 43.0, 11.0, "Elemental Converter (F"),
            (205.0, 41.0, 12.0, "24,999 z"),
            (76.0, 139.0, 11.0, "Elunium"),
            (205.0, 137.0, 12.0, "80,000 z"),
            (296.0, 200.0, 12.0, "Buying Items"),
        ]);
        let mut db = Prices::embedded();
        let mut scan = parse_store(&lines, &mut db);
        fill_icon_counts(&img, &lines, &cells, &mut scan);
        let rows: Vec<(&str, Option<u32>)> = scan.rows.iter().map(|r| (r.item.as_str(), r.amount)).collect();
        assert_eq!(rows, [("Driller Card", Some(16)), ("Elemental Converter (Fire)", Some(120)), ("Elunium", None)]);
    }

    /// OCR lines with their boxes (x, y, w, h).
    fn boxes(lines: &[(f32, f32, f32, f32, &str)]) -> Vec<TextLine> {
        lines.iter().map(|&(x, y, w, h, t)| TextLine { text: t.into(), x, y, w, h }).collect()
    }

    #[test]
    fn prices_from_the_pixels_go_with_their_names() {
        let mut db = Prices::embedded();
        // 21550_panel.png read by Windows OCR as the watcher reads it (merchant's name
        // replaced): a read a little rotated (the names' boxes drift from x 72 to 81 down the
        // window), green prices lost or garbled. The pixels have every price.
        let mut lines = boxes(&[
            (105.0, 7.0, 58.0, 11.0, "2640 264"),
            (-5.0, 87.0, 139.0, 12.0, "'—Merc ant Shop—Bandito"),
            (201.0, 110.0, 57.0, 12.0, "473,ggg Z"),
            (72.0, 114.0, 77.0, 14.0, "Orc Baby Card"),
            (72.0, 140.0, 105.0, 14.0, "LUK Stone (Upper)"),
            (202.0, 173.0, 57.0, 13.0, "698,ggg Z"),
            (73.0, 180.0, 55.0, 11.0, "Mithril Ore"),
            (74.0, 212.0, 37.0, 11.0, "Gladius"),
            (75.0, 236.0, 106.0, 13.0, "Nordfeld Soldier's A"),
            (193.0, 237.0, 68.0, 13.0, "1, 150,000 z"),
            (295.0, 240.0, 66.0, 12.0, "Buying Item"),
            (75.0, 254.0, 24.0, 8.0, "rmor"),
            (76.0, 274.0, 86.0, 13.0, "Nordfeld Mantle"),
            (255.0, 301.0, 7.0, 10.0, "z"),
            (47.0, 308.0, 197.0, 20.0, "ArChebfoååt&Shåés (1113956ti6éij"),
            (77.0, 332.0, 186.0, 14.0, "Archeologist's Shoe 1, 150,000 Z"),
            (97.0, 364.0, 167.0, 12.0, "dfeld Soldier's A Z"),
            (79.0, 382.0, 24.0, 8.0, "rmor"),
            (79.0, 396.0, 186.0, 14.0, "Nordfeld Soldier's Arm 950,000 Z"),
            (295.0, 402.0, 78.0, 11.0, "Total : O Zeny"),
            (80.0, 428.0, 186.0, 13.0, "Nordfeld Soldier's A Z"),
            (80.0, 446.0, 25.0, 8.0, "rmor"),
            (81.0, 460.0, 186.0, 13.0, "Nordfeld Soldier's A Z"),
            (81.0, 478.0, 25.0, 8.0, "rmor"),
        ]);
        let cells: Vec<PriceCell> = [
            (205, 109, 56, 473_999),
            (194, 141, 67, 1_450_000),
            (205, 173, 56, 698_999),
            (194, 205, 67, 1_950_000),
            (194, 237, 67, 1_150_000),
            (194, 269, 67, 1_950_000),
            (194, 333, 67, 1_150_000),
            (193, 365, 68, 8_450_000),
            (205, 397, 56, 950_000),
            (193, 429, 68, 3_950_000),
            (193, 461, 68, 6_950_000),
        ]
        .iter()
        .map(|&(x, y, w, value)| PriceCell { rect: Rect { x, y, w, h: 11 }, value })
        .collect();
        let before = parse_store(&lines, &mut db);
        assert_eq!(before.rows.iter().map(|r| r.price).collect::<Vec<_>>(), [473_999, 698_999, 1_150_000, 1_150_000, 950_000]);
        with_pixel_prices(&mut lines, &cells);
        // What the OCR read right stays; the garbled tails go, the names before them stay. The
        // price under the tooltip (y 301) has no cell: its "z" stays as the OCR read it.
        assert!(lines.iter().any(|l| l.text == "473,ggg Z") && lines.iter().any(|l| l.text == "z"));
        assert_eq!(lines.iter().filter(|l| l.text == "Nordfeld Soldier's A").count(), 3, "{lines:?}");
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.merchant.as_deref(), Some("Bandito"));
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert_eq!(
            rows,
            [
                ("Orc Baby Card", 473_999),
                ("LUK Stone (Upper)", 1_450_000),
                ("Mithril Ore", 698_999),
                ("Gladius", 1_950_000),
                ("Nordfeld Soldier's Armor", 1_150_000),
                ("Nordfeld Mantle", 1_950_000),
                ("Archeologist's Shoes", 1_150_000),
                ("Nordfeld Soldier's Armor", 950_000),
                ("Nordfeld Soldier's Armor", 3_950_000),
                ("Nordfeld Soldier's Armor", 6_950_000),
            ]
        );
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
        // The signs count: a description's "DEF : 15" (36695_panel.png) is no "DEF +15".
        assert_eq!(enchant("DEF +15"), Some("DEF +15"));
        assert_eq!(enchant("DEF : 15"), None);
        assert_eq!(enchant("DEF 15"), None);
        assert_eq!(enchant("Merchant's Essence Lv, 1"), Some("Merchant's Essence Lv.1"));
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
    fn prices_in_the_store_font_as_the_ocr_reads_them() {
        // The de-DE OCR on the store windows of a market walk (1969, 1584, 12220, 15521, 2401,
        // 3913 and 4006_panel.txt, 1969_titel.txt): the 9 as g, the comma as "/".
        assert_eq!(parse_price("473,ggg Z"), Some(473_999));
        assert_eq!(parse_price("698,ggg Z"), Some(698_999));
        assert_eq!(mend_digits("Elemental Converter (F 24,ggg Z"), "Elemental Converter (F 24,999 Z");
        assert_eq!(mend_digits("Elemental Converter (W lg,ggg Z"), "Elemental Converter (W 19,999 Z");
        assert_eq!(parse_price("7gg,ggg Z"), Some(799_999));
        assert_eq!(parse_price("499, ggg Z"), Some(499_999));
        assert_eq!(parse_price("ggg,ggg Z"), Some(999_999));
        assert_eq!(parse_price("15, ggg,ggg Z"), Some(15_999_999));
        assert_eq!(mend_digits("Boulder Dwarf Squad 299, ggg Z"), "Boulder Dwarf Squad 299,999 Z");
        assert_eq!(mend_digits("19,999, ggg Z-"), "19,999,999 Z-");
        assert_eq!(parse_price("1,950/000 z"), Some(1_950_000));
        assert_eq!(parse_price("8/450,000 z"), Some(8_450_000));
        assert_eq!(parse_price("14/000,000 z"), Some(14_000_000));
        assert_eq!(parse_price("19,000/000 z"), Some(19_000_000));
        // An "a" was a 3 (399,999) in one window and an 8 (89,999) in another: no guess.
        assert_eq!(mend_digits("agg,ggg Z"), "agg,ggg Z");
        assert_eq!(parse_price("ag,ggg Z"), None);
        // Not in the shape of a price: as it was.
        assert_eq!(mend_digits("Chonchon Egg"), "Chonchon Egg");
        assert_eq!(mend_digits("(E) Gakkungg, Kumt"), "(E) Gakkungg, Kumt");
        assert_eq!(mend_digits("Total : O zeny"), "Total : O zeny");
        assert_eq!(mend_digits("+9 Subjugation T ggg Z"), "+9 Subjugation T ggg Z");
        assert_eq!(mend_digits("Ill, lol Z"), "Ill, lol Z", "no digit, no g: letters");
        assert_eq!(mend_digits("32/100"), "32/100");
        // A slashed number whose z was lost is no price of its own (it was 14,000).
        assert_eq!(parse_price("14,000/000"), None);
        assert_eq!(numbers("g SubjugationT 14,000/000").iter().filter(|n| n.value >= 1000).count(), 0);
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
        // The window cut the name: "(F" is the Fire converter (the game has no plain one).
        assert_eq!(s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect::<Vec<_>>(), vec![("Elemental Converter (Fire)", 19_000)]);
    }

    #[test]
    fn nothing_in_the_window_is_the_store_title() {
        let mut db = Prices::embedded();
        // The vending window has no title of the store (that is on the sign above the merchant):
        // what stands at the top left is the title bar or an icon's count over a row. 20418 and
        // 11935_panel.txt of a market walk, the merchants' names replaced.
        let lines = real(&[
            (16.0, 82.0, 13.0, "Merchant Shop—Bandito"),
            (205.0, 141.0, 12.0, "550,000 z"),
            (76.0, 143.0, 11.0, "Hair Brustl"),
            (76.0, 169.0, 11.0, "Advanced Boulder Dwar"),
            (255.0, 173.0, 10.0, "z"),
            (51.0, 181.0, 12.0, "7 • 1 f Token"),
            (205.0, 205.0, 12.0, "420,000 z"),
            (76.0, 207.0, 11.0, "Hill Patrol Boots"),
            (296.0, 242.0, 12.0, "Buying Items"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert!(s.usable(), "{s:?}");
        assert_eq!((s.merchant.as_deref(), s.title.as_deref()), (Some("Bandito"), None));
        let lines = real(&[
            (16.0, 82.0, 13.0, "Merchant Shop—Lisel_Hexe"),
            (47.0, 107.0, 20.0, "93 Willow Card"),
            (206.0, 109.0, 12.0, "168,888 z"),
            (46.0, 231.0, 24.0, "M4$ough Wind"),
            (296.0, 242.0, 12.0, "Buying Items"),
            (205.0, 269.0, 12.0, "666,666 z"),
            (76.0, 272.0, 10.0, "Damascus"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert_eq!((s.merchant.as_deref(), s.title.as_deref()), (Some("Lisel_Hexe"), None));
        assert_eq!(s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect::<Vec<_>>(), [("Willow Card", 168_888), ("Damascus", 666_666)]);
        // Where a store's title might be expected, top left above the rows: no title either.
        let lines = real(&[(16.0, 69.0, 13.0, "Cheap  Hammers & Chains"), (205.0, 93.0, 12.0, "250,000 z"), (76.0, 96.0, 10.0, "Hammer"), (296.0, 226.0, 12.0, "Buying Items")]);
        assert_eq!(parse_store(&lines, &mut db).title, None);
    }

    #[test]
    fn the_purchase_list_a_letter_off_still_tells_a_vending_shop() {
        let mut db = Prices::embedded();
        // 910_panel.txt (merchant's name replaced): "Buyinq Item" for "Buying Items", and the
        // title bar lost its "Sh".
        let lines = real(&[
            (50.0, 0.0, 15.0, "—-----.-----Ä±-.LÆ-----IQQYJ"),
            (19.0, 77.0, 14.0, "Merchant op—Lisel_Hexe"),
            (79.0, 107.0, 12.0, "Guard's Boots"),
            (208.0, 107.0, 12.0, "400,000 z"),
            (78.0, 139.0, 12.0, "Guard's Boots"),
            (207.0, 139.0, 12.0, "400,000 z"),
            (296.0, 242.0, 12.0, "Buyinq Item"),
            (75.0, 293.0, 18.0, "Nordfeld Platinum He 400,000 Z"),
            (74.0, 330.0, 11.0, "Flail"),
            (205.0, 333.0, 7.0, "111 111"),
            (74.0, 357.0, 18.0, "Nordfeld Platinum He 550,000 Z"),
            (289.0, 403.0, 14.0, "Total : O Zeny"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.kind, Some(StoreKind::Vending), "{s:?}");
        assert!(s.usable() && !s.own && !s.npc);
        assert_eq!((s.merchant.as_deref(), s.title.as_deref()), (Some("Lisel_Hexe"), None));
        assert!(s.words.contains(&"buying items") && s.keep.contains(&6), "the list's title is a window word: {s:?}");
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert_eq!(rows, [("Guard's Boots", 400_000), ("Guard's Boots", 400_000), ("Nordfeld Platinum Helm", 400_000), ("Nordfeld Platinum Helm", 550_000)]);
        // 17983 and 21550_panel.txt: "Buying Item", "Buyinfltems"; the title bar split in two
        // names nobody.
        for cart in ["Buying Item", "Buyinfltems", "•—Buying Items"] {
            let lines = real(&[(81.0, 85.0, 13.0, "op andito -"), (12.0, 87.0, 11.0, "Merc ant"), (202.0, 109.0, 13.0, "585,000 z"), (73.0, 114.0, 13.0, "Creamy Card"), (296.0, 241.0, 12.0, cart), (295.0, 402.0, 12.0, "Total : O Zeny")]);
            let s = parse_store(&lines, &mut db);
            assert_eq!((s.kind, s.merchant.as_deref(), s.title.as_deref()), (Some(StoreKind::Vending), None, None), "{cart}");
        }
        // Words four and more letters off are another window's.
        let mut other = lines.clone();
        other[6].text = "Buying Store".into();
        assert_eq!(parse_store(&other, &mut db).kind, Some(StoreKind::Buying));
        other[6].text = "Shop Items".into();
        assert_eq!(parse_store(&other, &mut db).kind, None);
        assert!(!cart_line("Buying") && !cart_line("Buying Store") && !cart_line("Shop Items"));
    }

    /// 9940_panel.txt of a market walk: another player's vending window and the Shop Search window
    /// beside it in one read (the shop opened from the search's results). The search's shop
    /// names are replaced; "Merchant-Seller" stands for the merchant.
    fn store_beside_the_shop_search() -> Vec<TextLine> {
        real(&[
            (0.0, 82.0, 13.0, "i— Merchant Shop- Merchant-Seller"),
            (554.0, 82.0, 12.0, "O S opSearc"),
            (735.0, 100.0, 11.0, "Card"),
            (555.0, 101.0, 12.0, "Type"),
            (648.0, 101.0, 10.0, "Item"),
            (823.0, 101.0, 12.0, "Zeny"),
            (255.0, 109.0, 10.0, "z"),
            (76.0, 111.0, 11.0, "+7 Hood"),
            (560.0, 120.0, 13.0, "Osell OBuy"),
            (814.0, 140.0, 13.0, "Remaining searches:"),
            (663.0, 140.0, 11.0, "Contains word"),
            (928.0, 140.0, 11.0, "4 Search"),
            (623.0, 165.0, 13.0, "Shop Name"),
            (782.0, 165.0, 10.0, "Item"),
            (934.0, 165.0, 10.0, "Price"),
            (883.0, 165.0, 12.0, "QtY."),
            (76.0, 201.0, 11.0, "+5 Double Hurricane"),
            (205.0, 205.0, 12.0, "650,000 z"),
            (569.0, 209.0, 17.0, "10"),
            (605.0, 212.0, 10.0, "Shop A"),
            (715.0, 212.0, 13.0, "Subjugation Team's Ring [1]"),
            (892.0, 212.0, 10.0, "1"),
            (76.0, 215.0, 12.0, "Tsurugi"),
            (569.0, 234.0, 17.0, "10"),
            (47.0, 235.0, 20.0, "96"),
            (206.0, 237.0, 12.0, "150,000 z"),
            (917.0, 237.0, 12.0, "1,500/000 z"),
            (605.0, 237.0, 10.0, "Shop A"),
            (715.0, 237.0, 13.0, "Subjugation Team's Ring [1]"),
            (892.0, 237.0, 10.0, "1"),
            (76.0, 239.0, 11.0, "Driller Card"),
            (280.0, 242.0, 12.0, "•—Buying Items"),
            (205.0, 269.0, 12.0, "400,000 z"),
            (76.0, 272.0, 10.0, "Lute"),
            (205.0, 301.0, 12.0, "200,000 z"),
            (76.0, 303.0, 11.0, "Arc Wand"),
            (916.0, 312.0, 12.0, "5 cm,cm z"),
            (605.0, 312.0, 10.0, "Shop B"),
            (715.0, 312.0, 13.0, "Subjugation Team's Ring [1]"),
            (892.0, 312.0, 10.0, "1"),
            (206.0, 333.0, 12.0, "100,000 z"),
            (76.0, 335.0, 11.0, "Arc Wand"),
            (911.0, 337.0, 12.0, "11/500,000 z"),
            (605.0, 337.0, 13.0, "Shop C"),
            (715.0, 337.0, 13.0, "+9 Hard Subjugation Team,.."),
            (892.0, 337.0, 10.0, "1"),
            (292.0, 403.0, 11.0, "Total :"),
            (459.0, 404.0, 12.0, "Buy"),
            (332.0, 404.0, 12.0, "O zeny"),
            (708.0, 440.0, 9.0, "Previous"),
        ])
    }

    #[test]
    fn a_shop_search_beside_a_store_stays_out_of_it() {
        let mut db = Prices::embedded();
        let lines = store_beside_the_shop_search();
        let s = parse_store(&lines, &mut db);
        // Still the vending window it is, with its merchant; the search's "Shop Name" is no own
        // store's field.
        assert_eq!(s.kind, Some(StoreKind::Vending), "{s:?}");
        assert!(s.usable() && !s.own && !s.npc);
        assert_eq!(s.merchant.as_deref(), Some("Merchant-Seller"));
        let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        // The store's "+5 Double Hurricane" over "Tsurugi" is one name (two Andre Cards).
        assert_eq!(rows, [("+5 Tsurugi", 650_000, None), ("Driller Card", 150_000, None), ("Lute", 400_000, None), ("Arc Wand", 200_000, None), ("Arc Wand", 100_000, None)]);
        assert_eq!(s.rows[0].cards, ["Andre Card", "Andre Card"]);
        // No row from the search's columns: its prices ("1,500/000 z" beside "Tsurugi"), its
        // Qty. "1", its items.
        assert!(!s.rows.iter().any(|r| r.price == 1_500_000 || r.item.contains("Subjugation")));
        // The search's lines are no window words of the store either (they stay hidden in a
        // tuning picture).
        assert!(!s.keep.iter().any(|&i| lines[i].x > 500.0), "{:?}", s.keep);
    }

    #[test]
    fn the_shop_search_alone_is_no_store() {
        let mut db = Prices::embedded();
        // 3012_panel.txt (shop names replaced): the Shop Search with its results.
        let lines = real(&[
            (296.0, 133.0, 12.0, "opSearc"),
            (269.0, 152.0, 12.0, "Type"),
            (274.0, 170.0, 14.0, "Osell OBuy I"),
            (377.0, 191.0, 11.0, "Contains word"),
            (528.0, 191.0, 13.0, "Remaining searches: 4"),
            (337.0, 216.0, 13.0, "Shop Name"),
            (496.0, 216.0, 10.0, "Item"),
            (597.0, 216.0, 12.0, "QtY."),
            (648.0, 216.0, 10.0, "Price"),
            (283.0, 236.0, 16.0, "10"),
            (319.0, 238.0, 10.0, "Shop A"),
            (429.0, 238.0, 13.0, "Subjugation Team's Ring [1]"),
            (606.0, 238.0, 10.0, "1"),
            (630.0, 238.0, 12.0, "1,500,000 z"),
            (319.0, 413.0, 11.0, "Shop B"),
            (429.0, 413.0, 13.0, "+9 Subjugation Team's"),
            (606.0, 413.0, 10.0, "1"),
            (625.0, 413.0, 12.0, "14,000/000 z"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert!(!s.own && !s.usable() && s.rows.is_empty(), "{s:?}");
        assert_eq!(s.kind, None);
        // Its head a letter off (4076_panel.txt): the same window.
        let mut misread = lines.clone();
        misread[5].text = "S op Name".into();
        assert!(search_area(&lines).is_some());
        assert_eq!(search_area(&misread), search_area(&lines));
        // A store below it, in the same columns: its rows stay.
        let mut both = lines.clone();
        both.extend(real(&[(290.0, 560.0, 13.0, "Merchant Shop - Bandito"), (300.0, 590.0, 10.0, "Lute"), (430.0, 588.0, 12.0, "400,000 z"), (520.0, 640.0, 12.0, "Buying Items")]));
        let s = parse_store(&both, &mut db);
        assert!(s.usable(), "{s:?}");
        assert_eq!((s.merchant.as_deref(), s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect::<Vec<_>>()), (Some("Bandito"), vec![("Lute", 400_000)]));
        // Its column heads not read: its words still keep "Shop Name" from meaning the own store.
        let s = parse_store(&lines.iter().filter(|l| !matches!(l.text.as_str(), "Price" | "QtY.")).cloned().collect::<Vec<_>>(), &mut db);
        assert!(!s.own, "{s:?}");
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
    fn the_picked_row_is_read_with_the_window() {
        crate::skip_without_fixtures!();
        // A vending window with the second row picked: its text on blue.
        let img = crate::imageops::load_png_rgba(&crate::testdata::path().join("shop_vending_picked.png")).unwrap();
        let band = picked_band(&img).expect("the picked row");
        assert_eq!(band, Rect { x: 72, y: 131, w: 191, h: 28 });
        // In the band the blue goes white; the black glyphs and their grey shadow stay.
        let count = |pic: &Rgba, c: [u8; 3]| {
            let mut n = 0;
            for y in band.y..band.y + band.h {
                for x in band.x..band.x + band.w {
                    n += (pic.px(x, y)[..3] == c) as usize;
                }
            }
            n
        };
        let pic = panel_for_ocr(&img, Some(band));
        assert!(count(&img, PICKED) > 2000);
        assert_eq!(count(&pic, PICKED), 0);
        assert_eq!(count(&pic, [0, 0, 0]), count(&img, [0, 0, 0]));
        assert_eq!(count(&pic, [231, 231, 231]), count(&img, [231, 231, 231]));
        assert_eq!(picked_for_ocr(&img, band).w, band.w);
        // Without a picked row: nothing.
        let none = img.crop(0, 200, img.w, 200);
        assert_eq!(picked_band(&none), None);
    }

    #[test]
    fn the_picked_rows_blue_goes_white_in_its_band_only() {
        // The picked row's blue, its black glyph with the grey shadow, a green price copy; the
        // band is the middle two rows of four.
        let img = pixels(&["pp#spp#g", "pp#spp#g", "pp#spp#g", "pp#spp#g"]);
        let out = panel_for_ocr(&img, Some(Rect { x: 0, y: 1, w: 8, h: 2 }));
        let row = |y: u32| (0..8).map(|x| out.px(x, y)).collect::<Vec<_>>();
        let (w, b, s, p) = ([255, 255, 255, 255], [0, 0, 0, 255], [231, 231, 231, 255], [115, 156, 239, 255]);
        assert_eq!(row(1), [w, w, b, s, w, w, b, w]);
        assert_eq!(row(0), [p, p, b, s, p, p, b, w], "outside the band the blue stays");
        // A band with rows thick with text inside it (fewer blue pixels there) is one band.
        let mut img = Rgba::new(220, 40);
        img.data.fill(255);
        for y in 10..36 {
            let blue = if (20..23).contains(&y) { 0..60 } else { 0..200 };
            for x in blue {
                let i = ((y * 220 + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&PICKED);
            }
        }
        assert_eq!(picked_band(&img), Some(Rect { x: 0, y: 10, w: 200, h: 26 }));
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
        assert!(same_piece("+7 Arc Wand", "+7 Arc Wand") && !same_piece("Arc Wand", "Wand"));
        // A row of another refine is another piece (see `an_item_window_goes_with_the_row_of_its_refine`).
        assert!(!same_piece("+7 Arc Wand", "Arc Wand"));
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
        // The third box shows "Damage Taken from Demi-Human Monsters -7" and, wrapped to a second
        // row, "%" (14248_panel.png), which the read lost: a damage option without "%" is none
        // (see also `a_wrapped_option_whose_second_row_was_lost_is_none`).
        assert_eq!(info.affixes, ["MHP +227", "FLEE +11"]);
        // Two item windows side by side: the left one is the piece the character wears, opened to
        // compare (blue, "Equipped"); the piece on offer is the right one, with only its options.
        let boots = real(&[
            (199.0, 20.0, 12.0, "O Inventory"),
            (100.0, 106.0, 11.0, "Hill Patrol Boots"),
            (380.0, 106.0, 11.0, "Hill Patrol Boots"),
            (104.0, 298.0, 12.0, "Type : Shoes"),
            (384.0, 298.0, 13.0, "Type : Shoes"),
            (22.0, 457.0, 10.0, "FLEE +13"),
            (302.0, 457.0, 13.0, "Item Healing Received +7%"),
        ]);
        let info = parse_item_info(&boots, &mut db).expect("the right item window");
        assert_eq!(info.affixes, ["Item Healing Received +7%"]);
        // Its title not read: no fall back to the piece beside it.
        let mut untitled = boots.clone();
        untitled[2].text = "Hlll Patrol Bcots Xq".into();
        assert_eq!(parse_item_info(&untitled, &mut db), None);
    }

    /// 2643_panel.txt of a market walk: the item window of a forged Gladius, its maker's name
    /// (replaced) glued to the item's; the shop signs around it left out.
    fn forged_gladius_window() -> Vec<TextLine> {
        real(&[
            (168.0, 46.0, 11.0, "Lisel_HexesGladius"),
            (172.0, 69.0, 13.0, "A strong dagger that is"),
            (172.0, 88.0, 13.0, "usually crafted by traditional"),
            (172.0, 107.0, 10.0, "artisans"),
            (172.0, 143.0, 12.0, "Type : Dagger"),
            (49.0, 161.0, 10.0, "30 A1"),
            (172.0, 161.0, 10.0, "ATK : 105"),
            (172.0, 179.0, 13.0, "Weight :"),
            (224.0, 180.0, 10.0, "70"),
            (172.0, 198.0, 13.0, "Weapon Level :"),
            (262.0, 199.0, 10.0, "3"),
            (172.0, 217.0, 13.0, "Required Level :"),
            (264.0, 218.0, 10.0, "24"),
            (172.0, 236.0, 13.0, "Equippable by : Swordsman"),
            (172.0, 255.0, 13.0, "Class, Archer Class, Thief"),
            (172.0, 274.0, 13.0, "Class, Mage Class, Merchant"),
            (172.0, 293.0, 11.0, "Class"),
            (90.0, 368.0, 10.0, "HIT +23"),
            (90.0, 397.0, 13.0, "ASPD +14% (After Attack Delay Reduction)"),
            (90.0, 426.0, 13.0, "Physical Damage to Angel Monsters +5%"),
        ])
    }

    #[test]
    fn the_item_window_of_a_forged_piece() {
        let mut db = Prices::embedded();
        let info = parse_item_info(&forged_gladius_window(), &mut db).expect("the forged Gladius' item window");
        assert_eq!(info.item, "Gladius");
        assert_eq!(info.affixes, ["HIT +23", "ASPD +14% (After Attack Delay Reduction)", "Physical Damage to Angel Monsters +5%"]);
        assert_eq!((info.maker.as_deref(), info.stars.as_deref(), info.element.as_deref()), (Some("Lisel_Hexe"), None, None));
        // Star crumbs and element in the title (4257_panel.txt), kept with the maker.
        let mut lines = forged_gladius_window();
        lines[0].text = "Very Very Very StrongBanditosGladius".into();
        let info = parse_item_info(&lines, &mut db).unwrap();
        assert_eq!((info.item.as_str(), info.maker.as_deref(), info.stars.as_deref()), ("Gladius", Some("Bandito"), Some("Very Very Very Strong")));
        // A plain piece's window has no maker.
        lines[0].text = "+7 Gladius [3]".into();
        let info = parse_item_info(&lines, &mut db).unwrap();
        assert_eq!((info.item.as_str(), info.maker), ("+7 Gladius", None));
        // A store row of a forged or brewed piece stays unread (no plain piece's price).
        let store = real(&[(16.0, 82.0, 13.0, "Merchant Shop—Bandito"), (193.0, 173.0, 12.0, "6,000,000 z"), (76.0, 175.0, 11.0, "Lisel_HexesGladius"), (296.0, 242.0, 12.0, "Buying Items")]);
        let s = parse_store(&store, &mut db);
        assert!(s.rows.is_empty() && s.priced == 1, "{s:?}");
    }

    #[test]
    fn a_forged_pieces_options_go_with_no_plain_row() {
        let mut db = Prices::embedded();
        // A store with one plain Gladius, then the item window of a forged one: its options are
        // no options of that Gladius.
        let store = window(&[&[("Merchant Shop - Bandito", 20.0)], &[("Gladius", 20.0), ("1,950,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let reads = std::cell::RefCell::new(vec![store.clone(), real(&[(15.0, 40.0, 13.0, "Merchant Shop - Bandito")]), forged_gladius_window()]);
        let mut ocr = |_: &Rgba| Some(reads.borrow_mut().remove(0));
        let mut w = ShopWatch::default();
        let a = w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
        assert_eq!(a.rows.len(), 1);
        let b = w.scan(&frame_with_window(200, 100, 320, 190), 11.0, &mut db, false, &mut ocr);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        assert!(b.notes.iter().any(|n| n.contains("Gladius (hergestellt von Lisel_Hexe)") && n.contains("keiner Zeile zugeordnet")), "{:?}", b.notes);
    }

    #[test]
    fn the_shop_searchs_type_is_no_item_window() {
        let mut db = Prices::embedded();
        // 3755_panel.txt: the Shop Search's column head "Type", an item above it in its column.
        let lines = real(&[(440.0, 120.0, 13.0, "Hill Patrol Boots"), (439.0, 149.0, 12.0, "O S op Searc"), (440.0, 168.0, 12.0, "Type"), (533.0, 168.0, 10.0, "Item"), (508.0, 232.0, 13.0, "Shop Name")]);
        assert_eq!(parse_item_info(&lines, &mut db), None);
        // An item window's "Type :" whose value the OCR read apart (2749_panel.txt).
        let helm = real(&[
            (152.0, 174.0, 11.0, "Nordfeld Platinum Helm"),
            (156.0, 197.0, 11.0, "A Deluxe Helm issued to"),
            (196.0, 290.0, 11.0, "Helm"),
            (156.0, 291.0, 12.0, "Type :"),
            (156.0, 345.0, 13.0, "Weight :"),
            (156.0, 383.0, 13.0, "Equippable by : All -lobs"),
            (29.0, 376.0, 8.0, "a usa"),
            (74.0, 442.0, 10.0, "MHP +63"),
            (35.0, 447.0, 9.0, "10"),
            (74.0, 471.0, 10.0, "AGI +3"),
        ]);
        let info = parse_item_info(&helm, &mut db).expect("the helm's item window");
        assert_eq!((info.item.as_str(), info.affixes.clone()), ("Nordfeld Platinum Helm", vec!["MHP +63".to_string(), "AGI +3".to_string()]));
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
    fn the_icon_count_before_a_name_is_no_part_of_it() {
        let mut db = Prices::embedded();
        // 8501_panel.txt: the count over Driller Card's icon read as "96", left of its name; it
        // emptied the name, and the wrapped second line of "+5 Double Hurricane Tsurugi" above
        // was taken for it (Tsurugi for 150,000 z, 96 pieces).
        let lines = real(&[
            (0.0, 82.0, 13.0, "s— Merchant Shop- Merchant-Seller"),
            (76.0, 201.0, 11.0, "+5 Double Hurricane"),
            (205.0, 205.0, 12.0, "650,000 z"),
            (76.0, 215.0, 12.0, "Tsurugi"),
            (47.0, 235.0, 20.0, "96"),
            (206.0, 237.0, 12.0, "150,000 z"),
            (76.0, 239.0, 11.0, "Driller Card"),
            (280.0, 242.0, 12.0, "•—Buying Items"),
            (205.0, 269.0, 12.0, "400,000 z"),
            (76.0, 272.0, 10.0, "Lute"),
            (292.0, 403.0, 11.0, "Total :"),
            (332.0, 404.0, 12.0, "O zeny"),
        ]);
        let s = parse_store(&lines, &mut db);
        let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        // The wrapped name is one now, the Tsurugi with two Andre Cards for 650,000 z.
        assert_eq!(rows, [("+5 Tsurugi", 650_000, None), ("Driller Card", 150_000, None), ("Lute", 400_000, None)]);
        // Elsewhere a plain number in front still is the amount, and a labelled one ends the name.
        let lines = window(&[&[("12", 20.0), ("Oridecon", 40.0), ("135.000 z", 300.0)], &[("Rough Elunium", 40.0), ("Menge: 4", 200.0), ("9.500 z", 300.0)], &[("Vending", 40.0)]]);
        let rows: Vec<(String, u64, Option<u32>)> = parse_store(&lines, &mut db).rows.into_iter().map(|r| (r.item, r.price, r.amount)).collect();
        assert_eq!(rows, [("Oridecon".to_string(), 135_000, Some(12)), ("Rough Elunium".to_string(), 9_500, Some(4))]);
    }

    #[test]
    fn names_the_client_wrapped_over_two_lines() {
        let mut db = Prices::embedded();
        // As Windows OCR read them on a market walk (19926, 17983, 8501, 2401, 1584, 18955 and
        // 3913_panel.png, merchants' names replaced): the name broken in a word or at a space, the
        // second line with the icon's count read into it ("1)"), a name too long for two lines
        // whose "..." the OCR lost, a bracket closed on the second line, the price at the height
        // of the second line (the pixels' price goes with the name nearest to it).
        let lines = real(&[
            (0.0, 98.0, 13.0, "i— Merchant Shop- Bandito"),
            (76.0, 121.0, 16.0, "+9 SubjugationT 14/000,000 Z"),
            (59.0, 132.0, 12.0, "1) earn's Armor"),
            (73.0, 153.0, 12.0, "Boulder Dwarf Captai"),
            (202.0, 155.0, 13.0, "225,000 z"),
            (74.0, 167.0, 11.0, "n Card"),
            (76.0, 185.0, 16.0, "+5 Double Hurricane 650,000 Z"),
            (76.0, 199.0, 12.0, "Tsurugi"),
            (76.0, 217.0, 16.0, "Advanced Boulder Dwar 739 Z"),
            (76.0, 231.0, 11.0, "f Token"),
            (76.0, 249.0, 11.0, "Armor +7 Refinem"),
            (188.0, 253.0, 12.0, "15, ggg,ggg Z"),
            (76.0, 263.0, 10.0, "ent Guarante"),
            (76.0, 281.0, 15.0, "Elemental Converter (W lg,ggg Z"),
            (72.0, 295.0, 13.0, "ater)"),
            (76.0, 313.0, 14.0, "+6 Nordfeld Platinu"),
            (76.0, 326.0, 11.0, "m Helm"),
            (193.0, 326.0, 12.0, "3,299,999 z"),
            (76.0, 345.0, 13.0, "+7 Triple Fatal Bou"),
            (193.0, 349.0, 12.0, "4,000/000 z"),
            (76.0, 358.0, 11.0, "Ider Gladius"),
            (296.0, 380.0, 12.0, "Buying Items"),
        ]);
        let s = parse_store(&lines, &mut db);
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert_eq!(
            rows,
            [
                ("+9 Subjugation Team's Armor", 14_000_000),
                ("Boulder Dwarf Captain Card", 225_000),
                ("+5 Tsurugi", 650_000),
                ("Advanced Boulder Dwarf Token", 739),
                ("Armor +7 Refinement Guarantee Ticket", 15_999_999),
                ("Elemental Converter (Water)", 19_999),
                ("+6 Nordfeld Platinum Helm", 3_299_999),
                ("+7 Gladius", 4_000_000),
            ],
            "{s:?}"
        );
        assert_eq!(s.rows[2].cards, ["Andre Card", "Andre Card"]);
        assert_eq!(s.rows[7].cards, vec!["Boulder Dwarf Captain Card".to_string(); 3], "Fatal Boulder with an I for the l");
        // Each row holds both lines of its name; the second ones are no rows of their own.
        assert!(s.rows[0].lines.contains(&2) && s.rows[1].lines.contains(&5), "{s:?}");
        assert_eq!(s.priced, 8);
    }

    #[test]
    fn a_line_below_a_name_is_no_part_of_it_unless_they_make_one_item() {
        let mut db = Prices::embedded();
        // The next row (32 px further down), a second line that makes no item with the first, a
        // first line that is an item of its own and another with the second ("Elunium" over
        // "Box": in doubt, no row), a forged piece (no row), and the purchase list's title.
        let lines = real(&[
            (76.0, 105.0, 11.0, "Nordfeld Mantle"),
            (194.0, 105.0, 12.0, "1,950,000 z"),
            (76.0, 137.0, 11.0, "Nordfeld Mantle"),
            (194.0, 137.0, 12.0, "5,950,000 z"),
            (76.0, 169.0, 11.0, "+7 Hood"),
            (193.0, 169.0, 12.0, "5,000,000 z"),
            (76.0, 182.0, 11.0, "Tsurugi"),
            (76.0, 201.0, 11.0, "Elunium"),
            (205.0, 201.0, 12.0, "120,000 z"),
            (76.0, 214.0, 11.0, "Box"),
            (76.0, 233.0, 12.0, "Very Very Very Str"),
            (193.0, 237.0, 12.0, "3,999,999 z"),
            (59.0, 244.0, 14.0, "1 ongBanditosFinger"),
            (296.0, 260.0, 12.0, "Buying Items"),
        ]);
        let s = parse_store(&lines, &mut db);
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert_eq!(rows, [("Nordfeld Mantle", 1_950_000), ("Nordfeld Mantle", 5_950_000), ("+7 Hood", 5_000_000)], "{s:?}");
        assert_eq!(s.priced, 5, "the Elunium in doubt and the forged Finger have a price, no row");
    }

    #[test]
    fn the_title_tells_a_vending_window_whose_purchase_list_is_covered() {
        let mut db = Prices::embedded();
        // 4257_panel.png: an enchant's description over the purchase list, no Buy button read;
        // the title bar is the vending window's (merchant's name replaced).
        let lines = real(&[
            (0.0, 122.0, 13.0, "e— Merchant Shop— Bandito"),
            (76.0, 145.0, 13.0, "+9 Subjugation T"),
            (188.0, 145.0, 13.0, "19,999,999 z"),
            (265.0, 145.0, 13.0, "x1"),
            (59.0, 156.0, 12.0, "1) earn's Armor"),
            (370.0, 290.0, 11.0, "Merchant's Essence Lv, 1"),
            (292.0, 443.0, 13.0, "Total : O Zeny"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert_eq!((s.kind, s.merchant.as_deref()), (Some(StoreKind::Vending), Some("Bandito")), "{s:?}");
        assert!(s.usable());
        assert_eq!(s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect::<Vec<_>>(), [("+9 Subjugation Team's Armor", 19_999_999, Some(1))]);
        // Without that title (or with an enchant's "Merchant's" only) the kind stays unknown.
        let mut other = lines.clone();
        other[0].text = "Merc ant".into();
        assert_eq!(parse_store(&other, &mut db).kind, None);
    }

    #[test]
    fn counts_from_the_pixels_go_with_their_rows_price() {
        let mut db = Prices::embedded();
        // The price as the OCR read it, one put in from the pixels at the name's height, and one
        // with no line of its own (the count at the cell's height).
        let mut lines = real(&[
            (16.0, 82.0, 13.0, "Merchant Shop - Bandito"),
            (206.0, 237.0, 12.0, "150,000 z"),
            (76.0, 239.0, 11.0, "Driller Card"),
            (76.0, 271.0, 11.0, "Elemental Converter (F"),
            (212.0, 271.0, 12.0, "24,999 z"),
            (76.0, 303.0, 11.0, "Zargon"),
            (296.0, 242.0, 12.0, "Buying Items"),
        ]);
        let cell = |x: u32, y: u32, w: u32, value: u64| PriceCell { rect: Rect { x, y, w, h: 11 }, value };
        with_pixel_counts(&mut lines, &[(cell(206, 237, 55, 150_000), 16), (cell(212, 269, 49, 24_999), 120), (cell(229, 301, 32, 250), 1000)]);
        assert_eq!(lines[7..].iter().map(|l| (l.text.as_str(), l.x, l.y)).collect::<Vec<_>>(), [("x16", 265.0, 237.0), ("x120", 265.0, 271.0), ("x1000", 265.0, 300.0)]);
        // Zargon's price was not read: no row, its count goes nowhere.
        let s = parse_store(&lines, &mut db);
        let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        assert_eq!(rows, [("Driller Card", 150_000, Some(16)), ("Elemental Converter (Fire)", 24_999, Some(120))]);
    }

    #[test]
    fn counts_and_second_lines_in_real_windows() {
        crate::skip_without_fixtures!();
        let load = |name: &str| crate::imageops::load_png_rgba(&crate::testdata::path().join("market").join(name)).unwrap();
        // 2522_panel.png: the count 200 drawn over the "O" of Oridecon. It goes into the lines,
        // and off the OCR's picture.
        let img = load("2522_panel.png");
        let mut pics = Vec::new();
        let read = read_window(&img, &mut Prices::embedded(), &mut |p: &Rgba| {
            pics.push(p.clone());
            Some(Vec::new())
        })
        .unwrap();
        let counts: Vec<&str> = read.lines.iter().filter(|l| l.text.starts_with('x')).map(|l| l.text.as_str()).collect();
        assert_eq!(counts, ["x200"]);
        let cell = read.prices[0];
        let (x0, y0) = ((cell.rect.x + cell.rect.w) as i32 - COUNT_DX, cell.rect.y as i32 + COUNT_DY);
        let dark = |p: &Rgba| (x0..x0 + 20).flat_map(|x| (y0..y0 + 9).map(move |y| (x, y))).filter(|&(x, y)| p.px(x as u32, y as u32)[0] < 70).count();
        assert!(dark(&img) >= 30 && dark(&pics[0]) <= 4, "{} {}", dark(&img), dark(&pics[0]));
        // 3913_panel.png with no line read: every name of two lines gets its second line, the
        // nine of them (the picked row's on blue too); the rows of one line none.
        let img = load("3913_panel.png");
        let read = read_window(&img, &mut Prices::embedded(), &mut |_: &Rgba| Some(Vec::new())).unwrap();
        let tails: Vec<u32> = read.lines.iter().filter(|l| l.text == UNREAD_TAIL).map(|l| l.y as u32).collect();
        assert_eq!(read.prices.len(), 12);
        assert_eq!(tails, [102, 134, 166, 198, 230, 358, 390, 422, 454]);
    }

    #[test]
    fn the_purchase_list_beside_the_store_gives_no_rows() {
        let mut db = Prices::embedded();
        // 894_panel.png's layout with a vending store: a piece picked into the purchase list
        // ("Fly Wing", its price and the 55 picked) at the height of a row of the store.
        let lines = real(&[
            (16.0, 82.0, 13.0, "Merchant Shop - Bandito"),
            (76.0, 111.0, 11.0, "Elunium"),
            (205.0, 109.0, 12.0, "100,000 z"),
            (265.0, 109.0, 12.0, "x3"),
            (280.0, 226.0, 12.0, "—Buying Items"),
            (76.0, 258.0, 13.0, "Fly Wing"),
            (237.0, 256.0, 10.0, "250 z"),
            (265.0, 256.0, 10.0, "x55"),
            (356.0, 255.0, 13.0, "Fly Wing"),
            (510.0, 253.0, 10.0, "250 z"),
            (545.0, 253.0, 10.0, "x55"),
            (292.0, 324.0, 11.0, "Total : 13,750 Zeny"),
            (462.0, 324.0, 12.0, "Buy"),
        ]);
        let s = parse_store(&lines, &mut db);
        let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        assert_eq!(rows, [("Elunium", 100_000, Some(3)), ("Fly Wing", 250, Some(55))], "{s:?}");
        // Without the store's own count the list's is none of the row's.
        let mut no_count = lines.clone();
        no_count[7].text = String::new();
        let s = parse_store(&no_count, &mut db);
        assert_eq!(s.rows.iter().map(|r| (r.item.as_str(), r.amount)).collect::<Vec<_>>(), [("Elunium", Some(3)), ("Fly Wing", None)]);
        assert!(s.keep.iter().any(|&i| lines[i].text.starts_with("Total")), "the list's window words stay readable");
    }

    #[test]
    fn a_count_of_three_digits_leaves_the_picture_for_the_ocr() {
        let mut img = Rgba::new(300, 60);
        img.data.fill(255);
        draw_price(&mut img, 213, 10, "13,950 Z", [255, 24, 255], None);
        let cell = price_cells(&img)[0];
        let (x, y) = ((cell.rect.x + cell.rect.w) as i32 - COUNT_DX, cell.rect.y as i32 + COUNT_DY);
        draw_count(&mut img, x, y, "200");
        // The first letter of the name under the count's last digit's right two columns.
        for yy in y..y + 9 {
            for xx in [x + 18, x + 19, x + 22] {
                let i = ((yy as u32 * 300 + xx as u32) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        let seen = std::cell::RefCell::new(Vec::new());
        let mut ocr = |pic: &Rgba| {
            seen.borrow_mut().push(pic.clone());
            Some(vec![TextLine { text: "Ub&ridecon".into(), x: 47.0, y: 15.0, w: 77.0, h: 23.0 }, TextLine { text: "13,950 z".into(), x: 213.0, y: 10.0, w: 49.0, h: 12.0 }])
        };
        let read = read_window(&img, &mut Prices::embedded(), &mut ocr).unwrap();
        assert!(read.lines.iter().any(|l| l.text == "x200"), "{:?}", read.lines);
        let pic = &seen.borrow()[0];
        // The digits went white, the letter's column right of them stayed.
        let dark = |xx: i32| (y..y + 9).filter(|&yy| pic.px(xx as u32, yy as u32)[0] < 70).count();
        assert_eq!((0..18).map(|d| dark(x + d)).sum::<usize>(), 0);
        assert_eq!(dark(x + 22), 9);
        // Counts of one or two digits stay in the picture.
        let mut two = Rgba::new(300, 60);
        two.data.fill(255);
        draw_price(&mut two, 206, 10, "150,000 Z", [0, 0, 0], None);
        let c = price_cells(&two)[0];
        draw_count(&mut two, (c.rect.x + c.rect.w) as i32 - COUNT_DX, c.rect.y as i32 + COUNT_DY, "16");
        let mut pics = Vec::new();
        let read = read_window(&two, &mut Prices::embedded(), &mut |p: &Rgba| {
            pics.push(p.clone());
            Some(Vec::new())
        })
        .unwrap();
        assert_eq!(read.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["150,000 z", "x16"]);
        assert_eq!(pics[0].data, panel_for_ocr(&two, None).data);
    }

    #[test]
    fn a_second_line_the_ocr_did_not_read() {
        let mut db = Prices::embedded();
        // Rows of 32 px with their prices; ink in the names' column as the client draws a name of
        // two lines (the first from 3 px above the price's top, the second down to 18 px below
        // it) and one of one line (2 to 11 px below).
        let mut img = Rgba::new(300, 140);
        img.data.fill(255);
        let rows = [(10u32, "13,999,999 Z", true), (42, "7,999,999 Z", false), (74, "16,000,000 Z", true)];
        let mut cells = Vec::new();
        for (y, price, _) in rows {
            draw_price(&mut img, 188, y, price, [255, 0, 0], None);
        }
        for c in price_cells(&img) {
            let wrapped = rows.iter().any(|r| r.0 == c.rect.y && r.2);
            let nx = (c.rect.x + c.rect.w) as i32 - NAME_DX;
            let dys: Vec<i32> = if wrapped { (-3..=5).chain(9..=18).collect() } else { (2..=11).collect() };
            for dy in dys {
                for x in (nx + 5..nx + 35).step_by(3) {
                    let i = (((c.rect.y as i32 + dy) as u32 * 300 + x as u32) * 4) as usize;
                    img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
                }
            }
            cells.push(c);
        }
        assert_eq!(cells.len(), 3);
        // The OCR read the first lines only, and the third row's second line.
        let ocr_lines = vec![
            TextLine { text: "+7 Nordfeld Mant".into(), x: 76.0, y: 7.0, w: 96.0, h: 11.0 },
            TextLine { text: "+7 Nordfeld Mantle".into(), x: 76.0, y: 44.0, w: 115.0, h: 11.0 },
            TextLine { text: "+7 Nordfeld Soldie".into(), x: 76.0, y: 71.0, w: 101.0, h: 11.0 },
            TextLine { text: "ris Armor".into(), x: 76.0, y: 84.0, w: 49.0, h: 11.0 },
            TextLine { text: "Buying Items".into(), x: 296.0, y: 120.0, w: 71.0, h: 12.0 },
        ];
        let read = read_window(&img, &mut Prices::embedded(), &mut |_: &Rgba| Some(ocr_lines.clone())).unwrap();
        let tails: Vec<(f32, f32)> = read.lines.iter().filter(|l| l.text == UNREAD_TAIL).map(|l| (l.x, l.y)).collect();
        assert_eq!(tails, [(80.0, 19.0)], "{:?}", read.lines);
        let s = parse_store(&read.lines, &mut db);
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert_eq!(rows, [("+7 Nordfeld Mantle", 13_999_999), ("+7 Nordfeld Mantle", 7_999_999), ("+7 Nordfeld Soldier's Armor", 16_000_000)]);
        // A whole item on the first line with more of its name below is no row: the name is
        // longer ("Elemental Converter" goes on as one of four).
        let more = real(&[(76.0, 7.0, 11.0, "Elemental Converter"), (188.0, 10.0, 12.0, "13,999 z"), (79.0, 19.0, 10.0, UNREAD_TAIL), (296.0, 120.0, 12.0, "Buying Items")]);
        let s = parse_store(&more, &mut db);
        assert!(s.rows.is_empty() && s.priced == 1, "{s:?}");
        // So is a short name: too many items start with it.
        let short = real(&[(76.0, 7.0, 11.0, "Elun"), (188.0, 10.0, 12.0, "13,999 z"), (79.0, 19.0, 10.0, UNREAD_TAIL), (296.0, 120.0, 12.0, "Buying Items")]);
        assert!(parse_store(&short, &mut db).rows.is_empty());
    }

    #[test]
    fn the_merchant_from_the_title_bar_read_on_its_own() {
        // A window with a price: the part above it is read once more; the merchant's title from
        // that read takes the place of what the read of the window made of the title bar.
        let mut img = Rgba::new(300, 120);
        img.data.fill(255);
        draw_price(&mut img, 206, 60, "150,000 Z", [0, 0, 255], None);
        let mut reads = vec![
            vec![
                TextLine { text: "op andito -".into(), x: 81.0, y: 20.0, w: 91.0, h: 13.0 },
                TextLine { text: "Merc ant".into(), x: 12.0, y: 22.0, w: 51.0, h: 11.0 },
                TextLine { text: "Driller Card".into(), x: 76.0, y: 62.0, w: 57.0, h: 11.0 },
                TextLine { text: "150,000 z".into(), x: 206.0, y: 60.0, w: 56.0, h: 12.0 },
            ],
            vec![TextLine { text: "Merchant Shop - Bandito".into(), x: 16.0, y: 20.0, w: 149.0, h: 13.0 }],
        ];
        let mut heights = Vec::new();
        let read = read_window(&img, &mut Prices::embedded(), &mut |p: &Rgba| {
            heights.push(p.h);
            Some(reads.remove(0))
        })
        .unwrap();
        assert_eq!(heights, [120, 54], "the title above the price, 6 px off it");
        let texts: Vec<&str> = read.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["Driller Card", "150,000 z", "Merchant Shop - Bandito"]);
        assert_eq!(read.title.map(|t| t.1.len()), Some(1));
        // A title read that names nobody changes nothing.
        let mut lines = vec![TextLine { text: "Merchant Shop—Bandito".into(), x: 16.0, y: 20.0, w: 140.0, h: 13.0 }];
        with_title(&mut lines, &[TextLine { text: "1 1]".into(), x: 200.0, y: 20.0, w: 18.0, h: 12.0 }]);
        assert_eq!(lines[0].text, "Merchant Shop—Bandito");
    }

    #[test]
    fn the_title_bar_is_read_again_only_over_rows_of_another_players_store() {
        let mut db = Prices::embedded();
        let mut img = Rgba::new(300, 120);
        img.data.fill(255);
        draw_price(&mut img, 206, 60, "150,000 Z", [0, 0, 255], None);
        let price = TextLine { text: "150,000 z".into(), x: 206.0, y: 60.0, w: 56.0, h: 12.0 };
        let reads = |first: &[(f32, f32, &str)], db: &mut Prices| {
            let mut lines: Vec<TextLine> = first.iter().map(|&(x, y, t)| TextLine { text: t.into(), x, y, w: 7.0 * t.len() as f32, h: 11.0 }).collect();
            lines.push(price.clone());
            let mut n = 0;
            read_window(&img, db, &mut |_: &Rgba| {
                n += 1;
                Some(if n == 1 { lines.clone() } else { Vec::new() })
            })
            .unwrap();
            n
        };
        // Another player's store: the title once more.
        assert_eq!(reads(&[(12.0, 22.0, "Merc ant"), (76.0, 62.0, "Driller Card")], &mut db), 2);
        // An NPC's shop and the player's own store name nobody in their titles.
        assert_eq!(reads(&[(16.0, 22.0, "Shop Items"), (76.0, 62.0, "Driller Card")], &mut db), 1);
        assert_eq!(reads(&[(16.0, 22.0, "Shop Name"), (76.0, 62.0, "Driller Card"), (200.0, 100.0, "Open Shop")], &mut db), 1);
        // The inventory's zeny are no row of a store, nor is a price without a known item.
        assert_eq!(reads(&[(20.0, 5.0, "Inventory"), (150.0, 62.0, "Zeny")], &mut db), 1);
        assert_eq!(reads(&[(76.0, 62.0, "Qwxzy Gizmo")], &mut db), 1);
    }

    #[test]
    fn a_buying_store_as_read_window_reads_it() {
        // No capture of another player's buying store yet (the "Buying Items" of the market walk
        // are the purchase lists of vending windows): its read with the rows of a vending window
        // and the amounts it wants written in them. Nothing is drawn over the icons and every name
        // has one line: no count and no second line come from the pixels; the merchant comes from
        // the title read on its own.
        let mut db = Prices::embedded();
        let mut img = Rgba::new(300, 140);
        img.data.fill(255);
        draw_price(&mut img, 213, 60, "95,000 Z", [0, 0, 255], None);
        draw_price(&mut img, 220, 92, "8,000 Z", [255, 0, 0], None);
        assert_eq!(price_cells(&img).len(), 2);
        let mut reads = vec![
            vec![
                TextLine { text: "Buyin Stor".into(), x: 12.0, y: 22.0, w: 60.0, h: 11.0 },
                TextLine { text: "Elunium".into(), x: 76.0, y: 62.0, w: 44.0, h: 11.0 },
                TextLine { text: "10".into(), x: 180.0, y: 62.0, w: 12.0, h: 11.0 },
                TextLine { text: "95,000 z".into(), x: 213.0, y: 60.0, w: 49.0, h: 12.0 },
                TextLine { text: "Poring Card".into(), x: 76.0, y: 94.0, w: 62.0, h: 11.0 },
                TextLine { text: "1".into(), x: 184.0, y: 94.0, w: 5.0, h: 11.0 },
                TextLine { text: "8,000 z".into(), x: 220.0, y: 92.0, w: 42.0, h: 12.0 },
                TextLine { text: "Sell".into(), x: 200.0, y: 120.0, w: 24.0, h: 12.0 },
            ],
            vec![TextLine { text: "Buying Store - Testkaeufer".into(), x: 16.0, y: 20.0, w: 160.0, h: 13.0 }],
        ];
        let read = read_window(&img, &mut db, &mut |_: &Rgba| Some(reads.remove(0))).unwrap();
        assert!(reads.is_empty(), "the title was read once more");
        assert!(!read.lines.iter().any(|l| l.text.starts_with('x') || l.text == UNREAD_TAIL), "{:?}", read.lines);
        let s = parse_store(&read.lines, &mut db);
        assert_eq!((s.kind, s.merchant.as_deref()), (Some(StoreKind::Buying), Some("Testkaeufer")));
        let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        assert_eq!(rows, [("Elunium", 95_000, Some(10)), ("Poring Card", 8_000, Some(1))]);
        // A name wrapped over two lines there: one row with the store's amount; the second line
        // not read at all ("on", see `with_unread_tails`) the same.
        let wrapped = |second: &str| {
            real(&[
                (16.0, 20.0, 13.0, "Buying Store - Testkaeufer"),
                (76.0, 62.0, 11.0, "Concentration Poti"),
                (180.0, 64.0, 11.0, "50"),
                (213.0, 62.0, 12.0, "1,200 z"),
                (76.0, 75.0, 11.0, second),
                (76.0, 94.0, 11.0, "Elunium"),
                (180.0, 94.0, 11.0, "10"),
                (206.0, 92.0, 12.0, "95,000 z"),
            ])
        };
        for second in ["on", UNREAD_TAIL] {
            let s = parse_store(&wrapped(second), &mut db);
            let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
            assert_eq!(s.kind, Some(StoreKind::Buying));
            assert_eq!(rows, [("Concentration Potion", 1_200, Some(50)), ("Elunium", 95_000, Some(10))], "{second}");
        }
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

    /// A capture of the market walk (`fixtures/market/<stem>_panel.png`) and the lines the
    /// tracker's OCR gave for it (`<stem>_panel.txt`, "x y w h | text").
    fn capture(stem: &str) -> (Rgba, Vec<TextLine>) {
        let dir = crate::testdata::path().join("market");
        let img = crate::imageops::load_png_rgba(&dir.join(format!("{stem}_panel.png"))).unwrap();
        let text = std::fs::read_to_string(dir.join(format!("{stem}_panel.txt"))).unwrap();
        let lines = text
            .lines()
            .filter_map(|l| {
                let (pos, t) = l.split_once(" | ")?;
                let n: Vec<f32> = pos.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                (n.len() == 4).then(|| TextLine { text: t.to_string(), x: n[0], y: n[1], w: n[2], h: n[3] })
            })
            .collect();
        (img, lines)
    }

    #[test]
    fn the_window_of_the_equipped_piece_is_left_out() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // 36695_panel.png: the character's Nordium Plate (blue, "Equipped") left of the
        // Nordfeld Soldier's Armor on offer. Its lines, options and all, are no part of the read.
        let (img, mut lines) = capture("36695");
        // The window below its title bar and its three boxes (two options, the slots).
        let areas = equipped_areas(&img);
        assert_eq!(areas, [Rect { x: 9, y: 44, w: 272, h: 420 }]);
        lines.retain(|l| !on_equipped(&img, &areas, l));
        // Of the left window only what stands on its title bar's white is left.
        assert!(!lines.iter().any(|l| l.x < 285.0 && l.y > 45.0), "{lines:?}");
        assert!(!lines.iter().any(|l| l.text == "MHP +217" || l.text == "FLEE +13" || l.text.starts_with("Plate Armor imbued")), "{lines:?}");
        assert!(lines.iter().any(|l| l.text == "MSP +40/0") && lines.iter().any(|l| l.text == "Type : Armor"));
        let info = parse_item_info(&lines, &mut db).expect("the armor on offer");
        assert_eq!(info.item, "Nordfeld Soldier's Armor");
        assert_eq!(info.affixes, ["MSP +4%", "SP Recovery Rate +45%", "Damage Taken from Brute Monsters -3%"]);
        // 39865_panel.png: the equipped piece's window alone is no item window on offer.
        let (img, mut lines) = capture("39865");
        let areas = equipped_areas(&img);
        assert_eq!(areas, [Rect { x: 26, y: 44, w: 272, h: 420 }]);
        lines.retain(|l| !on_equipped(&img, &areas, l));
        assert_eq!(parse_item_info(&lines, &mut db), None, "{lines:?}");
        // A store window (21550_panel.png) loses nothing.
        let (img, lines) = capture("21550");
        assert!(equipped_areas(&img).is_empty());
        assert!(!lines.iter().any(|l| on_equipped(&img, &[Rect { x: 0, y: 0, w: img.w, h: img.h }], l)));
    }

    #[test]
    fn the_shop_searchs_highlighted_row_is_no_equipped_window() {
        crate::skip_without_fixtures!();
        // 3816 and 3885_panel.png: the Shop Search draws its highlighted row (y 447 to 471) in
        // the blue of an equipped piece's window. The read of the window keeps all of it, the
        // price from the pixels too.
        for stem in ["3816", "3885"] {
            let (img, lines) = capture(stem);
            assert!(equipped_areas(&img).is_empty(), "{stem}");
            let first = std::cell::Cell::new(true);
            let mut ocr = |_: &Rgba| Some(if first.replace(false) { lines.clone() } else { Vec::new() });
            let read = read_window(&img, &mut Prices::embedded(), &mut ocr).expect("a read");
            let row = |ls: &[TextLine]| ls.iter().filter(|l| (447.0..=471.0).contains(&(l.y + l.h / 2.0)) && l.x > 430.0).map(|l| l.text.clone()).collect::<Vec<_>>();
            let kept = row(&read.lines);
            assert!(row(&lines).iter().all(|t| kept.contains(t)), "{stem}: {kept:?}");
            assert!(kept.iter().any(|t| t == "19,999,999 z"), "{stem}: {kept:?}");
        }
    }

    #[test]
    fn only_a_window_of_the_blue_is_an_equipped_piece() {
        // A picture with an equipped piece's window (its body with a hole of text, two option
        // boxes under it) and a row of the same blue elsewhere, as the Shop Search highlights one.
        fn fill(img: &mut Rgba, x0: u32, y0: u32, w: u32, h: u32, c: [u8; 3]) {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let i = ((y * img.w + x) * 4) as usize;
                    img.data[i..i + 3].copy_from_slice(&c);
                }
            }
        }
        let mut img = Rgba::new(900, 500);
        img.data.fill(255);
        fill(&mut img, 10, 40, 272, 300, EQUIPPED);
        fill(&mut img, 100, 60, 120, 12, [0, 0, 0]);
        fill(&mut img, 10, 349, 272, 21, EQUIPPED);
        fill(&mut img, 10, 378, 272, 21, EQUIPPED);
        fill(&mut img, 440, 447, 430, 25, EQUIPPED);
        let areas = equipped_areas(&img);
        assert_eq!(areas, [Rect { x: 10, y: 40, w: 272, h: 359 }]);
        let line = |x: f32, y: f32| TextLine { text: "MHP +217".into(), x, y, w: 56.0, h: 12.0 };
        assert!(on_equipped(&img, &areas, &line(20.0, 353.0)), "an option box of the window");
        assert!(on_equipped(&img, &areas, &line(20.0, 382.0)), "the second box");
        assert!(!on_equipped(&img, &areas, &line(500.0, 453.0)), "the highlighted row");
        assert!(!on_equipped(&img, &areas, &line(20.0, 420.0)), "white under the boxes");
        // A box further down than 15 px from the last is no part of it.
        fill(&mut img, 10, 420, 272, 21, EQUIPPED);
        assert_eq!(equipped_areas(&img), areas);
    }

    #[test]
    fn the_option_boxes_from_the_pixels() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // 19143_panel.png: three option boxes (the second two rows high) and the slots' box under
        // the window of a +7 Nordium Plate; the window itself is no small box.
        let (img, lines) = capture("19143");
        let boxes = small_boxes(&img);
        let at = |y: u32, h: u32| Rect { x: 130, y, w: 272, h };
        assert_eq!(boxes, [at(437, 21), at(466, 36), at(510, 21), at(539, 21)]);
        // The window's read missed "MHP +307"; the read of the boxes alone (in the picture made of
        // them: 15 px of white left of them, 14 px above) has it.
        let mut reads = 0;
        let mut again = |pic: &Rgba| {
            reads += 1;
            assert_eq!((pic.w, pic.h), (302, 151));
            let l = |x: f32, y: f32, t: &str| TextLine { text: t.into(), x: x - 130.0 + 15.0, y: y - 437.0 + 14.0, w: 7.0 * t.len() as f32, h: 12.0 };
            Some(vec![l(138.0, 440.0, "MHP +307"), l(138.0, 469.0, "Physical Damage Taken from Neutral Enemies"), l(138.0, 484.0, "-8%"), l(138.0, 513.0, "Damage Taken from Formless Monsters -3%")])
        };
        let mut read = lines.clone();
        read_option_boxes(&img, &mut read, &mut again);
        assert_eq!(reads, 1, "one read more, for all boxes");
        let info = parse_item_info(&read, &mut db).expect("the plate's item window");
        assert_eq!(info.item, "+7 Nordium Plate");
        assert_eq!(info.affixes, ["MHP +307", "Physical Damage Taken from Neutral Enemies -8%", "Damage Taken from Formless Monsters -3%"]);
        // Two reads that differ: neither is sure, the box gives no option.
        let mut differ = |_: &Rgba| Some(vec![TextLine { text: "Damage Taken from Formless Monsters -8%".into(), x: 23.0, y: 90.0, w: 240.0, h: 12.0 }]);
        let mut read = lines.clone();
        read_option_boxes(&img, &mut read, &mut differ);
        assert_eq!(parse_item_info(&read, &mut db).unwrap().affixes, ["Physical Damage Taken from Neutral Enemies -8%"]);
        // A read that lost the "%" differs from one that has it: no option either (a read without
        // the "%" counts as a read, not as nothing).
        let mut lost = |_: &Rgba| {
            let l = |y: f32, t: &str| TextLine { text: t.into(), x: 23.0, y: y - 437.0 + 14.0, w: 7.0 * t.len() as f32, h: 12.0 };
            Some(vec![l(440.0, "MHP +307"), l(469.0, "Physical Damage Taken from Neutral Enemies"), l(484.0, "-8"), l(513.0, "Damage Taken from Formless Monsters -3%")])
        };
        let mut read = lines.clone();
        read_option_boxes(&img, &mut read, &mut lost);
        assert_eq!(parse_item_info(&read, &mut db).unwrap().affixes, ["MHP +307", "Damage Taken from Formless Monsters -3%"]);
        // Both reads without it: the option as read is no option.
        let mut lost_twice = |_: &Rgba| Some(vec![TextLine { text: "Damage Taken from Formless Monsters -3".into(), x: 23.0, y: 90.0, w: 240.0, h: 12.0 }]);
        let mut read: Vec<TextLine> = lines.iter().map(|l| TextLine { text: l.text.replace("Monsters -3%", "Monsters -3"), ..l.clone() }).collect();
        assert!(read.iter().any(|l| l.text.ends_with("Formless Monsters -3")), "{read:?}");
        read_option_boxes(&img, &mut read, &mut lost_twice);
        assert_eq!(parse_item_info(&read, &mut db).unwrap().affixes, ["Physical Damage Taken from Neutral Enemies -8%"]);
        // No item window, no read more.
        let mut none = |_: &Rgba| -> Option<Vec<TextLine>> { panic!("no item window here") };
        let (store, mut l) = capture("21550");
        read_option_boxes(&store, &mut l, &mut none);
    }

    #[test]
    fn a_wrapped_option_whose_second_row_was_lost_is_none() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // 14248_panel.png: "Damage Taken from Demi-Human Monsters -7" and, on a second row of its
        // box, "%": both reads lost the "%". The box is two rows high, the text one: no option.
        let (img, lines) = capture("14248");
        let mut same = |_: &Rgba| Some(vec![TextLine { text: "Damage Taken from Demi-Human Monsters -7".into(), x: 23.0, y: 74.0, w: 252.0, h: 13.0 }]);
        let mut read = lines.clone();
        read_option_boxes(&img, &mut read, &mut same);
        let info = parse_item_info(&read, &mut db).expect("the muffler's item window");
        assert_eq!(info.item, "+7 Muffler", "its title read \"+7 Muffer\"");
        assert_eq!(info.affixes, ["MHP +227", "FLEE +11"]);
    }

    #[test]
    fn a_two_row_box_read_as_one_row() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // 4622_panel.png: "Magical Damage Taken from Earth Enemies -1" over "0%"; both reads lost
        // the "0%". The box once more as one row (16 px high in its picture) gives "-10%".
        let (img, lines) = capture("4622");
        let mut read = |whole: &'static str| {
            let mut pictures = Vec::new();
            let mut read = lines.clone();
            read_option_boxes(&img, &mut read, &mut |pic: &Rgba| {
                pictures.push((pic.w, pic.h));
                Some(if pic.h == 16 + 28 { vec![TextLine { text: whole.into(), x: 15.0, y: 17.0, w: 268.0, h: 13.0 }] } else { Vec::new() })
            });
            let info = parse_item_info(&read, &mut db).expect("the mantle's item window");
            (info.affixes, pictures)
        };
        let (affixes, pictures) = read("Magical Damage Taken from Earth Enemies -10%");
        assert_eq!(affixes, ["MHP +3%", "Magical Damage Taken from Earth Enemies -10%", "MHP +230"]);
        assert_eq!(pictures.len(), 2, "the boxes, then the one box as one row: {pictures:?}");
        assert!(pictures[1].0 > 280 && pictures[1].0 < 320, "the two rows' text side by side: {pictures:?}");
        // What does not start with the first row as read, or has no option's shape, gives none.
        for whole in ["Magical Damage Taken from Earth Enemies -73/0", "Magical Damage Taken from Water Enemies -10%", "Magical Damage Taken from Earth Enemies -1"] {
            assert_eq!(read(whole).0, ["MHP +3%", "MHP +230"], "{whole}");
        }
    }

    #[test]
    fn a_two_row_box_whose_percent_reads_as_zero_slash_o() {
        crate::skip_without_fixtures!();
        // 18236_panel.png: "Physical Damage to Demi-Human Monsters +8" over "%", the "%" lost by
        // both reads (as the OCR read them); the box once more as one row reads "+80/o".
        let (img, lines) = capture("18236");
        let mut read = lines.clone();
        read_option_boxes(&img, &mut read, &mut |pic: &Rgba| {
            let l = |y: f32, t: &str| TextLine { text: t.into(), x: 23.0, y, w: 7.0 * t.len() as f32, h: 10.0 };
            Some(if pic.h == 16 + 28 { vec![TextLine { h: 13.0, ..l(17.0, "Physical Damage to Demi-Human Monsters +80/o") }] } else { vec![l(18.0, "ATK +23"), l(47.0, "FLEE +20"), TextLine { h: 13.0, ..l(76.0, "Physical Damage to Demi-Human Monsters +8") }] })
        });
        let title = read.iter().find(|l| l.text.starts_with("+7 Double")).expect("the title").clone();
        assert_eq!(piece_options(&read, &title), ["ATK +23", "FLEE +20", "Physical Damage to Demi-Human Monsters +8%"]);
        // "o/o" or "0/x" are no "%".
        for whole in ["Physical Damage to Demi-Human Monsters +8o/o", "Physical Damage to Demi-Human Monsters +80/x"] {
            let mut read = lines.clone();
            read_option_boxes(&img, &mut read, &mut |pic: &Rgba| Some(if pic.h == 16 + 28 { vec![TextLine { text: whole.into(), x: 23.0, y: 17.0, w: 261.0, h: 13.0 }] } else { Vec::new() }));
            assert_eq!(piece_options(&read, &title), ["ATK +23", "FLEE +20"], "{whole}");
        }
    }

    #[test]
    fn options_over_two_rows_split_and_with_their_percent_misread() {
        let join = |r: &[&[(f32, &str)]]| {
            let rows: Vec<Vec<TextLine>> = r.iter().enumerate().map(|(i, row)| row.iter().map(|&(x, t)| TextLine { text: t.into(), x, y: 15.0 * i as f32, w: 6.0 * t.len() as f32, h: 12.0 }).collect()).collect();
            let refs: Vec<Vec<&TextLine>> = rows.iter().map(|r| r.iter().collect()).collect();
            join_option(&refs)
        };
        // Wrapped before the value (19143), inside it (4622), split at a gap on one row (20350).
        assert_eq!(join(&[&[(0.0, "Physical Damage Taken from Neutral Enemies")], &[(0.0, "-8%")]]).as_deref(), Some("Physical Damage Taken from Neutral Enemies -8%"));
        assert_eq!(join(&[&[(0.0, "Magical Damage Taken from Earth Enemies -1")], &[(0.0, "0%")]]).as_deref(), Some("Magical Damage Taken from Earth Enemies -10%"));
        assert_eq!(join(&[&[(0.0, "Damage Taken from Angel Monsters"), (203.0, "-7%")]]).as_deref(), Some("Damage Taken from Angel Monsters -7%"));
        // "%" read as "0/0" (28859, 36695): MSP +5%, SP Recovery Rate +39%.
        assert_eq!(join(&[&[(0.0, "MSP +50/0")]]).as_deref(), Some("MSP +5%"));
        assert_eq!(join(&[&[(0.0, "SP Recovery Rate +390/0")]]).as_deref(), Some("SP Recovery Rate +39%"));
        // Or as "0/o", wrapped to a row of its own (18236).
        assert_eq!(join(&[&[(0.0, "Physical Damage to Demi-Human Monsters +8")], &[(0.0, "0/o")]]).as_deref(), Some("Physical Damage to Demi-Human Monsters +8%"));
        assert_eq!(join(&[&[(0.0, "MSP +5o/o")]]), None);
        assert_eq!(join(&[&[(0.0, "ASPD +14% (After Attack Delay Reduction)")]]).as_deref(), Some("ASPD +14% (After Attack Delay Reduction)"));
        // Named enchantments in a box, as the game spells them.
        assert_eq!(join(&[&[(0.0, "Fighting Spirlt Lv.4")]]).as_deref(), Some("Fighting Spirit Lv.4"));
        // No options for sure: a word broken over two rows, half a read, a description's line.
        assert_eq!(join(&[&[(0.0, "Physical Damage Taken from Neutral Ene")], &[(0.0, "mies -8%")]]), None);
        assert_eq!(join(&[&[(0.0, "MSP")]]), None);
        assert_eq!(join(&[&[(0.0, "+40/0")]]), None);
        assert_eq!(join(&[&[(0.0, "ATK +2.")]]), None);
        assert_eq!(join(&[&[(0.0, "DEF : 15")]]), None);
        assert_eq!(join(&[&[(0.0, "MHP +2l9")]]), None);
        // An option in percent without its "%": the read lost it (14248: "-7" and, on a second
        // row, "%"). Options that may be either keep the number as read.
        assert_eq!(join(&[&[(0.0, "Damage Taken from Demi-Human Monsters -7")]]), None);
        assert_eq!(join(&[&[(0.0, "Damage Taken from Demi-Human Monsters -7")], &[(0.0, "%")]]).as_deref(), Some("Damage Taken from Demi-Human Monsters -7%"));
        assert_eq!(join(&[&[(0.0, "Physical Damage to Angel Monsters +5")]]), None);
        assert_eq!(join(&[&[(0.0, "SP Recovery Rate +39")]]), None);
        assert_eq!(join(&[&[(0.0, "Item Healing Received +7")]]), None);
        assert_eq!(join(&[&[(0.0, "MHP +230")]]).as_deref(), Some("MHP +230"));
        assert_eq!(join(&[&[(0.0, "MSP +40")]]).as_deref(), Some("MSP +40"));
        assert_eq!(join(&[&[(0.0, "ASPD +1")]]).as_deref(), Some("ASPD +1"));
        // In an item window: a row split in two, both pieces in the column of the boxes, the
        // right one first in the read.
        let mut db = Prices::embedded();
        let mut lines = real(&[(168.0, 46.0, 11.0, "Hill Patrol Boots"), (172.0, 143.0, 12.0, "Type : Shoes"), (122.0, 368.0, 10.0, "+219"), (90.0, 368.0, 10.0, "MHP")]);
        lines[3].w = 24.0;
        assert_eq!(parse_item_info(&lines, &mut db).unwrap().affixes, ["MHP +219"]);
    }

    #[test]
    fn titles_cut_short_tagged_or_one_letter_off() {
        let mut db = Prices::embedded();
        let mut item = |t: &str, w: f32| title_piece(&TextLine { text: t.into(), x: 168.0, y: 126.0, w, h: 13.0 }, &mut db).map(|p| p.0);
        // 12084_panel.png: "+9 Double Kingbird Gakkung B..." with the "B..." lost, 155 px wide.
        assert_eq!(item("+9 Double Kingbird Gakkung", 155.0).as_deref(), Some("+9 Gakkung Bow"));
        // 28995 and 4541_panel.png: costumes cut short, two items each start so (the "(Bound)"
        // ones); the plain helm and cap are other items.
        assert_eq!(item("[Costume] Nordfeld Platinum", 157.0), None);
        assert_eq!(item("[Costume] Monochrome Cap", 156.0), None);
        assert_eq!(item("[Costume] Monochrome Cap", 120.0).as_deref(), Some("Costume Monochrome Cap"), "as the price table spells it");
        // 14248_panel.png: "+7 Muffer".
        assert_eq!(item("+7 Muffer", 56.0).as_deref(), Some("+7 Muffler"));
        assert_eq!(item("Nordfeld Soldier's Armor", 131.0).as_deref(), Some("Nordfeld Soldier's Armor"));
        assert_eq!(item("+7 Nordfeld Soldier's Armor", 150.0).as_deref(), Some("+7 Nordfeld Soldier's Armor"));
    }

    #[test]
    fn the_description_under_an_item_windows_title() {
        // As in 18236_panel.txt (its text made up): the lines in the column of the "Type" line
        // from under the title down, with the grey values right of them; the status window left
        // of it and the option boxes below are no part of it.
        let mut lines = real(&[
            (584.0, 30.0, 13.0, "+7 Double Bloody Fatal Boulde,.."),
            (588.0, 53.0, 13.0, "A plain test text"),
            (588.0, 72.0, 13.0, "for this window, three rows"),
            (588.0, 91.0, 11.0, "long."),
            (588.0, 128.0, 12.0, "Type : Daguer"),
            (588.0, 164.0, 13.0, "Weight :"),
            (640.0, 165.0, 9.0, "713"),
            (437.0, 165.0, 9.0, "Str"),
            (588.0, 202.0, 13.0, "Required Level :"),
            (681.0, 203.0, 9.0, "12"),
            (588.0, 278.0, 10.0, "Merchant Class"),
            (506.0, 345.0, 13.0, "ATK +23"),
            (588.0, 520.0, 13.0, "Another window"),
        ]);
        lines[5].w = 47.0;
        lines[8].w = 87.0;
        let (title, t) = (lines[0].clone(), lines[4].clone());
        assert_eq!(description_lines(&lines, &t, &title), ["A plain test text", "for this window, three rows", "long.", "Type : Daguer", "Weight : 713", "Required Level : 12", "Merchant Class"]);
        // Nothing right under the title: no description of it.
        let far = TextLine { y: 0.0, ..title };
        assert!(description_lines(&lines, &t, &far).is_empty());
    }

    /// The rows of a text of the client as an item window shows them: at most 30 signs a row, no
    /// rules, without colours.
    fn window_rows(text: &crate::itemdesc::Text) -> Vec<String> {
        let mut rows = Vec::new();
        for l in text.lines.iter().filter(|l| !crate::itemdesc::is_rule(l)) {
            let mut row = String::new();
            for w in crate::itemdesc::plain(l).split_whitespace() {
                if !row.is_empty() && row.chars().count() + 1 + w.chars().count() > 30 {
                    rows.push(std::mem::take(&mut row));
                }
                if !row.is_empty() {
                    row.push(' ');
                }
                row.push_str(w);
            }
            if !row.is_empty() {
                rows.push(row);
            }
        }
        rows
    }

    /// With the test data and the game installed: item windows whose title names no item by
    /// itself, named by their description (`piece_by_description`). The texts come from the
    /// client and the captures, none is kept here.
    #[test]
    fn item_windows_named_by_their_description() {
        crate::skip_without_fixtures!();
        let Some(d) = crate::itemdesc::all_descriptions(std::time::Duration::from_secs(30)) else {
            eprintln!("übersprungen: kein Spielclient für die Itembeschreibungen");
            return;
        };
        let mut db = Prices::embedded();
        // 18236_panel.png: "+7 Double Bloody Fatal Boulde..." cut before the item; the
        // description is the Stiletto's.
        let (_, lines) = capture("18236");
        let info = parse_item_info(&lines, &mut db).expect("the dagger's item window");
        assert_eq!(info.item, "+7 Stiletto");
        assert_eq!(info.cards, ["Hydra Card", "Hydra Card", "Boulder Dwarf Captain Card"]);
        assert_eq!(info.affixes, ["ATK +23", "FLEE +20"]);
        // 28995 and 4541_panel.png: costumes cut short, each the start of the costume and its
        // bound twin of the same text: the tradable costume.
        let (_, lines) = capture("28995");
        assert_eq!(parse_item_info(&lines, &mut db).map(|i| i.item).as_deref(), Some("[Costume] Nordfeld Platinum Helm"));
        let (_, lines) = capture("4541");
        assert_eq!(parse_item_info(&lines, &mut db).map(|i| i.item).as_deref(), Some("Costume Monochrome Cap"), "as the price table spells it");
        // Without its description, or with another one under it, the dagger stays unnamed.
        let (_, lines) = capture("18236");
        let bare: Vec<TextLine> = lines.iter().filter(|l| l.x != 588.0 || l.text.starts_with("Type")).cloned().collect();
        assert_eq!(parse_item_info(&bare, &mut db), None);
        // The text's rows above the "Type" line made up: no item's text.
        let type_y = lines.iter().find(|l| l.x == 588.0 && l.text.starts_with("Type")).expect("the Type line").y;
        let mut made_up = ["A dagger of the moon and the", "stars, older than the world,", "kept by no one."].into_iter();
        let unknown: Vec<TextLine> = lines.iter().map(|l| if l.x == 588.0 && l.y < type_y { TextLine { text: made_up.next().unwrap_or("").into(), ..l.clone() } } else { l.clone() }).collect();
        assert_eq!(parse_item_info(&unknown, &mut db), None);
        // A title that is not cut short names its item itself or nothing.
        let narrow: Vec<TextLine> = lines.iter().map(|l| if l.text.starts_with("+7 Double") { TextLine { w: 120.0, ..l.clone() } } else { l.clone() }).collect();
        assert_eq!(parse_item_info(&narrow, &mut db), None);
        // The window as the client draws it, one line every 19 px under the title: each text of
        // the Stiletto names it.
        let window = |text: &crate::itemdesc::Text| {
            let mut ls = vec![TextLine { text: "+7 Double Bloody Fatal Boulde".into(), x: 584.0, y: 30.0, w: 178.0, h: 13.0 }];
            ls.extend(window_rows(text).into_iter().enumerate().map(|(i, t)| TextLine { text: t, x: 588.0, y: 53.0 + 19.0 * i as f32, w: 150.0, h: 13.0 }));
            ls
        };
        for t in &d.get("Stiletto").expect("Stiletto").texts {
            assert_eq!(parse_item_info(&window(t), &mut db).map(|i| i.item).as_deref(), Some("+7 Stiletto"), "{t:?}");
        }
        // The "★ Stiletto" (the Stiletto's text, lines of bonuses, more classes): the market's
        // name of it is the Stiletto's, so none.
        let star = window(&d.get("★ Stiletto").expect("★ Stiletto").texts[0]);
        let t = star.iter().find(|l| l.text.starts_with("Type")).expect("the Type line");
        let shown = description_lines(&star, t, &star[0]);
        assert_eq!(d.identify(&shown.iter().map(String::as_str).collect::<Vec<_>>(), "", 3).map(|i| i.name.clone()).as_deref(), Some("★ Stiletto"));
        assert_eq!(parse_item_info(&star, &mut db), None);
    }

    #[test]
    fn a_cards_window_is_no_item_window() {
        let mut db = Prices::embedded();
        // 39662_panel.png: a card's description has a "Type : Card" line and stat lines like options.
        let card = real(&[
            (88.0, 30.0, 13.0, "Novice Poring Card"),
            (92.0, 53.0, 10.0, "LUK +1."),
            (92.0, 71.0, 13.0, "When equipped With Criatura"),
            (92.0, 145.0, 13.0, "Type : Card"),
            (92.0, 164.0, 13.0, "Equipped on : Helrnet"),
            (92.0, 183.0, 13.0, "Weight :"),
        ]);
        assert_eq!(parse_item_info(&card, &mut db), None);
        let mut apart = card.clone();
        apart[3] = TextLine { text: "Type :".into(), x: 92.0, y: 145.0, w: 40.0, h: 13.0 };
        apart.push(TextLine { text: "Card".into(), x: 135.0, y: 145.0, w: 28.0, h: 13.0 });
        assert_eq!(parse_item_info(&apart, &mut db), None);
    }

    #[test]
    fn enchantment_windows() {
        // 10001_panel.png: beside the Shop Search, as the OCR read it (shop names replaced).
        let lines = real(&[
            (368.0, 17.0, 13.0, "O Shop Search"),
            (419.0, 173.0, 10.0, "Shop A"),
            (184.0, 186.0, 11.0, "Merchant's Essence Lv. 1"),
            (188.0, 209.0, 13.0, "For every 1 level of Discount,"),
            (188.0, 228.0, 10.0, "ATK +2."),
            (188.0, 246.0, 13.0, "For every 2 levels of"),
        ]);
        assert_eq!(parse_enchant_window(&lines), Some("Merchant's Essence Lv.1"));
        // 19926_panel.png: "Lv, 1", a description of two rows.
        let lines = real(&[(370.0, 266.0, 11.0, "Swordsman's Essence Lv, 1"), (374.0, 289.0, 13.0, "Reduces SP cost of Magnum"), (374.0, 308.0, 13.0, "Break by 10.")]);
        assert_eq!(parse_enchant_window(&lines), Some("Swordsman's Essence Lv.1"));
        // An enchantment's name in another window: "Critical" of the status window (1091),
        // an option box, an item window's title (it has a "Type" line), a shop's name in the
        // Shop Search's list with the next shop's name under it (3755, shop names replaced: a
        // player may name a shop like an enchantment).
        let status = real(&[(107.0, 72.0, 9.0, "Critical"), (108.0, 85.0, 9.0, "Status Point"), (108.0, 101.0, 9.0, "Guild")]);
        assert_eq!(parse_enchant_window(&status), None);
        let boxes = real(&[(90.0, 312.0, 10.0, "STR +3"), (90.0, 341.0, 10.0, "FLEE +11")]);
        assert_eq!(parse_enchant_window(&boxes), None);
        let item = real(&[(168.0, 46.0, 11.0, "Fighting Spirit Lv.4"), (172.0, 69.0, 13.0, "An enchantment that"), (172.0, 88.0, 13.0, "raises the ATK"), (172.0, 143.0, 12.0, "Type : Card")]);
        assert_eq!(parse_enchant_window(&item), None);
        let shop = real(&[(419.0, 348.0, 11.0, "Archer's Essence Lv.1"), (419.0, 373.0, 11.0, "Shop B")]);
        assert_eq!(enchant(&shop[0].text), Some("Archer's Essence Lv.1"));
        assert_eq!(parse_enchant_window(&shop), None);
    }

    /// An OCR that gives `reads` one after the other, one per picture read.
    fn reads_in_turn(reads: Vec<Vec<TextLine>>) -> impl FnMut(&Rgba) -> Option<Vec<TextLine>> {
        let reads = std::cell::RefCell::new(reads);
        move |_: &Rgba| Some(reads.borrow_mut().remove(0))
    }

    /// A store with a Nordfeld Soldier's Armor as its list shows it (`armor`, the refine in front
    /// as the client draws it: "+7 Nordfeld Soldier's Armor") and an Elunium.
    fn armor_store(armor: &str) -> Vec<TextLine> {
        window(&[&[("Merchant Shop - Bandito", 20.0)], &[(armor, 20.0), ("1,150,000 z", 200.0)], &[("Elunium", 20.0), ("80,000 z", 200.0)], &[("Buying Items", 250.0)]])
    }

    /// The item window of a piece: its title, a description and the boxes of its options.
    fn piece_window(title: &str, options: &[&str]) -> Vec<TextLine> {
        let mut l = real(&[(168.0, 46.0, 11.0, title), (172.0, 69.0, 13.0, "Armor for Soldiers made by a"), (172.0, 143.0, 12.0, "Type : Armor"), (172.0, 179.0, 13.0, "Weight :")]);
        l.extend(options.iter().enumerate().map(|(i, o)| TextLine { text: o.to_string(), x: 90.0, y: 368.0 + 29.0 * i as f32, w: 7.0 * o.len() as f32, h: 10.0 }));
        l
    }

    fn essence_window() -> Vec<TextLine> {
        real(&[(370.0, 290.0, 11.0, "Merchant's Essence Lv. 1"), (374.0, 313.0, 13.0, "For every 1 level of Discount,"), (374.0, 332.0, 10.0, "ATK +2."), (374.0, 350.0, 13.0, "For every 2 levels of")])
    }

    #[test]
    fn an_item_window_goes_with_the_row_of_its_refine() {
        let mut db = Prices::embedded();
        const ARMOR: &str = "+7 Nordfeld Soldier's Armor";
        let title = real(&[(15.0, 40.0, 13.0, "Merchant Shop - Bandito")]);
        let mut ocr = reads_in_turn(vec![armor_store(ARMOR), title, piece_window(ARMOR, &["MSP +48", "FLEE +9"]), piece_window(ARMOR, &["MSP +48", "FLEE +9"])]);
        let mut w = ShopWatch::default();
        let a = w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
        assert!(a.rows.iter().any(|r| r.item == ARMOR), "{:?}", a.rows);
        // The window of that piece: its row once more, under the same name, with the options.
        let b = w.scan(&frame_with_window(200, 100, 320, 190), 11.0, &mut db, false, &mut ocr);
        let got: Vec<(&str, u64, Vec<String>)> = b.rows.iter().map(|r| (r.item.as_str(), r.price, r.affixes.clone())).collect();
        assert_eq!(got, [(ARMOR, 1_150_000, vec!["MSP +48".to_string(), "FLEE +9".to_string()])]);
        assert_eq!(b.merchant.as_deref(), Some("Bandito"));
        // Once only.
        let c = w.scan(&frame_with_window(200, 100, 320, 200), 12.0, &mut db, false, &mut ocr);
        assert!(c.rows.is_empty(), "{:?}", c.rows);
        // The window of a +7 armor over a store whose list shows one of +0 or +4, and of a +0
        // armor over one of +7: another piece of the store, whose row was not read. Its options
        // go with no row, and no row gets another refine.
        for (row, piece) in [("Nordfeld Soldier's Armor", ARMOR), ("+4 Nordfeld Soldier's Armor", ARMOR), (ARMOR, "Nordfeld Soldier's Armor")] {
            let mut ocr = reads_in_turn(vec![armor_store(row), Vec::new(), piece_window(piece, &["MSP +48"])]);
            let mut w = ShopWatch::default();
            let a = w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
            assert!(a.rows.iter().any(|r| r.item == row), "{row}: {:?}", a.rows);
            let b = w.scan(&frame_with_window(200, 100, 320, 190), 11.0, &mut db, false, &mut ocr);
            assert!(b.rows.is_empty(), "{row}: {:?}", b.rows);
            assert!(b.notes.iter().any(|n| n.ends_with(&format!("nicht zugeordnet: keine Zeile markiert, 0 Zeilen {piece}"))), "{row}: {:?}", b.notes);
        }
        // The same piece: the same item with the same refine; none shown is +0.
        assert!(same_piece(ARMOR, ARMOR) && same_piece("Nordfeld Soldier's Armor", "+0 Nordfeld Soldier's Armor"));
        assert!(!same_piece("Nordfeld Soldier's Armor", ARMOR) && !same_piece(ARMOR, "Nordfeld Soldier's Armor"));
        assert!(!same_piece("+5 Nordfeld Soldier's Armor", ARMOR));
    }

    #[test]
    fn an_enchantments_window_goes_with_the_piece_of_the_item_window() {
        let mut db = Prices::embedded();
        let essence = "Merchant's Essence Lv.1".to_string();
        // The store, the window of its armor, then the enchantment's window opened from its slot.
        let mut ocr = reads_in_turn(vec![armor_store("+7 Nordfeld Soldier's Armor"), Vec::new(), piece_window("+7 Nordfeld Soldier's Armor", &["MSP +48"]), essence_window(), essence_window()]);
        let mut w = ShopWatch::default();
        w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
        let b = w.scan(&frame_with_window(200, 100, 320, 190), 11.0, &mut db, false, &mut ocr);
        assert_eq!(b.rows.len(), 1);
        let c = w.scan(&frame_with_window(200, 100, 320, 200), 15.0, &mut db, false, &mut ocr);
        let got: Vec<(&str, u64, Vec<String>)> = c.rows.iter().map(|r| (r.item.as_str(), r.price, r.affixes.clone())).collect();
        assert_eq!(got, [("+7 Nordfeld Soldier's Armor", 1_150_000, vec!["MSP +48".to_string(), essence.clone()])]);
        assert!(c.notes.iter().any(|n| n.contains("Enchant-Fenster: Merchant's Essence Lv.1, an +7 Nordfeld Soldier's Armor")), "{:?}", c.notes);
        // The same again: nothing new.
        let d = w.scan(&frame_with_window(200, 100, 320, 210), 16.0, &mut db, false, &mut ocr);
        assert!(d.rows.is_empty(), "{:?}", d.rows);

        // Never by a guess: no item window before it, one too long ago, the last one's title not
        // read, or its piece no row of the store (another item, or the same of another refine).
        let mut unread = piece_window("+7 Nordfeld Soldier's Armor", &["MSP +48"]);
        unread[0].text = "Xqzt Wvbr".into();
        // (A window read as none of the market's is read again after `RECHECK_SECS` only.)
        let cases = [
            ("+7 Nordfeld Soldier's Armor", None, 1.0),
            ("+7 Nordfeld Soldier's Armor", Some(piece_window("+7 Nordfeld Soldier's Armor", &["MSP +48"])), ENCHANT_SECS + 5.0),
            ("+7 Nordfeld Soldier's Armor", Some(unread), RECHECK_SECS + 1.0),
            ("+7 Nordfeld Soldier's Armor", Some(piece_window("Hill Patrol Boots", &["FLEE +13"])), 1.0),
            ("Nordfeld Soldier's Armor", Some(piece_window("+7 Nordfeld Soldier's Armor", &["MSP +48"])), 1.0),
        ];
        for (armor, before, gap) in cases {
            let mut reads = vec![armor_store(armor), Vec::new()];
            reads.extend(before.clone());
            reads.push(essence_window());
            let mut ocr = reads_in_turn(reads);
            let mut w = ShopWatch::default();
            w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
            if before.is_some() {
                w.scan(&frame_with_window(200, 100, 320, 190), 11.0, &mut db, false, &mut ocr);
            }
            let e = w.scan(&frame_with_window(200, 100, 320, 200), 11.0 + gap, &mut db, false, &mut ocr);
            assert!(!e.rows.iter().any(|r| r.affixes.contains(&essence)), "{before:?}: {:?}", e.rows);
            assert!(e.notes.iter().any(|n| n.starts_with("Enchant-Fenster: Merchant's Essence Lv.1, nicht zugeordnet")), "{:?}", e.notes);
        }
    }
}
