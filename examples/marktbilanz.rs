//! The balance of the market reading over recordings (`grindwatch::marketcheck`): for every store
//! looked at, the rows its window showed (the prices in the client's price font, read from the
//! pixels of every picture of it) against the rows the market reading handed on, the rows it
//! dropped with a reason, and what the market server keeps. Every price shown that nothing took
//! is a gap, every row handed on with a price no picture shows was read wrong.
//!
//!   cargo run --release --example marktbilanz -- <Ordner> [--db <markt.sqlite>] [--install <id>] [--luecken <Ordner>] [--alle]
//!
//! <Ordner>: a recording (`%APPDATA%\Grindwatch\debug\markt-test`), or the records the trackers
//! sent the server (`%APPDATA%\Grindwatch\markt-aufnahmen`, every `<install>/<day>/` in it, or one
//! of them). `--db`: also ask the server's database whether each row handed on arrived (same
//! item and price, of the store's merchant or the Shop Search's store, read within three hours;
//! the installation from the folder's name, or `--install`). `--luecken`: a picture of each gap's
//! row (the window's width, the row's height) into that folder. `--alle`: every store, not only
//! those with something missing.
use grindwatch::imageops::{load_png_rgba, save_png_rgba, Rgba};
use grindwatch::market_ocr::{panel_for_ocr, picked_band, price_cells, PriceCell};
use grindwatch::marketcheck::{balance, visits, Visit};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The folders under `dir` (it too) that hold records, at most two levels down.
fn recordings(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut subs = Vec::new();
    let mut has = false;
    for e in rd.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            subs.push(e.path());
        } else if !has && e.file_name().to_string_lossy().ends_with(grindwatch::marketrec::META) {
            has = true;
        }
    }
    if has {
        out.push(dir.to_path_buf());
    }
    if depth > 0 {
        subs.sort();
        for s in subs {
            recordings(&s, depth - 1, out);
        }
    }
}

fn zeny(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// A record's time ("2026-10-16 15:52:59.123", local) as Unix seconds.
fn unix(wall: &str) -> Option<i64> {
    use chrono::TimeZone;
    let t = chrono::NaiveDateTime::parse_from_str(wall, "%Y-%m-%d %H:%M:%S%.3f").ok()?;
    chrono::Local.from_local_datetime(&t).earliest().map(|t| t.timestamp())
}

fn short(wall: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(wall, "%Y-%m-%d %H:%M:%S%.3f").map_or_else(|_| wall.to_string(), |t| t.format("%d.%m. %H:%M:%S").to_string())
}

fn kind_word(k: &str) -> &'static str {
    match k {
        "vending" => "Verkaufsstand",
        "buying" => "Kauf-Shop",
        "search" => "Shop-Suche",
        _ => "Laden",
    }
}

