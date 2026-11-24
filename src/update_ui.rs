//! The update in the window: a button in the header among the others only while a newer version
//! is out (a green arrow with a dot; a click opens the panel), a panel under the header with its
//! release notes and "Jetzt aktualisieren", the version in the footer (a click looks for updates)
//! with the toggle for automatic updates beside it, and after the restart a short note. The work
//! itself (checking, downloading, swapping the exe) is `grindwatch::update` on a thread of its own.

use super::{reg, semi, App, BAD, GOOD, MUTED, SURFACE, TEXT, WARN};
use crate::platform;
use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Pos2, RichText, Sense, Vec2};
use grindwatch::update::{notes_plain, Install, Options, Updater, AFTER_UPDATE};
use grindwatch::{tr, trf};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long "Aktualisiert auf …" shows after the restart.
const NOTE_FOR: Duration = Duration::from_secs(20);
/// How long the footer tells what a check asked for there found.
const FOOTER_NOTE_FOR: Duration = Duration::from_secs(12);
pub(super) struct UpdateUi {
    updater: Updater,
    exe: PathBuf,
    /// The panel under the header is open.
    panel: bool,
    /// Started as the new version after an update: since when.
    updated: Option<Instant>,
    /// Leftovers of an earlier update are being removed.
    cleaning: bool,
    /// The window was asked to close for the new version.
    closing: bool,
    /// When the version in the footer was clicked: what the check found shows for a while.
    asked: Option<Instant>,
    /// "Neue Versionen automatisch installieren" (`AppConfig::auto_install`).
    auto: bool,
    /// This PC runs the market server: its release script installs here, never the tracker.
    server_here: bool,
    log: PathBuf,
    /// The small window with the bank account for donations is open (`donate_footer`).
    donate: bool,
    /// „Spiel-Prio“ (`AppConfig::game_priority`).
    game_prio: bool,
}

/// The bank account for donations, shown by "Spenden" in the footer (`donate_footer`): the
/// operator's account as the user gave it on 3.11.2026 (check digits verified).
const DONATE_HOLDER: &str = "Benito Exner";
const DONATE_IBAN: &str = "DE87 1001 1001 2914 0618 69";
const DONATE_PURPOSE: &str = "Grindwatch";
/// Donations by card, opened in the browser (`card_link` adds the UI language): the operator's
/// route on the Cortension API (Infrastructure repo, terraform/aws/grindwatch_donate.tf, since
/// 11.11.2026). It answers with a Stripe Checkout page where the giver picks the amount (5 €
/// suggested, 1–1000 €; card, Apple Pay, Google Pay, whatever the Stripe account allows). Nothing
/// is paid inside the tracker and no key of the account is in it. Empty: no card button. Without
/// an IBAN and without a link there is no "Spenden" at all.
const DONATE_CARD_URL: &str = "https://rp53q0js28.execute-api.eu-central-1.amazonaws.com/prod/grindwatch-spende";
/// The heart of the "Spenden" button.
const DONATE_PINK: Color32 = Color32::from_rgb(240, 98, 132);

impl UpdateUi {
    pub(super) fn new(ctx: &egui::Context) -> Self {
        let mut opts = Options::for_this_exe();
        // Every change reaches `App::logic` at once, also while the window is minimized.
        let c = ctx.clone();
        opts.wake = Some(Arc::new(move || c.request_repaint()));
        // What the update did and where it failed, for a player's report.
        let log = grindwatch::config::data_dir().join("update-verlauf.txt");
        opts.log = Some(log.clone());
        let exe = opts.exe.clone();
        let after = std::env::args().any(|a| a == AFTER_UPDATE);
        let updater = Updater::spawn(opts);
        // The market thread passes on the version its server names (`update::hint`).
        updater.take_hints();
        let cfg = grindwatch::config::AppConfig::load(&grindwatch::config::config_path());
        UpdateUi {
            updater,
            exe,
            panel: false,
            updated: after.then(Instant::now),
            cleaning: false,
            closing: false,
            asked: None,
            auto: cfg.auto_install,
            server_here: cfg.market.server_on,
            log,
            donate: false,
            game_prio: cfg.game_priority,
        }
    }
}

