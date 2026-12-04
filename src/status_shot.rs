//! The overview as a picture for Telegram: the player sends the bot "Status" (or /status) and gets
//! back the overview of all characters exactly as the tracker's window shows it under "Alle
//! Chars", with every value (EXP/h, level-up, kills, Zeny/h, inventory full, weight, potions,
//! arrows, map totals, HP and SP, what is wrong), the Zeny of all accounts and the storage plan
//! on top. `telegram::listen` notices the message; the window draws the overview, takes the
//! picture of it and hands it to the Telegram thread.
//!
//! The main window's own drawing (`App::overview`) runs once in the main window's frame, on a
//! layer of its own far outside the window, so nothing of it shows there and no mouse reaches it;
//! its shapes go to a window of its own outside every screen, which paints them and takes the
//! picture. A window of its own, because the main window draws nothing while it is minimized or
//! hidden behind its icon, which is how the tracker mostly runs while its player is away, and
//! eframe takes no picture of immediate windows. While the answers are on, a hidden window of
//! ours (`super::keeper`) keeps the main window's frames running when it is minimized: without
//! one the "Status" would wait until the window is opened again.

use super::{duration_short, inv_hint, inv_short, reg, semi, App, BG, MUTED, TEXT};
use crate::engine::{CharView, Tone};
use eframe::egui::{self, Align, Layout, Pos2, Rect, RichText, Vec2};
use grindwatch::telegram::{Cmd, Notifier};
use grindwatch::util::fmt_compact;
use grindwatch::{tr, trf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The picture's window: named apart from the rings' windows on the minimaps, which are looked
/// for by their names.
const TITLE: &str = "Grindwatch Statusbild";
/// Far away from every screen (left of and above them).
const OUTSIDE: Pos2 = Pos2::new(-20000.0, -20000.0);
/// Where the overview is drawn in the main window's frame: far outside it, where no pointer gets.
const DRAWN_AT: Pos2 = Pos2::new(-40000.0, -40000.0);
/// As wide as the tracker's window opens, with its margins: the overview as the player knows it,
/// readable on a phone.
const WIDTH: f32 = 520.0;
const MARGIN: f32 = 14.0;
/// Without a picture by then, the overview goes as text.
const GIVE_UP: Duration = Duration::from_secs(20);
/// Frames of the picture's window before the picture is taken (portraits uploaded, size
/// settled), and after how many more it is asked for again while none came.
const FIRST_SHOT: u32 = 2;
const SHOT_AGAIN: u32 = 30;

fn shot_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("grindwatch_status_shot")
}

/// The layer the overview is drawn on in the main window's frame; emptied in the same frame.
fn layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Background, egui::Id::new("grindwatch_status_shot_layer"))
}

/// A picture of the overview being made.
pub(super) struct Shot {
    job: Arc<Mutex<Job>>,
    size: Vec2,
    since: Instant,
}

/// What the picture's window draws, and how far it got.
struct Job {
    /// The overview as the main window drew it, moved to the top left of the picture.
    shapes: egui::layers::PaintList,
    /// Under the picture: "Status um 14:32".
    caption: String,
    /// The same as text, for when no picture comes.
    text: String,
    frames: u32,
    /// The picture was sent (or the text instead): nothing more to do.
    done: bool,
}

/// One character in the overview as text, for when no picture comes.
struct Line {
    name: String,
    /// EXP/h, and whether it is a rate ("/h" behind it) and not "misst…" or "–".
    exp: String,
    per_h: bool,
    /// What is wrong, if anything.
    status: Option<String>,
}

/// The line under a character's name: the problem of its status line (dead, autohunt off, no EXP,
/// disconnected, hanging client), else an inventory that is full or about to be (by its potions
/// only: it says so), a closed inventory or a setting in the game that keeps the tracker from
/// reading.
fn status(c: &CharView) -> Option<String> {
    let bad = matches!(c.hunt.0, Tone::Bad | Tone::Warn);
    if c.pots_over.is_some() && c.autohunt != Some(false) && !bad {
        return Some(tr!("Inventar voll durch Pots").to_string());
    }
    if bad {
        return Some(c.hunt.1.clone());
    }
    let full = match c.weight_full_secs {
        _ if c.autohunt == Some(false) => None,
        Some(s) if s <= 0.0 => Some(tr!("Inventar voll").to_string()),
        Some(s) if s < 1800.0 => Some(trf!("Inventar voll in {}", duration_short(s))),
        _ => None,
    };
    full.or_else(|| {
        inv_hint(c).map(|_| {
            match () {
                _ if c.weight_hidden => inv_short(c),
                _ if c.pots_active || c.conv_on => tr!("Inventar zu oder falscher Tab"),
                _ => tr!("Inventar zu"),
            }
            .to_string()
        })
    })
    .or_else(|| c.chat_hint.first().map(|h| h.0.clone()))
}

