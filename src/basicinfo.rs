//! The game's "Basic Information" window, besides the small HUD line ("Lv.53 Name" over the HP
//! and SP bars, see `names` and `vitals`; Alt+V switches). It comes in two sizes, both dark text
//! on a light window:
//!
//! * full: titled "Basic Information"; name, job, HP and SP with their numbers and percentages,
//!   base and job level, weight and Zeny;
//! * short (the window made smaller with its button): titled with the character's name; a row
//!   "Lv.66 / Priest / Lv.67 / Exp. 78.4 %" and a row "HP. 2981 / 2981 | SP. 767 / 767".
//!
//! The player may drag it anywhere, so it is found by its rows in the whole picture, and read
//! by OCR.

use crate::imageops::Rgba;
use crate::vitals::Vital;
use crate::TextLine;

/// The window around its title line: left of the title text, above it, and its size (the window
/// is about 220 x 130 px; a little room on every side).
pub const FROM_TITLE: (i32, i32) = (-28, -12);
pub const SIZE: (u32, u32) = (250, 150);
/// The window from the round button at the left end of its title bar (the top-left of its ring).
pub const FROM_BUTTON: (i32, i32) = (-8, -6);

/// Where windows of the game's classic style may be: the round button at the left end of their
/// title bar, a dark blue ring (9 px) with light blue inside and around it. Inventory and other
/// windows have it too; which one is the character window only OCR of it tells. The window
/// origins (see `FROM_BUTTON`), top to bottom.
pub fn windows(img: &Rgba) -> Vec<(i32, i32)> {
    let px = |x: u32, y: u32| img.px(x, y);
    let dark = |p: [u8; 4]| p[0].max(p[1]).max(p[2]) < 0x90 && p[2] as u16 > p[0] as u16 + 30;
    let light = |p: [u8; 4]| p[0].min(p[1]).min(p[2]) >= 0x90 && p[2] >= p[0];
    let mut out = Vec::new();
    if img.w < 16 || img.h < 16 {
        return out;
    }
    for y in 2..img.h - 14 {
        for x in 2..img.w - 14 {
            if dark(px(x + 4, y))
                && dark(px(x, y + 4))
                && dark(px(x + 8, y + 4))
                && light(px(x + 4, y + 1))
                && light(px(x + 4, y + 5))
                && light(px(x - 2, y + 4))
                && light(px(x + 10, y + 4))
                && light(px(x + 4, y - 2))
            {
                out.push((x as i32 + FROM_BUTTON.0, y as i32 + FROM_BUTTON.1));
            }
        }
    }
    out
}

/// Rows of text closer than this (centre to centre) are one row.
const ROW_GAP: f32 = 6.0;
/// The window's rows lie below the title within this distance, and left of its right edge.
const BODY_H: f32 = 135.0;
const BODY_W: f32 = 215.0;

/// What the window shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Basic {
    pub name: String,
    pub level: Option<u32>,
    pub hp: Option<Vital>,
    pub sp: Option<Vital>,
    pub weight: Option<(u32, u32)>,
    /// Base EXP of the level as a share, as the short window prints it ("Exp. 78.4 %"); the full
    /// one shows bars instead (see `level_bars`).
    pub exp: Option<f64>,
    /// The short window (made smaller with its button): it shows no weight.
    pub short: bool,
}

/// The full window's title in each language of the client written in Latin letters
/// (`MSI_BASICINFOWND` of the client's `data\msgstringtable_ml.csv`): English, German (the
/// user's I-Farm-Everything on 2026-10-16: "Grundinformationen", no name was read in it before),
/// French, Spanish, Portuguese, Indonesian and Turkish. Its rows stay English in the German
/// client ("Base Lv. 64", "Weight: 1881 / 5500").
pub const TITLES: [&str; 7] = ["Basic Information", "Grundinformationen", "Informations de base", "Información básica", "Informação básica", "Info dasar", "Temel Bilgi"];

/// The base level's label in the full window's level row: "Base Lv." as the English and the
/// German client draw it, and what the client's message table has for it in the other languages
/// (`MSI__BASIC_MSG_BASE`). The client draws the number apart from it, its first digit 2 columns
/// after the label's advance (less than a space).
const BASE_LABELS: [&str; 8] = ["Base Lv.", "Basis-Lv.", "Nv. Base", "Base Nv.", "Niveau :", "Tml Sv.", "Nv. base", "Base Level"];
/// How far after the label's advance the level's first digit may start.
const LEVEL_GAP: i32 = 8;

/// A letter with an accent as the letter without it ("á" "a", "ç" "c"), for OCR, which reads
/// accents now and then and leaves them out at other times.
fn plain(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'ç' => 'c',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' | 'ı' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        'ğ' => 'g',
        'ş' => 's',
        _ => c,
    }
}

fn squash(s: &str) -> String {
    s.chars().map(plain).filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

/// Whether a line is the title of the full window in any language ([`TITLES`]) as OCR reads it
/// ("Basic lnformation", "BasicInformation", "o Grundinformationen", the round buttons at its
/// ends read as "o" or "e"): up to 3 letters off in a long title, 1 in a short one.
fn full_title(l: &TextLine) -> bool {
    let s = squash(&l.text);
    let s = s.trim_start_matches(['o', 'e', 'c']);
    TITLES.iter().any(|t| {
        let t = squash(t);
        let slack = if t.len() >= 12 { 3 } else { 1 };
        s.len() + slack >= t.len() && strsim::levenshtein(&s[..s.len().min(t.len())], &t) <= slack
    })
}

/// The level before its number in each language of the client (`MSI_BASICINFO_LEVEL`): "Lv"
/// ("Ly" as OCR reads it now and then), in Portuguese and Latin American Spanish "Nv.", in
/// French "Niv", in Turkish "Sv".
const LEVEL_WORDS: [&str; 6] = ["Lv", "Ly", "LV", "Niv", "Nv", "Sv"];

/// Whether a line is the level row of the short window: "Lv.66 / Priest / Lv.67 / Exp. 78.4 %",
/// in French "Niv.66 / … / Exp. 78.4 %" (`LEVEL_WORDS`; OCR often loses the thin slashes or reads
/// them as "!").
fn level_row(text: &str) -> bool {
    let s = squash(text);
    LEVEL_WORDS.iter().any(|w| s.starts_with(&w.to_ascii_lowercase())) && s.contains("exp")
}

/// The window's text, black on white and nothing else: its letters are pure black, so the light
/// window, the blue title bar and the bars behind the numbers drop out. OCR then keeps the thin
/// slashes it loses on the colours.
pub fn ink(img: &Rgba) -> Rgba {
    let mut out = img.clone();
    for p in out.data.chunks_exact_mut(4) {
        let v = if p[0].max(p[1]).max(p[2]) <= 60 { 0 } else { 255 };
        p[..3].copy_from_slice(&[v, v, v]);
    }
    out
}

/// The title line of the window in either size: "Basic Information", or the character's name
/// right above the level row of the short window.
pub fn title(lines: &[TextLine]) -> Option<&TextLine> {
    if let Some(t) = lines.iter().find(|l| full_title(l)) {
        return Some(t);
    }
    let row = lines.iter().find(|l| level_row(&l.text))?;
    let cy = row.y + row.h / 2.0;
    lines
        .iter()
        .filter(|l| {
            let d = cy - (l.y + l.h / 2.0);
            (8.0..=26.0).contains(&d) && l.x < row.x + 60.0 && l.x + l.w > row.x - 30.0
        })
        .max_by(|a, b| a.y.total_cmp(&b.y))
}

/// The name as OCR reads it from a row: without what the round buttons at the ends of a title
/// make of themselves ("© ThatIsAFK! 2", "e Raging").
fn clean_name(text: &str) -> String {
    let mut words: Vec<&str> = text.split_whitespace().collect();
    let junk = |w: &str| w.chars().count() <= 1 || !w.chars().any(|c| c.is_ascii_alphanumeric());
    while words.first().is_some_and(|w| junk(w)) {
        words.remove(0);
    }
    while words.last().is_some_and(|w| junk(w)) {
        words.pop();
    }
    words.join(" ")
}

/// Lines of the window body below `t`, joined into rows (OCR may split one row into pieces: "HP",
/// "2979 / 3428", "86%"), top to bottom, each row's pieces left to right.
fn rows<'a>(lines: &'a [TextLine], t: &TextLine) -> Vec<(f32, String)> {
    let top = t.y + t.h;
    let (left, right) = (t.x - 30.0, t.x + BODY_W);
    let mut body: Vec<&'a TextLine> = lines
        .iter()
        .filter(|l| {
            let cy = l.y + l.h / 2.0;
            cy > top && cy < top + BODY_H && l.x + l.w > left && l.x < right && !std::ptr::eq(*l, t)
        })
        .collect();
    body.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)));
    let mut out: Vec<(f32, Vec<&TextLine>)> = Vec::new();
    for l in body {
        let cy = l.y + l.h / 2.0;
        match out.last_mut() {
            Some((y, row)) if cy - *y <= ROW_GAP => row.push(l),
            _ => out.push((cy, vec![l])),
        }
    }
    out.into_iter()
        .map(|(y, mut row)| {
            row.sort_by(|a, b| a.x.total_cmp(&b.x));
            (y, row.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" "))
        })
        .collect()
}

/// A number as OCR reads the window's digits (thousands separators, O for 0, l for 1).
fn number(s: &str) -> Option<u32> {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '0'..='9' => out.push(c),
            'O' | 'o' | 'D' => out.push('0'),
            'l' | 'I' | '|' | 'i' => out.push('1'),
            'S' => out.push('5'),
            'B' => out.push('8'),
            ',' | '.' | '\'' => {}
            _ => return None,
        }
    }
    out.parse().ok()
}

/// "2979 / 3428 86%" after the label: both numbers, checked against the percentage the window
/// prints next to them (the game drops the fraction), so a misread digit is no reading. Windows
/// OCR loses the label and the slash, and reads "%" as "96" now and then ("2981 2981 10096").
fn vital(row: &str) -> Option<Vital> {
    let words: Vec<&str> = row
        .split(|c: char| c.is_whitespace() || c == '/')
        .filter(|w| w.chars().any(|c| c.is_ascii_digit()))
        .collect();
    let [a, b, p] = words[..] else { return None };
    let (cur, max) = (number(a)?, number(b)?);
    let pct = match p.strip_suffix('%') {
        Some(n) => number(n)?,
        None => number(p.strip_suffix("96")?)?,
    };
    if max == 0 || cur > max || pct > 100 {
        return None;
    }
    (cur as u64 * 100 / max as u64 == pct as u64).then_some(Vital { cur, max })
}

/// The level after "Lv" in "Base Lv.60" ("Base Ly. 60", "BaseLv.6O"; "Niv.66" and the other
/// languages' `LEVEL_WORDS` in the short window's level row). Windows OCR also makes
/// the "v" a quote and a slash ("Base L\"/. 61"), or the "Lv" a number ("Base 14/.64" for "Base
/// Lv. 64", OnlyAutoHunt on the user's PC on 2026-10-16, taken for level 14 for an hour): then the
/// last number after "Base" or "Job", the level being the last thing in the row.
///
/// In the short window's Arial 11 OCR reads the "0" as "C" and the thin slash after the level as
/// "l" or "I" ("Lv.7Cl Priest Lv.7Cl Exp. 27.2 %" for "Lv.70 / Priest / Lv.70 / Exp. 27.2 %"):
/// the level was 7 then, and 6 for "Lv.6Cl", on four PCs after the patch of 12.11.2026, so their
/// characters on 60 and 70 counted the EXP bar with the EXP of level 6 or 7. Now the "C" is a 0,
/// and a last "l" or "I" that makes the level higher than the game's highest is the slash. A
/// small letter right after the digits ("Lv.6t:y") is a garbled level: none rather than its first
/// digit.
fn level(row: &str) -> Option<u32> {
    let s = row.replace(' ', "");
    let like_digit = |c: char| c.is_ascii_digit() || "OoDlIC".contains(c);
    let read: String = match LEVEL_WORDS.iter().filter_map(|p| s.find(p).map(|at| (at, p.len()))).min() {
        // OCR garbles the dot now and then ("Lv¥.66").
        Some((at, len)) => {
            let rest = s[at + len..].trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
            let read: String = rest.chars().take_while(|c| like_digit(*c)).collect();
            if rest[read.len()..].starts_with(|c: char| c.is_ascii_lowercase()) {
                return None;
            }
            read
        }
        None => {
            let low = s.to_ascii_lowercase();
            let label = ["base", "job"].iter().find_map(|p| low.find(p).map(|at| at + p.len()))?;
            s[label..].split(|c: char| !like_digit(c)).filter(|w| w.chars().any(|c| c.is_ascii_digit())).last()?.to_string()
        }
    };
    let read = read.replace('C', "0");
    let top = crate::exptable::TOP_LEVEL;
    let slash = read.strip_suffix(['l', 'I']).and_then(number).filter(|l| (1..=top).contains(l));
    match number(&read).filter(|l| (1..=999).contains(l)) {
        Some(l) if l > top && slash.is_some() => slash,
        read => read,
    }
}

/// "2981 / 2981" (the short window's HP or SP): both numbers; nothing to check them against but
/// that the first is not above the second (the engine takes a maximum only when the read before
/// showed it too).
fn pair(text: &str) -> Option<Vital> {
    let text: String = text.chars().skip_while(|c| !c.is_ascii_digit()).collect();
    // OCR drops the thin slash, or reads it as "!", "|" or "l": exactly two numbers either way.
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || "/!|lI".contains(c)).filter(|w| !w.is_empty()).collect();
    let [a, b] = words[..] else { return None };
    let (cur, max) = (number(a)?, number(b)?);
    (max > 0 && cur <= max).then_some(Vital { cur, max })
}

/// "HP. 2981 / 2981 | SP. 767 / 767" (the bar between them may be read as "l", "I" or "!"); in
/// the French client "PV. 2981 / 2981 | PM. 767 / 767" (`MSI_BASICINFO_HP`, `MSI_BASICINFO_SP`).
fn short_vitals(row: &str) -> (Option<Vital>, Option<Vital>) {
    let up = row.to_ascii_uppercase();
    let Some(at) = ["SP", "PM"].iter().filter_map(|l| up.find(l)).min() else { return (None, None) };
    let (hp, sp) = row.split_at(at);
    // The bar before "SP" (read as "|", "l", "I" or "!"), not a digit of the HP.
    let hp = hp.trim_end();
    let hp = hp.strip_suffix(['|', 'l', 'I', '!']).unwrap_or(hp);
    let head = up.trim_start();
    (if head.starts_with("HP") || head.starts_with("PV") { pair(hp) } else { None }, pair(sp))
}

