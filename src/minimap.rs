//! The map a character is on, from its minimap. The game's own look prints the map name in a box
//! under the minimap (see `hud::map_label_box`); the classic look shows only the minimap and the
//! coordinates. Both draw the same minimap at the same place: the whole map, half transparent
//! over the game. Its shape (the darker parts against the rest) tells the maps apart whatever
//! shows through behind it, so a map whose name was read once next to its minimap is known again
//! by its minimap alone.

use crate::imageops::Rgba;
use serde::{Deserialize, Serialize};

/// The magnifier left of the coordinates under the minimap: `#` white, `.` not white, `?` either.
const MAGNIFIER: [&str; 12] = [
    "...####......",
    "..#??###.....",
    ".##....##....",
    "#?......?#...",
    "##......?#...",
    "##......##...",
    "##......?#...",
    ".#?....##....",
    "..#??###?#...",
    "...####.#?#..",
    ".........#?#.",
    "..........##.",
];
/// The minimap square (128 px) ends this far above the magnifier's top.
const SIDE: u32 = 128;
const ABOVE: u32 = 129;
/// Where the magnifier is looked for: this far from the top right corner.
const SEARCH: (u32, u32) = (420, 420);
/// Cells of the fingerprint per side (8 px each).
const GRID: usize = 16;
/// Fingerprints of one map from two clients differ by about 180 (sum over the cells of up to 64
/// pixels each); of two maps by thousands.
pub const SAME_MAP: u32 = 900;

fn white(p: [u8; 4]) -> bool {
    p[0].min(p[1]).min(p[2]) > 200
}

/// The minimap square `(x, y)` (128 x 128 px) of a client picture, found by the magnifier under it.
pub fn find(frame: &Rgba) -> Option<(u32, u32)> {
    let (w, h) = (MAGNIFIER[0].len() as u32, MAGNIFIER.len() as u32);
    let x_from = frame.w.saturating_sub(SEARCH.0);
    for y in ABOVE..frame.h.min(SEARCH.1).saturating_sub(h) {
        'x: for x in x_from..frame.w.saturating_sub(w) {
            for (dy, row) in MAGNIFIER.iter().enumerate() {
                for (dx, c) in row.bytes().enumerate() {
                    let on = white(frame.px(x + dx as u32, y + dy as u32));
                    match c {
                        b'#' if !on => continue 'x,
                        b'.' if on => continue 'x,
                        _ => {}
                    }
                }
            }
            if x + SIDE <= frame.w {
                return Some((x, y - ABOVE));
            }
        }
    }
    None
}

