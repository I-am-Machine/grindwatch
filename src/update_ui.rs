//! The update in the window: a calm button in the header while a newer version is out, a panel
//! under the header with its release notes and "Jetzt aktualisieren", the version in the footer
//! (a click looks for updates), and after the restart a short note. The work itself (checking,
//! downloading, swapping the exe) is `grindwatch::update` on a thread of its own.

use super::{reg, semi, App, BAD, GOOD, MUTED, SURFACE, TEXT, WARN};
use crate::platform;
use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Pos2, RichText, Sense, Vec2};
use grindwatch::update::{notes_plain, Install, Options, Updater, AFTER_UPDATE};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long "Aktualisiert auf …" shows after the restart.
const NOTE_FOR: Duration = Duration::from_secs(20);
/// How long the footer tells what a check asked for there found.
const FOOTER_NOTE_FOR: Duration = Duration::from_secs(12);
/// Room around the text of the header button: the dot in front and the padding.
const CHIP_PAD: f32 = 21.0;
/// Header widths (points) below which the button says only "Update", or shows only an arrow.
const CHIP_SHORT_BELOW: f32 = 470.0;
const CHIP_ICON_BELOW: f32 = 400.0;

/// How much of the header button fits.
#[derive(Clone, Copy, Default, PartialEq)]
enum Chip {
    #[default]
    Full,
    Short,
    Icon,
}

pub(super) struct UpdateUi {
    updater: Updater,
    exe: PathBuf,
    /// The panel under the header is open.
    panel: bool,
    /// Started as the new version after an update: since when.
    updated: Option<Instant>,
    /// Leftovers of an earlier update are being removed.
    cleaning: bool,
    /// What fits into the header in this frame.
    chip: Chip,
    /// The window was asked to close for the new version.
    closing: bool,
    /// When the version in the footer was clicked: what the check found shows for a while.
    asked: Option<Instant>,
}

impl UpdateUi {
    pub(super) fn new(ctx: &egui::Context) -> Self {
        let mut opts = Options::for_this_exe();
        // Every change reaches `App::logic` at once, also while the window is minimized.
        let c = ctx.clone();
        opts.wake = Some(Arc::new(move || c.request_repaint()));
        let exe = opts.exe.clone();
        let after = std::env::args().any(|a| a == AFTER_UPDATE);
        UpdateUi { updater: Updater::spawn(opts), exe, panel: false, updated: after.then(Instant::now), cleaning: false, chip: Chip::Full, closing: false, asked: None }
    }
}

