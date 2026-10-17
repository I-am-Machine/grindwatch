//! Replays a walk through the stores recorded in the market reading's test mode, scan by scan,
//! through the market reading (`ShopWatch::scan`) as the tracker runs it, and prints what came of
//! every scan: the rows handed on with refine, cards and options, and the notes: which row an
//! item window went to, which piece an enchantment's window went to, which row was picked. So
//! the piece association can be measured on what the client really showed, again after every
//! change of the market reading, without walking again.
//!
//! Recording (Windows):
//!   1. Test mode on: create the empty file `%APPDATA%\Grindwatch\debug\markt-test.flag`, best
//!      before starting the tracker (it looks for the file every 5 s; a recording begun while it
//!      runs starts with an "Anlauf", see below).
//!   2. Walk: open stores, click rows, open the item windows of pieces and the enchantments'
//!      windows from their slots, use Shop Search. Every scan that reads a window, hands rows on
//!      or sees windows open, close or change keeps `<stem>_meta.json` in
//!      `%APPDATA%\Grindwatch\debug\markt-test\` (client, character, map, frame size, tick, every
//!      window's place, fingerprint and exact pixels as a number, the OCR's lines, what the
//!      tracker made of it), with the picture of the window read (`<stem>_panel.png`,
//!      `<stem>_titel.png`). The stem is date, time to the tenth and window ("1014-2140123-w0");
//!      a stem taken already gets "-2", "-3", ..., so no record overwrites another. No full
//!      frames: a walk of an hour is a few MB.
//!   3. Test mode off: delete the flag file.
//!
//! Replaying:
//!   cargo run --release --example walkreplay -- "%APPDATA%\Grindwatch\debug\markt-test"
//!   options: --all     every scan, also those that handed nothing on and noted nothing
//!            --json    one JSON line per scan instead of text
//!            --no-ocr  no Windows OCR for a picture without recorded lines (it reads nothing)
//!
//! Each scan's frame is built from the recorded windows' pictures where they were, on a grey
//! that is no window to the market reading; every OCR call gets the lines the same picture gave
//! live (Windows OCR only for a picture without recorded lines: after a change of how windows
//! are cut or prepared for the OCR, or a window live did not read). A scan whose outcome is not
//! what the tracker made of it live (other rows or notes, or a window read where live read none,
//! or the other way round) is marked "anders als live" with the live outcome: that is what a
//! change did. The summary counts the
//! scans, the OCR calls by where their lines came from, the item and enchantment windows by
//! whether they went to a row, and the scans that came out other than live.
//!
//! What the replay cannot know is marked, never hidden:
//!   "ungefähr"            a window not read in that scan is pasted from a picture with the same
//!                         fingerprint whose lowest bits were others live (only a read keeps the
//!                         exact pixels; the market reading compares no more of a window not read).
//!   "Bild nicht wie live" the rebuilt frame does not show the recorded windows in the same places
//!                         with the same fingerprints (a picture missing from the folder, say).
//!   "Anlauf"              the client's recording began while the tracker had been reading its
//!                         windows: live knew windows and rows from before, the replay starts
//!                         empty (it reads the windows of the first scan, whose pictures are kept
//!                         for that, and hands on rows live had handed on before). Its scans count
//!                         apart until the first one that reads a store and comes out as live.
//! The market reading notes no picked row of the Shop Search window (it keeps that window out of
//! the stores), so the replay shows none either; the picked row of a store is in the store's note
//! ("markiert: ...").
//! The pictures of the walk are panels as `examples/panelparse.rs` takes them too
//! (`<stem>_panel.txt`), so they can become fixtures (`<stem>_truth.json`) as before.
use grindwatch::imageops::Rgba;
use grindwatch::marketrec::{load, replay, Live, Step};
use grindwatch::TextLine;
use std::collections::BTreeMap;
use std::path::Path;