/// Pixel signature of the coordinates under the minimap at `at` (white digits right of the
/// magnifier): equal signatures mean the character did not move. Also in the classic look,
/// where there is no map name box to find them by.
pub fn position_signature(frame: &Rgba, at: (u32, u32)) -> Option<u64> {
    let (x0, y0, w, h) = (at.0 + 20, at.1 + ABOVE, 64u32, 12u32);
    if x0 + w > frame.w || y0 + h > frame.h {
        return None;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut ink = 0;
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            let on = white(frame.px(x, y));
            ink += on as u32;
            hash = (hash ^ on as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    (ink >= 15).then_some(hash)
}

/// The coordinates right of the magnifier, in the window font (`uifont`: Tahoma at -12, the same
/// glyphs): the pen of their first digit this far right of the minimap's left edge, the cell top
/// 3 rows above the magnifier's (a digit's ink starts in the cell's fourth row).
const XY_PEN: u32 = 23;
const XY_TOP: u32 = ABOVE - 3;
/// The columns looked at: from right of the magnifier to the zoom buttons, whose "+" reaches
/// left to column 72 (the column after a third digit of `y`, blank in every digit).
const XY_FROM: u32 = 13;
const XY_END: u32 = 72;

/// What white and black the coordinates are told by (every channel from the first, every channel
/// up to the second). The client draws them in pure black one column to the left and in pure
/// white over that, so the column before every white pixel is either: in 220 frames of the
/// author's clients (the game's own look and the classic one, Prontera's market, fields and
/// dungeons) exactly so, nothing else that white there. 16-bit colour makes the white (248, 252,
/// 248): `EXACT` still takes it. Softened edges (anti-aliasing forced by the graphics driver, 10 %
/// from each pixel's neighbours) take the white down to about 230 and the black up to about 25:
/// `SOFT` reads those; on Prontera's light paving it sees ink all around and reads nothing (where
/// `EXACT` reads).
const EXACT: (u8, u8) = (248, 7);
const SOFT: (u8, u8) = (200, 70);

/// The ink of the coordinates in row `y` over the columns `x0..x1`: the white of runs that begin
/// right of black. The client draws every pixel of a digit in black one column to the left and in
/// white over that, so each white run of the digits begins right of black; white of the world
/// under them begins right of something else. Up to 1.3.158 any white beside white was ink: on
/// Prontera's light paving, pure white in places, a speck right under the digits (still in their
/// cell) made them unreadable, and the market's rows went out without the place they were read
/// at (Mafioso from 17.10.2026 14:13, 170 145 under the minimap, read nowhere).
fn xy_row(frame: &Rgba, y: u32, x0: u32, x1: u32, (white, black): (u8, u8)) -> Vec<bool> {
    let rgb = |x: u32| {
        let p = frame.px(x, y);
        [p[0], p[1], p[2]]
    };
    let is_white = |x: u32| rgb(x).iter().all(|&c| c >= white);
    let is_black = |x: u32| rgb(x).iter().all(|&c| c <= black);
    let mut ink = Vec::with_capacity(x1.saturating_sub(x0) as usize);
    // From a little further left: a run reaching into the first column began there.
    let (mut run, mut was_white) = (false, false);
    for x in x0.saturating_sub(16).max(1)..x1 {
        let w = is_white(x);
        if w && !was_white {
            run = is_black(x - 1);
        }
        if x >= x0 {
            ink.push(w && run);
        }
        was_white = w;
    }
    ink
}

/// The digit whose glyph the ink columns show from `pen` on, and its advance: exactly, over the
/// whole advance (columns past the end of `cols` count as blank, as the last column of every
/// digit's advance is).
fn digit_at(cols: &[u16], pen: usize) -> Option<(u32, usize)> {
    (0..10).find_map(|d| {
        let g = crate::uifont::glyph(char::from_digit(d, 10)?)?;
        let fits = (0..g.adv).all(|c| {
            let i = c - g.x0;
            let want = if (0..g.w()).contains(&i) { g.cols[i as usize] } else { 0 };
            cols.get(pen + c as usize).map_or(want == 0, |&have| have == want)
        });
        fits.then_some((d, g.adv as usize))
    })
}

/// The character's coordinates (map cells x, y) under the minimap at `at`, read exactly from
/// the pixels: "x  y" (two spaces between) from the pen at `XY_PEN`, every column from the
/// magnifier to the zoom buttons explained by the digits, or nothing (a window or the mouse over
/// them, no minimap there). Read with the colours as drawn, else as softened edges leave them
/// (see `EXACT`).
pub fn position(frame: &Rgba, at: (u32, u32)) -> Option<(u16, u16)> {
    let top = at.1 + XY_TOP;
    if at.0 + XY_END > frame.w || top + crate::uifont::CELL > frame.h {
        return None;
    }
    [EXACT, SOFT].into_iter().find_map(|colours| {
        let rows: Vec<Vec<bool>> = (0..crate::uifont::CELL).map(|r| xy_row(frame, top + r, at.0 + XY_FROM, at.0 + XY_END, colours)).collect();
        let cols: Vec<u16> = (0..(XY_END - XY_FROM) as usize).map(|i| rows.iter().enumerate().filter(|(_, row)| row[i]).fold(0u16, |c, (r, _)| c | 1 << r)).collect();
        decode_xy(&cols)
    })
}

/// The part of a picture read every tick while a character fights a mini boss (see
/// `bossmarks`), from the minimap's top left corner: the minimap square and the coordinates under
/// it. Grabbed alone at the minimap's place, `position(&part, (0, 0))` reads the coordinates and
/// `map_side(&part, (0, 0), ..)` the map's size.
pub const READ_AREA: (u32, u32) = (SIDE, XY_TOP + crate::uifont::CELL);

/// What counts as the white of the character's arrow on the minimap: every channel from this up.
/// The arrow of today's client is drawn white (23 to 35 pixels); the first try takes only the
/// whitest, which keeps a party member's square apart that touches it, the second also the
/// arrow's edges.
const ARROW_WHITE: [u8; 2] = [230, 200];
/// An arrow is a patch of white pixels this many at least and at most, inside this many pixels
/// each way.
const ARROW_PIXELS: (usize, usize) = (12, 80);
const ARROW_BOX: u32 = 16;
/// The two sizes the arrow tells (see `map_side`) agree this closely on the arrow (0.1 to 1.4 %
/// in the frames of 29.11.2026), and hardly on anything else.
const SIDE_AGREE: f32 = 0.025;
/// Nearer than this to the minimap's left or bottom edge the arrow tells the size too roughly.
const SIDE_EDGE: f32 = 8.0;

/// The size of the map in cells (its side: the maps of the mini bosses are square), from where
/// the character's arrow stands on the minimap at `at` while it stands on the cell `cell`.
///
/// The minimap shows the whole map on its 128 pixels, cell (0, 0) at the bottom left: the cell
/// (x, y) of a map of n x n cells is drawn at x * 128 / n from the left and y * 128 / n up from
/// the bottom (measured 29.11.2026 on five characters in Clock Tower B4F, 300 x 300, and one in
/// Clock Tower B1F, 320 x 320: within a pixel). So the arrow's place says n twice, once by x and
/// once by y; a patch of white whose two answers agree is the arrow. `None` when no patch or
/// more than one agrees (the arrow under a party member's square, near the edge, a zoomed
/// minimap, which shows a part of the map), or the arrow is drawn otherwise (the older client's
/// arrow with an orange glow has only a few white pixels at its tip).
pub fn map_side(frame: &Rgba, at: (u32, u32), cell: (u16, u16)) -> Option<f32> {
    if at.0 + SIDE > frame.w || at.1 + SIDE > frame.h {
        return None;
    }
    ARROW_WHITE.into_iter().find_map(|white| {
        let fits = arrow_sides(frame, at, cell, white);
        match fits.as_slice() {
            [n] => Some(*n),
            _ => None,
        }
    })
}

/// The sizes the white patches on the minimap at `at` tell where both answers agree (see
/// `map_side`), `white` the least of every channel.
fn arrow_sides(frame: &Rgba, at: (u32, u32), cell: (u16, u16), white: u8) -> Vec<f32> {
    let n = SIDE as usize;
    let on: Vec<bool> = (0..SIDE * SIDE)
        .map(|i| {
            let p = frame.px(at.0 + i % SIDE, at.1 + i / SIDE);
            p[0].min(p[1]).min(p[2]) >= white
        })
        .collect();
    let mut seen = vec![false; n * n];
    let mut fits = Vec::new();
    let mut stack = Vec::new();
    for start in 0..n * n {
        if !on[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut count, mut sx, mut sy) = (0usize, 0usize, 0usize);
        let (mut x0, mut x1, mut y0, mut y1) = (n, 0, n, 0);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % n, i / n);
            count += 1;
            (sx, sy) = (sx + x, sy + y);
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if (0..n as i32).contains(&nx) && (0..n as i32).contains(&ny) {
                        let j = ny as usize * n + nx as usize;
                        if on[j] && !seen[j] {
                            seen[j] = true;
                            stack.push(j);
                        }
                    }
                }
            }
        }
        if count < ARROW_PIXELS.0 || count > ARROW_PIXELS.1 || (x1 - x0 + 1) as u32 > ARROW_BOX || (y1 - y0 + 1) as u32 > ARROW_BOX {
            continue;
        }
        // The middle of the patch, pixel centres.
        let (cx, cy) = (sx as f32 / count as f32 + 0.5, sy as f32 / count as f32 + 0.5);
        if cx < SIDE_EDGE || SIDE as f32 - cy < SIDE_EDGE {
            continue;
        }
        let by_x = SIDE as f32 * f32::from(cell.0) / cx;
        let by_y = SIDE as f32 * f32::from(cell.1) / (SIDE as f32 - cy);
        if (by_x - by_y).abs() <= SIDE_AGREE * by_x.max(by_y) && (80.0..=800.0).contains(&by_x) {
            fits.push((by_x + by_y) / 2.0);
        }
    }
    fits
}

