use crate::{tr, trf};
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, FlashWindowEx, GetWindowRect, IsIconic, MessageBoxW, PostMessageW, SetForegroundWindow, WM_CLOSE, ShowWindowAsync, FLASHWINFO,
    FLASHW_ALL, FLASHW_TIMERNOFG, MB_ICONERROR, MB_ICONEXCLAMATION, MB_ICONINFORMATION, MB_OK, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL,
};

pub const APP_NAME: &str = "Grindwatch";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Entry in Settings > Apps > Installed apps (per user, no admin rights).
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Grindwatch";
/// Window class of every winit window (eframe sets no other): together with the title it tells the
/// tracker apart from an Explorer window showing a folder of the same name.
const WINDOW_CLASS: &str = "Window Class";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn set_dpi_aware() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Writes `--selftest` and similar output to the console the tracker was started from. False when
/// there is none (started from Explorer or the Settings app).
pub fn attach_console() -> bool {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS).is_ok() }
}

/// A plain Windows message box, for the moments the tracker has no window of its own: it could
/// not start, or it was removed from the Settings app.
pub fn message_box(title: &str, text: &str, error: bool) {
    let (t, c) = (HSTRING::from(text), HSTRING::from(title));
    unsafe {
        let _ = MessageBoxW(None, &t, &c, MB_OK | if error { MB_ICONERROR } else { MB_ICONINFORMATION });
    }
}

/// Opens a page of the Windows Settings app (`ms-settings:` URI) or a folder in Explorer.
pub fn open(target: &str) {
    let t = HSTRING::from(target);
    unsafe {
        let _ = ShellExecuteW(None, &HSTRING::from("open"), &t, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// The work area (screen without the taskbar) of the main monitor in logical points, the way the
/// tracker window opens there.
pub fn work_area() -> Option<crate::setup::Area> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    unsafe {
        let mut r = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()?;
        let monitor = MonitorFromPoint(POINT { x: r.left, y: r.top }, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let s = dx.max(96) as f32 / 96.0;
        let (w, h) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
        (w > 0.0 && h > 0.0).then(|| crate::setup::Area { x: r.left as f32 / s, y: r.top as f32 / s, w: w / s, h: h / s })
    }
}

/// FILEVERSION (major, minor, patch) of an exe, from its version resource.
pub fn file_version(path: &Path) -> Option<crate::setup::Version> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
    let name = HSTRING::from(path.as_os_str());
    unsafe {
        let size = GetFileVersionInfoSizeW(&name, None);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        GetFileVersionInfoW(&name, None, size, buf.as_mut_ptr() as *mut _).ok()?;
        let mut info: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if !VerQueryValueW(buf.as_ptr() as *const _, &HSTRING::from("\\"), &mut info, &mut len).as_bool()
            || info.is_null()
            || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let fi = &*(info as *const VS_FIXEDFILEINFO);
        Some((fi.dwFileVersionMS >> 16, fi.dwFileVersionMS & 0xffff, fi.dwFileVersionLS >> 16))
    }
}

/// Lists the installed tracker in Settings > Apps > Installed apps, so it can be removed there
/// like any other program (that runs `--uninstall`).
pub fn set_uninstall_entry(exe: &Path, version: &str) -> Result<(), String> {
    let key = wide(UNINSTALL_KEY);
    let exe_s = exe.display().to_string();
    let size_kb = std::fs::metadata(exe).map_or(0, |m| (m.len() / 1024) as u32);
    let dir = exe.parent().map(|d| d.display().to_string()).unwrap_or_default();
    let strings = [
        ("DisplayName", APP_NAME.to_string()),
        ("DisplayVersion", version.to_string()),
        ("Publisher", "I-Am-Machine".to_string()),
        ("DisplayIcon", format!("{},0", exe_s)),
        ("InstallLocation", dir),
        ("UninstallString", format!("\"{}\" --uninstall", exe_s)),
        ("QuietUninstallString", format!("\"{}\" --uninstall", exe_s)),
    ];
    unsafe {
        for (name, value) in strings {
            let (n, v) = (wide(name), wide(&value));
            RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(n.as_ptr()), REG_SZ.0, Some(v.as_ptr() as *const _), (v.len() * 2) as u32)
                .ok()
                .map_err(|e| format!("Eintrag unter Apps: {}", e))?;
        }
        for (name, value) in [("NoModify", 1u32), ("NoRepair", 1u32), ("EstimatedSize", size_kb)] {
            let n = wide(name);
            RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(n.as_ptr()), REG_DWORD.0, Some(&value as *const u32 as *const _), 4)
                .ok()
                .map_err(|e| format!("Eintrag unter Apps: {}", e))?;
        }
    }
    Ok(())
}

