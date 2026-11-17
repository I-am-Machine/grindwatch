//! Work that can wait goes below the game client in front. The tracker runs at normal priority on
//! all processors (`platform::reading_process_priority`; above normal up to 1.3.271) so that its
//! reading keeps up with the clients; up to 1.3.292 everything else in it ran so too: an update
//! unpacked and checked, the client's item texts and minimaps loaded, the pictures and logs
//! written for the diagnosis, each on a thread of its own. Beside 8 clients each of them took a
//! processor from the games for seconds (27.10.2026: "NICHTS darf Leistungsspitzen bei mir
//! verursachen"). Such work now:
//!
//! * runs on one processor only, the last, at the thread's lowest priority ([`background`]): 6 in
//!   a process at normal, below the client in front (8), still above the clients in the
//!   background, which run at idle (4); the user asked for work "auf einem Kern … wo gesichert
//!   keine Spiele laufen". Keeping the games
//!   off it is not possible: they run on all processors, and GameGuard refuses to have that
//!   changed from outside (24.10.2026); Windows puts them on the other, free ones first. Never at
//!   idle: an idle thread that holds a lock starves behind the clients, and everyone waiting for
//!   the lock stalls with it (the release gate of 24.10.2026). In a process below normal already
//!   (the tests of a release, at idle on one processor) every thread is below the client in front,
//!   and such work keeps its priority: lowest there waited for the process's own reading on the
//!   same processor, the item descriptions were not read in 75 seconds (29.10.2026);
//! * rests between its slices as long as it worked ([`Pacer`]): half of one processor at most;
//! * waits its turn: one such job at a time in the whole tracker ([`turn`]);
//! * or, where nobody waits for it (pictures and logs written for the diagnosis), goes to the one
//!   thread for side work ([`later`]).

use std::sync::mpsc::SyncSender;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// One heavy job at a time.
static TURN: Mutex<()> = Mutex::new(());

/// Waits until no other heavy job runs; the job runs while the guard lives. Taken before the
/// market database's lock and before `delta::Store`'s, never while holding one of them.
pub fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// While it lives, the current thread runs on the last processor at its lowest priority (in a
/// process below normal at the priority it had); dropped, the thread is as it was. It stays on
/// its thread: dropped on another it would set that one.
pub struct Background {
    /// The thread's priority and processors before.
    #[cfg(windows)]
    before: Option<(i32, usize)>,
    on_this_thread: std::marker::PhantomData<*const ()>,
}

/// Puts the current thread below the game clients until the guard goes (see [`Background`]).
pub fn background() -> Background {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentProcess, GetCurrentThread, GetPriorityClass, GetProcessAffinityMask, GetThreadPriority, SetThreadAffinityMask, SetThreadPriority,
            BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, THREAD_PRIORITY_LOWEST,
        };
        let me = GetCurrentThread();
        let priority = GetThreadPriority(me);
        let process = GetCurrentProcess();
        let (mut mine, mut system) = (0usize, 0usize);
        let mask = if GetProcessAffinityMask(process, &mut mine, &mut system).is_ok() { last_processor(mine) } else { 0 };
        let processors = if mask != 0 { SetThreadAffinityMask(me, mask) } else { 0 };
        let class = GetPriorityClass(process);
        if class != IDLE_PRIORITY_CLASS.0 && class != BELOW_NORMAL_PRIORITY_CLASS.0 {
            let _ = SetThreadPriority(me, THREAD_PRIORITY_LOWEST);
        }
        Background { before: Some((priority, processors)), on_this_thread: std::marker::PhantomData }
    }
    #[cfg(not(windows))]
    {
        Background { on_this_thread: std::marker::PhantomData }
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadAffinityMask, SetThreadPriority, THREAD_PRIORITY};
            if let Some((priority, processors)) = self.before.take() {
                let me = GetCurrentThread();
                if processors != 0 {
                    let _ = SetThreadAffinityMask(me, processors);
                }
                let _ = SetThreadPriority(me, THREAD_PRIORITY(priority));
            }
        }
    }
}

/// The last processor in `mask` (0 for none): 0xFFFF (16 threads) gives 0x8000, thread 15. The
/// games, Windows and the tracker's reading keep the others to themselves.
pub fn last_processor(mask: usize) -> usize {
    if mask == 0 {
        0
    } else {
        1 << (usize::BITS - 1 - mask.leading_zeros())
    }
}

/// How long a job works before it rests.
const SLICE: Duration = Duration::from_millis(25);
/// The longest rest.
const REST_MAX: Duration = Duration::from_millis(500);

/// Rests between the slices of a job: after [`SLICE`] of work a rest as long as it worked, so the
/// job takes half of its processor at most and its locks come free in between.
pub struct Pacer {
    since: Instant,
}

impl Pacer {
    pub fn new() -> Pacer {
        Pacer { since: Instant::now() }
    }

