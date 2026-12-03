//! Kill counter: a thread of its own samples every client a few times per second for monster HP
//! bars (see `grindwatch::mobbars`) and counts each bar once. Only pixels are read, like everywhere
//! else in the tracker.

use crate::grabber::Grabber;
use grindwatch::config::data_dir;
use grindwatch::emblems::Library;
use grindwatch::imageops::{png_bytes_rgba, Rgba};
use grindwatch::mobbars::{find_bars, ui_cover, KillTracker, Track};
use grindwatch::woesound::{self, Sight};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Time between two looks at a client: fast while monster bars are around (a monster's filled
/// bar shows for 0.3 s at least), slower when nothing is being fought. Up to 1.3.273 120 and
/// 300 ms: every look copies the whole game window off the graphics card (with 9 clients about
/// 2,100 a minute, the most pictures the tracker took). About half as many count the same kills: the
/// four recordings of 4 to 10 clients (3 minutes each, 503 kills) replayed at these gaps
/// (`killreplay::resample`) counted 502, per recording 0, -2, 0 and +1; at 250 ms and 1 s 479.
const FAST: Duration = Duration::from_millis(240);
const SLOW: Duration = Duration::from_millis(400);
/// ... and on a client that can see no monster (in a town, out of the game, on a loading screen;
/// `KillShared::calm`): only for whether its picture still moves (a vending shop's lost
/// connection, see `Engine::watched_still`, counts after 20 s).
const CALM: Duration = Duration::from_secs(3);
/// Seconds after the last bar during which a client is looked at fast.
const BUSY_SECS: f64 = 3.0;
/// Part of the window that is scanned, centred on the character: the monsters it fights are
/// close to it, and the HUD at the edges is never searched. Measured on 10 clients over 3
/// minutes: no filled bar came closer than 40 px to its edge (only dying monsters drift out).
const SCAN: (u32, u32) = (1280, 960);
/// Looks over which the share of the fight zone under game windows is taken (the median: a
/// window stays, a damage number passes).
const COVER_LOOKS: usize = 9;
/// A bar filled this little or less is a dying monster's (`mobbars` takes it for empty).
const DYING: f32 = 0.02;
/// Monsters seen dying that are remembered, so each counts once (a dying monster's bar shows
/// for 1 to 3 s).
const DEATHS_KEPT: usize = 64;
/// How often the game's emblem files are looked at for new ones while the WoE sound is on: with a
/// window on a WoE map (the client adds a guild's emblem when its first player comes into the
/// picture), and without.
const EMBLEMS_WOE: Duration = Duration::from_secs(2);
const EMBLEMS_IDLE: Duration = Duration::from_secs(15);

/// What the kill thread sees on one client window.
#[derive(Clone, Debug, Default)]
pub struct WinKills {
    /// Monsters hit so far (each counted once).
    pub total: u64,
    /// Of these, the ones seen dying (see `Deaths`).
    pub died: u64,
    pub visible: usize,
    /// Share of the fight zone around the character that game windows cover (median of the last
    /// looks): bars there cannot be seen.
    pub cover: f32,
    /// Since when the picture has not changed at all: a frozen client hangs or shows "connection
    /// lost", a live one may stand still where nothing moves.
    pub still_since: Option<Instant>,
    /// Looks at the window so far, since when, and how long one took of late (milliseconds, the
    /// grab and the bar search): a bar shows for 0.3 s at least, so a window looked at more
    /// rarely loses kills (the diagnostic sheet tells it).
    pub looks: u64,
    pub first_look: Option<Instant>,
    pub look_ms: f32,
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

/// Counts the monsters seen dying: a bar followed until it shows empty, or seen empty first
/// (`KillTracker` keeps one track per monster, also while it dies, so each counts once). A
/// monster hit and left alive, or one that dies only after a long fight, is no death until it
/// dies; one dying from its first hit shows no bar at all, and a dying bar a window covers is
/// missed. In a recording of two characters hunting alone (3 minutes), 28 of 29 and 22 of 23
/// monsters killed were seen dying.
#[derive(Clone, Debug, Default)]
pub struct Deaths {
    seen: VecDeque<u64>,
    pub total: u64,
}

impl Deaths {
    /// Takes the tracks after a look; returns how many monsters were seen dying for the first time.
    pub fn update(&mut self, tracks: &[Track]) -> u64 {
        let mut new = 0;
        for t in tracks.iter().filter(|t| t.fill <= DYING) {
            if !self.seen.contains(&t.id) {
                self.seen.push_back(t.id);
                if self.seen.len() > DEATHS_KEPT {
                    self.seen.pop_front();
                }
                new += 1;
            }
        }
        self.total += new;
        new
    }
}

#[derive(Default)]
pub struct KillShared {
    pub wins: HashMap<isize, WinKills>,
    pub probe: Option<Probe>,
    /// Windows whose character can see no monster now (set by the engine): looked at every
    /// `CALM` only.
    pub calm: std::collections::HashSet<isize>,
    /// Windows whose character is on a WoE map (set by the engine): with the WoE sound on, the
    /// whole window is looked at and searched for guild emblems (`woesound`).
    pub woe: std::collections::HashSet<isize>,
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
            run(shared, grabber, stop)
        })
        .expect("Kill-Thread");
}

