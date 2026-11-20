//! SP potions in the inventory: the item slots of the open inventory window (7 by 4 below the
//! title, left of the Zeny panel) with the count each shows, and which items are the character's
//! SP potions. Autohunt may drink several kinds (Blue Herbs and Blue Potions, say) and HP potions
//! as well, so an item counts as SP potion when its count goes down while hunting and the SP bar
//! jumps up with it, clearly and again and again (see `classify`). How many are left and how long
//! they last at the pace of the last hours.
//! The elemental converters autohunt uses (one per 20 minutes) are counted the same way; they are
//! known by their icons.

use crate::imageops::Rgba;
use crate::inventory::{find_zeny_label, GLYPHS};
use std::collections::VecDeque;

/// Slot grid of the inventory window, relative to the Zeny label: first slot, pitch, size.
const GRID_DX: i32 = -106;
const GRID_DY: i32 = -136;
const PITCH: i32 = 32;
const COLS: i32 = 7;
const ROWS: i32 = 4;
/// The count under an icon: digits 6 px wide in 7 px cells from here, 9 rows high.
const COUNT_DX: i32 = 19;
const COUNT_DY: i32 = 20;
const CELL: i32 = 7;
/// Counts from 1000 on the client starts further left, over the icon ("2890" and "11033" in
/// 3e45a7ee's inventory on 19.10.2026), up to 5 digits; smaller ones at `COUNT_DX`, up to 3.
const COUNT_DX_WIDE: i32 = 5;
/// Where the item icon of a slot may have pixels: 24 x 24 px from (bx + 5, by + 4), down into
/// the count's rows (measured over the players' inventories).
const ICON_DX: i32 = 5;
const ICON_DY: i32 = 4;
const ICON: i32 = 24;
/// Dark pixels of an icon may touch a digit; more than this many in its box spoil the read.
/// Pixels of a digit that the next slot's icon may hide on its right side.
const MAX_COVERED: u32 = 4;
const MAX_EXTRA: usize = 8;
/// Icon part used to tell items apart (above the count).
const SIG_X: i32 = 6;
const SIG_Y: i32 = 2;
const SIG_SIDE: i32 = 18;
/// Mean colour differences up to this (sum over the signature) are the same item.
const SAME_ITEM: u32 = 27 * 14;
/// Reads of one slot further apart than this say nothing about what was used in between.
const MAX_GAP: f64 = 60.0;
/// Pieces a count goes down (the autopot drinks) or up (the autohunt picks up) between two reads
/// at most. A bigger step is no use and no pickup: stock bought or taken from the storage, items
/// moved by the player, or a misread digit. On 16.10.2026 at 18:20 I-Farm-Everything got more
/// Cheese while autohunt was already on; counted as picked up, the Cheese was taken for loot and
/// left the SP-Pots.
const MAX_STEP: u32 = 5;

/// Mean colours of 3 x 3 blocks of an icon: enough to tell items apart, and robust against
/// the count digits changing next to it.
pub type Sig = [u8; 27];

#[derive(Clone, Debug)]
pub struct Slot {
    /// Position in the grid, row by row.
    pub index: usize,
    pub sig: Sig,
    pub count: u32,
    pub icon: Rgba,
}

fn ink(p: [u8; 4]) -> bool {
    p[0].max(p[1]).max(p[2]) < 70
}

fn px(f: &Rgba, x: i32, y: i32) -> Option<[u8; 4]> {
    (x >= 0 && y >= 0 && (x as u32) < f.w && (y as u32) < f.h).then(|| f.px(x as u32, y as u32))
}

/// The count shown in the slot whose top-left corner is (bx, by), if there is one. `None` also
/// where it cannot be read for sure: a count cut short reads as another number ("288" as "28").
fn read_count(f: &Rgba, bx: i32, by: i32) -> Option<u32> {
    let y0 = by + COUNT_DY;
    // The next slot's icon from here, drawn after this count, and its count from 1000 on with
    // the light rim around its digits one pixel before ("2890" next to "130" took a pixel of the
    // 0); this slot's own icon left of and above `own`, drawn before it.
    let cover_x = bx + PITCH + ICON_DX - 1;
    let own = (bx + ICON_DX + ICON, by + ICON_DY + ICON);
    let (wide, unclear) = count_digits(f, bx + COUNT_DX_WIDE, y0, cover_x, own, 5);
    if wide.len() >= 4 {
        return if unclear { None } else { wide.parse().ok() };
    }
    // Every digit has ink in its bottom row, which lies below the icon: ink there left of the
    // usual place is a count of 1000 or more whose digits over the icon did not read, and the
    // usual place holds only its last ones ("2890" read "90", "21376" read "376").
    if (0..6).any(|x| px(f, bx + COUNT_DX - CELL + x, own.1).is_some_and(ink)) {
        return None;
    }
    let (text, unclear) = count_digits(f, bx + COUNT_DX, y0, cover_x, own, 3);
    if unclear {
        return None;
    }
    text.parse().ok().filter(|n| *n > 0)
}

/// What a digit box of an inventory count shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DigitBox {
    Digit(char),
    /// Nothing but what the slot's own icon may put there: the count ended.
    Empty,
    /// Ink that is no digit (the mouse pointer over it, say): the count cannot be read.
    Unclear,
}

/// The digits of an inventory count from the box at (x0, y0) on, at most `max`, and whether the
/// box after them showed ink that is no digit (see `inventory_digit`).
fn count_digits(f: &Rgba, x0: i32, y0: i32, cover_x: i32, own: (i32, i32), max: i32) -> (String, bool) {
    let mut text = String::new();
    for k in 0..max {
        match inventory_digit(f, x0 + CELL * k, y0, cover_x, own) {
            DigitBox::Digit(ch) => text.push(ch),
            DigitBox::Empty => break,
            DigitBox::Unclear => return (text, true),
        }
    }
    (text, false)
}

/// The digit box at (x0, y0) of an inventory count (the digits of `GLYPHS`, 6 px wide, 9 rows
/// high). Pixels from `cover_x` on may lie under the next slot's icon, which the client draws
/// after this count: the third digit of "288" reaches under it, and with an icon there the 8
/// lost its right side and the count read "28" (as did "130", until 1.3.249). A digit reaching
/// there is told by its pixels left of `cover_x` alone, each as the glyph has it: those 3
/// columns tell every digit apart (0 and 8 differ in 3 pixels, the others in more). Left of and
/// above `own` lies the slot's own icon, whose dark outline may touch a digit.
fn inventory_digit(f: &Rgba, x0: i32, y0: i32, cover_x: i32, own: (i32, i32)) -> DigitBox {
    let ink_at = |x: i32, y: i32| px(f, x0 + x, y0 + y).is_some_and(ink);
    let covered = x0 + 6 > cover_x;
    // (score, digit) of every glyph that fits.
    let mut fits: Vec<(i32, char)> = Vec::new();
    for (ch, rows_of) in GLYPHS.iter().filter(|(c, _)| c.is_ascii_digit()) {
        // The glyph rows 3..12 of the weight font; "1" is 5 wide and sits at the right.
        let rows_of = &rows_of[3..12];
        let pad = 6 - rows_of[0].len();
        let (mut n, mut extra, mut missing) = (0, 0, 0);
        for (y, row) in rows_of.iter().enumerate() {
            let row = row.as_bytes();
            for x in 0..6 {
                if x0 + x as i32 >= cover_x {
                    continue;
                }
                let want = x >= pad && row[x - pad] == b'#';
                match (want, ink_at(x as i32, y as i32)) {
                    (true, true) => n += 1,
                    (true, false) => missing += 1,
                    (false, true) => extra += 1,
                    _ => {}
                }
            }
        }
        let fit = missing == 0 && n > 0 && if covered { extra == 0 } else { extra <= MAX_EXTRA };
        if fit {
            fits.push((n - 2 * extra as i32, *ch));
        }
    }
    match (covered, fits.len()) {
        (true, 1) => return DigitBox::Digit(fits[0].1),
        (false, 1..) => return DigitBox::Digit(fits.iter().max_by_key(|(score, _)| *score).unwrap().1),
        _ => {}
    }
    let stray = (0..9)
        .flat_map(|y| (0..6).map(move |x| (x, y)))
        .filter(|&(x, y)| x0 + x < cover_x && !(x0 + x < own.0 && y0 + y < own.1) && ink_at(x, y))
        .count();
    if stray >= 2 {
        DigitBox::Unclear
    } else {
        DigitBox::Empty
    }
}

/// A count in the client's small digit font (the digits of `GLYPHS`, 6 px wide in 7 px cells, 9
/// rows high) whose first digit's box starts at (x0, y0), as the quick slots of the shortcut bar
/// show it: `rows` of the 9 glyph rows are looked at (8 where the bottom row is cut off). A digit
/// from `next_x` on lies under the next slot, whose icon may cover its right side: a few missing
/// pixels there are fine.
pub(crate) fn read_digits(f: &Rgba, x0: i32, y0: i32, next_x: i32, rows: usize) -> Option<u32> {
    let rows = rows.clamp(8, 9);
    let mut text = String::new();
    for k in 0..6 {
        let x0 = x0 + CELL * k;
        let under_next = x0 + 6 > next_x;
        let mut box_ink = [[false; 6]; 9];
        for (y, row) in box_ink.iter_mut().enumerate().take(rows) {
            for (x, v) in row.iter_mut().enumerate() {
                *v = px(f, x0 + x as i32, y0 + y as i32).is_some_and(ink);
            }
        }
        // (score, missing pixels, digit): a full match beats any partly covered one.
        let mut best: Option<(i32, u32, char)> = None;
        for (ch, rows_of) in GLYPHS.iter().filter(|(c, _)| c.is_ascii_digit()) {
            // The glyph rows 3..12 of the weight font; "1" is 5 wide and sits at the right.
            let rows_of = &rows_of[3..3 + rows];
            let w = rows_of[0].len();
            let pad = 6 - w;
            let (mut n, mut extra, mut missing, mut missing_left) = (0, 0, 0u32, 0);
            for (y, row) in rows_of.iter().enumerate() {
                let row = row.as_bytes();
                for x in 0..6 {
                    let want = x >= pad && row[x - pad] == b'#';
                    match (want, box_ink[y][x]) {
                        (true, true) => n += 1,
                        (true, false) => {
                            missing += 1;
                            if x < 3 {
                                missing_left += 1;
                            }
                        }
                        (false, true) => extra += 1,
                        _ => {}
                    }
                }
            }
            let fits = if missing == 0 {
                extra <= MAX_EXTRA
            } else {
                under_next && missing <= MAX_COVERED && missing_left == 0 && extra <= 2 && n >= 3 * missing as i32 * 2
            };
            if fits {
                let score = n as i32 - 2 * extra as i32 - 2 * missing as i32;
                if best.is_none_or(|(b, m, _)| (missing == 0 && m > 0) || ((missing == 0) == (m == 0) && score > b)) {
                    best = Some((score, missing, *ch));
                }
            }
        }
        match best {
            Some((_, _, ch)) => text.push(ch),
            None => break,
        }
    }
    text.parse().ok().filter(|n| *n > 0)
}

/// Row of a slot from which the pale shadow under its icon lies, and the shine in its place.
const SHINE_TOP: i32 = 12;
/// Pixels of the shine in the lower part of a slot from which it counts as shining (a slot with
/// it showed 143 of them; an icon with a few pixels of these colours does not make one).
const SHINE_MIN: u32 = 24;

/// A pixel of the pink shine the client lays behind an item the character got since the player
/// last pointed at it, where the slot's pale shadow lies otherwise: full red, nearly full blue,
/// the less green the deeper it is ((255, 132, 247) in its middle, (255, 222, 255) at its edge).
fn shine(p: [u8; 4]) -> bool {
    p[0] >= 250 && p[2] >= 240 && p[1] < 240 && p[0] - p[1] >= 12
}

/// Whether the slot at (bx, by) shows the shine behind its icon.
fn shines(f: &Rgba, bx: i32, by: i32) -> bool {
    let mut n = 0;
    for y in by + SHINE_TOP..by + 28 {
        for x in bx + 4..bx + 30 {
            if px(f, x, y).is_some_and(shine) {
                n += 1;
            }
        }
    }
    n >= SHINE_MIN
}

/// The pale shadow that lies where a pixel of the shine is, by how deep the shine is there: the
/// shadow's deepest colour is (206, 214, 231) under the shine's (255, 132, 247), white where the
/// shine fades out (measured on two slots of the same item, one with the shine and one without,
/// pixel for pixel, 20.11.2026).
fn under_shine(p: [u8; 4]) -> [u8; 4] {
    let t = (255 - p[1] as u32) * 11;
    let c = |deep: u32| (255 - (deep * t / 1230).min(255)) as u8;
    [c(49), c(41), c(24), p[3]]
}

/// The signature of the slot whose top-left corner is (bx, by): its icon is drawn at (bx + 4,
/// by + 2), the signature covers the 18 x 18 px from 2 px into the icon. A slot with the pink
/// shine of a new item reads as the same slot without it: the shine alone moved the signature of
/// an item by 114 (the same chalice in two inventories of the user, 20.11.2026, all of it in the
/// lowest third), and a known item is only known within `KNOWN_NEAR` = 120 of its entry, so a
/// stack of Cheese bought a moment ago was no Cheese for the tracker, not put to the SP potions
/// and its weight not known, until the player pointed at it.
pub(crate) fn signature(f: &Rgba, bx: i32, by: i32) -> Sig {
    let mut sig = [0u8; 27];
    let b = SIG_SIDE / 3;
    let shining = shines(f, bx, by);
    for by3 in 0..3 {
        for bx3 in 0..3 {
            let mut sum = [0u32; 3];
            for y in 0..b {
                for x in 0..b {
                    let row = by + SIG_Y + by3 * b + y;
                    if let Some(p) = px(f, bx + SIG_X + bx3 * b + x, row) {
                        let p = if shining && row >= by + SHINE_TOP && shine(p) { under_shine(p) } else { p };
                        for c in 0..3 {
                            sum[c] += p[c] as u32;
                        }
                    }
                }
            }
            for c in 0..3 {
                sig[(by3 * 3 + bx3) as usize * 3 + c] = (sum[c] / (b * b) as u32) as u8;
            }
        }
    }
    sig
}

pub fn distance(a: &Sig, b: &Sig) -> u32 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u32).sum()
}

/// Whether two signatures are the same item: alike, and not two different items by the client's
/// data (see `item_name`).
pub fn same(a: &Sig, b: &Sig) -> bool {
    alike(a, item_name(a), b, item_name(b))
}

/// Whether two icons, with the item each is by the client's data, can be the same item. Icons of
/// different items lie closer than `SAME_ITEM` now and then: in I-Farm-Everything's inventory
/// (16.10.2026) an Orange Potion lay 375 from Cheese, so the tracker counted the Orange Potions
/// as the Cheese of the autopot, and a Cheese stack bought later took the place of the Orange
/// Potions gone meanwhile and was never known as Cheese.
fn alike(a: &Sig, a_name: Option<&str>, b: &Sig, b_name: Option<&str>) -> bool {
    distance(a, b) <= SAME_ITEM && (a_name.is_none() || b_name.is_none() || a_name == b_name)
}

/// The item the client's data says the icon is, where it says so clearly: the entry of `KNOWN`
/// or `POT_WEIGHTS` within `KNOWN_NEAR` when no entry of another name is as near, or the
/// element of a converter.
pub fn item_name(sig: &Sig) -> Option<&'static str> {
    static NAMED: std::sync::OnceLock<Vec<(Sig, &'static str)>> = std::sync::OnceLock::new();
    let named = NAMED.get_or_init(|| {
        KNOWN.iter().map(|k| (k.0, k.2)).chain(POT_WEIGHTS.iter().map(|p| (p.0, p.1))).filter_map(|(h, n)| Some((sig_from_hex(h)?, n))).collect()
    });
    let mut near = named.iter().filter(|(s, _)| distance(s, sig) <= KNOWN_NEAR).map(|(_, n)| *n);
    match near.next() {
        Some(first) => near.all(|n| n == first).then_some(first),
        None => converter(sig).map(Element::name),
    }
}

