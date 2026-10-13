use grindwatch::imageops::load_png_rgba;
use grindwatch::rozero::read_bars;
fn main() {
    for w in 0..4 {
        let p = format!("{}/win{}/f_00030.png", std::env::args().nth(1).unwrap(), w);
        let img = load_png_rgba(std::path::Path::new(&p)).unwrap();
        let s = img.crop(0, 1416, 1920, 24);
        println!("win{} {:?}", w, read_bars(&s));
    }
}
