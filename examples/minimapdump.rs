//! Writes the client's minimap pictures of the given map codes as PNG files, to look at them.
//! `cargo run --release --example minimapdump -- <out dir> prt_mk ztw_evt03 ...`
use grindwatch::itemicons::{self, Grf, MAP_DIR};

fn main() {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("Ausgabeordner"));
    let mut grf = Grf::open(&itemicons::grf_file().expect("kein data.grf")).expect("data.grf lesbar");
    for code in args {
        let mut file = MAP_DIR.to_vec();
        file.extend_from_slice(code.as_bytes());
        file.extend_from_slice(b".bmp");
        let Some(icon) = grf.read_file(&file).and_then(|b| itemicons::bmp_up_to(&b, 1024)) else {
            println!("{code}: kein Bild");
            continue;
        };
        let path = out.join(format!("{code}.png"));
        let png = grindwatch::imageops::png_bytes_rgba(icon.w, icon.h, &icon.rgba).expect("png");
        std::fs::write(&path, png).expect("schreiben");
        println!("{code}: {} x {} -> {}", icon.w, icon.h, path.display());
    }
}
