//! The game overlay: windows of the tracker's own that float above the game clients. Either a
//! panel on every game window (see `client_overlay.rs`), or the overview, one window with the
//! next storage runs and every character's EXP/h, potions and problems at a glance, or
//! both.
//!
//! GameGuard: these are ordinary top-level windows of this process, like the main window.
//! Nothing is drawn into the game windows, no input goes to them, no hooks, no re-parenting.
//! "Durchklicken" only tells Windows to let clicks on our window fall through to what lies below.
//! The capture reads each game window by itself (Windows Graphics Capture), so the overlay on top
//! does not get into the pictures the tracker reads; only the screen copy used on PCs without it
//! would see the overlay where it covers a game window.

use super::{arrows_cell, conv_cell, duration_short, inv_hint, inv_short, pots_cell, reg, run_when_at, semi, tone_color, weight_share, App, ARROWS, BAD, BASE, BG, CONV, GOOD, HP, JOB, LINE, MUTED, SP, SURFACE, TEXT, WARN};
use crate::engine::{CharView, ClientState, Tone};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use grindwatch::config::{OverlayAnchor, OverlayConfig};
use grindwatch::imageops::Rgba;
use grindwatch::storageplan::Run;
use grindwatch::telegram::Cmd;
use grindwatch::util::fmt_compact;
use grindwatch::{tr, trf};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

// The panels on the game windows: a file of their own, sharing this module's helpers.
#[path = "client_overlay.rs"]
mod client;
// The two small buttons beside the panels and the overview.
#[path = "overlay_handle.rs"]
mod handle;
// The overview as a picture for Telegram ("Status" to the bot).
#[path = "overlay_shot.rs"]
pub(super) mod shot;
// The rings of mini bosses left alive on the game's minimap.
#[path = "minimap_marker.rs"]
mod marker;

use handle::{Event, Handle, Look};

const TITLE: &str = "Grindwatch Overlay";
/// Width without and with the SP potion column.
const WIDTH: f32 = 226.0;
const WIDTH_POTS: f32 = 272.0;
const PAD: f32 = 8.0;
const HEAD_H: f32 = 16.0;
const HEAD_GAP: f32 = 5.0;
const ROW_H: f32 = 26.0;
const STATUS_H: f32 = 15.0;
const ROW_GAP: f32 = 3.0;
const AVATAR: f32 = 22.0;
const POTS_W: f32 = 46.0;
/// The storage plan at the top: the bell beside the title, the runs and characters indented
/// under it.
const PLAN_TITLE_H: f32 = 22.0;
const PLAN_INDENT: f32 = 30.0;
const PLAN_LINE_H: f32 = 20.0;
const PLAN_GAP: f32 = 5.0;
const CHIP_GAP: f32 = 4.0;
const CHIP_PIC: f32 = 16.0;
/// Room under the last run, above the line to the characters.
const PLAN_BOTTOM: f32 = 4.0;
/// At most this many runs at the top: the next one and the one after it.
const PLAN_RUNS: usize = 2;
/// Where the overlay opens when it does not fit beside the main window (points, main monitor).
const START_POS: Pos2 = Pos2::new(40.0, 80.0);
/// A moved overlay is saved once it has stood still this long (the move itself is Windows').
const SETTLE: Duration = Duration::from_millis(600);
/// A click on the circular arrow beside a panel arms it; a second click within this time starts
/// the character's measurement over.
const RESET_CONFIRM: Duration = Duration::from_secs(10);
/// After a measurement was started over, its panel repaints every change at once for this long:
/// the engine restarts it with its next tick, and the panel shows "misst…" right after.
const RESET_FRESH: Duration = Duration::from_secs(4);

/// The overlay's state in the window (the settings themselves are saved in the config).
#[derive(Default)]
pub(super) struct OverlayUi {
    /// The settings panel under the header is open.
    panel: bool,
    /// Which other header pages and panels were open in the last frame: one opening closes ours.
    others: [bool; 4],
    /// Where the overlay window was opened. Passed unchanged every frame, so egui does not move
    /// it back after the player dragged it somewhere else.
    spawn: Option<Pos2>,
    /// When the window was opened, and a new position waiting until the window stands still.
    opened: Option<Instant>,
    moved: Option<(Pos2, Instant)>,
    /// The click-through setting the layered window was made visible for, and how often it was
    /// tried (Windows).
    #[cfg(windows)]
    layered: Option<bool>,
    #[cfg(windows)]
    layered_tries: u32,
    /// The panels on the game windows while they are on.
    clients: Option<client::ClientOverlays>,
    /// The overview's picture for Telegram while it is made.
    shot: Option<shot::Shot>,
    /// The overview's small buttons, and where the overview stands (points), also while it is
    /// folded away (its buttons stay there).
    handle: Handle,
    overview_rect: Option<Rect>,
    /// A move with the cross of the small buttons, and the panels' place during it.
    moving: Option<Move>,
    drag: Option<(i32, i32)>,
    /// The panel (game window id) whose circular arrow was clicked once and waits for the second
    /// click (see `RESET_CONFIRM`).
    reset_ask: Option<(isize, Instant)>,
    /// The character (game window id) whose measurement was last started over, and when (see
    /// `RESET_FRESH`).
    reset_sent: Option<(isize, Instant)>,
    /// When the measurement of every character was last started over (see `RESET_FRESH`).
    reset_all_sent: Option<Instant>,
    #[cfg(windows)]
    searched_buttons: Option<Instant>,
    /// The rings of mini bosses left alive on the game windows' minimaps.
    markers: marker::Markers,
}

/// What a strip of small buttons belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    /// The panel on the game window with this id (a move moves the panels on all of them).
    Panel(isize),
    Overview,
}

/// A move with the cross: from where the pointer was pressed (screen pixels) to where it is now.
struct Move {
    target: Target,
    start: (f32, f32),
    now: (f32, f32),
    /// A panel: its place at the start. The overview: its rectangle at the start (points) and the
    /// screen pixels per point of its monitor.
    panel: Option<client::PanelMove>,
    overview: Option<(Rect, f32)>,
}

impl Move {
    fn delta(&self) -> (f32, f32) {
        (self.now.0 - self.start.0, self.now.1 - self.start.1)
    }

    /// Hardly moved: a click on the cross, which leaves everything where it was.
    fn is_click(&self) -> bool {
        let d = self.delta();
        d.0.abs() + d.1.abs() < 3.0
    }

    /// Where the overview stands now (points).
    fn overview_rect(&self) -> Option<Rect> {
        let (r, k) = self.overview?;
        let d = self.delta();
        Some(r.translate(Vec2::new(d.0, d.1) / k.max(0.1)))
    }
}

fn overview_handle_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("grindwatch_overlay_buttons")
}

/// The circular arrow beside the panel of game window `id` was clicked. The first click arms it
/// (false); a second one within `RESET_CONFIRM` starts the measurement over (true). A click on
/// another panel's arrow, or one that comes too late, arms that one instead.
fn reset_confirmed(ask: &mut Option<(isize, Instant)>, id: isize, now: Instant) -> bool {
    match ask.take() {
        Some((armed, at)) if armed == id && now.duration_since(at) <= RESET_CONFIRM => true,
        _ => {
            *ask = Some((id, now));
            false
        }
    }
}

/// Readies our own button windows (Windows): see `win::ready_button`. Their windows are found by
/// title, at most every 250 ms while one is missing, then only checked. True while one is not
/// ready yet (look again soon).
#[cfg(windows)]
fn handles_ready<'a>(handles: impl Iterator<Item = (String, &'a mut Handle)>, searched: &mut Option<Instant>) -> bool {
    // Only buttons whose window was asked for.
    let mut list: Vec<(String, &mut Handle)> = handles.filter(|(_, h)| h.pos.is_some()).collect();
    let missing = list.iter().any(|(_, h)| h.hwnd.is_none_or(|w| !win::is_own(w)));
    if missing && searched.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
        *searched = Some(Instant::now());
        let found = win::own_windows(handle::TITLE_PREFIX);
        for (title, h) in list.iter_mut() {
            h.hwnd = found.iter().find(|(t, _)| t == title).map(|(_, w)| *w);
        }
    }
    let mut again = false;
    for (_, h) in list.iter_mut() {
        let ready = h.hwnd.is_some_and(win::ready_button);
        h.tries = if ready { 0 } else { h.tries + 1 };
        again |= !ready && h.tries <= 50;
    }
    again
}

/// One character's line in the overlay, ready to paint.
struct Row {
    id: isize,
    name: String,
    avatar: Option<(u64, std::sync::Arc<grindwatch::imageops::Rgba>)>,
    minimized: bool,
    exp: (String, Color32),
    /// The SP and the heal potion count, for characters whose autopot drinks them, and the
    /// converter count for those whose autohunt uses converters.
    pots: Option<(String, Color32)>,
    heal: Option<(String, Color32)>,
    conv: Option<(String, Color32)>,
    /// The arrows on the shortcut bar, for characters with arrows there.
    arrows: Option<(String, Color32)>,
    /// A short line under the name while something is wrong.
    status: Option<(String, Color32)>,
    /// Something needs a look (for "Nur Chars mit Warnung").
    warn: bool,
}

