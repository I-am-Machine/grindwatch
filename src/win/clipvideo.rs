//! The Windows side of the death clips (`crate::deathclip`): where NVIDIA puts its replays, the
//! length of a video, the cut through the transcoder of Windows, the frames of a video one by one
//! (Media Foundation), and where a game window lay on the screen. All of it reads; only `cut`
//! writes, the clip's own file.

use crate::deathclip::{Area, Place};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{Interface, GUID, HSTRING};
use windows::Foundation::TimeSpan;
use windows::Media::MediaProperties::{MediaEncodingProfile, VideoEncodingQuality};
use windows::Media::Transcoding::MediaTranscoder;
use windows::Storage::StorageFile;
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

/// Where the game window `hwnd` lies, its monitor and how much of it is to be seen. Read-only.
pub fn place(hwnd: isize) -> Option<Place> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    let a = super::capture::client_area(hwnd)?;
    if a.minimized {
        return None;
    }
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let m = MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(m, &mut info).as_bool() {
            return None;
        }
    }
    let r = info.rcMonitor;
    let visible = super::capture::visible_shares(&[hwnd]).first().map_or(0.0, |v| v.1);
    Some(Place {
        window: Area { x: a.x, y: a.y, w: a.w, h: a.h },
        monitor: Area { x: r.left, y: r.top, w: (r.right - r.left).max(0) as u32, h: (r.bottom - r.top).max(0) as u32 },
        primary: info.dwFlags & 1 != 0,
        visible,
    })
}

/// NVIDIA's folder for its videos, as the NVIDIA App keeps it (`DefaultPathW`, UTF-16).
fn nvidia_folder() -> Option<PathBuf> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_SZ};
    let key = HSTRING::from("Software\\NVIDIA Corporation\\Global\\ShadowPlay\\NVSPCAPS");
    let name = HSTRING::from("DefaultPathW");
    let mut buf = vec![0u8; 4096];
    let mut len = buf.len() as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, &name, RRF_RT_REG_BINARY | RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)) };
    if r != ERROR_SUCCESS {
        return None;
    }
    let wide: Vec<u16> = buf[..(len as usize).min(buf.len())].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    let s = String::from_utf16_lossy(&wide).trim().to_string();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// The folders a replay may land in, with how deep to look: NVIDIA's own (a folder per game in
/// it), and the user's video folder.
fn save_folders() -> Vec<(PathBuf, u32)> {
    let mut v = Vec::new();
    if let Some(d) = nvidia_folder() {
        v.push((d, 2));
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let videos = Path::new(&home).join("Videos");
        if !v.iter().any(|(d, _)| d.starts_with(&videos)) {
            v.push((videos, 3));
        }
    }
    v
}

fn videos_since(dir: &Path, depth: u32, since: SystemTime, skip: &Path, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            if depth > 0 && p != skip {
                videos_since(&p, depth - 1, since, skip, out);
            }
            continue;
        }
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")) {
            let t = m.modified().unwrap_or(UNIX_EPOCH).max(m.created().unwrap_or(UNIX_EPOCH));
            if t >= since {
                out.push((t, p));
            }
        }
    }
}

/// Nobody else has the file open any more: NVIDIA finished writing it.
fn let_go(p: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).share_mode(0).open(p).is_ok()
}

