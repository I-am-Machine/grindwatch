//! Screens outside the game: the title and login screen, the server list and the character
//! select. None of them shows the in-game HUD, so a client counts as out of the game when every
//! HUD element is missing from its picture for a while: no HP/SP lines top-left, no map-name box
//! below the minimap, no EXP strip at the bottom, no autohunt toggle. A loading screen (its
//! progress bar) and the dark fade of a map change look the same at first and are told apart
//! here. Which lobby screen it is comes from OCR words, see [`classify`].

use crate::hud;
use crate::imageops::Rgba;
use crate::rozero::{read_bars, STRIP_H};
use crate::vitals;
use crate::trf;

/// Which screen outside the game a client shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lobby {
    /// Title, terms of service, login form, server list, "please wait".
    Login,
    /// The character select (also creating or deleting a character).
    CharSelect,
    /// No HUD, but OCR found nothing that tells the screen (or there is no OCR).
    Unknown,
}

impl Lobby {
    /// Short German label for the tracker (stays German: the diagnostic reports and logs).
    pub fn label(self) -> &'static str {
        match self {
            Lobby::Login => "Login",
            Lobby::CharSelect => "Char-Auswahl",
            Lobby::Unknown => "nicht im Spiel",
        }
    }

    /// "In der Char-Auswahl seit 22:41" for the overview.
    pub fn since_text(self, clock: &str) -> String {
        match self {
            Lobby::Login => trf!("Beim Login seit {}", clock),
            Lobby::CharSelect => trf!("In der Char-Auswahl seit {}", clock),
            Lobby::Unknown => trf!("Nicht im Spiel seit {}", clock),
        }
    }
}

/// Seconds the HUD has to stay missing before the client counts as out of the game: a map
/// change fades and loads for a moment, the lobby stays.
pub const START_SECS: f64 = 5.0;
/// Seconds between two OCR reads of a lobby screen (per client), and once the screen is known
/// or the first reads told nothing.
pub const OCR_EVERY: f64 = 5.0;
pub const OCR_SETTLED: f64 = 30.0;
/// OCR upscale factor for the lobby area: its texts are small, and the area at this factor
/// still fits Windows' largest OCR picture (2600 px).
pub const OCR_SCALE: u32 = 2;
/// Mean brightness (brightest channel, 0..255) under which a frame is the dark fade of a map
/// change rather than a lobby screen.
const DARK_MEAN: f64 = 24.0;

/// Whether the frame shows any part of the in-game HUD.
pub fn hud_visible(frame: &Rgba) -> bool {
    vitals_or_strip(frame) || hud::map_label_box(frame).is_some() || hud::find_autohunt_icon(frame).is_some()
}

/// The cheap HUD checks: readable HP/SP lines or the EXP strip, which most frames of a running
/// game have.
fn vitals_or_strip(frame: &Rgba) -> bool {
    let (vw, vh) = vitals::AREA;
    let (hp, sp) = vitals::read_vitals(&frame.crop(0, 0, vw.min(frame.w), vh.min(frame.h)));
    hp.is_some() || sp.is_some() || (frame.h >= STRIP_H && read_bars(&frame.crop(0, (frame.h - STRIP_H) as i32, frame.w, STRIP_H)).is_some())
}

/// Mean of the brightest channel on a sparse grid.
pub fn mean_brightness(frame: &Rgba) -> f64 {
    let (mut sum, mut n) = (0u64, 0u64);
    for y in (0..frame.h).step_by(8) {
        for x in (0..frame.w).step_by(8) {
            let p = frame.px(x, y);
            sum += p[0].max(p[1]).max(p[2]) as u64;
            n += 1;
        }
    }
    if n == 0 {
        0.0
    } else {
        sum as f64 / n as f64
    }
}

