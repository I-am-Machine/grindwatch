//! Todes-Clips (the page with the skull at the top; off until the player turns it on there):
//! when a character dies, NVIDIA Instant Replay saves what it holds, and the tracker cuts the
//! last `BEFORE_SECS` seconds before the death (and `AFTER_SECS` after it) out of that replay as
//! a clip of its own in `todesclips\` in the data folder. The page lists the clips and plays them.
//! Nothing of it is sent anywhere.
//!
//! The replay is asked for through the NVIDIA App's own interface on this PC (its MCP server on
//! 127.0.0.1, named in `%LOCALAPPDATA%\NVIDIA Corporation\NVIDIA App\McpServer\server.json`; the
//! tool `nvapp_overlay_capture` with `save_instant_replay`): no key is pressed, the game gets
//! nothing. NVIDIA writes the whole replay (5 minutes unless set otherwise) into its video folder;
//! the cut goes through the transcoder of Windows (H.264, 30 frames a second), and the whole replay
//! is deleted afterwards (each one is hundreds of megabytes), unless the cut failed: then the clip
//! plays the right seconds out of the whole replay.
//!
//! What NVIDIA records: with its "Desktop-Erfassung" on, the screen (a clip shows the character
//! where its window was on the screen; the page cuts it to that window); without, one Ragnarok
//! window of its own choice (on 20.11.2026 a 1920 × 1440 client among seven, the NVIDIA App named
//! the game "Ragnarok Xian Jing Chuan Shuo"), often not the one of the character that died. The
//! page says which from the state the NVIDIA App gives.

use crate::{tr, trf};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Seconds before the death a clip holds.
pub const BEFORE_SECS: f64 = 15.0;
/// And after it: the death itself is read a moment after it happened.
pub const AFTER_SECS: f64 = 2.0;
/// Clips kept; older ones go when a new one comes (about 15 MB each).
pub const KEEP: usize = 100;
/// How long NVIDIA may take to write its replay.
const SAVE_WAIT: Duration = Duration::from_secs(120);

static ON: AtomicBool = AtomicBool::new(false);

/// The switch on the page (`AppConfig::death_clips`), set at the start and when it is clicked.
pub fn set_enabled(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// A rectangle on the screen, in physical pixels.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Where the dying character's game window lay: its client area, the monitor it was on, whether
/// that is the main monitor, and how much of the window no other window covered (0..1).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Place {
    pub window: Area,
    pub monitor: Area,
    pub primary: bool,
    pub visible: f32,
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
    /// The video: a file name in `dir()`, or the whole path of NVIDIA's replay when the cut failed.
    pub video: String,
    /// Where the clip's seconds start in the video (0 for a cut clip), and how long they are.
    pub start: f64,
    pub secs: f64,
    pub place: Option<Place>,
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

    /// The part of a `fw` × `fh` frame that showed the character's window, when the video is of
    /// the main monitor the window lay on (NVIDIA's desktop capture, scaled): x, y, w, h in the
    /// frame. None when the video is of something else (the window itself, another monitor) or
    /// the window was not on the screen.
    pub fn window_in(&self, fw: u32, fh: u32) -> Option<(u32, u32, u32, u32)> {
        let p = self.place?;
        let (m, w) = (p.monitor, p.window);
        if !p.primary || m.w == 0 || m.h == 0 || fw == 0 || fh == 0 || w.w == 0 || w.h == 0 {
            return None;
        }
        // The frame must have the monitor's shape (within 2 %).
        let (fa, ma) = (fw as f64 / fh as f64, m.w as f64 / m.h as f64);
        if (fa / ma - 1.0).abs() > 0.02 {
            return None;
        }
        let s = fw as f64 / m.w as f64;
        let x0 = ((w.x - m.x) as f64 * s).max(0.0);
        let y0 = ((w.y - m.y) as f64 * s).max(0.0);
        let x1 = (((w.x - m.x) as f64 + w.w as f64) * s).min(fw as f64);
        let y1 = (((w.y - m.y) as f64 + w.h as f64) * s).min(fh as f64);
        // Mostly off the monitor, or the whole of it: nothing to cut.
        if x1 - x0 < 64.0 || y1 - y0 < 48.0 || ((x1 - x0) >= fw as f64 - 1.0 && (y1 - y0) >= fh as f64 - 1.0) {
            return None;
        }
        Some((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
    }
}

/// What the NVIDIA App says about its capture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Nvidia {
    /// Instant Replay is on: there is something to save.
    pub replay: bool,
    /// Desktop capture is on: the screen is recorded, not only games the NVIDIA App knows.
    pub desktop: bool,
}

/// For the page.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// The last answer of the NVIDIA App about its capture (or why there was none), and when.
    pub nvidia: Option<Result<Nvidia, String>>,
    pub checked: Option<Instant>,
    /// What is being done right now.
    pub busy: Option<String>,
    /// How the last death went: the text and whether it failed.
    pub last: Option<(String, bool)>,
    /// Goes up whenever clips came or went.
    pub version: u64,
}

