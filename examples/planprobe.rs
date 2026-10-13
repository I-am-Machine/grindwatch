//! Prints the storage plan for given inventories: name share% full_in_h max.
use grindwatch::storageplan::{plan, Inventory};

fn main() {
    let start_min = 18 * 60 + 58;
    let data = [
        ("-Bianca-", 17.0, 21.27, 5650.0),
        ("Lisel_Hexe", 33.0, 6.35, 3120.0),
        ("Goldpiggies", 47.0, 2.95, 5800.0),
        ("Gregor", 9.0, 10.3, 5800.0),
        ("Brutalus", 52.0, 4.25, 5800.0),
        ("JustAutoHunt", 40.0, 39.7, 5000.0),
        ("ThatIsAFK!", 51.0, 3.38, 5800.0),
        ("ThatIsNuts!", 29.0, 40.1, 2430.0),
    ];
    let invs: Vec<Inventory> = data
        .iter()
        .map(|(n, share, full_h, max)| {
            let rate = (0.68 - share / 100.0) * max / (full_h * 3600.0);
            let refill = (0.68 - 0.15) * max / rate;
            println!("{:<13} {:>3.0} %  voll in {:>5.1} h  {:>4.0}/h  leer->voll {:>5.1} h", n, share, full_h, rate * 3600.0, refill / 3600.0);
            Inventory { name: n.to_string(), full_in: full_h * 3600.0, refill, share: share / 100.0 }
        })
        .collect();
    let clock = |s: f64| {
        let m = (start_min as f64 + s / 60.0).round() as i64;
        format!("{}{:02}:{:02}", if m >= 24 * 60 { "+" } else { "" }, (m / 60) % 24, m % 60)
    };
    let nights = grindwatch::storageplan::blocks(&grindwatch::storageplan::nights(Some(grindwatch::storageplan::Sleep { start_min: 23 * 60 + 30, hours: 9.0 }), start_min as f64), Vec::new());
    for r in plan(&invs, 6, &nights) {
        println!("{} bis {}: {}{}{} {:?}", clock(r.from), clock(r.until), r.chars.join(", "), if r.everyone { " (alle)" } else { "" }, if r.before_sleep { " VOR DEM SCHLAFEN" } else { "" }, r.full_at_night.iter().map(|(n, t)| format!("{} {}", n, clock(*t))).collect::<Vec<_>>());
    }
}