/// The line under the name: the problem of the status line (dead, autohunt off, no EXP,
/// disconnected, hanging client), else an inventory that is full or about to be.
fn status_line(hunt: &(Tone, String), autohunt: Option<bool>, full_secs: Option<f64>) -> Option<(String, Color32)> {
    if matches!(hunt.0, Tone::Bad | Tone::Warn) {
        return Some((hunt.1.clone(), tone_color(hunt.0)));
    }
    match full_secs {
        _ if autohunt == Some(false) => None,
        Some(s) if s <= 0.0 => Some((tr!("Inventar voll").to_string(), BAD)),
        Some(s) if s < 1800.0 => Some((trf!("Inventar voll in {}", duration_short(s)), if s < 600.0 { BAD } else { WARN })),
        _ => None,
    }
}

/// `status_line` of a character: an inventory full only by its potions says so (nothing is
/// picked up, but the autopot frees it by itself).
fn full_status(hunt: &(Tone, String), c: &CharView) -> Option<(String, Color32)> {
    if c.pots_over.is_some() && c.autohunt != Some(false) && !matches!(hunt.0, Tone::Bad | Tone::Warn) {
        return Some((tr!("Inventar voll durch Pots").to_string(), WARN));
    }
    status_line(hunt, c.autohunt, c.weight_full_secs)
}

fn row(c: &CharView) -> Row {
    let exp = match c.base_per_h {
        // At the highest level no EXP comes: nothing is being measured.
        _ if c.max_level => ("–".to_string(), MUTED),
        Some(v) if c.rate_estimated => (format!("≈ {}", fmt_compact(v)), MUTED),
        Some(v) => (fmt_compact(v), BASE),
        None => (tr!("misst…").to_string(), MUTED),
    };
    // Not shown (the game shows the weight), but almost full is a warning.
    let heavy = c.weight.is_some_and(|w| matches!(weight_share(w, c).1, WARN | BAD));
    let cell = |hp: bool| {
        let (value, _, color, _) = pots_cell(c, hp);
        (value, color)
    };
    let pots = (c.pots_on || c.pots_dry).then(|| cell(false));
    let heal = c.heal_on.then(|| cell(true));
    let conv = c.conv_on.then(|| {
        let (value, _, color, _) = conv_cell(c);
        (value, color)
    });
    let arrows = c.arrows_on.then(|| {
        let (value, _, color, _) = arrows_cell(c);
        (value, color)
    });
    // A closed inventory: nothing about potions or weight can be told then; in the classic look a
    // hidden weight row of the Basic Information window. A setting in the game that keeps the
    // tracker from reading (battle log, name, minimap) as on the panels.
    let status = full_status(&c.hunt, c)
        .or_else(|| {
            inv_hint(c).map(|_| {
                let s = match () {
                    _ if c.weight_hidden => inv_short(c),
                    _ if c.pots_active || c.conv_on => tr!("Inventar zu oder falscher Tab"),
                    _ => tr!("Inventar zu"),
                };
                (s.to_string(), WARN)
            })
        })
        .or_else(|| c.chat_hint.first().map(|h| (h.0.clone(), WARN)));
    let warn = status.is_some() || heavy || [&pots, &heal, &conv, &arrows].iter().any(|p| p.as_ref().is_some_and(|p| matches!(p.1, WARN | BAD)));
    Row {
        id: c.id,
        // Only drawn: the engine's placeholder while the name is read, in the player's language.
        name: if c.name == crate::engine::UNNAMED { tr!("Name wird erkannt…").to_string() } else { c.name.clone() },
        avatar: c.avatar.clone(),
        minimized: c.state == ClientState::Minimized,
        exp,
        pots,
        heal,
        conv,
        arrows,
        status,
        warn,
    }
}

/// A character of a storage run as a chip: name, portrait (while its client is open) and width.
struct Chip {
    name: String,
    id: isize,
    avatar: Option<(u64, Arc<Rgba>)>,
    w: f32,
}

/// One storage run at the top of the overview: its time tag (text and colours), what follows the
/// tag, and the characters to empty.
struct PlanRun {
    when: String,
    fg: Color32,
    bg: Color32,
    side: String,
    chips: Vec<Chip>,
}

/// The next storage runs at the top of the overview, laid out: the first run's characters as
/// chips in `rows`, the second run's in one line behind its tag.
struct PlanBlock {
    title: String,
    runs: Vec<PlanRun>,
    rows: Vec<Range<usize>>,
    height: f32,
}

/// The next runs of the storage plan for the top of the overview, `width` points wide.
/// `elapsed`: seconds since the plan was made; `clock` as for `run_when_at`; `measure` gives the
/// width of a name in the chips' font. Coloured like the overview's card.
fn plan_block(plan: &[Run], elapsed: f64, views: &[CharView], width: f32, clock: impl Fn(f64) -> String, measure: impl Fn(&str) -> f32) -> Option<PlanBlock> {
    let first = plan.first()?;
    let runs: Vec<PlanRun> = plan
        .iter()
        .take(PLAN_RUNS)
        .enumerate()
        .map(|(k, r)| {
            let (from, until) = ((r.from - elapsed).max(0.0), r.until - elapsed);
            let (when, fg, bg) = run_when_at(from, until, k == 0, false, &clock);
            let mut side: Vec<String> = Vec::new();
            if k == 0 && until > 60.0 && from <= 60.0 {
                side.push(trf!("noch {}", duration_short(until)));
            }
            let reason = App::run_reason(r);
            if !reason.is_empty() {
                side.push(reason.to_string());
            }
            let chips = r
                .chars
                .iter()
                .map(|name| {
                    let v = views.iter().find(|v| v.avatar.is_some() && grindwatch::names::same_name(&v.name, name));
                    let avatar = v.and_then(|v| v.avatar.clone());
                    let left = if avatar.is_some() { 2.0 + CHIP_PIC + 5.0 } else { 7.0 };
                    Chip { name: name.clone(), id: v.map_or(0, |v| v.id), avatar, w: (left + measure(name) + 7.0).ceil() }
                })
                .collect();
            PlanRun { when, fg, bg, side: side.join(" · "), chips }
        })
        .collect();
    let rows = chip_rows(&runs[0].chips.iter().map(|c| c.w).collect::<Vec<_>>(), width - PLAN_INDENT, CHIP_GAP);
    let mut height = PLAN_TITLE_H + PLAN_GAP + PLAN_LINE_H + rows.len() as f32 * (CHIP_GAP + PLAN_LINE_H) + PLAN_BOTTOM;
    if runs.len() > 1 {
        height += PLAN_GAP + 2.0 + PLAN_LINE_H;
    }
    // One run of one character: its inventory; else inventories (as `Run::inventories`).
    let title = if runs.len() == 1 && first.chars.len() == 1 { tr!("Inventar entleeren") } else { tr!("Inventare entleeren") }.to_string();
    Some(PlanBlock { title, runs, rows, height })
}

/// Chips of these widths in rows no wider than `max_w` (a chip wider than that gets a row of its
/// own): the index range of each row.
fn chip_rows(widths: &[f32], max_w: f32, gap: f32) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let (mut start, mut x) = (0, 0.0);
    for (i, &w) in widths.iter().enumerate() {
        if i == start {
            x = w;
        } else if x + gap + w > max_w {
            rows.push(start..i);
            (start, x) = (i, w);
        } else {
            x += gap + w;
        }
    }
    if start < widths.len() {
        rows.push(start..widths.len());
    }
    rows
}

/// A rounded tag with text, its left edge at `left_center`: the time of a storage run. Returns
/// where it went.
fn pill(p: &egui::Painter, left_center: Pos2, s: &str, fg: Color32, bg: Color32) -> Rect {
    let galley = p.layout_no_wrap(s.to_owned(), semi(12.0), fg);
    let r = Rect::from_min_size(Pos2::new(left_center.x, left_center.y - 10.0), Vec2::new(galley.size().x + 14.0, 20.0));
    p.rect_filled(r, CornerRadius::same(6), bg);
    p.galley(Pos2::new(r.left() + 7.0, r.center().y - galley.size().y / 2.0), galley, fg);
    r
}

fn overlay_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("grindwatch_overlay")
}