#[cfg(test)]
impl UpdateUi {
    /// For pictures of the window: no checks, no notes.
    pub(super) fn offline() -> Self {
        let mut opts = Options::for_this_exe();
        opts.url = None;
        let exe = opts.exe.clone();
        UpdateUi {
            updater: Updater::spawn(opts),
            exe,
            panel: false,
            updated: None,
            cleaning: false,
            closing: false,
            asked: None,
            auto: false,
            server_here: false,
            log: PathBuf::new(),
            donate: false,
            game_prio: false,
        }
    }
}

/// Bytes as megabytes with the decimal mark of the language.
fn mb(bytes: u64) -> String {
    grindwatch::i18n::decimal(&format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)))
}

impl UpdateUi {
    /// The window was asked to close for the new version: that close ends the tracker.
    pub(super) fn closing(&self) -> bool {
        self.closing
    }
}

impl App {
    /// From `App::logic`, so also while the window is minimized or covered: leftovers of an
    /// update, and closing once the new version runs.
    pub(super) fn update_logic(&mut self, ctx: &egui::Context) {
        if !self.update.cleaning {
            self.update.cleaning = true;
            // This version runs, so the old exe can go once its process has ended (it closes
            // when this one starts, see main.rs).
            grindwatch::update::spawn_clean_up(self.update.exe.clone(), Duration::from_secs(10));
        }
        if self.update.updater.state().close_now && !self.update.closing {
            // The same way as closing the window by hand.
            self.update.closing = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // What the update line tells the market server: this installation and the switch.
        if let Some(install) = grindwatch::market::install_id() {
            self.update.updater.set_report(&install, self.update.auto && !self.update.server_here);
        }
        // Automatic updates (the switch, or the operator asks for the update, `update::WANTED_FILE`):
        // only while no store, no Shop Search and no store row waiting for its map would be lost
        // with the restart.
        if self.update_by_itself() {
            let quiet = !self.shared.lock().unwrap().market_busy;
            if self.update.updater.auto(quiet) {
                let version = self.update.updater.state().available.as_ref().map(|r| r.version.to_string()).unwrap_or_default();
                let why = if self.update.auto { "automatisch" } else { "vom Betreiber angefordert" };
                grindwatch::update::note(Some(&self.update.log), &format!("{why}: Version {} wird installiert (auf dem Server-PC getestet, kein Laden offen)", version));
                // The player sees what happens.
                self.update.panel = true;
            } else if self.update.updater.state().available.is_some() {
                // Looked at again by itself, also with the window minimized and nothing else
                // asking for a frame.
                ctx.request_repaint_after(Duration::from_secs(20));
            }
        }
    }

    /// Whether the tested version goes in by itself: automatic updates are on, or the operator
    /// asks this installation for the update (`update::State::wanted`, also with the switch off).
    /// Never on the PC with the market server, where the release script installs.
    fn update_by_itself(&self) -> bool {
        (self.update.auto || self.update.updater.state().wanted) && !self.update.server_here
    }

    /// The toggle for automatic updates beside the version in the footer. On the PC with the
    /// market server it stays off: there the release script installs.
    fn auto_toggle(&mut self, ui: &mut egui::Ui) {
        let tip = if self.update.server_here {
            tr!("Dieser PC ist der Marktserver: neue Versionen installiert hier das Release, nicht der Tracker.")
        } else {
            tr!("Neue Versionen automatisch installieren: sofort, sobald eine Version auf dem PC des Marktservers 1 Minute ohne Hänger und ohne Programmfehler gelaufen ist, und nie, während ein Laden oder die Shop-Suche offen ist.")
        };
        let mut on = self.update.auto && !self.update.server_here;
        let toggle = egui::Checkbox::new(&mut on, RichText::new(tr!("Auto-Update")).font(reg(11.5)).color(MUTED));
        if ui.add_enabled(!self.update.server_here, toggle).on_hover_text(tip).on_disabled_hover_text(tip).changed() {
            self.update.auto = on;
            let _ = grindwatch::config::save_auto_install(&grindwatch::config::config_path(), on);
            grindwatch::update::note(Some(&self.update.log), if on { "automatische Updates an" } else { "automatische Updates aus" });
        }
    }

    /// „Spiel-Prio“ in the footer: every Ragnarok client at high priority (see
    /// `grindwatch::win::gameprio`). Turning it on sets up the helper with administrator rights
    /// the first time (Windows asks); refused or failed, the switch goes off again and what went
    /// wrong shows beside it.
    fn game_prio_toggle(&mut self, ui: &mut egui::Ui) {
        let (problem, busy, turned_off) = platform::game_priority_state();
        if turned_off {
            self.update.game_prio = false;
        }
        let tip = tr!("Alle Ragnarok-Clients laufen mit hoher Priorität, auch die im Hintergrund, die sich sonst selbst auf Leerlauf stellen. Ragnarok läuft als Administrator, darum ändert das ein kleiner Helfer mit Administratorrechten: Beim ersten Einschalten fragt Windows einmal, danach startet er bei jeder Anmeldung von selbst.");
        let mut on = self.update.game_prio;
        let toggle = egui::Checkbox::new(&mut on, RichText::new(tr!("Spiel-Prio")).font(reg(11.5)).color(MUTED));
        if ui.add_enabled(!busy, toggle).on_hover_text(tip).on_disabled_hover_text(tip).changed() {
            self.update.game_prio = on;
            let _ = grindwatch::config::save_game_priority(&grindwatch::config::config_path(), on);
            if on {
                platform::game_priority_on(true);
            }
        }
        if busy {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        } else if let Some(problem) = problem {
            ui.label(RichText::new(tr!("Spiel-Prio fehlt")).font(reg(11.5)).color(WARN)).on_hover_text(problem);
        }
    }

    /// With automatic updates on (or asked by the operator): when the one on offer comes by itself.
    fn auto_when(&mut self, ui: &mut egui::Ui, install: &Install) {
        if !self.update_by_itself() || *install != Install::Idle {
            return;
        }
        let tested = {
            let s = self.update.updater.state();
            grindwatch::update::auto_due(s.available.as_ref().map(|r| &r.version), s.tested.as_ref())
        };
        let busy = self.shared.lock().unwrap().market_busy;
        let text = match () {
            _ if busy => tr!("Kommt von selbst, sobald kein Laden und keine Shop-Suche mehr offen ist."),
            _ if tested => tr!("Kommt gleich von selbst."),
            _ => tr!("Kommt von selbst, sobald sie auf dem Server-PC 1 Minute ohne Hänger und ohne Programmfehler gelaufen ist, oder gleich mit dem Knopf."),
        };
        ui.label(RichText::new(text).font(reg(12.0)).color(MUTED));
        ui.ctx().request_repaint_after(Duration::from_secs(5));
    }

    /// The header button among the others, 28 x 28 like them, only while a newer version is
    /// out: a green arrow pointing up with a dot, a click opens the panel with what is new. With
    /// no newer version there is no button at all (the player never asked for one; looking for
    /// updates is the version in the footer, see [`Self::update_footer`]).
    pub(super) fn update_button(&mut self, ui: &mut egui::Ui) {
        let available = self.update.updater.state().available.as_ref().map(|r| r.version.to_string());
        let Some(version) = available else { return };
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        let active = self.update.panel;
        if resp.hovered() || active {
            p.rect_filled(r, CornerRadius::same(7), if active { super::LINE } else { SURFACE });
        }
        // An arrow pointing up, over a tray, and the dot.
        let c = r.center() + Vec2::new(0.0, -1.0);
        let stroke = egui::Stroke::new(1.8, GOOD);
        p.line_segment([Pos2::new(c.x, c.y + 5.0), Pos2::new(c.x, c.y - 6.0)], stroke);
        p.line_segment([Pos2::new(c.x - 4.5, c.y - 1.5), Pos2::new(c.x, c.y - 6.0)], stroke);
        p.line_segment([Pos2::new(c.x + 4.5, c.y - 1.5), Pos2::new(c.x, c.y - 6.0)], stroke);
        p.line_segment([Pos2::new(c.x - 6.5, c.y + 8.0), Pos2::new(c.x + 6.5, c.y + 8.0)], egui::Stroke::new(1.5, GOOD.gamma_multiply(0.7)));
        p.circle_filled(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, GOOD);
        p.circle_stroke(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, egui::Stroke::new(1.5, super::BG));
        let tip = trf!("Version {} ist da. Klicken für die Neuerungen.", version);
        if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.update.panel = !self.update.panel;
        }
    }

