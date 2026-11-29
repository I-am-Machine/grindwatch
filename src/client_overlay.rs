//! The panels on the game windows: one window of the tracker's own per game client, placed
//! inside that client's window and moving with it. A panel shows what the game itself does not:
//! EXP/h (also over the last 5 minutes), the time to the next level (and to the next job level),
//! Zeny/h and kills per hour, the character's next storage
//! run, the potions the autopot drinks with how long they last, and warnings while something is
//! wrong; each of them can be switched off (`OverlayFields`). HP, SP and the weight are left out,
//! the game shows them itself. "Kompakt" puts the same in a single line.
//!
//! While a character's equipment window (Alt+Q) is open, a small button of ours sits beside its
//! title bar: "Rechner" opens the character in the Landgris calculator. The engine finds the
//! window (`CharView::equip_win`); the button comes and goes with it. The panel lets every click
//! through to the game; the button takes clicks but never the focus, so the game keeps it. While
//! the mouse is on the button, a tip of ours below it says what it does.
//!
//! GameGuard: the game windows are only looked at (where they are, whether they are minimized,
//! which window lies in front of them). Every change goes to our own windows; nothing is sent to
//! a game window.
//!
//! Each panel is a deferred viewport: it repaints only when its own content changes, not with
//! every frame of the main window (an immediate viewport, like the overview, repaints with each
//! of them), so ten panels stay cheap. A small watcher thread polls the game windows' places and
//! wakes the main window only when one moved, was minimized or got covered.
//!
//! Beside each panel sit its small buttons in a row (see `overlay_handle.rs`): the eye folds all panels
//! away and back, the cross drags them to another place, the same in every game window, and the
//! circular arrow starts the character's measurement over, like "Messung neu starten" in its
//! view. A second click within `RESET_CONFIRM` confirms it; until then the arrow is lit, and a
//! tip of ours under it (the calculator button's tip window) says what the click does.

use super::super::{dps_cell, job_up_cell, level_up_text, run_when_at, zeny_tiny};
use super::handle::{self, Event, Handle, Look};
use super::{arrows_cell, conv_cell, duration_short, full_status, inv_hint, inv_short, pots_cell, reg, semi, status_line, text, weight_share, App, Target, ARROWS, BAD, BASE, BG, CONV, HP, LINE, MUTED, RESET_CONFIRM, RESET_FRESH, SP, SURFACE, TEXT, WARN};
use crate::engine::{CharView, InvView, PotItem, Tone};
use crate::platform::{self, ClientArea};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use grindwatch::config::{OverlayAnchor, OverlayConfig, OverlayFields};
use grindwatch::killshare::KillSource;
use grindwatch::storageplan::Run;
use grindwatch::util::{fmt_compact, fmt_int};
use grindwatch::{tr, trf};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Window title of a panel, followed by the game window's id. Our own windows are found by it
/// (Windows), see `super::win`.
pub(super) const TITLE_PREFIX: &str = "Grindwatch Overlay · ";
/// Window titles of a calculator button (followed by the game window's id) and of the tip under
/// the calculator button or the circular arrow the mouse is on. They start like a panel's, so one
/// search finds them all.
const BUTTON_TITLE: &str = "Grindwatch Overlay · Rechner · ";
const TIP_TITLE: &str = "Grindwatch Overlay · Rechner-Tipp";
/// A hidden window of ours that exists while the panels are on (see `keeper`).
const KEEPER_TITLE: &str = "Grindwatch Overlay · Wache";

// The detailed panel ("ausführlich"), in points: about 300 px wide on a game window of 1920 px.
const FULL_W: f32 = 304.0;
const PAD_X: f32 = 10.0;
const PAD_Y: f32 = 8.0;
/// The figures at the top, label over value: EXP/h (the most important, wider and larger), time to
/// the level-up, Zeny/h, kills per hour, EXP/h of the last 5 minutes, the time to the job
/// level-up, and the damage per second. The first four together are as wide as the card inside
/// its padding; the others widen the card (see `card_width`).
const STAT_W: [f32; 7] = [88.0, 64.0, 60.0, 72.0, 78.0, 86.0, 60.0];
const STAT_GAP: f32 = 4.0;
const STATS_H: f32 = 31.0;
/// Space around the line under the figures.
const DIVIDER: f32 = 13.0;
const ROW_H: f32 = 18.0;
const POT_ROW_H: f32 = 22.0;
const ROW_GAP: f32 = 3.0;
/// The rows below the figures share their columns: label, main value, bar or item icons, and
/// what follows (time until full, how long the potions last).
const COL_VALUE: f32 = 60.0;
const COL_EXTRA: f32 = 108.0;
const COL_TAIL: f32 = 178.0;
/// Item icons are cut from the inventory at 24 px, shown a little smaller.
const ICON: f32 = 20.0;
const ICON_GAP: f32 = 3.0;
const MAX_ICONS: usize = 3;
const WARN_TOP: f32 = 7.0;
const WARN_H: f32 = 19.0;
const WARN_GAP: f32 = 3.0;
const MAX_WARNINGS: usize = 2;
/// Font sizes (points): the figures' labels and values (EXP/h larger), the rows' labels and
/// values, what follows them (small, and the value of the time until full), the warnings.
const F_STAT_LABEL: f32 = 10.5;
const F_EXP: f32 = 16.0;
const F_STAT: f32 = 13.5;
const F_LABEL: f32 = 11.0;
const F_VALUE: f32 = 13.0;
const F_SMALL: f32 = 11.0;
const F_WARN: f32 = 11.5;
/// The storage run's time tag.
const F_TAG: f32 = 11.0;
const TAG_H: f32 = 16.0;
// The single line ("kompakt").
const COMPACT_H: f32 = 26.0;
const COMPACT_PAD: f32 = 9.0;
const COMPACT_ICON: f32 = 18.0;
/// A thin upright line with room on both sides, between the groups of the line.
const SEP: f32 = 15.0;
const COMPACT_WARN_MAX: f32 = 200.0;
const COMPACT_MAX: f32 = 600.0;
/// The calculator button (points), and its gap to the equipment window (screen pixels, like the
/// window itself). Its tip below it: the text, its font, padding and height.
const BUTTON_W: f32 = 84.0;
const BUTTON_H: f32 = 22.0;
const BUTTON_GAP: i32 = 4;
/// (German, for the tests; shown through `tr!` as `button_label` and `tip_text`.)
#[cfg(test)]
const BUTTON_LABEL: &str = "Rechner";
#[cfg(test)]
const TIP_TEXT: &str = "Diesen Char im Landgris-Rechner öffnen";

fn button_label() -> &'static str {
    tr!("Rechner")
}

fn tip_text() -> &'static str {
    tr!("Diesen Char im Landgris-Rechner öffnen")
}

/// The tips of the circular arrow beside a panel: before the first click, and while it waits for
/// the second.
fn reset_tip(armed: bool) -> &'static str {
    if armed {
        tr!("Nochmal klicken, dann beginnt die Messung neu")
    } else {
        tr!("Messung dieses Chars neu starten (zweimal klicken)")
    }
}
const F_TIP: f32 = 12.0;
const TIP_PAD: f32 = 8.0;
const TIP_H: f32 = 22.0;
const TIP_GAP: i32 = 4;
/// Shown before the first rate (German, for the tests; shown as `measuring`).
#[cfg(test)]
const MEASURING: &str = "misst…";

fn measuring() -> &'static str {
    tr!("misst…")
}
/// Rates, counts and times change all the time while hunting; a panel repaints for them at most
/// this often. Warnings and changes of its size show at once.
const VALUES_EVERY: Duration = Duration::from_millis(2000);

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

/// One of the figures at the top of a panel.
#[derive(Clone, Debug, PartialEq)]
struct Stat {
    label: &'static str,
    value: String,
    color: Color32,
    /// Its share of the card's width (`STAT_W`), and whether it is EXP/h, set larger.
    width: f32,
    big: bool,
}

/// The character's next storage run: the time tag (text and colours) and what follows it.
#[derive(Clone, Debug, PartialEq)]
struct RunRow {
    when: String,
    fg: Color32,
    bg: Color32,
    side: String,
}

/// One kind of potion: the items' icons (the one the character has most of first), the count of
/// all of them and how long they last.
#[derive(Clone, Debug, PartialEq)]
struct PotRow {
    label: &'static str,
    icons: Vec<egui::TextureId>,
    /// Stands in for the icon while none is known.
    dot: Color32,
    count: String,
    color: Color32,
    sub: String,
}

/// Everything a panel shows, ready to paint. Compared with the last one to repaint only on change.
#[derive(Clone, Debug, PartialEq)]
struct Panel {
    compact: bool,
    /// Points: fixed for the card, as wide as its content for the single line.
    width: f32,
    /// The figures switched on, in their order.
    stats: Vec<Stat>,
    run: Option<RunRow>,
    /// The kinds of potion the autopot drinks, SP before heal.
    pots: Vec<PotRow>,
    /// The most urgent warnings (see `warnings`), none while all is well.
    warnings: Vec<(String, Color32)>,
    opacity: f32,
}

impl Panel {
    fn size(&self) -> Vec2 {
        if self.compact {
            return Vec2::new(self.width, COMPACT_H);
        }
        // The figures, and the line under them when rows follow.
        let rows = self.run.is_some() || !self.pots.is_empty();
        let mut h = 2.0 * PAD_Y;
        if !self.stats.is_empty() {
            h += STATS_H + if rows { DIVIDER - ROW_GAP } else { 0.0 };
        }
        let mut gap = !self.stats.is_empty();
        if self.run.is_some() {
            h += if gap { ROW_GAP } else { 0.0 } + ROW_H;
            gap = true;
        }
        for _ in &self.pots {
            h += if gap { ROW_GAP } else { 0.0 } + POT_ROW_H;
            gap = true;
        }
        let n = self.warnings.len() as f32;
        if n > 0.0 {
            h += if gap { WARN_TOP } else { 0.0 } + n * WARN_H + (n - 1.0) * WARN_GAP;
        }
        Vec2::new(self.width, h.ceil())
    }

    /// Nothing to show: every part switched off, or none has anything.
    fn is_empty(&self) -> bool {
        self.stats.is_empty() && self.run.is_none() && self.pots.is_empty() && self.warnings.is_empty()
    }

    /// A change that has to show at once: a warning, the size or the look. Other values repaint
    /// at most every `VALUES_EVERY`.
    fn urgent_change(&self, other: &Panel) -> bool {
        self.warnings != other.warnings || self.size() != other.size() || self.opacity != other.opacity || self.compact != other.compact
    }
}

/// The figures: EXP/h (the last 15 minutes) and beside it the last 5 minutes, time to the
/// level-up and to the job level-up, Zeny/h, kills per hour (the count while there is no rate
/// yet) and the damage per second. Out of the game (character select) the values are from
/// before: muted.
fn stats(c: &CharView, f: &OverlayFields) -> Vec<Stat> {
    // At the highest level no EXP comes: nothing is being measured.
    let exp = match c.base_per_h {
        _ if c.max_level => ("–".to_string(), MUTED),
        Some(v) if c.rate_estimated => (format!("≈ {}", fmt_compact(v)), BASE),
        Some(v) => (fmt_compact(v), BASE),
        None => (measuring().to_string(), MUTED),
    };
    // Only from the battle log; a rate guessed from the bar's steps has no 5 minutes: "–".
    let short = match c.base_per_h_short {
        _ if c.max_level => ("–".to_string(), MUTED),
        Some(v) if c.short_estimated => (format!("≈ {}", fmt_compact(v)), BASE),
        Some(v) => (fmt_compact(v), BASE),
        None if c.base_per_h.is_none() => (measuring().to_string(), MUTED),
        None => ("–".to_string(), MUTED),
    };
    let level_up = match (level_up_text(c, true), c.base_per_h) {
        _ if c.max_level => ("–".to_string(), MUTED),
        (Some(t), _) => (t, TEXT),
        (None, None) => (measuring().to_string(), MUTED),
        (None, Some(_)) => ("–".to_string(), MUTED),
    };
    let zeny = match c.zeny_per_h {
        Some(z) if c.zeny_hist.is_some() => (format!("≈ {}", zeny_tiny(z)), TEXT),
        Some(z) => (zeny_tiny(z), TEXT),
        None if !c.loot.is_empty() || !c.loot_unknown.is_empty() => (measuring().to_string(), MUTED),
        None => ("–".to_string(), MUTED),
    };
    let party = c.kills_source == KillSource::Party;
    let (kills_label, kills) = match (c.kills_per_h, c.kills) {
        (Some(r), _) => (if party { tr!("Party-Kills/h") } else { "Kills/h" }, (fmt_int(r.round() as u64), TEXT)),
        (None, Some(n)) => (if party { tr!("Party-Kills") } else { "Kills" }, (fmt_int(n), TEXT)),
        (None, None) => ("Kills/h", ("–".to_string(), MUTED)),
    };
    let stale = c.lobby.is_some();
    let stat = |k: usize, label: &'static str, (value, color): (String, Color32)| Stat { label, value, color: if stale { MUTED } else { color }, width: STAT_W[k], big: k == 0 };
    let all = [
        (f.exp, stat(0, "EXP/h", exp)),
        (f.exp_short, stat(4, tr!("EXP/h 5 Min"), short)),
        (f.level_up, stat(1, tr!("Level-Up in", "Overlay"), level_up)),
        (f.job_up, stat(5, tr!("Job-Level-Up in", "Overlay"), job_up_cell(c))),
        (f.zeny, stat(2, "Zeny/h", zeny)),
        (f.kills, stat(3, kills_label, kills)),
        (f.dps, stat(6, "DPS", dps_cell(c))),
    ];
    all.into_iter().filter(|(on, _)| *on).map(|(_, s)| s).collect()
}

