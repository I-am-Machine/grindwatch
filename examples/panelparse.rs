//! Runs the market reading on the OCR lines the test mode saved (`debug/markt-test/*_panel.txt`,
//! "x y w h | text" per line) and prints one JSON line per file: the store window read from
//! them (kind, merchant, rows with refine, cards and options), the forged and brewed pieces among
//! its rows ("crafted": item, maker, price, the count over the icon), the item window, the title of
//! an enchantment's description window ("enchant_window") and the rows of the Shop Search
//! ("search": shop, item, price, amount, cards), if any. No OCR is run again, so the output is
//! exactly what the tracker made of those lines. The watcher reads the search's stores' titles
//! and items' names from the picture's pixels and confirms its rows by them besides: where the
//! picture is found (`X_panel.png` next to the lines, else in the test data's `market` folder,
//! see `grindwatch::testdata`), the rows are read with it (`parse_search_pictured`) and each row
//! says whether its title and name came from the pixels ("titled", "named"), whether its item
//! was told by the picture left of the row ("pictured", a cut name several items start with) and
//! whether the pixels confirm it ("sure": the row and its store's title, "row_sure": the row without its
//! title, "shop_sure": the title letter by letter), else null.
//! `cargo run --release --example panelparse -- file_panel.txt ...`
use grindwatch::imageops::{load_png_rgba, Rgba};
use grindwatch::market_ocr::{crafted_rows, fill_icon_counts, panel_for_ocr, parse_enchant_window, parse_item_info, parse_item_info_pictured, parse_search, parse_search_pictured, parse_store, picked_band, price_cells, search_row_sure, search_shop_sure};
use grindwatch::market::StoreKind;
use grindwatch::market_ocr::StoreScan;
use grindwatch::TextLine;
use std::path::Path;

/// The picture the lines of `path` were read from.
fn picture(path: &str) -> Option<Rgba> {
    let png = Path::new(path).with_extension("png");
    let name = png.file_name()?.to_owned();
    [Some(png), grindwatch::testdata::dir().map(|d| d.join("market").join(&name))].into_iter().flatten().find(|p| p.is_file()).and_then(|p| load_png_rgba(&p).ok())
}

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
        // Forged and brewed pieces, which the tracker takes from a store's rows besides.
        let mut crafted = if scan.kind.is_some() && !scan.npc { crafted_rows(&l, &scan, &mut db) } else { Vec::new() };
        // Their counts over the icons, as the tracker takes them in another player's vending window.
        if !crafted.is_empty() && scan.kind == Some(StoreKind::Vending) && !scan.own && scan.words.contains(&"buying items") {
            if let Some(pic) = picture(&path) {
                let prices = price_cells(&panel_for_ocr(&pic, picked_band(&pic)));
                let mut made = StoreScan { rows: crafted.iter().map(|c| c.0.clone()).collect(), ..Default::default() };
                fill_icon_counts(&pic, &l, &prices, &mut made);
                for (c, r) in crafted.iter_mut().zip(made.rows) {
                    c.0.amount = r.amount;
                }
            }
        }
        // An item window's title from the pixels where they give it, as the tracker reads it.
        let info = match picture(&path) {
            Some(pic) => parse_item_info_pictured(&l, &pic, &mut db),
            None => parse_item_info(&l, &mut db),
        };
        let lined = parse_search(&l, &mut db);
        // With the picture the titles and names come from its pixels, as the tracker reads them.
        let crop = lined.as_ref().and_then(|_| picture(&path));
        let search = match &crop {
            Some(c) => parse_search_pictured(c, &l, &mut db),
            None => lined,
        };
        let prices = crop.as_ref().map(|c| price_cells(&panel_for_ocr(c, picked_band(c)))).unwrap_or_default();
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
            "crafted": crafted.iter().map(|(r, c)| serde_json::json!({"item": r.item, "maker": c.maker, "stars": c.stars, "element": c.element, "price": r.price, "amount": r.amount})).collect::<Vec<_>>(),
            "item_window": info.map(|i| serde_json::json!({"item": i.item, "cards": i.cards, "affixes": i.affixes, "unread": i.unread, "maker": i.maker, "stars": i.stars, "element": i.element})),
            "enchant_window": parse_enchant_window(&l),
            "search": search.map(|s| serde_json::json!({
                "skipped": s.skipped,
                "rows": s.rows.iter().map(|r| {
                    let shop_sure = crop.as_ref().map(|c| search_shop_sure(c, &s, r));
                    let row_sure = crop.as_ref().map(|c| search_row_sure(c, &l, &s, r, &prices));
                    let sure = row_sure.map(|ok| ok && shop_sure == Some(true));
                    serde_json::json!({"shop": r.shop, "titled": r.titled, "item": r.row.item, "price": r.row.price, "amount": r.row.amount, "cards": r.row.cards, "index": r.index, "name": r.name, "named": r.named, "pictured": r.pictured, "sure": sure, "row_sure": row_sure, "shop_sure": shop_sure})
                }).collect::<Vec<_>>(),
            })),
        });
        println!("{}", out);
    }
}
