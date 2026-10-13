//! The panels on the game windows: one small window of the tracker's own per game client,
//! placed inside that client's window and moving with it, with the character's EXP/h, weight,
//! HP and SP with its potions, and a warning line while something is wrong.
//!
//! GameGuard: the game windows are only looked at (where they are, whether they are minimized,
//! which window lies in front of them). Every change goes to our own panel windows, which are
//! always click-through and never take the focus.
//!
//! Each panel is a deferred viewport: it repaints only when its own content changes, not with
//! every frame of the main window (an immediate viewport, like the overview, repaints with each
//! of them), so ten panels stay cheap. A small watcher thread polls the game windows' places and
//! wakes the main window only when one moved, was minimized or got covered.

use super::{duration_short, inv_hint, pots_cell, reg, semi, status_line, text, text_width, weight_share, App, BAD, BG, HP, LINE, MUTED, SP, TEXT, WARN};
use crate::engine::{CharView, InvView, Tone};
use crate::platform::{self, ClientArea};
use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Vec2};
use grindwatch::config::{OverlayAnchor, OverlayConfig};
use grindwatch::util::fmt_compact;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Window title of a panel, followed by the game window's id. Our own windows are found by it
/// (Windows), see `super::win`.
pub(super) const TITLE_PREFIX: &str = "Grindwatch Overlay · ";

const PAD_X: f32 = 10.0;
const PAD_Y: f32 = 6.0;
/// Two columns: EXP/h over HP with the heal potions, weight over SP with the SP potions.
const COL_W: f32 = 152.0;
const COL_GAP: f32 = 14.0;
const WIDTH: f32 = 2.0 * PAD_X + 2.0 * COL_W + COL_GAP;
const LINE1_H: f32 = 18.0;
const LINE_GAP: f32 = 3.0;
const LINE2_H: f32 = 14.0;
const WARN_GAP: f32 = 2.0;
const WARN_H: f32 = 16.0;
const BAR_H: f32 = 5.0;
const ICON: f32 = 15.0;
const TRACK: Color32 = Color32::from_rgb(40, 43, 74);
/// HP and SP bars in steps of 2.5 %: a panel repaints for a visible change only. While fighting
/// they change all the time, so a change of the bars alone repaints at most this often.
const BAR_STEPS: f32 = 40.0;
const BARS_EVERY: Duration = Duration::from_millis(2000);

/// Gap between the panel and the edge of the game window, and the place below the minimap (top
/// right). The game draws its HUD in pixels of fixed size whatever the window size, so these are
/// screen pixels: the minimap, the coordinates, the map name and the buttons below it end about
/// 250 px below the top edge.
const EDGE: i32 = 6;
const EDGE_RIGHT: i32 = 10;
const BELOW_MINIMAP: i32 = 256;

/// The watcher looks this often while nothing changes, and faster while a window moves.
const WATCH_SLOW: Duration = Duration::from_millis(120);
const WATCH_FAST: Duration = Duration::from_millis(33);

/// One panel's potion count with the icon of the potion item, if known.
#[derive(Clone, PartialEq)]
struct Pots {
    count: String,
    color: Color32,
    icon: Option<egui::TextureId>,
}

/// Everything a panel shows, ready to paint. Compared with the last one to repaint only on change.
#[derive(Clone, PartialEq)]
struct Panel {
    /// EXP/h as text, its colour, and whether it is a rate (a "/h" follows).
    exp: (String, Color32, bool),
    weight: (String, Color32),
    /// HP and SP shares in steps (`BAR_STEPS`), unknown as `None`.
    hp: Option<f32>,
    sp: Option<f32>,
    /// Heal and SP potions, for characters whose autopot drinks them.
    heal: Option<Pots>,
    sp_pots: Option<Pots>,
    /// The two most urgent warnings (see `warnings`), none while all is well.
    warnings: Vec<(String, Color32)>,
    opacity: f32,
}

impl Panel {
    /// The same panel, or one that differs in its HP and SP bars only.
    fn same_but_bars(&self, other: &Panel) -> bool {
        Panel { hp: other.hp, sp: other.sp, ..self.clone() } == *other
    }

    fn size(&self) -> Vec2 {
        let warn = if self.warnings.is_empty() { 0.0 } else { WARN_GAP + WARN_H };
        Vec2::new(WIDTH, (2.0 * PAD_Y + LINE1_H + LINE_GAP + LINE2_H + warn).ceil())
    }
}

