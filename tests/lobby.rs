//! The out-of-game detection on whole client frames: real captures of the title screen and of a
//! loading screen, and in-game clients of every size and colour setting composed from real
//! captures (see `support`), none of which may count as out of the game.

mod support;

use grindwatch::hud;
use grindwatch::imageops::load_png_rgba;
use grindwatch::lobby;
use support::render::{self, Depth16};
use support::*;

const SIZES: [(u32, u32); 6] = [(800, 600), (1024, 768), (1280, 720), (1366, 768), (1920, 1440), (2560, 1440)];

#[test]
fn title_and_loading_screens_under_every_colour_setting() {
    grindwatch::skip_without_fixtures!();
    let (title, loading) = (fixture("lobby_title.png"), fixture("lobby_loading.png"));
    for (name, t, l) in [
        ("32 bit", title.clone(), loading.clone()),
        ("16 bit", render::depth16(&title, Depth16::Rgb565Zero), render::depth16(&loading, Depth16::Rgb565Zero)),
        ("15 bit", render::depth16(&title, Depth16::Rgb555Zero), render::depth16(&loading, Depth16::Rgb555Zero)),
        ("softened", render::soften(&title, 0.1), render::soften(&loading, 0.1)),
    ] {
        assert!(lobby::out_of_game(&t), "title, {name}");
        assert!(hud::loading_bar(&l).is_some(), "loading bar, {name}");
        assert!(!lobby::out_of_game(&l), "loading screen, {name}");
    }
}

#[test]
fn in_game_clients_are_never_out_of_the_game() {
    grindwatch::skip_without_fixtures!();
    for index in 0..10 {
        for &(w, h) in &SIZES {
            let c = Client::compose(index, w, h, index % 3, index % 2 == 1);
            for (name, frame) in [
                ("32 bit", c.frame.clone()),
                ("16 bit", render::depth16(&c.frame, Depth16::Rgb565Replicate)),
                ("softened", render::soften(&c.frame, 0.1)),
            ] {
                assert!(lobby::hud_visible(&frame), "client {index} at {w}x{h}, {name}");
                assert!(!lobby::out_of_game(&frame), "client {index} at {w}x{h}, {name}");
                assert!(hud::loading_bar(&frame).is_none(), "client {index} at {w}x{h}, {name}");
            }
        }
    }
}

#[test]
fn in_game_without_hp_lines_or_exp_strip() {
    grindwatch::skip_without_fixtures!();
    // The basic info window closed and the EXP strip covered: the minimap's HUD still tells.
    let mut c = Client::compose(3, 1920, 1440, 0, false);
    let plain = filled(640, 60, [70, 60, 50]);
    paste(&mut c.frame, &plain, 0, 0);
    paste(&mut c.frame, &filled(1920, 24, [70, 60, 50]), 0, 1440 - 24);
    assert!(!lobby::out_of_game(&c.frame));
}

/// Full in-game captures from `GRINDWATCH_FRAMES` (a directory of PNGs, searched one level deep), when
/// set: none may count as out of the game.
#[test]
fn full_captures_from_env_are_in_game() {
    let Ok(dir) = std::env::var("GRINDWATCH_FRAMES") else { return };
    let mut files = Vec::new();
    for e in std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()) {
        let p = e.path();
        if p.is_dir() {
            files.extend(std::fs::read_dir(&p).unwrap().filter_map(|e| e.ok().map(|e| e.path())));
        } else {
            files.push(p);
        }
    }
    files.retain(|p| p.extension().is_some_and(|x| x == "png"));
    files.sort();
    assert!(!files.is_empty(), "no PNG in {dir}");
    for path in files {
        let frame = load_png_rgba(&path).unwrap();
        assert!(!lobby::out_of_game(&frame), "{}", path.display());
    }
}
