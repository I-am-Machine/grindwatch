use grindwatch::imageops::{load_png_rgba, Rgba};
use grindwatch::Ocr;
use grindwatch::{tr, trf};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Instant;

pub struct OcrHandle {
    pub engine: Box<dyn Ocr>,
    pub info: String,
    pub max_dim: u32,
}

struct FakeScreen {
    frames: Vec<PathBuf>,
    secs_per_frame: f64,
    started: Instant,
    cache: Mutex<Option<(usize, Rgba)>>,
}

#[cfg(windows)]
fn fake_screen() -> Option<&'static FakeScreen> {
    None
}

#[cfg(not(windows))]
fn fake_screen() -> Option<&'static FakeScreen> {
    static FAKE: OnceLock<Option<FakeScreen>> = OnceLock::new();
    FAKE.get_or_init(|| {
        let p = PathBuf::from(std::env::var("GRINDWATCH_FAKE_SCREEN").ok()?);
        let frames = if p.is_dir() {
            let mut v: Vec<PathBuf> = std::fs::read_dir(&p)
                .ok()?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().map_or(false, |x| x == "png"))
                .collect();
            v.sort();
            v
        } else {
            vec![p]
        };
        let secs_per_frame = std::env::var("GRINDWATCH_FAKE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
        Some(FakeScreen { frames, secs_per_frame, started: Instant::now(), cache: Mutex::new(None) })
    })
    .as_ref()
}

fn fake_frame(f: &FakeScreen) -> Result<Rgba, String> {
    let idx = ((f.started.elapsed().as_secs_f64() / f.secs_per_frame) as usize).min(f.frames.len().saturating_sub(1));
    let mut c = f.cache.lock().unwrap();
    if let Some((i, img)) = c.as_ref() {
        if *i == idx {
            return Ok(img.clone());
        }
    }
    let img = load_png_rgba(&f.frames[idx])?;
    *c = Some((idx, img.clone()));
    Ok(img)
}

pub fn virtual_screen() -> (i32, i32, u32, u32) {
    if let Some(f) = fake_screen() {
        if let Ok(img) = fake_frame(f) {
            return (0, 0, img.w, img.h);
        }
    }
    #[cfg(windows)]
    {
        grindwatch::win::capture::virtual_screen()
    }
    #[cfg(not(windows))]
    {
        (0, 0, 1280, 720)
    }
}

pub fn capture(x: i32, y: i32, w: u32, h: u32) -> Result<Rgba, String> {
    if let Some(f) = fake_screen() {
        return Ok(fake_frame(f)?.crop(x, y, w, h));
    }
    #[cfg(windows)]
    {
        grindwatch::win::capture::capture(x, y, w, h)
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y, w, h);
        Err("Bildschirmaufnahme gibt es nur unter Windows".into())
    }
}

/// A game window's client area on the desktop, in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientArea {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub minimized: bool,
}

