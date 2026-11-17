//! Item pictures, read from the game client of the player: the icon of an item lies in the
//! client's `data.grf` (`data\texture\유저인터페이스\item\<resource>.bmp`), its resource name comes
//! from `assets/roz_item_icons.tsv` (made from the client's item tables by
//! `tools/item_icons.py`). No picture is shipped with the tracker; it only reads the file the game
//! has on this PC, and nothing of the game is changed.
//!
//! Most entries of the GRF are scrambled with the GRF's own DES variant (as in rAthena's
//! `grfio.c`), undone here before they are unpacked.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

const MAP: &str = include_str!("../assets/roz_item_icons.tsv");
/// "data\texture\유저인터페이스\item\" as the GRF stores it (cp949, lower case).
const ICON_DIR: &[u8] = b"data\\texture\\\xc0\xaf\xc0\xfa\xc0\xce\xc5\xcd\xc6\xe4\xc0\xcc\xbd\xba\\item\\";
/// "data\texture\유저인터페이스\map\", the minimap pictures (see `maptex`), the same way.
pub const MAP_DIR: &[u8] = b"data\\texture\\\xc0\xaf\xc0\xfa\xc0\xce\xc5\xcd\xc6\xe4\xc0\xcc\xbd\xba\\map\\";
/// The client's table of maps drawn with another map's files (`maptex`).
const ALIASES: &[u8] = b"data\\resnametable.txt";
/// "data\sprite\몬스터\", the monsters' sprites and animations (`sprite`), the same way.
pub const MONSTER_DIR: &[u8] = b"data\\sprite\\\xb8\xf3\xbd\xba\xc5\xcd\\";
/// Where RO Zero Global installs itself.
const DEFAULT_DIR: &str = r"C:\Gravity\RagnarokZero";

/// An icon: RGBA, the client's magenta made transparent.
#[derive(Clone, Debug, PartialEq)]
pub struct Icon {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

// ---------------------------------------------------------------------------------------
// GRF

#[derive(Clone, Copy, Debug)]
struct Entry {
    packed: u32,
    aligned: u32,
    size: u32,
    flags: u8,
    offset: u64,
}

/// The pictures of one `data.grf` (item icons, minimaps) and the alias table: their entries, by
/// lower-case file name.
pub struct Grf {
    path: PathBuf,
    /// Open from the table's read until `close` (opened again by the next read).
    file: Option<std::fs::File>,
    /// Size and change time of the file this table is of: the game's patcher writes into it.
    stamp: Option<(u64, SystemTime)>,
    entries: HashMap<Vec<u8>, Entry>,
}

const HEADER: u64 = 46;

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn inflate(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    flate2::read::ZlibDecoder::new(data).take(size as u64 + 1).read_to_end(&mut out).ok()?;
    (out.len() == size).then_some(out)
}

impl Grf {
    /// Reads the file table (versions 0x200 and 0x300) and keeps the item icons, the minimap
    /// pictures and the alias table of it.
    pub fn open(path: &Path) -> Option<Grf> {
        Grf::open_where(path, &|lower: &[u8]| ((lower.starts_with(ICON_DIR) || lower.starts_with(MAP_DIR)) && lower.ends_with(b".bmp")) || lower == ALIASES)
    }

