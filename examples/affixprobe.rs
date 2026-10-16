//! Runs the search by options against a market database: `cargo run --example affixprobe --
//! <markt.sqlite> "atk 30 crit 5" "matk 25" ...` (a copy: opening it may migrate it). Prints how
//! each text was understood and the pieces found in the last 90 days.

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("markt.sqlite");
    let db = grindwatch::market_server::Db::open(std::path::Path::new(&path)).expect("open");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    for q in args {
        let terms = grindwatch::affixquery::parse(&q);
        println!("{q:?} -> {}", grindwatch::affixquery::describe(&terms).unwrap_or_default());
        for o in db.affix_search(&q, "", 90, "", now, 60).expect("search") {
            println!("    {} | {} | {} z | {}", o.item, o.affixes.join(" | "), o.price, o.merchant);
        }
    }
}
