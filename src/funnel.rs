//! The market server of this PC on the internet through Tailscale Funnel: free, without a
//! domain, with a fixed address (`https://<pc>.<tailnet>.ts.net`). Tailscale does the work; this
//! only runs its command line (`tailscale funnel --bg`) when the server starts and reads back
//! where it can be reached. Funnel has to be allowed once in the Tailscale account; the command
//! prints the link for that, and the market settings show it.
//!
//! From this PC an outage of Funnel looks like nothing (MagicDNS resolves the public name to the
//! node itself), so once Funnel is up a watch looks from outside every ten minutes, the way
//! players come in, and sets Funnel up again when no ingress answers (`watch`, `Watch`).

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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
/// thread. Also the public address Tailscale names for this PC (`tailscale status`), when it runs,
/// whatever the funnel command did (see [`watch_target`]).
pub fn open(port: u16, progress: &dyn Fn(&FunnelState)) -> (FunnelState, Option<String>) {
    let Some(exe) = tailscale_exe() else { return (FunnelState::NotInstalled, None) };
    open_with(&exe, port, std::time::Duration::from_secs(20), APPROVAL_WAIT, progress)
}

/// The address the watch looks at after `open`, and whether Funnel was confirmed there: the
/// public address the funnel command reported; when that command failed or gave no answer in
/// time while Tailscale runs, the address Tailscale names for this PC, unconfirmed. Funnel kept
/// by Tailscale from an earlier start may well stand there: on 2026-10-17 at 13:05 (start of
/// 1.3.139, the PC busy) the command gave no answer within 20 s, Funnel worked all along, and up
/// to 1.3.143 such a run had no watch at all, so nothing looked from outside and nothing set Funnel
/// up again. Nothing to watch while Funnel waits to be allowed, or without Tailscale.
pub fn watch_target(state: &FunnelState, name: Option<String>) -> Option<(String, bool)> {
    match state {
        FunnelState::Public(url) => Some((url.clone(), true)),
        FunnelState::Failed(_) => name.map(|n| (n, false)),
        _ => None,
    }
}

/// `open` with this Tailscale command line, waiting at most `wait` for the funnel command, or
/// `approval` once it asked for Funnel to be allowed.
fn open_with(exe: &std::path::Path, port: u16, wait: std::time::Duration, approval: std::time::Duration, progress: &dyn Fn(&FunnelState)) -> (FunnelState, Option<String>) {
    let exe = exe.to_path_buf();
    let status = match command(&exe).args(["status", "--json"]).output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned(),
        Err(e) => return (FunnelState::Failed(format!("Tailscale startet nicht: {}", e)), None),
    };
    let Some((running, name)) = parse_status(&status) else { return (FunnelState::NotConnected, None) };
    if !running {
        return (FunnelState::NotConnected, None);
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
        Err(e) => return (FunnelState::Failed(format!("Tailscale Funnel startet nicht: {}", e)), name),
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
    let state = match exit {
        Some(s) if s.success() => public_address(&out).or(name.clone()).map_or_else(|| FunnelState::Failed("Tailscale nennt keine Adresse".into()), FunnelState::Public),
        _ => match approval_link(&out) {
            Some(link) => FunnelState::NeedsApproval(link),
            None => FunnelState::Failed(out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Tailscale Funnel ohne Antwort").trim().to_string()),
        },
    };
    (state, name)
}

// ---------------------------------------------------------------------------------------
// The watch: whether players reach the server, seen from outside

/// How long one ingress may take to answer.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// The first look after Funnel is set up, then one every `LOOK_EVERY`. Until 1.3.180 every ten
/// minutes: on 2026-10-17 Funnel died at 21:08, a look at 21:07 still saw it, the next at 21:18,
/// and trackers failed their updates in between. A look is one DNS request and one small request
/// per ingress address.
pub const FIRST_LOOK: Duration = Duration::from_secs(120);
pub const LOOK_EVERY: Duration = Duration::from_secs(120);
/// A look that reached nobody is repeated after this pause before Funnel is set up again.
pub const CONFIRM_AFTER: Duration = Duration::from_secs(30);
/// Looks after setting Funnel up again, counted from that moment (the ingress addresses took
/// up to two minutes to find the node again).
pub const AFTER_HEAL: [Duration; 2] = [Duration::from_secs(60), Duration::from_secs(180)];
/// Funnel is set up again by itself at most this often. Until 1.3.180 half an hour: on 2026-10-17
/// Funnel died again at 21:40, 22 minutes after the attempt that had healed it, and stayed down
/// until 21:50 for that rule alone. Both times this PC had lost its IPv6 address for a few seconds
/// shortly before (Windows: NCSI "NoGlobalAddress" at 21:07 and 21:30, also 2026-10-16 11:14).
pub const HEAL_GAP: Duration = Duration::from_secs(600);
/// How long the commands of an attempt may take.
const HEAL_WAIT: Duration = Duration::from_secs(30);
/// The history of the watch in the data folder.
pub const WATCH_LOG: &str = "funnel-verlauf.txt";

/// What one look from outside found, the way a player comes in: the public DNS names the
/// Tailscale ingress addresses, and each is asked for the server's health under the public
/// name. From this PC the plain address is no test: MagicDNS answers it with the node's own
/// Tailscale address, past the ingress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// `reached` of the `of` ingress addresses brought the server's answer.
    Up { reached: usize, of: usize },
    /// None did, or the public DNS knows no address for the name; why, per address.
    Down(String),
    /// No look possible (no internet, no public DNS): says nothing about Funnel.
    Unknown(String),
}

/// The addresses the internet sees for a name. `Err`: nobody could be asked.
pub trait Resolver {
    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String>;
}

