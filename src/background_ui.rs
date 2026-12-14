//! The "×" of the window hides it instead of ending the tracker (players asked for it): measuring,
//! the market and the messages go on, and the icon in the notification area
//! (`grindwatch::win::tray`) brings the window back or ends the tracker ("Beenden"). An update
//! or the uninstall still ends it: this window's update says so itself (`UpdateUi::closing`),
//! another program (a newer exe, the uninstall) sets the quit event first.

use super::App;
use crate::platform;
use eframe::egui;
use grindwatch::tr;

/// The note when the window goes behind its icon, in the player's language.
fn note_title() -> &'static str {
    tr!("Grindwatch läuft im Hintergrund weiter")
}

fn note() -> &'static str {
    tr!("Messung, Markt und Benachrichtigungen laufen weiter. Ein Klick auf das Symbol unten rechts öffnet das Fenster wieder, Rechtsklick und „Beenden“ schließt den Tracker.")
}

/// The German texts of `note_title` and `note`, for the tests.
#[cfg(test)]
const NOTE_TITLE: &str = "Grindwatch läuft im Hintergrund weiter";
#[cfg(test)]
const NOTE: &str = "Messung, Markt und Benachrichtigungen laufen weiter. Ein Klick auf das Symbol unten rechts öffnet das Fenster wieder, Rechtsklick und „Beenden“ schließt den Tracker.";

#[derive(Default)]
pub(super) struct Background {
    /// The icon was started.
    started: bool,
    /// The note that the tracker goes on was shown once in this run.
    told: bool,
    /// Shown again: to the front with the next frame, once the window is there.
    raise: bool,
    /// "Beenden" at the icon: the next close ends the tracker.
    quitting: bool,
}

/// Whether closing the window ends the tracker: when "Beenden" was chosen at the icon, the
/// update of this window closes it, another program asked it to end, or there is no icon to
/// bring a hidden window back with (Explorer not running, other systems).
fn ends(quitting: bool, update_closing: bool, asked_from_outside: bool, icon_shown: bool) -> bool {
    quitting || update_closing || asked_from_outside || !icon_shown
}

impl App {
    /// From `App::logic`, so also while the window is hidden.
    pub(super) fn background_logic(&mut self, ctx: &egui::Context) {
        if !self.background.started {
            self.background.started = true;
            let c = ctx.clone();
            platform::tray_start(move || c.request_repaint());
            let c = ctx.clone();
            grindwatch::pricealarm::start(&grindwatch::config::data_dir(), move || c.request_repaint_of(egui::ViewportId::ROOT));
        }
        if platform::tray_take_quit() {
            self.background.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if platform::tray_take_show() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            self.background.raise = true;
            ctx.request_repaint();
        } else if std::mem::take(&mut self.background.raise) {
            platform::bring_to_front();
        }
        if ctx.input(|i| i.viewport().close_requested()) && !ends(self.background.quitting, self.update.closing(), platform::quit_asked(), platform::tray_shown()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            if !std::mem::replace(&mut self.background.told, true) {
                platform::tray_balloon(note_title(), note());
            }
        }
    }

    /// Warnings while the window is hidden: without a taskbar button to blink, the icon tells
    /// them (with "Taskleiste blinken" on, as the blinking).
    pub(super) fn background_alert(&self, flash: bool, alerts: &[String]) {
        if flash && platform::window_hidden() {
            platform::tray_balloon("Grindwatch", &alerts.join("\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_players_close_hides() {
        // The "×" (or Alt+F4) with the icon there: hidden, the tracker goes on.
        assert!(!ends(false, false, false, true));
        // "Beenden" at the icon, an update of this window, an update or uninstall from outside.
        assert!(ends(true, false, false, true));
        assert!(ends(false, true, false, true));
        assert!(ends(false, false, true, true));
        // No icon to come back with: closing ends it as before.
        assert!(ends(false, false, false, false));
    }

    #[test]
    fn the_note_fits_the_notification() {
        // The fields of the notification area: 64 and 256 UTF-16 units with the closing 0.
        assert!(NOTE_TITLE.encode_utf16().count() < 64);
        assert!(NOTE.encode_utf16().count() < 256);
    }

    #[test]
    fn the_note_fits_the_notification_in_every_language() {
        use grindwatch::i18n::{tr_in, Lang};
        // The constants are the texts of `note_title` and `note`: they have translations.
        assert!(tr_in(Lang::En, NOTE_TITLE) != NOTE_TITLE && tr_in(Lang::En, NOTE) != NOTE);
        for l in Lang::ALL {
            let (title, text) = (tr_in(l, NOTE_TITLE), tr_in(l, NOTE));
            assert!(title.encode_utf16().count() < 64, "{title}");
            assert!(text.encode_utf16().count() < 256, "{text}");
        }
    }
}
