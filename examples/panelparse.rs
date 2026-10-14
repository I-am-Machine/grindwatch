//! Runs the market reading on the OCR lines the test mode saved (`debug/markt-test/*_panel.txt`,
//! "x y w h | text" per line) and prints one JSON line per file: the store window read from
//! them (kind, merchant, rows with refine, cards and options), the item window and the title of
//! an enchantment's description window ("enchant_window"), if any. No OCR is run again, so the
//! output is exactly what the tracker made of those lines.
//! `cargo run --release --example panelparse -- file_panel.txt ...`
use grindwatch::market_ocr::{parse_enchant_window, parse_item_info, parse_store};
use grindwatch::TextLine;

fn lines(text: &str) -> Vec<TextLine> {
    text.lines()
        .filter_map(|l| {
            let (pos, t) = l.split_once(" | ")?;
            let n: Vec<f32> = pos.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            (n.len() == 4).then(|| TextLine { text: t.to_string(), x: n[0], y: n[1], w: n[2], h: n[3] })
        })
        .collect()
}

fn main() {
    let mut db = grindwatch::loot::Prices::embedded();
    // The client's item descriptions, which the tracker reads in the background from its first
    // window read on (`ShopWatch::scan`), there before an item window's description is needed.
    let _ = grindwatch::itemdesc::all_descriptions(std::time::Duration::from_secs(30));
    for path in std::env::args().skip(1) {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let l = lines(&text);
        let scan = parse_store(&l, &mut db);
        let info = parse_item_info(&l, &mut db);
        let out = serde_json::json!({
            "file": path,
            "store": {
                "kind": scan.kind.map(|k| k.word()),
                "own": scan.own,
                "npc": scan.npc,
                "usable": scan.usable(),
                "merchant": scan.merchant,
                "title": scan.title,
                "priced": scan.priced,
                "rows": scan.rows.iter().map(|r| serde_json::json!({"item": r.item, "price": r.price, "amount": r.amount, "cards": r.cards, "affixes": r.affixes, "lines": r.lines})).collect::<Vec<_>>(),
            },
            "item_window": info.map(|i| serde_json::json!({"item": i.item, "cards": i.cards, "affixes": i.affixes, "maker": i.maker, "stars": i.stars, "element": i.element})),
            "enchant_window": parse_enchant_window(&l),
        });
        println!("{}", out);
    }
}
