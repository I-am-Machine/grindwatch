//! Leech-Modus: a character that sits hidden (Cloaking, Hiding) on a map while its party hunts,
//! and gets EXP from the party's share. A switch per character in its row of the overview. While
//! it is on, the tracker sounds an alarm:
//!
//! - every time a monster attacks the character, also when the attack misses;
//! - the moment the character is no longer hidden.
//!
//! The user (07.12.2026): "bau sofort einen leechmodus für Mafioso, jedesmal sobald ein monster
//! ihn angriff (auch wenn es dabei misst) soll es ein alarm geben und ein alarm sobald er nicht
//! mehr im cloak ist". Mafioso, an Assassin, sat cloaked on Clock Tower B4F in a party share and
//! died there again and again: a monster found him and took his HP from half to nothing in about
//! a minute (debug/tod-protokoll.txt, 03.12. to 07.12.), no one noticed in time.
//!
//! What tells an attack:
//! - the game's "Miss" over the character (`find_miss`): the picture `msg.spr` of the client's
//!   `data\sprite\이팩트`, its first frame, rising from the character's head. Most attacks on an
//!   Assassin miss, and a miss changes nothing else on the screen;
//! - its HP going down (a hit);
//! - a line of the battle log about damage the character took (`hits`), if the player shows
//!   those (the user's characters do not).
//!
//! What tells the cloak: the game's own line in the chat when it starts and when it ends
//! (`MSI_ENST_CLOAKING` "Cloaking initiated.", `MSI_DSST_CLOAKING` "Cloaking canceled.", and the
//! same for Hiding, in every language of the client's `msgstringtable_ml.csv`). The game writes
//! the own character's state lines without a name in front and a party member's with its name
//! in brackets ("[-Sandra-]Speed has increased."), so lines with another name are not his.
//!
//! The "Miss" reading was measured on the death clips of the user's PC (43 clips of 5
//! characters, 15 s each at half the window's size, 07.12.2026) and on 367 day pictures of all
//! players at full size: 58 of 60 clip frames with a find (a sample) showed a real "Miss", the
//! other two a town's wall; of the day pictures 3 real ones and one skill name ("Indulge !!").
//! Both are too short for the word's shape and are left out since. The clips are blurred: there
//! a "Miss" is found only in some of the frames it shows in; the tracker's own pictures are
//! sharp (the day pictures' were found). Not looked for in a town.

use crate::imageops::Rgba;
use std::sync::OnceLock;

/// The first frame of the client's `msg.spr`: "Miss" (49 x 16), as its palette has it: `#`
/// white, `=` (237, 237, 255), `+` (206, 204, 224), `-` (175, 167, 193), `.` black (its shadow),
/// `,` (41, 55, 37), blank transparent.
pub const MISS_ART: [&str; 16] = [
    "######      ######   ###                         ",
    " .####.     ####...  ###+                        ",
    "  ####+    +####.    ###..                       ",
    "  #####.   #####.     ...                        ",
    "  #####.   #####.    +##     #######    #######  ",
    "  ##.##+  +#.###.  #####.   ###....##  ###....## ",
    "  ##.###. ##.###.   .###.   ###.   ##. ###.   ##.",
    "  ##.###. ##.###.    ###.   +####   .. #####   ..",
    "  ##. #####..###.    ###.    +#####     +#####   ",
    "  ##. #####. ###.    ###.     .+====     .+====  ",
    "  ==. =====. ===.    ===.       .+===      .+=== ",
    "  ==.  ===.. ===.    ===.  ++     +++.++     +++.",
    "  ++.  +++.  +++.    +++.  +++   ++++.+++   ++++.",
    "  ++.  +++.  +++.    +++.   ++++++++.. ++++++++..",
    "++++++  ...+++++++ +++++++   .--++...   .--++... ",
    " ......     ....... .......    ,,..       ,,..   ",
];

/// The colour of each sign of [`MISS_ART`].
fn art_colour(c: char) -> Option<[u8; 3]> {
    Some(match c {
        '#' => [255, 255, 255],
        '=' => [237, 237, 255],
        '+' => [206, 204, 224],
        '-' => [175, 167, 193],
        '.' => [0, 0, 0],
        ',' => [41, 55, 37],
        _ => return None,
    })
}

/// Size of the picture.
const ART_W: usize = 49;
const ART_H: usize = 16;

/// A pixel of the word is at least this bright (letters drawn over anything, blurred by a
/// smaller picture: the lavender bottom rows come to about 160).
const BRIGHT: f32 = 150.0;
/// Height of the word, as a share of the window's height: measured 1.25 % to 1.9 % (9 to 14
/// pixels in 720, 19 in 1440); a smaller find was a piece of a wall, of a town's floor or of a
/// skill name.
const WORD_H_MIN: f64 = 0.0095;
const WORD_H_MAX: f64 = 0.035;
/// Width of the word to its height: 2.7 to 3.3 when it stands alone; a skill name of the same
/// height was 2.25, a piece of a town's wall 2.33.
const WORD_RATIO: (f64, f64) = (2.5, 3.8);
/// One letter (a part of bright pixels) is at most this high or wide, as a share of the window's
/// height.
const PART_MAX: f64 = 0.056;
/// The picture scaled to the word compares at least this well (ZNCC over its pixels): the real
/// words scored 0.58 to 0.9, blurred and over every kind of ground.
const SCORE_MIN: f32 = 0.55;

