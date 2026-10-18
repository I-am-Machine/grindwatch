//! The Landgris RO Calculator (<https://github.com/Landgris/ROCalculator>, GPL-3.0) in a window
//! of its own above the game, filled with what the tracker read for a character.
//!
//! Why the calculator's website and not a downloaded copy: the calculator computes ATK, MATK,
//! ASPD and the damage on its author's server (a Cloudflare Worker), and that server answers
//! only pages of the website itself (a CORS allow-list; the page's source says it is there to
//! keep forks and local copies off the server). A downloaded copy would show the forms without
//! any results, and getting around the allow-list would go against the author's wish. So the
//! tracker opens the website; nothing needs to be downloaded or kept up to date.
//!
//! Why Edge in app mode and not an embedded WebView2 (`wry`): `wry` builds for the GNU target,
//! but links WebView2Loader.dll at load time, a DLL that Windows does not ship: the whole tracker
//! would fail to start on a PC without it. Edge comes with Windows 10 and 11 (Chrome is taken
//! when Edge was removed). It runs with a profile of its own in the data folder
//! (`rechner/browser`), so the calculator's saved sets live there, and with its DevTools port
//! open on 127.0.0.1 so the tracker can add its bridge script (`calc_bridge.js`) to the page and
//! hand a character over (see [`crate::cdp`]).
//!
//! The calculator has no item database: its equipment list holds the items the player entered.
//! Items read in the game are matched against that list ([`crate::equip::best_match`]).
//!
//! The bridge also hides the page's donation buttons and dialogs and gives it a compact dark look
//! for a window over the game (see `calc_bridge.js`); [`open_at`] sizes that window to a game
//! window and centres it on it.
//!
//! GameGuard: nothing here touches the game. The browser is a program of its own; the only
//! window calls go to the calculator's window (keep it on top, bring it to the front, move it
//! over the game). The game window's rectangle comes from the caller, read elsewhere.

use crate::cdp::{self, Session};
use crate::config::data_dir;
use crate::equip::{self, DbItem, EquipItem, StatusRead, STATS};
use crate::{tr, trf};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

pub const CALC_URL: &str = "https://landgris.github.io/ROCalculator/?zero";
pub const SOURCE_URL: &str = "https://github.com/Landgris/ROCalculator";
pub const LICENSE_URL: &str = "https://github.com/Landgris/ROCalculator/blob/gh-pages/gpl-3.0.txt";
/// The page title the bridge sets: how the tracker finds the calculator's window.
pub const WINDOW_TITLE: &str = "Landgris Rechner (Grindwatch)";
const BRIDGE: &str = include_str!("calc_bridge.js");
/// A started browser has this long to show its DevTools port and the page.
const LAUNCH_WAIT: Duration = Duration::from_secs(25);
/// The window's size when no game window is given. The compact page shows all four columns from
/// 1062 px on, three or two in narrower windows.
const DEFAULT_SIZE: (i32, i32) = (1100, 900);
/// The window over a game window: this share of the game's width and height, within these
/// limits (px).
const OVER_GAME_W: (f64, i32, i32) = (0.62, 760, 1100);
const OVER_GAME_H: (f64, i32, i32) = (0.80, 560, 900);

fn now_secs() -> i64 {
    chrono::Local::now().timestamp()
}

// ---------------------------------------------------------------------------------------
// What the tracker knows per character (kept in `rechner-chars.json`)

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CharData {
    pub base_level: Option<u32>,
    pub job_level: Option<u32>,
    /// The calculator's class id (`AB`, `RK`, …). The game shows no class the tracker reads, so
    /// it is the one the player picked in the calculator for this character.
    pub classid: Option<String>,
    pub stats: Option<StatusRead>,
    /// When the stats and the equipment were read (Unix seconds).
    pub stats_at: Option<i64>,
    pub equip: Option<Vec<EquipItem>>,
    pub equip_at: Option<i64>,
    /// The second tab of the equipment window ("Special Eq..."): costumes and shadow gear, and
    /// when it was read.
    pub special: Option<Vec<EquipItem>>,
    pub special_at: Option<i64>,
    /// Items seen in the equipment window over time, newest first: the player's own items, for
    /// wish sets.
    pub seen: Vec<EquipItem>,
}

const SEEN_MAX: usize = 60;

struct Store {
    chars: BTreeMap<String, CharData>,
    ver: u64,
    path: PathBuf,
}

fn chars_path() -> PathBuf {
    data_dir().join("rechner-chars.json")
}

fn store() -> MutexGuard<'static, Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(|| {
        let path = chars_path();
        let chars = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Mutex::new(Store { chars, ver: 1, path })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

