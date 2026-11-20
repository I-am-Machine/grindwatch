//! The Windows side of the death clips (`crate::deathclip`): pictures of the recording packed as
//! JPEG and back (the image codecs of Windows), the clip written as MP4 (H.264, the sink writer of
//! Media Foundation, with the graphics card's encoder where there is one), its length, and its
//! frames one by one for the player. The recording itself is `cliprec`.

use std::path::Path;
use std::sync::OnceLock;
use windows::core::{Array, Interface, GUID, HSTRING};
use windows::Foundation::{PropertyType, PropertyValue};
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapPixelFormat, BitmapPropertySet, BitmapTransform, BitmapTypedValue, ColorManagementMode, ExifOrientationMode};
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Storage::Streams::{Buffer, InMemoryRandomAccessStream, InputStreamOptions};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Variant::{VT_I8, VT_UI8};

fn err(e: windows::core::Error) -> String {
    let m = e.message().trim().to_string();
    if m.is_empty() {
        format!("{:#010x}", e.code().0)
    } else {
        format!("{} ({:#010x})", m, e.code().0)
    }
}

/// COM (and WinRT) for the calling thread, as the threads of the clips need it.
pub fn thread_start() {
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
    }
}

/// Media Foundation, started once for the whole run.
fn mf() -> Result<(), String> {
    static STARTED: OnceLock<Result<(), String>> = OnceLock::new();
    STARTED.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(err) }).clone()
}

/// A picture (BGRA rows, `pitch` bytes apart) packed as JPEG at `quality` (0..1).
pub fn jpeg_encode(bgra: &[u8], w: u32, h: u32, pitch: usize, quality: f32) -> Result<Vec<u8>, String> {
    let row = w as usize * 4;
    let tight: std::borrow::Cow<[u8]> = if pitch == row {
        std::borrow::Cow::Borrowed(&bgra[..row * h as usize])
    } else {
        std::borrow::Cow::Owned((0..h as usize).flat_map(|y| bgra[y * pitch..y * pitch + row].iter().copied()).collect())
    };
    let run = || -> windows::core::Result<Vec<u8>> {
        let stream = InMemoryRandomAccessStream::new()?;
        let opts = BitmapPropertySet::new()?;
        opts.Insert(&HSTRING::from("ImageQuality"), &BitmapTypedValue::Create(&PropertyValue::CreateSingle(quality)?, PropertyType::Single)?)?;
        let enc = BitmapEncoder::CreateWithEncodingOptionsAsync(BitmapEncoder::JpegEncoderId()?, &stream, &opts)?.join()?;
        enc.SetPixelData(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore, w, h, 96.0, 96.0, &tight)?;
        enc.FlushAsync()?.join()?;
        let n = stream.Size()? as u32;
        let buf = Buffer::Create(n)?;
        let got = stream.GetInputStreamAt(0)?.ReadAsync(&buf, n, InputStreamOptions::None)?.join()?;
        let mut out = Array::<u8>::new();
        CryptographicBuffer::CopyToByteArray(&got, &mut out)?;
        Ok(out.to_vec())
    };
    run().map_err(err)
}

/// A JPEG unpacked: its size and its pixels as BGRA, top row first.
pub fn jpeg_decode(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let run = || -> windows::core::Result<(u32, u32, Vec<u8>)> {
        let stream = InMemoryRandomAccessStream::new()?;
        stream.WriteAsync(&CryptographicBuffer::CreateFromByteArray(bytes)?)?.join()?;
        stream.Seek(0)?;
        let dec = BitmapDecoder::CreateAsync(&stream)?.join()?;
        let (w, h) = (dec.PixelWidth()?, dec.PixelHeight()?);
        let px = dec
            .GetPixelDataTransformedAsync(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore, &BitmapTransform::new()?, ExifOrientationMode::IgnoreExifOrientation, ColorManagementMode::DoNotColorManage)?
            .join()?
            .DetachPixelData()?;
        Ok((w, h, px.to_vec()))
    };
    run().map_err(err)
}

/// One picture of the recording for `write_clip`: unix seconds and the JPEG.
pub struct Still<'a> {
    pub t: f64,
    pub jpeg: &'a [u8],
}

