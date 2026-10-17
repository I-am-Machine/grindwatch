//! The balance of the market reading over a recording (`marketrec`, the test mode's or what the
//! trackers send the server): for every store looked at, the rows its window showed against what
//! became of them. The rows shown are the prices drawn in the client's price font, read from the
//! pixels of every picture of the window (`market_ocr::price_cells`), whether the item's name was
//! read or not: a price is a row. Against them: the rows the market reading handed on, the rows it
//! dropped with a reason (its notes "verworfen: ..."), and what the market server keeps
//! (`examples/marktbilanz.rs` asks `markt.sqlite`).
//!
//! A price shown that no row handed on and no note explains is a gap: a row the reading lost
//! without a word. A row handed on whose price no picture of its store shows was read wrong (or
//! from a picture the recording does not keep). Per price, a store counts the most rows any one
//! picture shows with it, so a store scrolled or the Shop Search's pages, which show other rows in
//! other pictures, are counted low rather than high: a gap told is a gap.

use crate::marketrec::{LiveRow, RecScan};
use std::collections::{BTreeMap, HashMap};

/// Seconds without a record of a store before its visit ends.
pub const VISIT_GAP: f64 = 60.0;

/// One store looked at (or one look at the Shop Search) by one client: its records in a row.
#[derive(Clone, Debug, Default)]
pub struct Visit {
    pub run: String,
    pub client: i64,
    /// "vending", "buying" or "search".
    pub kind: String,
    pub merchant: Option<String>,
    pub char: Option<String>,
    pub map: Option<String>,
    /// The first and the last record's time ("2026-10-16 15:52:59.123").
    pub from: String,
    pub to: String,
    last_tick: f64,
    pub records: usize,
    /// The pictures of windows read in it ("<stem>_panel.png", "<stem>_laden.png").
    pub pictures: Vec<String>,
    /// The rows handed on (store rows, or the Shop Search's offers with their store's title), and
    /// the record's time each went with.
    pub handed: Vec<(LiveRow, String)>,
    /// Rows dropped with a reason: item, price and the reason ("Ausrüstung nicht vollständig
    /// erkannt").
    pub dropped: Vec<(String, u64, String)>,
}

/// The visits of a recording (`marketrec::load`), in the order they began. A record that reads a
/// store (or shows the Shop Search) begins a visit or goes on with the client's one of the same
/// store; a record in between (an item window, the rows handed on as the window closed) goes
/// with the client's open visit while it is younger than [`VISIT_GAP`].
pub fn visits(scans: &[RecScan]) -> Vec<Visit> {
    let mut out: Vec<Visit> = Vec::new();
    let mut open: HashMap<(String, i64), usize> = HashMap::new();
    for s in scans {
        let (m, live) = (&s.meta, &s.meta.live);
        let key = (m.run.clone(), m.client);
        let search = !live.search.is_empty() || live.notes.iter().any(|n| n.contains("Shop-Suche"));
        let kind = live.kind.clone().or_else(|| search.then(|| "search".to_string()));
        let cur = open.get(&key).copied().filter(|&i| m.tick - out[i].last_tick <= VISIT_GAP);
        let same = |v: &Visit, k: &str| v.kind == k && (k == "search" || v.merchant.is_none() || live.merchant.is_none() || v.merchant == live.merchant);
        let i = match (kind, cur) {
            (Some(k), Some(i)) if same(&out[i], &k) => i,
            (Some(k), _) => {
                out.push(Visit { run: m.run.clone(), client: m.client, kind: k, char: m.char.clone(), map: m.map.clone(), from: m.wall.clone(), ..Default::default() });
                open.insert(key, out.len() - 1);
                out.len() - 1
            }
            (None, Some(i)) => i,
            (None, None) => continue,
        };
        let v = &mut out[i];
        v.records += 1;
        v.last_tick = m.tick;
        v.to = m.wall.clone();
        if v.merchant.is_none() && v.kind != "search" {
            v.merchant = live.merchant.clone();
        }
        if v.map.is_none() {
            v.map = m.map.clone();
        }
        let pics = m.files.iter().chain(m.panels.iter().map(|p| &p.pic)).filter(|f| f.ends_with("_panel.png") || f.ends_with("_laden.png"));
        for f in pics {
            if !v.pictures.contains(f) {
                v.pictures.push(f.clone());
            }
        }
        v.handed.extend(live.rows.iter().chain(&live.search).map(|r| (r.clone(), m.wall.clone())));
        for n in live.notes.iter().filter(|n| n.starts_with("verworfen")) {
            let why = reason(n);
            v.dropped.extend(note_rows(n).into_iter().map(|(item, price)| (item, price, why.clone())));
        }
    }
    out
}

