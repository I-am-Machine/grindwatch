use crate::imageops::Rgba;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

pub fn virtual_screen() -> (i32, i32, u32, u32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as u32,
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as u32,
        )
    }
}

pub fn capture(x: i32, y: i32, w: u32, h: u32) -> Result<Rgba, String> {
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err("Ungültiger Bereich".into());
    }
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err("GetDC fehlgeschlagen".into());
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w as i32, h as i32);
        let old = SelectObject(mem, bmp.into());
        let blt = BitBlt(mem, 0, 0, w as i32, h as i32, Some(screen), x, y, SRCCOPY);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        SelectObject(mem, old);
        let lines = GetDIBits(mem, bmp, 0, h, Some(buf.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        blt.map_err(|e| format!("BitBlt: {}", e))?;
        if lines == 0 {
            return Err("GetDIBits fehlgeschlagen".into());
        }
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        Ok(Rgba { w, h, data: buf })
    }
}

#[derive(Clone, Debug)]
pub struct GameWindow {
    pub hwnd: isize,
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub minimized: bool,
}

pub fn find_game_windows() -> Vec<GameWindow> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetClientRect, GetWindowTextW, IsIconic, IsWindowVisible};

    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<GameWindow>);
        if !IsWindowVisible(h).as_bool() {
            return BOOL(1);
        }
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(h, &mut buf);
        if n <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..n as usize]);
        if !is_game_title(&title) {
            return BOOL(1);
        }
        // An Explorer window of a folder "Ragnarok…", a text file in Notepad or a browser tab
        // carries the same title without being the game.
        let mut class = [0u16; 128];
        let n = GetClassNameW(h, &mut class);
        if n > 0 && !is_game_class(&String::from_utf16_lossy(&class[..n as usize])) {
            return BOOL(1);
        }
        let minimized = IsIconic(h).as_bool();
        let mut r = RECT::default();
        if GetClientRect(h, &mut r).is_err() {
            return BOOL(1);
        }
        let mut p = POINT { x: 0, y: 0 };
        let _ = ClientToScreen(h, &mut p);
        let (w, hh) = ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32);
        if !minimized && (w < 320 || hh < 240) {
            return BOOL(1);
        }
        out.push(GameWindow { hwnd: h.0 as isize, title, x: p.x, y: p.y, w, h: hh, minimized });
        BOOL(1)
    }

    let mut v: Vec<GameWindow> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// How much of each game window's client area no other window covers (0..1), from the windows
/// above it in the z-order that hide it: shown, not minimized, not cloaked (another virtual
/// desktop), not see-through (layered windows such as the tracker's panels let the game show).
/// What lies off the screens counts as covered. Sends no messages to other programs. Windows
/// not found are left out.
pub fn visible_shares(hwnds: &[isize]) -> Vec<(isize, f32)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetSystemMetrics, GetWindowLongPtrW, IsIconic, IsWindowVisible, GWL_EXSTYLE, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };

    /// Every top-level window from the front: handle and the screen area it hides (None: hides
    /// nothing).
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<(isize, Option<crate::fps::Area>)>);
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let hides = IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() && cloaked == 0 && ex & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) == 0;
        let mut r = RECT::default();
        let area = (hides && DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).is_ok())
            .then_some((r.left, r.top, r.right, r.bottom));
        out.push((h.0 as isize, area));
        BOOL(1)
    }

    let mut z: Vec<(isize, Option<crate::fps::Area>)> = Vec::new();
    let (l, t, w, h) = unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut z as *mut _ as isize));
        (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN))
    };
    // Beyond the edges of the screens.
    const FAR: i32 = 1 << 24;
    let off = [(-FAR, -FAR, FAR, t), (-FAR, t + h, FAR, FAR), (-FAR, t, l, t + h), (l + w, t, FAR, t + h)];
    hwnds
        .iter()
        .filter_map(|&id| {
            let i = z.iter().position(|(h, _)| *h == id)?;
            let h = HWND(id as *mut _);
            let mut r = RECT::default();
            let mut p = POINT { x: 0, y: 0 };
            unsafe {
                if IsIconic(h).as_bool() || GetClientRect(h, &mut r).is_err() || !ClientToScreen(h, &mut p).as_bool() {
                    return Some((id, 0.0));
                }
            }
            let area = (p.x, p.y, p.x + r.right - r.left, p.y + r.bottom - r.top);
            let above: Vec<crate::fps::Area> = z[..i].iter().filter_map(|(_, a)| *a).chain(off).collect();
            Some((id, crate::fps::visible_share(area, &above)))
        })
        .collect()
}

