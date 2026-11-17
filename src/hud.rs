//! Passive readers for the HUD in the top-right corner of a client: the map-name
//! box below the minimap, the autohunt toggle (sword icon) and a loading/teleport
//! screen heuristic. Everything is located from pixels relative to the top-right
//! corner (the minimap's anchor); only the unscaled UI element sizes are assumed.

use crate::imageops::Rgba;
use std::ops::RangeInclusive;

/// Search area for the map-name box, anchored at the top-right corner.
const MAP_SEARCH: (u32, u32) = (480, 480);
/// Minimum length of the map box's horizontal outline; longer than the outlines
/// of buff icons (32 px) or the shop button (39 px).
const MIN_BORDER_RUN: u32 = 48;
/// Distance between the top and bottom outline of the map box.
const BOX_HEIGHT: RangeInclusive<u32> = 14..=40;

/// Search area for the toggle icons left of the minimap, anchored at the top-right corner.
const ICON_SEARCH: (u32, u32) = (960, 540);
/// Edge length of the sword / potion toggle icons.
const ICON: u32 = 35;
/// Horizontal distance from the sword icon to the potion icon right of it (51 px in the
/// captures), and how far their rows may differ.
const PAIR_STEP: RangeInclusive<u32> = ICON + 10..=ICON + 22;
const PAIR_ROWS: u32 = 2;

/// Share of black sample pixels from which a frame counts as a fade/loading screen.
const BLACK_FRACTION: f64 = 0.8;

fn min_max(p: [u8; 4]) -> (u8, u8) {
    (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]))
}

/// Light, nearly neutral gray of the map box outline.
fn is_box_border(p: [u8; 4]) -> bool {
    let (lo, hi) = min_max(p);
    lo >= 176 && hi - lo <= 40
}

/// Bright pastel pixels: icon outlines (pink or white-cyan) and glyphs.
fn is_bright(p: [u8; 4]) -> bool {
    let (lo, hi) = min_max(p);
    lo >= 150 && hi >= 200
}

/// Horizontal run of border pixels `x0..=x1` on row `y`.
struct Run {
    y: u32,
    x0: u32,
    x1: u32,
}

fn border_runs(frame: &Rgba, x_start: u32, rows: u32) -> Vec<Run> {
    let mut runs = Vec::new();
    for y in 0..rows {
        let mut start = None;
        for x in x_start..=frame.w {
            match (x < frame.w && is_box_border(frame.px(x, y)), start) {
                (true, None) => start = Some(x),
                (false, Some(s)) => {
                    if x - s >= MIN_BORDER_RUN {
                        runs.push(Run { y, x0: s, x1: x - 1 });
                    }
                    start = None;
                }
                _ => {}
            }
        }
    }
    runs
}

/// Text area `(x, y, w, h)` inside the rounded map-name box below the minimap.
///
/// The box is found by its light outline: two long horizontal lines of equal
/// extent, joined by vertical sides, enclosing a dark translucent fill. The
/// topmost such box near the top-right corner wins.
pub fn map_label_box(frame: &Rgba) -> Option<(i32, i32, u32, u32)> {
    let runs = border_runs(frame, frame.w.saturating_sub(MAP_SEARCH.0), frame.h.min(MAP_SEARCH.1));
    runs.iter().enumerate().find_map(|(i, top)| {
        runs[i + 1..]
            .iter()
            .filter(|b| BOX_HEIGHT.contains(&(b.y - top.y)) && b.x0.abs_diff(top.x0) <= 2 && b.x1.abs_diff(top.x1) <= 2)
            .find_map(|bottom| box_between(frame, top, bottom))
    })
}

/// Confirms the vertical sides and the dark fill between two outline lines.
fn box_between(frame: &Rgba, top: &Run, bottom: &Run) -> Option<(i32, i32, u32, u32)> {
    let rows = top.y + 3..=bottom.y - 3;
    let side = |cols: RangeInclusive<u32>| {
        cols.filter(|&x| x < frame.w)
            .map(|x| (x, rows.clone().filter(|&y| is_box_border(frame.px(x, y))).count()))
            .max_by_key(|&(_, n)| n)
            .filter(|&(_, n)| n * 4 >= rows.clone().count() * 3)
            .map(|(x, _)| x)
    };
    let left = side(top.x0.saturating_sub(6)..=top.x0)?;
    let right = side(top.x1..=top.x1 + 6)?;
    let fill = (top.y + 1..bottom.y).flat_map(|y| (left + 1..right).map(move |x| frame.px(x, y)));
    let dark = fill.filter(|&p| min_max(p).1 <= 120).count() as u32;
    (dark * 2 >= (right - left - 1) * (bottom.y - top.y - 1))
        .then(|| ((left + 2) as i32, (top.y + 2) as i32, right - left - 3, bottom.y - top.y - 3))
}

/// Digit look-alikes OCR produces in floor numbers.
fn floor_digit(c: char) -> Option<char> {
    match c {
        '0'..='9' => Some(c),
        'O' | 'o' => Some('0'),
        'I' | 'l' | 'i' | 'L' | '|' | '!' => Some('1'),
        'Z' | 'z' => Some('2'),
        'S' | 's' => Some('5'),
        'B' => Some('8'),
        _ => None,
    }
}

/// Canonical floor suffix (`2F`, `ZF`, `lF`, `1OF`, `2E` -> `2F`, `1F`, `10F`, ...).
fn floor_suffix(word: &str) -> Option<String> {
    let num = word.strip_suffix(['F', 'f', 'E'])?;
    if !(1..=2).contains(&num.len()) {
        return None;
    }
    num.chars().map(floor_digit).collect::<Option<String>>().map(|n| n + "F")
}

/// Splits a floor glued to the previous word (`Cave2F`); only real digits count here.
fn split_glued_floor(word: &str) -> Option<(String, String)> {
    let body = word.strip_suffix(['F', 'f', 'E'])?;
    let name = body.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &body[name.len()..];
    (name.len() >= 2 && name.chars().all(|c| c.is_ascii_alphabetic()) && (1..=2).contains(&digits.len()))
        .then(|| (name.to_string(), format!("{digits}F")))
}