/// Where the "Miss" over the character shows in a window `w` x `h`: the character stands in the
/// middle of the picture (the camera follows it), the word starts at its head, right of the
/// middle, and rises about a head's height. (x, y, width, height).
pub fn miss_area(w: u32, h: u32) -> Option<(i32, i32, u32, u32)> {
    if w < 200 || h < 200 {
        return None;
    }
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let x0 = (cx - 0.15 * w as f64) as i32;
    let y0 = (cy - 0.32 * h as f64) as i32;
    let x1 = (cx + 0.22 * w as f64) as i32;
    let y1 = (cy + 0.02 * h as f64) as i32;
    Some((x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// A "Miss" found: its place in the picture searched, its size and how well it compared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Miss {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub score: f32,
}

fn luma(r: u8, g: u8, b: u8) -> f32 {
    0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32
}

/// The picture as brightness and coverage (0 or 1), row by row.
fn art() -> &'static (Vec<f32>, Vec<f32>) {
    static A: OnceLock<(Vec<f32>, Vec<f32>)> = OnceLock::new();
    A.get_or_init(|| {
        let mut lum = vec![0.0; ART_W * ART_H];
        let mut cover = vec![0.0; ART_W * ART_H];
        for (y, row) in MISS_ART.iter().enumerate() {
            for (x, c) in row.chars().enumerate() {
                if let Some([r, g, b]) = art_colour(c) {
                    lum[y * ART_W + x] = luma(r, g, b);
                    cover[y * ART_W + x] = 1.0;
                }
            }
        }
        (lum, cover)
    })
}

/// The weights of a bilinear resampling of `n_in` pixels to `n_out`, as the image library of
/// the measurements (Pillow) does it: when shrinking, the triangle widens with the scale, so every
/// source pixel counts (a plain four-neighbour bilinear skipped rows of the letters and scored the
/// real words of a 720 window under the limit). Per output pixel: the first source pixel and the
/// weights from there, summing to 1.
fn weights(n_in: usize, n_out: usize) -> Vec<(usize, Vec<f32>)> {
    let scale = n_in as f64 / n_out as f64;
    let fs = scale.max(1.0);
    (0..n_out)
        .map(|o| {
            let center = (o as f64 + 0.5) * scale;
            let lo = ((center - fs + 0.5) as i64).max(0) as usize;
            let hi = ((center + fs + 0.5) as i64).min(n_in as i64).max(lo as i64) as usize;
            let mut w: Vec<f64> = (lo..hi).map(|i| (1.0 - ((i as f64 - center + 0.5) / fs).abs()).max(0.0)).collect();
            let sum: f64 = w.iter().sum();
            if sum > 0.0 {
                w.iter_mut().for_each(|v| *v /= sum);
            }
            (lo, w.into_iter().map(|v| v as f32).collect())
        })
        .collect()
}

/// `src` (`sw` x `sh`) resampled to `tw` x `th`, first along the rows, then down the columns.
fn resample(src: &[f32], sw: usize, sh: usize, tw: usize, th: usize) -> Vec<f32> {
    let (wx, wy) = (weights(sw, tw), weights(sh, th));
    let mut rows = vec![0.0f32; tw * sh];
    for y in 0..sh {
        for (x, (lo, w)) in wx.iter().enumerate() {
            rows[y * tw + x] = w.iter().enumerate().map(|(k, &f)| f * src[y * sw + lo + k]).sum();
        }
    }
    let mut out = vec![0.0f32; tw * th];
    for (y, (lo, w)) in wy.iter().enumerate() {
        for x in 0..tw {
            out[y * tw + x] = w.iter().enumerate().map(|(k, &f)| f * rows[(lo + k) * tw + x]).sum();
        }
    }
    out
}

/// The picture scaled to `tw` x `th` (bilinear, see [`weights`]): brightness of its covered
/// pixels (the colours weighted by coverage, as for a picture with transparency), and whether a
/// pixel is covered at least half.
fn scaled(tw: usize, th: usize) -> (Vec<f32>, Vec<bool>) {
    let (lum, cover) = art();
    let lit: Vec<f32> = lum.iter().zip(cover).map(|(l, c)| l * c).collect();
    let a = resample(cover, ART_W, ART_H, tw, th);
    let la = resample(&lit, ART_W, ART_H, tw, th);
    let l = a.iter().zip(&la).map(|(&a, &la)| if a > 0.0 { la / a } else { 0.0 }).collect();
    let m = a.iter().map(|&a| a >= 0.5).collect();
    (l, m)
}

/// ZNCC of the picture `pic` (`w` wide) at (`ox`, `oy`) against the scaled picture over its
/// covered pixels.
fn zncc(pic: &[f32], w: usize, ox: usize, oy: usize, tl: &[f32], tm: &[bool], tw: usize) -> f32 {
    let (mut n, mut sp, mut st) = (0.0f32, 0.0f32, 0.0f32);
    for (i, (&t, &on)) in tl.iter().zip(tm).enumerate() {
        if on {
            n += 1.0;
            sp += pic[(oy + i / tw) * w + ox + i % tw];
            st += t;
        }
    }
    if n < 20.0 {
        return 0.0;
    }
    let (mp, mt) = (sp / n, st / n);
    let (mut spt, mut spp, mut stt) = (0.0f32, 0.0f32, 0.0f32);
    for (i, (&t, &on)) in tl.iter().zip(tm).enumerate() {
        if on {
            let p = pic[(oy + i / tw) * w + ox + i % tw] - mp;
            let t = t - mt;
            spt += p * t;
            spp += p * p;
            stt += t * t;
        }
    }
    let d = (spp * stt).sqrt();
    if d > 0.0 {
        spt / d
    } else {
        0.0
    }
}

/// The parts of bright pixels (8 neighbours) of a `w` x `h` mask: their boxes (x0, y0, x1, y1),
/// end exclusive.
fn parts(mask: &[bool], w: usize, h: usize) -> Vec<(usize, usize, usize, usize)> {
    let mut seen = vec![false; mask.len()];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if mask[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        out.push((x0, y0, x1, y1));
    }
    out
}

/// The game's "Miss" words in `img` (a grab of [`miss_area`] of a window `win_h` high), best
/// first, each once.
///
/// The bright parts of the picture are its letters; parts side by side on one line make a
/// word; a word of the right height and shape is compared with the client's picture scaled to
/// it.
pub fn find_miss(img: &Rgba, win_h: u32) -> Vec<Miss> {
    let (w, h) = (img.w as usize, img.h as usize);
    if w < 8 || h < 8 {
        return Vec::new();
    }
    let lum: Vec<f32> = img.data.chunks_exact(4).map(|c| luma(c[0], c[1], c[2])).collect();
    let mask: Vec<bool> = lum.iter().map(|&l| l >= BRIGHT).collect();
    let win_h = win_h.max(1) as f64;
    let part_max = (PART_MAX * win_h).max(8.0) as usize;
    let mut letters: Vec<(usize, usize, usize, usize)> = parts(&mask, w, h)
        .into_iter()
        .filter(|&(x0, y0, x1, y1)| (3..=part_max).contains(&(y1 - y0)) && x1 - x0 <= part_max)
        .collect();
    letters.sort();
    let (hmin, hmax) = (WORD_H_MIN * win_h, WORD_H_MAX * win_h);
    let mut found: Vec<Miss> = Vec::new();
    for (k, &(x0, y0, x1, y1)) in letters.iter().enumerate() {
        let lh = y1 - y0;
        if (lh as f64) < 0.5 * hmin {
            continue;
        }
        // The letters to its right on its line.
        let (mut right, mut top, mut bottom) = (x1, y0, y1);
        for &(a0, b0, a1, b1) in &letters[k + 1..] {
            if a0 as f64 > right as f64 + (lh as f64 * 0.6).max(3.0) {
                break;
            }
            let over = bottom.min(b1) as i64 - top.max(b0) as i64;
            if over as f64 >= 0.4 * lh.min(b1 - b0) as f64 {
                right = right.max(a1);
                top = top.min(b0);
                bottom = bottom.max(b1);
            }
        }
        let (ww, wh) = ((right - x0) as f64, (bottom - top) as f64);
        if wh < hmin || wh > hmax || ww < WORD_RATIO.0 * wh || ww > WORD_RATIO.1 * wh {
            continue;
        }
        let (sx, sy) = (ww / ART_W as f64, wh / ART_H as f64);
        if !(0.6..1.6).contains(&(sx / sy)) {
            continue;
        }
        let (tw, th) = ((ART_W as f64 * sx).round().max(4.0) as usize, (ART_H as f64 * sy).round().max(4.0) as usize);
        let (tl, tm) = scaled(tw, th);
        let mut best: Option<Miss> = None;
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let (ox, oy) = (x0 as i32 + dx, top as i32 + dy);
                if ox < 0 || oy < 0 || ox as usize + tw > w || oy as usize + th > h {
                    continue;
                }
                let s = zncc(&lum, w, ox as usize, oy as usize, &tl, &tm, tw);
                if best.is_none_or(|b| s > b.score) {
                    best = Some(Miss { x: ox, y: oy, w: tw as u32, h: th as u32, score: s });
                }
            }
        }
        if let Some(b) = best.filter(|b| b.score >= SCORE_MIN) {
            found.push(b);
        }
    }
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut keep: Vec<Miss> = Vec::new();
    for m in found {
        if keep.iter().all(|k| (m.x - k.x).unsigned_abs() > m.w / 2 || (m.y - k.y).unsigned_abs() > m.h) {
            keep.push(m);
        }
    }
    keep
}