/// A game window's client area on the desktop. The process is per-monitor DPI aware, so these
/// are physical screen pixels on every monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientArea {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Minimized or hidden: nothing of it is on the screen.
    pub minimized: bool,
}

/// The window in front (the one the player works in). Read-only.
pub fn foreground() -> Option<isize> {
    let h = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    (!h.0.is_null()).then_some(h.0 as isize)
}

/// Whether Windows counts the game window as not responding ("Keine Rückmeldung": its thread
/// took no messages for several seconds). Read-only: `IsHungAppWindow` asks the window manager
/// and sends nothing to the game.
pub fn not_responding(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsHungAppWindow;
    unsafe { IsHungAppWindow(HWND(hwnd as *mut _)).as_bool() }
}

/// The process of a game window: its id and when it started (FILETIME ticks). Together they name
/// one run of the game: an id Windows hands out again belongs to a process started later. Read-only.
pub fn window_process(hwnd: isize) -> Option<(u32, u64)> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let t = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(process);
        t.ok()?;
        Some((pid, ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64))
    }
}

/// Seconds since the player last pressed a key or moved or clicked the mouse, anywhere on this
/// desktop (`GetLastInputInfo`). Read-only, no hook: Windows keeps that time anyway.
pub fn input_idle_secs() -> Option<f64> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut info).as_bool() {
            return None;
        }
        // Both are milliseconds since the start, wrapping after 49 days.
        Some(GetTickCount().wrapping_sub(info.dwTime) as f64 / 1000.0)
    }
}

/// Where the client area of the game window `hwnd` lies right now; `None` once it is gone.
/// Read-only: these calls only ask the window manager, nothing is sent to the game window.
pub fn client_area(hwnd: isize) -> Option<ClientArea> {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindow, IsWindowVisible};

    unsafe {
        let h = HWND(hwnd as *mut _);
        if !IsWindow(Some(h)).as_bool() {
            return None;
        }
        let minimized = IsIconic(h).as_bool() || !IsWindowVisible(h).as_bool();
        let mut r = RECT::default();
        GetClientRect(h, &mut r).ok()?;
        let mut p = POINT { x: 0, y: 0 };
        if !ClientToScreen(h, &mut p).as_bool() {
            return None;
        }
        Some(ClientArea { x: p.x, y: p.y, w: (r.right - r.left).max(0) as u32, h: (r.bottom - r.top).max(0) as u32, minimized })
    }
}

/// Whether the screen area `(x, y, w, h)` inside the game window `hwnd` shows something else
/// than the game: another program's window in front of it, the tracker's main window, or no
/// game at all (off the screen, on another virtual desktop).
///
/// Asks Windows which window a mouse click would reach at the corners and the centre of the
/// area (`WindowFromPoint`), so its own rules decide what is in front: hidden, cloaked and
/// click-through windows are skipped by Windows itself, which covers the tracker's panels on the
/// game windows and the click-through overlays of other programs (Discord, GeForce). The
/// tracker's own overview (always on top, ours) is ignored, as are windows of the game's own
/// process and the stand-in Windows shows for a client that stopped responding (the panel then
/// tells that the client hangs). Read-only: `WindowFromPoint` sends nothing to windows of other
/// threads, and neither do the queries about the window found.
pub fn area_covered(hwnd: isize, (x, y, w, h): (i32, i32, u32, u32)) -> bool {
    // A few pixels inside, so a neighbour's invisible resize border (part of its window for
    // Windows) does not count.
    const INSET: i32 = 4;
    let (x0, y0) = (x + INSET, y + INSET);
    let (x1, y1) = ((x + w as i32 - 1 - INSET).max(x0), (y + h as i32 - 1 - INSET).max(y0));
    let points = [(x0, y0), (x1, y0), (x0, y1), (x1, y1), ((x0 + x1) / 2, (y0 + y1) / 2)];
    points.iter().any(|&p| other_at(hwnd, p, false))
}

