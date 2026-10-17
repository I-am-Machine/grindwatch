use grindwatch::imageops::Rgba;
use grindwatch::mobbars::Pixels;
#[cfg(windows)]
use std::collections::HashSet;
#[cfg(windows)]
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};

/// The test run of the program (`--testlauf`): the game windows are pictures from the folder in
/// `GRINDWATCH_FAKE_WINDOWS` (one subfolder per window, its PNGs one after another, each
/// `GRINDWATCH_FAKE_SECS` seconds), never the windows on this PC.
#[cfg_attr(not(windows), allow(dead_code))]
static FAKE: AtomicBool = AtomicBool::new(false);

/// Switches the grabbers made from now on to the pictures of `GRINDWATCH_FAKE_WINDOWS`.
pub fn use_pictures() {
    FAKE.store(true, Ordering::SeqCst);
}

/// Whether this run is the test run on pictures (`use_pictures`).
pub fn pictures() -> bool {
    FAKE.load(Ordering::SeqCst)
}

#[derive(Clone, Debug)]
pub struct GameWin {
    pub id: isize,
    pub w: u32,
    pub h: u32,
    pub minimized: bool,
}

pub struct Grabber {
    /// One capture for the whole app: every thread's grabber shares its sessions.
    #[cfg(windows)]
    wgc: Option<Arc<Mutex<grindwatch::win::wgc::Wgc>>>,
    #[cfg(windows)]
    wins: Vec<grindwatch::win::capture::GameWindow>,
    /// Why there is no background capture at all (old Windows, no Direct3D 11).
    #[cfg(windows)]
    unavailable: Option<String>,
    /// Windows whose last read came from the visible screen instead of the window capture: their
    /// pixels show whatever lies in front of the game there.
    #[cfg(windows)]
    from_screen: HashSet<isize>,
    /// Windows read from the visible screen at least once this run (`from_screen` forgets it at
    /// the next read through the window capture). A picture of them may show another program,
    /// so none goes to the market server.
    #[cfg(windows)]
    screen_ever: HashSet<isize>,
    /// The pictures standing in for the game windows (`use_pictures`; on Linux whenever
    /// `GRINDWATCH_FAKE_WINDOWS` is set).
    fake: Option<fake::Fake>,
}

/// How the game windows are captured.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CaptureInfo {
    /// Why game windows can only be read from the visible screen, if so.
    pub problem: Option<String>,
    /// Windows draws its yellow border around every captured game window (Windows 10).
    pub border: bool,
}

