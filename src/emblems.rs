//! The guild emblems over the players' heads in WoE, found in a picture of a game window (for the
//! WoE sound, `woesound`).
//!
//! On a WoE map the client draws every player's guild emblem over the head, at 1:1 and on top of
//! the characters (a real picture of Skogul, 18.10.2026, 1600 × 1200: 44 emblems of one guild,
//! every one found, none elsewhere). The game shows other players' names only under the mouse, so
//! the emblem is what tells a player in the picture.
//!
//! The client keeps every emblem it has seen in `<game folder>\_tmpEmblem\<server>_<guild>_<version>.ebm`
//! (540 on the operator's PC on 03.12.2026): a zlib-packed BMP (24 × 24, 24 or 8 bit) or GIF (134
//! of them, 114 animated). It draws them in 16-bit colour: each channel of a pixel in the picture
//! holds the top five bits of the file's (Skogul: 99.5 % of an emblem's pixels equal so, 2 %
//! equal exactly). Magenta, and a GIF's transparent colour, is see-through.
//!
//! The search: each emblem picture ([`Template`]) has a few anchors, two neighbouring pixels of
//! different colours, half of them on even rows and half on odd ones; the pixel pairs of every
//! second row of a picture are looked up among them (a bit filter and a table, so nearly every
//! pixel costs a few shifts). A hit counts when another anchor of the emblem is there too, and is
//! then checked over the whole emblem (given up as soon as half the pixels so far differ): at least
//! [`MIN_SHARE`] of its pixels must be equal, and as many of the ones that are not its main colour
//! (frames of animated emblems that are nearly all black matched the dark chat window with its
//! coloured letters, 82 to 91 %). A skill's name box over half an emblem hides it. Some guilds
//! took an icon of the game for their emblem (a skill of the hotkey bar in a hunting picture,
//! 96 %): a find with the game's window colour around it ([`in_window`]) is no player.
//!
//! Measured on the VM (release build, 540 emblem files = 1185 pictures, 7024 anchors): 7 ms over
//! the Skogul picture, 11 ms over a 1920 × 1440 hunting picture; reading the folder 170 ms once.

use crate::mobbars::Pixels;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The client's folder of emblems, in the game folder.
pub const DIR: &str = "_tmpEmblem";
/// Share of an emblem's pixels that must be equal in the picture (Skogul: whole emblems 99.5 %,
/// the ones a skill's name box covered a little 90 to 95 %; the best spot of any other emblem
/// there 69 %).
pub const MIN_SHARE: f32 = 0.8;
/// Emblems with fewer visible pixels, fewer colours or fewer pixels beside their main colour are
/// not looked for: they would match a patch of floor or a dark window.
const MIN_OPAQUE: usize = 40;
const MIN_COLOURS: usize = 4;
const MIN_REST: usize = 30;
/// Anchors per emblem picture on even rows and as many on odd rows, at least `ANCHOR_GAP` pixels
/// apart.
const ANCHORS_PER_ROW_KIND: usize = 3;
const ANCHOR_GAP: i32 = 5;
/// Lightness (the five-bit channels added up, 0 to 93) below which a colour is no anchor: the
/// game's outlines and shadows are near black everywhere (dark pairs shared by hundreds of emblem
/// pictures matched 1.8 million times in the Skogul picture, and the search took 140 ms).
const MIN_LIGHT: i32 = 12;
/// Score an anchor pair loses for every other emblem that has it among its candidates.
const SHARED: i32 = 6;
/// Candidates per emblem picture the anchors are picked from.
const CANDIDATES: usize = 48;
/// Pictures of one animated emblem at most: frames after these are hardly different (a look
/// catches any frame; one that differs from all kept ones is found at a later look).
const MAX_FRAMES: usize = 12;
/// Emblem files larger than this (packed) are no emblem.
const MAX_FILE: u64 = 256 * 1024;
/// The largest emblem picture taken (the client's are 24 × 24).
const MAX_SIDE: u32 = 64;
/// See-through.
const NONE: u16 = u16::MAX;
/// Bits of the table of anchor pairs.
const PAIR_BITS: u32 = 18;

/// A picture in RGB, `None` where see-through.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub px: Vec<Option<[u8; 3]>>,
}

/// A colour as the client draws it: five bits per channel.
fn q15(r: u8, g: u8, b: u8) -> u16 {
    ((r as u16 >> 3) << 10) | ((g as u16 >> 3) << 5) | (b as u16 >> 3)
}

/// Magenta (in the client's five bits) is see-through.
fn see_through(c: [u8; 3]) -> bool {
    c[0] >> 3 == 31 && c[1] >> 3 == 0 && c[2] >> 3 == 31
}

/// The pictures of an emblem file (`.ebm`: zlib around a BMP or GIF; a GIF gives one picture per
/// frame as the client shows it). `None` for anything else.
pub fn decode_file(packed: &[u8]) -> Option<Vec<Picture>> {
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(packed).take(1 << 20).read_to_end(&mut raw).ok()?;
    decode(&raw)
}

