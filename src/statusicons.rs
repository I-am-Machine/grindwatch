//! The control states the game shows as icons for the own character: Stun, Frozen, Stone,
//! Sleep, Fear, Silence, Curse, Poison, Deadly Poison, Confusion, Burning. The client draws its
//! status icons in a column at the right edge under the minimap (32 x 32 pixels, 3 apart, a
//! second column to the left when there are many), each with a bright edge all around and a
//! clock sweep over the part of its time that ran out. The pictures are the client's own
//! (`data\texture\effect\bd_stun.tga` and so on, named in `stateiconimginfo.lub`), read from its
//! `data.grf` once; the control states are the ones with a magenta frame.
//!
//! The client draws an icon brighter than its file (white 252 → 255, grey 150 → 209), so cells
//! are compared by the pattern of their brightness (ZNCC over the icon's opaque pixels), not by
//! colour. Measured 3.11.2026 on the real frames there are (1,098 pictures of players' windows:
//! diagnose pictures, loot and map reports, the test pictures): an icon without a sweep scores
//! 0.999 against its file (the EXP manual), with a sweep over part of it 0.85–0.96; Khabib's
//! Stun on 18.10. 0.999, Fiese_Hexe's Stun with the mouse pointer over half of it 0.598; the
//! best any control state scored on a cell of another icon 0.555, and none of those has a
//! magenta frame. The rule below found exactly those two Stuns in all 1,098 pictures.
//!
//! Not told apart, because the client has the same picture for both: Stone and a Genetic's Blood
//! Sucker, Confusion and an Assassin's Cloaking. Blind and Bleeding have no icon in this client.

use crate::imageops::Rgba;
use crate::itemicons::{grf_file, Grf};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A control state, as its icon shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cc {
    Stun,
    Frozen,
    Stone,
    Sleep,
    Fear,
    Silence,
    Curse,
    Confusion,
    DeadlyPoison,
    Poison,
    Burning,
}

impl Cc {
    /// The state's name as the game's state info calls it (English in every client language).
    pub fn name(self) -> &'static str {
        match self {
            Cc::Stun => "Stun",
            Cc::Frozen => "Frozen",
            Cc::Stone => "Stone",
            Cc::Sleep => "Sleep",
            Cc::Fear => "Fear",
            Cc::Silence => "Silence",
            Cc::Curse => "Curse",
            Cc::Confusion => "Confusion",
            Cc::DeadlyPoison => "Deadly Poison",
            Cc::Poison => "Poison",
            Cc::Burning => "Burning",
        }
    }

    /// The character can do nothing while it lasts (no attack, no skill, no potion by hand).
    pub fn helpless(self) -> bool {
        matches!(self, Cc::Stun | Cc::Frozen | Cc::Stone | Cc::Sleep)
    }
}

/// The icon files of the control states in the client's `data.grf` (lower case, as it lists
/// them).
pub const FILES: [(Cc, &str); 11] = [
    (Cc::Stun, "data\\texture\\effect\\bd_stun.tga"),
    (Cc::Frozen, "data\\texture\\effect\\bd_freezing.tga"),
    (Cc::Stone, "data\\texture\\effect\\bd_stonecurse.tga"),
    (Cc::Sleep, "data\\texture\\effect\\bd_sleep.tga"),
    (Cc::Fear, "data\\texture\\effect\\hl_state_fear.tga"),
    (Cc::Silence, "data\\texture\\effect\\hl_silence.tga"),
    (Cc::Curse, "data\\texture\\effect\\hl_curse.tga"),
    (Cc::Confusion, "data\\texture\\effect\\hl_confusion.tga"),
    (Cc::DeadlyPoison, "data\\texture\\effect\\hl_heavypoison.tga"),
    (Cc::Poison, "data\\texture\\effect\\hl_poison.tga"),
    (Cc::Burning, "data\\texture\\effect\\bd_burnning.tga"),
];

