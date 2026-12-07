//! The MVP page: the MVP sign among the buttons at the top (see `grindwatch::mvp`). What the game
//! said about each MVP (appeared, defeated, the boss alarm's time) and when it appears next as
//! far as that is known (right under the switches: the timer itself, the messages, the reminders),
//! the mini bosses left alive (see `grindwatch::bossmarks`), the sound and the message when a
//! character meets a mini boss, the message when one finds a mini boss's card (see
//! `grindwatch::miniboss`) and the lines read lately.

use super::{reg, semi, App, CARD_EDGE, GOOD, MUTED, SURFACE, TEXT, WARN};
use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use grindwatch::bossmarks;
use grindwatch::miniboss;
use grindwatch::mvp::{self, Timer};
use grindwatch::notify::duration_words;
use grindwatch::telegram::Cmd;
use grindwatch::{tr, trf};
use std::time::Duration;

/// The gold of the crown.
const GOLD: Color32 = Color32::from_rgb(255, 199, 64);

/// The MVP sign (our own drawing), about 22 × 20 around `c` at `k` = 1: a small golden crown over
/// a red plate with a golden rim that says "MVP" (the user, 22.11.2026: "ein MVP-Symbol, wo auch
/// MVP drin steht"). `bright`: hovered or open.
pub(super) fn paint_mvp(p: &egui::Painter, c: Pos2, k: f32, bright: bool) {
    let v = |x: f32, y: f32| c + Vec2::new(x * k, y * k);
    let lift = |col: Color32| if bright { col.gamma_multiply(1.12) } else { col };
    let (light, gold) = (lift(Color32::from_rgb(255, 232, 140)), lift(GOLD));
    let red = lift(Color32::from_rgb(178, 30, 46));
    // The crown: three points over its band, the middle one highest, a jewel on it.
    p.add(egui::Shape::convex_polygon(vec![v(-7.0, -2.6), v(-7.0, -8.2), v(-3.4, -4.6)], gold, Stroke::NONE));
    p.add(egui::Shape::convex_polygon(vec![v(-4.2, -2.6), v(0.0, -10.8), v(4.2, -2.6)], light, Stroke::NONE));
    p.add(egui::Shape::convex_polygon(vec![v(3.4, -4.6), v(7.0, -8.2), v(7.0, -2.6)], gold, Stroke::NONE));
    p.rect_filled(Rect::from_min_max(v(-7.0, -3.8), v(7.0, -1.8)), CornerRadius::ZERO, gold);
    p.circle_filled(v(0.0, -10.4), 1.1 * k, Color32::WHITE);
    // The plate with the word.
    let plate = Rect::from_min_max(v(-11.5, -1.4), v(11.5, 9.8));
    let round = CornerRadius::same((2.5 * k).round() as u8);
    p.rect_filled(plate, round, red);
    p.rect_stroke(plate, round, Stroke::new(1.0 * k, gold), StrokeKind::Inside);
    p.text(v(0.0, 4.3), Align2::CENTER_CENTER, "MVP", semi(9.0 * k), lift(Color32::from_rgb(255, 238, 170)));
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
    /// The MVP sign among the buttons at the top: opens the MVP page. Its dot: an MVP is due
    /// within five minutes (the timer on).
    pub(super) fn mvp_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
        let now = chrono::Local::now().timestamp();
        let soon = mvp::enabled() && mvp::book().timers.mvps.values().any(|t| t.due.is_some_and(|d| d >= now && d - now <= mvp::REMIND_BEFORE));
        let tip = tr!("MVP-Timer: was das Spiel über MVPs ansagt und wann sie wieder erscheinen");
        Self::page_button(ui, active, soon, false, tip, |p, c, lit, _| paint_mvp(p, c + Vec2::new(0.0, 0.5), 1.08, lit))
    }

    /// The MVP page, top down: the switches, the timers, the mini bosses, the lines read lately.
    /// The timers come right under the switches, within the first screen: from 1.3.312 to 1.3.318
    /// the mini boss card stood between them, and a player who does not scroll found the timers
    /// gone ("mit den Bossen geht seit dem vorletzten Update nichts mehr", 28.11.2026).
    pub(super) fn mvp_view(&mut self, ui: &mut egui::Ui) {
        let now = chrono::Local::now().timestamp();
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                paint_mvp(ui.painter(), r.center(), 0.95, false);
                ui.label(RichText::new(tr!("MVP-Timer")).font(semi(14.5)).color(TEXT));
            });
            ui.add_space(8.0);
            // The timer itself, the messages and the reminders: a switch each.
            let on = mvp::enabled();
            if Self::switch_row(ui, on, tr!("MVP-Timer: Ansagen und Boss-Alarm im Chat lesen")) {
                mvp::set_enabled(!on);
                let _ = grindwatch::config::save_mvp_timer(&grindwatch::config::config_path(), !on);
            }
            ui.add_space(4.0);
            let (msg, remind, channel) = {
                let s = self.notifier.state();
                (s.cfg.mvp_msg, s.cfg.mvp_remind, s.cfg.any_channel())
            };
            if Self::switch_row(ui, msg, tr!("Nachricht per Telegram oder WhatsApp bei jeder Ansage")) {
                self.notifier.state().cfg.mvp_msg = !msg;
                self.notifier.send(Cmd::Save);
            }
            ui.add_space(4.0);
            if Self::switch_row(ui, remind, tr!("Erinnerung per Telegram oder WhatsApp 5 Minuten bevor ein MVP erscheint")) {
                self.notifier.state().cfg.mvp_remind = !remind;
                self.notifier.send(Cmd::Save);
            }
            if (msg || remind) && !channel {
                ui.add_space(4.0);
                note(ui, tr!("Telegram oder WhatsApp ist noch nicht eingerichtet: oben beim Papierflieger oder der grünen Sprechblase."), 12.0, WARN);
            }
            if !on {
                ui.add_space(4.0);
                note(ui, tr!("Der MVP-Timer ist aus: der Tracker liest keine Ansagen, die Timer bleiben stehen, wie sie waren."), 12.0, WARN);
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
            note(
                ui,
                tr!("Der Tracker liest den Chat aller Clients mit. Sagt das Spiel ein MVP an (erschienen oder besiegt) oder nennt der Boss-Alarm eines Boss-Detektors die Zeit bis zum Erscheinen, steht es hier mit seinem Timer. Die Zeit bis zum nächsten Erscheinen kennt der Tracker, sobald der Boss-Alarm sie sagt, oder sobald er nach einer Ansage „besiegt“ das nächste „erschienen“ gelesen hat: dann rechnet er mit der kürzesten Zeit, die er dazwischen gesehen hat."),
                12.0,
                MUTED,
            );
            ui.add_space(4.0);
            note(ui, &trf!("MVPs des Spiels: {}", mvp::MVPS.join(", ")), 11.0, MUTED);
        });
        drop(book);
        ui.add_space(10.0);
        // The mini bosses: one switch for all characters, a sound when one of them meets one.
        card(ui, |ui| {
            ui.label(RichText::new(tr!("Minibosse")).font(semi(13.5)).color(TEXT));
            ui.add_space(6.0);
            Self::boss_marks(ui);
            ui.add_space(8.0);
            let on = miniboss::sound_on();
            if Self::switch_row(ui, on, tr!("Signalton, sobald bei einem deiner Chars ein Miniboss auftaucht (für alle Chars)")) {
                miniboss::set_sound(!on);
                let _ = grindwatch::config::save_miniboss_sound(&grindwatch::config::config_path(), !on);
                // Turned on: how it sounds.
                if !on {
                    grindwatch::sound::preview(grindwatch::sound::Sound::Miniboss);
                }
            }
            ui.add_space(4.0);
            // The message per Telegram or WhatsApp, its own switch (off unless turned on).
            let (msg, card_msg, channel) = {
                let s = self.notifier.state();
                (s.cfg.miniboss_msg, s.cfg.miniboss_card_msg, s.cfg.any_channel())
            };
            if Self::switch_row(ui, msg, tr!("Nachricht per Telegram oder WhatsApp, sobald bei einem deiner Chars ein Miniboss auftaucht (für alle Chars)")) {
                self.notifier.state().cfg.miniboss_msg = !msg;
                self.notifier.send(Cmd::Save);
            }
            ui.add_space(4.0);
            // A mini boss's card found: its own message, also with the card messages off.
            if Self::switch_row(ui, card_msg, tr!("Nachricht per Telegram oder WhatsApp, sobald einer deiner Chars eine Miniboss-Karte findet (auch wenn die Karten-Nachrichten aus sind)")) {
                self.notifier.state().cfg.miniboss_card_msg = !card_msg;
                self.notifier.send(Cmd::Save);
            }
            if (msg || card_msg) && !channel {
                ui.add_space(4.0);
                note(ui, tr!("Telegram oder WhatsApp ist noch nicht eingerichtet: oben beim Papierflieger oder der grünen Sprechblase."), 12.0, WARN);
            }
            ui.add_space(4.0);
            note(
                ui,
                tr!("Der Tracker erkennt einen Miniboss im Kampflog: sobald er einen deiner Chars angreift oder der Char ihn (der Autohunt greift ihn an, sobald er im Bild ist). Dann kommt der Ton oder die Nachricht (je nachdem, was an ist), und oben im Tracker steht, welcher Char an welchem Miniboss ist und auf welcher Map. Eine Nachricht kommt höchstens alle 10 Minuten je Char und Miniboss. Dafür müssen im Spiel die Kampfmeldungen über Schaden an sein."),
                12.0,
                MUTED,
            );
            ui.add_space(6.0);
            if ui.button(RichText::new(tr!("Ton anhören")).font(semi(12.0)).color(TEXT)).clicked() {
                grindwatch::sound::preview(grindwatch::sound::Sound::Miniboss);
            }
            ui.add_space(6.0);
            note(ui, &trf!("Minibosse: {}", miniboss::MINIBOSSES.join(", ")), 11.0, MUTED);
            note(ui, &trf!("Miniboss-Karten: {}", miniboss::CARDS.iter().map(|(_, card)| *card).collect::<Vec<_>>().join(", ")), 11.0, MUTED);
        });
        ui.add_space(10.0);
        let book = mvp::book();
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

