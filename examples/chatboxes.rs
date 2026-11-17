// Lists the chat windows found in captured frames: `cargo run --release --example chatboxes -- a.png …`.
fn main() {
    for p in std::env::args().skip(1) {
        let img = grindwatch::imageops::load_png_rgba(std::path::Path::new(&p)).expect("png");
        let boxes = grindwatch::chatbox::find_chat_boxes(&img);
        let exp = |&(x, y, w, h): &(i32, i32, u32, u32)| grindwatch::chatbox::has_exp_lines(&img.crop(x, y, w, h));
        let desc: Vec<String> = boxes.iter().map(|b| format!("({},{},{},{}) exp={}", b.0, b.1, b.2, b.3, exp(b))).collect();
        // The window that shows EXP lines (the engine learns this by reading them, see `chatwins`).
        let battle = boxes.iter().find(|b| exp(b)).copied();
        // Battle logs under another window (`find_covered_logs`), unreadable.
        let covered = grindwatch::chatbox::find_covered_logs(&img, &boxes);
        println!("{p}: {}  battle={:?}  covered={:?}", desc.join("  "), battle, covered);
        // With an OCR output folder given (GRINDWATCH_CHAT_OCR), the battle log's OCR input.
        if let (Some((x, y, w, h)), Ok(dir)) = (battle, std::env::var("GRINDWATCH_CHAT_OCR")) {
            let (g, s) = grindwatch::chatbox::prepare_text(&img.crop(x, y, w, h), 3, 4000);
            let name = std::path::Path::new(&p).file_stem().unwrap().to_string_lossy().to_string();
            grindwatch::imageops::save_png_gray(&std::path::Path::new(&dir).join(format!("{name}_x{s}_h{h}.png")), &g).unwrap();
        }
    }
}
