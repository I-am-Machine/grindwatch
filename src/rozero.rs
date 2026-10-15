//! The EXP strip at the bottom edge of a client and the header line parser.
//!
//! The strip is drawn at a fixed pixel size and centred on the bottom edge at every client size:
//! a label ("Base Lv. 53  Job Lv. 54") in the middle, the Base bar running from it to the left,
//! the Job bar to the right. Each bar is a 1 px line (blue where filled, grey where not) above
//! six fill rows, closed by a grey frame column. The chat window, anchored bottom-left, covers
//! the left end of the strip on narrower clients.

use crate::imageops::Rgba;
use crate::pixel;
use regex::Regex;
use std::sync::OnceLock;

pub const STRIP_H: u32 = 24;
pub const HEADER: (u32, u32) = (640, 48);

const GRAY: [u8; 3] = [34, 34, 34];
const BLUE: [u8; 3] = [24, 24, 165];
pub(crate) const LABEL: [u8; 3] = [17, 34, 34];
/// Allowed deviation of the grey (empty) line. It stays tight: dark maps and the chat window's
/// background come close to this grey, and a looser test lets a covered bar run on into them.
/// 16-bit colour is covered by `pixel::near` on top (32..=39 pass), which also takes what
/// softened edges (forced anti-aliasing, texture filtering) mix into the line.
const GRAY_TOL: u8 = 2;
/// Allowed deviation of the blue (filled) line: softened edges mix up to a tenth of the
/// neighbours (map above, orange or cyan fill below) into it, and a Job bar full at the top job
/// level is drawn in a darker blue ([22, 22, 150] in a capture) over most of its length; nothing
/// dark comes close to it.
const BLUE_TOL: u8 = 16;
/// How far a softened pixel at the end of the fill may lie outside the range between the blue
/// and the grey of the line.
const BLEND_TOL: u8 = 10;
/// The label is a large flat area; only the colour depth changes it.
const LABEL_TOL: u8 = 5;
/// Largest difference between the rows of a frame column (softened edges mix a little of the
/// map beside it into each row).
const FRAME_SPREAD: u8 = 4;
/// Width of the centre label in pixels (the strip is never scaled by the client), and how much
/// of it must be visible when the chat window covers its left part.
pub(crate) const LABEL_W: u32 = 160;
const MIN_LABEL_W: usize = 40;
/// Length of one bar: the strip is a fixed-size graphic, 421 px in every capture. Used when no
/// frame column shows the length in a frame: both outer ends covered, off the window (a client
/// narrower than the strip), or softened beyond recognition. Callers that learned another length
/// for a client pass it to [`Bars::with_len`].
pub const NOMINAL_LEN: u32 = 421;
/// Line pixels the line row needs (both bars together are 842 px).
const MIN_LINE_PX: usize = 120;

fn near(p: [u8; 4], c: [u8; 3], tol: u8) -> bool {
    pixel::near(&p, c, tol)
}

/// Fill state of the EXP strip at the bottom of a client.
///
/// Both halves have the same length; Base fills from the centre label to the left, Job from the
/// label to the right. A fraction is `None` when the end of its fill is hidden (the chat input line
/// covers the left part of the Base bar in the default layout), because then only a lower bound is
/// visible.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bars {
    pub base: Option<f64>,
    pub job: Option<f64>,
    /// Length of one half in pixels.
    pub len: u32,
    /// The fill rows below the line agree with the line itself (independent second reading).
    pub consistent: bool,
    /// Raw (filled, visible) pixels of each half, counted from the label.
    pub base_px: (u32, u32),
    pub job_px: (u32, u32),
}

impl Bars {
    /// Recomputes the fractions for a known half length. A frame without a visible frame column
    /// assumes [`NOMINAL_LEN`]; callers pass the length this client usually shows.
    pub fn with_len(self, len: u32) -> Bars {
        if len == self.len || len < 80 {
            return self;
        }
        let frac = |(filled, visible): (u32, u32)| (filled < visible || visible + 3 >= len).then(|| filled.min(len) as f64 / len as f64);
        Bars { base: frac(self.base_px), job: frac(self.job_px), len, ..self }
    }
}

