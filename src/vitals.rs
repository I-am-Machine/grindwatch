//! HP and SP from the two bars under the character name at the top-left of a client: each bar
//! carries "<current> / <max>   <percent>%" in white 1 px digits with a black outline. The digits
//! are matched against the client's own glyph bitmaps, and the printed percentage must agree with
//! the two numbers, so a covered or misread line is rejected rather than shown wrong.

use crate::imageops::Rgba;

/// Crop of the client frame that holds both bars.
pub const AREA: (u32, u32) = (240, 56);
/// Top row of the text band of the HP and the SP line, and the columns inside the bars.
const HP_ROW: u32 = 25;
const SP_ROW: u32 = 42;
const COLS: (u32, u32) = (50, 228);
const BAND: u32 = 12;
/// Columns without white between two glyphs that count as a space.
const SPACE: u32 = 6;

/// White glyphs of the HP/SP numbers (12 rows from the top of the text band): `#` white.
const VITAL_GLYPHS: [(char, [&str; 12]); 12] = [
    ('%', ["...........", "...........", ".##....#...", "#..#..#....", "#..#..#....", "#..#.#.....", ".##..#..##.", ".....#.#..#", "....#..#..#", "....#..#..#", "...#....##.", "..........."]),
    ('/', ["....", "...#", "...#", "..#.", "..#.", "..#.", "..#.", ".#..", ".#..", ".#..", ".#..", "#..."]),
    ('0', ["......", "......", ".####.", "#....#", "#....#", "#....#", "#....#", "#....#", "#....#", "#....#", ".####.", "......"]),
    ('1', [".....", ".....", "..#..", "###..", "..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "#####", "....."]),
    ('2', ["......", "......", ".####.", "#....#", ".....#", ".....#", "....#.", "..##..", ".#....", "#.....", "######", "......"]),
    ('3', ["......", "......", ".####.", "#....#", ".....#", ".....#", "..###.", ".....#", ".....#", "#....#", ".####.", "......"]),
    ('4', ["......", "......", "....#.", "...##.", "..#.#.", ".#..#.", "#...#.", "######", "....#.", "....#.", "....#.", "......"]),
    ('5', ["......", "......", "######", "#.....", "#.....", "#####.", ".....#", ".....#", ".....#", "#....#", ".####.", "......"]),
    ('6', ["......", "......", "..###.", ".#....", "#.....", "#####.", "#....#", "#....#", "#....#", "#....#", ".####.", "......"]),
    ('7', ["......", "......", "######", ".....#", "....#.", "....#.", "...#..", "...#..", "..#...", "..#...", ".#....", "......"]),
    ('8', ["......", "......", ".####.", "#....#", "#....#", "#....#", ".####.", "#....#", "#....#", "#....#", ".####.", "......"]),
    ('9', ["......", "......", ".####.", "#....#", "#....#", "#....#", "#....#", ".#####", ".....#", "....#.", ".###..", "......"]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vital {
    pub cur: u32,
    pub max: u32,
}

impl Vital {
    pub fn share(&self) -> f64 {
        self.cur as f64 / self.max.max(1) as f64
    }
}

fn white(p: [u8; 4]) -> bool {
    p[0].min(p[1]).min(p[2]) > 200
}

fn read_line(img: &Rgba, top: u32) -> Option<Vital> {
    if img.w < COLS.1 || img.h < top + BAND {
        return None;
    }
    let ink = |x: u32, y: u32| white(img.px(x, top + y));
    let col_ink = |x: u32| (0..BAND).any(|y| ink(x, y));
    let mut text = String::new();
    let mut last_end: Option<u32> = None;
    let mut x = COLS.0;
    while x < COLS.1 {
        if !col_ink(x) {
            x += 1;
            continue;
        }
        let start = x;
        while x < COLS.1 && col_ink(x) {
            x += 1;
        }
        let width = (x - start) as usize;
        let glyph = VITAL_GLYPHS.iter().find(|(_, rows)| {
            rows[0].len() == width && rows.iter().enumerate().all(|(y, row)| row.bytes().enumerate().all(|(dx, c)| (c == b'#') == ink(start + dx as u32, y as u32)))
        });
        let Some(glyph) = glyph else {
            // Something else white (the game's mouse cursor) is only tolerated apart from the
            // digits; touching them it could hide one, so the line is not trusted then.
            let isolated = last_end.map_or(true, |e| start - e >= SPACE) && (x..(x + SPACE).min(COLS.1)).all(|xx| !col_ink(xx));
            if !isolated {
                return None;
            }
            continue;
        };
        if last_end.map_or(false, |e| start - e >= SPACE) && !text.is_empty() {
            text.push(' ');
        }
        text.push(glyph.0);
        last_end = Some(x);
    }
    parse(&text)
}

/// "2467/2660 92%" (spaces optional around the slash) with a percentage that matches.
fn parse(text: &str) -> Option<Vital> {
    let (nums, pct) = text.rsplit_once(' ')?;
    let pct: u32 = pct.strip_suffix('%')?.parse().ok()?;
    let (cur, max) = nums.split_once('/')?;
    let (cur, max): (u32, u32) = (cur.trim().parse().ok()?, max.trim().parse().ok()?);
    let exact = cur as u64 * 100 / max.max(1) as u64;
    (max > 0 && cur <= max && (exact as i64 - pct as i64).abs() <= 1).then_some(Vital { cur, max })
}

/// Reads (HP, SP) from the crop `AREA` at the top-left of a client frame.
pub fn read_vitals(img: &Rgba) -> (Option<Vital>, Option<Vital>) {
    (read_line(img, HP_ROW), read_line(img, SP_ROW))
}

/// Where the "L" of the "Lv." line above the bars stands in `AREA` (its left edge and top row):
/// the engine finds the bars by that line wherever the game draws them.
pub const LEVEL_AT: (i32, i32) = (48, 7);

/// Reads (HP, SP) of a whole client frame: at its top-left, else where the "Lv." line above the
/// bars puts them (`LEVEL_AT`), as the engine reads them once it found that line. NinaAckermann's
/// clients (1280 x 960, 18.10.2026) draw the whole box 17 px further right: read at the top-left,
/// the frame's edge stands among the digits, and every diagnostic sheet said "nicht lesbar".
pub fn read_frame(frame: &Rgba) -> (Option<Vital>, Option<Vital>) {
    let (w, h) = AREA;
    let at = |x: i32, y: i32| read_vitals(&frame.crop(x, y, w, h));
    let first = at(0, 0);
    if first.0.is_some() || first.1.is_some() {
        return first;
    }
    let (hw, hh) = crate::rozero::HEADER;
    crate::names::level_anchors(&frame.crop(0, 0, hw.min(frame.w), hh.min(frame.h)))
        .into_iter()
        .map(|(lx, ly)| at(lx as i32 - LEVEL_AT.0, ly as i32 - LEVEL_AT.1))
        .find(|v| v.0.is_some() || v.1.is_some())
        .unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    #[test]
    fn reads_hp_and_sp_of_real_clients() {
        crate::skip_without_fixtures!();
        let v = |cur, max| Some(Vital { cur, max });
        assert_eq!(read_vitals(&fixture("vitals_win0.png")), (v(2918, 2918), v(841, 857)));
        assert_eq!(read_vitals(&fixture("vitals_win6.png")), (v(2467, 2660), v(322, 933)));
        assert_eq!(read_vitals(&fixture("vitals_win2.png")), (v(1828, 2094), v(1108, 1108)));
        // The game's mouse cursor rests on both bars, left of the numbers.
        assert_eq!(read_vitals(&fixture("vitals_cursor.png")), (v(3121, 3121), v(477, 477)));
    }

    #[test]
    fn the_bars_are_read_where_the_level_line_puts_them() {
        crate::skip_without_fixtures!();
        // NinaAckermann's PC (1280 x 960, 18./19.10.2026): the box with the bars 17 px further
        // right than usual. At the top-left the frame's edge stands among the digits.
        let v = |cur, max| Some(Vital { cur, max });
        let nina = fixture("vitals_versetzt_1.png");
        assert_eq!(read_vitals(&nina.crop(0, 0, AREA.0, AREA.1)), (None, None));
        assert_eq!(read_frame(&nina), (v(1492, 1492), v(2, 80)));
        assert_eq!(read_frame(&fixture("vitals_versetzt_3.png")), (v(1419, 1511), v(40, 83)));
        assert_eq!(read_frame(&fixture("vitals_versetzt_2.png")), (v(2779, 3087), v(1039, 1065)));
        // Where the bars are at the top-left, they are read there.
        assert_eq!(read_frame(&fixture("vitals_win0.png")), (v(2918, 2918), v(841, 857)));
    }

    #[test]
    fn inconsistent_text_is_rejected() {
        assert_eq!(parse("2467/2660 92%"), Some(Vital { cur: 2467, max: 2660 }));
        assert_eq!(parse("2467/2660 50%"), None);
        assert_eq!(parse("2467 / 2660 92%"), Some(Vital { cur: 2467, max: 2660 }));
        assert_eq!(parse("3000/2660 100%"), None);
        // A dead character in RO Zero: HP 1 or 0 of its maximum.
        assert_eq!(parse("1 / 2781 0%"), Some(Vital { cur: 1, max: 2781 }));
        assert_eq!(parse("0 / 2781 0%"), Some(Vital { cur: 0, max: 2781 }));
        assert_eq!(read_vitals(&Rgba::new(260, 60)), (None, None));
    }
}