pub fn sig_hex(s: &Sig) -> String {
    s.iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn sig_from_hex(h: &str) -> Option<Sig> {
    let mut s = [0u8; 27];
    if h.len() != 54 {
        return None;
    }
    for (i, b) in s.iter_mut().enumerate() {
        *b = u8::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(s)
}

/// The slots of the open inventory window that show a count (empty when it is closed).
pub fn read_slots(frame: &Rgba) -> Vec<Slot> {
    let Some((zx, zy)) = find_zeny_label(frame) else { return Vec::new() };
    read_grid(frame, (zx as i32 + GRID_DX, zy as i32 + GRID_DY), ROWS)
}

/// The slots with a count of an inventory grid of 7 columns and `rows` rows whose first slot
/// is at `first` (the inventory of the game's own look and the classic one share the slots).
pub fn read_grid(frame: &Rgba, first: (i32, i32), rows: i32) -> Vec<Slot> {
    let mut out = Vec::new();
    for r in 0..rows {
        for c in 0..COLS {
            let (bx, by) = (first.0 + PITCH * c, first.1 + PITCH * r);
            if bx < 0 || by < 0 || bx + PITCH + 20 > frame.w as i32 || by + PITCH > frame.h as i32 {
                continue;
            }
            if let Some(count) = read_count(frame, bx, by) {
                out.push(Slot { index: (r * COLS + c) as usize, sig: signature(frame, bx, by), count, icon: frame.crop(bx + 4, by + 2, 24, 24) });
            }
        }
    }
    out
}

/// The classic inventory window (the game's other look, with the tabs at the left; found by its
/// title button, see `basicinfo::windows`): its first slot from the window origin, and its rows.
pub const CLASSIC_FIRST: (i32, i32) = (43, 19);
pub const CLASSIC_ROWS: i32 = 5;

/// Whether the classic window at `at` is the inventory: where its grid lies, every slot shows an
/// item icon or the pale shadow of an empty slot, and a few slots are empty.
pub fn classic_inventory(frame: &Rgba, at: (i32, i32)) -> bool {
    let pale = |p: [u8; 4]| p[2] >= 220 && (190..235).contains(&p[0]) && p[2] as u16 > p[0] as u16 + 15;
    let (mut shadows, mut items) = (0, 0);
    for r in 0..CLASSIC_ROWS {
        for c in 0..COLS {
            let (bx, by) = (at.0 + CLASSIC_FIRST.0 + PITCH * c, at.1 + CLASSIC_FIRST.1 + PITCH * r);
            if (bx + 10..bx + 26).filter(|&x| px(frame, x, by + 21).is_some_and(pale)).count() >= 12 {
                shadows += 1;
            } else if has_icon(frame, bx, by) {
                items += 1;
            }
        }
    }
    shadows >= 3 && shadows + items >= 30
}

/// Whether the slot at (bx, by) holds an item: every item icon has dark outline pixels, an empty
/// slot only its pale shadow.
pub(crate) fn has_icon(frame: &Rgba, bx: i32, by: i32) -> bool {
    let mut dark = 0;
    for y in by + 2..by + 26 {
        for x in bx + 4..bx + 28 {
            if px(frame, x, y).is_some_and(|p| p[0].max(p[1]).max(p[2]) < 120) {
                dark += 1;
            }
        }
    }
    dark >= 8
}

/// Whether the potion tab of the classic inventory at `at` is in front: only the icon of the tab
/// in front is coloured (the first tab, top left).
pub fn classic_potion_tab(frame: &Rgba, at: (i32, i32)) -> bool {
    let mut coloured = 0;
    for y in at.1 + 20..at.1 + 58 {
        for x in at.0 + 2..at.0 + 30 {
            if px(frame, x, y).is_some_and(|p| p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) > 60) {
                coloured += 1;
            }
        }
    }
    coloured >= 15
}

/// The signatures of every slot that holds an item, also where its count cannot be read (a
/// digit covered by the next slot's icon, a tooltip over it): every item icon has dark outline
/// pixels, an empty slot only its pale shadow.
pub fn icons(frame: &Rgba) -> Vec<Sig> {
    let Some((zx, zy)) = find_zeny_label(frame) else { return Vec::new() };
    grid_icons(frame, (zx as i32 + GRID_DX, zy as i32 + GRID_DY), ROWS)
}

/// `icons` of a grid as in `read_grid`.
pub fn grid_icons(frame: &Rgba, first: (i32, i32), rows: i32) -> Vec<Sig> {
    let mut out = Vec::new();
    for r in 0..rows {
        for c in 0..COLS {
            let (bx, by) = (first.0 + PITCH * c, first.1 + PITCH * r);
            if bx < 0 || by < 0 || bx + PITCH > frame.w as i32 || by + PITCH > frame.h as i32 {
                continue;
            }
            if has_icon(frame, bx, by) {
                out.push(signature(frame, bx, by));
            }
        }
    }
    out
}

/// Whether an icon looks like an SP item. Blue Potions, Blue Herbs, Grape and Blueberry Juice are
/// cyan, blue or purple, HP items red, orange, yellow or white. Only coloured blocks of the
/// signature count, weighed by how colourful they are: the pale blue shadow under every slot and
/// grey or white parts are too dull to tip it.
pub fn looks_like_sp(sig: &Sig) -> bool {
    let (mut blue, mut all, mut strong) = (0i32, 0i32, false);
    for b in sig.chunks(3) {
        let (r, g, bl) = (b[0] as i32, b[1] as i32, b[2] as i32);
        let (max, min) = (r.max(g).max(bl), r.min(g).min(bl));
        let chroma = max - min;
        if chroma < 20 {
            continue;
        }
        let sector = if max == r {
            (g - bl) as f64 / chroma as f64
        } else if max == g {
            2.0 + (bl - r) as f64 / chroma as f64
        } else {
            4.0 + (r - g) as f64 / chroma as f64
        };
        let hue = (sector * 60.0).rem_euclid(360.0);
        all += chroma;
        if (180.0..=320.0).contains(&hue) {
            blue += chroma;
            strong |= chroma >= 40;
        }
    }
    strong && blue * 10 >= all * 6
}

/// Whether one of the hex signatures in `list` is the item `sig` (variants of one icon differ a
/// little, depending on what is drawn next to it).
pub fn listed(list: &[String], sig: &Sig) -> bool {
    list.iter().filter_map(|h| sig_from_hex(h)).any(|s| same(&s, sig))
}

/// Removes every signature of the item `sig` from `list`.
pub fn unlist(list: &mut Vec<String>, sig: &Sig) {
    list.retain(|h| sig_from_hex(h).is_none_or(|s| !same(&s, sig)));
}

/// What an item used up while hunting is, by what its uses do to the HP and SP bars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PotKind {
    /// Lifts the SP: one of the SP items the autopot drinks.
    Sp,
    /// Lifts the HP: one of the heal items the autopot drinks.
    Hp,
    /// Lifts both, or nothing that can be seen (food, buff potions): not counted.
    Other,
}

/// Items whose kind is known from the player's own clients (icon signatures as read there): they
/// get their name, and the bars only have to confirm that the autopot drinks them (a character
/// may as well find them, or carry them for nothing). Cheese gives SP although it is yellow. The
/// Fly Wing is never a potion: autohunt teleports with it all the time, and a regeneration tick
/// in the same moment must not make it one.
const KNOWN: [(&str, PotKind, &str); 5] = [
    ("fffffffffffffffffffef1dafad7aaefc8a0f4d3b2f8e4b5e7bd99", PotKind::Sp, "Cheese"),
    ("fffffffffffffffffff8f8f89493b45f609aae97bf847fcf664c99", PotKind::Sp, "Blue Herb"),
    ("fffffffbf7f5fcfbfafffefed5c6bad5c2bcc0a8a4d7a192b86a5a", PotKind::Hp, "Red Potion"),
    // The Fly Wing as read in two inventories (the slot shadow under it differs a little).
    ("ffffffffffffffffffffffff9b9b9bb7b7b7c8cdd6616161555556", PotKind::Other, "Fly Wing"),
    ("ffffffffffffffffffffffff9b9b9bb7b7b7c8cdd6616161636364", PotKind::Other, "Fly Wing"),
];

/// The weight of one piece of the items an autopot may take, by their icon: the signature (see
/// `signature`) of the client's icon drawn the way the inventory draws it (its corner at (5, 4)
/// of the slot, in 16-bit colour, see `crate::itemicons::drawn`), and the weight the client's item
/// text gives ("Weight : 7", `System\iteminfo_enUS.lub`, 16.10.2026). The weight of a potion is
/// fixed, so the potions weigh their count times this. Items read in the test inventories lie 20
/// to 113 from their own entry (Honey 20, Red Potion 76, Small Healing Potion 113), a few farther
/// (a Small Mana Potion 156: its weight is then measured, see `PotWatch::weight`), and 220 or more
/// from any other. Entries of different weight lie 159 apart at least (Orange and Yellow Potion);
/// a read near both gets no weight from here. Blue and Red Potion share their icons with the Novice
/// Blue and Novice Red Potion of the training grounds (weight 0): the autopot of a character that
/// farms takes the real ones. Left out because two items of different weight share the icon:
/// Mixed Juice and Cold Watermelon Juice, the Premium Course Meal.
const POT_WEIGHTS: [(&str, &str, u32); 67] = [
    ("fffffffcdbc4fdeee0ffffffd7c9d3dbd9dfffffffdfd4dae9e8eb", "Ale's Blessing", 1),
    ("ffffffebf0ebe7ece7e6f1e6a0bca0749174c8dac87397734b724b", "Aloe Leaflet", 2),
    ("fffffffffffffffffff8f8f8ae96988c8682d8d5d6b05164894d51", "Apple", 2),
    ("f4edeaffffffffffffdcd4e2b87b67b8b2b9baa1a0e07555ae7f5d", "Apple Carrot Salad", 1),
    ("fffffffffffffffffffdfdfae7e7cfbfbfbddbc6bfbe8e7bab7574", "Apple Juice", 4),
    ("ffffffffffffffffffd9d4c8afa28ff1f1f1c1b7adc38740bb8a4f", "Banana", 2),
    ("fffffff5f3f4e4e1e4ffffffffffffe8dedcfdf4e9fbebdee1cbad", "Banana Juice", 4),
    ("fffffffffffffffffff8f8f89493b45f609aaeadc1847fcf665e9b", "Blue Herb", 7),
    ("fffffffaf6f4fcfbfaffffffd3c9bacdc7c3c0bec9c9c7e58e8ab5", "Blue Potion", 15),
    ("ffffffe1c7bcd2a68ee6d5ced89366c77e55d0aa9adb9263c37a51", "Bread", 2),
    ("fffffff5e4e1ffffffe9c0b8c2756aeddad9ffffffcd8578c58e87", "Candy", 3),
    ("ffffffffffffffffffefd1c9f2d0c9fffffff2ddd9f9efedf0d0cb", "Candy Cane", 4),
    ("ffffffffffffeff3e7fffffffcefe39b9571fbded2f1966ae3b2a4", "Carrot", 2),
    ("ffffffececece9e4e0fcf9f9e1d5ded2ac9df7cdbdeeac7eb09697", "Carrot Juice", 4),
    ("ffffffe2cdcdeddfdfe4b1b3dba78cdda790975950da8074cc7468", "Casual Stew", 1),
    ("fffffffffffffffffffef1dafad7aaefc8a0f4d8b3f8e4b5dfaf8a", "Cheese", 5),
    ("fffffffcfbfbfcfbfbece0d9dab8a6ad8582c1b290d7a5939c6c64", "Coconut Fruit", 1),
    ("ffffffffffffffffffe8d2c6fbf4f1fcfaf9d0956fd49062e7b694", "Delicious Fish", 2),
    ("ffffffe2d6d3e4d9d6d8caccb39591d4c0bbfffffff4e4d9e3cdc2", "Edible Mushroom", 2),
    ("faf9f7e6dcd6eeecf1f1ede7eae3e0c1bbccf4f2f2beb6bca69cba", "Fish With Blue Back", 1),
    ("fbf7f4f3d2b9d8b5aaf2bfa1f9c08fee9f77e39984e26d4be8946d", "Golden Roasted Apple", 1),
    ("fffcf6fdf9f7f7dbc2f6dfd1f2d4bef0d2c1f4d7c1f2d7c6e0baa4", "Grain", 2),
    ("ffffffffffffffffffffffff8c9286a2a49fffffff69488d8c788e", "Grape", 2),
    ("fefdfdf3ebf4f8f7faeee1f2d3abd6c4b1c9ddb7dbca9fcdac73ab", "Grape Juice", 4),
    ("fbfafaf4efeef4f0f0ebe5e7c8bec9b1a0a9e5dde0a9a0bca395ad", "Grape Juice Herbal Tea", 5),
    ("fffffffaf6f4fcfbfafffefed3cdc1d5cec9c8ccb7c8d79594aa63", "Green Potion", 7),
    ("ffffffffffffffffffcbd3c5a0a2859dab94abbaab99b48a93a980", "Green Salad", 5),
    ("fffffffdfafafceae3ffffffc0aaaed3c2c2ffffffdeb3ace3d6d2", "Heavenly Fruit Juice", 5),
    ("fbfdf8f1f5ecffffffdbecab97ae6feaf2ddc8da9cacbba08aab5d", "Hinalle Leaflet", 1),
    ("fdfcfcfbf7e7f0e9e0eee3d5eadaaac4a88ae5cec3cba89a805c5b", "Honey", 10),
    ("ffffffe1e4e0ede5e0c8d2b99e9f848d8267cbb6d3b891b4b2a0bc", "Honey Grape Juice", 5),
    ("fdfaf7eed8c5ead5c9ecd9d4d4b4adc3a2a0f3d3e6f2c7d1d9a485", "Large Siege Purple Potion", 10),
    ("fffffffffffffffffffcf6effdf2cfe3bb94ede1bafae3aac9a37b", "Lemon", 4),
    ("fffffff8f8f4eee0eceff0dfb4a1a6b168a7c5c9a4af82a4a8589e", "Mastela Fruit", 3),
    ("ffffffffffffffffffdedad8cdbfa6d4cec9dcd7d5b29077ac9c94", "Meat", 15),
    ("fffffff3f3f7f3f3f4f7f7f9d8dbe4bebfc4f8e5ddddcfcdbea29b", "Milk", 3),
    ("ffffffe0d2cfe6dbdeecd2c8c9a282c58a77e3b090f5b384e8ac8a", "Mixed Dish", 5),
    ("b8b6ade2e2e0eaeaea8d8e817e814cc4c7c0bfc2b68c996c839067", "Monster's Feed", 15),
    ("ffffffe9ede5c8d1c1d8d0c2ac8d60b19064f7c492f7bb84f2ad79", "Orange", 2),
    ("fffffffbf7f5fcfbfaffffffddc5b3dac4bbd6c0b3fdcd9be89166", "Orange Potion", 10),
    ("fffffffffffffcfbfbffffffecdddac08e86e6dbd9ecd5c5d39e92", "Piece of Cake", 10),
    ("fffffff4f7eeddc5b6b9c6aecbab82c1a67d7c855fde9a76a89c70", "Prickly Fruit", 6),
    ("fffffffffffffffffffbf6e7ddb58fcc997beed6b9f5dda4e2b185", "Pumpkin", 2),
    ("f4f2f9f6f1efffffffdad0e2e3aeace5dbe6eca5a4dd7472e79995", "Recovery Potion", 0),
    ("fffffffbecf8ccdceaf7f0f9e9f2f3bee1ece9e7f0dce6f2aed3e0", "Recovery Stone", 10),
    ("ffffffd9d4d4ffffffd8cecabba0a09a7578a88989ab858496494d", "Red Herb", 3),
    ("fffffffbf7f5fcfbfafffefed5c6bad5c2bcc8afa8d7a192ae5441", "Red Potion", 7),
    ("fefcfafcf3e5f2e9e0edd5b4ddb995d6b193cca795b17b67a37867", "Royal Jelly", 15),
    ("f1e9e8ebd5d3ffffffc99c9cac7769c7bebf83626e8975628b5e4d", "Salty Rice Cake", 10),
    ("fcfafadcc0b9ecdfdeb0ab8ea4aa7ca2ae7f735a407a704f716144", "Savory Herb Salad", 1),
    ("fffffff6e7e7eac4c0fcefede79e98c57577dca7a5bf7f82d4b4b7", "Shrimp", 4),
    ("fffffffbfafbf0e5dffffffff2f0f0dcd4d3fbf2f3ebc8b3ebdbd5", "Small Healing Potion", 1),
    ("fffffff6e7dfffffffffffffb4a6b2f0eff6f9f9fcdddbe9f3f3fa", "Small Mana Potion", 1),
    ("fffffffffefaebd7ccffffffe8ccbce6b086f2e0d0dda278e6a57c", "Special Royal Jelly Herbal Tea", 5),
    ("ffffffffffffe7e4ebfffffff5f0eec8b9c1bbbda4b5b0cc867476", "Steamed Ancient Lips", 5),
    ("f6e6e7e4adb0fcf9fae9c5c7e87b7ae69a9ae3c1c3e68581e29d8f", "Strawberry", 2),
    ("fffffffffffffffffff2d2bfbd7962bd9c97dab1a4c98062bf715a", "Sweet Potato", 2),
    ("fffffffffffffffffff4eeecd2af97e2d1c4ffffffb3927bd3b096", "Well-Baked Cookie", 3),
    ("fffffffffffff1f1f1f8f8f8c5c8c5c2c4c4c1c4c4c0cac8838e86", "White Herb", 7),
    ("fffffffaf6f4fcfbfafffefed0ccbaccccc7bfbfbfeaebf3a8a8c2", "White Potion", 15),
    ("fdfbfafaf1eaffffffffffffead9cde8ddd7ffffffe6d5d8e8d2ce", "WoE Blue Potion", 8),
    ("fffffff2e8e2f8f5f5dfc6c4dfc7c3e7dbdde7d4d4eac0b5d3988a", "WoE Violet Potion", 8),
    ("fcf6ebefe1dbffffffe6d3cad2c0c2f1f0fbfdfefedfe1f6d5d6f4", "WoE White Potion", 8),
    ("ffffffd2cdc4e1ddd9c4c0b7bd8f50895c30c9b698b88c50ad814a", "Yellow Herb", 5),
    ("fffffffbf7f5fcfbfafffefed8c9bdd8ccc2d3c9b1f3d282dea642", "Yellow Potion", 13),
    ("fffffff1f4e7eff3defdf9ecf1d6989b9951eecb89f9eea5c7964f", "Yggdrasil Berry", 30),
    ("ffffffffffffffffffdbdbd97c7c6a95958cc5c5bf646451737366", "Yggdrasil Seed", 30),
];