pub fn remove_uninstall_entry() {
    let key = wide(UNINSTALL_KEY);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
    }
}

/// The tracker's own top-level window (title and winit class), if one is open.
fn tracker_window() -> Option<HWND> {
    window_titled(APP_NAME)
}

/// A winit top-level window with exactly this title.
fn window_titled(title: &str) -> Option<HWND> {
    let (class, title) = (wide(WINDOW_CLASS), wide(title));
    unsafe {
        let h = FindWindowW(PCWSTR(class.as_ptr()), PCWSTR(title.as_ptr())).ok()?;
        (!h.is_invalid()).then_some(h)
    }
}

pub fn autostart_command(exe: &Path) -> String {
    format!("\"{}\" --autostart", exe.display())
}

pub fn get_autostart() -> Option<String> {
    reg_string(RUN_KEY, APP_NAME)
}

/// A string value under HKEY_CURRENT_USER, if there is one.
fn reg_string(key: &str, value: &str) -> Option<String> {
    let key = wide(key);
    let val = wide(value);
    unsafe {
        let mut size: u32 = 0;
        let r = RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(val.as_ptr()), RRF_RT_REG_SZ, None, None, Some(&mut size));
        if r.is_err() || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize + 1) / 2];
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        );
        if r.is_err() {
            return None;
        }
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

pub fn set_autostart(enable: bool, exe: &Path) -> Result<(), String> {
    let key = wide(RUN_KEY);
    let val = wide(APP_NAME);
    unsafe {
        if enable {
            let data = wide(&autostart_command(exe));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(val.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr() as *const _),
                (data.len() * 2) as u32,
            )
            .ok()
            .map_err(|e| format!("Autostart setzen: {}", e))
        } else {
            let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(val.as_ptr()));
            if r.is_ok() || get_autostart().is_none() {
                Ok(())
            } else {
                Err(trf!("Autostart entfernen: {}", format!("{:?}", r)))
            }
        }
    }
}

pub fn start_menu_dir() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs"))
}

pub fn shortcut_path() -> Option<PathBuf> {
    start_menu_dir().map(|d| d.join(format!("{}.lnk", APP_NAME)))
}

fn with_com<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    std::thread::spawn(move || unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = f();
        if init.is_ok() {
            CoUninitialize();
        }
        r
    })
    .join()
    .map_err(|_| "COM-Thread abgestürzt".to_string())?
}

pub fn create_shortcut(exe: &Path, lnk: &Path, args: &str) -> Result<(), String> {
    let exe = exe.to_path_buf();
    let lnk = lnk.to_path_buf();
    let args = args.to_string();
    with_com(move || unsafe {
        let e = |x: windows::core::Error| format!("Verknüpfung: {}", x);
        if let Some(dir) = lnk.parent() {
            std::fs::create_dir_all(dir).map_err(|x| x.to_string())?;
        }
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(e)?;
        let exe_h = HSTRING::from(exe.as_os_str());
        link.SetPath(&exe_h).map_err(e)?;
        if let Some(dir) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str())).map_err(e)?;
        }
        link.SetArguments(&HSTRING::from(args.as_str())).map_err(e)?;
        link.SetIconLocation(&exe_h, 0).map_err(e)?;
        link.SetDescription(&HSTRING::from(tr!("EXP pro Stunde für Ragnarok Zero Global"))).map_err(e)?;
        let pf: IPersistFile = link.cast().map_err(e)?;
        pf.Save(&HSTRING::from(lnk.as_os_str()), true).map_err(e)?;
        Ok(())
    })
}

pub fn ensure_start_menu(exe: &Path) -> Result<PathBuf, String> {
    let lnk = shortcut_path().ok_or("APPDATA nicht gesetzt")?;
    create_shortcut(exe, &lnk, "")?;
    Ok(lnk)
}

