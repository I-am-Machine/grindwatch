//! Lists every chat message area found in full window captures and whether it shows EXP lines:
//! `cargo run --release --example chatprobe -- win0.png …`
use grindwatch::chatbox::{find_chat_boxes, has_exp_lines};
use grindwatch::imageops::load_png_rgba;
use std::path::Path;

fn main() {
    for p in std::env::args().skip(1) {
        let f = load_png_rgba(Path::new(&p)).unwrap();
        println!("{p}:");
        for b in find_chat_boxes(&f) {
            let area = f.crop(b.0, b.1, b.2, b.3);
            println!("  box {:?} exp {}", b, has_exp_lines(&area));
        }
    }
}
