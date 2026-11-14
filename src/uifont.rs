//! The client's window font, read letter by letter from the pixels: the merchant in a vending
//! window's title bar ("Merchant Shop - Name"), the stores' titles in the Shop Search's list, the
//! signs above the merchants, the items' names in a store's rows (`market_ocr::pixel_name_lines`). The OCR gets 54 of the 106 merchants of the market captures right
//! (it reads "Æroterwerb" for "~Broterwerb~", "OePhiltns" for "DePhiltris" and nothing at all for
//! "MoneyInTheBank"); the pixels give 105 of them exactly, and the one left (4136_panel.png) has
//! a tooltip over its title bar.
//!
//! The client draws every window text with GDI in Tahoma at lfHeight -12 without antialiasing:
//! a cell of 14 rows (ascent 12, descent 2), glyphs of 1 px strokes, black (every channel below
//! 70) on the title bar's blue gradient ((181, 198, 239) and lighter) or on the list's white and
//! grey rows, with a white 1 px halo that leaves the black pixels alone. A string is its glyphs
//! put down at pen positions that advance by each glyph's advance, no kerning: a glyph's ink box
//! starts `x0` columns from the pen (up to 2 before it for "ȉ" and the Greek capitals with a
//! breathing, -1 for "j", "ì" and "€", up to 6 after it for the Hangul vowels standing alone), and
//! the ink of neighbouring glyphs adds up where they overlap (also past a glyph's advance: the
//! caron of "ď", the tilde of "ĩ"). `assets/tahoma12.txt` holds every character Tahoma has, as GDI
//! renders it on its own (`tools/tahoma12.ps1` makes it again): ASCII, Latin-1, Latin Extended,
//! Greek, Cyrillic, Armenian, Georgian, Thai, punctuation and symbols, but no script written right
//! to left. A character Tahoma lacks the client draws from a second font, not by GDI's font
//! linking of Tahoma: the "★" of the sign "★Silk" in 12716_panel.png is the star of Segoe UI
//! Symbol, 7 x 8 pixels with an advance of 10, where Tahoma's linking gives one of 5 x 7 and 8.
//! The table has those characters too where every face the client may ask for draws them alike
//! (the stars, hearts and other symbols, Hangul), and no kana or Han ideograph (they differ).
//!
//! Glyphs that draw pixel for pixel alike (316 groups: "A" and the Greek "Α" and the Cyrillic "А",
//! "Ð" and "Đ", "ë" and "ё", some Hangul at this size) are one glyph of the table with the others
//! as its twins; which of them a text shows is settled by the script of the text's other letters
//! ([`resolve`]): "Ёлка" is Cyrillic, "Ëlise" Latin. U+00A0 and U+00AD draw like the space and the
//! "-" and are not in the table.
//!
//! A character's name may have letters beyond ASCII: a player of the server has a Rogue named
//! "Hödr" (his Basic Information window on 2026-10-16). The client's message table
//! (`data\msgstringtable_ml.csv` in the data.grf) still says "Only alphabet and numbers are
//! available." (`MSI_BAD_CHAR`), but the client is one for ten languages (German, French, Spanish,
//! Turkish, Thai, Chinese, Korean ...) and the server decides; which letters it takes is not to be
//! found in the client. [`read_name`] reads with the glyphs of the characters a name may have
//! ([`name_char`]): printable ASCII, Latin-1 and the rest of the code page 1252 (what a western
//! Windows types: "ö", "ß", "é", "ñ", "€"), and the letters of Latin Extended-A ("ş", "ğ", "ł",
//! "č"), and Han ideographs as the client draws them from Windows' linking of Tahoma (the merchant
//! "恨无涯" of 8.11.2026, see [`HAN`]). A name in another script (Cyrillic, Greek, Thai, Hangul) or
//! with a symbol of the second font reads as no name, never as look-alike letters, and so does one
//! with a letter that another one draws alike ("Ð" and "Đ"). The stores' titles are free text ("★Silk", "B>Evil",
//! "162|103") and the items' names have signs too ("★ Stiletto"): [`read`] and [`read_line`] take
//! every glyph. The character's line over its HP bar is drawn in a bold font ([`read_bold`]).
//!
//! The reading is exact or nothing: [`find`] looks for a known text (the title bar's "Merchant
//! Shop - ") with every column of its advance matching, which stands at pen x 16 and cell top 80
//! in 11935_panel.png; [`read`] then decodes glyph by glyph from a pen until [`END_GAP`] blank
//! columns follow a glyph, and gives nothing when ink is left that no glyph explains or when two
//! texts draw alike; [`read_line`] does the same from the first ink column of a list cell, whose
//! pen and cell top are not known exactly, and settles what the pens tried at a cell top decode to
//! by the same rule. The OCR loses just what the pixels keep: "162|103" (read "162 | 103"), "BiG
//! Shop" ("BiG shop"), the dots of "+9 Sub Archer ...". Whatever the pixels do not give, the
//! callers decide about (`market_ocr::pixel_title` leaves the merchant unknown).

use crate::imageops::Rgba;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The glyph table, one line per character: "CODE advance A B C | x0 y0 w h | rows", the rows
/// from the top of the ink box with '#' for ink and '.' for none, '/' between them; a character
/// without ink has "0 0 0 0 |" and no rows. Header lines (starting with '#') with the font's
/// metrics, the column names and where the second part, the characters Tahoma lacks, begins.
const TABLE: &str = include_str!("../assets/tahoma12.txt");

/// Height of a text cell: 14 rows, 12 above the baseline and 2 below (GDI's text metrics of
/// Tahoma at lfHeight -12).
pub const CELL: u32 = 14;

/// How many columns left of its pen a glyph's ink may reach ("ȉ", "ΐ", "Ἠ": 2), and how many
/// past its advance ("ď", "ĩ": 1; "ƴ", "ᶃ": 2). `tools/tahoma12.ps1` leaves out what reaches
/// farther.
const LEFT: i32 = 2;
const RIGHT: i32 = 2;
/// The columns at a pen that glyphs to come may still add ink to, from `LEFT` before the pen to
/// `RIGHT` after it.
const OPEN: usize = (LEFT + RIGHT) as usize;
/// The widest advance a glyph of the table may have ("⸻": 22).
const MAX_ADV: i32 = 32;

/// Blank columns after a glyph that end a text. Inside a text the widest gap at a pen is a space
/// (4 columns) and the blank lead of the glyph after it (6 at most, the Hangul vowel "ㅏ"
/// standing alone): 10 columns.
pub const END_GAP: i32 = 11;

/// Longest text a decode follows (the client's names and titles are shorter: a character's name
/// has 23 characters at most, the Shop Search cuts a title to 17 and "...").
const MAX_CHARS: usize = 64;

/// How many decodes of the same pixels are collected before the decode gives up on them.
const MAX_DECODES: usize = 32;

/// A glyph of the table: its advance (how far the pen moves), where its ink box starts from the
/// pen, the ink box's columns, bit `r` of a column standing for ink in cell row `r`, and the
/// characters that draw exactly like it (later in the table).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub ch: char,
    pub adv: i32,
    pub x0: i32,
    pub cols: Vec<u16>,
    pub twins: Vec<char>,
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

    #[cfg(test)]
    fn same_ink(&self, other: &Glyph) -> bool {
        self.adv == other.adv && self.x0 == other.x0 && self.cols == other.cols
    }
}

/// The parsed table: the height of its cells, the glyphs in the table's order, each character's
/// glyph (twins too), the space, the ink glyphs that reach left of their pen leave in the two
/// columns before it, and the glyphs to try at a pen ([`Table::candidates`]).
struct Table {
    cell: u32,
    glyphs: Vec<Glyph>,
    by_char: HashMap<char, usize>,
    space: Option<usize>,
    overhangs: Vec<[u16; LEFT as usize]>,
    /// The glyphs whose first ink column at or after the pen is final once they are put down
    /// (no glyph after them can add to it), by that column's offset from the pen and its ink.
    keyed: HashMap<(i32, u16), Vec<usize>>,
    /// The other glyphs with ink, tried at every pen: those with an advance of `LEFT` or less,
    /// and those whose ink starts so late in their advance that the next glyph may add to it.
    loose: Vec<usize>,
    /// The farthest offset of a key in `keyed`.
    key_max: i32,
    /// Every glyph with ink, wider ink first.
    order: Vec<usize>,
}

/// Every glyph of the table: the stores' titles and the items' names ([`read`], [`read_line`]).
fn table() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let (cell, glyphs) = parse(TABLE);
        build(cell, glyphs)
    })
}

/// The Han ideographs as the client draws them in its window font, in the table's form: where
/// Tahoma lacks them, Windows' font linking of Tahoma draws them from MS UI Gothic, 11 x 11 in cell
/// rows 2 to 12 with an advance of 12. A merchant's title bar of 8.11.2026, "Merchant Shop - 恨无涯"
/// (1108-2223320-w0_panel.png), shows them so pixel for pixel; Gulim, SimSun, Microsoft YaHei and
/// MingLiU draw them otherwise. `tools/tahoma12.ps1 -Han` makes the table again: the 12,584 of
/// U+4E00 to U+9FFF that MS UI Gothic has, each drawn by the linking exactly as by MS UI Gothic. A
/// client that draws them from another font (another Windows, another linking) reads none of
/// them: no name rather than another one. Only in the names' table ([`name_table`]): the stores'
/// titles and the items' names keep the table as it was (one of its box-drawing lines might draw
/// like "一").
const HAN: &str = include_str!("../assets/tahoma12han.txt");

/// Whether `c` is a Han ideograph of [`HAN`]'s range (CJK Unified Ideographs).
fn han(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF)
}

/// The characters of the code page 1252 beyond Latin-1 (its bytes 0x80 to 0x9F).
const CP1252_EXTRA: &str = "€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ";

/// Whether a character's name may have `c`: a printable character of ASCII, of Latin-1 or of the
/// code page 1252 (the "ö" of "Hödr", "ß", "é", "ñ", "Ø", "€", "Œ"), a letter of Latin
/// Extended-A ("ş", "ğ", "ı", "ł", "č"), or a Han ideograph (the merchant "恨无涯" on the market,
/// 8.11.2026, see [`HAN`]). See the module's doc for what is known of the names the game allows; a
/// name with anything else (Cyrillic, Greek, Hangul, Thai) reads as nothing.
pub fn name_char(c: char) -> bool {
    matches!(c as u32, 0x20..=0x7E | 0xA1..=0xAC | 0xAE..=0x17F) || CP1252_EXTRA.contains(c) || han(c)
}