/// Width of the card: the figures switched on share the room inside its padding, five or six
/// need more than the usual width.
fn card_width(stats: &[Stat]) -> f32 {
    (stats.iter().map(|s| s.width).sum::<f32>() + 2.0 * PAD_X).max(FULL_W)
}

/// This character's next storage run, if the plan has one for it. `elapsed`: seconds since the
/// plan was made; `clock` as for `run_when_at`. Coloured like the overview's card: the next run
/// orange while it is due, red in its last 15 minutes; a later one quiet.
fn run_row(plan: &[Run], elapsed: f64, name: &str, clock: impl Fn(f64) -> String) -> Option<RunRow> {
    let (k, r) = plan.iter().enumerate().find(|(_, r)| r.chars.iter().any(|n| grindwatch::names::same_name(n, name)))?;
    let (from, until) = ((r.from - elapsed).max(0.0), r.until - elapsed);
    let (when, fg, bg) = run_when_at(from, until, k == 0, true, clock);
    let mut side: Vec<String> = Vec::new();
    if k == 0 && until > 60.0 && from <= 60.0 {
        side.push(trf!("noch {}", duration_short(until)));
    }
    let reason = App::run_reason(r);
    if !reason.is_empty() {
        side.push(reason.to_string());
    }
    Some(RunRow { when, fg, bg, side: side.join(" · ") })
}

/// What a panel warns about, most urgent first: the problems of the status line (dead, autohunt
/// off, no EXP, disconnected, hanging client), the battle log or another setting in the game, an
/// inventory that is closed or on another tab, potions running out, and an inventory that is
/// full or about to be. Red before yellow, else in this order. Out of the game (login, character
/// select) only that: everything else is from before.
fn warnings(c: &CharView) -> Vec<(String, Color32)> {
    if let Some(l) = &c.lobby {
        return vec![(l.line.clone(), WARN)];
    }
    let mut found: Vec<(String, Color32)> = Vec::new();
    // The hunt's problems only (no full inventory yet: it comes last).
    if let Some(s) = status_line(&c.hunt, c.autohunt, None) {
        found.push(s);
    }
    for (short, _, _) in &c.chat_hint {
        found.push((short.clone(), WARN));
    }
    if inv_hint(c).is_some() {
        // The weight from the full Basic Information window, or none needed (loot off).
        let no_weight = c.weight_basic || c.loot_off;
        let s = match c.inv_view {
            // The classic look: the inventory is not what hides the weight.
            _ if c.weight_hidden => inv_short(c),
            InvView::Closed if no_weight && c.pots_active => tr!("Inventar zu: Pots unbekannt"),
            InvView::Closed if no_weight && c.conv_on => tr!("Inventar zu: Converter unbekannt"),
            InvView::Closed if c.pots_active => tr!("Inventar zu: Pots und Gewicht unbekannt"),
            InvView::Closed if c.conv_on => tr!("Inventar zu: Converter und Gewicht unbekannt"),
            InvView::Closed => tr!("Inventar zu: Gewicht unbekannt"),
            _ => tr!("Inventar nicht im Tab mit den Tränken"),
        };
        found.push((s.to_string(), WARN));
    }
    for hp in [false, true] {
        let on = if hp { c.heal_on } else { c.pots_on || c.pots_dry };
        if on {
            found.extend(pots_warning(c, hp));
        }
    }
    if c.conv_on {
        found.extend(conv_warning(c));
        found.extend(arrows_warning(c));
    }
    let full = full_status(&(Tone::Good, String::new()), c);
    match (full, c.weight) {
        (Some(s), _) => found.push(s),
        (None, Some(w)) if c.autohunt != Some(false) && !c.no_loot => match weight_share(w, c).1 {
            BAD => found.push((tr!("Inventar fast voll").to_string(), BAD)),
            WARN => found.push((tr!("Inventar bald voll").to_string(), WARN)),
            _ => {}
        },
        _ => {}
    }
    found.sort_by_key(|w| w.1 != BAD);
    found
}

/// Potions that run out within three hours or are gone, coloured like the overview's cells.
fn pots_warning(c: &CharView, hp: bool) -> Option<(String, Color32)> {
    if c.pots_dry && !hp {
        return Some((tr!("SP leer: SP-Pots vermutlich alle").to_string(), BAD));
    }
    let (_, _, color, _) = pots_cell(c, hp);
    if color != BAD && color != WARN {
        return None;
    }
    let (count, rate, _) = if hp { c.heal } else { c.pots }?;
    if count == 0 {
        return Some((if hp { tr!("Heal-Pots alle") } else { tr!("SP-Pots alle") }.to_string(), BAD));
    }
    let left = rate.filter(|r| *r > 0.0).map(|r| count as f64 / r * 3600.0)?;
    let left = duration_short(left);
    Some((if hp { trf!("Heal-Pots reichen noch ~{}", left) } else { trf!("SP-Pots reichen noch ~{}", left) }, color))
}

/// Converters that run out within three hours or are gone, like `pots_warning`.
fn conv_warning(c: &CharView) -> Option<(String, Color32)> {
    let (_, _, color, _) = conv_cell(c);
    if color != BAD && color != WARN {
        return None;
    }
    let (count, rate, _) = c.conv?;
    if count == 0 {
        return Some((tr!("Converter alle").to_string(), BAD));
    }
    let left = rate.filter(|r| *r > 0.0).map(|r| count as f64 / r * 3600.0)?;
    Some((trf!("Converter reichen noch ~{}", duration_short(left)), color))
}

/// Arrows on the shortcut bar that run out within three hours or are gone, like `pots_warning`.
fn arrows_warning(c: &CharView) -> Option<(String, Color32)> {
    if !c.arrows_on {
        return None;
    }
    let (_, _, color, _) = arrows_cell(c);
    if color != BAD && color != WARN {
        return None;
    }
    let (count, rate, _) = c.arrows?;
    if count == 0 {
        return Some((tr!("Pfeile alle").to_string(), BAD));
    }
    let left = rate.filter(|r| *r > 0.0).map(|r| count as f64 / r * 3600.0)?;
    Some((trf!("Pfeile reichen noch ~{}", duration_short(left)), color))
}

/// A piece of the single line ("kompakt").
enum Piece<'a> {
    Text(&'a str, FontId, Color32),
    Gap(f32),
    /// The thin line between two groups.
    Sep,
    /// An item icon, or a dot of this colour while none is known.
    Icon(Option<egui::TextureId>, Color32),
    Dot(Color32),
}

/// The single line: the figures switched on (EXP/h larger, the others with their label), the
/// potions (the main item of each kind with the count of all) and the most urgent warning, in
/// groups.
fn compact_pieces(p: &Panel) -> Vec<Piece<'_>> {
    let mut v = Vec::new();
    for s in &p.stats {
        if !v.is_empty() {
            v.push(Piece::Sep);
        }
        if s.big {
            v.push(Piece::Text(&s.value, semi(13.5), s.color));
            if s.value != measuring() {
                v.push(Piece::Gap(2.5));
                v.push(Piece::Text("/h", reg(10.0), MUTED));
            }
        } else {
            v.push(Piece::Text(s.label, reg(10.5), MUTED));
            v.push(Piece::Gap(4.0));
            v.push(Piece::Text(&s.value, semi(12.5), s.color));
        }
    }
    for (k, pot) in p.pots.iter().enumerate() {
        v.push(if k == 0 && !v.is_empty() { Piece::Sep } else if k == 0 { Piece::Gap(0.0) } else { Piece::Gap(9.0) });
        v.push(Piece::Icon(pot.icons.first().copied(), pot.dot));
        v.push(Piece::Gap(4.0));
        v.push(Piece::Text(&pot.count, semi(12.5), pot.color));
    }
    if let Some((s, color)) = p.warnings.first() {
        if !v.is_empty() {
            v.push(Piece::Sep);
        }
        v.push(Piece::Dot(*color));
        v.push(Piece::Gap(5.0));
        v.push(Piece::Text(s, reg(11.0), *color));
    }
    v
}

/// Width of the single line, its texts measured by `measure` (points). The warning, the last
/// piece, is cut to `COMPACT_WARN_MAX`; steps of 8 points keep the width from changing with every
/// value.
fn compact_width(p: &Panel, measure: impl Fn(&str, FontId) -> f32) -> f32 {
    let pieces = compact_pieces(p);
    let last = pieces.len().saturating_sub(1);
    let warned = !p.warnings.is_empty();
    let content: f32 = pieces
        .into_iter()
        .enumerate()
        .map(|(k, piece)| match piece {
            Piece::Text(s, font, _) if warned && k == last => measure(s, font).min(COMPACT_WARN_MAX),
            Piece::Text(s, font, _) => measure(s, font),
            Piece::Gap(w) => w,
            Piece::Sep => SEP,
            Piece::Icon(..) => COMPACT_ICON,
            Piece::Dot(_) => 6.0,
        })
        .sum();
    ((content + 2.0 * COMPACT_PAD) / 8.0).ceil().min(COMPACT_MAX / 8.0) * 8.0
}

/// Paints one panel into its window (called by egui for the panel's viewport).
fn paint(ui: &mut egui::Ui, p: &Panel) {
    ui.multiply_opacity(p.opacity);
    let painter = ui.painter().clone();
    let rect = ui.max_rect().shrink(0.5);
    // A warning tints the frame, so it is seen from the corner of the eye.
    let border = p.warnings.first().map_or(LINE, |w| w.1.gamma_multiply(0.85));
    painter.rect(rect, CornerRadius::same(8), Color32::from_rgba_unmultiplied(BG.r(), BG.g(), BG.b(), 240), Stroke::new(1.0, border), StrokeKind::Inside);
    if p.compact {
        paint_compact(ui, &painter, rect, p);
    } else {
        paint_full(ui, &painter, rect, p);
    }
}

/// An item icon on its own light background as cut from the inventory: drawn as a small tile.
fn item_icon(ui: &egui::Ui, center: Pos2, tex: egui::TextureId, size: f32) {
    let at = Rect::from_center_size(center, Vec2::splat(size));
    egui::Image::new((tex, at.size())).corner_radius(4).paint_at(ui, at);
}

/// A small time tag on its colour (the storage run), left centred at `left_center`.
fn tag(p: &egui::Painter, left_center: Pos2, s: &str, fg: Color32, bg: Color32, max_w: f32) -> Rect {
    let mut job = egui::text::LayoutJob::single_section(s.to_owned(), egui::TextFormat::simple(semi(F_TAG), fg));
    job.wrap = egui::text::TextWrapping::truncate_at_width((max_w - 12.0).max(8.0));
    let galley = p.layout_job(job);
    let r = Rect::from_min_size(Pos2::new(left_center.x, left_center.y - TAG_H / 2.0), Vec2::new(galley.size().x + 12.0, TAG_H));
    p.rect_filled(r, CornerRadius::same(5), bg);
    p.galley(Pos2::new(r.left() + 6.0, r.center().y - galley.size().y / 2.0), galley, fg);
    r
}

