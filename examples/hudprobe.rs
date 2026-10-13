//! Runs the HUD readers on screenshots and prints one JSON line per frame:
//! `cargo run --release --example hudprobe -- <out_dir> win0.png win1.png ...`
//! The OCR input of each map box is saved as `<out_dir>/<name>_label.png` and
//! read with tesseract (if installed).
use grindwatch::hud::{clean_map_name, find_autohunt_icon, is_loading_screen, map_label_box};
use grindwatch::imageops::{load_png_rgba, prepare_for_ocr, save_png_gray};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

fn tesseract(img: &Path) -> Option<String> {
    let out = Command::new("tesseract")
        .arg(img)
        .arg("stdout")
        .args(["--psm", "7", "-l", "eng"])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out_dir = args.next().expect("usage: hudprobe <out_dir> <frame.png>...");
    std::fs::create_dir_all(&out_dir).unwrap();
    for path in args {
        let frame = load_png_rgba(Path::new(&path)).unwrap();
        let t = Instant::now();
        let label = map_label_box(&frame);
        let icon = find_autohunt_icon(&frame);
        let loading = is_loading_screen(&frame);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let ocr = label.and_then(|(x, y, w, h)| {
            let stem = Path::new(&path).file_stem()?.to_string_lossy().into_owned();
            let file = Path::new(&out_dir).join(format!("{stem}_label.png"));
            save_png_gray(&file, &prepare_for_ocr(&frame.crop(x, y, w, h), 3, true, 2600)).ok()?;
            tesseract(&file)
        });
        let line = serde_json::json!({
            "file": path,
            "label": label,
            "ocr": ocr,
            "map": ocr.as_deref().and_then(clean_map_name),
            "icon": icon.map(|i| [i.x, i.y, i.size]),
            "autohunt": icon.map(|i| format!("{:?}", i.state)),
            "loading": loading,
            "ms": (ms * 10.0).round() / 10.0,
        });
        println!("{line}");
    }
}
