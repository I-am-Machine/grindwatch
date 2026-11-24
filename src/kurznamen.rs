//! The short item names of this PC's game client: the button on the market page
//! ([`crate::kurznamen_spiel`]) or `tools/kurznamen.py` writes them into the
//! client's `System\iteminfo_enUS.lub` ("BluePot" for Blue Potion, "C-BlackWitchHatEarf(B)" for
//! "[Costume] Black Witch Hat with Earflaps (Bound)") and the star crumbs of forged weapons into
//! its data.grf ("VVVS " for "Very Very Very Strong"), because the game draws every letter of a
//! name through Windows in every picture, and stores full of long names cost frame rate. It
//! keeps the list of them in `kurznamen\kurznamen.tsv` of the data folder: short name, tab, the
//! game's name. With it the readers here take a short name for the item it stands for
//! ([`crate::loot`] keys a name so), and the market and the loot log keep the game's full names;
//! without it (every other PC) nothing changes.
//!
//! Each short name is one item's: the tool never gives one that another item's name or short
//! name is keyed as (letters and digits, any case), and a short name two items share in the list
//! here is left out.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// The list's place in the data folder.
pub const FILE: &str = "kurznamen/kurznamen.tsv";

/// Lower-case letters and digits only, as `loot` keys names.
fn key(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The short names of one list.
#[derive(Debug, Default)]
pub struct Kurznamen {
    /// The key of a short name: the game's name.
    full: HashMap<String, String>,
    /// The key of a short name: the key of the game's name.
    full_key: HashMap<String, String>,
    /// The key of the game's name: its short name.
    short: HashMap<String, String>,
    /// A short name's key with the OCR's slips folded ([`fold`]): the game's name; `None` where
    /// two items' short names fold alike.
    near: HashMap<String, Option<String>>,
}

/// A key with the slips the OCR makes in a short name folded together: a short name has no
/// spaces, and the battle log's OCR reads the glued words worse than the game's spaced ones
/// ("FlyWinq" and "FlyVVing" for FlyWing, 22.11.2026, never in 2,205 Fly Wings before): "q" as
/// "g", "vv" as "w", "rn" as "m", "0" as "o", "1", "i" and "|" as "l".
fn fold(k: &str) -> String {
    let k: String = k.chars().map(|c| match c {
        'q' => 'g',
        '0' => 'o',
        '1' | 'i' | '|' => 'l',
        c => c,
    }).collect();
    k.replace("vv", "w").replace("rn", "m")
}

impl Kurznamen {
    /// From the list's lines ("BluePot\tBlue Potion"; "#" starts a remark). A line whose short
    /// name is the game's name says nothing; one of under three letters and digits is too short
    /// to tell; a short name of two items is none. A short name that only drops the spaces
    /// ("ClockTowerGear") keys as its item already, but the game's name is still what is written.
    pub fn parse(text: &str) -> Self {
        let mut by: HashMap<String, Option<(String, String)>> = HashMap::new();
        for line in text.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.starts_with('#')) {
            let Some((short, full)) = line.split_once('\t') else { continue };
            let (short, full) = (short.trim(), full.trim());
            let (ks, kf) = (key(short), key(full));
            if ks.len() < 3 || kf.is_empty() || short == full {
                continue;
            }
            let e = by.entry(ks).or_insert_with(|| Some((short.to_string(), full.to_string())));
            if e.as_ref().is_some_and(|(_, f)| key(f) != kf) {
                *e = None;
            }
        }
        let mut k = Kurznamen::default();
        for (ks, e) in by {
            let Some((short, full)) = e else { continue };
            let kf = key(&full);
            if ks != kf {
                k.full_key.insert(ks.clone(), kf.clone());
            }
            let near = k.near.entry(fold(&ks)).or_insert_with(|| Some(full.clone()));
            if near.as_ref().is_some_and(|f| key(f) != kf) {
                *near = None;
            }
            k.short.insert(kf, short);
            k.full.insert(ks, full);
        }
        k
    }

    /// [`Kurznamen::full`], or the one item whose short name the OCR read with a slip ([`fold`]).
    pub fn full_near(&self, name: &str) -> Option<&str> {
        let k = key(name);
        if let Some(full) = self.full.get(&k) {
            return Some(full);
        }
        if k.len() < 5 {
            return None;
        }
        self.near.get(&fold(&k)).and_then(|f| f.as_deref())
    }

    /// No short names: the client has the game's.
    pub fn is_empty(&self) -> bool {
        self.full.is_empty()
    }

    /// The game's name of the item a short name stands for (case, spaces and signs aside).
    pub fn full(&self, name: &str) -> Option<&str> {
        self.full.get(&key(name)).map(String::as_str)
    }

    /// The key of the game's name for the key of a short name (see `loot`'s keys).
    pub fn full_key(&self, k: &str) -> Option<&str> {
        self.full_key.get(k).map(String::as_str)
    }

    /// The short name of an item of the game.
    pub fn short(&self, full: &str) -> Option<&str> {
        self.short.get(&key(full)).map(String::as_str)
    }

    /// The game's names of the items whose short names start with the key `start` (a short name
    /// a window cut), each once, in no order.
    pub fn starting<'a>(&'a self, start: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.full.iter().filter(move |(k, _)| !start.is_empty() && k.starts_with(start)).map(|(_, f)| f.as_str())
    }
}

/// How often [`get`] looks whether the list changed: the tool may run while the tracker does.
const LOOK_EVERY: Duration = Duration::from_secs(10);

