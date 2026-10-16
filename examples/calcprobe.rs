//! What the calculator gets read from a client picture, the way the engine reads it (Windows
//! only): the job level from the label of the EXP strip, the stats of an open status window
//! (Alt+A) and the item names of an open equipment window (Alt+Q). Usage: calcprobe <frame.png>...
//! (CALCPROBE_FIND=1 also looks for words of the status window in the window font.)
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
        let t = std::time::Instant::now();
        let status = equip::pixel_status(&frame);
        println!("  Statusfenster: {:?} ({:.1} ms)", status.map(|s| s.stats), t.elapsed().as_secs_f64() * 1000.0);
        let t = std::time::Instant::now();
        let own = equip::find_own_window(&frame);
        println!("  Ausrüstungsfenster am Titel: {:?}, Reiter {:?} ({:.1} ms)", own, own.and_then(|(bx, top)| equip::open_tab(&frame, bx, top)), t.elapsed().as_secs_f64() * 1000.0);
        if let Some((bx, top)) = own.filter(|&(bx, top)| equip::open_tab(&frame, bx, top) == Some(1)) {
            for it in equip::pixel_special(&frame, bx, top).unwrap_or_default() {
                println!("    Kostüm/Schatten {:<18} {}", it.slot.label(), it.shown());
            }
        }
        if std::env::var_os("CALCPROBE_FIND").is_some() {
            let dark = |p: [u8; 4]| p[0] < 70 && p[1] < 70 && p[2] < 70;
            let light = |p: [u8; 4]| p[0] > 200 && p[1] > 200 && p[2] > 200;
            for text in ["Str", "STR", "Agi", "AGI", "Status", "Luk", "LUK", "Atk", "ATK", "Matk", "MATK", "Def", "DEF", "Hit", "HIT", "Flee", "FLEE", "Aspd", "ASPD", "Crit", "CRIT"] {
                for (kind, ink) in [("dunkel", &dark as &dyn Fn([u8; 4]) -> bool), ("hell", &light)] {
                    if let Some(at) = grindwatch::uifont::find(&frame, text, (0, frame.w as i32), (0, frame.h as i32 - 14), ink) {
                        println!("  {text:?} {kind} bei {at:?}");
                    }
                }
            }
        }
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
