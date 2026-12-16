//! MVP timers from what the game says in its chat windows.
//!
//! The user (22.11.2026): "Grindwatch soll die Announcements ingame nutzen, um MVP-Timer
//! anzuzeigen", then "er soll die Announcements ab jetzt lesen und den Timer dann bauen pro MVP,
//! wie er bekannt ist". Two kinds of lines name an MVP:
//!
//! - The game's boss alarm (the client's own texts, `MSI_APPEARANCE_TIME_OF_BOSSMON` and
//!   `…BOSSMON2` of `data\msgstringtable_ml.csv`, after a boss detector is used on a map):
//!   "Boss monster 'Baphomet' will appear in 1 hours 20 minutes." and "Boss monster 'Baphomet'
//!   will appear shortly.", in every language of the client. These tell the time to the minute.
//! - The server's announcements, which no file of the client holds. Seen so far (trackers'
//!   `mvp-ansagen.csv`, 28./29.11.2026): "Maya, the master of the dungeon, emerges from the deep
//!   darkness." when it appears, and the client's broadcast of a special drop, "[Name] has
//!   obtained 'Amon Ra Card' from [Amon Ra].", which tells that it was just defeated. Every line
//!   that names an MVP and is no player's chat or shout, no pickup and no damage line goes into
//!   `mvp-ansagen.csv` with its text, and one that says it appeared or was defeated (the words
//!   above and the usual ones of the client's languages, [`SPAWN_WORDS`], [`KILL_WORDS`]) moves
//!   its timer. Until 1.3.342 "emerges" and the drop were not known, so no announcement the
//!   trackers read ever started a timer.
//!
//! Per MVP the timer keeps when it last appeared and was last defeated, and when it appears
//! next: as the boss alarm said (exact), or, once a defeat and the next appearance were both
//! read, the defeat plus the shortest time seen between the two (learned). The clients of a PC
//! all see the same announcement: a line seen again within [`SAME_WITHIN`] is the same one.

use crate::{tr, trf};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The MVPs of Ragnarok Zero: the bosses the client names its subjugation reward boxes after
/// ("[Baphomet] Subjugation Reward Box (Standard)" in `assets/roz_items.txt`, 16 in the patch of
/// 12.11.2026).
pub const MVPS: [&str; 16] = [
    "Amon Ra",
    "Baphomet",
    "Dark Lord",
    "Doppelganger",
    "Dracula",
    "Drake",
    "Eddga",
    "Golden Thief Bug",
    "Maya",
    "Moonlight Flower",
    "Orc Hero",
    "Orc Lord",
    "Osiris",
    "Pharaoh",
    "Phreeoni",
    "Tao Gunka",
];

/// Within this many seconds the same thing read again (another client, another read of the same
/// window) is the same announcement.
pub const SAME_WITHIN: i64 = 180;
/// A respawn time learned from a defeat and the next appearance counts only within these bounds
/// (seconds): shorter is two announcements of one fight, longer a gap in the reading.
const RESPAWN_MIN: i64 = 10 * 60;
const RESPAWN_MAX: i64 = 24 * 3600;
/// The reminder comes this many seconds before an MVP is due.
pub const REMIND_BEFORE: i64 = 5 * 60;

/// The switch of the MVP timer (`AppConfig::mvp_timer`, on unless turned off): off, the tracker
/// reads no announcements.
static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Sets the switch of the MVP timer, at the start and when it is clicked.
pub fn set_enabled(on: bool) {
    ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the MVP timer reads announcements.
pub fn enabled() -> bool {
    ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// What a line says about an MVP.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// It appeared.
    Spawned,
    /// It was defeated.
    Killed,
    /// The boss alarm: it appears in this many seconds.
    DueIn(i64),
}

/// A line of a chat window that names an MVP.
#[derive(Clone, Debug, PartialEq)]
pub struct Sighting {
    /// The MVP as [`MVPS`] names it; a boss the alarm names that is none of them, as it wrote it.
    pub mvp: String,
    /// What the line says; `None`: it names the MVP, but not what happened (kept in the log only).
    pub kind: Option<Kind>,
}

/// Lower-case letters and digits, the OCR's usual look-alikes folded.
fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            '1' | 'i' | '|' => 'l',
            '0' => 'o',
            c => c,
        })
        .collect::<String>()
        .replace("rn", "m")
}

