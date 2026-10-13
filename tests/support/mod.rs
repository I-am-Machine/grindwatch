//! Synthetic client frames for the settings tests.
//!
//! The game cannot run here, so frames for other client settings are built from real captures
//! (the 1920x1440, 32-bit fixtures of the unit tests):
//!
//! * [`Client::compose`] lays the real UI pieces out on a client of any size the way the game
//!   anchors them: the basic info window top-left, minimap and HUD top-right, chat bottom-left,
//!   the EXP strip bottom-centre, the camera (character and monsters) in the centre, and free
//!   windows (inventory, equipment) kept on screen. The world behind is a real map capture.
//! * [`render`] then applies what other graphics settings do to the picture: 16-bit colour,
//!   Windows' bitmap stretching of a DPI-unaware window, softened edges from anti-aliasing or
//!   texture filtering, and the black picture of an exclusive fullscreen client.
#![allow(dead_code)]

use grindwatch::imageops::{load_png_rgba, Rgba};

pub fn fixture(name: &str) -> Rgba {
    load_png_rgba(&grindwatch::testdata::path().join(name)).unwrap()
}

/// Copies `src` to `(x, y)` of `dst`; parts outside `dst` are dropped.
pub fn paste(dst: &mut Rgba, src: &Rgba, x: i32, y: i32) {
    for sy in 0..src.h as i32 {
        let dy = y + sy;
        if dy < 0 || dy >= dst.h as i32 {
            continue;
        }
        let x0 = x.max(0);
        let x1 = (x + src.w as i32).min(dst.w as i32);
        if x1 <= x0 {
            return;
        }
        let s = ((sy as u32 * src.w + (x0 - x) as u32) * 4) as usize;
        let d = ((dy as u32 * dst.w + x0 as u32) * 4) as usize;
        let n = ((x1 - x0) * 4) as usize;
        dst.data[d..d + n].copy_from_slice(&src.data[s..s + n]);
    }
}

pub fn filled(w: u32, h: u32, [r, g, b]: [u8; 3]) -> Rgba {
    let mut img = Rgba::new(w, h);
    img.data.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[r, g, b, 255]));
    img
}

/// Reflects `v` into `0..n` (mirrored tiling, no seams).
fn mirror(v: i32, n: i32) -> i32 {
    let p = v.rem_euclid(2 * n);
    if p < n {
        p
    } else {
        2 * n - 1 - p
    }
}

/// Map background of any size: the UI-free part of a real world capture (rails and ground),
/// centred and continued by mirroring.
pub fn world(w: u32, h: u32) -> Rgba {
    let src = fixture("mobbars_none.png").crop(0, 300, 320, 440);
    let (ox, oy) = (w as i32 / 2 - src.w as i32 / 2, h as i32 / 2 - src.h as i32 / 2);
    let mut out = Rgba::new(w, h);
    for y in 0..h as i32 {
        let sy = mirror(y - oy, src.h as i32) as u32;
        for x in 0..w as i32 {
            let sx = mirror(x - ox, src.w as i32) as u32;
            let s = ((sy * src.w + sx) * 4) as usize;
            let d = ((y as u32 * w + x as u32) * 4) as usize;
            out.data[d..d + 4].copy_from_slice(&src.data[s..s + 4]);
        }
    }
    out
}

/// A rectangle in frame coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Rect { x, y, w, h }
    }

    fn right(&self) -> i32 {
        self.x + self.w as i32
    }

    fn bottom(&self) -> i32 {
        self.y + self.h as i32
    }

    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    pub fn inside(&self, w: u32, h: u32) -> bool {
        self.x >= 0 && self.y >= 0 && self.right() <= w as i32 && self.bottom() <= h as i32
    }
}

/// The UI pieces a composed client is made of, in drawing order (later ones cover earlier ones).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    /// Centre of a real frame with the character and two monster HP bars.
    Camera,
    Inventory,
    Equipment,
    /// EXP strip at the bottom edge.
    Strip,
    Chat,
    /// Minimap, map name, autohunt and potion toggles.
    Hud,
    /// Basic info window: name line, HP and SP.
    Info,
}

/// Monster HP bars in `mobbars_brutalus.png`: (x, y, filled share).
pub const CAMERA_BARS: [(u32, u32, f32); 2] = [(358, 346, 0.0), (449, 346, 40.0 / 58.0)];

