//! The pages of the clips (see `grindwatch::deathclip`): the death clips at the skull and the WoE
//! clips at the castle with "WoE" among the buttons at the top. Each has its switch (off until the player
//! turns it on), how many seconds before the event its clips hold, whether the recording of the
//! game windows runs, its clips, and a player for them right on the page.

use super::{reg, semi, App, BAD, BG, CARD_EDGE, GOOD, LINE, MUTED, SURFACE, TEXT, WARN};
use crate::platform;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use grindwatch::deathclip::{self, Clip, Kind, Player};
use grindwatch::woesound;
use grindwatch::{tr, trf};
use std::time::{Duration, Instant};

/// The colour of the bones.
const BONE: Color32 = Color32::from_rgb(232, 226, 208);

/// Which page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Page {
    Deaths,
    Woe,
}

/// What one page holds while it is open.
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

/// The colour of the castle's stone in front (its towers); the word "WoE" beside it has it too.
const CASTLE_STONE: Color32 = Color32::from_rgb(222, 216, 238);

/// A castle (our own drawing), about 18 × 20 around `c` at `k` = 1: two towers with two merlons
/// each and an arrow slit, the wall between them lower with three merlons and an arched gate,
/// and on its middle merlon a pole with a red pennant. Gate and slits in `hole` (the button's
/// ground, so they look cut out). `bright`: hovered or open.
pub(super) fn paint_castle(p: &egui::Painter, c: Pos2, k: f32, bright: bool, hole: Color32) {
    let v = |x: f32, y: f32| c + Vec2::new(x * k, y * k);
    let block = |x0: f32, y0: f32, x1: f32, y1: f32, col: Color32| p.rect_filled(Rect::from_min_max(v(x0, y0), v(x1, y1)), CornerRadius::ZERO, col);
    let lift = |col: Color32| if bright { col.gamma_multiply(1.12) } else { col };
    let (front, wall, pole, red) = (lift(CASTLE_STONE), lift(Color32::from_rgb(168, 160, 198)), lift(Color32::from_rgb(140, 132, 170)), lift(Color32::from_rgb(226, 72, 88)));
    // The flag first, the wall's merlon covers the foot of its pole.
    p.line_segment([v(0.0, -1.0), v(0.0, -10.5)], Stroke::new(1.1 * k, pole));
    p.add(egui::Shape::convex_polygon(vec![v(0.5, -10.5), v(5.4, -8.9), v(0.5, -7.3)], red, Stroke::NONE));
    // The wall between the towers, set back (darker), with its merlons and the gate.
    block(-4.5, 0.0, 4.5, 9.0, wall);
    for x in [-4.5, -0.8, 2.9] {
        block(x, -2.0, x + 1.6, 0.0, wall);
    }
    block(-2.0, 4.6, 2.0, 9.0, hole);
    p.circle_filled(v(0.0, 4.6), 2.0 * k, hole);
    // The towers in front, taller than the wall.
    for (x0, x1) in [(-9.0, -4.5), (4.5, 9.0)] {
        block(x0, -5.0, x1, 9.0, front);
        block(x0, -7.0, x0 + 1.6, -5.0, front);
        block(x1 - 1.6, -7.0, x1, -5.0, front);
        let mid = (x0 + x1) / 2.0;
        block(mid - 0.55, -2.6, mid + 0.55, 0.8, hole);
    }
}

/// A loudspeaker with two sound waves (our own drawing), about 18 × 16 around `c` at `k` = 1.
fn paint_speaker(p: &egui::Painter, c: Pos2, k: f32, col: Color32) {
    let v = |x: f32, y: f32| c + Vec2::new(x * k, y * k);
    p.rect_filled(Rect::from_min_max(v(-8.0, -3.0), v(-4.0, 3.0)), CornerRadius::same(1), col);
    p.add(egui::Shape::convex_polygon(vec![v(-4.0, -3.0), v(1.0, -7.5), v(1.0, 7.5), v(-4.0, 3.0)], col, Stroke::NONE));
    for r in [4.5, 8.5] {
        let pts: Vec<Pos2> = (0..=10)
            .map(|i| {
                let a = -0.85 + 1.7 * i as f32 / 10.0;
                v(2.0 + r * a.cos(), r * a.sin())
            })
            .collect();
        p.add(egui::Shape::line(pts, Stroke::new(1.6 * k, col)));
    }
}

