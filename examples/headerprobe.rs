//! Runs the header pipeline on full client frames with tesseract as OCR (Linux test aid).
//! Usage: headerprobe <frame.png>...
use grindwatch::imageops::{load_png_rgba, prepare_for_ocr_ex, save_png_gray, OCR_PAD};
use grindwatch::TextLine;
use std::collections::BTreeMap;

fn tesseract(img: &grindwatch::imageops::Gray) -> Vec<TextLine> {
    let p = std::env::temp_dir().join("headerprobe.png");
    save_png_gray(&p, img).unwrap();
    let out = std::process::Command::new("tesseract").arg(&p).arg("stdout").args(["--psm", "6", "-l", "eng", "tsv"]).output().unwrap();
    let mut lines: BTreeMap<(i64, i64, i64), (Vec<String>, f32, f32, f32, f32)> = BTreeMap::new();
    for row in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
        let f: Vec<&str> = row.split('\t').collect();
        if f.len() < 12 || f[0] != "5" || f[11].trim().is_empty() {
            continue;
        }
        let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
        let e = lines.entry((n(2) as i64, n(3) as i64, n(4) as i64)).or_insert((Vec::new(), f32::MAX, f32::MAX, f32::MIN, f32::MIN));
        e.0.push(f[11].trim().to_string());
        e.1 = e.1.min(n(6));
        e.2 = e.2.min(n(7));
        e.3 = e.3.max(n(6) + n(8));
        e.4 = e.4.max(n(7) + n(9));
    }
    lines.into_values().map(|(w, x0, y0, x1, y1)| TextLine { text: w.join(" "), x: x0, y: y0, w: x1 - x0, h: y1 - y0 }).collect()
}

fn main() {
    for path in std::env::args().skip(1) {
        let frame = load_png_rgba(std::path::Path::new(&path)).unwrap();
        let header = frame.crop(0, 0, 640, 48);
        let (g, f) = prepare_for_ocr_ex(&header, 3, true, 2600, Some(false));
        let s = f as f32;
        let lines: Vec<TextLine> = tesseract(&g)
            .into_iter()
            .map(|l| TextLine { x: l.x / s - OCR_PAD as f32, y: l.y / s - OCR_PAD as f32, w: l.w / s, h: l.h / s, ..l })
            .collect();
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        println!("{}: {:?} -> {:?}", path, texts, grindwatch::names::read_header(&header, &lines));
    }
}
