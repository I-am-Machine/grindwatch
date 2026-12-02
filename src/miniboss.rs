//! The mini bosses: a sound and a line in the tracker the moment one of the characters fights
//! one, for all characters at once (a switch on the MVP page, off unless turned on).
//!
//! The user (24.11.2026): "wenn man einschalten kann das eine meldung oder ein soundsignal kommt
//! wenn so ein miniboss spawnt also sieglaus yenniffer usw., weil ich sitze z.B. den ganzen tag am
//! PC und wenn der spawnt schau ich machmal rüber und helf meinen chars", then "als BUTTON für
//! alle chars ingesamt Soundsignale zu bekommen sobald ein Miniboss erscheint auf dem Bildschirm".
//!
//! What tells it: the battle log's damage lines (see `hits`), which name the monster ("Sie haben
//! von [Sieglouse] '1234' Schaden erhalten.", "Sie haben [Jeniffer] '567' Schaden zugefügt."). A
//! mini boss attacks a character in its sight, and the autohunt attacks it, so the first such
//! line comes right after it shows up on the screen. Nothing else the tracker reads names a
//! monster there: the game shows only its picture (General Orc and High Orc have the very same
//! one, see `hits`), and its HP bar appears only to who hit it, without a name. So the battle
//! messages about damage must be on in the game, as for the death report's "Wie:".
//!
//! A message per Telegram or WhatsApp too, with its own switch beside the sound's (the user,
//! 27.11.2026: "optional neuer button das es per whatsapp oder telegram nachricht kommt sobald
//! miniboss gesichtet wird"): `TelegramConfig::miniboss_msg`, the same moment as the sound.

use crate::hits::Hit;
use crate::trf;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// The mini bosses of Ragnarok Zero Global, as `assets/roz_monsters.tsv` names them: the five of
/// the Clock Tower (its own monsters of Ragnarok Zero, ids 20175 to 20179), then the classic ones
/// of the table (the Zealotus is "Zherlthsh" there, as in the client).
pub const MINIBOSSES: [&str; 15] = [
    "Sieglouse",
    "General Orc",
    "Jeniffer",
    "Erzsebet",
    "Extra Joker",
    "Angeling",
    "Deviling",
    "Ghostring",
    "Mastering",
    "Vocal",
    "Toad",
    "Eclipse",
    "Dragon Fly",
    "Vagabond Wolf",
    "Zherlthsh",
];

/// Other names of them: the General Orc's card and token say "Orc General".
const ALSO: [(&str, &str); 1] = [("Orc General", "General Orc")];

/// The card of each mini boss, as the game names it (`assets/roz_items.txt`): "<name> Card", but
/// the General Orc's is the "Orc General Card" and the Zherlthsh's the "Zealotus Card"; the
/// Deviling drops none in Ragnarok Zero (`assets/roz_monsters.tsv`). A message per Telegram or
/// WhatsApp when a character finds one, with its own switch on the MVP page, also while the card
/// messages are off (the user, 02.12.2026: "eine benachrichtung per messenger sobald miniboss
/// karte gefunden wird im mvp tab"; their card messages are off, the Bathory and Joker cards of
/// the Clock Tower came all day).
pub const CARDS: [(&str, &str); 14] = [
    ("Sieglouse", "Sieglouse Card"),
    ("General Orc", "Orc General Card"),
    ("Jeniffer", "Jeniffer Card"),
    ("Erzsebet", "Erzsebet Card"),
    ("Extra Joker", "Extra Joker Card"),
    ("Angeling", "Angeling Card"),
    ("Ghostring", "Ghostring Card"),
    ("Mastering", "Mastering Card"),
    ("Vocal", "Vocal Card"),
    ("Toad", "Toad Card"),
    ("Eclipse", "Eclipse Card"),
    ("Dragon Fly", "Dragon Fly Card"),
    ("Vagabond Wolf", "Vagabond Wolf Card"),
    ("Zherlthsh", "Zealotus Card"),
];

/// The mini boss whose card `item` is (see [`CARDS`]): the whole name, signs and case aside, so
/// the "Joker Card" of the Clock Tower's Joker is none, nor the "Ash Toad Card".
pub fn card_of(item: &str) -> Option<&'static str> {
    CARDS.iter().find(|(_, card)| crate::config::same_item(card, item)).map(|(boss, _)| *boss)
}

/// After this many seconds without a hit between a character and a mini boss, the next hit is a
/// new fight (and a new sound): it was killed, or the character got away from it.
pub const QUIET: f64 = 120.0;
/// The sound plays at most once in this many seconds (several characters at one mini boss).
pub const RING_GAP: f64 = 10.0;

/// The switch (`AppConfig::miniboss_sound`, off unless turned on).
static SOUND: AtomicBool = AtomicBool::new(false);

