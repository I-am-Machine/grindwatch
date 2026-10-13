//! Where the tracker lives on a PC and where its window opens. Only decisions, no file or system
//! access: the Windows side (`win::shell`) carries them out.
//!
//! Started from anywhere (Downloads, a USB stick, straight out of a zip), the tracker copies itself
//! to `%LOCALAPPDATA%\Programs\Grindwatch` (the per-user programs folder, no admin rights) and
//! runs from there, so the Start-menu entry and the autostart never point to a file that is moved,
//! deleted or emptied with the temp folder. A newer exe started later replaces the installed one;
//! an older one starts the installed one instead.

use std::path::{Path, PathBuf};

pub const DIR_NAME: &str = "Grindwatch";
pub const EXE_NAME: &str = "Grindwatch.exe";

/// (major, minor, patch).
pub type Version = (u32, u32, u32);

/// The exe in the per-user programs folder under `local_app_data`.
pub fn install_exe(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Programs").join(DIR_NAME).join(EXE_NAME)
}

/// The previous exe, set aside while it was still running during an update.
pub fn old_exe(installed: &Path) -> PathBuf {
    installed.with_extension("old")
}

/// Windows paths: case-insensitive, either slash.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// Started from a place that is emptied again: the temp folder (Explorer and archive tools
/// extract a program started from inside a zip there) or a zip itself.
pub fn is_temporary(path: &Path) -> bool {
    let p = path.to_string_lossy().replace('/', "\\").to_lowercase();
    p.contains("\\temp\\") || p.contains("\\tmp\\") || p.contains(".zip\\")
}

pub fn parse_version(s: &str) -> Option<Version> {
    let mut it = s.trim().split('.').map(|p| p.trim().parse::<u32>());
    let v = (it.next()?.ok()?, it.next().unwrap_or(Ok(0)).ok()?, it.next().unwrap_or(Ok(0)).ok()?);
    Some(v)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Keep running from where it was started.
    RunHere,
    /// Copy this exe to the programs folder (over an installed one when `replace`) and run it there.
    Install { replace: bool },
    /// The installed exe is newer or the same: run that one.
    StartInstalled,
}

/// What to do at start. `installed` is the version of the exe already in the programs folder
/// (`None`: there is none), `same_content` whether it is byte for byte this exe.
pub fn plan(current: &Path, target: Option<&Path>, current_version: Version, installed: Option<Version>, same_content: bool) -> Plan {
    let Some(target) = target else { return Plan::RunHere };
    if same_path(current, target) {
        return Plan::RunHere;
    }
    match installed {
        None => Plan::Install { replace: false },
        Some(v) if v > current_version || same_content => Plan::StartInstalled,
        Some(_) => Plan::Install { replace: true },
    }
}

/// Whether the Start-menu entry and the autostart may point to the running exe: the installed
/// copy, or (no programs folder known) any place that is not emptied again.
pub fn may_register(current: &Path, target: Option<&Path>) -> bool {
    match target {
        Some(t) => same_path(current, t),
        None => !is_temporary(current),
    }
}