/// Writes the pictures as an MP4 clip into `dst`: H.264 at about 3 Mbit/s, each picture shown
/// until the next one comes (the recording's own timing). Pictures of another size than the first
/// (the window was resized meanwhile) are left out. Returns the clip's length in seconds.
pub fn write_clip(stills: &[Still], dst: &Path) -> Result<f64, String> {
    mf()?;
    let first = stills.first().ok_or("keine Bilder")?;
    let (w0, h0, _) = jpeg_decode(first.jpeg)?;
    // The encoder wants even sizes.
    let (w, h) = (w0 & !1, h0 & !1);
    if w < 16 || h < 16 {
        return Err("Bild zu klein".into());
    }
    let t0 = first.t;
    let size = ((w as u64) << 32) | h as u64;
    let rate = (10u64 << 32) | 1;
    let square = (1u64 << 32) | 1;
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 2).map_err(err)?;
        let attrs = attrs.ok_or("keine Attribute")?;
        attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).map_err(err)?;
        attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1).map_err(err)?;
        let _ = std::fs::remove_file(dst);
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(dst.as_os_str()), None::<&IMFByteStream>, &attrs).map_err(err)?;
        let out = MFCreateMediaType().map_err(err)?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(err)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).map_err(err)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, 3_000_000).map_err(err)?;
        out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(err)?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, size).map_err(err)?;
        out.SetUINT64(&MF_MT_FRAME_RATE, rate).map_err(err)?;
        out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, square).map_err(err)?;
        let stream = writer.AddStream(&out).map_err(err)?;
        let input = MFCreateMediaType().map_err(err)?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(err)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(err)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(err)?;
        input.SetUINT64(&MF_MT_FRAME_SIZE, size).map_err(err)?;
        input.SetUINT64(&MF_MT_FRAME_RATE, rate).map_err(err)?;
        input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, square).map_err(err)?;
        // Top row first: without a positive stride Media Foundation takes RGB as bottom-up.
        input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4).map_err(err)?;
        writer.SetInputMediaType(stream, &input, None::<&IMFAttributes>).map_err(err)?;
        writer.BeginWriting().map_err(err)?;
        let row = w as usize * 4;
        let mut end = 0.0;
        let mut written = 0;
        for (i, s) in stills.iter().enumerate() {
            let Ok((sw, sh, px)) = jpeg_decode(s.jpeg) else { continue };
            if sw != w0 || sh != h0 {
                continue;
            }
            let at = s.t - t0;
            let next = stills.get(i + 1).map_or(at + 0.1, |n| n.t - t0);
            // A window that drew nothing new for a while (Windows sends no picture then) keeps its
            // last one that long, up to 5 s.
            let dur = (next - at).clamp(0.01, 5.0);
            let buf = MFCreateMemoryBuffer((row * h as usize) as u32).map_err(err)?;
            let mut p = std::ptr::null_mut::<u8>();
            buf.Lock(&mut p, None, None).map_err(err)?;
            for y in 0..h as usize {
                std::ptr::copy_nonoverlapping(px.as_ptr().add(y * sw as usize * 4), p.add(y * row), row);
            }
            buf.Unlock().map_err(err)?;
            buf.SetCurrentLength((row * h as usize) as u32).map_err(err)?;
            let sample = MFCreateSample().map_err(err)?;
            sample.AddBuffer(&buf).map_err(err)?;
            sample.SetSampleTime((at * 1e7) as i64).map_err(err)?;
            sample.SetSampleDuration((dur * 1e7) as i64).map_err(err)?;
            writer.WriteSample(stream, &sample).map_err(err)?;
            end = at + dur;
            written += 1;
        }
        if written == 0 {
            return Err("kein Bild lesbar".into());
        }
        writer.Finalize().map_err(err)?;
        Ok(end)
    }
}

/// The length of a video in seconds.
pub fn duration(p: &Path) -> Result<f64, String> {
    mf()?;
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(p.as_os_str()), None::<&IMFAttributes>).map_err(err)?;
        reader_duration(&reader)
    }
}

unsafe fn reader_duration(reader: &IMFSourceReader) -> Result<f64, String> {
    let pv = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).map_err(err)?;
    let inner = &*pv.Anonymous.Anonymous;
    if inner.vt != VT_UI8 {
        return Err("keine Länge".into());
    }
    Ok(inner.Anonymous.uhVal as f64 / 1e7)
}