/// Where the cell `cell` of a map of `side` x `side` cells is drawn on the minimap (pixels from
/// its top left corner), see `map_side`.
pub fn cell_on_minimap(cell: (u16, u16), side: f32) -> (f32, f32) {
    let k = SIDE as f32 / side;
    ((f32::from(cell.0) + 0.5) * k, SIDE as f32 - (f32::from(cell.1) + 0.5) * k)
}

/// Where the client draws the minimap: its left edge this far left of the picture's right edge,
/// its top this far down (in every frame of the author's clients, both looks).
const USUAL: (u32, u32) = (144, 16);

/// The character's coordinates in a client picture and the minimap they were read under: where
/// [`find`] finds it, else where the client draws it (`USUAL`): 16-bit colour and softened edges
/// take the magnifier's ring below the white `find` looks for, and a lower bar for it finds
/// magnifiers in the lobby's pictures. The digits read exactly or not at all.
pub fn coordinates(frame: &Rgba) -> Option<((u32, u32), (u16, u16))> {
    find(frame).into_iter().chain(usual_place(frame)).find_map(|at| Some((at, position(frame, at)?)))
}

/// The minimap square of a client picture: where [`find`] finds it, else where the client draws
/// it when the coordinates under it read there. On Prontera Market Street's near-white paving
/// the magnifier is lost (found in 3 of 10 frames of the 17.10.2026 tour), the coordinates read.
pub fn locate(frame: &Rgba) -> Option<(u32, u32)> {
    find(frame).or_else(|| usual_place(frame).filter(|&at| position(frame, at).is_some()))
}