/// The weight of one piece of the item, where its icon is one of `POT_WEIGHTS` and no item of
/// another weight is as close.
pub fn piece_weight(sig: &Sig) -> Option<u32> {
    let near: Vec<u32> = POT_WEIGHTS.iter().filter_map(|(h, _, w)| (distance(&sig_from_hex(h)?, sig) <= KNOWN_NEAR).then_some(*w)).collect();
    let w = *near.first()?;
    near.iter().all(|x| *x == w).then_some(w)
}

/// A known item is read within this of its signature (Cheese 2 to 24, the Blue Herb up to 52, the
/// Fly Wing up to 42). `SAME_ITEM` is too wide for a name: an Orange Potion lies 378 from Cheese
/// and another yellow food 240, and both would count as SP potions.
const KNOWN_NEAR: u32 = 120;

fn known(sig: &Sig) -> Option<&'static (&'static str, PotKind, &'static str)> {
    KNOWN.iter().filter_map(|k| Some((k, distance(&sig_from_hex(k.0)?, sig)))).filter(|x| x.1 <= KNOWN_NEAR).min_by_key(|x| x.1).map(|x| x.0)
}

/// The kind of a known item, if it is one. Elemental converters are no potions.
pub fn known_kind(sig: &Sig) -> Option<PotKind> {
    known(sig).map(|k| k.1).or_else(|| converter(sig).map(|_| PotKind::Other))
}

/// Whether the item is known to be no potion (Fly Wing, an elemental converter): never counted
/// as heal or SP potion. Autohunt uses converters up one by one like potions, and the SP often
/// regenerates in the same moment.
pub fn never_a_potion(sig: &Sig) -> bool {
    known_kind(sig) == Some(PotKind::Other)
}

/// The four elemental converters: scrolls that give the weapon an element for 20 minutes.
/// Autohunt uses one after another, so they run out like potions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Element {
    Fire,
    Water,
    Earth,
    Wind,
}

impl Element {
    pub const ALL: [Element; 4] = [Element::Fire, Element::Water, Element::Earth, Element::Wind];

    /// How the settings file stores it.
    pub fn key(self) -> &'static str {
        match self {
            Element::Fire => "fire",
            Element::Water => "water",
            Element::Earth => "earth",
            Element::Wind => "wind",
        }
    }

    pub fn from_key(k: &str) -> Option<Element> {
        Self::ALL.into_iter().find(|e| e.key() == k)
    }

    /// The item's name in the game client.
    pub fn name(self) -> &'static str {
        match self {
            Element::Fire => "Elemental Converter (Fire)",
            Element::Water => "Elemental Converter (Water)",
            Element::Earth => "Elemental Converter (Earth)",
            Element::Wind => "Elemental Converter (Wind)",
        }
    }

    /// The element alone, for short lists.
    pub fn short(self) -> &'static str {
        match self {
            Element::Fire => "Fire",
            Element::Water => "Water",
            Element::Earth => "Earth",
            Element::Wind => "Wind",
        }
    }
}

/// Signatures of the converters' icons (items 12114 to 12117) on an inventory slot, without the
/// count. Fire is the one read in a player's inventory; the others are the same scroll with other
/// symbols, drawn the same way onto that slot.
const CONVERTERS: [(Element, &str); 4] = [
    (Element::Fire, "fdfbf8faedddfaf1dffaf5eccb9989e1cbb1e8e3d9e9ccaed7bda1"),
    (Element::Water, "fdfbf8f4ece1faf1dffaf5ecd8c0afd1bdb2e8e3d9e6d1b2d0b5a1"),
    (Element::Earth, "fdfbf8faf1e1faf1dffaf5ecdac5b3dbc4b0e8e3d9e6d1b2c6af95"),
    (Element::Wind, "fdfbf8efecd9faf1dffaf5ecc5bc98dec9afe8e3d9e2d0aed7bda1"),
];
/// The four scrolls differ only in their small symbols (about 40 to 130 apart, below
/// `SAME_ITEM`), so they are told apart by the nearest one. Only the upper two rows of blocks
/// count: the bottom row takes the digits of the count and the pink glow of a freshly picked up
/// item. A converter read in the game is about 20 from its own; no other item of the test
/// inventories or of the player's ten clients comes closer than 128.
const CONVERTER_NEAR: u32 = 60;
const CONVERTER_BYTES: usize = 18;
/// How long one converter lasts: "Applying this grants the user's weapon the Fire-property for
/// 20 minutes." (the item text of the client, `System\iteminfo_enUS.lub`, 16.10.2026). While
/// hunting, the autohunt takes the next one when it runs out: three an hour.
pub const CONVERTER_SECS: f64 = 1200.0;

/// Which elemental converter the item is, if it is one.
pub fn converter(sig: &Sig) -> Option<Element> {
    let d = |s: &Sig| sig[..CONVERTER_BYTES].iter().zip(&s[..CONVERTER_BYTES]).map(|(a, b)| a.abs_diff(*b) as u32).sum::<u32>();
    CONVERTERS
        .iter()
        .filter_map(|(e, h)| Some((*e, d(&sig_from_hex(h)?))))
        .min_by_key(|x| x.1)
        .filter(|x| x.1 <= CONVERTER_NEAR)
        .map(|x| x.0)
}

/// The name of a known item (the inventory shows icons only).
pub fn known_name(sig: &Sig) -> Option<&'static str> {
    known(sig).map(|k| k.2)
}

/// Whether an icon looks like an HP item: red, orange or yellow potions, herbs and fruit.
pub fn looks_like_hp(sig: &Sig) -> bool {
    let (mut warm, mut all, mut strong) = (0i32, 0i32, false);
    for b in sig.chunks(3) {
        let (r, g, bl) = (b[0] as i32, b[1] as i32, b[2] as i32);
        let (max, min) = (r.max(g).max(bl), r.min(g).min(bl));
        let chroma = max - min;
        if chroma < 20 {
            continue;
        }
        all += chroma;
        // Red to yellow: red is the largest part and blue the smallest.
        if max == r && min == bl {
            warm += chroma;
            strong |= chroma >= 40;
        }
    }
    strong && warm * 10 >= all * 6
}

/// What the bars did around the uses of one item: uses with a clear SP rise only, with a clear HP
/// rise only, all uses that could be judged, and uses with the bars unreadable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Votes {
    pub sp: u32,
    pub hp: u32,
    pub judged: u32,
    pub blind: u32,
}

/// The least share of an item's uses that lift a bar, as far as `k` of `n` show it with some
/// certainty (lower Wilson bound, `z` standard deviations): a few uses say little, a run of
/// lucky ones early on must not settle anything.
fn least_share(k: u32, n: u32, z: f64) -> f64 {
    if n == 0 {
        return 0.0;
    }
    let (n, p, z2) = (n as f64, k as f64 / n as f64, z * z);
    (p + z2 / (2.0 * n) - z * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt()) / (1.0 + z2 / n)
}

/// What the votes say about an item, if anything yet. Only clear and consistent rises of one bar
/// make an unknown item one of the autopot's: it lifts the bar at more than half of its uses,
/// with near certainty (a spell cast in the same moment can hide one rise or another), and hardly
/// ever the other bar. Anything used often with a rise now and then is something else: autohunt
/// teleports with Fly Wings every few seconds, and a regeneration tick (or a skill) in the same
/// moment lifts the SP at a good part of them; early on, a run of such chance rises looks like a
/// potion, hence the certainty.
pub fn classify(v: Votes, sig: &Sig) -> Option<PotKind> {
    let known = known_kind(sig);
    if known == Some(PotKind::Other) {
        return Some(PotKind::Other);
    }
    let (sp, hp) = match known {
        // A known potion that is used up while hunting and was not found (see `is_loot`) is
        // drunk: the bars only have to show which of the autopot's settings takes it. Its rise
        // is missed more often where regeneration is strong (a Blue Herb gives a Sage little
        // more than one tick of it, Cheese less); a heal drunk a moment later lifts the HP in its
        // window now and then.
        Some(PotKind::Sp) => (v.sp >= 3 && 4 * v.sp >= v.judged && v.sp >= v.hp, false),
        Some(PotKind::Hp) => (false, v.hp >= 3 && 3 * v.hp >= v.judged && v.hp >= v.sp),
        // Anything else: more than half of its uses with near certainty, the HP with a fourth rise
        // at least (it rises by chance more often: regeneration, heals by others).
        _ => (
            v.sp >= 3 && v.sp >= 2 * v.hp && least_share(v.sp, v.judged, 2.33) >= 0.5,
            v.hp >= 4 && v.hp >= 3 * v.sp && least_share(v.hp, v.judged, 2.33) >= 0.5,
        ),
    };
    if sp {
        return Some(PotKind::Sp);
    }
    if hp {
        return Some(PotKind::Hp);
    }
    // The bars could not be read around its uses (covered by a window): a known potion is taken
    // for what it is, anything else waits for bars to be seen.
    if let Some(k) = known.filter(|_| v.blind >= 3 && v.judged < 3) {
        return Some(k);
    }
    // Used often without a clear and consistent rise (teleport items, food, buff potions): not
    // the autopot's, unless the bars still hint at it.
    if v.judged >= 10 && !(known.is_none() && promising(v)) {
        return Some(PotKind::Other);
    }
    None
}

/// Whether the bars hint that an unknown item may be one of the autopot's (shown to the player
/// as still being checked): one bar rose at more than half of its uses as far as they show with
/// some certainty. An item that meets a chance rise now and then (a teleport item) does not show.
pub fn promising(v: Votes) -> bool {
    let best = v.sp.max(v.hp);
    best >= 4 && least_share(best, v.judged, 1.645) >= 0.5
}

#[derive(Clone, Debug)]
struct Tracked {
    id: u64,
    index: usize,
    sig: Sig,
    count: u32,
    at: f64,
    icon: Rgba,
    votes: Votes,
    /// The item the client's data says it is (`item_name`), and the weight of one piece where
    /// it is a known item (`piece_weight`).
    name: Option<&'static str>,
    piece: Option<u32>,
    /// For any other item: how often each weight per piece was seen when only this item went
    /// down (see `weight`).
    unit_votes: Vec<(u32, u32)>,
    /// Missing from the inventory since, and on how many reads in a row (see `observe_with`).
    missing: Option<(f64, u32)>,
    /// A drop seen at the last read, counted as use once the next read confirms it (a misread
    /// count bounces back): (from, at, count before, pieces).
    pending: Option<(f64, f64, u32, u32)>,
    /// When the count went up while hunting, by a pickup's few pieces: picked up, so loot rather
    /// than the autopot's.
    gains: Vec<f64>,
}

impl Tracked {
    /// The weight of one piece: fixed for a known item; for any other once the same value was
    /// seen a few times and clearly most often (a pickup in the same gap shows as some other
    /// value).
    fn unit_weight(&self) -> Option<u32> {
        if self.piece.is_some() {
            return self.piece;
        }
        let total: u32 = self.unit_votes.iter().map(|v| v.1).sum();
        let best = self.unit_votes.iter().max_by_key(|v| v.1)?;
        (best.1 >= 3 && best.1 * 10 >= total * 4).then_some(best.0)
    }
}

/// One drop of an item's count while hunting: between which reads of the inventory, how many,
/// whether another item dropped in the same gap (then the bars cannot tell which did what), and
/// whether the bars around it were looked at already.
#[derive(Clone, Debug)]
struct Use {
    id: u64,
    from: f64,
    at: f64,
    n: u32,
    shared: bool,
    judged: bool,
}

/// An item used up while hunting lately (at least twice).
#[derive(Clone, Debug)]
pub struct Consumable {
    /// Picked up while hunting as well: loot, never counted as potion.
    pub loot: bool,
    pub sig: Sig,
    pub icon: Rgba,
    pub count: u32,
    pub uses: u32,
    pub kind: Option<PotKind>,
    /// Not settled yet, but the bars hint that it may be a potion (see `promising`).
    pub promising: bool,
}

/// Several items taken together (the SP items of one character).
#[derive(Clone, Debug, PartialEq)]
pub struct Stock {
    /// Sum of the counts.
    pub count: u32,
    /// All of them used per hour while hunting, once known.
    pub rate: Option<f64>,
    /// Seconds since the oldest of the counts was read.
    pub age: f64,
    /// The count of each item found, in the order of the signatures asked for.
    pub parts: Vec<u32>,
    /// Weight of all of them and weight used up per hour: count times the weight of one piece,
    /// once that is known for every item counted (and used).
    pub weight: Option<f64>,
    pub weight_per_h: Option<f64>,
    /// Pieces used in the window the pace rests on, and the seconds of that window (0: no use
    /// seen yet), for weighing the live pace against a logged one (`apply_prior`).
    pub uses: u32,
    pub span: f64,
}

impl Stock {
    /// The weight of what is left now, once known: the weight at the last read less what was
    /// used up since at the pace of the last hours (the inventory may be on another tab).
    pub fn weight_now(&self) -> Option<f64> {
        let w = self.weight?;
        if self.count == 0 {
            return Some(0.0);
        }
        let used = self.rate.unwrap_or(0.0) * self.age / 3600.0;
        Some(w * (self.count as f64 - used).max(0.0) / self.count as f64)
    }
}

/// A pace logged earlier (`prior`: pieces per hour, and the seconds of hunting it is weighed
/// with) worked into the stock's pace: the live uses count in proportion to their span against
/// those seconds, so right after a start the log speaks and after a while the live uses do.
pub fn apply_prior(s: &mut Stock, prior: Option<(f64, f64)>) {
    let Some((per_h, secs)) = prior.filter(|p| p.0 >= 0.0 && p.1 > 0.0) else { return };
    let (uses, span) = if s.uses > 0 { (s.uses as f64, s.span) } else { (0.0, 0.0) };
    set_rate(s, (uses + per_h / 3600.0 * secs) / (span + secs) * 3600.0);
}

/// The pace divided by `factor`: real time per forecast time, learnt from earlier forecasts of
/// this kind (see `crate::prognose`).
pub fn calibrate(s: &mut Stock, factor: f64) {
    if let Some(r) = s.rate.filter(|_| factor > 0.0 && factor != 1.0) {
        set_rate(s, r / factor);
    }
}

/// Sets the pace; the weight used per hour follows it (scaled with it, or from the weight of
/// one piece where no use had a weight yet).
fn set_rate(s: &mut Stock, rate: f64) {
    s.weight_per_h = match (s.rate, s.weight_per_h) {
        (Some(old), Some(w)) if old > 0.0 => Some(w * rate / old),
        _ => s.weight.filter(|_| s.count > 0).map(|w| w / s.count as f64 * rate),
    };
    s.rate = Some(rate);
}

/// HP and SP readings (time, HP share, SP share) kept for judging the uses: a use is judged a few
/// seconds after it was seen, over at most `MAX_LOOK` seconds before.
const VITALS_KEEP: f64 = 120.0;
/// Two readings further apart than this do not show what happened in between.
const STEP_GAP: f64 = 3.0;
/// Readings looked at for a use: from the inventory read that still showed the old count to a
/// tick after the one that showed the new count, in case the bar is drawn a moment after the
/// count. Not wider: the windows of neighbouring reads would share the rises of other potions.
const LOOK_AFTER: f64 = 0.8;
/// Longer gaps between two inventory reads hold too much regeneration to tell a potion apart.
const MAX_LOOK: f64 = 20.0;
/// Rises (share of the maximum) that count as a potion at least. A Blue Herb gives a Sage with
/// high INT 3 to 7 % of its SP, a Red Potion a Sage 1.5 to 3 % of its HP. Natural regeneration
/// is learnt from the gaps without any use and raises these where it is strong (Magnificat).
const SP_JUMP: f64 = 0.025;
const HP_JUMP: f64 = 0.015;
/// Share of a window the readings of both bars must cover to judge it.
const COVER: f64 = 0.6;
/// Gaps without any use that are needed before uses are judged, and how many are kept.
const QUIET_MIN: usize = 6;
const QUIET_KEEP: usize = 40;

/// Watches the counts of one character's items, and the HP and SP bars around their uses.
#[derive(Clone, Debug, Default)]
pub struct PotWatch {
    items: Vec<Tracked>,
    uses: Vec<Use>,
    next_id: u64,
    /// Time of the last inventory read.
    last_read: Option<f64>,
    vitals: VecDeque<(f64, Option<f64>, Option<f64>)>,
    /// Gaps between two inventory reads in which no count dropped, waiting for the readings after
    /// them; and the largest rise of SP and HP in each judged one (regeneration).
    waiting: Vec<(f64, f64)>,
    quiet: VecDeque<(f64, f64)>,
    /// The items that went down at the last inventory read (id, pieces), and the inventory
    /// weight read with the read before.
    last_drops: Vec<(u64, u32)>,
    last_weight: Option<(f64, u32)>,
    /// Hunting seconds in which the counts were watched, and the uses confirmed (item, pieces),
    /// since the last `take_watched`: what the consumption log learns from.
    watched: f64,
    fresh: Vec<(Sig, u32)>,
    /// When the potion tab was last read whole (see `whole_tab`).
    whole_at: Option<f64>,
}