/// Whether a picture of the screen area `(x, y, w, h)` inside the game window `hwnd`, read from
/// the visible screen, shows another window than the game somewhere: as `area_covered`, on a
/// grid of 7 x 7 points, and the tracker's own windows count too (they are in the screen's
/// picture, and its overview names other characters' lost connections). Read-only.
pub fn area_shows_other(hwnd: isize, (x, y, w, h): (i32, i32, u32, u32)) -> bool {
    const INSET: i32 = 4;
    const STEPS: i32 = 6;
    let (x0, y0) = (x + INSET, y + INSET);
    let (dx, dy) = ((w as i32 - 1 - 2 * INSET).max(0), (h as i32 - 1 - 2 * INSET).max(0));
    (0..=STEPS).any(|i| (0..=STEPS).any(|j| other_at(hwnd, (x0 + dx * i / STEPS, y0 + dy * j / STEPS), true)))
}

/// Whether a mouse click at the screen point `p` would reach something else than the game
/// window `hwnd` (`WindowFromPoint`, see `area_covered`): windows of the game's own process and
/// the stand-in for a client that stopped responding are the game; the tracker's own windows on
/// top are not counted unless `own_counts`.
fn other_at(hwnd: isize, (px, py): (i32, i32), own_counts: bool) -> bool {
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetClassNameW, GetWindowLongPtrW, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT, GWL_EXSTYLE, WS_EX_TOPMOST,
    };

    let own = std::process::id();
    unsafe {
        let game = HWND(hwnd as *mut _);
        let at = WindowFromPoint(POINT { x: px, y: py });
        if at.is_invalid() {
            return true;
        }
        let top = GetAncestor(at, GA_ROOT);
        let top = if top.is_invalid() { at } else { top };
        if top == game {
            return false;
        }
        let (mut game_pid, mut pid) = (0u32, 0u32);
        GetWindowThreadProcessId(game, Some(&mut game_pid));
        GetWindowThreadProcessId(top, Some(&mut pid));
        if game_pid != 0 && pid == game_pid {
            return false;
        }
        if !own_counts && pid == own && GetWindowLongPtrW(top, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 {
            return false;
        }
        let mut class = [0u16; 16];
        let n = GetClassNameW(top, &mut class);
        !(n > 0 && String::from_utf16_lossy(&class[..n as usize]) == "Ghost")
    }
}

/// Whether a window titled `title` may be the game: "Ragnarok…", and none of the programs that
/// show such a title for something else: browsers, Explorer, Discord, editors, and video players
/// with a recording of the game. A recording keeps the game window's name ("Ragnarok _ Zero
/// Global 2026-10-18 21-29-41.mp4"); on 18./19.10.2026 one PC's tracker took VLC playing one for a
/// client, read nothing in it and sent it as "nicht im Spiel" three times.
pub fn is_game_title(title: &str) -> bool {
    const OTHERS: [&str; 14] = ["chrome", "firefox", "edge", "explorer", "opera", "brave", "discord", "visual studio", "notepad", "claude", "vlc", "media player", "mpv", "potplayer"];
    const VIDEOS: [&str; 8] = [".mp4", ".mkv", ".avi", ".mov", ".wmv", ".webm", ".flv", ".ts"];
    let t = title.to_lowercase();
    let other = OTHERS.iter().any(|o| t.contains(o));
    let video = t.split_whitespace().any(|w| VIDEOS.iter().any(|e| w.ends_with(e)));
    t.starts_with("ragnarok") && !other && !video
}