fn paint_full(ui: &egui::Ui, p: &egui::Painter, rect: Rect, panel: &Panel) {
    let inner = Rect::from_min_max(rect.min + Vec2::new(PAD_X, PAD_Y), rect.max - Vec2::new(PAD_X, PAD_Y));
    let left = inner.left();
    let right = inner.right();
    let mut y = inner.top();
    // The figures switched on, label over value, sharing the width as their shares say; the
    // values share their bottom line.
    let share: f32 = panel.stats.iter().map(|s| s.width).sum();
    let mut x = left;
    for s in &panel.stats {
        let w = s.width / share * inner.width();
        text(p, Pos2::new(x, y), Align2::LEFT_TOP, s.label, reg(F_STAT_LABEL), MUTED, w - STAT_GAP);
        let font = if s.big { semi(F_EXP) } else { semi(F_STAT) };
        // The smaller values sit a little higher, so that all of them share their baseline.
        let base = y + STATS_H + if s.big { 0.0 } else { -0.7 };
        text(p, Pos2::new(x, base), Align2::LEFT_BOTTOM, &s.value, font, s.color, w - STAT_GAP);
        x += w;
    }
    // Before every part but the first: a gap (under the figures, a line in it).
    let mut first = true;
    if !panel.stats.is_empty() {
        y += STATS_H;
        first = false;
        if panel.run.is_some() || !panel.pots.is_empty() {
            y += DIVIDER / 2.0;
            p.line_segment([Pos2::new(left, y), Pos2::new(right, y)], Stroke::new(1.0, LINE));
            y += DIVIDER / 2.0 - ROW_GAP;
        }
    }

    // The character's next storage run.
    if let Some(r) = &panel.run {
        y += if first { 0.0 } else { ROW_GAP };
        first = false;
        let mid = y + ROW_H / 2.0;
        row_label(p, left, mid, tr!("Entleeren"));
        let at = left + COL_VALUE;
        let t = tag(p, Pos2::new(at, mid), &r.when, r.fg, r.bg, right - at);
        if !r.side.is_empty() && right - t.right() > 24.0 {
            text(p, Pos2::new(t.right() + 6.0, mid), Align2::LEFT_CENTER, &r.side, reg(F_SMALL), MUTED, right - t.right() - 6.0);
        }
        y += ROW_H;
    }

    // Potions, one row per kind: the count of all items, their icons, how long they last.
    for pot in &panel.pots {
        y += if first { 0.0 } else { ROW_GAP };
        first = false;
        let mid = y + POT_ROW_H / 2.0;
        row_label(p, left, mid, pot.label);
        text(p, Pos2::new(left + COL_VALUE, mid), Align2::LEFT_CENTER, &pot.count, semi(F_VALUE), pot.color, COL_EXTRA - COL_VALUE - 4.0);
        let mut ix = left + COL_EXTRA + ICON / 2.0;
        if pot.icons.is_empty() {
            p.circle_filled(Pos2::new(left + COL_EXTRA + 4.0, mid), 3.5, pot.dot);
        }
        for t in &pot.icons {
            item_icon(ui, Pos2::new(ix, mid), *t, ICON);
            ix += ICON + ICON_GAP;
        }
        if !pot.sub.is_empty() {
            text(p, Pos2::new(left + COL_TAIL, mid), Align2::LEFT_CENTER, &pot.sub, reg(F_SMALL), MUTED, right - left - COL_TAIL);
        }
        y += POT_ROW_H;
    }

    // Warnings, each on a band of its colour.
    if !panel.warnings.is_empty() {
        y += if first { 0.0 } else { WARN_TOP };
        for (k, (s, color)) in panel.warnings.iter().enumerate() {
            if k > 0 {
                y += WARN_GAP;
            }
            let band = warn_band(left, y, inner.width());
            p.rect_filled(band, CornerRadius::same(5), color.gamma_multiply(0.16));
            p.circle_filled(Pos2::new(band.left() + 9.0, band.center().y), 3.0, *color);
            text(p, Pos2::new(band.left() + WARN_TEXT, band.center().y), Align2::LEFT_CENTER, s, reg(F_WARN), *color, band.width() - WARN_TEXT - 5.0);
            y += WARN_H;
        }
    }
}

/// A warning's band reaches a little into the padding; its text starts after the dot.
const WARN_TEXT: f32 = 17.0;
fn warn_band(left: f32, top: f32, inner_w: f32) -> Rect {
    Rect::from_min_size(Pos2::new(left - 4.0, top), Vec2::new(inner_w + 8.0, WARN_H))
}

fn row_label(p: &egui::Painter, x: f32, mid: f32, s: &str) {
    text(p, Pos2::new(x, mid), Align2::LEFT_CENTER, s, reg(F_LABEL), MUTED, COL_VALUE - 5.0);
}

fn paint_compact(ui: &egui::Ui, p: &egui::Painter, rect: Rect, panel: &Panel) {
    let mid = rect.center().y;
    let end = rect.right() - COMPACT_PAD;
    let mut x = rect.left() + COMPACT_PAD;
    for piece in compact_pieces(panel) {
        match piece {
            Piece::Text(s, font, color) => {
                let t = text(p, Pos2::new(x, mid), Align2::LEFT_CENTER, s, font, color, end - x);
                x = t.right();
            }
            Piece::Gap(w) => x += w,
            Piece::Sep => {
                let sx = (x + SEP / 2.0).round() + 0.5;
                p.line_segment([Pos2::new(sx, mid - 6.0), Pos2::new(sx, mid + 6.0)], Stroke::new(1.0, LINE));
                x += SEP;
            }
            Piece::Icon(Some(t), _) => {
                item_icon(ui, Pos2::new(x + COMPACT_ICON / 2.0, mid), t, COMPACT_ICON);
                x += COMPACT_ICON;
            }
            Piece::Icon(None, dot) => {
                p.circle_filled(Pos2::new(x + COMPACT_ICON / 2.0, mid), 3.5, dot);
                x += COMPACT_ICON;
            }
            Piece::Dot(color) => {
                p.circle_filled(Pos2::new(x + 3.0, mid), 3.0, color);
                x += 6.0;
            }
        }
    }
}

/// What the calculator buttons hand to the main window: the clicks on them and the one the mouse
/// is on (game window ids).
#[derive(Default)]
struct ButtonEvents {
    clicks: Mutex<Vec<isize>>,
    hover: Mutex<Option<isize>>,
}

/// The calculator button at an equipment window: a dark pill like the panels with a small
/// calculator and "Rechner", lit while the mouse is on it (then the main window shows the tip
/// below it). A click opens the character in the Landgris calculator: it is handed to the main
/// window through `events`.
fn calc_button(ui: &mut egui::Ui, id: isize, opacity: f32, events: &ButtonEvents) {
    ui.multiply_opacity(opacity);
    let rect = ui.max_rect().shrink(0.5);
    let resp = ui.interact(rect, egui::Id::new("calc_button"), Sense::click());
    let (hovered, pressed) = (resp.hovered(), resp.is_pointer_button_down_on());
    {
        let mut h = events.hover.lock().unwrap();
        let now = if hovered { Some(id) } else { (*h).filter(|o| *o != id) };
        if *h != now {
            *h = now;
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }
    let p = ui.painter();
    let fill = if pressed {
        LINE
    } else if hovered {
        SURFACE
    } else {
        Color32::from_rgba_unmultiplied(BG.r(), BG.g(), BG.b(), 240)
    };
    p.rect(rect, CornerRadius::same((rect.height() / 2.0) as u8), fill, Stroke::new(1.0, if hovered { BASE } else { LINE }), StrokeKind::Inside);
    // The calculator: its body, the display in the colour of base EXP, two rows of keys.
    let col = if hovered { BASE } else { MUTED };
    let body = Rect::from_min_size(Pos2::new(rect.left() + 10.0, rect.center().y - 6.5), Vec2::new(10.0, 13.0));
    p.rect_stroke(body, CornerRadius::same(2), Stroke::new(1.2, col), StrokeKind::Inside);
    let display = Rect::from_min_size(body.min + Vec2::new(2.5, 2.5), Vec2::new(body.width() - 5.0, 2.5));
    p.rect_filled(display, CornerRadius::same(1), BASE);
    for row in 0..2 {
        for k in 0..3 {
            let key = Rect::from_min_size(body.min + Vec2::new(2.4 + k as f32 * 2.0, 6.6 + row as f32 * 2.6), Vec2::splat(1.4));
            p.rect_filled(key, CornerRadius::ZERO, col);
        }
    }
    let tx = body.right() + 6.0;
    text(p, Pos2::new(tx, rect.center().y), Align2::LEFT_CENTER, button_label(), semi(12.0), TEXT, rect.right() - 8.0 - tx);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        events.clicks.lock().unwrap().push(id);
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// The tip under a calculator button or a circular arrow: what a click does, on a dark tile.
fn paint_tip(ui: &mut egui::Ui, opacity: f32, tip: &str) {
    ui.multiply_opacity(opacity);
    let rect = ui.max_rect().shrink(0.5);
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(6), Color32::from_rgba_unmultiplied(BG.r(), BG.g(), BG.b(), 245), Stroke::new(1.0, LINE), StrokeKind::Inside);
    text(p, Pos2::new(rect.left() + TIP_PAD, rect.center().y), Align2::LEFT_CENTER, tip, reg(F_TIP), TEXT, rect.width() - 2.0 * TIP_PAD);
}

/// Where the panels sit in the game windows: at one of the fixed places, or where they were
/// dragged to (screen pixels from the top left of the client area).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Anchor(OverlayAnchor),
    Free(i32, i32),
}

impl Default for Place {
    fn default() -> Self {
        Place::Anchor(OverlayAnchor::default())
    }
}

/// A panel's size and its buttons' size and offsets, in screen pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sizes {
    panel: (u32, u32),
    handle: (u32, u32),
    /// Gap between the panel and its buttons, and how far the buttons sit below the panel's top.
    gap: i32,
    dy: i32,
}

/// Top left corner of a panel of `size` screen pixels inside a game window's client area.
fn place(at: Place, a: ClientArea, size: (u32, u32)) -> (i32, i32) {
    let (aw, ah, w, h) = (a.w as i32, a.h as i32, size.0 as i32, size.1 as i32);
    let center = a.x + (aw - w) / 2;
    let (x, y) = match at {
        Place::Anchor(OverlayAnchor::TopCenter) => (center, a.y + EDGE),
        // Above the EXP strip, which the game draws at the bottom edge.
        Place::Anchor(OverlayAnchor::BottomCenter) => (center, a.y + ah - grindwatch::rozero::STRIP_H as i32 - EDGE - h),
        Place::Anchor(OverlayAnchor::TopRight) => (a.x + aw - w - EDGE_RIGHT, a.y + BELOW_MINIMAP),
        Place::Free(dx, dy) => (a.x + dx, a.y + dy),
    };
    // Inside the client area, as far as it is large enough.
    (x.min(a.x + aw - w).max(a.x), y.min(a.y + ah - h).max(a.y))
}

/// Top left corner of a panel's buttons: to the right of the panel at `pos`, or to its left where
/// the game window ends on the right; inside the client area.
fn handle_place(a: ClientArea, pos: (i32, i32), s: Sizes) -> (i32, i32) {
    let (hw, hh) = (s.handle.0 as i32, s.handle.1 as i32);
    let right = pos.0 + s.panel.0 as i32 + s.gap;
    let x = if right + hw <= a.x + a.w as i32 { right } else { pos.0 - s.gap - hw };
    let y = pos.1 + s.dy;
    (x.min(a.x + a.w as i32 - hw).max(a.x), y.min(a.y + a.h as i32 - hh).max(a.y))
}

/// Top left corner of the calculator button (`button` screen pixels) at the equipment window
/// `win` (x, y, w, h in client pixels, see `grindwatch::equip::window_rect`): just outside its right
/// edge, centred on its title bar; on its left where the game window has no room on the right.
/// Inside the client area.
fn equip_button_place(a: ClientArea, win: (i32, i32, i32, i32), button: (u32, u32)) -> (i32, i32) {
    let (aw, ah, bw, bh) = (a.w as i32, a.h as i32, button.0 as i32, button.1 as i32);
    let (wx, wy, ww, _) = win;
    let right = wx + ww + BUTTON_GAP;
    let left = wx - BUTTON_GAP - bw;
    let x = if right + bw <= aw || left < 0 { right } else { left };
    let y = wy + (grindwatch::equip::TITLE_H - bh) / 2;
    (a.x + x.min(aw - bw).max(0), a.y + y.min(ah - bh).max(0))
}

