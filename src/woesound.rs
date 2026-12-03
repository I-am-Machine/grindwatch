//! The WoE sound: while its switch on the WoE page is on, a short sound plays as soon as another
//! character comes into the picture of one of the game windows on a WoE map.
//!
//! What tells a character there is its guild emblem over the head (see `emblems`): the kill
//! thread looks at each window on a WoE map a few times a second anyway (`killwatch`), finds the
//! emblems in the whole window and follows them from look to look ([`Sight`]). An emblem that
//! matches none seen in the last [`FORGET`] seconds nearby is a character that came into the
//! picture. The own character's emblem stands still above the middle of the window (the camera
//! follows it) and never counts. Characters without a guild carry no emblem and are not seen.
//!
//! Switch off for some installations: the operator excluded two players from this one feature on
//! 03.12.2026, for good, with every other update still reaching them. Their installations and
//! characters are kept as hashes ([`BLOCKED`]); a tracker that runs under one of those
//! installations or has read one of those characters shows no WoE sound and never plays it.

use crate::emblems::Found;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The sound plays at most once in this many seconds (several characters at once, several of the
/// player's windows seeing the same one).
pub const RING_GAP: f64 = 2.0;
/// Seconds an emblem out of sight is still remembered: a skill's name box or an effect over it
/// for a moment does not make its character new.
pub const FORGET: f64 = 5.0;
/// How far (pixels) an emblem may be from where it was at the look before and still be the same
/// character: `REACH` plus `SPEED` per second between the looks (the character walks, the camera
/// follows the player's own one).
const REACH: f32 = 60.0;
const SPEED: f32 = 450.0;
/// Where the own character's emblem stands, from the middle of the window: at most `OWN_DX` to
/// the side and between `OWN_UP` above it (Skogul 18.10.2026, 1600 × 1200: 4 px left, 143 px
/// above). The one nearest `OWN_AT` is taken as the own.
const OWN_DX: f32 = 40.0;
const OWN_UP: (f32, f32) = (60.0, 260.0);
const OWN_AT: f32 = 150.0;
/// The log of the sounds, in `debug`, and how big it grows before it starts over.
const LOG: &str = "woe-ton.txt";
const LOG_MAX: u64 = 256 * 1024;

/// SHA-256 of "grindwatch-woe-ton:" and the key ([`key`]) of an installation or a character,
/// the first 16 hex digits: the two installations and the characters of the two excluded players.
const BLOCKED: [&str; 23] = [
    "dccdcf48b68c7aa0",
    "5105060d397ceb17",
    "db97a03167dfec89",
    "136049acd3a1e340",
    "0390c6c7dda3e801",
    "24752e3832edbfef",
    "a1e921994761f296",
    "2944ef75396b197e",
    "2d2d22bb544cb176",
    "7cb650c898563514",
    "d6aff0f934dd9eca",
    "6107160eb2f1688f",
    "5a2495834bc2393f",
    "dadbc8cf2b44a703",
    "dc5dafa60899a931",
    "89e8a25db29ae940",
    "7ed96a3f35beb42c",
    "ae6ec93e77d35d05",
    "4a5e63e8f58b49e9",
    "741353e8742c901c",
    "34c956100bc0d3f2",
    "0caf4602873570f7",
    "a95d73ef6874efd0",
];

/// The switch (`AppConfig::woe_sound`, off unless turned on).
static ON: AtomicBool = AtomicBool::new(false);
/// Only characters of other guilds than the own one (`AppConfig::woe_sound_others`).
static OTHERS: AtomicBool = AtomicBool::new(false);
/// An excluded installation or character was seen: for the rest of the run.
static EXCLUDED: AtomicBool = AtomicBool::new(false);
static INSTALL_CHECKED: AtomicBool = AtomicBool::new(false);
/// For the page: emblems known, windows looked at on a WoE map, sounds so far.
static EMBLEMS: AtomicUsize = AtomicUsize::new(0);
static FILES: AtomicUsize = AtomicUsize::new(0);
static WATCHED: AtomicUsize = AtomicUsize::new(0);
static RINGS: AtomicU64 = AtomicU64::new(0);

/// An installation or a character name as it is compared: letters and digits, lower case.
pub fn key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn blocked(s: &str) -> bool {
    let k = key(s);
    if k.is_empty() {
        return false;
    }
    let h = Sha256::digest(format!("grindwatch-woe-ton:{k}").as_bytes());
    let hex: String = h.iter().take(8).map(|b| format!("{b:02x}")).collect();
    BLOCKED.contains(&hex.as_str())
}

/// Takes character names the tracker knows or reads: one of an excluded player switches the WoE
/// sound off for the rest of the run.
pub fn note_names<'a>(names: impl IntoIterator<Item = &'a str>) {
    if !EXCLUDED.load(Ordering::Relaxed) && names.into_iter().any(blocked) {
        EXCLUDED.store(true, Ordering::Relaxed);
    }
}

