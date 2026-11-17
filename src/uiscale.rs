//! The game's own "UI-Skalierung" (Game Settings, `MSI_GAME_SETTINGS_RENDER_SCALING`, kept as
//! `RenderScalingPercent` in `savedata/OptionInfo.lua`): the client draws its picture at a
//! smaller inner size and stretches it to its window, bilinear, pixel centre on pixel centre,
//! with the weights in steps of 1/32. At 117 % a 1920 x 1440 window is drawn at 1640 x 1230
//! (measured on OnlyAutoHunt, 18.10.2026: with this model the stretched picture leaves no more
//! than rounding, 0.2 to 0.6 steps of colour, in windows, chat and world alike). Each window of
//! the interface is placed on whole pixels of the window by itself, so each comes with a shift of
//! its own of up to half an inner pixel (the Basic Information window at the corner none, the
//! message box in the middle -0.06, the minimap corner -0.12); [`Stretch::undo`] measures the
//! shift tile by tile. Windows' display scaling has nothing to do with it: Ragexe.exe draws its
//! own pixels at any DPI (the user's clients at 150 % read 1:1).
//!
//! Every reader of the tracker knows the game's letters, bars and windows pixel for pixel at
//! 100 %; on the stretched picture none of them finds anything (Helly at 125 %, 17.10.2026: no
//! name, no values, nothing counted). The stretch is linear and makes more pixels than it takes,
//! so least squares along each axis gives the inner picture back to within a step or two of
//! colour, close enough for the readers: OnlyAutoHunt's Basic Information window at 117 % reads
//! name, class, HP, SP and weight exactly once undone. [`detect`] finds the inner size from the
//! pixels alone, for any setting of the option.

use crate::imageops::Rgba;
use std::collections::HashMap;

/// A window whose game draws at `inner` size and stretches to `outer` (its client area), the
/// graphics card mixing two inner pixels in `steps` along x and y (`WEIGHT_STEPS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stretch {
    pub inner: (u32, u32),
    pub outer: (u32, u32),
    pub steps: (u32, u32),
}

/// The shift of each tile of the inner picture (`TILE` pixels, counted from its top left) along
/// x and along y where it was measured, and the tiles looked at (those without detail have no
/// shift). The windows of the interface keep their shifts until they are moved, so a window's
/// shifts measured once serve its next pictures (`Stretch::undo`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shifts {
    x: HashMap<(u32, u32), f64>,
    y: HashMap<(u32, u32), f64>,
    measured: std::collections::HashSet<(u32, u32)>,
}

impl Shifts {
    /// Takes the tiles of `newer` over.
    pub fn merge(&mut self, newer: Shifts) {
        for at in &newer.measured {
            self.x.remove(at);
            self.y.remove(at);
        }
        self.x.extend(newer.x);
        self.y.extend(newer.y);
        self.measured.extend(newer.measured);
    }

    /// Tiles looked at.
    pub fn len(&self) -> usize {
        self.measured.len()
    }

    pub fn is_empty(&self) -> bool {
        self.measured.is_empty()
    }
}

/// Steps of the weights graphics cards mix two inner pixels with: the user's in 32 (OnlyAutoHunt,
/// 18.10.2026), Helly's in 64 along x and finer along y; the first is taken while the inner size
/// is looked for, the one that fits best after.
pub const WEIGHT_STEPS: [u32; 4] = [32, 64, 128, 256];
/// Inner pixels of margin around a part or tile undone: the solution near the edge of a part
/// leans on the pixels beyond it, a few pixels in it is the one of the whole picture.
const MARGIN: u32 = 8;
/// Inner pixels of a tile with a shift of its own.
const TILE: u32 = 48;
/// Shifts tried for a tile, in inner pixels: coarse, then finer around the best.
const SHIFT_COARSE: [f64; 11] = [-0.45, -0.36, -0.27, -0.18, -0.09, 0.0, 0.09, 0.18, 0.27, 0.36, 0.45];
const SHIFT_FINE: [f64; 4] = [-0.06, -0.03, 0.03, 0.06];
/// Lines of a tile the shift is measured on, and the detail a line needs (mean change between
/// neighbours, steps of colour summed over the channels).
const TILE_LINES: usize = 6;
/// A tile takes its neighbours' shift (the median of the eight) where it differs by more than
/// `SETTLE_APART` and the neighbours' leaves at most `SETTLE` times its own miss.
const SETTLE_APART: f64 = 0.02;
const SETTLE: f64 = 1.15;
const TILE_DETAIL: f64 = 4.0;

/// For each outer pixel of an axis: its two inner pixels and the weight of the second, with the
/// samples shifted by `shift` inner pixels.
fn taps(n_src: u32, n_dst: u32, shift: f64, steps: u32) -> Vec<(u32, u32, f32)> {
    let s = n_src as f64 / n_dst as f64;
    let steps = steps as f64;
    let last = n_src as i64 - 1;
    (0..n_dst)
        .map(|x| {
            let u = (x as f64 + 0.5) * s - 0.5 + shift;
            let x0 = u.floor();
            let f = ((u - x0) * steps).floor() / steps;
            let x0 = x0 as i64;
            (x0.clamp(0, last) as u32, (x0 + 1).clamp(0, last) as u32, f as f32)
        })
        .collect()
}

/// Least squares along one axis for the outer pixels `o0..o1`: the normal equations of the inner
/// pixels they touch are tridiagonal, factored once and solved for every row (or column).
struct Axis {
    /// Per outer pixel: inner pixels relative to `i0`, and their weights.
    taps: Vec<(usize, usize, f32, f32)>,
    i0: u32,
    n: usize,
    /// The factored normal equations (Thomas algorithm): off-diagonal, modified upper
    /// coefficients, pivots.
    off: Vec<f32>,
    upper: Vec<f32>,
    pivot: Vec<f32>,
}

impl Axis {
    fn new(all: &[(u32, u32, f32)], o0: u32, o1: u32) -> Option<Axis> {
        let part = all.get(o0 as usize..o1 as usize).filter(|p| !p.is_empty())?;
        let i0 = part.iter().map(|t| t.0).min()?;
        let i1 = part.iter().map(|t| t.1).max()? + 1;
        let n = (i1 - i0) as usize;
        let taps: Vec<(usize, usize, f32, f32)> = part.iter().map(|&(a, b, f)| ((a - i0) as usize, (b - i0) as usize, 1.0 - f, f)).collect();
        let (mut diag, mut off) = (vec![1e-4f32; n], vec![0f32; n]);
        for &(a, b, wa, wb) in &taps {
            if a == b {
                diag[a] += 1.0;
            } else {
                diag[a] += wa * wa;
                diag[b] += wb * wb;
                off[a] += wa * wb;
            }
        }
        let (mut upper, mut pivot) = (vec![0f32; n], vec![0f32; n]);
        for k in 0..n {
            pivot[k] = diag[k] - if k > 0 { off[k - 1] * upper[k - 1] } else { 0.0 };
            upper[k] = off[k] / pivot[k];
        }
        Some(Axis { taps, i0, n, off, upper, pivot })
    }

    /// The inner pixels (3 channels) whose stretch is closest to the outer pixels `get(i)`.
    fn solve(&self, get: impl Fn(usize) -> [f32; 3], out: &mut [[f32; 3]]) {
        let n = self.n;
        out[..n].iter_mut().for_each(|v| *v = [0.0; 3]);
        for (i, &(a, b, wa, wb)) in self.taps.iter().enumerate() {
            let v = get(i);
            for c in 0..3 {
                out[a][c] += wa * v[c];
                out[b][c] += wb * v[c];
            }
        }
        for k in 0..n {
            for c in 0..3 {
                let prev = if k > 0 { self.off[k - 1] * out[k - 1][c] } else { 0.0 };
                out[k][c] = (out[k][c] - prev) / self.pivot[k];
            }
        }
        for k in (0..n.saturating_sub(1)).rev() {
            for c in 0..3 {
                out[k][c] -= self.upper[k] * out[k + 1][c];
            }
        }
    }

    /// The squared misses of the stretch of `x` against the outer pixels `get(i)`, per outer
    /// pixel (summed over the channels).
    fn misses(&self, get: impl Fn(usize) -> [f32; 3], x: &[[f32; 3]]) -> Vec<f64> {
        self.taps
            .iter()
            .enumerate()
            .map(|(i, &(a, b, wa, wb))| {
                let v = get(i);
                (0..3).map(|c| ((wa * x[a][c] + wb * x[b][c] - v[c]) as f64).powi(2)).sum::<f64>()
            })
            .collect()
    }

    /// Root mean square miss of the best solution for the lines `get(line, i)`.
    fn misfit(&self, lines: &[u32], get: impl Fn(u32, usize) -> [f32; 3]) -> f64 {
        let mut x = vec![[0f32; 3]; self.n];
        let (mut sum, mut count) = (0.0, 0usize);
        for &line in lines {
            self.solve(|i| get(line, i), &mut x);
            sum += self.misses(|i| get(line, i), &x).iter().sum::<f64>();
            count += self.taps.len() * 3;
        }
        (sum / count.max(1) as f64).sqrt()
    }
}

