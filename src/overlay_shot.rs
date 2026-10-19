//! The compact overview as a picture for Telegram: the player sends the bot "Status" (or
//! /status) and gets back the overview of all characters as the overview window of the overlay
//! shows it, whether that window is on or not. `telegram::listen` notices the message; the
//! window draws the overview into a window of its own outside every screen, takes the picture of
//! it and hands it to the Telegram thread.
//!
//! A window of its own, because the main window draws nothing while it is minimized or hidden
//! behind its icon, which is how the tracker mostly runs while its player is away. The picture
//! is taken in that window's own frames and sent from there, so a main window that draws
//! slowly does not hold it up. While the answers are on, the hidden window of the panels
//! (`client::keeper`) keeps the main window's frames running when it is minimized: without one
//! the "Status" would wait until the window is opened again.

use super::{columns, height, paint_overview, plan_block, row, Avatars, PlanBlock, Row, HEAD_H, PAD};
use super::{reg, App, BG, MUTED, TEXT};
use crate::engine::CharView;
use eframe::egui::{self, Pos2, Vec2};
use grindwatch::telegram::{Cmd, Notifier};
use grindwatch::{tr, trf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The picture's window: named apart from "Grindwatch Overlay…", whose windows the overlay looks
/// for by their names.
const TITLE: &str = "Grindwatch Statusbild";
/// Far away from every screen (left of and above them).
const OUTSIDE: Pos2 = Pos2::new(-20000.0, -20000.0);
/// Without a picture by then, the overview goes as text.
const GIVE_UP: Duration = Duration::from_secs(20);
/// Frames of the picture's window before the picture is taken (portraits uploaded, size
/// settled), and after how many more it is asked for again while none came.
const FIRST_SHOT: u32 = 2;
const SHOT_AGAIN: u32 = 30;

fn shot_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("grindwatch_status_shot")
}

/// A picture of the overview being made.
pub(super) struct Shot {
    job: Arc<Mutex<Job>>,
    size: Vec2,
    since: Instant,
}

/// What the picture's window draws, and how far it got.
struct Job {
    rows: Vec<Row>,
    total: usize,
    with_pots: (bool, bool, bool, bool),
    plan: Option<PlanBlock>,
    tex: Avatars,
    /// The head without a storage plan: the name of the program and the time of the picture.
    title: String,
    /// Under the picture: "Status um 14:32".
    caption: String,
    /// The same as text, for when no picture comes.
    text: String,
    frames: u32,
    /// The picture was sent (or the text instead): nothing more to do.
    done: bool,
}

