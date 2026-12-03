//! Monster HP bars and the kills they mark.
//!
//! The client draws a 60x5 bar (blue frame, grey background, pink fill) below every monster whose
//! HP the server sends, and the server sends it only to the characters in the monster's damage
//! log ("Must show hp bar to all char who already hit the mob", rAthena `mob.cpp`, matching the
//! official servers). A bar in a client's view therefore marks a monster this character hit
//! itself. Every bar is counted once, from the moment it appears: one kill per monster the
//! character damaged, never the monsters its party members fight alone.

use std::collections::VecDeque;

pub const BAR_W: u32 = 60;
pub const BAR_H: u32 = 5;
const FRAME: [u8; 3] = [16, 24, 156];
const BG: [u8; 3] = [66, 66, 66];
const FILL: [u8; 3] = [255, 0, 231];
/// Rows scanned for bar colours; every bar has at least one of its five rows on this grid.
const ROW_STEP: u32 = 4;
/// Shortest run of bar colours that is looked at more closely.
const MIN_RUN: u32 = 12;
/// Share of the 300 bar pixels that must match (damage numbers are drawn over bars).
const MIN_SCORE: f32 = 0.6;
/// Frame pixels that must match, so a covered bar still shows its outline.
const MIN_FRAME_PX: u32 = 40;
/// Of the 12 pixels at the bar's left end (where the fill starts), how many must be pink or
/// grey. Players' bars share frame and background but fill green or blue from the left.
const MIN_LEFT_PX: u32 = 8;
/// Frame pixels each of the top and bottom rows must show. Together with the check of the
/// pixels just outside, this tells monster bars (60x5) from the cast bars under skill names,
/// which use the same colours but are taller and wider.
const MIN_ROW_FRAME: u32 = 40;

/// Raw pixels of a captured frame, RGBA or BGRA, `stride` bytes per row (read in place from the
/// capture's mapped memory, no copy).
#[derive(Clone, Copy)]
pub struct Pixels<'a> {
    pub data: &'a [u8],
    pub w: u32,
    pub h: u32,
    pub stride: usize,
    pub bgra: bool,
    /// Undone from the game's UI scaling (`uiscale`): the bar colours may miss their buckets by
    /// `SLACK` steps.
    pub tolerant: bool,
}

impl<'a> Pixels<'a> {
    pub fn packed(data: &'a [u8], w: u32, h: u32, bgra: bool) -> Self {
        Self { data, w, h, stride: w as usize * 4, bgra, tolerant: false }
    }

    /// The same pixels, undone from a stretched picture (`tolerant`).
    pub fn tolerant(self) -> Self {
        Self { tolerant: true, ..self }
    }

    /// A part of the picture, `w` × `h` from (`x`, `y`), in place (no copy).
    pub fn sub(self, x: u32, y: u32, w: u32, h: u32) -> Self {
        let (x, y) = (x.min(self.w), y.min(self.h));
        let (w, h) = (w.min(self.w - x), h.min(self.h - y));
        let start = (y as usize * self.stride + x as usize * 4).min(self.data.len());
        Self { data: &self.data[start..], w, h, ..self }
    }
}

/// Steps of colour a pixel of a picture undone from the game's UI scaling may lie outside its
/// bar colour's 16-bit bucket. The undoing leaves a step or a few on many pixels, and the frame's
/// colour sits at the lower edge of its buckets (16, 24): Helly's real captures at 130 %
/// (18.10.2026) showed seven monster bars once undone, their frames at red 13 to 15 for 16, and
/// the exact buckets found one of them; stretched installations counted 3 to 25 times fewer kills
/// than others on the same map (Thargod, Knight 70 at 145 %, 3 kills a quarter hour).
const SLACK: i16 = 5;

/// The bar colour (1 frame, 2 background, 3 fill) within `SLACK` of its bucket, else 0.
fn near_kind(c: [u8; 3]) -> u8 {
    let near = |want: [u8; 3]| {
        (0..3).all(|i| {
            let lo = ((want[i] >> 3) << 3) as i16;
            (lo - SLACK..=lo + 7 + SLACK).contains(&(c[i] as i16))
        })
    };
    if near(FRAME) {
        1
    } else if near(BG) {
        2
    } else if near(FILL) {
        3
    } else {
        0
    }
}

/// Top five bits of each channel: all a colour keeps in the client's 16-bit mode, whether the
/// capture zero-fills or replicates the dropped bits (see `pixel`).
const fn bucket(c: [u8; 3]) -> [u8; 3] {
    [c[0] >> 3, c[1] >> 3, c[2] >> 3]
}
const FRAME_16: [u8; 3] = bucket(FRAME);
const BG_16: [u8; 3] = bucket(BG);
const FILL_16: [u8; 3] = bucket(FILL);