impl Grabber {
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            if FAKE.load(Ordering::SeqCst) {
                return Self::pictures();
            }
            let wgc = if grindwatch::win::wgc::Wgc::supported() {
                grindwatch::win::wgc::Wgc::new()
            } else {
                Err("Windows meldet, dass es hier keine Fensteraufnahme anbietet".into())
            };
            let unavailable = wgc.as_ref().err().cloned();
            Self { wgc: wgc.ok().map(|w| Arc::new(Mutex::new(w))), wins: Vec::new(), unavailable, from_screen: HashSet::new(), screen_ever: HashSet::new(), fake: None }
        }
        #[cfg(not(windows))]
        {
            Self { fake: fake::Fake::from_env() }
        }
    }

    /// A grabber of the test run's pictures only: no window capture is made, no window of this PC
    /// is looked at.
    #[cfg(windows)]
    fn pictures() -> Self {
        Self { wgc: None, wins: Vec::new(), unavailable: None, from_screen: HashSet::new(), screen_ever: HashSet::new(), fake: Some(fake::Fake::from_env().unwrap_or_else(fake::Fake::none)) }
    }

    /// A grabber for another thread that uses the same capture sessions.
    pub fn share(&self) -> Grabber {
        #[cfg(windows)]
        {
            if self.fake.is_some() {
                return Self::pictures();
            }
            Self { wgc: self.wgc.clone(), wins: Vec::new(), unavailable: self.unavailable.clone(), from_screen: HashSet::new(), screen_ever: HashSet::new(), fake: None }
        }
        #[cfg(not(windows))]
        {
            Self { fake: fake::Fake::from_env() }
        }
    }

    pub fn capture_info(&self) -> CaptureInfo {
        #[cfg(windows)]
        {
            match self.wgc.as_ref() {
                Some(w) => {
                    let w = w.lock().unwrap();
                    CaptureInfo { problem: w.failed.values().next().cloned(), border: !w.border_removable }
                }
                None => CaptureInfo { problem: self.unavailable.clone(), border: false },
            }
        }
        #[cfg(not(windows))]
        {
            CaptureInfo::default()
        }
    }

    pub fn windows(&mut self) -> Vec<GameWin> {
        #[cfg(windows)]
        {
            if let Some(f) = &self.fake {
                return f.windows();
            }
            self.wins = grindwatch::win::capture::find_game_windows();
            let alive: HashSet<isize> = self.wins.iter().map(|g| g.hwnd).collect();
            self.from_screen.retain(|id| alive.contains(id));
            self.screen_ever.retain(|id| alive.contains(id));
            if let Some(w) = self.wgc.as_ref() {
                w.lock().unwrap().retain(&self.wins.iter().map(|g| g.hwnd).collect::<Vec<_>>());
            }
            self.wins.iter().map(|g| GameWin { id: g.hwnd, w: g.w, h: g.h, minimized: g.minimized }).collect()
        }
        #[cfg(not(windows))]
        {
            self.fake.as_ref().map_or(Vec::new(), |f| f.windows())
        }
    }

    /// Measures the frame rate of the game windows (`fpswatch`), or stops measuring it.
    pub fn set_measure(&self, on: bool) {
        #[cfg(windows)]
        if let Some(w) = self.wgc.as_ref() {
            w.lock().unwrap().set_measure(on);
        }
        #[cfg(not(windows))]
        let _ = on;
    }

    /// The times of the pictures every captured game window showed since the last call.
    pub fn frame_times(&mut self) -> Vec<grindwatch::fps::FrameTimes> {
        #[cfg(windows)]
        {
            self.wgc.as_ref().map_or(Vec::new(), |w| w.lock().unwrap().take_frame_times())
        }
        #[cfg(not(windows))]
        {
            Vec::new()
        }
    }

    /// How much of each game window no other window covers (0..1).
    pub fn visible_shares(&self, ids: &[isize]) -> Vec<(isize, f32)> {
        #[cfg(windows)]
        {
            if self.fake.is_some() {
                return ids.iter().map(|id| (*id, 1.0)).collect();
            }
            grindwatch::win::capture::visible_shares(ids)
        }
        #[cfg(not(windows))]
        {
            ids.iter().map(|id| (*id, 1.0)).collect()
        }
    }

    pub fn grab(&mut self, id: isize, x: i32, y: i32, w: u32, h: u32) -> Option<Rgba> {
        #[cfg(windows)]
        {
            if let Some(f) = self.fake.as_mut() {
                return f.grab(id, x, y, w, h);
            }
            if let Some(wgc) = self.wgc.as_ref() {
                match wgc.lock().unwrap().grab_client(id, x, y, w, h) {
                    Ok(img) => {
                        self.from_screen.remove(&id);
                        return img;
                    }
                    Err(_) => {}
                }
            }
            let g = self.wins.iter().find(|g| g.hwnd == id)?;
            if g.minimized {
                return None;
            }
            let (gx, gy) = (g.x, g.y);
            self.mark_screen(id);
            grindwatch::win::capture::capture(gx + x, gy + y, w, h).ok()
        }
        #[cfg(not(windows))]
        {
            self.fake.as_mut()?.grab(id, x, y, w, h)
        }
    }

    /// Whether the part `(x, y, w, h)` of the client area last read from window `id` shows
    /// another window instead of the game: it was read from the visible screen (no window
    /// capture for it), and something lies in front of the game there. The window capture sees
    /// the game behind other windows too.
    pub fn foreign(&self, id: isize, x: i32, y: i32, w: u32, h: u32) -> bool {
        #[cfg(windows)]
        {
            if self.fake.is_some() || !self.from_screen.contains(&id) {
                return false;
            }
            let Some(at) = grindwatch::win::capture::client_area(id) else { return false };
            grindwatch::win::capture::area_shows_other(id, (at.x + x, at.y + y, w.min(at.w), h.min(at.h)))
        }
        #[cfg(not(windows))]
        {
            let _ = (id, x, y, w, h);
            false
        }
    }

    /// Whether window `id` was read from the visible screen at any time this run, not only
    /// through the window capture: then no picture of it leaves this PC, whether or not
    /// something lay in front just then.
    pub fn screen_read(&self, id: isize) -> bool {
        #[cfg(windows)]
        {
            self.screen_ever.contains(&id)
        }
        #[cfg(not(windows))]
        {
            let _ = id;
            false
        }
    }

    #[cfg(windows)]
    fn mark_screen(&mut self, id: isize) {
        self.from_screen.insert(id);
        self.screen_ever.insert(id);
    }
}

