//! Portrait of the player's own character for the overview.
//!
//! The best source is the equipment window (Alt+Q): it renders the character from the
//! front on a striped light background that can be keyed out exactly. Without it the
//! character is cut out of the game world above its own HP/SP bar. Such shots are scored
//! for clutter, merged sprites and a visible face, and [`PortraitPicker`] keeps the best
//! portrait seen over time.

use crate::imageops::Rgba;
use crate::pixel;
use std::ops::RangeInclusive;

/// Edge length of the square portraits.
pub const SIZE: u32 = 128;

/// World shots scoring below this (no clear face, clutter) are not worth showing.
pub const MIN_WORLD_SCORE: f32 = 0.35;

type Rgb = [u8; 3];

fn rgb(img: &Rgba, x: u32, y: u32) -> Rgb {
    let i = ((y * img.w + x) * 4) as usize;
    [img.data[i], img.data[i + 1], img.data[i + 2]]
}

fn near(a: Rgb, b: Rgb, tol: u8) -> bool {
    pixel::near(&a, b, tol)
}

/// Whether `a` is the UI colour `b`, in 32-bit or 16-bit colour (see `pixel`).
fn same(a: Rgb, b: Rgb) -> bool {
    pixel::same(&a, b)
}

// ---------------------------------------------------------------------------------------
// Equipment window

/// Grey border around the character preview of the equipment window.
const PANEL_BORDER: Rgb = [0xc6; 3];
/// Allowed deviation of the border: softened edges mix in a little of the stripes beside it.
const PANEL_BORDER_TOL: u8 = 4;
/// Distance between the left and the right border column of the preview.
const PANEL_PITCH: u32 = 56;
/// Minimum visible border length (the full preview is 130 px high).
const PANEL_MIN_H: u32 = 100;
/// Preview background: horizontal stripes of these two greys, two rows each.
const STRIPES: [u8; 2] = [0xff, 0xf7];
/// Head-and-shoulders square inside the preview; the figure always stands at the same spot.
const EQUIP_BUST_TOP: i32 = 22;
const EQUIP_BUST_SIDE: u32 = 50;

/// Character preview area (inside the border) of an equipment window.
struct Preview {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    /// Row offset of the stripe pattern.
    phase: u32,
}

fn stripe(phase: u32, row: u32) -> Rgb {
    [STRIPES[((row + phase) / 2 % 2) as usize]; 3]
}

/// The title of the character's own equipment window, "Equipped Items", as the client draws it
/// (crisp 1 px letters, dark on the light title bar), and where it starts from the preview's left
/// border column and its top row: the window's left edge lies 113 px left of that column, its top
/// 37 rows above, the title 18 px and 2 rows in from there. Another player's equipment (opened
/// from the party list) comes in the same window with that player's name in the title: its
/// preview is not this character.
const OWN_TITLE: [&str; 12] = [
    ".................................................#.......................................",
    "######...............#...........................#.....###..#............................",
    "#................................................#......#...#............................",
    "#.......#####.#....#.#.#.###..#.###...####...#####......#..####..####..####.###...###....",
    "#......#....#.#....#.#.##...#.##...#.#....#.#....#......#...#...#....#.#...#...#.#.......",
    "######.#....#.#....#.#.#....#.#....#.#....#.#....#......#...#...#....#.#...#...#.#.......",
    "#......#....#.#....#.#.#....#.#....#.######.#....#......#...#...######.#...#...#..##.....",
    "#......#....#.#....#.#.#....#.#....#.#......#....#......#...#...#......#...#...#....#....",
    "#......#...##.#...##.#.#....#.#....#.#....#.#...##......#...#...#....#.#...#...#....#....",
    "######..###.#..###.#.#.#####..#####...####...###.#.....###...##..####..#...#...#.###.....",
    "............#..........#......#..........................................................",
    "............#..........#......#..........................................................",
];
const OWN_TITLE_AT: (i32, i32) = (-113 + 18, -37 + 2);
/// Pixels of the title that may differ (the cursor passing by).
const OWN_TITLE_MAX_MISS: usize = 6;

/// Whether the equipment window whose preview's left border column is `bx` and whose preview
/// starts at row `top` is the character's own: its title reads "Equipped Items". False as well
/// where the title bar is out of the picture.
fn own_window(frame: &Rgba, bx: u32, top: u32) -> bool {
    let (x0, y0) = (bx as i32 + OWN_TITLE_AT.0, top as i32 + OWN_TITLE_AT.1);
    let mut miss = 0;
    for (dy, row) in OWN_TITLE.iter().enumerate() {
        for (dx, c) in row.bytes().enumerate() {
            let (x, y) = (x0 + dx as i32, y0 + dy as i32);
            if x < 0 || y < 0 || x as u32 >= frame.w || y as u32 >= frame.h {
                return false;
            }
            let p = frame.px(x as u32, y as u32);
            let dark = p[0].max(p[1]).max(p[2]) < 120;
            if dark != (c == b'#') {
                miss += 1;
                if miss > OWN_TITLE_MAX_MISS {
                    return false;
                }
            }
        }
    }
    true
}