/// Fixes letter/digit confusions inside a title-case name word
/// (`NordfeId`, `Nordfe1d`, `Pr0ntera`, `lsland`).
fn fix_word(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    if chars.iter().filter(|c| c.is_ascii_alphabetic()).count() < 2 {
        return word.to_string();
    }
    let lower = |i: usize| chars.get(i).is_some_and(|c| c.is_ascii_lowercase());
    let letter = |i: usize| chars.get(i).is_some_and(|c| c.is_ascii_alphabetic());
    let vowel = |i: usize| chars.get(i).is_some_and(|c| "aeiouy".contains(*c));
    let fixed = chars.iter().enumerate().map(|(i, &c)| match c {
        'l' | '|' | '1' | '!' if i == 0 && lower(1) && vowel(1) => 'L',
        'l' | '|' | '1' | '!' if i == 0 && lower(1) => 'I',
        '|' | '1' | '!' if (i > 0 && letter(i - 1)) || lower(i + 1) => 'l',
        'I' if i > 0 && lower(i - 1) => 'l',
        '0' if i == 0 && lower(1) => 'O',
        '0' if (i > 0 && letter(i - 1)) || letter(i + 1) => 'o',
        _ => c,
    });
    fixed.collect()
}

fn trim_edges(words: &mut Vec<String>, junk: impl Fn(&str) -> bool) {
    while words.last().is_some_and(|w| junk(w)) {
        words.pop();
    }
    let lead = words.iter().take_while(|w| junk(w)).count();
    words.drain(..lead);
}

