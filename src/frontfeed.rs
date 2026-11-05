//! Pictures of the game window the player shops in, taken by a thread of their own ten times a
//! second, for the market reading (`Engine::market_front`). The engine looks at that window five
//! times a second at most, and only when its tick leaves it time: a full scan of another client,
//! an OCR that takes long, a busy PC, and an item window opened for a moment was never seen
//! (17.10.2026: of six Guard's Boots windows the player opened in 25 s, not one was read).
//! Here every picture in which the windows in it changed (one opened, closed, moved, or shows
//! another item: its title bar) waits in a queue until the engine has read it; pictures that
//! change only inside the windows (the mouse pointer, a scrolled list) replace the last one of
//! the same windows, so the queue holds what was seen, not every frame.

use crate::grabber::Grabber;
use grindwatch::imageops::Rgba;
use grindwatch::market_ocr::find_panels;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often the picture is taken while a store or the Shop Search is open in the window, or one
/// was a short while ago (`FrontFeed::fast`): an item window may be open for a tenth of a second.
const EVERY: Duration = Duration::from_millis(100);
/// ... and otherwise, in a town with no store open: enough to see the first store of a walk open
/// (it stays open while the player looks), a fifth of the pictures. Up to 1.3.273 ten a second
/// here too: with the player's character in a town, 10 whole pictures of the game a second came
/// off the graphics card for nothing but waiting for a store.
const CALM: Duration = Duration::from_millis(500);
/// Pictures waiting at most (a full picture of 1920 x 1440 is 11 MB). The engine reads them
/// within a tick; when it cannot keep up, the oldest go and are counted.
pub const QUEUE: usize = 30;

/// What the engine and the thread share.
#[derive(Default)]
pub struct FrontFeed {
    /// The game window to take pictures of: the one in front while the market may be read in it
    /// (set by the engine), else none.
    pub target: Option<isize>,
    /// A store or the Shop Search is open in it, or was a short while ago (set by the engine):
    /// pictures every `EVERY`, else every `CALM`.
    pub fast: bool,
    /// Pictures not read yet, oldest first: window, when taken, the windows in it, the picture.
    pub frames: VecDeque<Shot>,
    /// Pictures that found the queue full since the engine last asked.
    pub dropped: u32,
}

pub struct Shot {
    pub id: isize,
    pub taken: Instant,
    windows: Vec<(u32, u32, u32, u32, u64)>,
    pub frame: Rgba,
}

/// The windows in a picture: each light panel's place and the fingerprint of its title bar (an
/// item window shows the item's name there), largest first as `find_panels` gives them.
fn windows_of(frame: &Rgba) -> Vec<(u32, u32, u32, u32, u64)> {
    find_panels(frame)
        .into_iter()
        .map(|p| {
            let r = p.rect;
            let title = p.title.map_or(0, |top| frame.crop(r.x as i32, top as i32, r.w, 18.min(r.h)).fingerprint());
            (r.x, r.y, r.w, r.h, title)
        })
        .collect()
}

/// A sparse fingerprint of the whole picture: whether anything changed at all.
fn look(frame: &Rgba) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for y in (0..frame.h).step_by(8) {
        for x in (0..frame.w).step_by(8) {
            let p = frame.px(x, y);
            h = (h ^ u32::from_le_bytes([p[0], p[1], p[2], 0]) as u64).wrapping_mul(0x100000001b3);
        }
    }
    h
}

impl FrontFeed {
    /// Takes a picture into the queue unless it is the last one again; one of the same windows
    /// as the last waiting one takes its place.
    fn offer(&mut self, shot: Shot) {
        if let Some(last) = self.frames.back_mut().filter(|l| l.id == shot.id && l.windows == shot.windows) {
            *last = shot;
            return;
        }
        if self.frames.len() >= QUEUE {
            self.frames.pop_front();
            self.dropped += 1;
        }
        self.frames.push_back(shot);
    }
}

pub fn spawn(feed: Arc<Mutex<FrontFeed>>, grabber: Grabber, stop: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("grindwatch-markt-bilder".into())
        .spawn(move || run(feed, grabber, stop))
        .expect("Markt-Bilder-Thread");
}

fn run(feed: Arc<Mutex<FrontFeed>>, mut grabber: Grabber, stop: Arc<AtomicBool>) {
    let mut wins = Vec::new();
    let mut next_enum = Instant::now();
    let mut last: Option<(isize, u64)> = None;
    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let (target, fast) = {
            let f = feed.lock().unwrap();
            (f.target, f.fast)
        };
        match target {
            Some(id) => {
                if start >= next_enum || !wins.iter().any(|w: &crate::grabber::GameWin| w.id == id) {
                    wins = grabber.windows();
                    next_enum = start + Duration::from_secs(2);
                }
                let picture = wins.iter().find(|w| w.id == id && !w.minimized).and_then(|w| grabber.grab(id, 0, 0, w.w, w.h));
                // Only pictures of the game itself: one read from the screen may show another
                // program in front (the engine's own looks cover that window then).
                if let Some(frame) = picture.filter(|_| !grabber.screen_read(id)) {
                    let fp = look(&frame);
                    if last != Some((id, fp)) {
                        last = Some((id, fp));
                        let shot = Shot { id, taken: start, windows: windows_of(&frame), frame };
                        feed.lock().unwrap().offer(shot);
                    }
                }
            }
            None => last = None,
        }
        // Calm, the wait is cut short as soon as the engine sees a store open.
        let gap = if fast { EVERY } else { CALM };
        while start.elapsed() < gap && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(EVERY.min(gap.saturating_sub(start.elapsed())));
            if !fast && feed.lock().unwrap().fast {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(id: isize, windows: Vec<(u32, u32, u32, u32, u64)>, ms: u64, t0: Instant) -> Shot {
        Shot { id, taken: t0 + Duration::from_millis(ms), windows, frame: Rgba::new(4, 4) }
    }

    /// A window opened, another item in the same window, closed again: each a picture that
    /// waits; the pointer moving over the same windows only refreshes the last one; a full queue
    /// counts what it lost.
    #[test]
    fn every_change_of_the_windows_waits_to_be_read() {
        let t0 = Instant::now();
        let mut f = FrontFeed::default();
        let store = (0, 128, 576, 480, 1);
        f.offer(shot(1, vec![store], 0, t0));
        f.offer(shot(1, vec![store], 100, t0));
        assert_eq!(f.frames.len(), 1, "the pointer moved");
        assert_eq!(f.frames[0].taken, t0 + Duration::from_millis(100), "the newest look of the same windows");
        f.offer(shot(1, vec![store, (912, 128, 464, 464, 7)], 200, t0));
        f.offer(shot(1, vec![store, (912, 128, 464, 464, 8)], 300, t0));
        f.offer(shot(1, vec![store], 400, t0));
        assert_eq!(f.frames.len(), 4, "item window A, item window B, closed");
        for k in 0..QUEUE as u64 {
            f.offer(shot(1, vec![store, (900, 100, 400, 400, 100 + k)], 500 + k, t0));
        }
        assert_eq!(f.frames.len(), QUEUE);
        assert_eq!(f.dropped, 4);
    }
}