/// Whether the game's own text in `frame`, a picture as it came from the window (no stretch
/// undone), reads with the readers that match the game's glyphs pixel for pixel: the classic
/// Basic Information window (its title, or the short window's level), the Zero look's HP/SP lines
/// or its header line, the coordinates under the minimap. A game with its UI scaling on draws
/// them stretched and blurred, and none of them reads; where one does, the picture is drawn 1:1,
/// whatever `uiscale::detect` makes of it. The operator's seven clients at 100 % (02.12.2026, the
/// classic look, dark Clock Tower B4F): `detect` told "110 %" about every hundredth picture, the
/// tracker undid a stretch that was not there, nothing read any more and the character was "nicht
/// mehr im Spiel" for 5 to 50 s, 44 times that day, each time with a message. About 30 ms for a
/// picture of 1920 x 1440 (the search for the Basic Information window's title button).
pub fn drawn_one_to_one(frame: &Rgba) -> bool {
    let (hp, sp) = vitals::read_frame(frame);
    if hp.is_some() || sp.is_some() || crate::minimap::coordinates(frame).is_some() {
        return true;
    }
    let (hw, hh) = crate::rozero::HEADER;
    if crate::names::read_header_exact(&frame.crop(0, 0, hw.min(frame.w), hh.min(frame.h))).is_some() {
        return true;
    }
    crate::basicinfo::windows(frame).into_iter().any(|at| crate::basicinfo::shown_at(frame, at))
}

/// The picture of a client that is out of the game: no HUD at all, not the dark fade of a map
/// change nor a picture on its way there (`hud::dimmed`), and not a loading screen. One such
/// frame proves little (a single odd frame); the engine waits [`START_SECS`] before it counts.
pub fn out_of_game(frame: &Rgba) -> bool {
    // Cheapest first: fades and loading screens come with every teleport.
    if frame.w < 400 || frame.h < 300 || vitals_or_strip(frame) || mean_brightness(frame) < DARK_MEAN || hud::dimmed(frame) || hud::loading_bar(frame).is_some() {
        return false;
    }
    hud::map_label_box(frame).is_none() && hud::find_autohunt_icon(frame).is_none()
}

/// What each check of the game's HUD sees in `frame`, one line each in German, for the
/// diagnostic pictures (`diagreport`): which parts tell it is the game, and of which look
/// (Zero: header, HP/SP lines, EXP strip, map box; classic: the Basic Information window), where
/// the autohunt toggles are, the minimap, and what [`out_of_game`] and the loading test make of
/// it. About 50 ms for a picture of 1920 x 1440.
pub fn explain(frame: &Rgba) -> Vec<String> {
    let yes = |b: bool| if b { "ja" } else { "nein" };
    let vital = |v: Option<vitals::Vital>| v.map_or("nicht lesbar".to_string(), |v| format!("{} / {}", v.cur, v.max));
    let (hp, sp) = vitals::read_frame(frame);
    let (hw, hh) = crate::rozero::HEADER;
    let header = crate::names::read_header_exact(&frame.crop(0, 0, hw.min(frame.w), hh.min(frame.h)));
    let strip = frame.h >= STRIP_H && read_bars(&frame.crop(0, (frame.h - STRIP_H) as i32, frame.w, STRIP_H)).is_some();
    let toggles = |t: Option<hud::AutoHuntIcon>| {
        t.map_or("nicht gefunden".to_string(), |t| format!("bei x {} y {}, {}", t.x, t.y, if t.state == hud::AutoHunt::On { "an" } else { "aus" }))
    };
    let (bw, bh) = crate::basicinfo::SIZE;
    let windows = crate::basicinfo::windows(frame);
    let basic = windows.iter().find(|&&(x, y)| crate::basicinfo::title_at(&frame.crop(x, y, bw, bh)).is_some());
    vec![
        format!("Bild {} x {}, Helligkeit {:.0} (unter {DARK_MEAN:.0}: Abblende eines Mapwechsels)", frame.w, frame.h, mean_brightness(frame)),
        format!(
            "Fast schwarz: {}, abgedunkelt (Blende eines Teleports, nichts fast weiß): {}, Ladebalken: {}",
            yes(hud::is_fade(frame)),
            yes(hud::dimmed(frame)),
            hud::loading_bar(frame).map_or("nein".to_string(), |(x, y, w, h)| format!("bei x {x} y {y} ({w} x {h})"))
        ),
        format!("Zero-Kopfzeile (Lv. und Name aus den Pixeln): {}", header.map_or("nicht lesbar".to_string(), |(l, n)| format!("Lv.{l} „{n}“"))),
        format!("Zero-HP/SP-Zeilen oben links: HP {}, SP {}", vital(hp), vital(sp)),
        format!("Zero-EXP-Leiste unten: {}", yes(strip)),
        format!("Zero-Map-Kasten unter der Minimap: {}", hud::map_label_box(frame).map_or("nicht gefunden".to_string(), |(x, y, w, h)| format!("bei x {x} y {y} ({w} x {h})"))),
        format!("Klassisches Basic-Information-Fenster: {} (Fenster mit Titelknopf: {})", basic.map_or("nicht gefunden".to_string(), |(x, y)| format!("bei x {x} y {y}")), windows.len()),
        format!("Autohunt-Knöpfe neben der Minimap: {}", toggles(hud::find_autohunt_icon(frame))),
        format!("Autohunt-Knöpfe irgendwo im Bild: {}", toggles(hud::toggles_anywhere(frame))),
        format!(
            "Minimap: {}, Koordinaten: {}",
            crate::minimap::locate(frame).map_or("nicht gefunden".to_string(), |(x, y)| format!("bei x {x} y {y}")),
            crate::minimap::coordinates(frame).map_or("nicht gelesen".to_string(), |(_, (x, y))| format!("{x}, {y}"))
        ),
        format!("Ohne gemerkte Stellen: Ladebild {}, außerhalb des Spiels {}", yes(hud::is_loading_screen(frame)), yes(out_of_game(frame))),
    ]
}