    /// Reads the file table and keeps the packed files whose lower-case name `keep` takes (the
    /// monster sprites for `sprite`).
    pub fn open_where(path: &Path, keep: &dyn Fn(&[u8]) -> bool) -> Option<Grf> {
        let stamp = stamp(path);
        let mut file = std::fs::File::open(path).ok()?;
        let mut head = [0u8; HEADER as usize];
        file.read_exact(&mut head).ok()?;
        if !head.starts_with(b"Master of Magic") && !head.starts_with(b"Event Horizon") {
            return None;
        }
        let version = u32_at(&head, 42)?;
        let table_at = match version {
            0x300 => u64_at(&head, 30)?,
            0x200 => u32_at(&head, 30)? as u64,
            _ => return None,
        };
        file.seek(SeekFrom::Start(HEADER + table_at + if version == 0x300 { 4 } else { 0 })).ok()?;
        let mut sizes = [0u8; 8];
        file.read_exact(&mut sizes).ok()?;
        let (packed, size) = (u32_at(&sizes, 0)? as usize, u32_at(&sizes, 4)? as usize);
        if packed > 512 << 20 || size > 1 << 30 {
            return None;
        }
        let mut raw = vec![0u8; packed];
        file.read_exact(&mut raw).ok()?;
        let table = inflate(&raw, size)?;
        let rest = if version == 0x300 { 21 } else { 17 };
        let mut entries = HashMap::new();
        let mut p = 0;
        while p < table.len() {
            let end = p + table[p..].iter().position(|b| *b == 0)?;
            let name = &table[p..end];
            let f = end + 1;
            let entry = Entry {
                packed: u32_at(&table, f)?,
                aligned: u32_at(&table, f + 4)?,
                size: u32_at(&table, f + 8)?,
                flags: *table.get(f + 12)?,
                offset: if version == 0x300 { u64_at(&table, f + 13)? } else { u32_at(&table, f + 13)? as u64 },
            };
            p = f + rest;
            let lower: Vec<u8> = name.iter().map(|b| b.to_ascii_lowercase()).collect();
            if entry.flags & 1 == 1 && keep(&lower) {
                entries.insert(lower, entry);
            }
        }
        Some(Grf { path: path.to_path_buf(), file: Some(file), stamp, entries })
    }

    /// Lets go of the file. The game's patcher writes into data.grf only while no other program
    /// has it open (it says "failed to write" otherwise), so a GRF kept for later reads closes it
    /// after each (`Store`).
    pub fn close(&mut self) {
        self.file = None;
    }

    /// Opens the file again after `close`; false while that fails (the patcher holds it).
    pub fn reopen(&mut self) -> bool {
        if self.file.is_none() {
            self.file = std::fs::File::open(&self.path).ok();
        }
        self.file.is_some()
    }

    /// Whether the file is still the one this table was read from: after a patch its packed
    /// files lie elsewhere. Without a stamp from the table's read nothing tells.
    pub fn current(&self) -> bool {
        self.stamp.is_none() || stamp(&self.path) == self.stamp
    }

    /// The file `name` (lower case, as `ICON_DIR` + resource + ".bmp"), unscrambled and unpacked.
    pub fn read_file(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let e = *self.entries.get(name)?;
        if e.aligned > 16 << 20 || e.size > 16 << 20 {
            return None;
        }
        if !self.reopen() {
            return None;
        }
        let file = self.file.as_mut()?;
        file.seek(SeekFrom::Start(HEADER + e.offset)).ok()?;
        let mut raw = vec![0u8; e.aligned as usize];
        file.read_exact(&mut raw).ok()?;
        des::decode(&mut raw, e.flags, e.packed);
        inflate(raw.get(..e.packed as usize)?, e.size as usize)
    }

    /// The icon of a resource name given as hex of its cp949 bytes (see `roz_item_icons.tsv`).
    pub fn icon(&mut self, resource_hex: &str) -> Option<Icon> {
        let mut name = ICON_DIR.to_vec();
        name.extend(hex(resource_hex)?);
        name.extend_from_slice(b".bmp");
        bmp(&self.read_file(&name)?)
    }

    /// The alias table, `data\resnametable.txt`.
    pub fn aliases(&mut self) -> Option<Vec<u8>> {
        self.read_file(ALIASES)
    }