/// The pictures of a BMP or GIF.
pub fn decode(raw: &[u8]) -> Option<Vec<Picture>> {
    let pics = if raw.starts_with(b"BM") {
        vec![bmp(raw)?]
    } else if raw.starts_with(b"GIF8") {
        gif(raw)?
    } else {
        return None;
    };
    let pics: Vec<Picture> = pics
        .into_iter()
        .map(|mut p| {
            for c in p.px.iter_mut() {
                if c.is_some_and(see_through) {
                    *c = None;
                }
            }
            p
        })
        .collect();
    (!pics.is_empty()).then_some(pics)
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// An uncompressed BMP of 1, 4, 8, 24 or 32 bits.
fn bmp(b: &[u8]) -> Option<Picture> {
    let data_at = u32_at(b, 10)? as usize;
    let header = u32_at(b, 14)? as usize;
    let w = u32_at(b, 18)? as i32;
    let h = u32_at(b, 22)? as i32;
    let bits = u16_at(b, 28)? as usize;
    let compression = u32_at(b, 30)?;
    if header < 40 || compression != 0 || w <= 0 || h == 0 || w as u32 > MAX_SIDE || h.unsigned_abs() > MAX_SIDE {
        return None;
    }
    let (w, top_down, h) = (w as usize, h < 0, h.unsigned_abs() as usize);
    let palette: Vec<[u8; 3]> = if bits <= 8 {
        let used = u32_at(b, 46)? as usize;
        let n = if used == 0 { 1 << bits } else { used.min(256) };
        let at = 14 + header;
        (0..n).map(|i| b.get(at + i * 4..at + i * 4 + 3).map(|c| [c[2], c[1], c[0]])).collect::<Option<_>>()?
    } else {
        Vec::new()
    };
    if !matches!(bits, 1 | 4 | 8 | 24 | 32) {
        return None;
    }
    let row = (w * bits).div_ceil(32) * 4;
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        let src = if top_down { y } else { h - 1 - y };
        let line = b.get(data_at + src * row..data_at + src * row + row)?;
        for x in 0..w {
            let c = match bits {
                24 | 32 => {
                    let i = x * bits / 8;
                    [line[i + 2], line[i + 1], line[i]]
                }
                _ => {
                    let bit = x * bits;
                    let idx = (line[bit / 8] >> (8 - bits - bit % 8)) & ((1u16 << bits) - 1) as u8;
                    *palette.get(idx as usize)?
                }
            };
            px.push(Some(c));
        }
    }
    Some(Picture { w: w as u32, h: h as u32, px })
}

/// The frames of a GIF as the client shows them, each on what the frames before left.
fn gif(b: &[u8]) -> Option<Vec<Picture>> {
    let (w, h) = (u16_at(b, 6)? as usize, u16_at(b, 8)? as usize);
    if w == 0 || h == 0 || w as u32 > MAX_SIDE || h as u32 > MAX_SIDE {
        return None;
    }
    let flags = *b.get(10)?;
    let mut p = 13;
    let mut global: Vec<[u8; 3]> = Vec::new();
    if flags & 0x80 != 0 {
        let n = 2usize << (flags & 7);
        global = b.get(p..p + 3 * n)?.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        p += 3 * n;
    }
    let mut canvas: Vec<Option<[u8; 3]>> = vec![None; w * h];
    let mut frames = Vec::new();
    let (mut transparent, mut disposal) = (None::<u8>, 0u8);
    while let Some(&kind) = b.get(p) {
        p += 1;
        match kind {
            0x21 => {
                let label = *b.get(p)?;
                p += 1;
                if label == 0xF9 && b.get(p) == Some(&4) {
                    let packed = *b.get(p + 1)?;
                    disposal = (packed >> 2) & 7;
                    transparent = (packed & 1 != 0).then_some(*b.get(p + 4)?);
                }
                p = skip_blocks(b, p)?;
            }
            0x2C => {
                let (fx, fy, fw, fh) = (u16_at(b, p)? as usize, u16_at(b, p + 2)? as usize, u16_at(b, p + 4)? as usize, u16_at(b, p + 6)? as usize);
                let packed = *b.get(p + 8)?;
                p += 9;
                let local: Vec<[u8; 3]>;
                let table = if packed & 0x80 != 0 {
                    let n = 2usize << (packed & 7);
                    local = b.get(p..p + 3 * n)?.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
                    p += 3 * n;
                    &local
                } else {
                    &global
                };
                let min = *b.get(p)?;
                p += 1;
                let mut data = Vec::new();
                loop {
                    let n = *b.get(p)? as usize;
                    p += 1;
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(b.get(p..p + n)?);
                    p += n;
                }
                let idx = lzw(&data, min, fw * fh)?;
                let rows: Vec<usize> = if packed & 0x40 != 0 {
                    let mut r = Vec::with_capacity(fh);
                    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
                        r.extend((start..fh).step_by(step));
                    }
                    r
                } else {
                    (0..fh).collect()
                };
                let before = (disposal == 3).then(|| canvas.clone());
                for (k, y) in rows.iter().enumerate() {
                    for x in 0..fw {
                        let Some(&i) = idx.get(k * fw + x) else { break };
                        let (cx, cy) = (fx + x, fy + y);
                        if cx >= w || cy >= h || Some(i) == transparent {
                            continue;
                        }
                        if let Some(c) = table.get(i as usize) {
                            canvas[cy * w + cx] = Some(*c);
                        }
                    }
                }
                let pic = Picture { w: w as u32, h: h as u32, px: canvas.clone() };
                if !frames.contains(&pic) {
                    frames.push(pic);
                }
                if frames.len() >= MAX_FRAMES {
                    break;
                }
                match (disposal, before) {
                    (2, _) => {
                        for y in fy..(fy + fh).min(h) {
                            for x in fx..(fx + fw).min(w) {
                                canvas[y * w + x] = None;
                            }
                        }
                    }
                    (3, Some(b)) => canvas = b,
                    _ => {}
                }
                (transparent, disposal) = (None, 0);
            }
            _ => break,
        }
    }
    (!frames.is_empty()).then_some(frames)
}

