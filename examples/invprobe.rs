//! Prints where the inventory's Zeny label is in full window captures and saves a crop of the
//! window around it: `cargo run --release --example invprobe -- out_dir win0.png …`
use grindwatch::imageops::{load_png_rgba, save_png_rgba};
use grindwatch::inventory::{find_zeny_label, read_weight};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = Path::new(&args[0]);
    std::fs::create_dir_all(out).unwrap();
    for p in &args[1..] {
        let f = load_png_rgba(Path::new(p)).unwrap();
        match find_zeny_label(&f) {
            Some((x, y)) => {
                println!("{p}: zeny label at {x},{y} weight {:?}", read_weight(&f));
                let crop = f.crop(x as i32 - 330, y as i32 - 190, 420, 240);
                let name = Path::new(p).file_stem().unwrap().to_string_lossy().to_string();
                save_png_rgba(&out.join(format!("{name}_inv.png")), &crop).unwrap();
            }
            None => println!("{p}: no inventory"),
        }
    }
}
