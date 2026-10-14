//! The map a character is on, from its minimap. The game's own look prints the map name in a box
//! under the minimap (see `hud::map_label_box`); the classic look shows only the minimap and the
//! coordinates. Both draw the same minimap at the same place: the whole map, half transparent
//! over the game. Its shape (the darker parts against the rest) tells the maps apart whatever
//! shows through behind it, so a map whose name was read once next to its minimap is known again
//! by its minimap alone.

use crate::imageops::Rgba;
use serde::{Deserialize, Serialize};

/// The magnifier left of the coordinates under the minimap: `#` white, `.` not white, `?` either.
const MAGNIFIER: [&str; 12] = [
    "...####......",
    "..#??###.....",
    ".##....##....",
    "#?......?#...",
    "##......?#...",
    "##......##...",
    "##......?#...",
    ".#?....##....",
    "..#??###?#...",
    "...####.#?#..",
    ".........#?#.",
    "..........##.",
];
/// The minimap square (128 px) ends this far above the magnifier's top.
const SIDE: u32 = 128;
const ABOVE: u32 = 129;
/// Where the magnifier is looked for: this far from the top right corner.
const SEARCH: (u32, u32) = (420, 420);
/// Cells of the fingerprint per side (8 px each).
const GRID: usize = 16;
/// Fingerprints of one map from two clients differ by about 180 (sum over the cells of up to 64
/// pixels each); of two maps by thousands.
pub const SAME_MAP: u32 = 900;

fn white(p: [u8; 4]) -> bool {
    p[0].min(p[1]).min(p[2]) > 200
}

/// The minimap square `(x, y)` (128 x 128 px) of a client picture, found by the magnifier under it.
pub fn find(frame: &Rgba) -> Option<(u32, u32)> {
    let (w, h) = (MAGNIFIER[0].len() as u32, MAGNIFIER.len() as u32);
    let x_from = frame.w.saturating_sub(SEARCH.0);
    for y in ABOVE..frame.h.min(SEARCH.1).saturating_sub(h) {
        'x: for x in x_from..frame.w.saturating_sub(w) {
            for (dy, row) in MAGNIFIER.iter().enumerate() {
                for (dx, c) in row.bytes().enumerate() {
                    let on = white(frame.px(x + dx as u32, y + dy as u32));
                    match c {
                        b'#' if !on => continue 'x,
                        b'.' if on => continue 'x,
                        _ => {}
                    }
                }
            }
            if x + SIDE <= frame.w {
                return Some((x, y - ABOVE));
            }
        }
    }
    None
}

/// Pixel signature of the coordinates under the minimap at `at` (white digits right of the
/// magnifier): equal signatures mean the character did not move. Also in the classic look,
/// where there is no map name box to find them by.
pub fn position_signature(frame: &Rgba, at: (u32, u32)) -> Option<u64> {
    let (x0, y0, w, h) = (at.0 + 20, at.1 + ABOVE, 64u32, 12u32);
    if x0 + w > frame.w || y0 + h > frame.h {
        return None;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut ink = 0;
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            let on = white(frame.px(x, y));
            ink += on as u32;
            hash = (hash ^ on as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    (ink >= 15).then_some(hash)
}

/// The shape of the map: for each of 16 x 16 cells, how many of its pixels are clearly darker
/// than the minimap as a whole.
pub type Print = Vec<u8>;

pub fn print(frame: &Rgba, at: (u32, u32)) -> Option<Print> {
    if at.0 + SIDE > frame.w || at.1 + SIDE > frame.h {
        return None;
    }
    let lum = |x: u32, y: u32| {
        let p = frame.px(at.0 + x, at.1 + y);
        (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3
    };
    let mut all: Vec<u32> = (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))).map(|(x, y)| lum(x, y)).collect();
    all.sort_unstable();
    let limit = all[all.len() / 2] * 3 / 4;
    let cell = SIDE / GRID as u32;
    let mut out = vec![0u8; GRID * GRID];
    for y in 0..SIDE {
        for x in 0..SIDE {
            if lum(x, y) < limit {
                out[(y / cell) as usize * GRID + (x / cell) as usize] += 1;
            }
        }
    }
    // An empty or uniform square (hidden minimap, a loading screen) says nothing.
    let dark: u32 = out.iter().map(|&v| v as u32).sum();
    (dark >= 300 && dark <= SIDE * SIDE * 3 / 4).then_some(out)
}

pub fn distance(a: &[u8], b: &[u8]) -> u32 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u32).sum()
}

