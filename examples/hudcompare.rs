//! The line over the HP bar read as the engine reads it, with Windows OCR: from a header crop
//! (640x48) or a whole client picture (the line found by its "L"). Prints the read with OCR
//! (`names::read_header`, again on the glyphs only when it gives nothing) and, where the version
//! has it, the read from the pixels alone. Usage: hudcompare <picture.png>...
#[cfg(windows)]
fn main() {
    use grindwatch::imageops::{load_png_rgba, prepare_for_ocr_ex, OCR_PAD};
    use grindwatch::{names, Ocr, TextLine};
    let mut ocr = grindwatch::win::ocr::WinOcr::new("auto").unwrap();
    let mut read_lines = |img: &grindwatch::imageops::Rgba, dark: bool| -> Vec<TextLine> {
        let (g, f) = prepare_for_ocr_ex(img, 3, true, ocr.max_dim, Some(dark));
        let s = f.max(1) as f32;
        ocr.recognize_lines(&g).unwrap_or_default().into_iter().map(|l| TextLine { x: l.x / s - OCR_PAD as f32, y: l.y / s - OCR_PAD as f32, w: l.w / s, h: l.h / s, ..l }).collect()
    };
    for path in std::env::args().skip(1) {
        let Ok(img) = load_png_rgba(std::path::Path::new(&path)) else { continue };
        let crops: Vec<grindwatch::imageops::Rgba> = if img.w == 640 && img.h == 48 {
            vec![img.clone()]
        } else {
            names::level_anchors(&img).into_iter().map(|(lx, ly)| img.crop(lx as i32 - 48, ly as i32 - 7, 640, 48)).collect()
        };
        if crops.is_empty() {
            println!("{path}: keine Zeile");
        }
        for crop in crops {
            let lines = read_lines(&crop, false);
            let mut read = names::read_header(&crop, &lines);
            if read.is_none() {
                let clean = read_lines(&names::text_only(&crop), true);
                read = names::read_header(&crop, &clean);
            }
            let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
            println!("{path}: OCR {texts:?} -> {read:?}{}", exact(&crop));
        }
    }
}

#[cfg(windows)]
fn exact(_crop: &grindwatch::imageops::Rgba) -> String {
    format!(", aus den Pixeln {:?}", grindwatch::names::read_header_exact(_crop))
}

#[cfg(not(windows))]
fn main() {}
