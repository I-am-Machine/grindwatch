//! Exact character name and base level from a client's header line ("Lv.53 I-Loot-Everything").
//!
//! The header is white bitmap text (2 px stems, 1 px black outline) at a fixed size: Tahoma Bold
//! at -13. `read_header_exact` reads it glyph by glyph from the pixels alone, with every letter a
//! name may have ("Lv.50 Hödr"). Where that gives nothing, `read_header` takes OCR for character
//! identities: the pixels decide which glyphs exist and where the name ends, and they settle what
//! OCR gets wrong: underscores, letter case (glyph height), the look-alikes `I l 1 | i ! .` (glyph
//! shape) and partial reads (glyphs no OCR character explains). That way gives ASCII names only.
//!
//! The Spanish and French clients start the line otherwise ("Nv. 53 Name", "Niv.53 Name",
//! `LEVEL_PREFIXES`): the pixels read those too, OCR only "Lv.".

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::imageops::Rgba;
use crate::TextLine;

/// Minimum channel value of glyph pixels.
const WHITE: u8 = 200;
/// Maximum channel value of outline pixels.
const OUTLINE: u8 = 60;
/// Rows from cap top to baseline (capitals are 9 px tall).
const CAP_H: u32 = 8;
/// Blank columns that make a space (glyphs are 1 column apart, words 5).
const SPACE_GAP: u32 = 4;
/// Blank columns that end the header text.
const END_GAP: u32 = 10;
/// Most OCR characters one pixel blob may hold (touching glyphs such as "FK" or "fi").
const MAX_MERGE: usize = 3;
/// Most pixel rows that may bridge the cut between two touching glyphs.
const MAX_BRIDGES: usize = 1;
/// Pixels a glyph may be narrower or wider than its character's usual range.
const WIDTH_SLACK: u32 = 1;

// Alignment costs.
const SKIP_CHAR: f32 = 2.0;
/// Dropping a doubled character (OCR stutter) is preferred.
const SKIP_REPEAT: f32 = 1.8;
const UNKNOWN_GLYPH: f32 = 3.0;
/// A pixel-certain glyph OCR left out: underscores routinely, anything else rarely.
const UNREAD_UNDERSCORE: f32 = 0.2;
const UNREAD_CERTAIN: f32 = 1.5;
const ALTERNATIVE: f32 = 0.1;
/// A character whose shape the font model cannot check.
const UNVERIFIED: f32 = 0.5;
const WIDTH: f32 = 0.5;
/// Above `SKIP_CHAR`: a stray OCR character is never carved out of a whole glyph.
const MERGE: f32 = 2.5;
/// Alignments closer than this are a tie.
const TIE: f32 = 0.05;

/// Narrow glyphs OCR confuses with each other; the pixels decide which one it is.
const STEMS: &str = "Il1|i!.";
/// OCR readings that split one glyph into two characters.
const SPLIT_READS: &[(&str, char)] = &[("rn", 'm'), ("vv", 'w')];

/// Reads `(base level, character name)` from the header crop (0,0,640,48) of a client frame.
///
/// `ocr_lines` are OCR results for that crop in native header pixels. Lines off the name row
/// are ignored. Returns `None` when the header or the name is missing, the level does not
/// match the digits in the pixels, OCR leaves glyphs of the name unexplained (partial read), or
/// glyphs may be missing from the layout (white pixels run through the text rows, OCR has
/// letters no glyph is left for).
pub fn read_header(header: &Rgba, ocr_lines: &[TextLine]) -> Option<(u32, String)> {
    read_header_checked(header, ocr_lines, true)
}

/// `read_header`; `strict` false skips the checks against glyphs the layout lost (pixels
/// running through the text rows, OCR letters without a glyph), as earlier versions did.
fn read_header_checked(header: &Rgba, ocr_lines: &[TextLine], strict: bool) -> Option<(u32, String)> {
    let layout = layout(header, strict)?;
    let text = row_text(ocr_lines, &layout.metrics, layout.x0, layout.name.last()?.x1);
    let (level, rest) = split_level(&text, layout.digits)?;
    // Some OCR engines keep text right of the name (a skill bubble) on the same line: retry
    // without trailing words before giving up.
    let words: Vec<&str> = rest.split_whitespace().collect();
    let reads = (1..=words.len()).rev().find_map(|k| {
        let chars: Vec<char> = words[..k].concat().chars().collect();
        align(&chars, &layout.name, &layout.metrics, if strict { MAX_DROPPED_LETTERS } else { usize::MAX })
    })?;
    let mut name = String::new();
    for (read, &space) in reads.iter().zip(&layout.space_before) {
        if space {
            name.push(' ');
        }
        name.push_str(read);
    }
    Some((level, name))
}

/// Reads `(base level, character name)` from the header crop's pixels alone: the line "Lv.52 Hödr"
/// in the client's bold font (`uifont::read_bold`, Tahoma Bold at -13), its white glyphs inside
/// their black outline (`text_only`), from the pen of each outlined capital "L" in the picture.
/// No OCR: every glyph is matched column for column, so a name reads with whatever characters a
/// name may have ("Hödr", "Ödin", "Señor", "Şükrü") or not at all (a tooltip or white ground
/// touching the line, a letter the table lacks, two letters drawn alike). `read_header` with OCR
/// is for what this one cannot read.
pub fn read_header_exact(header: &Rgba) -> Option<(u32, String)> {
    let px = text_pixels(header);
    let ink = black_on_white(header, &px);
    let read = |diagonal: bool, tried: &[(u32, u32)]| {
        let comps: Vec<Glyph> = components_by(&px, diagonal).into_iter().filter_map(Glyph::new).collect();
        let mut anchors: Vec<&Glyph> = comps.iter().filter(|g| line_capital(g).is_some() && !tried.contains(&(g.x0, g.top))).collect();
        anchors.sort_by_key(|g| (g.top, g.x0));
        let at: Vec<(u32, u32)> = anchors.iter().map(|g| (g.x0, g.top)).collect();
        (anchors.into_iter().find_map(|g| read_line_at(header, &ink, g)), at)
    };
    // The outline runs round each glyph's sides, not its corners: light ground behind the line
    // (the pale paving of Prontera behind Swalley's "Lv.60 Swallnetic", 18. and 19.10.2026)
    // touches a glyph corner to corner and joins it, and the "L" is no "L" any more. Then once
    // more with the glyphs joined only side to side, as the outline keeps them.
    match read(true, &[]) {
        (Some(line), _) => Some(line),
        (None, tried) => read(false, &tried).0,
    }
}

/// Columns the place of a name takes in the bold font of the line after its level: 23 glyphs (the
/// longest name the game allows) of 12 columns, more than any glyph of the font advances.
const NAME_PLACE: i32 = MAX_NAME as i32 * 12;

/// The level of the line over the HP bar when the game draws no name after it: "Lv.52" and
/// nothing. A character whose name is made of characters the game draws as nothing (the Hangul
/// filler "ㅤ" and the like): a Blacksmith on a player's screenshot of 2026-11-15 showed party name
/// and guild brackets under him, of the name itself not one pixel. Grindwatch then never named
/// him. From the pixels alone: the whole line reads as the level and nothing else, and the place
/// of a name after it (`NAME_PLACE`, inside the picture) has no pure white (255, 255, 255) pixel
/// in the line's rows, the white of every glyph of the line. A name on pale ground (Prontera's
/// paving, see `tinted_white`) or with the cursor over it keeps its pure white and is no blank
/// one; another window over the place of the name is, so the engine names such a client only
/// while it has no name of its own (`stand_in`). `None` for any other line.
pub fn blank_header(header: &Rgba) -> Option<u32> {
    let px = text_pixels(header);
    let ink = black_on_white(header, &px);
    [true, false].into_iter().find_map(|diagonal| {
        let comps: Vec<Glyph> = components_by(&px, diagonal).into_iter().filter_map(Glyph::new).collect();
        comps.iter().filter(|g| line_capital(g).is_some()).find_map(|g| level_alone_at(header, &ink, g))
    })
}

/// The level of the line whose first capital is `g` when it reads as "Lv.52" alone over the whole
/// width of `ink` and the place of a name after it has no pure white in `img` ([`blank_header`]).
fn level_alone_at(img: &Rgba, ink: &Rgba, g: &Glyph) -> Option<u32> {
    let cap = crate::uifont::bold_glyph(line_capital(g)?)?;
    let row = cap.cols.first()?.trailing_zeros() as i32;
    let (pen, top) = (g.x0 as i32 - cap.x0, g.top as i32 - row);
    let text = crate::uifont::read_bold(ink, pen, top, ink.w as i32, &crate::uifont::is_black)?;
    let rest = LEVEL_PREFIXES.iter().find_map(|p| text.strip_prefix(p))?;
    let digits = rest.trim();
    if !(1..=3).contains(&digits.len()) || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let level: u32 = digits.parse().ok().filter(|l| *l > 0)?;
    let end = pen + crate::uifont::width_bold(text.trim_end())?;
    if end + NAME_PLACE > img.w as i32 || top < 0 || top + BOLD_CELL > img.h as i32 {
        return None;
    }
    let pure = |x: i32, y: i32| img.px(x as u32, y as u32)[..3] == [255, 255, 255];
    (end..end + NAME_PLACE).all(|x| (top..top + BOLD_CELL).all(|y| !pure(x, y))).then_some(level)
}

/// The white areas (4-connected) with a pixel in the bold cell at `top` that are not pure white
/// everywhere: the glyphs are drawn in pure white (255, 255, 255), a light picture behind them
/// is not ("Lv.60 Swallnetic" on the pale paving of Prontera, 18.10.2026: the paving seen
/// through the hole of the "0", the "a" and the "S" was 255/252/245 and the like, and with the
/// black outline round it looked like ink of the glyphs).
fn tinted_white(img: &Rgba, top: i32) -> std::collections::HashSet<(i32, i32)> {
    let white = |x: i32, y: i32| x >= 0 && y >= 0 && (x as u32) < img.w && (y as u32) < img.h && img.px(x as u32, y as u32)[..3].iter().all(|&c| c >= WHITE);
    let pure = |x: i32, y: i32| img.px(x as u32, y as u32)[..3] == [255, 255, 255];
    let mut seen = std::collections::HashSet::new();
    let mut tinted = std::collections::HashSet::new();
    for y in top.max(0)..(top + BOLD_CELL).min(img.h as i32) {
        for x in 0..img.w as i32 {
            if !white(x, y) || seen.contains(&(x, y)) {
                continue;
            }
            let (mut area, mut todo) = (vec![(x, y)], vec![(x, y)]);
            seen.insert((x, y));
            while let Some((cx, cy)) = todo.pop() {
                for (nx, ny) in [(cx + 1, cy), (cx - 1, cy), (cx, cy + 1), (cx, cy - 1)] {
                    if white(nx, ny) && seen.insert((nx, ny)) {
                        area.push((nx, ny));
                        todo.push((nx, ny));
                    }
                }
            }
            if !area.iter().all(|&(ax, ay)| pure(ax, ay)) {
                tinted.extend(area);
            }
        }
    }
    tinted
}