/// Where the client draws the minimap in a picture of this size (`USUAL`).
pub fn usual_place(frame: &Rgba) -> Option<(u32, u32)> {
    frame.w.checked_sub(USUAL.0).map(|x| (x, USUAL.1))
}

/// "x  y" from the ink columns from `XY_FROM` on, every column explained, or nothing.
fn decode_xy(cols: &[u16]) -> Option<(u16, u16)> {
    let mut p = (XY_PEN - XY_FROM) as usize;
    if cols[..p].iter().any(|&c| c != 0) {
        return None;
    }
    let gap = 2 * crate::uifont::glyph(' ')?.adv as usize;
    let mut xy = [0u32; 2];
    for (k, v) in xy.iter_mut().enumerate() {
        if k == 1 {
            if cols.get(p..p + gap)?.iter().any(|&c| c != 0) {
                return None;
            }
            p += gap;
        }
        let mut n = 0;
        while let Some((d, adv)) = digit_at(cols, p) {
            (*v, n, p) = (*v * 10 + d, n + 1, p + adv);
        }
        if !(1..=3).contains(&n) {
            return None;
        }
    }
    if cols.get(p..).is_some_and(|rest| rest.iter().any(|&c| c != 0)) {
        return None;
    }
    Some((xy[0] as u16, xy[1] as u16))
}

/// The shape of the map: for each of 16 x 16 cells, how many of its pixels are clearly darker
/// than the minimap as a whole.
pub type Print = Vec<u8>;

pub fn print(frame: &Rgba, at: (u32, u32)) -> Option<Print> {
    if at.0 + SIDE > frame.w || at.1 + SIDE > frame.h {
        return None;
    }
    let lum = |x: u32, y: u32| {
        let p = frame.px(at.0 + x, at.1 + y);
        (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3
    };
    let mut all: Vec<u32> = (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))).map(|(x, y)| lum(x, y)).collect();
    all.sort_unstable();
    let limit = all[all.len() / 2] * 3 / 4;
    let cell = SIDE / GRID as u32;
    let mut out = vec![0u8; GRID * GRID];
    for y in 0..SIDE {
        for x in 0..SIDE {
            if lum(x, y) < limit {
                out[(y / cell) as usize * GRID + (x / cell) as usize] += 1;
            }
        }
    }
    // An empty or uniform square (hidden minimap, a loading screen) says nothing.
    let dark: u32 = out.iter().map(|&v| v as u32).sum();
    (dark >= 300 && dark <= SIDE * SIDE * 3 / 4).then_some(out)
}

