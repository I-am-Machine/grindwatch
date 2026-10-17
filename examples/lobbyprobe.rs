//! Prints what the lobby detection sees in client frames, one line per frame (test aid):
//! `cargo run --release --example lobbyprobe -- frame.png ...`
use grindwatch::hud;
use grindwatch::imageops::load_png_rgba;
use grindwatch::lobby;
use grindwatch::rozero::{read_bars, STRIP_H};
use grindwatch::vitals;
use std::time::Instant;

fn main() {
    for path in std::env::args().skip(1) {
        let Ok(f) = load_png_rgba(std::path::Path::new(&path)) else {
            println!("{path}: not readable");
            continue;
        };
        let t = Instant::now();
        let out = lobby::out_of_game(&f);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let (vw, vh) = vitals::AREA;
        let v = vitals::read_vitals(&f.crop(0, 0, vw, vh));
        let bars = read_bars(&f.crop(0, f.h as i32 - STRIP_H as i32, f.w, STRIP_H)).is_some();
        let t = Instant::now();
        let bar = hud::loading_bar(&f);
        let bar_ms = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "{path}: out_of_game={out} ({ms:.1} ms) loading={} vitals={} bars={bars} map_box={} autohunt={:?} anywhere={:?} mean={:.0} loading_bar={:?} ({bar_ms:.1} ms)",
            hud::is_loading_screen(&f),
            v.0.is_some() || v.1.is_some(),
            hud::map_label_box(&f).is_some(),
            hud::find_autohunt_icon(&f).map(|t| (t.x, t.y)),
            hud::toggles_anywhere(&f).map(|t| (t.x, t.y, t.state)),
            lobby::mean_brightness(&f),
            bar,
        );
    }
}
