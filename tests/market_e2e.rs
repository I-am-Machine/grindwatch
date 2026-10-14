//! The market reading from a real client picture to the search by options: a vending window
//! with a picked row and the item window of that piece open (a capture from a player's client),
//! read as the tracker does over two scans, stored by the server and found by its options.
//! The OCR is stood in by the lines the reads give for each picture; the pictures, the panels,
//! the picked row and the item window come from the capture's pixels.

use grindwatch::imageops::{load_png_rgba, Rgba};
use grindwatch::loot::Prices;
use grindwatch::market::{Observation, StoreKind};
use grindwatch::market_ocr::ShopWatch;
use grindwatch::market_server::Db;
use grindwatch::TextLine;

fn lines(ls: &[(f32, f32, f32, &str)]) -> Vec<TextLine> {
    ls.iter().map(|&(x, y, h, t)| TextLine { text: t.into(), x, y, w: 7.0 * t.chars().count() as f32, h }).collect()
}

/// What the OCR gives for each picture the watcher reads, told apart by size: the store window
/// (the picked row in it, its blue made white), its title bar, and the item window with its
/// option boxes. The prices the pixels show are the ones these lines give.
fn ocr(img: &Rgba) -> Option<Vec<TextLine>> {
    Some(match (img.w, img.h) {
        // The window, the picked row too; the title thinned to junk.
        (582, 574) => lines(&[
            (15.0, 82.0, 13.0, "Merc ant Shop - Hae ler_1"),
            (76.0, 110.0, 12.0, "Arc Wand"),
            (190.0, 110.0, 12.0, "2,899,999 Z"),
            (76.0, 138.0, 12.0, "Arc Wand"),
            (190.0, 138.0, 12.0, "2,599,999 Z"),
            (76.0, 174.0, 12.0, "Isis Card"),
            (190.0, 174.0, 12.0, "189,999 Z"),
            (76.0, 206.0, 12.0, "Driller Card"),
            (190.0, 206.0, 12.0, "148,888 Z"),
            (76.0, 238.0, 12.0, "Mummy Card"),
            (190.0, 238.0, 12.0, "144,999 Z"),
            (296.0, 244.0, 12.0, "Buying Items"),
            (76.0, 270.0, 12.0, "Matyr Card"),
            (190.0, 270.0, 12.0, "148,888 Z"),
            (76.0, 398.0, 12.0, "Arc Wand"),
            (190.0, 398.0, 12.0, "189,999 Z"),
            (76.0, 430.0, 12.0, "Arc Wand"),
            (190.0, 430.0, 12.0, "189,999 Z"),
            (76.0, 462.0, 12.0, "Arc Wand"),
            (190.0, 462.0, 12.0, "229,999 Z"),
            (292.0, 402.0, 12.0, "Total : 0 Zeny"),
            (459.0, 402.0, 12.0, "Buy"),
            (504.0, 402.0, 12.0, "Cancel"),
        ]),
        // The title bar as black on white: clean.
        (582, h) if h < 110 => lines(&[(15.0, 82.0, 13.0, "Merchant Shop - Haendler_1")]),
        // The item window: name right of the picture, description, the option boxes below.
        (348, 622) => lines(&[
            (103.0, 30.0, 10.0, "Arc Wand"),
            (107.0, 53.0, 11.0, "Magic staff retaining"),
            (107.0, 166.0, 9.0, "MATK +95"),
            (107.0, 203.0, 11.0, "Type : One-Handed Staff"),
            (107.0, 239.0, 12.0, "Weight : 40"),
            (25.0, 359.0, 9.0, "MATK +23"),
            (25.0, 388.0, 10.0, "Variable Casting Time -10%"),
            (25.0, 414.0, 10.0, "Magical Damage to Demon Monsters +10%"),
        ]),
        _ => Vec::new(),
    })
}

