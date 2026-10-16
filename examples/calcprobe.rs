//! What the calculator gets read from a client picture, the way the engine reads it (Windows
//! only): the job level from the label of the EXP strip and the item names of an open equipment
//! window (Alt+Q). Usage: calcprobe <frame.png>...
#[cfg(windows)]
fn main() {
    use grindwatch::equip;
    use grindwatch::imageops::{load_png_rgba, prepare_for_ocr_ex, Rgba, OCR_PAD};
    use grindwatch::{Ocr, TextLine};
    let mut ocr = grindwatch::win::ocr::WinOcr::new("auto").unwrap();
    let mut lines_of = |img: &Rgba, dark: bool| -> Vec<TextLine> {
        let (g, f) = prepare_for_ocr_ex(img, 3, true, ocr.max_dim, Some(dark));
        let s = f.max(1) as f32;
        ocr.recognize_lines(&g)
            .unwrap_or_default()
            .into_iter()
            .map(|l| TextLine { x: l.x / s - OCR_PAD as f32, y: l.y / s - OCR_PAD as f32, w: l.w / s, h: l.h / s, ..l })
            .collect()
    };
    for path in std::env::args().skip(1) {
        let frame = load_png_rgba(std::path::Path::new(&path)).unwrap();
        println!("{} ({} x {})", path, frame.w, frame.h);
        let strip = grindwatch::rozero::STRIP_H;
        let lw = 190.min(frame.w);
        let label = frame.crop((frame.w - lw) as i32 / 2, frame.h as i32 - strip as i32, lw, strip);
        let ls = lines_of(&label, false);
        let text = ls.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
        println!("  EXP-Leiste (OCR): {:?} -> Job {:?}", text, equip::parse_job_level(&text));
        println!("  EXP-Leiste (Pixel): {:?}", equip::strip_levels(&frame));
        if let Some((bx, top)) = grindwatch::portrait::equip_panel(&frame) {
            let h = (equip::ROWS as f32 * equip::ROW_H).round() as u32;
            let left = frame.crop(bx as i32 + equip::LEFT_TEXT.0, top as i32, equip::LEFT_TEXT.1, h);
            let right = frame.crop(bx as i32 + equip::RIGHT_TEXT.0, top as i32, equip::RIGHT_TEXT.1, h);
            let (l, r) = (lines_of(&grindwatch::basicinfo::ink(&left), true), lines_of(&grindwatch::basicinfo::ink(&right), true));
            println!("  Ausrüstungsfenster bei {:?}, eigenes: {}, erster Reiter: {:?}", (bx, top), equip::own_window(&frame, bx, top), equip::normal_tab(&frame, bx, top));
            for it in equip::parse_window(&l, &r) {
                println!("    OCR   {:<12} {}", it.slot.label(), it.shown());
            }
            match equip::pixel_window(&frame, bx, top) {
                Some(items) => {
                    for it in items {
                        println!("    Pixel {:<12} {}", it.slot.label(), it.shown());
                    }
                }
                None => println!("    Pixel: nicht lesbar"),
            }
        }
    }
}

#[cfg(not(windows))]
fn main() {}