/// Sets the switch, at the start and when it is clicked.
pub fn set_sound(on: bool) {
    SOUND.store(on, Ordering::Relaxed);
}

/// Whether a mini boss brings the sound.
pub fn sound_on() -> bool {
    SOUND.load(Ordering::Relaxed)
}

/// The mini boss of [`MINIBOSSES`] a monster's name stands for (case and signs aside).
pub fn miniboss_named(name: &str) -> Option<&'static str> {
    let k = crate::lootmap::key(name);
    MINIBOSSES
        .iter()
        .copied()
        .find(|m| crate::lootmap::key(m) == k)
        .or_else(|| ALSO.iter().find(|(other, _)| crate::lootmap::key(other) == k).map(|(_, m)| *m))
}

/// The fights of the characters with mini bosses: one sound per fight, not per hit.
#[derive(Debug, Default)]
pub struct Fights {
    /// Per character and mini boss: the last hit between them (engine seconds).
    last: HashMap<(String, &'static str), f64>,
    /// When the sound last played.
    rang: Option<f64>,
}

impl Fights {
    /// The mini bosses a character's hits of this tick (`char` its name, `now` in seconds) show
    /// it fighting that it was not fighting already: no hit between the two for [`QUIET`]
    /// seconds.
    pub fn fights(&mut self, char: &str, now: f64, hits: &[Hit]) -> Vec<&'static str> {
        let mut new = Vec::new();
        for h in hits {
            let Some(boss) = miniboss_named(&h.monster) else { continue };
            let before = self.last.insert((char.to_string(), boss), now);
            if before.is_none_or(|t| now - t > QUIET) && !new.contains(&boss) {
                new.push(boss);
            }
        }
        new
    }

    /// Whether the sound may play at `now`: not again within [`RING_GAP`] seconds.
    pub fn ring(&mut self, now: f64) -> bool {
        if self.rang.is_some_and(|t| now - t < RING_GAP) {
            return false;
        }
        self.rang = Some(now);
        true
    }
}

/// The message per Telegram or WhatsApp when a character (`who`) meets a mini boss: which one,
/// the character, its map if read, the time (`unix`, local clock).
pub fn message(who: &str, boss: &str, map: Option<&str>, unix: i64) -> String {
    let at = crate::mvp::clock(unix);
    match map {
        Some(m) => trf!("Miniboss {} bei {} auf {} ({}).", boss, who, m, at),
        None => trf!("Miniboss {} bei {} ({}).", boss, who, at),
    }
}

/// The key a message is held back under (`notify::Gate`, 10 minutes): per character and mini
/// boss, so another character's fight or another mini boss still sends its own.
pub fn note_key(who: &str, boss: &str) -> String {
    let k = |s: &str| -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
    format!("miniboss:{}:{}", k(who), k(boss))
}

/// The sound, a WAV file in memory: a rising chime of three bell tones (A5, C♯6, E6), twice, about
/// 1.4 s, so it is told from the sounds of Windows and of the game across the room.
pub fn chime() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(make_chime)
}

/// Samples per second of the chime.
const RATE: u32 = 22_050;

