//! Clips of the game windows, written by themselves when something happens (each kind off until
//! the player turns it on on its page):
//! - Todes-Clips (the skull at the top): when a character dies, the seconds before it.
//! - WoE-Clips (the castle with "WoE" at the top): the whole War of Emperium of every character on a
//!   map of it, in pieces of `PIECE_SECS` (`woeclips\aufnahme\`, see `woe_lines`). In the WoE the
//!   game shows no battle log, no damage numbers and no HP, only a player falling (the user,
//!   13.12. and 16.12.2026: only the death animation may count), so no chat line makes a WoE clip;
//!   clips of the falls alone come once a recognition of the death animation is proven on these
//!   recordings. `WoeWatch` (fights from damage lines, 1.3.299) is no longer used for it.
//!
//! How many seconds before the event a clip holds is set on each page (`MIN_SECS` to `MAX_SECS`);
//! `AFTER_SECS` (a death) or `FIGHT_AFTER` (a fight) after it come along. The clips go to `todesclips\` and `woeclips\` in the data
//! folder; each page lists and plays its own. Nothing of it is sent anywhere.
//!
//! The pictures come from the tracker's own recording of every game window while either switch is
//! on (`win::cliprec`: Windows Graphics Capture takes each window's own picture, also when other
//! windows lie over it, 10 a second, halved, kept as JPEG in memory for as long as the longest clip
//! needs). Up to 1.3.295 NVIDIA Instant Replay recorded instead: it saw only the screen or one
//! Ragnarok window of its own choice (20.11.2026). The clip is written as MP4 (H.264) through Media
//! Foundation; minimized windows give no pictures.

use crate::hits::Hit;
use crate::trf;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Seconds before the event a clip holds, as the pages allow to set it, and by default.
pub const MIN_SECS: u32 = 5;
pub const MAX_SECS: u32 = 60;
pub const DEATH_SECS_DEFAULT: u32 = 15;
pub const WOE_SECS_DEFAULT: u32 = 20;
/// And after a death: it is read a moment after it happened.
pub const AFTER_SECS: f64 = 2.0;
/// A fight with a player is over when the character has not hit him for this long (the user's
/// choice, 20.11.2026: "eher 10 sekunden ohne treffer").
pub const FIGHT_GAP: f64 = 10.0;
/// A fight's clip goes on this long after the last hit: a player who falls to it or to someone
/// else right after falls in the clip.
pub const FIGHT_AFTER: f64 = 5.0;
/// Fights of one character that end this close together make one clip.
pub const FIGHT_MERGE: f64 = 3.0;
/// Clips kept of the deaths and of the fights; older ones go when a new one comes (a few MB each;
/// a War of Emperium brings many fights).
pub const KEEP: usize = 100;
pub const KEEP_WOE: usize = 200;
/// The WoE recording: pieces of this many seconds, and how many of them stay (300 = 2.5 hours of
/// one character, about 10 MB each).
pub const PIECE_SECS: f64 = 30.0;
pub const KEEP_PIECES: usize = 300;
/// A piece left shorter than this when the character leaves the map is not written.
const PIECE_MIN: f64 = 3.0;
/// Pictures a clip needs at least (half a second).
#[cfg_attr(not(windows), allow(dead_code))]
const MIN_PICTURES: usize = 5;

static ON: AtomicBool = AtomicBool::new(false);
static WOE_ON: AtomicBool = AtomicBool::new(false);
static DEATH_SECS: AtomicU32 = AtomicU32::new(DEATH_SECS_DEFAULT);
static WOE_SECS: AtomicU32 = AtomicU32::new(WOE_SECS_DEFAULT);

/// The recording runs while either switch is on, keeping what the longest clip needs.
fn update_recording() {
    // A fight's end is seen `FIGHT_GAP` after its last hit and its clip reaches `FIGHT_AFTER` past
    // it; 5 s more for a tick that comes late.
    // The WoE recording writes a piece every `PIECE_SECS`, a tick or a few late.
    let keep = (DEATH_SECS.load(Ordering::Relaxed).max(WOE_SECS.load(Ordering::Relaxed)) as f64 + FIGHT_GAP + FIGHT_AFTER + 5.0).max(PIECE_SECS + 15.0);
    os::set_keep(keep);
    os::set_running(enabled() || woe_enabled());
}

/// The switch on the death clips' page (`AppConfig::death_clips`), set at the start and when it is
/// clicked.
pub fn set_enabled(on: bool) {
    ON.store(on, Ordering::Relaxed);
    update_recording();
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The switch on the WoE page (`AppConfig::woe_clips`).
pub fn set_woe_enabled(on: bool) {
    WOE_ON.store(on, Ordering::Relaxed);
    update_recording();
}

pub fn woe_enabled() -> bool {
    WOE_ON.load(Ordering::Relaxed)
}

/// Seconds before the event of a death clip and of a WoE clip (each clamped to what the pages
/// allow).
pub fn set_lengths(death: u32, woe: u32) {
    DEATH_SECS.store(death.clamp(MIN_SECS, MAX_SECS), Ordering::Relaxed);
    WOE_SECS.store(woe.clamp(MIN_SECS, MAX_SECS), Ordering::Relaxed);
    update_recording();
}

pub fn lengths() -> (u32, u32) {
    (DEATH_SECS.load(Ordering::Relaxed), WOE_SECS.load(Ordering::Relaxed))
}

/// How many game windows are being recorded right now, the memory the pictures take (bytes), and
/// what last went wrong with it.
pub fn recording() -> (usize, usize, Option<String>) {
    os::status()
}

/// What a clip shows.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The character died.
    #[default]
    Tod,
    /// The character knocked a player down (the game said so).
    Kill,
    /// Clips of 1.3.297: the character hit a player another one of the characters knocked down.
    Beteiligt,
    /// The character fought a player (hit him) until the last hit, on a WoE map.
    Kampf,
    /// A piece of the recording of a character's whole War of Emperium (`woe_lines`).
    Aufnahme,
}

