//! Todes-Clips (the page with the skull at the top; off until the player turns it on there):
//! when a character dies, the tracker writes the last `BEFORE_SECS` seconds before the death (and
//! `AFTER_SECS` after it) of exactly that character's game window as a clip of its own in
//! `todesclips\` in the data folder. The page lists the clips and plays them. Nothing of it is sent
//! anywhere.
//!
//! The pictures come from the tracker's own recording of every game window while the switch is on
//! (`win::cliprec`: Windows Graphics Capture takes each window's own picture, also when other
//! windows lie over it, 10 a second, halved, kept as JPEG for the last 20 seconds). Up to 1.3.295
//! NVIDIA Instant Replay recorded instead: it saw only the screen or one Ragnarok window of its
//! own choice, with several clients mostly not the one of the character that died (20.11.2026).
//! The clip is written as MP4 (H.264) through Media Foundation; minimized windows give no
//! pictures.

use crate::trf;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Seconds before the death a clip holds.
pub const BEFORE_SECS: f64 = 15.0;
/// And after it: the death itself is read a moment after it happened.
pub const AFTER_SECS: f64 = 2.0;
/// Clips kept; older ones go when a new one comes (a few MB each).
pub const KEEP: usize = 100;
/// Pictures a clip needs at least (half a second).
#[cfg_attr(not(windows), allow(dead_code))]
const MIN_PICTURES: usize = 5;

static ON: AtomicBool = AtomicBool::new(false);

/// The switch on the page (`AppConfig::death_clips`), set at the start and when it is clicked: it
/// starts and stops the recording of the game windows.
pub fn set_enabled(on: bool) {
    ON.store(on, Ordering::Relaxed);
    os::set_running(on);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// How many game windows are being recorded right now, and what last went wrong with it.
pub fn recording() -> (usize, Option<String>) {
    os::status()
}

/// One clip: its video next to it as `<name>.json` in `dir()`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Clip {
    pub char: String,
    pub map: Option<String>,
    /// The death, unix seconds.
    pub died: f64,
    /// What the tracker saw right before it ("HP 0/2781 gelesen, …").
    pub cause: Option<String>,
    /// The video: a file name in `dir()` (or a whole path).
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
    /// The video's path.
    pub fn video_path(&self) -> PathBuf {
        let p = PathBuf::from(&self.video);
        if p.is_absolute() {
            p
        } else {
            dir().join(p)
        }
    }

    /// The death in local time, "20.11. 14:32:05".
    pub fn when(&self) -> String {
        let t = chrono::DateTime::from_timestamp_millis((self.died * 1000.0) as i64).map(|t| t.with_timezone(&chrono::Local));
        t.map_or_else(String::new, |t| t.format("%d.%m. %H:%M:%S").to_string())
    }
}

/// For the page.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// What is being done right now.
    pub busy: Option<String>,
    /// How the last death went: the text and whether it failed.
    pub last: Option<(String, bool)>,
    /// Goes up whenever clips came or went.
    pub version: u64,
}

static STATE: Mutex<State> = Mutex::new(State { busy: None, last: None, version: 0 });

