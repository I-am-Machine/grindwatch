//! Whether a captured client picture can be read at all, and why not.
//!
//! Two settings defeat every pixel reader:
//!
//! * Exclusive fullscreen. Windows' window capture does not see a client that owns the screen:
//!   the capture is black or stops updating.
//! * Windows display scaling above 100 % for the client, which is not DPI aware: Windows
//!   bitmap-stretches its window (125 %: every 4 pixels become 5) and smooths it while doing so.
//!   The 1 px glyphs and lines the readers match no longer exist in such a picture.
//!
//! The readers never turn such frames into numbers, they simply find nothing. This module tells
//! the two cases apart from the pixels so the user gets a precise message instead of empty
//! values. On Windows the same can be asked from the system (`win::capture::display_state`).

use crate::imageops::Rgba;
use crate::pixel;
use crate::rozero;
use crate::{tr, trf};

/// Why a client's picture cannot be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The capture shows no picture (one flat colour, usually black): exclusive fullscreen.
    NoPicture,
    /// Windows stretches the client to `percent` of its size (display scaling).
    Stretched { percent: u32 },
}

impl Problem {
    /// One-line status for the client's card, in the player's language.
    pub fn summary(&self) -> String {
        match self {
            Problem::NoPicture => tr!("Vollbild kann nicht gelesen werden").to_string(),
            Problem::Stretched { percent } => trf!("Windows vergrößert das Spiel auf {} %, Bild nicht lesbar", percent),
        }
    }

    /// The same in German, for the diagnostic reports.
    pub fn summary_de(&self) -> String {
        match self {
            Problem::NoPicture => "Vollbild kann nicht gelesen werden".to_string(),
            Problem::Stretched { percent } => format!("Windows vergrößert das Spiel auf {percent} %, Bild nicht lesbar"),
        }
    }

    /// What the user can do about it.
    pub fn remedy(&self) -> String {
        match self {
            Problem::NoPicture => tr!(
                "Bitte im Spiel bzw. in den Spieleinstellungen (Setup) den Fenstermodus wählen. \
                 Im Vollbild liefert Windows kein Bild des Spiels an andere Programme."
            )
            .to_string(),
            Problem::Stretched { percent } => trf!(
                "Die Windows-Anzeigeskalierung ({} %) streckt das Spielfenster und macht Schrift und Balken unscharf. \
                 Abhilfe: Rechtsklick auf Ragexe.exe, Eigenschaften, Kompatibilität, \"Einstellungen für hohe DPI-Werte ändern\", \
                 \"Verhalten bei hoher DPI-Skalierung überschreiben\" mit \"Anwendung\" wählen und das Spiel neu starten. \
                 Die Spieloberfläche wird dadurch kleiner, aber scharf; bei Bedarf im Spiel eine kleinere Auflösung wählen. \
                 Alternativ die Skalierung in Windows auf 100 % stellen.",
                percent
            ),
        }
    }
}

/// How Windows presents a game window, as the system reports it (`win::capture::display_state`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowState {
    /// Factor by which Windows bitmap-stretches the window: 1.0 when the client draws its own
    /// pixels, the monitor's scaling (1.25 for 125 %) for the DPI-unaware client.
    pub stretch: f32,
    /// The window covers its monitor while a Direct3D program holds the screen exclusively.
    pub exclusive_fullscreen: bool,
    /// The DPI Windows tells the game for this window (96 at 100 %; a per-monitor-aware client
    /// such as Ragexe.exe gets the monitor's, 125 at 130 %, and may draw its interface larger
    /// itself, which no stretch shows), and the monitor's. 0 when unknown.
    pub dpi: u32,
    pub monitor_dpi: u32,
}

impl WindowState {
    /// The display scaling the game is told, in percent (100 when unknown).
    pub fn percent(&self) -> u32 {
        if self.dpi == 0 {
            100
        } else {
            (self.dpi as f32 * 100.0 / 96.0).round() as u32
        }
    }

    /// What keeps the window's picture from being read, if anything.
    pub fn problem(&self) -> Option<Problem> {
        if self.exclusive_fullscreen {
            Some(Problem::NoPicture)
        } else {
            stretched(self.stretch)
        }
    }
}