impl Kind {
    fn woe(self) -> bool {
        self != Kind::Tod
    }
}

/// One clip: its video next to it as `<name>.json` in its folder (`dir` or `woe_dir`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Clip {
    pub char: String,
    pub map: Option<String>,
    /// The event (the death, the kill), unix seconds.
    pub died: f64,
    /// What the tracker saw right before a death ("HP 0/2781 gelesen, …").
    pub cause: Option<String>,
    pub kind: Kind,
    /// The player knocked down or fought (WoE clips; several fought at once: "A, B").
    pub victim: Option<String>,
    /// The video: a file name in the clip's folder (or a whole path).
    pub video: String,
    /// Where the clip's seconds start in the video (0 for the clips written here), and how long
    /// they are.
    pub start: f64,
    pub secs: f64,
    /// The clip's own json file name (not saved; set when read).
    #[serde(skip)]
    pub file: String,
}

impl Clip {
    fn folder(&self) -> PathBuf {
        if self.kind == Kind::Aufnahme {
            pieces_dir()
        } else if self.kind.woe() {
            woe_dir()
        } else {
            dir()
        }
    }

    /// The video's path.
    pub fn video_path(&self) -> PathBuf {
        let p = PathBuf::from(&self.video);
        if p.is_absolute() {
            p
        } else {
            self.folder().join(p)
        }
    }

    /// The event in local time, "20.11. 14:32:05".
    pub fn when(&self) -> String {
        let t = chrono::DateTime::from_timestamp_millis((self.died * 1000.0) as i64).map(|t| t.with_timezone(&chrono::Local));
        t.map_or_else(String::new, |t| t.format("%d.%m. %H:%M:%S").to_string())
    }
}

/// For the pages.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// What is being done right now.
    pub busy: Option<String>,
    /// How the last death went, and the last WoE event: the text and whether it failed.
    pub last: Option<(String, bool)>,
    pub last_woe: Option<(String, bool)>,
    /// Goes up whenever clips came or went.
    pub version: u64,
}

static STATE: Mutex<State> = Mutex::new(State { busy: None, last: None, last_woe: None, version: 0 });