    /// The names of the files kept under `dir` (`MAP_DIR`), in no order.
    pub fn files_under(&self, dir: &[u8]) -> Vec<Vec<u8>> {
        self.entries.keys().filter(|n| n.starts_with(dir)).cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn hex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0).then_some(())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// The GRF's DES: one round of DES with a fixed key schedule folded into the S-boxes, applied to
/// the first 20 blocks and then to every `cycle`-th block, every 7th block in between shuffled.
mod des {
    const MASK: [u8; 8] = [0x80, 0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x01];
    const IP: [u8; 64] = [
        58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6, 64, 56, 48, 40, 32, 24, 16, 8, 57, 49, 41, 33, 25, 17, 9, 1, 59,
        51, 43, 35, 27, 19, 11, 3, 61, 53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31, 23, 15, 7,
    ];
    const FP: [u8; 64] = [
        40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31, 38, 6, 46, 14, 54, 22, 62, 30, 37, 5, 45, 13, 53, 21, 61, 29, 36, 4, 44, 12, 52, 20, 60, 28,
        35, 3, 43, 11, 51, 19, 59, 27, 34, 2, 42, 10, 50, 18, 58, 26, 33, 1, 41, 9, 49, 17, 57, 25,
    ];
    const TP: [u8; 32] = [16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19, 13, 30, 6, 22, 11, 4, 25];
    const S: [[u8; 64]; 4] = [
        [
            0xef, 0x03, 0x41, 0xfd, 0xd8, 0x74, 0x1e, 0x47, 0x26, 0xef, 0xfb, 0x22, 0xb3, 0xd8, 0x84, 0x1e, 0x39, 0xac, 0xa7, 0x60, 0x62, 0xc1, 0xcd, 0xba, 0x5c,
            0x96, 0x90, 0x59, 0x05, 0x3b, 0x7a, 0x85, 0x40, 0xfd, 0x1e, 0xc8, 0xe7, 0x8a, 0x8b, 0x21, 0xda, 0x43, 0x64, 0x9f, 0x2d, 0x14, 0xb1, 0x72, 0xf5, 0x5b,
            0xc8, 0xb6, 0x9c, 0x37, 0x76, 0xec, 0x39, 0xa0, 0xa3, 0x05, 0x52, 0x6e, 0x0f, 0xd9,
        ],
        [
            0xa7, 0xdd, 0x0d, 0x78, 0x9e, 0x0b, 0xe3, 0x95, 0x60, 0x36, 0x36, 0x4f, 0xf9, 0x60, 0x5a, 0xa3, 0x11, 0x24, 0xd2, 0x87, 0xc8, 0x52, 0x75, 0xec, 0xbb,
            0xc1, 0x4c, 0xba, 0x24, 0xfe, 0x8f, 0x19, 0xda, 0x13, 0x66, 0xaf, 0x49, 0xd0, 0x90, 0x06, 0x8c, 0x6a, 0xfb, 0x91, 0x37, 0x8d, 0x0d, 0x78, 0xbf, 0x49,
            0x11, 0xf4, 0x23, 0xe5, 0xce, 0x3b, 0x55, 0xbc, 0xa2, 0x57, 0xe8, 0x22, 0x74, 0xce,
        ],
        [
            0x2c, 0xea, 0xc1, 0xbf, 0x4a, 0x24, 0x1f, 0xc2, 0x79, 0x47, 0xa2, 0x7c, 0xb6, 0xd9, 0x68, 0x15, 0x80, 0x56, 0x5d, 0x01, 0x33, 0xfd, 0xf4, 0xae, 0xde,
            0x30, 0x07, 0x9b, 0xe5, 0x83, 0x9b, 0x68, 0x49, 0xb4, 0x2e, 0x83, 0x1f, 0xc2, 0xb5, 0x7c, 0xa2, 0x19, 0xd8, 0xe5, 0x7c, 0x2f, 0x83, 0xda, 0xf7, 0x6b,
            0x90, 0xfe, 0xc4, 0x01, 0x5a, 0x97, 0x61, 0xa6, 0x3d, 0x40, 0x0b, 0x58, 0xe6, 0x3d,
        ],
        [
            0x4d, 0xd1, 0xb2, 0x0f, 0x28, 0xbd, 0xe4, 0x78, 0xf6, 0x4a, 0x0f, 0x93, 0x8b, 0x17, 0xd1, 0xa4, 0x3a, 0xec, 0xc9, 0x35, 0x93, 0x56, 0x7e, 0xcb, 0x55,
            0x20, 0xa0, 0xfe, 0x6c, 0x89, 0x17, 0x62, 0x17, 0x62, 0x4b, 0xb1, 0xb4, 0xde, 0xd1, 0x87, 0xc9, 0x14, 0x3c, 0x4a, 0x7e, 0xa8, 0xe2, 0x7d, 0xa0, 0x9f,
            0xf6, 0x5c, 0x6a, 0x09, 0x8d, 0xf0, 0x0f, 0xe3, 0x53, 0x25, 0x95, 0x36, 0x28, 0xcb,
        ],
    ];

    fn permute(b: &[u8; 8], table: &[u8; 64]) -> [u8; 8] {
        let mut t = [0u8; 8];
        for (i, &j) in table.iter().enumerate() {
            let j = (j - 1) as usize;
            if b[(j >> 3) & 7] & MASK[j & 7] != 0 {
                t[(i >> 3) & 7] |= MASK[i & 7];
            }
        }
        t
    }