/// Icon size in client pixels.
pub const SIZE: u32 = 32;
/// The part of the window the icons are looked for in: this far from the right edge (three
/// columns of icons) up to `RIGHT_GAP` before it, from `TOP` down to `BOTTOM` of the height.
pub const FROM_RIGHT: u32 = 150;
pub const RIGHT_GAP: u32 = 8;
pub const TOP: u32 = 20;
pub const BOTTOM: f64 = 0.8;
/// A pixel of an icon's edge is brighter than this; an icon's top edge has at least `EDGE_MIN`
/// such pixels of its 32, the row above it at most `ABOVE_MAX` (the gap between icons).
const BRIGHT: f32 = 100.0;
const EDGE_MIN: u32 = 26;
const ABOVE_MAX: u32 = 8;
/// Pixels of an icon that count for the comparison: its opaque ones.
const OPAQUE: u8 = 200;
/// Share of the outer two pixel rings that must be magenta (red and blue well over green): the
/// frame of a control state, which no buff has.
const MAGENTA_MIN: f64 = 0.25;
/// A control state: its icon scores at least this, and this much more than the next best one.
const SCORE_MIN: f32 = 0.5;
const MARGIN_MIN: f32 = 0.15;
/// Without the game's pictures (no `data.grf`): looked for again after this.
const RETRY: Duration = Duration::from_secs(300);

/// Where to grab the icons of a window `w` x `h`: (x, y, width, height).
pub fn area(w: u32, h: u32) -> Option<(i32, i32, u32, u32)> {
    let x = w.checked_sub(FROM_RIGHT)?;
    let bottom = (h as f64 * BOTTOM) as u32;
    (bottom > TOP + SIZE).then(|| (x as i32, TOP as i32, FROM_RIGHT - RIGHT_GAP, bottom - TOP))
}

struct Icon {
    cc: Cc,
    /// The opaque pixels (index in the 32 x 32 picture) and their brightness, less its mean and
    /// scaled to length 1.
    at: Vec<u16>,
    pattern: Vec<f32>,
}

/// The control states' icons, ready to compare.
pub struct Icons {
    icons: Vec<Icon>,
}

fn luma(r: u8, g: u8, b: u8) -> f32 {
    0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32
}

/// A TGA picture (uncompressed or run-length packed, 24 or 32 bits) as RGBA, top row first.
pub fn tga(b: &[u8]) -> Option<Rgba> {
    let id_len = *b.first()? as usize;
    let (map_type, kind) = (*b.get(1)?, *b.get(2)?);
    let w = u16::from_le_bytes([*b.get(12)?, *b.get(13)?]) as u32;
    let h = u16::from_le_bytes([*b.get(14)?, *b.get(15)?]) as u32;
    let (bits, desc) = (*b.get(16)?, *b.get(17)?);
    if map_type != 0 || !matches!(kind, 2 | 10) || !matches!(bits, 24 | 32) || w == 0 || h == 0 || w > 1024 || h > 1024 {
        return None;
    }
    let bpp = bits as usize / 8;
    let n = (w * h) as usize;
    let mut px: Vec<[u8; 4]> = Vec::with_capacity(n);
    let mut p = 18 + id_len;
    let one = |p: usize| -> Option<[u8; 4]> {
        let s = b.get(p..p + bpp)?;
        Some([s[2], s[1], s[0], if bpp == 4 { s[3] } else { 255 }])
    };
    while px.len() < n {
        if kind == 2 {
            px.push(one(p)?);
            p += bpp;
            continue;
        }
        let head = *b.get(p)?;
        p += 1;
        let count = (head & 0x7f) as usize + 1;
        if head & 0x80 != 0 {
            let v = one(p)?;
            p += bpp;
            px.extend(std::iter::repeat_n(v, count));
        } else {
            for _ in 0..count {
                px.push(one(p)?);
                p += bpp;
            }
        }
    }
    px.truncate(n);
    let mut out = Rgba::new(w, h);
    // Bit 5 of the descriptor: the first row stored is the top one; otherwise the bottom one.
    let top_first = desc & 0x20 != 0;
    for y in 0..h {
        let src = if top_first { y } else { h - 1 - y };
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            out.data[i..i + 4].copy_from_slice(&px[(src * w + x) as usize]);
        }
    }
    Some(out)
}

