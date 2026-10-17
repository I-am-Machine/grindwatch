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

/// Seconds after a store's last record of its own (a read of it, rows handed on or dropped) before
/// its visit ends. Records are kept only when the windows change: a store open for minutes with
/// nothing changing has none (MoneyInTheBank 15.10.2026 22:45:21 to 22:49:59). Whether its window
/// is still in the frame is no sure sign: merged with the windows beside it, its panel can be too
/// large to be read and leave the record's panels.
pub const VISIT_GAP: f64 = 600.0;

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
    /// The first and the last record's tick (seconds since the run began).
    pub ticks: (f64, f64),
    pub records: usize,
    /// A record of it was made before 1.3.124, which kept no offers of the Shop Search: a look
    /// at the search cannot be balanced then.
    pub old: bool,
    /// The tracker started anew while it was open (a record of the client's window came from
    /// another run): its rows held back never went anywhere nor were noted.
    pub cut: bool,
    /// A record of it read a window that its panels do not hold (records up to 1.3.134 missed
    /// windows on a light ground, see `marketrec::panels`): a replay cannot rebuild that frame as
    /// it was, so what it makes of the visit is no measure.
    pub torn: bool,
    /// The pictures of windows read in it ("<stem>_panel.png", "<stem>_laden.png").
    pub pictures: Vec<String>,
    /// The rows handed on (store rows, or the Shop Search's offers with their store's title), and
    /// the record's time each went with.
    pub handed: Vec<(LiveRow, String)>,
    /// Rows dropped with a reason: item, price and the reason ("Ausrüstung nicht vollständig
    /// erkannt").
    pub dropped: Vec<(String, u64, String)>,
}

/// A picture of a window read that the market reading made nothing of: the store not read again,
/// or another store it did not see (its prices tell, see `examples/marktbilanz.rs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Loose {
    pub picture: String,
    /// The client's visit open then.
    pub visit: Option<usize>,
    /// Its record's panels do not hold the window read (see [`Visit::torn`]).
    pub torn: bool,
    pub run: String,
    pub client: i64,
    pub tick: f64,
}

