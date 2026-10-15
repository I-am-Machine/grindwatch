//! The shortcut bars of the game client: the skill bar (rows of nine slots, F1 to F9) and the
//! item quick slots. Their slots are square cells of 26 px in a row, 29 px apart, with a 1 px
//! border: grey on the white skill rows, light blue on the item row. An item in a slot shows its
//! picture (the client's item icon, 24 x 24, as the inventory draws it) and its count in the
//! same small digit font as the inventory, at the bottom right of the cell, over the border and
//! into the next cell (the quick-slot window cuts off the bottom row of the digits).
//!
//! Arrows are not on the potion tab of the inventory, so they are counted here: a slot whose
//! picture is one of the client's arrow icons (`itemicons`) is an arrow slot, and [`ArrowWatch`]
//! follows its count while hunting: how many are left and how long they last.

use crate::imageops::Rgba;
use crate::itemicons::{self, Icon};
use crate::pots::{self, Sig};
use std::collections::VecDeque;
use std::sync::OnceLock;

/// Edge of a slot cell (border to border) and the distance between two cells of a row.
pub const CELL: i32 = 26;
pub const PITCH: i32 = 29;
/// Border of the skill rows and of the item row, and how far a pixel may be off (the client
/// draws them a touch lighter than its textures).
const BORDER_GREY: [u8; 3] = [0xc6; 3];
const BORDER_BLUE: [u8; 3] = [0xd6, 0xde, 0xef];
const BORDER_TOL: u8 = 8;
/// Pixels of a border line that must be the border colour (the cursor may cross it).
const BORDER_MIN: usize = 23;
/// The count: the box of its first digit from the cell's top-left corner (see
/// `pots::read_digits`).
const COUNT_DX: i32 = 17;
const COUNT_DY: i32 = 22;
/// Cells a row needs: the quick slots are two, the skill rows nine. A lone cell is some other box.
const MIN_ROW: usize = 2;
/// An icon matches when its opaque pixels differ by at most this per pixel on average (sum over
/// the three channels): a Blue Herb in a quick slot reads 11, the nearest other icon 167.
const ICON_MAX_DIFF: u32 = 45;
const ICON_MIN_PIXELS: usize = 40;

/// A slot cell: the top-left pixel of its border.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub x: i32,
    pub y: i32,
}

fn px(f: &Rgba, x: i32, y: i32) -> Option<[u8; 4]> {
    (x >= 0 && y >= 0 && (x as u32) < f.w && (y as u32) < f.h).then(|| f.px(x as u32, y as u32))
}

fn is_border(p: [u8; 4]) -> bool {
    let rgb = [p[0], p[1], p[2]];
    crate::pixel::near(&rgb, BORDER_GREY, BORDER_TOL) || crate::pixel::near(&rgb, BORDER_BLUE, BORDER_TOL)
}

fn light(p: [u8; 4]) -> bool {
    p[0].min(p[1]).min(p[2]) >= 0xe0
}

/// Every slot cell of the bars in the picture, top to bottom, left to right: the cells of a row
/// (at least `MIN_ROW` side by side, a pitch apart).
pub fn cells(f: &Rgba) -> Vec<Cell> {
    let mut found = Vec::new();
    if f.w < CELL as u32 || f.h < CELL as u32 {
        return found;
    }
    // The top border of a cell: a run of border colour exactly a cell wide (the cells of a row
    // are three light pixels apart).
    for y in 0..=f.h as i32 - CELL {
        let mut x = 0;
        while x < f.w as i32 {
            if !is_border(f.px(x as u32, y as u32)) {
                x += 1;
                continue;
            }
            let start = x;
            while x < f.w as i32 && is_border(f.px(x as u32, y as u32)) {
                x += 1;
            }
            if x - start == CELL && is_cell(f, start, y) {
                found.push(Cell { x: start, y });
            }
        }
    }
    rows(found)
}

/// Whether a cell's border stands at (x, y): its left and right columns and its bottom row are
/// border colour too, and the inside is light at the corners (an icon leaves them free).
fn is_cell(f: &Rgba, x: i32, y: i32) -> bool {
    let col = |cx: i32| (0..CELL).filter(|dy| px(f, cx, y + dy).is_some_and(is_border)).count();
    let row = |cy: i32| (0..CELL).filter(|dx| px(f, x + dx, cy).is_some_and(is_border)).count();
    if col(x) < BORDER_MIN || col(x + CELL - 1) < BORDER_MIN || row(y + CELL - 1) < BORDER_MIN {
        return false;
    }
    let corners = [(x + 1, y + 1), (x + CELL - 2, y + 1), (x + 1, y + CELL - 2)];
    corners.iter().filter(|&&(cx, cy)| px(f, cx, cy).is_some_and(light)).count() >= 2
}

