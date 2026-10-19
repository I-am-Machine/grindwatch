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
    vitals_or_strip(frame) || hud::map_label_box(frame).is_some() || hud::find_autohunt_icon(frame).is_some() || classic_hud(frame)
}

/// The classic look's own parts of the HUD: the minimap (its magnifier, or the coordinates under
/// its usual place) or the Basic Information window. The classic look has neither the Zero look's
/// HP lines nor its map box, and with the autohunt toggles hidden or covered (the inventory over
/// them, an NPC's dialog, a player who keeps them closed) nothing else told the game: 31 pictures
/// from eight PCs (18./19.10.2026, 1.3.204 to 1.3.217) counted as a lobby screen with one of them
/// in plain sight, one character "Nicht im Spiel" for 90 s while it stood in Orc Village with its
/// inventory open. None of 62 real title, waiting and character select screens shows either. The
/// minimap first: it is cheap and found in most pictures of the game.
pub fn classic_hud(frame: &Rgba) -> bool {
    classic_hud_at(frame, None)
}

/// [`classic_hud`], the place the Basic Information window had (`basic_at`, its origin) looked at
/// before the whole picture: the search of every classic window takes 3 ms (1600 x 900) to 46 ms
/// (2560 x 1353) on the diagnostic pictures, the one place 0.5 ms.
pub fn classic_hud_at(frame: &Rgba, basic_at: Option<(i32, i32)>) -> bool {
    let (bw, bh) = crate::basicinfo::SIZE;
    crate::minimap::locate(frame).is_some()
        || basic_at.is_some_and(|(x, y)| crate::basicinfo::title_at(&frame.crop(x, y, bw, bh)).is_some())
        || basic_information(frame).is_some()
}

