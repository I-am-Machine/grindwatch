//! The marks of mini bosses left alive (see `grindwatch::bossmarks`) on the game's minimap: a ring
//! where the mini boss was, on the minimap of every client on that map (the user, 29.11.2026: "ich
//! wollte eine markierung als overlay auf der minimap"; "bis man die dann wieder gesehen hat soll
//! eine markierung da bleiben").
//!
//! One small window of ours per such client, exactly over its minimap square, transparent and
//! never in the way: every click goes through to the game, it never takes the focus, and it
//! shows only while the game window can be seen there. It exists only while a mark lies on the
//! client's map, so it costs nothing the rest of the time. Its own switch (`bossmarks::overlay_on`,
//! on unless turned off on the MVP page).
//!
//! Where the minimap is comes from the engine's full scans (`CharView::minimap_at`, client pixels
//! with the game's UI scaling undone); the window goes there in screen pixels of the client area.
//! The minimap shows the whole map, so the ring stands still on it while the character walks.
//! GameGuard: the game window is only looked at (its place, what lies in front of it).

use super::{keeper, App};
use crate::engine::CharView;
use crate::platform::{self, ClientArea};
use eframe::egui::{self, Color32, Pos2, Stroke, Vec2};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Window title of a ring window, followed by the game window's id (found by it, see `win`).
const TITLE_PREFIX: &str = "Grindwatch Minimap · ";
/// The minimap square, client pixels.
const SIDE: f32 = 128.0;
/// How often the game windows' places are asked while rings show (the main window's frames come
/// at least every half second).
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// The ring: its radius and line, in minimap pixels (scaled with the minimap).
const RING: f32 = 6.0;
const RING_LINE: f32 = 2.0;
const RING_COLOR: Color32 = Color32::from_rgb(255, 214, 64);
const RING_DARK: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 200);

/// The ring windows while they show.
#[derive(Default)]
pub(super) struct Markers {
    shown: HashMap<isize, Marker>,
    #[cfg(windows)]
    searched: Option<Instant>,
}

/// One game window's ring window.
#[derive(Default)]
struct Marker {
    /// Where the window stands and its size (points of its monitor), once it could be placed.
    rect: Option<(Pos2, Vec2)>,
    /// The game window can be seen at the minimap.
    visible: bool,
    /// When its place was last asked.
    looked: Option<Instant>,
    /// The rings it was last painted with (minimap pixels).
    painted: Option<Arc<Vec<(f32, f32)>>>,
    #[cfg(windows)]
    hwnd: Option<isize>,
    #[cfg(windows)]
    layered: bool,
    #[cfg(windows)]
    tries: u32,
}

fn viewport_id(id: isize) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("grindwatch_minimap_marks", id))
}

fn title(id: isize) -> String {
    format!("{TITLE_PREFIX}{id:x}")
}

/// A ring window over a game window that never takes the focus: borderless, transparent, always
/// on top, not in the taskbar, every click going through to the game below.
fn ring_window(title: String, pos: Pos2, size: Vec2, visible: bool) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(title)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        .with_active(false)
        .with_mouse_passthrough(true)
        .with_position(pos)
        .with_inner_size(size)
        .with_visible(visible)
}

/// Where the minimap of a game window is on the screen: its top left corner and its side (screen
/// pixels), from the client area `area`, the size of the engine's pictures of it (`picture`, the
/// game's UI scaling undone) and the minimap's corner in them (`at`).
pub(super) fn minimap_on_screen(area: ClientArea, picture: (u32, u32), at: (u32, u32)) -> Option<(i32, i32, u32)> {
    if area.minimized || area.w == 0 || area.h == 0 || picture.0 == 0 || picture.1 == 0 {
        return None;
    }
    let (kx, ky) = (area.w as f32 / picture.0 as f32, area.h as f32 / picture.1 as f32);
    Some((area.x + (at.0 as f32 * kx).round() as i32, area.y + (at.1 as f32 * ky).round() as i32, (SIDE * kx).round() as u32))
}

