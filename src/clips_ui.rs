//! The page of the death clips, at the skull among the buttons at the top (see
//! `grindwatch::deathclip`): the switch (off until the player turns it on), whether the recording
//! of the game windows runs, the clips, and a player for them right on the page.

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
    /// "Löschen" was clicked at this clip and waits for the second click.
    delete_ask: Option<(String, Instant)>,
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
    tr!("Todes-Clips: die 15 Sekunden vor dem Tod eines Chars aus seinem eigenen Fenster, hier zum Ansehen")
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
        }
    }

    /// The page of the death clips.
    pub(super) fn clips_view(&mut self, ui: &mut egui::Ui) {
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
            ui.add_space(8.0);
            // The switch first, plain to see: a toggle in green or grey with its state beside it
            // (the checkbox of 1.3.295 was a dark ring on the dark card, a player did not find it).
            let on = deathclip::enabled();
            let clicked = ui
                .horizontal(|ui| {
                    let a = Self::clips_switch(ui, on);
                    let b = ui.add(egui::Label::new(RichText::new(tr!("Bei einem Tod automatisch aufnehmen")).font(semi(13.0)).color(TEXT)).wrap().sense(Sense::click()));
                    a.clicked() || b.clicked()
                })
                .inner;
            if clicked {
                deathclip::set_enabled(!on);
                let _ = grindwatch::config::save_death_clips(&grindwatch::config::config_path(), !on);
            }
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(tr!("Stirbt ein Char, speichert der Tracker die 15 Sekunden vor seinem Tod als Clip, aus dem Fenster genau dieses Chars, auch wenn andere Fenster davor lagen. Die Clips bleiben auf diesem PC und lassen sich hier ansehen."))
                        .font(reg(12.5))
                        .color(MUTED),
                )
                .wrap(),
            );
            ui.add_space(4.0);
            let (text, color) = Self::recording_line(deathclip::enabled());
            ui.add(egui::Label::new(RichText::new(text).font(reg(12.5)).color(color)).wrap());
            if let Some(b) = &st.busy {
                ui.add(egui::Label::new(RichText::new(b).font(reg(12.5)).color(WARN)).wrap());
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            } else if let Some((text, failed)) = &st.last {
                ui.add(egui::Label::new(RichText::new(text).font(reg(12.5)).color(if *failed { BAD } else { GOOD })).wrap());
            }
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(trf!("Minimierte Fenster zeigen nichts, Ton gibt es keinen. Es bleiben die letzten {} Clips.", deathclip::KEEP))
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

    /// The switch of the death clips: a toggle (green with the knob on the right when on, grey with
    /// it on the left when off) and the state as a word beside it.
    pub(super) fn clips_switch(ui: &mut egui::Ui, on: bool) -> egui::Response {
        let state = if on { tr!("An") } else { tr!("Aus") };
        let galley = ui.painter().layout_no_wrap(state.to_string(), semi(13.0), Color32::PLACEHOLDER);
        let (r, resp) = ui.allocate_exact_size(Vec2::new(46.0 + 8.0 + galley.size().x + 4.0, 26.0), Sense::click());
        if ui.is_rect_visible(r) {
            let p = ui.painter();
            let track = Rect::from_min_size(Pos2::new(r.left(), r.center().y - 12.0), Vec2::new(46.0, 24.0));
            let hover = resp.hovered();
            let (fill, edge) = if on {
                (if hover { GOOD.gamma_multiply(1.1) } else { GOOD }, GOOD)
            } else {
                (if hover { Color32::from_rgb(92, 97, 140) } else { Color32::from_rgb(74, 79, 118) }, MUTED)
            };
            p.rect(track, CornerRadius::same(12), fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
            let knob = if on { track.right() - 12.0 } else { track.left() + 12.0 };
            p.circle_filled(Pos2::new(knob, track.center().y), 9.0, TEXT);
            let color = if on { GOOD } else { TEXT };
            p.galley(Pos2::new(track.right() + 8.0, r.center().y - galley.size().y / 2.0), galley, color);
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    }

    /// Whether the recording runs, for how many windows, as a line with its colour.
    fn recording_line(on: bool) -> (String, Color32) {
        if !on {
            return (tr!("Aus: Es wird nichts aufgenommen.").to_string(), MUTED);
        }
        match deathclip::recording() {
            (0, Some(trouble)) => (trf!("Aufnahme an, aber kein Spielfenster wird mitgeschnitten: {}", trouble), WARN),
            (0, None) => (tr!("Aufnahme an: Jedes Spielfenster wird mitgeschnitten, sobald eines offen ist.").to_string(), MUTED),
            (n, _) => (trf!("Aufnahme läuft: Von {} Spielfenstern sind immer die letzten Sekunden bereit, auch von verdeckten.", n), GOOD),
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
                }
            });
        });
    }

    /// The clip played: its picture, play and pause, the time.
    fn clip_player(&mut self, ui: &mut egui::Ui, clip: &Clip) {
        let Some((_, player)) = &self.clips.player else { return };
        let (pos, playing, error, size) = player.status();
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
            });
            if ui.link(RichText::new(tr!("Im Windows-Player öffnen")).font(reg(11.5))).clicked() {
                platform::open(&clip.video_path().to_string_lossy());
            }
            if let Some(c) = &clip.cause {
                ui.add(egui::Label::new(RichText::new(trf!("Wie: {}", c)).font(reg(11.5)).color(MUTED)).wrap());
            }
        });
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
