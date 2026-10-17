//! The balance of the market reading over recordings (`grindwatch::marketcheck`): for every store
//! looked at, the rows its window showed (the prices in the client's price font, read from the
//! pixels of every picture of it) against the rows the market reading handed on, the rows it
//! dropped with a reason, and what the market server keeps. Every price shown that nothing took
//! is a gap, every row handed on with a price no picture shows was read wrong.
//!
//!   cargo run --release --example marktbilanz -- <Ordner> [--db <markt.sqlite>] [--install <id>] [--luecken <Ordner>] [--alle]
//!       [--replay [--no-ocr] [--nachtragen <Server> [--senden] [--map-fehlt <Map>]]] [--zeit 1015-2230..1015-2256,1016-0833..1016-0839]
//!
//! <Ordner>: a recording (`%APPDATA%\Grindwatch\debug\markt-test`), or the records the trackers
//! sent the server (`%APPDATA%\Grindwatch\markt-aufnahmen`, every `<install>/<day>/` in it, or one
//! of them). `--db`: also ask the server's database whether each row handed on arrived (same
//! item and price, of the store's merchant or the Shop Search's store, read within three hours;
//! the installation from the folder's name, or `--install`). `--luecken`: a picture of each gap's
//! row (the window's width, the row's height) into that folder. `--alle`: every store, not only
//! those with something missing.
//!
//! `--replay`: the balance of what TODAY's market reading makes of the recording (replayed as
//! `examples/walkreplay.rs` does, Windows OCR for a picture without recorded lines unless
//! `--no-ocr`), beside the live one's totals: which gaps the code still has. `--zeit`: only the
//! records of these stretches (day and time as the stems begin, "MMDD-HHMM", both ends included),
//! so a long recording is not read whole.
//!
//! `--zeige 1015-22504,1015-2251`: what live and the replay made of the records whose stems
//! begin so (with `--replay`).
//!
//! `--nachtragen http://127.0.0.1:8787` (with `--replay` and `--db`): the rows today's reading
//! hands on from the records that the server does not keep, listed; with `--senden` posted to
//! that server as the recording installation's upload, where the server's rules decide (so a
//! fix of the market reading brings back what the players already looked at, without walking
//! again). `--map-fehlt <Map>`: the map for store rows whose record names none (Mafioso's classic
//! look on the market's light paving, 17.10.2026): only for stretches the map is known for.
//!
//! NPC shops ("Shop Item" in the title bar, prices like "1000 -> 760 z" with Discount) go to no
//! market: they are counted apart, not balanced.
use grindwatch::imageops::{load_png_rgba, save_png_rgba, Rgba};
use grindwatch::market_ocr::{panel_for_ocr, picked_band, price_cells, PriceCell};
use grindwatch::marketcheck::{balance, shown, visits, Visit};
use grindwatch::market::Observation;
use grindwatch::marketrec::{load_where, replay, RecScan};
use grindwatch::TextLine;
use std::collections::{BTreeMap, HashMap};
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

/// The name the server keeps a row under: a forged or brewed piece's full name, its maker's in it
/// ("+8 Selling`Man's Gladius" of "+8 Gladius" with "Hergestellt von Selling`Man" in front of its
/// options, `market::crafted_name`), else the item.
fn kept_name(item: &str, affixes: &[String]) -> String {
    match grindwatch::market::made_by(affixes) {
        Some((maker, stars, element, _)) => grindwatch::market::crafted_name(&grindwatch::market::Crafted { item: item.to_string(), maker, stars, element, sure: true }),
        None => item.to_string(),
    }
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
    old_searches: usize,
    npc: usize,
    unseen_stores: usize,
    torn: usize,
    cut: usize,
    cut_rows: usize,
    reasons: HashMap<String, usize>,
}