/// The visits of a recording (`marketrec::load`), in the order they began, and the pictures of
/// windows read that the market reading made nothing of ([`Loose`]). A record that
/// reads a store (or shows the Shop Search) begins a visit or goes on with the client's one of the
/// same store; a record in between (an item window, the rows handed on as the window closed) goes
/// with it until [`VISIT_GAP`] after the store's last record of its own. The record that reads
/// another store notes before that store's note what became of the rows of the one left; rows
/// dropped later still are the client's last store's.
pub fn visits(scans: &[RecScan]) -> (Vec<Visit>, Vec<Loose>) {
    let mut out: Vec<Visit> = Vec::new();
    let mut loose: Vec<Loose> = Vec::new();
    // The open visit per client window (across runs: a new run ends the visit of the last), and
    // the last visit per run and client for rows dropped late.
    let mut open: HashMap<i64, usize> = HashMap::new();
    let mut last: HashMap<(String, i64), usize> = HashMap::new();
    for s in scans {
        let (m, live) = (&s.meta, &s.meta.live);
        let key = (m.run.clone(), m.client);
        if let Some(i) = open.get(&m.client).copied().filter(|&i| out[i].run != m.run) {
            out[i].cut = true;
            open.remove(&m.client);
        }
        let search = !live.search.is_empty() || live.notes.iter().any(|n| n.contains("Shop-Suche"));
        let kind = live.kind.clone().or_else(|| search.then(|| "search".to_string()));
        // The store's own note of a read of its window; the notes before it tell of the store left.
        let own = live.notes.iter().position(|n| n.starts_with("Verkaufsstand:") || n.starts_with("Kauf-Shop:"));
        let same = |v: &Visit, k: &str| v.kind == k && (k == "search" || v.merchant.is_none() || live.merchant.is_none() || v.merchant == live.merchant);
        // A window read that the market reading made nothing of: no store, no search, no item or
        // enchantment window. With prices in its picture, it is a store it did not see.
        let silent = live.kind.is_none() && !search && !live.notes.iter().any(|n| n.contains("Fenster"));
        // A picture read whose window the record's panels do not hold.
        let torn = m.read.is_none() && m.files.iter().any(|f| f.ends_with("_panel.png"));
        let loose_of = |visit: Option<usize>| m.files.iter().filter(|f| f.ends_with("_panel.png")).map(move |f| Loose { picture: f.clone(), visit, torn, run: m.run.clone(), client: m.client, tick: m.tick });
        let mut parting = 0;
        if let Some(i) = open.get(&m.client).copied() {
            let v = &out[i];
            if m.tick - v.last_tick > VISIT_GAP || kind.as_ref().is_some_and(|k| !same(v, k)) {
                parting = own.unwrap_or(live.notes.len());
                drop_rows(&mut out[i], &live.notes[..parting]);
                open.remove(&m.client);
            }
        }
        let i = match (open.get(&m.client).copied(), kind) {
            (Some(i), _) => i,
            (None, Some(k)) => {
                // Rows the client's last store dropped as this one was read, however long ago.
                if let (0, Some(o), Some(&p)) = (parting, own, last.get(&key)) {
                    drop_rows(&mut out[p], &live.notes[..o]);
                    parting = o;
                }
                out.push(Visit { run: m.run.clone(), client: m.client, kind: k, char: m.char.clone(), map: m.map.clone(), from: m.wall.clone(), to: m.wall.clone(), ticks: (m.tick, m.tick), ..Default::default() });
                open.insert(m.client, out.len() - 1);
                last.insert(key, out.len() - 1);
                out.len() - 1
            }
            (None, None) => {
                if silent {
                    loose.extend(loose_of(None));
                }
                if parting == 0 {
                    if let Some(&p) = last.get(&key) {
                        drop_rows(&mut out[p], &live.notes);
                    }
                }
                continue;
            }
        };
        if silent {
            loose.extend(loose_of(Some(i)));
        }
        let v = &mut out[i];
        v.records += 1;
        v.old |= m.version.is_empty();
        v.torn |= torn;
        v.ticks.1 = m.tick;
        // What tells of the store itself: without its window's place known, only that keeps the
        // visit open (the character's own item windows read beside it do not).
        if live.kind.is_some() || search || !live.rows.is_empty() || live.notes.iter().any(|n| n.starts_with("verworfen")) {
            v.last_tick = m.tick;
            v.to = m.wall.clone();
        }
        if v.merchant.is_none() && v.kind != "search" {
            v.merchant = live.merchant.clone();
        }
        if v.map.is_none() {
            v.map = m.map.clone();
        }
        let pics = m.files.iter().chain(m.panels.iter().map(|p| &p.pic)).filter(|f| (f.ends_with("_panel.png") && !silent) || f.ends_with("_laden.png"));
        for f in pics {
            if !v.pictures.contains(f) {
                v.pictures.push(f.clone());
            }
        }
        v.handed.extend(live.rows.iter().chain(&live.search).map(|r| (r.clone(), m.wall.clone())));
        drop_rows(v, &live.notes[parting..]);
    }
    (out, loose)
}