    fn round(b: &mut [u8; 8]) {
        let s = *b;
        let e = [
            ((s[7] << 5) | (s[4] >> 3)) & 0x3f,
            ((s[4] << 1) | (s[5] >> 7)) & 0x3f,
            ((s[4] << 5) | (s[5] >> 3)) & 0x3f,
            ((s[5] << 1) | (s[6] >> 7)) & 0x3f,
            ((s[5] << 5) | (s[6] >> 3)) & 0x3f,
            ((s[6] << 1) | (s[7] >> 7)) & 0x3f,
            ((s[6] << 5) | (s[7] >> 3)) & 0x3f,
            ((s[7] << 1) | (s[4] >> 7)) & 0x3f,
        ];
        let mut sb = [0u8; 4];
        for i in 0..4 {
            sb[i] = (S[i][e[i * 2] as usize] & 0xf0) | (S[i][e[i * 2 + 1] as usize] & 0x0f);
        }
        let mut tp = [0u8; 4];
        for (i, &j) in TP.iter().enumerate() {
            let j = (j - 1) as usize;
            if sb[j >> 3] & MASK[j & 7] != 0 {
                tp[i >> 3] |= MASK[i & 7];
            }
        }
        for k in 0..4 {
            b[k] ^= tp[k];
        }
    }

    fn block(b: &mut [u8]) {
        let mut x: [u8; 8] = b[..8].try_into().unwrap();
        x = permute(&x, &IP);
        round(&mut x);
        x = permute(&x, &FP);
        b[..8].copy_from_slice(&x);
    }

    fn substitute(v: u8) -> u8 {
        match v {
            0x00 => 0x2b,
            0x2b => 0x00,
            0x6c => 0x80,
            0x01 => 0x68,
            0x68 => 0x01,
            0x48 => 0x77,
            0x60 => 0xff,
            0x77 => 0x48,
            0xb9 => 0xc0,
            0xc0 => 0xb9,
            0xfe => 0xeb,
            0xeb => 0xfe,
            0x80 => 0x6c,
            0xff => 0x60,
            v => v,
        }
    }

    fn shuffle(b: &mut [u8]) {
        let s: [u8; 8] = b[..8].try_into().unwrap();
        b[..8].copy_from_slice(&[s[3], s[4], s[6], s[0], s[1], s[2], s[5], substitute(s[7])]);
    }