/// Whether a read of the inventory grid (`icons`: the slots that hold an item, `classic`: the
/// classic look with five rows) shows the whole potion tab: a row of it is empty, so nothing is
/// scrolled away below or above.
pub fn whole_tab(icons: &[Sig], classic: bool) -> bool {
    let rows = if classic { CLASSIC_ROWS } else { ROWS };
    (icons.len() as i32) <= (rows - 1) * COLS
}

/// How long the uses of the last hours are looked at.
const RATE_WINDOW: f64 = 3.0 * 3600.0;

/// The largest rise of one bar from a reading to the next that ends in the window `a..=b`, and
/// the share of the window the readings cover.
fn rise(readings: &VecDeque<(f64, Option<f64>, Option<f64>)>, a: f64, b: f64, sp: bool) -> (f64, f64) {
    let (mut best, mut covered) = (0.0f64, 0.0);
    let mut prev: Option<(f64, f64)> = None;
    for &(t, hp, spv) in readings {
        let Some(v) = (if sp { spv } else { hp }) else { continue };
        if let Some((t0, v0)) = prev.filter(|(t0, _)| t - t0 <= STEP_GAP) {
            covered += (t.min(b) - t0.max(a)).max(0.0);
            if t > a && t <= b {
                best = best.max(v - v0);
            }
        }
        prev = Some((t, v));
    }
    (best, if b > a { covered / (b - a) } else { 0.0 })
}

impl PotWatch {
    /// The counts read now; `hunting`: autohunt on (only then a drop counts as use).
    pub fn observe(&mut self, now: f64, slots: &[Slot], hunting: bool) {
        let icons: Vec<Sig> = slots.iter().map(|s| s.sig).collect();
        self.observe_with(now, slots, &icons, hunting);
    }

    /// Like `observe`, with the icons of all slots that hold an item (`icons`): an item whose
    /// count could not be read while its icon is still there is not used up.
    pub fn observe_with(&mut self, now: f64, slots: &[Slot], icons: &[Sig], hunting: bool) {
        // Each item read is matched to one tracked item: the one in the same slot if it looks the
        // same (similar icons sit side by side), else the most similar one not matched yet.
        let mut used = vec![false; self.items.len()];
        let mut new_uses = Vec::new();
        let mut drops = 0;
        self.last_drops.clear();
        if let Some(l) = self.last_read.filter(|l| hunting && now - l <= MAX_GAP) {
            self.watched += now - l;
        }
        for s in slots {
            // Never an item the client's data says is another one (see `alike`).
            let name = item_name(&s.sig);
            let fits = |t: &Tracked| alike(&t.sig, t.name, &s.sig, name);
            let same_slot = self.items.iter().position(|t| t.index == s.index && fits(t)).filter(|&i| !used[i]);
            let nearest = || (0..self.items.len()).filter(|&i| !used[i] && fits(&self.items[i])).min_by_key(|&i| distance(&self.items[i].sig, &s.sig));
            match same_slot.or_else(nearest) {
                Some(i) => {
                    used[i] = true;
                    let t = &mut self.items[i];
                    // First read unclear, now clearly a known item: it is that one from now on.
                    if t.name.is_none() && name.is_some() {
                        (t.sig, t.name, t.piece) = (s.sig, name, piece_weight(&s.sig));
                    }
                    if s.count < t.count {
                        drops += 1;
                        self.last_drops.push((t.id, t.count - s.count));
                    }
                    // A drop counts as use once the next read does not bounce back above it.
                    if let Some((from, at, before, n)) = t.pending {
                        if s.count <= t.count {
                            new_uses.push(Use { id: t.id, from, at, n, shared: false, judged: false });
                        } else {
                            let _ = before;
                        }
                        t.pending = None;
                    }
                    if hunting && s.count < t.count && t.count - s.count <= MAX_STEP && now - t.at <= MAX_GAP {
                        t.pending = Some((t.at, now, t.count, t.count - s.count));
                    } else if hunting && s.count > t.count && s.count - t.count <= MAX_STEP && now - t.at <= MAX_GAP {
                        t.gains.push(now);
                    }
                    t.gains.retain(|g| now - g <= RATE_WINDOW);
                    t.count = s.count;
                    t.at = now;
                    t.index = s.index;
                    t.icon = s.icon.clone();
                }
                None => {
                    self.next_id += 1;
                    self.items.push(Tracked {
                        id: self.next_id,
                        index: s.index,
                        sig: s.sig,
                        count: s.count,
                        at: now,
                        icon: s.icon.clone(),
                        votes: Votes::default(),
                        name,
                        piece: piece_weight(&s.sig),
                        unit_votes: Vec::new(),
                        missing: None,
                        pending: None,
                        gains: Vec::new(),
                    });
                    used.push(true);
                }
            }
        }
        // An item that is no longer there while most of the others are (same tab open): used up.
        let recent: Vec<usize> = (0..self.items.len()).filter(|&i| now - self.items[i].at <= 300.0 || used[i]).collect();
        let back = recent.iter().filter(|&&i| used[i]).count();
        // Only when its icon is gone too, and on three reads in a row over 20 s at least: one
        // unreadable count or a tooltip over the slot is no used-up stack.
        if back >= 3 && back * 2 >= recent.len() {
            let icons: Vec<(&Sig, Option<&str>)> = icons.iter().map(|s| (s, item_name(s))).collect();
            for &i in &recent {
                if used[i] {
                    self.items[i].missing = None;
                    continue;
                }
                let t = &mut self.items[i];
                if icons.iter().any(|(s, n)| alike(s, *n, &t.sig, t.name)) {
                    t.missing = None;
                    continue;
                }
                let (first, n) = t.missing.unwrap_or((now, 0));
                t.missing = Some((first, n + 1));
                if n + 1 >= 3 && now - first >= 20.0 {
                    if t.count > 0 {
                        drops += 1;
                    }
                    t.count = 0;
                    t.at = now;
                    t.missing = None;
                }
            }
        }
        // Two items gone down in one gap: a rise of the bars could come from either.
        for mut u in new_uses {
            u.shared = drops > 1;
            if let Some(t) = self.items.iter().find(|t| t.id == u.id) {
                self.fresh.push((t.sig, u.n));
            }
            self.uses.push(u);
        }
        if let Some(last) = self.last_read.filter(|l| hunting && drops == 0 && now - l <= MAX_LOOK) {
            self.waiting.push((last, now));
        }
        self.last_read = Some(now);
        self.uses.retain(|u| now - u.at <= RATE_WINDOW);
        self.items.retain(|t| now - t.at <= 6.0 * 3600.0);
        let ids: Vec<u64> = self.items.iter().map(|t| t.id).collect();
        self.uses.retain(|u| ids.contains(&u.id));
        self.judge(now);
    }

    /// The hunting seconds in which the counts were watched since the last call, and the uses
    /// confirmed in them (item, pieces).
    pub fn take_watched(&mut self) -> (f64, Vec<(Sig, u32)>) {
        (std::mem::take(&mut self.watched), std::mem::take(&mut self.fresh))
    }

    /// The inventory weight read with the counts just observed, for items whose weight is not
    /// known (`piece_weight`): when exactly one item went down by `n` pieces and the weight fell
    /// by a multiple of `n`, that is the weight of one piece (a pickup in the same gap would show
    /// as some other value, see `unit_weight`).
    pub fn weight(&mut self, now: f64, weight: Option<u32>) {
        if let (Some(w), Some((t0, w0)), [(id, n)]) = (weight, self.last_weight, self.last_drops.as_slice()) {
            let d = w0 as i64 - w as i64;
            if now - t0 <= MAX_LOOK && d > 0 && d % *n as i64 == 0 {
                let unit = (d / *n as i64) as u32;
                if (1..=50).contains(&unit) {
                    if let Some(t) = self.items.iter_mut().find(|t| t.id == *id) {
                        match t.unit_votes.iter_mut().find(|v| v.0 == unit) {
                            Some(v) => v.1 += 1,
                            None => t.unit_votes.push((unit, 1)),
                        }
                    }
                }
            }
        }
        self.last_weight = weight.map(|w| (now, w));
    }

    /// The HP and SP shares read now (`None`: unreadable), every tick.
    pub fn vitals(&mut self, now: f64, hp: Option<f64>, sp: Option<f64>) {
        if hp.is_some() || sp.is_some() {
            self.vitals.push_back((now, hp, sp));
        }
        while self.vitals.front().is_some_and(|v| v.0 < now - VITALS_KEEP) {
            self.vitals.pop_front();
        }
        self.judge(now);
    }

    /// The smallest rises of SP and HP that count as a potion: above the minimum and clearly
    /// above what regeneration brings in the gaps without any use.
    fn thresholds(&self) -> Option<(f64, f64)> {
        if self.quiet.len() < QUIET_MIN {
            return None;
        }
        let high = |sp: bool| {
            let mut v: Vec<f64> = self.quiet.iter().map(|q| if sp { q.0 } else { q.1 }).collect();
            v.sort_by(f64::total_cmp);
            v[v.len() * 4 / 5]
        };
        Some((SP_JUMP.max(1.3 * high(true)), HP_JUMP.max(1.3 * high(false))))
    }

    /// Looks at the bars around the gaps and uses whose readings are complete now.
    fn judge(&mut self, now: f64) {
        let mut ready = Vec::new();
        self.waiting.retain(|w| {
            let done = now >= w.1 + LOOK_AFTER;
            if done {
                ready.push(*w);
            }
            !done
        });
        for (a, b) in ready {
            let b = b + LOOK_AFTER;
            let ((sp, sp_cov), (hp, hp_cov)) = (rise(&self.vitals, a, b, true), rise(&self.vitals, a, b, false));
            if sp_cov >= COVER && hp_cov >= COVER {
                self.quiet.push_back((sp, hp));
                if self.quiet.len() > QUIET_KEEP {
                    self.quiet.pop_front();
                }
            }
        }
        let limits = self.thresholds();
        for u in self.uses.iter_mut().filter(|u| !u.judged && now >= u.at + LOOK_AFTER) {
            u.judged = true;
            let Some(t) = self.items.iter_mut().find(|t| t.id == u.id) else { continue };
            let (a, b) = (u.from, u.at + LOOK_AFTER);
            let ((sp, sp_cov), (hp, hp_cov)) = (rise(&self.vitals, a, b, true), rise(&self.vitals, a, b, false));
            if sp_cov.max(hp_cov) < 0.2 {
                t.votes.blind += 1;
                continue;
            }
            if u.shared || u.at - u.from > MAX_LOOK {
                continue;
            }
            let Some((sp_min, hp_min)) = limits.filter(|_| sp_cov >= COVER && hp_cov >= COVER) else { continue };
            // Both bars rising at once (both potions drunk in one moment, a heal): says nothing.
            match (sp >= sp_min, hp >= hp_min) {
                (true, true) => {}
                (true, false) => (t.votes.sp, t.votes.judged) = (t.votes.sp + 1, t.votes.judged + 1),
                (false, true) => (t.votes.hp, t.votes.judged) = (t.votes.hp + 1, t.votes.judged + 1),
                (false, false) => t.votes.judged += 1,
            }
        }
    }

    /// Pieces of the item used up while hunting lately.
    fn used(&self, t: &Tracked) -> u32 {
        self.uses.iter().filter(|u| u.id == t.id).map(|u| u.n).sum()
    }

    /// Picked up while hunting about as often as it went down: loot that the character found
    /// (and maybe misread now and then), not what its autopot drinks; known potions too (a
    /// Knight that finds Blue Herbs never drinks them). A potion the bars show the autopot to
    /// drink stays its own while its uses clearly outnumber the finds (Blue Herbs found while
    /// drinking them).
    fn is_loot(&self, t: &Tracked) -> bool {
        let (n, found) = (self.used(t), t.gains.len() as u32);
        let drunk = matches!(classify(t.votes, &t.sig), Some(PotKind::Sp | PotKind::Hp)) && n >= 2 * found;
        found > 0 && n < 4 * found && !drunk
    }

    /// Items used up while hunting lately (at least twice), most used first.
    pub fn consumables(&self) -> Vec<Consumable> {
        let mut out = Vec::new();
        for t in &self.items {
            let n = self.used(t);
            if n >= 2 {
                let loot = self.is_loot(t);
                let kind = if loot { Some(PotKind::Other) } else { classify(t.votes, &t.sig) };
                let promising = kind.is_none() && promising(t.votes);
                out.push(Consumable { sig: t.sig, icon: t.icon.clone(), count: t.count, uses: n, kind, loot, promising });
            }
        }
        out.sort_by(|a, b| b.uses.cmp(&a.uses));
        out
    }

    /// Known potions in the inventory (read lately, not loot) with their kind: a second SP item
    /// set in the autopot waits until the first runs out (Blue Herbs behind Cheese), so its uses
    /// cannot show it yet.
    pub fn known_in_stock(&self, now: f64) -> Vec<(Sig, PotKind)> {
        self.items
            .iter()
            .filter(|t| t.count > 0 && now - t.at <= 120.0 && !self.is_loot(t) && t.gains.is_empty())
            .filter_map(|t| match known_kind(&t.sig) {
                Some(k @ (PotKind::Sp | PotKind::Hp)) => Some((t.sig, k)),
                _ => None,
            })
            .collect()
    }

    /// Items picked up while hunting lately and hardly used up: loot (Honey or Blue Herbs found
    /// on the way), whatever was concluded about them before.
    pub fn looted(&self) -> Vec<Sig> {
        self.items.iter().filter(|t| self.is_loot(t)).map(|t| t.sig).collect()
    }

    /// The tracked item that is `sig`.
    fn find(&self, sig: &Sig) -> Option<&Tracked> {
        let name = item_name(sig);
        self.items.iter().filter(|t| alike(&t.sig, t.name, sig, name)).min_by_key(|t| distance(&t.sig, sig))
    }

    /// Pieces of the item `sig` used up and pickups of it while hunting lately.
    pub fn uses_and_finds(&self, sig: &Sig) -> (u32, u32) {
        self.find(sig).map_or((0, 0), |t| (self.used(t), t.gains.len() as u32))
    }

    /// The item `sig`: (an id that tells items apart, icon, count) as last read.
    pub fn item(&self, sig: &Sig) -> Option<(u64, Rgba, u32)> {
        self.find(sig).map(|t| (t.id, t.icon.clone(), t.count))
    }

    /// The items `sigs` taken together, each counted once (two signatures of one icon are one
    /// item); `None` when none of them was read yet.
    pub fn stock(&self, sigs: &[Sig], now: f64) -> Option<Stock> {
        let mut found: Vec<&Tracked> = Vec::new();
        for sig in sigs {
            if let Some(t) = self.find(sig).filter(|t| !found.iter().any(|f| f.id == t.id)) {
                found.push(t);
            }
        }
        self.stock_of(&found, now)
    }

    /// The potion tab was read whole now (`whole_tab`).
    pub fn saw_whole_tab(&mut self, now: f64) {
        self.whole_at = Some(now);
    }

    /// Like `stock`, and none of them left where the whole potion tab was read lately without
    /// any of them: used up or taken out. Not "not seen yet": I-Farm-Everything's Blue Herbs
    /// were gone, and after a restart of the tracker its SP-Pots said "noch nicht gesehen" with
    /// the inventory open in front of it.
    pub fn stock_seen(&self, sigs: &[Sig], now: f64) -> Option<Stock> {
        self.stock(sigs, now).or_else(|| {
            let at = self.whole_at.filter(|at| !sigs.is_empty() && now - at <= 120.0)?;
            Some(Stock { count: 0, rate: None, age: now - at, parts: Vec::new(), weight: Some(0.0), weight_per_h: None, uses: 0, span: 0.0 })
        })
    }

    /// The elemental converters seen lately, by element: (icon, count as last read, pieces used
    /// while hunting). The four scrolls look too much alike for `find`, so they go by the
    /// element each icon shows.
    pub fn converters(&self) -> Vec<(Element, Rgba, u32, u32)> {
        let mut out: Vec<(Element, Rgba, u32, u32)> = Vec::new();
        for t in &self.items {
            let Some(e) = converter(&t.sig) else { continue };
            let used: u32 = self.uses.iter().filter(|u| u.id == t.id).map(|u| u.n).sum();
            match out.iter_mut().find(|c| c.0 == e) {
                // One element in two places (a stack moved, a second stack): together.
                Some(c) => (c.2, c.3) = (c.2 + t.count, c.3 + used),
                None => out.push((e, t.icon.clone(), t.count, used)),
            }
        }
        out
    }

    /// The converters of the `elements` taken together, like `stock`. Their pace is fixed by the
    /// game: one lasts `CONVERTER_SECS`, so the autohunt takes three an hour while hunting. A
    /// pace measured from the uses said one per 24 minutes for I-Farm-Everything (18 in 7.1
    /// hours, 16.10.2026), and 49 converters "reicht ~19 h" where the game gives 16 h 20 min.
    pub fn converter_stock(&self, elements: &[Element], now: f64) -> Option<Stock> {
        let found: Vec<&Tracked> = self.items.iter().filter(|t| converter(&t.sig).is_some_and(|e| elements.contains(&e))).collect();
        let mut stock = self.stock_of(&found, now)?;
        stock.rate = Some(3600.0 / CONVERTER_SECS);
        stock.weight_per_h = None;
        (stock.uses, stock.span) = (0, 0.0);
        Some(stock)
    }

