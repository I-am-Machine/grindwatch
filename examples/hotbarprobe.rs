//! Lists what the arrow tracking sees in full window captures: the slot cells of the shortcut
//! bars, every cell with a count, and which of them show arrows (by the icons of the installed
//! client; without it, only the counts):
//! `cargo run --release --example hotbarprobe -- win0.png …`
use grindwatch::hotbar::{arrow_in, arrow_names, cells, icons, read};
use grindwatch::imageops::load_png_rgba;
use grindwatch::pots::sig_hex;
use std::path::Path;

fn main() {
    // The client's icons are read in the background: ask once, then wait for them.
    for name in arrow_names() {
        let _ = grindwatch::itemicons::get(name);
    }
    for _ in 0..100 {
        if !grindwatch::itemicons::pending() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let have_icons = arrow_names().iter().any(|n| grindwatch::itemicons::get(n).is_some());
    println!("{} Pfeil-Icons bekannt, Icons des Clients {}", arrow_names().len(), if have_icons { "gelesen" } else { "nicht gefunden (kein Spielclient auf diesem PC?)" });
    for p in std::env::args().skip(1) {
        let f = load_png_rgba(Path::new(&p)).unwrap();
        let cells = cells(&f);
        println!("{p}: {} Zellen, {} mit Item", cells.len(), icons(&f, &cells).len());
        for c in &cells {
            print!("  ({}, {})", c.x, c.y);
        }
        println!();
        for s in read(&f, &cells) {
            let c = cells[s.index];
            let arrow = arrow_in(&f, c).unwrap_or("-");
            println!("  Zelle {:2} bei ({}, {}): Zahl {:5} Pfeil {:14} {}", s.index, c.x, c.y, s.count, arrow, sig_hex(&s.sig));
        }
    }
}
