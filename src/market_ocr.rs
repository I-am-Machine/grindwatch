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
//!   Name"); it goes with the prices, and it is read letter by letter from its pixels in the
//!   client's window font (`uifont`), else once more by the OCR on its own ([`read_window`]).
//!   The store's own title is only on the sign above the merchant, which the window does not
//!   tie to it. The player's own store stays private.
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
use crate::market::{market_piece, market_piece_choices, market_piece_in_row, merchant_in_title, split_refine, store_title, vending_title, StoreKind, MAX_AMOUNT, MAX_PRICE};
use crate::uifont;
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

/// The windows' text, also drawn see-through over the ground (as light as 83, 82, 81 in
/// 4006_panel.png), and not the grey of 90 the client draws beside it (7552_panel.png, the Shop
/// Search's row 3): the bound lies three steps from both, as a picture of a client with the
/// game's UI scaling on comes back from its stretch within a step or two (`uiscale`). At 90 one
/// such grey pixel undone to 89 cost the row "Athletic Subjugation Team..." at 130 %.
fn is_ink(p: [u8; 4]) -> bool {
    p[0].max(p[1]).max(p[2]) < 87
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

/// [`find_panels`] and the windows it cannot tell from a light ground beside them. In a town paved
/// light (cobbles near white, search_screenshot_212458.png) the ground's cells are light too, and
/// the windows on it run together with it into one patch, too big and too thin for a window. A
/// window's cell is flat besides: one colour (its white, the picked row's blue, the heads'
/// yellow) makes at least 3 in 10 of its pixels, the ground's not 1 in 10. The flat cells alone
/// give the windows; one that overlaps a panel of `find_panels` that can be read is that panel.
pub fn with_flat_panels(frame: &Rgba) -> Vec<Panel> {
    let mut out = find_panels(frame);
    // The light cells that are not flat (the ground's); without any (a dark ground) the windows
    // are those `find_panels` gives. No allocation per cell, only the light ones sorted (the
    // tracker runs this on every market frame: 1920 x 1440 in 1.6 ms, 4.8 ms in all with a light
    // ground, 6.6 ms before).
    let mut ground: Vec<(u32, u32)> = Vec::new();
    let mut px = [0u32; 64];
    for cy in 0..frame.h / CELL {
        for cx in 0..frame.w / CELL {
            let (mut n, mut light) = (0, 0);
            for yy in (0..CELL).step_by(2) {
                for xx in (0..CELL).step_by(2) {
                    let p = frame.px(cx * CELL + xx, cy * CELL + yy);
                    light += (p[0].min(p[1]).min(p[2]) >= 170) as usize;
                    px[n] = u32::from_be_bytes([0, p[0], p[1], p[2]]);
                    n += 1;
                }
            }
            if light * 100 < n * 55 {
                continue;
            }
            px[..n].sort_unstable();
            let most = px[..n].chunk_by(|a, b| a == b).map(<[u32]>::len).max().unwrap_or(0);
            if most * 10 < n * 3 {
                ground.push((cx, cy));
            }
        }
    }
    if ground.is_empty() {
        return out;
    }
    let readable: Vec<Rect> = out.iter().filter(|p| read_area(frame, p).is_some()).map(|p| p.rect).collect();
    // The frame with each light cell that is not flat painted grey, which is no panel.
    let mut flat = frame.clone();
    for (cx, cy) in ground {
        for y in cy * CELL..(cy + 1) * CELL {
            let i = ((y * frame.w + cx * CELL) * 4) as usize;
            for px in flat.data[i..i + (CELL * 4) as usize].chunks_exact_mut(4) {
                px[..3].copy_from_slice(&[128, 128, 128]);
            }
        }
    }
    let overlaps = |a: &Rect, b: &Rect| a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
    for p in find_panels(&flat) {
        if !readable.iter().any(|r| overlaps(r, &p.rect)) {
            out.push(Panel { rect: p.rect, title: title_bar(frame, p.rect) });
        }
    }
    out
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
    /// Which of `affixes` are the enchantments in the piece's slots: its last ones, in the slots'
    /// order (the others are the random options of its item window's boxes, and what a crafted
    /// piece's window says). Known where the item window was read (`piece_row`, `with_window`);
    /// `None` for a row without it.
    pub enchants: Option<Vec<String>>,
    /// The piece's slots as its item window shows them, left to right: `market::SLOT_EMPTY`, a
    /// card's picture or anything else (`market::SLOT_OTHER`), or the enchantment in it by its
    /// name. Known where every slot was read and every enchanted one named (`piece_row`).
    pub slots: Option<Vec<String>>,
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
/// The windows of RO Zero's client in which the player sets up his own store, also through the
/// Vending and Purchase Part Timer items, which any class can use (Mafioso, an Assassin, had both
/// open on 17.10.2026): "Vend a Shop" with its items and prices ("* Sell items for Zeny based on
/// the actual price.", "High-price confirmation") and "Opening purchase shop" ("purchase Zeny
/// limit", "* When purchasing items, Zeny equal to the actual transaction price is deducted.").
/// Its title bar is read badly ("a So", "peningpurc ase s"), these lines well. In every language
/// of the client (its msgstringtable_ml: MSI_WARNING_METCHANT_SHOP_SELL, MSI_WARNING_PRICE7,
/// MSI_BUYINGSTORE_MAKEWND_LIMITZENY, MSI_WARNING_METCHANT_SHOP_BUY); compared folded.
const OWN_VENDING_SETUP: &[&str] = &[
    "Sell items for Zeny based on the actual price",
    "High-price confirmation",
    "Vend a Shop",
    "Beim Verkauf erhält man Zeny",
    "Sicherheit (10M+ Zeny)",
    "vous recevez des Zeny au prix réel",
    "Al vender, obtienes Zeny",
    "Al vender objetos, obtienes Zeny",
    "Confirmación de precio alto",
    "Confirmación de seguridad para más de diez millones",
    "Ao vender itens, obtém Zeny",
    "Confirmação de segurança para dez milhões",
    "Jual item untuk mendapat Zeny",
    "Konfirmasi harga tinggi",
    "Eşya satarken",
    "Yüksek fiyat onayı",
];
const OWN_BUYING_SETUP: &[&str] = &[
    "purchase Zeny limit",
    "Zeny equal to the actual transaction price",
    "Opening purchase shop",
    "Kauflimit",
    "Beim Kauf wird Zeny",
    "Limite d'achat",
    "des Zeny à hauteur du prix réel",
    "Límite de compra",
    "se descontará una cantidad de Zeny",
    "Límite de Zeny para compras",
    "Limite de Zeny para compras",
    "Al comprar objetos, se deduce Zeny",
    "Ao comprar itens, é deduzido Zeny",
    "Batas Pembelian",
    "zeny akan dikurangi sesuai harga",
    "Satın Alma Limiti",
    "Eşya alırken",
];
/// The label before each row's price in those windows (MSI_SELLPRICE, MSI_BUYINGSTORE_MAKEWND_PRICE),
/// as the client writes it; the longest that fits a line is its label.
const SETUP_PRICE_LABELS: &[&str] = &[
    "Price:", "price", "Verkauf:", "Preis:", "Prix :", "Precio de venta:", "Precio de compra :", "Precio:", "Preço de venda :", "Preço de compra :", "Harga Pembelian:", "Harga :", "Alış Fiy. :", "Sat:",
];
/// Under each row of the "Vend a Shop": what the player gets after the tax
/// (MSI_METCHANT_SHOP_PRICE_INCLUDED_CHARGE_FEE), no price anyone sees.
const SETUP_AFTER_TAX: &[&str] = &["Actual Price:", "Tatsächlich:", "Prix réel :", "Precio real:", "Preço real da transação:", "Harga Sebenarnya:", "Gerçek İşl. Fiy.:", "Precio real de la transacción :"];
/// How far below its row's price that line stands: 14 rows in the "Vend a Shop" (Mafioso
/// 17.10.2026 19:11: the price at 114, "Actual" at 128; RiceCakeSeller 13:51: "Price:" at 277,
/// "Actual Price:" at 292), 11 in the "Opening purchase shop" (55, 66), within a row of its price
/// so too.
const SETUP_AFTER_TAX_GAP: f32 = 14.0;
/// What the client shows once the player's own store opened: the Part Timer's question where the
/// shop stands, asked for a vending and a purchase shop alike (MSI_ASSISTANT_VENDING_POS: Mafioso
/// 17.10.2026 at 14:19:11 for his purchase shop, 14:20:37 for his vending shop; its first line
/// as the OCR reads it, the window wraps it). It follows the setup window just closed (or still
/// open: the window shows once more after it), so it tells that store opened, of whichever kind.
/// A setup window closed with "Cancel" shows no question.
const OWN_STORE_QUESTION: &[&str] = &[
    "Would you like to set up a vending shop",
    "Möchten Sie hier einen Verkaufsstand",
    "Voulez-vous installer un stand",
    "Quieres montar un puesto de venta",
    "Quieres montar una tienda de venta",
    "Deseja montar uma loja de venda",
    "Apakah kamu ingin mendirikan Vending",
    "Bu alana tezgah kurmak",
];
/// The window of the player's own purchase shop (MSI_BUYINGSTORE_MYSHOPWND_TITLE, "Items I'm
/// buying shop list", Mafioso from 17.10.2026 14:20:58 on; the OCR also reads "buyinq",
/// Swallnetic 08:37:57): a purchase shop of his is open. It tells nothing of a vending shop: it
/// stays open beside one being set up (Mafioso had both at once from 14:21), and a vending setup
/// left with "Cancel" then would have counted as opened.
const OWN_BUYING_LIST: &[&str] = &[
    "buying shop list",
    "buyinq shop list",
    "Mein Kaufstand",
    "Mon stand marchand",
    "Mi tienda de compra",
    "Mi tienda de compras",
    "A minha loja de compras",
    "Satın alma tezgâhım",
];
/// How long the rows of the player's own store wait, after its setup window closed, for the
/// client to show it opened ([`OWN_STORE_QUESTION`], [`OWN_BUYING_LIST`]); and how long before the setup window
/// appeared such a sight still counts (the window shows once more after the question).
const OWN_OPEN_WAIT: f64 = 60.0;
const OWN_OPENED_BEFORE: f64 = 10.0;
/// Another player's vending shop opens a purchase list next to its items ("Buying Items" over Buy
/// and Cancel). Its title only names the merchant, so this list is what tells it apart; the
/// window writes no amounts in its rows: they are drawn over the item's icon ([`icon_count`]).
/// In every language of the client written in Latin letters (`MSI_ITEMS_FOR_BUY_FROM_MERCHANT`:
/// a German client's "Kaufbare Items", 17.10.2026); compared folded (see [`fold`]).
const CART_WORDS: &[&str] = &[
    "buying items",
    "Kaufbare Items",
    "Articles à acheter",
    "Objetos que quieres comprar al Comerciante",
    "Objetos que comprar a Comerciante",
    "Itens a comprar a Mercador",
    "Barang yang ingin dibeli dari pedagang",
    "Tüccardan almak istediğiniz ürün",
];
/// The Shop Search window (searching the stores of the whole server): its title, its search
/// field and its count of searches left, in every language of the client written in Latin
/// letters (`MSI_SEARCH_STOREINFO`, `MSI_SEARCH_INCLUDED`, `MSI_SSI_REST_OF_NUMBER_OF_SEARCHES`;
/// compared folded, see [`fold`]). Its result table has the column heads "Shop Name | Item |
/// Qty. | Price" (see [`search_area`], [`SEARCH_HEAD_WORDS`]).
const SEARCH_WORDS: &[&str] = &[
    "shop search",
    "contains word",
    "remaining searches",
    "search results",
    "Shop-Suche",
    "Wort enthalten",
    "Verbleibende Suchen",
    "Recherche de stand",
    "Mot inclus",
    "Rech. restantes",
    "Búsqueda de tiendas",
    "Contiene término",
    "Contiene palabra",
    "Búsquedas restantes",
    "Pesquisa de Lojas",
    "Contém palavra",
    "Pesquisas restantes",
    "Mengandung kata",
    "Sisa pencarian",
    "Tezgâh Ara",
    "Kelime içeren",
    "Kalan arama",
];

/// Whether a line holds one of the Shop Search's words ([`SEARCH_WORDS`]).
fn search_word(text: &str) -> bool {
    let line = format!(" {} ", fold(text));
    SEARCH_WORDS.iter().any(|w| line.contains(&format!(" {} ", fold(w))))
}

/// The NPC shop window has a purchase list too, below its "Shop Items" (`MSI_SHOPITEMS` in the
/// client's other languages).
const NPC_SHOP_WORDS: &[&str] = &[
    "shop items",
    "Im Laden verkaufbare Gegenstände",
    "Objets vendus en Boutique",
    "Objetos vendidos en la Tienda",
    "Objetos vendidos en Tienda",
    "Itens vendidos na Loja",
    "Barang yang dijual di Shop",
    "Dükkân Ürünleri",
];
/// The title of the NPC's window the player sells loot in (`MSI_ITEMSYOUCANSELL`): the player's
/// own items with their NPC prices, amounts and a "Sell" button, so it read as another player's
/// buying store. Helly's leechyy selling in Comodo (23.10.2026 16:08 to 16:11): 477 times
/// "Kauf-Shop: Händler nicht gelesen", its rows waiting for a merchant that never came. Only as
/// a whole line: the French and Latin-American vending setup's titles begin with the same words
/// ("Objets pouvant être vendus au stand").
const NPC_SALE_TITLES: &[&str] = &[
    "Available Items to sell",
    "Itens para venda",
    "Objetos que puedes vender",
    "Verkaufbare Gegenstände",
    "Objets pouvant être vendus",
    "Barang yang bisa dijual",
    "Satılabilir Ürünler",
    "Objetos disponibles para vender",
];

/// Whether a line is the NPC sale window's title ([`NPC_SALE_TITLES`]), a letter or two off.
fn npc_sale_title(text: &str) -> bool {
    let f: String = fold(text).chars().filter(|c| !c.is_whitespace()).collect();
    NPC_SALE_TITLES.iter().any(|t| {
        let t: String = fold(t).chars().filter(|c| !c.is_whitespace()).collect();
        f.chars().count().abs_diff(t.chars().count()) <= 2 && strsim::levenshtein(&f, &t) <= 2
    })
}
const BUY_BUTTONS: &[&str] = &["buy", "kaufen", "purchase", "einkaufen", "kauf"];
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
/// items' pictures of its rows from 54 px left of "Shop Name", its title 83 px above it, its "Previous"
/// 275 px below it, the prices up to 25 px right of "Price".
fn search_area(lines: &[TextLine]) -> Option<(f32, f32, f32, f32)> {
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    // "Shop Name" (or the head of another language) a letter off now and then ("S op Name").
    lines
        .iter()
        .filter(|l| SEARCH_HEAD_WORDS.iter().any(|h| shop_head(&l.text, h.0)))
        .find_map(|s| {
            let heads: Vec<&TextLine> = lines.iter().filter(|l| (cy(l) - cy(s)).abs() <= 6.0 && l.x > s.x && l.x < s.x + 450.0).collect();
            let words = ["menge", "anzahl", "quantity"].into_iter().map(str::to_string).chain(SEARCH_HEAD_WORDS.iter().flat_map(|h| [plain(h.1), plain(h.2)])).collect::<Vec<_>>();
            if !heads.iter().any(|l| words.contains(&plain(&l.text))) {
                return None;
            }
            let right = heads.iter().map(|l| l.x + l.w).fold(s.x + s.w, f32::max);
            Some((s.x - 70.0, s.y - 100.0, right + 60.0, s.y + 300.0))
        })
        .or_else(|| {
            let (hx, hy, right) = head_by_columns(lines)?;
            Some((hx - 70.0, hy - 100.0, right + 60.0, hy + 300.0))
        })
}

/// The left edge and the top of the column head "Shop Name" where the OCR lost it, from the heads
/// right of it: "Item", "Qty." and "Price", all three on one height where the window draws them
/// ([`SEARCH_ITEM_HEAD`], [`SEARCH_HEADS`]); and the right edge of "Price". The game's tooltip
/// of the row under the mouse stands right over the heads when the mouse rests on the first row,
/// and the OCR read "Shop Name" as "op ame" (17.10.2026 14:55:50–14:55:53: the search was not
/// read at all while the item window of its first row, a +7 Triple Bloody Wire Whip, was open,
/// and the piece went out with no slots read, that is not at all). English heads only.
fn head_by_columns(lines: &[TextLine]) -> Option<(f32, f32, f32)> {
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    let words: [&[&str]; 2] = [&["qty", "quantity"], &["price"]];
    lines.iter().filter(|l| fold(&l.text) == "item").find_map(|item| {
        let hx = item.x - SEARCH_ITEM_HEAD;
        let mut at = vec![hx];
        let mut right = item.x + item.w;
        for (dx, words) in SEARCH_HEADS.iter().zip(words) {
            let l = lines.iter().find(|l| (cy(l) - cy(item)).abs() <= 4.0 && (l.x - dx - hx).abs() <= 3.0 && words.contains(&fold(&l.text).as_str()))?;
            at.push(l.x - dx);
            right = right.max(l.x + l.w);
        }
        Some((at.iter().sum::<f32>() / at.len() as f32, item.y, right))
    })
}

// ---------------------------------------------------------------------------------------
// The Shop Search's result list

/// The Shop Search's result table from its column head "Shop Name" (the left edge and the top of
/// the OCR's line), measured on the window's grey lines in the 13 captures of a market walk, all
/// alike: the borders left of the shop's name (the items' pictures stand left of it, see
/// [`SEARCH_ICON_X`]), between
/// it and the item, the item and the amount ("Qty."), the amount and the price, and the table's
/// right end.
const SEARCH_BORDERS: [f32; 5] = [-23.0, 86.0, 257.0, 286.0, 366.0];
/// Its rows: ten on a page, 25 px high, the first from 15 px under the head's top.
const SEARCH_ROW0: f32 = 15.0;
const SEARCH_ROW_H: f32 = 25.0;
const SEARCH_ROWS: usize = 10;
/// Where the window starts the texts of the shop's name and of the item (5 and 6 px right of
/// their columns' borders), from the head's left edge. A line read elsewhere lost the start of
/// its text ("Subjugation Team's Ar..." of "+9 Subjugation Team's Ar...", 4006_panel.txt) or is
/// no text of the row (a tooltip over it, 7552).
const SEARCH_TEXT_X: [f32; 2] = [-18.0, 92.0];
/// The item's picture the window draws left of each row (the column left of the shop's name):
/// the item's icon of the client (24 x 24 px, [`itemicons`](crate::itemicons)), its left edge 60
/// px left of the head's left edge, its top on the row's top. In all 10 captures of a market walk
/// whose window is not drawn see-through the icon lies there pixel for pixel in the client's
/// 16-bit colour ([`itemicons::drawn`](crate::itemicons::drawn)): the ring of "Subjugation
/// Team's Ring [1]" in the rows that name it, the armor in the rows of "+9 Subjugation Team's
/// Ar...".
const SEARCH_ICON_X: f32 = -60.0;
/// Fewest drawn pixels of an icon to tell an item by it (the ring has 136, the armor 324).
const SEARCH_ICON_MIN: usize = 40;
/// The heads "Qty." and "Price" right of "Shop Name" (their lines' left edges): where they stand,
/// the table is where [`SEARCH_BORDERS`] say.
const SEARCH_HEADS: [f32; 2] = [260.0, 311.0];

/// The Shop Search's column heads in every language of the client written in Latin letters
/// (`MSI_STORE_NAME`, `MSI_SEARCH_ITEM_COUNT`, `MSI_SEARCH_ITEM_PRICE`): the shop's name, the
/// amount, the price. The client draws each centred in its column: the English heads stand where
/// [`SEARCH_BORDERS`] and [`SEARCH_HEADS`] say (in the window font "Shop Name" centred in its column
/// starts at 0, "Qty." at 259.5, "Price" at 313: measured 0, 260, 311), another language's head
/// half its difference in width from the English one away. A German client's "Shop-Name", "Stk.",
/// "Preis" stand within a pixel of the English ones. No capture of a client in another language
/// with its Shop Search exists (17.10.2026).
const SEARCH_HEAD_WORDS: [(&str, &str, &str); 8] = [
    ("Shop Name", "Qty.", "Price"),
    ("Shop-Name", "Stk.", "Preis"),
    ("Nom du stand", "Qté.", "Prix"),
    ("Nombre de la tienda", "Cant.", "Precio"),
    ("Nombre de tienda", "Cant.", "Precio"),
    ("Nome da Loja", "Qtd.", "Preço"),
    ("Nama Shop", "Jml.", "Harga"),
    ("Tezgâh Adı", "Adet", "Fiyat"),
];

/// A text folded ([`fold`]) without its accents and spaces, as the OCR may read them or not
/// ("Qté." as "Qte", "Preço" as "Preco", "Shop-Name" as "Shop Name").
fn plain(text: &str) -> String {
    fold(text)
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' => 'a',
            'é' | 'è' | 'ê' => 'e',
            'í' | 'ı' => 'i',
            'ó' | 'ô' | 'õ' => 'o',
            'ú' => 'u',
            'ç' => 'c',
            'ğ' => 'g',
            'ş' => 's',
            c => c,
        })
        .collect()
}

/// Whether a line is the shop's column head `head` ("Shop Name"), a letter off now and then
/// ("S op Name").
fn shop_head(text: &str, head: &str) -> bool {
    let (f, h) = (plain(text), plain(head));
    let n = h.chars().count();
    (n - 2..=n + 2).contains(&f.chars().count()) && strsim::levenshtein(&f, &h) <= 1
}

/// How far right of a head the English one would stand, both centred in one column (see
/// [`SEARCH_HEAD_WORDS`]): half the difference of their widths in the window font.
fn head_shift(head: &str, english: &str) -> f32 {
    (uifont::width(head).unwrap_or(0) - uifont::width(english).unwrap_or(0)) as f32 / 2.0
}
/// The head "Item" right of "Shop Name" (its line's left edge), in all captures with both.
const SEARCH_ITEM_HEAD: f32 = 159.0;

/// One offer of the Shop Search's result list.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchRow {
    /// The store's title as its column shows it, a long one cut ("B>Cards and mo..."): from the
    /// pixels ([`titled`](Self::titled)) or the OCR.
    pub shop: String,
    /// Whether the title was read from the pixels, letter by letter in the client's window font
    /// ([`search_cell`]): exact, and sure as it is. Else it is the OCR's text, which
    /// [`search_shop_sure`] may confirm.
    pub titled: bool,
    /// The item (refine in front, the cards from its name), the price, the amount ("Qty.") and
    /// the lines read; the options come from the item window.
    pub row: StoreRow,
    /// Its place on the page, 0 at the top.
    pub index: usize,
    /// The item's name as the row shows it ("Subjugation Team's Ring [1]").
    pub name: String,
    /// Whether the name was read from the pixels ([`search_cell`]); else it is the OCR's text.
    pub named: bool,
    /// Whether the item was told by the picture left of the row ([`search_icon_item`]): a cut
    /// name several items start with ("Athletic Subjugation Team...").
    pub pictured: bool,
}

/// The Shop Search's result list in a read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchScan {
    /// The left edge and the top of the column head "Shop Name": where the table is.
    pub head: (f32, f32),
    pub rows: Vec<SearchRow>,
    /// Rows with something in them left out: their shop, item, amount or price not read for sure.
    pub skipped: usize,
    /// Of those, the ones the pixels show something of (see [`search_partial`]): their place on
    /// the page, the store's title and the price where the pixels give them.
    pub partial: Vec<(usize, Option<String>, Option<u64>)>,
}

/// Where a Shop Search's table is in a read: the left edge and the top of its column head "Shop
/// Name", with "Qty." or "Price" right of it where the window draws them (see [`SEARCH_HEADS`]).
/// In a client of another language the place the English head would have, which the borders,
/// cells and radio buttons of the window go from (see [`SEARCH_HEAD_WORDS`]). Where the OCR lost
/// it, where the heads right of it tell ([`head_by_columns`]).
fn search_head(lines: &[TextLine]) -> Option<(f32, f32)> {
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    let [english, ..] = SEARCH_HEAD_WORDS;
    SEARCH_HEAD_WORDS.iter().find_map(|&(shop, qty, price)| {
        let hx = |s: &TextLine| s.x + head_shift(shop, english.0);
        // The amount's and the price's heads, centred as the English ones; the English amount
        // "Quantity" too.
        let heads = [(SEARCH_HEADS[0] + head_shift(english.1, qty), plain(qty)), (SEARCH_HEADS[1] + head_shift(english.2, price), plain(price))];
        lines.iter().filter(|s| shop_head(&s.text, shop)).find_map(|s| {
            let at = |dx: f32, l: &TextLine| (cy(l) - cy(s)).abs() <= 6.0 && (l.x - hx(s) - dx).abs() <= 6.0;
            let found = heads.iter().any(|(dx, word)| lines.iter().any(|l| at(*dx, l) && (plain(&l.text) == *word || (shop == english.0 && plain(&l.text) == "quantity"))));
            found.then(|| (hx(s), s.y))
        })
    })
    .or_else(|| head_by_columns(lines).map(|(x, y, _)| (x, y)))
}

/// Reads the Shop Search's result list from the OCR lines of a window; `None` without one. Each
/// row is a store's title, an item, its amount and its price, in the columns under their heads;
/// the prices drawn in the stores' colours (see [`price_cells`]), names too long for their
/// column cut with "...". A row counts only when it is read for sure: nothing across a column's
/// border, each column's text on one height and starting where the window starts it, one
/// price, an amount, an item of the game (a cut name the one item whose name starts so, a "+"
/// in front only with its refine). The pixels confirm a row once more ([`search_row_sure`]).
/// Without the picture every text is the OCR's (the tests and `panelparse` have only the lines);
/// with it, see [`parse_search_pictured`], which the watcher reads.
pub fn parse_search(lines: &[TextLine], db: &mut Prices) -> Option<SearchScan> {
    search_scan(lines, None, db)
}

/// The Shop Search's result list of a window from its OCR lines and the picture `crop` they were
/// read from: as [`parse_search`], but the stores' titles and the items' names come from the
/// pixels wherever they give them ([`search_cell`]), exact to the letter, the OCR's texts
/// standing in only where they do not (a tooltip or the cursor over the cell). So a row whose
/// title or name the OCR lost or garbled ("162 | 103" for "162|103", "BiG shop" for "BiG Shop",
/// "+9 Subjugation Team's" for "+9 Subjugation Team's Ar..." in 10001_panel.txt, no title at all
/// in 7552's row 0) is read all the same, and its title is sure ([`SearchRow::titled`]): the
/// server tells stores by their titles. The pixels give more: a price the OCR read no digit of
/// (the green "2,499,999 Z", [`search_pixel_price`]), and, for a cut name several items start
/// with ("Athletic Subjugation Team...": the Subjugation Team's Ring, Armor, Boots or Shoulder
/// Belt with a Kukre Card), the item from its picture left of the row ([`search_icon_item`]).
/// Over the 14 captures of a market walk with a Shop Search this reads 111 of the 140 rows the
/// windows show (63 with the OCR's texts alone, 94 with the titles and names from the pixels),
/// every title exact and 107 of them sure; the rows still missing lie in windows drawn
/// see-through (3816, 3885, 4006), whose colours none of the pixel readers match, or under a
/// tooltip or the cursor.
pub fn parse_search_pictured(crop: &Rgba, lines: &[TextLine], db: &mut Prices) -> Option<SearchScan> {
    search_scan(lines, Some(crop), db)
}

/// The list as [`parse_search`] reads it, the titles and names from the pixels of `crop` where
/// there is one and they give them (see [`search_row`]).
fn search_scan(lines: &[TextLine], crop: Option<&Rgba>, db: &mut Prices) -> Option<SearchScan> {
    let (hx, hy) = search_head(lines)?;
    let b = SEARCH_BORDERS.map(|d| hx + d);
    // Per row the lines of its columns (shop, item, amount, price), and whether a line stands
    // across a border or is as high as a tooltip's two rows.
    let mut cells: Vec<[Vec<usize>; 4]> = vec![Default::default(); SEARCH_ROWS];
    let mut astray = [false; SEARCH_ROWS];
    for (i, l) in lines.iter().enumerate() {
        if l.text.trim().is_empty() {
            continue;
        }
        let k = ((l.y + l.h / 2.0 - hy - SEARCH_ROW0) / SEARCH_ROW_H).floor();
        if !(0.0..SEARCH_ROWS as f32).contains(&k) {
            continue;
        }
        let k = k as usize;
        let (x0, x1) = (l.x, l.x + l.w);
        // Left of the table (the items' pictures, a window beside it) or right of it.
        if x1 <= b[0] + 2.0 || x0 >= b[4] {
            continue;
        }
        match (0..4).find(|&c| x0 >= b[c] - 2.0 && (c == 3 || x1 <= b[c + 1] + 2.0)) {
            Some(c) if l.h <= 18.0 => cells[k][c].push(i),
            _ => astray[k] = true,
        }
    }
    let mut out = SearchScan { head: (hx, hy), ..Default::default() };
    // The prices the pixels show, read once when a row needs them (see `search_pixel_price`).
    let mut prices: Option<Vec<PriceCell>> = None;
    for (k, cols) in cells.iter().enumerate() {
        if cols.iter().all(Vec::is_empty) {
            continue;
        }
        let row = match (astray[k], crop) {
            (false, _) => search_row(lines, cols, k, (hx, hy), crop, &mut prices, db),
            (true, Some(c)) => search_row_pixels(c, cols, k, (hx, hy), &mut prices, db),
            (true, None) => None,
        };
        match row {
            Some(r) => out.rows.push(r),
            None => {
                out.skipped += 1;
                if let Some((shop, price)) = crop.and_then(|c| search_partial(c, (hx, hy), k, &mut prices)) {
                    out.partial.push((k, shop, price));
                }
            }
        }
    }
    Some(out)
}

/// One row of the Shop Search from the lines of its columns (see [`parse_search`]; `head` is the
/// column head's place) and, with the picture `crop`, from the pixels of its cells: the store's
/// title and the item's name as the window draws them, where the cell shows nothing else
/// ([`search_cell`]). A text the pixels give stands in for the OCR's, which may be lost or off;
/// one they do not give is the OCR's. A price the OCR did not read at all comes from the pixels
/// too ([`search_pixel_price`], `prices`), and an item a cut name does not single out from the
/// item's picture ([`search_icon_item`]).
fn search_row(lines: &[TextLine], cols: &[Vec<usize>; 4], index: usize, head: (f32, f32), crop: Option<&Rgba>, prices: &mut Option<Vec<PriceCell>>, db: &mut Prices) -> Option<SearchRow> {
    let hx = head.0;
    let cell = |column: usize| crop.and_then(|c| search_cell(c, head, index, column));
    let cy = |i: usize| lines[i].y + lines[i].h / 2.0;
    // A column's text: its lines left to right on one height, the first where the window starts it.
    let text = |ids: &[usize], start: Option<f32>| -> Option<String> {
        let mut ids = ids.to_vec();
        ids.sort_by(|&a, &b| lines[a].x.total_cmp(&lines[b].x));
        let first = *ids.first()?;
        if start.is_some_and(|x| (lines[first].x - x).abs() > 3.0) || ids.iter().any(|&i| (cy(i) - cy(first)).abs() > 4.0) {
            return None;
        }
        Some(ids.iter().map(|&i| lines[i].text.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" "))
    };
    let (shop, titled) = match cell(0) {
        Some(s) => (s, true),
        None => (search_shop(&text(&cols[0], Some(hx + SEARCH_TEXT_X[0]))?)?, false),
    };
    let (name, named) = match cell(1) {
        Some(n) => (n, true),
        None => (text(&cols[1], Some(hx + SEARCH_TEXT_X[1]))?, false),
    };
    // The amount: digits only, from the pixels where they give it, else as the OCR read it. The
    // OCR loses a lone "1" now and then: WAR SET's "+10 Triple Bloody Hora [3]" (19.10.2026
    // 19:09–19:16, the only row of its page) had its title, name and price read in every one of
    // 79 reads and never its amount, so the row was "unlesbar" and its item window went to none.
    let amount: u32 = cell(2).or_else(|| text(&cols[2], None).map(|t| mend_digits(&t)))?.trim().parse().ok().filter(|a| (1..=MAX_AMOUNT).contains(a))?;
    // The price: one, with its z or in groups of three, nothing else beside it. Where the OCR
    // read no digit in the column (the green "2,499,999 Z" of 10001's row 3 came out as "z", in
    // 3012 not at all), the one price the pixels show at the row's height in it
    // ([`search_pixel_price`]: the client's digit font, glyph by glyph), the reading that
    // confirms the OCR's prices anyway ([`search_row_sure`]).
    let p = mend_digits(&text(&cols[3], None).unwrap_or_default());
    let nums = numbers(&p);
    let digits = cols[3].iter().any(|&i| mend_digits(&lines[i].text).chars().any(|c| c.is_ascii_digit()));
    let price = match nums.as_slice() {
        [] if !digits => search_pixel_price(crop?, head, index, prices)?,
        [n] => {
            let beside = p[..n.start].chars().chain(p[n.end..].chars()).any(char::is_alphanumeric);
            if !(n.unit || (n.grouped && n.value >= 1000)) || n.amount || n.mult || beside || !(1..=MAX_PRICE).contains(&n.value) {
                return None;
            }
            n.value
        }
        // Several numbers: the OCR glued the amount to the price ("1 11,250/000 z" for the row
        // "1 | 11,250,000 Z" of "VCS, CuteBroo..." on 15.11.2026 19:55, a VIT Exchange Stone
        // (Lower) lost). The one price the pixels show in the column, if they show one.
        _ => search_pixel_price(crop?, head, index, prices)?,
    };
    let (item, cards, pictured) = search_item(&name, named, crop, head, index, db)?;
    let mut ids: Vec<usize> = cols.iter().flatten().copied().collect();
    ids.sort_unstable();
    Some(SearchRow { shop, titled, row: StoreRow { item, price, amount: Some(amount), lines: ids, affixes: Vec::new(), enchants: None, slots: None, cards }, index, name, named, pictured })
}

/// The item (and its cards) of the Shop Search's row `index` named `name` (`named`: read from
/// the pixels), and whether the item's picture told it.
fn search_item(name: &str, named: bool, crop: Option<&Rgba>, head: (f32, f32), index: usize, db: &mut Prices) -> Option<(String, Vec<String>, bool)> {
    let (item, cards, pictured) = match market_piece(name, db) {
        Some((item, cards)) => (item, cards, false),
        // A cut name several items start with ("Athletic Subjugation Team..."), read from the
        // pixels: the one whose picture the row shows, among the items the client names so (the
        // window shows its names, not the price table's) that may carry the cards named.
        None => {
            let choices: Vec<(String, Vec<String>)> = if named { market_piece_choices(name, db).into_iter().filter(|(i, c)| db.client_item(i) && fits_slots(i, c)).collect() } else { Vec::new() };
            let items: Vec<&str> = choices.iter().map(|(i, _)| i.as_str()).collect();
            let k = search_icon_item(crop?, head, index, &items)?;
            let (item, cards) = choices[k].clone();
            (item, cards, true)
        }
    };
    // A "+" in front is a refine: read without its number ("+ Subjugation Team s Ar.J..", "+g
    // Subjugation Team's Armor"), the piece is not known for sure.
    if name.trim_start().starts_with(['+', '＋']) && !item.starts_with('+') {
        return None;
    }
    Some((item, cards, pictured))
}

/// A row of the Shop Search that a line of the OCR stands across a border of, from the pixels
/// alone: its store's title, the item's name and the amount each exact in the window's font
/// ([`search_cell`], a cell that shows anything else gives none, so a tooltip over the row never
/// passes), the price in its digit font ([`search_pixel_price`]). The OCR glued a row's amount
/// to its price ("1 11,250/000 z" across "Qty." and "Price" for "VCS, CuteBroo..."'s VIT
/// Exchange Stone (Lower) for 11,250,000 z on 15.11.2026 19:55): the row was taken for one a
/// tooltip lies over and lost.
fn search_row_pixels(crop: &Rgba, cols: &[Vec<usize>; 4], index: usize, head: (f32, f32), prices: &mut Option<Vec<PriceCell>>, db: &mut Prices) -> Option<SearchRow> {
    let shop = search_cell(crop, head, index, 0)?;
    let name = search_cell(crop, head, index, 1)?;
    let amount: u32 = search_cell(crop, head, index, 2)?.parse().ok().filter(|a| (1..=MAX_AMOUNT).contains(a))?;
    let price = search_pixel_price(crop, head, index, prices)?;
    let (item, cards, pictured) = search_item(&name, true, Some(crop), head, index, db)?;
    let mut ids: Vec<usize> = cols.iter().flatten().copied().collect();
    ids.sort_unstable();
    Some(SearchRow { shop, titled: true, row: StoreRow { item, price, amount: Some(amount), lines: ids, affixes: Vec::new(), enchants: None, slots: None, cards }, index, name, named: true, pictured })
}

/// The price of the Shop Search's row `index` from the pixels of a picture `crop` of the window
/// (`head`: where its column head is): the one price the client's digit font shows at the row's
/// height in the price column ([`price_cells`], read once per picture into `cells`), where
/// [`search_row_sure`] looks for the price that confirms a row's. `None` with none or two there.
fn search_pixel_price(crop: &Rgba, head: (f32, f32), index: usize, cells: &mut Option<Vec<PriceCell>>) -> Option<u64> {
    let (hx, hy) = head;
    let cells = cells.get_or_insert_with(|| price_cells(&panel_for_ocr(crop, picked_band(crop))));
    let mid = hy + SEARCH_ROW0 + SEARCH_ROW_H * index as f32 + SEARCH_ROW_H / 2.0;
    let (x0, x1) = (hx + SEARCH_BORDERS[3] - 4.0, hx + SEARCH_BORDERS[4]);
    let mut at = cells.iter().filter(|c| (c.rect.x as f32) >= x0 && (c.rect.x as f32) < x1 && (c.rect.y as f32 + 5.5 - mid).abs() <= 8.0);
    let one = at.next()?;
    at.next().is_none().then_some(one.value).filter(|v| (1..=MAX_PRICE).contains(v))
}

/// The store's title and the price of the Shop Search's row `index` whose item is not read (see
/// [`SearchScan::partial`]), each from the pixels of `crop` where they give it: the title letter by
/// letter ([`search_cell`]), the price in the client's digit font ([`search_pixel_price`]). `None`
/// where the row shows neither nor its amount: no row there (the game's tooltip of the row above
/// reaching into its place). A forged piece's name cut by the column ("Very Very Very
/// StrongSellr...", Mafioso 4.11.2026 20:33) names no item, its row is no offer, but its store and
/// price tell which store a window the search opened from afar is (see
/// [`SearchWatch::opened_from`]); a row whose title the cursor or the tooltip covers tells that
/// such a row is there (its amount, its price in the column the tooltip leaves free).
fn search_partial(crop: &Rgba, head: (f32, f32), index: usize, prices: &mut Option<Vec<PriceCell>>) -> Option<(Option<String>, Option<u64>)> {
    let shop = search_cell(crop, head, index, 0);
    let price = search_pixel_price(crop, head, index, prices);
    (shop.is_some() || price.is_some() || search_cell(crop, head, index, 2).is_some()).then_some((shop, price))
}

/// Where the window puts a row's texts: the cell tops of the window font ([`uifont::CELL`])
/// tried, from the row's top (from, to). Measured on the 13 captures of a market walk with a Shop
/// Search, the first ink row of every text that nothing covers (123 cells of the shop column, as
/// many of the item column) is 7 px under the row's top whatever the text: for "6 seven", "ALDI
/// NORD" and "GEAR", whose tallest glyphs (digits, capitals) start in the font cell's row 3, as
/// for "Cheap 3", "162|103" and "Subjugation Team's Ring [1]", whose ascenders, brackets and "|"
/// start in row 2. So the window lines the texts up by their ink, not by the font's cell, and the
/// cell top is 4 px under the row's top for the former and 5 for the latter; a text of small
/// letters only (none in the captures) would have it 2 px under. 1 to 6 are tried, a pixel of
/// play at both ends for the head's OCR line.
const SEARCH_CELL_TOPS: (i32, i32) = (1, 7);

/// The text of a cell of the Shop Search's row `index` as the window draws it, from the pixels of
/// a picture `crop` of the window (`head`: where its column head is): `column` 0 is the store's
/// title, 1 the item's name, read letter by letter in the client's window font
/// ([`uifont::read_line`] over the column between its borders, at the cell tops of
/// [`SEARCH_CELL_TOPS`]), with the dots where the window cut a long text ("+9 Sub Archer ...",
/// "B>Monster dro...", "+9 Subjugation Team's Ar...") and the "|" of "162|103", which the OCR
/// loses. The texts are black; where the window is drawn see-through over the ground
/// (4006_panel.png) they come out as light as (83, 82, 81), so the ink is [`is_ink`] rather than
/// [`uifont::is_black`]. `None` unless the text starts where the window starts the column's
/// texts ([`SEARCH_TEXT_X`]; the pen 18 px left of the head's x in all 123 cells, 92 right of it
/// for the items, a pixel of play for the head's OCR line) and the cell shows the text and
/// nothing else, as many ink pixels as the text drawn has: a tooltip or the cursor over the cell
/// (7552's row 4, 4006's rows 7 and 8, 3885's rows 8 and 9), or the cursor's lower end reaching
/// in from the row above (7552's row 5; 4006's row 9, where the ground also shows through the
/// see-through window beside the text), leaves ink no glyph explains or ink beside the text.
/// `None` too for a text without a letter or digit, as [`search_shop`] gives for the OCR's: the
/// window puts the first ink row 7 px under the row's top whatever the text, so a title of dots
/// or underscores only stands with its cell top above the tops tried, and lower down its glyphs
/// draw like "·" (five rows lower) and "¯" (eleven): the glyphs of the table alike but for a
/// vertical shift are "." and "·", "_" and "–" and "¯", no letter or digit among them, so "..."
/// would read as "···" and "___" as "¯¯¯", wrong and sure. The rows in 13 captures: 117 titles
/// and 122 names exact, the 13 cells covered so give nothing, none wrong.
///
/// `column` 2 is the amount ("Qty."): digits only, wherever the window starts them in the column
/// (the OCR loses a lone "1" now and then, as in the row under the tooltip, see [`covered_row`]).
fn search_cell(crop: &Rgba, head: (f32, f32), index: usize, column: usize) -> Option<String> {
    let (hx, hy) = head;
    let top = (hy + SEARCH_ROW0 + SEARCH_ROW_H * index as f32) as i32;
    let (x0, x1) = ((hx + SEARCH_BORDERS[column] + 3.0) as i32, (hx + SEARCH_BORDERS[column + 1] - 3.0) as i32);
    let (y0, y1) = (top + 2, top + SEARCH_ROW_H as i32 - 2);
    let (text, pen, cell) = uifont::read_line(crop, (x0, x1), (top + SEARCH_CELL_TOPS.0, top + SEARCH_CELL_TOPS.1), &is_ink)?;
    let starts = match SEARCH_TEXT_X.get(column) {
        Some(x) => (pen - (hx + x) as i32).abs() <= 1,
        None => text.chars().all(|c| c.is_ascii_digit()),
    };
    if !starts || !text.chars().any(char::is_alphanumeric) {
        return None;
    }
    // The cell shows the text and nothing else: as many ink pixels as the text drawn has.
    let count = |img: &Rgba, x0: i32, y0: i32, x1: i32, y1: i32| -> usize {
        (y0.max(0)..y1.min(img.h as i32)).map(|y| (x0.max(0)..x1.min(img.w as i32)).filter(|&x| is_ink(img.px(x as u32, y as u32))).count()).sum()
    };
    let (w, h) = ((x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32);
    let mut drawn = Rgba::new(w, h);
    drawn.data.fill(255);
    uifont::paint(&mut drawn, pen - x0, cell - y0, &text, [0, 0, 0, 255])?;
    (count(crop, x0, y0, x1, y1) == count(&drawn, 0, 0, w as i32, h as i32)).then_some(text)
}

/// Which of the items `choices` (names, a refine in front aside) the picture left of the Shop
/// Search's row `index` shows in a picture `crop` of the window (`head`: where its column head
/// is): the one whose icon ([`itemicons::get_now`](crate::itemicons::get_now)) the cell shows
/// pixel for pixel where the window draws it ([`SEARCH_ICON_X`], a pixel of play either way for
/// the head's OCR line), in the client's 16-bit colour or as the bitmap has it. The 16-bit colour
/// comes back to 8 bits a channel by repeating its top bits on this PC
/// ([`itemicons::drawn`](crate::itemicons::drawn)), a step off that on others: Jaypie's client
/// shows 58 for the 7 of 31 where this one shows 57, and 164 for its 165, so none of his rows'
/// pictures matched (17.10.2026); a step either way counts. `None` where none
/// or several of them show so (two choices with one icon), where any choice's icon is not known
/// or not to be read (nothing rules it out: the caller gives names of the client's list only,
/// see `Prices::client_item`), where the icon has too few pixels to tell
/// ([`SEARCH_ICON_MIN`]), and where anything lies over the picture (the cursor: 3012's row 7) or
/// the window is drawn see-through (3816, 3885, 180277, 4006), which shifts every colour.
fn search_icon_item(crop: &Rgba, head: (f32, f32), index: usize, choices: &[&str]) -> Option<usize> {
    let (hx, hy) = head;
    let (x0, y0) = ((hx + SEARCH_ICON_X) as i32, (hy + SEARCH_ROW0 + SEARCH_ROW_H * index as f32) as i32);
    let icons: Vec<std::sync::Arc<crate::itemicons::Icon>> = choices.iter().map(|c| crate::itemicons::get_now(c)).collect::<Option<_>>()?;
    // Every drawn pixel of the icon, (dx, dy) off its place, in the picture: as the client draws
    // it (a step of play) or as the bitmap has it.
    let shows = |icon: &crate::itemicons::Icon, dx: i32, dy: i32, as_drawn: bool| -> bool {
        let mut drawn = 0;
        for y in 0..icon.h as i32 {
            for x in 0..icon.w as i32 {
                let p = &icon.rgba[((y as u32 * icon.w + x as u32) * 4) as usize..][..4];
                if p[3] == 0 {
                    continue;
                }
                drawn += 1;
                let (cx, cy) = (x0 + dx + x, y0 + dy + y);
                if cx < 0 || cy < 0 || cx >= crop.w as i32 || cy >= crop.h as i32 {
                    return false;
                }
                let q = crop.px(cx as u32, cy as u32);
                let want = |c: u8| if as_drawn { crate::itemicons::drawn(c) } else { c };
                if !same_colour(&q, &[want(p[0]), want(p[1]), want(p[2])]) {
                    return false;
                }
            }
        }
        drawn >= SEARCH_ICON_MIN
    };
    let shown: Vec<usize> = (0..choices.len()).filter(|&i| (-1..=1).any(|dy| (-1..=1).any(|dx| shows(&icons[i], dx, dy, true) || shows(&icons[i], dx, dy, false)))).collect();
    match shown.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// Whether an item may carry these cards: as many slots as cards, as far as the client's
/// descriptions say (see `itemdesc`); an item without a known count may.
fn fits_slots(item: &str, cards: &[String]) -> bool {
    crate::itemdesc::get(item).and_then(|i| i.slots).is_none_or(|s| s as usize >= cards.len())
}

/// A store's title from the Shop Search's column, its dots where the window cut it as the window
/// draws them ("and mo...", read "and mo.." or "and mo,.."), after a space where the cut left one
/// ("+9 Sub Archer ..."); `None` without a letter or digit.
fn search_shop(t: &str) -> Option<String> {
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = t.trim_end_matches(['.', ',', '…']);
    let t = if cut.len() + 2 <= t.len() || t.ends_with('…') { format!("{cut}...") } else { t.clone() };
    (t.chars().any(char::is_alphanumeric) && t.chars().count() <= 40).then_some(t)
}

/// Whether the Shop Search's row shows its price in the client's price font in its place (`prices`:
/// those the window's pixels show, `head`: where its column head is).
fn search_row_priced(head: (f32, f32), row: &SearchRow, prices: &[PriceCell]) -> bool {
    let (hx, hy) = head;
    let mid = hy + SEARCH_ROW0 + SEARCH_ROW_H * row.index as f32 + SEARCH_ROW_H / 2.0;
    prices.iter().any(|c| c.value == row.row.price && c.rect.x as f32 >= hx + SEARCH_BORDERS[3] - 4.0 && (c.rect.y as f32 + 5.5 - mid).abs() <= 8.0)
}

/// The picture of the item of the Shop Search's row `index` ([`SEARCH_ICON_X`]) with two pixels
/// around it, as [`search_icon_item`] takes it with the head at (2 - `SEARCH_ICON_X`, 2 -
/// `SEARCH_ROW0`) and row 0.
fn search_row_icon(crop: &Rgba, head: (f32, f32), index: usize) -> Option<Rgba> {
    let (hx, hy) = head;
    let top = hy + SEARCH_ROW0 + SEARCH_ROW_H * index as f32;
    let (ix, iy) = ((hx + SEARCH_ICON_X) as i32 - 2, top as i32 - 2);
    (ix >= 0 && iy >= 0 && ix as u32 + 28 <= crop.w && iy as u32 + 28 <= crop.h).then(|| crop.crop(ix, iy, 28, 28))
}

/// The light blue the Shop Search draws its picked row on (206, 222, 255), also where the window
/// is drawn see-through over the ground (200, 208, 224 in 4006_panel.png): light, and bluer than
/// red by a good bit. The other rows are white or grey there.
fn search_blue(p: [u8; 4]) -> bool {
    let (r, g, b) = (p[0] as i32, p[1] as i32, p[2] as i32);
    r >= 175 && b >= 215 && b - r >= 16 && (r..=b).contains(&g)
}

/// The row of the Shop Search's page drawn on light blue in a picture `crop` of its window: the
/// one picked. `head`: where its column head is (see [`SearchScan::head`]).
pub fn search_picked(crop: &Rgba, head: (f32, f32)) -> Option<usize> {
    let (hx, hy) = head;
    // The share of light blue in row `k` between the column borders `a` and `b`.
    let share = |k: usize, a: usize, b: usize| -> f32 {
        let (x0, x1) = ((hx + SEARCH_BORDERS[a] + 3.0).max(0.0) as u32, ((hx + SEARCH_BORDERS[b] - 3.0).max(0.0) as u32).min(crop.w));
        let top = hy + SEARCH_ROW0 + SEARCH_ROW_H * k as f32;
        let (y0, y1) = ((top + 4.0).max(0.0) as u32, ((top + SEARCH_ROW_H - 4.0).max(0.0) as u32).min(crop.h));
        let (mut n, mut hit) = (0u32, 0u32);
        for y in y0..y1 {
            for x in (x0..x1).step_by(2) {
                n += 1;
                hit += search_blue(crop.px(x, y)) as u32;
            }
        }
        if n == 0 {
            0.0
        } else {
            hit as f32 / n as f32
        }
    };
    let blue: Vec<usize> = (0..SEARCH_ROWS).filter(|&k| share(k, 0, SEARCH_BORDERS.len() - 1) >= 0.5).collect();
    match blue.as_slice() {
        [k] => return Some(*k),
        [] => {}
        _ => return None,
    }
    // The item window of the row clicked over the search, where the client finds no room beside
    // it, leaves only some of the row's columns to see (Mafioso's Shop Search, 18.10.2026
    // 10:51: HighEquip's ring on light blue in its store's column, 23 % of the whole row; no row
    // was picked in 347 of 995 reads, and none of the rings opened went out); the cursor and the
    // game's tooltip over the row take some of the rest (46 % of the store's column of "very
    // nice price" at 10:51:16). One row light blue in a third of a column or more, no other row
    // in any column more than a few specks (the window's edge beside the prices, 6 %).
    let cols: Vec<f32> = (0..SEARCH_ROWS).map(|k| (0..SEARCH_BORDERS.len() - 1).map(|c| share(k, c, c + 1)).fold(0.0, f32::max)).collect();
    let lit: Vec<usize> = (0..SEARCH_ROWS).filter(|&k| cols[k] >= 0.3).collect();
    match lit.as_slice() {
        [k] if (0..SEARCH_ROWS).all(|j| j == *k || cols[j] < 0.15) => Some(*k),
        _ => None,
    }
}

/// Whether the game's tooltip of a row (a grey box with the row's item, 119, 119, 119 on white,
/// 96, 104, 119 on the light blue) stands over the store and item columns of the Shop Search in
/// `crop` (its column head at `head`): the mouse is over its rows. The light blue stays on the
/// last row the mouse crossed when it leaves the list, and an item window opened then is another
/// window's: Mafioso's own ring of the inventory, right-clicked while "Pix Shop" was on light
/// blue (18.10.2026 00:48:48), whose tooltip stood over the inventory. A row tooltip has 158 of
/// its pixels on a line within these columns, that one 49.
pub fn search_tip(crop: &Rgba, head: (f32, f32)) -> bool {
    let (hx, hy) = head;
    let (x0, x1) = ((hx + SEARCH_BORDERS[0]).max(0.0) as u32, ((hx + SEARCH_BORDERS[2]).max(0.0) as u32).min(crop.w));
    // The first row's stands over the column head ("+7 GODLIKE IT...", 17.10.2026 14:55:50).
    let (y0, y1) = ((hy + SEARCH_ROW0 - SEARCH_ROW_H).max(0.0) as u32, ((hy + SEARCH_ROW0 + SEARCH_ROW_H * SEARCH_ROWS as f32).max(0.0) as u32).min(crop.h));
    let grey = |p: [u8; 4]| {
        let (r, g, b) = (p[0] as i32, p[1] as i32, p[2] as i32);
        (80..=140).contains(&r) && (80..=140).contains(&g) && (80..=140).contains(&b) && (r - g).abs() <= 10 && (0..=16).contains(&(b - g)) && b >= r
    };
    (y0..y1).any(|y| (x0..x1).filter(|&x| grey(crop.px(x, y))).count() >= ROW_TIP_PIXELS)
}

/// Pixels of a row's tooltip on one line over the search's store and item columns at least
/// (see [`search_tip`]).
const ROW_TIP_PIXELS: usize = 100;

/// A radio button of the Shop Search's "Type": a black ring 14 x 12 px (per row the columns that
/// are black), filled blue when it is set, white inside when not.
const RADIO: [&[u32]; 12] = [&[5, 6, 7, 8], &[3, 4, 9, 10], &[2, 11], &[2, 11], &[1, 12], &[1, 12], &[1, 12], &[1, 12], &[2, 11], &[2, 11], &[3, 4, 9, 10], &[5, 6, 7, 8]];

/// The radio button of the classic look: a light grey-blue ring (189, 198, 222) 12 x 12 px,
/// a blue dot (115, 189, 231) inside when it is set (install a25c7b1b, 17.10.2026).
const RADIO_CLASSIC: [&[u32]; 12] = [
    &[2, 3, 4, 5, 6, 7, 8, 9],
    &[1, 10],
    &[0, 11],
    &[0, 11],
    &[0, 11],
    &[0, 11],
    &[0, 11],
    &[0, 11],
    &[0, 11],
    &[0, 11],
    &[1, 10],
    &[2, 3, 4, 5, 6, 7, 8, 9],
];

fn classic_ring(p: [u8; 4]) -> bool {
    p[0].abs_diff(189) <= 8 && p[1].abs_diff(198) <= 8 && p[2].abs_diff(222) <= 8
}

/// What the Shop Search lists, from its radio buttons in a picture `crop` of its window: vending
/// shops when "Sell" is set, buying stores when "Buy" is. The two buttons stand 40 px apart, 64
/// and 24 px left of the column head "Shop Name" and 45 px above its top (all 13 captures and
/// the screenshot), "Sell" the left one; black rings in the Zero look, light ones in the classic
/// look, where none was seen and not one row of 62 searches went out (17.10.2026). `None`
/// unless exactly two such rings are seen, one filled and one white.
pub fn search_kind(crop: &Rgba, head: (f32, f32)) -> Option<StoreKind> {
    radio_kind(crop, head, &RADIO, is_ink).or_else(|| radio_kind(crop, head, &RADIO_CLASSIC, classic_ring))
}

/// [`search_kind`] for rings drawn as `ring` (per row the columns that are ring) in pixels `on`.
fn radio_kind(crop: &Rgba, head: (f32, f32), ring: &[&[u32]], on: fn([u8; 4]) -> bool) -> Option<StoreKind> {
    let (hx, hy) = head;
    let ink_at = |x: u32, y: u32| x < crop.w && y < crop.h && on(crop.px(x, y));
    let inside: Vec<(u32, u32)> = ring
        .iter()
        .enumerate()
        .flat_map(|(dy, cols)| (cols[0] + 1..cols[cols.len() - 1]).filter(move |dx| !cols.contains(dx)).map(move |dx| (dx, dy as u32)))
        .collect();
    // (x, y, blue pixels inside, white pixels inside)
    let mut rings: Vec<(u32, u32, usize, usize)> = Vec::new();
    for y0 in (hy - 62.0).max(0.0) as u32..(hy - 25.0).max(0.0) as u32 {
        for x0 in (hx - 90.0).max(0.0) as u32..(hx + 10.0).max(0.0) as u32 {
            let drawn = ring.iter().enumerate().all(|(dy, cols)| cols.iter().all(|&dx| ink_at(x0 + dx, y0 + dy as u32)));
            if !drawn || inside.iter().any(|&(dx, dy)| ink_at(x0 + dx, y0 + dy)) {
                continue;
            }
            let px: Vec<[u8; 4]> = inside.iter().map(|&(dx, dy)| crop.px(x0 + dx, y0 + dy)).collect();
            let blue = px.iter().filter(|p| p[2] as i32 > p[0] as i32 + 30 && p[2] > 100).count();
            let white = px.iter().filter(|p| p[..3].iter().all(|&c| c >= 225)).count();
            rings.push((x0, y0, blue, white));
        }
    }
    let [sell, buy] = rings.as_slice() else { return None };
    if sell.1.abs_diff(buy.1) > 1 || !(38..=42).contains(&buy.0.saturating_sub(sell.0)) {
        return None;
    }
    let set = |r: &(u32, u32, usize, usize)| r.2 >= 30;
    let unset = |r: &(u32, u32, usize, usize)| r.2 == 0 && r.3 >= 50;
    match (set(sell) && unset(buy), unset(sell) && set(buy)) {
        (true, false) => Some(StoreKind::Vending),
        (false, true) => Some(StoreKind::Buying),
        _ => None,
    }
}

/// Whether the pixels of a read window `crop` confirm a row of the Shop Search ([`parse_search`]
/// reads only the OCR's lines): its price is one read from the pixels ([`price_cells`]) at its
/// height, and every dark pixel in its columns of the shop, the item and the amount lies in a
/// line the OCR read in the row. A cursor or a tooltip over the row, and letters the OCR lost
/// ("+9 Subjugation Team's" of "+9 Subjugation Team's Ar..."), leave dark pixels outside. A
/// column whose text the pixels gave ([`SearchRow::titled`], [`SearchRow::named`]) holds that
/// text and nothing else by that reading ([`search_cell`]), whatever the OCR made of it.
pub fn search_row_sure(crop: &Rgba, lines: &[TextLine], scan: &SearchScan, row: &SearchRow, prices: &[PriceCell]) -> bool {
    let (hx, hy) = scan.head;
    let b = SEARCH_BORDERS.map(|d| hx + d);
    let top = hy + SEARCH_ROW0 + SEARCH_ROW_H * row.index as f32;
    if !search_row_priced(scan.head, row, prices) {
        return false;
    }
    let boxes: Vec<[f32; 4]> = row
        .row
        .lines
        .iter()
        .map(|&i| {
            let l = &lines[i];
            [l.x - 3.0, l.y - 3.0, l.x + l.w + 3.0, l.y + l.h + 3.0]
        })
        .collect();
    let (y0, y1) = ((top + 3.0).max(0.0) as u32, ((top + SEARCH_ROW_H - 3.0).max(0.0) as u32).min(crop.h));
    let (x0, x1) = ((b[0] + 3.0).max(0.0) as u32, ((b[3] - 3.0).max(0.0) as u32).min(crop.w));
    // The amount the pixels read as the row has it explains its cell's ink as a title or a name
    // read from them does (the OCR may have no line there, see `search_row`).
    let counted = row.row.amount.is_some() && search_cell(crop, scan.head, row.index, 2).and_then(|t| t.trim().parse::<u32>().ok()) == row.row.amount;
    let pixels = |fx: f32| (row.titled && fx < b[1]) || (row.named && fx > b[1] && fx < b[2]) || (counted && fx > b[2] && fx < b[3]);
    let mut stray = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let (fx, fy) = (x as f32, y as f32);
            if b[1..3].iter().any(|&bx| (fx - bx).abs() <= 3.0) || pixels(fx) || !is_ink(crop.px(x, y)) {
                continue;
            }
            if !boxes.iter().any(|r| fx >= r[0] && fx <= r[2] && fy >= r[1] && fy <= r[3]) {
                stray += 1;
            }
        }
    }
    stray <= 2
}

/// The client's list font (the Shop Search's rows, the stores' item names), a font of single
/// pixels: per character its columns with ink, over the 13 rows from 10 above the baseline to 2
/// below it. Cut from the checked texts of the market captures (the items' names and the stores'
/// titles of 341 lines, each character drawn alike every time, no two alike); "|" from two
/// captures' "162|103"; the digits are the inventory's (`inventory::GLYPHS`, rows 1 to 13).
const LIST_FONT: [(char, [&str; 13]); 56] = [
    ('(', ["...", "..#", ".#.", ".#.", "#..", "#..", "#..", "#..", "#..", "#..", ".#.", ".#.", "..#"]),
    (')', ["...", "#..", ".#.", ".#.", "..#", "..#", "..#", "..#", "..#", "..#", ".#.", ".#.", "#.."]),
    ('+', [".......", ".......", ".......", ".......", "...#...", "...#...", "...#...", "#######", "...#...", "...#...", "...#...", ".......", "......."]),
    ('-', ["...", "...", "...", "...", "...", "...", "...", "###", "...", "...", "...", "...", "..."]),
    ('.', [".", ".", ".", ".", ".", ".", ".", ".", ".", "#", "#", ".", "."]),
    ('>', ["......", "......", "......", "......", "#.....", ".##...", "...##.", ".....#", "...##.", ".##...", "#.....", "......", "......"]),
    ('A', [".......", ".......", "...#...", "..#.#..", "..#.#..", "..#.#..", ".#...#.", ".#...#.", ".#####.", "##...##", "#.....#", ".......", "......."]),
    ('B', ["......", "......", "#####.", "#....#", "#....#", "#....#", "#####.", "#....#", "#....#", "#....#", "#####.", "......", "......"]),
    ('C', ["......", "......", "..####", ".#....", "#.....", "#.....", "#.....", "#.....", "#.....", ".#....", "..####", "......", "......"]),
    ('D', [".......", ".......", "#####..", "#....#.", "#.....#", "#.....#", "#.....#", "#.....#", "#.....#", "#....#.", "#####..", ".......", "......."]),
    ('E', ["......", "......", "######", "#.....", "#.....", "#.....", "######", "#.....", "#.....", "#.....", "######", "......", "......"]),
    ('F', [".....", ".....", "#####", "#....", "#....", "#....", "#####", "#....", "#....", "#....", "#....", ".....", "....."]),
    ('G', [".......", ".......", "..####.", ".#....#", "#......", "#......", "#...###", "#.....#", "#.....#", ".#....#", "..#####", ".......", "......."]),
    ('H', [".......", ".......", "#.....#", "#.....#", "#.....#", "#.....#", "#######", "#.....#", "#.....#", "#.....#", "#.....#", ".......", "......."]),
    ('I', ["...", "...", "###", ".#.", ".#.", ".#.", ".#.", ".#.", ".#.", ".#.", "###", "...", "..."]),
    ('J', ["....", "....", ".###", "...#", "...#", "...#", "...#", "...#", "...#", "...#", "###.", "....", "...."]),
    ('K', ["......", "......", "#....#", "#...#.", "#..#..", "#.#...", "##....", "#.#...", "#..#..", "#...#.", "#....#", "......", "......"]),
    ('L', [".....", ".....", "#....", "#....", "#....", "#....", "#....", "#....", "#....", "#....", "#####", ".....", "....."]),
    ('M', ["........", "........", "##....##", "##....##", "#.#..#.#", "#.#..#.#", "#.#..#.#", "#..##..#", "#..##..#", "#......#", "#......#", "........", "........"]),
    ('N', [".......", ".......", "##....#", "##....#", "#.#...#", "#.#...#", "#..#..#", "#...#.#", "#...#.#", "#....##", "#....##", ".......", "......."]),
    ('O', ["........", "........", "..####..", ".#....#.", "#......#", "#......#", "#......#", "#......#", "#......#", ".#....#.", "..####..", "........", "........"]),
    ('P', ["......", "......", "#####.", "#....#", "#....#", "#....#", "#....#", "#####.", "#.....", "#.....", "#.....", "......", "......"]),
    ('R', ["......", "......", "####..", "#...#.", "#...#.", "#...#.", "####..", "#..#..", "#..##.", "#...#.", "#....#", "......", "......"]),
    ('S', ["......", "......", ".####.", "#....#", "#.....", "#.....", ".####.", ".....#", ".....#", "#....#", ".####.", "......", "......"]),
    ('T', [".......", ".......", "#######", "...#...", "...#...", "...#...", "...#...", "...#...", "...#...", "...#...", "...#...", ".......", "......."]),
    ('U', [".......", ".......", "#.....#", "#.....#", "#.....#", "#.....#", "#.....#", "#.....#", "#.....#", ".#...#.", "..###..", ".......", "......."]),
    ('V', [".......", ".......", "#.....#", "#.....#", ".#...#.", ".#...#.", ".#...#.", "..#.#..", "..#.#..", "..#.#..", "...#...", ".......", "......."]),
    ('W', ["...........", "...........", "#....#....#", "#....#....#", ".#..#.#..#.", ".#..#.#..#.", ".#..#.#..#.", ".#.#...#.#.", "..##...##..", "..#.....#..", "..#.....#..", "...........", "..........."]),
    ('Y', [".......", ".......", "#.....#", ".#...#.", ".#...#.", "..#.#..", "...#...", "...#...", "...#...", "...#...", "...#...", ".......", "......."]),
    ('[', ["...", "###", "#..", "#..", "#..", "#..", "#..", "#..", "#..", "#..", "#..", "#..", "###"]),
    ('\'', [".", "#", "#", "#", ".", ".", ".", ".", ".", ".", ".", ".", "."]),
    (']', ["...", "###", "..#", "..#", "..#", "..#", "..#", "..#", "..#", "..#", "..#", "..#", "###"]),
    ('a', [".....", ".....", ".....", ".....", ".###.", "....#", "....#", ".####", "#...#", "#...#", ".####", ".....", "....."]),
    ('b', ["......", "#.....", "#.....", "#.....", "#.###.", "##...#", "#....#", "#....#", "#....#", "#....#", "#####.", "......", "......"]),
    ('c', [".....", ".....", ".....", ".....", ".####", "#....", "#....", "#....", "#....", "#....", ".####", ".....", "....."]),
    ('d', ["......", ".....#", ".....#", ".....#", ".#####", "#....#", "#....#", "#....#", "#....#", "#...##", ".###.#", "......", "......"]),
    ('e', ["......", "......", "......", "......", ".####.", "#....#", "#....#", "######", "#.....", "#....#", ".####.", "......", "......"]),
    ('f', ["....", "..##", ".#..", ".#..", "####", ".#..", ".#..", ".#..", ".#..", ".#..", ".#..", "....", "...."]),
    ('g', ["......", "......", "......", "......", ".#####", "#....#", "#....#", "#....#", "#....#", "#...##", ".###.#", ".....#", ".####."]),
    ('h', ["......", "#.....", "#.....", "#.....", "#.###.", "##...#", "#....#", "#....#", "#....#", "#....#", "#....#", "......", "......"]),
    ('i', [".", ".", "#", ".", "#", "#", "#", "#", "#", "#", "#", ".", "."]),
    ('k', [".....", "#....", "#....", "#....", "#...#", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "#...#", ".....", "....."]),
    ('l', [".", "#", "#", "#", "#", "#", "#", "#", "#", "#", "#", ".", "."]),
    ('m', [".........", ".........", ".........", ".........", "####.###.", "#...#...#", "#...#...#", "#...#...#", "#...#...#", "#...#...#", "#...#...#", ".........", "........."]),
    ('n', ["......", "......", "......", "......", "#.###.", "##...#", "#....#", "#....#", "#....#", "#....#", "#....#", "......", "......"]),
    ('o', ["......", "......", "......", "......", ".####.", "#....#", "#....#", "#....#", "#....#", "#....#", ".####.", "......", "......"]),
    ('p', ["......", "......", "......", "......", "#.###.", "##...#", "#....#", "#....#", "#....#", "#....#", "#####.", "#.....", "#....."]),
    ('r', ["...", "...", "...", "...", "#.#", "##.", "#..", "#..", "#..", "#..", "#..", "...", "..."]),
    ('s', ["....", "....", "....", "....", ".###", "#...", "#...", ".##.", "...#", "...#", "###.", "....", "...."]),
    ('t', ["....", "....", ".#..", ".#..", "####", ".#..", ".#..", ".#..", ".#..", ".#..", "..##", "....", "...."]),
    ('u', ["......", "......", "......", "......", "#....#", "#....#", "#....#", "#....#", "#....#", "#...##", ".###.#", "......", "......"]),
    ('v', [".....", ".....", ".....", ".....", "#...#", "#...#", ".#.#.", ".#.#.", ".#.#.", "..#..", "..#..", ".....", "....."]),
    ('w', [".........", ".........", ".........", ".........", "#...#...#", "#...#...#", ".#.#.#.#.", ".#.#.#.#.", ".#.#.#.#.", "..#...#..", "..#...#..", ".........", "........."]),
    ('x', [".....", ".....", ".....", ".....", "#...#", ".#.#.", ".#.#.", "..#..", ".#.#.", ".#.#.", "#...#", ".....", "....."]),
    ('y', [".....", ".....", ".....", ".....", "#...#", "#...#", ".#.#.", ".#.#.", ".#.#.", "..#..", "..#..", "..#..", ".#..."]),
    ('|', [".", "#", "#", "#", "#", "#", "#", "#", "#", "#", "#", "#", "#"]),
];

/// A character's glyph in the list font ([`LIST_FONT`]): its 13 rows, its columns with ink only.
fn list_glyph(c: char) -> Option<Vec<&'static str>> {
    if c.is_ascii_digit() {
        let (_, rows) = crate::inventory::GLYPHS.iter().find(|(d, _)| *d == c)?;
        let rows = &rows[1..14];
        let inked = |x: usize| rows.iter().any(|r| r.as_bytes()[x] == b'#');
        let (a, b) = ((0..rows[0].len()).find(|&x| inked(x))?, (0..rows[0].len()).rfind(|&x| inked(x))?);
        return Some(rows.iter().map(|r| &r[a..=b]).collect());
    }
    LIST_FONT.iter().find(|(d, _)| *d == c).map(|(_, rows)| rows.to_vec())
}

/// Whether the pixels of the Shop Search's row `row` in a picture `crop` of its window show its
/// store's title exactly as read ([`SearchRow::shop`]). A title read from the pixels
/// ([`SearchRow::titled`]) is sure as it is. The OCR's needs confirming: the OCR misreads
/// letters inside its box ("162 | 103" and "162 103" for "162|103", "BiG shop" for "BiG Shop",
/// "+9 Sub Archer" for "+9 Sub Archer ..."), and the server tells stores by their titles. The
/// column's ink in runs of columns with ink: the font leaves 1 to 3 empty columns between two
/// letters of a word, 4 to 7 for a space, none after an "f" (its bar touches the next letter:
/// "ff" of "Stuff" is one run). Each run is the glyphs of the title's next letters in the
/// client's list font ([`list_glyph`]) side by side on one baseline, the spaces where the title
/// has them, nothing else in the cell. A title with a character the font table does not know,
/// or with two spaces in a row, is not sure.
pub fn search_shop_sure(crop: &Rgba, scan: &SearchScan, row: &SearchRow) -> bool {
    if row.titled {
        return true;
    }
    let (hx, hy) = scan.head;
    let top = hy + SEARCH_ROW0 + SEARCH_ROW_H * row.index as f32;
    let (x0, x1) = ((hx + SEARCH_BORDERS[0] + 3.0).max(0.0) as u32, ((hx + SEARCH_BORDERS[1] - 3.0).max(0.0) as u32).min(crop.w));
    let (y0, y1) = ((top + 2.0).max(0.0) as u32, ((top + SEARCH_ROW_H - 2.0).max(0.0) as u32).min(crop.h));
    if x0 >= x1 || y0 + 13 > y1 || row.shop.starts_with(' ') || row.shop.ends_with(' ') || row.shop.contains("  ") {
        return false;
    }
    let ink = |x: u32, y: u32| is_ink(crop.px(x, y));
    // The runs of columns with ink.
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for x in x0..x1 {
        if (y0..y1).any(|y| ink(x, y)) {
            match runs.last_mut() {
                Some(c) if c.1 + 1 == x => c.1 = x,
                _ => runs.push((x, x)),
            }
        }
    }
    // The baseline: where most runs end.
    let mut ends: Vec<u32> = runs.iter().filter_map(|&(a, b)| (y0..y1).rev().find(|&y| (a..=b).any(|x| ink(x, y)))).collect();
    ends.sort_unstable();
    let Some(base) = ends.chunk_by(|a, b| a == b).max_by_key(|run| run.len()).map(|run| run[0]) else { return false };
    if base < y0 + 10 || base + 2 >= y1 {
        return false;
    }
    // The title's characters, their glyphs, and which of them end a word before a space.
    let text: Vec<char> = row.shop.chars().filter(|c| *c != ' ').collect();
    let mut spaced = vec![false; text.len()];
    let mut n = 0;
    for c in row.shop.chars() {
        match c {
            ' ' => spaced[n - 1] = true,
            _ => n += 1,
        }
    }
    let Some(glyphs) = text.iter().map(|&c| list_glyph(c)).collect::<Option<Vec<_>>>() else { return false };
    // Whether the run (a, b) shows the glyphs of the `k` characters from `i` on, side by side.
    let shows = |(a, b): (u32, u32), i: usize, k: usize| {
        let gs = &glyphs[i..i + k];
        gs.iter().map(|g| g[0].len() as u32).sum::<u32>() == b - a + 1
            && (y0..y1).all(|y| {
                let r = y as i64 + 10 - base as i64;
                let mut x = a;
                gs.iter().all(|g| {
                    let w = g[0].len() as u32;
                    let ok = (0..w).all(|dx| ((0..13).contains(&r) && g[r as usize].as_bytes()[dx as usize] == b'#') == ink(x + dx, y));
                    x += w;
                    ok
                })
            })
    };
    let mut i = 0;
    for (r, &run) in runs.iter().enumerate() {
        // One glyph, or up to three touching ones of one word.
        let Some(k) = (1..=3).take_while(|&k| i + k <= text.len() && !spaced[i..i + k - 1].contains(&true)).find(|&k| shows(run, i, k)) else { return false };
        i += k;
        if let Some(next) = runs.get(r + 1) {
            let gap = next.0 - run.1 - 1;
            let ok = if spaced[i - 1] { (4..=7).contains(&gap) } else { gap <= 3 };
            if !ok {
                return false;
            }
        }
    }
    i == text.len()
}

/// Words of an item's "Type" in the client's description that are no equipment: what has no
/// refine, options or enchantments (cards, ammunition, eggs, pet gear).
const NOT_GEAR: &[&str] = &["card", "arrow", "bullet", "ammunition", "kunai", "cannonball", "grenade", "throwing", "monster egg", "taming item", "getporing", "pet equipment"];

/// Whether the game's client describes an item as a piece of equipment (see `itemdesc`): card
/// slots, an "Equippable by" line or a "Type" of equipment ("Accessory", "Armor", "Bow",
/// "Costume" …). `None` while the client is not read, for items it does not know and for items
/// without a description.
pub fn described_gear(item: &str) -> Option<bool> {
    use crate::itemdesc::{self, Kind};
    let it = itemdesc::get(item)?;
    if it.kind != Kind::Item {
        return Some(false);
    }
    if it.slots.is_some_and(|s| s > 0) || item.starts_with("[Costume]") {
        return Some(true);
    }
    let mut known = false;
    let mut gear = false;
    for line in it.texts.iter().flat_map(|t| t.lines.iter()) {
        let f = fold(&itemdesc::plain(line));
        known |= !f.is_empty();
        gear |= f.starts_with("equippable by") || f.starts_with("equipable by");
        if let Some(t) = f.strip_prefix("type ").or_else(|| f.strip_prefix("class ")) {
            gear |= !NOT_GEAR.iter().any(|w| t.starts_with(w));
        }
    }
    known.then_some(gear)
}

/// Whether a row of the Shop Search is a piece of equipment, whose options and enchantments only
/// its item window shows: shown with a refine, slots or cards, or an item `described` as
/// equipment (default [`described_gear`]). `None` when that is not known.
fn search_gear(r: &SearchRow, described: fn(&str) -> Option<bool>) -> Option<bool> {
    if crate::gear::bare(&r.row.item) && r.row.cards.is_empty() {
        return Some(false);
    }
    // The server's list of gear, as for the stores' rows (see `is_equipment`).
    if crate::gear::is_gear(&r.row.item) {
        return Some(true);
    }
    if r.row.item.starts_with('+') || r.name.contains('[') || !r.row.cards.is_empty() {
        return Some(true);
    }
    described(split_refine(&r.row.item).1)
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

/// The name part of a row: stray marks of icons and separators off its ends. A closing bracket
/// starts no name: in front of one it is what is left of the icon's count the OCR read as "1)"
/// (the "1" goes as the count, see [`name_span`]), and it hid the refine behind it: ") +9
/// Subjugation Team's Armor" was no "+9" (SerkMVP's +9 armors at 14,000,000 and 19,000,000 z went
/// in as plain Subjugation Team's Armor, 19.10.2026 22:20:40; StrawberryFarmer2's at 28,000,000
/// z, 17.10. 17:34:40).
fn clean_name(s: &str) -> String {
    let t = s.trim_matches(|c: char| !(c.is_alphanumeric() || matches!(c, '+' | '[' | ']' | '\'' | ')' | '(')));
    let t = t.trim_start_matches(|c: char| !(c.is_alphanumeric() || matches!(c, '+' | '[' | '\'' | '(')));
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

#[cfg(test)]
thread_local! {
    /// The rows [`parse_store`] left waiting for a price shown with its "z" (item, price).
    static NO_Z: std::cell::RefCell<Vec<(String, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Reads the item rows and the kind of a store from the OCR lines of a window.
pub fn parse_store(lines: &[TextLine], db: &mut Prices) -> StoreScan {
    let mut scan = StoreScan::default();
    // A Shop Search window in the read: its lines are no part of a store beside it. They are
    // emptied rather than dropped, so the rows' line numbers stay those of `lines`. Where its
    // column heads were not read, its words still say that "Shop Name" may be its column.
    let area = search_area(lines);
    let searching = area.is_none() && lines.iter().any(|l| search_word(&l.text));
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
        let found: Vec<&'static str> = words.iter().copied().filter(|w| all.split(" | ").any(|l| format!(" {} ", l).contains(&format!(" {} ", fold(w))))).collect();
        scan.words.extend(&found);
        !found.is_empty()
    };
    let buying = has(BUYING_WORDS, &mut scan);
    let vending = has(VENDING_WORDS, &mut scan);
    // The player's own store being set up (see `OWN_VENDING_SETUP`): what kind it is.
    let own_setup = if has(OWN_VENDING_SETUP, &mut scan) {
        Some(StoreKind::Vending)
    } else if has(OWN_BUYING_SETUP, &mut scan) {
        Some(StoreKind::Buying)
    } else {
        None
    };
    // The Shop Search's "Shop Name" is a column head, no field of the player's own store.
    scan.own = !searching && (has(OWN_WORDS, &mut scan) || own_setup.is_some());
    let mut cart = has(CART_WORDS, &mut scan);
    let cart_lines: Vec<usize> = if cart { Vec::new() } else { (0..lines.len()).filter(|&i| cart_line(&lines[i].text)).collect() };
    if !cart_lines.is_empty() {
        cart = true;
        scan.words.push(CART_WORDS[0]);
        scan.keep.extend(&cart_lines);
    }
    let npc_shop = has(NPC_SHOP_WORDS, &mut scan) || lines.iter().any(|l| npc_sale_title(&l.text));
    let npc_word = npc_shop || all.split(" | ").any(|l| l.split(' ').any(|w| w == "npc"));
    let button = |words: &[&str]| lines.iter().any(|l| ui_line(&l.text) && fold(&l.text).split(' ').any(|w| words.contains(&w)));
    let (buy_btn, sell_btn) = (button(BUY_BUTTONS), button(SELL_BUTTONS));

    // The purchase list beside another player's store ("Buying Items" over the pieces picked,
    // each with the store's price and the number picked, "Fly Wing 250 z" with its "x55"): no
    // rows of the store, which has them already. Its lines are no part of the rows (they stand at
    // the height of the store's rows), where the store's prices are left of it.
    let cart_area = lines
        .iter()
        .find(|l| cart_line(&l.text) || CART_WORDS.iter().any(|w| format!(" {} ", fold(&l.text)).contains(&format!(" {} ", fold(w)))))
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
        // own prices and counts. In the setup windows of the player's own store it stands before
        // the price (the count on the icon, the purchase's "4 ea"): what follows is the world
        // beside the window (a shop sign's "Books 7% ASPD" gave RiceCakeSeller's Nordium Plate
        // the amount 7, 17.10.2026 20:54).
        let next_price = nums[pi + 1..].iter().find(|n| is_price(n)).map_or(text.len(), |n| n.start);
        let own = |n: &Num| n.start < if own_setup.is_some() { nums[pi].start } else { next_price };
        let amount_tok = nums.iter().enumerate().find(|(i, n)| *i != pi && own(n) && (n.amount || n.amount_label) && (1..=MAX_AMOUNT as u64).contains(&n.value));
        // Without a mark, a single other plain number is the amount; not in another player's
        // vending window, which writes no amounts (the count is drawn over the item's icon, and
        // what the OCR makes of it is mostly wrong: "96" for 16, "45" for 152).
        let amount_tok = amount_tok.or_else(|| {
            let plain: Vec<(usize, &Num)> = nums.iter().enumerate().filter(|(i, n)| *i != pi && !is_price(n) && !n.mult && (own_setup.is_none() || own(n))).collect();
            match plain.as_slice() {
                [(i, n)] if !cart && own(n) && (1..=MAX_AMOUNT as u64).contains(&n.value) => Some((*i, *n)),
                _ => None,
            }
        });
        let (name_start, name_end) = name_span(&text, &nums);
        // The setup windows of the player's own store write "Price:" between name and price.
        let raw = text[name_start..name_end].trim_end();
        let raw = raw.strip_suffix("Price:").unwrap_or(raw);
        let mut name = row_name(raw);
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
        // Another player's store draws every price with its "Z", and a read shows it: the pixels
        // read the price from there (`price_cells`), the OCR reads it along ("65/000,000 z"). A
        // price read without one may be cut on its right: a window over the store hid ",000 Z"
        // and the amount, and the OCR's "125,000" of a Mobster Card at 125,000,000 z went to the
        // market (DeMone's store, the operator's tracker 1.3.298, 20.11.2026 23:03:24). Such a
        // row waits for a read that shows its price whole. The setup windows of the player's own
        // store write their prices into fields, without "Z".
        if own_setup.is_none() && !nums[pi].unit && !nums[pi].price_label {
            #[cfg(test)]
            NO_Z.with(|v| v.borrow_mut().push((item.clone(), price)));
            continue;
        }
        let amount = amount_tok.map(|(_, n)| n.value as u32);
        scan.keep.extend(row_lines.iter().copied());
        scan.rows.push(StoreRow { item, price, amount, lines: row_lines, affixes: Vec::new(), enchants: None, slots: None, cards });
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
    let top = scan.rows.iter().flat_map(|r| r.lines.iter()).map(|&i| lines[i].y).fold(f32::MAX, f32::min);
    // A window titled as another player's store ("Merchant Shop - GeForce") is his, whatever its
    // prices: an NPC's has no such title. GeForce's 92 Old Blue Box for 9,999 z (an NPC sells
    // them for 10,000) made his store with a Pupa Card and three costumes an NPC's, and none of
    // its rows went out (16.10.2026 10:14); a player bought such boxes and the market had none.
    // Also one whose first words another window covers ("…Shop - 100Merchant", see
    // `pixel_title_covered`).
    let player_title = lines.iter().any(|l| l.y < top && (store_title(&l.text) || crate::market::covered_title(&l.text).is_some()));
    scan.npc = npc_shop || (!player_title && (npc_word || (npc_like > 0 && npc_like * 2 >= known)));
    // Another player's title over the rows: they are his, whatever the player's own setup window
    // beside says (NuclearCat's store over Swallnetic's "Opening purchase shop", see below).
    if player_title && own_setup.is_some() {
        scan.own = false;
    }
    if !scan.own && !scan.npc {
        // The window's title names the merchant ("Merchant Shop - Name"). The store's own title
        // is not in the window, only on the sign above the merchant: anything else up there is
        // the title bar misread ("Merchant op—Lisel_Hexe", "Merc ant") or an icon's count over a
        // row ("7 • 1 f Token"), never the store's title.
        scan.merchant = lines
            .iter()
            .filter(|l| l.y < top)
            .filter_map(|l| merchant_in_title(&l.text).or_else(|| crate::market::covered_title(&l.text).map(|(_, n)| n)).map(|n| (l.y, n)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|x| x.1);
    }
    // That title is only another player's vending window's: it tells the window also where an
    // item or enchant window covers its purchase list (19926, 4257_panel.png).
    let titled = lines.iter().any(|l| l.y < top && vending_title(&l.text));
    // The title over the rows names the kind of the window they are in ("Merchant Shop - " or
    // "Buying Shop - "), the words of the read may be another window's: the player's own
    // "Opening purchase shop" with its "purchase Zeny limit" over NuclearCat's vending window
    // made it a buying store (17.10.2026 08:38), and its armor and two Jur went out as bought.
    // A title whose first words another window covers tells the kind where its tail does
    // ("Laden - " ends only the German vending window's; "Shop - " ends "Merchant Shop - " and
    // "Buying Shop - "): then the words of the read do.
    let title_kind = lines
        .iter()
        .filter(|l| l.y < top)
        .filter_map(|l| {
            let vending = if store_title(&l.text) { Some(vending_title(&l.text)) } else { crate::market::covered_title(&l.text)?.0 };
            vending.map(|v| (l.y, if v { StoreKind::Vending } else { StoreKind::Buying }))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|x| x.1);

    scan.kind = match (vending, buying) {
        _ if title_kind.is_some() && !npc_shop => title_kind,
        _ if own_setup.is_some() && scan.own => own_setup,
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

/// The picked row's blue under the game's tooltip of the row under the mouse: the tooltip is a
/// see-through black box with the item's name ("Archeologist's Shoes [1] [3 Option]") over the
/// whole row. A click on a row leaves the mouse on it, so the row whose item window opens is the
/// one covered so, its price too (aaappo's three Archeologist's Shoes, 17.10.2026 12:12:18).
const PICKED_UNDER_TIP: [u8; 3] = [54, 73, 112];

fn is_picked_under_tip(p: [u8; 4]) -> bool {
    (0..3).all(|i| (p[i] as i32 - PICKED_UNDER_TIP[i] as i32).abs() <= 6)
}

/// The band of the picked row in a store window `crop`: rows that are mostly that blue over a
/// row's width, 16 to 40 of them in a block. Rows dense with text inside it (fewer blue pixels)
/// leave gaps of a few rows that do not split it (12152_panel.png: one band of 28 rows, not 17).
pub fn picked_band(crop: &Rgba) -> Option<Rect> {
    band_of(crop, false)
}

/// The band of the picked row as [`picked_band`] finds it, also where the game's tooltip lies
/// over it ([`PICKED_UNDER_TIP`]): its rows of the darkened blue count, those under the tooltip's
/// white text with half as many blue pixels (60 of the row's 190 in the capture).
fn picked_band_under_tip(crop: &Rgba) -> Option<Rect> {
    band_of(crop, true)
}

fn band_of(crop: &Rgba, under_tip: bool) -> Option<Rect> {
    let mut hits: Vec<(u32, u32, u32)> = Vec::new();
    for y in 0..crop.h {
        let (mut n, mut first, mut last, mut tip) = (0u32, u32::MAX, 0u32, 0u32);
        for x in 0..crop.w {
            let p = crop.px(x, y);
            let dim = under_tip && is_picked_under_tip(p);
            if is_picked(p) || dim {
                n += 1;
                tip += dim as u32;
                first = first.min(x);
                last = x;
            }
        }
        // The white text breaks the blue: it still covers well over half the row.
        if n >= 90 && last >= first + 150 && n * 10 >= (last - first) * 5 || tip >= 60 && last >= first + 150 {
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
/// tooltip over it) drops the whole price. The picked row's blue ([`PICKED`]) is ground, as white
/// is, also where [`picked_band`] does not find the row: a tooltip over its name and the price's
/// digits leave too little of the blue in the price's rows ("Taming Ring 1,349,000 Z" in
/// 179708_panel.png), and no price is drawn in that blue.
pub fn price_cells(crop: &Rgba) -> Vec<PriceCell> {
    price_scan(crop).0
}

/// [`price_cells`], and where a price shows its "Z" and its last digits but runs on to the left
/// into something no digit is: the mouse cursor (or a tooltip) over its first digits. Such a
/// price is dropped, but what is left of it reads as a price of its own to the OCR: Swallex's
/// client sent Usnea's Shark Family Card (8,998,000 z) at 998,000 z and at 98,000 z on
/// 17.10.2026 at 14:31, as the cursor moved over its first digits. The places of the digits
/// read and the "Z" (see [`without_cut_prices`]).
pub fn price_scan(crop: &Rgba) -> (Vec<PriceCell>, Vec<Rect>) {
    use crate::inventory::GLYPHS;
    let (w, h) = (crop.w as i32, crop.h as i32);
    if w < 24 || h < 12 {
        return (Vec::new(), Vec::new());
    }
    let mut ink = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let p = crop.px(x as u32, y as u32);
            ink[(y * w + x) as usize] = !is_light(p) && !is_picked(p) && !price_copy(crop, x as u32, y as u32);
        }
    }
    let at = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && ink[(y * w + x) as usize];
    let fits = |x0: i32, y0: i32, rows: &[&str]| rows.iter().enumerate().all(|(dy, r)| r.bytes().enumerate().all(|(dx, c)| (c == b'#') == at(x0 + dx as i32, y0 + dy as i32)));
    let col = |x: i32, y: i32| (0..11).any(|d| at(x, y + d));
    let mut out = Vec::new();
    let mut cut = Vec::new();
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
            let rect = Rect { x: left as u32, y: y as u32, w: (x + 6 - left) as u32, h: 11 };
            if !whole && text.chars().any(|c| c.is_ascii_digit()) {
                cut.push(rect);
            }
            let value = if whole { number_value(&text, 1).filter(|&(v, grouped)| v > 0 && v <= MAX_PRICE && (grouped || v < 1000)) } else { None };
            if let Some((value, _)) = value {
                out.push(PriceCell { rect, value });
            }
        }
    }
    (out, cut)
}

/// A word the OCR made of a price: digits in it, a lone z, or a few of the signs it reads the
/// thin digits as ("1,15),", "I,", "ggg", "3,9ff)").
/// A price the OCR garbled beyond its digits, groups of three kept: "agg,ggg" for "399,999"
/// (1016-1014444), "lg,ggg" for "19,999", with or without its "z".
fn garbled_price(word: &str) -> bool {
    let w = word.trim_end_matches(['z', 'Z']);
    let Some(i) = w.rfind([',', '.']) else { return false };
    w.chars().count() >= 5
        && w[i + 1..].chars().count() == 3
        && w.chars().all(|c| c.is_ascii_digit() || ",.gqaoOlIi|sSbB'".contains(c))
        && w.chars().filter(|c| c.is_ascii_digit() || "gq".contains(*c)).count() >= 3
}

fn priceish(word: &str) -> bool {
    garbled_price(word)
        || word.chars().any(|c| c.is_ascii_digit())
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
        drop_price_words(lines, &mut gone, &on, x0, 8.0);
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

/// What the OCR read at a price's place starting at `x0` out of `lines` (the lines `on` it): a
/// line that starts there, or up to `reach` pixels left of it, goes; one that starts further left
/// (a name with the price misread after it) keeps its words left of the price.
fn drop_price_words(lines: &mut [TextLine], gone: &mut [bool], on: &[usize], x0: f32, reach: f32) {
    for &i in on {
        let l = &mut lines[i];
        if l.x >= x0 - reach {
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
}

/// The OCR's prices at the places where the pixels show a price cut on its left ([`price_scan`]:
/// the cursor over its first digits) out of `lines`: what the OCR reads there is the rest of the
/// price ("998,000 z" and "98,000 z" for 8,998,000 z), never the price. The row goes without a
/// price until a read shows it whole. Reaches further left than [`with_pixel_prices`]: the
/// digits the cursor covers in part are no digits to the pixels, but may be to the OCR.
pub fn without_cut_prices(lines: &mut Vec<TextLine>, cuts: &[Rect]) {
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    let mut gone = vec![false; lines.len()];
    for c in cuts {
        let (x0, x1, ccy) = (c.x as f32, (c.x + c.w) as f32, c.y as f32 + 5.5);
        let on: Vec<usize> = (0..lines.len()).filter(|&i| !gone[i] && (cy(&lines[i]) - ccy).abs() <= 12.0 && lines[i].x < x1 + 4.0 && lines[i].x + lines[i].w > x0 - 2.0).collect();
        drop_price_words(lines, &mut gone, &on, x0, CUT_REACH);
    }
    let mut i = 0;
    lines.retain(|_| {
        i += 1;
        !gone[i - 1]
    });
}

/// How far left of a cut price's first digit read a line of the OCR may start and still be no
/// more than that price: two digits and a comma under the cursor.
const CUT_REACH: f32 = 16.0;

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
    /// The title bar read on its own, where the window shows rows of a store that may be another
    /// player's.
    pub title: Option<TitleRead>,
}

/// The title bar of a store window read on its own (see [`read_window`]): from its pixels, or by
/// the OCR as black on white.
#[derive(Clone, Debug)]
pub struct TitleRead {
    /// The picture read: the part of the window above the rows as it is for the pixels, the same
    /// as black on white ([`title_for_ocr`]) for the OCR. Kept as "<stamp>_titel.png" in dev
    /// mode.
    pub pic: Rgba,
    /// The lines: the one line the pixels give ([`pixel_title`]), or the OCR's.
    pub lines: Vec<TextLine>,
    /// Read from the pixels; the OCR was not asked for the title bar then.
    pub pixels: bool,
    /// The client's title alone, nothing drawn after it ([`pixel_title_alone`]): a store the
    /// Shop Search opened from afar, whose merchant the client does not know.
    pub alone: bool,
}

/// Reads a store window through `ocr`: the picture [`panel_for_ocr`] makes of it, with the prices
/// and the stack counts from its pixels put in ([`with_pixel_prices`], [`with_pixel_counts`]).
/// The lines of the window of the piece the character wears (opened to compare, see
/// [`EQUIPPED`]) are left out: that piece is no offer. Where an item window is open, its option
/// boxes are read once more on their own ([`read_option_boxes`]). Where it shows rows of a store
/// that may be another player's, the title bar above them is read once more: from its pixels,
/// letter by letter in the client's window font ([`pixel_title`]: 105 of the 106 merchants of the
/// market captures exactly, the OCR 54; a name the pixels cannot read leaves the merchant
/// unknown), else, where the pixels do not even show the title, by the OCR as black on white
/// ([`title_for_ocr`]): the gradient of the title bar costs the OCR letters of the merchant's name
/// in the read of the whole window (8 of 53 merchants on the captures of a market walk). A
/// merchant's title read so takes the place of the lines read there before. Not for an NPC's
/// shop or the player's own store, whose titles name nobody, nor for a window without rows (an
/// inventory's "Zeny 31,945,324" is a price to the pixels too): each OCR read costs the tracker
/// time.
/// Whether a line holds one of `words` (folded, as whole words).
fn line_has(l: &TextLine, words: &[&str]) -> bool {
    let f = format!(" {} ", fold(&l.text));
    words.iter().any(|w| f.contains(&format!(" {} ", fold(w))))
}

/// Whether the lines are those of a window in which the player sets up his own store
/// ([`OWN_VENDING_SETUP`], [`OWN_BUYING_SETUP`]).
fn own_setup_lines(lines: &[TextLine]) -> bool {
    lines.iter().any(|l| line_has(l, OWN_VENDING_SETUP) || line_has(l, OWN_BUYING_SETUP))
}

/// The price label a line starts with ([`SETUP_PRICE_LABELS`], the longest), as the client
/// writes it.
fn setup_label(l: &TextLine) -> Option<&'static str> {
    let f = fold(&l.text);
    SETUP_PRICE_LABELS
        .iter()
        .copied()
        .filter(|w| {
            let w = fold(w);
            f == w || f.starts_with(&format!("{w} "))
        })
        .max_by_key(|w| fold(w).len())
}

/// Whether a line is the after-tax line under a row of a setup window ([`SETUP_AFTER_TAX`]), also
/// as its first word alone ("Actual"), or with its value misread ("Actual GC" for the green
/// "Actual Price:3,000,000", Mafioso 17.10.2026 19:13): its first word where no price label
/// starts so ("Prix réel :" and "Prix :").
fn after_tax(l: &TextLine) -> bool {
    let f = fold(&l.text);
    let first = f.split(' ').next().unwrap_or_default();
    SETUP_AFTER_TAX.iter().any(|a| {
        let a = fold(a);
        let word = a.split(' ').next().unwrap_or_default();
        f.starts_with(&a) || (f.len() >= 5 && a.starts_with(&f)) || (word.len() >= 5 && first == word && !SETUP_PRICE_LABELS.iter().any(|w| fold(w).split(' ').next() == Some(word)))
    })
}

/// The prices the player types into the setup windows of his own store, from their pixels: in the
/// client's window font right of each row's "Price:" ("price" in the purchase shop's), black, or
/// red for a price of ten million and more; a green one (a million and more) is drawn black with
/// its green a pixel to the right, so the black alone is its glyphs. The OCR read "9,500,000" in
/// green as "g, 500,000" and missed the second row's "Price:" (Mafioso's "Vend a Shop",
/// 17.10.2026 14:20): the column is where the labels it read stand, each row with an item's
/// name has its field there, no price but one read so stands in such a window, and a field the
/// pixels do not give has no price. "Actual Price:" under a row is what the player gets after the
/// tax, no price anyone sees: it goes, and tells where its row is.
fn with_setup_prices(crop: &Rgba, lines: &mut Vec<TextLine>) {
    if !own_setup_lines(lines) {
        return;
    }
    let taxed: Vec<f32> = lines.iter().filter(|l| after_tax(l)).map(|l| l.y - SETUP_AFTER_TAX_GAP).collect();
    lines.retain(|l| !after_tax(l));
    // Where the value starts: right of the label alone, or of the label in a line with the value.
    let start = |l: &TextLine| match setup_label(l) {
        Some(w) if fold(w) != fold(&l.text) => l.x + uifont::width(w).unwrap_or(6 * w.chars().count() as i32) as f32,
        _ => l.x + l.w + 1.0,
    };
    let labels: Vec<TextLine> = lines.iter().filter(|l| setup_label(l).is_some()).cloned().collect();
    let (Some(column), Some(from)) = (labels.iter().map(|l| l.x).reduce(f32::min), labels.iter().map(start).reduce(f32::min)) else {
        // No label read: no field is known, no value in the window is sure.
        lines.retain(|l| !l.text.chars().any(|c| c.is_ascii_digit()));
        return;
    };
    // The rows: those with a label or an after-tax line, and those with an item's name left of
    // the column, between the list's head ("Name", else just above the first row so found) and
    // the note under it ("* Sell items ...", the first line with a star below the head). Above
    // the head the OCR gives the window's icon as a star too, in the title ("*Vend a Shop",
    // Mafioso 17.10.2026 19:11) and in "*Available Items for Vending" beside it (RiceCakeSeller
    // 13:51): taken for the note, they left no row but those with a label, and the OCR's
    // "8, 500,000" of a row without one went as 500,000 z for 8.
    let mut rows: Vec<f32> = labels.iter().map(|l| l.y).collect();
    for y in taxed {
        if rows.iter().all(|r| (r - y).abs() > 8.0) {
            rows.push(y);
        }
    }
    let head = lines
        .iter()
        .filter(|l| fold(&l.text) == "name")
        .map(|l| l.y + l.h)
        .reduce(f32::min)
        .or_else(|| rows.iter().copied().reduce(f32::min).map(|y| y - 12.0))
        .unwrap_or(f32::MIN);
    let foot = lines.iter().filter(|l| l.y > head && l.text.trim_start().starts_with('*')).map(|l| l.y).reduce(f32::min).unwrap_or(f32::MAX);
    for l in lines.iter().filter(|l| l.x + l.w < column && l.y > head && l.y < foot && l.text.chars().any(char::is_alphabetic)) {
        if rows.iter().all(|y| (y - l.y).abs() > 8.0) {
            rows.push(l.y - 2.0);
        }
    }
    let colour = |p: [u8; 4]| (p[0].max(p[1]).max(p[2]) as i32 - p[0].min(p[1]).min(p[2]) as i32) > 90;
    let mut read: Vec<TextLine> = Vec::new();
    for &y in &rows {
        let (xr, tr) = ((from as i32, from as i32 + 160), (y as i32 - 8, y as i32 + 8));
        let value = [&uifont::is_black as &dyn Fn([u8; 4]) -> bool, &colour].into_iter().find_map(|ink| {
            let (text, pen, top) = uifont::read_line(crop, xr, tr, ink)?;
            let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            let grouped = digits.split(',').enumerate().all(|(k, g)| !g.is_empty() && g.chars().all(|c| c.is_ascii_digit()) && (k == 0 || g.len() == 3));
            let value: u64 = digits.replace(',', "").parse().ok().filter(|_| grouped)?;
            Some((value, pen, top))
        });
        if let Some((value, pen, top)) = value.filter(|(v, _, _)| *v > 0) {
            read.push(TextLine { text: format!("{} z", value_with_commas(value)), x: pen as f32, y: top as f32 + 2.0, w: 60.0, h: 12.0 });
        }
    }
    // The OCR's words of the fields go; the labels stay as labels.
    let is_label = |l: &TextLine| labels.iter().any(|b| b.x == l.x && b.y == l.y);
    lines.retain(|l| is_label(l) || !rows.iter().any(|y| (l.y - y).abs() <= 8.0 && l.x >= column - 2.0 && l.x <= from + 170.0));
    for l in lines.iter_mut().filter(|l| labels.iter().any(|b| b.x == l.x && b.y == l.y)) {
        l.text = "Price:".into();
    }
    lines.extend(read);
}

/// A price as the client writes it ("9,500,000").
fn value_with_commas(v: u64) -> String {
    let d = v.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn read_window(crop: &Rgba, db: &mut Prices, ocr: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>) -> Option<WindowRead> {
    let band = picked_band(crop);
    let mut pic = panel_for_ocr(crop, band);
    let (prices, cut) = price_scan(&pic);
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
    without_cut_prices(&mut lines, &cut);
    with_pixel_prices(&mut lines, &prices);
    with_setup_prices(crop, &mut lines);
    let equipped = equipped_areas(crop);
    lines.retain(|l| !on_equipped(crop, &equipped, l));
    // The item window's option boxes, under its "Type" line or a scrolled description's end.
    if let Some(t) = item_types(&lines).first().map(|t| (*t).clone()).or_else(|| scrolled_window(&lines, db, &|l| pixel_title_cut(crop, l)).map(|(_, end, _)| end.clone())) {
        read_option_boxes(crop, &mut lines, &t, ocr);
    }
    with_pixel_counts(&mut lines, &counts);
    with_unread_tails(&pic, &mut lines, &prices);
    with_pixel_names(crop, &mut lines, &prices, db);
    // Above the first price (and the name a wrapped row draws a little higher). The prices the
    // pixels found are the store's; a figure the OCR alone read as one may be another window's
    // in the same read: the Basic Info window's "Zeny: 38,183,314" over I-Farm-Everything's store
    // the Shop Search opened (23.10.2026 00:07:37) put the title's bottom over the picture, no
    // read of the store showed its title, and its rows waited for a merchant and went nowhere.
    // Then the title above the first price the pixels found.
    let priced = |l: &&TextLine| numbers(&mend_digits(&l.text)).iter().any(|n| is_price(n) && n.value > 0);
    let pixel_top = prices.iter().map(|c| c.rect.y as f32).fold(f32::MAX, f32::min) - TITLE_GAP;
    let top = lines.iter().filter(priced).map(|l| l.y - TITLE_GAP).fold(pixel_top, f32::min);
    let fits = |top: f32| top > 14.0 && top < crop.h as f32;
    let mut title = None;
    if (fits(top) || fits(pixel_top)) && others_store(&lines, db) {
        let drawn = |top: f32| {
            fits(top)
                .then(|| pixel_title(crop, top as i32).map(|t| (t, false)).or_else(|| pixel_title_alone(crop, top as i32).map(|t| (t, true))).or_else(|| pixel_title_covered(crop, top as i32).map(|t| (t, false))))
                .flatten()
                .map(|t| (t, top))
        };
        title = match drawn(top).or_else(|| drawn(pixel_top).filter(|_| pixel_top > top)) {
            Some(((t, alone), top)) => {
                with_title(&mut lines, std::slice::from_ref(&t));
                Some(TitleRead { pic: crop.crop(0, 0, crop.w, top as u32), lines: vec![t], pixels: true, alone })
            }
            None if fits(top) => {
                let pic = title_for_ocr(crop, top as u32);
                let read = ocr(&pic).unwrap_or_default();
                with_title(&mut lines, &read);
                Some(TitleRead { pic, lines: read, pixels: false, alone: false })
            }
            None => None,
        };
    }
    Some(WindowRead { lines, band, prices, title })
}

/// The titles of another player's stores as the client draws them (`market::STORE_TITLES`): a
/// vending window's and a buying store's ("Buying Shop - Ragnar", 16.10.2026; until then only
/// "Buying Store" was looked for, without a capture, and the merchant of a buying store was
/// never read: the server refused its rows), in every language of the client written in Latin
/// letters ("Händler Laden - TurkishCat" of a German client, 17.10.2026).
fn pixel_titles() -> [&'static str; crate::market::STORE_TITLES.len()] {
    crate::market::STORE_TITLES.map(|(t, _)| t)
}

/// How far into the crop the title's pen stands first looked for: at 16 in every vending window
/// of the market captures (the window's edge and the title bar's left end before it). Another
/// window left of the store runs together with it into one panel and pushes it further: in a
/// game window of 1024 x 768 the store opens beside the equipment and status windows (Bentamod,
/// 12.11.2026: 2 of 706 reads of stores found their title here, the OCR read the others' names,
/// "T-CIO" and "T 00" for T-00, "CeciMerch" for LeciMerch, each a store of its own in the
/// database). Where the title is not here, [`find_title`] looks along the whole crop.
const TITLE_PEN_MAX: i32 = 60;

/// One of `titles` drawn in the client's window font above `bottom`: first where the store's
/// window begins the crop (the pen up to [`TITLE_PEN_MAX`]), else anywhere along it.
fn find_title(crop: &Rgba, titles: &[&str], bottom: i32) -> Option<(usize, i32, i32)> {
    let ink = &uifont::is_black;
    uifont::find_any(crop, titles, (0, TITLE_PEN_MAX), (0, bottom), ink).or_else(|| uifont::find_any(crop, titles, (TITLE_PEN_MAX, crop.w as i32), (0, bottom), ink))
}

/// The title of another player's store from the pixels of its title bar, as the line the OCR
/// would give for it: "Merchant Shop - " or "Buying Store - " ([`PIXEL_TITLES`]) found column
/// for column in the client's window font ([`uifont::find`]) in the crop's left part above
/// `bottom`, the top of the rows (the title bar stands wherever the window does in the crop: at
/// cell top 80 in 11935_panel.png, at 120 in 183254 with the character's status window above the
/// store), and the name decoded glyph by glyph after it in the characters a name may have
/// ([`uifont::read_name`]: ASCII, Latin-1, the code page 1252, Latin Extended-A). The line stands where
/// the OCR's does: from the pen, from the capitals' top row (cell row 2; the OCR's line tops are
/// 82 and 122 there) 12 rows down to the descenders, as wide as the text's advance. Where the
/// title is found but the name after it does not decode exactly (a tooltip or the cursor over it,
/// a character no name has, see `uifont::read_name`), or would not
/// come out of the title unchanged (see `market::merchant_in_title`), the line is the title alone
/// ("Merchant Shop - "), as wide as the title and the name's ink: the window is another player's
/// store and its merchant unknown. The OCR is not asked then: a name the pixels cannot read it
/// reads wrong ("Æroterwerb" for "~Broterwerb~", "örnar-" for "Omar"), and an unknown merchant is
/// better than a wrong one. Nothing where the title is not drawn so (4136: a tooltip over the
/// title bar; another font): the OCR reads the title bar then, as before.
pub fn pixel_title(crop: &Rgba, bottom: i32) -> Option<TextLine> {
    let ink = &uifont::is_black;
    let titles = pixel_titles();
    let (prefix, pen, top) = find_title(crop, &titles, bottom).map(|(i, pen, top)| (titles[i], pen, top))?;
    let start = pen + uifont::width(prefix)?;
    let name = uifont::read_name(crop, start, top, crop.w as i32, ink).filter(|name| merchant_in_title(&format!("{prefix}{name}")).as_deref() == Some(name.as_str()));
    let (text, end) = match name {
        Some(name) => {
            let text = format!("{prefix}{name}");
            // In the names' glyphs: a name of Han ideographs has none in the window font's table.
            let end = pen + uifont::width_name(&text)?;
            (text, end)
        }
        None => {
            // The name's ink: up to the end gap after its last ink column.
            let (mut end, mut blank) = (start, 0);
            for (i, &c) in uifont::ink_columns(crop, top, start, crop.w as i32, ink).iter().enumerate() {
                if c != 0 {
                    (end, blank) = (start + i as i32 + 1, 0);
                } else {
                    blank += 1;
                    if blank >= uifont::END_GAP {
                        break;
                    }
                }
            }
            (prefix.to_string(), end)
        }
    };
    Some(TextLine { text, x: pen as f32, y: top as f32 + 2.0, w: (end - pen) as f32, h: 12.0 })
}

/// How far after the client's title alone nothing may be drawn (see [`pixel_title_alone`]): the
/// " - " before a name starts 4 px after it, a tooltip over the name wider.
const ALONE_GAP: i32 = 40;

/// The client's store title alone in the title bar, nothing drawn after it ("Merchant Shop", no
/// " - " and name): the client opened the store of a row of the Shop Search from afar and does
/// not know its merchant (Mafioso's "Stuff" with two Subjugation Team's Rings, 18.10.2026
/// 00:48:53: they waited for a merchant no read could show and went nowhere). As the line
/// [`pixel_title`] gives for a name it cannot read, the title with " - ": a store, its merchant
/// unknown. Not where a name, the cursor or a tooltip stands after it.
fn pixel_title_alone(crop: &Rgba, bottom: i32) -> Option<TextLine> {
    let ink = &uifont::is_black;
    let titles = pixel_titles();
    let bare: Vec<&str> = titles.iter().map(|t| t.trim_end_matches([' ', '-'])).collect();
    let (i, pen, top) = find_title(crop, &bare, bottom)?;
    let end = pen + uifont::width(bare[i])?;
    let after = uifont::ink_columns(crop, top, end, end + ALONE_GAP, ink);
    (end + ALONE_GAP <= crop.w as i32 && after.iter().all(|&c| c == 0)).then(|| TextLine { text: titles[i].to_string(), x: pen as f32, y: top as f32 + 2.0, w: (end - pen) as f32, h: 12.0 })
}

/// The title of another player's store whose first words another window covers, from the pixels
/// of its title bar: a title's tail ("Shop - " of "Merchant Shop - ", see
/// `market::title_tails`) found column for column as [`pixel_title`] finds the whole title, along
/// the crop above `bottom` (the window covering it pushes the tail right: -Sandra-'s skill bar over
/// the "Merchant" of "Merchant Shop - 100Merchant", 8.11.2026 18:34:20, its "Shop" 70 px into the
/// crop), and the name after it decoded exactly ([`uifont::read_name`]). The line
/// is "…Shop - 100Merchant" ([`crate::market::COVERED_TITLE`], `market::covered_title`): the name
/// is the merchant's whatever words are covered; the kind of the window comes from the tail where
/// only one kind of title ends so, else from the words of the read (the purchase list beside a
/// vending window). Nothing where the name does not decode exactly: an unknown merchant's title
/// tail tells nothing [`pixel_title`] does not. Nor where the text does not stand on the title
/// bar's blue ([`on_title_bar`]): a shop sign above the window is black on white, and its free
/// text may say "Cheap Shop - PM me".
fn pixel_title_covered(crop: &Rgba, bottom: i32) -> Option<TextLine> {
    let ink = &uifont::is_black;
    let tails: Vec<&str> = crate::market::title_tails().into_iter().map(|(t, _)| t).collect();
    let (i, pen, top) = uifont::find_any(crop, &tails, (0, crop.w as i32), (0, bottom), ink)?;
    let start = pen + uifont::width(tails[i])?;
    let name = uifont::read_name(crop, start, top, crop.w as i32, ink)?;
    let text = format!("{}{}{name}", crate::market::COVERED_TITLE, tails[i]);
    if crate::market::covered_title(&text).map(|(_, n)| n).as_deref() != Some(name.as_str()) {
        return None;
    }
    let end = pen + uifont::width_name(&format!("{}{name}", tails[i]))?;
    on_title_bar(crop, pen, end, top).then(|| TextLine { text, x: pen as f32, y: top as f32 + 2.0, w: (end - pen) as f32, h: 12.0 })
}

/// Whether the text cell from column `x0` to `x1` at cell top `top` stands on a window's title bar:
/// the ground around the black letters and their white halo is the bar's blue gradient ((132, 148,
/// 206) at its top to (222, 247, 255) in the cell's last row, -Sandra-'s store on 8.11.2026), nine
/// pixels of ten of it at least; a sign's ground is white, the world's anything.
fn on_title_bar(crop: &Rgba, x0: i32, x1: i32, top: i32) -> bool {
    let blue = |p: [u8; 4]| p[2] >= 200 && (120..=230).contains(&p[0]) && p[2] as i32 - p[0] as i32 >= 25;
    let (mut bar, mut other) = (0, 0);
    for y in top.max(0)..(top + uifont::CELL as i32).min(crop.h as i32) {
        for x in x0.max(0)..x1.min(crop.w as i32) {
            let p = crop.px(x as u32, y as u32);
            // The letters and their halo (a step off where the game's UI scaling was undone).
            if uifont::is_black(p) || p[..3].iter().all(|&c| c >= 240) {
                continue;
            }
            if blue(p) {
                bar += 1;
            } else {
                other += 1;
            }
        }
    }
    bar > 0 && other * 10 <= bar
}

/// The Shop Search's title in the client's languages (`MSI_SEARCH_STOREINFO`; the Indonesian
/// "Cari" is too short a word to tell it).
const SEARCH_TITLES: [&str; 6] = ["Shop Search", "Shop-Suche", "Recherche de stand", "Búsqueda de tiendas", "Pesquisa de Lojas", "Tezgâh Ara"];

/// Whether a crop shows the title bar of another player's store or of the Shop Search drawn in
/// the client's window font (one of [`pixel_titles`] or [`SEARCH_TITLES`], found column for column like
/// [`pixel_title`], anywhere in the crop: on a light ground the window runs together with the
/// ground into one panel, search_screenshot_212458.png, and the title stands wherever the window
/// does in it): what tells them from the inventory, the equipment or the status window without
/// an OCR, while the character hunts (see [`ShopWatch::hunting`]).
pub fn store_title_drawn(crop: &Rgba) -> bool {
    let ink = &uifont::is_black;
    let titles: Vec<&str> = pixel_titles().into_iter().chain(SEARCH_TITLES).collect();
    uifont::find_any(crop, &titles, (0, crop.w as i32), (0, crop.h as i32), ink).is_some()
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
/// in the place of what the read of the window made of it: the topmost line of `title` that is
/// another player's store's title (naming a merchant, or the pixels' title alone whose name they
/// could not read) goes in, every line of the window's read on it goes: one across it whose
/// centre stands at its height, or whose box begins above it and reaches into it (the OCR
/// stretches the box of a title bar it misreads upwards: "*Merchant op—OePhiltns" of
/// 141564_panel.png starts 14 rows above the title's letters and ends 3 rows into them; left in,
/// it stood above the title and was taken for the merchant). A line begun below the title's top
/// stays unless its centre is at the title's height: the OCR's box of a row begins up to 11 rows
/// above the row's letters (the first row of 141564 at 94, its letters at 105, the title's cell
/// ending at 94; 147653's 2 rows below the cell), and a row that overlaps the title's box so is a
/// row still.
fn with_title(lines: &mut Vec<TextLine>, title: &[TextLine]) {
    // The NPC sale window's title too: the window's own read had it as "val a" (Helly's leechyy,
    // 23.10.2026), and without it the window was another player's buying store.
    let Some(t) = title
        .iter()
        .filter(|l| store_title(&l.text) || crate::market::covered_title(&l.text).is_some() || npc_sale_title(&l.text))
        .min_by(|a, b| a.y.total_cmp(&b.y))
    else {
        return;
    };
    let cy = t.y + t.h / 2.0;
    lines.retain(|l| {
        let across = l.x < t.x + t.w && l.x + l.w > t.x;
        let on_it = (l.y + l.h / 2.0 - cy).abs() <= t.h.max(l.h) * 0.6 || (l.y < t.y && l.y + l.h > t.y);
        !(across && on_it)
    });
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

/// Where a store row's name stands by its price (see [`NAME_DX`] for its pen): a name of one line
/// at the cell top of the price's digits, one of two lines 6 rows above it and the second 13 rows
/// lower (the cells overlap by a row: the first line's descenders reach the second's top row).
/// Measured on the 592 names of the market captures read so: every pen at `NAME_DX`.
const NAME_TOP: i32 = 0;
const NAME_TOPS: (i32, i32) = (-6, 7);
/// The rows above and below a row's price that hold its name and nothing else: from the first
/// line's top (and the row above it) to the second's bottom; the rows of the next item start 26
/// rows below the price, the last of the row before ends 12 above it.
const NAME_AREA: (i32, i32) = (-7, 22);
/// The maker's name in the name of a forged or brewed piece ("Moafacturing" of
/// "MoafacturingsAlcohol", 18955_panel.png), drawn in the window font in this blue, the rest of
/// the name in black.
const MAKER_BLUE: [u8; 3] = [66, 66, 231];

/// The ink of an item's name in a store's row: the black of the window font, the blue of a maker.
fn name_ink(p: [u8; 4]) -> bool {
    uifont::is_black(p) || near(p, MAKER_BLUE)
}

/// The mark of a name cut short at the end of its last line: "..." as three dots of 1 x 2 pixels
/// four columns apart in cell rows 9 and 10 (a row higher than the window font's "."), the first
/// 2 columns after the pen at the end of the name (all 42 cut names of the market captures). The
/// column of the first dot, where the last ink of the cell at `top` left of `x_end` is that mark.
fn cut_mark(img: &Rgba, top: i32, x_end: i32) -> Option<i32> {
    let cols = uifont::ink_columns(img, top, 0, x_end, &name_ink);
    let last = cols.iter().rposition(|&c| c != 0)? as i32;
    let dot = 0b11 << 9;
    let col = |x: i32| if x >= 0 { cols[x as usize] } else { 0 };
    ((0..3).all(|k| col(last - 4 * k) == dot) && (1..4).all(|d| col(last - d) == 0 && col(last - 4 - d) == 0)).then_some(last - 8)
}

/// A store row's name as its pixels show it ([`pixel_name_lines`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameLines {
    /// The lines as the client draws them, a second line that begins with a space with it.
    pub lines: Vec<String>,
    /// Which characters of each line are drawn in the maker's blue ([`MAKER_BLUE`]).
    pub blue: Vec<Vec<bool>>,
    /// The first line's cell top in the crop.
    pub top: i32,
    /// Cut short: "..." after the last line ([`cut_mark`]).
    pub cut: bool,
}

/// The name of the store's row whose price the pixels show at `c` (see [`price_cells`]), read
/// from its pixels in the window font ([`uifont::read_line`]). The client draws a name of one line
/// at the price's height and wraps a longer one over two lines ([`NAME_TOPS`]) wherever its line
/// is full, in the middle of a word or at a space (the same name "Nordfeld Soldier's Armor" breaks
/// after "A", "Arm" and "Armo" in one window, 12152_panel.png; "+7 Nordfeld Mantle" fills the
/// first line of two and leaves the second empty, 18955), a maker's name in blue
/// ([`MAKER_BLUE`]). Each line read is painted white before the next. The icon's stack count of
/// three digits reaches into the name (its last digit under the first letter, see [`COUNT_DX`]):
/// the digits' ink, as [`icon_count_digits`] read them, may be the letter's as well
/// ([`uifont::read_unsure`]), and goes once the name is read. `None` where the pixels do not give
/// the name exactly: a pen elsewhere than [`NAME_DX`] left of the price's end, a line that does
/// not decode or decodes two ways, ink left in the name's rows ([`NAME_AREA`]) once its lines are
/// read (the cursor), or anything there that is neither ink nor the row's ground (white, the
/// picked row's blue: a tooltip, a window seen through).
pub fn pixel_name_lines(crop: &Rgba, c: &PriceCell) -> Option<NameLines> {
    let (right, py) = ((c.rect.x + c.rect.w) as i32, c.rect.y as i32);
    let nx = right - NAME_DX;
    // The area from two columns before the pen (a "j" reaches one left of it) to the price.
    let (x0, y0) = (nx - 2, py + NAME_AREA.0);
    let (w, h) = (c.rect.x as i32 - 1 - x0, NAME_AREA.1 - NAME_AREA.0);
    if x0 < 0 || y0 < 0 || w < 24 || py + NAME_AREA.1 > crop.h as i32 {
        return None;
    }
    let orig = crop.crop(x0, y0, w as u32, h as u32);
    let mut pic = orig.clone();
    // In the area: the pen at 2, the price's top at -NAME_AREA.0.
    let (pen, p0) = (nx - x0, py - y0);
    // The count's ink in the area.
    let count: Vec<(i32, i32)> = icon_count_digits(crop, c)
        .map(|(_, d)| count_ink(&d).into_iter().map(|(x, y)| (x - x0, y - y0)).filter(|&(x, y)| x >= 0 && y >= 0 && x < w && y < h).collect())
        .unwrap_or_default();
    let shared = |x: i32, y: i32| count.contains(&(x, y));
    let white = [255, 255, 255, 255];
    let erase_mark = |pic: &mut Rgba, top: i32, at: i32| {
        for k in 0..3 {
            for r in 9..11 {
                let i = (((top + r) as u32 * pic.w + (at + 4 * k) as u32) * 4) as usize;
                pic.data[i..i + 4].copy_from_slice(&white);
            }
        }
    };
    // A line read at `top` only, the cut mark at its end taken off first where `last` allows it;
    // its text, pen and whether it was cut. Over the count's ink, or right above or below it
    // (where `read_line` takes it for ink of the text's beyond its cell), at one of the pens `pens`.
    let line = |pic: &mut Rgba, top: i32, last: bool, pens: &[i32]| -> Option<(String, i32, bool)> {
        let mark = if last { cut_mark(pic, top, w) } else { None };
        let mut read = pic.clone();
        if let Some(at) = mark {
            erase_mark(&mut read, top, at);
        }
        let (text, p) = if count.iter().any(|&(_, y)| (top - 1..=top + uifont::CELL as i32).contains(&y)) {
            let got: Vec<(String, i32)> = pens.iter().filter_map(|&p| uifont::read_unsure(&read, p, top, w, &name_ink, &shared).map(|t| (t, p))).collect();
            match &got[..] {
                [one] => one.clone(),
                _ => return None,
            }
        } else {
            let (text, p, _) = uifont::read_line(&read, (0, w), (top, top + 1), &name_ink)?;
            (text, p)
        };
        let end = p + uifont::width(&text)?;
        // The client cuts after a space too: the mark a space further on ("[Costume] Black" over
        // "Witch Hat ...", NyaruVT 16.10.2026, whose name the pixels then did not give).
        let space = uifont::glyph(' ').map_or(0, |g| g.adv);
        if mark.is_some_and(|at| at != end + 2 && at != end + space + 2) {
            return None;
        }
        *pic = read;
        uifont::paint(pic, p, top, &text, white);
        Some((text, p, mark.is_some()))
    };
    // Which characters of a line are blue: most of the ink of their glyph.
    let blue = |text: &str, mut p: i32, top: i32| -> Vec<bool> {
        let mut out = Vec::new();
        for ch in text.chars() {
            let Some(g) = uifont::glyph(ch) else { return Vec::new() };
            let (mut b, mut k) = (0, 0);
            for (i, &col) in g.cols.iter().enumerate() {
                for r in (0..uifont::CELL as i32).filter(|r| col >> r & 1 == 1) {
                    let (x, y) = (p + g.x0 + i as i32, top + r);
                    if x >= 0 && y >= 0 && x < w && y < h {
                        let px = orig.px(x as u32, y as u32);
                        b += near(px, MAKER_BLUE) as u32;
                        k += uifont::is_black(px) as u32;
                    }
                }
            }
            out.push(b > k);
            p += g.adv;
        }
        out
    };
    let mut n = NameLines { lines: Vec::new(), blue: Vec::new(), top: 0, cut: false };
    let keep = |n: &mut NameLines, text: String, p: i32, top: i32, lead: bool| {
        let mut mask = blue(&text, p, top);
        let text = if lead { format!(" {text}") } else { text };
        if lead {
            mask.insert(0, false);
        }
        n.lines.push(text);
        n.blue.push(mask);
    };
    let space = uifont::width(" ")?;
    match line(&mut pic, p0 + NAME_TOP, true, &[pen]) {
        Some((text, p, cut)) if p == pen => {
            keep(&mut n, text, p, p0 + NAME_TOP, false);
            (n.top, n.cut) = (y0 + p0 + NAME_TOP, cut);
        }
        Some(_) => return None,
        None => {
            let (first, p, _) = line(&mut pic, p0 + NAME_TOPS.0, false, &[pen])?;
            if p != pen {
                return None;
            }
            keep(&mut n, first, p, p0 + NAME_TOPS.0, false);
            n.top = y0 + p0 + NAME_TOPS.0;
            // The second line, if the name has one (a name can fill the first line alone).
            if let Some((second, p, cut)) = line(&mut pic, p0 + NAME_TOPS.1, true, &[pen, pen + space]) {
                let lead = p == pen + space;
                if p != pen && !lead {
                    return None;
                }
                keep(&mut n, second, p, p0 + NAME_TOPS.1, lead);
                n.cut = cut;
            }
        }
    }
    // The count's ink is explained by the count.
    for &(x, y) in &count {
        let i = ((y as u32 * pic.w + x as u32) * 4) as usize;
        pic.data[i..i + 4].copy_from_slice(&white);
    }
    // Nothing else in the name's rows: no ink left, no tooltip, no window seen through.
    let ground = |p: [u8; 4]| is_light(p) || is_picked(p);
    if (0..h as u32).any(|y| (0..w as u32).any(|x| !ground(pic.px(x, y)))) {
        return None;
    }
    Some(n)
}

/// Where a store row's icon stands by its price: its 24 x 24 picture 217 columns left of the
/// price's right end and 8 rows above the price's top (every row of the market captures whose
/// item's icon is known; the stack count's first digit 14 columns in, see [`COUNT_DX`]).
const ROW_ICON: (i32, i32) = (-217, -8);

/// Which of the items `choices` (names without refine) the icon of the store's row whose price
/// the pixels show at `c` is: the one whose picture ([`itemicons::get_now`](crate::itemicons::get_now))
/// the row shows pixel for pixel at [`ROW_ICON`], in the client's 16-bit colour (a step of colour
/// aside, see [`same_colour`]) or as the bitmap has it, but under the stack count drawn over its lower left: there the count's digits, as
/// [`icon_count_digits`] read them, and the white rim around them stand instead (pure black or
/// white). As the Shop Search's [`search_icon_item`]: `None` where none or several show so, where
/// a choice's icon is not known (nothing rules it out) or has too few pixels to tell
/// ([`SEARCH_ICON_MIN`]), and where anything else lies over the picture (the cursor, a tooltip) or
/// the window is drawn see-through.
pub fn row_icon_item(crop: &Rgba, c: &PriceCell, choices: &[&str]) -> Option<usize> {
    if choices.is_empty() {
        return None;
    }
    let (x0, y0) = ((c.rect.x + c.rect.w) as i32 + ROW_ICON.0, c.rect.y as i32 + ROW_ICON.1);
    let icons: Vec<std::sync::Arc<crate::itemicons::Icon>> = choices.iter().map(|n| crate::itemicons::get_now(n)).collect::<Option<_>>()?;
    let digits = icon_count_digits(crop, c).map(|(_, d)| count_ink(&d)).unwrap_or_default();
    let counted = |x: i32, y: i32, q: [u8; 4]| (pure(&q, false) || pure(&q, true)) && digits.iter().any(|&(dx, dy)| (dx - x).abs() <= 1 && (dy - y).abs() <= 1);
    let shows = |icon: &crate::itemicons::Icon, as_drawn: bool| -> bool {
        let mut drawn = 0;
        for y in 0..icon.h as i32 {
            for x in 0..icon.w as i32 {
                let p = &icon.rgba[((y as u32 * icon.w + x as u32) * 4) as usize..][..4];
                if p[3] == 0 {
                    continue;
                }
                drawn += 1;
                let (cx, cy) = (x0 + x, y0 + y);
                if cx < 0 || cy < 0 || cx >= crop.w as i32 || cy >= crop.h as i32 {
                    return false;
                }
                let q = crop.px(cx as u32, cy as u32);
                let want = |c: u8| if as_drawn { crate::itemicons::drawn(c) } else { c };
                if !same_colour(&q, &[want(p[0]), want(p[1]), want(p[2])]) && !counted(cx, cy, q) {
                    return false;
                }
            }
        }
        drawn >= SEARCH_ICON_MIN
    };
    let shown: Vec<usize> = (0..choices.len()).filter(|&i| shows(&icons[i], true) || shows(&icons[i], false)).collect();
    match shown.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// The name of a store's row as its lines read from the pixels ([`pixel_name_lines`]) give it:
/// the lines put together and "..." at the end of one cut short. A second line that begins with a
/// space follows the first with it; one that begins with a letter follows it right on, or after a
/// space at the end of the first line, which no pixel shows: of the two, the one that names an
/// item of the game, both alike when they name the same one. A name with a maker's blue in it is a
/// forged or brewed piece's ([`crate::market::crafted_piece`]), whose maker has to be just the
/// blue letters (and the spaces between them): "Very Very Very Str" over "ongSellroysSaber" is the
/// Saber that Sellroy forged, not one of "Very Very Very Str ongSellroy". A name cut so short that
/// no item or several start so ("Very Very Very St" over "rongSellroysGl..." in 4257_panel.png:
/// Gladius and Glaive) is the one item among them whose icon the row shows (`icon`, see
/// [`row_icon_item`]), written out whole: "Very Very Very StrongSellroysGladius". `None` when the
/// ways name different items, and for a maker's piece that no way names so.
fn pixel_name(n: &NameLines, db: &mut Prices, icon: &dyn Fn(&[&str]) -> Option<usize>) -> Option<String> {
    let dots = if n.cut { "..." } else { "" };
    let (texts, masks): (Vec<String>, Vec<Vec<bool>>) = match (&n.lines[..], &n.blue[..]) {
        ([one], [m]) => (vec![one.clone()], vec![m.clone()]),
        ([a, b], [ma, mb]) if b.starts_with(' ') => (vec![format!("{a}{b}")], vec![[&ma[..], &mb[..]].concat()]),
        ([a, b], [ma, mb]) => (vec![format!("{a}{b}"), format!("{a} {b}")], vec![[&ma[..], &mb[..]].concat(), [&ma[..], &[false], &mb[..]].concat()]),
        _ => return None,
    };
    // The blue characters of a way, with the spaces between them.
    let maker = |text: &str, mask: &[bool]| -> String {
        let chars: Vec<char> = text.chars().collect();
        let (Some(a), Some(b)) = (mask.iter().position(|&x| x), mask.iter().rposition(|&x| x)) else { return String::new() };
        let inner = (a..=b).all(|i| mask[i] || chars[i] == ' ');
        if inner { chars[a..=b].iter().collect() } else { String::new() }
    };
    let blue = n.blue.iter().flatten().any(|&x| x);
    // Each way and what it names.
    let mut named: Vec<(String, Option<String>)> = Vec::new();
    for (text, mask) in texts.iter().zip(&masks) {
        let name = format!("{text}{dots}");
        let item = if blue {
            let m = maker(text, mask);
            crate::market::crafted_piece(&name, db).filter(|c| !m.is_empty() && c.maker == m).map(|c| format!("{} {} {:?} {:?}", c.item, c.maker, c.stars, c.element))
        } else {
            market_piece_in_row(&row_name(&name), db).map(|(item, cards)| format!("{item} {cards:?}"))
        };
        named.push((name, item));
    }
    let items: Vec<&(String, Option<String>)> = named.iter().filter(|x| x.1.is_some()).collect();
    if items.is_empty() && n.cut {
        let mut whole: Vec<String> = Vec::new();
        for (text, mask) in texts.iter().zip(&masks) {
            if blue {
                // The maker whole, the item cut after the genitive "s" (and a forged element, "s
                // Wind"): the items of the client's list (what its windows name, see
                // `Prices::client_item`) that start so and make a piece of that maker.
                let chars: Vec<char> = text.chars().collect();
                let (m, Some(b)) = (maker(text, mask), mask.iter().rposition(|&x| x)) else { continue };
                if m.is_empty() || chars.get(b + 1) != Some(&'s') {
                    continue;
                }
                let (head, start): (String, String) = (chars[..=b].iter().collect(), chars[b + 2..].iter().collect());
                let element = crate::market::FORGE_ELEMENTS.iter().find(|e| start.strip_prefix(' ').and_then(|s| s.strip_prefix(**e)).is_some_and(|s| s.starts_with(|c: char| c == ' ' || c.is_ascii_uppercase())));
                let (glue, start) = match element {
                    Some(e) => (format!("s {e} "), start[1 + e.len()..].trim().to_string()),
                    None => ("s".to_string(), start.trim().to_string()),
                };
                if !start.chars().any(char::is_alphanumeric) {
                    continue;
                }
                let mut ways: Vec<(String, String)> = Vec::new();
                let starting: Vec<String> = db.game_items_starting_from(&start, 1).into_iter().filter(|i| db.client_item(i)).collect();
                for item in starting {
                    let full = format!("{head}{glue}{item}");
                    if crate::market::crafted_piece(&full, db).is_some_and(|c| c.maker == m) {
                        ways.push((full, item));
                    }
                }
                let names: Vec<&str> = ways.iter().map(|w| w.1.as_str()).collect();
                whole.extend(icon(&names).map(|i| ways[i].0.clone()));
            } else {
                // The items whose names start so, without cards (a card's word in front tells no
                // icon apart).
                let choices: Vec<String> = crate::market::market_piece_choices(&row_name(&format!("{text}{dots}")), db).into_iter().filter(|c| c.1.is_empty() && db.client_item(&c.0)).map(|c| c.0).collect();
                let names: Vec<&str> = choices.iter().map(|c| crate::market::split_refine(c).1).collect();
                whole.extend(icon(&names).map(|i| choices[i].clone()));
            }
        }
        whole.sort();
        whole.dedup();
        if let [one] = &whole[..] {
            return Some(one.clone());
        }
    }
    match items[..] {
        [] if blue => None,
        [] => Some(named[0].0.clone()),
        [one] => Some(one.0.clone()),
        // The same item either way (its lookup goes by letters, not spaces): the way spelled as
        // the item is ("Boulder Dwarf Squad Leader Card", not "...SquadLeader Card").
        [a, b] if a.1 == b.1 => Some(if b.1.as_deref().is_some_and(|i| i.starts_with(&format!("{} ", b.0))) { b.0.clone() } else { a.0.clone() }),
        _ => None,
    }
}

/// A forged or brewed piece whose name the store's row cuts within its maker's name: "+9 Very Very
/// Ver" over "y StrongBonkji" and "..." (MerchiDerchi's Saber at 79,999,999 z, 179369_panel.png).
/// The refine and the star crumbs stand in black in front, then the maker's name in blue
/// ([`MAKER_BLUE`]) up to the cut, nothing after it: neither the whole maker nor the element and
/// the item (which follow the maker's name) stand in the row. Its item window tells them
/// ([`CutRow`], [`may_show`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutName {
    /// The name as the row shows it, "..." at its end.
    pub text: String,
    pub refine: u8,
    pub stars: Option<String>,
    /// The start of the maker's name: the blue letters (and the spaces between them).
    pub maker: String,
}

/// [`CutName`] of a row's name as its pixels show it, `None` for any other name. The two lines of
/// a wrapped name go together as in [`pixel_name`]: the way that reads as forge words, then the
/// maker's start, is the name (both ways give the same maker but for a space, which
/// [`maker_key`] leaves out).
fn cut_name(n: &NameLines) -> Option<CutName> {
    if !n.cut {
        return None;
    }
    let ways: Vec<(String, Vec<bool>)> = match (&n.lines[..], &n.blue[..]) {
        ([one], [m]) => vec![(one.clone(), m.clone())],
        ([a, b], [ma, mb]) if b.starts_with(' ') => vec![(format!("{a}{b}"), [&ma[..], &mb[..]].concat())],
        ([a, b], [ma, mb]) => vec![(format!("{a}{b}"), [&ma[..], &mb[..]].concat()), (format!("{a} {b}"), [&ma[..], &[false], &mb[..]].concat())],
        _ => return None,
    };
    ways.into_iter().find_map(|(text, mask)| {
        let chars: Vec<char> = text.chars().collect();
        if chars.len() != mask.len() {
            return None;
        }
        // Blue from the maker's first letter to the cut (spaces between), nothing black after it.
        let a = mask.iter().position(|&x| x)?;
        let end = chars.iter().rposition(|c| *c != ' ')?;
        if !mask[end] || !(a..=end).all(|i| mask[i] || chars[i] == ' ') {
            return None;
        }
        let maker: String = chars[a..=end].iter().collect();
        if maker.chars().count() > crate::market::MAKER_MAX || !maker.chars().all(uifont::name_char) || maker.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
            return None;
        }
        // In front only the refine and the forge's words.
        let head: String = chars[..a].iter().collect();
        let head = head.trim_start();
        let (refine, words) = match head.strip_prefix('+') {
            Some(r) => {
                let d = r.chars().take_while(char::is_ascii_digit).count();
                if !(1..=2).contains(&d) || !(r[d..].is_empty() || r[d..].starts_with(' ')) {
                    return None;
                }
                (r[..d].parse::<u8>().ok().filter(|v| *v <= 20)?, r[d..].trim_start())
            }
            None => (0, head),
        };
        let (stars, rest) = crate::market::forge_words(words);
        if !rest.trim().is_empty() {
            return None;
        }
        Some(CutName { text: format!("{text}..."), refine, stars, maker })
    })
}

/// A store's row whose maker's name the client cut ([`CutName`]): what it shows of the piece, and
/// its icon, which tells the item its window names apart from any other ([`row_icon_item`]).
#[derive(Clone, Debug)]
struct CutRow {
    name: CutName,
    /// The row's icon with the price beside it ([`row_icon`]), as the reads of the row showed it
    /// (the latest few: one with the cursor over the icon tells nothing, never another item).
    icons: Vec<(Rgba, PriceCell)>,
}

/// Pictures of a row's icon a [`CutRow`] keeps.
const CUT_ICONS: usize = 4;

impl CutRow {
    /// The piece as it waits for its item window: the start of the maker with "...", no item
    /// yet. The start as the pixels show it, letter for letter; not for sure where it may be the
    /// start of the client's stand-in for a name not loaded yet ("y StrongName..." of the +9 Saber
    /// in 178844_panel.png, "Bonkji..." a moment later).
    fn crafted(&self) -> crate::market::Crafted {
        let maker = self.name.maker.trim_end();
        let key = maker_key(maker);
        let stand_in = crate::market::NAMELESS_MAKERS.iter().any(|n| maker_key(n).starts_with(&key));
        crate::market::Crafted { item: String::new(), maker: format!("{maker}..."), stars: self.name.stars.clone(), element: None, sure: !stand_in }
    }

    /// Whether the row's icon is the picture of `item` (refine aside), pixel for pixel.
    fn shows(&self, item: &str) -> bool {
        let base = split_refine(item).1;
        self.icons.iter().any(|(pic, cell)| row_icon_item(pic, cell, &[base]) == Some(0))
    }
}

/// The part of a store's crop around the icon of the row whose price is at `c`, with the price
/// moved into it: what [`row_icon_item`] looks at (the icon at [`ROW_ICON`], the stack count over
/// it, see [`icon_count_digits`]).
fn row_icon(crop: &Rgba, c: &PriceCell) -> (Rgba, PriceCell) {
    let right = (c.rect.x + c.rect.w) as i32;
    let (x0, y0) = (right - 232, c.rect.y as i32 - 12);
    let pic = crop.crop(x0, y0, 236, 40);
    let rect = Rect { x: (c.rect.x as i32 - x0) as u32, y: (c.rect.y as i32 - y0) as u32, ..c.rect };
    (pic, PriceCell { rect, value: c.value })
}

/// The rows of a store's read whose maker's name the client cut ([`cut_name`]), from the pixels
/// of their names: each as a row (its name as shown, its price, the lines [`with_pixel_names`]
/// put in for it) with what it shows of the piece. Never beside a Shop Search.
fn cut_rows(crop: &Rgba, lines: &[TextLine], prices: &[PriceCell]) -> Vec<(StoreRow, CutRow)> {
    if search_area(lines).is_some() || lines.iter().any(|l| search_word(&l.text)) {
        return Vec::new();
    }
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    let mut out = Vec::new();
    for c in prices {
        let Some(name) = pixel_name_lines(crop, c).and_then(|n| cut_name(&n)) else { continue };
        let (nx, mid) = ((c.rect.x + c.rect.w) as f32 - NAME_DX as f32, c.rect.y as f32 + 5.5);
        let Some(at) = lines.iter().position(|l| l.text == name.text && (l.x - nx).abs() <= 0.5 && (cy(l) - mid).abs() <= 12.0) else { continue };
        let priced = |l: &TextLine| numbers(&mend_digits(&l.text)).iter().any(|v| v.value == c.value && (v.unit || v.grouped) && !v.amount);
        let price = (0..lines.len()).filter(|&i| priced(&lines[i]) && (cy(&lines[i]) - mid).abs() <= 12.0).min_by(|&a, &b| (cy(&lines[a]) - mid).abs().total_cmp(&(cy(&lines[b]) - mid).abs()));
        let row = StoreRow { item: name.text.clone(), price: c.value, amount: None, lines: std::iter::once(at).chain(price).collect(), affixes: Vec::new(), enchants: None, slots: None, cards: Vec::new() };
        out.push((row, CutRow { name, icons: vec![row_icon(crop, c)] }));
    }
    out
}

/// The names of a store's rows read from the pixels ([`pixel_name_lines`], [`pixel_name`]) in the
/// place of the OCR's read of them: Windows OCR tears a wrapped name apart ("Armor +8 Refinem",
/// "t Guarante", "en" for "Armor +8 Refinem" over "ent Guarante..." in 178844_panel.png) or reads
/// letters wrong, the pixels give it letter for letter. Every line of the OCR's (and an
/// [`UNREAD_TAIL`]) across the name's rows left of the price goes, and the name goes in as one
/// line at the pen of its first line in the box of the line that holds the row's price, also for
/// a name of two lines: the OCR's line boxes drift a few rows from the letters (see
/// [`with_pixel_prices`]), the row's count stands in that box too ([`with_pixel_counts`]), and a
/// name line of its own height lets a stray line of the OCR's between them (a "3" of the scene
/// seen beside the window, 18609_panel.png) part the name from its price in the visual rows. A
/// price the OCR read in a line with the name comes back on its own in that line's box. A crafted
/// piece's name cut within its maker's ([`cut_name`]) goes in as the row shows it, "..." and all.
/// Where the pixels do not give a name, the OCR's read of it stays. Not in the Shop Search, whose
/// columns stand elsewhere.
fn with_pixel_names(crop: &Rgba, lines: &mut Vec<TextLine>, prices: &[PriceCell], db: &mut Prices) {
    let area = search_area(lines);
    if area.is_none() && lines.iter().any(|l| search_word(&l.text)) {
        return;
    }
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    for c in prices {
        let (px, py) = (c.rect.x as f32, c.rect.y as f32);
        if area.is_some_and(|(x0, y0, x1, y1)| (x0..=x1).contains(&px) && (y0..=y1).contains(&py)) {
            continue;
        }
        let nx = (c.rect.x + c.rect.w) as f32 - NAME_DX as f32;
        let (y0, y1) = (py + NAME_AREA.0 as f32, py + NAME_AREA.1 as f32);
        let on = |l: &TextLine| l.x < px - 1.0 && l.x + l.w > nx - 2.0 && (y0 - 2.0..=y1 + 2.0).contains(&cy(l));
        let Some(n) = pixel_name_lines(crop, c) else {
            // The game's tooltip of the row under the mouse over the name: what the OCR read there
            // is the tooltip's text, not the row's, and not always all of it (MesoMaker's
            // "+9 Silver Guard [1]" went in as "Silver Guard", 17.10.2026 15:28:30). So the
            // cursor over the name's start: the OCR reads the rest of it. The row has no name in
            // this read; one without the tooltip or the cursor gives it.
            if name_under_tooltip(crop, c) || name_start_covered(crop, c) {
                lines.retain(|l| !on(l));
            }
            continue;
        };
        let Some(text) = pixel_name(&n, db, &|choices: &[&str]| row_icon_item(crop, c, choices)).or_else(|| cut_name(&n).map(|k| k.text)) else { continue };
        let priced = |l: &TextLine| numbers(&mend_digits(&l.text)).iter().any(|v| v.value == c.value && (v.unit || v.grouped) && !v.amount);
        let held = lines.iter().filter(|l| priced(l) && (cy(l) - (py + 5.5)).abs() <= 12.0).min_by(|a, b| (cy(a) - (py + 5.5)).abs().total_cmp(&(cy(b) - (py + 5.5)).abs()));
        let (y, h, lost) = held.map_or((py - 1.0, 12.0, false), |l| (l.y, l.h, on(l)));
        lines.retain(|l| !on(l));
        if lost {
            lines.push(TextLine { text: format!("{} z", with_commas(c.value)), x: px, y, w: c.rect.w as f32, h });
        }
        let wide = n.lines.iter().filter_map(|r| uifont::width(r)).max().unwrap_or(0) as f32;
        lines.push(TextLine { text, x: nx, y, w: wide, h });
    }
}

/// The game's tooltip of the row under the mouse: a see-through black box that darkens the row's
/// white to this grey (the picked row's blue to [`PICKED_UNDER_TIP`]), its text white.
const UNDER_TIP: [u8; 3] = [119, 119, 119];
/// Pixels of the darkened ground in a row's name area that tell the tooltip lies over it: the
/// box over a name is some 110 x 16 px of it (1017-1528303-w0_panel.png: 1400).
const TIP_PIXELS: u32 = 200;

/// Whether the game's tooltip lies over the name of the row whose price is `c`.
fn name_under_tooltip(crop: &Rgba, c: &PriceCell) -> bool {
    let x1 = c.rect.x.min(crop.w);
    let x0 = (c.rect.x + c.rect.w).saturating_sub(NAME_DX as u32).min(x1);
    let y0 = (c.rect.y as i32 + NAME_AREA.0).max(0) as u32;
    let y1 = ((c.rect.y as i32 + NAME_AREA.1).max(0) as u32).min(crop.h);
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = crop.px(x, y);
            if (0..3).all(|i| (p[i] as i32 - UNDER_TIP[i] as i32).abs() <= 4) || is_picked_under_tip(p) {
                n += 1;
            }
        }
    }
    n >= TIP_PIXELS
}

/// Where the first sign of a row's name stands (the "+" of a refine, a digit, a letter) by the
/// price's cell: the columns from just before the pen ([`NAME_DX`] left of the price's end) on,
/// and the rows of the first line, of a name of one line or of two ([`NAME_TOP`], [`NAME_TOPS`]).
/// Only those of its rows count in which the rest of the name, from [`NAME_REST`] on, has ink: a
/// name of one line leaves the upper ones empty, where the cursor's tip on the row above may
/// reach (the Saber at 5,555,555 z under the cursor on the picked row, 179187_panel.png).
const NAME_START: (std::ops::Range<i32>, std::ops::Range<i32>) = (-1..10, -3..12);
/// Where the rest of a name begins, right of its first signs.
const NAME_REST: i32 = 12;
/// Pixels at a name's start that are neither the row's ground nor ink, which tell that something
/// lies over it: the cursor left 15 and 16 there (1019-2220326-w0_panel.png, KarrenKaiser's
/// 1019-2110092-w0_panel.png), a row shown clean none.
const COVER_PIXELS: u32 = 3;
/// How far right of a name's start the rest of its rows shows only ground and ink where only its
/// start is covered: right of the cursor (the arrow 12 columns wide, the hand with the arrows
/// 24 at most over the name).
const COVER_REST: i32 = 30;

/// Whether something lies over the start of the name of the row whose price is `c` while the rest
/// of its rows shows clean: the mouse cursor over the "+9 " of "+9 Subjugation Team's Armor". What
/// the OCR reads there is the rest ("Subjugation T", "9 SubjugationT", "ubjugationT"), the name of
/// another item: SerkMVP's +9 armors at 19,000,000 z went in as plain Subjugation Team's Armor,
/// which needs no item window (19.10.2026 22:20:32; KarrenKaiser's at 14,000,000 z at 21:10:09,
/// Kasuu's of UnholySmith 18.10. 08:32:28). Not a window drawn see-through, whose ground is no
/// ground anywhere in the row.
fn name_start_covered(crop: &Rgba, c: &PriceCell) -> bool {
    let (nx, py, end) = ((c.rect.x + c.rect.w) as i32 - NAME_DX, c.rect.y as i32, c.rect.x as i32 - 4);
    let at = |x: i32, y: i32| crop.px(x as u32, y as u32);
    let xs = |from: i32, to: i32| from.max(0)..to.min(crop.w as i32);
    let rows: Vec<i32> = ((py + NAME_START.1.start).max(0)..(py + NAME_START.1.end).min(crop.h as i32)).collect();
    let foreign = |y: i32, from: i32, to: i32| xs(from, to).filter(|&x| !(is_light(at(x, y)) || is_picked(at(x, y)) || name_ink(at(x, y)))).count() as u32;
    let written = |y: i32| xs(nx + NAME_REST, end).any(|x| name_ink(at(x, y)));
    let start: u32 = rows.iter().filter(|&&y| written(y)).map(|&y| foreign(y, nx + NAME_START.0.start, nx + NAME_START.0.end)).sum();
    start >= COVER_PIXELS && rows.iter().all(|&y| foreign(y, nx + COVER_REST, end) == 0)
}

/// Rows of the darkened ground a row of the tooltip's box has at least.
const TIP_ROW: usize = 30;

/// The lines of the game's tooltip of the row under the mouse in a store window `crop`, read from
/// their pixels: its box is the see-through black that darkens the window's white to
/// [`UNDER_TIP`] (the picked row's blue to [`PICKED_UNDER_TIP`]), its text white with a black
/// shadow in the window font ([`uifont::read_line`], the white alone as ink). It names the item
/// under the mouse whole, also a forged piece whose row the client cuts within the maker's name:
/// "+9 Very Very Very" over "StrongBonkjisSaber [4 Option]" for the row "+9 Very Very Ver" over
/// "y StrongBonkji..." (MerchiDerchi's Saber at 79,999,999 z, 179187_panel.png). Each line with
/// its pen and cell top, top down; empty where no box shows or a line does not decode exactly
/// (the cursor over it).
pub fn tooltip_lines(crop: &Rgba) -> Vec<(String, i32, i32)> {
    let dark = |p: [u8; 4]| (0..3).all(|i| (p[i] as i32 - UNDER_TIP[i] as i32).abs() <= 4) || is_picked_under_tip(p);
    // The rows of the box: the longest run of rows with its ground (a line of text in the box
    // leaves fewer of it, never none).
    let mut rows: Vec<(u32, u32, u32)> = Vec::new();
    for y in 0..crop.h {
        let xs: Vec<u32> = (0..crop.w).filter(|&x| dark(crop.px(x, y))).collect();
        if xs.len() >= TIP_ROW {
            rows.push((y, xs[0], xs[xs.len() - 1]));
        }
    }
    let mut best: &[(u32, u32, u32)] = &[];
    let mut start = 0;
    for i in 1..=rows.len() {
        if i == rows.len() || rows[i].0 > rows[i - 1].0 + 2 {
            if i - start > best.len() {
                best = &rows[start..i];
            }
            start = i;
        }
    }
    let Some((first, last)) = best.first().zip(best.last()) else { return Vec::new() };
    if last.0 - first.0 + 1 < uifont::CELL {
        return Vec::new();
    }
    let x0 = best.iter().map(|r| r.1).min().unwrap_or(0) as i32;
    let x1 = best.iter().map(|r| r.2).max().unwrap_or(0) as i32 + 1;
    let white = |p: [u8; 4]| p[0] == 255 && p[1] == 255 && p[2] == 255;
    let mut out = Vec::new();
    let (mut top, bottom) = (first.0 as i32 - 2, last.0 as i32);
    while top < bottom {
        let Some((text, pen, at)) = uifont::read_line(crop, (x0, x1), (top, bottom), &white) else { break };
        out.push((text, pen, at));
        top = at + uifont::CELL as i32 - 4;
    }
    out
}

/// The item's whole name a tooltip's lines give ([`tooltip_lines`]), its options' count ("[4
/// Option]") and slots taken off: the lines put together at the spaces where the client wrapped
/// them, or right on where it wrapped within a word. Each way.
fn tooltip_names(lines: &[(String, i32, i32)]) -> Vec<String> {
    static TAIL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let tail = TAIL.get_or_init(|| regex::Regex::new(r"(\s*\[[^\]]*\])+\s*$").unwrap());
    let texts: Vec<&str> = lines.iter().map(|l| l.0.trim()).collect();
    let mut out: Vec<String> = Vec::new();
    for glue in [" ", ""] {
        let name = tail.replace(&texts.join(glue), "").trim().to_string();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The whole maker of a crafted piece whose row cut the maker's name ([`CutRow`]), from the game's
/// tooltip of the row under the mouse ([`tooltip_lines`]): the piece of the store whose row shows
/// the refine and the star crumbs of the tooltip's name and the start of its maker, and whose icon
/// is the picture of its item ([`CutRow::shows`]) — the only one. It takes the maker (read letter
/// for letter) and the item; one of an item that carries no options needs no window then (the
/// user's rule). Up to 1.3.172 such a piece went into the market as made by "Bonkji..." (the row's
/// start), the tooltip of the same row named "Bonkji". Returns the note.
fn tooltip_to_cut_piece(s: &mut Session, crop: &Rgba, db: &mut Prices) -> Option<String> {
    let open = |p: &Piece| p.cut.is_some() && p.crafted.as_ref().is_some_and(|c| c.maker.ends_with("..."));
    if !s.pieces.iter().any(open) {
        return None;
    }
    let lines = tooltip_lines(crop);
    if lines.is_empty() {
        return None;
    }
    let mut fits: Vec<(u64, crate::market::Crafted)> = Vec::new();
    for name in tooltip_names(&lines) {
        let Some(c) = crate::market::crafted_piece(&name, db) else { continue };
        if crate::market::nameless_maker(&c.maker) {
            continue;
        }
        let (refine, _) = split_refine(&c.item);
        for p in s.pieces.iter().filter(|p| open(p)) {
            let (Some(k), Some(have)) = (&p.cut, &p.crafted) else { continue };
            let start = maker_key(have.maker.trim_end_matches('.'));
            if refine.unwrap_or(0) == k.name.refine && k.name.stars == c.stars && maker_key(&c.maker).starts_with(&start) && k.shows(&c.item) && !fits.iter().any(|f| f.0 == p.id && f.1 == c) {
                fits.push((p.id, c.clone()));
            }
        }
    }
    let [(id, c)] = fits.as_slice() else { return None };
    let p = s.pieces.iter_mut().find(|p| p.id == *id)?;
    let was = p.row.item.clone();
    if let Some(have) = p.crafted.as_mut() {
        (have.maker, have.item, have.element, have.sure) = (c.maker.clone(), c.item.clone(), c.element.clone(), true);
    }
    if !crate::gear::is_gear(&c.item) || crate::gear::bare(&c.item) {
        p.bare = true;
    }
    Some(format!("Tooltip: ganzer Hersteller {} für {} ({} z), {}", c.maker, was, zeny(p.row.price), c.item))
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
        // A count of one or two digits only where a third could not hide: its place, under the
        // name's start, shows the row's ground or the name's ink, no box or cursor over it. The
        // hovered name's dark box over "133" of "Nordfeld Beer" (1015-0837194-w0_panel.png) left
        // the "1" alone to read, and "1" was taken for the count.
        if dx == COUNT_DX && (1..3).contains(&s.len()) {
            let open = |p: [u8; 4]| is_light(p) || is_picked(p) || uifont::is_black(p) || near(p, MAKER_BLUE);
            let third = x0 + 14;
            if (top..top + 9).any(|y| (third..third + 6).any(|x| x >= 0 && y >= 0 && (x as u32) < img.w && (y as u32) < img.h && !open(img.px(x as u32, y as u32)))) {
                return None;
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
fn erase_count(pic: &mut Rgba, digits: &(i32, i32, String)) {
    for (x, y) in count_ink(digits) {
        if x < 0 || y < 0 || x as u32 >= pic.w || y as u32 >= pic.h {
            continue;
        }
        let i = ((y as u32 * pic.w + x as u32) * 4) as usize;
        if pic.data[i..i + 3].iter().all(|&v| v < 70) {
            pic.data[i..i + 3].copy_from_slice(&[255, 255, 255]);
        }
    }
}

/// The pixels a stack count's digits ink, as [`icon_count_digits`] read them: each digit's glyph
/// in its box, one every 7 pixels.
fn count_ink((x0, top, digits): &(i32, i32, String)) -> Vec<(i32, i32)> {
    use crate::inventory::GLYPHS;
    let mut out = Vec::new();
    for (k, d) in digits.chars().enumerate() {
        let Some((_, rows)) = GLYPHS.iter().find(|(c, _)| *c == d) else { continue };
        let pad = 6 - rows[3].len() as i32;
        for (dy, row) in rows[3..12].iter().enumerate() {
            for (dx, b) in row.bytes().enumerate() {
                if b == b'#' {
                    out.push((x0 + 7 * k as i32 + pad + dx as i32, top + dy as i32));
                }
            }
        }
    }
    out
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
    scan.rows.push(StoreRow { item, price: p.value, amount: None, lines: band.to_vec(), affixes: Vec::new(), enchants: None, slots: None, cards });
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
    /// An option box of the window whose text no read gave for sure ([`UNREAD_BOX`]): `affixes`
    /// are not all of the piece's options.
    pub unread: bool,
    /// The cards named in its title.
    pub cards: Vec<String>,
    /// A forged or brewed piece (see `market::Crafted`): who made it, its star crumbs ("Very
    /// Strong") and its element ("Fire"), for its options text ("Geschmiedet von <Maker>").
    /// Such a window's options go with no store row: the rows hold plain pieces only.
    pub maker: Option<String>,
    pub stars: Option<String>,
    pub element: Option<String>,
    /// The window cut its title within the maker's name or right after it ("+9 Very Very Very
    /// StrongBon...", 179119_panel.png; "Very Very Very StrongSellroys...", 179437): `maker` is
    /// only what it shows after the forge's words ("Bon..."), the item told by its description
    /// (see [`forged_by_description`]).
    pub maker_cut: bool,
    /// The maker as the title's pixels show it, letter for letter ([`pixel_item_title`]); the
    /// OCR's read of it otherwise ("Sellings Man" for "Selling`Man"), or the client's stand-in.
    pub maker_sure: bool,
    /// The window's title line.
    pub title: TextLine,
    /// The line the window's option boxes and slots hang under ([`item_part`], [`read_slots`]):
    /// its "Type" line, or the last line of a description longer than the window (see
    /// [`scrolled_window`]).
    pub anchor: TextLine,
}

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

/// Whether the window cut an item window's title short, as its pixels show it
/// ([`pixel_title_cut`]); `None` where they do not tell, or without the picture.
type TitleCut<'a> = &'a dyn Fn(&TextLine) -> Option<bool>;

/// The text of a line that may be an item window's title (as the OCR read it), and whether the
/// window may have cut it short: as its pixels show it ([`TitleCut`]), else as wide as a cut
/// title ([`TITLE_CUT_W`]), since the OCR loses the dots.
fn title_text(l: &TextLine, cut: TitleCut) -> (String, bool) {
    (clean_name(&l.text), cut(l).unwrap_or(l.w >= TITLE_CUT_W))
}

/// The ink of the line of an item window's title from `x0` on, black, in the cell at `top`: its
/// columns up to the last ink before [`uifont::END_GAP`] blank columns or `x1` (what stands
/// further right is no part of it). Empty without ink.
fn title_ink(img: &Rgba, top: i32, x0: i32, x1: i32) -> Vec<u16> {
    let cols = uifont::ink_columns(img, top, x0, x1, &uifont::is_black);
    let Some(first) = cols.iter().position(|&c| c != 0) else { return Vec::new() };
    let mut last = first;
    for (i, &c) in cols.iter().enumerate().skip(first) {
        if c != 0 {
            last = i;
        } else if i - last >= uifont::END_GAP as usize {
            break;
        }
    }
    cols[..=last].to_vec()
}

/// Whether an item window's title ends in the window's "...": in the cell at `top` the line's
/// last ink ([`title_ink`]) is three dots of 1 x 2 pixels four columns apart in cell rows 9 and
/// 10, as [`cut_mark`] finds them in a store's rows.
fn title_cut_mark(img: &Rgba, top: i32, x0: i32, x1: i32) -> bool {
    let cols = title_ink(img, top, x0, x1);
    let last = cols.len() as i32 - 1;
    let dot = 0b11 << 9;
    let col = |x: i32| if x >= 0 { cols[x as usize] } else { 0 };
    last >= 8 && (0..3).all(|k| col(last - 4 * k) == dot) && (1..4).all(|d| col(last - d) == 0 && col(last - 4 - d) == 0)
}

/// Whether the window cut the item window's title at `l` (as the OCR read it) short, as its
/// pixels show it: cut where the black ink of its line ends in the window's "..."
/// ([`title_cut_mark`]); whole where it ends where the OCR's box ends, a letter. The OCR loses the
/// dots, so a whole title as wide as a cut one ("[Costume] Short Haired Cat Ears", Mafioso
/// 17.10.2026 12:15:15, whose text "[Costume] Short Haired Cat Ears - White" has too) was taken
/// for the start of both and named neither. `None` where the pixels do not tell: the ink goes on
/// past the box (the OCR lost the end, or the cursor is there) or is not found.
pub fn pixel_title_cut(crop: &Rgba, l: &TextLine) -> Option<bool> {
    let x0 = (l.x - 3.0).floor() as i32;
    // The OCR's box may end before the title does (the "B..." of "+9 Double Kingbird Gakkung
    // B..." lost, 12084_panel.png): the line ends at a gap, not at the box.
    let x1 = ((l.x + l.w + 60.0).ceil() as i32).min(crop.w as i32);
    let (ta, tb) = ((l.y - 5.0).floor() as i32, (l.y + 2.0).ceil() as i32);
    if x0 < 0 || ta < 0 || tb + uifont::CELL as i32 >= crop.h as i32 || x1 - x0 < 24 {
        return None;
    }
    if (ta..tb).any(|top| title_cut_mark(crop, top, x0, x1)) {
        return Some(true);
    }
    // The line's ink over all its rows: where it ends.
    let end = (ta..tb).map(|top| title_ink(crop, top, x0, x1).len() as i32).max().filter(|&n| n > 0)? + x0;
    ((end as f32 - (l.x + l.w)).abs() <= 3.0).then_some(false)
}

/// The piece an item window's title names: an item of the game (with refine and cards), a
/// forged or brewed one ("Lisel_HexesGladius"), or an item read one letter off. A title that
/// may be cut short ([`title_text`]) is only the item whose name starts so when no other one does.
fn title_piece(l: &TextLine, db: &mut Prices, cut: TitleCut) -> Option<(String, Vec<String>, Option<crate::market::Crafted>)> {
    let (n, wide) = title_text(l, cut);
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
    item_info(lines, db, &|_| None)
}

/// [`parse_item_info`] with the picture the lines were read from (`crop`): whether the window cut
/// its title short as the pixels show it ([`pixel_title_cut`]) where they tell it.
pub fn parse_item_info_pictured(lines: &[TextLine], crop: &Rgba, db: &mut Prices) -> Option<ItemInfo> {
    item_info(lines, db, &|l| pixel_title_cut(crop, l))
}

fn item_info(lines: &[TextLine], db: &mut Prices, cut: TitleCut) -> Option<ItemInfo> {
    // Only the rightmost window: a title it does not show is no reason to take the one beside it
    // (the comparison's, the character's own piece). A window whose description runs past its
    // end shows no "Type" line; it is the one on offer when it stands right of the one that does.
    let typed = item_types(lines).first().copied();
    let scrolled = scrolled_window(lines, db, cut).filter(|(_, end, _)| typed.is_none_or(|t| end.x > t.x + 20.0));
    let mut maker_cut = false;
    let (name, anchor, (item, cards, crafted)) = match scrolled {
        Some(w) => w,
        None => {
            let t = typed?;
            let (name, piece) = lines
                .iter()
                .filter(|l| l.y < t.y && l.y > t.y - 420.0 && TITLE_DX.contains(&(l.x - t.x)))
                .filter_map(|l| title_piece(l, db, cut).map(|p| (l, p)))
                .min_by(|a, b| a.0.y.total_cmp(&b.0.y))
                .or_else(|| piece_by_description(lines, t, db, cut).map(|(l, item, cards)| (l, (item, cards, None))))
                .or_else(|| {
                    let (l, c) = forged_by_description(lines, t, db, cut)?;
                    maker_cut = true;
                    Some((l, (c.item.clone(), Vec::new(), Some(c))))
                })?;
            (name, t, piece)
        }
    };
    let (affixes, unread) = piece_options(lines, name);
    let (maker, stars, element) = crafted.map_or((None, None, None), |c| (Some(c.maker), c.stars, c.element));
    Some(ItemInfo { item, cards, affixes: affixes.into_iter().take(10).collect(), unread, maker, stars, element, maker_cut, maker_sure: false, title: name.clone(), anchor: anchor.clone() })
}

/// The title of an item window (`info`, its title line as the OCR read it) read from its pixels
/// in the window font ([`uifont::read_line`]), black and a maker's blue ([`name_ink`]): the OCR
/// reads a maker's name letter for letter only by luck ("+8 Sellings MansGladius" for the
/// client's "+8 Selling`MansGladius", MesoMaker's Gladius at 14,999,999 z on 17.10.2026, whose
/// window then went to no row and whose price never reached the market). The title stands where
/// the OCR's line does, its cell top two rows above the line's top (as [`pixel_title`] puts it);
/// the window's close button right of it is more than a word gap away. `None` where the pixels do
/// not give the title exactly (the cursor or a tooltip over it, a title the window cut).
pub fn pixel_item_title(crop: &Rgba, t: &TextLine) -> Option<String> {
    let (x0, y) = (t.x.round() as i32, t.y.round() as i32);
    let (text, _, _) = uifont::read_line(crop, (x0 - 6, x0 + t.w.round() as i32 + 40), (y - 6, y + 3), &name_ink)?;
    Some(text)
}

/// An item window's forged or brewed piece as its title's pixels give it ([`pixel_item_title`]):
/// the maker then is the one the game drew (`sure`), unless it is the client's stand-in for a name
/// not loaded yet. Also for a window whose piece the OCR's title did not tell (its item from the
/// description): the pixels may name its maker. Not for a title the window cut (`maker_cut`),
/// whose maker is only a start.
fn with_pixel_maker(info: &mut ItemInfo, crop: &Rgba, db: &mut Prices) {
    if info.maker_cut {
        return;
    }
    let Some(c) = pixel_item_title(crop, &info.title).and_then(|t| crate::market::crafted_piece(&t, db)) else { return };
    if c.item != info.item {
        return;
    }
    info.maker_sure = !crate::market::nameless_maker(&c.maker);
    (info.maker, info.stars, info.element) = (Some(c.maker), c.stars, c.element);
}

/// The forged or brewed piece of an item window whose title the window cut within the maker's
/// name or right after it ("+9 Very Very Very StrongBon...", 179119_panel.png): the refine, the
/// star crumbs and the element as the title shows them, the item by the description under it
/// (`itemdesc::Descriptions::identify`, the client's texts, a piece of equipment only), and of
/// the maker the start the title shows, "..." after it ("Bon..."; "Sellroys..." of 179437 may
/// hold the genitive "s" already). Only titles as wide as cut ones with star crumbs: without them
/// nothing in a title tells a maker's name from an item's (the element follows the maker's name,
/// cut off with it). Its title's line and the piece.
fn forged_by_description<'a>(lines: &'a [TextLine], t: &TextLine, db: &mut Prices, cut: TitleCut) -> Option<(&'a TextLine, crate::market::Crafted)> {
    let title = cut_title(lines, t, cut)?;
    // The cut as the OCR reads it: "...", ",..", "…".
    let n = clean_name(&title.text);
    let n = n.trim_end_matches(['.', ',', '…', ' ']);
    let (refine, base) = crate::market::refine_and_base(n);
    if refine.is_some_and(|r| r > 20) {
        return None;
    }
    // The element stands after the maker's name: cut off with the rest.
    let (stars, rest) = crate::market::forge_words(&base);
    let rest = rest.trim();
    if stars.is_none() || rest.chars().filter(|c| c.is_alphanumeric()).count() < 2 || !rest.chars().all(uifont::name_char) {
        return None;
    }
    let shown = description_lines(lines, t, title);
    let d = crate::itemdesc::all_descriptions(std::time::Duration::ZERO)?;
    let item = d.identify(&shown.iter().map(String::as_str).collect::<Vec<_>>(), "", 0)?;
    // The market's name of it, no other item's (see `piece_by_description`), and a piece of
    // equipment: only those are forged.
    let signs = |s: &str| s.chars().filter(|c| c.is_alphanumeric() || !c.is_ascii()).flat_map(char::to_lowercase).collect::<String>();
    let name = db.exact_game_item(&item.name).filter(|n| signs(n) == signs(&item.name) && crate::gear::is_gear(n))?;
    let item = match refine {
        Some(r) if r > 0 => format!("+{r} {name}"),
        _ => name,
    };
    Some((title, crate::market::Crafted { item, maker: format!("{rest}..."), stars, element: None, sure: false }))
}

/// Lines a window too short for its description shows of it at least: the client draws such a
/// window at its full height, 17 rows of text and more (2231323_panel.png).
const SCROLLED_LINES: usize = 8;

/// An item window whose description is longer than the window (set bonuses: the "+9 Subjugation
/// Team's Armor" of 2231323_panel.png) shows the description's first lines with a scroll bar, its
/// "Type" line further down and out of sight. It counts when its title names a piece of
/// equipment and the lines under it, in the column 4 px right of the title, are the start of
/// that item's text in the client ([`crate::itemdesc::Descriptions::shows_start`]); never by a
/// guess, so not before the client's texts are read. The rightmost such window: its title's line,
/// the last line of its description (where the option boxes and slots hang under, as under a
/// "Type" line) and its piece.
#[allow(clippy::type_complexity)]
fn scrolled_window<'a>(lines: &'a [TextLine], db: &mut Prices, cut: TitleCut) -> Option<(&'a TextLine, &'a TextLine, (String, Vec<String>, Option<crate::market::Crafted>))> {
    // Titles: a line with the description's first line 15 to 32 px under it, 1 to 12 px right.
    let mut titles: Vec<(&TextLine, &TextLine)> = lines
        .iter()
        .filter_map(|l| {
            let first = lines.iter().filter(|d| TITLE_DX.contains(&(l.x - d.x)) && (15.0..=32.0).contains(&(d.y - l.y))).min_by(|a, b| a.y.total_cmp(&b.y))?;
            Some((l, first))
        })
        .collect();
    titles.sort_by(|a, b| b.1.x.total_cmp(&a.1.x));
    let mut descriptions = None;
    for (title, first) in titles {
        let mut col: Vec<&TextLine> = lines.iter().filter(|l| (-1.5..=2.5).contains(&(l.x - first.x)) && l.y >= first.y).collect();
        col.sort_by(|a, b| a.y.total_cmp(&b.y));
        let mut end = 0;
        while end + 1 < col.len() && col[end + 1].y - col[end].y <= 80.0 {
            end += 1;
        }
        if end + 1 < SCROLLED_LINES || col[..=end].iter().any(|l| type_line(&l.text)) {
            continue;
        }
        let Some(piece) = title_piece(title, db, cut).filter(|(item, _, crafted)| crafted.is_some() || crate::gear::is_gear(item)) else { continue };
        let d = match &descriptions {
            Some(d) => d,
            None => descriptions.insert(crate::itemdesc::all_descriptions(std::time::Duration::ZERO)?),
        };
        let shown = description_lines(lines, first, title);
        if d.shows_start(&piece.0, &shown.iter().map(String::as_str).collect::<Vec<_>>()) {
            return Some((title, col[end], piece));
        }
    }
    None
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
/// as wide as a cut one, or cut short as its pixels show (see [`title_text`]), in its column above
/// the "Type" line, the description starting right under it. A whole title as wide is one too:
/// its text may be misread, the description names the item.
fn cut_title<'a>(lines: &'a [TextLine], t: &TextLine, cut: TitleCut) -> Option<&'a TextLine> {
    lines
        .iter()
        .filter(|l| l.y < t.y && l.y > t.y - 420.0 && TITLE_DX.contains(&(l.x - t.x)))
        .filter(|l| lines.iter().any(|d| (-1.5..=2.5).contains(&(d.x - t.x)) && (15.0..=32.0).contains(&(d.y - l.y))))
        .filter(|l| l.w >= TITLE_CUT_W || cut(l) == Some(true))
        .min_by(|a, b| a.y.total_cmp(&b.y))
}

/// The piece of an item window whose title names no item by itself (see [`title_piece`]), by the
/// description under it (`itemdesc::Descriptions::identify`, the client's texts): a title the
/// window cut short after the cards ("+7 Double Bloody Fatal Boulde...": two Hydra Cards, a
/// Boulder Dwarf Captain Card and an item the title does not show, 18236_panel.png, see
/// `cards::split_cut`), or the start of several items ("[Costume] Nordfeld Platinum ...", the
/// costume and its bound twin, 28995_panel.png). Only titles that may be cut short, only the item
/// the description names alone, never an item the start of the title does not fit. Returns the
/// title's line, the market name ("+7 Stiletto") and the cards of the title.
fn piece_by_description<'a>(lines: &'a [TextLine], t: &TextLine, db: &mut Prices, cut: TitleCut) -> Option<(&'a TextLine, String, Vec<String>)> {
    let title = cut_title(lines, t, cut)?;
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
    // The letters right before the window's "..." the OCR often reads wrong ("[Costume] Giant
    // Scythe of Bat.." of "... of Ba...", Mafioso 17.10.2026 15:54:59, whose costume was never
    // named so): a start no item has counts up to its last whole word, the text names the item.
    let start = match start.rsplit_once(' ') {
        _ if start.is_empty() || d.any_starting(&start) => start,
        Some((head, _)) if d.any_starting(head) => head.to_string(),
        _ => return None,
    };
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
/// rows joined (see [`join_option`]): boxes stand 29 px apart, the rows of a box 15 px. With
/// whether a box's text is not known for sure ([`ItemInfo::unread`]): one marked so by
/// [`read_option_boxes`], or one whose second row was lost.
fn piece_options(lines: &[TextLine], name: &TextLine) -> (Vec<String>, bool) {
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
    // The boxes: rows 15 px apart go together, starting where the box's first row does (a
    // wrapped option goes on at the box's left edge). Not a market sign's text the window lets
    // through beside the box: "Non" 31 px left of "Physical Damage to Normal Enemies +5%" and
    // 8 px lower made one box of the two, no option, and Jaypie's +10 Wire Whip went out with two
    // of its three options (17.10.2026 14:42:17). (top, one row of text only, the option)
    let mut boxes: Vec<(f32, bool, Option<String>)> = Vec::new();
    let mut unread = rows.iter().flatten().any(|l| l.text == UNREAD_BOX);
    let mut i = 0;
    while i < rows.len() {
        let mut j = i + 1;
        while j < rows.len() && cy(rows[j][0]) - cy(rows[j - 1][0]) <= 20.0 && (rows[j][0].x - rows[i][0].x).abs() <= 6.0 {
            j += 1;
        }
        // A line as tall as two rows is a box's whole text (see `read_option_boxes`).
        let single = j - i == 1 && rows[i].iter().all(|l| l.h < 20.0);
        let option = join_option(&rows[i..j]);
        // A line that is an option by itself in rows that together are none: something else
        // stood on its row or next to it (the "i" of a sprite beside schaxty's Nordium Plate's
        // boxes, 17.10.2026 16:08:16). Leaving the option out would be another piece's offer.
        unread |= option.is_none() && rows[i..j].iter().flatten().any(|l| join_option(&[vec![*l]]).is_some());
        boxes.push((rows[i][0].y, single, option));
        i = j;
    }
    let mut out = Vec::new();
    for (k, (y, single, o)) in boxes.iter().enumerate() {
        // One row read, but the next option 44 px further down, not 29: this box has two rows
        // and the second was lost ("Magical Damage Taken from Earth Enemies -1" of "-10%", 4622).
        let lost_row = *single && boxes.get(k + 1).is_some_and(|next| next.2.is_some() && (38.0..=50.0).contains(&(next.0 - y)));
        unread |= lost_row;
        if let Some(o) = o.as_ref().filter(|o| !lost_row && !out.contains(*o)) {
            out.push(o.clone());
        }
    }
    (out, unread)
}

/// The text of one option box from its rows of OCR lines (each row left to right): `None` when
/// it is no option for sure. The pieces of a row the OCR split at a gap go together with a
/// space. The OCR reads "%" as "0/0" ("MSP +50/0" is MSP +5%). What is left must be one of the
/// client's random options ([`crate::options`], kept as the English client writes them) or an
/// enchantment's name ([`enchant`]): "Enchant Armor with Fire-Property" has no number, an option
/// in percent shows its "%" ("-7" of "-7%" wrapped to a row of its own and lost, 14248_panel.png,
/// is none), and what the OCR garbled ("MA TK +9") is none either.
fn join_option(rows: &[Vec<&TextLine>]) -> Option<String> {
    option_text(rows).filter(|t| crate::options::is_option(t) || enchant(t) == Some(t.as_str()))
}

/// [`join_option`] before the check against the client's options: what a read of a box says, to
/// be compared with another read of it ([`read_option_boxes`]): a read that lost the "%" says
/// something else than one that has it.
///
/// A long option wraps where the box ends, between words, inside a word or inside its value:
/// "Physical Damage Taken from Neutral Enemies" and "-8%" (19143_panel.png), "Magical Damage
/// Taken from Earth Enemies -1" and "0%" (4622_panel.png), "Physical Damage Taken from Small Size
/// Enemi" and "es -4%" (1209069_panel.png). Each break goes together with a space or without; the
/// way that makes one of the client's options is the box's text. Where none does, the rows go
/// together by their signs (with a space before a sign, without one inside a number) and the text
/// must have the shape of an option.
fn option_text(rows: &[Vec<&TextLine>]) -> Option<String> {
    let texts: Vec<String> = rows.iter().map(|r| row_text(r)).filter(|t| !t.is_empty()).collect();
    if texts.is_empty() || texts.len() > 4 {
        return None;
    }
    static PERCENT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    // "0/0", also "0/o" ("+80/o" in the read of a two-row box as one row, 18236_panel.png).
    let percent = PERCENT.get_or_init(|| regex::Regex::new(r"([+-][0-9]+)0/[0o]\b").unwrap());
    let mend = |t: &str| percent.replace_all(t, "${1}%").into_owned();
    let joined: Vec<String> = (0..1u32 << (texts.len() - 1))
        .map(|spaces| {
            let mut text = texts[0].clone();
            for (k, t) in texts[1..].iter().enumerate() {
                if spaces >> k & 1 == 1 {
                    text.push(' ');
                }
                text.push_str(t);
            }
            mend(&text)
        })
        .collect();
    // An option first: an enchantment's name may be one slip off an option ("STR +3 DEX -3").
    let known: [fn(&str) -> Option<String>; 2] = [crate::options::english, |t| enchant(t).map(String::from)];
    for known in known {
        let mut found: Vec<String> = joined.iter().filter_map(|t| known(t)).collect();
        found.sort();
        found.dedup();
        match found.len() {
            1 => return found.pop(),
            0 => {}
            _ => return None,
        }
    }
    let mut text = String::new();
    for line in texts {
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
    let text = mend(&text);
    // A sentence of a description ("ATK +2.") is no option.
    if text.chars().count() > 60 || text.chars().any(char::is_control) || text.ends_with(['.', ',', ':']) {
        return None;
    }
    static SHAPE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let shape = SHAPE.get_or_init(|| regex::Regex::new(r"^[A-Za-z][A-Za-z'./ -]*[A-Za-z)] [+-][0-9]{1,5}%?(?: \([A-Za-z][A-Za-z ]*\))?$").unwrap());
    shape.is_match(&text).then_some(text)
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
    // Only named ones: "STR +3" and the like differ in one digit from their neighbours. And only
    // one: "HP Stone (Middle)" and "SP Stone (Middle)" are one letter apart. One slip changes the
    // length by one letter at most: the distance only for those (it ran for some 200 names on
    // every line of every item window).
    let letters = f.chars().count();
    let mut near = list
        .iter()
        .filter(|(k, ks, _)| *ks == s && k.len() >= 10 && k.chars().count().abs_diff(letters) <= 1 && k.chars().filter(|c| c.is_alphabetic()).count() >= 8)
        .filter(|(k, _, _)| strsim::levenshtein(k, &f) <= 1)
        .map(|(_, _, e)| *e);
    match (near.next(), near.next()) {
        (Some(e), None) => Some(e),
        _ => None,
    }
}

/// An enchantment's description window, opened from a slot of an item window: its name at the
/// top right of its picture ("Merchant's Essence Lv.1"), its description below it as an item
/// window has them (the first line 23 px under the name, 4 px further right, the next ones 19 px
/// apart), but no "Type" line (10001 and 4257_panel.png). Returns the enchantment as the game
/// spells it. A line of another window that is an enchantment's name too ("Critical" of the
/// status window, "Status Point" 13 px under it) has no such description under it. A bonus's
/// description may be one line that says the name once more ("DEF +15" over "DEF +15.",
/// search_screenshot_212458.png).
pub fn parse_enchant_window(lines: &[TextLine]) -> Option<&'static str> {
    lines.iter().find_map(|t| {
        let e = enchant(&t.text)?;
        let mut col: Vec<&TextLine> = lines.iter().filter(|l| l.y > t.y + 5.0 && l.y < t.y + 320.0 && (2.0..=6.0).contains(&(l.x - t.x))).collect();
        col.sort_by(|a, b| a.y.total_cmp(&b.y));
        let opens = col.first().is_some_and(|f| (19.0..=27.0).contains(&(f.y - t.y)));
        let goes_on = col.get(1).is_some_and(|s| (14.0..=24.0).contains(&(s.y - col[0].y)));
        let restates = col.first().is_some_and(|f| f.text.trim().strip_suffix('.').is_some_and(|s| enchant(s) == Some(e)));
        (opens && (goes_on || restates) && !col.iter().any(|l| type_line(&l.text))).then_some(e)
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

/// The row of the store the item window shows, of the rows that are no pieces of equipment (those
/// are [`window_piece`]'s): the picked one when it is that piece and the store's rows still show
/// what was read (`fresh`), else the only row of that piece.
fn tied_row(s: &Session, info: &ItemInfo, fresh: bool) -> Option<StoreRow> {
    let plain = |r: &StoreRow| !s.pieces.iter().any(|p| p.crafted.is_none() && p.row.item == r.item && p.row.price == r.price);
    s.picked.clone().filter(|r| fresh && same_piece(&r.item, &info.item) && plain(r)).or_else(|| {
        let same: Vec<&StoreRow> = s.rows.iter().filter(|r| same_piece(&r.item, &info.item)).collect();
        (same.len() == 1 && plain(same[0])).then(|| same[0].clone())
    })
}

/// The store row the item window of a piece shows, as it goes out with the window: the
/// window's options, and the cards of the title where the store's list cut the name. The row
/// keeps its name: the server knows it by that (see [`same_piece`]).
fn with_window(mut row: StoreRow, info: &ItemInfo) -> StoreRow {
    row.affixes = info.affixes.clone();
    // The window's option boxes: no enchantment among them.
    row.enchants = Some(Vec::new());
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
/// make way for one line with that text, or with [`UNREAD_BOX`] where it gives none.
///
/// The mark of an option box with text that no read gives for sure: the window's options are not
/// all known ([`ItemInfo::unread`]). Without it such a box was left out and the piece went out
/// with an option less, as if it had none there.
pub const UNREAD_BOX: &str = "\u{fffd}";
fn read_option_boxes(crop: &Rgba, lines: &mut Vec<TextLine>, t: &TextLine, ocr: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>) {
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
    // From the pixels first: the OCR reads only what they do not give. A box without dark ink has
    // no text to read (the slots' box, its diamonds grey); one with ink the pixels do not give
    // (another colour than the font's black, the cursor) goes to the OCR.
    let inked = |b: &Rect| (b.y..b.y + b.h).any(|y| (b.x..b.x + b.w).any(|x| crop.px(x, y)[..3].iter().all(|&c| c < 150)));
    let exact: Vec<Option<String>> = stack.iter().map(|b| if inked(b) { exact_box(crop, b) } else { Some(String::new()) }).collect();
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
    let again: Vec<TextLine> = if exact.iter().all(Option::is_some) { Vec::new() } else { ocr(&pic).unwrap_or_default().into_iter().map(shift).collect() };
    let inside = |l: &TextLine, b: &Rect| {
        let (cx, cy) = (l.x + l.w / 2.0, l.y + l.h / 2.0);
        cx >= b.x as f32 && cx <= (b.x + b.w) as f32 && cy >= b.y as f32 && cy <= (b.y + b.h) as f32
    };
    let mut decided = Vec::new();
    // The slots' box under the options (see `slot_bar`): its pictures are no text.
    let slots_at = slot_bar(crop, t);
    for (b, exact) in stack.iter().zip(exact) {
        if let Some(o) = exact {
            if !o.is_empty() {
                decided.push(TextLine { w: 7.0 * o.chars().count() as f32, text: o, x: b.x as f32 + 8.0, y: b.y as f32 + 4.0, h: b.h as f32 - 8.0 });
            }
            continue;
        }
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
            // The head's signs one by one, spaces aside; the rest is the second row, its spaces
            // as read ("es -4%" of "Enemi" and "es -4%").
            let rest = whole.and_then(|w| {
                let mut chars = w.char_indices().filter(|(_, c)| !c.is_whitespace());
                let starts = head.chars().filter(|c| !c.is_whitespace()).all(|c| chars.next().map(|(_, x)| x) == Some(c));
                starts.then(|| chars.next().map_or(String::new(), |(i, _)| w[i..].to_string()))
            });
            if let Some(rest) = rest.filter(|r| !r.is_empty()) {
                let row = |t: &str| TextLine { text: t.to_string(), x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
                let (a, z) = (row(&head), row(&rest));
                pick = join_option(&[vec![&a], vec![&z]]);
            }
        }
        // Over the box's rows of text (two rows: 28 px high). A box with text that no read gives
        // for sure leaves its mark there (see `UNREAD_BOX`); not the slots' box, whose cards and
        // enchantments' pictures are ink but no text (the +9 Bible's cards, the Taming Ring's egg,
        // 17.10.2026), nor a box no read found any text in.
        let texted = !first.is_empty() || !second.is_empty();
        let slots = slots_at.is_some_and(|(_, yt, _)| (b.y as i32 - yt - 1).abs() <= 3);
        match pick {
            Some(o) => decided.push(TextLine { w: 7.0 * o.chars().count() as f32, text: o, x: b.x as f32 + 8.0, y: b.y as f32 + 4.0, h: b.h as f32 - 8.0 }),
            None if texted && !slots => decided.push(TextLine { w: 7.0, text: UNREAD_BOX.to_string(), x: b.x as f32 + 8.0, y: b.y as f32 + 4.0, h: b.h as f32 - 8.0 }),
            None => {}
        }
    }
    // Beside the boxes and in the 9 px between them the world behind the window shows: what the
    // OCR read there, where `piece_options` looks for the options, is none of the window's text,
    // also where it reaches out over the boxes' top or bottom. A character's sprite left of
    // schaxty's Nordium Plate's boxes, read as "i" on the row of its second box, made that box
    // "i Variable Casting Time -9%", no option, and the piece went out with "MHP +238" alone
    // (17.10.2026 16:08:16); a shop's sign half under the first box of Mustta's Guard's Boots
    // ("Nori'") cost them their "MHP +212" (16:08:01).
    let beside = |l: &TextLine| l.y < y1 as f32 && l.y + l.h > y0 as f32 && l.x > t.x + *TITLE_DX.start() - AFFIX_LEFT.end && l.x < x1 as f32;
    lines.retain(|l| !stack.iter().any(|b| inside(l, b)) && !beside(l));
    lines.extend(decided);
}

/// An option box's text from its pixels: the client draws an option in its window font, black on
/// the box's white (19022_panel.png: "MSP +48", "FLEE +9"), which `uifont` reads exactly, so no
/// OCR slip makes another value of it ("MHP +5%" read as "MHP +506" in 158245_panel.png). A box
/// of two rows (36 px inside) has its rows joined as the OCR's are ([`join_option`]). Each row
/// read is painted white before the next: a row's descenders reach into the next row's cell (the
/// "y" of "Physical" over "-8%", 19143_panel.png), which the reader takes for other ink. `None`
/// where the pixels do not give it exactly (the cursor over it, another colour) or ink is left
/// in the box once its rows are read.
fn exact_box(crop: &Rgba, b: &Rect) -> Option<String> {
    use crate::uifont::{is_black, paint, read_line, width, CELL};
    const M: u32 = 4;
    let mut pic = crop.crop(b.x as i32, b.y as i32 - M as i32, b.w, b.h + 2 * M);
    let mut rows = Vec::new();
    let mut tops = (M as i32 - 3, M as i32 + 6);
    for _ in 0..(b.h + 8) / 15 {
        let (text, pen, top) = read_line(&pic, (0, b.w as i32), tops, &is_black)?;
        paint(&mut pic, pen, top, &text, [255, 255, 255, 255]);
        tops = (top + CELL as i32 - 2, top + CELL as i32 + 3);
        rows.push(TextLine { w: width(&text).unwrap_or(0) as f32, text, x: (b.x as i32 + pen) as f32, y: (b.y as i32 - M as i32 + top) as f32, h: 12.0 });
    }
    if (M..M + b.h).any(|y| (0..b.w).any(|x| is_black(pic.px(x, y)))) {
        return None;
    }
    join_option(&rows.iter().map(|r| vec![r]).collect::<Vec<_>>())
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
    /// The windows the read showed (a store's rows, an item window, an enchantment's window)
    /// without the world around them, in the frame, and their fingerprint (see [`parts_fp`]):
    /// while it stays, the windows show what was read, whatever moves around them.
    content: Vec<Rect>,
    content_fp: Option<u64>,
    /// An item window: the piece of the store it showed (`None`: none of them) and, when the
    /// picked row told it, the fingerprint of the store's rows then (it holds while they stay).
    item: Option<(Option<u64>, Option<u64>)>,
    /// An enchantment's window: the enchantment, and whether its piece is decided.
    enchant: Option<(&'static str, bool)>,
    /// The item window's own pixels in the frame and their fingerprint (see [`item_part`]): while
    /// they stay, the window shows the piece it was matched to, whatever the picked row does since.
    item_parts: Vec<Rect>,
    item_fp: Option<u64>,
    /// What the item window showed, and the row of the store it went with when that is no piece
    /// of equipment (see [`tied_row`]).
    info: Option<ItemInfo>,
    tied: Option<(String, u64)>,
    /// The fingerprint of the store's rows when the item window appeared or last changed (see
    /// [`ShopWatch::sights`]): the picked row tells its piece only while they still show that.
    sight: Option<u64>,
    /// The price of the row the frame showed picked when the item window appeared, and its place
    /// among the rows at that price, top to bottom (see [`picked_price`]).
    pick: Option<(u64, usize)>,
    /// What the item window's slots showed (see [`read_slots`]), for a piece it goes with later.
    slots: Option<SlotRead>,
}

/// A row of a store whose session ended, to go out in this scan or never: the store's kind,
/// title, merchant and place with it (see [`end_session`]).
/// The rows of a store whose session ended: kind, title, merchant, row, where the character
/// stood, and for the player's own store when its setup window appeared.
type Parting = (StoreKind, Option<String>, Option<String>, StoreRow, Option<(u16, u16)>, Option<f64>);

/// The store window being looked at: what was handed on already, and (for the player's own
/// store) what waits for a second look.
#[derive(Clone, Debug)]
struct Session {
    key: Rect,
    kind: StoreKind,
    sent: Vec<(String, u64)>,
    /// Rows read only while the title bar was covered (the tooltip of a row under the mouse,
    /// the "Sellable Item List" over a buying store): they wait for a read that shows them
    /// with the merchant, since the server keeps no price without one.
    nameless: Vec<(String, u64)>,
    /// The player's own store, which names no merchant: its rows go as they are.
    own: bool,
    pending: Vec<StoreRow>,
    fp: u64,
    at: f64,
    /// Who sells or buys, and the store's title.
    merchant: Option<String>,
    title: Option<String>,
    /// The title of the store in the Shop Search where the search opened it from afar (see
    /// [`SearchWatch::opened_from`]): the client names no merchant then, and its rows and pieces
    /// go out as the search's offers of that store, with its title and no merchant, as the
    /// search's own rows would (see [`SearchOffer`]).
    search_shop: Option<String>,
    /// Every row its reads showed (item and price).
    shown: Vec<(String, u64)>,
    /// The rows last read and the one picked, for the options of an item window.
    rows: Vec<StoreRow>,
    picked: Option<StoreRow>,
    /// Rows whose options went out.
    affixed: Vec<(String, u64)>,
    /// The pieces of equipment the store's rows showed, crafted ones too (see [`Piece`]): held
    /// until their item window is read and matched to them. Those never matched go nowhere.
    pieces: Vec<Piece>,
    /// The piece of the picked row in the store's last read.
    picked_piece: Option<u64>,
    /// The store's rows in the frame and their fingerprint at its last read (see [`parts_fp`]):
    /// while they show the same, so does the picked row.
    content: Vec<Rect>,
    content_fp: Option<u64>,
    /// The prices of the store's rows where its reads showed them, in the frame (see
    /// [`merged_marks`]): the price of a row the game's tooltip covers now, from a read before.
    marks: Vec<(Rect, u64)>,
    /// Items whose rows showed their slots ("Blade [3]"): pieces of equipment where the client's
    /// descriptions are not known.
    slotted: Vec<String>,
    /// Scans in a row without the store's window.
    gone: u32,
    /// When a frame showed the store's window last.
    seen_at: f64,
    /// When its window appeared.
    began: f64,
    /// The last store read while the client's descriptions were still being read, when it had
    /// rows they have to tell (a bare "Nordfeld Soldier's Armor" may be a piece of equipment):
    /// its rows and which of them count, taken once the descriptions are there.
    undecided: Vec<(StoreRow, bool)>,
    /// Rows of this store that waited for an outcome of their own (another store's pieces went
    /// out in the same scan): its title, merchant and place with each.
    carry: Vec<(Option<String>, Option<String>, StoreRow, Option<(u16, u16)>)>,
    /// Where the character stood when the store was read last (`ShopWatch::position`; an earlier
    /// read's while a read finds the coordinates covered).
    pos: Option<(u16, u16)>,
    /// Whether its pieces go out only with their slots read (see [`Piece::slots_needed`]).
    slots_needed: bool,
    /// Rows with a price whose item no read of the store knew ([`unread_rows`]): name as read,
    /// price, and how many such rows one read showed at most. Noted when the session ends,
    /// unless a row of that price was taken after all (another read named it).
    unread: Vec<(String, u64, usize)>,
    /// Item windows read while the store was open that went to no piece (no row picked, another
    /// one picked), with their slots: when the store closes, one goes to the last piece of its
    /// item without a window (see [`last_windows`]).
    strays: Vec<(ItemInfo, Option<SlotRead>)>,
    /// Crafted rows whose maker the client showed only as its stand-in so far
    /// ([`crate::market::nameless_maker`]): they become pieces once a read shows the maker;
    /// those still waiting when the store closes are noted.
    maker_wait: Vec<MakerWait>,
}

/// A crafted row of a store whose maker the client had not loaded yet (see [`Session::maker_wait`]).
#[derive(Clone, Debug)]
struct MakerWait {
    /// The item ("Embryo"), or for a row that cut the maker's name ([`CutRow`]) the name as shown.
    item: String,
    price: u64,
    cut: bool,
}

/// Notes a crafted row whose maker the client shows as its stand-in ("Nameless") as waiting for
/// the maker, once per store visit.
fn wait_for_maker(s: &mut Session, r: &StoreRow, cut: bool, out: &mut Outcome) {
    if s.maker_wait.iter().any(|w| w.item == r.item && w.price == r.price && w.cut == cut) {
        return;
    }
    s.maker_wait.push(MakerWait { item: r.item.clone(), price: r.price, cut });
    out.notes.push(format!("zurückgehalten: Hersteller vom Client noch nicht geladen (\"Nameless\"): {} ({} z)", r.item, zeny(r.price)));
}

/// A piece of equipment in a store: a row of an item that can carry random options or
/// enchantments ([`is_equipment`]), or a forged or brewed one ([`crafted_rows`]). It goes out
/// only once its item window was read and matched to it, with what that window showed.
#[derive(Clone, Debug)]
struct Piece {
    id: u64,
    /// Its row as the store's last read showed it; a crafted piece's as the plain item.
    row: StoreRow,
    /// Its place among the store's rows of the same item and price, top to bottom.
    nth: usize,
    /// A forged or brewed piece: who made it, its star crumbs and element.
    crafted: Option<crate::market::Crafted>,
    /// A crafted piece whose row cut its maker's name ([`CutRow`]): its row's name is as shown,
    /// its item (`crafted`'s) is the one its item window names, which its icon must show.
    cut: Option<CutRow>,
    /// A crafted piece of an item that carries neither options nor enchantments (no gear, or
    /// `gear::bare`: an Embryo, a potion): its row tells all (the maker, the star crumbs, the
    /// element), it goes out without its item window.
    bare: bool,
    /// The options and the cards its item window showed, once matched.
    window: Option<(Vec<String>, Vec<String>)>,
    /// The enchantments of its slots, from their windows (exact names).
    enchants: Vec<String>,
    /// Whether its slots must be read before it goes out (the client's pictures of the
    /// enchantments are there, see [`enchant_pictures`]): an enchantment's picture in a slot
    /// tells that it has one, not which (pictures are shared), so each needs its name.
    slots_needed: bool,
    /// What its slots show, from an item window read that told every slot ([`read_slots`]).
    slots: Option<[Slot; SLOTS]>,
    /// The enchantment of each slot by its tooltip, and tooltips read before its slots were.
    named: [Option<&'static str>; SLOTS],
    hovered: Vec<(&'static str, i32, i32)>,
    /// The enchantment of each enchanted slot in order, once every one is named (by its tooltip,
    /// an enchantment's window, or a picture only one enchantment has); `None` before.
    slot_names: Option<Vec<String>>,
    /// The affixes it went out with last.
    sent: Option<Vec<String>>,
    /// When its item window was matched to it or it got an enchantment, last.
    news_at: f64,
    /// The store's title, merchant and place as the last read that showed its row had them; the
    /// merchant of the last such read that named one (a tooltip over the title bar takes none).
    shop: Option<String>,
    merchant: Option<String>,
    pos: Option<(u16, u16)>,
}

/// What an enchantment's window may belong to: a piece of the store, a window of something else
/// (an item window of no row, a picked row that is no piece of equipment), or a window that
/// changed since it was read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cand {
    Piece(u64),
    Other,
    Unknown,
}

/// An enchantment's window whose piece waits for the windows around it to be read again.
#[derive(Clone, Debug)]
struct Waiting {
    key: Rect,
    region: Vec<Rect>,
    region_fp: Option<u64>,
    enchant: &'static str,
    since: f64,
}

/// An enchantment's window waits this long at most for the windows around it to be read.
const ENCHANT_WAIT_SECS: f64 = 15.0;
/// A piece matched to its item window goes out once that window is closed (or shows another
/// piece): until then the windows of its enchantments may still be opened from its slots, and
/// the server keeps the affixes an offer came with first in its hour. While the window stays
/// open, it goes out this long after its last news (its window matched, an enchantment).
const HOLD_SECS: f64 = 60.0;
/// Pieces go out after their store's window is gone only when a frame showed the store this
/// recently, and in the first scan without it: a warp in between would put them on the next map.
const RELEASE_GAP_SECS: f64 = 8.0;
/// An item window read before the store's read that shows its pick goes with that pick when it
/// was read this recently (see `ShopWatch::read_panel`): the store's read came 3.7 s after the
/// +9 Nordium Plate's window on 16.10.2026 (0834460).
const LATE_MATCH_SECS: f64 = 6.0;
/// The store's session ends after this many scans in a row without its window.
const GONE_SCANS: u32 = 2;
/// The least a panel holding an item window measures: its description column is 273 px wide,
/// its title, description, "Type" and "Weight" lines stand over 150 px high.
const ITEM_WINDOW_MIN: (u32, u32) = (260, 150);

/// The same window as before: a cursor on its edge or a highlighted row moves the panel's edge
/// by a cell or two, which is no new window.
fn same_place(a: &Rect, b: &Rect) -> bool {
    let near = |p: u32, q: u32| p.abs_diff(q) <= 2 * CELL;
    near(a.x, b.x) && near(a.y, b.y) && near(a.x + a.w, b.x + b.w) && near(a.y + a.h, b.y + b.h)
}

/// A panel with changed pixels is read again after this long, unless it was a store (read at
/// once: the list scrolled, or another store opened in the same place).
const RECHECK_SECS: f64 = 12.0;

/// Whether a panel's area `a` holds most of the window part `r` (half of it or more).
fn covers(a: &Rect, r: &Rect) -> bool {
    let w = (a.x + a.w).min(r.x + r.w).saturating_sub(a.x.max(r.x)) as u64;
    let h = (a.y + a.h).min(r.y + r.h).saturating_sub(a.y.max(r.y)) as u64;
    w * h * 2 >= r.w as u64 * r.h as u64
}

/// The fingerprint of a part of the frame (`None` where it is no part of it).
fn region_fp(frame: &Rgba, r: &Rect) -> Option<u64> {
    (r.w > 0 && r.h > 0 && r.x + r.w <= frame.w && r.y + r.h <= frame.h).then(|| frame.crop(r.x as i32, r.y as i32, r.w, r.h).fingerprint())
}

/// The fingerprint of parts of the frame as one: `None` without parts, or where one is no part
/// of the frame.
fn parts_fp(frame: &Rgba, parts: &[Rect]) -> Option<u64> {
    if parts.is_empty() {
        return None;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for r in parts {
        h = (h ^ region_fp(frame, r)?).wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(h)
}

/// The box around parts of the frame.
fn parts_box(parts: &[Rect]) -> Option<Rect> {
    let x0 = parts.iter().map(|r| r.x).min()?;
    let y0 = parts.iter().map(|r| r.y).min()?;
    let x1 = parts.iter().map(|r| r.x + r.w).max()?;
    let y1 = parts.iter().map(|r| r.y + r.h).max()?;
    Some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// The part of a window read in `area` (of the frame) from `x0, y0` to `x1, y1` (in the read's
/// pixels), kept inside the area, in the frame.
fn frame_part(area: &Rect, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<Rect> {
    let (x0, y0) = (x0.max(0.0) as u32, y0.max(0.0) as u32);
    let (x1, y1) = ((x1.max(0.0) as u32).min(area.w), (y1.max(0.0) as u32).min(area.h));
    (x1 > x0 && y1 > y0).then(|| Rect { x: area.x + x0, y: area.y + y0, w: x1 - x0, h: y1 - y0 })
}

/// A store's rows in a read, each the box of its lines (the picked row's blue is behind them):
/// the window's own pixels, nothing of the world beside it.
fn rows_part(lines: &[TextLine], rows: &[&[usize]], area: &Rect) -> Vec<Rect> {
    rows.iter()
        .filter_map(|idx| {
            let ls: Vec<&TextLine> = idx.iter().filter_map(|&i| lines.get(i)).collect();
            let x0 = ls.iter().map(|l| l.x).fold(f32::MAX, f32::min);
            let y0 = ls.iter().map(|l| l.y).fold(f32::MAX, f32::min);
            let x1 = ls.iter().map(|l| l.x + l.w).fold(f32::MIN, f32::max);
            let y1 = ls.iter().map(|l| l.y + l.h).fold(f32::MIN, f32::max);
            (!ls.is_empty()).then(|| frame_part(area, x0 - 2.0, y0 - 2.0, x1 + 2.0, y1 + 2.0)).flatten()
        })
        .collect()
}

/// The lines of a window's column next to `t` (from `x0` to `x1`), above it (`up`) or below it,
/// as long as they follow each other (a description's lines stand 19 px apart, an empty line
/// between them 38 px): the window's text and nothing of the world above or below it.
fn column_end(lines: &[TextLine], t: &TextLine, x0: f32, x1: f32, up: bool) -> f32 {
    let mut col: Vec<&TextLine> = lines.iter().filter(|l| l.x >= x0 && l.x < x1 && if up { l.y < t.y } else { l.y > t.y }).collect();
    col.sort_by(|a, b| if up { b.y.total_cmp(&a.y) } else { a.y.total_cmp(&b.y) });
    let mut end = if up { t.y } else { t.y + t.h };
    for l in col {
        let gap = if up { end - (l.y + l.h) } else { l.y - end };
        if gap > 45.0 {
            break;
        }
        end = if up { end.min(l.y) } else { end.max(l.y + l.h) };
    }
    end
}

/// The description column of the item window whose line `t` stands in it (read in `area` of
/// the frame), in the frame: the first of its parts ([`item_part`]).
fn item_column(lines: &[TextLine], t: &TextLine, area: &Rect) -> Option<Rect> {
    let top = column_end(lines, t, t.x - 12.0, t.x + 182.0, true);
    let bottom = column_end(lines, t, t.x - 12.0, t.x + 182.0, false);
    frame_part(area, t.x - 8.0, top - 3.0, t.x + 178.0, bottom + 3.0)
}

/// An item window in a read (the rightmost, see [`parse_item_info`]): the column of its title
/// and description (the window is 273 px wide, its "Type" line 91 px from its left end), and
/// the boxes under it (options and slots: an enchantment's icon in a slot is all that tells two
/// pieces of the same item apart). Only the window's own pixels: the world shows between them.
fn item_part(crop: &Rgba, lines: &[TextLine], t: &TextLine, area: &Rect) -> Vec<Rect> {
    let mut parts: Vec<Rect> = item_column(lines, t, area).into_iter().collect();
    let mut boxes: Vec<Rect> = small_boxes(crop).into_iter().filter(|b| b.y as f32 > t.y && b.y as f32 <= t.y + 400.0 && (t.x - b.x as f32 - BOX_DX).abs() <= 10.0).collect();
    boxes.sort_by_key(|b| b.y);
    let mut last: Option<Rect> = None;
    for b in boxes {
        if last.is_none_or(|p| b.y <= p.y + p.h + 14 && b.y > p.y + p.h) {
            parts.extend(frame_part(area, b.x as f32, b.y as f32, (b.x + b.w) as f32, (b.y + b.h) as f32));
            last = Some(b);
        }
    }
    // The slots' box (an enchantment's picture over its border hides it from `small_boxes`) and
    // the strip of the window above it, where the tooltip of a slot appears.
    if let Some(bar) = slot_bar(crop, t) {
        let (x0, x1) = ((bar.0 + 1) as f32, bar.2 as f32);
        parts.extend(frame_part(area, x0, (bar.1 - 1) as f32, x1, (bar.1 + SLOT_BAR_H + 1) as f32));
        parts.extend(frame_part(area, x0, (bar.1 - 24) as f32, x1, (bar.1 - 9) as f32));
    }
    parts
}

// ---------------------------------------------------------------------------------------
// The slots of an item window

/// The box of an item window's slots: 23 rows from its top border to its bottom border (an
/// option box of one row has the same), under the window and its option boxes.
const SLOT_BAR_H: i32 = 22;
/// Its left border stands this far left of the window's description (the option boxes' too, see
/// [`BOX_DX`]): 350 for 441 in 2231323_panel.png, 46 for 137 in 2245106_panel.png.
const SLOT_BAR_DX: i32 = 91;
/// The four slots stand 25 px apart; a slot's picture (24 x 24, as in the item lists) starts one
/// column right of the box's left border and one row over its top border, at its slot.
const SLOT_STEP: i32 = 25;
const SLOTS: usize = 4;
/// The diamond of a slot without a card (open, or no slot at all), in the box's white. Other
/// clients draw it a step of colour off (197, 181, 189 in Jaypie's, whose slots were never found,
/// so none of his pieces went out: 17.10.2026), as they do the item pictures (see
/// [`same_colour`]).
const SLOT_DIAMOND: [u8; 3] = [198, 181, 189];

/// Whether a pixel shows a colour of the client's pictures (16-bit colour widened to 8 bits a
/// channel): exactly as this PC's client shows it, or a step off, as other clients show it
/// (Jaypie's 197 for 198 and 58 for 57, 17.10.2026), or up to three: a picture of a client with
/// the game's UI scaling on comes back from its stretch within a step or two (`uiscale`; a
/// store at 117 %: half the pixels a step off, 0.4 % two, 0.01 % three).
fn same_colour(p: &[u8], c: &[u8]) -> bool {
    (0..3).all(|i| p[i].abs_diff(c[i]) <= COLOUR_STEPS)
}

/// Steps of colour a pixel of the client's pictures may be off ([`same_colour`]).
const COLOUR_STEPS: u8 = 3;

/// Pure white or pure black of the client's pictures, as [`same_colour`] takes them.
fn pure(p: &[u8], white: bool) -> bool {
    p[..3].iter().all(|&v| if white { v >= 255 - COLOUR_STEPS } else { v <= COLOUR_STEPS })
}

/// What a slot of an item window shows ([`read_slots`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    /// A diamond: an open card slot, or none.
    Empty,
    /// An enchantment's picture: the index of the picture in [`enchant_pictures`]. Several
    /// enchantments share one ("Merchant's Essence Lv.1" and "Lv.2", "Blacksmith's Essence",
    /// "Alchemist Essence"): only 5 of the 42 pictures stand for one enchantment alone.
    Enchant(usize),
    /// Anything else: a card's picture (the window's title names the cards), the cursor.
    Other,
}

/// An enchantment's picture as the client draws it (`itemicons::drawn`, RGBA, transparent where
/// the bitmap has its magenta) and the enchantments that have it.
struct EnchantPicture {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    names: Vec<&'static str>,
}

impl EnchantPicture {
    /// The one enchantment the picture names by itself: the only one that has it, or the only one
    /// of them the game hands out today ([`in_game`]): the picture of Thief's, Rogue's and
    /// Assassin Essence Lv.1 and Lv.2 is Thief's Essence Lv.1 (2231323).
    fn only(&self) -> Option<&'static str> {
        if let [one] = self.names.as_slice() {
            return Some(one);
        }
        match self.names.iter().copied().filter(|n| in_game(n)).collect::<Vec<_>>().as_slice() {
            [one] => Some(one),
            _ => None,
        }
    }

    /// [`EnchantPicture::only`] in a slot of `item`: for an item whose enchantments the game
    /// gives from a list of its own ([`carried`]), the one of that list with the picture, else
    /// none (the slot's tooltip names it). The white cat's eye of a Subjugation Team's Ring is
    /// Crit Lv.1, though eight more enchantments have it.
    fn only_on(&self, item: &str) -> Option<&'static str> {
        let Some(list) = carried(item) else { return self.only() };
        match self.names.iter().copied().filter(|n| list.contains(n)).collect::<Vec<_>>().as_slice() {
            [one] => Some(one),
            _ => None,
        }
    }
}

/// The enchantments the game gives a Subjugation Team's Ring (with the ring of a pursuit mission;
/// no NPC enchants it, the client's enchant list does not name it): every one the trackers of all
/// installs read on a ring by its slot's tooltip up to 18.10.2026 (4,618 reads of ring windows,
/// the market's 32 rings). The client draws the stats with one picture (a red ball,
/// "용의보주_홍", also INT +2: one ring at 2,100,000 z, 18.10.2026 10:57) and MHP +100 and +200
/// with another (a red crystal): those still need the slot's tooltip. Crit Lv.1 (a white cat's
/// eye, ~5 rings), FLEE +3 (Ancilla, ~3), MDEF +2 (a green crystal, ~3) and DEF +15 (a black one,
/// ~3) are the only ones of the ring with their picture: the player on 18.10.2026, asked whether a
/// ring can carry DEF +20, MDEF +4, FLEE +1 or Critical Lv.2 (the same pictures): "Nein, keine
/// davon".
const SUBJUGATION_RING: [&str; 13] = ["STR +1", "AGI +1", "VIT +1", "INT +1", "DEX +1", "LUK +1", "INT +2", "MHP +100", "MHP +200", "Crit Lv.1", "FLEE +3", "MDEF +2", "DEF +15"];

/// The enchantments `item` takes in the game, for an item that takes only some ("+9 Subjugation
/// Team's Ring": [`SUBJUGATION_RING`]); `None` for any other.
fn carried(item: &str) -> Option<&'static [&'static str]> {
    (split_refine(item).1 == "Subjugation Team's Ring").then_some(&SUBJUGATION_RING[..])
}

/// The first classes, the only ones whose essences the game hands out (see [`in_game`]).
const FIRST_CLASSES: [&str; 6] = ["Swordsman's", "Merchant's", "Thief's", "Acolyte's", "Archer's", "Mage's"];

/// Whether the game hands out an enchantment today: the client knows more than the game gives.
/// Of the class essences only the first classes' Lv.1 (the player on 16.10.2026: "Stand heute
/// gibt es nur Lv.1 der 1st-class-Essences"; every essence of the market captures is one,
/// Swordsman's and Merchant's Essence Lv.1), so a picture the first class shares with the second
/// classes' and the Lv.2 names the first class's Lv.1. Every other enchantment counts as handed
/// out; a tooltip or an enchantment's window names any of them.
fn in_game(enchant: &str) -> bool {
    !enchant.contains("Essence") || FIRST_CLASSES.iter().any(|c| enchant.strip_prefix(c) == Some(" Essence Lv.1"))
}

/// The enchantments of the game (`assets/roz_enchants.txt`).
fn enchant_names() -> impl Iterator<Item = &'static str> {
    ENCHANTS.lines().map(str::trim).filter(|l| !l.starts_with('#') && !l.is_empty())
}

/// The pictures of the enchantments, read once from the client's `data.grf` (`itemicons`).
/// `None` without the client on this PC (asked again next time).
fn enchant_pictures() -> Option<std::sync::Arc<Vec<EnchantPicture>>> {
    static PICTURES: std::sync::Mutex<Option<std::sync::Arc<Vec<EnchantPicture>>>> = std::sync::Mutex::new(None);
    let mut cached = PICTURES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = cached.as_ref() {
        return Some(p.clone());
    }
    let mut pictures: Vec<EnchantPicture> = Vec::new();
    for name in enchant_names() {
        let Some(icon) = crate::itemicons::get_now(name) else { continue };
        let rgba: Vec<u8> = icon.rgba.chunks(4).flat_map(|p| [crate::itemicons::drawn(p[0]), crate::itemicons::drawn(p[1]), crate::itemicons::drawn(p[2]), p[3]]).collect();
        match pictures.iter_mut().find(|p| p.w == icon.w && p.h == icon.h && p.rgba == rgba) {
            Some(p) => p.names.push(name),
            None => pictures.push(EnchantPicture { w: icon.w, h: icon.h, rgba, names: vec![name] }),
        }
    }
    if pictures.is_empty() {
        return None;
    }
    let pictures = std::sync::Arc::new(pictures);
    *cached = Some(pictures.clone());
    Some(pictures)
}

/// Whether `pic` stands at (x, y) of `img`: the pixels it draws so ([`same_colour`]), all but one
/// in [`PICTURE_OFF_IN`] at most. A client with the game's UI scaling on gives its pictures back
/// from the stretch with pixels further off (Mafioso's Crit Lv.1 at 117 %, 18.10.2026 10:51: 4
/// of its 370 pixels; at 14:24 DEF +15 10 to 12 of 315, MDEF +2 15, MATK +1% 9, and their slots
/// went as unknown: the window taken for the one before, its ring for that row's). Of 281 slots
/// that day the right picture was 9 % off at most, every other one 84 % at least; no two of the
/// client's 43 pictures without a name in common are less than 35 % apart.
fn picture_at(img: &Rgba, pic: &EnchantPicture, x: i32, y: i32) -> bool {
    if x < 0 || y < 0 || x + pic.w as i32 > img.w as i32 || y + pic.h as i32 > img.h as i32 {
        return false;
    }
    let total = pic.rgba.chunks(4).filter(|p| p[3] != 0).count();
    let (mut drawn, mut off) = (0, 0);
    for py in 0..pic.h {
        for px in 0..pic.w {
            let o = ((py * pic.w + px) * 4) as usize;
            if pic.rgba[o + 3] == 0 {
                continue;
            }
            let p = img.px(x as u32 + px, y as u32 + py);
            if !same_colour(&p, &pic.rgba[o..o + 3]) {
                off += 1;
                if off * PICTURE_OFF_IN > total {
                    return false;
                }
            }
            drawn += 1;
        }
    }
    drawn > 0
}

/// Whether two reads of an item window's slots show another piece: a slot empty in one and an
/// enchantment's picture in the other, or two pictures no enchantment shares. A slot named by
/// its tooltip holds the first picture of that enchantment ([`read_slots`]): the same window
/// read with and without the tooltip shares that enchantment. Mafioso's double click on "Sub
/// Rings & Nor..." (18.10.2026 10:51:19) put its ring's window (MDEF +2) in the place of the
/// open one (INT +1); every read between showed the cursor over the slots or the tooltip, and
/// the ring went nowhere.
fn slots_conflict(a: &[Slot; SLOTS], b: &[Slot; SLOTS]) -> bool {
    let names = |i: usize| enchant_pictures().and_then(|p| p.get(i).map(|p| p.names.clone())).unwrap_or_default();
    a.iter().zip(b).any(|pair| match pair {
        (Slot::Empty, Slot::Enchant(_)) | (Slot::Enchant(_), Slot::Empty) => true,
        (Slot::Enchant(i), Slot::Enchant(j)) => i != j && !names(*i).iter().any(|n| names(*j).contains(n)),
        _ => false,
    })
}

/// How wide the cursor covers a border of the slots' box at most (see [`slot_bar`]).
const CURSOR_W: usize = 16;

/// Of so many pixels of an enchantment's picture one may be off (see [`picture_at`]).
const PICTURE_OFF_IN: usize = 10;

/// Of so many pixels of a slot's diamond one may be off (see [`bar_slots`]).
const STRAY_IN: usize = 50;

/// Whether a pixel of the read is the light grey frame of the item window's boxes.
fn box_grey(crop: &Rgba, x: i32, y: i32) -> bool {
    if x < 0 || y < 0 || x >= crop.w as i32 || y >= crop.h as i32 {
        return false;
    }
    let p = crop.px(x as u32, y as u32);
    (0..3).map(|i| (p[i] as i32 - BOX_BORDER[i] as i32).abs()).sum::<i32>() <= 30
}

/// The box of the slots of the item window whose description column `t` stands in (its "Type"
/// line or the last line of a scrolled description, see [`ItemInfo::anchor`]): of the boxes
/// [`SLOT_BAR_H`] high under it whose left border stands [`SLOT_BAR_DX`] left of the column, told
/// by their borders right of the slots (an enchantment's picture stands over the border at its
/// slot), the first that shows a slot's diamond, else the first that shows an enchantment's
/// picture ([`bar_slots`]): an option box of one row has the same frame, but text in it. Its
/// left border's x, top border's y and right border's x, in the read.
fn slot_bar(crop: &Rgba, t: &TextLine) -> Option<(i32, i32, i32)> {
    let grey = |x: i32, y: i32| box_grey(crop, x, y);
    let near = t.x.round() as i32 - SLOT_BAR_DX;
    let is_box = |xl: i32, y: i32| box_borders(crop, xl, y);
    let mut boxes: Vec<(i32, i32)> = Vec::new();
    let mut y = t.y.round() as i32;
    let end = ((t.y + 420.0) as i32).min(crop.h as i32 - SLOT_BAR_H - 1);
    while y < end {
        if (near - 4..=near + 4).any(|xl| is_box(xl, y)) {
            // Its left border, where the box's rows meet the frame.
            if let Some(left) = (near - 8..near + 8).find(|&x| (4..SLOT_BAR_H - 4).all(|r| grey(x, y + r))) {
                boxes.push((left, y));
            }
            y += SLOT_BAR_H;
        }
        y += 1;
    }
    let found = boxes
        .iter()
        .find(|(xl, yt)| bar_slots(crop, *xl, *yt, None).contains(&Slot::Empty))
        .or_else(|| {
            let pictures = enchant_pictures()?;
            boxes.iter().find(|(xl, yt)| bar_slots(crop, *xl, *yt, Some(&pictures)).iter().any(|s| matches!(s, Slot::Enchant(_))))
        })?;
    let (xl, yt) = *found;
    let mut xr = xl + 200;
    while grey(xr + 1, yt) {
        xr += 1;
    }
    Some((xl, yt, xr))
}

/// Whether a box [`SLOT_BAR_H`] high with its left border at `xl` and its top border at `y` shows
/// its top and bottom borders right of the slots, but where the cursor lies over them: on the
/// last slot, for its tooltip, it covers the bottom border (Mafioso's ring of "Stuff" for
/// 450.000 z, 18.10.2026 14:24:34, the tooltip "DEF +15" over its slot, and the slots went as
/// not found).
fn box_borders(crop: &Rgba, xl: i32, y: i32) -> bool {
    (xl + 110..xl + 200).filter(|&x| !(box_grey(crop, x, y) && box_grey(crop, x, y + SLOT_BAR_H))).count() <= CURSOR_W
}

/// The four slots of the slots' box with its left border at `xl` and its top border at `yt`: a
/// diamond is [`Slot::Empty`], an enchantment's picture (looked for only with `pictures`) its
/// [`Slot::Enchant`], anything else [`Slot::Other`].
fn bar_slots(crop: &Rgba, xl: i32, yt: i32, pictures: Option<&[EnchantPicture]>) -> [Slot; SLOTS] {
    let diamond = |k: i32| {
        let (mut ink, mut other, mut all) = (0, 0, 0);
        for y in yt + 3..yt + SLOT_BAR_H - 3 {
            for x in xl + 3 + SLOT_STEP * k..xl + 23 + SLOT_STEP * k {
                if x < 0 || y < 0 || x >= crop.w as i32 || y >= crop.h as i32 {
                    other += 1;
                    continue;
                }
                all += 1;
                match crop.px(x as u32, y as u32) {
                    p if pure(&p, true) => {}
                    p if same_colour(&p, &SLOT_DIAMOND) => ink += 1,
                    _ => other += 1,
                }
            }
        }
        // A stray pixel or two of a picture back from the game's UI scaling (see `picture_at`):
        // the open card slot's outline of Mafioso's rings at 117 %, one pixel of its cell.
        other * STRAY_IN <= all && ink >= 10
    };
    let mut slots = [Slot::Other; SLOTS];
    for (k, slot) in slots.iter_mut().enumerate() {
        let (x, y) = (xl + 1 + SLOT_STEP * k as i32, yt - 1);
        if diamond(k as i32) {
            *slot = Slot::Empty;
        } else if let Some(i) = pictures.and_then(|ps| ps.iter().position(|p| (-1..=1).any(|dy| (-1..=1).any(|dx| picture_at(crop, p, x + dx, y + dy))))) {
            *slot = Slot::Enchant(i);
        }
    }
    slots
}

/// What the slots of an item window show in one read ([`read_slots`]).
#[derive(Clone, Debug, PartialEq)]
struct SlotRead {
    /// The four slots, when the read tells every one: as many show something else than an
    /// enchantment's picture or a diamond as the window's title names cards. `None` when the
    /// cursor or another window covers one.
    slots: Option<[Slot; SLOTS]>,
    /// The enchantment a tooltip over the slots names, and its left end (the slot's picture).
    tooltip: Option<(&'static str, i32)>,
    /// The left end of the first slot's picture.
    first_x: i32,
    /// The slots' box: its left border's x, top border's y and right border's x ([`slot_bar`]).
    bar: (i32, i32, i32),
}

/// The slots of the item window whose description column `t` stands in, with `cards` cards in
/// its title: each slot's picture where it is an enchantment's (pixel for pixel, as the client
/// draws its item pictures, see `itemicons::drawn`), a diamond where it holds none, and the name
/// in the tooltip of a slot the cursor is on ([`crate::uifont::shadowed_text`]). `None` without
/// the slots' box or the client's pictures.
fn read_slots(crop: &Rgba, t: &TextLine, cards: usize) -> Option<SlotRead> {
    let pictures = enchant_pictures()?;
    let (xl, yt, xr) = slot_bar(crop, t)?;
    let mut slots = bar_slots(crop, xl, yt, Some(&pictures));
    let tooltip = slot_tooltip(crop, xl, yt, xr).and_then(|b| {
        let names: Vec<&'static str> = enchant_names().collect();
        crate::uifont::shadowed_text(crop, b, &names).map(|n| (n, b.0))
    });
    // The cursor on a slot covers its picture, and its tooltip names the enchantment in it: that
    // slot (the one of the slots showing something else nearest the tooltip, which starts at the
    // slot's picture) holds the enchantment's picture (Poring Village Leek, "SP +25", 16.10.2026
    // 0836193). Only where that one slot is all the read cannot tell.
    if let Some((name, x)) = tooltip {
        let others: Vec<usize> = (0..SLOTS).filter(|&k| slots[k] == Slot::Other).collect();
        let near = others.iter().copied().min_by_key(|&k| (xl + 1 + SLOT_STEP * k as i32 - x).abs()).filter(|&k| (xl + 1 + SLOT_STEP * k as i32 - x).abs() <= SLOT_STEP);
        if let (Some(k), Some(g)) = (near.filter(|_| others.len() == cards + 1), pictures.iter().position(|p| p.names.contains(&name))) {
            slots[k] = Slot::Enchant(g);
        }
    }
    let told = slots.iter().filter(|s| **s == Slot::Other).count() == cards;
    Some(SlotRead { slots: told.then_some(slots), tooltip, first_x: xl + 1, bar: (xl, yt, xr) })
}

/// The box of a slot's tooltip: over the slots' box, a grey of equal channels (119 on the
/// window's white, 90 over its border in 2245159_panel.png) at least 16 px wide. Its ends
/// included.
fn slot_tooltip(crop: &Rgba, xl: i32, yt: i32, xr: i32) -> Option<(i32, i32, i32, i32)> {
    let grey = |x: i32, y: i32| {
        if x < 0 || y < 0 || x >= crop.w as i32 || y >= crop.h as i32 {
            return false;
        }
        let p = crop.px(x as u32, y as u32);
        p[0] == p[1] && p[1] == p[2] && (80..=140).contains(&p[0])
    };
    for y in (yt - 30).max(0)..yt {
        let mut x = (xl - 40).max(0);
        while x < (xr + 40).min(crop.w as i32) {
            if !grey(x, y) {
                x += 1;
                continue;
            }
            let s = x;
            while grey(x, y) {
                x += 1;
            }
            if x - s >= 16 {
                let (x0, x1) = (s, x - 1);
                let mut y1 = y;
                while grey(x0, y1 + 1) && grey(x1, y1 + 1) {
                    y1 += 1;
                }
                if y1 - y >= 12 {
                    return Some((x0, y, x1, y1));
                }
            }
        }
    }
    None
}

/// An enchantment's window in a read (see [`parse_enchant_window`]): its name and description.
fn enchant_part(lines: &[TextLine], e: &str, area: &Rect) -> Option<Rect> {
    let t = lines.iter().find(|t| enchant(&t.text) == Some(e))?;
    let bottom = column_end(lines, t, t.x + 2.0, t.x + 7.0, false);
    frame_part(area, t.x - 4.0, t.y - 3.0, t.x + 178.0, bottom + 3.0)
}

/// An item's row of a store is a piece that can carry random options or enchantments: as the
/// client's description says (`equipment`; `None`: `itemdesc::equipment`), and for an item it
/// does not describe, a piece with a refine, with cards or with its slots shown.
fn is_equipment(equipment: Option<fn(&str) -> Option<bool>>, slotted: &[String], r: &StoreRow) -> bool {
    // Gear by the game's list (`gear::is_gear`, what the server takes as gear): the client's
    // descriptions do not know "Costume 3D Glasses" as the store names "[Costume] 3D Glasses",
    // so its row went out without its window and the server refused it (16.10.2026).
    if crate::gear::is_gear(&r.item) {
        return true;
    }
    let known = match equipment {
        Some(f) => f(&r.item),
        None => crate::itemdesc::equipment(&r.item),
    };
    known.unwrap_or_else(|| split_refine(&r.item).0.is_some() || !r.cards.is_empty() || slotted.contains(&r.item))
}

/// [`is_equipment`], but `None` while the client's descriptions are still being read (`ready`
/// false) for a row that a refine, cards or slots do not tell: right after the start a bare
/// "Nordfeld Soldier's Armor" is no other item's row.
fn equipment_now(equipment: Option<fn(&str) -> Option<bool>>, ready: bool, slotted: &[String], r: &StoreRow) -> Option<bool> {
    let shown = split_refine(&r.item).0.is_some() || !r.cards.is_empty() || slotted.contains(&r.item);
    if !ready && !shown && equipment.map_or_else(|| crate::itemdesc::equipment(&r.item), |f| f(&r.item)).is_none() {
        return None;
    }
    Some(is_equipment(equipment, slotted, r))
}

/// The slots of a row as the store shows them ("Blade [3]").
fn shows_slots(lines: &[TextLine], r: &StoreRow) -> bool {
    static SLOTS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let slots = SLOTS.get_or_init(|| regex::Regex::new(r"\[\s*[0-9]\s*\]").unwrap());
    r.lines.iter().filter_map(|&i| lines.get(i)).any(|l| slots.is_match(&l.text))
}

/// Rows of a store's read with a price that are no row of [`parse_store`] and no forged or
/// brewed piece ([`crafted_rows`]): an item the reading does not know, as a forged piece whose
/// name the window cut ("Very Very Very Str" over "ongMinokkosT…", BaZZaRs' two weapons on
/// 15.10.2026, whose plain item no read tells), or one misread. Their name as read (the next
/// line's beside it where the window wrapped it) and their price. The cart beside another
/// player's store ("25,000 Zeny", "Total : 0 Zeny") has none.
pub fn unread_rows(lines: &[TextLine], scan: &StoreScan, crafted: &[(StoreRow, crate::market::Crafted)]) -> Vec<(String, u64)> {
    let taken: Vec<usize> = scan.rows.iter().chain(crafted.iter().map(|c| &c.0)).flat_map(|r| r.lines.iter().copied()).collect();
    let rows = visual_rows(lines);
    let is_price = |n: &Num| (n.unit || n.price_label || (n.grouped && n.value >= 1000)) && !n.amount && !n.amount_label;
    let text_of = |row: &[usize]| mend_digits(&row.iter().map(|&i| lines[i].text.trim()).collect::<Vec<_>>().join("  "));
    let mut out = Vec::new();
    for (ri, row) in rows.iter().enumerate() {
        if row.iter().any(|i| taken.contains(i)) {
            continue;
        }
        let text = text_of(row);
        if fold(&text).contains("zeny") {
            continue;
        }
        let nums = numbers(&text);
        let Some(price) = nums.iter().find(|n| is_price(n)).map(|n| n.value).filter(|v| (1..=MAX_PRICE).contains(v)) else { continue };
        let first = text.find(char::is_alphabetic).unwrap_or(text.len());
        let lead = nums.iter().take_while(|n| n.end <= first && !is_price(n) && !n.price_label && !n.amount_label).count();
        let start = if lead > 0 { nums[lead - 1].end } else { 0 };
        let end = nums[lead..].iter().map(|n| n.start).min().unwrap_or(text.len());
        let name = clean_name(&text[start.min(end)..end]);
        // The cart's sum ("Total : 1,249,950 Zeny" with the Zeny read as a z, Prisca_V2
        // 16.10.2026) is no row either.
        if name.chars().filter(|c| c.is_alphabetic()).count() < 3 || matches!(fold(&name).as_str(), "total" | "toplam" | "jumlah") {
            continue;
        }
        // The rest of a wrapped name: the next row, close under it and as far left, with no
        // price of its own.
        let left = row.iter().map(|&i| lines[i].x).fold(f32::MAX, f32::min);
        let top = row.iter().map(|&i| lines[i].y).fold(f32::MAX, f32::min);
        let h = row.iter().map(|&i| lines[i].h).fold(0.0, f32::max);
        let rest = rows.get(ri + 1).filter(|next| {
            let nx = next.iter().map(|&i| lines[i].x).fold(f32::MAX, f32::min);
            let ny = next.iter().map(|&i| lines[i].y).fold(f32::MAX, f32::min);
            !next.iter().any(|i| taken.contains(i)) && ny > top && ny - top <= 1.8 * h && (nx - left).abs() <= 24.0 && !numbers(&text_of(next)).iter().any(&is_price)
        });
        let name = match rest {
            Some(next) => format!("{name}{}", clean_name(text_of(next).trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, ')' | ' ' | '|')))),
            None => name,
        };
        out.push((name, price));
    }
    out
}

/// Rows of forged or brewed pieces in a store's read ([`crate::market::crafted_piece`]): the
/// maker's name glued to the item's ("BanditosGladius"), no item of the game, which
/// [`parse_store`] leaves out. The window wraps a long name onto a second line ("Very Very Very
/// Str" over "ongBanditosFinger", as in 4257_panel.png), joined without a space. Each as the plain piece's row
/// ("Finger", the refine in front) with what was crafted; never beside a Shop Search, whose
/// rows are other stores' offers.
pub fn crafted_rows(lines: &[TextLine], scan: &StoreScan, db: &mut Prices) -> Vec<(StoreRow, crate::market::Crafted)> {
    if search_area(lines).is_some() || lines.iter().any(|l| search_word(&l.text)) {
        return Vec::new();
    }
    let taken: Vec<usize> = scan.rows.iter().flat_map(|r| r.lines.iter().copied()).collect();
    let rows = visual_rows(lines);
    let is_price = |n: &Num| (n.unit || n.price_label || (n.grouped && n.value >= 1000)) && !n.amount && !n.amount_label;
    let text_of = |row: &[usize]| mend_digits(&row.iter().map(|&i| lines[i].text.trim()).collect::<Vec<_>>().join("  "));
    let mut out = Vec::new();
    let mut used: Vec<usize> = Vec::new();
    for (ri, row) in rows.iter().enumerate() {
        if row.iter().any(|i| taken.contains(i) || used.contains(i)) {
            continue;
        }
        let text = text_of(row);
        let nums = numbers(&text);
        let Some(price) = nums.iter().find(|n| is_price(n)).map(|n| n.value).filter(|v| (1..=MAX_PRICE).contains(v)) else { continue };
        // The name as `parse_store` takes it: an icon's count in front is none of it.
        let first = text.find(char::is_alphabetic).unwrap_or(text.len());
        let lead = nums.iter().take_while(|n| n.end <= first && !is_price(n) && !n.price_label && !n.amount_label).count();
        let start = if lead > 0 { nums[lead - 1].end } else { 0 };
        let end = nums[lead..].iter().map(|n| n.start).min().unwrap_or(text.len());
        let name = clean_name(&text[start..end]);
        if name.chars().filter(|c| c.is_alphabetic()).count() < 3 {
            continue;
        }
        // The rest of a wrapped name: the next row, close under it and as far left (an icon's
        // count in front aside), with no price of its own.
        let left = row.iter().map(|&i| lines[i].x).fold(f32::MAX, f32::min);
        let top = row.iter().map(|&i| lines[i].y).fold(f32::MAX, f32::min);
        let h = row.iter().map(|&i| lines[i].h).fold(0.0, f32::max);
        let rest = rows.get(ri + 1).filter(|next| {
            let nx = next.iter().map(|&i| lines[i].x).fold(f32::MAX, f32::min);
            let ny = next.iter().map(|&i| lines[i].y).fold(f32::MAX, f32::min);
            !next.iter().any(|i| taken.contains(i)) && ny > top && ny - top <= 1.8 * h && (nx - left).abs() <= 24.0 && !numbers(&text_of(next)).iter().any(&is_price)
        });
        let joined = rest.map(|next| {
            let t = text_of(next);
            format!("{}{}", name, clean_name(t.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, ')' | ' ' | '|'))))
        });
        let found = joined.as_deref().and_then(|j| crate::market::crafted_piece(j, db)).map(|c| (c, true)).or_else(|| crate::market::crafted_piece(&name, db).map(|c| (c, false)));
        let Some((c, two)) = found else { continue };
        let mut row_lines = row.clone();
        if two {
            row_lines.extend(rows[ri + 1].iter().copied());
        }
        used.extend(row_lines.iter().copied());
        out.push((StoreRow { item: c.item.clone(), price, amount: None, lines: row_lines, affixes: Vec::new(), enchants: None, slots: None, cards: Vec::new() }, c));
    }
    out
}

/// Whether a crafted row's maker (`c`, of row `r` in `lines`) is the one the pixels of the row's
/// name show ([`pixel_name_lines`], [`pixel_name`]): the name read letter for letter, the OCR's read
/// of it only where the pixels gave none (the cursor over it: "+8 Sellings MansGl" over "adius"
/// for "Selling`Man", 17.10.2026), and never the client's stand-in for a name it has not loaded
/// ([`crate::market::nameless_maker`]).
fn pixel_sure(crop: &Rgba, prices: &[PriceCell], lines: &[TextLine], r: &StoreRow, c: &crate::market::Crafted, db: &mut Prices) -> bool {
    if crate::market::nameless_maker(&c.maker) {
        return false;
    }
    let cy = |l: &TextLine| l.y + l.h / 2.0;
    let near = |p: &PriceCell| r.lines.iter().any(|&i| lines.get(i).is_some_and(|l| (cy(l) - (p.rect.y as f32 + 5.5)).abs() <= 14.0));
    prices.iter().filter(|p| p.value == r.price && near(p)).any(|p| {
        pixel_name_lines(crop, p)
            .and_then(|n| pixel_name(&n, db, &|choices: &[&str]| row_icon_item(crop, p, choices)))
            .and_then(|t| crate::market::crafted_piece(&t, db))
            .is_some_and(|k| k.maker == c.maker && k.item == c.item)
    })
}

/// What a piece goes out as: its row with what was crafted ("Hergestellt von <Maker>", the star
/// crumbs, the element), the options of its item window and its enchantments, and the cards of
/// the window's title where the row had none.
fn piece_row(p: &Piece) -> StoreRow {
    let mut row = p.row.clone();
    let mut affixes: Vec<String> = Vec::new();
    if let Some(c) = &p.crafted {
        // The row cut the maker's name: the item is the one its window named.
        if p.cut.is_some() && !c.item.is_empty() {
            row.item = c.item.clone();
        }
        affixes.push(format!("{}{}", crate::market::MADE_BY, c.maker));
        affixes.extend(c.stars.iter().chain(c.element.iter()).cloned());
    }
    if let Some((options, cards)) = &p.window {
        affixes.extend(options.iter().cloned());
        if row.cards.is_empty() {
            row.cards = cards.clone();
        }
    }
    let before = affixes.len();
    match &p.slot_names {
        // Each slot's enchantment, the same one in two slots twice.
        Some(names) => affixes.extend(names.iter().cloned()),
        None => {
            for e in &p.enchants {
                if !affixes.contains(e) {
                    affixes.push(e.clone());
                }
            }
        }
    }
    // The slots' enchantments apart from the options: a name tells neither ("DEF +17" is an
    // option in the middle box of a Nordfeld Soldier's Armor's window).
    row.enchants = Some(affixes[before..].to_vec());
    row.affixes = affixes;
    // Each slot as read, in its place (the Subjugation Team's Ring's "INT +1" in the fourth).
    row.slots = match (&p.slots, &p.slot_names) {
        (Some(slots), Some(names)) => {
            let mut named = names.iter();
            slots
                .iter()
                .map(|s| match s {
                    Slot::Empty => Some(crate::market::SLOT_EMPTY.to_string()),
                    Slot::Other => Some(crate::market::SLOT_OTHER.to_string()),
                    Slot::Enchant(_) => named.next().cloned(),
                })
                .collect()
        }
        _ => None,
    };
    row
}

/// Whether a piece is told completely and may go out: its item window read (its options), and
/// where its slots must be read ([`Piece::slots_needed`]), every enchanted slot named.
fn complete(p: &Piece) -> bool {
    missing(p).is_none()
}

/// What a piece lacks to go out (see [`complete`]), for the notes and the market page. A crafted
/// piece goes out with its maker read for sure only ([`crate::market::Crafted::sure`]): the
/// market keeps it under its full name, the maker's in it.
fn missing(p: &Piece) -> Option<&'static str> {
    if p.crafted.as_ref().is_some_and(|c| !c.sure) {
        Some(if p.crafted.as_ref().is_some_and(|c| crate::market::nameless_maker(&c.maker)) { "Hersteller noch nicht geladen" } else { "Hersteller nicht sicher gelesen" })
    } else if p.bare {
        None
    } else if p.window.is_none() {
        Some("Item-Fenster fehlte")
    } else if !p.slots_needed {
        None
    } else if p.slots.is_none() {
        Some("Slots nicht gelesen")
    } else if p.slot_names.is_none() {
        Some("Enchant nicht gelesen")
    } else {
        None
    }
}

/// Names a piece's enchanted slots from what is known (see [`Piece::slot_names`]): the tooltip
/// of each slot first (tooltips read before the slots go to the nearest slot whose picture is the
/// enchantment's), then the enchantments' windows, each for one slot showing its picture, then a
/// picture that names one enchantment by itself on that item ([`EnchantPicture::only_on`]). An enchantment's
/// window no slot shows the picture of belongs to another piece and names none.
fn name_slots(p: &mut Piece) {
    p.slot_names = None;
    let (Some(slots), Some(pictures)) = (p.slots, enchant_pictures()) else { return };
    for (name, x, first_x) in std::mem::take(&mut p.hovered) {
        if let Some(k) = tooltip_slot(&slots, &p.named, &pictures, name, x, first_x) {
            p.named[k] = Some(name);
        }
    }
    let mut pool: Vec<&str> = p.enchants.iter().map(String::as_str).collect();
    let mut names = Vec::new();
    for (k, s) in slots.iter().enumerate() {
        let Slot::Enchant(g) = *s else { continue };
        let Some(pic) = pictures.get(g) else { return };
        let name = match p.named[k] {
            Some(n) => n,
            None => match pool.iter().position(|e| pic.names.contains(e)) {
                Some(i) => pool.remove(i),
                None => match pic.only_on(&p.row.item) {
                    Some(n) => n,
                    None => return,
                },
            },
        };
        names.push(name.to_string());
    }
    p.slot_names = Some(names);
}

/// Whether an enchantment's window may be a piece's: a piece whose slots were read takes only an
/// enchantment whose picture one of them shows (of two rings with item windows open, the one with
/// that picture, 2244557).
fn takes_enchant(p: &Piece, e: &str) -> bool {
    match (p.slots_needed, p.slots, enchant_pictures()) {
        (true, Some(slots), Some(pics)) => slots.iter().any(|s| matches!(s, Slot::Enchant(g) if pics.get(*g).is_some_and(|x| x.names.contains(&e)))),
        _ => true,
    }
}

/// The slot a tooltip naming `name` with its left end at `x` stands over, in a read whose first
/// slot's picture starts at `first_x`: of the slots showing the enchantment's picture and not
/// named otherwise, the nearest.
fn tooltip_slot(slots: &[Slot; SLOTS], named: &[Option<&'static str>; SLOTS], pictures: &[EnchantPicture], name: &str, x: i32, first_x: i32) -> Option<usize> {
    (0..SLOTS)
        .filter(|&k| matches!(slots[k], Slot::Enchant(g) if pictures.get(g).is_some_and(|p| p.names.contains(&name))))
        .filter(|&k| named[k].is_none_or(|n| n == name))
        .min_by_key(|&k| (first_x + SLOT_STEP * k as i32 - x).abs())
}

/// What an item window read shows of the slots of the piece it was matched to: the slots, when
/// the read tells every one and the piece had none yet (another picture than before is another
/// piece's window: kept as it was), and the tooltip's enchantment. Returns what happened, for the
/// notes.
fn slots_to_piece(s: &mut Session, id: u64, read: &SlotRead, now: f64) -> String {
    match s.pieces.iter_mut().find(|p| p.id == id) {
        Some(p) => slot_news(p, read, now),
        None => String::new(),
    }
}

/// [`slots_to_piece`] for the piece itself (a store's, or the Shop Search's, see
/// [`SearchPiece`]).
fn slot_news(p: &mut Piece, read: &SlotRead, now: f64) -> String {
    if !p.slots_needed {
        return String::new();
    }
    let was = p.slot_names.clone();
    let mut note = String::new();
    match (p.slots, read.slots) {
        (None, Some(new)) => {
            p.slots = Some(new);
            p.news_at = now;
        }
        (Some(old), Some(new)) if old != new => note.push_str(", Slots anders als zuvor, nicht übernommen"),
        _ => {}
    }
    if let Some((name, x)) = read.tooltip {
        let pictures = enchant_pictures();
        match (p.slots, pictures.as_deref()) {
            (Some(slots), Some(pics)) => match tooltip_slot(&slots, &p.named, pics, name, x, read.first_x) {
                Some(k) if p.named[k].is_none() => {
                    p.named[k] = Some(name);
                    p.news_at = now;
                    note.push_str(&format!(", Slot {}: {name}", k + 1));
                }
                Some(_) => {}
                None => note.push_str(&format!(", Tooltip {name} passt zu keinem Slot")),
            },
            _ => {
                if !p.hovered.iter().any(|h| h.0 == name) {
                    p.hovered.push((name, x, read.first_x));
                }
            }
        }
    }
    name_slots(p);
    if p.slot_names != was && p.slot_names.is_some() {
        p.news_at = now;
    }
    match (missing(p), &p.slot_names) {
        (None, Some(names)) if names.is_empty() => note.push_str(", Slots ohne Enchant"),
        (None, Some(names)) => note.push_str(&format!(", Enchants: {}", names.join(", "))),
        (Some(m), _) => note.push_str(&format!(", fehlt: {m}{}", if m == "Enchant nicht gelesen" { " (mit der Maus über den Slot fahren)" } else { "" })),
        _ => {}
    }
    note
}

/// A piece whose item window was matched goes out (with the title and merchant of its store's
/// reads), and again whenever what it shows grew (an enchantment more after it went out: the
/// server takes that only in a later hour). The caller decides when ([`ShopWatch::settle_out`]).
/// A piece no read of its row named the merchant with waits: the server keeps no price without
/// one. Returns whether it went out.
fn hand_piece(s: &mut Session, id: u64, out: &mut Outcome) -> bool {
    // A piece of the player's own store goes nowhere (see `end_session`).
    let Some(p) = s.pieces.iter_mut().find(|p| p.id == id).filter(|p| complete(p) && !s.own && (p.merchant.is_some() || s.search_shop.is_some())) else { return false };
    let mut row = piece_row(p);
    if p.sent.as_ref() == Some(&row.affixes) {
        return false;
    }
    let again = p.sent.is_some();
    p.sent = Some(row.affixes.clone());
    // Pieces alike in all the market keeps of them (five +7 Nordfeld Platinum Helms without
    // options): one offer, with the number of them sent so far.
    let alike = s.pieces.iter().filter(|q| q.sent.as_ref() == Some(&row.affixes) && q.row.item == row.item && q.row.price == row.price && q.row.cards == row.cards).count();
    if alike > 1 {
        row.amount = Some(alike as u32);
    }
    let Some(p) = s.pieces.iter().find(|p| p.id == id) else { return false };
    out.notes.push(format!(
        "{}: {} ({} z{}), Affixe: {}",
        if again { "erneut gesendet" } else { "freigegeben" },
        row.item,
        zeny(row.price),
        if alike > 1 { format!(", {alike} Stück gleich") } else { String::new() },
        if row.affixes.is_empty() { "-".to_string() } else { row.affixes.join(" | ") }
    ));
    // A store the Shop Search opened from afar: an offer of the search's store.
    if let (None, Some(shop)) = (&p.merchant, &s.search_shop) {
        out.search.push(SearchOffer { kind: s.kind, shop: shop.clone(), row });
        return true;
    }
    if p.window.is_some() {
        out.checked.push((row.item.clone(), row.price));
    }
    out.rows.push(row);
    out.kind = Some(s.kind);
    out.shop = p.shop.clone();
    out.merchant = p.merchant.clone();
    out.pos = p.pos;
    true
}

/// When a store closes, item windows read while it was open that went to no piece
/// ([`Session::strays`]) go by elimination: to the piece of their item that is the only one of
/// that item still without a window, when exactly one such window is left whose options differ
/// from every window that went to a piece of the item (a window read again, also misread a
/// little, holds or is held by one of them). Never by a guess: two pieces left, two such windows
/// or none, no options read: nothing. Minokko's store on 17.10.2026 14:24 (4 Guard's Boots, every
/// window opened): the window of the one at 400.000 z was read while no row showed picked, the
/// next one's had replaced it before a read showed the pick, and the piece was dropped.
fn last_windows(s: &mut Session, now: f64, out: &mut Outcome) {
    let items: Vec<String> = s.pieces.iter().filter(|p| p.window.is_none() && !p.bare && p.crafted.is_none()).map(|p| p.row.item.clone()).collect();
    for item in items {
        let left: Vec<u64> = s.pieces.iter().filter(|p| p.window.is_none() && !p.bare && p.crafted.is_none() && same_piece(&p.row.item, &item)).map(|p| p.id).collect();
        let [id] = left.as_slice() else { continue };
        let seen: Vec<&Vec<String>> = s.pieces.iter().filter(|p| same_piece(&p.row.item, &item)).filter_map(|p| p.window.as_ref().map(|(a, _)| a)).collect();
        let fresh: Vec<usize> = s.strays.iter().enumerate().filter(|(_, (i, _))| same_piece(&i.item, &item) && seen.iter().all(|a| contradicts(a, &i.affixes))).map(|(k, _)| k).collect();
        let [k] = fresh.as_slice() else { continue };
        let (id, (info, slots)) = (*id, s.strays.remove(*k));
        let mut what = window_to_piece(s, id, &info, now).to_string();
        if let Some(r) = &slots {
            what.push_str(&slots_to_piece(s, id, r, now));
        }
        what = what.replace(", geht raus, wenn das Itemfenster zu ist", "");
        let price = s.pieces.iter().find(|p| p.id == id).map_or(0, |p| p.row.price);
        out.notes.push(format!("Item-Fenster: {}, Affixe: {}, beim Schließen des Ladens an das letzte Stück ohne Fenster ({} z){what}", info.item, info.affixes.join(" | "), zeny(price)));
    }
}

/// Whether a session's pieces may still go out: a frame showed its store a moment ago (see
/// [`RELEASE_GAP_SECS`]) and this is at most the first scan without it.
fn releasable(s: &Session, now: f64) -> bool {
    s.gone <= 1 && now - s.seen_at <= RELEASE_GAP_SECS
}

/// A store's session ends (its window gone, or another store's read): its pieces never matched
/// to an item window go nowhere; those matched and not out yet, and its rows that waited, go
/// out now (returned with the store's kind, title, merchant and place) when the store was there
/// a moment ago, else nowhere.
fn end_session(mut s: Session, now: f64, out: &mut Outcome) -> Vec<Parting> {
    last_windows(&mut s, now, out);
    let held: Vec<&Piece> = s.pieces.iter().filter(|p| !complete(p)).collect();
    if !held.is_empty() {
        let text: Vec<String> = held
            .iter()
            .map(|p| {
                let enchants = if p.enchants.is_empty() { String::new() } else { format!(", Enchant {}", p.enchants.join(", ")) };
                format!("{} ({} z{enchants}, {})", p.row.item, zeny(p.row.price), missing(p).unwrap_or_default())
            })
            .collect();
        out.notes.push(format!("verworfen: {} Ausrüstung nicht vollständig erkannt: {}", held.len(), text.join(", ")));
        out.unchecked.extend(held.iter().map(|p| Unchecked {
            item: p.row.item.clone(),
            price: p.row.price,
            merchant: p.merchant.clone(),
            search_shop: s.search_shop.clone().filter(|_| p.merchant.is_none()),
            enchants: p.enchants.clone(),
            missing: missing(p).unwrap_or_default().to_string(),
        }));
    }
    if !s.undecided.is_empty() {
        out.notes.push(format!("verworfen: ein Lesen des Ladens, bevor die Itembeschreibungen gelesen waren ({} Zeilen)", s.undecided.len()));
    }
    if !s.maker_wait.is_empty() {
        let text: Vec<String> = s.maker_wait.iter().map(|w| format!("{} ({} z)", w.item, zeny(w.price))).collect();
        out.notes.push(format!("verworfen: {} hergestellte Zeilen, kein Lesen zeigte den Hersteller (der Client zeigte \"Nameless\"): {}", text.len(), text.join(", ")));
    }
    // Rows and pieces no read named the merchant with: the server keeps no price without one.
    let unnamed: Vec<String> = s
        .nameless
        .iter()
        .map(|(item, price)| (item, *price))
        .chain(s.pieces.iter().filter(|p| !s.own && s.search_shop.is_none() && complete(p) && p.merchant.is_none()).map(|p| (&p.row.item, p.row.price)))
        .map(|(item, price)| format!("{item} ({} z)", zeny(price)))
        .collect();
    if !unnamed.is_empty() {
        out.notes.push(format!("verworfen: {} Zeilen ohne Händler, kein Lesen zeigte sie mit seinem Namen: {}", unnamed.len(), unnamed.join(", ")));
    }
    // Rows with a price no read knew the item of: they go nowhere, and say so (a gap the
    // balance of `marketcheck` would find without a word otherwise).
    let taken = |price: u64| s.sent.iter().any(|(_, p)| *p == price) || s.pieces.iter().any(|p| p.row.price == price) || s.nameless.iter().any(|(_, p)| *p == price);
    let unread: Vec<String> = s
        .unread
        .iter()
        .filter(|(_, price, _)| !taken(*price))
        .flat_map(|(name, price, n)| std::iter::repeat_n(format!("{name} ({} z)", zeny(*price)), *n))
        .collect();
    if !unread.is_empty() {
        out.notes.push(format!("verworfen: {} Zeilen nicht erkannt (kein Item des Spiels gelesen): {}", unread.len(), unread.join(", ")));
    }
    let mut parting = Vec::new();
    // The player's own store: its setup window closed, its rows as the last read showed them (a
    // price being typed changes from read to read); they go once the client shows the store
    // opened (see `ShopWatch::settle_out`). Gear that may carry options goes only with its item
    // window, as everyone's.
    if s.own {
        let (plain, gear): (Vec<StoreRow>, Vec<StoreRow>) = std::mem::take(&mut s.pending).into_iter().partition(|r| !crate::gear::is_gear(&r.item) || crate::gear::bare(&r.item));
        if !gear.is_empty() {
            let text: Vec<String> = gear.iter().map(|r| format!("{} ({} z)", r.item, zeny(r.price))).collect();
            out.notes.push(format!("verworfen: {} Ausrüstung des eigenen Ladens ohne Itemfenster: {}", gear.len(), text.join(", ")));
        }
        if !plain.is_empty() {
            out.notes.push(format!("Eigener {}: {} Zeilen warten, bis das Spiel ihn eröffnet", own_word(s.kind), plain.len()));
        }
        parting.extend(plain.into_iter().map(|r| (s.kind, None, None, r, s.pos, Some(s.began))));
        return parting;
    }
    let due: Vec<u64> = s.pieces.iter().filter(|p| complete(p) && (p.merchant.is_some() || s.search_shop.is_some()) && p.sent.as_ref() != Some(&piece_row(p).affixes)).map(|p| p.id).collect();
    if releasable(&s, now) {
        for (shop, merchant, r, pos) in std::mem::take(&mut s.carry) {
            parting.push((s.kind, shop, merchant, r, pos, None));
        }
        for id in due {
            let mut one = Outcome::default();
            if hand_piece(&mut s, id, &mut one) {
                out.notes.extend(one.notes);
                out.search.extend(one.search);
                parting.extend(one.rows.into_iter().map(|r| (s.kind, one.shop.clone(), one.merchant.clone(), r, one.pos, None)));
            }
        }
    } else {
        let lost: Vec<String> = s
            .pieces
            .iter()
            .filter(|p| due.contains(&p.id))
            .map(|p| format!("{} ({} z)", p.row.item, zeny(p.row.price)))
            .chain(s.carry.iter().map(|(_, _, r, _)| format!("{} ({} z)", r.item, zeny(r.price))))
            .collect();
        if !lost.is_empty() {
            out.notes.push(format!("verworfen: {} Zeilen, der Laden ist nicht mehr zu sehen: {}", lost.len(), lost.join(", ")));
        }
    }
    parting
}

/// A row of a piece of the store, or a crafted one, into the session's pieces: the one it was
/// already (the same item, price and place among those, the same maker; for one whose row cut
/// its maker, `cut`, the same name as shown), else a new piece, held. A crafted piece whose maker
/// was not read for sure ([`crate::market::Crafted::sure`]: the client's stand-in "Nameless" for a
/// name it had not loaded, or the OCR's read) is the piece of a row read so of the same item,
/// price, star crumbs and element where only one piece may be it, and takes the maker read for
/// sure: MesoMaker's +8 Gladius was three pieces on 17.10.2026 ("Nameless", "Sellings Man",
/// "Selling`Man"). Returns its id.
fn add_piece(s: &mut Session, r: StoreRow, nth: usize, crafted: Option<crate::market::Crafted>, cut: Option<CutRow>, next: &mut u64, out: &mut Outcome) -> u64 {
    let maker = |c: &Option<crate::market::Crafted>| c.as_ref().map(|c| maker_key(&c.maker));
    // The store as the last read that showed the row had it. A read that names no merchant (the
    // tooltip of a row under the mouse over the title bar) keeps the one an earlier read of the
    // row named: Darkiii's +5 Nordfeld Soldier's Armor went out without him on 16.10.2026 and
    // was refused. A piece no read named a merchant with waits for one (see `hand_piece`).
    let (shop, merchant, pos) = (s.title.clone(), s.merchant.clone(), s.pos);
    let same = |p: &Piece| {
        p.row.item == r.item
            && p.row.price == r.price
            && p.nth == nth
            && match (&p.cut, &cut) {
                // The name as shown holds the maker's start; the window may have told the whole.
                (Some(_), Some(_)) => true,
                (None, None) => maker(&p.crafted) == maker(&crafted),
                _ => false,
            }
    };
    // A maker not sure on one side: the same piece but for the maker.
    let unsure = |p: &Piece| match (&p.crafted, &crafted, &p.cut, &cut) {
        (Some(a), Some(b), None, None) => p.row.item == r.item && p.row.price == r.price && (!a.sure || !b.sure) && a.stars == b.stars && a.element == b.element,
        _ => false,
    };
    let at = s.pieces.iter().position(|p| same(p)).or_else(|| {
        let mut alike = s.pieces.iter().enumerate().filter(|(_, p)| unsure(p)).map(|(k, _)| k);
        match (alike.next(), alike.next()) {
            (Some(k), None) => Some(k),
            _ => None,
        }
    });
    if let Some(p) = at.map(|k| &mut s.pieces[k]) {
        if let (Some(old), Some(new)) = (p.crafted.as_mut(), crafted.as_ref()) {
            if new.sure && !old.sure {
                (old.maker, old.sure) = (new.maker.clone(), true);
                p.nth = nth;
            }
        }
        p.row.lines = r.lines;
        p.row.amount = r.amount.or(p.row.amount);
        if p.row.cards.is_empty() {
            p.row.cards = r.cards;
        }
        (p.shop, p.pos) = (shop, pos);
        p.merchant = merchant.or(p.merchant.take());
        if let (Some(k), Some(new)) = (p.cut.as_mut(), cut) {
            k.icons.extend(new.icons);
            let over = k.icons.len().saturating_sub(CUT_ICONS);
            k.icons.drain(..over);
        }
        return p.id;
    }
    *next += 1;
    // The user's rule: the item window only for what could have affixes or enchants. A piece
    // whose row cut its maker's name always waits for it: only the window names its item.
    let bare = crafted.is_some() && cut.is_none() && (!crate::gear::is_gear(&r.item) || crate::gear::bare(&r.item));
    if !bare {
        out.notes.push(format!(
            "zurückgehalten: Ausrüstung ohne Itemfenster: {}{} ({} z)",
            r.item,
            if crafted.is_some() { " (hergestellt)" } else { "" },
            zeny(r.price)
        ));
    }
    let forged = crafted.is_some();
    s.pieces.push(Piece {
        id: *next,
        row: r,
        nth,
        crafted,
        cut,
        bare,
        window: None,
        enchants: Vec::new(),
        // A forged piece has no slots to read: the game keeps its maker in them, and its window
        // shows no slots (MesoMaker's +8 Gladius by Selling`Man, 17.10.2026 16:28, waited for
        // them and was dropped).
        slots_needed: s.slots_needed && !forged,
        slots: None,
        named: [None; SLOTS],
        hovered: Vec::new(),
        slot_names: None,
        sent: None,
        news_at: 0.0,
        shop,
        merchant,
        pos,
    });
    *next
}

/// A maker's name for comparing: letters and digits, lower case.
fn maker_key(m: &str) -> String {
    m.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// How a maker's name as a store's row shows it (`row`: read from the pixels, its signs too, "..."
/// at a cut) fits the one an item window's title gives ([`maker_key`] of the OCR's read, `read`):
/// a letter or digit of the row stands for itself, a sign for nothing or for one letter of the
/// read (the OCR reads the "`" of "Selling`Man" as "s" or leaves it out: MesoMaker's +8 Gladius,
/// 17.10.2026 16:24, went to no row), a space for nothing. `(whole, row_first, read_first)`: both
/// fit as they are; the row's all fits the read's start; the read's all fits the row's start.
fn maker_fit(row: &str, read: &str) -> (bool, bool, bool) {
    let row = row.trim_end().trim_end_matches(['.', '…']);
    // Each of the row's characters: Some(letter) or None for a sign.
    let marks: Vec<Option<char>> = row.chars().filter(|c| !c.is_whitespace()).flat_map(|c| -> Vec<Option<char>> { if c.is_alphanumeric() { c.to_lowercase().map(Some).collect() } else { vec![None] } }).collect();
    let read: Vec<char> = read.chars().collect();
    let (n, m) = (marks.len(), read.len());
    // reach[i][j]: the row's first i characters fit the read's first j.
    let mut reach = vec![vec![false; m + 1]; n + 1];
    reach[0][0] = true;
    for i in 0..n {
        for j in 0..=m {
            if !reach[i][j] {
                continue;
            }
            match marks[i] {
                Some(c) => {
                    if read.get(j) == Some(&c) {
                        reach[i + 1][j + 1] = true;
                    }
                }
                None => {
                    reach[i + 1][j] = true;
                    if j < m {
                        reach[i + 1][j + 1] = true;
                    }
                }
            }
        }
    }
    (reach[n][m], reach[n].iter().any(|&x| x), (0..=n).any(|i| reach[i][m]))
}

/// A store read's rows into the session (`fresh`: which of `rows` count now; the player's own
/// store's wait for a second look): rows of pieces of equipment ([`is_equipment`], vending
/// stores only) and the crafted rows become the session's pieces, held until their item window
/// is matched; the other rows go out once, the same piece several times as one row with the
/// number of pieces. While the client's descriptions are being read (`ready` false), a row they
/// have to tell goes nowhere yet: the read waits in the session ([`Session::undecided`]).
/// Returns the piece of each row of `rows`, and of each crafted row (`crafted`, then `cut`: those
/// whose row cut the maker's name; none while the client shows its maker as "Nameless").
#[allow(clippy::too_many_arguments)]
fn take_rows(
    s: &mut Session,
    eq: Option<fn(&str) -> Option<bool>>,
    ready: bool,
    rows: &[StoreRow],
    fresh: &[bool],
    crafted: &[(StoreRow, crate::market::Crafted)],
    cut: &[(StoreRow, CutRow)],
    next: &mut u64,
    out: &mut Outcome,
) -> (Vec<Option<u64>>, Vec<Option<u64>>) {
    let mut plain = Vec::new();
    let mut ids = Vec::new();
    let mut undecided = Vec::new();
    for (k, r) in rows.iter().enumerate() {
        // Gear that carries no options or enchantments goes as it is (`gear::bare`).
        let equipment = if s.kind == StoreKind::Vending && !crate::gear::bare(&r.item) { equipment_now(eq, ready, &s.slotted, r) } else { Some(false) };
        if equipment.is_none() {
            if fresh[k] {
                undecided.push(format!("{} ({} z)", r.item, zeny(r.price)));
            }
            ids.push(None);
            continue;
        }
        if equipment == Some(false) {
            if fresh[k] {
                plain.push(r.clone());
            }
            ids.push(None);
            continue;
        }
        let nth = rows[..k].iter().filter(|o| o.item == r.item && o.price == r.price).count();
        ids.push(if fresh[k] {
            Some(add_piece(s, r.clone(), nth, None, None, next, out))
        } else {
            s.pieces.iter().find(|p| p.crafted.is_none() && p.row.item == r.item && p.row.price == r.price && p.nth == nth).map(|p| p.id)
        });
    }
    // A row goes out with the merchant of a read that shows it; one read while the title bar
    // was covered waits for the next read that names him. The server refuses a row without a
    // merchant, and the row was never sent again (a buying store opens with the "Sellable Item
    // List" over its title bar, Ragnar's on 16.10.2026).
    for r in merge_same(plain) {
        let key = (r.item.clone(), r.price);
        if s.sent.contains(&key) {
            continue;
        }
        if s.merchant.is_some() || s.own {
            s.nameless.retain(|k| *k != key);
            s.sent.push(key);
            out.rows.push(r);
        } else if let Some(shop) = s.search_shop.clone() {
            s.nameless.retain(|k| *k != key);
            s.sent.push(key);
            out.search.push(SearchOffer { kind: s.kind, shop, row: StoreRow { lines: Vec::new(), ..r } });
        } else if !s.nameless.contains(&key) {
            s.nameless.push(key);
        }
    }
    let mut crafted_ids = Vec::new();
    // A crafted row whose maker the client has not loaded yet ("Nameless") is no piece: a read
    // a moment later shows the maker, and that row is the piece.
    for (k, (r, c)) in crafted.iter().enumerate() {
        if crate::market::nameless_maker(&c.maker) {
            wait_for_maker(s, r, false, out);
            crafted_ids.push(None);
            continue;
        }
        let nth = crafted[..k].iter().filter(|(o, oc)| o.item == r.item && o.price == r.price && maker_key(&oc.maker) == maker_key(&c.maker)).count();
        crafted_ids.push(Some(add_piece(s, r.clone(), nth, Some(c.clone()), None, next, out)));
    }
    for (k, (r, c)) in cut.iter().enumerate() {
        if crate::market::nameless_maker(&c.name.maker) {
            wait_for_maker(s, r, true, out);
            crafted_ids.push(None);
            continue;
        }
        let nth = cut[..k].iter().filter(|(o, _)| o.item == r.item && o.price == r.price).count();
        crafted_ids.push(Some(add_piece(s, r.clone(), nth, Some(c.crafted()), Some(c.clone()), next, out)));
    }
    // Rows that waited for their maker and whose piece a read with the maker made since: the
    // same item, or for a row cut short on one side the same price (the whole maker may cut a
    // row the stand-in did not, or the other way round: a forged Stunner at 65.000.000 z,
    // 17.10.2026 14:27:20).
    let pieces = &s.pieces;
    s.maker_wait.retain(|w| !pieces.iter().any(|p| p.crafted.is_some() && p.row.price == w.price && (w.cut || p.cut.is_some() || p.row.item == w.item)));
    // The read waits for the descriptions as a whole (rows and pieces already taken are not
    // taken twice); a later read of the store takes its place.
    if undecided.is_empty() {
        s.undecided.clear();
    } else {
        out.notes.push(format!("zurückgehalten: Itembeschreibungen noch nicht gelesen: {}", undecided.join(", ")));
        s.undecided = rows.iter().cloned().zip(fresh.iter().copied()).collect();
    }
    (ids, crafted_ids)
}

/// Whether piece `p` of the store may be the one item window `info` shows: the same item with the
/// same refine (see [`same_piece`]); a plain one no crafted one; a forged or brewed one with the
/// same star crumbs and element by the same maker, or, where the window cut its title
/// ([`ItemInfo::maker_cut`]), whose maker's name and item start as the title goes on. One whose
/// row cut the maker's name ([`CutRow`]) by a maker whose name starts so (or the window's cut
/// title starts as the row's name), with the window's refine and the row's icon the picture of
/// the window's item: the window may also be of a piece elsewhere (the character's own). A maker
/// the row or the window did not show for sure (the client's stand-in "Nameless", the OCR's
/// read: [`crate::market::Crafted::sure`], [`ItemInfo::maker_sure`]) tells nothing; the element
/// stands after the maker's name, so a name cut within it does not show it.
fn may_show(p: &Piece, info: &ItemInfo) -> bool {
    let (Some(c), Some(m)) = (&p.crafted, &info.maker) else {
        return p.crafted.is_none() && info.maker.is_none() && same_piece(&p.row.item, &info.item);
    };
    // A window whose maker the client has not loaded yet tells no piece's.
    if c.stars != info.stars || (p.cut.is_none() && !info.maker_cut && c.element != info.element) || crate::market::nameless_maker(m) {
        return false;
    }
    let (refine, base) = split_refine(&info.item);
    // What the window shows of the maker and the item after the forge's words.
    let shown = if info.maker_cut { maker_key(m) } else { format!("{}s{}", maker_key(m), maker_key(base)) };
    match &p.cut {
        None if info.maker_cut => same_piece(&p.row.item, &info.item) && maker_fit(&format!("{}s{}", c.maker, split_refine(&p.row.item).1), &shown).2,
        None => same_piece(&p.row.item, &info.item) && (maker_fit(&c.maker, &maker_key(m)).0 || !c.sure || !info.maker_sure),
        Some(k) => {
            // The row's start of the maker, or the whole one an earlier window told.
            let (_, row_first, read_first) = maker_fit(&c.maker, &shown);
            refine.unwrap_or(0) == k.name.refine && (row_first || (info.maker_cut && read_first)) && k.shows(&info.item)
        }
    }
}

/// Whether two pieces are alike in all the market keeps of them: the same item, refine, cards,
/// price and maker (the piece made of each row, not of its window).
fn alike_pieces(a: &Piece, b: &Piece) -> bool {
    let maker = |p: &Piece| p.crafted.as_ref().map(|c| maker_key(&c.maker));
    a.row.item == b.row.item && a.row.price == b.row.price && a.row.cards == b.row.cards && maker(a) == maker(b)
}

/// The piece of the session an item window shows: the picked row's, when it is that piece and
/// the store's rows still show what was read (`fresh`), else the only piece of the store that
/// may be ([`may_show`]). With whether the picked row told it.
fn window_piece(s: &Session, info: &ItemInfo, fresh: bool) -> Option<(u64, bool)> {
    let cands: Vec<&Piece> = s.pieces.iter().filter(|p| may_show(p, info)).collect();
    if let Some(id) = s.picked_piece.filter(|id| fresh && cands.iter().any(|p| p.id == *id)) {
        // The picked row's piece showed other options already: the pick is another of the rows
        // alike in all the market keeps, which a read does not tell apart (they are the same
        // offer). Kwasar's nine Hill Patrol Boots, six at 200.000 z (16.10.2026 15:54:43): the
        // second window went to the first one's piece and was dropped as contradicting it.
        let picked = cands.iter().find(|p| p.id == id).copied();
        if let Some(p) = picked.filter(|p| p.window.as_ref().is_some_and(|(a, _)| contradicts(a, &info.affixes))) {
            let alike: Vec<&Piece> = cands.iter().copied().filter(|q| alike_pieces(q, p)).collect();
            if let Some(q) = alike_choice(&alike, info) {
                return Some((q, true));
            }
        }
        return Some((id, true));
    }
    match cands.as_slice() {
        [one] => Some((one.id, false)),
        // Rows alike in all the market keeps of them (the same item, refine, cards, price and
        // maker): which of them the window shows changes no offer, so it goes to the one it went
        // to before, else to one without a window yet; another window of them to another one.
        // Two Subjugation Team Boots of Deal_with_Chipi at 199.999 z (16.10.2026, 0833499).
        [first, rest @ ..] if rest.iter().all(|p| alike_pieces(p, first)) => alike_choice(&cands, info).map(|id| (id, false)),
        // A window that shows more options than one piece's window read before, all of those
        // among them: that piece, its window read whole now. schaxty's Nordium Plate at 990.000 z
        // (17.10.2026 16:08): one read lost the option box over a store's sign ("MHP +238"
        // alone), the window opened again showed "Variable Casting Time -9%" too, went to no
        // row, and at the store's end to another piece: two rows of one plate.
        _ => {
            let fuller: Vec<&&Piece> = cands.iter().filter(|p| p.window.as_ref().is_some_and(|(a, _)| !a.is_empty() && a.len() < info.affixes.len() && a.iter().all(|x| info.affixes.contains(x)))).collect();
            match fuller.as_slice() {
                [one] => Some((one.id, false)),
                _ => None,
            }
        }
    }
}

/// Of pieces alike in all the market keeps of them, the one an item window goes to when the
/// picked row's place is not known (see [`window_piece_at`]): the one it went to before, else
/// one without a window yet. A window opened again for its row (HKMerch's Muffler, 17.10.2026)
/// must not take another piece, whose own window would then be lost; rows alike with windows
/// alike (GeForce's helms) are told apart by the place.
fn alike_choice(alike: &[&Piece], info: &ItemInfo) -> Option<u64> {
    alike
        .iter()
        .find(|p| p.window.as_ref().is_some_and(|(a, c)| *a == info.affixes && (c.is_empty() || info.cards.is_empty() || *c == info.cards)))
        .or_else(|| alike.iter().find(|p| p.window.is_none()))
        .map(|p| p.id)
}

/// Whether an item window's options belong to another piece than the options read before
/// (neither holds the other: a fuller read of the same window holds the shorter one).
fn contradicts(old: &[String], new: &[String]) -> bool {
    !new.iter().all(|a| old.contains(a)) && !old.iter().all(|o| new.contains(o))
}

/// The price of the store's picked row as `frame` shows it, read from its pixels (the blue band,
/// [`picked_band`], and the price in it, [`price_cells`]): the row a click picked, in the frame
/// where the item window it opened appears. The store's next read comes later, mostly after that
/// window was closed and the next row clicked (ClaudeAkabane's twelve Jur, 16.10.2026: no window
/// went with a row). With it the band's place among the rows at that price, top to bottom: of
/// GeForce's five +7 Nordfeld Platinum Helms at 4.499.999 z (17.10.2026) the price says nothing,
/// the place which one. `None` without a band in the store's rows, or no price read in it.
///
/// The click leaves the mouse on the row, and the game's tooltip of the row under the mouse lies
/// over it, its price too ([`PICKED_UNDER_TIP`]; the store's read before had it so as well when
/// the mouse rested there before the click). Then the price is the one the store's reads showed
/// at the band's place ([`Session::marks`]), while every price the frame shows beside the band
/// stands where they showed it: the rows did not scroll nor the window move. aaappo's three
/// Archeologist's Shoes at 150.000, 50.000 and 99.999 z (17.10.2026 12:12:18): the window of the
/// third went to no row and the piece was dropped.
fn picked_price(frame: &Rgba, s: &Session) -> Option<(u64, usize)> {
    let rows = parts_box(&s.content)?;
    // The rows, wide enough for the whole band (from the icon to past the "Z").
    let x0 = rows.x.saturating_sub(PICK_MARGIN.0);
    let y0 = rows.y.saturating_sub(PICK_MARGIN.1);
    let x1 = (rows.x + rows.w + PICK_MARGIN.0).min(frame.w);
    let y1 = (rows.y + rows.h + PICK_MARGIN.1).min(frame.h);
    let crop = frame.crop(x0 as i32, y0 as i32, x1.checked_sub(x0)?, y1.checked_sub(y0)?);
    let band = picked_band_under_tip(&crop)?;
    let mid = |c: &PriceCell| c.rect.y + c.rect.h / 2;
    let (inside, beside): (Vec<PriceCell>, Vec<PriceCell>) = price_cells(&crop).into_iter().partition(|c| (band.y..band.y + band.h).contains(&mid(c)));
    match inside.as_slice() {
        [one] => return Some((one.value, beside.iter().filter(|c| c.value == one.value && mid(c) < band.y).count())),
        [] => {}
        _ => return None,
    }
    let at = |c: &PriceCell| Rect { x: x0 + c.rect.x, y: y0 + c.rect.y, ..c.rect };
    if beside.is_empty() || !beside.iter().all(|c| s.marks.iter().any(|(r, v)| same_mark(r, &at(c)) && *v == c.value)) {
        return None;
    }
    let (b0, b1) = (y0 + band.y, y0 + band.y + band.h);
    let mut under = s.marks.iter().filter(|(r, _)| (b0..b1).contains(&(r.y + r.h / 2)));
    let one = under.next()?;
    if under.next().is_some() {
        return None;
    }
    let above = s.marks.iter().filter(|(r, v)| *v == one.1 && r.y + r.h / 2 < b0).count();
    Some((one.1, above))
}

/// The piece of the row a click picked when the item window appeared, by its place (`pick`: see
/// [`picked_price`]): of the store's pieces of the window's item at that price, the one at that
/// place among them. Rows alike in all the market keeps of them show windows alike too (five
/// +7 Nordfeld Platinum Helms, four of them without options): only the place tells them apart.
/// `None` when no piece is at that place, or another item has rows at that price.
fn window_piece_at(s: &Session, info: &ItemInfo, pick: (u64, usize)) -> Option<u64> {
    let (price, place) = pick;
    if info.maker.is_some() || s.rows.iter().any(|r| r.price == price && !same_piece(&r.item, &info.item)) {
        return None;
    }
    let cands: Vec<&Piece> = s.pieces.iter().filter(|p| p.crafted.is_none() && p.row.price == price && same_piece(&p.row.item, &info.item)).collect();
    let first = cands.first()?;
    if !cands.iter().all(|p| p.row.item == first.row.item && p.row.cards == first.row.cards) {
        return None;
    }
    // A price above not read (under a tooltip) moves the place: a piece there with another
    // window is not this one.
    cands.iter().find(|p| p.nth == place && p.window.as_ref().is_none_or(|(a, _)| *a == info.affixes)).map(|p| p.id)
}

/// Around the store's rows, where [`picked_price`] looks for the band: columns, rows.
const PICK_MARGIN: (u32, u32) = (48, 10);

/// Two prices of a store's rows in the same place of the frame: the same height, the same right
/// end (the window draws them right-aligned), a pixel of play.
fn same_mark(a: &Rect, b: &Rect) -> bool {
    a.y.abs_diff(b.y) <= 2 && (a.x + a.w).abs_diff(b.x + b.w) <= 2
}

/// The prices of a store's rows where its reads showed them (see [`Session::marks`]): this read's
/// (`new`), and those of the reads before at places this read shows none (a tooltip or the cursor
/// over them), while every price this read shows in a place they had one is the same there: the
/// rows did not scroll nor the window move. Else this read's alone; and the reads' before when
/// this one shows none.
fn merged_marks(old: &[(Rect, u64)], new: &[(Rect, u64)]) -> Vec<(Rect, u64)> {
    if new.is_empty() {
        return old.to_vec();
    }
    let kept = new.iter().all(|(r, v)| old.iter().all(|(o, w)| !same_mark(o, r) || w == v)) && new.iter().any(|(r, _)| old.iter().any(|(o, _)| same_mark(o, r)));
    let mut out = new.to_vec();
    if kept {
        out.extend(old.iter().filter(|(o, _)| !new.iter().any(|(r, _)| same_mark(o, r))).copied());
    }
    out
}

/// The piece of the row a click picked when the item window appeared (`price`: see
/// [`picked_price`]): of the store's pieces at that price the window may show ([`may_show`]),
/// forged and brewed ones too, alike in all the market keeps of them, the one the window went to
/// before, else one without a window yet.
fn window_piece_seen(s: &Session, info: &ItemInfo, price: u64) -> Option<u64> {
    let cands: Vec<&Piece> = s.pieces.iter().filter(|p| p.row.price == price && may_show(p, info)).collect();
    let first = cands.first()?;
    if !cands.iter().all(|p| alike_pieces(p, first)) {
        return None;
    }
    alike_choice(&cands, info)
}

/// An item window matched to piece `id`: the window's options and cards go with it (a fuller
/// read of them replaces a shorter one; one that differs otherwise is another piece's and
/// changes nothing), and a crafted piece's maker, stars and element as its title names them:
/// the maker only from a title the window did not cut (the row's, whole or as far as it shows
/// it, stays otherwise). A piece whose row cut the maker's name gets its item from the window.
/// The piece goes out once the window is closed (see [`ShopWatch::settle_out`]): the
/// enchantments of its slots may still come. Returns what happened, for the notes.
fn window_to_piece(s: &mut Session, id: u64, info: &ItemInfo, now: f64) -> &'static str {
    let Some(p) = s.pieces.iter_mut().find(|p| p.id == id) else { return "" };
    let (before, first) = (piece_row(p).affixes, p.window.is_none());
    match &p.window {
        Some((old, _)) if info.affixes.iter().all(|a| old.contains(a)) => {}
        Some((old, _)) if !old.iter().all(|o| info.affixes.contains(o)) => return ", widerspricht dem ersten Itemfenster dieses Stücks, nicht übernommen",
        _ => p.window = Some((info.affixes.clone(), info.cards.clone())),
    }
    if let (Some(c), Some(m)) = (p.crafted.as_mut(), info.maker.as_ref()) {
        // The maker from a title the window did not cut, read for sure ([`pixel_item_title`]), or
        // where the row's was not either: a row read for sure from its pixels keeps its maker over
        // the OCR's read of the title ("Selling`Man", not "Sellings Man"), also one the row cut
        // ("Bonkji..." rather than a whole name the OCR may have read wrong), and over a title that
        // differs from it only in signs ([`maker_fit`]): the row's pixels give signs exactly.
        let signs_only = c.sure && p.cut.is_none() && maker_key(&c.maker) != maker_key(m) && maker_fit(&c.maker, &maker_key(m)).0;
        if !info.maker_cut && (info.maker_sure || !c.sure) && !signs_only {
            c.maker = m.clone();
            c.sure = info.maker_sure;
        }
        c.stars = info.stars.clone();
        // The element after the maker's name: a cut title does not show it.
        if !info.maker_cut {
            c.element = info.element.clone();
        }
        if p.cut.is_some() {
            c.item = info.item.clone();
        }
    }
    let news = first || piece_row(p).affixes != before;
    if !news {
        return "";
    }
    p.news_at = now;
    if p.sent.as_ref() == Some(&piece_row(p).affixes) {
        ""
    } else {
        ", geht raus, wenn das Itemfenster zu ist"
    }
}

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
    /// Where the character stood when the store was read (`ShopWatch::position`), if known.
    pub pos: Option<(u16, u16)>,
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
    /// Offers of the Shop Search to hand on now (see [`SearchWatch`]).
    pub search: Vec<SearchOffer>,
    /// Rows (item, price) that went out with their item window read: options and enchants
    /// known, also when there are none (`Observation::checked`).
    pub checked: Vec<(String, u64)>,
    /// The rows are those of the player's own store (its setup window): the character whose
    /// window read them is their merchant.
    pub own: bool,
    /// Pieces of equipment whose store ended (or the Shop Search closed) before they were told
    /// completely: they went nowhere (the market page names them, so the player knows to open
    /// the window or hover over the slot).
    pub unchecked: Vec<Unchecked>,
    /// The store's rows in the frame where this scan looked for the picked row (see
    /// [`picked_price`]), when it did: a window appeared or changed beside the store. The test
    /// mode keeps the store window's picture of this scan, which is mostly not read in it, so the
    /// replay sees the pick as live did (`marketrec`).
    pub picked_at: Option<Rect>,
}

/// A piece of equipment of a store or of the Shop Search that went nowhere because it was not
/// told completely (see [`Piece`], [`SearchPiece`]): its item window, its slots or an enchantment
/// not read, so no offer. The enchantments its slots' windows showed are kept with it, for
/// telling the player what was seen.
#[derive(Clone, Debug, PartialEq)]
pub struct Unchecked {
    pub item: String,
    pub price: u64,
    pub merchant: Option<String>,
    /// The store's title, for a piece of the Shop Search (which names no merchant).
    pub search_shop: Option<String>,
    pub enchants: Vec<String>,
    /// What was missing (see [`missing`]): "Item-Fenster fehlte", "Slots nicht gelesen",
    /// "Enchant nicht gelesen".
    pub missing: String,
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
    /// Where the character stands in this scan's frame: the map cells under the minimap
    /// (`minimap::position`), set by the caller before each scan. A store read in the scan goes
    /// out with it (`Outcome::pos`): its window opens on a click on its merchant, who stands
    /// within sight of there.
    pub position: Option<(u16, u16)>,
    /// The character is hunting (autohunt on): a window not known to be a store's is read by
    /// OCR only when its title bar shows another player's store or the Shop Search by its
    /// pixels ([`store_title_drawn`]), unless a store is being looked at (its item windows
    /// then). Vendors stand at the farm spots too, and the inventory open for the weight
    /// changes with every pickup: read for prices, it would cost an OCR a scan for nothing.
    pub hunting: bool,
    /// Whether an item is a piece of equipment, which goes out only with its item window
    /// (`Some(true)`), or none (`Some(false)`), or not known (`None`: refine, cards and slots
    /// shown tell). `None` here: the client's descriptions (`itemdesc::equipment`).
    pub equipment: Option<fn(&str) -> Option<bool>>,
    /// The client's descriptions were asked for (they are read in the background).
    asked: bool,
    /// The id of the last piece (see [`Piece`]).
    next_piece: u64,
    /// Enchantments' windows waiting for the windows around them to be read again.
    waiting: Vec<Waiting>,
    /// Panels that appeared, or whose item window changed, since they were read: where, when,
    /// and the fingerprint of the store's rows then when the frame showed them as read (else
    /// `None`; a read of the store in the same scan tells them), and the price of the row the
    /// frame shows picked then (see [`picked_price`]). An item window goes with the picked row
    /// only when the store's rows still show what they showed when it appeared, or with the row
    /// picked when it appeared.
    sights: Vec<(Rect, f64, Option<u64>, Option<(u64, usize)>)>,
    /// The rows of a store whose session ended in this scan: they go out in this scan or never
    /// (see [`end_session`]).
    parting: Vec<Parting>,
    /// Whether the client's descriptions are still being read (`None`: as `itemdesc` says, or
    /// never with `equipment` given).
    pub(crate) loading: Option<fn() -> bool>,
    /// The Shop Search being looked at.
    pub search: SearchWatch,
    /// Pieces go out with their item window alone, their slots not read (the tests' drawn item
    /// windows have none); else the slots are read where the client's pictures are there.
    pub(crate) slots_off: bool,
    /// Whether an item window of the Shop Search goes with its row without the game's tooltip of
    /// a row over the search when it appeared (see [`search_tip`]): for drawn searches, which
    /// have no tooltips.
    pub(crate) tips_off: bool,
    /// Crafted pieces' makers count as read for sure as the reads name them (the tests' drawn
    /// windows show no pixels of their names); else only from the pixels (see
    /// [`crate::market::Crafted::sure`]).
    pub(crate) ocr_makers: bool,
    /// Item windows read lately that went with no piece (no store read yet, or no row told),
    /// with when and their slots: the store's next read may tell their piece after they closed
    /// (see `ShopWatch::read_panel`).
    unmatched: Vec<(f64, ItemInfo, Option<SlotRead>)>,
    /// The rows of the player's own store whose setup window closed, with when it closed: they
    /// wait for the client to show the store opened ([`OWN_STORE_QUESTION`], [`OWN_BUYING_LIST`]).
    own_waiting: Vec<(Parting, f64)>,
    /// When the client last showed an own store of each kind opened (see [`kind_slot`]).
    own_opened: [Option<f64>; 2],
}

/// A store kind's place in [`ShopWatch::own_opened`].
fn kind_slot(kind: StoreKind) -> usize {
    usize::from(kind == StoreKind::Buying)
}

/// The player's own store of a kind, for the notes.
fn own_word(kind: StoreKind) -> &'static str {
    if kind == StoreKind::Buying {
        "Kauf-Shop"
    } else {
        "Verkaufsstand"
    }
}

impl ShopWatch {
    /// Whether a store or the Shop Search is being looked at (its window read and not closed
    /// since): their item windows open and close within a second.
    pub fn at_store(&self) -> bool {
        self.session.is_some() || self.search.key.is_some()
    }

    /// Whether the store being looked at is the player's own: its pictures go not to the server
    /// (its rows go once it opened, with the character as merchant, see `end_session`).
    pub fn at_own_store(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.own)
    }

    /// The kind of the player's own store set up last: its setup window open, else the one closed
    /// last (its rows handed on in this scan, or waiting for the opening).
    fn own_setup_last(&self) -> Option<StoreKind> {
        self.session
            .as_ref()
            .filter(|s| s.own)
            .map(|s| s.kind)
            .or_else(|| self.parting.iter().rev().find(|p| p.5.is_some()).map(|p| p.0))
            .or_else(|| self.own_waiting.iter().max_by(|a, b| a.1.total_cmp(&b.1).then(a.0 .5.unwrap_or(0.0).total_cmp(&b.0 .5.unwrap_or(0.0)))).map(|(p, _)| p.0))
    }

    /// The tracker closes: the store being looked at ends as if its window had closed, and what
    /// it has complete goes out now (its pieces matched to their item window, the rows that
    /// waited), what is not complete goes nowhere, as at every store's end. Up to 1.3.142 all of
    /// it went with the tracker, and every update restarts it, on the market server's PC with
    /// every release (marktbilanz on 17.10.2026: 114 rows in 5 stores open at a restart).
    pub fn finish(&mut self, now: f64) -> Outcome {
        let mut out = Outcome::default();
        if let Some(s) = self.session.take() {
            let parting = end_session(s, now, &mut out);
            self.parting.extend(parting);
        }
        let ready = self.described();
        self.settle_out(&[], ready, now, &mut out);
        out
    }

    /// Looks for store windows in `frame`; reads at most one panel by OCR (`ocr` takes the crop,
    /// returns lines in its pixels). `capture`: a tuning picture may be made.
    ///
    /// Of the panels to read, a window that changed itself (a store's rows, an item window) comes
    /// first, then a new one, then windows of a store or an item whose surroundings moved, then
    /// others now and then; of the same rank, the one read longest ago: a busy market around one
    /// window starves none of the others. Read in this order, a store's picked row is read
    /// before the item window opened from it, an item window before the enchantment's window
    /// opened from its slot.
    pub fn scan(&mut self, frame: &Rgba, now: f64, db: &mut Prices, capture: bool, ocr: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>) -> Outcome {
        let mut out = Outcome::default();
        // Which rows are equipment comes from the client's descriptions, read in the background:
        // asked for at the first look, they are there when a store opens.
        if self.equipment.is_none() && !self.asked {
            self.asked = true;
            let _ = crate::itemdesc::get("Elunium");
        }
        self.looks.retain(|l| now - l.at < 600.0);
        let eq = self.equipment;
        let raw_panels = with_flat_panels(frame);
        let panels: Vec<(Rect, Rgba, u64)> = raw_panels
            .iter()
            .filter_map(|p| read_area(frame, p))
            .map(|a| {
                let crop = frame.crop(a.x as i32, a.y as i32, a.w, a.h);
                let fp = crop.fingerprint();
                (a, crop, fp)
            })
            .collect();
        // A window of a store or an item gone (closed) is read again when it opens again: an item
        // window opened again at its place is another row's, or the same one's, as the row
        // picked then says. Kept, a window alike in every pixel went to the piece the closed one
        // had (GeForce's helms without options, 17.10.2026: four windows, one piece).
        self.looks.retain(|l| (!l.store && l.info.is_none()) || panels.iter().any(|(a, _, _)| same_place(a, &l.key)));
        // So does an item window the Shop Search saw: opened again, it shows first anew, with the
        // row picked then. Kept, every Subjugation Team's Ring without options opened from the
        // search (17.10.2026 22:47–22:50, more than 20) went with the row picked when the first
        // ring's window showed, or with none where that was in a store: not one went out. The
        // search and an item window beside it are often one panel, which stays when the item
        // window closes: the place of its description tells.
        let s = &mut self.search;
        for x in s.seen.iter_mut() {
            let there = x.place.is_none_or(|p| panels.iter().any(|(a, _, _)| covers(a, &p)));
            x.gone = if there { 0 } else { x.gone + 1 };
        }
        s.seen.retain(|x| x.gone < GONE_SCANS);
        if s.last_item.as_ref().is_some_and(|sig| !s.seen.iter().any(|x| &x.sig == sig)) {
            (s.last_item, s.last_piece) = (None, None);
        }
        // The store's window gone (closed): its session ends after a second scan without it.
        let gone = self.session.as_mut().is_some_and(|s| {
            let at = parts_box(&s.content).unwrap_or(s.key);
            s.gone = if panels.iter().any(|(a, _, _)| covers(a, &at)) { 0 } else { s.gone + 1 };
            s.gone >= GONE_SCANS
        });
        // Closed a moment ago: windows that went to no piece go by elimination now, while its
        // pieces may still go out in this scan (see `last_windows`, `releasable`).
        if let Some(s) = self.session.as_mut().filter(|s| s.gone == 1) {
            last_windows(s, now, &mut out);
        }
        if gone {
            if let Some(s) = self.session.take() {
                let parting = end_session(s, now, &mut out);
                self.parting.extend(parting);
            }
        }
        // The Shop Search's window gone (closed) as well: its pieces not told completely go nowhere.
        let search_there = self.search.key.is_some_and(|k| panels.iter().any(|(a, _, _)| covers(a, &k)));
        self.search.watch(search_there, &mut out);
        self.search.hover(frame, now);
        // The store's rows as they were read, when the frame shows them so: the store is there
        // (its pieces may go out), and so is its picked row for a window appearing now.
        let store_fp = self.session.as_ref().and_then(|s| s.content_fp.filter(|v| parts_fp(frame, &s.content) == Some(*v)));
        if let Some(s) = self.session.as_mut().filter(|_| store_fp.is_some()) {
            s.seen_at = now;
        }
        self.sights.retain(|x| panels.iter().any(|(a, _, _)| same_place(a, &x.0)));
        // The row picked in this frame, read once for the windows that appear in it.
        let mut pick_now: Option<Option<(u64, usize)>> = None;
        for (area, _, fp) in &panels {
            let l = self.looks.iter().find(|l| same_place(&l.key, area));
            let changed = match l {
                None => true,
                Some(l) if l.item_fp.is_some() => parts_fp(frame, &l.item_parts) != l.item_fp,
                Some(l) => l.fp != *fp,
            };
            match (changed, self.sights.iter().position(|x| same_place(&x.0, area))) {
                (true, None) => {
                    let pick = *pick_now.get_or_insert_with(|| {
                        let s = self.session.as_ref()?;
                        out.picked_at = parts_box(&s.content);
                        picked_price(frame, s)
                    });
                    self.sights.push((*area, now, store_fp, pick));
                }
                (false, Some(k)) => {
                    self.sights.remove(k);
                }
                _ => {}
            }
        }
        let ready = self.described();
        let mut due: Vec<(u8, f64, usize, Option<usize>)> = Vec::new();
        for (k, (area, crop, fp)) in panels.iter().enumerate() {
            let li = self.looks.iter().position(|l| same_place(&l.key, area));
            let Some(i) = li else {
                // A store's window just opened goes first, its title bar drawn as the client
                // draws another player's store: an item window opened from it at once is matched
                // later (by the row picked when it appeared), a store closed before its read is
                // lost. 16.10.2026 15:53:09: a store and the item window of its Sage's Diary
                // appeared in one scan, the window was read, and the store was closed at the next
                // scan 1.3 s later; neither ever went anywhere.
                if store_title_drawn(crop) {
                    due.push((0, f64::MIN, k, None));
                    continue;
                }
                // A window opening beside the store or the Shop Search being looked at is most
                // likely the item window of a row just clicked: it is read before the store's rows again, which
                // the cursor over them keeps changing (16.10.2026: item windows open for two
                // seconds went unread while the store was read anew every scan, others were
                // read five seconds late, the pick gone by then). Its piece comes from the pick
                // the store's next read shows (see `ShopWatch::read_panel`).
                let item_like = self.at_store() && area.w >= ITEM_WINDOW_MIN.0 && area.h >= ITEM_WINDOW_MIN.1;
                due.push((if item_like { 1 } else { 2 }, f64::MIN, k, None));
                continue;
            };
            let l = &self.looks[i];
            if l.fp == *fp {
                // Unchanged pixels: the same text. The player's own store gets its second look.
                if let Some(s) = self.session.as_mut().filter(|s| !s.own && same_place(&s.key, area) && s.fp == *fp && now - s.at >= CONFIRM_SECS) {
                    let pending = std::mem::take(&mut s.pending);
                    let fresh = vec![true; pending.len()];
                    take_rows(s, eq, ready, &pending, &fresh, &[], &[], &mut self.next_piece, &mut out);
                    out.kind = Some(s.kind);
                }
                continue;
            }
            let same = l.content_fp.is_some() && parts_fp(frame, &l.content) == l.content_fp;
            let rank = match (l.store, same) {
                (true, false) if l.content_fp.is_some() => 1,
                (true, _) => 3,
                (false, _) if now - l.at >= RECHECK_SECS => 4,
                _ => continue,
            };
            due.push((rank, l.at, k, Some(i)));
        }
        due.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        // While the character hunts, a window not known to be a store's is read only when its
        // title bar shows one, unless a store is being looked at (its item windows then).
        let looking_at_store = self.session.is_some() || self.looks.iter().any(|l| l.store);
        for &(_, _, k, li) in &due {
            let (area, crop, fp) = (&panels[k].0, &panels[k].1, panels[k].2);
            if self.hunting && !looking_at_store && li.is_none_or(|i| !self.looks[i].store) && !store_title_drawn(crop) {
                continue;
            }
            // One read for every row, the picked one too, the prices from the pixels put in (see
            // `read_window`). The fingerprint and the pictures kept for tests and tuning stay the
            // window as it is; the lines kept for tests are those parsed (`examples/panelparse`).
            let Some(WindowRead { lines, band, prices, title }) = read_window(crop, db, ocr) else { continue };
            out.read = true;
            // The Part Timer's question is the setup's open or closed last; a vending setup left
            // with "Cancel" while one of a purchase shop waited went out with its question before.
            if lines.iter().any(|l| line_has(l, OWN_STORE_QUESTION)) {
                if let Some(kind) = self.own_setup_last() {
                    self.own_opened[kind_slot(kind)] = Some(now);
                }
            }
            if lines.iter().any(|l| line_has(l, OWN_BUYING_LIST)) {
                self.own_opened[kind_slot(StoreKind::Buying)] = Some(now);
            }
            self.read_panel(frame, &panels, &raw_panels, *area, crop, fp, li, lines, band, &prices, title, now, db, capture, ocr, &mut out);
            break;
        }
        // Enchantments' windows waiting for the windows around them: decided once those were read.
        for w in std::mem::take(&mut self.waiting) {
            if w.since == now {
                self.waiting.push(w);
                continue;
            }
            if w.region_fp.is_none() || parts_fp(frame, &w.region) != w.region_fp {
                out.notes.push(format!("Enchant-Fenster: {}, Warten beendet: zu oder verdeckt, bevor die Fenster daneben gelesen waren", w.enchant));
                continue;
            }
            let cands = self.enchant_candidates(frame, &panels, None, None, false);
            if self.settle_enchant(w.enchant, cands, now - w.since, now, &mut out) {
                if let Some(l) = self.looks.iter_mut().find(|l| same_place(&l.key, &w.key)) {
                    l.enchant = Some((w.enchant, true));
                }
            } else {
                self.waiting.push(w);
            }
        }
        self.settle_out(&panels, ready, now, &mut out);
        out
    }

    /// Whether the client's descriptions were read (see [`ShopWatch::loading`]).
    fn described(&self) -> bool {
        match (self.loading, self.equipment) {
            (Some(f), _) => !f(),
            (None, Some(_)) => true,
            (None, None) => crate::itemdesc::ready(),
        }
    }

    /// What goes out at the end of a scan besides the rows the reads handed on: the pieces of an
    /// ended store's session (now or never), the rows of a store read before the client's
    /// descriptions were there (once they are), and the pieces whose item window closed, showed
    /// another piece or stayed open [`HOLD_SECS`] without news (all while the store is there, or
    /// in the first scan without it, see [`releasable`]). One store per outcome: rows of the
    /// store being looked at wait for a later scan when another one's go out.
    fn settle_out(&mut self, panels: &[(Rect, Rgba, u64)], ready: bool, now: f64, out: &mut Outcome) {
        let eq = self.equipment;
        // The player's own store's rows wait for the client to show it opened; the last setup
        // of a kind is the store (an earlier one of that kind was left with "Cancel"). Without
        // the opening in `OWN_OPEN_WAIT` they go nowhere.
        let (own, mut parting): (Vec<Parting>, Vec<Parting>) = std::mem::take(&mut self.parting).into_iter().partition(|p| p.5.is_some());
        if let Some(began) = own.first().and_then(|p| p.5) {
            let kinds: Vec<StoreKind> = own.iter().map(|p| p.0).collect();
            self.own_waiting.retain(|(p, _)| !kinds.contains(&p.0) || p.5 == Some(began));
            self.own_waiting.extend(own.into_iter().map(|p| (p, now)));
        }
        // A setup window of that kind open again is the store (the client shows it once more
        // after its question): its rows when it closes.
        let (opened, setting_up) = (self.own_opened, self.session.as_ref().filter(|s| s.own).map(|s| s.kind));
        let (go, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.own_waiting)
            .into_iter()
            .partition(|(p, _)| setting_up != Some(p.0) && opened[kind_slot(p.0)].is_some_and(|o| p.5.is_some_and(|b| o >= b - OWN_OPENED_BEFORE)));
        let (late, wait): (Vec<_>, Vec<_>) = wait.into_iter().partition(|(_, ended)| now - ended > OWN_OPEN_WAIT);
        self.own_waiting = wait;
        if let Some(((kind, ..), _)) = late.first() {
            out.notes.push(format!("verworfen: {} Zeilen des eigenen {}, das Spiel hat ihn nicht eröffnet (abgebrochen?)", late.len(), if *kind == StoreKind::Buying { "Kauf-Shops" } else { "Verkaufsstands" }));
        }
        // One store's rows at a time, after those of another store ended in this scan.
        match go.first().map(|(p, _)| (p.0, p.5)) {
            Some((kind, began)) if parting.is_empty() => {
                let (now_go, later): (Vec<_>, Vec<_>) = go.into_iter().partition(|(p, _)| p.0 == kind && p.5 == began);
                self.own_waiting.extend(later);
                out.notes.push(format!("Eigener {} eröffnet: {} Zeilen gehen raus", own_word(kind), now_go.len()));
                parting = now_go.into_iter().map(|(p, _)| p).collect();
            }
            _ => self.own_waiting.extend(go),
        }
        // The rows of an ended session first: they cannot wait. The current store's rows of
        // this scan wait for the next one.
        if let Some((kind, shop, merchant, _, pos, own)) = parting.first().cloned() {
            let rows = std::mem::take(&mut out.rows);
            match self.session.as_mut() {
                Some(s) => s.carry.extend(rows.into_iter().map(|r| (out.shop.clone(), out.merchant.clone(), r, out.pos))),
                None if !rows.is_empty() => out.notes.push(format!("verworfen: {} Zeilen ohne Laden", rows.len())),
                None => {}
            }
            let (one, other): (Vec<_>, Vec<_>) = parting.into_iter().partition(|(k, sh, m, _, _, o)| *k == kind && *sh == shop && *m == merchant && *o == own);
            if !other.is_empty() {
                out.notes.push(format!("verworfen: {} Zeilen eines anderen Händlers desselben Ladens", other.len()));
            }
            out.rows = one.into_iter().map(|x| x.3).collect();
            // Its pieces went with their item window read, as the carried rows below (see
            // `end_session`): without saying so the server refuses them as gear unseen. The own
            // store's rows are no pieces.
            if own.is_none() {
                out.checked.extend(out.rows.iter().map(|r| (r.item.clone(), r.price)));
            }
            (out.kind, out.shop, out.merchant, out.pos, out.own) = (Some(kind), shop, merchant, pos, own.is_some());
            return;
        }
        let held: Vec<u64> = self
            .looks
            .iter()
            .filter(|l| panels.iter().any(|(a, _, _)| same_place(a, &l.key)))
            .filter_map(|l| match l.item {
                Some((Some(id), _)) => Some(id),
                _ => None,
            })
            .collect();
        let Some(s) = self.session.as_mut().filter(|s| releasable(s, now)) else { return };
        // A read of the store before the descriptions were there.
        if ready && !s.undecided.is_empty() && s.gone == 0 {
            let (rows, fresh): (Vec<StoreRow>, Vec<bool>) = std::mem::take(&mut s.undecided).into_iter().unzip();
            let before = out.rows.len();
            take_rows(s, eq, true, &rows, &fresh, &[], &[], &mut self.next_piece, out);
            if out.rows.len() > before && before == 0 {
                (out.kind, out.shop, out.merchant, out.pos) = (Some(s.kind), s.title.clone(), s.merchant.clone(), s.pos);
            }
        }
        // Into this outcome: the rows of the store it holds already, else of the first that waits.
        let kind = s.kind;
        let group = |out: &Outcome, shop: &Option<String>, merchant: &Option<String>| out.rows.is_empty() || (out.kind == Some(kind) && out.shop == *shop && out.merchant == *merchant);
        for (shop, merchant, r, pos) in std::mem::take(&mut s.carry) {
            if group(out, &shop, &merchant) {
                // A piece of an ended session goes out with its window read (see `end_session`).
                out.checked.push((r.item.clone(), r.price));
                out.rows.push(r);
                (out.kind, out.shop, out.merchant, out.pos) = (Some(kind), shop, merchant, pos);
            } else {
                s.carry.push((shop, merchant, r, pos));
            }
        }
        let due: Vec<u64> = s
            .pieces
            .iter()
            .filter(|p| complete(p) && p.sent.as_ref() != Some(&piece_row(p).affixes))
            .filter(|p| !held.contains(&p.id) || now - p.news_at >= HOLD_SECS || s.gone > 0)
            .map(|p| p.id)
            .collect();
        for id in due {
            // A piece of a store the search opened from afar goes as the search's offer.
            let fits = s.pieces.iter().find(|p| p.id == id).is_some_and(|p| group(out, &p.shop, &p.merchant) || (p.merchant.is_none() && s.search_shop.is_some()));
            if fits {
                hand_piece(s, id, out);
            }
        }
    }

    /// The read of one panel (see [`ShopWatch::scan`]): a store's rows, an item window, an
    /// enchantment's window.
    #[allow(clippy::too_many_arguments)]
    fn read_panel(
        &mut self,
        frame: &Rgba,
        panels: &[(Rect, Rgba, u64)],
        raw_panels: &[Panel],
        area: Rect,
        crop: &Rgba,
        fp: u64,
        li: Option<usize>,
        lines: Vec<TextLine>,
        band: Option<Rect>,
        prices: &[PriceCell],
        title: Option<TitleRead>,
        now: f64,
        db: &mut Prices,
        capture: bool,
        _ocr: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>,
        out: &mut Outcome,
    ) {
        let eq = self.equipment;
        let ready = self.described();
        // When this window appeared or changed, and the store's rows then (see `sights`): this
        // read takes it.
        let mut sight = self.sights.iter().position(|x| same_place(&x.0, &area)).map(|k| self.sights.remove(k)).map(|x| (x.1, x.2, x.3));
        let appeared = sight.map_or(now, |x| x.0);
        let stamp = format!("{:.0}", now * 10.0);
        if self.dev {
            out.dev.push((format!("{stamp}_panel"), crop.clone(), lines_text(&lines)));
            if let Some(t) = &title {
                out.dev.push((format!("{stamp}_titel"), t.pic.clone(), lines_text(&t.lines)));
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
        // Forged and brewed pieces, which are no rows of `parse_store`, also those whose row cut
        // the maker's name (another player's vending window only): a store of only such pieces
        // is a store too.
        let mut crafted = if scan.kind.is_some() && !scan.npc { crafted_rows(&lines, &scan, db) } else { Vec::new() };
        for (r, c) in crafted.iter_mut() {
            c.sure = (self.ocr_makers && !crate::market::nameless_maker(&c.maker)) || pixel_sure(crop, prices, &lines, r, c, db);
        }
        let mut cut = if scan.kind == Some(StoreKind::Vending) && !scan.own && !scan.npc { cut_rows(crop, &lines, prices) } else { Vec::new() };
        let store = scan.usable() || (scan.kind.is_some() && !scan.npc && !(crafted.is_empty() && cut.is_empty()));
        // Another player's vending window: the amounts are the counts over the icons.
        if scan.kind == Some(StoreKind::Vending) && !scan.own && !scan.npc && scan.words.iter().any(|w| CART_WORDS.contains(w)) {
            fill_icon_counts(crop, &lines, prices, &mut scan);
            let mut made = StoreScan { rows: crafted.iter().map(|c| c.0.clone()).chain(cut.iter().map(|c| c.0.clone())).collect(), ..Default::default() };
            fill_icon_counts(crop, &lines, prices, &mut made);
            for (c, r) in crafted.iter_mut().map(|c| &mut c.0).chain(cut.iter_mut().map(|c| &mut c.0)).zip(made.rows) {
                c.amount = r.amount;
            }
        }
        // The merchant stands in the lines already: `read_window` read the title bar on its own
        // (the gradient behind it costs the OCR letters in the read of the whole window).
        // An item window and an enchantment's window, also over a store (one panel).
        // An item window with an option box no read gave for sure tells no piece's options: it
        // goes with none (an option less would be another piece's offer), and it is read again
        // as a store's windows are, until a read tells them all (the cursor gone from the box).
        // A crafted piece's maker as the title's pixels give it.
        let mut held_back = false;
        let mut info = parse_item_info_pictured(&lines, crop, db).filter(|i| {
            if i.unread {
                out.notes.push(format!("Item-Fenster: {}, ein Optionskasten nicht sicher gelesen, nicht verwendet", i.item));
                held_back = true;
            }
            !i.unread
        });
        if let Some(i) = info.as_mut() {
            with_pixel_maker(i, crop, db);
            i.maker_sure |= self.ocr_makers && !i.maker_cut && i.maker.as_deref().is_some_and(|m| !crate::market::nameless_maker(m));
        }
        let enchanted = parse_enchant_window(&lines);
        let mut content: Vec<Rect> = Vec::new();
        let mut store_now = false;
        // A read over the store's rows that no longer show what was read, and no store of them
        // in it nor a window over them (an item window may hide them): the store is not there as
        // it was (another one opened in its place, its rows not read). Its session ends; nothing
        // more goes with its rows.
        // The same merchant's title over rows not read (the game's tooltip of the row under the
        // mouse covers two rows: KiabMerch, 16.10.2026 15:52:54, whose armor's window then went
        // with no store) is that store still.
        let same_title = self.session.as_ref().is_some_and(|s| s.merchant.is_some() && s.merchant == scan.merchant);
        let gone = !store
            && !same_title
            && info.is_none()
            && enchanted.is_none()
            && item_types(&lines).is_empty()
            && self.session.as_ref().is_some_and(|s| parts_box(&s.content).is_some_and(|b| covers(&area, &b)) && (s.content_fp.is_none() || parts_fp(frame, &s.content) != s.content_fp));
        if gone {
            if let Some(s) = self.session.take() {
                let parting = end_session(s, now, out);
                self.parting.extend(parting);
            }
        }
        if let Some(kind) = scan.kind.filter(|_| store) {
            store_now = true;
            let old = self.session.take();
            let mut new_session = false;
            // A merchant the OCR read, the pixels not: the name may be misread, and a read of the
            // same store a moment later another way ("T-CIO" and "T 00" of T-00 by turns,
            // "CeciMerch" and "LeciMerch", Bentamod 12.11.2026 18:48:06-18:48:11). At the place of
            // the store before and with its rows, such a name makes no other store of it (whose
            // rows went out again under it, each store twice in the database) and does not rename
            // it; a name the pixels read does (the merchant exactly).
            let ocr_named = scan.merchant.is_some() && !title.as_ref().is_some_and(|t| t.pixels);
            // A store the Shop Search opened from afar: the client's title alone over its rows,
            // the search's store whose rows it lists (see `SearchWatch::opened_from`), a search of
            // that kind. Its title is the store's.
            let from_search = title.as_ref().filter(|t| t.alone && !scan.own && self.search.kind == Some(kind)).and_then(|_| {
                // The prices the window lists: its rows', its forged pieces', and those of its
                // rows no read named (a forged piece's name the window cut), the Shop Search's
                // own rows beside it left out.
                let outside: Vec<TextLine> = match search_area(&lines) {
                    Some((x0, y0, x1, y1)) => lines
                        .iter()
                        .map(|l| if (x0..=x1).contains(&(l.x + l.w / 2.0)) && (y0..=y1).contains(&(l.y + l.h / 2.0)) { TextLine { text: String::new(), ..l.clone() } } else { l.clone() })
                        .collect(),
                    None => lines.to_vec(),
                };
                let made: Vec<(StoreRow, crate::market::Crafted)> = crafted.iter().cloned().chain(cut.iter().map(|(r, k)| (r.clone(), k.crafted()))).collect();
                let listed: Vec<u64> = scan.rows.iter().chain(made.iter().map(|(r, _)| r)).map(|r| r.price).chain(unread_rows(&outside, &scan, &made).into_iter().map(|(_, p)| p)).collect();
                self.search.opened_from(appeared, &scan.rows, &listed)
            });
            // The same store: the same merchant (also moved), or one not read in the same place
            // with rows it showed before. Another merchant's store in the same place is another
            // store, and so is one there with none of the rows of the last. Where the search
            // opened it, one with a row it never showed is another one the search opened, unless
            // the search's row the mouse rests on is of the same store (a row the game's tooltip
            // covered before).
            let same_store = |s: &Session| {
                // The player's own store being set up: its rows change as he types.
                if s.own && scan.own {
                    return s.kind == kind && same_place(&s.key, &area);
                }
                if let Some(shop) = &s.search_shop {
                    let new = scan.rows.iter().any(|r| !s.shown.iter().any(|(i, p)| *i == r.item && *p == r.price));
                    if new && from_search.as_ref().is_none_or(|r| r != shop) {
                        return false;
                    }
                }
                let named = s.merchant.is_some() && s.merchant == scan.merchant;
                let shares = s.rows.is_empty() || scan.rows.iter().any(|r| s.rows.iter().any(|o| o.item == r.item && o.price == r.price));
                let there = same_place(&s.key, &area) && shares;
                // Its rows mostly the store's: another store opened in its place may share a row
                // with it (Elunium at 9,999 z in many).
                let alike = scan.rows.iter().filter(|r| s.shown.iter().any(|(i, p)| *i == r.item && *p == r.price)).count();
                let misread = ocr_named && there && alike * 2 > scan.rows.len();
                s.kind == kind && (scan.merchant.is_none() || s.merchant.is_none() || s.merchant == scan.merchant || misread) && (named || there)
            };
            let mut s = match old {
                Some(s) if same_store(&s) => s,
                other => {
                    if let Some(o) = other {
                        let parting = end_session(o, now, out);
                        self.parting.extend(parting);
                    }
                    new_session = true;
                    Session {
                        key: area,
                        kind,
                        sent: Vec::new(),
                        nameless: Vec::new(),
                        own: scan.own,
                        pending: Vec::new(),
                        fp,
                        at: now,
                        merchant: None,
                        title: None,
                        search_shop: from_search.clone(),
                        shown: Vec::new(),
                        rows: Vec::new(),
                        picked: None,
                        affixed: Vec::new(),
                        pieces: Vec::new(),
                        picked_piece: None,
                        content: Vec::new(),
                        content_fp: None,
                        marks: Vec::new(),
                        slotted: Vec::new(),
                        gone: 0,
                        seen_at: now,
                        began: now,
                        undecided: Vec::new(),
                        carry: Vec::new(),
                        pos: None,
                        slots_needed: !self.slots_off && enchant_pictures().is_some(),
                        unread: Vec::new(),
                        strays: Vec::new(),
                        maker_wait: Vec::new(),
                    }
                }
            };
            s.fp = fp;
            s.key = area;
            s.gone = 0;
            s.seen_at = now;
            // Only what this read showed: a merchant not read is none rather than the last. An
            // other name the OCR read in the same store is a misread of the one it had.
            if new_session || !ocr_named || s.merchant.is_none() {
                s.merchant = scan.merchant.clone();
            }
            // Where the character stands: the same store stands where it stood at an earlier
            // read, when this frame's coordinates are covered.
            s.pos = self.position.or(s.pos);
            if scan.title.is_some() {
                s.title = scan.title.clone();
            }
            s.rows = scan.rows.clone();
            for r in &scan.rows {
                if !s.shown.iter().any(|(i, p)| *i == r.item && *p == r.price) {
                    s.shown.push((r.item.clone(), r.price));
                }
            }
            if new_session && s.search_shop.is_some() {
                out.notes.push(format!("Laden aus der Shop-Suche geöffnet (Titel ohne Händler): „{}“, seine Zeilen gehen als Angebote dieses Ladens raus", s.search_shop.as_deref().unwrap_or_default()));
            }
            s.picked = scan.selected.map(|i| scan.rows[i].clone());
            for r in &scan.rows {
                if shows_slots(&lines, r) && !s.slotted.contains(&r.item) {
                    s.slotted.push(r.item.clone());
                }
            }
            let fresh: Vec<bool> = if scan.own {
                // The own store's rows go when its setup window closes (see `end_session`), as
                // this read shows them if it is the last.
                s.pending = scan.rows.clone();
                s.at = now;
                vec![false; scan.rows.len()]
            } else {
                s.pending.clear();
                vec![true; scan.rows.len()]
            };
            let before = out.rows.len();
            let (ids, crafted_ids) = take_rows(&mut s, eq, ready, &scan.rows, &fresh, &crafted, &cut, &mut self.next_piece, out);
            // A row whose maker's name the client cut: the whole one from the tooltip of the row
            // under the mouse.
            if let Some(note) = tooltip_to_cut_piece(&mut s, crop, db) {
                out.notes.push(note);
            }
            // The crafted rows in the order of their pieces' ids.
            let made: Vec<(StoreRow, crate::market::Crafted)> = crafted.iter().cloned().chain(cut.iter().map(|(r, k)| (r.clone(), k.crafted()))).collect();
            if !scan.own && !scan.npc {
                let mut here: Vec<(String, u64, usize)> = Vec::new();
                for (name, price) in unread_rows(&lines, &scan, &made) {
                    match here.iter_mut().find(|u| u.1 == price) {
                        Some(u) => u.2 += 1,
                        None => here.push((name, price, 1)),
                    }
                }
                for u in here {
                    match s.unread.iter_mut().find(|o| o.1 == u.1) {
                        Some(o) => o.2 = o.2.max(u.2),
                        None => s.unread.push(u),
                    }
                }
            }
            s.picked_piece = scan
                .selected
                .and_then(|i| ids.get(i).copied().flatten())
                .or_else(|| made.iter().zip(&crafted_ids).find(|(c, _)| c.0.lines.iter().any(|i| band_lines.contains(i))).and_then(|(_, id)| *id));
            let row_lines: Vec<&[usize]> = scan.rows.iter().map(|r| &r.lines[..]).chain(made.iter().map(|c| &c.0.lines[..])).collect();
            s.content = rows_part(&lines, &row_lines, &area);
            s.content_fp = parts_fp(frame, &s.content);
            if let Some(b) = parts_box(&s.content) {
                let (x0, x1) = (b.x.saturating_sub(PICK_MARGIN.0), b.x + b.w + PICK_MARGIN.0);
                let (y0, y1) = (b.y.saturating_sub(PICK_MARGIN.1), b.y + b.h + PICK_MARGIN.1);
                let marks: Vec<(Rect, u64)> = prices
                    .iter()
                    .map(|c| (Rect { x: area.x + c.rect.x, y: area.y + c.rect.y, ..c.rect }, c.value))
                    .filter(|(r, _)| r.x >= x0 && r.x + r.w <= x1 && r.y >= y0 && r.y + r.h <= y1)
                    .collect();
                s.marks = merged_marks(&s.marks, &marks);
            }
            content.extend(s.content.iter().copied());
            out.kind = Some(kind);
            out.shop = s.title.clone();
            out.merchant = s.merchant.clone();
            out.pos = s.pos;
            let held = s.pieces.iter().filter(|p| !complete(p)).count();
            let unnamed = s.nameless.len() + s.pieces.iter().filter(|p| !s.own && s.search_shop.is_none() && complete(p) && p.merchant.is_none()).count();
            // The merchant with how he was read: from the title bar's pixels, or by the OCR.
            let merchant = match (&s.merchant, title.as_ref().is_some_and(|t| t.pixels)) {
                (None, _) if s.search_shop.is_some() => format!("unbekannt, aus der Shop-Suche geöffnet: Laden „{}“", s.search_shop.as_deref().unwrap_or_default()),
                (Some(m), true) => format!("{m} (Pixel)"),
                (Some(m), false) => m.clone(),
                (None, true) => "unbekannt (Name in der Titelleiste nicht lesbar)".to_string(),
                (None, false) => "nicht gelesen".to_string(),
            };
            out.notes.push(format!(
                "{}: Händler {}, {} Zeilen, {} neu{}{}{}{}",
                if kind == StoreKind::Vending { "Verkaufsstand" } else { "Kauf-Shop" },
                merchant,
                scan.rows.len() + made.len(),
                out.rows.len() - before,
                if unnamed > 0 { format!(", {unnamed} warten auf den Händler") } else { String::new() },
                if held > 0 { format!(", {held} Ausrüstung zurückgehalten") } else { String::new() },
                s.picked.as_ref().map(|r| format!(", markiert: {} für {} z", r.item, zeny(r.price))).unwrap_or_default(),
                // Where the character stood (the coordinates under the minimap).
                s.pos.map(|(x, y)| format!(", gelesen bei {x}, {y}")).unwrap_or_default()
            ));
            self.session = Some(s);
            // The windows that appeared or changed in this frame did so beside the rows as this
            // read shows them.
            let fp_now = self.session.as_ref().and_then(|s| s.content_fp);
            // The read tells the picked row's price, not its place among rows alike.
            let pick_now = self.session.as_ref().and_then(|s| s.picked.as_ref()).map(|r| (r.price, usize::MAX));
            for x in self.sights.iter_mut().filter(|x| x.1 == now) {
                x.2 = fp_now;
                x.3 = x.3.or(pick_now);
            }
            if let Some(x) = sight.as_mut().filter(|x| x.0 == now) {
                x.1 = fp_now;
            }
            // An item window read before its store was (the larger window is read first) had no
            // row to go with: it is read again. So is one read while no row was picked yet.
            // Such a window counts as appeared beside the rows as this read shows them (with
            // the pick): the picked row tells its piece when it is read again.
            if new_session || self.session.as_ref().is_some_and(|s| s.picked_piece.is_some()) {
                // Such a window read a moment ago whose pixels stayed goes with its piece at once,
                // by the pick this read shows or as its only row: it may be closed before it is
                // read again (+9 Nordium Plate and +10 Nordfeld Platinum Helm of RiceCakeSeller,
                // read before their store and gone before a second read, 16.10.2026 0834460).
                if let Some(s) = self.session.as_mut() {
                    let open = |l: &Look| l.item_fp.is_some() && parts_fp(frame, &l.item_parts) == l.item_fp && panels.iter().any(|(a, _, _)| same_place(a, &l.key));
                    for l in self.looks.iter_mut().filter(|l| l.item.is_some_and(|(piece, _)| piece.is_none()) && now - l.at <= LATE_MATCH_SECS && open(l)) {
                        let Some(i) = l.info.clone() else { continue };
                        let Some((id, by_pick)) = window_piece(s, &i, true) else { continue };
                        let (item, price) = s.pieces.iter().find(|p| p.id == id).map(|p| (p.row.item.clone(), p.row.price)).unwrap_or_default();
                        let mut what = window_to_piece(s, id, &i, now).to_string();
                        if let Some(r) = &l.slots {
                            what.push_str(&slots_to_piece(s, id, r, now));
                        }
                        if !s.pieces.iter().any(|p| p.id == id && complete(p)) {
                            what = what.replace(", geht raus, wenn das Itemfenster zu ist", "");
                        }
                        l.item = Some((Some(id), if by_pick { Some(s.content_fp.unwrap_or(0)) } else { None }));
                        self.unmatched.retain(|(_, old, _)| !(old.item == i.item && old.affixes == i.affixes));
                        let to = if by_pick { format!("an die markierte Zeile {item}") } else { format!("an eine Zeile {item}") };
                        out.notes.push(format!("Item-Fenster: {}, vor dem Laden gelesen, {to} ({} z){what}", i.item, zeny(price)));
                    }
                    // Windows closed since: only the row their piece alone has, no pick (the +9
                    // Nordium Plate of RiceCakeSeller, closed when the helm's window opened).
                    for (at, i, slots) in std::mem::take(&mut self.unmatched) {
                        if now - at > LATE_MATCH_SECS {
                            continue;
                        }
                        let Some((id, _)) = window_piece(s, &i, false) else {
                            self.unmatched.push((at, i, slots));
                            continue;
                        };
                        let (item, price) = s.pieces.iter().find(|p| p.id == id).map(|p| (p.row.item.clone(), p.row.price)).unwrap_or_default();
                        let mut what = window_to_piece(s, id, &i, now).to_string();
                        if let Some(r) = &slots {
                            what.push_str(&slots_to_piece(s, id, r, now));
                        }
                        what = what.replace(", geht raus, wenn das Itemfenster zu ist", "");
                        out.notes.push(format!("Item-Fenster: {}, vor dem Laden gelesen und schon zu, an die Zeile {item} ({} z){what}", i.item, zeny(price)));
                    }
                }
                for l in self.looks.iter_mut().filter(|l| l.item.is_some_and(|(piece, _)| piece.is_none())) {
                    l.fp = 0;
                    l.sight = fp_now;
                }
            }
        }
        // An item window over a store: its piece is the picked row, or the only row of that
        // piece (the same item with the same refine). A piece of equipment goes out with the
        // window's options and cards once the window is closed; another row goes out again with
        // the window's options.
        let mut item_look = None;
        let mut item_parts: Vec<Rect> = Vec::new();
        let mut look_tied = None;
        let mut look_sight = sight.and_then(|x| x.1);
        let mut look_pick = sight.and_then(|x| x.2);
        // The item window's slots: an enchantment's picture in one, the name in a slot's tooltip.
        let slot_read = info.as_ref().filter(|_| !self.slots_off && enchant_pictures().is_some()).and_then(|i| read_slots(crop, &i.anchor, i.cards.len()));
        if let Some(i) = &info {
            item_parts = item_part(crop, &lines, &i.anchor, &area);
            // The read before at this place, and whether the item window's own pixels stayed
            // since: then it is the window of the piece it went with then, whatever the picked
            // row did since.
            let prev = li.map(|k| self.looks[k].clone());
            let same = prev.as_ref().is_some_and(|l| l.item_fp.is_some() && parts_fp(frame, &l.item_parts) == l.item_fp);
            // A window that shows what the one read there before showed (the same title, the
            // same options or some of them) may be that window, covered by the cursor or drawn
            // anew: it appeared when that one did. Not when its slots show other pictures than
            // that window's or its piece's: then the client put another row's window in its
            // place without closing it. Items without options all look alike but for their
            // slots: MoneyInTheBank's three Subjugation Team's Rings (17.10.2026 14:35:41), the
            // window of the one at 2.200.000 z took the pick of the one at 1.000.000 z opened
            // before, and its "AGI +1" fit none of that one's slots: no ring went out.
            let other_slots = slot_read.as_ref().and_then(|r| r.slots).is_some_and(|now| {
                let piece = prev.as_ref().and_then(|l| l.item).and_then(|(id, _)| id).and_then(|id| self.session.as_ref()?.pieces.iter().find(|p| p.id == id)?.slots);
                let then = prev.as_ref().and_then(|l| l.slots.as_ref()).and_then(|r| r.slots);
                [piece, then].into_iter().flatten().any(|old| old != now)
            });
            let alike = !other_slots && prev.as_ref().and_then(|l| l.info.as_ref()).is_some_and(|old| old.item == i.item && (old.affixes.iter().all(|a| i.affixes.contains(a)) || i.affixes.iter().all(|a| old.affixes.contains(a))));
            if same || alike {
                look_sight = prev.as_ref().and_then(|l| l.sight);
                look_pick = prev.as_ref().and_then(|l| l.pick);
            }
            let store_fp = self.session.as_ref().and_then(|s| s.content_fp);
            let fresh = store_now || self.session.as_ref().is_some_and(|s| s.content_fp.is_some() && parts_fp(frame, &s.content) == s.content_fp);
            // The picked row tells the piece while the store's rows show what they showed when
            // the window appeared (a later pick is another row's).
            let by_pick = fresh && look_sight.is_some() && look_sight == store_fp;
            let kept = prev.as_ref().filter(|_| same).and_then(|l| match l.item {
                Some((Some(id), by)) if self.session.as_ref().is_some_and(|s| s.pieces.iter().any(|p| p.id == id)) => Some((id, by)),
                _ => None,
            });
            let kept_tied = prev.as_ref().filter(|_| same).and_then(|l| l.tied.clone()).filter(|t| self.session.as_ref().is_some_and(|s| s.affixed.contains(t)));
            // Else the row the frame showed picked when the window appeared.
            let mut seen_pick = false;
            let piece = match kept {
                Some((id, by)) => Some((id, by.is_some())),
                None => self.session.as_ref().and_then(|s| {
                    let at_place = || {
                        let id = window_piece_at(s, i, look_pick?)?;
                        seen_pick = true;
                        Some((id, false))
                    };
                    let picked = if by_pick { window_piece(s, i, true).filter(|(_, by)| *by) } else { None };
                    picked.or_else(at_place).or_else(|| window_piece(s, i, by_pick)).or_else(|| {
                        let id = window_piece_seen(s, i, look_pick?.0)?;
                        seen_pick = true;
                        Some((id, false))
                    })
                }),
            };
            let row = if piece.is_none() && i.maker.is_none() && kept_tied.is_none() { self.session.as_ref().and_then(|s| tied_row(s, i, by_pick)) } else { None };
            let made = i.maker.as_ref().map(|m| {
                let words: Vec<&str> = [i.stars.as_deref(), i.element.as_deref()].into_iter().flatten().collect();
                format!(" (hergestellt von {m}{}{})", if words.is_empty() { "" } else { ", " }, words.join(", "))
            });
            let to = match (self.session.as_mut(), piece, &row) {
                (None, _, _) => "kein Shop offen, nicht zugeordnet".to_string(),
                (Some(s), Some((id, by_pick)), _) => {
                    let p = s.pieces.iter().find(|p| p.id == id).map(|p| (p.row.item.clone(), p.row.price)).unwrap_or_default();
                    let mut what = window_to_piece(s, id, i, now).to_string();
                    if let Some(r) = &slot_read {
                        what.push_str(&slots_to_piece(s, id, r, now));
                    } else if s.pieces.iter().any(|p| p.id == id && p.slots_needed && p.slots.is_none()) {
                        what.push_str(", Slots nicht gefunden");
                    }
                    // A piece not told completely goes nowhere when the window closes.
                    if !s.pieces.iter().any(|p| p.id == id && complete(p)) {
                        what = what.replace(", geht raus, wenn das Itemfenster zu ist", "");
                    }
                    item_look = Some((
                        Some(id),
                        match kept {
                            Some((_, by)) => by,
                            None if by_pick => Some(s.content_fp.unwrap_or(0)),
                            None => None,
                        },
                    ));
                    if kept.is_some() {
                        format!("dasselbe Fenster wie zuvor, bei {} ({} z){what}", p.0, zeny(p.1))
                    } else if by_pick {
                        format!("an die markierte Zeile {} ({} z){what}", p.0, zeny(p.1))
                    } else if seen_pick {
                        format!("an die beim Öffnen markierte Zeile {} ({} z){what}", p.0, zeny(p.1))
                    } else {
                        match s.pieces.iter().filter(|q| same_piece(&q.row.item, &i.item) && q.row.price == p.1).count() {
                            n if n > 1 => format!("an eine von {n} gleichen Zeilen ({} z){what}", zeny(p.1)),
                            _ => format!("an die einzige Zeile dieses Items ({} z){what}", zeny(p.1)),
                        }
                    }
                }
                (Some(_), None, None) if kept_tied.is_some() => {
                    look_tied = kept_tied.clone();
                    let (item, price) = kept_tied.clone().unwrap_or_default();
                    format!("dasselbe Fenster wie zuvor, bei {item} ({} z)", zeny(price))
                }
                (Some(_), None, _) if i.maker.is_some() => "hergestellt, keiner Zeile zugeordnet".to_string(),
                (Some(_), None, Some(_)) if i.affixes.is_empty() => "ohne Affixe".to_string(),
                // The player's own store being set up: its gear goes nowhere, with an item window
                // or without (see `end_session`). The windows he opens there are mostly of pieces in
                // his inventory, not in the store: I-Sell-to-Vendor opened two Hunter’s Capes with
                // other options (6.11.2026 20:38:57 and 20:38:59) and each went at once as the
                // store's one Hunter’s Cape, without a merchant (the server refused both) and
                // before the game had opened the store.
                (Some(s), None, Some(_)) if s.own => "im eigenen Laden, geht nicht raus (eigene Ausrüstung)".to_string(),
                (Some(s), None, Some(r)) => {
                    let to = if s.picked.as_ref().is_some_and(|p| by_pick && p.item == r.item && p.price == r.price) {
                        format!("an die markierte Zeile ({} z)", zeny(r.price))
                    } else {
                        "an die einzige Zeile dieses Items".to_string()
                    };
                    // With the merchant of the store's last read, as its plain rows (see
                    // `take_rows`): without him, the window's next read hands it on.
                    if s.merchant.is_some() && !s.affixed.contains(&(r.item.clone(), r.price)) {
                        s.affixed.push((r.item.clone(), r.price));
                        out.checked.push((r.item.clone(), r.price));
                        out.rows.push(with_window(r.clone(), i));
                        out.kind = Some(s.kind);
                        out.shop = s.title.clone();
                        out.merchant = s.merchant.clone();
                        out.pos = s.pos;
                    }
                    look_tied = Some((r.item.clone(), r.price));
                    to
                }
                (Some(s), None, None) => {
                    if kept_tied.is_none() && i.maker.is_none() && !i.affixes.is_empty() && !s.strays.iter().any(|(old, _)| old.item == i.item && old.affixes == i.affixes) {
                        s.strays.push((i.clone(), slot_read.clone()));
                    }
                    let same = s.rows.iter().filter(|r| same_piece(&r.item, &i.item)).count();
                    match s.picked.as_ref().filter(|_| by_pick) {
                        Some(r) => format!("nicht zugeordnet: markiert ist {}, {} Zeilen {}", r.item, same, i.item),
                        None => format!("nicht zugeordnet: keine Zeile markiert, {} Zeilen {}", same, i.item),
                    }
                }
            };
            if item_look.is_none() {
                item_look = Some((None, None));
                // A forged or brewed piece's window too: its row may be read only after it (the
                // window of MesoMaker's +8 Gladius went with no row, 17.10.2026 01:31:39).
                if row.is_none() && kept_tied.is_none() {
                    self.unmatched.retain(|(at, old, _)| now - at <= LATE_MATCH_SECS && !(old.item == i.item && old.affixes == i.affixes));
                    self.unmatched.push((now, i.clone(), slot_read.clone()));
                }
            }
            out.notes.push(format!("Item-Fenster: {}{}, Affixe: {}, {}", i.item, made.unwrap_or_default(), if i.affixes.is_empty() { "-".to_string() } else { i.affixes.join(" | ") }, to));
            content.extend(item_parts.iter().copied());
        } else if let Some(t) = item_types(&lines).first().copied() {
            // An item window whose piece was not read: what opens from it is no known piece's.
            item_look = Some((None, None));
            item_parts = item_part(crop, &lines, t, &area);
            content.extend(item_parts.iter().copied());
        }
        // An enchantment's window (opened from a slot of an item window): the enchantment goes
        // with the piece whose item window is open with it, or with the picked row, when that is
        // the only one; never by a guess. A window seen before is decided once.
        let mut enchant_look = None;
        if let Some(e) = enchanted {
            let region: Vec<Rect> = enchant_part(&lines, e, &area).into_iter().collect();
            content.extend(region.iter().copied());
            let before = li.and_then(|i| self.looks[i].enchant).filter(|(b, _)| *b == e);
            let waits = self.waiting.iter().any(|w| same_place(&w.key, &area) && w.enchant == e);
            if let Some(b) = before.filter(|(_, decided)| *decided || waits) {
                enchant_look = Some(b);
            } else {
                let own = item_look.map(|(piece, _)| match piece {
                    Some(id) if self.session.as_ref().is_some_and(|s| s.pieces.iter().any(|p| p.id == id)) => Cand::Piece(id),
                    _ => Cand::Other,
                });
                let cands = self.enchant_candidates(frame, panels, Some(area), own, store_now);
                // This read decides it: a wait for the same window ends.
                self.waiting.retain(|w| w.enchant != e);
                let decided = self.settle_enchant(e, cands, 0.0, now, out);
                if !decided {
                    let region_fp = parts_fp(frame, &region);
                    self.waiting.push(Waiting { key: area, region, region_fp, enchant: e, since: now });
                }
                enchant_look = Some((e, decided));
            }
        }
        // An item window its description would name, read before the client's descriptions
        // were there: read again on the next scan (its pixels not kept as read), unless the
        // client turned out to be missing.
        let unnamed = !ready && info.is_none() && !store && !crate::itemdesc::missing() && item_types(&lines).first().is_some_and(|t| cut_title(&lines, t, &|l| pixel_title_cut(crop, l)).is_some());
        let look = Look {
            key: area,
            fp: if unnamed { 0 } else { fp },
            at: now,
            store: unnamed || store || scan.store_like() || info.is_some() || enchanted.is_some() || held_back,
            content_fp: parts_fp(frame, &content),
            content,
            item: item_look,
            enchant: enchant_look,
            item_fp: parts_fp(frame, &item_parts),
            item_parts,
            info: info.clone(),
            tied: look_tied,
            sight: look_sight,
            pick: look_pick,
            slots: slot_read.clone(),
        };
        match li {
            Some(i) => self.looks[i] = look,
            None => self.looks.push(look),
        }
        // The Shop Search: its rows, and the item and enchantment windows of its picked row.
        self.search_read(frame, raw_panels, area, crop, fp, now, appeared, &lines, prices, info.as_ref(), slot_read.as_ref(), db, out);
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
                out.capture = Some(tuning_picture(crop, &lines, &scan));
            }
        }
    }

    /// What an enchantment's window may belong to (see [`Cand`]): the item window read with it
    /// (`own`), every other item window open now (an unchanged one: its piece, unless the picked
    /// row told it and the store's rows changed since; a changed one: not known), and the
    /// picked row of the store (when its rows show what was read: its piece, or another row; else
    /// not known). `here`: the panel being read, whose look is the read before.
    fn enchant_candidates(&self, frame: &Rgba, panels: &[(Rect, Rgba, u64)], here: Option<Rect>, own: Option<Cand>, store_now: bool) -> Vec<Cand> {
        let s = self.session.as_ref();
        let store_fp = s.and_then(|s| parts_fp(frame, &s.content));
        let piece = |id: Option<u64>| match id {
            Some(id) if s.is_some_and(|s| s.pieces.iter().any(|p| p.id == id)) => Cand::Piece(id),
            _ => Cand::Other,
        };
        let mut c: Vec<Cand> = own.into_iter().collect();
        for l in self.looks.iter().filter(|l| here.is_none_or(|h| !same_place(&l.key, &h))) {
            let Some((id, by_pick)) = l.item else { continue };
            // Closed: no window there any more.
            if !panels.iter().any(|(a, _, _)| same_place(a, &l.key)) {
                continue;
            }
            let same = l.content_fp.is_some() && parts_fp(frame, &l.content) == l.content_fp;
            let holds = by_pick.is_none_or(|v| store_fp == Some(v));
            c.push(if same && holds { piece(id) } else { Cand::Unknown });
        }
        // A window not read yet (it appeared in the same scan as the enchantment's, or the read
        // went to another one) as large as an item window may be the one it was opened from:
        // not known until read.
        let unread = |a: &Rect| a.w >= ITEM_WINDOW_MIN.0 && a.h >= ITEM_WINDOW_MIN.1 && here.is_none_or(|h| !same_place(a, &h)) && !self.looks.iter().any(|l| same_place(&l.key, a));
        if panels.iter().any(|(a, _, _)| unread(a)) {
            c.push(Cand::Unknown);
        }
        if let Some(s) = s.filter(|s| s.gone == 0) {
            let fresh = store_now || (s.content_fp.is_some() && store_fp == s.content_fp);
            c.extend(match (fresh, s.picked_piece, &s.picked) {
                (false, _, _) => Some(Cand::Unknown),
                (true, Some(id), _) => Some(piece(Some(id))),
                (true, None, Some(_)) => Some(Cand::Other),
                (true, None, None) => None,
            });
        }
        c
    }

    /// Decides an enchantment's window from what it may belong to: exactly one piece of the store
    /// and nothing else gets the enchantment (once; it goes out with the piece when its item
    /// window is closed, a piece that went out already goes out again with all of them). A
    /// window not known waits up to [`ENCHANT_WAIT_SECS`] (`waited` so far). Returns whether it
    /// is decided.
    fn settle_enchant(&mut self, e: &'static str, cands: Vec<Cand>, waited: f64, now: f64, out: &mut Outcome) -> bool {
        let mut distinct: Vec<Cand> = Vec::new();
        for c in cands {
            if c == Cand::Other || !distinct.contains(&c) {
                distinct.push(c);
            }
        }
        let before = distinct.len();
        if let Some(s) = self.session.as_ref() {
            distinct.retain(|c| match c {
                Cand::Piece(id) => s.pieces.iter().find(|p| p.id == *id).is_none_or(|p| takes_enchant(p, e)),
                _ => true,
            });
        }
        if distinct.is_empty() && before > 0 {
            out.notes.push(format!("Enchant-Fenster: {e}, nicht zugeordnet: kein Slot der möglichen Stücke zeigt sein Bild"));
            return true;
        }
        let to = if distinct.contains(&Cand::Unknown) {
            if waited < ENCHANT_WAIT_SECS {
                return false;
            }
            "nicht zugeordnet: die Fenster dazu wurden nicht wieder gelesen".to_string()
        } else {
            match (self.session.as_mut(), distinct.as_slice()) {
                (None, _) => "kein Shop offen, nicht zugeordnet".to_string(),
                (Some(s), [Cand::Piece(id)]) => {
                    let id = *id;
                    let Some(p) = s.pieces.iter_mut().find(|p| p.id == id) else { return true };
                    let new = !p.enchants.iter().any(|x| x == e);
                    if new {
                        p.enchants.push(e.to_string());
                        p.news_at = now;
                        name_slots(p);
                    }
                    let (item, price) = (p.row.item.clone(), p.row.price);
                    let lacks = missing(p).map(|m| format!(", fehlt noch: {m}")).unwrap_or_default();
                    format!(
                        "an {item} ({} z){}",
                        zeny(price),
                        if p.window.is_none() {
                            ", bleibt zurückgehalten bis zum Itemfenster"
                        } else if !new {
                            ""
                        } else if !lacks.is_empty() {
                            &lacks
                        } else if p.sent.is_some() {
                            ", geht mit allen Enchants erneut raus"
                        } else {
                            ", geht mit dem Stück raus, wenn sein Itemfenster zu ist"
                        }
                    )
                }
                (Some(_), []) => "nicht zugeordnet: kein Item-Fenster einer Zeile und keine markierte Zeile".to_string(),
                (Some(_), [Cand::Other]) => "nicht zugeordnet: kein Stück Ausrüstung des Shops".to_string(),
                (Some(_), many) => format!("nicht zugeordnet: {} mögliche Stücke", many.len()),
            }
        };
        out.notes.push(format!("Enchant-Fenster: {e}, {to}"));
        true
    }
}

// ---------------------------------------------------------------------------------------
// Watching the Shop Search

/// A row of the Shop Search as an offer to hand on: the search shows the store's title, but no
/// merchant and no map.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchOffer {
    pub kind: StoreKind,
    pub shop: String,
    /// The row (its `lines` left empty: they were those of one read).
    pub row: StoreRow,
}

/// A row of the Shop Search as it is told from the others of its page: its place, shop, item,
/// price and amount.
type SearchPick = (usize, String, String, u64, Option<u32>);

fn search_pick(r: &SearchRow) -> SearchPick {
    (r.index, r.shop.clone(), r.row.item.clone(), r.row.price, r.row.amount)
}

/// A piece of the search's picked row whose item window went with it (see [`SearchWatch`]): the
/// kind and store's title it goes out with, its row of the search, the window's `ItemSeen::sig`
/// and when they went together last, and what is known of it as of a store's [`Piece`] (the
/// window's options and cards, its slots and their enchantments). It goes out only told
/// completely ([`complete`]), as a store's piece.
#[derive(Clone, Debug)]
struct SearchPiece {
    kind: StoreKind,
    shop: String,
    pick: SearchPick,
    sig: String,
    at: f64,
    piece: Piece,
}

impl SearchPiece {
    /// The piece of an offer as [`SearchWatch::tie`] gives it (the row with the window's options
    /// and cards); its slots must be read before it goes out with `slots_needed`.
    fn new(o: &SearchOffer, pick: SearchPick, sig: String, slots_needed: bool, now: f64) -> Self {
        let piece = Piece {
            id: 0,
            row: StoreRow { affixes: Vec::new(), enchants: None, slots: None, lines: Vec::new(), ..o.row.clone() },
            nth: 0,
            crafted: None,
            cut: None,
            bare: false,
            window: Some((o.row.affixes.clone(), o.row.cards.clone())),
            enchants: Vec::new(),
            slots_needed,
            slots: None,
            named: [None; SLOTS],
            hovered: Vec::new(),
            slot_names: None,
            sent: None,
            news_at: now,
            shop: Some(o.shop.clone()),
            merchant: None,
            // A hit of the Shop Search: its store stands elsewhere.
            pos: None,
        };
        SearchPiece { kind: o.kind, shop: o.shop.clone(), pick, sig, at: now, piece }
    }

    /// The offer it goes out as: its row with the window's options and its enchantments.
    fn offer(&self) -> SearchOffer {
        SearchOffer { kind: self.kind, shop: self.shop.clone(), row: piece_row(&self.piece) }
    }
}

/// Pieces of the Shop Search that go nowhere, not told completely (the search closed, or more were
/// looked at than are kept): in the notes and on the market page with what they lacked, as a
/// store's at its end ([`end_session`]).
fn search_held(held: &[SearchPiece], out: &mut Outcome) {
    if held.is_empty() {
        return;
    }
    let text: Vec<String> = held
        .iter()
        .map(|p| {
            let enchants = if p.piece.enchants.is_empty() { String::new() } else { format!(", Enchant {}", p.piece.enchants.join(", ")) };
            format!("{} | {} ({} z{enchants}, {})", p.shop, p.piece.row.item, zeny(p.piece.row.price), missing(&p.piece).unwrap_or_default())
        })
        .collect();
    out.notes.push(format!("verworfen: {} Ausrüstung der Shop-Suche nicht vollständig erkannt: {}", held.len(), text.join(", ")));
    out.unchecked.extend(held.iter().map(|p| Unchecked {
        item: p.piece.row.item.clone(),
        price: p.piece.row.price,
        merchant: None,
        search_shop: Some(p.shop.clone()),
        enchants: p.piece.enchants.clone(),
        missing: missing(&p.piece).unwrap_or_default().to_string(),
    }));
}

/// An item window read while the Shop Search was open.
#[derive(Clone, Debug)]
struct ItemSeen {
    info: ItemInfo,
    /// Its piece, cards and options, which tell it from another item window.
    sig: String,
    /// Where it was read last, its pixels then, and when.
    key: Rect,
    fp: u64,
    at: f64,
    /// Where its description stood in the frame then ([`item_column`]): a frame no panel of which
    /// covers that place shows it closed (see [`ShopWatch::scan`]).
    place: Option<Rect>,
    /// Scans in a row without a panel over that place.
    gone: u32,
    /// What its slots showed then, where the read told every one ([`SlotRead::slots`]), and when
    /// a read showed them last.
    slots: Option<[Slot; SLOTS]>,
    slots_at: f64,
    /// Where its slots' box stood in the frame when a read found it last ([`SlotRead::bar`]).
    bar: Option<(i32, i32, i32)>,
    /// A store's row took it (see `tied_row`), or it shows a forged or brewed piece.
    taken: bool,
    /// The search's row that was picked when it showed first; `None` while that is not known. And
    /// whether the read that showed that row confirmed it by its pixels (see `SearchWatch::tie`).
    pick: Option<SearchPick>,
    pick_sure: bool,
    /// The row on light blue in the scan before it showed first, and whether that was another
    /// than the one picked then (see [`SearchWatch::came_from`]): which row it was opened from is
    /// never known then.
    before: Option<usize>,
    moved: bool,
    /// The panels of the picture it showed first in, with their pixels.
    snap: Vec<(Rect, u64)>,
    /// When it showed first, and that picture small ([`Thumb`]): what stood where then.
    first: f64,
    thumb: Thumb,
}

/// A frame small and grey (every [`THUMB`]th pixel each way), to tell later whether a place of it
/// looked then as it does now.
#[derive(Clone, Debug, Default)]
struct Thumb {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

const THUMB: u32 = 4;

fn grey(p: [u8; 4]) -> u8 {
    ((p[0] as u32 + 2 * p[1] as u32 + p[2] as u32) / 4) as u8
}

fn thumb(frame: &Rgba) -> Thumb {
    let (w, h) = (frame.w / THUMB, frame.h / THUMB);
    let px = (0..h).flat_map(|y| (0..w).map(move |x| grey(frame.px(x * THUMB, y * THUMB)))).collect();
    Thumb { w, h, px }
}

/// Whether the place `a` of `frame` looked otherwise in the frame of `t` (not one in two of its
/// pixels as then): a window there now was not there then. A cursor over a window that stayed
/// changes a few of its pixels only.
fn changed_since(t: &Thumb, frame: &Rgba, a: &Rect) -> bool {
    let (mut n, mut same) = (0u32, 0u32);
    for ty in a.y.div_ceil(THUMB)..((a.y + a.h) / THUMB).min(t.h) {
        for tx in a.x.div_ceil(THUMB)..((a.x + a.w) / THUMB).min(t.w) {
            let (x, y) = (tx * THUMB, ty * THUMB);
            if x >= frame.w || y >= frame.h {
                continue;
            }
            n += 1;
            same += (t.px[(ty * t.w + tx) as usize].abs_diff(grey(frame.px(x, y))) <= 8) as u32;
        }
    }
    n > 0 && same * 2 < n
}

/// Whether two read areas cover each other beyond their margins (see [`read_area`]: 6 px beside
/// and below, the title bar up to 40 px above): two windows apart, a cell between them, overlap
/// less.
fn overlaps(a: &Rect, b: &Rect) -> bool {
    let w = (a.x + a.w).min(b.x + b.w).saturating_sub(a.x.max(b.x));
    let h = (a.y + a.h).min(b.y + b.h).saturating_sub(a.y.max(b.y));
    w > 2 * CELL && h > 2 * CELL
}

/// How long an enchantment's window goes with the store's piece whose item window was matched
/// last (the store's business then, see `ShopWatch::enchant_candidates`), and with the search's.
const SEARCH_ENCHANT_SECS: f64 = 60.0;

/// How long the item window read last goes with the search's picked row, and how many item
/// windows are remembered.
const SEARCH_TIE_SECS: f64 = 60.0;
const ITEMS_SEEN: usize = 16;
/// The scans whose row on light blue is remembered (see [`SearchWatch::hovered`]).
const HOVERS: usize = 16;
/// How long an offer of the search counts as handed on (the server keeps one per hour).
const SEARCH_SENT_SECS: f64 = 3600.0;

/// The Shop Search (the game's search through all stores) being looked at. Its rows go out as
/// offers of the store named in the row, with no merchant and no map ([`SearchOffer`]): only rows
/// whose pixels confirm them ([`search_row_sure`]), the store's title letter by letter too
/// ([`search_shop_sure`]), and only when the radio buttons say whether it lists vending shops or
/// buying stores ([`search_kind`]). A store lists a stackable item once: two rows of one item at
/// one price under titles that read alike (or one of them not read for sure) are two stores the
/// server would take for one, and neither goes out.
///
/// A piece of equipment differs from the next one of its name by its options and enchantments,
/// which only its item window shows: such a row goes out only with the item window of the picked
/// row, never alone. The item window read last goes with the picked row when it is the same piece
/// (item and refine) and it showed first while that row was picked: an item window still open
/// from the row picked before is not the new row's. A click on a row opens its window at once (or
/// closes the one open), and the light blue follows the mouse: the row picked when the window
/// showed first counts only where the mouse was on it (or on one alike) in the scan before the
/// window appeared too. A window closed and opened again, or put in the place of the open one
/// with other pictures in its slots, shows first anew, alike as it may be. Where the search changed
/// when the item window showed first (a cursor over it), the picked row is told by the light blue
/// of the picture then; where the search had not been read yet, by an earlier picture of the
/// search that looks as it does now. The piece goes out only told completely, as a store's
/// ([`complete`]): its item window read, the four slots under it read ([`read_slots`]) and every
/// slot that shows an enchantment's picture named, by the slot's tooltip, an enchantment's window
/// whose picture the slot shows, or a picture only one enchantment has. Without the client's
/// pictures (or with [`ShopWatch::slots_off`]) the item window alone tells it, and it goes out again
/// with each enchantment more. The enchantments' windows opened from its slots count only when they
/// showed first after the piece's item window did: where it stands, the picture then showed
/// something else and no window, and no window of that enchantment was read before. One already
/// open then (left open from another row's piece, of no known piece on the first look, or one
/// with the search on a light ground) is no piece's, however often it is read again. Pieces not
/// told completely go nowhere when the search closes; the market page names them
/// ([`Unchecked`]).
#[derive(Debug, Default)]
pub struct SearchWatch {
    /// Whether an item is equipment; default as the game's client describes it ([`described_gear`]).
    pub gear: Option<fn(&str) -> Option<bool>>,
    /// Where the search was read last (the panel's area), its pixels then, what it lists.
    key: Option<Rect>,
    fp: u64,
    kind: Option<StoreKind>,
    head: (f32, f32),
    rows: Vec<SearchRow>,
    /// The rows the pixels confirmed, those whose store's title they gave letter by letter, and
    /// the picked one (in `rows`).
    sure: Vec<bool>,
    titled: Vec<bool>,
    picked: Option<usize>,
    /// The picked row of the last read where the pixels did not confirm it: whether its price
    /// stands in the price font in its place, and the picture of its item (see
    /// [`SearchWatch::tie`]).
    unsure_pick: Option<(bool, Rgba)>,
    /// The rows of the page its reads confirmed, and where its column head stood in the frame
    /// (see [`merged_page`]): a row the game's tooltip covers now, from a read before.
    page: Vec<SearchRow>,
    page_at: (f32, f32),
    /// The page's rows by their place, each with its store's title and its price where a read of
    /// the page gave them from the pixels, its rows read and those whose item no read named
    /// ([`SearchScan::partial`]) alike (see [`SearchWatch::opened_from`]): a title the cursor or the
    /// game's tooltip covers in one read stands in the read before.
    partial: Vec<Option<(Option<String>, Option<u64>)>>,
    /// The picked row of the last read where no read showed its item (see [`covered_row`]).
    covered: Option<Covered>,
    /// Offers handed on and when.
    sent: Vec<(SearchOffer, f64)>,
    seen: Vec<ItemSeen>,
    /// The item window read last (its `sig`).
    last_item: Option<String>,
    /// The pieces of the search's rows whose item window went with them (at most
    /// [`ITEMS_SEEN`], see [`SearchPiece`]), and the one of the item window read last, while it
    /// goes with the picked row (its row): enchantments' windows add to that.
    pieces: Vec<SearchPiece>,
    last_piece: Option<SearchPick>,
    /// The enchantments' windows read: the enchantment, when it was read first and last.
    enchants: Vec<(String, f64, f64)>,
    /// Scans in a row without the search's window.
    gone: u32,
    /// The row on light blue in the frames of the last scans (`None`: none told, the mouse
    /// elsewhere or the game's tooltip over the row), where the search was there. The light blue
    /// follows the mouse (and stays on the last row it crossed), and a click on a row opens its
    /// item window at once (or closes the one open): the row picked when the window shows first
    /// is the one clicked where the mouse was on it in the scan before the window appeared too.
    /// With each, whether the game's tooltip of a row stood over its store and item columns
    /// ([`search_tip`]): the mouse was over its rows then.
    hovered: Vec<(f64, Option<usize>, bool)>,
}

impl SearchWatch {
    /// The piece of the item window read last (see [`SearchWatch::last_piece`]).
    fn last(&self) -> Option<usize> {
        let pick = self.last_piece.as_ref()?;
        self.pieces.iter().position(|p| &p.pick == pick)
    }

    /// The row on light blue in `frame` (see [`SearchWatch::hovered`]), where the search was read
    /// before: it stays where it was.
    fn hover(&mut self, frame: &Rgba, now: f64) {
        let Some(k) = self.key else {
            self.hovered.clear();
            return;
        };
        if self.hovered.len() >= HOVERS {
            self.hovered.remove(0);
        }
        let crop = frame.crop(k.x as i32, k.y as i32, k.w, k.h);
        self.hovered.push((now, search_picked(&crop, self.head), search_tip(&crop, self.head)));
    }

    /// Whether the mouse was over the search's rows when an item window appeared at `at`: the
    /// game's tooltip of a row in the frame it appeared in or in the scan before (see
    /// [`search_tip`]).
    fn over_rows(&self, at: f64) -> bool {
        let then = self.hovered.iter().rposition(|(t, _, _)| *t <= at);
        then.is_some_and(|k| self.hovered[k].2 || (k > 0 && self.hovered[k - 1].2))
    }

    /// The row on light blue in the last scan before `at`, where one was told then.
    fn hovered_before(&self, at: f64) -> Option<usize> {
        self.hovered.iter().rev().find(|(t, _, _)| *t < at)?.1
    }

    /// `before` (the row the mouse was on in the scan before an item window showed first) where
    /// it is another than the row `pick` picked then, not one alike (the same store, item, cards,
    /// amount and price): the window may be that row's, or one's on the mouse's way between.
    fn came_from(&self, before: Option<usize>, pick: &SearchPick) -> Option<usize> {
        let before = before?;
        let alike = self.row_at(before).is_some_and(|r| r.shop == pick.1 && r.row.item == pick.2 && r.row.price == pick.3 && r.row.amount == pick.4 && self.row_at(pick.0).is_some_and(|p| p.row.cards == r.row.cards));
        (before != pick.0 && !alike).then_some(before)
    }

    /// The row at place `k` of the page as read for sure, by the last read or the reads before.
    fn row_at(&self, k: usize) -> Option<&SearchRow> {
        self.rows.iter().zip(&self.sure).find(|(r, &sure)| sure && r.index == k).map(|(r, _)| r).or_else(|| self.page.iter().find(|r| r.index == k))
    }

    /// The row a store window with the client's title alone ([`TitleRead::alone`]) that appeared
    /// at `at` showing `rows` was opened from: a click on a row of the search opens its store from
    /// afar, its merchant unknown to the client. The window comes with the server's answer, and
    /// the mouse has moved on by then (Mafioso's click on "Stuff", 18.10.2026 00:47:04, the
    /// store's window showed with "good price" on light blue). The store is the one of the
    /// page's rows read for sure whose item at its price the window lists: one store's title
    /// alone, else the one of the row the mouse was on in the scan before the window appeared.
    /// Where no row read for sure fits, the one store of every row of the page
    /// ([`SearchWatch::partial`]: read or not, each with its store's title from the pixels), when
    /// the window lists a price of one of them (`prices`: its rows', its forged pieces' and those
    /// of its rows no read named); nothing while a row of the page shows no title in any read of
    /// it (its store may be the one opened): Mafioso opened "Steel, Opal, ST..." from its three
    /// forged Stunners at 2,000,000 and 3,000,000 z, whose names the column cut (4.11.2026
    /// 20:33:17), and the window's Cursed Ruby, Opal, Elemental Converters and Exchange Stones
    /// waited for a merchant and went nowhere, in four visits on 3. and 4.11.2026.
    fn opened_from(&self, at: f64, rows: &[StoreRow], prices: &[u64]) -> Option<String> {
        let fits = |r: &&SearchRow| rows.iter().any(|o| same_piece(&o.item, &r.row.item) && o.price == r.row.price);
        let page: Vec<&SearchRow> = self.rows.iter().zip(&self.sure).filter(|(_, &sure)| sure).map(|(r, _)| r).chain(self.page.iter()).filter(fits).collect();
        if let Some(first) = page.first() {
            if page.iter().all(|r| r.shop == first.shop) {
                return Some(first.shop.clone());
            }
            let clicked = self.row_at(self.hovered_before(at)?)?;
            return page.into_iter().find(|r| r.shop == clicked.shop).map(|r| r.shop.clone());
        }
        let mut shops: Vec<&str> = Vec::new();
        let mut listed = false;
        for (title, price) in self.partial.iter().flatten() {
            shops.push(title.as_deref()?);
            listed |= price.is_some_and(|p| prices.contains(&p));
        }
        let first = *shops.first()?;
        (listed && shops.iter().all(|s| *s == first)).then(|| first.to_string())
    }

    /// Whether a scan showed the search's window (`there`): after [`GONE_SCANS`] scans in a row
    /// without it, the search is closed, and its pieces not told completely go nowhere.
    fn watch(&mut self, there: bool, out: &mut Outcome) {
        if self.key.is_none() {
            return;
        }
        self.gone = if there { 0 } else { self.gone + 1 };
        if self.gone >= GONE_SCANS {
            let held: Vec<SearchPiece> = std::mem::take(&mut self.pieces).into_iter().filter(|p| !complete(&p.piece)).collect();
            search_held(&held, out);
            (self.key, self.picked, self.last_piece, self.gone) = (None, None, None, 0);
            self.page.clear();
            self.partial.clear();
            self.covered = None;
        }
    }

    /// The offer of the search's picked row with the item window read last, when they go together
    /// (see [`SearchWatch`]): the window's options and the cards of its title.
    fn tie(&self, now: f64, gear: fn(&str) -> Option<bool>) -> Option<(SearchOffer, SearchPick, String)> {
        let sig = self.last_item.as_ref()?;
        let x = self.seen.iter().find(|x| &x.sig == sig)?;
        let kind = self.kind?;
        let Some(i) = self.picked else {
            // This read shows no picked row: the game's tooltip of the row just clicked lies over
            // its light blue (Jaypie's Archeologist's Shoes of "Craporium: Card..." for 320.000 z,
            // 17.10.2026 12:26:35, read picked and sure 0.15 s before its item window showed, never
            // again after; five of his windows so). The row picked when the window showed first,
            // as the read then confirmed it by its pixels: its store, item, price and amount.
            let pick = x.pick.clone().filter(|_| x.pick_sure)?;
            let (index, shop, item, price, amount) = pick.clone();
            let r = SearchRow { shop: shop.clone(), titled: true, row: StoreRow { item, price, amount, lines: Vec::new(), affixes: Vec::new(), cards: Vec::new(), enchants: None, slots: None }, index, name: String::new(), named: false, pictured: false };
            let ok = !x.taken && now - x.at <= SEARCH_TIE_SECS && same_piece(&r.row.item, &x.info.item) && search_gear(&r, gear) != Some(false);
            let row = StoreRow { lines: Vec::new(), ..with_window(r.row, &x.info) };
            return ok.then(|| (SearchOffer { kind, shop, row }, pick, sig.clone()));
        };
        let r = &self.rows[i];
        let pick = search_pick(r);
        // A picked row its pixels did not confirm (the cursor rests on the row just clicked, over
        // its item's name: Jaypie's "B> +9 Hood/M... | Nordium Plate" for 4.000.000 z, 17.10.2026
        // 13:00:21, and most item windows he opened from the search that day): its store's title
        // read letter by letter, its price in the price font, and its picture the window's item.
        // The item is the window's then, not the name read under the cursor.
        let by_picture = !self.sure[i]
            && x.info.maker.is_none()
            && self.titled.get(i) == Some(&true)
            && self.unsure_pick.as_ref().is_some_and(|(priced, icon)| *priced && search_icon_item(icon, (2.0 - SEARCH_ICON_X, 2.0 - SEARCH_ROW0), 0, &[x.info.item.as_str()]).is_some());
        let base = if by_picture { StoreRow { item: x.info.item.clone(), cards: x.info.cards.clone(), ..r.row.clone() } } else { r.row.clone() };
        let ok = !x.taken
            && now - x.at <= SEARCH_TIE_SECS
            && x.pick.as_ref() == Some(&pick)
            && (self.sure[i] && same_piece(&r.row.item, &x.info.item) || by_picture)
            && search_gear(&SearchRow { row: base.clone(), ..r.clone() }, gear) != Some(false);
        let row = StoreRow { lines: Vec::new(), ..with_window(base, &x.info) };
        ok.then(|| (SearchOffer { kind, shop: r.shop.clone(), row }, pick, sig.clone()))
    }

    /// The offer of the row the item window read last was opened from (see [`ItemSeen::pick`]),
    /// whatever row is on light blue now: it follows the mouse, which goes over the rows below
    /// on its way to the window's slots where the window lies over the search, and stays on the
    /// last row it crossed (Mafioso's rings, 18.10.2026 10:51: "Sub Rings & Nor..." opened, its
    /// slot's tooltip "STR +1" read while HighEquip was on light blue, and not taken). Only a row
    /// the pixels confirmed then, of the window's piece; the window is that row's while it
    /// stays open (a closed or swapped one is another, see `ShopWatch::scan`).
    fn tie_opened(&self, now: f64, gear: fn(&str) -> Option<bool>) -> Option<(SearchOffer, SearchPick, String)> {
        let sig = self.last_item.as_ref()?;
        let x = self.seen.iter().find(|x| &x.sig == sig)?;
        let kind = self.kind?;
        let pick = x.pick.clone().filter(|_| x.pick_sure)?;
        let (index, shop, item, price, amount) = pick.clone();
        let r = SearchRow { shop: shop.clone(), titled: true, row: StoreRow { item, price, amount, lines: Vec::new(), affixes: Vec::new(), cards: Vec::new(), enchants: None, slots: None }, index, name: String::new(), named: false, pictured: false };
        let ok = !x.taken && now - x.at <= SEARCH_TIE_SECS && same_piece(&r.row.item, &x.info.item) && search_gear(&r, gear) != Some(false);
        let row = StoreRow { lines: Vec::new(), ..with_window(r.row, &x.info) };
        ok.then(|| (SearchOffer { kind, shop, row }, pick, sig.clone()))
    }

    /// [`SearchWatch::tie`] where the search changed since it was read (the mouse moved over it):
    /// the row picked now as [`SearchWatch::picked_in`] tells it from the frame.
    fn tie_moved(&self, r: &SearchRow, now: f64, gear: fn(&str) -> Option<bool>) -> Option<(SearchOffer, SearchPick, String)> {
        let sig = self.last_item.as_ref()?;
        let x = self.seen.iter().find(|x| &x.sig == sig)?;
        let kind = self.kind?;
        let pick = search_pick(r);
        let ok = !x.taken && now - x.at <= SEARCH_TIE_SECS && x.pick.as_ref() == Some(&pick) && same_piece(&r.row.item, &x.info.item) && search_gear(r, gear) != Some(false);
        let row = StoreRow { lines: Vec::new(), ..with_window(r.row.clone(), &x.info) };
        ok.then(|| (SearchOffer { kind, shop: r.shop.clone(), row }, pick, sig.clone()))
    }

    /// The row picked in `frame` where the search changed since it was read: the row on light
    /// blue now where the search was read, a row the reads of its page confirmed, whose price the
    /// pixels show there now. The mouse rests on the search while the item window opens, and the
    /// game's tooltip moves with it: Jaypie's search changed between nearly every two scans
    /// (17.10.2026 14:42:58), so a piece whose row had to be read in the same picture as its item
    /// window (for its slots too) went nowhere.
    fn picked_in(&self, frame: &Rgba) -> Option<SearchRow> {
        let k = self.key?;
        let crop = frame.crop(k.x as i32, k.y as i32, k.w, k.h);
        let index = search_picked(&crop, self.head)?;
        let row = self.rows.iter().zip(&self.sure).find(|(r, &sure)| sure && r.index == index).map(|(r, _)| r).or_else(|| self.page.iter().find(|r| r.index == index))?;
        (search_pixel_price(&crop, self.head, index, &mut None) == Some(row.row.price)).then(|| row.clone())
    }
}

/// The panels of a picture (those the scan found, see [`with_flat_panels`]) and their pixels, to
/// compare with later.
fn panel_prints(frame: &Rgba, panels: &[Panel]) -> Vec<(Rect, u64)> {
    panels.iter().filter_map(|p| read_area(frame, p)).map(|a| (a, frame.crop(a.x as i32, a.y as i32, a.w, a.h).fingerprint())).collect()
}

/// A read of the Shop Search's page (`rows`, which of them are `sure` and `titled`) with the rows
/// the reads of the same page before confirmed (`page`) where this read confirms none: a click on
/// a row leaves the mouse on it, and the game's tooltip of the row under the mouse lies over the
/// row's item ("Hill Patrol Boots [1]"), so the row whose item window opens is the one not read
/// then (Jaypie's ten item windows of +7 Hill Patrol Boots and Guard's Boots, 17.10.2026 12:09:
/// none went with a row). Only while the page is the same ([`PageIs::Same`]): every row both
/// confirm is the same in both (the same store, item, cards, amount and price at the same place),
/// or, where this read confirms none of them, the prices the pixels show (`priced`, by place)
/// are those of the page's rows there, at least one of them: another page or another search
/// shows other rows. Jaypie's clicks (17.10.2026 14:42:57) left the cursor on the picked row's
/// title and the tooltip on the row above for every read until the item window opened; with no
/// row confirmed then, the page was forgotten and no item window went with a row. Returns the
/// rows by their place, which are sure, which titled, how many came from the reads before, and
/// what this read says of the page.
fn merged_page(page: &[SearchRow], rows: &[SearchRow], sure: &[bool], titled: &[bool], priced: &[Option<u64>]) -> (Vec<SearchRow>, Vec<bool>, Vec<bool>, usize, PageIs) {
    let same = |a: &SearchRow, b: &SearchRow| a.shop == b.shop && a.row.item == b.row.item && a.row.cards == b.row.cards && a.row.amount == b.row.amount && a.row.price == b.row.price;
    let both: Vec<(&SearchRow, &SearchRow)> = rows.iter().zip(sure).filter(|(_, &k)| k).filter_map(|(r, _)| page.iter().find(|p| p.index == r.index).map(|p| (r, p))).collect();
    let prices: Vec<bool> = page.iter().filter_map(|p| priced.get(p.index).copied().flatten().map(|v| v == p.row.price)).collect();
    let is = if both.iter().any(|(r, p)| !same(r, p)) || prices.contains(&false) {
        PageIs::Other
    } else if !both.is_empty() || !prices.is_empty() {
        PageIs::Same
    } else {
        PageIs::Unknown
    };
    let mut out: Vec<(SearchRow, bool, bool)> = rows.iter().zip(sure).zip(titled).map(|((r, &k), &t)| (r.clone(), k, t)).collect();
    let mut carried = 0;
    if is == PageIs::Same {
        for p in page {
            // Its lines were another read's.
            let before = (SearchRow { row: StoreRow { lines: Vec::new(), ..p.row.clone() }, ..p.clone() }, true, true);
            match out.iter_mut().find(|(r, _, _)| r.index == p.index) {
                Some((_, true, _)) => continue,
                Some(x) => *x = before,
                None => out.push(before),
            }
            carried += 1;
        }
        out.sort_by_key(|(r, _, _)| r.index);
    }
    let (mut r, mut k, mut t) = (Vec::new(), Vec::new(), Vec::new());
    for (row, sure, titled) in out {
        r.push(row);
        k.push(sure);
        t.push(titled);
    }
    (r, k, t, carried, is)
}

/// What a read of the Shop Search says of the page the reads before confirmed (see
/// [`merged_page`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageIs {
    Same,
    /// A row or a price at a place of the page's rows is another one.
    Other,
    /// Nothing at the page's rows' places read: the cursor and the tooltip over the rows, the
    /// prices too.
    Unknown,
}

/// The Shop Search's picked row whose item no read showed: the game's tooltip lay over it from the
/// first read of its page on (Jaypie's "Nordfeld and stuff" on page 15, 17.10.2026 12:09:06). Its store, amount and price stand beside the
/// tooltip; the item is the one of the item window opened from it, where the row's picture shows
/// that item ([`Covered::row_of`]).
#[derive(Clone, Debug)]
struct Covered {
    index: usize,
    shop: String,
    /// Not read where the tooltip covers it too: a piece of equipment is one.
    amount: Option<u32>,
    price: u64,
    /// The row's picture of its item ([`SEARCH_ICON_X`]) with two pixels around it.
    icon: Rgba,
}

impl Covered {
    /// The row as the item window `i` tells its item: where the row's picture is that item's
    /// ([`search_icon_item`]: pixel for pixel, a step of colour aside). Not a forged or brewed piece's window: the rows
    /// hold plain pieces. An amount not read is one for a piece of equipment (`gear`, see
    /// [`SearchWatch::gear`]), which never stacks.
    fn row_of(&self, i: &ItemInfo, gear: fn(&str) -> Option<bool>) -> Option<SearchRow> {
        if i.maker.is_some() {
            return None;
        }
        let amount = self.amount.or_else(|| (gear(&i.item) == Some(true)).then_some(1))?;
        search_icon_item(&self.icon, (2.0 - SEARCH_ICON_X, 2.0 - SEARCH_ROW0), 0, &[i.item.as_str()])?;
        let name = std::iter::once(i.item.clone()).chain(i.cards.iter().cloned()).collect::<Vec<_>>().join(" ");
        Some(SearchRow {
            shop: self.shop.clone(),
            titled: true,
            row: StoreRow { item: i.item.clone(), price: self.price, amount: Some(amount), lines: Vec::new(), affixes: Vec::new(), cards: i.cards.clone(), enchants: None, slots: None },
            index: self.index,
            name,
            named: false,
            pictured: true,
        })
    }
}

/// The Shop Search's row `index` in a read (`crop`, its `lines`, `head`: where its column head is,
/// `prices`: those its pixels show) whose item no read showed (see [`Covered`]): its store's title
/// letter by letter from the pixels ([`search_cell`]), its price from the pixels
/// ([`search_pixel_price`]), its amount from the pixels or, where they do not give it, as the OCR
/// read it in its column, and its item's picture. `None` where any of them is not read so.
fn covered_row(crop: &Rgba, lines: &[TextLine], head: (f32, f32), index: usize, prices: &[PriceCell]) -> Option<Covered> {
    let (hx, hy) = head;
    let shop = search_cell(crop, head, index, 0)?;
    let price = search_pixel_price(crop, head, index, &mut Some(prices.to_vec()))?;
    let top = hy + SEARCH_ROW0 + SEARCH_ROW_H * index as f32;
    let read = search_cell(crop, head, index, 2).or_else(|| {
        let (x0, x1) = (hx + SEARCH_BORDERS[2] - 2.0, hx + SEARCH_BORDERS[3] + 2.0);
        let mut amounts = lines.iter().filter(|l| {
            let cy = l.y + l.h / 2.0;
            cy >= top && cy < top + SEARCH_ROW_H && l.x >= x0 && l.x + l.w <= x1
        });
        let one = amounts.next()?;
        amounts.next().is_none().then(|| mend_digits(&one.text))
    });
    let amount = match read {
        Some(t) => Some(t.trim().parse::<u32>().ok().filter(|a| (1..=MAX_AMOUNT).contains(a))?),
        None => None,
    };
    Some(Covered { index, shop, amount, price, icon: search_row_icon(crop, head, index)? })
}

impl ShopWatch {
    /// The Shop Search in the read of the panel at `area` (`crop`, `fp` its pixels, `appeared`
    /// when it first showed so): its rows (what is no equipment goes out), an item window that
    /// goes with its picked row and what its slots show (`slot_read`), the enchantments that go
    /// with that (see [`SearchWatch`]). After
    /// the store's own reading of the same read: an item window a store's row took is not the
    /// search's, nor an enchantment that went with it.
    #[allow(clippy::too_many_arguments)]
    fn search_read(
        &mut self,
        frame: &Rgba,
        panels: &[Panel],
        area: Rect,
        crop: &Rgba,
        fp: u64,
        now: f64,
        appeared: f64,
        lines: &[TextLine],
        prices: &[PriceCell],
        info: Option<&ItemInfo>,
        slot_read: Option<&SlotRead>,
        db: &mut Prices,
        out: &mut Outcome,
    ) {
        let read = parse_search_pictured(crop, lines, db);
        let enchant = parse_enchant_window(lines);
        if read.is_none() && enchant.is_none() && info.is_none() && self.search.key.is_none() {
            return;
        }
        // The search is read again as soon as it changes (an enchantment's window is not: what
        // changes in one left open is mostly a cursor crossing it).
        if read.is_some() {
            if let Some(l) = self.looks.iter_mut().find(|l| l.key == area) {
                l.store = true;
            }
        }
        // An item window that is a store's (its piece, or a row of it) is not the search's. The
        // store's rows tell only while the frame shows them as read.
        let fresh_store = self.session.as_ref().is_some_and(|ss| ss.content_fp.is_some() && parts_fp(frame, &ss.content) == ss.content_fp);
        let taken = info.is_some_and(|i| i.maker.is_some() || self.session.as_ref().is_some_and(|ss| window_piece(ss, i, fresh_store).is_some() || tied_row(ss, i, fresh_store).is_some()));
        // An enchantment's window is the store's business while a piece of it got its item window
        // or an enchantment lately.
        let store_enchant = self.session.as_ref().is_some_and(|ss| ss.pieces.iter().any(|p| p.window.is_some() && now - p.news_at <= SEARCH_ENCHANT_SECS));
        let gear = self.search.gear.unwrap_or(described_gear);
        // Its pieces go out only with their slots read, where the client's pictures are there.
        let slots_needed = !self.slots_off && enchant_pictures().is_some();
        let tips_off = self.tips_off;
        let s = &mut self.search;
        s.sent.retain(|(_, at)| now - at < SEARCH_SENT_SECS);
        let mut ready: Vec<SearchOffer> = Vec::new();
        if let Some(scan) = &read {
            s.key = Some(area);
            s.gone = 0;
            s.fp = fp;
            s.kind = search_kind(crop, scan.head);
            s.head = scan.head;
            // Sure: the row by its pixels, and its store's title letter by letter.
            let titled: Vec<bool> = scan.rows.iter().map(|r| search_shop_sure(crop, scan, r)).collect();
            let sure: Vec<bool> = scan.rows.iter().zip(&titled).map(|(r, &t)| t && search_row_sure(crop, lines, scan, r, prices)).collect();
            // Rows covered now (the tooltip of the row under the mouse, which is the row just
            // clicked) as the reads before showed them, while the page is the same.
            let at = (area.x as f32 + scan.head.0, area.y as f32 + scan.head.1);
            let same_page = (s.page_at.0 - at.0).abs() <= 1.0 && (s.page_at.1 - at.1).abs() <= 1.0;
            let mut cells = Some(prices.to_vec());
            let priced: Vec<Option<u64>> = (0..SEARCH_ROWS).map(|k| search_pixel_price(crop, scan.head, k, &mut cells)).collect();
            let (rows, sure, titled, carried, is) = merged_page(if same_page { &s.page } else { &[] }, &scan.rows, &sure, &titled, &priced);
            // A read that confirms nothing of the page (no row sure, no price seen) keeps it for
            // the next read.
            if !(same_page && is == PageIs::Unknown && !sure.contains(&true)) {
                s.page = rows.iter().zip(&sure).filter(|(_, &k)| k).map(|(r, _)| r.clone()).collect();
            }
            // The page's rows by place for `opened_from`: what this read shows of each, and what
            // the reads before showed where this one shows nothing (the cursor or the tooltip over
            // a title); another page (another place, a title or price that differs at a place)
            // starts over.
            let mut now: Vec<Option<(Option<String>, Option<u64>)>> = vec![None; SEARCH_ROWS];
            for (k, title, price) in &scan.partial {
                now[*k] = Some((title.clone(), *price));
            }
            for (r, &t) in rows.iter().zip(&titled) {
                if let Some(x) = now.get_mut(r.index) {
                    *x = Some((t.then(|| r.shop.clone()), Some(r.row.price)));
                }
            }
            let other = !same_page
                || is == PageIs::Other
                || s.partial.len() != SEARCH_ROWS
                || s.partial.iter().zip(&now).any(|(old, new)| match (old, new) {
                    (Some((ot, op)), Some((nt, np))) => (ot.is_some() && nt.is_some() && ot != nt) || (op.is_some() && np.is_some() && op != np),
                    _ => false,
                });
            if other {
                s.partial = now;
            } else {
                for (old, new) in s.partial.iter_mut().zip(now) {
                    match (old.as_mut(), new) {
                        (Some((ot, op)), Some((nt, np))) => {
                            if nt.is_some() {
                                *ot = nt;
                            }
                            if np.is_some() {
                                *op = np;
                            }
                        }
                        (None, Some(n)) => *old = Some(n),
                        _ => {}
                    }
                }
            }
            s.page_at = at;
            s.sure = sure;
            s.titled = titled.clone();
            s.rows = rows;
            let picked = search_picked(crop, scan.head);
            s.picked = picked.and_then(|k| s.rows.iter().position(|r| r.index == k));
            s.unsure_pick = s.picked.filter(|&i| !s.sure[i]).and_then(|i| {
                let r = &s.rows[i];
                Some((search_row_priced(scan.head, r, prices), search_row_icon(crop, scan.head, r.index)?))
            });
            s.covered = picked.filter(|_| s.picked.is_none()).and_then(|k| covered_row(crop, lines, scan.head, k, prices));
            // Item windows that showed first before the search was read, in a picture where the
            // search looked as it does now: the row picked then is this one, unless the mouse
            // came from another row then (see `SearchWatch::came_from`).
            let pick = s.picked.map(|i| search_pick(&s.rows[i]));
            let pick_sure = s.picked.is_some_and(|i| s.sure[i]);
            let came: Vec<bool> = s.seen.iter().map(|x| pick.as_ref().is_some_and(|p| s.came_from(x.before, p).is_some() || (!tips_off && !s.over_rows(x.first)))).collect();
            for (x, came) in s.seen.iter_mut().zip(came).filter(|(x, _)| x.pick.is_none() && !x.moved) {
                if x.snap.iter().any(|(r, f)| same_place(r, &area) && *f == fp) {
                    if came {
                        x.moved = true;
                        continue;
                    }
                    x.pick = pick.clone();
                    x.pick_sure = pick_sure;
                }
            }
            // Another row picked: an enchantment's window is no longer the last piece's for sure.
            if s.last_piece.is_some() && s.last_piece != pick {
                s.last_piece = None;
            }
            // What is no equipment needs no item window. A store lists a stackable item once (its
            // cart stacks it): another row of the same item at the same price under a title that
            // reads alike, or under one not read for sure, is another store of that title, and
            // the server would make the two one store; neither goes out.
            let alike = |a: &str, b: &str| fold(a).replace(' ', "") == fold(b).replace(' ', "");
            let (mut held, mut unsure, mut twins) = (0, 0, 0);
            for (i, r) in s.rows.iter().enumerate() {
                if !s.sure[i] {
                    unsure += 1;
                    continue;
                }
                if search_gear(r, gear) != Some(false) {
                    held += 1;
                    continue;
                }
                let Some(kind) = s.kind else { continue };
                // Gear never stacks: a store lists each piece in a row of its own, and rows alike
                // under one title are its pieces, one offer with their number (three Subjugation
                // Team's Armor at 150,000 z in "Evil, Siege, Sub,...", 17.10.2026 14:51: as twins
                // none went out).
                if crate::gear::is_gear(&r.row.item) {
                    let pieces: Vec<usize> = (0..s.rows.len())
                        .filter(|&j| s.sure[j] && s.rows[j].row.item == r.row.item && s.rows[j].row.price == r.row.price && s.rows[j].row.cards == r.row.cards && alike(&s.rows[j].shop, &r.shop))
                        .collect();
                    if pieces.first() == Some(&i) {
                        let amount = pieces.iter().map(|&j| s.rows[j].row.amount.unwrap_or(1)).sum();
                        ready.push(SearchOffer { kind, shop: r.shop.clone(), row: StoreRow { lines: Vec::new(), affixes: Vec::new(), enchants: None, slots: None, amount: Some(amount), ..r.row.clone() } });
                    }
                    continue;
                }
                let twin = s.rows.iter().enumerate().any(|(j, o)| j != i && o.row.item == r.row.item && o.row.price == r.row.price && o.row.cards == r.row.cards && (!titled[j] || alike(&o.shop, &r.shop)));
                if twin {
                    twins += 1;
                    continue;
                }
                ready.push(SearchOffer { kind, shop: r.shop.clone(), row: StoreRow { lines: Vec::new(), affixes: Vec::new(), enchants: None, slots: None, ..r.row.clone() } });
            }
            out.notes.push(format!(
                "Shop-Suche ({}): {} Zeilen gelesen ({} Ladentitel und {} Itemnamen aus den Pixeln, {} Items am Itembild erkannt), {} nicht sicher (davon {} der Ladentitel), {} unlesbar, {} Ausrüstung wartet aufs Item-Fenster, {} zweimal mit gleichem Titel, Item und Preis zurückgehalten{}{}",
                match s.kind {
                    Some(StoreKind::Vending) => "Verkauf",
                    Some(StoreKind::Buying) => "Ankauf",
                    None => "Art nicht erkannt, nichts gesendet",
                },
                s.rows.len(),
                s.rows.iter().filter(|r| r.titled).count(),
                s.rows.iter().filter(|r| r.named).count(),
                s.rows.iter().filter(|r| r.pictured).count(),
                unsure,
                titled.iter().filter(|t| !**t).count(),
                scan.skipped,
                held,
                twins,
                if carried > 0 { format!(", {carried} verdeckte Zeilen vom Lesen davor") } else { String::new() },
                s.picked.map(|i| format!(", markiert: {} | {} für {} z", s.rows[i].shop, s.rows[i].row.item, zeny(s.rows[i].row.price))).unwrap_or_default()
            ));
        }
        // An item window over the search closed: the search's panel stays where it was, but its
        // read shows no item window where the window stood (Mafioso's rings at 10:51, 18.10.2026,
        // the client puts their windows over the search: every next ring's window was taken for
        // the first one's, and went with no row).
        // Not where its slots' box still stands: the cursor or the game's tooltip of a row over the
        // window's description leaves no line of it to the OCR (Mafioso's ring of "Cheap Rings
        // an..." for 699.999 z, 18.10.2026 14:25:26: its window taken for closed, the same one
        // for one opened anew a scan later while the mouse went from row to row, and its ring
        // went with no row).
        if read.is_some() && info.is_none() && item_types(lines).is_empty() {
            s.seen.retain(|x| x.place.is_none_or(|p| !covers(&area, &p)) || x.bar.is_some_and(|(xl, yt, _)| box_borders(frame, xl, yt)));
            if s.last_item.as_ref().is_some_and(|sig| !s.seen.iter().any(|x| &x.sig == sig)) {
                (s.last_item, s.last_piece) = (None, None);
            }
        }
        // The search as read is still what the picture shows.
        let current = read.is_some() || s.key.is_some_and(|k| frame.crop(k.x as i32, k.y as i32, k.w, k.h).fingerprint() == s.fp);
        if let Some(i) = info {
            let sig = format!("{}|{}|{}", i.item, i.cards.join(", "), i.affixes.join(" | "));
            // The picked row under the game's tooltip, as the search was read, when the window
            // shows first: the window's item, where the row's picture shows that item.
            if current && s.picked.is_none() && !s.seen.iter().any(|x| x.sig == sig) {
                if let Some(r) = s.covered.as_ref().and_then(|c| c.row_of(i, gear)) {
                    out.notes.push(format!("Shop-Suche: markierte Zeile unter dem Hinweis der Maus, das Item vom Item-Fenster und vom Itembild: {} | {} für {} z", r.shop, r.row.item, zeny(r.row.price)));
                    s.rows.push(r);
                    s.sure.push(true);
                    s.picked = Some(s.rows.len() - 1);
                }
            }
            let place = item_column(lines, &i.anchor, &area);
            let slots = slot_read.and_then(|r| r.slots);
            let bar = slot_read.map(|r| (r.bar.0 + area.x as i32, r.bar.1 + area.y as i32, r.bar.2 + area.x as i32));
            // Items without options look alike in their windows but for their slots: a click on
            // another row puts that row's window in the place of the open one without closing it,
            // and where its slots show other pictures, that is another piece's window, which shows
            // first now (Subjugation Team's Rings in the search, 17.10.2026 22:47: every ring's
            // window went with the row picked when the first ring's showed, and none went out).
            let mut swapped = None;
            if let Some(k) = s.seen.iter().position(|x| x.sig == sig && slots.is_some_and(|now| x.slots.is_some_and(|then| slots_conflict(&then, &now)))) {
                let old = s.seen.remove(k);
                swapped = Some((old.slots_at, old.pick.filter(|_| old.pick_sure)));
                s.last_piece = None;
            }
            match s.seen.iter_mut().find(|x| x.sig == sig) {
                Some(x) => {
                    (x.key, x.fp, x.at, x.taken, x.place) = (area, fp, now, taken, place);
                    if slots.is_some() {
                        (x.slots, x.slots_at) = (slots, now);
                    }
                    if bar.is_some() {
                        x.bar = bar;
                    }
                }
                None => {
                    // The row picked now: as the search was read, or, where it changed since (a
                    // cursor over it), the one on light blue now: a row of the page whose price
                    // the frame shows there (`picked_in`), else among the rows read.
                    let (pick, pick_sure) = match s.key {
                        _ if current => (s.picked.map(|k| search_pick(&s.rows[k])), s.picked.is_some_and(|k| s.sure[k])),
                        Some(k) => match s.picked_in(frame) {
                            Some(r) => (Some(search_pick(&r)), true),
                            None => {
                                let row = search_picked(&frame.crop(k.x as i32, k.y as i32, k.w, k.h), s.head).and_then(|k| s.rows.iter().position(|r| r.index == k));
                                (row.map(|k| search_pick(&s.rows[k])), row.is_some_and(|k| s.sure[k]))
                            }
                        },
                        None => (None, false),
                    };
                    // The click opens the window at once, and the mouse moves on: where it was on
                    // another row in the scan before, the window may be that row's (17.10.2026
                    // 22:48:28: "15 flee boots a..." clicked, its ring's window (INT +1) showed
                    // while the mouse went down to the slots over HighEquip, and the ring would
                    // have gone out as HighEquip's).
                    // Put in the place of the open window: a double click on its row while the
                    // mouse was over the list, since the open one's slots showed last. Its row is
                    // the one on light blue in the last scan that showed the game's tooltip of a
                    // row then (the light blue stays on the last row the mouse crossed, also on
                    // its way to the slots).
                    // Only where the light blue stayed on that row from the last read of the open
                    // one's slots on: the click came in that time, on a row the mouse was on then
                    // (Mafioso's click on "BestWeapons/F..." for 909.090 z, 18.10.2026 14:28:24,
                    // put its ring's window in the place of the open one while the mouse went on
                    // to "AGI, AGI, INT!!", and its ring would have gone out as that row's).
                    // Else, the mouse having gone over that row and the open window's, the other one:
                    // a click on the open window's row closes it, it puts none in its place
                    // (Mafioso's clicks to and fro on "Stuff" for 450.000 z and "Cheap Rings an..."
                    // for 699.999 z, 18.10.2026 14:24:31, the mouse on their border). Only where
                    // that row is the only one of its piece: a row alike's window is the same.
                    let mut wandered = None;
                    let (pick, pick_sure) = match swapped.clone() {
                        Some((since, open)) => {
                            // The window is read again when its pixels change, and the click put
                            // the other one there while the mouse was on the list, not over the
                            // slots: it came after the scan before it showed changed, whenever its
                            // slots were read last (its own window beside the search stays unread
                            // while it shows the same, Mafioso's "Stuff" for 500.000 z, 18.10.2026
                            // 00:46:46: 1.4 s, the mouse over four rows).
                            let since = s.hovered.iter().rev().map(|h| h.0).find(|t| *t < appeared).map_or(since, |t| t.max(since));
                            let tipped = s.hovered.iter().rev().filter(|(t, _, _)| *t > since && *t <= appeared).find(|(_, _, tip)| *tip).and_then(|(_, row, _)| *row);
                            let crossed: Vec<usize> = s.hovered.iter().filter(|(t, _, _)| *t >= since && *t <= appeared).filter_map(|(_, row, _)| *row).collect();
                            let alike = |a: usize, b: usize| a == b || matches!((s.row_at(a), s.row_at(b)), (Some(x), Some(y)) if x.shop == y.shop && x.row.item == y.row.item && x.row.price == y.row.price && x.row.amount == y.row.amount && x.row.cards == y.row.cards);
                            let open = open.map(|p| p.0).filter(|&o| !s.rows.iter().chain(&s.page).any(|r| r.index != o && alike(r.index, o)));
                            // The rows on the mouse's way (the list stands upright: those between
                            // the ones seen too) but the open window's, where the mouse was over
                            // the rows then: one of them, or rows alike, which are one offer (three
                            // of "6 seven -10% S..." for 1.000.000 z). The mouse may be back on
                            // the open window's row by then (17.10.2026 22:47:55, "Subjugaton
                            // Sto..." clicked and the mouse back on "CHEAP RING", both 600.000 z).
                            let way = tipped.map(|k| crossed.iter().fold((k, k), |(a, b), &r| (a.min(r), b.max(r))));
                            let clicked = way.and_then(|(lo, hi)| {
                                let rows: Vec<usize> = (lo..=hi).filter(|r| Some(*r) != open).collect();
                                let first = *rows.first()?;
                                rows.iter().all(|&r| alike(r, first)).then_some(first)
                            });
                            wandered = way.filter(|_| clicked.is_none());
                            let row = clicked.and_then(|k| s.row_at(k)).map(search_pick);
                            (row.clone(), row.is_some())
                        }
                        None => (pick, pick_sure),
                    };
                    if let Some((lo, hi)) = wandered {
                        out.notes.push(format!("Item-Fenster: {}, Shop-Suche: kam an die Stelle des offenen, während die Maus über die Zeilen {} bis {} ging: Zeile nicht sicher, nicht zugeordnet", i.item, lo + 1, hi + 1));
                    }
                    let before = if swapped.is_some() { None } else { s.hovered_before(appeared) };
                    let came = pick.as_ref().and_then(|p| s.came_from(before, p));
                    // Opened elsewhere (the inventory) while a row stayed on light blue.
                    let away = !tips_off && swapped.is_none() && pick.is_some() && came.is_none() && !s.over_rows(appeared);
                    if let (Some(k), Some(p)) = (came, &pick) {
                        let from = s.rows.iter().find(|r| r.index == k).map(|r| format!("{} für {} z", r.shop, zeny(r.row.price))).unwrap_or_else(|| format!("Zeile {}", k + 1));
                        out.notes.push(format!("Item-Fenster: {}, Shop-Suche: kam auf, als die Maus von {from} zu {} für {} z ging: Zeile nicht sicher, nicht zugeordnet", i.item, p.1, zeny(p.3)));
                    }
                    if let (true, Some(p)) = (away, &pick) {
                        out.notes.push(format!("Item-Fenster: {}, Shop-Suche: kam auf, als die Maus nicht über der Liste war ({} für {} z nur zuletzt überfahren): nicht zugeordnet", i.item, p.1, zeny(p.3)));
                    }
                    let came = came.or(away.then_some(usize::MAX));
                    let (pick, pick_sure) = if came.is_some() { (None, false) } else { (pick, pick_sure) };
                    s.seen.push(ItemSeen { info: i.clone(), sig: sig.clone(), key: area, fp, at: now, place, gone: 0, slots, slots_at: now, bar, taken, pick, pick_sure, before, moved: came.is_some(), snap: panel_prints(frame, panels), first: now, thumb: thumb(frame) });
                    if s.seen.len() > ITEMS_SEEN {
                        s.seen.remove(0);
                    }
                }
            }
            if s.last().is_some_and(|k| s.pieces[k].sig != sig) {
                s.last_piece = None;
            }
            s.last_item = Some(sig);
        } else if !item_types(lines).is_empty() {
            // An item window whose piece was not read: what opens from it is not the last one's.
            s.last_item = None;
            s.last_piece = None;
        }
        // The item window read last with the picked row: the piece of that row (the one it was
        // already, else a new one), with the window's options and what this read shows of its
        // slots. Whether it goes out is decided below, once the enchantment's window of this read
        // is taken too (`told`: a note of this read says what the piece lacks already).
        let (mut news, mut told) = (false, false);
        let mut reread = None;
        let tied = s.tie_opened(now, gear).or_else(|| if current { s.tie(now, gear) } else { s.picked_in(frame).and_then(|r| s.tie_moved(&r, now, gear)) });
        if let Some((o, pick, sig)) = tied {
            let k = match s.pieces.iter().position(|p| p.pick == pick) {
                Some(k) => k,
                None => {
                    // An item window read before the search was (the larger window is read
                    // first) went with no row then: it is read again, for its slots.
                    if info.is_none() && slots_needed {
                        reread = s.seen.iter().find(|x| x.sig == sig).map(|x| x.key);
                    }
                    s.pieces.push(SearchPiece::new(&o, pick.clone(), sig.clone(), slots_needed, now));
                    if s.pieces.len() > ITEMS_SEEN {
                        let old = s.pieces.remove(0);
                        if !complete(&old.piece) {
                            search_held(&[old], out);
                        }
                    }
                    s.pieces.len() - 1
                }
            };
            let p = &mut s.pieces[k];
            let mut what = String::new();
            if reread.is_some() {
                what.push_str(", Item-Fenster wird für die Slots neu gelesen");
            }
            // A fuller read of the options replaces a shorter one; one that differs otherwise
            // changes nothing (as a store's piece, see `window_to_piece`), nor do its slots.
            let contradicts = match &p.piece.window {
                Some((old, _)) if o.row.affixes.iter().all(|a| old.contains(a)) => false,
                Some((old, _)) if !old.iter().all(|a| o.row.affixes.contains(a)) => true,
                _ => {
                    p.piece.window = Some((o.row.affixes.clone(), o.row.cards.clone()));
                    false
                }
            };
            if contradicts {
                what.push_str(", widerspricht dem ersten Itemfenster dieses Stücks, nicht übernommen");
            }
            // Its slots, when this read is of its item window.
            if info.is_some() && p.piece.slots_needed && !contradicts {
                match slot_read {
                    Some(r) => what.push_str(&slot_news(&mut p.piece, r, now)),
                    None if p.piece.slots.is_none() => what.push_str(", Slots nicht gefunden"),
                    None => {}
                }
            }
            (p.sig, p.at) = (sig, now);
            told = what.contains(", fehlt: ");
            if s.last_piece.as_ref() != Some(&pick) || !what.is_empty() {
                out.notes.push(format!("Item-Fenster an die markierte Zeile der Shop-Suche: {} | {} für {} z{what}", o.shop, o.row.item, zeny(o.row.price)));
            }
            s.last_piece = Some(pick);
            news = true;
        }
        // An enchantment's window: with the piece of the item window read last, unless a store's
        // row took that, and only when it showed first after that item window did (see
        // [`SearchWatch`]); never one that was open before.
        if let Some(e) = enchant {
            s.enchants.retain(|(_, _, last)| now - last < 600.0);
            let read_first = match s.enchants.iter_mut().find(|(x, _, _)| x == e) {
                Some((_, first, last)) => {
                    *last = now;
                    *first
                }
                None => {
                    s.enchants.push((e.to_string(), now, now));
                    now
                }
            };
            if !store_enchant {
                let last = s.last();
                let item = last.and_then(|k| s.seen.iter().find(|x| x.sig == s.pieces[k].sig));
                let after = item.is_some_and(|x| read_first > x.first && changed_since(&x.thumb, frame, &area) && !x.snap.iter().any(|(r, _)| overlaps(r, &area)));
                match last.map(|k| &mut s.pieces[k]).filter(|p| now - p.at <= SEARCH_ENCHANT_SECS) {
                    Some(p) if !after => {
                        out.notes.push(format!("Enchant-Fenster: {e}, war schon offen, als das Item-Fenster von {} der Shop-Suche kam: nicht zugeordnet", p.piece.row.item));
                    }
                    Some(p) if p.piece.enchants.iter().any(|x| x == e) => {}
                    // Its slots read: only an enchantment whose picture one of them shows.
                    Some(p) if !takes_enchant(&p.piece, e) => {
                        out.notes.push(format!("Enchant-Fenster: {e}, nicht zugeordnet: kein Slot von {} der Shop-Suche zeigt sein Bild", p.piece.row.item));
                    }
                    Some(p) => {
                        p.piece.enchants.push(e.to_string());
                        p.piece.news_at = now;
                        name_slots(&mut p.piece);
                        let lacks = missing(&p.piece).map(|m| format!(", fehlt noch: {m}")).unwrap_or_default();
                        out.notes.push(format!("Enchant-Fenster: {e}, an {} der Shop-Suche ({} z){lacks}", p.piece.row.item, zeny(p.piece.row.price)));
                        told |= !lacks.is_empty();
                        news = true;
                    }
                    None if s.key.is_some() => {
                        out.notes.push(format!("Enchant-Fenster: {e}, kein Item-Fenster einer markierten Zeile der Shop-Suche davor: nicht zugeordnet"));
                    }
                    None => {}
                }
            }
        }
        // The piece of the item window read last goes out told completely (see [`complete`]),
        // and again when it shows more (an enchantment more where its slots are not read).
        if let Some(p) = s.last().map(|k| &s.pieces[k]).filter(|_| news) {
            match missing(&p.piece) {
                None => ready.push(p.offer()),
                Some(_) if told => {}
                Some(m) => out.notes.push(format!(
                    "zurückgehalten: Ausrüstung der Shop-Suche nicht vollständig erkannt: {} | {} ({} z, {m}{})",
                    p.shop,
                    p.piece.row.item,
                    zeny(p.piece.row.price),
                    if m == "Enchant nicht gelesen" { ", mit der Maus über den Slot fahren" } else { "" }
                )),
            }
        }
        for o in ready {
            if !s.sent.iter().any(|(x, _)| *x == o) {
                s.sent.push((o.clone(), now));
                out.search.push(o);
            }
        }
        if let Some(k) = reread {
            for l in self.looks.iter_mut().filter(|l| same_place(&l.key, &k)) {
                l.fp = 0;
            }
        }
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
pub(crate) mod tests {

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
    pub(crate) fn draw_price(img: &mut Rgba, x: u32, y: u32, text: &str, glyph: [u8; 3], copy: Option<[u8; 3]>) {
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

    /// The mouse cursor over a price's first digits: Swallex's client sent Usnea's Shark Family
    /// Card (8,998,000 z) at 998,000 z and at 98,000 z on 17.10.2026, the rest of the price the
    /// OCR read beside the cursor. The pixels give no price there and tell where its rest is, and
    /// what the OCR read there goes; the name stays, as does the whole price of the row below.
    #[test]
    fn a_price_the_cursor_cuts_is_no_price() {
        let mut img = Rgba::new(150, 50);
        img.data.fill(255);
        draw_price(&mut img, 60, 5, "8,998,000 Z", [0, 0, 0], Some([0, 255, 0]));
        draw_price(&mut img, 60, 32, "3,000,000 Z", [0, 0, 0], Some([0, 255, 0]));
        // The cursor (grey with a dark outline) over the "8," of the upper price.
        for y in 2..20u32 {
            for x in 54..68u32 {
                let i = ((y * img.w + x) * 4) as usize;
                let c = if x == 54 || x == 67 { [7, 7, 8] } else { [175, 167, 199] };
                img.data[i..i + 3].copy_from_slice(&c);
            }
        }
        let (cells, cut) = price_scan(&img);
        assert_eq!(cells.iter().map(|c| c.value).collect::<Vec<_>>(), [3_000_000]);
        assert_eq!(cut.len(), 1, "{cut:?}");
        assert!(cut[0].x > 67 && cut[0].y == 5, "{cut:?}");
        let line = |text: &str, x: f32, y: f32, w: f32| TextLine { text: text.into(), x, y, w, h: 13.0 };
        // As the OCR reads it: the rest of the price on its own, or after the name.
        for read in [vec![line("Shark Family Card", 2.0, 4.0, 50.0), line("998,000 Z", 69.0, 4.0, 50.0)], vec![line("Shark Family Card 98,000 Z", 2.0, 4.0, 117.0)]] {
            let mut lines = read;
            lines.push(line("Jur", 2.0, 31.0, 16.0));
            lines.push(line("3,000,000 Z", 60.0, 31.0, 60.0));
            without_cut_prices(&mut lines, &cut);
            with_pixel_prices(&mut lines, &cells);
            let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
            assert_eq!(texts, ["Shark Family Card", "Jur", "3,000,000 Z"]);
        }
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
        let r = |item: &str, price: u64| StoreRow { item: item.into(), price, amount: None, lines: vec![], affixes: vec![], enchants: None, slots: None, cards: vec![] };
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
        // The costume enchant stones in a costume's 4th slot; one letter off only where no other
        // stone is one letter off too.
        assert_eq!(enchant("AGI Stone (Upper)"), Some("AGI Stone (Upper)"));
        assert_eq!(enchant("Variable Casting Stone (Garment)"), Some("Variable Casting Stone (Garment)"));
        assert_eq!(enchant("Variable Castlng Stone (Garment)"), Some("Variable Casting Stone (Garment)"));
        assert_eq!(enchant("HP Stone (Middle)"), Some("HP Stone (Middle)"));
        assert_eq!(enchant("XP Stone (Middle)"), None, "HP or SP Stone (Middle)");
        assert!(crate::itemdesc::is_enchant("LUK Exchange Stone (Lower)"));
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
        // Words four and more letters off are another window's: under the vending window's title
        // its rows stay a vending shop's, without it they are a buying store's.
        let mut other = lines.clone();
        other[6].text = "Buying Store".into();
        assert_eq!(parse_store(&other, &mut db).kind, Some(StoreKind::Vending));
        let mut untitled = other.clone();
        untitled[1].text = "Merc ant".into();
        assert_eq!(parse_store(&untitled, &mut db).kind, Some(StoreKind::Buying));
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

    /// A market sign's text the window lets through beside an option box ("Non" of "Nordfeld ...",
    /// 31 px left of the box's text and 8 px lower) is no row of that box: Jaypie's +10 Wire Whip
    /// of the Shop Search went out with two of its three options (1017-1442172-w0, the OCR's lines
    /// as read live, 17.10.2026 14:42:17).
    #[test]
    fn a_signs_text_beside_an_option_box_is_not_part_of_it() {
        let mut db = Prices::embedded();
        let lines = real(&[
            (216.0, 38.0, 13.0, "+10 Wire Whip"),
            (220.0, 61.0, 13.0, "A whip made entirely of iron."),
            (220.0, 98.0, 13.0, "Type : Whip"),
            (220.0, 117.0, 10.0, "ATK : 95"),
            (220.0, 135.0, 13.0, "Weight :"),
            (273.0, 136.0, 10.0, "100"),
            (11.0, 148.0, 13.0, "Lfo LEAVE OFFE..."),
            (220.0, 154.0, 13.0, "Weapon Level :"),
            (220.0, 173.0, 13.0, "Required Level :"),
            (313.0, 174.0, 10.0, "16"),
            (220.0, 192.0, 13.0, "Equippable by : Dancer Class"),
            (107.0, 337.0, 10.0, "Non"),
            (138.0, 270.0, 13.0, "ATK +18"),
            (138.0, 299.0, 13.0, "CRI +5"),
            (138.0, 328.0, 13.0, "Physical Damage to Normal Enemies +5%"),
        ]);
        let info = parse_item_info(&lines, &mut db).expect("the whip's item window");
        assert_eq!(info.item, "+10 Wire Whip");
        assert_eq!(info.affixes, ["ATK +18", "CRI +5", "Physical Damage to Normal Enemies +5%"]);
        assert!(!info.unread);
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
        // first line that is an item of its own and another with the second ("Abyss Scroll" over
        // "Box": in doubt, no row), a forged piece (no row), and the purchase list's title. Not
        // "Elunium" over "Box": only the NPC list has an Elunium Box, the client not.
        let lines = real(&[
            (76.0, 105.0, 11.0, "Nordfeld Mantle"),
            (194.0, 105.0, 12.0, "1,950,000 z"),
            (76.0, 137.0, 11.0, "Nordfeld Mantle"),
            (194.0, 137.0, 12.0, "5,950,000 z"),
            (76.0, 169.0, 11.0, "+7 Hood"),
            (193.0, 169.0, 12.0, "5,000,000 z"),
            (76.0, 182.0, 11.0, "Tsurugi"),
            (76.0, 201.0, 11.0, "Abyss Scroll"),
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
        assert_eq!(s.priced, 5, "the Abyss Scroll in doubt and the forged Finger have a price, no row");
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
    fn the_title_over_the_rows_goes_before_the_words_of_another_window() {
        let mut db = Prices::embedded();
        // 1017-0838575-w0_panel.txt (17.10.2026 08:38:57, Swallnetic): NuclearCat's vending
        // window with its purchase list over the player's own "Opening purchase shop" window,
        // whose "purchase Zeny limit" stays readable below it. All its reads went out as a
        // buying store: Nordfeld Soldier's Armor and two +8 Jur, which NuclearCat sells.
        let lines = real(&[
            (25.0, 2.0, 12.0, "peninqpurc ase s"),
            (296.0, 40.0, 12.0, "Buying Items"),
            (193.0, 108.0, 12.0, "2, 199,000 z"),
            (562.0, 154.0, 13.0, "abbit, Hill,"),
            (20.0, 181.0, 13.0, "00 days 18 hours 35 minutes 35 seconds"),
            (292.0, 201.0, 13.0, "Total : O Zeny"),
            (570.0, 208.0, 20.0, "(b IJP"),
            (370.0, 232.0, 13.0, "Max Weigl-lt : 7950"),
            (5.0, 232.0, 12.0, "Zeny"),
            (586.0, 245.0, 20.0, "(b coc"),
            (5.0, 261.0, 14.0, "purchase Zeny limit 1150000"),
            (214.0, 261.0, 12.0, "Zeny"),
            (463.0, 294.0, 18.0, "(b Strawberry Zarg..."),
            (22.0, 310.0, 15.0, "Ggf100 33863/8000"),
            (602.0, 340.0, 10.0, "BEst"),
            (194.0, 40.0, 11.0, "1,299,000 z"),
            (193.0, 79.0, 10.0, "2,299,000 z"),
            (68.0, 231.0, 12.0, "1,517,933 z"),
            (265.0, 40.0, 11.0, "x1"),
            (265.0, 79.0, 10.0, "x1"),
            (265.0, 108.0, 12.0, "x1"),
            (76.0, 40.0, 11.0, "Hard Nordfeld Soldier's Armor"),
            (76.0, 79.0, 10.0, "+8 Jur"),
            (76.0, 108.0, 12.0, "+8 Jur"),
            (16.0, 17.0, 12.0, "Merchant Shop - NuclearCat"),
        ]);
        let s = parse_store(&lines, &mut db);
        assert!(s.words.contains(&"zeny limit"), "{s:?}");
        assert_eq!((s.kind, s.merchant.as_deref()), (Some(StoreKind::Vending), Some("NuclearCat")), "{s:?}");
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert_eq!(rows, [("Nordfeld Soldier's Armor", 1_299_000), ("+8 Jur", 2_299_000), ("+8 Jur", 2_199_000)]);
        // A buying store's title over the rows makes it one, whatever words stand beside it.
        let mut buying = lines.clone();
        buying[24].text = "Buying Shop - NuclearCat".into();
        buying[1].text = "Vending".into();
        assert_eq!(parse_store(&buying, &mut db).kind, Some(StoreKind::Buying));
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
        assert_eq!(read.prices.len(), 12);
        let mut lines = Vec::new();
        with_unread_tails(&panel_for_ocr(&img, read.band), &mut lines, &read.prices);
        let tails: Vec<u32> = lines.iter().map(|l| l.y as u32).collect();
        assert_eq!(tails, [102, 134, 166, 198, 230, 358, 390, 422, 454]);
        // The read of the window has every name from the pixels in their place, the names of
        // two lines whole ("+7 Hill Patrol Boots" and "+7 Nordium Plate" fill the first of two).
        let names: Vec<&str> = read.lines.iter().map(|l| l.text.as_str()).filter(|t| !t.ends_with(" z") && !t.starts_with('x')).collect();
        assert_eq!(
            names,
            [
                "+7 Nordfeld Platinum Helm",
                "+7 Nordfeld Soldier's Armor",
                "+7 Nordfeld Mantle",
                "+7 Nordfeld Mantle",
                "+7 Nordfeld Soldier's Armor",
                "+7 Hill Patrol Boots",
                "+7 Nordium Plate",
                "+7 Gakkung Bow",
                "Subjugation Team's Ring",
                "Subjugation Team's Ring",
                "Subjugation Team's Ring",
                "+7 Triple Fatal Boulder Gladius",
                "Merchant Shop - Loky",
            ]
        );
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
        assert_eq!(read.title.map(|t| (t.lines.len(), t.pixels)), Some((1, false)));
        // A title read that names nobody changes nothing.
        let mut lines = vec![TextLine { text: "Merchant Shop—Bandito".into(), x: 16.0, y: 20.0, w: 140.0, h: 13.0 }];
        with_title(&mut lines, &[TextLine { text: "1 1]".into(), x: 200.0, y: 20.0, w: 18.0, h: 12.0 }]);
        assert_eq!(lines[0].text, "Merchant Shop—Bandito");
    }

    /// A German client's store (I-Farm-Everything, 17.10.2026 02:15: "Händler Laden - TurkishCat"
    /// over "Nordfeld-Bier 4,700 Z" and "Kaufbare Items") is a vending window with its merchant
    /// and its row under the item's English name; so are the titles of every other language of
    /// the client, read from their pixels letter for letter. Its NPC shop stays an NPC's.
    #[test]
    fn stores_of_clients_in_other_languages() {
        let mut db = Prices::embedded();
        let store = window(&[&[("Händler Laden - TurkishCat", 20.0)], &[("Nordfeld-Bier", 20.0), ("4,700 z", 200.0)], &[("Kaufbare Items", 250.0)]]);
        let s = parse_store(&store, &mut db);
        assert_eq!((s.kind, s.merchant.as_deref(), s.npc, s.own), (Some(StoreKind::Vending), Some("TurkishCat"), false, false), "{s:?}");
        assert_eq!(s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect::<Vec<_>>(), [("Nordfeld Beer", 4_700)]);
        let buying = window(&[&[("Kaufstand - Bob", 20.0)], &[("Roter Trank", 20.0), ("40 z", 200.0), ("10", 260.0)]]);
        let b = parse_store(&buying, &mut db);
        assert_eq!((b.kind, b.merchant.as_deref()), (Some(StoreKind::Buying), Some("Bob")), "{b:?}");
        let npc = window(&[&[("Im Laden verkaufbare Gegenstände", 20.0)], &[("Roter Trank", 20.0), ("50 z", 200.0)], &[("Kaufgegenstände", 250.0)]]);
        assert!(parse_store(&npc, &mut db).npc);
        for (title, vending) in crate::market::STORE_TITLES {
            let mut img = Rgba::new(420, 120);
            img.data.fill(255);
            draw_price(&mut img, 326, 60, "150,000 Z", [0, 0, 255], None);
            let text = format!("{title}Bandito");
            uifont::paint(&mut img, 16, 8, &text, [0, 0, 0, 255]).expect(title);
            assert_eq!(pixel_title(&img, 54).map(|t| t.text), Some(text.clone()), "{title}");
            assert!(store_title_drawn(&img), "{title}");
            assert_eq!(crate::market::merchant_in_title(&text).as_deref(), Some("Bandito"), "{title}");
            assert_eq!(crate::market::vending_title(&text), vending, "{title}");
        }
    }

    #[test]
    fn the_merchant_from_the_title_bars_pixels() {
        // The title drawn in the client's window font above a price: the merchant comes from the
        // pixels letter for letter, in the place of what the read of the whole window made of
        // the title bar, and the OCR is not asked for the title bar.
        let mut db = Prices::embedded();
        let picture = |title: &str| {
            let mut img = Rgba::new(300, 120);
            img.data.fill(255);
            draw_price(&mut img, 206, 60, "150,000 Z", [0, 0, 255], None);
            uifont::paint(&mut img, 16, 8, title, [0, 0, 0, 255]).expect(title);
            img
        };
        // The read of the whole window, the title bar as the OCR makes of it, and the title bar
        // read on its own by the OCR, should it come to that.
        let whole = vec![
            TextLine { text: "op andito -".into(), x: 81.0, y: 10.0, w: 91.0, h: 13.0 },
            TextLine { text: "Merc ant".into(), x: 12.0, y: 12.0, w: 51.0, h: 11.0 },
            TextLine { text: "Driller Card".into(), x: 76.0, y: 62.0, w: 57.0, h: 11.0 },
            TextLine { text: "150,000 z".into(), x: 206.0, y: 60.0, w: 56.0, h: 12.0 },
        ];
        let bar = vec![TextLine { text: "Merchant Shop - Bandito".into(), x: 16.0, y: 10.0, w: 149.0, h: 13.0 }];
        let read = |img: &Rgba, db: &mut Prices| {
            let mut n = 0;
            let read = read_window(img, db, &mut |_: &Rgba| {
                n += 1;
                Some(if n == 1 { whole.clone() } else { bar.clone() })
            })
            .unwrap();
            (n, read)
        };
        // Signs, digits, a space and mixed case in the name, as the game allows them.
        let name = "~Deal_with-Chipi 2~";
        let (n, r) = read(&picture(&format!("Merchant Shop - {name}")), &mut db);
        assert_eq!(n, 1, "the OCR read the window once, the title bar came from the pixels");
        let texts: Vec<&str> = r.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["Driller Card", "150,000 z", "Merchant Shop - ~Deal_with-Chipi 2~"]);
        let t = r.title.as_ref().expect("the title bar read");
        assert!(t.pixels && t.lines.len() == 1 && t.pic.h == 54, "{t:?}");
        let l = &t.lines[0];
        assert_eq!((l.x, l.y, l.w, l.h), (16.0, 10.0, uifont::width(&l.text).unwrap() as f32, 12.0));
        let s = parse_store(&r.lines, &mut db);
        assert_eq!((s.kind, s.merchant.as_deref()), (Some(StoreKind::Vending), Some(name)));
        // Another player's buying store the same way.
        let (n, r) = read(&picture("Buying Store - Testkaeufer"), &mut db);
        let s = parse_store(&r.lines, &mut db);
        assert_eq!((n, s.kind, s.merchant.as_deref()), (1, Some(StoreKind::Buying), Some("Testkaeufer")));
        // The name covered in part (a tooltip or the cursor over it): the pixels find the title
        // but cannot read the name. The merchant stays unknown rather than the OCR's guess: the
        // OCR is not asked for the title bar, and what its read of the window made of the bar
        // ("op andito -", "Merc ant") goes. The window is a vending window all the same.
        let mut img = picture("Merchant Shop - Bandito");
        for y in 12..20 {
            for x in 130..170 {
                let i = ((y * img.w + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[40, 40, 40]);
            }
        }
        let t = pixel_title(&img, 54).expect("the title found");
        assert_eq!((t.text.as_str(), t.x, t.y, t.w), ("Merchant Shop - ", 16.0, 10.0, 154.0), "as wide as the title and the ink after it");
        let (n, r) = read(&img, &mut db);
        assert_eq!((n, r.title.as_ref().map(|t| t.pixels)), (1, Some(true)));
        let texts: Vec<&str> = r.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["Driller Card", "150,000 z", "Merchant Shop - "]);
        let s = parse_store(&r.lines, &mut db);
        assert_eq!((s.kind, s.merchant.as_deref(), s.rows.len()), (Some(StoreKind::Vending), None, 1));
        // A name with a character the glyph table lacks (a Han ideograph) or one it cannot tell
        // from another ("Ĕ" and "Ě" draw alike): the same.
        for name in ["Bandito\u{4e2d}", "\u{114}va"] {
            let mut img = picture("Merchant Shop - ");
            let pen = uifont::paint(&mut img, 16 + 95, 8, "Bandito", [0, 0, 0, 255]).unwrap();
            if name.ends_with('\u{4e2d}') {
                // The ideograph drawn as a box of ink the table has no glyph for.
                for y in 10..20 {
                    for x in pen + 1..pen + 11 {
                        let i = ((y * img.w as i32 + x) * 4) as usize;
                        img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
                    }
                }
            } else {
                img = picture(&format!("Merchant Shop - {name}"));
            }
            let t = pixel_title(&img, 54).expect(name);
            assert_eq!(t.text, "Merchant Shop - ", "{name}");
            let (n, r) = read(&img, &mut db);
            assert_eq!((n, parse_store(&r.lines, &mut db).merchant), (1, None), "{name}");
        }
        // A name read exactly but no name to the market (one letter or digit): unknown as well.
        let t = pixel_title(&picture("Merchant Shop - ~X~"), 54).unwrap();
        assert_eq!(t.text, "Merchant Shop - ");
    }

    #[test]
    fn hunting_reads_only_windows_whose_title_bar_shows_a_store() {
        // A white window with its title drawn in the client's window font.
        let picture = |title: &str| {
            let mut img = Rgba::new(300, 120);
            img.data.fill(255);
            uifont::paint(&mut img, 16, 8, title, [0, 0, 0, 255]).expect(title);
            img
        };
        assert!(store_title_drawn(&picture("Merchant Shop - Bandito")));
        assert!(store_title_drawn(&picture("Buying Store - Testkaeufer")));
        assert!(store_title_drawn(&picture("Buying Shop - Testkaeufer")));
        assert!(store_title_drawn(&picture("Shop Search")));
        for other in ["Inventory", "Equipment", "Merchant Shop", "Status", "Basic Information"] {
            assert!(!store_title_drawn(&picture(other)), "{other}");
        }
        // A window in a frame of a dark world: the character hunting, the watcher asks the OCR
        // for the store's window and not for the other one; not hunting, for both as before.
        let frame = |title: &str| {
            let mut img = Rgba::new(640, 400);
            for px in img.data.chunks_exact_mut(4) {
                px[..3].copy_from_slice(&[52, 78, 40]);
            }
            let mut win = Rgba::new(320, 160);
            win.data.fill(255);
            uifont::paint(&mut win, 16, 8, title, [0, 0, 0, 255]).expect(title);
            uifont::paint(&mut win, 60, 50, "Driller Card", [0, 0, 0, 255]).unwrap();
            uifont::paint(&mut win, 60, 80, "Red Potion", [0, 0, 0, 255]).unwrap();
            draw_price(&mut win, 200, 50, "150,000 Z", [0, 0, 255], None);
            for y in 0..win.h {
                for x in 0..win.w {
                    let (s, d) = (((y * win.w + x) * 4) as usize, (((y + 100) * img.w + x + 100) * 4) as usize);
                    img.data[d..d + 4].copy_from_slice(&win.data[s..s + 4]);
                }
            }
            img
        };
        let mut db = Prices::embedded();
        let mut reads = |frame: &Rgba, hunting: bool| {
            let mut watch = ShopWatch::default();
            watch.hunting = hunting;
            watch.equipment = Some(|_| Some(false));
            let mut n = 0;
            watch.scan(frame, 100.0, &mut db, false, &mut |_: &Rgba| {
                n += 1;
                Some(Vec::new())
            });
            n
        };
        let (store, inventory) = (frame("Merchant Shop - Bandito"), frame("Inventory"));
        assert!(reads(&inventory, false) > 0, "not hunting: the window is read as before");
        assert_eq!(reads(&inventory, true), 0, "hunting: the inventory is not read");
        assert!(reads(&store, true) > 0, "hunting: the store's window is");
    }

    #[test]
    fn the_captures_show_their_titles_to_a_hunting_character() {
        crate::skip_without_fixtures!();
        // Vending windows, the title bar read from the pixels or not (4136: a tooltip over it).
        for stem in ["11935", "183254", "141564", "178667", "18255"] {
            let (img, _) = capture(stem);
            assert!(store_title_drawn(&img), "{stem}");
        }
        // The Shop Search's window in its capture, found among the light panels of the picture.
        let search = crate::imageops::load_png_rgba(&crate::testdata::path().join("market").join("search_screenshot_212458.png")).unwrap();
        let crops: Vec<Rgba> = with_flat_panels(&search).iter().filter_map(|p| read_area(&search, p)).map(|a| search.crop(a.x as i32, a.y as i32, a.w, a.h)).collect();
        assert!(!crops.is_empty() && crops.iter().any(store_title_drawn), "{} panels", crops.len());
        // The inventory is no store, in any look of the client.
        for name in ["inventory_items_farm.png", "inventory_classic.png", "inventory_bianca.png"] {
            let img = crate::imageops::load_png_rgba(&crate::testdata::path().join(name)).unwrap();
            assert!(!store_title_drawn(&img), "{name}");
        }
    }

    /// The client's buying store: "Buying Shop - Ragnar" (16.10.2026, the shopping character's
    /// window): its title and merchant from the pixels, a buying store and who buys.
    #[test]
    fn a_buying_shop_and_its_merchant_from_the_title_bars_pixels() {
        crate::skip_without_fixtures!();
        let img = crate::imageops::load_png_rgba(&crate::testdata::path().join("market").join("kauf_ragnar_panel.png")).unwrap();
        assert!(store_title_drawn(&img));
        let t = pixel_title(&img, img.h as i32).expect("the title found");
        assert_eq!(t.text, "Buying Shop - Ragnar");
        assert_eq!(merchant_in_title(&t.text).as_deref(), Some("Ragnar"));
        assert!(!crate::market::vending_title(&t.text));
    }

    #[test]
    fn the_merchants_of_the_market_captures_from_the_title_bars_pixels() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // The OCR's read of the whole window as the tracker got it; a second read would be the
        // title bar's, for which it gives nothing here.
        let read = |stem: &str, db: &mut Prices| {
            let (img, lines) = capture(stem);
            let mut n = 0;
            let read = read_window(&img, db, &mut |_: &Rgba| {
                n += 1;
                Some(if n == 1 { lines.clone() } else { Vec::new() })
            })
            .unwrap_or_else(|| panic!("{stem}: no read"));
            (n, read)
        };
        // The OCR read "Merchant Shop—Vivin", nothing of the title at all, "*Merchant op—OePhiltns",
        // "e- Merchant ShopAJogg" and "Merchant Shop—Æroterwerb" in these windows.
        for (stem, name) in [("11935", "Vivin"), ("183254", "MoneyInTheBank"), ("141564", "DePhiltris"), ("178667", "Noggs"), ("18255", "~Broterwerb~")] {
            let (n, r) = read(stem, &mut db);
            assert_eq!(n, 1, "{stem}: the OCR read the window once");
            assert!(r.title.as_ref().is_some_and(|t| t.pixels && t.lines.len() == 1), "{stem}: {:?}", r.title);
            let s = parse_store(&r.lines, &mut db);
            assert_eq!((s.kind, s.merchant.as_deref()), (Some(StoreKind::Vending), Some(name)), "{stem}");
        }
        // 4136: a tooltip over the title bar. The pixels give nothing, and the merchant is the
        // OCR's as before (none: it read nothing of the title bar).
        let (n, r) = read("4136", &mut db);
        assert!(!r.title.as_ref().is_some_and(|t| t.pixels), "4136: {:?}", r.title);
        let s = parse_store(&r.lines, &mut db);
        assert_eq!((s.merchant, n), (None, if r.title.is_some() { 2 } else { 1 }));
        // 11935 with something black over the name (a cursor's tip over "Vivin", painted in):
        // the title is found, the name is not readable, and the merchant stays unknown; the OCR,
        // which read "Merchant Shop—Vivin" in the window, is not taken for it.
        let (mut img, lines) = capture("11935");
        for y in 84..92 {
            for x in 120..123 {
                let i = ((y * img.w + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        let mut n = 0;
        let r = read_window(&img, &mut db, &mut |_: &Rgba| {
            n += 1;
            Some(if n == 1 { lines.clone() } else { Vec::new() })
        })
        .unwrap();
        assert!(r.title.as_ref().is_some_and(|t| t.pixels && t.lines.len() == 1 && t.lines[0].text == "Merchant Shop - "), "{:?}", r.title);
        let s = parse_store(&r.lines, &mut db);
        assert_eq!((n, s.kind, s.merchant), (1, Some(StoreKind::Vending), None));
    }

    /// The title bars of every store window the test mode saved (`GRINDWATCH_PANELS`, the folder
    /// `debug\markt-test` of the tracker's data: `<stamp>_panel.png`): how many show another
    /// player's title in the pixels, how many names they read, which ones, and the windows whose
    /// title is there but its name not readable (the merchant unknown). On 2026-10-15: 1479
    /// windows, 185 titles, all 185 names read (39 merchants), as before the table had more than
    /// ASCII and Latin-1.
    #[test]
    #[ignore = "GRINDWATCH_PANELS=<Ordner> cargo test --release --lib market_ocr::tests::the_title_bars_of_the_saved -- --ignored --nocapture"]
    fn the_title_bars_of_the_saved_store_windows() {
        let Ok(dir) = std::env::var("GRINDWATCH_PANELS") else { return };
        let mut paths: Vec<std::path::PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with("_panel.png")).collect();
        paths.sort();
        let (mut windows, mut titles) = (0, 0);
        let mut names: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        let mut unknown = Vec::new();
        for path in &paths {
            let Ok(img) = crate::imageops::load_png_rgba(path) else { continue };
            windows += 1;
            let Some(t) = pixel_title(&img, img.h as i32) else { continue };
            titles += 1;
            match merchant_in_title(&t.text) {
                Some(name) => *names.entry(name).or_default() += 1,
                None => unknown.push(path.file_name().unwrap().to_string_lossy().to_string()),
            }
        }
        eprintln!("{windows} Fenster, {titles} Titelleisten, {} Namen gelesen, {} Händler, unbekannt: {unknown:?}", names.values().sum::<usize>(), names.len());
        for (name, n) in &names {
            eprintln!("  {name:?} {n}");
        }
    }

    #[test]
    fn a_row_whose_box_begins_in_the_titles_cell_stays() {
        // The OCR's box of a row begins well above the row's letters: the first row's of
        // 141564_panel.png at 94, 11 rows above its letters and exactly at the bottom of the
        // title's cell (top 80), 147653's 2 rows below it. The title bar's pixel line takes the
        // title bar's misreads off the read, the one at its height and the one the OCR stretched
        // up over it, and leaves the row be, however early its box begins.
        let mut db = Prices::embedded();
        let mut img = Rgba::new(300, 120);
        img.data.fill(255);
        draw_price(&mut img, 206, 52, "150,000 Z", [0, 0, 255], None);
        uifont::paint(&mut img, 16, 30, "Merchant Shop - Bandito", [0, 0, 0, 255]).unwrap();
        // The title's letters stand in rows 32 to 41, its cell ends at 44.
        let whole = vec![
            TextLine { text: "*Merchant op—OePhiltns".into(), x: 7.0, y: 18.0, w: 159.0, h: 17.0 },
            TextLine { text: "op andito -".into(), x: 81.0, y: 32.0, w: 91.0, h: 13.0 },
            TextLine { text: "Driller Card".into(), x: 76.0, y: 42.0, w: 57.0, h: 23.0 },
            TextLine { text: "150,000 z".into(), x: 206.0, y: 52.0, w: 56.0, h: 12.0 },
        ];
        let mut n = 0;
        let r = read_window(&img, &mut db, &mut |_: &Rgba| {
            n += 1;
            Some(whole.clone())
        })
        .unwrap();
        assert_eq!(n, 1, "the title bar came from the pixels");
        let texts: Vec<&str> = r.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["Driller Card", "150,000 z", "Merchant Shop - Bandito"]);
        let s = parse_store(&r.lines, &mut db);
        assert_eq!(s.merchant.as_deref(), Some("Bandito"));
        assert_eq!(s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect::<Vec<_>>(), [("Driller Card", 150_000)]);
        // The same with the title bar read by the OCR (its box 1 row higher than the pixels'):
        // the row stays as well.
        let mut lines = whole.clone();
        with_title(&mut lines, &[TextLine { text: "Merchant Shop - Bandito".into(), x: 16.0, y: 31.0, w: 140.0, h: 13.0 }]);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["Driller Card", "150,000 z", "Merchant Shop - Bandito"]);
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
        // The NPC sale window's title (see `the_npc_sale_window_is_no_buying_store`) from the read
        // of the title bar replaces the window's own misread of it ("val a").
        let mut lines = window(&[&[("Animal Skin", 40.0), ("x 3", 220.0), ("13 z", 300.0)], &[("Sell", 200.0)]]);
        lines.insert(0, TextLine { text: "val a".into(), x: 24.0, y: 1.0, w: 22.0, h: 8.0 });
        with_title(&mut lines, &[TextLine { text: "Available Items to sell".into(), x: 16.0, y: 0.0, w: 117.0, h: 11.0 }]);
        assert!(lines.iter().any(|l| l.text == "Available Items to sell") && !lines.iter().any(|l| l.text == "val a"), "{lines:?}");
        assert!(parse_store(&lines, &mut db).npc);
        for t in ["Available Items to sell", "Available ltems to sell", "Verkaufbare Gegenstände", "Objets pouvant être vendus", "Satılabilir Ürünler"] {
            assert!(npc_sale_title(t), "{t}");
        }
        // The vending setup's titles, which begin alike, and the NPC shop's.
        for t in ["Available Items for Vending", "Objets pouvant être vendus au stand", "Objetos disponibles para vender en una tienda.", "Im Laden verkaufbare Gegenstände", "Itens a venda", "Shop Items"] {
            assert!(!npc_sale_title(t), "{t}");
        }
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

    #[test]
    fn a_player_store_selling_at_npc_prices_is_a_player_store() {
        let mut db = Prices::embedded();
        // GeForce's store as the tracker read it (16.10.2026 10:14:32, 1016-1014328-w0): 92 Old
        // Blue Box for 9,999 z, inside an NPC's price (twice 5,000 z, less Discount), beside a
        // Pupa Card and three costumes the NPC list has no price for. Half the rows it knows
        // the price of at an NPC's price made the whole store an NPC's: not one row went out.
        let line = |x: f32, y: f32, w: f32, h: f32, t: &str| TextLine { text: t.into(), x, y, w, h };
        let mut lines = vec![
            line(16.0, 82.0, 140.0, 13.0, "Merchant Shop—GeForce"),
            line(77.0, 105.0, 101.0, 16.0, "[Costume] Orbit"),
            line(76.0, 118.0, 44.0, 13.0, "ing Skull"),
            line(77.0, 137.0, 185.0, 16.0, "[Costume] Blessin 29, ggg,ggg Z"),
            line(76.0, 150.0, 62.0, 13.0, "g of Angels"),
            line(77.0, 169.0, 114.0, 14.0, "[Costume] Giant Sc"),
            line(76.0, 182.0, 100.0, 13.0, "ythe of Baphomet"),
            line(218.0, 205.0, 44.0, 12.0, "g,ggg Z"),
            line(76.0, 207.0, 69.0, 11.0, "old Blue Box"),
            line(47.0, 235.0, 84.0, 20.0, "95 Pupa Card"),
            line(205.0, 237.0, 57.0, 12.0, "475,000 z"),
            line(296.0, 242.0, 71.0, 12.0, "Buying Items"),
            line(77.0, 265.0, 185.0, 16.0, "[Costume] YOLI Of 29, ggg,ggg Z"),
            line(80.0, 278.0, 54.0, 13.0, "the Abyss"),
            line(292.0, 403.0, 96.0, 13.0, "Total : O Zeny"),
            line(504.0, 403.0, 35.0, 11.0, "Cancel"),
            line(459.0, 404.0, 20.0, 12.0, "Buy"),
            line(180.0, 105.0, 81.0, 16.0, "114,999,999 z"),
            line(193.0, 169.0, 68.0, 14.0, "9,999,999 z"),
        ];
        let s = parse_store(&lines, &mut db);
        assert!(!s.npc && s.usable(), "{:?}", s);
        assert_eq!(s.kind, Some(StoreKind::Vending));
        assert_eq!(s.merchant.as_deref(), Some("GeForce"));
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert!(rows.contains(&("Old Blue Box", 9_999)) && rows.contains(&("Pupa Card", 475_000)), "{rows:?}");
        // The same window with its title bar covered (a tooltip over it) tells no player: its
        // prices decide, as in an NPC's window.
        lines.remove(0);
        assert!(parse_store(&lines, &mut db).npc);
        // A buying store's title too ("Buying Shop - Name"): someone buying boxes at 9,000 z.
        let buying = window(&[&[("Buying Shop - Kistenkaeufer", 20.0)], &[("Old Blue Box", 20.0), ("x 50", 220.0), ("9,000 z", 300.0)], &[("Sell", 200.0), ("Cancel", 260.0)]]);
        let s = parse_store(&buying, &mut db);
        assert!(!s.npc && s.usable() && s.kind == Some(StoreKind::Buying), "{:?}", s);
        assert_eq!(s.merchant.as_deref(), Some("Kistenkaeufer"));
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
        let lines = window(&[&[("Merchant Shop - Bandito", 20.0)], &[("Elunium", 20.0), ("5 ea", 180.0), ("120,000 z", 240.0)], &[("Buy", 150.0)]]);
        let mut reads = 0;
        let mut ocr = |_: &Rgba| {
            reads += 1;
            Some(lines.clone())
        };
        // The client's descriptions read (see `the_rows_wait_for_the_clients_descriptions`).
        let mut w = ShopWatch { loading: Some(|| false), ..Default::default() };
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

    /// The player's own store (its "Shop Name" field): nothing goes while its window is open, a
    /// price may still be typed; when it closes and the client asks where the store stands, its
    /// rows go as the last read showed them, as the player's own (`Outcome::own`, the tracker
    /// names his character as their merchant).
    #[test]
    fn own_store_goes_when_its_window_closes() {
        let mut db = Prices::embedded();
        let f = frame_with_window(200, 100, 320, 180);
        let typing = window(&[&[("Vending", 20.0)], &[("Shop Name", 20.0)], &[("Elunium", 20.0), ("5 ea", 180.0), ("12,000 z", 240.0)]]);
        let typed = window(&[&[("Vending", 20.0)], &[("Shop Name", 20.0)], &[("Elunium", 20.0), ("5 ea", 180.0), ("120,000 z", 240.0)]]);
        let question = window(&[&[("message", 20.0)], &[("Would you like to set up a vending shop h", 20.0)], &[("ere?", 20.0)]]);
        let reads = std::cell::RefCell::new(vec![typing, typed, question]);
        let mut ocr = |_: &Rgba| {
            let mut r = reads.borrow_mut();
            Some(if r.len() > 1 { r.remove(0) } else { r[0].clone() })
        };
        let mut w = ShopWatch { loading: Some(|| false), ..Default::default() };
        // Typed in the window: it changes.
        for (at, f) in [(10.0, f.clone()), (14.0, frame_with_window(200, 100, 320, 181)), (18.0, frame_with_window(200, 100, 320, 181)), (22.0, frame_with_window(200, 100, 320, 181))] {
            let o = w.scan(&f, at, &mut db, false, &mut ocr);
            assert!(o.rows.is_empty(), "the price may still be typed: {:?}", o.rows);
        }
        let mut gone = Outcome::default();
        for at in [26.0, 27.0, 28.0, 29.0] {
            if gone.rows.is_empty() {
                gone = w.scan(&frame_with_window(100, 400, 320, 150), at, &mut db, false, &mut ocr);
            }
        }
        let rows: Vec<(&str, u64)> = gone.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert_eq!(rows, [("Elunium", 120_000)], "{:?}", gone.notes);
        assert!(gone.own && gone.kind == Some(StoreKind::Vending) && gone.merchant.is_none(), "{gone:?}");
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
    /// The game's UI scaling on: every store window of the market walks (`fixtures/market`, 391
    /// pictures with their OCR lines on 18.10.2026: stores, buying stores, item windows, the Shop
    /// Search, costumes, forged pieces) shown as a client with the scaling on shows it
    /// (`uiscale::as_the_game`, at 130 %, every other one at 117 %) and undone as the tracker undoes it reads as the picture itself: its prices from the
    /// pixels, its picked row, the Shop Search's titles, names and pictures, the item window with
    /// its slots. At 130 % one row of the Shop Search went with the bound of the ink at 90
    /// (`is_ink`), the slots of the item windows with the colours a step off at most
    /// (`same_colour`); measured besides at 110, 125 and 150 %, nothing differs.
    #[test]
    fn every_store_window_reads_the_same_with_the_ui_scaling_undone() {
        crate::skip_without_fixtures!();
        let there = client_there();
        let mut db = Prices::embedded();
        let dir = crate::testdata::path().join("market");
        let mut stems: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_suffix("_panel.txt").map(str::to_string))
            .filter(|s| dir.join(format!("{s}_panel.png")).is_file())
            .collect();
        stems.sort();
        assert!(stems.len() >= 300, "{} Aufnahmen", stems.len());
        let mut differ = Vec::new();
        for stem in &stems {
            let (img, lines) = capture(stem);
            // By the name, not by the place in the folder: a picture added by another session
            // (nine on 18.10.2026 at 11:47) moved every later one to the other setting.
            let percent = if stem.bytes().map(u32::from).sum::<u32>() % 2 == 0 { 130 } else { 117 };
            let (w, h) = (img.w * percent / 100, img.h * percent / 100);
            let big = crate::uiscale::as_the_game(&img, w, h, 0..0, 0.0);
            let s = crate::uiscale::Stretch { inner: (img.w, img.h), outer: (w, h), steps: (32, 32) };
            let (back, _) = s.grab(0, 0, img.w, img.h, None, |x, y, cw, ch| Some(big.crop(x as i32, y as i32, cw, ch))).unwrap();
            let read = |pic: &Rgba, db: &mut Prices| {
                let band = picked_band(pic);
                let prices = price_cells(&panel_for_ocr(pic, band));
                let search = parse_search_pictured(pic, &lines, db);
                let info = parse_item_info_pictured(&lines, pic, db);
                let slots = info.as_ref().filter(|_| there).and_then(|i| read_slots(pic, &i.anchor, i.cards.len()));
                format!("{band:?}\n{prices:?}\n{search:?}\n{info:?}\n{slots:?}")
            };
            // The cursor's tooltip over a slot ("INT +1", "MHP +100") is not read from the
            // undone picture at 117 %, so that one read tells no slots; the next read without
            // the tooltip does. Every other picture reads the same at 130 and at 117 % (all 400
            // measured at both on 18.10.2026). The captures of 18.10.2026 10:51 come from a client
            // at 117 % already, read back once: stretched again they are no picture the game draws.
            let tooltip = ["1017-2248342-w0", "1017-2248380-w0"].contains(&stem.as_str()) && percent == 117;
            if read(&img, &mut db) != read(&back, &mut db) && !tooltip && !stem.starts_with("1018-1051") {
                differ.push(format!("{stem} ({percent} %)"));
            }
        }
        assert!(differ.is_empty(), "anders gelesen: {differ:?}");
    }

    /// DeMone's store as the operator's tracker read it on 20.11.2026 at 23:03:24: another window
    /// over the store's lower rows hid the end of the Mobster Card's price (",000 Z") and its
    /// amount, and the OCR read "125,000" for 125,000,000 z. That row waits for a read that shows
    /// the price with its "z"; the rows above, shown whole, stay.
    #[test]
    fn a_price_cut_on_its_right_waits_for_its_z() {
        let mut db = Prices::embedded();
        let line = |text: &str, x: f32, y: f32, w: f32| TextLine { text: text.into(), x, y, w, h: 12.0 };
        let lines = vec![
            line("Merchant Shop - DeMone", 16.0, 18.0, 140.0),
            line("+9 Subjugation Team's Armor", 76.0, 77.0, 160.0),
            line("17/000,000 z", 188.0, 77.0, 74.0),
            line("x1", 265.0, 77.0, 14.0),
            line("Mobster Card", 76.0, 335.0, 80.0),
            line("125,000", 188.0, 335.0, 44.0),
        ];
        let s = parse_store(&lines, &mut db);
        assert_eq!(s.merchant.as_deref(), Some("DeMone"));
        assert_eq!(s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect::<Vec<_>>(), [("+9 Subjugation Team's Armor", 17_000_000)]);
        // The next read shows the price whole (from the pixels, "N z"): the row comes.
        let mut whole = lines.clone();
        whole[5] = line("125,000,000 z", 188.0, 335.0, 74.0);
        let s = parse_store(&whole, &mut db);
        assert!(s.rows.iter().any(|r| r.item == "Mobster Card" && r.price == 125_000_000), "{:?}", s.rows);
        // The setup window of the player's own store writes its prices without "Z".
        let own = vec![line("Vend a Shop", 16.0, 18.0, 80.0), line("Mobster Card", 76.0, 77.0, 80.0), line("125,000,000", 188.0, 77.0, 74.0)];
        let s = parse_store(&own, &mut db);
        assert!(s.own, "{s:?}");
        assert_eq!(s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect::<Vec<_>>(), [("Mobster Card", 125_000_000)]);
    }

    /// The rule above against the hand-checked captures of the market walks (`fixtures/market`,
    /// `X_truth.json`), each read as the tracker reads it (the prices from the pixels put in, the
    /// prices cut on their left out): no price of a store's row the truth shows is left waiting
    /// for a "z" the read shows.
    #[test]
    fn no_row_of_the_market_walks_waits_for_a_z() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path().join("market");
        let mut db = Prices::embedded();
        let (mut captures, mut rows) = (0, 0);
        let (mut waiting, mut lost) = (Vec::new(), Vec::new());
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix("_truth.json").map(str::to_string)).collect();
        names.sort();
        for stem in &names {
            if !dir.join(format!("{stem}_panel.png")).is_file() || !dir.join(format!("{stem}_panel.txt")).is_file() {
                continue;
            }
            let truth: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{stem}_truth.json"))).unwrap()).unwrap();
            let prices: Vec<u64> = truth["windows"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|w| w["kind"] == "vending" || w["kind"] == "buying")
                .flat_map(|w| w["rows"].as_array().unwrap().iter().filter_map(|r| r["price"].as_u64()))
                .collect();
            captures += 1;
            let (img, mut lines) = capture(stem);
            let (cells, cut) = price_scan(&panel_for_ocr(&img, picked_band(&img)));
            without_cut_prices(&mut lines, &cut);
            with_pixel_prices(&mut lines, &cells);
            NO_Z.with(|v| v.borrow_mut().clear());
            rows += parse_store(&lines, &mut db).rows.len();
            for (item, price) in NO_Z.with(|v| v.take()) {
                let seen = format!("{stem}: {item} {price}");
                if prices.contains(&price) {
                    lost.push(seen.clone());
                }
                waiting.push(seen);
            }
        }
        eprintln!("{captures} Aufnahmen, {rows} Zeilen gelesen, {} warten auf ihr z: {waiting:#?}", waiting.len());
        assert!(captures >= 300, "{captures}");
        assert!(lost.is_empty(), "richtige Preise ohne z: {lost:#?}");
    }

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

    /// Helly's leechyy selling loot to an NPC in Comodo (23.10.2026 16:08:52, recording
    /// 1023-1608521-w0 as `markt_npc_verkauf_*`): the window "Available Items to sell" with seven
    /// items, their amounts and "Sell", the Status window beside it. Read as another player's
    /// buying store whose merchant never came ("Kauf-Shop: Händler nicht gelesen" 477 times that
    /// day). With the title from the read of the title bar it is the NPC's window.
    #[test]
    fn the_npc_sale_window_is_no_buying_store() {
        crate::skip_without_fixtures!();
        let read = |name: &str| -> Vec<TextLine> {
            std::fs::read_to_string(crate::testdata::path().join(name))
                .unwrap()
                .lines()
                .filter_map(|l| {
                    let (pos, t) = l.split_once(" | ")?;
                    let n: Vec<f32> = pos.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                    (n.len() == 4).then(|| TextLine { text: t.to_string(), x: n[0], y: n[1], w: n[2], h: n[3] })
                })
                .collect()
        };
        let mut db = Prices::embedded();
        let mut lines = read("markt_npc_verkauf_panel.txt");
        let before = parse_store(&lines, &mut db);
        assert!(before.usable() || before.kind == Some(StoreKind::Buying), "as live: {before:?}");
        with_title(&mut lines, &read("markt_npc_verkauf_titel.txt"));
        let s = parse_store(&lines, &mut db);
        assert!(s.npc && !s.usable(), "{s:?}");
        assert!(!others_store(&lines, &mut db));
    }

    /// The setup windows of Mafioso's own stores, opened with the Purchase and Vending Part Timer
    /// items (17.10.2026): "Opening purchase shop" at 14:19 (two Baby Shark Cards for 3,000,000,
    /// a Shark Family Card for 4,000,000) and "Vend a Shop" at 14:20 (a Baby Shark Card for
    /// 9,500,000 in green, a Shark Family Card for 12,000,000 in red). The OCR read the green
    /// price "g, 500,000", missed the second row's "Price:" and read the after-tax "Actual
    /// Price: 11, 400,000": the prices come from the pixels, the after-tax ones go.
    #[test]
    fn the_setup_windows_of_the_own_store_give_its_rows() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let mut read = |stem: &str| {
            let (img, lines) = capture(stem);
            let read = read_window(&img, &mut db, &mut |_: &Rgba| Some(lines.clone())).unwrap();
            let s = parse_store(&read.lines, &mut db);
            let rows: Vec<(String, u64)> = s.rows.iter().map(|r| (r.item.clone(), r.price)).collect();
            (s.kind, s.own, rows, read.lines)
        };
        let (kind, own, rows, lines) = read("1017-1420145-w0");
        assert_eq!((kind, own), (Some(StoreKind::Vending), true), "{lines:?}");
        assert_eq!(rows, [("Baby Shark Card".to_string(), 9_500_000), ("Shark Family Card".to_string(), 12_000_000)], "{lines:?}");
        let (kind, own, rows, lines) = read("1017-1419142-w0");
        assert_eq!((kind, own), (Some(StoreKind::Buying), true), "{lines:?}");
        assert_eq!(rows, [("Baby Shark Card".to_string(), 3_000_000), ("Shark Family Card".to_string(), 4_000_000)], "{lines:?}");
    }

    /// Setup windows whose title the OCR read with the window's icon as a star: Mafioso's "*Vend
    /// a Shop" of 19:11:54 (a Shark Family Card for 8,500,000, a Baby Shark Card for 9,999,999,
    /// both green, the OCR read "8, 500,000" and "g, ggg,ggg" and neither "Price:"), and
    /// RiceCakeSeller's of 13:51 under his "*Available Items for Vending" (ten rows, red and blue,
    /// the last price still typed: "99,999" with the cursor after it, no "Name" read). Taken for
    /// the note under the list, the star left no row but those with a "Price:" read: the reading
    /// of 1.3.177 made Mafioso's Shark Family Card 500,000 z for 8 and lost his Baby Shark Card,
    /// and four of RiceCakeSeller's rows. A shop sign beside the window at a row's height
    /// ("Books 7% ASPD", his "Vend a Shop" of 20:54) gives the row no amount.
    #[test]
    fn setup_windows_under_a_title_with_a_star() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let mut read_lines = |img: &Rgba, lines: Vec<TextLine>| {
            let read = read_window(img, &mut db, &mut |_: &Rgba| Some(lines.clone())).unwrap();
            let s = parse_store(&read.lines, &mut db);
            let rows: Vec<(String, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.clone(), r.price, r.amount)).collect();
            (s.kind, s.own, rows, read.lines)
        };
        let mafioso = [("Shark Family Card".to_string(), 8_500_000, None), ("Baby Shark Card".to_string(), 9_999_999, None)];
        let (img, all) = capture("1017-1911541-w0");
        let (kind, own, rows, lines) = read_lines(&img, all.clone());
        assert_eq!((kind, own), (Some(StoreKind::Vending), true), "{lines:?}");
        assert_eq!(rows, mafioso, "{lines:?}");
        // The rows' "Actual" not read either: the items' names under the "Name" are the rows.
        let (_, _, rows, lines) = read_lines(&img, all.into_iter().filter(|l| !l.text.starts_with("Actual")).collect());
        assert_eq!(rows, mafioso, "{lines:?}");
        let mut read = |stem: &str| {
            let (img, lines) = capture(stem);
            read_lines(&img, lines)
        };
        let (kind, own, rows, lines) = read("1017-1351364-w0");
        assert_eq!((kind, own), (Some(StoreKind::Vending), true), "{lines:?}");
        let want = [
            ("+10 Nordfeld Platinum Helm", 69_999_999),
            ("+9 Nordium Plate", 69_999_999),
            ("Hill Patrol Boots", 444_444),
            ("Archeologist's Shoes", 444_444),
            ("Hill Patrol Boots", 444_444),
            ("Nordfeld Soldier's Armor", 555_555),
            ("Hill Patrol Boots", 666_666),
            ("Nordium Plate", 666_666),
            ("Nordium Plate", 666_666),
        ];
        assert_eq!(rows.iter().map(|(i, p, _)| (i.as_str(), *p)).collect::<Vec<_>>(), want, "{lines:?}");
        // The counts on the icons, as far as the OCR read them ("1 Hill Patrol Boots"): one each.
        assert!(rows.iter().all(|r| r.2.is_none_or(|a| a == 1)), "{rows:?}");
        let (_, own, rows, lines) = read("1017-2054224-w0");
        assert!(own, "{lines:?}");
        assert_eq!(rows, [("Guard's Boots".to_string(), 1_000_000, None), ("Nordium Plate".to_string(), 1_000_000, None), ("Hill Patrol Boots".to_string(), 1_500_000, Some(1))], "{lines:?}");
    }

    /// The own store's rows go when the client shows it opened, as the last read of its setup
    /// window showed them, with `Outcome::own`; while the window is open (the player still
    /// typing) nothing goes. Mafioso's vending shop, 17.10.2026: the "Vend a Shop" (14:20:14),
    /// then the Part Timer's question where it stands (14:20:37). Closed without that question
    /// ("Cancel"), its rows go nowhere.
    #[test]
    fn the_own_store_goes_once_the_game_opened_it() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let setup = |w: &mut ShopWatch, db: &mut Prices, at: f64| {
            for k in 0..4 {
                let (f, mut ocr) = scene(&[("1017-1420145-w0", 300, 200)]);
                let o = w.scan(&f, at + k as f64, db, false, &mut ocr);
                assert!(o.rows.is_empty(), "{:?}", o.rows);
            }
        };
        let rows = |o: &Outcome| o.rows.iter().map(|r| (r.item.clone(), r.price)).collect::<Vec<_>>();
        // Opened: the question, then the window gone.
        let mut w = watch();
        setup(&mut w, &mut db, 10.0);
        let mut got = Vec::new();
        let (f, mut ocr) = scene(&[("1017-1420375-w0", 500, 300)]);
        for k in 0..3 {
            got.push(w.scan(&f, 15.0 + k as f64, &mut db, false, &mut ocr));
        }
        let (f, mut ocr) = scene(&[]);
        for k in 0..3 {
            got.push(w.scan(&f, 18.0 + k as f64, &mut db, false, &mut ocr));
        }
        let out: Vec<&Outcome> = got.iter().filter(|o| !o.rows.is_empty()).collect();
        assert_eq!(out.len(), 1, "{:?}", got.iter().flat_map(|o| o.notes.clone()).collect::<Vec<_>>());
        assert_eq!(rows(out[0]), [("Baby Shark Card".to_string(), 9_500_000), ("Shark Family Card".to_string(), 12_000_000)]);
        assert!(out[0].own && out[0].kind == Some(StoreKind::Vending) && out[0].merchant.is_none() && out[0].checked.is_empty(), "{:?}", out[0]);
        // Left with "Cancel": no question; after a minute the rows are dropped.
        let mut w = watch();
        setup(&mut w, &mut db, 10.0);
        let (f, mut ocr) = scene(&[]);
        let mut notes = Vec::new();
        for at in [15.0, 16.0, 17.0, 50.0, 80.0, 81.0] {
            let o = w.scan(&f, at, &mut db, false, &mut ocr);
            assert!(o.rows.is_empty(), "{:?}", o.rows);
            notes.extend(o.notes);
        }
        assert!(notes.iter().any(|n| n.starts_with("verworfen: 2 Zeilen des eigenen Verkaufsstands, das Spiel hat ihn nicht eröffnet")), "{notes:?}");
        // A question long before the setup window opened is another store's.
        let mut w = watch();
        let (f, mut ocr) = scene(&[("1017-1420375-w0", 500, 300)]);
        w.scan(&f, 1.0, &mut db, false, &mut ocr);
        setup(&mut w, &mut db, 30.0);
        let (f, mut ocr) = scene(&[]);
        for at in [35.0, 36.0, 37.0, 70.0, 100.0] {
            assert!(w.scan(&f, at, &mut db, false, &mut ocr).rows.is_empty());
        }
    }

    /// The window of the player's own purchase shop ("Items I'm buying shop list", Mafioso
    /// 17.10.2026 14:27:00, beside his "Basic Information") tells that a purchase shop of his is
    /// open, nothing of a vending shop: a "Vend a Shop" (14:20:14) left with "Cancel" while it is
    /// open goes nowhere (up to 1.3.177 it went as opened), an "Opening purchase shop" (14:19:14)
    /// followed by it goes. The Part Timer's question (14:20:37) goes to the setup closed last: a
    /// purchase setup left with "Cancel" just before a vending shop opened went with it as well.
    #[test]
    fn the_own_buying_list_tells_a_purchase_shop_opened_and_no_other() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let run = |w: &mut ShopWatch, db: &mut Prices, shots: &[(&str, u32, u32)], times: &[f64]| -> Vec<Outcome> {
            let (f, mut ocr) = scene(shots);
            times.iter().map(|&at| w.scan(&f, at, db, false, &mut ocr)).collect()
        };
        let setup = |w: &mut ShopWatch, db: &mut Prices, stem: &str, at: f64| {
            let got = run(w, db, &[(stem, 300, 200)], &[at, at + 1.0, at + 2.0, at + 3.0]);
            assert!(got.iter().all(|o| o.rows.is_empty()), "{:?}", got.iter().map(|o| &o.rows).collect::<Vec<_>>());
        };
        let rows = |got: &[Outcome]| got.iter().flat_map(|o| o.rows.iter().map(move |r| (r.item.clone(), r.price, o.kind, o.own))).collect::<Vec<_>>();
        let notes = |got: &[Outcome]| got.iter().flat_map(|o| o.notes.clone()).collect::<Vec<_>>();
        const LIST: (&str, u32, u32) = ("1017-1427008-w0", 0, 0);
        // The vending setup left, the own purchase shop's window open.
        let mut w = watch();
        setup(&mut w, &mut db, "1017-1420145-w0", 10.0);
        let got = run(&mut w, &mut db, &[LIST], &[15.0, 16.0, 17.0, 30.0, 50.0, 80.0, 81.0]);
        assert!(rows(&got).is_empty(), "{:?}", rows(&got));
        assert!(notes(&got).iter().any(|n| n.starts_with("verworfen: 2 Zeilen des eigenen Verkaufsstands, das Spiel hat ihn nicht eröffnet")), "{:?}", notes(&got));
        // The purchase setup, then its window.
        let mut w = watch();
        setup(&mut w, &mut db, "1017-1419142-w0", 10.0);
        let got = run(&mut w, &mut db, &[LIST], &[15.0, 16.0, 17.0, 18.0]);
        let buying = Some(StoreKind::Buying);
        assert_eq!(rows(&got), [("Baby Shark Card".to_string(), 3_000_000, buying, true), ("Shark Family Card".to_string(), 4_000_000, buying, true)], "{:?}", notes(&got));
        // The purchase setup left, then the vending shop set up and opened.
        let mut w = watch();
        setup(&mut w, &mut db, "1017-1419142-w0", 10.0);
        let mut got = run(&mut w, &mut db, &[], &[15.0, 16.0, 17.0]);
        setup(&mut w, &mut db, "1017-1420145-w0", 20.0);
        got.extend(run(&mut w, &mut db, &[("1017-1420375-w0", 500, 300)], &[25.0, 26.0, 27.0]));
        got.extend(run(&mut w, &mut db, &[], &[28.0, 29.0, 30.0, 90.0, 91.0]));
        let vending = Some(StoreKind::Vending);
        assert_eq!(rows(&got), [("Baby Shark Card".to_string(), 9_500_000, vending, true), ("Shark Family Card".to_string(), 12_000_000, vending, true)], "{:?}", notes(&got));
        assert!(notes(&got).iter().any(|n| n.starts_with("verworfen: 2 Zeilen des eigenen Kauf-Shops, das Spiel hat ihn nicht eröffnet")), "{:?}", notes(&got));
    }

    /// A forged piece whose row cuts its maker's name ("+9 Very Very Ver" over "y StrongBonkji"
    /// and "...", the maker blue, 179369_panel.png; the maker replaced): the refine, the star
    /// crumbs and the maker's start, no item. A name with anything else is none.
    #[test]
    fn a_row_that_cuts_its_makers_name() {
        let n = |lines: &[&str], blue: &[&str], cut: bool| NameLines {
            lines: lines.iter().map(|l| l.to_string()).collect(),
            blue: blue.iter().map(|m| m.chars().map(|c| c == 'B').collect()).collect(),
            top: 0,
            cut,
        };
        let vvv = Some("Very Very Very Strong".to_string());
        let want = CutName { text: "+9 Very Very Very StrongBandito...".into(), refine: 9, stars: vvv.clone(), maker: "Bandito".into() };
        assert_eq!(cut_name(&n(&["+9 Very Very Ver", "y StrongBandito"], &["................", "........BBBBBBB"], true)), Some(want));
        // Not cut short: a name `pixel_name` reads, or none.
        assert_eq!(cut_name(&n(&["+9 Very Very Ver", "y StrongBandito"], &["................", "........BBBBBBB"], false)), None);
        // Black after the maker: the start of the item ("sGl"), which `pixel_name` reads.
        assert_eq!(cut_name(&n(&["Very Very Very St", "rongBanditosGl"], &[".................", "....BBBBBBB..."], true)), None);
        // No blue, or other words in front of it.
        assert_eq!(cut_name(&n(&["Weapon +9 Refin", "ement Guaran"], &["...............", "............"], true)), None);
        assert_eq!(cut_name(&n(&["Old Bandito"], &["....BBBBBBB"], true)), None);
        assert_eq!(cut_name(&n(&["+21 Bandito"], &["....BBBBBBB"], true)), None);
        // A maker's name with a space, where the client wraps it.
        let spaced = cut_name(&n(&["Very StrongBan", "dito The"], &["...........BBB", "BBBB.BBB"], true)).expect("a cut name");
        assert_eq!((spaced.refine, spaced.stars.as_deref(), spaced.maker.as_str()), (0, Some("Very Strong"), "Bandito The"));
        // The element follows the maker's name ("s Fire"): a word in front of it is none of the
        // forge's.
        assert_eq!(cut_name(&n(&["Very Strong Fire Ban", "dito The"], &[".................BBB", "BBBB.BBB"], true)), None);
        // Only the maker, no forge's words: a name long enough to be cut.
        assert_eq!(cut_name(&n(&["Merchant-Sellers-G", "uild"], &["BBBBBBBBBBBBBBBBBB", "BBBB"], true)).map(|k| (k.refine, k.stars, k.maker)), Some((0, None, "Merchant-Sellers-Guild".to_string())));
        // Longer than a character's name may be: no maker.
        assert_eq!(cut_name(&n(&["Merchant-Sellers-Gr", "eatGuild"], &["BBBBBBBBBBBBBBBBBBB", "BBBBBBBB"], true)), None);
    }

    #[test]
    fn a_real_row_that_cuts_its_makers_name() {
        crate::skip_without_fixtures!();
        let (img, _) = capture("179369");
        let cell = price_cells(&img).into_iter().find(|c| c.value == 79_999_999).expect("the +9 Saber's price");
        let k = pixel_name_lines(&img, &cell).and_then(|n| cut_name(&n)).expect("its name, the maker cut");
        assert_eq!((k.refine, k.stars.as_deref()), (9, Some("Very Very Very Strong")));
        assert!(k.maker.len() >= 4 && k.text == format!("+9 Very Very Very Strong{}...", k.maker), "{k:?}");
        // The forged Saber of whole name in the same store (178844, where no tooltip covers it) is none.
        let (img, _) = capture("178844");
        let whole = price_cells(&img).into_iter().find(|c| c.value == 6_555_555).expect("the other Saber's price");
        assert!(pixel_name_lines(&img, &whole).is_some_and(|n| cut_name(&n).is_none()));
    }

    /// Item windows whose title the window cut after the forge's words: "+9 Very Very Very
    /// StrongBon..." (179119_panel.png, the maker cut) and "Very Very Very StrongSellroys..." (179437,
    /// the item cut off): the item by the description, the maker as far as shown.
    #[test]
    fn a_cut_forged_title_is_told_by_its_description() {
        crate::skip_without_fixtures!();
        if crate::itemdesc::all_descriptions(std::time::Duration::from_secs(30)).is_none() {
            eprintln!("kein Client: Test übersprungen");
            return;
        }
        let mut db = Prices::embedded();
        let info = parse_item_info(&capture("179119").1, &mut db).expect("the +9 Saber's window");
        assert_eq!((info.item.as_str(), info.stars.as_deref(), info.element.as_deref(), info.maker_cut), ("+9 Saber", Some("Very Very Very Strong"), None, true));
        assert!(info.maker.as_deref().is_some_and(|m| m.len() > 4 && m.ends_with("...")), "{:?}", info.maker);
        let info = parse_item_info(&capture("179437").1, &mut db).expect("the Saber's window");
        assert_eq!((info.item.as_str(), info.stars.as_deref(), info.maker_cut), ("Saber", Some("Very Very Very Strong"), true));
        // A whole title stays as it was: no cut maker.
        let info = parse_item_info(&capture("2643").1, &mut db).expect("the forged Gladius' window");
        assert!(!info.maker_cut && info.maker.is_some());
        // The same cut title over another description: that item, if one of the game.
        let mut other = capture("179119").1;
        other.retain(|l| !(l.x > 700.0 && l.y > 120.0 && l.y < 200.0));
        assert!(parse_item_info(&other, &mut db).is_none_or(|i| i.item != "+9 Saber" || !i.maker_cut), "the description's first lines gone: no item for sure");
    }

    #[test]
    fn a_store_rows_name_is_read_from_its_pixels() {
        let mut db = Prices::embedded();
        // A row as another player's vending window draws it: the price's digits at (200, 40) to
        // 261, the name's pen 185 left of that, a name of one line at the price's top, one of two
        // 6 rows above and 13 below.
        let price = PriceCell { rect: Rect { x: 200, y: 40, w: 61, h: 11 }, value: 23_666_666 };
        let row = |texts: &[(i32, i32, &str, [u8; 4])]| {
            let mut img = Rgba::new(300, 90);
            img.data.fill(255);
            for &(pen, top, text, color) in texts {
                uifont::paint(&mut img, pen, top, text, color).expect(text);
            }
            img
        };
        let black = [0, 0, 0, 255];
        let blue = [66, 66, 231, 255];
        let dots = |img: &mut Rgba, at: u32, top: u32| {
            for k in 0..3 {
                for r in 9..11 {
                    let i = (((top + r) * img.w + at + 4 * k) * 4) as usize;
                    img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
                }
            }
        };
        let read = |img: &Rgba, db: &mut Prices| pixel_name_lines(img, &price).and_then(|n| pixel_name(&n, db, &|_: &[&str]| None).map(|t| (n.lines, n.top, n.cut, t)));
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // One line.
        let img = row(&[(76, 40, "Saber", black)]);
        assert_eq!(read(&img, &mut db), Some((s(&["Saber"]), 40, false, "Saber".to_string())));
        // Two lines broken in a word, cut short: "..." two columns after the last letter, a row
        // higher than the font's dots. The item is the one whose name starts so.
        let mut img = row(&[(76, 34, "Armor +8 Refinem", black), (76, 47, "ent Guarante", black)]);
        dots(&mut img, (76 + uifont::width("ent Guarante").unwrap() + 2) as u32, 47);
        let (lines, top, cut, name) = read(&img, &mut db).expect("the name");
        assert_eq!((lines, top, cut, name.as_str()), (s(&["Armor +8 Refinem", "ent Guarante"]), 34, true, "Armor +8 Refinement Guarante..."));
        assert_eq!(market_piece_in_row(&row_name(&name), &mut db).map(|p| p.0).as_deref(), Some("Armor +8 Refinement Guarantee Ticket"));
        // The dots a column off are no mark of the client's: nothing.
        let mut img = row(&[(76, 34, "Armor +8 Refinem", black), (76, 47, "ent Guarante", black)]);
        dots(&mut img, (76 + uifont::width("ent Guarante").unwrap() + 3) as u32, 47);
        assert_eq!(read(&img, &mut db), None);
        // Broken at a space: the space starts the second line, four columns in.
        let img = row(&[(76, 34, "[Costume] Golden", black), (80, 47, "Majestic Goat", black)]);
        assert_eq!(read(&img, &mut db).map(|r| r.3).as_deref(), Some("[Costume] Golden Majestic Goat"));
        // A space at the end of the first line shows nowhere: the item tells.
        let img = row(&[(76, 34, "Boulder Dwarf Squad", black), (76, 47, "Leader Card", black)]);
        assert_eq!(read(&img, &mut db).map(|r| r.3).as_deref(), Some("Boulder Dwarf Squad Leader Card"));
        let img = row(&[(76, 34, "Nordfeld Soldier's A", black), (76, 47, "rmor", black)]);
        assert_eq!(read(&img, &mut db).map(|r| r.3).as_deref(), Some("Nordfeld Soldier's Armor"));
        // A name that fills the first line of two alone.
        let img = row(&[(76, 34, "+7 Nordfeld Mantle", black)]);
        assert_eq!(read(&img, &mut db).map(|r| (r.0, r.3)), Some((s(&["+7 Nordfeld Mantle"]), "+7 Nordfeld Mantle".to_string())));
        // A forged piece: the maker in blue is just the blue letters, the "s" after it black.
        let mut texts = vec![(76, 34, "Very Very Very Str", black), (76, 47, "ong", black)];
        let after = 76 + uifont::width("ong").unwrap();
        texts.push((after, 47, "Sellroy", blue));
        texts.push((after + uifont::width("Sellroy").unwrap(), 47, "sSaber", black));
        let img = row(&texts);
        let (lines, _, _, name) = read(&img, &mut db).expect("the forged Saber");
        assert_eq!((lines, name.as_str()), (s(&["Very Very Very Str", "ongSellroysSaber"]), "Very Very Very StrongSellroysSaber"));
        let n = pixel_name_lines(&img, &price).unwrap();
        assert_eq!(n.blue[1].iter().map(|&b| b as u8).collect::<Vec<_>>(), [0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0]);
        let c = crate::market::crafted_piece(&name, &mut db).expect("a crafted piece");
        assert_eq!((c.item.as_str(), c.maker.as_str()), ("Saber", "Sellroy"));
        // The pixels do not give it: a pen off, a stray pixel (the cursor), a tooltip's grey
        // over the row, a count of three digits over the name's first columns.
        assert_eq!(read(&row(&[(79, 40, "Saber", black)]), &mut db), None);
        for (x, y, c) in [(150, 45, [0, 0, 0]), (150, 60, [0, 0, 0]), (120, 36, [120, 120, 120]), (75, 50, [0, 0, 0])] {
            let mut img = row(&[(76, 40, "Saber", black)]);
            let i = ((y * img.w + x) * 4) as usize;
            img.data[i..i + 3].copy_from_slice(&c);
            assert_eq!(read(&img, &mut db), None, "{x} {y}");
        }
        // Ink below the row's area belongs to the next row: the name is read all the same.
        let img = row(&[(76, 40, "Saber", black), (76, 66, "Hood", black)]);
        assert_eq!(read(&img, &mut db).map(|r| r.3).as_deref(), Some("Saber"));
        // A stack count of three digits over the icon, its last digit under the first letter of
        // the name ("178" and "Wind of Verdure" of 12152_panel.png): the letter may share the
        // digit's ink, the rest is read exactly. Of a second line too.
        let counted = |texts: &[(i32, i32, &str, [u8; 4])], digits: &str| {
            let mut img = row(texts);
            for (x, y) in count_ink(&(261 - COUNT_DX, 40 + COUNT_DY, digits.to_string())) {
                let i = ((y as u32 * img.w + x as u32) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
            img
        };
        let img = counted(&[(76, 40, "Wind of Verdure", black)], "178");
        assert_eq!(icon_count(&img, &price), Some(178));
        assert_eq!(read(&img, &mut db).map(|r| r.3).as_deref(), Some("Wind of Verdure"));
        let img = counted(&[(76, 40, "Oridecon", black)], "200");
        assert_eq!(read(&img, &mut db).map(|r| r.3).as_deref(), Some("Oridecon"));
        let img = counted(&[(76, 34, "Advanced Boulder D", black), (76, 47, "warf Token", black)], "412");
        assert_eq!(read(&img, &mut db).map(|r| r.3).as_deref(), Some("Advanced Boulder Dwarf Token"));
        // A count of two digits stands where the place of a third shows the ground; a box over
        // that place (a hovered name's, over "133" of 1015-0837194-w0_panel.png) may hide one.
        let mut img = counted(&[(76, 40, "Saber", black)], "13");
        assert_eq!(icon_count(&img, &price), Some(13));
        for y in 44..60u32 {
            for x in 72..120u32 {
                let i = ((y * img.w + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[90, 90, 90]);
            }
        }
        assert_eq!(icon_count(&img, &price), None);
        // A stray pixel under the digits is still no part of anything.
        let mut img = counted(&[(76, 40, "Oridecon", black)], "200");
        let i = ((57 * img.w + 76) * 4) as usize;
        img.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
        assert_eq!(read(&img, &mut db), None);
    }

    #[test]
    fn a_stores_names_come_from_the_pixels() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let read = |stem: &str, db: &mut Prices| {
            let (img, lines) = capture(stem);
            let first = std::cell::Cell::new(true);
            let mut ocr = |_: &Rgba| Some(if first.replace(false) { lines.clone() } else { Vec::new() });
            read_window(&img, db, &mut ocr).expect("a read")
        };
        // 178844_panel.png: the OCR reads "Armor +8 Refinem", "t Guarante" and "en" for the
        // wrapped name, the pixels "Armor +8 Refinem" over "ent Guarante...".
        let r = read("178844", &mut db);
        let names: Vec<&str> = r.lines.iter().filter(|l| l.x == 76.0).map(|l| l.text.as_str()).collect();
        assert_eq!(
            names,
            [
                "[Costume] Soulless Wing",
                "[Costume] Orbiting Skull",
                "Weapon +9 Refinement Guaran...",
                "Weapon +8 Refinement Guaran...",
                "Armor +8 Refinement Guarante...",
                "Weapon +7 Refinement Guaran...",
                "Very Very Very StrongSellroysSaber",
                "[Costume] Golden Majestic Goat",
                "Saber",
                "Armor +7 Refinement Guarante...",
            ]
        );
        let s = parse_store(&r.lines, &mut db);
        let rows: Vec<(&str, u64, Option<u32>)> = s.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
        assert!(rows.contains(&("Armor +8 Refinement Guarantee Ticket", 23_666_666, Some(2))), "{rows:?}");
        assert_eq!(rows.len(), 9, "{rows:?}");
        // The forged Saber as its maker's piece; the one whose maker's name is cut ("+9 Very Very
        // Very StrongName...") stays with the OCR.
        let crafted = crafted_rows(&r.lines, &s, &mut db);
        let made: Vec<(&str, &str, u64)> = crafted.iter().map(|(r, c)| (c.item.as_str(), c.maker.as_str(), r.price)).collect();
        assert!(made.contains(&("Saber", "Sellroy", 6_555_555)), "{made:?}");
        // 18609_panel.png: six rows of "Subjugation Team's A" over "rmor" at 200,000 z, each in
        // the box of its price, which a "3" of the scene beside the window does not part.
        let r = read("18609", &mut db);
        let s = parse_store(&r.lines, &mut db);
        let armors = s.rows.iter().filter(|r| r.item == "Subjugation Team's Armor" && r.price == 200_000).count();
        assert_eq!((armors, s.rows.len()), (6, 11));
    }

    /// +9 Subjugation Team's Armors whose "+9" was lost went in as plain Subjugation Team's Armor,
    /// which needs no item window: at 19,000,000 z the cursor over the "+" (SerkMVP 19.10.2026
    /// 22:20:32, 1019-2220326-w0) and at 14,000,000 z over the whole "+9 " (KarrenKaiser's read
    /// at 21:10:09, 1019-2110092-w0): the OCR read the rest of the name alone; at 14,000,000 and
    /// 19,000,000 z (22:20:40, 1019-2220401-w0) and at 28,000,000 z (StrawberryFarmer2 17.10.
    /// 17:34:40, 1017-1734400-w0) the icon's count read as "1)" in front of the name the pixels
    /// read whole. A row whose name's start is covered has no name in that read now, the others
    /// keep their refine.
    #[test]
    fn a_refine_covered_or_after_the_count_is_never_lost() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let rows = |stem: &str, db: &mut Prices| {
            let (img, lines) = capture(stem);
            let first = std::cell::Cell::new(true);
            let mut ocr = |_: &Rgba| Some(if first.replace(false) { lines.clone() } else { Vec::new() });
            let r = read_window(&img, db, &mut ocr).expect("a read");
            parse_store(&r.lines, db).rows.into_iter().map(|r| (r.item, r.price)).collect::<Vec<_>>()
        };
        let (armor, ring, belt) = ("+9 Subjugation Team's Armor", "Subjugation Team's Ring", "+9 Subjugation Team's Shoulder Belt");
        let serk = |hidden: &[usize]| {
            let all = [
                ("Nordfeld Soldier's Armor", 12_000_000),
                ("Sage's Diary", 25_000_000),
                ("[Costume] Nordfeld Platinum Helm", 1_200_000),
                (armor, 14_000_000),
                (ring, 1_800_000),
                (belt, 15_000_000),
                (armor, 14_000_000),
                (armor, 19_000_000),
                (ring, 775_000),
                ("Clip", 850_000),
                (armor, 19_000_000),
            ];
            all.iter().enumerate().filter(|(i, _)| !hidden.contains(i)).map(|(_, &(n, p))| (n.to_string(), p)).collect::<Vec<_>>()
        };
        // The cursor over the "+" of the last row (the tooltip of the row under it over Clip's
        // name); over the "+9" of "+9 Hard Subjugat..." and the tooltip over the belt's name.
        assert_eq!(rows("1019-2220326-w0", &mut db), serk(&[9, 10]));
        assert_eq!(rows("1019-2220401-w0", &mut db), serk(&[5, 7]));
        // A twelfth row then, a Clip over the 14,000,000 z armor, the tooltip over its name; the
        // cursor over the "+9 " of the armor. The ring at 775,000 z makes no row in this read: a
        // shop's sign beside the window ("Buy Karvodailnirol") stands in its row.
        assert_eq!(rows("1019-2110092-w0", &mut db), serk(&[6, 8]));
        let strawberry = rows("1017-1734400-w0", &mut db);
        assert!(strawberry.contains(&(armor.to_string(), 28_000_000)), "{strawberry:?}");
        assert!(!strawberry.iter().any(|(n, _)| n == "Subjugation Team's Armor"), "{strawberry:?}");
        // The cursor's tip on the row above, over the empty rows above a name of one line, leaves
        // the name its row (179187_panel.png: the Saber at 5,555,555 z).
        let merchi = rows("179187", &mut db);
        assert!(merchi.contains(&("Saber".to_string(), 5_555_555)), "{merchi:?}");
    }

    #[test]
    fn the_picked_rows_price_is_read_without_its_band() {
        crate::skip_without_fixtures!();
        // 179708_panel.png: the picked row "Taming Ring 1,349,000 Z" under the cursor, the name in
        // a box of its own: too little blue is left in the price's rows for `picked_band`, and the
        // price on the blue reads all the same.
        let (img, _) = capture("179708");
        assert_eq!(picked_band(&img), None);
        let prices: Vec<u64> = price_cells(&img).iter().map(|c| c.value).collect();
        assert_eq!(prices, [1_349_000, 349_000, 799_000]);
    }

    /// With the fixtures and the client's data.grf on this PC only.
    #[test]
    fn a_cut_forged_name_is_told_by_the_rows_icon() {
        crate::skip_without_fixtures!();
        if crate::itemicons::get_now("Gladius").is_none() {
            eprintln!("kein data.grf des Clients: Test übersprungen");
            return;
        }
        let mut db = Prices::embedded();
        // 4749_panel.png: "Very Very Very StrongSellroysGl..." at 19,999,999 z, which Gladius and
        // Glaive start alike; the row's icon is the Gladius' pixel for pixel (but the stack count
        // "1" over it), the Glaive's is not.
        let (img, lines) = capture("4749");
        let cells: Vec<PriceCell> = price_cells(&img).into_iter().filter(|c| c.value == 19_999_999).collect();
        assert_eq!(cells.len(), 2, "the armor's and the forged piece's");
        assert_eq!(row_icon_item(&img, &cells[1], &["Gladius", "Glaive"]), Some(0));
        assert_eq!(row_icon_item(&img, &cells[1], &["Glaive"]), None);
        assert_eq!(row_icon_item(&img, &cells[0], &["Gladius", "Glaive"]), None, "the armor's row");
        let first = std::cell::Cell::new(true);
        let mut ocr = |_: &Rgba| Some(if first.replace(false) { lines.clone() } else { Vec::new() });
        let r = read_window(&img, &mut db, &mut ocr).expect("a read");
        assert!(r.lines.iter().any(|l| l.text == "Very Very Very StrongSellroysGladius"), "{:?}", r.lines);
        let s = parse_store(&r.lines, &mut db);
        let made: Vec<(String, String, u64)> = crafted_rows(&r.lines, &s, &mut db).into_iter().map(|(r, c)| (c.item, c.maker, r.price)).collect();
        assert!(made.contains(&("Gladius".to_string(), "Sellroy".to_string(), 19_999_999)), "{made:?}");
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
        // The pixels give every box exactly, no OCR needed (the window's read missed "MHP +307").
        let mut read = lines.clone();
        boxes_under_type(&img, &mut read, &mut |_: &Rgba| -> Option<Vec<TextLine>> { panic!("the pixels give them") });
        assert_eq!(parse_item_info(&read, &mut db).unwrap().affixes, ["MHP +307", "Physical Damage Taken from Neutral Enemies -8%", "Damage Taken from Formless Monsters -3%"]);
        let img = no_ink(&img);
        // Where they do not (the black made grey here), the OCR decides: the read of the boxes
        // alone (in the picture made of them: 15 px of white left of them, 14 px above).
        let mut reads = 0;
        let mut again = |pic: &Rgba| {
            reads += 1;
            assert_eq!((pic.w, pic.h), (302, 151));
            let l = |x: f32, y: f32, t: &str| TextLine { text: t.into(), x: x - 130.0 + 15.0, y: y - 437.0 + 14.0, w: 7.0 * t.len() as f32, h: 12.0 };
            Some(vec![l(138.0, 440.0, "MHP +307"), l(138.0, 469.0, "Physical Damage Taken from Neutral Enemies"), l(138.0, 484.0, "-8%"), l(138.0, 513.0, "Damage Taken from Formless Monsters -3%")])
        };
        let mut read = lines.clone();
        boxes_under_type(&img, &mut read, &mut again);
        assert_eq!(reads, 1, "one read more, for all boxes");
        let info = parse_item_info(&read, &mut db).expect("the plate's item window");
        assert_eq!(info.item, "+7 Nordium Plate");
        assert_eq!(info.affixes, ["MHP +307", "Physical Damage Taken from Neutral Enemies -8%", "Damage Taken from Formless Monsters -3%"]);
        // Two reads that differ: neither is sure, the box gives no option.
        let mut differ = |_: &Rgba| Some(vec![TextLine { text: "Damage Taken from Formless Monsters -8%".into(), x: 23.0, y: 90.0, w: 240.0, h: 12.0 }]);
        let mut read = lines.clone();
        boxes_under_type(&img, &mut read, &mut differ);
        assert_eq!(parse_item_info(&read, &mut db).unwrap().affixes, ["Physical Damage Taken from Neutral Enemies -8%"]);
        // A read that lost the "%" differs from one that has it: no option either (a read without
        // the "%" counts as a read, not as nothing).
        let mut lost = |_: &Rgba| {
            let l = |y: f32, t: &str| TextLine { text: t.into(), x: 23.0, y: y - 437.0 + 14.0, w: 7.0 * t.len() as f32, h: 12.0 };
            Some(vec![l(440.0, "MHP +307"), l(469.0, "Physical Damage Taken from Neutral Enemies"), l(484.0, "-8"), l(513.0, "Damage Taken from Formless Monsters -3%")])
        };
        let mut read = lines.clone();
        boxes_under_type(&img, &mut read, &mut lost);
        assert_eq!(parse_item_info(&read, &mut db).unwrap().affixes, ["MHP +307", "Damage Taken from Formless Monsters -3%"]);
        // Both reads without it: the option as read is no option.
        let mut lost_twice = |_: &Rgba| Some(vec![TextLine { text: "Damage Taken from Formless Monsters -3".into(), x: 23.0, y: 90.0, w: 240.0, h: 12.0 }]);
        let mut read: Vec<TextLine> = lines.iter().map(|l| TextLine { text: l.text.replace("Monsters -3%", "Monsters -3"), ..l.clone() }).collect();
        assert!(read.iter().any(|l| l.text.ends_with("Formless Monsters -3")), "{read:?}");
        boxes_under_type(&img, &mut read, &mut lost_twice);
        assert_eq!(parse_item_info(&read, &mut db).unwrap().affixes, ["Physical Damage Taken from Neutral Enemies -8%"]);
        // No item window, no read more.
        let mut none = |_: &Rgba| -> Option<Vec<TextLine>> { panic!("no item window here") };
        let (store, mut l) = capture("21550");
        boxes_under_type(&store, &mut l, &mut none);
    }

    #[test]
    fn a_wrapped_option_whose_second_row_was_lost_is_none() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // 14248_panel.png: "Damage Taken from Demi-Human Monsters -7" and, on a second row of its
        // box, "%": the pixels give both rows.
        let (img, lines) = capture("14248");
        let mut read = lines.clone();
        boxes_under_type(&img, &mut read, &mut |_: &Rgba| -> Option<Vec<TextLine>> { panic!("the pixels give them") });
        assert_eq!(parse_item_info(&read, &mut db).unwrap().affixes, ["MHP +227", "FLEE +11", "Damage Taken from Demi-Human Monsters -7%"]);
        // By the OCR alone both reads lost the "%". The box is two rows high, the text one: no
        // option.
        let img = no_ink(&img);
        let mut same = |_: &Rgba| Some(vec![TextLine { text: "Damage Taken from Demi-Human Monsters -7".into(), x: 23.0, y: 74.0, w: 252.0, h: 13.0 }]);
        let mut read = lines.clone();
        boxes_under_type(&img, &mut read, &mut same);
        let info = parse_item_info(&read, &mut db).expect("the muffler's item window");
        assert_eq!(info.item, "+7 Muffler", "its title read \"+7 Muffer\"");
        assert_eq!(info.affixes, ["MHP +227", "FLEE +11"]);
    }

    #[test]
    fn a_two_row_box_read_as_one_row() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // 4622_panel.png: "Magical Damage Taken from Earth Enemies -1" over "0%": the pixels give
        // both rows.
        let (img, lines) = capture("4622");
        let mut both = lines.clone();
        boxes_under_type(&img, &mut both, &mut |_: &Rgba| -> Option<Vec<TextLine>> { panic!("the pixels give them") });
        assert_eq!(parse_item_info(&both, &mut db).unwrap().affixes, ["MHP +3%", "Magical Damage Taken from Earth Enemies -10%", "MHP +230"]);
        // By the OCR alone both reads lost the "0%". The box once more as one row (16 px high in
        // its picture) gives "-10%".
        let img = no_ink(&img);
        let mut read = |whole: &'static str| {
            let mut pictures = Vec::new();
            let mut read = lines.clone();
            boxes_under_type(&img, &mut read, &mut |pic: &Rgba| {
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
        boxes_under_type(&img, &mut read, &mut |pic: &Rgba| {
            let l = |y: f32, t: &str| TextLine { text: t.into(), x: 23.0, y, w: 7.0 * t.len() as f32, h: 10.0 };
            Some(if pic.h == 16 + 28 { vec![TextLine { h: 13.0, ..l(17.0, "Physical Damage to Demi-Human Monsters +80/o") }] } else { vec![l(18.0, "ATK +23"), l(47.0, "FLEE +20"), TextLine { h: 13.0, ..l(76.0, "Physical Damage to Demi-Human Monsters +8") }] })
        });
        let title = read.iter().find(|l| l.text.starts_with("+7 Double")).expect("the title").clone();
        assert_eq!(piece_options(&read, &title), (strings(&["ATK +23", "FLEE +20", "Physical Damage to Demi-Human Monsters +8%"]), false));
        // By the OCR alone (the pixels' black made grey), "o/o" or "0/x" are no "%".
        let img = no_ink(&img);
        for whole in ["Physical Damage to Demi-Human Monsters +8o/o", "Physical Damage to Demi-Human Monsters +80/x"] {
            let mut read = lines.clone();
            boxes_under_type(&img, &mut read, &mut |pic: &Rgba| Some(if pic.h == 16 + 28 { vec![TextLine { text: whole.into(), x: 23.0, y: 17.0, w: 261.0, h: 13.0 }] } else { Vec::new() }));
            // The third box's text is not known: the window does not tell all of the piece's options.
            assert_eq!(piece_options(&read, &title), (strings(&["ATK +23", "FLEE +20"]), true), "{whole}");
        }
    }

    #[test]
    fn four_options_one_without_a_number_or_wrapped_inside_a_word() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // The pixels give the options; the slots' box under them (a card's picture in it, a shop's
        // sign over it) goes to the OCR, which reads nothing there.
        let mut pixels = |_: &Rgba| Some(Vec::new());
        // 1017-1223228-w0_panel.png: Ilwasto's Hard Nordfeld Soldier's Armor (a Pupa Card) with
        // four options, the fourth without a number. The market kept it with three, three times
        // (15.10. to 17.10.2026).
        let (img, lines) = capture("1017-1223228-w0");
        let mut read = lines.clone();
        boxes_under_type(&img, &mut read, &mut pixels);
        let info = parse_item_info(&read, &mut db).expect("the armor's item window");
        assert_eq!((info.item.as_str(), info.cards.as_slice()), ("Nordfeld Soldier's Armor", ["Pupa Card".to_string()].as_slice()));
        assert_eq!(info.affixes, ["MHP +191", "HP Recovery Rate +38%", "MSP +32", "Enchant Armor with Fire-Property"]);
        assert!(!info.unread, "the slots' box with its card is no option box");
        // 1017-1209069-w0_panel.png: Hill Patrol Boots of the Shop Search with four options, the
        // fourth wrapped inside its last word ("... Small Size Enemi" and "es -4%"), which the live
        // read made "... Enemi -4%".
        let (img, lines) = capture("1017-1209069-w0");
        let mut read = lines.clone();
        boxes_under_type(&img, &mut read, &mut pixels);
        let info = parse_item_info(&read, &mut db).expect("the boots' item window");
        assert_eq!(info.item, "Hill Patrol Boots");
        assert_eq!(info.affixes, ["MSP +31", "FLEE +14", "MSP +35", "Physical Damage Taken from Small Size Enemies -4%"]);
        assert!(!info.unread);
    }

    #[test]
    fn a_sprite_beside_the_option_boxes_takes_no_option_along() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let mut pixels = |_: &Rgba| Some(Vec::new());
        // 1017-1608169-w0_panel.png: schaxty's Nordium Plate for 990.000 z (17.10.2026 16:08:16),
        // "MHP +238" and "Variable Casting Time -9%"; a character's sprite left of the boxes, read
        // as "i" on the second box's row. The piece went out with "MHP +238" alone.
        let (img, lines) = capture("1017-1608169-w0");
        assert!(lines.iter().any(|l| l.text == "i"), "the sprite's line of the live read");
        let mut read = lines.clone();
        boxes_under_type(&img, &mut read, &mut pixels);
        let info = parse_item_info(&read, &mut db).expect("the plate's item window");
        assert_eq!(info.item, "Nordium Plate");
        assert_eq!(info.affixes, ["MHP +238", "Variable Casting Time -9%"]);
        assert!(!info.unread);
        // 1017-1608011-w0_panel.png: Mustta's Guard's Boots for 500.000 z (16:08:01), a shop's sign
        // half under the first box ("Nori'"). They went out without their "MHP +212".
        let (boots, boots_lines) = capture("1017-1608011-w0");
        let mut read = boots_lines.clone();
        boxes_under_type(&boots, &mut read, &mut pixels);
        let info = parse_item_info(&read, &mut db).expect("the boots' item window");
        assert_eq!((info.item.as_str(), info.affixes.as_slice()), ("Guard's Boots", ["MHP +212", "FLEE +11", "MHP +238"].map(String::from).as_slice()));
        assert!(!info.unread);
        // Without the boxes found (the OCR's lines alone) such a line on an option's row holds the
        // window back rather than letting it go with an option less.
        let name = lines.iter().find(|l| l.text == "Nordium Plate").expect("the title").clone();
        let row = |x: f32, y: f32, text: &str| TextLine { text: text.into(), x, y, w: 7.0 * text.len() as f32, h: 13.0 };
        let plain = [name.clone(), row(118.0, 477.0, "MHP +238"), TextLine { h: 22.0, ..row(86.3, 500.0, "i") }, row(118.0, 506.0, "Variable Casting Time -9%")];
        assert_eq!(piece_options(&plain, &name), (vec!["MHP +238".to_string()], true));
        // The same rows without the sprite: both options, nothing unread.
        let clean = [plain[0].clone(), plain[1].clone(), plain[3].clone()];
        assert_eq!(piece_options(&clean, &name), (vec!["MHP +238".to_string(), "Variable Casting Time -9%".to_string()], false));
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
        // A word broken over two rows: the client's options tell how the rows go together
        // (1209069: "Physical Damage Taken from Small Size Enemi" and "es -4%"), also where the
        // break falls between words of an option without a number. What the OCR lost of the
        // second row is none (it made "Enemi -4%" of it).
        assert_eq!(join(&[&[(0.0, "Physical Damage Taken from Neutral Ene")], &[(0.0, "mies -8%")]]).as_deref(), Some("Physical Damage Taken from Neutral Enemies -8%"));
        assert_eq!(join(&[&[(0.0, "Physical Damage Taken from Small Size Enemi")], &[(0.0, "es -4%")]]).as_deref(), Some("Physical Damage Taken from Small Size Enemies -4%"));
        assert_eq!(join(&[&[(0.0, "Enchant Weapon with")], &[(0.0, "Fire-Property")]]).as_deref(), Some("Enchant Weapon with Fire-Property"));
        assert_eq!(join(&[&[(0.0, "Physical Damage Taken from Small Size Enemi")], &[(0.0, "-4%")]]), None);
        assert_eq!(join(&[&[(0.0, "Physical Damage Taken from Small Size Enemi -4%")]]), None);
        // Options without a number (1223228: the fourth of Ilwasto's armor).
        assert_eq!(join(&[&[(0.0, "Enchant Armor with Fire-Property")]]).as_deref(), Some("Enchant Armor with Fire-Property"));
        assert_eq!(join(&[&[(0.0, "Unbreakable")]]).as_deref(), Some("Unbreakable"));
        // A German client's options, as the English client writes them.
        assert_eq!(join(&[&[(0.0, "Verzaubert die Rüstung mit dem")], &[(0.0, "Feuer-Element")]]).as_deref(), Some("Enchant Armor with Fire-Property"));
        assert_eq!(join(&[&[(0.0, "HP-Regenerationsrate +38%")]]).as_deref(), Some("HP Recovery Rate +38%"));
        // What the OCR garbled has the shape of an option, but is none of the client's.
        assert_eq!(join(&[&[(0.0, "MA TK +9")]]), None);
        assert_eq!(join(&[&[(0.0, "TK +13")]]), None);
        // No options for sure: half a read, a description's line.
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
        let mut item = |t: &str, w: f32| title_piece(&TextLine { text: t.into(), x: 168.0, y: 126.0, w, h: 13.0 }, &mut db, &|_| None).map(|p| p.0);
        // 12084_panel.png: "+9 Double Kingbird Gakkung B..." with the "B..." lost, 155 px wide.
        assert_eq!(item("+9 Double Kingbird Gakkung", 155.0).as_deref(), Some("+9 Gakkung Bow"));
        // 28995 and 4541_panel.png: costumes cut short, two items each start so (the "(Bound)"
        // ones); the plain helm and cap are other items.
        assert_eq!(item("[Costume] Nordfeld Platinum", 157.0), None);
        assert_eq!(item("[Costume] Monochrome Cap", 156.0), None);
        assert_eq!(item("[Costume] Monochrome Cap", 120.0).as_deref(), Some("[Costume] Monochrome Cap"), "as the client spells it");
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

    /// Whether an item window's title is cut short, from its pixels: cut with the window's dots
    /// (Mafioso's costume of 17.10.2026 15:54:59, which the OCR read "... of Bat.."), and whole
    /// although as wide as a cut one (12:15:15, "[Costume] Short Haired Cat Ears", whose text
    /// "[Costume] Short Haired Cat Ears - White" has too: tracker 1.3.134 took it for the start
    /// of both and named neither). Where the OCR's box ends before the ink, the pixels tell
    /// nothing, as wide as a cut title it may be cut.
    #[test]
    fn item_window_titles_cut_or_whole_by_their_pixels() {
        crate::skip_without_fixtures!();
        let title = |stem: &str| {
            let (img, lines) = capture(stem);
            let l = lines.iter().find(|l| l.text.starts_with("[Costume]")).expect(stem).clone();
            (img, l)
        };
        let (img, l) = title("1017-1554594-w0");
        assert_eq!(pixel_title_cut(&img, &l), Some(true));
        let (img, l) = title("1017-1215157-w0");
        assert_eq!(pixel_title_cut(&img, &l), Some(false));
        let lost = TextLine { text: "[Costume] Short Haired Cat".into(), w: l.w - 33.0, ..l.clone() };
        assert_eq!(pixel_title_cut(&img, &lost), None);
        if crate::itemdesc::all_descriptions(std::time::Duration::from_secs(30)).is_none() {
            eprintln!("übersprungen: kein Spielclient für die Itembeschreibungen");
            return;
        }
        let mut db = Prices::embedded();
        for (stem, item) in [("1017-1554594-w0", "[Costume] Giant Scythe of Baphomet"), ("1017-1215157-w0", "[Costume] Short Haired Cat Ears")] {
            let (img, lines) = capture(stem);
            assert_eq!(parse_item_info_pictured(&lines, &img, &mut db).map(|i| i.item).as_deref(), Some(item), "{stem}");
        }
        // By the OCR alone the whole title is the start of two items of the same text.
        assert_eq!(parse_item_info(&capture("1017-1215157-w0").1, &mut db), None);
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
        assert_eq!(parse_item_info(&lines, &mut db).map(|i| i.item).as_deref(), Some("[Costume] Monochrome Cap"), "as the client spells it");
        // Mafioso's costume of 17.10.2026 15:54:59 (tracker 1.3.156): the window cut its title
        // after "Ba", the OCR read "[Costume] Giant Scythe of Bat..", which no item starts with,
        // and the costume never went out. Up to its last whole word the title fits, the text
        // names it; a start that fits no item even so stays unnamed.
        let (_, lines) = capture("1017-1554594-w0");
        assert!(lines.iter().any(|l| l.text == "[Costume] Giant Scythe of Bat.."), "{lines:?}");
        assert_eq!(parse_item_info(&lines, &mut db).map(|i| i.item).as_deref(), Some("[Costume] Giant Scythe of Baphomet"));
        let misread: Vec<TextLine> = lines.iter().map(|l| if l.text.starts_with("[Costume]") { TextLine { text: "[Costume] Gaint Scythe of Bat..".into(), ..l.clone() } } else { l.clone() }).collect();
        assert_eq!(parse_item_info(&misread, &mut db), None);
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

    /// Which items are pieces of equipment (as the client's descriptions would say), for the
    /// tests of the watch: armour, shoes, weapons, accessories are; cards, ores, boxes are not.
    fn kinds(item: &str) -> Option<bool> {
        let base = split_refine(item).1;
        if ["Armor", "Plate", "Shoes", "Boots", "Mantle", "Helm", "Gladius", "Finger", "Ring", "Bow", "Muffler"].iter().any(|w| base.contains(w)) {
            Some(true)
        } else if ["Card", "Box", "Ore", "Elunium", "Egg", "Stone"].iter().any(|w| base.contains(w)) {
            Some(false)
        } else {
            None
        }
    }

    /// A watch that knows the pieces of equipment by [`kinds`].
    /// The tests' drawn item windows have no slots: their pieces go out with the window alone.
    /// Their drawn rows and titles show no pixels of their names: a crafted piece's maker counts
    /// as the read names it.
    fn watch() -> ShopWatch {
        ShopWatch { equipment: Some(kinds), slots_off: true, ocr_makers: true, ..Default::default() }
    }

    /// Draws a window of the client's look (see `frame_with_window`) into `f`: title bar, white
    /// body, rows of black strokes inside it.
    fn draw_window(f: &mut Rgba, (x0, y0, w, h): (u32, u32, u32, u32)) {
        let grad: [[u8; 3]; 14] = [
            [173, 189, 222], [206, 214, 239], [181, 198, 231], [181, 198, 239], [156, 173, 222], [165, 189, 231], [156, 181, 231], [189, 206, 247], [173, 198, 247],
            [206, 222, 255], [189, 222, 247], [222, 247, 255], [198, 222, 247], [214, 239, 255],
        ];
        let fw = f.w;
        let mut set = |x: u32, y: u32, c: [u8; 3]| {
            let i = ((y * fw + x) * 4) as usize;
            f.data[i..i + 3].copy_from_slice(&c);
        };
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let dy = y - y0;
                set(x, y, if dy < 14 { grad[dy as usize] } else if dy == 14 { [0, 0, 0] } else { [255, 255, 255] });
            }
        }
        let mut y = y0 + 30;
        while y + 9 < y0 + h {
            for x in (x0 + 20..x0 + w - 30).filter(|x| x % 7 < 3) {
                for yy in y..y + 9 {
                    set(x, yy, [0, 0, 0]);
                }
            }
            y += 22;
        }
    }

    /// The game world (1200 x 720) with windows of the client's look at `wins` (x, y, width,
    /// height), the picked row's blue over the band `picked` (x, y, width), a grey speck `speck`
    /// in each window's lower left corner (a different one: the world moved around it).
    fn frame_with_windows(wins: &[(u32, u32, u32, u32)], picked: Option<(u32, u32, u32)>, speck: u8) -> Rgba {
        let mut f = Rgba::new(1200, 720);
        for (i, px) in f.data.chunks_mut(4).enumerate() {
            let v = 40 + (i * 7 % 23) as u8;
            px.copy_from_slice(&[v, v + 5, v / 2, 255]);
        }
        for &win in wins {
            draw_window(&mut f, win);
            let i = (((win.1 + win.3 - 5) * f.w + win.0 + 5) * 4) as usize;
            f.data[i..i + 3].copy_from_slice(&[speck, speck, speck]);
        }
        if let Some((x0, y0, w)) = picked {
            for y in y0..y0 + 20 {
                for x in x0..x0 + w {
                    let i = ((y * f.w + x) * 4) as usize;
                    f.data[i..i + 3].copy_from_slice(&PICKED);
                }
            }
        }
        f
    }

    /// An OCR for a picture of windows: the lines of each window (`reads`: a point inside it and
    /// its lines, in the pixels of the panel read) for the panel found there; any other picture (a
    /// title bar) reads as nothing.
    fn reads_of(frame: &Rgba, reads: Vec<((u32, u32), Vec<TextLine>)>) -> impl FnMut(&Rgba) -> Option<Vec<TextLine>> {
        let areas: Vec<Rect> = find_panels(frame).iter().filter_map(|p| read_area(frame, p)).collect();
        let by_size: Vec<((u32, u32), Vec<TextLine>)> = reads
            .into_iter()
            .map(|((x, y), lines)| {
                let a = areas.iter().find(|a| x >= a.x && x < a.x + a.w && y >= a.y && y < a.y + a.h).unwrap_or_else(|| panic!("no panel at {x}, {y}: {areas:?}"));
                ((a.w, a.h), lines)
            })
            .collect();
        move |pic: &Rgba| Some(by_size.iter().find(|(s, _)| *s == (pic.w, pic.h)).map(|(_, l)| l.clone()).unwrap_or_default())
    }

    /// A window (x, y, width, height) and what the OCR reads in it.
    type Win = ((u32, u32, u32, u32), Vec<TextLine>);
    type Wins = [Win];

    /// One scan of the watch over windows (see [`frame_of`]) and their reads.
    fn look_at(w: &mut ShopWatch, db: &mut Prices, wins: &Wins, picked: Option<(u32, u32, u32)>, now: f64) -> Outcome {
        look_at_moved(w, db, wins, picked, 90, now)
    }

    /// [`look_at`] with the world around the windows as `speck` draws it (see
    /// [`frame_with_windows`]).
    fn look_at_moved(w: &mut ShopWatch, db: &mut Prices, wins: &Wins, picked: Option<(u32, u32, u32)>, speck: u8, now: f64) -> Outcome {
        let f = frame_of(wins, picked, speck);
        let mut ocr = reads_of(&f, wins.iter().map(|(win, l)| ((win.0 + 40, win.1 + 40), l.clone())).collect());
        w.scan(&f, now, db, false, &mut ocr)
    }

    /// [`frame_with_windows`] with a mark of each line's text where it stands in its window: a
    /// window showing other text has other pixels, as in the client.
    fn frame_of(wins: &Wins, picked: Option<(u32, u32, u32)>, speck: u8) -> Rgba {
        let mut f = frame_with_windows(&wins.iter().map(|x| x.0).collect::<Vec<_>>(), None, speck);
        for ((x0, y0, w, h), lines) in wins {
            for l in lines {
                let sum: u32 = l.text.bytes().map(u32::from).sum();
                let (x, y) = (x0 + l.x.max(0.0) as u32, y0 + l.y.max(0.0) as u32 + 3);
                for dx in 0..2 + sum % 37 {
                    if x + dx + 2 < x0 + w && y + 2 < y0 + h {
                        let i = ((y * f.w + x + dx) * 4) as usize;
                        f.data[i..i + 3].copy_from_slice(&[(sum % 97) as u8, 20, 20]);
                    }
                }
            }
        }
        if let Some((x0, y0, w)) = picked {
            for y in y0..y0 + 20 {
                for x in x0..x0 + w {
                    let i = ((y * f.w + x) * 4) as usize;
                    f.data[i..i + 3].copy_from_slice(&PICKED);
                }
            }
        }
        f
    }

    /// The rows handed on: item, price, affixes.
    fn got(o: &Outcome) -> Vec<(String, u64, Vec<String>)> {
        o.rows.iter().map(|r| (r.item.clone(), r.price, r.affixes.clone())).collect()
    }

    fn strings(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    /// The item window of a piece, as `piece_window`, in a window of its own (360 x 460).
    fn item_window(title: &str, options: &[&str]) -> Vec<TextLine> {
        piece_window(title, options)
    }

    /// An enchantment's window in a window of its own (330 x 130).
    fn enchant_window(name: &str) -> Vec<TextLine> {
        real(&[(100.0, 22.0, 11.0, name), (104.0, 45.0, 13.0, "For every 1 level of Discount,"), (104.0, 64.0, 10.0, "ATK +2."), (104.0, 82.0, 13.0, "For every 2 levels of")])
    }

    /// A store of an armor, boots and an Elunium.
    fn gear_store() -> Vec<TextLine> {
        window(&[
            &[("Merchant Shop - Bandito", 20.0)],
            &[("+7 Nordfeld Soldier's Armor", 20.0), ("1,150,000 z", 200.0)],
            &[("Hill Patrol Boots", 20.0), ("420,000 z", 200.0)],
            &[("Elunium", 20.0), ("80,000 z", 200.0)],
            &[("Buying Items", 250.0)],
        ])
    }

    const STORE: (u32, u32, u32, u32) = (20, 40, 330, 200);
    const ITEM: (u32, u32, u32, u32) = (380, 30, 360, 460);
    const ITEM2: (u32, u32, u32, u32) = (770, 30, 360, 460);
    const ENCHANT: (u32, u32, u32, u32) = (770, 520, 330, 130);
    const ENCHANT2: (u32, u32, u32, u32) = (20, 300, 330, 130);
    /// The blue of the store's armor row (its second row of text, see `window`).
    const ARMOR_PICKED: Option<(u32, u32, u32)> = Some((STORE.0 + 30, STORE.1 + 57, 270));
    /// The blue of the store's boots row.
    const BOOTS_PICKED: Option<(u32, u32, u32)> = Some((STORE.0 + 30, STORE.1 + 77, 270));
    const ARMOR: &str = "+7 Nordfeld Soldier's Armor";
    const ESSENCE: &str = "Merchant's Essence Lv.1";

    /// The tracker closes while a store is open: its piece matched to its item window goes out
    /// now, with its options, merchant and the note of it being checked; a piece without its
    /// window goes nowhere, as at every store's end. Up to 1.3.142 both went with the tracker.
    #[test]
    fn an_open_store_hands_on_its_complete_pieces_when_the_tracker_closes() {
        let mut db = Prices::embedded();
        let title = real(&[(15.0, 40.0, 13.0, "Merchant Shop - Bandito")]);
        let mut ocr = reads_in_turn(vec![armor_store(ARMOR), title, piece_window(ARMOR, &["MSP +48", "FLEE +9"])]);
        let mut w = watch();
        w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
        let b = w.scan(&frame_with_window(200, 100, 320, 190), 11.0, &mut db, false, &mut ocr);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        let end = w.finish(11.5);
        assert_eq!(got(&end), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48", "FLEE +9"]))]);
        assert_eq!(end.merchant.as_deref(), Some("Bandito"));
        assert_eq!(end.checked, [(ARMOR.to_string(), 1_150_000)]);
        assert!(!w.at_store());
        assert!(w.finish(12.0).rows.is_empty(), "once only");
        // Its window never read: nothing goes, and the log says what was missing.
        let mut ocr = reads_in_turn(vec![armor_store(ARMOR), real(&[(15.0, 40.0, 13.0, "Merchant Shop - Bandito")])]);
        let mut w = watch();
        w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
        let end = w.finish(10.5);
        assert!(end.rows.is_empty(), "{:?}", end.rows);
        assert!(end.notes.iter().any(|n| n.starts_with("verworfen: 1 Ausrüstung nicht vollständig erkannt: +7 Nordfeld Soldier's Armor")), "{:?}", end.notes);
    }

    /// A store's Hunter’s Cape (a garment, new with the client's patch of 29.10.2026) goes out
    /// under the client's name with the options of its item window, which the OCR reads with a
    /// plain apostrophe ("Hunter's Cape", "Type : Garment", 1106-1458418-w1_panel.txt of the
    /// server PC, 06.11.2026). Up to 1.3.274 row and window were the NPC list's "Hunter's Cap", a
    /// hat Ragnarok Zero does not have, and the row went out without its window. Without the
    /// window it goes nowhere now: a garment may carry options.
    #[test]
    fn a_hunters_cape_goes_out_under_the_clients_name_with_its_window() {
        let mut db = Prices::embedded();
        const READ: &str = "Hunter's Cape";
        const CAPE: &str = "Hunter’s Cape";
        let title = real(&[(15.0, 40.0, 13.0, "Merchant Shop - Bandito")]);
        let mut ocr = reads_in_turn(vec![armor_store(READ), title, piece_window(READ, &["MHP +200", "DEF +35"])]);
        let mut w = watch();
        w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
        let b = w.scan(&frame_with_window(200, 100, 320, 190), 11.0, &mut db, false, &mut ocr);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        let end = w.finish(11.5);
        assert_eq!(got(&end), [(CAPE.to_string(), 1_150_000, strings(&["MHP +200", "DEF +35"]))]);
        assert_eq!(end.checked, [(CAPE.to_string(), 1_150_000)]);
        let mut ocr = reads_in_turn(vec![armor_store(READ), real(&[(15.0, 40.0, 13.0, "Merchant Shop - Bandito")])]);
        let mut w = watch();
        w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
        let end = w.finish(10.5);
        assert!(end.rows.is_empty(), "{:?}", end.rows);
        assert!(end.notes.iter().any(|n| n.starts_with(&format!("verworfen: 1 Ausrüstung nicht vollständig erkannt: {CAPE}"))), "{:?}", end.notes);
    }

    #[test]
    fn an_item_window_goes_with_the_row_of_its_refine() {
        let mut db = Prices::embedded();
        let title = real(&[(15.0, 40.0, 13.0, "Merchant Shop - Bandito")]);
        let mut ocr = reads_in_turn(vec![armor_store(ARMOR), title, piece_window(ARMOR, &["MSP +48", "FLEE +9"]), piece_window(ARMOR, &["MSP +48", "FLEE +9"])]);
        let mut w = watch();
        // The armor waits for its item window; the Elunium goes out at once.
        let a = w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
        assert_eq!(got(&a), [("Elunium".to_string(), 80_000, Vec::new())]);
        assert!(a.notes.contains(&"zurückgehalten: Ausrüstung ohne Itemfenster: +7 Nordfeld Soldier's Armor (1.150.000 z)".to_string()), "{:?}", a.notes);
        // The window of that piece: its row, under its name, with the options, once the window
        // is closed (the enchantments of its slots may still come).
        let b = w.scan(&frame_with_window(200, 100, 320, 190), 11.0, &mut db, false, &mut ocr);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        assert!(b.notes.iter().any(|n| n.ends_with("an die einzige Zeile dieses Items (1.150.000 z), geht raus, wenn das Itemfenster zu ist")), "{:?}", b.notes);
        let c = w.scan(&frame_with_window(200, 100, 320, 200), 12.0, &mut db, false, &mut ocr);
        assert!(c.rows.is_empty(), "{:?}", c.rows);
        let d = w.scan(&world(), 13.0, &mut db, false, &mut ocr);
        assert_eq!(got(&d), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48", "FLEE +9"]))]);
        assert_eq!(d.merchant.as_deref(), Some("Bandito"));
        assert!(d.notes.contains(&"freigegeben: +7 Nordfeld Soldier's Armor (1.150.000 z), Affixe: MSP +48 | FLEE +9".to_string()), "{:?}", d.notes);
        // Once only.
        let e = w.scan(&world(), 14.0, &mut db, false, &mut ocr);
        assert!(e.rows.is_empty(), "{:?}", e.rows);
        // The window of a +7 armor over a store whose list shows one of +0 or +4, and of a +0
        // armor over one of +7: another piece of the store, whose row was not read. Its options
        // go with no row, no row gets another refine, and the store's armor stays held.
        for (row, piece) in [("Nordfeld Soldier's Armor", ARMOR), ("+4 Nordfeld Soldier's Armor", ARMOR), (ARMOR, "Nordfeld Soldier's Armor")] {
            let mut ocr = reads_in_turn(vec![armor_store(row), Vec::new(), piece_window(piece, &["MSP +48"])]);
            let mut w = watch();
            let a = w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
            assert!(!a.rows.iter().any(|r| r.item == row), "{row}: {:?}", a.rows);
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
    fn equipment_is_held_by_what_the_client_says_or_by_refine_cards_and_slots() {
        let row = |item: &str, cards: &[&str]| StoreRow { item: item.into(), price: 1, amount: None, lines: Vec::new(), affixes: Vec::new(), enchants: None, slots: None, cards: strings(cards) };
        let none: fn(&str) -> Option<bool> = |_| None;
        // The description decides.
        assert!(is_equipment(Some(kinds), &[], &row("Hill Patrol Boots", &[])));
        assert!(!is_equipment(Some(kinds), &[], &row("Old Blue Box", &[])));
        // Not described: a refine, cards in the name, slots shown make it a piece of equipment.
        assert!(!is_equipment(Some(none), &[], &row("Qwx Thing", &[])));
        assert!(is_equipment(Some(none), &[], &row("+7 Qwx Thing", &[])));
        assert!(is_equipment(Some(none), &[], &row("Qwx Thing", &["Hydra Card"])));
        assert!(is_equipment(Some(none), &["Qwx Thing".to_string()], &row("Qwx Thing", &[])));
        let lines = real(&[(76.0, 111.0, 13.0, "Qwx Thing [1]"), (205.0, 109.0, 12.0, "1,000 z")]);
        assert!(shows_slots(&lines, &StoreRow { lines: vec![0, 1], ..row("Qwx Thing", &[]) }));
        assert!(!shows_slots(&lines, &StoreRow { lines: vec![1], ..row("Qwx Thing", &[]) }));
        // A buying store's rows are no pieces: they go out at once.
        let buying = window(&[&[("Buying Shop - Ragnar", 20.0)], &[("+7 Nordfeld Soldier's Armor", 20.0), ("5 ea", 180.0), ("1,150,000 z", 240.0)], &[("Sell", 150.0)]]);
        let mut db = Prices::embedded();
        let mut w = watch();
        let a = w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut |_: &Rgba| Some(buying.clone()));
        assert_eq!((a.kind, got(&a)), (Some(StoreKind::Buying), vec![(ARMOR.to_string(), 1_150_000, Vec::new())]));
    }

    #[test]
    fn an_enchantments_window_goes_with_the_piece_of_the_item_window() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let store = (STORE, armor_store(ARMOR));
        let item = (ITEM, item_window(ARMOR, &["MSP +48"]));
        let a = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 10.0);
        assert_eq!(got(&a), [("Elunium".to_string(), 80_000, Vec::new())]);
        // Its item window: the armor waits while it is open.
        let b = look_at(&mut w, &mut db, &[store.clone(), item.clone()], None, 11.0);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        // The enchantment's window opened from its slot, the item window still open: the armor
        // keeps it for when it goes out.
        let c = look_at(&mut w, &mut db, &[store.clone(), item.clone(), (ENCHANT, enchant_window("Merchant's Essence Lv. 1"))], None, 12.0);
        assert!(c.rows.is_empty(), "{:?}", c.rows);
        assert!(c.notes.contains(&"Enchant-Fenster: Merchant's Essence Lv.1, an +7 Nordfeld Soldier's Armor (1.150.000 z), geht mit dem Stück raus, wenn sein Itemfenster zu ist".to_string()), "{:?}", c.notes);
        // The same again, and once more with the world moved around it: nothing new.
        assert!(look_at(&mut w, &mut db, &[store.clone(), item.clone(), (ENCHANT, enchant_window("Merchant's Essence Lv. 1"))], None, 13.0).rows.is_empty());
        let d = look_at_moved(&mut w, &mut db, &[store.clone(), item.clone(), (ENCHANT, enchant_window("Merchant's Essence Lv. 1"))], None, 200, 14.0);
        assert!(d.read && d.rows.is_empty(), "{:?}", d.rows);
        // Another slot's enchantment, the first one's window closed.
        let e = look_at(&mut w, &mut db, &[store.clone(), item.clone(), (ENCHANT2, enchant_window("Swordsman's Essence Lv.1"))], None, 15.0);
        assert!(e.rows.is_empty(), "{:?}", e.rows);
        // The item window closed: the armor goes out once, with its options and all of its
        // enchantments (the server keeps what an offer came with first in its hour).
        let all = strings(&["MSP +48", ESSENCE, "Swordsman's Essence Lv.1"]);
        let g = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 16.0);
        assert_eq!(got(&g), [(ARMOR.to_string(), 1_150_000, all.clone())]);
        assert_eq!(g.merchant.as_deref(), Some("Bandito"));
        assert!(look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 17.0).rows.is_empty());
        // Opened again and another enchantment's window, both in one scan (one is read per
        // scan: the enchantment waits for the item window): once more with all of them, when
        // the window is closed again.
        let wins = [store.clone(), item.clone(), (ENCHANT, enchant_window("Archer's Essence Lv.1"))];
        let mut h = look_at(&mut w, &mut db, &wins, None, 18.0);
        h.notes.extend(look_at(&mut w, &mut db, &wins, None, 18.5).notes);
        assert!(h.rows.is_empty() && h.notes.contains(&"Enchant-Fenster: Archer's Essence Lv.1, an +7 Nordfeld Soldier's Armor (1.150.000 z), geht mit allen Enchants erneut raus".to_string()), "{:?}", h.notes);
        let k = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 19.0);
        let mut more = all.clone();
        more.push("Archer's Essence Lv.1".into());
        assert_eq!(got(&k), [(ARMOR.to_string(), 1_150_000, more)]);
        assert!(k.notes.iter().any(|n| n.starts_with("erneut gesendet: +7 Nordfeld Soldier's Armor")), "{:?}", k.notes);
    }

    #[test]
    fn a_piece_waits_for_its_window_only_while_the_store_is_there() {
        let mut db = Prices::embedded();
        let store = (STORE, armor_store(ARMOR));
        let item = (ITEM, item_window(ARMOR, &["MSP +48"]));
        // The store closed while the item window stays open: the armor goes out in the first
        // scan without the store (still on its map), with what it has.
        let mut w = watch();
        look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 10.0);
        look_at(&mut w, &mut db, &[store.clone(), item.clone()], None, 11.0);
        let a = look_at(&mut w, &mut db, std::slice::from_ref(&item), None, 12.0);
        assert_eq!(got(&a), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))]);
        // The same, with no scan for a while (a warp, hunting): never on another map.
        let mut w = watch();
        look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 10.0);
        look_at(&mut w, &mut db, &[store.clone(), item.clone()], None, 11.0);
        let b = look_at(&mut w, &mut db, std::slice::from_ref(&item), None, 40.0);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        let c = look_at(&mut w, &mut db, std::slice::from_ref(&item), None, 41.0);
        assert!(c.rows.is_empty() && c.notes.iter().any(|n| n.starts_with("verworfen: 1 Zeilen, der Laden ist nicht mehr zu sehen: +7 Nordfeld Soldier's Armor")), "{:?}", c.notes);
        // The window left open: the armor goes out a while after its last news.
        let mut w = watch();
        look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 10.0);
        look_at(&mut w, &mut db, &[store.clone(), item.clone()], None, 11.0);
        assert!(look_at(&mut w, &mut db, &[store.clone(), item.clone()], None, 11.0 + HOLD_SECS - 1.0).rows.is_empty());
        let d = look_at(&mut w, &mut db, &[store.clone(), item.clone()], None, 11.0 + HOLD_SECS);
        assert_eq!(got(&d), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))]);
    }

    #[test]
    fn another_stores_rows_wait_while_the_last_ones_pieces_go_out() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let item = (ITEM, item_window(ARMOR, &["MSP +48"]));
        look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 10.0);
        look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR)), item.clone()], None, 11.0);
        // Another merchant's store opens in its place, the armor's window still open: the armor
        // goes out with its merchant now, the other store's rows in the next scan with theirs.
        let other = window(&[&[("Merchant Shop - Wanderer", 20.0)], &[("Mithril Ore", 20.0), ("698,999 z", 200.0)], &[("Buying Items", 250.0)]]);
        let a = look_at(&mut w, &mut db, &[(STORE, other.clone()), item.clone()], None, 12.0);
        assert_eq!((got(&a), a.merchant.as_deref()), (vec![(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))], Some("Bandito")));
        let b = look_at(&mut w, &mut db, &[(STORE, other.clone()), item.clone()], None, 13.0);
        assert_eq!((got(&b), b.merchant.as_deref()), (vec![("Mithril Ore".to_string(), 698_999, Vec::new())], Some("Wanderer")));
        assert!(look_at(&mut w, &mut db, &[(STORE, other), item], None, 14.0).rows.is_empty());
    }

    /// A store whose merchant only the OCR reads, one way in one read and another way in the next
    /// ("T-CIO" and "T 00" of T-00, Bentamod 12.11.2026 18:48:06-18:48:11): one store, its rows
    /// out once under the first name, not again under the second. Another merchant's store
    /// opened in its place with one row alike (Elunium at 9,999 z) is another store; a name the
    /// pixels read is the merchant (see `ShopWatch::read_panel`, `ocr_named`).
    #[test]
    fn a_merchant_the_ocr_reads_two_ways_makes_no_second_store() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let card: &[(&str, f32)] = &[("Drainliar Card", 20.0), ("499,999 z", 200.0)];
        let elunium: &[(&str, f32)] = &[("Elunium", 20.0), ("9,999 z", 200.0)];
        let oridecon: &[(&str, f32)] = &[("Oridecon", 20.0), ("9,999 z", 200.0)];
        let list: &[(&str, f32)] = &[("Buying Items", 250.0)];
        let store = |name: &str| window(&[&[(name, 20.0)], card, elunium, oridecon, list]);
        let a = look_at(&mut w, &mut db, &[(STORE, store("Merchant Shop - T-CIO"))], None, 10.0);
        assert_eq!((got(&a).len(), a.merchant.as_deref()), (3, Some("T-CIO")), "{:?}", a.notes);
        let b = look_at(&mut w, &mut db, &[(STORE, store("Merchant Shop - T 00"))], None, 10.5);
        assert_eq!((got(&b), b.merchant.as_deref()), (Vec::new(), Some("T-CIO")), "{:?}", b.notes);
        let c = look_at(&mut w, &mut db, &[(STORE, store("Merchant Shop - T-CIO"))], None, 11.0);
        assert!(got(&c).is_empty(), "{:?}", c.notes);
        // Babyoo's store in its place: Elunium at 9,999 z the only row alike.
        let mimic: &[(&str, f32)] = &[("Mimic Card", 20.0), ("200,000 z", 200.0)];
        let matyr: &[(&str, f32)] = &[("Matyr Card", 20.0), ("200,000 z", 200.0)];
        let other = window(&[&[("Merchant Shop - Babyoo", 20.0)], elunium, mimic, matyr, list]);
        let d = look_at(&mut w, &mut db, &[(STORE, other)], None, 12.0);
        assert_eq!(d.merchant.as_deref(), Some("Babyoo"), "{:?}", d.notes);
        assert_eq!(got(&d).len(), 3, "{:?}", d.notes);
    }

    #[test]
    fn an_enchantments_window_never_goes_by_a_guess() {
        let mut db = Prices::embedded();
        let essence = |e: &Outcome| (e.rows.iter().any(|r| r.affixes.iter().any(|a| a == ESSENCE)), e.notes.iter().find(|n| n.starts_with("Enchant-Fenster")).cloned().unwrap_or_default());
        let unread = {
            let mut l = item_window(ARMOR, &["MSP +48"]);
            l[0].text = "Xqzt Wvbr".into();
            l
        };
        // What happens (the frames one after the other, the picked row) and why it is no piece's.
        type Case = (&'static str, Vec<Vec<Win>>, Option<(u32, u32, u32)>, &'static str);
        let cases: Vec<Case> = vec![
            // No item window, no picked row.
            ("nothing", vec![vec![(STORE, gear_store())], vec![(STORE, gear_store()), (ENCHANT, enchant_window(ESSENCE))]], None, "kein Item-Fenster einer Zeile und keine markierte Zeile"),
            // Two item windows of two pieces open.
            (
                "two windows",
                vec![
                    vec![(STORE, gear_store())],
                    vec![(STORE, gear_store()), (ITEM, item_window(ARMOR, &["MSP +48"]))],
                    vec![(STORE, gear_store()), (ITEM, item_window(ARMOR, &["MSP +48"])), (ITEM2, item_window("Hill Patrol Boots", &["FLEE +13"]))],
                    vec![(STORE, gear_store()), (ITEM, item_window(ARMOR, &["MSP +48"])), (ITEM2, item_window("Hill Patrol Boots", &["FLEE +13"])), (ENCHANT2, enchant_window(ESSENCE))],
                ],
                None,
                "2 mögliche Stücke",
            ),
            // The picked row another piece than the item window's.
            (
                "picked another",
                vec![vec![(STORE, gear_store())], vec![(STORE, gear_store()), (ITEM, item_window(ARMOR, &["MSP +48"]))], vec![(STORE, gear_store()), (ITEM, item_window(ARMOR, &["MSP +48"])), (ENCHANT, enchant_window(ESSENCE))]],
                BOOTS_PICKED,
                "2 mögliche Stücke",
            ),
            // The item window of a piece that is no row of the store, or whose title was not read.
            (
                "no row",
                vec![vec![(STORE, armor_store(ARMOR))], vec![(STORE, armor_store(ARMOR)), (ITEM, item_window("Hill Patrol Boots", &["FLEE +13"]))], vec![(STORE, armor_store(ARMOR)), (ITEM, item_window("Hill Patrol Boots", &["FLEE +13"])), (ENCHANT, enchant_window(ESSENCE))]],
                None,
                "kein Stück Ausrüstung des Shops",
            ),
            (
                "unread title",
                vec![vec![(STORE, armor_store(ARMOR))], vec![(STORE, armor_store(ARMOR)), (ITEM, unread.clone())], vec![(STORE, armor_store(ARMOR)), (ITEM, unread.clone()), (ENCHANT, enchant_window(ESSENCE))]],
                None,
                "kein Stück Ausrüstung des Shops",
            ),
            // The item window closed before the enchantment's was read.
            (
                "closed",
                vec![vec![(STORE, armor_store(ARMOR))], vec![(STORE, armor_store(ARMOR)), (ITEM, item_window(ARMOR, &["MSP +48"]))], vec![(STORE, armor_store(ARMOR)), (ENCHANT, enchant_window(ESSENCE))]],
                None,
                "kein Item-Fenster einer Zeile und keine markierte Zeile",
            ),
            // No store open.
            ("no store", vec![vec![(ITEM, item_window(ARMOR, &["MSP +48"]))], vec![(ITEM, item_window(ARMOR, &["MSP +48"])), (ENCHANT, enchant_window(ESSENCE))]], None, "kein Shop offen"),
        ];
        for (what, frames, picked, why) in cases {
            let mut w = watch();
            let mut last = Outcome::default();
            for (k, wins) in frames.iter().enumerate() {
                last = look_at(&mut w, &mut db, wins, picked, 10.0 + k as f64);
            }
            let (given, note) = essence(&last);
            assert!(!given, "{what}: {:?}", last.rows);
            assert!(note.contains(why), "{what}: {:?}", last.notes);
        }
    }

    /// Two pieces of one item at two prices; the window of the first read while no row showed
    /// picked, the second's with its row picked (Minokko's Guard's Boots, 17.10.2026 14:24). When
    /// the store closes, the first window goes to the piece left without one: both go out. Never
    /// by a guess: two pieces left, or the window the same as the other's, keeps them back.
    #[test]
    fn a_window_read_without_a_pick_goes_to_the_last_piece_without_one() {
        const BOOTS: &str = "Hill Patrol Boots";
        let two_boots = || window(&[&[("Merchant Shop - Minokko", 20.0)], &[(BOOTS, 20.0), ("420,000 z", 200.0)], &[(BOOTS, 20.0), ("300,000 z", 200.0)], &[("Elunium", 20.0), ("80,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let second = Some((STORE.0 + 30, STORE.1 + 77, 270));
        let run = |first: &[&str], second_window: Option<&[&str]>| {
            let mut db = Prices::embedded();
            let mut w = watch();
            let store = (STORE, two_boots());
            // The first window closes before the second opens (the drawn windows have no option
            // boxes, whose pixels tell two windows of one item apart in the client).
            let mut seen = vec![look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 10.0)];
            seen.push(look_at(&mut w, &mut db, &[store.clone(), (ITEM, item_window(BOOTS, first))], None, 11.0));
            seen.push(look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 11.5));
            if let Some(opts) = second_window {
                // The second row clicked, then its window opened.
                seen.push(look_at(&mut w, &mut db, std::slice::from_ref(&store), second, 11.8));
                seen.push(look_at(&mut w, &mut db, &[store.clone(), (ITEM2, item_window(BOOTS, opts))], second, 12.0));
            }
            seen.push(look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 13.0));
            for t in [14.0, 15.0, 16.0] {
                seen.push(look_at(&mut w, &mut db, &[], None, t));
            }
            let mut out: Vec<(String, u64, Vec<String>)> = seen.iter().flat_map(got).filter(|r| r.0 == BOOTS).collect();
            out.sort();
            (out, seen.iter().flat_map(|o| o.notes.clone()).collect::<Vec<_>>())
        };
        let (out, notes) = run(&["FLEE +13"], Some(&["MHP +100"]));
        assert!(notes.iter().any(|n| n.ends_with("nicht zugeordnet: keine Zeile markiert, 2 Zeilen Hill Patrol Boots")), "{notes:#?}");
        assert_eq!(out, [(BOOTS.to_string(), 300_000, strings(&["MHP +100"])), (BOOTS.to_string(), 420_000, strings(&["FLEE +13"]))], "{notes:#?}");
        assert!(notes.contains(&"Item-Fenster: Hill Patrol Boots, Affixe: FLEE +13, beim Schließen des Ladens an das letzte Stück ohne Fenster (420.000 z)".to_string()), "{notes:#?}");
        // Both pieces left without a window: which one the window showed nobody knows.
        let (out, notes) = run(&["FLEE +13"], None);
        assert!(out.is_empty(), "{out:?}");
        assert!(notes.iter().any(|n| n.starts_with("verworfen: 2 Ausrüstung nicht vollständig erkannt")), "{notes:#?}");
        // The window without a pick the same as the picked piece's (read again): nothing left to give.
        let (out, notes) = run(&["MHP +100"], Some(&["MHP +100"]));
        assert_eq!(out, [(BOOTS.to_string(), 300_000, strings(&["MHP +100"]))], "{notes:#?}");
        assert!(notes.iter().any(|n| n.contains("Hill Patrol Boots (420.000 z, Item-Fenster fehlte)")), "{notes:#?}");
    }

    #[test]
    fn an_enchantment_of_the_picked_row_waits_with_it_for_its_item_window() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let store = (STORE, gear_store());
        // The armor's row picked: armor and boots held, the Elunium out.
        let a = look_at(&mut w, &mut db, std::slice::from_ref(&store), ARMOR_PICKED, 10.0);
        assert_eq!(got(&a), [("Elunium".to_string(), 80_000, Vec::new())]);
        assert!(a.notes.iter().any(|n| n.contains("2 Ausrüstung zurückgehalten, markiert: +7 Nordfeld Soldier's Armor für 1.150.000 z")), "{:?}", a.notes);
        // An enchantment's window and no item window: the picked row's piece keeps it, held.
        let b = look_at(&mut w, &mut db, &[store.clone(), (ENCHANT, enchant_window(ESSENCE))], ARMOR_PICKED, 11.0);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        assert!(b.notes.contains(&"Enchant-Fenster: Merchant's Essence Lv.1, an +7 Nordfeld Soldier's Armor (1.150.000 z), bleibt zurückgehalten bis zum Itemfenster".to_string()), "{:?}", b.notes);
        // Its item window: the armor goes with it, out once the window is closed.
        let c = look_at(&mut w, &mut db, &[store.clone(), (ENCHANT, enchant_window(ESSENCE)), (ITEM, item_window(ARMOR, &["MSP +48", "FLEE +9"]))], ARMOR_PICKED, 12.0);
        assert!(c.rows.is_empty(), "{:?}", c.rows);
        assert!(c.notes.iter().any(|n| n.contains("an die markierte Zeile +7 Nordfeld Soldier's Armor (1.150.000 z), geht raus, wenn das Itemfenster zu ist")), "{:?}", c.notes);
        // The store closed with it: in the first scan without them the armor goes out with its
        // options and the enchantment; the boots, never matched to a window, go nowhere.
        let d = look_at(&mut w, &mut db, &[], None, 13.0);
        assert_eq!(got(&d), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48", "FLEE +9", ESSENCE]))]);
        assert_eq!(d.notes, ["freigegeben: +7 Nordfeld Soldier's Armor (1.150.000 z), Affixe: MSP +48 | FLEE +9 | Merchant's Essence Lv.1"]);
        let e = look_at(&mut w, &mut db, &[], None, 14.0);
        assert_eq!(e.notes, ["verworfen: 1 Ausrüstung nicht vollständig erkannt: Hill Patrol Boots (420.000 z, Item-Fenster fehlte)"]);
        assert!(e.rows.is_empty());
        let f = look_at(&mut w, &mut db, &[(ITEM, item_window("Hill Patrol Boots", &["FLEE +13"]))], None, 15.0);
        assert!(f.rows.is_empty() && f.notes.iter().any(|n| n.ends_with("kein Shop offen, nicht zugeordnet")), "{:?}", f.notes);
    }

    /// A row with a price whose item the reading does not know (a forged piece's name cut where
    /// the window wraps it, BaZZaRs 15.10.2026) goes nowhere and says so when the store closes;
    /// the cart's "Zeny" lines are no rows.
    #[test]
    fn rows_of_unknown_items_are_noted_when_the_store_closes() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let store = window(&[
            &[("Merchant Shop - BaZZaRs", 20.0)],
            &[("Elunium", 20.0), ("80,000 z", 200.0)],
            &[("Very Very Very Str", 20.0), ("3,500,000 z", 200.0)],
            &[("ongMinokkosT…", 20.0)],
            &[("Buying Items", 250.0), ("25,000 Zeny", 250.0)],
            &[("Total : 250,000 z", 250.0)],
        ]);
        let a = look_at(&mut w, &mut db, &[(STORE, store)], None, 10.0);
        assert_eq!(got(&a), [("Elunium".to_string(), 80_000, Vec::new())]);
        look_at(&mut w, &mut db, &[], None, 11.0);
        let gone = look_at(&mut w, &mut db, &[], None, 12.0);
        assert_eq!(gone.notes, ["verworfen: 1 Zeilen nicht erkannt (kein Item des Spiels gelesen): Very Very Very StrongMinokkosT (3.500.000 z)"], "{:?}", gone.notes);
        assert_eq!(crate::marketcheck::note_rows(&gone.notes[0]), [("Very Very Very StrongMinokkosT".to_string(), 3_500_000)]);
    }

    #[test]
    fn a_picked_row_counts_while_the_store_shows_it() {
        let mut db = Prices::embedded();
        // Two armors of the same refine at the same price: only the picked row tells them apart.
        let store = window(&[
            &[("Merchant Shop - Bandito", 20.0)],
            &[(ARMOR, 20.0), ("1,150,000 z", 200.0)],
            &[(ARMOR, 20.0), ("1,150,000 z", 200.0)],
            &[("Buying Items", 250.0)],
        ]);
        let mut w = watch();
        look_at(&mut w, &mut db, &[(STORE, store.clone())], ARMOR_PICKED, 10.0);
        let a = look_at(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(ARMOR, &["MSP +48"]))], ARMOR_PICKED, 11.0);
        assert!(a.rows.is_empty() && a.notes.iter().any(|n| n.contains("an die markierte Zeile +7 Nordfeld Soldier's Armor (1.150.000 z)")), "{:?}", a.notes);
        // The other row picked and its window opened at once, the first one's closed: the new
        // window is read before the store again (since 1.3.43) and goes to the other of the two
        // rows alike (the first one has its own window); the first armor goes out, its window
        // gone, and the second once its window is closed.
        let b = look_at(&mut w, &mut db, &[(STORE, store.clone()), (ITEM2, item_window(ARMOR, &["FLEE +9"]))], BOOTS_PICKED, 12.0);
        assert!(b.notes.iter().any(|n| n.contains("an eine von 2 gleichen Zeilen (1.150.000 z)")), "{:?}", b.notes);
        assert_eq!(got(&b), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))]);
        let c = look_at(&mut w, &mut db, &[(STORE, store.clone())], BOOTS_PICKED, 13.0);
        assert_eq!(got(&c), [(ARMOR.to_string(), 1_150_000, strings(&["FLEE +9"]))]);
        // No row picked: one of the two all the same, which one changes no offer.
        let mut w = watch();
        look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
        let d = look_at(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(ARMOR, &["MSP +48"]))], None, 11.0);
        assert!(d.rows.is_empty() && d.notes.iter().any(|n| n.contains("an eine von 2 gleichen Zeilen (1.150.000 z)")), "{:?}", d.notes);
    }

    /// "[Costume] Black" over "Witch Hat ..." (NyaruVT, 16.10.2026): the client cut the name after
    /// a space, the dots a space further on. Its pixels give the name, cut short, and of the items
    /// that go on so only the client's tradable one is it: not the NPC list's "Costume Black Witch
    /// Hat" (no item of this game, stored so that day without its window), not its bound twin.
    #[test]
    fn a_costume_cut_after_a_space_is_the_clients_item() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let img = crate::imageops::load_png_rgba(&crate::testdata::path().join("market").join("kostuem_nyaru_panel.png")).unwrap();
        let cells = price_cells(&img);
        let hat = cells.iter().find(|c| c.value == 500_000_000).expect("the hat's price");
        let n = pixel_name_lines(&img, hat).expect("the hat's name from its pixels");
        assert_eq!((n.lines.clone(), n.cut), (strings(&["[Costume] Black", " Witch Hat"]), true));
        let name = pixel_name(&n, &mut db, &|names: &[&str]| row_icon_item(&img, hat, names));
        assert_eq!(name.as_deref(), Some("[Costume] Black Witch Hat..."));
        let item = crate::market::market_piece_in_row(&row_name(&name.unwrap()), &mut db).map(|p| p.0);
        assert_eq!(item.as_deref(), Some("[Costume] Black Witch Hat with Earflaps"));
        assert!(crate::gear::is_gear("[Costume] Black Witch Hat with Earflaps"));
        assert_eq!(db.items_cut_from("[Costume] Black Witch Hat"), ["[Costume] Black Witch Hat with Earflaps"]);
    }

    /// A store and the item window of one of its rows opened in the same scan (16.10.2026
    /// 15:53:09, the store closed again before the next scan): the store goes first, its title bar
    /// drawn as the client draws it; the window, read next, goes with its row.
    #[test]
    fn a_store_opened_with_an_item_window_is_read_first() {
        let mut db = Prices::embedded();
        let wins = [(STORE, armor_store(ARMOR)), (ITEM, item_window(ARMOR, &["MSP +48"]))];
        let mut f = frame_of(&wins, None, 90);
        uifont::paint(&mut f, STORE.0 as i32 + 16, STORE.1 as i32 + 16, "Merchant Shop - Bandito", [0, 0, 0, 255]).unwrap();
        let mut w = watch();
        let scan = |w: &mut ShopWatch, db: &mut Prices, f: &Rgba, now: f64| {
            let mut ocr = reads_of(f, wins.iter().map(|(win, l)| ((win.0 + 40, win.1 + 40), l.clone())).collect());
            w.scan(f, now, db, false, &mut ocr)
        };
        let a = scan(&mut w, &mut db, &f, 10.0);
        assert!(a.notes.iter().any(|n| n.starts_with("Verkaufsstand: Händler Bandito")), "{:?}", a.notes);
        let b = scan(&mut w, &mut db, &f, 10.3);
        assert!(b.notes.iter().any(|n| n.contains("an die einzige Zeile dieses Items (1.150.000 z)")), "{:?}", b.notes);
        let c = look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 11.0);
        assert_eq!(got(&c), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))], "{:?}", c.notes);
    }

    /// An item window one of whose option boxes no read gave for sure (the cursor over "HP
    /// Recovery Rate +38%" of Jaypie's armor, 17.10.2026 1259431, which went out with "MSP +32"
    /// alone) goes with no piece: the piece waits for a read that tells all of its options.
    #[test]
    fn an_item_window_with_an_unread_option_box_goes_with_no_piece() {
        let mut db = Prices::embedded();
        let mut w = watch();
        look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 10.0);
        let a = look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR)), (ITEM, item_window(ARMOR, &["MSP +48", UNREAD_BOX]))], None, 11.0);
        assert!(a.notes.iter().any(|n| n.ends_with("ein Optionskasten nicht sicher gelesen, nicht verwendet")), "{:?}", a.notes);
        assert!(!a.notes.iter().any(|n| n.contains("an die einzige Zeile")), "{:?}", a.notes);
        // Read cleanly (read again, as a store's windows are): the window goes with its row, the
        // piece out with both options once closed.
        let mut notes = Vec::new();
        for t in [12.0, 12.3] {
            notes.extend(look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR)), (ITEM, item_window(ARMOR, &["MSP +48", "FLEE +9"]))], None, t).notes);
        }
        assert!(notes.iter().any(|n| n.contains("an die einzige Zeile dieses Items (1.150.000 z)")), "{notes:?}");
        let c = look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 13.0);
        assert_eq!(got(&c), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48", "FLEE +9"]))], "{:?}", c.notes);
    }

    /// The game's tooltip of the row under the mouse covers the rows: the read shows the same
    /// merchant's title and no row (KiabMerch, 16.10.2026 15:52:54). The store stays; its armor
    /// still waits for its window, which goes with it.
    #[test]
    fn a_store_under_a_tooltip_stays_the_same_store() {
        let mut db = Prices::embedded();
        let mut w = watch();
        look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 10.0);
        let covered = window(&[&[("Merchant Shop - Bandito", 20.0)], &[("Buying Items", 250.0)]]);
        let a = look_at(&mut w, &mut db, &[(STORE, covered)], None, 11.0);
        assert!(!a.notes.iter().any(|n| n.starts_with("verworfen")), "{:?}", a.notes);
        let b = look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR)), (ITEM, item_window(ARMOR, &["MSP +48"]))], None, 12.0);
        assert!(b.notes.iter().any(|n| n.contains("an die einzige Zeile dieses Items (1.150.000 z)")), "{:?}", b.notes);
    }

    /// The game's tooltip of the row under the mouse over its name (MesoMaker's "+9 Silver Guard",
    /// 17.10.2026 15:28:30): the OCR's read there is the tooltip's text without the refine, and went
    /// in as "Silver Guard". A name under the tooltip is no name; the row next to it goes out.
    #[test]
    fn a_rows_name_under_the_tooltip_is_none() {
        // The rows 32 px apart, as the client draws them (shop_162522.txt).
        let at = |r: u32| 40.0 + 32.0 * r as f32;
        let store = vec![
            line("Merchant Shop - MesoMaker", 20.0, at(0)),
            line("Silver Guard", 20.0, at(1)),
            line("9,999,999 z", 200.0, at(1)),
            line("Elunium", 20.0, at(2)),
            line("80,000 z", 200.0, at(2)),
            line("Buying Items", 250.0, at(3)),
        ];
        let wins = vec![(STORE, store)];
        let scan = |tip: bool| {
            let mut f = frame_of(&wins, None, 90);
            for (r, price) in [(1u32, "9,999,999 Z"), (2, "80,000 Z")] {
                let top = STORE.1 + 37 + 32 * r;
                for y in top..top + 20 {
                    for x in STORE.0 + 30..STORE.0 + 300 {
                        let i = ((y * f.w + x) * 4) as usize;
                        // The box as the client draws it over the name (110 x 16 px).
                        let grey = tip && r == 1 && (STORE.0 + 70..STORE.0 + 180).contains(&x) && (top + 2..top + 18).contains(&y);
                        f.data[i..i + 3].copy_from_slice(&if grey { UNDER_TIP } else { [255, 255, 255] });
                    }
                }
                draw_price(&mut f, STORE.0 + 200, top + 6, price, [0, 0, 0], None);
            }
            let mut ocr = reads_of(&f, wins.iter().map(|(win, l)| ((win.0 + 40, win.1 + 40), l.clone())).collect());
            let mut db = Prices::embedded();
            watch().scan(&f, 10.0, &mut db, false, &mut ocr)
        };
        // Without the tooltip the read names the row.
        let a = scan(false);
        assert!(got(&a).iter().any(|r| r.0 == "Silver Guard"), "{:?} {:?}", a.kind, a.notes);
        let b = scan(true);
        assert_eq!(got(&b), [("Elunium".to_string(), 80_000, Vec::new())], "{:?} {:?}", b.kind, b.notes);
    }

    /// A costume as the store's row names it without its brackets ("Costume 3D Glasses" of
    /// "[Costume] 3D Glasses", 16.10.2026) is gear as the server takes it: it waits for its
    /// item window instead of going out to be refused, under the client's name for it.
    #[test]
    fn a_costume_without_its_brackets_is_gear() {
        let mut db = Prices::embedded();
        let store = window(&[&[("Merchant Shop - SonnenTanz", 20.0)], &[("Costume 3D Glasses", 20.0), ("6,999,999 z", 200.0)], &[("Elunium", 20.0), ("80,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let mut w = watch();
        let a = look_at(&mut w, &mut db, &[(STORE, store)], None, 10.0);
        assert_eq!(got(&a), [("Elunium".to_string(), 80_000, Vec::new())], "{:?}", a.notes);
        assert!(a.notes.contains(&"zurückgehalten: Ausrüstung ohne Itemfenster: [Costume] 3D Glasses (6.999.999 z)".to_string()), "{:?}", a.notes);
    }

    /// Subjugation Team's Armor below +9 carries no options and no essence (`gear::bare`): it goes
    /// out at once, the +9 one waits for its item window. So does the set's Shoulder Belt: up to
    /// 1.3.242 every one waited for its window and was dropped without (Cyberknight, GiveMeZeny).
    #[test]
    fn bare_gear_goes_without_its_item_window() {
        let mut db = Prices::embedded();
        let store = window(&[
            &[("Merchant Shop - Spiritsell", 20.0)],
            &[("Subjugation Team's Armor", 20.0), ("200,000 z", 200.0)],
            &[("+9 Subjugation Team's Armor", 20.0), ("14,000,000 z", 200.0)],
            &[("Subjugation Team's Shoulder Belt", 20.0), ("215,000 z", 200.0)],
            &[("Buying Items", 250.0)],
        ]);
        let mut w = watch();
        let a = look_at(&mut w, &mut db, &[(STORE, store)], None, 10.0);
        assert_eq!(
            got(&a),
            [("Subjugation Team's Armor".to_string(), 200_000, Vec::new()), ("Subjugation Team's Shoulder Belt".to_string(), 215_000, Vec::new())],
            "{:?}",
            a.notes
        );
        assert!(a.notes.contains(&"zurückgehalten: Ausrüstung ohne Itemfenster: +9 Subjugation Team's Armor (14.000.000 z)".to_string()), "{:?}", a.notes);
    }

    /// A scan of windows as [`look_at`], the picked row's blue over `band` with `price` drawn in
    /// it in the client's price font (what [`picked_price`] reads).
    fn look_at_pick(w: &mut ShopWatch, db: &mut Prices, wins: &Wins, band: Option<(u32, u32, u32)>, price: &str, now: f64) -> Outcome {
        let mut f = frame_of(wins, band, 90);
        if let Some((_, y0, _)) = band {
            draw_price(&mut f, STORE.0 + 200, y0 + 6, price, [0, 0, 0], None);
        }
        let mut ocr = reads_of(&f, wins.iter().map(|(win, l)| ((win.0 + 40, win.1 + 40), l.clone())).collect());
        w.scan(&f, now, db, false, &mut ocr)
    }

    /// The click on a row picks it and opens its item window; the store is read again only after
    /// that window was closed and the next row clicked. ClaudeAkabane's twelve Jur and Kwasar's
    /// nine Hill Patrol Boots (16.10.2026): of 41 windows, 28 went with no row. The window goes
    /// with the row the frame showed picked when it appeared, by the price in the blue band; of
    /// rows alike in all the market keeps, each window to its own.
    #[test]
    fn an_item_window_goes_with_the_row_picked_when_it_appeared() {
        let mut db = Prices::embedded();
        let boots = "Hill Patrol Boots";
        let store = window(&[
            &[("Merchant Shop - Kwasar", 20.0)],
            &[(boots, 20.0), ("200,000 z", 200.0)],
            &[(boots, 20.0), ("200,000 z", 200.0)],
            &[(boots, 20.0), ("300,000 z", 200.0)],
            &[("Buying Items", 250.0)],
        ]);
        let row = |r: u32| Some((STORE.0 + 30, STORE.1 + 37 + 20 * r, 270));
        let mut w = watch();
        let a = look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
        assert!(a.notes.iter().any(|n| n.contains("3 Ausrüstung zurückgehalten")), "{:?}", a.notes);
        // The third row clicked: its window is read before the store again.
        let b = look_at_pick(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(boots, &["MHP +184", "FLEE +5"]))], row(3), "300,000 Z", 11.0);
        assert!(b.notes.iter().any(|n| n.contains("an die beim Öffnen markierte Zeile Hill Patrol Boots (300.000 z)")), "{:?}", b.notes);
        // Closed: its piece goes out.
        let c = look_at_pick(&mut w, &mut db, &[(STORE, store.clone())], row(3), "300,000 Z", 12.0);
        assert_eq!(got(&c), [(boots.to_string(), 300_000, strings(&["MHP +184", "FLEE +5"]))], "{:?}", c.notes);
        // The first row clicked: one of the two rows at 200.000 z.
        let d = look_at_pick(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(boots, &["MHP +232", "HIT +7"]))], row(1), "200,000 Z", 13.0);
        assert!(d.notes.iter().any(|n| n.contains("an die beim Öffnen markierte Zeile Hill Patrol Boots (200.000 z)")), "{:?}", d.notes);
        let e = look_at_pick(&mut w, &mut db, &[(STORE, store.clone())], row(1), "200,000 Z", 14.0);
        assert_eq!(got(&e), [(boots.to_string(), 200_000, strings(&["MHP +232", "HIT +7"]))], "{:?}", e.notes);
        // The second row: the other piece at 200.000 z, no contradiction of the first.
        let f = look_at_pick(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(boots, &["MHP +167", "DEF +33"]))], row(2), "200,000 Z", 15.0);
        assert!(!f.notes.iter().any(|n| n.contains("widerspricht")), "{:?}", f.notes);
        let g = look_at_pick(&mut w, &mut db, &[(STORE, store.clone())], row(2), "200,000 Z", 16.0);
        assert_eq!(got(&g), [(boots.to_string(), 200_000, strings(&["MHP +167", "DEF +33"]))], "{:?}", g.notes);
    }

    /// schaxty's Nordium Plate at 990.000 z (17.10.2026 16:08): its window read once without the
    /// option box over a store's sign, then opened again whole with no row picked. The whole
    /// window goes to the piece whose read it holds, and that piece goes out again with all of it.
    #[test]
    fn a_window_read_whole_later_goes_to_its_piece() {
        let mut db = Prices::embedded();
        let plate = "Nordium Plate";
        let store = window(&[
            &[("Merchant Shop - schaxty", 20.0)],
            &[(plate, 20.0), ("890,000 z", 200.0)],
            &[(plate, 20.0), ("990,000 z", 200.0)],
            &[("Buying Items", 250.0)],
        ]);
        let row = |r: u32| Some((STORE.0 + 30, STORE.1 + 37 + 20 * r, 270));
        let mut w = watch();
        let a = look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
        assert!(a.notes.iter().any(|n| n.contains("2 Ausrüstung zurückgehalten")), "{:?}", a.notes);
        let b = look_at_pick(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(plate, &["MHP +238"]))], row(2), "990,000 Z", 11.0);
        assert!(b.notes.iter().any(|n| n.contains("an die beim Öffnen markierte Zeile Nordium Plate (990.000 z)")), "{:?}", b.notes);
        let c = look_at_pick(&mut w, &mut db, &[(STORE, store.clone())], row(2), "990,000 Z", 12.0);
        assert_eq!(got(&c), [(plate.to_string(), 990_000, strings(&["MHP +238"]))], "{:?}", c.notes);
        let whole = ["MHP +238", "Variable Casting Time -9%"];
        let d = look_at(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(plate, &whole))], None, 13.0);
        assert!(!d.notes.iter().any(|n| n.contains("nicht zugeordnet")), "{:?}", d.notes);
        let e = look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 14.0);
        let sent: Vec<_> = d.rows.iter().chain(e.rows.iter()).map(|r| (r.item.clone(), r.price, r.affixes.clone())).collect();
        assert_eq!(sent, [(plate.to_string(), 990_000, strings(&whole))], "{:?} {:?}", d.notes, e.notes);
    }

    /// GeForce's five +7 Nordfeld Platinum Helms at 4.499.999 z (17.10.2026 13:34): every row's
    /// window opened in turn, four of them without options. Windows alike went to the first
    /// helm, three were never sent. Each window goes to the row picked when it appeared, by its
    /// place among the rows at that price; the helms alike go as one offer, with their number.
    #[test]
    fn windows_alike_of_rows_alike_go_to_each_row() {
        let mut db = Prices::embedded();
        let helm = "+7 Nordfeld Platinum Helm";
        let price = "4,499,999 z";
        let mut lines: Vec<&[(&str, f32)]> = vec![&[("Merchant Shop - GeForce", 20.0)]];
        let row_lines: &[(&str, f32)] = &[(helm, 20.0), (price, 200.0)];
        for _ in 0..5 {
            lines.push(row_lines);
        }
        let buying: &[(&str, f32)] = &[("Buying Items", 250.0)];
        lines.push(buying);
        let store = window(&lines);
        let look = |w: &mut ShopWatch, db: &mut Prices, item: Option<&[&str]>, picked: u32, now: f64| {
            let band = (STORE.0 + 30, STORE.1 + 37 + 20 * picked, 270);
            let mut wins = vec![(STORE, store.clone())];
            if let Some(options) = item {
                wins.push((ITEM, item_window(helm, options)));
            }
            let mut f = frame_of(&wins, Some(band), 90);
            // Every row's price as the client draws it, on the window's white but the picked one.
            for r in 1..=5 {
                if r != picked {
                    for y in STORE.1 + 37 + 20 * r..STORE.1 + 57 + 20 * r {
                        for x in STORE.0 + 190..STORE.0 + 300 {
                            let i = ((y * f.w + x) * 4) as usize;
                            f.data[i..i + 3].copy_from_slice(&[255, 255, 255]);
                        }
                    }
                }
                draw_price(&mut f, STORE.0 + 200, STORE.1 + 37 + 20 * r + 6, "4,499,999 Z", [0, 0, 0], None);
            }
            let mut ocr = reads_of(&f, wins.iter().map(|(win, l)| ((win.0 + 40, win.1 + 40), l.clone())).collect());
            w.scan(&f, now, db, false, &mut ocr)
        };
        let mut w = watch();
        let a = look(&mut w, &mut db, None, 1, 10.0);
        assert!(a.notes.iter().any(|n| n.contains("5 Ausrüstung zurückgehalten")), "{:?}", a.notes);
        let none: &[&str] = &[];
        let mut sent: Vec<(String, u64, Vec<String>, Option<u32>)> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut t = 11.0;
        for (picked, options) in [(1, none), (2, &["MHP +50", "HIT +1"][..]), (3, none), (4, none), (5, none)] {
            for item in [Some(options), None] {
                let o = look(&mut w, &mut db, item, picked, t);
                sent.extend(o.rows.iter().map(|r| (r.item.clone(), r.price, r.affixes.clone(), r.amount)));
                notes.extend(o.notes.iter().filter(|n| !n.starts_with("Verkaufsstand")).cloned());
                t += 1.0;
            }
        }
        let plain: Vec<Option<u32>> = sent.iter().filter(|s| s.2.is_empty()).map(|s| s.3).collect();
        assert!(sent.iter().any(|s| s.2 == strings(&["MHP +50", "HIT +1"])), "{sent:?}");
        assert_eq!(plain.len(), 4, "every plain helm went out: {sent:?} {notes:#?}");
        assert_eq!(plain.last().copied().flatten(), Some(4), "the four alike as four: {sent:?}");
    }

    /// The game's tooltip of the row under the mouse lies over the row just clicked, its price
    /// too, and over it already while the mouse rested there before the click (aaappo's three
    /// Archeologist's Shoes, 17.10.2026 12:12:18: the window of the one at 99.999 z went with no
    /// row and the piece was dropped). The window goes with the row at the band's place, by the
    /// price an earlier read showed there; not once the rows scrolled.
    #[test]
    fn an_item_window_goes_with_its_row_under_the_tooltip() {
        let mut db = Prices::embedded();
        let shoes = "Archeologist's Shoes";
        let store = window(&[
            &[("Merchant Shop - aaappo", 20.0)],
            &[(shoes, 20.0), ("150,000 z", 200.0)],
            &[(shoes, 20.0), ("50,000 z", 200.0)],
            &[(shoes, 20.0), ("99,999 z", 200.0)],
            &[("Buying Items", 250.0)],
        ]);
        // The store as the client draws it: each row's price in its place (`prices`, top to
        // bottom), none under the tooltip over the row `tip`, the picked row's blue darkened under
        // it where the row was clicked (`picked`).
        let scan = |w: &mut ShopWatch, db: &mut Prices, wins: &Wins, prices: &[&str], tip: Option<u32>, picked: bool, now: f64| {
            let mut f = frame_of(wins, None, 90);
            for (r, p) in prices.iter().enumerate() {
                let r = r as u32 + 1;
                let top = STORE.1 + 37 + 20 * r;
                let color = if picked && tip == Some(r) { PICKED_UNDER_TIP } else { [255, 255, 255] };
                for y in top..top + 20 {
                    for x in STORE.0 + 30..STORE.0 + 300 {
                        let i = ((y * f.w + x) * 4) as usize;
                        f.data[i..i + 3].copy_from_slice(&color);
                    }
                }
                if tip != Some(r) {
                    draw_price(&mut f, STORE.0 + 200, top + 6, p, [0, 0, 0], None);
                }
            }
            let mut ocr = reads_of(&f, wins.iter().map(|(win, l)| ((win.0 + 40, win.1 + 40), l.clone())).collect());
            w.scan(&f, now, db, false, &mut ocr)
        };
        let prices = ["150,000 Z", "50,000 Z", "99,999 Z"];
        let window_of = |opts: &[&str]| (ITEM, item_window(shoes, opts));
        let mut w = watch();
        let a = scan(&mut w, &mut db, &[(STORE, store.clone())], &prices, None, false, 10.0);
        assert!(a.notes.iter().any(|n| n.contains("3 Ausrüstung zurückgehalten")), "{:?}", a.notes);
        // The mouse on the third row, then the click: its item window opens.
        scan(&mut w, &mut db, &[(STORE, store.clone())], &prices, Some(3), false, 11.0);
        let mut notes = Vec::new();
        for t in [12.0, 12.3] {
            notes.extend(scan(&mut w, &mut db, &[(STORE, store.clone()), window_of(&["MHP +232", "FLEE +13", "MHP +196"])], &prices, Some(3), true, t).notes);
        }
        assert!(notes.iter().any(|n| n.contains("an die beim Öffnen markierte Zeile Archeologist's Shoes (99.999 z)")), "{notes:?}");
        // Closed: its piece goes out.
        let c = scan(&mut w, &mut db, &[(STORE, store.clone())], &prices, None, false, 13.0);
        assert_eq!(got(&c), [(shoes.to_string(), 99_999, strings(&["MHP +232", "FLEE +13", "MHP +196"]))], "{:?}", c.notes);
        // The rows scrolled by one since the read (other prices in their places): which row the
        // band shows is not known.
        let mut w = watch();
        scan(&mut w, &mut db, &[(STORE, store.clone())], &prices, None, false, 20.0);
        let mut notes = Vec::new();
        for t in [21.0, 21.3] {
            notes.extend(scan(&mut w, &mut db, &[(STORE, store.clone()), window_of(&["MHP +232", "FLEE +13", "MHP +196"])], &["50,000 Z", "99,999 Z", "1,000 Z"], Some(3), true, t).notes);
        }
        assert!(!notes.iter().any(|n| n.contains("markierte Zeile")), "{notes:?}");
    }

    /// The prices of a store's rows from its reads: a price covered in one read stays from the read
    /// before while the others stand where they stood; rows that moved start anew.
    #[test]
    fn a_stores_prices_stay_where_a_read_shows_none() {
        let at = |y: u32, w: u32| Rect { x: 200 - w, y, w, h: 9 };
        let first = [(at(60, 50), 150_000), (at(80, 44), 50_000), (at(100, 44), 99_999)];
        // The third covered: kept from the read before.
        let covered = merged_marks(&first, &first[..2]);
        assert_eq!(covered.len(), 3);
        assert!(covered.contains(&(at(100, 44), 99_999)));
        // Scrolled: another price where one stood; this read's alone.
        let scrolled = [(at(60, 44), 50_000), (at(80, 44), 99_999)];
        assert_eq!(merged_marks(&first, &scrolled), scrolled);
        // A read with no price at all keeps the last.
        assert_eq!(merged_marks(&first, &[]), first);
    }

    /// A buying store opens with the "Sellable Item List" over its title bar (Ragnar's,
    /// 16.10.2026 1555518): rows read then wait for a read that shows them with the merchant
    /// and go out with him, once; a row no read named him with goes nowhere when the store
    /// closes (the server keeps no price without a merchant and was never asked again).
    #[test]
    fn rows_read_under_a_covered_title_bar_wait_for_the_merchant() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let steel: &[(&str, f32)] = &[("Steel", 20.0), ("220 ea", 180.0), ("15,000 z", 240.0)];
        let elunium: &[(&str, f32)] = &[("Elunium", 20.0), ("5 ea", 180.0), ("80,000 z", 240.0)];
        let sell: &[(&str, f32)] = &[("Sell", 150.0)];
        let covered = window(&[&[("Sellable Item List", 20.0)], steel, elunium, sell]);
        let a = look_at(&mut w, &mut db, &[(STORE, covered)], None, 10.0);
        assert_eq!(a.kind, Some(StoreKind::Buying), "{:?}", a.notes);
        assert!(got(&a).is_empty(), "{:?}", a.rows);
        assert!(a.notes.contains(&"Kauf-Shop: Händler nicht gelesen, 2 Zeilen, 0 neu, 2 warten auf den Händler".to_string()), "{:?}", a.notes);
        // The list moved away: the title bar shows the merchant, Elunium sold out meanwhile.
        let named = window(&[&[("Buying Shop - Ragnar", 20.0)], steel, sell]);
        let b = look_at(&mut w, &mut db, &[(STORE, named.clone())], None, 11.0);
        assert_eq!((got(&b), b.merchant.as_deref()), (vec![("Steel".to_string(), 15_000, Vec::new())], Some("Ragnar")));
        assert!(b.notes.contains(&"Kauf-Shop: Händler Ragnar, 1 Zeilen, 1 neu, 1 warten auf den Händler".to_string()), "{:?}", b.notes);
        assert!(look_at(&mut w, &mut db, &[(STORE, named)], None, 11.5).rows.is_empty());
        // Closed: the Elunium no read named Ragnar with goes nowhere.
        let mut notes = Vec::new();
        for t in [12.0, 12.5, 13.0] {
            let o = look_at(&mut w, &mut db, &[], None, t);
            assert!(o.rows.is_empty(), "{:?}", o.rows);
            notes.extend(o.notes);
        }
        assert!(notes.contains(&"verworfen: 1 Zeilen ohne Händler, kein Lesen zeigte sie mit seinem Namen: Elunium (80.000 z)".to_string()), "{notes:?}");
    }

    /// The tooltip of a row under the mouse covers the title bar (Darkiii's store, 16.10.2026
    /// 1612058): a piece keeps the merchant an earlier read of its row named and goes out with
    /// him. A piece no read named a merchant with waits for one.
    #[test]
    fn a_piece_keeps_its_merchant_while_a_tooltip_covers_the_title_bar() {
        let mut db = Prices::embedded();
        let item = (ITEM, item_window(ARMOR, &["MSP +48"]));
        let covered = window(&[&[("+7 Triple Malicious Gladius [3]", 40.0)], &[(ARMOR, 20.0), ("1,150,000 z", 200.0)], &[("Elunium", 20.0), ("80,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let mut w = watch();
        let a = look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 10.0);
        assert_eq!((got(&a), a.merchant.as_deref()), (vec![("Elunium".to_string(), 80_000, Vec::new())], Some("Bandito")));
        let b = look_at(&mut w, &mut db, &[(STORE, covered.clone())], None, 11.0);
        assert!(b.rows.is_empty() && b.notes.iter().any(|n| n.starts_with("Verkaufsstand: Händler nicht gelesen")), "{:?}", b.notes);
        assert!(look_at(&mut w, &mut db, &[(STORE, covered.clone()), item.clone()], None, 12.0).rows.is_empty());
        let c = look_at(&mut w, &mut db, &[(STORE, covered.clone())], None, 13.0);
        assert_eq!((got(&c), c.merchant.as_deref()), (vec![(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))], Some("Bandito")), "{:?}", c.notes);
        // The title bar covered from the first read on: the Elunium and the armor told completely
        // wait, and go out with the merchant of the first read that names him.
        let mut w = watch();
        let d = look_at(&mut w, &mut db, &[(STORE, covered.clone())], None, 10.0);
        assert!(d.rows.is_empty() && d.notes.contains(&"Verkaufsstand: Händler nicht gelesen, 2 Zeilen, 0 neu, 1 warten auf den Händler, 1 Ausrüstung zurückgehalten".to_string()), "{:?}", d.notes);
        look_at(&mut w, &mut db, &[(STORE, covered.clone()), item.clone()], None, 11.0);
        let e = look_at(&mut w, &mut db, &[(STORE, covered)], None, 12.0);
        assert!(e.rows.is_empty(), "{:?}", e.rows);
        let f = look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 13.0);
        let mut both = got(&f);
        both.sort();
        assert_eq!((both, f.merchant.as_deref()), (vec![(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"])), ("Elunium".to_string(), 80_000, Vec::new())], Some("Bandito")), "{:?}", f.notes);
    }

    #[test]
    fn another_store_in_the_same_place_is_another_session() {
        let mut db = Prices::embedded();
        let mut w = watch();
        look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 10.0);
        // The next store opens where the last one was, its merchant not read and none of its rows
        // the last one's: the armor of the last one goes nowhere, and its window finds no row.
        // Its Mithril Ore waits for a read that names its merchant.
        let other = window(&[&[("Hill Patrol Boots", 20.0), ("420,000 z", 200.0)], &[("Mithril Ore", 20.0), ("698,999 z", 200.0)], &[("Buying Items", 250.0)]]);
        let a = look_at(&mut w, &mut db, &[((STORE.0, STORE.1, STORE.2, STORE.3 + 10), other.clone())], None, 11.0);
        assert_eq!(a.notes.first().map(String::as_str), Some("verworfen: 1 Ausrüstung nicht vollständig erkannt: +7 Nordfeld Soldier's Armor (1.150.000 z, Item-Fenster fehlte)"), "{:?}", a.notes);
        assert!(got(&a).is_empty() && a.notes.iter().any(|n| n.contains(", 1 warten auf den Händler")), "{:?}", a.notes);
        let b = look_at(&mut w, &mut db, &[((STORE.0, STORE.1, STORE.2, STORE.3 + 10), other), (ITEM, item_window(ARMOR, &["MSP +48"]))], None, 12.0);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        // The next store's rows not read at all (other pixels where the last one's rows were): the
        // last one's session ends there, and the armor's window goes with nothing.
        let mut w = watch();
        look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 10.0);
        let unread = window(&[&[("Qwx Thing", 20.0), ("420,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let c = look_at(&mut w, &mut db, &[(STORE, unread.clone())], ARMOR_PICKED, 11.0);
        assert_eq!(c.notes, ["verworfen: 1 Ausrüstung nicht vollständig erkannt: +7 Nordfeld Soldier's Armor (1.150.000 z, Item-Fenster fehlte)"]);
        let d = look_at(&mut w, &mut db, &[(STORE, unread), (ITEM, item_window(ARMOR, &["MSP +48"]))], ARMOR_PICKED, 12.0);
        assert!(d.rows.is_empty() && d.notes.iter().any(|n| n.ends_with("kein Shop offen, nicht zugeordnet")), "{:?}", d.notes);
        // The same merchant's store, moved: the same session.
        let mut w = watch();
        look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 10.0);
        let c = look_at(&mut w, &mut db, &[(ENCHANT2, armor_store(ARMOR))], None, 11.0);
        assert!(c.rows.is_empty() && !c.notes.iter().any(|n| n.starts_with("verworfen") || n.starts_with("zurückgehalten")), "{:?}", c.notes);
    }

    #[test]
    fn windows_take_turns_in_a_busy_market() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let reads = |speck: u8| {
            let f = frame_with_windows(&[STORE, ITEM], None, speck);
            let ocr = reads_of(&f, vec![((STORE.0 + 40, STORE.1 + 40), armor_store(ARMOR)), ((ITEM.0 + 40, ITEM.1 + 40), item_window(ARMOR, &["MSP +48"]))]);
            (f, ocr)
        };
        // The world moves around both windows on every scan: they are read in turn, not the
        // larger one only. The item window, read before the store (the larger one first), is
        // read again once the store was: then it goes with its piece, which waits while the
        // window is open.
        let mut order = String::new();
        let mut out = Vec::new();
        for k in 0..6 {
            let (f, mut ocr) = reads(60 + 20 * k as u8);
            let o = w.scan(&f, 10.0 + k as f64, &mut db, false, &mut ocr);
            order.push(if o.notes.iter().any(|n| n.starts_with("Verkaufsstand")) { 's' } else if o.notes.iter().any(|n| n.starts_with("Item-Fenster")) { 'i' } else { '-' });
            out.extend(got(&o));
        }
        assert_eq!(order, "isisis");
        assert_eq!(out, [("Elunium".to_string(), 80_000, Vec::new())]);
        // A new window comes before a window whose surroundings moved.
        let f = frame_with_windows(&[STORE, ITEM, ENCHANT], None, 60);
        let mut ocr = reads_of(&f, vec![((STORE.0 + 40, STORE.1 + 40), armor_store(ARMOR)), ((ITEM.0 + 40, ITEM.1 + 40), item_window(ARMOR, &["MSP +48"])), ((ENCHANT.0 + 40, ENCHANT.1 + 40), enchant_window(ESSENCE))]);
        let o = w.scan(&f, 20.0, &mut db, false, &mut ocr);
        assert!(o.notes.iter().any(|n| n.starts_with("Enchant-Fenster")), "{:?}", o.notes);
        // The item window closed: the armor with its options and the enchantment.
        let o = look_at(&mut w, &mut db, &[(STORE, armor_store(ARMOR))], None, 21.0);
        assert_eq!(got(&o), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48", ESSENCE]))]);
    }

    /// A store of forged pieces by "Bandito": a forged Gladius, a Finger with star crumbs whose name
    /// the window wraps, a plain Gladius and an Elunium.
    fn forge_store() -> Vec<TextLine> {
        real(&[
            (16.0, 22.0, 13.0, "Merchant Shop - Bandito"),
            (76.0, 45.0, 11.0, "BanditosGladius"),
            (193.0, 43.0, 12.0, "6,000,000 z"),
            (76.0, 72.0, 12.0, "Very Very Very Str"),
            (193.0, 72.0, 12.0, "3,999,999 z"),
            (59.0, 83.0, 14.0, "1 ongBanditosFinger"),
            (76.0, 106.0, 11.0, "Gladius"),
            (193.0, 104.0, 12.0, "1,950,000 z"),
            (76.0, 130.0, 11.0, "Elunium"),
            (205.0, 128.0, 12.0, "80,000 z"),
            (230.0, 160.0, 12.0, "Buying Items"),
        ])
    }

    /// The item window of a forged piece titled `title` (see `forged_gladius_window`).
    fn forged_window(title: &str) -> Vec<TextLine> {
        let mut l = forged_gladius_window();
        l[0].text = title.into();
        l
    }

    #[test]
    fn a_forged_piece_goes_out_as_the_plain_item_with_its_maker() {
        let mut db = Prices::embedded();
        let crafted = crafted_rows(&forge_store(), &parse_store(&forge_store(), &mut db), &mut db);
        let names: Vec<(String, u64, String, Option<String>)> = crafted.iter().map(|(r, c)| (r.item.clone(), r.price, c.maker.clone(), c.stars.clone())).collect();
        assert_eq!(names, [("Gladius".to_string(), 6_000_000, "Bandito".to_string(), None), ("Finger".to_string(), 3_999_999, "Bandito".to_string(), Some("Very Very Very Strong".to_string()))]);
        let big = (380, 30, 420, 460);
        let mut w = watch();
        let store = (STORE, forge_store());
        let a = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 10.0);
        assert_eq!(got(&a), [("Elunium".to_string(), 80_000, Vec::new())]);
        assert!(a.notes.contains(&"zurückgehalten: Ausrüstung ohne Itemfenster: Gladius (hergestellt) (6.000.000 z)".to_string()), "{:?}", a.notes);
        let options = ["HIT +23", "ASPD +14% (After Attack Delay Reduction)", "Physical Damage to Angel Monsters +5%"];
        // Its item window: the plain Gladius with who made it, never the plain row's; out when
        // the window shows another piece (each window takes the place of the one before).
        let b = look_at(&mut w, &mut db, &[store.clone(), (big, forged_window("BanditosGladius"))], None, 11.0);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        // The Finger, with its star crumbs.
        let c = look_at(&mut w, &mut db, &[store.clone(), ((big.0, big.1, big.2, big.3 + 10), forged_window("Very Very Very StrongBanditosFinger"))], None, 12.0);
        let mut want = vec!["Hergestellt von Bandito".to_string()];
        want.extend(strings(&options));
        assert_eq!(got(&c), [("Gladius".to_string(), 6_000_000, want)]);
        // Another maker's Gladius: no row. The plain one's window: the plain row.
        let d = look_at(&mut w, &mut db, &[store.clone(), ((big.0, big.1, big.2, big.3 + 20), forged_window("WanderersGladius"))], None, 13.0);
        assert!(d.notes.iter().any(|n| n.ends_with("hergestellt, keiner Zeile zugeordnet")), "{:?}", d.notes);
        let mut want = strings(&["Hergestellt von Bandito", "Very Very Very Strong"]);
        want.extend(strings(&options));
        assert_eq!(got(&d), [("Finger".to_string(), 3_999_999, want)]);
        let e = look_at(&mut w, &mut db, &[store.clone(), ((big.0, big.1, big.2, big.3 + 30), forged_window("Gladius [3]"))], None, 14.0);
        assert!(e.rows.is_empty(), "{:?}", e.rows);
        let f = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 15.0);
        assert_eq!(got(&f), [("Gladius".to_string(), 1_950_000, strings(&options))]);
    }

    /// A brewed item that is no gear (an Embryo with its maker in the row, Sumosell 17.10.2026)
    /// carries neither options nor enchantments: it goes out with its maker without its item
    /// window, as the plain rows of the store do (the user's rule).
    #[test]
    fn a_brewed_item_goes_out_with_its_maker_without_a_window() {
        let mut db = Prices::embedded();
        let mut lines = forge_store();
        lines[1].text = "BanditosEmbryo".into();
        lines[2].text = "55,555 z".into();
        let crafted = crafted_rows(&lines, &parse_store(&lines, &mut db), &mut db);
        assert_eq!(crafted.iter().map(|(r, c)| (r.item.as_str(), c.maker.as_str())).collect::<Vec<_>>()[0], ("Embryo", "Bandito"));
        let mut w = watch();
        let store = (STORE, lines);
        let a = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 10.0);
        assert!(!a.notes.iter().any(|n| n.contains("Embryo (hergestellt)")), "{:?}", a.notes);
        let b = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 11.0);
        let all: Vec<(String, u64, Vec<String>)> = got(&a).into_iter().chain(got(&b)).collect();
        assert!(all.contains(&("Embryo".to_string(), 55_555, strings(&["Hergestellt von Bandito"]))), "{all:?}");
        assert!(!a.checked.iter().chain(&b.checked).any(|(i, _)| i == "Embryo"), "no window was read");
    }

    /// A brewed item whose maker the client has not loaded yet: the row shows "Nameless"
    /// (MSI_NAMELESS_USER), a read later the maker (Sell.all.and.Nothing's Embryo and Blue Potion,
    /// 17.10.2026 15:34:54 and :55, both went out twice). It goes out once, with its maker; one
    /// whose maker never showed goes nowhere, and the log says so.
    #[test]
    fn a_brewed_item_waits_for_its_maker_while_the_client_shows_nameless() {
        let mut db = Prices::embedded();
        let mut lines = forge_store();
        lines[1].text = "NamelesssEmbryo".into();
        lines[2].text = "60,000 z".into();
        let crafted = crafted_rows(&lines, &parse_store(&lines, &mut db), &mut db);
        assert_eq!(crafted.iter().map(|(r, c)| (r.item.as_str(), c.maker.as_str())).collect::<Vec<_>>()[0], ("Embryo", "Nameless"));
        let mut w = watch();
        let a = look_at(&mut w, &mut db, &[(STORE, lines.clone())], None, 10.0);
        let b = look_at(&mut w, &mut db, &[(STORE, lines.clone())], None, 10.5);
        let waits: Vec<&String> = a.notes.iter().chain(&b.notes).filter(|n| n.starts_with("zurückgehalten: Hersteller vom Client noch nicht geladen")).collect();
        assert_eq!(waits, ["zurückgehalten: Hersteller vom Client noch nicht geladen (\"Nameless\"): Embryo (60.000 z)"]);
        lines[1].text = "Fresh2SellsEmbryo".into();
        let c = look_at(&mut w, &mut db, &[(STORE, lines.clone())], None, 11.0);
        let d = look_at(&mut w, &mut db, &[(STORE, lines.clone())], None, 12.0);
        let mut notes = Vec::new();
        let mut all: Vec<(String, u64, Vec<String>)> = [&a, &b, &c, &d].into_iter().flat_map(got).collect();
        for t in [13.0, 13.5, 14.0] {
            let o = look_at(&mut w, &mut db, &[], None, t);
            all.extend(got(&o));
            notes.extend(o.notes);
        }
        let embryos: Vec<_> = all.into_iter().filter(|r| r.0 == "Embryo").collect();
        assert_eq!(embryos, [("Embryo".to_string(), 60_000, strings(&["Hergestellt von Fresh2Sell"]))]);
        assert!(!notes.iter().any(|n| n.contains("Hersteller")), "{notes:?}");
        // The client never showed the maker before the store closed: nothing, and a note.
        lines[1].text = "NamelesssEmbryo".into();
        let mut w = watch();
        let mut notes = Vec::new();
        let mut all = Vec::new();
        for (t, wins) in [(10.0, vec![(STORE, lines.clone())]), (10.5, vec![(STORE, lines.clone())]), (11.0, vec![]), (11.5, vec![]), (12.0, vec![])] {
            let o = look_at(&mut w, &mut db, &wins, None, t);
            all.extend(got(&o));
            notes.extend(o.notes);
        }
        assert!(!all.iter().any(|r| r.0 == "Embryo"), "{all:?}");
        assert!(notes.contains(&"verworfen: 1 hergestellte Zeilen, kein Lesen zeigte den Hersteller (der Client zeigte \"Nameless\"): Embryo (60.000 z)".to_string()), "{notes:?}");
    }

    /// The client's stand-in for a maker not loaded yet, in every language of its message table,
    /// also cut short by a row; real makers are none.
    #[test]
    fn the_clients_stand_in_for_a_maker_is_no_maker() {
        for m in ["Nameless", "Unbekannt", "Sans nom", "Sin nombre", "İsimsiz", "Nameless...", "NAMELESS"] {
            assert!(crate::market::nameless_maker(m), "{m}");
        }
        for m in ["Fresh2Sell", "Namelessa", "Nameles", "AlixFey", "Merch_Tali", ""] {
            assert!(!crate::market::nameless_maker(m), "{m}");
        }
    }

    /// The item window of a forged piece read before its store's row, and closed before the
    /// store is read: it goes with the row once the store is read, as a plain piece's does
    /// (MesoMaker's +8 Gladius, whose window went with no row on 17.10.2026 01:31:39).
    #[test]
    fn a_forged_pieces_window_read_before_its_row() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let big = (380, 30, 420, 460);
        let a = look_at(&mut w, &mut db, &[(big, forged_window("BanditosGladius"))], None, 10.0);
        assert!(a.notes.iter().any(|n| n.ends_with("kein Shop offen, nicht zugeordnet")), "{:?}", a.notes);
        let store = (STORE, forge_store());
        let b = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 11.0);
        assert!(b.notes.iter().any(|n| n.contains("vor dem Laden gelesen und schon zu, an die Zeile Gladius (6.000.000 z)")), "{:?}", b.notes);
        let c = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 12.0);
        let mut want = strings(&["Hergestellt von Bandito", "HIT +23", "ASPD +14% (After Attack Delay Reduction)", "Physical Damage to Angel Monsters +5%"]);
        let sent: Vec<_> = got(&b).into_iter().chain(got(&c)).filter(|r| r.0 == "Gladius" && r.1 == 6_000_000).collect();
        assert_eq!(sent, [("Gladius".to_string(), 6_000_000, std::mem::take(&mut want))]);
    }

    /// Two forged pieces of one item and maker at two prices: the item window goes with the row
    /// the frame showed picked when it appeared (see `an_item_window_goes_with_the_row_picked_when_it_appeared`).
    #[test]
    fn a_forged_pieces_window_goes_with_the_row_picked_when_it_appeared() {
        let mut db = Prices::embedded();
        let store = window(&[&[("Merchant Shop - Bandito", 20.0)], &[("BanditosGladius", 20.0), ("6,000,000 z", 200.0)], &[("BanditosGladius", 20.0), ("7,000,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let row = |r: u32| Some((STORE.0 + 30, STORE.1 + 37 + 20 * r, 270));
        let mut w = watch();
        let a = look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
        assert!(a.notes.iter().any(|n| n.contains("2 Ausrüstung zurückgehalten")), "{:?}", a.notes);
        let b = look_at_pick(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, forged_window("BanditosGladius"))], row(2), "7,000,000 Z", 11.0);
        assert!(b.notes.iter().any(|n| n.contains("an die beim Öffnen markierte Zeile Gladius (7.000.000 z)")), "{:?}", b.notes);
        let c = look_at_pick(&mut w, &mut db, &[(STORE, store.clone())], row(2), "7,000,000 Z", 12.0);
        assert_eq!(got(&b).into_iter().chain(got(&c)).map(|r| (r.0, r.1)).collect::<Vec<_>>(), [("Gladius".to_string(), 7_000_000)]);
    }

    /// MesoMaker's +8 Gladius by "Selling`Man" at 14.999.999 z (17.10.2026 16:24–16:31): the row
    /// read from the pixels names the maker with his "`" (and no space: the "`" stands 4 px clear
    /// of the "M" by itself), the window's title by the OCR "+8 Sellings MansGladius". Every one of some 60 openings of the window went to no row, and
    /// the one that did waited for slots a forged piece has not. It goes to the row and out with
    /// the maker as the row's pixels show him.
    #[test]
    fn a_forged_pieces_window_whose_maker_the_ocr_misread() {
        let mut db = Prices::embedded();
        let store = window(&[&[("Merchant Shop - MesoMaker", 20.0)], &[("+9 Silver Guard", 20.0), ("9,999,999 z", 200.0)], &[("+8 Selling`MansGladius", 20.0), ("14,999,999 z", 200.0)], &[("Buying Items", 250.0)]]);
        let row = |r: u32| Some((STORE.0 + 30, STORE.1 + 37 + 20 * r, 270));
        let mut w = watch();
        let a = look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
        assert!(a.notes.contains(&"zurückgehalten: Ausrüstung ohne Itemfenster: +8 Gladius (hergestellt) (14.999.999 z)".to_string()), "{:?}", a.notes);
        let b = look_at_pick(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, forged_window("+8 Sellings MansGladius"))], row(2), "14,999,999 Z", 11.0);
        assert!(b.notes.iter().any(|n| n.contains("Zeile dieses Items (14.999.999 z)")), "{:?}", b.notes);
        let c = look_at_pick(&mut w, &mut db, &[(STORE, store.clone())], row(2), "14,999,999 Z", 12.0);
        let mut want = strings(&["Hergestellt von Selling`Man"]);
        want.extend(strings(&["HIT +23", "ASPD +14% (After Attack Delay Reduction)", "Physical Damage to Angel Monsters +5%"]));
        let sent: Vec<_> = got(&b).into_iter().chain(got(&c)).filter(|r| r.1 == 14_999_999).collect();
        assert_eq!(sent, [("+8 Gladius".to_string(), 14_999_999, want)], "{:?} {:?}", b.notes, c.notes);
        assert!(!b.notes.iter().chain(&c.notes).any(|n| n.contains("Slots")), "{:?} {:?}", b.notes, c.notes);
    }

    /// A maker's name of a row's pixels against the OCR's of a title: signs for a letter or none.
    #[test]
    fn makers_fit_across_signs_the_ocr_misreads() {
        assert_eq!(maker_fit("Selling`Man", "sellingsman"), (true, true, true));
        assert!(maker_fit("Selling`Man", "sellingman").0 && maker_fit("Bandito", "bandito").0 && maker_fit("Lisel_Hexe", "liselhexe").0);
        assert!(!maker_fit("Selling`Man", "sellinggsman").0 && !maker_fit("Bandito", "banditos").0 && !maker_fit("Selling Man", "sellingsman").0);
        // A row cut within the name: its start fits the title's whole.
        let (whole, row_first, _) = maker_fit("Selling`M...", "sellingsmansgladius");
        assert!(!whole && row_first);
        // A title cut within the name: its all fits the row's start.
        assert!(maker_fit("Selling`MansGladius", "sellingsm").2);
    }

    /// MerchiDerchi's store: a Saber of whole name by Sellroy (its row read in 178844_panel.png)
    /// and a +9 Saber whose row cuts the maker's name (read in 179369, where a tooltip covers the
    /// other). The +9 one's item window (179119) cuts its title too: it is the piece of that
    /// refine, star crumbs and maker's start whose row's icon is the Saber its description names,
    /// and goes out as "+9 Saber" made by the maker as far as the row shows it. The other window
    /// (179437, "Very Very Very StrongSellroys...") is the Sellroy one's.
    #[test]
    fn a_forged_piece_whose_name_is_cut_in_row_and_window() {
        crate::skip_without_fixtures!();
        if crate::itemicons::get_now("Saber").is_none() || crate::itemdesc::all_descriptions(std::time::Duration::from_secs(30)).is_none() {
            eprintln!("kein Client: Test übersprungen");
            return;
        }
        let mut db = Prices::embedded();
        let mut w = watch();
        let (f, mut ocr) = scene(&[("178844", 10, 10)]);
        let first = w.scan(&f, 9.0, &mut db, false, &mut ocr);
        assert!(first.notes.iter().any(|n| n.ends_with("Saber (hergestellt) (6.555.555 z)")), "{:?}", first.notes);
        let (f, mut ocr) = scene(&[("179369", 10, 10)]);
        let a = w.scan(&f, 10.0, &mut db, false, &mut ocr);
        let held = a.notes.iter().find(|n| n.ends_with("(hergestellt) (79.999.999 z)")).expect("the +9 Saber held");
        let shown = held.trim_start_matches("zurückgehalten: Ausrüstung ohne Itemfenster: ").trim_end_matches(" (hergestellt) (79.999.999 z)").to_string();
        let maker = shown.trim_start_matches("+9 Very Very Very Strong").to_string();
        assert!(maker.ends_with("...") && maker.len() > 5, "{shown}");
        let (f, mut ocr) = scene(&[("179369", 10, 10), ("179119", 600, 10)]);
        let b = w.scan(&f, 11.0, &mut db, false, &mut ocr);
        assert!(b.notes.iter().any(|n| n.starts_with("Item-Fenster: +9 Saber (hergestellt von ") && n.contains("(79.999.999 z)")), "{:?}", b.notes);
        let (f, mut ocr) = scene(&[("179369", 10, 10), ("179437", 580, 10)]);
        let c = w.scan(&f, 12.0, &mut db, false, &mut ocr);
        assert!(c.notes.iter().any(|n| n.starts_with("Item-Fenster: Saber (hergestellt von ") && n.contains("(6.555.555 z)")), "{:?}", c.notes);
        let (f, mut ocr) = scene(&[("179369", 10, 10)]);
        let d = w.scan(&f, 13.0, &mut db, false, &mut ocr);
        let sent: Vec<(String, u64, Vec<String>)> = [&first, &a, &b, &c, &d].iter().flat_map(|o| got(o)).filter(|r| r.0.contains("Saber")).collect();
        let plus9 = sent.iter().find(|r| r.1 == 79_999_999).expect("the +9 Saber out");
        assert_eq!((plus9.0.as_str(), &plus9.2[..2]), ("+9 Saber", &[format!("Hergestellt von {maker}"), "Very Very Very Strong".to_string()][..]));
        assert!(plus9.2.len() > 2, "with its options: {plus9:?}");
        let other = sent.iter().find(|r| r.1 == 6_555_555).expect("the Sellroy Saber out");
        assert_eq!((other.0.as_str(), other.2[1].as_str()), ("Saber", "Very Very Very Strong"));
        assert!(other.2[0].starts_with("Hergestellt von ") && !other.2[0].ends_with("..."), "the row's whole maker stays: {other:?}");
    }

    /// The game's tooltip of the row under the mouse names a forged piece whole where its row and
    /// its item window cut the maker's name: "+9 Very Very Very" over "StrongBonkjisSaber [4
    /// Option]" (179187) for the row "+9 Very Very Ver" over "y StrongBonkji..." (179369). The +9
    /// Saber goes out made by "Bonkji", not "Bonkji...". The tooltip over the Sellroy Saber (179369)
    /// names no cut row's piece.
    #[test]
    fn a_cut_makers_whole_name_from_the_rows_tooltip() {
        crate::skip_without_fixtures!();
        if crate::itemicons::get_now("Saber").is_none() || crate::itemdesc::all_descriptions(std::time::Duration::from_secs(30)).is_none() {
            eprintln!("kein Client: Test übersprungen");
            return;
        }
        let texts = |stem: &str| tooltip_lines(&capture(stem).0).into_iter().map(|l| l.0).collect::<Vec<_>>();
        assert_eq!(texts("179187"), ["+9 Very Very Very", "StrongBonkjisSaber [4 Option]"]);
        assert_eq!(tooltip_names(&tooltip_lines(&capture("179187").0))[0], "+9 Very Very Very StrongBonkjisSaber");
        // The cursor over its second line ("[3 Option]"): that one does not decode.
        assert_eq!(texts("179369"), ["Very Very Very StrongSellroysSaber"]);
        assert!(texts("178844").is_empty(), "no tooltip");
        // The whole way: the cut row, the tooltip over it, its item window (cut too).
        let mut db = Prices::embedded();
        let mut w = watch();
        let mut outs = Vec::new();
        for (t, shots) in [(10.0, vec![("179369", 10, 10)]), (11.0, vec![("179187", 10, 10)]), (12.0, vec![("179369", 10, 10), ("179119", 600, 10)]), (13.0, vec![("179369", 10, 10)])] {
            let (f, mut ocr) = scene(&shots);
            outs.push(w.scan(&f, t, &mut db, false, &mut ocr));
        }
        assert!(outs[1].notes.iter().any(|n| n.starts_with("Tooltip: ganzer Hersteller Bonkji für +9 Very Very Very StrongBonkji... (79.999.999 z), +9 Saber")), "{:?}", outs[1].notes);
        let sent: Vec<(String, u64, Vec<String>)> = outs.iter().flat_map(got).filter(|r| r.1 == 79_999_999).collect();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!((sent[0].0.as_str(), &sent[0].2[..2]), ("+9 Saber", &["Hergestellt von Bonkji".to_string(), "Very Very Very Strong".to_string()][..]));
        assert!(sent[0].2.len() > 2, "with its options: {sent:?}");
    }

    /// MesoMaker's +8 Gladius by Selling`Man (17.10.2026, 1017-1528284 ff.): the row first shows
    /// the client's stand-in "Nameless" for the maker it has not loaded yet, which is no maker read
    /// for sure; the OCR reads the item window's title "+8 Sellings MansGladius", its pixels
    /// "+8 Selling`MansGladius", the maker for sure. Zerato's axe (1017-1430027) shows the element
    /// after the maker's name, as the client's texts put it ("s Wind").
    #[test]
    fn a_forged_pieces_maker_from_the_pixels() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let (img, lines) = capture("1017-1528284-w0");
        let prices = price_cells(&img);
        let cell = prices.iter().find(|c| c.value == 14_999_999).expect("the Gladius' price");
        let n = pixel_name_lines(&img, cell).expect("its name from the pixels");
        assert_eq!(pixel_name(&n, &mut db, &|_: &[&str]| None).as_deref(), Some("+8 NamelesssGladius"));
        let scan = parse_store(&lines, &mut db);
        let crafted = crafted_rows(&lines, &scan, &mut db);
        let (row, c) = crafted.iter().find(|(r, _)| r.price == 14_999_999).expect("the crafted row");
        assert_eq!((c.item.as_str(), c.maker.as_str()), ("+8 Gladius", "Nameless"));
        assert!(!pixel_sure(&img, &prices, &lines, row, c, &mut db), "the client's stand-in");
        let selling = crate::market::Crafted { maker: "Selling`Man".into(), ..c.clone() };
        assert!(!pixel_sure(&img, &prices, &lines, row, &selling, &mut db), "another maker than the pixels show");
        // The item window: the OCR's maker is wrong, the pixels' right and sure.
        let (img, lines) = capture("1017-1528314-w0");
        let mut info = parse_item_info(&lines, &mut db).expect("the Gladius' window");
        assert_eq!((info.item.as_str(), info.maker.as_deref(), info.maker_sure), ("+8 Gladius", Some("Sellings Man"), false));
        assert_eq!(pixel_item_title(&img, &info.title).as_deref(), Some("+8 Selling`MansGladius"));
        with_pixel_maker(&mut info, &img, &mut db);
        assert_eq!((info.maker.as_deref(), info.maker_sure), (Some("Selling`Man"), true));
        assert_eq!(info.affixes, ["ATK +39", "ASPD +14% (After Attack Delay Reduction)", "MHP +352"]);
        // Zerato's axe: "Very Very Strong", the stand-in, "s Wind", the item cut off.
        let (img, _) = capture("1017-1430027-w0");
        let cell = price_cells(&img).into_iter().find(|c| c.value == 1_500_000).expect("the axe's price");
        let n = pixel_name_lines(&img, &cell).expect("its name from the pixels");
        assert_eq!((n.lines.join("|"), n.cut), ("Very Very StrongN|amelesss Wind".to_string(), true));
    }

    #[test]
    fn a_forged_pieces_options_go_with_no_plain_row() {
        let mut db = Prices::embedded();
        // A store with one plain Gladius (held), then the item window of a forged one: its options
        // are no options of that Gladius.
        let store = window(&[&[("Merchant Shop - Bandito", 20.0)], &[("Gladius", 20.0), ("1,950,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let reads = std::cell::RefCell::new(vec![store.clone(), real(&[(15.0, 40.0, 13.0, "Merchant Shop - Bandito")]), forged_gladius_window()]);
        let mut ocr = |_: &Rgba| Some(reads.borrow_mut().remove(0));
        let mut w = watch();
        let a = w.scan(&frame_with_window(200, 100, 320, 180), 10.0, &mut db, false, &mut ocr);
        assert!(a.rows.is_empty() && a.notes.iter().any(|n| n.starts_with("zurückgehalten: Ausrüstung ohne Itemfenster: Gladius")), "{:?}", a.notes);
        let b = w.scan(&frame_with_window(200, 100, 320, 190), 11.0, &mut db, false, &mut ocr);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        let maker = parse_item_info(&forged_gladius_window(), &mut db).and_then(|i| i.maker).unwrap();
        assert!(b.notes.iter().any(|n| n.contains(&format!("Gladius (hergestellt von {maker})")) && n.contains("keiner Zeile zugeordnet")), "{:?}", b.notes);
    }

    /// The game world (1600 x 800) with real captures (`fixtures/market/<stem>_panel.png`) at
    /// their places, and an OCR that reads each as the tracker read it (its `_panel.txt`, moved to
    /// where the panel found over it starts); any other picture (a title bar, option boxes)
    /// reads as nothing.
    fn scene(shots: &[(&str, u32, u32)]) -> (Rgba, impl FnMut(&Rgba) -> Option<Vec<TextLine>>) {
        scene_of(shots.iter().map(|&(stem, x, y)| (capture(stem), x, y)).collect())
    }

    /// [`scene`] of captures and their lines as given (the world larger where they reach further,
    /// as a client of 1920 x 1440 shows them).
    fn scene_of(shots: Vec<((Rgba, Vec<TextLine>), u32, u32)>) -> (Rgba, impl FnMut(&Rgba) -> Option<Vec<TextLine>>) {
        let w = shots.iter().map(|((img, _), x, _)| x + img.w).fold(1600, u32::max);
        let h = shots.iter().map(|((img, _), _, y)| y + img.h).fold(800, u32::max);
        let mut f = Rgba::new(w, h);
        for (i, px) in f.data.chunks_mut(4).enumerate() {
            let v = 40 + (i * 7 % 23) as u8;
            px.copy_from_slice(&[v, v + 5, v / 2, 255]);
        }
        let mut placed = Vec::new();
        for ((img, lines), x, y) in shots {
            for yy in 0..img.h.min(f.h - y) {
                for xx in 0..img.w.min(f.w - x) {
                    let (i, j) = ((((y + yy) * f.w + x + xx) * 4) as usize, ((yy * img.w + xx) * 4) as usize);
                    f.data[i..i + 4].copy_from_slice(&img.data[j..j + 4]);
                }
            }
            placed.push((Rect { x, y, w: img.w, h: img.h }, lines));
        }
        let areas: Vec<Rect> = find_panels(&f).iter().filter_map(|p| read_area(&f, p)).collect();
        let over = |a: &Rect, r: &Rect| {
            let w = (a.x + a.w).min(r.x + r.w).saturating_sub(a.x.max(r.x)) as u64;
            w * (a.y + a.h).min(r.y + r.h).saturating_sub(a.y.max(r.y)) as u64
        };
        let mut reads: Vec<((u32, u32), Vec<TextLine>)> = Vec::new();
        for (r, lines) in &placed {
            // The panel the capture is most of.
            let Some(a) = areas.iter().max_by_key(|a| over(a, r)).filter(|a| over(a, r) > 0) else { continue };
            assert!(!reads.iter().any(|(s, _)| *s == (a.w, a.h)), "two panels of {:?}", (a.w, a.h));
            let (dx, dy) = (r.x as f32 - a.x as f32, r.y as f32 - a.y as f32);
            reads.push(((a.w, a.h), lines.iter().map(|l| TextLine { x: l.x + dx, y: l.y + dy, ..l.clone() }).collect()));
        }
        (f, move |pic: &Rgba| Some(reads.iter().find(|(s, _)| *s == (pic.w, pic.h)).map(|(_, l)| l.clone()).unwrap_or_default()))
    }

    #[test]
    fn a_real_store_and_the_item_windows_of_its_pieces() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // 18955: a store of a +7 Nordfeld Soldier's Armor, a +7 Nordium Plate and an Old Blue Box;
        // 19022 and 19143: the item windows of the two pieces, opened beside it.
        let (_, store_lines) = capture("18955");
        // The OCR read the merchant a letter off ("Merchant Shop- Moafacturinq"); the title bar's
        // pixels give him exactly (`pixel_title`).
        assert_eq!(parse_store(&store_lines, &mut db).merchant.as_deref(), Some("Moafacturinq"));
        let merchant = Some("Moafacturing".to_string());
        let window_of = |stem: &str, db: &mut Prices| parse_item_info(&capture(stem).1, db).unwrap();
        let (armor, plate) = (window_of("19022", &mut db), window_of("19143", &mut db));
        let mut w = watch();
        let (f, mut ocr) = scene(&[("18955", 10, 10)]);
        let a = w.scan(&f, 10.0, &mut db, false, &mut ocr);
        assert!(a.rows.iter().all(|r| kinds(&r.item) != Some(true)), "{:?}", a.rows);
        assert!(a.rows.iter().any(|r| r.item == "Old Blue Box"), "{:?}", a.rows);
        for piece in ["+7 Nordfeld Soldier's Armor (12.999.999 z)", "+7 Nordium Plate (32.999.999 z)"] {
            assert!(a.notes.contains(&format!("zurückgehalten: Ausrüstung ohne Itemfenster: {piece}")), "{piece}: {:?}", a.notes);
        }
        let (f, mut ocr) = scene(&[("18955", 10, 10), ("19022", 660, 10)]);
        let b = w.scan(&f, 11.0, &mut db, false, &mut ocr);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        assert_eq!(armor.affixes, ["MSP +48", "FLEE +9"]);
        // The plate's window in its place: the armor goes out, the plate waits.
        let (f, mut ocr) = scene(&[("18955", 10, 10), ("19143", 660, 10)]);
        let c = w.scan(&f, 12.0, &mut db, false, &mut ocr);
        assert_eq!(got(&c), [(armor.item.clone(), 12_999_999, armor.affixes.clone())]);
        assert_eq!(c.merchant, merchant);
        // An enchantment's window (10061) opened beside the plate's window: the plate's, out
        // with it once its window is closed.
        let (f, mut ocr) = scene(&[("18955", 10, 10), ("19143", 660, 10), ("10061", 10, 480)]);
        let d = w.scan(&f, 13.0, &mut db, false, &mut ocr);
        assert!(d.rows.is_empty(), "{:?}", d.rows);
        let (f, mut ocr) = scene(&[("18955", 10, 10)]);
        let e = w.scan(&f, 14.0, &mut db, false, &mut ocr);
        // The plate's options as its boxes' pixels give them: "MHP +307" too, which the OCR's
        // read of the window missed.
        let mut want = vec!["MHP +307".to_string()];
        want.extend(plate.affixes.clone());
        want.push(ESSENCE.to_string());
        assert_eq!(got(&e), [(plate.item.clone(), 32_999_999, want)]);
    }

    #[test]
    fn a_real_enchantments_window_beside_the_picked_row() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // 19926: a vending window, its one row (a +9 Subjugation Team's Armor for 14,000,000 z,
        // the name wrapped over two lines) picked, and a Swordsman's Essence's window opened over
        // its purchase list. The row as a read of wrapped names gives it.
        let (img, mut lines) = capture("19926");
        lines.retain(|l| !(l.y > 115.0 && l.y < 140.0 && l.x < 300.0));
        lines.push(TextLine { text: "+9 Subjugation Team's Armor".into(), x: 76.0, y: 121.0, w: 170.0, h: 13.0 });
        lines.push(TextLine { text: "14,000,000 z".into(), x: 184.0, y: 121.0, w: 76.0, h: 13.0 });
        // The title of the purchase list, under the enchantment's window here, as a read of the
        // store before that window opened has it: what tells a vending window.
        lines.push(TextLine { text: "Buying Items".into(), x: 294.0, y: 242.0, w: 66.0, h: 13.0 });
        let mut w = watch();
        let (f, mut ocr) = scene_of(vec![((img.clone(), lines.clone()), 10, 10)]);
        let a = w.scan(&f, 10.0, &mut db, false, &mut ocr);
        assert!(a.rows.is_empty(), "{:?}", a.rows);
        assert!(a.notes.iter().any(|n| n.contains("markiert: +9 Subjugation Team's Armor für 14.000.000 z")), "{:?}", a.notes);
        assert!(a.notes.contains(&"Enchant-Fenster: Swordsman's Essence Lv.1, an +9 Subjugation Team's Armor (14.000.000 z), bleibt zurückgehalten bis zum Itemfenster".to_string()), "{:?}", a.notes);
        // The same again: nothing more.
        let b = w.scan(&f, 11.0, &mut db, false, &mut ocr);
        assert!(!b.notes.iter().any(|n| n.starts_with("Enchant-Fenster")), "{:?}", b.notes);
        // The armor's item window: the armor with the enchantment, once the window is closed.
        let (f, mut ocr) = scene_of(vec![((img.clone(), lines.clone()), 10, 10), ((frame_with_windows(&[(0, 0, 360, 460)], None, 90).crop(0, 0, 400, 500), item_window("+9 Subjugation Team's Armor", &["MHP +200"])), 700, 10)]);
        let c = w.scan(&f, 12.0, &mut db, false, &mut ocr);
        assert!(c.rows.is_empty() && c.notes.iter().any(|n| n.contains("an die markierte Zeile +9 Subjugation Team's Armor (14.000.000 z)")), "{:?}", c.notes);
        let (f, mut ocr) = scene_of(vec![((img, lines), 10, 10)]);
        let d = w.scan(&f, 13.0, &mut db, false, &mut ocr);
        assert_eq!(got(&d), [("+9 Subjugation Team's Armor".to_string(), 14_000_000, strings(&["MHP +200", "Swordsman's Essence Lv.1"]))]);
    }

    /// A +9 Subjugation Team's Armor the player looked at on 14.10.2026 with tracker 1.3.12, as
    /// recorded then: Kasu's store over half a minute (19926, 20047, 20228), its one row picked,
    /// a Swordsman's Essence's window over its purchase list, and never the armor's item window.
    /// The enchantment goes with the armor, which waits for its item window; the store gone
    /// without one, it goes nowhere (no options known, no offer), named with its enchantment for
    /// the market page. Its item window read, it goes out with the enchantment, and the market's
    /// search finds it by "+9 subju" and by the enchantment; without it the server refuses it, as
    /// it removed the rows entered from these captures without their windows on 15.10.
    #[test]
    fn the_delivered_subjugation_armor_without_its_item_window() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // The row as a read of wrapped names gives it, and the purchase list's title (see
        // `a_real_enchantments_window_beside_the_picked_row`).
        let kasu = |stem: &str| {
            let (img, mut lines) = capture(stem);
            lines.retain(|l| !(l.y > 115.0 && l.y < 140.0 && l.x < 300.0));
            lines.push(TextLine { text: "+9 Subjugation Team's Armor".into(), x: 76.0, y: 121.0, w: 170.0, h: 13.0 });
            lines.push(TextLine { text: "14,000,000 z".into(), x: 184.0, y: 121.0, w: 76.0, h: 13.0 });
            lines.push(TextLine { text: "Buying Items".into(), x: 294.0, y: 242.0, w: 66.0, h: 13.0 });
            (img, lines)
        };
        const SUBJU: &str = "+9 Subjugation Team's Armor";
        const SWORDSMAN: &str = "Swordsman's Essence Lv.1";
        // The three reads of the store, six seconds apart as recorded.
        let armor = |db: &mut Prices| {
            let mut w = watch();
            let mut notes = Vec::new();
            let mut merchant = None;
            for (k, stem) in ["19926", "20047", "20228"].into_iter().enumerate() {
                let (f, mut ocr) = scene_of(vec![(kasu(stem), 10, 10)]);
                let o = w.scan(&f, 10.0 + 6.0 * k as f64, db, false, &mut ocr);
                assert!(o.rows.is_empty() && o.unchecked.is_empty(), "{stem}: {:?}", o.rows);
                merchant = merchant.or(o.merchant);
                notes.extend(o.notes);
            }
            (w, notes, merchant)
        };

        // As delivered: the enchantment with the picked armor, held for its item window.
        let (mut w, notes, merchant) = armor(&mut db);
        assert!(merchant.is_some(), "the merchant from the title bar's pixels");
        assert!(notes.iter().any(|n| n.contains(&format!("markiert: {SUBJU} für 14.000.000 z"))), "{notes:?}");
        assert!(notes.contains(&format!("Enchant-Fenster: {SWORDSMAN}, an {SUBJU} (14.000.000 z), bleibt zurückgehalten bis zum Itemfenster")), "{notes:?}");
        // The store closed (the player walked on): the armor goes nowhere, and says so.
        let (blank, mut none) = scene_of(Vec::new());
        let mut gone = Outcome::default();
        for k in 0..GONE_SCANS {
            let o = w.scan(&blank, 40.0 + k as f64, &mut db, false, &mut none);
            gone.rows.extend(o.rows);
            gone.notes.extend(o.notes);
            gone.unchecked.extend(o.unchecked);
        }
        assert!(gone.rows.is_empty(), "{:?}", gone.rows);
        assert_eq!(gone.unchecked, [Unchecked { item: SUBJU.into(), price: 14_000_000, merchant: merchant.clone(), search_shop: None, enchants: strings(&[SWORDSMAN]), missing: "Item-Fenster fehlte".into() }]);
        assert!(gone.notes.contains(&format!("verworfen: 1 Ausrüstung nicht vollständig erkannt: {SUBJU} (14.000.000 z, Enchant {SWORDSMAN}, Item-Fenster fehlte)")), "{:?}", gone.notes);

        // Had its item window been read (options made up: none was delivered), the armor goes out
        // with them and the enchantment, checked, once the window is closed.
        let (mut w, _, _) = armor(&mut db);
        let (img, lines) = kasu("19926");
        let item = (frame_with_windows(&[(0, 0, 360, 460)], None, 90).crop(0, 0, 400, 500), item_window(SUBJU, &["MHP +200"]));
        let (f, mut ocr) = scene_of(vec![((img.clone(), lines.clone()), 10, 10), (item, 700, 10)]);
        assert!(w.scan(&f, 30.0, &mut db, false, &mut ocr).rows.is_empty());
        let (f, mut ocr) = scene_of(vec![((img, lines), 10, 10)]);
        let out = w.scan(&f, 31.0, &mut db, false, &mut ocr);
        assert_eq!(got(&out), [(SUBJU.to_string(), 14_000_000, strings(&["MHP +200", SWORDSMAN]))]);
        assert_eq!(out.checked, [(SUBJU.to_string(), 14_000_000)]);

        // On the server: found by the name as typed and by the enchantment; the same armor without
        // its item window (what was entered from the captures) refused.
        let dir = std::env::temp_dir().join(format!("grindwatch_subju_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut server = crate::market_server::Db::open(&dir.join("markt.sqlite")).unwrap();
        let now = 1_792_080_000;
        let obs = |checked: bool, affixes: Vec<String>| crate::market::Observation {
            item: SUBJU.into(),
            price: 14_000_000,
            amount: Some(1),
            kind: StoreKind::Vending,
            map: Some("prontera".into()),
            server: None,
            shop: None,
            merchant: merchant.clone(),
            affixes,
            cards: Vec::new(),
            source: String::new(),
            checked,
            enchants: None,
            slots: None,
            pos: None,
            seen_at: now - 60,
            reader: None,
        };
        let refused = server.insert("subju00000000000", &[obs(false, Vec::new())], now).unwrap();
        assert_eq!((refused.accepted, refused.rejected), (0, 1));
        let taken = server.insert("subju00000000000", &[obs(true, out.rows[0].affixes.clone())], now).unwrap();
        assert_eq!((taken.accepted, taken.rejected), (1, 0));
        let hits: Vec<String> = server.search("+9 subju", 20).unwrap().into_iter().map(|h| h.item).collect();
        assert_eq!(hits, [SUBJU]);
        for (words, item) in [("swordsman", "subju"), ("Swordsman's Essence", ""), ("essence", "+9 subjugation")] {
            let found = server.affix_search(words, item, 30, "", now, 60).unwrap();
            let got: Vec<(&str, u64, &[String])> = found.iter().map(|o| (o.item.as_str(), o.price, o.affixes.as_slice())).collect();
            assert_eq!(got, [(SUBJU, 14_000_000, &strings(&["MHP +200", SWORDSMAN])[..])], "{words:?} {item:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The picture with its black made grey: the option boxes' text no longer reads from the pixels
    /// ([`exact_box`]), so what the OCR gives decides, as for a box the cursor covers.
    fn no_ink(img: &Rgba) -> Rgba {
        let mut out = img.clone();
        for px in out.data.chunks_mut(4) {
            if crate::uifont::is_black([px[0], px[1], px[2], px[3]]) {
                px[..3].copy_from_slice(&[100, 100, 100]);
            }
        }
        out
    }

    /// [`read_option_boxes`] under the read's "Type" line.
    fn boxes_under_type(img: &Rgba, read: &mut Vec<TextLine>, ocr: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>) {
        if let Some(t) = item_types(read).first().map(|t| (*t).clone()) {
            read_option_boxes(img, read, &t, ocr);
        }
    }

    /// The client's item pictures and texts are there (`data.grf`, `iteminfo_enUS.lub`), else
    /// the test is skipped.
    fn client_there() -> bool {
        let there = crate::itemdesc::all_descriptions(std::time::Duration::from_secs(30)).is_some() && enchant_pictures().is_some();
        if !there {
            eprintln!("übersprungen: kein Spielclient für Itembilder und -beschreibungen");
        }
        there
    }

    /// The enchantments one slot's picture stands for, sorted.
    fn slot_names(s: Slot) -> Vec<&'static str> {
        let mut n = match s {
            Slot::Enchant(g) => enchant_pictures().unwrap()[g].names.clone(),
            _ => Vec::new(),
        };
        n.sort();
        n
    }

    /// The slots of a real item window (`<stem>_panel.png`).
    fn slots_of(stem: &str) -> SlotRead {
        let (img, lines) = capture(stem);
        let info = parse_item_info(&lines, &mut Prices::embedded()).expect(stem);
        read_slots(&img, &info.anchor, info.cards.len()).expect(stem)
    }

    /// Item windows of 15.10.2026, 22:31 to 22:45 (tracker 1.3.33, test mode): the +9 Subjugation
    /// Team's Armor of livaievent6 (2231323), whose description (set bonuses) runs past the
    /// window, its "Type" line out of sight, beside the Cotton Shirt the character wears; the
    /// Subjugation Team's Rings of Eitr and MoneyInTheBank with an enchantment's picture in the
    /// fourth slot, and that slot's tooltip under the cursor ("Crit Lv.1" in 2231184, "MHP +100"
    /// in 2245159). Tracker 1.3.33 read the armor's window as none and the tooltips not at all.
    /// Of the class essences the game hands out only the first classes' Lv.1 (the player, 16.10.2026).
    #[test]
    fn only_the_first_classes_essences_lv1_are_in_the_game() {
        for e in ["Swordsman's Essence Lv.1", "Merchant's Essence Lv.1", "Thief's Essence Lv.1", "Acolyte's Essence Lv.1", "Archer's Essence Lv.1", "Mage's Essence Lv.1", "AGI +1", "Crit Lv.1", "MHP +100"] {
            assert!(in_game(e), "{e}");
        }
        for e in ["Thief's Essence Lv.2", "Rogue's Essence Lv.1", "Assassin Essence Lv.1", "Knight's Essence Lv.1", "Alchemist Essence Lv.1", "Blacksmith's Essence II Lv.1", "Merchant's Essence Lv.2"] {
            assert!(!in_game(e), "{e}");
        }
    }

    /// The +9 Subjugation Team's Armor of livaievent6 (15.10.2026, 22:31, 2231323): its slot shows
    /// the picture of Thief's, Rogue's and Assassin Essence Lv.1 and Lv.2, of which the game hands
    /// out Thief's Essence Lv.1 alone: the armor is told completely by its window, no tooltip
    /// needed, and goes out with it. The ring's Crit picture stands for nine enchantments the game
    /// all has: by itself it names none (on a Subjugation Team's Ring it does, see
    /// `a_rings_picture_names_its_enchantment_where_only_one_of_the_rings_has_it`).
    #[test]
    fn an_essences_picture_names_the_first_class_essence() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        const ARMOR9: &str = "+9 Subjugation Team's Armor";
        let store = window(&[&[("Merchant Shop - livaievent6", 20.0)], &[(ARMOR9, 20.0), ("29,999,999 z", 200.0)], &[("Buying Items", 250.0)]]);
        let mut w = ShopWatch { equipment: Some(kinds), ..Default::default() };
        look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
        look_at(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(ARMOR9, &[]))], None, 11.0);
        let s = w.session.as_mut().unwrap();
        let id = s.pieces[0].id;
        let note = slots_to_piece(s, id, &slots_of("1015-2231323-w0"), 12.0);
        assert!(note.ends_with(", Enchants: Thief's Essence Lv.1"), "{note}");
        assert!(complete(&s.pieces[0]));
        let c = look_at(&mut w, &mut db, &[(STORE, store)], None, 13.0);
        assert_eq!(got(&c), [(ARMOR9.to_string(), 29_999_999, strings(&["Thief's Essence Lv.1"]))]);
        assert_eq!(c.checked, [(ARMOR9.to_string(), 29_999_999)]);
        let crit = slots_of("1015-2231209-w0").slots.unwrap()[3];
        let Slot::Enchant(g) = crit else { panic!("{crit:?}") };
        assert_eq!(enchant_pictures().unwrap()[g].only(), None);
    }

    /// Jaypie's client draws the pictures a step of colour off (17.10.2026): a slot's diamond in
    /// 197, 181, 189 is a diamond all the same, so his item windows' slots are found; so is one up
    /// to three steps off, as a client with the game's UI scaling on gives it back from the
    /// stretch, and on a box's white a step or two off. Four steps off is something else.
    #[test]
    fn a_slot_diamond_a_step_of_colour_off_is_a_diamond() {
        let slot = |colour: [u8; 3]| {
            let mut img = Rgba::new(120, 30);
            img.data.fill(255);
            for y in 9..13 {
                for x in 10..14 {
                    let i = ((y * img.w + x) * 4) as usize;
                    img.data[i..i + 3].copy_from_slice(&colour);
                }
            }
            bar_slots(&img, 0, 0, None)[0]
        };
        assert_eq!(slot(SLOT_DIAMOND), Slot::Empty);
        assert_eq!(slot([197, 181, 189]), Slot::Empty);
        assert_eq!(slot([195, 183, 186]), Slot::Empty);
        assert_eq!(slot([194, 181, 189]), Slot::Other);
        // On a white a step or two below pure (a stretched picture undone).
        let mut img = Rgba::new(120, 30);
        img.data.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[253, 254, 253, 255]));
        for y in 9..13 {
            for x in 10..14 {
                let i = ((y * img.w + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&SLOT_DIAMOND);
            }
        }
        assert_eq!(bar_slots(&img, 0, 0, None)[0], Slot::Empty);
    }

    #[test]
    fn slots_and_their_tooltips_in_real_item_windows() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        // The armor: named by its title and the start of its text, no options, three diamonds
        // and the picture of six essences in its slots.
        let (img, lines) = capture("1015-2231323-w0");
        let info = parse_item_info(&lines, &mut db).expect("the armor's item window");
        assert_eq!((info.item.as_str(), info.cards.len(), info.affixes.len()), ("+9 Subjugation Team's Armor", 0, 0));
        let read = read_slots(&img, &info.anchor, 0).expect("its slots");
        let slots = read.slots.expect("all four told");
        assert_eq!(slots[..3], [Slot::Empty; 3]);
        assert_eq!(slot_names(slots[3]), ["Assassin Essence Lv.1", "Assassin Essence Lv.2", "Rogue's Essence Lv.1", "Rogue's Essence Lv.2", "Thief's Essence Lv.1", "Thief's Essence Lv.2"]);
        assert_eq!(read.tooltip, None);
        // Without its text the title names no window; another item's text under it neither.
        let bare: Vec<TextLine> = lines.iter().filter(|l| l.x != 441.0).cloned().collect();
        assert_eq!(parse_item_info(&bare, &mut db), None);
        let other: Vec<TextLine> = lines.iter().map(|l| if l.x == 441.0 { TextLine { text: "Clothing made of pure cotton".into(), ..l.clone() } } else { l.clone() }).collect();
        assert_eq!(parse_item_info(&other, &mut db), None);
        // A headgear whose fourth slot the cursor covers, its tooltip "SP +25" (Poring Village
        // Leek, 16.10.2026 0836193; tracker 1.3.42 took its slots for not read and dropped it).
        let (img, lines) = capture("1016-0836193-w0");
        let info = parse_item_info(&lines, &mut db).expect("the leek's item window");
        assert_eq!(info.item, "Poring Village Leek");
        let read = read_slots(&img, &info.anchor, 0).expect("its slots");
        assert_eq!(read.tooltip.map(|t| t.0), Some("SP +25"));
        let s = read.slots.expect("told by the tooltip");
        assert_eq!(s[..3], [Slot::Empty; 3]);
        assert!(slot_names(s[3]).contains(&"SP +25"), "{:?}", slot_names(s[3]));
        // The rings: a picture several enchantments share, and the tooltip that names it.
        for (stem, picture, tooltip) in [
            ("1015-2231209-w0", Some("Crit Lv.1"), None),
            ("1015-2231184-w0", None, Some("Crit Lv.1")),
            ("1015-2245106-w0", Some("MHP +100"), None),
            ("1015-2245159-w0", None, Some("MHP +100")),
            ("1015-2244571-w0", Some("AGI +1"), None),
        ] {
            let (img, lines) = capture(stem);
            let info = parse_item_info(&lines, &mut db).expect(stem);
            assert_eq!(info.item, "Subjugation Team's Ring", "{stem}");
            let read = read_slots(&img, &info.anchor, 0).expect(stem);
            match picture {
                Some(e) => {
                    let s = read.slots.expect(stem);
                    assert_eq!(s[..3], [Slot::Empty; 3], "{stem}");
                    assert!(slot_names(s[3]).contains(&e) && slot_names(s[3]).len() > 1, "{stem}: {:?}", slot_names(s[3]));
                }
                // The cursor on the picture, its tooltip naming what is in the slot: the slot holds
                // that enchantment's picture.
                None => {
                    let s = read.slots.expect(stem);
                    assert_eq!(s[..3], [Slot::Empty; 3], "{stem}");
                    assert!(slot_names(s[3]).contains(&tooltip.unwrap()), "{stem}: {:?}", slot_names(s[3]));
                }
            }
            assert_eq!(read.tooltip.map(|t| t.0), tooltip, "{stem}");
        }
    }

    /// A piece goes out only told completely: its item window read, its slots read, every
    /// enchanted slot named. A ring of MoneyInTheBank of 15.10.2026 (22:45): the red crystal in
    /// its fourth slot is MHP +100's and MHP +200's, both a ring's, so the window alone leaves it
    /// held; the tooltip over the slot names it ("MHP +100"), read before the slots or after; then
    /// it goes out with it once the window is closed, checked. Without the tooltip the store's end
    /// drops it and says why.
    #[test]
    fn a_piece_goes_out_once_every_enchanted_slot_is_named() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        const RING: &str = "Subjugation Team's Ring";
        let (clean, hovered) = (slots_of("1015-2245106-w0"), slots_of("1015-2245159-w0"));
        let store = window(&[&[("Merchant Shop - MoneyInTheBank", 20.0)], &[(RING, 20.0), ("900,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        for tooltip_first in [false, true] {
            let mut w = ShopWatch { equipment: Some(kinds), ..Default::default() };
            let a = look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
            assert!(a.rows.is_empty() && a.notes.iter().any(|n| n.contains("1 Ausrüstung zurückgehalten")), "{:?}", a.notes);
            // The drawn item window has no slots: matched, but nothing goes.
            let b = look_at(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(RING, &[]))], None, 11.0);
            assert!(b.notes.iter().any(|n| n.contains("an die einzige Zeile dieses Items (900.000 z), Slots nicht gefunden")), "{:?}", b.notes);
            let s = w.session.as_mut().unwrap();
            let id = s.pieces[0].id;
            let (first, second) = if tooltip_first { (&hovered, &clean) } else { (&clean, &hovered) };
            let one = slots_to_piece(s, id, first, 12.0);
            if tooltip_first {
                // The tooltip over the slot the cursor covers tells the slot and names it.
                assert!(one.ends_with(", Slot 4: MHP +100, Enchants: MHP +100"), "{one}");
                assert!(complete(&s.pieces[0]));
            } else {
                assert!(one.contains("fehlt:"), "{one}");
                assert!(!complete(&s.pieces[0]));
            }
            let two = slots_to_piece(s, id, second, 13.0);
            assert!(two.ends_with(", Enchants: MHP +100"), "{two}");
            assert!(complete(&s.pieces[0]));
            // The window closed: out with the enchantment, checked.
            let c = look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 14.0);
            assert_eq!(got(&c), [(RING.to_string(), 900_000, strings(&["MHP +100"]))]);
            assert_eq!(c.checked, [(RING.to_string(), 900_000)]);
            // The slots as the window shows them: three empty, the enchantment in the fourth.
            assert_eq!(c.rows[0].enchants, Some(strings(&["MHP +100"])));
            assert_eq!(c.rows[0].slots, Some(strings(&["-", "-", "-", "MHP +100"])));
        }
        // Only the window and the slots: the store's end drops it, named with what is missing.
        let mut w = ShopWatch { equipment: Some(kinds), ..Default::default() };
        look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
        look_at(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, item_window(RING, &[]))], None, 11.0);
        let s = w.session.as_mut().unwrap();
        let id = s.pieces[0].id;
        let note = slots_to_piece(s, id, &clean, 12.0);
        assert!(note.ends_with(", fehlt: Enchant nicht gelesen (mit der Maus über den Slot fahren)"), "{note}");
        let mut gone = Outcome::default();
        for k in 0..=GONE_SCANS {
            let o = look_at(&mut w, &mut db, &[], None, 20.0 + k as f64);
            gone.rows.extend(o.rows);
            gone.unchecked.extend(o.unchecked);
        }
        assert!(gone.rows.is_empty(), "{:?}", gone.rows);
        assert_eq!(gone.unchecked.iter().map(|u| (u.item.as_str(), u.missing.as_str())).collect::<Vec<_>>(), [(RING, "Enchant nicht gelesen")]);
    }

    /// A Subjugation Team's Ring's picture names its enchantment where no other enchantment of
    /// the ring has it: the white cat's eye of Eitr's ring (15.10.2026 22:31, 2231209) is Crit
    /// Lv.1, though eight other enchantments of the client have that picture; the ring goes out
    /// with it, no tooltip needed. The red ball of MoneyInTheBank's (2244571) is any of the six
    /// stats +1: that ring waits for its tooltip. On other items the picture names as before.
    #[test]
    fn a_rings_picture_names_its_enchantment_where_only_one_of_the_rings_has_it() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        const RING: &str = "Subjugation Team's Ring";
        let pictures = enchant_pictures().unwrap();
        let named = |e: &str, item: &str| pictures.iter().find(|p| p.names.contains(&e)).and_then(|p| p.only_on(item));
        for e in ["Crit Lv.1", "FLEE +3", "MDEF +2", "DEF +15"] {
            assert_eq!(named(e, RING), Some(e), "{e}");
            assert_eq!(named(e, "+9 Subjugation Team's Ring"), Some(e), "{e}");
            assert_eq!(named(e, "Taming Ring"), None, "{e}: several enchantments of the client have its picture");
        }
        for e in ["STR +1", "AGI +1", "VIT +1", "INT +1", "DEX +1", "LUK +1", "INT +2", "MHP +100", "MHP +200"] {
            assert_eq!(named(e, RING), None, "{e}: another of the ring's has its picture");
        }
        assert_eq!(named("Thief's Essence Lv.1", "+9 Subjugation Team's Armor"), Some("Thief's Essence Lv.1"));
        assert_eq!(named("Thief's Essence Lv.1", RING), None, "no enchantment of the ring");
        let mut db = Prices::embedded();
        let store = window(&[&[("Merchant Shop - Eitr", 20.0)], &[(RING, 20.0), ("900,000 z", 200.0)], &[(RING, 20.0), ("1,000,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let mut w = ShopWatch { equipment: Some(kinds), ..Default::default() };
        look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
        let s = w.session.as_mut().unwrap();
        let (crit, stat) = (s.pieces[0].id, s.pieces[1].id);
        for p in s.pieces.iter_mut() {
            p.window = Some((Vec::new(), Vec::new()));
        }
        let note = slots_to_piece(s, crit, &slots_of("1015-2231209-w0"), 11.0);
        assert!(note.ends_with(", Enchants: Crit Lv.1"), "{note}");
        let note = slots_to_piece(s, stat, &slots_of("1015-2244571-w0"), 11.0);
        assert!(note.ends_with(", fehlt: Enchant nicht gelesen (mit der Maus über den Slot fahren)"), "{note}");
        // The windows closed: the Crit ring goes out with its enchantment, checked.
        let out = look_at(&mut w, &mut db, &[(STORE, store)], None, 12.0);
        assert_eq!(got(&out), [(RING.to_string(), 900_000, strings(&["Crit Lv.1"]))], "{:#?}", out.notes);
        assert_eq!(out.rows[0].enchants, Some(strings(&["Crit Lv.1"])));
        assert_eq!(out.rows[0].slots, Some(strings(&["-", "-", "-", "Crit Lv.1"])));
        assert_eq!(out.checked, [(RING.to_string(), 900_000)]);
        // The store's end drops the other, named with what is missing.
        let mut gone = Outcome::default();
        for k in 0..=GONE_SCANS {
            let o = look_at(&mut w, &mut db, &[], None, 13.0 + k as f64);
            gone.rows.extend(o.rows);
            gone.unchecked.extend(o.unchecked);
        }
        assert!(gone.rows.is_empty(), "{:?}", gone.rows);
        assert_eq!(gone.unchecked.iter().map(|u| (u.item.as_str(), u.price, u.missing.as_str())).collect::<Vec<_>>(), [(RING, 1_000_000, "Enchant nicht gelesen")]);
    }

    /// A costume takes a costume enchant stone of the Costume Enchant Master in its 4th slot (the
    /// market sells them, "Variable Casting Stone (Garment)" for 36.5 to 50 million on
    /// 17.10.2026). To tracker 1.3.156 the stones were no enchantments: such a slot counted as
    /// something unknown, and a costume with a stone never went out. 55 stones share
    /// one picture, so the slot's tooltip names the stone, as for any enchantment. Mafioso's
    /// costume window of 17.10.2026 15:54:59 (four empty slots) with the stone's picture painted
    /// into the 4th slot, and its tooltip over it.
    #[test]
    fn a_costume_enchant_stone_in_the_fourth_slot_is_its_enchantment() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        const COSTUME: &str = "[Costume] Giant Scythe of Baphomet";
        const STONE: &str = "Variable Casting Stone (Garment)";
        let mut db = Prices::embedded();
        let (mut img, lines) = capture("1017-1554594-w0");
        let info = parse_item_info(&lines, &mut db).expect("the costume's window");
        assert_eq!(read_slots(&img, &info.anchor, 0).and_then(|r| r.slots), Some([Slot::Empty; SLOTS]));
        let (xl, yt, _) = slot_bar(&img, &info.anchor).expect("its slots");
        let set = |img: &mut Rgba, x: i32, y: i32, c: [u8; 3]| {
            let i = ((y as u32 * img.w + x as u32) * 4) as usize;
            img.data[i..i + 3].copy_from_slice(&c);
        };
        // The stone's picture instead of the 4th diamond, in the client's 16-bit colour.
        let icon = crate::itemicons::get_now(STONE).expect("the stone's picture");
        let (px, py) = (xl + 1 + SLOT_STEP * 3, yt - 1);
        for y in py..py + 24 {
            for x in px..px + 24 {
                if same_colour(&img.px(x as u32, y as u32), &SLOT_DIAMOND) {
                    set(&mut img, x, y, [255, 255, 255]);
                }
            }
        }
        for y in 0..icon.h as i32 {
            for x in 0..icon.w as i32 {
                let p = &icon.rgba[((y as u32 * icon.w + x as u32) * 4) as usize..][..4];
                if p[3] != 0 {
                    set(&mut img, px + x, py + y, [crate::itemicons::drawn(p[0]), crate::itemicons::drawn(p[1]), crate::itemicons::drawn(p[2])]);
                }
            }
        }
        let plain = read_slots(&img, &info.anchor, 0).expect("its slots");
        let s = plain.slots.expect("all four told");
        assert_eq!(s[..3], [Slot::Empty; 3]);
        assert!(slot_names(s[3]).contains(&STONE) && slot_names(s[3]).contains(&"AGI Stone (Upper)"), "{:?}", slot_names(s[3]));
        // Its tooltip: black with a shadow on grey, over the slots.
        let mut hovered = img.clone();
        let (x0, y0) = (px - 4, yt - 21);
        let x1 = x0 + crate::uifont::width(STONE).unwrap() + 8;
        for y in y0..=yt - 3 {
            for x in x0..=x1 {
                set(&mut hovered, x, y, [119, 119, 119]);
            }
        }
        for d in [1, 0] {
            crate::uifont::paint(&mut hovered, x0 + 4 + d, y0 + 2 + d, STONE, [0, 0, 0, 255]);
        }
        let hovered = read_slots(&hovered, &info.anchor, 0).expect("its slots");
        assert_eq!(hovered.tooltip.map(|t| t.0), Some(STONE));
        // The store's costume: held for its window, then for the stone's name, then out with it.
        let store = window(&[&[("Merchant Shop - Sell.all.and.Nothing", 20.0)], &[(COSTUME, 20.0), ("9,999,999 z", 200.0)], &[("Buying Items", 250.0)]]);
        let mut win = item_window(COSTUME, &[]);
        win[0].w = 130.0;
        let mut w = ShopWatch { equipment: Some(kinds), ..Default::default() };
        let a = look_at(&mut w, &mut db, &[(STORE, store.clone())], None, 10.0);
        assert!(a.rows.is_empty() && a.notes.iter().any(|n| n.contains("1 Ausrüstung zurückgehalten")), "{:?}", a.notes);
        look_at(&mut w, &mut db, &[(STORE, store.clone()), (ITEM, win)], None, 11.0);
        let s = w.session.as_mut().unwrap();
        let id = s.pieces[0].id;
        let one = slots_to_piece(s, id, &plain, 12.0);
        assert!(one.ends_with(", fehlt: Enchant nicht gelesen (mit der Maus über den Slot fahren)"), "{one}");
        let two = slots_to_piece(s, id, &hovered, 13.0);
        assert!(two.ends_with(&format!(", Slot 4: {STONE}, Enchants: {STONE}")), "{two}");
        let c = look_at(&mut w, &mut db, &[(STORE, store)], None, 14.0);
        assert_eq!(got(&c), [(COSTUME.to_string(), 9_999_999, strings(&[STONE]))]);
        assert_eq!(c.rows[0].slots, Some(strings(&["-", "-", "-", STONE])));
        assert_eq!(c.checked, [(COSTUME.to_string(), 9_999_999)]);
    }

    /// Two rings with their slots read, one with the picture of AGI +1 (2244571), one with that of
    /// MHP +100 (2245106), and an enchantment's window that may be either's (both item windows
    /// open, 2244557: tracker 1.3.33 noted "2 mögliche Stücke" and let the ring go without it):
    /// the picture tells it. A window whose picture no slot shows goes to none.
    #[test]
    fn an_enchantments_window_goes_to_the_piece_whose_slot_shows_its_picture() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        const RING: &str = "Subjugation Team's Ring";
        let store = window(&[&[("Merchant Shop - MoneyInTheBank", 20.0)], &[(RING, 20.0), ("2,500,000 z", 200.0)], &[(RING, 20.0), ("1,500,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let mut w = ShopWatch { equipment: Some(kinds), ..Default::default() };
        look_at(&mut w, &mut db, &[(STORE, store)], None, 10.0);
        let s = w.session.as_mut().unwrap();
        let (agi, mhp) = (s.pieces[0].id, s.pieces[1].id);
        for p in s.pieces.iter_mut() {
            p.window = Some((Vec::new(), Vec::new()));
        }
        slots_to_piece(s, agi, &slots_of("1015-2244571-w0"), 11.0);
        slots_to_piece(s, mhp, &slots_of("1015-2245106-w0"), 11.0);
        let mut out = Outcome::default();
        assert!(w.settle_enchant("AGI +1", vec![Cand::Piece(agi), Cand::Piece(mhp)], 0.0, 12.0, &mut out));
        assert_eq!(out.notes, ["Enchant-Fenster: AGI +1, an Subjugation Team's Ring (2.500.000 z), geht mit dem Stück raus, wenn sein Itemfenster zu ist"]);
        let mut out = Outcome::default();
        assert!(w.settle_enchant("Thief's Essence Lv.1", vec![Cand::Piece(agi), Cand::Piece(mhp)], 0.0, 12.0, &mut out));
        assert_eq!(out.notes, ["Enchant-Fenster: Thief's Essence Lv.1, nicht zugeordnet: kein Slot der möglichen Stücke zeigt sein Bild"]);
        let s = w.session.as_ref().unwrap();
        assert!(complete(&s.pieces[0]) && !complete(&s.pieces[1]));
        assert_eq!(piece_row(&s.pieces[0]).affixes, ["AGI +1"]);
        assert_eq!(piece_row(&s.pieces[0]).enchants, Some(vec!["AGI +1".to_string()]), "the slot's, no option");
    }

    /// MoneyInTheBank's store of 17.10.2026 14:35 with three Subjugation Team's Rings (2.200.000,
    /// 1.000.000, 1.000.000 z) as Mafioso's client showed it, the store at 0, 88, the item window
    /// at 874, 120: the window of the second ring, a red crystal in its fourth slot (1435393),
    /// then a click on the first ring, and the client puts that one's window in the same place
    /// without closing the other, a red ball in its fourth slot (1435410), then the cursor on
    /// that and its tooltip "AGI +1" (1435446). Tracker 1.3.149 took the new window for the old
    /// one drawn anew (the same title, no options), gave it the row picked when that one
    /// appeared, refused its slots ("Slots anders als zuvor") and its tooltip ("passt zu keinem
    /// Slot"): no ring went out.
    #[test]
    fn another_rings_window_in_the_place_of_one_goes_with_its_own_row() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        const RING: &str = "Subjugation Team's Ring";
        let (store, lines) = capture("1017-1435390-w0");
        // The store as the frame showed it beside each item window: the row clicked picked.
        let beside = |stem: &str| {
            let img = crate::imageops::load_png_rgba(&crate::testdata::path().join("market").join(format!("{stem}_laden.png"))).unwrap();
            ((img, lines.clone()), 0, 88)
        };
        let mut w = ShopWatch { equipment: Some(kinds), ..Default::default() };
        let mut look = |w: &mut ShopWatch, shots: Vec<((Rgba, Vec<TextLine>), u32, u32)>, at: f64| {
            let (f, mut ocr) = scene_of(shots);
            let mut got = Outcome::default();
            for k in 0..4 {
                let o = w.scan(&f, at + 0.25 * k as f64, &mut db, false, &mut ocr);
                got.rows.extend(o.rows);
                got.notes.extend(o.notes);
            }
            got
        };
        let a = look(&mut w, vec![((store.clone(), lines.clone()), 0, 88)], 10.0);
        assert!(a.notes.iter().any(|n| n.contains("Händler MoneyInTheBank") && n.contains("8 Ausrüstung zurückgehalten")), "{:#?}", a.notes);
        let item = |n: &[String]| n.iter().filter(|n| n.starts_with("Item-Fenster: Subjugation Team's Ring")).cloned().collect::<Vec<_>>();
        let b = look(&mut w, vec![beside("1017-1435393-w0"), (capture("1017-1435393-w0"), 874, 120)], 11.0);
        assert!(item(&b.notes).first().is_some_and(|n| n.contains("Zeile Subjugation Team's Ring (1.000.000 z)")), "{:#?}", b.notes);
        let c = look(&mut w, vec![beside("1017-1435410-w0"), (capture("1017-1435410-w0"), 874, 120)], 12.0);
        let c = item(&c.notes);
        assert!(c.first().is_some_and(|n| n.contains("Zeile Subjugation Team's Ring (2.200.000 z)")), "{c:#?}");
        assert!(c.iter().all(|n| n.contains("(2.200.000 z)") && !n.contains("Slots anders")), "{c:#?}");
        let d = look(&mut w, vec![beside("1017-1435446-w0"), (capture("1017-1435446-w0"), 874, 120)], 13.0);
        assert!(item(&d.notes).iter().any(|n| n.contains("(2.200.000 z), Slot 4: AGI +1, Enchants: AGI +1")), "{:#?}", d.notes);
        // The window closed: the ring at 2.200.000 z goes out with its enchantment. The one at
        // 1.000.000 z waits for its slot's tooltip (its picture is several enchantments').
        let e = look(&mut w, vec![((store, lines), 0, 88)], 14.0);
        assert_eq!(got(&e), [(RING.to_string(), 2_200_000, strings(&["AGI +1"]))], "{:#?}", e.notes);
    }

    /// Mafioso's Shop Search of Subjugation Team's Rings (17.10.2026 22:47–22:48, the search and
    /// the ring's item window one panel), scan by scan as the client showed it: a ring's window
    /// opened from the row the mouse rests on goes with it, also where the window closed before
    /// looked alike in every pixel; one that showed while the mouse went to another row goes with
    /// none; the slot's tooltip names its enchantment.
    #[test]
    fn the_rings_of_the_search_go_with_the_row_clicked() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        let mut w = ShopWatch::default();
        let mut at = 100.0;
        let mut look = |w: &mut ShopWatch, stem: &str, x: u32, y: u32, scans: usize| {
            let (f, mut ocr) = scene(&[(stem, x, y)]);
            let mut got = Outcome::default();
            for _ in 0..scans {
                let o = w.scan(&f, at, &mut db, false, &mut ocr);
                got.search.extend(o.search);
                got.notes.extend(o.notes);
                at += 0.3;
            }
            got
        };
        let rings = |o: &[Outcome]| -> Vec<(String, u64, Vec<String>)> { o.iter().flat_map(|o| &o.search).filter(|o| o.row.item == "Subjugation Team's Ring").map(|o| (o.shop.clone(), o.row.price, o.row.affixes.clone())).collect() };
        let notes = |o: &[Outcome]| o.iter().flat_map(|o| o.notes.clone()).collect::<Vec<_>>();
        // 22:47:45: the window of a ring closed, the mouse on Memorial Carrot's; then on Memorial
        // Gear's, clicked: its ring's window (no enchantment), which goes out.
        let mut a = vec![look(&mut w, "1017-2247457-w0", 474, 189, 2)];
        a.push(look(&mut w, "1017-2247460-w0", 474, 189, 1));
        a.push(look(&mut w, "1017-2247462-w0", 474, 189, 1));
        a.push(look(&mut w, "1017-2247465-w0", 474, 168, 2));
        assert_eq!(rings(&a), [("Memorial Gear".to_string(), 590_000, Vec::new())], "{:#?}", notes(&a));
        // 22:48:28: the window of the third ring of "15 flee boots a..." (INT +1) open, closed by a
        // click on its row, opened again while the mouse went down over HighEquip's ring to the
        // slots: HighEquip's ring on light blue, the slot's tooltip "INT +1". Not HighEquip's.
        let mut b = vec![look(&mut w, "1017-2248281-w0", 282, 152, 2)];
        b.push(look(&mut w, "1017-2248284-w0", 282, 152, 3));
        b.push(look(&mut w, "1017-2248287-w0", 282, 152, 2));
        b.push(look(&mut w, "1017-2248292-w0", 282, 152, 2));
        assert!(!rings(&b).iter().any(|r| r.0 == "HighEquip"), "{:#?}", notes(&b));
        assert!(notes(&b).iter().any(|n| n.contains("zu HighEquip für 1.000.000 z ging: Zeile nicht sicher")), "{:#?}", notes(&b));
        // 22:48:32: opened again with the mouse resting on that row, the tooltip over its slot.
        let mut c = vec![look(&mut w, "1017-2248322-w0", 282, 40, 2)];
        c.push(look(&mut w, "1017-2248325-w0", 282, 40, 1));
        c.push(look(&mut w, "1017-2248329-w0", 234, 40, 2));
        c.push(look(&mut w, "1017-2248342-w0", 234, 40, 2));
        assert_eq!(rings(&c), [("15 flee boots a...".to_string(), 950_000, strings(&["INT +1"]))], "{:#?}", notes(&c));
        // 22:48:36: the mouse back on HighEquip's second ring, clicked twice: its window in the
        // place of the open one, not closed between two scans, a red crystal (MHP +100) in the
        // fourth slot where the red ball was. That ring's, with the slot's tooltip.
        let mut d = vec![look(&mut w, "1017-2248359-w0", 234, 40, 2)];
        d.push(look(&mut w, "1017-2248364-w0", 234, 40, 2));
        d.push(look(&mut w, "1017-2248380-w0", 234, 40, 2));
        assert_eq!(rings(&d), [("HighEquip".to_string(), 1_000_000, strings(&["MHP +100"]))], "{:#?}", notes(&d));
    }

    /// Mafioso's Shop Search of 18.10.2026 10:51 (the game's UI scaling at 117 %, its pictures
    /// read back from the stretch): the item window of the ring clicked lies over the search, and
    /// the row on light blue shows in its store's column only (23 % of HighEquip's row); the
    /// cursor and the row's tooltip take more ("very nice price"). The slots show the open card
    /// slot, two empty ones and Crit Lv.1's picture, a stray pixel or two off; the tooltip over
    /// the fourth names STR +1.
    #[test]
    fn the_search_under_an_item_window_at_ui_scaling() {
        crate::skip_without_fixtures!();
        let head = (96.0, 105.0);
        let (covered, lines) = capture("1018-1051302-w0");
        assert_eq!(search_picked(&covered, head), Some(9));
        let (tipped, tip_lines) = capture("1018-1051165-w0");
        assert_eq!(search_picked(&tipped, head), Some(3));
        // The mouse over the list: the row's tooltip over its columns. Over the inventory (its
        // tooltip reaching into the search's icons): none.
        assert!(search_tip(&tipped, head));
        let (inventory, _) = capture("1018-0048478-w0");
        assert!(!search_tip(&inventory, (321.0, 101.0)));
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        let slots = |img: &Rgba, lines: &[TextLine], db: &mut Prices| {
            let i = parse_item_info_pictured(lines, img, db).expect("the item window");
            read_slots(img, &i.anchor, i.cards.len()).expect("its slots")
        };
        let crit = slots(&tipped, &tip_lines, &mut db);
        let pictures = enchant_pictures().unwrap();
        match crit.slots {
            Some([Slot::Empty, Slot::Empty, Slot::Empty, Slot::Enchant(k)]) => assert!(pictures[k].names.contains(&"Crit Lv.1"), "{:?}", pictures[k].names),
            other => panic!("{other:?}"),
        }
        let str1 = slots(&covered, &lines, &mut db);
        assert_eq!(str1.tooltip.map(|t| t.0), Some("STR +1"));
        assert!(matches!(str1.slots, Some([Slot::Empty, Slot::Empty, Slot::Empty, Slot::Enchant(_)])), "{:?}", str1.slots);
    }

    /// The same search scan by scan: "15 flee boots/ ..." clicked (its ring's window over the
    /// search, 10:51:17), the mouse down over the rows to the slots, HighEquip on light blue and
    /// the tooltip "INT +1" over the fourth slot (10:51:19): the ring goes out as the row's it was
    /// opened from. And 18.10.2026 00:48:48: Mafioso's own ring right-clicked in his inventory
    /// while "Pix Shop" stayed on light blue (the mouse had crossed it last): its window (AGI +1)
    /// goes with no row of the search.
    #[test]
    fn a_ring_of_the_search_goes_with_the_row_it_was_opened_from() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        let mut w = ShopWatch::default();
        let mut at = 100.0;
        let mut look = |w: &mut ShopWatch, shots: &[(&str, u32, u32)], scans: usize| {
            let (f, mut ocr) = scene(shots);
            let mut got = Outcome::default();
            for _ in 0..scans {
                let o = w.scan(&f, at, &mut db, false, &mut ocr);
                got.search.extend(o.search);
                got.notes.extend(o.notes);
                at += 0.3;
            }
            got
        };
        let rings = |o: &[Outcome]| -> Vec<(String, u64, Vec<String>)> { o.iter().flat_map(|o| &o.search).filter(|o| o.row.item == "Subjugation Team's Ring").map(|o| (o.shop.clone(), o.row.price, o.row.affixes.clone())).collect() };
        let notes = |o: &[Outcome]| o.iter().flat_map(|o| o.notes.clone()).collect::<Vec<_>>();
        let mut a = vec![look(&mut w, &[("1018-1051158-w0", 170, 104)], 2)];
        a.push(look(&mut w, &[("1018-1051174-w0", 170, 104)], 2));
        a.push(look(&mut w, &[("1018-1051194-w0", 170, 104)], 2));
        assert_eq!(rings(&a), [("15 flee boots/ ...".to_string(), 850_000, strings(&["INT +1"]))], "{:#?}", notes(&a));
        let mut w = ShopWatch::default();
        // The page read before (00:47:06), then as it showed when the window came.
        let search = ("1018-0048478-w0", 394, 536);
        let mut b = vec![look(&mut w, &[("1018-0047065-w0", 394, 536)], 2)];
        b.push(look(&mut w, &[search], 2));
        b.push(look(&mut w, &[search, ("1018-0048481-w0", 1002, 200)], 2));
        b.push(look(&mut w, &[search, ("1018-0048501-w0", 1002, 200)], 2));
        assert!(rings(&b).is_empty(), "{:#?}", notes(&b));
        assert!(notes(&b).iter().any(|n| n.contains("kam auf, als die Maus nicht über der Liste war")), "{:#?}", notes(&b));
    }

    /// Mafioso's rings in the search at UI scaling 117 % (18.10.2026 14:24 to 14:28): DEF +15 (10
    /// of its 315 pixels off), MDEF +2 (15) and MATK +1% (9) read from their slots' pictures alone,
    /// with no tooltip; and the slots with the cursor on the last one, over the box's bottom
    /// border, and the tooltip "DEF +15" over it.
    #[test]
    fn enchantments_at_ui_scaling_read_from_their_pictures() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        let pictures = enchant_pictures().unwrap();
        let read = |stem: &str, db: &mut Prices| {
            let (img, lines) = capture(stem);
            let i = parse_item_info_pictured(&lines, &img, db).expect("the item window");
            read_slots(&img, &i.anchor, i.cards.len()).expect("its slots")
        };
        for (stem, name) in [("1018-1424306-w0", "DEF +15"), ("1018-1424376-w0", "MDEF +2"), ("1018-1428213-w0", "MATK +1%")] {
            let r = read(stem, &mut db);
            assert_eq!(r.tooltip, None, "{stem}");
            match r.slots {
                Some([Slot::Empty, Slot::Empty, Slot::Empty, Slot::Enchant(k)]) => assert!(pictures[k].names.contains(&name), "{stem}: {:?}", pictures[k].names),
                other => panic!("{stem}: {other:?}"),
            }
        }
        let covered = read("1018-1424343-w0", &mut db);
        assert_eq!(covered.tooltip.map(|t| t.0), Some("DEF +15"));
        assert!(matches!(covered.slots, Some([Slot::Empty, Slot::Empty, Slot::Empty, Slot::Enchant(_)])), "{:?}", covered.slots);
    }

    /// Mafioso's clicks to and fro on "Stuff" (450.000 z, DEF +15) and "Cheap Rings an..." (699.999
    /// z, MDEF +2) in the search at UI scaling 117 % (18.10.2026 14:24:30 to 14:24:40): each click
    /// put the other ring's window in the place of the open one while the mouse was on the two
    /// rows' border; the cursor and the game's tooltip of a row over the window's description
    /// left the OCR no line of it (14:24:35), and the window was there all the while; the
    /// tooltips "DEF +15" and "MDEF +2" over the last slot told the enchantments. Both rings go
    /// out as their rows', and no other ring.
    #[test]
    fn rings_clicked_to_and_fro_in_the_search_go_with_their_rows() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        let mut w = ShopWatch::default();
        let mut at = 100.0;
        let mut got = Vec::new();
        let stems = [
            "1018-1424290-w0",
            "1018-1424295-w0",
            "1018-1424301-w0",
            "1018-1424306-w0",
            "1018-1424309-w0",
            "1018-1424313-w0",
            "1018-1424320-w0",
            "1018-1424330-w0",
            "1018-1424336-w0",
            "1018-1424340-w0",
            "1018-1424343-w0",
            "1018-1424348-w0",
            "1018-1424351-w0",
            "1018-1424355-w0",
            "1018-1424369-w0",
            "1018-1424376-w0",
            "1018-1424383-w0",
            "1018-1424403-w0",
        ];
        for stem in stems {
            let (f, mut ocr) = scene(&[(stem, 42, 104)]);
            for _ in 0..2 {
                got.push(w.scan(&f, at, &mut db, false, &mut ocr));
                at += 0.2;
            }
        }
        let rings: Vec<(String, u64, Vec<String>)> = got.iter().flat_map(|o| &o.search).filter(|o| o.row.item == "Subjugation Team's Ring").map(|o| (o.shop.clone(), o.row.price, o.row.affixes.clone())).collect();
        let notes: Vec<String> = got.iter().flat_map(|o| o.notes.clone()).collect();
        assert_eq!(rings, [("Stuff".to_string(), 450_000, strings(&["DEF +15"])), ("Cheap Rings an...".to_string(), 699_999, strings(&["MDEF +2"]))], "{notes:#?}");
    }

    /// The cursor and the game's tooltip of "Cheap Rings an..." over the description of the ring's
    /// window of "Stuff" (450.000 z) left the OCR no line of it (18.10.2026 14:24:35): the window
    /// is still the one opened from Stuff's row, its slots' box where it stood, and the tooltip
    /// "DEF +15" over its last slot then sends the ring as Stuff's, wherever the mouse went
    /// between.
    #[test]
    fn an_item_window_whose_description_the_ocr_lost_is_still_open() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        let mut w = ShopWatch::default();
        let mut at = 100.0;
        let mut got = Vec::new();
        for stem in ["1018-1424290-w0", "1018-1424295-w0", "1018-1424301-w0", "1018-1424306-w0", "1018-1424309-w0", "1018-1424351-w0", "1018-1424343-w0"] {
            let (f, mut ocr) = scene(&[(stem, 42, 104)]);
            for _ in 0..2 {
                got.push(w.scan(&f, at, &mut db, false, &mut ocr));
                at += 0.2;
            }
        }
        let rings: Vec<(String, u64, Vec<String>)> = got.iter().flat_map(|o| &o.search).filter(|o| o.row.item == "Subjugation Team's Ring").map(|o| (o.shop.clone(), o.row.price, o.row.affixes.clone())).collect();
        let notes: Vec<String> = got.iter().flat_map(|o| o.notes.clone()).collect();
        assert_eq!(rings, [("Stuff".to_string(), 450_000, strings(&["DEF +15"]))], "{notes:#?}");
    }

    /// I-Farm-Everything opened the store of "Sub Rings & Nor..." from the Shop Search (23.10.2026
    /// 00:07:37), its window right under the Basic Info window, whose "Zeny: 38,183,314" the same
    /// read gave as "Leny: 63,314": a price for the OCR, over the store's title. The title alone
    /// is read above the first price the pixels found all the same (no read had it, and the
    /// store's Subjugation Team's Shoulder Belt waited for a merchant and went nowhere).
    #[test]
    fn a_figure_read_over_a_store_hides_not_its_title() {
        crate::skip_without_fixtures!();
        let (img, lines) = capture("1023-0007379-w0");
        assert!(lines.iter().any(|l| l.y < 10.0 && l.text.ends_with("63,314")), "{lines:?}");
        let mut db = Prices::embedded();
        let r = read_window(&img, &mut db, &mut |_| Some(lines.clone())).unwrap();
        let t = r.title.expect("the title");
        assert!(t.pixels && t.alone && t.lines.len() == 1 && t.lines[0].text == "Merchant Shop - ", "{t:?}");
    }

    /// A store window beside another one, in one panel with it: in a game window of 1024 x 768
    /// the store opens right of the equipment and status windows (Bentamod, 12.11.2026). Its
    /// title stands far into the crop then; read from the pixels all the same, not by the OCR,
    /// which made "T-CIO" and "T 00" of T-00 and "CeciMerch" of LeciMerch.
    #[test]
    fn a_store_title_right_of_another_window_is_read_from_the_pixels() {
        crate::skip_without_fixtures!();
        let full = crate::imageops::load_png_rgba(&crate::testdata::path().join("markt_vollbild_klassisch.png")).unwrap();
        // babyoo's store in the classic look, its title bar at the crop's left.
        let store = full.crop(0, 110, 280, 120);
        let alone = pixel_title(&store, 30).expect("the title at the crop's left");
        assert_eq!(alone.text, "Merchant Shop - babyoo");
        // The inventory window left of it.
        let left = full.crop(664, 848, 278, 120);
        let mut both = Rgba::new(left.w + store.w, 120);
        for (img, x0) in [(&left, 0), (&store, left.w)] {
            for y in 0..img.h {
                for x in 0..img.w {
                    let (i, j) = (((y * both.w + x0 + x) * 4) as usize, ((y * img.w + x) * 4) as usize);
                    both.data[i..i + 4].copy_from_slice(&img.data[j..j + 4]);
                }
            }
        }
        let t = pixel_title(&both, 30).expect("the title right of the other window");
        assert_eq!((t.text.as_str(), t.x), ("Merchant Shop - babyoo", alone.x + left.w as f32));
        assert!(pixel_title_alone(&both, 30).is_none());
    }

    /// A store the Shop Search opened from afar shows the client's title alone, "Merchant Shop"
    /// (Mafioso's "Stuff", 18.10.2026 00:48:14): told from a title whose name is drawn after it,
    /// read or not.
    #[test]
    fn the_title_alone_of_a_store_the_search_opened() {
        crate::skip_without_fixtures!();
        let (alone, _) = capture("1018-0048142-w0");
        let bottom = 54;
        assert!(pixel_title(&alone, bottom).is_none());
        let t = pixel_title_alone(&alone, bottom).expect("the title alone");
        assert_eq!((t.text.as_str(), crate::market::merchant_in_title(&t.text)), ("Merchant Shop - ", None));
        // MoneyInTheBank's store: his name after the title.
        let (named, _) = capture("1017-1435390-w0");
        let h = named.h as i32;
        assert!(pixel_title(&named, h).is_some_and(|t| t.text == "Merchant Shop - MoneyInTheBank"), "{:?}", pixel_title(&named, h));
        assert!(pixel_title_alone(&named, h).is_none());
        // The same title with a name drawn after it: not alone.
        let mut img = alone.clone();
        let line = pixel_title_alone(&alone, bottom).unwrap();
        crate::uifont::paint(&mut img, (line.x + line.w) as i32 + 4, line.y as i32 - 2, " - Bob", [0, 0, 0, 255]);
        assert!(pixel_title_alone(&img, bottom).is_none());
    }

    /// Mafioso bought Subjugation Team's Rings from "Stuff", the store the Shop Search opened from
    /// afar (18.10.2026 00:48:53): its title names no merchant, and its rings waited for one no read
    /// could show; when it closed they went nowhere, the ring at 500.000 z with MHP +100 too. The
    /// store is the search's whose rows it lists (the mouse had gone on to "good price"'s row); its
    /// pieces go out as the search's offers of "Stuff".
    #[test]
    fn rings_of_a_store_the_search_opened_go_out_as_its_offers() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        let mut w = ShopWatch::default();
        let mut at = 100.0;
        let search = ("1018-0048533-w0", 394, 536);
        let mut look = |w: &mut ShopWatch, shots: &[(&str, u32, u32)], scans: usize| {
            let (f, mut ocr) = scene(shots);
            let mut got = Outcome::default();
            for _ in 0..scans {
                let o = w.scan(&f, at, &mut db, false, &mut ocr);
                got.search.extend(o.search);
                got.rows.extend(o.rows);
                got.notes.extend(o.notes);
                at += 0.3;
            }
            got
        };
        // The search, its rows read (00:47:06); then as it was when the store came: the mouse on
        // "good price", no row of it read but by the reads before.
        let mut all = vec![look(&mut w, &[("1018-0047065-w0", 394, 536)], 2)];
        all.push(look(&mut w, &[search], 2));
        // The store appears, its rows read.
        all.push(look(&mut w, &[search, ("1018-0048537-w0", 0, 88)], 3));
        assert!(all[2].notes.iter().any(|n| n.contains("Laden aus der Shop-Suche geöffnet (Titel ohne Händler): „Stuff“")), "{:#?}", all[2].notes);
        // Its ring at 500.000 z picked, the item window opened from it, the slot's tooltip "MHP +100".
        all.push(look(&mut w, &[search, ("1018-0048595-w0", 0, 88)], 2));
        all.push(look(&mut w, &[search, ("1018-0048595-w0", 0, 88), ("1018-0049002-w0", 986, 56)], 2));
        all.push(look(&mut w, &[search, ("1018-0048595-w0", 0, 88), ("1018-0049018-w0", 986, 56)], 2));
        // The item window closed.
        all.push(look(&mut w, &[search, ("1018-0049030-w0", 0, 88)], 3));
        let notes: Vec<String> = all.iter().flat_map(|o| o.notes.clone()).collect();
        let rings: Vec<(String, u64, Vec<String>)> = all.iter().flat_map(|o| &o.search).filter(|o| o.row.item == "Subjugation Team's Ring").map(|o| (o.shop.clone(), o.row.price, o.row.affixes.clone())).collect();
        assert_eq!(rings, [("Stuff".to_string(), 500_000, strings(&["MHP +100"]))], "{notes:#?}");
        assert!(all.iter().all(|o| o.rows.is_empty()), "no store rows without a merchant: {notes:#?}");
    }

    /// Mafioso opened "Steel, Opal, ST..." from the Shop Search (4.11.2026 20:33:17). The search
    /// listed three forged Stunners of that store, at 2,000,000 and 3,000,000 z, whose names its
    /// column cut ("Very Very Very StrongSellr..."): no row of it was read, the store's titles and
    /// the prices from the pixels all the same (20:33:16), in reads before also with the mouse on
    /// the third row, its cursor over that row's title and the game's tooltip over the second's,
    /// the window drawn see-through, no price read (20:33:06). The store's window, "Merchant Shop"
    /// alone, lists the Stunners among Cursed Ruby, Opal, three Elemental Converters, two Exchange
    /// Stones, a Large Stone and a Hunter Fly Card: its rows go out as the search's offers of that
    /// store, also when the read just before showed the covered rows. Up to 1.3.284 they waited
    /// for a merchant no read could show and went nowhere, in four visits on 3. and 4.11.2026.
    #[test]
    fn a_store_the_search_opened_from_rows_it_cannot_name_goes_as_its_offers() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let (img, lines) = capture("1104-2033166-w0");
        let scan = parse_search_pictured(&img, &lines, &mut db).expect("the search");
        assert!(scan.rows.is_empty() && scan.skipped == 3, "{scan:?}");
        let shop = scan.partial.first().and_then(|p| p.1.clone()).expect("a title");
        assert!(shop.starts_with("Steel, Opal, ST"), "{shop}");
        let titled = Some(shop.clone());
        assert_eq!(scan.partial, [(0, titled.clone(), Some(2_000_000)), (1, titled.clone(), Some(2_000_000)), (2, titled.clone(), Some(3_000_000))]);
        let (img, lines) = capture("1104-2033065-w0");
        let covered = parse_search_pictured(&img, &lines, &mut db).expect("the search");
        assert_eq!(covered.partial, [(0, titled.clone(), None), (1, None, None), (2, None, None)]);
        let mut w = ShopWatch { equipment: Some(|_| Some(false)), slots_off: true, ..Default::default() };
        let mut at = 100.0;
        let mut look = |w: &mut ShopWatch, shots: &[(&str, u32, u32)], scans: usize| {
            let (f, mut ocr) = scene(shots);
            let mut got = Outcome::default();
            for _ in 0..scans {
                let o = w.scan(&f, at, &mut db, false, &mut ocr);
                got.search.extend(o.search);
                got.rows.extend(o.rows);
                got.notes.extend(o.notes);
                at += 0.3;
            }
            got
        };
        // The search alone (20:33:16), then as it was with the cursor and the tooltip over two
        // titles (20:33:06), then the store beside it (20:33:17), each where it stood.
        let mut all = vec![look(&mut w, &[("1104-2033166-w0", 202, 168)], 2)];
        all.push(look(&mut w, &[("1104-2033065-w0", 202, 168)], 2));
        all.push(look(&mut w, &[("1104-2033173-w0", 0, 40)], 3));
        let notes: Vec<String> = all.iter().flat_map(|o| o.notes.clone()).collect();
        assert!(notes.iter().any(|n| n.contains(&format!("Laden aus der Shop-Suche geöffnet (Titel ohne Händler): „{shop}“"))), "{notes:#?}");
        let offers: Vec<(String, String, u64)> = all.iter().flat_map(|o| &o.search).map(|o| (o.shop.clone(), o.row.item.clone(), o.row.price)).collect();
        for (item, price) in [("Cursed Ruby", 50_000), ("Opal", 35_000), ("Elemental Converter (Wind)", 16_000), ("VIT Exchange Stone (Lower)", 4_500_000), ("Large Stone (Upper)", 8_000_000), ("Hunter Fly Card", 2_000_000)] {
            assert!(offers.contains(&(shop.clone(), item.to_string(), price)), "{item}: {offers:?} {notes:#?}");
        }
        assert!(all.iter().all(|o| o.rows.is_empty()), "no store rows without a merchant: {notes:#?}");
    }

    /// -Sandra-'s skill bar lay over the start of a store's title bar (8.11.2026 18:34:20): of
    /// "Merchant Shop - 100Merchant" the window showed "Shop - 100Merchant". The whole title was
    /// not found, no merchant read, and the Tower Keeper Card for 160,000,000 z, a Heroic Emblem
    /// and a Key of the Underground went nowhere. The title's tail and the name after it, read
    /// from the pixels, name the merchant; the purchase list beside the window tells the kind
    /// ("Shop - " also ends "Buying Shop - "). The same text on a shop sign (black on white) is
    /// no title.
    #[test]
    fn a_title_whose_first_word_is_covered_names_its_merchant() {
        use crate::market::covered_title;
        assert_eq!(covered_title("…Shop - 100Merchant"), Some((None, "100Merchant".to_string())));
        assert_eq!(covered_title("…Laden - Hödr"), Some((Some(true), "Hödr".to_string())));
        assert_eq!(covered_title("…Store - Ragnar"), Some((Some(false), "Ragnar".to_string())));
        assert_eq!(covered_title("Shop - 100Merchant"), None);
        assert_eq!(covered_title("…Shop - "), None);
        // Drawn on the title bar's blue and on a sign's white.
        let mut bar = Rgba::new(300, 40);
        for (y, px) in bar.data.chunks_mut(4 * 300).enumerate() {
            let c: [u8; 4] = if (5..21).contains(&y) { [156, 181, 231, 255] } else { [40, 45, 20, 255] };
            px.chunks_mut(4).for_each(|p| p.copy_from_slice(&c));
        }
        let mut sign = bar.clone();
        for y in 5..21 {
            for x in 0..300 {
                sign.data[((y * 300 + x) * 4) as usize..][..3].copy_from_slice(&[255, 255, 255]);
            }
        }
        for img in [&mut bar, &mut sign] {
            crate::uifont::paint(img, 40, 6, "Cheap Shop - PMme", [0, 0, 0, 255]).unwrap();
        }
        assert_eq!(pixel_title_covered(&bar, 30).map(|t| t.text).as_deref(), Some("…Shop - PMme"));
        assert!(pixel_title_covered(&sign, 30).is_none());
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let (img, lines) = capture("1108-1834207-w0");
        let r = read_window(&img, &mut db, &mut |_| Some(lines.clone())).unwrap();
        let t = r.title.expect("the title");
        assert!(t.pixels && !t.alone && t.lines.len() == 1 && t.lines[0].text == "…Shop - 100Merchant", "{t:?}");
        let s = parse_store(&r.lines, &mut db);
        assert_eq!((s.kind, s.merchant.as_deref(), s.own, s.npc), (Some(StoreKind::Vending), Some("100Merchant"), false, false), "{:?}", r.lines);
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        for row in [("Tower Keeper Card", 160_000_000), ("Heroic Emblem", 999_000), ("Key of the Underground", 72_000)] {
            assert!(rows.contains(&row), "{row:?}: {rows:?}");
        }
        // A title found whole is read as before.
        let (named, _) = capture("1017-1435390-w0");
        let h = named.h as i32;
        assert!(pixel_title(&named, h).is_some_and(|t| t.text == "Merchant Shop - MoneyInTheBank"));
    }

    /// A merchant named in Han ideographs, "恨无涯" (Mafioso at his store, 8.11.2026 22:23:31): his
    /// Stainer, Creamy and Smokie Card and his Wind of Verdure waited for a merchant no read could
    /// show and went nowhere. The client draws the name from Windows' linking of Tahoma, the glyphs
    /// of `uifont::HAN`: the name reads from the pixels as any other.
    #[test]
    fn a_merchant_named_in_han_ideographs() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let (img, lines) = capture("1108-2223320-w0");
        let r = read_window(&img, &mut db, &mut |_| Some(lines.clone())).unwrap();
        let t = r.title.expect("the title");
        assert!(t.pixels && t.lines.len() == 1 && t.lines[0].text == "Merchant Shop - 恨无涯", "{t:?}");
        let s = parse_store(&r.lines, &mut db);
        assert_eq!((s.kind, s.merchant.as_deref()), (Some(StoreKind::Vending), Some("恨无涯")), "{:?}", r.lines);
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
        assert_eq!(rows, [("Stainer Card", 55_555), ("Creamy Card", 440_000), ("Smokie Card", 150_000), ("Wind of Verdure", 3_000)]);
    }

    /// Item windows the player opens while he sets up his own store go nowhere: they are mostly of
    /// pieces in his inventory. I-Sell-to-Vendor's "Available Items for Vending" (6.11.2026
    /// 20:38:57 and 20:38:59) with a Hunter’s Cape listed: the window of one Hunter’s Cape, then
    /// of another with other options, each went at once as the store's one Hunter’s Cape for
    /// 1,500,000 z, without a merchant (the server refused them) and before the game had opened
    /// the store.
    #[test]
    fn item_windows_of_the_own_store_being_set_up_go_nowhere() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let mut w = watch();
        let mut notes = Vec::new();
        let mut at = 10.0;
        for stem in ["1106-2038572-w0", "1106-2038594-w0"] {
            let (f, mut ocr) = scene(&[(stem, 0, 232)]);
            for _ in 0..3 {
                let o = w.scan(&f, at, &mut db, false, &mut ocr);
                assert!(o.rows.is_empty() && o.checked.is_empty(), "{:?} {:?}", o.rows, o.notes);
                notes.extend(o.notes);
                at += 0.5;
            }
        }
        assert!(notes.iter().any(|n| n.starts_with("Item-Fenster: Hunter’s Cape") && n.ends_with("im eigenen Laden, geht nicht raus (eigene Ausrüstung)")), "{notes:#?}");
    }

    /// The Shop Search of 4809 (ALDI NORD's "Subjugation Team's Ring [1]" for 2,999,999 z picked)
    /// with a ring's item window beside it, read as the tracker reads them: a Subjugation Team's
    /// Ring of 15.10.2026 with the picture of MHP +100 in its fourth slot (2245106), or with the
    /// cursor on that slot and its tooltip (2245159).
    const SEARCH: &str = "4809";
    const SEARCH_RING: &str = "Subjugation Team's Ring";
    const CLEAN_RING: &str = "1015-2245106-w0";
    const HOVERED_RING: &str = "1015-2245159-w0";

    /// Scans of the search with `shots` beside it from `at` on, one a second; the offers of the
    /// search (shop, item, price, affixes) and the notes and pieces left unchecked.
    /// The search and the ring's window are captures put together (`tips_off`: no tooltip of a
    /// row tells where the mouse was).
    fn search_scans(w: &mut ShopWatch, db: &mut Prices, shots: &[(&str, u32, u32)], at: f64, scans: usize) -> (Vec<(String, String, u64, Vec<String>)>, Outcome) {
        let mut all: Vec<(&str, u32, u32)> = vec![(SEARCH, 10, 10)];
        all.extend_from_slice(shots);
        let (f, mut ocr) = scene(&all);
        let mut got = Outcome::default();
        for k in 0..scans {
            let o = w.scan(&f, at + k as f64, db, false, &mut ocr);
            got.search.extend(o.search);
            got.notes.extend(o.notes);
            got.unchecked.extend(o.unchecked);
        }
        (got.search.iter().map(|o| (o.shop.clone(), o.row.item.clone(), o.row.price, o.row.affixes.clone())).collect(), got)
    }

    /// The same for a scene of its own (the search closed: `shots` without it).
    fn scans_without_search(w: &mut ShopWatch, db: &mut Prices, shots: Vec<((Rgba, Vec<TextLine>), u32, u32)>, at: f64, scans: usize) -> Outcome {
        let (f, mut ocr) = scene_of(shots);
        let mut got = Outcome::default();
        for k in 0..scans {
            let o = w.scan(&f, at + k as f64, db, false, &mut ocr);
            got.search.extend(o.search);
            got.notes.extend(o.notes);
            got.unchecked.extend(o.unchecked);
        }
        got
    }

    /// A piece of the Shop Search goes out only told completely, as a store's: the ring's item
    /// window with the picture its slot shows (one of nine enchantments) leaves it held; the
    /// tooltip over the slot names it; then it goes out once, with the enchantment. The read with
    /// the tooltip alone tells it too: the cursor covers the slot's picture, the tooltip names
    /// what is in it (since 1.3.43). Tracker 1.3.38 sent it with the item window alone, without
    /// the enchantment, and the server keeps what an offer came with first in its hour.
    #[test]
    fn a_search_piece_goes_out_once_its_enchanted_slot_is_named() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        for tooltip_first in [false, true] {
            let (first, second) = if tooltip_first { (HOVERED_RING, CLEAN_RING) } else { (CLEAN_RING, HOVERED_RING) };
            let mut w = ShopWatch { tips_off: true, ..Default::default() };
            let ring = [("ALDI NORD".to_string(), SEARCH_RING.to_string(), 2_999_999, strings(&["MHP +100"]))];
            let (offers, a) = search_scans(&mut w, &mut db, &[(first, 620, 10)], 10.0, 4);
            if tooltip_first {
                assert_eq!(offers, ring, "{:#?}", a.notes);
            } else {
                assert!(offers.is_empty(), "{offers:?}\n{:#?}", a.notes);
                assert!(
                    a.notes.iter().any(|n| n.starts_with("Item-Fenster an die markierte Zeile der Shop-Suche: ALDI NORD | Subjugation Team's Ring für 2.999.999 z") && n.ends_with("fehlt: Enchant nicht gelesen (mit der Maus über den Slot fahren)")),
                    "{:#?}",
                    a.notes
                );
            }
            let (offers, b) = search_scans(&mut w, &mut db, &[(second, 620, 10)], 20.0, 4);
            if tooltip_first {
                assert!(offers.is_empty(), "once: {offers:?}");
            } else {
                assert_eq!(offers, ring, "{:#?}", b.notes);
            }
            assert!(b.unchecked.is_empty());
        }
    }

    /// An enchantment's window opened after the item window names the slot that shows its
    /// picture; one whose picture no slot shows is not the piece's (AGI +1 has another picture
    /// than MHP +100, see 2244571), and the piece stays held.
    #[test]
    fn a_search_pieces_slot_named_by_the_window_of_its_enchantment() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        // Each window drawn with a speck of its own: another window, read anew.
        let ench = |name: &str, speck: u8| ((frame_with_windows(&[(0, 0, 300, 120)], None, speck).crop(0, 0, 320, 140), enchant_window(name)), 1100, 500);
        let mut w = ShopWatch { tips_off: true, ..Default::default() };
        let (offers, _) = search_scans(&mut w, &mut db, &[(CLEAN_RING, 620, 10)], 10.0, 4);
        assert!(offers.is_empty(), "{offers:?}");
        let shots = |name: &str, speck: u8| vec![(capture(SEARCH), 10, 10), (capture(CLEAN_RING), 620, 10), ench(name, speck)];
        let a = scans_without_search(&mut w, &mut db, shots("AGI +1", 90), 20.0, 3);
        assert!(a.search.is_empty(), "{:?}", a.search);
        assert!(a.notes.contains(&"Enchant-Fenster: AGI +1, nicht zugeordnet: kein Slot von Subjugation Team's Ring der Shop-Suche zeigt sein Bild".to_string()), "{:#?}", a.notes);
        let b = scans_without_search(&mut w, &mut db, shots("MHP +100", 120), 30.0, 3);
        let offers: Vec<(&str, u64, &[String])> = b.search.iter().map(|o| (o.shop.as_str(), o.row.price, o.row.affixes.as_slice())).collect();
        assert_eq!(offers, [("ALDI NORD", 2_999_999, &strings(&["MHP +100"])[..])], "{:#?}", b.notes);
    }

    /// A piece of the Shop Search not told completely goes nowhere when the search closes, named
    /// with what it lacked for the market page (its store's title, no merchant); with the slots
    /// not read (`slots_off`, as without the client's pictures) the item window alone tells it.
    #[test]
    fn a_search_piece_not_told_completely_is_named_when_the_search_closes() {
        crate::skip_without_fixtures!();
        if !client_there() {
            return;
        }
        let mut db = Prices::embedded();
        let mut w = ShopWatch { tips_off: true, ..Default::default() };
        let (offers, _) = search_scans(&mut w, &mut db, &[(CLEAN_RING, 620, 10)], 10.0, 4);
        assert!(offers.is_empty(), "{offers:?}");
        let gone = scans_without_search(&mut w, &mut db, Vec::new(), 20.0, GONE_SCANS as usize);
        assert!(gone.search.is_empty(), "{:?}", gone.search);
        assert_eq!(
            gone.unchecked,
            [Unchecked { item: SEARCH_RING.into(), price: 2_999_999, merchant: None, search_shop: Some("ALDI NORD".into()), enchants: Vec::new(), missing: "Enchant nicht gelesen".into() }]
        );
        assert!(gone.notes.contains(&"verworfen: 1 Ausrüstung der Shop-Suche nicht vollständig erkannt: ALDI NORD | Subjugation Team's Ring (2.999.999 z, Enchant nicht gelesen)".to_string()), "{:#?}", gone.notes);
        // Named once: nothing more while it stays closed.
        let later = scans_without_search(&mut w, &mut db, Vec::new(), 30.0, 3);
        assert!(later.unchecked.is_empty() && later.search.is_empty());
        // The slots not read: out with the item window alone, as before.
        let mut w = ShopWatch { slots_off: true, tips_off: true, ..Default::default() };
        let (offers, _) = search_scans(&mut w, &mut db, &[(CLEAN_RING, 620, 10)], 10.0, 4);
        assert_eq!(offers, [("ALDI NORD".to_string(), SEARCH_RING.to_string(), 2_999_999, Vec::new())]);
    }

    /// A store's pieces that were told completely go out when another store opens in its place,
    /// checked: tracker 1.3.33 sent them without saying so, and the server refused them as gear
    /// unseen (the Subjugation Team's Ring of Eitr, 15.10.2026 22:31).
    #[test]
    fn a_piece_goes_out_checked_when_another_store_takes_its_place() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let store = (STORE, gear_store());
        look_at(&mut w, &mut db, std::slice::from_ref(&store), ARMOR_PICKED, 10.0);
        let b = look_at(&mut w, &mut db, &[store.clone(), (ITEM, item_window(ARMOR, &["MSP +48"]))], ARMOR_PICKED, 11.0);
        assert!(b.rows.is_empty() && b.notes.iter().any(|n| n.contains("geht raus, wenn das Itemfenster zu ist")), "{:?}", b.notes);
        let other = window(&[&[("Merchant Shop - Annex", 20.0)], &[("Elunium", 20.0), ("75,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let c = look_at(&mut w, &mut db, &[(STORE, other)], None, 12.0);
        assert_eq!(got(&c), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))]);
        assert_eq!(c.checked, [(ARMOR.to_string(), 1_150_000)]);
    }

    #[test]
    fn a_real_forged_piece_and_its_item_window() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        // 2582: a store with a forged Gladius ("<maker>sGladius") for 6,000,000 z; 2643: its item
        // window. The maker comes from the capture (a player's name stays out of the code).
        let info = parse_item_info(&capture("2643").1, &mut db).unwrap();
        let maker = info.maker.clone().expect("a forged piece");
        let mut w = watch();
        let (f, mut ocr) = scene(&[("2582", 10, 10)]);
        let a = w.scan(&f, 10.0, &mut db, false, &mut ocr);
        assert!(a.notes.contains(&"zurückgehalten: Ausrüstung ohne Itemfenster: Gladius (hergestellt) (6.000.000 z)".to_string()), "{:?}", a.notes);
        let (f, mut ocr) = scene(&[("2582", 10, 10), ("2643", 620, 10)]);
        let b = w.scan(&f, 11.0, &mut db, false, &mut ocr);
        assert!(b.rows.is_empty(), "{:?}", b.rows);
        let (f, mut ocr) = scene(&[("2582", 10, 10)]);
        let c = w.scan(&f, 12.0, &mut db, false, &mut ocr);
        let mut want = vec![format!("Hergestellt von {maker}")];
        want.extend(info.affixes.clone());
        assert_eq!(got(&c), [("Gladius".to_string(), 6_000_000, want)]);
    }

    /// A store of two pieces of the same item and refine at two prices (the first row picked by
    /// [`ARMOR_PICKED`], the second by [`BOOTS_PICKED`]).
    fn two_armors() -> Vec<TextLine> {
        window(&[&[("Merchant Shop - Bandito", 20.0)], &[(ARMOR, 20.0), ("1,150,000 z", 200.0)], &[(ARMOR, 20.0), ("950,000 z", 200.0)], &[("Buying Items", 250.0)]])
    }

    #[test]
    fn an_item_window_keeps_its_piece_when_the_pick_moves_on() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let store = (STORE, two_armors());
        let a_window = (ITEM, item_window(ARMOR, &["MSP +48"]));
        let a_options = strings(&["MSP +48"]);
        let mut sent: Vec<(String, u64, Vec<String>)> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut keep = |o: Outcome, notes: &mut Vec<String>| {
            sent.extend(got(&o));
            notes.extend(o.notes);
        };
        // The first armor picked and its window read: that piece.
        keep(look_at(&mut w, &mut db, std::slice::from_ref(&store), ARMOR_PICKED, 10.0), &mut notes);
        keep(look_at(&mut w, &mut db, &[store.clone(), a_window.clone()], ARMOR_PICKED, 11.0), &mut notes);
        assert!(notes.iter().any(|n| n.ends_with("an die markierte Zeile +7 Nordfeld Soldier's Armor (1.150.000 z), geht raus, wenn das Itemfenster zu ist")), "{notes:?}");
        // The second one picked while that window stays open, and the world moves: the window is
        // read again and still shows the first piece, not the newly picked one.
        keep(look_at(&mut w, &mut db, &[store.clone(), a_window.clone()], BOOTS_PICKED, 12.0), &mut notes);
        let o = look_at_moved(&mut w, &mut db, &[store.clone(), a_window.clone()], BOOTS_PICKED, 200, 13.0);
        assert!(o.notes.iter().any(|n| n.ends_with("dasselbe Fenster wie zuvor, bei +7 Nordfeld Soldier's Armor (1.150.000 z)")), "{:?}", o.notes);
        keep(o, &mut notes);
        // An enchantment's window: the open window's piece or the picked one, no guess.
        for k in 0..3 {
            keep(look_at_moved(&mut w, &mut db, &[store.clone(), a_window.clone(), (ENCHANT, enchant_window(ESSENCE))], BOOTS_PICKED, 200, 14.0 + k as f64), &mut notes);
        }
        keep(look_at_moved(&mut w, &mut db, &[store.clone(), a_window.clone(), (ENCHANT, enchant_window(ESSENCE))], BOOTS_PICKED, 200, 14.0 + ENCHANT_WAIT_SECS + 1.0), &mut notes);
        assert!(notes.contains(&"Enchant-Fenster: Merchant's Essence Lv.1, nicht zugeordnet: die Fenster dazu wurden nicht wieder gelesen".to_string()), "{notes:?}");
        // The window closed: the first armor with its options; then the second one's window.
        keep(look_at_moved(&mut w, &mut db, std::slice::from_ref(&store), BOOTS_PICKED, 200, 40.0), &mut notes);
        keep(look_at_moved(&mut w, &mut db, &[store.clone(), (ITEM2, item_window(ARMOR, &["FLEE +9"]))], BOOTS_PICKED, 200, 41.0), &mut notes);
        keep(look_at_moved(&mut w, &mut db, std::slice::from_ref(&store), BOOTS_PICKED, 200, 42.0), &mut notes);
        assert_eq!(sent, [(ARMOR.to_string(), 1_150_000, a_options), (ARMOR.to_string(), 950_000, strings(&["FLEE +9"]))], "{notes:?}");
    }

    #[test]
    fn a_window_of_another_item_keeps_its_row_when_the_pick_moves_on() {
        let mut db = Prices::embedded();
        let mut w = watch();
        // Two rows of an item that is no piece of equipment: they go out at once, and again with
        // the options of an item window of theirs.
        let store = (STORE, window(&[&[("Merchant Shop - Bandito", 20.0)], &[("Old Blue Box", 20.0), ("19,999 z", 200.0)], &[("Old Blue Box", 20.0), ("25,000 z", 200.0)], &[("Buying Items", 250.0)]]));
        let boxes = (ITEM, item_window("Old Blue Box", &["MSP +48"]));
        let a = look_at(&mut w, &mut db, std::slice::from_ref(&store), ARMOR_PICKED, 10.0);
        assert_eq!(got(&a), [("Old Blue Box".to_string(), 19_999, Vec::new()), ("Old Blue Box".to_string(), 25_000, Vec::new())]);
        let b = look_at(&mut w, &mut db, &[store.clone(), boxes.clone()], ARMOR_PICKED, 11.0);
        assert_eq!(got(&b), [("Old Blue Box".to_string(), 19_999, strings(&["MSP +48"]))]);
        // The other row picked, the window left open and read again: still the first row's.
        assert!(look_at(&mut w, &mut db, &[store.clone(), boxes.clone()], BOOTS_PICKED, 12.0).rows.is_empty());
        let c = look_at_moved(&mut w, &mut db, &[store.clone(), boxes.clone()], BOOTS_PICKED, 200, 13.0);
        assert!(c.rows.is_empty(), "{:?}", c.rows);
        assert!(c.notes.iter().any(|n| n.ends_with("dasselbe Fenster wie zuvor, bei Old Blue Box (19.999 z)")), "{:?}", c.notes);
    }

    #[test]
    fn a_window_covered_after_the_pick_moved_goes_with_no_new_row() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let store = (STORE, two_armors());
        let a_window = (ITEM, item_window(ARMOR, &["MSP +48"]));
        look_at(&mut w, &mut db, std::slice::from_ref(&store), ARMOR_PICKED, 10.0);
        look_at(&mut w, &mut db, &[store.clone(), a_window.clone()], ARMOR_PICKED, 11.0);
        look_at(&mut w, &mut db, &[store.clone(), a_window.clone()], BOOTS_PICKED, 12.0);
        // A cursor over the window's text: its pixels changed, the same title and options read.
        let mut f = frame_of(&[store.clone(), a_window.clone()], BOOTS_PICKED, 90);
        for y in ITEM.1 + 150..ITEM.1 + 160 {
            for x in ITEM.0 + 230..ITEM.0 + 240 {
                let i = ((y * f.w + x) * 4) as usize;
                f.data[i..i + 3].copy_from_slice(&[40, 40, 40]);
            }
        }
        let mut ocr = reads_of(&f, vec![((STORE.0 + 40, STORE.1 + 40), two_armors()), ((ITEM.0 + 40, ITEM.1 + 40), a_window.1.clone())]);
        let o = w.scan(&f, 13.0, &mut db, false, &mut ocr);
        assert!(o.notes.iter().any(|n| n.ends_with(&format!("nicht zugeordnet: keine Zeile markiert, 2 Zeilen {ARMOR}"))), "{:?}", o.notes);
        // The first armor goes out with its options (its window may be gone); nothing goes to
        // the second one.
        assert_eq!(got(&o), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))]);
        for (k, wins) in [vec![store.clone(), a_window.clone()], vec![store.clone()], vec![]].iter().enumerate() {
            let o = look_at(&mut w, &mut db, wins, BOOTS_PICKED, 14.0 + k as f64);
            assert!(o.rows.is_empty(), "{:?}", o.rows);
        }
    }

    #[test]
    fn an_enchantment_waits_for_the_item_window_beside_it_to_be_read() {
        let mut db = Prices::embedded();
        // The item window and the enchantment's window appear in one scan; one is read per scan.
        for (item_at, enchant_at) in [(ITEM, ENCHANT), (ITEM2, ENCHANT2)] {
            let mut w = watch();
            let store = (STORE, armor_store(ARMOR));
            look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 10.0);
            let wins = [store.clone(), (item_at, item_window(ARMOR, &["MSP +48"])), (enchant_at, enchant_window(ESSENCE))];
            let mut notes = look_at(&mut w, &mut db, &wins, None, 11.0).notes;
            notes.extend(look_at(&mut w, &mut db, &wins, None, 12.0).notes);
            assert!(notes.contains(&"Enchant-Fenster: Merchant's Essence Lv.1, an +7 Nordfeld Soldier's Armor (1.150.000 z), geht mit dem Stück raus, wenn sein Itemfenster zu ist".to_string()), "{notes:?}");
            let o = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 13.0);
            assert_eq!(got(&o), [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48", ESSENCE]))]);
        }
    }

    /// Whether the client's descriptions are still being read, for [`the_rows_wait_for_the_clients_descriptions`].
    static LOADING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

    #[test]
    fn the_rows_wait_for_the_clients_descriptions() {
        use std::sync::atomic::Ordering;
        let mut db = Prices::embedded();
        // While they are read, nothing is known of an item without a refine, cards or slots.
        let kinds_once_read: fn(&str) -> Option<bool> = |item| if LOADING.load(Ordering::SeqCst) { None } else { kinds(item) };
        let mut w = ShopWatch { equipment: Some(kinds_once_read), loading: Some(|| LOADING.load(Ordering::SeqCst)), ..Default::default() };
        let store = (STORE, window(&[&[("Merchant Shop - Bandito", 20.0)], &[("Nordfeld Soldier's Armor", 20.0), ("950,000 z", 200.0)], &[("+7 Hill Patrol Boots", 20.0), ("420,000 z", 200.0)], &[("Elunium", 20.0), ("80,000 z", 200.0)], &[("Buying Items", 250.0)]]));
        let a = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 10.0);
        assert!(a.rows.is_empty(), "{:?}", a.rows);
        assert!(a.notes.contains(&"zurückgehalten: Itembeschreibungen noch nicht gelesen: Nordfeld Soldier's Armor (950.000 z), Elunium (80.000 z)".to_string()), "{:?}", a.notes);
        assert!(a.notes.contains(&"zurückgehalten: Ausrüstung ohne Itemfenster: +7 Hill Patrol Boots (420.000 z)".to_string()), "{:?}", a.notes);
        // Read: the Elunium goes out, the armor waits for its item window like the boots.
        LOADING.store(false, Ordering::SeqCst);
        let b = look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 11.0);
        assert_eq!(got(&b), [("Elunium".to_string(), 80_000, Vec::new())]);
        assert!(b.notes.contains(&"zurückgehalten: Ausrüstung ohne Itemfenster: Nordfeld Soldier's Armor (950.000 z)".to_string()), "{:?}", b.notes);
        assert!(look_at(&mut w, &mut db, std::slice::from_ref(&store), None, 12.0).rows.is_empty());
    }
    /// Ported scenario: the item window is the larger panel, so when the store and the window
    /// of a piece open within one scan, the window is read first, with no store to go with. The
    /// store, read a scan later, must take it.
    #[test]
    fn ported_an_item_window_read_before_its_store_goes_with_the_row() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let win = (ITEM, item_window(ARMOR, &["MSP +48", "FLEE +9"]));
        let a = look_at(&mut w, &mut db, &[win.clone()], None, 10.0);
        assert!(a.rows.is_empty(), "{:?}", a.rows);
        assert!(a.notes.iter().any(|n| n.contains("kein Shop offen")), "{:?}", a.notes);
        let (mut all, mut notes) = (Vec::new(), Vec::new());
        for t in [12.0, 14.0, 16.0, 18.0] {
            let o = look_at(&mut w, &mut db, &[(STORE, gear_store()), win.clone()], None, t);
            all.extend(got(&o));
            notes.extend(o.notes);
        }
        // The window closed: the piece goes out with what the window showed.
        let o = look_at(&mut w, &mut db, &[(STORE, gear_store())], None, 20.0);
        all.extend(got(&o));
        notes.extend(o.notes);
        let armor: Vec<_> = all.iter().filter(|r| r.0 == ARMOR).collect();
        assert_eq!(armor, [&(ARMOR.to_string(), 1_150_000, strings(&["MSP +48", "FLEE +9"]))], "{all:?}\n{notes:#?}");
    }

    /// Ported scenario: two rows of the piece at one price (as 6 "Subjugation Team's Armor" of
    /// 200,000 z in a real store). The store is read before any click; then the row is picked
    /// and its window opens within the same scan.
    #[test]
    fn ported_an_item_window_waits_for_its_row_to_be_picked() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let store = || window(&[&[("Merchant Shop - Bandito", 20.0)], &[(ARMOR, 20.0), ("1,150,000 z", 200.0)], &[(ARMOR, 20.0), ("1,150,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let win = (ITEM, item_window(ARMOR, &["MSP +48"]));
        let a = look_at(&mut w, &mut db, &[(STORE, store())], None, 10.0);
        assert!(a.rows.is_empty(), "{:?}", a.rows);
        let (mut all, mut notes) = (Vec::new(), Vec::new());
        for t in [12.0, 14.0, 16.0, 18.0] {
            let o = look_at(&mut w, &mut db, &[(STORE, store()), win.clone()], BOOTS_PICKED, t);
            all.extend(got(&o));
            notes.extend(o.notes);
        }
        // The window closed: the piece goes out with what the window showed.
        let o = look_at(&mut w, &mut db, &[(STORE, store())], BOOTS_PICKED, 20.0);
        all.extend(got(&o));
        notes.extend(o.notes);
        assert_eq!(all, [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))], "{notes:#?}");
    }

    /// Ported scenario as the captures showed it: the window read while no row is picked
    /// (the store read before, the click and the window in one scan, the window the larger
    /// panel), the store with the band read after.
    #[test]
    fn ported_an_item_window_read_before_the_pick_is_seen() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let store = || window(&[&[("Merchant Shop - Bandito", 20.0)], &[(ARMOR, 20.0), ("1,150,000 z", 200.0)], &[(ARMOR, 20.0), ("1,150,000 z", 200.0)], &[("Buying Items", 250.0)]]);
        let win = (ITEM, item_window(ARMOR, &["MSP +48"]));
        let a = look_at(&mut w, &mut db, &[(STORE, store())], None, 10.0);
        assert!(a.rows.is_empty(), "{:?}", a.rows);
        let (mut all, mut notes) = (Vec::new(), Vec::new());
        let o = look_at(&mut w, &mut db, &[(STORE, store()), win.clone()], None, 12.0);
        all.extend(got(&o));
        notes.extend(o.notes);
        for t in [14.0, 16.0, 18.0, 20.0] {
            let o = look_at(&mut w, &mut db, &[(STORE, store()), win.clone()], BOOTS_PICKED, t);
            all.extend(got(&o));
            notes.extend(o.notes);
        }
        // The window closed: the piece goes out with what the window showed.
        let o = look_at(&mut w, &mut db, &[(STORE, store())], BOOTS_PICKED, 22.0);
        all.extend(got(&o));
        notes.extend(o.notes);
        assert_eq!(all, [(ARMOR.to_string(), 1_150_000, strings(&["MSP +48"]))], "{notes:#?}");
    }

}

#[cfg(test)]
mod search_tests {
    use super::*;

    fn tl(x: f32, y: f32, w: f32, h: f32, text: &str) -> TextLine {
        TextLine { text: text.into(), x, y, w, h }
    }

    /// The Shop Search's lines as the OCR reads them (3012_panel.txt of a market walk, the shop
    /// names replaced), the head "Shop Name" at (337, 216): its words above, the rank icons read as
    /// "10", a row of each kind.
    fn search_lines() -> Vec<TextLine> {
        vec![
            tl(296.0, 133.0, 48.0, 12.0, "opSearc"),
            tl(269.0, 152.0, 29.0, 12.0, "Type"),
            tl(274.0, 170.0, 95.0, 14.0, "Osell OBuy I"),
            tl(528.0, 191.0, 121.0, 13.0, "Remaining searches: 4"),
            tl(337.0, 216.0, 63.0, 13.0, "Shop Name"),
            tl(496.0, 216.0, 26.0, 10.0, "Item"),
            tl(597.0, 216.0, 23.0, 12.0, "QtY."),
            tl(648.0, 216.0, 26.0, 10.0, "Price"),
            // 0: a ring with its slot shown, the price as the de-DE OCR reads it.
            tl(283.0, 236.0, 12.0, 16.0, "10"),
            tl(319.0, 238.0, 43.0, 10.0, "Shop A"),
            tl(429.0, 238.0, 156.0, 13.0, "Subjugation Team's Ring [1]"),
            tl(606.0, 238.0, 6.0, 10.0, "1"),
            tl(631.0, 238.0, 67.0, 12.0, "1,500/000 z"),
            // 1: a card, ten of them, the shop's name cut.
            tl(319.0, 263.0, 80.0, 10.0, "Cards and mo,.."),
            tl(429.0, 263.0, 70.0, 13.0, "Hydra Card"),
            tl(603.0, 263.0, 12.0, 10.0, "10"),
            tl(637.0, 263.0, 61.0, 12.0, "510,000 z"),
            // 2: a name cut by the window: the one item whose name starts so.
            tl(319.0, 288.0, 30.0, 10.0, "Shop F"),
            tl(429.0, 288.0, 154.0, 13.0, "+9 Subjugation Team's Ar..."),
            tl(606.0, 288.0, 6.0, 10.0, "1"),
            tl(624.0, 288.0, 74.0, 13.0, "19,999,999 z"),
            // 3: the start of the item's name lost ("+9 " not read).
            tl(319.0, 313.0, 76.0, 11.0, "Shop B"),
            tl(448.0, 313.0, 135.0, 13.0, "Subjugation Team's Ar..."),
            tl(606.0, 313.0, 6.0, 10.0, "1"),
            tl(624.0, 313.0, 74.0, 13.0, "27,999,999 z"),
            // 4: the refine's number misread: no piece for sure.
            tl(319.0, 338.0, 30.0, 10.0, "Shop C"),
            tl(429.0, 338.0, 164.0, 13.0, "+g Subjugation Team's Armor"),
            tl(606.0, 338.0, 6.0, 10.0, "1"),
            tl(624.0, 338.0, 74.0, 12.0, "14,000,000 z"),
            // 5: a tooltip over the shop's name, across into the item's column.
            tl(319.0, 363.0, 24.0, 10.0, "Shop G"),
            tl(380.0, 360.0, 110.0, 13.0, "Shop G, best prices"),
            tl(429.0, 363.0, 156.0, 13.0, "Subjugation Team's Ring [1]"),
            tl(606.0, 363.0, 6.0, 10.0, "1"),
            tl(630.0, 363.0, 68.0, 12.0, "5,000,000 z"),
            // 6: no amount read.
            tl(319.0, 388.0, 30.0, 10.0, "Shop D"),
            tl(429.0, 388.0, 70.0, 13.0, "Hydra Card"),
            tl(637.0, 388.0, 61.0, 12.0, "520,000 z"),
            // 7: the price garbled.
            tl(319.0, 413.0, 30.0, 10.0, "Shop E"),
            tl(429.0, 413.0, 70.0, 13.0, "Hydra Card"),
            tl(606.0, 413.0, 6.0, 10.0, "1"),
            tl(630.0, 413.0, 69.0, 12.0, "5 cm,cm z"),
            // Below the table.
            tl(422.0, 491.0, 44.0, 9.0, "Previous"),
            // A window beside it, left.
            tl(40.0, 263.0, 120.0, 13.0, "Elunium  80,000 z"),
        ]
    }

    #[test]
    fn the_rows_of_the_shop_search() {
        let mut db = Prices::embedded();
        let s = parse_search(&search_lines(), &mut db).expect("the search");
        assert_eq!(s.head, (337.0, 216.0));
        type Row<'a> = (usize, &'a str, &'a str, u64, Option<u32>, &'a str);
        let rows: Vec<Row> = s.rows.iter().map(|r| (r.index, r.shop.as_str(), r.row.item.as_str(), r.row.price, r.row.amount, r.name.as_str())).collect();
        assert_eq!(
            rows,
            [
                (0, "Shop A", "Subjugation Team's Ring", 1_500_000, Some(1), "Subjugation Team's Ring [1]"),
                (1, "Cards and mo...", "Hydra Card", 510_000, Some(10), "Hydra Card"),
                (2, "Shop F", "+9 Subjugation Team's Armor", 19_999_999, Some(1), "+9 Subjugation Team's Ar..."),
            ]
        );
        assert!(s.rows.iter().all(|r| r.row.cards.is_empty() && r.row.affixes.is_empty()));
        // Rows 3 to 7: the item's start lost, the refine misread, a tooltip across, no amount, no
        // price.
        assert_eq!(s.skipped, 5);
        // The rows' lines: those of their columns, not the rank icon.
        assert_eq!(s.rows[0].row.lines.iter().map(|&i| search_lines()[i].text.clone()).collect::<Vec<_>>(), ["Shop A", "Subjugation Team's Ring [1]", "1", "1,500/000 z"]);
        // A store's "Shop Name" with no "Qty." and "Price" where the search has them: no search.
        let lines: Vec<TextLine> = search_lines().into_iter().filter(|l| !matches!(l.text.as_str(), "QtY." | "Price")).collect();
        assert_eq!(parse_search(&lines, &mut db), None);
        let mut shifted = search_lines();
        shifted.iter_mut().filter(|l| l.text == "Price").for_each(|l| l.x += 20.0);
        shifted.retain(|l| l.text != "QtY.");
        assert_eq!(parse_search(&shifted, &mut db), None, "the heads not where the window draws them");
        // "Shop Name" lost under the game's tooltip of the first row ("op ame", 17.10.2026
        // 14:55:51): "Item", "Qty." and "Price" tell where it is, all three.
        let mut lost = search_lines();
        lost.iter_mut().filter(|l| l.text == "Shop Name").for_each(|l| *l = tl(353.0, 219.0, 49.0, 9.0, "op ame"));
        assert_eq!(parse_search(&lost, &mut db), Some(s.clone()));
        assert_eq!(search_area(&lost), search_area(&search_lines()));
        lost.retain(|l| l.text != "QtY.");
        assert_eq!(parse_search(&lost, &mut db), None, "two heads of three");
    }

    /// The Shop Search cuts "Subjugation Team's Armor [1]" where the item's name ends
    /// (1017-1451201-w0_panel.png, 17.10.2026 14:51:20: ten rows of the armor, none read): the
    /// item whose name the row shows.
    #[test]
    fn a_name_cut_where_the_items_name_ends() {
        let mut db = Prices::embedded();
        let mut lines: Vec<TextLine> = search_lines().into_iter().take(8).collect();
        lines.extend([
            tl(319.0, 238.0, 87.0, 13.0, "Evil, Siege, Sub,..."),
            tl(429.0, 238.0, 156.0, 13.0, "Subjugation Team's Armor..."),
            tl(606.0, 238.0, 6.0, 10.0, "1"),
            tl(643.0, 238.0, 56.0, 12.0, "150,000 z"),
            tl(319.0, 263.0, 35.0, 10.0, "SUBJU"),
            tl(429.0, 263.0, 156.0, 13.0, "Subjugation Team's Armor,.."),
            tl(606.0, 263.0, 6.0, 10.0, "1"),
            tl(643.0, 263.0, 56.0, 12.0, "Igg,ggg Z"),
        ]);
        let s = parse_search(&lines, &mut db).expect("the search");
        let rows: Vec<(&str, u64)> = s.rows.iter().map(|r| (r.row.item.as_str(), r.row.price)).collect();
        assert_eq!(rows, [("Subjugation Team's Armor", 150_000), ("Subjugation Team's Armor", 199_999)]);
        assert_eq!(s.skipped, 0);
    }

    #[test]
    fn shop_names_cut_by_the_window() {
        assert_eq!(search_shop("B>Cards and mo..").as_deref(), Some("B>Cards and mo..."));
        assert_eq!(search_shop("B>Cards and mo,..").as_deref(), Some("B>Cards and mo..."));
        assert_eq!(search_shop("B>Cards  and mo…").as_deref(), Some("B>Cards and mo..."));
        assert_eq!(search_shop("Shop 3").as_deref(), Some("Shop 3"));
        assert_eq!(search_shop("..."), None);
    }

    fn set(img: &mut Rgba, x: u32, y: u32, c: [u8; 3]) {
        let i = ((y * img.w + x) * 4) as usize;
        img.data[i..i + 3].copy_from_slice(&c);
    }

    fn fill(img: &mut Rgba, x: u32, y: u32, w: u32, h: u32, c: [u8; 3]) {
        for yy in y..y + h {
            for xx in x..x + w {
                set(img, xx, yy, c);
            }
        }
    }

    /// A radio button at (x, y): the black ring, blue inside when it is set.
    fn radio(img: &mut Rgba, x: u32, y: u32, on: bool) {
        for (dy, cols) in RADIO.iter().enumerate() {
            for &dx in cols.iter() {
                set(img, x + dx, y + dy as u32, [0, 0, 0]);
            }
            if on {
                for dx in cols[0] + 1..cols[cols.len() - 1] {
                    if !cols.contains(&dx) {
                        set(img, x + dx, y + dy as u32, [49, 82, 165]);
                    }
                }
            }
        }
    }

    /// The classic look's radio button: a light ring, a blue dot of 8 rows when set.
    fn classic_radio(img: &mut Rgba, x: u32, y: u32, on: bool) {
        for (dy, cols) in RADIO_CLASSIC.iter().enumerate() {
            for &dx in cols.iter() {
                set(img, x + dx, y + dy as u32, [189, 198, 222]);
            }
        }
        if on {
            for (dy, half) in [(2u32, 1u32), (3, 2), (4, 3), (5, 4), (6, 4), (7, 3), (8, 2), (9, 1)] {
                for dx in 6 - half..6 + half {
                    set(img, x + dx, y + dy, [115, 189, 231]);
                }
            }
        }
    }

    #[test]
    fn what_the_search_lists_and_its_picked_row() {
        let head = (100.0, 80.0);
        let blank = || {
            let mut img = Rgba::new(500, 360);
            img.data.fill(255);
            img
        };
        // "Sell" set: vending shops; "Buy" set: buying stores (rings 64 and 24 px left of the head,
        // 45 px above it).
        for (sell, buy, kind) in [(true, false, Some(StoreKind::Vending)), (false, true, Some(StoreKind::Buying)), (false, false, None), (true, true, None)] {
            let mut img = blank();
            radio(&mut img, 36, 35, sell);
            radio(&mut img, 76, 35, buy);
            assert_eq!(search_kind(&img, head), kind, "sell {sell}, buy {buy}");
        }
        // One ring only (the other covered): not known.
        let mut img = blank();
        radio(&mut img, 36, 35, true);
        assert_eq!(search_kind(&img, head), None);
        // The classic look's light rings with the blue dot, at the same places.
        for (sell, buy, kind) in [(true, false, Some(StoreKind::Vending)), (false, true, Some(StoreKind::Buying)), (false, false, None), (true, true, None)] {
            let mut img = blank();
            classic_radio(&mut img, 36, 35, sell);
            classic_radio(&mut img, 76, 35, buy);
            assert_eq!(search_kind(&img, head), kind, "classic: sell {sell}, buy {buy}");
        }
        // The picked row: the one on the light blue, the rows 25 px from 15 px under the head.
        let mut img = blank();
        assert_eq!(search_picked(&img, head), None);
        fill(&mut img, 78, 80 + 15 + 25 * 3, 388, 24, [206, 222, 255]);
        // Its text breaks the blue.
        fill(&mut img, 90, 80 + 15 + 25 * 3 + 7, 60, 10, [0, 0, 0]);
        assert_eq!(search_picked(&img, head), Some(3));
        // Two rows blue: none for sure.
        fill(&mut img, 78, 80 + 15 + 25 * 5, 388, 24, [206, 222, 255]);
        assert_eq!(search_picked(&img, head), None);
    }

    /// A price as the client draws it, in the digit font the pixels are read with (see
    /// [`price_cells`]), black.
    fn draw_price(img: &mut Rgba, x: u32, y: u32, text: &str) {
        let mut cx = x;
        let put = |img: &mut Rgba, cx: u32, dy: u32, rows: &[&str]| {
            for (r, row) in rows.iter().enumerate() {
                for (c, b) in row.bytes().enumerate() {
                    if b == b'#' {
                        set(img, cx + c as u32, y + dy + r as u32, [0, 0, 0]);
                    }
                }
            }
        };
        for ch in text.chars() {
            match ch {
                ',' => {
                    put(img, cx, 7, &PRICE_COMMA);
                    cx += 4;
                }
                ' ' => cx += 5,
                'Z' => put(img, cx, 0, &PRICE_Z),
                d => {
                    let rows = &crate::inventory::GLYPHS.iter().find(|(c, _)| *c == d).unwrap().1[3..12];
                    put(img, cx, 0, rows);
                    cx += rows[0].len() as u32 + 1;
                }
            }
        }
    }

    /// Dark "text" in the box of an OCR line: every other column, so it reads as ink.
    fn ink(img: &mut Rgba, l: &TextLine) {
        for y in l.y as u32 + 2..(l.y + l.h) as u32 - 1 {
            for x in (l.x as u32..(l.x + l.w) as u32).step_by(2) {
                set(img, x, y, [0, 0, 0]);
            }
        }
    }

    #[test]
    fn the_pixels_confirm_a_row() {
        let mut db = Prices::embedded();
        let lines = vec![
            tl(100.0, 80.0, 63.0, 13.0, "Shop Name"),
            tl(360.0, 80.0, 23.0, 12.0, "Qty."),
            tl(411.0, 80.0, 26.0, 10.0, "Price"),
            tl(82.0, 102.0, 43.0, 10.0, "Shop A"),
            tl(192.0, 102.0, 70.0, 13.0, "Hydra Card"),
            tl(369.0, 102.0, 6.0, 10.0, "1"),
            tl(400.0, 102.0, 61.0, 12.0, "510,000 z"),
        ];
        let scan = parse_search(&lines, &mut db).unwrap();
        let mut img = Rgba::new(520, 200);
        img.data.fill(255);
        for l in &lines[3..6] {
            ink(&mut img, l);
        }
        draw_price(&mut img, 400, 102, "510,000 Z");
        let prices = price_cells(&img);
        assert_eq!(prices.iter().map(|c| c.value).collect::<Vec<_>>(), [510_000]);
        assert!(search_row_sure(&img, &lines, &scan, &scan.rows[0], &prices));
        // No price read from the pixels at the row, or another one: not sure.
        assert!(!search_row_sure(&img, &lines, &scan, &scan.rows[0], &[]));
        let other = [PriceCell { value: 520_000, ..prices[0] }];
        assert!(!search_row_sure(&img, &lines, &scan, &scan.rows[0], &other));
        // Dark pixels in the row no line covers: a cursor over it, letters the OCR lost.
        let mut cursor = img.clone();
        fill(&mut cursor, 300, 104, 6, 8, [0, 0, 0]);
        assert!(!search_row_sure(&cursor, &lines, &scan, &scan.rows[0], &prices));
        // In the next row it is none of this row's business.
        let mut below = img.clone();
        fill(&mut below, 300, 130, 6, 8, [0, 0, 0]);
        assert!(search_row_sure(&below, &lines, &scan, &scan.rows[0], &prices));
    }

    /// Draws a text of a Shop Search cell as the window does, in the client's window font
    /// ([`uifont::paint`]) with its first ink row 7 px under the row's top `top` (see
    /// [`SEARCH_CELL_TOPS`]).
    fn draw_cell(img: &mut Rgba, pen: i32, top: i32, text: &str) {
        let rows = text.chars().filter_map(uifont::glyph).fold(0u16, |m, g| g.cols.iter().fold(m, |a, &c| a | c));
        uifont::paint(img, pen, top + 7 - rows.trailing_zeros() as i32, text, [0, 0, 0, 255]).unwrap_or_else(|| panic!("{text:?} not in the font"));
    }

    /// A Shop Search painted in the client's window font, its head "Shop Name" at (100, 80), with
    /// the lines the OCR gives for it: the title the OCR did not read (row 0), one it misread
    /// ("BiG shop" for "BiG Shop", row 1), an item's name it cut ("+9 Subjugation Team's" for "+9
    /// Subjugation Team's Ar...", row 2); the cursor over a title (row 3) and a tooltip's text
    /// beside an item's name (row 4) leave the cell to the OCR. Without the picture the rows 0
    /// and 2 are lost; with it every row is read, the titles and names from the pixels where
    /// they give them, and a row read so is sure. A title of small letters only is read where
    /// the window would put it, a text that does not start where the window starts the column's
    /// texts is not read as the row's.
    #[test]
    fn the_titles_and_names_come_from_the_pixels() {
        let mut db = Prices::embedded();
        let (hx, hy) = (100, 80);
        let mut lines = vec![tl(hx as f32, hy as f32, 63.0, 13.0, "Shop Name"), tl(hx as f32 + 260.0, hy as f32, 23.0, 12.0, "Qty."), tl(hx as f32 + 311.0, hy as f32, 26.0, 10.0, "Price")];
        let mut img = Rgba::new(520, 260);
        img.data.fill(255);
        // (the title the OCR read, the title drawn; the name read, the name drawn)
        let rows = [
            (None, "Shop A", "Hydra Card", "Hydra Card"),
            (Some("BiG shop"), "BiG Shop", "Hydra Card", "Hydra Card"),
            (Some("Shop F"), "Shop F", "+9 Subjugation Team's", "+9 Subjugation Team's Ar..."),
            (Some("Shop G"), "Shop G", "Hydra Card", "Hydra Card"),
            (Some("Shop H"), "Shop H", "Hydra Card", "Hydra Card"),
        ];
        for (k, &(read, shop, name_read, name)) in rows.iter().enumerate() {
            let top = hy + 15 + 25 * k as i32;
            let ty = (top + 7) as f32;
            if let Some(read) = read {
                lines.push(tl(hx as f32 - 18.0, ty, 6.0 * read.len() as f32, 10.0, read));
            }
            draw_cell(&mut img, hx - 18, top, shop);
            lines.push(tl(hx as f32 + 92.0, ty, 6.0 * name_read.len() as f32, 13.0, name_read));
            draw_cell(&mut img, hx + 92, top, name);
            let amount = tl(hx as f32 + 269.0, ty, 6.0, 10.0, "1");
            ink(&mut img, &amount);
            lines.push(amount);
            lines.push(tl(hx as f32 + 300.0, ty, 61.0, 12.0, "510,000 z"));
            draw_price(&mut img, hx as u32 + 300, top as u32 + 7, "510,000 Z");
        }
        // Row 3: the cursor over the title; row 4: a tooltip's text beside the item's name.
        fill(&mut img, hx as u32 + 30, (hy + 15 + 75 + 9) as u32, 6, 8, [0, 0, 0]);
        uifont::paint(&mut img, hx + 92 + 90, hy + 15 + 100 + 2, "Shop H", [0, 0, 0, 255]).unwrap();
        // The lines alone: the rows with a title and a whole name.
        let lined = parse_search(&lines, &mut db).unwrap();
        assert_eq!(lined.rows.iter().map(|r| (r.index, r.shop.as_str(), r.titled, r.name.as_str())).collect::<Vec<_>>(), [(1, "BiG shop", false, "Hydra Card"), (3, "Shop G", false, "Hydra Card"), (4, "Shop H", false, "Hydra Card")]);
        assert_eq!(lined.skipped, 2);
        // With the picture.
        let scan = parse_search_pictured(&img, &lines, &mut db).unwrap();
        assert_eq!(scan.skipped, 0);
        type Row<'a> = (usize, &'a str, bool, &'a str, bool, &'a str);
        let got: Vec<Row> = scan.rows.iter().map(|r| (r.index, r.shop.as_str(), r.titled, r.name.as_str(), r.named, r.row.item.as_str())).collect();
        assert_eq!(
            got,
            [
                (0, "Shop A", true, "Hydra Card", true, "Hydra Card"),
                (1, "BiG Shop", true, "Hydra Card", true, "Hydra Card"),
                (2, "Shop F", true, "+9 Subjugation Team's Ar...", true, "+9 Subjugation Team's Armor"),
                (3, "Shop G", false, "Hydra Card", true, "Hydra Card"),
                (4, "Shop H", true, "Hydra Card", false, "Hydra Card"),
            ]
        );
        // A title from the pixels is sure; the OCR's under the cursor is not, nor is its row; the
        // tooltip's text in the item's cell leaves that row unsure too.
        let prices = price_cells(&img);
        assert_eq!(prices.len(), 5, "{prices:?}");
        let sure: Vec<(bool, bool)> = scan.rows.iter().map(|r| (search_shop_sure(&img, &scan, r), search_row_sure(&img, &lines, &scan, r, &prices))).collect();
        assert_eq!(sure, [(true, true), (true, true), (true, true), (false, false), (true, false)]);
        // The cells on their own: nothing where the cursor or the tooltip is, nor from an empty
        // row. A title of small letters only stands with its cell top 2 px under the row's top
        // (row 5, see `SEARCH_CELL_TOPS`); a text that does not start where the window starts the
        // column's texts is not the row's (row 6, 6 px to the right: a tooltip's).
        assert_eq!(search_cell(&img, scan.head, 0, 0).as_deref(), Some("Shop A"));
        assert_eq!(search_cell(&img, scan.head, 3, 0), None);
        assert_eq!(search_cell(&img, scan.head, 4, 1), None);
        assert_eq!(search_cell(&img, scan.head, 5, 0), None);
        draw_cell(&mut img, hx - 18, hy + 15 + 125, "mvp zone");
        draw_cell(&mut img, hx - 18 + 6, hy + 15 + 150, "Shop K");
        assert_eq!(search_cell(&img, scan.head, 5, 0).as_deref(), Some("mvp zone"));
        assert_eq!(search_cell(&img, scan.head, 6, 0), None);
    }

    /// A title without a letter or digit is not read from the pixels. The window puts the first
    /// ink row of a text 7 px under the row's top whatever the text, so a title of dots or
    /// underscores only ("...", "___", ". . .") stands with its cell top above the tops tried
    /// ([`SEARCH_CELL_TOPS`]), and lower down its glyphs draw like "···" (five rows lower),
    /// "¯¯¯" (eleven) and "· · ·" (the glyphs of the table alike but for a vertical shift, no
    /// letter or digit among them): read there it would be the wrong title, and sure. Such a
    /// title is left to the OCR, whose [`search_shop`] does not take it either, so the row is
    /// lost as it was without the picture; a letter or digit pins the cell top, and "...SALE..."
    /// and "a..." read as they stand.
    #[test]
    fn a_title_without_a_letter_or_digit_is_not_read_from_the_pixels() {
        let mut db = Prices::embedded();
        let (hx, hy) = (100, 80);
        let mut lines = vec![tl(hx as f32, hy as f32, 63.0, 13.0, "Shop Name"), tl(hx as f32 + 260.0, hy as f32, 23.0, 12.0, "Qty."), tl(hx as f32 + 311.0, hy as f32, 26.0, 10.0, "Price")];
        let mut img = Rgba::new(520, 260);
        img.data.fill(255);
        // (the title drawn, what it would read as lower down, the title the OCR read)
        let rows = [("...", Some("···"), "..."), ("___", Some("¯¯¯"), "___"), (". . .", Some("· · ·"), ". . ."), ("...SALE...", None, "...SALE..."), ("a...", None, "a...")];
        for (k, &(shop, _, read)) in rows.iter().enumerate() {
            let top = hy + 15 + 25 * k as i32;
            let ty = (top + 7) as f32;
            draw_cell(&mut img, hx - 18, top, shop);
            lines.push(tl(hx as f32 - 18.0, ty, 6.0 * read.len() as f32, 10.0, read));
            draw_cell(&mut img, hx + 92, top, "Hydra Card");
            lines.push(tl(hx as f32 + 92.0, ty, 60.0, 13.0, "Hydra Card"));
            let amount = tl(hx as f32 + 269.0, ty, 6.0, 10.0, "1");
            ink(&mut img, &amount);
            lines.push(amount);
            lines.push(tl(hx as f32 + 300.0, ty, 61.0, 12.0, "510,000 z"));
            draw_price(&mut img, hx as u32 + 300, top as u32 + 7, "510,000 Z");
        }
        let head = (hx as f32, hy as f32);
        for (k, &(shop, twin, _)) in rows.iter().enumerate() {
            let want = if twin.is_some() { None } else { Some(shop) };
            assert_eq!(search_cell(&img, head, k, 0).as_deref(), want, "row {k} {shop:?} (would read as {twin:?})");
            assert_eq!(search_cell(&img, head, k, 1).as_deref(), Some("Hydra Card"), "row {k}");
        }
        // The rows of dots and underscores are lost, with the picture as without it.
        let lined = parse_search(&lines, &mut db).unwrap();
        assert_eq!(lined.rows.iter().map(|r| (r.index, r.shop.as_str())).collect::<Vec<_>>(), [(3, "...SALE..."), (4, "a...")]);
        assert_eq!(lined.skipped, 3);
        let scan = parse_search_pictured(&img, &lines, &mut db).unwrap();
        assert_eq!(scan.rows.iter().map(|r| (r.index, r.shop.as_str(), r.titled, r.named)).collect::<Vec<_>>(), [(3, "...SALE...", true, true), (4, "a...", true, true)]);
        assert_eq!(scan.skipped, 3);
    }

    /// The lines of a capture as the test mode saved them (`X_panel.txt`, "x y w h | text").
    fn saved_lines(path: &std::path::Path) -> Vec<TextLine> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|l| {
                let (pos, t) = l.split_once(" | ")?;
                let n: Vec<f32> = pos.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                (n.len() == 4).then(|| tl(n[0], n[1], n[2], n[3], t))
            })
            .collect()
    }

    /// The Shop Search windows of a market walk (`market/X_panel.png`, their checked truth
    /// `X_truth.json`): the title cell of every row of the 13 pages reads from the pixels as the
    /// window shows it ("shop_name", with the dots and the "|" the OCR loses: "+9 Sub Archer
    /// ...", "B>Monster dro...", "162|103") or, where a tooltip or the cursor covers it, not at
    /// all: the rows the truth leaves without a title (7552's row 4, 3012's row 6, 180277's and
    /// 180345's row 5, 3816's rows 7 and 8, 3885's row 7), 4006's rows 7 and 8 (the cursor and
    /// its tooltip), 3885's rows 8 and 9 (the pointer, the tooltip's lower edge), and 4006's row
    /// 9 and 7552's row 5, where the cursor over the row above reaches into the cell (in 4006
    /// the ground shows through the see-through window beside the text too). The item cell
    /// reads the name shown ("name_shown") or nothing. Read with the OCR
    /// lines the test mode saved (`X_panel.txt`, from before the
    /// prices were read a second time, so few rows have one), the rows have their titles from
    /// the pixels and are sure, the covered ones the OCR's, not sure unless the list font
    /// confirms them.
    #[test]
    fn the_shop_searches_titles_read_from_the_pixels() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path().join("market");
        let mut db = Prices::embedded();
        let mut titles = std::collections::BTreeSet::new();
        let cursor = [("4006", 7), ("4006", 8), ("4006", 9), ("3885", 8), ("3885", 9), ("7552", 5)];
        let (mut exact, mut covered, mut names) = (0, 0, 0);
        let (mut rows, mut titled, mut named) = (0, 0, 0);
        for stem in ["10001", "3012", "3755", "3816", "3885", "4809", "4880", "9059", "9940", "180277", "180345", "7552", "4006"] {
            let crop = crate::imageops::load_png_rgba(&dir.join(format!("{stem}_panel.png"))).unwrap();
            let lines = saved_lines(&dir.join(format!("{stem}_panel.txt")));
            let truth: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{stem}_truth.json"))).unwrap()).unwrap();
            let win = truth["windows"].as_array().unwrap().iter().find(|w| w["kind"] == "shop_search").unwrap();
            let truth_rows = win["rows"].as_array().unwrap();
            let scan = parse_search_pictured(&crop, &lines, &mut db).unwrap_or_else(|| panic!("{stem}: no search read"));
            let shown = |index: usize| truth_rows[index]["shop_name"].as_str().unwrap_or_default();
            let hidden = |index: usize| shown(index).is_empty() || cursor.contains(&(stem, index));
            // Every cell of the page from the pixels alone.
            for (index, t) in truth_rows.iter().enumerate() {
                let title = search_cell(&crop, scan.head, index, 0);
                if hidden(index) {
                    assert_eq!(title, None, "{stem} row {index}");
                    covered += 1;
                } else {
                    assert_eq!(title.as_deref(), Some(shown(index)), "{stem} row {index}");
                    titles.insert(shown(index).to_string());
                    exact += 1;
                }
                if let Some(name) = search_cell(&crop, scan.head, index, 1) {
                    assert_eq!(name, t["name_shown"].as_str().unwrap(), "{stem} row {index}");
                    names += 1;
                }
            }
            // The rows read with the lines.
            for r in &scan.rows {
                rows += 1;
                if hidden(r.index) {
                    assert!(!r.titled, "{stem} row {}: {:?} from the pixels under a tooltip", r.index, r.shop);
                    if search_shop_sure(&crop, &scan, r) {
                        assert_eq!(r.shop, shown(r.index), "{stem} row {}", r.index);
                    }
                } else {
                    assert_eq!((r.shop.as_str(), r.titled), (shown(r.index), true), "{stem} row {}", r.index);
                    assert!(search_shop_sure(&crop, &scan, r), "{stem} row {}", r.index);
                }
                titled += r.titled as usize;
                if r.named {
                    assert_eq!(r.name, truth_rows[r.index]["name_shown"].as_str().unwrap(), "{stem} row {}", r.index);
                    named += 1;
                }
            }
        }
        eprintln!("Zellen: {exact} Ladentitel exakt, {covered} verdeckte leer, {names} Itemnamen; mit den gespeicherten Zeilen: {rows} Zeilen, {titled} Ladentitel und {named} Itemnamen aus den Pixeln");
        let want = ["6 seven", "Cheap 3", "ALDI NORD", "MVP", "BiG Shop", "+9 Sub Archer ...", "GEAR", "Thief Essence", "Sub and Stuff", "Cloopippo", "162|103", "CHEAP RING", "B>Monster dro...", "Dungeon Stuff"];
        let missing: Vec<&str> = want.iter().copied().filter(|t| !titles.contains(*t)).collect();
        assert!(missing.is_empty(), "titles not read: {missing:?}");
        assert_eq!((exact, covered), (117, 13));
        assert!(names >= 110 && rows >= 26 && titled >= 25 && named >= 26, "{names} names, {rows} rows, {titled} titled, {named} named");
    }

    /// "VCS, CuteBroo..."'s VIT Exchange Stone (Lower), 1 for 11,250,000 z, in the Shop Search on
    /// the user's PC (15.11.2026 19:55, a crop of the window): the OCR glued the amount to the
    /// price, "1 11,250/000 z" across the border of "Qty." and "Price", and the row was dropped
    /// as one a tooltip lies over. Every cell reads exactly from the pixels: the row goes out,
    /// its item told from the cut name "VIT Exchange Stone (Low...".
    #[test]
    fn a_row_the_ocr_glued_across_a_border_reads_from_the_pixels() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let dir = crate::testdata::path().join("market");
        let crop = crate::imageops::load_png_rgba(&dir.join("1115-1955483_panel.png")).unwrap();
        let lines = saved_lines(&dir.join("1115-1955483_panel.txt"));
        assert!(lines.iter().any(|l| l.text == "1 11,250/000 z"), "the glued line");
        let scan = parse_search_pictured(&crop, &lines, &mut db).unwrap();
        let rows: Vec<(&str, &str, u64, Option<u32>, bool)> = scan.rows.iter().map(|r| (r.shop.as_str(), r.row.item.as_str(), r.row.price, r.row.amount, r.named)).collect();
        assert_eq!(rows, vec![("VCS, CuteBroo...", "VIT Exchange Stone (Lower)", 11_250_000, Some(1), true)]);
        assert_eq!((scan.skipped, scan.partial.len()), (0, 0));
    }

    /// The rows whose cut names several items start with ("Athletic Subjugation Team...", "+9
    /// Hard Subjugation Team...") are told by the item's picture left of the row: the client's
    /// icon, pixel for pixel; the green price of the first the OCR never read comes from the
    /// pixels too. With the fixtures and the client's data.grf on this PC only.
    #[test]
    fn the_search_tells_cut_names_by_the_items_pictures() {
        crate::skip_without_fixtures!();
        let (ring, armor) = ("Subjugation Team's Ring", "Subjugation Team's Armor");
        if crate::itemicons::get_now(ring).is_none() {
            eprintln!("kein data.grf des Clients: Test übersprungen");
            return;
        }
        let mut db = Prices::embedded();
        let dir = crate::testdata::path().join("market");
        let capture = |stem: &str| (crate::imageops::load_png_rgba(&dir.join(format!("{stem}_panel.png"))).unwrap(), saved_lines(&dir.join(format!("{stem}_panel.txt"))));
        let (crop, lines) = capture("10001");
        let scan = parse_search_pictured(&crop, &lines, &mut db).unwrap();
        // The picture alone: rows 0 to 5 show the ring, 6 to 9 the armor, none the boots or the
        // belt (the other items whose names start with "Subjugation Team").
        for k in 0..SEARCH_ROWS {
            assert_eq!(search_icon_item(&crop, scan.head, k, &[ring, armor]), Some(usize::from(k >= 6)), "row {k}");
            assert_eq!(search_icon_item(&crop, scan.head, k, &["+9 Subjugation Team's Armor", ring]), Some(usize::from(k < 6)), "row {k}, a refine aside");
            assert_eq!(search_icon_item(&crop, scan.head, k, &["Subjugation Team Boots", "Subjugation Team's Shoulder Belt"]), None, "row {k}");
        }
        // Two choices with one picture, or one whose icon is not known (the NPC list's name of
        // the boots, which `search_row` leaves out as no name of the client), tell nothing.
        assert_eq!(search_icon_item(&crop, scan.head, 0, &[ring, ring]), None);
        assert_eq!(search_icon_item(&crop, scan.head, 0, &[ring, "Kein Item"]), None);
        assert_eq!(search_icon_item(&crop, scan.head, 0, &[ring, "Subjugation Team's Boots"]), None);
        assert_eq!(search_icon_item(&crop, scan.head, 0, &[]), None);
        // The cursor over the picture (3012's row 7): nothing for sure; the row above it is told.
        let (crop, lines) = capture("3012");
        let scan = parse_search_pictured(&crop, &lines, &mut db).unwrap();
        assert_eq!(search_icon_item(&crop, scan.head, 7, &[ring, armor]), None);
        assert_eq!(search_icon_item(&crop, scan.head, 6, &[ring, armor]), Some(1));
        // The rows: every one of the page, rows 3 and 6 by their pictures, with the cards their
        // names show and (row 3) the price the OCR never read. In 3012 a tooltip covers row 6's
        // title: that row stays out. The saved lines miss a price here and there (3012's row 5,
        // 3755), which a fresh read of the picture has: the other rows are not this test's.
        for (stem, whole) in [("10001", true), ("3012", false), ("3755", true), ("4809", true), ("4880", true), ("9059", true), ("9940", true)] {
            let (crop, lines) = capture(stem);
            let scan = parse_search_pictured(&crop, &lines, &mut db).unwrap_or_else(|| panic!("{stem}: no search read"));
            let row = |k: usize| scan.rows.iter().find(|r| r.index == k).unwrap_or_else(|| panic!("{stem}: row {k} not read"));
            let piece = |r: &SearchRow| (r.row.item.clone(), r.row.cards.clone(), r.row.price, r.pictured, r.named);
            assert_eq!(piece(row(3)), (ring.to_string(), vec!["Kukre Card".to_string()], 2_499_999, true, true), "{stem}");
            if whole {
                assert_eq!(piece(row(6)), ("+9 Subjugation Team's Armor".to_string(), vec!["Pupa Card".to_string()], 11_500_000, true, true), "{stem}");
            } else {
                assert!(scan.rows.iter().all(|r| r.index != 6), "{stem}: row 6 under a tooltip");
            }
            assert!(scan.rows.len() >= 8 && scan.rows.len() + scan.skipped == SEARCH_ROWS, "{stem}: {} rows, {} skipped", scan.rows.len(), scan.skipped);
            assert_eq!(scan.rows.iter().filter(|r| r.pictured).count(), 1 + usize::from(whole), "{stem}");
        }
        // A window drawn see-through (3816): every colour of the picture shifted, nothing told.
        let (crop, lines) = capture("3816");
        let scan = parse_search_pictured(&crop, &lines, &mut db).unwrap();
        assert_eq!(search_icon_item(&crop, scan.head, 0, &[ring, armor]), None);
        assert!(scan.rows.iter().all(|r| !r.pictured && r.index != 3 && r.index != 6), "{:?}", scan.rows.iter().map(|r| (r.index, &r.row.item)).collect::<Vec<_>>());
    }

    /// The OCR loses a lone "1" in the amount's column now and then; the pixels give it
    /// ([`search_cell`]'s column 2), and the row is read and sure all the same. WAR SET's "+10
    /// Triple Bloody Hora [3]" for 2,999,999 z (1019-1909254-w0, the page's only row) had its
    /// title, name and price read and never its amount in 79 reads on 19.10.2026: "unlesbar"
    /// every time, and its item window went to no row. A page of Subjugation Team's Rings
    /// (1018-0048478-w0) lost all ten rows so; nine are read now, the tenth (Pix Shop's, the
    /// cursor and its tooltip over the title) stays out.
    #[test]
    fn an_amount_the_ocr_lost_is_read_from_the_pixels() {
        crate::skip_without_fixtures!();
        let mut db = Prices::embedded();
        let dir = crate::testdata::path().join("market");
        let capture = |stem: &str| (crate::imageops::load_png_rgba(&dir.join(format!("{stem}_panel.png"))).unwrap(), saved_lines(&dir.join(format!("{stem}_panel.txt"))));
        let (crop, lines) = capture("1019-1909254-w0");
        // Without the picture the row is lost as before: no line in the amount's column.
        let lined = parse_search(&lines, &mut db).unwrap();
        assert_eq!((lined.rows.len(), lined.skipped), (0, 1));
        let scan = parse_search_pictured(&crop, &lines, &mut db).unwrap();
        assert_eq!(scan.skipped, 0);
        let [r] = scan.rows.as_slice() else { panic!("{:?}", scan.rows) };
        assert_eq!((r.shop.as_str(), r.row.item.as_str(), r.row.price, r.row.amount), ("WAR SET", "+10 Hora", 2_999_999, Some(1)));
        assert_eq!(r.row.cards, ["Hydra Card"; 3]);
        let prices = price_cells(&panel_for_ocr(&crop, picked_band(&crop)));
        assert!(search_shop_sure(&crop, &scan, r) && search_row_sure(&crop, &lines, &scan, r, &prices));
        let (crop, lines) = capture("1018-0048478-w0");
        let scan = parse_search_pictured(&crop, &lines, &mut db).unwrap();
        let got: Vec<(usize, &str, u64, Option<u32>)> = scan.rows.iter().map(|r| (r.index, r.shop.as_str(), r.row.price, r.row.amount)).collect();
        let (stuff, good, nice, pix) = ("Stuff", "good price", "Nice price", "Pix Shop");
        assert_eq!(got, [(0, stuff, 500_000, Some(1)), (1, stuff, 500_000, Some(1)), (2, stuff, 500_000, Some(1)), (3, stuff, 500_000, Some(1)), (4, good, 550_000, Some(1)), (5, nice, 550_000, Some(1)), (6, nice, 550_000, Some(1)), (8, pix, 580_000, Some(1)), (9, pix, 580_000, Some(1))]);
        assert_eq!(scan.skipped, 1);
        assert!(scan.rows.iter().all(|r| r.row.item == "Subjugation Team's Ring" && r.row.cards.is_empty()));
        let prices = price_cells(&panel_for_ocr(&crop, picked_band(&crop)));
        assert!(scan.rows.iter().all(|r| search_shop_sure(&crop, &scan, r) && search_row_sure(&crop, &lines, &scan, r, &prices)));
    }

    #[test]
    fn equipment_needs_its_item_window() {
        let row = |name: &str, item: &str, cards: &[&str]| SearchRow {
            shop: "Shop A".into(),
            titled: false,
            row: StoreRow { item: item.into(), price: 1, amount: Some(1), lines: Vec::new(), affixes: Vec::new(), enchants: None, slots: None, cards: cards.iter().map(|c| c.to_string()).collect() },
            index: 0,
            name: name.into(),
            named: false,
            pictured: false,
        };
        let unknown = |_: &str| None;
        let plain = |_: &str| Some(false);
        // Shown with slots, a refine or cards: equipment, whatever the descriptions say.
        assert_eq!(search_gear(&row("Subjugation Team's Ring [1]", "Subjugation Team's Ring", &[]), plain), Some(true));
        assert_eq!(search_gear(&row("+9 Subjugation Team's Ar...", "+9 Subjugation Team's Armor", &[]), plain), Some(true));
        assert_eq!(search_gear(&row("Athletic Subjugation Team's Ring", "Subjugation Team's Ring", &["Kukre Card"]), plain), Some(true));
        // Else as the client describes it; not known is no item without its window.
        assert_eq!(search_gear(&row("Hydra Card", "Hydra Card", &[]), plain), Some(false));
        assert_eq!(search_gear(&row("Elunium", "Elunium", &[]), unknown), None);
    }

    /// A dark game world.
    fn world(w: u32, h: u32) -> Rgba {
        let mut f = Rgba::new(w, h);
        for (i, px) in f.data.chunks_mut(4).enumerate() {
            let v = 40 + (i * 7 % 23) as u8;
            px.copy_from_slice(&[v, v + 5, v / 2, 255]);
        }
        f
    }

    /// A text in the client's list font ([`list_glyph`]) at `x`, its baseline at `base`: a column
    /// between two letters (none after an "f"), five for a space. Returns its width.
    fn draw_list_text(img: &mut Rgba, x: u32, base: u32, text: &str) -> u32 {
        let mut cx = x;
        for ch in text.chars() {
            if ch == ' ' {
                cx += 4;
                continue;
            }
            let g = list_glyph(ch).unwrap_or_else(|| panic!("no glyph for {ch:?}"));
            for (r, row) in g.iter().enumerate() {
                for (c, b) in row.bytes().enumerate() {
                    if b == b'#' {
                        set(img, cx + c as u32, base + r as u32 - 10, [0, 0, 0]);
                    }
                }
            }
            // The bar of an "f" touches the next letter.
            cx += g[0].len() as u32 + (ch != 'f') as u32;
        }
        cx - 1 - x
    }

    #[test]
    fn the_store_title_letter_by_letter() {
        let head = (100.0, 40.0);
        let scan = SearchScan { head, ..Default::default() };
        let row = |shop: &str| SearchRow { shop: shop.into(), titled: false, row: StoreRow { item: "Hydra Card".into(), price: 1, amount: Some(1), lines: Vec::new(), affixes: Vec::new(), enchants: None, slots: None, cards: Vec::new() }, index: 1, name: "Hydra Card".into(), named: false, pictured: false };
        // Row 1: from 15 + 25 px under the head, the title 18 px left of it, its baseline 16 px
        // under the row's top.
        let pic = |title: &str| {
            let mut img = Rgba::new(300, 160);
            img.data.fill(255);
            draw_list_text(&mut img, 82, 40 + 15 + 25 + 16, title);
            img
        };
        let sure = |img: &Rgba, read: &str| search_shop_sure(img, &scan, &row(read));
        for t in ["Shop A", "BiG Shop", "162|103", "+9 Sub Archer ...", "B>Monster dro...", "Dungeon Stuff", "6 seven", "Thief Essence", "Fluffy"] {
            assert!(sure(&pic(t), t), "{t}");
        }
        // Letters touching (the bar of an "f"): those letters side by side, no others.
        assert!(!sure(&pic("Dungeon Stuff"), "Dungeon Stuf"));
        assert!(!sure(&pic("Dungeon Stuff"), "Dungeon Sturf"));
        assert!(!sure(&pic("Dungeon Stuff"), "Dungeon Stu ff"));
        // What the OCR made of real titles: a letter, a space or the dots wrong.
        for (shown, read) in [("162|103", "162 | 103"), ("162|103", "162 103"), ("162|103", "162I103"), ("162|103", "162l103"), ("BiG Shop", "BiG shop"), ("BiG Shop", "BIG Shop"), ("+9 Sub Archer ...", "+9 Sub Archer"), ("+9 Sub Archer ...", "+9 Sub Archer..."), ("Shop A", "ShopA"), ("Shop A", "Shop 4"), ("Cloopippo", "Cloopipo"), ("CHEAP RING", "CHEAP RlNG")] {
            assert!(!sure(&pic(shown), read), "{shown} read {read}");
        }
        // Two spaces drawn: not the one of the title.
        let mut img = Rgba::new(300, 160);
        img.data.fill(255);
        let w = draw_list_text(&mut img, 82, 96, "Shop");
        draw_list_text(&mut img, 82 + w + 10, 96, "A");
        assert!(!sure(&img, "Shop A"));
        // A cursor or another row's text in the cell: not sure; the cell of the row below is not
        // this row's.
        let mut img = pic("Shop A");
        fill(&mut img, 150, 88, 4, 6, [0, 0, 0]);
        assert!(!sure(&img, "Shop A"));
        let mut img = pic("Shop A");
        draw_list_text(&mut img, 82, 40 + 15 + 50 + 16, "Shop B");
        assert!(sure(&img, "Shop A"));
        // A character the font table does not know (no capture showed it yet).
        assert!(list_glyph('Q').is_none());
        assert!(!sure(&pic("Shop A"), "Shop Q"));
        // Nothing drawn: nothing sure.
        let mut img = Rgba::new(300, 160);
        img.data.fill(255);
        assert!(!sure(&img, "Shop A"));
    }

    /// The Shop Search in a picture, its head "Shop Name" at `(hx, hy)` of it, "Sell" set, with
    /// rows (shop, name, amount, price) and the row `picked` on light blue: the picture and the
    /// lines the OCR gives for it (in the picture's pixels).
    fn search_window(f: &mut Rgba, hx: u32, hy: u32, rows: &[(&str, &str, u32, u64)], picked: Option<usize>) -> Vec<TextLine> {
        fill(f, hx - 90, hy - 90, 470, 380, [255, 255, 255]);
        radio(f, hx - 64, hy - 45, true);
        radio(f, hx - 24, hy - 45, false);
        let (x, y) = (hx as f32, hy as f32);
        let mut lines = vec![tl(x - 40.0, y - 83.0, 80.0, 12.0, "Shop Search"), tl(x, y, 63.0, 13.0, "Shop Name"), tl(x + 159.0, y, 26.0, 10.0, "Item"), tl(x + 260.0, y, 23.0, 12.0, "Qty."), tl(x + 311.0, y, 26.0, 10.0, "Price")];
        for (k, &(shop, name, qty, price)) in rows.iter().enumerate() {
            let top = hy + 15 + 25 * k as u32;
            if picked == Some(k) {
                fill(f, hx - 22, top + 1, 386, 24, [206, 222, 255]);
            }
            let ty = (top + 7) as f32;
            // The store's title in the client's font, as the window draws it.
            let w = draw_list_text(f, hx - 18, top + 16, shop);
            let row = [tl(x - 18.0, ty, w as f32, 10.0, shop), tl(x + 92.0, ty, 6.0 * name.len() as f32, 13.0, name), tl(x + 269.0, ty, 6.0, 10.0, &qty.to_string())];
            for l in &row[1..] {
                ink(f, l);
            }
            lines.extend(row);
            let text = format!("{} Z", with_commas(price));
            draw_price(f, hx + 296, top + 7, &text);
            lines.push(tl(x + 296.0, ty, 66.0, 12.0, &format!("{} z", with_commas(price))));
        }
        for l in &lines[..5] {
            ink(f, l);
        }
        lines
    }

    /// An item window in a picture at (x, y): its title (the piece), a description with its
    /// "Type" line, the options below in their boxes' column.
    fn item_window(f: &mut Rgba, x: u32, y: u32, title: &str, options: &[&str]) -> Vec<TextLine> {
        fill(f, x, y, 280, 330, [255, 255, 255]);
        let (fx, fy) = (x as f32, y as f32);
        let mut lines = vec![
            tl(fx + 100.0, fy + 10.0, 7.0 * title.len() as f32, 11.0, title),
            tl(fx + 104.0, fy + 33.0, 150.0, 13.0, "Ring awarded as"),
            tl(fx + 104.0, fy + 140.0, 94.0, 12.0, "Type : Accessory"),
            tl(fx + 104.0, fy + 176.0, 47.0, 13.0, "Weight : 10"),
        ];
        lines.extend(options.iter().enumerate().map(|(i, o)| tl(fx + 20.0, fy + 250.0 + 29.0 * i as f32, 7.0 * o.len() as f32, 10.0, o)));
        for l in &lines {
            ink(f, l);
        }
        lines
    }

    /// An enchantment's window at (x, y): its name over a description that says it once more.
    fn enchant_window(f: &mut Rgba, x: u32, y: u32, name: &str) -> Vec<TextLine> {
        fill(f, x, y, 280, 110, [255, 255, 255]);
        let lines = vec![tl(x as f32 + 90.0, y as f32 + 10.0, 50.0, 10.0, name), tl(x as f32 + 94.0, y as f32 + 32.0, 54.0, 10.0, &format!("{name}."))];
        for l in &lines {
            ink(f, l);
        }
        lines
    }

    /// The OCR for a picture: the lines of the window in each panel the watcher reads, in the
    /// panel's pixels (told apart by where it is).
    fn ocr_for(frame: &Rgba, windows: &[Vec<TextLine>]) -> impl FnMut(&Rgba) -> Option<Vec<TextLine>> {
        let areas: Vec<Rect> = with_flat_panels(frame).iter().filter_map(|p| read_area(frame, p)).collect();
        let reads: Vec<((u32, u32), Vec<TextLine>)> = areas
            .iter()
            .map(|a| {
                let inside = |l: &TextLine| l.x >= a.x as f32 && l.y >= a.y as f32 && l.x < (a.x + a.w) as f32 && l.y < (a.y + a.h) as f32;
                let lines = windows.iter().flatten().filter(|l| inside(l)).map(|l| TextLine { x: l.x - a.x as f32, y: l.y - a.y as f32, ..l.clone() }).collect();
                ((a.w, a.h), lines)
            })
            .collect();
        move |img: &Rgba| reads.iter().find(|(size, _)| *size == (img.w, img.h)).map(|(_, l)| l.clone()).or(Some(Vec::new()))
    }

    const RING: &str = "Subjugation Team's Ring [1]";

    fn rows() -> Vec<(&'static str, &'static str, u32, u64)> {
        vec![("Shop A", RING, 1, 500_000), ("Shop B", "Hydra Card", 2, 510_000), ("Shop C", RING, 1, 850_000), ("Shop D", "Hydra Card", 3, 510_000)]
    }

    fn watch() -> ShopWatch {
        // The drawn item windows have no slots: they go out with the window alone. The drawn
        // search has no tooltips of its rows.
        let mut w = ShopWatch { slots_off: true, tips_off: true, ..Default::default() };
        // A card is no equipment, nothing else is known.
        w.search.gear = Some(|item| item.ends_with(" Card").then_some(false));
        w
    }

    /// The Shop Search of a client in another language reads as the English one: a German
    /// client's "Shop-Suche" with its heads "Shop-Name", "Stk.", "Preis" and items by their
    /// German names, a French client's whose wider head "Nom du stand" stands 7 px further left
    /// (each head centred in its column, see `SEARCH_HEAD_WORDS`). A name cut in the client's
    /// language is the one item it starts.
    #[test]
    fn the_search_of_clients_in_other_languages() {
        let w = |t: &str| uifont::width(t).unwrap() as f32;
        for (title, shop_head, qty, price, items) in [
            ("Shop-Suche", "Shop-Name", "Stk.", "Preis", ["Hydra-Karte", "Roter Trank", "Nordfeld-Platinh..."]),
            ("Recherche de stand", "Nom du stand", "Qté.", "Prix", ["Carte d'Hydre", "Potion rouge", "Heaume de platine de Nor..."]),
        ] {
            let mut db = Prices::embedded();
            let mut f = world(900, 700);
            let rows = [("Shop B", items[0], 2, 510_000), ("Shop C", items[1], 30, 40), ("Shop D", items[2], 1, 4_999_999)];
            let mut lines = search_window(&mut f, 200, 150, &rows, None);
            lines[0].text = title.into();
            lines[1] = tl(200.0 + (w("Shop Name") - w(shop_head)) / 2.0, 150.0, w(shop_head), 13.0, shop_head);
            lines[3] = tl(460.0 + (w("Qty.") - w(qty)) / 2.0, 150.0, w(qty), 12.0, qty);
            lines[4] = tl(511.0 + (w("Price") - w(price)) / 2.0, 150.0, w(price), 10.0, price);
            let scan = parse_search(&lines, &mut db).expect(title);
            assert_eq!(scan.head, (200.0, 150.0), "{title}");
            let read: Vec<(&str, &str, u64, Option<u32>)> = scan.rows.iter().map(|r| (r.shop.as_str(), r.row.item.as_str(), r.row.price, r.row.amount)).collect();
            assert_eq!(read, [("Shop B", "Hydra Card", 510_000, Some(2)), ("Shop C", "Red Potion", 40, Some(30)), ("Shop D", "Nordfeld Platinum Helm", 4_999_999, Some(1))], "{title}");
            // The watcher hands the card and the potion on as offers of selling stores; the helm,
            // a piece of equipment, waits for its item window.
            // Its words keep a store beside it from taking its rows.
            assert!(search_word(title) && search_area(&lines).is_some(), "{title}");
            let mut ocr = ocr_for(&f, &[lines]);
            let mut wch = watch();
            wch.search.gear = Some(|item| if item.contains("Helm") { Some(true) } else { Some(false) });
            let a = wch.scan(&f, 10.0, &mut db, false, &mut ocr);
            let got: Vec<(StoreKind, &str, &str, u64)> = a.search.iter().map(|o| (o.kind, o.shop.as_str(), o.row.item.as_str(), o.row.price)).collect();
            assert_eq!(got, [(StoreKind::Vending, "Shop B", "Hydra Card", 510_000), (StoreKind::Vending, "Shop C", "Red Potion", 40)], "{title}");
        }
    }

    #[test]
    fn the_search_hands_on_what_needs_no_item_window() {
        let mut db = Prices::embedded();
        let mut f = world(900, 700);
        let lines = search_window(&mut f, 200, 150, &rows(), None);
        let mut ocr = ocr_for(&f, &[lines]);
        let mut w = watch();
        let a = w.scan(&f, 10.0, &mut db, false, &mut ocr);
        let got: Vec<(StoreKind, &str, &str, u64, Option<u32>)> = a.search.iter().map(|o| (o.kind, o.shop.as_str(), o.row.item.as_str(), o.row.price, o.row.amount)).collect();
        // The cards, each of its store; the rings wait for their item window.
        assert_eq!(got, [(StoreKind::Vending, "Shop B", "Hydra Card", 510_000, Some(2)), (StoreKind::Vending, "Shop D", "Hydra Card", 510_000, Some(3))]);
        assert!(a.rows.is_empty() && a.kind.is_none(), "no store's rows: {:?}", a.rows);
        assert!(a.notes.iter().any(|n| n.contains("2 Ausrüstung wartet")), "{:?}", a.notes);
        // Read again (it changed): nothing twice.
        fill(&mut f, 130, 420, 5, 5, [200, 200, 200]);
        let b = w.scan(&f, 12.0, &mut db, false, &mut ocr);
        assert!(b.read && b.search.is_empty(), "{:?}", b.search);
        // One row of the cards with the cursor over its item: that row not sure, the other store's
        // (its title read for sure, another one) goes out.
        let mut f = world(900, 700);
        let lines = search_window(&mut f, 200, 150, &rows(), None);
        fill(&mut f, 400, 150 + 15 + 25 * 3 + 5, 6, 10, [0, 0, 0]);
        let mut ocr = ocr_for(&f, &[lines]);
        let d = watch().scan(&f, 10.0, &mut db, false, &mut ocr);
        assert_eq!(d.search.iter().map(|o| o.shop.as_str()).collect::<Vec<_>>(), ["Shop B"]);
        assert!(d.notes.iter().any(|n| n.contains("1 nicht sicher (davon 0 der Ladentitel)")), "{:?}", d.notes);
        // The cursor over that row's title: which store that is, is not known; the same item at
        // the same price of the other store stays back too.
        let mut f = world(900, 700);
        let lines = search_window(&mut f, 200, 150, &rows(), None);
        fill(&mut f, 200, 150 + 15 + 25 * 3 + 8, 4, 8, [0, 0, 0]);
        let mut ocr = ocr_for(&f, &[lines]);
        let d = watch().scan(&f, 10.0, &mut db, false, &mut ocr);
        assert!(d.search.is_empty(), "{:?}", d.search);
        assert!(d.notes.iter().any(|n| n.contains("1 nicht sicher (davon 1 der Ladentitel)") && n.contains("1 zweimal")), "{:?}", d.notes);
        // Two rows of one title with the same item at the same price: a store lists a card once,
        // so two stores of that title, which the server would take for one; neither goes out.
        let mut twins = rows();
        twins[3].0 = "Shop B";
        let mut f = world(900, 700);
        let lines = search_window(&mut f, 200, 150, &twins, None);
        let mut ocr = ocr_for(&f, &[lines]);
        let t = watch().scan(&f, 10.0, &mut db, false, &mut ocr);
        assert!(t.search.is_empty(), "{:?}", t.search);
        assert!(t.notes.iter().any(|n| n.contains("2 zweimal")), "{:?}", t.notes);
        // At another price they are two offers of that store.
        twins[3].3 = 520_000;
        let mut f = world(900, 700);
        let lines = search_window(&mut f, 200, 150, &twins, None);
        let mut ocr = ocr_for(&f, &[lines]);
        let t = watch().scan(&f, 10.0, &mut db, false, &mut ocr);
        let got: Vec<(&str, u64, Option<u32>)> = t.search.iter().map(|o| (o.shop.as_str(), o.row.price, o.row.amount)).collect();
        assert_eq!(got, [("Shop B", 510_000, Some(2)), ("Shop B", 520_000, Some(3))]);
        // Gear never stacks: rows of a piece that needs no item window alike under one title are
        // pieces of that store, one offer with their number ("Subjugation Team's Armor [1]" cut
        // where the item's name ends, three at 150,000 z under one title, 17.10.2026 14:51).
        let armor = "Subjugation Team's Armor...";
        let pieces = [("Shop A", armor, 1, 150_000), ("Shop A", armor, 1, 150_000), ("Shop A", armor, 1, 150_000), ("Shop B", "Hydra Card", 2, 510_000)];
        let mut f = world(900, 700);
        let lines = search_window(&mut f, 200, 150, &pieces, None);
        let mut ocr = ocr_for(&f, &[lines]);
        let g = watch().scan(&f, 10.0, &mut db, false, &mut ocr);
        let got: Vec<(&str, &str, u64, Option<u32>)> = g.search.iter().map(|o| (o.shop.as_str(), o.row.item.as_str(), o.row.price, o.row.amount)).collect();
        assert_eq!(got, [("Shop A", "Subjugation Team's Armor", 150_000, Some(3)), ("Shop B", "Hydra Card", 510_000, Some(2))]);
        // Without its radio buttons it is not known what it lists: nothing goes out.
        let mut f = world(900, 700);
        let lines = search_window(&mut f, 200, 150, &rows(), None);
        fill(&mut f, 130, 100, 60, 20, [255, 255, 255]);
        let mut ocr = ocr_for(&f, &[lines]);
        let c = watch().scan(&f, 10.0, &mut db, false, &mut ocr);
        assert!(c.search.is_empty(), "{:?}", c.search);
    }

    #[test]
    fn a_ring_goes_out_with_the_item_window_of_its_row() {
        let mut db = Prices::embedded();
        let mut f = world(1000, 760);
        let search = search_window(&mut f, 200, 150, &rows(), Some(2));
        let mut w = watch();
        let mut ocr = ocr_for(&f, std::slice::from_ref(&search));
        let a = w.scan(&f, 10.0, &mut db, false, &mut ocr);
        assert_eq!(a.search.len(), 2, "the cards only: {:?}", a.search);
        // The item window of the picked ring opens beside it, an enchantment's window after it.
        let item = item_window(&mut f, 640, 120, "Subjugation Team's Ring", &["MDEF +2"]);
        let mut ocr = ocr_for(&f, &[search.clone(), item.clone()]);
        let b = w.scan(&f, 11.0, &mut db, false, &mut ocr);
        let got: Vec<(&str, &str, u64, &Vec<String>)> = b.search.iter().map(|o| (o.shop.as_str(), o.row.item.as_str(), o.row.price, &o.row.affixes)).collect();
        assert_eq!(got, [("Shop C", "Subjugation Team's Ring", 850_000, &vec!["MDEF +2".to_string()])]);
        let ench = enchant_window(&mut f, 640, 520, "DEF +15");
        let mut ocr = ocr_for(&f, &[search.clone(), item.clone(), ench]);
        let c = w.scan(&f, 12.0, &mut db, false, &mut ocr);
        assert_eq!(c.search.len(), 1, "{:?}", c.search);
        assert_eq!(c.search[0].row.affixes, ["MDEF +2", "DEF +15"]);
        // The enchantment apart from the window's option: "DEF +15" is also an option's name.
        assert_eq!(c.search[0].row.enchants, Some(vec!["DEF +15".to_string()]));
        assert_eq!((c.search[0].shop.as_str(), c.search[0].row.price), ("Shop C", 850_000));
        // Nothing more without anything new.
        let d = w.scan(&f, 13.0, &mut db, false, &mut ocr);
        assert!(d.search.is_empty(), "{:?}", d.search);
        // Another ring picked, the item window as it was, another enchantment's window: it is no
        // longer that piece's for sure, and the item window is not the new row's.
        let mut g = world(1000, 760);
        let search = search_window(&mut g, 200, 150, &rows(), Some(0));
        let item = item_window(&mut g, 640, 120, "Subjugation Team's Ring", &["MDEF +2"]);
        let ench = enchant_window(&mut g, 640, 520, "DEF +20");
        let mut ocr = ocr_for(&g, &[search, item, ench]);
        for k in 0..3 {
            let e = w.scan(&g, 14.0 + k as f64, &mut db, false, &mut ocr);
            assert!(e.search.is_empty(), "{:?}", e.search);
        }
    }

    /// The click on a row leaves the mouse on it, and the game's tooltip of the row under the mouse
    /// covers the row's item (Jaypie's ten Hill Patrol Boots and Guard's Boots, 17.10.2026 12:09:
    /// no item window went with a row). The row is the one the read before showed there; not on
    /// another page.
    #[test]
    fn a_ring_under_the_tooltip_goes_out_with_its_item_window() {
        let mut db = Prices::embedded();
        let mut f = world(1000, 760);
        let search = search_window(&mut f, 200, 150, &rows(), None);
        let mut w = watch();
        let mut ocr = ocr_for(&f, std::slice::from_ref(&search));
        assert_eq!(w.scan(&f, 10.0, &mut db, false, &mut ocr).search.len(), 2, "the cards");
        // Shop C's ring clicked: picked, the tooltip over its item, its item window beside.
        let clicked = |rows: &[(&'static str, &'static str, u32, u64)], option: &str| {
            let mut g = world(1000, 760);
            let mut search = search_window(&mut g, 200, 150, rows, Some(2));
            // The tooltip: a see-through black box over the item, the OCR's line of its text
            // starting where the box does, not where the row's item starts.
            let top = 150 + 15 + 25 * 2;
            fill(&mut g, 300, top + 4, 150, 17, [97, 104, 120]);
            for l in search.iter_mut().filter(|l| l.x == 292.0 && l.y == (top + 7) as f32) {
                l.x = 306.0;
            }
            let item = item_window(&mut g, 640, 120, "Subjugation Team's Ring", &[option]);
            (g, search, item)
        };
        let (g, search, item) = clicked(&rows(), "MDEF +2");
        let mut ocr = ocr_for(&g, &[search, item]);
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        for k in 0..3 {
            let o = w.scan(&g, 11.0 + k as f64, &mut db, false, &mut ocr);
            out.extend(o.search);
            notes.extend(o.notes);
        }
        let got: Vec<(&str, &str, u64, &Vec<String>)> = out.iter().map(|o| (o.shop.as_str(), o.row.item.as_str(), o.row.price, &o.row.affixes)).collect();
        assert_eq!(got, [("Shop C", "Subjugation Team's Ring", 850_000, &vec!["MDEF +2".to_string()])], "{notes:#?}");
        assert!(notes.iter().any(|n| n.contains("1 verdeckte Zeilen vom Lesen davor, markiert: Shop C")), "{notes:#?}");
        // The next page (other rows where the first showed its own), its third row clicked so:
        // which ring that is, is not known.
        let next = vec![("Shop E", "Hydra Card", 1, 400_000), ("Shop F", RING, 1, 900_000), ("Shop G", RING, 1, 950_000), ("Shop H", "Hydra Card", 1, 420_000)];
        let (g, search, item) = clicked(&next, "MDEF +5");
        let mut ocr = ocr_for(&g, &[search, item]);
        let mut out = Vec::new();
        for k in 0..3 {
            out.extend(w.scan(&g, 20.0 + k as f64, &mut db, false, &mut ocr).search);
        }
        assert!(!out.iter().any(|o| o.row.item.contains("Ring")), "{out:?}");
    }

    /// Jaypie's clicks (17.10.2026 14:42:58): the cursor and the tooltip over the rows in every read
    /// from the click to the item window, no row read for sure then, and the mouse moving on, so
    /// the search never looked as read when the item window was. The page stays known by its prices,
    /// the picked row by its light blue and its price in the picture of the moment.
    #[test]
    fn a_ring_goes_out_while_the_mouse_moves_over_the_search() {
        let mut db = Prices::embedded();
        let mut f = world(1000, 760);
        let search = search_window(&mut f, 200, 150, &rows(), None);
        let mut w = watch();
        let mut ocr = ocr_for(&f, std::slice::from_ref(&search));
        assert_eq!(w.scan(&f, 10.0, &mut db, false, &mut ocr).search.len(), 2, "the cards");
        // The cursor over every row's title (the mouse at `x`), row `picked` on light blue.
        let clicked = |rows: &[(&'static str, &'static str, u32, u64)], picked: usize, x: u32, item: Option<&str>| {
            let mut g = world(1000, 760);
            let search = search_window(&mut g, 200, 150, rows, Some(picked));
            for k in 0..rows.len() as u32 {
                fill(&mut g, x, 150 + 15 + 25 * k + 8, 4, 8, [0, 0, 0]);
            }
            let mut windows = vec![search];
            if let Some(option) = item {
                windows.push(item_window(&mut g, 640, 120, "Subjugation Team's Ring", &[option]));
            }
            (g, windows)
        };
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        let (g, windows) = clicked(&rows(), 2, 200, None);
        let mut ocr = ocr_for(&g, &windows);
        let o = w.scan(&g, 11.0, &mut db, false, &mut ocr);
        assert!(o.notes.iter().any(|n| n.contains("0 nicht sicher") && n.contains("verdeckte Zeilen vom Lesen davor, markiert: Shop C")), "{:#?}", o.notes);
        for (k, x) in [204, 208, 212, 216].into_iter().enumerate() {
            let (g, windows) = clicked(&rows(), 2, x, Some("MDEF +2"));
            let mut ocr = ocr_for(&g, &windows);
            let o = w.scan(&g, 12.0 + k as f64, &mut db, false, &mut ocr);
            out.extend(o.search);
            notes.extend(o.notes);
        }
        let got: Vec<(&str, &str, u64, &Vec<String>)> = out.iter().map(|o| (o.shop.as_str(), o.row.item.as_str(), o.row.price, &o.row.affixes)).collect();
        assert_eq!(got, [("Shop C", "Subjugation Team's Ring", 850_000, &vec!["MDEF +2".to_string()])], "{notes:#?}");
        // The next page at the same place, its prices others: the rows before are not its rows,
        // and its picked ring under the cursor is not known.
        let next = vec![("Shop E", "Hydra Card", 1, 400_000), ("Shop F", RING, 1, 900_000), ("Shop G", RING, 1, 950_000), ("Shop H", "Hydra Card", 1, 420_000)];
        let mut out = Vec::new();
        for (k, x) in [200, 204, 208, 212].into_iter().enumerate() {
            let (g, windows) = clicked(&next, 2, x, Some("MDEF +5"));
            let mut ocr = ocr_for(&g, &windows);
            out.extend(w.scan(&g, 30.0 + k as f64, &mut db, false, &mut ocr).search);
        }
        assert!(!out.iter().any(|o| o.row.item.contains("Ring")), "{out:?}");
    }

    /// The tooltip lay over the clicked row's item from the moment its page showed (Jaypie's
    /// "Nordfeld and stuff", 17.10.2026 12:09:06): no read showed its item. Its store, amount and
    /// price stand beside the tooltip; the item window opened from it names the item, where the
    /// row's picture is that item's. Another item's picture tells nothing. With the client's
    /// data.grf on this PC only.
    #[test]
    fn a_ring_covered_from_the_start_goes_with_its_item_window_by_its_picture() {
        let Some(icon) = crate::itemicons::get_now("Subjugation Team's Ring") else {
            eprintln!("kein data.grf des Clients: Test übersprungen");
            return;
        };
        let armor = crate::itemicons::get_now("Subjugation Team's Armor").unwrap();
        let mut db = Prices::embedded();
        let clicked = |picture: &crate::itemicons::Icon| {
            let mut g = world(1000, 760);
            let mut search = search_window(&mut g, 200, 150, &rows(), Some(2));
            let top = 150 + 15 + 25 * 2;
            for y in 0..picture.h {
                for x in 0..picture.w {
                    let p = &picture.rgba[((y * picture.w + x) * 4) as usize..][..4];
                    if p[3] > 0 {
                        let c = [crate::itemicons::drawn(p[0]), crate::itemicons::drawn(p[1]), crate::itemicons::drawn(p[2])];
                        fill(&mut g, 200 - 60 + x, top + y, 1, 1, c);
                    }
                }
            }
            fill(&mut g, 300, top + 4, 150, 17, [97, 104, 120]);
            for l in search.iter_mut().filter(|l| l.x == 292.0 && l.y == (top + 7) as f32) {
                l.x = 306.0;
            }
            let item = item_window(&mut g, 640, 120, "Subjugation Team's Ring", &["MDEF +2"]);
            (g, search, item)
        };
        let (g, search, item) = clicked(&icon);
        let mut w = watch();
        let mut ocr = ocr_for(&g, &[search, item]);
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        for k in 0..3 {
            let o = w.scan(&g, 10.0 + k as f64, &mut db, false, &mut ocr);
            out.extend(o.search);
            notes.extend(o.notes);
        }
        let rings: Vec<(&str, &str, u64, Option<u32>, &Vec<String>)> = out.iter().filter(|o| o.row.item.contains("Ring")).map(|o| (o.shop.as_str(), o.row.item.as_str(), o.row.price, o.row.amount, &o.row.affixes)).collect();
        assert_eq!(rings, [("Shop C", "Subjugation Team's Ring", 850_000, Some(1), &vec!["MDEF +2".to_string()])], "{notes:#?}");
        assert!(notes.iter().any(|n| n.starts_with("Shop-Suche: markierte Zeile unter dem Hinweis der Maus")), "{notes:#?}");
        // The row's picture shows another item: not that row's window for sure.
        let (g, search, item) = clicked(&armor);
        let mut w = watch();
        let mut ocr = ocr_for(&g, &[search, item]);
        let mut out = Vec::new();
        for k in 0..3 {
            out.extend(w.scan(&g, 10.0 + k as f64, &mut db, false, &mut ocr).search);
        }
        assert!(!out.iter().any(|o| o.row.item.contains("Ring")), "{out:?}");
    }

    /// The row clicked is read picked and sure; its item window opens; from then on the game's
    /// tooltip of the row under the mouse lies over it, and no read shows which row is picked
    /// (Jaypie's Archeologist's Shoes of "Craporium: Card..." for 320.000 z, 17.10.2026 12:26:35).
    /// The window goes with the row picked when it showed first.
    #[test]
    fn an_item_window_goes_with_the_row_picked_when_it_showed_first() {
        let mut db = Prices::embedded();
        let mut w = watch();
        // Shop C's ring clicked, nothing over it yet: read, picked and sure.
        let mut a = world(1000, 760);
        let search = search_window(&mut a, 200, 150, &rows(), Some(2));
        let mut ocr = ocr_for(&a, std::slice::from_ref(&search));
        let first = w.scan(&a, 10.0, &mut db, false, &mut ocr);
        assert!(first.notes.iter().any(|n| n.contains("markiert: Shop C")), "{:#?}", first.notes);
        // Its item window opens, the cursor moved in the search (it changed): the row picked then
        // is told by its light blue.
        let shown = |cover: bool| {
            let mut g = world(1000, 760);
            let mut search = search_window(&mut g, 200, 150, &rows(), Some(2));
            fill(&mut g, 500, 150 + 15 + 25 * 3 + 20, 6, 3, [0, 0, 0]);
            if cover {
                // The tooltip over the whole row: no light blue, no item, no title, no price read.
                let top = 150 + 15 + 25 * 2;
                fill(&mut g, 200 - 22, top + 1, 386, 24, [97, 104, 120]);
                search.retain(|l| l.y != (top + 7) as f32);
            }
            let item = item_window(&mut g, 640, 120, "Subjugation Team's Ring", &["MDEF +2"]);
            (g, search, item)
        };
        let (b, search, item) = shown(false);
        let mut ocr = ocr_for(&b, &[search, item]);
        let window = w.scan(&b, 11.0, &mut db, false, &mut ocr);
        let (c, search, item) = shown(true);
        let mut ocr = ocr_for(&c, &[search, item]);
        let (mut out, mut notes) = (window.search, window.notes);
        for k in 0..3 {
            let o = w.scan(&c, 12.0 + k as f64, &mut db, false, &mut ocr);
            out.extend(o.search);
            notes.extend(o.notes);
        }
        let rings: Vec<(&str, &str, u64, &Vec<String>)> = out.iter().filter(|o| o.row.item.contains("Ring")).map(|o| (o.shop.as_str(), o.row.item.as_str(), o.row.price, &o.row.affixes)).collect();
        assert_eq!(rings, [("Shop C", "Subjugation Team's Ring", 850_000, &vec!["MDEF +2".to_string()])], "{notes:#?}");
    }

    /// The mouse rests on the row just clicked, over its item's name: the row is read and picked,
    /// but its pixels do not confirm it (Jaypie's "B> +9 Hood/M... | Nordium Plate" for 4.000.000 z,
    /// 17.10.2026 13:00:21, and most item windows he opened from the search that day went with no
    /// row). Its store's title and price are read from the pixels, its picture is the window's
    /// item: the window goes with it, under the window's item. Another item's picture tells
    /// nothing. With the client's data.grf on this PC only.
    #[test]
    fn a_ring_under_the_cursor_goes_with_its_item_window_by_its_picture() {
        let Some(icon) = crate::itemicons::get_now("Subjugation Team's Ring") else {
            eprintln!("kein data.grf des Clients: Test übersprungen");
            return;
        };
        let armor = crate::itemicons::get_now("Subjugation Team's Armor").unwrap();
        let mut db = Prices::embedded();
        let clicked = |picture: &crate::itemicons::Icon| {
            let mut g = world(1000, 760);
            let search = search_window(&mut g, 200, 150, &rows(), Some(2));
            let top = 150 + 15 + 25 * 2;
            for y in 0..picture.h {
                for x in 0..picture.w {
                    let p = &picture.rgba[((y * picture.w + x) * 4) as usize..][..4];
                    if p[3] > 0 {
                        let c = [crate::itemicons::drawn(p[0]), crate::itemicons::drawn(p[1]), crate::itemicons::drawn(p[2])];
                        fill(&mut g, 200 - 60 + x, top + y, 1, 1, c);
                    }
                }
            }
            // The cursor's dark edge over the item's name, reaching above the OCR's line of it.
            fill(&mut g, 350, top + 3, 4, 1, [0, 0, 0]);
            fill(&mut g, 350, top + 4, 1, 12, [0, 0, 0]);
            let item = item_window(&mut g, 640, 120, "Subjugation Team's Ring", &["MDEF +2"]);
            (g, search, item)
        };
        let (g, search, item) = clicked(&icon);
        let mut w = watch();
        let mut ocr = ocr_for(&g, &[search, item]);
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        for k in 0..3 {
            let o = w.scan(&g, 10.0 + k as f64, &mut db, false, &mut ocr);
            out.extend(o.search);
            notes.extend(o.notes);
        }
        assert!(notes.iter().any(|n| n.contains("1 nicht sicher") && n.contains("markiert: Shop C")), "the row is picked, not confirmed: {notes:#?}");
        let rings: Vec<(&str, &str, u64, Option<u32>, &Vec<String>)> = out.iter().filter(|o| o.row.item.contains("Ring")).map(|o| (o.shop.as_str(), o.row.item.as_str(), o.row.price, o.row.amount, &o.row.affixes)).collect();
        assert_eq!(rings, [("Shop C", "Subjugation Team's Ring", 850_000, Some(1), &vec!["MDEF +2".to_string()])], "{notes:#?}");
        // The row's picture shows another item: not that row's window for sure.
        let (g, search, item) = clicked(&armor);
        let mut w = watch();
        let mut ocr = ocr_for(&g, &[search, item]);
        let mut out = Vec::new();
        for k in 0..3 {
            out.extend(w.scan(&g, 10.0 + k as f64, &mut db, false, &mut ocr).search);
        }
        assert!(!out.iter().any(|o| o.row.item.contains("Ring")), "{out:?}");
    }

    #[test]
    fn an_enchantment_window_left_open_is_not_the_next_rows_piece() {
        let mut db = Prices::embedded();
        // Row 2's ring with its item window, then an enchantment's window opened from it.
        let mut f = world(1000, 760);
        let search = search_window(&mut f, 200, 150, &rows(), Some(2));
        let item = item_window(&mut f, 640, 120, "Subjugation Team's Ring", &["MDEF +2"]);
        let mut w = watch();
        let mut out = Vec::new();
        let mut ocr = ocr_for(&f, &[search.clone(), item.clone()]);
        for k in 0..2 {
            out.extend(w.scan(&f, 10.0 + k as f64, &mut db, false, &mut ocr).search);
        }
        let ench = enchant_window(&mut f, 640, 520, "DEF +15");
        let mut ocr = ocr_for(&f, &[search, item, ench.clone()]);
        out.extend(w.scan(&f, 12.0, &mut db, false, &mut ocr).search);
        let last = out.iter().rev().find(|o| o.row.item.contains("Ring")).unwrap();
        assert_eq!((last.shop.as_str(), &last.row.affixes), ("Shop C", &vec!["MDEF +2".to_string(), "DEF +15".to_string()]));
        // Row 0's ring picked, its own item window in the same place; the enchantment's window
        // stays open: row 0's ring goes out with its own options only.
        let mut g = world(1000, 760);
        let search = search_window(&mut g, 200, 150, &rows(), Some(0));
        let item = item_window(&mut g, 640, 120, "Subjugation Team's Ring", &["MDEF +12"]);
        let ench = enchant_window(&mut g, 640, 520, "DEF +15");
        let mut ocr = ocr_for(&g, &[search.clone(), item.clone(), ench.clone()]);
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        for k in 0..4 {
            let o = w.scan(&g, 20.0 + k as f64, &mut db, false, &mut ocr);
            out.extend(o.search);
            notes.extend(o.notes);
        }
        // A cursor crossing the enchantment's window, read again then.
        fill(&mut g, 700, 560, 8, 12, [0, 0, 0]);
        let mut ocr = ocr_for(&g, &[search, item, ench]);
        for k in 0..4 {
            let o = w.scan(&g, 40.0 + k as f64, &mut db, false, &mut ocr);
            out.extend(o.search);
            notes.extend(o.notes);
        }
        let rings: Vec<(&str, &Vec<String>)> = out.iter().filter(|o| o.row.item.contains("Ring")).map(|o| (o.shop.as_str(), &o.row.affixes)).collect();
        assert_eq!(rings, [("Shop A", &vec!["MDEF +12".to_string()])], "{notes:#?}");
        assert!(notes.iter().any(|n| n.contains("DEF +15, war schon offen")), "{notes:#?}");
    }

    #[test]
    fn an_enchantment_window_open_on_the_first_look_is_no_pieces() {
        let mut db = Prices::embedded();
        // The search, the picked ring's item window and an enchantment's window, all there when
        // the tracker looks first: where the enchantment's window came from is not known.
        let mut f = world(1000, 760);
        let windows = [search_window(&mut f, 200, 150, &rows(), Some(2)), item_window(&mut f, 640, 120, "Subjugation Team's Ring", &["MDEF +2"]), enchant_window(&mut f, 640, 520, "DEF +15")];
        // Read one window a scan, as the tracker does; then and again a cursor crossing the
        // enchantment's window (read again once its look is old).
        for crossing in [false, true] {
            let mut g = f.clone();
            let mut ocr = ocr_for(&g, &windows);
            let mut w = watch();
            let (mut out, mut notes) = (Vec::new(), Vec::new());
            for k in 0..10 {
                if crossing && k % 3 == 2 {
                    fill(&mut g, 690 + 3 * k, 560, 6, 10, [0, 0, 0]);
                }
                let o = w.scan(&g, 10.0 + 7.0 * k as f64, &mut db, false, &mut ocr);
                out.extend(o.search);
                notes.extend(o.notes);
            }
            let rings: Vec<(&str, &Vec<String>)> = out.iter().filter(|o| o.row.item.contains("Ring")).map(|o| (o.shop.as_str(), &o.row.affixes)).collect();
            assert_eq!(rings, [("Shop C", &vec!["MDEF +2".to_string()])], "{notes:#?}");
        }
    }

    #[test]
    fn an_item_window_left_open_is_not_the_next_rows() {
        let mut db = Prices::embedded();
        // The item window of the ring of row 0 shows first while row 0 is picked.
        let mut f = world(1000, 760);
        let search = search_window(&mut f, 200, 150, &rows(), Some(0));
        let item = item_window(&mut f, 640, 120, "Subjugation Team's Ring", &["MDEF +2"]);
        let mut ocr = ocr_for(&f, &[search.clone(), item.clone()]);
        let mut w = watch();
        let mut out = Vec::new();
        for k in 0..3 {
            out.extend(w.scan(&f, 10.0 + k as f64, &mut db, false, &mut ocr).search);
        }
        let rings: Vec<(&str, u64)> = out.iter().filter(|o| o.row.item.contains("Ring")).map(|o| (o.shop.as_str(), o.row.price)).collect();
        assert_eq!(rings, [("Shop A", 500_000)]);
        // Then row 2 is picked, another ring; the same item window stays open: not row 2's.
        let mut g = world(1000, 760);
        let search = search_window(&mut g, 200, 150, &rows(), Some(2));
        let item = item_window(&mut g, 640, 120, "Subjugation Team's Ring", &["MDEF +2"]);
        let mut ocr = ocr_for(&g, &[search, item]);
        for k in 0..3 {
            let o = w.scan(&g, 20.0 + k as f64, &mut db, false, &mut ocr);
            assert!(!o.search.iter().any(|o| o.row.item.contains("Ring")), "{:?}", o.search);
        }
        // An item window of another piece than the picked row's: nothing either.
        let mut h = world(1000, 760);
        let search = search_window(&mut h, 200, 150, &rows(), Some(2));
        let item = item_window(&mut h, 640, 120, "+7 Subjugation Team's Ring", &["MDEF +2"]);
        let mut ocr = ocr_for(&h, &[search, item]);
        let mut w = watch();
        for k in 0..3 {
            let o = w.scan(&h, 30.0 + k as f64, &mut db, false, &mut ocr);
            assert!(!o.search.iter().any(|o| o.row.item.contains("Ring")), "{:?}", o.search);
        }
    }

    /// Scans of the search with row `picked` on light blue and, with `window`, a ring's item
    /// window without options beside it, from `at` on, 0.3 s apart: the rings handed on (store and
    /// price) and the notes.
    fn ring_scans(w: &mut ShopWatch, db: &mut Prices, picked: usize, window: bool, at: f64, scans: usize) -> (Vec<(String, u64)>, Vec<String>) {
        let mut f = world(1000, 760);
        let mut windows = vec![search_window(&mut f, 200, 150, &rows(), Some(picked))];
        if window {
            windows.push(item_window(&mut f, 640, 120, "Subjugation Team's Ring", &[]));
        }
        let mut ocr = ocr_for(&f, &windows);
        let (mut rings, mut notes) = (Vec::new(), Vec::new());
        for k in 0..scans {
            let o = w.scan(&f, at + 0.3 * k as f64, db, false, &mut ocr);
            rings.extend(o.search.into_iter().filter(|o| o.row.item.contains("Ring")).map(|o| (o.shop, o.row.price)));
            notes.extend(o.notes);
        }
        (rings, notes)
    }

    /// Rings without options look alike in their item windows. A click on a row opens its window
    /// (or closes the one open): one closed and opened again from another row is that row's
    /// (Subjugation Team's Rings of the search, 17.10.2026 22:47–22:50: every window went with the
    /// row picked when the first ring's showed, none of the next twenty went out).
    #[test]
    fn rings_alike_opened_one_after_the_other_go_with_their_rows() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let ring = |shop: &str, price: u64| (shop.to_string(), price);
        let (a, _) = ring_scans(&mut w, &mut db, 0, false, 10.0, 2);
        assert!(a.is_empty(), "{a:?}");
        let (b, notes) = ring_scans(&mut w, &mut db, 0, true, 11.0, 3);
        assert_eq!(b, [ring("Shop A", 500_000)], "{notes:#?}");
        // Closed, the mouse down to Shop C's ring, clicked: its window, alike in every pixel.
        let (c, _) = ring_scans(&mut w, &mut db, 0, false, 12.0, 2);
        let (d, _) = ring_scans(&mut w, &mut db, 2, false, 13.0, 2);
        let (e, notes) = ring_scans(&mut w, &mut db, 2, true, 14.0, 3);
        assert!(c.is_empty() && d.is_empty(), "{c:?} {d:?}");
        assert_eq!(e, [ring("Shop C", 850_000)], "{notes:#?}");
        // Back to Shop A's: nothing twice.
        let (f, _) = ring_scans(&mut w, &mut db, 2, false, 15.0, 2);
        let (g, _) = ring_scans(&mut w, &mut db, 0, false, 16.0, 2);
        let (h, notes) = ring_scans(&mut w, &mut db, 0, true, 17.0, 3);
        assert!(f.is_empty() && g.is_empty() && h.is_empty(), "{f:?} {g:?} {h:?} {notes:#?}");
    }

    /// The window opens at the click, and the mouse moves on: where the light blue was on another
    /// row in the scan before the window showed, the window may be that row's (17.10.2026
    /// 22:48:28: "15 flee boots a..." clicked, its ring's window showed with HighEquip on light
    /// blue, the mouse on its way down to the slots). It goes with no row, also later; opened
    /// again with the mouse resting on the row, it is that row's.
    #[test]
    fn a_ring_window_opened_while_the_mouse_moved_goes_with_no_row() {
        let mut db = Prices::embedded();
        let mut w = watch();
        let (a, _) = ring_scans(&mut w, &mut db, 0, false, 10.0, 2);
        let (b, notes) = ring_scans(&mut w, &mut db, 2, true, 11.0, 4);
        assert!(a.is_empty() && b.is_empty(), "{a:?} {b:?} {notes:#?}");
        assert!(notes.iter().any(|n| n.contains("kam auf, als die Maus von Shop A für 500.000 z zu Shop C für 850.000 z ging: Zeile nicht sicher")), "{notes:#?}");
        let (c, _) = ring_scans(&mut w, &mut db, 2, false, 12.0, 3);
        let (d, notes) = ring_scans(&mut w, &mut db, 2, true, 13.0, 3);
        assert!(c.is_empty(), "{c:?}");
        assert_eq!(d, [("Shop C".to_string(), 850_000)], "{notes:#?}");
    }

    /// The Shop Search windows of a market walk (`market/X_panel.png`), read as the watcher reads
    /// them (`read_window`, the Windows OCR, the titles and names from the pixels), against their
    /// checked truth (`X_truth.json`): no row read wrong, by the lines alone or confirmed by the
    /// pixels; the radio buttons say vending shops; the light blue is the picked row.
    #[cfg(windows)]
    #[test]
    fn the_shop_searches_of_a_market_walk() {
        crate::skip_without_fixtures!();
        let Some(mut ocr) = windows_ocr() else {
            eprintln!("übersprungen: keine Windows-OCR");
            return;
        };
        let dir = crate::testdata::path().join("market");
        let mut db = Prices::embedded();
        let (mut windows, mut want, mut read, mut sure) = (0, 0, 0, 0);
        let (mut titled, mut pixels, mut titles_known, mut titles_right) = (0, 0, 0, 0);
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix("_truth.json") else { continue };
            let truth: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(entry.path()).unwrap()).unwrap();
            let Some(win) = truth["windows"].as_array().unwrap().iter().find(|w| w["kind"] == "shop_search" && !w["rows"].as_array().unwrap().is_empty()) else { continue };
            windows += 1;
            let crop = crate::imageops::load_png_rgba(&dir.join(format!("{stem}_panel.png"))).unwrap();
            let WindowRead { lines, prices, .. } = read_window(&crop, &mut Prices::embedded(), &mut ocr).unwrap();
            let scan = parse_search_pictured(&crop, &lines, &mut db).unwrap_or_else(|| panic!("{stem}: no search read"));
            let truth_rows = win["rows"].as_array().unwrap();
            want += truth_rows.len();
            let fold_name = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
            for r in &scan.rows {
                read += 1;
                let (refine, base) = split_refine(&r.row.item);
                let t = &truth_rows[r.index];
                let cards: Vec<String> = t["cards"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string()).collect();
                assert_eq!(
                    (refine.unwrap_or(0) as u64, fold_name(base), r.row.price, r.row.amount.map(u64::from), &r.row.cards),
                    (t["refine"].as_u64().unwrap(), fold_name(t["base_item"].as_str().unwrap()), t["price"].as_u64().unwrap(), t["amount"].as_u64(), &cards),
                    "{stem} row {}",
                    r.index
                );
                sure += search_row_sure(&crop, &lines, &scan, r, &prices) as usize;
                // The store's title, where the truth has it (a title covered by a tooltip has
                // none): one from the pixels, or one they confirm, is the one the window shows.
                let shown = t["shop_name"].as_str().unwrap_or_default();
                titles_known += !shown.is_empty() as usize;
                titles_right += (r.shop == shown) as usize;
                pixels += r.titled as usize;
                if search_shop_sure(&crop, &scan, r) {
                    titled += 1;
                    assert_eq!(r.shop, shown, "{stem} row {}: the title {}", r.index, if r.titled { "from the pixels" } else { "confirmed by the pixels" });
                }
            }
            assert_eq!(search_kind(&crop, scan.head), Some(StoreKind::Vending), "{stem}");
            let picked = truth_rows.iter().position(|r| r["picked"] == true);
            if picked.is_some() {
                assert_eq!(search_picked(&crop, scan.head), picked, "{stem}");
            }
        }
        eprintln!("{windows} Shop-Suche-Fenster, {want} Zeilen: {read} gelesen, {sure} von den Pixeln bestätigt; Ladentitel: {titles_right} so gelesen, wie sie dastehen, {pixels} aus den Pixeln, {titled} sicher ({titles_known} Zeilen mit Titel in der Wahrheit)");
        // 2891 and 180132 show no rows (too many results); more captures may come. The pixels
        // read 94 rows with 90 titles from the pixels in a run; the OCR varies a little run by run.
        assert!(windows >= 14, "{windows}");
        assert!(read >= 85 && sure >= 80 && pixels >= 80 && titled >= 80, "{read} read, {sure} sure, {pixels} titles from the pixels, {titled} titles sure");
    }

    /// The Shop Search in the classic look (install a25c7b1b, 17.10.2026, "Sell" set): light
    /// radio rings with a blue dot. Not one of its 62 searches went out ("Art nicht erkannt").
    #[cfg(windows)]
    #[test]
    fn the_shop_search_of_the_classic_look_says_what_it_lists() {
        crate::skip_without_fixtures!();
        let Some(mut ocr) = windows_ocr() else {
            eprintln!("übersprungen: keine Windows-OCR");
            return;
        };
        let crop = crate::imageops::load_png_rgba(&crate::testdata::path().join("market").join("klassisch_suche_1017-1055395.png")).unwrap();
        let mut db = Prices::embedded();
        let WindowRead { lines, .. } = read_window(&crop, &mut Prices::embedded(), &mut ocr).unwrap();
        let scan = parse_search_pictured(&crop, &lines, &mut db).expect("Shop-Suche gelesen");
        // 10 rows, the last ones under the cursor and its tooltip (live: 6 read, 4 unreadable).
        assert!(scan.rows.len() >= 6, "{}", scan.rows.len());
        assert_eq!(search_kind(&crop, scan.head), Some(StoreKind::Vending));
    }

    /// The OCR glued the price, garbled past its digits, to the name of the row (Petrov,
    /// 16.10.2026 1014444: "Nordfeld Soldier's Arm agg,ggg Z" for 399,999 z): the name stays, the
    /// price comes from the pixels. Three of the store's nine rows went missing before.
    #[test]
    fn a_price_garbled_onto_the_name_leaves_the_name() {
        let mut lines = vec![
            TextLine { text: "Nordfeld Soldier's Arm agg,ggg Z".into(), x: 76.0, y: 105.0, w: 186.0, h: 16.0 },
            TextLine { text: "or".into(), x: 76.0, y: 121.0, w: 11.0, h: 8.0 },
        ];
        with_pixel_prices(&mut lines, &[PriceCell { rect: Rect { x: 205, y: 109, w: 56, h: 11 }, value: 399_999 }]);
        assert_eq!(lines[0].text, "Nordfeld Soldier's Arm");
        assert!(lines.iter().any(|l| l.text == "399,999 z"), "{lines:?}");
        for w in ["agg,ggg", "lg,ggg", "129,ggg", "agg,gggZ"] {
            assert!(garbled_price(w), "{w}");
        }
        for w in ["Armor", "Soldier's", "Lv.1", "+7", "(Fire)", "a,b"] {
            assert!(!garbled_price(w), "{w}");
        }
    }

    /// Windows OCR as the tracker runs it on the market's pictures (`engine::market_scan`).
    #[cfg(windows)]
    fn windows_ocr() -> Option<impl FnMut(&Rgba) -> Option<Vec<TextLine>>> {
        use crate::Ocr;
        crate::win::ocr::init_thread();
        let mut o = crate::win::ocr::WinOcr::new("auto").ok()?;
        Some(move |img: &Rgba| {
            let (g, f) = crate::imageops::prepare_for_ocr_ex(img, 3, true, o.max_dim, Some(true));
            let (s, pad) = (f.max(1) as f32, crate::imageops::OCR_PAD as f32);
            o.recognize_lines(&g).ok().map(|v| v.into_iter().map(|l| TextLine { x: l.x / s - pad, y: l.y / s - pad, w: l.w / s, h: l.h / s, ..l }).collect())
        })
    }

    /// A screenshot of a client in a town paved near white: the Shop Search with the last
    /// "Subjugation Team's Ring [1]" for 850,000 z on light blue, the item window of a ring, the
    /// window of the enchantment "DEF +15" beside the search; read as the tracker does, with the
    /// Windows OCR, over a few scans. The window of "DEF +15" was open before the item window was
    /// seen, so where it came from is not known: it is no ring's. The light blue stays on the
    /// last row the mouse crossed, and the mouse is at the item window's slots below: with no
    /// tooltip of a row over the search, which row the window was opened from is not known
    /// (Mafioso's own ring of the inventory went with "Pix Shop" so, 18.10.2026 00:48:48). Until
    /// 18.10.2026 the ring went out as the last row's ("Dungeon Stuff"), MDEF +2.
    #[cfg(windows)]
    #[test]
    fn a_shop_search_with_item_and_enchantment_window_on_light_ground() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path().join("market");
        let frame = crate::imageops::load_png_rgba(&dir.join("search_screenshot_212458.png")).unwrap();
        let Some(mut ocr) = windows_ocr() else {
            eprintln!("übersprungen: keine Windows-OCR");
            return;
        };
        let mut db = Prices::embedded();
        let mut w = ShopWatch::default();
        let mut offers = Vec::new();
        let mut notes = Vec::new();
        for k in 0..6 {
            let out = w.scan(&frame, 100.0 + 2.0 * k as f64, &mut db, false, &mut ocr);
            assert!(out.rows.is_empty(), "no store is open: {:?}", out.rows);
            offers.extend(out.search);
            notes.extend(out.notes);
        }
        assert!(notes.iter().any(|n| n.starts_with("Enchant-Fenster: DEF +15,") && n.ends_with("nicht zugeordnet")), "{notes:#?}");
        assert!(!offers.iter().any(|o| o.row.item.contains("Ring")), "{offers:#?}\n{notes:#?}");
        assert!(notes.iter().any(|n| n.contains("kam auf, als die Maus nicht über der Liste war")), "{notes:#?}");
    }
}