/// The rows the notes "verworfen: ..." among `notes` name, as dropped by `v` with their reason.
fn drop_rows(v: &mut Visit, notes: &[String]) {
    for n in notes.iter().filter(|n| n.starts_with("verworfen")) {
        let why = reason(n);
        v.dropped.extend(note_rows(n).into_iter().map(|(item, price)| (item, price, why.clone())));
    }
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

/// The rows pictures show: per price the most any one of them shows.
pub fn shown(pictures: &[Vec<u64>]) -> BTreeMap<u64, usize> {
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
    shown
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
    let shown = shown(pictures);
    // Rows of the same item and price go out as one with their amounts summed (`merge_same`):
    // such a row takes as many as its amount, where that is no more than the rows shown (a stack
    // of 30 is one row).
    let mut took: BTreeMap<u64, usize> = BTreeMap::new();
    for r in handed {
        let n = r.amount.map_or(1, |a| a as usize);
        let rows = if n > 1 && n <= shown.get(&r.price).copied().unwrap_or(0) { n } else { 1 };
        *took.entry(r.price).or_default() += rows;
    }
    for d in dropped {
        *took.entry(d.1).or_default() += 1;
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
        // Two rows of one item and price went out as one of amount 2: no gap; a stack of 30 takes
        // one row only.
        let merged = LiveRow { amount: Some(2), ..row("Jellopy", 5_000) };
        assert!(balance(&pictures, &[row("Elunium", 80_000), merged, row("Oridecon", 51_000)], &dropped).gaps.is_empty());
        let stack = LiveRow { amount: Some(30), ..row("Jellopy", 5_000) };
        assert_eq!(balance(&pictures, &[row("Elunium", 80_000), stack], &dropped).gaps, [(5_000, 1)]);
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
            // The character's own item windows now and then: no part of Annex's visit beyond ten
            // minutes after its last own record, and they do not keep it open.
            rec("g", 1, 300.0, Live { notes: vec!["Item-Fenster: Elunium, Affixe: -, kein Shop offen, nicht zugeordnet".into()], ..Default::default() }, &["g_panel.png"]),
            rec("h", 1, 590.0, Live { notes: vec!["Item-Fenster: Elunium, Affixe: -, kein Shop offen, nicht zugeordnet".into()], ..Default::default() }, &["h_panel.png"]),
            rec("i", 1, 700.0, Live { notes: vec!["Item-Fenster: Elunium, Affixe: -, kein Shop offen, nicht zugeordnet".into()], ..Default::default() }, &["i_panel.png"]),
            rec("f", 1, 2000.0, store("Annex", Vec::new()), &["f_panel.png"]),
        ];
        let (v, _) = visits(&scans);
        let who: Vec<(i64, Option<&str>, usize)> = v.iter().map(|v| (v.client, v.merchant.as_deref(), v.records)).collect();
        assert_eq!(who, [(1, Some("Bandito"), 3), (2, Some("Wanderer"), 1), (1, Some("Annex"), 3), (1, Some("Annex"), 1)]);
        assert_eq!(v[2].to, "t20", "the item windows do not stretch the visit");
        assert_eq!(v[0].pictures, ["a_panel.png", "b_panel.png"]);
        assert_eq!(v[0].dropped, [("+7 Blade".to_string(), 1_000, "Ausrüstung nicht vollständig erkannt".to_string())]);
        assert_eq!((v[0].from.as_str(), v[0].to.as_str()), ("t10", "t14"));
    }

    /// The rows a store dropped as it closed are noted in the scan that reads the next store,
    /// before that store's own note: they go with the store left (~Broterwerb~'s twelve helms in
    /// the scan of Ilwasto's store, 15.10.2026 22:53:46).
    #[test]
    fn rows_dropped_as_a_store_closed_go_with_it() {
        let store = |m: &str, notes: &[&str]| Live { kind: Some("vending".into()), merchant: Some(m.into()), notes: notes.iter().map(|n| n.to_string()).collect(), ..Default::default() };
        let scans = vec![
            rec("a", 1, 10.0, store("~Broterwerb~", &["Verkaufsstand: Händler ~Broterwerb~ (Pixel), 2 Zeilen, 0 neu, 2 Ausrüstung zurückgehalten"]), &["a_panel.png"]),
            rec(
                "b",
                1,
                13.0,
                store(
                    "Ilwasto",
                    &[
                        "verworfen: 2 Ausrüstung ohne Itemfenster: Nordfeld Platinum Helm (450.000 z), Nordfeld Platinum Helm (425.000 z)",
                        "zurückgehalten: Ausrüstung ohne Itemfenster: Poring Village Leek (1.999.999 z)",
                        "Verkaufsstand: Händler Ilwasto (Pixel), 1 Zeilen, 0 neu, 1 Ausrüstung zurückgehalten",
                    ],
                ),
                &["b_panel.png"],
            ),
            rec("c", 1, 15.0, Live { notes: vec!["verworfen: 1 Ausrüstung ohne Itemfenster: Poring Village Leek (1.999.999 z)".into()], ..Default::default() }, &[]),
        ];
        let (v, _) = visits(&scans);
        let prices = |v: &Visit| v.dropped.iter().map(|d| d.1).collect::<Vec<_>>();
        assert_eq!((prices(&v[0]), prices(&v[1])), (vec![450_000, 425_000], vec![1_999_999]));
    }

    /// A visit lasts minutes without records (nothing changed on the screen); a window read that
    /// the reading made nothing of is no picture of it but a loose one, told with the visit open;
    /// records long after the store's last own one go with no visit.
    #[test]
    fn a_visit_lasts_while_nothing_changes() {
        use crate::marketrec::MetaPanel;
        let area = [0, 76, 280, 400];
        let with = |mut r: RecScan, panels: &[[u32; 4]], read: Option<[u32; 4]>| {
            r.meta.panels = panels.iter().map(|a| MetaPanel { area: *a, ..Default::default() }).collect();
            r.meta.read = read;
            r
        };
        let store = |notes: &[&str]| Live { kind: Some("vending".into()), merchant: Some("MoneyInTheBank".into()), notes: notes.iter().map(|n| n.to_string()).collect(), ..Default::default() };
        let scans = vec![
            with(rec("a", 1, 10.0, store(&["Verkaufsstand: Händler MoneyInTheBank (Pixel), 12 Zeilen, 0 neu"]), &["a_panel.png"]), &[area], Some(area)),
            // Five minutes of nothing changing, then the item window beside the store.
            with(rec("b", 1, 310.0, Live { notes: vec!["Item-Fenster: Subjugation Team's Ring, Affixe: -, an die markierte Zeile".into()], ..Default::default() }, &["b_panel.png"]), &[area, [300, 240, 280, 180]], Some([300, 240, 280, 180])),
            // Another store at the same place that the reading did not see.
            with(rec("c", 1, 320.0, Live::default(), &["c_panel.png"]), &[area], Some(area)),
            // The window gone: its rows dropped in that scan.
            with(rec("d", 1, 330.0, Live { notes: vec!["verworfen: 1 Ausrüstung nicht vollständig erkannt: Jur (700.000 z, Item-Fenster fehlte)".into()], ..Default::default() }, &[]), &[], None),
            with(rec("e", 1, 1000.0, Live { notes: vec!["Item-Fenster: Elunium, Affixe: -, kein Shop offen".into()], ..Default::default() }, &["e_panel.png"]), &[[10, 10, 300, 300]], Some([10, 10, 300, 300])),
            with(rec("f", 1, 1010.0, Live::default(), &["f_panel.png"]), &[area], Some(area)),
        ];
        let (v, loose) = visits(&scans);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].records, v[0].pictures.clone()), (4, vec!["a_panel.png".to_string(), "b_panel.png".to_string()]));
        assert_eq!(v[0].dropped.iter().map(|d| d.1).collect::<Vec<_>>(), [700_000]);
        let told: Vec<(&str, Option<usize>, bool)> = loose.iter().map(|l| (l.picture.as_str(), l.visit, l.torn)).collect();
        assert_eq!(told, [("c_panel.png", Some(0), false), ("f_panel.png", None, false)]);
        assert_eq!(v[0].ticks, (10.0, 330.0));
        assert!(!v[0].torn);
        // A picture read whose window is not among the record's panels tears the visit.
        let mut torn = scans.clone();
        torn[1].meta.read = None;
        assert!(visits(&torn).0[0].torn);
    }

    /// A new run of the tracker ends the visit open in the last run: its rows held back never
    /// went anywhere (Elunium, 16.10.2026 15:57:17).
    #[test]
    fn a_restart_cuts_the_open_visit() {
        let store = Live { kind: Some("vending".into()), merchant: Some("Elunium".into()), notes: vec!["Verkaufsstand: Händler Elunium (Pixel), 3 Zeilen, 2 neu, 1 Ausrüstung zurückgehalten".into()], ..Default::default() };
        let mut later = rec("b", 1, 0.2, store.clone(), &["b_panel.png"]);
        later.meta.run = "r2".into();
        let (v, _) = visits(&[rec("a", 1, 30.0, store, &["a_panel.png"]), later]);
        assert_eq!(v.len(), 2);
        assert!(v[0].cut && !v[1].cut);
    }

    /// Rows dropped long after the store was looked at last, alone in their scan or before the
    /// same store's next read, are still that store's; a record without version (before
    /// 1.3.124) marks its visit old.
    #[test]
    fn rows_dropped_late_still_go_with_their_store() {
        let store = |notes: &[&str]| Live { kind: Some("vending".into()), merchant: Some("MoneyInTheBank".into()), notes: notes.iter().map(|n| n.to_string()).collect(), ..Default::default() };
        let mut first = rec("a", 1, 10.0, store(&["Verkaufsstand: Händler MoneyInTheBank (Pixel), 2 Zeilen, 0 neu, 2 Ausrüstung zurückgehalten"]), &["a_panel.png"]);
        first.meta.version = "1.3.124".into();
        let scans = vec![
            first,
            rec("b", 1, 700.0, Live { notes: vec!["verworfen: 1 Ausrüstung ohne Itemfenster: Jur (700.000 z)".into()], ..Default::default() }, &[]),
            rec("c", 1, 2000.0, store(&["verworfen: 1 Ausrüstung ohne Itemfenster: Jur (900.000 z)", "Verkaufsstand: Händler MoneyInTheBank (Pixel), 0 Zeilen, 0 neu"]), &["c_panel.png"]),
        ];
        let (v, _) = visits(&scans);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].dropped.iter().map(|d| d.1).collect::<Vec<_>>(), [700_000, 900_000]);
        assert!(v[1].dropped.is_empty());
        assert!(!v[0].old && v[1].old);
    }
}
