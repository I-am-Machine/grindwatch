//! The map by its minimap, from the game's own minimap pictures. The client draws the minimap
//! from `data\texture\유저인터페이스\map\<map>.bmp` in its `data.grf`, so the picture of every map
//! is on the player's PC already; the channel copies of a map (`moc_f01_a`) are drawn with the
//! picture of their map through the client's `data\resnametable.txt`. Where the name box under
//! the minimap is not there (the classic look) and the minimap was never learnt next to its name
//! (`minimap::MapBook`), the minimap is compared with these pictures.
//!
//! The comparison: the minimap on screen and every picture come down to 32 x 32 cells of
//! brightness, and the two are correlated over the cells of the picture that show map (not the
//! magenta the client leaves transparent, through which the game shows). The game draws the
//! minimap half transparent over the scene, which brightens or darkens all cells together; the
//! correlation does not mind. A map is named when its picture correlates well with the minimap
//! and clearly better than the best picture of every other map.
//!
//! Several fields share one name in the box ("Prontera Field" is each of prt_fild00 to
//! prt_fild11), but each has its own picture: `field` tells which one the minimap shows.
//!
//! Nothing of the game is shipped: the pictures are read from the player's own `data.grf` once,
//! in the background, and kept reduced to their cells in `minimap-bilder.json` next to the other
//! data, to be read again only when the GRF changes.

use crate::imageops::Rgba;
use crate::itemicons::{self, Grf, Icon, MAP_DIR};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Cells per side of a picture and of the minimap.
pub const CELLS: usize = 32;
const N: usize = CELLS * CELLS;
/// The minimap on screen is this big (`minimap::SIDE`).
const SIDE: u32 = 128;
/// A picture names the map only when it correlates at least this much with the minimap (the
/// right picture reaches 0.8 to 0.98 on real screens) ...
pub const MIN_MATCH: f32 = 0.75;
/// ... and beats the best picture of every other map by this much (other maps stay below 0.77).
pub const MIN_LEAD: f32 = 0.10;
/// Cells a picture must have of its map (the rest shows the game) to be compared at all.
const MIN_CELLS: usize = 300;
/// Pictures smaller than this are no minimaps (a few icons lie in the same folder).
const MIN_PICTURE: u32 = 64;
/// The biggest picture read (the usual one is 512 x 512).
const MAX_PICTURE: u32 = 1024;
pub const CACHE_FILE: &str = "minimap-bilder.json";
/// Goes up when the cells, the names or the file change: an older file is then read again from
/// the GRF. 2: one map under two English names named (`mapnames::place`). 3: whether a map of
/// the game is drawn with a picture (`Picture::used`).
const CACHE_VERSION: u32 = 3;
/// Pictures this alike are one picture: the copies of a map under other codes (prt_mk and
/// prt_mk_g1, sp_d04_a to sp_d04_z). The fields of one name are at most 0.73 alike (Sograt
/// Desert's moc_fild17 and moc_fild18; the Prontera fields 0.54).
const TWINS: f32 = 0.95;
/// A picture of another map this much closer than the best field: the minimap shows that map.
const OTHER_MAP: f32 = 0.05;
/// Without a GRF (no game found yet) the next look for one waits this long.
const RETRY: Duration = Duration::from_secs(60);

/// One minimap picture of the client, reduced to its cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// The map code of the picture ("moc_fild13").
    pub code: String,
    /// The name the client shows for the maps drawn with it, when it is one name.
    pub map: Option<String>,
    /// A map of the game (`mapnames::codes`) is drawn with it. A picture without (cmd_fild18: the
    /// GRF holds Comodo fields RO Zero does not have) is never the minimap of the map a character
    /// is on.
    pub used: bool,
    /// Brightness per cell.
    gray: Vec<u8>,
    /// Whether the cell shows map (not the game behind the minimap).
    shown: Vec<bool>,
}

/// Which of the fields of one name the minimap shows (`Bank::field`).
#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    /// The name is one map, or its maps all look the same: nothing to tell.
    One,
    /// This field, by its code ("prt_fild08").
    Is(String),
    /// Several fields, and the minimap does not say which (covered, zoomed, not found).
    Open,
}

/// The pictures of one `data.grf`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bank {
    /// Which GRF they came from (path, size, change time), see `read_bank`.
    pub key: String,
    pub pictures: Vec<Picture>,
}

/// A cell of the minimap on screen that something drawn over it hides (`cells`).
pub const COVERED: u8 = 255;
/// Pixels of a 4 x 4 cell this white or whiter that make it hidden: the game draws the stores'
/// signs over the minimap, white boards with dark letters ("Pupa Cards*NEW...", 17.10.2026); the
/// minimap itself is drawn half transparent and never so white (15 of 1024 cells on clean
/// pictures of the market, its icons; 397 under two signs).
const SIGN_WHITE: u8 = 240;
const SIGN_PIXELS: u32 = 6;

