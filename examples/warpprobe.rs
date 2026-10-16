//! What the map readers make of a client picture that is not drawn 1:1 at the usual places:
//! the author's frames turned into what another client might deliver (the game's 1920 x 1080
//! picture stretched to a taller window, or shifted down), each reader run on it.
//! `cargo run --example warpprobe -- [--cut | --seq] frame.png|folder ...`
//!
//! `--cut`: how the box cuts long names ("Northern Cave Lu...") and what `mapnames::canonical`
//! makes of each cut. `--seq`: one line per picture of a sequence of one window (loading
//! screen, the map at the usual place and in the box found), unchanged pictures.
use grindwatch::hud;
use grindwatch::imageops::{load_png_rgba, Rgba};
use grindwatch::minimap;
use std::collections::BTreeMap;
use std::path::Path;

fn label_ink(p: [u8; 4]) -> bool {
    p[0] >= 200 && p[1] >= 190 && p[2] <= 120
}

/// The top `h` rows of `src` stretched to `to` rows, nearest row (as a 1920 x 1080 back buffer
/// shown in a 1920 x 1113 window without filtering).
fn stretched(src: &Rgba, h: u32, to: u32) -> Rgba {
    let mut out = Rgba::new(src.w, to);
    for y in 0..to {
        let sy = ((y as u64 * h as u64) / to as u64) as u32;
        let (a, b) = ((sy * src.w * 4) as usize, (y * src.w * 4) as usize);
        out.data[b..b + (src.w * 4) as usize].copy_from_slice(&src.data[a..a + (src.w * 4) as usize]);
    }
    out
}

/// The same, with linear filtering between the two nearest rows.
fn stretched_linear(src: &Rgba, h: u32, to: u32) -> Rgba {
    let mut out = Rgba::new(src.w, to);
    for y in 0..to {
        let f = (y as f64 + 0.5) * h as f64 / to as f64 - 0.5;
        let y0 = f.floor().max(0.0) as u32;
        let y1 = (y0 + 1).min(h - 1);
        let t = (f - y0 as f64).clamp(0.0, 1.0);
        for x in 0..src.w {
            let (p, q) = (src.px(x, y0), src.px(x, y1));
            let i = ((y * src.w + x) * 4) as usize;
            for c in 0..4 {
                out.data[i + c] = (p[c] as f64 * (1.0 - t) + q[c] as f64 * t).round() as u8;
            }
        }
    }
    out
}

/// `src` moved down by `dy` rows (black above).
fn shifted(src: &Rgba, dy: u32) -> Rgba {
    let mut out = Rgba::new(src.w, src.h + dy);
    let row = (src.w * 4) as usize;
    out.data[dy as usize * row..].copy_from_slice(&src.data);
    out
}