fn run_around(mask: &[bool], center: usize, max_gap: usize) -> Option<(usize, usize)> {
    let start = (0..mask.len()).min_by_key(|&i| if mask[i] { i.abs_diff(center) } else { usize::MAX })?;
    if !mask[start] || start.abs_diff(center) > mask.len() / 8 {
        return None;
    }
    let walk = |range: &mut dyn Iterator<Item = usize>| {
        let mut end = start;
        let mut gap = 0;
        for i in range {
            if mask[i] {
                end = i;
                gap = 0;
            } else {
                gap += 1;
                if gap > max_gap {
                    break;
                }
            }
        }
        end
    };
    let l = walk(&mut (0..start).rev());
    let r = walk(&mut (start + 1..mask.len()));
    Some((l, r))
}

/// How the walk along one bar ended.
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    /// At the frame column, after this many bar pixels: the true length.
    Frame(usize),
    /// At the window edge, still on the line: the bar is wider than the client.
    Edge,
    /// The line stopped without a recognisable frame (covered, or the frame is softened).
    Open,
}

/// One half of the bar, walked outward from the label.
struct Half {
    /// Visible line pixels before the line ends or is covered (the frame column included).
    visible: usize,
    /// Blue (filled) pixels counted from the label.
    filled: usize,
    /// Pixels of the fill rows (orange/cyan) counted from the label, for the cross-check.
    fill_rows: usize,
    end: End,
}

/// Label columns `(first, last)` on the lowest strip row that shows the label, centred on the
/// strip. The left part may be covered by the chat window.
fn find_label(strip: &Rgba) -> Option<(usize, usize, u32)> {
    let w = strip.w as usize;
    (0..strip.h).rev().find_map(|y| {
        let mask: Vec<bool> = (0..strip.w).map(|x| near(strip.px(x, y), LABEL, LABEL_TOL)).collect();
        run_around(&mask, w / 2, 3).filter(|(a, b)| b - a + 1 >= MIN_LABEL_W && b - a < LABEL_W as usize + 8).map(|(a, b)| (a, b, y))
    })
}