pub fn remove_start_menu() {
    if let Some(p) = shortcut_path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Whether the old versions (named "RO EXP Tracker") left autostart, Start-menu entry or the
/// entry under Apps on this PC.
pub fn legacy_registered() -> bool {
    let old = crate::legacy::OLD_APP_NAME;
    reg_string(RUN_KEY, old).is_some()
        || reg_string(&legacy_uninstall_key(), "DisplayName").is_some()
        || start_menu_dir().is_some_and(|d| d.join(format!("{}.lnk", old)).exists())
}

/// Removes autostart, Start-menu entry and the entry under Apps of the old versions.
pub fn remove_legacy_registrations() {
    let old = crate::legacy::OLD_APP_NAME;
    let (key, val, uninstall) = (wide(RUN_KEY), wide(old), wide(&legacy_uninstall_key()));
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(val.as_ptr()));
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(uninstall.as_ptr()));
    }
    if let Some(d) = start_menu_dir() {
        let _ = std::fs::remove_file(d.join(format!("{}.lnk", old)));
    }
}

fn legacy_uninstall_key() -> String {
    format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}", crate::legacy::OLD_DIR_NAME)
}

pub fn single_instance() -> bool {
    unsafe {
        let name = wide("Local\\Grindwatch.SingleInstance");
        let h = CreateMutexW(None, true, PCWSTR(name.as_ptr()));
        let already = GetLastError() == ERROR_ALREADY_EXISTS;
        let _ = h;
        !already
    }
}

/// The exe of the tracker that is running already (its window's process), if one runs.
/// The exe of the tracker that runs already (not this process), and when that process started.
pub fn running_instance() -> Option<(PathBuf, std::time::SystemTime)> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let h = tracker_window()?;
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len);
        let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let t = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(process);
        r.ok()?;
        t.ok()?;
        // FILETIME: 100 ns steps since 1601-01-01.
        let ticks = ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64;
        let unix = ticks.checked_sub(116_444_736_000_000_000)? / 10;
        let started = std::time::UNIX_EPOCH + std::time::Duration::from_micros(unix);
        Some((PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])), started))
    }
}