/// What a panel warns about, most urgent first: the problems of the status line (dead, autohunt
/// off, no EXP, disconnected, hanging client), potions running out, an inventory that is closed
/// or on another tab, and an inventory that is full or about to be. Red before yellow, else in
/// this order.
fn warnings(c: &CharView) -> Vec<(String, Color32)> {
    let mut found: Vec<(String, Color32)> = Vec::new();
    // The hunt's problems only (no full inventory yet: it comes last).
    if let Some(s) = status_line(&c.hunt, c.autohunt, None) {
        found.push(s);
    }
    for hp in [false, true] {
        let on = if hp { c.heal_on } else { c.pots_on || c.pots_dry };
        if on {
            found.extend(pots_warning(c, hp));
        }
    }
    if inv_hint(c).is_some() {
        let s = if c.inv_view == InvView::Closed { "Inventar zu: Pots und Gewicht unbekannt" } else { "Inventar nicht im Tab mit den Tränken" };
        found.push((s.to_string(), WARN));
    }
    let full = status_line(&(Tone::Good, String::new()), c.autohunt, c.weight_full_secs);
    match (full, c.weight) {
        (Some(s), _) => found.push(s),
        (None, Some(w)) if c.autohunt != Some(false) => match weight_share(w, c).1 {
            BAD => found.push(("Inventar fast voll".to_string(), BAD)),
            WARN => found.push(("Inventar bald voll".to_string(), WARN)),
            _ => {}
        },
        _ => {}
    }
    found.sort_by_key(|w| w.1 != BAD);
    found
}

/// Potions that run out within three hours or are gone, coloured like the overview's cells.
fn pots_warning(c: &CharView, hp: bool) -> Option<(String, Color32)> {
    let what = if hp { "Heal-Pots" } else { "SP-Pots" };
    if c.pots_dry && !hp {
        return Some(("SP leer: SP-Pots vermutlich alle".to_string(), BAD));
    }
    let (_, _, color, _) = pots_cell(c, hp);
    if color != BAD && color != WARN {
        return None;
    }
    let (count, rate, _) = if hp { c.heal } else { c.pots }?;
    if count == 0 {
        return Some((format!("{} alle", what), BAD));
    }
    let left = rate.filter(|r| *r > 0.0).map(|r| count as f64 / r * 3600.0)?;
    Some((format!("{} reichen noch ~{}", what, duration_short(left)), color))
}

fn steps(share: f64) -> f32 {
    (share.clamp(0.0, 1.0) as f32 * BAR_STEPS).round() / BAR_STEPS
}

/// Paints one panel into its window (called by egui for the panel's viewport).
fn paint(ui: &mut egui::Ui, p: &Panel) {
    ui.multiply_opacity(p.opacity);
    let painter = ui.painter().clone();
    let rect = ui.max_rect().shrink(0.5);
    // A warning tints the frame, so it is seen from the corner of the eye.
    let border = p.warnings.first().map_or(LINE, |w| w.1.gamma_multiply(0.8));
    painter.rect(rect, CornerRadius::same(9), Color32::from_rgba_unmultiplied(BG.r(), BG.g(), BG.b(), 236), Stroke::new(1.0, border), StrokeKind::Inside);
    let left = rect.left() + PAD_X;
    let right_col = left + COL_W + COL_GAP;
    let top = rect.top() + PAD_Y;

    let y1 = top + LINE1_H / 2.0;
    let (exp, color, per_h) = &p.exp;
    if *per_h {
        let e = text(&painter, Pos2::new(left, y1), Align2::LEFT_CENTER, exp, semi(13.5), *color, COL_W - 24.0);
        text(&painter, Pos2::new(e.right() + 1.5, y1 + 1.0), Align2::LEFT_CENTER, "/h", reg(10.5), MUTED, 20.0);
    } else {
        text(&painter, Pos2::new(left, y1), Align2::LEFT_CENTER, exp, reg(12.0), *color, COL_W);
    }
    let g = text(&painter, Pos2::new(right_col, y1 + 0.5), Align2::LEFT_CENTER, "Gewicht", reg(11.0), MUTED, 60.0);
    text(&painter, Pos2::new(g.right() + 5.0, y1), Align2::LEFT_CENTER, &p.weight.0, semi(13.0), p.weight.1, COL_W - g.width() - 5.0);

    let y2 = top + LINE1_H + LINE_GAP + LINE2_H / 2.0;
    vital(&painter, left, y2, "HP", p.hp, HP, p.heal.as_ref());
    vital(&painter, right_col, y2, "SP", p.sp, SP, p.sp_pots.as_ref());

    // The most urgent warning, and the next one beside it where it fits whole.
    let y3 = top + LINE1_H + LINE_GAP + LINE2_H + WARN_GAP + WARN_H / 2.0;
    let end = rect.right() - PAD_X;
    let mut x = left;
    for (k, (s, color)) in p.warnings.iter().enumerate() {
        if k > 0 && x + 11.0 + text_width(&painter, s, reg(11.5)) > end {
            break;
        }
        painter.circle_filled(Pos2::new(x + 3.0, y3), 3.0, *color);
        let t = text(&painter, Pos2::new(x + 11.0, y3), Align2::LEFT_CENTER, s, reg(11.5), *color, end - x - 11.0);
        x = t.right() + 14.0;
    }
}