/// The MVP of [`MVPS`] a name stands for (case, spaces and the OCR's look-alikes aside).
pub fn mvp_named(name: &str) -> Option<&'static str> {
    let k = fold(name);
    MVPS.iter().copied().find(|m| fold(m) == k)
}

/// The boss alarm in each language of the client (`MSI_APPEARANCE_TIME_OF_BOSSMON`, then
/// `…BOSSMON2`), as patterns: the boss's name, then hours and minutes. Quotes as each language
/// writes them ('…', «…», “…”, […]) or lost by the OCR.
const ALARMS: [&str; 8] = [
    // en: "Boss monster '%s' will appear in %d hours %d minutes."
    r"boss\s*monster\s*Q(?P<n>.+?)Q\s*will\s*appear\s*in\s*(?P<h>\d+)\s*hours?\s*(?P<m>\d+)\s*minutes?",
    // de: "Das Bossmonster '%s' erscheint in %d Stunden und %d Minuten."
    r"bossmonster\s*Q(?P<n>.+?)Q\s*erscheint\s*in\s*(?P<h>\d+)\s*stunden?\s*und\s*(?P<m>\d+)\s*minuten?",
    // fr: "Le monstre boss « %s » apparaîtra dans %d h %d min."
    r"monstre\s*boss\s*Q(?P<n>.+?)Q\s*appara[iî]tra\s*dans\s*(?P<h>\d+)\s*h\s*(?P<m>\d+)\s*min",
    // es: "El monstruo jefe '%s' aparecerá dentro de %d h %d min."; es-LA: "… aparecerá en %02d hora(s) y %02d minuto(s)."
    r"monstruo\s*jefe\s*Q(?P<n>.+?)Q\s*aparecer[aá]\s*(?:dentro\s*de|en)\s*(?P<h>\d+)\s*(?:h|horas?|hora\(s\))\s*(?:y\s*)?(?P<m>\d+)\s*(?:min|minutos?|minuto\(s\))",
    // pt: "O MVP [%s] aparecerá em %02d hora(s) e %02d minuto(s)."
    r"o\s*mvp\s*Q(?P<n>.+?)Q\s*aparecer[aá]\s*em\s*(?P<h>\d+)\s*hora\(?s?\)?\s*e\s*(?P<m>\d+)\s*minuto",
    // id: "Boss monster '%s' akan muncul dalam %d jam %d menit."
    r"boss\s*monster\s*Q(?P<n>.+?)Q\s*akan\s*muncul\s*dalam\s*(?P<h>\d+)\s*jam\s*(?P<m>\d+)\s*menit",
    // tr: "Boss canavar '%s' %d saat %d dakika sonra ortaya çıkacak."
    r"boss\s*canavar\s*Q(?P<n>.+?)Q\s*(?P<h>\d+)\s*saat\s*(?P<m>\d+)\s*dakika",
    // en, de, fr, es, id, tr: "… will appear shortly." (pt says "in a minute" without a name)
    r"(?:boss\s*monster|bossmonster|boss\s*monstre|monstruo\s*jefe|boss\s*canavar)\s*Q(?P<n>.+?)Q\s*(?:will\s*appear\s*shortly|erscheint\s*in\s*k[uü]rze|appara[iî]tra\s*bient[oô]t|aparecer[aá]\s*en\s*breve|aparecer[aá]\s*dentro\s*de\s*1\s*minuto|akan\s*muncul\s*sebentar|birazdan)",
];

fn alarms() -> &'static [Regex] {
    static R: OnceLock<Vec<Regex>> = OnceLock::new();
    R.get_or_init(|| {
        // Q: any quote the languages use, or none (the OCR drops thin signs).
        let q = r#"[\s'‘’`´"“”«»\[\]]*"#;
        ALARMS.iter().map(|p| Regex::new(&format!("(?i){}", p.replace('Q', q))).unwrap()).collect()
    })
}