/// Window classes of programs that show a "Ragnarok…" title without being the game: Explorer,
/// Notepad, Chromium and Electron apps (Chrome, Edge, Discord, VS Code), Firefox, Store apps,
/// consoles and terminals, Qt programs (VLC: "Qt5QWindowIcon", by Qt version "Qt5152QWindowIcon"
/// or "Qt6…"), and the stand-in Windows puts in front of a client that stopped responding
/// ("Ghost": the game's title, later with "(Keine Rückmeldung)"; the hung window itself stays
/// shown behind it).
pub fn is_game_class(class: &str) -> bool {
    const OTHERS: [&str; 10] = [
        "Ghost",
        "CabinetWClass",
        "ExploreWClass",
        "Notepad",
        "Chrome_WidgetWin_1",
        "MozillaWindowClass",
        "ApplicationFrameWindow",
        "ConsoleWindowClass",
        "CASCADIA_HOSTING_WINDOW_CLASS",
        "Window Class",
    ];
    let qt = class.starts_with("Qt") && class.ends_with("QWindowIcon");
    !qt && !OTHERS.iter().any(|o| class.eq_ignore_ascii_case(o))
}

/// How Windows presents the game window `hwnd`: whether it bitmap-stretches it (display scaling
/// for a program that is not DPI aware) and whether a Direct3D program holds the screen in
/// exclusive fullscreen with this window covering its monitor. In both cases the capture cannot
/// be read (see `display`). `None` if the window is gone.
pub fn display_state(hwnd: isize) -> Option<crate::display::WindowState> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::HiDpi::{
        GetAwarenessFromDpiAwarenessContext, GetDpiForMonitor, GetDpiForWindow, GetWindowDpiAwarenessContext, DPI_AWARENESS_PER_MONITOR_AWARE, MDT_EFFECTIVE_DPI,
    };
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    unsafe {
        let h = HWND(hwnd as *mut _);
        let mut rect = RECT::default();
        GetWindowRect(h, &mut rect).ok()?;
        let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        // A DPI-unaware window works at 96 DPI (a system-aware one at the system DPI) and is
        // stretched to the monitor's DPI; a per-monitor-aware one draws at the monitor's DPI.
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        let monitor_dpi = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).map_or(0, |_| dpi_x);
        let window_dpi = GetDpiForWindow(h);
        let per_monitor = GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(h)) == DPI_AWARENESS_PER_MONITOR_AWARE;
        let stretch = if per_monitor || monitor_dpi == 0 || window_dpi == 0 { 1.0 } else { monitor_dpi as f32 / window_dpi as f32 };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let covers_monitor = GetMonitorInfoW(monitor, &mut info).as_bool() && rect == info.rcMonitor;
        let d3d_fullscreen = SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN);
        Some(crate::display::WindowState { stretch, exclusive_fullscreen: covers_monitor && d3d_fullscreen, dpi: window_dpi, monitor_dpi })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stand_in_for_a_hung_client_is_no_game_window() {
        // Measured 16.10.2026 on Windows 11: 5 s after a window stops taking messages, Windows
        // shows a window of class "Ghost" with the same title in front of it.
        assert!(!is_game_class("Ghost"));
        assert!(!is_game_class("Chrome_WidgetWin_1"));
        assert!(is_game_class("Ragnarok"));
    }

    /// VLC playing a recording of the game: the recording keeps the game window's name, the
    /// player's title starts with it. Neither title nor class is the game's; the game's own
    /// titles stay.
    #[test]
    fn a_video_player_with_a_recording_is_no_game_window() {
        for title in [
            "Ragnarok _ Zero Global 2026-10-18 21-29-41.mp4 - VLC media player",
            "Ragnarok _ Zero Global 2026-10-18 21-29-41.mp4",
            "Ragnarok Zero Global.mkv - mpv",
            "Ragnarok : Zero Global - Media Player",
        ] {
            assert!(!is_game_title(title), "{title}");
        }
        for title in ["Ragnarok : Zero Global", "Ragnarok", "Ragnarok : Zero Global (Keine Rückmeldung)"] {
            assert!(is_game_title(title), "{title}");
        }
        assert!(!is_game_title("Chrome - Ragnarok Zero Wiki"));
        for class in ["Qt5QWindowIcon", "Qt5152QWindowIcon", "Qt6QWindowIcon"] {
            assert!(!is_game_class(class), "{class}");
        }
    }
}
