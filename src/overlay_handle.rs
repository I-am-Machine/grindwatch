//! The small buttons beside an overlay window: an eye that folds the overlay away and brings it
//! back, a cross to drag it to another place, and beside a panel on a game window a circular
//! arrow that starts the character's measurement over (`Look::reset`; the main window asks for a
//! second click and shows a tip under it, see `client_overlay.rs`).
//!
//! The panels on the game windows (and usually the overview) let every click through to the
//! game, so they cannot have buttons of their own. The buttons are a tiny window of the tracker's
//! own next to them that does take clicks but, like the panels, never takes the focus from a game
//! client (see `super::win::ready_button`). Each is a deferred viewport: it repaints only when
//! hovered or clicked or when its look changed, not with every frame of the main window.
//!
//! While the cross is held down the main window moves the overlay along with the pointer. winit
//! captures the mouse for the window the button was pressed on, so the release comes back here
//! even when the pointer left the strip on the way.

use super::super::reset_arrow;
use super::{BG, JOB, LINE, MUTED, TEXT, WARN};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The strip's height in points; it holds its buttons side by side, the eye left of the cross,
/// with the circular arrow between them on a panel's strip (the overview's has none). A row
/// beside the single line ("kompakt") is no higher than the line itself.
pub(super) const HEIGHT: f32 = 22.0;
pub(super) fn size(with_reset: bool) -> Vec2 {
    let buttons = if with_reset { 3.0 } else { 2.0 };
    Vec2::new(buttons * (BTN + INSET) + INSET, HEIGHT)
}
/// Gap between the strip and the window it belongs to, in points.
pub(super) const GAP: f32 = 3.0;
const BTN: f32 = 18.0;
const INSET: f32 = 2.0;

/// Window title of a strip, followed by what it belongs to. Our own windows are found by it
/// (Windows), see `super::win`.
pub(super) const TITLE_PREFIX: &str = "Grindwatch Overlay-Knöpfe · ";

/// What happened on a strip, for the main window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Event {
    /// The eye: fold the overlay away, or show it again.
    Toggle,
    /// The cross was pressed: a move starts with the pointer here (screen pixels).
    MoveStart((f32, f32)),
    /// The pointer during the move (screen pixels).
    MoveTo((f32, f32)),
    /// The button was let go.
    MoveEnd,
    /// The circular arrow was clicked: start the character's measurement over (the main window
    /// asks for a second click first).
    Reset,
}

/// Shared between the main window and the strip's window.
#[derive(Default)]
struct Shared {
    events: Mutex<Vec<Event>>,
    moving: AtomicBool,
    /// The mouse is on the circular arrow (the main window shows its tip).
    reset_hover: AtomicBool,
}

impl Shared {
    fn push(&self, e: Event) {
        let mut ev = self.events.lock().unwrap();
        // One pointer position is enough: the newest.
        if let (Event::MoveTo(_), Some(Event::MoveTo(_))) = (e, ev.last()) {
            ev.pop();
        }
        ev.push(e);
    }
}

/// What a strip shows. A change repaints it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Look {
    /// The overlay is folded away: the eye then shows it again.
    pub hidden: bool,
    pub opacity: f32,
    /// The strip has the circular arrow (a panel's), and whether it waits for the second click.
    pub reset: Option<bool>,
}

/// One strip in the main window.
#[derive(Default)]
pub(super) struct Handle {
    shared: Arc<Shared>,
    painted: Option<Look>,
    pub visible: bool,
    /// Where it stood when it was last shown (points of its monitor).
    pub pos: Option<Pos2>,
    /// The place it was put right for after its window stood elsewhere (see `show`).
    fixed_for: Option<Pos2>,
    /// Its window (Windows), found by its title, and how many frames in a row it was missing or
    /// needed its styles set again.
    #[cfg(windows)]
    pub hwnd: Option<isize>,
    #[cfg(windows)]
    pub tries: u32,
}

impl Handle {
    /// What happened since the last call.
    pub fn events(&self) -> Vec<Event> {
        std::mem::take(&mut *self.shared.events.lock().unwrap())
    }

    /// The main window ended a move by itself (the strip went away meanwhile).
    pub fn stop_moving(&self) {
        self.shared.moving.store(false, Ordering::Relaxed);
    }

    /// The mouse is on the circular arrow.
    pub fn reset_hovered(&self) -> bool {
        self.shared.reset_hover.load(Ordering::Relaxed)
    }