/// Words of an announcement that an MVP appeared, in the client's languages.
pub const SPAWN_WORDS: [&str; 16] = [
    "emerges", "emerged", "appeared", "has appeared", "spawned", "has spawned", "arrived", "erschienen", "aufgetaucht", "apparu", "apparue", "aparecido", "apareceu", "muncul", "ortaya çıktı", "awakened",
];
/// Words of an announcement that an MVP was defeated.
pub const KILL_WORDS: [&str; 18] = [
    "defeated", "killed", "slain", "slayed", "destroyed", "vanquished", "besiegt", "getötet", "erledigt", "bezwungen", "vaincu", "tué", "derrotado", "derrotó", "matado", "dikalahkan", "öldürüldü", "yenildi",
];

/// Whether a line is a player's chat ("Name : text", party and guild chat alike) or shout
/// ("Name's shout: text", also cut to "shou"), a pickup or a
/// damage line of the battle log: those name MVPs ("WTS Baphomet Card", "You got Baphomet Doll",
/// "[Baphomet] inflicted '345' damage.") without announcing anything.
fn not_an_announcement(line: &str) -> bool {
    let l = line.to_lowercase();
    let chat = line.split_once(" : ").is_some_and(|(who, _)| (1..=40).contains(&who.trim().chars().count()));
    chat || l.contains("'s shou") || l.contains("’s shou") || l.contains("you got") || l.contains("damage") || l.contains("inflicted") || l.contains("erhalten") && l.contains(" x ")
}

/// Whether `line` (lower case) is the client's broadcast of a drop from `mvp`
/// (`MSI_BROADCASTING_SPECIAL_ITEM_OBTAIN`: "[Name] has obtained 'Item' from [Monster]."): the
/// MVP was just defeated. The closing bracket may be read as a letter ("[Amon Ral").
fn dropped_by(line: &str, mvp: &str) -> bool {
    line.contains("obtained")
        && line.rsplit_once("from").is_some_and(|(_, src)| {
            let (src, want) = (fold(src), fold(mvp));
            src.starts_with(&want) && src.len() <= want.len() + 1
        })
}

/// Whether `words` appear in `line` (lower case) as words.
fn says(line: &str, words: &[&str]) -> bool {
    words.iter().any(|w| {
        line.match_indices(w).any(|(i, _)| {
            let before = line[..i].chars().next_back();
            let after = line[i + w.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
    })
}

/// The MVP a line names, as words of it (OCR look-alikes folded): the longest name first
/// ("Orc Lord" before nothing shorter, "Golden Thief Bug" whole).
fn named_in(line: &str) -> Option<&'static str> {
    let words: Vec<String> = line.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(fold).collect();
    let mut by_len: Vec<&'static str> = MVPS.to_vec();
    by_len.sort_by_key(|m| std::cmp::Reverse(m.len()));
    by_len.into_iter().find(|m| {
        let want: Vec<String> = m.split(' ').map(fold).collect();
        words.windows(want.len()).any(|w| w == want.as_slice())
    })
}

/// What a line of a chat window says about an MVP, if it names one.
pub fn read(line: &str) -> Option<Sighting> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    for re in alarms() {
        let Some(c) = re.captures(line) else { continue };
        let Some(n) = c.name("n") else { continue };
        let name = n.as_str().trim_matches(|c: char| !c.is_alphanumeric()).trim();
        if name.is_empty() {
            continue;
        }
        let mvp = mvp_named(name).map_or_else(|| name.to_string(), str::to_string);
        let secs = match (c.name("h"), c.name("m")) {
            (Some(h), Some(m)) => h.as_str().parse::<i64>().ok()? * 3600 + m.as_str().parse::<i64>().ok()? * 60,
            _ => 60,
        };
        return Some(Sighting { mvp, kind: Some(Kind::DueIn(secs)) });
    }
    if not_an_announcement(line) {
        return None;
    }
    let mvp = named_in(line)?;
    let l = line.to_lowercase();
    // "will appear" is the alarm's future, no appearance.
    let kind = if says(&l, &KILL_WORDS) || dropped_by(&l, mvp) {
        Some(Kind::Killed)
    } else if says(&l, &SPAWN_WORDS) && !l.contains("will appear") {
        Some(Kind::Spawned)
    } else {
        None
    };
    Some(Sighting { mvp: mvp.to_string(), kind })
}

/// One MVP's timer. Times are Unix seconds (wall clock: timers outlive the tracker).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timer {
    /// When it last appeared (announced).
    #[serde(default)]
    pub spawned: Option<i64>,
    /// When it was last defeated (announced).
    #[serde(default)]
    pub killed: Option<i64>,
    /// When it appears next.
    #[serde(default)]
    pub due: Option<i64>,
    /// `due` is what the game's boss alarm said (else: learned from `respawn`).
    #[serde(default)]
    pub due_exact: bool,
    /// The shortest and longest time seen from a defeat to the next appearance (seconds).
    #[serde(default)]
    pub respawn: Option<(i64, i64)>,
    /// The `due` a reminder was sent for.
    #[serde(default)]
    pub reminded: Option<i64>,
    /// The last line read about it.
    #[serde(default)]
    pub text: String,
}