fn stretched(scale: f32) -> Option<Problem> {
    (scale >= MIN_STRETCH).then(|| Problem::Stretched { percent: (scale * 100.0).round() as u32 })
}

/// Colour tolerance for the label: blended edge pixels of a stretched label count while they
/// are mostly label.
const LABEL_TOL: u8 = 6;
/// Smallest stretch reported (Windows' smallest step above 100 % is 125 %).
const MIN_STRETCH: f32 = 1.1;
/// Largest display scaling Windows allows (custom scaling goes up to 500 %).
const MAX_STRETCH: f32 = 5.0;

/// One flat colour everywhere (sampled on a grid): what the capture of a fullscreen client shows.
pub fn is_blank(frame: &Rgba) -> bool {
    if frame.w == 0 || frame.h == 0 {
        return true;
    }
    let first = frame.px(0, 0);
    (0..frame.h).step_by(7).all(|y| (0..frame.w).step_by(7).all(|x| (0..3).all(|c| frame.px(x, y)[c].abs_diff(first[c]) <= 2)))
}

/// Scale at which the client's UI reaches the capture (1.0: drawn 1:1, 1.25: stretched to
/// 125 %), to 5 %, measured on the EXP strip: its centre label is 160 px wide when drawn 1:1
/// and centred on the bottom edge, so the end farther from the centre gives the scale even when
/// the chat window covers the other one. Unlike its height, the label's width cannot grow into
/// a map of similar colour, because the strip's own pixels border it. `None` when the label is
/// not visible.
pub fn ui_scale(frame: &Rgba) -> Option<f32> {
    let y = frame.h.checked_sub(1)?;
    let (w, c) = (frame.w as i64, frame.w as i64 / 2);
    let label = |x: i64| x >= 0 && x < w && pixel::near(&frame.px(x as u32, y), rozero::LABEL, LABEL_TOL);
    let start = (0..=c.min(w - 1 - c).min(rozero::LABEL_W as i64 * 2)).flat_map(|d| [c - d, c + d]).find(|&x| label(x))?;
    let (mut a, mut b) = (start, start);
    while label(a - 1) {
        a -= 1;
    }
    while label(b + 1) {
        b += 1;
    }
    let half = (c - a).max(b + 1 - c) as f32;
    // The strip's own pixels border the label on both sides; a run this short is not the label
    // (or most of it is covered), a run this long is just a field of its colour.
    let width = half * 2.0 / rozero::LABEL_W as f32;
    if a == 0 || b == w - 1 || b + 1 - a < 30 || !(0.9..=MAX_STRETCH).contains(&width) {
        return None;
    }
    Some((width * 20.0).round() / 20.0)
}

/// Checks a full client frame. `None` when nothing stands in the way of reading it, or when
/// nothing can be said because the EXP strip is covered. A single verdict can be a passing
/// moment (a black frame while the client switches maps); see [`Persist`].
pub fn inspect(frame: &Rgba) -> Option<Problem> {
    if is_blank(frame) {
        return Some(Problem::NoPicture);
    }
    stretched(ui_scale(frame)?)
}

/// Holds back a verdict from the pixels until it has been seen for a while, so a black frame
/// during a map change or one odd frame does not flash a message. A clear frame ends it at once.
#[derive(Clone, Debug, Default)]
pub struct Persist {
    since: Option<(Problem, f64)>,
}

impl Persist {
    /// Seconds a problem must be seen before it counts.
    pub const HOLD: f64 = 5.0;

