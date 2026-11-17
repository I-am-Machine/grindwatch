use std::io::BufWriter;
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Gray {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Rgba {
    pub fn new(w: u32, h: u32) -> Self {
        Self { w, h, data: vec![0; (w * h * 4) as usize] }
    }

    pub fn px(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.w + x) * 4) as usize;
        [self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]]
    }

    pub fn crop(&self, x: i32, y: i32, w: u32, h: u32) -> Rgba {
        let mut out = Rgba::new(w, h);
        for yy in 0..h {
            for xx in 0..w {
                let sx = x + xx as i32;
                let sy = y + yy as i32;
                if sx >= 0 && sy >= 0 && (sx as u32) < self.w && (sy as u32) < self.h {
                    let si = ((sy as u32 * self.w + sx as u32) * 4) as usize;
                    let di = ((yy * w + xx) * 4) as usize;
                    out.data[di..di + 4].copy_from_slice(&self.data[si..si + 4]);
                }
            }
        }
        out
    }

    pub fn fingerprint(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for (i, b) in self.data.iter().enumerate() {
            if i % 4 == 3 {
                continue;
            }
            h ^= (*b >> 3) as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }
}

fn percentile(hist: &[u32; 256], total: u32, p: f64) -> u8 {
    let target = (total as f64 * p).round() as u32;
    let mut acc = 0u32;
    for (i, c) in hist.iter().enumerate() {
        acc += c;
        if acc >= target {
            return i as u8;
        }
    }
    255
}

pub fn prepare_for_ocr(img: &Rgba, scale: u32, invert: bool, max_dim: u32) -> Gray {
    prepare_for_ocr_ex(img, scale, invert, max_dim, None).0
}

pub fn prepare_for_ocr_ex(img: &Rgba, scale: u32, invert: bool, max_dim: u32, dark_text: Option<bool>) -> (Gray, u32) {
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 {
        return (Gray::default(), 1);
    }
    let mut v = vec![0u8; (w * h) as usize];
    let mut hist = [0u32; 256];
    for i in 0..(w * h) as usize {
        let p = &img.data[i * 4..i * 4 + 3];
        let m = p[0].max(p[1]).max(p[2]);
        v[i] = m;
        hist[m as usize] += 1;
    }
    if dark_text.unwrap_or_else(|| percentile(&hist, w * h, 0.5) > 150) {
        hist = [0u32; 256];
        for i in 0..(w * h) as usize {
            let p = &img.data[i * 4..i * 4 + 3];
            let m = 255 - p[0].min(p[1]).min(p[2]);
            v[i] = m;
            hist[m as usize] += 1;
        }
    }
    let lo = percentile(&hist, w * h, 0.40) as f32;
    let hi = (percentile(&hist, w * h, 0.995) as f32).max(lo + 40.0);
    for px in v.iter_mut() {
        let t = ((*px as f32 - lo) / (hi - lo)).clamp(0.0, 1.0);
        let t = if invert { 1.0 - t } else { t };
        *px = (t * 255.0).round() as u8;
    }
    scale_and_pad(Gray { w, h, data: v }, scale, max_dim, if invert { 255 } else { 0 })
}

/// Border added around OCR input, in source pixels (multiplied by the upscale factor).
pub const OCR_PAD: u32 = 8;

/// Upscales by the largest factor `<= scale` that keeps both sides within `max_dim` and adds an
/// `OCR_PAD * factor` px border of `fill`. Returns the image and the factor used.
pub fn scale_and_pad(g: Gray, scale: u32, max_dim: u32, fill: u8) -> (Gray, u32) {
    let mut s = scale.max(1);
    while s > 1 && (g.w * s > max_dim || g.h * s > max_dim) {
        s -= 1;
    }
    let up = if s == 1 { g } else { upscale_bilinear(&g, s) };
    (pad(&up, OCR_PAD * s, fill), s)
}

fn pad(g: &Gray, p: u32, fill: u8) -> Gray {
    let (w, h) = (g.w + 2 * p, g.h + 2 * p);
    let mut data = vec![fill; (w * h) as usize];
    for y in 0..g.h {
        let src = &g.data[(y * g.w) as usize..((y + 1) * g.w) as usize];
        let off = ((y + p) * w + p) as usize;
        data[off..off + g.w as usize].copy_from_slice(src);
    }
    Gray { w, h, data }
}

pub fn upscale_bilinear(g: &Gray, s: u32) -> Gray {
    let (w, h) = (g.w * s, g.h * s);
    let mut data = vec![0u8; (w * h) as usize];
    let sf = s as f32;
    for y in 0..h {
        let fy = ((y as f32 + 0.5) / sf - 0.5).clamp(0.0, (g.h - 1) as f32);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(g.h - 1);
        let ty = fy - y0 as f32;
        for x in 0..w {
            let fx = ((x as f32 + 0.5) / sf - 0.5).clamp(0.0, (g.w - 1) as f32);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(g.w - 1);
            let tx = fx - x0 as f32;
            let p = |xx: u32, yy: u32| g.data[(yy * g.w + xx) as usize] as f32;
            let top = p(x0, y0) * (1.0 - tx) + p(x1, y0) * tx;
            let bot = p(x0, y1) * (1.0 - tx) + p(x1, y1) * tx;
            data[(y * w + x) as usize] = (top * (1.0 - ty) + bot * ty).round() as u8;
        }
    }
    Gray { w, h, data }
}

