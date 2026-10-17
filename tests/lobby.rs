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

/// The classic look has neither the Zero look's HP lines nor a map box: the sword and potion
/// toggles tell it is in the game, wherever the player put them. Zantetzu's client (1920 x 993,
/// 17.10.2026 22:44, Mjolnir Dead Pit) had them under the hotkey bar a third of the way in from the
/// left, far from the minimap, and his hunting character showed "Nicht im Spiel": in a dark cave
/// the corner holds nothing the HUD checks know. (Over a bright floor, as the market's paving, the
/// corner shows outlined squares enough that it never looked like a loading screen.) The engine
/// looks for them anywhere (`hud::toggles_anywhere`) and then where they were (`hud::toggles_near`).
#[test]
fn classic_look_toggles_are_found_wherever_they_are() {
    grindwatch::skip_without_fixtures!();
    let classic = fixture("markt_vollbild_klassisch.png");
    let icon = hud::find_autohunt_icon(&classic).expect("toggles beside the quest list");
    assert_eq!(icon.state, hud::AutoHunt::Off);
    assert_eq!(hud::toggles_anywhere(&classic), Some(icon));
    assert_eq!(hud::toggles_near(&classic, (icon.x, icon.y)), Some(icon));
    // Moved to the top a third of the way in, over the market's paving.
    let (pw, ph) = (icon.size * 3, icon.size + 8);
    let mut moved = classic.clone();
    paste(&mut moved, &filled(pw, ph, [70, 60, 50]), icon.x as i32 - 4, icon.y as i32 - 4);
    paste(&mut moved, &classic.crop(icon.x as i32 - 4, icon.y as i32 - 4, pw, ph), 550, 40);
    assert_eq!(hud::find_autohunt_icon(&moved), None, "nothing beside the minimap");
    let found = hud::toggles_anywhere(&moved).expect("toggles found where they are");
    assert_eq!((found.x, found.y, found.state), (554, 44, hud::AutoHunt::Off));
    assert_eq!(hud::toggles_near(&moved, (found.x, found.y)), Some(found));
    assert_eq!(hud::toggles_near(&moved, (found.x + 5, found.y - 4)), Some(found), "a few pixels off");
    assert_eq!(hud::toggles_near(&moved, (icon.x, icon.y)), None, "not where they were before");
    // Zantetzu's case: a dark cave of his size, only the Basic Information window and the minimap
    // of the classic picture, autohunt on (the Zero look's blue toggles); and the toggles at the
    // bottom left, where no player keeps them so far.
    let zero = fixture("hud_win0.png");
    let on = hud::find_autohunt_icon(&zero).expect("toggles of hud_win0");
    assert_eq!(on.state, hud::AutoHunt::On);
    let pair = zero.crop(on.x as i32 - 4, on.y as i32 - 4, pw, ph);
    for (x, y) in [(550, 40), (8, 993 - ph as i32 - 8)] {
        let mut cave = filled(1920, 993, [58, 40, 30]);
        paste(&mut cave, &classic.crop(0, 0, 220, 120), 0, 0);
        paste(&mut cave, &classic.crop(1920 - 150, 0, 150, 165), 1920 - 150, 0);
        paste(&mut cave, &pair, x, y);
        assert!(hud::is_loading_screen(&cave) && lobby::out_of_game(&cave), "the corner alone shows no HUD, at {x},{y}");
        let found = hud::toggles_anywhere(&cave).unwrap_or_else(|| panic!("toggles at {x},{y}"));
        assert_eq!((found.x, found.y, found.state), (x as u32 + 4, y as u32 + 4, hud::AutoHunt::On), "at {x},{y}");
        assert_eq!(hud::toggles_near(&cave, (found.x, found.y)), Some(found), "at {x},{y}");
    }
    // The title and the loading screen show none anywhere.
    for name in ["lobby_title.png", "lobby_loading.png"] {
        assert_eq!(hud::toggles_anywhere(&fixture(name)), None, "{name}");
    }
}

/// The sheet of a diagnostic picture says which parts of the HUD are to be seen: in the classic
/// market picture the Basic Information window and the toggles beside the quest list, no Zero
/// header, HP lines or map box; in the dark cave with the toggles moved, the toggles only away from
/// the minimap, and that the corner alone counts it out of the game.
#[test]
fn the_diagnostic_sheet_tells_what_each_check_sees() {
    grindwatch::skip_without_fixtures!();
    let classic = fixture("markt_vollbild_klassisch.png");
    let sheet = lobby::explain(&classic).join("\n");
    for want in [
        "Bild 1920 x 1440",
        "Zero-Kopfzeile (Lv. und Name aus den Pixeln): nicht lesbar",
        "Zero-HP/SP-Zeilen oben links: HP nicht lesbar, SP nicht lesbar",
        "Zero-Map-Kasten unter der Minimap: nicht gefunden",
        "Klassisches Basic-Information-Fenster: bei x ",
        "Autohunt-Knöpfe neben der Minimap: bei x 1527 y 185, aus",
        "Autohunt-Knöpfe irgendwo im Bild: bei x 1527 y 185, aus",
        "Ohne gemerkte Stellen: Ladebild nein, außerhalb des Spiels nein",
    ] {
        assert!(sheet.contains(want), "{want}\n{sheet}");
    }
    let zero = fixture("hud_win0.png");
    let on = hud::find_autohunt_icon(&zero).unwrap();
    let mut cave = filled(1920, 993, [58, 40, 30]);
    paste(&mut cave, &classic.crop(0, 0, 220, 120), 0, 0);
    paste(&mut cave, &zero.crop(on.x as i32 - 4, on.y as i32 - 4, 105, 43), 550, 40);
    let sheet = lobby::explain(&cave).join("\n");
    for want in ["Autohunt-Knöpfe neben der Minimap: nicht gefunden", "Autohunt-Knöpfe irgendwo im Bild: bei x 554 y 44, an", "Ohne gemerkte Stellen: Ladebild ja, außerhalb des Spiels ja"] {
        assert!(sheet.contains(want), "{want}\n{sheet}");
    }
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
