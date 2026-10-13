//! Pixel-only detection of the RO Zero chat window and helpers that turn its message area into
//! clean OCR input.
//!
//! The message area of the chat window is framed by a 1 px white line on the left, a 1 px gray
//! (140,140,140) line on the right that meets a white top line through a diagonal corner, and at the
//! bottom either a gray line (above "Press the Enter key…") or the bright input bar while typing.
//! The scrollbar sits in the 12 px just inside the right line. Chat text is drawn in flat colours
//! (EXP lines pure yellow) on top of the darkened map, so a brightness key separates it exactly.

use crate::imageops::{scale_and_pad, Gray, Rgba, OCR_PAD};
use crate::pixel;
use crate::TextLine;

const WHITE: [u8; 3] = [255, 255, 255];
const GRAY: [u8; 3] = [140, 140, 140];
/// Allowed per-channel deviation from the frame colours: forced anti-aliasing or texture
/// filtering mixes up to a tenth of the neighbours into the 1 px lines, which takes a white line
/// between two dark sides down to about 242 (16-bit colour is covered by `pixel::near` on top).
/// The lines are found by their geometry (long runs that meet at the corner and the bottom),
/// which no map produces by chance.
const TOL: u8 = 14;
/// Width of the scrollbar column left of the right frame line (incl. its gap).
const SCROLLBAR_W: u32 = 12;
/// Plausible message-area size (the window can be resized with its +/- buttons and by dragging).
const MIN_H: u32 = 40;
const MIN_W: u32 = 200;
const MAX_W: u32 = 1400;
/// Length of the white top line that must be visible left of the corner.
const TOP_LINE: u32 = 60;
/// Darkest any channel of chat text gets; the map behind the chat is dimmed well below this.
const TEXT_MIN: u8 = 200;
/// Yellow pixels needed before the area counts as showing EXP lines (one line has ~250).
const MIN_EXP_PX: usize = 60;
/// Text lines sit at fixed rows: glyph band `LINE_TOP + k * LINE_PITCH`, `LINE_BAND` px tall.
const LINE_TOP: u32 = 6;
const LINE_PITCH: u32 = 15;
const LINE_BAND: u32 = 10;

fn near(p: [u8; 4], c: [u8; 3]) -> bool {
    pixel::near(&p, c, TOL)
}

fn is_at(img: &Rgba, x: i64, y: i64, c: [u8; 3]) -> bool {
    x >= 0 && y >= 0 && x < img.w as i64 && y < img.h as i64 && near(img.px(x as u32, y as u32), c)
}

/// Number of consecutive pixels of colour `c` starting at (x, y) going down.
fn run_down(img: &Rgba, x: u32, y: u32, c: [u8; 3]) -> u32 {
    (y..img.h).take_while(|&yy| near(img.px(x, yy), c)).count() as u32
}

/// Vertical runs `(x, top, len)` of the gray frame colour that are at least `MIN_H` long.
fn gray_columns(img: &Rgba) -> Vec<(u32, u32, u32)> {
    let mut run = vec![0u32; img.w as usize];
    let mut out = Vec::new();
    for y in 0..=img.h {
        for x in 0..img.w {
            let r = &mut run[x as usize];
            if y < img.h && near(img.px(x, y), GRAY) {
                *r += 1;
            } else {
                if *r >= MIN_H {
                    out.push((x, y - *r, *r));
                }
                *r = 0;
            }
        }
    }
    out
}

/// Fraction of pixels in row `y`, columns `x0..x1`, that satisfy `f`.
fn row_share(img: &Rgba, y: u32, x0: u32, x1: u32, f: impl Fn([u8; 4]) -> bool) -> f64 {
    if y >= img.h || x1 <= x0 {
        return 0.0;
    }
    (x0..x1).filter(|&x| f(img.px(x, y))).count() as f64 / (x1 - x0) as f64
}

