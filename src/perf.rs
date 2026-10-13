//! Where the tracker spends its time: every minute one line in `debug/perf.csv` with the time
//! per second of each part, the tracker's own CPU load and that of the whole PC.

use grindwatch::config::data_dir;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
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
    NANOS[stage as usize].fetch_add(d.as_nanos() as u64, Ordering::Relaxed);
    COUNTS[stage as usize].fetch_add(1, Ordering::Relaxed);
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
        let mut out = String::new();
        if !path.exists() {
            out.push_str("Uhrzeit;Tracker CPU % (ganzer PC);PC CPU %");
            for (_, name) in STAGES {
                out.push_str(&format!(";{} ms/s;{} Anzahl", name, name));
            }
            out.push_str("\r\n");
        }
        out.push_str(&format!("{};{};{}", chrono::Local::now().format("%H:%M:%S"), own, pc).replace('.', ","));
        for (st, _) in STAGES {
            let ns = NANOS[st as usize].swap(0, Ordering::Relaxed);
            let n = COUNTS[st as usize].swap(0, Ordering::Relaxed);
            out.push_str(&format!(";{};{}", format!("{:.1}", ns as f64 / 1e6 / secs).replace('.', ","), n));
        }
        out.push_str("\r\n");
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            use std::io::Write;
            let _ = f.write_all(out.as_bytes());
        }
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