/// "HP" or "SP", a thin bar like in the game, and the potion count with the potion's icon.
fn vital(p: &egui::Painter, x: f32, y: f32, label: &str, share: Option<f32>, color: Color32, pots: Option<&Pots>) {
    text(p, Pos2::new(x, y), Align2::LEFT_CENTER, label, semi(10.5), MUTED, 20.0);
    let bar_left = x + 19.0;
    let mut right = x + COL_W;
    if let Some(pots) = pots {
        let t = text(p, Pos2::new(right, y), Align2::RIGHT_CENTER, &pots.count, semi(12.5), pots.color, 46.0);
        right = t.left() - 3.0;
        match pots.icon {
            Some(icon) => {
                let r = Rect::from_center_size(Pos2::new(right - ICON / 2.0, y), Vec2::splat(ICON));
                p.image(icon, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                right = r.left() - 7.0;
            }
            None => {
                p.circle_filled(Pos2::new(right - 3.5, y), 3.0, color);
                right -= 14.0;
            }
        }
    }
    let bar = Rect::from_min_max(Pos2::new(bar_left, y - BAR_H / 2.0), Pos2::new(right.max(bar_left + 24.0), y + BAR_H / 2.0));
    p.rect_filled(bar, CornerRadius::same(2), TRACK);
    if let Some(s) = share {
        // Red below a quarter for HP, as in the overview.
        let fill = if color == HP && s < 0.25 { BAD } else { color };
        let w = bar.width() * s.clamp(0.0, 1.0);
        if w >= 1.0 {
            p.rect_filled(Rect::from_min_size(bar.min, Vec2::new(w, BAR_H)), CornerRadius::same(2), fill);
        }
    }
}

/// Top left corner of a panel of `size` screen pixels inside a game window's client area.
fn place(anchor: OverlayAnchor, a: ClientArea, size: (u32, u32)) -> (i32, i32) {
    let (aw, ah, w, h) = (a.w as i32, a.h as i32, size.0 as i32, size.1 as i32);
    let center = a.x + (aw - w) / 2;
    let (x, y) = match anchor {
        OverlayAnchor::TopCenter => (center, a.y + EDGE),
        // Above the EXP strip, which the game draws at the bottom edge.
        OverlayAnchor::BottomCenter => (center, a.y + ah - grindwatch::rozero::STRIP_H as i32 - EDGE - h),
        OverlayAnchor::TopRight => (a.x + aw - w - EDGE_RIGHT, a.y + BELOW_MINIMAP),
    };
    // Inside the client area, as far as it is large enough.
    (x.min(a.x + aw - w).max(a.x), y.min(a.y + ah - h).max(a.y))
}

/// Where a panel goes on the desktop (screen pixels), and whether it may be seen there: the game
/// window is not minimized and nothing else lies in front of it at that place.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    pos: (i32, i32),
    show: bool,
}

