//! Clips of the game windows, written by themselves when something happens (each kind off until
//! the player turns it on on its page):
//! - Todes-Clips (the skull at the top): when a character dies, the seconds before it.
//! - WoE-Clips (the Emperium at the top): when one of the player's characters knocks a player down
//!   (the game's line "Du hast X kampfunfähig gemacht" / "You have knocked down X"), the seconds
//!   before it, for that character and for each other one of the player's characters that hit the
//!   same player in the `ASSIST_SECS` before ("beteiligt": its battle log showed its damage to
//!   him). A player who falls to someone else is not told by the game, so that gives no clip.
//!
//! How many seconds before the event a clip holds is set on each page (`MIN_SECS` to `MAX_SECS`);
//! `AFTER_SECS` after it come along. The clips go to `todesclips\` and `woeclips\` in the data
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
/// And after it: the event itself is read a moment after it happened.
pub const AFTER_SECS: f64 = 2.0;
/// Seconds before a kill in which a character's hit on the same player counts as taking part.
pub const ASSIST_SECS: f64 = 10.0;
/// Clips kept per page; older ones go when a new one comes (a few MB each).
pub const KEEP: usize = 100;
/// Pictures a clip needs at least (half a second).
#[cfg_attr(not(windows), allow(dead_code))]
const MIN_PICTURES: usize = 5;

static ON: AtomicBool = AtomicBool::new(false);
static WOE_ON: AtomicBool = AtomicBool::new(false);
static DEATH_SECS: AtomicU32 = AtomicU32::new(DEATH_SECS_DEFAULT);
static WOE_SECS: AtomicU32 = AtomicU32::new(WOE_SECS_DEFAULT);