/// Pixel signature of the player's map coordinates (the white digits right of the magnifier,
/// just above the map name). Equal signatures mean the character has not moved; `None` when the
/// HUD is not visible.
pub fn position_signature(frame: &Rgba) -> Option<u64> {
    let (x, y, _, _) = map_label_box(frame)?;
    let (x0, y0) = (u32::try_from(x + 17).ok()?, u32::try_from(y - 18).ok()?);
    let (w, h) = (52u32, 11u32);
    if x0 + w > frame.w || y0 + h > frame.h {
        return None;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut ink = 0;
    for yy in y0..y0 + h {
        for xx in x0..x0 + w {
            let p = frame.px(xx, yy);
            let on = p[0].min(p[1]).min(p[2]) > 200;
            ink += on as u32;
            hash = (hash ^ on as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    (ink >= 15).then_some(hash)
}

/// Normalizes the OCR text of the map-name box, e.g. `"| NordfeId Cave ZF."`
/// -> `"Nordfeld Cave 2F"`. Returns `None` if no plausible name is left.
pub fn clean_map_name(ocr_text: &str) -> Option<String> {
    let keep = |c: char| c.is_ascii_alphanumeric() || matches!(c, '\'' | '-' | '|' | '!');
    let text: String = ocr_text.chars().map(|c| if keep(c) { c } else { ' ' }).collect();
    let mut words: Vec<String> = text
        .split_whitespace()
        .map(|w| w.trim_matches(['\'', '-']).trim_end_matches(['|', '!']).to_string())
        .filter(|w| !w.is_empty())
        .collect();
    trim_edges(&mut words, |w| !w.chars().any(|c| c.is_ascii_alphanumeric()));
    if let [.., num, f] = words.as_slice() {
        let joined = format!("{num}{f}");
        if f.len() == 1 && floor_suffix(&joined).is_some() {
            words.truncate(words.len() - 2);
            words.push(joined);
        }
    }
    trim_edges(&mut words, |w| matches!(w, "|" | "!" | "l" | "i" | "I"));
    if let Some((name, floor)) = words.last().and_then(|w| split_glued_floor(w)) {
        words.pop();
        words.extend([name, floor]);
    }
    let floor = (words.len() >= 2).then(|| words.last().and_then(|w| floor_suffix(w))).flatten();
    let name_len = words.len() - floor.is_some() as usize;
    let mut name: Vec<String> = words[..name_len].iter().map(|w| fix_word(w)).collect();
    if !name.iter().any(|w| w.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 2) {
        return None;
    }
    name.extend(floor);
    Some(name.join(" "))
}

/// Whether a pixel of the map box is ink of the map's name: its yellow, (255, 239, 57) as drawn,
/// a little less in 16-bit colour. The box's dark fill and the black shadow are far from it.
fn label_ink(p: [u8; 4]) -> bool {
    p[0] >= 200 && p[1] >= 190 && p[2] <= 120
}

/// The map's name as the box shows it, read exactly from the pixels of its text area
/// (`map_label_box`): the client draws it in the window font (`uifont`, Tahoma at -12, the glyphs
/// of the coordinates above it) in yellow over a black shadow one pixel right and down, centred,
/// and a name too wide for the box cut to fit with "..." ("Northern Cave Lu...", every map box of
/// the author's clients read so). Nothing when ink is left that no text explains (the mouse or a
/// window over the box) or the edges are softened.
///
/// The OCR loses the floor of a German client's "Nordfeld-Höhle 2. Ebene", cut to
/// "Nordfeld-Höhle 2...." or "Nordfeld-Höhle 2. ...": one installation's characters on that
/// floor were read "Nordfeld-H hle 2" for a third of their time and "Nordfeld-H hle" for the
/// rest, in the same quarter hours (market server, 15./16.10.2026). The pixels keep the digit.
pub fn read_map_label(text_area: &Rgba) -> Option<String> {
    let tops = (0, text_area.h as i32 - crate::uifont::CELL as i32 + 1);
    crate::uifont::read_line(text_area, (0, text_area.w as i32), tops, &label_ink).map(|(text, _, _)| text)
}

/// The map box's text area where the game's own look always draws it: this far left of the
/// picture's right edge, this far down, this wide and high (2 px right of and 146 px under the
/// minimap, which every client draws 144 px left of the right edge and 16 px down).
const USUAL_LABEL: (u32, u32, u32, u32) = (142, 162, 119, 19);

/// The map's name read at the box's usual place (`USUAL_LABEL`), exactly from the pixels
/// (`read_map_label`), and only a map of the game under its full name. The box is drawn half
/// transparent: over Prontera's light paving its fill is no darker than grey 140, and
/// `map_label_box`, which wants a dark fill, found it in 5 of 19 pictures of the market on
/// 16.10.2026, while the text at this place read in all 19 (and in every farm window). Nothing
/// in the classic look (no box), under a window or the mouse, or with softened edges.
pub fn usual_map_label(frame: &Rgba) -> Option<String> {
    usual_label_text(frame).and_then(|t| crate::mapnames::canonical(&t))
}

/// The text at the box's usual place as read, before it is taken to a map (for reports).
pub fn usual_label_text(frame: &Rgba) -> Option<String> {
    let (right, y, w, h) = USUAL_LABEL;
    let x = frame.w.checked_sub(right)?;
    if y + h > frame.h {
        return None;
    }
    read_map_label(&frame.crop(x as i32, y as i32, w, h))
}

/// The rows of the picture's top right corner with yellow ink of the map box's text (at least
/// three pixels across the box's width), as ranges: where the name really is drawn when no
/// reader finds it (for reports; the usual place reads rows 162 to 180).
pub fn label_ink_rows(frame: &Rgba) -> Vec<(u32, u32)> {
    let (right, _, w, _) = USUAL_LABEL;
    let Some(x0) = frame.w.checked_sub(right) else { return Vec::new() };
    let mut out: Vec<(u32, u32)> = Vec::new();
    for y in 100..frame.h.min(320) {
        if (x0..(x0 + w).min(frame.w)).filter(|&x| label_ink(frame.px(x, y))).count() < 3 {
            continue;
        }
        match out.last_mut() {
            Some(r) if r.1 + 1 == y => r.1 = y,
            _ => out.push((y, y)),
        }
    }
    out
}

/// Where the box's text area lies from the minimap's square (`minimap::find`): 2 px right of and
/// 146 px under it, as `USUAL_LABEL` is for the minimap at its usual place.
const LABEL_UNDER_MINIMAP: (u32, u32) = (2, 146);

/// The map's name read under the minimap at `minimap`, as `usual_map_label` reads it at the usual
/// place: for a picture whose minimap is not where the game's own look draws it. On 16.10.2026 a
/// player's client (a picture of 1920 x 1113) read its maps by the dark box on farm maps, but
/// never over the market's light paving, where only the usual place is left; its 23 store rows
/// waited for the map until they were dropped, while its position under the minimap read fine.
pub fn map_label_under(frame: &Rgba, minimap: (u32, u32)) -> Option<String> {
    label_text_under(frame, minimap).and_then(|t| crate::mapnames::canonical(&t))
}

/// The text under the minimap at `minimap` as read, before it is taken to a map (for reports).
pub fn label_text_under(frame: &Rgba, minimap: (u32, u32)) -> Option<String> {
    let (_, _, w, h) = USUAL_LABEL;
    let (x, y) = (minimap.0 + LABEL_UNDER_MINIMAP.0, minimap.1 + LABEL_UNDER_MINIMAP.1);
    if x + w > frame.w || y + h > frame.h {
        return None;
    }
    read_map_label(&frame.crop(x as i32, y as i32, w, h))
}

/// State of the in-game autohunt toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoHunt {
    On,
    Off,
}

/// Position (top-left, frame coordinates) and state of the autohunt sword icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoHuntIcon {
    pub x: u32,
    pub y: u32,
    pub size: u32,
    pub state: AutoHunt,
}

/// Autohunt state from the sword icon: blue with cyan glow = on, red = off.
/// `None` if the icon is not visible (loading screen, hidden HUD, ...).
pub fn autohunt_state(frame: &Rgba) -> Option<AutoHunt> {
    find_autohunt_icon(frame).map(|icon| icon.state)
}

/// Locates the sword icon among the outlined square icons left of the minimap and classifies
/// its tint. It must sit next to the potion icon (an outlined square without a blade, one step
/// to the right): a single outlined square elsewhere, as a stretched or unusual picture can show
/// one, is not taken for the toggle. Elsewhere in the picture: [`toggles_anywhere`].
pub fn find_autohunt_icon(frame: &Rgba) -> Option<AutoHuntIcon> {
    let x0 = frame.w.saturating_sub(ICON_SEARCH.0);
    autohunt_pair(frame, &framed_icons_in(frame, (x0, 0), frame.w - x0, frame.h.min(ICON_SEARCH.1), true))
}

/// The sword and potion toggles anywhere in the picture. The classic look draws them where the
/// player put them: Zantetzu's client (1920 x 993, 17.10.2026 22:44) had them at the top, a
/// third of the way in from the left, under the hotkey bar, so with neither the Zero look's HP
/// lines nor a map box the tracker found no HUD at all and showed his hunting character as
/// "Nicht im Spiel". The pair, sword blade and tint tell them from anything else of the game;
/// a picture read from the screen may show another client's, which the caller has to rule out.
/// About 30 ms for a picture of 1920 x 1440 (the corner alone: a third of it).
pub fn toggles_anywhere(frame: &Rgba) -> Option<AutoHuntIcon> {
    autohunt_pair(frame, &framed_icons_in(frame, (0, 0), frame.w, frame.h, true))
}

/// The toggles where they were found before (`at`, the sword's top left corner), a few pixels
/// either way: the cheap look for them in every picture once [`toggles_anywhere`] found them.
pub fn toggles_near(frame: &Rgba, at: (u32, u32)) -> Option<AutoHuntIcon> {
    let (x0, y0, w, h) = toggles_area(at);
    let w = (x0 + w).min(frame.w).saturating_sub(x0);
    let h = (y0 + h).min(frame.h).saturating_sub(y0);
    autohunt_pair(frame, &framed_icons_in(frame, (x0, y0), w, h, true))
}

/// The part of the picture [`toggles_near`] looks in for toggles found at `at`: x, y, width and
/// height. A picture of this part alone, with `at` moved by its corner, tells the same.
pub fn toggles_area(at: (u32, u32)) -> (u32, u32, u32, u32) {
    const PLAY: u32 = 6;
    let (x0, y0) = (at.0.saturating_sub(PLAY), at.1.saturating_sub(PLAY));
    (x0, y0, at.0 + *PAIR_STEP.end() + ICON + PLAY - x0, at.1 + ICON + PAIR_ROWS + PLAY - y0)
}

/// The sword icon among `icons` that has the potion icon right of it, with its state. A sword
/// over a light window (`light`, see [`framed_icons_in`]) needs a white blade.
fn autohunt_pair(frame: &Rgba, icons: &[(u32, u32, bool)]) -> Option<AutoHuntIcon> {
    let potion_right_of = |x: u32, y: u32| {
        icons.iter().any(|&(px, py, _)| px > x && PAIR_STEP.contains(&(px - x)) && py.abs_diff(y) <= PAIR_ROWS && !has_sword_blade(frame, px, py))
    };
    icons
        .iter()
        .copied()
        .filter(|&(x, y, light)| if light { has_white_blade(frame, x, y) } else { has_sword_blade(frame, x, y) })
        .filter(|&(x, y, _)| potion_right_of(x, y))
        .find_map(|(x, y, _)| icon_tint(frame, x, y).map(|state| AutoHuntIcon { x, y, size: ICON, state }))
}

/// The pixels of the band the sword's main blade runs through (see [`has_sword_blade`]).
fn blade_band(frame: &Rgba, x: u32, y: u32) -> impl Iterator<Item = [u8; 4]> + '_ {
    (6..=16).flat_map(move |r| (r + 2..=r + 4).map(move |c| frame.px(x + c, y + r)))
}

/// The sword glyph's main blade runs diagonally from the top-left towards the
/// centre; the potion glyph (bottle and sparkles) leaves that band empty.
fn has_sword_blade(frame: &Rgba, x: u32, y: u32) -> bool {
    blade_band(frame, x, y).filter(|&p| min_max(p).0 >= 170).count() * 10 >= blade_band(frame, x, y).count() * 7
}

/// The blade of a sword over a light window: white, not just light. Light pastel pictures (the
/// loading artwork, `lobby_loading.png`) pass [`has_sword_blade`] in rose or peach; the real
/// blade over the party window is white in 91 to 100 % of the band, those pictures in none.
fn has_white_blade(frame: &Rgba, x: u32, y: u32) -> bool {
    let white = |p: [u8; 4]| {
        let (lo, hi) = min_max(p);
        lo >= 200 && hi - lo <= 40
    };
    blade_band(frame, x, y).filter(|&p| white(p)).count() * 10 >= blade_band(frame, x, y).count() * 7
}

/// Clearly blue or red: the fill of the toggles, also where the game draws them see-through over
/// a light window (light blue, rose). White, grey, the window's text and the glow around them
/// are not, nor yellow: the loading artwork's light rays (`lobby_loading.png`, a player's day
/// picture of 18.10.2026) have as much more red than blue, but nearly as much green as red.
fn is_tinted(p: [u8; 4]) -> bool {
    let (r, g, b) = (p[0] as i16, p[1] as i16, p[2] as i16);
    b - r >= 50 || (r - b >= 50 && r - g >= 50)
}

/// Blue fill means on, red fill off; anything else is not the toggle.
fn icon_tint(frame: &Rgba, x: u32, y: u32) -> Option<AutoHunt> {
    let inner = 4..ICON - 4;
    let pixels = inner.clone().flat_map(|r| inner.clone().map(move |c| frame.px(x + c, y + r)));
    let red_minus_blue: i64 = pixels.map(|p| p[0] as i64 - p[2] as i64).sum();
    match red_minus_blue / (inner.len() * inner.len()) as i64 {
        d if d <= -25 => Some(AutoHunt::On),
        d if d >= 25 => Some(AutoHunt::Off),
        _ => None,
    }
}

/// Top-left corners of brightly outlined square icons with a dark fill (the
/// sword and potion toggles) left of the minimap, best outline first, overlaps suppressed.
/// Dark fills only: what tells the HUD is there ([`is_loading_screen`]).
fn framed_icons(frame: &Rgba) -> Vec<(u32, u32)> {
    let x0 = frame.w.saturating_sub(ICON_SEARCH.0);
    framed_icons_in(frame, (x0, 0), frame.w - x0, frame.h.min(ICON_SEARCH.1), false).into_iter().map(|(x, y, _)| (x, y)).collect()
}

/// `framed_icons` in the area `w` x `h` at `(x0, y0)` (inside the frame), each with whether its
/// fill is light. With `light`, also icons whose fill is light but clearly blue or red: the game
/// draws the toggles see-through, and over the white party window (four of the user's clients,
/// 5.11.2026, the party list right next to the minimap) their dark fill turns light blue or
/// rose. Their outline is just as bright there, their blade white and their tint as clear, only
/// the dark fill was missing: their autohunt stayed unknown for long stretches (68 min after a
/// restart on ThisIsAFK!), and meanwhile no loot counted and "keine EXP" was told.
fn framed_icons_in(frame: &Rgba, (x0, y0): (u32, u32), w: u32, h: u32, light: bool) -> Vec<(u32, u32, bool)> {
    if w < ICON || h < ICON {
        return Vec::new();
    }
    let bright = Mask::new(frame, (x0, y0), w, h, is_bright);
    let tinted = light.then(|| Mask::new(frame, (x0, y0), w, h, is_tinted));
    let mut found: Vec<(u32, u32, u32, bool)> = (0..=h - ICON)
        .flat_map(|y| (0..=w - ICON).map(move |x| (x, y)))
        .filter_map(|(x, y)| outline_score(&bright, tinted.as_ref(), x, y).map(|(s, light)| (s, x0 + x, y0 + y, light)))
        .collect();
    // A dark fill first among equal outlines: a light one a pixel beside it (the glow around a
    // toggle) never takes its place.
    found.sort_by_key(|&(score, _, _, light)| (std::cmp::Reverse(score), light));
    let mut kept: Vec<(u32, u32, bool)> = Vec::new();
    for (_, x, y, light) in found {
        if kept.iter().all(|&(kx, ky, _)| kx.abs_diff(x) >= ICON || ky.abs_diff(y) >= ICON) {
            kept.push((x, y, light));
        }
    }
    kept
}

/// Outline score of an icon at `(x, y)` and whether its fill is light: every side of the outline
/// (one pixel in, rounded corners skipped) at least 85 % bright, the ring just inside the outline
/// at most half bright (a dark fill), or with `tinted` at least 70 % clearly blue or red (a
/// light one). The toggles over the party window: 81 to 95 % tinted; light pictures whose
/// outline passes (the loading and server screens, a white window with a blue title bar): at
/// most 56 %, and much white.
fn outline_score(bright: &Mask, tinted: Option<&Mask>, x: u32, y: u32) -> Option<(u32, bool)> {
    const CORNER: u32 = 4;
    const FILL_INSET: u32 = 5;
    let side_len = ICON - 2 - 2 * CORNER;
    let score = bright.ring(x, y, 1, CORNER).try_fold(0, |sum, n| (n * 20 >= side_len * 17).then_some(sum + n))?;
    let ring_len = 4 * (ICON - 2 * FILL_INSET);
    let fill: u32 = bright.ring(x, y, FILL_INSET, 0).sum();
    if fill * 2 <= ring_len {
        return Some((score, false));
    }
    let tint: u32 = tinted?.ring(x, y, FILL_INSET, 0).sum();
    (tint * 10 >= ring_len * 7).then_some((score, true))
}

/// A pixel mask of a frame region (the pixels `on` takes) with row/column prefix sums.
struct Mask {
    w: usize,
    rows: Vec<u32>,
    cols: Vec<u32>,
}

impl Mask {
    fn new(frame: &Rgba, (x0, y0): (u32, u32), w: u32, h: u32, on: fn([u8; 4]) -> bool) -> Self {
        let (w, h) = (w as usize, h as usize);
        let mut rows = vec![0; h * (w + 1)];
        let mut cols = vec![0; (h + 1) * w];
        for y in 0..h {
            for x in 0..w {
                let b = on(frame.px(x0 + x as u32, y0 + y as u32)) as u32;
                rows[y * (w + 1) + x + 1] = rows[y * (w + 1) + x] + b;
                cols[(y + 1) * w + x] = cols[y * w + x] + b;
            }
        }
        Self { w, rows, cols }
    }

    /// Pixels of the mask on row `y`, columns `x..x + len`.
    fn row(&self, y: u32, x: u32, len: u32) -> u32 {
        let base = y as usize * (self.w + 1);
        self.rows[base + (x + len) as usize] - self.rows[base + x as usize]
    }

    /// Pixels of the mask in column `x`, rows `y..y + len`.
    fn col(&self, x: u32, y: u32, len: u32) -> u32 {
        let x = x as usize;
        self.cols[(y + len) as usize * self.w + x] - self.cols[y as usize * self.w + x]
    }

    /// Pixels of the mask on each side (top, bottom, left, right) of the square ring at
    /// `inset` of the icon at `(x, y)`, skipping `skip` pixels at both ends of a side.
    fn ring(&self, x: u32, y: u32, inset: u32, skip: u32) -> impl Iterator<Item = u32> + '_ {
        let (a, b) = (inset, ICON - 1 - inset);
        let len = b + 1 - a - 2 * skip;
        (0..4).map(move |side| match side {
            0 => self.row(y + a, x + a + skip, len),
            1 => self.row(y + b, x + a + skip, len),
            2 => self.col(x + a, y + a + skip, len),
            _ => self.col(x + b, y + a + skip, len),
        })
    }
}

