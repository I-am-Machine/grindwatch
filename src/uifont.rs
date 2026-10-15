//! The client's window font, read letter by letter from the pixels: the merchant in a vending
//! window's title bar ("Merchant Shop - Name"), the stores' titles in the Shop Search's list, the
//! signs above the merchants. The OCR gets 54 of the 106 merchants of the market captures right
//! (it reads "Æroterwerb" for "~Broterwerb~", "OePhiltns" for "DePhiltris" and nothing at all for
//! "MoneyInTheBank"); the pixels give 105 of them exactly, and the one left (4136_panel.png) has
//! a tooltip over its title bar.
//!
//! The client draws every window text with GDI in Tahoma at lfHeight -12 without antialiasing:
//! a cell of 14 rows (ascent 12, descent 2), glyphs of 1 px strokes, black (every channel below
//! 70) on the title bar's blue gradient ((181, 198, 239) and lighter) or on the list's white and
//! grey rows, with a white 1 px halo that leaves the black pixels alone. A string is its glyphs
//! put down at pen positions that advance by each glyph's advance, no kerning: a glyph's ink box
//! starts `x0` columns from the pen (-1 for "j", "ì", "î", "ï" and "€", whose left column stands
//! in the last column of the glyph before it, 3 at most), the other columns of its advance stay
//! blank, and the ink of neighbouring glyphs adds up where they overlap. `assets/tahoma12.txt`
//! holds every printable character as GDI renders it on its own (`tools/tahoma12.ps1` makes it
//! again); U+00A0 and U+00AD draw like the space and the "-" and are dropped, as is any other
//! glyph that draws like an earlier one, since two glyphs alike would make every text with them
//! ambiguous.
//!
//! The reading is exact or nothing: [`find`] looks for a known text (the title bar's "Merchant
//! Shop - ") with every column of its advance matching, which stands at pen x 16 and cell top 80
//! in 11935_panel.png; [`read`] then decodes glyph by glyph from a pen until 8 blank columns
//! follow a glyph, the wider glyphs first, and gives nothing when ink is left that no glyph
//! explains or when two texts draw alike; [`read_line`] does the same from the first ink column
//! of a list cell, whose pen and cell top are not known exactly, and settles what the pens tried
//! at a cell top decode to by the same rule. The OCR loses just what the pixels keep: "162|103" (read
//! "162 | 103"), "BiG Shop" ("BiG shop"), the dots of "+9 Sub Archer ...". Whatever the pixels do
//! not give falls back to the OCR read, which keeps today's behaviour.

use crate::imageops::Rgba;
use std::sync::OnceLock;

/// The glyph table, one line per character: "CODE advance A B C | x0 y0 w h | rows", the rows
/// from the top of the ink box with '#' for ink and '.' for none, '/' between them; a character
/// without ink has "0 0 0 0 |" and no rows. Two header lines with the font's metrics and the
/// column names.
const TABLE: &str = include_str!("../assets/tahoma12.txt");

/// Height of a text cell: 14 rows, 12 above the baseline and 2 below (GDI's text metrics of
/// Tahoma at lfHeight -12).
pub const CELL: u32 = 14;

/// Blank columns after a glyph that end a text. Inside a text the widest gap is a space (4
/// columns) and the blank lead of the next glyph (3 at most, "´"): 7 columns.
pub const END_GAP: i32 = 8;

/// Longest text a decode follows (the client's names and titles are shorter: a character's name
/// has 23 characters at most, the Shop Search cuts a title to 17 and "...").
const MAX_CHARS: usize = 64;

/// How many decodes of the same pixels are collected before the decode gives up on them.
const MAX_DECODES: usize = 32;

/// A glyph of the table: its advance (how far the pen moves), where its ink box starts from the
/// pen, and the ink box's columns, bit `r` of a column standing for ink in cell row `r`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub ch: char,
    pub adv: i32,
    pub x0: i32,
    pub cols: Vec<u16>,
}

impl Glyph {
    /// Width of the ink box in columns (0 for the space).
    pub fn w(&self) -> i32 {
        self.cols.len() as i32
    }

    /// The ink the glyph drawn at pen 0 leaves in column `x`: nothing outside its ink box.
    fn col(&self, x: i32) -> u16 {
        let i = x - self.x0;
        if (0..self.w()).contains(&i) {
            self.cols[i as usize]
        } else {
            0
        }
    }

    fn same_ink(&self, other: &Glyph) -> bool {
        self.adv == other.adv && self.x0 == other.x0 && self.cols == other.cols
    }
}

/// The parsed table: the glyphs in the table's order, the order to try them in when decoding
/// (wider ink first, so that a narrow glyph is not taken before a wider one that explains more
/// of the ink had its turn), the space, and the left columns of the glyphs that reach into the
/// glyph before them (`x0` -1).
struct Table {
    glyphs: Vec<Glyph>,
    order: Vec<usize>,
    space: Option<usize>,
    overhangs: Vec<u16>,
}