/// Whether this tracker may offer the WoE sound at all.
pub fn allowed() -> bool {
    if EXCLUDED.load(Ordering::Relaxed) {
        return false;
    }
    if !INSTALL_CHECKED.load(Ordering::Relaxed) {
        if let Some(id) = crate::market::install_id() {
            INSTALL_CHECKED.store(true, Ordering::Relaxed);
            if blocked(&id) {
                EXCLUDED.store(true, Ordering::Relaxed);
                return false;
            }
        }
    }
    true
}

/// Sets the switch, at the start and when it is clicked.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn set_others_only(on: bool) {
    OTHERS.store(on, Ordering::Relaxed);
}

pub fn others_only() -> bool {
    OTHERS.load(Ordering::Relaxed)
}

/// Whether the windows on WoE maps are to be searched for emblems.
pub fn active() -> bool {
    on() && allowed()
}

/// What the kill thread tells the page: emblem files and emblems known, windows on a WoE map.
pub fn set_status(files: usize, emblems: usize, watched: usize) {
    FILES.store(files, Ordering::Relaxed);
    EMBLEMS.store(emblems, Ordering::Relaxed);
    WATCHED.store(watched, Ordering::Relaxed);
}

/// Emblem files found, emblems known, windows on a WoE map now, sounds since the start.
pub fn status() -> (usize, usize, usize, u64) {
    (FILES.load(Ordering::Relaxed), EMBLEMS.load(Ordering::Relaxed), WATCHED.load(Ordering::Relaxed), RINGS.load(Ordering::Relaxed))
}

/// One emblem followed in a window.
#[derive(Clone, Debug)]
struct Seen {
    group: u64,
    x: f32,
    y: f32,
    at: f64,
}

/// The emblems seen in one game window on a WoE map, from look to look.
#[derive(Clone, Debug, Default)]
pub struct Sight {
    seen: Vec<Seen>,
    /// The own guild's emblem, once seen over the own character.
    own: Option<u64>,
}

impl Sight {
    /// Takes the emblems of a look at `now` (seconds) at a window of `size`; returns the ones whose
    /// characters came into the picture (with `others_only` none of the own guild).
    pub fn update(&mut self, now: f64, found: &[Found], size: (u32, u32), others_only: bool) -> Vec<Found> {
        let (cx, cy) = (size.0 as f32 / 2.0, size.1 as f32 / 2.0);
        let own = found
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                let (x, y) = f.centre();
                (x - cx).abs() <= OWN_DX && (cy - OWN_UP.1..=cy - OWN_UP.0).contains(&y)
            })
            .min_by(|(_, a), (_, b)| {
                let d = |f: &Found| {
                    let (x, y) = f.centre();
                    (x - cx).powi(2) + (y - (cy - OWN_AT)).powi(2)
                };
                d(a).total_cmp(&d(b))
            })
            .map(|(i, f)| (i, f.group));
        if let Some((_, g)) = own {
            self.own = Some(g);
        }
        // Out of sight too long: whoever shows there now came anew.
        self.seen.retain(|s| now - s.at <= FORGET);
        let others: Vec<&Found> = found.iter().enumerate().filter(|(i, _)| own.is_none_or(|(o, _)| o != *i)).map(|(_, f)| f).collect();
        // Nearest pairs first: an emblem keeps the one it came from, a crowd of one guild included.
        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for (fi, f) in others.iter().enumerate() {
            let (x, y) = f.centre();
            for (si, s) in self.seen.iter().enumerate().filter(|(_, s)| s.group == f.group) {
                let d = ((x - s.x).powi(2) + (y - s.y).powi(2)).sqrt();
                if d <= REACH + SPEED * (now - s.at).max(0.0) as f32 {
                    pairs.push((d, fi, si));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut f_done, mut s_done) = (vec![false; others.len()], vec![false; self.seen.len()]);
        for (_, fi, si) in pairs {
            if f_done[fi] || s_done[si] {
                continue;
            }
            f_done[fi] = true;
            s_done[si] = true;
            let (x, y) = others[fi].centre();
            self.seen[si] = Seen { group: others[fi].group, x, y, at: now };
        }
        let mut came = Vec::new();
        for (fi, f) in others.iter().enumerate() {
            if f_done[fi] {
                continue;
            }
            let (x, y) = f.centre();
            self.seen.push(Seen { group: f.group, x, y, at: now });
            if !(others_only && self.own == Some(f.group)) {
                came.push(**f);
            }
        }
        came
    }

    /// Emblems followed now (the own one aside).
    pub fn followed(&self) -> usize {
        self.seen.len()
    }
}