/// Area of a client frame read by OCR to tell the lobby screens apart: the middle, where the
/// game puts its dialogs (terms of service, login form, server list, character select).
pub fn ocr_area(w: u32, h: u32) -> (i32, i32, u32, u32) {
    let (cw, ch) = (1200u32.min(w), 900u32.min(h));
    (((w - cw) / 2) as i32, ((h - ch) / 2) as i32, cw, ch)
}

/// Lowercase words of an OCR text, letters and digits only (umlauts kept), in reading order.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect()
}

/// Words that only the login side shows (the form shows the account's e-mail address).
const LOGIN_WORDS: &[&str] = &[
    "password",
    "passwort",
    "kennwort",
    "email",
    "agree",
    "disagree",
    "zustimmen",
    "ablehnen",
    "nutzungsbedingungen",
    "anmelden",
    "anmeldung",
];
/// "Select Service" is the title of the server list of Ragnarok Zero Global (read on OnlySage's
/// client, 16.10.2026 07:54, with "Smooth Skadi" and "Confirm Cancel" beneath it).
const LOGIN_PHRASES: &[&str] = &["terms of service", "please wait", "bitte warten", "e mail", "select service"];
/// Words the server list and the login form show; the character select may show a server or
/// account name too, so they decide only when nothing else does.
const WEAK_LOGIN_WORDS: &[&str] = &["login", "logon", "server", "account"];
/// Words of the character select: its title and buttons, the stat labels, the levels.
const CHAR_WORDS: &[&str] = &[
    "character",
    "characters",
    "charakter",
    "charaktere",
    "charakterauswahl",
    "select",
    "auswahl",
    "auswählen",
    "create",
    "erstellen",
    "make",
    "delete",
    "löschen",
    "start",
    "starten",
    "str",
    "agi",
    "vit",
    "int",
    "dex",
    "luk",
];
const CHAR_PHRASES: &[&str] = &["base lv", "job lv", "baselv", "joblv"];

/// The OCR text in words, padded with spaces so phrases match whole words only.
fn padded(words: &[String]) -> String {
    format!(" {} ", words.join(" "))
}

