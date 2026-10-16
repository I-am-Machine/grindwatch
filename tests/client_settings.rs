//! Every pixel reader under the client and Windows settings a player can choose: client sizes
//! from 800x600 to 3840x2160, 16-bit colour, softened edges (anti-aliasing, texture filtering),
//! Windows display scaling of the DPI-unaware client, and exclusive fullscreen.
//!
//! The frames are built from real 1920x1440 captures (see `support`). Under settings the readers
//! must handle, they have to return exactly what the original layout shows; under settings that
//! make the picture unreadable, they may only return nothing or the right value, never a wrong
//! one, and `display::inspect` has to name the reason.

mod support;

use grindwatch::display::{self, Problem};
use grindwatch::hud::{self, AutoHunt};
use grindwatch::imageops::{load_png_rgba, Rgba};
use grindwatch::minimap;
use grindwatch::mobbars::{self, Pixels};
use grindwatch::rozero::{self, Bars};
use grindwatch::vitals::{self, Vital};
use grindwatch::{chatbox, inventory, names, portrait, TextLine};
use support::render::{self, Depth16};
use support::*;

/// Client sizes the game's setup offers on common monitors.
const SIZES: [(u32, u32); 11] = [
    (800, 600),
    (1024, 768),
    (1280, 720),
    (1280, 1024),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (1920, 1200),
    (1920, 1440),
    (2560, 1440),
    (3840, 2160),
];

/// Everything the tracker reads from one client frame, cropped the way the engine crops it.
#[derive(Debug, Clone)]
struct Reading {
    header: Option<(u32, String)>,
    /// The header from its pixels alone, no OCR (`names::read_header_exact`).
    header_exact: Option<(u32, String)>,
    hp: Option<Vital>,
    sp: Option<Vital>,
    bars: Option<Bars>,
    map_box: Option<(i32, i32, u32, u32)>,
    autohunt: Option<AutoHunt>,
    loading: bool,
    position: Option<u64>,
    /// The coordinates under the minimap.
    coords: Option<(u16, u16)>,
    chat: Option<(i32, i32, u32, u32)>,
    chat_exp: Option<bool>,
    weight: Option<(u32, u32)>,
    portrait: Option<Rgba>,
    mobs: Vec<mobbars::Bar>,
}

/// The coordinates under the minimap in the ten `hud_win<i>.png` captures, and where they and
/// the magnifier before them stand in it.
const HUD_COORDS: [(u16, u16); 10] = [(55, 158), (211, 44), (199, 197), (24, 217), (87, 204), (71, 70), (94, 250), (14, 218), (38, 51), (209, 44)];
const COORDS_AREA: (i32, i32, u32, u32) = (296, 142, 72, 16);

/// The OCR result for the name line of client `index`, for a picture stretched by `scale`.
fn name_ocr(index: usize, scale: f32) -> Vec<TextLine> {
    let (name, level) = name_of(index);
    vec![TextLine { text: format!("Lv.{level} {name}"), x: 47.0 * scale, y: 5.0 * scale, w: 193.0 * scale, h: 14.0 * scale }]
}

fn read(frame: &Rgba, index: usize, scale: f32) -> Reading {
    let (w, h) = (frame.w, frame.h);
    let header = frame.crop(0, 0, rozero::HEADER.0.min(w), rozero::HEADER.1.min(h));
    let (hp, sp) = vitals::read_vitals(&frame.crop(0, 0, vitals::AREA.0.min(w), vitals::AREA.1.min(h)));
    let strip = frame.crop(0, h as i32 - rozero::STRIP_H as i32, w, rozero::STRIP_H);
    let chat = chatbox::find_chat_box(frame);
    Reading {
        header: names::read_header(&header, &name_ocr(index, scale)),
        header_exact: names::read_header_exact(&header),
        hp,
        sp,
        bars: rozero::read_bars(&strip),
        map_box: hud::map_label_box(frame),
        autohunt: hud::autohunt_state(frame),
        loading: hud::is_loading_screen(frame),
        position: hud::position_signature(frame),
        coords: minimap::coordinates(frame).map(|(_, xy)| xy),
        chat_exp: chat.map(|(x, y, cw, ch)| chatbox::has_exp_lines(&frame.crop(x, y, cw, ch))),
        chat,
        weight: inventory::read_weight(frame),
        portrait: portrait::from_equip_window(frame),
        mobs: mobbars::find_bars(&Pixels::packed(&frame.data, w, h, false)),
    }
}