#[derive(Default)]
struct Totals {
    visits: usize,
    with_pictures: usize,
    shown: usize,
    handed: usize,
    dropped: usize,
    gaps: usize,
    gap_visits: usize,
    unseen: usize,
    checked: usize,
    arrived: usize,
    unnamed: usize,
    reasons: HashMap<String, usize>,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let Some(root) = args.first().filter(|a| !a.starts_with("--")).map(PathBuf::from) else {
        eprintln!("marktbilanz <Ordner> [--db <markt.sqlite>] [--install <id>] [--luecken <Ordner>] [--alle]");
        std::process::exit(2);
    };
    let all = args.iter().any(|a| a == "--alle");
    let gaps_dir = opt("--luecken").map(PathBuf::from);
    if let Some(d) = &gaps_dir {
        let _ = std::fs::create_dir_all(d);
    }
    let db = opt("--db").and_then(|p| rusqlite::Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok());
    let mut dirs = Vec::new();
    recordings(&root, 2, &mut dirs);
    let mut t = Totals::default();
    for dir in &dirs {
        let scans = match grindwatch::marketrec::load(dir) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{e}");
                continue;
            }
        };
        // A day folder of the server: its installation is the folder above.
        let install = opt("--install").or_else(|| {
            let up = dir.parent()?.file_name()?.to_string_lossy().into_owned();
            (dir.file_name()?.to_string_lossy().len() == 10 && up.len() >= 8).then_some(up)
        });
        println!("== {} ({} Records{})", dir.display(), scans.len(), install.as_deref().map(|i| format!(", Installation {}", &i[..8.min(i.len())])).unwrap_or_default());
        let vs = visits(&scans);
        // The pictures of the store a client looked at last, for a visit that kept none (each
        // picture goes to the server once per client: a store opened again may have none).
        let mut last: HashMap<(i64, String, Option<String>), Vec<(String, Rgba, Vec<PriceCell>)>> = HashMap::new();
        for v in &vs {
            let mut pics: Vec<(String, Rgba, Vec<PriceCell>)> = v
                .pictures
                .iter()
                .filter_map(|f| {
                    let img = load_png_rgba(&dir.join(f)).ok()?;
                    let cells = price_cells(&panel_for_ocr(&img, picked_band(&img)));
                    Some((f.clone(), img, cells))
                })
                .collect();
            let key = (v.client, v.kind.clone(), v.merchant.clone());
            let borrowed = pics.is_empty();
            if borrowed {
                pics = last.get(&key).cloned().unwrap_or_default();
            } else {
                last.insert(key, pics.clone());
            }
            let prices: Vec<Vec<u64>> = pics.iter().map(|(_, _, c)| c.iter().map(|c| c.value).collect()).collect();
            let handed: Vec<_> = v.handed.iter().map(|(r, _)| r.clone()).collect();
            let b = balance(&prices, &handed, &v.dropped);
            t.visits += 1;
            t.with_pictures += (!pics.is_empty()) as usize;
            t.shown += b.shown;
            t.handed += b.handed;
            t.dropped += b.dropped;
            t.gaps += b.gaps.iter().map(|g| g.1).sum::<usize>();
            t.gap_visits += (!b.gaps.is_empty()) as usize;
            t.unseen += b.unseen.len();
            for d in &v.dropped {
                *t.reasons.entry(d.2.clone()).or_default() += 1;
            }
            // What the server keeps of the rows handed on.
            let mut missing: Vec<String> = Vec::new();
            if let Some(db) = &db {
                for (r, wall) in &v.handed {
                    let (merchant, shop) = if v.kind == "search" { (String::new(), r.shop.clone().unwrap_or_default()) } else { (v.merchant.clone().unwrap_or_default(), String::new()) };
                    if merchant.is_empty() && shop.is_empty() {
                        t.unnamed += 1;
                        continue;
                    }
                    let at = unix(wall).unwrap_or(0);
                    let n: i64 = db
                        .query_row(
                            "SELECT COUNT(*) FROM obs WHERE lower(item) = lower(?1) AND price = ?2 AND seen_at BETWEEN ?3 AND ?4 AND (?5 = '' OR merchant = ?5) AND (?6 = '' OR shop = ?6) AND (?7 = '' OR install = ?7)",
                            rusqlite::params![r.item, r.price as i64, at - 3 * 3600, at + 3 * 3600, merchant, shop, install.clone().unwrap_or_default()],
                            |row| row.get(0),
                        )
                        .unwrap_or(0);
                    t.checked += 1;
                    if n > 0 {
                        t.arrived += 1;
                    } else {
                        missing.push(format!("{} ({} z)", r.item, zeny(r.price)));
                    }
                }
            }
            if !all && b.gaps.is_empty() && b.unseen.is_empty() && missing.is_empty() {
                continue;
            }
            print_visit(v, &b, pics.len(), borrowed, &missing);
            for (price, n) in &b.gaps {
                // The picture showing the price most often, and the row's band in it.
                let best = pics.iter().max_by_key(|(_, _, c)| c.iter().filter(|c| c.value == *price).count());
                let Some((file, img, cells)) = best else { continue };
                println!("    LÜCKE: {n} Zeile(n) zu {} z im Bild, nichts weitergegeben, kein Grund notiert (Bild {file})", zeny(*price));
                if let (Some(d), Some(c)) = (&gaps_dir, cells.iter().find(|c| c.value == *price)) {
                    let y = c.rect.y.saturating_sub(14);
                    let h = (c.rect.h + 28).min(img.h - y);
                    let crop = img.crop(0, y as i32, img.w, h);
                    let name = format!("{}_{}.png", file.trim_end_matches(".png"), price);
                    let _ = save_png_rgba(&d.join(&name), &crop);
                    println!("           Ausschnitt: {}", d.join(name).display());
                }
            }
            for r in &b.unseen {
                println!("    PREIS NICHT IM BILD: {} zu {} z weitergegeben, kein Bild des Ladens zeigt diesen Preis", r.item, zeny(r.price));
            }
            for m in &missing {
                println!("    NICHT BEIM SERVER: {m}");
            }
        }
    }
    println!();
    println!("Gesamt: {} Läden/Suchen angeschaut, {} davon mit Bild.", t.visits, t.with_pictures);
    println!("  Zeilen im Bild gezeigt:    {} (je Preis die höchste Zahl in einem Bild des Ladens)", t.shown);
    println!("  weitergegeben:             {}", t.handed);
    println!("  verworfen mit Grund:       {}", t.dropped);
    let mut reasons: Vec<_> = t.reasons.iter().collect();
    reasons.sort_by(|a, b| b.1.cmp(a.1));
    for (r, n) in reasons {
        println!("      {n:>5}  {r}");
    }
    println!("  Lücken ohne Grund:         {} Zeilen in {} Läden", t.gaps, t.gap_visits);
    println!("  Preis in keinem Bild:      {} Zeilen", t.unseen);
    if db.is_some() {
        println!("  beim Server angekommen:    {} von {} geprüften Zeilen ({} ohne Händler/Shop nicht prüfbar)", t.arrived, t.checked, t.unnamed);
    }
}

fn print_visit(v: &Visit, b: &grindwatch::marketcheck::Balance, pictures: usize, borrowed: bool, missing: &[String]) {
    let who = match (&v.merchant, v.kind.as_str()) {
        (_, "search") => "Shop-Suche".to_string(),
        (Some(m), k) => format!("{} {m}", kind_word(k)),
        (None, k) => format!("{} (Händler nicht gelesen)", kind_word(k)),
    };
    println!(
        "  {who}, {}, {} bis {}, {}: {} Records, {} Bilder{}",
        v.map.as_deref().unwrap_or("Map unbekannt"),
        short(&v.from),
        short(&v.to),
        v.char.as_deref().unwrap_or("Char unbekannt"),
        v.records,
        pictures,
        if borrowed { " (vom letzten Besuch desselben Ladens)" } else { "" }
    );
    println!("    im Bild {} Zeilen, weitergegeben {}, verworfen mit Grund {}{}", b.shown, b.handed, b.dropped, if missing.is_empty() { String::new() } else { format!(", {} nicht beim Server", missing.len()) });
}