/// Real captures of the name line of ten clients: name and base level.
pub const NAMES: [(&str, u32); 10] = [
    ("JustAutoHunt", 52),
    ("ThatIsAFK!", 66),
    ("ThatIsNuts!", 63),
    ("I-Loot-Everything", 53),
    ("-Bianca-", 66),
    ("Brutalus_Maximus", 65),
    ("Gregor_Kurzweilmann", 66),
    ("Bandito", 66),
    ("Goldpiggies", 65),
    ("Lisel_Hexe", 66),
];

/// Name and base level of client `index` as its capture shows them (see `testdata::real`).
pub fn name_of(index: usize) -> (String, u32) {
    let (name, level) = NAMES[index];
    (grindwatch::testdata::real(name), level)
}

/// Autohunt toggle in the ten `hud_win<i>.png` captures (true: on).
pub const AUTOHUNT_ON: [bool; 10] = [true, true, true, false, true, true, true, false, true, true];
/// Text area of the map name box inside every `hud_win<i>.png`.
pub const MAP_TEXT: (i32, i32, u32, u32) = (298, 162, 119, 19);
/// HP and SP lines of the clients that have a `vitals_win<i>.png` capture.
pub const VITALS: [(usize, (u32, u32), (u32, u32)); 3] = [(0, (2918, 2918), (841, 857)), (2, (1828, 2094), (1108, 1108)), (6, (2467, 2660), (322, 933))];
/// Chat captures (name, message area inside the capture, EXP lines shown).
pub const CHATS: [(&str, (i32, i32, u32, u32), bool); 3] =
    [("chat_exp_map.png", (4, 19, 580, 251), true), ("chat_typing.png", (4, 19, 580, 251), false), ("chat_system.png", (4, 19, 580, 251), false)];
/// Width of the basic info window taken from the header captures.
pub const INFO_W: u32 = 300;
/// Weight shown by `inventory_bianca.png`.
pub const WEIGHT: (u32, u32) = (945, 5650);

/// EXP strip of `rozero_bar_lv53.png`: columns of the bar (outer frame columns included) and of
/// the label, and the filled pixels of each half.
pub const STRIP_SRC_X: u32 = 440;
pub const STRIP_W: u32 = 1040;
pub const BAR_FRAME: (i32, i32) = (458, 1461);
pub const BAR_LABEL: (i32, i32) = (880, 1039);
pub const BAR_HALF: u32 = 421;
pub const BAR_FILLED: (u32, u32) = (287, 158);

/// A client frame composed from real captures, with where every piece went.
pub struct Client {
    pub frame: Rgba,
    pub index: usize,
    pub chat: usize,
    pub places: Vec<(Piece, Rect)>,
}

/// The real EXP strip (`rozero_bar_lv53.png`, 1920 wide) with its bars painted to the shares
/// `base` and `job`, the way the client draws them (blue line and orange/cyan fill where filled).
pub fn painted_strip(base: f64, job: f64) -> Rgba {
    let mut s = fixture("rozero_bar_lv53.png");
    let (top, l, lx0, lx1, r) = (17u32, BAR_FRAME.0 as u32, BAR_LABEL.0 as u32, BAR_LABEL.1 as u32, BAR_FRAME.1 as u32);
    let w = s.w;
    let mut set = |x: u32, y: u32, c: [u8; 3]| {
        let i = ((y * w + x) * 4) as usize;
        s.data[i..i + 3].copy_from_slice(&c);
    };
    let (bf, jf) = ((base * BAR_HALF as f64).round() as u32, (job * BAR_HALF as f64).round() as u32);
    for x in l + 1..lx0 {
        let filled = x >= lx0 - bf;
        set(x, top, if filled { [24, 24, 165] } else { [34, 34, 34] });
        for y in top + 1..24 {
            set(x, y, if filled { [255, 173, 33] } else { [20, 18, 15] });
        }
    }
    for x in lx1 + 1..r {
        let filled = x <= lx1 + jf;
        set(x, top, if filled { [24, 24, 165] } else { [34, 34, 34] });
        for y in top + 1..24 {
            set(x, y, if filled { [123, 222, 231] } else { [20, 18, 15] });
        }
    }
    s
}

