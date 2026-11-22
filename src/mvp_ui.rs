//! The MVP page: the crown among the buttons at the top (see `grindwatch::mvp`). What the game
//! said about each MVP (appeared, defeated, the boss alarm's time) and when it appears next as
//! far as that is known, the switch for the messages, and the lines read lately.

use super::{reg, semi, App, CARD_EDGE, GOOD, MUTED, SURFACE, TEXT, WARN};
use eframe::egui::{self, Color32, Pos2, RichText, Sense, Stroke, Vec2};
use grindwatch::mvp::{self, Timer};
use grindwatch::notify::duration_words;
use grindwatch::telegram::Cmd;
use grindwatch::{tr, trf};
use std::time::Duration;

/// The gold of the crown.
const GOLD: Color32 = Color32::from_rgb(255, 199, 64);

/// The MVP crown (our own drawing), about 20 × 16 around `c` at `k` = 1: a golden band with three
/// points, a jewel on each and a red one in the band. `bright`: hovered or open.
pub(super) fn paint_crown(p: &egui::Painter, c: Pos2, k: f32, bright: bool) {
    let v = |x: f32, y: f32| c + Vec2::new(x * k, y * k);
    let lift = |col: Color32| if bright { col.gamma_multiply(1.12) } else { col };
    let (light, gold, dark) = (lift(Color32::from_rgb(255, 232, 140)), lift(GOLD), lift(Color32::from_rgb(196, 128, 22)));
    // The three points over the band: the middle one highest, the dips between them.
    p.add(egui::Shape::convex_polygon(vec![v(-9.5, 4.0), v(-9.5, -6.0), v(-5.0, -0.5)], gold, Stroke::NONE));
    p.add(egui::Shape::convex_polygon(vec![v(-5.6, 4.0), v(0.0, -8.5), v(5.6, 4.0)], light, Stroke::NONE));
    p.add(egui::Shape::convex_polygon(vec![v(5.0, -0.5), v(9.5, -6.0), v(9.5, 4.0)], gold, Stroke::NONE));
    // The band, darker at its foot.
    p.add(egui::Shape::convex_polygon(vec![v(-9.5, 3.0), v(9.5, 3.0), v(9.5, 7.5), v(-9.5, 7.5)], gold, Stroke::NONE));
    p.line_segment([v(-9.5, 7.5), v(9.5, 7.5)], Stroke::new(1.2 * k, dark));
    // A jewel on each point and a red one in the band.
    for (x, y) in [(-9.5, -6.0), (0.0, -8.5), (9.5, -6.0)] {
        p.circle_filled(v(x, y), 1.5 * k, Color32::WHITE);
    }
    p.circle_filled(v(0.0, 5.2), 1.7 * k, Color32::from_rgb(214, 48, 64));
}

/// A card as the other pages have them.
fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE.fill(SURFACE).stroke(Stroke::new(1.0, CARD_EDGE)).corner_radius(12).inner_margin(egui::Margin { left: 16, right: 16, top: 14, bottom: 14 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// A line of text that wraps.
fn note(ui: &mut egui::Ui, text: &str, size: f32, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).font(reg(size)).color(color)).wrap());
}

/// What the tab says about one MVP's timer at Unix time `now`, and its colour: when it appears
/// next (green when due within five minutes), else when it was last defeated or appeared.
fn timer_line(t: &Timer, now: i64) -> (String, Color32) {
    let ago = |at: i64| duration_words((now - at).max(0) as f64);
    if let Some(due) = t.due {
        let how = if t.due_exact { tr!("laut Boss-Alarm des Spiels") } else { tr!("gelernt aus den Ansagen") };
        if due > now {
            let color = if due - now <= mvp::REMIND_BEFORE { GOOD } else { TEXT };
            return (trf!("erscheint um {} (in {}, {})", mvp::clock(due), duration_words((due - now) as f64), how), color);
        }
        return (trf!("sollte seit {} da sein ({}, {})", mvp::clock(due), ago(due), how), WARN);
    }
    match (t.killed, t.spawned) {
        (Some(k), sp) if sp.is_none_or(|s| s < k) => (trf!("besiegt um {} (vor {}), wann es wieder erscheint, ist noch nicht bekannt", mvp::clock(k), ago(k)), MUTED),
        (_, Some(s)) => (trf!("erschienen um {} (vor {})", mvp::clock(s), ago(s)), TEXT),
        _ => (String::new(), MUTED),
    }
}

