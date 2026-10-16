//! Reads the "Basic Information" window from a full client picture with Windows OCR, as the
//! engine does (Windows only). Usage: basicprobe <frame.png>...
#[cfg(windows)]
fn main() {
    use grindwatch::basicinfo;
    use grindwatch::imageops::{load_png_rgba, prepare_for_ocr_ex, OCR_PAD};
    use grindwatch::{Ocr, TextLine};
    let mut ocr = grindwatch::win::ocr::WinOcr::new("auto").unwrap();
    for path in std::env::args().skip(1) {
        let frame = load_png_rgba(std::path::Path::new(&path)).unwrap();
        let (bw, bh) = basicinfo::SIZE;
        let wins = basicinfo::windows(&frame);
        println!("{}: {} Fenster mit Titelknopf {:?}", path, wins.len(), &wins[..wins.len().min(8)]);
        for at in wins.into_iter().take(6) {
            let crop = frame.crop(at.0, at.1, bw, bh);
            let (g, f) = prepare_for_ocr_ex(&basicinfo::ink(&crop), 3, true, ocr.max_dim, Some(true));
            let s = f.max(1) as f32;
            let lines: Vec<TextLine> = ocr
                .recognize_lines(&g)
                .unwrap()
                .into_iter()
                .map(|l| TextLine { x: l.x / s - OCR_PAD as f32, y: l.y / s - OCR_PAD as f32, w: l.w / s, h: l.h / s, ..l })
                .collect();
            println!("  bei {:?}:", at);
            for l in &lines {
                println!("    {:>5.0} {:>5.0} {:>4.0}x{:<3.0} {}", l.x, l.y, l.w, l.h, l.text);
            }
            let b = basicinfo::parse(&lines);
            println!("    -> {:?}", b);
            if let Some(b) = b {
                println!("    plausibel: {}, Balken: {:?}", grindwatch::names::plausible(&b.name), basicinfo::level_bars(&crop));
                println!("    Name aus den Pixeln: {:?}", basicinfo::pixel_name(&crop, b.short));
            }
        }
    }
}

#[cfg(not(windows))]
fn main() {}
