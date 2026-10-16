//! Dry run of the market server's map names (`docs/marktserver.md`, "Map-Namen"): copies the
//! database given, read-only, into a folder of its own (`<Temp>\grindwatch-mapnamen\`), opens the
//! copy as the server does at its start (every start migration runs on the copy, the original
//! is not touched) and prints `markt-mapnamen.txt` from that folder: which prices and map
//! pieces go under a map's full name and which go as no map of the game. With the folder of a
//! market recording (`debug\markt-test`) as second argument it also counts, per map the market
//! reading used, the store rows read there and what becomes of them now (`mapnames::canonical`):
//! out under the same name, out under the full name, or waiting for a map of the game.
//! `cargo run --release --example mapnamen -- "%APPDATA%\Grindwatch\markt.sqlite" ["%APPDATA%\Grindwatch\debug\markt-test"]`
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(source) = args.next().map(PathBuf::from) else {
        eprintln!("Aufruf: mapnamen <markt.sqlite> [<markt-test-Ordner>]");
        std::process::exit(2);
    };
    let recording = args.next().map(PathBuf::from);
    let dir = std::env::temp_dir().join("grindwatch-mapnamen");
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
    let maps = |sql: &str| -> Vec<(String, i64)> {
        let c = rusqlite::Connection::open(&copy).expect("Kopie lesen");
        let mut st = c.prepare(sql).expect("Abfrage");
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).expect("Abfrage").map(Result::unwrap).collect()
    };
    let show = |title: &str, rows: &[(String, i64)]| {
        println!("{title}:");
        for (m, n) in rows {
            println!("  {n:6}  {}", if m.is_empty() { "(keine, Shop-Suche)" } else { m });
        }
    };
    let (obs, hunts) = ("SELECT map, COUNT(*) FROM obs GROUP BY map ORDER BY 2 DESC", "SELECT map, COUNT(*) FROM hunts GROUP BY map ORDER BY 2 DESC");
    println!("Kopie von {} in {}.\n", source.display(), dir.display());
    show("Preise je Map vorher", &maps(obs));
    show("Map-Stücke je Map vorher", &maps(hunts));
    drop(grindwatch::market_server::Db::open(&copy).expect("Kopie öffnen"));
    match std::fs::read_to_string(dir.join(grindwatch::market_server::MAP_NAMES_REPORT)) {
        Ok(report) => print!("\n{report}\n"),
        Err(_) => println!("\nKein Map-Name zu ändern.\n"),
    }
    show("Preise je Map nachher", &maps(obs));
    show("Map-Stücke je Map nachher", &maps(hunts));

    let Some(recording) = recording else { return };
    // Per map the market reading used: (scans, scans with store rows, store rows).
    let mut seen: BTreeMap<Option<String>, (usize, usize, usize)> = BTreeMap::new();
    for entry in std::fs::read_dir(&recording).unwrap_or_else(|e| panic!("{} nicht lesbar: {e}", recording.display())).flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with("_meta.json") {
            continue;
        }
        let Ok(meta) = std::fs::read_to_string(entry.path()).map_err(|_| ()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|_| ())) else { continue };
        let map = meta["map"].as_str().map(str::to_string);
        let rows = meta["live"]["rows"].as_array().map_or(0, Vec::len);
        let store = !meta["live"]["kind"].is_null() && rows > 0;
        let s = seen.entry(map).or_default();
        s.0 += 1;
        s.1 += store as usize;
        s.2 += if store { rows } else { 0 };
    }
    println!("\nAufnahmen in {}: Map des Marktlesens, Scans, Scans mit Ladenzeilen, Ladenzeilen, und jetzt:", recording.display());
    let (mut same, mut renamed, mut held, mut held_before) = (0, 0, 0, 0);
    for (map, (scans, stores, rows)) in &seen {
        let now = map.as_deref().and_then(grindwatch::mapnames::canonical);
        let what = match (map, &now) {
            (None, _) => {
                held_before += rows;
                "wartet auf die Map (wie bisher)".to_string()
            }
            (Some(m), Some(n)) if m == n => {
                same += rows;
                "geht raus wie bisher".to_string()
            }
            (Some(_), Some(n)) => {
                renamed += rows;
                format!("geht raus als {n}")
            }
            (Some(_), None) => {
                held += rows;
                "keine Map des Spiels: wartet".to_string()
            }
        };
        println!("  {:24} {scans:6} {stores:5} {rows:5}  {what}", map.as_deref().unwrap_or("(keine)"));
    }
    println!("Ladenzeilen: {same} wie bisher, {renamed} unter dem vollen Namen, {held} warten jetzt statt mit falscher Map rauszugehen, {held_before} warteten schon vorher.");
}