/// Where the panel of the game window `id` goes and whether it may show. Read-only queries.
fn locate(id: isize, anchor: OverlayAnchor, size: (u32, u32)) -> Option<Spot> {
    let area = platform::client_area(id)?;
    if area.minimized || area.w == 0 || area.h == 0 {
        return Some(Spot { pos: (area.x, area.y), show: false });
    }
    let pos = place(anchor, area, size);
    // Z-order: the panels are always on top (else the game window would hide them as soon as it
    // has the focus), so a panel would float over any program put in front of its game window.
    // Hence a panel shows only while its game window can be seen at the panel's place. This
    // asks Windows what lies in front there (read-only, see `area_covered`) instead of putting
    // the panel into the game window's z-order, which would mean owning or re-stacking against
    // the game window. Hiding only while another program has the focus would also hide the
    // panels of all the clients on a second monitor next to a browser.
    let show = !platform::area_covered(id, (pos.0, pos.1, size.0, size.1));
    Some(Spot { pos, show })
}

/// What the watcher looks at: the anchor, and per game window the size of its panel in screen
/// pixels.
#[derive(Clone, Default, PartialEq)]
struct Request {
    anchor: OverlayAnchor,
    panels: Vec<(isize, (u32, u32))>,
}

#[derive(Default)]
struct WatchShared {
    request: Mutex<Request>,
    spots: Mutex<HashMap<isize, Spot>>,
    stop: AtomicBool,
}

/// The thread that keeps an eye on the game windows' places for the panels.
struct Watcher {
    shared: Arc<WatchShared>,
    thread: Option<std::thread::Thread>,
}

impl Watcher {
    fn start(ctx: egui::Context) -> Self {
        let shared = Arc::new(WatchShared::default());
        let s = shared.clone();
        let handle = std::thread::Builder::new().name("overlay-watch".into()).spawn(move || watch(&s, &ctx)).ok();
        Self { shared, thread: handle.map(|h| h.thread().clone()) }
    }

    /// New windows or panel sizes: looked at right away.
    fn ask(&self, r: Request) {
        {
            let mut cur = self.shared.request.lock().unwrap();
            if *cur == r {
                return;
            }
            *cur = r;
        }
        if let Some(t) = &self.thread {
            t.unpark();
        }
    }

    fn spots(&self) -> HashMap<isize, Spot> {
        self.shared.spots.lock().unwrap().clone()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = &self.thread {
            t.unpark();
        }
    }
}

/// Looks at every game window a few times a second and wakes the main window when something
/// changed: a moved, minimized or covered window. No lock is held during the window queries.
fn watch(s: &WatchShared, ctx: &egui::Context) {
    let mut wait = Duration::ZERO;
    let mut calm = 0u32;
    loop {
        std::thread::park_timeout(wait);
        if s.stop.load(Ordering::Relaxed) {
            return;
        }
        let req = s.request.lock().unwrap().clone();
        let spots: HashMap<isize, Spot> = req.panels.iter().filter_map(|&(id, size)| Some((id, locate(id, req.anchor, size)?))).collect();
        let changed = {
            let mut cur = s.spots.lock().unwrap();
            let changed = *cur != spots;
            *cur = spots;
            changed
        };
        if changed {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            (wait, calm) = (WATCH_FAST, 0);
        } else {
            calm += 1;
            // A dragged window stops for a moment now and then: stay quick a little longer.
            if calm > 15 {
                wait = WATCH_SLOW;
            }
        }
    }
}

/// One panel's window as last shown.
#[derive(Default)]
struct Shown {
    /// The newest content (what the window paints when it repaints), and the content and time of
    /// the last repaint asked for.
    panel: Option<Arc<Panel>>,
    painted: Option<(Arc<Panel>, Instant)>,
    /// Where it stands (points of its monitor), once it could be placed.
    pos: Option<Pos2>,
    visible: bool,
    /// The place it was put right for after its window stood elsewhere (see below).
    fixed_for: Option<Pos2>,
    /// Its window (Windows), found by its title, whether its layered attributes are set, and how
    /// many frames in a row it was missing or needed its styles set again.
    #[cfg(windows)]
    hwnd: Option<isize>,
    #[cfg(windows)]
    layered: bool,
    #[cfg(windows)]
    tries: u32,
}

/// The panels' state in the main window. Dropping it stops the watcher; the panel windows close
/// with the next frame, which no longer shows them.
pub(super) struct ClientOverlays {
    watcher: Watcher,
    shown: HashMap<isize, Shown>,
    #[cfg(windows)]
    searched: Option<Instant>,
}

impl ClientOverlays {
    fn new(ctx: &egui::Context) -> Self {
        Self {
            watcher: Watcher::start(ctx.clone()),
            shown: HashMap::new(),
            #[cfg(windows)]
            searched: None,
        }
    }
}