#[test]
fn a_piece_from_the_picture_to_the_search_by_its_options() {
    grindwatch::skip_without_fixtures!();
    let frame = load_png_rgba(&grindwatch::testdata::path().join("shop_frame_affixes.png")).unwrap();
    let mut db = Prices::embedded();
    let mut watch = ShopWatch::default();
    let mut read = ocr;

    // First scan: the store window, with the picked row and the merchant from the title bar.
    let a = watch.scan(&frame, 100.0, &mut db, false, &mut read);
    assert_eq!(a.kind, Some(StoreKind::Vending));
    assert_eq!(a.merchant.as_deref(), Some("Haendler_1"), "from the title bar read on its own");
    let rows: Vec<(&str, u64)> = a.rows.iter().map(|r| (r.item.as_str(), r.price)).collect();
    assert!(rows.contains(&("Arc Wand", 2_599_999)), "the picked row is there: {rows:?}");
    assert_eq!(rows.iter().filter(|r| r.0 == "Arc Wand").count(), 4, "{rows:?}");
    // The pieces each row offers: the counts over the icons, read from the pixels (the OCR's
    // lines have none), two Arc Wands of one price as one row of two.
    let pieces: Vec<(&str, u64, Option<u32>)> = a.rows.iter().map(|r| (r.item.as_str(), r.price, r.amount)).collect();
    assert_eq!(
        pieces,
        [
            ("Arc Wand", 2_899_999, Some(1)),
            ("Arc Wand", 2_599_999, Some(1)),
            ("Isis Card", 189_999, Some(43)),
            ("Driller Card", 148_888, Some(20)),
            ("Mummy Card", 144_999, Some(9)),
            ("Matyr Card", 148_888, Some(3)),
            ("Arc Wand", 189_999, Some(2)),
            ("Arc Wand", 229_999, Some(1)),
        ]
    );
    assert!(a.notes.iter().any(|n| n.contains("markiert: Arc Wand für 2.599.999 z")), "{:?}", a.notes);

    // Second scan: the store unchanged, the item window read; its options go with the picked row.
    let b = watch.scan(&frame, 103.0, &mut db, false, &mut read);
    assert_eq!(b.rows.len(), 1, "{:?}", b.rows);
    assert_eq!((b.rows[0].item.as_str(), b.rows[0].price), ("Arc Wand", 2_599_999));
    assert_eq!(b.rows[0].affixes, ["MATK +23", "Variable Casting Time -10%", "Magical Damage to Demon Monsters +10%"]);
    assert!(b.notes.iter().any(|n| n.contains("an die markierte Zeile")), "{:?}", b.notes);

    // A third scan finds nothing new: nothing goes out twice.
    let c = watch.scan(&frame, 106.0, &mut db, false, &mut read);
    assert!(c.rows.is_empty(), "{:?}", c.rows);

    // On the server: stored with merchant and options, found by them, and only by them.
    let dir = std::env::temp_dir().join(format!("grindwatch_market_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut server = Db::open(&dir.join("markt.sqlite")).unwrap();
    let now = chrono::Utc::now().timestamp();
    let obs: Vec<Observation> = [&a, &b]
        .iter()
        .flat_map(|o| {
            o.rows.iter().map(|r| Observation {
                item: r.item.clone(),
                price: r.price,
                amount: r.amount,
                kind: o.kind.unwrap(),
                map: Some("prontera".into()),
                server: None,
                shop: o.shop.clone(),
                merchant: o.merchant.clone(),
                affixes: r.affixes.clone(),
                cards: r.cards.clone(),
                source: String::new(),
                checked: true,
                seen_at: now - 5,
            })
        })
        .collect();
    server.insert("e2e0000000000000", &obs, now).unwrap();
    for q in ["demon", "MATK +23", "variable casting"] {
        let found = server.affix_search(q, "", 30, "", now, 60).unwrap();
        let got: Vec<(&str, u64, &str)> = found.iter().map(|o| (o.item.as_str(), o.price, o.merchant.as_str())).collect();
        assert_eq!(got, [("Arc Wand", 2_599_999, "Haendler_1")], "search {q:?}");
    }
    assert!(server.affix_search("hit", "", 30, "", now, 60).unwrap().is_empty());
    // Name and options together: the Arc Wand with Demon, no card with it.
    assert_eq!(server.affix_search("demon", "arc wand", 30, "", now, 60).unwrap().len(), 1);
    assert!(server.affix_search("demon", "card", 30, "", now, 60).unwrap().is_empty());
    let offers = server.offers("Arc Wand", 7, "", now, 60).unwrap().unwrap();
    assert_eq!(offers.len(), 4, "four Arc Wands in this store");
    assert_eq!(offers.iter().filter(|o| !o.affixes.is_empty()).count(), 1, "options on the picked one only");
    assert!(offers.iter().all(|o| o.merchant == "Haendler_1"));
    let _ = std::fs::remove_dir_all(&dir);
}