impl Totals {
    fn print(&self, db: bool) {
        println!("Gesamt: {} Läden/Suchen angeschaut, {} davon mit Bild.", self.visits, self.with_pictures);
        if self.old_searches > 0 {
            println!("  dazu {} Blicke in die Shop-Suche vor 1.3.124: deren Angebote stehen nicht in der Aufnahme, nicht bewertet", self.old_searches);
        }
        if self.torn > 0 {
            println!("  dazu {} Läden mit lückenhafter Aufnahme (ein gelesenes Fenster fehlt in ihren Panels, Aufnahmen bis 1.3.134 auf hellem Boden): das Replay baut sie nicht nach, nicht bewertet", self.torn);
        }
        if self.npc > 0 {
            println!("  dazu {} NPC-Läden (Titel „Shop Item“ oder Preise mit „->“): gehen an keinen Markt, nicht bewertet", self.npc);
        }
        println!("  Zeilen im Bild gezeigt:    {} (je Preis die höchste Zahl in einem Bild des Ladens)", self.shown);
        println!("  weitergegeben:             {}", self.handed);
        println!("  verworfen mit Grund:       {}", self.dropped);
        let mut reasons: Vec<_> = self.reasons.iter().collect();
        reasons.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (r, n) in reasons {
            println!("      {n:>5}  {r}");
        }
        println!("  Lücken ohne Grund:         {} Zeilen in {} Läden", self.gaps, self.gap_visits);
        if self.cut > 0 {
            println!("  offen beim Neustart:       {} Zeilen in {} Läden (der Tracker startete neu, während der Laden offen war: Zurückgehaltenes ging nirgends hin)", self.cut_rows, self.cut);
        }
        println!("  Preis in keinem Bild:      {} Zeilen", self.unseen);
        println!("  Laden nicht erkannt:       {} Bilder mit Preisen, aus denen das Markt-Lesen keinen Laden machte", self.unseen_stores);
        if db {
            println!("  beim Server angekommen:    {} von {} geprüften Zeilen ({} ohne Händler/Shop nicht prüfbar)", self.arrived, self.checked, self.unnamed);
        }
    }
}

/// What the balance is asked for.
struct Ask {
    all: bool,
    gaps_dir: Option<PathBuf>,
}

/// The read lines of a picture (its "_panel.txt"), empty without them.
fn picture_lines(dir: &Path, picture: &str) -> Vec<(f32, f32, f32, f32, String)> {
    let txt = dir.join(picture.replace(".png", ".txt"));
    std::fs::read_to_string(txt)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (pos, t) = l.split_once(" | ")?;
            let n: Vec<f32> = pos.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            (n.len() == 4).then(|| (n[0], n[1], n[2], n[3], t.to_string()))
        })
        .collect()
}

/// The prices of a picture that are rows: not those of the cart beside the store ("25,000 Zeny",
/// "Total : 250,000 Zeny"), whose read line says "Zeny".
fn row_prices(dir: &Path, picture: &str, img: &Rgba) -> Vec<PriceCell> {
    let lines = picture_lines(dir, picture);
    price_cells(&panel_for_ocr(img, picked_band(img)))
        .into_iter()
        .filter(|c| {
            let (cx, cy) = ((c.rect.x + c.rect.w / 2) as f32, (c.rect.y + c.rect.h / 2) as f32);
            !lines.iter().any(|(x, y, w, h, t)| cx >= *x && cx <= x + w && cy >= *y && cy <= y + h && t.to_lowercase().contains("zeny"))
        })
        .collect()
}

/// Whether the read lines of a picture (its "_panel.txt") show a window of an NPC: its shop
/// ("Shop Item(s)", the OCR's "S op tems"), the window selling the character's own things to it
/// ("Available Items to sell", "Selling Items"), or a price with Discount ("1000 -> 760 z",
/// "1200 1,068 z": the NPC's price and a lower one).
fn npc_lines(dir: &Path, picture: &str) -> bool {
    picture_lines(dir, picture).iter().any(|(_, _, _, _, t)| {
        let letters: String = t.chars().filter(|c| c.is_alphabetic()).collect::<String>().to_lowercase();
        let discount = || {
            let t = t.trim();
            let Some(nums) = t.strip_suffix(" z").or_else(|| t.strip_suffix(" Z")) else { return false };
            let values: Vec<u64> = nums.split(|c: char| c.is_whitespace() || c == '-' || c == '>').filter(|s| !s.is_empty()).map(|s| s.replace([',', '.'], "")).map(|s| s.parse::<u64>().unwrap_or(0)).collect();
            values.len() == 2 && values[1] > 0 && values[1] < values[0] && values[0].to_string().len() >= 2
        };
        letters.starts_with("shopitem") || letters.ends_with("optems") || letters.contains("availableitemstosell") || letters == "sellingitems" || discount()
    })
}