/// First row below the message area of the frame with left line `l`, right line `r` and interior
/// top `top`, given where the two border runs end (exclusive), or `None` if no bottom is found;
/// with whether it is an extra chat window (true) rather than the main one with the input bar.
fn bottom_edge(img: &Rgba, l: u32, r: u32, top: u32, left_end: u32, right_end: u32) -> Option<(u32, bool)> {
    let (li, gray) = (l as i64, |p: [u8; 4]| near(p, GRAY));
    // Normal state: a gray line runs exactly from the left border to the right border.
    for y in top + MIN_H..left_end.min(right_end) {
        let yi = y as i64;
        if !is_at(img, li - 1, yi, GRAY)
            && !is_at(img, li, yi, GRAY)
            && row_share(img, y, l + 1, r + 1, gray) >= 0.95
        {
            return Some((y, false));
        }
    }
    // Typing state: both borders stop at the same row and the bright input bar follows.
    let bright = |p: [u8; 4]| p[..3].iter().all(|&v| v >= TEXT_MIN);
    if left_end == right_end && row_share(img, left_end, l + 1, r, bright) >= 0.9 {
        return Some((left_end, false));
    }
    // An extra chat window (e.g. one only for the battle messages) has no input bar: both borders
    // stop together and the gray bottom line follows right after its rounded corners.
    let end = left_end.min(right_end);
    (left_end.abs_diff(right_end) <= 1 && r > l + 4)
        .then(|| (end..end + 3).find(|&y| row_share(img, y, l + 2, r - 1, gray) >= 0.95))
        .flatten()
        .map(|y| (y, true))
}

/// Finds the chat message area: `(x, y, w, h)` inside the frame lines, without the scrollbar.
/// Every frame line, the corner and the bottom must be present at matching positions, so other
/// windows and bright maps do not produce a box; a partly covered chat yields `None`. With several
/// chat windows open, the largest one.
pub fn find_chat_box(frame: &Rgba) -> Option<(i32, i32, u32, u32)> {
    find_chat_boxes(frame).into_iter().next().map(|b| b.0)
}

/// Every chat window's message area, largest first, and whether it is an extra window (no input
/// bar). Players split the chat: a small window for the battle messages (EXP, items) next to the
/// main one with everything else.
pub fn find_chat_boxes(frame: &Rgba) -> Vec<((i32, i32, u32, u32), bool)> {
    let mut all: Vec<((i32, i32, u32, u32), bool)> = Vec::new();
    for (r, gray_top, gray_len) in gray_columns(frame) {
        if r < MIN_W.max(TOP_LINE + 5) || gray_top < 2 {
            continue;
        }
        let (ri, top) = (r as i64, gray_top - 1);
        let corner = is_at(frame, ri - 1, top as i64, GRAY) && is_at(frame, ri - 2, top as i64 - 1, GRAY);
        // The white line ends at r - 4; its last pixel is left out, softened edges dim it most.
        let top_line = (r - 5 - TOP_LINE..=r - 5).all(|x| is_at(frame, x as i64, top as i64 - 1, WHITE));
        if !corner || !top_line {
            continue;
        }
        // Nearest long white column first; inner false borders fail the bottom check.
        let found = (r.saturating_sub(MAX_W)..=r - MIN_W).rev().find_map(|l| {
            let left_len = run_down(frame, l, top, WHITE);
            if left_len < MIN_H {
                return None;
            }
            let (bottom, extra) = bottom_edge(frame, l, r, top, top + left_len, gray_top + gray_len)?;
            Some(((l as i32 + 1, top as i32, r - SCROLLBAR_W - l - 1, bottom - top), extra))
        });
        all.extend(found);
    }
    all.sort_by_key(|(a, _)| std::cmp::Reverse(a.2 as u64 * a.3 as u64));
    // One box per window: a smaller box inside or across a bigger one is a false inner border.
    let mut out: Vec<((i32, i32, u32, u32), bool)> = Vec::new();
    for a in all {
        if !out.iter().any(|b| overlap(a.0, b.0)) {
            out.push(a);
        }
    }
    out
}

/// The chat window to read EXP and items from: a window showing EXP lines, an extra window (the
/// player's battle log) before the main chat. The window read so far stays while it is still
/// there, unless it shows no EXP and a battle log window does: a battle log that shows only item
/// lines for a moment must not hand over to the main chat and back.
pub fn find_battle_box(frame: &Rgba, prev: Option<(i32, i32, u32, u32)>) -> Option<(i32, i32, u32, u32)> {
    let boxes = find_chat_boxes(frame);
    let exp = |b: (i32, i32, u32, u32)| has_exp_lines(&frame.crop(b.0, b.1, b.2, b.3));
    let best = boxes.iter().filter(|b| b.1).find(|b| exp(b.0)).or_else(|| boxes.iter().find(|b| exp(b.0))).map(|b| b.0);
    let is_extra = |b: (i32, i32, u32, u32)| boxes.iter().any(|x| x.0 == b && x.1);
    match prev.and_then(|p| boxes.iter().find(|b| b.0 == p).copied()) {
        // The battle log stays, also while it shows only items.
        Some((p, true)) => Some(p),
        // The main chat gives way to a battle log that shows EXP.
        Some((p, false)) => Some(best.filter(|&b| is_extra(b)).unwrap_or(p)),
        None => best.or(boxes.first().map(|b| b.0)),
    }
}