/// Front portrait from an open equipment window (Alt+Q) anywhere in `frame`, with the
/// background keyed out to transparency. Only the character's own window: another player's
/// equipment (opened from the party list) shows the same preview with that player in it, under
/// another title (`own_window`).
pub fn from_equip_window(frame: &Rgba) -> Option<Rgba> {
    let preview = find_preview(frame)?;
    if !own_window(frame, preview.x - 1, preview.y) {
        return None;
    }
    let figure = key_preview(frame, &preview);
    let opaque = Mask::from_fn(figure.w, figure.h, |x, y| figure.px(x, y)[3] > 0);
    let side = EQUIP_BUST_SIDE;
    let x0 = opaque.center_x(EQUIP_BUST_TOP, side)? - side as i32 / 2;
    let visible = opaque.count(x0, EQUIP_BUST_TOP, side, side) * 100 >= (side * side) as usize * 15;
    visible.then(|| fit(&figure.crop(x0, EQUIP_BUST_TOP, side, side)))
}

/// The preview is the striped area between two long grey border columns `PANEL_PITCH` apart.
fn find_preview(f: &Rgba) -> Option<Preview> {
    let runs = vertical_runs(f, |p| near(p, PANEL_BORDER, PANEL_BORDER_TOL), PANEL_MIN_H);
    runs.iter().find_map(|&(x, y, len)| {
        let &(_, y2, len2) = runs.iter().find(|r| r.0 == x + PANEL_PITCH && r.1.abs_diff(y) <= 2)?;
        let top = y.max(y2);
        // Both runs end on the bottom border row.
        let h = (y + len).min(y2 + len2).checked_sub(top + 1)?;
        let mut p = Preview { x: x + 1, y: top, w: PANEL_PITCH - 1, h, phase: 0 };
        p.phase = stripe_phase(f, &p)?;
        Some(p)
    })
}

/// Vertical runs `(x, y, len)` of pixels matching `color` that are at least `min_len` long.
fn vertical_runs(f: &Rgba, color: impl Fn(Rgb) -> bool, min_len: u32) -> Vec<(u32, u32, u32)> {
    let mut start: Vec<Option<u32>> = vec![None; f.w as usize];
    let mut runs = Vec::new();
    for y in 0..=f.h {
        for x in 0..f.w {
            let hit = y < f.h && color(rgb(f, x, y));
            let s = &mut start[x as usize];
            match (hit, *s) {
                (true, None) => *s = Some(y),
                (false, Some(y0)) => {
                    if y - y0 >= min_len {
                        runs.push((x, y0, y - y0));
                    }
                    *s = None;
                }
                _ => {}
            }
        }
    }
    runs
}

/// Stripe phase matching the preview's edge columns, if they are striped at all.
fn stripe_phase(f: &Rgba, p: &Preview) -> Option<u32> {
    let matches = |phase: u32| {
        (0..p.h)
            .flat_map(|r| [(p.x, r), (p.x + p.w - 1, r)])
            .filter(|&(x, r)| same(rgb(f, x, p.y + r), stripe(phase, r)))
            .count()
    };
    let best = (0..4).max_by_key(|&phase| matches(phase))?;
    (matches(best) * 10 >= p.h as usize * 2 * 8).then_some(best)
}

/// The preview with its background made transparent: every stripe-coloured region that
/// touches the border or spans both shades. Small enclosed specks of the same grey (eye
/// highlights) stay part of the sprite.
fn key_preview(f: &Rgba, p: &Preview) -> Rgba {
    let mut img = f.crop(p.x as i32, p.y as i32, p.w, p.h);
    let bg = Mask::from_fn(p.w, p.h, |x, y| same(rgb(&img, x, y), stripe(p.phase, y)));
    for comp in bg.components() {
        let shades = comp.iter().fold(0u8, |acc, &i| acc | 1 << ((i as u32 / p.w + p.phase) / 2 % 2));
        if shades == 0b11 || comp.iter().any(|&i| bg.on_border(i)) {
            for i in comp {
                img.data[i * 4 + 3] = 0;
            }
        }
    }
    img
}

// ---------------------------------------------------------------------------------------
// Game world

/// Border of the player's own HP/SP bar below its feet.
const BAR_BORDER: Rgb = [0x18, 0x29, 0x73];
const BAR_W: u32 = 60;
/// Rows of the HP/SP separator and of the bottom border, relative to the top border.
const BAR_ROWS: [u32; 2] = [9, 14];
/// Search area above the bar that holds the whole sprite at every camera zoom.
const PROBE_HALF_W: i32 = 110;
const PROBE_H: i32 = 360;
/// Floor samples: strips left and right of the probe, at the same height.
const FLOOR_GAP: i32 = 125;
const FLOOR_W: i32 = 80;
/// Plausible heights of the head top above the bar (camera zoom range).
const HEAD_RANGE: RangeInclusive<i32> = 120..=350;
/// Colours rarer than this on the floor are surely part of a sprite; the weaker bound
/// extends the silhouette into adjacent pixels.
const STRONG_SHARE: f32 = 0.0015;
const WEAK_SHARE: f32 = 0.02;
/// Clutter-coloured blobs smaller than this are highlights of the sprite (silver hair).
const CLUTTER_MIN_PX: usize = 60;