/// The glyphs a character's name may have ([`name_char`]), each as the one name character that
/// draws it: a glyph two name characters draw alike ("Ð" and "Đ"; in the window font also "Ĕ" and
/// "Ě", "ĕ" and "ě") is left out, so that a name with it reads as nothing rather than as the
/// other one; its twins beyond the names' characters ("Α", "А" of the "A") are no reading.
fn names_of(glyphs: Vec<Glyph>) -> Vec<Glyph> {
    glyphs
        .into_iter()
        .filter_map(|g| {
            let chars: Vec<char> = std::iter::once(g.ch).chain(g.twins.iter().copied()).filter(|&c| name_char(c)).collect();
            match chars[..] {
                [c] => Some(Glyph { ch: c, twins: Vec::new(), ..g }),
                _ => None,
            }
        })
        .collect()
}

/// The window font's glyphs of the names: the merchant in a title bar ([`read_name`]), the name in
/// the character window ([`read_name_line`]); with the Han ideographs ([`HAN`]).
fn name_table() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let (cell, glyphs) = parse_all(&[TABLE, HAN]);
        build(cell, names_of(glyphs))
    })
}

/// The bold font of the character's line over its HP bar ("Lv.52 Name", white with a black
/// outline): Tahoma Bold at lfHeight -13, glyphs of 2 px stems in a cell of 16 rows (ascent 13,
/// descent 3), as the client draws it (the "v" of "Lv" 7 columns wide, the "5" 20 columns after
/// the "L" in header_win0.png, which Tahoma Bold at -12 draws 6 wide and 19 after). The table has
/// the characters a name may have ([`name_char`]) and no others (`tools/tahoma12.ps1` makes it
/// again, see there).
const BOLD: &str = include_str!("../assets/tahomabold13.txt");

/// Height of a text cell of the bold font: 13 rows above the baseline and 3 below.
pub const BOLD_CELL: u32 = 16;

/// The bold font as the client draws it ([`paint_bold`]).
fn bold_all() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let (cell, glyphs) = parse(BOLD);
        build(cell, glyphs)
    })
}

/// The bold font's glyphs of the names ([`read_bold`]): all of the table but the twins "Ð" and "Đ".
fn bold_table() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let (cell, glyphs) = parse(BOLD);
        build(cell, names_of(glyphs))
    })
}

/// The fonts of the status window (Alt+A), as GDI draws them on this PC: its labels ("Str", "Agi",
/// "Vit", "Int", "Dex", "Luk") in Arial Bold at lfHeight -11, its numbers ("40", "+23") in Arial at
/// -11, not in the window font. Measured on Holycashcow's window of 2026-10-16 17:46: all six
/// labels and all nine characters of its numbers (0-5, 7, 9, "+") pixel for pixel, no other face
/// of tools/tahoma12.ps1 (Tahoma, Verdana, Segoe UI, Microsoft Sans Serif .. at -10 to -13). The
/// client asks for some face Windows draws as Arial (Gulim and Dotum, not installed here, give the
/// same pixels). `tools/tahoma12.ps1` makes the tables again, see there.
const STATUS_LABELS: &str = include_str!("../assets/arialbold11.txt");
const STATUS_NUMBERS: &str = include_str!("../assets/arial11.txt");

fn status_labels() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let (cell, glyphs) = parse(STATUS_LABELS);
        build(cell, glyphs)
    })
}

fn status_numbers() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let (cell, glyphs) = parse(STATUS_NUMBERS);
        build(cell, glyphs)
    })
}

/// [`read`] for a number of the status window ("40", "+23"), in its font ([`STATUS_NUMBERS`]).
pub fn read_status_number(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool) -> Option<String> {
    read_in(status_numbers(), img, pen, top, x_end, ink, None)
}

/// [`paint`] in the status window's fonts, for tests: its labels (`bold`) or its numbers.
pub fn paint_status(img: &mut Rgba, pen: i32, top: i32, text: &str, bold: bool, color: [u8; 4]) -> Option<i32> {
    paint_in(if bold { status_labels() } else { status_numbers() }, img, pen, top, text, color)
}

/// The rows of the Basic Information window below the job ("Base Lv. 64", "Job Lv. 65"): Arial at
/// -11 like the status window's numbers, not the window font (OnlyAutoHunt's window of 2026-10-16
/// 23:58, `werte_7_235845.png`: "Base Lv. 64" pixel for pixel, cap height 8 where Tahoma 12 has
/// 9), printable ASCII. `tools/tahoma12.ps1` makes the table again, see there.
const SMALL_TEXT: &str = include_str!("../assets/arial11text.txt");

fn small_text() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let (cell, glyphs) = parse(SMALL_TEXT);
        build(cell, glyphs)
    })
}

/// [`find`] in the Basic Information window's small font ([`SMALL_TEXT`]): the label of its level
/// row.
pub fn find_small(img: &Rgba, text: &str, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(i32, i32)> {
    find_in(small_text(), img, text, x_range, top_range, ink)
}

/// [`read`] in the Basic Information window's small font ([`SMALL_TEXT`]): the level after its label.
pub fn read_small(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool) -> Option<String> {
    read_in(small_text(), img, pen, top, x_end, ink, None)
}

/// [`width`] in the Basic Information window's small font ([`SMALL_TEXT`]).
pub fn width_small(text: &str) -> Option<i32> {
    width_in(small_text(), text)
}

/// [`paint`] in the Basic Information window's small font ([`SMALL_TEXT`]), for tests.
pub fn paint_small(img: &mut Rgba, pen: i32, top: i32, text: &str, color: [u8; 4]) -> Option<i32> {
    paint_in(small_text(), img, pen, top, text, color)
}

/// [`read_line`] in the Basic Information window's small font ([`SMALL_TEXT`]): the percentage
/// right of its HP and SP bars ("41%"), its weight row ("Weight: 894 / 5000 Zeny: 346,211").
pub fn read_small_line(img: &Rgba, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(String, i32, i32)> {
    read_line_in(small_text(), img, x_range, top_range, ink)
}

/// The numbers inside the HP and SP bars of the Basic Information window ("823 / 1980"): Arial at
/// -10, a size smaller than the rows around them (OnlySage's window of 2026-10-17 01:04: the "9"
/// with its closed belly, the 3 columns of the "/", 7 rows of cap height where Arial 11 has 8),
/// black over the bar's blue and grey. Digits, "/" and the space. `tools/tahoma12.ps1` makes the
/// table again, see there.
const BAR_NUMBERS: &str = include_str!("../assets/arial10.txt");

fn bar_numbers() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let (cell, glyphs) = parse(BAR_NUMBERS);
        build(cell, glyphs)
    })
}

/// [`read_line`] in the font of the numbers inside the HP and SP bars ([`BAR_NUMBERS`]).
pub fn read_bar_line(img: &Rgba, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(String, i32, i32)> {
    read_line_in(bar_numbers(), img, x_range, top_range, ink)
}

/// [`paint`] in the font of the numbers inside the HP and SP bars ([`BAR_NUMBERS`]), for tests.
pub fn paint_bar(img: &mut Rgba, pen: i32, top: i32, text: &str, color: [u8; 4]) -> Option<i32> {
    paint_in(bar_numbers(), img, pen, top, text, color)
}

/// The lookups of a set of glyphs in cells of `cell` rows.
fn build(cell: u32, glyphs: Vec<Glyph>) -> Table {
    let mut by_char = HashMap::new();
    for (i, g) in glyphs.iter().enumerate() {
        for c in std::iter::once(g.ch).chain(g.twins.iter().copied()) {
            by_char.entry(c).or_insert(i);
        }
    }
    let space = glyphs.iter().position(|g| g.ch == ' ');
    let mut overhangs: Vec<[u16; LEFT as usize]> = vec![[0; LEFT as usize]];
    overhangs.extend(glyphs.iter().filter(|g| g.x0 < 0).map(|g| [g.col(-2), g.col(-1)]));
    overhangs.sort_unstable();
    overhangs.dedup();
    let mut order: Vec<usize> = (0..glyphs.len()).filter(|&i| glyphs[i].w() > 0).collect();
    order.sort_by_key(|&i| (-glyphs[i].w(), glyphs[i].ch));
    let (mut keyed, mut loose, mut key_max) = (HashMap::<(i32, u16), Vec<usize>>::new(), Vec::new(), 0);
    for &i in &order {
        let g = &glyphs[i];
        match (0..g.adv - LEFT).find(|&k| g.col(k) != 0) {
            Some(k) => {
                keyed.entry((k, g.col(k))).or_default().push(i);
                key_max = key_max.max(k);
            }
            None => loose.push(i),
        }
    }
    Table { cell, glyphs, by_char, space, overhangs, keyed, loose, key_max, order }
}

/// The height of a table text's cells (its header "# font ... : cell 14 ...", at most 16: a
/// column is a `u16`) and its glyphs: one per drawing, the characters that draw like an earlier
/// glyph its twins; glyphs the reader cannot take (ink outside the cell, more than `LEFT` columns
/// before the pen or `RIGHT` past the advance, no advance, too wide) are left out.
fn parse(text: &str) -> (u32, Vec<Glyph>) {
    parse_all(&[text])
}

/// [`parse`] of table texts one after the other, as one table: the cell of the first, a glyph of a
/// later text that draws like an earlier one its twin. The twins are found by their drawing in a
/// map (the 14,000 glyphs of the window font and the 12,584 Han ideographs, compared each with each,
/// took long).
fn parse_all(texts: &[&str]) -> (u32, Vec<Glyph>) {
    let cell = texts
        .first()
        .and_then(|text| text.lines().find_map(|l| l.strip_prefix("# font ")?.split(" : cell ").nth(1)?.split_whitespace().next()?.parse::<u32>().ok()))
        .filter(|c| (1..=16).contains(c))
        .unwrap_or(CELL);
    let mut out: Vec<Glyph> = Vec::new();
    let mut drawn: HashMap<(i32, i32, Vec<u16>), usize> = HashMap::new();
    for line in texts.iter().flat_map(|t| t.lines()) {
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
        let bbox: Vec<i32> = bbox.trim_end_matches(['|', ' ']).split_whitespace().filter_map(|v| v.parse().ok()).collect();
        let [x0, y0, w, h] = bbox[..] else { continue };
        let inside = w == 0 || (x0 >= -LEFT && x0 + w <= adv + RIGHT && y0 >= 0 && y0 + h <= cell as i32);
        if !(1..=MAX_ADV).contains(&adv) || !inside {
            continue;
        }
        let mut cols = vec![0u16; w.max(0) as usize];
        for (r, row) in rows.split('/').enumerate().take(h.max(0) as usize) {
            let bit = (y0 + r as i32) as u32;
            for (c, b) in cols.iter_mut().zip(row.bytes()) {
                if b == b'#' {
                    *c |= 1 << bit;
                }
            }
        }
        match drawn.get(&(adv, x0, cols.clone())) {
            Some(&i) => out[i].twins.push(ch),
            None => {
                drawn.insert((adv, x0, cols.clone()), out.len());
                out.push(Glyph { ch, adv, x0, cols, twins: Vec::new() });
            }
        }
    }
    (cell, out)
}

/// All glyphs of the table, in its order (ASCII first), one per drawing.
pub fn glyphs() -> &'static [Glyph] {
    &table().glyphs
}

