//! Lists what the potion tracking sees in full window captures: whether the inventory is open on
//! the potion tab, and every slot with its count, whether its icon looks like an SP or HP item, the
//! known item it is (name, kind, weight of one piece) and the converter it shows. The classic
//! inventory (tabs at the left, no Zeny line) is read too:
//! `cargo run --release --example potprobe -- win0.png …`
use grindwatch::imageops::load_png_rgba;
use grindwatch::pots::{classic_inventory, classic_potion_tab, converter, known_kind, known_name, looks_like_hp, looks_like_sp, piece_weight, potion_tab, read_grid, read_slots, sig_hex, CLASSIC_FIRST, CLASSIC_ROWS};
use std::path::Path;

fn main() {
    for p in std::env::args().skip(1) {
        let f = load_png_rgba(Path::new(&p)).unwrap();
        println!("{p}: tab {:?} weight {:?}", potion_tab(&f), grindwatch::inventory::read_weight(&f));
        let mut slots = read_slots(&f);
        for at in grindwatch::basicinfo::windows(&f).into_iter().filter(|&at| classic_inventory(&f, at)) {
            println!("  classic inventory at {at:?}, potion tab {}", classic_potion_tab(&f, at));
            slots.extend(read_grid(&f, (at.0 + CLASSIC_FIRST.0, at.1 + CLASSIC_FIRST.1), CLASSIC_ROWS));
        }
        for s in slots {
            let kind = if looks_like_sp(&s.sig) { "SP?" } else if looks_like_hp(&s.sig) { "HP?" } else { "" };
            let known = match (known_name(&s.sig), known_kind(&s.sig), converter(&s.sig)) {
                (Some(n), Some(k), _) => format!("{n} {k:?}"),
                (_, _, Some(e)) => e.name().to_string(),
                _ => String::new(),
            };
            let piece = piece_weight(&s.sig).map_or(String::new(), |w| format!("je {w}"));
            println!("  slot {:2} count {:5} {:4} {} {} {}", s.index, s.count, kind, sig_hex(&s.sig), known, piece);
        }
    }
}