/// What a composed client shows, from its layout and the known content of the captures.
struct Expected {
    header: (u32, String),
    hp: Option<Vital>,
    sp: Option<Vital>,
    bars: Option<(Option<f64>, Option<f64>)>,
    map_box: Option<(i32, i32, u32, u32)>,
    autohunt: Option<AutoHunt>,
    position: Option<u64>,
    /// The coordinates the HUD shows, and whether nothing covers them.
    coords: ((u16, u16), bool),
    chat: Option<(i32, i32, u32, u32)>,
    chat_exp: bool,
    weight: Option<(u32, u32)>,
    /// The equipment window is fully visible (else it may or may not be read).
    portrait: bool,
    /// Monster bars (x, y, fill) and whether each is fully visible.
    mobs: Vec<(i32, i32, f32, bool)>,
}

/// Readings of the same client in the original layout (1920x1440, chat lifted): the HP line of
/// clients without a captured SP line and the position signature have no independent truth, so
/// other layouts are compared with these.
fn reference(index: usize) -> Reading {
    let r = read(&Client::compose(index, 1920, 1440, index % 3, true).frame, index, 1.0);
    let (name, level) = name_of(index);
    assert_eq!(r.header, Some((level, name.to_string())), "client {index}");
    assert_eq!(r.header_exact, Some((level, name.to_string())), "client {index}");
    if let Some(&(_, hp, sp)) = VITALS.iter().find(|v| v.0 == index) {
        assert_eq!((r.hp, r.sp), (Some(Vital { cur: hp.0, max: hp.1 }), Some(Vital { cur: sp.0, max: sp.1 })), "client {index}");
    }
    assert!(r.position.is_some(), "client {index}");
    r
}

fn vital((cur, max): (u32, u32)) -> Option<Vital> {
    Some(Vital { cur, max })
}

fn expected(c: &Client, reference: &Reading) -> Expected {
    let (name, level) = name_of(c.index);
    let vitals = VITALS.iter().find(|v| v.0 == c.index);
    let hud = c.place(Piece::Hud);
    let (mx, my, mw, mh) = MAP_TEXT;
    let map_area = c.area(Piece::Hud, mx - 3, my - 3, mw + 6, mh + 6);
    let (cx, cy, cw, ch) = CHATS[c.chat].1;
    let chat = c.area(Piece::Chat, cx - 1, cy - 1, cw + 14, ch + 2);
    let inv = c.area(Piece::Inventory, 140, 140, 140, 45);
    let equip = c.place(Piece::Equipment);
    let mobs = CAMERA_BARS
        .iter()
        .map(|&(x, y, fill)| {
            let bar = c.area(Piece::Camera, x as i32 - 2, y as i32 - 2, mobbars::BAR_W + 4, mobbars::BAR_H + 4);
            (bar.x + 2, bar.y + 2, fill, c.clear(Piece::Camera, bar))
        })
        .collect();
    Expected {
        header: (level, name.to_string()),
        hp: vitals.map_or(reference.hp, |v| vital(v.1)),
        sp: vitals.map_or(reference.sp, |v| vital(v.2)),
        bars: expected_bars(c.frame.w, c.strip_cover(), BAR_FILLED),
        map_box: c.clear(Piece::Hud, map_area).then_some((hud.x + mx, my, mw, mh)),
        autohunt: Some(if AUTOHUNT_ON[c.index] { AutoHunt::On } else { AutoHunt::Off }),
        position: reference.position,
        coords: (HUD_COORDS[c.index], c.clear(Piece::Hud, c.area(Piece::Hud, COORDS_AREA.0, COORDS_AREA.1, COORDS_AREA.2, COORDS_AREA.3))),
        chat: c.clear(Piece::Chat, chat).then(|| (c.place(Piece::Chat).x + cx, c.place(Piece::Chat).y + cy, cw, ch)),
        chat_exp: CHATS[c.chat].2,
        weight: c.clear(Piece::Inventory, inv).then_some(WEIGHT),
        portrait: c.clear(Piece::Equipment, equip),
        mobs,
    }
}

/// How strictly a reading is held to the expectation.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Must {
    /// Exactly the expected values (a hidden element may be missing).
    Read,
    /// The expected value or nothing; positions scaled by the given factor.
    NotMisread(f32),
}

