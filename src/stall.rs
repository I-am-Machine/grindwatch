//! What stands when the tracker stands: `debug/stillstand.txt`.
//!
//! The times per stage in `debug/perf.csv` count work that came back; a call that does not come
//! back shows only as a missing line. So each standstill was guessed afterwards: on 24.10.2026 a
//! whole-window read of 48 s was put down to the graphics card, although the kill counter, which
//! reads through the same capture, went on reading meanwhile; on 17.11.2026 the reading stood for
//! 93 s the same way. Here the reading says which step it enters ([`step`], [`enter`]), and a
//! watcher of its own writes down, while it happens, how long the tick has been running and in
//! which step, what the writer thread (`crate::writer`) is at and how much waits for it, and
//! whether the watcher itself was kept from running (then the whole PC stood, not the tracker).
//! Each line starts with the time the watcher noticed, since writing the line may itself wait
//! for the disk; a line that took long to write says so in the next one.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A tick of the reading, or a file being written, older than this is a standstill.
const LIMIT: Duration = Duration::from_secs(5);
/// How often the watcher looks.
const LOOK: Duration = Duration::from_secs(1);
/// The watcher woken this much later than asked was itself kept from running.
const LATE: Duration = Duration::from_secs(3);
/// After its first line a standstill is told again at these ages (seconds), then every minute.
const AGAIN: [u64; 3] = [15, 30, 60];

struct Reading {
    /// When the tick now running began.
    tick: Instant,
    /// A tick that took `LIMIT` or longer and is over: how long it took (taken by the watcher).
    stood: Option<Duration>,
    /// The step the reading is in, and since when.
    step: (&'static str, Instant),
}

/// The reading while it runs.
static READING: Mutex<Option<Reading>> = Mutex::new(None);

fn reading() -> std::sync::MutexGuard<'static, Option<Reading>> {
    READING.lock().unwrap_or_else(|e| e.into_inner())
}

/// A tick of the reading begins.
pub fn tick() {
    let now = Instant::now();
    let mut r = reading();
    match r.as_mut() {
        Some(r) => {
            let took = now.saturating_duration_since(r.tick);
            if took >= LIMIT {
                r.stood = Some(took);
            }
            r.tick = now;
            r.step = ("Takt beginnt", now);
        }
        None => *r = Some(Reading { tick: now, stood: None, step: ("Takt beginnt", now) }),
    }
}

/// The reading enters the step `name`: where it stands, should it stand.
pub fn step(name: &'static str) {
    if let Some(r) = reading().as_mut() {
        r.step = (name, Instant::now());
    }
}

/// The step before, entered again when the guard goes.
pub struct Entered(Option<&'static str>);

/// Enters the step `name` until the guard goes; then the step before counts again, from then.
pub fn enter(name: &'static str) -> Entered {
    let mut r = reading();
    let before = r.as_ref().map(|r| r.step.0);
    if let Some(r) = r.as_mut() {
        r.step = (name, Instant::now());
    }
    Entered(before)
}

impl Drop for Entered {
    fn drop(&mut self) {
        if let Some(name) = self.0 {
            step(name);
        }
    }
}

/// The reading ends: nothing of it to watch any more.
pub fn done() {
    *reading() = None;
}

/// Whether a standstill of age `age` (seconds), last told at age `told`, is told again.
fn again(told: u64, age: u64) -> bool {
    let next = AGAIN.iter().copied().find(|m| *m > told).unwrap_or((told / 60 + 1) * 60);
    age >= next
}

/// What the writer thread is at, for a line about the reading.
fn writer_part() -> String {
    match crate::writer::state() {
        (0, _) => "Schreiber frei".to_string(),
        (n, Some((what, took))) => format!("Schreiber an „{}“ seit {} s, {} Aufträge offen", what, took.as_secs(), n),
        (n, None) => format!("Schreiber: {} Aufträge offen", n),
    }
}

/// One line in `log`, with the time it was noticed in front; a second one when writing it took
/// a second or more.
fn line(log: &Path, text: &str) {
    let noticed = chrono::Local::now().format("%H:%M:%S");
    let t = Instant::now();
    crate::update::note(Some(log), &format!("bemerkt {noticed}: {text}"));
    let took = t.elapsed();
    if took >= Duration::from_secs(1) {
        crate::update::note(Some(log), &format!("die Zeile davor zu schreiben dauerte {:.1} s: die Platte oder der Virenscanner stand", took.as_secs_f64()));
    }
}

/// Starts the watcher, writing to `log` (once per run of the tracker).
pub fn watch(log: PathBuf) {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("stillstand".into()).spawn(move || run(&log));
}

fn run(log: &Path) {
    // Before everything else in the tracker: it sleeps nearly all the time, and a line of it
    // must not wait behind what it watches.
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
    // The tick, and the file, a standstill was told about, and at which age (seconds) last.
    let mut read_told: Option<(Instant, u64)> = None;
    let mut write_told: Option<(String, u64)> = None;
    let mut woke = Instant::now();
    loop {
        std::thread::sleep(LOOK);
        let now = Instant::now();
        let slept = now.saturating_duration_since(woke);
        woke = now;
        if slept >= LOOK + LATE {
            line(log, &format!("der Wächter selbst kam {:.1} s zu spät dran: der ganze PC stand oder war überlastet, nicht nur der Tracker", (slept - LOOK).as_secs_f64()));
        }
        // The reading.
        let seen = reading().as_mut().map(|r| (r.tick, r.stood.take(), r.step));
        match seen {
            Some((tick, stood, (step, since))) => {
                if let Some(took) = stood {
                    line(log, &format!("Lesen läuft wieder: der Takt hat {} s gedauert", took.as_secs()));
                    read_told = None;
                }
                let age = now.saturating_duration_since(tick).as_secs();
                let first = read_told.is_none_or(|(t, _)| t != tick);
                if age >= LIMIT.as_secs() && (first || read_told.is_some_and(|(_, told)| again(told, age))) {
                    line(log, &format!("Lesen steht: der Takt läuft seit {} s, im Schritt „{}“ seit {} s; {}", age, step, now.saturating_duration_since(since).as_secs(), writer_part()));
                    read_told = Some((tick, age));
                }
            }
            None => read_told = None,
        }
        // The writing.
        match crate::writer::state() {
            (waiting, Some((what, took))) if took >= LIMIT => {
                let age = took.as_secs();
                let first = write_told.as_ref().is_none_or(|(w, told)| *w != what || age < *told);
                if first || write_told.as_ref().is_some_and(|(_, told)| again(*told, age)) {
                    line(log, &format!("Schreiben steht: „{}“ wird seit {} s geschrieben, {} Aufträge offen", what, age, waiting));
                    write_told = Some((what, age));
                }
            }
            _ => {
                if let Some((what, told)) = write_told.take() {
                    line(log, &format!("Schreiben läuft wieder („{}“ stand mindestens {} s)", what, told));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_standstill_is_told_again_at_15_30_60_s_and_then_every_minute() {
        assert!(!again(5, 14) && again(5, 15));
        assert!(!again(15, 29) && again(15, 30));
        assert!(!again(30, 59) && again(30, 60));
        assert!(!again(60, 119) && again(60, 120));
        assert!(!again(125, 179) && again(125, 180));
    }
}
