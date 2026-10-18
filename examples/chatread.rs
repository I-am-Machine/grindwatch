//! Reads every chat window of full client pictures with Windows OCR, as the engine does, and
//! shows what each line counts as (EXP, pickup): `chatread <frame.png>... [x,y,w,h]` (Windows
//! only). A rectangle reads that message area instead of the windows found.
#[cfg(windows)]
fn main() {
    use grindwatch::chatbox::{find_chat_boxes, prepare_mask, read_part_n, slot_lines, text_mask, READ_SLOTS, READ_W};
    use grindwatch::imageops::load_png_rgba;
    use grindwatch::Ocr;
    grindwatch::win::ocr::init_thread();
    let mut ocr = grindwatch::win::ocr::WinOcr::new("auto").unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rect = args.iter().find_map(|a| {
        let v: Vec<i32> = a.split(',').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
        (v.len() == 4).then(|| (v[0], v[1], v[2] as u32, v[3] as u32))
    });
    for path in args.iter().filter(|a| a.ends_with(".png")) {
        let frame = load_png_rgba(std::path::Path::new(path)).unwrap();
        let boxes = rect.map_or_else(|| find_chat_boxes(&frame), |r| vec![r]);
        println!("{path}: {} Chatfenster {:?}", boxes.len(), boxes);
        for (x, y, w, h) in boxes {
            let area = frame.crop(x, y, w, h);
            let part = read_part_n(&area, READ_SLOTS, READ_W);
            for scale in grindwatch::chatwins::SCALES {
                let (g, s) = prepare_mask(text_mask(&part), scale, ocr.max_dim);
                let lines = slot_lines(&ocr.recognize_lines(&g).unwrap(), s, part.h);
                println!("  ({x},{y},{w},{h}) mal {scale}:");
                for l in &lines {
                    let item = grindwatch::loot::parse_pickup(l).map_or(String::new(), |p| format!("   -> Item {p:?}"));
                    println!("    {l}{item}");
                }
            }
        }
    }
}

#[cfg(not(windows))]
fn main() {}