/// Where an overlay that was never moved opens: beside the main window, so it is seen at once
/// and covers nothing of the tracker, if that fits on its monitor; else at the top left.
fn first_place(ctx: &egui::Context, width: f32) -> Pos2 {
    let (main, monitor, minimized) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().monitor_size, i.viewport().minimized));
    let (Some(main), Some(monitor)) = (main, monitor) else { return START_POS };
    if minimized == Some(true) {
        return START_POS;
    }
    let y = (main.top() + 60.0).max(0.0);
    let right = main.right() + 12.0;
    let left = main.left() - 12.0 - width;
    if right >= 0.0 && right + width <= monitor.x {
        Pos2::new(right, y)
    } else if left >= 0.0 {
        Pos2::new(left, y)
    } else {
        START_POS
    }
}

/// The overview's columns: one per kind of potion that some character drinks, one for converters
/// and one for arrows; and the width they make.
fn columns(views: &[CharView]) -> ((bool, bool, bool, bool), f32) {
    let with_pots = (views.iter().any(|c| c.pots_on || c.pots_dry), views.iter().any(|c| c.heal_on), views.iter().any(|c| c.conv_on), views.iter().any(|c| c.arrows_on));
    let width = WIDTH + (WIDTH_POTS - WIDTH) * (with_pots.0 as u8 + with_pots.1 as u8 + with_pots.2 as u8 + with_pots.3 as u8) as f32;
    (with_pots, width)
}

/// Height of the overlay window for these rows (none: one line of text instead) under a head of
/// `head` points.
fn height(rows: &[Row], head: f32) -> f32 {
    let body = if rows.is_empty() {
        ROW_H
    } else {
        rows.iter().map(|r| ROW_H + if r.status.is_some() { STATUS_H } else { 0.0 }).sum::<f32>() + ROW_GAP * (rows.len() - 1) as f32
    };
    (2.0 * PAD + head + HEAD_GAP + body).ceil()
}

/// Text in one line, cut with "…" where it would pass `max_w`; returns where it went.
fn text(p: &egui::Painter, pos: Pos2, anchor: Align2, s: &str, font: FontId, color: Color32, max_w: f32) -> Rect {
    let mut job = egui::text::LayoutJob::single_section(s.to_owned(), egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(8.0));
    let galley = p.layout_job(job);
    let rect = anchor.anchor_size(pos, galley.size());
    p.galley(rect.min, galley, color);
    rect
}

fn text_width(p: &egui::Painter, s: &str, font: FontId) -> f32 {
    p.layout_no_wrap(s.to_owned(), font, TEXT).size().x
}

/// The portraits for the overview, by game window id (see `App::avatars`).
type Avatars = HashMap<isize, egui::TextureHandle>;

/// The overview's contents in `inner`: at the top the next storage runs, else `title` (`head_w`
/// wide), under a line one row per character with portrait, name, EXP/h, the potion columns of
/// `with_pots` and the line under the name; without rows one line why (`total` characters in
/// all). Returns where each name went.
#[allow(clippy::too_many_arguments)]
fn paint_overview(ui: &egui::Ui, p: &egui::Painter, inner: Rect, rows: &[Row], total: usize, with_pots: (bool, bool, bool, bool), plan: Option<&PlanBlock>, head_w: f32, title: &str, tex: &Avatars) -> Vec<(isize, Rect)> {
    match plan {
        Some(b) => plan_head(ui, p, inner, b, head_w, tex),
        None => {
            text(p, Pos2::new(inner.left(), inner.top() + HEAD_H / 2.0), Align2::LEFT_CENTER, title, reg(11.0), MUTED, head_w);
        }
    }
    let mut y = inner.top() + plan.map_or(HEAD_H, |b| b.height) + HEAD_GAP;
    p.line_segment([Pos2::new(inner.left(), y - HEAD_GAP / 2.0), Pos2::new(inner.right(), y - HEAD_GAP / 2.0)], Stroke::new(1.0, LINE));
    let mut names = Vec::with_capacity(rows.len());
    if rows.is_empty() {
        let (msg, color) = if total == 0 { (tr!("Kein Ragnarok-Client gefunden"), MUTED) } else { (tr!("Alle Chars ohne Warnung"), GOOD) };
        let c = Pos2::new(inner.left() + 4.0, y + ROW_H / 2.0);
        if total > 0 {
            p.circle_filled(c, 3.5, GOOD);
        }
        text(p, Pos2::new(inner.left() + if total > 0 { 13.0 } else { 0.0 }, c.y), Align2::LEFT_CENTER, msg, reg(12.5), color, inner.width());
        return names;
    }
    for (k, r) in rows.iter().enumerate() {
        if k > 0 {
            p.line_segment([Pos2::new(inner.left() + AVATAR + 7.0, y - ROW_GAP / 2.0), Pos2::new(inner.right(), y - ROW_GAP / 2.0)], Stroke::new(1.0, Color32::from_rgb(40, 43, 74)));
        }
        let mid = y + ROW_H / 2.0;
        // Portrait: the overview's texture, else the initial on a tile.
        let av = Rect::from_min_size(Pos2::new(inner.left(), mid - AVATAR / 2.0), Vec2::splat(AVATAR));
        let rr = CornerRadius::same(5);
        p.rect_filled(av, rr, SURFACE);
        if let Some(t) = tex.get(&r.id) {
            egui::Image::new((t.id(), Vec2::splat(AVATAR))).corner_radius(rr).paint_at(ui, av);
        } else {
            let initial = r.name.chars().find(|ch| ch.is_alphanumeric()).unwrap_or('?').to_uppercase().to_string();
            p.text(av.center(), Align2::CENTER_CENTER, initial, semi(10.5), MUTED);
        }
        if r.minimized {
            p.rect_filled(av, rr, Color32::from_rgba_unmultiplied(26, 28, 48, 150));
        }
        // From the right: arrows, converters, heal and SP potions, EXP/h; the name takes the
        // rest (the weight only counts for the warning, the game shows it itself).
        let mut right = inner.right();
        for (on, cell, dot) in [(with_pots.3, &r.arrows, ARROWS), (with_pots.2, &r.conv, CONV), (with_pots.1, &r.heal, HP), (with_pots.0, &r.pots, SP)] {
            if !on {
                continue;
            }
            if let Some((value, color)) = cell {
                let t = text(p, Pos2::new(right, mid), Align2::RIGHT_CENTER, value, semi(12.0), *color, POTS_W - 10.0);
                p.circle_filled(Pos2::new(t.left() - 6.0, mid), 3.0, dot);
            }
            right -= POTS_W;
        }
        let per_h = r.exp.1 != MUTED || r.exp.0.starts_with('≈');
        if per_h {
            let unit = text(p, Pos2::new(right, mid + 1.0), Align2::RIGHT_CENTER, "/h", reg(10.0), MUTED, 20.0);
            right = unit.left() - 1.0;
        }
        let exp_w = text_width(p, &r.exp.0, semi(12.0));
        let font = if per_h { semi(12.0) } else { reg(11.5) };
        let e = text(p, Pos2::new(right, mid), Align2::RIGHT_CENTER, &r.exp.0, font, r.exp.1, exp_w + 2.0);
        let name_x = av.right() + 7.0;
        let name_color = if r.minimized { MUTED } else { TEXT };
        names.push((r.id, text(p, Pos2::new(name_x, mid), Align2::LEFT_CENTER, &r.name, semi(12.5), name_color, e.left() - 8.0 - name_x)));
        y += ROW_H;
        if let Some((s, color)) = &r.status {
            let sy = y + STATUS_H / 2.0 - 2.0;
            p.circle_filled(Pos2::new(name_x + 3.0, sy), 3.0, *color);
            text(p, Pos2::new(name_x + 10.0, sy), Align2::LEFT_CENTER, s, reg(11.0), *color, inner.right() - name_x - 10.0);
            y += STATUS_H;
        }
        y += ROW_GAP;
    }
    names
}