    /// "Später" (also Escape): the panel closes, and a failed install is not tried again by
    /// itself; the player decides when.
    fn update_later(&mut self) {
        self.update.panel = false;
        self.update.updater.cancel_retry();
    }

    /// The panel under the header: what is new, "Jetzt aktualisieren", then the progress or
    /// what went wrong (and when it is tried again by itself).
    pub(super) fn update_panel(&mut self, ui: &mut egui::Ui) {
        if self.update.panel && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.update_later();
        }
        if !self.update.panel {
            return;
        }
        let (rel, install, current, retry_at, gave_up) = {
            let s = self.update.updater.state();
            (s.available.clone(), s.install.clone(), s.current.clone(), s.retry_at, s.gave_up.is_some())
        };
        let Some(rel) = rel else {
            self.update.panel = false;
            return;
        };
        ui.add_space(6.0);
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(trf!("Version {} ist da", rel.version)).font(semi(15.0)).color(TEXT));
                if !matches!(install, Install::Download { .. } | Install::Start) {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new(tr!("Später")).font(reg(12.5)).color(MUTED)).frame(false)).clicked() {
                            self.update_later();
                        }
                    });
                }
            });
            ui.add(egui::Label::new(RichText::new(trf!("Du hast {}. Einstellungen, Preise und Protokolle bleiben erhalten.", current)).font(reg(12.5)).color(MUTED)).wrap());
            release_notes(ui, &rel.body);
            ui.add_space(8.0);
            match &install {
                Install::Idle => {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(RichText::new(tr!("Jetzt aktualisieren")).font(semi(13.0)).color(GOOD)).clicked() {
                            self.update.updater.install();
                        }
                        ui.label(RichText::new(tr!("Der Tracker startet danach neu.")).font(reg(12.0)).color(MUTED));
                    });
                    self.auto_when(ui, &install);
                }
                Install::Download { done, total } => {
                    let part = if *total > 0 { (*done as f32 / *total as f32).clamp(0.0, 1.0) } else { 0.0 };
                    ui.add(egui::ProgressBar::new(part).desired_height(6.0).fill(GOOD).corner_radius(3));
                    let text = if *total > 0 && done >= total { tr!("Prüfe die Datei …").to_string() } else if *total > 0 { trf!("Lade herunter: {} von {}", mb(*done), mb(*total)) } else { tr!("Lade herunter …").to_string() };
                    ui.label(RichText::new(text).font(reg(12.0)).color(MUTED));
                }
                Install::Start => {
                    ui.label(RichText::new(tr!("Starte die neue Version …")).font(reg(12.5)).color(TEXT));
                }
                Install::Failed(e) => {
                    Self::notice(ui, tr!("Das Update hat nicht geklappt"), &e.german(), BAD);
                    if let Some(at) = retry_at {
                        let left = at.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64;
                        let text = if left <= 1 { tr!("Neuer Versuch gleich …").to_string() } else { trf!("Neuer Versuch in {} s, oder gleich mit dem Knopf.", left) };
                        ui.label(RichText::new(text).font(reg(12.0)).color(MUTED));
                        ui.ctx().request_repaint_after(Duration::from_secs(1));
                    } else if gave_up && self.update_by_itself() {
                        ui.label(RichText::new(tr!("Kommt von selbst, sobald der Update-Server wieder antwortet, oder gleich mit dem Knopf.")).font(reg(12.0)).color(MUTED));
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(RichText::new(tr!("Noch mal versuchen")).font(reg(12.5))).clicked() {
                            self.update.updater.install();
                        }
                        if ui.button(RichText::new(tr!("Von Hand herunterladen")).font(reg(12.5))).on_hover_text(rel.page.as_str()).clicked() {
                            platform::open(&rel.page);
                        }
                    });
                }
            }
        });
    }

    /// "Aktualisiert auf 1.2.0", for a while after the restart.
    pub(super) fn update_note(&mut self, ui: &mut egui::Ui) {
        let Some(since) = self.update.updated else { return };
        if since.elapsed() > NOTE_FOR {
            self.update.updated = None;
            return;
        }
        ui.add_space(8.0);
        let shown = egui::Frame::NONE.fill(Color32::from_rgba_unmultiplied(108, 212, 154, 38)).corner_radius(8).inner_margin(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(trf!("Aktualisiert auf {}", env!("CARGO_PKG_VERSION"))).font(semi(13.0)).color(GOOD));
        });
        if shown.response.interact(Sense::click()).clicked() {
            self.update.updated = None;
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    /// In the footer, right: the version, and a click looks for updates. What the check found
    /// shows beside it for a while ("aktuell", or a problem), a newer version as the button in
    /// the header.
    pub(super) fn update_footer(&mut self, ui: &mut egui::Ui) {
        // Right in the corner, first in this right-to-left row: never cut off by the status text.
        self.donate_footer(ui);
        let (checking, checked, available) = {
            let s = self.update.updater.state();
            (s.checking, s.checked.clone(), s.available.is_some())
        };
        let asked_lately = self.update.asked.is_some_and(|t| t.elapsed() < FOOTER_NOTE_FOR);
        let (text, color) = match (checking, available, &checked) {
            (true, _, _) => (tr!("sucht …").to_string(), MUTED),
            (_, false, Some((_, Ok(())))) if asked_lately => (tr!("aktuell").to_string(), GOOD),
            (_, false, Some((_, Err(_)))) if asked_lately => (tr!("Update-Server nicht erreichbar").to_string(), WARN),
            _ => (String::new(), MUTED),
        };
        let version = ui.add(egui::Label::new(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).font(reg(11.5)).color(MUTED)).sense(egui::Sense::click()));
        let tip = match &checked {
            Some((at, Ok(()))) => trf!("Klicken: nach Updates suchen (zuletzt {} Uhr)", at.format("%H:%M")),
            Some((_, Err(e))) => trf!("Klicken: nach Updates suchen\n{}", e.german()),
            None => tr!("Klicken: nach Updates suchen").to_string(),
        };
        if version.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !checking {
            self.update.updater.check_now();
            self.update.asked = Some(Instant::now());
        }
        if !text.is_empty() {
            ui.label(RichText::new(text).font(reg(11.5)).color(color));
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        ui.add_space(6.0);
        self.auto_toggle(ui);
        ui.add_space(6.0);
        self.game_prio_toggle(ui);
        ui.add_space(6.0);
        self.diagnostics_toggle(ui);
    }

    /// In the footer, in the bottom right corner: "Spenden" as a button of its own (a heart and
    /// the word on a pink ground), so players see it. A click opens a small window: paying by
    /// card on the operator's Stripe page (`DONATE_CARD_URL`, in the browser), and the bank
    /// account (holder, IBAN, reference) with a button that copies the IBAN (without its spaces,
    /// as banking sites want it). Nothing without either.
    fn donate_footer(&mut self, ui: &mut egui::Ui) {
        if DONATE_IBAN.is_empty() && DONATE_CARD_URL.is_empty() {
            return;
        }
        let tip = if DONATE_CARD_URL.is_empty() { tr!("Grindwatch unterstützen: Kontoverbindung anzeigen") } else { tr!("Grindwatch unterstützen: per Karte oder Überweisung") };
        if donate_button(ui, self.update.donate).on_hover_text(tip).clicked() {
            self.update.donate = !self.update.donate;
        }
        ui.add_space(8.0);
        if !self.update.donate {
            return;
        }
        let mut open = true;
        egui::Window::new(RichText::new(tr!("Grindwatch unterstützen")).font(semi(14.0)))
            .id(egui::Id::new("spende"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ui.ctx(), |ui| donate_window_body(ui, DONATE_CARD_URL, DONATE_IBAN));
        if !open {
            self.update.donate = false;
        }
    }
}

/// The card donation page in the tracker's language (`lang` = "de", "en", …): the Stripe page,
/// the thank-you page after paying and the page after cancelling all follow it.
fn card_link(card_url: &str, lang: &str) -> String {
    let sep = if card_url.contains('?') { '&' } else { '?' };
    format!("{card_url}{sep}lang={lang}")
}

/// What the donation window holds: with a payment link (`card_url`) the big button "Mit Karte
/// spenden", which opens it in the browser, then the bank account (`iban`, unless empty) with
/// "IBAN kopieren".
pub(super) fn donate_window_body(ui: &mut egui::Ui, card_url: &str, iban: &str) {
    let copied_id = egui::Id::new("spende-kopiert");
    ui.set_width(330.0);
    // Why a donation matters: what Grindwatch costs to run and to make, and what even a small
    // one says.
    ui.label(RichText::new(tr!("Grindwatch ist kostenlos. Der Marktserver kostet mich aber jeden Monat Geld, und ich stecke viele Stunden in die Entwicklung.")).font(reg(12.5)).color(TEXT));
    ui.add_space(6.0);
    ui.label(RichText::new(tr!("Schon eine kleine Spende zeigt mir, dass du Grindwatch wirklich brauchst und ich es weiterentwickeln soll.")).font(reg(12.5)).color(TEXT));
    ui.add_space(10.0);
    if card_url.is_empty() {
        ui.label(RichText::new(tr!("Per Überweisung:")).font(semi(12.5)).color(TEXT));
    } else {
        let card = egui::Button::new(RichText::new(tr!("Mit Karte spenden")).font(semi(13.5)).color(Color32::WHITE)).fill(DONATE_PINK).min_size(Vec2::new(330.0, 32.0));
        if ui.add(card).on_hover_text(card_url).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            platform::open(&card_link(card_url, grindwatch::i18n::lang().code()));
        }
        ui.add(
            egui::Label::new(RichText::new(tr!("Öffnet die Bezahlseite von Stripe im Browser: Betrag frei wählbar, z. B. mit Kreditkarte, Apple Pay oder Google Pay. Grindwatch selbst sieht keine Kartendaten.")).font(reg(11.5)).color(MUTED))
                .wrap(),
        );
        if iban.is_empty() {
            return;
        }
        ui.add_space(10.0);
        ui.label(RichText::new(tr!("Oder per Überweisung:")).font(semi(12.5)).color(TEXT));
    }
    ui.add_space(8.0);
    egui::Grid::new("spende-konto").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label(RichText::new(tr!("Kontoinhaber")).font(reg(12.0)).color(MUTED));
        ui.label(RichText::new(DONATE_HOLDER).font(semi(12.5)).color(TEXT));
        ui.end_row();
        ui.label(RichText::new(tr!("IBAN")).font(reg(12.0)).color(MUTED));
        ui.label(RichText::new(iban).font(semi(12.5)).color(TEXT));
        ui.end_row();
        ui.label(RichText::new(tr!("Verwendungszweck")).font(reg(12.0)).color(MUTED));
        ui.label(RichText::new(DONATE_PURPOSE).font(semi(12.5)).color(TEXT));
        ui.end_row();
    });
    ui.add_space(8.0);
    let copied = ui.data(|d| d.get_temp::<Instant>(copied_id)).is_some_and(|t| t.elapsed() < Duration::from_secs(3));
    let label = if copied { tr!("Kopiert") } else { tr!("IBAN kopieren") };
    if ui.button(RichText::new(label).font(reg(12.5))).clicked() {
        ui.ctx().copy_text(iban.replace(' ', ""));
        ui.data_mut(|d| d.insert_temp(copied_id, Instant::now()));
        ui.ctx().request_repaint_after(Duration::from_secs(3));
    }
}