    fn stock_of(&self, found: &[&Tracked], now: f64) -> Option<Stock> {
        if found.is_empty() {
            return None;
        }
        let ids: Vec<u64> = found.iter().map(|t| t.id).collect();
        let parts: Vec<u32> = found.iter().map(|t| t.count).collect();
        let count = parts.iter().sum();
        let age = found.iter().map(|t| now - t.at).fold(0.0f64, f64::max);
        let uses: Vec<&Use> = self.uses.iter().filter(|u| ids.contains(&u.id)).collect();
        let span = uses.iter().map(|u| u.at).min_by(f64::total_cmp).map(|first| (now - first).max(900.0));
        let pieces: u32 = uses.iter().map(|u| u.n).sum();
        let rate = span.filter(|_| uses.len() >= 2).map(|span| pieces as f64 / span * 3600.0);
        // Weights need the weight per piece of every item counted (and of every item used).
        let unit = |id: u64| self.items.iter().find(|t| t.id == id).and_then(|t| t.unit_weight());
        let weight = ids.iter().zip(&parts).map(|(id, n)| unit(*id).map(|u| u as f64 * *n as f64)).sum::<Option<f64>>();
        let weight_per_h = match (span, rate) {
            (Some(span), Some(_)) => uses.iter().map(|u| unit(u.id).map(|w| w as f64 * u.n as f64)).sum::<Option<f64>>().map(|w| w / span * 3600.0),
            _ => None,
        };
        Some(Stock { count, rate, age, parts, weight, weight_per_h, uses: pieces, span: span.unwrap_or(0.0) })
    }

    /// The item `sig`: (count, used per hour, seconds since it was last seen).
    pub fn status(&self, sig: &Sig, now: f64) -> Option<(u32, Option<f64>, f64)> {
        self.stock(std::slice::from_ref(sig), now).map(|s| (s.count, s.rate, s.age))
    }
}

/// Whether the inventory is open (`None`: not seen) with the tab of the potions in front: only
/// the icon of the tab in front is coloured, the others are grey.
pub fn potion_tab(frame: &Rgba) -> Option<bool> {
    let (zx, zy) = find_zeny_label(frame)?;
    let (zx, zy) = (zx as i32, zy as i32);
    let mut coloured = 0;
    for y in zy - 132..zy - 108 {
        for x in zx - 140..zx - 120 {
            if let Some(p) = px(frame, x, y) {
                if p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) > 60 {
                    coloured += 1;
                }
            }
        }
    }
    Some(coloured >= 15)
}

