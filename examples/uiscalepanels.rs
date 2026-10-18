//! The market reading's test pictures as a client with the game's UI scaling on would give them
//! to the readers: each picture next to `X_panel.txt` (or in the test data's `market` folder)
//! stretched as the game does it to `percent` % (`uiscale::as_the_game`) and undone again
//! (`uiscale::Stretch::undo`), saved with its lines into `out_dir`. `examples/panelparse` on both
//! folders must print the same. Usage: uiscalepanels <percent> <out_dir> <X_panel.txt>...
use grindwatch::imageops::{load_png_rgba, save_png_rgba};
use grindwatch::uiscale::{self, Stretch};
use std::path::{Path, PathBuf};

fn main() {
    let mut args = std::env::args().skip(1);
    let percent: u32 = args.next().and_then(|a| a.parse().ok()).expect("Prozent, etwa 117");
    let out = PathBuf::from(args.next().expect("Zielordner"));
    std::fs::create_dir_all(&out).unwrap();
    let (mut done, mut missing) = (0, 0);
    for path in args {
        let txt = Path::new(&path);
        let png = txt.with_extension("png");
        let name = png.file_name().unwrap().to_owned();
        let found = [Some(png.clone()), grindwatch::testdata::dir().map(|d| d.join("market").join(&name))].into_iter().flatten().find(|p| p.is_file());
        let Some(img) = found.and_then(|p| load_png_rgba(&p).ok()) else {
            missing += 1;
            continue;
        };
        let (w, h) = (img.w * percent / 100, img.h * percent / 100);
        let big = uiscale::as_the_game(&img, w, h, 0..0, 0.0);
        let s = Stretch { inner: (img.w, img.h), outer: (w, h), steps: (32, 32) };
        let Some((back, _)) = s.grab(0, 0, img.w, img.h, None, |x, y, cw, ch| Some(big.crop(x as i32, y as i32, cw, ch))) else {
            continue;
        };
        save_png_rgba(&out.join(&name), &back).unwrap();
        std::fs::copy(txt, out.join(txt.file_name().unwrap())).unwrap();
        done += 1;
    }
    eprintln!("{done} Bilder zurückgerechnet, {missing} ohne Bild");
}