/// Maps known by their minimap: learnt where the name box was read, and shipped with the
/// program for maps learnt on the author's clients.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct MapBook {
    /// (map name, fingerprint as hex), a few per map.
    pub maps: Vec<(String, String)>,
}

fn hex(p: &[u8]) -> String {
    p.iter().map(|b| format!("{:02x}", b)).collect()
}

fn unhex(h: &str) -> Option<Print> {
    if h.len() != GRID * GRID * 2 {
        return None;
    }
    (0..GRID * GRID).map(|i| u8::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok()).collect()
}

/// Fingerprints of one map that are this close add nothing.
const KEEP_APART: u32 = 250;
/// Fingerprints kept per map.
const PER_MAP: usize = 4;

impl MapBook {
    /// The maps learnt on the author's clients, shipped with the program.
    pub fn shipped() -> MapBook {
        serde_json::from_str(include_str!("../assets/minimaps.json")).unwrap_or_default()
    }

    /// Adds what `other` knows and this book does not.
    pub fn merge(&mut self, other: &MapBook) {
        for (name, h) in &other.maps {
            if let Some(p) = unhex(h) {
                self.learn(name, &p);
            }
        }
    }

    /// Notes the minimap of a map whose name was read. Returns whether the book changed.
    pub fn learn(&mut self, name: &str, p: &Print) -> bool {
        let close = |(n, h): &(String, String)| n == name && unhex(h).is_some_and(|q| distance(&q, p) <= KEEP_APART);
        if self.maps.iter().any(close) || self.maps.iter().filter(|(n, _)| n == name).count() >= PER_MAP {
            return false;
        }
        // Another map with this shape: the same map under another read of its name, or two maps
        // too alike to tell apart; neither is learnt. With room to spare: a minimap learnt under
        // the wrong name puts prices and hunts on a wrong map.
        if self.maps.iter().any(|(n, h)| n != name && unhex(h).is_some_and(|q| distance(&q, p) <= 2 * SAME_MAP)) {
            return false;
        }
        self.maps.push((name.to_string(), hex(p)));
        true
    }

    /// Puts the book right: names to the maps' full names (`mapnames::canonical`, "Prontera Market
    /// S" learnt from the cut name box), and out with every picture that lies closer to another
    /// map's than to its own map's other ones (learnt under the wrong name, as when the name box
    /// showed the new map while the minimap still showed the old one), or, the only one of its
    /// map, within twice `SAME_MAP` of another map. Returns how many went.
    pub fn tidy(&mut self) -> usize {
        for (n, _) in self.maps.iter_mut() {
            if let Some(full) = crate::mapnames::canonical(n) {
                *n = full;
            }
        }
        let before = self.maps.len();
        self.maps.retain(|(_, h)| unhex(h).is_some());
        // One at a time: a wrong picture makes the right ones of the map it shows look wrong as
        // well. Of the suspects, the one with the fewest pictures of its own map around it goes
        // first; then everything is looked at again.
        loop {
            let prints: Vec<(&str, Print)> = self.maps.iter().filter_map(|(n, h)| Some((n.as_str(), unhex(h)?))).collect();
            let near = |i: usize, own: bool| -> Vec<u32> {
                prints.iter().enumerate().filter(|(j, (m, _))| *j != i && (*m == prints[i].0) == own).map(|(_, (_, q))| distance(q, &prints[i].1)).collect()
            };
            let suspect = (0..prints.len())
                .filter(|&i| match (near(i, true).into_iter().min(), near(i, false).into_iter().min()) {
                    (_, None) => false,
                    (Some(own), Some(other)) => other < own,
                    (None, Some(other)) => other <= 2 * SAME_MAP,
                })
                .min_by_key(|&i| (near(i, true).into_iter().filter(|d| *d <= 2 * SAME_MAP).count(), std::cmp::Reverse(i)));
            match suspect {
                Some(i) => {
                    self.maps.remove(i);
                }
                None => break,
            }
        }
        before - self.maps.len()
    }

