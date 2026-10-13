//! Times the per-frame readers of a full scan on saved client frames (any size), cropped the way
//! the engine crops them.
use grindwatch::imageops::load_png_rgba;
use grindwatch::mobbars::{find_bars, ui_cover, Pixels};
use grindwatch::{chatbox, display, hud, inventory, portrait, rozero, vitals};
use std::time::Instant;

const RUNS: u32 = 20;

fn time<T>(label: &str, mut f: impl FnMut() -> T) {
    let t = Instant::now();
    for _ in 0..RUNS {
        std::hint::black_box(f());
    }
    println!("  {:<22} {:>8.2} ms", label, t.elapsed().as_secs_f64() * 1000.0 / RUNS as f64);
}

fn main() {
    for p in std::env::args().skip(1) {
        let f = load_png_rgba(std::path::Path::new(&p)).unwrap();
        println!("{} ({}x{})", p, f.w, f.h);
        time("rgba copy (convert)", || {
            let mut d = f.data.clone();
            for px in d.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
            d
        });
        time("display::inspect", || display::inspect(&f));
        time("is_loading_screen", || hud::is_loading_screen(&f));
        time("map_label_box", || hud::map_label_box(&f));
        time("autohunt_state", || hud::autohunt_state(&f));
        time("position_signature", || hud::position_signature(&f));
        time("find_chat_box", || chatbox::find_chat_box(&f));
        time("read_weight", || inventory::read_weight(&f));
        time("from_equip_window", || portrait::from_equip_window(&f));
        let strip = f.crop(0, f.h as i32 - rozero::STRIP_H as i32, f.w, rozero::STRIP_H);
        time("read_bars", || rozero::read_bars(&strip));
        let v = f.crop(0, 0, vitals::AREA.0.min(f.w), vitals::AREA.1.min(f.h));
        time("read_vitals", || vitals::read_vitals(&v));
        let (sw, sh) = (1280.min(f.w), 960.min(f.h));
        let scan = f.crop(((f.w - sw) / 2) as i32, ((f.h - sh) / 2) as i32, sw, sh);
        time("find_bars (kills)", || find_bars(&Pixels::packed(&scan.data, scan.w, scan.h, false)));
        time("ui_cover (kills)", || ui_cover(&Pixels::packed(&scan.data, scan.w, scan.h, false), scan.w as i32 / 2, scan.h as i32 / 2));
    }
}