/// The words of the game's lines when hiding starts or ends (letters only, lower case, accents
/// dropped as `parser::plain` does), and whether the character is hidden after it. From
/// `MSI_ENST_CLOAKING`, `MSI_DSST_CLOAKING`, `MSI_ENST_HIDING` and `MSI_DSST_HIDING` of the
/// client's table, in its languages with Latin letters: English, German, French, Spanish (two),
/// Portuguese, Indonesian, Turkish.
const HIDE_LINES: [(&str, bool); 30] = [
    ("cloakinginitiated", true),
    ("cloakingcanceled", false),
    ("hidinginitiated", true),
    ("hidingcanceled", false),
    ("tarnungstatusaktiviert", true),
    ("tarnungstatusaufgehoben", false),
    ("versteckenstatusaktiviert", true),
    ("versteckenstatusaufgehoben", false),
    ("etatfurtiviteactive", true),
    ("etatfurtiviteannule", false),
    ("etatdissimulationactive", true),
    ("etatdissimulationannule", false),
    ("sehaactivadoocultamiento", true),
    ("sehadesactivadoocultamiento", false),
    ("sehaactivadoocultarse", true),
    ("sehadesactivadoocultarse", false),
    ("secretismoiniciado", true),
    ("secretismocancelado", false),
    ("ocultamientoiniciado", true),
    ("ocultamientocancelado", false),
    ("furtividadeiniciada", true),
    ("furtividadecancelada", false),
    ("esconderijoiniciado", true),
    ("esconderijocancelado", false),
    ("dalamstatuscloaking", true),
    ("statuscloakingdihilangkan", false),
    ("dalamstatushiding", true),
    ("statushidingdihilangkan", false),
    ("gizlenmedurumundasiniz", true),
    ("gizlenmedurumusonaerdi", false),
];
/// The Turkish lines of Hiding, beside those of Cloaking.
const HIDE_LINES_TR: [(&str, bool); 2] = [("hidingdurumundasiniz", true), ("hidingdurumusonaerdi", false)];