/// The cells that stand in rows: side by side at the pitch, at least `MIN_ROW` of them.
fn rows(mut cells: Vec<Cell>) -> Vec<Cell> {
    cells.sort_by_key(|c| (c.y, c.x));
    let mut out = Vec::new();
    let mut i = 0;
    while i < cells.len() {
        let mut j = i;
        while j + 1 < cells.len() && cells[j + 1].y == cells[i].y && cells[j + 1].x - cells[j].x == PITCH {
            j += 1;
        }
        if j - i + 1 >= MIN_ROW {
            out.extend_from_slice(&cells[i..=j]);
        }
        i = j + 1;
    }
    out
}

/// Where the item icon of a cell is drawn: 24 x 24 inside the border.
fn icon_at(c: Cell) -> (i32, i32) {
    (c.x + 1, c.y + 1)
}

/// The count of a cell: nine glyph rows, or eight when the bottom row is cut off (the edge of
/// the quick-slot window runs through the digits).
pub fn read_count(f: &Rgba, c: Cell) -> Option<u32> {
    let (x0, y0, next) = (c.x + COUNT_DX, c.y + COUNT_DY, c.x + PITCH);
    pots::read_digits(f, x0, y0, next, 9).or_else(|| pots::read_digits(f, x0, y0, next, 8))
}

/// The slots of the bars that show an item with a count, like the inventory's (`index`: the
/// cell's place in `cells`). The signature is taken as in the inventory, so the same item reads
/// the same in both.
pub fn read(f: &Rgba, cells: &[Cell]) -> Vec<pots::Slot> {
    cells
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let count = read_count(f, *c)?;
            let (ix, iy) = icon_at(*c);
            Some(pots::Slot { index: i, sig: pots::signature(f, ix - 4, iy - 2), count, icon: f.crop(ix, iy, 24, 24) })
        })
        .collect()
}

/// The signatures of every cell that holds an item, count readable or not.
pub fn icons(f: &Rgba, cells: &[Cell]) -> Vec<Sig> {
    cells
        .iter()
        .filter_map(|c| {
            let (ix, iy) = icon_at(*c);
            pots::has_icon(f, ix - 4, iy - 2).then(|| pots::signature(f, ix - 4, iy - 2))
        })
        .collect()
}

/// Mean difference per opaque pixel (sum over the three channels) between `icon` and the picture
/// at (ix, iy), where the count is drawn (bottom right) left out; `None` off the picture or for an
/// icon with too few pixels to tell.
pub fn icon_diff(f: &Rgba, ix: i32, iy: i32, icon: &Icon) -> Option<u32> {
    let (mut sum, mut n) = (0u64, 0usize);
    for y in 0..icon.h as i32 {
        for x in 0..icon.w as i32 {
            let o = ((y as u32 * icon.w + x as u32) * 4) as usize;
            if icon.rgba[o + 3] == 0 || (x >= COUNT_DX - 1 && y >= COUNT_DY - 1) {
                continue;
            }
            let p = px(f, ix + x, iy + y)?;
            sum += (0..3).map(|c| p[c].abs_diff(icon.rgba[o + c]) as u64).sum::<u64>();
            n += 1;
        }
    }
    (n >= ICON_MIN_PIXELS).then(|| (sum / n as u64) as u32)
}

/// Whether `icon` is what the cell shows.
pub fn shows(f: &Rgba, c: Cell, icon: &Icon) -> bool {
    let (ix, iy) = icon_at(c);
    icon_diff(f, ix, iy, icon).is_some_and(|d| d <= ICON_MAX_DIFF)
}

const ITEMS: &str = include_str!("../assets/roz_items.txt");

/// The arrows of the client's item list ("Arrow", "Arrow of …", "… Arrow"; the quivers are
/// boxes), those with a known icon.
pub fn arrow_names() -> &'static [&'static str] {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        ITEMS
            .lines()
            .map(str::trim)
            .filter(|n| (*n == "Arrow" || n.starts_with("Arrow of ") || n.ends_with(" Arrow")) && itemicons::known(n))
            .collect()
    })
}