impl App {
    /// The mini bosses left alive (see `grindwatch::bossmarks`), newest first: where, how long
    /// ago, which character got away; the game's /navi command to copy, and a cross that takes
    /// the mark away.
    fn boss_marks(ui: &mut egui::Ui) {
        let marks: Vec<bossmarks::Mark> = bossmarks::book().marks.iter().rev().cloned().collect();
        let now = chrono::Local::now().timestamp();
        ui.label(RichText::new(tr!("Markiert (zurückgelassen)")).font(semi(12.5)).color(TEXT));
        ui.add_space(2.0);
        // The ring on the game's minimap (see `super::overlay`), on unless turned off.
        let on = bossmarks::overlay_on();
        if Self::switch_row(ui, on, tr!("Markierung auch auf der Minikarte im Spiel zeigen (ein kleines Fenster über der Minikarte, jeder Klick geht durch zum Spiel)")) {
            bossmarks::set_overlay(!on);
            let _ = grindwatch::config::save_miniboss_overlay(&grindwatch::config::config_path(), !on);
        }
        ui.add_space(4.0);
        if marks.is_empty() {
            note(ui, tr!("Noch keiner."), 12.0, MUTED);
        }
        for m in &marks {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 14.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 3.0, WARN);
                ui.label(RichText::new(&m.boss).font(semi(12.0)).color(WARN));
                ui.label(RichText::new(trf!("{} bei {}, {} · vor {} · {}, {}", m.map, m.x, m.y, m.ago(now), m.char, m.away.word())).font(reg(12.0)).color(TEXT)).on_hover_text(bossmarks::tip(m, None));
                if ui.small_button(RichText::new("×").font(semi(12.0)).color(MUTED)).on_hover_text(tr!("Markierung entfernen")).clicked() {
                    bossmarks::book().remove(&m.boss, &m.map);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.add_space(14.0);
                super::navi_picker(ui, m, &m.char, 11.5);
            });
        }
        ui.add_space(2.0);
        note(
            ui,
            tr!("Fliegt ein Char kurz nach einem Treffer mit einem Miniboss weg (Fliegenflügel, Teleport), verlässt er die Map oder stirbt er dort, merkt sich der Tracker die Stelle, an der er mit ihm gekämpft hat. Sie steht hier und unter der Karte jedes Chars auf dieser Map, und auf der Minikarte im Spiel zeigt ein goldener Ring die Stelle, bis einer deiner Chars den Miniboss wieder trifft. Ist ein Char 8 Sekunden lang in der Nähe der Stelle, ohne ihn zu treffen, war er wohl nicht mehr da: dann verschwindet die Markierung von selbst. Ein Klick auf den /navi-Befehl kopiert ihn: im Spiel in die Chatzeile einfügen (Strg+V) und Enter drücken, dann zeigt die Navigation des Spiels den Weg. Die meisten Maps laufen auf Kanälen (a, b, c, d, y, z): den Buchstaben deines Kanals anklicken, „ohne“ für die Original-Map. Hat der Char nach dem letzten Treffer etwas aufgehoben, war der Miniboss wohl tot: dann keine Markierung. Ob ein anderer Spieler ihn inzwischen getötet hat, weiß der Tracker nicht."),
            12.0,
            MUTED,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mini boss left behind (see `grindwatch::bossmarks`), as the MVP page lists it and as the
    /// card of a character on its map shows it (`GRINDWATCH_UI_SHOT=<file.png>` gives
    /// `<file>.bossmarks.png`): every part drawn, nothing cut off in the 520 px window.
    #[test]
    fn a_mini_boss_left_behind_shows_on_the_page_and_the_card() {
        let now = chrono::Local::now().timestamp();
        let m = bossmarks::Mark { boss: "Extra Joker".into(), map: "Clock Tower B4F".into(), x: 243, y: 192, char: "Fiese_Hexe".into(), away: bossmarks::Away::Teleport, at: now - 720, side: Some(300.0) };
        bossmarks::book().marks.push(m.clone());
        let img = super::super::market_ui::draw_offscreen(470.0, 3, |ui| {
            App::boss_marks(ui);
            ui.add_space(12.0);
            super::super::boss_mark_line(ui, &m, "Fiese_Hexe", now);
        });
        bossmarks::book().marks.retain(|o| o != &m);
        if let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") {
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("bossmarks.png"), &img).unwrap();
        }
        let warm = (0..img.h).flat_map(|y| (0..img.w).map(move |x| (x, y))).filter(|&(x, y)| {
            let i = ((y * img.w + x) * 4) as usize;
            img.data[i] > 200 && img.data[i + 1] > 150 && img.data[i + 2] < 130
        });
        assert!(warm.count() > 200, "the mini boss's name and the card line in the warning colour");
    }

    /// The MVP sign (the user, 22.11.2026: "ein MVP-Symbol, wo auch MVP drin steht"), drawn large
    /// and as big as at the top (`GRINDWATCH_UI_SHOT=<file.png>` gives `<file>.mvp.png`): a red plate
    /// with light letters in it under a golden crown.
    #[test]
    fn the_mvp_sign_says_mvp() {
        let img = super::super::market_ui::draw_offscreen(200.0, 3, |ui| {
            ui.horizontal(|ui| {
                let (big, _) = ui.allocate_exact_size(Vec2::new(120.0, 110.0), Sense::hover());
                paint_mvp(ui.painter(), big.center(), 4.5, false);
                let (top, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::hover());
                paint_mvp(ui.painter(), top.center() + Vec2::new(0.0, 0.5), 1.08, false);
            });
        });
        if let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") {
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("mvp.png"), &img).unwrap();
        }
        let px = |x: u32, y: u32| {
            let i = ((y * img.w + x) * 4) as usize;
            [img.data[i], img.data[i + 1], img.data[i + 2]]
        };
        let count = |f: &dyn Fn([u8; 3]) -> bool| (0..img.h.min(120)).flat_map(|y| (0..120.min(img.w)).map(move |x| (x, y))).filter(|&(x, y)| f(px(x, y))).count();
        let red = count(&|p| p[0] > 150 && p[1] < 60 && p[2] < 80);
        let gold = count(&|p| p[0] > 220 && p[1] > 170 && p[2] < 120);
        let letters = count(&|p| p[0] > 230 && p[1] > 210 && p[2] > 140);
        assert!(red > 2000, "the plate: {red} red pixels");
        assert!(gold > 300, "the crown and the rim: {gold} gold pixels");
        assert!(letters > 150, "the letters: {letters} light pixels");
    }
}