/// The position after a chain of data blocks starting at `p`.
fn skip_blocks(b: &[u8], mut p: usize) -> Option<usize> {
    loop {
        let n = *b.get(p)? as usize;
        p += 1 + n;
        if n == 0 {
            return Some(p);
        }
    }
}

/// GIF's LZW: the colour indexes of `count` pixels.
fn lzw(data: &[u8], min: u8, count: usize) -> Option<Vec<u8>> {
    if !(1..=11).contains(&min) {
        return None;
    }
    let clear = 1u16 << min;
    let end = clear + 1;
    let mut prefix = vec![0u16; 4096];
    let mut suffix = vec![0u8; 4096];
    for c in 0..clear {
        suffix[c as usize] = c as u8;
    }
    let (mut size, mut next, mut prev) = (min as u32 + 1, end + 1, None::<u16>);
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut out = Vec::with_capacity(count);
    let mut stack = Vec::with_capacity(4096);
    let mut bytes = data.iter();
    while out.len() < count {
        while bits < size {
            let Some(&byte) = bytes.next() else { return (!out.is_empty()).then_some(out) };
            acc |= (byte as u32) << bits;
            bits += 8;
        }
        let code = (acc & ((1 << size) - 1)) as u16;
        acc >>= size;
        bits -= size;
        if code == clear {
            size = min as u32 + 1;
            next = end + 1;
            prev = None;
            continue;
        }
        if code == end {
            break;
        }
        let Some(p) = prev else {
            if code >= clear {
                return None;
            }
            out.push(code as u8);
            prev = Some(code);
            continue;
        };
        let known = code < next;
        if !known && code != next {
            return None;
        }
        let start = if known { code } else { p };
        let mut c = start;
        stack.clear();
        while c >= clear {
            stack.push(suffix[c as usize]);
            c = prefix[c as usize];
        }
        stack.push(c as u8);
        let head = c as u8;
        out.extend(stack.iter().rev());
        if !known {
            out.push(head);
        }
        if next < 4096 {
            prefix[next as usize] = p;
            suffix[next as usize] = head;
            next += 1;
            if next == 1 << size && size < 12 {
                size += 1;
            }
        }
        prev = Some(code);
    }
    out.truncate(count);
    Some(out)
}

/// An emblem picture as it is looked for.
#[derive(Clone, Debug)]
struct Template {
    /// The emblem it belongs to (all frames of a GIF the same), from the picture of its first
    /// frame: the same for every guild with that emblem, and across rereads of the folder.
    group: u64,
    w: u32,
    h: u32,
    px: Vec<u16>,
    /// The visible pixels that are not the main colour, then the ones that are, each in an order
    /// that spreads the checks over the emblem.
    rest: Vec<u16>,
    main: Vec<u16>,
    /// Its anchors (left pixel of each pair).
    anchors: Vec<(u8, u8)>,
}

/// An emblem found in a picture: its top left corner and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub group: u64,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Share of its pixels that were equal.
    pub share: f32,
}

impl Found {
    pub fn centre(&self) -> (f32, f32) {
        (self.x as f32 + self.w as f32 / 2.0, self.y as f32 + self.h as f32 / 2.0)
    }

    fn overlap(&self, o: &Found) -> f32 {
        let w = (self.x + self.w as i32).min(o.x + o.w as i32) - self.x.max(o.x);
        let h = (self.y + self.h as i32).min(o.y + o.h as i32) - self.y.max(o.y);
        if w <= 0 || h <= 0 {
            return 0.0;
        }
        (w * h) as f32 / (self.w * self.h).min(o.w * o.h) as f32
    }
}

fn fnv(px: &[u16]) -> u64 {
    px.iter().fold(0xcbf29ce484222325u64, |h, v| (h ^ *v as u64).wrapping_mul(0x100000001b3))
}

fn pair_bit(key: u32) -> usize {
    (key.wrapping_mul(0x9E37_79B1) >> (32 - PAIR_BITS)) as usize
}

/// One anchor in the table: its pair (left colour << 15 | right colour), template, x and y.
#[derive(Clone, Copy, Debug)]
struct Anchor {
    key: u32,
    t: u32,
    x: u8,
    y: u8,
}

/// The emblems looked for, with their anchors.
#[derive(Default)]
pub struct Emblems {
    templates: Vec<Template>,
    /// The anchors, ordered by the hash of their pair (`pair_bit`); `slots[b]..slots[b + 1]` are
    /// the ones of hash `b`.
    table: Vec<Anchor>,
    slots: Vec<u32>,
    /// The left colours of all anchors, one bit each.
    lefts: Vec<u64>,
    /// Emblems (groups) known.
    groups: usize,
}