/// "Exp. 78.4 %" at the end of the short window's level row: the share of the base level.
fn exp_share(row: &str) -> Option<f64> {
    let low = row.to_ascii_lowercase();
    let after = &row[low.rfind("exp")? + 3..];
    let num: String = after.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    let v: f64 = num.replace(',', ".").trim_end_matches('.').parse().ok()?;
    (0.0..=100.0).contains(&v).then_some(v / 100.0)
}

/// A box with a grey frame (about 110 px inside, 4 rows high), filled blue from the left, as the
/// full window draws its level bars: the top row of its frame, the columns of the frame's top
/// edge, and the filled pixels and inner width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarBox {
    pub top: u32,
    pub x0: u32,
    pub x1: u32,
    pub filled: u32,
    pub len: u32,
}

/// Every such box in the picture, top to bottom; one whose inside shows anything but fill and
/// empty (the cursor over it) is none. Two ways the game draws them: a grey frame (#adadad) with
/// blue fill (#527bce) and white empty, in every window seen up to 2026-11-16, and a light frame
/// (#f7ffff) with pale blue fill (#b5c6de) and empty #f7fff7 in the same places, in every window
/// of Helly's clients (install c84894c6, 18. to 23.10.2026, at 100 % and 130 %): his level bars
/// were never read, so no level-up had a bar, a dead character with HP 1 was never told by the
/// bar's death penalty, and with the battle log out of view he was "Spiel nicht sichtbar" again
/// and again.
pub fn bar_boxes(img: &Rgba) -> Vec<BarBox> {
    let grey = |p: [u8; 4]| (100..=215).contains(&p[0]) && p[0].abs_diff(p[2]) < 25 && p[0].abs_diff(p[1]) < 25;
    let fill = |p: [u8; 4]| p[2] as u16 > p[0] as u16 + 50 && p[2] > 120;
    let empty = |p: [u8; 4]| p[0].min(p[1]).min(p[2]) > 225;
    // Helly's style: colours within a few steps (pictures undone from the game's UI scaling move
    // by up to 3); the frame and the empty inside differ by 8 in blue, the window's white
    // (#ffffff) by 8 in red, the window's grey (#e7e7ef) by 16.
    let near = |p: [u8; 4], c: [u8; 3]| p[0].abs_diff(c[0]) <= 4 && p[1].abs_diff(c[1]) <= 4 && p[2].abs_diff(c[2]) <= 4;
    let light = |p: [u8; 4]| near(p, [0xf7, 0xff, 0xff]);
    let pale_fill = |p: [u8; 4]| near(p, [0xb5, 0xc6, 0xde]);
    let pale_empty = |p: [u8; 4]| near(p, [0xf7, 0xff, 0xf7]);
    type Is<'a> = &'a dyn Fn([u8; 4]) -> bool;
    let styles: [(Is, Is, Is); 2] = [(&grey, &fill, &empty), (&light, &pale_fill, &pale_empty)];
    let mut out = Vec::new();
    let mut y = 0;
    while y + 5 < img.h {
        // A frame's top edge at least 80 px long, the same below 5 rows further down.
        let mut found = None;
        for &(frame, fill, empty) in &styles {
            let mut x = 0;
            while x < img.w {
                let start = x;
                while x < img.w && frame(img.px(x, y)) {
                    x += 1;
                }
                if x - start >= 80 && (start..x).all(|xx| frame(img.px(xx, y + 5))) {
                    found = Some((start, x, fill, empty));
                    break;
                }
                x += 1;
            }
            if found.is_some() {
                break;
            }
        }
        let Some((x0, x1, fill, empty)) = found else {
            y += 1;
            continue;
        };
        let mid = y + 2;
        let inner: Vec<[u8; 4]> = (x0 + 1..x1 - 1).map(|xx| img.px(xx, mid)).collect();
        if inner.iter().all(|&p| fill(p) || empty(p)) {
            let filled = inner.iter().take_while(|&&p| fill(p)).count() as u32;
            out.push(BarBox { top: y, x0, x1, filled, len: inner.len() as u32 });
        }
        y += 6;
    }
    out
}

/// Where the base bar's frame stands from the pen and cell top of the base label (`BASE_LABELS`,
/// `uifont::find_small`): 68 columns right and 5 rows down in every window seen (the user's, a
/// friend's, Jaypee's and the German one, 2026-10-17); the job bar's frame `JOB_BELOW` rows under
/// it, in the same columns.
const BAR_FROM_LABEL: (i32, i32) = (68, 5);
const JOB_BELOW: u32 = 12;

/// The base and job level bars of the full window, from its pixels: the box on the row of the
/// base label (`BAR_FROM_LABEL`) and the box of the same columns below it, (filled pixels, inner
/// width) of each, the base bar first. The job bar alone, or anything else, is never taken for
/// the base bar: with the base label or its box out of sight (the hotkey bar, the cursor over the
/// box) nothing; with the job box out of sight the base bar alone. Before, the first box from the
/// top counted as the base bar: OnlySage's job bar at 75 % read as his base bar at 20 % once on
/// 2026-10-16, and the jump up and back counted more than a whole level (21.7 million EXP by
/// 00:41, the battle log 145,000).
pub fn level_bars(img: &Rgba) -> Vec<(u32, u32)> {
    let Some((_, (pen, top))) = base_label(img) else { return Vec::new() };
    let boxes = bar_boxes(img);
    let on_row = |b: &&BarBox| (b.x0 as i32 - pen - BAR_FROM_LABEL.0).abs() <= 3 && (b.top as i32 - top - BAR_FROM_LABEL.1).abs() <= 1;
    let Some(base) = boxes.iter().find(on_row) else { return Vec::new() };
    let job = boxes.iter().find(|j| (j.x0, j.x1) == (base.x0, base.x1) && j.top.abs_diff(base.top + JOB_BELOW) <= 1);
    std::iter::once(base).chain(job).map(|b| (b.filled, b.len)).collect()
}

/// Columns and rows of a level bar's box with its frame (`BarBox`: 110 px inside, 6 rows).
const BOX_SIZE: (i32, i32) = (112, 6);

/// Whether the full window leaves the base bar out: at the highest base level the game draws no
/// box on the level row, and no EXP comes any more. Khabib_Normagomedov and -Sandra- at "Base
/// Lv. 70 / Job Lv. 70" on 2026-10-20: both rows plain window colour where the boxes stand,
/// their battle logs only "You got …" for hours of hunting. Only where the label is to be seen
/// and the whole place of the box (a few pixels around it too) shows one light colour; the
/// cursor, the hotkey bar or a box there is no such answer.
pub fn base_bar_left_out(img: &Rgba) -> bool {
    let Some((_, (pen, top))) = base_label(img) else { return false };
    let (x0, y0) = (pen + BAR_FROM_LABEL.0, top + BAR_FROM_LABEL.1);
    let at = |x: i32, y: i32| (x >= 0 && y >= 0 && x < img.w as i32 && y < img.h as i32).then(|| img.px(x as u32, y as u32));
    let Some(plain) = at(x0, y0).filter(|p| p[..3].iter().all(|&c| c >= 200)) else { return false };
    (y0 - 2..y0 + BOX_SIZE.1 + 2).all(|y| (x0 - 4..x0 + BOX_SIZE.0 + 4).all(|x| at(x, y) == Some(plain)))
}

/// The base label of the full window's level row (`BASE_LABELS`) where the pixels show it: the
/// label and its pen and cell top.
fn base_label(img: &Rgba) -> Option<(&'static str, (i32, i32))> {
    let (w, h) = (img.w as i32, img.h as i32);
    BASE_LABELS.iter().find_map(|l| crate::uifont::find_small(img, l, (0, w), (0, h), &crate::uifont::is_black).map(|at| (*l, at)))
}

/// "Weight: 594 / 2900 Zeny: 29,855": the weight and the most the character can carry.
fn weight(row: &str) -> Option<(u32, u32)> {
    let low = row.to_ascii_lowercase();
    let at = low.find("ght")?;
    // Up to "Zeny"; the slash between the numbers may be lost ("VVeight: 3712 5800 zeny: …").
    let end = low.find("zeny").filter(|&e| e > at).unwrap_or(row.len());
    let words: Vec<&str> = row[at + 3..end].split(|c: char| c.is_whitespace() || c == '/' || c == ':').filter(|w| !w.is_empty()).collect();
    let [a, b] = words[..] else { return None };
    let (cur, max) = (number(a)?, number(b)?);
    (max > 0 && cur <= 2 * max).then_some((cur, max))
}

/// Where the full window draws the character's name, from the pen and cell top of its title
/// "Basic Information": 7 columns left, and 20 rows down on the user's client (werte_0_102340.png:
/// the title's "B" at x 17, the name's first glyph at x 10, their capitals from rows 3 and 23) but
/// 19 on every other client seen (the name reports of 2026-10-16: "Jaypee" at 1920x1080, "Daemn"
/// and ".Vaer" at 1600x900, and "Raging" of basicinfo_full.png; not the descenders, "Daemn" has
/// none), and 21 for a step the other way. The name is read at each of these cell tops, exactly;
/// it counts only when they give one name, two different reads give none.
const NAME_FROM_TITLE: (i32, [i32; 3]) = (-7, [19, 20, 21]);

/// The darkest the client's fade may have made the window's light inside and still be undone
/// ([`undim`]): below it the bars' colours and the black letters come too close.
const DIM_MIN: u8 = 40;

/// The window as it looks without the fade the client lays over the whole picture around a
/// teleport (autohunt teleports all the time): every colour times the same factor, the black
/// letters still pure black, the window's white (255) a grey of 75 to 170 (Holycashcow and
/// OnlyAutoHunt at 02:29 and -Sandra- at 01:56 on 2026-10-17, saved because no HP and SP read).
/// The bars' blue then counts as black ink and the title bar is not found, so a dimmed window
/// gave no values. The fade's factor is the picture's commonest colour, a plain grey that stands
/// for the white; a picture without such a grey (no fade, or another window over most of it) is
/// left as it is.
pub fn undim(img: &Rgba) -> std::borrow::Cow<'_, Rgba> {
    let mut counts = std::collections::HashMap::<[u8; 3], u32>::new();
    for p in img.data.chunks_exact(4) {
        *counts.entry([p[0], p[1], p[2]]).or_default() += 1;
    }
    let Some((grey, n)) = counts.into_iter().max_by_key(|&(_, n)| n) else { return std::borrow::Cow::Borrowed(img) };
    let plain = grey[0] == grey[1] && grey[1] == grey[2];
    if !plain || !(DIM_MIN..250).contains(&grey[0]) || (n as u64) * 4 < img.w as u64 * img.h as u64 {
        return std::borrow::Cow::Borrowed(img);
    }
    let factor = 255.0 / grey[0] as f32;
    let mut out = img.clone();
    for p in out.data.chunks_exact_mut(4) {
        for c in &mut p[..3] {
            *c = (*c as f32 * factor).round().min(255.0) as u8;
        }
    }
    std::borrow::Cow::Owned(out)
}

/// The pen and cell top of the full window's title in the client's language ([`TITLES`], the
/// window font): every row of the window stands at the same place from it in each language.
pub fn title_at(img: &Rgba) -> Option<(i32, i32)> {
    let (w, h) = (img.w as i32, img.h as i32);
    TITLES.iter().find_map(|t| crate::uifont::find(img, t, (0, w), (0, h), &crate::uifont::is_black))
}

/// The character's name from the window's pixels, as the client draws it in its window font
/// (black Tahoma 12, `uifont`), for a window that OCR read as the full one (`short` false) or
/// the short one: in the full window the row under the title, found from the title (`uifont::find`)
/// and read glyph by glyph from its pen at the cell tops of `NAME_FROM_TITLE` (`uifont::read_name`);
/// in the short one the title bar, read after the round button at its left end
/// (`uifont::read_name_line`). `None` when the window is not to be found in the pixels (a tooltip
/// over the title, a window drawn otherwise), the caller then has OCR's name only; `Some(None)`
/// when it is found but its name reads as nothing (the cursor over it, a letter no name has, two
/// letters drawn alike, two names at two cell tops): no name, and no guess.
pub fn pixel_name(img: &Rgba, short: bool) -> Option<Option<String>> {
    let w = img.w as i32;
    let ink = &crate::uifont::is_black;
    if !short {
        // The title in the client's language; the name stands at the same place under each.
        let (pen, top) = anchor(img)?;
        let mut reads: Vec<String> = NAME_FROM_TITLE.1.iter().filter_map(|dy| crate::uifont::read_name(img, pen + NAME_FROM_TITLE.0, top + dy, w, ink)).collect();
        reads.dedup();
        return Some(match reads.as_slice() {
            [name] => Some(name.clone()),
            _ => None,
        });
    }
    // The ring of the left button (its window origin is `FROM_BUTTON` from it): the name starts
    // after it, its cell top a few rows above the ring's top.
    let (rx, ry) = short_ring(img)?;
    // Only the title bar itself: the reader wants the row above the letters' cell blank, and
    // that is the game's world behind the window. In a dark dungeon it is black, black is ink,
    // and no name read: HolyMorningStar in Clock Tower B1F and -Sandra- on 16./17.12.2026 waited
    // up to 7 minutes for their names after a loading screen, until something lighter stood there.
    let mut bar = img.clone();
    for y in 0..(ry + SHORT_BAR_TOP).clamp(0, img.h as i32) as u32 {
        for x in 0..img.w {
            let i = ((y * img.w + x) * 4) as usize;
            bar.data[i..i + 3].fill(255);
        }
    }
    Some(crate::uifont::read_name_line(&bar, (rx + 12, w), (ry - 6, ry + 3), ink).map(|r| r.0))
}

/// The short window's title bar starts this many rows below the ring of its left button.
const SHORT_BAR_TOP: i32 = -4;
/// The pen and the cell top of the name in the short window, from the ring of its left button
/// (`basicinfo_short_exact.png`, HolyMorningStar's window of 17.12.2026).
const SHORT_NAME_PEN: (i32, i32) = (14, -4);

/// The top left of the ring of the button at the left end of the title bar.
fn short_ring(img: &Rgba) -> Option<(i32, i32)> {
    let (ox, oy) = windows(img).into_iter().next()?;
    Some((ox - FROM_BUTTON.0, oy - FROM_BUTTON.1))
}

/// How many letters at the start of the title may be covered for [`anchor`] to find it by the
/// rest (at least one of its first word stays, so "Item Information" is never this window).
const TITLE_COVERED: usize = 4;
/// The label of the level row ("Base Lv.") from the pen and cell top of the title: how far its
/// pen may be off, and its cell top, rows from and to.
const BASE_FROM_TITLE: (i32, (i32, i32)) = (4, (80, 90));

