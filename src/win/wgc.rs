use crate::fps::FrameTimes;
use crate::imageops::Rgba;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use windows::core::{IInspectable, Interface};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindow};

/// Buffers of a frame pool. While the frame rate is measured (`set_measure`) every frame is
/// taken the moment it arrives and the newest stays held while it is read; the other buffers
/// take the pictures meanwhile, so reading never makes the capture skip one (the frame rate
/// would show gaps that only the reading caused). Otherwise frames are taken when a part of the
/// window is read, as before the measurement existed.
const BUFFERS_MEASURED: i32 = 3;
const BUFFERS: i32 = 2;

/// Frame times kept per window until they are taken (a minute at 144 pictures a second).
const MAX_TIMES: usize = 9000;

/// What a session's frame handler shares with the readers.
struct Latest {
    /// The newest frame, held open: the capture cannot draw into it while a part is copied.
    frame: Option<Direct3D11CaptureFrame>,
    size: SizeInt32,
    /// When the client showed each picture since the last `take_frame_times`
    /// (`SystemRelativeTime`: the performance counter in 100 ns, `fps::clock`); only while the
    /// frame rate is measured.
    times: Vec<i64>,
    measure: bool,
    /// No frame times were taken from this session yet.
    fresh: bool,
}

impl Latest {
    /// Takes every frame the pool holds: notes its time, keeps the newest. Returns the new size
    /// when the window changed its size (the pool has to be recreated for it).
    fn take(&mut self, pool: &Direct3D11CaptureFramePool) -> Option<SizeInt32> {
        let mut resized = None;
        while let Ok(f) = pool.TryGetNextFrame() {
            if let Some(t) = f.SystemRelativeTime().ok().filter(|_| self.measure).map(|t| t.Duration) {
                if self.times.len() < MAX_TIMES {
                    self.times.push(t);
                }
            }
            if let Ok(cs) = f.ContentSize() {
                if cs.Width != self.size.Width || cs.Height != self.size.Height {
                    self.size = cs;
                    resized = Some(cs);
                }
            }
            if let Some(old) = self.frame.replace(f) {
                let _ = old.Close();
            }
        }
        resized
    }
}

fn lock(l: &Mutex<Latest>) -> MutexGuard<'_, Latest> {
    l.lock().unwrap_or_else(|p| p.into_inner())
}

/// The capture device for the frame handler, which runs on a thread of Windows' pool.
struct Dev(IDirect3DDevice);
// The device from `CreateDirect3D11DeviceFromDXGIDevice` is free-threaded.
unsafe impl Send for Dev {}

impl Dev {
    fn get(&self) -> &IDirect3DDevice {
        &self.0
    }
}

struct Sess {
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    latest: Arc<Mutex<Latest>>,
    handler: Option<i64>,
    buffers: i32,
}

impl Drop for Sess {
    fn drop(&mut self) {
        if let Some(token) = self.handler {
            let _ = self.pool.RemoveFrameArrived(token);
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
        if let Some(f) = lock(&self.latest).frame.take() {
            let _ = f.Close();
        }
    }
}

pub struct Wgc {
    d3d: ID3D11Device,
    ctx: ID3D11DeviceContext,
    dev: IDirect3DDevice,
    sess: HashMap<isize, Sess>,
    /// Staging textures by size, reused across grabs.
    staging: HashMap<(u32, u32), ID3D11Texture2D>,
    /// Windows lets the yellow capture border be switched off (Windows 11; not Windows 10).
    pub border_removable: bool,
    /// Game windows whose capture session could not be opened, and why.
    pub failed: HashMap<isize, String>,
    /// The frame rate is measured (`set_measure`).
    measure: bool,
}

fn e(x: windows::core::Error) -> String {
    format!("{} ({:?})", x.message(), x.code())
}

// The engine and the kill counter share one capture (one session per game window) behind a
// mutex, so the D3D11 context is never used by two threads at once.
unsafe impl Send for Wgc {}

/// Asks Windows to capture without the yellow border, as Microsoft's capture sample does before
/// setting `IsBorderRequired`. Desktop programs get it without a prompt unless the user switched
/// it off (Windows 11: Settings > Privacy & security > Screenshot borders). The answer is not
/// waited for longer than a moment; the border setting is honoured whenever access is granted.
/// False when this Windows has no such setting (Windows 10) or access was refused.
fn request_borderless() -> bool {
    use windows::Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind};
    use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
    let Ok(op) = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless) else { return false };
    let t0 = std::time::Instant::now();
    loop {
        match op.Status() {
            // AsyncStatus 0: still running; no answer in time counts as granted.
            Ok(s) if s.0 == 0 => {
                if t0.elapsed() >= std::time::Duration::from_secs(2) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            // 1: completed.
            Ok(s) if s.0 == 1 => return op.GetResults().is_ok_and(|r| r == AppCapabilityAccessStatus::Allowed),
            _ => return false,
        }
    }
}