/// The rows a note names with their prices: "verworfen: 2 Ausrüstung nicht vollständig erkannt:
/// +7 Nordfeld Platinum Helm (4.999.999 z, Item-Fenster fehlte), Elunium (80.000 z)".
pub fn note_rows(note: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = note[from..].find(" (").map(|i| from + i) {
        let after = &note[at + 2..];
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if !digits.is_empty() && after[digits.len()..].starts_with(" z") {
            let item = note[..at].rsplit([',', ':']).next().unwrap_or("").trim();
            if let (false, Ok(price)) = (item.is_empty(), digits.replace('.', "").parse::<u64>()) {
                out.push((item.to_string(), price));
            }
        }
        from = at + 2;
    }
    out
}

/// What a note "verworfen: 2 Ausrüstung nicht vollständig erkannt: ..." gives as the reason:
/// "Ausrüstung nicht vollständig erkannt".
pub fn reason(note: &str) -> String {
    let rest = note.strip_prefix("verworfen:").unwrap_or(note).trim();
    let head = rest.split(':').next().unwrap_or(rest);
    head.trim_start_matches(|c: char| c.is_ascii_digit()).trim().to_string()
}

/// The balance of one visit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Balance {
    /// Rows shown: per price the most any one picture shows, summed.
    pub shown: usize,
    /// Rows handed on, and rows dropped with a reason.
    pub handed: usize,
    pub dropped: usize,
    /// Prices shown more often than rows handed on or dropped with a reason took them: the price
    /// and how many rows are missing with it.
    pub gaps: Vec<(u64, usize)>,
    /// Rows handed on with a price no picture shows (only where the visit has pictures).
    pub unseen: Vec<LiveRow>,
}