    /// Shows the strip at `pos` (points of its monitor), or keeps its window hidden.
    pub fn show(&mut self, ctx: &egui::Context, vid: egui::ViewportId, title: String, pos: Pos2, visible: bool, look: Look) {
        let builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            // Takes clicks, never the focus: the game client keeps it.
            .with_active(false)
            .with_position(pos)
            .with_inner_size(size(look.reset.is_some()))
            .with_visible(visible);
        let shared = self.shared.clone();
        ctx.show_viewport_deferred(vid, builder, move |ui, _| paint(ui, &shared, look));
        if visible && (!self.visible || self.painted != Some(look)) {
            ctx.request_repaint_of(vid);
            self.painted = Some(look);
        }
        self.visible = visible;
        self.pos = Some(pos);
        // A window opened on another monitor than the main window may land elsewhere than asked
        // (points convert by the monitor it opens on); put it right once per place.
        let outer = ctx.input(|i| i.raw.viewports.get(&vid).and_then(|v| v.outer_rect));
        if let Some(outer) = outer.filter(|_| visible && self.fixed_for != Some(pos)) {
            if (outer.min - pos).length() > 1.5 {
                ctx.send_viewport_cmd_to(vid, egui::ViewportCommand::OuterPosition(pos));
            }
            self.fixed_for = Some(pos);
        }
    }
}

/// Where the overview's strip goes beside its window at `rect` (points): to its right, near the
/// top, or to its left where the right side would leave `right_limit`.
pub(super) fn beside(rect: Rect, right_limit: f32) -> Pos2 {
    let w = size(false).x;
    let right = rect.right() + GAP;
    let x = if right + w <= right_limit { right } else { rect.left() - GAP - w };
    Pos2::new(x, rect.top() + 2.0)
}