fn viewport_id(id: isize) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("grindwatch_client_overlay", id))
}

impl App {
    /// The panel of one character, with the potion icons as textures of the main window (the
    /// panels share them).
    fn client_panel(&mut self, ctx: &egui::Context, c: &CharView, opacity: f32) -> Panel {
        let exp = match c.base_per_h {
            Some(v) if c.rate_estimated => (format!("≈ {}", fmt_compact(v)), MUTED, true),
            Some(v) => (fmt_compact(v), super::BASE, true),
            None => ("EXP/h misst…".to_string(), MUTED, false),
        };
        let weight = match c.weight {
            Some(w) => {
                let (share, color) = weight_share(w, c);
                (format!("{:.0} %", share * 100.0), if color == MUTED { TEXT } else { color })
            }
            None => ("–".to_string(), MUTED),
        };
        let mut pots = |hp: bool| {
            let (count, _, color, _) = pots_cell(c, hp);
            let items = if hp { &c.heal_items } else { &c.pot_items };
            // The item the character has most of stands for its potions.
            let icon = items.iter().filter(|p| !p.removed).filter_map(|p| Some((p.count.unwrap_or(0), &p.sig, p.icon.as_ref()?))).max_by_key(|p| p.0);
            let icon = icon.map(|(_, sig, img)| self.pot_icon(ctx, sig, img).id());
            Pots { count, color, icon }
        };
        let heal = c.heal_on.then(|| pots(true));
        let sp_pots = (c.pots_on || c.pots_dry).then(|| pots(false));
        Panel {
            exp,
            weight,
            hp: c.hp.map(|v| steps(v.share())),
            sp: c.sp.map(|v| steps(v.share())),
            heal,
            sp_pots,
            warnings: warnings(c).into_iter().take(2).collect(),
            opacity,
        }
    }

    /// The panels on the game windows, while they are switched on. Called every frame of the main
    /// window, which the engine and the watcher wake when something changed.
    pub(super) fn client_overlays(&mut self, ctx: &egui::Context, views: &[CharView], o: &OverlayConfig) {
        if !(o.on && o.per_client) {
            self.overlay.clients = None;
            return;
        }
        let opacity = o.opacity_pct.clamp(40, 100) as f32 / 100.0;
        let panels: Vec<(isize, Panel)> = views.iter().map(|c| (c.id, self.client_panel(ctx, c, opacity))).collect();
        let mut clients = self.overlay.clients.take().unwrap_or_else(|| ClientOverlays::new(ctx));
        // Screen pixels per point of each panel's window (its monitor), or of the main window for
        // one not open yet.
        let main_ppp = ctx.input(|i| i.viewport().native_pixels_per_point).unwrap_or(1.0) * ctx.zoom_factor();
        let ppp = |vid: egui::ViewportId| ctx.input(|i| i.raw.viewports.get(&vid).and_then(|v| v.native_pixels_per_point)).map_or(main_ppp, |p| p * ctx.zoom_factor());
        let sized: Vec<(isize, Vec2, f32)> = panels.iter().map(|(id, p)| (*id, p.size(), ppp(viewport_id(*id)))).collect();
        let request = Request { anchor: o.anchor, panels: sized.iter().map(|&(id, s, k)| (id, ((s.x * k).ceil() as u32, (s.y * k).ceil() as u32))).collect() };
        clients.watcher.ask(request);
        let spots = clients.watcher.spots();
        clients.shown.retain(|id, _| spots.contains_key(id) && panels.iter().any(|p| p.0 == *id));
        for ((id, panel), (_, size, k)) in panels.into_iter().zip(sized) {
            // Not looked at yet, or the game window is gone: no window (yet).
            let Some(spot) = spots.get(&id).copied() else { continue };
            let st = clients.shown.entry(id).or_default();
            if spot.show {
                st.pos = Some(Pos2::new(spot.pos.0 as f32 / k, spot.pos.1 as f32 / k));
            }
            // Never seen yet (minimized since the start): its window opens once it can be seen.
            let Some(pos) = st.pos else { continue };
            let visible = spot.show && (!o.only_warnings || !panel.warnings.is_empty());
            let vid = viewport_id(id);
            let builder = egui::ViewportBuilder::default()
                .with_title(format!("{}{:x}", TITLE_PREFIX, id))
                .with_decorations(false)
                .with_transparent(true)
                .with_always_on_top()
                .with_taskbar(false)
                .with_resizable(false)
                // Never the focus, never a click: everything goes to the game below.
                .with_active(false)
                .with_mouse_passthrough(true)
                .with_position(pos)
                .with_inner_size(size)
                .with_visible(visible);
            let panel = Arc::new(panel);
            let draw = panel.clone();
            ctx.show_viewport_deferred(vid, builder, move |ui, _| paint(ui, &draw));
            // Repainted when it comes into view and when its content changed; the bars alone
            // now and then (see `BARS_EVERY`).
            let due = match &st.painted {
                _ if !st.visible => true,
                None => true,
                Some((old, _)) if **old == *panel => false,
                Some((old, at)) if old.same_but_bars(&panel) => at.elapsed() >= BARS_EVERY,
                Some(_) => true,
            };
            if visible && due {
                ctx.request_repaint_of(vid);
                st.painted = Some((panel.clone(), Instant::now()));
            }
            st.panel = Some(panel);
            st.visible = visible;
            // A window opened on another monitor than the main window may land elsewhere than
            // asked (points convert by the monitor it opens on); put it right once per place.
            let outer = ctx.input(|i| i.raw.viewports.get(&vid).and_then(|v| v.outer_rect));
            if let Some(outer) = outer.filter(|_| visible && st.fixed_for != Some(pos)) {
                if (outer.min - pos).length() > 1.5 {
                    ctx.send_viewport_cmd_to(vid, egui::ViewportCommand::OuterPosition(pos));
                }
                st.fixed_for = Some(pos);
            }
        }
        #[cfg(windows)]
        Self::client_windows_ready(ctx, &mut clients);
        self.overlay.clients = Some(clients);
    }

