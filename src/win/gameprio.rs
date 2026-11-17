//! The game clients at high priority: the switch „Spiel-Prio“ in the footer
//! (`AppConfig::game_priority`).
//!
//! Ragnarok runs as administrator (GameGuard wants it), the tracker as the normal user, and
//! Windows lets no normal program change a process of the administrator: `OpenProcess` with
//! `PROCESS_SET_INFORMATION` on a Ragexe gives error 5. GameGuard does not stop it: from a
//! process with administrator rights `SetPriorityClass(HIGH)` worked on all 8 clients of the
//! server PC (05.11.2026). A client sets its own priority when the focus changes (Normal in
//! front, Idle about a second after it lost the front), so setting it once is not enough.
//!
//! Hence a helper with administrator rights. Turning the switch on asks Windows once (UAC) to
//! run [`SETUP`]: it copies this exe to `%ProgramFiles%\Grindwatch` (only administrators can
//! change it there, so the task can never be made to run something else with their rights) and
//! registers the task [`TASK`]: at logon of this user, highest privileges, no time limit. The
//! task runs [`RUN`], [`run_helper`]: every Ragexe to High after each change of the window in
//! front and every 2 s, new clients within 5 s. It ends by itself when the switch is off or the
//! tracker is no longer installed. High, not Realtime: realtime threads go before the ones that
//! move the mouse and handle the keyboard.
//!
//! The copy in the programs folder stays the version it was set up with; a change of the helper
//! needs the switch off and on again (Windows asks again).

use crate::{tr, trf};
use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{HRESULT, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetExitCodeProcess, GetPriorityClass, OpenMutexW, OpenProcess, QueryFullProcessImageNameW, SetPriorityClass,
    TerminateProcess, WaitForSingleObject, HIGH_PRIORITY_CLASS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    PROCESS_TERMINATE, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_HIDE};

/// The task in the Windows task scheduler.
pub const TASK: &str = "Grindwatch Spiel-Prioritaet";
/// Argument of the helper itself (the task starts it so).
pub const RUN: &str = "--spielprio";
/// Argument of the one-time setup, run with administrator rights.
pub const SETUP: &str = "--spielprio-einrichten";
/// One helper at a time.
const MUTEX: &str = "Local\\Grindwatch.SpielPrio";
/// The game client of Ragnarok Zero.
const GAME_EXE: &str = "ragexe.exe";
/// How often the helper looks which window is in front.
const LOOK: Duration = Duration::from_millis(100);
/// After a change of the window in front, the clients are set again on every look this long
/// (a client changes its own priority shortly after it gained or lost the front).
const AFTER_CHANGE: Duration = Duration::from_secs(3);
/// Otherwise set again this often.
const AGAIN: Duration = Duration::from_secs(2);
/// New clients are found this often.
const RESCAN: Duration = Duration::from_secs(5);
/// The switch and the installation are read this often.
const CHECK: Duration = Duration::from_secs(10);

/// The helper's exe: `%ProgramFiles%\Grindwatch\Grindwatch-Spielprio.exe`.
pub fn helper_exe() -> Option<PathBuf> {
    let pf = std::env::var_os("ProgramFiles").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(pf).join("Grindwatch").join("Grindwatch-Spielprio.exe"))
}

/// What the helper and the setup did, for a player's report: `spielprio.txt` in the data folder.
fn log_path() -> PathBuf {
    crate::config::data_dir().join("spielprio.txt")
}

fn note(text: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), text);
    }
}

/// The last line of `spielprio.txt` without its time.
fn last_note() -> String {
    let text = std::fs::read_to_string(log_path()).unwrap_or_default();
    let line = text.lines().last().unwrap_or("").trim();
    line.splitn(3, ' ').nth(2).unwrap_or(line).to_string()
}

/// `schtasks.exe` from the system folder (never one found on the PATH: the setup runs with
/// administrator rights), without a console window.
fn schtasks(args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let root = std::env::var_os("SystemRoot").filter(|v| !v.is_empty()).unwrap_or_else(|| "C:\\Windows".into());
    let exe = PathBuf::from(root).join("System32").join("schtasks.exe");
    let out = std::process::Command::new(exe)
        .args(args)
        .stdin(std::process::Stdio::null())
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let mut text = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if text.is_empty() {
            text = format!("schtasks {}", out.status);
        }
        Err(text)
    }
}

/// The helper is set up: its exe in the programs folder and the task.
pub fn installed() -> bool {
    helper_exe().is_some_and(|p| p.is_file()) && schtasks(&["/query", "/tn", TASK]).is_ok()
}

/// A helper runs. Its lock belongs to a process with administrator rights, so this normal
/// process may get "access denied" for it: that too means it is there.
pub fn running() -> bool {
    let name = HSTRING::from(MUTEX);
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) } {
        Ok(h) => {
            unsafe {
                let _ = CloseHandle(h);
            }
            true
        }
        Err(e) => e.code() == HRESULT::from_win32(5),
    }
}