/// The list as last read: when it was looked at, its size and time, the short names.
struct Read {
    at: Instant,
    stamp: Option<(u64, Option<SystemTime>)>,
    list: &'static Kurznamen,
}

/// The short names of this PC's client (empty without the list). Read again when the list
/// changed (the tool shortened the names, or put the game's back, while the tracker ran); each
/// list read stays for the rest of the run (a few in a run at most).
pub fn get() -> &'static Kurznamen {
    if let Some(k) = trial_list() {
        return k;
    }
    static EMPTY: OnceLock<Kurznamen> = OnceLock::new();
    if cfg!(test) {
        return EMPTY.get_or_init(Kurznamen::default);
    }
    static READ: OnceLock<Mutex<Option<Read>>> = OnceLock::new();
    let mut r = READ.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(read) = r.as_ref().filter(|read| read.at.elapsed() < LOOK_EVERY) {
        return read.list;
    }
    let path = crate::config::data_dir().join(FILE);
    let stamp = std::fs::metadata(&path).ok().map(|m| (m.len(), m.modified().ok()));
    let list = match r.as_ref() {
        Some(read) if read.stamp == stamp => read.list,
        _ => {
            let k = std::fs::read_to_string(&path).map(|t| Kurznamen::parse(&t)).unwrap_or_default();
            if k.is_empty() {
                EMPTY.get_or_init(Kurznamen::default)
            } else {
                &*Box::leak(Box::new(k))
            }
        }
    };
    *r = Some(Read { at: Instant::now(), stamp, list });
    list
}

#[cfg(test)]
thread_local! {
    static TRIAL: std::cell::Cell<Option<&'static Kurznamen>> = const { std::cell::Cell::new(None) };
}

/// The list a test set on its thread ([`trial`]).
#[cfg(test)]
fn trial_list() -> Option<&'static Kurznamen> {
    TRIAL.with(|t| t.get())
}

#[cfg(not(test))]
fn trial_list() -> Option<&'static Kurznamen> {
    None
}

/// For a test: `get` on this thread gives the short names of `list` until the guard goes.
#[cfg(test)]
pub fn trial(list: &str) -> Trial {
    let k: &'static Kurznamen = Box::leak(Box::new(Kurznamen::parse(list)));
    TRIAL.with(|t| t.set(Some(k)));
    Trial
}

#[cfg(test)]
pub struct Trial;

#[cfg(test)]
impl Drop for Trial {
    fn drop(&mut self) {
        TRIAL.with(|t| t.set(None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "# Kurznamen\nBluePot\tBlue Potion\nC-BlackWitchHatEarf(B)\t[Costume] Black Witch Hat with Earflaps (Bound)\nGlad\tGladius\nApple\tApple\nAb\tAbyss Card\nTwin\tOne Item\nTwin\tOther Item\nClockTowerGear\tClock Tower Gear\nFlyWing\tFly Wing\nAquaBox\tAqua Box\nAguaBox\tAgua Box\n";

    #[test]
    fn short_names_glued_or_read_with_a_slip() {
        let k = Kurznamen::parse(LIST);
        // Only the spaces gone: the game's name all the same, no other key.
        assert_eq!(k.full("ClockTowerGear"), Some("Clock Tower Gear"));
        assert_eq!(k.full_key("clocktowergear"), None);
        // The battle log's OCR on a glued short name (22.11.2026).
        assert_eq!(k.full_near("FlyWinq"), Some("Fly Wing"));
        assert_eq!(k.full_near("FlyVVing"), Some("Fly Wing"));
        assert_eq!(k.full_near("FlyWing"), Some("Fly Wing"));
        assert_eq!(k.full_near("BIuePot"), Some("Blue Potion"), "an I for the l");
        // Two items alike with the slips folded: neither.
        assert_eq!(k.full_near("AquaBox"), Some("Aqua Box"), "exactly it is");
        assert_eq!(k.full_near("AguaBox"), Some("Agua Box"), "exactly it is");
        assert_eq!(k.full_near("AquaB0x"), None);
        assert_eq!(k.full_near("AquaBpx"), None, "no slip of the list");
        assert_eq!(k.full_near("Glaq"), None, "too short for a guess");
    }

    #[test]
    fn short_names_stand_for_the_games_names() {
        let k = Kurznamen::parse(LIST);
        assert_eq!(k.full("BluePot"), Some("Blue Potion"));
        assert_eq!(k.full("bluepot"), Some("Blue Potion"), "case aside");
        assert_eq!(k.full("C-BlackWitchHatEarf(B)"), Some("[Costume] Black Witch Hat with Earflaps (Bound)"));
        assert_eq!(k.full_key("glad"), Some("gladius"));
        assert_eq!(k.short("Blue Potion"), Some("BluePot"));
        assert_eq!(k.full("Blue Potion"), None, "a name of the game is no short name");
        assert_eq!(k.full("Apple"), None, "kept as it is");
        assert_eq!(k.full("Ab"), None, "too short to tell");
        assert_eq!(k.full("Twin"), None, "two items: none");
        let mut cut: Vec<&str> = k.starting("cblack").collect();
        cut.sort();
        assert_eq!(cut, ["[Costume] Black Witch Hat with Earflaps (Bound)"]);
        assert!(!k.is_empty());
        assert!(Kurznamen::parse("").is_empty());
    }

    #[test]
    fn a_trial_list_holds_on_its_thread_only_while_it_lasts() {
        assert!(get().is_empty());
        {
            let _t = trial(LIST);
            assert_eq!(get().full("BluePot"), Some("Blue Potion"));
        }
        assert!(get().is_empty());
    }
}