/// Same rectangle after scaling `want` by `s` (a pixel or two of rounding per side).
fn same_place(got: (i32, i32, u32, u32), want: (i32, i32, u32, u32), s: f32) -> bool {
    let near = |a: f32, b: f32| (a - b).abs() <= 2.0 + s;
    near(got.0 as f32, want.0 as f32 * s) && near(got.1 as f32, want.1 as f32 * s) && near(got.2 as f32, want.2 as f32 * s) && near(got.3 as f32, want.3 as f32 * s)
}

fn check(r: &Reading, e: &Expected, must: Must, what: &str) {
    let strict = must == Must::Read;
    let scale = if let Must::NotMisread(s) = must { s } else { 1.0 };
    let ok_or_none = |ok: bool, missing: bool| if strict { ok } else { ok || missing };

    assert!(ok_or_none(r.header.as_ref() == Some(&e.header), r.header.is_none()), "{what}: header {:?}", r.header);
    assert!(ok_or_none(r.header_exact.as_ref() == Some(&e.header), r.header_exact.is_none()), "{what}: header from the pixels {:?}", r.header_exact);
    assert!(ok_or_none(r.hp == e.hp, r.hp.is_none()), "{what}: HP {:?}, expected {:?}", r.hp, e.hp);
    assert!(ok_or_none(r.sp == e.sp, r.sp.is_none()), "{what}: SP {:?}, expected {:?}", r.sp, e.sp);
    let share_ok = |got: Option<f64>, want: Option<f64>| match (got, want) {
        (Some(g), Some(w)) => (g - w).abs() < 1e-9,
        (None, None) => true,
        (None, Some(_)) => !strict,
        (Some(_), None) => false,
    };
    match (r.bars, e.bars) {
        (Some(b), Some((base, job))) => {
            assert!(share_ok(b.base, base) && share_ok(b.job, job), "{what}: bars {:?}, expected {:?}", b, (base, job));
            if strict {
                assert_eq!(b.len, BAR_HALF, "{what}: {:?}", b);
                assert!(b.consistent, "{what}: {:?}", b);
            }
        }
        (None, Some(_)) => assert!(!strict, "{what}: EXP strip not read"),
        (Some(b), None) => assert!(b.base.is_none() && b.job.is_none(), "{what}: EXP strip read from a hidden strip: {:?}", b),
        (None, None) => {}
    }
    let place_ok = |got: Option<(i32, i32, u32, u32)>, want: Option<(i32, i32, u32, u32)>| match (got, want) {
        (Some(g), Some(w)) => if strict { g == w } else { same_place(g, w, scale) },
        (None, Some(_)) => !strict,
        (Some(_), None) => false,
        (None, None) => true,
    };
    assert!(place_ok(r.map_box, e.map_box), "{what}: map box {:?}, expected {:?}", r.map_box, e.map_box);
    assert!(ok_or_none(r.autohunt == e.autohunt, r.autohunt.is_none()), "{what}: autohunt {:?}", r.autohunt);
    if strict {
        assert!(!r.loading, "{what}: taken for a loading screen");
        assert!(r.position.is_some(), "{what}: no position signature");
    }
    // The coordinates: right or nothing, and read wherever nothing covers them.
    assert!(r.coords.is_none() || r.coords == Some(e.coords.0), "{what}: coordinates {:?}, expected {:?}", r.coords, e.coords.0);
    if strict && e.coords.1 {
        assert_eq!(r.coords, Some(e.coords.0), "{what}: coordinates not read");
    }
    assert!(place_ok(r.chat, e.chat), "{what}: chat box {:?}, expected {:?}", r.chat, e.chat);
    if r.chat.is_some() {
        assert_eq!(r.chat_exp, Some(e.chat_exp), "{what}: EXP lines in the chat");
    }
    match e.weight {
        Some(_) => assert!(ok_or_none(r.weight == e.weight, r.weight.is_none()), "{what}: weight {:?}", r.weight),
        None => assert_eq!(r.weight, None, "{what}: weight from a hidden inventory"),
    }
    match (&r.portrait, e.portrait) {
        (None, true) => assert!(!strict, "{what}: no portrait from the equipment window"),
        (Some(p), _) => {
            // Background keyed out at the corners, the face opaque.
            assert_eq!((p.w, p.h), (portrait::SIZE, portrait::SIZE), "{what}");
            assert!(p.px(0, 0)[3] == 0 && p.px(portrait::SIZE - 1, 0)[3] == 0, "{what}: portrait background not keyed out");
            assert_eq!(p.px(portrait::SIZE / 2, portrait::SIZE * 3 / 5)[3], 255, "{what}: portrait face not opaque");
        }
        _ => {}
    }
    for b in &r.mobs {
        let (bx, by) = (b.x as f32, b.y as f32);
        let known = e.mobs.iter().any(|&(x, y, fill, _)| (bx - x as f32 * scale).abs() <= 2.0 + scale && (by - y as f32 * scale).abs() <= 2.0 + scale && (b.fill - fill).abs() < 0.03);
        assert!(known, "{what}: monster bar {:?} that is not there", b);
    }
}

