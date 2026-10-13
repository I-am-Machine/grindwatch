//! Kill counter: a thread of its own samples every client a few times per second for monster HP
//! bars (see `grindwatch::mobbars`) and counts each bar once. Only pixels are read, like everywhere
//! else in the tracker.

use crate::grabber::Grabber;
use grindwatch::config::data_dir;
use grindwatch::imageops::{save_png_rgba, Rgba};
use grindwatch::mobbars::{find_bars, ui_cover, KillTracker};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Time between two looks at a client: fast while monster bars are around (a monster's filled
/// bar shows for 0.3 s at least), slower when nothing is being fought.
const FAST: Duration = Duration::from_millis(120);
const SLOW: Duration = Duration::from_millis(300);
/// Seconds after the last bar during which a client is looked at fast.
const BUSY_SECS: f64 = 3.0;
/// Part of the window that is scanned, centred on the character: the monsters it fights are
/// close to it, and the HUD at the edges is never searched. Measured on 10 clients over 3
/// minutes: no filled bar came closer than 40 px to its edge (only dying monsters drift out).
const SCAN: (u32, u32) = (1280, 960);
/// Looks over which the share of the fight zone under game windows is taken (the median: a
/// window stays, a damage number passes).
const COVER_LOOKS: usize = 9;

/// What the kill thread sees on one client window.
#[derive(Clone, Debug)]
pub struct WinKills {
    /// Monsters hit so far (each counted once).
    pub total: u64,
    pub visible: usize,
    /// Share of the fight zone around the character that game windows cover (median of the last
    /// looks): bars there cannot be seen.
    pub cover: f32,
    /// Since when the picture has not changed at all: a live client always animates something,
    /// a frozen one hangs or shows "connection lost".
    pub still_since: Option<Instant>,
}

/// Debug recording, started with `debug/killprobe.flag`.
#[derive(Clone, Debug)]
pub struct Probe {
    pub start: Instant,
    pub until: Instant,
    /// Client whose frames are saved, and until when.
    pub frames: Option<(isize, Instant)>,
    /// Scan the whole window instead of its centre.
    pub full: bool,
    /// Sample only the client of `frames`, as fast as possible (to measure how long bars show).
    pub fast: Option<isize>,
}

impl Probe {
    pub fn active(&self, now: Instant) -> bool {
        now < self.until
    }

    pub fn ms(&self, at: Instant) -> u128 {
        at.saturating_duration_since(self.start).as_millis()
    }
}

#[derive(Default)]
pub struct KillShared {
    pub wins: HashMap<isize, WinKills>,
    pub probe: Option<Probe>,
}

pub fn append(file: &str, line: &str) {
    let dir = data_dir().join("debug");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(file)) {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn spawn(shared: Arc<Mutex<KillShared>>, grabber: Grabber, stop: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("grindwatch-kills".into())
        .spawn(move || {
            crate::platform::ocr_thread_init();
            crate::platform::lower_thread_priority();
            run(shared, grabber, stop)
        })
        .expect("Kill-Thread");
}

fn frame_writer() -> SyncSender<(std::path::PathBuf, Rgba)> {
    let (tx, rx) = sync_channel::<(std::path::PathBuf, Rgba)>(12);
    std::thread::spawn(move || {
        for (p, img) in rx {
            let _ = save_png_rgba(&p, &img);
        }
    });
    tx
}

fn run(shared: Arc<Mutex<KillShared>>, mut grabber: Grabber, stop: Arc<AtomicBool>) {
    let t0 = Instant::now();
    let mut trackers: HashMap<isize, KillTracker> = HashMap::new();
    let mut wins = Vec::new();
    let mut next_enum = Instant::now();
    let mut writer: Option<SyncSender<(std::path::PathBuf, Rgba)>> = None;
    let mut frame_no = 0u32;
    let mut looks: HashMap<isize, u64> = HashMap::new();
    let mut covers: HashMap<isize, VecDeque<f32>> = HashMap::new();
    let mut due: HashMap<isize, Instant> = HashMap::new();
    while !stop.load(Ordering::Relaxed) {
        let round = Instant::now();
        if round >= next_enum {
            wins = grabber.windows();
            trackers.retain(|id, _| wins.iter().any(|w| w.id == *id));
            due.retain(|id, _| wins.iter().any(|w| w.id == *id));
            covers.retain(|id, _| wins.iter().any(|w| w.id == *id));
            shared.lock().unwrap().wins.retain(|id, _| wins.iter().any(|w| w.id == *id));
            next_enum = round + Duration::from_secs(2);
        }
        let probe = shared.lock().unwrap().probe.clone().filter(|p| p.active(round));
        let only = probe.as_ref().and_then(|p| p.fast);
        for w in wins.iter().filter(|w| !w.minimized && only.map_or(true, |id| id == w.id)) {
            let g0 = Instant::now();
            if only.is_none() && due.get(&w.id).map_or(false, |d| g0 < *d) {
                continue;
            }
            let (sw, sh) = if probe.as_ref().map_or(false, |p| p.full) { (w.w, w.h) } else { (SCAN.0.min(w.w), SCAN.1.min(w.h)) };
            let (sx, sy) = ((w.w - sw) as i32 / 2, (w.h - sh) as i32 / 2);
            let keep_frame = probe.as_ref().and_then(|p| p.frames).map_or(false, |(fid, until)| fid == w.id && g0 < until);
            let Some((bars, frame, look, cover)) = grabber.with_region(w.id, sx, sy, sw, sh, |px| {
                let bars = find_bars(&px);
                // The region is centred on the window, and so on the character.
                let cover = ui_cover(&px, px.w as i32 / 2, px.h as i32 / 2);
                // A sparse fingerprint of the picture, to notice a client that stopped drawing.
                let mut look: u64 = 0xcbf29ce484222325;
                for y in (0..px.h as usize).step_by(16) {
                    for x in (0..px.w as usize).step_by(16) {
                        let i = y * px.stride + x * 4;
                        look = (look ^ u32::from_le_bytes([px.data[i], px.data[i + 1], px.data[i + 2], 0]) as u64).wrapping_mul(0x100000001b3);
                    }
                }
                let frame = keep_frame.then(|| {
                    let mut img = Rgba::new(px.w, px.h);
                    for y in 0..px.h as usize {
                        let row = &px.data[y * px.stride..y * px.stride + px.w as usize * 4];
                        img.data[y * px.w as usize * 4..(y + 1) * px.w as usize * 4].copy_from_slice(row);
                    }
                    if px.bgra {
                        for c in img.data.chunks_exact_mut(4) {
                            c.swap(0, 2);
                        }
                    }
                    img
                });
                (bars, frame, look, cover)
            }) else {
                continue;
            };
            let g1 = Instant::now();
            crate::perf::add(crate::perf::Stage::Kills, g1 - g0);
            let t = g0.duration_since(t0).as_secs_f64();
            let tracker = trackers.entry(w.id).or_default();
            let born = tracker.update(t, &bars);
            due.insert(w.id, g0 + if tracker.busy(t, BUSY_SECS) { FAST } else { SLOW });
            let recent = covers.entry(w.id).or_default();
            recent.push_back(cover);
            while recent.len() > COVER_LOOKS {
                recent.pop_front();
            }
            let mut sorted: Vec<f32> = recent.iter().copied().collect();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let cover_now = sorted[sorted.len() / 2];
            {
                let mut s = shared.lock().unwrap();
                let wk = s.wins.entry(w.id).or_insert_with(|| WinKills { total: 0, visible: 0, cover: 0.0, still_since: None });
                let last = looks.insert(w.id, look);
                wk.still_since = if last == Some(look) { wk.still_since.or(Some(g0)) } else { None };
                wk.total += born.len() as u64;
                wk.visible = bars.len();
                wk.cover = cover_now;
            }
            let Some(p) = &probe else { continue };
            let list: Vec<String> = bars
                .iter()
                .map(|b| format!("{},{},{:.0},{:.0},{:.0}", b.x as i32 + sx, b.y as i32 + sy, b.fill * 100.0, b.fill_max * 100.0, b.score * 100.0))
                .collect();
            // Monsters first seen dying are marked with a "d".
            let dying = |id: &u64| tracker.tracks.iter().any(|t| t.id == *id && t.fill <= 0.02);
            append(
                "killprobe.csv",
                &format!(
                    "{};{};{};{};{};{};{:.0}\r\n",
                    p.ms(g0),
                    w.id,
                    g1.duration_since(g0).as_micros(),
                    bars.len(),
                    list.join("|"),
                    born.iter().map(|b| format!("{}{}", b, if dying(b) { "d" } else { "" })).collect::<Vec<_>>().join(","),
                    cover * 100.0
                ),
            );
            if let Some(img) = frame {
                let tx = writer.get_or_insert_with(frame_writer);
                let dir = data_dir().join("debug").join("killprobe");
                let _ = std::fs::create_dir_all(&dir);
                let _ = tx.try_send((dir.join(format!("f{:04}_{}.png", frame_no, p.ms(g0))), img));
                frame_no += 1;
            }
        }
        if let Some(p) = &probe {
            append("killprobe.csv", &format!("{};round;{}\r\n", p.ms(round), round.elapsed().as_micros()));
        }
        // Wait until the next client is due (short steps, the list of windows may change).
        let next = due.values().min().copied().unwrap_or(round + SLOW);
        let left = if only.is_some() { Duration::from_millis(1) } else { next.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(5), Duration::from_millis(50)) };
        std::thread::sleep(left);
    }
}