impl Emblems {
    /// From the pictures of each emblem file (a GIF's frames in a row).
    pub fn new(emblems: &[Vec<Picture>]) -> Emblems {
        let mut e = Emblems { lefts: vec![0; 32768 / 64], ..Default::default() };
        let mut seen: HashSet<u64> = HashSet::new();
        let mut made: Vec<(Template, Vec<(i32, u8, u8)>)> = Vec::new();
        for pics in emblems {
            let Some(first) = pics.first() else { continue };
            let group = fnv(&quantize(first));
            for pic in pics {
                let px = quantize(pic);
                if !seen.insert(fnv(&px) ^ ((pic.w as u64) << 48)) {
                    continue;
                }
                if let Some(t) = template(group, pic.w, pic.h, px) {
                    let c = candidates(&t);
                    made.push((t, c));
                }
            }
        }
        // How many emblems have each pair among their candidates: a pair of many is found all
        // over a picture and confirms little.
        let mut having: HashMap<u32, HashSet<u64>> = HashMap::new();
        for (t, c) in &made {
            for &(_, x, y) in c {
                having.entry(key_at(t, x, y)).or_default().insert(t.group);
            }
        }
        let shared: HashMap<u32, usize> = having.into_iter().map(|(k, g)| (k, g.len())).collect();
        let mut groups: HashSet<u64> = HashSet::new();
        for (mut t, c) in made {
            t.anchors = pick(&t, &c, &shared);
            // Anchors on both kinds of rows, at least two of each (one finds, another confirms).
            let even = t.anchors.iter().filter(|(_, y)| y % 2 == 0).count();
            if even >= 2 && t.anchors.len() - even >= 2 {
                groups.insert(t.group);
                e.templates.push(t);
            }
        }
        e.groups = groups.len();
        // The table: anchors by the hash of their pair.
        let mut all: Vec<Anchor> = Vec::new();
        for (n, t) in e.templates.iter().enumerate() {
            for &(x, y) in &t.anchors {
                let i = y as usize * t.w as usize + x as usize;
                let (l, r) = (t.px[i], t.px[i + 1]);
                e.lefts[l as usize / 64] |= 1 << (l % 64);
                all.push(Anchor { key: (l as u32) << 15 | r as u32, t: n as u32, x, y });
            }
        }
        all.sort_by_key(|a| (pair_bit(a.key), a.t));
        let mut slots = vec![0u32; (1 << PAIR_BITS) + 1];
        for a in &all {
            slots[pair_bit(a.key) + 1] += 1;
        }
        for b in 0..1 << PAIR_BITS {
            slots[b + 1] += slots[b];
        }
        e.table = all;
        e.slots = slots;
        e
    }

    /// Emblem pictures looked for (an animated emblem has several) and anchors in all.
    pub fn pictures(&self) -> (usize, usize) {
        (self.templates.len(), self.table.len())
    }

    /// Emblems known (an emblem shared by several guilds counts once).
    pub fn len(&self) -> usize {
        self.groups
    }

    pub fn is_empty(&self) -> bool {
        self.groups == 0
    }

    /// The emblems in a picture, each once (where two finds overlap by more than half, the better).
    pub fn find(&self, px: &Pixels) -> Vec<Found> {
        if self.templates.is_empty() || px.w < 2 {
            return Vec::new();
        }
        let (ri, bi) = if px.bgra { (2, 0) } else { (0, 2) };
        let at = |x: usize, y: usize| -> u16 {
            let i = y * px.stride + x * 4;
            let d = &px.data[i..i + 3];
            q15(d[ri], d[1], d[bi])
        };
        let mut found = Vec::new();
        let (w, h) = (px.w as usize, px.h as usize);
        // Every second row: each emblem has anchors on even and on odd rows.
        for y in (0..h).step_by(2) {
            let row = &px.data[y * px.stride..y * px.stride + w * 4];
            for x in 0..w - 1 {
                let d = &row[x * 4..x * 4 + 3];
                let l = q15(d[ri], d[1], d[bi]);
                if self.lefts[l as usize / 64] & (1 << (l % 64)) == 0 {
                    continue;
                }
                let d = &row[x * 4 + 4..x * 4 + 7];
                let key = (l as u32) << 15 | q15(d[ri], d[1], d[bi]) as u32;
                let b = pair_bit(key);
                for a in &self.table[self.slots[b] as usize..self.slots[b + 1] as usize] {
                    if a.key != key {
                        continue;
                    }
                    let t = &self.templates[a.t as usize];
                    let (ox, oy) = (x as i32 - a.x as i32, y as i32 - a.y as i32);
                    if ox < 0 || oy < 0 || ox as usize + t.w as usize > w || oy as usize + t.h as usize > h {
                        continue;
                    }
                    let (ox, oy) = (ox as usize, oy as usize);
                    // Another anchor of the emblem there too: a pair alone is often floor.
                    let second = t.anchors.iter().any(|&(bx, by)| {
                        (bx, by) != (a.x, a.y) && {
                            let i = by as usize * t.w as usize + bx as usize;
                            at(ox + bx as usize, oy + by as usize) == t.px[i] && at(ox + bx as usize + 1, oy + by as usize) == t.px[i + 1]
                        }
                    });
                    if !second {
                        continue;
                    }
                    if let Some(share) = matches(t, ox, oy, &at) {
                        found.push(Found { group: t.group, x: ox as i32, y: oy as i32, w: t.w, h: t.h, share });
                    }
                }
            }
        }
        found.sort_by(|a, b| b.share.total_cmp(&a.share).then(a.group.cmp(&b.group)).then((a.y, a.x).cmp(&(b.y, b.x))));
        let mut kept: Vec<Found> = Vec::new();
        for f in found {
            if !kept.iter().any(|k| k.overlap(&f) > 0.5) {
                kept.push(f);
            }
        }
        kept.retain(|f| !in_window(px, f));
        kept.sort_by_key(|f| (f.y, f.x));
        kept
    }
}

