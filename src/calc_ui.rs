//! The Landgris RO Calculator in the tracker's window: the card on a character's page, its
//! setting (keep the calculator above the game) and `App::open_calculator` for other places
//! such as the overlay. The calculator itself is a browser window of its own (see `grindwatch::calc`).

use super::{reg, semi, App, BAD, MUTED, SURFACE, TEXT, WARN};
use crate::engine::CharView;
use eframe::egui::{self, RichText};
use grindwatch::calc;
use grindwatch::telegram::Cmd;
use grindwatch::{tr, trf};

fn ago(secs: i64) -> String {
    match secs {
        s if s < 90 => tr!("eben gelesen").into(),
        s if s < 5400 => trf!("gelesen vor {} Min.", (s + 30) / 60),
        s if s < 129_600 => trf!("gelesen vor {} Std.", (s + 1800) / 3600),
        s => trf!("gelesen vor {} Tagen", (s + 43_200) / 86_400),
    }
}

/// Ends `s` with a full stop, unless an abbreviation ("Min.") already does.
fn sentence(s: String) -> String {
    if s.ends_with('.') {
        s
    } else {
        s + "."
    }
}

/// What the tracker has for the calculator, line by line, and whether something is missing
/// (the line then says what to open in the game).
fn known_lines(name: &str) -> Vec<(String, bool)> {
    let d = calc::char_data(name).unwrap_or_default();
    let now = chrono::Local::now().timestamp();
    let equip = match (&d.equip, d.equip_at) {
        (Some(items), Some(at)) => (sentence(trf!("Ausrüstung: {} Teile, {}", items.len(), ago(now - at))), false),
        _ => (tr!("Ausrüstung: im Spiel einmal Alt+Q öffnen.").to_string(), true),
    };
    let job = d.job_level.map_or(String::new(), |j| format!(" Job Lv {}.", j));
    let stats = match d.stats_at {
        Some(at) => (sentence(trf!("Stats: {}", ago(now - at))) + &job, false),
        None => (trf!("Stats: im Spiel einmal das Statusfenster öffnen (Alt+A).{}", job), true),
    };
    vec![equip, stats]
}

impl App {
    /// Opens the Landgris calculator for the character of client window `char_id`, or brings it
    /// to the front with that character.
    pub fn open_calculator(&mut self, char_id: isize) {
        let name = self.shared.lock().unwrap().views.iter().find(|v| v.id == char_id).map(|v| v.name.clone());
        if let Some(name) = name.filter(|n| !n.ends_with('…') && !n.trim().is_empty()) {
            let on_top = self.notifier.state().cfg.calc.on_top;
            // Compact and centred over that character's game window (only our own browser
            // window is placed; the game window is only asked where it is).
            let game = crate::platform::client_area(char_id).filter(|a| !a.minimized && a.w > 0 && a.h > 0).map(|a| (a.x, a.y, a.w as i32, a.h as i32));
            calc::open_at(&name, on_top, game);
        }
    }

    /// The calculator's setting and credit line (also for the overlay's settings panel).
    pub(super) fn calc_settings(&mut self, ui: &mut egui::Ui) {
        let mut on_top = self.notifier.state().cfg.calc.on_top;
        if ui
            .checkbox(&mut on_top, RichText::new(tr!("Rechner über dem Spiel halten")).font(reg(13.0)).color(TEXT))
            .on_hover_text(tr!("Das Rechner-Fenster bleibt vor den Spielfenstern. Es ist ein eigenes Fenster, das Spiel bleibt unberührt."))
            .changed()
        {
            self.notifier.state().cfg.calc.on_top = on_top;
            self.notifier.send(Cmd::Save);
            calc::set_on_top(on_top);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(tr!("Landgris RO Calculator von Landgris, GPL-3.0:")).font(reg(11.5)).color(MUTED));
            ui.hyperlink_to(RichText::new(tr!("Quelltext")).font(reg(11.5)), calc::SOURCE_URL);
            ui.hyperlink_to(RichText::new(tr!("Lizenz")).font(reg(11.5)), calc::LICENSE_URL);
        });
    }

    /// The calculator on a character's page.
    pub(super) fn calc_card(&mut self, ui: &mut egui::Ui, c: &CharView) {
        let named = !c.name.ends_with('…') && !c.name.trim().is_empty();
        let st = calc::status();
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("Landgris Rechner")).font(semi(14.0)).color(TEXT));
                let open = ui
                    .add_enabled(named, egui::Button::new(RichText::new(tr!("Im Rechner öffnen")).font(reg(13.0)).color(TEXT)))
                    .on_hover_text(tr!("Öffnet den Landgris RO Calculator in einem eigenen Fenster mit Level, Stats und Ausrüstung dieses Chars. Wunschsets speichert und lädt der Rechner selbst."))
                    .on_disabled_hover_text(tr!("Erst wenn der Name des Chars erkannt ist."));
                if open.clicked() {
                    self.open_calculator(c.id);
                }
            });
            if named {
                for (text, missing) in known_lines(&c.name) {
                    ui.add(egui::Label::new(RichText::new(text).font(reg(12.0)).color(if missing { WARN } else { MUTED })).wrap());
                }
            }
            let mine = st.showing.as_deref() == Some(c.name.as_str());
            if !st.line.is_empty() && (mine || st.problem) {
                ui.add(egui::Label::new(RichText::new(&st.line).font(reg(12.0)).color(if st.problem { BAD } else { MUTED })).wrap());
            }
            ui.add_space(2.0);
            self.calc_settings(ui);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::ago;

    #[test]
    fn ages() {
        assert_eq!(ago(10), "eben gelesen");
        assert_eq!(ago(200), "gelesen vor 3 Min.");
        assert_eq!(ago(7200), "gelesen vor 2 Std.");
        assert_eq!(ago(3 * 86_400), "gelesen vor 3 Tagen");
        assert_eq!(super::sentence(format!("Stats: {}", ago(200))), "Stats: gelesen vor 3 Min.");
        assert_eq!(super::sentence(format!("Stats: {}", ago(20))), "Stats: eben gelesen.");
    }
}