/// What a sighting changed, for the message.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub mvp: String,
    pub kind: Kind,
    /// When it appears next, if known; `exact`: as the game said.
    pub due: Option<i64>,
    pub exact: bool,
}

/// The timers of all MVPs seen, by name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timers {
    #[serde(default)]
    pub mvps: BTreeMap<String, Timer>,
}

impl Timers {
    /// Takes a sighting read at `now`: `None` when it says nothing new (no kind, or the same seen
    /// within [`SAME_WITHIN`], from another client mostly).
    pub fn take(&mut self, s: &Sighting, text: &str, now: i64) -> Option<Change> {
        let kind = s.kind?;
        let t = self.mvps.entry(s.mvp.clone()).or_default();
        let recent = |at: Option<i64>| at.is_some_and(|at| (now - at).abs() < SAME_WITHIN);
        match kind {
            Kind::Spawned => {
                if recent(t.spawned) {
                    return None;
                }
                if let Some(k) = t.killed.filter(|k| t.spawned.is_none_or(|sp| sp < *k)) {
                    let gap = now - k;
                    if (RESPAWN_MIN..=RESPAWN_MAX).contains(&gap) {
                        t.respawn = Some(t.respawn.map_or((gap, gap), |(lo, hi)| (lo.min(gap), hi.max(gap))));
                    }
                }
                t.spawned = Some(now);
                t.due = None;
                t.due_exact = false;
            }
            Kind::Killed => {
                if recent(t.killed) {
                    return None;
                }
                t.killed = Some(now);
                t.due = t.respawn.map(|(lo, _)| now + lo);
                t.due_exact = false;
            }
            Kind::DueIn(secs) => {
                let due = now + secs;
                // The alarm says it every few minutes for 10 minutes: the same time, a minute off.
                if t.due_exact && t.due.is_some_and(|d| (d - due).abs() <= 90) {
                    return None;
                }
                t.due = Some(due);
                t.due_exact = true;
            }
        }
        t.text = text.to_string();
        Some(Change { mvp: s.mvp.clone(), kind, due: t.due, exact: t.due_exact })
    }

    /// The MVPs due within [`REMIND_BEFORE`] that were not reminded of for that time yet; marks
    /// them reminded. An MVP due long ago (no announcement came) is none.
    pub fn reminders(&mut self, now: i64) -> Vec<(String, i64, bool)> {
        let mut out = Vec::new();
        for (name, t) in self.mvps.iter_mut() {
            let Some(due) = t.due else { continue };
            if due - now <= REMIND_BEFORE && now - due < REMIND_BEFORE && t.reminded != Some(due) {
                t.reminded = Some(due);
                out.push((name.clone(), due, t.due_exact));
            }
        }
        out
    }