/// A card of the pages.
fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE.fill(SURFACE).stroke(Stroke::new(1.0, CARD_EDGE)).corner_radius(12).inner_margin(egui::Margin { left: 16, right: 16, top: 14, bottom: 14 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// A muted line of text that wraps.
fn note(ui: &mut egui::Ui, text: &str, size: f32, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).font(reg(size)).color(color)).wrap());
}

impl ClipsUi {
    /// Ends playing (its thread stops with it).
    pub(super) fn close(&mut self) {
        self.player = None;
        self.tex = None;
    }

    /// The clips of the page anew when some came or went, or every 10 seconds.
    fn refresh(&mut self, page: Page, version: u64) {
        if self.read.is_none_or(|(v, t)| v != version || t.elapsed() > Duration::from_secs(10)) {
            self.list = match page {
                Page::Deaths => deathclip::clips(),
                Page::Woe => deathclip::woe_clips(),
            };
            self.read = Some((version, Instant::now()));
        }
    }

    /// What a clip shows, in one line: for a WoE clip who was knocked down and how the character
    /// took part.
    fn title(clip: &Clip) -> String {
        match (clip.kind, &clip.victim) {
            (Kind::Kill, Some(v)) => trf!("{}: Kill an {}", clip.char, v),
            (Kind::Beteiligt, Some(v)) => trf!("{}: beteiligt an {}", clip.char, v),
            (Kind::Kampf, Some(v)) => trf!("{}: Kampf gegen {}", clip.char, v),
            _ => clip.char.clone(),
        }
    }

    /// The player of the open clip, if one is open.
    fn player_card(&mut self, ui: &mut egui::Ui) {
        let Some(open) = self.player.as_ref().map(|(f, _)| f.clone()) else { return };
        match self.list.iter().find(|c| c.file == open).cloned() {
            Some(clip) => {
                ui.add_space(10.0);
                self.play(ui, &clip);
            }
            None => self.close(),
        }
    }