fn rgb(img: &Rgba, x: u32, y: u32) -> [f32; 3] {
    let i = ((y * img.w + x) * 4) as usize;
    [img.data[i] as f32, img.data[i + 1] as f32, img.data[i + 2] as f32]
}

/// Mean change between neighbouring pixels of `len` pixels from `get` (steps of colour summed
/// over the channels).
fn detail(len: u32, get: impl Fn(u32) -> [f32; 3]) -> f64 {
    if len < 2 {
        return 0.0;
    }
    let mut d = 0.0f64;
    let mut prev = get(0);
    for i in 1..len {
        let v = get(i);
        d += (0..3).map(|c| (v[c] - prev[c]).abs() as f64).sum::<f64>();
        prev = v;
    }
    d / (len - 1) as f64
}

/// The taps of an axis for each shift used, made once.
struct Taps {
    n_src: u32,
    n_dst: u32,
    steps: u32,
    by_shift: HashMap<i32, Vec<(u32, u32, f32)>>,
}

impl Taps {
    fn new(n_src: u32, n_dst: u32, steps: u32) -> Taps {
        Taps { n_src, n_dst, steps, by_shift: HashMap::new() }
    }

    fn get(&mut self, shift: f64) -> &[(u32, u32, f32)] {
        let key = (shift * 1000.0).round() as i32;
        let (n_src, n_dst) = (self.n_src, self.n_dst);
        let steps = self.steps;
        self.by_shift.entry(key).or_insert_with(|| taps(n_src, n_dst, key as f64 / 1000.0, steps))
    }

    /// The outer pixels within `[o0, o1)` whose inner pixels lie in `[lo, hi)` at `shift`.
    fn outer_for(&mut self, shift: f64, lo: u32, hi: u32, o0: u32, o1: u32) -> Option<(u32, u32)> {
        let t = self.get(shift);
        let from = (o0..o1).find(|&o| t[o as usize].0 >= lo)?;
        let to = (from..o1).rev().find(|&o| t[o as usize].1 < hi)? + 1;
        (to > from).then_some((from, to))
    }
}

/// The best shift along one axis for the outer pixels `o0..o1` over the lines `lines`.
fn best_shift(taps: &mut Taps, o0: u32, o1: u32, lines: &[u32], get: &impl Fn(u32, usize) -> [f32; 3]) -> f64 {
    let mut try_shift = |d: f64| Axis::new(taps.get(d), o0, o1).map_or(f64::INFINITY, |a| a.misfit(lines, |l, i| get(l, i)));
    let mut best = (f64::INFINITY, 0.0);
    for d in SHIFT_COARSE {
        let m = try_shift(d);
        if m < best.0 {
            best = (m, d);
        }
    }
    let centre = best.1;
    for d in SHIFT_FINE.map(|f| centre + f) {
        let m = try_shift(d);
        if m < best.0 {
            best = (m, d);
        }
    }
    best.1
}

impl Stretch {
    /// The setting of the option, in percent.
    pub fn percent(&self) -> u32 {
        (self.outer.1 * 100 + self.inner.1 / 2) / self.inner.1
    }

    /// The outer part to capture for the inner part `(x, y, w, h)` (clipped to the inner
    /// picture), with a margin: (outer x, y, w, h). `None` when nothing of it is inside.
    pub fn outer_part(&self, x: i32, y: i32, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
        let (ox0, ox1) = outer_range(self.inner.0, self.outer.0, x, w)?;
        let (oy0, oy1) = outer_range(self.inner.1, self.outer.1, y, h)?;
        Some((ox0, oy0, ox1 - ox0, oy1 - oy0))
    }

    /// The inner picture of the outer part `part`, captured at outer pixel `(ox, oy)`, where it
    /// starts in the inner picture, and the shifts of its tiles. Tile by tile (`TILE` inner
    /// pixels, counted from the picture's top left) with the shift each tile shows: taken from
    /// `known` where it has the tile, measured on the part where not.
    pub fn undo(&self, part: &Rgba, ox: u32, oy: u32, known: Option<&Shifts>) -> Option<(Rgba, u32, u32, Shifts)> {
        self.undo_with(part, ox, oy, known, true)
    }