/// Asks one ingress address for the server's health under the public address `url`.
pub trait Prober: Sync {
    fn probe(&self, url: &str, addr: IpAddr) -> Result<(), String>;
}

/// At most this many ingress addresses are asked.
const MAX_INGRESS: usize = 8;

/// One look from outside at the public address `url` (`https://name.tailnet.ts.net`): all
/// ingress addresses at once.
pub fn check(url: &str, resolver: &dyn Resolver, prober: &dyn Prober) -> Check {
    let Some(host) = crate::market_net::parse_url(url).filter(|u| u.https).map(|u| u.host) else {
        return Check::Unknown(format!("keine https-Adresse: {}", url));
    };
    let mut addrs = match resolver.resolve(&host) {
        Ok(a) => a,
        Err(e) => return Check::Unknown(e),
    };
    addrs.truncate(MAX_INGRESS);
    if addrs.is_empty() {
        return Check::Down(format!("{} hat im öffentlichen DNS keine Adresse", host));
    }
    let results: Vec<(IpAddr, Result<(), String>)> = std::thread::scope(|s| {
        let running: Vec<_> = addrs.iter().map(|&a| (a, s.spawn(move || prober.probe(url, a)))).collect();
        running.into_iter().map(|(a, h)| (a, h.join().unwrap_or_else(|_| Err("Prüfung abgebrochen".into())))).collect()
    });
    let reached = results.iter().filter(|(_, r)| r.is_ok()).count();
    if reached > 0 {
        return Check::Up { reached, of: results.len() };
    }
    Check::Down(results.iter().map(|(a, r)| format!("{}: {}", a, r.as_ref().err().map_or("", |e| e.as_str()))).collect::<Vec<_>>().join("; "))
}

/// What went wrong on the way, in a few words.
fn net_error(e: &crate::market_net::NetError) -> &'static str {
    use crate::market_net::NetError;
    match e {
        NetError::BadUrl => "ungültige Adresse",
        NetError::Offline => "keine Verbindung",
        NetError::Timeout => "keine Antwort",
        NetError::Tls => "TLS-Handshake fehlgeschlagen",
    }
}

/// DNS over HTTPS at Google, else Cloudflare (the system's DNS is MagicDNS here). Only IPv4:
/// the tracker's PC may have no IPv6, and an address it cannot reach would count as down.
pub struct PublicDns;

const DOH: [(&str, &str); 2] = [("dns.google", "https://dns.google/resolve?type=A&name="), ("cloudflare-dns.com", "https://cloudflare-dns.com/dns-query?type=A&name=")];

impl Resolver for PublicDns {
    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        let mut why = Vec::new();
        for (name, base) in DOH {
            let url = format!("{}{}", base, crate::market_net::enc(host));
            match crate::market_net::get(&url, &[("Accept", "application/dns-json")], Duration::from_secs(10)) {
                Ok(r) if r.status == 200 => match parse_doh(&r.body) {
                    Some(a) => return Ok(a),
                    None => why.push(format!("{} ohne Antwort", name)),
                },
                Ok(r) => why.push(format!("{} HTTP {}", name, r.status)),
                Err(e) => why.push(format!("{} {}", name, net_error(&e))),
            }
        }
        Err(format!("öffentliches DNS nicht erreichbar ({})", why.join(", ")))
    }
}

/// The IPv4 addresses of a DNS-over-HTTPS answer in JSON (`{"Status":0,"Answer":[{"type":1,
/// "data":"185.40.234.37"}, …]}`); none when the name does not exist (Status 3). `None`: no
/// usable answer (another error, not JSON).
pub fn parse_doh(json: &str) -> Option<Vec<IpAddr>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    match v.get("Status")?.as_u64()? {
        0 => {}
        3 => return Some(Vec::new()),
        _ => return None,
    }
    let answers = v.get("Answer").and_then(|a| a.as_array()).map(|a| a.as_slice()).unwrap_or_default();
    Some(
        answers
            .iter()
            .filter(|a| a.get("type").and_then(|t| t.as_u64()) == Some(1))
            .filter_map(|a| a.get("data")?.as_str()?.parse::<std::net::Ipv4Addr>().ok())
            .map(IpAddr::V4)
            .collect(),
    )
}

/// Asks an ingress address with WinHTTP, like the players' trackers do (see
/// `market_net::get_via`), for `/api/v1/health`, which has to be this server's.
pub struct Ingress;

impl Prober for Ingress {
    fn probe(&self, url: &str, addr: IpAddr) -> Result<(), String> {
        let r = crate::market_net::get_via(&format!("{}/api/v1/health", url), addr, &[], PROBE_TIMEOUT).map_err(|e| net_error(&e).to_string())?;
        if r.status != 200 {
            return Err(format!("HTTP {}", r.status));
        }
        if !r.body.contains("Grindwatch Marktserver") {
            return Err("fremde Antwort".into());
        }
        Ok(())
    }
}

/// Whether players reach the server from outside, as the last look found; for the market page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Reach {
    /// Not looked yet, or not watched (no Funnel).
    #[default]
    Unchecked,
    /// The last look (Unix seconds) reached the server through `reached` of `of` ingress
    /// addresses.
    Up { at: i64, reached: usize, of: usize },
    /// No ingress has answered since `since`; why the last look failed, and when Funnel was set
    /// up again during this outage.
    Down { since: i64, why: String, healed: Option<i64> },
    /// The last look was not possible.
    Unknown { at: i64, why: String },
}

/// "17:02" (local time) of Unix seconds.
pub fn hm(at: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt(at, 0).single().map_or_else(|| "–".into(), |t| t.format("%H:%M").to_string())
}