impl Pixels<'_> {
    #[inline]
    fn kind(&self, x: u32, y: u32) -> u8 {
        let i = y as usize * self.stride + x as usize * 4;
        let d = &self.data[i..i + 3];
        let (r, g, b) = if self.bgra { (d[2], d[1], d[0]) } else { (d[0], d[1], d[2]) };
        match [r >> 3, g >> 3, b >> 3] {
            FRAME_16 => 1,
            BG_16 => 2,
            FILL_16 => 3,
            _ if self.tolerant => near_kind([r, g, b]),
            _ => 0,
        }
    }
}

/// Body colours of the game's windows (inventory, equipment, party, ...), as 16-bit buckets.
const UI_16: [[u8; 3]; 3] = [bucket([255, 255, 255]), bucket([247, 247, 247]), bucket([231, 231, 239])];
/// Where the bars of the monsters a character fights show, relative to the centre of its game
/// window (left, top, right, bottom): the camera keeps the character in the middle, its feet a
/// little below the centre. Measured at 1920x1440 on 1,100 filled bars: corners from -122 to
/// +146 px across and -72 to +125 px down.
pub const FIGHT_ZONE: (i32, i32, i32, i32) = (-130, -80, 150, 130);
/// Share of the fight zone under game windows from which on the bars there can hardly be seen.
pub const COVERED: f32 = 0.35;

impl Pixels<'_> {
    /// Whether the pixel has the body colour of the game's windows.
    #[inline]
    pub fn is_ui(&self, x: u32, y: u32) -> bool {
        let i = y as usize * self.stride + x as usize * 4;
        let d = &self.data[i..i + 3];
        let (r, g, b) = if self.bgra { (d[2], d[1], d[0]) } else { (d[0], d[1], d[2]) };
        UI_16.contains(&[r >> 3, g >> 3, b >> 3])
    }
}

/// Share of the fight zone around (cx, cy) that game windows cover (an inventory left open
/// under the character hides the monster bars there). Sampled every 4 px; a sample counts when
/// it starts 8 px of window colour, which a few white damage digits rarely do.
pub fn ui_cover(p: &Pixels, cx: i32, cy: i32) -> f32 {
    let (l, t, r, b) = FIGHT_ZONE;
    let (x0, x1) = ((cx + l).max(0), (cx + r).min(p.w as i32 - 9));
    let (y0, y1) = ((cy + t).max(0), (cy + b).min(p.h as i32));
    let total = ((r - l) / 4 * ((b - t) / 4)) as f32;
    let mut hit = 0u32;
    for y in (y0..y1).step_by(4) {
        for x in (x0..x1).step_by(4) {
            let (x, y) = (x as u32, y as u32);
            if p.is_ui(x, y) && p.is_ui(x + 4, y) && p.is_ui(x + 8, y) {
                hit += 1;
            }
        }
    }
    hit as f32 / total
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    /// Top-left corner of the frame.
    pub x: u32,
    pub y: u32,
    /// HP share shown, 0..1: what is visibly filled, and the most it can be when part of the
    /// bar is covered (equal when the bar is fully visible).
    pub fill: f32,
    pub fill_max: f32,
    /// Share of the bar's pixels that matched (1.0: nothing drawn over it).
    pub score: f32,
}

impl Bar {
    pub fn centre(&self) -> (f32, f32) {
        (self.x as f32 + BAR_W as f32 / 2.0, self.y as f32 + BAR_H as f32 / 2.0)
    }
}