/// The replay NVIDIA saves after `since`, once it is written whole (the same size for a second,
/// and NVIDIA let go of it); None when none came within `wait`. `skip`: the clips' own folder.
pub fn wait_replay(since: SystemTime, wait: Duration, skip: &Path) -> Option<PathBuf> {
    let folders = save_folders();
    let until = Instant::now() + wait;
    let mut last: Option<(PathBuf, u64)> = None;
    loop {
        let mut found = Vec::new();
        for (d, depth) in &folders {
            videos_since(d, *depth, since, skip, &mut found);
        }
        found.sort();
        if let Some((_, p)) = found.pop() {
            let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            let now = (p.clone(), len);
            if len > 0 && last.as_ref() == Some(&now) && let_go(&p) {
                return Some(p);
            }
            last = Some(now);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_secs(1));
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

fn span(secs: f64) -> TimeSpan {
    TimeSpan { Duration: (secs.max(0.0) * 1e7) as i64 }
}

/// Cuts the seconds `from` to `to` of `src` into `dst`: H.264 at 30 frames a second, at most 1920
/// wide, with its sound. Through the transcoder of Windows, with the graphics card's encoder where
/// there is one. Its `TrimStopTime` is where the cut ends, counted from the start (measured on
/// 20.11.2026: 2 to 3.07 s of a 9.07 s video gave 1.07 s), not what is cut off at the end as its
/// documentation reads.
pub fn cut(src: &Path, dst: &Path, from: f64, to: f64) -> Result<(), String> {
    let input = StorageFile::GetFileFromPathAsync(&HSTRING::from(src.as_os_str())).and_then(|a| a.join()).map_err(err)?;
    // The source's own streams first (its sound tracks), then the plain profile of Windows.
    let mut last = String::new();
    for attempt in 0..3 {
        let profile = match attempt {
            0 => MediaEncodingProfile::CreateFromFileAsync(&input).and_then(|a| a.join()),
            1 => MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD1080p),
            _ => MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p),
        };
        let profile = match profile.and_then(|p| shape(&p, attempt == 0).map(|_| p)) {
            Ok(p) => p,
            Err(e) => {
                last = err(e);
                continue;
            }
        };
        // The clip's file, empty, for the transcoder to write into.
        std::fs::write(dst, b"").map_err(|e| e.to_string())?;
        let output = StorageFile::GetFileFromPathAsync(&HSTRING::from(dst.as_os_str())).and_then(|a| a.join()).map_err(err)?;
        let run = || -> windows::core::Result<Result<(), String>> {
            let tc = MediaTranscoder::new()?;
            tc.SetTrimStartTime(span(from))?;
            tc.SetTrimStopTime(span(to))?;
            tc.SetHardwareAccelerationEnabled(true)?;
            tc.SetAlwaysReencode(true)?;
            let prep = tc.PrepareFileTranscodeAsync(&input, &output, &profile)?.join()?;
            if !prep.CanTranscode()? {
                return Ok(Err(format!("Windows kann das nicht umwandeln (Grund {})", prep.FailureReason()?.0)));
            }
            prep.TranscodeAsync()?.join()?;
            Ok(Ok(()))
        };
        match run() {
            Ok(Ok(())) if std::fs::metadata(dst).is_ok_and(|m| m.len() > 0) => return Ok(()),
            Ok(Ok(())) => last = "leere Datei".into(),
            Ok(Err(e)) => last = e,
            Err(e) => last = err(e),
        }
        let _ = std::fs::remove_file(dst);
    }
    Err(last)
}

/// The clip's video: H.264, 30 frames a second, 6 Mbit/s, at most 1920 wide; the sound AAC.
/// `from_source`: the profile came from the source, its size is the source's.
fn shape(p: &MediaEncodingProfile, from_source: bool) -> windows::core::Result<()> {
    if let Ok(c) = p.Container() {
        c.SetSubtype(&HSTRING::from("MPEG4"))?;
    }
    let v = p.Video()?;
    v.SetSubtype(&HSTRING::from("H264"))?;
    v.SetBitrate(6_000_000)?;
    let fr = v.FrameRate()?;
    fr.SetNumerator(30)?;
    fr.SetDenominator(1)?;
    if from_source {
        let (w, h) = (v.Width()?, v.Height()?);
        if w > 1920 && h > 0 {
            v.SetWidth(1920)?;
            v.SetHeight(((h as f64 * 1920.0 / w as f64 / 2.0).round() as u32 * 2).max(2))?;
        }
    }
    if let Ok(a) = p.Audio() {
        a.SetSubtype(&HSTRING::from("AAC"))?;
        a.SetBitrate(128_000)?;
    }
    Ok(())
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