pub fn client_offset(hwnd: isize) -> Option<(i32, i32, u32, u32)> {
    unsafe {
        let h = HWND(hwnd as *mut _);
        let mut fr = RECT::default();
        DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut fr as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).ok()?;
        let mut cr = RECT::default();
        GetClientRect(h, &mut cr).ok()?;
        let mut p = POINT { x: 0, y: 0 };
        let _ = ClientToScreen(h, &mut p);
        Some((p.x - fr.left, p.y - fr.top, (cr.right - cr.left).max(0) as u32, (cr.bottom - cr.top).max(0) as u32))
    }
}

impl Wgc {
    pub fn new() -> Result<Self, String> {
        // The software rasterizer serves where no graphics driver offers Direct3D 11 (virtual
        // machines, the basic display driver), as in Microsoft's capture sample.
        let (d3d, ctx) = Self::device(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| Self::device(D3D_DRIVER_TYPE_WARP))?;
        let dxgi: IDXGIDevice = d3d.cast().map_err(e)?;
        let insp: IInspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi).map_err(e)? };
        let dev: IDirect3DDevice = insp.cast().map_err(e)?;
        let border_removable = request_borderless();
        Ok(Self { d3d, ctx, dev, sess: HashMap::new(), staging: HashMap::new(), border_removable, failed: HashMap::new(), measure: false })
    }

    fn device(kind: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
        unsafe {
            let mut d3d: Option<ID3D11Device> = None;
            let mut ctx: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                Some(&mut ctx),
            )
            .map_err(e)?;
            Ok((d3d.ok_or("Kein D3D11-Gerät")?, ctx.ok_or("Kein D3D11-Kontext")?))
        }
    }

    pub fn supported() -> bool {
        GraphicsCaptureSession::IsSupported().unwrap_or(false)
    }

    fn open(&mut self, hwnd: isize) -> Result<(), String> {
        if self.sess.contains_key(&hwnd) {
            return Ok(());
        }
        let r = self.open_session(hwnd);
        match &r {
            Ok(()) => self.failed.remove(&hwnd),
            Err(err) => self.failed.insert(hwnd, err.clone()),
        };
        r
    }

    fn open_session(&mut self, hwnd: isize) -> Result<(), String> {
        unsafe {
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(e)?;
            let item: GraphicsCaptureItem = interop.CreateForWindow(HWND(hwnd as *mut _)).map_err(e)?;
            let size = item.Size().map_err(e)?;
            let buffers = if self.measure { BUFFERS_MEASURED } else { BUFFERS };
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&self.dev, DirectXPixelFormat::B8G8R8A8UIntNormalized, buffers, size).map_err(e)?;
            let session = pool.CreateCaptureSession(&item).map_err(e)?;
            let latest = Arc::new(Mutex::new(Latest { frame: None, size, times: Vec::new(), measure: self.measure, fresh: true }));
            // While the frame rate is measured, every frame is taken the moment it arrives, not
            // only when a part of the window is read: its time counts, and the pool stays free.
            let handler = if self.measure {
                let (shared, dev) = (latest.clone(), Dev(self.dev.clone()));
                pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |pool, _| {
                    let Some(pool) = pool.as_ref() else { return Ok(()) };
                    let resized = lock(&shared).take(pool);
                    if let Some(cs) = resized {
                        let _ = pool.Recreate(dev.get(), DirectXPixelFormat::B8G8R8A8UIntNormalized, buffers, cs);
                    }
                    Ok(())
                }))
                .ok()
            } else {
                None
            };
            // The cursor setting exists from Windows 10 2004 on, the border setting from Windows 11
            // (build 20348) on: older Windows keeps the cursor in the picture, Windows 10 keeps
            // the yellow border around the game window.
            let _ = session.SetIsCursorCaptureEnabled(false);
            if session.SetIsBorderRequired(false).is_err() {
                self.border_removable = false;
            }
            session.StartCapture().map_err(e)?;
            self.sess.insert(hwnd, Sess { _item: item, pool, session, latest, handler, buffers });
        }
        Ok(())
    }

    pub fn retain(&mut self, alive: &[isize]) {
        self.sess.retain(|h, _| alive.contains(h));
        self.failed.retain(|h, _| alive.contains(h));
    }

    /// The session of a game window, opened if need be; None while the window is minimized.
    fn latest(&mut self, hwnd: isize) -> Result<Option<Arc<Mutex<Latest>>>, String> {
        unsafe {
            if !IsWindow(Some(HWND(hwnd as *mut _))).as_bool() {
                self.sess.remove(&hwnd);
                return Err("Fenster geschlossen".into());
            }
            if IsIconic(HWND(hwnd as *mut _)).as_bool() {
                return Ok(None);
            }
        }
        self.open(hwnd)?;
        let s = &self.sess[&hwnd];
        // Frames the handler has not taken yet (also where Windows refused the handler).
        let resized = lock(&s.latest).take(&s.pool);
        if let Some(cs) = resized {
            let _ = s.pool.Recreate(&self.dev, DirectXPixelFormat::B8G8R8A8UIntNormalized, s.buffers, cs);
        }
        Ok(Some(s.latest.clone()))
    }

    /// Measures the frame rate of the game windows from now on, or no longer (only on the PC that
    /// runs the market server). The captures open anew with the next read.
    pub fn set_measure(&mut self, on: bool) {
        if self.measure != on {
            self.measure = on;
            self.sess.clear();
        }
    }

    /// Opens the capture of a game window without reading it, so its frame times count from now.
    pub fn watch(&mut self, hwnd: isize) -> Result<(), String> {
        self.latest(hwnd).map(|_| ())
    }

    /// The frame times of every captured game window since the last call.
    pub fn take_frame_times(&mut self) -> Vec<FrameTimes> {
        self.sess
            .iter()
            .map(|(&hwnd, s)| {
                let mut l = lock(&s.latest);
                let minimized = unsafe { IsIconic(HWND(hwnd as *mut _)).as_bool() };
                FrameTimes { hwnd, times: std::mem::take(&mut l.times), fresh: std::mem::take(&mut l.fresh), minimized }
            })
            .collect()
    }

    pub fn grab_client(&mut self, hwnd: isize, rx: i32, ry: i32, rw: u32, rh: u32) -> Result<Option<Rgba>, String> {
        let mut buf = Vec::new();
        let Some((w, h)) = self.grab_raw(hwnd, rx, ry, rw, rh, &mut buf)? else { return Ok(None) };
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        Ok(Some(Rgba { w, h, data: buf }))
    }

    /// Copies a part of the client area into `out` as tightly packed BGRA; returns its size.
    pub fn grab_raw(&mut self, hwnd: isize, rx: i32, ry: i32, rw: u32, rh: u32, out: &mut Vec<u8>) -> Result<Option<(u32, u32)>, String> {
        self.with_region(hwnd, rx, ry, rw, rh, |data, w, h, pitch| {
            let row = w as usize * 4;
            out.clear();
            out.reserve(row * h as usize);
            for y in 0..h as usize {
                out.extend_from_slice(&data[y * pitch..y * pitch + row]);
            }
            (w, h)
        })
    }

    /// Hands a part of the client area to `f` as BGRA rows (`pitch` bytes apart) straight from
    /// the mapped staging texture, without copying it.
    pub fn with_region<R>(&mut self, hwnd: isize, rx: i32, ry: i32, rw: u32, rh: u32, f: impl FnOnce(&[u8], u32, u32, usize) -> R) -> Result<Option<R>, String> {
        let Some(latest) = self.latest(hwnd)? else { return Ok(None) };
        let (ox, oy, cw, ch) = client_offset(hwnd).ok_or("Fenstergröße unbekannt")?;
        // The frame stays held until its part is copied; the handler waits that long.
        let held = lock(&latest);
        let Some(frame) = held.frame.as_ref() else { return Ok(None) };
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface().map_err(e)?.cast().map_err(e)?;
        let tex: ID3D11Texture2D = unsafe { access.GetInterface().map_err(e)? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
        let x0 = (ox + rx.max(0)).clamp(0, desc.Width as i32) as u32;
        let y0 = (oy + ry.max(0)).clamp(0, desc.Height as i32) as u32;
        let x1 = (x0 + rw.min(cw)).min(desc.Width);
        let y1 = (y0 + rh.min(ch)).min(desc.Height);
        if x1 <= x0 || y1 <= y0 {
            return Ok(None);
        }
        let (w, h) = (x1 - x0, y1 - y0);
        unsafe {
            let staging = match self.staging.get(&(w, h)) {
                Some(t) => t.clone(),
                None => {
                    let sd = D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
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
                    let t = t.ok_or("Staging-Textur fehlt")?;
                    if self.staging.len() > 16 {
                        self.staging.clear();
                    }
                    self.staging.insert((w, h), t.clone());
                    t
                }
            };
            let bx = D3D11_BOX { left: x0, top: y0, front: 0, right: x1, bottom: y1, back: 1 };
            self.ctx.CopySubresourceRegion(&staging, 0, 0, 0, 0, &tex, 0, Some(&bx));
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).map_err(e)?;
            // Map waits for the copy: the frame is free for the capture again.
            drop(held);
            let pitch = m.RowPitch as usize;
            let data = std::slice::from_raw_parts(m.pData as *const u8, pitch * (h as usize - 1) + w as usize * 4);
            let r = f(data, w, h, pitch);
            self.ctx.Unmap(&staging, 0);
            Ok(Some(r))
        }
    }

    pub fn grab_full(&mut self, hwnd: isize) -> Result<Option<Rgba>, String> {
        let (_, _, cw, ch) = client_offset(hwnd).ok_or("Fenstergröße unbekannt")?;
        self.grab_client(hwnd, 0, 0, cw, ch)
    }
}