/// Monster bars must be found exactly where the camera shows them fully.
fn check_mobs_found(r: &Reading, e: &Expected, what: &str) {
    for &(x, y, fill, clear) in &e.mobs {
        if clear {
            let found = r.mobs.iter().any(|b| b.x as i32 == x && b.y as i32 == y && (b.fill - fill).abs() < 0.03);
            assert!(found, "{what}: monster bar at {x},{y} not found in {:?}", r.mobs);
        }
    }
}

/// The equipment portrait must be the same as read from one of the original captures.
fn check_portrait_same(r: &Reading, e: &Expected, originals: &[Rgba], what: &str) {
    if e.portrait {
        let p = r.portrait.as_ref().unwrap_or_else(|| panic!("{what}: no portrait"));
        assert!(originals.iter().any(|o| o.data == p.data), "{what}: portrait differs from the originals");
    }
}

/// Portraits of the two equipment windows in the captures: the equipment window piece, and the
/// one open in the camera capture (another character's).
fn original_portraits() -> Vec<Rgba> {
    ["portrait_equip0.png", "mobbars_brutalus.png"].iter().map(|n| portrait::from_equip_window(&fixture(n)).unwrap()).collect()
}

#[test]
fn every_client_size_reads_like_the_original() {
    grindwatch::skip_without_fixtures!();
    let originals = original_portraits();
    for index in 0..NAMES.len() {
        let reference = reference(index);
        for &(w, h) in &SIZES {
            let c = Client::compose(index, w, h, index % 3, index % 2 == 1);
            let what = format!("client {index} at {w}x{h}");
            let r = read(&c.frame, index, 1.0);
            let e = expected(&c, &reference);
            check(&r, &e, Must::Read, &what);
            check_mobs_found(&r, &e, &what);
            check_portrait_same(&r, &e, &originals, &what);
            assert_eq!(r.position, e.position, "{what}: position signature");
            assert_eq!(display::inspect(&c.frame), None, "{what}");
            assert_eq!(display::ui_scale(&c.frame).map(|s| s == 1.0), e.bars.map(|_| true), "{what}: UI scale");
        }
    }
}

#[test]
fn exp_strip_at_every_width() {
    grindwatch::skip_without_fixtures!();
    let shares = [(0.0, 0.0), (0.05, 0.95), (0.3, 0.6), (287.0 / 421.0, 158.0 / 421.0), (0.9, 0.2), (1.0, 1.0)];
    for (base, job) in shares {
        let strip = painted_strip(base, job);
        let filled = ((base * BAR_HALF as f64).round() as u32, (job * BAR_HALF as f64).round() as u32);
        for w in [800, 1000, 1004, 1024, 1152, 1280, 1366, 1600, 1680, 1920, 2560, 3840] {
            for chat_up in [false, true] {
                let c = Client::compose_with_strip(4, w, 600, 0, chat_up, &strip);
                let want = expected_bars(w, c.strip_cover(), filled);
                for (name, frame) in [
                    ("32 bit", c.frame.clone()),
                    ("16 bit", render::depth16(&c.frame, Depth16::Rgb565Zero)),
                    ("softened", render::soften(&c.frame, 0.10)),
                ] {
                    let what = format!("{base:.3}/{job:.3} at width {w}, chat {}, {name}", if chat_up { "up" } else { "down" });
                    let got = rozero::read_bars(&frame.crop(0, frame.h as i32 - 24, w, 24));
                    match (got, want) {
                        (Some(b), Some((wb, wj))) => {
                            assert_eq!((b.base, b.job), (wb, wj), "{what}: {:?}", b);
                            assert_eq!(b.len, BAR_HALF, "{what}");
                            assert!(b.consistent, "{what}: {:?}", b);
                        }
                        (got, want) => assert_eq!(got.map(|b| (b.base, b.job)), want, "{what}"),
                    }
                }
            }
        }
    }
}

