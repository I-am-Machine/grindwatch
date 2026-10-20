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

/// `frame` with every colour times `k`, as the fade around a teleport lays it over the picture.
fn dimmed(frame: &grindwatch::imageops::Rgba, k: f32) -> grindwatch::imageops::Rgba {
    let mut out = frame.clone();
    for p in out.data.chunks_exact_mut(4) {
        for c in &mut p[..3] {
            *c = (*c as f32 * k).round() as u8;
        }
    }
    out
}

/// The fade around a teleport (autohunt teleports all the time) dims the whole picture, the HUD
/// with it, before it is black: from about 0.8 of the light down no HUD check found anything, and
/// every one of these pictures counted as a lobby screen as long as it was lighter than the black
/// fade. A full scan that caught one made the character be confirmed again ("Name nach einem
/// Lobby-Bild noch nicht bestätigt", the market reading off for 4 s): Zantetzu's hunting
/// characters on 17.10.2026, in caves in the classic look every few minutes, on Geffen Field in
/// the Zero look too. Real in-game captures of both looks, bright and dark, and composed clients
/// of every size: none of them dimmed may count as out of the game; the title still does.
#[test]
fn the_teleport_fade_is_no_lobby_screen() {
    grindwatch::skip_without_fixtures!();
    // Zantetzu's case: a dark cave, the classic look's Basic Information window and minimap,
    // the autohunt toggles under the hotkey bar a third of the way in.
    let classic = fixture("markt_vollbild_klassisch.png");
    let zero = fixture("hud_win0.png");
    let on = hud::find_autohunt_icon(&zero).expect("toggles of hud_win0");
    let mut cave = filled(1920, 993, [58, 40, 30]);
    paste(&mut cave, &classic.crop(0, 0, 220, 120), 0, 0);
    paste(&mut cave, &classic.crop(1920 - 150, 0, 150, 165), 1920 - 150, 0);
    paste(&mut cave, &zero.crop(on.x as i32 - 4, on.y as i32 - 4, on.size * 3, on.size + 8), 550, 40);
    let mut frames = vec![("Höhle klassisch".to_string(), cave)];
    for name in ["markt_vollbild_klassisch.png", "markt_vollbild_zero.png", "jagd_autohunt_sograt_1.png", "jagd_autohunt_sograt_2.png"] {
        frames.push((name.to_string(), fixture(name)));
    }
    for &(w, h) in &[(1024, 768), (1920, 1440)] {
        frames.push((format!("Client 3 {w}x{h}"), Client::compose(3, w, h, 0, false).frame));
    }
    for (name, frame) in &frames {
        // In the game at full light (the cave by its toggles away from the corner, as the engine
        // looks for them).
        assert!(!lobby::out_of_game(frame) || hud::toggles_anywhere(frame).is_some(), "{name}");
        for k in [0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.3, 0.2] {
            let d = dimmed(frame, k);
            assert!(hud::dimmed(&d), "{name} at {k}");
            assert!(!lobby::out_of_game(&d), "{name} at {k}");
        }
        assert!(!hud::dimmed(frame), "{name}");
    }
    // Lobby screens are never dimmed for long: the title shows white.
    let title = fixture("lobby_title.png");
    assert!(!hud::dimmed(&title) && lobby::out_of_game(&title));
}

/// The pictures the trackers sent by themselves on 18.10.2026 between 01:05 and 01:35 because they
/// had taken them for a lobby screen for a moment (`diagreport`): every one a picture of the
/// teleport fade, the whole game dimmed with its HUD, only the mouse pointer still white. Zantetzu's
/// two clients in the Zero look (1920 x 993; brightness 35 and 81, one nearly black), a classic
/// look client hunting in Nordfeld Cave 2F, a client of 1920 x 1080. None may be out of the game;
/// Zantetzu's daily picture of the same evening, undimmed, is no fade.
#[test]
fn the_real_teleport_fades_of_18_10_are_no_lobby_screens() {
    grindwatch::skip_without_fixtures!();
    for name in ["blende_teleport_zero_dunkel.png", "blende_teleport_zero_hell.png", "blende_teleport_fast_schwarz.png", "blende_teleport_klassisch.png", "blende_teleport_1080.png"] {
        let f = fixture(name);
        assert!(hud::dimmed(&f), "{name}");
        assert!(!lobby::out_of_game(&f), "{name}");
    }
    let day = fixture("jagd_knoepfe_verschoben_zero.png");
    assert!(!hud::dimmed(&day) && !lobby::out_of_game(&day));
}