fn table() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let glyphs = parse(TABLE);
        let mut order: Vec<usize> = (0..glyphs.len()).filter(|&i| glyphs[i].w() > 0).collect();
        order.sort_by_key(|&i| (-glyphs[i].w(), glyphs[i].ch));
        let space = glyphs.iter().position(|g| g.ch == ' ');
        let mut overhangs: Vec<u16> = glyphs.iter().filter(|g| g.x0 < 0).map(|g| g.cols[0]).collect();
        overhangs.sort_unstable();
        overhangs.dedup();
        Table { glyphs, order, space, overhangs }
    })
}

/// The glyphs of a table text, without the ones that draw like an earlier glyph.
fn parse(text: &str) -> Vec<Glyph> {
    let mut out: Vec<Glyph> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split(" | ");
        let (Some(head), Some(bbox)) = (parts.next(), parts.next()) else { continue };
        let rows = parts.next().unwrap_or("");
        let mut head = head.split_whitespace();
        let (Some(code), Some(adv)) = (head.next(), head.next()) else { continue };
        let (Some(ch), Ok(adv)) = (u32::from_str_radix(code, 16).ok().and_then(char::from_u32), adv.parse::<i32>()) else { continue };
        let bbox: Vec<i32> = bbox.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        let [x0, y0, w, h] = bbox[..] else { continue };
        let mut cols = vec![0u16; w.max(0) as usize];
        for (r, row) in rows.split('/').enumerate().take(h.max(0) as usize) {
            let bit = y0.max(0) as usize + r;
            if bit >= 16 {
                break;
            }
            for (c, b) in cols.iter_mut().zip(row.bytes()) {
                if b == b'#' {
                    *c |= 1 << bit;
                }
            }
        }
        let g = Glyph { ch, adv, x0, cols };
        if !out.iter().any(|o| o.same_ink(&g)) {
            out.push(g);
        }
    }
    out
}

/// All glyphs of the table, in its order (ASCII first).
pub fn glyphs() -> &'static [Glyph] {
    &table().glyphs
}

/// The glyph of a character, if the table has it.
pub fn glyph(ch: char) -> Option<&'static Glyph> {
    table().glyphs.iter().find(|g| g.ch == ch)
}

/// Whether a pixel is the font's black: every channel below 70. The glyphs are pure black on the
/// title bars and list rows of the market captures; the halo is white, the title bar's gradient
/// (181, 198, 239) and lighter, the picked row's blue keeps its blue channel high.
pub fn is_black(p: [u8; 4]) -> bool {
    p[0] < 70 && p[1] < 70 && p[2] < 70
}

/// Whether the pixel at (x, y) is ink; nothing outside the picture.
fn ink_at(img: &Rgba, x: i32, y: i32, ink: &dyn Fn([u8; 4]) -> bool) -> bool {
    (0..img.w as i32).contains(&x) && (0..img.h as i32).contains(&y) && ink(img.px(x as u32, y as u32))
}

/// The ink of the columns `x0..x1` over the cell rows `top..top+14`, coded as the glyphs' columns
/// are (bit `r` = ink in cell row `r`); columns and rows outside the picture are blank.
pub fn ink_columns(img: &Rgba, top: i32, x0: i32, x1: i32, ink: &dyn Fn([u8; 4]) -> bool) -> Vec<u16> {
    let mut cols = vec![0u16; (x1 - x0).max(0) as usize];
    for r in 0..CELL as i32 {
        let y = top + r;
        if !(0..img.h as i32).contains(&y) {
            continue;
        }
        for (i, c) in cols.iter_mut().enumerate() {
            if ink_at(img, x0 + i as i32, y, ink) {
                *c |= 1 << r;
            }
        }
    }
    cols
}

/// The column masks of one cell height over a run of columns, moved down a row at a time: the
/// next cell top drops the top row and takes the row below in, so that every pixel of a region
/// is looked at once however many cell tops are tried.
struct Band<'a> {
    img: &'a Rgba,
    ink: &'a dyn Fn([u8; 4]) -> bool,
    x0: i32,
    top: i32,
    cols: Vec<u16>,
}

impl<'a> Band<'a> {
    fn new(img: &'a Rgba, ink: &'a dyn Fn([u8; 4]) -> bool, x0: i32, x1: i32, top: i32) -> Self {
        Self { img, ink, x0, top, cols: ink_columns(img, top, x0, x1, ink) }
    }

    fn down(&mut self) {
        self.top += 1;
        let y = self.top + CELL as i32 - 1;
        for (i, c) in self.cols.iter_mut().enumerate() {
            *c = (*c >> 1) | ((ink_at(self.img, self.x0 + i as i32, y, self.ink) as u16) << (CELL - 1));
        }
    }
}

/// The advance of a text: how far the pen moves over it. None for a character the table lacks.
pub fn width(text: &str) -> Option<i32> {
    text.chars().map(|c| glyph(c).map(|g| g.adv)).sum()
}

/// A text drawn at pen 0: the first column it touches (`lo`, -1 when it starts with a glyph that
/// reaches left), its columns from there to the end of its advance, and its advance.
fn composite(text: &str) -> Option<(i32, Vec<u16>, i32)> {
    let mut placed = Vec::new();
    let (mut pen, mut lo, mut hi) = (0, 0, 0);
    for c in text.chars() {
        let g = glyph(c)?;
        lo = lo.min(pen + g.x0);
        hi = hi.max(pen + g.adv).max(pen + g.x0 + g.w());
        placed.push((pen, g));
        pen += g.adv;
    }
    let mut cols = vec![0u16; (hi - lo) as usize];
    for (p, g) in placed {
        for (i, &c) in g.cols.iter().enumerate() {
            cols[(p + g.x0 + i as i32 - lo) as usize] |= c;
        }
    }
    Some((lo, cols, pen))
}

