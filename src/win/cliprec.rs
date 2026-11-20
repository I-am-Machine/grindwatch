//! The recording behind the death clips (`crate::deathclip`), while their switch is on: the
//! tracker keeps the last `KEEP_SECS` seconds of every game window itself, so a clip always shows
//! the window of the character that died, also when other windows lay over it (Windows Graphics
//! Capture takes a window's own picture, not the screen). Only pictures of the game, nothing of
//! the desktop; nothing leaves the PC.
//!
//! Its own thread, graphics device and capture sessions (none shared with the reading of the game
//! windows, which goes on undisturbed): `FPS` times a second it takes the newest picture of each
//! window, halves it on the graphics card (mip maps) while the window is wider than 1200 pixels,
//! copies that to memory a tick later (never waiting for the card) and keeps it as JPEG. A window
//! of 1920 × 1440 gives pictures of 960 × 720. Below normal priority. Minimized windows give no
//! pictures (Windows draws nothing for them).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{IInspectable, Interface};
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_RESOURCE_MISC_GENERATE_MIPS,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::IsIconic;

/// Pictures a second of each window.
pub const FPS: f64 = 10.0;
/// Seconds kept of each window unless `set_keep` says otherwise: a clip's 15 before and 2 after
/// the event, and the 2.5 the clip waits for after it to spare.
pub const KEEP_SECS: f64 = 20.0;
/// JPEG quality of the pictures (0..1).
const QUALITY: f32 = 0.72;
/// How often the list of game windows is looked at.
const SCAN: Duration = Duration::from_secs(2);

/// One picture of a window: when it was taken (unix seconds), its size, the JPEG.
#[derive(Clone)]
pub struct Shot {
    pub t: f64,
    pub w: u32,
    pub h: u32,
    pub jpeg: Arc<Vec<u8>>,
}

struct Shared {
    on: AtomicBool,
    started: AtomicBool,
    windows: AtomicUsize,
    /// Seconds kept, in thousandths (`set_keep`).
    keep_ms: AtomicU64,
    shots: Mutex<HashMap<isize, VecDeque<Shot>>>,
    /// The last thing that went wrong, for the page.
    trouble: Mutex<Option<String>>,
}

fn shared() -> &'static Shared {
    static S: OnceLock<Shared> = OnceLock::new();
    S.get_or_init(|| Shared {
        on: AtomicBool::new(false),
        started: AtomicBool::new(false),
        windows: AtomicUsize::new(0),
        keep_ms: AtomicU64::new((KEEP_SECS * 1000.0) as u64),
        shots: Mutex::new(HashMap::new()),
        trouble: Mutex::new(None),
    })
}

/// How many seconds of each window are kept: as many as the longest clip needs.
pub fn set_keep(secs: f64) {
    shared().keep_ms.store((secs.clamp(5.0, 120.0) * 1000.0) as u64, Ordering::Relaxed);
}

