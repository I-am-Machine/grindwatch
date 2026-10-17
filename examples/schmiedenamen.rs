//! Dry run of the market server's full names of forged and brewed pieces (`docs/marktserver.md`,
//! "Was ankommt und was nicht"): copies the database given, read-only, into a folder of its own
//! (`<Temp>\grindwatch-schmiedenamen\`), opens the copy as the server does at its start (every
//! start migration runs on the copy, the original is not touched) and prints
//! `markt-schmiedenamen.txt` from that folder: which rows with "Hergestellt von" among their
//! options go under their full name ("Sumosell's Embryo") and which go (the client's stand-in
//! "Nameless" for the maker, or the same offer under the full name already), then the crafted
//! rows of the copy.
//! `cargo run --release --example schmiedenamen -- "%APPDATA%\Grindwatch\markt.sqlite"`
use std::path::PathBuf;

fn main() {
    let Some(source) = std::env::args().nth(1).map(PathBuf::from) else {
        eprintln!("Aufruf: schmiedenamen <markt.sqlite>");
        std::process::exit(2);
    };
    let dir = std::env::temp_dir().join("grindwatch-schmiedenamen");
    if let Err(e) = std::fs::remove_dir_all(&dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("Ordner {} nicht geleert: {e}", dir.display());
            std::process::exit(1);
        }
    }
    std::fs::create_dir_all(&dir).expect("Ordner für die Kopie");
    let copy = dir.join("markt.sqlite");
    // Read-only: the server may be running on the original.
    let original = rusqlite::Connection::open_with_flags(&source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap_or_else(|e| panic!("{} nicht geöffnet: {e}", source.display()));
    original.execute("VACUUM INTO ?1", [copy.to_string_lossy()]).expect("Kopie schreiben");
    drop(original);
    println!("Kopie von {} in {}.\n", source.display(), dir.display());
    drop(grindwatch::market_server::Db::open(&copy).expect("Kopie öffnen"));
    match std::fs::read_to_string(dir.join(grindwatch::market_server::CRAFTED_REPORT)) {
        Ok(report) => print!("{report}\n"),
        Err(_) => println!("Keine Zeile mit „Hergestellt von“ zu ändern.\n"),
    }
    let c = rusqlite::Connection::open(&copy).expect("Kopie lesen");
    let mut st = c.prepare("SELECT id, item, price, merchant, affixes FROM obs WHERE item LIKE '%''s %' ORDER BY id").expect("Abfrage");
    let rows: Vec<(i64, String, i64, String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).expect("Abfrage").map(Result::unwrap).collect();
    let items = grindwatch::loot::Prices::embedded();
    println!("Hergestellte Stücke in der Kopie:");
    for (id, item, price, merchant, affixes) in rows.iter().filter(|r| grindwatch::market::crafted_from_name(&r.1, &|n| items.exact_game_item(n)).is_some()) {
        println!("  {id:5}  {item}  {price} z  {merchant}  [{affixes}]");
    }
}
