//! Pixel-only detection of the RO Zero chat window and helpers that turn its message area into
//! clean OCR input.
//!
//! The message area of the chat window is framed by a 1 px white line on the left, a 1 px gray
//! (140,140,140) line on the right that meets a white top line through a diagonal corner, and at the
//! bottom either a gray line (above "Press the Enter key…") or the bright input bar while typing.
//! A battle log dragged out into a window of its own has the same frame, with the side lines
//! ending two rows above the bottom line. The scrollbar sits in the 12 px just inside the right
//! line. Chat text is drawn in flat colours (EXP lines pure yellow) on top of the darkened map, so
//! a brightness key separates it exactly. The player may size the chat from one line to the whole
//! game window.

use crate::imageops::{scale_and_pad, Gray, Rgba, OCR_PAD};
use crate::pixel;
use crate::TextLine;
use std::borrow::Cow;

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
/// One text line (15 px) is enough to be found, and any size up to the whole game window (8K
/// wide); the other checks (corner, top line, bottom line) keep other windows out.
const MIN_H: u32 = 14;
const MIN_W: u32 = 120;
const MAX_W: u32 = 7680;
/// Length of the white top line that must be visible left of the corner. The tabs take the
/// left of the top edge (the battle log in a window of its own: one tab, 91 px), so a narrow
/// box shows little of the line.
const TOP_LINE: u32 = 30;
/// Darkest any channel of chat text gets; the map behind the chat is dimmed well below this.
const TEXT_MIN: u8 = 200;
/// Yellow pixels needed before the area counts as showing EXP lines (one line has ~250).
const MIN_EXP_PX: usize = 60;
/// Text lines sit at fixed rows: glyph band `LINE_TOP + k * LINE_PITCH`, `LINE_BAND` px tall.
const LINE_TOP: u32 = 6;
const LINE_PITCH: u32 = 15;
const LINE_BAND: u32 = 10;
/// Most line slots and pixels of width one OCR pass reads (see `read_part`): a normal chat
/// (16 lines, 580 px) is read whole, a bigger one only where its newest lines are. More would
/// cost OCR time with every client and make the OCR scale its picture down.
pub const READ_SLOTS: u32 = 20;
pub const READ_W: u32 = 640;
/// Bright pixels in a slot's band that count as a line of text there.
const SLOT_TEXT_PX: usize = 12;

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

/// Tallest piece of a frame line the game's mouse pointer hides: the client draws its own pointer
/// where the mouse last was and leaves it there (an arrow of 21 rows).
const POINTER_H: u32 = 26;