/// Where `text` stands in the picture: the pen x and cell top at which every column of its
/// advance matches, the first by cell top, then by pen, of the pens `x_range` and the cell tops
/// `top_range` (each from, to). The last column of the advance may also hold the left column of
/// a glyph that follows ("j"), so that a title ending in a space is found whatever name comes
/// after it. None for a text the table cannot draw or one without ink. Out at the first column
/// that differs: the title bar's region of 300 x 160 takes well under a millisecond.
pub fn find(img: &Rgba, text: &str, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(i32, i32)> {
    let (lo, comp, _) = composite(text)?;
    let n = comp.len() as i32;
    if comp.iter().all(|&c| c == 0) {
        return None;
    }
    // Only pens whose composite lies inside the picture.
    let (xa, xb) = (x_range.0.max(-lo), x_range.1.min(img.w as i32 - lo - n + 1));
    let (ta, tb) = top_range;
    if xa >= xb || ta >= tb {
        return None;
    }
    let overhangs = &table().overhangs;
    let (head, last) = comp.split_at(n as usize - 1);
    let mut band = Band::new(img, ink, xa + lo, xb - 1 + lo + n, ta);
    for top in ta..tb {
        if top > ta {
            band.down();
        }
        for pen in xa..xb {
            let cols = &band.cols[(pen - xa) as usize..(pen - xa + n) as usize];
            if cols[..head.len()] != *head {
                continue;
            }
            let (got, want) = (cols[head.len()], last[0]);
            if got == want || overhangs.iter().any(|&m| got == want | m) {
                return Some((pen, top));
            }
        }
    }
    None
}

/// The depth-first decode of one cell's columns: every glyph that matches at the pen is followed
/// until the end gap, and every full decode is kept; `cut` once the decode gave up on a text
/// (`MAX_DECODES` reached or `MAX_CHARS` glyphs deep), so that the decodes kept are not all.
struct Decode<'a> {
    t: &'static Table,
    cols: &'a [u16],
    origin: i32,
    x_end: i32,
    acc: Vec<char>,
    out: Vec<String>,
    cut: bool,
}

impl Decode<'_> {
    /// The ink in column `x`; blank outside the columns given.
    fn at(&self, x: i32) -> u16 {
        if (self.origin..self.x_end).contains(&x) {
            self.cols[(x - self.origin) as usize]
        } else {
            0
        }
    }

    /// Whether `END_GAP` blank columns begin at `x` (the columns from `x_end` on count as blank).
    fn gap_at(&self, x: i32) -> bool {
        (x..(x + END_GAP).min(self.x_end)).all(|x| self.at(x) == 0)
    }

    /// Whether glyph `g` drawn at pen `p` matches the columns, given the ink `prev` the glyph
    /// before it left in column p-1: that column is checked here, since a glyph with `x0` -1 adds
    /// its left column to it. The ink this glyph leaves in its own last column, for the next one.
    fn fits(&self, g: &Glyph, p: i32, prev: u16) -> Option<u16> {
        if p + g.x0.min(0) < 0 || p + g.adv > self.x_end || self.at(p - 1) != prev | g.col(-1) {
            return None;
        }
        if (p..p + g.adv - 1).any(|x| self.at(x) != g.col(x - p)) {
            return None;
        }
        Some(g.col(g.adv - 1))
    }

    fn step(&mut self, p: i32, prev: u16) {
        if self.out.len() >= MAX_DECODES || self.acc.len() >= MAX_CHARS {
            self.cut = true;
            return;
        }
        let after_space = self.acc.last() == Some(&' ');
        // The text ends after a glyph (never a space) when the gap follows.
        if !self.acc.is_empty() && !after_space && self.at(p - 1) == prev && self.gap_at(p) {
            self.out.push(self.acc.iter().collect());
            return;
        }
        let t = self.t;
        for &i in &t.order {
            let g = &t.glyphs[i];
            if let Some(last) = self.fits(g, p, prev) {
                self.acc.push(g.ch);
                self.step(p + g.adv, last);
                self.acc.pop();
            }
        }
        // A space never leads and never doubles (and never ends: see above).
        if let Some(space) = t.space.filter(|_| !self.acc.is_empty() && !after_space).map(|i| &t.glyphs[i]) {
            if let Some(last) = self.fits(space, p, prev) {
                self.acc.push(' ');
                self.step(p + space.adv, last);
                self.acc.pop();
            }
        }
    }
}

/// Every text the columns `cols` (the first standing at x `origin`) show from pen `pen` on; None
/// when the decode gave up before it had them all.
fn decodes(cols: &[u16], origin: i32, pen: i32, x_end: i32) -> Option<Vec<String>> {
    let mut d = Decode { t: table(), cols, origin, x_end, acc: Vec::new(), out: Vec::new(), cut: false };
    d.step(pen, 0);
    (!d.cut).then_some(d.out)
}