    /// The timers in the order the tab shows them: due ones first (soonest first), then the
    /// defeated without a known time (latest first), then the rest by name.
    pub fn listed(&self) -> Vec<(&String, &Timer)> {
        let mut v: Vec<(&String, &Timer)> = self.mvps.iter().collect();
        v.sort_by_key(|(name, t)| match (t.due, t.killed.max(t.spawned)) {
            (Some(d), _) => (0, d, (*name).clone()),
            (None, Some(last)) => (1, -last, (*name).clone()),
            (None, None) => (2, 0, (*name).clone()),
        });
        v
    }
}

/// The tab shows this many of the lines read lately.
pub const SHOWN_LINES: usize = 12;

/// The timers of this tracker and the lines it read lately: one for all clients, read by the
/// engine's reading and the window alike.
#[derive(Default)]
pub struct Book {
    pub timers: Timers,
    /// The lines read lately, newest last: Unix time, the character whose client read it, the line.
    pub lines: VecDeque<(i64, String, String)>,
    /// A line's key: when it was last read (all clients show an announcement: logged once).
    seen: HashMap<String, i64>,
    loaded: bool,
}

/// `mvp-timer.json` in the data folder: the timers over a restart.
pub fn timers_path() -> PathBuf {
    crate::config::data_dir().join("mvp-timer.json")
}

/// `mvp-ansagen.csv` in the data folder: every line read that names an MVP, with what it said.
pub fn log_path() -> PathBuf {
    crate::config::data_dir().join("mvp-ansagen.csv")
}

/// The book, read from `mvp-timer.json` on first use.
pub fn book() -> MutexGuard<'static, Book> {
    static B: OnceLock<Mutex<Book>> = OnceLock::new();
    let mut b = B.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if !b.loaded {
        b.loaded = true;
        if !cfg!(test) {
            b.timers = crate::config::load_json_or_keep(&timers_path());
        }
    }
    b
}

/// The word for a kind in the log and the tab.
pub fn kind_word(k: Option<Kind>) -> String {
    match k {
        Some(Kind::Spawned) => tr!("erschienen").to_string(),
        Some(Kind::Killed) => tr!("besiegt").to_string(),
        Some(Kind::DueIn(s)) => trf!("erscheint in {}", crate::notify::duration_words(s as f64)),
        None => tr!("erwähnt").to_string(),
    }
}

/// A Unix time as the clock shows it ("14:05").
pub fn clock(unix: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt(unix, 0).single().map_or_else(String::new, |t| t.format("%H:%M").to_string())
}

impl Book {
    /// A line `who`'s client read at Unix time `now` that names an MVP: logged once (another
    /// client's read of it within [`SAME_WITHIN`] is the same line), then taken by the timers.
    pub fn heard(&mut self, who: &str, line: &str, s: &Sighting, now: i64) -> Option<Change> {
        let k: String = line.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
        self.seen.retain(|_, at| now - *at < SAME_WITHIN);
        if self.seen.insert(k, now).is_some() {
            return None;
        }
        self.lines.push_back((now, who.to_string(), line.to_string()));
        while self.lines.len() > SHOWN_LINES {
            self.lines.pop_front();
        }
        if !cfg!(test) {
            use chrono::TimeZone;
            let at = chrono::Local.timestamp_opt(now, 0).single();
            let row = format!(
                "{};{};{};{};{};{}\n",
                at.map_or_else(String::new, |t| t.format("%d.%m.%Y").to_string()),
                at.map_or_else(String::new, |t| t.format("%H:%M:%S").to_string()),
                who.replace(';', ","),
                s.mvp.replace(';', ","),
                kind_word(s.kind).replace(';', ","),
                line.replace(';', ",")
            );
            crate::csvlog::append_later("mvp-ansagen.csv", &log_path(), "Datum;Uhrzeit;Charakter;MVP;Art;Zeile\n", row);
        }
        let change = self.timers.take(s, line, now);
        if change.is_some() {
            self.save();
        }
        change
    }

    /// The MVPs due within [`REMIND_BEFORE`] not reminded of yet (see `Timers::reminders`).
    pub fn reminders(&mut self, now: i64) -> Vec<(String, i64, bool)> {
        let r = self.timers.reminders(now);
        if !r.is_empty() {
            self.save();
        }
        r
    }