/// The white of the picture behind the line that reaches into it: every white area (4-connected)
/// of `img` with a pixel above the bold cell at `top` or below it, with none above the line's
/// last row `base` (the foot of its "L"), or with a side on a colour of the picture. A glyph's white stays inside its outline and its cell,
/// and every glyph has white above the foot of the line; a light picture behind the line runs
/// through it or lies under it (Zantetzu's "Zanstealzu" on 17.10.2026: a white stroke down
/// between the legs of the "n" and on below the line, a speck under the "s").
fn white_behind(img: &Rgba, top: i32, base: i32) -> std::collections::HashSet<(i32, i32)> {
    let white = |x: i32, y: i32| x >= 0 && y >= 0 && (x as u32) < img.w && (y as u32) < img.h && img.px(x as u32, y as u32)[..3].iter().all(|&c| c >= WHITE);
    // A glyph's white has the black outline all round it; a white area with a side on a colour
    // of the picture (neither white nor outline black) lies open to the world behind the line:
    // the white stripes of a stall's awning between the letters of Swalley's "Swallnetic"
    // (18.10.2026), inside the cell and over the foot of the line.
    let open = |x: i32, y: i32| {
        [(0, -1), (0, 1), (-1, 0), (1, 0)].iter().any(|&(dx, dy)| {
            let (nx, ny) = (x + dx, y + dy);
            nx >= 0 && ny >= 0 && (nx as u32) < img.w && (ny as u32) < img.h && !white(nx, ny) && !img.px(nx as u32, ny as u32)[..3].iter().all(|&c| c <= OUTLINE)
        })
    };
    let inside = |y: i32| (top..top + BOLD_CELL).contains(&y);
    let mut seen = std::collections::HashSet::new();
    let mut behind = std::collections::HashSet::new();
    for y in top.max(0)..(top + BOLD_CELL).min(img.h as i32) {
        for x in 0..img.w as i32 {
            if !white(x, y) || seen.contains(&(x, y)) {
                continue;
            }
            let (mut area, mut todo) = (vec![(x, y)], vec![(x, y)]);
            seen.insert((x, y));
            while let Some((cx, cy)) = todo.pop() {
                for (nx, ny) in [(cx + 1, cy), (cx - 1, cy), (cx, cy + 1), (cx, cy - 1)] {
                    if white(nx, ny) && seen.insert((nx, ny)) {
                        area.push((nx, ny));
                        todo.push((nx, ny));
                    }
                }
            }
            if area.iter().any(|&(_, ay)| !inside(ay)) || area.iter().all(|&(_, ay)| ay > base) || area.iter().any(|&(ax, ay)| open(ax, ay)) {
                behind.extend(area);
            }
        }
    }
    behind
}

/// How the line over the HP bar starts in each language of the client (`MSI_BASIC_INFO_LV_NAME`
/// of its message table, "Lv.%d %s"): "Lv." in most, "Nv. " in Spanish, "Nv." in Latin American
/// Spanish, "Niv." in French.
const LEVEL_PREFIXES: [&str; 3] = ["Lv.", "Niv.", "Nv."];

/// The capital a line over the HP bar starts with, if `g` is one: the "L" of "Lv." or the "N" of
/// "Nv." and "Niv.".
fn line_capital(g: &Glyph) -> Option<char> {
    if is_capital_l(g) {
        Some('L')
    } else if is_capital_n(g) {
        Some('N')
    } else {
        None
    }
}

/// `(level, name)` of the line whose first capital is `g`, read glyph by glyph from the black on
/// white `ink` (`text_only`). Other white text of the game a gap after the name (another
/// player's name in the world behind the HUD: "Portakal" after Zantetzu's "Lv.65 Zanstealzu" on
/// 17.10.2026, 20 minutes without a name) is not the line's: when the whole width does not read,
/// the line up to the first gap no name has ([`line_end`]). A line that still does not read is
/// read once more with the white of the picture behind it (`white_behind` in `img`) taken as
/// either ink or ground: whatever two names could be read from it gives none. Where even that
/// reads nothing (the pale paving of Prontera behind Swalley's "Lv.60 Swallnetic", 18. and
/// 19.10.2026, all round the line and in the holes of its glyphs), the line is read a last time
/// with that white taken away as the ground it is, and with it every white area not pure white
/// (`tinted_white`): every glyph then read exactly as before.
fn read_line_at(img: &Rgba, ink: &Rgba, g: &Glyph) -> Option<(u32, String)> {
    let cap = crate::uifont::bold_glyph(line_capital(g)?)?;
    let row = cap.cols.first()?.trailing_zeros() as i32;
    let (pen, top) = (g.x0 as i32 - cap.x0, g.top as i32 - row);
    let is_black = &crate::uifont::is_black;
    let read = |x_end: i32| crate::uifont::read_bold(ink, pen, top, x_end, is_black);
    let end = line_end(ink, pen, top);
    let base = top + cap.cols.iter().filter(|c| **c != 0).map(|c| c.ilog2() as i32).max()?;
    let doubting = || {
        let behind = white_behind(img, top, base);
        let unsure = |x: i32, y: i32| behind.contains(&(x, y));
        let read = |x_end: i32| crate::uifont::read_bold_unsure(ink, pen, top, x_end, is_black, &unsure);
        read(ink.w as i32).or_else(|| end.and_then(read)).or_else(|| {
            let mut ground = ink.clone();
            for &(x, y) in behind.iter().chain(&tinted_white(img, top)) {
                if x >= 0 && y >= 0 && (x as u32) < ground.w && (y as u32) < ground.h {
                    let i = ((y as u32 * ground.w + x as u32) * 4) as usize;
                    ground.data[i..i + 3].fill(255);
                }
            }
            let end = line_end(&ground, pen, top);
            let read = |x_end: i32| crate::uifont::read_bold(&ground, pen, top, x_end, is_black);
            read(ground.w as i32).or_else(|| end.and_then(read))
        })
    };
    let text = read(ink.w as i32).or_else(|| end.and_then(read)).or_else(doubting)?;
    let rest = LEVEL_PREFIXES.iter().find_map(|p| text.strip_prefix(p))?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let level: u32 = rest[..digits].parse().ok().filter(|l| *l > 0 && (1..=3).contains(&digits))?;
    let name = rest[digits..].strip_prefix(' ')?;
    plausible_exact(name).then(|| (level, name.to_string()))
}

/// Rows of the bold font's cell (Tahoma Bold at -13).
const BOLD_CELL: i32 = 16;

/// Where the header line read from `pen` at cell top `top` ends: the first run of columns without
/// ink wider than two spaces of the bold font, after ink began (a name holds single spaces at
/// most). `None` when the line has no such gap before the picture's edge.
fn line_end(ink: &Rgba, pen: i32, top: i32) -> Option<i32> {
    let gap = 2 * crate::uifont::width_bold(" ")? + 1;
    let inked = |x: i32| (top.max(0)..(top + BOLD_CELL).min(ink.h as i32)).any(|y| ink.px(x as u32, y as u32)[0] == 0);
    let (mut seen, mut empty) = (false, 0);
    for x in pen.max(0)..ink.w as i32 {
        if inked(x) {
            seen = true;
            empty = 0;
        } else if seen {
            empty += 1;
            if empty >= gap {
                return Some(x + 1 - empty);
            }
        }
    }
    None
}

/// Longest character name the game allows.
const MAX_NAME: usize = 23;
/// Symbols an OCR read of a name may hold besides ASCII letters and digits (and single spaces
/// between words). Every other symbol and every accented letter in an OCR read is OCR making
/// something out of glyph edges and outlines ("I-Loot-Every&hiQÖ", "Goldpiggiës", "•sel_Hexe",
/// "0'andito"); a name that really has one ("Hödr") is read from the pixels (`plausible_exact`).
const NAME_SYMBOLS: &str = "-_!.";

/// Whether an OCR read can be a character name at all: 2 to 23 characters, at least one letter,
/// only ASCII letters, digits, `- _ ! .` and single spaces between words.
pub fn plausible(name: &str) -> bool {
    let len = name.chars().count();
    (2..=MAX_NAME).contains(&len)
        && name == name.trim()
        && !name.contains("  ")
        && name.chars().any(|c| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || NAME_SYMBOLS.contains(c))
}

/// Whether a read from the pixels alone (`read_header_exact`, `uifont::read_name_line`) can be a
/// character name: 2 to 23 characters a name may have (`uifont::name_char`: ASCII, Latin-1, the
/// code page 1252, the letters of Latin Extended-A), at least one letter, no space at either end
/// or two in a row. Unlike an OCR read, every letter and sign of those counts: the pixels showed
/// it ("Hödr", "~Ölf~").
pub fn plausible_exact(name: &str) -> bool {
    let len = name.chars().count();
    (2..=MAX_NAME).contains(&len)
        && name == name.trim()
        && !name.contains("  ")
        && name.chars().any(char::is_alphabetic)
        && name.chars().all(crate::uifont::name_char)
}

/// Whether `read`, OCR's read of a name row whose beginning another window of the game covers,
/// still shows `kept`, the name the client carried before: with up to two characters dropped in
/// front of the read (a letter cut in half reads as anything, ")fioso" for "afioso"), the rest
/// is the end of `kept`, four characters at least and half of the name at least, and at most
/// three letters of `kept` are missing in front. Not a way to a name: it only keeps the one the
/// same window had (`Engine::read_basic`), so "Sage" on a client that showed "OnlySage" is not
/// taken for it (four letters missing), nor "Sell-To-Vendor" for "I-Sell-to-Vendor".
pub fn covered_start(read: &str, kept: &str) -> bool {
    let kept_len = kept.chars().count();
    (0..=2).any(|drop| {
        let rest: String = read.chars().skip(drop).collect();
        let n = rest.chars().count();
        n >= 4 && n * 2 >= kept_len && n < kept_len && kept_len - n <= 3 && kept.ends_with(&rest)
    })
}

/// Which of the characters `fits` whose names fit what is in sight of a partly covered name
/// (`basicinfo::covered_names`) the client shows. A client with a settled name keeps it and takes
/// no other (`open` false: only `own`). One that waits for its name (back from a loading screen or
/// the login, after a restart) takes the only one that fits, of several the only one whose run
/// (`run_level`) stands at the `level` shown. Never one whose level was higher already: levels
/// never fall.
pub fn settle_covered(fits: &[String], own: Option<&str>, open: bool, level: u32, run_level: impl Fn(&str) -> Option<u32>) -> Option<String> {
    if !open {
        return own.filter(|o| fits.iter().any(|f| f == o)).map(str::to_string);
    }
    let fits: Vec<&String> = fits.iter().filter(|n| run_level(n).is_none_or(|l| l <= level)).collect();
    if let [one] = fits[..] {
        return Some(one.clone());
    }
    let mut same = fits.into_iter().filter(|n| run_level(n) == Some(level));
    let one = same.next()?;
    same.next().is_none().then(|| one.clone())
}