    /// The map of this minimap: the closest known one, when it is close and no other map is.
    pub fn lookup(&self, p: &Print) -> Option<&str> {
        let mut best: Option<(&str, u32)> = None;
        let mut second = u32::MAX;
        for (n, h) in &self.maps {
            let Some(q) = unhex(h) else { continue };
            let d = distance(&q, p);
            match best {
                Some((bn, bd)) if bn == n => best = Some((bn, bd.min(d))),
                Some((_, bd)) if d < bd => {
                    second = bd;
                    best = Some((n, d));
                }
                Some(_) => second = second.min(d),
                None => best = Some((n, d)),
            }
        }
        let (name, d) = best?;
        (d <= SAME_MAP && second > 2 * d.max(1)).then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Rgba {
        crate::imageops::load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    #[test]
    fn the_minimap_tells_the_map_also_without_its_name() {
        crate::skip_without_fixtures!();
        // Top right corners (320 x 260) of 1920 px wide clients: the classic look on Northern Cave
        // Lu, the game's own look on the same map, on Sograt Desert and twice on Nordfeld Cave 2F.
        let names = ["minimap_classic_northern.png", "minimap_zero_northern.png", "minimap_zero_sograt.png", "minimap_zero_nordfeld_a.png", "minimap_zero_nordfeld_b.png"];
        let prints: Vec<Print> = names
            .iter()
            .map(|n| {
                let f = fixture(n);
                let at = find(&f).unwrap_or_else(|| panic!("{n}"));
                assert_eq!(at, (176, 16), "{n}");
                print(&f, at).unwrap()
            })
            .collect();
        assert!(distance(&prints[0], &prints[1]) <= SAME_MAP / 3);
        assert!(distance(&prints[3], &prints[4]) <= SAME_MAP / 3);
        for (a, b) in [(0, 2), (0, 3), (2, 3), (1, 4)] {
            assert!(distance(&prints[a], &prints[b]) > 3 * SAME_MAP, "{a} {b}");
        }
        // Learnt where the name was read, known again in the classic look.
        let mut book = MapBook::default();
        assert!(book.learn("Northern Cave Lu", &prints[1]));
        assert!(book.learn("Sograt Desert", &prints[2]));
        assert!(book.learn("Nordfeld Cave 2F", &prints[3]));
        assert!(!book.learn("Nordfeld Cave 2F", &prints[4]), "close to the one known");
        assert!(!book.learn("Nordfeld Cave ZF", &prints[4]), "a misread name of a known shape");
        assert_eq!(book.lookup(&prints[0]), Some("Northern Cave Lu"));
        assert_eq!(book.lookup(&prints[4]), Some("Nordfeld Cave 2F"));
        let json = serde_json::to_string(&book).unwrap();
        assert_eq!(serde_json::from_str::<MapBook>(&json).unwrap(), book);
        // The coordinates under it: 115 146 and 109 38.
        let (a, b) = (fixture(names[0]), fixture(names[1]));
        assert!(position_signature(&a, (176, 16)).is_some());
        assert_ne!(position_signature(&a, (176, 16)), position_signature(&b, (176, 16)));
        // No minimap, no map.
        assert_eq!(find(&Rgba::new(800, 600)), None);
        assert_eq!(MapBook::default().lookup(&prints[0]), None);
    }

    /// A picture learnt under a wrong name goes, names get their full form, the rest stays.
    #[test]
    fn tidy_drops_pictures_of_another_map() {
        // Prints made up: a value per cell; two maps far apart, a third close to the first.
        let print = |v: u8| -> Print { vec![v; GRID * GRID] };
        let mut book = MapBook::default();
        let add = |b: &mut MapBook, n: &str, v: u8| b.maps.push((n.to_string(), hex(&print(v))));
        add(&mut book, "Sograt Desert", 10);
        add(&mut book, "Sograt Desert", 12);
        add(&mut book, "Prontera Market S", 60);
        add(&mut book, "Prontera Market S", 11); // learnt while the minimap still showed Sograt
        add(&mut book, "Northern Cave Lu", 120);
        assert_eq!(book.tidy(), 1);
        let names: Vec<&str> = book.maps.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Sograt Desert", "Sograt Desert", "Prontera Market Street", "Northern Cave Luanda"]);
        assert_eq!(book.lookup(&print(11)), Some("Sograt Desert"));
        assert_eq!(book.tidy(), 0, "nothing more to do");
        // Learning keeps room: a picture this close to another map is not learnt.
        assert!(!book.learn("Prontera Market Street", &print(14)));
    }
}