/// OCR slips allowed in a line's words: one per six letters, at most three.
fn slips(len: usize) -> usize {
    (len / 6).clamp(1, 3)
}

/// What a chat line says about hiding: the name in brackets before it (a party member's line;
/// `None` for the own character's), and whether the character is hidden from then on. `None`
/// for any other line.
pub fn hide_line(line: &str) -> Option<(Option<String>, bool)> {
    let line = line.trim();
    let (name, rest) = match line.strip_prefix(['[', '(', '{']) {
        Some(after) => {
            let end = after.find([']', ')', '}'])?;
            (Some(after[..end].trim().to_string()), &after[end + 1..])
        }
        None => (None, line),
    };
    let words: String = rest.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).map(crate::parser::plain).collect();
    if words.len() < 8 {
        return None;
    }
    let mut best: Option<(usize, bool)> = None;
    for &(text, on) in HIDE_LINES.iter().chain(&HIDE_LINES_TR) {
        let d = strsim::osa_distance(&words, text);
        if d <= slips(text.len()) && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, on));
        }
    }
    best.map(|(_, on)| (name, on))
}

/// Why the alarm sounded.
#[derive(Clone, Debug, PartialEq)]
pub enum Alarm {
    /// A monster attacked: a "Miss" over the character.
    Missed,
    /// It took this much damage (its HP fell, or a battle log line).
    Hit(u32),
    /// It is no longer hidden.
    Uncloaked,
}

/// No second attack alarm within this many seconds: one "Miss" shows for about a second (two or
/// three looks of the tracker), and its HP falls with the hit's damage number.
pub const ATTACK_GAP: f64 = 1.2;

/// A "Miss" rises over the character for up to this many seconds after it showed. One seen again
/// in that time in its column (within [`FLOAT_DX`] pixels) and not lower than before is the same
/// word risen, not another attack: Mafioso's first evening (07.12.2026) logged 20 alarms in 66 s,
/// some of them sighted only high up, where the same word had been half a second earlier.
pub const FLOAT_SECS: f64 = 2.0;
pub const FLOAT_DX: i32 = 8;
/// A risen word stands at most this many pixels lower than before (the reads jitter).
pub const FLOAT_DOWN: i32 = 4;

/// The characters in the leech mode as the engine last saw their switches (see `sound`: a leech
/// alarm plays only for one of them).
static WATCHED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The engine tells whether character `name` is in the leech mode now.
pub fn mark(name: &str, on: bool) {
    let mut w = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
    let has = w.iter().any(|n| n == name);
    if on && !has {
        w.push(name.to_string());
    } else if !on && has {
        w.retain(|n| n != name);
    }
}