/// Seconds until the inventory weight reaches `limit`, from `w` now and the measured net change
/// `net` per second, which includes the potions the autopot drinks: each kind of potion
/// (`lasts` seconds until it is used up, `per_s` weight it takes off per second) stops taking
/// weight off when it runs out, so a character that pots a lot gets heavier faster from then on,
/// and one above the limit only because of its potions comes below it while drinking them.
/// `None`: the weight does not reach the limit.
pub fn time_to_limit(w: f64, limit: f64, net: f64, pots: &[(f64, f64)]) -> Option<f64> {
    let mut ends: Vec<(f64, f64)> = pots.iter().copied().filter(|p| p.0 >= 0.0 && p.1 > 0.0).collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut t, mut cur, mut rate) = (0.0f64, w, net);
    for (end, per_s) in ends.into_iter().chain(std::iter::once((f64::INFINITY, 0.0))) {
        if rate > 0.0 {
            if cur >= limit {
                return Some(t);
            }
            let at = t + (limit - cur) / rate;
            if at <= end {
                return Some(at);
            }
        }
        if end.is_infinite() {
            return None;
        }
        cur += rate * (end - t);
        t = end;
        rate += per_s;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    #[test]
    fn found_items_and_misread_counts_are_no_potions() {
        let slot = |count| Slot { index: 0, sig: sig(RED_POTION), count, icon: Rgba::new(24, 24) };
        let honey = "fdfcfcfbf7e7f0e9e0eee3d5eadaaac4a88ae2cbc2cba89a8e6e6d";
        let found = |count| Slot { index: 1, sig: sig(honey), count, icon: Rgba::new(24, 24) };
        // A misread count that bounces back is no use.
        let mut w = PotWatch::default();
        for (k, n) in [100, 100, 97, 100, 100, 96, 100, 100].iter().enumerate() {
            w.observe(k as f64 * 10.0, &[slot(*n)], true);
        }
        assert!(w.consumables().is_empty(), "{:?}", w.consumables().iter().map(|c| c.uses).collect::<Vec<_>>());
        // Honey picked up while hunting (and read lower twice): loot, not a heal item.
        let mut v = PotWatch::default();
        for (k, n) in [5, 6, 6, 4, 4, 7, 7, 5, 5, 8, 8].iter().enumerate() {
            v.observe(k as f64 * 10.0, &[found(*n)], true);
        }
        let c = v.consumables();
        assert_eq!(c.len(), 1);
        assert!(c[0].loot);
        assert_eq!(c[0].kind, Some(PotKind::Other));
    }

    #[test]
    fn sees_every_item_icon_also_without_a_count() {
        crate::skip_without_fixtures!();
        let f = fixture("inventory_items_herbs.png");
        let slots = read_slots(&f);
        let icons = icons(&f);
        assert_eq!(icons.len(), slots.len(), "{} icons, {} counts", icons.len(), slots.len());
        assert!(slots.iter().all(|s| icons.iter().any(|i| distance(i, &s.sig) <= SAME_ITEM)));
    }

    #[test]
    fn sees_which_tab_of_the_inventory_is_in_front() {
        crate::skip_without_fixtures!();
        let mut f = fixture("inventory_items_herbs.png");
        assert_eq!(potion_tab(&f), Some(true));
        // Another tab in front: the potion icon turns grey.
        let (zx, zy) = crate::inventory::find_zeny_label(&f).unwrap();
        for y in zy - 132..zy - 108 {
            for x in zx - 140..zx - 120 {
                let p = f.px(x, y);
                let g = ((p[0] as u32 + p[1] as u32 + p[2] as u32) / 3) as u8;
                let i = ((y * f.w + x) * 4) as usize;
                f.data[i..i + 3].copy_from_slice(&[g, g, g]);
            }
        }
        assert_eq!(potion_tab(&f), Some(false));
        assert_eq!(potion_tab(&Rgba::new(800, 600)), None);
    }

    #[test]
    fn reads_the_classic_inventory() {
        crate::skip_without_fixtures!();
        let f = fixture("inventory_classic.png");
        let wins = crate::basicinfo::windows(&f);
        let inv: Vec<(i32, i32)> = wins.iter().copied().filter(|&at| classic_inventory(&f, at)).collect();
        assert_eq!(inv.len(), 1, "{:?}", wins);
        let at = inv[0];
        assert!(classic_potion_tab(&f, at));
        let counts: Vec<u32> = read_grid(&f, (at.0 + CLASSIC_FIRST.0, at.1 + CLASSIC_FIRST.1), CLASSIC_ROWS).iter().map(|s| s.count).collect();
        assert_eq!(counts, vec![3, 1, 1, 1, 1, 1, 63, 8, 9, 4, 7, 2, 2, 2, 1, 1, 26, 14]);
        assert_eq!(grid_icons(&f, (at.0 + CLASSIC_FIRST.0, at.1 + CLASSIC_FIRST.1), CLASSIC_ROWS).len(), counts.len());
        // The character window is none.
        for name in ["basicinfo_short.png", "basicinfo_full.png"] {
            let g = fixture(name);
            assert!(crate::basicinfo::windows(&g).iter().all(|&at| !classic_inventory(&g, at)), "{name}");
        }
        // The game's own inventory is the same window with the Zeny line below: the same slots.
        let own = fixture("inventory_items_herbs.png");
        let at = crate::basicinfo::windows(&own).into_iter().find(|&at| classic_inventory(&own, at)).unwrap();
        let (zx, zy) = find_zeny_label(&own).unwrap();
        assert_eq!((at.0 + CLASSIC_FIRST.0, at.1 + CLASSIC_FIRST.1), (zx as i32 + GRID_DX, zy as i32 + GRID_DY));
    }

    #[test]
    fn potions_the_autopot_drinks_free_weight() {
        let h = 3600.0;
        // No potions known: the plain net rate.
        assert_eq!(time_to_limit(1000.0, 2000.0, 500.0 / h, &[]), Some(2.0 * h));
        assert_eq!(time_to_limit(2100.0, 2000.0, 500.0 / h, &[]), Some(0.0));
        assert_eq!(time_to_limit(1000.0, 2000.0, -100.0 / h, &[]), None);
        // Loot +600/h, potions -800/h for 2 h (net -200/h): from 2100, above the limit only by
        // its potions, down to 1700 after 2 h, then +600/h: full 30 min later.
        let t = time_to_limit(2100.0, 2000.0, -200.0 / h, &[(2.0 * h, 800.0 / h)]).unwrap();
        assert!((t - 2.5 * h).abs() < 1.0, "{}", t / h);
        // Net +100/h while drinking for 1 h, +400/h after: 1900 + 100 = 2000 exactly at 1 h.
        let t = time_to_limit(1900.0, 2000.0, 100.0 / h, &[(1.0 * h, 300.0 / h)]).unwrap();
        assert!((t - 1.0 * h).abs() < 1.0, "{}", t / h);
        // Two kinds that run out one after the other.
        let t = time_to_limit(1000.0, 2000.0, 0.0, &[(1.0 * h, 200.0 / h), (2.0 * h, 300.0 / h)]).unwrap();
        // 0..1 h: 0/h; 1..2 h: +200/h → 1200; after: +500/h → 800 more in 1.6 h.
        assert!((t - 3.6 * h).abs() < 1.0, "{}", t / h);
    }

    #[test]
    fn known_potions_weigh_their_count_at_once() {
        // Items as read in the players' inventories: their weight from the client's item texts.
        assert_eq!(piece_weight(&sig(BLUE_HERB)), Some(7));
        assert_eq!(piece_weight(&sig("fffffffffffffffffff8f8f89493b45f609aa0a2ba847fcf5e5897")), Some(7));
        assert_eq!(piece_weight(&sig(CHEESE)), Some(5));
        assert_eq!(piece_weight(&sig("fffffffffffffffffffef1dafad7aaefc8a0f4d3b2f8e4b5e7bd9b")), Some(5));
        assert_eq!(piece_weight(&sig(RED_POTION)), Some(7));
        assert_eq!(piece_weight(&sig(HONEY)), Some(10));
        assert_eq!(piece_weight(&sig(CARROT)), Some(2));
        assert_eq!(piece_weight(&sig("fffffffaf6f4fcfbfaffffffd3c9bacdc7c3b7b7c4c9c7e5928fb8")), Some(15), "Blue Potion");
        assert_eq!(piece_weight(&sig("fffffffbf7f5fcfbfaffffffddc5b3dac4bbcdb9affdcd9be9956c")), Some(10), "Orange Potion");
        assert_eq!(piece_weight(&sig("fffffffffffff1f1f1f8f8f8c5c8c5c2c4c4b3babdc0cac885908a")), Some(7), "White Herb");
        assert_eq!(piece_weight(&sig("fffffff1f4e7eff3defdf9ecf1d6989b9951eec388f9eea5cb9c56")), Some(30), "Yggdrasil Berry");
        // No potion, or none the table knows: no weight from it.
        assert_eq!(piece_weight(&sig(FLY_WING)), None);
        assert_eq!(piece_weight(&sig(BLUE_POTION)), None);
        // Entries of different weight are far enough apart for the reads to tell them.
        let all: Vec<(Sig, u32)> = POT_WEIGHTS.iter().map(|(h, _, w)| (sig(h), *w)).collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert!(a.1 == b.1 || distance(&a.0, &b.0) > KNOWN_NEAR, "{} {}", sig_hex(&a.0), sig_hex(&b.0));
            }
        }
        // 200 Blue Herbs and 40 Cheese weigh 1,600 from the first read on, no weight read needed.
        let mut w = PotWatch::default();
        let herbs = Slot { index: 0, sig: sig(BLUE_HERB), count: 200, icon: Rgba::new(24, 24) };
        let cheese = Slot { index: 1, sig: sig(CHEESE), count: 40, icon: Rgba::new(24, 24) };
        w.observe(0.0, &[herbs, cheese], true);
        let st = w.stock(&[sig(BLUE_HERB), sig(CHEESE)], 0.0).unwrap();
        assert_eq!(st.weight, Some(1600.0));
        assert_eq!(st.weight_now(), Some(1600.0));
    }

    #[test]
    fn measures_the_weight_of_an_unknown_item() {
        // An item the table does not know (the made-up Blue Potion): its weight per piece from
        // the inventory weight as it is taken.
        let slot = |count| Slot { index: 0, sig: sig(BLUE_POTION), count, icon: Rgba::new(24, 24) };
        let mut w = PotWatch::default();
        let (mut now, mut count, mut weight) = (0.0, 200, 2000u32);
        for k in 0..12 {
            w.observe(now, &[slot(count)], true);
            w.weight(now, Some(weight));
            now += 8.0;
            count -= 1;
            // Every third gap a pickup (+13) comes in the same moment: another value.
            weight = weight - 7 + if k % 3 == 2 { 13 } else { 0 };
        }
        let st = w.stock(&[sig(BLUE_POTION)], now).unwrap();
        assert_eq!(st.weight, Some(7.0 * st.count as f64));
        assert!(st.weight_per_h.unwrap() > 0.0);
    }

    #[test]
    fn reads_the_counts_of_the_inventory() {
        crate::skip_without_fixtures!();
        let counts: Vec<u32> = read_slots(&fixture("inventory_items_bianca.png")).iter().map(|s| s.count).collect();
        assert_eq!(counts, vec![3, 2, 9, 10, 14, 8, 10, 4, 1, 1, 12, 10, 8, 5, 1, 1, 1, 4, 3, 8, 6, 37, 1, 5, 21, 13, 1]);
        let sage: Vec<u32> = read_slots(&fixture("inventory_items_sage.png")).iter().map(|s| s.count).collect();
        assert_eq!(sage, vec![1, 300, 40, 20, 20, 35, 58, 1, 12]);
        let big: Vec<u32> = read_slots(&fixture("inventory_items_farm.png")).iter().map(|s| s.count).collect();
        assert_eq!(&big[..7], &[103, 71, 3, 5, 3, 27, 9]);
        // "119" runs under the next slot, whose icon covers the right side of the 9.
        let herbs: Vec<u32> = read_slots(&fixture("inventory_items_herbs.png")).iter().map(|s| s.count).collect();
        assert_eq!(herbs, vec![1, 300, 16, 20, 14, 57, 2, 6, 5, 3, 1, 119, 1, 1, 1]);
        assert!(read_slots(&Rgba::new(800, 600)).is_empty());
    }

    /// A count's third digit reaches under the next slot's icon, which the client draws after
    /// it. The real "119" with its 9 swapped for every digit, the next icon over the right two
    /// columns down to its bottom row (its outline dark): each reads whole. Until 1.3.249 a digit
    /// that lost pixels there was no digit and the count ended before it ("288" read "28").
    #[test]
    fn reads_the_third_digit_under_the_next_icon() {
        crate::skip_without_fixtures!();
        let f = fixture("inventory_items_herbs.png");
        let (zx, zy) = find_zeny_label(&f).unwrap();
        // Slot 11: row 1, column 4.
        let (bx, by) = (zx as i32 + GRID_DX + 4 * PITCH, zy as i32 + GRID_DY + PITCH);
        assert_eq!(read_count(&f, bx, by), Some(119));
        let (x0, y0) = (bx + COUNT_DX + 2 * CELL, by + COUNT_DY);
        for (d, rows) in GLYPHS.iter().filter(|(c, _)| c.is_ascii_digit()) {
            let rows = &rows[3..12];
            let pad = 6 - rows[0].len();
            let mut g = f.clone();
            for y in 0..9 {
                for x in 0..6 {
                    let p = match (x, y) {
                        (4, 0..=7) => [40, 30, 20, 255],
                        (5, 0..=7) => [181, 115, 66, 255],
                        _ if x >= pad && rows[y].as_bytes()[x - pad] == b'#' => [0, 0, 0, 255],
                        _ => [255, 255, 255, 255],
                    };
                    let i = (((y0 + y as i32) as u32 * g.w + (x0 + x as i32) as u32) * 4) as usize;
                    g.data[i..i + 4].copy_from_slice(&p);
                }
            }
            assert_eq!(read_count(&g, bx, by), Some(110 + d.to_digit(10).unwrap()), "{d}");
        }
    }

    /// The counts of the inventory in a picture, the game's own look or the classic one.
    fn counts_of(f: &Rgba) -> Vec<(usize, u32)> {
        let slots = match find_zeny_label(f) {
            Some(_) => read_slots(f),
            None => {
                let at = crate::basicinfo::windows(f).into_iter().find(|&at| classic_inventory(f, at)).unwrap();
                read_grid(f, (at.0 + CLASSIC_FIRST.0, at.1 + CLASSIC_FIRST.1), CLASSIC_ROWS)
            }
        };
        slots.iter().map(|s| (s.index, s.count)).collect()
    }

    /// Players' inventories of 19.10.2026: "130" with the next slot's "2890" over the right of
    /// its 0 (3e45a7ee, read "13" and "90" until 1.3.249); counts from 1000 on, which the client
    /// starts over the icon ("21376" of 3e6f8a44 read "376", the four stacks "1026" … of
    /// 169eec6f read "26" …); and the mouse pointer right of a "1" (47da25ab, under the tooltip
    /// "First Aid Box"): that count is not read rather than maybe cut short, its icon stays.
    #[test]
    fn reads_long_counts_whole_or_not_at_all() {
        crate::skip_without_fixtures!();
        let values = |name: &str| counts_of(&fixture(name)).into_iter().map(|(_, n)| n).collect::<Vec<u32>>();
        assert_eq!(values("inventory_counts_130_2890.png"), vec![1, 28, 95, 130, 2890, 5, 25, 1, 25, 25, 1, 26, 51, 7, 3]);
        assert_eq!(values("inventory_counts_21376.png"), vec![7, 49, 3, 4, 9, 14, 14, 5, 25, 1, 21376, 2, 7, 1, 40, 5, 5, 5, 20, 20, 2]);
        assert_eq!(values("inventory_counts_1026_classic.png"), vec![4, 13, 1026, 1025, 1021, 1050, 43, 20]);
        let f = fixture("inventory_counts_pointer_classic.png");
        let read = counts_of(&f);
        assert_eq!(read.len(), 19, "{read:?}");
        assert!(read.iter().all(|&(i, _)| i != 5), "{read:?}");
        assert_eq!(read[..6], [(0, 10), (1, 66), (2, 6), (3, 29), (4, 15), (6, 71)]);
        let at = crate::basicinfo::windows(&f).into_iter().find(|&at| classic_inventory(&f, at)).unwrap();
        assert_eq!(grid_icons(&f, (at.0 + CLASSIC_FIRST.0, at.1 + CLASSIC_FIRST.1), CLASSIC_ROWS).len(), 20);
    }

    #[test]
    fn finds_the_potion_that_is_used_up() {
        crate::skip_without_fixtures!();
        let slots = read_slots(&fixture("inventory_items_sage.png"));
        let mut w = PotWatch::default();
        let mut now = 0.0;
        let mut counts: Vec<Slot> = slots.clone();
        w.observe(now, &counts, true);
        // The 300-stack goes down one by one while hunting, the rest stays.
        for _ in 0..6 {
            now += 30.0;
            counts[1].count -= 1;
            w.observe(now, &counts, true);
        }
        // The next read confirms the last drop (a misread count would bounce back).
        now += 30.0;
        w.observe(now, &counts, true);
        let used = w.consumables();
        assert_eq!(used.len(), 1);
        assert_eq!((used[0].count, used[0].uses), (294, 6));
        let (count, rate, age) = w.status(&used[0].sig, now).unwrap();
        assert_eq!((count, age), (294, 0.0));
        assert!((rate.unwrap() - 6.0 / 900.0 * 3600.0).abs() < 1e-6);
        // Standing in town: no use counted.
        counts[1].count -= 1;
        w.observe(now + 30.0, &counts, false);
        assert_eq!(w.consumables()[0].uses, 6);
        assert_eq!(sig_from_hex(&sig_hex(&used[0].sig)), Some(used[0].sig));
        // The last one used: the slot is gone while the others are still there.
        let pot = used[0].sig;
        let rest: Vec<Slot> = counts.iter().enumerate().filter(|(i, _)| *i != 1).map(|(_, s)| s.clone()).collect();
        // One read without it says nothing yet (a tooltip over the slot, a misread count); three
        // reads over 20 s do.
        w.observe(now + 60.0, &rest, true);
        assert_eq!(w.status(&pot, now + 60.0).unwrap().0, 293);
        w.observe(now + 70.0, &rest, true);
        w.observe(now + 80.0, &rest, true);
        assert_eq!(w.status(&pot, now + 80.0).unwrap().0, 0);
        // Its count unreadable but its icon still there (a digit covered by the next slot):
        // not used up, however long.
        let mut u = PotWatch::default();
        u.observe(0.0, &counts, true);
        let icons: Vec<Sig> = counts.iter().map(|s| s.sig).collect();
        for k in 1..10 {
            u.observe_with(k as f64 * 10.0, &rest, &icons, true);
        }
        assert_eq!(u.status(&pot, 90.0).unwrap().0, counts[1].count);
        // Another tab (none of the items there): nothing is taken as used up.
        let mut v = PotWatch::default();
        v.observe(0.0, &slots, true);
        v.observe(30.0, &[], true);
        assert_eq!(v.status(&pot, 30.0).unwrap().0, 300);
    }

    fn sig(hex: &str) -> Sig {
        sig_from_hex(hex).unwrap()
    }

    const BLUE_HERB: &str = "fffffffffffffffffff8f8f89493b45f609aae97bf847fcf664c99";
    const RED_POTION: &str = "fffffffbf7f5fcfbfafffefed5c6bad5c2bcc0a8a4d7a192b86a5a";
    const CARROT: &str = "ffffffffffffeff3e7fffffffcefe39b9571e8cfc9f0966ad6a6a0";
    /// The Fly Wing as read in JustSage's inventory: grey, with the pale blue slot shadow under it.
    const FLY_WING: &str = "ffffffffffffffffffffffff9b9b9bb7b7b7c8cdd6616161636364";
    const FLY_WING_2: &str = "ffffffffffffffffffffffff9b9b9bb7b7b7c8cdd6616161555556";
    const CHEESE: &str = "fffffffffffffffffffef1dafad7aaefc8a0f4d3b2f8e4b5e7bd9c";
    /// Honey as read in Goldpiggies's inventory (found while hunting).
    const HONEY: &str = "fdfcfcfbf7e7f0e9e0eee3d5eadaaac4a88ae2cbc2cba89a8e6e6d";
    /// A made-up event Fly Wing: a teleport item of another colour.
    const EVENT_WING: &str = "ffffffffffffffffffd8e8f8a0c0e870a0e0c8d8f05080c84070b0";
    /// A made-up Blue Potion: a blue bottle on white.
    const BLUE_POTION: &str = "ffffffe6ebfaffffff78a0e65a8cdc78a0e6466ec83c64be466ec8";

    #[test]
    fn the_icon_colour_tells_sp_items_from_hp_items() {
        crate::skip_without_fixtures!();
        // Blue Herb as read in JustSage's inventory, with the small differences between reads.
        assert!(looks_like_sp(&sig(BLUE_HERB)));
        assert!(looks_like_sp(&sig("fffffffffffffffffff8f8f89493b45f609aae97bf847fcf6c59a1")));
        assert!(looks_like_sp(&sig("fffffffffffffffffff8f8f89493b45f609aa0a2ba847fcf5e5897")));
        assert!(looks_like_sp(&sig(BLUE_POTION)));
        // Red Potion, Carrot (HP food) and the grey Fly Wing with the pale blue slot shadow under it.
        assert!(!looks_like_sp(&sig(RED_POTION)));
        assert!(!looks_like_sp(&sig(CARROT)));
        assert!(!looks_like_sp(&sig(FLY_WING)));
        // Warm colours for heal items; blue ones and the grey Fly Wing are none.
        assert!(looks_like_hp(&sig(RED_POTION)));
        assert!(looks_like_hp(&sig(CARROT)));
        assert!(!looks_like_hp(&sig(BLUE_HERB)));
        assert!(!looks_like_hp(&sig(BLUE_POTION)));
        assert!(!looks_like_hp(&sig(FLY_WING)));
        assert!(distance(&sig(BLUE_HERB), &sig("fffffffffffffffffff8f8f89493b45f609aa0a2ba847fcf5e5897")) <= SAME_ITEM);
        assert!(distance(&sig(BLUE_HERB), &sig(BLUE_POTION)) > SAME_ITEM);
        // In the real inventory of the herbs fixture only the Blue Herb (119) and the light blue
        // bottle (2) look like SP items.
        let slots = read_slots(&fixture("inventory_items_herbs.png"));
        let blue: Vec<u32> = slots.iter().filter(|s| looks_like_sp(&s.sig)).map(|s| s.count).collect();
        assert!(blue.contains(&119), "{:?}", blue);
        assert!(!blue.contains(&300) && !blue.contains(&57), "{:?}", blue);
    }

    /// The Fire Converter as read in the farm inventory (15 of them, the "1" reaching into the icon).
    const FIRE_CONVERTER: &str = "fefbf8fbeedefaf3e0fbf6edcd9a88e3ceb2e9e4daebcfafdcc3a4";

    #[test]
    fn converters_are_known_by_their_icon() {
        // Each element by its own icon, and the one read in a real inventory as Fire.
        for (e, h) in CONVERTERS {
            assert_eq!(converter(&sig(h)), Some(e));
        }
        assert_eq!(converter(&sig(FIRE_CONVERTER)), Some(Element::Fire));
        // Read live with the pink glow of a fresh pickup and a neighbour's count at the bottom.
        assert_eq!(converter(&sig("fefbf8fbeedefaf3e0fbf6edcd9a88e3ceb2f7dbdeebcfafddc6ac")), Some(Element::Fire));
        // Items of the player's clients that come closest: an orange potion and a Wind-coloured one.
        assert_eq!(converter(&sig("fffffffbf7f5fcfbfaffffffddc5b3dac4bbcdb9affdcd9beaa17a")), None);
        assert_eq!(converter(&sig("fffffff4efe2f9f9f6fbf4f3c3b3b3eeeae7dee0e9dccec4e3ddd8")), None);
        // The four scrolls lie closer than `SAME_ITEM`, `same` tells them apart by `converter`.
        assert!(distance(&sig(CONVERTERS[0].1), &sig(CONVERTERS[1].1)) <= SAME_ITEM);
        assert!(!same(&sig(CONVERTERS[0].1), &sig(CONVERTERS[1].1)));
        // No potion is a converter, and no converter a potion.
        for h in [BLUE_HERB, RED_POTION, CARROT, FLY_WING, BLUE_POTION, "fffffffffffffffffffef1dafad7aaefc8a0f4d3b2f8e4b5e7bd99"] {
            assert_eq!(converter(&sig(h)), None, "{h}");
        }
        for (_, h) in CONVERTERS {
            assert!(never_a_potion(&sig(h)));
            assert_eq!(known_name(&sig(h)), None);
        }
        assert!(!never_a_potion(&sig(BLUE_HERB)));
        assert_eq!(Element::from_key("wind"), Some(Element::Wind));
        assert_eq!(Element::from_key("Wind"), None);
        assert!(Element::ALL.iter().all(|e| Element::from_key(e.key()) == Some(*e)));
    }

    #[test]
    fn finds_the_converter_in_a_real_inventory() {
        crate::skip_without_fixtures!();
        let slots = read_slots(&fixture("inventory_items_farm.png"));
        let conv: Vec<(usize, u32, Option<Element>)> = slots.iter().filter_map(|s| converter(&s.sig).map(|e| (s.index, s.count, Some(e)))).collect();
        assert_eq!(conv, vec![(9, 15, Some(Element::Fire))]);
        // No other item of any test inventory looks like one.
        for f in ["inventory_items_bianca.png", "inventory_items_herbs.png", "inventory_items_sage.png", "inventory_red_sage.png", "inventory_bianca.png"] {
            let found: Vec<u32> = read_slots(&fixture(f)).iter().filter(|s| converter(&s.sig).is_some()).map(|s| s.count).collect();
            assert!(found.is_empty(), "{f}: {found:?}");
        }
    }

    #[test]
    fn converters_are_counted_and_last_as_long_as_the_game_says() {
        let slot = |index, hex: &str, count| Slot { index, sig: sig(hex), count, icon: Rgba::new(24, 24) };
        let (fire, wind) = (FIRE_CONVERTER, CONVERTERS[3].1);
        let mut w = PotWatch::default();
        // Two elements side by side, each read on its own slot: `same` tells them apart by the
        // element their icons show.
        let mut inv = vec![slot(0, BLUE_HERB, 100), slot(1, fire, 6), slot(2, wind, 4)];
        // One Fire Converter every 20 minutes while hunting, read every 10 s; the SP rises each
        // time (a teleport, regeneration): it must not become an SP potion.
        let mut sp = 0.5;
        // One read more after the last use: a drop counts once the next read confirms it.
        for k in 0..=361 {
            let now = k as f64 * 10.0;
            if k > 0 && k % 120 == 0 {
                inv[1].count -= 1;
                sp += 0.08;
            }
            w.vitals(now, Some(0.9), Some(sp));
            w.observe(now, &inv, true);
        }
        let conv = w.converters();
        assert_eq!(conv.iter().map(|c| (c.0, c.2, c.3)).collect::<Vec<_>>(), vec![(Element::Fire, 3, 3), (Element::Wind, 4, 0)]);
        let s = w.converter_stock(&[Element::Fire], 3600.0).unwrap();
        assert_eq!(s.count, 3);
        // Three an hour: one lasts 20 minutes.
        assert!((s.rate.unwrap() - 3.0).abs() < 1e-9, "{:?}", s.rate);
        assert!(!same(&sig(fire), &sig(wind)) && same(&sig(fire), &sig(FIRE_CONVERTER)));
        assert_eq!(w.converter_stock(&[Element::Fire, Element::Wind], 3600.0).unwrap().count, 7);
        assert_eq!(w.converter_stock(&[Element::Water], 3600.0), None);
        assert!(w.consumables().iter().all(|c| converter(&c.sig).is_none() || c.kind == Some(PotKind::Other)));
        // The last one used up: the stack goes away, the count is 0.
        let mut w2 = PotWatch::default();
        let mut inv = vec![slot(0, BLUE_HERB, 100), slot(1, RED_POTION, 50), slot(2, CARROT, 20), slot(3, fire, 1)];
        w2.observe(0.0, &inv, true);
        inv.pop();
        for k in 1..=4 {
            w2.observe(k as f64 * 10.0, &inv, true);
        }
        assert_eq!(w2.converter_stock(&[Element::Fire], 40.0).unwrap().count, 0);
        // The pace is the game's from the first read on, whatever was used: I-Farm-Everything's
        // 49 last 16 h 20 min of hunting (a pace measured from its uses said one per 24 minutes,
        // "reicht ~19 h").
        let mut w3 = PotWatch::default();
        let mut inv = vec![slot(0, fire, 49)];
        w3.observe(0.0, &inv, true);
        let s = w3.converter_stock(&[Element::Fire], 0.0).unwrap();
        assert!((s.count as f64 / s.rate.unwrap() * 3600.0 - 49.0 * 20.0 * 60.0).abs() < 1e-6);
        for (k, n) in [(1, 48), (2, 47), (3, 47)] {
            inv[0].count = n;
            w3.observe(k as f64 * 10.0, &inv, true);
        }
        assert_eq!(w3.converter_stock(&[Element::Fire], 30.0).unwrap().rate, Some(3.0));
    }

    #[test]
    fn votes_decide_what_an_item_is() {
        let v = |sp, hp, judged, blind| Votes { sp, hp, judged, blind };
        let herb = sig(BLUE_HERB);
        let red = sig(RED_POTION);
        let potion = sig(BLUE_POTION);
        let carrot = sig(CARROT);
        assert_eq!(classify(v(0, 0, 0, 0), &herb), None);
        // An unknown item: one bar at more than half of its uses, with near certainty. A few
        // lucky uses are not enough, six in a row are.
        assert_eq!(classify(v(3, 0, 3, 0), &potion), None);
        assert_eq!(classify(v(5, 0, 5, 0), &potion), None);
        assert_eq!(classify(v(6, 0, 6, 0), &potion), Some(PotKind::Sp));
        assert_eq!(classify(v(12, 1, 14, 0), &potion), Some(PotKind::Sp));
        // A rise at a third of the uses (regeneration meeting a teleport item): never.
        assert_eq!(classify(v(4, 0, 9, 0), &potion), None);
        assert_eq!(classify(v(4, 0, 12, 0), &potion), Some(PotKind::Other));
        assert_eq!(classify(v(40, 1, 120, 0), &potion), Some(PotKind::Other));
        // Lifts the HP about as often: neither.
        assert_eq!(classify(v(8, 5, 14, 0), &potion), Some(PotKind::Other));
        // The HP: four rises at least, hardly an SP rise beside them.
        assert_eq!(classify(v(0, 3, 3, 0), &carrot), None);
        assert_eq!(classify(v(0, 6, 6, 0), &carrot), Some(PotKind::Hp));
        assert_eq!(classify(v(0, 8, 9, 0), &carrot), Some(PotKind::Hp));
        assert_eq!(classify(v(3, 8, 11, 0), &carrot), Some(PotKind::Other));
        assert_eq!(classify(v(0, 4, 9, 0), &carrot), None);
        // A known potion that is drunk only needs the bars to show its side.
        assert_eq!(classify(v(2, 0, 2, 0), &herb), None);
        assert_eq!(classify(v(3, 0, 3, 0), &herb), Some(PotKind::Sp));
        assert_eq!(classify(v(3, 0, 12, 0), &herb), Some(PotKind::Sp));
        assert_eq!(classify(v(3, 0, 13, 0), &herb), Some(PotKind::Other));
        assert_eq!(classify(v(3, 3, 9, 0), &herb), Some(PotKind::Sp));
        assert_eq!(classify(v(3, 4, 9, 0), &herb), None);
        assert_eq!(classify(v(1, 6, 9, 0), &herb), None);
        assert_eq!(classify(v(0, 3, 6, 0), &red), Some(PotKind::Hp));
        assert_eq!(classify(v(0, 3, 10, 0), &red), Some(PotKind::Other));
        assert_eq!(classify(v(3, 0, 3, 0), &red), None);
        assert_eq!(known_kind(&sig(CHEESE)), Some(PotKind::Sp));
        assert_eq!(known_kind(&red), Some(PotKind::Hp));
        assert_eq!(known_name(&herb), Some("Blue Herb"));
        assert_eq!(known_kind(&sig(FLY_WING)), Some(PotKind::Other));
        assert_eq!(known_kind(&sig(FLY_WING_2)), Some(PotKind::Other));
        assert!(never_a_potion(&sig(FLY_WING)) && never_a_potion(&sig(FLY_WING_2)) && !never_a_potion(&herb) && !never_a_potion(&red));
        assert_eq!(known_kind(&carrot), None);
        // The Fly Wing is never a potion, whatever the bars did.
        assert_eq!(known_name(&sig(FLY_WING)), Some("Fly Wing"));
        assert_eq!(classify(v(9, 0, 9, 0), &sig(FLY_WING)), Some(PotKind::Other));
        // Bars unreadable: a known potion is what it is, anything else waits for the bars.
        assert_eq!(classify(v(0, 0, 0, 3), &herb), Some(PotKind::Sp));
        assert_eq!(classify(v(0, 0, 0, 3), &red), Some(PotKind::Hp));
        assert_eq!(classify(v(0, 0, 0, 30), &potion), None);
        assert_eq!(classify(v(0, 0, 0, 30), &carrot), None);
        assert_eq!(classify(v(0, 0, 0, 3), &sig(FLY_WING)), Some(PotKind::Other));
        // Shown as still being checked while one bar rose at more than half of the uses, as far
        // as they show it.
        assert!(promising(v(4, 0, 4, 0)) && promising(v(0, 6, 7, 0)));
        assert!(!promising(v(3, 0, 3, 0)) && !promising(v(3, 0, 4, 0)) && !promising(v(0, 5, 6, 0)) && !promising(v(4, 1, 12, 0)));
        assert_eq!(classify(v(0, 6, 7, 0), &carrot), None);
        assert_eq!(classify(v(0, 9, 11, 0), &carrot), None);
        assert!(least_share(0, 0, 1.645) == 0.0 && least_share(10, 10, 1.645) > 0.75);
    }

    #[test]
    fn a_use_votes_for_the_bar_that_jumps() {
        let slot = |index, hex, count| Slot { index, sig: sig(hex), count, icon: Rgba::new(24, 24) };
        let mut inv = vec![slot(0, BLUE_HERB, 100), slot(1, RED_POTION, 100), slot(2, CARROT, 50)];
        let mut w = PotWatch::default();
        let (mut sp, mut hp) = (0.5, 0.8);
        let mut tick = 0;
        // Ticks of 0.75 s with an inventory read every 10th, except in the first `closed` gaps.
        // `drink` changes counts and bars once, three ticks into the first gap; the next read
        // sees it.
        let mut run = |w: &mut PotWatch, inv: &mut Vec<Slot>, gaps: usize, closed: usize, drink: &dyn Fn(&mut Vec<Slot>, &mut f64, &mut f64)| {
            for k in 0..gaps * 10 {
                let now = tick as f64 * 0.75;
                if k == 3 {
                    drink(inv, &mut sp, &mut hp);
                }
                // Regeneration: 2 % SP and 0.5 % HP every 8 ticks.
                if tick % 8 == 0 {
                    sp += 0.02;
                    hp += 0.005;
                }
                if tick % 10 == 0 && k / 10 >= closed {
                    w.observe(now, inv, true);
                }
                w.vitals(now, Some(hp), Some(sp));
                tick += 1;
            }
        };
        // Hunting without any use: the gaps teach what regeneration brings.
        run(&mut w, &mut inv, 8, 0, &|_, _, _| {});
        assert!(w.quiet.len() >= QUIET_MIN, "{}", w.quiet.len());
        let votes = |w: &PotWatch, i: usize| w.items[i].votes;
        // A Blue Herb lifts the SP by 6 %, a Red Potion the HP by 3 %.
        run(&mut w, &mut inv, 3, 0, &|inv, sp, _| {
            inv[0].count -= 1;
            *sp += 0.06;
        });
        run(&mut w, &mut inv, 3, 0, &|inv, _, hp| {
            inv[1].count -= 1;
            *hp += 0.03;
        });
        assert_eq!(votes(&w, 0), Votes { sp: 1, hp: 0, judged: 1, blind: 0 });
        assert_eq!(votes(&w, 1), Votes { sp: 0, hp: 1, judged: 1, blind: 0 });
        // Both in one gap: either could have done it, no vote.
        run(&mut w, &mut inv, 3, 0, &|inv, sp, hp| {
            inv[0].count -= 1;
            inv[1].count -= 1;
            *sp += 0.06;
            *hp += 0.03;
        });
        assert_eq!((votes(&w, 0).judged, votes(&w, 1).judged), (1, 1));
        // A Carrot eaten while only regeneration lifts the bars: judged, no vote.
        run(&mut w, &mut inv, 3, 0, &|inv, _, _| inv[2].count -= 1);
        assert_eq!(votes(&w, 2), Votes { sp: 0, hp: 0, judged: 1, blind: 0 });
        // Two clear SP rises are not enough yet, the third makes the Blue Herb an SP item; one HP
        // rise is not enough.
        run(&mut w, &mut inv, 3, 0, &|inv, sp, _| {
            inv[0].count -= 1;
            *sp += 0.05;
        });
        assert_eq!(votes(&w, 0), Votes { sp: 2, hp: 0, judged: 2, blind: 0 });
        assert_eq!(classify(votes(&w, 0), &w.items[0].sig), None);
        run(&mut w, &mut inv, 3, 0, &|inv, sp, _| {
            inv[0].count -= 1;
            *sp += 0.05;
        });
        assert_eq!(classify(votes(&w, 0), &w.items[0].sig), Some(PotKind::Sp));
        assert_eq!(classify(votes(&w, 1), &w.items[1].sig), None);
        // A gap too long to tell (inventory closed for half a minute): no vote.
        run(&mut w, &mut inv, 6, 4, &|inv, sp, _| {
            inv[0].count -= 1;
            *sp += 0.06;
        });
        assert_eq!(votes(&w, 0).judged, 3);
    }

    #[test]
    fn a_fly_wing_is_never_a_potion() {
        let slot = |index, hex, count| Slot { index, sig: sig(hex), count, icon: Rgba::new(24, 24) };
        // Both Fly Wing reads of the fixtures (40 and 35 next to the icon) are the one item.
        assert!(never_a_potion(&sig("ffffffffffffffffffffffff9b9b9bb7b7b7c8cdd6616161636364")));
        let mut inv = vec![slot(0, FLY_WING, 200), slot(1, RED_POTION, 100)];
        let mut w = PotWatch::default();
        let mut sp = 0.3;
        // Quiet gaps first, then a Fly Wing in every gap with the SP jumping right after the
        // teleport: by the bars alone it would be an SP item.
        for k in 0..400u32 {
            let now = k as f64 * 0.75;
            if k >= 80 && k % 10 == 3 {
                inv[0].count -= 1;
                sp += 0.06;
            }
            if k % 10 == 0 {
                w.observe(now, &inv, true);
            }
            w.vitals(now, Some(0.8), Some(sp));
        }
        let fly = w.consumables().into_iter().find(|c| same(&c.sig, &sig(FLY_WING))).unwrap();
        assert!(fly.uses >= 30, "{}", fly.uses);
        assert!(w.items[0].votes.sp >= 10, "{:?}", w.items[0].votes);
        assert_eq!(fly.kind, Some(PotKind::Other));
        assert_eq!(known_name(&fly.sig), Some("Fly Wing"));
    }

    /// Tiny random numbers for the hunts below (same run every time).
    struct Dice(u64);

    impl Dice {
        fn next(&mut self, lo: f64, hi: f64) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            lo + (hi - lo) * ((self.0 >> 33) as f64 / (1u64 << 31) as f64)
        }
    }

    /// A simulated hunt in ticks of 0.75 s: the bars are read every tick (`None` with `bars`
    /// off), the inventory every 10th. Spells take `cast` SP and the monsters 0.6 % HP every 4th
    /// tick; regeneration brings `regen.0` SP every `regen.1` ticks and 0.6 % HP every 32. The
    /// autopot drinks the SP items in turn at 30 % SP and the heal item at half HP, either in the
    /// moment of the spell or a tick later.
    #[derive(Clone)]
    struct Hunt {
        secs: f64,
        bars: bool,
        sp0: f64,
        cast: f64,
        regen: (f64, u64),
        /// (item, least and most SP or HP it gives).
        sp_items: Vec<(&'static str, f64, f64)>,
        heal: Option<(&'static str, f64, f64)>,
        /// Items used every so many ticks besides (a Fly Wing to teleport, a Carrot eaten): the
        /// HP it gives, and in how many of 100 uses a jump of the SP comes in the same moment
        /// (regeneration meeting the teleport).
        other: Vec<(&'static str, u64, f64, u32)>,
        /// An item picked up every so many ticks, never drunk; its count read one lower now and
        /// then, two reads in a row (a digit covered by a tooltip).
        found: Option<(&'static str, u64)>,
        seed: u64,
    }

    impl Default for Hunt {
        fn default() -> Self {
            Hunt { secs: 1800.0, bars: true, sp0: 0.8, cast: 0.018, regen: (0.03, 11), sp_items: Vec::new(), heal: None, other: Vec::new(), found: None, seed: 7 }
        }
    }

    impl Hunt {
        /// A Sage that drinks Blue Herbs and Red Potions, with a Carrot eaten every two minutes.
        fn sage() -> Hunt {
            Hunt { sp_items: vec![(BLUE_HERB, 0.035, 0.07)], heal: Some((RED_POTION, 0.016, 0.027)), other: vec![(CARROT, 160, 0.004, 0)], ..Default::default() }
        }

        /// Runs the hunt; `check` looks at the watch once a minute.
        fn run_with(&self, mut check: impl FnMut(&PotWatch, f64)) -> (PotWatch, f64) {
            let mut names: Vec<&str> = Vec::new();
            for n in self.sp_items.iter().map(|i| i.0).chain(self.heal.map(|h| h.0)).chain(self.other.iter().map(|o| o.0)).chain(self.found.map(|f| f.0)).chain([FLY_WING]) {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
            // Enough of everything for the whole hunt: three hours of teleports every 20 s take
            // more than 500 Fly Wings.
            let mut slots: Vec<Slot> = names.iter().enumerate().map(|(i, h)| Slot { index: i, sig: sig(h), count: 1000, icon: Rgba::new(24, 24) }).collect();
            let at = |h: &str| names.iter().position(|n| *n == h).unwrap();
            // Something found only: a few of it.
            if let Some((f, _)) = self.found.filter(|f| !self.sp_items.iter().any(|i| i.0 == f.0)) {
                slots[at(f)].count = 5;
            }
            let (mut sp, mut hp) = (self.sp0, 0.9f64);
            let mut dice = Dice(self.seed);
            let mut w = PotWatch::default();
            let (mut sp_drinks, mut misread) = (0, 0);
            let mut tick = 0u64;
            loop {
                let now = tick as f64 * 0.75;
                if now > self.secs {
                    return (w, now);
                }
                if tick % 4 == 0 {
                    sp -= self.cast;
                    hp -= 0.006;
                }
                if tick % 32 == 0 {
                    hp += 0.006;
                }
                if tick % self.regen.1 == 5 % self.regen.1 {
                    sp += self.regen.0;
                }
                let now_or_later = tick % 4 != 0 || dice.next(0.0, 1.0) < 0.5;
                if sp < 0.3 && now_or_later && !self.sp_items.is_empty() {
                    let (item, lo, hi) = self.sp_items[sp_drinks % self.sp_items.len()];
                    sp_drinks += 1;
                    sp += dice.next(lo, hi);
                    slots[at(item)].count -= 1;
                }
                if let Some((item, lo, hi)) = self.heal.filter(|_| hp < 0.5 && now_or_later) {
                    hp += dice.next(lo, hi);
                    slots[at(item)].count -= 1;
                }
                for &(item, every, gives, jump) in &self.other {
                    if tick % every == every / 2 {
                        slots[at(item)].count -= 1;
                        hp += gives;
                        if dice.next(0.0, 100.0) < jump as f64 {
                            sp += dice.next(0.06, 0.09);
                        }
                    }
                }
                if let Some((item, every)) = self.found {
                    if tick % every == 3 {
                        slots[at(item)].count += 1;
                    }
                }
                (sp, hp) = (sp.clamp(0.0, 1.0), hp.clamp(0.0, 1.0));
                if tick % 10 == 0 {
                    let mut read = slots.clone();
                    if let Some((item, _)) = self.found {
                        if misread == 0 && dice.next(0.0, 1.0) < 0.08 {
                            misread = 2;
                        }
                        if misread > 0 {
                            misread -= 1;
                            read[at(item)].count -= 1;
                        }
                    }
                    w.observe(now, &read, true);
                }
                w.vitals(now, Some(hp).filter(|_| self.bars), Some(sp).filter(|_| self.bars));
                if tick % 80 == 0 {
                    check(&w, now);
                }
                tick += 1;
            }
        }

        fn run(&self) -> (PotWatch, f64) {
            self.run_with(|_, _| {})
        }
    }

    fn consumable(w: &PotWatch, hex: &str) -> Option<Consumable> {
        w.consumables().into_iter().find(|c| distance(&c.sig, &sig(hex)) <= SAME_ITEM)
    }

    fn kind_of(w: &PotWatch, hex: &str) -> Option<Option<PotKind>> {
        consumable(w, hex).map(|c| c.kind)
    }

    fn votes_of(w: &PotWatch, hex: &str) -> Votes {
        w.find(&sig(hex)).map_or(Votes::default(), |t| t.votes)
    }

    #[test]
    fn a_blue_herb_autopot_is_found_within_minutes() {
        let (w, _) = Hunt { secs: 360.0, sp0: 0.35, ..Hunt::sage() }.run();
        assert_eq!(kind_of(&w, BLUE_HERB), Some(Some(PotKind::Sp)), "{:?}", votes_of(&w, BLUE_HERB));
    }

    #[test]
    fn the_bars_show_which_items_the_autopot_drinks() {
        let (w, _) = Hunt::sage().run();
        assert_eq!(kind_of(&w, BLUE_HERB), Some(Some(PotKind::Sp)));
        assert_eq!(kind_of(&w, RED_POTION), Some(Some(PotKind::Hp)), "{:?}", votes_of(&w, RED_POTION));
        // The Carrot lifts no bar visibly: never a potion.
        assert!(matches!(kind_of(&w, CARROT), Some(None | Some(PotKind::Other))), "{:?}", kind_of(&w, CARROT));
        // The Fly Wing is never used.
        assert_eq!(kind_of(&w, FLY_WING), None);
        // Two SP items set for the autopot: both are found (the Blue Potion is unknown, so it
        // needs the stricter evidence), the Red Potion stays out.
        let (w, now) = Hunt { sp_items: vec![(BLUE_HERB, 0.035, 0.07), (BLUE_POTION, 0.08, 0.12)], ..Hunt::sage() }.run();
        assert_eq!(kind_of(&w, BLUE_HERB), Some(Some(PotKind::Sp)));
        assert_eq!(kind_of(&w, BLUE_POTION), Some(Some(PotKind::Sp)), "{:?}", votes_of(&w, BLUE_POTION));
        assert_eq!(kind_of(&w, RED_POTION), Some(Some(PotKind::Hp)));
        // Counted together: the sum, the pace of both.
        let herb = w.status(&sig(BLUE_HERB), now).unwrap();
        let potion = w.status(&sig(BLUE_POTION), now).unwrap();
        let both = w.stock(&[sig(BLUE_HERB), sig(BLUE_POTION)], now).unwrap();
        assert_eq!(both.count, herb.0 + potion.0);
        assert_eq!(both.parts, vec![herb.0, potion.0]);
        assert!((both.rate.unwrap() - herb.1.unwrap() - potion.1.unwrap()).abs() < 1.0, "{:?} {:?} {:?}", both, herb, potion);
        // Two signatures of one item count it once.
        let variant = sig("fffffffffffffffffff8f8f89493b45f609aa0a2ba847fcf5e5897");
        assert_eq!(w.stock(&[sig(BLUE_HERB), variant], now).unwrap().count, herb.0);
        assert_eq!(w.stock(&[sig(BLUE_HERB), variant, sig(BLUE_POTION)], now).unwrap().parts.len(), 2);
    }

    #[test]
    fn an_unknown_heal_item_needs_clear_rises() {
        // A made-up heal potion the autopot drinks (the Carrot icon standing in for it).
        let (w, _) = Hunt { heal: Some((CARROT, 0.03, 0.05)), other: Vec::new(), ..Hunt::sage() }.run();
        assert_eq!(kind_of(&w, CARROT), Some(Some(PotKind::Hp)), "{:?}", votes_of(&w, CARROT));
        assert_eq!(kind_of(&w, BLUE_HERB), Some(Some(PotKind::Sp)));
    }

    #[test]
    fn cheese_gives_little_sp_and_still_counts() {
        // A character with weak regeneration and cheap skills, eating Cheese for SP.
        let (w, _) = Hunt { cast: 0.01, regen: (0.012, 11), sp_items: vec![(CHEESE, 0.028, 0.04)], ..Default::default() }.run();
        assert_eq!(kind_of(&w, CHEESE), Some(Some(PotKind::Sp)), "{:?}", votes_of(&w, CHEESE));
    }

    #[test]
    fn teleport_items_never_count_however_often_regeneration_meets_them() {
        // JustSage: strong SP regeneration, Blue Herbs, and autohunt teleporting with Fly Wings
        // (and event Fly Wings) every 20 to 30 s, a jump of the SP at a third of them.
        let hunt = Hunt {
            secs: 3.0 * 3600.0,
            cast: 0.025,
            regen: (0.04, 11),
            sp_items: vec![(BLUE_HERB, 0.035, 0.07)],
            other: vec![(FLY_WING, 27, 0.0, 30), (EVENT_WING, 37, 0.0, 30)],
            ..Default::default()
        };
        let mut seen = Vec::new();
        let (w, _) = hunt.run_with(|w, now| {
            for c in w.consumables().iter().filter(|c| !is_item(&c.sig, BLUE_HERB)) {
                if matches!(c.kind, Some(PotKind::Sp | PotKind::Hp)) || c.promising {
                    seen.push((now, sig_hex(&c.sig), c.kind, w.find(&c.sig).map(|t| t.votes)));
                }
            }
        });
        assert!(seen.is_empty(), "{seen:#?}");
        assert_eq!(kind_of(&w, BLUE_HERB), Some(Some(PotKind::Sp)));
        assert_eq!(kind_of(&w, FLY_WING), Some(Some(PotKind::Other)));
        assert_eq!(kind_of(&w, EVENT_WING), Some(Some(PotKind::Other)));
        // The event wing lifted the SP at about two of five uses: the rules before (a quarter of
        // them) took it for an SP item.
        assert_eq!(known_kind(&sig(EVENT_WING)), None);
        let v = votes_of(&w, EVENT_WING);
        assert!(v.judged >= 30 && 4 * v.sp >= v.judged && 2 * v.sp < v.judged, "{v:?}");
    }

    fn is_item(s: &Sig, hex: &str) -> bool {
        distance(s, &sig(hex)) <= SAME_ITEM
    }

    #[test]
    fn known_potions_waiting_behind_the_first_are_in_stock() {
        let slot = |index, hex: &str, count| Slot { index, sig: sig(hex), count, icon: Rgba::new(24, 24) };
        // As on the player's client: the autopot drinks Cheese, the Blue Herbs wait, an Orange
        // Potion lies beside them (378 from Cheese: no Cheese, no known item at all).
        let orange = "fffffffbf7f5fcfbfaffffffddc5b3dac4bbcdb9affdcd9beaa17a";
        assert_eq!(known_name(&sig(orange)), None);
        assert_eq!(known_name(&sig("fffffffffffffffffffaf4e9f3e4c0f3e2bde7cb98f7efb3eee0a7")), None);
        assert_eq!(known_name(&sig("fffffffffffffffffffef1dafad7aaefc8a0f4d3b2f8e4b5e2b48f")), Some("Cheese"));
        let mut inv = vec![slot(0, CHEESE, 160), slot(1, BLUE_HERB, 168), slot(2, orange, 2), slot(3, FLY_WING, 2)];
        let mut w = PotWatch::default();
        for k in 0..20 {
            if k % 3 == 2 {
                inv[0].count -= 1;
            }
            w.observe(k as f64 * 6.0, &inv, true);
        }
        let stock = w.known_in_stock(120.0);
        let has = |hex: &str| stock.iter().any(|(s, k)| *k == PotKind::Sp && distance(s, &sig(hex)) <= KNOWN_NEAR);
        assert!(has(CHEESE) && has(BLUE_HERB), "{stock:?}");
        assert_eq!(stock.len(), 2, "{stock:?}");
        // Blue Herbs picked up while hunting: loot, not in stock.
        inv[1].count += 1;
        w.observe(126.0, &inv, true);
        assert!(!w.known_in_stock(126.0).iter().any(|(s, _)| distance(s, &sig(BLUE_HERB)) <= KNOWN_NEAR));
    }

    #[test]
    fn items_the_client_knows_apart_are_never_one() {
        crate::skip_without_fixtures!();
        // I-Farm-Everything, 16.10.2026: at 17:46 seven Orange Potions and no Cheese; at 18:35,
        // after shopping, 649 Cheese and the Orange Potions gone. The two icons lie 375 apart,
        // inside `SAME_ITEM`.
        let before = read_slots(&fixture("inventory_ifarm_orange.png"));
        let after = read_slots(&fixture("inventory_ifarm_cheese.png"));
        let orange = before.iter().find(|s| s.count == 7).unwrap().sig;
        let cheese = after.iter().find(|s| s.count == 649).unwrap().sig;
        assert!(distance(&orange, &cheese) <= SAME_ITEM, "{}", distance(&orange, &cheese));
        assert_eq!((item_name(&orange), item_name(&cheese)), (Some("Orange Potion"), Some("Cheese")));
        assert!(!same(&orange, &cheese) && same(&cheese, &sig(CHEESE)));
        assert!(!listed(&[sig_hex(&sig(CHEESE))], &orange));
        let sp = [sig(BLUE_HERB), sig(CHEESE)];
        let mut w = PotWatch::default();
        let icons_before: Vec<Sig> = before.iter().map(|s| s.sig).collect();
        for k in 0..10 {
            w.observe_with(k as f64 * 2.0, &before, &icons_before, true);
        }
        // The Orange Potions are no Cheese: the tracker said "noch 7 SP-Pots" at 17:48.
        assert_eq!(w.stock(&sp, 20.0), None);
        // The Cheese comes and the Orange Potions go while autohunt is on: the Cheese is an item
        // of its own, known as Cheese, no loot.
        let icons_after: Vec<Sig> = after.iter().map(|s| s.sig).collect();
        for k in 10..40 {
            w.observe_with(k as f64 * 2.0, &after, &icons_after, true);
        }
        assert_eq!(w.stock(&sp, 80.0).map(|s| s.count), Some(649));
        assert!(w.known_in_stock(80.0).iter().any(|(s, k)| *k == PotKind::Sp && same(s, &cheese)), "{:?}", w.known_in_stock(80.0));
        assert!(w.looted().is_empty());
    }

    #[test]
    fn stock_brought_while_hunting_is_no_loot() {
        let slot = |index, hex: &str, count| Slot { index, sig: sig(hex), count, icon: Rgba::new(24, 24) };
        // The autopot drinks Cheese; at 18:20 more Cheese comes in while autohunt is already on.
        let mut inv = vec![slot(0, CHEESE, 456), slot(1, FLY_WING, 2)];
        let mut w = PotWatch::default();
        let mut now = 0.0;
        for k in 0..30 {
            if k % 3 == 2 {
                inv[0].count -= 1;
            }
            w.observe(now, &inv, true);
            now += 5.0;
        }
        // (The last drop counts once the next read confirms it.)
        w.observe(now, &inv, true);
        now += 5.0;
        inv[0].count += 193;
        for _ in 0..5 {
            w.observe(now, &inv, true);
            now += 5.0;
        }
        assert!(w.looted().is_empty());
        assert_eq!(w.uses_and_finds(&sig(CHEESE)), (10, 0));
        assert!(w.known_in_stock(now).iter().any(|(s, _)| same(s, &sig(CHEESE))));
        // A digit misread for a moment (the 9 of 649 under the next icon) is no use and no
        // pickup either.
        let at = inv[0].count;
        for n in [at, at / 10, at, at] {
            inv[0].count = n;
            w.observe(now, &inv, true);
            now += 5.0;
        }
        assert_eq!(w.uses_and_finds(&sig(CHEESE)), (10, 0));
        // A pickup of a few pieces still is one.
        inv[0].count += 1;
        w.observe(now, &inv, true);
        assert_eq!(w.uses_and_finds(&sig(CHEESE)).1, 1);
    }

    #[test]
    fn listed_potions_missing_from_the_whole_tab_are_none_left() {
        let slot = |index, hex: &str, count| Slot { index, sig: sig(hex), count, icon: Rgba::new(24, 24) };
        // The Blue Herbs used up, then the tracker restarted: the inventory is open on the potion
        // tab, two rows empty, no Blue Herb in it.
        let inv = vec![slot(0, FLY_WING, 2), slot(1, RED_POTION, 30)];
        let icons: Vec<Sig> = inv.iter().map(|s| s.sig).collect();
        let mut w = PotWatch::default();
        w.observe_with(0.0, &inv, &icons, true);
        assert_eq!(w.stock_seen(&[sig(BLUE_HERB)], 1.0), None);
        assert!(whole_tab(&icons, false) && whole_tab(&[sig(CARROT); 21], false) && !whole_tab(&[sig(CARROT); 22], false));
        assert!(whole_tab(&[sig(CARROT); 28], true) && !whole_tab(&[sig(CARROT); 29], true));
        w.saw_whole_tab(0.0);
        let s = w.stock_seen(&[sig(BLUE_HERB)], 1.0).unwrap();
        assert_eq!((s.count, s.rate, s.weight_now()), (0, None, Some(0.0)));
        // The listed item there: its own count; nothing asked for, nothing to tell; two minutes
        // without a whole read: not known any more.
        assert_eq!(w.stock_seen(&[sig(RED_POTION)], 1.0).map(|s| s.count), Some(30));
        assert_eq!(w.stock_seen(&[], 1.0), None);
        assert_eq!(w.stock_seen(&[sig(BLUE_HERB)], 121.0), None);
    }

    #[test]
    fn found_potions_are_loot_never_the_autopots() {
        // Gregor: a Knight that never drinks anything, finds Blue Herbs (and the count is misread
        // one lower at times), with SP regeneration ticks.
        let knight = Hunt { secs: 2.0 * 3600.0, cast: 0.0, regen: (0.03, 11), found: Some((BLUE_HERB, 200)), ..Default::default() };
        let (w, _) = knight.run();
        let herb = consumable(&w, BLUE_HERB).expect("misread drops count as uses");
        assert!(herb.loot && herb.kind == Some(PotKind::Other) && !herb.promising, "{herb:?}");
        assert!(w.looted().iter().any(|s| is_item(s, BLUE_HERB)));
        // Honey found by a heal potter: loot as well.
        let (w, _) = Hunt { found: Some((HONEY, 200)), ..Hunt::sage() }.run();
        assert!(consumable(&w, HONEY).is_none_or(|c| c.loot && c.kind == Some(PotKind::Other)));
        assert!(w.looted().iter().any(|s| is_item(s, HONEY)));
        assert_eq!(kind_of(&w, RED_POTION), Some(Some(PotKind::Hp)));
        // A Sage that drinks Blue Herbs and finds some now and then: they stay its SP items.
        let (w, _) = Hunt { found: Some((BLUE_HERB, 400)), ..Hunt::sage() }.run();
        let herb = consumable(&w, BLUE_HERB).unwrap();
        assert!(!herb.loot && herb.kind == Some(PotKind::Sp), "{herb:?}");
        assert!(w.looted().is_empty());
    }

    #[test]
    fn covered_bars_leave_it_to_known_potions() {
        let (w, _) = Hunt { secs: 900.0, bars: false, sp_items: vec![(BLUE_HERB, 0.035, 0.07), (BLUE_POTION, 0.08, 0.12)], ..Hunt::sage() }.run();
        assert_eq!(kind_of(&w, BLUE_HERB), Some(Some(PotKind::Sp)));
        assert_eq!(kind_of(&w, RED_POTION), Some(Some(PotKind::Hp)));
        // Unknown items are not taken by their colour: they wait for the bars.
        assert_eq!(kind_of(&w, BLUE_POTION), Some(None));
        assert!(!consumable(&w, BLUE_POTION).unwrap().promising);
        assert!(matches!(kind_of(&w, CARROT), None | Some(None)), "{:?}", kind_of(&w, CARROT));
    }

    #[test]
    fn a_logged_pace_stands_in_until_the_live_uses_outweigh_it() {
        let stock = |uses: u32, span: f64, rate: Option<f64>| Stock { count: 100, rate, age: 0.0, parts: vec![100], weight: Some(300.0), weight_per_h: rate.map(|r| r * 3.0), uses, span };
        // Nothing seen yet: the logged 120 an hour as they are, with the weight per piece.
        let mut s = stock(0, 0.0, None);
        apply_prior(&mut s, Some((120.0, 1800.0)));
        assert_eq!((s.rate, s.weight_per_h), (Some(120.0), Some(360.0)));
        // Half an hour of live uses at 60 an hour against half an hour of log at 120: 90.
        let mut s = stock(30, 1800.0, Some(60.0));
        apply_prior(&mut s, Some((120.0, 1800.0)));
        assert!((s.rate.unwrap() - 90.0).abs() < 1e-9 && (s.weight_per_h.unwrap() - 270.0).abs() < 1e-9, "{:?}", s);
        // Three hours of live uses: the log hardly counts any more.
        let mut s = stock(180, 10800.0, Some(60.0));
        apply_prior(&mut s, Some((120.0, 1800.0)));
        assert!((s.rate.unwrap() - 68.57).abs() < 0.01, "{:?}", s);
        // No log: nothing changes. Forecasts of this kind took twice as long as said: halved.
        let mut s = stock(30, 1800.0, Some(60.0));
        apply_prior(&mut s, None);
        assert_eq!(s.rate, Some(60.0));
        calibrate(&mut s, 2.0);
        assert_eq!((s.rate, s.weight_per_h), (Some(30.0), Some(90.0)));
        let mut s = stock(0, 0.0, None);
        calibrate(&mut s, 2.0);
        assert_eq!(s.rate, None);
    }

    /// A slot as the inventory draws it: the pale shadow under the icon, or the pink shine of an
    /// item got since the player last pointed at it in its place (colours as measured on the
    /// user's clients, 20.11.2026), and a yellow icon with a dark outline over it.
    fn slot_picture(shine: bool) -> Rgba {
        let mut f = Rgba::new(40, 40);
        f.data.fill(255);
        let mut put = |x: u32, y: u32, c: [u8; 3]| {
            let i = ((y * 40 + x) * 4) as usize;
            f.data[i..i + 3].copy_from_slice(&c);
        };
        for y in 15..28 {
            for x in 4..30 {
                let edge = y == 15 || y == 27 || x < 6 || x > 27;
                put(
                    x,
                    y,
                    match (shine, edge) {
                        (false, false) => [206, 214, 231],
                        (false, true) => [231, 239, 247],
                        (true, false) => [255, 132, 247],
                        (true, true) => [255, 206, 255],
                    },
                );
            }
        }
        for y in 4..22 {
            for x in 10..22 {
                put(x, y, if y == 4 || y == 21 || x == 10 || x == 21 { [60, 50, 40] } else { [250, 215, 170] });
            }
        }
        f
    }

    /// The same item with and without the shine is one item, near enough to be known by its name
    /// (`KNOWN_NEAR`); read as it is drawn, the shine alone moves it about as far as that limit.
    #[test]
    fn the_shine_behind_a_new_item_does_not_change_what_it_is() {
        let (plain, shining) = (slot_picture(false), slot_picture(true));
        assert!(!shines(&plain, 0, 0) && shines(&shining, 0, 0));
        let apart = distance(&signature(&plain, 0, 0), &signature(&shining, 0, 0));
        assert!(apart <= 30, "{apart}");
        // What the shine does to the picture itself, without being taken out: the lowest third.
        let raw = |f: &Rgba, x: u32, y: u32| f.px(x, y);
        let moved: u32 = (14..20).flat_map(|y| (6..24).map(move |x| (x, y))).map(|(x, y)| (0..3).map(|c| raw(&plain, x, y)[c].abs_diff(raw(&shining, x, y)[c]) as u32).sum::<u32>()).sum::<u32>() / 36;
        assert!(moved >= 90, "{moved}");
    }

    #[test]
    fn lists_of_signatures() {
        let mut list = vec![BLUE_HERB.to_string(), RED_POTION.to_string(), "kaputt".to_string()];
        let variant = sig("fffffffffffffffffff8f8f89493b45f609aae97bf847fcf6c59a1");
        assert!(listed(&list, &variant));
        assert!(!listed(&list, &sig(CARROT)));
        unlist(&mut list, &variant);
        assert_eq!(list, vec![RED_POTION.to_string(), "kaputt".to_string()]);
    }
}
