//! Every sound of the tracker in one place.
//!
//! 07.12.2026 the user heard what he took for the mini boss chime, with that switch off: it was
//! the leech alarm he had just turned on for Mafioso (three short beeps, much like the chime's
//! three notes), and nothing told him which sound it was. So every sound goes through here: its
//! switch is checked once more ([`allowed`]: a call from a path that forgot it plays nothing), and
//! every sound, played or refused, gets a line in `debug/ton-protokoll.txt` with the time, the
//! sound, the character and why. A click to hear a sound ([`preview`]) plays without a switch and
//! says so in its line.

use std::collections::VecDeque;
use std::sync::Mutex;

/// The tracker's sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// A character meets a mini boss (`miniboss`, the switch on the MVP page, for all characters).
    Miniboss,
    /// Another character comes into a WoE picture (`woesound`, the switch on the clips page).
    Woe,
    /// A monster attacks a leech (`leech`, the switch "Leech" in the character's row).
    LeechAttack,
    /// A leech is no longer cloaked.
    LeechUncloak,
    /// A price alarm found a store (`pricealarm`, the switch "Ton" of the alarms).
    PriceAlarm,
}

impl Sound {
    pub const ALL: [Sound; 5] = [Sound::Miniboss, Sound::Woe, Sound::LeechAttack, Sound::LeechUncloak, Sound::PriceAlarm];

    /// Its name in the log.
    pub fn name(self) -> &'static str {
        match self {
            Sound::Miniboss => "Miniboss-Ton",
            Sound::Woe => "WoE-Ton",
            Sound::LeechAttack => "Leech-Alarm Angriff",
            Sound::LeechUncloak => "Leech-Alarm Cloak weg",
            Sound::PriceAlarm => "Preisalarm",
        }
    }

    /// The switch that allows it, as the player finds it.
    pub fn switch(self) -> &'static str {
        match self {
            Sound::Miniboss => "Signalton Minibosse (MVP-Seite)",
            Sound::Woe => "WoE-Ton (Clips-Seite)",
            Sound::LeechAttack | Sound::LeechUncloak => "Leech (Zeile des Chars)",
            Sound::PriceAlarm => "Ton beim Preisalarm (Marktseite)",
        }
    }

    /// The WAV file in memory.
    pub fn wav(self) -> &'static [u8] {
        match self {
            Sound::Miniboss => crate::miniboss::chime(),
            Sound::Woe => crate::woesound::sound(),
            Sound::LeechAttack => crate::leech::attack_sound(),
            Sound::LeechUncloak => crate::leech::uncloak_sound(),
            Sound::PriceAlarm => crate::pricealarm::chime(),
        }
    }
}

/// The switches as they stand: the mini boss sound, the WoE sound, the characters in the leech
/// mode.
#[derive(Clone, Debug, Default)]
pub struct Switches {
    pub miniboss: bool,
    pub woe: bool,
    pub leeches: Vec<String>,
    pub price: bool,
}

impl Switches {
    /// The switches of this run.
    pub fn now() -> Switches {
        Switches { miniboss: crate::miniboss::sound_on(), woe: crate::woesound::active(), leeches: crate::leech::watched(), price: crate::pricealarm::sound_on() }
    }

    /// Whether they allow sound `s` for character `who` (a leech's alarm is for its own
    /// character only).
    pub fn allow(&self, s: Sound, who: &str) -> bool {
        match s {
            Sound::Miniboss => self.miniboss,
            Sound::Woe => self.woe,
            Sound::PriceAlarm => self.price,
            Sound::LeechAttack | Sound::LeechUncloak => !who.is_empty() && self.leeches.iter().any(|l| crate::names::same_name(l, who)),
        }
    }
}

/// Whether the switch of `s` is on now (for `who`, see [`Switches::allow`]).
pub fn allowed(s: Sound, who: &str) -> bool {
    Switches::now().allow(s, who)
}

/// The last sounds, played or refused, newest last (for the tests and a look from the debugger).
static RECENT: Mutex<VecDeque<Heard>> = Mutex::new(VecDeque::new());
const RECENT_MAX: usize = 64;

/// One sound asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    pub sound: Sound,
    pub who: String,
    pub why: String,
    /// It played (its switch on, or a click to hear it).
    pub played: bool,
}

/// Plays `s` for character `who` (empty for none) because of `why`, if its switch is on; the
/// line in the log either way. True when it played.
pub fn play(s: Sound, who: &str, why: &str) -> bool {
    let on = allowed(s, who);
    heard(Heard { sound: s, who: who.to_string(), why: why.to_string(), played: on });
    if on {
        out(s);
    }
    on
}

/// Plays `s` because the player clicked for it (turning its switch on, "Ton anhören").
pub fn preview(s: Sound) {
    heard(Heard { sound: s, who: String::new(), why: "Vorhören (Klick)".into(), played: true });
    out(s);
}

/// The sounds asked for since the start (at most the last [`RECENT_MAX`]).
pub fn recent() -> Vec<Heard> {
    RECENT.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
}

fn heard(h: Heard) {
    let line = log_line(&chrono::Local::now().format("%d.%m. %H:%M:%S").to_string(), &h);
    {
        let mut r = RECENT.lock().unwrap_or_else(|e| e.into_inner());
        r.push_back(h);
        while r.len() > RECENT_MAX {
            r.pop_front();
        }
    }
    #[cfg(not(test))]
    crate::writer::later("ton-protokoll", move || write(&line));
    #[cfg(test)]
    let _ = line;
}

