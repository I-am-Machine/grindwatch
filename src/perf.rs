//! Where the tracker spends its time: every minute one line in `debug/perf.csv` with the time
//! per second of each part, the tracker's own CPU load and that of the whole PC. And what it
//! did when, for which client: the work of the last half minute, which the frame rate's gaps
//! are held against (`fpswatch`).

use grindwatch::config::data_dir;
use grindwatch::fps::{self, SEC};
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    OcrHeader,
    OcrChat,
    OcrMap,
    FullScan,
    Grabs,
    Kills,
    Ui,
}

const STAGES: [(Stage, &str); 7] = [
    (Stage::OcrHeader, "OCR Name"),
    (Stage::OcrChat, "OCR Chat"),
    (Stage::OcrMap, "OCR Map"),
    (Stage::FullScan, "Vollbild"),
    (Stage::Grabs, "Ausschnitte"),
    (Stage::Kills, "Kills"),
    (Stage::Ui, "Anzeige"),
];

static NANOS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

pub fn add(stage: Stage, d: Duration) {
    add_span(stage, d, d);
}

/// Counts `counted` for the stage, and puts the last `span` on the timeline: a full scan counts
/// its pixel work, but it ran from its start to its end.
pub fn add_span(stage: Stage, counted: Duration, span: Duration) {
    NANOS[stage as usize].fetch_add(counted.as_nanos() as u64, Ordering::Relaxed);
    COUNTS[stage as usize].fetch_add(1, Ordering::Relaxed);
    if !TIMELINE.load(Ordering::Relaxed) {
        return;
    }
    let end = fps::clock();
    let w = Work { stage, client: CLIENT.with(|c| c.get()), start: end - (span.as_nanos() / 100) as i64, end };
    let mut q = WORK.lock().unwrap_or_else(|p| p.into_inner());
    while q.front().is_some_and(|f| f.end < end - WORK_KEEP) || q.len() >= WORK_MAX {
        q.pop_front();
    }
    q.push_back(w);
}

pub fn name(stage: Stage) -> &'static str {
    STAGES[stage as usize].1
}

/// One timed piece of work: of which part, for which client (0: none), when (clock of
/// `grindwatch::fps`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Work {
    pub stage: Stage,
    pub client: isize,
    pub start: i64,
    pub end: i64,
}

static WORK: Mutex<VecDeque<Work>> = Mutex::new(VecDeque::new());
/// The timeline is kept only while the frame rate is measured.
static TIMELINE: AtomicBool = AtomicBool::new(false);

pub fn set_timeline(on: bool) {
    TIMELINE.store(on, Ordering::Relaxed);
    if !on {
        WORK.lock().unwrap_or_else(|p| p.into_inner()).clear();
        TICKS.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }
}
/// The timeline reaches back half a minute (a gap is known only once it ended).
const WORK_KEEP: i64 = 30 * SEC;
const WORK_MAX: usize = 50_000;

thread_local! {
    static CLIENT: Cell<isize> = const { Cell::new(0) };
}

/// Work of this thread is for client `id` until the guard is dropped.
pub struct ClientGuard(isize);

pub fn client(id: isize) -> ClientGuard {
    ClientGuard(CLIENT.with(|c| c.replace(id)))
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        CLIENT.with(|c| c.set(self.0));
    }
}

static TICKS: Mutex<VecDeque<i64>> = Mutex::new(VecDeque::new());

/// The engine's tick begins: everything it reads and decides runs from here, every 750 ms.
pub fn tick_started() {
    if !TIMELINE.load(Ordering::Relaxed) {
        return;
    }
    let now = fps::clock();
    let mut q = TICKS.lock().unwrap_or_else(|p| p.into_inner());
    while q.front().is_some_and(|t| *t < now - WORK_KEEP) {
        q.pop_front();
    }
    q.push_back(now);
}

/// How long before `t` the last tick began.
pub fn since_tick(t: i64) -> Option<i64> {
    let q = TICKS.lock().unwrap_or_else(|p| p.into_inner());
    q.iter().rev().find(|s| **s <= t).map(|s| t - s)
}