/// Position of the player's own HP/SP bar (centre x, top y); the character stands right
/// above it. The camera follows the player, so the bar closest to the screen centre wins.
pub fn locate_player(frame: &Rgba) -> Option<(i32, i32)> {
    let (cx, cy) = (frame.w as i32 / 2, frame.h as i32 / 2);
    bar_candidates(frame).into_iter().min_by_key(|&(x, y)| (x - cx).pow(2) + (y - cy).pow(2))
}

/// HP/SP bars: a border run of `BAR_W` px repeated at the separator and the bottom row.
fn bar_candidates(f: &Rgba) -> Vec<(i32, i32)> {
    let border = |x: u32, y: u32| near(rgb(f, x, y), BAR_BORDER, 6);
    let mut found = Vec::new();
    for y in 0..f.h.saturating_sub(BAR_ROWS[1]) {
        let mut x = 0;
        while x < f.w {
            let start = x;
            while x < f.w && border(x, y) {
                x += 1;
            }
            let len = x - start;
            if len == 0 {
                x += 1;
                continue;
            }
            let solid = |dy: u32| (start..x).filter(|&xx| border(xx, y + dy)).count() as u32 * 10 >= len * 9;
            if len.abs_diff(BAR_W) <= 2 && BAR_ROWS.iter().all(|&dy| solid(dy)) {
                found.push(((start + len / 2) as i32, y as i32));
            }
        }
    }
    found
}

/// Head-and-shoulders crop of the player's character in the game world, background made
/// transparent where it could be told apart, with a quality score in `0..=1`: how clean
/// the shot is times how clearly the face shows (back views score low).
pub fn world_portrait(frame: &Rgba) -> Option<(Rgba, f32)> {
    world_shot(frame, None).map(|s| {
        let score = s.score();
        (s.portrait, score)
    })
}

struct WorldShot {
    portrait: Rgba,
    /// Free of clutter, neighbours and segmentation trouble, `0..=1`.
    clean: f32,
    /// See [`face_score`].
    face: f32,
    /// Measured height of the head top above the bar.
    head: i32,
}

impl WorldShot {
    fn score(&self) -> f32 {
        self.clean * self.face
    }
}

/// `head_hint` is the usual head height for this client (it only changes with the camera
/// zoom); it fixes the framing when the segmentation of a single frame goes astray.
fn world_shot(frame: &Rgba, head_hint: Option<i32>) -> Option<WorldShot> {
    let (ax, ay) = locate_player(frame)?;
    let probe = frame.crop(ax - PROBE_HALF_W, ay - PROBE_H, 2 * PROBE_HALF_W as u32, PROBE_H as u32);
    let floor = Palette::sample(frame, ax, ay);
    let (w, h) = (probe.w, probe.h);
    let clutter = Mask::from_fn(w, h, |x, y| is_clutter(rgb(&probe, x, y))).without_specks(CLUTTER_MIN_PX).dilate(2);
    let unlike_floor = |max_share: f32| {
        Mask::from_fn(w, h, |x, y| {
            probe.px(x, y)[3] == 255 && floor.share(rgb(&probe, x, y)) < max_share && !clutter.get(x as i32, y as i32)
        })
    };
    let sil = silhouette(&unlike_floor(STRONG_SHARE).open(1), &unlike_floor(WEAK_SHARE))?;
    let head = PROBE_H - head_top(&sil)?;
    let framing = head_hint.unwrap_or(head);
    if !HEAD_RANGE.contains(&framing) {
        return None;
    }

    let side = ((framing as f32 * 0.48).round() as u32).clamp(56, 170);
    let top = PROBE_H - framing - (side as f32 * 0.06).round() as i32;
    let upper = side * 6 / 10;
    let cx = sil.center_x(top, upper).unwrap_or(PROBE_HALF_W);
    let x0 = cx - side as i32 / 2;
    let mut portrait = probe.crop(x0, top, side, side);
    for (i, px) in portrait.data.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i as i32 % side as i32, i as i32 / side as i32);
        px[3] = if sil.get(x0 + x, top + y) { 255 } else { 0 };
    }

    // A sprite fills a good part of the square; clutter covers it; a silhouette running
    // off the sides at head height has merged with neighbours or the scenery.
    let area = (side * side) as f32;
    let coverage = sil.count(x0, top, side, side) as f32 / area;
    let clutter = clutter.count(x0, top, side, side) as f32 / area;
    let at_rim = |y: i32| sil.get(x0, top + y) || sil.get(x0 + side as i32 - 1, top + y);
    let edge = (0..upper as i32).filter(|&y| at_rim(y)).count() as f32 / upper as f32;
    let mut clean = (coverage / 0.3).min(1.0) * (1.0 - 5.0 * clutter).max(0.0) * (1.0 - edge);
    if head_hint.is_some_and(|hint| (head - hint).abs() * 100 > hint * 15) {
        clean *= 0.5;
    }
    let face = face_score(&portrait);
    let portrait = fit(&portrait);
    // Only a front view counts: a back view can show skin-coloured clothes, never two eyes.
    let face = if eye_rows(&portrait) >= MIN_EYE_ROWS { face } else { 0.0 };
    Some(WorldShot { face, portrait, clean, head })
}

/// Rows with two eyes a front view shows at least (each eye covers several rows).
const MIN_EYE_ROWS: usize = 4;