/// The balance of a visit whose pictures show `pictures` (the prices of each picture), which
/// handed `handed` on and dropped `dropped` with a reason.
pub fn balance(pictures: &[Vec<u64>], handed: &[LiveRow], dropped: &[(String, u64, String)]) -> Balance {
    let mut shown: BTreeMap<u64, usize> = BTreeMap::new();
    for p in pictures {
        let mut here: BTreeMap<u64, usize> = BTreeMap::new();
        for v in p {
            *here.entry(*v).or_default() += 1;
        }
        for (v, n) in here {
            let e = shown.entry(v).or_default();
            *e = (*e).max(n);
        }
    }
    let mut took: BTreeMap<u64, usize> = BTreeMap::new();
    for p in handed.iter().map(|r| r.price).chain(dropped.iter().map(|d| d.1)) {
        *took.entry(p).or_default() += 1;
    }
    let gaps = shown.iter().filter_map(|(v, n)| n.checked_sub(took.get(v).copied().unwrap_or(0)).filter(|m| *m > 0).map(|m| (*v, m))).collect();
    let unseen = if pictures.iter().any(|p| !p.is_empty()) { handed.iter().filter(|r| !shown.contains_key(&r.price)).cloned().collect() } else { Vec::new() };
    Balance { shown: shown.values().sum(), handed: handed.len(), dropped: dropped.len(), gaps, unseen }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marketrec::{Live, Meta};

    fn row(item: &str, price: u64) -> LiveRow {
        LiveRow { item: item.into(), price, ..Default::default() }
    }

    fn rec(stem: &str, client: i64, tick: f64, live: Live, files: &[&str]) -> RecScan {
        let meta = Meta { client, run: "r".into(), tick, wall: format!("t{tick}"), files: files.iter().map(|f| f.to_string()).collect(), live, ..Default::default() };
        RecScan { stem: stem.into(), meta }
    }

    #[test]
    fn notes_name_their_rows_and_reason() {
        let n = "verworfen: 2 Ausrüstung nicht vollständig erkannt: +7 Nordfeld Platinum Helm (4.999.999 z, Item-Fenster fehlte), Elunium (80.000 z)";
        assert_eq!(note_rows(n), [("+7 Nordfeld Platinum Helm".to_string(), 4_999_999), ("Elunium".to_string(), 80_000)]);
        assert_eq!(reason(n), "Ausrüstung nicht vollständig erkannt");
        let m = "verworfen: 4 Zeilen ohne Händler, kein Lesen zeigte sie mit seinem Namen: Magnifier (1 z), Vending Search Scroll (114 z)";
        assert_eq!(note_rows(m), [("Magnifier".to_string(), 1), ("Vending Search Scroll".to_string(), 114)]);
        assert_eq!(reason(m), "Zeilen ohne Händler, kein Lesen zeigte sie mit seinem Namen");
        assert!(note_rows("verworfen: 3 Zeilen, die auf die Map gewartet haben: Lobby (ausgeloggt)").is_empty());
    }

    /// Every price shown is a row handed on or dropped with a reason; one shown twice in one
    /// picture but handed on once is a gap; a row handed on with a price no picture shows was read
    /// wrong. Two pictures of the same rows count them once.
    #[test]
    fn a_price_shown_and_never_handed_on_is_a_gap() {
        let pictures = vec![vec![80_000, 1_150_000, 5_000], vec![80_000, 1_150_000, 5_000, 5_000]];
        let handed = vec![row("Elunium", 80_000), row("Jellopy", 5_000), row("Oridecon", 51_000)];
        let dropped = vec![("+7 Nordfeld Soldier's Armor".to_string(), 1_150_000, "Ausrüstung nicht vollständig erkannt".to_string())];
        let b = balance(&pictures, &handed, &dropped);
        assert_eq!((b.shown, b.handed, b.dropped), (4, 3, 1));
        assert_eq!(b.gaps, [(5_000, 1)]);
        assert_eq!(b.unseen, [row("Oridecon", 51_000)]);
        // Without pictures nothing can be said against a row.
        assert!(balance(&[], &handed, &[]).unseen.is_empty());
    }

    /// A client's records of one store make one visit, the item window between them included;
    /// another merchant begins another, and so does the same one after a long while.
    #[test]
    fn records_of_one_store_make_one_visit() {
        let store = |m: &str, rows: Vec<LiveRow>| Live { kind: Some("vending".into()), merchant: Some(m.into()), rows, ..Default::default() };
        let item = Live { notes: vec!["Item-Fenster: +7 Blade, Affixe: -, an die Zeile +7 Blade (1.000 z)".into()], ..Default::default() };
        let scans = vec![
            rec("a", 1, 10.0, store("Bandito", vec![row("Elunium", 80_000)]), &["a_panel.png", "a_titel.png"]),
            rec("b", 1, 12.0, item, &["b_panel.png"]),
            rec("c", 2, 12.5, store("Wanderer", vec![row("Mithril Ore", 698_999)]), &["c_panel.png"]),
            rec("d", 1, 14.0, Live { notes: vec!["verworfen: 1 Ausrüstung nicht vollständig erkannt: +7 Blade (1.000 z, Item-Fenster fehlte)".into()], ..store("Bandito", Vec::new()) }, &[]),
            rec("e", 1, 20.0, store("Annex", vec![row("Jellopy", 5)]), &["e_panel.png"]),
            rec("f", 1, 200.0, store("Annex", Vec::new()), &["f_panel.png"]),
        ];
        let v = visits(&scans);
        let who: Vec<(i64, Option<&str>, usize)> = v.iter().map(|v| (v.client, v.merchant.as_deref(), v.records)).collect();
        assert_eq!(who, [(1, Some("Bandito"), 3), (2, Some("Wanderer"), 1), (1, Some("Annex"), 1), (1, Some("Annex"), 1)]);
        assert_eq!(v[0].pictures, ["a_panel.png", "b_panel.png"]);
        assert_eq!(v[0].dropped, [("+7 Blade".to_string(), 1_000, "Ausrüstung nicht vollständig erkannt".to_string())]);
        assert_eq!((v[0].from.as_str(), v[0].to.as_str()), ("t10", "t14"));
    }
}