/// The storage plan at the top of the overview: the bell with the title, then per run the time
/// tag (the next one coloured by how urgent it is) with the time left and why; the first run's
/// characters as chips below it, the second run's behind its tag.
fn plan_head(ui: &egui::Ui, p: &egui::Painter, inner: Rect, b: &PlanBlock, title_w: f32, tex: &Avatars) {
    let tile = Rect::from_min_size(inner.left_top(), Vec2::splat(PLAN_TITLE_H));
    let accent = if b.runs.first().is_some_and(|r| r.bg == BAD) { BAD } else { BASE };
    p.rect_filled(tile, CornerRadius::same(6), accent.gamma_multiply(0.16));
    App::paint_bell(p, tile.center() + Vec2::new(0.0, 0.5), accent);
    let x0 = inner.left() + PLAN_INDENT;
    text(p, Pos2::new(x0, tile.center().y), Align2::LEFT_CENTER, &b.title, semi(13.5), TEXT, title_w - PLAN_INDENT);
    let mut y = tile.bottom();
    for (k, r) in b.runs.iter().enumerate() {
        y += if k == 0 { PLAN_GAP } else { PLAN_GAP + 2.0 };
        let mid = y + PLAN_LINE_H / 2.0;
        let tag = pill(p, Pos2::new(x0, mid), &r.when, r.fg, r.bg);
        let after = if k == 0 { r.side.clone() } else { r.chips.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ") };
        if !after.is_empty() {
            text(p, Pos2::new(tag.right() + 7.0, mid), Align2::LEFT_CENTER, &after, reg(12.0), MUTED, inner.right() - tag.right() - 7.0);
        }
        y += PLAN_LINE_H;
        if k > 0 {
            continue;
        }
        for row in &b.rows {
            y += CHIP_GAP;
            let mut x = x0;
            for chip in &r.chips[row.clone()] {
                let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(chip.w, PLAN_LINE_H));
                p.rect_filled(rect, CornerRadius::same(6), SURFACE);
                let mut tx = rect.left() + 7.0;
                if let Some(t) = chip.avatar.as_ref().and(tex.get(&chip.id)) {
                    let at = Rect::from_min_size(Pos2::new(rect.left() + 2.0, rect.center().y - CHIP_PIC / 2.0), Vec2::splat(CHIP_PIC));
                    egui::Image::new((t.id(), Vec2::splat(CHIP_PIC))).corner_radius(4).paint_at(ui, at);
                    tx = at.right() + 5.0;
                }
                text(p, Pos2::new(tx, rect.center().y), Align2::LEFT_CENTER, &chip.name, reg(12.0), TEXT, inner.right() - tx);
                x += chip.w + CHIP_GAP;
            }
            y += PLAN_LINE_H;
        }
    }
}

impl App {
    /// The overlay button in the header: a layer over a screen, cyan with a dot while the overlay
    /// is on. Opens the overlay settings under the header.
    pub(super) fn overlay_button(&mut self, ui: &mut egui::Ui) {
        let on = self.notifier.state().cfg.overlay.on;
        let active = self.overlay.panel;
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        let behind = if active { LINE } else if resp.hovered() { SURFACE } else { BG };
        if resp.hovered() || active {
            p.rect_filled(r, CornerRadius::same(7), behind);
        }
        let col = if active || resp.hovered() { TEXT } else { MUTED };
        let c = r.center();
        // The screen with its stand, and the layer over its upper left part; a gap in the colour
        // behind the button sets the layer off from the screen.
        let screen = Rect::from_center_size(c + Vec2::new(1.5, -0.5), Vec2::new(16.0, 11.0));
        p.rect_stroke(screen, CornerRadius::same(2), Stroke::new(1.4, col), StrokeKind::Middle);
        p.line_segment([Pos2::new(screen.center().x - 3.0, screen.max.y + 2.5), Pos2::new(screen.center().x + 3.0, screen.max.y + 2.5)], Stroke::new(1.4, col));
        let layer = Rect::from_min_size(screen.min + Vec2::new(-4.0, -3.5), Vec2::new(10.0, 7.5));
        p.rect_filled(layer.expand(1.4), CornerRadius::same(3), behind);
        p.rect_filled(layer, CornerRadius::same(2), if on { JOB } else { col });
        if on {
            p.circle_filled(r.right_top() + Vec2::new(-6.0, 7.0), 3.4, GOOD);
            p.circle_stroke(r.right_top() + Vec2::new(-6.0, 7.0), 3.4, Stroke::new(1.5, BG));
        }
        let hidden = on && self.notifier.state().cfg.overlay.hidden;
        let tip = match (on, hidden) {
            (true, true) => tr!("Game-Overlay (ausgeblendet)\nEigene Fenster über dem Spiel, greifen nicht ins Spiel ein"),
            (true, false) => tr!("Game-Overlay (an)\nEigene Fenster über dem Spiel, greifen nicht ins Spiel ein"),
            _ => tr!("Game-Overlay\nEigene Fenster über dem Spiel, greifen nicht ins Spiel ein"),
        };
        let clicked = resp.on_hover_text(tip).clicked();
        // The header panels and pages close each other; another one opening closes ours.
        let others = [self.show_plan, self.notify.is_some(), self.show_market, self.show_prices];
        if others.iter().zip(self.overlay.others).any(|(now, before)| *now && !before) {
            self.overlay.panel = false;
        }
        if clicked {
            self.overlay.panel = !self.overlay.panel;
            if self.overlay.panel {
                self.show_plan = false;
                self.notify = None;
                self.show_market = false;
                self.show_prices = false;
            }
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.overlay.panel = false;
        }
        self.overlay.others = [self.show_plan, self.notify.is_some(), self.show_market, self.show_prices];
    }