pub fn distance(a: &[u8], b: &[u8]) -> u32 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u32).sum()
}

/// Maps known by their minimap: learnt where the name box was read, and shipped with the
/// program for maps learnt on the author's clients.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct MapBook {
    /// (map name, fingerprint as hex), a few per map.
    pub maps: Vec<(String, String)>,
}

fn hex(p: &[u8]) -> String {
    p.iter().map(|b| format!("{:02x}", b)).collect()
}

fn unhex(h: &str) -> Option<Print> {
    if h.len() != GRID * GRID * 2 {
        return None;
    }
    (0..GRID * GRID).map(|i| u8::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok()).collect()
}

/// Fingerprints of one map that are this close add nothing.
const KEEP_APART: u32 = 250;
/// Fingerprints kept per map.
const PER_MAP: usize = 4;

impl MapBook {
    /// The maps learnt on the author's clients, shipped with the program.
    pub fn shipped() -> MapBook {
        serde_json::from_str(include_str!("../assets/minimaps.json")).unwrap_or_default()
    }

    /// Adds what `other` knows and this book does not.
    pub fn merge(&mut self, other: &MapBook) {
        for (name, h) in &other.maps {
            if let Some(p) = unhex(h) {
                self.learn(name, &p);
            }
        }
    }

    /// Notes the minimap of a map whose name was read. Returns whether the book changed.
    pub fn learn(&mut self, name: &str, p: &Print) -> bool {
        let close = |(n, h): &(String, String)| n == name && unhex(h).is_some_and(|q| distance(&q, p) <= KEEP_APART);
        if self.maps.iter().any(close) || self.maps.iter().filter(|(n, _)| n == name).count() >= PER_MAP {
            return false;
        }
        // Another map with this shape: the same map under another read of its name, or two maps
        // too alike to tell apart; neither is learnt. With room to spare: a minimap learnt under
        // the wrong name puts prices and hunts on a wrong map.
        if self.maps.iter().any(|(n, h)| n != name && unhex(h).is_some_and(|q| distance(&q, p) <= 2 * SAME_MAP)) {
            return false;
        }
        self.maps.push((name.to_string(), hex(p)));
        true
    }

    /// Puts the book right: names to the maps' full names (`mapnames::canonical`, "Prontera Market
    /// S" learnt from the cut name box), and out with every picture that lies closer to another
    /// map's than to its own map's other ones (learnt under the wrong name, as when the name box
    /// showed the new map while the minimap still showed the old one), or, the only one of its
    /// map, within twice `SAME_MAP` of another map. Returns how many went.
    pub fn tidy(&mut self) -> usize {
        for (n, _) in self.maps.iter_mut() {
            if let Some(full) = crate::mapnames::canonical(n) {
                *n = full;
            }
        }
        let before = self.maps.len();
        self.maps.retain(|(_, h)| unhex(h).is_some());
        // One at a time: a wrong picture makes the right ones of the map it shows look wrong as
        // well. Of the suspects, the one with the fewest pictures of its own map around it goes
        // first; then everything is looked at again.
        loop {
            let prints: Vec<(&str, Print)> = self.maps.iter().filter_map(|(n, h)| Some((n.as_str(), unhex(h)?))).collect();
            let near = |i: usize, own: bool| -> Vec<u32> {
                prints.iter().enumerate().filter(|(j, (m, _))| *j != i && (*m == prints[i].0) == own).map(|(_, (_, q))| distance(q, &prints[i].1)).collect()
            };
            let suspect = (0..prints.len())
                .filter(|&i| match (near(i, true).into_iter().min(), near(i, false).into_iter().min()) {
                    (_, None) => false,
                    (Some(own), Some(other)) => other < own,
                    (None, Some(other)) => other <= 2 * SAME_MAP,
                })
                .min_by_key(|&i| (near(i, true).into_iter().filter(|d| *d <= 2 * SAME_MAP).count(), std::cmp::Reverse(i)));
            match suspect {
                Some(i) => {
                    self.maps.remove(i);
                }
                None => break,
            }
        }
        before - self.maps.len()
    }