/// Like `run_down`, across one gap of at most `POINTER_H` rows where the line goes on below:
/// Milkshake's pointer lay on the left line of his chat on 16.11.2026, rows 1020 to 1040, the
/// line ended above the bottom line at 1026, and no chat was found as long as the mouse rested
/// there (ten minutes of hunting without one EXP line read). The bottom line and the corner are
/// checked as for every window, so a gap alone makes no chat.
fn run_down_gapped(img: &Rgba, x: u32, y: u32, c: [u8; 3]) -> u32 {
    let first = run_down(img, x, y, c);
    let end = y + first;
    (1..=POINTER_H)
        .map(|g| end + g)
        .take_while(|&yy| yy < img.h)
        .find(|&yy| near(img.px(x, yy), c))
        .map_or(first, |yy| yy - y + run_down(img, x, yy, c))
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
/// top `top`, given where the two border runs end (exclusive), or `None` if no bottom is found.
fn bottom_edge(img: &Rgba, l: u32, r: u32, top: u32, left_end: u32, right_end: u32) -> Option<u32> {
    let (li, gray) = (l as i64, |p: [u8; 4]| near(p, GRAY));
    // Normal state: a gray line runs exactly from the left border to the right border. In a
    // battle log dragged out into a window of its own the side lines stop two rows above it.
    for y in top + MIN_H..left_end.min(right_end) + 3 {
        let yi = y as i64;
        // The line must not run on to the left (then `l` is no border but something inside):
        // the chat window's left line crosses it, the window's diagonal corner meets it one row
        // up, else nothing gray lies left of it.
        let crosses = is_at(img, li, yi, WHITE);
        let corner = !is_at(img, li + 1, yi, GRAY) && is_at(img, li + 1, yi - 1, GRAY);
        let open = !is_at(img, li - 1, yi, GRAY) && !is_at(img, li, yi, GRAY);
        if (crosses || corner || open) && row_share(img, y, l + 1, r + 1, gray) >= 0.95 {
            return Some(y);
        }
    }
    // Typing state: both borders stop at the same row and the bright input bar follows, right
    // there or, the white input bar with two round buttons on its right, one dark row lower
    // (I-Farm-Everything, Knechtus_Maximus and others, 17.10.2026).
    let bright = |p: [u8; 4]| p[..3].iter().all(|&v| v >= TEXT_MIN);
    if left_end == right_end && (left_end..=left_end + 1).any(|y| row_share(img, y, l + 1, r, bright) >= 0.9) {
        return Some(left_end);
    }
    // An extra chat window (e.g. one only for the battle messages) has no input bar: both borders
    // stop together and the gray bottom line follows right after its rounded corners.
    let end = left_end.min(right_end);
    (left_end.abs_diff(right_end) <= 1 && r > l + 4)
        .then(|| (end..end + 3).find(|&y| row_share(img, y, l + 2, r - 1, gray) >= 0.95))
        .flatten()
}

/// The interior top of a message area whose right end another window covers, for the right line
/// seen from `gray_top` down: the nearest row above it under a white top line that is to be seen
/// up to the scrollbar. OnlyAutoHunt's inventory lay 5 px over the top right corner of his
/// "Kampfmeldung" window on 20.10.2026 (the right line seen only below the inventory, the text
/// whole): its EXP went uncounted for six hours. Only what lies right of the text (scrollbar and
/// frame) may be covered; the left line, the bottom and the ends of the side lines are checked as
/// for every window. Both lines are lines: the right one 1 px wide (the grey stones of the market
/// beside a battle log made it 2 to 9 px too narrow or wide, 16.10.2026), the top one no white
/// surface (the white inside of the inventory next to a grey line of its grid looked like a chat).
fn covered_top(img: &Rgba, r: u32, gray_top: u32, gray_len: u32) -> Option<u32> {
    let x1 = r.checked_sub(SCROLLBAR_W)?;
    let x0 = x1.checked_sub(TOP_LINE)?;
    let alone = (gray_top..gray_top + gray_len).filter(|&y| !is_at(img, r as i64 - 1, y as i64, GRAY) && !is_at(img, r as i64 + 1, y as i64, GRAY)).count();
    if alone * 10 < gray_len as usize * 9 {
        return None;
    }
    let line = |y: u32| (x0..=x1).all(|x| near(img.px(x, y), WHITE));
    let open = |y: u32| (x0..=x1).filter(|&x| near(img.px(x, y), WHITE)).count() as u32 * 2 <= TOP_LINE;
    (2..=gray_top).rev().find(|&t| line(t - 1) && open(t) && open(t - 2))
}

/// Finds the chat message area: `(x, y, w, h)` inside the frame lines, without the scrollbar.
/// Every frame line, the corner and the bottom must be present at matching positions, so other
/// windows and bright maps do not produce a box; a chat covered where its text is yields `None`
/// (a window over the right end of its frame only does not, see `covered_top`). With several chat
/// windows open, the largest one.
pub fn find_chat_box(frame: &Rgba) -> Option<(i32, i32, u32, u32)> {
    find_chat_boxes(frame).into_iter().next()
}

/// Every chat message area in the frame, largest first. The battle log can be a window of its
/// own (a tab dragged out of the chat), often small, next to the big general chat.
pub fn find_chat_boxes(frame: &Rgba) -> Vec<(i32, i32, u32, u32)> {
    // Each area with whether its corner was seen.
    let mut all: Vec<((i32, i32, u32, u32), bool)> = Vec::new();
    for (r, gray_top, gray_len) in gray_columns(frame) {
        if r < MIN_W.max(TOP_LINE + 5) || gray_top < 2 {
            continue;
        }
        let ri = r as i64;
        // The right line starts one row below the corner; gray map pixels right above it make
        // the run start higher.
        let corner_at = |top: u32| {
            let corner = is_at(frame, ri - 1, top as i64, GRAY) && is_at(frame, ri - 2, top as i64 - 1, GRAY);
            // The white line ends at r - 4 or r - 3; its last pixel is left out, softened edges
            // dim it most.
            corner && (r - 5 - TOP_LINE..=r - 5).all(|x| is_at(frame, x as i64, top as i64 - 1, WHITE))
        };
        // Grey pixels of the map right above the line make its run start higher, by any number of
        // rows: every row of the run may be the corner's, as long as the line below it is long
        // enough. Up to 1.3.293 the corner was looked for only one row around the run's start. On
        // 19.11.2026 the pavement of Al De Baran lay behind Knechtus_Maximus's battle log, two of
        // its pixels above the corner as grey as the line ((131,140,132) and (136,141,133) over
        // the corner's (148,148,140)): the run began at row 1233, the corner was at 1235, one row
        // too low, and the window with its EXP lines in plain sight was "not detected".
        let corner = (gray_top - 1..gray_top + gray_len).filter(|t| t + MIN_H <= gray_top + gray_len).find(|&t| corner_at(t));
        let Some(top) = corner.or_else(|| covered_top(frame, r, gray_top, gray_len)) else { continue };
        // Nearest long white column first; inner false borders fail the bottom check. Only when
        // no column gives a window with its lines as they are, the lines across a piece the mouse
        // pointer hides (`run_down_gapped`): every window found without that stays as it was.
        let search = |gapped: bool| {
            (r.saturating_sub(MAX_W)..=r - MIN_W).rev().find_map(|l| {
                let left_len = run_down(frame, l, top, WHITE);
                if left_len < MIN_H {
                    return None;
                }
                let (mut left_end, mut right_end) = (top + left_len, gray_top + gray_len);
                if gapped {
                    let ends = (top + run_down_gapped(frame, l, top, WHITE), gray_top + run_down_gapped(frame, r, gray_top, GRAY));
                    if ends == (left_end, right_end) {
                        return None;
                    }
                    (left_end, right_end) = ends;
                }
                let bottom = bottom_edge(frame, l, r, top, left_end, right_end)?;
                // Without its corner the right line is only its own where the bottom line reaches
                // it: the grey stones of the market 9 px right of a battle log's own line passed
                // the bottom's share (16.10.2026), and made it that much wider.
                if corner.is_none() && !(r - 5..=r - 3).all(|x| is_at(frame, x as i64, bottom as i64, GRAY)) {
                    return None;
                }
                Some((l as i32 + 1, top as i32, r - SCROLLBAR_W - l - 1, bottom - top))
            })
        };
        let found = search(false).or_else(|| search(true));
        if let Some(area) = found {
            // One frame yields one area per right line; overlapping finds are the same window,
            // the one with its corner seen before one without.
            let seen = corner.is_some();
            let overlaps = |(b, _): &((i32, i32, u32, u32), bool)| {
                let (ax1, ay1, bx1, by1) = (area.0 + area.2 as i32, area.1 + area.3 as i32, b.0 + b.2 as i32, b.1 + b.3 as i32);
                area.0 < bx1 && b.0 < ax1 && area.1 < by1 && b.1 < ay1
            };
            match all.iter().position(overlaps) {
                Some(i) if (seen, area.2 * area.3) > (all[i].1, all[i].0 .2 * all[i].0 .3) => all[i] = (area, seen),
                Some(_) => {}
                None => all.push((area, seen)),
            }
        }
    }
    all.sort_by_key(|a| std::cmp::Reverse(a.0 .2 * a.0 .3));
    all.into_iter().map(|a| a.0).collect()
}

/// Columns right of a covered window's left line where its EXP lines must show yellow (see
/// `find_covered_logs`): the start of each line ("2184 Base EXP …"), to be seen when the rest of
/// it is covered.
const COVERED_LOOK: u32 = 40;

/// Horizontal runs `(y, x, len)` of the gray frame colour that are at least `MIN_W` long.
fn gray_rows(img: &Rgba) -> Vec<(u32, u32, u32)> {
    let mut out = Vec::new();
    for y in 0..img.h {
        let mut run = 0u32;
        for x in 0..=img.w {
            if x < img.w && near(img.px(x, y), GRAY) {
                run += 1;
            } else {
                if run >= MIN_W {
                    out.push((y, x - run, run));
                }
                run = 0;
            }
        }
    }
    out
}

/// Number of consecutive pixels of colour `c` starting at (x, y) going up.
fn run_up(img: &Rgba, x: u32, y: u32, c: [u8; 3]) -> u32 {
    (0..=y).rev().take_while(|&yy| near(img.px(x, yy), c)).count() as u32
}

/// Battle logs whose right end lies under another game window, which `find_chat_boxes` cannot
/// take (it starts from the right line): seen by the bottom left of their frame (the white left
/// line, its rounded corner, the gray bottom line), with the yellow of EXP lines right beside the
/// left line, and the right line not to be seen as long as the left one. `(x, y, w, h)` from the
/// left line to where the bottom line ends, the areas `find_chat_boxes` found (`found`) left out.
/// OnlyAutoHunt on 3.11.2026 from about 16:27: his Skill Tree window lay over all of his
/// "Kampfmeldung" window but its first 58 px and its bottom rows; for hours no EXP was counted,
/// and the tracker told only that no chat window showed EXP lines.
pub fn find_covered_logs(frame: &Rgba, found: &[(i32, i32, u32, u32)]) -> Vec<(i32, i32, u32, u32)> {
    let mut out: Vec<(i32, i32, u32, u32)> = Vec::new();
    for (y, x0, len) in gray_rows(frame) {
        // The rounded corner: the left line two columns left of the bottom line ends two rows
        // above it, one gray pixel between.
        let (Some(l), true) = (x0.checked_sub(2), y >= MIN_H + 2) else { continue };
        let (li, yi) = (l as i64, y as i64);
        if !is_at(frame, li + 1, yi - 1, GRAY) || is_at(frame, li, yi - 1, WHITE) || !is_at(frame, li, yi - 2, WHITE) {
            continue;
        }
        let left_len = run_up(frame, l, y - 2, WHITE);
        if left_len < MIN_H {
            continue;
        }
        let top = y - 1 - left_len;
        // The right line rises from the other rounded corner as far as the left one; else the bottom
        // line ends at another window, or something lies over the right line.
        let end = x0 + len;
        let right_len = if is_at(frame, end as i64, yi - 1, GRAY) && end + 1 < frame.w { run_up(frame, end + 1, y - 2, GRAY) } else { 0 };
        if right_len + 2 >= left_len {
            continue;
        }
        let area = (l as i32 + 1, top as i32, end - l - 1, y - top);
        let taken = |b: &(i32, i32, u32, u32)| area.0 < b.0 + b.2 as i32 && b.0 < area.0 + area.2 as i32 && area.1 < b.1 + b.3 as i32 && b.1 < area.1 + area.3 as i32;
        if found.iter().any(taken) || out.iter().any(taken) {
            continue;
        }
        if has_exp_lines(&frame.crop(area.0, area.1, COVERED_LOOK.min(area.2), area.3)) {
            out.push(area);
        }
    }
    out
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
    // The tabs of a narrower box are not where this looks.
    if area.2 < 240 {
        return None;
    }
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
    prepare_mask(text_mask(area), scale, max_dim)
}

/// `prepare_text` for a text mask already made.
pub fn prepare_mask(mask: Gray, scale: u32, max_dim: u32) -> (Gray, u32) {
    scale_and_pad(mask, scale, max_dim, 255)
}

/// Fingerprint of a text mask: it changes with the text only, not with the map moving behind the
/// window's see-through background (that never reaches the text brightness).
pub fn mask_fingerprint(mask: &Gray) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ ((mask.w as u64) << 32 | mask.h as u64);
    for b in &mask.data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Number of whole text lines a message area of height `h` shows.
pub fn line_slots(h: u32) -> usize {
    h.checked_sub(LINE_TOP + LINE_BAND).map_or(0, |free| (free / LINE_PITCH + 1) as usize)
}

/// Whether line slot `k` of the message area shows text (in its left `READ_W` pixels).
fn slot_has_text(area: &Rgba, k: u32) -> bool {
    let (y0, w) = (LINE_TOP + k * LINE_PITCH, area.w.min(READ_W));
    let bright = |&(x, y): &(u32, u32)| area.px(x, y)[..3].iter().any(|&v| v >= TEXT_MIN);
    (y0..(y0 + LINE_BAND).min(area.h)).flat_map(|y| (0..w).map(move |x| (x, y))).filter(bright).take(SLOT_TEXT_PX).count() == SLOT_TEXT_PX
}

/// The part of a message area the OCR reads: all of it while it has at most `READ_SLOTS` line
/// slots and `READ_W` pixels of width (the chat as the game opens it), else its left `READ_W`
/// pixels (EXP and item lines are short) and `READ_SLOTS` slots ending with the lowest slot that
/// shows text: the newest lines, at the bottom of a full battle log, higher up in one that is not
/// full yet. The part starts at a slot boundary, so `slot_lines` numbers its lines like those
/// of a box of its height; the last rows of the line above it are blanked.
pub fn read_part(area: &Rgba) -> Cow<'_, Rgba> {
    read_part_n(area, READ_SLOTS, READ_W)
}

