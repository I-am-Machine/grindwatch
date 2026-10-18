//! What `uiscale::detect` makes of full frames, with the best inner widths and their misfits,
//! and for a stretched one how long undoing it takes: whole with the shifts measured, whole
//! again with them kept, and the Basic Information corner. Usage: uiscaleprobe <frame.png>...
use grindwatch::imageops::load_png_rgba;
use grindwatch::uiscale;
use std::path::Path;

fn main() {
    for path in std::env::args().skip(1) {
        let Ok(img) = load_png_rgba(Path::new(&path)) else {
            println!("{path}: nicht lesbar");
            continue;
        };
        let t = std::time::Instant::now();
        let verdict = uiscale::detect(&img);
        let ms = t.elapsed().as_millis();
        let fits = uiscale::fits(&img, true, &uiscale::widths(img.w));
        let top: Vec<String> = fits.iter().take(5).map(|(n, m)| format!("{n}:{m:.2}")).collect();
        println!("{}: {verdict:?} ({ms} ms) beste Breiten {}", Path::new(&path).file_name().unwrap().to_string_lossy(), top.join(" "));
        if let uiscale::Verdict::Stretched { stretch, .. } = verdict {
            let capture = |x: u32, y: u32, w: u32, h: u32| Some(img.crop(x as i32, y as i32, w, h));
            let t = std::time::Instant::now();
            let Some((whole, shifts)) = stretch.grab(0, 0, stretch.inner.0, stretch.inner.1, None, capture) else {
                continue;
            };
            let measured = t.elapsed().as_millis();
            let corner = whole.crop(0, 0, 320, 200);
            let corner = grindwatch::basicinfo::undim(&corner).into_owned();
            println!(
                "  Charfenster im zurückgerechneten Bild: Name {:?}, Stufe {:?}, Werte {:?}, Zeile über der HP-Leiste {:?}",
                grindwatch::basicinfo::pixel_name(&corner, false).flatten(),
                grindwatch::basicinfo::pixel_level(&corner).flatten(),
                grindwatch::basicinfo::pixel_values(&corner).map(|v| (v.hp.map(|h| (h.cur, h.max)), v.sp.map(|s| (s.cur, s.max)), v.weight)),
                grindwatch::names::read_header_exact(&whole.crop(0, 0, 640, 48))
            );
            let t = std::time::Instant::now();
            let kept = stretch.grab(0, 0, stretch.inner.0, stretch.inner.1, Some(&shifts), capture);
            let reused = t.elapsed().as_millis();
            let t = std::time::Instant::now();
            let part = stretch.grab(0, 0, 300, 180, Some(&shifts), capture);
            println!(
                "  ganz zurückgerechnet {} x {}: {measured} ms mit Messen der Verschiebungen ({} Kacheln), {reused} ms mit gemerkten{}; Charfenster {:?} in {} ms",
                whole.w,
                whole.h,
                shifts.len(),
                if kept.is_some_and(|(k, _)| k.data == whole.data) { " (gleiches Bild)" } else { " (ANDERES Bild)" },
                part.map(|(i, _)| (i.w, i.h)),
                t.elapsed().as_millis()
            );
        }
    }
}
