//! Weight from the inventory window: the panel at its bottom shows "Zeny <amount>" and below it
//! the weight as "<current> / <max>", both in a crisp 1 px bitmap font, dark on a light panel.
//! The "Zeny" label is found by exact pixel matching; the weight line sits at a fixed offset and
//! is read glyph by glyph against the client's digit bitmaps, so no OCR is involved.

use crate::imageops::Rgba;
use regex::Regex;
use std::sync::OnceLock;

/// "Zeny" label as drawn by the client: `#` dark text, `.` light panel.
const ZENY: [&str; 11] = [
    "######....................",
    ".....#....................",
    "....#...####..#.###..#...#",
    "...#...#....#.##...#.#...#",
    "..#....#....#.#....#..#.#.",
    "..#....######.#....#..#.#.",
    ".#.....#......#....#..#.#.",
    "#......#....#.#....#...#..",
    "######..####..#....#...#..",
    ".......................#..",
    "......................#...",
];
/// Glyphs of the weight line (columns of one character, full box height): `#` dark.
pub(crate) const GLYPHS: [(char, [&str; 16]); 11] = [
    ('/', ["....", "....", "...#", "...#", "..#.", "..#.", "..#.", "..#.", ".#..", ".#..", ".#..", ".#..", "#...", "#...", "....", "...."]),
    ('0', ["......", "......", "......", ".####.", "#....#", "#....#", "#....#", "#....#", "#....#", "#....#", "#....#", ".####.", "......", "......", "......", "......"]),
    ('1', [".....", ".....", ".....", "..#..", "###..", "..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "#####", ".....", ".....", ".....", "....."]),
    ('2', ["......", "......", "......", ".####.", "#....#", ".....#", ".....#", "....#.", "..##..", ".#....", "#.....", "######", "......", "......", "......", "......"]),
    ('3', ["......", "......", "......", ".####.", "#....#", ".....#", ".....#", "..###.", ".....#", ".....#", "#....#", ".####.", "......", "......", "......", "......"]),
    ('4', ["......", "......", "......", "....#.", "...##.", "..#.#.", ".#..#.", "#...#.", "######", "....#.", "....#.", "....#.", "......", "......", "......", "......"]),
    ('5', ["......", "......", "......", "######", "#.....", "#.....", "#####.", ".....#", ".....#", ".....#", "#....#", ".####.", "......", "......", "......", "......"]),
    ('6', ["......", "......", "......", "..###.", ".#....", "#.....", "#####.", "#....#", "#....#", "#....#", "#....#", ".####.", "......", "......", "......", "......"]),
    ('7', ["......", "......", "......", "######", ".....#", "....#.", "....#.", "...#..", "...#..", "..#...", "..#...", ".#....", "......", "......", "......", "......"]),
    ('8', ["......", "......", "......", ".####.", "#....#", "#....#", "#....#", ".####.", "#....#", "#....#", "#....#", ".####.", "......", "......", "......", "......"]),
    ('9', ["......", "......", "......", ".####.", "#....#", "#....#", "#....#", "#....#", ".#####", ".....#", "....#.", ".###..", "......", "......", "......", "......"]),
];

/// Pixels allowed to differ (antialiasing of a cursor passing by and the like).
const MAX_MISS: usize = 3;

fn dark(p: [u8; 4]) -> bool {
    p[0].max(p[1]).max(p[2]) < 120
}

/// Text of the weight line: dark, or pure red once the inventory is over 70 %.
fn is_ink(p: [u8; 4]) -> bool {
    dark(p) || (p[0] >= 180 && p[1] < 90 && p[2] < 90)
}

fn light(p: [u8; 4]) -> bool {
    p[0].min(p[1]).min(p[2]) > 200
}

/// Top-left corner of the "Zeny" label, if an inventory window is open.
pub fn find_zeny_label(frame: &Rgba) -> Option<(u32, u32)> {
    let (tw, th) = (ZENY[0].len() as u32, ZENY.len() as u32);
    if frame.w < tw + 130 || frame.h < th + 30 {
        return None;
    }
    let tpl: Vec<(u32, u32, bool)> = ZENY
        .iter()
        .enumerate()
        .flat_map(|(y, row)| row.bytes().enumerate().map(move |(x, c)| (x as u32, y as u32, c == b'#')))
        .collect();
    for y in 0..frame.h - th - 30 {
        for x in 0..frame.w - tw {
            // Cheap rejects first: the light gap right of the Z's top bar and the bar itself.
            if !light(frame.px(x + 7, y)) || !dark(frame.px(x, y)) || !dark(frame.px(x + 5, y)) || !light(frame.px(x, y + 1)) {
                continue;
            }
            let miss = tpl
                .iter()
                .filter(|&&(dx, dy, ink)| {
                    let p = frame.px(x + dx, y + dy);
                    if ink {
                        !dark(p)
                    } else {
                        !light(p)
                    }
                })
                .take(MAX_MISS + 1)
                .count();
            if miss <= MAX_MISS {
                return Some((x, y));
            }
        }
    }
    None
}

/// Area holding the weight line ("945 / 5650") below the "Zeny" label, for OCR.
pub fn weight_box(frame: &Rgba) -> Option<(i32, i32, u32, u32)> {
    let (x, y) = find_zeny_label(frame)?;
    let (bx, by, bw, bh) = (x + 18, y + 12, 104u32, 16u32);
    (bx + bw <= frame.w && by + bh <= frame.h).then_some((bx as i32, by as i32, bw, bh))
}

/// Reads the weight line of an open inventory window as (current, max).
pub fn read_weight(frame: &Rgba) -> Option<(u32, u32)> {
    let (x, y, w, h) = weight_box(frame)?;
    let img = frame.crop(x, y, w, h);
    let ink: Vec<Vec<bool>> = (0..h).map(|yy| (0..w).map(|xx| is_ink(img.px(xx, yy))).collect()).collect();
    let col_has_ink = |xx: u32| (0..h as usize).any(|yy| ink[yy][xx as usize]);
    let mut text = String::new();
    let mut xx = 0;
    while xx < w {
        if !col_has_ink(xx) {
            xx += 1;
            continue;
        }
        let start = xx;
        while xx < w && col_has_ink(xx) {
            xx += 1;
        }
        let seg = |gx: usize, gy: usize| ink[gy][start as usize + gx];
        let width = (xx - start) as usize;
        // Exact glyph shapes; a segment that matches nothing (covered by a cursor) spoils the read.
        let ch = GLYPHS.iter().find(|(_, rows)| {
            rows[0].len() == width && rows.iter().enumerate().all(|(gy, row)| row.bytes().enumerate().all(|(gx, c)| (c == b'#') == seg(gx, gy)))
        })?;
        text.push(ch.0);
    }
    parse_weight(&text)
}

/// Parses "945 / 5650" (separators and OCR noise tolerated) into (current, max).
pub fn parse_weight(text: &str) -> Option<(u32, u32)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d[\d.,']*)\s*[/|lI1]\s*(\d[\d.,']*)\s*$").unwrap());
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>().parse::<u32>().ok();
    let cleaned: String = text.replace(['O', 'o'], "0").replace(' ', " ");
    let c = re.captures(cleaned.trim())?;
    let (cur, max) = (digits(&c[1])?, digits(&c[2])?);
    ((100..=500_000).contains(&max) && cur <= max * 2).then_some((cur, max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    #[test]
    fn finds_inventory_weight_line() {
        crate::skip_without_fixtures!();
        let f = fixture("inventory_bianca.png");
        let (x, y) = find_zeny_label(&f).expect("Zeny-Feld");
        assert_eq!((x, y), (749 - 600, 851 - 700));
        let (bx, by, bw, bh) = weight_box(&f).unwrap();
        // The box covers "945 / 5650".
        assert!(bx <= 795 - 600 && bx + bw as i32 >= 858 - 600 && by <= 865 - 700 && by + bh as i32 >= 876 - 700);
    }

    #[test]
    fn reads_weight_from_pixels() {
        crate::skip_without_fixtures!();
        assert_eq!(read_weight(&fixture("inventory_bianca.png")), Some((945, 5650)));
        // Over 70 % the client draws the weight in red.
        assert_eq!(read_weight(&fixture("inventory_red_sage.png")), Some((1863, 2650)));
    }

    #[test]
    fn no_false_hits() {
        let mut noise = Rgba::new(400, 300);
        let mut s = 7u32;
        for v in noise.data.iter_mut() {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *v = (s >> 16) as u8;
        }
        assert_eq!(find_zeny_label(&noise), None);
        assert_eq!(find_zeny_label(&Rgba::new(400, 300)), None);
    }

    #[test]
    fn weight_text() {
        assert_eq!(parse_weight("945 / 5650"), Some((945, 5650)));
        assert_eq!(parse_weight("945/5650"), Some((945, 5650)));
        assert_eq!(parse_weight("12,345 / 18,000"), Some((12345, 18000)));
        assert_eq!(parse_weight(" 9O5 | 5650 "), Some((905, 5650)));
        assert_eq!(parse_weight("Zeny 255"), None);
        assert_eq!(parse_weight("945 / 5"), None);
    }
}