/// Share of the ring around a find (1 to 4 pixels outside it) in the body colour of the game's
/// windows from which on it lies in one of them: the hotkey bar, the inventory, the skill list.
/// Around the skill icon of the hunting picture 74 %; over the world an emblem has the world
/// around it.
const WINDOW_RING: f32 = 0.4;

/// Whether a find lies in one of the game's windows: an icon of the game that a guild took for its
/// emblem, not a player.
fn in_window(px: &Pixels, f: &Found) -> bool {
    let (mut n, mut ui) = (0u32, 0u32);
    for d in 1..=4i32 {
        let (x0, y0, x1, y1) = (f.x - d, f.y - d, f.x + f.w as i32 - 1 + d, f.y + f.h as i32 - 1 + d);
        let mut look = |x: i32, y: i32| {
            if x >= 0 && y >= 0 && (x as u32) < px.w && (y as u32) < px.h {
                n += 1;
                if px.is_ui(x as u32, y as u32) {
                    ui += 1;
                }
            }
        };
        for x in x0..=x1 {
            look(x, y0);
            look(x, y1);
        }
        for y in y0 + 1..y1 {
            look(x0, y);
            look(x1, y);
        }
    }
    n > 0 && ui as f32 >= WINDOW_RING * n as f32
}

/// The share of the template's pixels equal at (`ox`, `oy`), if at least `MIN_SHARE` of them and
/// of the ones beside the main colour are; stops as soon as too many differ.
fn matches(t: &Template, ox: usize, oy: usize, at: &impl Fn(usize, usize) -> u16) -> Option<f32> {
    let n = t.rest.len() + t.main.len();
    let wrong_in = |list: &[u16], allowed: usize| -> Option<usize> {
        let mut wrong = 0;
        for (k, &i) in list.iter().enumerate() {
            let (x, y) = (i as usize % t.w as usize, i as usize / t.w as usize);
            if at(ox + x, oy + y) != t.px[i as usize] {
                wrong += 1;
                // More wrong than allowed, or half of those checked so far (an emblem that is
                // there has at most a fifth wrong, spread over the scrambled order).
                if wrong > allowed || (wrong >= 6 && wrong * 2 > k + 1) {
                    return None;
                }
            }
        }
        Some(wrong)
    };
    let allowed = |n: usize| ((1.0 - MIN_SHARE) * n as f32) as usize;
    let wrong_rest = wrong_in(&t.rest, allowed(t.rest.len()))?;
    let wrong_main = wrong_in(&t.main, allowed(n) - wrong_rest.min(allowed(n)))?;
    let wrong = wrong_rest + wrong_main;
    (wrong <= allowed(n)).then(|| (n - wrong) as f32 / n as f32)
}

fn quantize(p: &Picture) -> Vec<u16> {
    p.px.iter().map(|c| c.filter(|c| !see_through(*c)).map_or(NONE, |c| q15(c[0], c[1], c[2]))).collect()
}

/// A template of an emblem picture, unless it has too little to look for.
fn template(group: u64, w: u32, h: u32, px: Vec<u16>) -> Option<Template> {
    let visible: Vec<u16> = (0..px.len() as u16).filter(|i| px[*i as usize] != NONE).collect();
    let mut counts: HashMap<u16, usize> = HashMap::new();
    for i in &visible {
        *counts.entry(px[*i as usize]).or_default() += 1;
    }
    let main_colour = counts.iter().max_by_key(|(c, n)| (**n, **c)).map(|(c, _)| *c)?;
    let (main, rest): (Vec<u16>, Vec<u16>) = visible.iter().partition(|i| px[**i as usize] == main_colour);
    if visible.len() < MIN_OPAQUE || counts.len() < MIN_COLOURS || rest.len() < MIN_REST {
        return None;
    }
    // A fixed scramble (a step prime to the count) spreads the first checks over the emblem.
    let scramble = |v: Vec<u16>| -> Vec<u16> {
        let n = v.len();
        let step = [97usize, 89, 83, 79, 73, 71].into_iter().find(|s| n % s != 0).unwrap_or(1);
        (0..n).map(|k| v[(k * step) % n]).collect()
    };
    Some(Template { group, w, h, px, rest: scramble(rest), main: scramble(main), anchors: Vec::new() })
}

/// The pair of a template at (`x`, `y`) and its right neighbour: left colour << 15 | right colour.
fn key_at(t: &Template, x: u8, y: u8) -> u32 {
    let i = y as usize * t.w as usize + x as usize;
    (t.px[i] as u32) << 15 | t.px[i + 1] as u32
}

/// Channels of a five-bit colour.
fn rgb5(c: u16) -> [i32; 3] {
    [(c >> 10) as i32 & 31, (c >> 5) as i32 & 31, c as i32 & 31]
}

