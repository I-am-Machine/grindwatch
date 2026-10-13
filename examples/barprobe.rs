//! Prints the monster HP bars found in PNG frames and the time per frame.
use grindwatch::imageops::load_png_rgba;
use grindwatch::mobbars::{find_bars, Pixels};

fn main() {
    for p in std::env::args().skip(1) {
        let img = load_png_rgba(std::path::Path::new(&p)).unwrap();
        let px = Pixels::packed(&img.data, img.w, img.h, false);
        let t = std::time::Instant::now();
        let mut bars = Vec::new();
        for _ in 0..20 {
            bars = find_bars(&px);
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
        println!("{} {}x{} {:.2} ms {:?}", p, img.w, img.h, ms, bars.iter().map(|b| (b.x, b.y, (b.fill * 100.0).round(), (b.fill_max * 100.0).round(), (b.score * 100.0).round())).collect::<Vec<_>>());
    }
}