/// The glyph of a character, if the table has it (a twin's is the glyph it draws like).
pub fn glyph(ch: char) -> Option<&'static Glyph> {
    glyph_in(table(), ch)
}

/// The glyph of a character in the bold font ([`BOLD`]), if it has it.
pub fn bold_glyph(ch: char) -> Option<&'static Glyph> {
    glyph_in(bold_all(), ch)
}

fn glyph_in(t: &'static Table, ch: char) -> Option<&'static Glyph> {
    t.by_char.get(&ch).map(|&i| &t.glyphs[i])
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
    columns(CELL, img, top, x0, x1, ink)
}

/// [`ink_columns`] over cells of `cell` rows.
fn columns(cell: u32, img: &Rgba, top: i32, x0: i32, x1: i32, ink: &dyn Fn([u8; 4]) -> bool) -> Vec<u16> {
    let mut cols = vec![0u16; (x1 - x0).max(0) as usize];
    for r in 0..cell as i32 {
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
    cell: u32,
    x0: i32,
    top: i32,
    cols: Vec<u16>,
}

impl<'a> Band<'a> {
    fn new(cell: u32, img: &'a Rgba, ink: &'a dyn Fn([u8; 4]) -> bool, x0: i32, x1: i32, top: i32) -> Self {
        Self { img, ink, cell, x0, top, cols: columns(cell, img, top, x0, x1, ink) }
    }

    fn down(&mut self) {
        self.top += 1;
        let y = self.top + self.cell as i32 - 1;
        for (i, c) in self.cols.iter_mut().enumerate() {
            *c = (*c >> 1) | ((ink_at(self.img, self.x0 + i as i32, y, self.ink) as u16) << (self.cell - 1));
        }
    }
}

/// The advance of a text: how far the pen moves over it. None for a character the table lacks.
pub fn width(text: &str) -> Option<i32> {
    width_in(table(), text)
}

/// [`width`] of a text of the names' characters ([`name_char`], with the Han ideographs of
/// [`HAN`]): a title bar with its merchant ("Merchant Shop - 恨无涯").
pub fn width_name(text: &str) -> Option<i32> {
    width_in(name_table(), text)
}

/// [`width`] in the bold font ([`BOLD`]).
pub fn width_bold(text: &str) -> Option<i32> {
    width_in(bold_all(), text)
}

fn width_in(t: &'static Table, text: &str) -> Option<i32> {
    text.chars().map(|c| glyph_in(t, c).map(|g| g.adv)).sum()
}

/// A text drawn at pen 0: the first column it touches (`lo`, below 0 when it starts with a glyph
/// that reaches left), its columns from there to the end of its advance or its ink, whichever
/// is farther, and its advance.
fn composite(text: &str) -> Option<(i32, Vec<u16>, i32)> {
    composite_in(table(), text)
}

fn composite_in(t: &'static Table, text: &str) -> Option<(i32, Vec<u16>, i32)> {
    let mut placed = Vec::new();
    let (mut pen, mut lo, mut hi) = (0, 0, 0);
    for c in text.chars() {
        let g = glyph_in(t, c)?;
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
/// `top_range` (each from, to). The last two columns of the advance may also hold what a glyph
/// that follows draws left of its pen ("j", "ȉ"), so that a title ending in a space is found
/// whatever name comes after it. None for a text the table cannot draw or one without ink. Out at
/// the first column that differs: the title bar's region of 300 x 160 takes well under a
/// millisecond.
pub fn find(img: &Rgba, text: &str, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(i32, i32)> {
    find_in(table(), img, text, x_range, top_range, ink)
}

/// [`find`] for several texts at once, the band of columns built once: which of `texts` stands
/// first (by cell top, then pen, then its place in `texts`) and where. For the titles of the
/// stores in every language of the client, looked for anywhere in a window
/// (`market_ocr::store_title_drawn`): seventeen texts cost about what one does with [`find`].
pub fn find_any(img: &Rgba, texts: &[&str], x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(usize, i32, i32)> {
    let t = table();
    let comps: Vec<(usize, i32, Vec<u16>, i32)> = texts.iter().enumerate().filter_map(|(i, s)| composite_in(t, s).map(|(lo, c, adv)| (i, lo, c, adv))).filter(|(_, _, c, _)| c.iter().any(|&v| v != 0)).collect();
    let lo_min = comps.iter().map(|c| c.1).min()?;
    let (ta, tb) = top_range;
    let x0 = (x_range.0 + lo_min).max(0);
    let x1 = comps.iter().map(|(_, lo, c, _)| x_range.1 - 1 + lo + c.len() as i32).max()?.min(img.w as i32);
    if x0 >= x1 || ta >= tb {
        return None;
    }
    let mut band = Band::new(t.cell, img, ink, x0, x1, ta);
    for top in ta..tb {
        if top > ta {
            band.down();
        }
        for pen in x_range.0..x_range.1 {
            for (i, lo, comp, adv) in &comps {
                let (n, a) = (comp.len() as i32, pen + lo);
                if a < x0 || a + n > x1 {
                    continue;
                }
                let cols = &band.cols[(a - x0) as usize..(a - x0 + n) as usize];
                let zone = ((adv - LEFT - lo).max(0) as usize)..((adv - lo).min(n) as usize);
                if cols[..zone.start] != comp[..zone.start] || cols[zone.end..] != comp[zone.end..] {
                    continue;
                }
                let (got, want) = (&cols[zone.clone()], &comp[zone.clone()]);
                if t.overhangs.iter().any(|o| got.iter().zip(want).zip(&o[LEFT as usize - got.len()..]).all(|((&g, &w), &m)| g == w | m)) {
                    return Some((*i, pen, top));
                }
            }
        }
    }
    None
}

/// [`find`] for a label of the status window ("Str", "Agi" ..), in its bold font
/// ([`STATUS_LABELS`]).
pub fn find_status_label(img: &Rgba, text: &str, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(i32, i32)> {
    find_in(status_labels(), img, text, x_range, top_range, ink)
}

fn find_in(t: &'static Table, img: &Rgba, text: &str, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(i32, i32)> {
    let (lo, comp, adv) = composite_in(t, text)?;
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
    let overhangs = &t.overhangs;
    // The columns a following glyph may draw into, from the composite's first column.
    let zone = ((adv - LEFT - lo).max(0) as usize)..((adv - lo).min(n) as usize);
    let mut band = Band::new(t.cell, img, ink, xa + lo, xb - 1 + lo + n, ta);
    for top in ta..tb {
        if top > ta {
            band.down();
        }
        for pen in xa..xb {
            let cols = &band.cols[(pen - xa) as usize..(pen - xa + n) as usize];
            if cols[..zone.start] != comp[..zone.start] || cols[zone.end..] != comp[zone.end..] {
                continue;
            }
            let (got, want) = (&cols[zone.clone()], &comp[zone.clone()]);
            if overhangs.iter().any(|o| got.iter().zip(want).zip(&o[LEFT as usize - got.len()..]).all(|((&g, &w), &m)| g == w | m)) {
                return Some((pen, top));
            }
        }
    }
    None
}

/// Which of `texts` a tooltip shows: the client draws the name of what is under the cursor (the
/// enchantment in a slot of an item window: "MHP +100" in 2245159_panel.png) in black on a grey
/// box, each glyph with a shadow of the same black one pixel right and one down. The box is
/// `(x0, y0, x1, y1)`, ends included. A text counts when its ink and shadow are all the black
/// of the box, column for column, at some cell top: nothing else inked, so a text that is the
/// start of another ("MHP +10" of "MHP +100") is not it. `None` when no text or more than one
/// fits.
pub fn shadowed_text<'a>(img: &Rgba, b: (i32, i32, i32, i32), texts: &[&'a str]) -> Option<&'a str> {
    let (x0, y0, x1, y1) = b;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    // Each text with its shadow, without blank columns at either end.
    let drawn: Vec<(&str, Vec<u16>)> = texts
        .iter()
        .filter_map(|&t| {
            let (_, comp, _) = composite(t)?;
            let mut cols = vec![0u16; comp.len() + 1];
            for (i, &c) in comp.iter().enumerate() {
                cols[i] |= c;
                cols[i + 1] |= c << 1;
            }
            let first = cols.iter().position(|&c| c != 0)?;
            let last = cols.iter().rposition(|&c| c != 0)?;
            Some((t, cols[first..=last].to_vec()))
        })
        .collect();
    let mut found: Option<&str> = None;
    for top in (y0 - 2)..=(y1 - 8) {
        // The box's black from this cell top down, 16 rows (the cell and the shadow under it).
        let cols: Vec<u16> = (x0..=x1)
            .map(|x| {
                let mut m = 0u16;
                for r in 0..16 {
                    let y = top + r;
                    if y >= y0 && y <= y1 && ink_at(img, x, y, &is_black) {
                        m |= 1 << r;
                    }
                }
                m
            })
            .collect();
        let (Some(first), Some(last)) = (cols.iter().position(|&c| c != 0), cols.iter().rposition(|&c| c != 0)) else { continue };
        for (t, d) in &drawn {
            if cols[first..=last] == d[..] {
                match found {
                    Some(f) if f != *t => return None,
                    _ => found = Some(t),
                }
            }
        }
    }
    found
}

impl Table {
    /// The glyphs that may stand at pen `p` (the column at `p` being `cols[i]`), given the ink
    /// `pend` the glyphs before left in the columns from `LEFT` before the pen to `RIGHT` after
    /// it: where they left none at or after the pen, the glyphs keyed by the first ink column
    /// from the pen and the loose ones; else all of them. A glyph not given cannot fit
    /// ([`Decode::fits`]): its keyed column is final once it is put down, so the columns before it
    /// are blank and it holds exactly the glyph's ink.
    fn candidates(&self, at: impl Fn(i32) -> u16, p: i32, pend: &[u16; OPEN]) -> Box<dyn Iterator<Item = usize> + '_> {
        if pend[LEFT as usize..].iter().any(|&c| c != 0) {
            return Box::new(self.order.iter().copied());
        }
        let keyed = (0..=self.key_max).find(|&k| at(p + k) != 0).and_then(|k| self.keyed.get(&(k, at(p + k))));
        Box::new(keyed.into_iter().flatten().copied().chain(self.loose.iter().copied()))
    }
}

/// The depth-first decode of one cell's columns: every glyph that matches at the pen is followed
/// until the end gap, and every full decode is kept; `cut` once the decode gave up on a text
/// (`MAX_DECODES` reached or `MAX_CHARS` glyphs deep), so that the decodes kept are not all.
/// `unsure`: pixels the glyphs are not held to (by the same columns; none where it is shorter):
/// ink that may be the text's or another drawing's under it, which the glyphs may take or leave,
/// or pixels that may hold the text's ink or not ([`read_open`]).
struct Decode<'a> {
    t: &'static Table,
    cols: &'a [u16],
    unsure: &'a [u16],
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

    /// The unsure ink in column `x`.
    fn unsure_at(&self, x: i32) -> u16 {
        usize::try_from(x - self.origin).ok().and_then(|i| self.unsure.get(i)).copied().unwrap_or(0)
    }

    /// Whether the glyphs' ink `drawn` is the ink of column `x`, the unsure ink taken or left.
    fn same(&self, drawn: u16, x: i32) -> bool {
        (drawn ^ self.at(x)) & !self.unsure_at(x) == 0
    }

    /// Whether `END_GAP` blank columns begin at `x` (the columns from `x_end` on count as blank,
    /// unsure ink as well).
    fn gap_at(&self, x: i32) -> bool {
        (x..(x + END_GAP).min(self.x_end)).all(|x| self.same(0, x))
    }

    /// Whether glyph `g` drawn at pen `p` matches the columns, given the ink `pend` the glyphs
    /// before it left in the open columns (from `LEFT` before the pen to `RIGHT` after it): the
    /// columns that no glyph after it can reach (up to `LEFT` before its advance's end) hold
    /// exactly the ink drawn, the others no more than there is. The ink left in the open columns
    /// of the next pen.
    fn fits(&self, g: &Glyph, p: i32, pend: &[u16; OPEN]) -> Option<[u16; OPEN]> {
        if p + g.x0 < self.origin || p + g.adv.max(g.x0 + g.w()) > self.x_end {
            return None;
        }
        let lo = p - LEFT;
        let a = g.adv as usize;
        let mut buf = [0u16; MAX_ADV as usize + OPEN];
        buf[..OPEN].copy_from_slice(pend);
        for (i, &c) in g.cols.iter().enumerate() {
            buf[(g.x0 + LEFT) as usize + i] |= c;
        }
        if (0..a).any(|i| !self.same(buf[i], lo + i as i32)) || (a..a + OPEN).any(|i| buf[i] & !(self.at(lo + i as i32) | self.unsure_at(lo + i as i32)) != 0) {
            return None;
        }
        let mut next = [0u16; OPEN];
        next.copy_from_slice(&buf[a..a + OPEN]);
        Some(next)
    }

    /// Whether the text ends at pen `p`: the open columns hold exactly what the glyphs drew, and
    /// `END_GAP` blank columns follow the last ink.
    fn ends(&self, p: i32, pend: &[u16; OPEN]) -> bool {
        let lo = p - LEFT;
        if (0..OPEN).any(|i| !self.same(pend[i], lo + i as i32)) {
            return false;
        }
        let ink_end = (0..OPEN).rev().find(|&i| pend[i] != 0).map_or(p, |i| lo + i as i32 + 1);
        self.gap_at(ink_end.max(p))
    }

    fn step(&mut self, p: i32, pend: [u16; OPEN]) {
        if self.out.len() >= MAX_DECODES || self.acc.len() >= MAX_CHARS {
            self.cut = true;
            return;
        }
        let after_space = self.acc.last() == Some(&' ');
        // The text ends after a glyph (never a space) when the gap follows.
        if !self.acc.is_empty() && !after_space && self.ends(p, &pend) {
            self.out.push(self.acc.iter().collect());
            return;
        }
        let t = self.t;
        // Unsure ink near the pen may hide the column a glyph is keyed by: every glyph then.
        let unsure = (p - LEFT..=p + t.key_max).any(|x| self.unsure_at(x) != 0);
        let tried: Box<dyn Iterator<Item = usize>> = if unsure { Box::new(t.order.iter().copied()) } else { t.candidates(|x| self.at(x), p, &pend) };
        for i in tried {
            let g = &t.glyphs[i];
            if let Some(next) = self.fits(g, p, &pend) {
                self.acc.push(g.ch);
                self.step(p + g.adv, next);
                self.acc.pop();
            }
        }
        // A space never leads and never doubles (and never ends: see above).
        if let Some(space) = t.space.filter(|_| !self.acc.is_empty() && !after_space).map(|i| &t.glyphs[i]) {
            if let Some(next) = self.fits(space, p, &pend) {
                self.acc.push(' ');
                self.step(p + space.adv, next);
                self.acc.pop();
            }
        }
    }
}

/// Every text the columns `cols` (the first standing at x `origin`) show from pen `pen` on in the
/// glyphs of `t`, in their own characters (not their twins), the ink `unsure` taken or left (see
/// [`Decode`]); None when the decode gave up before it had them all.
fn decodes(t: &'static Table, cols: &[u16], unsure: &[u16], origin: i32, pen: i32, x_end: i32) -> Option<Vec<String>> {
    let mut d = Decode { t, cols, unsure, origin, x_end, acc: Vec::new(), out: Vec::new(), cut: false };
    d.step(pen, [0; OPEN]);
    (!d.cut).then_some(d.out)
}

/// The script a letter belongs to, for telling twins apart ([`resolve`]): 0 Latin, 1 Greek, 2
/// Cyrillic, 3 Armenian, 4 Hangul, 5 any other; `None` for whatever is no letter (digits, signs,
/// symbols), which goes with any script.
fn script(c: char) -> Option<u8> {
    // A Han ideograph draws like nothing of another script (its twins are Han too): it goes with
    // any, so that a name of Han and Latin letters ("Ai恨") reads.
    if !c.is_alphabetic() || han(c) {
        return None;
    }
    Some(match c as u32 {
        0x41..=0x5A | 0x61..=0x7A | 0xAA | 0xB5 | 0xBA | 0xC0..=0x2FF | 0x1D00..=0x1D25 | 0x1D2C..=0x1DBF | 0x1E00..=0x1EFF | 0x2071 | 0x207F | 0x2090..=0x209C | 0x212A | 0x212B | 0x2132 | 0x214E | 0x2160..=0x2188 | 0x2C60..=0x2C7F | 0xA720..=0xA7FF | 0xAB30..=0xAB6F | 0xFB00..=0xFB06 | 0xFF21..=0xFF3A | 0xFF41..=0xFF5A => 0,
        0x370..=0x3FF | 0x1D26..=0x1D2A | 0x1F00..=0x1FFF | 0x2126 => 1,
        0x400..=0x52F | 0x1C80..=0x1C8F | 0x1D2B | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => 2,
        0x530..=0x58F | 0xFB13..=0xFB17 => 3,
        0xAC00..=0xD7A3 | 0x1100..=0x11FF | 0x3130..=0x318F => 4,
        _ => 5,
    })
}

/// How unlikely a character is in a name, for settling twins ([`resolve`]): ASCII 0, Latin-1 1
/// (the characters the reader knew before the others came in), the plain letters of Latin
/// Extended-A, Greek, Cyrillic, Armenian and Hangul 2, the rest 100 (phonetic letters and small
/// capitals, Latin Extended-B and Additional, polytonic Greek, letterlike symbols): a reading that
/// needs one of those for a glyph with a plainer twin loses to any reading without.
fn rarity(c: char) -> u32 {
    match c as u32 {
        0..=0x7F => 0,
        0xA0..=0xFF => 1,
        0x100..=0x17F | 0x370..=0x3FF | 0x400..=0x4FF | 0x530..=0x58F | 0x3130..=0x318F | 0xAC00..=0xD7A3 | 0x4E00..=0x9FFF => 2,
        _ => 100,
    }
}

/// A decoded text (in the glyphs' own characters) in the characters it shows. A glyph with twins
/// stands for one of them; the text is read in the one script that has a character for every
/// letter of it, at the least rarity ([`rarity`]) summed over its characters: "Ёлка" is Cyrillic
/// (the "л" and its twin, the small capital "ᴫ", are both Cyrillic), "Jürgen" Latin (the "ü" has no
/// twin), "Мария" Cyrillic (in Latin the "и" and the "я" would be the small capitals "ᴎ" and "ᴙ"),
/// "MAPO" Latin (ASCII wins where everything has a twin). In that script each glyph stands for its
/// least rare character: "Ð" rather than the Croatian "Đ", "Ă" rather than the Vietnamese "Ắ".
/// The reading with its rarity summed; the reading None when two scripts read the text differently
/// at the same rarity or when a glyph has two characters alike in rarity ("Ĕ" and "Ě", two Hangul
/// syllables alike at this size); nothing at all when no script has all its letters (a name of
/// Latin and Cyrillic letters without twins).
fn resolve(t: &Table, text: &str) -> Option<(u32, Option<String>)> {
    let groups: Vec<Vec<char>> = text
        .chars()
        .map(|c| match t.by_char.get(&c).map(|&i| &t.glyphs[i]) {
            Some(g) => std::iter::once(g.ch).chain(g.twins.iter().copied()).collect(),
            None => vec![c],
        })
        .collect();
    let mut scripts: Vec<u8> = groups.iter().flatten().filter_map(|&c| script(c)).collect();
    scripts.sort_unstable();
    scripts.dedup();
    if scripts.is_empty() {
        scripts.push(u8::MAX);
    }
    // The least rarity found, what that script reads, and whether another script read the text
    // differently at the same rarity.
    let mut best: Option<(u32, Option<String>)> = None;
    let mut tie = false;
    'scripts: for s in scripts {
        let (mut sum, mut read) = (0, Some(String::new()));
        for group in &groups {
            let fits: Vec<char> = group.iter().copied().filter(|&c| script(c).map_or(true, |x| x == s)).collect();
            let Some(least) = fits.iter().map(|&c| rarity(c)).min() else { continue 'scripts };
            sum += least;
            let least: Vec<char> = fits.into_iter().filter(|&c| rarity(c) == least).collect();
            match least[..] {
                [c] => {
                    if let Some(r) = read.as_mut() {
                        r.push(c);
                    }
                }
                _ => read = None,
            }
        }
        match &best {
            Some((b, _)) if sum > *b => {}
            Some((b, r)) if sum == *b => tie |= *r != read,
            _ => {
                best = Some((sum, read));
                tie = false;
            }
        }
    }
    best.map(|(sum, read)| (sum, read.filter(|_| !tie)))
}

/// Which of several texts drawn alike is the one, each as [`resolve`] reads it: the least rare,
/// the [`rarity`] of its characters summed ("fi" over "fì" and the ligature "ﬁ", "i" over "¡", "."
/// over "·"; ASCII wins, as the merchants and the stores' titles of the market captures are ASCII
/// without exception). None when two are least rare alike (two in ASCII; "–—", "—–" and two of the
/// box drawing's "─"), or when the least rare one has twins its letters do not settle.
fn choose(texts: Vec<Option<(u32, Option<String>)>>) -> Option<String> {
    let texts: Vec<(u32, Option<String>)> = texts.into_iter().flatten().collect();
    let least = texts.iter().map(|t| t.0).min()?;
    let mut at_least = texts.into_iter().filter(|t| t.0 == least);
    let one = at_least.next()?;
    at_least.next().is_none().then_some(one.1).flatten()
}

/// The text drawn from pen `pen` on at cell top `top`, decoded glyph by glyph until `END_GAP`
/// blank columns follow a glyph; the columns from `x_end` on count as blank and no glyph may
/// reach them. The two columns before the pen must be blank, as after a space or a word gap,
/// unless the first glyph reaches into them. None when nothing fits, when ink is left before the
/// gap that no glyph explains (a tooltip's edge, a cursor), or when different texts draw alike:
/// "fi", "fì" and the ligature "ﬁ" do (the f's bar fills its last column, where the accent of the
/// ì stands), "iì" and "íi", and the dashes "–—" and "—–"; of several decodes the least rare one
/// is taken when it is the only one ([`choose`]). None also for a text the decode gave up on (more
/// than `MAX_DECODES` texts, `MAX_CHARS` glyphs), since the decodes it has then are not all of
/// them, and for one whose twins its letters do not settle ([`resolve`]).
pub fn read(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool) -> Option<String> {
    read_in(table(), img, pen, top, x_end, ink, None)
}

/// [`read`] for a character's name, in the glyphs of the names' characters alone ([`name_char`],
/// [`names_of`]): "Jürgen", "Hödr" or "Łukasz" reads as it is, a name with anything else ("★Silk",
/// the Cyrillic "Мария", the "Ð" that "Đ" draws alike) as nothing, where [`read`] would give it
/// or a look-alike. A Cyrillic "ВОВА" reads as the "BOBA" it looks like, in both.
pub fn read_name(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool) -> Option<String> {
    read_in(name_table(), img, pen, top, x_end, ink, None)
}

/// [`read_name`] in the bold font of the character's line over its HP bar ([`BOLD`]): "Lv.52
/// Hödr" from the pen of its "L", the glyphs' ink being what `ink` takes (the white letters inside
/// their black outline). Its cell has [`BOLD_CELL`] rows.
pub fn read_bold(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool) -> Option<String> {
    read_in(bold_table(), img, pen, top, x_end, ink, None)
}

/// [`read_bold`] where some of the ink may as well be the picture's behind the text
/// (`unsure(x, y)`), as [`read_unsure`] reads the window font: the glyphs may take that ink or
/// leave it, and two texts that differ only there read as nothing.
pub fn read_bold_unsure(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool, unsure: &dyn Fn(i32, i32) -> bool) -> Option<String> {
    read_in(bold_table(), img, pen, top, x_end, ink, Some(Doubt::Ink(unsure)))
}


/// [`read`] where some of the ink may as well be another drawing's under the text or over it:
/// `unsure(x, y)` for those pixels (a store's stack count, whose last digit the client draws
/// under the first letter of the item's name: the "0" of "200" under the "O" of "Oridecon"). The
/// glyphs may take that ink or leave it; all other ink they explain exactly, as for [`read`], and
/// two texts that differ only in the unsure pixels ("nail" and "hail" with the "h"'s stem unsure)
/// read as nothing.
pub fn read_unsure(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool, unsure: &dyn Fn(i32, i32) -> bool) -> Option<String> {
    read_in(table(), img, pen, top, x_end, ink, Some(Doubt::Ink(unsure)))
}

/// [`read_unsure`] where the pixels `open(x, y)` say nothing either way: the glyphs may have ink
/// there or not, whatever the picture shows. For a line another drawing may have inked or wiped
/// (the second line of a wrapped item name in the equipment window, whose ink the first line's
/// white shadow wipes where it falls on it). Two texts that differ only there read as nothing.
/// In the printable ASCII of the item names ([`item_table`]): the open rows over a line hold the
/// accents of all the other letters, whose decodes would be more than the decode follows.
pub fn read_open(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool, open: &dyn Fn(i32, i32) -> bool) -> Option<String> {
    read_in(item_table(), img, pen, top, x_end, ink, Some(Doubt::Open(open)))
}

/// The window font's glyphs of the item names of the English client, printable ASCII: for the
/// reads whose doubtful pixels would let accented look-alikes in ([`read_open`],
/// [`read_unsure_all`]). A name with another letter reads as nothing there.
fn item_table() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        let (cell, glyphs) = parse(TABLE);
        build(cell, glyphs.into_iter().filter(|g| (' '..='~').contains(&g.ch)).map(|g| Glyph { twins: Vec::new(), ..g }).collect())
    })
}