    /// [`Stretch::undo`]; without `measure` none is measured: a tile `known` has no shift for
    /// takes the one most of the others have (0 without any).
    fn undo_with(&self, part: &Rgba, ox: u32, oy: u32, known: Option<&Shifts>, measure: bool) -> Option<(Rgba, u32, u32, Shifts)> {
        let (mut tx, mut ty) = (Taps::new(self.inner.0, self.outer.0, self.steps.0), Taps::new(self.inner.1, self.outer.1, self.steps.1));
        let (ox1, oy1) = (ox + part.w, oy + part.h);
        let whole_x = Axis::new(tx.get(0.0), ox, ox1)?;
        let whole_y = Axis::new(ty.get(0.0), oy, oy1)?;
        let (ix0, ix1) = (whole_x.i0, whole_x.i0 + whole_x.n as u32);
        let (iy0, iy1) = (whole_y.i0, whole_y.i0 + whole_y.n as u32);
        // Cut at the tiles of the whole picture, so the shifts of a part are those of the whole.
        let cuts = |a: u32, b: u32| {
            let mut v = vec![a];
            v.extend((a / TILE + 1..).map(|k| k * TILE).take_while(|&c| c < b));
            v.push(b);
            v
        };
        let (xs, ys) = (cuts(ix0, ix1), cuts(iy0, iy1));
        let (nx, ny) = (xs.len() - 1, ys.len() - 1);
        let tile = |i: usize, j: usize| (xs[i] / TILE, ys[j] / TILE);
        let get_part = |x: u32, y: u32| rgb(part, x - ox, y - oy);
        // The shift of each tile along x (from its rows) and along y (from its columns).
        let mut found = Shifts::default();
        let mut shift_x = vec![vec![None; nx]; ny];
        let mut shift_y = vec![vec![None; nx]; ny];
        // What each tile's shift was measured on: its lines and outer pixels.
        let mut probe_x: Vec<Vec<Option<(Vec<u32>, u32, u32)>>> = vec![vec![None; nx]; ny];
        let mut probe_y: Vec<Vec<Option<(Vec<u32>, u32, u32)>>> = vec![vec![None; nx]; ny];
        for j in 0..ny {
            let Some((ry0, ry1)) = ty.outer_for(0.0, ys[j], ys[j + 1], oy, oy1) else {
                continue;
            };
            for i in 0..nx {
                let at = tile(i, j);
                if let Some(k) = known {
                    shift_x[j][i] = k.x.get(&at).copied();
                    shift_y[j][i] = k.y.get(&at).copied();
                    if k.measured.contains(&at) {
                        found.measured.insert(at);
                        continue;
                    }
                }
                if !measure {
                    continue;
                }
                let Some((rx0, rx1)) = tx.outer_for(0.0, xs[i], xs[i + 1], ox, ox1) else {
                    continue;
                };
                let (cx0, cx1) = tx.outer_for(0.0, xs[i].saturating_sub(MARGIN), xs[i + 1] + MARGIN, ox, ox1).unwrap_or((rx0, rx1));
                let (cy0, cy1) = ty.outer_for(0.0, ys[j].saturating_sub(MARGIN), ys[j + 1] + MARGIN, oy, oy1).unwrap_or((ry0, ry1));
                let rows = lines_with_detail(ry0..ry1, |r| detail(cx1 - cx0, |k| get_part(cx0 + k, r)));
                if !rows.is_empty() {
                    shift_x[j][i] = Some(best_shift(&mut tx, cx0, cx1, &rows, &|r, k| get_part(cx0 + k as u32, r)));
                    probe_x[j][i] = Some((rows, cx0, cx1));
                }
                let cols = lines_with_detail(rx0..rx1, |c| detail(cy1 - cy0, |k| get_part(c, cy0 + k)));
                if !cols.is_empty() {
                    shift_y[j][i] = Some(best_shift(&mut ty, cy0, cy1, &cols, &|c, k| get_part(c, cy0 + k as u32)));
                    probe_y[j][i] = Some((cols, cy0, cy1));
                }
                found.measured.insert(at);
            }
        }
        // A tile with little to go by can show a shift its neighbours do not share (one of 120
        // tiles of an item window at -0.12 came out at +0.42, its slots' diamonds lost): it takes
        // theirs, or the one most tiles show, where that explains its pixels nearly as well. At
        // a window's edge the other window's shift does not.
        let neighbours = |s: &Vec<Vec<Option<f64>>>, i: usize, j: usize| -> Option<f64> {
            let mut v: Vec<f64> = (j.saturating_sub(1)..(j + 2).min(ny))
                .flat_map(|jj| (i.saturating_sub(1)..(i + 2).min(nx)).map(move |ii| (ii, jj)))
                .filter(|&at| at != (i, j))
                .filter_map(|(ii, jj)| s[jj][ii])
                .collect();
            if v.len() < 3 {
                return None;
            }
            v.sort_by(f64::total_cmp);
            Some(v[v.len() / 2])
        };
        // The shift most tiles of the part show (the world's, or the one window's that fills it).
        let mode = |s: &Vec<Vec<Option<f64>>>| -> Option<f64> {
            let mut count: Vec<(i64, usize)> = Vec::new();
            for d in s.iter().flatten().flatten() {
                let k = (d * 1000.0).round() as i64;
                match count.iter_mut().find(|c| c.0 == k) {
                    Some(c) => c.1 += 1,
                    None => count.push((k, 1)),
                }
            }
            count.iter().max_by_key(|c| c.1).map(|c| c.0 as f64 / 1000.0)
        };
        for _ in 0..2 {
            let before = shift_x.clone();
            for (j, i) in (0..ny).flat_map(|j| (0..nx).map(move |i| (j, i))) {
                let (Some((rows, a, b)), Some(own)) = (&probe_x[j][i], before[j][i]) else {
                    continue;
                };
                let miss = |d: f64, tx: &mut Taps| Axis::new(tx.get(d), *a, *b).map_or(f64::INFINITY, |ax| ax.misfit(rows, |r, k| get_part(*a + k as u32, r)));
                let own_miss = miss(own, &mut tx);
                for m in [neighbours(&before, i, j), mode(&before)].into_iter().flatten().filter(|m| (m - own).abs() > SETTLE_APART) {
                    if miss(m, &mut tx) <= own_miss * SETTLE {
                        shift_x[j][i] = Some(m);
                        break;
                    }
                }
            }
        }
        for _ in 0..2 {
            let before = shift_y.clone();
            for (j, i) in (0..ny).flat_map(|j| (0..nx).map(move |i| (j, i))) {
                let (Some((cols, a, b)), Some(own)) = (&probe_y[j][i], before[j][i]) else {
                    continue;
                };
                let miss = |d: f64, ty: &mut Taps| Axis::new(ty.get(d), *a, *b).map_or(f64::INFINITY, |ax| ax.misfit(cols, |c, k| get_part(c, *a + k as u32)));
                let own_miss = miss(own, &mut ty);
                for m in [neighbours(&before, i, j), mode(&before)].into_iter().flatten().filter(|m| (m - own).abs() > SETTLE_APART) {
                    if miss(m, &mut ty) <= own_miss * SETTLE {
                        shift_y[j][i] = Some(m);
                        break;
                    }
                }
            }
        }
        for j in 0..ny {
            for i in 0..nx {
                if let Some(d) = shift_x[j][i] {
                    found.x.insert(tile(i, j), d);
                }
                if let Some(d) = shift_y[j][i] {
                    found.y.insert(tile(i, j), d);
                }
            }
        }
        let fill = |s: Vec<Vec<Option<f64>>>| -> Vec<Vec<f64>> {
            // A tile without detail takes the shift most tiles show: rows lying across its edge
            // to a tile with detail are undone with it.
            let most = mode(&s).unwrap_or(0.0);
            s.iter().map(|row| row.iter().map(|d| d.unwrap_or(most)).collect()).collect()
        };
        let (shift_x, shift_y) = (fill(shift_x), fill(shift_y));
        let key = |d: f64| (d * 1000.0).round() as i32;
        // The solvers of every tile and shift, made before the work is shared out.
        let mut axes_x: HashMap<(usize, i32), (Axis, u32)> = HashMap::new();
        for (j, i) in (0..ny).flat_map(|j| (0..nx).map(move |i| (j, i))) {
            let d = shift_x[j][i];
            if let std::collections::hash_map::Entry::Vacant(e) = axes_x.entry((i, key(d))) {
                if let Some((a, b)) = tx.outer_for(d, xs[i].saturating_sub(MARGIN), xs[i + 1] + MARGIN, ox, ox1) {
                    if let Some(ax) = Axis::new(tx.get(d), a, b) {
                        e.insert((ax, a));
                    }
                }
            }
        }
        let mut axes_y: HashMap<(usize, i32), (Axis, u32)> = HashMap::new();
        for (j, i) in (0..ny).flat_map(|j| (0..nx).map(move |i| (j, i))) {
            let d = shift_y[j][i];
            if let std::collections::hash_map::Entry::Vacant(e) = axes_y.entry((j, key(d))) {
                if let Some((a, b)) = ty.outer_for(d, ys[j].saturating_sub(MARGIN), ys[j + 1] + MARGIN, oy, oy1) {
                    if let Some(ax) = Axis::new(ty.get(d), a, b) {
                        e.insert((ax, a));
                    }
                }
            }
        }
        // Each outer row with the tile its centre lies in.
        let sy = self.inner.1 as f64 / self.outer.1 as f64;
        let band_of_row: Vec<usize> = (oy..oy1)
            .map(|y| {
                let centre = ((y as f64 + 0.5) * sy - 0.5).round().max(0.0) as u32;
                ys.partition_point(|&c| c <= centre).saturating_sub(1).min(ny - 1)
            })
            .collect();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 8);
        let threads = if (part.w as usize) * (part.h as usize) < 200_000 { 1 } else { threads };
        // Along x, row by row of the part, each tile with its shift.
        let w = (ix1 - ix0) as usize;
        let mut rows = vec![[0f32; 3]; w * part.h as usize];
        let per = (part.h as usize).div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            for (t, chunk) in rows.chunks_mut(per * w).enumerate() {
                let (axes_x, shift_x, xs, band_of_row) = (&axes_x, &shift_x, &xs, &band_of_row);
                scope.spawn(move || {
                    let mut buf = vec![[0f32; 3]; 4 * TILE as usize + 64];
                    for (r, row) in chunk.chunks_mut(w).enumerate() {
                        let y = oy + (t * per + r) as u32;
                        let j = band_of_row[(y - oy) as usize];
                        for i in 0..nx {
                            let Some((axis, a)) = axes_x.get(&(i, key(shift_x[j][i]))) else {
                                continue;
                            };
                            if buf.len() < axis.n {
                                buf.resize(axis.n, [0.0; 3]);
                            }
                            axis.solve(|k| rgb(part, *a + k as u32 - ox, y - oy), &mut buf);
                            for x in xs[i]..xs[i + 1] {
                                let k = (x as i64 - axis.i0 as i64) as usize;
                                if k < axis.n {
                                    row[(x - ix0) as usize] = buf[k];
                                }
                            }
                        }
                    }
                });
            }
        });
        // Along y, column by column of the inner picture, each tile with its shift; each thread
        // its own columns, put together after.
        let h = (iy1 - iy0) as usize;
        let per = w.div_ceil(threads).max(1);
        let columns: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..w.div_ceil(per))
                .map(|t| {
                    let (axes_y, shift_y, xs, ys, rows) = (&axes_y, &shift_y, &xs, &ys, &rows);
                    scope.spawn(move || {
                        let cols = (t * per)..((t + 1) * per).min(w);
                        let mut out = vec![0u8; cols.len() * h * 3];
                        let mut buf = vec![[0f32; 3]; 4 * TILE as usize + 64];
                        for (n, col) in cols.enumerate() {
                            let x = ix0 + col as u32;
                            let i = xs.partition_point(|&c| c <= x).saturating_sub(1).min(nx - 1);
                            for j in 0..ny {
                                let Some((axis, a)) = axes_y.get(&(j, key(shift_y[j][i]))) else {
                                    continue;
                                };
                                if buf.len() < axis.n {
                                    buf.resize(axis.n, [0.0; 3]);
                                }
                                axis.solve(|k| rows[(*a - oy + k as u32) as usize * w + col], &mut buf);
                                for y in ys[j]..ys[j + 1] {
                                    let k = (y as i64 - axis.i0 as i64) as usize;
                                    if k < axis.n {
                                        let at = (n * h + (y - iy0) as usize) * 3;
                                        for c in 0..3 {
                                            out[at + c] = buf[k][c].round().clamp(0.0, 255.0) as u8;
                                        }
                                    }
                                }
                            }
                        }
                        out
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("a thread of the undoing")).collect()
        });
        let mut out = Rgba::new(w as u32, h as u32);
        for (t, part_cols) in columns.iter().enumerate() {
            for (n, column) in part_cols.chunks(h * 3).enumerate() {
                let col = t * per + n;
                for y in 0..h {
                    let at = (y * w + col) * 4;
                    out.data[at..at + 3].copy_from_slice(&column[y * 3..y * 3 + 3]);
                    out.data[at + 3] = 255;
                }
            }
        }
        Some((out, ix0, iy0, found))
    }

    /// The inner part `(x, y, w, h)` from `capture(outer x, y, w, h)`, clipped to the inner
    /// picture like a capture is clipped to its window, and the shifts of its tiles (`undo`).
    pub fn grab(&self, x: i32, y: i32, w: u32, h: u32, known: Option<&Shifts>, capture: impl FnOnce(u32, u32, u32, u32) -> Option<Rgba>) -> Option<(Rgba, Shifts)> {
        let (ox, oy, ow, oh) = self.outer_part(x, y, w, h)?;
        let part = capture(ox, oy, ow, oh)?;
        let (inner, ix, iy, shifts) = self.undo(&part, ox, oy, known)?;
        let (x0, y0) = (x.max(0) as u32, y.max(0) as u32);
        let (x1, y1) = (((x + w as i32).max(0) as u32).min(self.inner.0), ((y + h as i32).max(0) as u32).min(self.inner.1));
        (x1 > x0 && y1 > y0).then(|| (inner.crop(x0 as i32 - ix as i32, y0 as i32 - iy as i32, x1 - x0, y1 - y0), shifts))
    }

    /// [`Stretch::grab`] measuring no shift: the shifts `known` has, of any age (the engine
    /// measures the whole picture again and again), and where it has none the one most of its
    /// tiles in the part have. For the kill counter, which looks for monster bars several times a
    /// second: measuring costs three to seven times the undoing. Thargod's clients (03.11.2026,
    /// 3840 x 2048 at 145 %): the kill counter's 1280 x 960 around the character took 400 to
    /// 575 ms measured and 70 to 75 ms not (on the 4 cores of the server VM), while a monster's
    /// bar may show for 0.3 s only; with three such clients each was looked at about every
    /// 1.5 s, and the bars of Thargod's kills (Knight, level 70: no EXP lines, the bars are all
    /// there is) were missed. The world has a shift of its own too (Helly's rogue at 130 %: his
    /// monster's bar is lost undone at 0), so the known ones count.
    pub fn grab_unmeasured(&self, x: i32, y: i32, w: u32, h: u32, known: Option<&Shifts>, capture: impl FnOnce(u32, u32, u32, u32) -> Option<Rgba>) -> Option<Rgba> {
        let (ox, oy, ow, oh) = self.outer_part(x, y, w, h)?;
        let part = capture(ox, oy, ow, oh)?;
        let (inner, ix, iy, _) = self.undo_with(&part, ox, oy, known, false)?;
        let (x0, y0) = (x.max(0) as u32, y.max(0) as u32);
        let (x1, y1) = (((x + w as i32).max(0) as u32).min(self.inner.0), ((y + h as i32).max(0) as u32).min(self.inner.1));
        (x1 > x0 && y1 > y0).then(|| inner.crop(x0 as i32 - ix as i32, y0 as i32 - iy as i32, x1 - x0, y1 - y0))
    }

    /// An inner position in outer pixels (for questions to Windows about the screen there).
    pub fn to_outer(&self, x: i32, y: i32) -> (i32, i32) {
        ((x as f64 * self.outer.0 as f64 / self.inner.0 as f64).round() as i32, (y as f64 * self.outer.1 as f64 / self.inner.1 as f64).round() as i32)
    }
}