/// Starts the helper through its task (with the rights the task has, Windows does not ask).
pub fn start() -> Result<(), String> {
    schtasks(&["/run", "/tn", TASK])
}

/// Removes the task when the tracker is uninstalled (without administrator rights this may not
/// go; the helper then ends right after each logon, as the tracker is gone).
pub fn remove_task() {
    let _ = schtasks(&["/delete", "/tn", TASK, "/f"]);
}

/// What went wrong with the switch last, for the footer.
static PROBLEM: Mutex<Option<String>> = Mutex::new(None);
/// The setup or a start is under way.
static BUSY: AtomicBool = AtomicBool::new(false);
/// The setup was refused or failed and the switch went off again: the footer turns it off.
static TURNED_OFF: AtomicBool = AtomicBool::new(false);

pub fn problem() -> Option<String> {
    PROBLEM.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn busy() -> bool {
    BUSY.load(Ordering::SeqCst)
}

/// True once after the setup was refused or failed (the switch is off again in the settings).
pub fn take_turned_off() -> bool {
    TURNED_OFF.swap(false, Ordering::SeqCst)
}

/// The switch is on: the helper set up and running. `ask`: Windows may ask for administrator
/// rights (the player just turned the switch on); at the start of the tracker it never asks.
/// On a thread of its own; turning the switch off needs nothing, the helper reads it.
pub fn switch_on(ask: bool) {
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let result = if installed() {
            match running() {
                true => Ok(()),
                false => match start() {
                    Ok(()) => Ok(()),
                    Err(_) if ask => setup_elevated(),
                    Err(e) => Err(trf!("Der Helfer startet nicht: {}", e)),
                },
            }
        } else if ask {
            setup_elevated()
        } else {
            Err(tr!("Der Helfer mit Administratorrechten ist nicht eingerichtet. Zum Einrichten den Schalter aus- und wieder einschalten.").to_string())
        };
        if result.is_err() && ask {
            let _ = crate::config::save_game_priority(&crate::config::config_path(), false);
            TURNED_OFF.store(true, Ordering::SeqCst);
        }
        *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = result.err();
        BUSY.store(false, Ordering::SeqCst);
    });
}

/// Runs [`SETUP`] with administrator rights (Windows asks the player) and waits for it.
fn setup_elevated() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let verb = HSTRING::from("runas");
    let file = HSTRING::from(exe.to_string_lossy().as_ref());
    let params = HSTRING::from(SETUP);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) }.is_err() || info.hProcess.is_invalid() {
        note("Einrichten: Windows-Abfrage abgelehnt");
        return Err(tr!("Windows hat keine Administratorrechte gegeben, ohne sie kann Grindwatch die Priorität von Ragnarok nicht ändern. Zum neuen Versuch den Schalter einschalten.").to_string());
    }
    let mut code = 1u32;
    unsafe {
        let _ = WaitForSingleObject(info.hProcess, 120_000);
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
    }
    if code == 0 {
        Ok(())
    } else {
        Err(trf!("Einrichten ging nicht: {}. Zum neuen Versuch den Schalter einschalten.", last_note()))
    }
}

/// Every process: id and exe name.
fn processes() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            out.push((e.th32ProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Ends helpers running from `exe` (only processes of exactly this path).
fn stop_helpers(exe: &Path) {
    let Some(name) = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return };
    for (pid, file) in processes() {
        if file.to_lowercase() != name || pid == std::process::id() {
            continue;
        }
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, false, pid) else { continue };
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok()
                && crate::setup::same_path(Path::new(&String::from_utf16_lossy(&buf[..len as usize])), exe)
            {
                let _ = TerminateProcess(h, 0);
            }
            let _ = CloseHandle(h);
        }
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The task: at logon of this user, highest privileges, no time limit, again after a crash.
fn task_xml(helper: &Path, user: &str) -> String {
    let user = xml_escape(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Grindwatch: alle Ragnarok-Clients mit hoher Prioritaet (Schalter Spiel-Prio)</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{run}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        exe = xml_escape(&helper.display().to_string()),
        run = RUN,
    )
}

/// [`SETUP`], with administrator rights: the exe into the programs folder, the task, the helper
/// started. Exit code 0 when it worked; what failed goes to `spielprio.txt`.
pub fn setup() -> i32 {
    match setup_steps() {
        Ok(()) => {
            note("Einrichten: fertig, Helfer gestartet");
            0
        }
        Err(e) => {
            note(&e);
            1
        }
    }
}

fn setup_steps() -> Result<(), String> {
    let helper = helper_exe().ok_or("kein Programme-Ordner (ProgramFiles)")?;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    // A helper of an earlier setup holds its exe.
    stop_helpers(&helper);
    if let Some(dir) = helper.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    }
    let mut copied = std::fs::copy(&me, &helper);
    for _ in 0..10 {
        if copied.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        copied = std::fs::copy(&me, &helper);
    }
    copied.map_err(|e| format!("{}: {}", helper.display(), e))?;
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(d), Ok(u)) if !d.is_empty() && !u.is_empty() => format!("{}\\{}", d, u),
        _ => return Err("Benutzername unbekannt".into()),
    };
    let xml = std::env::temp_dir().join("grindwatch-spielprio.xml");
    let mut bytes = vec![0xFF, 0xFE];
    for u in task_xml(&helper, &user).encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&xml, bytes).map_err(|e| format!("{}: {}", xml.display(), e))?;
    let made = schtasks(&["/create", "/tn", TASK, "/xml", &xml.to_string_lossy(), "/f"]);
    let _ = std::fs::remove_file(&xml);
    made.map_err(|e| format!("Aufgabe nicht angelegt: {}", e))?;
    start().map_err(|e| format!("Aufgabe angelegt, startet aber nicht: {}", e))
}