/// What `rozero::read_bars` must report for a strip with `filled` bar pixels (base, job), centred
/// on a client `w` wide whose bottom rows are covered up to column `cover` (the chat window):
/// `None` when the label is hidden, else the shares whose fill end is visible.
pub fn expected_bars(w: u32, cover: Option<i32>, filled: (u32, u32)) -> Option<(Option<f64>, Option<f64>)> {
    let (wi, cx) = (w as i32, w as i32 / 2);
    let hidden = |x: i32| x < 0 || x >= wi || cover.is_some_and(|c| x <= c);
    // The label is centred like in the capture (columns 880..=1039 of 1920).
    let (label_l, label_r) = (cx - (960 - BAR_LABEL.0), cx + (BAR_LABEL.1 - 960));
    let visible_label = (label_l..=label_r).filter(|&x| !hidden(x)).count();
    if visible_label < 40 {
        return None;
    }
    let len = BAR_HALF as f64;
    // Each bar runs outward from the label; its fill end shows when the pixel after the fill
    // does (the first empty one, or the frame column of a full bar).
    let base = (!hidden(label_l - 1) && !hidden(label_l - 1 - filled.0 as i32)).then(|| filled.0 as f64 / len);
    let job = (!hidden(label_r + 1) && !hidden(label_r + 1 + filled.1 as i32)).then(|| filled.1 as f64 / len);
    Some((base, job))
}

impl Client {
    /// Client `index` (0..10) at `w`x`h`, its chat showing `CHATS[chat]`. `chat_up` lifts the
    /// chat window off the bottom edge, so it does not cover the EXP strip.
    pub fn compose(index: usize, w: u32, h: u32, chat: usize, chat_up: bool) -> Client {
        Self::compose_with_strip(index, w, h, chat, chat_up, &fixture("rozero_bar_lv53.png"))
    }

    /// Like [`compose`](Self::compose) with another EXP strip (1920 wide, as captured).
    pub fn compose_with_strip(index: usize, w: u32, h: u32, chat: usize, chat_up: bool, strip: &Rgba) -> Client {
        let mut frame = world(w, h);
        let mut places = Vec::new();
        let (wi, hi) = (w as i32, h as i32);
        let mut put = |frame: &mut Rgba, piece: Piece, img: &Rgba, x: i32, y: i32| {
            paste(frame, img, x, y);
            places.push((piece, Rect::new(x, y, img.w, img.h)));
        };
        let camera = fixture("mobbars_brutalus.png");
        put(&mut frame, Piece::Camera, &camera, wi / 2 - camera.w as i32 / 2, hi / 2 - camera.h as i32 / 2);
        // Free windows stay where the player left them, pushed back on screen when the client is
        // smaller: the inventory right of centre, the equipment window left of it.
        let inv = fixture("inventory_bianca.png");
        let inv_x = (wi - inv.w as i32 - 40).min(wi / 2 + 200).max(0);
        put(&mut frame, Piece::Inventory, &inv, inv_x, (hi / 2 + 60).min(hi - inv.h as i32 - 300).max(250));
        let equip = fixture("portrait_equip0.png");
        put(&mut frame, Piece::Equipment, &equip, (wi / 2 - 200 - equip.w as i32).max(0), (hi / 2 + 120).min(hi - equip.h as i32 - 300).max(250));
        let strip = strip.crop(STRIP_SRC_X as i32, 0, STRIP_W, 24);
        put(&mut frame, Piece::Strip, &strip, wi / 2 - 960 + STRIP_SRC_X as i32, hi - 24);
        let chat_img = fixture(CHATS[chat].0);
        put(&mut frame, Piece::Chat, &chat_img, 0, hi - chat_img.h as i32 - if chat_up { 40 } else { 0 });
        let hud = fixture(&format!("hud_win{index}.png"));
        put(&mut frame, Piece::Hud, &hud, wi - hud.w as i32, 0);
        // Name line and, where captured, the HP and SP lines of the same window below it. The
        // window itself is about 290 px wide; the capture right of it is map.
        let info = fixture(&format!("header_win{index}.png")).crop(0, 0, INFO_W, 48);
        paste(&mut frame, &info, 0, 0);
        let mut info_h = info.h;
        if let Some(v) = VITALS.iter().find(|v| v.0 == index) {
            let vit = fixture(&format!("vitals_win{}.png", v.0));
            paste(&mut frame, &vit.crop(0, 21, vit.w, vit.h - 21), 0, 21);
            info_h = vit.h;
        }
        places.push((Piece::Info, Rect::new(0, 0, INFO_W, info_h)));
        Client { frame, index, chat, places }
    }

    /// Last column of the bottom rows the chat window covers, if it reaches down there.
    pub fn strip_cover(&self) -> Option<i32> {
        let chat = self.place(Piece::Chat);
        (chat.y + chat.h as i32 > self.frame.h as i32 - 24).then(|| chat.x + chat.w as i32 - 1)
    }

    pub fn place(&self, piece: Piece) -> Rect {
        self.places.iter().find(|p| p.0 == piece).unwrap().1
    }