/// Matches the bar template at (x0, y0): (score, frame pixels matched, filled pixels, first
/// visibly empty pixel).
fn score_at(p: &Pixels, x0: u32, y0: u32) -> Option<(f32, u32, u32, u32)> {
    if x0 + BAR_W > p.w || y0 + BAR_H > p.h {
        return None;
    }
    let (mut ok, mut frame_ok, mut left_ok) = (0u32, 0u32, 0u32);
    let (mut top, mut bottom) = (0u32, 0u32);
    // The side edges (3 inner pixels each): at least one fully visible, which pins the position.
    let (mut edge_l, mut edge_r) = (0u32, 0u32);
    let mut col_fill = [false; (BAR_W - 2) as usize];
    let mut col_bg = [false; (BAR_W - 2) as usize];
    for dy in 0..BAR_H {
        for dx in 0..BAR_W {
            let k = p.kind(x0 + dx, y0 + dy);
            let border = dy == 0 || dy == BAR_H - 1 || dx == 0 || dx == BAR_W - 1;
            if border {
                if k == 1 {
                    ok += 1;
                    frame_ok += 1;
                    if dy == 0 {
                        top += 1;
                    } else if dy == BAR_H - 1 {
                        bottom += 1;
                    }
                    if dy > 0 && dy < BAR_H - 1 {
                        if dx == 0 {
                            edge_l += 1;
                        } else {
                            edge_r += 1;
                        }
                    }
                }
            } else if k == 2 || k == 3 {
                ok += 1;
                if dx <= 4 {
                    left_ok += 1;
                }
                let c = (dx - 1) as usize;
                if k == 3 {
                    col_fill[c] = true;
                } else {
                    col_bg[c] = true;
                }
            }
        }
    }
    // The fill runs from the left: pink right of grey is not a bar.
    let fill_px = col_fill.iter().rposition(|f| *f).map_or(0, |i| i as u32 + 1);
    let first_bg = col_bg.iter().position(|b| *b).map_or(BAR_W - 2, |i| i as u32);
    if first_bg < fill_px || left_ok < MIN_LEFT_PX || edge_l.max(edge_r) < BAR_H - 2 || top.min(bottom) < MIN_ROW_FRAME {
        return None;
    }
    // Exactly 60x5: no frame colour continuing just outside (cast bars are larger).
    let frame_at = |x: i64, y: i64| x >= 0 && y >= 0 && (x as u32) < p.w && (y as u32) < p.h && p.kind(x as u32, y as u32) == 1;
    let (x0i, y0i) = (x0 as i64, y0 as i64);
    let below = (4..BAR_W as i64 - 4).filter(|dx| frame_at(x0i + dx, y0i + BAR_H as i64)).count();
    let above = (4..BAR_W as i64 - 4).filter(|dx| frame_at(x0i + dx, y0i - 1)).count();
    let right = (1..BAR_H as i64 - 1).filter(|dy| frame_at(x0i + BAR_W as i64, y0i + dy)).count();
    let left = (1..BAR_H as i64 - 1).filter(|dy| frame_at(x0i - 1, y0i + dy)).count();
    if below > 8 || above > 8 || right >= 2 || left >= 2 {
        return None;
    }
    // A player's bar: HP over SP sharing a border row (party members, the party window). Its HP
    // part looks like an empty monster bar once the player is dead, its SP part once the SP is
    // gone; the other part's far border gives it away.
    let row = |y: i64| (0..BAR_W as i64).filter(|dx| frame_at(x0i + dx, y)).count();
    let span = BAR_H as i64 - 1;
    if row(y0i + 2 * span) >= 40 || row(y0i - span) >= 40 {
        return None;
    }
    Some((ok as f32 / (BAR_W * BAR_H) as f32, frame_ok, fill_px, first_bg))
}

/// All monster HP bars in a frame.
pub fn find_bars(p: &Pixels) -> Vec<Bar> {
    let mut hits: Vec<Bar> = Vec::new();
    if p.w < BAR_W || p.h < BAR_H {
        return hits;
    }
    let inner = (BAR_W - 2) as f32;
    let mut y = 0;
    while y < p.h {
        let mut x = 0;
        while x < p.w {
            if p.kind(x, y) == 0 {
                x += 1;
                continue;
            }
            let start = x;
            while x < p.w && p.kind(x, y) != 0 {
                x += 1;
            }
            if x - start < MIN_RUN {
                continue;
            }
            // The run starts at the bar's left edge or ends at its right edge (or both).
            let mut xs = vec![start];
            if x >= BAR_W {
                xs.push(x - BAR_W);
            }
            for x0 in xs {
                for y0 in y.saturating_sub(BAR_H - 1)..=y {
                    if let Some((score, frame_px, fill_px, first_bg)) = score_at(p, x0, y0) {
                        if score >= MIN_SCORE && frame_px >= MIN_FRAME_PX {
                            hits.push(Bar { x: x0, y: y0, fill: fill_px as f32 / inner, fill_max: first_bg as f32 / inner, score });
                        }
                    }
                }
            }
        }
        y += ROW_STEP;
    }
    // Each bar is found from several rows and both ends; keep its best match.
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut out: Vec<Bar> = Vec::new();
    for h in hits {
        if !out.iter().any(|b| b.x.abs_diff(h.x) <= 3 && b.y.abs_diff(h.y) <= 3) {
            out.push(h);
        }
    }
    out.sort_by_key(|b| (b.y, b.x));
    out
}

