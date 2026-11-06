//! Dry run of the market server's version 10 (`docs/marktserver.md`, "Was ankommt und was
//! nicht"): copies the database given, read-only, into a folder of its own
//! (`<Temp>/grindwatch-clientitems/`), opens the copy as the server does at its start (every start
//! migration runs on the copy, the original is not touched) and prints `markt-clientitems.txt`
//! from that folder: which offers kept under names the client does not have go under the
//! client's ("Hunter's Cap" → "Hunter’s Cape"), which go (gear without its item window, names no
//! item has), then how many offers of Hunter’s Cape the copy holds with and without options.
//! `cargo run --release --example clientitems -- /srv/grindwatch/markt.sqlite`
use std::path::PathBuf;

fn main() {
    let Some(source) = std::env::args().nth(1).map(PathBuf::from) else {
        eprintln!("Aufruf: clientitems <markt.sqlite>");
        std::process::exit(2);
    };
    let dir = std::env::temp_dir().join("grindwatch-clientitems");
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
    let before: i64 = original.query_row("SELECT COUNT(*) FROM obs", [], |r| r.get(0)).expect("Zählen");
    drop(original);
    println!("Kopie von {} in {} ({before} Angebote).\n", source.display(), dir.display());
    drop(grindwatch::market_server::Db::open(&copy).expect("Kopie öffnen"));
    match std::fs::read_to_string(dir.join(grindwatch::market_server::CLIENT_ITEMS_REPORT)) {
        Ok(report) => print!("{report}\n"),
        Err(_) => println!("Kein Angebot unter einem Namen, den der Client nicht hat.\n"),
    }
    let c = rusqlite::Connection::open(&copy).expect("Kopie lesen");
    let after: i64 = c.query_row("SELECT COUNT(*) FROM obs", [], |r| r.get(0)).expect("Zählen");
    let mut st = c
        .prepare("SELECT item, kind, source, checked, affixes != '', COUNT(*) FROM obs WHERE item LIKE '%Hunter’s Cape' GROUP BY 1, 2, 3, 4, 5 ORDER BY 1, 2, 3, 4, 5")
        .expect("Abfrage");
    let rows: Vec<(String, i64, String, bool, bool, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).expect("Abfrage").map(Result::unwrap).collect();
    println!("Hunter’s Cape in der Kopie (Item; Art; Quelle; gelesen; mit Affixen; Angebote):");
    for (item, kind, source, checked, affixes, n) in rows {
        println!("{item}; {}; {}; {}; {}; {n}", if kind == 1 { "Ankauf" } else { "Verkauf" }, if source.is_empty() { "Laden" } else { &source }, if checked { "ja" } else { "nein" }, if affixes { "ja" } else { "nein" });
    }
    println!("\nAngebote vorher {before}, nachher {after}.");
}