/// Where the classic Basic Information window is (its origin, `basicinfo::FROM_BUTTON`): a window
/// of the classic style whose title is the character window's in one of the client's languages.
pub fn basic_information(frame: &Rgba) -> Option<(i32, i32)> {
    let (bw, bh) = crate::basicinfo::SIZE;
    crate::basicinfo::windows(frame).into_iter().find(|&(x, y)| crate::basicinfo::title_at(&frame.crop(x, y, bw, bh)).is_some())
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

/// The picture of a client that is out of the game: no HUD at all, not the dark fade of a map
/// change nor a picture on its way there (`hud::dimmed`), not a loading screen, and not the world
/// map over the game (`hud::world_map`). One such frame proves little (a single odd frame); the
/// engine waits [`START_SECS`] before it counts.
pub fn out_of_game(frame: &Rgba) -> bool {
    // Cheapest first: fades and loading screens come with every teleport.
    if frame.w < 400 || frame.h < 300 || vitals_or_strip(frame) || mean_brightness(frame) < DARK_MEAN || hud::dimmed(frame) || hud::loading_bar(frame).is_some() {
        return false;
    }
    hud::map_label_box(frame).is_none() && hud::find_autohunt_icon(frame).is_none() && !hud::world_map(frame) && !classic_hud(frame)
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
    let windows = crate::basicinfo::windows(frame);
    let basic = basic_information(frame);
    let (left, right, top, bottom) = hud::white_edges(frame);
    let edges = if (left, right, top, bottom) == (0, 0, 0, 0) {
        "keiner".to_string()
    } else {
        format!("links {left}, rechts {right}, oben {top}, unten {bottom} px")
    };
    vec![
        format!("Bild {} x {}, Helligkeit {:.0} (unter {DARK_MEAN:.0}: Abblende eines Mapwechsels)", frame.w, frame.h, mean_brightness(frame)),
        format!(
            "Fast schwarz: {}, abgedunkelt (Blende eines Teleports, nichts fast weiß): {}, Ladebalken: {}",
            yes(hud::is_fade(frame)),
            yes(hud::dimmed(frame)),
            hud::loading_bar(frame).map_or("nein".to_string(), |(x, y, w, h)| format!("bei x {x} y {y} ({w} x {h})"))
        ),
        format!("Weißer Rand des Fensters (bleibt in der Blende weiß, zählt nicht): {edges}"),
        format!("Weltkarte offen: {}", yes(hud::world_map(frame))),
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
        format!(
            "Ohne gemerkte Stellen: Ladebild {}, außerhalb des Spiels {}",
            yes(hud::is_loading_screen(frame) && !hud::world_map(frame) && !classic_hud(frame)),
            yes(out_of_game(frame))
        ),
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
/// client, 16.10.2026 07:54, with "Smooth Skadi" and "Confirm Cancel" beneath it). "Please wait"
/// also as the OCR misreads it ("Please walt...") and as the Spanish and French clients write it
/// (a Spanish client's "Espera un momento.", 19.10.2026).
const LOGIN_PHRASES: &[&str] = &[
    "terms of service",
    "please wait",
    "please walt",
    "bitte warten",
    "espera un momento",
    "veuillez patienter",
    "e mail",
    "select service",
];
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

/// Phrases only the character select shows: its button, a character waiting to be deleted.
const CHAR_SELECT_PHRASES: &[&str] = &["start game", "scheduled for deletion"];

/// Whether an OCR text of a picture's middle (`ocr_area`) tells a real screen out of the game:
/// words only the login side shows ("Please wait..." while the client changes map servers, the
/// login form, the terms), the character select's panel ("Map", "Job" and "Exp" of the
/// character chosen, its button) or the copyright under the artwork of the title and the loading
/// screens ("Lee Myoungjin", "Gravity ... All Rights Reserved"). Not what a window of the game
/// shows too, which `classify` takes when nothing else tells: the stats ("Str", "Agi": the status
/// window), "Account" (the account buffs a shop sells), "Server". Of the 99 pictures of
/// 18./19.10.2026 the detection still takes for a lobby screen (`examples/diagprobe --ocr`) it
/// tells 62, every one a title, character select or "Please wait" screen; not the 30 pictures of
/// the game among the others (`classify` took 6 of them for one), nor 4 titles whose words the
/// OCR does not read.
pub fn lobby_words(text: &str) -> bool {
    let w = words(text);
    let line = padded(&w);
    let has = |k: &str| w.iter().any(|x| x == k);
    let phrase = |p: &&str| line.contains(&format!(" {p} "));
    LOGIN_WORDS.iter().any(|k| has(k))
        || LOGIN_PHRASES.iter().any(phrase)
        || CHAR_SELECT_PHRASES.iter().any(phrase)
        || ["map", "job", "exp"].iter().all(|k| has(k))
        || has("myoungjin")
        || (has("gravity") && has("rights"))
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
            // The title while the client changes map servers, as the OCR read it in the
            // diagnostic pictures of 18./19.10.2026: misread, and a Spanish client's.
            "Message Please walt...",
            "Espera un momento.",
        ] {
            assert_eq!(classify(text), Login, "{text:?}");
        }
    }

    /// The words of a picture taken for a lobby screen for a moment, as the OCR read the middle
    /// of the diagnostic pictures of 18./19.10.2026 (`examples/diagprobe --ocr`): the title with
    /// "Please wait..." (also misread, also in Spanish), the copyright under the artwork, the
    /// character select's panel are real screens out of the game, and their picture stays home.
    /// The windows of the game that showed in the middle of misread pictures are not: the status
    /// window's stats, the party list's levels, a shop's account buffs, a lone "Message".
    #[test]
    fn the_words_of_a_real_lobby_screen() {
        for text in [
            "Message Please wait... Rag aFåSero 0 002 Gravity cor Myoungjin. All Rights Reser_yed.",
            "R.o : G L OiBzATLV Message Please wait...",
            "Message Please walt...",
            "Espera un momento. Rag aFåSero 0 002 Gravity cor Myoungjin. All Rights Reser_yed",
            "@ Grävity Co..Ltd & Lee MyoungJin(studi0 DTDS). All R C 0.. Ltd & Lee acüin:",
            "Map Payon Forest JOB Acolyte 46 Exp 6702916 483 Hunter01 Hunter02 Str 20 Agi 65",
            "Map JOB Exp Daemon Str Agi Vit Int Dex Luk 'Scheduled for Oeletion' Start Game Charslot",
            "E-Mail\nPassword\nLogin  Exit",
        ] {
            assert!(lobby_words(text), "{text:?}");
        }
        for text in [
            "319510 Fire Bolt ' Status > 3 Atk—39+12 Str 20+4 Matk84 12 Agi 56+4 7 Hit—24 Vit Int 40+7 5 Critical— riends OParty Status Point Dex I +7 2 Guild Luk 1 +2",
            "Ly.68 Hunter(Nordfe... Lv.69 Ly.67 Priest(Norther... Lv.68 Status Str 30+39 > 4 AtkÄ2+17• Agi 87+20 10 Matk_",
            "+9 Hard Nordfeld Armor for Soldiers Account Death Penalty Buff Account Drop Rate Buff Account EXP Buff Agi Up Potion",
            "Tough L Reset 836 Mjolnir: 836 10 crea Miss Cream Arrow Vulcan Staine",
            "Message",
            "togo",
            "",
        ] {
            assert!(!lobby_words(text), "{text:?}");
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