pub fn state() -> State {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set(f: impl FnOnce(&mut State)) {
    f(&mut STATE.lock().unwrap_or_else(|e| e.into_inner()));
}

fn data() -> PathBuf {
    crate::config::config_path().parent().map(Path::to_path_buf).unwrap_or_default()
}

/// The folder of the death clips, in the data folder.
pub fn dir() -> PathBuf {
    data().join("todesclips")
}

/// The folder of the WoE clips, in the data folder.
pub fn woe_dir() -> PathBuf {
    data().join("woeclips")
}

/// The folder of the WoE recording's pieces.
pub fn pieces_dir() -> PathBuf {
    woe_dir().join("aufnahme")
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A line in `verlauf.txt` of the folder: what was done for each event, for when a clip is missing.
fn note(folder: &Path, text: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(folder);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(folder.join("verlauf.txt")) {
        let _ = write!(f, "{}  {}\r\n", chrono::Local::now().format("%d.%m.%Y %H:%M:%S"), text);
    }
}

struct Event {
    kind: Kind,
    char: String,
    map: Option<String>,
    unix: f64,
    cause: Option<String>,
    victim: Option<String>,
    hwnd: Option<isize>,
    /// Seconds before and after the event the clip holds.
    before: f64,
    after: f64,
}

fn send(e: Event) {
    static TX: OnceLock<Mutex<Sender<Event>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("clips".into()).spawn(move || run(rx));
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(e);
}

/// A character died at `unix` in its window `hwnd`: with the switch on, its clip is made in the
/// background. Called by the engine when the death goes out as a message.
pub fn died(char: &str, map: Option<&str>, unix: f64, cause: Option<&str>, hwnd: Option<isize>) {
    if !enabled() {
        return;
    }
    let before = DEATH_SECS.load(Ordering::Relaxed) as f64;
    send(Event { kind: Kind::Tod, char: char.to_string(), map: map.map(String::from), unix, cause: cause.map(String::from), victim: None, hwnd, before, after: AFTER_SECS });
}

/// One fight of a character with a player: its window, the player as read and as a key, when it
/// last hit him.
struct Fight {
    char: String,
    hwnd: isize,
    victim: String,
    key: String,
    last: f64,
}

/// A clip a fight or a kill asks for: the character, its window, the kind, the player (several
/// joined with ", "), and the moment the clip is anchored at (the last hit, the kill line).
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub char: String,
    pub hwnd: isize,
    pub kind: Kind,
    pub victims: String,
    pub at: f64,
}

/// The fights of the player's characters with players, from their own battle log lines.
///
/// - A fight starts with a character's first line of damage it dealt to a player ("Sie haben [X]
///   '1234' Schaden zugefügt"), on a map of the War of Emperium (`mapnames::is_siege`); hits on
///   monsters (the Emperium, the guardians: their names are in the client's monster table) count
///   not. Each further such line on the same player (the same name, or one OCR slip apart in a
///   name of more than five letters) carries it on.
/// - It is over when the character has not hit that player for `FIGHT_GAP` seconds (he fell, ran,
///   or the character turned to someone else): a clip of the character's window from the set
///   seconds before the last hit up to `FIGHT_AFTER` after it.
/// - Fights of one character that end in the same tick make one clip naming all those players.
/// - Should the game write the kill line ("Du hast X kampfunfähig gemacht"), that makes a clip
///   marked as a kill at once, and the fight with X ends without one of its own.
#[derive(Default)]
pub struct WoeWatch {
    fights: Vec<Fight>,
    /// Kills already made a clip of: character, player key, time (one kill shown twice, once).
    killed: Vec<(String, String, f64)>,
}

/// Two reads of a player's name are the same player: the same letters and digits, or one OCR
/// slip apart in a name of more than five.
fn same_player(a: &str, b: &str) -> bool {
    a == b || (a.len().min(b.len()) > 5 && strsim::osa_distance(a, b) <= 1)
}

impl WoeWatch {
    /// One tick of a character (window `hwnd`) at `unix`: its hits and the players it knocked
    /// down; `siege`: it stands on a map of the War of Emperium. Returns the clips to make.
    pub fn tick(&mut self, char: &str, hwnd: isize, unix: f64, siege: bool, hits: &[Hit], slain: &[String], is_monster: impl Fn(&str) -> bool) -> Vec<Made> {
        let mut out = Vec::new();
        self.killed.retain(|k| unix - k.2 <= 30.0);
        if siege {
            for h in hits.iter().filter(|h| !h.taken && !is_monster(&h.monster)) {
                let key = crate::lootmap::key(&h.monster);
                if key.len() < 2 {
                    continue;
                }
                match self.fights.iter_mut().find(|f| f.char == char && same_player(&f.key, &key)) {
                    Some(f) => f.last = unix,
                    None => self.fights.push(Fight { char: char.to_string(), hwnd, victim: h.monster.clone(), key, last: unix }),
                }
            }
            for victim in slain {
                let key = crate::lootmap::key(victim);
                if key.len() < 2 || self.killed.iter().any(|k| k.0 == char && same_player(&k.1, &key)) {
                    continue;
                }
                self.killed.push((char.to_string(), key.clone(), unix));
                self.fights.retain(|f| !(f.char == char && same_player(&f.key, &key)));
                out.push(Made { char: char.to_string(), hwnd, kind: Kind::Kill, victims: victim.clone(), at: unix });
            }
        }
        // The character's fights that are over: one clip for those ending now.
        let (over, open): (Vec<Fight>, Vec<Fight>) = std::mem::take(&mut self.fights).into_iter().partition(|f| f.char == char && unix - f.last >= FIGHT_GAP);
        self.fights = open;
        if let Some(last) = over.iter().map(|f| f.last).reduce(f64::max) {
            let victims = over.iter().map(|f| f.victim.as_str()).collect::<Vec<_>>().join(", ");
            out.push(Made { char: char.to_string(), hwnd: over[0].hwnd, kind: Kind::Kampf, victims, at: last });
        }
        out
    }
}

/// The recording of a character's War of Emperium: its window, its map and where the piece being
/// recorded started.
struct Piece {
    char: String,
    hwnd: isize,
    map: Option<String>,
    start: f64,
}

/// The pieces a tick asks for: (character, window, map, from, to).
type Cut = (String, isize, Option<String>, f64, f64);

/// One tick of a character: while it stands on a map of the War of Emperium (`siege`) its window is
/// written in pieces of `PIECE_SECS`; leaving the map (or another window for the name) ends the
/// piece being recorded.
fn pieces_tick(open: &mut Vec<Piece>, char: &str, map: Option<&str>, hwnd: isize, unix: f64, siege: bool) -> Vec<Cut> {
    let mut out = Vec::new();
    if let Some(i) = open.iter().position(|p| p.char == char) {
        let p = &open[i];
        if !siege || p.hwnd != hwnd {
            if unix - p.start >= PIECE_MIN {
                out.push((p.char.clone(), p.hwnd, p.map.clone(), p.start, unix));
            }
            open.remove(i);
        }
    }
    if !siege {
        return out;
    }
    match open.iter_mut().find(|p| p.char == char) {
        Some(p) if unix - p.start >= PIECE_SECS => {
            out.push((p.char.clone(), p.hwnd, p.map.clone(), p.start, unix));
            p.start = unix;
            p.map = map.map(String::from);
        }
        Some(_) => {}
        None => open.push(Piece { char: char.to_string(), hwnd, map: map.map(String::from), start: unix }),
    }
    out
}

/// One tick of a character (with the WoE switch on, every tick of every character): on a map of
/// the War of Emperium its window is recorded (`pieces_tick`). The chat lines (`hits`, `slain`)
/// make no clip: in the WoE only the death animation counts.
pub fn woe_lines(char: &str, map: Option<&str>, hwnd: isize, unix: f64, _hits: &[Hit], _slain: &[String]) {
    if !woe_enabled() {
        return;
    }
    static OPEN: Mutex<Vec<Piece>> = Mutex::new(Vec::new());
    let siege = map.is_some_and(crate::mapnames::is_siege);
    let cuts = pieces_tick(&mut OPEN.lock().unwrap_or_else(|e| e.into_inner()), char, map, hwnd, unix, siege);
    for (char, hwnd, map, from, to) in cuts {
        send(Event { kind: Kind::Aufnahme, char, map, unix: from, cause: None, victim: None, hwnd: Some(hwnd), before: 0.0, after: to - from });
    }
}

/// Fights of one character that end within `FIGHT_MERGE` seconds of each other: one clip.
fn merge(mut batch: Vec<Event>) -> Vec<Event> {
    batch.sort_by(|a, b| a.char.cmp(&b.char).then(a.unix.total_cmp(&b.unix)));
    let mut out: Vec<Event> = Vec::new();
    for e in batch {
        if let Some(prev) = out.last_mut().filter(|p| p.kind == Kind::Kampf && e.kind == Kind::Kampf && p.char == e.char && e.unix - p.unix <= FIGHT_MERGE) {
            if let (Some(a), Some(b)) = (&mut prev.victim, &e.victim) {
                *a = format!("{a}, {b}");
            }
            prev.unix = e.unix;
            continue;
        }
        out.push(e);
    }
    out
}

fn run(rx: Receiver<Event>) {
    os::thread_start();
    while let Ok(e) = rx.recv() {
        let mut batch = vec![e];
        if gather(&rx, &mut batch) {
            return;
        }
        for e in merge(batch) {
            record(e);
        }
        set(|s| s.busy = None);
    }
}

/// Waits until the seconds after the newest event of `batch` are recorded, taking the events that
/// come meanwhile along. True when the channel is gone.
fn gather(rx: &Receiver<Event>, batch: &mut Vec<Event>) -> bool {
    loop {
        let newest = batch.iter().map(|e| e.unix + e.after).fold(f64::MIN, f64::max);
        let left = newest + 0.5 - unix_now();
        if left <= 0.0 {
            return false;
        }
        match rx.recv_timeout(Duration::from_secs_f64(left.min(10.0))) {
            Ok(e) => batch.push(e),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return true,
        }
    }
}

fn outcome(folder: &Path, woe: bool, text: String, failed: bool) {
    note(folder, &text);
    set(|s| {
        if woe {
            s.last_woe = Some((text, failed));
        } else {
            s.last = Some((text, failed));
        }
        s.version += 1;
    });
}

/// A file name for a clip: the time of the event and the names, only letters, digits, "-" and
/// "_" ("2026-11-20_14-32-05_Lisel_Hexe").
pub fn clip_stem(died: f64, char: &str) -> String {
    let t = chrono::DateTime::from_timestamp_millis((died * 1000.0) as i64).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d_%H-%M-%S").to_string()).unwrap_or_default();
    let name: String = char.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("{}_{}", t, name.trim_matches('_'))
}

/// One event's clip out of the recording of its window.
fn record(e: Event) {
    let woe = e.kind.woe();
    let folder = match e.kind {
        Kind::Aufnahme => pieces_dir(),
        _ if woe => woe_dir(),
        _ => dir(),
    };
    set(|s| s.busy = Some(trf!("Clip von {} wird geschrieben …", e.char)));
    let _ = std::fs::create_dir_all(&folder);
    let names = match (&e.kind, &e.victim) {
        (Kind::Kill, Some(v)) => format!("{}_Kill_{}", e.char, v),
        (Kind::Beteiligt, Some(v)) => format!("{}_beteiligt_{}", e.char, v),
        (Kind::Kampf, Some(v)) => format!("{}_Kampf_{}", e.char, v),
        (Kind::Aufnahme, _) => format!("{}_WoE", e.char),
        _ => e.char.clone(),
    };
    let mut stem = clip_stem(e.unix, &names);
    let mut n = 2;
    while folder.join(format!("{stem}.json")).exists() {
        stem = format!("{}_{n}", clip_stem(e.unix, &names));
        n += 1;
    }
    let video = format!("{stem}.mp4");
    let (from, to) = (e.unix - e.before, e.unix + e.after);
    let made = match e.hwnd {
        None => Err(os::ClipError::NoPictures(0)),
        Some(hwnd) => os::clip_from(hwnd, from, to, &folder.join(&video)),
    };
    let what = match (&e.kind, &e.victim) {
        (Kind::Kill, Some(v)) => trf!("Kill von {} an {}", e.char, v),
        (Kind::Beteiligt, Some(v)) => trf!("{} beteiligt an {}", e.char, v),
        (Kind::Kampf, Some(v)) => trf!("{} gegen {}", e.char, v),
        (Kind::Aufnahme, _) => trf!("WoE-Aufnahme von {}", e.char),
        _ => e.char.clone(),
    };
    match made {
        Ok(secs) => {
            let clip = Clip { char: e.char.clone(), map: e.map.clone(), died: e.unix, cause: e.cause.clone(), kind: e.kind, victim: e.victim.clone(), video, start: 0.0, secs, file: String::new() };
            if let Ok(text) = serde_json::to_string_pretty(&clip) {
                let _ = std::fs::write(folder.join(format!("{stem}.json")), text);
            }
            prune(&folder, if e.kind == Kind::Aufnahme { KEEP_PIECES } else if woe { KEEP_WOE } else { KEEP });
            outcome(&folder, woe, trf!("Clip gespeichert: {} ({})", what, chrono::Local::now().format("%H:%M")), false);
        }
        Err(os::ClipError::NoPictures(n)) => {
            note(&folder, &format!("{}: {} Bilder vom Fenster", e.char, n));
            outcome(&folder, woe, trf!("Kein Clip ({}): vom Fenster von {} gibt es keine Bilder (war es minimiert, oder lief die Aufnahme gerade erst an?)", what, e.char), true);
        }
        Err(os::ClipError::Write(err)) => {
            let _ = std::fs::remove_file(folder.join(&video));
            outcome(&folder, woe, trf!("Kein Clip ({}): {}", what, err), true);
        }
    }
}

/// The clips of a folder, newest first.
fn clips_in(folder: &Path) -> Vec<Clip> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(folder) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "json") {
            if let Some(mut c) = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<Clip>(&b).ok()) {
                c.file = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                out.push(c);
            }
        }
    }
    out.sort_by(|a, b| b.died.total_cmp(&a.died));
    out
}

