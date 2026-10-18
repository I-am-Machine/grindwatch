//! The tracker's icon in the notification area (beside the clock). Closing the window with its
//! "×" only hides it: the tracker goes on measuring, reading stores and sending messages, and the
//! icon brings the window back (a click) or ends the tracker (right click, "Beenden").
//!
//! The icon has a thread of its own with a hidden window for the messages of the notification
//! area. That thread never touches the tracker's window (winit has to know whether it is shown);
//! it only raises `take_show`/`take_quit` and wakes the window, which acts on them itself.
//!
//! Updates, the uninstall and a newer exe taking over end a tracker for real: before they close
//! its window the way its "×" does (`shell::close_window_titled`), they set its quit event
//! (`ask_to_quit`), which `quit_asked` sees.

use crate::tr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{CreateEventW, OpenEventW, WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::Shell::{
    ExtractIconExW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NINF_KEY, NIN_BALLOONUSERCLICK, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW, FindWindowW, GetMessageW,
    GetWindowThreadProcessId, LoadIconW, PostMessageW, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem,
    TrackPopupMenuEx, TranslateMessage, HICON, IDI_APPLICATION, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_NULL, WNDCLASSW, WS_OVERLAPPED,
};

/// Class of the icon's hidden window; a second start finds the running tracker's icon by it.
const CLASS: &str = "Grindwatch.Tray";
/// The notification area tells the icon's window about clicks with this message.
const CALLBACK: u32 = WM_APP + 1;
/// A second start of the tracker posts this to the running one's icon window: show the window.
const SHOW_MSG: u32 = WM_APP + 2;
const ICON_ID: u32 = 1;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;
/// The German text of `tip`, for the tests.
#[cfg(test)]
const TIP: &str = "Grindwatch: Klicken öffnet das Fenster, Rechtsklick zum Beenden";

/// The icon's tip, in the player's language.
fn tip() -> &'static str {
    tr!("Grindwatch: Klicken öffnet das Fenster, Rechtsklick zum Beenden")
}

static SHOW: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);
/// The icon is in the notification area now (none before Explorer runs, e.g. right after logon).
static SHOWN: AtomicBool = AtomicBool::new(false);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static ICON: AtomicIsize = AtomicIsize::new(0);
/// Explorer sends this to every top-level window after it (re)started: the icons are gone then.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `s` into a fixed text field of the notification area: cut to fit with the closing 0, never
/// in the middle of a character made of two UTF-16 units.
fn fill(field: &mut [u16], s: &str) {
    let mut n = 0;
    for c in s.chars() {
        let mut buf = [0u16; 2];
        let units = c.encode_utf16(&mut buf);
        if n + units.len() + 1 > field.len() {
            break;
        }
        field[n..n + units.len()].copy_from_slice(units);
        n += units.len();
    }
    for u in &mut field[n..] {
        *u = 0;
    }
}

/// What a message of the notification area about the icon asks for.
#[derive(Debug, PartialEq, Eq)]
enum Click {
    Show,
    Menu,
}

/// The event of a callback message (version 4: in the low word of `lparam`).
fn click(lparam: isize) -> Option<Click> {
    match (lparam as u32) & 0xffff {
        e if e == NIN_SELECT || e == NIN_SELECT | NINF_KEY || e == NIN_BALLOONUSERCLICK || e == WM_LBUTTONDBLCLK => Some(Click::Show),
        WM_CONTEXTMENU => Some(Click::Menu),
        _ => None,
    }
}

/// Starts the icon (once per process). `wake` asks the window for a frame, also while it is
/// hidden; that frame then reads `take_show` and `take_quit`.
pub fn start(wake: impl Fn() + Send + Sync + 'static) {
    if WAKE.set(Box::new(wake)).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("tray".into()).spawn(run);
}

/// The icon was clicked (or the tracker started again): the window should show.
pub fn take_show() -> bool {
    SHOW.swap(false, Ordering::Relaxed)
}

/// "Beenden" was chosen at the icon.
pub fn take_quit() -> bool {
    QUIT.swap(false, Ordering::Relaxed)
}