fn char_line(c: &CharView) -> Line {
    let (exp, per_h) = match c.base_per_h {
        // At the highest level no EXP comes: nothing is being measured.
        _ if c.max_level => ("–".to_string(), false),
        Some(v) if c.rate_estimated => (format!("≈ {}", fmt_compact(v)), true),
        Some(v) => (fmt_compact(v), true),
        None => (tr!("misst…").to_string(), false),
    };
    // The engine's placeholder while the name is read, in the player's language.
    let name = if c.name == crate::engine::UNNAMED { tr!("Name wird erkannt…").to_string() } else { c.name.clone() };
    Line { name, exp, per_h, status: status(c) }
}

/// The overview as lines of text: per character its name, EXP/h and the line under the name.
fn as_text(caption: &str, lines: &[Line]) -> String {
    let mut out = caption.to_string();
    if lines.is_empty() {
        out.push('\n');
        out.push_str(tr!("Kein Ragnarok-Client gefunden"));
    }
    for l in lines {
        out.push_str(&format!("\n{}: {}{}", l.name, l.exp, if l.per_h { " /h" } else { "" }));
        if let Some(s) = &l.status {
            out.push_str(&format!(" · {}", s));
        }
    }
    out
}

/// The picture of the window as PNG, opaque.
fn png(image: &egui::ColorImage) -> Result<Vec<u8>, String> {
    let rgba: Vec<u8> = image.pixels.iter().flat_map(|c| {
        let [r, g, b, _] = c.to_array();
        [r, g, b, 255]
    }).collect();
    grindwatch::imageops::png_bytes_rgba(image.size[0] as u32, image.size[1] as u32, &rgba)
}

/// `shapes` painted on the layer `at`, moved by `by`: each with its own clip rectangle, as the
/// main window would paint them.
pub(in crate::ui) fn replay(ctx: &egui::Context, at: egui::LayerId, shapes: &egui::layers::PaintList, by: Vec2) {
    ctx.graphics_mut(|g| {
        let list = g.entry(at);
        for s in shapes.all_entries() {
            let mut shape = s.shape.clone();
            shape.translate(by);
            list.add(s.clip_rect.translate(by), shape);
        }
    });
}

/// One frame of the picture's window: the overview on the tracker's background; the picture once
/// the window has settled, and when it came, off to Telegram.
fn paint(ui: &mut egui::Ui, job: &Mutex<Job>, notifier: &Notifier) {
    let mut j = job.lock().unwrap_or_else(|e| e.into_inner());
    if j.done {
        return;
    }
    let ctx = ui.ctx().clone();
    ui.painter().rect_filled(ui.max_rect(), 0, BG);
    replay(&ctx, ui.layer_id(), &j.shapes, Vec2::ZERO);
    let image = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
    if let Some(image) = image {
        j.done = true;
        let (caption, text, notifier) = (j.caption.clone(), j.text.clone(), notifier.clone());
        // Packing the picture takes a moment: not in the window's frame, and below the client in
        // front (`throttle`). The last one stays in debug/statusbild.png, to see what went out.
        std::thread::spawn(move || {
            let _below = grindwatch::throttle::background();
            let cmd = match png(&image) {
                Ok(png) => {
                    let dir = grindwatch::config::data_dir().join("debug");
                    let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join("statusbild.png"), &png));
                    Cmd::Overview { text: caption, png: Some(png) }
                }
                Err(_) => Cmd::Overview { text, png: None },
            };
            notifier.send(cmd);
        });
        return;
    }
    j.frames += 1;
    if j.frames == FIRST_SHOT || (j.frames > FIRST_SHOT && (j.frames - FIRST_SHOT) % SHOT_AGAIN == 0) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
    }
    // Twenty frames a second at most until the picture came: a window off every screen may draw
    // as fast as it can, up to `GIVE_UP` long.
    ctx.request_repaint_after(Duration::from_millis(50));
}

