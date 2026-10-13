// Lists the chat windows found in captured frames: `cargo run --release --example chatboxes -- a.png …`.
fn main() {
    for p in std::env::args().skip(1) {
        let img = grindwatch::imageops::load_png_rgba(std::path::Path::new(&p)).expect("png");
        let boxes = grindwatch::chatbox::find_chat_boxes(&img);
        let desc: Vec<String> = boxes
            .iter()
            .map(|&((x, y, w, h), extra)| format!("({x},{y},{w},{h}) extra={extra} exp={}", grindwatch::chatbox::has_exp_lines(&img.crop(x, y, w, h))))
            .collect();
        let battle = grindwatch::chatbox::find_battle_box(&img, None);
        println!("{p}: {}  battle={:?}", desc.join("  "), battle);
        // With an OCR output folder given (GRINDWATCH_CHAT_OCR), the battle log's OCR input.
        if let (Some((x, y, w, h)), Ok(dir)) = (battle, std::env::var("GRINDWATCH_CHAT_OCR")) {
            let (g, s) = grindwatch::chatbox::prepare_text(&img.crop(x, y, w, h), 3, 4000);
            let name = std::path::Path::new(&p).file_stem().unwrap().to_string_lossy().to_string();
            grindwatch::imageops::save_png_gray(&std::path::Path::new(&dir).join(format!("{name}_x{s}_h{h}.png")), &g).unwrap();
        }
    }
}