/// The balance of the records `scans` of `dir`, into `t`; every store with something missing
/// printed unless `quiet`.
/// `db`: the server's database, asked whether each row handed on arrived (live only: what a
/// replay hands on was never sent).
/// `replayed`: the records are what a replay made of them, which a torn recording cannot tell.
#[allow(clippy::too_many_arguments)]
fn evaluate(dir: &Path, scans: &[RecScan], install: Option<&str>, ask: &Ask, db: Option<&rusqlite::Connection>, t: &mut Totals, quiet: bool, replayed: bool) {
    let (vs, loose) = visits(scans);
    // The rows each visit's pictures show, for the loose pictures below.
    let mut shown_of: HashMap<usize, BTreeMap<u64, usize>> = HashMap::new();
    // The pictures of the store a client looked at last, for a visit that kept none (each
    // picture goes to the server once per client: a store opened again may have none).
    let mut last: HashMap<(i64, String, Option<String>), Vec<(String, Rgba, Vec<PriceCell>)>> = HashMap::new();
    for (vi, v) in vs.iter().enumerate() {
        // Records before 1.3.124 kept no offers of the Shop Search: nothing to balance.
        if v.kind == "search" && v.old {
            t.old_searches += 1;
            continue;
        }
        // An NPC's windows go to no market: the visit's pictures without them, a visit of them
        // alone not balanced.
        let npc_pictures: Vec<&String> = v.pictures.iter().filter(|p| npc_lines(dir, p)).collect();
        if !v.pictures.is_empty() && npc_pictures.len() == v.pictures.len() {
            t.npc += 1;
            continue;
        }
        if replayed && v.torn {
            t.torn += 1;
            continue;
        }
        let mut pics: Vec<(String, Rgba, Vec<PriceCell>)> = v
            .pictures
            .iter()
            .filter(|f| !npc_pictures.contains(f))
            .filter_map(|f| {
                let img = load_png_rgba(&dir.join(f)).ok()?;
                let cells = row_prices(dir, f, &img);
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
        shown_of.insert(vi, shown(&prices));
        let handed: Vec<_> = v.handed.iter().map(|(r, _)| r.clone()).collect();
        let b = balance(&prices, &handed, &v.dropped);
        // A visit the tracker's restart ended: what it held back is no gap of the reading.
        if v.cut && !b.gaps.is_empty() {
            t.cut += 1;
            t.cut_rows += b.gaps.iter().map(|g| g.1).sum::<usize>();
            t.visits += 1;
            continue;
        }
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
        if let Some(db) = db {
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
                        rusqlite::params![kept_name(&r.item, &r.affixes), r.price as i64, at - 3 * 3600, at + 3 * 3600, merchant, shop, install.unwrap_or_default()],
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
        // Rows of items the reading does not know: gone, with a note, but worth a look.
        let unread: Vec<&(String, u64, String)> = v.dropped.iter().filter(|d| d.2.starts_with("Zeilen nicht erkannt")).collect();
        if quiet || (!ask.all && b.gaps.is_empty() && b.unseen.is_empty() && missing.is_empty() && unread.is_empty()) {
            continue;
        }
        print_visit(v, &b, pics.len(), borrowed, &missing);
        for (price, n) in &b.gaps {
            // The picture showing the price most often, and the row's band in it.
            let best = pics.iter().max_by_key(|(_, _, c)| c.iter().filter(|c| c.value == *price).count());
            let Some((file, img, cells)) = best else { continue };
            println!("    LÜCKE: {n} Zeile(n) zu {} z im Bild, nichts weitergegeben, kein Grund notiert (Bild {file})", zeny(*price));
            if let (Some(d), Some(c)) = (&ask.gaps_dir, cells.iter().find(|c| c.value == *price)) {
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
        for (name, price, _) in unread {
            println!("    NICHT ERKANNT (notiert): {name} zu {} z, kein Item des Spiels gelesen", zeny(*price));
        }
    }
    // Windows with prices the reading made nothing of: in a visit, the store not read again when
    // its prices are its own; else a store it did not see.
    for l in &loose {
        let f = &l.picture;
        if (replayed && l.torn) || npc_lines(dir, f) || l.visit.is_some_and(|i| !shown_of.contains_key(&i)) {
            continue;
        }
        let Ok(img) = load_png_rgba(&dir.join(f)) else { continue };
        let cells = row_prices(dir, f, &img);
        if cells.is_empty() {
            continue;
        }
        // The prices of a store the client looked at within a minute of it: that store, read
        // before or after (its window opened and was read in the next scan).
        let here = shown(&[cells.iter().map(|c| c.value).collect()]);
        let near = vs.iter().enumerate().filter(|(_, u)| u.run == l.run && u.client == l.client && u.ticks.0 - 60.0 <= l.tick && l.tick <= u.ticks.1 + 60.0);
        if near.filter_map(|(i, _)| shown_of.get(&i)).any(|own| here.iter().all(|(v, n)| own.get(v).is_some_and(|m| m >= n))) {
            continue;
        }
        t.unseen_stores += 1;
        if !quiet {
            println!("  LADEN NICHT ERKANNT: {f} zeigt {} Preise ({}), das Markt-Lesen machte nichts daraus", cells.len(), cells.iter().map(|c| format!("{} z", zeny(c.value))).collect::<Vec<_>>().join(", "));
        }
    }
}

/// What a replayed scan hands on, as the tracker sends it (`engine::market_scan`): the store's
/// rows with the record's map (`map_missing` for a record without one), its merchant, title and
/// where the character stood, the Shop Search's offers with their store's title and no map; the
/// record's time and character.
fn observations(st: &grindwatch::marketrec::Step, map_missing: Option<&str>) -> Vec<Observation> {
    let (meta, out) = (&st.scan.meta, &st.out);
    let seen_at = unix(&meta.wall).unwrap_or(0);
    let mut obs = Vec::new();
    if let Some(kind) = out.kind {
        let map = meta.map.clone().or_else(|| map_missing.map(str::to_string));
        obs.extend(out.rows.iter().map(|r| Observation {
            checked: out.checked.iter().any(|(i, p)| *i == r.item && *p == r.price),
            item: r.item.clone(),
            price: r.price,
            amount: r.amount,
            kind,
            map: map.clone(),
            server: None,
            shop: out.shop.clone(),
            merchant: out.merchant.clone(),
            affixes: r.affixes.clone(),
            cards: r.cards.clone(),
            source: String::new(),
            enchants: r.enchants.clone(),
            slots: r.slots.clone(),
            pos: out.pos,
            seen_at,
            reader: meta.char.clone(),
        }));
    }
    obs.extend(out.search.iter().map(|o| Observation {
        checked: grindwatch::gear::is_gear(&o.row.item) && !grindwatch::gear::bare(&o.row.item),
        item: o.row.item.clone(),
        price: o.row.price,
        amount: o.row.amount,
        kind: o.kind,
        map: None,
        server: None,
        shop: Some(o.shop.clone()),
        merchant: None,
        affixes: o.row.affixes.clone(),
        cards: o.row.cards.clone(),
        source: grindwatch::market::SEARCH.to_string(),
        enchants: o.row.enchants.clone(),
        slots: o.row.slots.clone(),
        pos: None,
        seen_at,
        reader: meta.char.clone(),
    }));
    obs
}

/// Whether the server keeps a price like `o` (same item and price, of the same merchant or the
/// Shop Search's store, from `install`, read within three hours), as the balance asks it.
fn arrived(db: &rusqlite::Connection, o: &Observation, install: &str) -> bool {
    let (merchant, shop) = if o.source == grindwatch::market::SEARCH { (String::new(), o.shop.clone().unwrap_or_default()) } else { (o.merchant.clone().unwrap_or_default(), String::new()) };
    db.query_row(
        "SELECT COUNT(*) FROM obs WHERE lower(item) = lower(?1) AND price = ?2 AND seen_at BETWEEN ?3 AND ?4 AND (?5 = '' OR merchant = ?5) AND (?6 = '' OR shop = ?6) AND install = ?7",
        rusqlite::params![kept_name(&o.item, &o.affixes), o.price as i64, o.seen_at - 3 * 3600, o.seen_at + 3 * 3600, merchant, shop, install],
        |row| row.get::<_, i64>(0),
    )
    .map_or(true, |n| n > 0)
}

/// `--nachtragen`: the rows today's reading hands on from the records of `install` that the
/// server does not keep (asked in `db`), each once, printed; with `send` posted to the server at
/// `url` as that installation's upload, where the server's own rules decide what it keeps (gear
/// without its item window, no map, no merchant: refused and logged in `markt-abgelehnt.txt`). A
/// store row without a map (the record names none and no `--map-fehlt`) and a row naming neither
/// merchant nor store go nowhere: the server takes neither.
fn add_missing(obs: Vec<Observation>, install: &str, db: &rusqlite::Connection, url: &str, send: bool) -> (usize, grindwatch::market::UploadReply) {
    let mut seen = std::collections::HashSet::new();
    let mut missing: Vec<Observation> = Vec::new();
    for o in obs {
        let named = o.merchant.as_deref().is_some_and(|m| !m.is_empty()) || o.shop.as_deref().is_some_and(|s| !s.is_empty());
        if !named || (o.source != grindwatch::market::SEARCH && o.map.is_none()) {
            continue;
        }
        let key = (o.item.to_lowercase(), o.price, o.merchant.clone(), o.shop.clone(), o.seen_at / 3600);
        if !seen.insert(key) || arrived(db, &o, install) {
            continue;
        }
        let when = chrono::DateTime::from_timestamp(o.seen_at, 0).map(|t| t.with_timezone(&chrono::Local).format("%d.%m. %H:%M:%S").to_string()).unwrap_or_default();
        let who = o.merchant.clone().or_else(|| o.shop.as_ref().map(|s| format!("„{s}“"))).unwrap_or_default();
        println!("  NACHTRAG: {when} {who}, {} zu {} z{}{}", o.item, zeny(o.price), o.map.as_deref().map(|m| format!(", {m}")).unwrap_or_default(), if o.affixes.is_empty() { String::new() } else { format!(" [{}]", o.affixes.join(" | ")) });
        missing.push(o);
    }
    let mut total = grindwatch::market::UploadReply::default();
    if !send {
        return (missing.len(), total);
    }
    let client = format!("marktbilanz-nachtrag {}", env!("CARGO_PKG_VERSION"));
    for part in missing.chunks(200) {
        let body = serde_json::to_vec(&grindwatch::market::Upload { install: install.to_string(), client: client.clone(), observations: part.to_vec() }).unwrap_or_default();
        match grindwatch::market_net::post_json(&format!("{}/api/v1/observations", url.trim_end_matches('/')), &[], &body, std::time::Duration::from_secs(30)) {
            Ok(r) if r.status == 200 => {
                if let Ok(rep) = serde_json::from_str::<grindwatch::market::UploadReply>(&r.body) {
                    total.accepted += rep.accepted;
                    total.duplicates += rep.duplicates;
                    total.rejected += rep.rejected;
                }
            }
            Ok(r) => eprintln!("Server antwortet {}: {}", r.status, r.body),
            Err(e) => eprintln!("Senden fehlgeschlagen: {e:?}"),
        }
        // The server takes 10 uploads a minute from one installation.
        std::thread::sleep(std::time::Duration::from_secs(7));
    }
    (missing.len(), total)
}

/// The records as today's market reading makes them: each with what its replay handed on and
/// noted in place of what live did, and what it hands on as the tracker would send it
/// ([`observations`]).
/// `show`: stems beginning so get printed with what live and the replay made of them.
fn replayed(dir: &Path, scans: &[RecScan], no_ocr: bool, show: &[String], map_missing: Option<&str>) -> (Vec<RecScan>, Vec<Observation>) {
    let mut db = grindwatch::loot::Prices::embedded();
    // The client's descriptions, which tell gear apart, as a running tracker has them.
    let _ = grindwatch::itemdesc::all_descriptions(std::time::Duration::from_secs(60));
    let mut ocr = windows_ocr();
    let mut fallback = |img: &Rgba| if no_ocr { None } else { ocr(img) };
    let mut out = Vec::new();
    let mut obs = Vec::new();
    replay(dir, scans, &mut db, &mut fallback, &mut |st| {
        obs.extend(observations(&st, map_missing));
        let mut meta = st.scan.meta.clone();
        meta.live = st.replayed();
        if show.iter().any(|p| st.scan.stem.starts_with(p.as_str())) {
            let says = |l: &grindwatch::marketrec::Live| format!("{} | {} | {} Zeilen | {}", l.kind.as_deref().unwrap_or("-"), l.merchant.as_deref().unwrap_or("-"), l.rows.len() + l.search.len(), l.notes.join(" // "));
            println!("  {} live:   {}", st.scan.stem, says(&st.scan.meta.live));
            println!("  {} replay: {}{}", st.scan.stem, says(&meta.live), if st.warmup { " (Anlauf)" } else { "" });
            println!(
                "  {} gelesen live {:?}, replay {}; OCR aus diesem Scan {}, anderem {}, neu {}; Fenster ohne Bild {}, ungefähr {}, Bild wie live {}; Fenster {:?}",
                st.scan.stem,
                st.scan.meta.read,
                st.out.read,
                st.served.recorded,
                st.served.elsewhere,
                st.served.fallback,
                st.missing,
                st.approx,
                st.rebuilt,
                st.scan.meta.panels.iter().map(|p| p.area).collect::<Vec<_>>()
            );
        }
        meta.version = env!("CARGO_PKG_VERSION").to_string();
        out.push(RecScan { stem: st.scan.stem.clone(), meta });
    });
    (out, obs)
}

/// The stretches of `--zeit` ("1015-2230..1015-2256,1016-0833"): whether a stem lies in one.
fn stretches(arg: Option<String>) -> impl Fn(&str) -> bool {
    let spans: Vec<(String, String)> = arg
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .map(|s| match s.split_once("..") {
            Some((a, b)) => (a.trim().to_string(), b.trim().to_string()),
            None => (s.trim().to_string(), s.trim().to_string()),
        })
        .collect();
    move |stem: &str| {
        let at = &stem[..9.min(stem.len())];
        spans.is_empty() || spans.iter().any(|(a, b)| a.as_str() <= at && at <= b.as_str())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let Some(root) = args.first().filter(|a| !a.starts_with("--")).map(PathBuf::from) else {
        eprintln!("marktbilanz <Ordner> [--db <markt.sqlite>] [--install <id>] [--luecken <Ordner>] [--alle] [--replay [--no-ocr] [--nachtragen <Server> [--senden] [--map-fehlt <Map>]]] [--zeit MMDD-HHMM..MMDD-HHMM,...]");
        std::process::exit(2);
    };
    let gaps_dir = opt("--luecken").map(PathBuf::from);
    if let Some(d) = &gaps_dir {
        let _ = std::fs::create_dir_all(d);
    }
    let db = opt("--db").and_then(|p| rusqlite::Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok());
    let has_db = db.is_some();
    let ask = Ask { all: flag("--alle"), gaps_dir };
    let keep = stretches(opt("--zeit"));
    let replaying = flag("--replay");
    let mut dirs = Vec::new();
    recordings(&root, 2, &mut dirs);
    let (mut t, mut t_live) = (Totals::default(), Totals::default());
    let mut nachtrag = (0usize, grindwatch::market::UploadReply::default());
    for dir in &dirs {
        let scans = match load_where(dir, &keep) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{e}");
                continue;
            }
        };
        if scans.is_empty() {
            continue;
        }
        // A day folder of the server: its installation is the folder above.
        let install = opt("--install").or_else(|| {
            let up = dir.parent()?.file_name()?.to_string_lossy().into_owned();
            (dir.file_name()?.to_string_lossy().len() == 10 && up.len() >= 8).then_some(up)
        });
        println!("== {} ({} Records{}{})", dir.display(), scans.len(), install.as_deref().map(|i| format!(", Installation {}", &i[..8.min(i.len())])).unwrap_or_default(), if replaying { ", nachgespielt mit dem heutigen Markt-Lesen" } else { "" });
        if replaying {
            evaluate(dir, &scans, install.as_deref(), &ask, db.as_ref(), &mut t_live, true, false);
            let show: Vec<String> = opt("--zeige").map(|s| s.split(',').map(str::to_string).collect()).unwrap_or_default();
            let map_missing = opt("--map-fehlt");
            let (again, obs) = replayed(dir, &scans, flag("--no-ocr"), &show, map_missing.as_deref());
            evaluate(dir, &again, install.as_deref(), &ask, None, &mut t, false, true);
            if let (Some(url), Some(db), Some(install)) = (opt("--nachtragen"), db.as_ref(), install.as_deref()) {
                let (n, rep) = add_missing(obs, install, db, &url, flag("--senden"));
                nachtrag.0 += n;
                nachtrag.1.accepted += rep.accepted;
                nachtrag.1.duplicates += rep.duplicates;
                nachtrag.1.rejected += rep.rejected;
            }
        } else {
            evaluate(dir, &scans, install.as_deref(), &ask, db.as_ref(), &mut t, false, false);
        }
    }
    println!();
    if replaying {
        println!("LIVE (was die Tracker damals daraus machten):");
        t_live.print(has_db);
        println!();
        println!("HEUTE (dieselben Aufnahmen durch das Markt-Lesen von {}):", env!("CARGO_PKG_VERSION"));
    }
    t.print(has_db && !replaying);
    if opt("--nachtragen").is_some() {
        println!();
        if flag("--senden") {
            println!("NACHGETRAGEN: {} Zeilen fehlten beim Server; er nahm {} an, {} hatte er schon, {} lehnte er ab (Gründe in markt-abgelehnt.txt)", nachtrag.0, nachtrag.1.accepted, nachtrag.1.duplicates, nachtrag.1.rejected);
        } else {
            println!("PROBELAUF: {} Zeilen fehlen beim Server und würden nachgetragen (--senden schickt sie)", nachtrag.0);
        }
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