fn make_chime() -> Vec<u8> {
    const NOTES: [f32; 3] = [880.0, 1108.73, 1318.51];
    const STEP: f32 = 0.13;
    const AGAIN: f32 = 0.62;
    const RING: f32 = 0.5;
    let total = AGAIN + 2.0 * STEP + RING;
    let n = (total * RATE as f32) as usize;
    let mut s = vec![0.0f32; n];
    let tau = std::f32::consts::TAU;
    for round in [0.0, AGAIN] {
        for (i, f) in NOTES.iter().enumerate() {
            let start = ((round + i as f32 * STEP) * RATE as f32) as usize;
            for j in 0..(RING * RATE as f32) as usize {
                let Some(v) = s.get_mut(start + j) else { break };
                let t = j as f32 / RATE as f32;
                // A quick attack and the decay of a bell, its octave a little in it.
                let env = (t / 0.004).min(1.0) * (-t * 7.0).exp() * (1.0 - t / RING);
                *v += 0.42 * env *((tau * f * t).sin() + 0.25 * (tau * 2.0 * f * t).sin());
            }
        }
    }
    let mut wav = Vec::with_capacity(44 + 2 * n);
    let data = (2 * n) as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    // PCM, mono, the rate, bytes per second, bytes per sample, bits per sample.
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

/// Plays the chime without waiting for it (on Windows; elsewhere nothing).
pub fn play() {
    #[cfg(windows)]
    crate::win::shell::play_wav(chime());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(monster: &str) -> Hit {
        Hit { monster: monster.into(), dmg: 1234, taken: true }
    }

    #[test]
    fn the_mini_bosses_are_monsters_of_the_table() {
        for m in MINIBOSSES {
            assert!(crate::lootmap::monster_names().contains(&m), "{m}");
        }
        assert!(MINIBOSSES.iter().all(|m| crate::mvp::mvp_named(m).is_none()), "no MVP among them");
    }

    /// Every mini boss but the Deviling has its card, named as the game names it, and only those
    /// cards count: the Clock Tower's Joker and Bathory cards, the Infinite and Ash cards are none.
    #[test]
    fn each_mini_boss_card_is_an_item_of_the_game() {
        let items = crate::loot::game_item_names();
        for (boss, card) in CARDS {
            assert!(MINIBOSSES.contains(&boss), "{boss}");
            assert!(items.contains(&card), "{card}");
            assert_eq!(card_of(card), Some(boss));
        }
        let without: Vec<&str> = MINIBOSSES.iter().copied().filter(|m| !CARDS.iter().any(|(b, _)| b == m)).collect();
        assert_eq!(without, ["Deviling"], "a card for each that drops one");
        assert_eq!(card_of("orc general card."), Some("General Orc"));
        assert_eq!(card_of("Zealotus  Card"), Some("Zherlthsh"));
        for other in ["Joker Card", "Bathory Card", "Ash Toad Card", "Infinite Vocal Card", "Arc Angeling Card", "Chaotic Ghostring Card", "Sieglouse", ""] {
            assert_eq!(card_of(other), None, "{other}");
        }
    }

    #[test]
    fn names_are_known_in_any_case() {
        assert_eq!(miniboss_named("Sieglouse"), Some("Sieglouse"));
        assert_eq!(miniboss_named("jeniffer"), Some("Jeniffer"));
        assert_eq!(miniboss_named("Orc General"), Some("General Orc"));
        assert_eq!(miniboss_named(" Dragon  Fly "), Some("Dragon Fly"));
        assert_eq!(miniboss_named("High Orc"), None);
        assert_eq!(miniboss_named("Orc Hero"), None);
    }

    /// The user's case: a character of the Clock Tower meets Sieglouse; the fight's many hits
    /// bring one sound, the next Sieglouse (once the first was quiet for two minutes) another.
    #[test]
    fn one_sound_per_fight() {
        let mut f = Fights::default();
        assert!(f.fights("Fiese_Hexe", 0.0, &[hit("Clock"), hit("Alarm")]).is_empty());
        assert_eq!(f.fights("Fiese_Hexe", 1.0, &[hit("Clock"), hit("Sieglouse"), hit("Sieglouse")]), ["Sieglouse"]);
        for t in 2..60 {
            assert!(f.fights("Fiese_Hexe", t as f64, &[hit("Sieglouse")]).is_empty(), "{t}");
        }
        // Another character at the same one: its own line.
        assert_eq!(f.fights("Hödr", 30.0, &[hit("Sieglouse")]), ["Sieglouse"]);
        assert!(f.fights("Fiese_Hexe", 59.0 + QUIET - 1.0, &[hit("Sieglouse")]).is_empty());
        assert_eq!(f.fights("Fiese_Hexe", 59.0 + QUIET - 1.0 + QUIET + 1.0, &[hit("Sieglouse")]), ["Sieglouse"]);
    }

    #[test]
    fn the_message_names_boss_char_and_map() {
        let unix = 1_764_250_000;
        let at = crate::mvp::clock(unix);
        assert_eq!(message("Fiese_Hexe", "Sieglouse", Some("Clock Tower 2F"), unix), format!("Miniboss Sieglouse bei Fiese_Hexe auf Clock Tower 2F ({at})."));
        assert_eq!(message("Hödr", "Jeniffer", None, unix), format!("Miniboss Jeniffer bei Hödr ({at})."));
        assert_eq!(note_key("Fiese_Hexe", "General Orc"), "miniboss:fiesehexe:generalorc");
        assert_ne!(note_key("Fiese_Hexe", "Sieglouse"), note_key("Hödr", "Sieglouse"));
    }

    #[test]
    fn the_sound_does_not_pile_up() {
        let mut f = Fights::default();
        assert!(f.ring(100.0));
        assert!(!f.ring(101.0));
        assert!(!f.ring(100.0 + RING_GAP - 0.5));
        assert!(f.ring(100.0 + RING_GAP));
    }

    #[test]
    fn the_chime_is_a_wav_that_sounds() {
        let w = chime();
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize, w.len() - 44);
        let samples: Vec<i16> = w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        let secs = samples.len() as f32 / RATE as f32;
        assert!((1.2..1.8).contains(&secs), "{secs} s");
        let peak = samples.iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!((10_000..32_000).contains(&peak), "loud enough and never clipped: {peak}");
        // Quiet at both ends: no click.
        assert!(samples[0].unsigned_abs() < 500 && samples.last().unwrap().unsigned_abs() < 500);
    }
}
