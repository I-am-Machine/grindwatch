use grindwatch::autodetect::{find_bars, find_chat, find_info, ocr_screen};
#[allow(unused_imports)]
use grindwatch::autodetect::refine_chat;
use grindwatch::imageops::{load_png_rgba, save_png_gray, Gray};
use grindwatch::parser::{ExpParser, ParserConfig};
use grindwatch::{Ocr, TextLine};
use std::collections::BTreeMap;

struct Tess;
impl Ocr for Tess {
    fn recognize_lines(&mut self, img: &Gray) -> Result<Vec<TextLine>, String> {
        let p = std::env::temp_dir().join("grindwatch_autoscan.png");
        save_png_gray(&p, img)?;
        let psm = if img.h > 500 { "11" } else { "6" };
        let out = std::process::Command::new("tesseract").arg(&p).arg("stdout").args(["--psm", psm, "-l", "eng", "tsv"]).output().map_err(|e| e.to_string())?;
        let txt = String::from_utf8_lossy(&out.stdout);
        let mut lines: BTreeMap<(i64, i64, i64), (Vec<String>, f32, f32, f32, f32)> = BTreeMap::new();
        for row in txt.lines().skip(1) {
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
        Ok(lines.into_values().map(|(w, x0, y0, x1, y1)| TextLine { text: w.join(" "), x: x0, y: y0, w: x1 - x0, h: y1 - y0 }).collect())
    }
}

fn main() {
    let img = load_png_rgba(std::path::Path::new(&std::env::args().nth(1).unwrap())).unwrap();
    let t = std::time::Instant::now();
    let lines = ocr_screen(&img, &mut Tess, 2600).unwrap();
    println!("OCR {} Zeilen in {:?}", lines.len(), t.elapsed());
    for l in &lines {
        println!("  ({:4.0},{:4.0} {:3.0}x{:2.0}) {}", l.x, l.y, l.w, l.h, l.text);
    }
    let p = ExpParser::new(&ParserConfig::default()).unwrap();
    let coarse = find_chat(&lines, &p, &[], img.w, img.h);
    println!("Chat grob: {:?}", coarse);
    let chat = coarse.and_then(|c| grindwatch::autodetect::refine_chat(&img, c, &mut Tess, &p, 2600)).or(coarse);
    println!("Chat fein: {:?}", chat);
    let info = find_info(&lines, chat.as_ref());
    println!("Info: {:?}", info);
    let bars = find_bars(&img, &chat.into_iter().collect::<Vec<_>>(), 16, info.level.as_ref().map(|l| &l.1));
    for b in &bars {
        println!("Balken {:?} f={:.3} fill={:?}", b.region, b.fraction, b.calib.fill);
    }
}