/// Plays the sound for characters that came into a window's picture, unless it played less than
/// `RING_GAP` ago; writes a line into the log either way. True when it played.
pub fn ring(window: isize, came: usize, in_picture: usize) -> bool {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let now = Instant::now();
    let played = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let due = last.is_none_or(|t| now.duration_since(t).as_secs_f64() >= RING_GAP);
        if due {
            *last = Some(now);
        }
        due
    };
    if played {
        RINGS.fetch_add(1, Ordering::Relaxed);
        play();
    }
    log(&format!(
        "{} Fenster {}: {} neu im Bild, {} Embleme im Bild{}\r\n",
        chrono::Local::now().format("%d.%m. %H:%M:%S"),
        window,
        came,
        in_picture,
        if played { "" } else { " (Ton lief gerade schon)" }
    ));
    played
}

fn log(line: &str) {
    let dir = crate::config::data_dir().join("debug");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(LOG);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = std::fs::rename(&path, dir.join("woe-ton.alt.txt"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// The sound, a WAV file in memory: two short bright pings, the second higher (E6, B6), about half
/// a second: quick to hear in a fight and told from the mini boss chime.
pub fn sound() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(make_sound)
}

const RATE: u32 = 22_050;

fn make_sound() -> Vec<u8> {
    const NOTES: [(f32, f32); 2] = [(0.0, 1318.51), (0.11, 1975.53)];
    const RING: f32 = 0.32;
    let total = NOTES[1].0 + RING;
    let n = (total * RATE as f32) as usize;
    let mut s = vec![0.0f32; n];
    let tau = std::f32::consts::TAU;
    for (start, f) in NOTES {
        let start = (start * RATE as f32) as usize;
        for j in 0..(RING * RATE as f32) as usize {
            let Some(v) = s.get_mut(start + j) else { break };
            let t = j as f32 / RATE as f32;
            let env = (t / 0.003).min(1.0) * (-t * 13.0).exp() * (1.0 - t / RING);
            *v += 0.45 * env * ((tau * f * t).sin() + 0.2 * (tau * 2.0 * f * t).sin());
        }
    }
    let mut wav = Vec::with_capacity(44 + 2 * n);
    let data = (2 * n) as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for v in s {
        wav.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    wav
}

/// Plays the sound without waiting for it (on Windows; elsewhere nothing).
pub fn play() {
    #[cfg(windows)]
    crate::win::shell::play_wav(sound());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(group: u64, x: i32, y: i32) -> Found {
        Found { group, x, y, w: 24, h: 24, share: 1.0 }
    }

    const SIZE: (u32, u32) = (1600, 1200);
    /// The own character's emblem, as in the Skogul picture.
    fn own(group: u64) -> Found {
        at(group, 784, 445)
    }

    #[test]
    fn a_character_coming_into_the_picture_counts_once() {
        let mut s = Sight::default();
        assert!(s.update(0.0, &[own(7)], SIZE, false).is_empty(), "the own character alone");
        let came = s.update(0.4, &[own(7), at(9, 1500, 300)], SIZE, false);
        assert_eq!(came, vec![at(9, 1500, 300)]);
        // It walks in, the camera follows the own character: the same one.
        assert!(s.update(0.8, &[own(7), at(9, 1440, 330)], SIZE, false).is_empty());
        assert!(s.update(1.2, &[own(7), at(9, 1380, 360)], SIZE, false).is_empty());
        // Hidden under a skill's name for two seconds: still the same.
        assert!(s.update(3.2, &[own(7), at(9, 1300, 380)], SIZE, false).is_empty());
        // A second one of the same guild elsewhere: new.
        assert_eq!(s.update(3.6, &[own(7), at(9, 1290, 385), at(9, 200, 900)], SIZE, false), vec![at(9, 200, 900)]);
        // Gone for longer than `FORGET`, then back: comes in again.
        assert_eq!(s.update(3.6 + FORGET + 1.0, &[own(7), at(9, 1290, 385)], SIZE, false), vec![at(9, 1290, 385)]);
    }

    #[test]
    fn a_crowd_of_one_guild_keeps_who_is_who() {
        let mut s = Sight::default();
        let crowd: Vec<Found> = (0..6).map(|i| at(5, 900 + i * 40, 300 + i * 9)).collect();
        assert_eq!(s.update(0.0, &crowd, SIZE, false).len(), 6, "all of them came into the picture");
        let moved: Vec<Found> = crowd.iter().map(|f| at(5, f.x - 15, f.y + 10)).collect();
        assert!(s.update(0.3, &moved, SIZE, false).is_empty());
        let mut more = moved.clone();
        more.push(at(5, 1500, 1000));
        assert_eq!(s.update(0.6, &more, SIZE, false).len(), 1);
    }

    #[test]
    fn the_own_guild_can_be_left_out() {
        let mut s = Sight::default();
        s.update(0.0, &[own(7)], SIZE, true);
        assert!(s.update(0.4, &[own(7), at(7, 300, 300)], SIZE, true).is_empty(), "own guild");
        assert_eq!(s.update(0.8, &[own(7), at(7, 300, 300), at(8, 1000, 200)], SIZE, true).len(), 1, "another guild");
        // Without a guild over the own character, every guild counts.
        let mut s = Sight::default();
        assert_eq!(s.update(0.0, &[at(7, 300, 300)], SIZE, true).len(), 1);
    }

    #[test]
    fn the_own_character_never_counts_but_one_just_beside_it_does() {
        let mut s = Sight::default();
        // Several of the own guild right over the own character: the one nearest its place is the own.
        let came = s.update(0.0, &[at(7, 790, 420), own(7), at(3, 700, 560)], SIZE, false);
        assert_eq!(came, vec![at(7, 790, 420), at(3, 700, 560)]);
    }

    #[test]
    fn the_excluded_installations_and_characters() {
        assert!(blocked("3e6f8a44c3a7bfa525f2836a465da94b"));
        assert!(blocked("3E45A7EEEF8BB69BFB1DAC4F3206FEBE"));
        assert!(blocked("Hödr") && blocked("Hodr") && blocked(".Vaer") && blocked("Vaer"));
        for n in ["Swallnetic", "Paranetic", "RiceCakeSeller", "Baconator", "ToffeeDonut", "Widow"] {
            assert!(blocked(n), "{n}");
        }
        for n in ["HolyMorningStar", "Mafioso", "Zanstealzu", "", "3e6f8a44", "Swall"] {
            assert!(!blocked(n), "{n}");
        }
        assert_eq!(key(" .Vaer "), "vaer");
    }

    #[test]
    fn the_sound_is_a_short_wav() {
        let w = sound();
        assert!(w.starts_with(b"RIFF") && &w[8..12] == b"WAVE");
        let secs = (w.len() - 44) as f32 / 2.0 / RATE as f32;
        assert!((0.3..0.6).contains(&secs), "{secs}");
    }
}