/// The candidates for anchors of a template: pairs of visible pixels side by side whose colours
/// differ and are not dark, the most different and colourful first (dark grey floor and stone are
/// everywhere in a castle), `CANDIDATES` of each kind of rows at most: (score, x, y).
fn candidates(t: &Template) -> Vec<(i32, u8, u8)> {
    let mut cands: Vec<(i32, u8, u8)> = Vec::new();
    for y in 0..t.h {
        for x in 0..t.w.saturating_sub(1) {
            let i = (y * t.w + x) as usize;
            let (l, r) = (t.px[i], t.px[i + 1]);
            if l == NONE || r == NONE || l == r {
                continue;
            }
            let (a, b) = (rgb5(l), rgb5(r));
            let light = |c: [i32; 3]| c.iter().sum::<i32>();
            if light(a) < MIN_LIGHT || light(b) < MIN_LIGHT {
                continue;
            }
            let contrast: i32 = (0..3).map(|k| (a[k] - b[k]).abs()).sum();
            let chroma = |c: [i32; 3]| c.iter().max().unwrap() - c.iter().min().unwrap();
            cands.push((contrast * 2 + chroma(a) + chroma(b), x as u8, y as u8));
        }
    }
    cands.sort_by(|a, b| b.0.cmp(&a.0).then((a.2, a.1).cmp(&(b.2, b.1))));
    let (even, odd): (Vec<_>, Vec<_>) = cands.into_iter().partition(|c| c.2 % 2 == 0);
    even.into_iter().take(CANDIDATES).chain(odd.into_iter().take(CANDIDATES)).collect()
}

/// The anchors of a template from its candidates, a pair other emblems have too counting less
/// (`shared`: emblems per pair), apart from each other, `ANCHORS_PER_ROW_KIND` on even rows and as
/// many on odd ones.
fn pick(t: &Template, cands: &[(i32, u8, u8)], shared: &HashMap<u32, usize>) -> Vec<(u8, u8)> {
    let mut cands: Vec<(i32, u8, u8)> = cands
        .iter()
        .map(|&(s, x, y)| (s - SHARED * (shared.get(&key_at(t, x, y)).copied().unwrap_or(1) as i32 - 1), x, y))
        .collect();
    cands.sort_by(|a, b| b.0.cmp(&a.0).then((a.2, a.1).cmp(&(b.2, b.1))));
    let mut out: Vec<(u8, u8)> = Vec::new();
    for parity in [0, 1] {
        let mut taken = 0;
        for &(_, x, y) in cands.iter().filter(|c| c.2 % 2 == parity) {
            if out.iter().all(|(ox, oy)| (*ox as i32 - x as i32).abs().max((*oy as i32 - y as i32).abs()) >= ANCHOR_GAP) {
                out.push((x, y));
                taken += 1;
                if taken == ANCHORS_PER_ROW_KIND {
                    break;
                }
            }
        }
    }
    out
}

/// The emblem files of the game folders, read again when they change (the client adds one when it
/// first sees a guild, that is when its player comes into the picture).
#[derive(Default)]
pub struct Library {
    /// File → its size and time when read, and its pictures.
    files: HashMap<PathBuf, ((u64, Option<SystemTime>), Vec<Picture>)>,
    sig: u64,
    pub emblems: Emblems,
}

impl Library {
    /// Rereads the emblem folders of `game_dirs` if files came, went or changed since; true when
    /// the emblems are new.
    pub fn refresh(&mut self, game_dirs: &[PathBuf]) -> bool {
        let mut now: Vec<(PathBuf, (u64, Option<SystemTime>))> = Vec::new();
        for d in game_dirs {
            let Ok(rd) = std::fs::read_dir(d.join(DIR)) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ebm")) {
                    continue;
                }
                let Ok(m) = e.metadata() else { continue };
                if m.is_file() && m.len() <= MAX_FILE {
                    now.push((p, (m.len(), m.modified().ok())));
                }
            }
        }
        now.sort_by(|a, b| a.0.cmp(&b.0));
        let sig = now.iter().fold(0xcbf29ce484222325u64, |h, (p, (len, t))| {
            let t = t.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
            let mut h = h;
            for b in p.to_string_lossy().bytes().chain(len.to_le_bytes()).chain(t.to_le_bytes()) {
                h = (h ^ b as u64).wrapping_mul(0x100000001b3);
            }
            h
        });
        if sig == self.sig && !self.files.is_empty() {
            return false;
        }
        self.sig = sig;
        let mut files = HashMap::new();
        for (p, stamp) in now {
            let pics = match self.files.remove(&p) {
                Some((s, pics)) if s == stamp => pics,
                _ => std::fs::read(&p).ok().and_then(|b| decode_file(&b)).unwrap_or_default(),
            };
            files.insert(p, (stamp, pics));
        }
        self.files = files;
        let mut sorted: Vec<(&PathBuf, &Vec<Picture>)> = self.files.iter().map(|(p, (_, pics))| (p, pics)).collect();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        let all: Vec<Vec<Picture>> = sorted.into_iter().map(|(_, pics)| pics.clone()).collect();
        self.emblems = Emblems::new(&all);
        true
    }

    /// Emblem files found.
    pub fn files(&self) -> usize {
        self.files.len()
    }
}

