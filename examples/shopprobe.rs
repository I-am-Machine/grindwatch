//! Runs the store window reading (`grindwatch::market_ocr`) on client screenshots and prints one JSON
//! line per frame: the light panels found, the rows and the kind read from the first one that
//! looks like a store. The tuning picture (names painted over) goes to `<out_dir>/<name>_shop.png`.
//! `cargo run --release --example shopprobe -- <out_dir> frame.png ...`
//! OCR: Windows OCR on Windows, tesseract elsewhere (if installed), as the tracker does.
use grindwatch::imageops::{load_png_rgba, prepare_for_ocr_ex, save_png_rgba, Rgba, OCR_PAD};
use grindwatch::market_ocr::{find_panels, lines_text, panel_for_ocr, parse_store, picked_band, read_area, read_window, tuning_picture};
use grindwatch::{Ocr, TextLine};
use std::path::Path;

#[cfg(windows)]
fn engine() -> (Box<dyn Ocr>, u32) {
    grindwatch::win::ocr::init_thread();
    let o = grindwatch::win::ocr::WinOcr::new("auto").expect("Windows OCR");
    let max = o.max_dim;
    (Box::new(o), max)
}

#[cfg(not(windows))]
fn engine() -> (Box<dyn Ocr>, u32) {
    struct Tess;
    impl Ocr for Tess {
        fn recognize_lines(&mut self, img: &grindwatch::imageops::Gray) -> Result<Vec<TextLine>, String> {
            let p = std::env::temp_dir().join(format!("shopprobe_{}.png", std::process::id()));
            grindwatch::imageops::save_png_gray(&p, img)?;
            let out = std::process::Command::new("tesseract").arg(&p).arg("stdout").args(["--psm", "11", "-l", "eng", "tsv"]).output().map_err(|e| e.to_string())?;
            let mut lines: std::collections::BTreeMap<(i64, i64, i64), (Vec<String>, f32, f32, f32, f32)> = Default::default();
            for row in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
                let f: Vec<&str> = row.split('\t').collect();
                if f.len() < 12 || f[0] != "5" || f[11].trim().is_empty() {
                    continue;
                }
                let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
                let e = lines.entry((n(2) as i64, n(3) as i64, n(4) as i64)).or_insert((Vec::new(), f32::MAX, f32::MAX, f32::MIN, f32::MIN));
                e.0.push(f[11].trim().to_string());
                (e.1, e.2, e.3, e.4) = (e.1.min(n(6)), e.2.min(n(7)), e.3.max(n(6) + n(8)), e.4.max(n(7) + n(9)));
            }
            Ok(lines.into_values().map(|(w, x0, y0, x1, y1)| TextLine { text: w.join(" "), x: x0, y: y0, w: x1 - x0, h: y1 - y0 }).collect())
        }
    }
    (Box::new(Tess), 2600)
}

fn read(ocr: &mut Box<dyn Ocr>, max_dim: u32, img: &Rgba) -> Vec<TextLine> {
    let (g, f) = prepare_for_ocr_ex(img, 3, true, max_dim, Some(true));
    let (s, pad) = (f.max(1) as f32, OCR_PAD as f32);
    ocr.recognize_lines(&g).unwrap_or_default().into_iter().map(|l| TextLine { x: l.x / s - pad, y: l.y / s - pad, w: l.w / s, h: l.h / s, ..l }).collect()
}