/// Rows of a `SIZE` portrait that cross both eyes of a face seen from the front: two short
/// dark runs, each with skin right beside it, and mostly skin between them. Sprite eyes are
/// dark marks a few pixels wide set into the skin of the face; hair, a back view or clothes
/// don't make that pattern.
pub fn eye_rows(p: &Rgba) -> usize {
    let s = p.w.min(p.h);
    let class = |x: u32, y: u32| {
        let px = p.px(x, y);
        if px[3] == 0 {
            b'.'
        } else if is_skin([px[0], px[1], px[2]]) {
            b'S'
        } else if px[0].max(px[1]).max(px[2]) < 110 {
            b'D'
        } else {
            b'.'
        }
    };
    (s / 6..s * 5 / 6)
        .filter(|&y| {
            let row: Vec<u8> = (0..s).map(|x| class(x, y)).collect();
            let skin_near = |from: usize, to: usize| row[from..to.min(row.len())].contains(&b'S');
            let mut eyes: Vec<(usize, usize)> = Vec::new();
            let mut x = 0;
            while x < row.len() {
                if row[x] != b'D' {
                    x += 1;
                    continue;
                }
                let x0 = x;
                while x < row.len() && row[x] == b'D' {
                    x += 1;
                }
                if (2..=8).contains(&(x - x0)) && skin_near(x0.saturating_sub(3), x0) && skin_near(x, x + 3) {
                    eyes.push((x0, x));
                }
            }
            eyes.iter().any(|a| {
                eyes.iter().any(|b| {
                    let gap = b.0.saturating_sub(a.1);
                    b.0 > a.1 && (5..=34).contains(&gap) && row[a.1..b.0].iter().filter(|&&c| c == b'S').count() * 10 >= gap * 6
                })
            })
        })
        .count()
}

/// The sprite standing on the bar. Seeded by the blob of clearly non-floor pixels
/// (bridging small gaps) that covers most of the area right above the bar, then grown
/// into adjacent `weak` pixels that are merely uncommon on the floor; closed and with
/// holes filled.
fn silhouette(strong: &Mask, weak: &Mask) -> Option<Mask> {
    let (w, h) = (strong.w, strong.h);
    let seed = |i: usize| {
        let (x, y) = ((i as u32 % w) as i32, (i as u32 / w) as i32);
        (x - PROBE_HALF_W).abs() < 20 && (PROBE_H - 110..PROBE_H - 40).contains(&y)
    };
    let (hits, blob) = strong
        .dilate(2)
        .components()
        .into_iter()
        .map(|c| (c.iter().filter(|&&i| seed(i)).count(), c))
        .max_by_key(|(n, _)| *n)?;
    if hits == 0 {
        return None;
    }
    let blob = Mask::from_pixels(w, h, blob);
    let core = blob.zip(strong, |a, b| a && b);
    let grown = weak.zip(&core, |a, b| a || b).components().into_iter().filter(|c| c.iter().any(|&i| core.bits[i]));
    let grown = Mask::from_pixels(w, h, grown.flatten());
    Some(grown.zip(&blob.dilate(4), |a, b| a && b).close(2).fill_holes())
}

/// First row with a few silhouette pixels near the centre column.
fn head_top(sil: &Mask) -> Option<i32> {
    (0..sil.h as i32).find(|&y| sil.count(PROBE_HALF_W - 60, y, 120, 1) >= 3)
}

/// How clearly a face shows in a head-and-shoulders crop (alpha = silhouette): the
/// largest blob of skin tones in the face zone, normalised to `0..=1`. Low when the
/// character turns its back or the face is covered; scattered skin-coloured bits of
/// headgear don't add up.
fn face_score(bust: &Rgba) -> f32 {
    let s = bust.w;
    let (x0, y0) = (s / 4, s * 3 / 20);
    let skin = Mask::from_fn(s / 2, s * 3 / 5, |x, y| {
        let p = bust.px(x0 + x, y0 + y);
        p[3] > 0 && is_skin([p[0], p[1], p[2]])
    });
    let largest = skin.components().iter().map(Vec::len).max().unwrap_or(0);
    (largest as f32 / (s * s) as f32 / 0.03).min(1.0)
}

/// Typical sprite skin tones: warm and medium bright.
fn is_skin([r, g, b]: Rgb) -> bool {
    let (r, g, b) = (r as u32, g as u32, b as u32);
    r >= 150 && r > g && g > b && (45..=120).contains(&(r - b)) && g * 100 >= r * 55 && g * 100 <= r * 85
}

/// Damage numbers, skill shouts and UI windows (near white), critical hits (pure yellow)
/// and heals (pure green).
fn is_clutter([r, g, b]: Rgb) -> bool {
    r.min(g).min(b) >= 210 || (r >= 150 && r.abs_diff(g) <= 8 && b <= 30) || (g >= 140 && r <= 60 && b <= 60)
}

/// Colour histogram (11 levels per channel) of the floor beside the character.
struct Palette {
    bins: Vec<u32>,
    total: u32,
}

impl Palette {
    fn bin([r, g, b]: Rgb) -> usize {
        (r as usize / 24) * 121 + (g as usize / 24) * 11 + b as usize / 24
    }

