//! Dry run of the market server's repair of misread merchant names (`markt.sqlite`, database
//! version 5, see `docs/marktserver.md`, "Händlernamen"): copies the database given into a
//! folder of its own (`<Temp>\grindwatch-haendlernamen\`, or the folder given as second
//! argument), opens the copy as the server does at its start (every start migration runs on
//! the copy, the original is not touched) and prints `markt-haendlernamen.txt` from that
//! folder: what the server would rewrite, and which reads stay without a match.
//! `cargo run --release --example haendlernamen -- "%APPDATA%\Grindwatch\markt.sqlite" [<Ordner>]`
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(source) = args.next().map(PathBuf::from) else {
        eprintln!("Aufruf: haendlernamen <markt.sqlite> [<Ordner für die Kopie>]");
        std::process::exit(2);
    };
    let dir = args.next().map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("grindwatch-haendlernamen"));
    if let Err(e) = std::fs::remove_dir_all(&dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("Ordner {} nicht geleert: {e}", dir.display());
            std::process::exit(1);
        }
    }
    std::fs::create_dir_all(&dir).expect("Ordner für die Kopie");
    let copy = dir.join("markt.sqlite");
    std::fs::copy(&source, &copy).unwrap_or_else(|e| panic!("{} nicht kopiert: {e}", source.display()));
    let before: i64 = rusqlite::Connection::open(&copy).and_then(|c| c.query_row("SELECT COUNT(*) FROM obs", [], |r| r.get(0))).expect("Kopie lesen");
    let db = grindwatch::market_server::Db::open(&copy).expect("Kopie öffnen");
    println!("Kopie von {} in {}: {} Einträge, nach dem Start {}.", source.display(), dir.display(), before, db.count());
    match std::fs::read_to_string(dir.join(grindwatch::market_server::NAMES_REPORT)) {
        Ok(report) => print!("\n{report}"),
        Err(_) => println!("Keine Händlernamen umzuschreiben, keine Lesung ohne Zuordnung (oder die Datenbank war schon auf Version 5)."),
    }
}