/// `--crops`: each picture is a window as the test mode saves it (`debug/markt-test/<stamp>_panel.png`),
/// read as the watcher reads it (`read_window`); its lines go to `<out_dir>/<stamp>_panel.txt`
/// in the test mode's format, for `panelparse`. To compare: `--raw` reads the picture as it is,
/// `--ocr` the picture `panel_for_ocr` makes, both without the prices from the pixels. At the end
/// on stderr: how many windows needed a second OCR read (the title bar, see `read_window`), each
/// read costs live time.
fn crops(out_dir: &str, how: Option<String>, paths: impl Iterator<Item = String>) {
    let (mut ocr, max_dim) = engine();
    let mut db = grindwatch::loot::Prices::embedded();
    let (mut windows, mut reads, mut twice) = (0, 0, Vec::new());
    for path in paths {
        let crop = load_png_rgba(Path::new(&path)).unwrap();
        let mut n = 0;
        let lines = match how.as_deref() {
            Some("--raw") => read(&mut ocr, max_dim, &crop),
            Some(_) => read(&mut ocr, max_dim, &panel_for_ocr(&crop, picked_band(&crop))),
            None => read_window(&crop, &mut db, &mut |img: &Rgba| {
                n += 1;
                Some(read(&mut ocr, max_dim, img))
            })
            .map(|r| r.lines)
            .unwrap_or_default(),
        };
        let name = Path::new(&path).file_name().unwrap().to_string_lossy().replace(".png", ".txt");
        windows += 1;
        reads += n;
        if n > 1 {
            twice.push(name.replace("_panel.txt", ""));
        }
        std::fs::write(Path::new(out_dir).join(name), lines_text(&lines)).unwrap();
    }
    if how.is_none() {
        eprintln!("{windows} Fenster, {reads} OCR-Lesungen, Titelleiste extra gelesen bei {}: {}", twice.len(), twice.join(" "));
    }
}

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let out_dir = args.next().expect("usage: shopprobe <out_dir> [--cells | --crops [--raw | --ocr]] <frame.png>...");
    std::fs::create_dir_all(&out_dir).unwrap();
    // `--cells`: the prices each picture shows, read from its pixels as the watcher does: x, y, width,
    // value and the stack count over the row's icon (null where none is read).
    if args.next_if_eq("--cells").is_some() {
        for path in args {
            let crop = load_png_rgba(Path::new(&path)).unwrap();
            let pic = panel_for_ocr(&crop, picked_band(&crop));
            let cells: Vec<_> = grindwatch::market_ocr::price_cells(&pic).iter().map(|c| serde_json::json!([c.rect.x, c.rect.y, c.rect.w, c.value, grindwatch::market_ocr::icon_count(&crop, c)])).collect();
            println!("{}", serde_json::json!({ "file": Path::new(&path).file_name().unwrap().to_string_lossy(), "cells": cells }));
        }
        return;
    }
    if args.next_if_eq("--crops").is_some() {
        let how = args.next_if(|a| a == "--raw" || a == "--ocr");
        return crops(&out_dir, how, args);
    }
    let (mut ocr, max_dim) = engine();
    let mut db = grindwatch::loot::Prices::embedded();
    for path in args {
        let frame = load_png_rgba(Path::new(&path)).unwrap();
        let t = std::time::Instant::now();
        let panels = find_panels(&frame);
        let pixel_ms = t.elapsed().as_secs_f64() * 1000.0;
        let mut found = serde_json::Value::Null;
        for p in &panels {
            let Some(a) = read_area(&frame, p) else { continue };
            let crop = frame.crop(a.x as i32, a.y as i32, a.w, a.h);
            let lines = read(&mut ocr, max_dim, &panel_for_ocr(&crop, picked_band(&crop)));
            let scan = parse_store(&lines, &mut db);
            if !scan.store_like() {
                continue;
            }
            let (pic, text) = tuning_picture(&crop, &lines, &scan);
            let stem = Path::new(&path).file_stem().unwrap().to_string_lossy().into_owned();
            save_png_rgba(&Path::new(&out_dir).join(format!("{stem}_shop.png")), &pic).unwrap();
            std::fs::write(Path::new(&out_dir).join(format!("{stem}_shop.txt")), text).unwrap();
            found = serde_json::json!({
                "area": [a.x, a.y, a.w, a.h],
                "kind": scan.kind.map(|k| k.word()),
                "own": scan.own,
                "npc": scan.npc,
                "usable": scan.usable(),
                "rows": scan.rows.iter().map(|r| serde_json::json!([r.item, r.price, r.amount])).collect::<Vec<_>>(),
                "lines": lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>(),
            });
            break;
        }
        if std::env::var_os("SHOPPROBE_DEBUG").is_some() {
            for p in &panels {
                let Some(a) = read_area(&frame, p) else { continue };
                let crop = frame.crop(a.x as i32, a.y as i32, a.w, a.h);
                if let Some(b) = grindwatch::market_ocr::picked_band(&crop) {
                    let l = read(&mut ocr, max_dim, &grindwatch::market_ocr::picked_for_ocr(&crop, b));
                    eprintln!("picked {:?}: {:?}", b, l.iter().map(|l| (l.x, l.y, l.text.clone())).collect::<Vec<_>>());
                }
                let lines = read(&mut ocr, max_dim, &panel_for_ocr(&crop, picked_band(&crop)));
                eprintln!("panel {:?} info {:?}", a, grindwatch::market_ocr::parse_item_info(&lines, &mut db));
            }
        }
        // The watcher over a few scans, as the tracker runs it: rows, merchant, options.
        let mut watch = grindwatch::market_ocr::ShopWatch::default();
        for k in 0..4 {
            let out = watch.scan(&frame, 100.0 + k as f64 * 3.0, &mut db, false, &mut |img: &Rgba| Some(read(&mut ocr, max_dim, img)));
            if !out.rows.is_empty() {
                println!(
                    "{}",
                    serde_json::json!({ "scan": k, "kind": out.kind.map(|k| k.word()), "merchant": out.merchant, "shop": out.shop,
                        "rows": out.rows.iter().map(|r| serde_json::json!([r.item, r.price, r.amount, r.affixes])).collect::<Vec<_>>() })
                );
            }
        }
        let panels: Vec<_> = panels.iter().map(|p| serde_json::json!({"rect": [p.rect.x, p.rect.y, p.rect.w, p.rect.h], "title": p.title})).collect();
        println!("{}", serde_json::json!({ "file": path, "panels": panels, "pixel_ms": (pixel_ms * 10.0).round() / 10.0, "store": found }));
    }
}