/// The death clips, newest first.
pub fn clips() -> Vec<Clip> {
    clips_in(&dir())
}

/// The WoE clips, newest first.
pub fn woe_clips() -> Vec<Clip> {
    let mut all = clips_in(&woe_dir());
    all.extend(clips_in(&pieces_dir()));
    all.sort_by(|a, b| b.died.total_cmp(&a.died));
    all
}

/// Removes a clip: its json and its video (unless another clip plays out of the same video).
pub fn delete(clip: &Clip) {
    let folder = clip.folder();
    remove(&folder, clip, &clips_in(&folder));
    set(|s| s.version += 1);
}

fn remove(folder: &Path, clip: &Clip, all: &[Clip]) {
    let others = all.iter().any(|c| c.file != clip.file && c.video == clip.video);
    if !others {
        let _ = std::fs::remove_file(clip.video_path());
    }
    let _ = std::fs::remove_file(folder.join(&clip.file));
}

/// Keeps the newest `keep` clips of a folder.
fn prune(folder: &Path, keep: usize) {
    let all = clips_in(folder);
    for c in all.iter().skip(keep) {
        remove(folder, c, &all);
    }
}

/// A clip played on the page: its frames, decoded on a thread of their own and cut to the window
/// when asked.
pub struct Player {
    tx: Sender<PlayCmd>,
    shared: std::sync::Arc<Mutex<Shown>>,
}

