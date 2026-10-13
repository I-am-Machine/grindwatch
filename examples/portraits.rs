//! Contact sheet of the portraits found in full window captures, for visual review:
//! `cargo run --release --example portraits -- out/portraits.png win0.png win1.png …`
//!
//! Each tile shows the portrait (2×) on the app's surface colour. The label gives the
//! capture's index and the source: `E` equipment window, `W` world shot with its score,
//! `X` rejected world shot (dimmed), `-` nothing found.

use grindwatch::imageops::{load_png_rgba, save_png_rgba, Rgba};
use grindwatch::portrait::{from_equip_window, world_portrait, MIN_WORLD_SCORE, SIZE};
use std::path::Path;

const SURFACE: [u8; 3] = [0x23, 0x26, 0x42];
const COLS: u32 = 5;
const PAD: u32 = 12;
const LABEL_H: u32 = 32;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (out, frames) = args.split_first().ok_or("usage: portraits <out.png> <frame.png>...")?;
    let tile = 2 * SIZE;
    let rows = (frames.len() as u32).div_ceil(COLS);
    let (w, h) = (COLS * (tile + PAD) + PAD, rows * (tile + LABEL_H + PAD) + PAD);
    let mut sheet = Rgba::new(w, h);
    fill(&mut sheet, 0, 0, w, h, [14, 15, 26]);
    for (i, path) in frames.iter().enumerate() {
        let frame = load_png_rgba(Path::new(path))?;
        let (portrait, label, color, dim) = if let Some(p) = from_equip_window(&frame) {
            (Some(p), format!("{i} E"), [90, 220, 120], false)
        } else if let Some((p, s)) = world_portrait(&frame) {
            let ok = s >= MIN_WORLD_SCORE;
            let tag = if ok { 'W' } else { 'X' };
            (Some(p), format!("{i} {tag} {s:.2}"), if ok { [240, 190, 80] } else { [230, 80, 80] }, !ok)
        } else {
            (None, format!("{i} -"), [150, 150, 150], false)
        };
        println!("{path}: {label}");
        let (tx, ty) = (PAD + (i as u32 % COLS) * (tile + PAD), PAD + (i as u32 / COLS) * (tile + LABEL_H + PAD));
        fill(&mut sheet, tx, ty, tile, tile, SURFACE);
        if let Some(p) = portrait {
            blit_2x(&mut sheet, &p, tx, ty, if dim { 0.35 } else { 1.0 });
        }
        text(&mut sheet, &label, tx, ty + tile + 6, color);
    }
    std::fs::create_dir_all(Path::new(out).parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
    save_png_rgba(Path::new(out), &sheet)
}

fn put(img: &mut Rgba, x: u32, y: u32, c: [u8; 3]) {
    let i = ((y * img.w + x) * 4) as usize;
    img.data[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
}

fn fill(img: &mut Rgba, x0: u32, y0: u32, w: u32, h: u32, c: [u8; 3]) {
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            put(img, x, y, c);
        }
    }
}

/// Alpha-blends `p` scaled 2× (nearest) onto the sheet.
fn blit_2x(sheet: &mut Rgba, p: &Rgba, x0: u32, y0: u32, gain: f32) {
    for y in 0..p.h * 2 {
        for x in 0..p.w * 2 {
            let s = p.px(x / 2, y / 2);
            let d = sheet.px(x0 + x, y0 + y);
            let a = s[3] as f32 / 255.0;
            let mix = |c: usize| (s[c] as f32 * gain * a + d[c] as f32 * (1.0 - a)).round() as u8;
            put(sheet, x0 + x, y0 + y, [mix(0), mix(1), mix(2)]);
        }
    }
}

/// 3×5 bitmap glyphs (rows top to bottom, 3 bits each) for the labels.
fn glyph(c: char) -> [u8; 5] {
    match c {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 1, 1],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        '.' => [0, 0, 0, 0, 2],
        '-' => [0, 0, 7, 0, 0],
        'E' => [7, 4, 7, 4, 7],
        'W' => [5, 5, 5, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        _ => [0; 5],
    }
}

fn text(img: &mut Rgba, s: &str, x0: u32, y0: u32, c: [u8; 3]) {
    const SCALE: u32 = 4;
    for (k, ch) in s.chars().enumerate() {
        for (row, bits) in glyph(ch).iter().enumerate() {
            for col in 0..3 {
                if bits & (4 >> col) != 0 {
                    let (x, y) = (x0 + (k as u32 * 4 + col) * SCALE, y0 + row as u32 * SCALE);
                    fill(img, x, y, SCALE, SCALE, c);
                }
            }
        }
    }
}