/// Up to `TILE_LINES` of the lines `range` with the most detail (at least `TILE_DETAIL`).
fn lines_with_detail(range: std::ops::Range<u32>, detail_of: impl Fn(u32) -> f64) -> Vec<u32> {
    let mut scored: Vec<(u32, f64)> = range.map(|l| (l, detail_of(l))).filter(|l| l.1 >= TILE_DETAIL).collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored.into_iter().take(TILE_LINES).map(|l| l.0).collect()
}

/// The outer pixels whose inner pixels lie in `[at - MARGIN, at + len + MARGIN)` (clipped to the
/// inner picture), as `[from, to)`, with one more outer pixel each side for the shifts.
fn outer_range(n_src: u32, n_dst: u32, at: i32, len: u32) -> Option<(u32, u32)> {
    if at >= n_src as i32 || at + len as i32 <= 0 || len == 0 {
        return None;
    }
    let lo = (at - MARGIN as i32).max(0) as u32;
    let hi = ((at + len as i32 + MARGIN as i32).max(0) as u32).min(n_src);
    let s = n_dst as f64 / n_src as f64;
    let from = ((lo as f64 * s).floor() as u32).saturating_sub(1).min(n_dst);
    let to = ((hi as f64 * s).ceil() as u32 + 1).min(n_dst);
    (to > from).then_some((from, to))
}

/// `img` stretched to `w` x `h` as the game stretches its picture (`taps`), the outer columns
/// `shifted` sampled `shift` inner pixels further, like a window of the interface the game put on
/// whole pixels. For tests and probes: a capture at 100 % shown as by a client with its UI
/// scaling on.
pub fn as_the_game(img: &Rgba, w: u32, h: u32, shifted: std::ops::Range<u32>, shift: f64) -> Rgba {
    let (t0, ts, ty) = (taps(img.w, w, 0.0, WEIGHT_STEPS[0]), taps(img.w, w, shift, WEIGHT_STEPS[0]), taps(img.h, h, 0.0, WEIGHT_STEPS[0]));
    let mut out = Rgba::new(w, h);
    for (y, &(ya, yb, fy)) in ty.iter().enumerate() {
        for x in 0..w {
            let (xa, xb, fx) = if shifted.contains(&x) { ts[x as usize] } else { t0[x as usize] };
            let (a, b, c, d) = (rgb(img, xa, ya), rgb(img, xb, ya), rgb(img, xa, yb), rgb(img, xb, yb));
            let i = ((y as u32 * w + x) * 4) as usize;
            for k in 0..3 {
                let top = a[k] * (1.0 - fx) + b[k] * fx;
                let bottom = c[k] * (1.0 - fx) + d[k] * fx;
                out.data[i + k] = (top * (1.0 - fy) + bottom * fy).round() as u8;
            }
            out.data[i + 3] = 255;
        }
    }
    out
}

/// What the pixels of a full frame say about the UI scaling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// Drawn at the inner size of the stretch and stretched; `misfit` is what the best model
    /// leaves (steps of colour), `next` what the best other size leaves.
    Stretched { stretch: Stretch, misfit: f64, next: f64 },
    /// Drawn 1:1: no stretch explains the fine detail of the picture.
    Plain { best: f64 },
    /// Too little detail to tell (a black or white screen, a fade).
    Unknown,
}

/// Lines used to tell a stretch, the outer pixels of a stretch of one, and the detail a stretch
/// needs to count.
const LINES: usize = 12;
const SEGMENT: u32 = 64;
const SEGMENT_DETAIL: f64 = 8.0;
/// A stretch is taken when every other width tried leaves at least `APART` times what its own
/// leaves on the median segment, and that at most `MAX_MISFIT` (rounding alone leaves about 0.3).
/// What tells is the gap, not the miss itself (18.10.2026): OnlyAutoHunt at 117 % 0.74 (the next
/// width 2.15), the server choice at 130 % 0.72 (1.09), Helly's clients at 130 % 1.25 to 1.50
/// (2.19 to 2.36), while clients at 100 % leave 1.29 to 2.84 for their best width and about as
/// much for the next (at most 1.1 times).
const MAX_MISFIT: f64 = 2.0;
const APART: f64 = 1.4;
/// Settings of the option looked for, in percent. Up to 200 % until 1.3.276: a player with three
/// clients of 4096 x 1961 (install 20209f8c, 10.11.2026) plays at about 250 % (the rows of the
/// Basic Information window 35 pixels apart for 14), nothing was undone, no name, no map and no
/// store row was read in five hours, and the windows counted as "Lobby-Bild" most of the time.
const PERCENTS: std::ops::RangeInclusive<u32> = 101..=300;
/// The smallest inner size tried, as a part of the outer one (300 % draws a third).
const SMALLEST: u32 = 3;
/// Beyond 200 % only inner widths of at least this many pixels are tried: every width tried
/// costs time on each window every minute, and a window up to 2048 wide (1920 x 1080 and the
/// like, nearly every player) is looked at as before 1.3.277 (detect over 366 real pictures:
/// the same verdicts, twice the time with the whole range at every size).
const MIN_INNER: u32 = 1024;

/// A part of a frame in outer pixels: the columns `x` and the rows `y`.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    x: std::ops::Range<u32>,
    y: std::ops::Range<u32>,
}

impl Part {
    fn whole(img: &Rgba) -> Part {
        Part { x: 0..img.w, y: 0..img.h }
    }

    /// The lines across (rows when `along_x`) and the pixels of each line in the part.
    fn along(&self, along_x: bool) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
        if along_x {
            (self.y.clone(), self.x.clone())
        } else {
            (self.x.clone(), self.y.clone())
        }
    }
}

/// The misfit of a stretch from `n_src` inner pixels along `lines` (rows when `along_x`) within
/// the outer pixels `within` of each line: per segment with detail, the miss per pixel the
/// stretch cannot choose freely there (a size close to the whole has nearly as many unknowns as
/// pixels and would fit anything), and of those the median, so a window of the interface with a
/// shift of its own (or the mouse pointer, drawn over the stretched picture) does not hide the
/// fit of the rest. Rounding alone gives about 0.3.
fn median_misfit(img: &Rgba, along_x: bool, lines: &[u32], n_src: u32, steps: u32, within: std::ops::Range<u32>) -> f64 {
    let n_dst = if along_x { img.w } else { img.h };
    let all = taps(n_src, n_dst, 0.0, steps);
    let (o0, o1) = (within.start, within.end.min(n_dst));
    let Some(axis) = Axis::new(&all, o0, o1) else {
        return f64::INFINITY;
    };
    let get = |line: u32, i: usize| {
        let k = o0 + i as u32;
        if along_x {
            rgb(img, k, line)
        } else {
            rgb(img, line, k)
        }
    };
    // Long enough that the stretch is bound at about six pixels in each.
    let len = SEGMENT.max((6.0 / (1.0 - n_src as f64 / n_dst as f64)).ceil() as u32);
    let mut x = vec![[0f32; 3]; axis.n];
    let mut segments = Vec::new();
    for &line in lines {
        axis.solve(|i| get(line, i), &mut x);
        let misses = axis.misses(|i| get(line, i), &x);
        for s in (o0..o1).step_by(len as usize) {
            let e = (s + len).min(o1);
            let bound = (e - s) as i64 - (all[e as usize - 1].1 as i64 - all[s as usize].0 as i64 + 1);
            if bound >= 2 && detail(e - s, |k| get(line, (s - o0 + k) as usize)) >= SEGMENT_DETAIL {
                segments.push((misses[(s - o0) as usize..(e - o0) as usize].iter().sum::<f64>() / (bound * 3) as f64).sqrt());
            }
        }
    }
    if segments.len() < 4 {
        return f64::INFINITY;
    }
    segments.sort_by(|a, b| a.total_cmp(b));
    segments[segments.len() / 2]
}