/// The arrow in the cell, by its icon: its name, once the client's icons are read (`None` until
/// then, and for anything but an arrow). The closest icon wins where several fit.
pub fn arrow_in(f: &Rgba, c: Cell) -> Option<&'static str> {
    let (ix, iy) = icon_at(c);
    let mut best: Option<(u32, &'static str)> = None;
    for name in arrow_names() {
        let Some(icon) = itemicons::get(name) else { continue };
        if let Some(d) = icon_diff(f, ix, iy, &icon).filter(|d| *d <= ICON_MAX_DIFF) {
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, name));
            }
        }
    }
    best.map(|b| b.1)
}

// ---------------------------------------------------------------------------------------
// Counting

/// How long the uses of the last while are looked at, and the least span they are spread over
/// (a fresh rate from a minute of shooting would be far too coarse).
const RATE_WINDOW: f64 = 3600.0;
const RATE_MIN_SPAN: f64 = 600.0;
/// Two reads further apart than this say nothing about what was used in between.
const MAX_GAP: f64 = 120.0;
/// Arrows a character shoots per second at most: a larger drop between two reads is a misread
/// (a digit under the next cell's icon, "1234" read as "123").
const MAX_PER_SEC: f64 = 6.0;
/// A slot without a readable count this often, over this long, while the bars are seen, is used
/// up, when the arrows were about to run out anyway (at most this many, or minutes at the pace).
const GONE_READS: u32 = 3;
const GONE_SECS: f64 = 20.0;
const GONE_MAX_LEFT: u32 = 100;
const GONE_MAX_MINUTES: f64 = 15.0;
/// Slots not seen for this long are forgotten (the arrows were taken off the bar).
const FORGET: f64 = 6.0 * 3600.0;

/// An arrow slot as read now.
#[derive(Clone, Debug)]
pub struct ArrowRead {
    pub sig: Sig,
    pub name: &'static str,
    pub count: u32,
    pub icon: Rgba,
}

#[derive(Clone, Debug)]
struct ArrowSlot {
    sig: Sig,
    name: &'static str,
    icon: Rgba,
    count: u32,
    at: f64,
    /// A drop seen at the last read (time, pieces, the count it fell to): a use once the next
    /// read does not bounce back above it.
    pending: Option<(f64, u32, u32)>,
    /// Pieces used while hunting (time, pieces).
    uses: VecDeque<(f64, u32)>,
    /// Reads without the slot while the bars were seen (first time, how many).
    missing: Option<(f64, u32)>,
}

/// Follows the counts of one character's arrow slots.
#[derive(Clone, Debug, Default)]
pub struct ArrowWatch {
    slots: Vec<ArrowSlot>,
}

impl ArrowWatch {
    /// The arrow slots read now. `bars_seen`: cells of the bars were found at all (a known slot
    /// missing then shows no count, it is not hidden); `hunting`: autohunt on (only then a drop
    /// counts as use).
    pub fn observe(&mut self, now: f64, reads: &[ArrowRead], bars_seen: bool, hunting: bool) {
        let rate = self.rate(now);
        let mut seen = vec![false; self.slots.len()];
        for r in reads {
            match self.slots.iter().position(|s| pots::same(&s.sig, &r.sig)) {
                Some(i) => {
                    seen[i] = true;
                    let s = &mut self.slots[i];
                    s.missing = None;
                    // The drop seen last time holds (a misread count bounces back).
                    if let Some((at, n, to)) = s.pending.take() {
                        if r.count <= to {
                            s.uses.push_back((at, n));
                        }
                    }
                    let gap = now - s.at;
                    if hunting && r.count < s.count && gap <= MAX_GAP && (s.count - r.count) as f64 <= MAX_PER_SEC * gap + 10.0 {
                        s.pending = Some((now, s.count - r.count, r.count));
                    }
                    s.count = r.count;
                    s.at = now;
                    s.name = r.name;
                    s.icon = r.icon.clone();
                }
                None => {
                    self.slots.push(ArrowSlot { sig: r.sig, name: r.name, icon: r.icon.clone(), count: r.count, at: now, pending: None, uses: VecDeque::new(), missing: None });
                    seen.push(true);
                }
            }
        }
        if bars_seen {
            for (i, s) in self.slots.iter_mut().enumerate() {
                if seen[i] {
                    continue;
                }
                let (first, n) = s.missing.unwrap_or((now, 0));
                s.missing = Some((first, n + 1));
                let nearly_out = s.count <= GONE_MAX_LEFT || rate.is_some_and(|r| r > 0.0 && s.count as f64 / r * 60.0 <= GONE_MAX_MINUTES);
                if n + 1 >= GONE_READS && now - first >= GONE_SECS && s.count > 0 && nearly_out {
                    s.count = 0;
                    s.at = now;
                    s.pending = None;
                    s.missing = None;
                }
            }
        }
        for s in &mut self.slots {
            while s.uses.front().is_some_and(|u| now - u.0 > RATE_WINDOW) {
                s.uses.pop_front();
            }
        }
        self.slots.retain(|s| now - s.at <= FORGET);
    }

