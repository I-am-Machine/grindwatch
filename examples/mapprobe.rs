//! The map of a game picture without its name box: where the minimap is (`minimap::find`), the
//! learnt minimaps (`minimaps.json`, `minimap::MapBook`) and the client's own minimap pictures
//! (`maptex`, from `minimap-bilder.json` or the player's `data.grf`), with the best pictures and
//! how close each comes. One line per picture.
//! `cargo run --release --example mapprobe -- frame.png ...`
use grindwatch::imageops::load_png_rgba;
use grindwatch::maptex;
use grindwatch::minimap::{self, MapBook};

fn main() {
    let bank = maptex::read_bank();
    let book: MapBook = std::fs::read_to_string(grindwatch::config::data_dir().join("minimaps.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    eprintln!("{} client pictures, {} learnt minimaps", bank.as_ref().map_or(0, |b| b.pictures.len()), book.maps.len());
    for path in std::env::args().skip(1) {
        let Ok(frame) = load_png_rgba(std::path::Path::new(&path)) else {
            println!("{path}: not readable");
            continue;
        };
        let name = std::path::Path::new(&path).file_name().unwrap().to_string_lossy().into_owned();
        let label = grindwatch::hud::map_label_box(&frame);
        let fixed = frame.w.checked_sub(142).map(|x| grindwatch::hud::read_map_label(&frame.crop(x as i32, 162, 136, 19)));
        println!("{name}: fixed place {fixed:?}");
        let coords = minimap::coordinates(&frame);
        let Some(at) = minimap::find(&frame).or(coords.map(|(at, _)| at)) else {
            println!("{name}: no minimap, label {label:?}");
            continue;
        };
        let text = label.map(|(x, y, w, h)| grindwatch::hud::read_map_label(&frame.crop(x, y, w, h)));
        println!("{name}: found {:?} coords {coords:?} label {label:?} text {text:?}", minimap::find(&frame));
        let learnt = minimap::print(&frame, at).and_then(|p| book.lookup(&p).map(str::to_string));
        let (named, top) = match (&bank, maptex::cells(&frame, at)) {
            (Some(b), Some(live)) => {
                let top: Vec<String> = b
                    .ranked(&live)
                    .iter()
                    .take(4)
                    .map(|(s, i)| format!("{}({})={:.3}", b.pictures[*i].code, b.pictures[*i].map.as_deref().unwrap_or("-"), s))
                    .collect();
                (b.name(&live).map(str::to_string), top.join(" "))
            }
            _ => (None, String::new()),
        };
        println!("{name}: minimap at {at:?}, learnt {learnt:?}, pictures {named:?} [{top}]");
        // Which field, where several share the name the box shows (or the minimap names).
        let shown = fixed.flatten().and_then(|t| grindwatch::mapnames::canonical(&t)).or(named);
        if let (Some(b), Some(live), Some(map)) = (&bank, maptex::cells(&frame, at), shown) {
            println!("{name}: field of {map}: {:?}", b.field(&live, &map));
        }
    }
}