pub fn save_png_rgba(path: &Path, img: &Rgba) -> Result<(), String> {
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(BufWriter::new(f), img.w, img.h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(&img.data).map_err(|e| e.to_string())
}

/// PNG file contents of an RGBA picture.
pub fn png_bytes_rgba(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().map_err(|e| e.to_string())?;
        wr.write_image_data(rgba).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// PNG file contents of an RGBA picture without its alpha channel when every pixel is opaque (a
/// game picture always is): the same pixels when read back (`load_png_rgba_bytes`), some 15 %
/// fewer bytes. A picture with any see-through pixel keeps its alpha.
pub fn png_bytes_opaque(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    if rgba.len() != w as usize * h as usize * 4 || rgba.chunks_exact(4).any(|p| p[3] != 255) {
        return png_bytes_rgba(w, h, rgba);
    }
    let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().map_err(|e| e.to_string())?;
        wr.write_image_data(&rgb).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

pub fn save_png_gray(path: &Path, img: &Gray) -> Result<(), String> {
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(BufWriter::new(f), img.w, img.h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(&img.data).map_err(|e| e.to_string())
}

pub fn load_png_rgba(path: &Path) -> Result<Rgba, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    load_png_rgba_bytes(&bytes)
}

pub fn load_png_rgba_bytes(bytes: &[u8]) -> Result<Rgba, String> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut rd = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; rd.output_buffer_size().ok_or("PNG zu groß")?];
    let info = rd.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let (w, h) = (info.width, info.height);
    let src = &buf[..info.buffer_size()];
    let mut out = Rgba::new(w, h);
    match info.color_type {
        png::ColorType::Rgba => out.data.copy_from_slice(src),
        png::ColorType::Rgb => {
            for i in 0..(w * h) as usize {
                out.data[i * 4..i * 4 + 3].copy_from_slice(&src[i * 3..i * 3 + 3]);
                out.data[i * 4 + 3] = 255;
            }
        }
        png::ColorType::Grayscale => {
            for i in 0..(w * h) as usize {
                out.data[i * 4..i * 4 + 3].fill(src[i]);
                out.data[i * 4 + 3] = 255;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for i in 0..(w * h) as usize {
                out.data[i * 4..i * 4 + 3].fill(src[i * 2]);
                out.data[i * 4 + 3] = src[i * 2 + 1];
            }
        }
        _ => return Err("Nicht unterstütztes PNG-Format".into()),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_and_prepare() {
        let mut img = Rgba::new(20, 10);
        for y in 0..10 {
            for x in 0..20 {
                let i = ((y * 20 + x) * 4) as usize;
                let on = x >= 5 && x < 8;
                img.data[i..i + 4].copy_from_slice(if on { &[250, 240, 30, 255] } else { &[20, 20, 30, 255] });
            }
        }
        let c = img.crop(4, 0, 6, 10);
        assert_eq!(c.px(0, 0)[0], 20);
        assert_eq!(c.px(1, 0)[0], 250);
        let g = prepare_for_ocr(&img, 3, true, 2600);
        assert_eq!(g.w, 20 * 3 + 48);
        let at = |x: u32, y: u32| g.data[((y + 24) * g.w + x + 24) as usize];
        assert!(at(19, 15) < 30, "text dark after invert");
        assert!(at(2, 15) > 225, "background light after invert");
        let g2 = prepare_for_ocr(&img, 4, false, 50);
        assert!(g2.w <= 50 + 2 * 8 * 2 && g2.w >= 40);
    }

    #[test]
    fn dark_text_on_light_background() {
        let mut img = Rgba::new(20, 10);
        for y in 0..10 {
            for x in 0..20 {
                let i = ((y * 20 + x) * 4) as usize;
                let on = (5..8).contains(&x);
                img.data[i..i + 4].copy_from_slice(if on { &[30, 30, 30, 255] } else { &[236, 232, 220, 255] });
            }
        }
        let g = prepare_for_ocr(&img, 1, true, 2600);
        let at = |x: u32, y: u32| g.data[((y + 8) * g.w + x + 8) as usize];
        assert!(at(6, 5) < 30, "text dark: {}", at(6, 5));
        assert!(at(1, 5) > 225, "background light: {}", at(1, 5));
    }

    #[test]
    fn png_roundtrip() {
        let dir = std::env::temp_dir().join("grindwatch_png_test");
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = Rgba::new(3, 2);
        img.data[0] = 200;
        img.data[3] = 255;
        let p = dir.join("a.png");
        save_png_rgba(&p, &img).unwrap();
        let back = load_png_rgba(&p).unwrap();
        assert_eq!(back.data, img.data);
    }

    #[test]
    fn an_opaque_picture_goes_without_its_alpha_and_reads_back_the_same() {
        let rgba: Vec<u8> = (0..64 * 48).flat_map(|i| [(i * 7) as u8, (i * 13) as u8, (i / 5) as u8, 255]).collect();
        let png = png_bytes_opaque(64, 48, &rgba).unwrap();
        assert!(png.len() < png_bytes_rgba(64, 48, &rgba).unwrap().len());
        assert_eq!(load_png_rgba_bytes(&png).unwrap().data, rgba, "the same pixels");
        let mut seen_through = rgba.clone();
        seen_through[7] = 128;
        assert_eq!(load_png_rgba_bytes(&png_bytes_opaque(64, 48, &seen_through).unwrap()).unwrap().data, seen_through, "a see-through pixel keeps the alpha");
    }
}