/// The heartbeat of the "Spenden" button, so players notice it without it getting in the way:
/// once a minute one slow, clear beat (`heartbeat`) that swells the heart and lights it and the
/// button up, and a ring that leaves the button and fades within `BEAT_LEN`; still in between.
/// Every 3 seconds was far too pushy, a quick faint double beat once a minute too easy to miss
/// (24.11.2026). Only the beat repaints (about 30 frames a second), so between beats the tracker
/// stays as quiet as before.
const BEAT_EVERY: f64 = 60.0;
const BEAT_LEN: f64 = 1.6;
const BEAT_TOP: f64 = 0.35;

/// The beat `t` seconds into its cycle: from 0 it swells to 1 at `BEAT_TOP`, eases back to 0 at
/// `BEAT_LEN` and rests until the next cycle. One beat, no second one after it.
fn heartbeat(t: f64) -> f32 {
    use std::f64::consts::PI;
    let v = if !(0.0..BEAT_LEN).contains(&t) {
        0.0
    } else if t < BEAT_TOP {
        (PI / 2.0 * t / BEAT_TOP).sin()
    } else {
        0.5 * (1.0 + (PI * (t - BEAT_TOP) / (BEAT_LEN - BEAT_TOP)).cos())
    };
    v as f32
}

/// The "Spenden" button of the footer: a small heart (our own drawing) and the word on a pink
/// ground with a pink edge, brighter while hovered or while its window is open. While the window
/// is closed the heart beats (`heartbeat`), the button lights up with it and a ring leaves it.
fn donate_button(ui: &mut egui::Ui, open: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(tr!("Spenden").to_string(), semi(11.5), Color32::PLACEHOLDER);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(8.0 + 11.0 + 5.0 + galley.size().x + 9.0, 20.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(r) {
        let (beat, ring) = if open {
            (0.0, None)
        } else {
            let t = ui.input(|i| i.time) % BEAT_EVERY;
            ui.ctx().request_repaint_after(Duration::from_secs_f64(if t < BEAT_LEN { 1.0 / 30.0 } else { BEAT_EVERY - t }));
            (heartbeat(t), (t < BEAT_LEN).then_some((t / BEAT_LEN) as f32))
        };
        let p = ui.painter();
        // The ring: from the button's edge outwards into the footer's margins (3 points above,
        // the footer has 4), thinner and fainter as it goes.
        if let Some(k) = ring {
            let fade = 0.85 * (1.0 - k) * (1.0 - k);
            p.rect_stroke(r.expand2(Vec2::new(8.0, 3.0) * k), CornerRadius::same(10 + (3.0 * k) as u8), egui::Stroke::new(2.0 - 1.4 * k, DONATE_PINK.gamma_multiply(fade)), egui::StrokeKind::Outside);
        }
        let strong = resp.hovered() || open;
        let (alpha, edge) = if strong { (80.0, 1.0) } else { (46.0 + 110.0 * beat, 0.7 + 0.3 * beat) };
        let fill = Color32::from_rgba_unmultiplied(240, 98, 132, alpha.round() as u8);
        p.rect(r, CornerRadius::same(10), fill, egui::Stroke::new(1.0, DONATE_PINK.gamma_multiply(edge)), egui::StrokeKind::Inside);
        let heart = DONATE_PINK.lerp_to_gamma(Color32::from_rgb(255, 214, 224), 0.45 * beat);
        paint_heart(p, Pos2::new(r.left() + 8.0 + 5.5, r.center().y), heart, 1.0 + 0.55 * beat);
        p.galley(Pos2::new(r.left() + 8.0 + 11.0 + 5.0, r.center().y - galley.size().y / 2.0), galley, TEXT);
    }
    resp
}

/// A heart about 11 × 10 around `c`, times `scale`: two round tops and the point below.
fn paint_heart(p: &egui::Painter, c: Pos2, col: Color32, scale: f32) {
    let at = |x: f32, y: f32| c + Vec2::new(x, y) * scale;
    p.circle_filled(at(-2.6, -1.6), 2.9 * scale, col);
    p.circle_filled(at(2.6, -1.6), 2.9 * scale, col);
    p.add(egui::Shape::convex_polygon(vec![at(-5.4, -0.9), at(5.4, -0.9), at(0.0, 4.6)], col, egui::Stroke::NONE));
}

/// What is new in the release (`notes_plain` of its Markdown), in a box that scrolls past 220
/// points.
pub(super) fn release_notes(ui: &mut egui::Ui, body: &str) {
    let notes = notes_plain(body);
    if !notes.is_empty() {
        ui.add_space(6.0);
        egui::ScrollArea::vertical().id_salt("update_notes").max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(notes).font(reg(12.5)).color(TEXT)).wrap());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_link_carries_the_language() {
        assert!(DONATE_CARD_URL.starts_with("https://") && !DONATE_CARD_URL.contains('?'));
        assert_eq!(card_link(DONATE_CARD_URL, "fr"), format!("{DONATE_CARD_URL}?lang=fr"));
        assert_eq!(card_link("https://x.example/spende?a=1", "de"), "https://x.example/spende?a=1&lang=de");
    }

    #[test]
    fn the_heart_beats_once_then_rests() {
        assert!((heartbeat(BEAT_TOP) - 1.0).abs() < 1e-3, "{}", heartbeat(BEAT_TOP));
        // Up to the top, then only down: one beat, no second one after it.
        let at = |i: i32| heartbeat(f64::from(i) / 100.0);
        for i in 1..(BEAT_LEN * 100.0) as i32 {
            if f64::from(i) / 100.0 <= BEAT_TOP {
                assert!(at(i) > at(i - 1), "{i}");
            } else {
                assert!(at(i) <= at(i - 1) + 1e-6, "{i}");
            }
        }
        assert!(heartbeat(1.0) > 0.3, "{}", heartbeat(1.0));
        for t in [0.0, BEAT_LEN, 2.0, 30.0, BEAT_EVERY - 0.01] {
            assert!(heartbeat(t).abs() < 1e-3, "{t}: {}", heartbeat(t));
        }
        assert!(BEAT_TOP < BEAT_LEN && BEAT_LEN < BEAT_EVERY);
    }
}