/// Which of several texts drawn alike is the one: the only text, or the only one in ASCII (the
/// merchants and the stores' titles of the market captures are ASCII without exception). None
/// when there is none or when two in ASCII are left.
fn choose<'a>(texts: impl Iterator<Item = &'a str>) -> Option<usize> {
    let texts: Vec<&str> = texts.collect();
    if texts.len() <= 1 {
        return texts.first().map(|_| 0);
    }
    let mut ascii = texts.iter().enumerate().filter(|(_, t)| t.is_ascii()).map(|(i, _)| i);
    let one = ascii.next()?;
    ascii.next().is_none().then_some(one)
}

/// The text drawn from pen `pen` on at cell top `top`, decoded glyph by glyph until `END_GAP`
/// blank columns follow a glyph; the columns from `x_end` on count as blank and no glyph may
/// reach them. The column before the pen must be blank, as after a space or a word gap, unless
/// the first glyph reaches into it. None when nothing fits, when ink is left before the gap that
/// no glyph explains (a tooltip's edge, a cursor), or when different texts draw alike: "fi" and
/// "fì" do (the f's bar fills its last column, where the accent of the ì stands), "iì" and "íi",
/// and the dashes "–—" and "—–"; nothing else of one or two glyphs, with or without a space
/// between them (brute force over the whole table), and no two ASCII texts of three; a search
/// over pairs of decodes of the same columns finds no two ASCII texts of up to seven glyphs
/// drawing alike, at the same pen or at pens up to four apart. The merchants and the stores'
/// titles of the market captures are ASCII without exception, so of several decodes the one in
/// ASCII is taken when it is the only one. None also for a text the decode gave up on (more than
/// `MAX_DECODES` texts, `MAX_CHARS` glyphs), since the decodes it has then are not all of them.
pub fn read(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool) -> Option<String> {
    let x_end = x_end.min(img.w as i32);
    if pen < 0 || pen >= x_end {
        return None;
    }
    let origin = (pen - 1).max(0);
    let mut texts = decodes(&ink_columns(img, top, origin, x_end, ink), origin, pen, x_end)?;
    let one = choose(texts.iter().map(String::as_str))?;
    Some(texts.swap_remove(one))
}