/// The minimap square at `at` (128 px) as cells: the mean brightness of each 4 x 4 px, or
/// `COVERED` where a sign lies over it (the brightness of the others at most 254).
pub fn cells(frame: &Rgba, at: (u32, u32)) -> Option<Vec<u8>> {
    if at.0 + SIDE > frame.w || at.1 + SIDE > frame.h {
        return None;
    }
    let per = SIDE as usize / CELLS;
    let mut out = vec![0u8; N];
    for cy in 0..CELLS {
        for cx in 0..CELLS {
            let (mut sum, mut white) = (0u32, 0u32);
            for y in 0..per {
                for x in 0..per {
                    let p = frame.px(at.0 + (cx * per + x) as u32, at.1 + (cy * per + y) as u32);
                    sum += (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3;
                    white += (p[0].min(p[1]).min(p[2]) >= SIGN_WHITE) as u32;
                }
            }
            out[cy * CELLS + cx] = if white >= SIGN_PIXELS { COVERED } else { ((sum / (per * per) as u32) as u8).min(COVERED - 1) };
        }
    }
    Some(out)
}

/// A picture of the client reduced to its cells: each cell the mean brightness of its pixels
/// that are map, shown when at least half of them are.
fn picture(code: &str, map: Option<String>, icon: &Icon) -> Option<Picture> {
    if icon.w < MIN_PICTURE || icon.h < MIN_PICTURE {
        return None;
    }
    let (w, h) = (icon.w as usize, icon.h as usize);
    let mut gray = vec![0u8; N];
    let mut shown = vec![false; N];
    for cy in 0..CELLS {
        for cx in 0..CELLS {
            let (x0, x1) = (cx * w / CELLS, (cx + 1) * w / CELLS);
            let (y0, y1) = (cy * h / CELLS, (cy + 1) * h / CELLS);
            let (mut sum, mut seen, mut all) = (0u64, 0u64, 0u64);
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = &icon.rgba[(y * w + x) * 4..(y * w + x) * 4 + 4];
                    all += 1;
                    if p[3] != 0 {
                        seen += 1;
                        sum += (p[0] as u64 + p[1] as u64 + p[2] as u64) / 3;
                    }
                }
            }
            if seen > 0 {
                gray[cy * CELLS + cx] = (sum / seen) as u8;
            }
            shown[cy * CELLS + cx] = all > 0 && seen * 2 >= all;
        }
    }
    Some(Picture { code: code.to_string(), map, used: true, gray, shown })
}

/// How much the minimap looks like the picture over the cells that show map: the correlation of
/// their brightness, -1 to 1, unmoved by the minimap being brighter or darker as a whole. `None`
/// for a picture with too little map, or when one of the two is flat.
pub fn correlation(p: &Picture, live: &[u8]) -> Option<f32> {
    if live.len() != N {
        return None;
    }
    // Cells of the picture's map that no sign hides on screen.
    let used = |i: usize| p.shown[i] && live[i] != COVERED;
    let n = (0..N).filter(|&i| used(i)).count();
    if n < MIN_CELLS {
        return None;
    }
    let (mut sa, mut sb) = (0f64, 0f64);
    for i in 0..N {
        if used(i) {
            sa += p.gray[i] as f64;
            sb += live[i] as f64;
        }
    }
    let (ma, mb) = (sa / n as f64, sb / n as f64);
    let (mut sab, mut saa, mut sbb) = (0f64, 0f64, 0f64);
    for i in 0..N {
        if used(i) {
            let (a, b) = (p.gray[i] as f64 - ma, live[i] as f64 - mb);
            sab += a * b;
            saa += a * a;
            sbb += b * b;
        }
    }
    let d = (saa * sbb).sqrt();
    (d > 0.0).then(|| (sab / d) as f32)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|v| format!("{:02x}", v)).collect()
}

fn unhex(h: &str) -> Option<Vec<u8>> {
    (0..h.len() / 2).map(|i| u8::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok()).collect()
}

/// The file: cells as hex, the shown cells packed eight to a byte.
#[derive(Serialize, Deserialize, Default)]
struct Stored {
    version: u32,
    key: String,
    pictures: Vec<StoredPicture>,
}

#[derive(Serialize, Deserialize, Default)]
struct StoredPicture {
    code: String,
    map: Option<String>,
    #[serde(default)]
    used: bool,
    gray: String,
    shown: String,
}

impl Picture {
    fn stored(&self) -> StoredPicture {
        let mut bits = vec![0u8; N / 8];
        for (i, s) in self.shown.iter().enumerate() {
            if *s {
                bits[i / 8] |= 1 << (i % 8);
            }
        }
        StoredPicture { code: self.code.clone(), map: self.map.clone(), used: self.used, gray: hex(&self.gray), shown: hex(&bits) }
    }