    /// Readies our own panel windows (Windows): see `super::win::ready_panel`. Their windows are
    /// found by title once, then only checked.
    #[cfg(windows)]
    fn client_windows_ready(ctx: &egui::Context, clients: &mut ClientOverlays) {
        // Only panels whose window was asked for (a panel never seen yet has none).
        let missing = clients.shown.values().any(|s| s.panel.is_some() && s.hwnd.is_none_or(|h| !super::win::is_own(h)));
        if missing && clients.searched.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
            clients.searched = Some(Instant::now());
            let found = super::win::own_windows(TITLE_PREFIX);
            for (id, s) in clients.shown.iter_mut() {
                let title = format!("{}{:x}", TITLE_PREFIX, id);
                let hwnd = found.iter().find(|(t, _)| *t == title).map(|(_, h)| *h);
                if hwnd != s.hwnd {
                    (s.hwnd, s.layered) = (hwnd, false);
                }
            }
        }
        let mut again = false;
        for s in clients.shown.values_mut().filter(|s| s.panel.is_some()) {
            let ready = match s.hwnd {
                Some(h) => super::win::ready_panel(h, &mut s.layered),
                None => false,
            };
            s.tries = if ready { 0 } else { s.tries + 1 };
            // A window just opened, or winit set its styles anew when the panel was shown or
            // hidden: look again soon, for a few seconds at most (then with the next frames).
            again |= !ready && s.tries <= 50;
        }
        if again {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: i32, y: i32, w: u32, h: u32) -> ClientArea {
        ClientArea { x, y, w, h, minimized: false }
    }

    #[test]
    fn panel_places_in_the_game_window() {
        let a = area(100, 50, 1920, 1440);
        let size = (338, 47);
        assert_eq!(place(OverlayAnchor::TopCenter, a, size), (100 + (1920 - 338) / 2, 50 + EDGE));
        // Above the EXP strip at the bottom edge.
        assert_eq!(place(OverlayAnchor::BottomCenter, a, size), (100 + (1920 - 338) / 2, 50 + 1440 - 24 - EDGE - 47));
        assert_eq!(place(OverlayAnchor::TopRight, a, size), (100 + 1920 - 338 - EDGE_RIGHT, 50 + BELOW_MINIMAP));
        // A window smaller than the panel: its top left corner, never outside to the left or top.
        let small = area(-500, 10, 300, 200);
        assert_eq!(place(OverlayAnchor::TopRight, small, size), (-500, 10 + 200 - 47));
        assert_eq!(place(OverlayAnchor::TopCenter, small, size), (-500, 10 + EDGE));
        // Twice the pixels (a monitor at 200 %): still centred, the HUD gaps stay in pixels.
        assert_eq!(place(OverlayAnchor::TopCenter, a, (676, 94)).0, 100 + (1920 - 676) / 2);
    }