/// Top left corner of the tip (`tip` screen pixels) of a button of `button` pixels at `at`
/// (screen): below it, reaching away from the window `win` it belongs to (client pixels: the
/// equipment window of a calculator button, the panel of its strip of small buttons), or above
/// the button where there is no room below. Inside the client area, as far as it is large enough.
fn tip_place(a: ClientArea, win: (i32, i32, i32, i32), at: (i32, i32), button: (u32, u32), tip: (u32, u32)) -> (i32, i32) {
    let (aw, ah, bw, bh, tw, th) = (a.w as i32, a.h as i32, button.0 as i32, button.1 as i32, tip.0 as i32, tip.1 as i32);
    let (bx, by) = (at.0 - a.x, at.1 - a.y);
    let x = if bx >= win.0 + win.2 { bx } else { bx + bw - tw };
    let below = by + bh + TIP_GAP;
    let y = if below + th <= ah { below } else { by - TIP_GAP - th };
    (a.x + x.min(aw - tw).max(0), a.y + y.min(ah - th).max(0))
}

/// Where a panel and the calculator button go on the desktop (screen pixels), and whether they
/// may be seen there: the game window is not minimized and nothing else lies in front of it at
/// that place.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    pos: (i32, i32),
    show: bool,
    /// The button and its tip, while the equipment window is open.
    button: Option<((i32, i32), (i32, i32))>,
    button_show: bool,
    /// The panel's two small buttons.
    handle: (i32, i32),
    handle_show: bool,
    /// The game window's client area, for a move (its corner and size).
    area: ClientArea,
}

/// What the watcher is asked about one game window: the sizes of its panel and the panel's
/// buttons in screen pixels while the panels are on, and the calculator button while the
/// equipment window is open.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ask {
    id: isize,
    sizes: Option<Sizes>,
    button: Option<ButtonAsk>,
}

/// The sizes of the button and its tip (screen pixels), and the equipment window it goes beside
/// (client pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
struct ButtonAsk {
    size: (u32, u32),
    tip: (u32, u32),
    win: (i32, i32, i32, i32),
}

/// Where the panel of a game window, its buttons and the calculator button go and whether they
/// may show. Read-only queries.
fn locate(at: Place, ask: &Ask) -> Option<Spot> {
    let area = platform::client_area(ask.id)?;
    if area.minimized || area.w == 0 || area.h == 0 {
        return Some(Spot { pos: (area.x, area.y), show: false, button: None, button_show: false, handle: (area.x, area.y), handle_show: false, area });
    }
    // Z-order: the panels are always on top (else the game window would hide them as soon as it
    // has the focus), so a panel would float over any program put in front of its game window.
    // Hence a panel shows only while its game window can be seen at the panel's place, and each
    // button only where it can be seen. This asks Windows what lies in front there (read-only,
    // see `area_covered`) instead of putting the panel into the game window's z-order, which
    // would mean owning or re-stacking against the game window. Hiding only while another
    // program has the focus would also hide the panels of all the clients on a second monitor
    // next to a browser.
    let free = |(x, y): (i32, i32), (w, h): (u32, u32)| !platform::area_covered(ask.id, (x, y, w, h));
    let pos = ask.sizes.map(|s| place(at, area, s.panel));
    let show = pos.zip(ask.sizes).is_some_and(|(p, s)| free(p, s.panel));
    let handle = pos.zip(ask.sizes).map(|(p, s)| handle_place(area, p, s));
    let handle_show = handle.zip(ask.sizes).is_some_and(|(h, s)| free(h, s.handle));
    let button = ask.button.map(|b| {
        let at = equip_button_place(area, b.win, b.size);
        (at, tip_place(area, b.win, at, b.size, b.tip))
    });
    let button_show = button.zip(ask.button).is_some_and(|((at, _), b)| free(at, b.size));
    Some(Spot { pos: pos.unwrap_or((area.x, area.y)), show, button, button_show, handle: handle.unwrap_or((area.x, area.y)), handle_show, area })
}

/// What the watcher looks at: the place of the panels, and the game windows with their panels.
#[derive(Clone, Default, PartialEq)]
struct Request {
    at: Place,
    panels: Vec<Ask>,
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
        let spots: HashMap<isize, Spot> = req.panels.iter().filter_map(|ask| Some((ask.id, locate(req.at, ask)?))).collect();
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

/// One of our windows on a game window (a panel or its button) as last shown.
#[derive(Default)]
struct OwnWindow {
    /// Where it stands (points of its monitor), once it could be placed.
    pos: Option<Pos2>,
    /// Its viewport was asked for in the last frame, and whether it was visible then.
    open: bool,
    visible: bool,
    /// The place it was put right for after its window stood elsewhere (see `put_right`).
    fixed_for: Option<Pos2>,
    /// Its window (Windows), found by its title, whether its layered attributes are set (or not
    /// needed), and how many frames in a row it was missing or needed its styles set again.
    #[cfg(windows)]
    hwnd: Option<isize>,
    #[cfg(windows)]
    layered: bool,
    #[cfg(windows)]
    tries: u32,
}

impl OwnWindow {
    /// A window opened on another monitor than the main window may land elsewhere than asked
    /// (points convert by the monitor it opens on); put it right once per place.
    fn put_right(&mut self, ctx: &egui::Context, vid: egui::ViewportId, pos: Pos2) {
        let outer = ctx.input(|i| i.raw.viewports.get(&vid).and_then(|v| v.outer_rect));
        if let Some(outer) = outer.filter(|_| self.visible && self.fixed_for != Some(pos)) {
            if (outer.min - pos).length() > 1.5 {
                ctx.send_viewport_cmd_to(vid, egui::ViewportCommand::OuterPosition(pos));
            }
            self.fixed_for = Some(pos);
        }
    }
}

/// One game window's panel and calculator button.
#[derive(Default)]
struct Shown {
    /// The newest content (what the window paints when it repaints), and the content and time of
    /// the last repaint asked for.
    panel: Option<Arc<Panel>>,
    painted: Option<(Arc<Panel>, Instant)>,
    win: OwnWindow,
    button: OwnWindow,
    /// The opacity the button was last painted with.
    button_painted: Option<f32>,
    /// Where the button's tip goes (points of the tip's monitor), placed with the button.
    tip: Option<Pos2>,
    /// The panel's small buttons beside it.
    handle: Handle,
}

/// The panels' state in the main window. Dropping it stops the watcher; the windows close with
/// the next frame, which no longer shows them.
pub(super) struct ClientOverlays {
    watcher: Watcher,
    shown: HashMap<isize, Shown>,
    /// Clicks on the calculator buttons and the one the mouse is on, handed over from their
    /// windows.
    events: Arc<ButtonEvents>,
    /// The tip under the calculator button or circular arrow the mouse is on (one for all of
    /// them), its text (kept while it is hidden, so its window keeps its size), and the opacity
    /// and text it was last painted with.
    tip: OwnWindow,
    tip_text: &'static str,
    tip_painted: Option<(f32, &'static str)>,
    #[cfg(windows)]
    searched: Option<Instant>,
    #[cfg(windows)]
    searched_buttons: Option<Instant>,
}

impl ClientOverlays {
    fn new(ctx: &egui::Context) -> Self {
        Self {
            watcher: Watcher::start(ctx.clone()),
            shown: HashMap::new(),
            events: Arc::new(ButtonEvents::default()),
            tip: OwnWindow::default(),
            tip_text: tip_text(),
            tip_painted: None,
            #[cfg(windows)]
            searched: None,
            #[cfg(windows)]
            searched_buttons: None,
        }
    }
}

fn viewport_id(id: isize) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("grindwatch_client_overlay", id))
}

fn button_viewport_id(id: isize) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("grindwatch_calc_button", id))
}

fn handle_id(id: isize) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("grindwatch_client_overlay_buttons", id))
}

/// A panel during a move: where it started (screen pixels from the top left of its game window's
/// client area) and how far it may go there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PanelMove {
    pub from: (f32, f32),
    pub max: (f32, f32),
}

impl PanelMove {
    /// The panel's place after the pointer moved by `d` screen pixels.
    pub fn at(&self, d: (f32, f32)) -> (i32, i32) {
        let x = (self.from.0 + d.0).clamp(0.0, self.max.0.max(0.0));
        let y = (self.from.1 + d.1).clamp(0.0, self.max.1.max(0.0));
        (x.round() as i32, y.round() as i32)
    }
}

fn tip_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("grindwatch_calc_tip")
}

fn panel_title(id: isize) -> String {
    format!("{}{:x}", TITLE_PREFIX, id)
}

fn button_title(id: isize) -> String {
    format!("{}{:x}", BUTTON_TITLE, id)
}

/// The calculator opens only for a character whose name is known.
fn named(c: &CharView) -> bool {
    !c.name.ends_with('…') && !c.name.trim().is_empty()
}

/// One of our windows over a game window that never takes the focus: borderless, transparent,
/// always on top, not in the taskbar. `passthrough`: every click goes to the game below.
pub(super) fn own_window(title: String, pos: Pos2, size: Vec2, visible: bool, passthrough: bool) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(title)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        .with_active(false)
        .with_mouse_passthrough(passthrough)
        .with_position(pos)
        .with_inner_size(size)
        .with_visible(visible)
}