/// One monster bar followed over time.
#[derive(Clone, Debug)]
pub struct Track {
    pub id: u64,
    pub x: f32,
    pub y: f32,
    /// The most HP the monster can have left (HP only goes down in a fight).
    pub fill: f32,
    pub first: f64,
    pub last: f64,
}

/// A bar at or below this share is empty: the monster is dead (or as good as).
const EMPTY: f32 = 0.02;
/// Seconds a bar may be missing (covered by a damage number, a sprite) and still continue its
/// track where it was.
const KEEP: f64 = 0.6;
/// Seconds a filled bar that vanished is remembered: when a bar with no more HP turns up near it,
/// it is the same monster again (it was covered for a while, or the camera moved).
const PENDING: f64 = 8.0;
const PENDING_RADIUS: f32 = 250.0;
/// Seconds a dying monster's empty bar is remembered after it vanished.
const DEAD_MEMORY: f64 = 4.0;
/// How far an empty bar may be from a monster lost a moment ago and still be that monster: the
/// camera pans while the character walks to its next target (measured: 270 px within 1 s, one
/// jump of 306 px between two samples).
const SEEN_AGAIN_BASE: f32 = 320.0;
const SEEN_AGAIN_SPEED: f32 = 700.0;
const SEEN_AGAIN_MAX: f32 = 1000.0;
/// Movement between two samples: monsters walk and the camera follows the character.
const MOVE_BASE: f32 = 40.0;
const MOVE_SPEED: f32 = 900.0;
/// A bar may show this much more HP than its track and still be the same monster (reading
/// tolerance; HP never rises in a fight).
const FILL_SLACK: f32 = 0.08;

/// Counts the monsters a character hit, one per monster.
///
/// Measured on the clients (bars sampled every 5 ms): every monster that survives a hit shows its
/// bar filled for at least 0.3 s, then often nothing for about a second, then the empty bar for
/// 1 to 3 s while it dies. A monster is counted when its filled bar first shows, or when its empty
/// bar shows without the monster having been seen shortly before nearby: the filled part was
/// missed (covered by a window or damage numbers), but only a character that hit the monster
/// gets its bar at all. An empty bar close to a monster lost a moment ago is that monster again
/// (the camera moved). A monster that dies from its first hit never gets a bar.
#[derive(Clone, Debug, Default)]
pub struct KillTracker {
    pub tracks: Vec<Track>,
    pending: Vec<Track>,
    /// Dying monsters that vanished in the last `DEAD_MEMORY` seconds.
    dead: Vec<Track>,
    next_id: u64,
    pub kills: u64,
    /// Of `kills`, the monsters first seen dying (their filled bar was never seen).
    pub seen_dying: u64,
}