    /// Arrows used per hour while hunting lately, all slots together, once two uses were seen.
    fn rate(&self, now: f64) -> Option<f64> {
        let uses: Vec<(f64, u32)> = self.slots.iter().flat_map(|s| s.uses.iter().copied()).collect();
        if uses.len() < 2 {
            return None;
        }
        let first = uses.iter().map(|u| u.0).fold(f64::INFINITY, f64::min);
        let span = (now - first).max(RATE_MIN_SPAN);
        Some(uses.iter().map(|u| u.1 as f64).sum::<f64>() / span * 3600.0)
    }

    /// All arrows together: count, used per hour (once known) and seconds since the oldest of the
    /// counts was read; `None` while no arrow slot was seen.
    pub fn stock(&self, now: f64) -> Option<(u32, Option<f64>, f64)> {
        if self.slots.is_empty() {
            return None;
        }
        let count = self.slots.iter().map(|s| s.count).sum();
        let age = self.slots.iter().map(|s| now - s.at).fold(0.0, f64::max);
        Some((count, self.rate(now), age))
    }

    /// Each arrow slot: signature, name, picture, count and pieces used lately.
    pub fn items(&self) -> Vec<(Sig, &'static str, Rgba, u32, u32)> {
        self.slots.iter().map(|s| (s.sig, s.name, s.icon.clone(), s.count, s.uses.iter().map(|u| u.1).sum())).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    /// The top-left of a 1920 x 1440 client from y = 60: the skill bar with its two rows of nine
    /// empty cells and the quick-slot window with an empty cell and 243 Blue Herbs.
    #[test]
    fn finds_the_cells_of_the_bars_and_the_count() {
        crate::skip_without_fixtures!();
        let f = fixture("hotbar_quickslot.png");
        let cells = cells(&f);
        assert_eq!(cells.len(), 20, "{cells:?}");
        let ys: Vec<i32> = cells.iter().map(|c| c.y).collect();
        assert_eq!(ys.iter().filter(|&&y| y == 14).count(), 9);
        assert_eq!(ys.iter().filter(|&&y| y == 47).count(), 9);
        assert_eq!(ys.iter().filter(|&&y| y == 83).count(), 2);
        let slots = read(&f, &cells);
        assert_eq!(slots.len(), 1, "{:?}", slots.iter().map(|s| (s.index, s.count)).collect::<Vec<_>>());
        assert_eq!((slots[0].index, slots[0].count), (19, 243));
        assert_eq!(icons(&f, &cells).len(), 1);
        // A different look: no cells.
        assert!(cells_of(&fixture("inventory_items_herbs.png")).is_empty());
    }

    fn cells_of(f: &Rgba) -> Vec<Cell> {
        cells(f)
    }

    /// The icon in the quick slot against a copy of its own pixels (as the client's icon would
    /// read) and against another picture.
    #[test]
    fn tells_an_icon_in_a_cell() {
        crate::skip_without_fixtures!();
        let f = fixture("hotbar_quickslot.png");
        let cell = Cell { x: 33, y: 83 };
        let (ix, iy) = icon_at(cell);
        let crop = f.crop(ix, iy, 24, 24);
        // Opaque where the cell is not white: the herb's pixels.
        let mut rgba = crop.data.clone();
        for p in rgba.chunks_exact_mut(4) {
            p[3] = if p[0].min(p[1]).min(p[2]) >= 0xf0 { 0 } else { 255 };
        }
        let icon = Icon { w: 24, h: 24, rgba };
        assert!(shows(&f, cell, &icon));
        assert!(!shows(&f, Cell { x: 4, y: 83 }, &icon));
        // The herb coloured otherwise is something else.
        let mut other = icon.clone();
        for p in other.rgba.chunks_exact_mut(4) {
            p.swap(0, 2);
            p[1] = p[1].saturating_add(80);
        }
        assert!(!shows(&f, cell, &other));
    }

    /// With the game client installed: the Blue Herbs in the quick slot are told by the client's
    /// own icon, and no arrow icon fits them.
    #[test]
    fn tells_the_item_by_the_clients_icon() {
        crate::skip_without_fixtures!();
        let wait = || {
            for _ in 0..100 {
                if !itemicons::pending() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        };
        let _ = itemicons::get("Blue Herb");
        wait();
        let Some(herb) = itemicons::get("Blue Herb") else {
            eprintln!("übersprungen: kein Spielclient auf diesem PC");
            return;
        };
        let f = fixture("hotbar_quickslot.png");
        let cell = Cell { x: 33, y: 83 };
        let (ix, iy) = icon_at(cell);
        assert!(icon_diff(&f, ix, iy, &herb).unwrap() <= 20, "{:?}", icon_diff(&f, ix, iy, &herb));
        assert!(shows(&f, cell, &herb));
        assert!(!shows(&f, Cell { x: 4, y: 83 }, &herb));
        for name in arrow_names() {
            let _ = itemicons::get(name);
        }
        wait();
        assert!(arrow_names().len() >= 15, "{:?}", arrow_names());
        for name in arrow_names() {
            if let Some(icon) = itemicons::get(name) {
                assert!(!shows(&f, cell, &icon), "{name} fits the herb");
            }
        }
        assert_eq!(arrow_in(&f, cell), None);
    }

    fn read_at(sig: Sig, count: u32) -> ArrowRead {
        ArrowRead { sig, name: "Fire Arrow", count, icon: Rgba::new(24, 24) }
    }

    #[test]
    fn counts_arrows_shot_while_hunting() {
        let sig = [10u8; 27];
        let mut w = ArrowWatch::default();
        // Every 10 s a read, 30 arrows fewer each time, for 20 minutes.
        let mut t = 0.0;
        let mut n = 5000u32;
        while t <= 1200.0 {
            w.observe(t, &[read_at(sig, n)], true, true);
            t += 10.0;
            n -= 30;
        }
        let (count, rate, age) = w.stock(t - 10.0).unwrap();
        assert_eq!(count, n + 30);
        let r = rate.unwrap();
        assert!((r - 3.0 * 3600.0).abs() < 300.0, "{r} per hour");
        assert_eq!(age, 0.0);
        // A misread that bounces back is no use, nor is an impossible drop.
        let before = w.rate(t).unwrap();
        w.observe(t, &[read_at(sig, 123)], true, true);
        w.observe(t + 10.0, &[read_at(sig, 1230)], true, true);
        w.observe(t + 20.0, &[read_at(sig, 1230)], true, true);
        assert!((w.rate(t + 20.0).unwrap() - before).abs() < before * 0.1);
        // Not hunting: drops are no uses.
        let mut idle = ArrowWatch::default();
        for k in 0..20 {
            idle.observe(k as f64 * 10.0, &[read_at(sig, 1000 - 20 * k)], true, false);
        }
        assert_eq!(idle.stock(200.0).unwrap().1, None);
    }

    #[test]
    fn a_vanished_count_means_used_up_only_near_the_end() {
        let sig = [20u8; 27];
        let mut w = ArrowWatch::default();
        for k in 0..30 {
            w.observe(k as f64 * 10.0, &[read_at(sig, 3000 - 20 * k)], true, true);
        }
        // Plenty left: a covered count stays what it was.
        for k in 30..40 {
            w.observe(k as f64 * 10.0, &[], true, true);
        }
        assert_eq!(w.stock(400.0).unwrap().0, 3000 - 20 * 29);
        // Down to the last few: gone after three reads without it.
        for k in 40..50 {
            w.observe(k as f64 * 10.0, &[read_at(sig, 50)], true, true);
        }
        w.observe(500.0, &[], true, true);
        w.observe(510.0, &[], true, true);
        assert_eq!(w.stock(510.0).unwrap().0, 50);
        w.observe(530.0, &[], true, true);
        assert_eq!(w.stock(530.0).unwrap().0, 0);
        // Bars not in sight at all: nothing changes.
        let mut v = ArrowWatch::default();
        v.observe(0.0, &[read_at(sig, 30)], true, true);
        for k in 1..10 {
            v.observe(k as f64 * 10.0, &[], false, true);
        }
        assert_eq!(v.stock(90.0).unwrap(), (30, None, 90.0));
    }
}