    /// Whether `area` (frame coordinates) of `piece` is on screen and no later piece covers it.
    pub fn clear(&self, piece: Piece, area: Rect) -> bool {
        let at = self.places.iter().position(|p| p.0 == piece).unwrap();
        area.inside(self.frame.w, self.frame.h) && self.places[at + 1..].iter().all(|(_, r)| !r.overlaps(&area))
    }

    /// Area of `piece` given in the piece's own coordinates.
    pub fn area(&self, piece: Piece, x: i32, y: i32, w: u32, h: u32) -> Rect {
        let p = self.place(piece);
        Rect::new(p.x + x, p.y + y, w, h)
    }
}

/// What other client and Windows settings do to the captured picture.
pub mod render {
    use grindwatch::imageops::Rgba;

    /// How a 16-bit colour mode reaches a 32-bit capture.
    #[derive(Clone, Copy, Debug)]
    pub enum Depth16 {
        /// R5 G6 B5, the low bits zero-filled (`156 -> 152`).
        Rgb565Zero,
        /// R5 G6 B5, expanded by bit replication (`159 -> 156`), as the GPU converts textures.
        Rgb565Replicate,
        /// X1 R5 G5 B5 (colour-keyed textures), zero-filled.
        Rgb555Zero,
    }

    fn quantise(v: u8, bits: u32, replicate: bool) -> u8 {
        let q = v >> (8 - bits);
        let up = q << (8 - bits);
        if replicate {
            up | (q >> (2 * bits - 8))
        } else {
            up
        }
    }

    /// The picture as the client draws it in 16-bit colour.
    pub fn depth16(img: &Rgba, mode: Depth16) -> Rgba {
        let (bits, replicate) = match mode {
            Depth16::Rgb565Zero => ([5, 6, 5], false),
            Depth16::Rgb565Replicate => ([5, 6, 5], true),
            Depth16::Rgb555Zero => ([5, 5, 5], false),
        };
        let mut out = img.clone();
        for p in out.data.chunks_exact_mut(4) {
            for c in 0..3 {
                p[c] = quantise(p[c], bits[c], replicate);
            }
        }
        out
    }

    /// Softened edges, as forced anti-aliasing or texture filtering leave them: every pixel takes
    /// `amount` of its value from its four neighbours.
    pub fn soften(img: &Rgba, amount: f32) -> Rgba {
        let (w, h) = (img.w as i32, img.h as i32);
        let at = |x: i32, y: i32, c: usize| img.data[((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) * 4) as usize + c] as f32;
        let mut out = img.clone();
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    let around = at(x - 1, y, c) + at(x + 1, y, c) + at(x, y - 1, c) + at(x, y + 1, c);
                    let v = at(x, y, c) * (1.0 - amount) + around * amount / 4.0;
                    out.data[((y * w + x) * 4) as usize + c] = v.round() as u8;
                }
            }
        }
        out
    }

    /// Windows' bitmap stretching of a DPI-unaware client by `scale` (1.25 for 125 %): bilinear,
    /// pixel centres mapped onto each other.
    pub fn stretch(img: &Rgba, scale: f32) -> Rgba {
        let (w, h) = ((img.w as f32 * scale).round() as u32, (img.h as f32 * scale).round() as u32);
        let (fx, fy) = (img.w as f32 / w as f32, img.h as f32 / h as f32);
        let mut out = Rgba::new(w, h);
        let px = |x: u32, y: u32, c: usize| img.data[((y * img.w + x) * 4) as usize + c] as f32;
        for y in 0..h {
            let sy = ((y as f32 + 0.5) * fy - 0.5).clamp(0.0, (img.h - 1) as f32);
            let (y0, ty) = (sy.floor() as u32, sy.fract());
            let y1 = (y0 + 1).min(img.h - 1);
            for x in 0..w {
                let sx = ((x as f32 + 0.5) * fx - 0.5).clamp(0.0, (img.w - 1) as f32);
                let (x0, tx) = (sx.floor() as u32, sx.fract());
                let x1 = (x0 + 1).min(img.w - 1);
                let i = ((y * w + x) * 4) as usize;
                for c in 0..3 {
                    let top = px(x0, y0, c) * (1.0 - tx) + px(x1, y0, c) * tx;
                    let bottom = px(x0, y1, c) * (1.0 - tx) + px(x1, y1, c) * tx;
                    out.data[i + c] = (top * (1.0 - ty) + bottom * ty).round() as u8;
                }
                out.data[i + 3] = 255;
            }
        }
        out
    }
}