/// Which lobby screen an OCR text belongs to. A word only the login side shows decides at once;
/// the character select needs two of its words (one "Start" or "Select" alone says little);
/// the server list's words ("server", "login") decide when nothing else does.
pub fn classify(text: &str) -> Lobby {
    let w = words(text);
    let line = padded(&w);
    let has = |list: &[&str]| list.iter().any(|k| w.iter().any(|x| x == k));
    if has(LOGIN_WORDS) || LOGIN_PHRASES.iter().any(|p| line.contains(&format!(" {p} "))) {
        return Lobby::Login;
    }
    let char_hits = CHAR_WORDS.iter().filter(|k| w.iter().any(|x| x == *k)).count()
        + CHAR_PHRASES.iter().filter(|p| line.contains(&format!(" {p} "))).count();
    if char_hits >= 2 {
        Lobby::CharSelect
    } else if has(WEAK_LOGIN_WORDS) {
        Lobby::Login
    } else {
        Lobby::Unknown
    }
}

/// Whether an OCR text may hold login data: any login or server word, or something like an
/// e-mail address. Such text and its picture are never saved.
pub fn private_text(text: &str) -> bool {
    let w = words(text);
    let line = padded(&w);
    let has = |list: &[&str]| list.iter().any(|k| w.iter().any(|x| x == k));
    mail_like(text) || has(LOGIN_WORDS) || has(WEAK_LOGIN_WORDS) || LOGIN_PHRASES.iter().any(|p| line.contains(&format!(" {p} ")))
}

/// An e-mail address or a part of one: "mail", an "@" between letters or digits, or a word
/// ending in a mail domain. A lone "@" is what OCR makes of "©" and of picture noise.
fn mail_like(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("mail")
        || lower.as_bytes().windows(3).any(|w| w[1] == b'@' && w[0].is_ascii_alphanumeric() && w[2].is_ascii_alphanumeric())
        || lower.split_whitespace().any(|t| {
            let t = t.trim_end_matches(|c: char| !c.is_alphanumeric());
            [".com", ".de", ".net", ".org"].iter().any(|d| t.len() > d.len() + 1 && t.ends_with(d))
        })
}

