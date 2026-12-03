#![cfg_attr(windows, windows_subsystem = "windows")]

mod engine;
mod fpswatch;
mod frontfeed;
mod grabber;
mod killwatch;
mod perf;
mod platform;
mod ui;

use eframe::egui;
use grindwatch::config::{config_path, data_dir, AppConfig};
use grindwatch::trf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const ICON_PNG: &[u8] = include_bytes!("../assets/icon_256.png");

fn selftest_cli(cfg: &AppConfig) -> i32 {
    let res = platform::selftest(&cfg.ocr.language, &data_dir());
    let mut out = String::from("Grindwatch – Selbsttest\n");
    let mut all = true;
    for (name, ok, detail) in &res {
        all &= *ok;
        out.push_str(&format!("[{}] {}: {}\n", if *ok { "OK" } else { "FEHLER" }, name, detail));
    }
    print!("{}", out);
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(data_dir().join("selbsttest.txt"), &out);
    if all {
        0
    } else {
        1
    }
}

/// The test run (`--testlauf <seconds>`): engine and market thread without a window, the game
/// windows being the pictures in `GRINDWATCH_FAKE_WINDOWS` (`grabber::use_pictures`), for that
/// many seconds, or until the file `testlauf-ende` appears in the data folder (the test has seen
/// what it waits for); then the end of a real close (rows waiting for the map and the queue saved,
/// as for an update). Only with a data folder of its own (`GRINDWATCH_HOME`) and a market server on
/// this PC: no Telegram, no update, no market server of its own (no Funnel), no single instance,
/// no window of this PC looked at. The tests start it beside the tracker running here
/// (`tests/market_exe.rs`, before every release). Ends with 0, 2 when it may not run, 3 after a
/// program error (`fehler.txt`).
fn testlauf(args: &[String], mut cfg: AppConfig) -> i32 {
    let own_home = std::env::var_os("GRINDWATCH_HOME").is_some_and(|v| !v.is_empty());
    let pictures = std::env::var_os("GRINDWATCH_FAKE_WINDOWS").is_some_and(|v| !v.is_empty());
    cfg.market.server_on = false;
    // Never the common market server: the rows of a test would be offers for everyone.
    let local = grindwatch::market::server_url(&cfg.market, None)
        .and_then(|u| grindwatch::market_net::parse_url(&u))
        .is_some_and(|u| matches!(u.host.as_str(), "127.0.0.1" | "localhost" | "[::1]"));
    if !(own_home && pictures && local) {
        // Not into fehler.txt: without GRINDWATCH_HOME that is the file of the tracker in use.
        eprintln!("--testlauf nur mit GRINDWATCH_HOME, GRINDWATCH_FAKE_WINDOWS und einem Marktserver auf diesem PC (market.server_url)");
        return 2;
    }
    let secs: f64 = args.iter().position(|a| a == "--testlauf").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(60.0);
    grabber::use_pictures();
    grindwatch::market::start(cfg.market.clone(), config_path(), data_dir());
    // Whether the market server asks for the debug data, as the update line hears it in a real
    // run (`grindwatch::debugreq`).
    if let (Some(url), Some(install)) = (grindwatch::market::server_url(&cfg.market, None), grindwatch::market::install_id()) {
        let _ = std::thread::Builder::new().name("fehlersuche".into()).spawn(move || grindwatch::debugreq::listen(url.trim_end_matches('/'), &install));
    }
    let shared = Arc::new(Mutex::new(engine::Shared::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let (done_tx, done) = std::sync::mpsc::channel();
    engine::spawn(shared, cfg, None, || {}, stop.clone(), done_tx);
    let started = std::time::Instant::now();
    let end = data_dir().join("testlauf-ende");
    while started.elapsed().as_secs_f64() < secs && !end.exists() {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    stop.store(true, Ordering::Relaxed);
    grindwatch::market::after_engine(&done, grindwatch::market::ENGINE_FINISH, grindwatch::market::stop);
    if data_dir().join("fehler.txt").exists() {
        3
    } else {
        0
    }
}

/// The market server alone (`--server`), without a window or engine: for the Linux machine that
/// collects the prices for everyone. The settings in its data folder (`GRINDWATCH_HOME`) must
/// have the server on (`market.server_on`, `server_bind`, `server_key`); everything the server
/// keeps lies next to them as it did on the tracker's PC (`markt.sqlite`, `release`,
/// `markt-weitergabe.json`, `fehlersuche.json`, the reports). Runs until SIGTERM or SIGINT (the
/// stop of its systemd service), then ends the market thread as a close does. No Funnel of its
/// own (Tailscale is set up on the machine, see `docs/marktserver.md`), and no version counts as
/// tested here: that takes the window of the tracker on the operator's PC. Ends with 0, 2 when
/// the settings have no server, 1 when it could not open its address.
#[cfg(not(windows))]
fn server_only(cfg: AppConfig) -> i32 {
    static STOP: AtomicBool = AtomicBool::new(false);
    extern "C" fn on_signal(_: libc::c_int) {
        STOP.store(true, Ordering::SeqCst);
    }
    if !cfg.market.server_on {
        eprintln!("--server: in {} ist market.server_on nicht an", config_path().display());
        return 2;
    }
    for sig in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: the handler only stores an atomic, which is safe inside a signal handler.
        unsafe { libc::signal(sig, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    grindwatch::market::start(cfg.market.clone(), config_path(), data_dir());
    // The market thread opens the server as it starts; a moment later its state says so, or why not.
    std::thread::sleep(std::time::Duration::from_secs(1));
    match grindwatch::market::state().map(|s| s.server) {
        Some(grindwatch::market::ServerStatus::Running { addr, stored }) => println!("Marktserver läuft auf {} mit {} Preisen, Daten in {}", addr, stored, data_dir().display()),
        other => {
            eprintln!("--server: kein Marktserver auf {}: {:?}", cfg.market.server_bind.trim(), other);
            grindwatch::market::stop();
            return 1;
        }
    }
    while !STOP.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    println!("Marktserver wird beendet");
    grindwatch::market::stop();
    0
}

#[cfg(windows)]
fn capture_ro(dir: &std::path::Path, count: u32) -> i32 {
    use grindwatch::win::capture::{capture, find_game_windows};
    let _ = std::fs::create_dir_all(dir);
    let mut log = String::new();
    let (vx, vy, vw, vh) = grindwatch::win::capture::virtual_screen();
    log.push_str(&format!("Desktop {} {} {} {}\r\n", vx, vy, vw, vh));
    let wins = find_game_windows();
    log.push_str(&format!("Ragnarok-Fenster: {}\r\n", wins.len()));
    for (i, w) in wins.iter().enumerate() {
        log.push_str(&format!("{}: \"{}\" x={} y={} w={} h={} minimiert={}\r\n", i, w.title, w.x, w.y, w.w, w.h, w.minimized));
    }
    for n in 0..count {
        for (i, w) in wins.iter().enumerate().filter(|(_, w)| !w.minimized) {
            // Read from the visible screen: with another window in front, no picture of it.
            if grindwatch::win::capture::area_shows_other(w.hwnd, (w.x, w.y, w.w, w.h)) {
                log.push_str(&format!("Fenster {} Aufnahme {}: anderes Fenster davor, kein Bild\r\n", i, n));
                continue;
            }
            match capture(w.x, w.y, w.w, w.h) {
                Ok(img) => {
                    let _ = grindwatch::imageops::save_png_rgba(&dir.join(format!("fenster{}_{:02}.png", i, n)), &img);
                }
                Err(e) => log.push_str(&format!("Fenster {} Aufnahme {}: {}\r\n", i, n, e)),
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(1000));
    }
    let _ = std::fs::write(dir.join("fenster.txt"), &log);
    println!("{}", log);
    0
}

fn register(cfg: &AppConfig) -> Vec<String> {
    let mut notes = Vec::new();
    if cfg.start_menu {
        if let Err(e) = platform::start_menu_set(true) {
            notes.push(e);
        }
        if let Err(e) = platform::uninstall_entry_set() {
            notes.push(e);
        }
    }
    if cfg.autostart && !platform::autostart_matches() {
        if let Err(e) = platform::autostart_set(true) {
            notes.push(e);
        }
    }
    notes
}

const WANT_SIZE: (f32, f32) = (520.0, 1000.0);
const MIN_SIZE: (f32, f32) = (340.0, 400.0);

/// Size and position of the window when it opens: fitted into the work area of the main monitor,
/// which may be smaller than the wanted size (laptops, display scaling of 150 % and more).
fn initial_window() -> ((f32, f32), Option<(f32, f32)>) {
    #[cfg(windows)]
    if let Some(work) = grindwatch::win::shell::work_area() {
        // Title bar and borders of a standard window, in points.
        let (size, pos) = grindwatch::setup::initial_window(work, WANT_SIZE, MIN_SIZE, (16.0, 40.0));
        return (size, Some(pos));
    }
    (WANT_SIZE, None)
}

/// Writes the problem to `fehler.txt` in the data folder and returns that path.
fn log_error(msg: &str) -> std::path::PathBuf {
    let path = data_dir().join("fehler.txt");
    let _ = std::fs::create_dir_all(data_dir());
    let line = format!("{}  {}\r\n", chrono::Local::now().format("%d.%m.%Y %H:%M:%S"), msg);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
    path
}

/// The window could not be opened: say why and what helps, in a message box, since a
/// non-programmer would otherwise see nothing at all.
fn window_failed(reason: &str) {
    let path = log_error(&format!("Fenster konnte nicht geöffnet werden: {}", reason));
    platform::message_box(
        "Grindwatch",
        &trf!(
            "Grindwatch konnte sein Fenster nicht öffnen.\n\nGrund: {}\n\n\
             Das Fenster braucht OpenGL 2.0 vom Grafiktreiber. Das fehlt meist, wenn\n\
             - kein passender Grafiktreiber installiert ist: aktuellen Treiber von NVIDIA, AMD oder Intel bzw. über Windows Update installieren,\n\
             - der PC per Remotedesktop bedient wird: den Tracker direkt am PC starten,\n\
             - Windows in einer virtuellen Maschine läuft.\n\n\
             Die Meldung steht auch in:\n{}",
            reason,
            path.display()
        ),
        true,
    );
}

/// Every panic goes to `fehler.txt` (a worker thread's too); the message box comes from `main`.
/// On the PC of the market server the version then counts as not tested and goes out to nobody
/// by itself (`update::note_panic`).
fn log_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        grindwatch::update::note_panic();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        log_error(&format!("Programmfehler (Thread {}): {}", thread, info));
        default(info);
    }));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    #[cfg(windows)]
    let console = {
        grindwatch::win::shell::set_dpi_aware();
        (has("--selftest") || has("--uninstall") || has("--register") || has("--capture-ro")) && grindwatch::win::shell::attach_console()
    };
    #[cfg(not(windows))]
    let console = true;
    log_panics();
    // The helper that keeps the game clients at high priority, and its setup (both with
    // administrator rights, see `win::gameprio`): nothing of the tracker.
    #[cfg(windows)]
    {
        use grindwatch::win::gameprio;
        if has(gameprio::RUN) {
            std::process::exit(gameprio::run_helper());
        }
        if has(gameprio::SETUP) {
            std::process::exit(gameprio::setup());
        }
    }
    // Before anything reads the data folder: a PC that ran the tracker under its former name.
    if !has("--selftest") && !has("--capture-ro") && !has("--testlauf") && !has("--server") {
        if let Some(problem) = platform::take_over_legacy() {
            log_error(&problem);
        }
    }
    let cfg_path = config_path();
    let mut cfg = AppConfig::load(&cfg_path);
    // The language of every text from here on; the test run compares German texts.
    grindwatch::i18n::set_lang(if has("--testlauf") { grindwatch::i18n::Lang::De } else { grindwatch::i18n::resolve(&cfg.ui_language) });
    platform::reading_process_priority();

    if has("--selftest") {
        std::process::exit(selftest_cli(&cfg));
    }
    if has("--testlauf") {
        std::process::exit(testlauf(&args, cfg));
    }
    #[cfg(not(windows))]
    if has("--server") {
        std::process::exit(server_only(cfg));
    }
    #[cfg(windows)]
    if has("--capture-ro") {
        let pos = args.iter().position(|a| a == "--capture-ro").unwrap();
        let dir = args.get(pos + 1).filter(|a| !a.starts_with("--")).map(std::path::PathBuf::from).unwrap_or_else(|| {
            platform::exe_path().parent().map(|p| p.join("Analyse")).unwrap_or_else(|| "Analyse".into())
        });
        let count: u32 = args.iter().position(|a| a == "--count").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(20);
        std::process::exit(capture_ro(&dir, count));
    }
    if has("--uninstall") {
        let problems = platform::uninstall();
        let mut c = cfg.clone();
        c.autostart = false;
        c.start_menu = false;
        if cfg_path.exists() {
            let _ = c.save(&cfg_path);
        }
        let mut msg = trf!(
            "Grindwatch wurde entfernt (Programm, Autostart, Startmenü-Eintrag).\n\nDeine Einstellungen und Protokolle liegen weiter in\n{}\nDiesen Ordner kannst du selbst löschen, wenn du sie nicht mehr brauchst.",
            data_dir().display()
        );
        if !problems.is_empty() {
            msg.push_str("\n\n");
            msg.push_str(&trf!("Nicht alles ging: {}", problems.join("; ")));
        }
        println!("{}", msg);
        if !console {
            platform::message_box("Grindwatch", &msg, !problems.is_empty());
        }
        return;
    }
    if has("--register") {
        let mut cfg = cfg.clone();
        cfg.autostart = true;
        cfg.start_menu = true;
        let _ = cfg.save(&cfg_path);
        for n in register(&cfg) {
            eprintln!("{}", n);
        }
        println!("Startmenü-Eintrag und Autostart eingerichtet.");
        return;
    }

    // Started from Downloads, a zip or a stick: the copy in the programs folder takes over.
    if platform::hand_over_to_installed(&args) {
        return;
    }

    // Started again (Start menu, desktop) while the same exe runs: bring that one to the front
    // instead of restarting it, which would start every measurement over. When the exe on disk
    // was replaced after that process started, this is an update and takes over.
    // After an in-app update the old version is still running and is closed below.
    #[cfg(windows)]
    if !has("--autostart") && !has("--replaced") && !has(grindwatch::update::AFTER_UPDATE) {
        if let Some((running, started)) = grindwatch::win::shell::running_instance() {
            let exe = platform::exe_path();
            let updated = std::fs::metadata(&exe).and_then(|m| m.modified()).is_ok_and(|changed| changed > started);
            if grindwatch::setup::same_path(&running, &exe) && !updated {
                grindwatch::win::shell::focus_existing();
                return;
            }
        }
    }

    // An update replaces a running tracker; the new window then must not take the focus from a
    // game client (a click or key meant for the game would get lost).
    #[cfg(windows)]
    let replaced = {
        let r = grindwatch::win::shell::close_running_instance(std::time::Duration::from_secs(8));
        let _ = grindwatch::win::shell::single_instance();
        r || has("--replaced")
    };
    #[cfg(not(windows))]
    let replaced = has("--replaced");

    // No settings yet: the very first start, which opens the help.
    let first_start = !cfg_path.exists();
    if first_start {
        let _ = cfg.save(&cfg_path);
    }
    if platform::is_installed() {
        let mut c = cfg.clone();
        c.autostart = true;
        c.start_menu = true;
        let _ = register(&c);
    }
    // „Spiel-Prio“ on: its helper runs (started again if it ended; never asks Windows here).
    if cfg.game_priority {
        platform::game_priority_on(false);
    }
    // Todes-Clips and WoE-Clips: the switches and lengths on the pages with the skull and the
    // castle with "WoE" at the top.
    grindwatch::deathclip::set_lengths(cfg.death_clip_secs, cfg.woe_clip_secs);
    grindwatch::deathclip::set_enabled(cfg.death_clips);
    grindwatch::deathclip::set_woe_enabled(cfg.woe_clips);
    // The WoE sound: its switches on the same page.
    grindwatch::woesound::set_on(cfg.woe_sound);
    grindwatch::woesound::set_others_only(cfg.woe_sound_others);
    // The MVP timer: its switch on the page with the MVP sign at the top.
    grindwatch::mvp::set_enabled(cfg.mvp_timer);
    grindwatch::miniboss::set_sound(cfg.miniboss_sound);
    grindwatch::bossmarks::set_overlay(cfg.miniboss_overlay);
    grindwatch::bossmarks::set_channel(cfg.navi_channel.chars().next());
    // The characters whose EXP/h comes from the bar (a click on their EXP/h).
    grindwatch::barsteps::set_by_bar(cfg.exp_from_bar.clone());

    // Data that earlier versions kept under misread character names joins the real names (or
    // goes, when the name was no name at all) before anything reads the files; on the first
    // start of this version the name book is made from them. The settings are read again for
    // the potion lists and muted characters it may have tidied.
    let (names, tidied) = grindwatch::namebook::tidy(&data_dir());
    if !tidied.is_empty() {
        cfg = AppConfig::load(&cfg_path);
    }

    let shared = Arc::new(Mutex::new(engine::Shared::new()));
    // The book as tidied, also when the data folder could not take it.
    shared.lock().unwrap().names = names;
    let stop = Arc::new(AtomicBool::new(false));
    // Telegram: a thread of its own, so the network never holds up the engine or the window.
    let notifier = {
        let path = cfg_path.clone();
        #[cfg(windows)]
        let api = grindwatch::telegram::API.to_string();
        // Development builds can talk to a local test server instead.
        #[cfg(not(windows))]
        let api = std::env::var("GRINDWATCH_TELEGRAM_API").unwrap_or_else(|_| grindwatch::telegram::API.to_string());
        #[cfg(windows)]
        let wa_api = grindwatch::whatsapp::API.to_string();
        #[cfg(not(windows))]
        let wa_api = std::env::var("GRINDWATCH_WHATSAPP_API").unwrap_or_else(|_| grindwatch::whatsapp::API.to_string());
        let n = grindwatch::telegram::Notifier::spawn_with(cfg.telegram.clone(), &api, &wa_api, Box::new(move |t| grindwatch::config::save_telegram(&path, t)));
        n.set_log(data_dir().join("telegram-verlauf.csv"));
        n
    };
    // Market prices from player stores: a thread of its own (uploads, and the market server
    // when this PC runs it).
    grindwatch::market::start(cfg.market.clone(), cfg_path.clone(), data_dir());
    let icon = grindwatch::imageops::load_png_rgba_bytes(ICON_PNG).ok().map(|i| egui::IconData { rgba: i.data, width: i.w, height: i.h });
    let (size, pos) = initial_window();
    let mut vp = egui::ViewportBuilder::default()
        .with_title("Grindwatch")
        .with_inner_size([size.0, size.1])
        .with_min_inner_size([MIN_SIZE.0, MIN_SIZE.1]);
    if let Some((x, y)) = pos {
        vp = vp.with_position([x, y]);
    }
    if let Some(i) = icon {
        vp = vp.with_icon(i);
    }
    let start_minimized = has("--autostart") || has("--minimized");
    if replaced || start_minimized {
        vp = vp.with_active(false);
    }
    let options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    let sh = shared.clone();
    let st = stop.clone();
    let (engine_done_tx, engine_done) = std::sync::mpsc::channel();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        eframe::run_native(
            "Grindwatch",
            options,
            Box::new(move |cc| {
                let ctx = cc.egui_ctx.clone();
                engine::spawn(sh.clone(), cfg, Some(notifier.clone()), move || ctx.request_repaint(), st, engine_done_tx);
                Ok(Box::new(ui::App::new(cc, sh, notifier, start_minimized, first_start)))
            }),
        )
    }));
    // The icon in the notification area goes with the window.
    platform::tray_remove();
    stop.store(true, Ordering::Relaxed);
    // The engine hands on the map values it closes on the way out; then the market thread saves
    // them with the prices still waiting for the next start.
    grindwatch::market::after_engine(&engine_done, grindwatch::market::ENGINE_FINISH, grindwatch::market::stop);
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => window_failed(&e.to_string()),
        Err(_) => {
            let path = data_dir().join("fehler.txt");
            platform::message_box(
                "Grindwatch",
                &trf!(
                    "Grindwatch ist auf einen Programmfehler gestoßen und wurde beendet.\n\nDie Einzelheiten stehen in:\n{}\nBitte schick diese Datei an den, von dem du den Tracker hast.",
                    path.display()
                ),
                true,
            );
        }
    }
}