fn overlap(a: (i32, i32, u32, u32), b: (i32, i32, u32, u32)) -> bool {
    a.0 < b.0 + b.2 as i32 && b.0 < a.0 + a.2 as i32 && a.1 < b.1 + b.3 as i32 && b.1 < a.1 + a.3 as i32
}

/// Cheap check whether the message area shows any of the yellow (255,255,0) EXP lines.
pub fn has_exp_lines(area: &Rgba) -> bool {
    let yellow = |p: &&[u8]| p[0] >= TEXT_MIN && p[1] >= TEXT_MIN && p[2] <= 255 - TEXT_MIN;
    area.data.chunks_exact(4).filter(yellow).count() >= MIN_EXP_PX
}

/// Colour-keyed text mask of the message area: text black, everything else (map) white.
///
/// Chat glyphs are drawn with 1 px strokes. Bright pixels that belong to thick shapes (the big
/// damage numbers flying over the chat, item icons) are removed: wherever a 3x3 block is solid,
/// that block grown by 2 px is cleared, which never touches thin text.
pub fn text_mask(area: &Rgba) -> Gray {
    let (w, h) = (area.w as usize, area.h as usize);
    let bright: Vec<bool> = area.data.chunks_exact(4).map(|p| p[0].max(p[1]).max(p[2]) >= TEXT_MIN).collect();
    let at = |x: usize, y: usize| bright[y * w + x];
    let mut thick = vec![false; w * h];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            if (y - 1..=y + 1).all(|yy| (x - 1..=x + 1).all(|xx| at(xx, yy))) {
                for yy in y.saturating_sub(3)..(y + 4).min(h) {
                    for xx in x.saturating_sub(3)..(x + 4).min(w) {
                        thick[yy * w + xx] = true;
                    }
                }
            }
        }
    }
    let data = (0..w * h).map(|i| if bright[i] && !thick[i] { 0 } else { 255 }).collect();
    Gray { w: area.w, h: area.h, data }
}

/// Whether the first tab ("Kampfmeldung" in the default layout) is the open one. The open tab
/// leaves a gap in the frame line just above the message `area`, the closed tabs do not.
/// `None` when the row cannot be judged (covered or unusual layout).
pub fn first_tab_open(frame: &Rgba, area: (i32, i32, u32, u32)) -> Option<bool> {
    let (x, y) = (u32::try_from(area.0).ok()?, u32::try_from(area.1 - 1).ok()?);
    let line = |p: [u8; 4]| p[..3].iter().all(|&v| v >= 150);
    let first = row_share(frame, y, x + 8, x + 110, line);
    let second = row_share(frame, y, x + 130, x + 236, line);
    match (first, second) {
        (f, s) if f < 0.1 && s > 0.8 => Some(true),
        (f, s) if f > 0.8 && s < 0.1 => Some(false),
        _ => None,
    }
}

/// OCR input for the message area: the text mask upscaled by up to `scale` and padded. Returns the
/// image and the factor used.
pub fn prepare_text(area: &Rgba, scale: u32, max_dim: u32) -> (Gray, u32) {
    scale_and_pad(text_mask(area), scale, max_dim, 255)
}

/// Number of whole text lines a message area of height `h` shows.
pub fn line_slots(h: u32) -> usize {
    h.checked_sub(LINE_TOP + LINE_BAND).map_or(0, |free| (free / LINE_PITCH + 1) as usize)
}