/// The "connection lost" box over a lobby screen. Stricter than in the game: the server list
/// names servers all the time.
pub fn disconnect_text(text: &str) -> bool {
    let t = text.to_lowercase();
    ["disconnect", "connection", "verbindung", "getrennt"].iter().any(|k| t.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::load_png_rgba;
    use Lobby::*;

    fn fixture(name: &str) -> Rgba {
        load_png_rgba(&crate::testdata::path().join(name)).unwrap()
    }

    /// A 1920x1440 frame with `part` pasted at its top-left corner (or top-right), the rest a
    /// plain mid-grey picture.
    fn with_part(part: &Rgba, right: bool) -> Rgba {
        let mut f = Rgba::new(1920, 1440);
        f.data.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[96, 104, 88, 255]));
        let x0 = if right { 1920 - part.w } else { 0 };
        for y in 0..part.h {
            let s = (y * part.w * 4) as usize;
            let d = ((y * 1920 + x0) * 4) as usize;
            f.data[d..d + (part.w * 4) as usize].copy_from_slice(&part.data[s..s + (part.w * 4) as usize]);
        }
        f
    }

    #[test]
    fn title_screen_is_out_of_the_game() {
        crate::skip_without_fixtures!();
        let title = fixture("lobby_title.png");
        assert!(!hud_visible(&title));
        assert!(hud::loading_bar(&title).is_none());
        assert!(out_of_game(&title));
    }

    #[test]
    fn loading_screen_is_no_lobby() {
        crate::skip_without_fixtures!();
        let loading = fixture("lobby_loading.png");
        assert!(hud::is_loading_screen(&loading));
        assert!(hud::loading_bar(&loading).is_some());
        assert!(!out_of_game(&loading));
    }

    #[test]
    fn any_hud_part_means_in_game() {
        crate::skip_without_fixtures!();
        for i in 0..10 {
            assert!(!out_of_game(&with_part(&fixture(&format!("hud_win{i}.png")), true)), "hud_win{i}");
        }
        for name in ["vitals_win0.png", "vitals_win2.png", "vitals_win6.png", "vitals_cursor.png"] {
            assert!(!out_of_game(&with_part(&fixture(name), false)), "{name}");
        }
        // The EXP strip alone, at the bottom edge.
        let strip = fixture("rozero_bar_lv53.png");
        let mut f = with_part(&Rgba::new(1, 1), false);
        for y in 0..strip.h {
            let s = (y * strip.w * 4) as usize;
            let d = (((1440 - strip.h + y) * 1920) * 4) as usize;
            f.data[d..d + (strip.w * 4) as usize].copy_from_slice(&strip.data[s..s + (strip.w * 4) as usize]);
        }
        assert!(!out_of_game(&f), "EXP strip");
        // Nothing of the HUD on a plain picture with a lobby's white words: out of the game; with
        // nothing near white, a picture the teleport fade dimmed (`hud::dimmed`); black: a fade.
        let plain = with_part(&Rgba::new(1, 1), false);
        let mut words = plain.clone();
        for y in 700..712 {
            for x in 800..1100 {
                let i = ((y * 1920 + x) * 4) as usize;
                words.data[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        assert!(out_of_game(&words));
        assert!(!out_of_game(&plain), "dimmed");
        assert!(!out_of_game(&Rgba::new(1920, 1440)), "black fade");
    }

    #[test]
    fn classifies_login_screens() {
        for text in [
            "TERMS OF SERVICE (Effective Date: March 01, 2026) This Terms of Service (\"Agreement\") is a legally binding agreement Agree Disagree",
            "Agree Disagree",
            "E-Mail\nPassword\nLogin  Exit",
            "Passwort vergessen? Anmelden",
            "Please wait...",
            "Bitte warten …",
            "Ragnarok Zero Global\nServer\nOK Cancel",
            "Select Server",
            "Server auswählen",
            // As OCR read the server list on 16.10.2026 07:54 (debug/lobby_075455_0): until
            // then "nicht im Spiel".
            "O Select Service.\nSmooth Skadi\nConfirm Cancel\nReplay",
            "Z EJRYo : G L o\nSelect Service.\nSmooth Skadi\nReplay\nConfirm Cancel\nGRÄVITY",
        ] {
            assert_eq!(classify(text), Login, "{text:?}");
        }
    }

    #[test]
    fn classifies_the_character_select() {
        for text in [
            "Character Select",
            "Charakterauswahl\nCharakter erstellen",
            "JustSage\nSage\nBase Lv. 99\nJob Lv. 50\nStart  Make  Delete",
            "STR 1 AGI 1 VIT 30 INT 99 DEX 80 LUK 1",
            "Str 40 Agi 71 Vit 1 Int 30 Dex 15 Luk 1\nServer: Ragnarok Zero",
            "Charakter löschen\nStarten",
            "Make Character",
            // As OCR read two character selects on 16.10.2026 (debug/lobby_083844_0, lobby_101644_0).
            "Map\nProntera Market ...\nJOB\nMerchant\nExp\n4223\n154\nKhabib_Norm...\nSellStuffToVe...\n49\nStr\n25\nVit\nInt\nDex\nLuk\nScheduled for Deletion\nStart Gune\nCharacter List",
            "Map\nProntera Market ...\nJOB\nMerchant\n18\nExp\n43575\n136\nThisIsSparta!\nThisIsSeller!\nThis1sAFK!\n45\nStr\n33\nAgi\n11\nVit\nInt\nDex\nLuk\nScheduled for Deletion\nStart Gune\nCharacter List",
        ] {
            assert_eq!(classify(text), CharSelect, "{text:?}");
        }
    }

    #[test]
    fn unknown_screens() {
        for text in ["", "Ragnarok Zero © 2002 Gravity corp. & Lee Myoungjin. All Rights Reserved.", "GRAVITY", "Start", "Developed by"] {
            assert_eq!(classify(text), Unknown, "{text:?}");
        }
        // Words inside other words do not count ("point" holds "int", "restart" holds "start").
        assert_eq!(classify("restart point"), Unknown);
    }

    #[test]
    fn login_text_is_never_saved() {
        for text in [
            "Password",
            "E-Mail: someone@example.com",
            "someone@example.com",
            "s0meone@exarnple",
            "someone @ example.com",
            "Login",
            "Server",
            "Account",
            "TERMS OF SERVICE",
            "Benutzer-Mail",
        ] {
            assert!(private_text(text), "{text:?}");
        }
        // OCR makes "@" out of "©" and of picture noise: that alone is no address.
        for text in [
            "Character Select\nStart Make Delete",
            "STR 1 AGI 1 VIT 30 INT 99 DEX 80 LUK 1",
            "Ragnarok Zero @ 2002 Gravity corp.",
            "Ragnarok Zero @2002 Gravity corp.",
            "ee .@ Wy @\\ ml",
        ] {
            assert!(!private_text(text), "{text:?}");
        }
    }

    /// The operator's clients at 100 % in Clock Tower (02.12.2026, the classic look, dark
    /// pictures; `uiscale::detect` told "110 %" for such pictures now and then): the game's own
    /// text reads 1:1 in them and in the other 1:1 captures of both looks, in none of them
    /// stretched as the game draws at 110 or 117 %, in no real capture of a game with its UI
    /// scaling on (also the 250 % one whose world is drawn 1:1), and on no lobby screen.
    #[test]
    fn a_picture_drawn_one_to_one_reads_the_games_own_text() {
        crate::skip_without_fixtures!();
        for name in [
            "klassisch_1zu1_uhrturm_1.png",
            "klassisch_1zu1_uhrturm_2.png",
            "klassisch_1zu1_uhrturm_3.png",
            "uiskalierung_100.png",
            "markt_vollbild_klassisch.png",
            "markt_vollbild_zero.png",
            "jagd_autohunt_sograt_1.png",
        ] {
            let f = fixture(name);
            assert!(drawn_one_to_one(&f), "{name} 1:1");
            for k in [1.10, 1.17] {
                let (w, h) = ((f.w as f64 * k).round() as u32, (f.h as f64 * k).round() as u32);
                assert!(!drawn_one_to_one(&crate::uiscale::as_the_game(&f, w, h, 0..0, 0.0)), "{name} at {k}");
            }
        }
        for name in [
            "uiskalierung_117.png",
            "uiskalierung_117_stufen.png",
            "uiskalierung_117_charwahl.png",
            "uiskalierung_130_serverwahl.png",
            "uiskalierung_130_sandra_hoehle.png",
            "uiskalierung_130_sandra_hoehle_2.png",
            "uiskalierung_130_helly_rogue.png",
            "uiskalierung_130_helly_rogue_2.png",
            "uiskalierung_130_helly_assassin.png",
            "uiskalierung_130_helly_assassin_2.png",
            "uiskalierung_250_fenster_zero.png",
            "uiskalierung_250_fenster_klassisch.png",
            "lobby_title.png",
        ] {
            assert!(!drawn_one_to_one(&fixture(name)), "{name}");
        }
    }

    #[test]
    fn disconnect_box_over_a_lobby_screen() {
        assert!(disconnect_text("Disconnected from Server!"));
        assert!(disconnect_text("Verbindung zum Server getrennt"));
        assert!(!disconnect_text("Select Server"));
    }

    #[test]
    fn ocr_area_stays_in_the_frame() {
        assert_eq!(ocr_area(1920, 1440), (360, 270, 1200, 900));
        assert_eq!(ocr_area(1024, 768), (0, 0, 1024, 768));
    }
}