/// The name a character goes by whose name the game draws as nothing (`blank_header`,
/// `basicinfo::blank_name`): its class in brackets, "(Blacksmith)", where the character window
/// shows it, else "(ohne Namen)" in the tracker's language. Never a name of its own: a real name
/// read on the client replaces it, and it never replaces one.
pub fn stand_in(class: Option<&str>) -> String {
    match class {
        Some(c) => format!("({c})"),
        None => crate::tr!("(ohne Namen)").to_string(),
    }
}

/// Whether `name` is one of `stand_in`'s.
pub fn is_stand_in(name: &str) -> bool {
    name.starts_with('(') && name.ends_with(')')
}

/// Edit distance an OCR read may be from a confirmed name's identity key (by the key's length)
/// and still be that name: short names allow fewer slips, or one misread letter would turn one
/// character into another.
fn slips_allowed(key_len: usize) -> usize {
    match key_len {
        0..=3 => 0,
        4..=6 => 1,
        7..=9 => 2,
        _ => 3,
    }
}

/// How far `read` is from the confirmed name `name` when it is an OCR variant of it: the same
/// identity key (`ident`), a few slips apart (`slips_allowed`), or its leading or trailing words
/// (OCR split the name). `None` when it is no variant. Names that differ only in digits are
/// different characters (alts such as "Knight2" and "Knight3", or "Knight").
pub fn variant_distance(read: &str, name: &str) -> Option<usize> {
    let (kr, kn) = (ident(read), ident(name));
    if kr.is_empty() || kn.is_empty() {
        return None;
    }
    if kr == kn {
        return Some(0);
    }
    let letters = |k: &str| k.chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
    if letters(&kr) == letters(&kn) {
        return None;
    }
    let d = strsim::levenshtein(&kr, &kn);
    (d <= slips_allowed(kn.chars().count()) || words_of(&kr, name)).then_some(d)
}

/// What a read is, measured against the confirmed names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Snap<'a> {
    /// That confirmed name, or the one confirmed name it is closest to as an OCR variant.
    Name(&'a str),
    /// A variant of two confirmed names alike: no telling which one it is.
    Ambiguous,
    /// No confirmed name.
    Other,
}

/// The confirmed name `read` stands for (see `variant_distance`).
pub fn snap<'a>(read: &str, names: &'a [String]) -> Snap<'a> {
    if let Some(n) = names.iter().find(|n| n.as_str() == read) {
        return Snap::Name(n);
    }
    let mut best: Option<(usize, &'a str)> = None;
    let mut tie = false;
    for n in names {
        let Some(d) = variant_distance(read, n) else { continue };
        match best {
            Some((b, _)) if d > b => {}
            Some((b, _)) if d == b => tie = true,
            _ => {
                best = Some((d, n));
                tie = false;
            }
        }
    }
    match best {
        Some(_) if tie => Snap::Ambiguous,
        Some((_, n)) => Snap::Name(n),
        None => Snap::Other,
    }
}

/// Canonical identity key of a name: case-folded, OCR look-alikes merged (`I l 1 | i !`,
/// `0 O`, `rn m`), separators and punctuation dropped, a trailing `!`/`.` ignored.
pub fn ident(name: &str) -> String {
    let core = name.trim().trim_end_matches(['!', '.']);
    let mut key = String::with_capacity(core.len());
    for c in core.chars() {
        match c {
            'I' | 'i' | 'l' | '1' | '|' | '!' => key.push('l'),
            'O' | 'o' | '0' => key.push('o'),
            c if c.is_alphanumeric() => key.extend(c.to_lowercase()),
            _ => {}
        }
    }
    key.replace("rn", "m")
}

/// Whether two names differ only in the signs between their letters: the same letters and
/// digits, case and all, in the same order, and other dots, dashes, spaces or `!` (".Vaer" and
/// "Vaer": OCR drops the dot in front, a sign it takes for a speck). Names with another letter
/// ("Hödr" and "Hodr", "ThisIsAFK!" and "This1sAFK!") or no difference at all are not.
pub fn differs_in_signs_only(a: &str, b: &str) -> bool {
    let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    a != b && letters(a) == letters(b)
}

/// Whether two reads name the same character: equal identity keys, one read being the leading
/// or trailing words of the other (OCR split the name at `_` or a space), or, for long names,
/// an OCR slip apart. Names that differ in a digit (alts like "Knight2"/"Knight3") never match.
pub fn same_char(a: &str, b: &str) -> bool {
    let (ka, kb) = (ident(a), ident(b));
    if ka.is_empty() || kb.is_empty() {
        return false;
    }
    let digits = |k: &str| k.chars().filter(char::is_ascii_digit).collect::<String>();
    let slips = match ka.chars().count().min(kb.chars().count()) {
        0..=7 => 0,
        8..=13 => 1,
        _ => 2,
    };
    ka == kb
        || words_of(&ka, b)
        || words_of(&kb, a)
        || (digits(&ka) == digits(&kb) && strsim::levenshtein(&ka, &kb) <= slips)
}

/// Whether two names things are kept under (names of the name book, or a list the player typed)
/// are the same character: the same letters, case aside. Unlike `same_char`, no OCR look-alikes:
/// two names of the book are two characters even when OCR cannot tell them apart (Helly's Rogue
/// "heIIyy" and his Assassin "helIyy", 17.10.2026, see `NameBook::classify_as`).
pub fn same_name(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// Whether `key` (at least 4 characters) is the identity of the leading or trailing words of
/// `name`.
fn words_of(key: &str, name: &str) -> bool {
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    key.chars().count() >= 4
        && (1..words.len()).any(|k| ident(&words[..k].concat()) == key || ident(&words[k..].concat()) == key)
}

/// Reference rows of the font.
#[derive(Clone, Copy, Debug)]
enum Row {
    Asc,
    Cap,
    X,
    Mid,
    Dot,
    Base,
    Under,
    Desc,
}

/// Font rows of one header, calibrated from its leading "Lv".
#[derive(Clone, Copy, Debug)]
struct Metrics {
    cap: u32,
    x: u32,
    base: u32,
}

impl Metrics {
    fn row(&self, r: Row) -> u32 {
        match r {
            Row::Asc => self.cap - 1,
            Row::Cap => self.cap,
            Row::X => self.x,
            Row::Mid => (self.cap + self.base) / 2,
            Row::Dot => self.base - 1,
            Row::Base => self.base,
            Row::Under => self.base + 2,
            Row::Desc => self.base + 3,
        }
    }
}

/// White pixels of one glyph, or of several glyphs that touch.
#[derive(Clone, Debug)]
struct Glyph {
    x0: u32,
    x1: u32,
    top: u32,
    bottom: u32,
    px: Vec<(u32, u32)>,
}

impl Glyph {
    fn new(px: Vec<(u32, u32)>) -> Option<Glyph> {
        Some(Glyph {
            x0: px.iter().map(|p| p.0).min()?,
            x1: px.iter().map(|p| p.0).max()?,
            top: px.iter().map(|p| p.1).min()?,
            bottom: px.iter().map(|p| p.1).max()?,
            px,
        })
    }

    fn width(&self) -> u32 {
        self.x1 - self.x0 + 1
    }

    fn spans(&self, m: &Metrics, top: Row, bottom: Row) -> bool {
        self.top == m.row(top) && self.bottom == m.row(bottom)
    }

    /// The pixels in columns `a..=b`.
    fn slice(&self, a: u32, b: u32) -> Option<Glyph> {
        Glyph::new(self.px.iter().copied().filter(|p| (a..=b).contains(&p.0)).collect())
    }

    /// Sorted columns set in row `y`.
    fn row(&self, y: u32) -> Vec<u32> {
        let mut xs: Vec<u32> = self.px.iter().filter(|p| p.1 == y).map(|p| p.0).collect();
        xs.sort_unstable();
        xs
    }

    fn shared_columns(&self, other: &Glyph) -> u32 {
        (self.x1.min(other.x1) + 1).saturating_sub(self.x0.max(other.x0))
    }

    fn absorb(&mut self, other: Glyph) {
        self.x0 = self.x0.min(other.x0);
        self.x1 = self.x1.max(other.x1);
        self.top = self.top.min(other.top);
        self.bottom = self.bottom.max(other.bottom);
        self.px.extend(other.px);
    }

    /// Rows in which columns `s - 1` and `s` are both set.
    fn bridges(&self, s: u32) -> usize {
        self.px.iter().filter(|&&(x, y)| x == s && self.px.contains(&(s - 1, y))).count()
    }
}

/// 8-connected components of a pixel set.
fn components(px: &[(u32, u32)]) -> Vec<Vec<(u32, u32)>> {
    components_by(px, true)
}

/// Connected components of a pixel set: 8-connected, or with `diagonal` false only through the
/// four sides of a pixel.
fn components_by(px: &[(u32, u32)], diagonal: bool) -> Vec<Vec<(u32, u32)>> {
    let mut left: HashSet<(u32, u32)> = px.iter().copied().collect();
    let mut out = Vec::new();
    for &p in px {
        if !left.remove(&p) {
            continue;
        }
        let mut comp = vec![p];
        let mut i = 0;
        while let Some(&(x, y)) = comp.get(i) {
            i += 1;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if !diagonal && dx != 0 && dy != 0 {
                        continue;
                    }
                    if let (Some(nx), Some(ny)) = (x.checked_add_signed(dx), y.checked_add_signed(dy)) {
                        if left.remove(&(nx, ny)) {
                            comp.push((nx, ny));
                        }
                    }
                }
            }
        }
        out.push(comp);
    }
    out
}

/// White pixels whose 4-neighbours are all white or dark, i.e. strokes of outlined text.
fn text_pixels(img: &Rgba) -> Vec<(u32, u32)> {
    let white = |x, y| img.px(x, y)[..3].iter().all(|&c| c >= WHITE);
    let dark = |x, y| img.px(x, y)[..3].iter().all(|&c| c <= OUTLINE);
    let mut out = Vec::new();
    for y in 0..img.h {
        for x in 0..img.w {
            let outlined = || {
                [(0, -1), (0, 1), (-1, 0), (1, 0)].iter().all(|&(dx, dy)| {
                    match (x.checked_add_signed(dx), y.checked_add_signed(dy)) {
                        (Some(nx), Some(ny)) if nx < img.w && ny < img.h => white(nx, ny) || dark(nx, ny),
                        _ => true,
                    }
                })
            };
            if white(x, y) && outlined() {
                out.push((x, y));
            }
        }
    }
    out
}

/// Glyphs of the header line as laid out in the pixels.
struct Layout {
    metrics: Metrics,
    /// Left edge of the "L".
    x0: u32,
    /// Number of level digits.
    digits: usize,
    name: Vec<Glyph>,
    /// Whether a space precedes each name glyph.
    space_before: Vec<bool>,
}

/// Finds "Lv.<digits> <name>" in the pixels.
fn layout(img: &Rgba, strict: bool) -> Option<Layout> {
    let comps: Vec<Glyph> = components(&text_pixels(img)).into_iter().filter_map(Glyph::new).collect();
    let mut anchors: Vec<&Glyph> = comps.iter().filter(|g| is_capital_l(g)).collect();
    anchors.sort_by_key(|g| (g.top, g.x0));
    anchors.into_iter().find_map(|l| layout_at(l, &comps, strict))
}

