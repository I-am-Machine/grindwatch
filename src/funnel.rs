//! The market server of this PC on the internet through Tailscale Funnel: free, without a
//! domain, with a fixed address (`https://<pc>.<tailnet>.ts.net`). Tailscale does the work; this
//! only runs its command line (`tailscale funnel --bg`) when the server starts and reads back
//! where it can be reached. Funnel has to be allowed once in the Tailscale account; the command
//! prints the link for that, and the market settings show it.

use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FunnelState {
    /// Not tried (the server is off or listens beyond this PC).
    #[default]
    Off,
    Starting,
    /// Tailscale is not installed on this PC.
    NotInstalled,
    /// Tailscale is installed but not signed in or not connected.
    NotConnected,
    /// Funnel has to be allowed once in the Tailscale account, at this link.
    NeedsApproval(String),
    /// Reachable from the internet at this address.
    Public(String),
    Failed(String),
}

/// `https://name.tailnet.ts.net` from the output of `tailscale status --json`, and whether the
/// node is connected (`BackendState` "Running").
pub fn parse_status(json: &str) -> Option<(bool, Option<String>)> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let running = v.get("BackendState").and_then(|s| s.as_str()) == Some("Running");
    let name = v
        .get("Self")
        .and_then(|s| s.get("DNSName"))
        .and_then(|d| d.as_str())
        .map(|d| d.trim().trim_end_matches('.').to_lowercase())
        .filter(|d| d.ends_with(".ts.net") && d.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
        .map(|d| format!("https://{}", d));
    Some((running, name))
}

/// The link to allow Funnel in the Tailscale account, if the output of `tailscale funnel` asks
/// for one.
pub fn approval_link(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .find(|w| w.starts_with("https://login.tailscale.com/"))
        .map(|w| w.trim_end_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '/' || c == '=')).to_string())
}

/// The public address `tailscale funnel` reports ("Available on the internet: https://…").
pub fn public_address(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .find(|w| w.starts_with("https://") && w.contains(".ts.net"))
        .map(|w| w.trim_end_matches(|c: char| !c.is_ascii_alphanumeric()).to_string())
}

/// The Tailscale command line of this PC, if installed.
pub fn tailscale_exe() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let dirs = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"];
        for d in dirs {
            if let Some(base) = std::env::var_os(d).filter(|v| !v.is_empty()) {
                let p = PathBuf::from(base).join("Tailscale").join("tailscale.exe");
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|d| d.join("tailscale")).find(|p| p.is_file())
    }
}

fn command(exe: &std::path::Path) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window pops up over the game.
        c.creation_flags(0x0800_0000);
    }
    c.stdin(std::process::Stdio::null());
    c
}

/// How long the funnel command may wait for Funnel to be allowed in the Tailscale account. It
/// goes on by itself once that is done, so nobody has to try again.
const APPROVAL_WAIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// What the state means in one line, for `markt-adresse.txt` next to the data.
pub fn describe(state: &FunnelState) -> String {
    match state {
        FunnelState::Off => "Marktserver nur auf diesem PC".into(),
        FunnelState::Starting => "Tailscale Funnel wird eingerichtet".into(),
        FunnelState::NotInstalled => "Von außen nicht erreichbar: Tailscale ist nicht installiert".into(),
        FunnelState::NotConnected => "Von außen nicht erreichbar: Tailscale ist nicht angemeldet oder nicht verbunden".into(),
        FunnelState::NeedsApproval(link) => format!("Funnel einmal im Tailscale-Konto erlauben: {}", link),
        FunnelState::Public(url) => url.clone(),
        FunnelState::Failed(e) => format!("Tailscale Funnel: {}", e),
    }
}

/// Puts the local server on `port` on the internet with Funnel (kept by Tailscale across
/// restarts) and says where it is reachable. Takes a few seconds, or until Funnel is allowed in
/// the Tailscale account (`progress` gets the link for that at once); call it off the window
/// thread.
pub fn open(port: u16, progress: &dyn Fn(&FunnelState)) -> FunnelState {
    let Some(exe) = tailscale_exe() else { return FunnelState::NotInstalled };
    open_with(&exe, port, std::time::Duration::from_secs(20), APPROVAL_WAIT, progress)
}