/// The overview as lines of text: per character its name, EXP/h and the line under the name.
fn as_text(caption: &str, rows: &[Row]) -> String {
    let mut out = caption.to_string();
    if rows.is_empty() {
        out.push('\n');
        out.push_str(tr!("Kein Ragnarok-Client gefunden"));
    }
    for r in rows {
        let per_h = r.exp.1 != MUTED || r.exp.0.starts_with('≈');
        out.push_str(&format!("\n{}: {}{}", r.name, r.exp.0, if per_h { " /h" } else { "" }));
        if let Some((s, _)) = &r.status {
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

/// One frame of the picture's window: the overview on the tracker's background; the picture once
/// the window has settled, and when it came, off to Telegram.
fn paint(ui: &mut egui::Ui, job: &Mutex<Job>, notifier: &Notifier) {
    let mut j = job.lock().unwrap_or_else(|e| e.into_inner());
    if j.done {
        return;
    }
    let ctx = ui.ctx().clone();
    let rect = ui.max_rect();
    let p = ui.painter().clone();
    p.rect_filled(rect, 0, BG);
    let inner = rect.shrink(PAD);
    paint_overview(ui, &p, inner, &j.rows, j.total, j.with_pots, j.plan.as_ref(), inner.width(), &j.title, &j.tex);
    let image = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
    if let Some(image) = image {
        j.done = true;
        let (caption, text, notifier) = (j.caption.clone(), j.text.clone(), notifier.clone());
        // Packing the picture takes a moment: not in the window's frame. The last one stays in
        // debug/statusbild.png, to see what went out.
        std::thread::spawn(move || {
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
    ctx.request_repaint();
}

impl App {
    /// Every frame of the main window: starts the picture when the player asked for the status
    /// in Telegram, shows its window until it was taken, and keeps the frames running while the
    /// answers are on.
    pub(super) fn status_shot(&mut self, ctx: &egui::Context, views: &[CharView], plan_show: bool) {
        let listening = {
            let s = self.notifier.state();
            s.cfg.connected() && s.cfg.status_cmd
        };
        if listening {
            super::client::keeper(ctx);
        }
        // A second "Status" while a picture is being made gets that one.
        if self.notifier.take_status_ask() && self.overlay.shot.is_none() {
            self.overlay.shot = Some(self.shot_start(ctx, views, plan_show));
        }
        let Some(shot) = &self.overlay.shot else { return };
        {
            let mut j = shot.job.lock().unwrap_or_else(|e| e.into_inner());
            if !j.done && shot.since.elapsed() > GIVE_UP {
                j.done = true;
                self.notifier.send(Cmd::Overview { text: j.text.clone(), png: None });
            }
            if j.done {
                drop(j);
                self.overlay.shot = None;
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

    /// The overview of all characters as it is now (also those without a warning), laid out for
    /// the picture.
    fn shot_start(&mut self, ctx: &egui::Context, views: &[CharView], plan_show: bool) -> Shot {
        let (with_pots, width) = columns(views);
        let rows: Vec<Row> = views.iter().map(row).collect();
        let plan = {
            let (runs, elapsed) = {
                let s = self.shared.lock().unwrap();
                (if plan_show { s.plan.clone() } else { Vec::new() }, s.plan_at.map_or(0.0, |t| t.elapsed().as_secs_f64()))
            };
            let clock = |secs: f64| (chrono::Local::now() + chrono::Duration::seconds(secs as i64)).format("%H:%M").to_string();
            let measure = |s: &str| ctx.fonts_mut(|f| f.layout_no_wrap(s.to_string(), reg(12.0), TEXT).size().x);
            plan_block(&runs, elapsed, views, width - 2.0 * PAD, clock, measure)
        };
        let size = Vec2::new(width, height(&rows, plan.as_ref().map_or(HEAD_H, |b| b.height)));
        let tex = self.avatars(ctx, &rows, plan.as_ref());
        let now = chrono::Local::now().format("%H:%M").to_string();
        let caption = trf!("Status um {}", now);
        let job = Job {
            text: as_text(&caption, &rows),
            total: rows.len(),
            rows,
            with_pots,
            plan,
            tex,
            title: format!("Grindwatch · {}", now),
            caption,
            frames: 0,
            done: false,
        };
        Shot { job: Arc::new(Mutex::new(job)), size, since: Instant::now() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(name: &str, exp: (&str, egui::Color32), status: Option<&str>) -> Row {
        let mut r = row(&CharView { name: name.into(), ..Default::default() });
        r.exp = (exp.0.to_string(), exp.1);
        r.status = status.map(|s| (s.to_string(), super::super::WARN));
        r
    }

    #[test]
    fn the_overview_as_text() {
        let rows = vec![
            line("Lisel_Hexe", ("1,62 Mio", super::super::BASE), None),
            line("Bandito", ("≈ 980k", MUTED), Some("Inventar voll in 12 min")),
            line("JustSage", ("misst…", MUTED), None),
        ];
        assert_eq!(
            as_text("Status um 14:32", &rows),
            "Status um 14:32\nLisel_Hexe: 1,62 Mio /h\nBandito: ≈ 980k /h · Inventar voll in 12 min\nJustSage: misst…"
        );
        assert_eq!(as_text("Status um 14:32", &[]), "Status um 14:32\nKein Ragnarok-Client gefunden");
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
