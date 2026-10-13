//! Finds the inventory weight line in client frames and reads it with tesseract (Linux test aid).
use grindwatch::imageops::{load_png_rgba, prepare_for_ocr_ex, save_png_gray};

fn main() {
    for path in std::env::args().skip(1) {
        let frame = load_png_rgba(std::path::Path::new(&path)).unwrap();
        let t = std::time::Instant::now();
        let found = grindwatch::inventory::weight_box(&frame);
        let ms = t.elapsed().as_millis();
        let text = found.map(|(x, y, w, h)| {
            let (g, _) = prepare_for_ocr_ex(&frame.crop(x, y, w, h), 4, true, 2600, Some(true));
            let p = std::env::temp_dir().join("weightprobe.png");
            save_png_gray(&p, &g).unwrap();
            let out = std::process::Command::new("tesseract").arg(&p).arg("stdout").args(["--psm", "7"]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        });
        println!("{} {:?} {}ms ocr={:?} pixel={:?}", path, found, ms, text, grindwatch::inventory::read_weight(&frame));
    }
}
