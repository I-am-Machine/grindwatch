//! Reads HP/SP from client frames (test aid).
fn main() {
    for path in std::env::args().skip(1) {
        let f = grindwatch::imageops::load_png_rgba(std::path::Path::new(&path)).unwrap();
        let (w, h) = grindwatch::vitals::AREA;
        println!("{} {:?}", path, grindwatch::vitals::read_vitals(&f.crop(0, 0, w, h)));
    }
}