/// Writes `text` to `path` through a temporary file, so a crash leaves the old file.
fn write_atomic(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn update(name: &str, f: impl FnOnce(&mut CharData)) {
    if name.trim().is_empty() {
        return;
    }
    let mut s = store();
    let d = s.chars.entry(name.to_string()).or_default();
    let before = d.clone();
    f(d);
    if *d != before {
        s.ver += 1;
        if let Ok(text) = serde_json::to_string_pretty(&s.chars) {
            write_atomic(&s.path, &text);
        }
    }
}

pub fn char_data(name: &str) -> Option<CharData> {
    store().chars.get(name).cloned()
}

/// Changes with every new reading: the open calculator gets the new data.
pub fn version() -> u64 {
    store().ver
}

pub fn note_level(name: &str, base: u32) {
    update(name, |d| d.base_level = Some(base));
}

pub fn note_job_level(name: &str, job: u32) {
    update(name, |d| d.job_level = Some(job));
}

pub fn note_class(name: &str, classid: &str) {
    update(name, |d| d.classid = Some(classid.to_string()));
}

/// The stats read from the status window (it is read at every scan while open): kept with the time
/// of the read, the same stats again only every minute, so the file is not written at every scan.
pub fn note_status(name: &str, read: StatusRead) {
    let now = now_secs();
    update(name, |d| {
        if d.stats.as_ref() != Some(&read) || d.stats_at.is_none_or(|t| now - t >= 60) {
            d.stats = Some(read);
            d.stats_at = Some(now);
        }
    });
}

/// A confirmed read of the equipment window.
pub fn note_equipment(name: &str, items: Vec<EquipItem>) {
    let now = now_secs();
    update(name, |d| {
        add_seen(&mut d.seen, &items);
        d.equip = Some(items);
        d.equip_at = Some(now);
    });
}

/// A confirmed read of the equipment window's second tab (costumes, shadow gear).
pub fn note_special(name: &str, items: Vec<EquipItem>) {
    let now = now_secs();
    update(name, |d| {
        d.special = Some(items);
        d.special_at = Some(now);
    });
}

/// Adds a read to the items seen; an earlier read of the same item (also one with an OCR slip)
/// gives way to the new one.
fn add_seen(seen: &mut Vec<EquipItem>, items: &[EquipItem]) {
    for it in items.iter().rev() {
        seen.retain(|s| !(s.slot == it.slot && s.refine == it.refine && equip::name_score(&s.name, false, &it.name) >= equip::MATCH_MIN));
        seen.insert(0, it.clone());
    }
    seen.truncate(SEEN_MAX);
}

// ---------------------------------------------------------------------------------------
// The data for the bridge

fn item_json(i: &EquipItem, db: &[DbItem]) -> Value {
    let (idx, id) = i.slot.calc();
    json!({
        "slot": id,
        "idx": idx,
        "label": i.slot.label(),
        "shown": i.shown(),
        "refine": i.refine,
        "uuid": equip::best_match(i, db).map(|m| m.uuid.clone()),
    })
}

/// The costumes, or the shadow gear, of the second tab as the one calculator place they go to:
/// their names one after the other ("[Costume] Drooping Argio + [Costume] Baby Shark Bag"), found
/// in the calculator's list under that name once the player saved the place with its effects.
fn special_json(items: &[EquipItem], costume: bool, db: &[DbItem]) -> Option<Value> {
    let group: Vec<&EquipItem> = items.iter().filter(|i| i.slot.costume() == costume).collect();
    let first = group.first()?;
    let (idx, id) = first.slot.calc();
    let shown = group.iter().map(|i| i.shown()).collect::<Vec<_>>().join(" + ");
    let all = EquipItem { slot: first.slot, name: shown.clone(), refine: None, cut: false };
    Some(json!({
        "slot": id,
        "idx": idx,
        "label": if costume { tr!("Kostüme") } else { tr!("Schatten") },
        "shown": shown,
        "refine": Value::Null,
        "uuid": equip::best_match(&all, db).map(|m| m.uuid.clone()),
    }))
}

/// A character for the bridge (`__roTracker.receive`): what the panel shows and what
/// "Charakter übernehmen" puts into the calculator. `seq` grows with every request to open the
/// calculator for a character; the bridge applies a payload once per `seq`.
pub fn payload(name: &str, d: &CharData, db: &[DbItem], seq: u64, now: i64) -> Value {
    let stats = d.stats.as_ref().map(|s| {
        let mut m = Map::new();
        for (k, v) in STATS.iter().zip(s.stats.iter()) {
            if let Some((base, bonus)) = v {
                m.insert(k.to_string(), json!([base, bonus]));
            }
        }
        Value::Object(m)
    });
    let mut seen: Vec<&EquipItem> = d.seen.iter().collect();
    seen.sort_by_key(|i| i.slot.calc().0);
    json!({
        "seq": seq,
        "name": name,
        "base": d.base_level,
        "job": d.job_level,
        "classid": d.classid,
        "stats": stats,
        "statsAge": d.stats_at.map(|t| (now - t).max(0)),
        "equip": d.equip.as_ref().map(|v| v.iter().map(|i| item_json(i, db)).collect::<Vec<_>>()),
        "equipAge": d.equip_at.map(|t| (now - t).max(0)),
        "special": d.special.as_ref().map(|v| [true, false].iter().filter_map(|&c| special_json(v, c, db)).collect::<Vec<_>>()),
        "specialAge": d.special_at.map(|t| (now - t).max(0)),
        "seen": seen.into_iter().map(|i| item_json(i, db)).collect::<Vec<_>>(),
    })
}

/// The bridge panel's texts: German (as `L('…')` in `calc_bridge.js` has them) and in the
/// player's language.
fn bridge_pairs() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Gespeicherte Sets und Ausrüstung aus dem Tracker wiederhergestellt.", tr!("Gespeicherte Sets und Ausrüstung aus dem Tracker wiederhergestellt.")),
        ("Werte", tr!("Werte")),
        ("Skill", tr!("Skill")),
        ("Ausrüstung", tr!("Ausrüstung")),
        ("Ergebnis", tr!("Ergebnis")),
        ("{0} zeigen", tr!("{0} zeigen")),
        ("gerade eben", tr!("gerade eben")),
        ("vor {0} Min.", tr!("vor {0} Min.")),
        ("vor {0} Std.", tr!("vor {0} Std.")),
        ("vor {0} Tagen", tr!("vor {0} Tagen")),
        ("Ein Teil ließ sich nicht übernehmen: {0}", tr!("Ein Teil ließ sich nicht übernehmen: {0}")),
        ("Übernehmen unvollständig: {0}", tr!("Übernehmen unvollständig: {0}")),
        ("Ein- und ausklappen", tr!("Ein- und ausklappen")),
        ("Im Rechner anders als im Spiel: {0} (Job-Bonus, Teile ohne Werte, Buffs)", tr!("Im Rechner anders als im Spiel: {0} (Job-Bonus, Teile ohne Werte, Buffs)")),
        ("Stat-Summen wie im Spiel.", tr!("Stat-Summen wie im Spiel.")),
        ("Im Tracker bei einem Charakter auf „Im Rechner öffnen“ klicken.", tr!("Im Tracker bei einem Charakter auf „Im Rechner öffnen“ klicken.")),
        ("Klasse oben links im Rechner wählen, der Tracker merkt sie sich für {0}.", tr!("Klasse oben links im Rechner wählen, der Tracker merkt sie sich für {0}.")),
        ("Diese Klasse für {0} merken", tr!("Diese Klasse für {0} merken")),
        ("Statusfenster (Alt+A)", tr!("Statusfenster (Alt+A)")),
        ("Ausrüstungsfenster (Alt+Q)", tr!("Ausrüstungsfenster (Alt+Q)")),
        ("{0} und {1}", tr!("{0} und {1}")),
        ("Im Spiel bei {0} einmal öffnen:", tr!("Im Spiel bei {0} einmal öffnen:")),
        ("Sobald beides gelesen ist, übernimmt der Rechner den Char von selbst.", tr!("Sobald beides gelesen ist, übernimmt der Rechner den Char von selbst.")),
        ("Sobald es gelesen ist, übernimmt der Rechner den Char von selbst.", tr!("Sobald es gelesen ist, übernimmt der Rechner den Char von selbst.")),
        ("Stats aus dem Spiel, {0}", tr!("Stats aus dem Spiel, {0}")),
        ("mit Werten", tr!("mit Werten")),
        ("ohne Werte", tr!("ohne Werte")),
        ("„Ohne Werte“: im Rechner beim Teil die Effekte eintragen und speichern, dann erkennt der Tracker es beim nächsten Mal. Karten sieht der Tracker nicht.", tr!("„Ohne Werte“: im Rechner beim Teil die Effekte eintragen und speichern, dann erkennt der Tracker es beim nächsten Mal. Karten sieht der Tracker nicht.")),
        ("Kostüme und Schatten", tr!("Kostüme und Schatten")),
        ("Kostüme und Schattenausrüstung: im Ausrüstungsfenster einmal den Reiter „Special Eq…“ öffnen.", tr!("Kostüme und Schattenausrüstung: im Ausrüstungsfenster einmal den Reiter „Special Eq…“ öffnen.")),
        ("Charakter übernehmen", tr!("Charakter übernehmen")),
        ("Wunschsets", tr!("Wunschsets")),
        ("Set speichern", tr!("Set speichern")),
        ("In den Slot {0} legen", tr!("In den Slot {0} legen")),
        ("Das Teil ließ sich nicht übernehmen.", tr!("Das Teil ließ sich nicht übernehmen.")),
        ("Im Spiel gesehene Teile (für Wunschsets)", tr!("Im Spiel gesehene Teile (für Wunschsets)")),
        ("Quelltext", tr!("Quelltext")),
        ("Lizenz", tr!("Lizenz")),
        ("Den Rechner so zeigen, wie er auf seiner Website aussieht", tr!("Den Rechner so zeigen, wie er auf seiner Website aussieht")),
        ("Die kompakte dunkle Ansicht des Trackers", tr!("Die kompakte dunkle Ansicht des Trackers")),
        ("Originalansicht", tr!("Originalansicht")),
        ("Kompaktansicht", tr!("Kompaktansicht")),
    ]
}

