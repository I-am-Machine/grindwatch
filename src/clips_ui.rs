//! The page of the death clips, at the skull among the buttons at the top (see
//! `grindwatch::deathclip`): the switch (off until the player turns it on), what the NVIDIA App
//! says about its capture, the clips, and a player for them right on the page.

use super::{reg, semi, App, BAD, BG, CARD_EDGE, GOOD, LINE, MUTED, SURFACE, TEXT, WARN};
use crate::platform;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use grindwatch::deathclip::{self, Clip, Player};
use grindwatch::{tr, trf};
use std::time::{Duration, Instant};

/// The colour of the bones.
const BONE: Color32 = Color32::from_rgb(232, 226, 208);

#[derive(Default)]
pub(super) struct ClipsUi {
    /// The clips as last read, and the `deathclip::State::version` and moment they were read at.
    list: Vec<Clip>,
    read: Option<(u64, Instant)>,
    /// The clip played (its json file name) and its player.
    player: Option<(String, Player)>,
    tex: Option<TextureHandle>,
    /// The whole picture of the screen instead of only the character's window.
    whole: bool,
    /// The cut last handed to the player.
    crop_sent: Option<Option<(u32, u32, u32, u32)>>,
    /// "Löschen" was clicked at this clip and waits for the second click.
    delete_ask: Option<(String, Instant)>,
    /// When the NVIDIA App was last asked about its capture.
    checked: Option<Instant>,
}

/// Seconds as "0:07".
fn mmss(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// The skull with two crossed bones through it (our own drawing), about 18 × 18 around `c` at
/// `k` = 1: the bones in an X behind it with two knobs at each end, the skull over them with its
/// eyes, nose and teeth in `bg`.
pub(super) fn paint_skull(p: &egui::Painter, c: Pos2, k: f32, col: Color32, bg: Color32) {
    let v = |x: f32, y: f32| c + Vec2::new(x * k, y * k);
    for (a, b) in [((-8.0, -7.0), (8.0, 8.0)), ((8.0, -7.0), (-8.0, 8.0))] {
        p.line_segment([v(a.0, a.1), v(b.0, b.1)], Stroke::new(2.3 * k, col));
        for (end, other) in [(a, b), (b, a)] {
            let d = Vec2::new(other.0 - end.0, other.1 - end.1).normalized();
            let n = Vec2::new(-d.y, d.x);
            let e = v(end.0, end.1);
            p.circle_filled(e + n * 1.6 * k, 1.75 * k, col);
            p.circle_filled(e - n * 1.6 * k, 1.75 * k, col);
        }
    }
    // A thin edge in the background's colour lifts the skull off the bones.
    p.circle_filled(v(0.0, -1.6), 7.2 * k, bg);
    p.rect_filled(Rect::from_min_max(v(-4.5, 1.6), v(4.5, 7.4)), CornerRadius::same((2.0 * k) as u8), bg);
    p.circle_filled(v(0.0, -1.6), 6.2 * k, col);
    p.rect_filled(Rect::from_min_max(v(-3.6, 2.0), v(3.6, 6.6)), CornerRadius::same((1.5 * k) as u8), col);
    p.circle_filled(v(-2.5, -1.4), 1.8 * k, bg);
    p.circle_filled(v(2.5, -1.4), 1.8 * k, bg);
    p.add(egui::Shape::convex_polygon(vec![v(0.0, 1.0), v(1.1, 2.8), v(-1.1, 2.8)], bg, Stroke::NONE));
    for x in [-1.3, 0.0, 1.3] {
        p.line_segment([v(x, 4.4), v(x, 6.6)], Stroke::new(0.8 * k, bg));
    }
}

/// The tooltip of the skull at the top.
fn button_tip() -> &'static str {
    tr!("Todes-Clips: die 15 Sekunden vor dem Tod eines Chars, aufgenommen von NVIDIA Instant Replay, hier zum Ansehen")
}