/// The window in front, if any (only asks the window manager). Among the test windows of
/// `GRINDWATCH_FAKE_WINDOWS`, the one `GRINDWATCH_FAKE_FRONT` names (its number, 1..=n): the
/// player's window, where he sets up his own shop, is in front, and is read so often.
pub fn foreground() -> Option<isize> {
    static FAKE_FRONT: OnceLock<Option<isize>> = OnceLock::new();
    let fake = *FAKE_FRONT.get_or_init(|| {
        std::env::var_os("GRINDWATCH_FAKE_WINDOWS").filter(|v| !v.is_empty())?;
        std::env::var("GRINDWATCH_FAKE_FRONT").ok()?.trim().parse().ok()
    });
    if fake.is_some() {
        return fake;
    }
    #[cfg(windows)]
    {
        grindwatch::win::capture::foreground()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Whether Windows counts the game window as not responding (see
/// `grindwatch::win::capture::not_responding`). The test windows always respond.
pub fn not_responding(id: isize) -> bool {
    #[cfg(windows)]
    {
        grindwatch::win::capture::not_responding(id)
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        false
    }
}

/// The game window's process id and start (see `grindwatch::win::capture::window_process`).
/// Without Windows nothing is known.
pub fn window_process(id: isize) -> Option<(u32, u64)> {
    #[cfg(windows)]
    {
        grindwatch::win::capture::window_process(id)
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        None
    }
}

/// Seconds since the player's last key press or mouse move (see
/// `grindwatch::win::capture::input_idle_secs`). Without Windows nothing is known.
pub fn input_idle_secs() -> Option<f64> {
    #[cfg(windows)]
    {
        grindwatch::win::capture::input_idle_secs()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Where the client area of a game window (`GameWin::id`) lies right now; `None` once it is gone.
/// Only reads the window's position (see `grindwatch::win::capture::client_area`). Without Windows,
/// the test windows of `GRINDWATCH_FAKE_WINDOWS` are laid out on a grid, see `fake_area`.
pub fn client_area(id: isize) -> Option<ClientArea> {
    #[cfg(windows)]
    {
        grindwatch::win::capture::client_area(id).map(|a| ClientArea { x: a.x, y: a.y, w: a.w, h: a.h, minimized: a.minimized })
    }
    #[cfg(not(windows))]
    {
        fake_area(id)
    }
}

/// Whether something else is in front of the game window in this screen area `(x, y, w, h)`
/// (see `grindwatch::win::capture::area_covered`). Read-only. The test windows are never covered.
pub fn area_covered(id: isize, area: (i32, i32, u32, u32)) -> bool {
    #[cfg(windows)]
    {
        grindwatch::win::capture::area_covered(id, area)
    }
    #[cfg(not(windows))]
    {
        let _ = (id, area);
        false
    }
}

/// The test windows (ids 1..=n, one per folder in `GRINDWATCH_FAKE_WINDOWS`) tiled on a grid over
/// a desktop of `GRINDWATCH_FAKE_DESKTOP` ("1600x1000" by default), each below a 24 px title bar.
/// `GRINDWATCH_FAKE_DRIFT` (pixels) moves them to and fro, to see the overlays follow.
#[cfg(not(windows))]
fn fake_area(id: isize) -> Option<ClientArea> {
    static SETUP: OnceLock<Option<(usize, (u32, u32), f64, Instant)>> = OnceLock::new();
    let &(n, (dw, dh), drift, t0) = SETUP
        .get_or_init(|| {
            let root = PathBuf::from(std::env::var("GRINDWATCH_FAKE_WINDOWS").ok()?);
            let n = std::fs::read_dir(root).ok()?.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).count();
            let desk = std::env::var("GRINDWATCH_FAKE_DESKTOP").ok().and_then(|s| {
                let (w, h) = s.split_once('x')?;
                Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
            });
            let drift = std::env::var("GRINDWATCH_FAKE_DRIFT").ok().and_then(|s| s.parse().ok()).unwrap_or(0.0);
            Some((n, desk.unwrap_or((1600, 1000)), drift, Instant::now()))
        })
        .as_ref()?;
    let i = usize::try_from(id - 1).ok().filter(|&i| i < n)?;
    let cols = (n as f64).sqrt().ceil().max(1.0) as usize;
    let rows = n.div_ceil(cols);
    let (cw, ch) = (dw / cols as u32, dh / rows as u32);
    let shift = (drift * (t0.elapsed().as_secs_f64() * std::f64::consts::TAU / 8.0).sin()) as i32;
    let (x, y) = ((i % cols) as i32 * cw as i32 + 4 + shift, (i / cols) as i32 * ch as i32 + 4 + 24);
    Some(ClientArea { x, y, w: cw.saturating_sub(8), h: ch.saturating_sub(32), minimized: false })
}

pub fn ocr_thread_init() {
    #[cfg(windows)]
    grindwatch::win::ocr::init_thread();
}

#[cfg(windows)]
pub fn make_ocr(lang: &str) -> Result<OcrHandle, String> {
    let o = grindwatch::win::ocr::WinOcr::new(lang)?;
    let info = format!("Windows-OCR ({})", o.language);
    let max_dim = o.max_dim;
    Ok(OcrHandle { engine: Box::new(o), info, max_dim })
}

#[cfg(not(windows))]
pub fn make_ocr(_lang: &str) -> Result<OcrHandle, String> {
    struct Tess;
    impl Ocr for Tess {
        fn recognize_lines(&mut self, img: &grindwatch::imageops::Gray) -> Result<Vec<grindwatch::TextLine>, String> {
            use std::collections::BTreeMap;
            let p = std::env::temp_dir().join(format!("grindwatch_ocr_{}_{:?}.png", std::process::id(), std::thread::current().id()));
            grindwatch::imageops::save_png_gray(&p, img)?;
            let psm = if img.h > 500 { "11" } else { "6" };
            let out = std::process::Command::new("tesseract")
                .arg(&p)
                .arg("stdout")
                .args(["--psm", psm, "-l", "eng", "tsv"])
                .output()
                .map_err(|e| format!("tesseract: {}", e))?;
            let txt = String::from_utf8_lossy(&out.stdout);
            let mut lines: BTreeMap<(i64, i64, i64), (Vec<String>, f32, f32, f32, f32)> = BTreeMap::new();
            for row in txt.lines().skip(1) {
                let f: Vec<&str> = row.split('\t').collect();
                if f.len() < 12 || f[0] != "5" {
                    continue;
                }
                let word = f[11].trim();
                if word.is_empty() {
                    continue;
                }
                let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
                let key = (n(2) as i64, n(3) as i64, n(4) as i64);
                let (x, y, w, h) = (n(6), n(7), n(8), n(9));
                let e = lines.entry(key).or_insert((Vec::new(), f32::MAX, f32::MAX, f32::MIN, f32::MIN));
                e.0.push(word.to_string());
                e.1 = e.1.min(x);
                e.2 = e.2.min(y);
                e.3 = e.3.max(x + w);
                e.4 = e.4.max(y + h);
            }
            let mut v: Vec<grindwatch::TextLine> = lines
                .into_values()
                .map(|(ws, x0, y0, x1, y1)| grindwatch::TextLine { text: ws.join(" "), x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
                .collect();
            v.sort_by(|a, b| a.y.total_cmp(&b.y));
            Ok(v)
        }
    }
    std::process::Command::new("tesseract").arg("--version").output().map_err(|_| "Keine OCR verfügbar".to_string())?;
    Ok(OcrHandle { engine: Box::new(Tess), info: "Tesseract (Testmodus)".into(), max_dim: 2600 })
}

/// Flashes the tracker's button in the taskbar. (Until 1.3.335 also a Windows beep, which no
/// caller turned on any more: every sound is `grindwatch::sound`'s.)
pub fn alert(_flash: bool) {
    #[cfg(windows)]
    {
        if _flash {
            if let Some(w) = grindwatch::win::shell::own_window() {
                grindwatch::win::shell::flash(w);
            }
        }
    }
}

/// The icon in the notification area (`grindwatch::win::tray`); `wake` asks the window for a frame.
pub fn tray_start(_wake: impl Fn() + Send + Sync + 'static) {
    #[cfg(windows)]
    grindwatch::win::tray::start(_wake);
}

/// The icon is there, so a hidden window can be brought back by the player.
pub fn tray_shown() -> bool {
    #[cfg(windows)]
    {
        grindwatch::win::tray::shown()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The icon (or a second start) asks for the window.
pub fn tray_take_show() -> bool {
    #[cfg(windows)]
    {
        grindwatch::win::tray::take_show()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// "Beenden" at the icon.
pub fn tray_take_quit() -> bool {
    #[cfg(windows)]
    {
        grindwatch::win::tray::take_quit()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn tray_balloon(_title: &str, _text: &str) {
    #[cfg(windows)]
    grindwatch::win::tray::balloon(_title, _text);
}

pub fn tray_remove() {
    #[cfg(windows)]
    grindwatch::win::tray::remove();
}

/// An update or the uninstall closes the window: the tracker ends instead of hiding.
pub fn quit_asked() -> bool {
    #[cfg(windows)]
    {
        grindwatch::win::tray::quit_asked()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The tracker's window is hidden (closed with its "×", only the icon is left).
pub fn window_hidden() -> bool {
    #[cfg(windows)]
    {
        grindwatch::win::shell::own_window().is_some_and(grindwatch::win::shell::hidden)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Brings the tracker's window to the front (after it was shown again from the icon).
pub fn bring_to_front() {
    #[cfg(windows)]
    if let Some(w) = grindwatch::win::shell::own_window() {
        grindwatch::win::shell::to_front(w);
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("grindwatch"))
}

/// The exe in the per-user programs folder (`%LOCALAPPDATA%\Programs\Grindwatch`).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn install_target() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(|l| grindwatch::setup::install_exe(std::path::Path::new(&l)))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Whether the Start-menu entry and the autostart may point to this exe (see `grindwatch::setup`).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_installed() -> bool {
    #[cfg(windows)]
    {
        grindwatch::setup::may_register(&exe_path(), install_target().as_deref())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Started from anywhere but the programs folder, the tracker copies itself there (or finds a
/// newer copy there) and starts that one with the same arguments. True when the installed copy
/// took over and this process should end; false to keep running here (also when copying failed).
pub fn hand_over_to_installed(args: &[String]) -> bool {
    #[cfg(windows)]
    {
        use grindwatch::setup::{self, Plan};
        use grindwatch::win::shell;
        let current = exe_path();
        let Some(target) = install_target() else { return false };
        if setup::same_path(&current, &target) {
            // Left over from an update while the old exe was still running.
            let _ = std::fs::remove_file(setup::old_exe(&target));
            return false;
        }
        let installed = target.is_file().then(|| shell::file_version(&target).unwrap_or((0, 0, 0)));
        let same = installed.is_some() && same_content(&current, &target);
        let version = setup::parse_version(env!("CARGO_PKG_VERSION")).unwrap_or((0, 0, 0));
        let mut args = args.to_vec();
        match setup::plan(&current, Some(&target), version, installed, same) {
            Plan::RunHere => return false,
            Plan::StartInstalled => {}
            Plan::Install { .. } => {
                // A running tracker (the installed one) ends first; the new one then opens in
                // the background like after any update.
                if shell::close_running_instance(std::time::Duration::from_secs(8)) {
                    args.push("--replaced".into());
                }
                if shell::install_copy(&current, &target).is_err() {
                    return false;
                }
            }
        }
        let mut cmd = std::process::Command::new(&target);
        cmd.args(&args);
        if let Some(dir) = target.parent() {
            cmd.current_dir(dir);
        }
        cmd.spawn().is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        false
    }
}

#[cfg(windows)]
fn same_content(a: &std::path::Path, b: &std::path::Path) -> bool {
    let len = |p: &std::path::Path| std::fs::metadata(p).map(|m| m.len()).ok();
    len(a).is_some() && len(a) == len(b) && std::fs::read(a).ok() == std::fs::read(b).ok()
}

/// Takes over from the versions before the rename ("RO EXP Tracker"): closes one still running,
/// moves its data folder to the new one and removes its program files, autostart, Start-menu
/// entry and entry under Apps. Does nothing when none of that is there. Returns a problem worth
/// noting in `fehler.txt`.
pub fn take_over_legacy() -> Option<String> {
    use grindwatch::config::{data_dir, legacy_data_dir};
    use grindwatch::legacy::{self, DataMove};
    let old_data = legacy_data_dir().filter(|p| p.is_dir());
    #[cfg(windows)]
    {
        use grindwatch::win::shell;
        let old_program = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|l| PathBuf::from(l).join("Programs").join(legacy::OLD_DIR_NAME))
            .filter(|p| p.is_dir());
        if old_data.is_none() && old_program.is_none() && !shell::legacy_registered() {
            return None;
        }
        // Still running, the old tracker would hold its files open and go on measuring and
        // sending Telegram messages next to this one.
        shell::close_window_titled(legacy::OLD_APP_NAME, std::time::Duration::from_secs(10));
        shell::remove_legacy_registrations();
        let moved = old_data.map(|old| legacy::move_data_dir(&old, &data_dir()));
        if let Some(dir) = old_program {
            legacy::remove_old_program(&dir);
        }
        match moved {
            Some(DataMove::Failed(e)) => Some(format!("Daten von RO EXP Tracker nicht übernommen: {}", e)),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        match old_data.map(|old| legacy::move_data_dir(&old, &data_dir())) {
            Some(DataMove::Failed(e)) => Some(format!("Daten von RO EXP Tracker nicht übernommen: {}", e)),
            _ => None,
        }
    }
}

/// Removes everything the tracker set up on this PC: autostart, Start-menu entry, the entry in
/// Settings > Apps and the installed exe. Settings and logs in the data folder stay.
pub fn uninstall() -> Vec<String> {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut problems = Vec::new();
    #[cfg(windows)]
    {
        use grindwatch::win::shell;
        shell::close_running_instance(std::time::Duration::from_secs(8));
        if let Err(e) = autostart_set(false) {
            problems.push(e);
        }
        shell::remove_start_menu();
        shell::remove_uninstall_entry();
        grindwatch::win::gameprio::remove_task();
        if let Some(target) = install_target() {
            let running_from_it = grindwatch::setup::same_path(&exe_path(), &target);
            if let Err(e) = shell::remove_installed(&target, running_from_it) {
                problems.push(e);
            }
        }
    }
    problems
}

/// Lists the installed tracker under Settings > Apps.
pub fn uninstall_entry_set() -> Result<(), String> {
    #[cfg(windows)]
    {
        grindwatch::win::shell::set_uninstall_entry(&exe_path(), env!("CARGO_PKG_VERSION"))
    }
    #[cfg(not(windows))]
    {
        Err("Nur unter Windows".into())
    }
}

/// „Spiel-Prio“ on: the helper with administrator rights set up and running (see
/// `grindwatch::win::gameprio`). `ask`: Windows may ask for the rights (the player just turned
/// it on). Off needs no call: the helper reads the switch and ends.
pub fn game_priority_on(ask: bool) {
    #[cfg(windows)]
    grindwatch::win::gameprio::switch_on(ask);
    #[cfg(not(windows))]
    let _ = ask;
}

/// What went wrong with „Spiel-Prio“ last; whether its setup is under way; and true once when a
/// refused or failed setup turned the switch off again.
pub fn game_priority_state() -> (Option<String>, bool, bool) {
    #[cfg(windows)]
    {
        use grindwatch::win::gameprio;
        (gameprio::problem(), gameprio::busy(), gameprio::take_turned_off())
    }
    #[cfg(not(windows))]
    {
        (None, false, false)
    }
}

/// Opens a Windows Settings page (`ms-settings:…`) or a folder.
pub fn open(target: &str) {
    #[cfg(windows)]
    grindwatch::win::shell::open(target);
    #[cfg(not(windows))]
    let _ = target;
}

/// A Windows message box (elsewhere: standard error).
pub fn message_box(title: &str, text: &str, error: bool) {
    #[cfg(windows)]
    grindwatch::win::shell::message_box(title, text, error);
    #[cfg(not(windows))]
    {
        let _ = error;
        eprintln!("{}: {}", title, text);
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn autostart_get() -> Option<String> {
    #[cfg(windows)]
    {
        grindwatch::win::shell::get_autostart()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn autostart_set(enable: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        grindwatch::win::shell::set_autostart(enable, &exe_path())
    }
    #[cfg(not(windows))]
    {
        let _ = enable;
        Err("Autostart gibt es nur unter Windows".into())
    }
}

pub fn autostart_matches() -> bool {
    #[cfg(windows)]
    {
        autostart_get().map_or(false, |v| v == grindwatch::win::shell::autostart_command(&exe_path()))
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn start_menu_set(enable: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        if enable {
            grindwatch::win::shell::ensure_start_menu(&exe_path()).map(|_| ())
        } else {
            grindwatch::win::shell::remove_start_menu();
            Ok(())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = enable;
        Err("Startmenü gibt es nur unter Windows".into())
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn start_menu_exists() -> bool {
    #[cfg(windows)]
    {
        grindwatch::win::shell::shortcut_path().map_or(false, |p| p.exists())
    }
    #[cfg(not(windows))]
    {
        false
    }
}


pub type CheckResult = (String, bool, String);

pub fn selftest(ocr_lang: &str, data_dir: &std::path::Path) -> Vec<CheckResult> {
    use grindwatch::imageops::prepare_for_ocr;
    use grindwatch::parser::{ExpGain, ExpParser, ParserConfig};
    let mut out: Vec<CheckResult> = Vec::new();
    let (vx, vy, vw, vh) = virtual_screen();
    match capture(vx, vy, 64.min(vw), 64.min(vh)) {
        Ok(img) => out.push((tr!("Bildschirm lesen").into(), img.w == 64.min(vw), trf!("Desktop {}×{} lesbar (nur Pixel lesen)", vw, vh))),
        Err(e) => out.push((tr!("Bildschirm lesen").into(), false, e)),
    }
    let parser = ExpParser::new(&ParserConfig::default()).unwrap();
    let ok_parse = parser.parse("You gained 1,234,567 Base EXP and 89,012 Job EXP.") == Some(ExpGain { base: 1_234_567, job: 89_012 });
    out.push((tr!("EXP-Parser").into(), ok_parse, tr!("Beispielzeile korrekt zerlegt").into()));
    ocr_thread_init();
    #[cfg(windows)]
    {
        use grindwatch::win::wgc::Wgc;
        let capture = if Wgc::supported() { Wgc::new() } else { Err(tr!("Windows bietet hier keine Fensteraufnahme an").into()) };
        out.push(match capture {
            Ok(w) if w.border_removable => (tr!("Fensteraufnahme").into(), true, tr!("im Hintergrund, ohne gelben Rahmen").into()),
            Ok(_) => (tr!("Fensteraufnahme").into(), true, tr!("im Hintergrund; Windows zeigt um gelesene Spielfenster einen gelben Rahmen").into()),
            Err(e) => (tr!("Fensteraufnahme").into(), false, trf!("{}: Spielfenster nur lesbar, solange sie sichtbar sind", e)),
        });
    }
    match make_ocr(ocr_lang) {
        Ok(mut h) => {
            out.push((tr!("OCR-Engine").into(), true, h.info.clone()));
            #[cfg(windows)]
            let img = grindwatch::win::textrender::render_lines(
                &[
                    ("Picked up Jellopy x 1", [255, 236, 120]),
                    ("You gained 1,234,567 Base EXP and 89,012 Job EXP.", [255, 255, 255]),
                    ("Experience gained: Base 48,215,300 / Job 31,204,100", [255, 255, 255]),
                ],
                460,
                16,
                12,
            );
            #[cfg(not(windows))]
            let img: Result<Rgba, String> = Err("Testbild nur unter Windows".into());
            match img {
                Ok(img) => {
                    let g = prepare_for_ocr(&img, 3, true, h.max_dim);
                    match h.engine.recognize(&g) {
                        Ok(lines) => {
                            let gains: Vec<ExpGain> = lines.iter().filter_map(|l| parser.parse(l)).collect();
                            let ok = gains.contains(&ExpGain { base: 1_234_567, job: 89_012 })
                                && gains.contains(&ExpGain { base: 48_215_300, job: 31_204_100 });
                            out.push((tr!("OCR-Erkennung").into(), ok, format!("{:?}", lines)));
                        }
                        Err(e) => out.push((tr!("OCR-Erkennung").into(), false, e)),
                    }
                }
                Err(e) => out.push((tr!("OCR-Erkennung").into(), false, e)),
            }
        }
        Err(e) => out.push((tr!("OCR-Engine").into(), false, format!("{} {}", e, grindwatch::ocrlang::missing_steps()))),
    }
    let probe = data_dir.join(".schreibtest");
    let w = std::fs::create_dir_all(data_dir).and_then(|_| std::fs::write(&probe, b"ok"));
    let _ = std::fs::remove_file(&probe);
    out.push((tr!("Einstellungen speichern").into(), w.is_ok(), data_dir.display().to_string()));
    #[cfg(windows)]
    {
        let a = autostart_get();
        out.push((tr!("Autostart").into(), true, a.unwrap_or_else(|| tr!("aus").into())));
        out.push((
            tr!("Startmenü").into(),
            true,
            if start_menu_exists() { tr!("Eintrag vorhanden").into() } else { tr!("kein Eintrag").into() },
        ));
    }
    out
}

/// Runs the whole tracker at normal priority on all processors. Below normal, with its reading
/// threads at the lowest (until 1.3.140), every build or other busy program held it off for
/// seconds, the Windows OCR and the capture threads too, and item windows opened on the market
/// meanwhile were never read (17.10.2026: 16 builds on 16 cores, 12.6 s and 5 s without a look).
/// Above normal (1.3.141 to 1.3.271) it went before the game window in front, the one the player
/// plays in, which runs at normal (the clients in the background put themselves at idle): on
/// 05.11.2026 the mouse and every click lagged in the game with 8 clients and got much better
/// with the tracker at normal. Normal is as high as the client in front, so neither waits for the
/// other, and still above every program at below normal or idle. Builds no longer run on the
/// players' PC (they run on the server since 3.11.2026).
///
/// Started below normal from anywhere but the programs folder it stays there with the processors
/// it got: that is a test run of a build or of the release gate, which run below the game clients
/// on 2 of the 8 cores (`tools/lowprio.rs`). The three test runs of a release gate raised
/// themselves above normal and took the CPU from the game clients, which run at idle in the
/// background (24.10.2026). The installed copy always goes to normal, whoever started it.
pub fn reading_process_priority() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentProcess, GetPriorityClass, GetProcessAffinityMask, SetPriorityClass, SetProcessAffinityMask,
            BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
        };
        let me = GetCurrentProcess();
        let class = GetPriorityClass(me);
        if (class == IDLE_PRIORITY_CLASS.0 || class == BELOW_NORMAL_PRIORITY_CLASS.0) && !is_installed() {
            return;
        }
        let _ = SetPriorityClass(me, NORMAL_PRIORITY_CLASS);
        let (mut mine, mut system) = (0usize, 0usize);
        if GetProcessAffinityMask(me, &mut mine, &mut system).is_ok() && mine != system && system != 0 {
            let _ = SetProcessAffinityMask(me, system);
        }
    }
}


/// CPU time used by this process so far, in 100 ns units.
pub fn process_cpu() -> Option<u64> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u).ok()?;
        let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        Some(t(k) + t(u))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// (busy, total) CPU time of the whole PC so far, in 100 ns units summed over all cores.
pub fn system_cpu() -> Option<(u64, u64)> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::GetSystemTimes;
        let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)).ok()?;
        let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        // Kernel time includes the idle time.
        Some((t(k) + t(u) - t(i), t(k) + t(u)))
    }
    #[cfg(not(windows))]
    {
        None
    }
}