impl App {
    /// Every frame of the main window: starts the picture when the player asked for the status
    /// in Telegram, shows its window until it was taken, and keeps the frames running while the
    /// answers are on.
    pub(super) fn status_shot(&mut self, ctx: &egui::Context, views: &[CharView]) {
        let listening = {
            let s = self.notifier.state();
            s.cfg.connected() && s.cfg.status_cmd
        };
        if listening {
            super::keeper(ctx);
        }
        // A second "Status" while a picture is being made gets that one.
        if self.notifier.take_status_ask() && self.shot.is_none() {
            self.shot = Some(self.shot_start(ctx, views));
        }
        let Some(shot) = &self.shot else { return };
        {
            let mut j = shot.job.lock().unwrap_or_else(|e| e.into_inner());
            if !j.done && shot.since.elapsed() > GIVE_UP {
                j.done = true;
                self.notifier.send(Cmd::Overview { text: j.text.clone(), png: None });
            }
            if j.done {
                drop(j);
                self.shot = None;
                return;
            }
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_decorations(false)
            .with_taskbar(false)
            .with_resizable(false)
            // Opening it must not take the focus from a game client.
            .with_active(false)
            .with_position(OUTSIDE)
            .with_inner_size(shot.size);
        let (job, notifier) = (shot.job.clone(), self.notifier.clone());
        ctx.show_viewport_deferred(shot_id(), builder, move |ui, _| paint(ui, &job, &notifier));
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    /// The overview of all characters as it is now, drawn for the picture.
    fn shot_start(&mut self, ctx: &egui::Context, views: &[CharView]) -> Shot {
        let now = chrono::Local::now().format("%H:%M").to_string();
        let caption = trf!("Status um {}", now);
        let (shapes, size) = self.overview_shapes(ctx, views, &caption);
        let lines: Vec<Line> = views.iter().map(char_line).collect();
        let job = Job { text: as_text(&caption, &lines), shapes, caption, frames: 0, done: false };
        Shot { job: Arc::new(Mutex::new(job)), size, since: Instant::now() }
    }

    /// The main window's overview ("Alle Chars") under the head of the window and `when`, drawn
    /// in this frame on a layer of its own and taken off it again: its shapes moved to the top
    /// left, and the size of the picture they make.
    pub(in crate::ui) fn overview_shapes(&mut self, ctx: &egui::Context, views: &[CharView], when: &str) -> (egui::layers::PaintList, Vec2) {
        let inner = Rect::from_min_size(DRAWN_AT + Vec2::splat(MARGIN), Vec2::new(WIDTH - 2.0 * MARGIN, 30_000.0));
        let builder = egui::UiBuilder::new().layer_id(layer()).max_rect(inner);
        let mut ui = egui::Ui::new(ctx.clone(), egui::Id::new("grindwatch_status_shot_ui"), builder);
        // The head as in the window: icon and name, the time of the picture on the right.
        ui.horizontal(|ui| {
            if let Some(i) = &self.icon {
                ui.add(egui::Image::new((i.id(), Vec2::splat(22.0))));
            }
            ui.label(RichText::new("Grindwatch").font(semi(15.0)).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(when).font(reg(12.5)).color(MUTED));
            });
        });
        ui.add_space(6.0);
        if views.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tr!("Kein Ragnarok-Client gefunden")).font(semi(16.0)).color(TEXT));
            });
            ui.add_space(20.0);
        } else {
            self.overview(&mut ui, views);
        }
        let height = (ui.min_rect().bottom() - DRAWN_AT.y + MARGIN).ceil();
        let mut shapes = ctx.graphics_mut(|g| std::mem::take(g.entry(layer())));
        shapes.transform(egui::emath::TSTransform::from_translation(-DRAWN_AT.to_vec2()));
        (shapes, Vec2::new(WIDTH, height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{ClientState, PotItem, Shared, StayView, Tone, WeightSource};

    /// The window's state without a window: nothing selected, no textures yet, Telegram offline.
    fn app() -> App {
        let notifier = Notifier::spawn_with(Default::default(), "http://127.0.0.1:9", "http://127.0.0.1:9", Box::new(|_| Ok(())));
        App {
            shared: Arc::new(Mutex::new(Shared::new())),
            selected: None,
            tex: Default::default(),
            pot_tex: Default::default(),
            icon: None,
            banner: None,
            first: false,
            start_minimized: false,
            show_prices: false,
            price_edit: Default::default(),
            notifier,
            notify: None,
            tg_token: String::new(),
            tg_token_seen: String::new(),
            tg_show: false,
            wa_phone: String::new(),
            wa_key: String::new(),
            wa_seen: Default::default(),
            wa_show: false,
            capture: None,
            shot: None,
            markers: Default::default(),
            show_plan: false,
            zeny_reset_ask: None,
            show_market: false,
            market: Default::default(),
            map_reset_ask: None,
            char_reset_ask: None,
            session_reset_ask: false,
            name_remove_ask: None,
            update: super::super::update_ui::UpdateUi::offline(),
            background: Default::default(),
            lang: super::super::lang_ui::LangUi::new(),
            show_clips: false,
            clips: Default::default(),
            show_woe: false,
            show_mvp: false,
            woe: Default::default(),
        }
    }

    /// A character hunting in pots mode with every value of the window's row known, and one whose
    /// autohunt is off.
    fn views() -> Vec<CharView> {
        let farmer = CharView {
            id: 1,
            name: "I-Farm-Everything".into(),
            state: ClientState::Live,
            level: Some(66),
            map: Some("Payon Cave 1F".into()),
            autohunt: Some(true),
            hunt: (Tone::Good, "läuft".into()),
            rate_from_chat: true,
            base_per_h: Some(1_649_200.0),
            exp_window: Some((412_300, 900.0)),
            base_frac: Some(266.0 / 421.0),
            eta_calc: Some((883_200.0, 2_400_000.0, 1_200_000.0)),
            eta_secs: Some(44.16 * 60.0),
            job_frac: Some(180.0 / 421.0),
            job_pct_per_h: Some(12.4),
            job_fill_px: Some((180, 421)),
            job_eta: Some((16_618.0, 16_549.0, 16_687.0)),
            active_secs: 2700.0,
            kills: Some(310),
            kills_per_h: Some(492.0),
            kill_window: Some((123, 900.0)),
            kills_secs: Some(2700.0),
            zeny_per_h: Some(181_200.0),
            zeny_window: Some((45_300, 900.0)),
            zeny_secs: Some(2700.0),
            weight: Some((2_100, 5_500, 0.0)),
            weight_full: 0.68,
            weight_warn: 0.6,
            weight_soon: 0.5,
            weight_per_h: Some((410.0, WeightSource::Live)),
            weight_full_secs: Some((3_740.0 - 2_100.0) / 410.0 * 3600.0),
            pots_on: true,
            pots_active: true,
            pots: Some((649, Some(192.0), 0.0)),
            pot_items: vec![PotItem { sig: "b1".into(), name: Some("Blue Potion"), icon: None, count: Some(649), uses: 0, removed: false }],
            heal_on: true,
            heal: Some((88, Some(40.0), 0.0)),
            stay: Some(StayView { map: "Payon Cave 1F".into(), since: "14:05".into(), kills: 1234, kill_secs: 7800.0, zeny: 1_234_567, zeny_secs: 7600.0, items: vec![], dmg: 0, dmg_secs: 0.0, dps: None, away: None }),
            ..Default::default()
        };
        let off = CharView { id: 2, name: "Bandito".into(), state: ClientState::Live, level: Some(80), autohunt: Some(false), hunt: (Tone::Bad, "Autohunt aus".into()), ..Default::default() };
        vec![farmer, off]
    }

    /// Every text among the shapes.
    fn texts(shapes: &egui::layers::PaintList) -> Vec<String> {
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.all_entries().for_each(|s| walk(&s.shape, &mut out));
        out
    }

    /// The overview of the picture drawn in a frame of a window 800 x 600 big.
    fn drawn(app: &mut App, views: &[CharView]) -> (egui::layers::PaintList, Vec2, egui::FullOutput) {
        let ctx = egui::Context::default();
        super::super::set_app_look(&ctx);
        let mut got = None;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| got = Some(app.overview_shapes(ui.ctx(), views, "Status um 14:32")));
        // No painter takes the fonts' textures here.
        out.textures_delta.clear();
        let (shapes, size) = got.unwrap();
        (shapes, size, out)
    }

    /// The picture is the window's overview "Alle Chars" with every value, not a short list (name,
    /// EXP/h, potions): the Zeny of all accounts, per character level and map,
    /// EXP/h, level-up, kills, Zeny/h, inventory full, weight, potions, map totals, HP and SP and
    /// what is wrong. It lies within the picture, and none of it shows in the main window.
    #[test]
    fn the_picture_is_the_windows_overview_with_every_value() {
        let mut app = app();
        let (shapes, size, out) = drawn(&mut app, &views());
        assert_eq!(size.x, WIDTH);
        assert!(size.y > 200.0 && size.y < 1000.0, "{size:?}");
        let t = texts(&shapes).join("\n");
        for want in [
            "Grindwatch",
            "Status um 14:32",
            "Zeny / h alle Accounts",
            "I-Farm-Everything",
            "Payon Cave 1F",
            "Lv 66",
            "EXP/h",
            "Level-Up in",
            "Job-Level-Up in",
            "4:37 h",
            "Kills",
            "492/h",
            "Zeny/h",
            "Inventar voll in",
            "Gewicht",
            "2.100/5.500",
            "SP-Pots",
            "Heal-Pots",
            "Map gesamt",
            "Bandito",
            "Autohunt aus",
        ] {
            assert!(t.contains(want), "„{want}“ fehlt im Bild:\n{t}");
        }
        for s in shapes.all_entries() {
            let r = s.shape.visual_bounding_rect();
            if r.is_positive() {
                assert!(r.min.x >= -1.0 && r.min.y >= -1.0 && r.max.x <= size.x + 1.0 && r.max.y <= size.y + 1.0, "{r:?} outside {size:?}");
            }
        }
        // The main window gets nothing of it.
        assert!(out.shapes.iter().all(|s| s.shape.visual_bounding_rect().max.x > DRAWN_AT.x + 1000.0 || !s.shape.visual_bounding_rect().is_positive()));
    }

    /// Without a game client the picture says so, under the head.
    #[test]
    fn the_picture_without_clients() {
        let mut app = app();
        let (shapes, size, _) = drawn(&mut app, &[]);
        let t = texts(&shapes).join("\n");
        assert!(t.contains("Kein Ragnarok-Client gefunden") && t.contains("Status um 14:32"), "{t}");
        assert!(size.y < 200.0, "{size:?}");
    }

    fn line(name: &str, exp: &str, per_h: bool, status: Option<&str>) -> Line {
        Line { name: name.into(), exp: exp.into(), per_h, status: status.map(str::to_string) }
    }

    #[test]
    fn the_overview_as_text() {
        let lines = vec![
            line("Lisel_Hexe", "1,62 Mio", true, None),
            line("Bandito", "≈ 980k", true, Some("Inventar voll in 12 min")),
            line("JustSage", "misst…", false, None),
        ];
        assert_eq!(
            as_text("Status um 14:32", &lines),
            "Status um 14:32\nLisel_Hexe: 1,62 Mio /h\nBandito: ≈ 980k /h · Inventar voll in 12 min\nJustSage: misst…"
        );
        assert_eq!(as_text("Status um 14:32", &[]), "Status um 14:32\nKein Ragnarok-Client gefunden");
    }

    /// A character's line of the text: EXP/h as a rate while measured, else "misst…"; what is
    /// wrong behind it (autohunt off), nothing while it farms well.
    #[test]
    fn a_characters_line_of_the_text() {
        let v = views();
        let farmer = char_line(&v[0]);
        assert!(farmer.per_h && !farmer.exp.is_empty() && farmer.status.is_none(), "{:?} {:?}", farmer.exp, farmer.status);
        let off = char_line(&v[1]);
        assert_eq!((off.exp.as_str(), off.per_h, off.status.as_deref()), ("misst…", false, Some("Autohunt aus")));
        let mut full = v[0].clone();
        full.weight_full_secs = Some(720.0);
        assert_eq!(char_line(&full).status.as_deref(), Some("Inventar voll in 12 min"));
    }

    #[test]
    fn the_picture_is_opaque() {
        let image = egui::ColorImage::new([2, 1], vec![egui::Color32::TRANSPARENT, egui::Color32::from_rgb(10, 20, 30)]);
        let png = png(&image).unwrap();
        let back = grindwatch::imageops::load_png_rgba_bytes(&png).unwrap();
        assert_eq!((back.w, back.h), (2, 1));
        assert_eq!(back.data, vec![0, 0, 0, 255, 10, 20, 30, 255]);
    }
}
