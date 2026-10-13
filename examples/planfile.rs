//! Prints the storage plan for inventories read from stdin, one per line:
//! `name full_in_h refill_h share`. Args: start minute of the day, bedtime minute, sleep hours.
use grindwatch::storageplan::{blocks, nights, plan_with, Inventory, Sleep};
use std::io::Read;

fn main() {
    let a: Vec<f64> = std::env::args().skip(1).filter_map(|s| s.parse().ok()).collect();
    let (start_min, bed, hours, wait_min) = (a[0], a[1] as u32, a[2], a.get(3).copied().unwrap_or(0.0));
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let invs: Vec<Inventory> = input
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            Some(Inventory { name: f.first()?.to_string(), full_in: f.get(1)?.parse::<f64>().ok()? * 3600.0, refill: f.get(2)?.parse::<f64>().ok()? * 3600.0, share: f.get(3)?.parse().ok()? })
        })
        .collect();
    let clock = |s: f64| {
        let m = (start_min + s / 60.0).round() as i64;
        format!("{}{:02}:{:02}", if m >= 24 * 60 { "+" } else { " " }, (m / 60) % 24, m % 60)
    };
    let nights = blocks(&nights(Some(Sleep { start_min: bed, hours }), start_min), Vec::new());
    let runs = plan_with(&invs, 12, &nights, wait_min * 60.0);
    let day: Vec<_> = runs.iter().filter(|r| r.until <= 48.0 * 3600.0).collect();
    // Hours the inventories stand full, emptying at the end of each window.
    let mut full: Vec<f64> = invs.iter().map(|i| i.full_in).collect();
    let mut idle = 0.0;
    for r in &day {
        for n in &r.chars {
            let j = invs.iter().position(|i| &i.name == n).unwrap();
            idle += (r.until - full[j]).max(0.0);
            full[j] = r.until + invs[j].refill;
        }
    }
    for f in &full {
        idle += (48.0 * 3600.0 - f).max(0.0);
    }
    println!("{} Leerungen in 48 h, voll gestanden zusammen {:.1} h", day.len(), idle / 3600.0);
    for r in &day {
        println!("{} bis {}: {}{}", clock(r.from), clock(r.until), r.chars.join(", "), if r.before_sleep { "  (vor dem Schlafen)" } else { "" });
    }
}