/// The pen and cell top of the full window's title, as [`title_at`], and also where another
/// window of the game covers its first letters ([`TITLE_COVERED`]): found by the rest of it, where
/// the level row stands at its place below. What stands in the window is then read as always.
fn anchor(img: &Rgba) -> Option<(i32, i32)> {
    title_at(img).or_else(|| {
        let (_, (base_pen, base_top)) = base_label(img)?;
        let tops = (base_top - BASE_FROM_TITLE.1 .1, base_top - BASE_FROM_TITLE.1 .0 + 1);
        TITLES.iter().find_map(|t| {
            let first = t.chars().take_while(|c| *c != ' ').count();
            (1..=TITLE_COVERED.min(first - 1)).find_map(|n| {
                let cut = t.char_indices().nth(n)?.0;
                let gone = crate::uifont::width(&t[..cut])?;
                let pens = (base_pen - BASE_FROM_TITLE.0 + gone, base_pen + BASE_FROM_TITLE.0 + gone + 1);
                crate::uifont::find(img, &t[cut..], pens, tops, &crate::uifont::is_black).map(|(pen, top)| (pen - gone, top))
            })
        })
    })
}

/// The least of a name that has to be in sight for [`covered_names`]: this many characters, and
/// half of them.
const SHOWN_LEAST: usize = 4;
/// Rows of the name's 14 that a column of something else fills where a window's side stands.
const COVER_EDGE: i32 = 10;

/// Which of `names` (the player's characters) the window shows where something covers a part of
/// the name's row, so that it does not read as a whole: another window of the game over its first
/// letters, the cursor on it. The covered columns show colours the window itself has not (its
/// inside is white, its title bar light blue, its letters black); in the free columns beside them
/// every pixel has to be the name's, drawn at its own place in the window (but for the inside of
/// the window that lies over it), with at least [`SHOWN_LEAST`] characters and half of the name
/// in sight. Every name that fits what is in sight comes back, a longer one with less than half
/// of it too ("-San" of "-Sandra-" may as well be "-Sanglrar"): the caller tells them apart. I-Sell-to-Vendor stood without
/// a name from 08:24 to 13:00 on 17.12.2026: back from the login with the inventory over its "I",
/// the rest to be seen all the time. A name not among `names` is never made up from its rest.
pub fn covered_names(img: &Rgba, short: bool, names: &[String]) -> Vec<String> {
    let ink = &crate::uifont::is_black;
    // Where the name's pen and cell top may be, the rows to look for a cover in (from the cell
    // top), and the least light of the window's own ground.
    let (places, rows, ground): (Vec<(i32, i32)>, (i32, i32), u8) = if short {
        let Some((rx, ry)) = short_ring(img) else { return Vec::new() };
        // Not the bar's top edge, a darker line.
        (vec![(rx + SHORT_NAME_PEN.0, ry + SHORT_NAME_PEN.1)], (1, crate::uifont::CELL as i32), 0x90)
    } else {
        let Some((pen, top)) = anchor(img) else { return Vec::new() };
        (NAME_FROM_TITLE.1.iter().map(|dy| (pen + NAME_FROM_TITLE.0, top + dy)).collect(), (0, crate::uifont::CELL as i32), 250)
    };
    let mut out: Vec<String> = Vec::new();
    let mut enough = false;
    for (pen, top) in places {
        if top < 0 || top + rows.1 > img.h as i32 {
            continue;
        }
        // The free runs of columns, each with whether the cover before it has an upright edge
        // (a window's side, not the cursor's outline).
        let mut runs: Vec<((i32, i32), bool)> = Vec::new();
        let (mut open, mut edge) = (None, false);
        for x in 0..=img.w as i32 {
            let (mut cover, mut solid) = (x == img.w as i32, 0);
            if !cover {
                for y in top + rows.0..top + rows.1 {
                    let p = img.px(x as u32, y as u32);
                    let black = crate::uifont::is_black(p);
                    let other = !black && p[..3].iter().any(|&c| c < ground);
                    cover |= other;
                    solid += (other || black) as i32;
                }
            }
            match (cover, open) {
                (false, None) => open = Some(x),
                (true, Some(from)) => {
                    runs.push(((from, x), std::mem::take(&mut edge)));
                    open = None;
                }
                _ => {}
            }
            edge |= cover && solid >= COVER_EDGE;
        }
        for n in names {
            let shown: Vec<Option<usize>> = runs.iter().map(|(run, _)| crate::uifont::shown_part(img, pen, top, n, *run, ink)).collect();
            let sum: usize = shown.iter().flatten().sum();
            if sum < SHOWN_LEAST || out.contains(n) {
                continue;
            }
            // Free columns that show something else speak against the name, unless they are the
            // inside of the window that covers it: its side stands between them and the name.
            let apart = |i: usize, j: usize| runs[i.min(j) + 1..=i.max(j)].iter().any(|r| r.1);
            let against = (0..runs.len()).any(|i| shown[i].is_none() && (0..runs.len()).any(|j| shown[j].is_some_and(|s| s > 0) && !apart(i, j)));
            if !against {
                out.push(n.clone());
                enough |= sum * 2 >= n.chars().count();
            }
        }
    }
    if !enough {
        out.clear();
    }
    out
}

/// The full window's level and values from its pixels with no name, where OCR does not make the
/// window out (its title covered): for [`covered_names`].
pub fn read_unnamed(img: &Rgba) -> Option<Basic> {
    let values = pixel_values(img)?;
    let level = pixel_level(img)??;
    Some(Basic { name: String::new(), level: Some(level), hp: values.hp, sp: values.sp, weight: values.weight, exp: None, short: false })
}

/// Rows of the full window, from the cell top of its title, between its title bar (its lower edge
/// at 16) and the class row (its ink from 35 on the clients that draw a row higher, 36 on the
/// user's): where the name's ink stands (22 to 31 on the user's client, a row higher on others).
const NAME_BAND: (i32, i32) = (18, 33);
/// Columns of the name's place in the full window, from the pen of its title: the name starts 7
/// left of it, the window's light inside ends some 200 right of it.
const NAME_COLS: (i32, i32) = (-10, 195);
/// The short window's title bar from the top left of the ring of its left button: the name's ink
/// stands in rows 2 to 11 from x 16 (`basicinfo_short_exact.png`, the ring at 4, 4), the button at
/// the bar's right end some 200 further.
const SHORT_NAME_ROWS: (i32, i32) = (-3, 9);
const SHORT_NAME_COLS: (i32, i32) = (12, 182);

/// Whether the window shows the place of the character's name and the game drew nothing there:
/// a name made of characters the game draws as nothing (see `names::blank_header`). In the full
/// window the rows between the title bar and the class row, in the short one its title bar right
/// of the button, each of their pixels light (the window's white, the bar's blue) and none of
/// them ink. Anything over the place (the cursor, a tooltip, another window) or a name in it is
/// no blank name. False where the window is not to be found in the pixels: the full one by its
/// title, the short one by its level row with the class under its title bar (other windows of the
/// classic look have an empty title bar too, the RODEX mail window for one).
pub fn blank_name(img: &Rgba, short: bool) -> bool {
    let (cols, rows, light): ((i32, i32), (i32, i32), u8) = if short {
        if pixel_class(img, true).flatten().is_none() {
            return false;
        }
        let Some((ox, oy)) = windows(img).into_iter().next() else { return false };
        let (rx, ry) = (ox - FROM_BUTTON.0, oy - FROM_BUTTON.1);
        ((rx + SHORT_NAME_COLS.0, rx + SHORT_NAME_COLS.1), (ry + SHORT_NAME_ROWS.0, ry + SHORT_NAME_ROWS.1), 0x90)
    } else {
        let Some((pen, top)) = title_at(img) else { return false };
        ((pen + NAME_COLS.0, pen + NAME_COLS.1), (top + NAME_BAND.0, top + NAME_BAND.1), 200)
    };
    if cols.0 < 0 || rows.0 < 0 || cols.1 >= img.w as i32 || rows.1 >= img.h as i32 {
        return false;
    }
    (rows.0..=rows.1).all(|y| {
        (cols.0..=cols.1).all(|x| {
            let p = img.px(x as u32, y as u32);
            !crate::uifont::is_black(p) && p[..3].iter().all(|&c| c >= light)
        })
    })
}

/// The base level of the full window from its pixels: the digits after the label of its level
/// row ([`BASE_LABELS`] in the window's small font, Arial 11, found with every column matching,
/// `uifont::find_small`), read glyph by glyph (`uifont::read_small`) up to the bar beside them.
/// OCR misreads that row ("Base 14/.64" for "Base Lv. 64"); the pixels give the level exactly.
/// `None` when the label is not to be seen (another window over the row, the user's hotkey bar
/// over the lower half of the window); `Some(None)` when it is but what follows is no level (the
/// cursor over the digits).
pub fn pixel_level(img: &Rgba) -> Option<Option<u32>> {
    let w = img.w as i32;
    let ink = &crate::uifont::is_black;
    let (label, (pen, top)) = base_label(img)?;
    // The digits' ink starts at their pen ("0" to "9" alike).
    let end = pen + crate::uifont::width_small(label)?;
    let Some(gap) = crate::uifont::ink_columns(img, top, end, end + LEVEL_GAP, ink).iter().position(|&c| c != 0) else { return Some(None) };
    let digits = crate::uifont::read_small(img, end + gap as i32, top, w, ink);
    Some(digits.filter(|d| d.chars().all(|c| c.is_ascii_digit())).and_then(|d| d.parse().ok()).filter(|l| (1..=999).contains(l)))
}

/// Where the full window draws the character's class, the row under the name, from the pen and
/// cell top of its title: the cell top 33 rows down on the user's client ("Priest" under
/// "ThisIsAFK!", the name at 20) and 34 on the others seen (Jaypee's "Wizard" under a name at 19,
/// the German I-Farm-Everything's "Monk"), one more each way for a step; read from 12 columns
/// left of the title's pen (the name's starts 7 left of it, a "P" one more) across the window.
const CLASS_FROM_TITLE: (i32, [i32; 4]) = (-12, [32, 33, 34, 35]);
const CLASS_COLS: i32 = 190;
/// The short window's level row ("Lv.66 / Priest / Lv.67 / Exp. 90.2 %", Arial 11) from the top
/// left of the ring of its left button: 3 columns right of it, its cell top 16 rows down
/// (`basicinfo_short_exact.png`), read from a little left of it with a few rows of slack.
const SHORT_ROW_X: i32 = -2;
const SHORT_ROW_TOPS: (i32, i32) = (13, 20);

/// The short window's level row from its pixels, in its parts ("Lv.70", "Priest", "Lv.70",
/// "Exp. 27.2 %"): `None` when the window is not to be found in the pixels, `Some(None)` when it
/// is but its row does not read as one.
fn short_row(img: &Rgba) -> Option<Option<Vec<String>>> {
    let (ox, oy) = windows(img).into_iter().next()?;
    let (rx, ry) = (ox - FROM_BUTTON.0, oy - FROM_BUTTON.1);
    let row = crate::uifont::read_small_line(img, (rx + SHORT_ROW_X, img.w as i32), (ry + SHORT_ROW_TOPS.0, ry + SHORT_ROW_TOPS.1), &crate::uifont::is_black);
    Some(row.and_then(|(text, _, _)| {
        let parts: Vec<String> = text.split(" / ").map(str::to_string).collect();
        (level_row(&text) && parts.len() >= 3).then_some(parts)
    }))
}

/// Whether the window stands at `at` in `frame` (its top left, as the engine remembers it and
/// reads it from) and reads there in the pixels: the full window's title or the short one's
/// level row. No lobby, loading screen or fade of the client shows it readable, so a picture
/// with it is the game, whatever else it lacks: a character dead in a dark map of the classic
/// look shows neither the autohunt toggles nor any part of the Zero HUD, and the death darkens
/// the picture further (Zanstealzu in Pyramid 4F on 16.11.2026, "HP 1 / 3867" in this window,
/// counted as out of the game twice on 15.11.2026 instead of dead).
pub fn shown_at(frame: &Rgba, at: (i32, i32)) -> bool {
    let crop = frame.crop(at.0, at.1, SIZE.0, SIZE.1);
    let px = undim(&crop);
    title_at(&px).is_some() || matches!(pixel_short_level(&px), Some(Some(_)))
}

/// The base level of the short window from its pixels: the first part of its level row
/// ("Lv.70 / Priest / …", [`short_row`]), digits only after the level word. OCR reads that row's
/// "0" as "C" (see [`level`]); the pixels give the level exactly. `None` when the window is not
/// to be found in the pixels, `Some(None)` when it is but no level reads.
pub fn pixel_short_level(img: &Rgba) -> Option<Option<u32>> {
    Some(short_row(img)?.and_then(|parts| {
        let word = LEVEL_WORDS.iter().find(|w| parts[0].starts_with(*w))?;
        let digits = parts[0][word.len()..].strip_prefix('.')?;
        (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())).then(|| digits.parse().ok()).flatten().filter(|l| (1..=999).contains(l))
    }))
}

/// The character's class (`classes`, the English name of it) from the window's pixels: in the
/// full window the row under the name (Tahoma 12 as the name, `uifont::read_name_line`), in the
/// short one the second part of the level row ("Lv.66 / Priest / …", Arial 11). The full
/// window's row is read at each cell top of [`CLASS_FROM_TITLE`] with the name wiped out (the "y"
/// of "OnlyAutoHunt" reaches into the top row of "Sage"'s cell); it counts only when one of them
/// reads the same, and only as a class of the game spelled
/// exactly as the client writes it in one of its languages. `None` when the window is not to be
/// found in the pixels; `Some(None)` when it is, but no class reads (the cursor over the row, a
/// script the window font lacks).
pub fn pixel_class(img: &Rgba, short: bool) -> Option<Option<&'static str>> {
    let ink = &crate::uifont::is_black;
    if short {
        return Some(short_row(img)?.and_then(|parts| crate::classes::canonical(&parts[1])));
    }
    let (pen, top) = anchor(img)?;
    // The name wiped glyph by glyph where it reads: its descenders reach into the class row's
    // top (the "y" of "OnlyAutoHunt" over "Sage").
    let mut clean = img.clone();
    for dy in NAME_FROM_TITLE.1 {
        if let Some(name) = crate::uifont::read_name(img, pen + NAME_FROM_TITLE.0, top + dy, img.w as i32, ink) {
            crate::uifont::paint(&mut clean, pen + NAME_FROM_TITLE.0, top + dy, &name, [255, 255, 255, 255]);
        }
    }
    let cols = (pen + CLASS_FROM_TITLE.0, (pen + CLASS_COLS).min(img.w as i32));
    let mut reads: Vec<String> = CLASS_FROM_TITLE.1.iter().filter_map(|dy| crate::uifont::read_name_line(&clean, cols, (top + dy, top + dy + 1), ink).map(|r| r.0)).collect();
    reads.sort();
    reads.dedup();
    Some(match reads.as_slice() {
        [one] => crate::classes::canonical(one),
        _ => None,
    })
}