/// A rectangle in logical points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Inner size and outer position (logical points) of the tracker window when it opens: the
/// wanted size shrunk to the work area (the screen without the taskbar) including the window
/// frame (`frame`: total width of the side borders, total height of title bar and borders), never
/// below `min`, a little away from the top-left corner. A 520x1000 window does not fit a 1366x768
/// laptop or a full-HD screen at 150 % scaling (1280x688 points of work area).
pub fn initial_window(work: Area, want: (f32, f32), min: (f32, f32), frame: (f32, f32)) -> ((f32, f32), (f32, f32)) {
    const GAP: f32 = 24.0;
    let w = want.0.min(work.w - frame.0 - 2.0 * 8.0).max(min.0);
    let h = want.1.min(work.h - frame.1 - 2.0 * 8.0).max(min.1);
    let x = work.x + (work.w - w - frame.0).clamp(0.0, GAP);
    let y = work.y + ((work.h - h - frame.1) / 2.0).clamp(0.0, GAP);
    ((w, h), (x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1: Version = (1, 0, 0);

    #[test]
    fn install_location() {
        let local = Path::new(r"C:\Users\Jürgen\AppData\Local");
        let t = install_exe(local);
        assert_eq!(t, Path::new(r"C:\Users\Jürgen\AppData\Local").join("Programs").join("Grindwatch").join("Grindwatch.exe"));
        assert!(same_path(&t, Path::new(r"c:\users\JÜRGEN\appdata\local\programs\grindwatch\grindwatch.exe")));
        assert!(same_path(Path::new("C:/A/b/"), Path::new(r"c:\a\B")));
        assert!(!same_path(Path::new(r"C:\A\b.exe"), Path::new(r"C:\A\c.exe")));
        assert_eq!(old_exe(&t).file_name().unwrap(), "Grindwatch.old");
    }

    #[test]
    fn temporary_places() {
        assert!(is_temporary(Path::new(r"C:\Users\Jürgen\AppData\Local\Temp\Temp1_Grindwatch.zip\Grindwatch.exe")));
        assert!(is_temporary(Path::new(r"C:\Users\x\AppData\Local\Temp\7zO8A3.tmp\Grindwatch.exe")));
        assert!(is_temporary(Path::new(r"D:\Downloads\Grindwatch.zip\Grindwatch.exe")));
        assert!(!is_temporary(Path::new(r"C:\Users\x\Downloads\Grindwatch.exe")));
        assert!(!is_temporary(Path::new(r"C:\Users\x\Downloads\Templates\Grindwatch.exe")));
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("1.0.0"), Some((1, 0, 0)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version(" 2.10.3 "), Some((2, 10, 3)));
        assert_eq!(parse_version("x"), None);
        assert!((1, 10, 0) > (1, 9, 9));
    }

    #[test]
    fn start_plans() {
        let target = Path::new(r"C:\Users\x\AppData\Local\Programs\Grindwatch\Grindwatch.exe");
        let dl = Path::new(r"C:\Users\x\Downloads\Grindwatch.exe");
        assert_eq!(plan(target, Some(target), V1, Some(V1), true), Plan::RunHere, "already installed");
        assert_eq!(plan(dl, None, V1, None, false), Plan::RunHere, "no programs folder known");
        assert_eq!(plan(dl, Some(target), V1, None, false), Plan::Install { replace: false }, "first start");
        assert_eq!(plan(dl, Some(target), (1, 1, 0), Some(V1), false), Plan::Install { replace: true }, "update");
        assert_eq!(plan(dl, Some(target), V1, Some(V1), false), Plan::Install { replace: true }, "rebuilt same version");
        assert_eq!(plan(dl, Some(target), V1, Some(V1), true), Plan::StartInstalled, "the same file again");
        assert_eq!(plan(dl, Some(target), V1, Some((1, 2, 0)), false), Plan::StartInstalled, "an older download never downgrades");
    }

    #[test]
    fn registration_only_for_lasting_places() {
        let target = Path::new(r"C:\Users\x\AppData\Local\Programs\Grindwatch\Grindwatch.exe");
        let dl = Path::new(r"C:\Users\x\Downloads\Grindwatch.exe");
        assert!(may_register(target, Some(target)));
        assert!(!may_register(dl, Some(target)), "a copy that failed to install leaves no entries behind");
        assert!(may_register(dl, None));
        assert!(!may_register(Path::new(r"C:\Users\x\AppData\Local\Temp\Temp1_a.zip\Grindwatch.exe"), None));
    }

    #[test]
    fn window_fits_the_work_area() {
        let frame = (16.0, 40.0);
        let (want, min) = ((520.0, 1000.0), (340.0, 400.0));
        // 1366x768 laptop, taskbar 40 px.
        let ((w, h), (x, y)) = initial_window(Area { x: 0.0, y: 0.0, w: 1366.0, h: 728.0 }, want, min, frame);
        assert_eq!(w, 520.0);
        assert!(h + frame.1 <= 728.0 && h >= 600.0, "{h}");
        assert!(x >= 0.0 && y >= 0.0 && y + h + frame.1 <= 728.0);
        // Full HD at 150 % and 175 %: 1280x688 and 1097x590 points of work area.
        for (ww, wh) in [(1280.0, 688.0), (1097.0, 590.0)] {
            let ((_, h), (_, y)) = initial_window(Area { x: 0.0, y: 0.0, w: ww, h: wh }, want, min, frame);
            assert!(y + h + frame.1 <= wh, "{ww}x{wh}: {y} + {h}");
        }
        // 2560x1440: the whole window fits, a little away from the corner.
        let ((w, h), (x, y)) = initial_window(Area { x: 0.0, y: 0.0, w: 2560.0, h: 1400.0 }, want, min, frame);
        assert_eq!((w, h), want);
        assert_eq!((x, y), (24.0, 24.0));
        // Primary monitor right of a secondary one, taskbar on top.
        let (_, (x, y)) = initial_window(Area { x: 1920.0, y: 48.0, w: 1920.0, h: 1032.0 }, want, min, frame);
        assert!(x >= 1920.0 && y >= 48.0);
        // Tiny work area: never below the minimum size.
        let ((w, h), _) = initial_window(Area { x: 0.0, y: 0.0, w: 300.0, h: 300.0 }, want, min, frame);
        assert_eq!((w, h), min);
    }
}