    fn sample(frame: &Rgba, ax: i32, ay: i32) -> Self {
        let mut p = Palette { bins: vec![0; 11 * 11 * 11], total: 0 };
        let rows = (ay - PROBE_H).max(0)..ay.min(frame.h as i32);
        for x0 in [ax - FLOOR_GAP - FLOOR_W, ax + FLOOR_GAP] {
            for y in rows.clone() {
                for x in x0.max(0)..(x0 + FLOOR_W).min(frame.w as i32) {
                    p.bins[Self::bin(rgb(frame, x as u32, y as u32))] += 1;
                    p.total += 1;
                }
            }
        }
        p
    }

    /// Fraction of the floor with (roughly) this colour.
    fn share(&self, c: Rgb) -> f32 {
        self.bins[Self::bin(c)] as f32 / self.total.max(1) as f32
    }
}

// ---------------------------------------------------------------------------------------
// Picking over time

/// Where the current portrait comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Equipment,
    World,
}

const WORLD_HYSTERESIS: f32 = 0.05;
const HEAD_HISTORY: usize = 15;

/// Collects portraits from frames over time and keeps a stable best one. An equipment
/// window portrait always wins over world shots; it is replaced only by a different one
/// that shows the face as well and is seen twice in a row (new gear), so a cursor or
/// tooltip passing over the preview doesn't stick. World shots are replaced only by
/// clearly better ones.
#[derive(Default)]
pub struct PortraitPicker {
    equip: Option<Rgba>,
    equip_pending: Option<Rgba>,
    world: Option<(Rgba, f32)>,
    heads: Vec<i32>,
    revision: u64,
}

impl PortraitPicker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, frame: &Rgba) {
        if let Some(p) = from_equip_window(frame) {
            self.offer_equip(p);
        } else if self.equip.is_none() {
            self.offer_world(frame);
        }
    }

    fn offer_equip(&mut self, p: Rgba) {
        let same = |o: &Option<Rgba>| o.as_ref().is_some_and(|q| q.data == p.data);
        // A replacement must show the face about as clearly, so a covered preview can't win.
        let shows_face = self.equip.as_ref().is_none_or(|cur| face_score(&p) * 2.0 >= face_score(cur));
        if same(&self.equip) || !shows_face {
            self.equip_pending = None;
        } else if self.equip.is_none() || same(&self.equip_pending) {
            self.equip = Some(p);
            self.equip_pending = None;
            self.revision += 1;
        } else {
            self.equip_pending = Some(p);
        }
    }

    fn offer_world(&mut self, frame: &Rgba) {
        let Some(shot) = world_shot(frame, self.head_hint()) else { return };
        if shot.clean >= 0.5 {
            if self.heads.len() == HEAD_HISTORY {
                self.heads.remove(0);
            }
            self.heads.push(shot.head);
        }
        let score = shot.score();
        let better = self.world.as_ref().is_none_or(|(_, s)| score > s + WORLD_HYSTERESIS);
        if score >= MIN_WORLD_SCORE && better {
            self.world = Some((shot.portrait, score));
            self.revision += 1;
        }
    }

    /// Median head height of recent plausible shots.
    fn head_hint(&self) -> Option<i32> {
        let mut h = self.heads.clone();
        h.sort_unstable();
        (h.len() >= 3).then(|| h[h.len() / 2])
    }

    /// Current portrait (`SIZE`×`SIZE`, transparent background).
    pub fn best(&self) -> Option<&Rgba> {
        self.equip.as_ref().or(self.world.as_ref().map(|(p, _)| p))
    }

    pub fn source(&self) -> Option<Source> {
        match (&self.equip, &self.world) {
            (Some(_), _) => Some(Source::Equipment),
            (None, Some(_)) => Some(Source::World),
            _ => None,
        }
    }

    /// Increases whenever [`best`](Self::best) changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

// ---------------------------------------------------------------------------------------
// Image helpers

/// Area-averaging resample of a square image to `SIZE`×`SIZE`. Works on premultiplied
/// alpha so transparent pixels don't bleed into the edges; upscaled pixel art stays crisp.
fn fit(src: &Rgba) -> Rgba {
    let mut out = Rgba::new(SIZE, SIZE);
    let (sx, sy) = (src.w as f32 / SIZE as f32, src.h as f32 / SIZE as f32);
    for oy in 0..SIZE {
        let (y0, y1) = (oy as f32 * sy, (oy + 1) as f32 * sy);
        for ox in 0..SIZE {
            let (x0, x1) = (ox as f32 * sx, (ox + 1) as f32 * sx);
            let mut acc = [0f32; 4];
            for y in y0 as u32..(y1.ceil() as u32).min(src.h) {
                let wy = y1.min(y as f32 + 1.0) - y0.max(y as f32);
                for x in x0 as u32..(x1.ceil() as u32).min(src.w) {
                    let wt = wy * (x1.min(x as f32 + 1.0) - x0.max(x as f32));
                    let p = src.px(x, y);
                    let a = p[3] as f32 / 255.0 * wt;
                    for c in 0..3 {
                        acc[c] += p[c] as f32 * a;
                    }
                    acc[3] += a;
                }
            }
            if acc[3] > 0.0 {
                let i = ((oy * SIZE + ox) * 4) as usize;
                for c in 0..3 {
                    out.data[i + c] = (acc[c] / acc[3]).round() as u8;
                }
                out.data[i + 3] = (acc[3] / (sx * sy) * 255.0).round().min(255.0) as u8;
            }
        }
    }
    out
}