impl Grabber {
    /// Hands a part of the client area to `f` as pixels. The capture is shared by every thread
    /// (one lock): under it the part is only copied, `f` runs after. Until 1.3.140 `f` ran under
    /// the lock, the kill watch's bar search on a thread of the lowest priority: with the PC busy
    /// it held the lock up to 8 s, and the engine waited (17.10.2026 13:00:36, 12.6 s without a
    /// look at any client; six item windows opened on the market meanwhile were never read).
    pub fn with_region<R>(&mut self, id: isize, x: i32, y: i32, w: u32, h: u32, f: impl FnOnce(Pixels) -> R) -> Option<R> {
        #[cfg(windows)]
        {
            if let Some(fake) = self.fake.as_mut() {
                let img = fake.grab(id, x, y, w, h)?;
                return Some(f(Pixels::packed(&img.data, img.w, img.h, false)));
            }
            let g = self.wins.iter().find(|g| g.hwnd == id)?.clone();
            if g.minimized {
                return None;
            }
            if let Some(wgc) = self.wgc.as_ref() {
                let r = wgc.lock().unwrap().with_region(id, x, y, w, h, |data, w, h, pitch| {
                    let row = w as usize * 4;
                    let mut copy = Vec::with_capacity(row * h as usize);
                    for y in 0..h as usize {
                        copy.extend_from_slice(&data[y * pitch..y * pitch + row]);
                    }
                    (copy, w, h)
                });
                match r {
                    Ok(r) => {
                        self.from_screen.remove(&id);
                        return r.map(|(copy, w, h)| f(Pixels::packed(&copy, w, h, true)));
                    }
                    Err(_) => {
                        self.mark_screen(id);
                        let img = grindwatch::win::capture::capture(g.x + x, g.y + y, w.min(g.w), h.min(g.h)).ok()?;
                        return Some(f(Pixels::packed(&img.data, img.w, img.h, false)));
                    }
                }
            }
            self.mark_screen(id);
            let img = grindwatch::win::capture::capture(g.x + x, g.y + y, w.min(g.w), h.min(g.h)).ok()?;
            Some(f(Pixels::packed(&img.data, img.w, img.h, false)))
        }
        #[cfg(not(windows))]
        {
            let img = self.fake.as_mut()?.grab(id, x, y, w, h)?;
            Some(f(Pixels::packed(&img.data, img.w, img.h, false)))
        }
    }
}

mod fake {
    use super::GameWin;
    use grindwatch::imageops::{load_png_rgba, Rgba};
    use std::path::PathBuf;
    use std::time::Instant;

    pub struct Fake {
        dirs: Vec<Vec<PathBuf>>,
        /// Client size of each window: the size of its first frame.
        sizes: Vec<(u32, u32)>,
        secs: f64,
        /// When the first picture was asked for: the pictures go on from then, not from the start
        /// of the program, which takes a few seconds before it looks at a window at all.
        t0: Option<Instant>,
        /// `GRINDWATCH_FAKE_LOOKS`: each picture stays for this many looks instead of `secs`
        /// seconds, so a replay goes in step with the program however busy the PC is (the battle
        /// log is learnt over the first reads, in seconds that grow with the load); and the looks
        /// so far per window. A look is a read of a part of the window holding the point in
        /// `GRINDWATCH_FAKE_LOOK_AT` ("x,y"; the battle log's reads), else a read of the whole
        /// window.
        looks: Option<u32>,
        look_at: Option<(i32, i32)>,
        seen: Vec<u32>,
        cache: Vec<Option<(usize, Rgba)>>,
    }