/// The work that overlapped `start..end`, each piece with the length of the overlap.
pub fn work_during(start: i64, end: i64) -> Vec<(Work, i64)> {
    let q = WORK.lock().unwrap_or_else(|p| p.into_inner());
    q.iter().filter_map(|w| Some((*w, w.end.min(end) - w.start.max(start))).filter(|(_, d)| *d > 0)).collect()
}

pub fn timed<T>(stage: Stage, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    add(stage, t.elapsed());
    r
}

pub struct Reporter {
    since: Instant,
    cpu0: Option<u64>,
    sys0: Option<(u64, u64)>,
}

impl Reporter {
    pub fn new() -> Self {
        Self { since: Instant::now(), cpu0: crate::platform::process_cpu(), sys0: crate::platform::system_cpu() }
    }

    /// Writes a line once a minute has passed.
    pub fn tick(&mut self) {
        let secs = self.since.elapsed().as_secs_f64();
        if secs < 60.0 {
            return;
        }
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let (cpu1, sys1) = (crate::platform::process_cpu(), crate::platform::system_cpu());
        let own = match (self.cpu0, cpu1) {
            (Some(a), Some(b)) => format!("{:.1}", (b - a) as f64 / 1e7 / secs / cores * 100.0),
            _ => String::new(),
        };
        let pc = match (self.sys0, sys1) {
            (Some(a), Some(b)) if b.1 > a.1 => format!("{:.1}", (b.0 - a.0) as f64 / (b.1 - a.1) as f64 * 100.0),
            _ => String::new(),
        };
        let path = data_dir().join("debug").join("perf.csv");
        let mut head = String::from("Uhrzeit;Tracker CPU % (ganzer PC);PC CPU %");
        for (_, name) in STAGES {
            head.push_str(&format!(";{} ms/s;{} Anzahl", name, name));
        }
        head.push_str("\r\n");
        let mut out = String::new();
        out.push_str(&format!("{};{};{}", chrono::Local::now().format("%H:%M:%S"), own, pc).replace('.', ","));
        for (st, _) in STAGES {
            let ns = NANOS[st as usize].swap(0, Ordering::Relaxed);
            let n = COUNTS[st as usize].swap(0, Ordering::Relaxed);
            out.push_str(&format!(";{};{}", format!("{:.1}", ns as f64 / 1e6 / secs).replace('.', ","), n));
        }
        out.push_str("\r\n");
        // Written by the writer thread (`grindwatch::writer`), a new file with its header first:
        // the line of a minute must not keep the reading waiting for the disk.
        grindwatch::writer::later("perf.csv", move || {
            let _ = std::fs::create_dir_all(path.parent().unwrap());
            let new = !path.exists();
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                use std::io::Write;
                if new {
                    let _ = f.write_all(head.as_bytes());
                }
                let _ = f.write_all(out.as_bytes());
            }
        });
        *self = Reporter { since: Instant::now(), cpu0: cpu1, sys0: sys1 };
    }
}

/// Adds the time until it is dropped to a stage.
pub struct Guard(Stage, Instant);

impl Guard {
    pub fn new(stage: Stage) -> Self {
        Self(stage, Instant::now())
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        add(self.0, self.1.elapsed());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timeline_is_kept_only_while_the_frame_rate_is_measured() {
        let _c = client(0x7e57);
        let t0 = fps::clock() - SEC;
        let mine = || work_during(t0, fps::clock()).into_iter().filter(|(w, _)| w.client == 0x7e57).count();
        set_timeline(false);
        add(Stage::Grabs, Duration::from_millis(2));
        tick_started();
        assert_eq!(mine(), 0);
        assert_eq!(since_tick(fps::clock()), None);
        set_timeline(true);
        add(Stage::Grabs, Duration::from_millis(2));
        tick_started();
        assert_eq!(mine(), 1);
        assert!(since_tick(fps::clock()).is_some());
        // Switched off, what was kept goes too.
        set_timeline(false);
        assert_eq!(mine(), 0);
    }
}