/// The text in a cell whose pen is unknown (a row of the Shop Search): from the first ink column
/// of `x_range` over the cell rows of each top of `top_range`, the pens from three columns before
/// that column to one after it (a glyph's ink starts 0 to 3 columns after its pen, or 1 before it
/// for "j"); the first top whose pens decode to one text, with that pen and top (a range over
/// two lines gives the upper one). The pens of a top are settled together, as [`read`] settles
/// the decodes of one pen: a lone "i" also decodes as "¡" from the pen one column to the left
/// (the same ink columns, the advance two columns longer), and the one in ASCII wins; two texts
/// in ASCII at one top give nothing. A "." also decodes as "·" with the cell top five rows lower
/// and a "_" as "–", which the first top settles when the text's own top is among the tops.
/// Columns outside `x_range` are not looked at, so the range may end at a column's border; it
/// has to begin before the text, since a text cut by its first column would read as its rest.
pub fn read_line(img: &Rgba, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(String, i32, i32)> {
    let (xa, xb) = (x_range.0.max(0), x_range.1.min(img.w as i32));
    let (ta, tb) = top_range;
    if xa >= xb || ta >= tb {
        return None;
    }
    let mut band = Band::new(img, ink, xa, xb, ta);
    for top in ta..tb {
        if top > ta {
            band.down();
        }
        let Some(first) = band.cols.iter().position(|&c| c != 0) else { continue };
        let first = xa + first as i32;
        let mut hits: Vec<(String, i32)> = Vec::new();
        for pen in (first - 3).max(0)..=first + 1 {
            for text in decodes(&band.cols, xa, pen, xb)? {
                if !hits.iter().any(|h| h.0 == text) {
                    hits.push((text, pen));
                }
            }
        }
        if hits.is_empty() {
            continue;
        }
        let (text, pen) = hits.swap_remove(choose(hits.iter().map(|h| h.0.as_str()))?);
        return Some((text, pen, top));
    }
    None
}

/// Draws `text` into the picture at pen `pen` and cell top `top` in `color`, as GDI does: the
/// glyphs' ink at pens advancing by the advance, over whatever is there. The pen after the text;
/// None, and nothing drawn, for a character the table lacks. For tests and tuning pictures.
pub fn paint(img: &mut Rgba, pen: i32, top: i32, text: &str, color: [u8; 4]) -> Option<i32> {
    width(text)?;
    let mut p = pen;
    for c in text.chars() {
        let g = glyph(c)?;
        for (i, &col) in g.cols.iter().enumerate() {
            for r in 0..CELL as i32 {
                if (col >> r) & 1 == 1 {
                    put(img, p + g.x0 + i as i32, top + r, color);
                }
            }
        }
        p += g.adv;
    }
    Some(p)
}

fn put(img: &mut Rgba, x: i32, y: i32, c: [u8; 4]) {
    if (0..img.w as i32).contains(&x) && (0..img.h as i32).contains(&y) {
        let i = ((y as u32 * img.w + x as u32) * 4) as usize;
        img.data[i..i + 4].copy_from_slice(&c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white picture with texts drawn in black at (pen, cell top).
    fn picture(w: u32, h: u32, texts: &[(i32, i32, &str)]) -> Rgba {
        let mut img = Rgba { w, h, data: vec![255; (w * h * 4) as usize] };
        for &(pen, top, text) in texts {
            paint(&mut img, pen, top, text, [0, 0, 0, 255]).expect(text);
        }
        img
    }

    fn capture(stem: &str) -> Rgba {
        crate::imageops::load_png_rgba(&crate::testdata::path().join("market").join(format!("{stem}_panel.png"))).unwrap()
    }

    const TITLE: &str = "Merchant Shop - ";

    #[test]
    fn the_table_has_the_letters_digits_and_signs() {
        let all: String = glyphs().iter().map(|g| g.ch).collect();
        for c in ('A'..='Z').chain('a'..='z').chain('0'..='9').chain("-~_!.| +[]()".chars()) {
            assert!(all.contains(c), "{c:?} fehlt");
        }
        // The two that draw like the space and the "-" are out, and no two glyphs draw alike.
        assert!(!all.contains('\u{a0}') && !all.contains('\u{ad}'));
        for (i, a) in glyphs().iter().enumerate() {
            assert!(!glyphs()[i + 1..].iter().any(|b| a.same_ink(b)), "{:?} doppelt", a.ch);
        }
        assert_eq!(glyphs().len(), 211, "213 lines of the table less the two");
        let space = glyph(' ').unwrap();
        assert_eq!((space.adv, space.w()), (4, 0));
        // The only two glyphs with the same ink columns: the "¡" is the "i" one column to the
        // right of its pen with an advance of 4 instead of 2 (kept: the next glyph tells them
        // apart), which read_line has to settle for a lone "i".
        let (i, inv) = (glyph('i').unwrap(), glyph('¡').unwrap());
        assert_eq!((i.cols == inv.cols, i.adv, i.x0, inv.adv, inv.x0), (true, 2, 0, 4, 1));
        let j = glyph('j').unwrap();
        assert_eq!((j.adv, j.x0, j.w()), (3, -1, 3));
        assert_eq!(j.cols[0], 1 << 13, "the hook of the j, one column left of the pen, in the last row");
        assert_eq!(glyph('-').unwrap().cols, vec![1 << 8; 3]);
        // The ink stays inside the advance and starts at most one column before the pen.
        assert!(glyphs().iter().all(|g| g.x0 >= -1 && g.x0 <= 3 && g.x0 + g.w() <= g.adv), "ink box outside the advance");
        assert!(glyphs().iter().filter(|g| g.w() == 0).all(|g| g.ch == ' '), "a blank glyph besides the space");
    }

    #[test]
    fn the_width_is_the_sum_of_the_advances() {
        let adv: i32 = TITLE.chars().map(|c| glyph(c).unwrap().adv).sum();
        assert_eq!(width(TITLE), Some(adv));
        assert_eq!(adv, 95, "measured in 11935_panel.png: the name starts 95 px after the title's pen");
        assert_eq!(width(""), Some(0));
        assert_eq!(width("Vivin\u{4e2d}"), None);
    }

    #[test]
    fn a_painted_text_is_found_and_read_back() {
        let texts = [
            "Merchant Shop - Vivin",
            "~Broterwerb~",
            "a-b_c~d!",
            "jump Ij|l1 Illl1|",
            "Deal_with_Chipi",
            "+9 Sub Archer ...",
            "162|103",
            "B>Evil",
            "x.",
            "Ninja jj",
        ];
        for (i, text) in texts.iter().enumerate() {
            let (pen, top) = (7 + i as i32, 5 + i as i32 * 3);
            let img = picture(260, 70, &[(pen, top, text)]);
            assert_eq!(find(&img, text, (0, 40), (0, 40), &is_black), Some((pen, top)), "{text}");
            assert_eq!(read(&img, pen, top, img.w as i32, &is_black).as_deref(), Some(*text), "{text}");
            assert_eq!(read_line(&img, (0, 260), (0, 40), &is_black), Some((text.to_string(), pen, top)), "{text}");
        }
        // A title found, the name read after its advance, also one starting with a "j" whose
        // hook stands in the title's last column; a trailing space is no part of the text.
        let img = picture(260, 30, &[(16, 8, "Merchant Shop - jinx ")]);
        assert_eq!(find(&img, TITLE, (0, 40), (0, 20), &is_black), Some((16, 8)));
        assert_eq!(read(&img, 16 + 95, 8, 260, &is_black).as_deref(), Some("jinx"));
        assert_eq!(find(&img, "Merchant Shop - Vivin", (0, 40), (0, 20), &is_black), None);
        // Two lines one under the other: each found at its own top, the first by top first.
        let img = picture(200, 60, &[(10, 4, "6 seven"), (10, 29, "BiG Shop")]);
        assert_eq!(find(&img, "BiG Shop", (0, 40), (0, 40), &is_black), Some((10, 29)));
        assert_eq!(read_line(&img, (0, 200), (0, 40), &is_black), Some(("6 seven".to_string(), 10, 4)));
        assert_eq!(read_line(&img, (0, 200), (20, 40), &is_black), Some(("BiG Shop".to_string(), 10, 29)));
    }

    #[test]
    fn ink_no_glyph_explains_reads_as_nothing() {
        let mut img = picture(80, 20, &[(5, 3, "Vivin")]);
        assert_eq!(read(&img, 5, 3, 80, &is_black).as_deref(), Some("Vivin"));
        // A stray pixel two columns after the "n" (a tooltip's edge, a cursor): nothing.
        let end = 5 + width("Vivin").unwrap();
        put(&mut img, end + 2, 3 + 6, [0, 0, 0, 255]);
        assert_eq!(read(&img, 5, 3, 80, &is_black), None);
        // Blank columns, a pen beyond the end, a text the table cannot draw: nothing.
        let blank = picture(80, 20, &[]);
        assert_eq!(read(&blank, 5, 3, 80, &is_black), None);
        assert_eq!(read(&blank, 80, 3, 80, &is_black), None);
        assert_eq!(read_line(&blank, (0, 80), (0, 6), &is_black), None);
        assert_eq!(find(&blank, "Vivin\u{4e2d}", (0, 80), (0, 6), &is_black), None);
        assert_eq!(find(&blank, " ", (0, 80), (0, 6), &is_black), None);
    }

    #[test]
    fn two_texts_that_draw_alike_read_as_nothing() {
        // The en and the em dash (7 and 11 columns of row 8, no blank column in their advance)
        // draw the same 18 columns in either order: ambiguous.
        let img = picture(60, 20, &[(5, 3, "\u{2013}\u{2014}")]);
        assert_eq!(read(&img, 5, 3, 60, &is_black), None);
        assert_eq!(read_line(&img, (0, 60), (0, 6), &is_black), None);
        // "fì" draws like "fi" (the accent of the ì stands in the last column of the f, on its
        // bar); the names of the game are ASCII, so "fi" it is.
        let img = picture(60, 20, &[(5, 3, "f\u{ec}")]);
        assert_eq!(read(&img, 5, 3, 60, &is_black).as_deref(), Some("fi"));
        // No two ASCII texts of up to three glyphs draw alike (brute force over the table), so a
        // plain name never is ambiguous.
        let img = picture(60, 20, &[(5, 3, "fi")]);
        assert_eq!(read(&img, 5, 3, 60, &is_black).as_deref(), Some("fi"));
    }

    /// read_line tries pens and cell tops around the first ink column, and a text may decode at
    /// more than one of them: a lone "i" at pen 5 is also a "¡" at pen 4 (the same ink columns,
    /// the advance two columns longer, the gap after it all the same), a "." at top 3 also a "·"
    /// at top 8, a "_" a "–" at top 8. The texts of a top's pens are settled together, the one in
    /// ASCII winning, instead of the first pen that decodes winning (the "¡" did, one pen left of
    /// the "i"); the tops come in order, so the text's own top settles it when it is among them.
    #[test]
    fn a_text_that_also_decodes_at_another_pen_or_top_reads_as_the_ascii_one() {
        for text in ["i", ".", "_", "i i", "6 i"] {
            let img = picture(60, 24, &[(5, 3, text)]);
            assert_eq!(read_line(&img, (0, 60), (0, 12), &is_black), Some((text.to_string(), 5, 3)), "{text}");
            assert_eq!(read_line(&img, (0, 60), (3, 4), &is_black), Some((text.to_string(), 5, 3)), "{text}");
        }
        // The "¡" alone is read as the "i" (ASCII wins, as "fì" reads "fi"); a text without an
        // ASCII reading among several stays nothing whatever the pens and tops tried.
        let img = picture(60, 24, &[(5, 3, "\u{a1}")]);
        assert_eq!(read_line(&img, (0, 60), (0, 12), &is_black), Some(("i".to_string(), 6, 3)));
        let img = picture(60, 24, &[(5, 3, "\u{2013}\u{2014}")]);
        assert_eq!(read_line(&img, (0, 60), (0, 12), &is_black), None);
    }

    #[test]
    fn the_merchant_stands_after_the_title() {
        crate::skip_without_fixtures!();
        let img = capture("11935");
        assert_eq!(find(&img, TITLE, (0, 60), (0, 160), &is_black), Some((16, 80)));
        assert_eq!(read(&img, 16 + 95, 80, img.w as i32, &is_black).as_deref(), Some("Vivin"));
        // The search is fast enough for every frame: pens 0 to 300 and tops 0 to 160 here.
        let t = std::time::Instant::now();
        let hit = find(&img, TITLE, (0, 300), (0, 160), &is_black);
        let took = t.elapsed();
        assert_eq!(hit, Some((16, 80)));
        eprintln!("find over 300 x 160: {took:?}");
        for (stem, name) in [("183254", "MoneyInTheBank"), ("18255", "~Broterwerb~")] {
            let img = capture(stem);
            let (pen, top) = find(&img, TITLE, (0, 60), (0, 160), &is_black).expect(stem);
            assert_eq!(read(&img, pen + 95, top, img.w as i32, &is_black).as_deref(), Some(name), "{stem}");
        }
    }

    #[test]
    fn the_shop_searchs_titles_read_from_the_pixels() {
        crate::skip_without_fixtures!();
        // 10001_panel.png: the "Shop Name" column's text starts at x 419 (the item column at
        // 529); the OCR lines of the first and the eighth row have their tops at y 123 and 298.
        // The OCR line's top is the text's first ink row: cell row 3 for the "6", row 2 for the
        // "b" and the "h", so the cell tops are 120 and 296, and the pen is the column the OCR
        // gives (the "6" and the "+" start at their pen).
        let img = capture("10001");
        let first = read_line(&img, (416, 525), (123 - 6, 123 + 3), &is_black).expect("first row");
        let eighth = read_line(&img, (416, 525), (298 - 6, 298 + 3), &is_black).expect("eighth row");
        assert_eq!(first, ("6 seven".to_string(), 419, 120));
        assert_eq!(eighth, ("+9 Sub Archer ...".to_string(), 419, 296));
    }

    /// The truth files of the market captures, sorted, each with its stem.
    fn truths() -> Vec<(String, serde_json::Value)> {
        let dir = crate::testdata::path().join("market");
        let mut paths: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with("_truth.json")).collect();
        paths.sort();
        paths
            .into_iter()
            .map(|p| {
                let stem = p.file_name().unwrap().to_string_lossy().trim_end_matches("_truth.json").to_string();
                (stem, serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap())
            })
            .collect()
    }

    /// The OCR lines of a capture as the tracker read them ("x y w h | text"): x, y and the text.
    fn ocr_lines(stem: &str) -> Vec<(i32, i32, String)> {
        let path = crate::testdata::path().join("market").join(format!("{stem}_panel.txt"));
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (pos, text) = l.split_once(" | ")?;
                let mut v = pos.split_whitespace().map(|n| n.parse::<f32>().ok().map(|f| f as i32));
                Some((v.next()??, v.next()??, text.trim().to_string()))
            })
            .collect()
    }

    /// The merchants of every vending window of the market captures, read with `ink`: how many
    /// there are, how many read exactly, the misses, and the time spent finding and reading.
    fn merchants(ink: &dyn Fn([u8; 4]) -> bool) -> (usize, usize, Vec<String>, std::time::Duration, std::time::Duration) {
        let (mut total, mut exact, mut misses) = (0, 0, Vec::new());
        let (mut finding, mut reading) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
        for (stem, truth) in truths() {
            let vending = truth["windows"].as_array().and_then(|ws| ws.iter().find(|w| w["kind"] == "vending"));
            let Some(merchant) = vending.and_then(|w| w["merchant"].as_str()).filter(|m| !m.is_empty()) else { continue };
            let Ok(img) = crate::imageops::load_png_rgba(&crate::testdata::path().join("market").join(format!("{stem}_panel.png"))) else { continue };
            total += 1;
            let t = std::time::Instant::now();
            let hit = find(&img, TITLE, (0, 60), (0, 160), ink);
            finding += t.elapsed();
            let t = std::time::Instant::now();
            let name = hit.and_then(|(pen, top)| read(&img, pen + 95, top, img.w as i32, ink));
            reading += t.elapsed();
            if name.as_deref() == Some(merchant) {
                exact += 1;
            } else {
                misses.push(format!("{stem}: {merchant:?} -> {name:?} at {hit:?}"));
            }
        }
        (total, exact, misses, finding, reading)
    }

    /// What the rows of the Shop Search's "Shop Name" column give over the captures that show
    /// the window, read with `ink`: rows with a name and how many of them read exactly, rows
    /// under a tooltip (the truth leaves them empty) and how many of them read as nothing, and
    /// the reads that differ from the truth and the rows with a name that read as nothing. The
    /// rows stand 25 px apart under the "Shop Name" head's OCR line, the first one's cell top 19
    /// px below the head's top (10001: head at y 101, cell top 120; 3012: 216 and 235; 7552: 182
    /// and 201); the column's text starts 18 px left of the head's x and the Item column 92 px
    /// right of it (10001: head at x 437, names at 419, items at 529; 4006: 95 and 77).
    fn shop_rows(ink: &dyn Fn([u8; 4]) -> bool) -> (usize, usize, usize, usize, Vec<String>, Vec<String>) {
        let (mut named, mut exact, mut covered, mut covered_none, mut wrong, mut missed) = (0, 0, 0, 0, Vec::new(), Vec::new());
        for (stem, truth) in truths() {
            let search = truth["windows"].as_array().and_then(|ws| ws.iter().find(|w| w["kind"] == "shop_search"));
            let Some(rows) = search.and_then(|w| w["rows"].as_array()).filter(|r| !r.is_empty()) else { continue };
            let lines = ocr_lines(&stem);
            let Some(&(hx, hy, _)) = lines.iter().find(|l| l.2.replace(' ', "").to_lowercase().starts_with("shopname")) else { continue };
            let Ok(img) = crate::imageops::load_png_rgba(&crate::testdata::path().join("market").join(format!("{stem}_panel.png"))) else { continue };
            for (i, row) in rows.iter().enumerate() {
                let want = row["shop_name"].as_str().unwrap_or("");
                let top = hy + 19 + 25 * i as i32;
                let got = read_line(&img, (hx - 21, hx + 88), (top - 3, top + 6), ink);
                if want.is_empty() {
                    covered += 1;
                    covered_none += got.is_none() as usize;
                } else {
                    named += 1;
                    exact += (got.as_ref().map(|g| g.0.as_str()) == Some(want)) as usize;
                    if got.is_none() {
                        missed.push(format!("{stem} Zeile {}: {want:?}", i + 1));
                    }
                }
                if got.as_ref().is_some_and(|g| g.0 != want) {
                    wrong.push(format!("{stem} Zeile {}: {want:?} -> {got:?}", i + 1));
                }
            }
        }
        (named, exact, covered, covered_none, wrong, missed)
    }

    /// Every row of the Shop Search's "Shop Name" column in the captures that show the window:
    /// read exactly or not at all, never wrongly; a row under a tooltip (7552's fifth, 3012's
    /// seventh, 3816's eighth and ninth, 3885's eighth, 180277's and 180345's sixth) not at all.
    /// 111 of the 123 rows with a name read: 4006 shows the window drawn transparent over the
    /// map, its text (38, 35, 31) to (115, 112, 111) instead of black, which `is_black` does not
    /// take, so its ten rows read as nothing; in 180277's eighth row the mouse pointer touches the
    /// text and in 3885's ninth the tooltip's lower edge and the pointer stand in the cell rows.
    #[test]
    fn the_shop_searchs_rows_read_exactly_or_not_at_all() {
        crate::skip_without_fixtures!();
        let (named, exact, covered, covered_none, wrong, missed) = shop_rows(&is_black);
        eprintln!("Ladentitel exakt: {exact} / {named}, verdeckte Zeilen leer: {covered_none} / {covered}, nicht gelesen: {missed:?}");
        assert!(wrong.is_empty(), "falsch gelesen: {wrong:#?}");
        assert_eq!(covered_none, covered);
        assert!(exact >= 111, "{exact} / {named}");
    }

    /// Every vending window of the market captures with a merchant: the title found and the name
    /// read exactly, as the prototype did (105 of 106; 4136 has a tooltip over its title bar).
    /// Prints what the search costs and what other thresholds of black would read.
    #[test]
    #[ignore = "läuft über alle Marktaufnahmen: cargo test --release uifont:: -- --ignored --nocapture"]
    fn the_merchants_of_all_market_captures_read_exactly() {
        crate::skip_without_fixtures!();
        let (total, exact, misses, finding, reading) = merchants(&is_black);
        eprintln!("Händler exakt: {exact} / {total} (find {finding:?}, read {reading:?} in all)");
        for m in &misses {
            eprintln!("  {m}");
        }
        assert!(exact >= 104, "{exact} / {total}: {misses:?}");
        // The cost of the search, 100 times each: the title bar's region of a capture (pens 0 to
        // 300, tops 0 to 160 of 11935, 566 x 558, the title at (16, 80)); a 600 x 470 picture
        // searched whole with the title at its bottom; and a whole capture without the title
        // (4136, 598 x 462, the tooltip over its title bar).
        let img = capture("11935");
        let t = std::time::Instant::now();
        for _ in 0..100 {
            assert_eq!(find(&img, TITLE, (0, 300), (0, 160), &is_black), Some((16, 80)));
        }
        eprintln!("find über 300 x 160 bis zum Treffer: {:?} je Aufruf", t.elapsed() / 100);
        let img = picture(600, 470, &[(16, 440, "Merchant Shop - Vivin")]);
        let t = std::time::Instant::now();
        for _ in 0..100 {
            assert_eq!(find(&img, TITLE, (0, 600), (0, 470), &is_black), Some((16, 440)));
        }
        eprintln!("find über 600 x 470 bis zum Treffer unten: {:?} je Aufruf", t.elapsed() / 100);
        let img = capture("4136");
        let t = std::time::Instant::now();
        for _ in 0..100 {
            assert_eq!(find(&img, TITLE, (0, img.w as i32), (0, img.h as i32), &is_black), None);
        }
        eprintln!("find über das ganze Bild {} x {} ohne Treffer: {:?} je Aufruf", img.w, img.h, t.elapsed() / 100);
        // What a looser black would read: 4006's transparent window from 100 on, while a looser
        // black also takes a tooltip's shadow or the pointer's edge elsewhere (7552's fourth row).
        // None of them reads a row wrongly.
        for thr in [70u8, 100, 120, 140] {
            let ink = move |p: [u8; 4]| p[0] < thr && p[1] < thr && p[2] < thr;
            let (total, exact, misses, _, _) = merchants(&ink);
            let (named, rexact, covered, covered_none, wrong, missed) = shop_rows(&ink);
            eprintln!(
                "Schwelle {thr}: Händler {exact} / {total} ({} daneben), Ladentitel {rexact} / {named}, verdeckt leer {covered_none} / {covered}, falsch {}",
                misses.len(),
                wrong.len()
            );
            for w in &wrong {
                eprintln!("   falsch: {w}");
            }
            for m in &missed {
                eprintln!("   nicht gelesen: {m}");
            }
        }
    }
}