    /// Undoes the scrambling of an entry with these flags (2: mixed, 4: header only) whose packed
    /// size is `packed`.
    pub fn decode(buf: &mut [u8], flags: u8, packed: u32) {
        let blocks = buf.len() / 8;
        if flags & 2 != 0 {
            let mut digits = 1;
            let mut i = 10u64;
            while i <= packed as u64 {
                digits += 1;
                i *= 10;
            }
            let cycle = if digits < 3 {
                1
            } else if digits < 5 {
                digits + 1
            } else if digits < 7 {
                digits + 9
            } else {
                digits + 15
            };
            for i in 0..blocks.min(20) {
                block(&mut buf[i * 8..]);
            }
            let mut j: i64 = -1;
            for i in 20..blocks {
                if i % cycle == 0 {
                    block(&mut buf[i * 8..]);
                    continue;
                }
                j += 1;
                if j % 7 == 0 && j != 0 {
                    shuffle(&mut buf[i * 8..]);
                }
            }
        } else if flags & 4 != 0 {
            for i in 0..blocks.min(20) {
                block(&mut buf[i * 8..]);
            }
        }
    }
}

/// A Windows bitmap of the client (8 bit with palette or 24 bit, bottom-up or top-down); pure
/// magenta is the client's transparency. An icon: at most 256 px a side.
pub fn bmp(b: &[u8]) -> Option<Icon> {
    bmp_up_to(b, 256)
}

/// `bmp` for pictures up to `max` px a side (the minimaps are 512).
pub fn bmp_up_to(b: &[u8], max: u32) -> Option<Icon> {
    if !b.starts_with(b"BM") {
        return None;
    }
    let data_at = u32_at(b, 10)? as usize;
    let info = u32_at(b, 14)? as usize;
    let w = i32::from_le_bytes(b.get(18..22)?.try_into().ok()?);
    let h = i32::from_le_bytes(b.get(22..26)?.try_into().ok()?);
    let bpp = u16::from_le_bytes(b.get(28..30)?.try_into().ok()?);
    let compression = u32_at(b, 30)?;
    if compression != 0 || w <= 0 || w > max as i32 || h == 0 || h.unsigned_abs() > max {
        return None;
    }
    let (w, top_down, h) = (w as usize, h < 0, h.unsigned_abs() as usize);
    let stride = (w * bpp as usize).div_ceil(32) * 4;
    let palette: Vec<[u8; 3]> = if bpp == 8 {
        let used = u32_at(b, 46).filter(|n| (1..=256).contains(n)).unwrap_or(256) as usize;
        (0..used).filter_map(|i| b.get(14 + info + i * 4..14 + info + i * 4 + 3).map(|p| [p[2], p[1], p[0]])).collect()
    } else {
        Vec::new()
    };
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let row = data_at + (if top_down { y } else { h - 1 - y }) * stride;
        for x in 0..w {
            let px = match bpp {
                8 => *palette.get(*b.get(row + x)? as usize)?,
                24 => {
                    let p = b.get(row + x * 3..row + x * 3 + 3)?;
                    [p[2], p[1], p[0]]
                }
                _ => return None,
            };
            let magenta = px[0] >= 0xf8 && px[1] <= 0x08 && px[2] >= 0xf8;
            let o = (y * w + x) * 4;
            rgba[o..o + 4].copy_from_slice(&[px[0], px[1], px[2], if magenta { 0 } else { 255 }]);
        }
    }
    Some(Icon { w: w as u32, h: h as u32, rgba })
}

// ---------------------------------------------------------------------------------------
// The icons for the window

/// Item name (lower case) -> resource hex.
fn resources() -> &'static HashMap<String, &'static str> {
    static MAP_CELL: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    MAP_CELL.get_or_init(|| MAP.lines().filter_map(|l| l.split_once('\t')).map(|(n, r)| (n.to_lowercase(), r.trim())).collect())
}

/// Whether an icon of this item is known (refine in front and cards aside).
pub fn known(item: &str) -> bool {
    resources().contains_key(&key(item))
}

fn key(item: &str) -> String {
    crate::market::split_refine(item).1.trim().to_lowercase()
}

/// How long icons wait while the game's patcher holds data.grf (it writes into it).
const HELD_RETRY: Duration = Duration::from_secs(10);

struct Store {
    /// The GRF tried (None: none found yet), and the folder a game window runs from.
    grf: Option<Option<Grf>>,
    game_dir: Option<PathBuf>,
    icons: HashMap<String, Option<Arc<Icon>>>,
    wanted: Vec<String>,
    busy: bool,
    /// The GRF's file could not be opened (the patcher holds it): nothing is read before this.
    held_until: Option<Instant>,
}

fn store() -> &'static Mutex<Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Store { grf: None, game_dir: None, icons: HashMap::new(), wanted: Vec::new(), busy: false, held_until: None }))
}

/// The client's GRF, its table read (a moment for a big GRF, so outside the lock): `Ok(None)`
/// without one on this PC, `Err` while its file is there but can't be opened (the patcher holds
/// it while it writes into it).
fn open_grf(game_dir: Option<&Path>) -> Result<Option<Grf>, ()> {
    let Some(path) = grf_path(game_dir) else { return Ok(None) };
    if std::fs::File::open(&path).is_err() {
        return Err(());
    }
    Ok(Grf::open(&path))
}

impl Store {
    fn held(&self) -> bool {
        self.held_until.is_some_and(|t| Instant::now() < t)
    }

    /// Forgets a GRF the patcher has changed since its table was read: the table is read again,
    /// and icons the old one did not have are looked for again.
    fn drop_patched(&mut self) {
        if matches!(&self.grf, Some(Some(g)) if !g.current()) {
            self.grf = None;
            self.icons.retain(|_, icon| icon.is_some());
        }
    }

    /// Takes the GRF opened outside the lock (`open_grf`) unless another thread was quicker.
    fn take(&mut self, opened: Option<Result<Option<Grf>, ()>>) {
        match opened {
            Some(Ok(g)) if self.grf.is_none() => self.grf = Some(g),
            Some(Err(())) => self.held_until = Some(Instant::now() + HELD_RETRY),
            _ => {}
        }
    }