/// The lines (rows when `along_x`) of `part` a stretch is told by: those with the most detail
/// within the part among evenly spaced ones; empty when too few have any.
fn detailed(img: &Rgba, along_x: bool, part: &Part) -> Vec<u32> {
    let (across, within) = part.along(along_x);
    let (len, count) = (within.end - within.start, across.end - across.start);
    let get = |line: u32, i: u32| {
        if along_x {
            rgb(img, within.start + i, line)
        } else {
            rgb(img, line, within.start + i)
        }
    };
    let step = (count / 64).max(1);
    let mut scored: Vec<(u32, f64)> = (across.start + step / 2..across.end).step_by(step as usize).map(|l| (l, detail(len, |i| get(l, i)))).collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    let lines: Vec<u32> = scored.iter().take(LINES).filter(|l| l.1 >= SEGMENT_DETAIL / 4.0).map(|l| l.0).collect();
    if lines.len() < LINES / 2 {
        return Vec::new();
    }
    lines
}

/// Each of `candidates` with its misfit along one axis in the user's graphics card's steps, best
/// first (for `examples/uiscaleprobe`).
pub fn fits(img: &Rgba, along_x: bool, candidates: &[u32]) -> Vec<(u32, f64)> {
    fits_in(img, along_x, candidates, |_| Part::whole(img))
}

/// [`fits`] within the part of the frame `part_for` gives for each candidate.
fn fits_in(img: &Rgba, along_x: bool, candidates: &[u32], part_for: impl Fn(u32) -> Part) -> Vec<(u32, f64)> {
    let mut lines_of: Vec<(Part, Vec<u32>)> = Vec::new();
    let mut fits: Vec<(u32, f64)> = candidates
        .iter()
        .map(|&n| {
            let part = part_for(n);
            let at = match lines_of.iter().position(|(p, _)| *p == part) {
                Some(i) => i,
                None => {
                    let lines = detailed(img, along_x, &part);
                    lines_of.push((part.clone(), lines));
                    lines_of.len() - 1
                }
            };
            let lines = &lines_of[at].1;
            if lines.is_empty() {
                return (n, f64::INFINITY);
            }
            (n, median_misfit(img, along_x, lines, n, WEIGHT_STEPS[0], part.along(along_x).1))
        })
        .collect();
    fits.sort_by(|a, b| a.1.total_cmp(&b.1));
    fits
}