/// The characters in the leech mode.
pub fn watched() -> Vec<String> {
    WATCHED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What one look at a leech brought.
#[derive(Clone, Debug, Default)]
pub struct Look {
    /// Its HP (current, highest), when read this time.
    pub hp: Option<(u32, u32)>,
    /// "Miss" words over it, where (x, y in the picture searched).
    pub misses: Vec<(i32, i32)>,
    /// Damage it took by the battle log's lines.
    pub hit_lines: Vec<u32>,
    /// Lines about its hiding: hidden from then on or not, in order.
    pub hide: Vec<bool>,
}

/// One leech's watch.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    /// Hidden by the last line about it; `None` before one.
    pub hidden: Option<bool>,
    /// The last HP read (current, highest).
    hp: Option<(u32, u32)>,
    /// The "Miss" words of the last [`FLOAT_SECS`]: when and where (x, y) each was seen last. One
    /// seen again in its column, risen or standing, is the same one.
    misses: Vec<(f64, i32, i32)>,
    /// When the attack alarm last sounded, and when it was last attacked.
    rang: Option<f64>,
    pub attacked: Option<f64>,
}

impl Watch {
    /// Takes a look at `now` (seconds) and gives the alarms it brings.
    pub fn look(&mut self, now: f64, look: &Look) -> Vec<Alarm> {
        let mut out = Vec::new();
        // Hiding: the newest line decides; ending it alarms, however it came.
        for &on in &look.hide {
            if !on {
                out.push(Alarm::Uncloaked);
            }
            self.hidden = Some(on);
        }
        if out.len() > 1 {
            out.truncate(1);
        }
        let mut attack: Option<Alarm> = None;
        // HP down: a hit. Not from a dead character (HP 0 or 1) or a new highest HP (level up,
        // a buff ending).
        if let Some((cur, max)) = look.hp {
            if let Some((was, was_max)) = self.hp {
                if max == was_max && cur < was && cur > 1 {
                    attack = Some(Alarm::Hit(was - cur));
                }
            }
            self.hp = Some((cur, max));
        }
        if let Some(&dmg) = look.hit_lines.iter().max() {
            attack = Some(Alarm::Hit(dmg));
        }
        // A "Miss" that is not one of the last seconds risen further (another one, or the first
        // sight of one).
        self.misses.retain(|&(t, _, _)| now - t <= FLOAT_SECS);
        let same = |&(x, y): &(i32, i32), &(_, sx, sy): &(f64, i32, i32)| (x - sx).abs() <= FLOAT_DX && y <= sy + FLOAT_DOWN;
        let new_miss = look.misses.iter().any(|m| !self.misses.iter().any(|s| same(m, s)));
        for &(x, y) in &look.misses {
            // The sighting replaces the one it continues.
            self.misses.retain(|s| !same(&(x, y), s));
            self.misses.push((now, x, y));
        }
        if attack.is_none() && new_miss {
            attack = Some(Alarm::Missed);
        }
        if let Some(a) = attack {
            self.attacked = Some(now);
            if self.rang.is_none_or(|t| now - t >= ATTACK_GAP) {
                self.rang = Some(now);
                out.push(a);
            }
        }
        out
    }
}

/// Samples per second of the sounds.
const RATE: u32 = 22_050;

fn wav(samples: &[f32]) -> Vec<u8> {
    let n = samples.len();
    let data = (2 * n) as u32;
    let mut w = Vec::with_capacity(44 + 2 * n);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    for v in samples {
        w.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    w
}

/// Tones one after the other: (frequency, seconds, pause after), each with a soft start and end
/// and a little of its octave, so it cuts through the game's sounds; `harsh`: the odd overtones of
/// a square wave instead, a buzz.
fn tones(seq: &[(f32, f32, f32)], loud: f32, harsh: bool) -> Vec<u8> {
    let total: f32 = seq.iter().map(|(_, d, p)| d + p).sum();
    let mut s = vec![0.0f32; (total * RATE as f32) as usize + 1];
    let tau = std::f32::consts::TAU;
    let mut at = 0.0;
    for &(f, d, p) in seq {
        let start = (at * RATE as f32) as usize;
        let n = (d * RATE as f32) as usize;
        for j in 0..n {
            let t = j as f32 / RATE as f32;
            let env = (t / 0.008).min(1.0) * ((d - t) / 0.02).clamp(0.0, 1.0);
            if let Some(v) = s.get_mut(start + j) {
                let wave = if harsh {
                    [1.0f32, 3.0, 5.0, 7.0].iter().map(|k| (tau * k * f * t).sin() / k).sum::<f32>()
                } else {
                    (tau * f * t).sin() + 0.3 * (tau * 2.0 * f * t).sin()
                };
                *v += loud * env * wave;
            }
        }
        at += d + p;
    }
    wav(&s)
}

/// The attack alarm: four quick low buzzes (D#5 as a square wave), about half a second. Until
/// 1.3.334 three short high beeps, which the user took for the mini boss chime (07.12.2026).
pub fn attack_sound() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(|| tones(&[(622.3, 0.08, 0.04), (622.3, 0.08, 0.04), (622.3, 0.08, 0.04), (622.3, 0.08, 0.04)], 0.5, true))
}