impl App {
    /// The panel of one character, with the potion icons as textures of the main window (the
    /// panels share them).
    fn client_panel(&mut self, ctx: &egui::Context, c: &CharView, o: &OverlayConfig, run: Option<RunRow>, opacity: f32) -> Panel {
        let stale = c.lobby.is_some();
        let mut pots = Vec::new();
        for (hp, on) in [(false, c.pots_on || c.pots_dry), (true, c.heal_on)] {
            if !on {
                continue;
            }
            let (count, sub, color, _) = pots_cell(c, hp);
            let items = if hp { &c.heal_items } else { &c.pot_items };
            let mut known: Vec<&PotItem> = items.iter().filter(|p| !p.removed && p.icon.is_some()).collect();
            known.sort_by_key(|p| std::cmp::Reverse(p.count.unwrap_or(0)));
            let icons = known.iter().take(MAX_ICONS).filter_map(|p| Some(self.pot_icon(ctx, &p.sig, p.icon.as_ref()?).id())).collect();
            pots.push(PotRow {
                label: if hp { tr!("Heal-Pots", "Overlay") } else { tr!("SP-Pots", "Overlay") },
                icons,
                dot: if hp { HP } else { SP },
                count,
                color: if stale { MUTED } else { color },
                sub,
            });
        }
        // The elemental converters autohunt uses, the one the character has most of first.
        if c.conv_on {
            let (count, sub, color, _) = conv_cell(c);
            let mut known: Vec<_> = c.conv_items.iter().filter_map(|p| Some((p.count.unwrap_or(0), p.element, p.icon.as_ref()?))).collect();
            known.sort_by_key(|p| std::cmp::Reverse(p.0));
            let icons = known.iter().take(MAX_ICONS).map(|(_, e, img)| self.pot_icon(ctx, &format!("conv-{}", e.key()), img).id()).collect();
            pots.push(PotRow { label: tr!("Converter", "Overlay"), icons, dot: CONV, count, color: if stale { MUTED } else { color }, sub });
        }
        // The arrows on the shortcut bar, the slot with most of them first.
        if c.arrows_on {
            let (count, sub, color, _) = arrows_cell(c);
            let mut known: Vec<&PotItem> = c.arrow_items.iter().filter(|p| p.icon.is_some()).collect();
            known.sort_by_key(|p| std::cmp::Reverse(p.count.unwrap_or(0)));
            let icons = known.iter().take(MAX_ICONS).filter_map(|p| Some(self.pot_icon(ctx, &format!("arrow-{}", p.sig), p.icon.as_ref()?).id())).collect();
            pots.push(PotRow { label: tr!("Pfeile"), icons, dot: ARROWS, count, color: if stale { MUTED } else { color }, sub });
        }
        let f = &o.fields;
        let keep = if !f.warnings { 0 } else if o.compact { 1 } else { MAX_WARNINGS };
        let stats = stats(c, f);
        let mut panel = Panel {
            compact: o.compact,
            width: card_width(&stats),
            stats,
            run: run.filter(|_| f.run),
            pots: if f.pots { pots } else { Vec::new() },
            warnings: warnings(c).into_iter().take(keep).collect(),
            opacity,
        };
        if panel.compact {
            panel.width = compact_width(&panel, |s, font| ctx.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font, TEXT).size().x));
        }
        panel
    }

    /// The panels on the game windows while they are switched on, and the calculator button at
    /// every open equipment window while the overlay is on (whatever kind). Called every frame
    /// of the main window, which the engine and the watcher wake when something changed.
    /// Returns what happened on the panels' small buttons since the last frame (the circular
    /// arrow's second click is decided by `overlay_events`).
    pub(super) fn client_overlays(&mut self, ctx: &egui::Context, views: &[CharView], o: &OverlayConfig, plan_show: bool) -> Vec<(Target, Event)> {
        let panels_on = o.on && o.per_client;
        let buttons_on = o.on && o.calc_button;
        if !(panels_on || buttons_on) {
            self.overlay.clients = None;
            return Vec::new();
        }
        keeper(ctx);
        let opacity = o.opacity_pct.clamp(40, 100) as f32 / 100.0;
        // Each character's next storage run, as the overview shows the plan.
        let (plan, elapsed) = {
            let s = self.shared.lock().unwrap();
            (if plan_show && panels_on { s.plan.clone() } else { Vec::new() }, s.plan_at.map_or(0.0, |t| t.elapsed().as_secs_f64()))
        };
        let clock = |secs: f64| (chrono::Local::now() + chrono::Duration::seconds(secs as i64)).format("%H:%M").to_string();
        // Per game window: its panel, and the equipment window the button goes beside.
        let entries: Vec<(isize, String, Option<Panel>, Option<(i32, i32, i32, i32)>)> = views
            .iter()
            .map(|c| {
                let panel = panels_on.then(|| {
                    let run = run_row(&plan, elapsed, &c.name, clock);
                    self.client_panel(ctx, c, o, run, opacity)
                });
                (c.id, c.name.clone(), panel, c.equip_win.filter(|_| buttons_on && named(c)))
            })
            .collect();
        let mut clients = self.overlay.clients.take().unwrap_or_else(|| ClientOverlays::new(ctx));
        // Clicks on the calculator buttons since the last frame.
        let clicked: Vec<isize> = std::mem::take(&mut *clients.events.clicks.lock().unwrap());
        for id in clicked {
            self.open_calculator(id);
        }
        // Screen pixels per point of each of our windows (its monitor), or of the main window for
        // one not open yet.
        let main_ppp = ctx.input(|i| i.viewport().native_pixels_per_point).unwrap_or(1.0) * ctx.zoom_factor();
        let ppp = |vid: egui::ViewportId| ctx.input(|i| i.raw.viewports.get(&vid).and_then(|v| v.native_pixels_per_point)).map_or(main_ppp, |p| p * ctx.zoom_factor());
        let px = |v: f32, k: f32| (v * k).ceil() as u32;
        let tip_size = |tip: &str| Vec2::new((ctx.fonts_mut(|f| f.layout_no_wrap(tip.to_string(), reg(F_TIP), TEXT).size().x) + 2.0 * TIP_PAD).ceil(), TIP_H);
        let calc_tip = tip_size(tip_text());
        // The calculator button: wide enough for its label in the player's language (as
        // `calc_button` lays it out), never narrower than `BUTTON_W`.
        let button_w = (10.0 + 10.0 + 6.0 + ctx.fonts_mut(|f| f.layout_no_wrap(button_label().to_string(), semi(12.0), TEXT).size().x) + 8.0).ceil().max(BUTTON_W);
        let tk = ppp(tip_viewport_id());
        // An armed circular arrow stands down once its second click stays away too long.
        if self.overlay.reset_ask.is_some_and(|(_, t)| t.elapsed() > RESET_CONFIRM) {
            self.overlay.reset_ask = None;
        }
        if let Some((_, t)) = self.overlay.reset_ask {
            ctx.request_repaint_after(RESET_CONFIRM.saturating_sub(t.elapsed()) + Duration::from_millis(50));
        }
        // A panel being dragged: its place right now, else the saved one.
        let at = match self.overlay.drag.or(o.offset.map(|[x, y]| (x, y))) {
            Some((x, y)) => Place::Free(x, y),
            None => Place::Anchor(o.anchor),
        };
        let asks: Vec<Ask> = entries
            .iter()
            .map(|(id, _, panel, equip)| {
                let (k, bk, kh) = (ppp(viewport_id(*id)), ppp(button_viewport_id(*id)), ppp(handle_id(*id)));
                let strip = handle::size(true);
                Ask {
                    id: *id,
                    sizes: panel.as_ref().map(|p| Sizes {
                        panel: (px(p.size().x, k), px(p.size().y, k)),
                        handle: (px(strip.x, kh), px(strip.y, kh)),
                        gap: (handle::GAP * k).round() as i32,
                        // A row beside the panel's top, where the figures sit: centred on the
                        // single line, which is about as high.
                        dy: ((COMPACT_H - strip.y) / 2.0 * kh).round() as i32,
                    }),
                    button: equip.map(|win| ButtonAsk { size: (px(button_w, bk), px(BUTTON_H, bk)), tip: (px(calc_tip.x, tk), px(calc_tip.y, tk)), win }),
                }
            })
            .collect();
        clients.watcher.ask(Request { at, panels: asks.clone() });
        let spots = clients.watcher.spots();
        clients.shown.retain(|id, _| spots.contains_key(id) && entries.iter().any(|e| e.0 == *id));
        let mut events = Vec::new();
        // The tip under the circular arrow the mouse is on, and its text.
        let mut strip_tip: Option<(Pos2, &'static str)> = None;
        for (id, _, panel, equip) in entries {
            // Not looked at yet, or the game window is gone: no window (yet).
            let Some(spot) = spots.get(&id).copied() else { continue };
            let st = clients.shown.entry(id).or_default();
            let at = |p: (i32, i32), k: f32| Pos2::new(p.0 as f32 / k, p.1 as f32 / k);
            match panel {
                Some(panel) => {
                    // The small buttons: while the panel may be seen, and while the panels are
                    // folded away (then they are all that is left, to bring them back). The
                    // circular arrow lit while it waits for its second click.
                    let wanted = !o.only_warnings || !panel.warnings.is_empty();
                    let kh = ppp(handle_id(id));
                    let title = format!("{}{:x}", handle::TITLE_PREFIX, id);
                    let armed = self.overlay.reset_ask.is_some_and(|(a, _)| a == id);
                    let look = Look { hidden: o.hidden, opacity, reset: Some(armed) };
                    if spot.handle_show {
                        let hpos = at(spot.handle, kh);
                        st.handle.show(ctx, handle_id(id), title, hpos, o.hidden || (wanted && spot.show), look);
                    } else if let Some(hpos) = st.handle.pos {
                        st.handle.show(ctx, handle_id(id), title, hpos, false, look);
                    }
                    events.extend(st.handle.events().into_iter().map(|e| (Target::Panel(id), e)));
                    if self.overlay.moving.as_ref().is_some_and(|m| m.target == Target::Panel(id)) && !st.handle.visible {
                        // The buttons went away during the move (window minimized or covered): it ends.
                        st.handle.stop_moving();
                        events.push((Target::Panel(id), Event::MoveEnd));
                    }
                    // The tip under the arrow while the mouse is on it: below the strip, reaching
                    // away from the panel.
                    if st.handle.visible && st.handle.reset_hovered() {
                        if let Some(s) = asks.iter().find(|a| a.id == id).and_then(|a| a.sizes) {
                            let tip = reset_tip(armed);
                            let size = tip_size(tip);
                            let a = spot.area;
                            let panel_win = (spot.pos.0 - a.x, spot.pos.1 - a.y, s.panel.0 as i32, s.panel.1 as i32);
                            let p = tip_place(a, panel_win, spot.handle, s.handle, (px(size.x, tk), px(size.y, tk)));
                            strip_tip = Some((at(p, tk), tip));
                        }
                    }
                    // Just started over: its fresh figures show at once, not with the next
                    // `VALUES_EVERY`.
                    let fresh = self.overlay.reset_sent.is_some_and(|(r, t)| r == id && t.elapsed() <= RESET_FRESH)
                        || self.overlay.reset_all_sent.is_some_and(|t| t.elapsed() <= RESET_FRESH);
                    Self::show_panel(ctx, st, id, panel, &spot, o.only_warnings, o.hidden, ppp(viewport_id(id)), fresh);
                }
                None => {
                    // The panels are off: its window closes with this frame.
                    (st.win, st.panel, st.painted) = (OwnWindow::default(), None, None);
                }
            }

            // The calculator button at the equipment window: takes the click (it is not
            // click-through) but never the focus. Once placed, its window stays and hides while
            // the equipment window is closed.
            let bk = ppp(button_viewport_id(id));
            if let Some((b, t)) = spot.button.filter(|_| spot.button_show) {
                st.button.pos = Some(at(b, bk));
                st.tip = Some(at(t, tk));
            }
            match st.button.pos.filter(|_| buttons_on) {
                Some(bpos) => {
                    let visible = spot.button_show && spot.button.is_some() && equip.is_some();
                    let bvid = button_viewport_id(id);
                    let events = clients.events.clone();
                    let builder = own_window(button_title(id), bpos, Vec2::new(button_w, BUTTON_H), visible, false);
                    ctx.show_viewport_deferred(bvid, builder, move |ui, _| calc_button(ui, id, opacity, &events));
                    if visible && (!st.button.visible || st.button_painted != Some(opacity)) {
                        ctx.request_repaint_of(bvid);
                        st.button_painted = Some(opacity);
                    }
                    st.button.open = true;
                    st.button.visible = visible;
                    st.button.put_right(ctx, bvid, bpos);
                }
                None => {
                    // Its window closes with this frame; it starts afresh when it comes back.
                    st.button = OwnWindow { pos: st.button.pos, ..Default::default() };
                    st.button_painted = None;
                }
            }
        }
        // The tip under the calculator button or the circular arrow the mouse is on (one window
        // for all of them; its text changes with what it is under).
        let hovered = *clients.events.hover.lock().unwrap();
        let calc_at = hovered.and_then(|id| clients.shown.get(&id).filter(|s| s.button.visible)?.tip);
        let tip = calc_at.map(|p| (p, tip_text())).or(strip_tip);
        if let Some((pos, text)) = tip {
            clients.tip.pos = Some(pos);
            clients.tip_text = text;
        }
        match clients.tip.pos {
            Some(pos) => {
                let visible = tip.is_some();
                let tip_text = clients.tip_text;
                let vid = tip_viewport_id();
                ctx.show_viewport_deferred(vid, own_window(TIP_TITLE.to_string(), pos, tip_size(tip_text), visible, true), move |ui, _| paint_tip(ui, opacity, tip_text));
                if visible && (!clients.tip.visible || clients.tip_painted != Some((opacity, tip_text))) {
                    ctx.request_repaint_of(vid);
                    clients.tip_painted = Some((opacity, tip_text));
                }
                clients.tip.open = true;
                clients.tip.visible = visible;
                clients.tip.put_right(ctx, vid, pos);
            }
            None => {
                clients.tip = OwnWindow::default();
                clients.tip_painted = None;
            }
        }
        #[cfg(windows)]
        Self::client_windows_ready(ctx, &mut clients);
        self.overlay.clients = Some(clients);
        events
    }

    /// Where the panel of the game window `id` stands now and how far it may be moved there
    /// (screen pixels from the top left of the client area), to start a move.
    pub(super) fn panel_move(&self, id: isize) -> Option<PanelMove> {
        let clients = self.overlay.clients.as_ref()?;
        let spot = clients.watcher.spots().get(&id).copied()?;
        let size = clients.watcher.shared.request.lock().unwrap().panels.iter().find(|p| p.id == id)?.sizes?.panel;
        let a = spot.area;
        Some(PanelMove {
            from: ((spot.pos.0 - a.x) as f32, (spot.pos.1 - a.y) as f32),
            max: ((a.w as i32 - size.0 as i32) as f32, (a.h as i32 - size.1 as i32) as f32),
        })
    }

    /// One game window's panel: its window, placed at `spot` (`k` screen pixels per point of its
    /// monitor), repainted when its content calls for it; `fresh`: every change at once (the
    /// measurement was just started over).
    #[allow(clippy::too_many_arguments)]
    fn show_panel(ctx: &egui::Context, st: &mut Shown, id: isize, panel: Panel, spot: &Spot, only_warnings: bool, hidden: bool, k: f32, fresh: bool) {
        if spot.show {
            st.win.pos = Some(Pos2::new(spot.pos.0 as f32 / k, spot.pos.1 as f32 / k));
        }
        // Never seen yet (minimized since the start): its window opens once it can be seen.
        let Some(pos) = st.win.pos else { return };
        let visible = spot.show && !hidden && !panel.is_empty() && (!only_warnings || !panel.warnings.is_empty());
        let vid = viewport_id(id);
        // Never the focus, never a click: everything goes to the game below.
        let builder = own_window(panel_title(id), pos, panel.size(), visible, true);
        let panel = Arc::new(panel);
        let draw = panel.clone();
        ctx.show_viewport_deferred(vid, builder, move |ui, _| paint(ui, &draw));
        // Repainted when it comes into view and when a warning or its size changed; rates and
        // counts now and then (see `VALUES_EVERY`), at once right after a restart.
        let due = match &st.painted {
            _ if !st.win.visible => true,
            None => true,
            Some((old, _)) if **old == *panel => false,
            Some((old, at)) if !fresh && !old.urgent_change(&panel) => at.elapsed() >= VALUES_EVERY,
            Some(_) => true,
        };
        if visible && due {
            ctx.request_repaint_of(vid);
            st.painted = Some((panel.clone(), Instant::now()));
        }
        st.panel = Some(panel);
        st.win.open = true;
        st.win.visible = visible;
        st.win.put_right(ctx, vid, pos);
    }

    /// Readies our own windows on the game windows (Windows): see `super::win::ready_panel`.
    /// Their windows are found by title once, then only checked.
    #[cfg(windows)]
    fn client_windows_ready(ctx: &egui::Context, clients: &mut ClientOverlays) {
        let lost = |w: &OwnWindow| w.open && w.hwnd.is_none_or(|h| !super::win::is_own(h));
        // Only windows that were asked for (a panel never seen yet has none).
        let missing = lost(&clients.tip) || clients.shown.values().any(|s| lost(&s.win) || lost(&s.button));
        if missing && clients.searched.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
            clients.searched = Some(Instant::now());
            let found = super::win::own_windows(TITLE_PREFIX);
            let find = |title: &str| found.iter().find(|(t, _)| t == title).map(|(_, h)| *h);
            // The button takes clicks, so it is no layered window: nothing to set there. The tip
            // lets them through, like a panel.
            let set = |w: &mut OwnWindow, title: &str, layered: bool| {
                let hwnd = find(title);
                if hwnd != w.hwnd {
                    (w.hwnd, w.layered) = (hwnd, layered);
                }
            };
            for (id, s) in clients.shown.iter_mut() {
                set(&mut s.win, &panel_title(*id), false);
                set(&mut s.button, &button_title(*id), true);
            }
            set(&mut clients.tip, TIP_TITLE, false);
        }
        let mut again = false;
        let wins = clients.shown.values_mut().flat_map(|s| [&mut s.win, &mut s.button]).chain(std::iter::once(&mut clients.tip));
        for w in wins {
            if !w.open {
                continue;
            }
            let ready = match w.hwnd {
                Some(h) => super::win::ready_panel(h, &mut w.layered),
                None => false,
            };
            w.tries = if ready { 0 } else { w.tries + 1 };
            // A window just opened, or winit set its styles anew when it was shown or
            // hidden: look again soon, for a few seconds at most (then with the next frames).
            again |= !ready && w.tries <= 50;
        }
        let handles = clients.shown.iter_mut().map(|(id, s)| (format!("{}{:x}", handle::TITLE_PREFIX, id), &mut s.handle));
        again |= super::handles_ready(handles, &mut clients.searched_buttons);
        if again {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

/// A hidden window of ours for as long as the panels or the calculator buttons are on, or the
/// answers to "Status" in Telegram (`shot`). eframe runs the main window's frames while it is
/// minimized only if it has another window that may be seen, so without one a tracker started
/// minimized (with Windows) would never open the first panel. It is never shown and never painted.
pub(super) fn keeper(ctx: &egui::Context) {
    let builder = egui::ViewportBuilder::default()
        .with_title(KEEPER_TITLE)
        .with_decorations(false)
        .with_taskbar(false)
        .with_active(false)
        .with_inner_size(Vec2::splat(1.0))
        .with_visible(false);
    ctx.show_viewport_deferred(egui::ViewportId::from_hash_of("grindwatch_overlay_keeper"), builder, |_, _| {});
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::LobbyView;

    fn area(x: i32, y: i32, w: u32, h: u32) -> ClientArea {
        ClientArea { x, y, w, h, minimized: false }
    }

    #[test]
    fn buttons_beside_the_panel() {
        let a = area(100, 50, 1920, 1440);
        // The three buttons in a row, centred on the single line's height.
        let s = Sizes { panel: (304, 120), handle: (62, 22), gap: 3, dy: 2 };
        // Right of the panel, beside its top.
        assert_eq!(handle_place(a, (900, 56), s), (900 + 304 + 3, 58));
        // At the right edge of the game window: left of the panel.
        let right = place(Place::Anchor(OverlayAnchor::TopRight), a, s.panel);
        assert_eq!(handle_place(a, right, s), (right.0 - 3 - 62, right.1 + 2));
        // Never outside the game window, also at its bottom edge.
        assert_eq!(handle_place(a, (100, 50 + 1440 - 20), s).1, 50 + 1440 - 22);
        // Beside the single line: the row no higher than the line, level with it.
        let line = Sizes { panel: (380, COMPACT_H as u32), ..s };
        let at = handle_place(a, (900, 56), line);
        assert!(at.1 >= 56 && at.1 + 22 <= 56 + COMPACT_H as i32, "{at:?}");
    }

    #[test]
    fn tip_under_the_arrow_beside_the_panel() {
        let a = area(100, 50, 1920, 1440);
        let s = Sizes { panel: (304, 120), handle: (62, 22), gap: 3, dy: 2 };
        let tip = (260, 22);
        // The strip right of the panel: the tip below the strip, reaching right.
        let pos = (900, 56);
        let strip = handle_place(a, pos, s);
        let win = (pos.0 - a.x, pos.1 - a.y, 304, 120);
        assert_eq!(tip_place(a, win, strip, s.handle, tip), (strip.0, strip.1 + 22 + TIP_GAP));
        // At the right edge the strip stands left of the panel: the tip reaches left, away from it.
        let pos = place(Place::Anchor(OverlayAnchor::TopRight), a, s.panel);
        let strip = handle_place(a, pos, s);
        assert_eq!(strip, (pos.0 - 3 - 62, pos.1 + 2));
        let win = (pos.0 - a.x, pos.1 - a.y, 304, 120);
        assert_eq!(tip_place(a, win, strip, s.handle, tip), (strip.0 + 62 - 260, strip.1 + 22 + TIP_GAP));
    }

    #[test]
    fn a_move_stays_in_the_game_window() {
        let m = PanelMove { from: (791.0, 6.0), max: (1582.0, 1393.0) };
        assert_eq!(m.at((0.0, 0.0)), (791, 6));
        assert_eq!(m.at((-120.4, 300.6)), (671, 307));
        assert_eq!(m.at((-5000.0, -10.0)), (0, 0));
        assert_eq!(m.at((5000.0, 5000.0)), (1582, 1393));
        // A game window smaller than the panel: its top left corner.
        assert_eq!(PanelMove { from: (0.0, 0.0), max: (-40.0, -3.0) }.at((50.0, 50.0)), (0, 0));
    }

    #[test]
    fn panel_places_in_the_game_window() {
        let a = area(100, 50, 1920, 1440);
        let size = (304, 120);
        assert_eq!(place(Place::Anchor(OverlayAnchor::TopCenter), a, size), (100 + (1920 - 304) / 2, 50 + EDGE));
        // Above the EXP strip at the bottom edge.
        assert_eq!(place(Place::Anchor(OverlayAnchor::BottomCenter), a, size), (100 + (1920 - 304) / 2, 50 + 1440 - 24 - EDGE - 120));
        assert_eq!(place(Place::Anchor(OverlayAnchor::TopRight), a, size), (100 + 1920 - 304 - EDGE_RIGHT, 50 + BELOW_MINIMAP));
        // A window smaller than the panel: its top left corner, never outside to the left or top.
        let small = area(-500, 10, 300, 200);
        assert_eq!(place(Place::Anchor(OverlayAnchor::TopRight), small, size), (-500, 10 + 200 - 120));
        assert_eq!(place(Place::Anchor(OverlayAnchor::TopCenter), small, size), (-500, 10 + EDGE));
        // Twice the pixels (a monitor at 200 %): still centred, the HUD gaps stay in pixels.
        assert_eq!(place(Place::Anchor(OverlayAnchor::TopCenter), a, (608, 240)).0, 100 + (1920 - 608) / 2);
    }

    #[test]
    fn button_sits_beside_the_title_bar_of_the_equipment_window() {
        let a = area(100, 50, 1920, 1440);
        let (button, tip) = ((84, 22), (240, 22));
        // The equipment window of tests/fixtures/portrait_equip0.png, as the engine gives it.
        let win = grindwatch::equip::window_rect(1000, 400);
        assert_eq!(win, (887, 363, 280, 194));
        // Right of it, centred on its title bar (16 rows); the tip below, reaching right.
        let at = equip_button_place(a, win, button);
        assert_eq!(at, (100 + 887 + 280 + BUTTON_GAP, 50 + 363 - 3));
        assert_eq!(tip_place(a, win, at, button, tip), (at.0, at.1 + 22 + TIP_GAP));
        // At the right edge of the game window: on its left, the tip reaching left.
        let edge = (1920 - 280 - 20, 300, 280, 194);
        let at = equip_button_place(a, edge, button);
        assert_eq!(at, (100 + 1620 - BUTTON_GAP - 84, 50 + 300 - 3));
        assert_eq!(tip_place(a, edge, at, button, tip), (at.0 + 84 - 240, at.1 + 22 + TIP_GAP));
        // Right at the top of the game window: inside it; at the bottom the tip goes above.
        let top = (500, 0, 280, 194);
        assert_eq!(equip_button_place(a, top, button).1, 50);
        let low = (500, 1440 - 30, 280, 194);
        let at = equip_button_place(a, low, button);
        assert_eq!(tip_place(a, low, at, button, tip).1, at.1 - TIP_GAP - 22);
        // Twice the pixels (a monitor at 200 %): the button grows, it stays centred on the title.
        assert_eq!(equip_button_place(a, win, (168, 44)), (100 + 887 + 280 + BUTTON_GAP, 50 + 363 - 14));
        // No room on either side (a narrow game window): right of it, inside the game window.
        let narrow = area(0, 0, 400, 300);
        assert_eq!(equip_button_place(narrow, (60, 40, 280, 194), button), (400 - 84, 37));
    }

    #[test]
    fn button_shows_only_at_an_open_equipment_window() {
        // The test windows (`GRINDWATCH_FAKE_WINDOWS` unset): no client area, nothing to place.
        let ask = Ask { id: 1, sizes: None, button: Some(ButtonAsk { size: (84, 22), tip: (240, 22), win: (0, 0, 280, 194) }) };
        if std::env::var_os("GRINDWATCH_FAKE_WINDOWS").is_none() {
            assert_eq!(locate(Place::Anchor(OverlayAnchor::TopCenter), &ask), None);
        }
        // A named character with its equipment window open; the button is for named ones only.
        let mut c = char_view();
        assert!(named(&c) && c.equip_win.is_none());
        c.equip_win = Some((887, 363, 280, 194));
        c.name = "Name wird erkannt…".into();
        assert!(!named(&c));
    }

    fn stat(k: usize, label: &'static str, value: &str, color: Color32) -> Stat {
        Stat { label, value: value.into(), color, width: STAT_W[k], big: k == 0 }
    }

    fn four() -> Vec<Stat> {
        vec![stat(0, "EXP/h", "8,80 Mio", BASE), stat(1, "Level-Up in", "1:45 h", TEXT), stat(2, "Zeny/h", "82,7k", TEXT), stat(3, "Kills/h", "412", TEXT)]
    }

    fn panel() -> Panel {
        Panel {
            compact: false,
            width: FULL_W,
            stats: four(),
            run: None,
            pots: Vec::new(),
            warnings: Vec::new(),
            opacity: 1.0,
        }
    }

    #[test]
    fn panel_grows_with_its_rows() {
        let plain = panel();
        let base = plain.size();
        assert_eq!(base.x, FULL_W);
        assert!(base.x >= 290.0 && base.x <= 310.0);
        assert_eq!(base.y, (2.0 * PAD_Y + STATS_H).ceil(), "the figures alone, no line under them");
        let run = RunRow { when: "bis 22:10".into(), fg: BG, bg: BASE, side: "noch 25 min".into() };
        let pot = PotRow { label: "SP-Pots", icons: Vec::new(), dot: SP, count: "1.240".into(), color: TEXT, sub: "reicht ~6 h".into() };
        let full = Panel { run: Some(run), pots: vec![pot.clone(), PotRow { label: "Heal-Pots", ..pot }], warnings: vec![("Autohunt aus".into(), WARN), ("Inventar bald voll".into(), WARN)], ..panel() };
        let grown = full.size();
        assert_eq!(grown.y, (base.y + DIVIDER + ROW_H + 2.0 * (ROW_GAP + POT_ROW_H) + WARN_TOP + 2.0 * WARN_H + WARN_GAP).ceil());
        assert!(grown.y <= 200.0, "{grown:?}");
        // About 60 % of the card before (416 x 245 points with every row).
        assert!(grown.x * grown.y <= 0.62 * 416.0 * 245.0, "{grown:?}");
        // A new rate waits a little, a warning shows at once.
        let faster = Panel { stats: vec![stat(0, "EXP/h", "9,10 Mio", BASE), stat(1, "Level-Up in", "1:40 h", TEXT), stat(2, "Zeny/h", "83,0k", TEXT), stat(3, "Kills/h", "420", TEXT)], ..panel() };
        assert!(faster != plain && !plain.urgent_change(&faster));
        assert!(plain.urgent_change(&Panel { warnings: vec![("Autohunt aus".into(), WARN)], ..panel() }));
        // The single line: one height whatever it shows.
        let line = Panel { compact: true, width: 300.0, ..full.clone() };
        assert_eq!(line.size(), Vec2::new(300.0, COMPACT_H));
        // Parts switched off: only what is left, no gap before the first; nothing left, nothing shown.
        let pots_only = Panel { stats: Vec::new(), run: None, warnings: Vec::new(), ..full.clone() };
        assert_eq!(pots_only.size().y, (2.0 * PAD_Y + POT_ROW_H + ROW_GAP + POT_ROW_H).ceil());
        let exp_only = Panel { stats: vec![stat(0, "EXP/h", "8,80 Mio", BASE)], ..panel() };
        assert_eq!(exp_only.size(), base);
        assert!(Panel { stats: Vec::new(), ..panel() }.is_empty() && !plain.is_empty());
    }

    #[test]
    fn the_five_minutes_widen_the_card() {
        // Four figures or fewer: the usual card, they share its width.
        assert_eq!(card_width(&four()), FULL_W);
        assert_eq!(card_width(&four()[..2]), FULL_W);
        assert_eq!(card_width(&[]), FULL_W);
        // EXP/h of the last 5 minutes on top: each figure keeps its width, the card grows by it.
        let mut five = four();
        five.insert(1, stat(4, "EXP/h 5 Min", "9,40 Mio", BASE));
        assert_eq!(card_width(&five), FULL_W + STAT_W[4]);
        // Without the 15 minutes the four still fit the usual card.
        five.remove(0);
        assert_eq!(card_width(&five), FULL_W);
    }

    #[test]
    fn compact_line_is_as_wide_as_its_content() {
        // Every character 7 points wide.
        let measure = |s: &str, _: FontId| s.chars().count() as f32 * 7.0;
        let mut p = Panel { compact: true, ..panel() };
        // EXP/h only: "8,80 Mio", "/h": 10 characters and a gap of 2.5.
        p.stats.truncate(1);
        let plain = compact_width(&p, measure);
        assert_eq!(plain, ((10.0 * 7.0 + 2.5 + 2.0 * COMPACT_PAD) / 8.0).ceil() * 8.0);
        // Another figure with its label: "Kills/h", "412", a gap of 4 and a line between.
        let mut kills = p.clone();
        kills.stats.push(stat(3, "Kills/h", "412", TEXT));
        assert_eq!(compact_width(&kills, measure), ((20.0 * 7.0 + 2.5 + 4.0 + SEP + 2.0 * COMPACT_PAD) / 8.0).ceil() * 8.0);
        p.pots = vec![PotRow { label: "SP-Pots", icons: Vec::new(), dot: SP, count: "1.240".into(), color: TEXT, sub: String::new() }];
        let with_pots = compact_width(&p, measure);
        assert!(with_pots >= plain + SEP + COMPACT_ICON + 4.0 + 35.0 - 8.0, "{plain} {with_pots}");
        // A long warning is cut, the line stays below its maximum.
        p.warnings = vec![("x".repeat(200), BAD)];
        let warned = compact_width(&p, measure);
        assert!(warned <= with_pots + SEP + 11.0 + COMPACT_WARN_MAX + 8.0 && warned <= COMPACT_MAX, "{warned}");
        assert!(COMPACT_H <= 26.0);
    }

    /// The longest texts each place of the card shows, measured with the app's own fonts: they
    /// fit there, nothing runs into the next column. (Longer ones, like a problem of the hunt
    /// with its time, are cut with "…" by `text`.)
    #[test]
    fn longest_texts_fit_their_columns() {
        let inner = FULL_W - 2.0 * PAD_X;
        assert_eq!(STAT_W[..4].iter().sum::<f32>(), inner);
        assert!(COL_EXTRA + MAX_ICONS as f32 * ICON + (MAX_ICONS - 1) as f32 * ICON_GAP <= COL_TAIL - 4.0);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::ui::font_definitions());
        let mut bad: Vec<String> = Vec::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let w = |s: &str, font: FontId| ui.painter().layout_no_wrap(s.to_string(), font, TEXT).size().x;
            let mut fits = |what: &str, width: f32, room: f32| {
                if width > room {
                    bad.push(format!("{what}: {width:.1} > {room:.1}"));
                }
            };
            // The figures, label over value.
            let stat_values: [&[&str]; 7] = [
                &["≈ 88,8 Mio", "≈ 8,88 Mio", MEASURING],
                &["9:59 h", "123 h", "< 16 min", "≈ 9:59 h", MEASURING],
                &["≈ 88,8k", "≈ 888k", "≈ 1,2M", MEASURING],
                &["12.345", "1.412"],
                &["≈ 88,8 Mio", "≈ 8,88 Mio", "888k", MEASURING],
                &["9:59 h", "123 h", "< 16 min", MEASURING],
                &["88,8k", "888k", "8,8M", "8.888", MEASURING],
            ];
            let stat_labels: [&[&str]; 7] = [&["EXP/h"], &["Level-Up in"], &["Zeny/h"], &["Party-Kills/h", "Kills/h"], &["EXP/h 5 Min"], &["Job-Level-Up in"], &["DPS"]];
            for k in 0..7 {
                let room = STAT_W[k] - STAT_GAP;
                for l in stat_labels[k] {
                    fits(l, w(l, reg(F_STAT_LABEL)), room);
                }
                for v in stat_values[k] {
                    fits(v, w(v, if k == 0 { semi(F_EXP) } else { semi(F_STAT) }), room);
                }
            }
            // The rows: label, value, then what follows.
            for l in ["Entleeren", "Heal-Pots", "SP-Pots", "Converter"] {
                fits(l, w(l, reg(F_LABEL)), COL_VALUE - 5.0);
            }
            for v in ["100 %", "12.345", "alle?"] {
                fits(v, w(v, semi(F_VALUE)), COL_EXTRA - COL_VALUE - 4.0);
            }
            for v in ["reicht ~9:59 h", "Inventar zu"] {
                fits(v, w(v, reg(F_SMALL)), inner - COL_TAIL);
            }
            // The storage run: a near one with its time left, a later one as a window.
            fits("bis 22:25 noch 25 min", 12.0 + w("bis 22:25", semi(F_TAG)) + 6.0 + w("noch 25 min", reg(F_SMALL)), inner - COL_VALUE);
            fits("zwischen", 12.0 + w("zwischen 25:00 und 26:00", semi(F_TAG)), inner - COL_VALUE);
            // The panel's own warnings.
            let room = warn_band(0.0, 0.0, inner).width() - WARN_TEXT - 5.0;
            for s in [
                "Inventar zu: Pots und Gewicht unbekannt",
                "Inventar zu: Gewicht unbekannt",
                "Inventar nicht im Tab mit den Tränken",
                "SP leer: SP-Pots vermutlich alle",
                "Heal-Pots reichen noch ~2:59 h",
                "In der Char-Auswahl seit 22:41",
                "Autohunt aus, letzte EXP vor 59 min",
                "Inventar voll in 25 min",
            ] {
                fits(s, w(s, reg(F_WARN)), room);
            }
            // The calculator button and its tip.
            fits(BUTTON_LABEL, 10.0 + 10.0 + 6.0 + w(BUTTON_LABEL, semi(12.0)) + 8.0, BUTTON_W);
            fits(TIP_TEXT, w(TIP_TEXT, reg(F_TIP)), 260.0);

            // The same in every language.
            use grindwatch::i18n::{fill, tr_ctx_in, tr_in, Lang};
            let mut wide: Vec<String> = Vec::new();
            for l in Lang::ALL {
                let code = l.code();
                let t = |de: &'static str| tr_in(l, de).to_string();
                let f = |de: &'static str, v: &str| fill(tr_in(l, de), &[&v]);
                let mut fits = |what: String, font: FontId, room: f32| {
                    let width = w(&what, font);
                    if width > room {
                        bad.push(format!("{code} {what}: {width:.1} > {room:.1}"));
                    }
                };
                fits(tr_ctx_in(l, "Overlay", "Level-Up in").to_string(), reg(F_STAT_LABEL), STAT_W[1] - STAT_GAP);
                fits(t("Party-Kills/h"), reg(F_STAT_LABEL), STAT_W[3] - STAT_GAP);
                fits(t("EXP/h 5 Min"), reg(F_STAT_LABEL), STAT_W[4] - STAT_GAP);
                fits(tr_ctx_in(l, "Overlay", "Job-Level-Up in").to_string(), reg(F_STAT_LABEL), STAT_W[5] - STAT_GAP);
                for k in 1..7 {
                    fits(t("misst…"), semi(F_STAT), STAT_W[k] - STAT_GAP);
                }
                fits(t("misst…"), semi(F_EXP), STAT_W[0] - STAT_GAP);
                for l2 in [t("Entleeren"), tr_ctx_in(l, "Overlay", "Heal-Pots").to_string(), tr_ctx_in(l, "Overlay", "SP-Pots").to_string(), tr_ctx_in(l, "Overlay", "Converter").to_string(), t("Pfeile")] {
                    fits(l2, reg(F_LABEL), COL_VALUE - 5.0);
                }
                fits(t("alle?"), semi(F_VALUE), COL_EXTRA - COL_VALUE - 4.0);
                fits(f("reicht ~{}", "9:59 h"), reg(F_SMALL), inner - COL_TAIL);
                fits(t("Inventar zu"), reg(F_SMALL), inner - COL_TAIL);
                let near = 12.0 + w(&f("bis {}", "22:25"), semi(F_TAG)) + 6.0 + w(&f("noch {}", "25 min"), reg(F_SMALL));
                if near > inner - COL_VALUE {
                    wide.push(format!("{code} bis … noch …: {near:.1} > {:.1}", inner - COL_VALUE));
                }
                let later = fill(tr_in(l, "zwischen {} und {}"), &[&"25:00", &"26:00"]);
                fits(later, semi(F_TAG), inner - COL_VALUE - 12.0);
                let room = warn_band(0.0, 0.0, inner).width() - WARN_TEXT - 5.0;
                for s in [
                    t("Inventar zu: Pots und Gewicht unbekannt"),
                    t("Inventar zu: Converter und Gewicht unbekannt"),
                    t("Inventar zu: Pots unbekannt"),
                    t("Inventar zu: Converter unbekannt"),
                    t("Inventar zu: Gewicht unbekannt"),
                    t("Inventar nicht im Tab mit den Tränken"),
                    t("SP leer: SP-Pots vermutlich alle"),
                    f("Heal-Pots reichen noch ~{}", "2:59 h"),
                    f("SP-Pots reichen noch ~{}", "2:59 h"),
                    f("Converter reichen noch ~{}", "2:59 h"),
                    f("Pfeile reichen noch ~{}", "2:59 h"),
                    t("Heal-Pots alle"),
                    t("SP-Pots alle"),
                    t("Converter alle"),
                    t("Pfeile alle"),
                    t("Inventar fast voll"),
                    t("Inventar bald voll"),
                    f("In der Char-Auswahl seit {}", "22:41"),
                    f("Autohunt aus, letzte EXP vor {}", "59 min"),
                    f("Inventar voll in {}", "25 min"),
                ] {
                    fits(s, reg(F_WARN), room);
                }
                fits(t("Diesen Char im Landgris-Rechner öffnen"), reg(F_TIP), 260.0);
            }
            bad.extend(wide);
        })
        // No window takes the textures (the fonts' atlas): dropped on purpose.
        .textures_delta
        .clear();
        assert!(bad.is_empty(), "{bad:#?}");
    }

    fn char_view() -> CharView {
        CharView {
            name: "Lisel_Hexe".into(),
            autohunt: Some(true),
            hunt: (Tone::Good, "Läuft".into()),
            inv_view: InvView::Potions,
            pots_active: true,
            weight_warn: 0.66,
            weight_soon: 0.55,
            weight_full: 0.68,
            ..Default::default()
        }
    }

    #[test]
    fn figures_of_a_hunting_character() {
        let mut c = char_view();
        let all = OverlayFields::default();
        let s = stats(&c, &all);
        assert_eq!(s.iter().map(|s| s.value.as_str()).collect::<Vec<_>>(), vec![MEASURING, MEASURING, MEASURING, "–", "–"]);
        c.base_per_h = Some(8_800_000.0);
        c.base_per_h_short = Some(9_400_000.0);
        c.eta_secs = Some(6300.0);
        c.zeny_per_h = Some(82_700.0);
        c.kills = Some(37);
        let s = stats(&c, &all);
        assert_eq!(s[0], stat(0, "EXP/h", "8,80 Mio", BASE));
        // The last 5 minutes right beside the 15.
        assert_eq!(s[1], stat(4, "EXP/h 5 Min", "9,40 Mio", BASE));
        assert_eq!(s[2].value, "1:45 h");
        assert_eq!(s[3].value, "82,7k");
        // The count until there is a rate, then the rate.
        assert_eq!((s[4].label, s[4].value.as_str()), ("Kills", "37"));
        c.kills_per_h = Some(411.6);
        assert_eq!((stats(&c, &all)[4].label, stats(&c, &all)[4].value.as_str()), ("Kills/h", "412"));
        // Mostly estimated lines in the 5 minutes: "≈".
        c.short_estimated = true;
        assert_eq!(stats(&c, &all)[1].value, "≈ 9,40 Mio");
        // Estimated from the bar: "≈", still in the colour of base EXP; no 5 minutes then.
        c.rate_estimated = true;
        c.base_per_h_short = None;
        assert_eq!(stats(&c, &all)[0], stat(0, "EXP/h", "≈ 8,80 Mio", BASE));
        assert_eq!((stats(&c, &all)[1].value.as_str(), stats(&c, &all)[1].color), ("–", MUTED));
        // In the character select the values are from before.
        c.lobby = Some(LobbyView { label: "Char-Auswahl".into(), since: "22:41".into(), line: "In der Char-Auswahl seit 22:41".into() });
        assert!(stats(&c, &all).iter().all(|s| s.color == MUTED));
        // Only the figures switched on, in their order.
        let some = OverlayFields { level_up: false, zeny: false, ..all };
        assert_eq!(stats(&c, &some).iter().map(|s| s.label).collect::<Vec<_>>(), ["EXP/h", "EXP/h 5 Min", "Kills/h"]);
        let no_short = OverlayFields { exp_short: false, ..some };
        assert_eq!(stats(&c, &no_short).iter().map(|s| s.label).collect::<Vec<_>>(), ["EXP/h", "Kills/h"]);
        assert_eq!(warnings(&c), vec![("In der Char-Auswahl seit 22:41".to_string(), WARN)]);
    }

    /// DPS: off at first (it widens the card); switched on, the last 5 minutes, muted after a
    /// minute without an own hit.
    #[test]
    fn dps_is_a_figure_of_its_own() {
        let mut c = char_view();
        let all = OverlayFields::default();
        assert!(!all.dps && stats(&c, &all).iter().all(|s| s.label != "DPS"));
        let on = OverlayFields { dps: true, ..all };
        let at = |c: &CharView| stats(c, &on).into_iter().find(|s| s.label == "DPS").expect("DPS");
        assert_eq!((at(&c).value.as_str(), at(&c).color, at(&c).width), ("–", MUTED, STAT_W[6]));
        let r = grindwatch::dps::Rate { dps: 12_345.0, hits_per_sec: 2.5, secs: 120.0, damage: 1_481_400, hits: 300, per_hit: 4938.0, max_hit: 9870 };
        c.dps = grindwatch::dps::DpsView { recent: Some(r), session: Some(r), last_hit_ago: Some(1.0), hits_seen: 310, dealt_ever: true, taken_only: false };
        assert_eq!((at(&c).value.as_str(), at(&c).color), ("12,3k", TEXT));
        c.dps.last_hit_ago = Some(90.0);
        assert_eq!(at(&c).color, MUTED);
    }

    #[test]
    fn job_level_up_is_a_figure_of_its_own() {
        let mut c = char_view();
        // Off at first: a panel of an earlier version stays as it was.
        let all = OverlayFields::default();
        assert!(!all.job_up && stats(&c, &all).iter().all(|s| s.label != "Job-Level-Up in"));
        let job = OverlayFields { job_up: true, ..all };
        let at = |c: &CharView| stats(c, &job).into_iter().find(|s| s.label == "Job-Level-Up in").expect("Job-Level-Up in");
        // Right after the time to the base level, in its own column.
        let labels: Vec<&str> = stats(&c, &job).iter().map(|s| s.label).collect();
        assert_eq!(labels[..4], ["EXP/h", "EXP/h 5 Min", "Level-Up in", "Job-Level-Up in"]);
        assert_eq!((at(&c).value.as_str(), at(&c).color, at(&c).width), (MEASURING, MUTED, STAT_W[5]));
        // 266 of 421 px at +12,4 % per hour: 2:58 h; one time, the range is in the character's view.
        c.job_pct_per_h = Some(12.4);
        c.job_fill_px = Some((266, 421));
        c.job_eta = Some((10_690.0, 10_276.0, 11_104.0));
        assert_eq!((at(&c).value.as_str(), at(&c).color), ("2:58 h", TEXT));
        // On the last pixel: it may come any moment.
        c.job_eta = Some((60.0, 0.0, 130.0));
        assert_eq!(at(&c).value, "< 3 min");
        // A bar that does not move (the highest job level): "–".
        c.job_eta = None;
        assert_eq!((at(&c).value.as_str(), at(&c).color), ("–", MUTED));
        // Six figures widen the card by the job's column.
        assert_eq!(card_width(&stats(&c, &job)), FULL_W + STAT_W[4] + STAT_W[5]);
    }

    fn run(from: f64, until: f64, chars: &[&str]) -> Run {
        Run { from, until, chars: chars.iter().map(|s| s.to_string()).collect(), everyone: false, before_sleep: false, before_woe: false, before_away: false, full_at_night: Vec::new() }
    }

    #[test]
    fn storage_run_of_the_character() {
        let clock = |s: f64| format!("{:02}:{:02}", 22 + (s / 3600.0) as i64, (s / 60.0) as i64 % 60);
        let plan = vec![run(0.0, 1500.0, &["Knecht", "Sage"]), run(10_800.0, 14_400.0, &["Lisel_Hexe"])];
        // Due now: orange, with the time left.
        let r = run_row(&plan, 0.0, "Sage", clock).unwrap();
        assert_eq!((r.when.as_str(), r.fg, r.bg, r.side.as_str()), ("bis 22:25", BG, BASE, "noch 25 min"));
        // Red in its last 15 minutes.
        assert_eq!(run_row(&plan, 700.0, "Sage", clock).unwrap().bg, BAD);
        // A later run: quiet, as a window.
        let r = run_row(&plan, 0.0, "Lisel_Hexe", clock).unwrap();
        assert_eq!((r.when.as_str(), r.bg), ("zwischen 25:00 und 26:00", LINE));
        let mut before = plan.clone();
        before[1].before_sleep = true;
        assert_eq!(run_row(&before, 0.0, "Lisel_Hexe", clock).unwrap().side, "vor dem Schlafen");
        assert_eq!(run_row(&plan, 0.0, "Name wird erkannt…", clock), None);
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
        // The battle log after the hunt.
        c.chat_hint = vec![("Kampflog nicht erkannt".into(), String::new(), String::new())];
        assert_eq!(warnings(&c), vec![w("Autohunt aus", WARN), w("Kampflog nicht erkannt", WARN)]);
        c.chat_hint.clear();
        c.hunt = (Tone::Good, "Läuft".into());
        assert_eq!(warnings(&c), vec![]);
        // Gone, and dry with the inventory closed.
        c.heal_on = true;
        c.heal = Some((0, Some(50.0), 3.0));
        assert_eq!(warnings(&c), vec![w("Heal-Pots alle", BAD)]);
        c.heal_on = false;
        // Converters: three left at three an hour, then gone.
        c.conv_on = true;
        c.conv = Some((3, Some(3.0), 5.0));
        assert_eq!(warnings(&c), vec![w("Converter reichen noch ~1:00 h", WARN)]);
        c.conv = Some((2, Some(3.0), 5.0));
        assert_eq!(warnings(&c), vec![w("Converter reichen noch ~40 min", BAD)]);
        c.conv = Some((0, Some(3.0), 5.0));
        assert_eq!(warnings(&c), vec![w("Converter alle", BAD)]);
        c.conv = Some((30, Some(3.0), 5.0));
        assert_eq!(warnings(&c), vec![]);
        c.conv_on = false;
        c.pots_dry = true;
        assert_eq!(warnings(&c), vec![w("SP leer: SP-Pots vermutlich alle", BAD)]);
        c.pots_dry = false;
        // The inventory on another tab for a while.
        c.inv_view = InvView::OtherTab;
        c.inv_since = 120.0;
        assert_eq!(warnings(&c), vec![w("Inventar nicht im Tab mit den Tränken", WARN)]);
        // Out of pots mode the tab does not matter, a closed inventory only for the weight.
        c.pots_active = false;
        assert_eq!(warnings(&c), vec![]);
        c.inv_view = InvView::Closed;
        assert_eq!(warnings(&c), vec![w("Inventar zu: Gewicht unbekannt", WARN)]);
        c.pots_active = true;
        assert_eq!(warnings(&c), vec![w("Inventar zu: Pots und Gewicht unbekannt", WARN)]);
        // The weight read from the full Basic Information window: the closed inventory costs
        // the potions only, and without pots mode nothing.
        c.weight_basic = true;
        assert_eq!(warnings(&c), vec![w("Inventar zu: Pots unbekannt", WARN)]);
        c.pots_active = false;
        assert_eq!(warnings(&c), vec![]);
        c.pots_active = true;
        c.weight_basic = false;
        // Loot switched off by the player: the weight does not matter, the potions still do.
        c.loot_off = true;
        assert_eq!(warnings(&c), vec![w("Inventar zu: Pots unbekannt", WARN)]);
        c.pots_active = false;
        assert_eq!(warnings(&c), vec![]);
        c.pots_active = true;
        c.loot_off = false;
        c.inv_view = InvView::Potions;
        // Full in 20 minutes; almost full without a forecast; nothing while autohunt is off.
        c.weight_full_secs = Some(1200.0);
        assert_eq!(warnings(&c), vec![w("Inventar voll in 20 min", WARN)]);
        c.weight_full_secs = None;
        c.weight = Some((1680, 2400, 5.0));
        assert_eq!(warnings(&c), vec![w("Inventar fast voll", BAD)]);
        // A character that loots nothing does not get fuller.
        c.no_loot = true;
        assert_eq!(warnings(&c), vec![]);
        c.no_loot = false;
        c.autohunt = Some(false);
        assert_eq!(warnings(&c), vec![]);
    }
}
