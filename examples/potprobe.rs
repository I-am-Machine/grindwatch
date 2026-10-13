//! Lists what the potion tracking sees in full window captures: whether the inventory is open on
//! the potion tab, and every slot with its count and whether its icon looks like an SP or HP item:
//! `cargo run --release --example potprobe -- win0.png …`
use grindwatch::imageops::load_png_rgba;
use grindwatch::pots::{looks_like_hp, looks_like_sp, potion_tab, read_slots, sig_hex};
use std::path::Path;

fn main() {
    for p in std::env::args().skip(1) {
        let f = load_png_rgba(Path::new(&p)).unwrap();
        println!("{p}: tab {:?} weight {:?}", potion_tab(&f), grindwatch::inventory::read_weight(&f));
        for s in read_slots(&f) {
            let kind = if looks_like_sp(&s.sig) { "SP?" } else if looks_like_hp(&s.sig) { "HP?" } else { "" };
            println!("  slot {:2} count {:5} {:4} {}", s.index, s.count, kind, sig_hex(&s.sig));
        }
    }
}