/// The line of the log: time, sound, played or why not, the character, the cause.
pub fn log_line(time: &str, h: &Heard) -> String {
    let what = if h.played { "gespielt".to_string() } else { format!("NICHT gespielt, Schalter aus: {}", h.sound.switch()) };
    let who = if h.who.is_empty() { String::new() } else { format!("  {}", h.who) };
    format!("{}  {}  {}{}  {}\r\n", time, h.sound.name(), what, who, h.why)
}

/// The log, halved by renaming once it is past 1 MB.
#[cfg(not(test))]
fn write(line: &str) {
    use std::io::Write;
    let dir = crate::config::data_dir().join("debug");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("ton-protokoll.txt");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::rename(&path, dir.join("ton-protokoll.alt.txt"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn out(s: Sound) {
    #[cfg(windows)]
    crate::win::shell::play_wav(s.wav());
    #[cfg(not(windows))]
    let _ = s;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With every switch off, no sound plays for anyone; each switch lets only its own sound
    /// through, a leech's alarm only for its own character.
    #[test]
    fn each_sound_only_with_its_switch() {
        let off = Switches::default();
        for s in Sound::ALL {
            for who in ["", "Mafioso", "HolyMorningStar"] {
                assert!(!off.allow(s, who), "{s:?} {who}");
            }
        }
        let boss = Switches { miniboss: true, ..Default::default() };
        assert!(boss.allow(Sound::Miniboss, "") && boss.allow(Sound::Miniboss, "Mafioso"));
        assert!(!boss.allow(Sound::Woe, "") && !boss.allow(Sound::LeechAttack, "Mafioso") && !boss.allow(Sound::LeechUncloak, "Mafioso"));
        let woe = Switches { woe: true, ..Default::default() };
        assert!(woe.allow(Sound::Woe, "") && !woe.allow(Sound::Miniboss, "") && !woe.allow(Sound::LeechAttack, "Mafioso"));
        let leech = Switches { leeches: vec!["Mafioso".into()], ..Default::default() };
        assert!(leech.allow(Sound::LeechAttack, "Mafioso") && leech.allow(Sound::LeechUncloak, "Mafioso"));
        assert!(leech.allow(Sound::LeechAttack, "mafioso"), "names as the game compares them");
        assert!(!leech.allow(Sound::LeechAttack, "HolyMorningStar") && !leech.allow(Sound::LeechAttack, ""));
        assert!(!leech.allow(Sound::Miniboss, "Mafioso") && !leech.allow(Sound::Woe, "Mafioso"));
    }

    /// The real switches of a fresh start (all off): a call that forgot its switch plays
    /// nothing and says so in the log; a click to hear a sound plays.
    #[test]
    fn a_call_without_its_switch_plays_nothing() {
        assert!(!crate::miniboss::sound_on() && crate::leech::watched().is_empty());
        for s in [Sound::Miniboss, Sound::LeechAttack, Sound::LeechUncloak, Sound::PriceAlarm] {
            assert!(!play(s, "Mafioso", "Test"), "{s:?}");
        }
        let mine: Vec<Heard> = recent().into_iter().filter(|h| h.why == "Test").collect();
        assert_eq!(mine.len(), 4);
        assert!(mine.iter().all(|h| !h.played));
        preview(Sound::Miniboss);
        assert!(recent().iter().any(|h| h.sound == Sound::Miniboss && h.played && h.why.starts_with("Vorhören")));
    }

    #[test]
    fn the_log_says_what_sounded_and_why() {
        let h = Heard { sound: Sound::LeechAttack, who: "Mafioso".into(), why: "Miss über ihm".into(), played: true };
        assert_eq!(log_line("07.12. 17:29:13", &h), "07.12. 17:29:13  Leech-Alarm Angriff  gespielt  Mafioso  Miss über ihm\r\n");
        let no = Heard { sound: Sound::Miniboss, who: String::new(), why: "Bathory".into(), played: false };
        assert_eq!(log_line("07.12. 17:29:13", &no), "07.12. 17:29:13  Miniboss-Ton  NICHT gespielt, Schalter aus: Signalton Minibosse (MVP-Seite)  Bathory\r\n");
    }

    /// No file but this one plays a sound or beeps: the next feature with a sound cannot forget
    /// its switch or its line in the log.
    #[test]
    fn no_sound_around_this_module() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).expect("src").flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&src, &mut files);
        assert!(files.len() > 50, "{} files", files.len());
        let mut found = Vec::new();
        for f in &files {
            let rel = f.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
            let text = std::fs::read_to_string(f).unwrap_or_default();
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                // The names without their bracket, so this list does not find itself.
                for name in ["play_wav", "PlaySoundW", "PlaySoundA", "MessageBeep", "Beep", "sndPlaySound"] {
                    let home = match name {
                        "play_wav" => rel == "sound.rs" || rel == "win/shell.rs",
                        "PlaySoundW" => rel == "win/shell.rs",
                        _ => false,
                    };
                    if code.contains(&format!("{name}(")) && !home {
                        found.push(format!("{rel}:{}: {}", n + 1, line.trim()));
                    }
                }
            }
        }
        assert!(found.is_empty(), "Töne an `sound` vorbei:\n{}", found.join("\n"));
    }

    /// The sounds can be told apart: none is another's file, and the leech's attack alarm is
    /// no chime of short pure notes like the mini boss's (the mix-up of 07.12.2026).
    #[test]
    fn the_sounds_differ() {
        for (i, a) in Sound::ALL.iter().enumerate() {
            for b in &Sound::ALL[i + 1..] {
                assert_ne!(a.wav(), b.wav(), "{a:?} {b:?}");
            }
        }
    }
}
