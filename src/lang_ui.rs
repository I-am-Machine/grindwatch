//! The language choice at the top right: the tracker's texts in German, English, French or
//! Spanish, or in the language of Windows (see `grindwatch::i18n`).

use super::{reg, App};
use eframe::egui::{self, RichText};
use grindwatch::i18n::{self, Lang};
use grindwatch::tr;

pub(super) struct LangUi {
    /// The setting as saved: a language code or "auto".
    setting: String,
    /// The language "auto" stands for on this PC.
    system: Lang,
}

impl LangUi {
    pub(super) fn new() -> Self {
        let setting = grindwatch::config::AppConfig::load(&grindwatch::config::config_path()).ui_language;
        Self { setting, system: i18n::system_lang() }
    }
}

impl App {
    /// The small "🌐 DE" choice in the header. A new choice holds at once for the window and
    /// from the next look on for the texts the engine makes; it is saved in `config.json`.
    pub(super) fn language_choice(&mut self, ui: &mut egui::Ui) {
        let mut setting = self.lang.setting.clone();
        let auto = format!("{} ({})", tr!("Automatisch"), self.lang.system.name());
        egui::ComboBox::from_id_salt("ui_language")
            .selected_text(RichText::new(format!("🌐 {}", i18n::lang().code().to_uppercase())).font(reg(12.5)))
            .width(62.0)
            .show_ui(ui, |ui| {
                ui.set_min_width(150.0);
                ui.selectable_value(&mut setting, "auto".to_string(), auto);
                for l in Lang::ALL {
                    ui.selectable_value(&mut setting, l.code().to_string(), l.name());
                }
            })
            .response
            // In all four languages: whoever cannot read the current one still finds the choice.
            .on_hover_text("Sprache · Language · Langue · Idioma");
        if setting != self.lang.setting {
            i18n::set_lang(i18n::resolve(&setting));
            let _ = grindwatch::config::save_ui_language(&grindwatch::config::config_path(), &setting);
            self.lang.setting = setting;
            ui.ctx().request_repaint();
        }
    }
}