pub fn state() -> State {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set(f: impl FnOnce(&mut State)) {
    f(&mut STATE.lock().unwrap_or_else(|e| e.into_inner()));
}

/// The folder of the clips, in the data folder.
pub fn dir() -> PathBuf {
    crate::config::config_path().parent().map(|p| p.join("todesclips")).unwrap_or_else(|| PathBuf::from("todesclips"))
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A line in `todesclips\verlauf.txt`: what was done for each death, for when a clip is missing.
fn note(text: &str) {
    use std::io::Write;
    let d = dir();
    let _ = std::fs::create_dir_all(&d);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join("verlauf.txt")) {
        let _ = write!(f, "{}  {}\r\n", chrono::Local::now().format("%d.%m.%Y %H:%M:%S"), text);
    }
}

struct Death {
    char: String,
    map: Option<String>,
    unix: f64,
    cause: Option<String>,
    hwnd: Option<isize>,
}

fn send(d: Death) {
    static TX: OnceLock<Mutex<Sender<Death>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("todesclips".into()).spawn(move || run(rx));
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(d);
}

/// A character died at `unix` in its window `hwnd`: with the switch on, its clip is made in the
/// background. Called by the engine when the death goes out as a message.
pub fn died(char: &str, map: Option<&str>, unix: f64, cause: Option<&str>, hwnd: Option<isize>) {
    if !enabled() {
        return;
    }
    send(Death { char: char.to_string(), map: map.map(String::from), unix, cause: cause.map(String::from), hwnd });
}

fn run(rx: Receiver<Death>) {
    os::thread_start();
    while let Ok(d) = rx.recv() {
        let mut batch = vec![d];
        if gather(&rx, &mut batch) {
            return;
        }
        for d in batch {
            record(d);
        }
        set(|s| s.busy = None);
    }
}

/// Waits until the seconds after the newest death of `batch` are recorded, taking the deaths that
/// come meanwhile along. True when the channel is gone.
fn gather(rx: &Receiver<Death>, batch: &mut Vec<Death>) -> bool {
    loop {
        let newest = batch.iter().map(|d| d.unix).fold(f64::MIN, f64::max);
        let left = newest + AFTER_SECS + 0.5 - unix_now();
        if left <= 0.0 {
            return false;
        }
        match rx.recv_timeout(Duration::from_secs_f64(left.min(10.0))) {
            Ok(d) => batch.push(d),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return true,
        }
    }
}

fn outcome(text: String, failed: bool) {
    note(&text);
    set(|s| {
        s.last = Some((text, failed));
        s.version += 1;
    });
}

/// A file name for a clip: the time of the death and the character, only letters, digits, "-"
/// and "_" ("2026-11-20_14-32-05_Lisel_Hexe").
pub fn clip_stem(died: f64, char: &str) -> String {
    let t = chrono::DateTime::from_timestamp_millis((died * 1000.0) as i64).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d_%H-%M-%S").to_string()).unwrap_or_default();
    let name: String = char.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("{}_{}", t, name.trim_matches('_'))
}

/// One death's clip out of the recording of its window.
fn record(d: Death) {
    set(|s| s.busy = Some(trf!("Clip von {} wird geschrieben …", d.char)));
    let dir = dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut stem = clip_stem(d.unix, &d.char);
    let mut n = 2;
    while dir.join(format!("{stem}.json")).exists() {
        stem = format!("{}_{n}", clip_stem(d.unix, &d.char));
        n += 1;
    }
    let video = format!("{stem}.mp4");
    let (from, to) = (d.unix - BEFORE_SECS, d.unix + AFTER_SECS);
    let made = match d.hwnd {
        None => Err(os::ClipError::NoPictures(0)),
        Some(hwnd) => os::clip_from(hwnd, from, to, &dir.join(&video)),
    };
    match made {
        Ok(secs) => {
            let clip = Clip { char: d.char.clone(), map: d.map.clone(), died: d.unix, cause: d.cause.clone(), video, start: 0.0, secs, file: String::new() };
            if let Ok(text) = serde_json::to_string_pretty(&clip) {
                let _ = std::fs::write(dir.join(format!("{stem}.json")), text);
            }
            prune(&dir);
            outcome(trf!("Clip von {} gespeichert ({})", d.char, chrono::Local::now().format("%H:%M")), false);
        }
        Err(os::ClipError::NoPictures(n)) => {
            note(&format!("{}: {} Bilder vom Fenster", d.char, n));
            outcome(trf!("Kein Clip von {}: von seinem Fenster gibt es keine Bilder (war es minimiert, oder lief die Aufnahme gerade erst an?)", d.char), true);
        }
        Err(os::ClipError::Write(e)) => {
            let _ = std::fs::remove_file(dir.join(&video));
            outcome(trf!("Kein Clip von {}: {}", d.char, e), true);
        }
    }
}

/// All clips, newest first.
pub fn clips() -> Vec<Clip> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir()) else { return out };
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

/// Removes a clip: its json and its video (unless another clip plays out of the same video).
pub fn delete(clip: &Clip) {
    remove(&dir(), clip, &clips());
    set(|s| s.version += 1);
}

fn remove(dir: &Path, clip: &Clip, all: &[Clip]) {
    let others = all.iter().any(|c| c.file != clip.file && c.video == clip.video);
    if !others {
        let _ = std::fs::remove_file(clip.video_path());
    }
    let _ = std::fs::remove_file(dir.join(&clip.file));
}

/// Keeps the newest `KEEP` clips.
fn prune(dir: &Path) {
    let all = clips();
    for c in all.iter().skip(KEEP) {
        remove(dir, c, &all);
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
    pub use crate::win::cliprec::{set_running, status};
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

    pub fn status() -> (usize, Option<String>) {
        (0, None)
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
        let c = Clip { char: "Lisel_Hexe".into(), map: Some("Nordfeld Cave 2F".into()), died: 1_763_650_325.5, cause: Some("HP 0/3121 gelesen".into()), video: "x.mp4".into(), start: 0.0, secs: 17.0, file: "x.json".into() };
        let back: Clip = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, Clip { file: String::new(), ..c });
        // A clip of 1.3.295 (NVIDIA, with the window's place) is read all the same.
        let old = r#"{"char":"A","map":null,"died":1.0,"cause":null,"video":"a.mp4","start":0.0,"secs":17.0,"place":{"window":{"x":0,"y":0,"w":1,"h":1},"monitor":{"x":0,"y":0,"w":1,"h":1},"primary":true,"visible":1.0}}"#;
        assert_eq!(serde_json::from_str::<Clip>(old).unwrap().char, "A");
    }
}
