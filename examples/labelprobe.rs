//! The map box under the minimap, read as the tracker reads it: from the pixels
//! (`hud::read_map_label`) and with the OCR at the three scales it alternates (3, 4, 2), each
//! taken to a map by `mapnames::canonical`. One line per picture with a box, a summary at the end.
//! `cargo run --example labelprobe -- [--german] frame.png|folder ...`
//!
//! `--german`: the box of each picture with its text taken out and the German names of Nordfeld
//! Cave 1F and 2F put in, cut as the client cuts them ("Nordfeld-Höhle 1....", "Nordfeld-Höhle
//! 1. ..."), in the yellow and shadow of the client: what a German client's box shows, which no
//! picture of the author's clients does.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]
use grindwatch::hud::{clean_map_name, map_label_box, read_map_label};
use grindwatch::imageops::{load_png_rgba, prepare_for_ocr_ex, Rgba};
use grindwatch::mapnames::canonical;
use grindwatch::Ocr;
use std::collections::BTreeMap;
use std::path::Path;

const YELLOW: [u8; 4] = [255, 239, 57, 255];
const SHADOW: [u8; 4] = [0, 0, 0, 255];

#[cfg(windows)]
fn ocr_read(ocr: &mut grindwatch::win::ocr::WinOcr, crop: &Rgba, scale: u32) -> (String, Option<String>, Option<String>) {
    let (g, _) = prepare_for_ocr_ex(crop, scale, true, ocr.max_dim, None);
    let text = ocr.recognize_lines(&g).map(|l| l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let clean = clean_map_name(&text);
    let full = clean.as_deref().and_then(canonical);
    (text, clean, full)
}

fn is_text(p: [u8; 4]) -> bool {
    p[0] >= 200 && p[1] >= 190 && p[2] <= 120
}

/// The text area without its text: the yellow and the black shadow right and down of it replaced
/// by the mean of the pixels around that are neither.
fn erased(crop: &Rgba) -> Rgba {
    let (w, h) = (crop.w as i32, crop.h as i32);
    let text = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && is_text(crop.px(x as u32, y as u32));
    let gone = |x: i32, y: i32| text(x, y) || text(x - 1, y - 1) && crop.px(x as u32, y as u32)[..3].iter().all(|&c| c <= 8);
    let mut out = crop.clone();
    for y in 0..h {
        for x in 0..w {
            if !gone(x, y) {
                continue;
            }
            let (mut sum, mut n) = ([0u32; 3], 0);
            for (dx, dy) in (-2..=2).flat_map(|dx| (-2..=2).map(move |dy| (dx, dy))) {
                let (xx, yy) = (x + dx, y + dy);
                if xx >= 0 && yy >= 0 && xx < w && yy < h && !gone(xx, yy) {
                    let p = crop.px(xx as u32, yy as u32);
                    (0..3).for_each(|c| sum[c] += p[c] as u32);
                    n += 1;
                }
            }
            let i = ((y * w + x) * 4) as usize;
            if n > 0 {
                (0..3).for_each(|c| out.data[i + c] = (sum[c] / n) as u8);
            }
        }
    }
    out
}

/// `text` centred in the text area as the client draws it: the shadow first, the yellow over it.
fn painted(area: &Rgba, text: &str, top: i32) -> Rgba {
    let mut img = area.clone();
    let width = grindwatch::uifont::width(text).expect("Tahoma draws it");
    let pen = (area.w as i32 - width) / 2;
    grindwatch::uifont::paint(&mut img, pen + 1, top + 1, text, SHADOW);
    grindwatch::uifont::paint(&mut img, pen, top, text, YELLOW);
    img
}

#[cfg(windows)]
fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let german = args.first().is_some_and(|a| a == "--german");
    if german {
        args.remove(0);
    }
    // A folder stands for its pictures.
    let args: Vec<String> = args
        .into_iter()
        .flat_map(|a| match std::fs::read_dir(&a) {
            Ok(dir) => {
                let mut v: Vec<String> = dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "png")).map(|p| p.to_string_lossy().into_owned()).collect();
                v.sort();
                v
            }
            Err(_) => vec![a],
        })
        .collect();
    grindwatch::win::ocr::init_thread();
    let mut ocr = grindwatch::win::ocr::WinOcr::new("auto").expect("Windows OCR");
    eprintln!("OCR language {}", ocr.language);
    let mut tally: BTreeMap<String, usize> = BTreeMap::new();
    let mut count = |k: String| *tally.entry(k).or_default() += 1;
    for path in &args {
        let Ok(frame) = load_png_rgba(Path::new(path)) else { continue };
        let Some((x, y, w, h)) = map_label_box(&frame) else {
            count("no box".into());
            continue;
        };
        let crop = frame.crop(x, y, w, h);
        let cases: Vec<(String, Rgba)> = if german {
            // The cell top of the name in the real box: the first row of the yellow minus three
            // (a capital's ink starts in the cell's fourth row).
            let top = (0..crop.h).find(|&r| (0..crop.w).any(|c| is_text(crop.px(c, r)))).map_or(2, |r| r as i32 - 3);
            let bare = erased(&crop);
            ["Nordfeld-Höhle 1....", "Nordfeld-Höhle 2....", "Nordfeld-Höhle 1. ...", "Nordfeld-Höhle 2. ..."]
                .iter()
                .map(|t| (t.to_string(), painted(&bare, t, top)))
                .collect()
        } else {
            vec![(String::new(), crop)]
        };
        for (shown, img) in cases {
            let pixel = read_map_label(&img);
            let pixel_map = pixel.as_deref().and_then(canonical);
            let reads: Vec<_> = [3, 4, 2].iter().map(|&s| ocr_read(&mut ocr, &img, s)).collect();
            let line = serde_json::json!({
                "file": path,
                "shown": shown,
                "pixel": pixel,
                "pixel_map": pixel_map,
                "ocr": reads.iter().map(|r| serde_json::json!([r.0, r.1, r.2])).collect::<Vec<_>>(),
            });
            println!("{line}");
            let prefix = if german { format!("{shown}: ") } else { String::new() };
            count(format!("{prefix}pixel {}", pixel_map.as_deref().unwrap_or("-")));
            for (s, r) in [3, 4, 2].iter().zip(&reads) {
                count(format!("{prefix}ocr x{s} {}", r.2.as_deref().unwrap_or("-")));
                // Where the OCR and the pixels both give a map, they must give the same.
                if let (Some(o), Some(p)) = (&r.2, &pixel_map) {
                    if o != p {
                        count(format!("DIFFERENT {prefix}x{s}: ocr {o} / pixel {p} ({path})"));
                    }
                }
                if r.2.is_some() && pixel_map.is_none() {
                    count(format!("{prefix}ocr only x{s}: {} ({path})", r.2.as_deref().unwrap_or("")));
                }
            }
        }
    }
    for (k, n) in tally {
        println!("{n:6}  {k}");
    }
}

#[cfg(not(windows))]
fn main() {}