/// Only the outlined white glyphs of `img`, black on white: what OCR reads best, whatever was
/// behind the text (a bright town, a shop sign).
pub fn text_only(img: &Rgba) -> Rgba {
    black_on_white(img, &text_pixels(img))
}

/// The pixels `px` of `img` black on white.
fn black_on_white(img: &Rgba, px: &[(u32, u32)]) -> Rgba {
    let mut out = Rgba::new(img.w, img.h);
    out.data.fill(255);
    for &(x, y) in px {
        let i = ((y * img.w + x) * 4) as usize;
        out.data[i..i + 3].copy_from_slice(&[0, 0, 0]);
    }
    out
}

/// Where "Lv.<level>" lines start in `img`: the left edge and top row of each "L", top to
/// bottom. Any part of a client picture can be searched: a quick look for the 2 px stem of an
/// outlined "L" first, then the whole line is checked glyph by glyph around each one found. A
/// line of the Spanish or French client ("Nv. 53", "Niv.53") by its "N", read from the pixels,
/// at the place its "L" would have.
pub fn level_anchors(img: &Rgba) -> Vec<(u32, u32)> {
    let white = |x: u32, y: u32| img.px(x, y)[..3].iter().all(|&c| c >= WHITE);
    let stem = |x: u32, y: u32| white(x, y) && white(x + 1, y) && !white(x - 1, y) && !white(x + 2, y);
    let n = n_shape();
    // The "N"'s left ink column where the "L"'s would be, drawn from the same pen.
    let n_shift = match (crate::uifont::bold_glyph('L'), crate::uifont::bold_glyph('N')) {
        (Some(l), Some(n)) => l.x0 - n.x0,
        _ => 0,
    };
    let mut out = Vec::new();
    if img.w < 12 || img.h < CAP_H + 3 {
        return out;
    }
    let inside = |x: u32, y: u32| x < img.w && y < img.h;
    for y in 1..img.h - CAP_H - 1 {
        for x in 1..img.w - 8 {
            // Both capitals start with the white top of their stem.
            if !white(x, y) || white(x, y - 1) {
                continue;
            }
            let l = (y..y + CAP_H).all(|yy| stem(x, yy)) && (x..x + 5).all(|xx| white(xx, y + CAP_H));
            // The "N": its white pixels, not white between its strokes nor left of its stem (no
            // white ground).
            let n = !l
                && n.is_some_and(|(ink, gaps)| {
                    ink.iter().all(|&(dx, dy)| inside(x + dx, y + dy) && white(x + dx, y + dy))
                        && gaps.iter().all(|&(dx, dy)| !white(x + dx, y + dy))
                        && (y..=y + CAP_H).all(|yy| !white(x - 1, yy))
                });
            if !l && !n {
                continue;
            }
            // The line around it, as the header crop shows it.
            let (cx, cy) = (x as i32 - 8, y as i32 - 8);
            let crop = img.crop(cx, cy, 420, CAP_H + 20);
            let px = text_pixels(&crop);
            let comps: Vec<Glyph> = components(&px).into_iter().filter_map(Glyph::new).collect();
            let at = |g: &&Glyph| (g.x0, g.top) == (8, 8);
            if l && comps.iter().filter(at).any(|g| is_capital_l(g) && layout_at(g, &comps, false).is_some()) {
                out.push((x, y));
            } else if n && comps.iter().filter(at).any(|g| is_capital_n(g) && read_line_at(&crop, &black_on_white(&crop, &px), g).is_some()) {
                out.push(((x as i32 + n_shift).max(0) as u32, y));
            }
        }
    }
    out
}

/// The bold "N": its white pixels and the pixels of its box between its strokes, (column, row)
/// from its first column and its top row.
fn n_shape() -> Option<&'static (Vec<(u32, u32)>, Vec<(u32, u32)>)> {
    static SHAPE: OnceLock<Option<(Vec<(u32, u32)>, Vec<(u32, u32)>)>> = OnceLock::new();
    SHAPE
        .get_or_init(|| {
            let g = crate::uifont::bold_glyph('N')?;
            let top = g.cols.iter().filter(|c| **c != 0).map(|c| c.trailing_zeros()).min()?;
            let bottom = g.cols.iter().map(|c| 16 - c.leading_zeros()).max()?;
            let (mut ink, mut gaps) = (Vec::new(), Vec::new());
            for (i, &c) in g.cols.iter().enumerate() {
                for r in top..bottom {
                    let at = (i as u32, r - top);
                    if c >> r & 1 == 1 {
                        ink.push(at);
                    } else {
                        gaps.push(at);
                    }
                }
            }
            Some((ink, gaps))
        })
        .as_ref()
}

/// The capital N of "Nv." and "Niv.": exactly the bold font's "N".
fn is_capital_n(g: &Glyph) -> bool {
    let Some((n, _)) = n_shape() else { return false };
    if g.top < 1 || g.px.len() != n.len() {
        return false;
    }
    let mut px: Vec<(u32, u32)> = g.px.iter().map(|&(x, y)| (x - g.x0, y - g.top)).collect();
    px.sort_unstable();
    px == *n
}

/// The capital L of "Lv": a 2 px stem with a 1 px foot, 9 rows tall.
fn is_capital_l(g: &Glyph) -> bool {
    g.top >= 1
        && g.bottom == g.top + CAP_H
        && (5..=7).contains(&g.width())
        && (g.top..g.bottom).all(|y| g.row(y) == [g.x0, g.x0 + 1])
        && g.row(g.bottom).len() == g.width() as usize
}

fn layout_at(l: &Glyph, comps: &[Glyph], strict: bool) -> Option<Layout> {
    let band = l.top - 1..=l.bottom + 3;
    let glyphs = group(
        comps.iter().filter(|g| g.x0 > l.x1 && band.contains(&g.top) && band.contains(&g.bottom)).cloned().collect(),
    );
    let gap = |a: &Glyph, b: &Glyph| b.x0.saturating_sub(a.x1 + 1);
    let [v, dot, rest @ ..] = glyphs.as_slice() else { return None };
    let metrics = Metrics { cap: l.top, x: v.top, base: l.bottom };
    let is_v = v.bottom == l.bottom && l.top < v.top && v.top < l.bottom && gap(l, v) < SPACE_GAP;
    if !is_v || Shape::of(dot, &metrics).stem != Some('.') || gap(v, dot) >= SPACE_GAP {
        return None;
    }
    let mut digits = 0;
    let mut prev = dot;
    for g in rest {
        if gap(prev, g) >= SPACE_GAP {
            break;
        }
        if !g.spans(&metrics, Row::Cap, Row::Base) {
            return None;
        }
        digits += 1;
        prev = g;
    }
    if !(1..=3).contains(&digits) {
        return None;
    }
    let (mut name, mut space_before) = (Vec::new(), Vec::new());
    for g in &rest[digits..] {
        if gap(prev, g) >= END_GAP {
            break;
        }
        space_before.push(!name.is_empty() && gap(prev, g) >= SPACE_GAP);
        name.push(g.clone());
        prev = g;
    }
    // White pixels that run through the text rows beside or below the line (an HP bar frame,
    // a bubble, bright ground showing through) may have swallowed glyphs: a "y" or "g" whose
    // descender touches them leaves the band, the gap it leaves reads as a space and the name
    // as "I-Loot-Ever thin". Such a line is no safe read.
    let x_end = prev.x1 + END_GAP;
    let cut = comps.iter().any(|g| {
        !(band.contains(&g.top) && band.contains(&g.bottom)) && g.x1 > l.x1 && g.x0 <= x_end && g.px.iter().any(|p| band.contains(&p.1))
    });
    // The accents of capitals ("Ö", "É", "Å") stand in the three rows above the band, apart from
    // their letter: an "Ö" without them is an "O", and OCR's "Ödin" (or "Odin") would be read as
    // "Odin". Outlined white there over the name is no safe read (`read_header_exact` reads such
    // a name).
    let first = name.first().map_or(prev.x0, |g| g.x0);
    let accents = comps.iter().any(|g| g.bottom < *band.start() && g.bottom + 3 >= *band.start() && g.x1 >= first && g.x0 <= prev.x1);
    if (cut || accents) && strict {
        return None;
    }
    Some(Layout { metrics, x0: l.x0, digits, name, space_before })
}

/// Joins components stacked over each other (dots of i, j, !) into glyphs, ordered by x.
fn group(mut comps: Vec<Glyph>) -> Vec<Glyph> {
    comps.sort_by_key(|g| g.x0);
    let mut out: Vec<Glyph> = Vec::new();
    for g in comps {
        match out.last_mut() {
            Some(prev) if 2 * prev.shared_columns(&g) >= prev.width().min(g.width()) => prev.absorb(g),
            _ => out.push(g),
        }
    }
    out
}

/// OCR text on the header row between `x0` and `x1`, left to right.
fn row_text(lines: &[TextLine], m: &Metrics, x0: u32, x1: u32) -> String {
    let rows = m.row(Row::Asc) as f32 - 3.0..=m.row(Row::Base) as f32 + 3.0;
    let cols = x0 as f32 - 8.0..=x1 as f32 + 8.0;
    let mut row: Vec<&TextLine> = lines
        .iter()
        .filter(|l| rows.contains(&(l.y + l.h / 2.0)) && l.x <= *cols.end() && l.x + l.w >= *cols.start())
        .collect();
    row.sort_by(|a, b| a.x.total_cmp(&b.x));
    row.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ")
}

/// Splits "Lv.53 I-Loot" into the level, taking exactly as many digits as the pixels show,
/// and the remaining text.
fn split_level(text: &str, digits: usize) -> Option<(u32, &str)> {
    let mut cs = text.trim_start().chars();
    let (l, v) = (cs.next()?, cs.next()?);
    if !"LlI1|i".contains(l) {
        return None;
    }
    // The pixels already proved "Lv."; OCR sometimes garbles the v ("L¥.66", "Lv¥.66").
    let mut rest = cs.as_str();
    if !"vVyY".contains(v) {
        if v.is_ascii_digit() {
            return None;
        }
    } else if let Some(c) = rest.chars().next().filter(|c| !c.is_ascii_digit() && !c.is_whitespace() && !".,:;".contains(*c)) {
        rest = &rest[c.len_utf8()..];
    }
    let mut rest = rest.trim_start_matches(|c: char| c.is_whitespace() || ".,:;".contains(c));
    let mut level = 0;
    for _ in 0..digits {
        let c = rest.chars().next()?;
        level = level * 10 + level_digit(c)?;
        rest = &rest[c.len_utf8()..];
    }
    (level > 0).then_some((level, rest))
}

fn level_digit(c: char) -> Option<u32> {
    c.to_digit(10).or(match c {
        'O' | 'o' | 'D' => Some(0),
        'I' | 'l' | '|' | 'i' => Some(1),
        'Z' | 'z' => Some(2),
        'S' | 's' => Some(5),
        'G' | 'b' => Some(6),
        'B' => Some(8),
        'g' | 'q' => Some(9),
        _ => None,
    })
}