/// `open` with this Tailscale command line, waiting at most `wait` for the funnel command, or
/// `approval` once it asked for Funnel to be allowed.
fn open_with(exe: &std::path::Path, port: u16, wait: std::time::Duration, approval: std::time::Duration, progress: &dyn Fn(&FunnelState)) -> FunnelState {
    let exe = exe.to_path_buf();
    let status = match command(&exe).args(["status", "--json"]).output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned(),
        Err(e) => return FunnelState::Failed(format!("Tailscale startet nicht: {}", e)),
    };
    let Some((running, name)) = parse_status(&status) else { return FunnelState::NotConnected };
    if !running {
        return FunnelState::NotConnected;
    }
    // While Funnel is not allowed yet, the command waits for it after printing the link.
    let target = format!("http://127.0.0.1:{}", port);
    let child = command(&exe)
        .args(["funnel", "--bg", "--https=443", &target])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return FunnelState::Failed(format!("Tailscale Funnel startet nicht: {}", e)),
    };
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(pipe).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
    }
    drop(tx);
    let mut out = String::new();
    let mut until = std::time::Instant::now() + wait;
    let mut asked = None;
    let exit = loop {
        while let Ok(l) = rx.try_recv() {
            out.push_str(&l);
            out.push('\n');
        }
        // Not allowed yet: say where to allow it and wait for that, the command goes on then.
        if asked.is_none() {
            if let Some(link) = approval_link(&out) {
                progress(&FunnelState::NeedsApproval(link.clone()));
                until = std::time::Instant::now() + approval;
                asked = Some(link);
            }
        }
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(200)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    std::thread::sleep(std::time::Duration::from_millis(100));
    while let Ok(l) = rx.try_recv() {
        out.push_str(&l);
        out.push('\n');
    }
    match exit {
        Some(s) if s.success() => public_address(&out).or(name).map_or_else(|| FunnelState::Failed("Tailscale nennt keine Adresse".into()), FunnelState::Public),
        _ => match approval_link(&out) {
            Some(link) => FunnelState::NeedsApproval(link),
            None => FunnelState::Failed(out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Tailscale Funnel ohne Antwort").trim().to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_from_the_status() {
        let json = r#"{"Version":"1.90.0","BackendState":"Running","Self":{"ID":"n1","HostName":"simulatedworlds","DNSName":"simulatedworlds.tail1a2b3c.ts.net.","Online":true},"Peer":{}}"#;
        assert_eq!(parse_status(json), Some((true, Some("https://simulatedworlds.tail1a2b3c.ts.net".into()))));
        let out = r#"{"BackendState":"NeedsLogin","Self":{"DNSName":""}}"#;
        assert_eq!(parse_status(out), Some((false, None)));
        assert_eq!(parse_status("kaputt"), None);
        let odd = r#"{"BackendState":"Running","Self":{"DNSName":"evil.example.com."}}"#;
        assert_eq!(parse_status(odd), Some((true, None)), "only a Tailscale name");
    }

    /// A stand-in for the Tailscale command line: a shell script answering like the real one.
    #[cfg(unix)]
    fn fake(tag: &str, funnel: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("grindwatch_funnel_{}_{}", tag, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("tailscale");
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = status ]; then echo '{{\"BackendState\":\"Running\",\"Self\":{{\"DNSName\":\"pc.tail1a2b3c.ts.net.\"}}}}'; exit 0; fi\necho \"$@\" > \"{}/args\"\n{}\n",
            dir.display(),
            funnel
        );
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn runs_the_funnel_command() {
        let wait = std::time::Duration::from_secs(3);
        let seen = std::cell::RefCell::new(Vec::new());
        let note = |s: &FunnelState| seen.borrow_mut().push(s.clone());
        let ok = fake("ok", "echo 'Available on the internet:'; echo; echo 'https://pc.tail1a2b3c.ts.net/'; echo '|-- proxy http://127.0.0.1:8787'");
        assert_eq!(open_with(&ok, 8787, wait, wait, &note), FunnelState::Public("https://pc.tail1a2b3c.ts.net".into()));
        let args = std::fs::read_to_string(ok.parent().unwrap().join("args")).unwrap();
        assert_eq!(args.trim(), "funnel --bg --https=443 http://127.0.0.1:8787");
        assert!(seen.borrow().is_empty(), "nothing to allow");
        let link = "https://login.tailscale.com/f/funnel?node=nAbC123";
        // Not allowed yet: the command prints the link and waits; allowed within the wait, it
        // goes on by itself, longer than the normal wait.
        let later = fake("later", "echo 'Funnel is not enabled on your tailnet.'; echo 'To enable, visit:'; echo; echo '  https://login.tailscale.com/f/funnel?node=nAbC123'; sleep 4; echo 'Success.'; echo 'Available on the internet:'; echo 'https://pc.tail1a2b3c.ts.net/'");
        let r = open_with(&later, 8787, std::time::Duration::from_secs(2), std::time::Duration::from_secs(10), &note);
        assert_eq!(r, FunnelState::Public("https://pc.tail1a2b3c.ts.net".into()));
        assert_eq!(*seen.borrow(), vec![FunnelState::NeedsApproval(link.into())], "the link comes at once");
        // Never allowed: it gives up after the wait for the approval and keeps the link.
        let ask = fake("ask", "echo 'Funnel is not enabled on your tailnet.'; echo 'To enable, visit:'; echo; echo '  https://login.tailscale.com/f/funnel?node=nAbC123'; sleep 30");
        let t = std::time::Instant::now();
        assert_eq!(open_with(&ask, 8787, wait, wait, &note), FunnelState::NeedsApproval(link.into()));
        assert!(t.elapsed() < std::time::Duration::from_secs(12), "gives up after the wait");
        let bad = fake("bad", "echo 'error: serve config denied' >&2; exit 1");
        assert_eq!(open_with(&bad, 8787, wait, wait, &note), FunnelState::Failed("error: serve config denied".into()));
    }

    #[test]
    fn what_the_funnel_command_says() {
        let ask = "Funnel is not enabled on your tailnet.\nTo enable, visit:\n\n         https://login.tailscale.com/f/funnel?node=nAbC123CNTRL\n\n";
        assert_eq!(approval_link(ask).as_deref(), Some("https://login.tailscale.com/f/funnel?node=nAbC123CNTRL"));
        let ok = "Available on the internet:\n\nhttps://simulatedworlds.tail1a2b3c.ts.net/\n|-- proxy http://127.0.0.1:8787\n\nFunnel started and running in the background.\n";
        assert_eq!(public_address(ok).as_deref(), Some("https://simulatedworlds.tail1a2b3c.ts.net"));
        assert_eq!(approval_link(ok), None);
        assert_eq!(public_address("error: something went wrong"), None);
    }
}
