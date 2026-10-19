//! What the full scan makes of the diagnostic pictures the trackers send (`diagreport`), one line
//! per picture, as `Engine::scan_client` decides without remembered places (test aid):
//! `cargo run --release --example diagprobe -- <diagnose-meldungen or pictures> ...`
//!
//! Verdicts: "Spiel" (a part of the HUD seen), "Weltkarte" (the world map over the game),
//! "Blende" (the fade around a teleport), "Lobby" (taken for a screen out of the game: what a
//! "lobby-kurz" picture reports), "Ladebild" (a loading screen). Then the anlass of the picture
//! (from its name) and what each check saw, with the time of the classic look's check.
use grindwatch::hud;
use grindwatch::imageops::load_png_rgba;
use grindwatch::lobby;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn pictures(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            pictures(&p, out);
        }
    } else if path.extension().is_some_and(|x| x == "png") {
        out.push(path.to_path_buf());
    }
}

/// The words in the middle of a picture as the tracker reads a lobby screen (`lobby::ocr_area`,
/// `lobby::OCR_SCALE`, dark text first, then light), each read until one tells a lobby screen.
fn lobby_words(ocr: &mut grindwatch::win::ocr::WinOcr, f: &grindwatch::imageops::Rgba) -> (String, f64) {
    use grindwatch::Ocr;
    let (x, y, w, h) = lobby::ocr_area(f.w, f.h);
    let crop = f.crop(x, y, w, h);
    let t = Instant::now();
    let mut all = String::new();
    for dark in [true, false] {
        let (g, _) = grindwatch::imageops::prepare_for_ocr_ex(&crop, lobby::OCR_SCALE, true, ocr.max_dim, Some(dark));
        let text = ocr.recognize_lines(&g).map(|l| l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default();
        all.push_str(&text);
        all.push('\n');
        if lobby::lobby_words(&all) {
            break;
        }
    }
    (all, t.elapsed().as_secs_f64() * 1000.0)
}

fn main() {
    let mut files = Vec::new();
    let mut ocr = None;
    for arg in std::env::args().skip(1) {
        if arg == "--ocr" {
            grindwatch::win::ocr::init_thread();
            ocr = Some(grindwatch::win::ocr::WinOcr::new("auto").expect("Windows OCR"));
            continue;
        }
        pictures(Path::new(&arg), &mut files);
    }
    for path in files {
        let Ok(f) = load_png_rgba(&path) else {
            println!("{}\tnicht lesbar", path.display());
            continue;
        };
        let no_hud = hud::is_loading_screen(&f);
        let toggles = hud::find_autohunt_icon(&f).or_else(|| if no_hud { hud::toggles_anywhere(&f) } else { None });
        let t = Instant::now();
        let classic = no_hud && toggles.is_none() && lobby::classic_hud(&f);
        let classic_ms = t.elapsed().as_secs_f64() * 1000.0;
        // The Basic Information window at the place the engine remembers: how long that look takes.
        let place_ms = if classic {
            lobby::basic_information(&f).map(|(x, y)| {
                let (bw, bh) = grindwatch::basicinfo::SIZE;
                let t = Instant::now();
                let _ = grindwatch::basicinfo::title_at(&f.crop(x, y, bw, bh));
                t.elapsed().as_secs_f64() * 1000.0
            })
        } else {
            None
        };
        let loading = no_hud && toggles.is_none() && !classic;
        let verdict = if !loading {
            "Spiel"
        } else if hud::world_map(&f) {
            "Weltkarte"
        } else if !hud::is_fade(&f) && hud::dimmed(&f) {
            "Blende"
        } else if lobby::out_of_game(&f) {
            "Lobby"
        } else {
            "Ladebild"
        };
        // `--ocr`: for a picture taken for a lobby screen, whether its words tell a real one (the
        // lobby-kurz report then stays home), without the words themselves when they may be login
        // data.
        let words = match (verdict, ocr.as_mut()) {
            ("Lobby", Some(o)) => {
                let (text, ms) = lobby_words(o, &f);
                // Login data: a word with an "@" in it stays out, the rest is the screen's text.
                let shown: String = text.split_whitespace().map(|w| if w.contains('@') { "<mail>" } else { w }).collect::<Vec<_>>().join(" ").chars().take(300).collect();
                format!("\tlobbyworte={} ({ms:.0} ms) {shown}", lobby::lobby_words(&text))
            }
            _ => String::new(),
        };
        let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let anlass = name.splitn(3, '_').nth(2).unwrap_or("").trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
        println!(
            "{}\t{verdict}\t{anlass}\t{}x{}\tladebild={no_hud} knoepfe={} klassisch={classic} ({classic_ms:.1} ms, an gemerkter Stelle {}) rand={:?} weltkarte={} abgedunkelt={}{words}",
            path.display(),
            f.w,
            f.h,
            toggles.is_some(),
            place_ms.map_or("-".to_string(), |ms| format!("{ms:.2} ms")),
            hud::white_edges(&f),
            hud::world_map(&f),
            hud::dimmed(&f),
        );
    }
}