/// Paints the strip and reports clicks and moves (called by egui for the strip's viewport).
fn paint(ui: &mut egui::Ui, shared: &Shared, look: Look) {
    let ctx = ui.ctx().clone();
    // Faint with a low opacity setting, but always plain enough to be found.
    ui.multiply_opacity(look.opacity.max(0.7));
    let rect = ui.max_rect().shrink(0.5);
    let p = ui.painter().clone();
    p.rect(rect, CornerRadius::same(7), Color32::from_rgba_unmultiplied(BG.r(), BG.g(), BG.b(), 236), Stroke::new(1.0, LINE), StrokeKind::Inside);
    let eye = Rect::from_center_size(Pos2::new(rect.left() + INSET + BTN / 2.0, rect.center().y), Vec2::splat(BTN));
    let cross = Rect::from_center_size(Pos2::new(rect.right() - INSET - BTN / 2.0, rect.center().y), Vec2::splat(BTN));
    // The circular arrow between them, on a panel's strip.
    let reset = look.reset.map(|armed| (Rect::from_center_size(Pos2::new(eye.center().x + BTN + INSET, rect.center().y), Vec2::splat(BTN)), armed));
    let t = ui.interact(eye, ui.id().with("overlay_eye"), Sense::click());
    let m = ui.interact(cross, ui.id().with("overlay_move"), Sense::click_and_drag());
    let moving = shared.moving.load(Ordering::Relaxed);
    let mut told = false;

    let eye_behind = if t.hovered() { LINE } else { BG };
    if t.hovered() {
        p.rect_filled(eye, CornerRadius::same(5), LINE);
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // Folded away: the open eye in the accent colour, to bring it back. Shown: the crossed-out eye.
    let eye_col = if look.hidden { JOB } else if t.hovered() { TEXT } else { MUTED };
    eye_icon(&p, eye.center(), eye_col, (!look.hidden).then_some(eye_behind));
    if m.hovered() || moving {
        p.rect_filled(cross, CornerRadius::same(5), LINE);
        ctx.set_cursor_icon(if moving { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Move });
    }
    move_icon(&p, cross.center(), if m.hovered() || moving { TEXT } else { MUTED });
    if let Some((r, armed)) = reset {
        let a = ui.interact(r, ui.id().with("overlay_reset"), Sense::click());
        let hovered = a.hovered();
        // The main window shows the tip under the arrow while the mouse is on it.
        if shared.reset_hover.swap(hovered, Ordering::Relaxed) != hovered {
            told = true;
        }
        // Armed, waiting for the second click: in the warning colour on a tinted ground.
        if armed {
            p.rect_filled(r, CornerRadius::same(5), Color32::from_rgba_unmultiplied(255, 196, 92, 40));
        } else if hovered {
            p.rect_filled(r, CornerRadius::same(5), LINE);
        }
        if hovered {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        reset_arrow(&p, r.center(), if armed { WARN } else if hovered { TEXT } else { MUTED });
        if a.clicked() {
            shared.push(Event::Reset);
            told = true;
        }
    }

    if t.clicked() {
        shared.push(Event::Toggle);
        told = true;
    }
    // The pointer in screen pixels: the window's place plus the pointer in it.
    let (pressed, down, origin, at) = ui.input(|i| {
        let at = i.viewport().inner_rect.zip(i.pointer.latest_pos()).map(|(r, l)| {
            let g = (r.min + l.to_vec2()) * i.pixels_per_point;
            (g.x, g.y)
        });
        (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.press_origin(), at)
    });
    if !moving {
        if pressed && origin.is_some_and(|o| cross.contains(o)) {
            if let Some(at) = at {
                shared.moving.store(true, Ordering::Relaxed);
                shared.push(Event::MoveStart(at));
                told = true;
            }
        }
    } else if !down {
        shared.moving.store(false, Ordering::Relaxed);
        shared.push(Event::MoveEnd);
        told = true;
    } else if let Some(at) = at {
        shared.push(Event::MoveTo(at));
        told = true;
    }
    if told {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// An eye; crossed out (with a gap in the colour behind it) when `slash` is given.
fn eye_icon(p: &egui::Painter, c: Pos2, color: Color32, slash: Option<Color32>) {
    let (w, h) = (6.6, 4.4);
    let n = 14;
    let mut pts: Vec<Pos2> = (0..=n).map(|k| k as f32 / n as f32).map(|u| Pos2::new(c.x - w + 2.0 * w * u, c.y - h * (std::f32::consts::PI * u).sin())).collect();
    pts.extend((1..n).rev().map(|k| k as f32 / n as f32).map(|u| Pos2::new(c.x - w + 2.0 * w * u, c.y + h * (std::f32::consts::PI * u).sin())));
    p.add(Shape::closed_line(pts, Stroke::new(1.3, color)));
    p.circle_filled(c, 2.1, color);
    if let Some(behind) = slash {
        let (a, b) = (c + Vec2::new(-6.0, 5.5), c + Vec2::new(6.0, -5.5));
        p.line_segment([a, b], Stroke::new(3.6, behind));
        p.line_segment([a, b], Stroke::new(1.4, color));
    }
}

/// A cross with an arrow head on each arm: "move".
fn move_icon(p: &egui::Painter, c: Pos2, color: Color32) {
    let stroke = Stroke::new(1.3, color);
    p.line_segment([c + Vec2::new(-5.5, 0.0), c + Vec2::new(5.5, 0.0)], stroke);
    p.line_segment([c + Vec2::new(0.0, -5.5), c + Vec2::new(0.0, 5.5)], stroke);
    for d in [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y] {
        let n = Vec2::new(-d.y, d.x);
        let (tip, base) = (c + d * 7.5, c + d * 4.3);
        p.add(Shape::convex_polygon(vec![tip, base + n * 2.7, base - n * 2.7], color, Stroke::NONE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_beside_the_window() {
        let r = Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(300.0, 47.0));
        assert_eq!(beside(r, 1920.0), Pos2::new(400.0 + GAP, 52.0));
        // No room on the right: on the left.
        assert_eq!(beside(r, 430.0), Pos2::new(100.0 - GAP - 42.0, 52.0));
    }

    #[test]
    fn buttons_side_by_side() {
        // A row as high as one button with its inset, as wide as the buttons: the panel's strip
        // has room for the arrow.
        assert_eq!(size(false), Vec2::new(42.0, 22.0));
        assert_eq!(size(true), Vec2::new(62.0, 22.0));
    }

    #[test]
    fn one_pointer_position_is_kept() {
        let s = Shared::default();
        s.push(Event::MoveStart((1.0, 1.0)));
        s.push(Event::MoveTo((2.0, 2.0)));
        s.push(Event::MoveTo((3.0, 5.0)));
        s.push(Event::MoveEnd);
        s.push(Event::Toggle);
        assert_eq!(*s.events.lock().unwrap(), vec![Event::MoveStart((1.0, 1.0)), Event::MoveTo((3.0, 5.0)), Event::MoveEnd, Event::Toggle]);
    }
}