fn keep_secs() -> f64 {
    shared().keep_ms.load(Ordering::Relaxed) as f64 / 1000.0
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Starts the recording (its thread the first time) or stops it; stopped, the pictures go.
pub fn set_running(on: bool) {
    let s = shared();
    s.on.store(on, Ordering::Relaxed);
    if !on {
        s.shots.lock().unwrap_or_else(|e| e.into_inner()).clear();
        s.windows.store(0, Ordering::Relaxed);
        return;
    }
    if !s.started.swap(true, Ordering::Relaxed) {
        let _ = std::thread::Builder::new().name("todesclips-aufnahme".into()).spawn(run);
    }
}

/// How many game windows are being recorded right now, the memory their pictures take (bytes),
/// and what last went wrong.
pub fn status() -> (usize, usize, Option<String>) {
    let s = shared();
    let bytes = s.shots.lock().unwrap_or_else(|e| e.into_inner()).values().flat_map(|q| q.iter()).map(|p| p.jpeg.len()).sum();
    (s.windows.load(Ordering::Relaxed), bytes, s.trouble.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

/// The pictures of window `hwnd` taken from `from` to `to` (unix seconds), oldest first.
pub fn shots(hwnd: isize, from: f64, to: f64) -> Vec<Shot> {
    let all = shared().shots.lock().unwrap_or_else(|e| e.into_inner());
    all.get(&hwnd).map_or_else(Vec::new, |q| q.iter().filter(|s| s.t >= from && s.t <= to).cloned().collect())
}

fn e(x: windows::core::Error) -> String {
    format!("{} ({:?})", x.message(), x.code())
}

/// One window's capture and the textures its pictures go through.
struct Win {
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    /// The client area's copy with its mip maps (`level` halvings), its view, and its size.
    mip: Option<(ID3D11Texture2D, Option<ID3D11ShaderResourceView>, u32, u32, u32)>,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    /// A copy waits in `staging` since this unix time.
    pending: Option<f64>,
}

impl Drop for Win {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

struct Rec {
    d3d: ID3D11Device,
    ctx: ID3D11DeviceContext,
    dev: IDirect3DDevice,
    wins: HashMap<isize, Win>,
}

impl Rec {
    fn new() -> Result<Rec, String> {
        unsafe {
            let mut d3d: Option<ID3D11Device> = None;
            let mut ctx: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d3d), None, Some(&mut ctx)).map_err(e)?;
            let (d3d, ctx) = (d3d.ok_or("kein Grafikgerät")?, ctx.ok_or("kein Grafikkontext")?);
            let dxgi: IDXGIDevice = d3d.cast().map_err(e)?;
            let insp: IInspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi).map_err(e)?;
            let dev: IDirect3DDevice = insp.cast().map_err(e)?;
            Ok(Rec { d3d, ctx, dev, wins: HashMap::new() })
        }
    }

    fn open(&mut self, hwnd: isize) -> Result<(), String> {
        unsafe {
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(e)?;
            let item: GraphicsCaptureItem = interop.CreateForWindow(HWND(hwnd as *mut _)).map_err(e)?;
            let size = item.Size().map_err(e)?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&self.dev, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size).map_err(e)?;
            let session = pool.CreateCaptureSession(&item).map_err(e)?;
            let _ = session.SetIsCursorCaptureEnabled(false);
            let _ = session.SetIsBorderRequired(false);
            session.StartCapture().map_err(e)?;
            self.wins.insert(hwnd, Win { _item: item, pool, session, size, mip: None, staging: None, pending: None });
        }
        Ok(())
    }

    /// The game windows now: new ones opened, closed ones and their pictures gone.
    fn scan(&mut self) {
        let alive: Vec<isize> = crate::win::capture::find_game_windows().into_iter().map(|w| w.hwnd).collect();
        self.wins.retain(|h, _| alive.contains(h));
        shared().shots.lock().unwrap_or_else(|e| e.into_inner()).retain(|h, _| alive.contains(h));
        for h in alive {
            if !self.wins.contains_key(&h) {
                if let Err(err) = self.open(h) {
                    *shared().trouble.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
                }
            }
        }
        shared().windows.store(self.wins.len(), Ordering::Relaxed);
    }

    /// One tick for every window: the copy of the last tick to memory and JPEG, then the newest
    /// picture onto its way.
    fn tick(&mut self) -> Result<(), String> {
        let now = unix_now();
        let hwnds: Vec<isize> = self.wins.keys().copied().collect();
        for hwnd in hwnds {
            if let Some(shot) = self.collect(hwnd)? {
                let mut all = shared().shots.lock().unwrap_or_else(|e| e.into_inner());
                let q = all.entry(hwnd).or_default();
                q.push_back(shot);
                let keep = keep_secs();
                while q.front().is_some_and(|s| s.t < now - keep) {
                    q.pop_front();
                }
            }
            if unsafe { IsIconic(HWND(hwnd as *mut _)).as_bool() } {
                continue;
            }
            if let Err(err) = self.send(hwnd, now) {
                // The graphics device gone: everything anew. Else only this window, opened again
                // with the next look at the windows.
                if unsafe { self.d3d.GetDeviceRemovedReason() }.is_err() {
                    return Err(err);
                }
                self.wins.remove(&hwnd);
                *shared().trouble.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
            }
        }
        Ok(())
    }

    /// The copy waiting in the staging texture, as a picture; nothing while the card is not done.
    fn collect(&mut self, hwnd: isize) -> Result<Option<Shot>, String> {
        let Some(w) = self.wins.get_mut(&hwnd) else { return Ok(None) };
        let (Some(t), Some((staging, sw, sh))) = (w.pending.take(), w.staging.clone()) else { return Ok(None) };
        unsafe {
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            if self.ctx.Map(&staging, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut m)).is_err() {
                // Not there yet after a whole tick: this picture is left out, nothing waits.
                return Ok(None);
            }
            let pitch = m.RowPitch as usize;
            let data = std::slice::from_raw_parts(m.pData as *const u8, pitch * (sh as usize - 1) + sw as usize * 4);
            let jpeg = super::clipvideo::jpeg_encode(data, sw, sh, pitch, QUALITY);
            self.ctx.Unmap(&staging, 0);
            Ok(jpeg.ok().map(|j| Shot { t, w: sw, h: sh, jpeg: Arc::new(j) }))
        }
    }

    /// The newest picture of the window copied (and halved) into its staging texture.
    fn send(&mut self, hwnd: isize, now: f64) -> Result<(), String> {
        let Some(w) = self.wins.get_mut(&hwnd) else { return Ok(()) };
        let mut newest: Option<Direct3D11CaptureFrame> = None;
        while let Ok(f) = w.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(f) {
                let _ = old.Close();
            }
        }
        let Some(frame) = newest else { return Ok(()) };
        let result = (|| -> Result<(), String> {
            let cs = frame.ContentSize().map_err(e)?;
            if cs.Width != w.size.Width || cs.Height != w.size.Height {
                w.size = cs;
                let _ = w.pool.Recreate(&self.dev, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, cs);
                return Ok(());
            }
            let Some((ox, oy, cw, ch)) = super::wgc::client_offset(hwnd) else { return Ok(()) };
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface().map_err(e)?.cast().map_err(e)?;
            let tex: ID3D11Texture2D = unsafe { access.GetInterface().map_err(e)? };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { tex.GetDesc(&mut desc) };
            let x0 = (ox.max(0) as u32).min(desc.Width);
            let y0 = (oy.max(0) as u32).min(desc.Height);
            let (cw, ch) = (cw.min(desc.Width - x0), ch.min(desc.Height - y0));
            if cw < 64 || ch < 48 {
                return Ok(());
            }
            let level = if cw >= 2400 {
                2
            } else if cw >= 1200 {
                1
            } else {
                0
            };
            let (ow, oh) = ((cw >> level).max(1), (ch >> level).max(1));
            unsafe {
                if w.staging.as_ref().is_none_or(|s| s.1 != ow || s.2 != oh) {
                    let sd = D3D11_TEXTURE2D_DESC {
                        Width: ow,
                        Height: oh,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    };
                    let mut t: Option<ID3D11Texture2D> = None;
                    self.d3d.CreateTexture2D(&sd, None, Some(&mut t)).map_err(e)?;
                    w.staging = Some((t.ok_or("keine Textur")?, ow, oh));
                }
                let staging = w.staging.as_ref().map(|s| s.0.clone()).ok_or("keine Textur")?;
                let bx = D3D11_BOX { left: x0, top: y0, front: 0, right: x0 + cw, bottom: y0 + ch, back: 1 };
                if level == 0 {
                    self.ctx.CopySubresourceRegion(&staging, 0, 0, 0, 0, &tex, 0, Some(&bx));
                } else {
                    if w.mip.as_ref().is_none_or(|m| m.2 != cw || m.3 != ch || m.4 != level) {
                        let md = D3D11_TEXTURE2D_DESC {
                            Width: cw,
                            Height: ch,
                            MipLevels: level + 1,
                            ArraySize: 1,
                            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Usage: D3D11_USAGE_DEFAULT,
                            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                            CPUAccessFlags: 0,
                            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                        };
                        let mut t: Option<ID3D11Texture2D> = None;
                        self.d3d.CreateTexture2D(&md, None, Some(&mut t)).map_err(e)?;
                        let t = t.ok_or("keine Textur")?;
                        let mut srv: Option<ID3D11ShaderResourceView> = None;
                        self.d3d.CreateShaderResourceView(&t, None, Some(&mut srv)).map_err(e)?;
                        w.mip = Some((t, srv, cw, ch, level));
                    }
                    let (mip, srv) = w.mip.as_ref().map(|m| (m.0.clone(), m.1.clone())).ok_or("keine Textur")?;
                    self.ctx.CopySubresourceRegion(&mip, 0, 0, 0, 0, &tex, 0, Some(&bx));
                    if let Some(srv) = &srv {
                        self.ctx.GenerateMips(srv);
                    }
                    self.ctx.CopySubresourceRegion(&staging, 0, 0, 0, 0, &mip, level, None);
                }
                self.ctx.Flush();
            }
            w.pending = Some(now);
            Ok(())
        })();
        let _ = frame.Close();
        result
    }
}

/// The recording's thread: below normal priority, `FPS` ticks a second while switched on.
fn run() {
    super::clipvideo::thread_start();
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    let s = shared();
    let mut rec: Option<Rec> = None;
    let mut next_scan = Instant::now();
    let tick = Duration::from_secs_f64(1.0 / FPS);
    loop {
        let start = Instant::now();
        if !s.on.load(Ordering::Relaxed) {
            // Off: no capture runs, nothing is kept.
            rec = None;
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        if rec.is_none() {
            match Rec::new() {
                Ok(r) => rec = Some(r),
                Err(err) => {
                    *s.trouble.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
            }
            next_scan = start;
        }
        let r = rec.as_mut().expect("made above");
        if start >= next_scan {
            r.scan();
            next_scan = start + SCAN;
        }
        if let Err(err) = r.tick() {
            // The graphics device may be gone (driver reset): everything anew in a moment.
            *s.trouble.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
            rec = None;
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        if let Some(left) = tick.checked_sub(start.elapsed()) {
            std::thread::sleep(left);
        }
    }
}