/// The frames of a video, one after the other as BGRA (top row first, 4 bytes a pixel), through
/// the source reader of Media Foundation with its colour conversion.
pub struct Decoder {
    reader: IMFSourceReader,
    w: u32,
    h: u32,
    stride: i32,
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

impl Decoder {
    pub fn open(p: &Path) -> Result<Decoder, String> {
        mf()?;
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2).map_err(err)?;
            let attrs = attrs.ok_or("keine Attribute")?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(err)?;
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(p.as_os_str()), &attrs).map_err(err)?;
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            reader.SetStreamSelection(VIDEO, true).map_err(err)?;
            let t = MFCreateMediaType().map_err(err)?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(err)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(err)?;
            reader.SetCurrentMediaType(VIDEO, None, &t).map_err(err)?;
            let mut d = Decoder { reader, w: 0, h: 0, stride: 0 };
            d.read_type()?;
            Ok(d)
        }
    }

    unsafe fn read_type(&mut self) -> Result<(), String> {
        let cur = self.reader.GetCurrentMediaType(VIDEO).map_err(err)?;
        let size = cur.GetUINT64(&MF_MT_FRAME_SIZE).map_err(err)?;
        self.w = (size >> 32) as u32;
        self.h = size as u32;
        self.stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(self.w as i32 * 4);
        if self.w == 0 || self.h == 0 {
            return Err("Bild ohne Größe".into());
        }
        Ok(())
    }

    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    /// To `secs` into the video (the reader goes to the key frame before it).
    pub fn seek(&mut self, secs: f64) -> Result<(), String> {
        unsafe {
            let mut pv = PROPVARIANT::default();
            let inner = &mut *pv.Anonymous.Anonymous;
            inner.vt = VT_I8;
            inner.Anonymous.hVal = (secs.max(0.0) * 1e7) as i64;
            self.reader.SetCurrentPosition(&GUID::zeroed(), &pv).map_err(err)
        }
    }

    /// The next frame: its time in seconds and its pixels; None at the end.
    pub fn next(&mut self) -> Result<Option<(f64, Vec<u8>)>, String> {
        unsafe {
            loop {
                let (mut flags, mut ts) = (0u32, 0i64);
                let mut sample: Option<IMFSample> = None;
                self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags as *mut u32), Some(&mut ts as *mut i64), Some(&mut sample as *mut Option<IMFSample>)).map_err(err)?;
                if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    return Err("Fehler beim Lesen".into());
                }
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    self.read_type()?;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
                let Some(sample) = sample else { continue };
                let buf = sample.ConvertToContiguousBuffer().map_err(err)?;
                let row = self.w as usize * 4;
                let mut out = vec![0u8; row * self.h as usize];
                if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                    let (mut p, mut pitch) = (std::ptr::null_mut::<u8>(), 0i32);
                    b2.Lock2D(&mut p, &mut pitch).map_err(err)?;
                    for y in 0..self.h as isize {
                        let src = p.offset(y * pitch as isize);
                        std::ptr::copy_nonoverlapping(src, out.as_mut_ptr().add(y as usize * row), row);
                    }
                    let _ = b2.Unlock2D();
                } else {
                    let (mut p, mut len) = (std::ptr::null_mut::<u8>(), 0u32);
                    buf.Lock(&mut p, None, Some(&mut len as *mut u32)).map_err(err)?;
                    let pitch = self.stride.unsigned_abs() as usize;
                    if pitch < row || (len as usize) < pitch * self.h as usize {
                        let _ = buf.Unlock();
                        return Err("Bild kleiner als erwartet".into());
                    }
                    for y in 0..self.h as usize {
                        // A negative stride: the bottom row first.
                        let from = if self.stride < 0 { (self.h as usize - 1 - y) * pitch } else { y * pitch };
                        std::ptr::copy_nonoverlapping(p.add(from), out.as_mut_ptr().add(y * row), row);
                    }
                    let _ = buf.Unlock();
                }
                return Ok(Some((ts as f64 / 1e7, out)));
            }
        }
    }
}