/// The cloak alarm: a falling three-tone call, twice, about 1.6 s: something else than the
/// attack's beeps and the mini boss chime.
pub fn uncloak_sound() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(|| {
        let call = [(1318.5, 0.18, 0.03), (987.8, 0.18, 0.03), (659.3, 0.3, 0.12)];
        let twice: Vec<(f32, f32, f32)> = call.iter().chain(call.iter()).copied().collect();
        tones(&twice, 0.6, false)
    })
}

/// Plays the sound of an alarm of character `who` without waiting for it (through `sound`, which
/// checks the switch and writes the line of `debug/ton-protokoll.txt`). The cloak alarm wins over
/// an attack's buzz of the same moment. True when it played.
pub fn play(alarm: &Alarm, who: &str, why: &str) -> bool {
    let s = match alarm {
        Alarm::Uncloaked => crate::sound::Sound::LeechUncloak,
        _ => crate::sound::Sound::LeechAttack,
    };
    crate::sound::play(s, who, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Rgba {
        crate::imageops::load_png_rgba(&crate::testdata::path().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// The picture is the client's: drawn from `data.grf` it is the same, pixel for pixel.
    #[test]
    fn the_miss_picture_is_the_clients() {
        let Some(grf) = crate::testdata::game_grf() else { return };
        // "data\sprite\이팩트\msg.spr" with the folder's name in the client's code page (CP949).
        let mut name = b"data\\sprite\\".to_vec();
        name.extend_from_slice(&[0xc0, 0xcc, 0xc6, 0xd1, 0xc6, 0xae]);
        name.extend_from_slice(b"\\msg.spr");
        let mut g = crate::itemicons::Grf::open_where(&grf, &|n: &[u8]| n == name.as_slice()).expect("data.grf");
        let bytes = g.read_file(&name).expect("msg.spr");
        g.close();
        let spr = crate::sprite::parse_spr(&bytes).expect("spr");
        let p = &spr.pictures[0];
        assert_eq!((p.w as usize, p.h as usize), (ART_W, ART_H));
        for (y, row) in MISS_ART.iter().enumerate() {
            for (x, c) in row.chars().enumerate() {
                let px = p.px(x as u32, y as u32);
                match art_colour(c) {
                    Some(rgb) => assert_eq!((px[0], px[1], px[2], px[3] > 0), (rgb[0], rgb[1], rgb[2], true), "({x}, {y})"),
                    None => assert_eq!(px[3], 0, "({x}, {y}) transparent"),
                }
            }
        }
    }

    /// The word drawn by itself, at the sizes of the user's windows, over dark and over bright
    /// ground: found where it is, once.
    #[test]
    fn a_painted_miss_is_found() {
        for (scale, ground, win_h) in [(1.2f32, [30u8, 60, 70], 1440u32), (0.65, [40, 40, 40], 720), (1.0, [120, 110, 90], 1080), (0.8, [70, 50, 90], 960)] {
            let (w, h) = (360u32, 240u32);
            let mut img = Rgba::new(w, h);
            for c in img.data.chunks_exact_mut(4) {
                c.copy_from_slice(&[ground[0], ground[1], ground[2], 255]);
            }
            let (tw, th) = ((ART_W as f32 * scale).round() as usize, (ART_H as f32 * scale).round() as usize);
            let (ox, oy) = (150usize, 90usize);
            for y in 0..th {
                for x in 0..tw {
                    let (sx, sy) = ((x as f32 / scale) as usize, (y as f32 / scale) as usize);
                    let c = MISS_ART[sy.min(ART_H - 1)].chars().nth(sx.min(ART_W - 1)).unwrap();
                    if let Some(rgb) = art_colour(c) {
                        let i = ((oy + y) * w as usize + ox + x) * 4;
                        img.data[i..i + 3].copy_from_slice(&rgb);
                    }
                }
            }
            let found = find_miss(&img, win_h);
            assert_eq!(found.len(), 1, "scale {scale}: {found:?}");
            let m = found[0];
            assert!((m.x - ox as i32).abs() <= 2 && (m.y - oy as i32).abs() <= 2, "scale {scale}: {m:?}");
            // Painted pixel by pixel (nearest), not smoothed as the game draws it: small, that
            // costs some score, but it stays clear of the limit.
            assert!(m.score > SCORE_MIN + 0.1, "scale {scale}: {m:?}");
        }
    }

    /// Real pictures of the character's window, taken from the death clips of the user's PC
    /// (half the window's size: 960 x 720 of 1920 x 1440) and a day picture at full size: the
    /// "Miss" of a monster's attack over Mafioso and other characters is found, and nothing in
    /// the pictures without one.
    #[test]
    fn misses_in_real_pictures() {
        crate::skip_without_fixtures!();
        let dir = crate::testdata::path();
        let mut seen = 0;
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .expect("fixtures")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with("leech_") && n.ends_with(".png"))
            .collect();
        names.sort();
        for name in &names {
            // leech_miss_<what>_h<window height>.png / leech_kein_<what>_h<window height>.png
            let win_h: u32 = name.rsplit_once("_h").and_then(|(_, r)| r.trim_end_matches(".png").parse().ok()).unwrap_or_else(|| panic!("{name}: _h<Höhe> fehlt"));
            let found = find_miss(&fixture(name), win_h);
            if name.starts_with("leech_miss_") {
                assert!(!found.is_empty(), "{name}: kein Miss gefunden");
            } else {
                assert!(found.is_empty(), "{name}: {found:?}");
            }
            seen += 1;
        }
        assert!(seen >= 10, "Bilder fehlen: {seen}");
    }

    #[test]
    fn the_game_lines_about_hiding() {
        assert_eq!(hide_line("Cloaking initiated."), Some((None, true)));
        assert_eq!(hide_line("Cloaking canceled."), Some((None, false)));
        assert_eq!(hide_line("Cloaking canceled,"), Some((None, false)));
        assert_eq!(hide_line("Hiding Canceled."), Some((None, false)));
        assert_eq!(hide_line(" Tarnung-Status aufgehoben."), Some((None, false)));
        assert_eq!(hide_line("Tarnung-Status aktiviert."), Some((None, true)));
        assert_eq!(hide_line("État Furtivité annulé."), Some((None, false)));
        assert_eq!(hide_line("Se ha desactivado Ocultamiento."), Some((None, false)));
        assert_eq!(hide_line("Furtividade iniciada."), Some((None, true)));
        assert_eq!(hide_line("Status Cloaking dihilangkan."), Some((None, false)));
        assert_eq!(hide_line("Gizlenme durumu sona erdi."), Some((None, false)));
        // OCR slips, as the chat's lines come ("Normaqomedov", "Holycasincow").
        assert_eq!(hide_line("Cloakinq canceled."), Some((None, false)));
        assert_eq!(hide_line("CIoaking initiated."), Some((None, true)));
        // A party member's line names it.
        assert_eq!(hide_line("[Khabib_Normagomedov]Cloaking canceled."), Some((Some("Khabib_Normagomedov".into()), false)));
        // Other lines of the chat are none.
        for other in ["[-Sandra-]Speed has increased.", "[-Sandra-]Magnificat canceled.", "Blessing canceled.", "[Holycashcow]Speed has decreased,", "9724' EXP received", "Weapon has changed back to normal.", "Quagmire canceled.", ""] {
            assert_eq!(hide_line(other), None, "{other}");
        }
    }

    fn look(hp: Option<(u32, u32)>, misses: &[(i32, i32)], hide: &[bool]) -> Look {
        Look { hp, misses: misses.to_vec(), hit_lines: Vec::new(), hide: hide.to_vec() }
    }

    /// The user's case of 07.12.2026, 13:40: Mafioso sits cloaked, a monster's attacks miss
    /// (one "Miss" each, seen in two looks while it rises), then one hits for 527.
    #[test]
    fn every_attack_alarms_once() {
        let mut w = Watch::default();
        assert!(w.look(0.0, &look(Some((2866, 4996)), &[], &[true])).is_empty());
        assert_eq!(w.hidden, Some(true));
        // A miss, seen in two looks, rising: one alarm.
        assert_eq!(w.look(1.0, &look(Some((2866, 4996)), &[(130, 100)], &[])), [Alarm::Missed]);
        assert!(w.look(1.5, &look(Some((2866, 4996)), &[(131, 60)], &[])).is_empty());
        // The next attack, two seconds on: its own alarm.
        assert_eq!(w.look(3.0, &look(Some((2866, 4996)), &[(130, 100)], &[])), [Alarm::Missed]);
        // A hit: HP down.
        assert_eq!(w.look(5.0, &look(Some((2339, 4996)), &[], &[])), [Alarm::Hit(527)]);
        // HP coming back up, no attack: quiet.
        assert!(w.look(6.0, &look(Some((2400, 4996)), &[], &[])).is_empty());
        assert!(w.look(7.0, &look(None, &[], &[])).is_empty());
        // A hit read only in the battle log.
        assert_eq!(w.look(9.0, &Look { hit_lines: vec![345], ..Default::default() }), [Alarm::Hit(345)]);
        // Dead: HP 1 is no hit to alarm about (the death has its own message).
        assert!(w.look(12.0, &look(Some((1, 4996)), &[], &[])).is_empty());
        // A higher highest HP (level up) is no hit.
        assert!(w.look(14.0, &look(Some((800, 5100)), &[], &[])).is_empty());
    }

    #[test]
    fn leaving_the_cloak_alarms() {
        let mut w = Watch::default();
        assert!(w.look(0.0, &look(None, &[], &[true])).is_empty());
        assert_eq!(w.look(1.0, &look(None, &[], &[false])), [Alarm::Uncloaked]);
        assert_eq!(w.hidden, Some(false));
        // Cloaked again, and out again.
        assert!(w.look(2.0, &look(None, &[], &[true])).is_empty());
        assert_eq!(w.look(3.0, &look(None, &[], &[false, true, false])), [Alarm::Uncloaked]);
        // Its end is heard also when its start was not (the watch began while it was hidden).
        let mut fresh = Watch::default();
        assert_eq!(fresh.look(0.0, &look(None, &[], &[false])), [Alarm::Uncloaked]);
    }

    #[test]
    fn attacks_close_together_ring_once() {
        let mut w = Watch::default();
        assert_eq!(w.look(0.0, &look(None, &[(10, 10)], &[])), [Alarm::Missed]);
        assert!(w.look(0.5, &look(None, &[(200, 10)], &[])).is_empty(), "within the gap");
        assert_eq!(w.attacked, Some(0.5));
        // The next one at the head (lower than the risen word): its own alarm.
        assert_eq!(w.look(0.5 + ATTACK_GAP, &look(None, &[(10, 40)], &[])), [Alarm::Missed]);
    }

    /// One "Miss" rising over the character through four looks (as in Mafioso's log of
    /// 07.12.2026 17:29, 1920 x 1440: x 367 to 370, y 380 up to 221) is one attack, also when it
    /// is first seen high up; the next one at the head is the next attack.
    #[test]
    fn a_rising_miss_alarms_once() {
        let mut w = Watch::default();
        assert_eq!(w.look(0.0, &look(None, &[(368, 380)], &[])), [Alarm::Missed]);
        for (t, x, y) in [(0.5, 369, 330), (1.0, 368, 280), (1.5, 370, 230)] {
            assert!(w.look(t, &look(None, &[(x, y)], &[])).is_empty(), "{t}");
        }
        assert_eq!(w.look(2.5, &look(None, &[(368, 381)], &[])), [Alarm::Missed]);
        assert!(w.look(3.0, &look(None, &[], &[])).is_empty());
        // First seen high, then higher: one.
        assert_eq!(w.look(5.0, &look(None, &[(367, 240)], &[])), [Alarm::Missed]);
        assert!(w.look(5.5, &look(None, &[(369, 200)], &[])).is_empty());
        // Standing still a moment (the reads jitter a few pixels down): the same.
        assert!(w.look(6.0, &look(None, &[(368, 203)], &[])).is_empty());
        // Another column at the same time: another attack (after the gap).
        assert_eq!(w.look(6.5, &look(None, &[(368, 160), (420, 380)], &[])), [Alarm::Missed]);
        assert_eq!(w.attacked, Some(6.5));
    }

    #[test]
    fn the_engine_tells_who_is_a_leech() {
        mark("ZzLeechTest", true);
        mark("ZzLeechTest", true);
        assert_eq!(watched().iter().filter(|n| *n == "ZzLeechTest").count(), 1);
        mark("ZzLeechTest", false);
        assert!(!watched().iter().any(|n| n == "ZzLeechTest"));
    }

    #[test]
    fn the_sounds_are_wavs_that_sound() {
        for (w, secs) in [(attack_sound(), (0.4, 0.8)), (uncloak_sound(), (1.2, 2.0))] {
            assert_eq!(&w[0..4], b"RIFF");
            assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize, w.len() - 44);
            let samples: Vec<i16> = w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
            let s = samples.len() as f32 / RATE as f32;
            assert!((secs.0..secs.1).contains(&s), "{s} s");
            let peak = samples.iter().map(|v| v.unsigned_abs()).max().unwrap();
            assert!((10_000..32_767).contains(&peak), "{peak}");
            assert!(samples[0].unsigned_abs() < 500 && samples.last().unwrap().unsigned_abs() < 500);
        }
    }

    /// The attack alarm is a buzz in the low middle (its zero crossings), far below the mini
    /// boss chime's notes (880 to 1319 Hz) and the WoE pings: the user took the old high beeps
    /// for the chime (07.12.2026).
    #[test]
    fn the_attack_alarm_is_no_chime() {
        let w = attack_sound();
        let samples: Vec<i16> = w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        // The first buzz only (0.08 s), where it is loud.
        let first = &samples[(0.01 * RATE as f32) as usize..(0.07 * RATE as f32) as usize];
        let crossings = first.windows(2).filter(|p| (p[0] < 0) != (p[1] < 0)).count();
        let hz = crossings as f32 / 2.0 / (first.len() as f32 / RATE as f32);
        assert!((550.0..700.0).contains(&hz), "{hz} Hz");
    }
}
