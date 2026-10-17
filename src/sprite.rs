//! The game's sprites and their animations, as the client keeps them in `data.grf`: a `.spr`
//! holds the pictures (palette pictures, run-length packed from version 2.1, and true-colour
//! ones), a `.act` the actions (for a monster 8 directions each of standing, walking, attacking,
//! being hit and dying), each a list of frames that place pictures as layers around the
//! sprite's foot. `deathwatch` draws the monsters' dying frames from them.

use crate::imageops::Rgba;

/// The pictures of a `.spr`, the palette ones first.
#[derive(Clone, Debug)]
pub struct Sprite {
    pub pictures: Vec<Rgba>,
    /// How many of them are palette pictures (layers of kind 1 index the others after them).
    pub indexed: usize,
}

/// One picture placed in a frame: centred at (`x`, `y`) from the foot, mirrored, tinted with
/// `color` (RGBA, multiplied), scaled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layer {
    pub x: i32,
    pub y: i32,
    pub index: i32,
    pub mirror: bool,
    pub color: [u8; 4],
    pub scale: (f32, f32),
    pub rotation: i32,
    /// 0: a palette picture, 1: a true-colour one.
    pub kind: i32,
}

/// One action: its frames and the time each shows (the `.act`'s interval, in units of 24 ms).
#[derive(Clone, Debug, Default)]
pub struct Action {
    pub frames: Vec<Vec<Layer>>,
    pub interval: f32,
}

/// The actions of a monster's `.act` that show it dying: 32 to 39, one per direction.
pub const DEAD: std::ops::Range<usize> = 32..40;

struct Cursor<'a> {
    b: &'a [u8],
    p: usize,
}

impl Cursor<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let s = self.b.get(self.p..self.p + n)?;
        self.p += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

/// Reads a `.spr` (versions 1.x to 2.1). Palette index 0 is transparent.
pub fn parse_spr(b: &[u8]) -> Option<Sprite> {
    if b.len() < 6 + 1024 || &b[..2] != b"SP" {
        return None;
    }
    let version = u16::from_le_bytes([b[2], b[3]]);
    let mut c = Cursor { b, p: 4 };
    let indexed = c.u16()? as usize;
    let rgba = if version >= 0x200 { c.u16()? as usize } else { 0 };
    let pal = &b[b.len() - 1024..];
    let mut pictures = Vec::with_capacity(indexed + rgba);
    for _ in 0..indexed {
        let (w, h) = (c.u16()? as u32, c.u16()? as u32);
        let n = (w * h) as usize;
        let mut px = Vec::with_capacity(n);
        if version >= 0x201 {
            let size = c.u16()? as usize;
            let raw = c.take(size)?;
            let mut i = 0;
            while i < raw.len() && px.len() < n {
                let v = raw[i];
                i += 1;
                if v == 0 {
                    let run = *raw.get(i)? as usize;
                    i += 1;
                    px.extend(std::iter::repeat(0u8).take(run.max(1)));
                } else {
                    px.push(v);
                }
            }
        } else {
            px.extend_from_slice(c.take(n)?);
        }
        px.resize(n, 0);
        let mut img = Rgba::new(w, h);
        for (i, &v) in px.iter().enumerate() {
            if v != 0 {
                let q = v as usize * 4;
                img.data[i * 4..i * 4 + 4].copy_from_slice(&[pal[q], pal[q + 1], pal[q + 2], 255]);
            }
        }
        pictures.push(img);
    }
    for _ in 0..rgba {
        let (w, h) = (c.u16()? as u32, c.u16()? as u32);
        let raw = c.take((w * h * 4) as usize)?;
        let mut img = Rgba::new(w, h);
        // Stored bottom row first, each pixel as A, B, G, R.
        for y in 0..h {
            for x in 0..w {
                let s = (((h - 1 - y) * w + x) * 4) as usize;
                let d = ((y * w + x) * 4) as usize;
                img.data[d..d + 4].copy_from_slice(&[raw[s + 3], raw[s + 2], raw[s + 1], raw[s]]);
            }
        }
        pictures.push(img);
    }
    Some(Sprite { pictures, indexed })
}

/// Reads a `.act` (versions 2.0 to 2.5, all the client has).
pub fn parse_act(b: &[u8]) -> Option<Vec<Action>> {
    if b.len() < 16 || &b[..2] != b"AC" {
        return None;
    }
    let version = u16::from_le_bytes([b[2], b[3]]);
    let mut c = Cursor { b, p: 4 };
    let count = c.u16()? as usize;
    c.take(10)?;
    let mut actions = Vec::with_capacity(count);
    for _ in 0..count {
        let frames_n = c.u32()? as usize;
        if frames_n > 1000 {
            return None;
        }
        let mut frames = Vec::with_capacity(frames_n);
        for _ in 0..frames_n {
            c.take(32)?;
            let layers_n = c.u32()? as usize;
            if layers_n > 1000 {
                return None;
            }
            let mut layers = Vec::with_capacity(layers_n);
            for _ in 0..layers_n {
                let (x, y, index, flags) = (c.i32()?, c.i32()?, c.i32()?, c.u32()?);
                let mut l = Layer { x, y, index, mirror: flags & 1 == 1, color: [255; 4], scale: (1.0, 1.0), rotation: 0, kind: 0 };
                if version >= 0x200 {
                    l.color = [c.u8()?, c.u8()?, c.u8()?, c.u8()?];
                    let sx = c.f32()?;
                    let sy = if version >= 0x204 { c.f32()? } else { sx };
                    l.scale = (sx, sy);
                    l.rotation = c.i32()?;
                    l.kind = c.i32()?;
                    if version >= 0x205 {
                        c.take(8)?;
                    }
                }
                layers.push(l);
            }
            if version >= 0x200 {
                c.take(4)?;
            }
            if version >= 0x203 {
                let anchors = c.u32()? as usize;
                c.take(anchors.checked_mul(16)?)?;
            }
            frames.push(layers);
        }
        actions.push(Action { frames, interval: 4.0 });
    }
    if version >= 0x201 {
        if let Some(events) = c.u32() {
            c.take((events as usize).saturating_mul(40));
        }
    }
    if version >= 0x202 {
        for a in actions.iter_mut() {
            match c.f32() {
                Some(v) if v > 0.0 => a.interval = v,
                _ => break,
            }
        }
    }
    Some(actions)
}