impl App {
    /// The crown among the buttons at the top: opens the MVP page. Its dot: an MVP is due within
    /// five minutes.
    pub(super) fn mvp_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
        let now = chrono::Local::now().timestamp();
        let soon = mvp::book().timers.mvps.values().any(|t| t.due.is_some_and(|d| d >= now && d - now <= mvp::REMIND_BEFORE));
        let tip = tr!("MVP-Timer: was das Spiel über MVPs ansagt und wann sie wieder erscheinen");
        Self::page_button(ui, active, soon, false, tip, |p, c, lit, _| paint_crown(p, c + Vec2::new(0.0, 0.5), 0.9, lit))
    }

    /// The MVP page.
    pub(super) fn mvp_view(&mut self, ui: &mut egui::Ui) {
        let now = chrono::Local::now().timestamp();
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                paint_crown(ui.painter(), r.center(), 0.95, false);
                ui.label(RichText::new(tr!("MVP-Timer")).font(semi(14.5)).color(TEXT));
            });
            ui.add_space(8.0);
            note(
                ui,
                tr!("Der Tracker liest den Chat aller Clients mit. Sagt das Spiel ein MVP an (erschienen oder besiegt) oder nennt der Boss-Alarm eines Boss-Detektors die Zeit bis zum Erscheinen, steht es hier mit seinem Timer. Die Zeit bis zum nächsten Erscheinen kennt der Tracker, sobald der Boss-Alarm sie sagt, oder sobald er nach einer Ansage „besiegt“ das nächste „erschienen“ gelesen hat: dann rechnet er mit der kürzesten Zeit, die er dazwischen gesehen hat."),
                12.5,
                MUTED,
            );
            ui.add_space(6.0);
            let on = self.notifier.state().cfg.mvp_msg;
            if Self::switch_row(ui, on, tr!("Nachricht per Telegram oder WhatsApp, und eine Erinnerung 5 Minuten vorher")) {
                self.notifier.state().cfg.mvp_msg = !on;
                self.notifier.send(Cmd::Save);
            }
        });
        ui.add_space(10.0);
        let book = mvp::book();
        card(ui, |ui| {
            ui.label(RichText::new(tr!("Timer")).font(semi(13.5)).color(TEXT));
            ui.add_space(6.0);
            let listed = book.timers.listed();
            if listed.is_empty() {
                note(ui, tr!("Noch keine Ansage zu einem MVP gelesen. Sobald das Spiel eins ansagt, steht es hier."), 12.5, MUTED);
            }
            for (name, t) in listed {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(name).font(semi(13.0)).color(GOLD));
                    let (line, color) = timer_line(t, now);
                    ui.label(RichText::new(line).font(reg(12.5)).color(color));
                });
                if let Some((lo, hi)) = t.respawn {
                    let span = if lo == hi { duration_words(lo as f64) } else { format!("{} – {}", duration_words(lo as f64), duration_words(hi as f64)) };
                    note(ui, &trf!("Zeit von „besiegt“ bis „erschienen“ bisher: {}", span), 11.5, MUTED);
                }
                ui.add_space(4.0);
            }
            ui.add_space(4.0);
            note(ui, &trf!("MVPs des Spiels: {}", mvp::MVPS.join(", ")), 11.0, MUTED);
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(RichText::new(tr!("Zuletzt gelesen")).font(semi(13.5)).color(TEXT));
            ui.add_space(6.0);
            if book.lines.is_empty() {
                note(ui, tr!("Seit dem Start des Trackers noch keine Zeile, die ein MVP nennt. Alle Zeilen stehen auch in mvp-ansagen.csv im Datenordner."), 12.0, MUTED);
            }
            for (at, who, line) in book.lines.iter().rev() {
                note(ui, &format!("{}  {}  {}", mvp::clock(*at), who, line), 12.0, TEXT);
            }
        });
        drop(book);
        // The countdowns move.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}