    /// The list of the page's clips, with the folder button.
    fn list_card(&mut self, ui: &mut egui::Ui, page: Page) {
        let list = self.list.clone();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(trf!("Clips ({})", list.len())).font(semi(14.0)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(RichText::new(tr!("Ordner öffnen")).font(reg(12.0))).clicked() {
                        let d = if page == Page::Woe { deathclip::woe_dir() } else { deathclip::dir() };
                        let _ = std::fs::create_dir_all(&d);
                        platform::open(&d.to_string_lossy());
                    }
                });
            });
            if list.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(tr!("Noch keine Clips.")).font(reg(12.5)).color(MUTED));
            }
            if self.delete_ask.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(5)) {
                self.delete_ask = None;
            }
            for clip in &list {
                ui.add_space(4.0);
                ui.separator();
                self.row(ui, clip);
            }
        });
    }

    /// One clip in the list: who, where, when, and its buttons.
    fn row(&mut self, ui: &mut egui::Ui, clip: &Clip) {
        let playing = self.player.as_ref().is_some_and(|(f, _)| *f == clip.file);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(Self::title(clip)).font(semi(13.5)).color(TEXT));
                let mut sub = clip.when();
                if let Some(m) = &clip.map {
                    sub = format!("{} · {}", m, sub);
                }
                sub = format!("{} · {}", sub, mmss(clip.secs));
                ui.label(RichText::new(sub).font(reg(11.5)).color(MUTED));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let armed = self.delete_ask.as_ref().is_some_and(|(f, _)| *f == clip.file);
                let del = if armed { RichText::new(tr!("Nochmal klicken: löschen")).font(reg(12.0)).color(BAD) } else { RichText::new(tr!("Löschen")).font(reg(12.0)).color(MUTED) };
                if ui.button(del).clicked() {
                    if armed {
                        self.delete_ask = None;
                        if playing {
                            self.close();
                        }
                        deathclip::delete(clip);
                    } else {
                        self.delete_ask = Some((clip.file.clone(), Instant::now()));
                    }
                }
                if !playing && ui.button(RichText::new(tr!("Ansehen")).font(semi(12.0)).color(TEXT)).clicked() {
                    let p = Player::open(clip);
                    p.play();
                    self.player = Some((clip.file.clone(), p));
                    self.tex = None;
                }
            });
        });
    }

    /// The clip played: its picture, play and pause, the time.
    fn play(&mut self, ui: &mut egui::Ui, clip: &Clip) {
        let Some((_, player)) = &self.player else { return };
        let (pos, playing, error, size) = player.status();
        if let Some(f) = player.take_frame() {
            let img = egui::ColorImage::from_rgba_unmultiplied([f.w as usize, f.h as usize], &f.rgba);
            match &mut self.tex {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => self.tex = Some(ui.ctx().load_texture("clip", img, TextureOptions::LINEAR)),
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
        let tex = self.tex.clone();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let mut title = Self::title(clip);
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
                note(ui, e, 12.5, BAD);
            } else if let Some(t) = &tex {
                let [w, h] = t.size();
                let max_w = ui.available_width();
                let max_h = (ui.ctx().content_rect().height() * 0.62).max(200.0);
                let s = (max_w / w as f32).min(max_h / h as f32);
                let shown = Vec2::new(w as f32 * s, h as f32 * s);
                ui.vertical_centered(|ui| {
                    if ui.add(egui::Image::new((t.id(), shown)).sense(Sense::click())).clicked() {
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
                note(ui, &trf!("Wie: {}", c), 11.5, MUTED);
            }
        });
        if let Some((_, player)) = &self.player {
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
            self.close();
        }
    }
}

impl App {
    /// A 28 × 28 button at the top with its picture painted by `paint` (centre, background) and a
    /// dot: on (green), or its last clip failed (red).
    pub(super) fn page_button(ui: &mut egui::Ui, active: bool, on: bool, failed: bool, tip: &str, paint: impl FnOnce(&egui::Painter, Pos2, bool, Color32)) -> egui::Response {
        Self::page_button_wide(ui, 28.0, active, on, failed, tip, |p, r, lit, bg| paint(p, r.center(), lit, bg))
    }

    /// The same, `width` wide (a picture with a word beside it); `paint` gets the whole button.
    pub(super) fn page_button_wide(ui: &mut egui::Ui, width: f32, active: bool, on: bool, failed: bool, tip: &str, paint: impl FnOnce(&egui::Painter, Rect, bool, Color32)) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
        let p = ui.painter();
        let lit = active || resp.hovered();
        let bg = if active {
            LINE
        } else if resp.hovered() {
            SURFACE
        } else {
            BG
        };
        if lit {
            p.rect_filled(r, CornerRadius::same(7), bg);
        }
        paint(p, r, lit, bg);
        let dot = if failed {
            Some(BAD)
        } else if on {
            Some(GOOD)
        } else {
            None
        };
        if let Some(dot) = dot {
            p.circle_filled(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, dot);
            p.circle_stroke(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, Stroke::new(1.5, BG));
        }
        resp.on_hover_text(tip)
    }

    /// The skull among the buttons at the top: opens the page of the death clips.
    pub(super) fn skull_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
        let failed = deathclip::state().last.is_some_and(|(_, f)| f);
        let tip = tr!("Todes-Clips: die Sekunden vor dem Tod eines Chars aus seinem eigenen Fenster, hier zum Ansehen");
        Self::page_button(ui, active, deathclip::enabled(), failed, tip, |p, c, lit, bg| paint_skull(p, c + Vec2::new(0.0, 0.5), 0.88, if lit { TEXT } else { BONE }, bg))
    }

    /// The castle with the word "WoE" beside it among the buttons at the top: opens the page of the
    /// WoE clips. The word is the same in every language; its dot sits right of it.
    pub(super) fn woe_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
        let failed = deathclip::state().last_woe.is_some_and(|(_, f)| f);
        let tip = tr!("WoE-Clips: jeder Kampf deiner Chars gegen einen Spieler im WoE, aus dem Fenster des Chars");
        let word = ui.painter().layout_no_wrap("WoE".to_string(), semi(12.0), Color32::PLACEHOLDER);
        let (pad, castle, gap) = (5.0, 16.0, 4.0);
        let width = pad + castle + gap + word.size().x + 11.0;
        Self::page_button_wide(ui, width, active, deathclip::woe_enabled() || woesound::active(), failed, tip, |p, r, lit, bg| {
            paint_castle(p, Pos2::new(r.left() + pad + castle / 2.0, r.center().y + 0.6), 0.86, lit, bg);
            p.galley(Pos2::new(r.left() + pad + castle + gap, r.center().y - word.size().y / 2.0), word, if lit { TEXT } else { CASTLE_STONE });
        })
    }

    /// Ends playing on the pages that are not open (each player's thread stops with it).
    pub(super) fn clips_closed(&mut self) {
        if !self.show_clips {
            self.clips.close();
        }
        if !self.show_woe {
            self.woe.close();
        }
    }

    /// Ends playing on both pages.
    pub(super) fn clips_close_all(&mut self) {
        self.clips.close();
        self.woe.close();
    }

    /// The switch of a page: a toggle (green with the knob on the right when on, grey with it on
    /// the left when off) and the state as a word beside it.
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

    /// The switch and its label in one row; true when it was clicked.
    pub(super) fn switch_row(ui: &mut egui::Ui, on: bool, label: &str) -> bool {
        ui.horizontal(|ui| {
            let a = Self::clips_switch(ui, on);
            let b = ui.add(egui::Label::new(RichText::new(label).font(semi(13.0)).color(TEXT)).wrap().sense(Sense::click()));
            a.clicked() || b.clicked()
        })
        .inner
    }

    /// How many seconds before the event a page's clips hold: a slider from `MIN_SECS` to
    /// `MAX_SECS`, saved as it is moved.
    fn length_row(ui: &mut egui::Ui, page: Page) {
        let (death, woe) = deathclip::lengths();
        let mut secs = if page == Page::Woe { woe } else { death };
        ui.horizontal_wrapped(|ui| {
            let label = if page == Page::Woe { tr!("Länge vor dem letzten Treffer:") } else { tr!("Länge vor dem Tod:") };
            ui.label(RichText::new(label).font(reg(12.5)).color(TEXT));
            let slider = egui::Slider::new(&mut secs, deathclip::MIN_SECS..=deathclip::MAX_SECS).suffix(" s").integer();
            if ui.add(slider).changed() {
                let (d, w) = if page == Page::Woe { (death, secs) } else { (secs, woe) };
                deathclip::set_lengths(d, w);
                let _ = grindwatch::config::save_clip_secs(&grindwatch::config::config_path(), d, w);
            }
            let after = if page == Page::Woe { deathclip::FIGHT_AFTER } else { deathclip::AFTER_SECS };
            ui.label(RichText::new(trf!("und {} s danach", after as u32)).font(reg(12.0)).color(MUTED));
        });
    }

    /// Whether the recording runs for this page, for how many windows and with how much memory, as
    /// a line with its colour.
    fn recording_line(on: bool) -> (String, Color32) {
        if !on {
            return (tr!("Aus: Hier wird nichts aufgenommen.").to_string(), MUTED);
        }
        match deathclip::recording() {
            (0, _, Some(trouble)) => (trf!("Aufnahme an, aber kein Spielfenster wird mitgeschnitten: {}", trouble), WARN),
            (0, _, None) => (tr!("Aufnahme an: Jedes Spielfenster wird mitgeschnitten, sobald eines offen ist.").to_string(), MUTED),
            (n, bytes, _) => (trf!("Aufnahme läuft für {} Spielfenster, auch verdeckte; der Mitschnitt belegt {} MB Arbeitsspeicher.", n, (bytes + 512 * 1024) / (1024 * 1024)), GOOD),
        }
    }

    /// The page of the death clips.
    pub(super) fn clips_view(&mut self, ui: &mut egui::Ui) {
        let st = deathclip::state();
        self.clips.refresh(Page::Deaths, st.version);
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                paint_skull(ui.painter(), r.center(), 0.95, BONE, SURFACE);
                ui.label(RichText::new(tr!("Todes-Clips")).font(semi(14.5)).color(TEXT));
            });
            ui.add_space(8.0);
            // The switch first, plain to see (the checkbox of 1.3.295 was a dark ring on the dark
            // card, a player did not find it).
            let on = deathclip::enabled();
            if Self::switch_row(ui, on, tr!("Bei einem Tod automatisch aufnehmen")) {
                deathclip::set_enabled(!on);
                let _ = grindwatch::config::save_death_clips(&grindwatch::config::config_path(), !on);
            }
            ui.add_space(4.0);
            Self::length_row(ui, Page::Deaths);
            ui.add_space(4.0);
            note(ui, tr!("Stirbt ein Char, speichert der Tracker die Sekunden vor seinem Tod als Clip, aus dem Fenster genau dieses Chars, auch wenn andere Fenster davor lagen. Die Clips bleiben auf diesem PC und lassen sich hier ansehen."), 12.5, MUTED);
            ui.add_space(4.0);
            let (text, color) = Self::recording_line(deathclip::enabled());
            note(ui, &text, 12.5, color);
            if let Some(b) = &st.busy {
                note(ui, b, 12.5, WARN);
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            } else if let Some((text, failed)) = &st.last {
                note(ui, text, 12.5, if *failed { BAD } else { GOOD });
            }
            ui.add_space(2.0);
            note(ui, &trf!("Minimierte Fenster zeigen nichts, Ton gibt es keinen. Es bleiben die letzten {} Clips.", deathclip::KEEP), 11.5, MUTED);
        });
        self.clips.player_card(ui);
        ui.add_space(10.0);
        self.clips.list_card(ui, Page::Deaths);
    }

    /// The WoE sound, a card at the top of the WoE page: its switches, how it works and what it
    /// sees. Not shown where the operator excluded the player (`woesound::allowed`).
    fn woe_sound_card(ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                paint_speaker(ui.painter(), r.center(), 0.95, CASTLE_STONE);
                ui.label(RichText::new(tr!("WoE-Ton")).font(semi(14.5)).color(TEXT));
            });
            ui.add_space(8.0);
            let (on, others) = (woesound::on(), woesound::others_only());
            let path = grindwatch::config::config_path();
            if Self::switch_row(ui, on, tr!("Ton, sobald ein anderer Char ins Bild kommt")) {
                woesound::set_on(!on);
                let _ = grindwatch::config::save_woe_sound(&path, !on, others);
                // Turned on: how it sounds.
                if !on {
                    grindwatch::sound::preview(grindwatch::sound::Sound::Woe);
                }
            }
            if on {
                ui.add_space(4.0);
                if Self::switch_row(ui, others, tr!("Nur Chars anderer Gilden (deine eigene Gilde bleibt stumm)")) {
                    woesound::set_others_only(!others);
                    let _ = grindwatch::config::save_woe_sound(&path, on, !others);
                }
            }
            ui.add_space(4.0);
            note(
                ui,
                &trf!(
                    "Auf den WoE-Maps zeichnet das Spiel über jedem Spieler das Emblem seiner Gilde. Taucht in einem deiner Spielfenster ein Emblem neu auf, spielt der Tracker einen kurzen Ton, höchstens alle {} Sekunden. Dein eigener Char zählt nicht. Chars ohne Gilde haben kein Emblem und bleiben stumm.",
                    woesound::RING_GAP as u32
                ),
                12.5,
                MUTED,
            );
            ui.add_space(4.0);
            note(ui, tr!("Im Spiel muss dafür in den Einstellungen das Gildenemblem an sein."), 12.0, WARN);
            if on {
                ui.add_space(4.0);
                let (files, emblems, watched, rings) = woesound::status();
                let (text, color) = if files == 0 {
                    (tr!("Noch keine Gildenembleme des Spiels gefunden. Das Spiel legt sie im Ordner _tmpEmblem in seinem Ordner ab, sobald es Gilden zeigt.").to_string(), WARN)
                } else if watched == 0 {
                    (trf!("{} Gildenembleme bekannt. Gerade ist keiner deiner Chars auf einer WoE-Map.", emblems), MUTED)
                } else {
                    (trf!("{} Gildenembleme bekannt. {} Spielfenster auf WoE-Maps werden beobachtet, Töne bisher: {}.", emblems, watched, rings), GOOD)
                };
                note(ui, &text, 12.5, color);
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
        });
    }

    /// The page of the WoE clips.
    pub(super) fn woe_view(&mut self, ui: &mut egui::Ui) {
        let st = deathclip::state();
        self.woe.refresh(Page::Woe, st.version);
        ui.add_space(10.0);
        if woesound::allowed() {
            Self::woe_sound_card(ui);
            ui.add_space(10.0);
        }
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                paint_castle(ui.painter(), r.center() + Vec2::new(0.0, 0.8), 0.95, false, SURFACE);
                ui.label(RichText::new(tr!("WoE-Clips")).font(semi(14.5)).color(TEXT));
            });
            ui.add_space(8.0);
            let on = deathclip::woe_enabled();
            if Self::switch_row(ui, on, tr!("Kämpfe gegen Spieler im WoE automatisch aufnehmen")) {
                deathclip::set_woe_enabled(!on);
                let _ = grindwatch::config::save_woe_clips(&grindwatch::config::config_path(), !on);
            }
            ui.add_space(4.0);
            Self::length_row(ui, Page::Woe);
            ui.add_space(4.0);
            note(
                ui,
                &trf!(
                    "Macht einer deiner Chars auf einer WoE-Map einem Spieler Schaden, zählt das als Kampf. Trifft er ihn {} Sekunden lang nicht mehr, ist der Kampf vorbei und der Tracker speichert einen Clip aus dem Fenster genau dieses Chars: die eingestellten Sekunden vor dem letzten Treffer und {} danach. Fällt der Spieler durch deinen Treffer oder kurz danach durch jemand anderen, siehst du es im Clip.",
                    deathclip::FIGHT_GAP as u32,
                    deathclip::FIGHT_AFTER as u32
                ),
                12.5,
                MUTED,
            );
            ui.add_space(4.0);
            note(ui, tr!("Ob der Spieler wirklich umgefallen ist, schreibt das Spiel nicht zuverlässig in den Chat. Darum entsteht für jeden Kampf ein Clip, auch wenn er entkommt. Damit die Treffer zählen, müssen im Spiel die Kampfmeldungen über zugefügten Schaden an sein. Treffer auf Emperium und Wächter zählen nicht."), 12.0, WARN);
            ui.add_space(4.0);
            let (text, color) = Self::recording_line(deathclip::woe_enabled());
            note(ui, &text, 12.5, color);
            if let Some(b) = &st.busy {
                note(ui, b, 12.5, WARN);
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            } else if let Some((text, failed)) = &st.last_woe {
                note(ui, text, 12.5, if *failed { BAD } else { GOOD });
            }
            ui.add_space(2.0);
            note(ui, &trf!("Minimierte Fenster zeigen nichts, Ton gibt es keinen. Es bleiben die letzten {} Clips.", deathclip::KEEP_WOE), 11.5, MUTED);
        });
        self.woe.player_card(ui);
        ui.add_space(10.0);
        self.woe.list_card(ui, Page::Woe);
    }
}