/// The icon is in the notification area, so a hidden window can be brought back.
pub fn shown() -> bool {
    SHOWN.load(Ordering::Relaxed)
}

/// A short note from the icon (a Windows notification), without a sound.
pub fn balloon(title: &str, text: &str) {
    let Some(mut d) = data() else { return };
    d.uFlags = NIF_INFO;
    fill(&mut d.szInfoTitle, title);
    fill(&mut d.szInfo, text);
    d.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

/// Takes the icon away (the tracker ends); else it would stay until the mouse passes over it.
pub fn remove() {
    if let Some(d) = data() {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
        }
        SHOWN.store(false, Ordering::Relaxed);
    }
}

/// For a second start of the tracker: the running one shows its window by itself (it may be
/// hidden behind its icon). False when no running tracker has an icon (an older version).
pub fn show_running() -> bool {
    let class = wide(CLASS);
    unsafe {
        let Ok(h) = FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) else { return false };
        if h.is_invalid() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        // This start has the foreground (the player just started it): it may pass that on.
        let _ = AllowSetForegroundWindow(pid);
        PostMessageW(Some(h), SHOW_MSG, WPARAM(0), LPARAM(0)).is_ok()
    }
}

fn quit_event_name(pid: u32) -> Vec<u16> {
    wide(&format!("Local\\Grindwatch.Quit.{}", pid))
}

/// Asks the tracker in process `pid` to end for real when its window is closed next (an update or
/// the uninstall closes it). The event lives as long as the returned handle: close it once the
/// process has ended.
pub fn ask_to_quit(pid: u32) -> Option<HANDLE> {
    let name = quit_event_name(pid);
    unsafe { CreateEventW(None, true, true, PCWSTR(name.as_ptr())).ok() }
}

/// Another program (an update, the uninstall) asked this tracker to end (`ask_to_quit`).
pub fn quit_asked() -> bool {
    let name = quit_event_name(std::process::id());
    unsafe {
        let Ok(h) = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) else { return false };
        let set = WaitForSingleObject(h, 0) == WAIT_OBJECT_0;
        let _ = CloseHandle(h);
        set
    }
}

/// The icon's entry, as every call of the notification area names it.
fn data() -> Option<NOTIFYICONDATAW> {
    let h = WINDOW.load(Ordering::Relaxed);
    (h != 0).then(|| NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(h as *mut _),
        uID: ICON_ID,
        ..Default::default()
    })
}

fn add() {
    let Some(mut d) = data() else { return };
    d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    d.uCallbackMessage = CALLBACK;
    d.hIcon = HICON(ICON.load(Ordering::Relaxed) as *mut _);
    // In the language of the moment the icon is added (at the start, or after Explorer restarted).
    fill(&mut d.szTip, tip());
    unsafe {
        // Fails while Explorer does not run yet; its "TaskbarCreated" then brings the icon.
        if Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
            SHOWN.store(true, Ordering::Relaxed);
        }
    }
}

fn wake() {
    if let Some(w) = WAKE.get() {
        w();
    }
}

fn show() {
    SHOW.store(true, Ordering::Relaxed);
    wake();
}