pub fn focus_existing() {
    // It may be hidden behind its icon in the notification area: it shows itself then (winit
    // has to know its window is shown), and this start, which has the foreground, puts it in
    // front once it is there.
    if super::tray::show_running() {
        let t0 = std::time::Instant::now();
        while t0.elapsed() < std::time::Duration::from_secs(3) {
            if let Some(h) = tracker_window() {
                if unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() } {
                    unsafe {
                        let _ = SetForegroundWindow(h);
                    }
                    return;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        return;
    }
    unsafe {
        if let Some(h) = tracker_window() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
    }
}

#[derive(Clone, Copy)]
pub struct Window(pub isize);

unsafe impl Send for Window {}

pub fn own_window() -> Option<Window> {
    // Only the tracker's own window: never fall back to whatever has the focus (that would be
    // a game client, and flashing it toggles its activation).
    tracker_window().map(|h| Window(h.0 as isize))
}

pub fn minimize(w: Window) {
    unsafe {
        let _ = ShowWindowAsync(HWND(w.0 as *mut _), SW_MINIMIZE);
    }
}

pub fn restore(w: Window) {
    unsafe {
        let h = HWND(w.0 as *mut _);
        let _ = ShowWindowAsync(h, SW_RESTORE);
        let _ = SetForegroundWindow(h);
    }
}

/// Not shown at all (hidden, not just minimized or covered).
pub fn hidden(w: Window) -> bool {
    unsafe { !windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(HWND(w.0 as *mut _)).as_bool() }
}

/// Into the foreground, as it is (its size and whether it is shown stay winit's business).
pub fn to_front(w: Window) {
    unsafe {
        let _ = SetForegroundWindow(HWND(w.0 as *mut _));
    }
}

pub fn flash(w: Window) {
    unsafe {
        let fi = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd: HWND(w.0 as *mut _),
            dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
            uCount: 0,
            dwTimeout: 0,
        };
        let _ = FlashWindowEx(&fi);
    }
}

pub fn beep() {
    unsafe {
        let _ = MessageBeep(MB_ICONEXCLAMATION);
    }
}

/// Plays a WAV file held in memory without waiting for it (ends a sound of the tracker still
/// playing). Windows reads the bytes while it plays them, hence `'static`.
pub fn play_wav(wav: &'static [u8]) {
    unsafe {
        let _ = PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

pub fn window_rect(w: Window) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let h = HWND(w.0 as *mut _);
        if IsIconic(h).as_bool() {
            return None;
        }
        let mut r = windows::Win32::Foundation::RECT::default();
        GetWindowRect(h, &mut r).ok()?;
        Some((r.left, r.top, r.right, r.bottom))
    }
}

/// Closes a tracker that is already running (an update replaces it). Returns whether there was one.
pub fn close_running_instance(timeout: std::time::Duration) -> bool {
    close_window_titled(APP_NAME, timeout)
}

/// Closes the winit window with this title the way its close button does, and waits until its
/// process has ended (it saves its files on the way out), at most `timeout` in all. Returns
/// whether there was such a window. The tracker is told first that this close ends it: its
/// "×" alone only hides the window (`tray`).
pub fn close_window_titled(title: &str, timeout: std::time::Duration) -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let t0 = std::time::Instant::now();
    let mut found = false;
    let mut processes: Vec<HANDLE> = Vec::new();
    let mut quit_events: Vec<HANDLE> = Vec::new();
    unsafe {
        while t0.elapsed() < timeout {
            match window_titled(title) {
                Some(h) => {
                    found = true;
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(h, Some(&mut pid));
                    if pid != 0 && pid != std::process::id() && processes.is_empty() {
                        if let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                            processes.push(p);
                        }
                        quit_events.extend(super::tray::ask_to_quit(pid));
                    }
                    let _ = PostMessageW(Some(h), WM_CLOSE, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                None => break,
            }
        }
        for p in processes {
            let left = timeout.saturating_sub(t0.elapsed()).max(std::time::Duration::from_millis(500));
            let _ = WaitForSingleObject(p, left.as_millis() as u32);
            let _ = CloseHandle(p);
        }
        for e in quit_events {
            let _ = CloseHandle(e);
        }
    }
    if found {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    found
}

/// Puts a copy of the running exe at `dst`. The copy is written as a new file of the program
/// (like an installer does), and checked. A tracker still running from `dst` cannot be
/// overwritten but can be renamed: it is set aside as `Grindwatch.old` and removed on a
/// later start.
pub fn install_copy(src: &Path, dst: &Path) -> Result<(), String> {
    let err = |what: &str, e: std::io::Error| format!("{}: {}", what, e);
    let dir = dst.parent().ok_or("Zielordner fehlt")?;
    std::fs::create_dir_all(dir).map_err(|e| err("Ordner anlegen", e))?;
    let bytes = std::fs::read(src).map_err(|e| err("Programm lesen", e))?;
    let tmp = dst.with_extension("neu");
    std::fs::write(&tmp, &bytes).map_err(|e| err("Kopie schreiben", e))?;
    if std::fs::read(&tmp).map_or(true, |b| b != bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err("Kopie fehlerhaft".into());
    }
    if std::fs::rename(&tmp, dst).is_ok() {
        return Ok(());
    }
    let old = crate::setup::old_exe(dst);
    let _ = std::fs::remove_file(&old);
    let r = std::fs::rename(dst, &old).and_then(|_| std::fs::rename(&tmp, dst));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.map_err(|e| err("Programm ersetzen", e))
}

/// Removes the installed exe (and its folder, if nothing else is in it). The running exe cannot
/// delete itself; it moves to the temp folder instead, which Windows cleans up.
pub fn remove_installed(installed: &Path, running_from_it: bool) -> Result<(), String> {
    let _ = std::fs::remove_file(crate::setup::old_exe(installed));
    if installed.exists() {
        if running_from_it {
            let temp = std::env::temp_dir();
            let _ = std::env::set_current_dir(&temp);
            let parked = temp.join(format!("Grindwatch-entfernt-{}.exe", std::process::id()));
            std::fs::rename(installed, &parked).map_err(|e| format!("{}: {}", installed.display(), e))?;
        } else {
            std::fs::remove_file(installed).map_err(|e| format!("{}: {}", installed.display(), e))?;
        }
    }
    if let Some(dir) = installed.parent() {
        // Only an empty folder goes; anything the user put there stays.
        let _ = std::fs::remove_dir(dir);
    }
    Ok(())
}
