use grindwatch::bar;
use grindwatch::config::{AppConfig, Region};
use grindwatch::imageops::load_png_rgba;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let shot = load_png_rgba(std::path::Path::new(&a[1])).unwrap();
    let mut cfg = AppConfig::default();
    let c = &mut cfg.characters[0];
    c.level = 85;
    c.chat = Some(Region { x: 12, y: 540, w: 430, h: 152 });
    c.bar = Some(Region { x: 1060, y: 30, w: 180, h: 6 });
    c.bar_calib = Some(bar::calibrate(&shot.crop(1060, 30, 180, 6)).unwrap());
    cfg.autostart = false;
    cfg.start_menu = false;
    cfg.save(std::path::Path::new(&a[2])).unwrap();
}