    /// The map of this minimap: the closest known one, when it is close and no other map is.
    pub fn lookup(&self, p: &Print) -> Option<&str> {
        let mut best: Option<(&str, u32)> = None;
        let mut second = u32::MAX;
        for (n, h) in &self.maps {
            let Some(q) = unhex(h) else { continue };
            let d = distance(&q, p);
            match best {
                Some((bn, bd)) if bn == n => best = Some((bn, bd.min(d))),
                Some((_, bd)) if d < bd => {
                    second = bd;
                    best = Some((n, d));
                }
                Some(_) => second = second.min(d),
                None => best = Some((n, d)),
            }
        }
        let (name, d) = best?;
        (d <= SAME_MAP && second > 2 * d.max(1)).then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Rgba {
        crate::imageops::load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    #[test]
    fn the_minimap_tells_the_map_also_without_its_name() {
        crate::skip_without_fixtures!();
        // Top right corners (320 x 260) of 1920 px wide clients: the classic look on Northern Cave
        // Lu, the game's own look on the same map, on Sograt Desert and twice on Nordfeld Cave 2F.
        let names = ["minimap_classic_northern.png", "minimap_zero_northern.png", "minimap_zero_sograt.png", "minimap_zero_nordfeld_a.png", "minimap_zero_nordfeld_b.png"];
        let prints: Vec<Print> = names
            .iter()
            .map(|n| {
                let f = fixture(n);
                let at = find(&f).unwrap_or_else(|| panic!("{n}"));
                assert_eq!(at, (176, 16), "{n}");
                print(&f, at).unwrap()
            })
            .collect();
        assert!(distance(&prints[0], &prints[1]) <= SAME_MAP / 3);
        assert!(distance(&prints[3], &prints[4]) <= SAME_MAP / 3);
        for (a, b) in [(0, 2), (0, 3), (2, 3), (1, 4)] {
            assert!(distance(&prints[a], &prints[b]) > 3 * SAME_MAP, "{a} {b}");
        }
        // Learnt where the name was read, known again in the classic look.
        let mut book = MapBook::default();
        assert!(book.learn("Northern Cave Lu", &prints[1]));
        assert!(book.learn("Sograt Desert", &prints[2]));
        assert!(book.learn("Nordfeld Cave 2F", &prints[3]));
        assert!(!book.learn("Nordfeld Cave 2F", &prints[4]), "close to the one known");
        assert!(!book.learn("Nordfeld Cave ZF", &prints[4]), "a misread name of a known shape");
        assert_eq!(book.lookup(&prints[0]), Some("Northern Cave Lu"));
        assert_eq!(book.lookup(&prints[4]), Some("Nordfeld Cave 2F"));
        let json = serde_json::to_string(&book).unwrap();
        assert_eq!(serde_json::from_str::<MapBook>(&json).unwrap(), book);
        // The coordinates under it: 115 146 and 109 38.
        let (a, b) = (fixture(names[0]), fixture(names[1]));
        assert!(position_signature(&a, (176, 16)).is_some());
        assert_ne!(position_signature(&a, (176, 16)), position_signature(&b, (176, 16)));
        // No minimap, no map.
        assert_eq!(find(&Rgba::new(800, 600)), None);
        assert_eq!(MapBook::default().lookup(&prints[0]), None);
    }

    /// The coordinates under the minimap, read from the pixels of real clients: both looks,
    /// two and three digits, on dark ground and on Prontera's light paving (the market frame).
    #[test]
    fn the_coordinates_under_the_minimap_read_exactly() {
        crate::skip_without_fixtures!();
        let truth = [
            ("minimap_classic_northern.png", (115, 146)),
            ("minimap_zero_nordfeld_a.png", (138, 218)),
            ("minimap_zero_nordfeld_b.png", (96, 250)),
            ("minimap_zero_northern.png", (109, 38)),
            ("minimap_zero_sograt.png", (125, 277)),
            ("hud_win0.png", (55, 158)),
            ("hud_win1.png", (211, 44)),
            ("hud_win2.png", (199, 197)),
            ("hud_win3.png", (24, 217)),
            ("hud_win4.png", (87, 204)),
            ("hud_win5.png", (71, 70)),
            ("hud_win6.png", (94, 250)),
            ("hud_win7.png", (14, 218)),
            ("hud_win8.png", (38, 51)),
            ("hud_win9.png", (209, 44)),
            ("shop_frame_affixes.png", (155, 151)),
        ];
        for (name, xy) in truth {
            let f = fixture(name);
            let at = find(&f).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(position(&f, at), Some(xy), "{name}");
            assert_eq!(coordinates(&f), Some((at, xy)), "{name}");
        }
        // 16-bit colour (the white 248, 252, 248) on the market's light paving: read all the same,
        // where the client draws the minimap (its magnifier's ring falls below `find`'s white).
        let mut f16 = fixture("shop_frame_affixes.png");
        for p in f16.data.chunks_exact_mut(4) {
            for (c, bits) in [5, 6, 5].into_iter().enumerate() {
                p[c] = p[c] >> (8 - bits) << (8 - bits);
            }
        }
        assert_eq!(find(&f16), None);
        assert_eq!(coordinates(&f16), Some(((f16.w - USUAL.0, USUAL.1), (155, 151))));
        // Exact or nothing: a white speck in the gap, a digit cut short, the text one row off.
        let put = |img: &mut Rgba, x: u32, y: u32, c: [u8; 4]| {
            let i = ((y * img.w + x) * 4) as usize;
            img.data[i..i + 4].copy_from_slice(&c);
        };
        let f = fixture("hud_win5.png");
        let at = find(&f).unwrap();
        let mut speck = f.clone();
        let (x, y) = (at.0 + XY_PEN + 2 * 7 + 3, at.1 + ABOVE + 4);
        put(&mut speck, x - 1, y, [0, 0, 0, 255]);
        put(&mut speck, x, y, [255; 4]);
        assert_eq!(position(&speck, at), None, "ink no digit explains");
        let mut cut = f.clone();
        for dy in 0..12 {
            for dx in XY_PEN..XY_PEN + 7 {
                put(&mut cut, at.0 + dx, at.1 + ABOVE + dy, [40, 40, 40, 255]);
            }
        }
        assert_eq!(position(&cut, at), None, "the first digit gone");
        assert_eq!(position(&f, (at.0, at.1 + 1)), None);
        assert_eq!(position(&f, (at.0 + 1, at.1)), None);
        assert_eq!(position(&Rgba::new(800, 600), (600, 16)), None);
        // Pure white of the world right under the digits, still in their cell (Prontera's light
        // paving): no ink, it begins right of no black. Up to 1.3.158 it was, and nothing read.
        let mut paving = f.clone();
        let (x, y) = (at.0 + XY_PEN + 1, at.1 + XY_TOP + 13);
        for dy in 0..3 {
            put(&mut paving, x - 1, y + dy, [220, 214, 205, 255]);
            for dx in 0..3 {
                put(&mut paving, x + dx, y + dy, [255; 4]);
            }
        }
        assert_eq!(position(&paving, at), Some((71, 70)));
    }

    /// The small part at the minimap's place alone reads as the whole picture does.
    #[test]
    fn the_coordinates_read_from_the_small_part_alone() {
        crate::skip_without_fixtures!();
        for (name, xy) in [("hud_win5.png", (71, 70)), ("minimap_zero_sograt.png", (125, 277)), ("shop_frame_affixes.png", (155, 151)), ("minimap_classic_northern.png", (115, 146))] {
            let f = fixture(name);
            let at = find(&f).unwrap_or_else(|| panic!("{name}"));
            let part = f.crop(at.0 as i32, at.1 as i32, READ_AREA.0, READ_AREA.1);
            assert_eq!((part.w, part.h), READ_AREA);
            assert_eq!(position(&part, (0, 0)), Some(xy), "{name}");
        }
    }

    /// The map's size from the character's arrow (29.11.2026, the clients of the user): five
    /// characters in Clock Tower B4F (300 x 300 cells), one in Clock Tower B1F (320 x 320) in the
    /// classic look. A read is within 3 % of the truth or none: the arrow half under a party
    /// member's square (`_halb`) tells nothing.
    #[test]
    fn the_arrow_tells_the_maps_size() {
        crate::skip_without_fixtures!();
        let cases = [
            ("minimap_pfeil_b1f_klassisch.png", (260, 209), 320.0),
            ("minimap_pfeil_b4f_a.png", (174, 134), 300.0),
            ("minimap_pfeil_b4f_b.png", (222, 125), 300.0),
            ("minimap_pfeil_b4f_c.png", (136, 143), 300.0),
            ("minimap_pfeil_b4f_party.png", (121, 152), 300.0),
            ("minimap_pfeil_b4f_halb.png", (121, 151), 300.0),
        ];
        let mut read = 0;
        for (name, cell, truth) in cases {
            let f = fixture(name);
            let at = find(&f).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(position(&f, at), Some(cell), "{name}");
            if let Some(side) = map_side(&f, at, cell) {
                assert!((side - truth).abs() <= 0.03 * truth, "{name}: {side} for {truth}");
                read += 1;
                // The part grabbed in a fight reads alike.
                let part = f.crop(at.0 as i32, at.1 as i32, READ_AREA.0, READ_AREA.1);
                assert_eq!(map_side(&part, (0, 0), cell), Some(side), "{name}");
            }
        }
        assert!(read >= 4, "{read} of 6 read");
        // The whitest pixels alone: exact on a clean arrow.
        let f = fixture("minimap_pfeil_b4f_a.png");
        let side = map_side(&f, find(&f).unwrap(), (174, 134)).unwrap();
        assert!((side - 300.0).abs() < 4.0, "{side}");
        // Another cell than the one the arrow stands on: no patch agrees.
        assert_eq!(map_side(&f, find(&f).unwrap(), (60, 250)), None);
        // Where a cell is drawn: the arrow's place back from its cell and the size.
        let (x, y) = cell_on_minimap((174, 134), 300.0);
        assert!((x - 74.5).abs() < 1.0 && (y - 70.6).abs() < 1.5, "{x} {y}");
        assert_eq!(cell_on_minimap((0, 0), 128.0), (0.5, 127.5));
    }

    /// The classic look on Prontera Market Street (Mafioso, 17.10.2026): the magnifier lost on
    /// the light paving, the coordinates read where the client draws the minimap. The paving
    /// corner (14:22) has pure white right under "170 145": read nowhere up to 1.3.158.
    #[test]
    fn the_coordinates_read_on_the_markets_paving() {
        crate::skip_without_fixtures!();
        for (name, at, xy) in [
            ("minimap_classic_market_a.png", (176, 16), (161, 143)),
            ("minimap_classic_market_b.png", (176, 16), (131, 170)),
            ("minimap_classic_market_c.png", (176, 16), (141, 154)),
            ("minimap_classic_market_e.png", (36, 16), (181, 151)),
            ("minimap_classic_market_paving.png", (176, 16), (170, 145)),
        ] {
            assert_eq!(coordinates(&fixture(name)), Some((at, xy)), "{name}");
        }
    }

    /// A picture learnt under a wrong name goes, names get their full form, the rest stays.
    #[test]
    fn tidy_drops_pictures_of_another_map() {
        // Prints made up: a value per cell; two maps far apart, a third close to the first.
        let print = |v: u8| -> Print { vec![v; GRID * GRID] };
        let mut book = MapBook::default();
        let add = |b: &mut MapBook, n: &str, v: u8| b.maps.push((n.to_string(), hex(&print(v))));
        add(&mut book, "Sograt Desert", 10);
        add(&mut book, "Sograt Desert", 12);
        add(&mut book, "Prontera Market S", 60);
        add(&mut book, "Prontera Market S", 11); // learnt while the minimap still showed Sograt
        add(&mut book, "Northern Cave Lu", 120);
        assert_eq!(book.tidy(), 1);
        let names: Vec<&str> = book.maps.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Sograt Desert", "Sograt Desert", "Prontera Market Street", "Northern Cave Luanda"]);
        assert_eq!(book.lookup(&print(11)), Some("Sograt Desert"));
        assert_eq!(book.tidy(), 0, "nothing more to do");
        // Learning keeps room: a picture this close to another map is not learnt.
        assert!(!book.learn("Prontera Market Street", &print(14)));
    }
}