/// The bridge script with the player's language, its texts and the copy of the calculator's
/// storage, for a new page.
fn bridge_source(backup: Option<&str>) -> String {
    let b = backup.filter(|b| serde_json::from_str::<Value>(b).is_ok_and(|v| v.is_object())).unwrap_or("null");
    let texts: Map<String, Value> = bridge_pairs().into_iter().filter(|(de, t)| de != t).map(|(de, t)| (de.to_string(), Value::String(t.to_string()))).collect();
    BRIDGE
        .replacen("/*LANG*/'de'", &format!("'{}'", crate::i18n::lang().code()), 1)
        .replacen("/*TEXTS*/{}", &Value::Object(texts).to_string(), 1)
        .replacen("/*BACKUP*/null", b, 1)
}

/// The calculator's own storage (its equipment list and saved sets), copied from the page.
fn backup_path() -> PathBuf {
    data_dir().join("rechner-sets.json")
}

/// The state the bridge reports (`__roTracker.state()`).
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PageState {
    ready: bool,
    /// The last payload applied, and the one the page holds (none after a reload).
    applied: u64,
    have: u64,
    name: Option<String>,
    dirty: u64,
    /// How many items the calculator's equipment list has; none while the page has not built
    /// the calculator yet (its list is not there to be read).
    equips: Option<u64>,
    classid: Option<String>,
    keep_class: Option<String>,
}

// ---------------------------------------------------------------------------------------
// The calculator window

/// What the calculator window does, for the tracker's window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CalcStatus {
    pub line: String,
    /// The calculator page is connected.
    pub open: bool,
    /// The character it shows.
    pub showing: Option<String>,
    /// The line tells about a problem.
    pub problem: bool,
}

/// A rectangle on the screen in physical pixels: x, y, width, height.
pub type ScreenRect = (i32, i32, i32, i32);

/// Where the calculator window goes over the game window `game` (its client area): about 62 % of
/// the game's width and 80 % of its height (760..1100 x 560..900 px), centred on the game. `work`
/// is the work area of the game's monitor: the window is no larger than it and stays inside it.
pub fn placement(game: ScreenRect, work: Option<ScreenRect>) -> ScreenRect {
    let (gx, gy, gw, gh) = game;
    let size = |len: i32, (share, min, max): (f64, i32, i32)| ((len.max(0) as f64 * share).round() as i32).clamp(min, max);
    let (mut w, mut h) = (size(gw, OVER_GAME_W), size(gh, OVER_GAME_H));
    if let Some((_, _, ww, wh)) = work {
        w = w.min(ww.max(1));
        h = h.min(wh.max(1));
    }
    let (mut x, mut y) = (gx + (gw - w) / 2, gy + (gh - h) / 2);
    if let Some((wx, wy, ww, wh)) = work {
        x = x.clamp(wx, wx + ww.max(w) - w);
        y = y.clamp(wy, wy + wh.max(h) - h);
    }
    (x, y, w, h)
}

enum Cmd {
    Open(String, Option<ScreenRect>),
    OnTop(bool),
}

struct Handle {
    tx: Mutex<mpsc::Sender<Cmd>>,
    status: Arc<Mutex<CalcStatus>>,
}

static HANDLE: OnceLock<Handle> = OnceLock::new();