/// The HP and SP rows and the weight row of the full window, from the pen and cell top of its title
/// ([`title_at`]), as OnlySage's window of 2026-10-17 00:52 draws them (`werte_4_005220.png`:
/// title pen 17, cell top 0): the cell tops of the numbers inside the HP and the SP bar (Arial 10,
/// `uifont::read_bar_line`) and their columns inside the bar (x 39 to 165; the bar's right end
/// has black pixels from x 166 on, the label "HP" ends at x 28); the cell tops of the
/// percentages right of the bars (Arial 11) and their columns (x 170 to 216, the window ends at
/// 218); the cell top of the weight row (Arial 11, right-aligned, "Weight: 894 / 5000 Zeny:
/// 346,211" from x 45) and its columns.
const BAR_CELLS: [i32; 2] = [51, 66];
const BAR_COLS: (i32, i32) = (22, 149);
const PERCENT_CELLS: [i32; 2] = [50, 65];
const PERCENT_COLS: (i32, i32) = (153, 200);
const WEIGHT_CELL: i32 = 116;
const WEIGHT_COLS: (i32, i32) = (-13, 200);
/// The cell tops tried around each of those: other clients draw the window's rows a row higher
/// than the user's (see `NAME_FROM_TITLE`), and one lower for a step the other way.
const ROW_SLACK: (i32, i32) = (-1, 2);
/// Blank columns that part two words of those rows. The client sets "/" two spaces from the
/// numbers in the bars (7 blank columns), which `uifont`'s decode never takes (one space at most),
/// so each word is read on its own; inside a number the widest gap is 3 ("11"), one space makes 4.
const WORD_GAP: usize = 5;

/// What stands for a word of a row that does not read exactly (see [`row_words`]): a character
/// none of the window's fonts has.
const UNREAD: char = char::REPLACEMENT_CHARACTER;

/// The ink of the weight row: black, and the pure red (255, 0, 0) the client paints "Weight: 4932
/// / 5500" in once the character carries too much (I-Farm-Everything on 2026-10-17 02:09 at 90 %,
/// the Zeny beside it black). Read in black only, a full character's weight was "verdeckt".
fn weight_ink(p: [u8; 4]) -> bool {
    crate::uifont::is_black(p) || (p[0] > 200 && p[1] < 60 && p[2] < 60)
}

/// The words of a row of the window in one of its fonts (`read`, a `uifont` line reader in that
/// font), from `cols` at the cell tops `tops`, left to right: each read on its own (see
/// [`WORD_GAP`]), `None` for one that does not read exactly (a cursor, a tooltip or a chat
/// window's edge over it).
fn row_words(img: &Rgba, cols: (i32, i32), tops: (i32, i32), cell: i32, read: fn(&Rgba, (i32, i32), (i32, i32), &dyn Fn([u8; 4]) -> bool) -> Option<(String, i32, i32)>, ink: &dyn Fn([u8; 4]) -> bool) -> Vec<Option<String>> {
    let inked: Vec<bool> = (cols.0..cols.1)
        .map(|x| (tops.0..tops.1 + cell).any(|y| x >= 0 && y >= 0 && (x as u32) < img.w && (y as u32) < img.h && ink(img.px(x as u32, y as u32))))
        .collect();
    let mut words = Vec::new();
    let mut i = 0;
    while i < inked.len() {
        if !inked[i] {
            i += 1;
            continue;
        }
        let (start, mut end, mut j) = (i, i + 1, i + 1);
        while j < inked.len() && j - end < WORD_GAP {
            if inked[j] {
                end = j + 1;
            }
            j += 1;
        }
        // The word's last glyph needs its whole advance inside the range (a "1" ends 2 columns
        // before it): up to the next word's gap, which is blank.
        let (x0, x1) = (cols.0 + start as i32, cols.0 + end as i32);
        words.push(read(img, (x0 - 1, (x1 + WORD_GAP as i32 - 1).min(cols.1)), tops, ink).map(|r| r.0));
        i = j;
    }
    words
}

/// A row whose words all read exactly ([`row_words`]), joined by one space; `None` else.
fn row_text(words: Vec<Option<String>>) -> Option<String> {
    let words: Vec<String> = words.into_iter().collect::<Option<_>>()?;
    (!words.is_empty()).then(|| words.join(" "))
}

/// What the full window shows of HP, SP and weight in its pixels ([`pixel_values`]), each `None`
/// where its row does not read exactly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Values {
    pub hp: Option<Vital>,
    pub sp: Option<Vital>,
    pub weight: Option<(u32, u32)>,
    /// The game's hotkey bar lies over the window ([`bar_over`]).
    pub bar_over: bool,
}

/// HP, SP and weight of the full window from its pixels, read glyph by glyph: the numbers inside
/// each bar ("823 / 1980", Arial 10) with the percentage right of it ("41%", Arial 11) agreeing
/// with them (the game drops the fraction), and the two numbers of the weight row ("Weight: 894 /
/// 5000 Zeny: 346,211", Arial 11, red when the character carries too much). Windows OCR gets them wrong or not at all most of the time:
/// of the 85 windows the user's clients saved up to 2026-10-17 because OCR lost HP or SP, 60 had
/// no HP ("823" without the rest, "ggg ggg" for "999 / 999", the percentage lost), and OCR read
/// the weight's maximum 5800 as "15800" (the slash a "1") or lost the slash ("1721 ! 5800"). The
/// pixels gave all three in all 87 full windows saved by then (`examples/nameprobe`), the same
/// numbers as OCR wherever it had them, but for those two "15800".
/// A row that does not read exactly (the mouse cursor over it, the hotkey bar or another window
/// over it) is `None` on its own; the label and the Zeny of the weight row may be covered (a chat
/// window's message box over the Zeny, the cursor left of the label), its numbers not. `None`
/// when the title is not to be seen.
pub fn pixel_values(img: &Rgba) -> Option<Values> {
    let (pen, top) = anchor(img)?;
    let tops = |cell: i32| (top + cell + ROW_SLACK.0, top + cell + ROW_SLACK.1);
    let black = &crate::uifont::is_black;
    let bar = |i: usize| {
        let numbers = row_text(row_words(img, (pen + BAR_COLS.0, pen + BAR_COLS.1), tops(BAR_CELLS[i]), 13, crate::uifont::read_bar_line, black))?;
        let percent = row_text(row_words(img, (pen + PERCENT_COLS.0, pen + PERCENT_COLS.1), tops(PERCENT_CELLS[i]), 14, crate::uifont::read_small_line, black));
        bar_vital(&numbers, percent.as_deref())
    };
    let words = row_words(img, (pen + WEIGHT_COLS.0, pen + WEIGHT_COLS.1), tops(WEIGHT_CELL), 14, crate::uifont::read_small_line, &weight_ink);
    let weight: Vec<String> = words.into_iter().map(|w| w.unwrap_or_else(|| UNREAD.to_string())).collect();
    Some(Values { hp: bar(0), sp: bar(1), weight: weight_row(&weight.join(" ")), bar_over: bar_over(img) })
}

/// "823 / 1980" and "41%" as the pixels give them: both numbers, the percentage theirs. The
/// numbers alone where the percentage does not read (`None`: the hotkey bar or another window over
/// the column right of the bars, as on Fiese_Hexe's window of 2026-10-17 01:43, its numbers free):
/// read glyph by glyph they are exact; a percentage that reads and disagrees is no value.
fn bar_vital(numbers: &str, percent: Option<&str>) -> Option<Vital> {
    let (cur, max) = numbers.split_once('/')?;
    let (cur, max): (u32, u32) = (cur.trim().parse().ok()?, max.trim().parse().ok()?);
    if max == 0 || cur > max {
        return None;
    }
    match percent {
        Some(p) => {
            let pct: u32 = p.trim().strip_suffix('%')?.parse().ok()?;
            (cur as u64 * 100 / max as u64 == pct as u64).then_some(Vital { cur, max })
        }
        None => Some(Vital { cur, max }),
    }
}

/// The least maximum weight the game gives: 2,000 for the classes with the least (Novice, Mage),
/// plus 30 for each point of STR. The players' logs up to 2026-10-21 hold maxima from 2,030 to
/// 17,030.
const LEAST_MAX_WEIGHT: u32 = 2000;

/// "Weight: 894 / 5000 Zeny: 346,211" as the pixels give it (a word not read as [`UNREAD`]): the
/// numbers right before and after the slash, whatever the label (the client's language). The
/// second one must not be cut short by something over its last digits: a maximum from 2,000 to
/// 19,999 is whole whatever stands after it (cut short, any maximum under 20,000 is under 2,000),
/// a smaller or larger one only with a word read after it. So the mouse cursor or a button's
/// tooltip over the "Zeny" no longer hides a weight that is free to see: Khabib_Normagomedov's
/// "Zeny:" lost the tail of its "y" to the tooltip "Inventory (I)" under the row on 2026-10-19
/// 01:51, Fiese_Hexe's Zeny lay under the cursor on 2026-10-18 03:04.
fn weight_row(text: &str) -> Option<(u32, u32)> {
    let (before, after) = text.split_once('/')?;
    let cur: u32 = before.split_whitespace().last()?.parse().ok()?;
    let mut after = after.split_whitespace();
    let max: u32 = after.next()?.parse().ok()?;
    let whole = (LEAST_MAX_WEIGHT..10 * LEAST_MAX_WEIGHT).contains(&max) || after.next().is_some_and(|w| !w.contains(UNREAD));
    (whole && max > 0 && cur <= 2 * max).then_some((cur, max))
}

/// Whether the game's hotkey bar (`hotbar`, the skill and item slots) lies over the full window:
/// one of its slot cells in the picture of the window. The user's ThisIsAFK! and
/// I-Farm-Everything on 2026-10-17 had it over the rows from the SP bar down, so their weight was
/// not to be seen with the window open and big.
pub fn bar_over(img: &Rgba) -> bool {
    !crate::hotbar::cells(img).is_empty()
}

/// Reads the window from OCR lines of a picture that holds it; `None` without it. In the full
/// window the first row under the title is the name and the second the job; the short one has
/// the name in its title.
pub fn parse(lines: &[TextLine]) -> Option<Basic> {
    let Some(t) = title(lines) else { return untitled_short(lines) };
    let rows = rows(lines, t);
    if !full_title(t) {
        let lv = rows.first().filter(|r| level_row(&r.1))?;
        let (hp, sp) = rows.get(1).map_or((None, None), |r| short_vitals(&r.1));
        // The base level comes first, the job level after the job.
        let base = lv.1.split('/').next().and_then(level);
        return Some(Basic { name: clean_name(&t.text), level: base, hp, sp, weight: None, exp: exp_share(&lv.1), short: true });
    }
    let name = clean_name(&rows.first()?.1);
    let starts = |r: &&(f32, String), p: &str| squash(&r.1).starts_with(p);
    let find = |p: &str| rows.iter().skip(2).find(|r| starts(r, p)).map(|r| r.1.as_str());
    // OCR often skips the "HP" and "SP" labels: then they are the two rows after the job.
    let base_at = rows.iter().position(|r| starts(&r, "base")).unwrap_or(rows.len());
    let bars: Vec<&str> = rows.iter().take(base_at).skip(2).map(|r| r.1.as_str()).collect();
    let (hp_row, sp_row) = match (find("hp"), find("sp")) {
        (Some(h), Some(s)) => (Some(h), Some(s)),
        _ if bars.len() == 2 => (Some(bars[0]), Some(bars[1])),
        (h, s) => (h, s),
    };
    Some(Basic {
        name,
        level: find("base").and_then(level),
        hp: hp_row.and_then(vital),
        sp: sp_row.and_then(vital),
        // "Weight", also as "Veight" or "Welght".
        weight: rows.iter().find(|r| ["eight", "elght", "zeny"].iter().any(|w| squash(&r.1).contains(w))).and_then(|r| weight(&r.1)),
        exp: None,
        short: false,
    })
}

/// The short window whose title bar shows no name (a name of characters the game draws as
/// nothing, see `blank_name`): its level row with no line above it, which `title` needs. Read as
/// the short window with an empty name; whether the bar is really empty only its pixels tell.
fn untitled_short(lines: &[TextLine]) -> Option<Basic> {
    let row = lines.iter().find(|l| level_row(&l.text))?;
    // Where the title would stand: the rows below it start at the level row.
    let above = TextLine { text: String::new(), x: row.x, y: row.y - 17.0, w: row.w, h: 12.0 };
    let rows = rows(lines, &above);
    let lv = rows.first().filter(|r| level_row(&r.1))?;
    let (hp, sp) = rows.get(1).map_or((None, None), |r| short_vitals(&r.1));
    let base = lv.1.split('/').next().and_then(level);
    Some(Basic { name: String::new(), level: base, hp, sp, weight: None, exp: exp_share(&lv.1), short: true })
}

/// The full window read from its pixels alone: name, level, HP, SP and weight, each exactly, or
/// `None` when any of them is not to be read (the short window, a tooltip or the hotkey bar over a
/// row, the cursor over a number): then OCR reads the window as before. The picture as grabbed
/// (the fade around a teleport is undone here). A name the game drew as nothing ([`blank_name`])
/// is the empty name: the engine gives the character its stand-in.
pub fn read_pixels(img: &Rgba) -> Option<Basic> {
    let px = undim(img);
    let values = pixel_values(&px)?;
    let level = pixel_level(&px)??;
    let name = match pixel_name(&px, false)? {
        Some(name) if crate::names::plausible_exact(&name) => name,
        None if blank_name(&px, false) => String::new(),
        _ => return None,
    };
    Some(Basic { name, level: Some(level), hp: Some(values.hp?), sp: Some(values.sp?), weight: Some(values.weight?), exp: None, short: false })
}

#[cfg(test)]
mod pixel_only_tests {
    use super::*;