/// Bytes as megabytes with a German decimal comma.
fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)).replace('.', ",")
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
    }

    /// The text of the header button ("Update 1.2.0"), while a newer version is out.
    fn update_label(&self) -> Option<(String, String)> {
        let s = self.update.updater.state();
        let v = s.available.as_ref()?.version.to_string();
        Some((if self.update.chip == Chip::Full { format!("Update {}", v) } else { "Update".to_string() }, v))
    }

    /// Width of the header button (0 while there is no newer version), so the title and the
    /// storage plan leave room for it. Called with the whole header row: decides how much of
    /// the button fits.
    pub(super) fn update_chip_width(&mut self, ui: &egui::Ui) -> f32 {
        let room = ui.available_width();
        self.update.chip = if room < CHIP_ICON_BELOW {
            Chip::Icon
        } else if room < CHIP_SHORT_BELOW {
            Chip::Short
        } else {
            Chip::Full
        };
        let gap = ui.spacing().item_spacing.x;
        match self.update_label() {
            None => 0.0,
            Some(_) if self.update.chip == Chip::Icon => 28.0 + gap,
            Some((t, _)) => ui.painter().layout_no_wrap(t, semi(12.0), TEXT).size().x + CHIP_PAD + gap,
        }
    }

    /// The header button, only while a newer version is out: a green dot and "Update 1.2.0"
    /// (in a narrow window only "Update", or a green arrow).
    pub(super) fn update_chip(&mut self, ui: &mut egui::Ui) {
        let Some((text, version)) = self.update_label() else { return };
        let galley = ui.painter().layout_no_wrap(text, semi(12.0), GOOD);
        // Whatever is left of the row after the other buttons: smaller, or not at all, rather
        // than on top of the storage plan (the help page still tells of the new version).
        let room = ui.available_width();
        let icon = self.update.chip == Chip::Icon || room < galley.size().x + CHIP_PAD;
        if icon && room < 28.0 {
            return;
        }
        let size = if icon { Vec2::new(28.0, 24.0) } else { Vec2::new(galley.size().x + CHIP_PAD, 24.0) };
        let (r, resp) = ui.allocate_exact_size(size, Sense::click());
        let p = ui.painter();
        let strong = self.update.panel || resp.hovered();
        p.rect_filled(r, CornerRadius::same(7), Color32::from_rgba_unmultiplied(108, 212, 154, if strong { 60 } else { 30 }));
        if icon {
            // An arrow pointing up.
            let c = r.center();
            let stroke = egui::Stroke::new(1.8, GOOD);
            p.line_segment([Pos2::new(c.x, c.y + 6.0), Pos2::new(c.x, c.y - 6.0)], stroke);
            p.line_segment([Pos2::new(c.x - 4.5, c.y - 1.5), Pos2::new(c.x, c.y - 6.0)], stroke);
            p.line_segment([Pos2::new(c.x + 4.5, c.y - 1.5), Pos2::new(c.x, c.y - 6.0)], stroke);
        } else {
            p.circle_filled(Pos2::new(r.left() + 8.0, r.center().y), 3.0, GOOD);
            p.galley(Pos2::new(r.left() + 14.0, r.center().y - galley.size().y / 2.0), galley, GOOD);
        }
        let tip = format!("Version {} ist da. Klicken für die Neuerungen.", version);
        if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.update.panel = !self.update.panel;
        }
    }

    /// The panel under the header: what is new, "Jetzt aktualisieren", then the progress or
    /// what went wrong.
    pub(super) fn update_panel(&mut self, ui: &mut egui::Ui) {
        if self.update.panel && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.update.panel = false;
        }
        if !self.update.panel {
            return;
        }
        let (rel, install, current) = {
            let s = self.update.updater.state();
            (s.available.clone(), s.install.clone(), s.current.clone())
        };
        let Some(rel) = rel else {
            self.update.panel = false;
            return;
        };
        ui.add_space(6.0);
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Version {} ist da", rel.version)).font(semi(15.0)).color(TEXT));
                if !matches!(install, Install::Download { .. } | Install::Start) {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("Später").font(reg(12.5)).color(MUTED)).frame(false)).clicked() {
                            self.update.panel = false;
                        }
                    });
                }
            });
            ui.add(egui::Label::new(RichText::new(format!("Du hast {}. Einstellungen, Preise und Protokolle bleiben erhalten.", current)).font(reg(12.5)).color(MUTED)).wrap());
            let notes = notes_plain(&rel.body);
            if !notes.is_empty() {
                ui.add_space(6.0);
                egui::ScrollArea::vertical().id_salt("update_notes").max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(notes).font(reg(12.5)).color(TEXT)).wrap());
                });
            }
            ui.add_space(8.0);
            match &install {
                Install::Idle => {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(RichText::new("Jetzt aktualisieren").font(semi(13.0)).color(GOOD)).clicked() {
                            self.update.updater.install();
                        }
                        ui.label(RichText::new("Der Tracker startet danach neu.").font(reg(12.0)).color(MUTED));
                    });
                }
                Install::Download { done, total } => {
                    let part = if *total > 0 { (*done as f32 / *total as f32).clamp(0.0, 1.0) } else { 0.0 };
                    ui.add(egui::ProgressBar::new(part).desired_height(6.0).fill(GOOD).corner_radius(3));
                    let text = if *total > 0 && done >= total { "Prüfe die Datei …".to_string() } else if *total > 0 { format!("Lade herunter: {} von {}", mb(*done), mb(*total)) } else { "Lade herunter …".to_string() };
                    ui.label(RichText::new(text).font(reg(12.0)).color(MUTED));
                }
                Install::Start => {
                    ui.label(RichText::new("Starte die neue Version …").font(reg(12.5)).color(TEXT));
                }
                Install::Failed(e) => {
                    Self::notice(ui, "Das Update hat nicht geklappt", &e.german(), BAD);
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(RichText::new("Noch mal versuchen").font(reg(12.5))).clicked() {
                            self.update.updater.install();
                        }
                        if ui.button(RichText::new("Von Hand herunterladen").font(reg(12.5))).on_hover_text(rel.page.as_str()).clicked() {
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
            ui.label(RichText::new(format!("Aktualisiert auf {}", env!("CARGO_PKG_VERSION"))).font(semi(13.0)).color(GOOD));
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
        let (checking, checked, available) = {
            let s = self.update.updater.state();
            (s.checking, s.checked.clone(), s.available.is_some())
        };
        let asked_lately = self.update.asked.is_some_and(|t| t.elapsed() < FOOTER_NOTE_FOR);
        let (text, color) = match (checking, available, &checked) {
            (true, _, _) => ("sucht …".to_string(), MUTED),
            (_, false, Some((_, Ok(())))) if asked_lately => ("aktuell".to_string(), GOOD),
            (_, false, Some((_, Err(_)))) if asked_lately => ("Update-Server nicht erreichbar".to_string(), WARN),
            _ => (String::new(), MUTED),
        };
        let version = ui.add(egui::Label::new(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).font(reg(11.5)).color(MUTED)).sense(egui::Sense::click()));
        let tip = match &checked {
            Some((at, Ok(()))) => format!("Klicken: nach Updates suchen (zuletzt {} Uhr)", at.format("%H:%M")),
            Some((_, Err(e))) => format!("Klicken: nach Updates suchen\n{}", e.german()),
            None => "Klicken: nach Updates suchen".to_string(),
        };
        if version.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !checking {
            self.update.updater.check_now();
            self.update.asked = Some(Instant::now());
        }
        if !text.is_empty() {
            ui.label(RichText::new(text).font(reg(11.5)).color(color));
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }
}