impl Icons {
    /// The icons from their pictures; the files missing or of another size are left out.
    pub fn from_pictures(pictures: &[(Cc, Rgba)]) -> Option<Icons> {
        let mut icons = Vec::new();
        for (cc, p) in pictures {
            if p.w != SIZE || p.h != SIZE {
                continue;
            }
            let mut at = Vec::new();
            let mut v = Vec::new();
            for i in 0..(SIZE * SIZE) as usize {
                let c = &p.data[i * 4..i * 4 + 4];
                if c[3] >= OPAQUE {
                    at.push(i as u16);
                    v.push(luma(c[0], c[1], c[2]));
                }
            }
            let mean = v.iter().sum::<f32>() / v.len().max(1) as f32;
            v.iter_mut().for_each(|x| *x -= mean);
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            if at.len() < 64 || norm < 1.0 {
                continue;
            }
            v.iter_mut().for_each(|x| *x /= norm);
            icons.push(Icon { cc: *cc, at, pattern: v });
        }
        (icons.len() >= 2).then_some(Icons { icons })
    }

    /// The icons from the client's `data.grf` at `path`. The file is let go of at once (the
    /// patcher cannot write into it while it is open).
    pub fn load(path: &Path) -> Option<Icons> {
        let mut grf = Grf::open_where(path, &|n: &[u8]| FILES.iter().any(|(_, f)| f.as_bytes() == n))?;
        let pictures: Vec<(Cc, Rgba)> = FILES.iter().filter_map(|(cc, f)| Some((*cc, tga(&grf.read_file(f.as_bytes())?)?))).collect();
        grf.close();
        Icons::from_pictures(&pictures)
    }

    /// The control states whose icons `img` shows (a grab of `area`), each once, most serious
    /// first.
    pub fn read(&self, img: &Rgba) -> Vec<Cc> {
        let (w, h) = (img.w as usize, img.h as usize);
        let s = SIZE as usize;
        if w < s + 2 || h < s + 2 {
            return Vec::new();
        }
        let lum: Vec<f32> = img.data.chunks_exact(4).map(|c| luma(c[0], c[1], c[2])).collect();
        // Bright pixels in [x, x + 32) of each row, from a running sum per row.
        let mut sums = vec![0u32; (w + 1) * h];
        for y in 0..h {
            for x in 0..w {
                sums[y * (w + 1) + x + 1] = sums[y * (w + 1) + x] + (lum[y * w + x] > BRIGHT) as u32;
            }
        }
        let run = |x: usize, y: usize| sums[y * (w + 1) + x + s] - sums[y * (w + 1) + x];
        let mut found = Vec::new();
        let mut tried = std::collections::HashSet::new();
        for y in 1..h {
            for x in 0..=w - s {
                if run(x, y) < EDGE_MIN || run(x, y - 1) > ABOVE_MAX {
                    continue;
                }
                // The edge may be a pixel off where the sweep or something over it darkens it.
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (cx, cy) = (x as i32 + dx, y as i32 + dy);
                        if cx < 0 || cy < 0 || cx as usize + s > w || cy as usize + s > h || !tried.insert((cx, cy)) {
                            continue;
                        }
                        if let Some(cc) = self.cell(img, &lum, cx as usize, cy as usize) {
                            if !found.contains(&cc) {
                                found.push(cc);
                            }
                        }
                    }
                }
            }
        }
        found.sort();
        found
    }

    /// The control state the 32 x 32 cell at (x, y) shows, if it shows one.
    fn cell(&self, img: &Rgba, lum: &[f32], x: usize, y: usize) -> Option<Cc> {
        let (w, s) = (img.w as usize, SIZE as usize);
        let (mut ring, mut magenta) = (0u32, 0u32);
        for yy in 0..s {
            for xx in 0..s {
                if yy >= 2 && yy < s - 2 && xx >= 2 && xx < s - 2 {
                    continue;
                }
                let i = ((y + yy) * w + x + xx) * 4;
                let (r, g, b) = (img.data[i] as i32, img.data[i + 1] as i32, img.data[i + 2] as i32);
                ring += 1;
                magenta += (r > g + 40 && b > g + 30) as u32;
            }
        }
        if (magenta as f64) < MAGENTA_MIN * ring as f64 {
            return None;
        }
        let mut best: Option<(f32, Cc)> = None;
        let mut second = f32::MIN;
        for icon in &self.icons {
            let cell: Vec<f32> = icon.at.iter().map(|&i| lum[(y + i as usize / s) * w + x + i as usize % s]).collect();
            let mean = cell.iter().sum::<f32>() / cell.len() as f32;
            let (mut dot, mut norm) = (0.0f32, 0.0f32);
            for (c, p) in cell.iter().zip(&icon.pattern) {
                dot += (c - mean) * p;
                norm += (c - mean) * (c - mean);
            }
            let score = if norm >= 1.0 { dot / norm.sqrt() } else { 0.0 };
            match best {
                Some((b, _)) if score <= b => second = second.max(score),
                _ => {
                    if let Some((b, _)) = best {
                        second = second.max(b);
                    }
                    best = Some((score, icon.cc));
                }
            }
        }
        let (score, cc) = best?;
        (score >= SCORE_MIN && score - second >= MARGIN_MIN).then_some(cc)
    }
}

