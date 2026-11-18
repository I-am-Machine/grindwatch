//! The files the reading writes are written by one thread of their own. Up to 1.3.293 the reading
//! thread wrote them itself while it read: a line of the loot protocol for every pickup (four
//! file openings each), a dozen files of records at once every minute, the debug logs. A file is
//! opened and closed through the disk and through whatever watches it (the virus scanner looks at
//! every file that changed); when either stood, the reading stood with it. On 17.11.2026 it read
//! nothing for 93 s while the kill counter, which shares its capture and writes no file, went on
//! at its usual pace.
//!
//! [`later`] takes a job and comes back at once. The jobs run one after the other in the order
//! they came, so the lines of a protocol and the versions of a file keep their order, and none is
//! dropped. [`finish`] waits for them when the tracker closes. What the writer is at and how much
//! waits shows in `debug/stillstand.txt` when it stands (`crate::stall`).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce() + Send>;

/// Jobs handed over and jobs done (or dropped at the end) so far.
static ASKED: AtomicU64 = AtomicU64::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);
/// The tracker closes: what still waits is not written any more, new jobs run where they come.
static CLOSED: AtomicBool = AtomicBool::new(false);
/// The job being written: what it is and since when.
static NOW: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn now() -> std::sync::MutexGuard<'static, Option<(String, Instant)>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

fn queue() -> Option<&'static Mutex<Sender<(String, Job)>>> {
    static QUEUE: OnceLock<Option<Mutex<Sender<(String, Job)>>>> = OnceLock::new();
    QUEUE
        .get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<(String, Job)>();
            std::thread::Builder::new()
                .name("schreiber".into())
                .spawn(move || {
                    for (what, job) in rx {
                        if !CLOSED.load(Ordering::SeqCst) {
                            *now() = Some((what, Instant::now()));
                            // A job that panics (in fehler.txt by the panic hook) takes no other one along.
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                            *now() = None;
                        }
                        DONE.fetch_add(1, Ordering::SeqCst);
                    }
                })
                .ok()
                .map(|_| Mutex::new(tx))
        })
        .as_ref()
}

/// Hands `job` to the writer thread and comes back at once; `what` names it where the writer
/// stands (the file's name). After [`finish`], and where the thread could not be started, the job
/// runs here and now.
pub fn later(what: &str, job: impl FnOnce() + Send + 'static) {
    let mut job: Job = Box::new(job);
    if !CLOSED.load(Ordering::SeqCst) {
        if let Some(q) = queue() {
            ASKED.fetch_add(1, Ordering::SeqCst);
            match q.lock().unwrap_or_else(|e| e.into_inner()).send((what.to_string(), job)) {
                Ok(()) => return,
                // The writer never ends; if it is gone all the same, the job is written here.
                Err(back) => {
                    DONE.fetch_add(1, Ordering::SeqCst);
                    job = back.0 .1;
                }
            }
        }
    }
    job();
}

/// How many jobs wait or run, and the one being written with how long it has taken so far.
pub fn state() -> (u64, Option<(String, Duration)>) {
    let waiting = ASKED.load(Ordering::SeqCst).saturating_sub(DONE.load(Ordering::SeqCst));
    (waiting, now().as_ref().map(|(what, since)| (what.clone(), since.elapsed())))
}

/// Waits until everything handed over so far is written, `wait` at most, and closes the writer:
/// what comes after is written where it comes (the tracker's last saves, in their order), and
/// what still waited after `wait` is dropped, so nothing older lands on top of the last saves.
/// True when nothing was dropped.
pub fn finish(wait: Duration) -> bool {
    let (asked, until) = (ASKED.load(Ordering::SeqCst), Instant::now() + wait);
    while DONE.load(Ordering::SeqCst) < asked && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    CLOSED.store(true, Ordering::SeqCst);
    DONE.load(Ordering::SeqCst) >= asked
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The jobs of one caller run in the order they were handed over, a job that panics takes no
    /// other one along, and none is lost. (No test calls `finish`: it closes the writer for the
    /// whole test program.)
    #[test]
    fn jobs_run_in_their_order_and_outlive_a_panic() {
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..50 {
            let tx = tx.clone();
            later("test", move || {
                if i == 7 {
                    std::thread::sleep(Duration::from_millis(20));
                }
                let _ = tx.send(i);
            });
            if i == 20 {
                later("test", || panic!("a job that fails"));
            }
        }
        let got: Vec<i32> = (0..50).map(|_| rx.recv_timeout(Duration::from_secs(20)).expect("a job of the writer")).collect();
        assert_eq!(got, (0..50).collect::<Vec<_>>());
    }
}
