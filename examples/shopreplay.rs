//! Replays the test mode's captures (`debug/markt-test/<stamp>_panel.png` and `.txt`) through
//! `ShopWatch::scan`, one scan per capture in the order they were made: the capture on the game
//! world, beside it the last store window read up to a minute before (as if it stayed open), the
//! recorded lines as the OCR's. Prints what the watch decided (its notes) and the rows it handed
//! on. The frames of the client are not kept by the test mode: windows that were open together
//! but read in different scans only meet here as far as this guess of the store goes.
//! `cargo run --release --example shopreplay -- <dir> <from HH:MM> [<to HH:MM> [<YYYY-MM-DD>]]`
use grindwatch::imageops::{load_png_rgba, Rgba};
use grindwatch::market_ocr::{find_panels, parse_store, read_area, Rect, ShopWatch};
use grindwatch::TextLine;
use std::path::{Path, PathBuf};

fn lines(text: &str) -> Vec<TextLine> {
    text.lines()
        .filter_map(|l| {
            let (pos, t) = l.split_once(" | ")?;
            let n: Vec<f32> = pos.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            (n.len() == 4).then(|| TextLine { text: t.to_string(), x: n[0], y: n[1], w: n[2], h: n[3] })
        })
        .collect()
}

struct Shot {
    stem: String,
    img: Rgba,
    lines: Vec<TextLine>,
    title: Vec<TextLine>,
}

fn load(dir: &Path, stem: &str) -> Option<Shot> {
    let img = load_png_rgba(&dir.join(format!("{stem}_panel.png"))).ok()?;
    let read = lines(&std::fs::read_to_string(dir.join(format!("{stem}_panel.txt"))).ok()?);
    let title = std::fs::read_to_string(dir.join(format!("{stem}_titel.txt"))).map(|t| lines(&t)).unwrap_or_default();
    Some(Shot { stem: stem.to_string(), img, lines: read, title })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(&args[0]);
    let (from, to) = (args[1].clone(), args.get(2).cloned().unwrap_or_else(|| "24:00".into()));
    let day = args.get(3).cloned().unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string());
    let mut stems: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| {
            let e = e.ok()?;
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix("_panel.txt")?.to_string();
            let t = e.metadata().ok()?.modified().ok()?;
            let local: chrono::DateTime<chrono::Local> = t.into();
            let hm = local.format("%H:%M").to_string();
            (local.format("%Y-%m-%d").to_string() == day && hm >= from && hm < to).then_some((t, stem))
        })
        .collect();
    stems.sort();
    // The descriptions of the client (which rows are equipment), read before the replay.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while grindwatch::itemdesc::get("Elunium").is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let mut db = grindwatch::loot::Prices::embedded();
    let mut watch = ShopWatch::default();
    let mut store: Option<(Shot, f64)> = None;
    let t0 = stems.first().map(|s| s.0).unwrap_or(std::time::UNIX_EPOCH);
    let mut sent = 0;
    for (t, stem) in &stems {
        let Some(shot) = load(&dir, stem) else { continue };
        let now = t.duration_since(t0).map(|d| d.as_secs_f64()).unwrap_or(0.0) + 100.0;
        // A store window (its words or rows) stands alone; anything else beside the last store.
        let is_store = parse_store(&shot.lines, &mut db).kind.is_some();
        // The capture, and the last store window beside it (unless the capture is a store).
        let mut placed: Vec<(&Shot, u32, u32)> = Vec::new();
        if is_store {
            placed.push((&shot, 10, 10));
        } else {
            // The store as it was a minute ago at most.
            if let Some((s, _)) = store.as_ref().filter(|(_, at)| now - at <= 60.0) {
                placed.push((s, 10, 10));
            }
            let x = placed.first().map_or(10, |p| p.0.img.w + 60);
            placed.push((&shot, x, 10));
        }
        let (w, h) = (placed.iter().map(|p| p.1 + p.0.img.w).max().unwrap_or(10).max(1380) + 20, placed.iter().map(|p| p.2 + p.0.img.h).max().unwrap_or(10).max(880) + 20);
        let mut f = Rgba::new(w, h);
        for (i, px) in f.data.chunks_mut(4).enumerate() {
            let v = 40 + (i * 7 % 23) as u8;
            px.copy_from_slice(&[v, v + 5, v / 2, 255]);
        }
        for (s, x, y) in &placed {
            for yy in 0..s.img.h {
                for xx in 0..s.img.w {
                    let (i, j) = ((((y + yy) * f.w + x + xx) * 4) as usize, ((yy * s.img.w + xx) * 4) as usize);
                    f.data[i..i + 4].copy_from_slice(&s.img.data[j..j + 4]);
                }
            }
        }
        let areas: Vec<Rect> = find_panels(&f).iter().filter_map(|p| read_area(&f, p)).collect();
        let over = |a: &Rect, x: u32, y: u32, s: &Shot| {
            let w = (a.x + a.w).min(x + s.img.w).saturating_sub(a.x.max(x)) as u64;
            w * (a.y + a.h).min(y + s.img.h).saturating_sub(a.y.max(y)) as u64
        };
        let mut reads: Vec<((u32, u32), Vec<TextLine>, Vec<TextLine>)> = Vec::new();
        for (s, x, y) in &placed {
            let Some(a) = areas.iter().max_by_key(|a| over(a, *x, *y, s)).filter(|a| over(a, *x, *y, s) > 0) else { continue };
            let (dx, dy) = (*x as f32 - a.x as f32, *y as f32 - a.y as f32);
            let shift = |ls: &[TextLine]| ls.iter().map(|l| TextLine { x: l.x + dx, y: l.y + dy, ..l.clone() }).collect::<Vec<_>>();
            reads.push(((a.w, a.h), shift(&s.lines), shift(&s.title)));
        }
        let mut ocr = |pic: &Rgba| {
            if let Some(r) = reads.iter().find(|r| r.0 == (pic.w, pic.h)) {
                return Some(r.1.clone());
            }
            // The title bar of a store, read on its own: as wide as the store's panel.
            Some(reads.iter().find(|r| r.0 .0 == pic.w && pic.h < r.0 .1).map(|r| r.2.clone()).unwrap_or_default())
        };
        let out = watch.scan(&f, now, &mut db, false, &mut ocr);
        let local: chrono::DateTime<chrono::Local> = (*t).into();
        for n in &out.notes {
            println!("{} {:>7}  {}", local.format("%H:%M:%S"), shot.stem, n);
        }
        for r in &out.rows {
            sent += 1;
            println!("{} {:>7}  -> {} | {} z | {:?} | {}", local.format("%H:%M:%S"), shot.stem, r.item, r.price, r.amount, r.affixes.join(" | "));
        }
        if is_store {
            store = Some((shot, now));
        }
    }
    println!("{} Aufnahmen, {} Zeilen weitergegeben", stems.len(), sent);
}