/// The rings in a ring window: each a dark ring under a gold one with a dot in its middle, so it
/// shows on light and dark minimaps alike and does not look like the game's own marks (red dots,
/// party squares, the white arrow).
fn paint(ui: &mut egui::Ui, rings: &[(f32, f32)]) {
    let rect = ui.max_rect();
    let k = rect.width() / SIDE;
    let p = ui.painter();
    for &(x, y) in rings {
        let c = rect.min + Vec2::new(x, y) * k;
        p.circle_stroke(c, RING * k, Stroke::new((RING_LINE + 1.6) * k, RING_DARK));
        p.circle_stroke(c, RING * k, Stroke::new(RING_LINE * k, RING_COLOR));
        p.circle_filled(c, 1.5 * k, RING_COLOR);
    }
}

impl App {
    /// The ring windows of this frame: one over the minimap of every game window whose map has a
    /// mark that knows where it goes (`Mark::on_minimap`), while the switch is on.
    pub(super) fn minimap_marks(&mut self, ctx: &egui::Context, views: &[CharView]) {
        let wanted: Vec<(isize, (u32, u32), (u32, u32), Vec<(f32, f32)>)> = if grindwatch::bossmarks::overlay_on() {
            let book = grindwatch::bossmarks::book();
            views
                .iter()
                .filter_map(|c| {
                    let map = c.map.as_deref()?;
                    let (picture, at) = c.minimap_at?;
                    let rings: Vec<(f32, f32)> = book.on_map(map).filter_map(|m| m.on_minimap()).collect();
                    (!rings.is_empty()).then_some((c.id, picture, at, rings))
                })
                .collect()
        } else {
            Vec::new()
        };
        let markers = &mut self.markers;
        // A window not asked for in a frame closes.
        markers.shown.retain(|id, _| wanted.iter().any(|w| w.0 == *id));
        if wanted.is_empty() {
            return;
        }
        // eframe runs the main window's frames while it is minimized only with another window.
        keeper(ctx);
        let main_ppp = ctx.input(|i| i.viewport().native_pixels_per_point).unwrap_or(1.0) * ctx.zoom_factor();
        let ppp = |vid: egui::ViewportId| ctx.input(|i| i.raw.viewports.get(&vid).and_then(|v| v.native_pixels_per_point)).map_or(main_ppp, |p| p * ctx.zoom_factor());
        for (id, picture, at, rings) in wanted {
            let vid = viewport_id(id);
            let st = markers.shown.entry(id).or_default();
            if st.looked.is_none_or(|t| t.elapsed() >= LOOK_EVERY) {
                st.looked = Some(Instant::now());
                match platform::client_area(id).and_then(|a| minimap_on_screen(a, picture, at)) {
                    Some((x, y, side)) => {
                        let k = ppp(vid);
                        st.rect = Some((Pos2::new(x as f32 / k, y as f32 / k), Vec2::splat(side as f32 / k)));
                        // Always on top: shown only while the game can be seen there.
                        st.visible = !platform::area_covered(id, (x, y, side, side));
                    }
                    None => st.visible = false,
                }
            }
            let Some((pos, size)) = st.rect else { continue };
            let rings = Arc::new(rings);
            let draw = rings.clone();
            ctx.show_viewport_deferred(vid, ring_window(title(id), pos, size, st.visible), move |ui, _| paint(ui, &draw));
            if st.painted.as_ref() != Some(&rings) {
                ctx.request_repaint_of(vid);
                st.painted = Some(rings);
            }
        }
        #[cfg(windows)]
        if Self::markers_ready(markers) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        ctx.request_repaint_after(LOOK_EVERY);
    }

    /// Readies the ring windows (Windows): layered for the clicks to go through, no focus, not in
    /// Alt+Tab (see `win::ready`). Their windows are found by title, then only checked. True while
    /// one is not ready yet.
    #[cfg(windows)]
    fn markers_ready(markers: &mut Markers) -> bool {
        let lost = |m: &Marker| m.rect.is_some() && m.hwnd.is_none_or(|h| !win::is_own(h));
        if markers.shown.values().any(lost) && markers.searched.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
            markers.searched = Some(Instant::now());
            let found = win::own_windows(TITLE_PREFIX);
            for (id, m) in markers.shown.iter_mut() {
                let hwnd = found.iter().find(|(t, _)| *t == title(*id)).map(|(_, h)| *h);
                if hwnd != m.hwnd {
                    (m.hwnd, m.layered) = (hwnd, false);
                }
            }
        }
        let mut again = false;
        for m in markers.shown.values_mut().filter(|m| m.rect.is_some()) {
            let ready = m.hwnd.is_some_and(|h| win::ready(h, &mut m.layered));
            m.tries = if ready { 0 } else { m.tries + 1 };
            again |= !ready && m.tries <= 50;
        }
        again
    }
}