/// Windows OCR as the tracker reads windows (dark text on white), made when first needed.
#[cfg(windows)]
fn windows_ocr() -> impl FnMut(&Rgba) -> Option<Vec<TextLine>> {
    use grindwatch::imageops::{prepare_for_ocr_ex, OCR_PAD};
    use grindwatch::Ocr;
    let mut engine: Option<Option<grindwatch::win::ocr::WinOcr>> = None;
    move |img: &Rgba| {
        let o = engine
            .get_or_insert_with(|| {
                grindwatch::win::ocr::init_thread();
                grindwatch::win::ocr::WinOcr::new("auto").map_err(|e| eprintln!("Windows-OCR fehlt: {e}")).ok()
            })
            .as_mut()?;
        let (g, f) = prepare_for_ocr_ex(img, 3, true, o.max_dim, Some(true));
        let (s, pad) = (f.max(1) as f32, OCR_PAD as f32);
        let lines = o.recognize_lines(&g).ok()?;
        Some(lines.into_iter().map(|l| TextLine { x: l.x / s - pad, y: l.y / s - pad, w: l.w / s, h: l.h / s, ..l }).collect())
    }
}

#[cfg(not(windows))]
fn windows_ocr() -> impl FnMut(&Rgba) -> Option<Vec<TextLine>> {
    |_: &Rgba| None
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

/// The outcome as text, one line each: the store (also when it handed nothing on), the rows
/// handed on, the notes.
fn outcome_lines(l: &Live) -> Vec<String> {
    let mut out = Vec::new();
    if !l.rows.is_empty() || l.kind.is_some() {
        out.push(format!("{} | Händler {} | Shop {}", l.kind.as_deref().unwrap_or("-"), l.merchant.as_deref().unwrap_or("-"), l.shop.as_deref().unwrap_or("-")));
    }
    // The offers of the Shop Search with their store's title in front.
    for r in l.rows.iter().chain(&l.search) {
        let shop = r.shop.as_ref().map(|s| format!("Shop-Suche {s} | ")).unwrap_or_default();
        let mut s = format!("+ {shop}{} | {} z", r.item, zeny(r.price));
        if let Some(a) = r.amount {
            s.push_str(&format!(" | {a} Stück"));
        }
        if !r.cards.is_empty() {
            s.push_str(&format!(" | Karten: {}", r.cards.join(", ")));
        }
        if !r.affixes.is_empty() {
            s.push_str(&format!(" | Affixe: {}", r.affixes.join(" | ")));
        }
        out.push(s);
    }
    out.extend(l.notes.iter().map(|n| format!("# {n}")));
    out
}

/// What a note says about where a window went: its kind ("Item-Fenster") and whether it went to
/// a row or a piece.
fn note_kind(n: &str) -> Option<(String, &'static str)> {
    let (kind, _) = n.split_once(':')?;
    if !kind.ends_with("Fenster") {
        return None;
    }
    let how = if n.contains("kein Shop offen") {
        "kein Shop offen"
    } else if n.contains("nicht zugeordnet") || n.contains("keiner Zeile zugeordnet") {
        "nicht zugeordnet"
    } else {
        "zugeordnet"
    };
    Some((kind.to_string(), how))
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |f: &str| args.iter().position(|a| a == f).map(|i| args.remove(i)).is_some();
    let (all, json, no_ocr) = (flag("--all"), flag("--json"), flag("--no-ocr"));
    let [dir] = args.as_slice() else {
        eprintln!("Aufruf: walkreplay [--all] [--json] [--no-ocr] <Ordner mit *_meta.json, z.B. %APPDATA%\\Grindwatch\\debug\\markt-test>");
        std::process::exit(2);
    };
    let dir = Path::new(dir);
    let scans = match load(dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    if scans.is_empty() {
        eprintln!("Keine Aufzeichnung (*_meta.json) in {}: Testmodus an (debug\\markt-test.flag), dann laufen.", dir.display());
        std::process::exit(1);
    }
    let mut db = grindwatch::loot::Prices::embedded();
    let mut ocr = windows_ocr();
    let mut fallback = |img: &Rgba| if no_ocr { None } else { ocr(img) };
    // Scans, windows read, rows handed on, OCR calls from this scan / another scan / read anew,
    // windows without a picture, windows pasted approximately, frames not rebuilt as live.
    let mut total = [0usize; 9];
    let mut windows = BTreeMap::<(String, &str), usize>::new();
    // Scans other than live: after the warm-up, and in it.
    let (mut other, mut other_warm) = (Vec::new(), Vec::new());
    let mut each = |st: Step| {
        let m = &st.scan.meta;
        let replayed = st.replayed();
        let same = st.same_as_live();
        let add = [1, st.out.read as usize, replayed.rows.len(), st.served.recorded, st.served.elsewhere, st.served.fallback, st.missing, st.approx, !st.rebuilt as usize];
        for (t, a) in total.iter_mut().zip(add) {
            *t += a;
        }
        for (kind, how) in replayed.notes.iter().filter_map(|n| note_kind(n)) {
            *windows.entry((kind, how)).or_default() += 1;
        }
        if !same {
            if st.warmup { &mut other_warm } else { &mut other }.push(st.scan.stem.clone());
        }
        if json {
            let mut j = serde_json::json!({
                "stem": st.scan.stem, "wall": m.wall, "client": m.client, "slot": m.slot, "char": m.char, "map": m.map, "tick": m.tick,
                "read": m.read, "read_replay": st.out.read, "missing": st.missing, "approx": st.approx, "rebuilt": st.rebuilt,
                "resumed": m.resumed, "warmup": st.warmup,
                "ocr": {"recorded": st.served.recorded, "elsewhere": st.served.elsewhere, "fallback": st.served.fallback},
                "same_as_live": same, "replay": replayed,
                "checked": st.out.checked,
                "unchecked": st.out.unchecked.iter().map(|u| serde_json::json!({"item": u.item, "price": u.price, "merchant": u.merchant, "search_shop": u.search_shop, "enchants": u.enchants, "missing": u.missing})).collect::<Vec<_>>(),
            });
            if !same {
                j["live"] = serde_json::json!(m.live);
            }
            println!("{j}");
            return;
        }
        if !all && same && replayed.rows.is_empty() && replayed.notes.is_empty() {
            return;
        }
        let time = m.wall.split_once(' ').map_or(m.wall.as_str(), |(_, t)| t);
        let read = m.read.map(|[x, y, w, h]| format!(", gelesen {w}x{h} bei {x},{y}")).unwrap_or_default();
        let mut marks = String::new();
        if st.served.fallback > 0 {
            marks.push_str(&format!(", {} OCR neu", st.served.fallback));
        }
        if st.missing > 0 {
            marks.push_str(&format!(", {} Fenster ohne Bild", st.missing));
        }
        if st.approx > 0 {
            marks.push_str(&format!(", {} Fenster ungefähr", st.approx));
        }
        if !st.rebuilt {
            marks.push_str(", Bild nicht wie live");
        }
        if m.resumed {
            marks.push_str(", Aufnahme begann im laufenden Tracker");
        }
        println!("{time} w{} {} ({}) [{}{read}{marks}]", m.slot, m.char.as_deref().unwrap_or("?"), m.map.as_deref().unwrap_or("-"), st.scan.stem);
        for l in outcome_lines(&replayed) {
            println!("    {l}");
        }
        // Which rows went out as told completely (`Observation::checked`): gear without it the
        // server refuses.
        for (item, price) in &st.out.checked {
            println!("    = vollständig: {item} | {} z", zeny(*price));
        }
        if !same {
            let warm = if st.warmup { " (Anlauf: live kannte Fenster und Zeilen von vor der Aufnahme)" } else { "" };
            let reads = if st.out.read != m.read.is_some() {
                format!(", live {} gelesen, nachgespielt {}", if m.read.is_some() { "ein Fenster" } else { "nichts" }, if st.out.read { "ein Fenster" } else { "nichts" })
            } else {
                String::new()
            };
            println!("  anders als live{reads}{warm}:");
            for l in outcome_lines(&m.live) {
                println!("    {l}");
            }
        }
    };
    replay(dir, &scans, &mut db, &mut fallback, &mut each);
    if json {
        return;
    }
    println!();
    let labels = [
        "Scans",
        "Fenster gelesen",
        "Zeilen weitergegeben",
        "OCR aus diesem Scan",
        "OCR aus anderem Scan",
        "OCR neu gelesen",
        "Fenster ohne Bild",
        "Fenster ungefähr",
        "Bilder nicht wie live",
    ];
    for (k, v) in labels.iter().zip(total) {
        println!("{k:<28} {v}");
    }
    for ((kind, how), v) in &windows {
        println!("{:<28} {v}", format!("{kind} {how}"));
    }
    let list = |v: &Vec<String>| if v.is_empty() { String::new() } else { format!(": {}", v.join(", ")) };
    println!("{:<28} {}{}", "anders als live", other.len(), list(&other));
    if !other_warm.is_empty() {
        println!("{:<28} {}{}", "anders als live im Anlauf", other_warm.len(), list(&other_warm));
    }
}