    fn from_stored(s: &StoredPicture) -> Option<Picture> {
        let gray = unhex(&s.gray).filter(|g| g.len() == N)?;
        let bits = unhex(&s.shown).filter(|b| b.len() == N / 8)?;
        let shown = (0..N).map(|i| bits[i / 8] & (1 << (i % 8)) != 0).collect();
        Some(Picture { code: s.code.clone(), map: s.map.clone(), used: s.used, gray, shown })
    }
}

impl Bank {
    /// Every minimap picture of the GRF, with the name of its map where the client's map table
    /// (`mapnames::codes`) names one map for it: the map's own picture, or its map's through the
    /// alias table (`moc_f01_a.rsw` -> `moc_fild01.rsw`). A picture of no named map, or of
    /// several, still takes part in the comparison and answers no name; one of no map of the
    /// game at all is marked (`Picture::used`).
    pub fn build(grf: &mut Grf) -> Bank {
        let alias: HashMap<String, String> = grf
            .aliases()
            .map(|t| {
                String::from_utf8_lossy(&t)
                    .lines()
                    .filter_map(|l| {
                        let mut f = l.split('#').map(str::trim).filter(|s| !s.is_empty());
                        Some((f.next()?.to_lowercase(), f.next()?.to_lowercase()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let codes: Vec<String> = grf
            .files_under(MAP_DIR)
            .into_iter()
            .filter_map(|n| Some(String::from_utf8_lossy(n.strip_suffix(b".bmp")?.get(MAP_DIR.len()..)?).into_owned()))
            .collect();
        let has: HashSet<&str> = codes.iter().map(String::as_str).collect();
        let mut names: HashMap<String, BTreeSet<String>> = HashMap::new();
        for (code, name) in crate::mapnames::codes() {
            let code = code.to_lowercase();
            let own = has.contains(code.as_str()).then(|| code.clone());
            let drawn = own.or_else(|| alias.get(&format!("{code}.rsw")).and_then(|b| b.strip_suffix(".rsw")).filter(|b| has.contains(b)).map(str::to_string));
            if let Some(p) = drawn {
                names.entry(p).or_default().insert(name.to_string());
            }
        }
        let mut pictures = Vec::new();
        for code in &codes {
            let mut file = MAP_DIR.to_vec();
            file.extend_from_slice(code.as_bytes());
            file.extend_from_slice(b".bmp");
            let Some(icon) = grf.read_file(&file).and_then(|b| itemicons::bmp_up_to(&b, MAX_PICTURE)) else { continue };
            // One map under two English names is one map (`mapnames::place`): beach_dun3 is East
            // Cave Mao, its channel copies bea_d03_a to _z Eastern Cave Mao. Counted as two, the
            // classic look (no name box) never named Comodo's caves.
            let places: BTreeSet<&str> = names.get(code).into_iter().flatten().map(|n| crate::mapnames::place(n).unwrap_or(n.as_str())).collect();
            let map = places.first().filter(|_| places.len() == 1).map(|n| n.to_string());
            if let Some(p) = picture(code, map, &icon) {
                pictures.push(Picture { used: names.contains_key(code.as_str()), ..p });
            }
        }
        pictures.sort_by(|a, b| a.code.cmp(&b.code));
        Bank { key: String::new(), pictures }
    }

    /// The pictures by how much the minimap (`cells`) looks like them, best first.
    pub fn ranked(&self, live: &[u8]) -> Vec<(f32, usize)> {
        let mut v: Vec<(f32, usize)> = self.pictures.iter().enumerate().filter_map(|(i, p)| correlation(p, live).map(|c| (c, i))).collect();
        v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        v
    }

    /// The map whose picture the minimap (`cells`) is, when one is close and no other map's is.
    /// The best picture drawn again under other codes counts as one picture with their names
    /// (`drawn_name`).
    pub fn name(&self, live: &[u8]) -> Option<&str> {
        let ranked = self.ranked(live);
        let (best, i) = *ranked.first()?;
        let drawn: Vec<usize> = ranked.iter().take_while(|(s, _)| best - s < MIN_LEAD).map(|&(_, j)| j).filter(|&j| j == i || self.twins(i, j)).collect();
        let map = self.drawn_name(&drawn)?;
        let other = ranked.iter().find(|(_, j)| !drawn.contains(j) && self.pictures[*j].map.as_deref() != Some(map)).map_or(-1.0, |(s, _)| *s);
        (best >= MIN_MATCH && best - other >= MIN_LEAD).then_some(map)
    }

    /// The name of one picture drawn under several codes (`drawn`): their one name, or the town
    /// among them when all the others are fields. The client draws event fields on a town's
    /// picture: Lutie Plaza (ztw_evt03, a Christmas field with Christmas Porings) is Prontera
    /// Market Street's picture pixel for pixel, and without the name box (the classic look) the
    /// market stayed unnamed and every store row read there waited in vain (17.10.2026). The
    /// town stands always, the event field only during its event. Two towns, or a picture of
    /// several names, name nothing. A picture no map of the game is drawn with (`used`) is no
    /// other name: Sograt Desert's moc_fild18 has a twin of a Comodo field RO Zero does not have
    /// (cmd_fild18), and Thargod hunting there in the classic look (04.11.2026) had no map.
    fn drawn_name(&self, drawn: &[usize]) -> Option<&str> {
        let names: BTreeSet<&str> = drawn.iter().filter(|&&j| self.pictures[j].used).map(|&j| self.pictures[j].map.as_deref()).collect::<Option<_>>()?;
        if names.len() == 1 {
            return names.into_iter().next();
        }
        let towns: Vec<&str> = names.iter().copied().filter(|n| crate::mapnames::is_town(n)).collect();
        match towns.as_slice() {
            [town] if names.iter().all(|n| n == town || crate::mapnames::kind(n) == "field") => Some(town),
            _ => None,
        }
    }

    /// The map of the minimap at `at` in `frame`.
    pub fn lookup(&self, frame: &Rgba, at: (u32, u32)) -> Option<&str> {
        self.name(&cells(frame, at)?)
    }

    /// Whether picture `b` is picture `a` again (another code drawn the same).
    fn twins(&self, a: usize, b: usize) -> bool {
        // A white cell of a picture is no sign over it (`COVERED` is for the screen).
        let other: Vec<u8> = self.pictures[b].gray.iter().map(|v| (*v).min(COVERED - 1)).collect();
        correlation(&self.pictures[a], &other).is_some_and(|c| c >= TWINS)
    }

    /// The pictures of the maps the client names `name` by their own code, those that can be
    /// compared at all.
    fn of_name(&self, name: &str) -> Vec<usize> {
        (0..self.pictures.len())
            .filter(|&i| {
                let p = &self.pictures[i];
                crate::mapnames::name_of_code(&p.code.to_lowercase()) == Some(name) && p.shown.iter().filter(|s| **s).count() >= MIN_CELLS
            })
            .collect()
    }

    /// Whether the maps named `name` (the English name, "Prontera Field") look different:
    /// several fields under one name.
    pub fn several(&self, name: &str) -> bool {
        self.differ(&self.of_name(name))
    }

    fn differ(&self, pictures: &[usize]) -> bool {
        pictures.iter().any(|&a| pictures.iter().any(|&b| !self.twins(a, b)))
    }

    /// Which of the fields named `name` the minimap (`cells`) shows. The name is known (from the
    /// box, or the minimap named it), so only its fields compete: the one whose picture it is,
    /// close and clearly ahead of the others, with no other code drawn the same. Maps of other
    /// names built on a field's picture (Summer Festival Grounds on Geffen Field's gef_fild01,
    /// 0.88 alike) stay out, unless their picture fits clearly better: then the minimap shows
    /// another map (right after a warp it may still show the one left).
    pub fn field(&self, live: &[u8], name: &str) -> Field {
        let fields = self.of_name(name);
        if !self.differ(&fields) {
            return Field::One;
        }
        let mut ranked: Vec<(f32, usize)> = fields.iter().filter_map(|&i| correlation(&self.pictures[i], live).map(|c| (c, i))).collect();
        ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let Some(&(best, i)) = ranked.first() else { return Field::Open };
        if best < MIN_MATCH {
            return Field::Open;
        }
        let next = ranked.get(1).copied();
        if next.is_some_and(|(_, j)| self.twins(i, j)) || best - next.map_or(-1.0, |(s, _)| s) < MIN_LEAD {
            return Field::Open;
        }
        if self.ranked(live).first().is_some_and(|&(s, j)| !fields.contains(&j) && s >= best + OTHER_MAP) {
            return Field::Open;
        }
        Field::Is(self.pictures[i].code.to_lowercase())
    }

    pub fn load(path: &Path) -> Option<Bank> {
        let s: Stored = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        if s.version != CACHE_VERSION {
            return None;
        }
        Some(Bank { key: s.key, pictures: s.pictures.iter().filter_map(Picture::from_stored).collect() })
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let s = Stored { version: CACHE_VERSION, key: self.key.clone(), pictures: self.pictures.iter().map(Picture::stored).collect() };
        crate::config::save_json(path, &s)
    }
}

// ---------------------------------------------------------------------------------------
// The pictures of the player's client, read once in the background

enum State {
    Idle,
    Loading,
    Ready(Arc<Bank>),
    /// No GRF, or nothing in it: looked for again after `RETRY`.
    Missing(Instant),
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State::Idle))
}

pub fn cache_path() -> PathBuf {
    crate::config::data_dir().join(CACHE_FILE)
}

/// The pictures of the player's client: from the file when it is of this GRF (path, size, change
/// time and the file's version), else from the GRF, and then into the file.
pub fn read_bank() -> Option<Bank> {
    let grf = itemicons::grf_file()?;
    let meta = std::fs::metadata(&grf).ok()?;
    let changed = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let key = format!("{} {} {} v{}", grf.display(), meta.len(), changed, CACHE_VERSION);
    let path = cache_path();
    if let Some(b) = Bank::load(&path).filter(|b| b.key == key && !b.pictures.is_empty()) {
        return Some(b);
    }
    let mut g = Grf::open(&grf)?;
    let mut bank = Bank::build(&mut g);
    if bank.pictures.is_empty() {
        return None;
    }
    bank.key = key;
    let _ = bank.save(&path);
    Some(bank)
}

fn load() {
    let bank = read_bank();
    let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
    *s = match bank {
        Some(b) => State::Ready(Arc::new(b)),
        None => State::Missing(Instant::now()),
    };
}

/// The pictures, once they are read.
pub fn bank() -> Option<Arc<Bank>> {
    match &*state().lock().unwrap_or_else(|e| e.into_inner()) {
        State::Ready(b) => Some(b.clone()),
        _ => None,
    }
}

/// The pictures once they are read; the first call starts reading them, in the background.
fn current() -> Option<Arc<Bank>> {
    let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
    match &*s {
        State::Ready(b) => Some(b.clone()),
        State::Loading => None,
        State::Missing(t) if t.elapsed() < RETRY => None,
        State::Idle | State::Missing(_) => {
            *s = State::Loading;
            // Every minimap of data.grf after a game patch: below the game clients (`throttle`).
            if std::thread::Builder::new()
                .name("grindwatch-minimaps".into())
                .spawn(|| {
                    let _below = crate::throttle::background();
                    load()
                })
                .is_err()
            {
                *s = State::Missing(Instant::now());
            }
            None
        }
    }
}

/// The map of the minimap at `at` in `frame` by the client's pictures. `None` while they are
/// still being read (the first call starts reading them, in the background), without a game on
/// this PC, and when no picture fits.
pub fn lookup(frame: &Rgba, at: (u32, u32)) -> Option<String> {
    current()?.lookup(frame, at).map(str::to_string)
}

/// Which of the fields named `name` the minimap at `at` in `frame` shows (where the client
/// draws it when not found, `minimap::usual_place`). `Field::One` while the pictures are still
/// being read and without a game on this PC: then the name is all there is.
pub fn field(frame: &Rgba, at: Option<(u32, u32)>, name: &str) -> Field {
    let Some(bank) = current() else { return Field::One };
    if !bank.several(name) {
        return Field::One;
    }
    match at.or_else(|| crate::minimap::usual_place(frame)).and_then(|at| cells(frame, at)) {
        Some(live) => bank.field(&live, name),
        None => Field::Open,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of the map `map`, or of no map of the game at all.
    fn flat(code: &str, map: Option<&str>, gray: Vec<u8>) -> Picture {
        Picture { code: code.into(), map: map.map(str::to_string), used: map.is_some(), gray, shown: vec![true; N] }
    }

    /// A picture several maps of other names are drawn with.
    fn shared(code: &str, gray: Vec<u8>) -> Picture {
        Picture { used: true, ..flat(code, None, gray) }
    }

    /// A pattern, drawn darker and half transparent, is still the pattern; its negative is not.
    #[test]
    fn correlation_minds_no_brightness() {
        let pattern: Vec<u8> = (0..N).map(|i| ((i * 7) % 200) as u8).collect();
        let p = flat("a", Some("A"), pattern.clone());
        let live: Vec<u8> = pattern.iter().map(|v| v / 2 + 60).collect();
        assert!(correlation(&p, &live).unwrap() > 0.99);
        let negative: Vec<u8> = pattern.iter().map(|v| 200 - v).collect();
        assert!(correlation(&p, &negative).unwrap() < -0.99);
        assert_eq!(correlation(&p, &vec![77; N]), None, "a flat minimap says nothing");
        let mut little = p.clone();
        little.shown = vec![false; N];
        assert_eq!(correlation(&little, &live), None, "a picture without map says nothing");
        // Named only when the best picture is good, of one map, and clearly ahead.
        let noise: Vec<u8> = (0..N).map(|i| ((i * 37 + 11) % 251) as u8).collect();
        let faint: Vec<u8> = pattern.iter().map(|v| v / 3).collect();
        let bank = Bank { key: String::new(), pictures: vec![p.clone(), flat("b", Some("B"), noise.clone()), shared("c", faint.clone())] };
        assert_eq!(bank.name(&live), None, "a picture of several maps is as close");
        // A picture no map of the game is drawn with is none of them (cmd_fild18 beside Sograt
        // Desert's moc_fild18, 04.11.2026).
        let bank = Bank { key: String::new(), pictures: vec![p.clone(), flat("b", Some("B"), noise.clone()), flat("c", None, faint)] };
        assert_eq!(bank.name(&live), Some("A"), "a picture of no map of the game is as close");
        let bank = Bank { key: String::new(), pictures: vec![p, flat("b", Some("B"), noise)] };
        assert_eq!(bank.name(&live), Some("A"));
        assert_eq!(bank.name(&vec![77; N]), None);
    }

    /// With the game installed and the test pictures: every fixture's minimap is its map's
    /// picture, and the map is named; the file keeps the pictures as they are.
    #[test]
    fn pictures_of_the_client_name_the_fixtures() {
        crate::skip_without_fixtures!();
        let Some(path) = crate::testdata::game_grf() else { return };
        let mut g = Grf::open(&path).expect("data.grf lesbar");
        let bank = Bank::build(&mut g);
        assert!(bank.pictures.len() > 500, "{}", bank.pictures.len());
        let named = bank.pictures.iter().filter(|p| p.map.is_some()).count();
        assert!(named > 150, "{named}");
        let moc = bank.pictures.iter().find(|p| p.code == "moc_fild13").expect("moc_fild13");
        assert_eq!(moc.map.as_deref(), Some("Sograt Desert"), "named through moc_f13_a and its kin");
        let cases = [
            ("minimap_classic_northern", "Northern Cave Luanda", "beach_dun2"),
            ("minimap_zero_northern", "Northern Cave Luanda", "beach_dun2"),
            ("minimap_zero_sograt", "Sograt Desert", "moc_fild13"),
            ("minimap_zero_nordfeld_a", "Nordfeld Cave 2F", "nrd_dun02"),
            ("minimap_zero_nordfeld_b", "Nordfeld Cave 2F", "nrd_dun02"),
            // Map reports of two players in the classic look (19.10. a03cd7cf, 17.10. d1aa89c6):
            // from Comodo into its west cave, no map read. One map under two English names
            // (`mapnames::place`), named only since 23.10.2026.
            ("minimap_classic_karu_a", "Western Cave Karu", "beach_dun"),
            ("minimap_classic_karu_b", "Western Cave Karu", "beach_dun"),
        ];
        for (file, map, code) in cases {
            let f = crate::imageops::load_png_rgba(&crate::testdata::path().join(format!("{file}.png"))).unwrap();
            let at = crate::minimap::locate(&f).unwrap_or_else(|| panic!("{file}"));
            let live = cells(&f, at).unwrap();
            let ranked = bank.ranked(&live);
            let top: Vec<(String, f32)> = ranked.iter().take(3).map(|(s, i)| (bank.pictures[*i].code.clone(), *s)).collect();
            assert_eq!(top[0].0, code, "{file}: {top:?}");
            assert!(top[0].1 >= MIN_MATCH, "{file}: {top:?}");
            assert_eq!(bank.lookup(&f, at), Some(map), "{file}: {top:?}");
        }
        assert_eq!(bank.lookup(&Rgba::new(300, 300), (10, 10)), None, "nothing on screen");
        // The field of the shared name, and nothing to tell for a name of one map.
        let sograt = crate::imageops::load_png_rgba(&crate::testdata::path().join("minimap_zero_sograt.png")).unwrap();
        let live = cells(&sograt, crate::minimap::find(&sograt).unwrap()).unwrap();
        assert_eq!(bank.field(&live, "Sograt Desert"), Field::Is("moc_fild13".into()));
        assert_eq!(bank.field(&live, "Nordfeld Cave 2F"), Field::One);
        let dir = std::env::temp_dir().join(format!("grindwatch-maptex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(CACHE_FILE);
        bank.save(&file).unwrap();
        assert_eq!(Bank::load(&file).unwrap(), bank);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The picture as the client draws it as the minimap: 128 px, half transparent over the
    /// game (a texture of its own), the game alone where the picture is transparent.
    fn drawn(icon: &Icon) -> Rgba {
        let mut f = Rgba::new(SIDE, SIDE);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let game = (40 + (x * 7 + y * 13) % 90) as u32;
                let (sx, sy) = ((x * icon.w / SIDE) as usize, (y * icon.h / SIDE) as usize);
                let p = &icon.rgba[(sy * icon.w as usize + sx) * 4..][..4];
                let i = ((y * SIDE + x) * 4) as usize;
                for c in 0..3 {
                    f.data[i + c] = if p[3] == 0 { game as u8 } else { ((p[c] as u32 * 3 + game * 2) / 5) as u8 };
                }
                f.data[i + 3] = 255;
            }
        }
        f
    }

    /// With the game installed: every field of a name several fields share is told apart from
    /// its siblings by its minimap, and names whose maps all look the same tell nothing.
    #[test]
    fn fields_of_one_name_are_told_apart() {
        let Some(path) = crate::testdata::game_grf() else { return };
        let mut g = Grf::open(&path).expect("data.grf lesbar");
        let bank = Bank::build(&mut g);
        let (mut told, mut missed) = (Vec::new(), Vec::new());
        for name in ["Prontera Field", "Geffen Field", "Sograt Desert", "Payon Forest", "Mt. Mjolnir North Side", "Mt. Mjolnir South Side", "Kokomo Beach"] {
            assert!(bank.several(name), "{name}");
            for i in bank.of_name(name) {
                let p = &bank.pictures[i];
                let mut file = MAP_DIR.to_vec();
                file.extend_from_slice(p.code.as_bytes());
                file.extend_from_slice(b".bmp");
                let icon = g.read_file(&file).and_then(|b| itemicons::bmp_up_to(&b, MAX_PICTURE)).unwrap();
                let live = cells(&drawn(&icon), (0, 0)).unwrap();
                let top: Vec<String> = bank.ranked(&live).iter().take(3).map(|(s, j)| format!("{}={s:.3}", bank.pictures[*j].code)).collect();
                if bank.field(&live, name) == Field::Is(p.code.to_lowercase()) {
                    told.push(p.code.clone());
                } else {
                    missed.push(format!("{name} {}: {top:?}", p.code));
                }
            }
        }
        assert!(missed.is_empty(), "{missed:#?}");
        assert_eq!(told.iter().filter(|c| c.starts_with("prt_fild")).count(), 12, "{told:?}");
        for one in ["Prontera Market Street", "Payon Cave 1F", "Nordfeld Cave 2F", "Prontera"] {
            assert!(!bank.several(one), "{one}");
        }
    }

    /// With the game installed: a picture the client draws for maps of several names. The
    /// market's picture is Lutie Plaza's too (a Christmas field), and the market is named by it,
    /// drawn as the client draws it; pictures shared by two towns name nothing.
    #[test]
    fn a_town_drawn_again_for_an_event_field_is_the_town() {
        let Some(path) = crate::testdata::game_grf() else { return };
        let mut g = Grf::open(&path).expect("data.grf lesbar");
        let bank = Bank::build(&mut g);
        let mut shared = Vec::new();
        for i in 0..bank.pictures.len() {
            let drawn: Vec<usize> = (0..bank.pictures.len()).filter(|&j| j == i || bank.twins(i, j)).collect();
            let names: BTreeSet<Option<&str>> = drawn.iter().map(|&j| bank.pictures[j].map.as_deref()).collect();
            if names.len() > 1 && drawn[0] == i {
                let codes: Vec<&str> = drawn.iter().map(|&j| bank.pictures[j].code.as_str()).collect();
                shared.push(format!("{codes:?} {names:?} -> {:?}", bank.drawn_name(&drawn)));
            }
        }
        println!("{}", shared.join("\n"));
        let mut file = MAP_DIR.to_vec();
        file.extend_from_slice(b"prt_mk.bmp");
        let icon = g.read_file(&file).and_then(|b| itemicons::bmp_up_to(&b, MAX_PICTURE)).unwrap();
        let live = cells(&drawn(&icon), (0, 0)).unwrap();
        assert_eq!(bank.name(&live), Some("Prontera Market Street"), "{shared:#?}");
    }

    /// With the game installed: the pictures of Comodo's caves and Prontera's sewer carry their
    /// map's name, and the caves, as the classic look draws their minimaps (no name box there),
    /// are named. Each picture is drawn for the original code and its channel copies, which the
    /// English client names otherwise (beach_dun3 East Cave Mao, bea_d03_a to _z Eastern Cave
    /// Mao); counted as two maps they named nothing, and Helly's chars hunted Comodo's east cave
    /// without a map (23.10.2026).
    #[test]
    fn one_map_under_two_english_names_is_named() {
        let Some(path) = crate::testdata::game_grf() else { return };
        let mut g = Grf::open(&path).expect("data.grf lesbar");
        let bank = Bank::build(&mut g);
        for (code, map) in [("beach_dun3", "East Cave Mao"), ("beach_dun", "Western Cave Karu"), ("prt_sewb1", "Sewer Tunnel 1F"), ("prt_sewb4", "Sewer Tunnel 4F")] {
            let p = bank.pictures.iter().find(|p| p.code == code).unwrap_or_else(|| panic!("{code}"));
            assert_eq!(p.map.as_deref(), Some(map), "{code}");
        }
        // The caves drawn as their minimap. (Not the sewer: drawn by `drawn` its picture matches
        // no picture, not even its own; and no capture of it exists.)
        for (code, map) in [("beach_dun3", "East Cave Mao"), ("beach_dun", "Western Cave Karu"), ("beach_dun2", "Northern Cave Luanda")] {
            let mut file = MAP_DIR.to_vec();
            file.extend_from_slice(format!("{code}.bmp").as_bytes());
            let icon = g.read_file(&file).and_then(|b| itemicons::bmp_up_to(&b, MAX_PICTURE)).unwrap();
            let live = cells(&drawn(&icon), (0, 0)).unwrap();
            let top: Vec<String> = bank.ranked(&live).iter().take(3).map(|(s, j)| format!("{}={s:.3}", bank.pictures[*j].code)).collect();
            assert_eq!(bank.name(&live), Some(map), "{code}: {top:?}");
        }
        // Maps of other names on one picture stay unnamed: the guild dungeon's 2F on its 1F's.
        let p = bank.pictures.iter().find(|p| p.code == "gld_dun01").expect("gld_dun01");
        assert_eq!(p.map, None);
        assert!(p.used, "a map of the game is drawn with it");
    }

    /// With the game installed: Sograt Desert's moc_fild18 has a twin in data.grf no map of RO
    /// Zero is drawn with (cmd_fild18, a Comodo field the game does not have). Thargod hunting
    /// there in the classic look (04.11.2026, his minimap 0.986 like moc_fild18 and 0.973 like
    /// cmd_fild18) had no map, so none of his hunting there counted. The minimap as the classic
    /// look draws it is Sograt Desert now.
    #[test]
    fn a_twin_of_no_map_of_the_game_names_nothing_away() {
        let Some(path) = crate::testdata::game_grf() else { return };
        let mut g = Grf::open(&path).expect("data.grf lesbar");
        let bank = Bank::build(&mut g);
        let twin = bank.pictures.iter().find(|p| p.code == "cmd_fild18").expect("cmd_fild18");
        assert!(!twin.used && twin.map.is_none(), "no map of the game is drawn with it");
        let own = bank.pictures.iter().find(|p| p.code == "moc_fild18").expect("moc_fild18");
        assert!(own.used && own.map.as_deref() == Some("Sograt Desert"));
        let mut file = MAP_DIR.to_vec();
        file.extend_from_slice(b"moc_fild18.bmp");
        let icon = g.read_file(&file).and_then(|b| itemicons::bmp_up_to(&b, MAX_PICTURE)).unwrap();
        let live = cells(&drawn(&icon), (0, 0)).unwrap();
        let top: Vec<String> = bank.ranked(&live).iter().take(3).map(|(s, j)| format!("{}={s:.3}", bank.pictures[*j].code)).collect();
        assert_eq!(bank.name(&live), Some("Sograt Desert"), "{top:?}");
    }

    /// With the game installed: the market as the classic look shows it (Mafioso, 17.10.2026),
    /// without a name box and with the magnifier under the minimap lost on the paving in a and b,
    /// is Prontera Market Street. Before, every store row read there waited for a map in vain.
    #[test]
    fn the_market_in_the_classic_look_is_named() {
        crate::skip_without_fixtures!();
        let Some(path) = crate::testdata::game_grf() else { return };
        let mut g = Grf::open(&path).expect("data.grf lesbar");
        let bank = Bank::build(&mut g);
        for (file, found) in [("minimap_classic_market_a", false), ("minimap_classic_market_b", false), ("minimap_classic_market_c", true)] {
            let f = crate::imageops::load_png_rgba(&crate::testdata::path().join(format!("{file}.png"))).unwrap();
            assert_eq!(crate::minimap::find(&f).is_some(), found, "{file}");
            let at = crate::minimap::locate(&f).unwrap_or_else(|| panic!("{file}: keine Minimap"));
            assert_eq!(at, (f.w - 144, 16), "{file}");
            assert_eq!(bank.lookup(&f, at), Some("Prontera Market Street"), "{file}");
        }
        // d (Mafioso's market report 12:55, right after a restart): neither the magnifier nor the
        // coordinates ("149  157" on the light paving) read, the minimap is not located. Where the
        // client draws it, its picture names the market (as `engine::by_minimap_at` asks it); the
        // lobby's pictures name nothing there.
        let load = |file: &str| crate::imageops::load_png_rgba(&crate::testdata::path().join(format!("{file}.png"))).unwrap();
        let d = load("minimap_classic_market_d");
        assert_eq!(crate::minimap::locate(&d), None);
        assert_eq!(bank.lookup(&d, crate::minimap::usual_place(&d).unwrap()), Some("Prontera Market Street"));
        for file in ["lobby_loading", "lobby_title"] {
            let f = load(file);
            assert_eq!(bank.lookup(&f, crate::minimap::usual_place(&f).unwrap()), None, "{file}");
        }
        // e (Mafioso's market report 15:19, after the restart for 1.3.154): a store's sign lies
        // over the top left of the minimap. Counted with the rest it took the market to 0.72, and
        // the store rows waited 18 minutes for the map; without the cells under it 0.85.
        let e = load("minimap_classic_market_e");
        let at = crate::minimap::locate(&e).expect("e: Minimap");
        let live = cells(&e, at).unwrap();
        let top = bank.ranked(&live).first().map_or(0.0, |r| r.0);
        let hidden = live.iter().filter(|v| **v == COVERED).count();
        assert_eq!(bank.name(&live), Some("Prontera Market Street"), "e: {top}, {hidden} Zellen verdeckt");
        assert!(top >= 0.80 && hidden >= 100, "e: {top}, {hidden} Zellen verdeckt");
    }
}