fn handle() -> &'static Handle {
    HANDLE.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(CalcStatus::default()));
        let st = status.clone();
        let _ = std::thread::Builder::new().name("rechner".into()).spawn(move || Worker::new(st).run(rx));
        Handle { tx: Mutex::new(tx), status }
    })
}

/// Opens the calculator for the character `name` (or brings it to the front and shows it). The
/// window keeps its place; a new one opens 1100 x 900 where the system puts it.
pub fn open(name: &str, on_top: bool) {
    open_at(name, on_top, None);
}

/// Opens the calculator for the character `name` like [`open`], over the game window whose client
/// area is `game`: x, y, width, height in physical screen pixels, as
/// `crate::win::capture::client_area` gives them. The window gets the size of [`placement`] and is
/// centred on the game, kept inside that monitor's work area. A window that is already open is
/// moved and resized to it (restored first when maximized); `None` (or an empty rectangle) leaves
/// it where it is.
///
/// For the overlay's calculator button, e.g. with `ClientArea { x, y, w, h, .. }` of the client:
/// `calc::open_at(&name, on_top, Some((x, y, w as i32, h as i32)))`.
///
/// Only the calculator's own browser window is moved; nothing is sent to the game window.
pub fn open_at(name: &str, on_top: bool, game: Option<ScreenRect>) {
    let game = game.filter(|g| g.2 > 0 && g.3 > 0);
    let h = handle();
    let tx = h.tx.lock().unwrap_or_else(|e| e.into_inner());
    let _ = tx.send(Cmd::OnTop(on_top));
    let _ = tx.send(Cmd::Open(name.to_string(), game));
}

/// Keeps the calculator window above other windows, or not.
pub fn set_on_top(on: bool) {
    if let Some(h) = HANDLE.get() {
        let _ = h.tx.lock().unwrap_or_else(|e| e.into_inner()).send(Cmd::OnTop(on));
    }
}

pub fn status() -> CalcStatus {
    HANDLE.get().map(|h| h.status.lock().unwrap_or_else(|e| e.into_inner()).clone()).unwrap_or_default()
}

/// The character the open calculator shows.
pub fn showing() -> Option<String> {
    let s = status();
    s.open.then_some(s.showing).flatten()
}

fn profile_dir() -> PathBuf {
    data_dir().join("rechner").join("browser")
}

/// The DevTools port of a browser running with the calculator's profile.
fn devtools_port() -> Option<u16> {
    let text = std::fs::read_to_string(profile_dir().join("DevToolsActivePort")).ok()?;
    text.lines().next()?.trim().parse().ok().filter(|p| *p > 0)
}

fn is_calc_url(url: &str) -> bool {
    url.starts_with("https://landgris.github.io/ROCalculator")
}

/// The page the window opens with, until the tracker has added its bridge and sends it on to the
/// calculator. Should the tracker never get in, it goes on by itself after a few seconds.
fn loading_url() -> String {
    let html = format!(
        "<!--rotracker--><title>{}</title><meta http-equiv=\"refresh\" content=\"20;url={}\">\
         <body style=\"background:#1a1c30;color:#969aba;font:14px Segoe UI,Arial,sans-serif;padding:32px\">\
         {}</body>",
        WINDOW_TITLE,
        CALC_URL,
        tr!("Landgris RO Calculator wird geladen…")
    );
    let mut url = String::from("data:text/html;charset=utf-8,");
    for b in html.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~=;:/,".contains(&b) {
            url.push(b as char);
        } else {
            url.push_str(&format!("%{:02X}", b));
        }
    }
    url
}

/// Edge, else Chrome: (path, name). `GRINDWATCH_BROWSER` names another Chromium (tests, Linux).
pub fn find_browser() -> Option<(PathBuf, &'static str)> {
    if let Some(p) = std::env::var_os("GRINDWATCH_BROWSER").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some((p, "Browser"));
    }
    #[cfg(windows)]
    {
        win::find_browser()
    }
    #[cfg(not(windows))]
    {
        let path = std::env::var_os("PATH")?;
        for (exe, name) in [("microsoft-edge", "Edge"), ("google-chrome", "Chrome"), ("chromium", "Chromium"), ("chromium-browser", "Chromium")] {
            for dir in std::env::split_paths(&path) {
                let p = dir.join(exe);
                if p.is_file() {
                    return Some((p, name));
                }
            }
        }
        None
    }
}

/// The browser's command line; `bounds` is where the window opens, in the browser's own units
/// (device-independent pixels on Windows; the exact place follows once the window is there).
fn browser_args(profile: &Path, bounds: Option<ScreenRect>) -> Vec<String> {
    let (w, h) = bounds.map_or(DEFAULT_SIZE, |b| (b.2, b.3));
    let mut a = vec![
        format!("--user-data-dir={}", profile.display()),
        "--remote-debugging-port=0".to_string(),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-sync".to_string(),
        format!("--window-size={},{}", w, h),
        format!("--app={}", loading_url()),
    ];
    if let Some((x, y, _, _)) = bounds {
        a.insert(5, format!("--window-position={},{}", x, y));
    }
    // Development on Linux: the browser does not take the proxy from the environment.
    #[cfg(not(windows))]
    if let Some(p) = std::env::var("HTTPS_PROXY").ok().filter(|p| !p.is_empty()) {
        a.insert(0, format!("--proxy-server={}", p));
    }
    if let Ok(extra) = std::env::var("GRINDWATCH_BROWSER_ARGS") {
        a.splice(0..0, extra.split_whitespace().map(String::from));
    }
    a
}

struct Worker {
    status: Arc<Mutex<CalcStatus>>,
    /// The character to show, and how often the calculator was asked to open (one apply each).
    want: Option<String>,
    seq: u64,
    on_top: bool,
    session: Option<Session>,
    launched: Option<Instant>,
    browser: Option<&'static str>,
    /// Store version and seq last sent to the page, and when.
    pushed: Option<(u64, u64, Instant)>,
    /// The bridge's storage change count and the size of the calculator's equipment list when
    /// they were last copied.
    dirty: Option<(u64, Option<u64>)>,
    db: Vec<DbItem>,
    backup: Option<String>,
    /// On-top state given to the current window; bring the window to the front once found.
    topmost: Option<bool>,
    front: bool,
    front_since: Option<Instant>,
    /// Where the window should go (physical pixels), until it is there.
    place: Option<ScreenRect>,
    /// An open request waits for its payload to be applied.
    apply_pending: bool,
    /// The payload of this seq went in without the stats or the equipment (not read yet): once
    /// both are read, the character goes in once more by itself.
    incomplete: Option<u64>,
    /// When the connection to the page broke: it is tried again for a moment (a reload, a busy page).
    dropped: Option<Instant>,
}