/// Pixels a decode does not hold the glyphs to: ink that may be another drawing's
/// ([`read_unsure`]), or pixels that may hold ink or not ([`read_open`]).
#[derive(Clone, Copy)]
enum Doubt<'a> {
    Ink(&'a dyn Fn(i32, i32) -> bool),
    Open(&'a dyn Fn(i32, i32) -> bool),
}

fn read_in(t: &'static Table, img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool, unsure: Option<Doubt>) -> Option<String> {
    let texts = decodes_at(t, img, pen, top, x_end, ink, unsure)?;
    choose(texts.iter().map(|text| resolve(t, text)).collect())
}

/// Every text [`read_unsure`] could take the pixels for, each in the characters it shows
/// ([`resolve`]) and with how rare they are (summed, see [`rarity`]; [`read_unsure`] takes the
/// least rare), for a caller that tells them apart by other pixels: the first line of a wrapped
/// item name, whose descenders ("y" or "v") lie under the ascenders of the line below. In the
/// item names' ASCII ([`item_table`]). Empty when nothing fits or the decode gave up.
pub fn read_unsure_all(img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool, unsure: &dyn Fn(i32, i32) -> bool) -> Vec<(String, u32)> {
    let t = item_table();
    let mut out: Vec<(String, u32)> = Vec::new();
    for text in decodes_at(t, img, pen, top, x_end, ink, Some(Doubt::Ink(unsure))).unwrap_or_default() {
        if let Some((rare, Some(r))) = resolve(t, &text) {
            if !out.iter().any(|o| o.0 == r) {
                out.push((r, rare));
            }
        }
    }
    out
}

/// The decodes of the cell at `pen` and `top` (see [`read`]), not yet settled.
fn decodes_at(t: &'static Table, img: &Rgba, pen: i32, top: i32, x_end: i32, ink: &dyn Fn([u8; 4]) -> bool, unsure: Option<Doubt>) -> Option<Vec<String>> {
    let x_end = x_end.min(img.w as i32);
    if pen < 0 || pen >= x_end {
        return None;
    }
    let origin = pen - LEFT;
    let cols = columns(t.cell, img, top, origin, x_end, ink);
    let mask = |c: u16, i: usize, u: &dyn Fn(i32, i32) -> bool, inked: bool| (0..t.cell as i32).filter(|&r| (!inked || c >> r & 1 == 1) && u(origin + i as i32, top + r)).fold(0, |m, r| m | 1 << r);
    let doubt: Vec<u16> = match unsure {
        // The unsure ink: only where there is ink.
        Some(Doubt::Ink(u)) => cols.iter().enumerate().map(|(i, &c)| mask(c, i, u, true)).collect(),
        Some(Doubt::Open(u)) => cols.iter().enumerate().map(|(i, &c)| mask(c, i, u, false)).collect(),
        None => Vec::new(),
    };
    decodes(t, &cols, &doubt, origin, pen, x_end)
}

/// The text in a cell whose pen is unknown (a row of the Shop Search): from the first ink column
/// of `x_range` over the cell rows of each top of `top_range`, the pens from six columns before
/// that column (a glyph's ink starts up to 6 columns after its pen) to two after it (a glyph's
/// ink starts up to 2 before it), with that pen and top. A text counts at a top only where its
/// ink stays inside the cell (the rows just above and below it are blank over the text's
/// columns): every glyph draws inside its cell, so a text whose ink goes on beyond it belongs to
/// another top (the ascenders of a line seen through a cell too high decode as "ͺ", the Greek
/// iota below). The texts of the first top that has one and of the tops up to a cell's height
/// below it are settled together, as [`read`] settles the decodes of one pen: a lone "i" also
/// decodes as "¡" from the pen one column to the left (the same ink columns, the advance two
/// columns longer), a "." as "ͺ" two rows higher and as "·" five rows lower, a "_" as "–", and the
/// least rare one wins ([`choose`]); two texts in ASCII give nothing. A range over two lines gives
/// the upper one. Columns outside `x_range` are not looked at, so the range may end at a column's
/// border; it has to begin before the text, since a text cut by its first column would read as
/// its rest.
pub fn read_line(img: &Rgba, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(String, i32, i32)> {
    read_line_in(table(), img, x_range, top_range, ink)
}

/// [`read_line`] for a character's name, in the glyphs of [`read_name`]: the name in the character
/// window, whose pen and cell top OCR gives only roughly.
pub fn read_name_line(img: &Rgba, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(String, i32, i32)> {
    read_line_in(name_table(), img, x_range, top_range, ink)
}

fn read_line_in(t: &'static Table, img: &Rgba, x_range: (i32, i32), top_range: (i32, i32), ink: &dyn Fn([u8; 4]) -> bool) -> Option<(String, i32, i32)> {
    let (xa, xb) = (x_range.0.max(0), x_range.1.min(img.w as i32));
    let (ta, tb) = top_range;
    if xa >= xb || ta >= tb {
        return None;
    }
    let cell = t.cell as i32;
    let lead = t.glyphs.iter().map(|g| g.x0).max().unwrap_or(0);
    // Whether the text drawn at (pen, top) leaves ink just above or below its cell.
    let spills = |text: &str, pen: i32, top: i32| {
        let Some((lo, cols, _)) = composite_in(t, text) else { return true };
        let (x0, x1) = ((pen + lo).max(xa), (pen + lo + cols.len() as i32).min(xb));
        (x0..x1).any(|x| ink_at(img, x, top - 1, ink) || ink_at(img, x, top + cell, ink))
    };
    let mut band = Band::new(t.cell, img, ink, xa, xb, ta);
    let mut hits: Vec<(String, i32, i32)> = Vec::new();
    for top in ta..tb {
        if top > ta {
            band.down();
        }
        if hits.first().is_some_and(|h| top >= h.2 + cell) {
            break;
        }
        let Some(first) = band.cols.iter().position(|&c| c != 0) else { continue };
        let first = xa + first as i32;
        for pen in (first - lead).max(0)..=first + LEFT {
            for text in decodes(t, &band.cols, &[], xa, pen, xb)? {
                if !hits.iter().any(|h| h.0 == text) && !spills(&text, pen, top) {
                    hits.push((text, pen, top));
                }
            }
        }
    }
    let texts: Vec<Option<(u32, Option<String>)>> = hits.iter().map(|h| resolve(t, &h.0)).collect();
    let text = choose(texts.clone())?;
    let hit = &hits[texts.iter().position(|t| t.as_ref().and_then(|t| t.1.as_deref()) == Some(&text))?];
    Some((text, hit.1, hit.2))
}

/// Draws `text` into the picture at pen `pen` and cell top `top` in `color`, as GDI does: the
/// glyphs' ink at pens advancing by the advance, over whatever is there. The pen after the text;
/// None, and nothing drawn, for a character the table lacks. For tests and tuning pictures.
pub fn paint(img: &mut Rgba, pen: i32, top: i32, text: &str, color: [u8; 4]) -> Option<i32> {
    paint_in(table(), img, pen, top, text, color)
}

/// [`paint`] in the bold font ([`BOLD`]), the glyphs' ink only (the client draws a black outline
/// around it first). For tests.
pub fn paint_bold(img: &mut Rgba, pen: i32, top: i32, text: &str, color: [u8; 4]) -> Option<i32> {
    paint_in(bold_all(), img, pen, top, text, color)
}

fn paint_in(t: &'static Table, img: &mut Rgba, pen: i32, top: i32, text: &str, color: [u8; 4]) -> Option<i32> {
    width_in(t, text)?;
    let mut p = pen;
    for c in text.chars() {
        let g = glyph_in(t, c)?;
        for (i, &col) in g.cols.iter().enumerate() {
            for r in 0..t.cell as i32 {
                if (col >> r) & 1 == 1 {
                    put(img, p + g.x0 + i as i32, top + r, color);
                }
            }
        }
        p += g.adv;
    }
    Some(p)
}

/// Whether the reader gives `text` back exactly where the client draws it on its own ([`read`]
/// after [`paint`]): false for a character the table lacks, and for a text the reader settles to
/// another one or to none ("Đuro" reads "Ðuro", "Ĕva" nothing, a text with two spaces in a row
/// nothing).
pub fn readable(text: &str) -> bool {
    readable_in(table(), table(), text)
}

/// [`readable`] for a character's name ([`read_name`]): only the names' characters, and neither
/// "Ðuro" nor "Đuro" (the two draw alike).
pub fn readable_name(text: &str) -> bool {
    text.chars().all(name_char) && readable_in(name_table(), name_table(), text)
}

/// [`readable_name`] in the bold font ([`read_bold`]).
pub fn readable_bold(text: &str) -> bool {
    text.chars().all(name_char) && readable_in(bold_all(), bold_table(), text)
}

/// Whether `text`, drawn in the glyphs of `drawn`, reads back as itself in those of `t`.
fn readable_in(drawn: &'static Table, t: &'static Table, text: &str) -> bool {
    let Some(w) = width_in(drawn, text) else { return false };
    let pen = LEFT + 2;
    let mut img = Rgba { w: (pen + w + RIGHT + END_GAP + 2) as u32, h: drawn.cell + 2, data: Vec::new() };
    img.data = vec![255; (img.w * img.h * 4) as usize];
    paint_in(drawn, &mut img, pen, 1, text, [0, 0, 0, 255]).is_some() && read_in(t, &img, pen, 1, img.w as i32, &is_black, None).as_deref() == Some(text)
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
        // The two that draw like the space and the "-" are out, and no two glyphs draw alike: a
        // character drawn like an earlier one is that glyph's twin.
        assert!(glyph('\u{a0}').is_none() && glyph('\u{ad}').is_none());
        for (i, a) in glyphs().iter().enumerate() {
            assert!(!glyphs()[i + 1..].iter().any(|b| a.same_ink(b)), "{:?} doppelt", a.ch);
        }
        // 14356 characters: 2682 of Tahoma, 11674 of the second font (symbols and Hangul); 375 of
        // them draw like an earlier one, in 316 groups ("A", "Α" and "А").
        let lines = TABLE.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).count();
        let twins: usize = glyphs().iter().map(|g| g.twins.len()).sum();
        assert_eq!((lines, glyphs().len(), twins, glyphs().iter().filter(|g| !g.twins.is_empty()).count()), (14356, 13981, 375, 316));
        assert_eq!(glyph('А').map(|g| (g.ch, g.twins.clone())), Some(('A', vec!['Α', 'А'])));
        assert_eq!(glyph('Đ').map(|g| g.ch), Some('Ð'));
        let space = glyph(' ').unwrap();
        assert_eq!((space.adv, space.w()), (4, 0));
        // The "¡" is the "i" one column to the right of its pen with an advance of 4 instead of 2
        // (kept: the next glyph tells them apart), which read_line has to settle for a lone "i".
        let (i, inv) = (glyph('i').unwrap(), glyph('¡').unwrap());
        assert_eq!((i.cols == inv.cols, i.adv, i.x0, inv.adv, inv.x0), (true, 2, 0, 4, 1));
        let j = glyph('j').unwrap();
        assert_eq!((j.adv, j.x0, j.w()), (3, -1, 3));
        assert_eq!(j.cols[0], 1 << 13, "the hook of the j, one column left of the pen, in the last row");
        assert_eq!(glyph('-').unwrap().cols, vec![1 << 8; 3]);
        // The star of the second font as the sign "★Silk" of 12716_panel.png shows it: 7 x 8, two
        // columns after its pen, advance 10.
        let star = glyph('★').unwrap();
        assert_eq!((star.adv, star.x0, star.w(), star.cols[3]), (10, 2, 7, 0b11_1111_0000), "{star:?}");
        // The ink stays within LEFT columns before the pen and RIGHT past the advance, the widest
        // gap inside a text (a space and the longest lead) is shorter than END_GAP, and no glyph
        // but the space is blank.
        assert!(glyphs().iter().all(|g| g.x0 >= -LEFT && g.x0 + g.w() <= g.adv + RIGHT && g.adv <= MAX_ADV), "ink box outside the advance");
        assert_eq!(glyphs().iter().map(|g| g.x0).max(), Some(6));
        assert!(space.adv + glyphs().iter().map(|g| g.x0).max().unwrap() < END_GAP);
        assert!(glyphs().iter().filter(|g| g.w() == 0).all(|g| g.ch == ' '), "a blank glyph besides the space");
        // The table has Latin Extended, Greek, Cyrillic and Hangul, but no Han ideograph or kana
        // (the second font's glyph depends on the charset asked for) and nothing written right to
        // left.
        for c in "ŁłŞşŻżĞğŐőŘřĐđΩωЖжЯяß€★☆♥♪가힣".chars() {
            assert!(glyph(c).is_some(), "{c:?} fehlt");
        }
        for c in "中あアשع".chars() {
            assert!(glyph(c).is_none(), "{c:?} in the table");
        }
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
        // draw the same 18 columns in either order, and so do two of the box drawing's "─":
        // ambiguous.
        let img = picture(60, 20, &[(5, 3, "\u{2013}\u{2014}")]);
        assert_eq!(read(&img, 5, 3, 60, &is_black), None);
        assert_eq!(read_line(&img, (0, 60), (0, 6), &is_black), None);
        // "fì" draws like "fi" (the accent of the ì stands in the last column of the f, on its
        // bar) and like the ligature "ﬁ": the least rare, "fi" it is, also in a name with other
        // letters beyond ASCII.
        let img = picture(60, 20, &[(5, 3, "f\u{ec}")]);
        assert_eq!(read(&img, 5, 3, 60, &is_black).as_deref(), Some("fi"));
        let img = picture(60, 20, &[(5, 3, "fi")]);
        assert_eq!(read(&img, 5, 3, 60, &is_black).as_deref(), Some("fi"));
        let img = picture(80, 20, &[(5, 3, "Žofie")]);
        assert_eq!(read(&img, 5, 3, 80, &is_black).as_deref(), Some("Žofie"));
    }

    /// read_line tries pens and cell tops around the first ink column, and a text may decode at
    /// more than one of them: a lone "i" at pen 5 is also a "¡" at pen 4 (the same ink columns,
    /// the advance two columns longer, the gap after it all the same), a "." at top 3 also a "·"
    /// at top 8 and a "ͺ" at top 1, a "_" a "–" at top 8. The texts of the pens and of the tops up
    /// to a cell's height below the first are settled together, the least rare winning, instead of
    /// the first pen or top that decodes winning (the "¡" did, one pen left of the "i").
    #[test]
    fn a_text_that_also_decodes_at_another_pen_or_top_reads_as_the_ascii_one() {
        for text in ["i", ".", "_", "i i", "6 i"] {
            let img = picture(60, 24, &[(5, 3, text)]);
            assert_eq!(read_line(&img, (0, 60), (0, 12), &is_black), Some((text.to_string(), 5, 3)), "{text}");
            assert_eq!(read_line(&img, (0, 60), (3, 4), &is_black), Some((text.to_string(), 5, 3)), "{text}");
        }
        // The "¡" alone is read as the "i" (ASCII wins, as "fì" reads "fi"); texts alike in rarity
        // stay nothing whatever the pens and tops tried.
        let img = picture(60, 24, &[(5, 3, "\u{a1}")]);
        assert_eq!(read_line(&img, (0, 60), (0, 12), &is_black), Some(("i".to_string(), 6, 3)));
        let img = picture(60, 24, &[(5, 3, "\u{2013}\u{2014}")]);
        assert_eq!(read_line(&img, (0, 60), (0, 12), &is_black), None);
    }

    /// Every character a name may have but the space ([`name_char`]): printable ASCII, Latin-1
    /// without the soft hyphen, the code page 1252's own (the "€", the quotes and dashes), the
    /// letters of Latin Extended-A.
    fn name_chars() -> Vec<char> {
        let mut chars: Vec<char> = (' '..='\u{17f}').chain(CP1252_EXTRA.chars()).filter(|&c| name_char(c) && c != ' ').collect();
        chars.sort_unstable();
        chars.dedup();
        chars
    }

    /// The name characters that another one draws alike: no reading of a name with one of them.
    const WINDOW_TWINS: &str = "ÐĐĔĚĕě";
    const BOLD_TWINS: &str = "ÐĐ";

    /// Names with characters beyond ASCII drawn after the title and read back exactly: the umlauts
    /// and the "ß" of German, the accents of French and Spanish, the letters of Turkish, Polish and
    /// Czech, the signs of the code page 1252, the glyphs whose ink reaches past their advance
    /// ("ď", "ĩ"). Names in other scripts or with a symbol of the second font read as nothing
    /// (where [`read`] gives them), as do names with a letter another one draws alike ("Ðuro" and
    /// "Đuro").
    #[test]
    fn names_with_special_characters_read_back_exactly() {
        let names = [
            "Hödr", "Jürgen", "Ärger", "Öhrli", "Übel", "ßlade", "Straße", "Café'Bar", "Zoë", "Señor", "Ñoño", "Ça_va", "Øystein", "Ægir", "Åsa", "Łukasz",
            "Şükrü", "Ğüneş", "Iİıi", "Žofie", "Œuvre", "€uro", "Ťďa", "Ďuro", "Tĩnh", "x_Ølaf_x", "Ŧhe~Ŋight", "Ÿvonne", "ƒoo", "Hö dr", "~Ölf~", "Ëlise",
        ];
        for (i, name) in names.iter().enumerate() {
            let img = picture(300, 30, &[(16, 8, &format!("{TITLE}{name}"))]);
            assert_eq!(read_name(&img, 16 + 95, 8, img.w as i32, &is_black).as_deref(), Some(*name), "{name}");
            assert!(readable(name) && readable_name(name), "{name}");
            let (pen, top) = (5 + i as i32 % 7, 3 + i as i32 % 5);
            let img = picture(300, 30, &[(pen, top, name)]);
            assert_eq!(read_name_line(&img, (0, 300), (0, 12), &is_black), Some((name.to_string(), pen, top)), "{name}");
        }
        for name in ["Ðark★", "☆Lumi☆", "Ёлка", "Мария", "Μαρία", "Ἠλίας", "Արամ", "김민준", "♥Love♥", "Café ♪ Bar", "Žofie-ȉ", "Đuro", "Ðuro", "Ěva", "Ĕva"] {
            let img = picture(300, 30, &[(16, 8, &format!("{TITLE}{name}"))]);
            assert_eq!(read_name(&img, 16 + 95, 8, img.w as i32, &is_black), None, "{name}");
            assert!(!readable_name(name), "{name}");
            let img = picture(300, 30, &[(5, 3, name)]);
            assert_eq!(read_name_line(&img, (0, 300), (0, 12), &is_black), None, "{name}");
        }
    }

    /// Every character a name may have, a dozen to a name, each after an "a" (two of them in a row
    /// are the next test's), read back exactly in the window font after the title and in the bold
    /// font of the character's line, but the twins; a Cyrillic "ВОВА" reads as the "BOBA" it looks
    /// like letter for letter, as the client shows it, and one with a letter that has no twin among
    /// the names' characters as nothing.
    #[test]
    fn every_name_character_reads_back_in_both_fonts() {
        let chars = name_chars();
        // 94 of ASCII, 94 of Latin-1, 20 of the code page 1252 beyond it, 128 of Latin Extended-A.
        assert_eq!(chars.len(), 336);
        let (window, bold): (Vec<char>, Vec<char>) = (
            chars.iter().copied().filter(|c| !WINDOW_TWINS.contains(*c)).collect(),
            chars.iter().copied().filter(|c| !BOLD_TWINS.contains(*c)).collect(),
        );
        let name_of = |chunk: &[char]| chunk.iter().map(|c| format!("a{c}")).collect::<String>();
        for (i, chunk) in window.chunks(12).enumerate() {
            let name = name_of(chunk);
            let img = picture(400, 30, &[(16, 8, &format!("{TITLE}{name}"))]);
            assert_eq!(read_name(&img, 16 + 95, 8, img.w as i32, &is_black).as_deref(), Some(name.as_str()), "chunk {i}");
            assert!(readable_name(&name), "{name}");
        }
        for (i, chunk) in bold.chunks(12).enumerate() {
            let name = name_of(chunk);
            let mut img = Rgba { w: 400, h: 30, data: vec![255; 400 * 30 * 4] };
            paint_bold(&mut img, 9, 5, &name, [0, 0, 0, 255]).expect(&name);
            assert_eq!(read_bold(&img, 9, 5, img.w as i32, &is_black).as_deref(), Some(name.as_str()), "chunk {i}");
            assert!(readable_bold(&name), "{name}");
        }
        for c in WINDOW_TWINS.chars() {
            assert!(!readable_name(&format!("x{c}y")), "{c}");
        }
        for c in BOLD_TWINS.chars() {
            assert!(!readable_bold(&format!("x{c}y")), "{c}");
        }
        assert!(readable_bold("ĔaĚaĕaě"), "four glyphs of their own in bold");
        // Only the names' characters, in either font.
        for name in ["Мария", "김민준", "★Silk", "Tab\there", ""] {
            assert!(!readable_name(name) && !readable_bold(name), "{name}");
        }
        let back = |text: &str| read_name(&picture(200, 20, &[(5, 3, text)]), 5, 3, 200, &is_black);
        assert_eq!(back("ВОВА").as_deref(), Some("BOBA"));
        assert_eq!(back("ВОВАж"), None);
    }

    /// Names of Han ideographs ([`HAN`]) after the title, alone or with Latin letters and digits,
    /// read back exactly as names; the table of the stores' titles and the items' names
    /// ([`read`]) has none of them. The merchant of 8.11.2026, "恨无涯", as the client drew it in his
    /// title bar (1108-2223320-w0_panel.png): its three glyphs are the table's, pixel for pixel.
    #[test]
    fn names_of_han_ideographs_read_back_exactly() {
        let (_, ideographs) = parse(HAN);
        assert!(ideographs.len() > 12_000 && ideographs.iter().all(|g| han(g.ch) && g.adv == 12), "{}", ideographs.len());
        for name in ["恨无涯", "Ai恨", "无名123", "龍_x", "一二三"] {
            let mut img = picture(300, 30, &[(16, 8, TITLE)]);
            paint_in(name_table(), &mut img, 16 + 95, 8, name, [0, 0, 0, 255]).expect(name);
            assert_eq!(read_name(&img, 16 + 95, 8, img.w as i32, &is_black).as_deref(), Some(name), "{name}");
            assert!(readable_name(name) && !readable(name), "{name}");
        }
        crate::skip_without_fixtures!();
        let img = capture("1108-2223320-w0");
        let (pen, top) = find(&img, TITLE, (0, 60), (100, 130), &is_black).expect("Titel");
        assert_eq!(read_name(&img, pen + width(TITLE).unwrap(), top, img.w as i32, &is_black).as_deref(), Some("恨无涯"));
    }

    /// Every text of two name characters (112 896 of them) in either font, decoded as a name: it
    /// reads as drawn, or as nothing (one of the twins in it, or two dashes that draw alike in
    /// either order), or as the plainer text drawing pixel for pixel alike where the second
    /// glyph's ink covers what tells the first one apart (the accent of an "ì" on the bar of an
    /// "f") or a character draws like two others (the "…" like "..."). Those are listed: what the
    /// reader cannot tell apart, it gives as the least rare reading ([`choose`]).
    #[test]
    fn texts_of_two_name_characters_read_back_or_as_their_pixel_twin() {
        let chars = name_chars();
        // The ink columns of a text, without blank ones at either end.
        let ink = |c: Vec<u16>| {
            let (a, b) = (c.iter().position(|&x| x != 0).unwrap_or(0), c.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1));
            c[a..b.max(a)].to_vec()
        };
        for (font, drawn, names, twins) in [("Fenster", table(), name_table(), WINDOW_TWINS), ("fett", bold_all(), bold_table(), BOLD_TWINS)] {
            let (mut as_drawn, mut nothing, mut none, mut other) = (0, 0, Vec::new(), Vec::new());
            for &a in &chars {
                for &b in &chars {
                    let text = format!("{a}{b}");
                    let (lo, cols, _) = composite_in(drawn, &text).unwrap();
                    let origin = lo - LEFT;
                    let mut all = vec![0u16; LEFT as usize];
                    all.extend_from_slice(&cols);
                    all.extend(std::iter::repeat(0).take(END_GAP as usize));
                    let got = decodes(names, &all, &[], origin, 0, origin + all.len() as i32).and_then(|d| choose(d.iter().map(|t| resolve(names, t)).collect()));
                    match got {
                        Some(g) if g == text => as_drawn += 1,
                        None if text.chars().any(|c| twins.contains(c)) => nothing += 1,
                        None => none.push(text),
                        Some(g) => {
                            assert_eq!(composite_in(drawn, &g).map(|c| ink(c.1)), Some(ink(cols)), "{font}: {text:?} -> {g:?} draws otherwise");
                            other.push(format!("{text}>{g}"));
                        }
                    }
                }
            }
            eprintln!(
                "{font}: {as_drawn} wie gezeichnet, {nothing} nichts (Zwillinge), {} nichts sonst: {}, {} als pixelgleicher anderer Text: {}",
                none.len(),
                none.join(" "),
                other.len(),
                other.join(" ")
            );
            if font == "Fenster" {
                // An accented "i" next to another "i" or after a "ď" or "ĩ" (the accents meet),
                // the long s before them, the dashes in either order.
                assert_eq!(none.join(" "), "iì íi íì ďî ďï ďī ĩî ĩï ĩī ſî ſï –— —– —€");
                // The ink of a final "’" stands where the caron of "ď" and "ľ" does, the bar of an
                // "f" (and of others) covers the accent of a "ì", an "í" before a "ĩ" or "ĭ" meets
                // its accent, the dotless "ı" after a glyph whose ink reaches into its dot's place.
                assert_eq!(other.join(" "), "d’>ď fì>fi l’>ľ ¯ì>¯i íĩ>iĩ íĭ>iĭ ďı>ďi ĩı>ĩi ĭì>ĭi ľì>ľi ľ’>l” řì>ři ťì>ťi ſì>ſi ––>—-");
            } else {
                assert_eq!(none.join(" "), "tŉ ťn –— —–");
                // In bold the "…" is three dots with their gaps: it reads as "...".
                assert!(other.len() == chars.len() - 2 && other.iter().all(|o| o.ends_with("…>") || o.contains("…>") && o.ends_with("...")), "{other:?}");
            }
        }
    }

    /// Twins settled by the other letters of the text, ASCII where every letter has one, and
    /// nothing where the drawing leaves the choice open.
    #[test]
    fn twins_are_settled_by_the_texts_script_or_not_at_all() {
        let back = |text: &str| read(&picture(200, 20, &[(5, 3, text)]), 5, 3, 200, &is_black);
        // Every letter of "ВОВА" (Cyrillic) draws like a Latin capital: read in ASCII, as the
        // client shows it.
        assert_eq!(back("ВОВА").as_deref(), Some("BOBA"));
        // A letter without a Latin twin decides for Cyrillic, one without a Cyrillic twin for
        // Latin; letters of both without twins: no script has them all.
        assert_eq!(back("ВОВАж").as_deref(), Some("ВОВАж"));
        assert_eq!(back("Ëlise").as_deref(), Some("Ëlise"));
        assert_eq!(back("Ёж").as_deref(), Some("Ёж"));
        assert_eq!(back("Vivinж"), None);
        // "Ð" and "Đ" draw alike: the Latin-1 one, which the reader knew before. "Ĕ" and "Ě" do
        // too, both Latin Extended-A: nothing. Two Hangul syllables alike at this size: nothing.
        assert_eq!(back("Đuro").as_deref(), Some("Ðuro"));
        assert_eq!(back("Ěva"), None);
        assert_eq!(glyph('걙').map(|g| g.ch), Some('갡'));
        assert_eq!(back("갡"), None);
        // Signs and the letters drawn like them: the sign ("'" and the saltillo "ꞌ").
        assert_eq!(back("O'Neil").as_deref(), Some("O'Neil"));
    }

    /// The signs above the merchants are drawn in the same font: "★Silk" in 12716_panel.png
    /// (the star from the second font, the letters from Tahoma) and "ZERØ SHOP #17" in
    /// 179051_panel.png (the "Ø" from Tahoma).
    #[test]
    fn the_signs_with_a_star_and_a_slashed_o_read_from_a_capture() {
        crate::skip_without_fixtures!();
        let img = capture("12716");
        assert_eq!(read_line(&img, (360, 410), (258, 268), &is_black), Some(("★Silk".to_string(), 14 + 352, 263)));
        let img = capture("179051");
        assert_eq!(read_line(&img, (510, 620), (18, 28), &is_black).map(|r| r.0), Some("ZERØ SHOP #17".to_string()));
    }

    #[test]
    fn the_merchant_stands_after_the_title() {
        crate::skip_without_fixtures!();
        let img = capture("11935");
        assert_eq!(find(&img, TITLE, (0, 60), (0, 160), &is_black), Some((16, 80)));
        assert_eq!(read_name(&img, 16 + 95, 80, img.w as i32, &is_black).as_deref(), Some("Vivin"));
        // The search is fast enough for every frame: pens 0 to 300 and tops 0 to 160 here.
        let t = std::time::Instant::now();
        let hit = find(&img, TITLE, (0, 300), (0, 160), &is_black);
        let took = t.elapsed();
        assert_eq!(hit, Some((16, 80)));
        eprintln!("find over 300 x 160: {took:?}");
        for (stem, name) in [("183254", "MoneyInTheBank"), ("18255", "~Broterwerb~")] {
            let img = capture(stem);
            let (pen, top) = find(&img, TITLE, (0, 60), (0, 160), &is_black).expect(stem);
            assert_eq!(read_name(&img, pen + 95, top, img.w as i32, &is_black).as_deref(), Some(name), "{stem}");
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
            let name = hit.and_then(|(pen, top)| read_name(&img, pen + 95, top, img.w as i32, ink));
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

    /// The decodes of a text of the glyphs `text` (each a glyph's own character) drawn alone.
    fn decode_alone(text: &str) -> Option<Vec<String>> {
        let (lo, cols, _) = composite(text).unwrap();
        let origin = lo - LEFT;
        let mut all = vec![0u16; LEFT as usize];
        all.extend_from_slice(&cols);
        all.extend(std::iter::repeat(0).take(END_GAP as usize));
        decodes(table(), &all, &[], origin, 0, origin + all.len() as i32)
    }

    /// The ink of a text drawn at pen 0: its first ink column and the columns from there to its
    /// last ink column (the advance after the ink draws nothing).
    fn ink_of(text: &str) -> (i32, Vec<u16>) {
        let (lo, cols, _) = composite(text).unwrap();
        let first = cols.iter().position(|&c| c != 0).unwrap_or(0);
        let last = cols.iter().rposition(|&c| c != 0).map_or(first, |i| i + 1);
        (lo + first as i32, cols[first..last].to_vec())
    }

    /// Every text of two glyphs of Tahoma's part of the table (2456 glyphs, 6 million texts), of
    /// two ASCII or Latin-1 glyphs with and without a space between them, and two million texts of
    /// two glyphs of the whole table picked at random (Hangul and the symbols of the second font
    /// among them): how many decode in more than one way, and how many of those read as the text
    /// drawn, as nothing, or as another text drawing exactly alike, the least rare of them
    /// (`choose`): from a character that alone draws like a sequence of others (the digraph "ǆ"
    /// like "dž", the ligature "ﬁ" like "fi", the roman numeral "ⅰ" like "i", "…" like "...", "ď"
    /// like "d" and the turned comma "ʻ"), from a text no single script reads ([`resolve`]: a
    /// Latin and a Cyrillic letter), or from a glyph whose ink before its pen covers the accent of
    /// the glyph before ("íĩ" draws like "iĩ", "\"ȉ" like "\"î"). Whatever is read draws exactly
    /// like the text drawn; ASCII and Latin-1 read as drawn but for "fì" and "¯ì" ("fi", "¯i").
    /// On 2026-10-15: Tahoma x Tahoma 139849 of 6027025 decode in more than one way, 39465 of
    /// those read as drawn, 65024 as nothing, 35360 as another text drawing alike; Latin-1 x
    /// Latin-1 418 of 35344, 413 as drawn, 3 as nothing; with a space 383 of 35344, all as drawn.
    #[test]
    #[ignore = "läuft über Millionen Texte: cargo test --release --lib uifont::tests::texts_of_two -- --ignored --nocapture"]
    fn texts_of_two_glyphs_read_back_or_not_at_all() {
        let t = table();
        let first_fallback = TABLE.lines().skip_while(|l| !l.starts_with("# Characters Tahoma lacks")).find(|l| !l.starts_with('#')).and_then(|l| u32::from_str_radix(l.split_whitespace().next()?, 16).ok()).and_then(char::from_u32).unwrap();
        let split = t.glyphs.iter().position(|g| g.ch == first_fallback).unwrap();
        let ink: Vec<usize> = (0..t.glyphs.len()).filter(|&i| t.glyphs[i].w() > 0).collect();
        let tahoma: Vec<usize> = ink.iter().copied().filter(|&i| i < split).collect();
        let latin1: Vec<usize> = tahoma.iter().copied().filter(|&i| (t.glyphs[i].ch as u32) < 0x100).collect();
        let gl = |i: usize| t.glyphs[i].ch;
        // The characters that alone decode in more than one way: they draw like a sequence of
        // other glyphs.
        let compound: Vec<char> = ink.iter().map(|&i| gl(i)).filter(|c| decode_alone(&c.to_string()).map_or(true, |d| d.len() > 1)).collect();
        eprintln!("{} Zeichen zeichnen allein wie eine Folge anderer: {}", compound.len(), compound.iter().collect::<String>());
        // (texts, decoding in more than one way, of those read as drawn, as nothing, as another
        // text drawing alike, as another text in ASCII), and the readings that draw otherwise.
        let mut runs: Vec<(&str, [usize; 5], Vec<String>, Vec<String>)> = Vec::new();
        let mut count = |name: &'static str, texts: &mut dyn Iterator<Item = String>| {
            let (mut n, mut other, mut broken) = ([0usize; 5], Vec::new(), Vec::new());
            for text in texts {
                n[0] += 1;
                let decoded = decode_alone(&text).unwrap_or_default();
                if decoded.len() == 1 {
                    continue;
                }
                n[1] += 1;
                let want = resolve(table(), &text).and_then(|w| w.1);
                match choose(decoded.iter().map(|d| resolve(table(), d)).collect()) {
                    Some(g) if Some(&g) == want.as_ref() => n[2] += 1,
                    None => n[3] += 1,
                    Some(g) => {
                        if ink_of(&g) != ink_of(&text) {
                            broken.push(format!("{text:?} -> {g:?}"));
                        }
                        n[4] += 1;
                        if other.len() < 12 {
                            other.push(format!("{text:?} -> {g:?}"));
                        }
                    }
                }
            }
            runs.push((name, n, other, broken));
        };
        count("Tahoma x Tahoma", &mut tahoma.iter().flat_map(|&a| tahoma.iter().map(move |&b| format!("{}{}", gl(a), gl(b)))));
        count("Latin-1 x Latin-1", &mut latin1.iter().flat_map(|&a| latin1.iter().map(move |&b| format!("{}{}", gl(a), gl(b)))));
        count("Latin-1, Leerzeichen, Latin-1", &mut latin1.iter().flat_map(|&a| latin1.iter().map(move |&b| format!("{} {}", gl(a), gl(b)))));
        // A small linear congruential generator: the same picks every run.
        let mut seed: u64 = 0x5eed_1234;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        let picks: Vec<String> = (0..2_000_000).map(|_| format!("{}{}", gl(ink[next() % ink.len()]), gl(ink[next() % ink.len()]))).collect();
        count("zufaellige Paare der ganzen Tabelle", &mut picks.into_iter());
        for (name, n, other, broken) in &runs {
            eprintln!("{name}: {} Texte, {} mehrdeutig zerlegbar: {} wie gezeichnet gelesen, {} nichts, {} als andere, pixelgleiche Folge", n[0], n[1], n[2], n[3], n[4]);
            for o in other {
                eprintln!("   anders: {o}");
            }
            for b in broken {
                eprintln!("   ANDERS GEZEICHNET: {b}");
            }
        }
        assert!(runs.iter().all(|r| r.3.is_empty()), "a reading that draws otherwise");
        // ASCII and Latin-1: as drawn, but for the two whose accent another glyph covers (the f's
        // bar, the macron): the plainer text.
        assert_eq!(runs[1].2, [r#""fì" -> "fi""#, r#""¯ì" -> "¯i""#]);
        assert_eq!(runs[2].1[2..], [383, 0, 0]);
    }
}