    /// Reads the icons of `keys` and closes the file again. Without a GRF nothing is cached (a
    /// game folder found later still gives the icon), nor while the file can't be opened.
    fn read(&mut self, keys: Vec<String>) {
        let Some(Some(g)) = &mut self.grf else { return };
        if !g.reopen() {
            self.held_until = Some(Instant::now() + HELD_RETRY);
            return;
        }
        for k in keys {
            let icon = resources().get(&k).and_then(|res| g.icon(res)).map(Arc::new);
            self.icons.insert(k, icon);
        }
        g.close();
    }
}

/// The folder of the game client (from a game window's program), where `data.grf` lies.
pub fn set_game_dir(dir: &Path) {
    let mut s = store().lock().unwrap_or_else(|e| e.into_inner());
    if s.game_dir.as_deref() != Some(dir) && dir.join("data.grf").is_file() {
        s.game_dir = Some(dir.to_path_buf());
        // A GRF not found before may be there now.
        if matches!(s.grf, Some(None)) {
            s.grf = None;
        }
    }
}

/// The folder of the program behind a game window, for `set_game_dir` (once per window).
#[cfg(windows)]
pub fn hint_window(id: isize) {
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    static SEEN: OnceLock<Mutex<std::collections::HashSet<isize>>> = OnceLock::new();
    if !SEEN.get_or_init(Default::default).lock().map(|mut s| s.insert(id)).unwrap_or(false) {
        return;
    }
    let exe = unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(HWND(id as *mut _), Some(&mut pid));
        if pid == 0 {
            return;
        }
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return };
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        if r.is_err() {
            return;
        }
        PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]))
    };
    if let Some(dir) = exe.parent() {
        set_game_dir(dir);
    }
}

#[cfg(not(windows))]
pub fn hint_window(_id: isize) {}