/// The emblem files of a folder (tests, tools).
pub fn read_dir(dir: &Path) -> Vec<Vec<Picture>> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ebm"))).collect();
    names.sort();
    names.iter().filter_map(|p| std::fs::read(p).ok().and_then(|b| decode_file(&b))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::{load_png_rgba, Rgba};

    fn px(img: &Rgba) -> Pixels<'_> {
        Pixels::packed(&img.data, img.w, img.h, false)
    }

    /// A made-up emblem: a ring of four colours on magenta, with a dot.
    fn emblem(seed: u8) -> Picture {
        let mut px = Vec::new();
        for y in 0..24i32 {
            for x in 0..24i32 {
                let d = (x - 12).pow(2) + (y - 12).pow(2);
                let c = if d < 30 {
                    Some([200, 40 + seed, 40])
                } else if d < 80 {
                    Some([40, 200, 60 + seed])
                } else if d < 130 {
                    Some([seed, 60, 220])
                } else if (x + y) % 7 == 0 {
                    Some([250, 230, 20])
                } else {
                    Some([255, 0, 255])
                };
                px.push(c);
            }
        }
        Picture { w: 24, h: 24, px }
    }

    fn bmp24(p: &Picture) -> Vec<u8> {
        let row = (p.w as usize * 3).div_ceil(4) * 4;
        let size = 54 + row * p.h as usize;
        let mut b = Vec::with_capacity(size);
        b.extend_from_slice(b"BM");
        b.extend_from_slice(&(size as u32).to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&54u32.to_le_bytes());
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&(p.w as i32).to_le_bytes());
        b.extend_from_slice(&(p.h as i32).to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(&[0u8; 24]);
        for y in (0..p.h as usize).rev() {
            let mut line = Vec::with_capacity(row);
            for x in 0..p.w as usize {
                let c = p.px[y * p.w as usize + x].unwrap_or([255, 0, 255]);
                line.extend_from_slice(&[c[2], c[1], c[0]]);
            }
            line.resize(row, 0);
            b.extend_from_slice(&line);
        }
        b
    }

    fn pack(raw: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(raw).unwrap();
        z.finish().unwrap()
    }

    /// Draws `p` into `img` at (x, y) in the client's 16-bit colour (each channel's top five bits,
    /// the top three repeated below them).
    fn draw(img: &mut Rgba, p: &Picture, x0: u32, y0: u32) {
        for y in 0..p.h {
            for x in 0..p.w {
                if let Some(c) = p.px[(y * p.w + x) as usize].filter(|c| !see_through(*c)) {
                    let i = (((y0 + y) * img.w + x0 + x) * 4) as usize;
                    for k in 0..3 {
                        img.data[i + k] = (c[k] & 0xF8) | (c[k] >> 5);
                    }
                }
            }
        }
    }

    /// A picture of noise in castle greys and browns.
    fn floor(w: u32, h: u32) -> Rgba {
        let mut img = Rgba::new(w, h);
        let mut s = 12345u32;
        for p in img.data.chunks_exact_mut(4) {
            s = s.wrapping_mul(1103515245).wrapping_add(12345);
            let v = (s >> 16) as u8;
            p.copy_from_slice(&[60 + v % 80, 55 + v % 70, 50 + v % 60, 255]);
        }
        img
    }

    #[test]
    fn a_packed_bmp_reads_as_drawn_with_magenta_see_through() {
        let e = emblem(0);
        let pics = decode_file(&pack(&bmp24(&e))).unwrap();
        assert_eq!(pics.len(), 1);
        let p = &pics[0];
        assert_eq!((p.w, p.h), (24, 24));
        assert_eq!(p.px[12 * 24 + 12], Some([200, 40, 40]));
        assert_eq!(p.px[1], None, "magenta");
        assert_eq!(decode_file(b"nonsense"), None);
    }

    #[test]
    fn emblems_drawn_in_16_bit_colour_are_found_where_drawn() {
        let pics = [emblem(0), emblem(90)];
        let lib = Emblems::new(&[vec![pics[0].clone()], vec![pics[1].clone()]]);
        assert_eq!(lib.len(), 2);
        let mut img = floor(400, 300);
        draw(&mut img, &pics[0], 50, 40);
        draw(&mut img, &pics[1], 300, 200);
        draw(&mut img, &pics[0], 210, 120);
        let f = lib.find(&px(&img));
        let at: Vec<(i32, i32)> = f.iter().map(|f| (f.x, f.y)).collect();
        assert_eq!(at, vec![(50, 40), (210, 120), (300, 200)], "{f:?}");
        assert_eq!(f[0].group, f[1].group);
        assert_ne!(f[0].group, f[2].group);
        // Its top six rows covered by a skill's name box: still found; its top half, and it is
        // not.
        let mut covered = floor(200, 100);
        draw(&mut covered, &pics[1], 60, 30);
        for y in 30..36 {
            for x in 60..84 {
                let i = ((y * 200 + x) * 4) as usize;
                covered.data[i..i + 3].copy_from_slice(&[20, 20, 20]);
            }
        }
        assert_eq!(lib.find(&px(&covered)).len(), 1);
        for y in 30..42 {
            for x in 60..84 {
                let i = ((y * 200 + x) * 4) as usize;
                covered.data[i..i + 3].copy_from_slice(&[20, 20, 20]);
            }
        }
        assert_eq!(lib.find(&px(&covered)), vec![]);
        assert_eq!(lib.find(&px(&floor(400, 300))), vec![], "floor alone");
        // The same picture in a slot of the hotkey bar (white around it): an icon, no player.
        let mut bar = floor(200, 100);
        for y in 20..70 {
            for x in 40..120 {
                let i = ((y * 200 + x) * 4) as usize;
                bar.data[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        draw(&mut bar, &pics[0], 60, 30);
        assert_eq!(lib.find(&px(&bar)), vec![]);
    }

    #[test]
    fn a_bgra_picture_is_read_the_same() {
        let e = emblem(30);
        let lib = Emblems::new(&[vec![e.clone()]]);
        let mut img = floor(120, 80);
        draw(&mut img, &e, 33, 21);
        for p in img.data.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let f = lib.find(&Pixels::packed(&img.data, img.w, img.h, true));
        assert_eq!(f.iter().map(|f| (f.x, f.y)).collect::<Vec<_>>(), vec![(33, 21)]);
    }

    /// A GIF of two frames (the second changes the dot in the middle, disposal "leave"), made
    /// by hand: every frame is an emblem picture of the same group.
    #[test]
    fn an_animated_gif_gives_each_frame_on_the_ones_before() {
        // 4 × 4, a palette of four: 0 magenta, 1 red, 2 green, 3 blue.
        fn frame_bytes(x: u16, y: u16, w: u16, h: u16, idx: &[u8]) -> Vec<u8> {
            let mut b = vec![0x2C];
            for v in [x, y, w, h] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.push(0);
            // LZW with a clear code before every index (codes stay 3 bits wide): min size 2.
            b.push(2);
            let (mut acc, mut bits, mut out) = (0u32, 0u32, Vec::new());
            let mut put = |code: u32, out: &mut Vec<u8>| {
                acc |= code << bits;
                bits += 3;
                while bits >= 8 {
                    out.push(acc as u8);
                    acc >>= 8;
                    bits -= 8;
                }
            };
            for &i in idx {
                put(4, &mut out);
                put(i as u32, &mut out);
            }
            put(5, &mut out);
            if bits > 0 {
                out.push(acc as u8);
            }
            b.push(out.len() as u8);
            b.extend_from_slice(&out);
            b.push(0);
            b
        }
        let mut g = b"GIF89a".to_vec();
        g.extend_from_slice(&4u16.to_le_bytes());
        g.extend_from_slice(&4u16.to_le_bytes());
        g.extend_from_slice(&[0x81, 0, 0]);
        g.extend_from_slice(&[255, 0, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255]);
        g.extend(frame_bytes(0, 0, 4, 4, &[1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 0, 1, 2, 3]));
        // Graphic control: disposal 1, transparent index 0.
        g.extend_from_slice(&[0x21, 0xF9, 4, 0x05, 0, 0, 0, 0]);
        g.extend(frame_bytes(1, 1, 2, 1, &[3, 0]));
        g.push(0x3B);
        let pics = decode(&g).unwrap();
        assert_eq!(pics.len(), 2);
        let red = Some([255, 0, 0]);
        let (green, blue) = (Some([0, 255, 0]), Some([0, 0, 255]));
        assert_eq!(pics[0].px[..8], [red, red, red, red, green, green, green, green]);
        assert_eq!(pics[0].px[12], None, "magenta");
        assert_eq!(pics[1].px[4..8], [green, blue, green, green], "index 0 is transparent: the green below stays");
        assert_eq!(pics[1].px[..4], pics[0].px[..4]);
    }

    /// The real picture of Skogul (18.10.2026, a player's tracker on 1.3.210, 1600 × 1200): 44
    /// players of one guild under its emblem, besides 540 other emblems of the operator's game
    /// folder (03.12.2026). Every emblem in the picture is found, as the scan of the emblem alone
    /// found them, and no other emblem anywhere (HUD, chat, skill names, the castle).
    #[test]
    fn every_emblem_in_a_real_woe_picture_and_nothing_else() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path();
        let all = read_dir(&dir.join("emblems"));
        assert_eq!(all.len(), 540, "emblem files");
        let lib = Emblems::new(&all);
        assert!(lib.len() > 400, "{}", lib.len());
        let img = load_png_rgba(&dir.join("woe_skogul.png")).unwrap();
        let t = std::time::Instant::now();
        let f = lib.find(&px(&img));
        let took = t.elapsed();
        assert_eq!(f.len(), 44, "{f:?}");
        assert!(f.iter().all(|x| x.group == f[0].group), "one guild");
        assert!(f.iter().all(|x| x.share >= 0.9), "{f:?}");
        for (x, y) in [(1478, 52), (919, 94), (784, 445), (1135, 749), (1526, 436)] {
            assert!(f.iter().any(|e| (e.x, e.y) == (x, y)), "({x}, {y}) {f:?}");
        }
        // Another real picture of a game window (no WoE: party members, monsters, skill effects,
        // every HUD window open): no emblem.
        let hunt = load_png_rgba(&dir.join("emblem_none_hunting.png")).unwrap();
        let t = std::time::Instant::now();
        assert_eq!(lib.find(&px(&hunt)), vec![]);
        let took_hunt = t.elapsed();
        eprintln!("Bilder und Anker: {:?}; Suche über 1600 × 1200: {took:?}, über 1920 × 1440: {took_hunt:?}", lib.pictures());
    }
}