/// Text of one glyph in an alignment; `None` for a glyph nothing explains.
type GlyphText = Option<String>;

/// Best alignment found so far up to a DP cell.
#[derive(Clone)]
struct Path {
    cost: f32,
    reads: Vec<GlyphText>,
    /// Another path with a different reading is just as good.
    ambiguous: bool,
    /// OCR letters and digits left out that are no stutter (see `MAX_DROPPED_LETTERS`).
    dropped: usize,
}

/// OCR letters (no doubled ones) the pixels may lack. OCR sees what the layout lost (a glyph
/// swallowed by pixels around it, or one too faint to be text): a read that leaves letters out
/// would name a character that does not exist.
const MAX_DROPPED_LETTERS: usize = 0;

/// Aligns OCR characters to the name glyphs and returns the text of each glyph, or `None` if
/// some glyph stays unexplained (partial read, OCR contradicting the pixels) or two different
/// readings explain the pixels equally well.
fn align(chars: &[char], glyphs: &[Glyph], m: &Metrics, max_dropped: usize) -> Option<Vec<String>> {
    let blobs: Vec<Blob> = glyphs.iter().map(|g| Blob::new(g, m)).collect();
    let (n, k) = (chars.len(), blobs.len());
    let mut best: Vec<Vec<Option<Path>>> = vec![vec![None; k + 1]; n + 1];
    best[0][0] = Some(Path { cost: 0.0, reads: Vec::new(), ambiguous: false, dropped: 0 });
    for i in 0..=n {
        for j in 0..=k {
            let Some(here) = best[i][j].clone() else { continue };
            // (target cell, cost, read of the glyph consumed if any)
            let mut moves: Vec<(usize, usize, f32, Option<GlyphText>)> = Vec::new();
            let mut dropping_letter = false;
            if i < n {
                let same = |o: Option<&char>| o.is_some_and(|o| o.to_lowercase().eq(chars[i].to_lowercase()));
                let repeat = same(i.checked_sub(1).map(|p| &chars[p])) || same(chars.get(i + 1));
                dropping_letter = !repeat && chars[i].is_alphanumeric();
                moves.push((i + 1, j, if repeat { SKIP_REPEAT } else { SKIP_CHAR }, None));
            }
            if j < k {
                let (cost, alone) = match blobs[j].whole().certain {
                    Some('_') => (UNREAD_UNDERSCORE, Some("_".to_string())),
                    Some(c) => (UNREAD_CERTAIN, Some(c.to_string())),
                    None => (UNKNOWN_GLYPH, None),
                };
                moves.push((i, j + 1, cost, Some(alone)));
                for take in 1..=MAX_MERGE.min(n - i) {
                    if let Some(fit) = read_glyph(&blobs[j], &chars[i..i + take], m) {
                        moves.push((i + take, j + 1, fit.cost, Some(Some(fit.text))));
                    }
                }
            }
            for (ti, tj, cost, read) in moves {
                let mut next = Path { cost: here.cost + cost, ..here.clone() };
                next.dropped += usize::from(read.is_none() && dropping_letter);
                next.reads.extend(read);
                match &mut best[ti][tj] {
                    Some(cur) if next.cost > cur.cost + TIE => {}
                    Some(cur) if next.cost >= cur.cost - TIE => {
                        cur.ambiguous |= next.ambiguous || next.reads != cur.reads;
                    }
                    slot => *slot = Some(next),
                }
            }
        }
    }
    let end = best[n][k].take()?;
    if end.ambiguous || end.dropped > max_dropped {
        return None;
    }
    end.reads.into_iter().collect()
}

/// What reading needs to know about a glyph or a piece of one.
#[derive(Clone, Copy, Debug)]
struct Shape {
    top: u32,
    bottom: u32,
    width: u32,
    parts: usize,
    /// Identity among the stem look-alikes, if it is one.
    stem: Option<char>,
    /// Identity the pixels establish without OCR: `_`, `-` and the unmistakable stems `. ! i l I`.
    certain: Option<char>,
}

impl Shape {
    fn of(g: &Glyph, m: &Metrics) -> Shape {
        let parts = components(&g.px).len();
        let stem = stem(g, parts, m);
        let flat = g.top == g.bottom;
        let certain = if flat && g.top == m.row(Row::Under) && g.width() >= 5 {
            Some('_')
        } else if flat && g.top == m.row(Row::Mid) && (4..=6).contains(&g.width()) {
            Some('-')
        } else {
            stem.filter(|c| ".!ilI".contains(*c))
        };
        Shape { top: g.top, bottom: g.bottom, width: g.width(), parts, stem, certain }
    }

    fn spans(&self, m: &Metrics, top: Row, bottom: Row) -> bool {
        self.top == m.row(top) && self.bottom == m.row(bottom)
    }
}

/// A name glyph ready for reading: the shapes of the whole blob and of its pieces between the
/// cuts where touching glyphs can meet (each side at least 2 px wide, one row bridging the cut).
struct Blob {
    x0: u32,
    x1: u32,
    cuts: Vec<u32>,
    pieces: HashMap<(u32, u32), Shape>,
}

impl Blob {
    fn new(g: &Glyph, m: &Metrics) -> Blob {
        let cuts: Vec<u32> = (g.x0 + 2..g.x1).filter(|&s| g.bridges(s) <= MAX_BRIDGES).collect();
        let edges: Vec<u32> = std::iter::once(g.x0).chain(cuts.iter().copied()).chain([g.x1 + 1]).collect();
        let mut pieces = HashMap::from([((g.x0, g.x1), Shape::of(g, m))]);
        for (i, &a) in edges.iter().enumerate() {
            for &b in &edges[i + 1..] {
                if let Some(piece) = g.slice(a, b - 1).filter(|p| p.width() >= 2) {
                    pieces.entry((a, b - 1)).or_insert_with(|| Shape::of(&piece, m));
                }
            }
        }
        Blob { x0: g.x0, x1: g.x1, cuts, pieces }
    }

    fn whole(&self) -> &Shape {
        &self.pieces[&(self.x0, self.x1)]
    }
}

/// Result of reading OCR characters as one glyph.
struct Fit {
    text: String,
    cost: f32,
}

/// Reads `chars` as the blob `b`, splitting touching glyphs as needed.
fn read_glyph(b: &Blob, chars: &[char], m: &Metrics) -> Option<Fit> {
    let joined = SPLIT_READS
        .iter()
        .find(|(s, _)| s.chars().eq(chars.iter().copied()))
        .and_then(|&(_, c)| read_char(b.whole(), c, m))
        .map(|f| Fit { cost: f.cost + ALTERNATIVE, ..f });
    joined.into_iter().chain(read_span(b, b.x0, chars, m)).min_by(|x, y| x.cost.total_cmp(&y.cost))
}

/// Reads `chars` left to right across the columns `start..` of `b`, trying every cut.
fn read_span(b: &Blob, start: u32, chars: &[char], m: &Metrics) -> Option<Fit> {
    let (&first, rest) = chars.split_first()?;
    if rest.is_empty() {
        return read_char(b.pieces.get(&(start, b.x1))?, first, m);
    }
    let (lo, hi) = chars.iter().fold((0, 0), |(lo, hi), &c| (lo + widths(c).0, hi + widths(c).1));
    let w = b.x1 + 1 - start;
    if w + WIDTH_SLACK < lo || w > hi + WIDTH_SLACK {
        return None;
    }
    b.cuts
        .iter()
        .filter(|&&s| s >= start + 2)
        .filter_map(|&s| {
            let head = read_char(b.pieces.get(&(start, s - 1))?, first, m)?;
            let tail = read_span(b, s, rest, m)?;
            Some(Fit { text: head.text + &tail.text, cost: head.cost + tail.cost + MERGE })
        })
        .min_by(|x, y| x.cost.total_cmp(&y.cost))
}

/// Reads OCR character `c` as shape `g`: glyphs the pixels identify alone stay what they are,
/// the pixels pick among the stem look-alikes and between upper and lower case. `None` if the
/// glyph contradicts the character.
fn read_char(g: &Shape, c: char, m: &Metrics) -> Option<Fit> {
    // An accent is OCR reading the outline above a letter ("Goldpiggiës"): the plain letter,
    // checked against the glyph like any other. Symbols outside names ("&", "•", "%") fit any
    // glyph the font model does not know, so they never explain one.
    let (c, folded) = match plain_letter(c) {
        Some(p) => (p, ALTERNATIVE),
        None => (c, 0.0),
    };
    if !(c.is_ascii_alphanumeric() || STEMS.contains(c) || NAME_SYMBOLS.contains(c)) {
        return None;
    }
    let pixel_pick = |s: char| (s, if s == c { 0.0 } else { ALTERNATIVE });
    let (ch, cost) = match g.certain {
        Some(s) => (s == c || STEMS.contains(s) && STEMS.contains(c)).then(|| pixel_pick(s))?,
        None => STEMS
            .contains(c)
            .then_some(g.stem)
            .flatten()
            .map(pixel_pick)
            .or_else(|| candidates(c).find(|&(k, _)| fits(g, k, m)))?,
    };
    let (lo, hi) = widths(ch);
    let off = lo.saturating_sub(g.width) + g.width.saturating_sub(hi);
    let unverified = if STEMS.contains(ch) || rows(ch).is_some() { 0.0 } else { UNVERIFIED };
    (off <= WIDTH_SLACK).then(|| Fit { text: ch.to_string(), cost: folded + cost + unverified + WIDTH * off as f32 })
}

/// The plain ASCII letter of an accented one OCR may make of it, if any.
fn plain_letter(c: char) -> Option<char> {
    const FOLD: [(&str, char); 14] = [
        ("àáâãäå", 'a'),
        ("ÀÁÂÃÄÅ", 'A'),
        ("èéêë", 'e'),
        ("ÈÉÊË", 'E'),
        ("ìíîï", 'i'),
        ("ÌÍÎÏ", 'I'),
        ("òóôõö", 'o'),
        ("ÒÓÔÕÖ", 'O'),
        ("ùúûü", 'u'),
        ("ÙÚÛÜ", 'U'),
        ("ýÿ", 'y'),
        ("ñ", 'n'),
        ("çć", 'c'),
        ("Ç", 'C'),
    ];
    FOLD.iter().find(|(from, _)| from.contains(c)).map(|&(_, to)| to)
}

/// OCR's character, then the look-alike glyph height tells apart: the other case, or the
/// lowercase letter for a digit (`0 2 5 6 9` as `o z s b g`).
fn candidates(c: char) -> impl Iterator<Item = (char, f32)> {
    let alt = match c {
        '0' => Some('o'),
        '2' => Some('z'),
        '5' => Some('s'),
        '6' => Some('b'),
        '9' => Some('g'),
        c if c.is_lowercase() => c.to_uppercase().next(),
        c => c.to_lowercase().next(),
    };
    std::iter::once((c, 0.0)).chain(alt.filter(|&a| a != c).map(|a| (a, ALTERNATIVE)))
}