    /// Feeds the verdict of the frame taken at `now` (seconds); returns the problem once it has
    /// lasted `HOLD` seconds.
    pub fn update(&mut self, now: f64, seen: Option<Problem>) -> Option<Problem> {
        match (seen, self.since) {
            (None, _) => {
                self.since = None;
                None
            }
            (Some(p), Some((q, t))) if p == q => (now - t >= Self::HOLD).then_some(p),
            (Some(p), _) => {
                self.since = Some((p, now));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    fn strip() -> Rgba {
        load_png_rgba(&crate::testdata::path().join("rozero_bar_lv53.png")).unwrap()
    }

    fn filled(w: u32, h: u32, c: [u8; 3]) -> Rgba {
        let mut img = Rgba::new(w, h);
        img.data.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[c[0], c[1], c[2], 255]));
        img
    }

    /// The bottom row of a client with the strip label stretched by `scale` (nearest pixel).
    fn stretched_label(scale: f32, cover: u32) -> Rgba {
        let s = strip();
        let w = (s.w as f32 * scale) as u32;
        let mut img = filled(w, 3, [60, 50, 40]);
        for y in 0..3 {
            for x in cover..w {
                let p = s.px(((x as f32 + 0.5) / scale) as u32, s.h - 3 + y);
                let i = ((y * w + x) * 4) as usize;
                img.data[i..i + 4].copy_from_slice(&p);
            }
        }
        img
    }

    #[test]
    fn label_width_gives_the_scale() {
        crate::skip_without_fixtures!();
        assert_eq!(ui_scale(&strip()), Some(1.0));
        for scale in [1.25, 1.5, 1.75, 2.0] {
            assert_eq!(ui_scale(&stretched_label(scale, 0)), Some(scale), "{scale}");
            // The chat window over the left part of the label: the right half still tells.
            let w = (1920.0 * scale) as u32;
            assert_eq!(ui_scale(&stretched_label(scale, w / 2 - 10)), Some(scale), "{scale}, covered");
        }
        assert_eq!(ui_scale(&filled(1920, 24, [17, 34, 34])), None, "no label, just its colour");
        assert_eq!(ui_scale(&filled(1920, 24, [0, 0, 0])), None);
    }

    #[test]
    fn blank_and_stretched_frames_are_named() {
        crate::skip_without_fixtures!();
        assert_eq!(inspect(&filled(1280, 960, [0, 0, 0])), Some(Problem::NoPicture));
        assert_eq!(inspect(&Rgba::default()), Some(Problem::NoPicture));
        assert_eq!(inspect(&strip()), None);
        assert_eq!(inspect(&stretched_label(1.5, 0)), Some(Problem::Stretched { percent: 150 }));
        // A fade to black still shows the HUD somewhere.
        let mut fade = filled(640, 480, [3, 3, 5]);
        for y in 0..40 {
            for x in 560..600 {
                fade.data[((y * 640 + x) * 4) as usize..][..3].copy_from_slice(&[200, 200, 210]);
            }
        }
        assert!(!is_blank(&fade));
    }

    #[test]
    fn verdicts_must_last() {
        let mut p = Persist::default();
        let black = Some(Problem::NoPicture);
        assert_eq!(p.update(0.0, black), None);
        assert_eq!(p.update(3.0, black), None);
        assert_eq!(p.update(5.0, black), black);
        assert_eq!(p.update(6.0, None), None, "a clear frame ends it at once");
        assert_eq!(p.update(7.0, black), None);
        let wide = Some(Problem::Stretched { percent: 150 });
        assert_eq!(p.update(10.0, wide), None, "another problem starts over");
        assert_eq!(p.update(15.0, wide), wide);
    }

    #[test]
    fn window_state_from_the_system() {
        let state = |stretch, exclusive_fullscreen| WindowState { stretch, exclusive_fullscreen, dpi: 96, monitor_dpi: 96 }.problem();
        assert_eq!(state(1.0, false), None);
        assert_eq!(state(1.25, false), Some(Problem::Stretched { percent: 125 }));
        assert_eq!(state(1.75, true), Some(Problem::NoPicture));
        assert_eq!(state(1.05, false), None);
        // Helly, 17.10.2026: Windows at 130 % tells the per-monitor-aware client 125 DPI.
        let helly = WindowState { stretch: 1.0, exclusive_fullscreen: false, dpi: 125, monitor_dpi: 125 };
        assert_eq!((helly.problem(), helly.percent()), (None, 130));
        assert_eq!(WindowState { dpi: 0, ..helly }.percent(), 100);
    }
}