#[test]
fn colour_depth_16_bit_reads_like_32_bit() {
    grindwatch::skip_without_fixtures!();
    for (index, (w, h)) in [(0, (1280, 720)), (3, (1920, 1080)), (6, (2560, 1440)), (9, (1600, 900)), (2, (1024, 768))] {
        let reference = reference(index);
        let c = Client::compose(index, w, h, index % 3, true);
        let e = expected(&c, &reference);
        for mode in [Depth16::Rgb565Zero, Depth16::Rgb565Replicate, Depth16::Rgb555Zero] {
            let what = format!("client {index} at {w}x{h}, {mode:?}");
            let frame = render::depth16(&c.frame, mode);
            let r = read(&frame, index, 1.0);
            check(&r, &e, Must::Read, &what);
            if e.portrait {
                assert!(r.portrait.is_some(), "{what}: no portrait");
            }
            assert_eq!(display::inspect(&frame), None, "{what}");
        }
    }
}

#[test]
fn softened_edges_read_like_sharp_ones() {
    grindwatch::skip_without_fixtures!();
    for (index, (w, h)) in [(1, (1280, 1024)), (4, (1920, 1080)), (7, (2560, 1440)), (0, (1366, 768))] {
        let reference = reference(index);
        let c = Client::compose(index, w, h, index % 3, index % 2 == 0);
        let e = expected(&c, &reference);
        let what = format!("client {index} at {w}x{h}, softened");
        let frame = render::soften(&c.frame, 0.10);
        let r = read(&frame, index, 1.0);
        check(&r, &e, Must::Read, &what);
        assert_eq!(display::inspect(&frame), None, "{what}");
    }
}

#[test]
fn blurred_pictures_are_never_misread() {
    grindwatch::skip_without_fixtures!();
    for (index, (w, h)) in [(5, (1920, 1080)), (8, (1280, 960)), (6, (1600, 900))] {
        let reference = reference(index);
        let c = Client::compose(index, w, h, index % 3, true);
        let e = expected(&c, &reference);
        for amount in [0.25, 0.4] {
            let what = format!("client {index} at {w}x{h}, blurred {amount}");
            let frame = render::soften(&c.frame, amount);
            check(&read(&frame, index, 1.0), &e, Must::NotMisread(1.0), &what);
            let frame = render::depth16(&frame, Depth16::Rgb565Zero);
            check(&read(&frame, index, 1.0), &e, Must::NotMisread(1.0), &format!("{what}, 16 bit"));
        }
    }
}

#[test]
fn stretched_clients_are_reported_not_misread() {
    grindwatch::skip_without_fixtures!();
    for (index, (w, h)) in [(0, (1280, 960)), (3, (1600, 900)), (6, (1920, 1080)), (9, (1024, 768))] {
        let reference = reference(index);
        for chat_up in [false, true] {
            let c = Client::compose(index, w, h, index % 3, chat_up);
            let e = expected(&c, &reference);
            for scale in [1.25f32, 1.5, 1.75, 2.0] {
                let what = format!("client {index} at {w}x{h} stretched to {}%, chat {}", scale * 100.0, if chat_up { "up" } else { "down" });
                let frame = render::stretch(&c.frame, scale);
                check(&read(&frame, index, scale), &e, Must::NotMisread(scale), &what);
                // The scale is measured on the strip label, as long as it shows.
                let want = e.bars.map(|_| Problem::Stretched { percent: (scale * 100.0).round() as u32 });
                assert_eq!(display::inspect(&frame), want, "{what}");
                let soft16 = render::depth16(&render::soften(&frame, 0.1), Depth16::Rgb565Replicate);
                check(&read(&soft16, index, scale), &e, Must::NotMisread(scale), &format!("{what}, 16 bit, softened"));
                assert_eq!(display::inspect(&soft16), want, "{what}, 16 bit, softened");
            }
        }
    }
}

