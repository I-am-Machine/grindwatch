//! The names of a store's rows as the tracker reads them from the pixels beside each price
//! (`market_ocr::pixel_name_lines`), one line per price the pixels show: file, price, the cell top
//! of the name's first line from the price's top (0 one line, -6 two lines), its lines as drawn,
//! "..." for a name cut short, which characters are the maker's blue, and the stack count over the
//! icon (`market_ocr::icon_count`). An empty name where the pixels do not give it exactly (a
//! tooltip or the cursor over it, a window seen through, no store's row at all).
//! `cargo run --release --example rownames -- debug/markt-test/*_panel.png`
use grindwatch::imageops::load_png_rgba;
use grindwatch::market_ocr::{icon_count, panel_for_ocr, picked_band, pixel_name_lines, price_cells};
use std::path::Path;

fn main() {
    for path in std::env::args().skip(1) {
        let Ok(crop) = load_png_rgba(Path::new(&path)) else { continue };
        let prices = price_cells(&panel_for_ocr(&crop, picked_band(&crop)));
        let stem = Path::new(&path).file_name().unwrap().to_string_lossy().to_string();
        for c in &prices {
            let name = pixel_name_lines(&crop, c).map(|n| {
                let blue = n.blue.iter().flatten().any(|&b| b).then(|| format!(" blue={:?}", n.blue.iter().map(|m| m.iter().map(|&b| if b { '1' } else { '0' }).collect::<String>()).collect::<Vec<_>>()));
                format!("{} {:?}{}{}", n.top - c.rect.y as i32, n.lines, if n.cut { " ..." } else { "" }, blue.unwrap_or_default())
            });
            let count = icon_count(&crop, c).map(|n| n.to_string()).unwrap_or_default();
            println!("{stem}\t{}\t{}\t{count}", c.value, name.unwrap_or_default());
        }
    }
}