static STATE: Mutex<State> = Mutex::new(State { nvidia: None, checked: None, busy: None, last: None, version: 0 });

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
    place: Option<Place>,
}

enum Job {
    Died(Death),
    Check,
}

fn send(job: Job) {
    static TX: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("todesclips".into()).spawn(move || run(rx));
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(job);
}

/// A character died at `unix` (its window `hwnd`): with the switch on, its clip is made in the
/// background. Called by the engine when the death goes out as a message.
pub fn died(char: &str, map: Option<&str>, unix: f64, cause: Option<&str>, hwnd: Option<isize>) {
    if !enabled() {
        return;
    }
    let place = hwnd.and_then(os::place);
    send(Job::Died(Death { char: char.to_string(), map: map.map(String::from), unix, cause: cause.map(String::from), place }));
}

/// Asks the NVIDIA App for the state of its capture, in the background (the page, while open,
/// every few seconds); the answer goes into `state().nvidia`.
pub fn check_nvidia() {
    send(Job::Check);
}

fn run(rx: Receiver<Job>) {
    os::thread_start();
    while let Ok(job) = rx.recv() {
        match job {
            Job::Check => {
                let r = nvidia_status();
                set(|s| {
                    s.nvidia = Some(r);
                    s.checked = Some(Instant::now());
                });
            }
            Job::Died(d) => {
                let mut batch = vec![d];
                loop {
                    let gone = gather(&rx, &mut batch);
                    record(std::mem::take(&mut batch));
                    set(|s| s.busy = None);
                    if gone {
                        return;
                    }
                    // Deaths while this replay was made go into the next one.
                    match rx.try_recv() {
                        Ok(Job::Died(d)) => batch.push(d),
                        _ => break,
                    }
                }
            }
        }
    }
}

/// Waits until the seconds after the newest death of `batch` are in the replay, taking the deaths
/// that come meanwhile (a party at once) into it. True when the channel is gone.
fn gather(rx: &Receiver<Job>, batch: &mut Vec<Death>) -> bool {
    loop {
        let newest = batch.iter().map(|d| d.unix).fold(f64::MIN, f64::max);
        let left = newest + AFTER_SECS + 0.5 - unix_now();
        if left <= 0.0 {
            match rx.try_recv() {
                Ok(Job::Died(d)) => batch.push(d),
                Ok(Job::Check) => {}
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => return true,
            }
            continue;
        }
        match rx.recv_timeout(Duration::from_secs_f64(left.min(10.0))) {
            Ok(Job::Died(d)) => batch.push(d),
            Ok(Job::Check) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return true,
        }
    }
}

fn busy(text: String) {
    set(|s| s.busy = Some(text));
}