#[test]
fn fullscreen_capture_is_reported() {
    grindwatch::skip_without_fixtures!();
    let reference = reference(0);
    let c = Client::compose(0, 1280, 960, 0, true);
    let e = expected(&c, &reference);
    for frame in [filled(1920, 1440, [0, 0, 0]), filled(1280, 960, [0, 0, 0]), filled(1024, 768, [12, 12, 12])] {
        let what = format!("blank {}x{}", frame.w, frame.h);
        assert_eq!(display::inspect(&frame), Some(Problem::NoPicture), "{what}");
        let r = read(&frame, 0, 1.0);
        check(&r, &e, Must::NotMisread(1.0), &what);
        assert!(r.header.is_none() && r.header_exact.is_none() && r.hp.is_none() && r.bars.is_none() && r.map_box.is_none() && r.chat.is_none() && r.weight.is_none(), "{what}: {r:?}");
        assert!(r.loading, "{what}");
    }
    // A teleport fade is black too, but the HUD is still drawn: not a capture problem.
    let mut fade = filled(1280, 960, [3, 3, 5]);
    paste(&mut fade, &fixture("hud_win0.png"), 1280 - 440, 0);
    assert_eq!(display::inspect(&fade), None);
    assert!(hud::is_loading_screen(&fade));
}

#[test]
fn problems_are_explained_in_german() {
    let full = Problem::NoPicture;
    assert!(full.summary().contains("Vollbild"));
    assert!(full.remedy().contains("Fenstermodus"));
    let dpi = Problem::Stretched { percent: 150 };
    assert!(dpi.summary().contains("150 %"));
    assert!(dpi.remedy().contains("hoher DPI-Skalierung") && dpi.remedy().contains("100 %"));
}

/// Runs the readers over full client captures, untouched and under the simulated settings, when
/// `GRINDWATCH_FRAMES` names a directory of `win<i>.png` captures (1920x1440, e.g. the tracker's
/// `debug` folder). Nothing to do without it.
#[test]
fn full_captures_from_env() {
    let Ok(dir) = std::env::var("GRINDWATCH_FRAMES") else { return };
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("win") && n.to_string_lossy().ends_with(".png"))).collect();
    files.sort();
    assert!(!files.is_empty(), "no win*.png in {dir}");
    for path in files {
        let frame = load_png_rgba(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let native = read(&frame, 0, 1.0);
        assert!(native.bars.is_some() && native.map_box.is_some() && native.autohunt.is_some(), "{name}: {native:?}");
        assert_eq!(display::inspect(&frame), None, "{name}");
        let same = |r: &Reading, what: &str| {
            assert_eq!((r.hp, r.sp), (native.hp, native.sp), "{name} {what}");
            assert_eq!(r.bars.map(|b| (b.base, b.job, b.len)), native.bars.map(|b| (b.base, b.job, b.len)), "{name} {what}");
            assert_eq!((r.map_box, r.autohunt, r.chat, r.weight), (native.map_box, native.autohunt, native.chat, native.weight), "{name} {what}");
            assert_eq!(r.coords, native.coords, "{name} {what}: coordinates");
            assert_eq!(r.portrait.is_some(), native.portrait.is_some(), "{name} {what}");
        };
        for mode in [Depth16::Rgb565Zero, Depth16::Rgb565Replicate, Depth16::Rgb555Zero] {
            same(&read(&render::depth16(&frame, mode), 0, 1.0), &format!("{mode:?}"));
        }
        same(&read(&render::soften(&frame, 0.1), 0, 1.0), "softened");
        let e = Expected {
            header: (0, String::new()),
            hp: native.hp,
            sp: native.sp,
            bars: native.bars.map(|b| (b.base, b.job)),
            map_box: native.map_box,
            autohunt: native.autohunt,
            position: native.position,
            coords: (native.coords.unwrap_or_default(), false),
            chat: native.chat,
            chat_exp: native.chat_exp.unwrap_or(false),
            weight: native.weight,
            portrait: false,
            mobs: native.mobs.iter().map(|b| (b.x as i32, b.y as i32, b.fill, true)).collect(),
        };
        for scale in [1.25f32, 1.5] {
            let stretched = render::stretch(&frame, scale);
            let what = format!("{name} stretched {scale}");
            // No OCR text is known for these captures; the name line is checked on the fixtures.
            // From the pixels alone a stretched line is no name at all.
            let r = read(&stretched, 0, scale);
            assert_eq!(r.header_exact, None, "{what}");
            let r = Reading { header: None, ..r };
            check(&r, &e, Must::NotMisread(scale), &what);
            assert_eq!(display::inspect(&stretched), Some(Problem::Stretched { percent: (scale * 100.0) as u32 }), "{what}");
        }
        println!("{name}: bars {:?}, map {:?}, autohunt {:?}, chat {:?}, weight {:?}, HP {:?}, SP {:?}, monster bars {}", native.bars.map(|b| (b.base, b.job)), native.map_box, native.autohunt, native.chat, native.weight, native.hp, native.sp, native.mobs.len());
    }
}