/// Sorts OCR lines of `prepare_text` output (made with factor `scale` from an area of height
/// `area_h`) into the area's fixed line slots, top first. A line the OCR missed leaves an empty
/// entry instead of shifting the lines below it; pieces of one line are joined left to right.
pub fn slot_lines(lines: &[TextLine], scale: u32, area_h: u32) -> Vec<String> {
    let s = scale.max(1) as f32;
    let mut slots: Vec<Vec<&TextLine>> = vec![Vec::new(); line_slots(area_h)];
    for l in lines {
        let row = (l.y + l.h / 2.0) / s - OCR_PAD as f32;
        let k = ((row - (LINE_TOP + LINE_BAND / 2) as f32) / LINE_PITCH as f32).round();
        if let Some(slot) = (k >= 0.0).then(|| slots.get_mut(k as usize)).flatten() {
            slot.push(l);
        }
    }
    slots
        .into_iter()
        .map(|mut parts| {
            parts.sort_by(|a, b| a.x.total_cmp(&b.x));
            parts.iter().map(|p| p.text.trim()).collect::<Vec<_>>().join(" ")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    /// Crops of real 1920x1440 frames: name, message area inside the crop, EXP lines shown.
    const REAL: [(&str, (i32, i32, u32, u32), bool); 4] = [
        ("chat_exp_map.png", (4, 19, 580, 251), true),
        ("chat_exp_moved.png", (12, 26, 580, 251), true),
        ("chat_typing.png", (4, 19, 580, 251), false),
        ("chat_system.png", (4, 19, 580, 251), false),
    ];

    fn fill(w: u32, h: u32, c: [u8; 3]) -> Rgba {
        let mut img = Rgba::new(w, h);
        img.data.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[c[0], c[1], c[2], 255]));
        img
    }

    /// Bright, saturated noise like a sunny map, deterministic.
    fn noise(w: u32, h: u32) -> Rgba {
        let mut img = Rgba::new(w, h);
        let mut s = 0x2545_f491u32;
        for p in img.data.chunks_exact_mut(4) {
            for c in &mut p[..3] {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                *c = 120 + (s % 136) as u8;
            }
            p[3] = 255;
        }
        img
    }

    fn paste(dst: &mut Rgba, src: &Rgba, x: u32, y: u32) {
        for row in 0..src.h {
            let s = (row * src.w * 4) as usize;
            let d = (((y + row) * dst.w + x) * 4) as usize;
            dst.data[d..d + (src.w * 4) as usize].copy_from_slice(&src.data[s..s + (src.w * 4) as usize]);
        }
    }

    fn set(img: &mut Rgba, x: u32, y: u32, c: [u8; 3]) {
        let i = ((y * img.w + x) * 4) as usize;
        img.data[i..i + 3].copy_from_slice(&c);
    }

    /// Draws the chat frame around the interior `x0..x1` x `top..bottom` (`x1` = right line).
    fn draw_frame(img: &mut Rgba, x0: u32, x1: u32, top: u32, bottom: u32, typing: bool) {
        for x in x1 - 4 - TOP_LINE - 30..=x1 - 4 {
            set(img, x, top - 1, WHITE);
        }
        set(img, x1 - 2, top - 1, GRAY);
        set(img, x1 - 1, top, GRAY);
        for y in top..bottom + if typing { 0 } else { 20 } {
            set(img, x0 - 1, y, WHITE);
            if y > top {
                set(img, x1, y, GRAY);
            }
        }
        for x in x0..x1 + 1 {
            set(img, x, bottom, if typing { [239, 239, 239] } else { GRAY });
        }
    }

    /// An extra chat window like the player's "Kampfmeldung": the borders end just above the
    /// bottom line, which starts after the rounded corners (as measured on 1920x1440 frames).
    fn draw_extra(img: &mut Rgba, x0: u32, x1: u32, top: u32, bottom: u32) {
        for x in x1 - 4 - TOP_LINE - 30..=x1 - 4 {
            set(img, x, top - 1, WHITE);
        }
        set(img, x1 - 2, top - 1, GRAY);
        set(img, x1 - 1, top, GRAY);
        for y in top..bottom - 1 {
            set(img, x0 - 1, y, WHITE);
            if y > top {
                set(img, x1, y, GRAY);
            }
        }
        set(img, x0, bottom - 1, GRAY);
        set(img, x1 - 2, bottom - 1, GRAY);
        for x in x0 + 1..x1 - 2 {
            set(img, x, bottom, GRAY);
        }
    }

    fn yellow_lines(img: &mut Rgba, x: u32, y: u32) {
        for yy in y..y + 3 {
            for xx in x..x + 40 {
                set(img, xx, yy, [255, 255, 0]);
            }
        }
    }

    #[test]
    fn battle_log_window_before_the_main_chat() {
        let mut img = fill(900, 700, [40, 40, 36]);
        // Main chat at the bottom, the battle log above it (areas as on the player's PC).
        draw_frame(&mut img, 5, 600, 420, 671, false);
        draw_extra(&mut img, 2, 299, 300, 377);
        let boxes = find_chat_boxes(&img);
        assert_eq!(boxes, vec![((5, 420, 583, 251), false), ((2, 300, 285, 77), true)]);
        assert_eq!(find_chat_box(&img), Some((5, 420, 583, 251)));
        // No EXP lines anywhere: the main chat.
        assert_eq!(find_battle_box(&img, None), Some((5, 420, 583, 251)));
        // EXP lines in both: the battle log, and it stays there.
        yellow_lines(&mut img, 20, 440);
        yellow_lines(&mut img, 20, 310);
        let battle = (2, 300, 285, 77);
        assert_eq!(find_battle_box(&img, None), Some(battle));
        assert_eq!(find_battle_box(&img, Some((5, 420, 583, 251))), Some(battle));
        let mut items_only = img.clone();
        for yy in 310..313 {
            for xx in 20..60 {
                set(&mut items_only, xx, yy, [0, 255, 255]);
            }
        }
        assert_eq!(find_battle_box(&items_only, Some(battle)), Some(battle));
        // Read from the main chat so far and no battle log with EXP: it stays the main chat.
        assert_eq!(find_battle_box(&items_only, Some((5, 420, 583, 251))), Some((5, 420, 583, 251)));
    }

    #[test]
    fn finds_message_area_in_real_frames() {
        crate::skip_without_fixtures!();
        for (name, area, exp) in REAL {
            let img = fixture(name);
            assert_eq!(find_chat_box(&img), Some(area), "{name}");
            let (x, y, w, h) = area;
            assert_eq!(has_exp_lines(&img.crop(x, y, w, h)), exp, "{name}");
        }
    }

    #[test]
    fn found_anywhere_on_bright_maps() {
        crate::skip_without_fixtures!();
        let chat = fixture("chat_exp_map.png");
        for (x, y) in [(0, 0), (700, 37), (1310, 1146)] {
            let mut frame = noise(1920, 1440);
            paste(&mut frame, &chat, x, y);
            assert_eq!(find_chat_box(&frame), Some((x as i32 + 4, y as i32 + 19, 580, 251)), "at {x},{y}");
        }
    }

    #[test]
    fn resized_window_and_typing_state() {
        let mut frame = noise(900, 500);
        draw_frame(&mut frame, 50, 400, 100, 160, false);
        assert_eq!(find_chat_box(&frame), Some((50, 100, 400 - 12 - 50, 60)));
        let mut frame = fill(900, 500, [20, 20, 30]);
        draw_frame(&mut frame, 101, 880, 200, 460, true);
        assert_eq!(find_chat_box(&frame), Some((101, 200, 880 - 12 - 101, 260)));
    }

    #[test]
    fn no_false_positives() {
        crate::skip_without_fixtures!();
        for frame in [noise(1920, 1440), fill(800, 600, WHITE), fill(800, 600, GRAY), fill(800, 600, [0, 0, 0])] {
            assert_eq!(find_chat_box(&frame), None);
        }
        let damaged = |f: &dyn Fn(&mut Rgba)| {
            let mut img = fixture("chat_exp_map.png");
            f(&mut img);
            find_chat_box(&img)
        };
        let black = [0, 0, 0];
        // Right line interrupted (another window on top), no corner, no top line, no left line.
        assert_eq!(damaged(&|i| (40..60).for_each(|y| set(i, 596, y, black))), None);
        assert_eq!(damaged(&|i| set(i, 595, 19, black)), None);
        assert_eq!(damaged(&|i| set(i, 560, 18, black)), None);
        assert_eq!(damaged(&|i| (19..290).for_each(|y| set(i, 3, y, black))), None);
        // No bottom line and no input bar.
        assert_eq!(damaged(&|i| (0..610).for_each(|x| set(i, x, 270, black))), None);
        // Too small to be the chat.
        let mut frame = noise(600, 400);
        draw_frame(&mut frame, 50, 400, 100, 130, false);
        assert_eq!(find_chat_box(&frame), None);
    }

    #[test]
    fn text_mask_keeps_exactly_the_text() {
        crate::skip_without_fixtures!();
        let img = fixture("chat_exp_map.png");
        let area = img.crop(4, 19, 580, 251);
        let mask = text_mask(&area);
        let text = area.data.chunks_exact(4).filter(|p| p[..3] == [255, 255, 0]).count();
        assert_eq!(mask.data.iter().filter(|v| **v == 0).count(), text);
        let rows: Vec<bool> = (0..mask.h).map(|y| (0..mask.w).any(|x| mask.data[(y * mask.w + x) as usize] == 0)).collect();
        let lines = rows.windows(2).filter(|w| !w[0] && w[1]).count() + rows[0] as usize;
        assert_eq!(lines, 16);
        let (g, s) = prepare_text(&area, 3, 2600);
        assert_eq!((g.w, g.h, s), (580 * 3 + 48, 251 * 3 + 48, 3));
        assert_eq!(prepare_text(&area, 3, 1200).1, 2);
    }

    fn tl(text: &str, x: f32, y: f32) -> TextLine {
        TextLine { text: text.into(), x, y, w: 100.0, h: 30.0 }
    }

    #[test]
    fn ocr_lines_land_in_their_slots() {
        assert_eq!(line_slots(251), 16);
        assert_eq!(line_slots(15), 0);
        // Factor 3, 24 px padding: slot k has its glyph band at y = 24 + (6 + 15k) * 3, 30 px tall.
        let band = |k: f32| 24.0 + (6.0 + 15.0 * k) * 3.0;
        let lines = [
            tl("1056' EXP received", 30.0, band(0.0)),
            tl("received", 200.0, band(2.0) + 2.0),
            tl("'212' Job EXP", 30.0, band(2.0)),
            tl("617' EXP received", 30.0, band(15.0) - 4.0),
            tl("stray", 30.0, band(17.0)),
        ];
        let slots = slot_lines(&lines, 3, 251);
        assert_eq!(slots.len(), 16);
        assert_eq!(slots[0], "1056' EXP received");
        assert_eq!(slots[1], "");
        assert_eq!(slots[2], "'212' Job EXP received");
        assert_eq!(slots[15], "617' EXP received");
        assert_eq!(slots.iter().filter(|s| !s.is_empty()).count(), 3);
    }

    #[test]
    fn damage_numbers_do_not_reach_the_ocr() {
        let mut area = Rgba::new(120, 40);
        // Thin text: a 1 px yellow line.
        for x in 5..60 {
            let i = (10 * 120 + x) * 4;
            area.data[i..i + 4].copy_from_slice(&[255, 255, 0, 255]);
        }
        // A thick yellow digit stroke (8 px wide).
        for y in 5..35 {
            for x in 80..88 {
                let i = (y * 120 + x) * 4;
                area.data[i..i + 4].copy_from_slice(&[255, 230, 40, 255]);
            }
        }
        let m = text_mask(&area);
        assert!((5..60).all(|x| m.data[10 * 120 + x] == 0), "Text muss bleiben");
        assert!((5..35).all(|y| (80..88).all(|x| m.data[y * 120 + x] == 255)), "Schadenszahl muss weg");
    }

    #[test]
    fn open_tab_from_frame_line() {
        let mut f = Rgba::new(300, 60);
        let mut line = |x0: u32, x1: u32| {
            for x in x0..x1 {
                let i = ((29 * 300 + x) * 4) as usize;
                f.data[i..i + 4].copy_from_slice(&[206, 206, 206, 255]);
            }
        };
        line(127, 290);
        assert_eq!(first_tab_open(&f, (4, 30, 280, 20)), Some(true));
        let mut g = Rgba::new(300, 60);
        for x in 4..126 {
            let i = ((29 * 300 + x) * 4) as usize;
            g.data[i..i + 4].copy_from_slice(&[206, 206, 206, 255]);
        }
        assert_eq!(first_tab_open(&g, (4, 30, 280, 20)), Some(false));
        assert_eq!(first_tab_open(&Rgba::new(300, 60), (4, 30, 280, 20)), None);
    }
}