/// A window larger than the picture the game draws into it is white at its edge, and the white
/// stays white through the teleport fade: 22 pictures of the fade from four PCs (18./19.10.2026,
/// 1.3.198 to 1.3.214) counted as a lobby screen for it. Three of them, with 8 columns at the
/// right (1920 x 993), 35 rows at the bottom (1920 x 1113) and 5 columns at the right
/// (1920 x 1080): fades, none out of the game. The daily picture of the first window, with the same
/// edge: no fade. The real fades of 18.10. given such an edge: still fades.
#[test]
fn the_white_edge_of_a_larger_window_stays_out_of_the_fade() {
    grindwatch::skip_without_fixtures!();
    for (name, edges) in [("diag_blende_rand_rechts.png", RAND_RECHTS), ("diag_blende_rand_unten.png", RAND_UNTEN), ("diag_blende_rand_5px.png", RAND_5PX)] {
        let f = fixture(name);
        assert_eq!(hud::white_edges(&f), edges, "{name}");
        assert!(hud::dimmed(&f), "{name}");
        assert!(!lobby::out_of_game(&f), "{name}");
    }
    let day = fixture("diag_spiel_rand_rechts.png");
    assert_eq!(hud::white_edges(&day), RAND_RECHTS);
    assert!(!hud::dimmed(&day) && !lobby::out_of_game(&day));
    for name in ["blende_teleport_1080.png", "blende_teleport_klassisch.png", "blende_teleport_zero_hell.png"] {
        let f = fixture(name);
        assert_eq!(hud::white_edges(&f), (0, 0, 0, 0), "{name}");
        let mut right = f.clone();
        paste(&mut right, &filled(8, f.h, [255, 255, 255]), f.w as i32 - 8, 0);
        let mut below = f.clone();
        paste(&mut below, &filled(f.w, 35, [255, 255, 255]), 0, f.h as i32 - 35);
        for (how, g) in [("rechts", right), ("unten", below)] {
            assert!(hud::dimmed(&g) && !lobby::out_of_game(&g), "{name}, Rand {how}");
        }
    }
    // A white picture is no fade for all its edges.
    assert!(!hud::dimmed(&filled(1920, 1080, [255, 255, 255])));
}

/// The white edges `hud::white_edges` finds in the three fades and the daily picture (left, right,
/// top, bottom; the window with the edge at the bottom has a white column at the left too).
const RAND_RECHTS: (u32, u32, u32, u32) = (0, 8, 0, 0);
const RAND_UNTEN: (u32, u32, u32, u32) = (1, 0, 0, 35);
const RAND_5PX: (u32, u32, u32, u32) = (0, 5, 0, 0);

/// The classic look with its autohunt toggles out of sight: the minimap and the Basic Information
/// window tell the game (`lobby::classic_hud`). Pictures the trackers sent as a lobby screen: a
/// Spanish client in Orc Village with the inventory over its toggles ("Nicht im Spiel" for 90 s,
/// 19.10.2026, 1.3.214), the same client at a Kafra in Al De Baran, a German client in a cave with
/// the game menu open, and a Zero look client on Geffen Field with its toggles closed (only the
/// minimap). Real lobby screens show neither: the title with "Please wait...", the character
/// select, the loading screen.
#[test]
fn the_classic_looks_minimap_and_basic_information_tell_the_game() {
    grindwatch::skip_without_fixtures!();
    for name in ["diag_klassisch_inventar.png", "diag_klassisch_kafra.png", "diag_klassisch_spielmenue.png", "diag_zero_minimap_wald.png"] {
        let f = fixture(name);
        assert_eq!(hud::toggles_anywhere(&f), None, "{name}: the toggles out of sight");
        assert!(lobby::classic_hud(&f), "{name}");
        assert!(lobby::hud_visible(&f), "{name}");
        assert!(!lobby::out_of_game(&f), "{name}");
    }
    for name in ["diag_klassisch_inventar.png", "diag_klassisch_kafra.png"] {
        assert!(lobby::basic_information(&fixture(name)).is_some(), "{name}: the Spanish Basic Information");
    }
    for name in ["diag_lobby_bitte_warten.png", "diag_lobby_charauswahl.png", "lobby_title.png", "lobby_loading.png"] {
        let f = fixture(name);
        assert!(!lobby::classic_hud(&f) && !lobby::hud_visible(&f), "{name}");
    }
    for name in ["diag_lobby_bitte_warten.png", "diag_lobby_charauswahl.png", "lobby_title.png"] {
        assert!(lobby::out_of_game(&fixture(name)), "{name}");
    }
}