/// The reach in a few words ("öffentlich erreichbar", "öffentlich gestört seit 17:02"); `None`
/// while not looked yet.
pub fn reach_text(reach: &Reach) -> Option<String> {
    Some(match reach {
        Reach::Unchecked => return None,
        Reach::Up { at, reached, of } if reached < of => format!("öffentlich erreichbar über {} von {} Ingress-Adressen (geprüft {})", reached, of, hm(*at)),
        Reach::Up { at, .. } => format!("öffentlich erreichbar (geprüft {})", hm(*at)),
        Reach::Down { since, healed, .. } => format!("öffentlich gestört seit {}{}", hm(*since), healed.map(|h| format!(", Funnel um {} neu eingerichtet", hm(h))).unwrap_or_default()),
        Reach::Unknown { at, why } => format!("von außen nicht prüfbar ({}, {})", why, hm(*at)),
    })
}

/// When to look from outside and when to set Funnel up again: a look every `LOOK_EVERY`; one
/// that reaches no ingress is repeated after `CONFIRM_AFTER`, and when that one fails too,
/// Funnel is set up again (`tailscale funnel reset`, then the same `funnel --bg` as at the
/// start) and looked at after each of `AFTER_HEAL`. By itself at most one attempt per
/// `HEAL_GAP`. Without threads or clocks of its own, so tests can drive it.
#[derive(Debug)]
pub struct Watch {
    pub reach: Reach,
    next: Instant,
    /// Looks in a row that reached no ingress.
    downs: u32,
    /// The last attempt (monotonic and Unix seconds), and which look after it comes next.
    healed: Option<(Instant, i64)>,
    after: Option<usize>,
}

impl Watch {
    pub fn new(now: Instant) -> Self {
        Self { reach: Reach::Unchecked, next: now + FIRST_LOOK, downs: 0, healed: None, after: None }
    }

    /// Whether the next look is due.
    pub fn due(&self, now: Instant) -> bool {
        now >= self.next
    }

    /// When the next look is due.
    pub fn next(&self) -> Instant {
        self.next
    }

    /// Takes the result of a look made at `now` (`wall`: Unix seconds) and sets Funnel up again
    /// with `heal` when it is time. Returns the lines for the history (`WATCH_LOG`): every change
    /// of the result, every attempt and its outcome.
    pub fn step(&mut self, now: Instant, wall: i64, look: Check, heal: &mut dyn FnMut() -> String) -> Vec<String> {
        let mut notes = Vec::new();
        let after = self.after.take();
        self.next = now + LOOK_EVERY;
        // The looks after an attempt go on until the last one, unless one sees through.
        let next_after = |w: &mut Self| match after {
            Some(i) if i + 1 < AFTER_HEAL.len() => {
                w.after = Some(i + 1);
                w.next = w.healed.map_or(now, |(t, _)| t) + AFTER_HEAL[i + 1];
                true
            }
            _ => false,
        };
        match look {
            Check::Up { reached, of } => {
                let line = match &self.reach {
                    Reach::Down { since, healed, .. } => Some(format!(
                        "Öffentlich wieder erreichbar ({} von {} Ingress-Adressen antworten), gestört seit {}{}",
                        reached,
                        of,
                        hm(*since),
                        healed.map(|h| format!(", Funnel um {} neu eingerichtet", hm(h))).unwrap_or_default()
                    )),
                    Reach::Up { reached: r, of: o, .. } if (*r, *o) == (reached, of) => None,
                    _ => Some(format!("Öffentlich erreichbar ({} von {} Ingress-Adressen antworten)", reached, of)),
                };
                notes.extend(line);
                self.reach = Reach::Up { at: wall, reached, of };
                self.downs = 0;
            }
            Check::Unknown(why) => {
                if !matches!(&self.reach, Reach::Unknown { why: w, .. } if *w == why) {
                    notes.push(format!("Von außen nicht prüfbar: {}", why));
                }
                // An outage stays one until a look sees through again.
                if !matches!(self.reach, Reach::Down { .. }) {
                    self.reach = Reach::Unknown { at: wall, why };
                }
                // Seeing nothing is no reason to set Funnel up again.
                self.downs = 0;
                next_after(self);
            }
            Check::Down(why) => {
                self.downs += 1;
                let (since, healed) = match &self.reach {
                    Reach::Down { since, healed, .. } => (*since, *healed),
                    _ => {
                        notes.push(format!("Öffentlich gestört: {}", why));
                        (wall, None)
                    }
                };
                self.reach = Reach::Down { since, why, healed };
                if after.is_some() {
                    if !next_after(self) {
                        let again = self.healed.map_or(wall, |(_, w)| w) + HEAL_GAP.as_secs() as i64;
                        notes.push(format!("Neu einrichten hat nicht geholfen, nächster Versuch frühestens um {}", hm(again)));
                    }
                } else if self.downs < 2 {
                    self.next = now + CONFIRM_AFTER;
                } else if self.healed.is_none_or(|(t, _)| now >= t + HEAL_GAP) {
                    notes.push("Kein Ingress antwortet, zweimal hintereinander: Tailscale Funnel wird neu eingerichtet".into());
                    notes.extend(self.heal(now, wall, heal));
                } else if self.downs == 2 {
                    let last = self.healed.map_or(wall, |(_, w)| w);
                    notes.push(format!("Kein Ingress antwortet, zweimal hintereinander; zuletzt um {} neu eingerichtet, nächster Versuch frühestens um {}", hm(last), hm(last + HEAL_GAP.as_secs() as i64)));
                }
            }
        }
        notes
    }