/// The folders the game client may be in, best first: the one `GRINDWATCH_GRF` points into, the
/// one a game window runs from, where RO Zero Global installs itself. Not checked: for readers
/// of other files of the client (`itemdesc`), who look for their own file in each.
pub fn game_dirs() -> Vec<PathBuf> {
    let window = store().lock().unwrap_or_else(|e| e.into_inner()).game_dir.clone();
    let env = std::env::var_os("GRINDWATCH_GRF").and_then(|p| PathBuf::from(p).parent().map(Path::to_path_buf));
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in [env, window, Some(PathBuf::from(DEFAULT_DIR))].into_iter().flatten() {
        if !d.as_os_str().is_empty() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    dirs
}

fn grf_path(game_dir: Option<&Path>) -> Option<PathBuf> {
    let candidates = [std::env::var_os("GRINDWATCH_GRF").map(PathBuf::from), game_dir.map(|d| d.join("data.grf")), Some(Path::new(DEFAULT_DIR).join("data.grf"))];
    candidates.into_iter().flatten().find(|p| p.is_file())
}

/// The client's `data.grf` on this PC, if there is one (see `game_dirs`), for other readers of
/// it (`maptex`).
pub fn grf_file() -> Option<PathBuf> {
    let dir = store().lock().unwrap_or_else(|e| e.into_inner()).game_dir.clone();
    grf_path(dir.as_deref())
}

/// The icon of an item when it is read already; otherwise it is read in the background (the
/// window asks again on its next frame). `None` also for items without a known icon.
pub fn get(item: &str) -> Option<Arc<Icon>> {
    let k = key(item);
    if !resources().contains_key(&k) {
        return None;
    }
    let mut s = store().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = s.icons.get(&k) {
        return found.clone();
    }
    // No game found on this PC: nothing to read until a game window shows where it is (nor
    // while the patcher holds the file).
    if matches!(s.grf, Some(None)) || s.held() {
        return None;
    }
    if !s.wanted.contains(&k) {
        s.wanted.push(k);
    }
    if !s.busy {
        s.busy = true;
        let _ = std::thread::Builder::new().name("grindwatch-icons".into()).spawn(load_wanted);
    }
    None
}

/// The icon of an item, read from the client's `data.grf` in the calling thread when it is not
/// read yet (the GRF's table once, a moment): for readers that need it at once, as the Shop
/// Search's rows do; the window asks [`get`]. `None` without the client on this PC and for items
/// without a known icon.
pub fn get_now(item: &str) -> Option<Arc<Icon>> {
    let k = key(item);
    if !resources().contains_key(&k) {
        return None;
    }
    let (game_dir, open) = {
        let mut s = store().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = s.icons.get(&k) {
            return found.clone();
        }
        if matches!(s.grf, Some(None)) || s.held() {
            return None;
        }
        s.drop_patched();
        (s.game_dir.clone(), s.grf.is_none())
    };
    // The table is read outside the lock, as in `load_wanted`.
    let opened = if open { Some(open_grf(game_dir.as_deref())) } else { None };
    let mut s = store().lock().unwrap_or_else(|e| e.into_inner());
    s.take(opened);
    s.read(vec![k.clone()]);
    s.icons.get(&k).cloned().flatten()
}

/// A colour channel as the client draws its textures on the screen: in 16-bit colour, 5 bits a
/// channel, the top three repeated below them ((206, 204, 224) of an icon's bitmap drawn as
/// (206, 206, 231)). Measured on the item pictures of the Shop Search in 10 captures: every pixel
/// of every icon so, none as the bitmap has it.
pub fn drawn(c: u8) -> u8 {
    (c >> 3) << 3 | (c >> 5)
}

/// Whether icons are still being read (the window repaints a moment later).
pub fn pending() -> bool {
    store().lock().map(|s| s.busy).unwrap_or(false)
}

fn load_wanted() {
    loop {
        let (names, grf_tried, game_dir) = {
            let mut s = store().lock().unwrap_or_else(|e| e.into_inner());
            if s.wanted.is_empty() || s.held() {
                s.busy = false;
                s.wanted.clear();
                return;
            }
            s.drop_patched();
            (std::mem::take(&mut s.wanted), s.grf.is_some(), s.game_dir.clone())
        };
        // The table is read once, outside the lock (a moment for a big GRF).
        let opened = if grf_tried { None } else { Some(open_grf(game_dir.as_deref())) };
        let mut s = store().lock().unwrap_or_else(|e| e.into_inner());
        s.take(opened);
        s.read(names);
        if matches!(s.grf, Some(None)) {
            s.busy = false;
            s.wanted.clear();
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x2 24-bit bitmap, bottom-up: magenta and red below, green and blue above.
    fn two_by_two() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"BM");
        b.extend_from_slice(&(54u32 + 16).to_le_bytes());
        b.extend_from_slice(&[0; 4]);
        b.extend_from_slice(&54u32.to_le_bytes());
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&2i32.to_le_bytes());
        b.extend_from_slice(&2i32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(&[0; 24]);
        b.extend_from_slice(&[255, 0, 255, 0, 0, 255, 0, 0]);
        b.extend_from_slice(&[0, 255, 0, 255, 0, 0, 0, 0]);
        b
    }

    #[test]
    fn bitmaps_of_the_client() {
        let icon = bmp(&two_by_two()).unwrap();
        assert_eq!((icon.w, icon.h), (2, 2));
        assert_eq!(&icon.rgba[0..4], &[0, 255, 0, 255]);
        assert_eq!(&icon.rgba[4..8], &[0, 0, 255, 255]);
        assert_eq!(icon.rgba[8 + 3], 0, "magenta is transparent");
        assert_eq!(&icon.rgba[12..16], &[255, 0, 0, 255]);
    }

    #[test]
    fn colours_as_the_client_draws_them() {
        assert_eq!([206, 204, 224].map(drawn), [206, 206, 231]);
        assert_eq!([175, 167, 193].map(drawn), [173, 165, 198]);
        assert_eq!([0, 255, 141].map(drawn), [0, 255, 140]);
    }

    /// With the game installed: an icon read at once, in the calling thread.
    #[test]
    fn an_icon_read_at_once() {
        if grf_path(None).is_none() {
            return;
        }
        let icon = get_now("+9 Subjugation Team's Ring").expect("the ring's icon");
        assert_eq!((icon.w, icon.h), (24, 24));
        assert_eq!(icon.rgba.chunks(4).filter(|p| p[3] > 0).count(), 136);
        assert_eq!(get_now("Kein Item"), None);
    }

    #[test]
    fn names_with_refine_and_case() {
        assert!(known("Jellopy"));
        assert!(known("+9 gakkung bow"));
        assert!(!known("Kein Item"));
    }

    /// With the game installed: every icon of the table comes out of the real data.grf.
    #[test]
    fn icons_from_the_installed_client() {
        let Some(path) = grf_path(None) else { return };
        let mut g = Grf::open(&path).expect("data.grf lesbar");
        assert!(g.len() > 5000, "{}", g.len());
        let mut ok = 0;
        for (name, res) in resources() {
            let icon = g.icon(res).unwrap_or_else(|| panic!("kein Icon für {}", name));
            assert!(icon.w >= 16 && icon.h >= 16);
            ok += 1;
        }
        assert!(ok > 3000, "{}", ok);
    }

    /// A GRF as the client's (version 0x200), with the icons of these items, unscrambled.
    fn small_grf(path: &Path, items: &[&str]) {
        use std::io::Write;
        let (mut data, mut table) = (Vec::new(), Vec::new());
        for item in items {
            let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            packed.write_all(&two_by_two()).unwrap();
            let packed = packed.finish().unwrap();
            table.extend_from_slice(ICON_DIR);
            table.extend(hex(resources()[*item]).unwrap());
            table.extend_from_slice(b".bmp\0");
            for n in [packed.len(), packed.len(), two_by_two().len()] {
                table.extend_from_slice(&(n as u32).to_le_bytes());
            }
            table.push(1);
            table.extend_from_slice(&(data.len() as u32).to_le_bytes());
            data.extend(packed);
        }
        let mut packed_table = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        packed_table.write_all(&table).unwrap();
        let packed_table = packed_table.finish().unwrap();
        let mut head = b"Master of Magic".to_vec();
        head.resize(30, 0);
        head.extend_from_slice(&(data.len() as u32).to_le_bytes());
        head.extend_from_slice(&[0; 8]);
        head.extend_from_slice(&0x200u32.to_le_bytes());
        let mut file = head;
        file.extend(data);
        file.extend_from_slice(&(packed_table.len() as u32).to_le_bytes());
        file.extend_from_slice(&(table.len() as u32).to_le_bytes());
        file.extend(packed_table);
        std::fs::write(path, file).unwrap();
    }

    /// The game's patcher opens data.grf for itself alone, which fails ("failed to write") while
    /// another program has it open. Until 1.3.255 the icons kept it open as long as the tracker
    /// ran: now the file is open only during a read, read again a moment after the patcher held
    /// it, and a patched file's table is read anew.
    #[cfg(windows)]
    #[test]
    fn data_grf_is_left_free_for_the_patcher() {
        use std::os::windows::fs::OpenOptionsExt;
        let patcher = |path: &Path| std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(path);
        let dir = std::env::temp_dir().join(format!("grindwatch_grf_patch_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.grf");
        small_grf(&path, &["jellopy"]);
        let mut s = Store { grf: Some(Grf::open(&path)), game_dir: None, icons: HashMap::new(), wanted: Vec::new(), busy: false, held_until: None };
        assert!(patcher(&path).is_err(), "the table's read holds the file");
        s.read(vec!["jellopy".into()]);
        assert_eq!(s.icons["jellopy"].as_ref().map(|i| (i.w, i.h)), Some((2, 2)));
        let held = patcher(&path).expect("free after the read");
        // While the patcher writes, nothing is read nor cached, and the icons wait a moment.
        s.read(vec!["gakkung bow".into()]);
        assert!(!s.icons.contains_key("gakkung bow") && s.held());
        drop(held);
        // The patch brings the bow's icon: the old table is let go, so is the bow's empty answer.
        s.read(vec!["gakkung bow".into()]);
        assert_eq!(s.icons["gakkung bow"], None);
        small_grf(&path, &["jellopy", "gakkung bow"]);
        s.drop_patched();
        assert!(s.grf.is_none() && !s.icons.contains_key("gakkung bow") && s.icons["jellopy"].is_some());
        s.take(Some(Ok(Grf::open(&path))));
        s.read(vec!["gakkung bow".into()]);
        assert_eq!(s.icons["gakkung bow"].as_ref().map(|i| (i.w, i.h)), Some((2, 2)));
        assert!(patcher(&path).is_ok(), "free again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