/// The switch is on and the tracker installed (`None`: not readable right now, e.g. while the
/// file is being written).
fn wanted() -> Option<bool> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    if !crate::setup::install_exe(Path::new(&local)).is_file() {
        return Some(false);
    }
    let bytes = std::fs::read(crate::config::config_path()).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    Some(v.get("game_priority").and_then(|b| b.as_bool()).unwrap_or(false))
}

/// [`RUN`]: the helper itself (started by the task, with administrator rights).
pub fn run_helper() -> i32 {
    let name = HSTRING::from(MUTEX);
    let _lock = unsafe { CreateMutexW(None, true, PCWSTR(name.as_ptr())) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return 0;
    }
    // It sleeps nearly all the time; when it wakes it must not wait behind the clients it raises.
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
    }
    note(&format!("Helfer läuft (Version {})", env!("CARGO_PKG_VERSION")));
    let long_ago = Instant::now().checked_sub(Duration::from_secs(60)).unwrap_or_else(Instant::now);
    let (mut last_check, mut last_scan, mut last_set, mut front_changed) = (long_ago, long_ago, long_ago, long_ago);
    let mut front = 0isize;
    let mut clients: HashMap<u32, Option<HANDLE>> = HashMap::new();
    // Two looks in a row: an update swaps the tracker's exe, for a moment it is not there.
    let mut not_wanted = 0;
    loop {
        let now = Instant::now();
        if now - last_check >= CHECK {
            last_check = now;
            not_wanted = if wanted() == Some(false) { not_wanted + 1 } else { 0 };
            if not_wanted >= 2 {
                note("Helfer endet: Schalter aus oder Grindwatch nicht mehr installiert");
                break;
            }
        }
        if now - last_scan >= RESCAN {
            last_scan = now;
            rescan(&mut clients);
        }
        let f = unsafe { GetForegroundWindow() }.0 as isize;
        if f != front {
            front = f;
            front_changed = now;
        }
        if now - front_changed < AFTER_CHANGE || now - last_set >= AGAIN {
            last_set = now;
            for h in clients.values().flatten() {
                unsafe {
                    let class = GetPriorityClass(*h);
                    if class != 0 && class != HIGH_PRIORITY_CLASS.0 {
                        let _ = SetPriorityClass(*h, HIGH_PRIORITY_CLASS);
                    }
                }
            }
        }
        std::thread::sleep(LOOK);
    }
    for h in clients.values().flatten() {
        unsafe {
            let _ = CloseHandle(*h);
        }
    }
    0
}

/// The running clients: new ones opened (a refused one noted once), ended ones closed.
fn rescan(clients: &mut HashMap<u32, Option<HANDLE>>) {
    let now: Vec<u32> = processes().into_iter().filter(|(_, n)| n.eq_ignore_ascii_case(GAME_EXE)).map(|(p, _)| p).collect();
    clients.retain(|pid, h| {
        let alive = now.contains(pid);
        if !alive {
            if let Some(h) = h {
                unsafe {
                    let _ = CloseHandle(*h);
                }
            }
        }
        alive
    });
    for pid in now {
        clients.entry(pid).or_insert_with(|| match unsafe { OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            Ok(h) => Some(h),
            Err(e) => {
                note(&format!("Ragexe {}: kein Zugriff ({})", pid, e.code().0 & 0xFFFF));
                None
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_runs_the_helper_from_the_programs_folder_with_highest_rights() {
        let xml = task_xml(Path::new(r"C:\Program Files\Grindwatch\Grindwatch-Spielprio.exe"), r"PC\a&b");
        assert!(xml.contains(r"<Command>C:\Program Files\Grindwatch\Grindwatch-Spielprio.exe</Command>"));
        assert!(xml.contains("<Arguments>--spielprio</Arguments>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains(r"<UserId>PC\a&amp;b</UserId>"));
    }
}