/// Whether shape `g` fits character `c` as far as the font is known: its top and bottom rows
/// and its number of pieces.
fn fits(g: &Shape, c: char, m: &Metrics) -> bool {
    if STEMS.contains(c) {
        return g.stem == Some(c);
    }
    let pieces = match c {
        'j' | ':' | ';' | '?' | '=' => Some(2),
        c if c.is_ascii_alphanumeric() || "-_".contains(c) => Some(1),
        _ => None,
    };
    pieces.is_none_or(|p| g.parts == p) && rows(c).is_none_or(|(top, bottom)| g.spans(m, top, bottom))
}

/// Top and bottom row of a character, where the font is known.
fn rows(c: char) -> Option<(Row, Row)> {
    Some(match c {
        'b' | 'd' | 'f' | 'h' | 'k' => (Row::Asc, Row::Base),
        'j' => (Row::Asc, Row::Desc),
        'g' | 'p' | 'q' | 'y' => (Row::X, Row::Desc),
        'a' | 'c' | 'e' | 'm' | 'n' | 'o' | 'r' | 's' | 'u' | 'v' | 'w' | 'x' | 'z' => (Row::X, Row::Base),
        't' | 'A'..='I' | 'K'..='P' | 'R'..='Z' | '0'..='9' => (Row::Cap, Row::Base),
        '-' => (Row::Mid, Row::Mid),
        '_' => (Row::Under, Row::Under),
        _ => return None,
    })
}

/// Plausible glyph width range of a character in pixels.
fn widths(c: char) -> (u32, u32) {
    match c {
        '.' | ',' | ':' | ';' | '\'' | '!' | '|' | 'i' | 'l' => (1, 3),
        'I' | 'j' | '1' => (3, 5),
        'f' | 'r' | 't' | '-' | '(' | ')' => (4, 6),
        'c' | 'k' | 's' | 'x' | 'z' | 'E' | 'F' | 'J' | 'L' | 'T' => (5, 7),
        'm' | 'w' | 'M' | 'W' => (9, 12),
        '_' => (6, 10),
        'A'..='Z' => (6, 9),
        'a'..='z' | '0'..='9' => (6, 8),
        _ => (2, 12),
    }
}

/// Pixel identity of the narrow look-alikes: `.` dot on the baseline, `!` and `i` stem plus
/// dot, `l` plain stem from the ascender, `|` stem below the baseline, `I` stem with
/// symmetric serifs, `1` cap-height stem with nothing on its right but the foot.
fn stem(g: &Glyph, parts: usize, m: &Metrics) -> Option<char> {
    let w = g.width();
    if w <= 3 && g.top >= m.row(Row::Dot) && g.bottom == m.row(Row::Base) {
        Some('.')
    } else if w <= 3 && parts == 2 && g.spans(m, Row::Cap, Row::Base) {
        Some('!')
    } else if w <= 3 && parts == 2 && g.spans(m, Row::Asc, Row::Base) {
        Some('i')
    } else if w <= 3 && parts == 1 && g.spans(m, Row::Asc, Row::Base) {
        Some('l')
    } else if w <= 3 && parts == 1 && g.top <= m.row(Row::Cap) && g.bottom > m.row(Row::Base) {
        Some('|')
    } else if parts == 1 && g.spans(m, Row::Cap, Row::Base) && serif_i(g) {
        Some('I')
    } else if w <= 6 && parts == 1 && g.spans(m, Row::Cap, Row::Base) && one(g) {
        Some('1')
    } else {
        None
    }
}

/// Digit 1 as far as the font allows: every row above the foot ends at the 2 px stem (a flag
/// may stick out to the left).
fn one(g: &Glyph) -> bool {
    let stem = g.row((g.top + g.bottom) / 2);
    stem.len() == 2 && stem[1] == stem[0] + 1 && (g.top..g.bottom).all(|y| g.row(y).last() == Some(&stem[1]))
}