/// The frame drawn: its picture (transparent around it) and where the sprite's foot lies in it.
/// Rotated layers are left out (no monster's dying frames have one seen so far). `None` for a
/// frame without a picture.
pub fn render(sprite: &Sprite, layers: &[Layer]) -> Option<(Rgba, (i32, i32))> {
    let placed: Vec<(&Rgba, &Layer, i32, i32, i32, i32)> = layers
        .iter()
        .filter(|l| l.index >= 0 && l.rotation == 0)
        .filter_map(|l| {
            let i = l.index as usize + if l.kind == 1 { sprite.indexed } else { 0 };
            let pic = sprite.pictures.get(i)?;
            let (w, h) = (((pic.w as f32) * l.scale.0.abs()).round() as i32, ((pic.h as f32) * l.scale.1.abs()).round() as i32);
            (w > 0 && h > 0).then_some((pic, l, l.x - w / 2, l.y - h / 2, w, h))
        })
        .collect();
    let x0 = placed.iter().map(|p| p.2).min()?;
    let y0 = placed.iter().map(|p| p.3).min()?;
    let x1 = placed.iter().map(|p| p.2 + p.4).max()?;
    let y1 = placed.iter().map(|p| p.3 + p.5).max()?;
    let mut out = Rgba::new((x1 - x0) as u32, (y1 - y0) as u32);
    for (pic, l, px, py, w, h) in placed {
        for y in 0..h {
            for x in 0..w {
                let sx = ((x as f32 + 0.5) * pic.w as f32 / w as f32) as u32;
                let sx = if l.mirror { pic.w - 1 - sx.min(pic.w - 1) } else { sx.min(pic.w - 1) };
                let sy = (((y as f32 + 0.5) * pic.h as f32 / h as f32) as u32).min(pic.h - 1);
                let s = pic.px(sx, sy);
                let a = s[3] as u32 * l.color[3] as u32 / 255;
                if a == 0 {
                    continue;
                }
                let (dx, dy) = ((px + x - x0) as u32, (py + y - y0) as u32);
                let i = ((dy * out.w + dx) * 4) as usize;
                for k in 0..3 {
                    let v = s[k] as u32 * l.color[k] as u32 / 255;
                    out.data[i + k] = ((v * a + out.data[i + k] as u32 * (255 - a)) / 255) as u8;
                }
                out.data[i + 3] = (a + out.data[i + 3] as u32 * (255 - a) / 255).min(255) as u8;
            }
        }
    }
    Some((out, (-x0, -y0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Magnolia as the client draws her (data.grf on this PC; skipped without it): 44 palette
    /// pictures, 40 actions, the dying ones of 27 frames each, the first of them her egg and pan.
    #[test]
    fn reads_a_monster_of_the_client() {
        let Some(path) = crate::itemicons::grf_file() else {
            eprintln!("übersprungen: keine data.grf");
            return;
        };
        let mut grf = crate::itemicons::Grf::open_where(&path, &|n: &[u8]| n.starts_with(crate::itemicons::MONSTER_DIR)).unwrap();
        let name = |ext: &str| [crate::itemicons::MONSTER_DIR, b"magnolia.", ext.as_bytes()].concat();
        let spr = parse_spr(&grf.read_file(&name("spr")).unwrap()).unwrap();
        let act = parse_act(&grf.read_file(&name("act")).unwrap()).unwrap();
        assert_eq!((spr.pictures.len(), spr.indexed, act.len()), (44, 44, 40));
        assert!(DEAD.clone().all(|a| act[a].frames.len() == 27));
        let (img, foot) = render(&spr, &act[32].frames[0]).unwrap();
        assert!(img.w >= 30 && img.h >= 30 && foot.0 > 0 && foot.1 > 0, "{}x{} {:?}", img.w, img.h, foot);
        assert!(img.data.chunks(4).filter(|p| p[3] > 0).count() > 300);
    }

    #[test]
    fn broken_files_are_none() {
        assert!(parse_spr(b"SP\x01\x02").is_none());
        assert!(parse_act(b"AC\x05\x02\xff\xff").is_none());
        assert!(parse_spr(&[0u8; 2000]).is_none());
    }
}