    #[test]
    fn panel_grows_by_the_warning_line() {
        let mut p = Panel {
            exp: ("8,8 M".into(), super::super::BASE, true),
            weight: ("54 %".into(), TEXT),
            hp: Some(1.0),
            sp: Some(0.5),
            heal: None,
            sp_pots: None,
            warnings: Vec::new(),
            opacity: 1.0,
        };
        let plain = p.size();
        let bars = Panel { hp: Some(0.25), sp: None, ..p.clone() };
        assert!(p.same_but_bars(&bars) && bars.same_but_bars(&p) && p.same_but_bars(&p));
        let weight = Panel { weight: ("55 %".into(), WARN), ..bars.clone() };
        assert!(!p.same_but_bars(&weight));
        p.warnings = vec![("Autohunt aus".into(), WARN), ("Inventar bald voll".into(), WARN)];
        assert!(!p.same_but_bars(&bars));
        assert_eq!(p.size().x, plain.x);
        assert_eq!(p.size().y, plain.y + WARN_GAP + WARN_H);
        assert!(plain.y <= 50.0 && plain.x < 360.0, "{plain:?}");
    }

    #[test]
    fn bars_change_in_visible_steps_only() {
        assert_eq!(steps(0.501), steps(0.499));
        assert_ne!(steps(0.50), steps(0.53));
        assert_eq!(steps(1.7), 1.0);
        assert_eq!(steps(-0.2), 0.0);
    }

    fn char_view() -> CharView {
        CharView {
            name: "Lisel_Hexe".into(),
            autohunt: Some(true),
            hunt: (Tone::Good, "Läuft".into()),
            inv_view: InvView::Potions,
            weight_warn: 0.66,
            weight_soon: 0.55,
            weight_full: 0.68,
            ..Default::default()
        }
    }

    #[test]
    fn warnings_most_urgent_first() {
        let w = |s: &str, c: Color32| (s.to_string(), c);
        let mut c = char_view();
        assert_eq!(warnings(&c), vec![]);
        // SP potions for 40 minutes: red.
        c.pots_on = true;
        c.pots = Some((100, Some(150.0), 5.0));
        assert_eq!(warnings(&c), vec![w("SP-Pots reichen noch ~40 min", BAD)]);
        // A yellow problem of the hunt comes after a red one.
        c.hunt = (Tone::Warn, "Autohunt aus".into());
        assert_eq!(warnings(&c), vec![w("SP-Pots reichen noch ~40 min", BAD), w("Autohunt aus", WARN)]);
        c.pots = Some((1000, Some(150.0), 5.0));
        assert_eq!(warnings(&c), vec![w("Autohunt aus", WARN)]);
        c.hunt = (Tone::Good, "Läuft".into());
        assert_eq!(warnings(&c), vec![]);
        // Gone, and dry with the inventory closed.
        c.heal_on = true;
        c.heal = Some((0, Some(50.0), 3.0));
        assert_eq!(warnings(&c), vec![w("Heal-Pots alle", BAD)]);
        c.heal_on = false;
        c.pots_dry = true;
        assert_eq!(warnings(&c), vec![w("SP leer: SP-Pots vermutlich alle", BAD)]);
        c.pots_dry = false;
        // The inventory on another tab for a while.
        c.inv_view = InvView::OtherTab;
        c.inv_since = 120.0;
        assert_eq!(warnings(&c), vec![w("Inventar nicht im Tab mit den Tränken", WARN)]);
        c.inv_view = InvView::Potions;
        // Full in 20 minutes; almost full without a forecast; nothing while autohunt is off.
        c.weight_full_secs = Some(1200.0);
        assert_eq!(warnings(&c), vec![w("Inventar voll in 20 min", WARN)]);
        c.weight_full_secs = None;
        c.weight = Some((1680, 2400, 5.0));
        assert_eq!(warnings(&c), vec![w("Inventar fast voll", BAD)]);
        c.autohunt = Some(false);
        assert_eq!(warnings(&c), vec![]);
    }
}