impl App {
    /// The skull among the buttons at the top: opens the page of the death clips. The dot: on
    /// (green), or the last clip failed (red).
    pub(super) fn skull_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        let bg = if active {
            LINE
        } else if resp.hovered() {
            SURFACE
        } else {
            BG
        };
        if resp.hovered() || active {
            p.rect_filled(r, CornerRadius::same(7), bg);
        }
        let col = if active || resp.hovered() { TEXT } else { BONE };
        paint_skull(p, r.center() + Vec2::new(0.0, 0.5), 0.88, col, bg);
        let failed = deathclip::state().last.is_some_and(|(_, f)| f);
        let dot = if failed {
            Some(BAD)
        } else if deathclip::enabled() {
            Some(GOOD)
        } else {
            None
        };
        if let Some(dot) = dot {
            p.circle_filled(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, dot);
            p.circle_stroke(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, Stroke::new(1.5, BG));
        }
        resp.on_hover_text(button_tip())
    }

    /// Ends playing when the page is closed (its thread stops with it).
    pub(super) fn clips_closed(&mut self) {
        if self.clips.player.is_some() {
            self.clips.player = None;
            self.clips.tex = None;
            self.clips.crop_sent = None;
        }
    }

    /// The page of the death clips.
    pub(super) fn clips_view(&mut self, ui: &mut egui::Ui) {
        // The NVIDIA App's state every few seconds while the page is open.
        if self.clips.checked.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            deathclip::check_nvidia();
            self.clips.checked = Some(Instant::now());
        }
        let st = deathclip::state();
        if self.clips.read.is_none_or(|(v, t)| v != st.version || t.elapsed() > Duration::from_secs(10)) {
            self.clips.list = deathclip::clips();
            self.clips.read = Some((st.version, Instant::now()));
        }
        ui.add_space(10.0);
        Self::clips_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                paint_skull(ui.painter(), r.center(), 0.95, BONE, SURFACE);
                ui.label(RichText::new(tr!("Todes-Clips")).font(semi(14.5)).color(TEXT));
            });
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(tr!("Stirbt ein Char, speichert der Tracker die 15 Sekunden vor seinem Tod als Clip, aufgenommen von Instant Replay der NVIDIA App. Die Clips bleiben auf diesem PC und lassen sich hier ansehen."))
                        .font(reg(12.5))
                        .color(MUTED),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            let mut on = deathclip::enabled();
            if ui.checkbox(&mut on, RichText::new(tr!("Bei einem Tod automatisch aufnehmen")).font(semi(13.0)).color(TEXT)).changed() {
                deathclip::set_enabled(on);
                let _ = grindwatch::config::save_death_clips(&grindwatch::config::config_path(), on);
                deathclip::check_nvidia();
            }
            ui.add_space(4.0);
            for (text, color) in Self::nvidia_lines(&st) {
                ui.add(egui::Label::new(RichText::new(text).font(reg(12.5)).color(color)).wrap());
            }
            if let Some(b) = &st.busy {
                ui.add(egui::Label::new(RichText::new(b).font(reg(12.5)).color(WARN)).wrap());
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            } else if let Some((text, failed)) = &st.last {
                ui.add(egui::Label::new(RichText::new(text).font(reg(12.5)).color(if *failed { BAD } else { GOOD })).wrap());
            }
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(trf!("NVIDIA nimmt den Bildschirm auf: Zu sehen ist der Char nur, wenn sein Fenster dabei auf dem Bildschirm war. Den ganzen Replay von NVIDIA löscht der Tracker nach dem Schneiden; es bleiben die letzten {} Clips.", deathclip::KEEP))
                        .font(reg(11.5))
                        .color(MUTED),
                )
                .wrap(),
            );
        });
        if let Some(open) = self.clips.player.as_ref().map(|(f, _)| f.clone()) {
            match self.clips.list.iter().find(|c| c.file == open).cloned() {
                Some(clip) => {
                    ui.add_space(10.0);
                    self.clip_player(ui, &clip);
                }
                None => self.clips_closed(),
            }
        }
        ui.add_space(10.0);
        let list = self.clips.list.clone();
        Self::clips_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(trf!("Clips ({})", list.len())).font(semi(14.0)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(RichText::new(tr!("Ordner öffnen")).font(reg(12.0))).clicked() {
                        let d = deathclip::dir();
                        let _ = std::fs::create_dir_all(&d);
                        platform::open(&d.to_string_lossy());
                    }
                });
            });
            if list.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(tr!("Noch keine Clips.")).font(reg(12.5)).color(MUTED));
            }
            if self.clips.delete_ask.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(5)) {
                self.clips.delete_ask = None;
            }
            for clip in &list {
                ui.add_space(4.0);
                ui.separator();
                self.clip_row(ui, clip);
            }
        });
    }

    /// What the NVIDIA App said about its capture, as lines with their colour.
    fn nvidia_lines(st: &deathclip::State) -> Vec<(String, Color32)> {
        match &st.nvidia {
            None => vec![(tr!("Die NVIDIA App wird gefragt …").to_string(), MUTED)],
            Some(Err(e)) => vec![(e.clone(), BAD)],
            Some(Ok(n)) => {
                let mut v = Vec::new();
                if !n.replay {
                    v.push((tr!("Instant Replay ist aus: mit Alt+Z das NVIDIA-Overlay öffnen und Instant Replay einschalten.").to_string(), WARN));
                }
                if !n.desktop {
                    v.push((tr!("Desktop-Erfassung ist aus: NVIDIA nimmt dann nur ein Ragnarok-Fenster seiner Wahl auf, bei mehreren Clients oft nicht das des Chars, der stirbt. Mit Desktop-Erfassung kommt der ganze Bildschirm, und der Clip zeigt das Fenster des Chars. Einschalten mit Alt+Z, Einstellungen (Zahnrad), Privatsphäre, Desktop-Erfassung.").to_string(), WARN));
                }
                if v.is_empty() {
                    v.push((tr!("NVIDIA App bereit: Instant Replay und Desktop-Erfassung sind an.").to_string(), GOOD));
                }
                v
            }
        }
    }

    fn clips_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
        egui::Frame::NONE.fill(SURFACE).stroke(Stroke::new(1.0, CARD_EDGE)).corner_radius(12).inner_margin(egui::Margin { left: 16, right: 16, top: 14, bottom: 14 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    }

    /// One clip in the list: who, where, when, and its buttons.
    fn clip_row(&mut self, ui: &mut egui::Ui, clip: &Clip) {
        let playing = self.clips.player.as_ref().is_some_and(|(f, _)| *f == clip.file);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(&clip.char).font(semi(13.5)).color(TEXT));
                let mut sub = clip.when();
                if let Some(m) = &clip.map {
                    sub = format!("{} · {}", m, sub);
                }
                sub = format!("{} · {}", sub, mmss(clip.secs));
                ui.label(RichText::new(sub).font(reg(11.5)).color(MUTED));
                if clip.place.is_some_and(|p| p.visible < 0.5) {
                    ui.label(RichText::new(tr!("Das Fenster war dabei zum Teil verdeckt oder nicht auf dem Bildschirm.")).font(reg(11.0)).color(WARN));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let armed = self.clips.delete_ask.as_ref().is_some_and(|(f, _)| *f == clip.file);
                let del = if armed { RichText::new(tr!("Nochmal klicken: löschen")).font(reg(12.0)).color(BAD) } else { RichText::new(tr!("Löschen")).font(reg(12.0)).color(MUTED) };
                if ui.button(del).clicked() {
                    if armed {
                        self.clips.delete_ask = None;
                        if playing {
                            self.clips_closed();
                        }
                        deathclip::delete(clip);
                    } else {
                        self.clips.delete_ask = Some((clip.file.clone(), Instant::now()));
                    }
                }
                if !playing && ui.button(RichText::new(tr!("Ansehen")).font(semi(12.0)).color(TEXT)).clicked() {
                    let p = Player::open(clip);
                    p.play();
                    self.clips.player = Some((clip.file.clone(), p));
                    self.clips.tex = None;
                    self.clips.crop_sent = None;
                }
            });
        });
    }

    /// The clip played: its picture, play and pause, the time, the cut to the window.
    fn clip_player(&mut self, ui: &mut egui::Ui, clip: &Clip) {
        let Some((_, player)) = &self.clips.player else { return };
        let (pos, playing, error, size) = player.status();
        // Only the character's window, where the video is of its monitor.
        let window = clip.window_in(size.0, size.1);
        let want = if self.clips.whole { None } else { window };
        if size.0 > 0 && self.clips.crop_sent != Some(want) {
            player.crop(want);
            self.clips.crop_sent = Some(want);
        }
        if let Some(f) = player.take_frame() {
            let img = egui::ColorImage::from_rgba_unmultiplied([f.w as usize, f.h as usize], &f.rgba);
            match &mut self.clips.tex {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => self.clips.tex = Some(ui.ctx().load_texture("todesclip", img, TextureOptions::LINEAR)),
            }
        }
        if playing {
            ui.ctx().request_repaint_after(Duration::from_millis(15));
        } else if size.0 == 0 && error.is_none() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let mut close = false;
        let mut toggle = false;
        let mut seek = None;
        let mut whole = self.clips.whole;
        Self::clips_card(ui, |ui| {
            ui.horizontal(|ui| {
                let mut title = clip.char.clone();
                if let Some(m) = &clip.map {
                    title = format!("{} · {}", title, m);
                }
                ui.label(RichText::new(format!("{} · {}", title, clip.when())).font(semi(13.5)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(RichText::new(tr!("Schließen")).font(reg(12.0)).color(MUTED)).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(4.0);
            if let Some(e) = &error {
                ui.add(egui::Label::new(RichText::new(e).font(reg(12.5)).color(BAD)).wrap());
            } else if let Some(t) = &self.clips.tex {
                let [w, h] = t.size();
                let max_w = ui.available_width();
                let max_h = (ui.ctx().content_rect().height() * 0.62).max(200.0);
                let s = (max_w / w as f32).min(max_h / h as f32);
                let shown = Vec2::new(w as f32 * s, h as f32 * s);
                ui.vertical_centered(|ui| {
                    let resp = ui.add(egui::Image::new((t.id(), shown)).sense(Sense::click()));
                    if resp.clicked() {
                        toggle = true;
                    }
                });
            } else {
                ui.label(RichText::new(tr!("Der Clip wird geladen …")).font(reg(12.5)).color(MUTED));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = if playing { tr!("Pause") } else { tr!("Abspielen") };
                if ui.button(RichText::new(label).font(semi(12.5)).color(TEXT)).clicked() {
                    toggle = true;
                }
                let mut at = pos;
                let secs = clip.secs.max(1.0);
                ui.spacing_mut().slider_width = (ui.available_width() - 260.0).max(120.0);
                if ui.add(egui::Slider::new(&mut at, 0.0..=secs).show_value(false)).changed() {
                    seek = Some(at);
                }
                ui.label(RichText::new(format!("{} / {}", mmss(pos), mmss(secs))).font(reg(12.0)).color(MUTED));
                if window.is_some() {
                    ui.checkbox(&mut whole, RichText::new(tr!("Ganzer Bildschirm")).font(reg(12.0)).color(MUTED));
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr!("Hier ohne Ton.")).font(reg(11.5)).color(MUTED));
                if ui.link(RichText::new(tr!("Mit Ton im Windows-Player öffnen")).font(reg(11.5))).clicked() {
                    platform::open(&clip.video_path().to_string_lossy());
                }
            });
            if let Some(c) = &clip.cause {
                ui.add(egui::Label::new(RichText::new(trf!("Wie: {}", c)).font(reg(11.5)).color(MUTED)).wrap());
            }
        });
        self.clips.whole = whole;
        if let Some((_, player)) = &self.clips.player {
            if let Some(t) = seek {
                player.seek(t);
            }
            if toggle {
                if playing {
                    player.pause();
                } else {
                    player.play();
                }
            }
        }
        if close {
            self.clips_closed();
        }
    }
}