/// The newest frame and where the player stands.
#[derive(Default)]
struct Shown {
    frame: Option<Frame>,
    seq: u64,
    taken: u64,
    pos: f64,
    playing: bool,
    error: Option<String>,
    /// The video's frame size.
    size: (u32, u32),
}

/// A frame as RGBA, `w` × `h`.
#[derive(Clone)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

enum PlayCmd {
    Play,
    Pause,
    Seek(f64),
    Crop(Option<(u32, u32, u32, u32)>),
}

impl Player {
    /// Plays `clip` from its start; the first frame comes at once, paused.
    pub fn open(clip: &Clip) -> Player {
        let (tx, rx) = mpsc::channel();
        let shared = std::sync::Arc::new(Mutex::new(Shown::default()));
        let (path, start, secs) = (clip.video_path(), clip.start, clip.secs.max(1.0));
        let sh = shared.clone();
        let _ = std::thread::Builder::new().name("todesclip-player".into()).spawn(move || play(&path, start, secs, rx, &sh));
        Player { tx, shared }
    }

    pub fn play(&self) {
        let _ = self.tx.send(PlayCmd::Play);
    }

    pub fn pause(&self) {
        let _ = self.tx.send(PlayCmd::Pause);
    }

    /// To `secs` into the clip.
    pub fn seek(&self, secs: f64) {
        let _ = self.tx.send(PlayCmd::Seek(secs));
    }

    /// Only this part of each frame (in the video's pixels), or all of it.
    pub fn crop(&self, part: Option<(u32, u32, u32, u32)>) {
        let _ = self.tx.send(PlayCmd::Crop(part));
    }

    /// The newest frame when it was not taken yet.
    pub fn take_frame(&self) -> Option<Frame> {
        let mut s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if s.seq == s.taken {
            return None;
        }
        s.taken = s.seq;
        s.frame.clone()
    }

    /// Seconds into the clip, whether it plays, why it cannot play, and the video's frame size.
    pub fn status(&self) -> (f64, bool, Option<String>, (u32, u32)) {
        let s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        (s.pos, s.playing, s.error.clone(), s.size)
    }
}