/// `read_part` with at most `max_slots` line slots and `max_w` pixels of width: of a window that
/// shows only pickups, or EXP lines in many lines, its newest lines are enough, and fewer lines
/// cost the OCR less.
pub fn read_part_n(area: &Rgba, max_slots: u32, max_w: u32) -> Cow<'_, Rgba> {
    let (max_slots, max_w) = (max_slots.max(1), max_w.max(1));
    let slots = line_slots(area.h) as u32;
    if slots <= max_slots && area.w <= max_w {
        return Cow::Borrowed(area);
    }
    let w = area.w.min(max_w);
    if slots <= max_slots {
        return Cow::Owned(area.crop(0, 0, w, area.h));
    }
    let last = (0..slots).rev().find(|&k| slot_has_text(area, k)).unwrap_or(slots - 1);
    let first = (last + 1).saturating_sub(max_slots);
    let top = first * LINE_PITCH;
    // Down to the end of the band of the part's last slot, with a few rows to spare.
    let h = (max_slots * LINE_PITCH + LINE_TOP + LINE_BAND - LINE_PITCH + 4).min(area.h - top);
    let mut part = area.crop(0, top as i32, w, h);
    if top > 0 {
        for p in part.data[..(LINE_TOP / 2 * w * 4) as usize].chunks_exact_mut(4) {
            p[..3].fill(0);
        }
    }
    Cow::Owned(part)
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
    /// `chat_input_buttons_de.png`: I-Farm-Everything's German chat with the white input bar with
    /// two round buttons one dark row below the borders (17.10.2026), its pickup line "Hochrangiges
    /// Zeichen des Felsenzwergs x 1 erhalten"; the yellow lines are other players' finds.
    const REAL: [(&str, (i32, i32, u32, u32), bool); 5] = [
        ("chat_exp_map.png", (4, 19, 580, 251), true),
        ("chat_exp_moved.png", (12, 26, 580, 251), true),
        ("chat_typing.png", (4, 19, 580, 251), false),
        ("chat_system.png", (4, 19, 580, 251), false),
        ("chat_input_buttons_de.png", (4, 19, 580, 251), true),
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

    /// Goldpiggies's client: the battle log ("Kampfmeldung") dragged out into a small window above
    /// the general chat, whose lines end two rows above its bottom line. (The capture of it,
    /// `chat_two_windows.png`, never came into the test data; a test on it failed from the start
    /// and went in 1.3.168. The windows are drawn as measured on it.)
    #[test]
    fn battle_log_window_before_the_main_chat() {
        let mut img = fill(900, 700, [40, 40, 36]);
        // Main chat at the bottom, the battle log above it (areas as on the player's PC). Which
        // one gives EXP and which items is learnt by reading them (see `chatwins`).
        draw_frame(&mut img, 5, 600, 420, 671, false);
        draw_extra(&mut img, 2, 299, 300, 377);
        let boxes = find_chat_boxes(&img);
        assert_eq!(boxes, vec![(5, 420, 583, 251), (2, 300, 285, 77)]);
        assert_eq!(find_chat_box(&img), Some((5, 420, 583, 251)));
    }

    /// Knechtus_Maximus's battle log in Al De Baran on 19.11.2026 (1920x1440, the window at 4,
    /// 1235): the grey pavement behind it, three pixels in the column of its right line as grey
    /// as the line, right above it (colours as measured in the picture). The window is found
    /// where it is without them.
    #[test]
    fn grey_stones_above_the_right_line_hide_no_chat() {
        let mut img = fill(700, 300, [96, 100, 96]);
        draw_extra(&mut img, 4, 596, 60, 241);
        let plain = find_chat_boxes(&img);
        assert_eq!(plain, vec![(4, 60, 580, 181)]);
        for (row, c) in [(60, [148, 148, 140]), (59, [136, 141, 133]), (58, [131, 140, 132])] {
            set(&mut img, 596, row, c);
        }
        assert_eq!(find_chat_boxes(&img), plain);
        // And with the stones a long way up the column.
        for row in 20..58 {
            set(&mut img, 596, row, [138, 142, 136]);
        }
        assert_eq!(find_chat_boxes(&img), plain);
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

    /// OnlyAutoHunt's "Kampfmeldung" window on 20.10.2026 (a crop of the 1920x1440 frame from
    /// y 740), his inventory 5 px over its top right corner: the right line to be seen only below
    /// the inventory, the text whole. Its EXP went unread for six hours.
    #[test]
    fn a_window_over_the_corner_of_the_frame_hides_no_text() {
        crate::skip_without_fixtures!();
        let img = fixture("chat_corner_covered.png");
        assert_eq!(find_chat_boxes(&img), vec![(23, 132, 330, 152)]);
        assert!(has_exp_lines(&img.crop(23, 132, 330, 152)));
        // The inventory (I-Farm-Everything's at 02:06:11 on 20.10.2026, a crop of the frame from
        // 700, 850): white inside, grey lines in its grid, no top line of a chat.
        assert_eq!(find_chat_boxes(&fixture("chat_not_inventory.png")), vec![]);
        // A battle log beside the grey stones of the market (16.10.2026 16:08:03, a crop of the
        // frame from y 990), its corner to be seen: its own right line, not a stone beside it.
        assert_eq!(find_chat_boxes(&fixture("chat_beside_grey_stones.png")), vec![(25, 53, 286, 77)]);
    }

    /// Milkshake's chat on 16.11.2026 (classic look, 1680x1050, a crop from y 850): the game's
    /// lilac mouse pointer rests on its left line from row 170 to 190, right across the bottom
    /// line at 176 (1026 in the frame). Found across that gap, its EXP lines shown; with the
    /// line painted whole again the same area.
    #[test]
    fn the_mouse_pointer_on_a_frame_line_hides_no_chat() {
        crate::skip_without_fixtures!();
        let img = fixture("chat_pointer_on_line.png");
        let boxes = find_chat_boxes(&img);
        let Some(&(x, y, w, h)) = boxes.first() else { panic!("kein Chat gefunden") };
        assert_eq!((x, w, y + h as i32), (4, 580, 176), "{boxes:?}");
        assert!(h >= 60, "{boxes:?}");
        assert!(has_exp_lines(&img.crop(x, y, w, h)));
        let mut whole = img.clone();
        for yy in 170..=190u32 {
            let i = ((yy * whole.w + 3) * 4) as usize;
            whole.data[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            let j = ((yy * whole.w + 4) * 4) as usize;
            whole.data[j..j + 4].copy_from_slice(&[0, 0, 0, 255]);
        }
        assert_eq!(find_chat_boxes(&whole).first(), boxes.first());
    }

    /// OnlyAutoHunt on 3.11.2026 at 22:01 and 21:33 (crops of the 1920x1440 frames from y 980):
    /// his Skill Tree over all of his "Kampfmeldung" window but its first 58 px and its bottom
    /// rows, the general chat below it with buffs only. The battle log cannot be read, but is to
    /// be told as covered; a window that `find_chat_boxes` takes is not, also when something lies
    /// over its corner.
    #[test]
    fn a_battle_log_under_another_window_is_seen_as_covered() {
        crate::skip_without_fixtures!();
        for name in ["chat_log_under_skilltree.png", "chat_log_under_skilltree_items.png"] {
            let img = fixture(name);
            let found = find_chat_boxes(&img);
            assert_eq!(found, vec![(4, 255, 580, 181)], "{name}: nur der allgemeine Chat");
            assert_eq!(find_covered_logs(&img, &found), vec![(50, 45, 297, 92)], "{name}");
        }
        for name in ["chat_corner_covered.png", "chat_beside_grey_stones.png", "chat_not_inventory.png", "chat_exp_map.png", "chat_typing.png", "chat_input_buttons_de.png"] {
            let img = fixture(name);
            assert_eq!(find_covered_logs(&img, &find_chat_boxes(&img)), vec![], "{name}");
        }
        for frame in [noise(1920, 1440), fill(800, 600, WHITE), fill(800, 600, GRAY), fill(800, 600, [0, 0, 0])] {
            assert_eq!(find_covered_logs(&frame, &[]), vec![]);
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
        // No top line, no left line.
        assert_eq!(damaged(&|i| set(i, 575, 18, black)), None);
        assert_eq!(damaged(&|i| (19..290).for_each(|y| set(i, 3, y, black))), None);
        // Another window over the top right of the text, top line and corner with it: not found.
        assert_eq!(damaged(&|i| (10..60).for_each(|y| (560..=600).for_each(|x| set(i, x, y, black)))), None);
        // Only the right line or its corner hidden (another window over the end of the frame, the
        // text whole): still the chat (see `covered_top`).
        assert_eq!(damaged(&|i| (40..60).for_each(|y| set(i, 596, y, black))), Some((4, 19, 580, 251)));
        assert_eq!(damaged(&|i| set(i, 595, 19, black)), Some((4, 19, 580, 251)));
        // No bottom line and no input bar.
        assert_eq!(damaged(&|i| (0..610).for_each(|x| set(i, x, 270, black))), None);
        // A chat made as small as it goes (two lines) is still the chat; less than a line is not.
        let mut frame = noise(600, 400);
        draw_frame(&mut frame, 50, 400, 100, 130, false);
        assert_eq!(find_chat_box(&frame), Some((50, 100, 400 - 12 - 50, 30)));
        let mut frame = noise(600, 400);
        draw_frame(&mut frame, 50, 400, 100, 110, false);
        assert_eq!(find_chat_box(&frame), None);
    }

    /// The two looks of a message area, measured on the real captures.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Look {
        /// The chat window (`chat_exp_map.png`): two tabs (123 px each) left of the white top
        /// line, the first one open (a gap in the line); the side lines run on past the gray line
        /// above "Press the Enter key…"; the window's background darkens the map a lot.
        Chat,
        /// The battle log dragged out into a window of its own (`chat_two_windows.png`): one
        /// 91 px tab, the side lines end two rows above the bottom line, which meets them
        /// through diagonal corners; the map shows through more.
        Window,
    }

    fn put(img: &mut Rgba, x: i64, y: i64, c: [u8; 3]) {
        if x >= 0 && y >= 0 && x < img.w as i64 && y < img.h as i64 {
            set(img, x as u32, y as u32, c);
        }
    }

    /// The see-through background of a window: the map under `x0..x1` x `y0..y1`, darkened.
    fn dim(img: &mut Rgba, (x0, y0, x1, y1): (i64, i64, i64, i64), keep: f32) {
        for y in y0.max(0)..y1.min(img.h as i64) {
            for x in x0.max(0)..x1.min(img.w as i64) {
                let i = ((y as u32 * img.w + x as u32) * 4) as usize;
                img.data[i..i + 3].iter_mut().for_each(|c| *c = (*c as f32 * keep) as u8);
            }
        }
    }

    /// A line of text like the chat font: 1 px strokes, 9 rows tall, starting at row `y`; rows
    /// from `clip` on are cut off (the window shows text only inside its frame).
    fn text_clip(img: &mut Rgba, x: i64, y: i64, len: i64, c: [u8; 3], clip: i64) {
        let mut dot = |x: i64, y: i64| {
            if y < clip {
                put(img, x, y, c);
            }
        };
        for k in 0..len {
            dot(x + k, y + 4);
            if k % 3 == 0 {
                (0..9).for_each(|dy| dot(x + k, y + dy));
            }
        }
    }

    fn text(img: &mut Rgba, x: i64, y: i64, len: i64, c: [u8; 3]) {
        text_clip(img, x, y, len, c, i64::MAX);
    }

    /// Draws a chat of `look` whose message area is `(x, y, w, h)`, cut where it leaves the
    /// picture, with a yellow EXP line in each slot of `exp` and a white one in each of `white`.
    fn draw_chat(img: &mut Rgba, look: Look, (x, y, w, h): (u32, u32, u32, u32), exp: &[u32], white: &[u32]) {
        let (l, r, top, bottom) = (x as i64 - 1, (x + w + 12) as i64, y as i64, (y + h) as i64);
        let tab = [206, 206, 206];
        let line_top = match look {
            Look::Chat => {
                dim(img, (l - 3, top - 19, r + 4, bottom + 24), 0.25);
                for yy in top - 17..top {
                    [l, l + 123, l + 246].into_iter().for_each(|xx| put(img, xx, yy, tab));
                }
                (l..=l + 123).for_each(|xx| put(img, xx, top - 17, tab));
                (l + 125..=l + 244).for_each(|xx| put(img, xx, top - 16, tab));
                text(img, l + 20, top - 14, 70, WHITE);
                text(img, l + 140, top - 14, 90, WHITE);
                // Mail, settings and size buttons at the right of the tab row.
                for k in 0..6 {
                    for yy in top - 15..top - 5 {
                        (0..10).for_each(|xx| put(img, r - 95 + k * 15 + xx, yy, [70, 110, 220]));
                    }
                }
                (l + 123..=l + 246).for_each(|xx| put(img, xx, top - 1, tab));
                (l + 247..=r - 4).for_each(|xx| put(img, xx, top - 1, WHITE));
                (top..=bottom + 20).for_each(|yy| put(img, l, yy, WHITE));
                put(img, l, bottom + 21, [143, 143, 143]);
                (top + 1..=bottom + 22).for_each(|yy| put(img, r, yy, GRAY));
                (l + 1..=r).for_each(|xx| put(img, xx, bottom, GRAY));
                // "Press the Enter key to start chatting."
                text(img, l + 4, bottom + 6, 200, WHITE);
                LINE_TOP as i64
            }
            Look::Window => {
                dim(img, (l + 1, top, r, bottom), 0.6);
                dim(img, (l + 1, top - 16, l + 90, top), 0.6);
                dim(img, (r - 12, top, r, bottom), 0.1);
                (l + 2..=l + 87).for_each(|xx| put(img, xx, top - 17, WHITE));
                put(img, l + 1, top - 16, WHITE);
                put(img, l + 88, top - 17, GRAY);
                put(img, l + 89, top - 16, GRAY);
                (top - 15..top).for_each(|yy| put(img, l + 90, yy, GRAY));
                (top - 15..=bottom - 2).for_each(|yy| put(img, l, yy, WHITE));
                text(img, l + 5, top - 12, 75, WHITE);
                for k in 0..3 {
                    for yy in top - 14..top - 3 {
                        (0..11).for_each(|xx| put(img, r - 49 + k * 15 + xx, yy, [90, 120, 230]));
                    }
                }
                (l + 91..=r - 3).for_each(|xx| put(img, xx, top - 1, WHITE));
                (top + 1..=bottom - 2).for_each(|yy| put(img, r, yy, GRAY));
                put(img, r - 1, bottom - 1, GRAY);
                put(img, l + 1, bottom - 1, GRAY);
                (l + 2..=r - 2).for_each(|xx| put(img, xx, bottom, GRAY));
                // The handle to resize the window, in the corner above the scrollbar's end.
                for k in 0..4 {
                    put(img, r - 3 - k, bottom - 6 + k, WHITE);
                    put(img, r - 3 - k + 2, bottom - 6 + k + 2, WHITE);
                }
                8
            }
        };
        put(img, r - 2, top - 1, GRAY);
        put(img, r - 1, top, GRAY);
        // The scrollbar: arrows at both ends, the thumb near the bottom.
        for k in 0..4 {
            for xx in r - 7 - k..=r - 7 + k {
                put(img, xx, top + 2 + k, WHITE);
                put(img, xx, bottom - 12 - k, WHITE);
            }
        }
        for yy in (bottom - 40).max(top + 8)..bottom - 16 {
            (r - 9..=r - 5).for_each(|xx| put(img, xx, yy, [107, 107, 107]));
        }
        for (slots, c) in [(exp, [255, 255, 0]), (white, WHITE)] {
            for &k in slots {
                text_clip(img, x as i64 + 2, top + line_top + (LINE_PITCH * k) as i64, (w as i64 - 6).min(170), c, bottom);
            }
        }
    }

    /// Noise in `lo..=255` per channel (a map, `lo` 200 a bright one), deterministic.
    fn noise_from(w: u32, h: u32, lo: u8, seed: u32) -> Rgba {
        let mut img = Rgba::new(w, h);
        let mut s = seed | 1;
        let span = 256 - lo as u32;
        for p in img.data.chunks_exact_mut(4) {
            for c in &mut p[..3] {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                *c = lo + (s % span) as u8;
            }
            p[3] = 255;
        }
        img
    }

    /// What the engine hands the OCR for a message area (`read_part`, then `prepare_text` at
    /// scale 4), read back without OCR: each band of text rows is one line, sorted into its slot
    /// by `slot_lines`. Returns the slots holding a line and the scale the picture got.
    fn read_back(area: &Rgba) -> (Vec<usize>, u32) {
        let part = read_part(area);
        let (g, s) = prepare_text(&part, 4, 2600);
        let ink: Vec<bool> = (0..g.h).map(|y| (0..g.w).any(|x| g.data[(y * g.w + x) as usize] < 128)).collect();
        let mut lines = Vec::new();
        let mut y = 0;
        while y < ink.len() {
            let start = y;
            while y < ink.len() && ink[y] {
                y += 1;
            }
            if y > start {
                lines.push(TextLine { text: format!("{}' EXP received", 100 + lines.len()), x: 0.0, y: start as f32, w: 100.0, h: (y - start) as f32 });
            }
            y += 1;
        }
        let slots = slot_lines(&lines, s, part.h);
        (slots.iter().enumerate().filter(|(_, t)| !t.is_empty()).map(|(k, _)| k).collect(), s)
    }

    /// The slots of the part read that hold the lines drawn in `drawn` (slots of the area).
    fn expected_slots(h: u32, drawn: &[u32]) -> Vec<usize> {
        let n = line_slots(h) as u32;
        let last = drawn.iter().copied().filter(|k| *k < n).max().unwrap_or(0);
        let first = if n <= READ_SLOTS { 0 } else { (last + 1).saturating_sub(READ_SLOTS) };
        let mut v: Vec<usize> = drawn.iter().filter(|k| **k >= first && **k <= last).map(|k| (k - first) as usize).collect();
        v.sort();
        v
    }

    #[test]
    fn chats_of_every_size_anywhere_in_every_window() {
        for (ww, wh) in [(1024, 768), (1920, 1440), (2560, 1440), (3840, 2160)] {
            let maps = [noise_from(ww, wh, 120, 0x2545_f491 ^ ww), noise_from(ww, wh, 200, 0x9e37_79b9 ^ wh), fill(ww, wh, [24, 30, 40])];
            let cases = [
                // One line at the bottom-left, as the game opens it at the right edge, from the
                // top edge (tabs cut off) over half the window, mid-sized, with the bottom line in
                // the last row, the whole window.
                (Look::Chat, (1, wh - 39, 300, 16)),
                (Look::Chat, (ww - 13 - 580, wh / 3, 580, 251)),
                (Look::Chat, (ww / 3, 1, ww / 2, wh / 2)),
                (Look::Chat, (113, 77, 777, 333)),
                (Look::Chat, (37, wh - 120, 420, 119)),
                (Look::Chat, (1, 20, ww - 14, wh - 43)),
                // The battle log in a window of its own: as narrow and low as it gets in the
                // top-left corner, the size of the capture in the bottom-right corner, wide and
                // flat, the whole window.
                (Look::Window, (1, 18, 120, 18)),
                (Look::Window, (ww - 13 - 286, wh - 78, 286, 77)),
                (Look::Window, (ww - 900, wh / 4, 700, 61)),
                (Look::Window, (1, 18, ww - 14, wh - 19)),
            ];
            for (i, (look, area)) in cases.into_iter().enumerate() {
                let n = line_slots(area.3) as u32;
                // Every other case shows a battle log that is not full yet (lines at the top).
                let used = if i % 2 == 0 { n } else { (n / 2).max(1) };
                let exp: Vec<u32> = (0..used).filter(|k| k % 2 == 0).collect();
                let white: Vec<u32> = (0..used).filter(|k| k % 2 == 1).collect();
                let mut frame = maps[i % 3].clone();
                draw_chat(&mut frame, look, area, &exp, &white);
                let what = format!("{look:?} {area:?} in {ww}x{wh}, map {}", i % 3);
                assert_eq!(find_chat_boxes(&frame), vec![(area.0 as i32, area.1 as i32, area.2, area.3)], "{what}");
                let shown = frame.crop(area.0 as i32, area.1 as i32, area.2, area.3);
                assert!(has_exp_lines(&shown), "{what}");
                let drawn: Vec<u32> = (0..used).collect();
                let (slots, scale) = read_back(&shown);
                assert_eq!(scale, 4, "{what}: OCR scale");
                assert_eq!(slots, expected_slots(area.3, &drawn), "{what}: lines");
            }
        }
    }

    #[test]
    fn a_tall_battle_log_is_read_where_its_new_lines_are() {
        crate::skip_without_fixtures!();
        // The chat as the game opens it is read whole.
        let img = fixture("chat_exp_map.png");
        let area = img.crop(4, 19, 580, 251);
        assert!(matches!(read_part(&area), Cow::Borrowed(_)));
        // 900 px tall (59 lines), 1500 wide: the newest 20 lines, 640 px of them, at the scale
        // of a normal chat.
        let mut frame = noise_from(1920, 1440, 120, 7);
        let all: Vec<u32> = (0..59).collect();
        draw_chat(&mut frame, Look::Chat, (100, 200, 1500, 900), &all, &[]);
        let full = frame.crop(100, 200, 1500, 900);
        let part = read_part(&full);
        assert_eq!((part.w, part.h, line_slots(part.h)), (READ_W, 305, 20));
        assert_eq!(prepare_text(&part, 4, 2600).1, 4);
        assert_eq!(read_back(&full).0, (0..20).collect::<Vec<_>>());
        // Not full yet (12 lines at the top): those.
        let mut frame = noise_from(1920, 1440, 120, 7);
        draw_chat(&mut frame, Look::Chat, (100, 200, 1500, 900), &(0..12).collect::<Vec<_>>(), &[]);
        assert_eq!(read_back(&frame.crop(100, 200, 1500, 900)).0, (0..12).collect::<Vec<_>>());
        // 30 lines: the last 20, from line 10 on; the line above the part leaves nothing.
        let mut frame = noise_from(1920, 1440, 120, 7);
        draw_chat(&mut frame, Look::Window, (100, 200, 600, 900), &(0..30).collect::<Vec<_>>(), &[]);
        let full = frame.crop(100, 200, 600, 900);
        assert_eq!(read_back(&full).0, (0..20).collect::<Vec<_>>());
        let part = read_part(&full);
        assert!(part.data[..(3 * part.w * 4) as usize].chunks_exact(4).all(|p| p[..3] == [0, 0, 0]));
    }

    #[test]
    fn only_the_newest_lines_of_a_chat() {
        let mut frame = noise_from(1920, 1440, 120, 7);
        draw_chat(&mut frame, Look::Chat, (100, 200, 580, 251), &(0..16).collect::<Vec<_>>(), &[]);
        let area = frame.crop(100, 200, 580, 251);
        let part = read_part_n(&area, 6, READ_W);
        assert_eq!((part.w, part.h, line_slots(part.h)), (580, 95, 6));
        // Lines 10 to 15 of the chat, the rows of line 9 above them blanked.
        let row = |img: &Rgba, y: u32| img.data[(y * img.w * 4) as usize..((y + 1) * img.w * 4) as usize].to_vec();
        assert!((3..95).all(|y| row(&part, y) == row(&area, 150 + y)));
        assert!(row(&part, 0).chunks_exact(4).all(|p| p[..3] == [0, 0, 0]));
        // Changing text changes the mask's fingerprint, the map behind it does not.
        let mask = text_mask(&part);
        let mut darker = part.clone().into_owned();
        darker.data.chunks_exact_mut(4).filter(|p| p[..3].iter().all(|&c| c < 150)).for_each(|p| p[0] = p[0] / 2);
        assert_eq!(mask_fingerprint(&text_mask(&darker)), mask_fingerprint(&mask));
        let shorter = read_part_n(&area, 5, READ_W);
        assert_ne!(mask_fingerprint(&text_mask(&shorter)), mask_fingerprint(&mask));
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
        // A narrow box: its tabs are not where this looks.
        assert_eq!(first_tab_open(&f, (4, 30, 200, 20)), None);
    }
}

