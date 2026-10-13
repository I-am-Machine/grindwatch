use grindwatch::imageops::load_png_rgba;
use grindwatch::rozero::read_bars;
fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let mut v: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with("_bar.png")).collect();
    v.sort();
    let (mut ok, mut n) = (0, 0);
    for p in v {
        n += 1;
        let img = load_png_rgba(&p).unwrap();
        match read_bars(&img) {
            Some(b) => { ok += 1; if !b.consistent { println!("INKONSISTENT {} {:?}", p.file_name().unwrap().to_string_lossy(), b); } }
            None => {}
        }
    }
    println!("lesbar: {} von {}", ok, n);
}