/// Capital I: full-width top and bottom serifs around a centred 2 px stem.
fn serif_i(g: &Glyph) -> bool {
    let c = (g.x0 + g.x1) / 2;
    let full = |y| g.row(y).len() == g.width() as usize;
    g.width() >= 4
        && g.width().is_multiple_of(2)
        && full(g.top)
        && full(g.bottom)
        && (g.top + 1..g.bottom).all(|y| g.row(y) == [c, c + 1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    /// A partly covered name is one of the player's only when one fits, at a level it can have.
    #[test]
    fn covered_names_settled() {
        let fits = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let runs = |n: &str| match n {
            "Knight2" => Some(40),
            "Knight3" => Some(55),
            _ => None,
        };
        let one = fits(&["Knight2"]);
        let two = fits(&["Knight2", "Knight3"]);
        assert_eq!(settle_covered(&one, None, true, 40, runs).as_deref(), Some("Knight2"));
        assert_eq!(settle_covered(&one, None, true, 43, runs).as_deref(), Some("Knight2"), "levelled without the tracker");
        assert_eq!(settle_covered(&one, None, true, 39, runs), None, "levels never fall");
        assert_eq!(settle_covered(&two, None, true, 55, runs).as_deref(), Some("Knight3"));
        assert_eq!(settle_covered(&two, Some("Knight2"), true, 60, runs), None, "two may be it");
        assert_eq!(settle_covered(&fits(&["Newbie"]), None, true, 7, runs).as_deref(), Some("Newbie"), "no run yet");
        // A settled client keeps its own name and takes no other.
        assert_eq!(settle_covered(&two, Some("Knight2"), false, 40, runs).as_deref(), Some("Knight2"));
        assert_eq!(settle_covered(&one, Some("Knight3"), false, 55, runs), None);
        assert_eq!(settle_covered(&[], Some("Knight2"), true, 40, runs), None);
    }

    /// The hotkey bar over the first letter of the character window (Mafioso, 19.11.2026): OCR's
    /// read of the rest keeps the name the window had, and only that.
    #[test]
    fn a_name_with_its_first_letters_covered_keeps_the_one_the_window_had() {
        // As read on the user's client, and with the cut letter read as a letter or not at all.
        assert!(covered_start(")fioso", "Mafioso"));
        assert!(covered_start("afioso", "Mafioso"));
        assert!(covered_start("ofioso", "Mafioso"));
        assert!(covered_start("fioso", "Mafioso"));
        assert!(covered_start("ormagomedov", "Khabib_Normagomedov") == false, "eight letters missing");
        assert!(covered_start("abib_Normagomedov", "Khabib_Normagomedov"));
        // Another name is not it, whatever is dropped in front.
        assert!(!covered_start("Mafiosi", "Mafioso"));
        assert!(!covered_start(")fiosa", "Mafioso"));
        // Too little of it left, or too much missing: other characters of the same player.
        assert!(!covered_start("oso", "Mafioso"));
        assert!(!covered_start("Sage", "OnlySage"));
        assert!(!covered_start("Sell-To-Vendor", "I-Sell-to-Vendor"));
        assert!(!covered_start("Hexe", "Fiese_Hexe"));
    }

    const TRUTH: [&str; 10] = [
        "JustAutoHunt",
        "ThatIsAFK!",
        "ThatIsNuts!",
        "I-Loot-Everything",
        "-Bianca-",
        "Brutalus_Maximus",
        "Gregor_Kurzweilmann",
        "Bandito",
        "Goldpiggies",
        "Lisel_Hexe",
    ];

    fn header(i: usize) -> Rgba {
        let dir = crate::testdata::path();
        load_png_rgba(&dir.join(format!("header_win{i}.png"))).unwrap()
    }

    /// An OCR line on the name row (y 5..19) covering columns `x0..x1`.
    fn on_row(text: &str, x0: f32, x1: f32) -> TextLine {
        TextLine { text: crate::testdata::real(text), x: x0, y: 5.0, w: x1 - x0, h: 14.0 }
    }

    /// An OCR line of other UI text below the name row.
    fn below(text: &str, x0: f32, x1: f32) -> TextLine {
        TextLine { text: crate::testdata::real(text), x: x0, y: 24.0, w: x1 - x0, h: 11.0 }
    }

    type Reading = Option<(u32, String)>;

    fn read(i: usize, lines: &[TextLine]) -> Reading {
        read_header(&header(i), lines)
    }

    fn named(level: u32, name: &str) -> Reading {
        Some((level, crate::testdata::real(name)))
    }

    #[test]
    fn raw_reads_from_the_user_pc() {
        crate::skip_without_fixtures!();
        let cases: [(Vec<TextLine>, Reading); 10] = [
            (vec![on_row("Lv.52 JustAutoHunt", 47.0, 178.0)], named(52, TRUTH[0])),
            (vec![on_row("Lv.66 That1sAFK!", 47.0, 152.0)], named(66, TRUTH[1])),
            (vec![on_row("Lv.63 That1sNuts!", 47.0, 157.0)], named(63, TRUTH[2])),
            (vec![on_row("Lv.53 1-Loot-Everything", 47.0, 205.0), below("ges", 150.0, 172.0)], named(53, TRUTH[3])),
            (vec![on_row("Lv.66 -Bianca-", 47.0, 145.0)], named(66, TRUTH[4])),
            (
                vec![
                    on_row("Lv.65 Brutalus", 47.0, 147.0),
                    on_row("Maximus", 154.0, 210.0),
                    below("Duple Strike", 200.0, 262.0),
                ],
                named(65, TRUTH[5]),
            ),
            // The name is missing in this read; the full read is in `robust_to_ocr_variants`.
            (vec![on_row("Lv.66", 47.0, 83.0)], None),
            (vec![on_row("Lv.66 Bandito", 47.0, 137.0)], named(66, TRUTH[7])),
            (vec![on_row("Lv.65 Goldpiggies", 47.0, 171.0), below("am gam", 120.0, 160.0)], named(65, TRUTH[8])),
            (vec![on_row("Lv.66 lisel Hexe", 47.0, 159.0)], named(66, TRUTH[9])),
        ];
        for (i, (lines, want)) in cases.iter().enumerate() {
            assert_eq!(read(i, lines), *want, "win{i}");
        }
    }

    #[test]
    fn every_header_reads_exactly_with_a_full_ocr_read() {
        crate::skip_without_fixtures!();
        let levels = [52, 66, 63, 53, 66, 65, 66, 66, 65, 66];
        for (i, (name, level)) in TRUTH.iter().zip(levels).enumerate() {
            let lines = [on_row(&format!("Lv.{level} {name}"), 47.0, 240.0)];
            assert_eq!(read(i, &lines), named(level, name), "win{i}");
        }
    }

    /// Every header of the user's clients read from its pixels alone, level and name, no OCR.
    #[test]
    fn every_header_reads_exactly_from_the_pixels() {
        crate::skip_without_fixtures!();
        let levels = [52, 66, 63, 53, 66, 65, 66, 66, 65, 66];
        for (i, (name, level)) in TRUTH.iter().zip(levels).enumerate() {
            assert_eq!(read_header_exact(&header(i)), named(level, name), "win{i}");
        }
        // The line where the HP and SP lines are read too.
        let hud = load_png_rgba(&crate::testdata::path().join("vitals_win0.png")).unwrap();
        assert_eq!(read_header_exact(&hud), named(52, TRUTH[0]));
        assert_eq!(read_header_exact(&Rgba::new(640, 48)), None);
    }

    /// A header line as the client draws it: the text in the bold font at pen 48 and cell top 3,
    /// white, every pixel next to it (also diagonally) black, on a ground neither white nor dark.
    fn drawn_header(text: &str) -> Rgba {
        let (w, h) = (640u32, 48u32);
        let mut glyphs = Rgba::new(w, h);
        glyphs.data.fill(255);
        crate::uifont::paint_bold(&mut glyphs, 48, 3, text, [0, 0, 0, 255]).expect(text);
        let mut img = Rgba::new(w, h);
        for p in img.data.chunks_mut(4) {
            p.copy_from_slice(&[96, 104, 118, 255]);
        }
        let set = |img: &mut Rgba, x: u32, y: u32, v: u8| {
            let i = ((y * w + x) * 4) as usize;
            img.data[i..i + 3].fill(v);
        };
        let inked: Vec<(u32, u32)> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| glyphs.px(x, y)[0] == 0).collect();
        for &(x, y) in &inked {
            for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                set(&mut img, x.saturating_add_signed(dx), y.saturating_add_signed(dy), 0);
            }
        }
        for &(x, y) in &inked {
            set(&mut img, x, y, 255);
        }
        img
    }

    /// Names with umlauts, accents and the other letters a name may have, drawn as the client
    /// draws the line, read exactly from the pixels; the OCR way reads them as nothing, never as
    /// the plain letters ("Ödin" as "Odin": the dots of a capital stand above the line's band).
    #[test]
    fn names_with_special_characters_read_exactly_from_the_line() {
        let names = [
            "Hödr", "Ödin", "Éowyn", "Ñandú", "Straße", "Şükrü", "Łukasz", "Ægir", "Åsa", "Zoë", "François", "Ÿvonne", "Ìlario", "Ûrsel_Ü", "~Ölf~", "Hö dr",
            "Jürgen", "Ärger", "Übel", "Çelik", "Œuvre", "İsmail", "Øystein",
        ];
        for (i, name) in names.iter().enumerate() {
            let level = 1 + 7 * i as u32;
            let text = format!("Lv.{level} {name}");
            let img = drawn_header(&text);
            assert_eq!(read_header_exact(&img), Some((level, name.to_string())), "{name}");
            // OCR with the accents, without them, or with the plain letters: never a name.
            let plain: String = name.chars().map(|c| plain_letter(c).unwrap_or(c)).collect();
            for ocr in [text.clone(), format!("Lv.{level} {plain}")] {
                let line = TextLine { text: ocr.clone(), x: 47.0, y: 5.0, w: 240.0, h: 14.0 };
                assert_eq!(read_header(&img, &[line]), None, "{name}: OCR {ocr:?}");
            }
        }
        // ASCII names read as before, from the pixels and from OCR.
        for name in ["ThatIsAFK!", "I-Loot-Everything", "Lisel_Hexe", "x"] {
            let img = drawn_header(&format!("Lv.66 {name}"));
            let want = (name.len() >= 2).then(|| (66, name.to_string()));
            assert_eq!(read_header_exact(&img), want, "{name}");
        }
        // "Ð" and "Đ" draw alike: no name. Ink no glyph explains beside the name: no name.
        assert_eq!(read_header_exact(&drawn_header("Lv.50 Ðuro")), None);
        assert_eq!(read_header_exact(&drawn_header("Lv.50 Đuro")), None);
        let mut img = drawn_header("Lv.50 Hödr");
        let end = 48 + crate::uifont::width_bold("Lv.50 Hödr").unwrap() as u32;
        // An outlined white dot three columns after the "r" (the edge of a tooltip, a cursor).
        for (x, y) in (end + 2..=end + 4).flat_map(|x| (8..=10).map(move |y| (x, y))) {
            let i = ((y * img.w + x) * 4) as usize;
            img.data[i..i + 3].fill(if (x, y) == (end + 3, 9) { 255 } else { 0 });
        }
        assert_eq!(read_header_exact(&img), None);
    }

    #[test]
    fn robust_to_ocr_variants() {
        crate::skip_without_fixtures!();
        let cases: &[(usize, &[TextLine], &str)] = &[
            (9, &[on_row("Lv.66 Lisel Hexe", 47.0, 159.0)], "Lisel_Hexe"),
            (9, &[on_row("Lv 66 lisel_Hexe", 47.0, 159.0)], "Lisel_Hexe"),
            (
                9,
                &[on_row("Lv.66", 47.0, 83.0), on_row("lisel", 86.0, 119.0), on_row("Hexe", 126.0, 159.0)],
                "Lisel_Hexe",
            ),
            (5, &[on_row("Lv.65 Brutalus Maximus", 47.0, 210.0)], "Brutalus_Maximus"),
            (5, &[on_row("Lv.65 Brutalus_Maxirnus", 47.0, 210.0)], "Brutalus_Maximus"),
            (6, &[on_row("Lv.66 Gregor_Kurzweilmann", 47.0, 238.0)], "Gregor_Kurzweilmann"),
            (6, &[on_row("Lv.66 Gregor", 47.0, 129.0), on_row("Kurzweilmann", 136.0, 238.0)], "Gregor_Kurzweilmann"),
            (1, &[on_row("Lv.66 That1sAFK.", 47.0, 152.0)], "ThatIsAFK!"),
            (1, &[on_row("Lv.66 ThatIsAFK!!", 47.0, 152.0)], "ThatIsAFK!"),
            (1, &[on_row("Lv.66 Thatlsafk!", 47.0, 152.0)], "ThatIsAFK!"),
            (2, &[on_row("Lv.63 Thatl5Nuts!", 47.0, 157.0)], "ThatIsNuts!"),
            (0, &[on_row("Lv.52 justautohunt", 47.0, 178.0)], "JustAutoHunt"),
            (3, &[on_row("Lv.531-Loot-Everything", 47.0, 205.0)], "I-Loot-Everything"),
            (3, &[on_row("Lv.53 l-loot-Everything", 47.0, 205.0)], "I-Loot-Everything"),
            (7, &[on_row("Lv.66 BanDito", 47.0, 137.0)], "Bandito"),
            (8, &[on_row("Lv.65 GoldpigGies", 46.0, 172.0)], "Goldpiggies"),
            (8, &[on_row("Lv.65 Goldpiggiess", 46.0, 172.0)], "Goldpiggies"),
            (0, &[on_row("Lv.52 JutAutoHunt", 47.0, 178.0)], "JustAutoHunt"),
            (4, &[on_row("Lv.66 Bianca-", 47.0, 145.0)], "-Bianca-"),
        ];
        for (i, lines, want) in cases {
            let got = read(*i, lines).map(|r| r.1);
            assert_eq!(got, Some(crate::testdata::real(want)), "win{i} {:?}", lines[0].text);
        }
    }

    /// A name with a dot in front: Swalley's Acolyte ".Vaer" (diagnostic picture of 19.10.2026
    /// 08:30, 1600 x 900). OCR drops the dot ("Vaer"); the pixels keep it.
    #[test]
    fn a_dot_in_front_of_the_name_is_part_of_it() {
        crate::skip_without_fixtures!();
        let real = load_png_rgba(&crate::testdata::path().join("header_punkt_vorne.png")).unwrap();
        assert_eq!(read_header_exact(&real), Some((46, crate::testdata::real(".Moorlicht"))));
        assert!(crate::testdata::real(".Moorlicht").starts_with('.'));
    }

    /// Light ground right behind the line, Swalley's merchants in Prontera (diagnostic pictures
    /// of 18. and 19.10.2026, 1600 x 900): the pale paving touches the glyphs corner to corner,
    /// where their outline has no pixel, so the "L" of "Lv." joined the paving and no line was
    /// found; the white stripes of a stall's awning lie between the letters. Both read now.
    #[test]
    fn light_ground_right_behind_the_line() {
        crate::skip_without_fixtures!();
        let load = |n: &str| load_png_rgba(&crate::testdata::path().join(n)).unwrap();
        assert_eq!(read_header_exact(&load("header_helles_pflaster.png")), Some((60, crate::testdata::real("Pflasterlicht"))));
        assert_eq!(read_header_exact(&load("header_helles_pflaster_2.png")), Some((70, crate::testdata::real("Pflasterweg"))));
        assert_eq!(read_header_exact(&load("header_markise.png")), Some((60, crate::testdata::real("Pflasterlicht"))));
    }

    /// A name the game draws as nothing (a Blacksmith on a player's screenshot of 2026-11-15: party
    /// name and guild brackets under him, of the name not one pixel): "Lv.52" alone over the HP
    /// bar is the level of a character whose name is not to be seen (`header_namenlos.png`: the
    /// user's line of `header_win0.png` with the name wiped as the game leaves it). No line with a
    /// name is ever one: every header picture there is (the pale paving and the awning behind a
    /// name, another player's name after it, the dot in front), and the drawn line with a name.
    #[test]
    fn a_line_without_a_name_gives_its_level_alone() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path();
        let load = |n: &str| load_png_rgba(&dir.join(n)).unwrap();
        let blank = load("header_namenlos.png");
        assert_eq!(blank_header(&blank), Some(52));
        assert_eq!(read_header_exact(&blank), None);
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let file = entry.unwrap().file_name().to_string_lossy().into_owned();
            if !file.starts_with("header_") || !file.ends_with(".png") || file == "header_namenlos.png" {
                continue;
            }
            assert_eq!(blank_header(&load(&file)), None, "{file}");
            seen += 1;
        }
        assert!(seen >= 15, "{seen} header pictures");
        assert_eq!(blank_header(&drawn_header("Lv.50")), Some(50));
        assert_eq!(blank_header(&drawn_header("Lv.50 Hödr")), None);
        assert_eq!(blank_header(&drawn_header("Lv.50 Ödin")), None);
        // A pure white speck where the name would stand: something is there, no blank name.
        let mut speck = drawn_header("Lv.50");
        let i = ((10 * speck.w + 200) * 4) as usize;
        speck.data[i..i + 3].fill(255);
        assert_eq!(blank_header(&speck), None);
    }

    #[test]
    fn stand_ins_are_names_of_their_own() {
        assert_eq!(stand_in(Some("Blacksmith")), "(Blacksmith)");
        assert!(is_stand_in(&stand_in(Some("Blacksmith"))) && is_stand_in(&stand_in(None)));
        assert!(plausible_exact(&stand_in(Some("Blacksmith"))) && plausible_exact(&stand_in(None)));
        assert!(!is_stand_in("Blacksmith") && !is_stand_in("-Sandra-"));
    }

    /// Another player's name in the world behind the line, a gap after the character's: Zantetzu's
    /// "Lv.65 Zanstealzu" with "Portakal" 15 columns on (name report of 17.10.2026 12:09; the
    /// character went without a name from 10:49 to 12:09). The line up to the gap reads; white
    /// ink right after the name (a single space or less) still gives no name, as anything a name
    /// could be.
    #[test]
    fn text_of_the_world_a_gap_after_the_name_is_not_the_name() {
        crate::skip_without_fixtures!();
        let real = load_png_rgba(&crate::testdata::path().join("header_name_dahinter.png")).unwrap();
        assert_eq!(read_header_exact(&real), Some((65, crate::testdata::real("Zackenstahl"))));
        // Drawn: a word in the window font, outlined, 15 columns and 3 columns after "Hödr".
        let line = "Lv.50 Hödr";
        let end = 48 + crate::uifont::width_bold(line).unwrap();
        for (gap, want) in [(15, Some((50, "Hödr".to_string()))), (3, None)] {
            let mut img = drawn_header(line);
            let mut word = Rgba::new(img.w, img.h);
            word.data.fill(255);
            crate::uifont::paint(&mut word, end + gap, 4, "Portakal", [0, 0, 0, 255]).unwrap();
            let inked: Vec<(u32, u32)> = (0..img.h).flat_map(|y| (0..img.w).map(move |x| (x, y))).filter(|&(x, y)| word.px(x, y)[0] == 0).collect();
            for &(x, y) in &inked {
                for (dx, dy) in [(0, -1), (-1, 0), (1, 0), (0, 1)] {
                    let (nx, ny) = (x.saturating_add_signed(dx), y.saturating_add_signed(dy));
                    let i = ((ny * img.w + nx) * 4) as usize;
                    img.data[i..i + 3].fill(0);
                }
            }
            for &(x, y) in &inked {
                let i = ((y * img.w + x) * 4) as usize;
                img.data[i..i + 3].fill(255);
            }
            assert_eq!(read_header_exact(&img), want, "gap {gap}");
        }
    }

    #[test]
    fn ignores_text_off_the_name() {
        crate::skip_without_fixtures!();
        let bubble = TextLine { text: "Duple Strike !!".into(), x: 245.0, y: 1.0, w: 85.0, h: 14.0 };
        let lines = [on_row("Lv.66 That1sAFK!", 47.0, 152.0), bubble];
        assert_eq!(read(1, &lines), named(66, "ThatIsAFK!"));
        let shifted = TextLine { y: 8.0, ..on_row("Lv.65 Goldpiggies", 50.0, 165.0) };
        assert_eq!(read(8, &[shifted, below("2771 / 2771", 100.0, 180.0)]), named(65, "Goldpiggies"));
    }

    #[test]
    fn a_wide_gap_without_underscore_is_a_space() {
        crate::skip_without_fixtures!();
        let mut img = header(9);
        let under = img.crop(119, 17, 8, 1);
        assert!(under.data.chunks(4).all(|p| p[..3] == [255, 255, 255]), "underscore of Lisel_Hexe");
        for x in 119..127 {
            let i = ((17 * img.w + x) * 4) as usize;
            img.data[i..i + 3].fill(0);
        }
        let lines = [on_row("Lv.66 lisel Hexe", 47.0, 159.0)];
        assert_eq!(read_header(&img, &lines), named(66, "Lisel Hexe"));
    }

    #[test]
    fn accents_from_the_outline_are_plain_letters() {
        crate::skip_without_fixtures!();
        assert_eq!(read(8, &[on_row("Lv.65 Goldpiggiës", 46.0, 172.0)]), named(65, "Goldpiggies"));
        // Symbols fit any glyph the font model does not know: they never explain one.
        assert_eq!(read(3, &[on_row("Lv.53 I-Loot-Every&hiQÖ", 47.0, 205.0)]), None);
        assert_eq!(read(9, &[on_row("Lv.66 •sel_Hexe", 47.0, 159.0)]), None);
    }

    #[test]
    fn glyphs_the_layout_lost_never_make_a_name() {
        crate::skip_without_fixtures!();
        // How "I-Loot-Ever thin" came about: the "y" and the "g" (the glyphs reaching below the
        // baseline) were not in the layout, the gap the "y" left read as a space, and OCR's
        // full "I-Loot-Everything" was aligned by leaving its "y" and "g" out.
        let lines = [on_row("Lv.53 I-Loot-Everything", 47.0, 205.0)];
        let set = |img: &mut Rgba, xs: std::ops::RangeInclusive<u32>, ys: std::ops::RangeInclusive<u32>, v: u8| {
            for y in ys {
                for x in xs.clone() {
                    let i = ((y * img.w + x) * 4) as usize;
                    img.data[i..i + 3].fill(v);
                }
            }
        };
        // The descenders run into a white line below the text (an outlined line, 2 rows down).
        let mut touched = header(3);
        set(&mut touched, 160..=208, 19..=21, 0);
        set(&mut touched, 161..=207, 20..=20, 255);
        set(&mut touched, 166..=167, 19..=19, 255);
        set(&mut touched, 198..=202, 19..=19, 255);
        // The two glyphs are gone from the picture.
        let mut gone = header(3);
        set(&mut gone, 164..=170, 6..=19, 0);
        set(&mut gone, 197..=203, 6..=19, 0);
        for img in [&touched, &gone] {
            assert_eq!(read_header_checked(img, &lines, false), named(53, "I-Loot-Ever thin"), "earlier versions");
            assert_eq!(read_header(img, &lines), None);
        }
        assert_eq!(read(3, &lines), named(53, "I-Loot-Everything"));
    }

    #[test]
    fn rejects_partial_or_unverifiable_reads() {
        crate::skip_without_fixtures!();
        assert_eq!(read(5, &[on_row("Lv.65 Brutalus", 47.0, 147.0)]), None);
        assert_eq!(read(6, &[on_row("Lv.66 Gregor", 47.0, 129.0)]), None);
        assert_eq!(read(0, &[]), None);
        assert_eq!(read(0, &[below("Lv.52 JustAutoHunt", 47.0, 178.0)]), None);
        assert_eq!(read(0, &[on_row("Lv.5 JustAutoHunt", 47.0, 178.0)]), None);
        assert_eq!(read(0, &[on_row("JustAutoHunt", 86.0, 178.0)]), None);
        assert_eq!(read(0, &[on_row("Lv.52 Goldpiggies", 47.0, 178.0)]), None);
        assert_eq!(read_header(&Rgba::new(640, 48), &[on_row("Lv.52 JustAutoHunt", 47.0, 178.0)]), None);
    }

    #[test]
    fn identity_keys_merge_ocr_confusions() {
        let same = [
            ("That1sAFK.", "ThatIsAFK!"),
            ("lisel Hexe", "Lisel_Hexe"),
            ("Brutalus Maximus", "Brutalus_Maximus"),
            ("1-Loot-Everything", "I-Loot-Everything"),
            ("Brutalus_Maxirnus", "Brutalus_Maximus"),
            ("G0ldpiggies", "Goldpiggies"),
            ("|-Loot-Everything", "l-loot-everything"),
        ];
        for (a, b) in same {
            assert_eq!(ident(a), ident(b), "{a} / {b}");
        }
        assert_eq!(ident("ThatIsAFK!"), "thatlsafk");
        assert_ne!(ident("Lisel_Hexe"), ident("Lisel_Hexer"));
    }

    #[test]
    fn same_char_tolerates_partial_reads_but_separates_characters() {
        let same = [
            ("Brutalus", "Brutalus_Maximus"),
            ("Maximus", "Brutalus | Maximus"),
            ("lisel", "Lisel_Hexe"),
            ("That1sAFK.", "ThatIsAFK!"),
            ("lisel Hexe", "Lisel_Hexe"),
            ("Gregor_Kuzweilmann", "Gregor_Kurzweilmann"),
            ("-Bianca-", "Bianca"),
        ];
        for (a, b) in same {
            assert!(same_char(a, b) && same_char(b, a), "{a} / {b}");
        }
        for (i, a) in TRUTH.iter().enumerate() {
            for b in &TRUTH[i + 1..] {
                assert!(!same_char(a, b), "{a} / {b}");
            }
        }
        for (a, b) in [
            ("", "Bandito"),
            ("Ba", "Bandito"),
            ("Gold", "Goldpiggies"),
            ("Knight2", "Knight3"),
            ("Knight", "Knight2"),
            ("Bianca", "Bianco"),
        ] {
            assert!(!same_char(a, b), "{a} / {b}");
        }
    }

    #[test]
    fn finds_the_level_line_anywhere_in_the_picture() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path();
        let hud = load_png_rgba(&dir.join("vitals_win0.png")).unwrap();
        assert_eq!(level_anchors(&hud), vec![(48, 7)]);
        // The window dragged into the middle of a game picture.
        let mut frame = load_png_rgba(&dir.join("mobbars_brutalus.png")).unwrap();
        assert!(level_anchors(&frame).is_empty());
        for y in 0..hud.h {
            for x in 0..hud.w {
                let (i, j) = (((y * hud.w + x) * 4) as usize, (((y + 400) * frame.w + x + 500) * 4) as usize);
                frame.data[j..j + 4].copy_from_slice(&hud.data[i..i + 4]);
            }
        }
        assert_eq!(level_anchors(&frame), vec![(548, 407)]);
        let (hp, sp) = crate::vitals::read_vitals(&frame.crop(500, 400, crate::vitals::AREA.0, crate::vitals::AREA.1));
        assert!(hp.is_some() && sp.is_some(), "{:?} {:?}", hp, sp);
        // The header read there gives the name as at the usual place.
        let header = frame.crop(500, 400, 640, 48);
        assert_eq!(read_header(&header, &[on_row("Lv.52 JustAutoHunt", 47.0, 178.0)]), named(52, TRUTH[0]));
    }

    /// The line as the Spanish, Latin American and French clients write it ("Nv. %d %s", "Nv.%d
    /// %s", "Niv.%d %s" in the client's message table), drawn as the client draws it: read from
    /// the pixels like "Lv.", and found where its "L" would stand. An "N" that starts a name is no
    /// line.
    #[test]
    fn the_line_reads_in_every_client_language() {
        let l_at = level_anchors(&drawn_header("Lv.52 Hödr"));
        assert_eq!(l_at.len(), 1);
        for (text, level, name) in [("Lv.52 Hödr", 52, "Hödr"), ("Nv. 52 Hödr", 52, "Hödr"), ("Nv.52 Señor", 52, "Señor"), ("Niv.52 François", 52, "François"), ("Niv.52 Nora", 52, "Nora")] {
            let img = drawn_header(text);
            assert_eq!(read_header_exact(&img), Some((level, name.to_string())), "{text}");
            assert_eq!(level_anchors(&img), l_at, "{text}");
        }
        assert_eq!(read_header_exact(&drawn_header("Niv.7 I-Farm-Everything")), Some((7, "I-Farm-Everything".to_string())));
        for text in ["Nora", "Nv Nora", "Niv. Nora", "Nora 52"] {
            assert_eq!(read_header_exact(&drawn_header(text)), None, "{text}");
            assert!(level_anchors(&drawn_header(text)).is_empty(), "{text}");
        }
    }
}