    /// A switch of what the panels show: a small pill, filled while on.
    fn field_chip(ui: &mut egui::Ui, label: &str, on: bool) -> egui::Response {
        let galley = ui.painter().layout_no_wrap(label.to_string(), reg(12.5), TEXT);
        let (r, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 22.0, 24.0), Sense::click());
        let p = ui.painter();
        let (fill, stroke, fg) = if on { (JOB.gamma_multiply(0.22), JOB, TEXT) } else { (BG, LINE, MUTED) };
        p.rect(r, CornerRadius::same(12), if resp.hovered() { fill.gamma_multiply(1.6) } else { fill }, Stroke::new(1.0, stroke), StrokeKind::Inside);
        if on {
            p.circle_filled(Pos2::new(r.left() + 10.0, r.center().y), 2.5, JOB);
        }
        p.galley(Pos2::new(r.left() + 16.0, r.center().y - galley.size().y / 2.0), galley, fg);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    }

    /// The overlay settings under the header.
    pub(super) fn overlay_panel(&mut self, ui: &mut egui::Ui) {
        if !self.overlay.panel {
            return;
        }
        let before = self.notifier.state().cfg.overlay.clone();
        let mut o = before.clone();
        let mut save = false;
        ui.add_space(6.0);
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr!("Game-Overlay")).font(semi(15.0)).color(TEXT))
                .on_hover_text(tr!("Eigene Fenster über dem Spiel, sie greifen nicht ins Spiel ein. Daneben kleine Knöpfe: das Auge blendet aus und ein, der Kreispfeil startet die Messung des Chars neu, am Kreuz ziehst du es an eine andere Stelle."));
            ui.add_space(4.0);
            if ui.checkbox(&mut o.on, RichText::new(tr!("Overlay anzeigen")).font(reg(13.0)).color(TEXT)).changed() {
                // Switched on: shown, also when it was folded away before.
                o.hidden = false;
                save = true;
            }
            if o.on && o.hidden {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(20.0);
                    ui.label(RichText::new(tr!("Ausgeblendet, nur die kleinen Knöpfe sind zu sehen.")).font(reg(12.0)).color(MUTED));
                    if ui.add(egui::Button::new(RichText::new(tr!("Wieder einblenden")).font(reg(12.0)))).clicked() {
                        o.hidden = false;
                        save = true;
                    }
                });
            }
            // Panels on the game windows, the overview, or both.
            let mut mode = match (o.per_client, o.overview) {
                (true, true) => 2,
                (false, true) => 1,
                _ => 0,
            };
            // Under "Overlay anzeigen", one choice per line: they do not fit side by side in a
            // narrow window.
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    let choices = [
                        (tr!("Auf jedem Spielfenster"), tr!("Ein Feld in jedem Spielfenster, das mit dem Fenster mitwandert. Klicks gehen durch ins Spiel, außer auf die kleinen Knöpfe daneben (Ausblenden, Messung neu starten, Verschieben). Es verschwindet, solange das Spielfenster minimiert oder an der Stelle verdeckt ist.")),
                        (tr!("Übersicht in einem Fenster"), tr!("Ein Fenster mit allen Chars untereinander, frei verschiebbar.")),
                        (tr!("Beides"), tr!("Die Felder auf den Spielfenstern und die Übersicht.")),
                    ];
                    for (k, (label, tip)) in choices.into_iter().enumerate() {
                        save |= ui.radio_value(&mut mode, k, RichText::new(label).font(reg(13.0)).color(TEXT)).on_hover_text(tip).changed();
                    }
                });
            });
            (o.per_client, o.overview) = match mode {
                1 => (false, true),
                2 => (true, true),
                _ => (true, false),
            };
            if o.per_client {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr!("Platz im Spielfenster")).font(reg(13.0)).color(TEXT));
                    // Dragged with the cross: "verschoben" until one of the places is picked again.
                    let current = if o.offset.is_some() { tr!("verschoben") } else { o.anchor.label() };
                    egui::ComboBox::from_id_salt("overlay_anchor").selected_text(RichText::new(current).font(reg(13.0))).width(210.0).show_ui(ui, |ui| {
                        for a in OverlayAnchor::ALL {
                            if ui.selectable_label(o.offset.is_none() && o.anchor == a, RichText::new(a.label()).font(reg(13.0))).clicked() {
                                o.anchor = a;
                                o.offset = None;
                                save = true;
                            }
                        }
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr!("Ansicht")).font(reg(13.0)).color(TEXT));
                    save |= ui.radio_value(&mut o.compact, false, RichText::new(tr!("Karte")).font(reg(13.0)).color(TEXT)).on_hover_text(tr!("Untereinander, mit Symbolen der Pots.")).changed();
                    save |= ui.radio_value(&mut o.compact, true, RichText::new(tr!("Eine Zeile")).font(reg(13.0)).color(TEXT)).on_hover_text(tr!("Alles in einer schmalen Zeile, nur die wichtigste Warnung.")).changed();
                });
                // What the panels show: one switch each, lit while on. Shown at once in the game.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                    ui.label(RichText::new(tr!("Zeigen")).font(reg(13.0)).color(TEXT));
                    let f = &mut o.fields;
                    for (on, label) in [
                        (&mut f.exp, "EXP/h"),
                        (&mut f.exp_short, tr!("EXP/h 5 Min")),
                        (&mut f.level_up, tr!("Level-Up")),
                        (&mut f.job_up, tr!("Job-Level-Up")),
                        (&mut f.zeny, "Zeny/h"),
                        (&mut f.kills, "Kills"),
                        (&mut f.dps, "DPS"),
                        (&mut f.run, tr!("Entleeren")),
                        (&mut f.pots, tr!("Pots")),
                        (&mut f.warnings, tr!("Warnungen")),
                    ] {
                        if Self::field_chip(ui, label, *on).clicked() {
                            *on = !*on;
                            save = true;
                        }
                    }
                });
            }
            save |= ui
                .checkbox(&mut o.calc_button, RichText::new(tr!("Rechner-Knopf am Ausrüstungsfenster")).font(reg(13.0)).color(TEXT))
                .on_hover_text(tr!("Solange im Spiel das Ausrüstungsfenster offen ist (Alt+Q), sitzt neben seiner Titelleiste ein kleiner Knopf „Rechner“. Er öffnet den Char im Landgris Rechner. Der Klick geht nicht ans Spiel, das Spielfenster behält den Fokus."))
                .changed();
            if o.overview {
                save |= ui
                    .checkbox(&mut o.click_through, RichText::new(tr!("Übersicht durchklicken")).font(reg(13.0)).color(TEXT))
                    .on_hover_text(tr!("Klicks gehen durch die Übersicht ins Spiel. Zum Verschieben ausschalten, dann die Übersicht mit der Maus ziehen. Die Felder auf den Spielfenstern lassen Klicks immer durch."))
                    .changed();
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("Deckkraft")).font(reg(13.0)).color(TEXT));
                ui.spacing_mut().slider_width = 150.0;
                // The rail has the panel's colour by default and would vanish in it.
                ui.visuals_mut().widgets.inactive.bg_fill = LINE;
                let r = ui.add(egui::Slider::new(&mut o.opacity_pct, 40..=100).suffix(" %").trailing_fill(true));
                // Shown at once while dragging, saved when let go.
                save |= r.drag_stopped() || (r.changed() && !r.dragged());
            });
            save |= ui
                .checkbox(&mut o.only_warnings, RichText::new(tr!("Nur Chars mit Warnung")).font(reg(13.0)).color(TEXT))
                .on_hover_text(tr!("Zeigt nur Chars, bei denen gerade etwas nicht stimmt: tot, Autohunt aus, keine EXP, Verbindung getrennt, Inventar fast voll oder zu, Pots knapp."))
                .changed();
            if o.overview
                && ui
                    .add(egui::Button::new(RichText::new(tr!("Position der Übersicht zurücksetzen")).font(reg(12.0)).color(MUTED)).frame(false))
                    .on_hover_text(tr!("Setzt die Übersicht wieder neben dieses Fenster, falls sie nicht mehr zu sehen ist."))
                    .clicked()
            {
                o.pos = None;
                self.overlay.overview_rect = None;
                if self.overlay.spawn.is_some() {
                    // The window may stand anywhere by now: move it, whatever it was opened with.
                    let to = first_place(ui.ctx(), WIDTH_POTS + (WIDTH_POTS - WIDTH));
                    self.overlay.spawn = Some(to);
                    ui.ctx().send_viewport_cmd_to(overlay_id(), egui::ViewportCommand::OuterPosition(to));
                }
                self.overlay.moved = None;
                save = true;
            }
            ui.add(egui::Label::new(RichText::new(tr!("Das Spiel muss im Fenstermodus laufen: über Vollbild zeigt Windows keine anderen Fenster.")).font(reg(11.5)).color(MUTED)).wrap());
            // The Landgris calculator for one of the characters, in its own window over the game.
            ui.add_space(6.0);
            ui.separator();
            ui.label(RichText::new(tr!("Landgris Rechner")).font(semi(13.5)).color(TEXT));
            let chars: Vec<(isize, String)> = self.shared.lock().unwrap().views.iter().filter(|v| !v.name.starts_with("Name wird")).map(|v| (v.id, v.name.clone())).collect();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                for (id, name) in &chars {
                    if ui.add(egui::Button::new(RichText::new(name).font(reg(12.0)))).on_hover_text(tr!("Diesen Char im Landgris Rechner öffnen")).clicked() {
                        self.open_calculator(*id);
                    }
                }
            });
            self.calc_settings(ui);
        });
        if o != before {
            self.notifier.state().cfg.overlay = o;
        }
        if save {
            self.notifier.send(Cmd::Save);
        }
    }

    /// The overlay window itself, while it is switched on. It is drawn with the main window
    /// (an immediate viewport), so it updates with the same pace and shares the portraits.
    pub(super) fn overlay_window(&mut self, ctx: &egui::Context, views: &[CharView]) {
        let (o, plan_show) = {
            let s = self.notifier.state();
            (s.cfg.overlay.clone(), s.cfg.plan_show)
        };
        // A move whose overlay was switched off meanwhile ends without a trace.
        let gone = match self.overlay.moving.as_ref().map(|m| m.target) {
            Some(Target::Panel(_)) => !(o.on && o.per_client),
            Some(Target::Overview) => !(o.on && o.overview),
            None => false,
        };
        if gone {
            self.overlay.moving = None;
            self.overlay.drag = None;
        }
        self.overlay_follow_pointer(ctx);
        // Its own switch, also while the panels are off.
        self.minimap_marks(ctx, views);
        let mut events = self.client_overlays(ctx, views, &o, plan_show);
        events.extend(self.overview_window(ctx, views, &o, plan_show));
        self.overlay_events(ctx, events);
        self.status_shot(ctx, views);
    }

    /// The overview and its small buttons; returns what happened on the buttons.
    fn overview_window(&mut self, ctx: &egui::Context, views: &[CharView], o: &OverlayConfig, plan_show: bool) -> Vec<(Target, Event)> {
        if !(o.on && o.overview) {
            self.overview_closed();
            self.overlay.overview_rect = None;
            self.overlay.handle = Handle::default();
            return Vec::new();
        }
        let (with_pots, width) = columns(views);
        let all: Vec<Row> = views.iter().map(row).collect();
        let total = all.len();
        let rows: Vec<Row> = all.into_iter().filter(|r| !o.only_warnings || r.warn).collect();
        let size = Vec2::new(width, height(&rows, HEAD_H));
        if o.hidden {
            // Folded away: only its buttons stay, where it stood.
            self.overview_closed();
        } else {
            self.overview_shown(ctx, views, o, &rows, total, with_pots, plan_show, size);
        }
        let rect = self.overlay.overview_rect.unwrap_or_else(|| Rect::from_min_size(o.pos.map(Pos2::from).unwrap_or_else(|| first_place(ctx, width)), size));
        let monitor = ctx.input(|i| i.raw.viewports.get(&overlay_id()).and_then(|v| v.monitor_size).or(i.viewport().monitor_size));
        let at = handle::beside(rect, monitor.map_or(f32::INFINITY, |m| m.x));
        // The overview is of all characters: no arrow to start one over.
        let look = Look { hidden: o.hidden, opacity: o.opacity_pct.clamp(40, 100) as f32 / 100.0, reset: None };
        self.overlay.handle.show(ctx, overview_handle_id(), format!("{}Übersicht", handle::TITLE_PREFIX), at, true, look);
        #[cfg(windows)]
        if handles_ready(std::iter::once((format!("{}Übersicht", handle::TITLE_PREFIX), &mut self.overlay.handle)), &mut self.overlay.searched_buttons) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.overlay.handle.events().into_iter().map(|e| (Target::Overview, e)).collect()
    }

    /// The overview's window is not shown (switched off or folded away).
    fn overview_closed(&mut self) {
        self.overlay.spawn = None;
        self.overlay.opened = None;
        self.overlay.moved = None;
        #[cfg(windows)]
        {
            self.overlay.layered = None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn overview_shown(&mut self, ctx: &egui::Context, views: &[CharView], o: &OverlayConfig, rows: &[Row], total: usize, with_pots: (bool, bool, bool, bool), plan_show: bool, size: Vec2) {
        let width = size.x;
        // Where it was moved to with the cross: the position the window is opened with follows it.
        let dragged = self.overlay.moving.as_ref().filter(|m| m.target == Target::Overview).and_then(Move::overview_rect);
        if let Some(r) = dragged {
            self.overlay.spawn = Some(r.min);
        }
        let spawn = *self.overlay.spawn.get_or_insert_with(|| o.pos.map(Pos2::from).unwrap_or_else(|| first_place(ctx, width)));
        let opened = *self.overlay.opened.get_or_insert_with(Instant::now);
        let plan = {
            let (runs, elapsed) = {
                let s = self.shared.lock().unwrap();
                (if plan_show { s.plan.clone() } else { Vec::new() }, s.plan_at.map_or(0.0, |t| t.elapsed().as_secs_f64()))
            };
            let clock = |secs: f64| (chrono::Local::now() + chrono::Duration::seconds(secs as i64)).format("%H:%M").to_string();
            let measure = |s: &str| ctx.fonts_mut(|f| f.layout_no_wrap(s.to_string(), reg(12.0), TEXT).size().x);
            plan_block(&runs, elapsed, views, width - 2.0 * PAD, clock, measure)
        };
        let size = Vec2::new(width, height(&rows, plan.as_ref().map_or(HEAD_H, |b| b.height)));
        let builder = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            // Opening it must not take the focus from a game client.
            .with_active(false)
            .with_mouse_passthrough(o.click_through)
            .with_position(spawn)
            .with_inner_size(size);
        ctx.show_viewport_immediate(overlay_id(), builder, |ui, _| self.overlay_contents(ui, o, rows, total, with_pots, plan.as_ref(), spawn, opened));
        #[cfg(windows)]
        self.overlay_layered(o.click_through);
        // Where it stands now, for its buttons: where the player dragged it by itself, or where it
        // was put.
        let outer = ctx.input(|i| i.raw.viewports.get(&overlay_id()).and_then(|v| v.outer_rect));
        let at = match (dragged, outer) {
            (Some(r), _) => r.min,
            (None, Some(r)) => r.min,
            (None, None) => spawn,
        };
        self.overlay.overview_rect = Some(Rect::from_min_size(at, size));
    }

    /// During a move with the cross: the pointer now, and the panels' place that follows from it.
    fn overlay_follow_pointer(&mut self, ctx: &egui::Context) {
        let Some(m) = self.overlay.moving.as_mut() else { return };
        // Windows tells where the pointer is (one read): steadier than the pointer seen by the
        // moving button window.
        #[cfg(windows)]
        if let Some(c) = win::cursor_px() {
            m.now = c;
        }
        match m.target {
            Target::Panel(_) => self.overlay.drag = m.panel.map(|p| p.at(m.delta())),
            Target::Overview => {
                if let Some(r) = m.overview_rect() {
                    self.overlay.overview_rect = Some(Rect::from_min_size(r.min, self.overlay.overview_rect.map_or(r.size(), |o| o.size())));
                }
            }
        }
        ctx.request_repaint();
    }

    /// Starts the measurement of the character on game window `id` over ("Messung neu starten"
    /// in its view, or the circular arrow beside its panel): the engine restarts it with its
    /// next tick, and its panel shows the fresh figures as soon as they come.
    pub(super) fn reset_char(&mut self, id: isize) {
        self.shared.lock().unwrap().reset = Some(id);
        self.overlay.reset_sent = Some((id, Instant::now()));
        self.overlay.reset_ask = None;
    }

    /// Starts the measurement of every character over at once ("Sitzung neu starten" above the
    /// overview); the panels show the fresh figures as soon as they come.
    pub(super) fn reset_all_chars(&mut self) {
        self.shared.lock().unwrap().reset_all = true;
        self.overlay.reset_all_sent = Some(Instant::now());
        self.overlay.reset_ask = None;
    }

    /// What happened on the small buttons: the eye folds the overlay away or back, the cross
    /// starts, follows and ends a move, the circular arrow starts the character over once it
    /// was clicked twice.
    fn overlay_events(&mut self, ctx: &egui::Context, events: Vec<(Target, Event)>) {
        for (target, e) in events {
            match e {
                Event::Reset => {
                    if let Target::Panel(id) = target {
                        if reset_confirmed(&mut self.overlay.reset_ask, id, Instant::now()) {
                            self.reset_char(id);
                        }
                        ctx.request_repaint();
                    }
                }
                Event::Toggle => {
                    self.overlay_move_end();
                    let mut s = self.notifier.state();
                    s.cfg.overlay.hidden = !s.cfg.overlay.hidden;
                    drop(s);
                    self.notifier.send(Cmd::Save);
                }
                Event::MoveStart(at) if self.overlay.moving.is_none() => {
                    #[cfg(windows)]
                    let at = win::cursor_px().unwrap_or(at);
                    let (panel, overview) = match target {
                        Target::Panel(id) => (self.panel_move(id), None),
                        Target::Overview => {
                            let k = ctx.input(|i| {
                                let native = i.raw.viewports.get(&overlay_id()).or(i.raw.viewports.get(&overview_handle_id())).and_then(|v| v.native_pixels_per_point);
                                native.or(i.viewport().native_pixels_per_point).unwrap_or(1.0)
                            }) * ctx.zoom_factor();
                            (None, self.overlay.overview_rect.map(|r| (r, k)))
                        }
                    };
                    if panel.is_some() || overview.is_some() {
                        self.overlay.moving = Some(Move { target, start: at, now: at, panel, overview });
                        ctx.request_repaint();
                    }
                }
                Event::MoveTo(at) => {
                    if let Some(m) = self.overlay.moving.as_mut().filter(|m| m.target == target) {
                        m.now = at;
                    }
                }
                Event::MoveEnd if self.overlay.moving.as_ref().is_some_and(|m| m.target == target) => self.overlay_move_end(),
                _ => {}
            }
        }
    }

    /// Ends a move: the place the overlay was dragged to is kept (all panels share it), unless
    /// the cross was only clicked.
    fn overlay_move_end(&mut self) {
        self.overlay_follow_pointer_final();
        let Some(m) = self.overlay.moving.take() else { return };
        let drag = self.overlay.drag.take();
        if m.is_click() {
            return;
        }
        match m.target {
            Target::Panel(_) => {
                if let Some((x, y)) = drag {
                    self.notifier.state().cfg.overlay.offset = Some([x, y]);
                    self.notifier.send(Cmd::Save);
                }
            }
            Target::Overview => {
                if let Some(r) = m.overview_rect() {
                    self.notifier.state().cfg.overlay.pos = Some([r.min.x.round(), r.min.y.round()]);
                    self.notifier.send(Cmd::Save);
                    self.overlay.moved = None;
                }
            }
        }
    }

    /// The pointer at the very end of a move (Windows: where it was let go).
    fn overlay_follow_pointer_final(&mut self) {
        #[cfg(windows)]
        if let (Some(m), Some(c)) = (self.overlay.moving.as_mut(), win::cursor_px()) {
            m.now = c;
        }
        if let Some(m) = self.overlay.moving.as_ref() {
            if let Target::Panel(_) = m.target {
                self.overlay.drag = m.panel.map(|p| p.at(m.delta()));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn overlay_contents(&mut self, ui: &mut egui::Ui, o: &OverlayConfig, rows: &[Row], total: usize, with_pots: (bool, bool, bool, bool), plan: Option<&PlanBlock>, spawn: Pos2, opened: Instant) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            // Closed by Windows (Alt+F4 while it had the focus): the same as the "×".
            self.overview_off();
            return;
        }
        ui.multiply_opacity(o.opacity_pct.clamp(40, 100) as f32 / 100.0);
        let panel = ui.max_rect().shrink(0.5);
        ui.painter().rect(panel, CornerRadius::same(10), Color32::from_rgba_unmultiplied(BG.r(), BG.g(), BG.b(), 232), Stroke::new(1.0, LINE), StrokeKind::Inside);
        let inner = panel.shrink(PAD);
        // Not click-through: the whole panel moves the window (Windows does the move), the "×" in
        // the corner switches the overlay off.
        let title_h = if plan.is_some() { PLAN_TITLE_H } else { HEAD_H };
        let close = Rect::from_center_size(Pos2::new(inner.right() - 7.0, inner.top() + title_h / 2.0), Vec2::splat(16.0));
        if !o.click_through {
            let drag = ui.interact(panel, ui.id().with("overlay_drag"), Sense::drag());
            let on_close = ctx.pointer_hover_pos().is_some_and(|p| close.contains(p));
            if drag.hovered() && !on_close {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }
            if drag.drag_started_by(egui::PointerButton::Primary) && !on_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            let x = ui.interact(close, ui.id().with("overlay_close"), Sense::click());
            let col = if x.hovered() { TEXT } else { MUTED };
            if x.hovered() {
                ui.painter().rect_filled(close, CornerRadius::same(4), LINE);
            }
            let (a, b) = (close.shrink(4.5).left_top(), close.shrink(4.5).right_bottom());
            ui.painter().line_segment([a, b], Stroke::new(1.4, col));
            ui.painter().line_segment([Pos2::new(a.x, b.y), Pos2::new(b.x, a.y)], Stroke::new(1.4, col));
            let tip = if o.per_client { tr!("Übersicht ausblenden") } else { tr!("Overlay ausschalten") };
            if x.on_hover_text(tip).clicked() {
                self.overview_off();
            }
            self.overlay_remember_position(&ctx, o, spawn, opened);
        }
        let p = ui.painter().clone();
        let tex = self.avatars(&ctx, rows, plan);
        // At the top: the next storage runs, else the name of the program.
        let head_w = inner.width() - if o.click_through { 0.0 } else { 22.0 };
        let title = if o.click_through { "Grindwatch" } else { tr!("Grindwatch · zum Verschieben ziehen") };
        let names = paint_overview(ui, &p, inner, rows, total, with_pots, plan, head_w, title, &tex);
        // Not click-through: a click on the name opens the character in the Landgris calculator.
        if !o.click_through {
            for (id, name_rect) in names {
                let hit = ui.interact(name_rect.expand(2.0), ui.id().with(("overlay_calc", id)), Sense::click());
                if hit.on_hover_text(tr!("Im Landgris Rechner öffnen")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.open_calculator(id);
                }
            }
        }
    }

    /// The portraits of the overview's characters and of the storage plan's chips, by game window id.
    fn avatars(&mut self, ctx: &egui::Context, rows: &[Row], plan: Option<&PlanBlock>) -> Avatars {
        let chips = plan.into_iter().flat_map(|b| b.runs.iter().flat_map(|r| r.chips.iter().map(|c| (c.id, &c.avatar))));
        let mut tex = Avatars::new();
        for (id, avatar) in rows.iter().map(|r| (r.id, &r.avatar)).chain(chips) {
            if !tex.contains_key(&id) {
                if let Some(t) = self.avatar_tex(ctx, id, avatar) {
                    tex.insert(id, t);
                }
            }
        }
        tex
    }

    /// The overview's "×": hides the overview and keeps the panels on the game windows, or
    /// switches the overlay off when the overview is all of it (it comes back as it was).
    fn overview_off(&mut self) {
        {
            let mut s = self.notifier.state();
            let cfg = &mut s.cfg.overlay;
            if cfg.per_client {
                cfg.overview = false;
            } else {
                cfg.on = false;
            }
        }
        self.notifier.send(Cmd::Save);
    }

    /// Keeps the place the player dragged the overlay to, once it stands still there.
    fn overlay_remember_position(&mut self, ctx: &egui::Context, o: &OverlayConfig, spawn: Pos2, opened: Instant) {
        let Some(outer) = ctx.input(|i| i.viewport().outer_rect) else { return };
        // The first moments after opening the window report its place unreliably on some systems.
        if opened.elapsed() < Duration::from_secs(1) {
            return;
        }
        let now = outer.min;
        let saved = o.pos.map(Pos2::from).unwrap_or(spawn);
        if (now - saved).length() < 1.0 {
            self.overlay.moved = None;
            return;
        }
        match self.overlay.moved {
            Some((at, since)) if (at - now).length() < 1.0 => {
                if since.elapsed() >= SETTLE {
                    self.notifier.state().cfg.overlay.pos = Some([now.x.round(), now.y.round()]);
                    self.notifier.send(Cmd::Save);
                    self.overlay.moved = None;
                }
            }
            _ => self.overlay.moved = Some((now, Instant::now())),
        }
        ctx.request_repaint_after(SETTLE);
    }

    /// winit makes a click-through window "layered" without setting the layered attributes, and
    /// Windows shows a layered window only once they are set. Sets them as they are (no colour key,
    /// no extra alpha), as GLFW does for the same switch. Only the overlay's own window is touched.
    #[cfg(windows)]
    fn overlay_layered(&mut self, click_through: bool) {
        if self.overlay.layered == Some(click_through) {
            return;
        }
        if !click_through {
            self.overlay.layered = Some(false);
            self.overlay.layered_tries = 0;
            return;
        }
        // The style changes with the next frames; give up after a while (nothing more to do then).
        self.overlay.layered_tries += 1;
        if win::show_layered(TITLE) || self.overlay.layered_tries > 240 {
            self.overlay.layered = Some(true);
            self.overlay.layered_tries = 0;
        }
    }
}

#[cfg(windows)]
mod win {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetCursorPos, GetLayeredWindowAttributes, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, IsWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
        GWL_EXSTYLE, LAYERED_WINDOW_ATTRIBUTES_FLAGS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW,
    };

    struct Find {
        pid: u32,
        title: Vec<u16>,
        found: Option<HWND>,
    }

    /// The window of this process with this title (never another program's window).
    fn own_window(title: &str) -> Option<HWND> {
        unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
            let f = &mut *(lp.0 as *mut Find);
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != f.pid {
                return BOOL(1);
            }
            let mut buf = [0u16; 64];
            let n = GetWindowTextW(h, &mut buf);
            if n > 0 && buf[..n as usize] == f.title[..] {
                f.found = Some(h);
                return BOOL(0);
            }
            BOOL(1)
        }
        let mut f = Find { pid: std::process::id(), title: title.encode_utf16().collect(), found: None };
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(&mut f as *mut Find as isize));
        }
        f.found
    }

    /// True once the overlay is layered and its attributes are set.
    pub fn show_layered(title: &str) -> bool {
        let Some(h) = own_window(title) else { return false };
        unsafe {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            if ex & WS_EX_LAYERED.0 == 0 {
                return false;
            }
            let (mut key, mut alpha, mut flags) = (COLORREF(0), 0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
            let _ = GetLayeredWindowAttributes(h, Some(&mut key), Some(&mut alpha), Some(&mut flags));
            SetLayeredWindowAttributes(h, key, alpha, flags).is_ok()
        }
    }

    /// Every window of the calling thread (the window thread, which owns all our windows) whose
    /// title starts with `prefix`: (title, handle). Windows of other threads are skipped, since
    /// reading their title would wait for that thread.
    pub fn own_windows(prefix: &str) -> Vec<(String, isize)> {
        struct All {
            pid: u32,
            tid: u32,
            prefix: String,
            found: Vec<(String, isize)>,
        }
        unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
            let f = &mut *(lp.0 as *mut All);
            let mut pid = 0u32;
            let tid = GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != f.pid || tid != f.tid {
                return BOOL(1);
            }
            let mut buf = [0u16; 96];
            let n = GetWindowTextW(h, &mut buf);
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            if title.starts_with(&f.prefix) {
                f.found.push((title, h.0 as isize));
            }
            BOOL(1)
        }
        let mut f = All { pid: std::process::id(), tid: unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }, prefix: prefix.to_string(), found: Vec::new() };
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(&mut f as *mut All as isize));
        }
        f.found
    }

    /// Whether the handle still is a window of this process.
    pub fn is_own(h: isize) -> bool {
        let h = HWND(h as *mut _);
        let mut pid = 0u32;
        unsafe { IsWindow(Some(h)).as_bool() && GetWindowThreadProcessId(h, Some(&mut pid)) != 0 && pid == std::process::id() }
    }

    /// Readies one of our windows on the game windows, a panel, a calculator button or its tip
    /// (our own window, `own_windows`): the layered attributes winit leaves unset (as
    /// `show_layered` does, once: they stay while the window is layered, and a panel or the tip
    /// always is; the button takes clicks and is not layered, it comes with `layered` already
    /// true), and the tool-window style, which keeps them out of Alt+Tab, with "no activate": a
    /// click on the button, or a stray one on a panel, never takes the focus from a game client.
    /// winit writes its own styles anew whenever such a window is shown or hidden, so the styles
    /// are checked every frame (one cheap read). True when nothing was missing.
    pub fn ready_panel(h: isize, layered: &mut bool) -> bool {
        if !is_own(h) {
            return true;
        }
        let hw = HWND(h as *mut _);
        let mut ready = true;
        unsafe {
            let ex = GetWindowLongPtrW(hw, GWL_EXSTYLE) as u32;
            if !*layered {
                ready = false;
                if ex & WS_EX_LAYERED.0 != 0 {
                    let (mut key, mut alpha, mut flags) = (COLORREF(0), 0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
                    let _ = GetLayeredWindowAttributes(hw, Some(&mut key), Some(&mut alpha), Some(&mut flags));
                    *layered = SetLayeredWindowAttributes(hw, key, alpha, flags).is_ok();
                }
            }
        }
        ready_button(h) && ready
    }

    /// Readies one of our small button windows beside the panels (our own window,
    /// `own_windows`): the tool-window style and "no activate" as for the panels (see
    /// `ready_panel`), so a click on a button reaches it while the game client keeps the focus.
    /// True when nothing was missing.
    pub fn ready_button(h: isize) -> bool {
        if !is_own(h) {
            return true;
        }
        let h = HWND(h as *mut _);
        unsafe {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            let want = WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0;
            if ex & want == want {
                return true;
            }
            SetWindowLongPtrW(h, GWL_EXSTYLE, (ex | want) as isize);
            let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            false
        }
    }

    /// Where the mouse pointer is, in screen pixels (the process is per-monitor DPI aware, so
    /// these are the same pixels as the game windows' places). Only reads.
    pub fn cursor_px() -> Option<(f32, f32)> {
        let mut p = POINT::default();
        unsafe { GetCursorPos(&mut p).ok()? };
        Some((p.x as f32, p.y as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_load_with_the_overlay_off() {
        // A Telegram block of an earlier version, without the overlay.
        let tg: grindwatch::config::TelegramConfig = serde_json::from_str(r#"{"token": "", "plan_show": false}"#).unwrap();
        assert_eq!(tg.overlay, OverlayConfig::default());
        assert!(!tg.overlay.on && tg.overlay.click_through && tg.overlay.pos.is_none());
        assert_eq!(tg.overlay.opacity_pct, 90);
        let moved = OverlayConfig { on: true, pos: Some([-1800.0, 240.0]), ..Default::default() };
        let back: OverlayConfig = serde_json::from_str(&serde_json::to_string(&moved).unwrap()).unwrap();
        assert_eq!(back, moved);
        let partial: OverlayConfig = serde_json::from_str(r#"{"on": true}"#).unwrap();
        assert!(partial.on && partial.click_through);
        // Files of the versions with the overview only: the panels on the game windows instead,
        // as the player asked for.
        assert!(partial.per_client && !partial.overview && partial.anchor == OverlayAnchor::TopCenter);
        // Files from before the redesign: the detailed panels with the calculator button.
        assert!(!partial.compact && partial.calc_button);
        let both = OverlayConfig { per_client: true, overview: true, anchor: OverlayAnchor::TopRight, ..Default::default() };
        let json = serde_json::to_string(&both).unwrap();
        assert!(json.contains(r#""anchor":"top_right""#), "{json}");
        assert_eq!(serde_json::from_str::<OverlayConfig>(&json).unwrap(), both);
        // A place a later version knows and this one does not: the default, the rest stays.
        let later: OverlayConfig = serde_json::from_str(r#"{"on": true, "anchor": "links_unten", "opacity_pct": 70}"#).unwrap();
        assert_eq!((later.anchor, later.opacity_pct), (OverlayAnchor::TopCenter, 70));
        // Files of the versions without the small buttons: shown, at the chosen place.
        assert!(!partial.hidden && partial.offset.is_none());
        let moved = OverlayConfig { on: true, hidden: true, offset: Some([40, -3]), ..Default::default() };
        let back: OverlayConfig = serde_json::from_str(&serde_json::to_string(&moved).unwrap()).unwrap();
        assert_eq!(back, moved);
    }

    #[test]
    fn a_move_with_the_cross() {
        let r = Rect::from_min_size(Pos2::new(100.0, 80.0), Vec2::new(310.0, 200.0));
        let mut m = Move { target: Target::Overview, start: (500.0, 300.0), now: (501.0, 301.0), panel: None, overview: Some((r, 2.0)) };
        assert!(m.is_click());
        m.now = (700.0, 260.0);
        assert!(!m.is_click());
        // Screen pixels at 200 %: half as many points.
        assert_eq!(m.overview_rect(), Some(r.translate(Vec2::new(100.0, -20.0))));
    }

    #[test]
    fn status_shows_problems_and_a_full_inventory() {
        let ok = (Tone::Good, "Läuft".to_string());
        assert_eq!(status_line(&ok, Some(true), Some(7200.0)), None);
        assert_eq!(status_line(&(Tone::Quiet, "Fenster minimiert".into()), Some(true), None), None);
        let off = status_line(&(Tone::Warn, "Autohunt aus".into()), Some(false), Some(0.0)).unwrap();
        assert_eq!(off, ("Autohunt aus".to_string(), WARN));
        let dc = status_line(&(Tone::Bad, "Verbindung getrennt seit 14:02".into()), Some(true), None).unwrap();
        assert_eq!(dc.1, BAD);
        assert_eq!(status_line(&ok, Some(true), Some(0.0)), Some(("Inventar voll".to_string(), BAD)));
        assert_eq!(status_line(&ok, Some(true), Some(1200.0)), Some(("Inventar voll in 20 min".to_string(), WARN)));
        // Autohunt off: nothing is picked up, the inventory does not fill.
        assert_eq!(status_line(&(Tone::Good, "Läuft".into()), Some(false), Some(60.0)), None);
    }

    fn run(from: f64, until: f64, chars: &[&str]) -> Run {
        Run { from, until, chars: chars.iter().map(|s| s.to_string()).collect(), everyone: false, before_sleep: false, before_woe: false, before_away: false, full_at_night: Vec::new() }
    }

    #[test]
    fn plan_at_the_top_like_the_overview() {
        let clock = |s: f64| format!("{:.0}", s / 60.0);
        // Names 10 points per character, chips 14 points more (no portraits here).
        let measure = |s: &str| s.chars().count() as f32 * 10.0;
        assert!(plan_block(&[], 0.0, &[], 300.0, clock, measure).is_none());
        let one = [run(-10.0, 3600.0, &["Sage"])];
        let b = plan_block(&one, 0.0, &[], 300.0, clock, measure).unwrap();
        assert_eq!(b.title, "Inventar entleeren");
        let r = &b.runs[0];
        assert_eq!((r.when.as_str(), r.fg, r.bg, r.side.as_str()), ("bis 60", BG, BASE, "noch 1:00 h"));
        assert_eq!((b.rows.clone(), b.height), (vec![0..1], PLAN_TITLE_H + PLAN_GAP + PLAN_LINE_H + CHIP_GAP + PLAN_LINE_H + PLAN_BOTTOM));
        // Two runs at most; the first one red in its last 15 minutes, the next one quiet.
        let names = ["Sage", "Knecht", "Lisel_Hexe", "Blauer_Mond", "Zwerg"];
        let three = [run(0.0, 600.0, &names), run(3600.0, 7200.0, &["Sage", "Knecht"]), run(9000.0, 9600.0, &["Zwerg"])];
        let b = plan_block(&three, 0.0, &[], 300.0, clock, measure).unwrap();
        assert_eq!(b.title, "Inventare entleeren");
        assert_eq!(b.runs.len(), 2);
        assert_eq!((b.runs[0].fg, b.runs[0].bg), (BG, BAD));
        assert_eq!((b.runs[1].when.as_str(), b.runs[1].fg, b.runs[1].bg), ("60–120", TEXT, LINE));
        // 270 points for the chips: 54 + 74 + 114 in the first row, the rest in the second.
        assert_eq!(b.rows, vec![0..3, 3..5]);
        assert_eq!(b.height, PLAN_TITLE_H + PLAN_GAP + PLAN_LINE_H + 2.0 * (CHIP_GAP + PLAN_LINE_H) + PLAN_BOTTOM + PLAN_GAP + 2.0 + PLAN_LINE_H);
    }

    #[test]
    fn the_arrow_wants_a_second_click() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut ask = None;
        assert!(!reset_confirmed(&mut ask, 7, t0));
        assert_eq!(ask.map(|a| a.0), Some(7));
        // Another panel's arrow: that one is armed instead, and its second click counts.
        assert!(!reset_confirmed(&mut ask, 8, t0 + s(1)));
        assert!(reset_confirmed(&mut ask, 8, t0 + s(5)));
        assert_eq!(ask, None);
        // Too late for the second click: armed anew.
        assert!(!reset_confirmed(&mut ask, 7, t0));
        assert!(!reset_confirmed(&mut ask, 7, t0 + RESET_CONFIRM + s(1)));
        assert!(reset_confirmed(&mut ask, 7, t0 + RESET_CONFIRM + s(2)));
    }

    #[test]
    fn chips_wrap_into_rows() {
        assert_eq!(chip_rows(&[], 100.0, 4.0), Vec::<Range<usize>>::new());
        assert_eq!(chip_rows(&[40.0, 40.0, 40.0], 100.0, 4.0), vec![0..2, 2..3]);
        assert_eq!(chip_rows(&[40.0, 56.0], 100.0, 4.0), vec![0..2]);
        // Too wide for any row: one of its own.
        assert_eq!(chip_rows(&[150.0, 20.0], 100.0, 4.0), vec![0..1, 1..2]);
    }
}