#[cfg(windows)]
mod win {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetLayeredWindowAttributes, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, IsWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE,
        LAYERED_WINDOW_ATTRIBUTES_FLAGS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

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

    /// Readies a ring window (our own window, `own_windows`): the layered attributes winit leaves
    /// unset (once: they stay while the window is layered, and a ring window always is), and the
    /// tool-window style, which keeps it out of Alt+Tab, with "no activate": a stray click never
    /// takes the focus from a game client. winit writes its own styles anew whenever such a
    /// window is shown or hidden, so the styles are checked every frame (one cheap read). True
    /// when nothing was missing.
    pub fn ready(h: isize, layered: &mut bool) -> bool {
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
            let want = WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0;
            if ex & want != want {
                ready = false;
                SetWindowLongPtrW(hw, GWL_EXSTYLE, (ex | want) as isize);
                let _ = SetWindowPos(hw, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            }
        }
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: i32, y: i32, w: u32, h: u32) -> ClientArea {
        ClientArea { x, y, w, h, minimized: false }
    }

    /// The minimap of a game window on the screen: at its place in the client area, scaled where
    /// the game stretches its picture (UI scaling), nowhere while minimized.
    #[test]
    fn the_ring_window_lies_on_the_minimap() {
        assert_eq!(minimap_on_screen(area(100, 50, 1920, 1440), (1920, 1440), (1776, 16)), Some((1876, 66, 128)));
        // The game draws at 1536 x 1152 and stretches to 1920 x 1440: everything a quarter bigger.
        assert_eq!(minimap_on_screen(area(0, 0, 1920, 1440), (1536, 1152), (1392, 16)), Some((1740, 20, 160)));
        assert_eq!(minimap_on_screen(ClientArea { minimized: true, ..area(0, 0, 1920, 1440) }, (1920, 1440), (1776, 16)), None);
        assert_eq!(minimap_on_screen(area(0, 0, 1920, 1440), (0, 0), (1776, 16)), None);
    }

    /// The ring drawn where the mark says (`GRINDWATCH_UI_SHOT=<file.png>` gives
    /// `<file>.minimapring.png`): gold around the place, nothing far from it.
    #[test]
    fn the_ring_is_drawn_at_its_place() {
        let mut origin = Pos2::ZERO;
        let img = super::super::market_ui::draw_offscreen(160.0, 2, |ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(SIDE), egui::Sense::hover());
            origin = r.min;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
            paint(&mut child, &[(40.0, 90.0)]);
        });
        if let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") {
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("minimapring.png"), &img).unwrap();
        }
        let gold: Vec<(f32, f32)> = (0..img.h)
            .flat_map(|y| (0..img.w).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let i = ((y * img.w + x) * 4) as usize;
                img.data[i] > 200 && img.data[i + 1] > 160 && img.data[i + 2] < 120
            })
            .map(|(x, y)| (x as f32 + 0.5, y as f32 + 0.5))
            .collect();
        assert!(gold.len() > 20, "{} gold pixels", gold.len());
        let n = gold.len() as f32;
        let (cx, cy) = (gold.iter().map(|p| p.0).sum::<f32>() / n, gold.iter().map(|p| p.1).sum::<f32>() / n);
        assert!((cx - (origin.x + 40.0)).abs() < 1.5 && (cy - (origin.y + 90.0)).abs() < 1.5, "ring around {cx} {cy}, origin {origin:?}");
        // Nothing gold farther than the ring reaches.
        assert!(gold.iter().all(|&(x, y)| (x - origin.x - 40.0).hypot(y - origin.y - 90.0) <= RING + RING_LINE + 2.0));
    }
}