    /// Sets Funnel up again at once (a click on the market page), whenever the last attempt was.
    pub fn heal_now(&mut self, now: Instant, wall: i64, heal: &mut dyn FnMut() -> String) -> Vec<String> {
        let mut notes = vec!["Tailscale Funnel wird auf Wunsch neu eingerichtet".to_string()];
        notes.extend(self.heal(now, wall, heal));
        notes
    }

    fn heal(&mut self, now: Instant, wall: i64, heal: &mut dyn FnMut() -> String) -> Vec<String> {
        let outcome = heal();
        self.healed = Some((now, wall));
        if let Reach::Down { healed, .. } = &mut self.reach {
            *healed = Some(wall);
        }
        self.after = Some(0);
        self.next = now + AFTER_HEAL[0];
        vec![format!("Neu eingerichtet: {}", outcome)]
    }
}

/// Stops the watch of one Funnel (the server stopped or moved), or asks it to set Funnel up
/// again now.
#[derive(Debug, Default)]
pub struct WatchCtl {
    stop: AtomicBool,
    running: AtomicBool,
    heal: AtomicBool,
}

impl WatchCtl {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Asks the running watch to set Funnel up again at once; `false` when none runs.
    pub fn heal_now(&self) -> bool {
        let running = self.running.load(Ordering::SeqCst) && !self.stopped();
        if running {
            self.heal.store(true, Ordering::SeqCst);
        }
        running
    }
}

/// Runs the Tailscale command line with these arguments, at most `wait`: the last line it
/// printed, or what went wrong.
fn run(exe: &Path, args: &[&str], wait: Duration) -> Result<String, String> {
    let mut child = command(exe)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("startet nicht: {}", e))?;
    let until = Instant::now() + wait;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("keine Antwort".into());
            }
        }
    };
    let mut out = String::new();
    if let Some(mut p) = child.stdout.take() {
        let _ = std::io::Read::read_to_string(&mut p, &mut out);
    }
    if let Some(mut p) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut p, &mut out);
    }
    let last = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    match status.success() {
        true => Ok(last),
        false if last.is_empty() => Err(format!("Fehler {}", status.code().unwrap_or(-1))),
        false => Err(last),
    }
}

/// Sets Funnel up again: `tailscale funnel reset`, then the same `funnel --bg` as at the start
/// (`open_with`, waiting at most `wait`, also for an approval). This brought the ingress back on
/// 2026-10-15 when `tailscale down`/`up` did not. What the reset said, and the new state.
fn heal_with(exe: &Path, port: u16, wait: Duration) -> (String, FunnelState) {
    let reset = match run(exe, &["funnel", "reset"], wait) {
        Ok(_) => "funnel reset".to_string(),
        Err(e) => format!("funnel reset: {}", e),
    };
    (reset, open_with(exe, port, wait, wait, &|_| {}).0)
}