/// Reads the EXP strip: `strip` is the bottom `STRIP_H` rows of a client, full width.
pub fn read_bars(strip: &Rgba) -> Option<Bars> {
    let w = strip.w as usize;
    if w < 2 * MIN_LABEL_W || strip.h < 8 {
        return None;
    }
    let (lx0, lx1, label_y) = find_label(strip)?;
    // The label is centred and LABEL_W wide: a run that stops short of an end is covered there
    // (the chat window over its left part), and so is the bar on that side.
    let half_label = LABEL_W as usize / 2;
    let base_side = lx0 > 0 && lx0 + half_label <= w / 2 + 1;
    let job_side = lx1 + 1 < w && lx1 + 2 >= w / 2 + half_label;
    let is_line = |p: [u8; 4]| near(p, GRAY, GRAY_TOL) || near(p, BLUE, BLUE_TOL);
    let row_mask = |y: u32| -> Vec<bool> { (0..strip.w).map(|x| is_line(strip.px(x, y))).collect() };
    // The line row: most line pixels on the rows above the label's bottom, next to the label.
    let (top, line) = (0..label_y)
        .map(|y| (y, row_mask(y)))
        .filter(|(_, m)| (base_side && m[lx0 - 1]) || (job_side && m[lx1 + 1]))
        .max_by_key(|(y, m)| (m.iter().filter(|b| **b).count(), std::cmp::Reverse(*y)))?;
    if line.iter().filter(|b| **b).count() < MIN_LINE_PX || top + 2 >= strip.h {
        return None;
    }
    let fy = (top + 3).min(strip.h - 1);
    let blue = |x: usize| near(strip.px(x as u32, top), BLUE, BLUE_TOL);
    // Between the two line colours in every channel.
    let blend = |p: [u8; 4]| (0..3).all(|c| (GRAY[c].min(BLUE[c]).saturating_sub(BLEND_TOL)..=GRAY[c].max(BLUE[c]) + BLEND_TOL).contains(&p[c]));
    // The grey frame column closing a bar: one flat grey from the line down to the bottom edge.
    // (The translucent empty part of a bar can come close to that grey in single columns, but
    // not evenly, and the line goes on there.)
    let frame = |x: usize| {
        let col: Vec<[u8; 4]> = (top..strip.h).map(|y| strip.px(x as u32, y)).collect();
        let flat = (0..3).all(|c| {
            let (lo, hi) = col.iter().fold((255, 0), |(lo, hi), p| (p[c].min(lo), p[c].max(hi)));
            hi - lo <= FRAME_SPREAD
        });
        flat && col.iter().all(|&p| near(p, GRAY, GRAY_TOL))
    };
    let orange = |x: usize| {
        let p = strip.px(x as u32, fy);
        p[0] > 170 && p[1] > 100 && p[1] < 210 && p[2] < 110
    };
    let cyan = |x: usize| {
        let p = strip.px(x as u32, fy);
        p[0] < 150 && p[1] > 160 && p[2] > 170
    };
    // Walks from the label outward. The line has no gaps of its own (none in any capture), so the
    // first pixel off the line ends it; a cover's 1 px border is never jumped. Where the walk
    // ends tells the bar's length: at its frame column, at the window edge, or somewhere covered.
    let half = |xs: &mut dyn Iterator<Item = usize>, fill: &dyn Fn(usize) -> bool| -> Half {
        let xs: Vec<usize> = xs.collect();
        let on_line = |from: usize| xs[from..].iter().take_while(|&&x| line[x]).count();
        let mut visible = on_line(0);
        // Softened edges can turn the first empty pixel after the fill into a blend of blue and
        // grey; the empty line goes on right after it. (A cover's border is no such blend.)
        let next = |i: usize| xs.get(i).map(|&x| strip.px(x as u32, top));
        if visible > 0 && blue(xs[visible - 1]) && next(visible).is_some_and(blend) && next(visible + 1).is_some_and(|p| near(p, GRAY, GRAY_TOL)) {
            visible += 1 + on_line(visible + 1);
        }
        let end = if visible > 1 && frame(xs[visible - 1]) {
            End::Frame(visible - 1)
        } else if visible > 0 && visible == xs.len() {
            End::Edge
        } else {
            End::Open
        };
        let filled = xs[..visible].iter().take_while(|&&x| blue(x)).count();
        let fill_rows = (0..visible).take_while(|&i| (0..8).any(|k| xs.get(i + k).map_or(false, |&x| fill(x)))).count();
        Half { visible, filled, fill_rows, end }
    };
    let hidden = || Half { visible: 0, filled: 0, fill_rows: 0, end: End::Open };
    let base = if base_side { half(&mut (0..lx0).rev(), &orange) } else { hidden() };
    let job = if job_side { half(&mut (lx1 + 1..w), &cyan) } else { hidden() };
    // Both bars have the same length; a frame column gives it exactly.
    let framed = [base.end, job.end].iter().filter_map(|e| if let End::Frame(n) = e { Some(*n) } else { None }).max();
    let len = framed.unwrap_or(NOMINAL_LEN as usize);
    if len < 80 {
        return None;
    }
    // A fill that runs into the covered part or off the window has an unknown end. (A half seen
    // to within 3 px of the full length counts as whole: its frame pixel may be lost.)
    let frac = |h: &Half| (h.filled < h.visible || (h.end != End::Edge && h.visible + 3 >= len)).then(|| h.filled.min(len) as f64 / len as f64);
    let agrees = |h: &Half| frac(h).is_none() || h.fill_rows.abs_diff(h.filled) <= 4;
    Some(Bars {
        base: frac(&base),
        job: frac(&job),
        len: len as u32,
        consistent: agrees(&base) && agrees(&job),
        base_px: (base.filled as u32, base.visible as u32),
        job_px: (job.filled as u32, job.visible as u32),
    })
}

fn header_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)^\W*l\s*[vy]\s*[.:,]?\s*([0-9OoIl]{1,3})\s+(.+?)\s*$").unwrap())
}