    /// Between two slices: rests when the work since the last rest took `SLICE` or more.
    pub fn rest(&mut self) {
        let worked = self.since.elapsed();
        if worked >= SLICE {
            std::thread::sleep(worked.min(REST_MAX));
            self.since = Instant::now();
        }
    }

    /// Whether the slice is over (the caller lets go of its locks and rests).
    pub fn slice_over(&self) -> bool {
        self.since.elapsed() >= SLICE
    }
}

impl Default for Pacer {
    fn default() -> Pacer {
        Pacer::new()
    }
}

/// Jobs waiting for [`later`] at most; more are dropped. Lines of the market log come up to 30 a
/// second on a market tour, while a picture of a whole window may take a second to pack; the
/// pictures are few (each kind is counted where it is made).
const LATER_WAITING: usize = 64;

type Job = Box<dyn FnOnce() + Send>;

/// Hands `job` to the one thread for the tracker's side work: pictures and logs written for the
/// diagnosis, reports made of a whole picture. One job after the other, [`background`], each
/// followed by a rest as long as it took (at most `REST_MAX`). Up to 1.3.292 each of them got a
/// thread of its own at the tracker's priority: three reports of a whole picture at once ten
/// minutes after the start (characters without EXP for 600 s), pictures of stores, names and the
/// Basic Information, the market log, each on another processor (28.10.2026, the PC went off ten
/// minutes after the start; the user: "alles drosseln"). False when `LATER_WAITING` jobs wait
/// already: then the job is dropped (nothing of it a player sees).
pub fn later(job: impl FnOnce() + Send + 'static) -> bool {
    static QUEUE: OnceLock<Option<SyncSender<Job>>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Job>(LATER_WAITING);
        std::thread::Builder::new()
            .name("nebenarbeit".into())
            .spawn(move || {
                let _below = background();
                for job in rx {
                    let t = Instant::now();
                    // A job that panics (in fehler.txt by the panic hook) takes no other one along.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                    std::thread::sleep(t.elapsed().min(REST_MAX));
                }
            })
            .ok()
            .map(|_| tx)
    });
    queue.as_ref().is_some_and(|tx| tx.try_send(Box::new(job)).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_processor() {
        assert_eq!(last_processor(0xFFFF), 0x8000);
        assert_eq!(last_processor(0xFF), 0x80);
        assert_eq!(last_processor(0x3), 0x2);
        assert_eq!(last_processor(0x1), 0x1);
        assert_eq!(last_processor(0), 0);
        // Processors not in a row (another program's affinity): the highest of them.
        assert_eq!(last_processor(0b0010_1010_1010_1010), 0b0010_0000_0000_0000);
    }

    #[test]
    fn a_job_rests_as_long_as_it_worked() {
        let mut p = Pacer::new();
        std::thread::sleep(SLICE + Duration::from_millis(5));
        assert!(p.slice_over());
        let t = Instant::now();
        p.rest();
        assert!(t.elapsed() >= SLICE, "rested {:?}", t.elapsed());
        assert!(!p.slice_over());
        let t = Instant::now();
        p.rest();
        assert!(t.elapsed() < SLICE, "no rest right after one");
    }

    #[cfg(windows)]
    #[test]
    fn below_normal_a_job_keeps_up_with_the_rest_of_its_process() {
        use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, GetPriorityClass, GetThreadPriority, BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, THREAD_PRIORITY_LOWEST};
        let (class, before) = unsafe { (GetPriorityClass(GetCurrentProcess()), GetThreadPriority(GetCurrentThread())) };
        let below = background();
        let during = unsafe { GetThreadPriority(GetCurrentThread()) };
        drop(below);
        if class == IDLE_PRIORITY_CLASS.0 || class == BELOW_NORMAL_PRIORITY_CLASS.0 {
            assert_eq!(during, before, "a process below normal (a release's tests) keeps the priority");
        } else {
            assert_eq!(during, THREAD_PRIORITY_LOWEST.0);
        }
        assert_eq!(unsafe { GetThreadPriority(GetCurrentThread()) }, before, "as before once the guard went");
    }

    #[test]
    fn side_work_runs_one_job_after_the_other_and_outlives_a_panic() {
        let (tx, rx) = std::sync::mpsc::channel();
        let first = tx.clone();
        assert!(later(move || {
            std::thread::sleep(Duration::from_millis(30));
            let _ = first.send(0);
        }));
        assert!(later(|| panic!("a job that fails")));
        for i in 1..3 {
            let tx = tx.clone();
            assert!(later(move || {
                let _ = tx.send(i);
            }));
        }
        let got: Vec<i32> = (0..3).map(|_| rx.recv_timeout(Duration::from_secs(20)).expect("a job of the side work")).collect();
        assert_eq!(got, vec![0, 1, 2]);
    }
}