/// Watches the public path of the own server at `url` (listening on `port` of this PC) until
/// `ctl` stops it, as `Watch` says when, on the calling thread. Every change and every attempt
/// goes to `log` with its time; `show` gets the Funnel state after an attempt, `reach` the
/// result of every look. Returns at once when the watch of `ctl` already runs. `busy`: a
/// Funnel setup runs (`Worker::open_funnel`); no attempt meanwhile. `unconfirmed`: what the
/// funnel command said at the start when it did not confirm Funnel (see [`watch_target`]); the
/// first look then tells, and the market page says "öffentlich" once one sees through.
pub fn watch(url: &str, port: u16, ctl: &WatchCtl, busy: &AtomicBool, log: &Path, show: &dyn Fn(&FunnelState), reach: &dyn Fn(&Reach), unconfirmed: Option<&str>) {
    let Some(exe) = tailscale_exe() else { return };
    if ctl.running.swap(true, Ordering::SeqCst) {
        return;
    }
    let note = |text: &str| crate::update::note(Some(log), text);
    note(&format!("Wache gestartet: prüft {} alle {} Minuten von außen (öffentliches DNS, jede Ingress-Adresse)", url, LOOK_EVERY.as_secs() / 60));
    if let Some(why) = unconfirmed {
        note(&format!("Funnel beim Start nicht bestätigt ({}): die Prüfung in {} Minuten zeigt, ob er steht, sonst wird er neu eingerichtet", why, FIRST_LOOK.as_secs() / 60));
    }
    // An attempt that ended without Funnel (no answer, an approval asked for), or a start that did
    // not confirm it: the market page shows that until a look sees through.
    let unsure = std::cell::Cell::new(unconfirmed.is_some());
    let mut heal = || {
        if busy.swap(true, Ordering::SeqCst) {
            return "übersprungen, Funnel wird gerade eingerichtet".to_string();
        }
        let (reset, state) = heal_with(&exe, port, HEAL_WAIT);
        show(&state);
        unsure.set(!matches!(state, FunnelState::Public(_)));
        busy.store(false, Ordering::SeqCst);
        match &state {
            FunnelState::Public(url) => format!("{}, funnel --bg für {}", reset, url),
            other => format!("{}, {}", reset, describe(other)),
        }
    };
    let mut w = Watch::new(Instant::now());
    while !ctl.stopped() {
        let lines = if ctl.heal.swap(false, Ordering::SeqCst) {
            w.heal_now(Instant::now(), chrono::Utc::now().timestamp(), &mut heal)
        } else if w.due(Instant::now()) {
            let look = check(url, &PublicDns, &Ingress);
            w.step(Instant::now(), chrono::Utc::now().timestamp(), look, &mut heal)
        } else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        for l in &lines {
            note(l);
        }
        if !ctl.stopped() {
            if unsure.get() && matches!(w.reach, Reach::Up { .. }) {
                unsure.set(false);
                show(&FunnelState::Public(url.to_string()));
            }
            reach(&w.reach);
        }
    }
    note("Wache beendet (Marktserver aus oder verlegt)");
    ctl.running.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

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
        assert_eq!(open_with(&ok, 8787, wait, wait, &note).0, FunnelState::Public("https://pc.tail1a2b3c.ts.net".into()));
        let args = std::fs::read_to_string(ok.parent().unwrap().join("args")).unwrap();
        assert_eq!(args.trim(), "funnel --bg --https=443 http://127.0.0.1:8787");
        assert!(seen.borrow().is_empty(), "nothing to allow");
        let link = "https://login.tailscale.com/f/funnel?node=nAbC123";
        // Not allowed yet: the command prints the link and waits; allowed within the wait, it
        // goes on by itself, longer than the normal wait.
        let later = fake("later", "echo 'Funnel is not enabled on your tailnet.'; echo 'To enable, visit:'; echo; echo '  https://login.tailscale.com/f/funnel?node=nAbC123'; sleep 4; echo 'Success.'; echo 'Available on the internet:'; echo 'https://pc.tail1a2b3c.ts.net/'");
        let r = open_with(&later, 8787, std::time::Duration::from_secs(2), std::time::Duration::from_secs(10), &note).0;
        assert_eq!(r, FunnelState::Public("https://pc.tail1a2b3c.ts.net".into()));
        assert_eq!(*seen.borrow(), vec![FunnelState::NeedsApproval(link.into())], "the link comes at once");
        // Never allowed: it gives up after the wait for the approval and keeps the link.
        let ask = fake("ask", "echo 'Funnel is not enabled on your tailnet.'; echo 'To enable, visit:'; echo; echo '  https://login.tailscale.com/f/funnel?node=nAbC123'; sleep 30");
        let t = std::time::Instant::now();
        assert_eq!(open_with(&ask, 8787, wait, wait, &note).0, FunnelState::NeedsApproval(link.into()));
        assert!(t.elapsed() < std::time::Duration::from_secs(12), "gives up after the wait");
        let bad = fake("bad", "echo 'error: serve config denied' >&2; exit 1");
        assert_eq!(open_with(&bad, 8787, wait, wait, &note).0, FunnelState::Failed("error: serve config denied".into()));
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

    #[test]
    fn ingress_addresses_from_the_public_dns() {
        let google = r#"{"Status":0,"TC":false,"RD":true,"RA":true,"AD":false,"CD":false,"Question":[{"name":"simulatedworlds.tail54f3fd.ts.net.","type":1}],"Answer":[{"name":"simulatedworlds.tail54f3fd.ts.net.","type":1,"TTL":300,"data":"185.40.234.172"},{"name":"simulatedworlds.tail54f3fd.ts.net.","type":1,"TTL":300,"data":"185.40.234.37"},{"name":"simulatedworlds.tail54f3fd.ts.net.","type":1,"TTL":300,"data":"185.40.234.210"}],"Comment":"Response from 199.247.155.53."}"#;
        let ips = |v: &[&str]| v.iter().map(|a| a.parse::<IpAddr>().unwrap()).collect::<Vec<_>>();
        assert_eq!(parse_doh(google), Some(ips(&["185.40.234.172", "185.40.234.37", "185.40.234.210"])));
        // A name behind a CNAME: only the addresses count.
        let chain = r#"{"Status":0,"Answer":[{"name":"a.example.","type":5,"data":"b.example."},{"name":"b.example.","type":1,"data":"192.0.2.7"}]}"#;
        assert_eq!(parse_doh(chain), Some(ips(&["192.0.2.7"])));
        // The name does not exist (Funnel switched off): an answer, without addresses.
        assert_eq!(parse_doh(r#"{"Status":3,"Question":[{"name":"x.ts.net.","type":1}]}"#), Some(vec![]));
        assert_eq!(parse_doh(r#"{"Status":0,"Question":[{"name":"x.ts.net.","type":1}]}"#), Some(vec![]));
        // The resolver failed (SERVFAIL), or no DNS answer at all: nothing known.
        assert_eq!(parse_doh(r#"{"Status":2}"#), None);
        assert_eq!(parse_doh("<html>blocked</html>"), None);
    }

    const URL: &str = "https://pc.tail1a2b3c.ts.net";

    /// The public DNS as a test says.
    struct FakeDns(Result<Vec<&'static str>, &'static str>);

    impl Resolver for FakeDns {
        fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String> {
            assert_eq!(host, "pc.tail1a2b3c.ts.net");
            self.0.clone().map(|v| v.iter().map(|a| a.parse().unwrap()).collect()).map_err(String::from)
        }
    }

    /// Ingress addresses answering as a test says (missing ones like the first outage: the
    /// handshake hangs), each after `delay`.
    struct FakeIngress(Vec<(&'static str, Result<(), &'static str>)>, Duration);

    impl Prober for FakeIngress {
        fn probe(&self, url: &str, addr: IpAddr) -> Result<(), String> {
            assert_eq!(url, URL);
            std::thread::sleep(self.1);
            self.0.iter().find(|(a, _)| a.parse::<IpAddr>().unwrap() == addr).map_or(Err("keine Antwort".into()), |(_, r)| r.map_err(String::from))
        }
    }

    #[test]
    fn a_look_from_outside() {
        let dns = FakeDns(Ok(vec!["185.40.234.37", "185.40.234.172", "185.40.234.210"]));
        let all = FakeIngress(vec![("185.40.234.37", Ok(())), ("185.40.234.172", Ok(())), ("185.40.234.210", Ok(()))], Duration::ZERO);
        assert_eq!(check(URL, &dns, &all), Check::Up { reached: 3, of: 3 });
        // After `funnel reset` two came back at once, the third two minutes later.
        let two = FakeIngress(vec![("185.40.234.37", Ok(())), ("185.40.234.172", Err("TLS-Handshake fehlgeschlagen")), ("185.40.234.210", Ok(()))], Duration::ZERO);
        assert_eq!(check(URL, &dns, &two), Check::Up { reached: 2, of: 3 });
        // The outage of 2026-10-15 17:02: every ingress closed at once.
        let none = FakeIngress(vec![("185.40.234.37", Err("keine Verbindung")), ("185.40.234.172", Err("TLS-Handshake fehlgeschlagen")), ("185.40.234.210", Err("HTTP 502"))], Duration::ZERO);
        assert_eq!(check(URL, &dns, &none), Check::Down("185.40.234.37: keine Verbindung; 185.40.234.172: TLS-Handshake fehlgeschlagen; 185.40.234.210: HTTP 502".into()));
        // The public DNS knows no address: down too (Funnel off), unlike no DNS at all.
        assert_eq!(check(URL, &FakeDns(Ok(vec![])), &all), Check::Down("pc.tail1a2b3c.ts.net hat im öffentlichen DNS keine Adresse".into()));
        assert_eq!(check(URL, &FakeDns(Err("öffentliches DNS nicht erreichbar")), &all), Check::Unknown("öffentliches DNS nicht erreichbar".into()));
        assert!(matches!(check("http://127.0.0.1:8787", &dns, &all), Check::Unknown(_)), "only a public https address");
        // All addresses at once: hanging handshakes cost one timeout, not three. Each probe waits
        // until all three run (measured by the clock this failed whenever the PC was busy).
        let together = Together::default();
        assert!(matches!(check(URL, &dns, &together), Check::Down(_)));
        assert_eq!(together.most.load(Ordering::SeqCst), 3, "the three addresses one after another");
    }

    /// Probes that answer only once `WANT` of them run at the same time (at most 10 s each), and
    /// count how many ran at once.
    #[derive(Default)]
    struct Together {
        running: AtomicUsize,
        most: AtomicUsize,
    }

    impl Prober for Together {
        fn probe(&self, _: &str, _: IpAddr) -> Result<(), String> {
            const WANT: usize = 3;
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            let t = Instant::now();
            while self.most.load(Ordering::SeqCst) < WANT && t.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
            Err("keine Antwort".into())
        }
    }

    /// The real probe (WinHTTP through a given address) against the market server on this PC,
    /// under a name that resolves nowhere: its health counts, another answer does not.
    #[cfg(windows)]
    #[test]
    fn the_probe_asks_the_market_server() {
        let dir = std::env::temp_dir().join(format!("grindwatch_funnel_probe_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut opts = crate::market_server::Options::new("127.0.0.1:0", dir.join("markt.sqlite"), "");
        opts.backup_dir = None;
        let srv = crate::market_server::Server::start(opts).unwrap();
        let local: IpAddr = "127.0.0.1".parse().unwrap();
        let name = format!("http://grindwatch-probe.invalid:{}", srv.addr().port());
        assert_eq!(Ingress.probe(&name, local), Ok(()));
        // Something else listening there.
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = other.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for s in other.incoming().take(1) {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 2048]);
                let _ = s.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        assert_eq!(Ingress.probe(&format!("http://grindwatch-probe.invalid:{}", port), local), Err("HTTP 502".into()));
        srv.stop();
        assert_eq!(Ingress.probe(&name, local), Err("keine Verbindung".into()), "nobody listening");
        let _ = std::fs::remove_dir_all(&dir);
    }

    const UP3: Check = Check::Up { reached: 3, of: 3 };

    fn down() -> Check {
        Check::Down("185.40.234.37: keine Verbindung".into())
    }

    /// 2026-10-15 17:00 UTC: the wall clock of `drive`, at its start.
    const WALL0: i64 = 1_760_547_600;

    /// Drives a watch through these looks, each at the time it asks for; returns the seconds
    /// since the start of every look with its lines for the history, the reach at the end, and
    /// when (seconds) Funnel was set up again.
    fn drive(looks: Vec<Check>) -> (Vec<(u64, Vec<String>)>, Reach, Vec<u64>) {
        let t0 = Instant::now();
        let mut w = Watch::new(t0);
        let heals = std::cell::RefCell::new(Vec::new());
        let mut seen = Vec::new();
        for look in looks {
            let now = w.next();
            let secs = (now - t0).as_secs();
            let mut heal = || {
                heals.borrow_mut().push(secs);
                "funnel reset, funnel --bg für https://pc.tail1a2b3c.ts.net".to_string()
            };
            assert!(!w.due(now - Duration::from_secs(1)) && w.due(now));
            seen.push((secs, w.step(now, WALL0 + secs as i64, look, &mut heal)));
        }
        (seen, w.reach, heals.into_inner())
    }

    fn at(secs: u64) -> String {
        hm(WALL0 + secs as i64)
    }

    #[test]
    fn the_watch_heals_an_outage() {
        // Reachable, then no ingress (17:04), again after half a minute: Funnel set up again; one
        // minute later still nothing, after three minutes two of three, then all.
        let (seen, reach, heals) = drive(vec![UP3, down(), down(), down(), Check::Up { reached: 2, of: 3 }, UP3, UP3]);
        let times: Vec<u64> = seen.iter().map(|(t, _)| *t).collect();
        assert_eq!(times, vec![120, 240, 270, 330, 450, 570, 690]);
        assert_eq!(heals, vec![270], "once, after the second look");
        let lines: Vec<Vec<String>> = seen.into_iter().map(|(_, l)| l).collect();
        assert_eq!(lines[0], vec!["Öffentlich erreichbar (3 von 3 Ingress-Adressen antworten)"]);
        assert_eq!(lines[1], vec!["Öffentlich gestört: 185.40.234.37: keine Verbindung"]);
        assert_eq!(
            lines[2],
            vec![
                "Kein Ingress antwortet, zweimal hintereinander: Tailscale Funnel wird neu eingerichtet".to_string(),
                "Neu eingerichtet: funnel reset, funnel --bg für https://pc.tail1a2b3c.ts.net".to_string()
            ]
        );
        assert!(lines[3].is_empty(), "still down: no new line");
        assert_eq!(lines[4], vec![format!("Öffentlich wieder erreichbar (2 von 3 Ingress-Adressen antworten), gestört seit {}, Funnel um {} neu eingerichtet", at(240), at(270))]);
        assert_eq!(lines[5], vec!["Öffentlich erreichbar (3 von 3 Ingress-Adressen antworten)"]);
        assert!(lines[6].is_empty(), "the same result: no line");
        assert_eq!(reach, Reach::Up { at: WALL0 + 690, reached: 3, of: 3 });
        assert_eq!(reach_text(&reach).unwrap(), format!("öffentlich erreichbar (geprüft {})", at(690)));
    }

    #[test]
    fn the_watch_waits_before_trying_again() {
        // Setting Funnel up again does not help: the next attempt only ten minutes later, with
        // a look every two minutes meanwhile.
        let (seen, reach, heals) = drive(vec![down(); 9]);
        let times: Vec<u64> = seen.iter().map(|(t, _)| *t).collect();
        assert_eq!(times, vec![120, 150, 210, 330, 450, 570, 690, 810, 870]);
        assert_eq!(heals, vec![150, 810]);
        assert_eq!(seen[3].1, vec![format!("Neu einrichten hat nicht geholfen, nächster Versuch frühestens um {}", at(150 + 600))]);
        assert!(seen[4..7].iter().all(|(_, l)| l.is_empty()));
        assert_eq!(reach, Reach::Down { since: WALL0 + 120, why: "185.40.234.37: keine Verbindung".into(), healed: Some(WALL0 + 810) });
        assert_eq!(reach_text(&reach).unwrap(), format!("öffentlich gestört seit {}, Funnel um {} neu eingerichtet", at(120), at(810)));
        // A new outage soon after an attempt that helped: said, and tried when the ten minutes
        // are over.
        let (seen, _, heals) = drive(vec![down(), down(), UP3, down(), down(), down(), down(), down(), down()]);
        let times: Vec<u64> = seen.iter().map(|(t, _)| *t).collect();
        assert_eq!(times, vec![120, 150, 210, 330, 360, 480, 600, 720, 840]);
        assert_eq!(heals, vec![150, 840]);
        assert_eq!(seen[4].1, vec![format!("Kein Ingress antwortet, zweimal hintereinander; zuletzt um {} neu eingerichtet, nächster Versuch frühestens um {}", at(150), at(750))]);
    }

    #[test]
    fn the_watch_heals_only_what_it_saw() {
        // One look that failed, then one that saw through: nothing to do.
        let (seen, reach, heals) = drive(vec![down(), UP3]);
        assert_eq!(seen.iter().map(|(t, _)| *t).collect::<Vec<_>>(), vec![120, 150]);
        assert!(heals.is_empty());
        assert_eq!(seen[1].1, vec![format!("Öffentlich wieder erreichbar (3 von 3 Ingress-Adressen antworten), gestört seit {}", at(120))]);
        assert!(matches!(reach, Reach::Up { .. }));
        // No internet in between: no attempt, the outage stays one, and it counts afresh.
        let (seen, reach, heals) = drive(vec![down(), Check::Unknown("öffentliches DNS nicht erreichbar".into()), down(), down()]);
        assert_eq!(seen.iter().map(|(t, _)| *t).collect::<Vec<_>>(), vec![120, 150, 270, 300]);
        assert_eq!(heals, vec![300]);
        assert_eq!(seen[1].1, vec!["Von außen nicht prüfbar: öffentliches DNS nicht erreichbar"]);
        assert!(matches!(reach, Reach::Down { since, .. } if since == WALL0 + 120));
        // Not prüfbar from the start.
        let (_, reach, heals) = drive(vec![Check::Unknown("öffentliches DNS nicht erreichbar".into()), Check::Unknown("öffentliches DNS nicht erreichbar".into())]);
        assert!(heals.is_empty());
        assert_eq!(reach, Reach::Unknown { at: WALL0 + 240, why: "öffentliches DNS nicht erreichbar".into() });
        assert_eq!(reach_text(&Reach::Unchecked), None);
        assert_eq!(reach_text(&Reach::Up { at: WALL0, reached: 1, of: 3 }).unwrap(), format!("öffentlich erreichbar über 1 von 3 Ingress-Adressen (geprüft {})", at(0)));
    }

    #[test]
    fn a_click_heals_at_once() {
        let t0 = Instant::now();
        let mut w = Watch::new(t0);
        let mut n = 0;
        let mut heal = || {
            n += 1;
            "funnel reset, funnel --bg für https://pc.tail1a2b3c.ts.net".to_string()
        };
        let lines = w.heal_now(t0 + Duration::from_secs(5), WALL0 + 5, &mut heal);
        assert_eq!(lines[0], "Tailscale Funnel wird auf Wunsch neu eingerichtet");
        let lines = w.heal_now(t0 + Duration::from_secs(9), WALL0 + 9, &mut heal);
        assert_eq!(lines.len(), 2, "whenever the last attempt was");
        assert_eq!(w.next(), t0 + Duration::from_secs(9) + AFTER_HEAL[0], "looked at a minute later");
        assert_eq!(n, 2);
        // The control: only a running watch takes a click.
        let ctl = WatchCtl::default();
        assert!(!ctl.heal_now());
        ctl.running.store(true, Ordering::SeqCst);
        assert!(ctl.heal_now() && ctl.heal.load(Ordering::SeqCst));
        ctl.stop();
        assert!(!ctl.heal_now() && ctl.stopped());
    }

    /// A stand-in for the Tailscale command line on this system that notes every call but
    /// `status` in `calls` beside it: `funnel reset` answers as `reset` says, `funnel --bg` like
    /// the real one, or (`hangs`) only after half a minute, like the real one on a busy PC.
    fn fake_cli(tag: &str, reset_fails: bool, hangs: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("grindwatch_funnel_cli_{}_{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let (p, script) = (
            dir.join("tailscale.cmd"),
            format!(
                "@echo off\r\nif \"%1\"==\"status\" (\r\n  echo {{\"BackendState\":\"Running\",\"Self\":{{\"DNSName\":\"pc.tail1a2b3c.ts.net.\"}}}}\r\n  exit /b 0\r\n)\r\n>>\"%~dp0calls\" echo %*\r\nif \"%2\"==\"reset\" ({})\r\n{}\r\necho Available on the internet:\r\necho https://pc.tail1a2b3c.ts.net/\r\nexit /b 0\r\n",
                if reset_fails { "echo error: serve config denied 1>&2 & exit /b 1" } else { "exit /b 0" },
                if hangs { "ping -n 91 127.0.0.1 >nul" } else { "rem" }
            ),
        );
        #[cfg(not(windows))]
        let (p, script) = (
            dir.join("tailscale"),
            format!(
                "#!/bin/sh\nif [ \"$1\" = status ]; then echo '{{\"BackendState\":\"Running\",\"Self\":{{\"DNSName\":\"pc.tail1a2b3c.ts.net.\"}}}}'; exit 0; fi\necho \"$@\" >> \"$(dirname \"$0\")/calls\"\nif [ \"$2\" = reset ]; then {}; fi\n{}\necho 'Available on the internet:'; echo 'https://pc.tail1a2b3c.ts.net/'\n",
                if reset_fails { "echo 'error: serve config denied' >&2; exit 1" } else { "exit 0" },
                if hangs { "sleep 90" } else { ":" }
            ),
        );
        std::fs::write(&p, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    fn calls(cli: &Path) -> Vec<String> {
        let text = std::fs::read_to_string(cli.parent().unwrap().join("calls")).unwrap_or_default();
        text.lines().map(|l| l.replace('"', "").trim().to_string()).filter(|l| !l.is_empty()).collect()
    }

    #[test]
    fn healing_resets_and_sets_up_funnel_again() {
        // The stand-in answers at once; the wait is only the limit, and in the release's test
        // run (a thousand tests at once, every new script checked by the virus scanner) 10 s
        // were once not enough for "funnel reset".
        let wait = Duration::from_secs(60);
        let cli = fake_cli("heal", false, false);
        let (reset, state) = heal_with(&cli, 8787, wait);
        assert_eq!((reset.as_str(), state), ("funnel reset", FunnelState::Public("https://pc.tail1a2b3c.ts.net".into())));
        assert_eq!(calls(&cli), vec!["funnel reset", "funnel --bg --https=443 http://127.0.0.1:8787"], "the same command as at the start");
        // A reset that fails does not keep Funnel from being set up again.
        let cli = fake_cli("heal_bad", true, false);
        let (reset, state) = heal_with(&cli, 8787, wait);
        assert_eq!((reset.as_str(), state), ("funnel reset: error: serve config denied", FunnelState::Public("https://pc.tail1a2b3c.ts.net".into())));
        assert_eq!(calls(&cli).len(), 2);
    }

    /// The start of 1.3.139 on 2026-10-17 13:05: Tailscale runs, its funnel command gives no
    /// answer within the wait. The watch still goes, on the address Tailscale names for the PC,
    /// unconfirmed; only a funnel command that ran tells the address for sure.
    #[test]
    fn a_funnel_command_without_answer_is_still_watched() {
        let cli = fake_cli("hangs", false, true);
        let t = Instant::now();
        let (state, name) = open_with(&cli, 8787, Duration::from_secs(2), Duration::from_secs(2), &|_| {});
        // The stand-in hangs 90 s. In the release's test run (every test program at once) giving
        // up took 22.7 s once (18.10.2026), against 15 s allowed then.
        assert!(t.elapsed() < Duration::from_secs(45), "gives up after the wait, not at the end: {:?}", t.elapsed());
        assert_eq!(state, FunnelState::Failed("Tailscale Funnel ohne Antwort".into()));
        assert_eq!(watch_target(&state, name), Some(("https://pc.tail1a2b3c.ts.net".into(), false)));
        // Answered: watched as confirmed.
        let (state, name) = open_with(&fake_cli("answers", false, false), 8787, Duration::from_secs(60), Duration::from_secs(60), &|_| {});
        assert_eq!(watch_target(&state, name), Some(("https://pc.tail1a2b3c.ts.net".into(), true)));
        // Nothing to look at: no address known, Funnel waiting to be allowed, no Tailscale.
        let url = Some("https://pc.tail1a2b3c.ts.net".to_string());
        assert_eq!(watch_target(&FunnelState::Failed("Tailscale nennt keine Adresse".into()), None), None);
        for state in [FunnelState::NeedsApproval("https://login.tailscale.com/f/funnel?node=nAbC123".into()), FunnelState::NotConnected, FunnelState::NotInstalled, FunnelState::Off] {
            assert_eq!(watch_target(&state, url.clone()), None, "{state:?}");
        }
    }
}