    fn save(&self) {
        if cfg!(test) {
            return;
        }
        let (path, timers) = (timers_path(), self.timers.clone());
        crate::writer::later("mvp-timer.json", move || {
            let _ = crate::config::save_json(&path, &timers);
        });
    }
}

/// The message about a change, for Telegram and WhatsApp.
pub fn message(c: &Change, now: i64) -> String {
    match (c.kind, c.due) {
        (Kind::Spawned, _) => trf!("MVP {} ist erschienen.", c.mvp),
        (Kind::Killed, Some(due)) => trf!("MVP {} wurde besiegt. Erscheint wieder ab etwa {} (gelernt aus den letzten Ansagen).", c.mvp, clock(due)),
        (Kind::Killed, None) => trf!("MVP {} wurde besiegt. Wann es wieder erscheint, lernt Grindwatch, sobald es das nächste Mal angesagt wird.", c.mvp),
        (Kind::DueIn(_), due) => {
            let due = due.unwrap_or(now);
            trf!("MVP {} erscheint um {} (in {}, laut Boss-Alarm des Spiels).", c.mvp, clock(due), crate::notify::duration_words((due - now).max(0) as f64))
        }
    }
}

/// The reminder shortly before an MVP is due.
pub fn reminder(mvp: &str, due: i64, exact: bool, now: i64) -> String {
    let left = crate::notify::duration_words((due - now).max(0) as f64);
    if exact {
        trf!("MVP {} erscheint in {} (um {}).", mvp, left, clock(due))
    } else {
        trf!("MVP {} kann in {} wieder erscheinen (um {}, gelernt aus den letzten Ansagen).", mvp, left, clock(due))
    }
}