fn readers(frame: &Rgba) -> Vec<(&'static str, String)> {
    let found = minimap::find(frame);
    let coords = minimap::coordinates(frame);
    let label = hud::map_label_box(frame);
    let boxed = label.and_then(|(x, y, w, h)| hud::read_map_label(&frame.crop(x, y, w, h)));
    let usual = hud::usual_map_label(frame);
    let under = found.and_then(|at| hud::map_label_under(frame, at));
    let icons = hud::autohunt_state(frame);
    // Where the text sits in the box found: its cell top in the text area.
    let top = label.and_then(|(x, y, w, h)| {
        let c = frame.crop(x, y, w, h);
        grindwatch::uifont::read_line(&c, (0, c.w as i32), (0, c.h as i32 - grindwatch::uifont::CELL as i32 + 1), &label_ink).map(|(_, _, t)| t)
    });
    let usual_top = frame.w.checked_sub(142).and_then(|x| {
        let c = frame.crop(x as i32, 150, 119, 45);
        grindwatch::uifont::read_line(&c, (0, c.w as i32), (0, c.h as i32 - grindwatch::uifont::CELL as i32 + 1), &label_ink).map(|(_, _, t)| t + 150)
    });
    vec![
        ("loading", hud::is_loading_screen(frame).to_string()),
        ("find", format!("{found:?}")),
        ("coords", format!("{:?}", coords.map(|c| c.1))),
        ("box", format!("{label:?}")),
        ("box read", format!("{boxed:?}")),
        ("box top", format!("{top:?}")),
        ("text top", format!("{usual_top:?}")),
        ("usual", format!("{usual:?}")),
        ("under", format!("{under:?}")),
        ("icons", format!("{icons:?}")),
        // Where the box's yellow text is, as the map report says it (`hud::label_ink_rows`).
        ("ink", format!("{:?}", hud::label_ink_rows(frame))),
    ]
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--cut") {
        args.remove(0);
        for name in args.iter().map(String::as_str).chain(["Mt. Mjolnir Northern Foot", "Mt. Mjolnir North Side", "Northern Cave Luanda", "Prontera Market Street", "Al De Baran, the Border City", "Comodo, the Beach Town", "Payon Cave 1F", "Mjolnir Dead Pit 2F"]) {
            let w = grindwatch::uifont::width(name);
            let cuts: Vec<String> = (4..name.chars().count())
                .map(|n| format!("{}...", name.chars().take(n).collect::<String>().trim_end()))
                .filter(|c| grindwatch::uifont::width(c).is_some_and(|w| (95..=118).contains(&w)))
                .map(|c| format!("{c} ({:?}) -> {:?}", grindwatch::uifont::width(&c), grindwatch::mapnames::canonical(&c)))
                .collect();
            println!("{name}: width {w:?}, canonical {:?}\n  {}", grindwatch::mapnames::canonical(name), cuts.join("\n  "));
        }
        return;
    }
    let seq = args.first().is_some_and(|a| a == "--seq");
    if seq {
        args.remove(0);
    }
    let paths: Vec<String> = args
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
    // Per variant and reader: how often each result kind came out.
    let mut tally: BTreeMap<(String, &'static str), BTreeMap<String, usize>> = BTreeMap::new();
    for path in &paths {
        let Ok(frame) = load_png_rgba(Path::new(path)) else { continue };
        if seq {
            // A sequence of one window: loading screens and what the map readers say per picture.
            let label = hud::map_label_box(&frame);
            let boxed = label.and_then(|(x, y, w, h)| hud::read_map_label(&frame.crop(x, y, w, h)));
            println!(
                "{}  {}x{}  loading={}  black={}  usual={:?}  box={:?}",
                Path::new(path).file_name().unwrap().to_string_lossy(),
                frame.w,
                frame.h,
                hud::is_loading_screen(&frame),
                grindwatch::lobby::out_of_game(&frame),
                hud::usual_map_label(&frame),
                boxed
            );
            continue;
        }
        if frame.w < 1000 || frame.h < 1080 || hud::usual_map_label(&frame).is_none() {
            continue;
        }
        let name = Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
        let top = stretched(&frame, 1080, 1080);
        let variants: Vec<(String, Rgba)> = vec![
            ("as is (1080)".into(), top.clone()),
            ("nearest 1080->1113".into(), stretched(&frame, 1080, 1113)),
            ("linear 1080->1113".into(), stretched_linear(&frame, 1080, 1113)),
            ("shift 33".into(), shifted(&top, 33)),
            ("shift 1".into(), shifted(&top, 1)),
            ("up 1".into(), top.crop(0, 1, top.w, top.h - 1)),
        ];
        for (v, img) in variants {
            let r = readers(&img);
            println!("{name} [{v}]: {}", r.iter().map(|(k, x)| format!("{k}={x}")).collect::<Vec<_>>().join("  "));
            for (k, x) in r {
                let kind = match k {
                    "find" | "box" => if x == "None" { "none".into() } else { "found".into() },
                    "box top" | "text top" => x,
                    _ => if x == "None" { "none".into() } else if x == "true" || x == "false" { x } else { "read".into() },
                };
                *tally.entry((v.clone(), k)).or_default().entry(kind).or_default() += 1;
            }
        }
    }
    println!();
    for ((v, k), counts) in &tally {
        println!("{v:22} {k:9} {counts:?}");
    }
}