/// Since when the picture of a client has not changed, after a look with the fingerprint `look`
/// (`last`: the one before). A look that shows another window in front of the game (read from
/// the screen, see `Grabber::foreign`) tells nothing about the game: it never stands still, and
/// the next look starts afresh. A window that only lies over the game says nothing about a hang.
fn still_after(since: Option<Instant>, last: Option<u64>, look: u64, foreign: bool, at: Instant) -> Option<Instant> {
    match last {
        Some(l) if l == look && !foreign => since.or(Some(at)),
        _ => None,
    }
}

/// Runs `write` if the probe started at `start` is still the one set, under the lock the engine
/// clears the probe's files and sets a new probe with: what an older probe recorded never lands
/// in the files of the next. 17.10.2026 23:04: a probe set 19 s after another found 12 frames of
/// the first still queued; they were written into its cleared folder, named with the first's
/// times, and between its own frames they looked like pictures 18 s late. A row of the first
/// stood at the top of its `killprobe.csv`.
fn while_probe(shared: &Mutex<KillShared>, start: Instant, write: impl FnOnce()) -> bool {
    let s = shared.lock().unwrap();
    let current = s.probe.as_ref().is_some_and(|p| p.start == start);
    if current {
        write();
    }
    current
}

/// Saves a frame of the probe started at `start`, unless another probe has replaced it (saving
/// a full frame takes 0.7 s, the queue holds 12).
fn write_frame(shared: &Mutex<KillShared>, start: Instant, path: &std::path::Path, img: &Rgba) {
    if !while_probe(shared, start, || ()) {
        return;
    }
    let Ok(png) = png_bytes_rgba(img.w, img.h, &img.data) else { return };
    while_probe(shared, start, || {
        let _ = std::fs::write(path, &png);
    });
}

fn frame_writer(shared: Arc<Mutex<KillShared>>) -> SyncSender<(Instant, std::path::PathBuf, Rgba)> {
    let (tx, rx) = sync_channel::<(Instant, std::path::PathBuf, Rgba)>(12);
    std::thread::spawn(move || {
        for (start, p, img) in rx {
            write_frame(&shared, start, &p, &img);
        }
    });
    tx
}