/// The world map (navigation) over the whole client, opened while the character walks: 13
/// pictures from six PCs (18.10.2026) counted as a lobby screen. Four of them, the map of Midgard
/// at 1280 x 960 and 1920 x 1080, of Nordfeld at 1600 x 1200, at 1920 x 973: the world map, none
/// out of the game. No other picture is one: the lobby screens, the fades, the game in either look.
#[test]
fn the_world_map_is_no_lobby_screen() {
    grindwatch::skip_without_fixtures!();
    for name in ["diag_weltkarte_midgard.png", "diag_weltkarte_nordfeld.png", "diag_weltkarte_1080.png", "diag_weltkarte_973.png"] {
        let f = fixture(name);
        assert!(hud::world_map(&f), "{name}");
        assert!(hud::is_loading_screen(&f), "{name}: no part of the HUD");
        assert!(!lobby::out_of_game(&f), "{name}");
    }
    for name in [
        "diag_lobby_bitte_warten.png",
        "diag_lobby_charauswahl.png",
        "lobby_title.png",
        "lobby_loading.png",
        "blende_teleport_1080.png",
        "blende_teleport_klassisch.png",
        "markt_vollbild_klassisch.png",
        "markt_vollbild_zero.png",
        "diag_klassisch_inventar.png",
        "diag_klassisch_kafra.png",
        "diag_zero_minimap_wald.png",
        "diag_spiel_rand_rechts.png",
    ] {
        assert!(!hud::world_map(&fixture(name)), "{name}");
    }
    // The map's title bar alone, lower in a taller picture (rows above the game's): still found.
    let map = fixture("diag_weltkarte_1080.png");
    let mut lower = filled(map.w, map.h + 33, [30, 30, 30]);
    paste(&mut lower, &map, 0, 33);
    assert!(hud::world_map(&lower));
}

/// Zantetzu keeps the autohunt toggles next to his hotkey bar in the Zero look too, not beside the
/// minimap (his daily picture of 18.10.2026 01:06, autohunt on): only the search of the whole
/// picture finds them, and his trackers said "Autohunt: nicht gesehen" all evening.
#[test]
fn zantetzus_toggles_next_to_the_hotkey_bar() {
    grindwatch::skip_without_fixtures!();
    let day = fixture("jagd_knoepfe_verschoben_zero.png");
    assert_eq!(hud::find_autohunt_icon(&day), None, "nothing beside the minimap");
    let t = hud::toggles_anywhere(&day).expect("toggles next to the hotkey bar");
    assert_eq!((t.x, t.y, t.state), (523, 43, hud::AutoHunt::On));
    assert_eq!(hud::toggles_near(&day, (t.x, t.y)), Some(t));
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
    // bottom left, where no player keeps them so far. The HUD checks of the corner find nothing
    // (`hud::is_loading_screen`); since 19.10.2026 the minimap and the Basic Information window
    // tell the game by themselves (`lobby::classic_hud`), the toggles needed or not.
    let zero = fixture("hud_win0.png");
    let on = hud::find_autohunt_icon(&zero).expect("toggles of hud_win0");
    assert_eq!(on.state, hud::AutoHunt::On);
    let pair = zero.crop(on.x as i32 - 4, on.y as i32 - 4, pw, ph);
    for (x, y) in [(550, 40), (8, 993 - ph as i32 - 8)] {
        let mut cave = filled(1920, 993, [58, 40, 30]);
        paste(&mut cave, &classic.crop(0, 0, 220, 120), 0, 0);
        paste(&mut cave, &classic.crop(1920 - 150, 0, 150, 165), 1920 - 150, 0);
        paste(&mut cave, &pair, x, y);
        assert!(hud::is_loading_screen(&cave), "the corner alone shows no HUD, at {x},{y}");
        assert!(lobby::classic_hud(&cave) && !lobby::out_of_game(&cave), "the classic look's parts tell the game, at {x},{y}");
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
/// header, HP lines or map box, no white edge and no world map; in the dark cave with the toggles
/// moved, the toggles only away from the minimap, and that the Basic Information window keeps it
/// in the game (up to 1.3.216 the corner alone counted it out of the game); on a fade with the
/// white edge, the edge.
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
        "Weißer Rand des Fensters (bleibt in der Blende weiß, zählt nicht): keiner",
        "Weltkarte offen: nein",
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
    for want in [
        "Klassisches Basic-Information-Fenster: bei x ",
        "Autohunt-Knöpfe neben der Minimap: nicht gefunden",
        "Autohunt-Knöpfe irgendwo im Bild: bei x 554 y 44, an",
        "Ohne gemerkte Stellen: Ladebild nein, außerhalb des Spiels nein",
    ] {
        assert!(sheet.contains(want), "{want}\n{sheet}");
    }
    let sheet = lobby::explain(&fixture("diag_blende_rand_rechts.png")).join("\n");
    for want in ["abgedunkelt (Blende eines Teleports, nichts fast weiß): ja", "Weißer Rand des Fensters (bleibt in der Blende weiß, zählt nicht): links 0, rechts 8, oben 0, unten 0 px"] {
        assert!(sheet.contains(want), "{want}\n{sheet}");
    }
    let sheet = lobby::explain(&fixture("diag_weltkarte_midgard.png")).join("\n");
    for want in ["Weltkarte offen: ja", "Ohne gemerkte Stellen: Ladebild nein, außerhalb des Spiels nein"] {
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