/// Binary image for keying and segmentation.
struct Mask {
    w: u32,
    h: u32,
    bits: Vec<bool>,
}

impl Mask {
    fn from_fn(w: u32, h: u32, f: impl Fn(u32, u32) -> bool) -> Self {
        let bits = (0..w * h).map(|i| f(i % w, i / w)).collect();
        Self { w, h, bits }
    }

    /// Mask with exactly the given pixel indices set.
    fn from_pixels(w: u32, h: u32, pixels: impl IntoIterator<Item = usize>) -> Self {
        let mut m = Self { w, h, bits: vec![false; (w * h) as usize] };
        for i in pixels {
            m.bits[i] = true;
        }
        m
    }

    /// Bounds-checked lookup; outside counts as unset.
    fn get(&self, x: i32, y: i32) -> bool {
        x >= 0
            && y >= 0
            && (x as u32) < self.w
            && (y as u32) < self.h
            && self.bits[(y as u32 * self.w + x as u32) as usize]
    }

    fn count(&self, x0: i32, y0: i32, w: u32, h: u32) -> usize {
        (y0..y0 + h as i32)
            .flat_map(|y| (x0..x0 + w as i32).map(move |x| (x, y)))
            .filter(|&(x, y)| self.get(x, y))
            .count()
    }

    fn on_border(&self, i: usize) -> bool {
        let (x, y) = (i as u32 % self.w, i as u32 / self.w);
        x == 0 || y == 0 || x + 1 == self.w || y + 1 == self.h
    }

    /// Mean x of the set pixels in `rows` rows starting at `top`.
    fn center_x(&self, top: i32, rows: u32) -> Option<i32> {
        let xs: Vec<i32> =
            (top..top + rows as i32).flat_map(|y| (0..self.w as i32).filter(move |&x| self.get(x, y))).collect();
        (!xs.is_empty()).then(|| xs.iter().sum::<i32>() / xs.len() as i32)
    }

    fn zip(&self, other: &Mask, f: impl Fn(bool, bool) -> bool) -> Mask {
        let bits = self.bits.iter().zip(&other.bits).map(|(&a, &b)| f(a, b)).collect();
        Mask { w: self.w, h: self.h, bits }
    }

    fn not(&self) -> Mask {
        Mask { w: self.w, h: self.h, bits: self.bits.iter().map(|b| !b).collect() }
    }

    /// Dilation with a `(2r+1)²` square.
    fn dilate(&self, r: u32) -> Mask {
        let (w, h, r) = (self.w as usize, self.h as usize, r as usize);
        let mut rows = vec![false; w * h];
        for y in 0..h {
            let line = dilate_line(|x| self.bits[y * w + x], w, r);
            rows[y * w..(y + 1) * w].copy_from_slice(&line);
        }
        let mut bits = vec![false; w * h];
        for x in 0..w {
            for (y, b) in dilate_line(|y| rows[y * w + x], h, r).into_iter().enumerate() {
                bits[y * w + x] = b;
            }
        }
        Mask { w: self.w, h: self.h, bits }
    }

    /// Erosion with a `(2r+1)²` square; pixels outside count as set.
    fn erode(&self, r: u32) -> Mask {
        self.not().dilate(r).not()
    }

    fn open(&self, r: u32) -> Mask {
        self.erode(r).dilate(r)
    }

    fn close(&self, r: u32) -> Mask {
        self.dilate(r).erode(r)
    }

    /// Drops connected regions smaller than `min` pixels.
    fn without_specks(&self, min: usize) -> Mask {
        let kept = self.components().into_iter().filter(|c| c.len() >= min);
        Mask::from_pixels(self.w, self.h, kept.flatten())
    }

    /// Sets the unset regions that don't reach the border.
    fn fill_holes(&self) -> Mask {
        let outside = self.not().components().into_iter().filter(|c| c.iter().any(|&i| self.on_border(i)));
        Mask::from_pixels(self.w, self.h, outside.flatten()).not()
    }

    /// 4-connected components of the set pixels, as pixel indices.
    fn components(&self) -> Vec<Vec<usize>> {
        let (w, h) = (self.w as usize, self.h as usize);
        let mut seen = vec![false; w * h];
        let mut comps = Vec::new();
        for start in 0..w * h {
            if !self.bits[start] || seen[start] {
                continue;
            }
            seen[start] = true;
            let mut comp = vec![start];
            let mut next = 0;
            while let Some(&i) = comp.get(next) {
                next += 1;
                let (x, y) = (i % w, i / w);
                let around = [
                    (x > 0).then(|| i - 1),
                    (x + 1 < w).then(|| i + 1),
                    (y > 0).then(|| i - w),
                    (y + 1 < h).then(|| i + w),
                ];
                for j in around.into_iter().flatten() {
                    if self.bits[j] && !seen[j] {
                        seen[j] = true;
                        comp.push(j);
                    }
                }
            }
            comps.push(comp);
        }
        comps
    }
}