/// Map change / teleport: the frame is mostly black (fade), or the HUD anchors
/// (map-name box and toggle icons) are all missing, as on the loading artwork. Lobby screens
/// (title, character select) pass too; `lobby::out_of_game` tells them apart by the
/// [`loading_bar`].
pub fn is_loading_screen(frame: &Rgba) -> bool {
    is_fade(frame) || (map_label_box(frame).is_none() && framed_icons(frame).is_empty())
}

/// The dark fade of a map change (or a black picture): no part of the HUD is to be looked for.
pub fn is_fade(frame: &Rgba) -> bool {
    mostly_black(frame)
}

/// Brightest channel from which a pixel is near white, and how many such pixels of every fourth
/// (every second one of every second row) a picture that is not dimmed shows at least. The mouse
/// pointer stays white through the fade: the real dimmed pictures of 18.10.2026 had up to 57 such
/// pixels of it, every picture of the game at least 5,000, of a lobby screen 14,000.
const NEAR_WHITE: u8 = 240;
const NEAR_WHITE_MIN: usize = 400;

/// The fade around a teleport on its way to black or back (autohunt teleports all the time): the
/// client lays it over the whole picture, its windows and the toggles included, every colour
/// times the same factor (the Basic Information window's white seen at grey 75 to 170, see
/// `basicinfo::undim`). Below about 0.8 of the light no HUD check finds anything, and while the
/// picture is still lighter than the black fade (`lobby::out_of_game`) it looked like a lobby
/// screen: the character had to be confirmed again for a few seconds ("Name nach einem
/// Lobby-Bild noch nicht bestätigt"), in the Zero look as in the classic one (Zantetzu,
/// 17.10.2026). Every picture of the game or of a lobby screen has something near white (the
/// HUD's numbers, window bodies, texts: 58,000 pixels and more in every capture); a dimmed one has
/// nothing above the factor times white.
pub fn dimmed(frame: &Rgba) -> bool {
    let samples = (0..frame.h).step_by(2).flat_map(|y| (0..frame.w).step_by(2).map(move |x| frame.px(x, y)));
    samples.filter(|&p| min_max(p).1 >= NEAR_WHITE).take(NEAR_WHITE_MIN).count() < NEAR_WHITE_MIN
}