/// The inner widths tried for a frame `w` wide: down to half of it, and beyond that down to a
/// third while at least `MIN_INNER`.
pub fn widths(w: u32) -> Vec<u32> {
    let least = (w / 2).min((w / SMALLEST).max(MIN_INNER));
    let mut v: Vec<u32> = PERCENTS
        .flat_map(|p| {
            let c = w * 100 / p;
            [c.saturating_sub(1), c, c + 1]
        })
        .filter(|&n| n >= least && n < w)
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The best inner size along one axis among `candidates`: (size, misfit in the weight steps that
/// fit it best, misfit of the best size more than one pixel away, those steps). `None` without
/// enough detail.
fn best_along(img: &Rgba, along_x: bool, candidates: &[u32], part_for: impl Fn(u32) -> Part) -> Option<(u32, f64, f64, u32)> {
    let fits = fits_in(img, along_x, candidates, &part_for);
    let (n, m) = *fits.first()?;
    if !m.is_finite() {
        return None;
    }
    let next = fits.iter().find(|(k, _)| k.abs_diff(n) > 1).map_or(f64::INFINITY, |s| s.1);
    // The graphics card's steps for that size: Helly's 1476 x 830 at 130 % left 1.25 to 1.5 in
    // the user's card's 32 and 0.15 in 64 (18.10.2026).
    let part = part_for(n);
    let lines = detailed(img, along_x, &part);
    let (steps, m) = WEIGHT_STEPS.iter().skip(1).fold((WEIGHT_STEPS[0], m), |best, &q| {
        let mq = median_misfit(img, along_x, &lines, n, q, part.along(along_x).1);
        if mq < best.1 { (q, mq) } else { best }
    });
    Some((n, m, next, steps))
}

/// The band at the top left where the character's window is in every look, in inner pixels: the
/// Zero look's top line with level, name and HP bar, or the classic Basic Information window's
/// title, name and class.
const CHAR_BAND: (u32, u32) = (300, 48);
/// A stretch of the windows alone is taken when the band fits its width at most `BAND_MISFIT`
/// badly and every other width more than one pixel away at least `BAND_APART` times as badly.
/// The player's six pictures at 250 %: four told 1638 with 1.24 to 2.91, the next 2.3 to 4.1
/// times as bad (the other two not: one is enough, the engine looks again within seconds and
/// the other windows of the same size take it over); -Sandra-'s dark cave at 130 % 0.49 and
/// 0.76. Of 334 real pictures (fixtures and players' diagnostic pictures) at 100 % none passes:
/// the band of a game picture leaves 5 or more at its best width (its windows pixel for pixel),
/// two lobby screens and a world map window 3.66 to 3.80 at 150 %.
const BAND_MISFIT: f64 = 3.2;
const BAND_APART: f64 = 1.8;
/// A stretch held stays while its width fits the band best and at most this badly: the
/// player's picture whose Zero look line fits 1638 with 3.70 keeps it, a picture at 100 %
/// (5 or more at any width) does not.
const BAND_HOLDS: f64 = 4.5;
/// The least setting looked for in the band, in percent: closer to the full size a width has
/// nearly as many unknowns as the small band has pixels and fits anything (four of the 334 at
/// 100 % were told 101 to 107 % by the band, among them a picture of a fade).
const BAND_LEAST_PERCENT: u32 = 120;

/// The outer pixels of the band `CHAR_BAND` when the game draws `n` wide; in whole steps of 16
/// outer pixels, so near widths share the band and its lines.
fn char_band(img: &Rgba, n: u32) -> Part {
    let s = img.w as f64 / n.max(1) as f64;
    let outer = |inner: u32, most: u32| (((inner as f64 * s / 16.0).ceil() as u32) * 16).min(most);
    Part { x: 0..outer(CHAR_BAND.0, img.w), y: 0..outer(CHAR_BAND.1, img.h) }
}

/// A stretch of the game's own windows alone, over a world drawn 1:1, told by the band of the
/// character's window (`CHAR_BAND`) when the whole picture tells none. A player's three clients
/// of 4096 x 1961 at 250 % (install 20209f8c, 11.11.2026): the windows drawn at 1638 x 784 and
/// stretched, the world at the full size of the window (leaves and edges in steps of one pixel).
/// The whole picture fits widths close to its own best (the world's fine detail), 1638 left 1.9
/// to 5.3; the Basic Information window alone 1.09 at 1638, 1.79 at 1637 and above 2.1 at any
/// other. Nothing was read in four days, also by 1.3.277 and later, whose widths beyond 200 %
/// were made for a stretch of the whole picture. A frame at 100 % shows its windows pixel for
/// pixel, no width explains their sharp edges. Held, the band only has to fit the width best.
fn windows_only(img: &Rgba, held: Option<Stretch>) -> Option<Verdict> {
    let candidates: Vec<u32> = widths(img.w).into_iter().filter(|&n| n * BAND_LEAST_PERCENT <= img.w * 100).collect();
    let (iw, mx, nx, sx) = best_along(img, true, &candidates, |n| char_band(img, n))?;
    if let Some(stretch) = held.filter(|h| h.outer == (img.w, img.h) && h.inner.0.abs_diff(iw) <= 1 && mx <= BAND_HOLDS) {
        return Some(Verdict::Stretched { stretch, misfit: mx, next: nx });
    }
    if mx > BAND_MISFIT || nx < mx * BAND_APART {
        return None;
    }
    let guess = (img.h as f64 * iw as f64 / img.w as f64).round() as u32;
    let heights: Vec<u32> = (guess.saturating_sub(4)..=guess + 4).filter(|&n| n >= img.h / SMALLEST && n < img.h).collect();
    let band = char_band(img, iw);
    let (ih, sy) = best_along(img, false, &heights, |_| band.clone()).map_or((guess, sx), |b| (b.0, b.3));
    Some(Verdict::Stretched { stretch: Stretch { inner: (iw, ih), outer: (img.w, img.h), steps: (sx, sy) }, misfit: mx, next: nx })
}

/// Whether the full frame `img` (a window's client area) was drawn smaller and stretched, and
/// how: inner widths for every setting from 101 to 300 % are tried along the rows with the most
/// detail, then inner heights near the same factor along the columns.
pub fn detect(img: &Rgba) -> Verdict {
    detect_held(img, None)
}

/// [`detect`] for a window whose pictures are undone by `held` already: that stretch, height and
/// graphics card's steps as they are, holds while its inner width is still the one that fits
/// best, whatever the gap to the next. In a dark cave with little fine detail other widths fit
/// nearly as well: -Sandra- at 130 % (18.10.2026, Nordfeld Cave 2F) left 1.11 to 1.15 at 1476
/// and 1.43 to 1.54 at 1845, a gap of 1.3, and every third or fourth picture was told "100 %";
/// two such looks in a row took the stretch away, nothing was read any more, and she was "nicht
/// im Spiel" until the next look a minute later, many times a day and each time for one to
/// three minutes (live the same morning: 8 of 42 of her pictures told "100 %", each with 1476
/// still the best width). The best width of a picture at 100 % falls anywhere: seven clients at
/// 100 % the same minutes had it between 1586 and 1899, picture by picture, never at 1476 or
/// 1640. The height (1106 or 1107) and the steps (32 or 64 along x at 117 %: OnlySage 31 and
/// 11 times) wobble between pictures of the same setting: each change of them was a new
/// stretch, which cleared the window's places and chat boxes.
pub fn detect_held(img: &Rgba, held: Option<Stretch>) -> Verdict {
    if img.w < 320 || img.h < 240 {
        return Verdict::Unknown;
    }
    let whole = Part::whole(img);
    let Some((iw, mx, nx, sx)) = best_along(img, true, &widths(img.w), |_| whole.clone()) else {
        return Verdict::Unknown;
    };
    if let Some(stretch) = held.filter(|s| s.outer == (img.w, img.h) && s.inner.0.abs_diff(iw) <= 1 && mx <= MAX_MISFIT) {
        return Verdict::Stretched { stretch, misfit: mx, next: nx };
    }
    if mx > MAX_MISFIT || nx < mx * APART {
        return windows_only(img, held).unwrap_or(Verdict::Plain { best: mx });
    }
    let guess = (img.h as f64 * iw as f64 / img.w as f64).round() as u32;
    let heights: Vec<u32> = (guess.saturating_sub(4)..=guess + 4).filter(|&n| n >= img.h / SMALLEST && n < img.h).collect();
    let Some((ih, _, _, sy)) = best_along(img, false, &heights, |_| whole.clone()) else {
        return Verdict::Unknown;
    };
    // The height follows the width's factor; of the few tried the best is taken (Helly's 830
    // left 2.6 to 3.9 in the columns, the next 3.9 to 5.5).
    Verdict::Stretched { stretch: Stretch { inner: (iw, ih), outer: (img.w, img.h), steps: (sx, sy) }, misfit: mx, next: nx }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    fn worst(a: &Rgba, b: &Rgba) -> u8 {
        a.data.iter().zip(&b.data).map(|(x, y)| x.abs_diff(*y)).max().unwrap()
    }

    #[test]
    fn the_stretch_samples_pixel_centres_in_steps_of_a_32nd() {
        let t = taps(1640, 1920, 0.0, 32);
        assert_eq!(t.len(), 1920);
        // The first outer pixel lies just left of the first inner one's centre: both taps at 0.
        assert_eq!(t[0], (0, 0, 29.0 / 32.0));
        assert_eq!(t[1919].1, 1639);
        // Outer pixel 7: u = 7.5 * 1640 / 1920 - 0.5 = 5.906..., the weight 29/32.
        assert_eq!(t[7], (5, 6, 29.0 / 32.0));
        assert!(t.windows(2).all(|w| w[1].0 >= w[0].0 && w[1].0 - w[0].0 <= 1));
        let s = Stretch { inner: (1640, 1230), outer: (1920, 1440), steps: (32, 32) };
        assert_eq!(s.percent(), 117);
        assert_eq!(s.to_outer(820, 615), (960, 720));
        assert_eq!(s.outer_part(-50, -50, 10, 10), None);
        assert_eq!(s.outer_part(2000, 0, 10, 10), None);
        let (ox, _, ow, _) = s.outer_part(100, 200, 50, 20).unwrap();
        assert!(ox <= (92.0 * 1920.0 / 1640.0) as u32 && ox + ow >= (158.0 * 1920.0 / 1640.0) as u32, "{ox} {ow}");
    }

    /// A real Basic Information window (1:1) stretched to 117 % and undone: every pixel within a
    /// few steps of colour and the readers read it as before, also with a part of it shifted like
    /// a window placed on whole pixels; a part undone alone gives the pixels of the whole.
    #[test]
    fn a_stretched_window_comes_back_close_enough_for_the_readers() {
        crate::skip_without_fixtures!();
        let one = fixture("basicinfo_full.png");
        let (w, h) = ((one.w as f64 * 1.17).round() as u32, (one.h as f64 * 1.17).round() as u32);
        let s = Stretch { inner: (one.w, one.h), outer: (w, h), steps: (32, 32) };
        for (shifted, shift) in [((0, 0), 0.0), ((0, w), -0.12), ((0, w), 0.3)] {
            let big = as_the_game(&one, w, h, shifted.0..shifted.1, shift);
            let (back, ix, iy, _) = s.undo(&big, 0, 0, None).unwrap();
            assert_eq!((back.w, back.h, ix, iy), (one.w, one.h, 0, 0));
            let inside = |img: &Rgba| img.crop(2, 2, img.w - 4, img.h - 4);
            assert!(worst(&inside(&back), &inside(&one)) <= 4, "shift {shift}: {}", worst(&inside(&back), &inside(&one)));
            assert_eq!(crate::basicinfo::pixel_name(&back, false), crate::basicinfo::pixel_name(&one, false), "shift {shift}");
            assert_eq!(crate::basicinfo::pixel_values(&back).map(|v| (v.hp, v.sp, v.weight)), crate::basicinfo::pixel_values(&one).map(|v| (v.hp, v.sp, v.weight)), "shift {shift}");
        }
        assert!(crate::basicinfo::pixel_name(&one, false).flatten().is_some());
        // A part, as the readers ask for them: the same pixels as from the whole.
        let big = as_the_game(&one, w, h, 0..0, 0.0);
        let (back, _, _, shifts) = s.undo(&big, 0, 0, None).unwrap();
        let part = s.grab(40, 30, 120, 50, None, |x, y, w, h| Some(big.crop(x as i32, y as i32, w, h))).unwrap().0;
        assert_eq!((part.w, part.h), (120, 50));
        assert!(worst(&part, &back.crop(40, 30, 120, 50)) <= 2, "{}", worst(&part, &back.crop(40, 30, 120, 50)));
        // With the shifts of the whole kept: nothing measured again, the same pixels.
        assert!(!shifts.is_empty());
        let (kept, again) = s.grab(40, 30, 120, 50, Some(&shifts), |x, y, w, h| Some(big.crop(x as i32, y as i32, w, h))).unwrap();
        assert!(worst(&kept, &back.crop(40, 30, 120, 50)) <= 2, "{}", worst(&kept, &back.crop(40, 30, 120, 50)));
        assert!(again.len() > 0 && again.measured.iter().all(|t| shifts.measured.contains(t)));
        // Clipped at the edges like a capture.
        let edge = s.grab(one.w as i32 - 20, -5, 50, 30, None, |x, y, w, h| Some(big.crop(x as i32, y as i32, w, h))).unwrap().0;
        assert_eq!((edge.w, edge.h), (20, 25));
    }

    /// OnlyAutoHunt, 18.10.2026, the game's UI scaling at 117 % on a 1920 x 1440 window: found
    /// as 1640 x 1230 from the pixels alone, and the Basic Information window undone reads name,
    /// level, class, HP, SP and weight; a client at 100 % (Mafioso, the same minute) is told
    /// plain, a white screen unknown.
    #[test]
    fn the_game_at_117_percent_is_found_and_read() {
        crate::skip_without_fixtures!();
        let frame = fixture("uiskalierung_117.png");
        let Verdict::Stretched { stretch, misfit, next } = detect(&frame) else { panic!("{:?}", detect(&frame)) };
        assert_eq!((stretch.inner, stretch.outer, stretch.steps.0), ((1640, 1230), (1920, 1440), 32));
        assert!(misfit < 0.8 && next > misfit * 2.5, "{misfit} {next}");
        let window = stretch.grab(0, 0, 300, 180, None, |x, y, w, h| Some(frame.crop(x as i32, y as i32, w, h))).unwrap().0;
        assert_eq!(crate::basicinfo::pixel_name(&window, false), Some(Some("OnlyAutoHunt".to_string())));
        assert_eq!(crate::basicinfo::pixel_level(&window), Some(Some(65)));
        let v = crate::basicinfo::pixel_values(&window).unwrap();
        assert_eq!((v.hp.map(|h| (h.cur, h.max)), v.sp.map(|s| (s.cur, s.max)), v.weight), (Some((2651, 2651)), Some((927, 927)), Some((2265, 5300))));
        let plain = fixture("uiskalierung_100.png");
        assert!(matches!(detect(&plain), Verdict::Plain { .. }), "{:?}", detect(&plain));
        let blank = Rgba { w: 1920, h: 1440, data: vec![255; 1920 * 1440 * 4] };
        assert_eq!(detect(&blank), Verdict::Unknown);
    }

    /// The widths tried: up to 200 % as before 1.3.277 for windows up to 2048 wide, beyond that
    /// down to 300 % while the game draws at least 1024 wide.
    #[test]
    fn settings_beyond_200_percent_are_tried_on_big_windows() {
        let range = |w: u32| {
            let v = widths(w);
            (*v.first().unwrap(), *v.last().unwrap())
        };
        assert_eq!(range(1920), (960, 1901));
        assert_eq!(range(1600).0, 800);
        assert_eq!(range(2560).0, 1024);
        assert_eq!(range(4096).0, 1365);
        assert!(widths(4096).contains(&1638) && widths(3840).contains(&1536));
    }

    /// A player's three clients of 4096 x 1961 at about 250 % (install 20209f8c, 10.11.2026): the
    /// option went beyond the 200 % looked for, nothing was undone and nothing read. A market
    /// picture in the classic look (Basic Information window, a Merchant Shop open, a Buying
    /// Items window with a shift of its own) drawn at 1638 x 784 and stretched as the game does
    /// to that window: told from the pixels alone, and once undone the Basic Information window
    /// and the store's prices read as from the picture at 100 %.
    #[test]
    fn a_window_at_250_percent_is_found_and_read() {
        crate::skip_without_fixtures!();
        let one = fixture("markt_vollbild_klassisch.png").crop(0, 0, 1638, 784);
        let corner = |img: &Rgba| {
            let c = crate::basicinfo::undim(&img.crop(0, 0, 300, 180)).into_owned();
            (crate::basicinfo::pixel_name(&c, false), crate::basicinfo::pixel_values(&c).map(|v| (v.hp.map(|h| (h.cur, h.max)), v.sp.map(|s| (s.cur, s.max)))))
        };
        let want = corner(&one);
        assert!(want.0.clone().flatten().is_some() && want.1.is_some_and(|v| v.0.is_some()), "{want:?}");
        let prices = |img: &Rgba| {
            let panel = img.crop(0, 120, 280, 380);
            crate::market_ocr::price_cells(&crate::market_ocr::panel_for_ocr(&panel, crate::market_ocr::picked_band(&panel)))
        };
        assert!(prices(&one).len() >= 10, "{:?}", prices(&one));
        // The Buying Items window (inner x 280..560) a fifth of an inner pixel off.
        let big = as_the_game(&one, 4096, 1961, 700..1400, -0.2);
        let t = std::time::Instant::now();
        let verdict = detect(&big);
        let ms = t.elapsed().as_millis();
        let Verdict::Stretched { stretch, misfit, next } = verdict else { panic!("{verdict:?}") };
        assert_eq!((stretch.inner, stretch.outer, stretch.percent()), ((1638, 784), (4096, 1961), 250), "{misfit} {next} ({ms} ms)");
        let cap = |x: u32, y: u32, w: u32, h: u32| Some(big.crop(x as i32, y as i32, w, h));
        let (back, _) = stretch.grab(0, 0, stretch.inner.0, stretch.inner.1, None, cap).unwrap();
        assert_eq!(corner(&back), want);
        assert_eq!(prices(&back), prices(&one));
        // As the readers ask for it: the corner alone.
        let part = stretch.grab(0, 0, 300, 180, None, cap).unwrap().0;
        assert_eq!(corner(&part), want);
        // At 100 % the same picture is told plain.
        assert!(matches!(detect(&fixture("markt_vollbild_klassisch.png")), Verdict::Plain { .. }));
    }

    /// The game's windows alone stretched over a world drawn 1:1: a player's clients of 4096 x
    /// 1961 at 250 % (install 20209f8c, 11.11.2026, real captures; one in the Zero look, one with
    /// the classic Basic Information window). The whole picture fits no width at 1638 (the world's
    /// fine detail) and nothing was read in four days, also by the versions that looked beyond
    /// 200 %. The band of the character's window tells 1638 x 784, and the name reads from the
    /// undone picture: the Zero look's top line with level and name, the Basic Information
    /// window's name. Held, the stretch stays; the pictures at 100 % are still told plain.
    #[test]
    fn the_windows_alone_stretched_at_250_percent_are_found_and_read() {
        crate::skip_without_fixtures!();
        for name in ["uiskalierung_250_fenster_zero.png", "uiskalierung_250_fenster_klassisch.png"] {
            let frame = fixture(name);
            let whole = Part::whole(&frame);
            let alone = best_along(&frame, true, &widths(frame.w), |_| whole.clone()).unwrap();
            assert!(alone.0.abs_diff(1638) > 1 || alone.1 > MAX_MISFIT || alone.2 < alone.1 * APART, "{name}: the whole picture alone {alone:?}");
            let t = std::time::Instant::now();
            let verdict = detect(&frame);
            let ms = t.elapsed().as_millis();
            let Verdict::Stretched { stretch, misfit, next } = verdict else { panic!("{name}: {verdict:?}") };
            assert_eq!((stretch.inner.0, stretch.outer, stretch.percent()), (1638, (4096, 1961), 250), "{name}: {stretch:?} {misfit} {next} ({ms} ms)");
            assert!(stretch.inner.1.abs_diff(784) <= 1, "{name}: {stretch:?}");
            let cap = |x: u32, y: u32, w: u32, h: u32| Some(frame.crop(x as i32, y as i32, w, h));
            if name.contains("zero") {
                let top = stretch.grab(0, 0, 640, 48, None, cap).unwrap().0;
                assert_eq!(crate::names::read_header_exact(&top), Some((39, crate::testdata::real("Sturmlaterne"))), "{name}");
            } else {
                let window = crate::basicinfo::undim(&stretch.grab(0, 0, 300, 180, None, cap).unwrap().0).into_owned();
                assert_eq!(crate::basicinfo::pixel_name(&window, false), Some(Some(crate::testdata::real("Sturmlaterne"))), "{name}");
            }
            assert!(matches!(detect_held(&frame, Some(stretch)), Verdict::Stretched { stretch: s, .. } if s == stretch), "{name}: held");
        }
        for name in ["uiskalierung_100.png", "markt_vollbild_klassisch.png", "markt_vollbild_zero.png"] {
            assert!(matches!(detect(&fixture(name)), Verdict::Plain { .. }), "{name}: {:?}", detect(&fixture(name)));
        }
    }

    /// Helly's clients at 130 % on a 1920 x 1080 window (18.10.2026 01:01 and 01:11), his graphics
    /// card mixing in finer steps than the user's: told as 1476 x 830 from the pixels alone, and
    /// both Basic Information windows read from the undone pictures as they show them.
    #[test]
    fn hellys_clients_at_130_percent_are_found_and_read() {
        crate::skip_without_fixtures!();
        for (name, char_name, level, hp, sp, weight) in [
            ("uiskalierung_130_helly_rogue.png", "heIIyy", 59, (5987, 5987), (648, 648), (2226, 4430)),
            ("uiskalierung_130_helly_assassin.png", "helIyy", 63, (2835, 2835), (240, 240), (517, 6950)),
            ("uiskalierung_130_helly_rogue_2.png", "heIIyy", 59, (5987, 5987), (610, 648), (2457, 4430)),
            ("uiskalierung_130_helly_assassin_2.png", "helIyy", 63, (2830, 2835), (240, 240), (624, 6950)),
        ] {
            let frame = fixture(name);
            let Verdict::Stretched { stretch, .. } = detect(&frame) else { panic!("{name}: {:?}", detect(&frame)) };
            assert_eq!((stretch.inner, stretch.outer), ((1476, 830), (1920, 1080)), "{name}");
            let window = stretch.grab(0, 0, 300, 180, None, |x, y, w, h| Some(frame.crop(x as i32, y as i32, w, h))).unwrap().0;
            let window = crate::basicinfo::undim(&window).into_owned();
            assert_eq!(crate::basicinfo::pixel_name(&window, false), Some(Some(char_name.to_string())), "{name}");
            assert_eq!(crate::basicinfo::pixel_level(&window), Some(Some(level)), "{name}");
            let v = crate::basicinfo::pixel_values(&window).unwrap();
            let pair = |v: Option<crate::vitals::Vital>| v.map(|v| (v.cur, v.max));
            // A value the window's bar hides now and then stays unread; what is read is exact.
            assert!(pair(v.hp).is_none_or(|h| h == hp) && pair(v.sp).is_none_or(|s| s == sp) && v.weight.is_none_or(|w| w == weight), "{name}: {:?}", (pair(v.hp), pair(v.sp), v.weight));
            assert!(v.weight.is_some(), "{name}");
        }
    }

    /// -Sandra- at 130 % in Nordfeld Cave 2F (18.10.2026 11:48, captured while her tracker kept
    /// counting her "nicht im Spiel"): 1476 fits her dark cave best (1.11, 1.13), 1845 nearly as
    /// well (1.45, 1.43), and the whole picture alone tells 100 %; since the band of her Basic
    /// Information window is looked at too (`windows_only`), the picture alone tells 130 %. Held,
    /// the stretch stays as it was, height and graphics card's steps too, and her Basic
    /// Information window reads from it; OnlySage at 117 % the same minute, told with steps of 64
    /// along x after 32 before, keeps the 32 held. Held for another window size or another width,
    /// that one is not kept; a picture at 100 % or a loading screen keeps nothing.
    #[test]
    fn a_held_stretch_stays_while_its_width_fits_best() {
        crate::skip_without_fixtures!();
        let held = Stretch { inner: (1476, 1106), outer: (1920, 1440), steps: (32, 32) };
        for name in ["uiskalierung_130_sandra_hoehle.png", "uiskalierung_130_sandra_hoehle_2.png"] {
            let frame = fixture(name);
            let whole = Part::whole(&frame);
            let alone = best_along(&frame, true, &widths(frame.w), |_| whole.clone()).unwrap();
            assert!(alone.2 < alone.1 * APART, "{name}: the whole picture alone {alone:?}");
            assert!(matches!(detect(&frame), Verdict::Stretched { stretch, .. } if stretch.inner.0 == 1476), "{name}: the band {:?}", detect(&frame));
            let Verdict::Stretched { stretch, misfit, .. } = detect_held(&frame, Some(held)) else { panic!("{name}: {:?}", detect_held(&frame, Some(held))) };
            assert!(stretch == held && misfit < 1.3, "{name}: {stretch:?} {misfit}");
            let wobbled = Stretch { inner: (1476, 1107), steps: (64, 32), ..held };
            assert!(matches!(detect_held(&frame, Some(wobbled)), Verdict::Stretched { stretch, .. } if stretch == wobbled), "{name}");
            let window = held.grab(0, 0, 300, 180, None, |x, y, w, h| Some(frame.crop(x as i32, y as i32, w, h))).unwrap().0;
            let window = crate::basicinfo::undim(&window).into_owned();
            assert_eq!(crate::basicinfo::pixel_name(&window, false), Some(Some(crate::testdata::real("-Bianca-"))), "{name}");
            let other_size = Stretch { inner: (1476, 830), outer: (1920, 1080), ..held };
            let other_width = Stretch { inner: (1640, 1230), ..held };
            for other in [other_size, other_width] {
                assert!(!matches!(detect_held(&frame, Some(other)), Verdict::Stretched { stretch, .. } if stretch == other), "{name}: {other:?}");
            }
        }
        let sage = fixture("uiskalierung_117_stufen.png");
        let Verdict::Stretched { stretch, .. } = detect(&sage) else { panic!("{:?}", detect(&sage)) };
        assert_eq!((stretch.inner, stretch.steps), ((1640, 1230), (64, 32)), "the picture alone");
        let held_117 = Stretch { inner: (1640, 1230), outer: (1920, 1440), steps: (32, 32) };
        assert!(matches!(detect_held(&sage, Some(held_117)), Verdict::Stretched { stretch, .. } if stretch == held_117));
        for name in ["uiskalierung_100.png", "lobby_loading.png"] {
            for h in [held, held_117] {
                assert!(matches!(detect_held(&fixture(name), Some(h)), Verdict::Plain { .. }), "{name}: {h:?}");
            }
        }
    }

    /// Thargod's clients at 145 % (03.11.2026): the kill counter's part undone without measuring a
    /// shift (`grab_unmeasured`), with the shifts the engine measured on the whole picture, shows
    /// the monster bars as the measured undoing does: Helly's rogue at 130 % (18.10.2026) and the
    /// bar of the monster he fights, in the 1280 x 960 around him. Undone with no shift known it
    /// is lost (his world has a shift of its own); stretched from a picture at 100 % (two bars),
    /// it comes back where and as full as it was.
    #[test]
    fn monster_bars_come_back_without_measuring_a_shift() {
        crate::skip_without_fixtures!();
        use crate::mobbars::{find_bars, Pixels};
        let bars = |img: &Rgba| -> Vec<(u32, u32, u32)> {
            find_bars(&Pixels::packed(&img.data, img.w, img.h, false)).iter().map(|b| (b.x as u32, b.y as u32, (b.fill * 100.0).round() as u32)).collect()
        };
        let frame = fixture("uiskalierung_130_helly_rogue.png");
        let Verdict::Stretched { stretch: s, .. } = detect(&frame) else { panic!("{:?}", detect(&frame)) };
        let cap = |x: u32, y: u32, w: u32, h: u32| Some(frame.crop(x as i32, y as i32, w, h));
        let (_, whole) = s.grab(0, 0, s.inner.0, s.inner.1, None, cap).unwrap();
        // As the kill counter takes it.
        let (w, h) = (1280.min(s.inner.0), 960.min(s.inner.1));
        let (x, y) = (((s.inner.0 - w) / 2) as i32, ((s.inner.1 - h) / 2) as i32);
        let (measured, _) = s.grab(x, y, w, h, None, cap).unwrap();
        let want = bars(&measured);
        assert_eq!(want.len(), 1, "{want:?}");
        let got = s.grab_unmeasured(x, y, w, h, Some(&whole), cap).unwrap();
        assert_eq!((got.w, got.h), (w, h));
        assert_eq!(bars(&got), want);
        assert_eq!(bars(&s.grab_unmeasured(x, y, w, h, None, cap).unwrap()), vec![], "no shift known");

        let frame = fixture("mobbars_brutalus.png");
        let (x, y, w, h) = (100, 150, 640, 400);
        let want = bars(&frame.crop(x, y, w, h));
        assert_eq!(want.len(), 2, "{want:?}");
        let (ow, oh) = ((frame.w * 145 + 50) / 100, (frame.h * 145 + 50) / 100);
        let outer = as_the_game(&frame, ow, oh, 0..0, 0.0);
        let s = Stretch { inner: (frame.w, frame.h), outer: (ow, oh), steps: (32, 32) };
        let got = s.grab_unmeasured(x, y, w, h, None, |ox, oy, ow, oh| Some(outer.crop(ox as i32, oy as i32, ow, oh))).unwrap();
        assert_eq!(bars(&got), want);
        assert_ne!(bars(&outer.crop(x, y, w, h)), want, "read as it came");
    }

    /// Helly's real captures at 130 % (18.10.2026) show six monster bars once undone, and the
    /// bar colours' exact buckets found one of them: the undoing leaves the frame at red 13 to 15
    /// for 16. Looked for with slack (`Pixels::tolerant`, as the kill counter does on stretched
    /// windows) all six are found, in the whole picture and in the kill counter's part undone
    /// without measuring. Thargod (Knight 70, 3840 x 2048 at 145 %, 03.11.2026) counted 3 kills
    /// a quarter hour while he fought.
    #[test]
    fn monster_bars_of_real_stretched_captures_are_found() {
        crate::skip_without_fixtures!();
        use crate::mobbars::{find_bars, Pixels};
        let bars = |img: &Rgba, tolerant: bool| -> Vec<(u32, u32)> {
            let p = Pixels::packed(&img.data, img.w, img.h, false);
            find_bars(&if tolerant { p.tolerant() } else { p }).iter().map(|b| (b.x, b.y)).collect()
        };
        let (mut exact, mut slack) = (0, 0);
        for (name, want) in [
            ("uiskalierung_130_helly_assassin.png", vec![(675, 422)]),
            ("uiskalierung_130_helly_assassin_2.png", vec![(662, 411)]),
            ("uiskalierung_130_helly_rogue.png", vec![(494, 442), (428, 481), (489, 514)]),
            ("uiskalierung_130_helly_rogue_2.png", vec![(675, 394)]),
        ] {
            let frame = fixture(name);
            let Verdict::Stretched { stretch: s, .. } = detect(&frame) else { panic!("{name}: {:?}", detect(&frame)) };
            let cap = |x: u32, y: u32, w: u32, h: u32| Some(frame.crop(x as i32, y as i32, w, h));
            let (whole, shifts) = s.grab(0, 0, s.inner.0, s.inner.1, None, cap).unwrap();
            let mut got = bars(&whole, true);
            got.sort_by_key(|b| b.1);
            assert_eq!(got, want, "{name}");
            let (w, h) = (1280.min(s.inner.0), 960.min(s.inner.1));
            let (x, y) = ((s.inner.0 - w) / 2, (s.inner.1 - h) / 2);
            let part = s.grab_unmeasured(x as i32, y as i32, w, h, Some(&shifts), cap).unwrap();
            let mut in_part: Vec<(u32, u32)> = bars(&part, true).iter().map(|b| (b.0 + x, b.1 + y)).collect();
            in_part.sort_by_key(|b| b.1);
            assert_eq!(in_part, want, "{name}: the kill counter's part");
            exact += bars(&whole, false).len();
            slack += got.len();
        }
        assert_eq!((exact, slack), (1, 6), "the exact buckets found one of the six");
    }

    /// The lobby screens are stretched too, with less fine detail: the user's client set to
    /// 130 % at the server choice (inner 1476 wide, nobody had said which client it was), and
    /// OnlyAutoHunt's at 117 % at the character choice.
    #[test]
    fn lobby_screens_tell_the_setting_too() {
        crate::skip_without_fixtures!();
        for (name, width) in [("uiskalierung_130_serverwahl.png", 1476), ("uiskalierung_117_charwahl.png", 1640)] {
            match detect(&fixture(name)) {
                Verdict::Stretched { stretch, .. } => {
                    assert_eq!(stretch.inner.0, width, "{name}");
                    assert!(stretch.inner.1.abs_diff(stretch.inner.0 * 3 / 4) <= 2, "{name}: {stretch:?}");
                }
                other => panic!("{name}: {other:?}"),
            }
        }
    }
}