pub fn parse_header(text: &str) -> Option<(u32, String)> {
    for line in text.lines() {
        if let Some(c) = header_re().captures(line.trim()) {
            let lv: String = c[1].chars().map(|ch| match ch {
                'O' | 'o' => '0',
                'I' | 'l' => '1',
                d => d,
            }).collect();
            let lv: u32 = lv.parse().ok()?;
            let name: String = c[2]
                .chars()
                .filter(|ch| ch.is_alphanumeric() || "_-. '!".contains(*ch))
                .collect::<String>()
                .trim()
                .to_string();
            if (1..=250).contains(&lv) && name.chars().filter(|c| c.is_alphabetic()).count() >= 2 {
                return Some((lv, name));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;

    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    #[test]
    fn real_bar_from_the_user_client() {
        crate::skip_without_fixtures!();
        let b = read_bars(&fixture("rozero_bar_lv53.png")).expect("Balken nicht gelesen");
        assert!((b.base.unwrap() - 287.0 / 421.0).abs() < 0.004, "{:?}", b);
        assert!((b.job.unwrap() - 158.0 / 421.0).abs() < 0.004, "{:?}", b);
        assert_eq!(b.len, 421);
        assert!(b.consistent, "{:?}", b);
    }

    #[test]
    fn a_full_job_bar_at_the_top_job_level() {
        crate::skip_without_fixtures!();
        // Job Lv. 50, the top for the class: the bar is full and drawn in a darker blue over
        // most of its length, frame column included. It read as hidden (None) before.
        let b = read_bars(&fixture("rozero_bar_jobfull.png")).expect("Balken nicht gelesen");
        assert_eq!(b.job, Some(1.0), "{b:?}");
        assert_eq!(b.len, 421, "{b:?}");
        assert!((b.base.unwrap() - 238.0 / 421.0).abs() < 0.004, "{b:?}");
        assert!(b.consistent, "{b:?}");
    }

    pub fn paint_fill(strip: &Rgba, base: f64, job: f64) -> Rgba {
        let mut s = strip.clone();
        let w = s.w;
        let top = 17u32;
        let (l, lx0, lx1, r) = (458u32, 880u32, 1039u32, 1461u32);
        let set = |s: &mut Rgba, x: u32, y: u32, c: [u8; 3]| {
            let i = ((y * w + x) * 4) as usize;
            s.data[i..i + 3].copy_from_slice(&c);
        };
        let blen = lx0 - l - 1;
        let jlen = r - lx1 - 1;
        let bf = (base * blen as f64).round() as u32;
        let jf = (job * jlen as f64).round() as u32;
        for x in l + 1..lx0 {
            let filled = x >= lx0 - bf;
            set(&mut s, x, top, if filled { BLUE } else { GRAY });
            for y in top + 1..s.h {
                set(&mut s, x, y, if filled { [255, 173, 33] } else { [20, 18, 15] });
            }
        }
        for x in lx1 + 1..r {
            let filled = x <= lx1 + jf;
            set(&mut s, x, top, if filled { BLUE } else { GRAY });
            for y in top + 1..s.h {
                set(&mut s, x, y, if filled { [123, 222, 231] } else { [20, 18, 15] });
            }
        }
        s
    }

    #[test]
    fn painted_fills_roundtrip() {
        crate::skip_without_fixtures!();
        let base = fixture("rozero_bar_lv53.png");
        for (b, j) in [(0.0, 0.0), (0.001, 0.5), (0.25, 0.99), (0.5, 0.123), (0.999, 1.0)] {
            let s = paint_fill(&base, b, j);
            let r = read_bars(&s).unwrap();
            assert!((r.base.unwrap() - b).abs() < 0.0025, "{} {:?}", b, r);
            assert!((r.job.unwrap() - j).abs() < 0.0025, "{} {:?}", j, r);
            assert!(r.consistent, "{:?}", r);
        }
    }

    /// The chat input line covers x 0..=597 in the default layout (real capture of win0).
    fn cover_left(strip: &Rgba, until: u32) -> Rgba {
        let mut s = strip.clone();
        for y in 0..s.h {
            for x in 0..=until {
                let i = ((y * s.w + x) * 4) as usize;
                s.data[i..i + 3].copy_from_slice(&[20, 20, 20]);
            }
        }
        s
    }

    #[test]
    fn covered_base_bar_keeps_true_length() {
        crate::skip_without_fixtures!();
        let base = fixture("rozero_bar_lv53.png");
        let low = read_bars(&cover_left(&paint_fill(&base, 0.458, 0.5), 597)).unwrap();
        assert_eq!(low.len, 421);
        assert!((low.base.unwrap() - 0.458).abs() < 0.0025, "{:?}", low);
        assert!((low.job.unwrap() - 0.5).abs() < 0.0025, "{:?}", low);
        let high = read_bars(&cover_left(&paint_fill(&base, 0.9, 0.5), 597)).unwrap();
        assert_eq!(high.base, None, "Ende der Füllung verdeckt: {:?}", high);
        assert!(high.job.is_some());
        // Both halves covered at their outer ends: no frame column shows the length, the bar's
        // fixed length applies; a length learned for the client replaces it.
        let mut both = cover_left(&paint_fill(&base, 0.3, 0.2), 597);
        for y in 0..both.h {
            for x in 1300..both.w {
                let i = ((y * both.w + x) * 4) as usize;
                both.data[i..i + 3].copy_from_slice(&[20, 20, 20]);
            }
        }
        let b = read_bars(&both).unwrap();
        assert_eq!(b.len, NOMINAL_LEN);
        assert!((b.base.unwrap() - 0.3).abs() < 0.0025, "{:?}", b);
        assert!((b.job.unwrap() - 0.2).abs() < 0.0025, "{:?}", b);
        let other = b.with_len(500);
        assert!((other.job.unwrap() - 84.0 / 500.0).abs() < 1e-9, "{:?}", other);
    }

    #[test]
    fn the_line_ends_at_its_frame_not_at_a_grey_column() {
        crate::skip_without_fixtures!();
        // The translucent empty part of the Job bar comes within the line's grey at x 1381 of the
        // capture (over a dark map); the bar still ends at its real frame.
        let b = read_bars(&cover_left(&fixture("rozero_bar_lv53.png"), 597)).unwrap();
        assert_eq!(b.len, 421, "{:?}", b);
        assert_eq!(b.job_px, (158, 422));
    }

    #[test]
    fn a_covered_label_hides_its_side() {
        crate::skip_without_fixtures!();
        // Chat window over the left half of the label: the Job bar is read, the Base bar not,
        // however its covered pixels look.
        let strip = paint_fill(&fixture("rozero_bar_lv53.png"), 0.2, 0.4);
        for cover in [[20, 20, 20], [34, 34, 34], [24, 24, 165]] {
            let mut s = strip.clone();
            for y in 0..s.h {
                for x in 0..=950 {
                    let i = ((y * s.w + x) * 4) as usize;
                    s.data[i..i + 3].copy_from_slice(&cover);
                }
            }
            let b = read_bars(&s).unwrap_or_else(|| panic!("{cover:?}"));
            assert_eq!(b.base, None, "{cover:?}: {b:?}");
            assert!((b.job.unwrap() - 0.4).abs() < 0.0025, "{cover:?}: {b:?}");
        }
    }

    #[test]
    fn bar_wider_than_the_client() {
        crate::skip_without_fixtures!();
        // An 800 px client shows the middle of the strip: both bars run off the window.
        let strip = paint_fill(&fixture("rozero_bar_lv53.png"), 0.5, 0.25);
        let narrow = strip.crop(560, 0, 800, 24);
        let b = read_bars(&narrow).unwrap();
        assert_eq!(b.len, NOMINAL_LEN);
        assert!((b.base.unwrap() - 0.5).abs() < 0.0025 && (b.job.unwrap() - 0.25).abs() < 0.0025, "{b:?}");
        // A fill running off the window has no visible end.
        let full = paint_fill(&fixture("rozero_bar_lv53.png"), 1.0, 0.25).crop(560, 0, 800, 24);
        assert_eq!(read_bars(&full).unwrap().base, None);
    }

    #[test]
    fn rejects_non_bar() {
        let mut s = Rgba::new(1920, 24);
        for p in s.data.chunks_mut(4) {
            p.copy_from_slice(&[90, 80, 70, 255]);
        }
        assert_eq!(read_bars(&s), None);
    }

    #[test]
    fn header_lines() {
        assert_eq!(parse_header("Lv.53 I-Loot-Everything"), Some((53, "I-Loot-Everything".into())));
        assert_eq!(parse_header("Lv.66 Gregor_Kuzweilmann"), Some((66, "Gregor_Kuzweilmann".into())));
        assert_eq!(parse_header("Lv.66 Lisel_Hexe\n3256 / 3256 100%"), Some((66, "Lisel_Hexe".into())));
        assert_eq!(parse_header("3256 / 3256 100%"), None);
        assert_eq!(parse_header("Base Lv. 53"), None);
    }
}