/// Shortest top edge of the loading bar's outline (240 px in the captures) and the height range
/// of the outline.
const LOAD_BAR_MIN: u32 = 120;
const LOAD_BAR_HEIGHT: RangeInclusive<u32> = 8..=40;

/// The pure cyan of the loading bar's outline.
fn is_load_outline(p: [u8; 4]) -> bool {
    p[0] <= 60 && p[1] >= 200 && p[2] >= 200
}

/// Outline `(x, y, w, h)` of the progress bar the game draws over every loading artwork: a long
/// flat rectangle with a pure cyan 1 px outline (240x15 px, centred low on the 1920x1440
/// captures). Lobby screens have the same missing HUD but never this bar.
pub fn loading_bar(frame: &Rgba) -> Option<(u32, u32, u32, u32)> {
    let mut runs: Vec<Run> = Vec::new();
    for y in 0..frame.h {
        // A run as long as the outline covers one of these samples; most rows have none.
        if !(0..frame.w).step_by(LOAD_BAR_MIN as usize / 2).any(|x| is_load_outline(frame.px(x, y))) {
            continue;
        }
        let mut start = None;
        for x in 0..=frame.w {
            match (x < frame.w && is_load_outline(frame.px(x, y)), start) {
                (true, None) => start = Some(x),
                (false, Some(s)) => {
                    if x - s >= LOAD_BAR_MIN {
                        runs.push(Run { y, x0: s, x1: x - 1 });
                    }
                    start = None;
                }
                _ => {}
            }
        }
    }
    runs.iter().enumerate().find_map(|(i, top)| {
        runs[i + 1..].iter().find_map(|b| {
            let fits = LOAD_BAR_HEIGHT.contains(&(b.y - top.y)) && b.x0.abs_diff(top.x0) <= 2 && b.x1.abs_diff(top.x1) <= 2;
            let side = |x: u32| (top.y..=b.y).filter(|&y| is_load_outline(frame.px(x, y))).count() as u32 * 4 >= (b.y - top.y + 1) * 3;
            (fits && side(top.x0) && side(top.x1)).then(|| (top.x0, top.y, top.x1 - top.x0 + 1, b.y - top.y + 1))
        })
    })
}