/// The key a message is held back under while it repeats (`notify::Gate`): per MVP and what
/// happened, the time it is due for a due one.
pub fn note_key(mvp: &str, what: &str, due: Option<i64>) -> String {
    let k: String = mvp.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    format!("mvp:{k}:{what}:{}", due.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_from_every_client_is_logged_once() {
        let mut b = Book::default();
        let s = Sighting { mvp: "Baphomet".into(), kind: Some(Kind::Killed) };
        let at = 1_800_000_000;
        assert!(b.heard("A", "Baphomet has been defeated!", &s, at).is_some());
        assert_eq!(b.heard("B", "Baphomet has been defeated!", &s, at + 2), None);
        assert_eq!(b.lines.len(), 1);
        // Read with a slip by a third client: logged, but the timer knows it already.
        assert_eq!(b.heard("C", "Baph0met has been defeated!", &s, at + 3), None);
        assert_eq!(b.lines.len(), 2);
    }

    #[test]
    fn messages_say_what_is_known() {
        let at = 1_800_000_000;
        let c = Change { mvp: "Drake".into(), kind: Kind::DueIn(3600), due: Some(at + 3600), exact: true };
        assert!(message(&c, at).contains("Drake"));
        assert!(message(&c, at).contains(&clock(at + 3600)));
        assert_ne!(note_key("Drake", "due", Some(1)), note_key("Drake", "due", Some(2)));
        assert!(reminder("Drake", at + 300, true, at).contains("5 min"));
    }

    fn kind(line: &str) -> Option<(String, Option<Kind>)> {
        read(line).map(|s| (s.mvp, s.kind))
    }

    #[test]
    fn the_games_boss_alarm_in_its_languages() {
        let due = |h: i64, m: i64| Some(Kind::DueIn(h * 3600 + m * 60));
        assert_eq!(kind("Boss monster 'Baphomet' will appear in 1 hours 20 minutes."), Some(("Baphomet".into(), due(1, 20))));
        assert_eq!(kind("Boss monster Baphomet will appear in 0 hours 5 minutes"), Some(("Baphomet".into(), due(0, 5))), "quotes lost");
        assert_eq!(kind("Das Bossmonster 'Orc Hero' erscheint in 2 Stunden und 3 Minuten."), Some(("Orc Hero".into(), due(2, 3))));
        assert_eq!(kind("Le monstre boss « Maya » apparaîtra dans 0 h 42 min."), Some(("Maya".into(), due(0, 42))));
        assert_eq!(kind("El monstruo jefe 'Drake' aparecerá dentro de 1 h 2 min."), Some(("Drake".into(), due(1, 2))));
        assert_eq!(kind("El monstruo jefe “Eddga” aparecerá en 01 hora(s) y 05 minuto(s)."), Some(("Eddga".into(), due(1, 5))));
        assert_eq!(kind("O MVP [Osiris] aparecerá em 00 hora(s) e 30 minuto(s)."), Some(("Osiris".into(), due(0, 30))));
        assert_eq!(kind("Boss monster 'Tao Gunka' akan muncul dalam 3 jam 0 menit."), Some(("Tao Gunka".into(), due(3, 0))));
        assert_eq!(kind("Boss canavar 'Pharaoh' 1 saat 1 dakika sonra ortaya çıkacak."), Some(("Pharaoh".into(), due(1, 1))));
        assert_eq!(kind("Boss monster 'Moonlight Flower' will appear shortly."), Some(("Moonlight Flower".into(), Some(Kind::DueIn(60)))));
        assert_eq!(kind("Das Bossmonster 'Eddga' erscheint in Kürze."), Some(("Eddga".into(), Some(Kind::DueIn(60)))));
        // The OCR's look-alikes in the name; a boss that is no MVP of the list keeps its name.
        assert_eq!(kind("Boss monster 'Baph0met' will appear in 1 hours 0 minutes."), Some(("Baphomet".into(), due(1, 0))));
        assert_eq!(kind("Boss monster 'Vagabond Wolf' will appear in 0 hours 10 minutes."), Some(("Vagabond Wolf".into(), due(0, 10))));
    }

    #[test]
    fn announcements_that_name_an_mvp() {
        assert_eq!(kind("[Baphomet] has appeared in Glast Heim!"), Some(("Baphomet".into(), Some(Kind::Spawned))));
        assert_eq!(kind("Player Bob has defeated the MVP Golden Thief Bug!"), Some(("Golden Thief Bug".into(), Some(Kind::Killed))));
        assert_eq!(kind("Orc Hero wurde besiegt."), Some(("Orc Hero".into(), Some(Kind::Killed))));
        assert_eq!(kind("Moonlight Flower ist erschienen"), Some(("Moonlight Flower".into(), Some(Kind::Spawned))));
        // Named, but nothing said about it: kept in the log only.
        assert_eq!(kind("The Orc Lord stirs in the depths"), Some(("Orc Lord".into(), None)));
        // Not "Orc Lord" in "Orc Lordship", not Drake in "Drakes".
        assert_eq!(kind("Drakes have appeared"), None);
    }

    /// The lines the game showed, as the trackers read them (28./29.11.2026).
    #[test]
    fn the_servers_announcements_as_read() {
        assert_eq!(kind("Maya, the master of the dungeon, emerges from the deep darkness."), Some(("Maya".into(), Some(Kind::Spawned))));
        for l in ["[DeVerm**] has obtained 'Amon Ra Card' from [Amon Ra].", "[DeVerm**] has obtained 'Amon Ra Card' from [Amon Ral", "has obtained 'ArnonRaC' from [Amon Ra]."] {
            assert_eq!(kind(l), Some(("Amon Ra".into(), Some(Kind::Killed))), "{l}");
        }
        // The same card from somewhere else says nothing about the MVP.
        assert_eq!(kind("[DeVerm**] has obtained 'Amon Ra Card' from [Old Card Album]."), Some(("Amon Ra".into(), None)));
        // Players' shouts, also ones that use the announcement's words.
        assert_eq!(read("Nyarumist's Shout: S> Orc Hero Card or trade against Dracula card"), None);
        assert_eq!(read("Fake Orc Hero's shou What is real? The strong one is the real one."), None);
        assert_eq!(read("Bob's shout: Maya appeared!"), None);
    }

    #[test]
    fn chat_pickups_and_damage_are_no_announcements() {
        assert_eq!(read("Seller99 : WTS Baphomet Card 50m"), None);
        assert_eq!(read("Bob : Phreeoni appeared?? where"), None);
        assert_eq!(read("You got Baphomet Doll (1)."), None);
        assert_eq!(read("[Baphomet] inflicted '345' damage."), None);
        assert_eq!(read("[Osiris] received '5940' damage."), None);
        assert_eq!(read("You got Fly Wing (1)."), None);
        assert_eq!(read(""), None);
    }

    fn sight(mvp: &str, kind: Kind) -> Sighting {
        Sighting { mvp: mvp.into(), kind: Some(kind) }
    }

    #[test]
    fn a_timer_per_mvp_as_far_as_it_is_known() {
        let mut t = Timers::default();
        let at = 1_800_000_000;
        // Defeated: no time known yet.
        let c = t.take(&sight("Baphomet", Kind::Killed), "Baphomet defeated", at).unwrap();
        assert_eq!((c.due, c.exact), (None, false));
        // The same line from the next client a minute later: the same announcement.
        assert_eq!(t.take(&sight("Baphomet", Kind::Killed), "Baphomet defeated", at + 60), None);
        // It appears 2 h later: the respawn time is learned.
        t.take(&sight("Baphomet", Kind::Spawned), "Baphomet appeared", at + 7200).unwrap();
        assert_eq!(t.mvps["Baphomet"].respawn, Some((7200, 7200)));
        // Next defeat: due again 2 h later, learned (not exact).
        let c = t.take(&sight("Baphomet", Kind::Killed), "Baphomet defeated", at + 9000).unwrap();
        assert_eq!((c.due, c.exact), (Some(at + 9000 + 7200), false));
        // The game's alarm sets it to the minute.
        let c = t.take(&sight("Baphomet", Kind::DueIn(3000)), "alarm", at + 10_000).unwrap();
        assert_eq!((c.due, c.exact), (Some(at + 13_000), true));
        // The alarm again three minutes on: the same time.
        assert_eq!(t.take(&sight("Baphomet", Kind::DueIn(2820)), "alarm", at + 10_180), None);
        // A line without a kind changes nothing.
        assert_eq!(t.take(&Sighting { mvp: "Baphomet".into(), kind: None }, "x", at + 10_200), None);
        // Two announcements of one fight a minute apart teach no respawn time.
        let mut u = Timers::default();
        u.take(&sight("Maya", Kind::Killed), "", at);
        u.take(&sight("Maya", Kind::Spawned), "", at + 240);
        assert_eq!(u.mvps["Maya"].respawn, None);
    }

    #[test]
    fn a_reminder_once_shortly_before_an_mvp_is_due() {
        let mut t = Timers::default();
        let at = 1_800_000_000;
        t.take(&sight("Drake", Kind::DueIn(3600)), "", at);
        assert!(t.reminders(at + 3000).is_empty());
        assert_eq!(t.reminders(at + 3600 - 240), vec![("Drake".to_string(), at + 3600, true)]);
        assert!(t.reminders(at + 3600 - 200).is_empty(), "once");
        // Long past its time without an announcement: no reminder.
        let mut u = Timers::default();
        u.take(&sight("Eddga", Kind::DueIn(60)), "", at);
        assert!(u.reminders(at + 3600).is_empty());
    }

    #[test]
    fn the_tab_lists_due_mvps_first() {
        let mut t = Timers::default();
        let at = 1_800_000_000;
        t.take(&sight("Maya", Kind::Killed), "", at);
        t.take(&sight("Drake", Kind::DueIn(600)), "", at);
        t.take(&sight("Eddga", Kind::DueIn(300)), "", at);
        t.take(&sight("Osiris", Kind::Killed), "", at + 100);
        let names: Vec<&str> = t.listed().iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Eddga", "Drake", "Osiris", "Maya"]);
    }

    #[test]
    fn timers_survive_a_restart() {
        let mut t = Timers::default();
        t.take(&sight("Phreeoni", Kind::DueIn(600)), "Boss monster 'Phreeoni' will appear in 0 hours 10 minutes.", 1_800_000_000);
        let json = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<Timers>(&json).unwrap(), t);
        assert_eq!(serde_json::from_str::<Timers>("{}").unwrap(), Timers::default());
    }
}
