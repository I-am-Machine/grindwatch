use crate::imageops::Gray;
use crate::{Ocr, TextLine};
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

pub struct WinOcr {
    engine: OcrEngine,
    pub language: String,
    pub max_dim: u32,
}

pub fn init_thread() {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
}

/// Installed OCR languages as (tag, ISO 15924 script).
pub fn available_languages() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(list) = OcrEngine::AvailableRecognizerLanguages() {
        if let Ok(n) = list.Size() {
            for i in 0..n {
                if let Ok(l) = list.GetAt(i) {
                    if let Ok(t) = l.LanguageTag() {
                        let script = l.Script().map(|s| s.to_string()).unwrap_or_default();
                        out.push((t.to_string(), script));
                    }
                }
            }
        }
    }
    out
}

fn try_lang(tag: &str) -> Option<OcrEngine> {
    let lang = Language::CreateLanguage(&HSTRING::from(tag)).ok()?;
    if !OcrEngine::IsLanguageSupported(&lang).ok()? {
        return None;
    }
    OcrEngine::TryCreateFromLanguage(&lang).ok()
}

impl WinOcr {
    /// The OCR for `language` ("auto": English), else English, else any installed Latin-script
    /// language (see `ocrlang`). Fails with a German explanation when none of them exists.
    pub fn new(language: &str) -> Result<Self, String> {
        init_thread();
        let available = available_languages();
        let engine = crate::ocrlang::candidates(language, &available).iter().find_map(|t| try_lang(t));
        let engine = engine.ok_or_else(|| crate::ocrlang::missing_reason(&available))?;
        let tag = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|t| t.to_string())
            .unwrap_or_else(|_| "?".into());
        let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600);
        Ok(Self { engine, language: tag, max_dim })
    }
}

impl Ocr for WinOcr {
    fn recognize_lines(&mut self, img: &Gray) -> Result<Vec<TextLine>, String> {
        if img.w == 0 || img.h == 0 {
            return Ok(Vec::new());
        }
        let mut bgra = Vec::with_capacity(img.data.len() * 4);
        for v in &img.data {
            bgra.extend_from_slice(&[*v, *v, *v, 255]);
        }
        let e = |x: windows::core::Error| x.to_string();
        let buf = CryptographicBuffer::CreateFromByteArray(&bgra).map_err(e)?;
        let bmp = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buf,
            BitmapPixelFormat::Bgra8,
            img.w as i32,
            img.h as i32,
            BitmapAlphaMode::Premultiplied,
        )
        .map_err(e)?;
        let result = self.engine.RecognizeAsync(&bmp).map_err(e)?.join().map_err(e)?;
        let lines = result.Lines().map_err(e)?;
        let mut out: Vec<TextLine> = Vec::new();
        for line in lines {
            let text = line.Text().map_err(e)?.to_string();
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            if let Ok(words) = line.Words() {
                for w in words {
                    if let Ok(r) = w.BoundingRect() {
                        x0 = x0.min(r.X);
                        y0 = y0.min(r.Y);
                        x1 = x1.max(r.X + r.Width);
                        y1 = y1.max(r.Y + r.Height);
                    }
                }
            }
            if x0 == f32::MAX {
                let n = out.len() as f32;
                (x0, y0, x1, y1) = (0.0, n * 1000.0, 0.0, n * 1000.0);
            }
            out.push(TextLine { text, x: x0, y: y0, w: x1 - x0, h: y1 - y0 });
        }
        out.sort_by(|a, b| a.y.total_cmp(&b.y));
        Ok(out)
    }
}