fn mostly_black(frame: &Rgba) -> bool {
    let samples = (0..frame.h)
        .step_by(4)
        .flat_map(|y| (0..frame.w).step_by(4).map(move |x| frame.px(x, y)));
    let dark = samples.filter(|&p| min_max(p).1 <= 16).count();
    let total = frame.w.div_ceil(4) as usize * frame.h.div_ceil(4) as usize;
    total == 0 || dark as f64 >= BLACK_FRACTION * total as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;
    use AutoHunt::{Off, On};

    #[test]
    fn position_signature_tells_positions_apart() {
        crate::skip_without_fixtures!();
        let sigs: Vec<u64> = (0..10).map(|i| position_signature(&fixture(i)).unwrap_or_else(|| panic!("hud_win{i}"))).collect();
        // Windows 1 and 9 both stand at "211 44"/"209 44"; all ten coordinates differ.
        let mut uniq = sigs.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), 10);
        assert_eq!(position_signature(&fixture(3)), position_signature(&fixture(3).clone()));
        assert_eq!(position_signature(&Rgba::new(800, 600)), None);
    }

    /// Top-right 440x240 crops of ten real 1920x1440 clients (`hud_win<i>.png`).
    const FIXTURES: [AutoHunt; 10] = [On, On, On, Off, On, On, On, Off, On, On];
    /// Text area of the map box in every fixture (crop of x 1480..1920).
    const LABEL: (i32, i32, u32, u32) = (298, 162, 119, 19);

    fn fixture(i: usize) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(format!("hud_win{i}.png"))).unwrap()
    }

    fn filled(w: u32, h: u32, [r, g, b]: [u8; 3]) -> Rgba {
        let mut img = Rgba::new(w, h);
        img.data.chunks_exact_mut(4).for_each(|px| px.copy_from_slice(&[r, g, b, 255]));
        img
    }

    fn paste(dst: &mut Rgba, src: &Rgba, x: u32, y: u32) {
        for row in 0..src.h {
            let s = (row * src.w * 4) as usize;
            let d = (((y + row) * dst.w + x) * 4) as usize;
            dst.data[d..d + (src.w * 4) as usize].copy_from_slice(&src.data[s..s + (src.w * 4) as usize]);
        }
    }

    fn noise(w: u32, h: u32) -> Rgba {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let data = (0..w * h * 4)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect();
        Rgba { w, h, data }
    }

    #[test]
    fn locates_map_label_box() {
        crate::skip_without_fixtures!();
        for i in 0..FIXTURES.len() {
            assert_eq!(map_label_box(&fixture(i)), Some(LABEL), "hud_win{i}");
        }
    }

    #[test]
    fn reads_the_map_label_from_its_pixels() {
        crate::skip_without_fixtures!();
        let (x, y, w, h) = LABEL;
        for i in 0..FIXTURES.len() {
            let want = if i == 2 { "Undersea Cave 1F" } else { "Nordfeld Cave 2F" };
            assert_eq!(read_map_label(&fixture(i).crop(x, y, w, h)).as_deref(), Some(want), "hud_win{i}");
        }
    }

    /// The box over Prontera's light paving (the shopping character's window, 16.10.2026
    /// 15:57:26, a store open): its half transparent fill is grey, not dark, and the box is not
    /// found; its text at the usual place reads all the same. So do the farm windows'.
    #[test]
    fn reads_the_map_at_the_usual_place() {
        crate::skip_without_fixtures!();
        let market = load_png_rgba(&crate::testdata::path().join("hud_markt_hell.png")).unwrap();
        assert_eq!(map_label_box(&market), None);
        assert_eq!(usual_map_label(&market).as_deref(), Some("Prontera Market Street"));
        for i in 0..FIXTURES.len() {
            let want = if i == 2 { "Undersea Cave 1F" } else { "Nordfeld Cave 2F" };
            assert_eq!(usual_map_label(&fixture(i)).as_deref(), Some(want), "hud_win{i}");
        }
        // No box there: no name (a plain picture, the box's place without text).
        assert_eq!(usual_map_label(&filled(440, 240, [214, 209, 196])), None);
    }

    /// A dark box of something else that the box finder may take for the map's: its text is no map
    /// of the game, so it gives none (16.10.2026: "Arrow of Wind 955" was a player's map for hours).
    #[test]
    fn a_box_of_something_else_is_no_map() {
        for read in ["Arrow of Wind 955", "Arrow of Wind", "955"] {
            let clean = clean_map_name(read);
            assert_eq!(clean.as_deref().and_then(crate::mapnames::canonical), None, "{read} → {clean:?}");
        }
        assert_eq!(clean_map_name("Prontera Market S").as_deref().and_then(crate::mapnames::canonical).as_deref(), Some("Prontera Market Street"));
    }

    /// The same market picture with 33 more rows above the game's (a picture of 1920 x 1113, a
    /// player's client on 16.10.2026): the usual place holds the minimap's foot, no name; under
    /// the minimap where it is, the name reads. (The picture shows the magnifier under the
    /// minimap only in part, on the light paving: `minimap::find` finds it in neither; up to
    /// 1.3.167 this test asked it to and failed from the start.)
    #[test]
    fn reads_the_map_under_the_minimap_found() {
        crate::skip_without_fixtures!();
        let market = load_png_rgba(&crate::testdata::path().join("hud_markt_hell.png")).unwrap();
        let mut lower = filled(market.w, market.h + 33, [30, 30, 30]);
        paste(&mut lower, &market, 0, 33);
        assert_eq!((map_label_box(&lower), usual_map_label(&lower)), (None, None));
        let here = crate::minimap::usual_place(&market).unwrap();
        let at = (here.0, here.1 + 33);
        assert_eq!(map_label_under(&lower, at).as_deref(), Some("Prontera Market Street"));
        assert_eq!(map_label_under(&market, here).as_deref(), Some("Prontera Market Street"));
        // A minimap so low that the box would leave the picture: nothing.
        assert_eq!(map_label_under(&market, (at.0, market.h - 150)), None);
    }

    /// The text area of a map box with `text` as the client draws it: centred, yellow over a
    /// black shadow one pixel right and down, on the box's dark fill (cell top 2 as in the
    /// fixtures).
    fn label_area(text: &str) -> Rgba {
        let (_, _, w, h) = LABEL;
        let mut area = filled(w, h, [30, 28, 22]);
        let pen = (w as i32 - crate::uifont::width(text).unwrap()) / 2;
        crate::uifont::paint(&mut area, pen + 1, 3, text, [0, 0, 0, 255]);
        crate::uifont::paint(&mut area, pen, 2, text, [255, 239, 57, 255]);
        area
    }

    /// A German client cuts "Nordfeld-Höhle 2. Ebene" to "Nordfeld-Höhle 2...." (or, were its box
    /// a pixel wider, "Nordfeld-Höhle 2. ..."). No picture of one exists: the boxes are drawn as
    /// the English ones are, glyph for glyph. The OCR read them "Nordfeld-H hle" for two thirds
    /// of the time (the market server's pieces, 15./16.10.2026), no map; the pixels keep the floor.
    #[test]
    fn the_pixels_keep_the_floor_the_ocr_loses() {
        for (shown, map) in [
            ("Nordfeld-Höhle 1....", "Nordfeld Cave 1F"),
            ("Nordfeld-Höhle 2....", "Nordfeld Cave 2F"),
            ("Nordfeld-Höhle 1. ...", "Nordfeld Cave 1F"),
            ("Nordfeld-Höhle 2. ...", "Nordfeld Cave 2F"),
            ("Northern Cave Lu...", "Northern Cave Luanda"),
            ("Sograt-Wüste", "Sograt Desert"),
            ("Nordfeld Cave 2F", "Nordfeld Cave 2F"),
        ] {
            let read = read_map_label(&label_area(shown));
            assert_eq!(read.as_deref(), Some(shown));
            assert_eq!(read.as_deref().and_then(crate::mapnames::canonical).as_deref(), Some(map), "{shown}");
        }
        // Cut before the floor, the name stands for two maps: none of them.
        let read = read_map_label(&label_area("Nordfeld-Höhle..."));
        assert_eq!(read.as_deref(), Some("Nordfeld-Höhle..."));
        assert_eq!(read.as_deref().and_then(crate::mapnames::canonical), None);
    }

    /// Ink no glyph explains (the mouse's tip, a window's yellow over the box): no text, so no
    /// guess from the rest; the OCR is asked then.
    #[test]
    fn foreign_ink_in_the_box_reads_nothing() {
        let mut area = label_area("Nordfeld-Höhle 1....");
        let i = ((9 * area.w + 100) * 4) as usize;
        area.data[i..i + 4].copy_from_slice(&[255, 239, 57, 255]);
        assert_eq!(read_map_label(&area), None);
        assert_eq!(read_map_label(&filled(119, 19, [30, 28, 22])), None);
    }

    #[test]
    fn reads_autohunt_state_from_sword_not_potion() {
        crate::skip_without_fixtures!();
        for (i, &expected) in FIXTURES.iter().enumerate() {
            let f = fixture(i);
            let icons = framed_icons(&f);
            assert_eq!(icons.len(), 2, "hud_win{i}: sword and potion");
            let sword = find_autohunt_icon(&f).unwrap_or_else(|| panic!("hud_win{i}: no sword"));
            assert_eq!(sword.state, expected, "hud_win{i}");
            assert_eq!(
                sword.x,
                icons.iter().map(|p| p.0).min().unwrap(),
                "hud_win{i}: sword is left of the potion"
            );
            assert!(sword.x + 200 < LABEL.0 as u32, "hud_win{i}: left of the map box");
        }
    }

    #[test]
    fn the_toggles_alone_tell_the_same_state() {
        crate::skip_without_fixtures!();
        // What the engine looks at every tick on a settled client: only the part around the
        // toggles where the full scan found them, a picture of its own.
        for (i, &expected) in FIXTURES.iter().enumerate() {
            let f = fixture(i);
            let sword = find_autohunt_icon(&f).unwrap();
            let (x, y, w, h) = toggles_area((sword.x, sword.y));
            assert!(w * h <= 110 * 55, "hud_win{i}: {w} x {h}");
            let part = f.crop(x as i32, y as i32, w, h);
            let near = toggles_near(&part, (sword.x - x, sword.y - y)).unwrap_or_else(|| panic!("hud_win{i}: not found in its part"));
            assert_eq!((near.state, near.x + x, near.y + y), (expected, sword.x, sword.y), "hud_win{i}");
        }
    }

    /// Top-right 440x240 crops of three of the user's clients on 5.11.2026 at 21:10 with the
    /// party window over the toggles (`hud_party<i>.png`: ThisIsAFK!, -Sandra-, Fiese_Hexe), all
    /// hunting with autohunt on.
    const PARTY: usize = 3;

    #[test]
    fn reads_the_toggles_under_the_party_window() {
        crate::skip_without_fixtures!();
        for i in 0..PARTY {
            let f = load_png_rgba(&crate::testdata::path().join(format!("hud_party{i}.png"))).unwrap();
            // The dark fills alone make no pair there: up to 1.3.274 their autohunt was unknown.
            let dark: Vec<(u32, u32, bool)> = framed_icons(&f).into_iter().map(|(x, y)| (x, y, false)).collect();
            assert_eq!(autohunt_pair(&f, &dark), None, "hud_party{i}");
            let sword = find_autohunt_icon(&f).unwrap_or_else(|| panic!("hud_party{i}: no sword"));
            assert_eq!(sword.state, On, "hud_party{i}");
            assert!((195..=202).contains(&sword.x) && (98..=104).contains(&sword.y), "hud_party{i}: {sword:?}");
            // The look of every tick at the part around them tells the same.
            let (x, y, w, h) = toggles_area((sword.x, sword.y));
            let part = f.crop(x as i32, y as i32, w, h);
            assert_eq!(toggles_near(&part, (sword.x - x, sword.y - y)).map(|t| t.state), Some(On), "hud_party{i}");
            assert_eq!(toggles_anywhere(&f).map(|t| t.state), Some(On), "hud_party{i}");
            assert!(!is_loading_screen(&f), "hud_party{i}");
        }
    }

    #[test]
    fn reads_the_toggles_over_a_bright_skill_effect() {
        crate::skip_without_fixtures!();
        // A player's classic look (19.10.2026): the toggles under the hotkey bar, a fiery skill
        // effect behind them. Their fill turned light: the client counted as out of the game.
        let f = load_png_rgba(&crate::testdata::path().join("toggles_klassisch_effekt.png")).unwrap();
        let sword = toggles_anywhere(&f).expect("Schwert");
        assert_eq!((sword.x, sword.y, sword.state), (102, 6, On));
    }

    #[test]
    fn light_pictures_show_no_toggles() {
        crate::skip_without_fixtures!();
        // Pictures where a light fill alone made a pair: the pastel artwork of the loading and
        // server screens, a white window with a blue title bar over monsters.
        for name in ["lobby_loading", "diag_lobby_bitte_warten", "uiskalierung_130_serverwahl", "mobbars_brutalus", "mobbars_none"] {
            let f = load_png_rgba(&crate::testdata::path().join(format!("{name}.png"))).unwrap();
            assert_eq!(find_autohunt_icon(&f), None, "{name}");
            assert_eq!(toggles_anywhere(&f), None, "{name}");
        }
    }

    #[test]
    fn hud_follows_the_top_right_corner() {
        crate::skip_without_fixtures!();
        let mut frame = filled(1280, 720, [70, 60, 50]);
        paste(&mut frame, &fixture(3), 1280 - 440, 0);
        let (x, y, w, h) = LABEL;
        assert_eq!(map_label_box(&frame), Some((x + 1280 - 440, y, w, h)));
        assert_eq!(autohunt_state(&frame), Some(Off));
        assert!(!is_loading_screen(&frame));
    }

    #[test]
    fn black_and_noise_frames_have_no_hud() {
        for frame in [filled(1920, 1440, [0, 0, 0]), noise(1920, 1440)] {
            assert_eq!(map_label_box(&frame), None);
            assert_eq!(autohunt_state(&frame), None);
            assert!(is_loading_screen(&frame));
        }
        assert_eq!(autohunt_state(&Rgba::default()), None);
        assert!(is_loading_screen(&Rgba::default()));
    }

    #[test]
    fn detects_loading_and_teleport_screens() {
        crate::skip_without_fixtures!();
        for i in 0..FIXTURES.len() {
            assert!(!is_loading_screen(&fixture(i)), "hud_win{i}");
        }
        // Fade to black while the HUD is still drawn.
        let mut fade = filled(1920, 1440, [3, 3, 5]);
        paste(&mut fade, &fixture(0), 1920 - 440, 0);
        assert!(map_label_box(&fade).is_some());
        assert!(is_loading_screen(&fade));
        // Loading artwork: bright picture, no HUD.
        let mut art = fixture(0);
        for (i, px) in art.data.chunks_exact_mut(4).enumerate() {
            let (x, y) = ((i as u32 % art.w) as u8, (i as u32 / art.w) as u8);
            px.copy_from_slice(&[x, y / 2 + 60, 180 - y / 2, 255]);
        }
        assert!(!mostly_black(&art));
        assert!(is_loading_screen(&art));
    }

    #[test]
    fn cleans_map_names() {
        for raw in [
            "Nordfeld Cave 2F",
            "Nordfeld Cave ZF",
            "Nordfeld Cave zF\n",
            "NordfeId Cave 2F",
            "Nordfe1d Cave 2F",
            "| Nordfeld Cave 2F |",
            "Nordfeld  Cave 2 F",
            "Nordfeld Cave 2E",
            "Nordfeld Cave2F",
            "‘Nordfeld Cave 2F.",
            "Nordfeld Cave 2F l",
        ] {
            assert_eq!(clean_map_name(raw).as_deref(), Some("Nordfeld Cave 2F"), "{raw:?}");
        }
        for raw in [
            "Undersea Cave 1F",
            "Undersea Cave lF",
            "Undersea Cave IF",
            "Undersea Cave |F",
            "Undersea Cave !F",
            "Undersea Cave 1 F",
            "Undersea Cave l F",
            "Undersea Cave 1f",
            "\"Undersea Cave 1F\"",
            "i Undersea Cave 1F|",
        ] {
            assert_eq!(clean_map_name(raw).as_deref(), Some("Undersea Cave 1F"), "{raw:?}");
        }
        assert_eq!(clean_map_name("Byalan lsland 1OF").as_deref(), Some("Byalan Island 10F"));
        assert_eq!(clean_map_name("Pr0ntera").as_deref(), Some("Prontera"));
        for junk in ["", "  | . ", "55 158", "F", "2F"] {
            assert_eq!(clean_map_name(junk), None, "{junk:?}");
        }
    }
}