enum State {
    Idle,
    Loading,
    Ready(Arc<Icons>),
    Missing(Instant),
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State::Idle))
}

fn load() {
    let icons = grf_file().and_then(|p| Icons::load(&p));
    let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
    *s = match icons {
        Some(i) => State::Ready(Arc::new(i)),
        None => State::Missing(Instant::now()),
    };
}

/// The icons once they are read; the first call starts reading them, in the background. `None`
/// meanwhile and without the game on this PC.
pub fn icons() -> Option<Arc<Icons>> {
    let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
    match &*s {
        State::Ready(i) => Some(i.clone()),
        State::Loading => None,
        State::Missing(t) if t.elapsed() < RETRY => None,
        State::Idle | State::Missing(_) => {
            *s = State::Loading;
            if std::thread::Builder::new().name("grindwatch-statusicons".into()).spawn(load).is_err() {
                *s = State::Missing(Instant::now());
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;
    use crate::skip_without_fixtures;
    use crate::testdata;

    fn game_icons() -> Option<Icons> {
        let grf = testdata::game_grf()?;
        Some(Icons::load(&grf).expect("die Statussymbole aus data.grf"))
    }

    fn read_window(icons: &Icons, frame: &Rgba) -> Vec<Cc> {
        let (x, y, w, h) = area(frame.w, frame.h).expect("Fenster groß genug");
        icons.read(&frame.crop(x, y, w, h))
    }

    #[test]
    fn every_control_state_has_its_picture_in_the_game() {
        let Some(grf) = testdata::game_grf() else { return };
        let mut g = Grf::open_where(&grf, &|n: &[u8]| FILES.iter().any(|(_, f)| f.as_bytes() == n)).expect("data.grf");
        for (cc, f) in FILES {
            let p = tga(&g.read_file(f.as_bytes()).unwrap_or_else(|| panic!("{f} fehlt"))).unwrap_or_else(|| panic!("{f} kein TGA"));
            assert_eq!((p.w, p.h), (SIZE, SIZE), "{cc:?}");
        }
        assert_eq!(game_icons().expect("data.grf").icons.len(), FILES.len());
    }

    /// Khabib_Normagomedov, Nordfeld Cave 2F, 18.10.2026 01:00 (a daily picture of the server
    /// PC's window 6): Stun at the top of the icon column, the EXP manual and buffs under it.
    /// Fiese_Hexe, Northern Cave Luanda, 18.10. 16:32: Stun with the mouse pointer (the "not
    /// here" sign) over half of it and the game's tooltip "Stunned" beside it. Both pictures are
    /// the right 200 pixels of the 1920 x 1440 window.
    #[test]
    fn a_stun_is_read_from_its_icon() {
        skip_without_fixtures!();
        let Some(icons) = game_icons() else { return };
        for f in ["zustand_stun_khabib.png", "zustand_stun_zeiger.png"] {
            let part = load_png_rgba(&testdata::path().join(f)).unwrap();
            // As the engine grabs it from the whole window: the part lies at its right edge.
            let mut frame = Rgba::new(1920, part.h);
            for y in 0..part.h {
                for x in 0..part.w {
                    let i = ((y * frame.w + 1920 - part.w + x) * 4) as usize;
                    frame.data[i..i + 4].copy_from_slice(&part.px(x, y));
                }
            }
            assert_eq!(read_window(&icons, &frame), vec![Cc::Stun], "{f}");
        }
    }

    /// Windows with buff icons in the column (EXP manual, Speed Potion, Blessing, Increase AGI
    /// with their clock sweeps), the market, the classic look: no control state.
    #[test]
    fn buffs_and_other_windows_show_no_control_state() {
        skip_without_fixtures!();
        let Some(icons) = game_icons() else { return };
        let dir = testdata::path();
        let mut looked = 0;
        for f in [
            "jagd_kampflog_basis.png",
            "jagd_hoechststufe_70.png",
            "jagd_hoechststufe_sandra.png",
            "jagd_hoechststufe_skillleiste.png",
            "jagd_autohunt_sograt_1.png",
            "jagd_autohunt_sograt_2.png",
            "jagd_knoepfe_verschoben_zero.png",
            "markt_vollbild_zero.png",
            "markt_vollbild_klassisch.png",
            "markt_vollbild_klassisch_schild.png",
            "markt_vollbild_ankauf.png",
            "diag_zero_minimap_wald.png",
            "diag_klassisch_inventar.png",
        ] {
            let frame = load_png_rgba(&dir.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert_eq!(read_window(&icons, &frame), Vec::<Cc>::new(), "{f}");
            looked += 1;
        }
        assert_eq!(looked, 13);
    }

    /// Without the pictures of the game: the icons painted from their files the way the client
    /// draws them (brighter), one with a pointer-sized dark block over a quarter of it.
    #[test]
    fn painted_icons_are_told_apart() {
        let Some(grf) = testdata::game_grf() else { return };
        let mut g = Grf::open_where(&grf, &|n: &[u8]| FILES.iter().any(|(_, f)| f.as_bytes() == n)).expect("data.grf");
        let pictures: Vec<(Cc, Rgba)> = FILES.iter().map(|(cc, f)| (*cc, tga(&g.read_file(f.as_bytes()).unwrap()).unwrap())).collect();
        let icons = Icons::from_pictures(&pictures).unwrap();
        for (cc, p) in &pictures {
            for covered in [false, true] {
                let mut img = Rgba::new(80, 120);
                // A dark cave floor.
                for c in img.data.chunks_exact_mut(4) {
                    c.copy_from_slice(&[40, 34, 30, 255]);
                }
                for y in 0..SIZE {
                    for x in 0..SIZE {
                        let [r, gg, b, a] = p.px(x, y);
                        let a = a as f32 / 255.0;
                        let paint = |v: u8, bg: f32| ((v as f32 * 1.2).min(255.0) * a + bg * (1.0 - a)) as u8;
                        let i = (((40 + y) * 80 + 30 + x) * 4) as usize;
                        img.data[i..i + 3].copy_from_slice(&[paint(r, 40.0), paint(gg, 34.0), paint(b, 30.0)]);
                        if covered && x >= 16 && y >= 16 && x < 28 && y < 28 {
                            img.data[i..i + 3].copy_from_slice(&[230, 230, 230]);
                        }
                    }
                }
                assert_eq!(icons.read(&img), vec![*cc], "{cc:?} verdeckt: {covered}");
            }
        }
    }
}