impl Worker {
    fn new(status: Arc<Mutex<CalcStatus>>) -> Self {
        Self {
            status,
            want: None,
            seq: 0,
            on_top: true,
            session: None,
            launched: None,
            browser: None,
            pushed: None,
            dirty: None,
            db: Vec::new(),
            backup: std::fs::read_to_string(backup_path()).ok(),
            topmost: None,
            front: false,
            front_since: None,
            place: None,
            apply_pending: false,
            incomplete: None,
            dropped: None,
        }
    }

    fn set(&self, line: impl Into<String>, open: bool, problem: bool) {
        let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
        s.line = line.into();
        s.open = open;
        s.problem = problem;
        s.showing = self.want.clone();
    }

    fn run(mut self, rx: mpsc::Receiver<Cmd>) {
        loop {
            let busy = self.session.is_some() || self.launched.is_some();
            match rx.recv_timeout(Duration::from_millis(if busy { 700 } else { 3000 })) {
                Ok(Cmd::Open(name, game)) => self.open(name, game),
                Ok(Cmd::OnTop(on)) => {
                    if on != self.on_top {
                        self.on_top = on;
                        self.topmost = None;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.step();
        }
    }

    fn open(&mut self, name: String, game: Option<ScreenRect>) {
        self.want = Some(name);
        self.seq += 1;
        self.apply_pending = true;
        self.incomplete = None;
        self.front = true;
        self.front_since = Some(Instant::now());
        if let Some(g) = game {
            #[cfg(windows)]
            let work = win::work_area(g);
            #[cfg(not(windows))]
            let work = None;
            self.place = Some(placement(g, work));
        }
        if self.session.is_some() {
            return;
        }
        // A window from before may still be open (also after the tracker was restarted).
        if self.try_connect().is_ok() {
            return;
        }
        if self.launched.is_some_and(|t| t.elapsed() < LAUNCH_WAIT) {
            return;
        }
        self.launch();
    }

    fn launch(&mut self) {
        let Some((exe, name)) = find_browser() else {
            open_url(CALC_URL);
            self.set(tr!("Weder Edge noch Chrome gefunden: der Rechner ist im Standardbrowser offen, ohne die Daten aus dem Spiel."), false, true);
            return;
        };
        let profile = profile_dir();
        let _ = std::fs::create_dir_all(&profile);
        // A port file of a browser that is gone would point to nothing (or something else).
        if let Some(port) = devtools_port() {
            if cdp::targets(port).is_err() {
                let _ = std::fs::remove_file(profile.join("DevToolsActivePort"));
            }
        }
        #[cfg(windows)]
        let bounds = self.place.map(win::to_dips);
        #[cfg(not(windows))]
        let bounds = self.place;
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(browser_args(&profile, bounds)).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match cmd.spawn() {
            Ok(_) => {
                self.browser = Some(name);
                self.launched = Some(Instant::now());
                self.set(trf!("{} wird mit dem Rechner geöffnet…", name), false, false);
            }
            Err(e) => {
                open_url(CALC_URL);
                self.set(trf!("{} ließ sich nicht starten ({}): der Rechner ist im Standardbrowser offen, ohne die Daten aus dem Spiel.", name, e), false, true);
            }
        }
    }

    /// Connects to the calculator page of a running browser and adds the bridge to it.
    fn try_connect(&mut self) -> Result<(), String> {
        let port = devtools_port().ok_or("kein Port")?;
        let targets = cdp::targets(port)?;
        let t = targets
            .iter()
            .find(|t| is_calc_url(&t.url))
            .or_else(|| targets.iter().find(|t| t.url.contains("rotracker")))
            .ok_or("keine Seite")?;
        let mut s = Session::connect(&t.ws)?;
        self.backup = std::fs::read_to_string(backup_path()).ok();
        let src = bridge_source(self.backup.as_deref());
        // The bridge for every page load from now on (before the page's own scripts) …
        s.call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": src }), Duration::from_secs(5))?;
        if is_calc_url(&t.url) {
            // … and for the page that is already there.
            s.eval(&src)?;
        } else {
            s.call("Page.navigate", json!({ "url": CALC_URL }), Duration::from_secs(10))?;
        }
        self.session = Some(s);
        self.launched = None;
        self.pushed = None;
        self.dirty = None;
        self.topmost = None;
        self.set(tr!("Rechner wird geladen…"), true, false);
        Ok(())
    }

    fn step(&mut self) {
        if self.session.is_none() {
            if let Some(t) = self.launched {
                if self.try_connect().is_err() && t.elapsed() > LAUNCH_WAIT {
                    self.launched = None;
                    let b = self.browser.unwrap_or(tr!("Der Browser"));
                    self.set(trf!("{} hat sich nicht gemeldet. Ist der Rechner trotzdem offen, fehlen ihm die Daten aus dem Spiel; „Im Rechner öffnen“ versucht es noch einmal.", b), false, true);
                }
            } else if self.dropped.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) && self.try_connect().is_ok() {
                self.dropped = None;
            }
            return;
        }
        if self.sync().is_err() {
            // Closed by the player, mostly; a page that only got stuck is connected again.
            self.session = None;
            self.pushed = None;
            self.topmost = None;
            self.dropped = Some(Instant::now());
            self.set(tr!("Rechner geschlossen."), false, false);
        }
    }

    fn sync(&mut self) -> Result<(), String> {
        let s = self.session.as_mut().ok_or("keine Sitzung")?;
        let raw = s.eval("window.__roTracker ? __roTracker.state() : ''")?;
        let raw = raw.as_str().unwrap_or("");
        if raw.is_empty() {
            // Still loading, or the player went to another page: the bridge comes with the next
            // load of the calculator, or now.
            let url = s.eval("location.href")?;
            if url.as_str().is_some_and(is_calc_url) {
                let src = bridge_source(self.backup.as_deref());
                let _ = s.eval(&format!("if (document.readyState !== 'loading') {{ {} }}", src));
            }
            return Ok(());
        }
        let st: PageState = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        // The calculator's storage changed (or is new to us, or the page has built the calculator
        // since): copy it, and its equipment list for the matching.
        if self.dirty != Some((st.dirty, st.equips)) {
            if let Some(text) = s.eval("__roTracker.storage()")?.as_str() {
                let has_data = serde_json::from_str::<Map<String, Value>>(text).is_ok_and(|m| m.keys().any(|k| k.starts_with("StoreDB_")));
                if has_data && self.backup.as_deref() != Some(text) {
                    write_atomic(&backup_path(), text);
                    self.backup = Some(text.to_string());
                }
            }
            if let Some(text) = s.eval("__roTracker.equipDb()")?.as_str() {
                self.db = serde_json::from_str(text).unwrap_or_default();
            }
            self.dirty = Some((st.dirty, st.equips));
            self.pushed = None;
        }
        let line = if let Some(name) = self.want.clone().filter(|_| st.equips.is_some()) {
            // The class the player picked for the character shown: kept for it.
            if st.name.as_deref() == Some(name.as_str()) {
                let known = char_data(&name).and_then(|d| d.classid);
                if let Some(c) = st.keep_class.as_deref().filter(|c| !c.is_empty()) {
                    note_class(&name, c);
                } else if let Some(c) = st.classid.as_deref().filter(|c| !c.is_empty() && known.is_none()) {
                    note_class(&name, c);
                }
            }
            // A page from before (the tracker was restarted) may have applied higher numbers.
            if self.apply_pending {
                self.seq = self.seq.max(st.applied + 1);
                self.apply_pending = false;
            }
            let d = char_data(&name).unwrap_or_default();
            let complete = d.stats.is_some() && d.equip.is_some();
            // What the calculator asked the player to open in the game is read now: once more in.
            if complete && self.incomplete == Some(self.seq) && st.applied == self.seq {
                self.seq += 1;
                self.incomplete = None;
            }
            let ver = version();
            let due = st.have != self.seq
                || match self.pushed {
                    None => true,
                    Some((v, q, t)) => v != ver || q != self.seq || t.elapsed() > Duration::from_secs(60),
                };
            if due {
                let p = payload(&name, &d, &self.db, self.seq, now_secs());
                s.eval(&format!("__roTracker.receive({})", p))?;
                self.pushed = Some((ver, self.seq, Instant::now()));
                if !complete {
                    self.incomplete = Some(self.seq);
                }
            }
            if st.ready {
                trf!("Rechner offen mit {}.", name)
            } else {
                tr!("Rechner wird geladen…").to_string()
            }
        } else if self.want.is_some() {
            // The character goes in once the calculator's equipment list can be read, so that its
            // items are found in it ("mit Werten") from the first apply on.
            tr!("Rechner wird geladen…").to_string()
        } else {
            tr!("Rechner offen.").to_string()
        };
        if self.front {
            let _ = s.call("Page.bringToFront", json!({}), Duration::from_secs(3));
        }
        self.set(line, true, false);
        self.window();
        Ok(())
    }

    /// On top, in its place over the game and to the front: the window is found by the title the
    /// bridge gives the page (our own browser window, never the game's).
    fn window(&mut self) {
        let done = self.topmost == Some(self.on_top) && !self.front && self.place.is_none();
        if done {
            return;
        }
        #[cfg(windows)]
        {
            if let Some(w) = win::find_window(WINDOW_TITLE) {
                if let Some(r) = self.place.take() {
                    win::move_to(w, r);
                }
                win::set_topmost(w, self.on_top);
                if self.front {
                    win::to_front(w);
                }
                self.topmost = Some(self.on_top);
                self.front = false;
            }
        }
        #[cfg(not(windows))]
        {
            self.topmost = Some(self.on_top);
            self.front = false;
            self.place = None;
        }
        // The window may take a moment to show the title; after that, stop trying.
        if self.front_since.is_some_and(|t| t.elapsed() > Duration::from_secs(20)) {
            self.front = false;
            self.place = None;
        }
    }
}

fn open_url(url: &str) {
    #[cfg(windows)]
    crate::win::shell::open(url);
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[cfg(windows)]
mod win {
    use super::ScreenRect;
    use std::path::PathBuf;
    use windows::core::{BOOL, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowTextW, IsIconic, IsWindowVisible, IsZoomed, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_NOTOPMOST,
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE,
    };

    /// The monitor a screen rectangle lies on (mostly). Only asks the window manager about
    /// coordinates; no window is involved.
    fn monitor_of(r: ScreenRect) -> HMONITOR {
        let rect = RECT { left: r.0, top: r.1, right: r.0 + r.2, bottom: r.1 + r.3 };
        unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) }
    }

    /// The work area (the screen without the taskbar) of the monitor `r` lies on.
    pub fn work_area(r: ScreenRect) -> Option<ScreenRect> {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe { GetMonitorInfoW(monitor_of(r), &mut info).as_bool() }.then(|| {
            let w = info.rcWork;
            (w.left, w.top, w.right - w.left, w.bottom - w.top)
        })
    }

    /// `r` in device-independent pixels of its monitor, the unit of the browser's
    /// --window-position and --window-size (the exact place follows with [`move_to`]).
    pub fn to_dips(r: ScreenRect) -> ScreenRect {
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        let dpi = unsafe { GetDpiForMonitor(monitor_of(r), MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.map_or(96, |_| dpi_x).max(48);
        let dip = |v: i32| (v as i64 * 96 / dpi as i64) as i32;
        (dip(r.0), dip(r.1), dip(r.2), dip(r.3))
    }

    /// Moves and sizes the calculator's window to `r` (physical pixels; this process is per-monitor
    /// DPI aware), restored first when it is minimized or maximized.
    pub fn move_to(h: HWND, r: ScreenRect) {
        unsafe {
            if IsIconic(h).as_bool() || IsZoomed(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetWindowPos(h, None, r.0, r.1, r.2, r.3, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The default value of a registry key (an "App Paths" entry names the program there).
    fn reg_default(root: HKEY, key: &str) -> Option<String> {
        let k = wide(key);
        unsafe {
            let mut size: u32 = 0;
            RegGetValueW(root, PCWSTR(k.as_ptr()), PCWSTR::null(), RRF_RT_REG_SZ, None, None, Some(&mut size)).ok().ok()?;
            let mut buf = vec![0u16; (size as usize + 1) / 2 + 1];
            RegGetValueW(root, PCWSTR(k.as_ptr()), PCWSTR::null(), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).ok().ok()?;
            let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        }
    }

    pub fn find_browser() -> Option<(PathBuf, &'static str)> {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        for (exe, name, sub) in [("msedge.exe", "Edge", r"Microsoft\Edge\Application"), ("chrome.exe", "Chrome", r"Google\Chrome\Application")] {
            let key = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}", exe);
            for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
                if let Some(p) = reg_default(root, &key).map(|s| PathBuf::from(s.trim_matches('"'))).filter(|p| p.is_file()) {
                    return Some((p, name));
                }
            }
            for base in [env("ProgramFiles(x86)"), env("ProgramFiles"), env("LOCALAPPDATA")].into_iter().flatten() {
                let p = base.join(sub).join(exe);
                if p.is_file() {
                    return Some((p, name));
                }
            }
        }
        None
    }

    /// A visible browser window (Chromium's window class) whose title starts with `title`.
    pub fn find_window(title: &str) -> Option<HWND> {
        struct Find {
            title: String,
            found: Option<HWND>,
        }
        unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
            let f = &mut *(lp.0 as *mut Find);
            if !IsWindowVisible(h).as_bool() {
                return BOOL(1);
            }
            let mut class = [0u16; 64];
            let n = GetClassNameW(h, &mut class);
            if n <= 0 || String::from_utf16_lossy(&class[..n as usize]) != "Chrome_WidgetWin_1" {
                return BOOL(1);
            }
            let mut buf = [0u16; 256];
            let n = GetWindowTextW(h, &mut buf);
            if n > 0 && String::from_utf16_lossy(&buf[..n as usize]).starts_with(&f.title) {
                f.found = Some(h);
                return BOOL(0);
            }
            BOOL(1)
        }
        let mut f = Find { title: title.to_string(), found: None };
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(&mut f as *mut Find as isize));
        }
        f.found
    }

    pub fn set_topmost(h: HWND, on: bool) {
        unsafe {
            let _ = SetWindowPos(h, Some(if on { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    pub fn to_front(h: HWND) {
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            // Allowed: the click in the tracker made it the foreground program.
            let _ = SetForegroundWindow(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::equip::Slot;

    fn items() -> Vec<EquipItem> {
        vec![
            EquipItem { slot: Slot::HeadTop, name: "Nordfeld Platinum Helm".into(), refine: None, cut: false },
            EquipItem { slot: Slot::Shoes, name: "Hill Patrol Boots".into(), refine: Some(7), cut: false },
            EquipItem { slot: Slot::Weapon, name: "Triple Fatal Boulder C".into(), refine: Some(8), cut: true },
        ]
    }

    #[test]
    fn payload_for_the_bridge() {
        let mut stats = StatusRead::default();
        stats.stats[0] = Some((90, 12));
        stats.stats[3] = Some((1, 0));
        let d = CharData {
            base_level: Some(52),
            job_level: Some(50),
            classid: Some("AB".into()),
            stats: Some(stats),
            stats_at: Some(1000),
            equip: Some(items()),
            equip_at: Some(1100),
            seen: items(),
            ..Default::default()
        };
        let db = vec![DbItem { uuid: "u-1".into(), part: "shoes".into(), name: "Hill Patrol Boots".into() }];
        let p = payload("Brutalus", &d, &db, 3, 1200);
        assert_eq!(p["seq"], 3);
        assert_eq!(p["name"], "Brutalus");
        assert_eq!((p["base"].as_u64(), p["job"].as_u64()), (Some(52), Some(50)));
        assert_eq!(p["classid"], "AB");
        assert_eq!(p["stats"]["STR"], json!([90, 12]));
        assert_eq!(p["stats"]["INT"], json!([1, 0]));
        assert!(p["stats"].get("AGI").is_none());
        assert_eq!((p["statsAge"].as_i64(), p["equipAge"].as_i64()), (Some(200), Some(100)));
        let eq = p["equip"].as_array().unwrap();
        assert_eq!(eq.len(), 3);
        assert_eq!(eq[1], json!({ "slot": "shoes", "idx": 7, "label": "Schuhe", "shown": "+7 Hill Patrol Boots", "refine": 7, "uuid": "u-1" }));
        assert_eq!(eq[0]["uuid"], Value::Null);
        assert_eq!(eq[2]["shown"], "+8 Triple Fatal Boulder C…");
        // The items seen come in slot order (weapon first, as in the calculator).
        let seen: Vec<&str> = p["seen"].as_array().unwrap().iter().map(|i| i["slot"].as_str().unwrap()).collect();
        assert_eq!(seen, vec!["weaponr", "helm", "shoes"]);
    }

    #[test]
    fn costumes_and_shadow_gear_go_to_one_place_each() {
        let items = vec![
            EquipItem { slot: Slot::CostumeTop, name: "[Costume] Drooping Argio".into(), refine: None, cut: false },
            EquipItem { slot: Slot::ShadowArmor, name: "Shadow Armor".into(), refine: Some(5), cut: false },
            EquipItem { slot: Slot::CostumeGarment, name: "[Costume] Baby Shark Bag".into(), refine: None, cut: false },
        ];
        let db = vec![DbItem { uuid: "c-1".into(), part: "costume".into(), name: "[Costume] Drooping Argio + [Costume] Baby Shark Bag".into() }];
        let d = CharData { special: Some(items), special_at: Some(1000), ..Default::default() };
        let p = payload("Holycashcow", &d, &db, 1, 1060);
        assert_eq!(
            p["special"],
            json!([
                { "slot": "costume", "idx": 11, "label": "Kostüme", "shown": "[Costume] Drooping Argio + [Costume] Baby Shark Bag", "refine": null, "uuid": "c-1" },
                { "slot": "shadow", "idx": 10, "label": "Schatten", "shown": "+5 Shadow Armor", "refine": null, "uuid": null },
            ])
        );
        assert_eq!(p["specialAge"], 60);
        assert!(payload("Neu", &CharData::default(), &[], 1, 0)["special"].is_null());
    }

    #[test]
    fn nothing_read_yet() {
        let p = payload("Neu", &CharData::default(), &[], 1, 0);
        assert!(p["stats"].is_null() && p["equip"].is_null() && p["job"].is_null() && p["classid"].is_null());
        assert_eq!(p["seen"], json!([]));
    }

    #[test]
    fn seen_items_newest_first_without_doubles() {
        let mut seen = Vec::new();
        add_seen(&mut seen, &items());
        let again = vec![EquipItem { slot: Slot::Shoes, name: "Hill Patrol Boats".into(), refine: Some(7), cut: false }];
        add_seen(&mut seen, &again);
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].name, "Hill Patrol Boats");
        // Another refine is another item of the player's.
        add_seen(&mut seen, &[EquipItem { refine: Some(9), ..again[0].clone() }]);
        assert_eq!(seen.len(), 4);
    }

    #[test]
    fn char_data_survives_a_round_trip() {
        let mut d = CharData { base_level: Some(80), equip: Some(items()), ..Default::default() };
        add_seen(&mut d.seen, &items());
        let text = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<CharData>(&text).unwrap(), d);
        // Older or partial files load.
        assert_eq!(serde_json::from_str::<CharData>("{\"base_level\":5}").unwrap().base_level, Some(5));
    }

    /// Every `L('…')` of the bridge has its German text in `bridge_pairs` (and through it a
    /// translation), and the script gets the language and the texts.
    #[test]
    fn bridge_texts_are_translated() {
        let known: Vec<&str> = bridge_pairs().iter().map(|(de, _)| *de).collect();
        let mut missing = Vec::new();
        for part in BRIDGE.split("L('").skip(1) {
            let mut text = String::new();
            let mut chars = part.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => text.extend(chars.next()),
                    '\'' => break,
                    c => text.push(c),
                }
            }
            if !known.contains(&text.as_str()) {
                missing.push(text);
            }
        }
        assert!(missing.is_empty(), "in bridge_pairs fehlen: {missing:#?}");
        let src = bridge_source(None);
        assert!(src.contains("var LANG = 'de';") && src.contains("var TEXTS = {};"), "German needs no texts");
    }

    #[test]
    fn bridge_gets_the_backup() {
        let src = bridge_source(Some("{\"StoreDB_AllSet\":\"[]\"}"));
        assert!(src.contains("var BACKUP = {\"StoreDB_AllSet\":\"[]\"};"));
        // Anything but a JSON object stays out of the script.
        assert!(bridge_source(Some("alert(1)")).contains("var BACKUP = null;"));
        assert!(bridge_source(None).contains("var BACKUP = null;"));
    }

    #[test]
    fn placed_over_the_game() {
        // A 1920 x 1440 client: as large as the compact page wants it, centred.
        assert_eq!(placement((0, 0, 1920, 1440), None), (410, 270, 1100, 900));
        assert_eq!(placement((1920, 0, 1920, 1440), Some((1920, 0, 1920, 1400))), (2330, 270, 1100, 900));
        // 62 % x 80 % in between the limits.
        assert_eq!(placement((100, 50, 1280, 960), None), (100 + 243, 50 + 96, 794, 768));
        // A small client: the smallest window, still centred on it.
        assert_eq!(placement((100, 50, 1024, 768), None), (232, 127, 760, 614));
        assert_eq!(placement((0, 0, 800, 600), None), (20, 20, 760, 560));
    }

    #[test]
    fn placed_inside_the_work_area() {
        let work = Some((0, 0, 1920, 1040));
        // A game half off the screen: the window stays on it.
        assert_eq!(placement((-300, 700, 800, 600), work), (0, 480, 760, 560));
        assert_eq!(placement((1500, -100, 800, 600), work), (1160, 0, 760, 560));
        // A work area smaller than the window: no larger than it.
        assert_eq!(placement((0, 0, 2560, 1440), Some((0, 0, 1280, 720))), (180, 0, 1100, 720));
        assert_eq!(placement((0, 0, 2560, 1440), Some((0, 0, 700, 500))), (0, 0, 700, 500));
    }

    #[test]
    fn browser_window_bounds() {
        let p = Path::new("profil");
        let a = browser_args(p, Some((410, 270, 1100, 900)));
        assert!(a.contains(&"--window-position=410,270".to_string()) && a.contains(&"--window-size=1100,900".to_string()));
        let a = browser_args(p, None);
        assert!(a.contains(&"--window-size=1100,900".to_string()) && !a.iter().any(|s| s.starts_with("--window-position")));
        assert!(a.last().unwrap().starts_with("--app=data:"));
    }

    #[test]
    fn bridge_hides_donations_and_has_the_skin() {
        // The bridge script keeps its markers for the tracker and the parts the player asked for.
        assert!(BRIDGE.contains("/*BACKUP*/null"));
        for s in ["DonateDialog", "buymeacoffee", "UpdateLogDialog", "data-rot-hide", "SKIN_CSS", "Originalansicht", "GPL-3.0"] {
            assert!(BRIDGE.contains(s), "{} fehlt", s);
        }
        assert!(BRIDGE.contains(SOURCE_URL) && BRIDGE.contains(LICENSE_URL));
    }

    #[test]
    fn loading_page_is_a_plain_data_url() {
        let u = loading_url();
        assert!(u.starts_with("data:text/html;charset=utf-8,"));
        assert!(u.contains("rotracker"));
        assert!(!u.contains(' ') && !u.contains('"') && !u.contains('<') && !u.contains('#'));
    }
}