fn outcome(text: String, failed: bool) {
    note(&text);
    set(|s| {
        s.last = Some((text, failed));
        s.version += 1;
    });
}

/// Where the seconds of a death lie in a replay of `dur` seconds that ended when it was asked for
/// at `asked` (unix seconds, like `died`): from and to, in seconds of the replay. None when the
/// replay holds less than a second of them.
pub fn cut_range(dur: f64, asked: f64, died: f64) -> Option<(f64, f64)> {
    let at = |t: f64| dur - (asked - t);
    let from = at(died - BEFORE_SECS).max(0.0);
    let to = at(died + AFTER_SECS).min(dur);
    (to - from >= 1.0).then_some((from, to))
}

/// A file name for a clip: the time of the death and the character, only letters, digits, "-"
/// and "_" ("2026-11-20_14-32-05_Lisel_Hexe").
pub fn clip_stem(died: f64, char: &str) -> String {
    let t = chrono::DateTime::from_timestamp_millis((died * 1000.0) as i64).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d_%H-%M-%S").to_string()).unwrap_or_default();
    let name: String = char.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("{}_{}", t, name.trim_matches('_'))
}

fn record(batch: Vec<Death>) {
    let names = batch.iter().map(|d| d.char.as_str()).collect::<Vec<_>>().join(", ");
    busy(trf!("Clip von {}: NVIDIA speichert den Replay …", names));
    let since = SystemTime::now() - Duration::from_secs(3);
    let asked = unix_now();
    if let Err(e) = nvidia_call("nvapp_overlay_capture", json!({ "action": "save_instant_replay" })) {
        return outcome(trf!("Kein Clip von {}: {}", names, e), true);
    }
    note(&format!("Replay angefordert für {names}"));
    let Some(src) = os::wait_replay(since, SAVE_WAIT, &dir()) else {
        return outcome(trf!("Kein Clip von {}: NVIDIA hat keinen Replay gespeichert. Ist Instant Replay an?", names), true);
    };
    note(&format!("Replay von NVIDIA: {}", src.display()));
    let dur = match os::duration(&src) {
        Ok(d) => d,
        Err(e) => return outcome(trf!("Kein Clip von {}: der Replay von NVIDIA lässt sich nicht lesen ({})", names, e), true),
    };
    busy(trf!("Clip von {}: die {} Sekunden vor dem Tod werden herausgeschnitten …", names, BEFORE_SECS as u32));
    let dir = dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut cut_all = true;
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for d in &batch {
        let Some((from, to)) = cut_range(dur, asked, d.unix) else {
            failed.push(trf!("{}: der Replay reicht nicht so weit zurück", d.char));
            continue;
        };
        let mut stem = clip_stem(d.unix, &d.char);
        if dir.join(format!("{stem}.json")).exists() {
            stem = format!("{stem}_{}", done.len() + failed.len() + 2);
        }
        let video = format!("{stem}.mp4");
        let mut clip = Clip { char: d.char.clone(), map: d.map.clone(), died: d.unix, cause: d.cause.clone(), video: video.clone(), start: 0.0, secs: to - from, place: d.place, file: String::new() };
        match os::cut(&src, &dir.join(&video), from, to) {
            Ok(()) => {
                clip.secs = os::duration(&dir.join(&video)).unwrap_or(to - from);
                done.push(d.char.clone());
            }
            Err(e) => {
                // The seconds out of the whole replay, which then stays.
                let _ = std::fs::remove_file(dir.join(&video));
                note(&format!("Schneiden fehlgeschlagen für {}: {}", d.char, e));
                cut_all = false;
                clip.video = src.to_string_lossy().into_owned();
                clip.start = from;
                done.push(d.char.clone());
            }
        }
        if let Ok(text) = serde_json::to_string_pretty(&clip) {
            let _ = std::fs::write(dir.join(format!("{stem}.json")), text);
        }
    }
    if cut_all && failed.is_empty() {
        if let Err(e) = std::fs::remove_file(&src) {
            note(&format!("Replay von NVIDIA nicht gelöscht ({e}): {}", src.display()));
        }
    }
    prune(&dir);
    if failed.is_empty() {
        outcome(trf!("Clip von {} gespeichert ({})", done.join(", "), chrono::Local::now().format("%H:%M")), false);
    } else {
        let mut text = failed.join("; ");
        if !done.is_empty() {
            text = format!("{}; {}", trf!("Clip von {} gespeichert ({})", done.join(", "), chrono::Local::now().format("%H:%M")), text);
        }
        outcome(text, true);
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

/// Removes a clip: its json and its video (NVIDIA's whole replay only when no other clip plays
/// out of it).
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

/// The NVIDIA App's interface on this PC, from the file it writes when it starts; only an address
/// on this PC is taken.
fn nvidia_url() -> Result<String, String> {
    let missing = || tr!("NVIDIA App nicht gefunden (sie wird ab Version 11 gebraucht, mit eingeschaltetem Overlay)").to_string();
    let base = std::env::var_os("LOCALAPPDATA").ok_or_else(missing)?;
    let file = Path::new(&base).join("NVIDIA Corporation").join("NVIDIA App").join("McpServer").join("server.json");
    let text = std::fs::read_to_string(file).map_err(|_| missing())?;
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| missing())?;
    let url = v.get("http").and_then(|u| u.as_str()).ok_or_else(missing)?;
    if !(url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")) {
        return Err(missing());
    }
    Ok(url.to_string())
}

/// One tool of the NVIDIA App's interface; its result.
fn nvidia_call(tool: &str, args: Value) -> Result<Value, String> {
    let url = nvidia_url()?;
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } });
    let reply = crate::market_net::post_json(&url, &[("Accept", "application/json, text/event-stream")], body.to_string().as_bytes(), Duration::from_secs(15))
        .map_err(|_| tr!("NVIDIA App antwortet nicht (läuft sie, ist ihr Overlay an?)").to_string())?;
    if reply.status != 200 {
        return Err(trf!("NVIDIA App antwortet mit Fehler {}", reply.status));
    }
    parse_result(&reply.body)
}