/// The player's thread: decodes the frames of the clip's seconds and hands each over at its time.
fn play(path: &Path, start: f64, secs: f64, rx: Receiver<PlayCmd>, shared: &Mutex<Shown>) {
    os::thread_start();
    let mut dec = match os::Decoder::open(path) {
        Ok(d) => d,
        Err(e) => {
            shared.lock().unwrap_or_else(|e| e.into_inner()).error = Some(trf!("Der Clip lässt sich nicht abspielen: {}", e));
            return;
        }
    };
    shared.lock().unwrap_or_else(|e| e.into_inner()).size = dec.size();
    let mut crop: Option<(u32, u32, u32, u32)> = None;
    let mut playing = false;
    // Wall clock and clip time of the moment playing (re)started.
    let mut base: Option<(Instant, f64)> = None;
    let mut pending: Option<(f64, Vec<u8>)> = None;
    let mut seek_to = Some(0.0);
    loop {
        // Commands: waiting for one while paused (and nothing to show), then all that are there,
        // so that dragging the time goes straight to where it was let go.
        let mut cmds = Vec::new();
        if !playing && seek_to.is_none() {
            match rx.recv() {
                Ok(c) => cmds.push(c),
                Err(_) => return,
            }
        }
        loop {
            match rx.try_recv() {
                Ok(c) => cmds.push(c),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        for cmd in cmds {
            match cmd {
                PlayCmd::Play => {
                    let pos = shared.lock().unwrap_or_else(|e| e.into_inner()).pos;
                    if pos >= secs - 0.05 {
                        seek_to = Some(0.0);
                    }
                    playing = true;
                    base = None;
                }
                PlayCmd::Pause => {
                    playing = false;
                    base = None;
                }
                PlayCmd::Seek(t) => {
                    seek_to = Some(t.clamp(0.0, secs));
                    base = None;
                }
                PlayCmd::Crop(c) => {
                    crop = c;
                    // Shown again with the new cut.
                    if !playing && seek_to.is_none() {
                        seek_to = Some(shared.lock().unwrap_or_else(|e| e.into_inner()).pos);
                    }
                }
            }
        }
        if let Some(t) = seek_to.take() {
            // To the frame at that time: from the key frame before it, decoding up to it.
            pending = None;
            if let Err(e) = dec.seek(start + t) {
                shared.lock().unwrap_or_else(|e| e.into_inner()).error = Some(e);
                return;
            }
            loop {
                match dec.next() {
                    Ok(Some((pts, px))) if pts + 0.02 < start + t => {
                        let _ = px;
                        continue;
                    }
                    Ok(Some((pts, px))) => {
                        publish(shared, &dec, &px, crop, (pts - start).max(0.0), playing);
                        break;
                    }
                    Ok(None) => break,
                    Err(e) => {
                        shared.lock().unwrap_or_else(|e| e.into_inner()).error = Some(e);
                        return;
                    }
                }
            }
            continue;
        }
        if !playing {
            shared.lock().unwrap_or_else(|e| e.into_inner()).playing = false;
            continue;
        }
        let frame = match pending.take() {
            Some(f) => Some(f),
            None => match dec.next() {
                Ok(f) => f,
                Err(e) => {
                    shared.lock().unwrap_or_else(|e| e.into_inner()).error = Some(e);
                    return;
                }
            },
        };
        let Some((pts, px)) = frame.filter(|(pts, _)| *pts <= start + secs + 0.01) else {
            // The end: stays on the last frame, paused.
            playing = false;
            let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
            s.playing = false;
            s.pos = secs;
            continue;
        };
        let t = (pts - start).max(0.0);
        let (wall, at) = *base.get_or_insert((Instant::now(), t));
        let due = wall + Duration::from_secs_f64((t - at).max(0.0));
        let now = Instant::now();
        if due > now {
            // Waits for its time, but at most 50 ms at once, so a click is answered.
            let wait = (due - now).min(Duration::from_millis(50));
            std::thread::sleep(wait);
            if Instant::now() < due {
                pending = Some((pts, px));
                continue;
            }
        }
        publish(shared, &dec, &px, crop, t, true);
    }
}

/// A decoded frame (BGRA, the decoder's size) to the page, cut to `crop`.
fn publish(shared: &Mutex<Shown>, dec: &os::Decoder, bgra: &[u8], crop: Option<(u32, u32, u32, u32)>, pos: f64, playing: bool) {
    let (w, h) = dec.size();
    let (x0, y0, cw, ch) = crop.filter(|&(x, y, cw, ch)| x + cw <= w && y + ch <= h && cw > 0 && ch > 0).unwrap_or((0, 0, w, h));
    let mut rgba = Vec::with_capacity((cw * ch * 4) as usize);
    for y in y0..y0 + ch {
        let row = &bgra[((y * w + x0) * 4) as usize..((y * w + x0 + cw) * 4) as usize];
        for px in row.chunks_exact(4) {
            rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
    }
    let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
    s.frame = Some(Frame { w: cw, h: ch, rgba });
    s.seq += 1;
    s.pos = pos;
    s.playing = playing;
}

#[cfg(windows)]
mod os {
    pub use crate::win::cliprec::{set_keep, set_running, status};
    pub use crate::win::clipvideo::{thread_start, Decoder};
    use std::path::Path;

    /// Why no clip came.
    pub enum ClipError {
        /// Too few pictures of the window (how many).
        NoPictures(usize),
        Write(String),
    }

    /// The pictures of window `hwnd` from `from` to `to` written as a clip into `dst`; its length.
    pub fn clip_from(hwnd: isize, from: f64, to: f64, dst: &Path) -> Result<f64, ClipError> {
        let shots = crate::win::cliprec::shots(hwnd, from, to);
        if shots.len() < super::MIN_PICTURES {
            return Err(ClipError::NoPictures(shots.len()));
        }
        let stills: Vec<crate::win::clipvideo::Still> = shots.iter().map(|s| crate::win::clipvideo::Still { t: s.t, jpeg: &s.jpeg }).collect();
        crate::win::clipvideo::write_clip(&stills, dst).map_err(ClipError::Write)
    }
}

/// Elsewhere (development builds) there is neither the capture nor the codecs of Windows.
#[cfg(not(windows))]
mod os {
    use std::path::Path;

    pub enum ClipError {
        NoPictures(usize),
        #[allow(dead_code)]
        Write(String),
    }

    pub fn thread_start() {}

    pub fn set_running(_on: bool) {}

    pub fn set_keep(_secs: f64) {}

    pub fn status() -> (usize, usize, Option<String>) {
        (0, 0, None)
    }

    pub fn clip_from(_hwnd: isize, _from: f64, _to: f64, _dst: &Path) -> Result<f64, ClipError> {
        Err(ClipError::NoPictures(0))
    }

    pub struct Decoder;

    impl Decoder {
        pub fn open(_p: &Path) -> Result<Decoder, String> {
            Err("nur unter Windows".into())
        }

        pub fn size(&self) -> (u32, u32) {
            (0, 0)
        }

        pub fn seek(&mut self, _secs: f64) -> Result<(), String> {
            Err("nur unter Windows".into())
        }

        pub fn next(&mut self) -> Result<Option<(f64, Vec<u8>)>, String> {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_names_are_safe_file_names() {
        let stem = clip_stem(1_763_650_325.0, "-Sandra- / Lisel:Hexe!");
        assert!(stem.ends_with("_-Sandra-___Lisel_Hexe"), "{stem}");
        assert!(!stem.contains(['/', ':', '!', ' ']));
    }

    #[test]
    fn a_clip_is_read_back_as_written() {
        let c = Clip { char: "Lisel_Hexe".into(), map: Some("Nordfeld Cave 2F".into()), died: 1_763_650_325.5, cause: Some("HP 0/3121 gelesen".into()), kind: Kind::Kill, victim: Some("Mateo".into()), video: "x.mp4".into(), start: 0.0, secs: 17.0, file: "x.json".into() };
        let back: Clip = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, Clip { file: String::new(), ..c });
        // A clip of 1.3.295 (NVIDIA, with the window's place) and of 1.3.296 (no kind) is a death.
        let old = r#"{"char":"A","map":null,"died":1.0,"cause":null,"video":"a.mp4","start":0.0,"secs":17.0,"place":{"window":{"x":0,"y":0,"w":1,"h":1},"monitor":{"x":0,"y":0,"w":1,"h":1},"primary":true,"visible":1.0}}"#;
        let old: Clip = serde_json::from_str(old).unwrap();
        assert_eq!((old.char.as_str(), old.kind), ("A", Kind::Tod));
    }

    #[test]
    fn the_woe_is_recorded_in_pieces_while_on_a_siege_map() {
        let mut open = Vec::new();
        let m = Some("prtg_cas01");
        // Off the WoE maps nothing.
        assert!(pieces_tick(&mut open, "A", Some("prontera"), 1, 0.0, false).is_empty());
        assert!(open.is_empty());
        // On one: a piece every PIECE_SECS.
        assert!(pieces_tick(&mut open, "A", m, 1, 10.0, true).is_empty());
        assert!(pieces_tick(&mut open, "A", m, 1, 39.0, true).is_empty());
        assert_eq!(pieces_tick(&mut open, "A", m, 1, 40.0, true), vec![("A".to_string(), 1, m.map(String::from), 10.0, 40.0)]);
        // Another character has its own.
        assert!(pieces_tick(&mut open, "B", m, 2, 41.0, true).is_empty());
        // Leaving the map ends the piece being recorded.
        assert_eq!(pieces_tick(&mut open, "A", Some("prontera"), 1, 55.0, false), vec![("A".to_string(), 1, m.map(String::from), 40.0, 55.0)]);
        assert_eq!(open.len(), 1);
        // A new window for the name: the old piece ends, a new one starts.
        assert!(pieces_tick(&mut open, "B", m, 2, 42.0, true).is_empty());
        assert_eq!(pieces_tick(&mut open, "B", m, 3, 60.0, true), vec![("B".to_string(), 2, m.map(String::from), 41.0, 60.0)]);
        // A piece shorter than PIECE_MIN is not written.
        assert!(pieces_tick(&mut open, "B", None, 3, 61.0, false).is_empty());
        assert!(open.is_empty());
    }

    fn dealt(victim: &str) -> Hit {
        Hit { monster: victim.into(), dmg: 1000, taken: false }
    }

    fn no_monster(_: &str) -> bool {
        false
    }

    fn kampf(char: &str, hwnd: isize, victims: &str, at: f64) -> Made {
        Made { char: char.into(), hwnd, kind: Kind::Kampf, victims: victims.into(), at }
    }

    #[test]
    fn a_fight_makes_a_clip_once_its_hits_stop_for_ten_seconds() {
        let mut w = WoeWatch::default();
        // Holycashcow hits Mateo at 100, 101.5, 103 and 112.5 (gaps under 10 s: one fight).
        for t in [100.0, 101.5, 103.0, 112.5] {
            assert!(w.tick("Holycashcow", 2, t, true, &[dealt("Mateo_WoE")], &[], no_monster).is_empty());
        }
        // 9.9 s after the last hit: not over yet; 10 s after it: the clip, anchored at the last hit.
        assert!(w.tick("Holycashcow", 2, 122.4, true, &[], &[], no_monster).is_empty());
        assert_eq!(w.tick("Holycashcow", 2, 122.5, true, &[], &[], no_monster), vec![kampf("Holycashcow", 2, "Mateo_WoE", 112.5)]);
        // Over is over: no second clip for it.
        assert!(w.tick("Holycashcow", 2, 140.0, true, &[], &[], no_monster).is_empty());
    }

    #[test]
    fn each_character_has_its_own_fights_and_players_ending_together_share_a_clip() {
        let mut w = WoeWatch::default();
        w.tick("Holycashcow", 2, 100.0, true, &[dealt("Mateo_WoE"), dealt("Lisel_Hexe")], &[], no_monster);
        w.tick("Fiese_Hexe", 1, 101.0, true, &[dealt("Mateo_WoE")], &[], no_monster);
        // Another character's tick ends nothing of Holycashcow's.
        assert!(w.tick("Fiese_Hexe", 1, 110.5, true, &[], &[], no_monster).is_empty());
        assert_eq!(w.tick("Holycashcow", 2, 110.5, true, &[], &[], no_monster), vec![kampf("Holycashcow", 2, "Mateo_WoE, Lisel_Hexe", 100.0)]);
        assert_eq!(w.tick("Fiese_Hexe", 1, 111.0, true, &[], &[], no_monster), vec![kampf("Fiese_Hexe", 1, "Mateo_WoE", 101.0)]);
    }

    #[test]
    fn monsters_other_maps_and_reading_slips() {
        let mut w = WoeWatch::default();
        // The Emperium and guardians are monsters; outside the War of Emperium nothing counts.
        w.tick("Khabib", 4, 100.0, true, &[dealt("Emperium")], &[], |m| m == "Emperium");
        w.tick("Mafioso", 3, 100.0, false, &[dealt("Mateo_WoE")], &[], no_monster);
        assert!(w.tick("Khabib", 4, 110.0, true, &[], &[], no_monster).is_empty());
        assert!(w.tick("Mafioso", 3, 110.0, true, &[], &[], no_monster).is_empty());
        // Hits taken are no fight of the character's.
        w.tick("Khabib", 4, 120.0, true, &[Hit { monster: "Mateo_WoE".into(), dmg: 9, taken: true }], &[], no_monster);
        assert!(w.tick("Khabib", 4, 130.0, true, &[], &[], no_monster).is_empty());
        // One OCR slip in the name: the same fight.
        w.tick("Mafioso", 3, 200.0, true, &[dealt("Mateo_WoE")], &[], no_monster);
        w.tick("Mafioso", 3, 202.0, true, &[dealt("Mateo_W0E")], &[], no_monster);
        assert!(w.tick("Mafioso", 3, 211.9, true, &[], &[], no_monster).is_empty());
        assert_eq!(w.tick("Mafioso", 3, 212.0, true, &[], &[], no_monster), vec![kampf("Mafioso", 3, "Mateo_WoE", 202.0)]);
    }

    #[test]
    fn the_kill_line_when_it_comes_marks_a_kill_and_ends_the_fight() {
        let mut w = WoeWatch::default();
        w.tick("Holycashcow", 2, 100.0, true, &[dealt("Mateo_WoE")], &[], no_monster);
        let made = w.tick("Holycashcow", 2, 101.0, true, &[], &["Mateo_WoE".into()], no_monster);
        assert_eq!(made, vec![Made { char: "Holycashcow".into(), hwnd: 2, kind: Kind::Kill, victims: "Mateo_WoE".into(), at: 101.0 }]);
        // The same kill read again, and the fight's end: nothing more.
        assert!(w.tick("Holycashcow", 2, 102.0, true, &[], &["Mateo_WoE.".into()], no_monster).is_empty());
        assert!(w.tick("Holycashcow", 2, 115.0, true, &[], &[], no_monster).is_empty());
    }

    #[test]
    fn fights_ending_close_together_in_the_worker_make_one_clip() {
        let e = |char: &str, kind: Kind, victim: &str, unix: f64| Event { kind, char: char.into(), map: None, unix, cause: None, victim: Some(victim.into()), hwnd: Some(1), before: 20.0, after: FIGHT_AFTER };
        let merged = merge(vec![e("A", Kind::Kampf, "X", 100.0), e("B", Kind::Kampf, "Y", 101.0), e("A", Kind::Kampf, "Z", 102.5), e("A", Kind::Kampf, "W", 110.0), e("A", Kind::Kill, "V", 110.5)]);
        let got: Vec<(String, Kind, Option<String>, f64)> = merged.into_iter().map(|e| (e.char, e.kind, e.victim, e.unix)).collect();
        assert_eq!(
            got,
            vec![
                ("A".into(), Kind::Kampf, Some("X, Z".into()), 102.5),
                ("A".into(), Kind::Kampf, Some("W".into()), 110.0),
                ("A".into(), Kind::Kill, Some("V".into()), 110.5),
                ("B".into(), Kind::Kampf, Some("Y".into()), 101.0),
            ]
        );
    }
}