    #[test]
    fn the_full_window_alone_from_its_pixels() {
        crate::skip_without_fixtures!();
        let load = |n: &str| crate::imageops::load_png_rgba(&crate::testdata::path().join(n)).unwrap();
        // The short window never: OCR tells it (it shows no weight).
        for file in ["basicinfo_short_exact.png", "basicinfo_short.png"] {
            assert_eq!(read_pixels(&load(file)), None, "{file}");
        }
        // Where it reads, exactly what each pixel reader gives on its own.
        let mut read = 0;
        for file in ["basicinfo_full.png", "basicinfo_full_exact.png", "basicinfo_full_german.png", "basicinfo_full_hotbar.png", "basicinfo_full_jaypee.png", "basicinfo_full_level64.png", "basicinfo_full_maxlevel.png", "basicinfo_full_maxlevel_scaled.png"] {
            let img = load(file);
            let Some(b) = read_pixels(&img) else { continue };
            read += 1;
            let px = undim(&img);
            assert_eq!(Some(Some(b.name.clone())), pixel_name(&px, false), "{file}");
            assert_eq!(Some(b.level), pixel_level(&px), "{file}");
            let v = pixel_values(&px).unwrap();
            assert_eq!((b.hp, b.sp, b.weight, b.short), (v.hp, v.sp, v.weight, false), "{file}");
        }
        assert!(read >= 3, "only {read} full windows read from their pixels alone");
        assert_eq!(read_pixels(&load("basicinfo_full_level64.png")).map(|b| b.level), Some(Some(64)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f32, y: f32, w: f32) -> TextLine {
        TextLine { text: text.into(), x, y, w, h: 11.0 }
    }

    /// The window of a friend's client as Windows OCR splits it: the title, name and job, the
    /// bars in pieces, both levels and the weight row (frame pixels).
    fn window(dx: f32, dy: f32) -> Vec<TextLine> {
        let l = |t: &str, x: f32, y: f32, w: f32| line(t, x + dx, y + dy, w);
        vec![
            l("Inventory", 120.0, 4.0, 60.0),
            l("Basic Information", 22.0, 5.0, 92.0),
            l("Raging", 14.0, 24.0, 38.0),
            l("Priest", 13.0, 38.0, 32.0),
            l("HP", 22.0, 54.0, 14.0),
            l("2979 / 3428", 76.0, 54.0, 60.0),
            l("86%", 176.0, 54.0, 22.0),
            l("SP", 22.0, 68.0, 14.0),
            l("666 / 726", 82.0, 68.0, 50.0),
            l("91%", 176.0, 68.0, 22.0),
            l("Base Lv.60", 22.0, 88.0, 56.0),
            l("Job Lv.61", 22.0, 100.0, 50.0),
            l("Weight: 594 / 2900 Zeny: 29,855", 62.0, 120.0, 160.0),
            // Chat text further down and other windows to the right are not the window.
            l("Magnus received 205 damage.", 10.0, 600.0, 160.0),
            l("Raging : hi", 300.0, 30.0, 60.0),
        ]
    }

    #[test]
    fn reads_the_big_window_anywhere() {
        let want = Basic {
            name: "Raging".into(),
            level: Some(60),
            hp: Some(Vital { cur: 2979, max: 3428 }),
            sp: Some(Vital { cur: 666, max: 726 }),
            weight: Some((594, 2900)),
            exp: None,
            short: false,
        };
        assert_eq!(parse(&window(0.0, 0.0)), Some(want.clone()));
        // Dragged to the middle of the screen.
        assert_eq!(parse(&window(700.0, 380.0)), Some(want));
        // No title, no window (the small HUD line shows "Lv.53 Name").
        assert_eq!(parse(&[line("Lv.53 I-Loot-Everything", 47.0, 5.0, 160.0)]), None);
    }

    /// As Windows OCR read the full window on another friend's PC (black letters only): the "v"
    /// of "Lv" as a quote and a slash, HP without its current value.
    #[test]
    fn reads_the_level_when_ocr_garbles_lv() {
        let lines = vec![
            line("Basic Information", 21.0, 4.0, 93.0),
            line("Jaypee", 14.0, 24.0, 38.0),
            line("Wizard", 13.0, 38.0, 36.0),
            line("2544", 114.0, 56.0, 25.0),
            line("10096", 177.0, 70.0, 28.0),
            line("1261", 76.0, 71.0, 22.0),
            line("1261", 115.0, 71.0, 22.0),
            line("Base L\"/. 61", 21.0, 89.0, 55.0),
            line("Job Lv. 62", 21.0, 101.0, 49.0),
            line("VVeight:", 40.0, 121.0, 36.0),
            line("1078 4430 zeny: 1 1825,218", 80.0, 121.0, 140.0),
        ];
        let b = parse(&lines).unwrap();
        assert_eq!((b.name.as_str(), b.level, b.weight), ("Jaypee", Some(61), Some((1078, 4430))));
        assert_eq!(b.sp, Some(Vital { cur: 1261, max: 1261 }));
        for (row, want) in [("Base L\"/. 61", Some(61)), ("BaseL'/.6O", Some(60)), ("Job L\"/. 62", Some(62)), ("Base Lv.60", Some(60)), ("Base", None), ("Weight 594", None)] {
            assert_eq!(level(row), want, "{row}");
        }
    }

    /// The short window as on the user's PC (exact pixels, OCR lines in frame pixels): the name
    /// in the title between its two round buttons, the menu buttons below it.
    fn short(dx: f32, dy: f32) -> Vec<TextLine> {
        let l = |t: &str, x: f32, y: f32, w: f32| line(t, x + dx, y + dy, w);
        vec![
            l("e ThatIsAFK! e", 4.0, 3.0, 210.0),
            l("Lv.66 / Priest / Lv.67 / Exp. 78.4 %", 6.0, 20.0, 166.0),
            l("HP. 2981 / 2981 | SP. 767 / 767", 6.0, 37.0, 147.0),
            l("BETA", 103.0, 250.0, 20.0),
        ]
    }

    #[test]
    fn reads_the_short_window_anywhere() {
        let want = Basic {
            name: "ThatIsAFK!".into(),
            level: Some(66),
            hp: Some(Vital { cur: 2981, max: 2981 }),
            sp: Some(Vital { cur: 767, max: 767 }),
            weight: None,
            exp: Some(0.784),
            short: true,
        };
        assert_eq!(parse(&short(0.0, 0.0)), Some(want.clone()));
        assert_eq!(parse(&short(812.0, 433.0)), Some(want));
        // As another OCR reads it: "Ly", a slash glued to a word, the bar as "l".
        let mut w = short(0.0, 0.0);
        w[0].text = "© ThatIsAFK! 2".into();
        w[1].text = "Ly.66 / Priest /Lv.67 /Exp. 76.4 %".into();
        w[2].text = "HP. 2981 / 2961 l SP. 0 / 767".into();
        let b = parse(&w).unwrap();
        assert_eq!((b.name.as_str(), b.level), ("ThatIsAFK!", Some(66)));
        // HP read above its maximum is no reading; SP 0 is.
        assert_eq!((b.hp, b.sp), (None, Some(Vital { cur: 0, max: 767 })));
        // As Windows OCR read it on the user's PC: slashes lost or read as "!".
        w[1].text = "Lv.66 Priest ! Lv.67 Exp. 79.1 %".into();
        w[2].text = "HP. 2981 !2981 SP. 273 1842".into();
        let b = parse(&w).unwrap();
        assert_eq!((b.level, b.hp, b.sp), (Some(66), Some(Vital { cur: 2981, max: 2981 }), Some(Vital { cur: 273, max: 1842 })));
        // From the black letters only, Windows OCR drops the slashes.
        w[1].text = "Lv.66 Priest Lv.67 Exp. 79.4 %".into();
        w[2].text = "HP. 2696 2981 | SP. 842 842".into();
        let b = parse(&w).unwrap();
        assert_eq!((b.level, b.hp, b.sp), (Some(66), Some(Vital { cur: 2696, max: 2981 }), Some(Vital { cur: 842, max: 842 })));
        // Without the level row it is no window (a chat line, a party member).
        assert_eq!(parse(&[line("ThatIsAFK! : hi", 4.0, 3.0, 90.0), line("HP. 2981 / 2981 | SP. 767 / 767", 6.0, 20.0, 147.0)]), None);
    }

    /// The short window of the clients whose level word is not "Lv" (`LEVEL_WORDS`: French "Niv",
    /// Portuguese "Nv.", Turkish "Sv") and whose HP and SP are "PV" and "PM" (French): the same
    /// window, read alike.
    #[test]
    fn reads_the_short_window_in_other_languages() {
        for (row, vitals) in [
            ("Niv.66 / Prêtre / Niv.67 / Exp. 78.4 %", "PV. 2981 / 2981 | PM. 767 / 767"),
            ("Nv.66 / Sacerdote / Nv.67 / Exp. 78.4 %", "HP. 2981 / 2981 | SP. 767 / 767"),
            ("Sv.66 / Rahip / Sv.67 / Exp. 78.4 %", "HP. 2981 / 2981 | SP. 767 / 767"),
            ("Niv.66 Pretre Niv.67 Exp. 78.4 %", "PV. 2981 2981 | PM. 767 767"),
        ] {
            let mut w = short(0.0, 0.0);
            w[1].text = row.into();
            w[2].text = vitals.into();
            let b = parse(&w).unwrap_or_else(|| panic!("{row}"));
            assert_eq!((b.name.as_str(), b.level, b.exp, b.short), ("ThatIsAFK!", Some(66), Some(0.784), true), "{row}");
            assert_eq!((b.hp, b.sp), (Some(Vital { cur: 2981, max: 2981 }), Some(Vital { cur: 767, max: 767 })), "{row}");
        }
    }

    #[test]
    fn ink_keeps_only_the_black_letters() {
        let mut img = Rgba::new(3, 1);
        img.data.copy_from_slice(&[0, 0, 0, 255, 198, 222, 247, 255, 41, 66, 123, 255]);
        let out = ink(&img);
        assert_eq!(out.data, vec![0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn finds_classic_windows_by_their_title_button() {
        crate::skip_without_fixtures!();
        let load = |n: &str| crate::imageops::load_png_rgba(&crate::testdata::path().join(n)).unwrap();
        // The short window at the top left of the user's client (exact pixels) and the full one
        // with the inventory beside it on a friend's (from a compressed screenshot).
        let short = load("basicinfo_short.png");
        assert_eq!(windows(&short), vec![(4 + FROM_BUTTON.0, 4 + FROM_BUTTON.1)]);
        let full = load("basicinfo_full.png");
        // Its base and job bars: 4 of 110 px and 74 of 110 px filled.
        let (x, y) = windows(&full)[0];
        assert_eq!(level_bars(&full.crop(x, y, SIZE.0, SIZE.1)), vec![(4, 110), (74, 110)]);
        assert!(level_bars(&short.crop(-4, -2, SIZE.0, SIZE.1)).is_empty());
        assert_eq!(windows(&full)[..2], [(9 + FROM_BUTTON.0, 5 + FROM_BUTTON.1), (230 + FROM_BUTTON.0, 5 + FROM_BUTTON.1)]);
        // The window read from there holds all its rows; dragged elsewhere it is found there.
        let (x, y) = windows(&short)[0];
        assert!(x <= 0 && y <= 0 && x + SIZE.0 as i32 >= 220 && y + SIZE.1 as i32 >= 60);
        let mut moved = Rgba::new(900, 700);
        for yy in 0..short.h {
            for xx in 0..short.w {
                let (i, j) = (((yy * short.w + xx) * 4) as usize, (((yy + 333) * moved.w + xx + 444) * 4) as usize);
                moved.data[j..j + 4].copy_from_slice(&short.data[i..i + 4]);
            }
        }
        assert_eq!(windows(&moved), vec![(448 + FROM_BUTTON.0, 337 + FROM_BUTTON.1)]);
    }

    /// The name from the window's pixels on the user's client, in the full window and in the short
    /// one (exact pixels, `werte_*.png` of his debug folder): his name, where OCR reads
    /// "This1sAFK!" in all 30 pictures of the folder; then names with umlauts, accents and the
    /// other letters a name may have painted in its place ("Hödr" as a player's on 2026-10-16). A
    /// letter no name has, two letters drawn alike or a stray pixel give no name; a window whose
    /// title the pixels do not show, nothing to go by (OCR's name then).
    #[test]
    fn the_name_reads_from_the_windows_pixels() {
        crate::skip_without_fixtures!();
        let load = |n: &str| crate::imageops::load_png_rgba(&crate::testdata::path().join(n)).unwrap();
        let (full, short) = (load("basicinfo_full_exact.png"), load("basicinfo_short_exact.png"));
        let me = crate::testdata::real("ThatIsAFK!");
        assert_eq!(pixel_name(&full, false), Some(Some(me.clone())));
        assert_eq!(pixel_name(&short, true), Some(Some(me)));
        // The name painted where the client draws it: the full window's name row is white, the
        // short one's title bar a gradient from top to bottom (its colours from a column without
        // text).
        let put = |img: &mut Rgba, x: u32, y: u32, p: [u8; 4]| {
            let i = ((y * img.w + x) * 4) as usize;
            img.data[i..i + 4].copy_from_slice(&p);
        };
        let named = |name: &str| {
            let mut f = full.clone();
            for (x, y) in (8..200).flat_map(|x| (20..34).map(move |y| (x, y))) {
                put(&mut f, x, y, [255, 255, 255, 255]);
            }
            crate::uifont::paint(&mut f, 10, 20, name, [0, 0, 0, 255]).expect(name);
            let mut s = short.clone();
            for (x, y) in (16..150).flat_map(|x| (0..14).map(move |y| (x, y))) {
                let p = short.px(160, y);
                put(&mut s, x, y, p);
            }
            crate::uifont::paint(&mut s, 18, 0, name, [0, 0, 0, 255]).expect(name);
            (f, s)
        };
        for name in ["Hödr", "Ödin", "Jürgen", "Ärger", "Übel", "Straße", "Éowyn", "Señor", "Şükrü", "Łukasz", "Ægir", "~Ölf~", "Zoë", "Hö dr", "Ça_va"] {
            let (f, s) = named(name);
            assert_eq!(pixel_name(&f, false), Some(Some(name.to_string())), "{name}");
            assert_eq!(pixel_name(&s, true), Some(Some(name.to_string())), "{name}");
        }
        for name in ["Мария", "Ðuro", "Đuro", "★Silk"] {
            let (f, s) = named(name);
            assert_eq!((pixel_name(&f, false), pixel_name(&s, true)), (Some(None), Some(None)), "{name}");
        }
        // A pixel three columns after the "r".
        let (mut f, mut s) = named("Hödr");
        let end = crate::uifont::width("Hödr").unwrap() as u32;
        put(&mut f, 10 + end + 3, 26, [0, 0, 0, 255]);
        put(&mut s, 18 + end + 3, 6, [0, 0, 0, 255]);
        assert_eq!((pixel_name(&f, false), pixel_name(&s, true)), (Some(None), Some(None)), "a stray pixel");
        // The title covered: the full window is not to be found in the pixels.
        let mut f = full.clone();
        for (x, y) in (15..40).flat_map(|x| (2..12).map(move |y| (x, y))) {
            put(&mut f, x, y, [250, 250, 225, 255]);
        }
        assert_eq!(pixel_name(&f, false), None);
    }

    /// Zanstealzu dead in Pyramid 4F (classic look, 1920x993, 16.11.2026): nearly black, no
    /// toggles, no Zero HUD, so the lobby checks took it for out of the game; the Basic
    /// Information window at its place (-4, -2) reads, "HP 1 / 3867". At another place it does
    /// not, nor on a title or loading screen, nor in the short windows' pictures at a place
    /// beside their window.
    #[test]
    fn the_window_where_it_stands_tells_the_game_is_on() {
        crate::skip_without_fixtures!();
        let load = |n: &str| crate::imageops::load_png_rgba(&crate::testdata::path().join(n)).unwrap();
        let dead = load("klassisch_tot_dunkel.png");
        assert!(crate::lobby::out_of_game(&dead) && crate::hud::is_loading_screen(&dead), "the picture the lobby checks took for out of the game");
        assert!(shown_at(&dead, (-4, -2)));
        assert_eq!(pixel_values(&undim(&dead.crop(-4, -2, SIZE.0, SIZE.1))).map(|v| v.hp), Some(Some(Vital { cur: 1, max: 3867 })));
        assert!(!shown_at(&dead, (600, 400)));
        for name in ["lobby_title.png", "lobby_loading.png"] {
            let f = load(name);
            for at in [(-4, -2), (0, 0), (4, 4)] {
                assert!(!shown_at(&f, at), "{name} {at:?}");
            }
        }
        let short = load("basicinfo_short.png");
        assert!(shown_at(&short, (-4, -2)));
        assert!(!shown_at(&short, (300, 0)));
    }

    /// The class from the window's pixels: under the name of the full window on the user's
    /// client, a friend's (Jaypee), the German one and the one with the hotkey bar over its lower
    /// half, and in the level row of the short one; "Sage" with the "y" of "OnlyAutoHunt" reaching
    /// down to the row right above it. Painted in other languages, the English name; anything not
    /// a class of the game, none.
    #[test]
    fn the_class_reads_from_the_windows_pixels() {
        crate::skip_without_fixtures!();
        let load = |n: &str| crate::imageops::load_png_rgba(&crate::testdata::path().join(n)).unwrap();
        for (file, class) in [("basicinfo_full_exact.png", "Priest"), ("basicinfo_full_jaypee.png", "Wizard"), ("basicinfo_full_german.png", "Monk"), ("basicinfo_full_level64.png", "Sage"), ("basicinfo_full_hotbar.png", "Priest")] {
            assert_eq!(pixel_class(&load(file), false), Some(Some(class)), "{file}");
        }
        for file in ["basicinfo_short_exact.png", "basicinfo_short.png"] {
            assert_eq!(pixel_class(&load(file), true), Some(Some("Priest")), "{file}");
            assert_eq!(pixel_short_level(&load(file)), Some(Some(66)), "{file}");
        }
        let (full, short) = (load("basicinfo_full_exact.png"), load("basicinfo_short_exact.png"));
        let put = |img: &mut Rgba, x: u32, y: u32, p: [u8; 4]| {
            let i = ((y * img.w + x) * 4) as usize;
            img.data[i..i + 4].copy_from_slice(&p);
        };
        let full_with = |class: &str| {
            let mut f = full.clone();
            for (x, y) in (8..200).flat_map(|x| (33..47).map(move |y| (x, y))) {
                put(&mut f, x, y, [255, 255, 255, 255]);
            }
            crate::uifont::paint(&mut f, 9, 33, class, [0, 0, 0, 255]).expect(class);
            f
        };
        let short_with = |row: &str| {
            let mut s = short.clone();
            for (x, y) in (7..220).flat_map(|x| (18..34).map(move |y| (x, y))) {
                let p = short.px(5, y);
                put(&mut s, x, y, p);
            }
            crate::uifont::paint_small(&mut s, 7, 20, row, [0, 0, 0, 255]).expect(row);
            s
        };
        for (text, class) in [("Prêtre", "Priest"), ("Mönch", "Monk"), ("Kılıç Ustası", "Swordman"), ("Épéiste", "Swordman"), ("Acólito", "Acolyte"), ("Rouge", "Rogue"), ("Blacksmith", "Blacksmith")] {
            assert_eq!(pixel_class(&full_with(text), false), Some(Some(class)), "{text}");
        }
        for text in ["Bürger", "Priests", "Hödr"] {
            assert_eq!(pixel_class(&full_with(text), false), Some(None), "{text}");
        }
        assert_eq!(pixel_class(&short_with("Lv.66 / Wizard / Lv.67 / Exp. 90.2 %"), true), Some(Some("Wizard")));
        assert_eq!(pixel_class(&short_with("Niv.66 / Sage / Niv.67 / Exp. 90.2 %"), true), Some(Some("Sage")));
        assert_eq!(pixel_class(&short_with("Lv.66 / Bauer / Lv.67 / Exp. 90.2 %"), true), Some(None));
        // The level of the short window: what OCR read as "Lv.7Cl" and "Lv.6Cl" (see `level`).
        assert_eq!(pixel_short_level(&short_with("Lv.70 / Priest / Lv.70 / Exp. 27.2 %")), Some(Some(70)));
        assert_eq!(pixel_short_level(&short_with("Lv.60 / Hunter / Lv.50 / Exp. 0.3 %")), Some(Some(60)));
        assert_eq!(pixel_short_level(&short_with("Niv.73 / Sage / Niv.70 / Exp. 1.0 %")), Some(Some(73)));
        assert_eq!(pixel_short_level(&short_with("Lv.7 / Priest / Lv.70 / Exp. 27.2 %")), Some(Some(7)));
        assert_eq!(pixel_short_level(&short_with("Lv. / Priest / Lv.70 / Exp. 27.2 %")), Some(None));
        // The title covered: the full window is not to be found in the pixels.
        let mut f = full.clone();
        for (x, y) in (15..40).flat_map(|x| (2..12).map(move |y| (x, y))) {
            put(&mut f, x, y, [250, 250, 225, 255]);
        }
        assert_eq!(pixel_class(&f, false), None);
    }

    /// The full window of a colleague's client (1920x1080, the picture of his name report of
    /// 2026-10-16 18:22) and of a friend's: the name one row higher than on the user's, at the
    /// title's cell top +19, where the user's reads only at +20; all read. A name painted one row up
    /// or down reads too.
    #[test]
    fn the_full_windows_name_reads_a_row_up_or_down() {
        crate::skip_without_fixtures!();
        let load = |n: &str| crate::imageops::load_png_rgba(&crate::testdata::path().join(n)).unwrap();
        assert_eq!(pixel_name(&load("basicinfo_full_jaypee.png"), false), Some(Some("Jaypee".to_string())));
        assert_eq!(pixel_name(&load("basicinfo_full.png"), false), Some(Some("Raging".to_string())));
        // Swalley's ".Vaer" (name report of 2026-10-16 18:53, 1600 x 900): the dot in front, which
        // OCR drops, is part of the name; on 16.10. the window gave no name at all.
        let vaer = load("basicinfo_full_punkt_vorne.png");
        assert_eq!(pixel_name(&vaer, false), Some(Some(crate::testdata::real(".Moorlicht"))));
        assert_eq!(pixel_class(&vaer, false), Some(Some("Acolyte")));
        let full = load("basicinfo_full_exact.png");
        assert_eq!(pixel_name(&full, false), Some(Some(crate::testdata::real("ThatIsAFK!"))));
        for top in [19, 20, 21] {
            let mut f = full.clone();
            for (x, y) in (8..200u32).flat_map(|x| (18..36u32).map(move |y| (x, y))) {
                let i = ((y * f.w + x) * 4) as usize;
                f.data[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
            crate::uifont::paint(&mut f, 10, top, "Jürgen", [0, 0, 0, 255]).unwrap();
            assert_eq!(pixel_name(&f, false), Some(Some("Jürgen".to_string())), "{top}");
        }
    }

    /// Windows OCR of the full window on the user's PC (only the black letters): no "HP" and "SP"
    /// labels, no slashes, "%" as "96" or lost, "W" as "VV".
    #[test]
    fn reads_the_full_window_as_windows_ocr_does() {
        let l = |t: &str, x: f32, y: f32, w: f32| line(t, x, y, w);
        let read = |hp: Vec<TextLine>, sp: Vec<TextLine>| {
            let mut v = vec![l("Basic Information", 17.0, 2.0, 93.0), l("This1sAFK!", 10.0, 22.0, 55.0), l("Priest", 9.0, 36.0, 30.0)];
            v.extend(hp);
            v.extend(sp);
            v.extend([l("Base Lv. 66", 17.0, 87.0, 57.0), l("Job Lv. 67", 17.0, 99.0, 49.0), l("VVeight: 3712 5800 zeny: 4071162", 45.0, 119.0, 171.0)]);
            parse(&v).unwrap()
        };
        let b = read(
            vec![l("10096", 173.0, 53.0, 28.0), l("2981", 71.0, 54.0, 23.0), l("2981", 110.0, 54.0, 23.0)],
            vec![l("10096", 173.0, 68.0, 28.0), l("842", 77.0, 69.0, 18.0), l("842", 110.0, 69.0, 18.0)],
        );
        assert_eq!((b.level, b.hp, b.sp, b.weight), (Some(66), Some(Vital { cur: 2981, max: 2981 }), Some(Vital { cur: 842, max: 842 }), Some((3712, 5800))));
        // A read without the HP percentage and with the SP number garbled: no values, the
        // weight still.
        let b = read(vec![l("2639 2981", 71.0, 54.0, 62.0)], vec![l("64%", 173.0, 68.0, 22.0), l("1' 842", 101.0, 69.0, 27.0)]);
        assert_eq!((b.hp, b.sp, b.weight), (None, None, Some((3712, 5800))));
        assert_eq!(vital("2639 2981 88%"), Some(Vital { cur: 2639, max: 2981 }));
    }

    #[test]
    fn misreads_are_no_values() {
        let mut w = window(0.0, 0.0);
        // OCR joins a row and slips on letters: still read.
        w.retain(|l| !l.text.starts_with("HP") && !l.text.starts_with("2979") && !l.text.starts_with("86"));
        w.push(line("HP 2979 / 3428 86%", 22.0, 54.0, 180.0));
        w[1].text = "Basic lnformation".into();
        w.iter_mut().find(|l| l.text.starts_with("Base")).unwrap().text = "BaseLy. 6O".into();
        let b = parse(&w).unwrap();
        assert_eq!((b.name.as_str(), b.level, b.hp), ("Raging", Some(60), Some(Vital { cur: 2979, max: 3428 })));
        // A digit misread: the percentage disagrees, no HP.
        w.iter_mut().find(|l| l.text.starts_with("HP")).unwrap().text = "HP 2079 / 3428 86%".into();
        assert_eq!(parse(&w).unwrap().hp, None);
        assert_eq!(vital("SP 0 / 726 0%"), Some(Vital { cur: 0, max: 726 }));
        assert_eq!(vital("SP 666 / 726"), None);
        assert_eq!(vital("HP 2979 3428 86%"), Some(Vital { cur: 2979, max: 3428 }));
        assert_eq!(vital("HP 2979 3428 87%"), None);
        assert_eq!(weight("Weight: 1,234 / 2900 Zeny: 5"), Some((1234, 2900)));
        w.iter_mut().find(|l| l.text.starts_with("Weight")).unwrap().text = "Veight: 594 / 2900 Zeny: 29,655".into();
        assert_eq!(parse(&w).unwrap().weight, Some((594, 2900)));
        assert_eq!(level("Base Lv. 99"), Some(99));
        assert_eq!(level("Ly¥.66 / Priest"), Some(66));
        // The short window's rows as OCR read them on four PCs from 12.11.2026 on: the "0" a
        // "C", the slash after it an "l" or "I".
        assert_eq!(level("Lv.7Cl Priest Lv.7Cl Exp. 27.2 %"), Some(70));
        assert_eq!(level("Lv.7CI Assassin Lv.7CI Exp. 0.2 %"), Some(70));
        assert_eq!(level("Lv.6Cl Hunter ! Exp. 0.3 %"), Some(60));
        assert_eq!(level("Lv.7ll Priest"), Some(71));
        assert_eq!(level("Lv.7l Priest"), Some(71));
        assert_eq!(level("Lv.6t:y Exp. 0.3 96"), None);
        assert_eq!(exp_share("Lv.66 Priest Lv.67 Exp. 79.4 %"), Some(0.794));
        assert_eq!(exp_share("Lv.66 / Priest / Lv.67 / Exp. 0.0 %"), Some(0.0));
    }

    fn load(n: &str) -> Rgba {
        crate::imageops::load_png_rgba(&crate::testdata::path().join(n)).unwrap()
    }

    /// A name the game draws as nothing (a Blacksmith on a player's screenshot of 2026-11-15:
    /// party name and guild brackets under him, of the name not one pixel): the full window's
    /// name row and the short window's title bar empty, the rest as ever
    /// (`basicinfo_full_namenlos.png`, `basicinfo_short_namenlos.png`: the user's windows of
    /// `basicinfo_full_exact.png` and `basicinfo_short_exact.png` with the name wiped as the game
    /// leaves it). The pixels find the window, no name in it and its place empty; class and
    /// level read. No window with a name is ever blank.
    #[test]
    fn a_window_without_a_name_to_be_seen() {
        crate::skip_without_fixtures!();
        let full = load("basicinfo_full_namenlos.png");
        assert_eq!(pixel_name(&full, false), Some(None));
        assert!(blank_name(&full, false));
        assert!(!blank_name(&full, true), "the full window's title bar holds its title");
        assert_eq!(pixel_class(&full, false), Some(Some("Priest")));
        assert_eq!(pixel_level(&full), Some(Some(66)));
        // Read from the pixels alone as ever, its name empty: no OCR for it every time.
        let b = read_pixels(&full).expect("the window without OCR");
        assert_eq!((b.name.as_str(), b.level, b.weight), ("", Some(66), Some((869, 5800))));
        let short = load("basicinfo_short_namenlos.png");
        assert_eq!(pixel_name(&short, true), Some(None));
        assert!(blank_name(&short, true));
        assert_eq!(pixel_class(&short, true), Some(Some("Priest")));
        // The RODEX mail window: its title bar empty too, but no character window.
        let mail = load("market/12513_panel.png");
        assert!(!blank_name(&mail, true) && !blank_name(&mail.crop(-4, -2, 250, 150), true));
        let mut seen = 0;
        for entry in std::fs::read_dir(crate::testdata::path()).unwrap() {
            let file = entry.unwrap().file_name().to_string_lossy().into_owned();
            if !file.starts_with("basicinfo_") || !file.ends_with(".png") || file.contains("namenlos") {
                continue;
            }
            let img = load(&file);
            let px = undim(&img);
            assert!(!blank_name(&px, false) && !blank_name(&px, true), "{file}");
            seen += 1;
        }
        assert!(seen >= 20, "{seen} windows");
        // The cursor over the empty row: something is there, no blank name.
        let mut cursor = full.clone();
        crate::uifont::paint(&mut cursor, 60, 20, "/", [0, 0, 0, 255]).unwrap();
        assert!(!blank_name(&cursor, false));
        // OCR of the short window without a title: its level row with nothing above it.
        let line = |text: &str, y: f32| TextLine { text: text.into(), x: 7.0, y, w: 165.0, h: 12.0 };
        let b = parse(&[line("Lv.66 / Priest / Lv.67 / Exp. 90.2 %", 21.0), line("HP. 2856 / 2981 | SP. 842 / 842", 37.0)]).unwrap();
        assert!(b.short && b.name.is_empty(), "{b:?}");
        assert_eq!((b.level, b.hp.map(|v| (v.cur, v.max)), b.sp.map(|v| (v.cur, v.max))), (Some(66), Some((2856, 2981)), Some((842, 842))));
        // Any other text alone is no character window.
        assert_eq!(parse(&[line("Inventory", 21.0)]), None);
    }

    /// The full window of the user's German client (I-Farm-Everything, 2026-10-16 23:59, the
    /// picture the tracker saved of it as a window that was no character window): titled
    /// "Grundinformationen", its rows English. Before, neither OCR's title nor the pixels' took it
    /// for the character window, and the character had no name for as long as it stayed open.
    #[test]
    fn the_german_window_is_the_character_window() {
        crate::skip_without_fixtures!();
        let img = load("basicinfo_full_german.png");
        assert_eq!(pixel_name(&img, false), Some(Some(crate::testdata::real("I-Loot-Everything"))));
        assert_eq!(pixel_level(&img), Some(Some(64)));
        // Windows OCR of it (its .txt beside the picture).
        let lines = vec![
            line("Grundinformationen", 21.0, 4.0, 108.0),
            line("I-Loot-Everything", 14.0, 24.0, 96.0),
            line("Monk", 13.0, 38.0, 29.0),
            line("10096", 177.0, 55.0, 28.0),
            line("3686", 75.0, 56.0, 24.0),
            line("3686", 114.0, 56.0, 24.0),
            line("72%", 177.0, 70.0, 22.0),
            line("685", 81.0, 71.0, 18.0),
            line("gag", 114.0, 71.0, 18.0),
            line("Base L\"/. 64", 21.0, 89.0, 57.0),
            line("Job Lv. 65", 21.0, 101.0, 49.0),
            line("VVeight: 1881 ! 5500 zeny: 3,8391558", 40.0, 121.0, 180.0),
        ];
        let b = parse(&lines).unwrap();
        assert_eq!((b.name.as_str(), b.level, b.hp, b.short), ("I-Loot-Everything", Some(64), Some(Vital { cur: 3686, max: 3686 }), false));
        // The title in every language of the client, and as OCR reads it now and then.
        for t in TITLES.iter().copied().chain(["o Grundinformationen", "Grundlnformationen", "Informacion basica", "Informacao basica", "e Informations de base", "lnfo dasar"]) {
            assert!(full_title(&line(t, 20.0, 4.0, 100.0)), "{t}");
        }
        for t in ["Inventory", "Grundeinstellungen", "Information", "Info", "Status", "Equipment"] {
            assert!(!full_title(&line(t, 20.0, 4.0, 100.0)), "{t}");
        }
    }

    /// OnlyAutoHunt's window on the user's PC (2026-10-16 23:58): Windows OCR read "Base Lv. 64"
    /// as "Base 14/.64", and the tracker took level 14 for an hour (the EXP table of level 14,
    /// the quarter hours of the pace at level 14). The pixels give 64, and that row by OCR now
    /// gives 64 too. Levels painted in the client's small font read as painted; a stray pixel at
    /// the digits gives none.
    #[test]
    fn the_level_reads_from_the_windows_pixels() {
        crate::skip_without_fixtures!();
        let img = load("basicinfo_full_level64.png");
        assert_eq!(pixel_level(&img), Some(Some(64)));
        assert_eq!(pixel_name(&img, false), Some(Some(crate::testdata::real("JustAutoHunt"))));
        assert_eq!(level("Base 14/.64"), Some(64));
        assert_eq!(level("Base l4/. 64"), Some(64));
        assert_eq!(pixel_level(&load("basicinfo_full_exact.png")), Some(Some(66)), "the user's ThisIsAFK!");
        // "Base Lv." at pen 17 and cell top 84, its first digit at 62.
        let blank = img.px(70, 86);
        let painted = |n: &str| {
            let mut f = img.clone();
            for (x, y) in (61..80u32).flat_map(|x| (84..98u32).map(move |y| (x, y))) {
                let i = ((y * f.w + x) * 4) as usize;
                f.data[i..i + 4].copy_from_slice(&blank);
            }
            crate::uifont::paint_small(&mut f, 62, 84, n, [0, 0, 0, 255]).unwrap();
            f
        };
        for n in ["1", "7", "9", "10", "11", "99", "100", "175"] {
            assert_eq!(pixel_level(&painted(n)), Some(Some(n.parse().unwrap())), "{n}");
        }
        let mut stray = painted("64");
        let i = ((90 * stray.w + 75) * 4) as usize;
        stray.data[i..i + 4].copy_from_slice(&[0, 0, 0, 255]);
        assert_eq!(pixel_level(&stray), Some(None), "a stray pixel");
        assert_eq!(pixel_level(&painted("")), Some(None), "no digits");
    }

    /// The user's -Sandra- (2026-10-16 23:24, her name report): the hotkey bar lies over the lower
    /// half of the window, the level row is not to be seen. The name reads; the level is not
    /// there to be read, neither by the pixels nor by OCR.
    #[test]
    fn a_window_under_the_hotkey_bar_gives_the_name_and_no_level() {
        crate::skip_without_fixtures!();
        let img = load("basicinfo_full_hotbar.png");
        assert_eq!(pixel_name(&img, false), Some(Some(crate::testdata::real("-Bianca-"))));
        assert_eq!(pixel_level(&img), None);
        let lines = vec![line("Basic Information", 17.0, 2.0, 93.0), line("-Bianca-", 10.0, 22.0, 45.0), line("Priest", 9.0, 36.0, 30.0), line("10096", 173.0, 53.0, 28.0), line("2500 2689", 71.0, 54.0, 63.0)];
        let b = parse(&lines).unwrap();
        assert_eq!((b.name.as_str(), b.level), ("-Bianca-", None));
    }

    /// The level bars only on their rows (2026-10-17: OnlySage's job bar once read as his base
    /// bar counted more than a level). In every full window seen the base bar stands on the row
    /// of its label; with its box out of sight (a pixel of the cursor inside it) there is no
    /// reading rather than the job bar, with the job box out of sight the base bar alone, with
    /// the label out of sight nothing; the hotkey bar over both rows gives nothing either.
    #[test]
    fn the_base_bar_is_the_box_on_the_base_row() {
        crate::skip_without_fixtures!();
        for (n, want) in [
            ("basicinfo_full_exact.png", vec![(99, 110), (43, 110)]),
            ("basicinfo_full_jaypee.png", vec![(92, 110), (2, 110)]),
            ("basicinfo_full_german.png", vec![(96, 110), (102, 110)]),
            ("basicinfo_full_level64.png", vec![(18, 110), (62, 110)]),
            ("basicinfo_full_hotbar.png", vec![]),
        ] {
            assert_eq!(level_bars(&load(n)), want, "{n}");
        }
        let img = load("basicinfo_full_exact.png");
        let dot = |x: u32, y: u32| {
            let mut c = img.clone();
            let i = ((y * c.w + x) * 4) as usize;
            c.data[i..i + 4].copy_from_slice(&[60, 60, 60, 255]);
            c
        };
        // The base box's frame from row 89, the job box's from row 101, columns 85 to 197.
        assert_eq!(level_bars(&dot(120, 91)), vec![], "base box covered");
        assert_eq!(level_bars(&dot(120, 103)), vec![(99, 110)], "job box covered");
        let mut no_label = img.clone();
        for (x, y) in (15..80u32).flat_map(|x| (82..98u32).map(move |y| (x, y))) {
            let i = ((y * no_label.w + x) * 4) as usize;
            no_label.data[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
        assert_eq!(level_bars(&no_label), vec![], "label covered");
    }

    /// Helly's clients draw the level bars light: frame #f7ffff, fill #b5c6de, empty #f7fff7
    /// (install c84894c6, every window from 18. to 23.10.2026, at 100 % and with 130 % undone),
    /// and not one was read before. heIIyy alive (20.10. 00:07, 130 % undone), leechyy dead in
    /// Orc Village and heallyy dead in Mjolnir Dead Pit 2F (23.10., HP 1, the base bar of the
    /// latter empty): the bars as the pixels show them, the cursor in the base box still no
    /// reading of the job bar as the base bar, and none of them is a window without bars.
    #[test]
    fn light_level_bars_are_read() {
        crate::skip_without_fixtures!();
        let dead = |n: &str| load(n).crop(-4, -2, SIZE.0, SIZE.1);
        for (img, name, want, hp) in [
            (load("basicinfo_full_heller_stil.png"), "heIIyy".to_string(), vec![(14, 110), (2, 110)], (5809, 6056)),
            (dead("tod_klassisch_blutegel.png"), crate::testdata::real("Blutegel"), vec![(27, 110), (68, 110)], (1, 1356)),
            (dead("tod_klassisch_moorbirke.png"), crate::testdata::real("Moorbirke"), vec![(0, 110), (1, 110)], (1, 2223)),
        ] {
            assert_eq!(pixel_name(&img, false), Some(Some(name.clone())));
            assert_eq!(level_bars(&img), want, "{name}");
            assert_eq!(pixel_values(&img).and_then(|v| v.hp).map(|h| (h.cur, h.max)), Some(hp), "{name}");
            assert!(!base_bar_left_out(&img), "{name}");
        }
        let mut cursor = load("basicinfo_full_heller_stil.png");
        // The base box's frame from row 89 (its middle row 91), columns 85 to 196.
        let i = ((91 * cursor.w + 150) * 4) as usize;
        cursor.data[i..i + 4].copy_from_slice(&[60, 60, 60, 255]);
        assert_eq!(level_bars(&cursor), vec![], "base box covered");
    }

    /// At the highest base level the window draws no bars: Khabib_Normagomedov at 09:30:25 and
    /// -Sandra- at 17:06:48 on 2026-10-20 (her client at 117 %, the picture with the scaling
    /// undone), both "Base Lv. 70 / Job Lv. 70". Every window with its bars, the hotkey bar over
    /// the rows and the cursor in the empty place are no such window.
    #[test]
    fn the_highest_level_draws_no_bars() {
        crate::skip_without_fixtures!();
        for n in ["basicinfo_full_maxlevel.png", "basicinfo_full_maxlevel_scaled.png"] {
            let img = load(n);
            assert!(base_bar_left_out(&img), "{n}");
            assert_eq!(level_bars(&img), vec![], "{n}");
            assert_eq!(pixel_level(&img), Some(Some(70)), "{n}");
        }
        for n in ["basicinfo_full_exact.png", "basicinfo_full_jaypee.png", "basicinfo_full_german.png", "basicinfo_full_level64.png", "basicinfo_full_hotbar.png"] {
            assert!(!base_bar_left_out(&load(n)), "{n}");
        }
        let mut cursor = load("basicinfo_full_maxlevel.png");
        let i = ((93 * cursor.w + 140) * 4) as usize;
        cursor.data[i..i + 4].copy_from_slice(&[60, 60, 60, 255]);
        assert!(!base_bar_left_out(&cursor), "cursor over the place of the box");
    }

    /// HP, SP and weight of the full window from its pixels on every client seen: the user's in
    /// English and German, a friend's ("Raging") and Jaypee's at 1920x1080, whose rows stand a
    /// row higher. The numbers inside the bars stand two spaces from their slash.
    #[test]
    fn values_of_the_full_window_from_its_pixels() {
        crate::skip_without_fixtures!();
        let v = |cur, max| Some(Vital { cur, max });
        let read = |name: &str| pixel_values(&load(name)).unwrap_or_else(|| panic!("{name}: no title"));
        let values = |hp, sp, weight| Values { hp, sp, weight, bar_over: false };
        assert_eq!(read("basicinfo_full.png"), values(v(2979, 3428), v(666, 726), Some((594, 2900))));
        assert_eq!(read("basicinfo_full_exact.png"), values(v(2981, 2981), v(311, 842), Some((869, 5800))));
        assert_eq!(read("basicinfo_full_german.png"), values(v(3686, 3686), v(685, 939), Some((1881, 5500))));
        assert_eq!(read("basicinfo_full_jaypee.png"), values(v(2748, 2931), v(1344, 1431), Some((1584, 4430))));
        // OCR read "ggg ggg" for the SP.
        assert_eq!(read("basicinfo_full_level64.png"), values(v(3318, 3411), v(999, 999), Some((2345, 5300))));
        // OnlySage, 2026-10-17 00:52: the HP's "620" on the end of the bar's fill; OCR had neither
        // HP nor SP.
        assert_eq!(read("basicinfo_values_fill_edge.png"), values(v(620, 1980), v(176, 683), Some((1354, 5000))));
        // -Sandra-, 00:22: OCR read the weight as 3291 / 15800 (the slash a "1").
        assert_eq!(read("basicinfo_values_15800.png"), values(v(2512, 2689), v(861, 861), Some((3291, 5800))));
        // Khabib_Normagomedov, 00:48: a chat window's message box over the Zeny.
        assert_eq!(read("basicinfo_values_chat_over_zeny.png"), values(v(2705, 2781), v(919, 956), Some((1982, 5800))));
        // ThisIsAFK!, 2026-10-16 16:11: the mouse cursor left of the label "Weight".
        assert_eq!(read("basicinfo_values_cursor.png"), values(v(2801, 2981), v(842, 842), Some((3479, 5800))));
        // I-Farm-Everything, 2026-10-17 02:09, German client: 90 % weight, the row in red. Read in
        // black only it was "Gewicht verdeckt" with nothing over it.
        assert_eq!(read("basicinfo_values_red_weight.png"), values(v(3654, 3753), v(147, 944), Some((4932, 5500))));
        // The short window has no title to go by: OCR reads it.
        assert_eq!(pixel_values(&load("basicinfo_short.png")), None);
    }

    /// The window in the fade around a teleport (2026-10-17: Holycashcow 02:04 with its white at
    /// 75, -Sandra- 01:56 at 100, OnlyAutoHunt 02:29 at 168): read as without it. Before, the
    /// darkest gave no title and the others no HP and SP. A window without fade stays as it is.
    #[test]
    fn a_faded_window_reads_as_without_the_fade() {
        crate::skip_without_fixtures!();
        let v = |cur, max| Some(Vital { cur, max });
        let read = |name: &str| pixel_values(&undim(&load(name))).unwrap_or_else(|| panic!("{name}: no title"));
        let values = |hp, sp, weight| Values { hp, sp, weight, bar_over: false };
        assert_eq!(pixel_values(&load("basicinfo_values_fade29.png")), None, "the title is lost in the fade");
        assert_eq!(read("basicinfo_values_fade29.png"), values(v(2814, 2980), v(577, 785), Some((3211, 5800))));
        assert_eq!(read("basicinfo_values_fade39.png"), values(v(2500, 2689), v(851, 861), Some((1960, 5800))));
        assert_eq!(read("basicinfo_values_fade66.png"), values(v(3318, 3411), v(959, 999), Some((2345, 5300))));
        let plain = load("basicinfo_full_exact.png");
        assert!(matches!(undim(&plain), std::borrow::Cow::Borrowed(_)), "no fade, nothing changed");
        // Fiese_Hexe, 01:43: a hotkey bar seen through over the column of the percentages and the
        // Zeny. The numbers in the bars are free and count; so does the weight: its maximum 5120
        // is not followed by a word that reads, but cut short it would be under 2,000.
        assert_eq!(read("basicinfo_values_bar_right.png"), values(v(2597, 3079), v(1089, 1172), Some((1646, 5120))));
    }

    /// The hotkey bar over the lower half of the window (the user's -Sandra- on 2026-10-16 23:24
    /// and I-Farm-Everything in the German client on 2026-10-17 01:22): the HP reads, the SP and the
    /// weight are not there, and the bar is told.
    #[test]
    fn the_hotkey_bar_over_the_window_hides_sp_and_weight() {
        crate::skip_without_fixtures!();
        let v = |cur, max| Some(Vital { cur, max });
        assert_eq!(pixel_values(&load("basicinfo_full_hotbar.png")), Some(Values { hp: v(2500, 2689), sp: None, weight: None, bar_over: true }));
        assert_eq!(pixel_values(&load("basicinfo_values_hotbar_german.png")), Some(Values { hp: v(3235, 3686), sp: None, weight: None, bar_over: true }));
    }

    /// Numbers painted in the bars' and the rows' fonts over the window: what the bar and the
    /// percentage say must agree, a weight cut short by something over it is none, and a stray
    /// pixel at the digits makes the row unread.
    #[test]
    fn painted_values_read_exactly_or_not_at_all() {
        crate::skip_without_fixtures!();
        let img = load("basicinfo_full_exact.png");
        let (pen, top) = title_at(&img).unwrap();
        // The window's own light inside, over the HP bar, its percentage and the weight row.
        let wipe = |f: &mut Rgba, x0: i32, x1: i32, y0: i32, y1: i32| {
            let blank = f.px((pen - 10) as u32, (top + 30) as u32);
            for (x, y) in (x0..x1).flat_map(|x| (y0..y1).map(move |y| (x, y))) {
                let i = ((y as u32 * f.w + x as u32) * 4) as usize;
                f.data[i..i + 4].copy_from_slice(&blank);
            }
        };
        let hp = |numbers: &str, percent: &str| {
            let mut f = img.clone();
            wipe(&mut f, pen + 30, pen + 145, top + BAR_CELLS[0] + 2, top + BAR_CELLS[0] + 11);
            wipe(&mut f, pen + 154, pen + 199, top + PERCENT_CELLS[0] + 2, top + PERCENT_CELLS[0] + 12);
            crate::uifont::paint_bar(&mut f, pen + 50, top + BAR_CELLS[0], numbers, [0, 0, 0, 255]).unwrap();
            crate::uifont::paint_small(&mut f, pen + 156, top + PERCENT_CELLS[0], percent, [0, 0, 0, 255]).unwrap();
            pixel_values(&f).unwrap().hp
        };
        assert_eq!(hp("1  /  2781", "0%"), Some(Vital { cur: 1, max: 2781 }), "a dead character");
        assert_eq!(hp("2711  /  2711", "100%"), Some(Vital { cur: 2711, max: 2711 }));
        assert_eq!(hp("2711 / 2711", "100%"), Some(Vital { cur: 2711, max: 2711 }), "one space");
        assert_eq!(hp("2711  /  2711", "99%"), None, "the percentage disagrees");
        assert_eq!(hp("2711  /  2711", "100"), None, "no percent sign");
        assert_eq!(hp("2711", "100%"), None, "no maximum");
        assert_eq!(hp("2711  /  2711", ""), Some(Vital { cur: 2711, max: 2711 }), "the percentage covered: the numbers alone");
        assert_eq!(hp("2712  /  2711", ""), None, "more than the maximum");
        let painted = |row: &str, color: [u8; 4]| {
            let mut f = img.clone();
            wipe(&mut f, pen - 13, pen + 200, top + WEIGHT_CELL + 1, top + WEIGHT_CELL + 14);
            crate::uifont::paint_small(&mut f, pen + 20, top + WEIGHT_CELL, row, color).unwrap();
            pixel_values(&f).unwrap().weight
        };
        let weight = |row: &str| painted(row, [0, 0, 0, 255]);
        assert_eq!(weight("Weight: 1 / 2900 Zeny: 0"), Some((1, 2900)));
        assert_eq!(painted("Weight: 4932 / 5500 Zeny: 0", [255, 0, 0, 255]), Some((4932, 5500)), "too heavy: red");
        assert_eq!(painted("Weight: 4932 / 5500 Zeny: 0", [0, 0, 255, 255]), None, "no colour the client paints it in");
        assert_eq!(weight("Poids : 12011 / 12500 Zeny : 1,234"), Some((12011, 12500)), "another label");
        // Nothing after the maximum (a window over the rest of the row): one from 2,000 to 19,999
        // is whole, cut short it would be under 2,000; any other may be cut short.
        assert_eq!(weight("Weight: 594 / 2900"), Some((594, 2900)), "2900 cut short would be 290 at most");
        assert_eq!(weight("Weight: 194 / 290"), None, "290 may be 2900 cut short");
        assert_eq!(weight("Weight: 194 / 290 Zeny: 0"), Some((194, 290)), "a word read after it");
        assert_eq!(weight("Weight: 594 / 29000"), None, "29000 may be 290000 cut short");
        assert_eq!(weight("Weight: 594 / 29000 Zeny: 0"), Some((594, 29000)), "a word read after it");
        assert_eq!(weight("Weight: 594 2900 Zeny: 29,855"), None, "no slash");
        let mut stray = img.clone();
        let (x, y) = (pen + 80, top + BAR_CELLS[0] + 6);
        let i = ((y as u32 * stray.w + x as u32) * 4) as usize;
        stray.data[i..i + 4].copy_from_slice(&[0, 0, 0, 255]);
        assert_eq!(pixel_values(&stray).unwrap().hp, None, "a stray pixel at the digits");
    }

    /// What lies over the weight row but not over its two numbers takes nothing from them: a
    /// button's tooltip under the row ("Inventory (I)" took the tail of the "y" of "Zeny:" on
    /// Khabib_Normagomedov's window, 2026-10-19 01:51), the mouse cursor over the Zeny (Fiese_Hexe,
    /// 2026-10-18 03:04). The cursor over the digits leaves the weight unread: Holycashcow's arrow
    /// over "3368" on 2026-10-21 10:23, no weight from 10:14 to 11:04.
    #[test]
    fn a_cover_beside_the_weights_numbers_takes_nothing_from_them() {
        crate::skip_without_fixtures!();
        let weight = |name: &str| pixel_values(&load(name)).unwrap_or_else(|| panic!("{name}: no title")).weight;
        assert_eq!(weight("basicinfo_values_tooltip_under.png"), Some((3407, 5800)));
        assert_eq!(weight("basicinfo_values_cursor_zeny.png"), Some((1227, 5120)));
        assert_eq!(weight("basicinfo_values_cursor_digits.png"), None);
    }
}

#[cfg(test)]
mod covered_tests {
    use super::*;
    use crate::uifont;

    const BOOK: [&str; 10] = ["I-Sell-to-Vendor", "Sell-To-Vendor", "SellToVendor", "SellStuffToVendor", "-Sandra-", "-Sanglrar", "Khabib_Normagomedov", "HolyMorningStar", "Mafioso", "Holycashcow"];

    fn book() -> Vec<String> {
        BOOK.iter().map(|n| n.to_string()).collect()
    }

    fn load(n: &str) -> Rgba {
        crate::imageops::load_png_rgba(&crate::testdata::path().join(n)).unwrap()
    }

    fn fill(img: &mut Rgba, x: (i32, i32), y: (i32, i32), c: [u8; 4]) {
        for y in y.0.max(0)..y.1.min(img.h as i32) {
            for x in x.0.max(0)..x.1.min(img.w as i32) {
                let i = ((y as u32 * img.w + x as u32) * 4) as usize;
                img.data[i..i + 4].copy_from_slice(&c);
            }
        }
    }

    /// `name` drawn in the place of the name of a real full window.
    fn named(name: &str) -> (Rgba, (i32, i32)) {
        let mut img = load("basicinfo_full_exact.png");
        let (pen, top) = title_at(&img).unwrap();
        let old = pixel_name(&img, false).unwrap().unwrap();
        let dy = NAME_FROM_TITLE.1.into_iter().find(|dy| uifont::read_name(&img, pen - 7, top + dy, img.w as i32, &uifont::is_black).is_some()).unwrap();
        uifont::paint(&mut img, pen - 7, top + dy, &old, [255, 255, 255, 255]);
        uifont::paint(&mut img, pen - 7, top + dy, name, [0, 0, 0, 255]);
        (img, (pen - 7, top + dy))
    }

    /// The user's market seller on 17.12.2026: the inventory over the "I" of its name from the
    /// login on, no name for hours.
    #[test]
    fn a_name_with_its_start_under_the_inventory() {
        crate::skip_without_fixtures!();
        let img = load("basicinfo_full_anfang_verdeckt.png");
        assert_eq!(pixel_name(&img, false), Some(None));
        assert_eq!(pixel_level(&img), Some(Some(33)));
        assert_eq!(covered_names(&img, false, &book()), ["I-Sell-to-Vendor"]);
        // Not in the book: no name, whatever else is there.
        let rest: Vec<String> = book().into_iter().skip(1).collect();
        assert!(covered_names(&img, false, &rest).is_empty());
        // The same rest with another start of another width, or another letter in sight.
        for other in ["Sell-to-Vendor", "We-Sell-to-Vendor", "I-Sell-to-Vendar", "I-Sell-to-Vendor2", "I-Sell-To-Vendor"] {
            assert!(covered_names(&img, false, &[other.to_string()]).is_empty(), "{other}");
        }
    }

    /// The short window in a dark dungeon: the row above its title bar is black.
    #[test]
    fn the_short_window_before_a_black_map() {
        crate::skip_without_fixtures!();
        let img = load("basicinfo_short_dunkle_map.png");
        assert_eq!(pixel_name(&img, true), Some(Some("HolyMorningStar".to_string())));
        // Whatever stands behind the window, the name is the same.
        for c in [[0, 0, 0, 255], [255, 255, 255, 255], [90, 70, 50, 255]] {
            let mut img = load("basicinfo_short_exact.png");
            let (_, ry) = short_ring(&img).unwrap();
            let w = img.w as i32;
            fill(&mut img, (0, w), (0, ry + SHORT_BAR_TOP), c);
            assert_eq!(pixel_name(&img, true), Some(Some("ThisIsAFK!".to_string())), "{c:?}");
        }
    }

    /// Every name of the book under a window that lies over it from the left, the right, pixel by
    /// pixel: while enough of it is in sight it is found, never another one without it.
    #[test]
    fn covered_from_either_side_pixel_by_pixel() {
        crate::skip_without_fixtures!();
        let names = book();
        for name in &names {
            let (img, (pen, top)) = named(name);
            assert_eq!(pixel_name(&img, false), Some(Some(name.clone())));
            let width = uifont::width_name(name).unwrap();
            let (mut left, mut right) = (0, 0);
            for k in 0..=width {
                for side in [true, false] {
                    let mut c = img.clone();
                    // A window's white inside with some text, and its grey side.
                    let edge = pen + k;
                    let (inside, text) = if side { ((0, edge), (edge - 26, "Item")) } else { ((edge + 1, 250), (edge + 8, "Item")) };
                    fill(&mut c, inside, (top - 3, top + 30), [255, 255, 255, 255]);
                    if text.0 > 2 {
                        uifont::paint(&mut c, text.0, top, text.1, [0, 0, 0, 255]);
                    }
                    fill(&mut c, (edge, edge + 1), (top - 3, top + 30), [198, 198, 198, 255]);
                    let got = covered_names(&c, false, &names);
                    assert!(got.is_empty() || got.contains(name), "{name} covered at {k} ({side}): {got:?}");
                    if got.len() == 1 {
                        *if side { &mut left } else { &mut right } += 1;
                    }
                }
            }
            // Short names need four letters in sight, long ones half.
            assert!(left * 4 >= width && right * 4 >= width, "{name}: left {left}, right {right} of {width}");
        }
    }

    /// The cursor on the name takes a few columns; a letter in sight that differs speaks against
    /// a name, however much of the rest fits.
    #[test]
    fn the_cursor_on_the_name() {
        crate::skip_without_fixtures!();
        let names = book();
        let (img, (pen, top)) = named("Khabib_Normagomedov");
        let mut c = img.clone();
        fill(&mut c, (pen + 40, pen + 49), (top + 4, top + 12), [120, 140, 190, 255]);
        assert_eq!(pixel_name(&c, false), Some(None));
        assert_eq!(covered_names(&c, false, &names), ["Khabib_Normagomedov"]);
        let (mut d, _) = named("Khabib_Normagomedav");
        fill(&mut d, (pen + 40, pen + 49), (top + 4, top + 12), [120, 140, 190, 255]);
        assert!(covered_names(&d, false, &names).is_empty());
    }

    /// The title's first letters covered too (a hotkey bar over the corner): the window is found
    /// by the rest of its title and its level row, its name read as always.
    #[test]
    fn the_title_s_start_covered() {
        crate::skip_without_fixtures!();
        for file in ["basicinfo_full_exact.png", "basicinfo_full_jaypee.png", "basicinfo_full_level64.png", "basicinfo_full_german.png"] {
            let img = load(file);
            let Some((pen, top)) = title_at(&img) else { panic!("{file}") };
            assert_eq!(anchor(&img), Some((pen, top)));
            for k in [1, 6, 12, 18] {
                let mut c = img.clone();
                fill(&mut c, (0, pen + k), (0, top + 15), [200, 200, 210, 255]);
                assert_eq!(anchor(&c), Some((pen, top)), "{file} covered to {k}");
                assert_eq!(pixel_name(&c, false), pixel_name(&img, false), "{file} covered to {k}");
                assert!(title_at(&c).is_none(), "{file} {k}");
            }
        }
        // The short window is not taken for the full one.
        for file in ["basicinfo_short_exact.png", "basicinfo_short.png", "basicinfo_short_dunkle_map.png"] {
            assert_eq!(anchor(&load(file)), None, "{file}");
        }
    }
}