impl KillTracker {
    /// Feeds the bars of one frame; returns the ids of the monsters seen for the first time.
    pub fn update(&mut self, now: f64, bars: &[Bar]) -> Vec<u64> {
        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for (ti, t) in self.tracks.iter().enumerate() {
            let reach = MOVE_BASE + MOVE_SPEED * (now - t.last) as f32;
            for (bi, b) in bars.iter().enumerate() {
                let (bx, by) = b.centre();
                let d = (bx - t.x).hypot(by - t.y);
                if d <= reach && b.fill <= t.fill + FILL_SLACK {
                    pairs.push((d, ti, bi));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut t_used, mut b_used) = (vec![false; self.tracks.len()], vec![false; bars.len()]);
        for (_, ti, bi) in pairs {
            if t_used[ti] || b_used[bi] {
                continue;
            }
            t_used[ti] = true;
            b_used[bi] = true;
            let (b, t) = (&bars[bi], &mut self.tracks[ti]);
            (t.x, t.y) = b.centre();
            t.fill = t.fill.min(b.fill_max);
            t.last = now;
        }
        self.pending.retain(|p| now - p.last <= PENDING);
        self.dead.retain(|p| now - p.last <= DEAD_MEMORY);
        let mut born = Vec::new();
        for (_, b) in bars.iter().enumerate().filter(|(i, _)| !b_used[*i]) {
            let (x, y) = b.centre();
            let dist = |t: &Track| (x - t.x).hypot(y - t.y);
            // A monster that vanished a moment ago and shows up again (no more HP than it had).
            let back = self
                .pending
                .iter()
                .enumerate()
                .filter(|(_, p)| dist(p) <= PENDING_RADIUS && b.fill <= p.fill + FILL_SLACK)
                .min_by(|a, c| dist(a.1).total_cmp(&dist(c.1)))
                .map(|(i, _)| i);
            if let Some(i) = back {
                let mut t = self.pending.swap_remove(i);
                (t.x, t.y, t.last) = (x, y, now);
                t.fill = t.fill.min(b.fill_max);
                self.tracks.push(t);
                continue;
            }
            if b.fill_max <= EMPTY {
                // A dying monster: the one lost a moment ago nearby (not seen in this frame, or
                // vanished alive or dying), wherever the camera moved it.
                let near = |t: &Track| now > t.last && dist(t) <= (SEEN_AGAIN_BASE + SEEN_AGAIN_SPEED * (now - t.last) as f32).min(SEEN_AGAIN_MAX);
                let pick = |list: &[Track]| list.iter().enumerate().filter(|(_, t)| near(t)).min_by(|a, c| dist(a.1).total_cmp(&dist(c.1))).map(|(i, t)| (i, dist(t)));
                let found = [pick(&self.tracks), pick(&self.pending), pick(&self.dead)]
                    .into_iter()
                    .enumerate()
                    .filter_map(|(k, f)| f.map(|(i, d)| (k, i, d)))
                    .min_by(|a, c| a.2.total_cmp(&c.2));
                if let Some((k, i, _)) = found {
                    let mut t = match k {
                        0 => self.tracks.swap_remove(i),
                        1 => self.pending.swap_remove(i),
                        _ => self.dead.swap_remove(i),
                    };
                    (t.x, t.y, t.last, t.fill) = (x, y, now, 0.0);
                    self.tracks.push(t);
                    continue;
                }
            }
            self.next_id += 1;
            self.tracks.push(Track { id: self.next_id, x, y, fill: b.fill_max, first: now, last: now });
            self.kills += 1;
            if b.fill_max <= EMPTY {
                self.seen_dying += 1;
            }
            born.push(self.next_id);
        }
        let (keep, gone): (Vec<Track>, Vec<Track>) = std::mem::take(&mut self.tracks).into_iter().partition(|t| now - t.last <= KEEP);
        self.tracks = keep;
        // Monsters last seen alive can come back with their HP; dying ones only empty.
        let (alive, dying): (Vec<Track>, Vec<Track>) = gone.into_iter().partition(|t| t.fill > EMPTY);
        self.pending.extend(alive);
        self.dead.extend(dying);
        born
    }

    /// Whether a bar was seen in the last `secs` seconds (the window is sampled faster then).
    pub fn busy(&self, now: f64, secs: f64) -> bool {
        self.tracks.iter().chain(&self.pending).any(|t| now - t.last <= secs)
    }
}

/// Kills per hour over a sliding window, the same window as the EXP rate.
pub fn per_hour(times: &VecDeque<f64>, since: f64, now: f64, window: f64) -> Option<f64> {
    let span = (now - since).min(window);
    (span >= 90.0).then(|| times.iter().filter(|t| **t >= now - span).count() as f64 / span * 3600.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::{load_png_rgba, Rgba};

    fn px(img: &Rgba) -> Pixels<'_> {
        Pixels::packed(&img.data, img.w, img.h, false)
    }

    fn draw(img: &mut Rgba, x0: u32, y0: u32, fill_px: u32) {
        for dy in 0..BAR_H {
            for dx in 0..BAR_W {
                let border = dy == 0 || dy == BAR_H - 1 || dx == 0 || dx == BAR_W - 1;
                let c = if border { FRAME } else if dx - 1 < fill_px { FILL } else { BG };
                let i = (((y0 + dy) * img.w + x0 + dx) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&c);
                img.data[i + 3] = 255;
            }
        }
    }

    /// A bar as it comes out of the undoing of a stretched picture: every colour a few steps off
    /// (the frame's red 13 for 16). Its exact buckets miss it; with the slack of `tolerant` it is
    /// found where and as full as drawn, and colours further off stay no bar.
    #[test]
    fn a_bar_undone_from_a_stretched_picture_is_found_with_slack() {
        let off = |d: i16| {
            let mut img = Rgba::new(160, 40);
            draw(&mut img, 50, 17, 30);
            for p in img.data.chunks_exact_mut(4) {
                for c in &mut p[..3] {
                    *c = (*c as i16 + if *c > 128 { -d } else { d }).clamp(0, 255) as u8;
                }
            }
            img
        };
        let img = off(-3);
        assert_eq!(find_bars(&px(&img)), vec![], "the exact buckets");
        let bars = find_bars(&px(&img).tolerant());
        assert_eq!(bars.len(), 1, "{bars:?}");
        assert_eq!((bars[0].x, bars[0].y), (50, 17));
        assert!((bars[0].fill - 30.0 / 58.0).abs() < 0.02, "{}", bars[0].fill);
        assert_eq!(find_bars(&px(&off(-8)).tolerant()), vec![], "too far off");
    }

    #[test]
    fn finds_bars_in_real_frames() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path();
        let f = load_png_rgba(&dir.join("mobbars_brutalus.png")).unwrap();
        let bars = find_bars(&px(&f));
        assert_eq!(bars.len(), 2, "{:?}", bars);
        assert_eq!((bars[0].x, bars[0].y), (358, 346));
        assert!(bars[0].fill < 0.02);
        assert_eq!((bars[1].x, bars[1].y), (449, 346));
        assert!((bars[1].fill - 40.0 / 58.0).abs() < 0.02, "{}", bars[1].fill);
        let none = load_png_rgba(&dir.join("mobbars_none.png")).unwrap();
        assert_eq!(find_bars(&px(&none)), vec![]);
    }

    #[test]
    fn covered_bars_and_bgra() {
        let mut img = Rgba::new(300, 120);
        draw(&mut img, 10, 11, 58);
        draw(&mut img, 120, 40, 20);
        draw(&mut img, 200, 90, 0);
        // A damage number over the empty part of the second bar.
        for y in 38..47 {
            for x in 150..170 {
                let i = ((y * 300 + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[250, 250, 250]);
            }
        }
        let bars = find_bars(&px(&img));
        assert_eq!(bars.len(), 3, "{:?}", bars);
        let at = |x| bars.iter().find(|b| b.x == x).unwrap();
        assert_eq!(at(10).fill, 1.0);
        assert_eq!(at(10).y, 11);
        assert_eq!(at(120).y, 40);
        assert!((at(120).fill - 20.0 / 58.0).abs() < 0.01);
        assert_eq!(at(120).fill, at(120).fill_max);
        assert_eq!(at(200).fill, 0.0);
        let mut bgra = img.clone();
        for c in bgra.data.chunks_exact_mut(4) {
            c.swap(0, 2);
        }
        assert_eq!(find_bars(&Pixels::packed(&bgra.data, 300, 120, true)).len(), 3);
        // Rows padded to a larger pitch, as mapped GPU memory is.
        let pitch = 320 * 4;
        let mut padded = vec![0u8; pitch * 120];
        for y in 0..120 {
            padded[y * pitch..y * pitch + 1200].copy_from_slice(&bgra.data[y * 1200..(y + 1) * 1200]);
        }
        assert_eq!(find_bars(&Pixels { data: &padded, w: 300, h: 120, stride: pitch, bgra: true, tolerant: false }).len(), 3);
        // Covering the end of the fill leaves a range.
        let mut img = Rgba::new(100, 20);
        draw(&mut img, 5, 5, 30);
        for y in 4..11 {
            for x in 30..45 {
                let i = ((y * 100 + x) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&[250, 250, 250]);
            }
        }
        let b = find_bars(&px(&img));
        assert_eq!(b.len(), 1);
        assert!(b[0].fill < 30.0 / 58.0 && b[0].fill_max > 30.0 / 58.0, "{:?}", b[0]);
    }

    #[test]
    fn player_bars_are_not_monsters() {
        // Same frame and background, green fill: a party member's HP bar.
        let mut img = Rgba::new(100, 20);
        draw(&mut img, 5, 5, 40);
        for c in img.data.chunks_exact_mut(4) {
            if c[..3] == FILL {
                c[..3].copy_from_slice(&[0, 206, 8]);
            }
        }
        assert!(find_bars(&px(&img)).is_empty());
    }

    #[test]
    fn cast_bars_are_not_monsters() {
        // Same colours, but 6 px tall and wider: the cast bar under a skill name.
        let mut img = Rgba::new(140, 20);
        for dy in 0..6u32 {
            for dx in 0..80u32 {
                let border = dy == 0 || dy == 5 || dx == 0 || dx == 79;
                let c = if border { FRAME } else { BG };
                let i = (((5 + dy) * 140 + 10 + dx) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&c);
            }
        }
        assert!(find_bars(&px(&img)).is_empty(), "{:?}", find_bars(&px(&img)));
    }

    #[test]
    fn bars_in_16_bit_colour() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path();
        let mut f = load_png_rgba(&dir.join("mobbars_brutalus.png")).unwrap();
        // R5G6B5, zero-filled: 16,24,156 arrives as 16,24,152.
        for p in f.data.chunks_exact_mut(4) {
            p[0] &= 0xf8;
            p[1] &= 0xfc;
            p[2] &= 0xf8;
        }
        let bars = find_bars(&px(&f));
        assert_eq!(bars.iter().map(|b| (b.x, b.y)).collect::<Vec<_>>(), vec![(358, 346), (449, 346)]);
        assert!((bars[1].fill - 40.0 / 58.0).abs() < 0.02, "{}", bars[1].fill);
    }

    #[test]
    fn no_bars_in_noise() {
        let mut img = Rgba::new(400, 300);
        let mut s = 11u32;
        for v in img.data.iter_mut() {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *v = (s >> 16) as u8;
        }
        assert!(find_bars(&px(&img)).is_empty());
    }

    fn bar(x: u32, y: u32, fill: f32) -> Bar {
        Bar { x, y, fill, fill_max: fill, score: 1.0 }
    }

    #[test]
    fn one_kill_per_monster() {
        let mut k = KillTracker::default();
        // A monster is hit, walks a bit, loses HP, dies, its bar fades.
        assert_eq!(k.update(0.0, &[bar(400, 300, 0.9)]).len(), 1);
        k.update(0.12, &[bar(420, 300, 0.7)]);
        k.update(0.24, &[]); // covered by a damage number
        k.update(0.36, &[bar(430, 310, 0.3)]);
        k.update(0.48, &[bar(430, 310, 0.0)]);
        k.update(0.6, &[]);
        assert_eq!(k.kills, 1);
        // The next one appears where the last one died.
        k.update(2.0, &[bar(432, 310, 0.8)]);
        assert_eq!(k.kills, 2);
        // Two at once, crossing paths.
        k.update(2.12, &[bar(432, 310, 0.6), bar(600, 310, 1.0)]);
        assert_eq!(k.kills, 3);
        k.update(2.24, &[bar(470, 310, 0.5), bar(560, 310, 0.9)]);
        assert_eq!(k.kills, 3);
        // A second monster on the same spot shows more HP than the one there: a new monster.
        k.update(2.36, &[bar(470, 310, 1.0), bar(560, 310, 0.9)]);
        assert_eq!(k.kills, 4);
    }

    #[test]
    fn dying_monsters_seen_again_are_not_new() {
        let mut k = KillTracker::default();
        k.update(0.0, &[bar(900, 700, 0.95)]);
        k.update(0.12, &[bar(900, 700, 0.5)]);
        // Covered for two seconds, then seen dying where the camera moved it.
        k.update(2.2, &[bar(1050, 760, 0.0)]);
        k.update(2.32, &[bar(1080, 770, 0.0)]);
        assert_eq!(k.kills, 1);
        // An empty bar of a monster killed earlier drifts into view: no new kill either.
        k.update(5.0, &[bar(200, 1000, 0.0)]);
        assert_eq!(k.kills, 1);
        // A covered monster that shows up again with the HP it had is the same one.
        k.update(6.0, &[bar(700, 600, 0.9)]);
        k.update(6.12, &[bar(700, 600, 0.7)]);
        k.update(9.0, &[bar(760, 640, 0.7)]);
        assert_eq!(k.kills, 2);
        assert!(k.busy(9.0, 3.0));
        assert!(!k.busy(30.0, 3.0));
    }

    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    #[test]
    fn monster_first_seen_dying() {
        crate::skip_without_fixtures!();
        // Brutalus_Maximus walks past a monster it hit under its inventory window: the empty bar
        // shows for 0.5 s while the monster fades, then the monster is gone (frames 2246 to
        // 2855 ms of the recording, 270,600 to 430,720 of the scanned region).
        let mut k = KillTracker::default();
        let mut seen = Vec::new();
        for ms in [2246, 2373, 2494, 2614, 2735, 2855] {
            let f = fixture(&format!("kills_dying_{}.png", ms));
            let bars = find_bars(&px(&f));
            seen.push(bars.iter().map(|b| (b.x, b.y, b.fill)).collect::<Vec<_>>());
            k.update(ms as f64 / 1000.0, &bars);
        }
        assert_eq!(seen[2], vec![(33, 53, 0.0)], "{:?}", seen);
        assert!(seen[..5].iter().all(|s| s.len() == 1 && s[0].2 == 0.0), "{:?}", seen);
        assert!(seen[5].is_empty());
        assert_eq!((k.kills, k.seen_dying), (1, 1));
    }

    #[test]
    fn windows_over_the_fight_zone() {
        crate::skip_without_fixtures!();
        // Inventory and equipment window right under the character.
        let f = fixture("kills_cover_brutalus.png");
        let c = ui_cover(&px(&f), f.w as i32 / 2, f.h as i32 / 2);
        assert!(c >= 0.5, "{}", c);
        // A fight in plain view with big white damage numbers.
        let f = fixture("kills_cover_free.png");
        let c = ui_cover(&px(&f), f.w as i32 / 2, f.h as i32 / 2);
        assert!(c < 0.05, "{}", c);
        // In 16-bit colour, zero-filled.
        let mut f = fixture("kills_cover_brutalus.png");
        for p in f.data.chunks_exact_mut(4) {
            (p[0], p[1], p[2]) = (p[0] & 0xf8, p[1] & 0xfc, p[2] & 0xf8);
        }
        assert!(ui_cover(&px(&f), f.w as i32 / 2, f.h as i32 / 2) >= 0.5);
    }

    #[test]
    fn dead_player_bars_are_not_monsters() {
        // A party member's HP bar over its SP bar, 62 px wide, both empty.
        let mut img = Rgba::new(120, 30);
        for dy in 0..9u32 {
            for dx in 0..62u32 {
                let border = dy == 0 || dy == 4 || dy == 8 || dx == 0 || dx == 61;
                let i = (((10 + dy) * 120 + 20 + dx) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(if border { &FRAME } else { &BG });
            }
        }
        assert!(find_bars(&px(&img)).is_empty(), "{:?}", find_bars(&px(&img)));
    }

    #[test]
    fn monsters_side_by_side() {
        // Two monsters on neighbouring cells of one row: their bars overlap, the right one on top.
        let mut img = Rgba::new(200, 30);
        draw(&mut img, 20, 10, 50);
        draw(&mut img, 56, 10, 0);
        let bars = find_bars(&px(&img));
        assert_eq!(bars.iter().map(|b| (b.x, b.y)).collect::<Vec<_>>(), vec![(20, 10), (56, 10)], "{:?}", bars);
        // The left one on top.
        let mut img = Rgba::new(200, 30);
        draw(&mut img, 56, 10, 0);
        draw(&mut img, 20, 10, 50);
        let bars = find_bars(&px(&img));
        assert_eq!(bars.iter().map(|b| (b.x, b.y)).collect::<Vec<_>>(), vec![(20, 10), (56, 10)], "{:?}", bars);
    }

    #[test]
    fn dying_monsters_count_once() {
        let mut k = KillTracker::default();
        // Samples without bars every 120 ms in between.
        let quiet = |k: &mut KillTracker, from: f64, until: f64| {
            let mut t = from + 0.12;
            while t < until - 0.01 {
                k.update(t, &[]);
                t += 0.12;
            }
        };
        // Seen alive, its bar gone for a second, then dying 300 px away (the camera followed the
        // character to its next target): one monster.
        k.update(0.0, &[bar(1000, 800, 0.95)]);
        k.update(0.36, &[bar(1000, 800, 0.95)]);
        quiet(&mut k, 0.36, 1.4);
        k.update(1.4, &[bar(780, 620, 0.0)]);
        k.update(1.52, &[bar(760, 600, 0.0)]);
        assert_eq!((k.kills, k.seen_dying), (1, 0));
        // A dying bar jumps 300 px between two samples: still the same one.
        k.update(1.64, &[bar(1000, 420, 0.0)]);
        assert_eq!(k.kills, 1);
        // Lost while dying, seen again 2 s later 600 px away: the same.
        quiet(&mut k, 1.64, 3.7);
        k.update(3.7, &[bar(400, 700, 0.0)]);
        assert_eq!(k.kills, 1);
        // A dying monster nobody saw alive, far from everything: hit under a window.
        quiet(&mut k, 3.7, 12.0);
        k.update(12.0, &[bar(900, 760, 0.0)]);
        k.update(12.12, &[bar(905, 760, 0.0)]);
        assert_eq!((k.kills, k.seen_dying), (2, 1));
        // Two at once: both count.
        quiet(&mut k, 12.12, 30.0);
        k.update(30.0, &[bar(300, 300, 0.0), bar(1500, 1000, 0.0)]);
        assert_eq!((k.kills, k.seen_dying), (4, 3));
    }

    #[test]
    fn kills_per_hour() {
        let times: VecDeque<f64> = (0..30).map(|i| 100.0 + i as f64 * 20.0).collect();
        assert_eq!(per_hour(&times, 100.0, 150.0, 900.0), None);
        let r = per_hour(&times, 100.0, 700.0, 900.0).unwrap();
        assert!((r - 30.0 / 600.0 * 3600.0).abs() < 1e-6);
    }
}