fn run(shared: Arc<Mutex<KillShared>>, mut grabber: Grabber, stop: Arc<AtomicBool>) {
    let t0 = Instant::now();
    let mut trackers: HashMap<isize, KillTracker> = HashMap::new();
    let mut deaths: HashMap<isize, Deaths> = HashMap::new();
    let mut wins = Vec::new();
    let mut next_enum = Instant::now();
    let mut writer: Option<SyncSender<(Instant, std::path::PathBuf, Rgba)>> = None;
    // Frames are numbered from 0 per probe (`numbered`: the probe the numbers count for).
    let mut frame_no = 0u32;
    let mut numbered: Option<Instant> = None;
    let mut looks: HashMap<isize, u64> = HashMap::new();
    let mut covers: HashMap<isize, VecDeque<f32>> = HashMap::new();
    let mut due: HashMap<isize, Instant> = HashMap::new();
    // The WoE sound: the game's emblems, when they were last looked for, what each window shows.
    let mut library = Library::default();
    let mut emblems_at: Option<Instant> = None;
    let mut sights: HashMap<isize, Sight> = HashMap::new();
    while !stop.load(Ordering::Relaxed) {
        let round = Instant::now();
        if round >= next_enum {
            wins = grabber.windows();
            trackers.retain(|id, _| wins.iter().any(|w| w.id == *id));
            deaths.retain(|id, _| wins.iter().any(|w| w.id == *id));
            due.retain(|id, _| wins.iter().any(|w| w.id == *id));
            covers.retain(|id, _| wins.iter().any(|w| w.id == *id));
            shared.lock().unwrap().wins.retain(|id, _| wins.iter().any(|w| w.id == *id));
            next_enum = round + Duration::from_secs(2);
        }
        let (probe, calm, woe) = {
            let s = shared.lock().unwrap();
            (s.probe.clone().filter(|p| p.active(round)), s.calm.clone(), s.woe.clone())
        };
        let woe_on = woesound::active();
        let in_woe = wins.iter().filter(|w| !w.minimized && woe.contains(&w.id)).count();
        if woe_on {
            let every = if in_woe > 0 { EMBLEMS_WOE } else { EMBLEMS_IDLE };
            if emblems_at.is_none_or(|t| round.duration_since(t) >= every) {
                emblems_at = Some(round);
                library.refresh(&grindwatch::itemicons::game_dirs());
            }
            woesound::set_status(library.files(), library.emblems.len(), in_woe);
        } else if emblems_at.is_some() {
            library = Library::default();
            emblems_at = None;
            woesound::set_status(0, 0, 0);
        }
        sights.retain(|id, _| woe_on && woe.contains(id));
        let only = probe.as_ref().and_then(|p| p.fast);
        for w in wins.iter().filter(|w| !w.minimized && only.map_or(true, |id| id == w.id)) {
            let _client = crate::perf::client(w.id);
            let g0 = Instant::now();
            if only.is_none() && due.get(&w.id).map_or(false, |d| g0 < *d) {
                continue;
            }
            let (sw, sh) = if probe.as_ref().map_or(false, |p| p.full) { (w.w, w.h) } else { (SCAN.0.min(w.w), SCAN.1.min(w.h)) };
            let (sx, sy) = ((w.w - sw) as i32 / 2, (w.h - sh) as i32 / 2);
            let keep_frame = probe.as_ref().and_then(|p| p.frames).map_or(false, |(fid, until)| fid == w.id && g0 < until);
            // On a WoE map with the WoE sound on: the whole window, searched for emblems; the
            // bars in its middle as always.
            let woe_look = woe_on && woe.contains(&w.id) && !library.emblems.is_empty();
            let (gx, gy, gw, gh) = if woe_look { (0, 0, w.w, w.h) } else { (sx, sy, sw, sh) };
            let Some((bars, frame, look, cover, emblems)) = grabber.with_region(w.id, gx, gy, gw, gh, |whole| {
                let emblems = woe_look.then(|| (library.emblems.find(&whole), (whole.w, whole.h)));
                let px = if woe_look {
                    let (bw, bh) = (sw.min(whole.w), sh.min(whole.h));
                    whole.sub((whole.w - bw) / 2, (whole.h - bh) / 2, bw, bh)
                } else {
                    whole
                };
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
                (bars, frame, look, cover, emblems)
            }) else {
                continue;
            };
            // Read from the screen with another window in front: that window's pixels.
            let foreign = grabber.foreign(w.id, sx, sy, sw, sh);
            // Characters that came into the picture: the sound. Not from another window's pixels.
            if let Some((found, size)) = emblems.filter(|_| !grabber.foreign(w.id, gx, gy, gw, gh)) {
                let t = g0.duration_since(t0).as_secs_f64();
                let came = sights.entry(w.id).or_default().update(t, &found, size, woesound::others_only());
                if !came.is_empty() {
                    woesound::ring(w.id, came.len(), found.len());
                }
            }
            let g1 = Instant::now();
            crate::perf::add(crate::perf::Stage::Kills, g1 - g0);
            let t = g0.duration_since(t0).as_secs_f64();
            let tracker = trackers.entry(w.id).or_default();
            let born = tracker.update(t, &bars);
            let died = deaths.entry(w.id).or_default().update(&tracker.tracks);
            let gap = if tracker.busy(t, BUSY_SECS) {
                FAST
            } else if calm.contains(&w.id) {
                CALM
            } else {
                SLOW
            };
            due.insert(w.id, g0 + gap);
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
                let wk = s.wins.entry(w.id).or_default();
                let ms = (g1 - g0).as_secs_f32() * 1000.0;
                wk.look_ms = if wk.looks == 0 { ms } else { wk.look_ms * 0.9 + ms * 0.1 };
                wk.looks += 1;
                wk.first_look.get_or_insert(g0);
                // A foreign look is no picture of the game to compare the next one with.
                let last = if foreign { looks.remove(&w.id) } else { looks.insert(w.id, look) };
                wk.still_since = still_after(wk.still_since, last, look, foreign, g0);
                wk.total += born.len() as u64;
                wk.died += died;
                wk.visible = bars.len();
                wk.cover = cover_now;
            }
            let Some(p) = &probe else { continue };
            let list: Vec<String> = bars
                .iter()
                .map(|b| format!("{},{},{:.0},{:.0},{:.0}", b.x as i32 + sx, b.y as i32 + sy, b.fill * 100.0, b.fill_max * 100.0, b.score * 100.0))
                .collect();
            // Monsters first seen dying are marked with a "d".
            let dying = |id: &u64| tracker.tracks.iter().any(|t| t.id == *id && t.fill <= DYING);
            let row = format!(
                "{};{};{};{};{};{};{:.0}\r\n",
                p.ms(g0),
                w.id,
                g1.duration_since(g0).as_micros(),
                bars.len(),
                list.join("|"),
                born.iter().map(|b| format!("{}{}", b, if dying(b) { "d" } else { "" })).collect::<Vec<_>>().join(","),
                cover * 100.0
            );
            // A new probe set during this look has cleared the files: nothing of this one goes there.
            if !while_probe(&shared, p.start, || append("killprobe.csv", &row)) {
                continue;
            }
            // Never a frame with another window in front.
            if let Some(img) = frame.filter(|_| !foreign) {
                if numbered != Some(p.start) {
                    numbered = Some(p.start);
                    frame_no = 0;
                }
                let tx = writer.get_or_insert_with(|| frame_writer(shared.clone()));
                let dir = data_dir().join("debug").join("killprobe");
                let _ = std::fs::create_dir_all(&dir);
                let _ = tx.try_send((p.start, dir.join(format!("f{:04}_{}.png", frame_no, p.ms(g0))), img));
                frame_no += 1;
            }
        }
        if let Some(p) = &probe {
            while_probe(&shared, p.start, || append("killprobe.csv", &format!("{};round;{}\r\n", p.ms(round), round.elapsed().as_micros())));
        }
        // Wait until the next client is due (short steps, the list of windows may change).
        let next = due.values().min().copied().unwrap_or(round + SLOW);
        let left = if only.is_some() { Duration::from_millis(1) } else { next.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(5), Duration::from_millis(50)) };
        std::thread::sleep(left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grindwatch::killreplay;
    use grindwatch::killshare::KillSource;
    use std::collections::BTreeMap;

    fn track(id: u64, fill: f32) -> Track {
        Track { id, x: 100.0, y: 100.0, fill, first: 0.0, last: 0.0 }
    }

    #[test]
    fn a_window_in_front_never_stands_still() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(1);
        // The game's own picture, twice the same: still since the second look.
        assert_eq!(still_after(None, None, 7, false, t0), None);
        assert_eq!(still_after(None, Some(7), 7, false, t0), Some(t0));
        assert_eq!(still_after(Some(t0), Some(7), 7, false, t1), Some(t0));
        assert_eq!(still_after(Some(t0), Some(7), 8, false, t1), None);
        // Read from the screen with another window in front (a still one at that): no
        // standstill, however long it lies there.
        assert_eq!(still_after(Some(t0), Some(7), 7, true, t1), None);
        assert_eq!(still_after(None, None, 7, true, t1), None);
    }

    #[test]
    fn a_new_probe_gets_nothing_of_the_one_before() {
        // 17.10.2026 23:04: a probe set 19 s after another; 12 frames of the first were still
        // queued and landed in the second's cleared folder, named with the first's times.
        let dir = std::env::temp_dir().join(format!("grindwatch_killprobe_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let probe = |start: Instant| Probe { start, until: start + Duration::from_secs(180), frames: None, full: true, fast: None };
        let (first, second) = (Instant::now(), Instant::now() + Duration::from_secs(19));
        let shared = Mutex::new(KillShared { wins: HashMap::new(), probe: Some(probe(first)), calm: Default::default(), woe: Default::default() });
        let img = Rgba::new(4, 3);
        write_frame(&shared, first, &dir.join("f0011_18632.png"), &img);
        assert!(dir.join("f0011_18632.png").exists(), "ein Bild der laufenden Aufnahme");
        // The engine sets the second probe; the first's frames and rows still come.
        shared.lock().unwrap().probe = Some(probe(second));
        write_frame(&shared, first, &dir.join("f0012_19234.png"), &img);
        assert!(!dir.join("f0012_19234.png").exists(), "ein Bild der abgelösten Aufnahme");
        let mut rows = Vec::new();
        assert!(!while_probe(&shared, first, || rows.push("18775;row")));
        assert!(while_probe(&shared, second, || rows.push("19;row")));
        assert_eq!(rows, ["19;row"]);
        write_frame(&shared, second, &dir.join("f0000_570.png"), &img);
        assert!(dir.join("f0000_570.png").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_monster_dies_once() {
        // Hit (filled), dying (empty) for several looks, gone; one seen only dying; one left alive.
        let mut d = Deaths::default();
        assert_eq!(d.update(&[track(1, 0.8), track(2, 0.5)]), 0);
        assert_eq!(d.update(&[track(1, 0.0), track(2, 0.4)]), 1);
        assert_eq!(d.update(&[track(1, 0.0), track(3, 0.01)]), 1);
        assert_eq!(d.update(&[track(3, 0.0)]), 0);
        assert_eq!(d.update(&[]), 0);
        assert_eq!(d.total, 2);
    }

    #[test]
    fn deaths_of_a_recording_match_the_kills() {
        // Every character the recording shows hunting alone (its EXP messages are its kills): the
        // monsters seen dying are its kills, a few missed (dying bars covered), none invented.
        grindwatch::skip_without_fixtures!();
        let rec = killreplay::load(&grindwatch::testdata::path().join("killprobe_brutalus")).unwrap();
        let rows = killreplay::replay(&rec, &BTreeMap::new());
        let alone: Vec<_> = rows.iter().filter(|r| r.source == KillSource::OwnExp && rec.samples.contains_key(&r.id)).collect();
        assert!(!alone.is_empty());
        for r in alone {
            let (mut k, mut d) = (KillTracker::default(), Deaths::default());
            for (t, bars) in &rec.samples[&r.id] {
                k.update(*t, bars);
                d.update(&k.tracks);
            }
            eprintln!("allein: {} Kills (EXP-Meldungen), {} Monster getroffen, {} sterben gesehen", r.exp_kills, k.kills, d.total);
            assert!(d.total <= r.exp_kills && d.total * 10 >= r.exp_kills * 9, "{} von {}", d.total, r.exp_kills);
        }
    }
}