/// 1-D dilation: set where a set pixel lies within `r`.
fn dilate_line(get: impl Fn(usize) -> bool, len: usize, r: usize) -> Vec<bool> {
    let mut out = vec![false; len];
    let mut last = None;
    for (i, o) in out.iter_mut().enumerate() {
        if get(i) {
            last = Some(i);
        }
        *o = last.is_some_and(|l| i - l <= r);
    }
    let mut next = None;
    for (i, o) in out.iter_mut().enumerate().rev() {
        if get(i) {
            next = Some(i);
        }
        *o |= next.is_some_and(|n| n - i <= r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    /// Crops of real 1920×1440 captures (equipment windows of two clients, one clean and
    /// one cluttered world scene).
    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    fn alpha(img: &Rgba, x: u32, y: u32) -> u8 {
        img.px(x, y)[3]
    }

    #[test]
    fn own_title_is_read_in_the_captures_only_where_it_stands() {
        assert!(OWN_TITLE.iter().all(|r| r.len() == OWN_TITLE[0].len()));
        crate::skip_without_fixtures!();
        for name in ["portrait_equip0.png", "portrait_equip3.png"] {
            let f = fixture(name);
            let p = find_preview(&f).unwrap();
            let (bx, top) = (p.x - 1, p.y);
            assert!(own_window(&f, bx, top), "{name}");
            // The title bar cut off, or another title (the letters wiped): not the own window.
            assert!(!own_window(&f, bx, top + 40), "{name}: shifted");
            let mut wiped = f.clone();
            let (x0, y0) = (bx as i32 + OWN_TITLE_AT.0, top as i32 + OWN_TITLE_AT.1);
            for y in y0..y0 + OWN_TITLE.len() as i32 {
                for x in x0..x0 + OWN_TITLE[0].len() as i32 {
                    let i = ((y as u32 * wiped.w + x as u32) * 4) as usize;
                    wiped.data[i..i + 3].copy_from_slice(&[0xf4, 0xf4, 0xf4]);
                }
            }
            assert!(!own_window(&wiped, bx, top), "{name}: wiped");
            assert!(from_equip_window(&wiped).is_none(), "{name}: portrait from another player's window");
        }
    }

    /// The clean world scene with its character (seen from behind) replaced by the front
    /// view from the equipment preview at the world's 2× sprite scale.
    fn front_facing_world() -> Rgba {
        let equip = fixture("portrait_equip0.png");
        let figure = key_preview(&equip, &find_preview(&equip).unwrap());
        let scene = fixture("portrait_world8.png");
        let (ax, ay) = locate_player(&scene).unwrap();
        let mut world = scene.clone();
        let mut put = |x: i32, y: i32, p: [u8; 4]| {
            let i = ((y as u32 * world.w + x as u32) * 4) as usize;
            world.data[i..i + 4].copy_from_slice(&p);
        };
        // Cover the original sprite with floor tiled from the left edge of the scene.
        for y in ay - 330..ay - 2 {
            for x in ax - 100..ax + 100 {
                put(x, y, scene.px((5 + (x - ax + 100) % 80) as u32, y as u32));
            }
        }
        for y in 0..figure.h as i32 * 2 {
            for x in 0..figure.w as i32 * 2 {
                let p = figure.px(x as u32 / 2, y as u32 / 2);
                if p[3] > 0 {
                    put(ax - figure.w as i32 + x, ay - 20 - 2 * figure.h as i32 + y, p);
                }
            }
        }
        world
    }

    #[test]
    fn equipment_window_gives_keyed_front_portrait() {
        crate::skip_without_fixtures!();
        for name in ["portrait_equip0.png", "portrait_equip3.png"] {
            let p = from_equip_window(&fixture(name)).unwrap_or_else(|| panic!("{name}: no equipment window"));
            assert_eq!((p.w, p.h), (SIZE, SIZE));
            for (x, y) in [(0, 0), (SIZE - 1, 0), (0, SIZE / 2)] {
                assert_eq!(alpha(&p, x, y), 0, "{name}: background at {x},{y} not keyed out");
            }
            assert_eq!(alpha(&p, SIZE / 2, SIZE * 3 / 5), 255, "{name}: face not opaque");
            assert!(face_score(&p) > 0.6, "{name}: face score {}", face_score(&p));
        }
    }

    #[test]
    fn world_frame_has_no_equipment_window() {
        crate::skip_without_fixtures!();
        assert!(from_equip_window(&fixture("portrait_world8.png")).is_none());
    }

    #[test]
    fn locates_own_hp_sp_bar() {
        crate::skip_without_fixtures!();
        // The bar spans x 993..1053 at y 715 of the capture; the fixture starts at (813, 350).
        assert_eq!(locate_player(&fixture("portrait_world8.png")), Some((210, 365)));
        assert_eq!(locate_player(&fixture("portrait_equip0.png")), None);
    }

    /// First row of `p` with an opaque pixel.
    fn top_row(p: &Rgba) -> u32 {
        (0..SIZE).find(|&y| (0..SIZE).any(|x| alpha(p, x, y) == 255)).unwrap()
    }

    #[test]
    fn world_portrait_frames_the_head() {
        crate::skip_without_fixtures!();
        let (p, score) = world_portrait(&front_facing_world()).expect("no world portrait");
        assert!(score >= MIN_WORLD_SCORE, "score {score}");
        assert!(top_row(&p) < SIZE / 8, "head top at row {}", top_row(&p));
        assert_eq!(alpha(&p, 0, SIZE - 1), 0, "floor not keyed out");
        assert!(face_score(&p) > 0.5, "face score {}", face_score(&p));
    }

    #[test]
    fn back_view_is_framed_but_not_accepted() {
        crate::skip_without_fixtures!();
        let (p, score) = world_portrait(&fixture("portrait_world8.png")).expect("no world portrait");
        assert!(top_row(&p) < SIZE / 8, "head top at row {}", top_row(&p));
        assert_eq!(alpha(&p, 0, 0), 0, "floor not keyed out");
        assert!(score < MIN_WORLD_SCORE, "back view scored {score}");
    }

    #[test]
    fn front_views_show_eyes_back_views_dont() {
        crate::skip_without_fixtures!();
        for name in ["portrait_equip0.png", "portrait_equip3.png"] {
            let p = from_equip_window(&fixture(name)).unwrap();
            assert!(eye_rows(&p) >= MIN_EYE_ROWS, "{name}: {} eye rows", eye_rows(&p));
        }
        // Real clients: a sage from behind (skin-coloured collar) and a front view.
        let (back, back_score) = world_portrait(&fixture("portrait_world_back_sage.png")).expect("sage framed");
        assert_eq!(eye_rows(&back), 0);
        assert!(back_score < MIN_WORLD_SCORE, "back view scored {back_score}");
        let (front, front_score) = world_portrait(&fixture("portrait_world_front_holy.png")).expect("front framed");
        assert!(eye_rows(&front) >= MIN_EYE_ROWS, "{} eye rows", eye_rows(&front));
        assert!(front_score >= 0.6, "front view scored {front_score}");
        assert_eq!(eye_rows(&world_portrait(&fixture("portrait_world8.png")).unwrap().0), 0);
    }

    #[test]
    fn cluttered_world_frame_is_rejected() {
        crate::skip_without_fixtures!();
        let shot = world_portrait(&fixture("portrait_world9.png"));
        assert!(shot.is_none_or(|(_, s)| s < MIN_WORLD_SCORE));
    }

    #[test]
    fn picker_prefers_equipment_and_stays_stable() {
        crate::skip_without_fixtures!();
        let (back, front, cluttered) =
            (fixture("portrait_world8.png"), front_facing_world(), fixture("portrait_world9.png"));
        let (equip0, equip3) = (fixture("portrait_equip0.png"), fixture("portrait_equip3.png"));
        let mut picker = PortraitPicker::new();
        picker.feed(&back);
        assert_eq!((picker.source(), picker.revision()), (None, 0), "no face, no portrait");
        picker.feed(&front);
        assert_eq!((picker.source(), picker.revision()), (Some(Source::World), 1));
        for frame in [&cluttered, &back, &front] {
            picker.feed(frame);
        }
        assert_eq!(picker.revision(), 1, "equal or worse shots keep the portrait");
        picker.feed(&equip0);
        assert_eq!((picker.source(), picker.revision()), (Some(Source::Equipment), 2));
        picker.feed(&front);
        picker.feed(&equip0);
        assert_eq!(picker.revision(), 2, "world shots never replace the equipment portrait");
        picker.feed(&equip3);
        assert_eq!(picker.revision(), 2, "a new look must be seen twice");
        picker.feed(&equip3);
        assert_eq!(picker.revision(), 3);
        assert_eq!(picker.best().map(|p| &p.data), from_equip_window(&equip3).as_ref().map(|p| &p.data));
    }

    #[test]
    fn resampling_keeps_transparent_pixels_out_of_colours() {
        let mut src = Rgba::new(3, 3);
        src.data[16..20].copy_from_slice(&[200, 0, 0, 255]);
        let out = fit(&src);
        let visible: Vec<[u8; 4]> =
            out.data.chunks_exact(4).filter(|p| p[3] > 0).map(|p| [p[0], p[1], p[2], p[3]]).collect();
        assert!(visible.iter().all(|p| p[..3] == [200, 0, 0]));
        assert!(visible.iter().any(|p| p[3] < 255), "no anti-aliased seam");
        assert_eq!(out.px(SIZE / 2, SIZE / 2), [200, 0, 0, 255]);
        assert_eq!(alpha(&out, 0, 0), 0);
    }

    #[test]
    fn mask_morphology() {
        let ring = Mask::from_fn(9, 9, |x, y| (2..7).contains(&x) && (2..7).contains(&y) && (x, y) != (4, 4));
        let filled = ring.fill_holes();
        assert!(filled.get(4, 4) && !filled.get(0, 0));
        assert_eq!(filled.components().len(), 1);
        assert_eq!(ring.close(1).count(0, 0, 9, 9), 25);
        let speck = Mask::from_fn(9, 9, |x, y| (x, y) == (4, 4));
        assert_eq!(speck.dilate(1).count(0, 0, 9, 9), 9);
        assert_eq!(speck.open(1).count(0, 0, 9, 9), 0);
    }
}
