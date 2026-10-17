//! The character names the tracker reads from saved pictures without OCR: the line over the HP
//! bar ("Lv.52 Name", `names::read_header_exact`) and the Basic Information window
//! (`basicinfo::pixel_name`, its level `basicinfo::pixel_level`, its class
//! `basicinfo::pixel_class`, its HP, SP and weight `basicinfo::pixel_values`; the OCR lines in the `.txt` beside a picture of the debug folder,
//! "x y wxh text" after a first line of notes, tell the full window from the short one, and
//! without them both are tried). Usage: nameprobe <picture.png>...
use grindwatch::imageops::load_png_rgba;
use grindwatch::{basicinfo, names, TextLine};
use std::path::Path;

/// The OCR lines the engine saved with a picture (`debug/name_*.txt`, `debug/werte_*.txt`).
fn ocr_lines(txt: &Path) -> Vec<TextLine> {
    let text = std::fs::read_to_string(txt).unwrap_or_default();
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let (x, y, wh) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?);
            let (w, h) = wh.split_once('x')?;
            let text = parts.collect::<Vec<_>>().join(" ");
            Some(TextLine { text, x, y, w: w.parse().ok()?, h: h.parse().ok()? })
        })
        .collect()
}

fn main() {
    for path in std::env::args().skip(1) {
        let Ok(img) = load_png_rgba(Path::new(&path)) else {
            println!("{path}: nicht lesbar");
            continue;
        };
        let line = names::read_header_exact(&img);
        // As the engine reads the window: without the fade around a teleport.
        let img = basicinfo::undim(&img).into_owned();
        let lines = ocr_lines(&Path::new(&path).with_extension("txt"));
        let ocr = basicinfo::parse(&lines);
        let window = match &ocr {
            Some(b) => format!("OCR {:?} Stufe {:?} ({}), Pixel {:?} Stufe {:?} Klasse {:?}", b.name, b.level, if b.short { "klein" } else { "groß" }, basicinfo::pixel_name(&img, b.short), basicinfo::pixel_level(&img), basicinfo::pixel_class(&img, b.short)),
            None => format!("Pixel groß {:?} Klasse {:?}, klein {:?} Klasse {:?}", basicinfo::pixel_name(&img, false), basicinfo::pixel_class(&img, false), basicinfo::pixel_name(&img, true), basicinfo::pixel_class(&img, true)),
        };
        let values = match basicinfo::pixel_values(&img) {
            Some(v) => format!("HP {:?}, SP {:?}, Gewicht {:?}, Leiste darüber {}", v.hp, v.sp, v.weight, v.bar_over),
            None => "kein Titel".to_string(),
        };
        println!("{path}: Zeile {line:?}, Fenster {window}, Werte aus den Pixeln: {values}");
    }
}