    /// Width and height from a PNG header, without decoding the picture.
    fn png_size(path: &PathBuf) -> Option<(u32, u32)> {
        let reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?)).read_info().ok()?;
        Some((reader.info().width, reader.info().height))
    }

    impl Fake {
        pub fn from_env() -> Option<Self> {
            let root = PathBuf::from(std::env::var("GRINDWATCH_FAKE_WINDOWS").ok()?);
            let mut subs: Vec<PathBuf> = std::fs::read_dir(&root).ok()?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect();
            subs.sort();
            let dirs: Vec<Vec<PathBuf>> = subs
                .iter()
                .map(|d| {
                    let mut v: Vec<PathBuf> = std::fs::read_dir(d)
                        .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().map_or(false, |x| x == "png")).collect())
                        .unwrap_or_default();
                    v.sort();
                    v
                })
                .filter(|v| !v.is_empty())
                .collect();
            let secs = std::env::var("GRINDWATCH_FAKE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
            let sizes = dirs.iter().map(|frames| png_size(&frames[0]).unwrap_or((0, 0))).collect();
            let looks = std::env::var("GRINDWATCH_FAKE_LOOKS").ok().and_then(|s| s.parse().ok()).filter(|n: &u32| *n > 0);
            let look_at = std::env::var("GRINDWATCH_FAKE_LOOK_AT").ok().and_then(|s| {
                let (x, y) = s.split_once(',')?;
                Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
            });
            let n = dirs.len();
            Some(Self { dirs, sizes, secs, t0: None, looks, look_at, seen: vec![0; n], cache: vec![None; n] })
        }

        /// No windows at all (the folder is missing).
        pub fn none() -> Self {
            Self { dirs: Vec::new(), sizes: Vec::new(), secs: 1.0, t0: None, looks: None, look_at: None, seen: Vec::new(), cache: Vec::new() }
        }

        pub fn windows(&self) -> Vec<GameWin> {
            self.sizes.iter().enumerate().map(|(i, &(w, h))| GameWin { id: i as isize + 1, w, h, minimized: false }).collect()
        }

        pub fn grab(&mut self, id: isize, x: i32, y: i32, w: u32, h: u32) -> Option<Rgba> {
            let i = (id - 1) as usize;
            let frames = self.dirs.get(i)?;
            let t0 = *self.t0.get_or_insert_with(Instant::now);
            let idx = match self.looks {
                Some(per) => {
                    let idx = (self.seen[i] / per) as usize;
                    let whole = (x, y) == (0, 0) && (w, h) == self.sizes[i];
                    let look = match self.look_at {
                        Some((px, py)) => !whole && (x..x + w as i32).contains(&px) && (y..y + h as i32).contains(&py),
                        None => whole,
                    };
                    if look {
                        self.seen[i] += 1;
                        // Every window's last picture looked at as often as the others: the test
                        // has seen it all (`testlauf-bilder-gezeigt` in the data folder).
                        if self.dirs.iter().zip(&self.seen).all(|(d, n)| *n >= d.len() as u32 * per) {
                            let _ = std::fs::write(grindwatch::config::data_dir().join("testlauf-bilder-gezeigt"), b"");
                        }
                    }
                    idx
                }
                None => (t0.elapsed().as_secs_f64() / self.secs) as usize,
            }
            .min(frames.len() - 1);
            let fresh = !matches!(&self.cache[i], Some((c, _)) if *c == idx);
            if fresh {
                self.cache[i] = Some((idx, load_png_rgba(&frames[idx]).ok()?));
            }
            Some(self.cache[i].as_ref()?.1.crop(x, y, w, h))
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A read from the visible screen (no window capture) marks the window for the rest of the
    /// run: no picture of it leaves the PC, even after reads through the window capture again.
    #[test]
    fn a_read_from_the_screen_marks_the_window_for_good() {
        let win = grindwatch::win::capture::GameWindow { hwnd: 4242, title: "Ragnarok".into(), x: 0, y: 0, w: 32, h: 32, minimized: false };
        let mut g = Grabber { wgc: None, wins: vec![win], unavailable: None, from_screen: HashSet::new(), screen_ever: HashSet::new(), fake: None };
        assert!(!g.screen_read(4242));
        assert!(g.grab(4242, 0, 0, 8, 8).is_some(), "the screen is readable");
        assert!(g.screen_read(4242) && g.from_screen.contains(&4242));
        // What a read through the window capture does: the last read no longer came from the
        // screen, the mark stays.
        g.from_screen.remove(&4242);
        assert!(g.screen_read(4242));
        assert!(!g.screen_read(7), "another window was never read from the screen");
    }
}