fn menu(h: HWND, x: i32, y: i32) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let (open, quit) = (wide(tr!("Grindwatch öffnen")), wide(tr!("Beenden")));
        let _ = AppendMenuW(m, MF_STRING, MENU_OPEN, PCWSTR(open.as_ptr()));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, MENU_QUIT, PCWSTR(quit.as_ptr()));
        let _ = SetMenuDefaultItem(m, MENU_OPEN as u32, 0);
        // Without the foreground the menu would not close when the player clicks elsewhere.
        let _ = SetForegroundWindow(h);
        let chosen = TrackPopupMenuEx(m, (TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0, x, y, h, None).0 as usize;
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        match chosen {
            MENU_OPEN => show(),
            MENU_QUIT => {
                QUIT.store(true, Ordering::Relaxed);
                wake();
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn window_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        CALLBACK => {
            match click(lparam.0) {
                Some(Click::Show) => show(),
                // Version 4: where the menu belongs, in screen coordinates.
                Some(Click::Menu) => menu(h, (wparam.0 & 0xffff) as u16 as i16 as i32, ((wparam.0 >> 16) & 0xffff) as u16 as i16 as i32),
                None => {}
            }
            LRESULT(0)
        }
        SHOW_MSG => {
            show();
            LRESULT(0)
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            add();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}

fn run() {
    let class = wide(CLASS);
    let title = wide("Grindwatch Infobereich");
    unsafe {
        let wc = WNDCLASSW { lpfnWndProc: Some(window_proc), lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
        RegisterClassW(&wc);
        let taskbar = wide("TaskbarCreated");
        TASKBAR_CREATED.store(RegisterWindowMessageW(PCWSTR(taskbar.as_ptr())), Ordering::Relaxed);
        // A real top-level window, never shown: a message-only one would not hear "TaskbarCreated".
        let Ok(h) = CreateWindowExW(WINDOW_EX_STYLE(0), PCWSTR(class.as_ptr()), PCWSTR(title.as_ptr()), WS_OVERLAPPED, 0, 0, 0, 0, None, None, None, None)
        else {
            return;
        };
        WINDOW.store(h.0 as isize, Ordering::Relaxed);
        // The small icon of the exe (the one in its resources), else the plain program icon.
        let mut small = HICON::default();
        let exe = std::env::current_exe().ok().map(|p| wide(&p.to_string_lossy()));
        let found = exe.is_some_and(|e| ExtractIconExW(PCWSTR(e.as_ptr()), 0, None, Some(&mut small), 1) > 0 && !small.is_invalid());
        if !found {
            small = LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
        }
        ICON.store(small.0 as isize, Ordering::Relaxed);
        add();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_cut_to_the_field_with_the_closing_zero() {
        let mut f = [7u16; 8];
        fill(&mut f, "öffnen");
        assert_eq!(String::from_utf16(&f[..6]).unwrap(), "öffnen");
        assert_eq!(&f[6..], &[0, 0]);
        let mut f = [7u16; 5];
        fill(&mut f, "Beenden");
        assert_eq!(String::from_utf16(&f[..4]).unwrap(), "Been");
        assert_eq!(f[4], 0);
        // A character of two units does not fit into the last free unit: it is left out whole.
        let mut f = [7u16; 4];
        fill(&mut f, "ab😀");
        assert_eq!(&f, &[b'a' as u16, b'b' as u16, 0, 0]);
        // The tip and the note fit their fields.
        assert!(TIP.encode_utf16().count() < 128);
    }

    #[test]
    fn the_tip_fits_its_field_in_every_language() {
        use crate::i18n::{tr_in, Lang};
        // The constant is the text of `tip`: it has translations.
        assert!(tr_in(Lang::En, TIP) != TIP);
        for l in Lang::ALL {
            let t = tr_in(l, TIP);
            assert!(t.encode_utf16().count() < 128, "{t}");
        }
    }

    #[test]
    fn clicks_on_the_icon() {
        assert_eq!(click(NIN_SELECT as isize), Some(Click::Show));
        assert_eq!(click((NIN_SELECT | NINF_KEY) as isize), Some(Click::Show));
        assert_eq!(click(NIN_BALLOONUSERCLICK as isize), Some(Click::Show));
        // The icon's id in the high word changes nothing.
        assert_eq!(click(((ICON_ID << 16) | WM_CONTEXTMENU) as isize), Some(Click::Menu));
        // Mouse moves and pop-ups say nothing.
        assert_eq!(click(0x200), None);
    }

    #[test]
    fn the_quit_event_is_seen_by_its_process_only() {
        assert!(!quit_asked());
        let other = ask_to_quit(std::process::id().wrapping_add(1_000_000)).unwrap();
        assert!(!quit_asked(), "another process's event");
        let own = ask_to_quit(std::process::id()).unwrap();
        assert!(quit_asked());
        unsafe {
            let _ = CloseHandle(own);
            let _ = CloseHandle(other);
        }
        assert!(!quit_asked(), "gone with its last handle");
    }
}