/// The recording runs while either switch is on, keeping what the longest clip needs.
fn update_recording() {
    let keep = DEATH_SECS.load(Ordering::Relaxed).max(WOE_SECS.load(Ordering::Relaxed)) as f64 + AFTER_SECS + 3.0;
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
    /// The character knocked a player down.
    Kill,
    /// The character hit a player another of the player's characters knocked down right after.
    Beteiligt,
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
    /// The player knocked down (WoE clips).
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
        if self.kind.woe() {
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
    /// Seconds before the event the clip holds.
    before: f64,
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
    send(Event { kind: Kind::Tod, char: char.to_string(), map: map.map(String::from), unix, cause: cause.map(String::from), victim: None, hwnd, before });
}

/// The hits on players of the player's characters, for telling who took part in a kill.
#[derive(Default)]
pub struct WoeWatch {
    /// Victim (as `lootmap::key` gives it), the character that hit, its window and when.
    hits: Vec<(String, String, isize, f64)>,
    /// Clips asked for lately: character, victim key, time (a kill shown twice makes one).
    made: Vec<(String, String, f64)>,
}

/// Two reads of a player's name are the same player: the same letters and digits, or one OCR
/// slip apart in a name of more than five.
fn same_player(a: &str, b: &str) -> bool {
    a == b || (a.len().min(b.len()) > 5 && strsim::osa_distance(a, b) <= 1)
}

impl WoeWatch {
    /// One tick of a character (window `hwnd`) at `unix`: its hits (only those it dealt to
    /// players count) and the players it knocked down. Returns the clips to make: character,
    /// window, kind and the victim as read.
    pub fn tick(&mut self, char: &str, hwnd: isize, unix: f64, hits: &[Hit], slain: &[String], is_monster: impl Fn(&str) -> bool) -> Vec<(String, isize, Kind, String)> {
        self.hits.retain(|h| unix - h.3 <= ASSIST_SECS);
        self.made.retain(|m| unix - m.2 <= 30.0);
        for h in hits.iter().filter(|h| !h.taken && !is_monster(&h.monster)) {
            self.hits.push((crate::lootmap::key(&h.monster), char.to_string(), hwnd, unix));
        }
        let mut out = Vec::new();
        for victim in slain {
            let key = crate::lootmap::key(victim);
            if key.len() < 2 {
                continue;
            }
            let mut add = |c: &str, w: isize, kind: Kind, made: &mut Vec<(String, String, f64)>| {
                if made.iter().any(|m| m.0 == c && same_player(&m.1, &key)) {
                    return;
                }
                made.push((c.to_string(), key.clone(), unix));
                out.push((c.to_string(), w, kind, victim.clone()));
            };
            add(char, hwnd, Kind::Kill, &mut self.made);
            let helpers: Vec<(String, isize)> = self.hits.iter().filter(|h| h.1 != char && same_player(&h.0, &key)).map(|h| (h.1.clone(), h.2)).collect();
            for (c, w) in helpers {
                add(&c, w, Kind::Beteiligt, &mut self.made);
            }
        }
        out
    }
}

/// The lines of one tick of a character's chat windows (its hits and the players it knocked
/// down): with the WoE switch on, kills and the characters taking part become clips.
pub fn woe_lines(char: &str, map: Option<&str>, hwnd: isize, unix: f64, hits: &[Hit], slain: &[String]) {
    if !woe_enabled() || (hits.is_empty() && slain.is_empty()) {
        return;
    }
    static WATCH: Mutex<Option<WoeWatch>> = Mutex::new(None);
    let made = {
        let mut w = WATCH.lock().unwrap_or_else(|e| e.into_inner());
        w.get_or_insert_with(WoeWatch::default).tick(char, hwnd, unix, hits, slain, |name| crate::lootmap::monster_names().iter().any(|m| m.eq_ignore_ascii_case(name)))
    };
    let before = WOE_SECS.load(Ordering::Relaxed) as f64;
    for (c, w, kind, victim) in made {
        send(Event { kind, char: c, map: map.map(String::from), unix, cause: None, victim: Some(victim), hwnd: Some(w), before });
    }
}

fn run(rx: Receiver<Event>) {
    os::thread_start();
    while let Ok(e) = rx.recv() {
        let mut batch = vec![e];
        if gather(&rx, &mut batch) {
            return;
        }
        for e in batch {
            record(e);
        }
        set(|s| s.busy = None);
    }
}

/// Waits until the seconds after the newest event of `batch` are recorded, taking the events that
/// come meanwhile along. True when the channel is gone.
fn gather(rx: &Receiver<Event>, batch: &mut Vec<Event>) -> bool {
    loop {
        let newest = batch.iter().map(|e| e.unix).fold(f64::MIN, f64::max);
        let left = newest + AFTER_SECS + 0.5 - unix_now();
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
    let folder = if woe { woe_dir() } else { dir() };
    set(|s| s.busy = Some(trf!("Clip von {} wird geschrieben …", e.char)));
    let _ = std::fs::create_dir_all(&folder);
    let names = match (&e.kind, &e.victim) {
        (Kind::Kill, Some(v)) => format!("{}_Kill_{}", e.char, v),
        (Kind::Beteiligt, Some(v)) => format!("{}_beteiligt_{}", e.char, v),
        _ => e.char.clone(),
    };
    let mut stem = clip_stem(e.unix, &names);
    let mut n = 2;
    while folder.join(format!("{stem}.json")).exists() {
        stem = format!("{}_{n}", clip_stem(e.unix, &names));
        n += 1;
    }
    let video = format!("{stem}.mp4");
    let (from, to) = (e.unix - e.before, e.unix + AFTER_SECS);
    let made = match e.hwnd {
        None => Err(os::ClipError::NoPictures(0)),
        Some(hwnd) => os::clip_from(hwnd, from, to, &folder.join(&video)),
    };
    let what = match (&e.kind, &e.victim) {
        (Kind::Kill, Some(v)) => trf!("Kill von {} an {}", e.char, v),
        (Kind::Beteiligt, Some(v)) => trf!("{} beteiligt an {}", e.char, v),
        _ => e.char.clone(),
    };
    match made {
        Ok(secs) => {
            let clip = Clip { char: e.char.clone(), map: e.map.clone(), died: e.unix, cause: e.cause.clone(), kind: e.kind, victim: e.victim.clone(), video, start: 0.0, secs, file: String::new() };
            if let Ok(text) = serde_json::to_string_pretty(&clip) {
                let _ = std::fs::write(folder.join(format!("{stem}.json")), text);
            }
            prune(&folder);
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
    clips_in(&woe_dir())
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

/// Keeps the newest `KEEP` clips of a folder.
fn prune(folder: &Path) {
    let all = clips_in(folder);
    for c in all.iter().skip(KEEP) {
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

    fn dealt(victim: &str) -> Hit {
        Hit { monster: victim.into(), dmg: 1000, taken: false }
    }

    fn no_monster(_: &str) -> bool {
        false
    }

    #[test]
    fn a_kill_makes_clips_for_the_killer_and_who_hit_the_player_shortly_before() {
        let mut w = WoeWatch::default();
        // Fiese_Hexe hits Mateo at 100, Holycashcow hits him at 104 and knocks him down at 106.
        assert!(w.tick("Fiese_Hexe", 1, 100.0, &[dealt("Mateo_WoE")], &[], no_monster).is_empty());
        assert!(w.tick("Holycashcow", 2, 104.0, &[dealt("Mateo_WoE")], &[], no_monster).is_empty());
        let made = w.tick("Holycashcow", 2, 106.0, &[], &["Mateo_WoE".into()], no_monster);
        assert_eq!(made, vec![("Holycashcow".into(), 2, Kind::Kill, "Mateo_WoE".into()), ("Fiese_Hexe".into(), 1, Kind::Beteiligt, "Mateo_WoE".into())]);
        // The same kill shown again (a second chat window, the next read): no second clip.
        assert!(w.tick("Holycashcow", 2, 107.0, &[], &["Mateo_WoE.".into()], no_monster).is_empty());
    }

    #[test]
    fn hits_long_before_on_other_players_or_on_monsters_take_no_part() {
        let mut w = WoeWatch::default();
        w.tick("Fiese_Hexe", 1, 100.0, &[dealt("Mateo_WoE")], &[], no_monster);
        w.tick("Mafioso", 3, 110.0, &[dealt("Lisel_Hexe")], &[], no_monster);
        w.tick("Khabib", 4, 110.0, &[dealt("Emperium")], &[], |m| m == "Emperium");
        // 11 s after Fiese_Hexe's hit: too long ago; Mafioso hit someone else.
        let made = w.tick("Holycashcow", 2, 111.0, &[], &["Mateo_WoE".into()], no_monster);
        assert_eq!(made, vec![("Holycashcow".into(), 2, Kind::Kill, "Mateo_WoE".into())]);
        // An OCR slip in the name still counts as the same player.
        let mut w = WoeWatch::default();
        w.tick("Fiese_Hexe", 1, 100.0, &[dealt("Mateo_W0E")], &[], no_monster);
        let made = w.tick("Holycashcow", 2, 102.0, &[], &["Mateo_WoE".into()], no_monster);
        assert_eq!(made.len(), 2, "{made:?}");
    }
}