fn nvidia_status() -> Result<Nvidia, String> {
    nvidia_call("nvapp_overlay_get_status", json!({})).map(|r| parse_status(&r))
}

/// The result of an answer of the NVIDIA App (JSON-RPC, also as server-sent events), or its error.
pub fn parse_result(body: &str) -> Result<Value, String> {
    let text = if body.trim_start().starts_with('{') {
        body.to_string()
    } else {
        body.lines().filter_map(|l| l.strip_prefix("data:")).map(str::trim).collect::<Vec<_>>().join("")
    };
    let bad = || tr!("unverständliche Antwort der NVIDIA App").to_string();
    let v: Value = serde_json::from_str(&text).map_err(|_| bad())?;
    if let Some(e) = v.get("error") {
        return Err(e.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(bad));
    }
    let r = v.get("result").cloned().ok_or_else(bad)?;
    if r.get("isError").and_then(|b| b.as_bool()) == Some(true) {
        let said = r.get("content").and_then(|c| c.as_array()).and_then(|a| a.iter().find_map(|c| c.get("text")?.as_str())).unwrap_or("").trim().to_string();
        return Err(if said.is_empty() { bad() } else { trf!("NVIDIA App: {}", said) });
    }
    Ok(r)
}

/// Instant Replay and desktop capture from the result of `nvapp_overlay_get_status`.
pub fn parse_status(result: &Value) -> Nvidia {
    let s = result.get("structuredContent");
    let on = |k: &str| s.and_then(|s| s.get(k)).and_then(|v| v.as_bool()).unwrap_or(false);
    Nvidia { replay: on("instantReplayEnabled"), desktop: on("desktopCapture") }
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
use crate::win::clipvideo as os;

/// Elsewhere (development builds) there is neither NVIDIA nor the transcoder of Windows.
#[cfg(not(windows))]
mod os {
    use super::Place;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    pub fn thread_start() {}

    pub fn place(_hwnd: isize) -> Option<Place> {
        None
    }

    pub fn wait_replay(_since: SystemTime, _wait: Duration, _skip: &Path) -> Option<PathBuf> {
        None
    }

    pub fn duration(_p: &Path) -> Result<f64, String> {
        Err("nur unter Windows".into())
    }

    pub fn cut(_src: &Path, _dst: &Path, _from: f64, _to: f64) -> Result<(), String> {
        Err("nur unter Windows".into())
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
    fn the_seconds_before_the_death_in_the_replay() {
        // A replay of 300 s asked for 2.5 s after the death: it ends there.
        let (from, to) = cut_range(300.0, 1000.0, 997.5).unwrap();
        assert!((from - 282.5).abs() < 1e-9, "{from}");
        assert!((to - 299.5).abs() < 1e-9, "{to}");
        // A replay of only 10 s holds the last 10 of them.
        let (from, to) = cut_range(10.0, 1000.0, 997.5).unwrap();
        assert_eq!(from, 0.0);
        assert!((to - 9.5).abs() < 1e-9);
        // A death long before the replay's start: nothing of it.
        assert_eq!(cut_range(300.0, 1000.0, 600.0), None);
    }

    #[test]
    fn clip_names_are_safe_file_names() {
        let stem = clip_stem(1_763_650_325.0, "-Sandra- / Lisel:Hexe!");
        assert!(stem.ends_with("_-Sandra-___Lisel_Hexe"), "{stem}");
        assert!(!stem.contains(['/', ':', '!', ' ']));
    }

    #[test]
    fn the_nvidia_apps_answers() {
        let status = r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"Here's the NVIDIA Overlay status"}],"structuredContent":{"desktopCapture":false,"instantReplayEnabled":true,"micMode":"on"}}}"#;
        let r = parse_result(status).unwrap();
        assert_eq!(parse_status(&r), Nvidia { replay: true, desktop: false });
        // As server-sent events.
        let sse = format!("event: message\ndata: {}\n\n", status);
        assert_eq!(parse_status(&parse_result(&sse).unwrap()), Nvidia { replay: true, desktop: false });
        // A tool that failed, and an error of the protocol.
        let failed = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"Instant Replay is not enabled"}],"isError":true}}"#;
        assert!(parse_result(failed).unwrap_err().contains("Instant Replay is not enabled"));
        let error = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"Method not found"}}"#;
        assert_eq!(parse_result(error).unwrap_err(), "Method not found");
        assert!(parse_result("<html>").is_err());
    }

    #[test]
    fn the_window_in_a_frame_of_the_screen() {
        // A 4K monitor recorded at 1920 × 1080; the window 1920 × 1440 at (100, 200).
        let clip = Clip {
            place: Some(Place { window: Area { x: 100, y: 200, w: 1920, h: 1440 }, monitor: Area { x: 0, y: 0, w: 3840, h: 2160 }, primary: true, visible: 1.0 }),
            ..Default::default()
        };
        assert_eq!(clip.window_in(1920, 1080), Some((50, 100, 960, 720)));
        // A frame of the window itself (4:3), or of another monitor: no cut.
        assert_eq!(clip.window_in(1440, 1080), None);
        let other = Clip { place: Some(Place { primary: false, ..clip.place.unwrap() }), ..Default::default() };
        assert_eq!(other.window_in(1920, 1080), None);
        // A window over the whole monitor: nothing to cut either.
        let full = Clip { place: Some(Place { window: Area { x: 0, y: 0, w: 3840, h: 2160 }, ..clip.place.unwrap() }), ..Default::default() };
        assert_eq!(full.window_in(1920, 1080), None);
    }
}
