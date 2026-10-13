//! Finds the picked row of a store window picture and writes it as the OCR gets it.
//! `cargo run --release --example pickprobe -- store.png out.png`
use grindwatch::imageops::{load_png_rgba, save_png_rgba};
use grindwatch::market_ocr::{picked_band, picked_for_ocr};
use std::path::Path;

fn main() {
    let mut a = std::env::args().skip(1);
    let (src, out) = (a.next().expect("store.png"), a.next().expect("out.png"));
    let img = load_png_rgba(Path::new(&src)).unwrap();
    match picked_band(&img) {
        Some(b) => {
            println!("band {:?}", b);
            save_png_rgba(Path::new(&out), &picked_for_ocr(&img, b)).unwrap();
        }
        None => println!("no picked row"),
    }
}
