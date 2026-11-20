//! In-app updates. Finished versions come from the common market server (the PC that collects
//! the prices, reached through Tailscale Funnel), which offers the program `Grindwatch.exe` and
//! its SHA-256 in `Grindwatch.exe.sha256` (see `market_server::release_files`). Its answer has
//! the form of a GitHub release, so a release repository could take over again.
//!
//! * Check: at start and every hour a GET of the version on offer (a conditional request with
//!   the last ETag costs nothing, a rate limit is waited out, and after any other failure the
//!   next try comes in a quarter hour). A newer version only shows a button; nothing is
//!   installed without the player's click.
//! * Line: the tracker keeps one request to the market server open (`listen`), which the server
//!   answers the moment another version is on offer; the tracker checks at once and the button
//!   shows within seconds of a release, also on a tracker that sends nothing to the market.
//! * Hint: every answer of the market server names the version on offer (`VERSION_HEADER`).
//!   The market thread passes it on with each upload or query (`hint`), and a newer one than
//!   known starts a check at once, so the button shows within minutes of a release instead of
//!   up to an hour later. At most one such check per `HINT_GAP`, and a version the check does not
//!   find on offer asks no more, so a stale or wrong header costs next to nothing.
//! * Install: the version on offer is checked again first, since it may have moved on since the
//!   button appeared and the same address always serves the newest file (a download checked
//!   against the size of an older release would come out "incomplete" every time). Then the
//!   program is downloaded next to the running exe (from 1.3.231 as the difference to the running
//!   one where the server makes it, about a megabyte instead of 10.7, see `crate::delta`), checked
//!   against its SHA-256, then swapped in. Windows cannot overwrite a running exe but can rename it, so the running one becomes
//!   `Grindwatch.alt.exe` and the new one takes its name (same path, so the Start-menu entry and
//!   the autostart stay valid). The new exe is started with `--nach-update`; it closes the old
//!   window the way any newer start does (see `main.rs`) and removes the `.alt.exe` once it
//!   runs. Should the new one not start, the old exe gets its name back. A failure that may
//!   pass (no connection, the server down, a release landing under the download) is tried again
//!   by itself a few times (`INSTALL_RETRIES`), until "Später".
//! * Automatic (`Updater::auto`, the setting "Neue Versionen automatisch installieren", off until
//!   the player turns it on): the same install without the click, only while no store or Shop
//!   Search is open and no store row waits for its map (a restart there loses them), and only a
//!   version tested on the PC of the market server: its tracker runs that version, its window
//!   has gone on `market_server::TEST_TIME` (1 minute) without hanging, and no program error
//!   happened there (`note_panic`). The server names it in `READY_HEADER`, the update line hears
//!   of it the moment it is so, and it goes in at once; also a try again after a failed automatic
//!   install takes only that version, never a newer one released meanwhile. Once the tries by
//!   themselves are used up while the server is out of reach, it starts again as soon as the
//!   server answers (`State::resume_due`; until 1.3.180 it stayed failed until a click). A version that hangs
//!   there (1.3.109) never goes out by itself. Until 1.3.126 a tracker waited half an hour after
//!   a version came out (the user on 2026-10-17: "2min nachdem es bei mir im test gelaufen ist
//!   ohne probleme", 1.3.127, then "1min nachdem sie bei mir ohne fehler laufen"). Not on the PC
//!   with the market server, where the release script installs.
//! * Asked by the operator (from 1.3.280): an installation the operator names in `WANTED_FILE`
//!   next to the market server's database (or all with "alle"), with the end of the request,
//!   gets the tested version the same way, also with the setting off: the server says so in
//!   `WANTED_HEADER` on the update line, at once when it changes (`State::wanted`). Same rules
//!   as the automatic install (tested version only, never with a store open, not on the server's
//!   PC). Why: on 2026-11-11 a new player with three clients at 250 % UI scaling (install
//!   20209f8c) sent no market data; 1.3.277 fixed it, but the tracker had automatic updates off
//!   and stayed on 1.3.276 reading nothing, and nothing the server said could change that.
//! * Held by the operator (`crate::updateblock`, from the server of 1.3.299): an installation the
//!   operator names in `update-sperre.json` next to the market server's database hears of no
//!   release; its check and the download page give it its own version. The check names the
//!   installation from 1.3.299 (`Checker::set_install`), so another tracker at the same address
//!   is not held with it.
//! * Notes: every step and failure, with its time, goes to `update-verlauf.txt` in the data
//!   folder (`Options::log`), for the day a player says the update does not work.
//!
//! Only reads from the server; nothing is ever sent but the request itself, with the
//! installation's random id on the update line and (from 1.3.299) the check.

pub mod http;
pub mod sha256;

use serde::Deserialize;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The version on offer at the common market server (`market::BUILTIN_SERVER`).
pub const DEFAULT_URL: &str = "https://vmd211150.contaboserver.net/api/v1/update";
/// Where players find the newest version, for a manual download.
pub const RELEASES_PAGE: &str = "https://vmd211150.contaboserver.net/download";
/// Release files from the official server come from here and nowhere else.
const DOWNLOAD_ORIGIN: &str = "https://vmd211150.contaboserver.net/download/";
pub const EXE_ASSET: &str = "Grindwatch.exe";
pub const SHA_ASSET: &str = "Grindwatch.exe.sha256";
/// The difference from the running version to the one on offer (`crate::delta`), asked with the
/// checksums of both (`?von=…&zu=…`); market servers from 1.3.231 list it with the release.
pub const PATCH_ASSET: &str = "Grindwatch.exe.patch";
/// The argument the new exe is started with after an update.
pub const AFTER_UPDATE: &str = "--nach-update";
/// Environment variable with another URL for the release JSON (a local test server).
pub const URL_VAR: &str = "GRINDWATCH_UPDATE_URL";
/// The header in every answer of the market server that names the version on offer (see
/// `market_server`, `hint`).
pub const VERSION_HEADER: &str = "X-Grindwatch-Version";
/// The header that names the version on offer once it is tested on the server's PC (see
/// `market_server::TEST_TIME`): automatic updates take only that one, at once.
pub const READY_HEADER: &str = "X-Grindwatch-Tested";
/// The header of the update line's answer while the operator asks this installation to update
/// (seconds left of the request, `WANTED_FILE`): the tested version goes in as with automatic
/// updates on.
pub const WANTED_HEADER: &str = "X-Grindwatch-Update";
/// The operator's update requests next to the market server's database, as `debugreq::FILE`:
/// `{"<installation or its first 8 or more characters, or alle>": "2026-11-12 18:00"}`.
pub const WANTED_FILE: &str = "update-anfordern.json";

/// One small request (about 1.5 KB) an hour: a new version shows its button the same hour, not
/// up to six hours later, which on a day of several releases left players without a button.
pub const CHECK_EVERY: Duration = Duration::from_secs(3600);
/// Next try after a failed check, whatever failed (offline at autostart, the tunnel to the server
/// down, a certificate problem on the way): one small request every quarter hour costs nothing,
/// and six hours without a button are long. Only a rate limit is waited out as the server asks.
pub const RETRY_AFTER_ERROR: Duration = Duration::from_secs(15 * 60);
/// Wait before an automatic install that Windows' application control blocked
/// (`UpdError::Blocked`) goes in again: the file's standing with it grows as the release goes
/// round; a try every quarter hour would only download it again and again.
pub const RETRY_AFTER_BLOCK: Duration = Duration::from_secs(60 * 60);
/// Windows' errors for a program its application control does not let start: "An Application
/// Control policy has blocked this file" (ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION), and its
/// reputation check that could not be made offline (ERROR_SYSTEM_INTEGRITY_REPUTATION_OFFLINE).
const BLOCKED_BY_POLICY: [i32; 2] = [4551, 4583];
/// Least time between two checks a hint asks for (see `Updater::nudge`): the market traffic
/// brings a hint every two minutes or more often, and a header that names a version which is not
/// on offer (stale, from another server, made up) must not turn into a check per upload.
pub const HINT_GAP: Duration = Duration::from_secs(5 * 60);
/// Pauses before a failed install is tried again by itself (see `UpdError::retryable`): about
/// eight minutes in all, with a fresh check of what is on offer before every try. The player
/// clicked once; a short outage of the server must not leave the update to a second click.
pub const INSTALL_RETRIES: [Duration; 6] = [Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(30), Duration::from_secs(60), Duration::from_secs(120), Duration::from_secs(240)];
/// Longest wait for any single step of a request (connect, answer, next piece of a download).
const TIMEOUT: Duration = Duration::from_secs(30);
/// Longest the market server keeps an update line open without news (`listen`): then it answers
/// "nothing new" and the tracker opens the next one at once.
pub const LINE_HOLD: Duration = Duration::from_secs(55);
/// First pause before the line is opened again after a failure (the server restarting for a
/// release, no connection); it doubles up to `LINE_RETRY_MAX`.
const LINE_RETRY: Duration = Duration::from_secs(5);
/// Longest pause of the line after failures: the tracker hears within a minute that the server
/// answers again. Until 1.3.180 it was `RETRY_AFTER_ERROR`; after the Funnel outages of
/// 2026-10-17 (21:08–21:20, 21:40–21:51) a line could stay silent a quarter of an hour longer.
const LINE_RETRY_MAX: Duration = Duration::from_secs(60);
/// Versions taken back: their window hangs at the start (they held its lock through the update
/// line, see `listen`). A market server never offers them, a tracker never installs them.
pub const BANNED: [&str; 2] = ["1.3.109", "1.3.110"];
/// Far above any real tracker exe (about 15 MB), far below anything that would hurt.
const MAX_EXE: u64 = 256 << 20;
const MAX_JSON: u64 = 2 << 20;
const MAX_SHA_FILE: u64 = 64 << 10;

pub fn user_agent() -> String {
    format!("Grindwatch/{}", env!("CARGO_PKG_VERSION"))
}

/// The URL of the release JSON: `GRINDWATCH_UPDATE_URL` (a test server), else the common
/// server on Windows. Other systems only run development builds, which a Windows release must never
/// replace, so they check only against a test server.
pub fn update_url() -> Option<String> {
    let var = std::env::var(URL_VAR).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    if var.is_some() {
        return var;
    }
    cfg!(windows).then(|| DEFAULT_URL.to_string())
}

/// A program error (panic) in any thread of this run, noted by the panic hook (`note_panic`).
static PANICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// From the panic hook in `main.rs`: this run had a program error, so on the PC of the market
/// server the version it runs is not tested (`market_server::TEST_TIME`) and goes out to nobody
/// by itself.
pub fn note_panic() {
    PANICKED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether this run had a program error (`note_panic`).
pub fn panicked() -> bool {
    PANICKED.load(std::sync::atomic::Ordering::SeqCst)
}

// ---------------------------------------------------------------------------------------------
// Versions

/// One dot-separated part of a pre-release ("beta", "2").
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    Num(u64),
    Text(String),
}

/// A semantic version (`1.2.3`, `1.3.0-beta.2`); build metadata (`+…`) is ignored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Vec<Ident>,
}

impl Version {
    /// One of the versions taken back (`BANNED`).
    pub fn banned(&self) -> bool {
        BANNED.iter().any(|b| Version::parse(b).as_ref() == Some(self))
    }

    /// `1.2.3`, also as a tag (`v1.2.3`); missing minor or patch count as 0.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let mut nums = core.split('.').map(|p| if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) { p.parse::<u64>().ok() } else { None });
        let major = nums.next()??;
        let minor = nums.next().unwrap_or(Some(0))?;
        let patch = nums.next().unwrap_or(Some(0))?;
        if nums.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(p) => p
                .split('.')
                .map(|id| {
                    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                        None
                    } else if id.bytes().all(|b| b.is_ascii_digit()) {
                        id.parse().ok().map(Ident::Num)
                    } else {
                        Some(Ident::Text(id.to_string()))
                    }
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Version { major, minor, patch, pre })
    }

    /// The version of this program.
    pub fn current() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION")
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)).then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
            // A pre-release comes before its release.
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.pre.cmp(&other.pre),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (i, id) in self.pre.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match id {
                Ident::Num(n) => write!(f, "{}", n)?,
                Ident::Text(t) => f.write_str(t)?,
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Errors

#[derive(Clone, Debug, PartialEq)]
pub enum UpdError {
    /// No connection (offline, name not resolved, refused).
    Offline,
    Timeout,
    /// The secure connection failed (certificate, TLS interception).
    Tls,
    /// GitHub's limit for requests without login; until when (Unix time), if it said so.
    RateLimited(Option<u64>),
    /// The releases repository has no release yet (404).
    NoRelease,
    /// 5xx.
    Server(u16),
    /// Any other unexpected HTTP status.
    Http(u16),
    BadAnswer,
    /// The newer release has no `Grindwatch.exe` (yet).
    NoAsset,
    /// Neither a `.sha256` file nor a hash in the release text: never installed unchecked.
    NoChecksum,
    /// The release file comes from somewhere other than GitHub.
    BadSource,
    TooLarge,
    /// Fewer bytes than the release says.
    Incomplete,
    /// The SHA-256 of the download differs from the published one.
    Mismatch,
    /// The file is no Windows program.
    NotAnExe,
    /// The checked download was gone or changed on disk before it went in (Helly, 18.10.2026
    /// 00:14: deleted under the running download, "0 Bytes", then not found for the swap).
    Vanished,
    /// Writing the download failed (the system's text).
    Write(String),
    /// The running exe could not be set aside or the new one not put in its place; nothing changed.
    Replace(String),
    /// The new version did not start; the old one is back.
    Start,
    /// Windows' application control (Smart App Control) refused to start the new version (the
    /// system's text); the old one is back. Its verdict rests on what the cloud knows of a file
    /// and changes as a release goes round: on 15.11.2026 1.3.290 was "blocked by an Application
    /// Control policy (os error 4551)" on a player's PC at 13:46, and the same file went in by a
    /// click at 16:55. An automatic install tries again by itself after `RETRY_AFTER_BLOCK`.
    Blocked(String),
    /// The new version did not start and the old one could not be put back.
    RollbackFailed(String),
    /// Updates only exist for the Windows version.
    Unsupported,
}

impl UpdError {
    /// Worth another automatic check soon.
    pub fn transient(&self) -> bool {
        matches!(self, UpdError::Offline | UpdError::Timeout | UpdError::Server(_) | UpdError::BadAnswer)
    }

    /// A failed install worth trying again by itself: the connection or the server may come
    /// back, a rate limit passes, and a download that came out wrong (another size or checksum
    /// than announced) usually means a newer version landed on the server in between, which the
    /// next try picks up after a fresh check; a download that went missing before it was put in
    /// place is simply fetched again. Everything about this PC (disk full, the exe not
    /// replaceable, the new version not starting) stays with the player.
    pub fn retryable(&self) -> bool {
        self.transient() || matches!(self, UpdError::RateLimited(_) | UpdError::NoAsset | UpdError::Incomplete | UpdError::Mismatch | UpdError::Vanished)
    }

    /// A failure on the way to the server that an automatic install takes up again once the
    /// server answers (`State::resume_due`), after its tries by themselves are used up: all of
    /// `retryable` but a rate limit, whose time the server names.
    pub fn resumable(&self) -> bool {
        self.retryable() && !matches!(self, UpdError::RateLimited(_)) || matches!(self, UpdError::Blocked(_))
    }

    /// Plain words for the window, in the player's language (German in the tests).
    pub fn german(&self) -> String {
        use crate::{tr, trf};
        match self {
            UpdError::Offline => tr!("Keine Verbindung zum Update-Server. Internet prüfen und später noch mal versuchen.").into(),
            UpdError::Timeout => tr!("Der Update-Server antwortet nicht (Zeitüberschreitung). Später noch mal versuchen.").into(),
            UpdError::Tls => tr!("Sichere Verbindung zum Update-Server fehlgeschlagen (Zertifikat). Datum und Uhrzeit des PCs prüfen; manche Virenscanner stören hier.").into(),
            UpdError::RateLimited(until) => match until.and_then(local_hhmm) {
                Some(t) => trf!("Der Update-Server bremst gerade zu viele Anfragen. Ab {} Uhr geht es wieder.", t),
                None => tr!("Der Update-Server bremst gerade zu viele Anfragen. In einer Stunde geht es wieder.").into(),
            },
            UpdError::NoRelease => tr!("Auf dem Update-Server ist gerade keine Version bereitgestellt.").into(),
            UpdError::Server(code) => trf!("Der Update-Server hat gerade Probleme (Fehler {}). Später noch mal versuchen.", code),
            UpdError::Http(code) => trf!("Der Update-Server meldet Fehler {}. Später noch mal versuchen.", code),
            UpdError::BadAnswer => tr!("Unerwartete Antwort vom Update-Server. Später noch mal versuchen.").into(),
            UpdError::NoAsset => tr!("Zu dieser Version gibt es noch keine Programmdatei. Später noch mal versuchen.").into(),
            UpdError::NoChecksum => tr!("Zu dieser Version fehlt die Prüfsumme. Ungeprüft wird nichts installiert.").into(),
            UpdError::BadSource => tr!("Die Programmdatei liegt nicht auf dem Update-Server. Ungeprüft wird nichts installiert.").into(),
            UpdError::TooLarge => tr!("Die Programmdatei ist viel zu groß. Es wurde nichts geändert.").into(),
            UpdError::Incomplete => tr!("Der Download ist unvollständig. Es wurde nichts geändert, bitte noch mal versuchen.").into(),
            UpdError::Mismatch => tr!("Die heruntergeladene Datei ist beschädigt (Prüfsumme stimmt nicht). Es wurde nichts geändert, bitte noch mal versuchen.").into(),
            UpdError::NotAnExe => tr!("Die heruntergeladene Datei ist kein Windows-Programm. Es wurde nichts geändert.").into(),
            UpdError::Vanished => tr!("Die heruntergeladene Datei war vor dem Einsetzen weg oder verändert (oft ein Virenscanner). Es wurde nichts geändert, der Tracker lädt sie gleich noch einmal.").into(),
            UpdError::Write(e) => trf!("Die neue Version konnte nicht gespeichert werden ({}). Ist die Festplatte voll? Es wurde nichts geändert.", e),
            UpdError::Replace(e) => trf!("Das Programm konnte nicht ersetzt werden ({}). Die bisherige Version läuft weiter.", e),
            UpdError::Start => tr!("Die neue Version ließ sich nicht starten. Die bisherige Version ist wiederhergestellt und läuft weiter.").into(),
            UpdError::Blocked(_) => tr!("Windows (Smart App Control) hat den Start der neuen Version blockiert. Die bisherige Version läuft weiter; mit Auto-Update versucht der Tracker es in einer Stunde wieder.").into(),
            UpdError::RollbackFailed(e) => trf!(
                "Die neue Version ließ sich nicht starten, und die bisherige konnte nicht zurückgeholt werden ({}). Bitte den Tracker neu herunterladen: {}",
                e,
                RELEASES_PAGE
            ),
            UpdError::Unsupported => tr!("Updates gibt es nur für die Windows-Version.").into(),
        }
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn local_hhmm(unix: u64) -> Option<String> {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt(unix as i64, 0).single().map(|t| t.format("%H:%M").to_string())
}

// ---------------------------------------------------------------------------------------------
// Releases

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// The SHA-256 GitHub computed itself on upload (hex), where it reports one.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub tag: String,
    /// The release text (Markdown), see `notes_plain`.
    pub body: String,
    pub page: String,
    pub exe: Option<Asset>,
    pub sha_file: Option<Asset>,
    /// Where the difference to the running version comes from (`PATCH_ASSET`), if the server
    /// makes them.
    pub patch: Option<Asset>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    digest: Option<String>,
}

/// A release as the GitHub API returns it (`GET /repos/{owner}/{repo}/releases/latest`).
pub fn parse_release(json: &str) -> Result<Release, UpdError> {
    let r: GhRelease = serde_json::from_str(json).map_err(|_| UpdError::BadAnswer)?;
    let version = Version::parse(&r.tag_name).ok_or(UpdError::BadAnswer)?;
    if r.draft {
        return Err(UpdError::NoRelease);
    }
    let asset = |name: &str| {
        r.assets
            .iter()
            // "new": still being uploaded.
            .find(|a| a.name.eq_ignore_ascii_case(name) && a.state.as_deref().is_none_or(|s| s == "uploaded"))
            .map(|a| Asset {
                name: a.name.clone(),
                url: a.browser_download_url.clone(),
                size: a.size,
                sha256: a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).filter(|h| is_sha256(h)).map(str::to_ascii_lowercase),
            })
    };
    Ok(Release {
        version,
        tag: r.tag_name.clone(),
        body: r.body.clone().unwrap_or_default(),
        // Opened in the browser by a click, so only ever a web page.
        page: r.html_url.clone().filter(|u| u.starts_with("https://")).unwrap_or_else(|| RELEASES_PAGE.to_string()),
        exe: asset(EXE_ASSET),
        sha_file: asset(SHA_ASSET),
        patch: asset(PATCH_ASSET),
    })
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The SHA-256 in a `sha256sum` file or a release text: on a line that names the exe or says
/// "sha", else the only one in the text.
pub fn find_sha256(text: &str) -> Option<String> {
    let mut lone = Vec::new();
    for line in text.lines() {
        let low = line.to_lowercase();
        let named = low.contains(&EXE_ASSET.to_lowercase()) || low.contains("sha");
        for word in line.split(|c: char| !c.is_ascii_alphanumeric()) {
            if is_sha256(word) {
                if named {
                    return Some(word.to_ascii_lowercase());
                }
                lone.push(word.to_ascii_lowercase());
            }
        }
    }
    lone.dedup();
    (lone.len() == 1).then(|| lone.remove(0))
}

/// The release text for players: Markdown marks taken out, no checksums, at most 3000 characters.
pub fn notes_plain(body: &str) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<(regex::Regex, regex::Regex)> = OnceLock::new();
    let (comment, link) = RE.get_or_init(|| (regex::Regex::new(r"(?s)<!--.*?-->").unwrap(), regex::Regex::new(r"\[([^\]]+)\]\([^)]*\)").unwrap()));
    let body = comment.replace_all(body, "");
    let mut out: Vec<String> = Vec::new();
    for line in body.lines() {
        if line.split(|c: char| !c.is_ascii_alphanumeric()).any(is_sha256) {
            continue;
        }
        let t = line.trim_end();
        let lead = t.trim_start();
        let t = if let Some(rest) = lead.strip_prefix(['-', '*', '+']).filter(|r| r.starts_with(' ')) {
            format!("• {}", rest.trim_start())
        } else if lead.starts_with('#') {
            lead.trim_start_matches('#').trim_start().to_string()
        } else {
            t.to_string()
        };
        let t = link.replace_all(&t, "$1").replace("**", "").replace("__", "").replace('`', "");
        if t.trim().is_empty() && out.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        out.push(if t.trim().is_empty() { String::new() } else { t });
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    let text = out.join("\n");
    if text.chars().count() > 3000 {
        text.chars().take(3000).collect::<String>() + " …"
    } else {
        text
    }
}

/// Whether a release file may be downloaded: from the official server only its own download
/// files (and only over HTTPS); a test server set by `GRINDWATCH_UPDATE_URL` serves its own.
pub fn download_allowed(file_url: &str, api_url: &str) -> bool {
    if api_url == DEFAULT_URL {
        file_url.starts_with(DOWNLOAD_ORIGIN) && http::split_url(file_url).is_some()
    } else {
        http::split_url(file_url).is_some()
    }
}

// ---------------------------------------------------------------------------------------------
// Checking

#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// A newer version with its program: offer it.
    Newer(Release),
    /// This is the newest version.
    Current,
    /// A newer version without its program file yet (still being uploaded).
    NotReady(Version),
}

/// Asks GitHub for the newest release; keeps the ETag and the answer for conditional requests
/// and waits out a rate limit.
pub struct Checker {
    url: String,
    current: Version,
    etag: Option<String>,
    cached: Option<Release>,
    /// No request before this Unix time (rate limit).
    blocked_until: Option<u64>,
    /// The installation's random id, named to a market server (`set_install`).
    install: Option<String>,
}

impl Checker {
    pub fn new(url: &str, current: Version) -> Checker {
        Checker { url: url.to_string(), current, etag: None, cached: None, blocked_until: None, install: None }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// The installation's random id, as the update line names it (`State::report`): from 1.3.299
    /// the check names it to a market server too (`?install=`), so the operator's update block
    /// (`crate::updateblock`) tells this tracker from another at the same address. Never to
    /// another source (a release repository).
    pub fn set_install(&mut self, install: Option<String>) {
        self.install = install;
    }

    /// The address of one check: the release's, with the installation for a market server.
    fn ask_url(&self) -> String {
        match self.install.as_deref().filter(|_| line_url(&self.url).is_some()) {
            Some(i) => format!("{}?install={}", self.url, crate::market_net::enc(i)),
            None => self.url.clone(),
        }
    }

    pub fn check(&mut self) -> Result<Found, UpdError> {
        if let Some(until) = self.blocked_until {
            if unix_now() < until {
                return Err(UpdError::RateLimited(Some(until)));
            }
            self.blocked_until = None;
        }
        let etag = self.etag.clone().filter(|_| self.cached.is_some());
        let mut headers = vec![("Accept", "application/vnd.github+json"), ("X-GitHub-Api-Version", "2022-11-28")];
        if let Some(e) = &etag {
            headers.push(("If-None-Match", e.as_str()));
        }
        let mut body = Vec::new();
        let reply = http::get(&self.ask_url(), &headers, TIMEOUT, MAX_JSON, &mut |b| {
            body.extend_from_slice(b);
            Ok(())
        })?;
        let release = match reply.status {
            200 => {
                let r = parse_release(&String::from_utf8_lossy(&body))?;
                self.etag = reply.etag.clone();
                self.cached = Some(r.clone());
                r
            }
            304 => self.cached.clone().ok_or(UpdError::BadAnswer)?,
            404 => {
                self.cached = None;
                return Err(UpdError::NoRelease);
            }
            403 | 429 => {
                let limited = reply.status == 429 || reply.rate_remaining == Some(0) || reply.retry_after.is_some() || reply.error_body.to_lowercase().contains("rate limit");
                if !limited {
                    return Err(UpdError::Http(reply.status));
                }
                let now = unix_now();
                // Primary limit: until the reset; secondary: Retry-After, else at least a minute.
                let until = match (reply.rate_remaining, reply.rate_reset, reply.retry_after) {
                    (_, _, Some(s)) => now + s.max(1),
                    (Some(0), Some(reset), _) if reset > now => reset,
                    _ => now + 60,
                };
                self.blocked_until = Some(until);
                return Err(UpdError::RateLimited(Some(until)));
            }
            s @ 500..=599 => return Err(UpdError::Server(s)),
            s => return Err(UpdError::Http(s)),
        };
        // A version taken back is no update, whoever offers it.
        Ok(if release.version <= self.current || release.version.banned() {
            Found::Current
        } else if release.exe.is_some() {
            Found::Newer(release)
        } else {
            Found::NotReady(release.version)
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Downloading and swapping

/// The running exe while it is set aside during an update: `Grindwatch.alt.exe`.
pub fn alt_path(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("{}.alt.exe", stem(exe)))
}

/// Where the new version is downloaded to, next to the exe (same folder, so the swap is a mere
/// rename on the same drive).
pub fn download_path(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("{}.download", stem(exe)))
}

fn stem(exe: &Path) -> String {
    exe.file_stem().map_or_else(|| "Grindwatch".to_string(), |s| s.to_string_lossy().into_owned())
}

/// The SHA-256 the download must have: from the `.sha256` file, else from the release text,
/// else the one GitHub computed on upload.
fn expected_sha256(rel: &Release, api_url: &str) -> Result<String, UpdError> {
    if let Some(a) = &rel.sha_file {
        if !download_allowed(&a.url, api_url) {
            return Err(UpdError::BadSource);
        }
        let mut text = Vec::new();
        let reply = http::get(&a.url, &[], TIMEOUT, MAX_SHA_FILE, &mut |b| {
            text.extend_from_slice(b);
            Ok(())
        })?;
        return match reply.status {
            200 => find_sha256(&String::from_utf8_lossy(&text)).ok_or(UpdError::NoChecksum),
            s @ 500..=599 => Err(UpdError::Server(s)),
            s => Err(UpdError::Http(s)),
        };
    }
    find_sha256(&rel.body).or_else(|| rel.exe.as_ref().and_then(|a| a.sha256.clone())).ok_or(UpdError::NoChecksum)
}

/// Whether the bytes start like a Windows program. Development builds run on other systems and
/// are tested with stand-ins, so only Windows insists.
pub fn looks_like_exe(start: &[u8]) -> bool {
    !cfg!(windows) || start.starts_with(b"MZ")
}

/// The exes this process is installing a new version of (`Busy`): the clean-up of leftovers
/// next to them (`clean_up`) keeps its hands off the download and the old exe meanwhile.
static INSTALLING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn installing(exe: &Path) -> bool {
    INSTALLING.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p == exe)
}

/// An install of a new version of `exe` under way in this process, from the download until the
/// new version runs or the old one is back.
struct Busy(PathBuf);

impl Busy {
    fn new(exe: &Path) -> Busy {
        INSTALLING.lock().unwrap_or_else(|e| e.into_inner()).push(exe.to_path_buf());
        Busy(exe.to_path_buf())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        let mut list = INSTALLING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = list.iter().position(|p| *p == self.0) {
            list.remove(k);
        }
    }
}

/// Size and SHA-256 of the file as it is on disk.
fn file_sha256(path: &Path) -> std::io::Result<(u64, String)> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hash = sha256::Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut len = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok((len, sha256::hex(&hash.finish())));
        }
        hash.update(&buf[..n]);
        len += n as u64;
    }
}

/// Downloads the program of `rel` next to `exe` and checks it. Returns the checked file; on any
/// error nothing is left behind. `progress(done, total)` follows the download. The checksum
/// holds for the file on disk too, not only for the bytes that came in: a file deleted or
/// written to under the running download is `Vanished`.
pub fn download(rel: &Release, exe: &Path, api_url: &str, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, UpdError> {
    download_noting(rel, exe, api_url, progress, &mut |_| {})
}

/// The largest difference taken (`crate::delta`): far above two releases' 1 to 2 MB.
const MAX_PATCH: u64 = 64 << 20;

/// `download`, first as the difference from `exe` to the version on offer where the server makes
/// them (`Release::patch`, `crate::delta`): about a megabyte instead of the whole program. The
/// result is checked like a downloaded program; whatever fails on that way leaves the whole
/// download as before. `note` hears which way it came.
pub fn download_noting(rel: &Release, exe: &Path, api_url: &str, progress: &mut dyn FnMut(u64, u64), note: &mut dyn FnMut(String)) -> Result<PathBuf, UpdError> {
    use std::io::Write;
    let asset = rel.exe.as_ref().ok_or(UpdError::NoAsset)?;
    if !download_allowed(&asset.url, api_url) {
        return Err(UpdError::BadSource);
    }
    let want = expected_sha256(rel, api_url)?;
    let path = download_path(exe);
    let _busy = Busy::new(exe);
    if let Some(p) = rel.patch.as_ref().filter(|p| download_allowed(&p.url, api_url)) {
        match by_patch(&p.url, asset.size, exe, &want, &path, progress) {
            Ok(bytes) => {
                note(format!("als Unterschied zur laufenden Version geladen: {} Bytes statt {} Bytes", bytes, asset.size));
                return Ok(path);
            }
            Err(why) => {
                let _ = std::fs::remove_file(&path);
                note(format!("Unterschied zur laufenden Version nicht genutzt ({}), lade das ganze Programm", why));
            }
        }
    }
    let result = (|| {
        let mut file = std::fs::File::create(&path).map_err(|e| UpdError::Write(e.to_string()))?;
        let mut hash = sha256::Sha256::new();
        let mut head = Vec::with_capacity(2);
        let mut done = 0u64;
        progress(0, asset.size);
        let reply = http::get(&asset.url, &[], TIMEOUT, MAX_EXE, &mut |b| {
            if head.len() < 2 {
                head.extend(b.iter().take(2 - head.len()));
            }
            hash.update(b);
            file.write_all(b).map_err(|e| UpdError::Write(e.to_string()))?;
            done += b.len() as u64;
            progress(done, asset.size);
            Ok(())
        })?;
        match reply.status {
            200 => {}
            s @ 500..=599 => return Err(UpdError::Server(s)),
            s => return Err(UpdError::Http(s)),
        }
        // On disk before it replaces the program: a power cut must not leave half an exe.
        file.sync_all().map_err(|e| UpdError::Write(e.to_string()))?;
        if done == 0 || (asset.size > 0 && done != asset.size) {
            return Err(UpdError::Incomplete);
        }
        if sha256::hex(&hash.finish()) != want {
            return Err(UpdError::Mismatch);
        }
        if !looks_like_exe(&head) {
            return Err(UpdError::NotAnExe);
        }
        drop(file);
        match file_sha256(&path) {
            Ok((len, sha)) if len == done && sha == want => Ok(()),
            _ => Err(UpdError::Vanished),
        }
    })();
    match result {
        Ok(()) => Ok(path),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(e)
        }
    }
}

/// The new version made from `exe` and the difference at `url` (`crate::delta`), written to
/// `path` and checked like a downloaded program: its size (`size`, 0 for unknown), its checksum
/// `want`, the start of a program, the file on disk. The bytes of the difference, or why not.
fn by_patch(url: &str, size: u64, exe: &Path, want: &str, path: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<u64, String> {
    use std::io::Write;
    let old = std::fs::read(exe).map_err(|e| format!("das laufende Programm ist nicht lesbar: {}", e))?;
    let sep = if url.contains('?') { '&' } else { '?' };
    let ask = format!("{}{}von={}&zu={}", url, sep, sha256::digest_hex(&old), want);
    let mut patch = Vec::new();
    progress(0, 0);
    let reply = http::get(&ask, &[], TIMEOUT, MAX_PATCH, &mut |b| {
        patch.extend_from_slice(b);
        progress(patch.len() as u64, 0);
        Ok(())
    })
    .map_err(|e| format!("{:?}", e))?;
    match reply.status {
        200 => {}
        404 => return Err("der Server hat keinen".into()),
        s => return Err(format!("HTTP {}", s)),
    }
    let new = crate::delta::apply(&old, &patch, want, MAX_EXE).map_err(|e| format!("{:?}", e))?;
    if size > 0 && new.len() as u64 != size {
        return Err(format!("{} Bytes statt {}", new.len(), size));
    }
    if sha256::digest_hex(&new) != want {
        return Err("Prüfsumme stimmt nicht".into());
    }
    if !looks_like_exe(&new) {
        return Err("kein Programm".into());
    }
    let mut file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    file.write_all(&new).and_then(|_| file.sync_all()).map_err(|e| e.to_string())?;
    drop(file);
    match file_sha256(path) {
        Ok((len, sha)) if len == new.len() as u64 && sha == want => {}
        _ => return Err("die Datei ist nach dem Schreiben anders".into()),
    }
    progress(new.len() as u64, new.len() as u64);
    Ok(patch.len() as u64)
}

/// A rename, tried again for up to 10 seconds: right after the download a virus scanner may
/// still hold the new file open.
fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if tries >= 50 || e.kind() == std::io::ErrorKind::NotFound => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// The new version in place of the old: which file is which.
#[derive(Clone, Debug, PartialEq)]
pub struct Swapped {
    pub exe: PathBuf,
    pub alt: PathBuf,
}

/// Puts the checked download `new` in place of `exe`; the old exe becomes `alt_path(exe)`.
/// On failure everything is as before (the download removed); a download gone meanwhile is
/// `Vanished`, and the exe stays untouched.
pub fn swap_in(exe: &Path, new: &Path) -> Result<Swapped, UpdError> {
    if !new.is_file() {
        return Err(UpdError::Vanished);
    }
    let alt = alt_path(exe);
    let fail = |e: std::io::Error| {
        let _ = std::fs::remove_file(new);
        UpdError::Replace(e.to_string())
    };
    // Left from an earlier update whose old process may still be ending.
    if alt.exists() {
        std::fs::remove_file(&alt).map_err(fail)?;
    }
    #[cfg(unix)]
    if let Ok(m) = std::fs::metadata(exe) {
        // Development builds: the download must stay executable like the program it replaces.
        let _ = std::fs::set_permissions(new, m.permissions());
    }
    rename_retry(exe, &alt).map_err(fail)?;
    if let Err(e) = rename_retry(new, exe) {
        return Err(match std::fs::rename(&alt, exe) {
            Ok(()) => fail(e),
            Err(back) => UpdError::RollbackFailed(back.to_string()),
        });
    }
    Ok(Swapped { exe: exe.to_path_buf(), alt })
}

/// Undoes `swap_in`: the old exe gets its name back, the new one goes.
pub fn roll_back(s: &Swapped) -> Result<(), UpdError> {
    if !s.alt.is_file() {
        return Err(UpdError::RollbackFailed("die bisherige Version fehlt".into()));
    }
    let failed = download_path(&s.exe);
    // Renamed rather than deleted: an exe that just ended may still be mapped for a moment.
    let _ = std::fs::remove_file(&failed);
    rename_retry(&s.exe, &failed).map_err(|e| UpdError::RollbackFailed(e.to_string()))?;
    if let Err(e) = rename_retry(&s.alt, &s.exe) {
        let _ = std::fs::rename(&failed, &s.exe);
        return Err(UpdError::RollbackFailed(e.to_string()));
    }
    let _ = std::fs::remove_file(&failed);
    Ok(())
}

/// Removes what an update left next to `exe`: the old exe (only possible once its process has
/// ended) and a download that never got in place. True once neither is there. Nothing while an
/// install of this process is under way: on 18.10.2026 at 00:13 Helly's tracker started with a
/// download left from the run before, the automatic install began at once into the same file,
/// and this clean-up, 10 s after the start, deleted it under the running download ("0 Bytes",
/// then "not found", no further try by itself).
pub fn clean_up(exe: &Path) -> bool {
    if installing(exe) {
        return false;
    }
    let mut clean = true;
    for p in [alt_path(exe), download_path(exe)] {
        if p.exists() && std::fs::remove_file(&p).is_err() {
            clean = false;
        }
    }
    clean
}

/// `clean_up` in the background, tried for a while: the old process may take a moment to end.
pub fn spawn_clean_up(exe: PathBuf, delay: Duration) {
    if !alt_path(&exe).exists() && !download_path(&exe).exists() {
        return;
    }
    let _ = std::thread::Builder::new().name("update-cleanup".into()).spawn(move || {
        std::thread::sleep(delay);
        for _ in 0..120 {
            if clean_up(&exe) {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// Starts the new version; it takes over from this one (see `main.rs`).
pub fn start_new(exe: &Path) -> std::io::Result<std::process::Child> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(AFTER_UPDATE);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    cmd.spawn()
}

// ---------------------------------------------------------------------------------------------
// The background thread

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Install {
    #[default]
    Idle,
    Download {
        done: u64,
        total: u64,
    },
    /// Swapped in, the new version is starting.
    Start,
    Failed(UpdError),
}

#[derive(Clone, Debug)]
pub struct State {
    pub current: Version,
    /// No checks here (development build without a test server).
    pub disabled: bool,
    pub checking: bool,
    /// When the last check ended and how.
    pub checked: Option<(chrono::DateTime<chrono::Local>, Result<(), UpdError>)>,
    /// A newer version that can be installed.
    pub available: Option<Release>,
    /// Since when a newer version is on offer (the first one found this run).
    pub newer_since: Option<Instant>,
    /// The version the market server names as tested on its PC (`READY_HEADER`), as the update
    /// line last heard: automatic updates install only that one (`auto_due`).
    pub tested: Option<Version>,
    pub install: Install,
    /// After a failed install that may pass (`UpdError::retryable`): when it is tried again by
    /// itself. `None` once the tries are used up or the player said "Später".
    pub retry_at: Option<Instant>,
    /// When an install used up its tries by itself on a failure on the way to the server
    /// (`UpdError::resumable`): with automatic updates on it starts again once the server has
    /// answered since (`heard`, see `resume_due`). `None` after "Später" or another start.
    pub gave_up: Option<Instant>,
    /// How many installs gave up so in this run.
    gave_ups: u32,
    /// When the market server last answered, on the update line or to a check.
    pub heard: Option<Instant>,
    /// The operator asks this installation to update (`WANTED_HEADER`, as the update line last
    /// heard): the tested version goes in by itself, also with automatic updates off.
    pub wanted: bool,
    /// The new version runs: close the window now.
    pub close_now: bool,
    /// When a hint last asked for a check (`Updater::nudge`).
    hinted_at: Option<Instant>,
    /// A hinted version the check found not on offer: it asks no more.
    refuted: Option<Version>,
    /// What the update line tells the market server besides (`Updater::set_report`): this
    /// installation's random id and whether automatic updates are on.
    report: Option<(String, bool)>,
}

impl State {
    /// Whether an install that gave up (`gave_up`) goes in again by itself (`Updater::auto`): the
    /// server has answered since, and from the second give-up of this run on, `RETRY_AFTER_ERROR`
    /// has passed too, so a connection that breaks off every download does not turn into one
    /// download after another. On 2026-10-17 two trackers with automatic updates gave up on
    /// 1.3.179 at 21:16 (Funnel down 21:08–21:20) and stayed on 1.3.177 with "Das Update hat
    /// nicht geklappt" until a click, also past 1.3.180.
    pub fn resume_due(&self, now: Instant) -> bool {
        matches!(self.install, Install::Failed(_))
            && self.retry_at.is_none()
            && self.gave_up.is_some_and(|at| {
                let wait = match &self.install {
                    Install::Failed(UpdError::Blocked(_)) => Some(RETRY_AFTER_BLOCK),
                    _ if self.gave_ups <= 1 => None,
                    _ => Some(RETRY_AFTER_ERROR),
                };
                self.heard.is_some_and(|h| h > at) && wait.is_none_or(|w| now >= at + w)
            })
    }
}

pub struct Options {
    /// URL of the release JSON; `None`: no checks.
    pub url: Option<String>,
    pub exe: PathBuf,
    pub current: Version,
    /// Pause before the first check, so it does not compete with the start of the window.
    pub first_check: Duration,
    /// How long the new version must keep running before this one closes (it usually closes
    /// this one sooner, see `main.rs`); ending earlier counts as failed to start.
    pub watch: Duration,
    /// Called after every change of the state (the window repaints, also while minimized).
    pub wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Where every step and failure is noted with its time (`update-verlauf.txt` in the data
    /// folder), so a player's "the update does not work" can be looked into. `None`: no notes.
    pub log: Option<PathBuf>,
    /// Least time between two checks hints ask for (`HINT_GAP`).
    pub hint_gap: Duration,
    /// Pauses before a failed install is tried again by itself (`INSTALL_RETRIES`).
    pub retries: &'static [Duration],
}

impl Options {
    /// This program, with the URL from `update_url`.
    pub fn for_this_exe() -> Options {
        Options {
            url: update_url(),
            exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from(EXE_ASSET)),
            current: Version::current(),
            first_check: Duration::from_secs(3),
            watch: Duration::from_secs(5),
            wake: None,
            log: None,
            hint_gap: HINT_GAP,
            retries: &INSTALL_RETRIES,
        }
    }
}

/// Largest size of the notes file; beyond it the oldest lines go.
const LOG_MAX: u64 = 256 * 1024;
const LOG_KEEP: usize = 64 * 1024;

/// One line with the time in the notes file `log`, if there is one. The file is kept small:
/// past `LOG_MAX` only the last `LOG_KEEP` bytes stay. Never fails loudly.
pub fn note(log: Option<&Path>, text: &str) {
    use std::io::Write;
    let Some(path) = log else { return };
    if std::fs::metadata(path).is_ok_and(|m| m.len() > LOG_MAX) {
        if let Ok(all) = std::fs::read(path) {
            let tail = &all[all.len().saturating_sub(LOG_KEEP)..];
            let start = tail.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
            let _ = std::fs::write(path, &tail[start..]);
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(format!("{}  {}\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), text).as_bytes());
    }
}

enum Job {
    Check,
    /// A check because the market server named this version (`Updater::nudge`).
    Hint(Version),
    /// `auto`: started by `Updater::auto`, so only the tested version goes in.
    Install {
        auto: bool,
    },
    /// An install tried again by itself, see `INSTALL_RETRIES`.
    Retry,
}

#[derive(Clone)]
pub struct Updater {
    state: Arc<Mutex<State>>,
    tx: Option<SyncSender<Job>>,
    hint_gap: Duration,
    /// `Options::wake`: what the update line hears reaches the window at once.
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Updater {
    pub fn spawn(opts: Options) -> Updater {
        let state = Arc::new(Mutex::new(State {
            current: opts.current.clone(),
            disabled: opts.url.is_none(),
            checking: false,
            checked: None,
            available: None,
            newer_since: None,
            tested: None,
            install: Install::Idle,
            retry_at: None,
            gave_up: None,
            gave_ups: 0,
            heard: None,
            wanted: false,
            close_now: false,
            hinted_at: None,
            refuted: None,
            report: None,
        }));
        let hint_gap = opts.hint_gap;
        let wake = opts.wake.clone();
        let Some(url) = opts.url.clone() else { return Updater { state, tx: None, hint_gap, wake } };
        let (tx, rx) = sync_channel(4);
        let st = state.clone();
        let line = line_url(&url).map(|l| (l, opts.log.clone()));
        let spawned = std::thread::Builder::new().name("update".into()).spawn(move || worker(rx, st, url, opts));
        let updater = Updater { state, tx: spawned.ok().map(|_| tx), hint_gap, wake };
        if let (Some((line, log)), Some(_)) = (line, &updater.tx) {
            let u = updater.clone();
            let _ = std::thread::Builder::new().name("update-leitung".into()).spawn(move || listen(&line, &u, log.as_deref()));
        }
        updater
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// "Nach Updates suchen".
    pub fn check_now(&self) {
        match &self.tx {
            Some(tx) => {
                if tx.try_send(Job::Check).is_ok() {
                    self.state().checking = true;
                }
            }
            None => self.state().checked = Some((chrono::Local::now(), Err(UpdError::Unsupported))),
        }
    }

    /// "Jetzt aktualisieren" (also "Noch mal versuchen").
    pub fn install(&self) {
        self.start_install(false);
    }

    /// The install of the version on offer, unless one runs; `auto`: only the tested one goes in,
    /// also when it is tried again by itself. True when it started.
    fn start_install(&self, auto: bool) -> bool {
        let Some(tx) = &self.tx else { return false };
        let mut s = self.state();
        if s.available.is_none() || matches!(s.install, Install::Download { .. } | Install::Start) {
            return false;
        }
        if tx.try_send(Job::Install { auto }).is_err() {
            return false;
        }
        s.retry_at = None;
        s.gave_up = None;
        s.install = Install::Download { done: 0, total: s.available.as_ref().and_then(|r| r.exe.as_ref()).map_or(0, |a| a.size) };
        true
    }

    /// The automatic install: with a newer version on offer and nothing installing, it starts
    /// when `auto_due` says so and the tracker is `quiet` (no store, no Shop Search, no store row
    /// waiting for its map). Also an install that gave up while the server was out of reach, once
    /// it answers again (`State::resume_due`). True when it started. Cheap: one lock.
    pub fn auto(&self, quiet: bool) -> bool {
        let due = {
            let s = self.state();
            (s.install == Install::Idle || s.resume_due(Instant::now())) && quiet && auto_due(s.available.as_ref().map(|r| &r.version), s.tested.as_ref())
        };
        due && self.start_install(true)
    }

    /// The installation's random id and whether automatic updates are on, for the update line:
    /// the market server's PC lists every tracker with its version and this switch. Cheap.
    pub fn set_report(&self, install: &str, auto: bool) {
        let mut s = self.state();
        if s.report.as_ref().is_none_or(|(i, a)| i != install || *a != auto) {
            s.report = Some((install.to_string(), auto));
        }
    }

    /// "Später" after a failed install: no more tries by themselves (the player decides when).
    pub fn cancel_retry(&self) {
        let mut s = self.state();
        s.retry_at = None;
        s.gave_up = None;
    }

    /// The market server says `offered` is on offer. Newer than this version and than any found
    /// so far, it starts a check at once; the check, not the hint, decides what is offered. Not
    /// while a check or an install runs, at most once per `Options::hint_gap`, and never again
    /// for a version a check did not find. True when a check was asked for. Cheap: one lock.
    pub fn nudge(&self, offered: &Version) -> bool {
        let Some(tx) = &self.tx else { return false };
        let mut s = self.state();
        let newer = *offered > s.current && s.available.as_ref().is_none_or(|r| *offered > r.version);
        let busy = s.checking || matches!(s.install, Install::Download { .. } | Install::Start);
        let lately = s.hinted_at.is_some_and(|t| t.elapsed() < self.hint_gap);
        if !newer || busy || lately || s.refuted.as_ref() == Some(offered) {
            return false;
        }
        if tx.try_send(Job::Hint(offered.clone())).is_err() {
            return false;
        }
        s.hinted_at = Some(Instant::now());
        s.checking = true;
        true
    }

    /// The update line named `v` (`listen`): true once a check found it or a newer one (the button
    /// shows it), at once or with a check started now and waited for, a minute at most.
    fn learn(&self, v: &Version, log: Option<&Path>) -> bool {
        let found = || self.state().available.as_ref().is_some_and(|r| r.version >= *v);
        if found() {
            return true;
        }
        note(log, &format!("Leitung zum Marktserver: Version {} im Angebot", v));
        self.check_now();
        let until = Instant::now() + Duration::from_secs(60);
        while self.state().checking && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(200));
        }
        found()
    }

    /// Makes this the updater `hint` reaches (the window's, once per process).
    pub fn take_hints(&self) {
        let _ = HINTS.set(self.clone());
    }
}

/// Whether the newer version on offer (`available`) goes in by itself now: when it is the one the
/// market server names as tested on its PC (`tested`, see `READY_HEADER`), at once; any other
/// never, however long it is on offer (the player's click still installs it).
pub fn auto_due(available: Option<&Version>, tested: Option<&Version>) -> bool {
    available.is_some_and(|a| Some(a) == tested)
}

/// The update line of a market server's release address ("…/api/v1/update/wait"); another source
/// (a release repository) has none.
fn line_url(url: &str) -> Option<String> {
    url.ends_with("/api/v1/update").then(|| format!("{}/wait", url))
}

/// One request of the update line: the version last heard of (`have`) and the one last heard of
/// as tested (`tested`, empty for none: the server answers when either changes), and for the
/// market server's list of trackers this one's version (`mine`), its installation and whether
/// automatic updates are on (servers before 1.3.109 ignore them, before 1.3.127 `tested`), and
/// whether it sends its debug data now (`debug`, see `debugreq`: the server answers at once when
/// that should change; before 1.3.226 it ignores it), and how many seconds its window has run
/// this version without a pause (`window`, from 1.3.255; none in a run with a program error):
/// from the operator's installation that is what tests the version on offer for a server without
/// a window of its own (`market_server::wait_for_release`, the Linux VM), and whether it believes
/// the operator asks it to update (`wanted`, from 1.3.280: answered at once when that changes).
#[allow(clippy::too_many_arguments)]
fn line_query(url: &str, have: &Version, tested: Option<&Version>, mine: &Version, report: Option<(String, bool)>, debug: bool, window: Option<u64>, wanted: bool) -> String {
    let enc = crate::market_net::enc;
    let tested = tested.map_or(String::new(), |t| t.to_string());
    let mut q = format!("{}?have={}&tested={}&mine={}", url, enc(&have.to_string()), enc(&tested), enc(&mine.to_string()));
    if let Some((install, auto)) = report {
        q.push_str(&format!("&install={}&auto={}&debug={}&wanted={}", enc(&install), if auto { 1 } else { 0 }, if debug { 1 } else { 0 }, u8::from(wanted)));
        if let Some(w) = window {
            q.push_str(&format!("&window={}", w));
        }
    }
    q
}

/// Keeps the update line open: one request at a time, which the market server answers once the
/// version on offer is another than `have`, else after `LINE_HOLD`, and the next goes out at
/// once. A newer version than this one starts a check (as "Nach Updates suchen" does); only when
/// the check found it is it taken as known, so a check that fails because the server is just
/// restarting for that release is tried again. A server without the line (404, before 1.3.85)
/// leaves it to the hourly check; after a failure the pause grows from `LINE_RETRY`.
fn listen(url: &str, updater: &Updater, log: Option<&Path>) {
    let current = updater.state().current.clone();
    let mut have = current.clone();
    let mut pause = LINE_RETRY;
    let failed = |pause: &mut Duration| {
        let p = *pause;
        *pause = (*pause * 2).min(LINE_RETRY_MAX);
        p
    };
    loop {
        let asked = Instant::now();
        // Taken on its own: a lock taken inside the request stays until the answer, the whole
        // hold, and the window and the check wait for it (1.3.109 and 1.3.110 hung at the start).
        let (report, tested, wanted) = {
            let s = updater.state();
            (s.report.clone(), s.tested.clone(), s.wanted)
        };
        // How long the window has run this version, for the operator's word on a release; a run
        // with a program error says nothing (`note_panic`).
        let window = if panicked() { None } else { crate::market_server::window_running_secs() };
        let reply = crate::market_net::get(&line_query(url, &have, tested.as_ref(), &current, report, crate::debugreq::requested(), window, wanted), &[], LINE_HOLD + TIMEOUT);
        // The version tested on the server's PC, as this answer names it: news too.
        let news = match &reply {
            Ok(r) if r.status == 200 || r.status == 204 => {
                // Whether the server asks for the debug data (`debugreq`) and at what pace, in
                // every answer.
                crate::debugreq::heard(r.debug);
                crate::debugreq::heard_pace(r.pace);
                let now_tested = r.tested.as_deref().and_then(Version::parse);
                let changed = now_tested != tested;
                // Whether the operator asks for the update (`WANTED_HEADER`), in every answer.
                let now_wanted = r.wanted.is_some();
                if now_wanted != wanted {
                    note(log, if now_wanted { "Leitung zum Marktserver: der Betreiber fordert das Update an (es kommt auch ohne Auto-Update, sobald die Version auf dem Server-PC getestet ist)" } else { "Leitung zum Marktserver: Update-Anforderung des Betreibers vorbei" });
                    updater.state().wanted = now_wanted;
                }
                let changed_wanted = now_wanted != wanted;
                // The server answers: an install that gave up while it was out of reach may go
                // in again (`State::resume_due`).
                let back = {
                    let mut s = updater.state();
                    let back = s.gave_up.is_some_and(|at| s.heard.is_none_or(|h| h <= at));
                    s.heard = Some(Instant::now());
                    back
                };
                if back {
                    note(log, "Leitung zum Marktserver: der Server antwortet wieder");
                }
                if changed {
                    if let Some(t) = &now_tested {
                        note(log, &format!("Leitung zum Marktserver: Version {} ist auf dem Server-PC getestet", t));
                    }
                    updater.state().tested = now_tested;
                }
                if changed || back || changed_wanted {
                    // The window decides about the automatic install at once, not within the
                    // 20 seconds it looks by itself (`update_ui`).
                    if let Some(wake) = &updater.wake {
                        wake();
                    }
                }
                changed || changed_wanted
            }
            _ => false,
        };
        let wait = match reply {
            Ok(r) if r.status == 200 || r.status == 204 => match r.version.as_deref().and_then(Version::parse).filter(|v| *v != have) {
                // A newer version than this one, not found by the check (the server restarting).
                Some(v) if v > current && !updater.learn(&v, log) => failed(&mut pause),
                Some(v) => {
                    pause = LINE_RETRY;
                    have = v;
                    Duration::ZERO
                }
                // Nothing new after the hold. An answer at once without news (something in
                // between that does not hold) must not turn into a request per moment.
                None if !news && asked.elapsed() < LINE_HOLD / 2 => failed(&mut pause),
                None => {
                    pause = LINE_RETRY;
                    Duration::ZERO
                }
            },
            Ok(r) if r.status == 404 || r.status == 405 => {
                note(log, "Leitung zum Marktserver: der Server kennt sie nicht, es bleibt bei der stündlichen Prüfung");
                CHECK_EVERY
            }
            Ok(r) if r.status == 429 => Duration::from_secs(r.retry_after.unwrap_or(60).clamp(5, 3600)),
            _ => failed(&mut pause),
        };
        std::thread::sleep(wait);
    }
}

static HINTS: std::sync::OnceLock<Updater> = std::sync::OnceLock::new();

/// The version a market server named in `VERSION_HEADER`, for the updater of this process (see
/// `Updater::nudge`); nothing without one or for anything that is no version. True when a check
/// was asked for.
pub fn hint(offered: &str) -> bool {
    match (HINTS.get(), Version::parse(offered)) {
        (Some(u), Some(v)) => u.nudge(&v),
        _ => false,
    }
}

/// One check, the way the hourly cycle does it: the state follows (`checking`, `available`,
/// `checked`), the window is woken, the notes get a line.
fn check<'a>(checker: &mut Checker, lock: &impl Fn() -> MutexGuard<'a, State>, wake: &impl Fn(), log: &impl Fn(String)) -> Result<Found, UpdError> {
    let install = {
        let mut s = lock();
        s.checking = true;
        s.report.as_ref().map(|(install, _)| install.clone())
    };
    checker.set_install(install);
    wake();
    let r = checker.check();
    let mut s = lock();
    s.checking = false;
    if r.is_ok() {
        s.heard = Some(Instant::now());
    }
    match &r {
        Ok(Found::Newer(rel)) => {
            s.available = Some(rel.clone());
            s.newer_since.get_or_insert_with(Instant::now);
        }
        Ok(_) => {
            s.available = None;
            s.newer_since = None;
        }
        // A failed check keeps what the last one found.
        Err(_) => {}
    }
    s.checked = Some((chrono::Local::now(), r.as_ref().map(|_| ()).map_err(Clone::clone)));
    drop(s);
    wake();
    log(match &r {
        Ok(Found::Newer(rel)) => format!("Prüfung: Version {} wird angeboten ({} Bytes)", rel.version, rel.exe.as_ref().map_or(0, |a| a.size)),
        Ok(Found::Current) => "Prüfung: diese Version ist die neueste".to_string(),
        Ok(Found::NotReady(v)) => format!("Prüfung: Version {} angekündigt, Programmdatei fehlt noch", v),
        Err(e) => format!("Prüfung fehlgeschlagen: {:?}", e),
    });
    r
}

/// How long after a check the next one is due.
fn wait_after(r: &Result<Found, UpdError>) -> Duration {
    match r {
        Err(UpdError::RateLimited(Some(until))) => Duration::from_secs(until.saturating_sub(unix_now()).max(60)),
        Err(_) => RETRY_AFTER_ERROR,
        Ok(_) => CHECK_EVERY,
    }
}

fn worker(rx: Receiver<Job>, state: Arc<Mutex<State>>, url: String, opts: Options) {
    let lock = || state.lock().unwrap_or_else(|e| e.into_inner());
    let wake = || {
        if let Some(w) = &opts.wake {
            w();
        }
    };
    let log = |text: String| note(opts.log.as_deref(), &text);
    let mut checker = Checker::new(&url, opts.current.clone());
    let mut next = Instant::now() + opts.first_check;
    // An install to be tried again by itself: when, how many tries it had, and whether it was
    // automatic.
    let mut retry: Option<(Instant, usize, bool)> = None;
    log(format!("Start: Version {}, Programm {}, Server {}", opts.current, opts.exe.display(), url));
    loop {
        let due = retry.map_or(next, |(at, _, _)| at.min(next));
        let job = match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
            Ok(j) => j,
            Err(RecvTimeoutError::Timeout) => match retry {
                Some((at, _, _)) if at <= Instant::now() => {
                    if lock().retry_at.is_none() {
                        // "Später" in the meantime.
                        retry = None;
                        continue;
                    }
                    Job::Retry
                }
                _ => Job::Check,
            },
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match job {
            Job::Check => {
                next = Instant::now() + wait_after(&check(&mut checker, &lock, &wake, &log));
            }
            Job::Hint(v) => {
                log(format!("Hinweis vom Marktserver: Version {} im Angebot", v));
                let r = check(&mut checker, &lock, &wake, &log);
                next = Instant::now() + wait_after(&r);
                // Nothing that new on offer: the header is stale, from another server or wrong.
                let refuted = match &r {
                    Ok(Found::Current) => true,
                    Ok(Found::Newer(rel)) => rel.version < v,
                    Ok(Found::NotReady(w)) => *w < v,
                    Err(_) => false,
                };
                if refuted {
                    log(format!("Hinweis auf {} nicht bestätigt, er zählt nicht mehr", v));
                    lock().refuted = Some(v);
                }
            }
            job @ (Job::Install { .. } | Job::Retry) => {
                let (tries, auto) = match job {
                    Job::Install { auto } => (0, auto),
                    _ => retry.map_or((0, false), |(_, n, auto)| (n, auto)),
                };
                retry = None;
                lock().retry_at = None;
                log(if tries == 0 { "Installation angefordert".to_string() } else { format!("Installation: Versuch {} von selbst", tries + 1) });
                // Fresh: what is on offer may have changed since the last check (a newer
                // version, another size), and the download is checked against the release it
                // was asked for.
                let r = check(&mut checker, &lock, &wake, &log);
                next = Instant::now() + wait_after(&r);
                let tested = lock().tested.clone();
                let outcome = match r {
                    // Automatic: only the tested version. One released since (the market server
                    // restarting for it is what made the first try fail) waits until it is tested.
                    Ok(Found::Newer(rel)) if auto && !auto_due(Some(&rel.version), tested.as_ref()) => {
                        log(format!("automatisch: Version {} ist auf dem Server-PC noch nicht getestet, sie wartet", rel.version));
                        lock().install = Install::Idle;
                        wake();
                        continue;
                    }
                    Ok(Found::Newer(rel)) => install(
                        &rel,
                        &url,
                        &opts,
                        &mut |done, total| {
                            lock().install = Install::Download { done, total };
                            wake();
                        },
                        &mut || {
                            lock().install = Install::Start;
                            wake();
                        },
                        &log,
                    ),
                    Ok(_) => {
                        // Nothing newer after all: no button, no panel.
                        log("Installation: nichts Neueres mehr im Angebot".to_string());
                        lock().install = Install::Idle;
                        wake();
                        continue;
                    }
                    Err(e) => Err(e),
                };
                let mut s = lock();
                match outcome {
                    Ok(()) => {
                        log("neue Version läuft, dieses Fenster schließt".to_string());
                        s.close_now = true;
                    }
                    Err(e) => {
                        let again = e.retryable() && tries < opts.retries.len();
                        if again {
                            let pause = match &e {
                                UpdError::RateLimited(Some(until)) => opts.retries[tries].max(Duration::from_secs(until.saturating_sub(unix_now()))),
                                _ => opts.retries[tries],
                            };
                            let at = Instant::now() + pause;
                            retry = Some((at, tries + 1, auto));
                            s.retry_at = Some(at);
                            log(format!("fehlgeschlagen: {:?}; neuer Versuch in {} s", e, pause.as_secs()));
                        } else if e.resumable() {
                            s.gave_up = Some(Instant::now());
                            s.gave_ups += 1;
                            let auto_on = s.report.as_ref().is_some_and(|(_, on)| *on);
                            log(format!("fehlgeschlagen: {:?}; kein weiterer Versuch von selbst{}", e, if auto_on { ", automatisch wieder, sobald der Server antwortet" } else { "" }));
                        } else {
                            log(format!("fehlgeschlagen: {:?}; kein weiterer Versuch von selbst", e));
                        }
                        s.install = Install::Failed(e);
                    }
                }
                drop(s);
                wake();
            }
        }
    }
}

/// What a new version that would not start (`start_new`) failed of: Windows' application
/// control (`BLOCKED_BY_POLICY`) or anything else.
fn start_error(e: &std::io::Error) -> UpdError {
    match e.raw_os_error() {
        Some(code) if BLOCKED_BY_POLICY.contains(&code) => UpdError::Blocked(e.to_string()),
        _ => UpdError::Start,
    }
}

/// Download, check, swap, start the new version and watch it for `opts.watch`; rolled back if
/// it does not start or ends at once.
fn install(rel: &Release, url: &str, opts: &Options, progress: &mut dyn FnMut(u64, u64), starting: &mut dyn FnMut(), log: &impl Fn(String)) -> Result<(), UpdError> {
    let _busy = Busy::new(&opts.exe);
    // Unpacking, the difference applied, two checksums over 27 MB: below the game clients
    // (`throttle`), the tracker's reading goes on meanwhile.
    let below = crate::throttle::background();
    let new = download_noting(rel, &opts.exe, url, progress, &mut |text| log(text))?;
    drop(below);
    log(format!("Version {} heruntergeladen und geprüft: {} Bytes", rel.version, std::fs::metadata(&new).map_or(0, |m| m.len())));
    let swapped = swap_in(&opts.exe, &new)?;
    log(format!("getauscht: bisherige Version liegt als {}", swapped.alt.display()));
    starting();
    let mut child = match start_new(&opts.exe) {
        Ok(c) => c,
        Err(e) => {
            log(format!("die neue Version startet nicht ({}); zurück zur bisherigen", e));
            roll_back(&swapped)?;
            return Err(start_error(&e));
        }
    };
    let t0 = Instant::now();
    while t0.elapsed() < opts.watch {
        if let Ok(Some(status)) = child.try_wait() {
            log(format!("die neue Version endete sofort ({}); zurück zur bisherigen", status));
            roll_back(&swapped)?;
            return Err(UpdError::Start);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The update line names the tracker's own version, and once known its installation, the
    /// switch, whether it sends its debug data now and whether it believes the operator asks it
    /// to update; the version last heard of stays apart.
    #[test]
    fn the_update_line_says_who_asks() {
        let v = |s: &str| Version::parse(s).unwrap();
        let url = "https://x.example/api/v1/update/wait";
        assert_eq!(line_query(url, &v("1.3.110"), None, &v("1.3.108"), None, true, Some(61), true), "https://x.example/api/v1/update/wait?have=1.3.110&tested=&mine=1.3.108", "no window without the installation");
        assert_eq!(
            line_query(url, &v("1.3.108"), Some(&v("1.3.108")), &v("1.3.108"), Some(("b382af66".into(), true)), false, None, false),
            "https://x.example/api/v1/update/wait?have=1.3.108&tested=1.3.108&mine=1.3.108&install=b382af66&auto=1&debug=0&wanted=0"
        );
        assert!(line_query(url, &v("1.3.108"), None, &v("1.3.108"), Some(("b382af66".into(), false)), true, None, true).ends_with("&auto=0&debug=1&wanted=1"));
        assert!(line_query(url, &v("1.3.108"), None, &v("1.3.108"), Some(("b382af66".into(), true)), false, Some(61), false).ends_with("&auto=1&debug=0&wanted=0&window=61"));
    }

    /// The check names the installation to a market server (from 1.3.299, for the operator's
    /// update block, `crate::updateblock`), never to another source, and only once it is known.
    #[test]
    fn the_check_names_the_installation_to_a_market_server_only() {
        let v = Version::parse("1.3.299").unwrap();
        let mut market = Checker::new("https://x.example/api/v1/update", v.clone());
        assert_eq!(market.ask_url(), "https://x.example/api/v1/update");
        market.set_install(Some("b382af6668ba9c4b".into()));
        assert_eq!(market.ask_url(), "https://x.example/api/v1/update?install=b382af6668ba9c4b");
        assert_eq!(market.url(), "https://x.example/api/v1/update", "the release's own address stays");
        let mut repo = Checker::new("https://api.github.com/repos/x/grindwatch/releases/latest", v);
        repo.set_install(Some("b382af6668ba9c4b".into()));
        assert_eq!(repo.ask_url(), "https://api.github.com/repos/x/grindwatch/releases/latest");
    }

    /// 1.3.109 and 1.3.110 are taken back, the versions around them are not.
    #[test]
    fn the_versions_that_hang_are_banned() {
        let v = |s: &str| Version::parse(s).unwrap();
        assert!(v("1.3.109").banned() && v("v1.3.110").banned());
        assert!(!v("1.3.108").banned() && !v("1.3.111").banned() && !v("1.3.1").banned());
    }

    /// While the market server holds the update line, the state stays free: the window takes it
    /// every frame and the check to note what it found (1.3.109 and 1.3.110 held it the whole
    /// 55 seconds, and the window hung at the start).
    #[test]
    fn the_update_line_leaves_the_state_free() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/v1/update/wait", server.local_addr().unwrap());
        let mut opts = Options::for_this_exe();
        opts.url = None;
        let updater = Updater::spawn(opts);
        updater.set_report("b382af6668ba9c4b", true);
        let u = updater.clone();
        std::thread::spawn(move || listen(&url, &u, None));
        // The request is in and not answered, as the market server holds it.
        let (conn, _) = server.accept().unwrap();
        assert!(updater.state.try_lock().is_ok(), "the state is locked while the line waits");
        drop(conn);
    }

    /// Only the version tested on the server's PC goes in by itself, at once; another one on
    /// offer never (a newer one came out and is not tested yet), nothing on offer never.
    #[test]
    fn automatic_installs_take_the_tested_version_only() {
        let v = |s: &str| Version::parse(s).unwrap();
        assert!(auto_due(Some(&v("1.3.124")), Some(&v("1.3.124"))));
        assert!(!auto_due(Some(&v("1.3.124")), None), "not tested yet");
        assert!(!auto_due(Some(&v("1.3.125")), Some(&v("1.3.124"))), "a newer one, not tested yet");
        assert!(!auto_due(None, Some(&v("1.3.124"))), "nothing on offer");
    }

    /// A release as `GET /repos/I-am-Machine/grindwatch/releases/latest` returns it
    /// (fields as documented by GitHub, values made up).
    pub(crate) fn sample(tag: &str, with_exe: bool) -> String {
        let exe = r#"{
              "url": "https://api.github.com/repos/I-am-Machine/grindwatch/releases/assets/301",
              "id": 301,
              "node_id": "RA_kwDOABCDEF4AAAEt",
              "name": "Grindwatch.exe",
              "label": "",
              "uploader": { "login": "I-am-Machine", "id": 4242, "type": "User", "site_admin": false },
              "content_type": "application/vnd.microsoft.portable-executable",
              "state": "uploaded",
              "size": 14837248,
              "digest": "sha256:9F86D081884C7D659A2FEAA0C55AD015A3BF4F1B2B0B822CD15D6C15B0F00A08",
              "download_count": 12,
              "created_at": "2026-10-13T09:00:00Z",
              "updated_at": "2026-10-13T09:00:05Z",
              "browser_download_url": "https://github.com/I-am-Machine/grindwatch/releases/download/TAG/Grindwatch.exe"
            },"#;
        format!(
            r###"{{
          "url": "https://api.github.com/repos/I-am-Machine/grindwatch/releases/180000001",
          "assets_url": "https://api.github.com/repos/I-am-Machine/grindwatch/releases/180000001/assets",
          "upload_url": "https://uploads.github.com/repos/I-am-Machine/grindwatch/releases/180000001/assets{{?name,label}}",
          "html_url": "https://github.com/I-am-Machine/grindwatch/releases/tag/TAG",
          "id": 180000001,
          "author": {{ "login": "I-am-Machine", "id": 4242, "type": "User", "site_admin": false }},
          "node_id": "RE_kwDOABCDEF4KuJ8B",
          "tag_name": "TAG",
          "target_commitish": "main",
          "name": "Grindwatch TAG",
          "draft": false,
          "immutable": false,
          "prerelease": false,
          "created_at": "2026-10-13T08:59:00Z",
          "updated_at": "2026-10-13T09:00:05Z",
          "published_at": "2026-10-13T09:00:06Z",
          "assets": [
            {exe}
            {{
              "url": "https://api.github.com/repos/I-am-Machine/grindwatch/releases/assets/302",
              "id": 302,
              "name": "Grindwatch.exe.sha256",
              "label": "",
              "content_type": "text/plain",
              "state": "uploaded",
              "size": 85,
              "digest": null,
              "download_count": 3,
              "created_at": "2026-10-13T09:00:05Z",
              "updated_at": "2026-10-13T09:00:05Z",
              "browser_download_url": "https://github.com/I-am-Machine/grindwatch/releases/download/TAG/Grindwatch.exe.sha256"
            }}
          ],
          "tarball_url": "https://api.github.com/repos/I-am-Machine/grindwatch/tarball/TAG",
          "zipball_url": "https://api.github.com/repos/I-am-Machine/grindwatch/zipball/TAG",
          "body": "## Neu\r\n- **Update-Knopf** im Tracker\r\n- Namen werden besser erkannt, siehe [Hilfe](https://example.org/hilfe)\r\n\r\n<!-- intern -->\r\nSHA-256: 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
        }}"###,
            exe = if with_exe { exe } else { "" }
        )
        .replace("TAG", tag)
    }

    #[test]
    fn versions_compare_like_semver() {
        let v = |s: &str| Version::parse(s).unwrap_or_else(|| panic!("{s}"));
        assert_eq!(v("v1.2.3"), Version { major: 1, minor: 2, patch: 3, pre: vec![] });
        assert_eq!(v("1.2"), v("1.2.0"));
        assert_eq!(v(" V2.0.0+build.7 "), v("2.0.0"));
        assert!(v("1.10.0") > v("1.9.9"));
        assert!(v("1.1.1") > v("1.1.0"));
        assert!(v("2.0.0") > v("1.99.99"));
        // Pre-releases: before their release, ordered by their parts.
        let order = ["1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta", "1.0.0-beta.2", "1.0.0-beta.11", "1.0.0-rc.1", "1.0.0"];
        for w in order.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
        }
        assert_eq!(v("1.2.0").cmp(&v("v1.2.0")), Ordering::Equal);
        for bad in ["", "v", "x.1.0", "1..0", "1.2.3.4", "1.2.3-", "1.2.3-be ta", "-1.0.0", "1.2.x"] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
        assert_eq!(v("v1.3.0-beta.2").to_string(), "1.3.0-beta.2");
        assert_eq!(v("1.2").to_string(), "1.2.0");
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
        assert!(v("1.1.0") <= Version::current());
    }

    #[test]
    fn release_json() {
        let r = parse_release(&sample("v1.2.0", true)).unwrap();
        assert_eq!(r.version, Version::parse("1.2.0").unwrap());
        assert_eq!(r.tag, "v1.2.0");
        assert_eq!(r.page, "https://github.com/I-am-Machine/grindwatch/releases/tag/v1.2.0");
        let exe = r.exe.as_ref().unwrap();
        assert_eq!(exe.url, "https://github.com/I-am-Machine/grindwatch/releases/download/v1.2.0/Grindwatch.exe");
        assert_eq!(exe.size, 14_837_248);
        assert_eq!(exe.sha256.as_deref(), Some("9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"));
        assert_eq!(r.sha_file.as_ref().unwrap().name, SHA_ASSET);
        assert_eq!(r.sha_file.as_ref().unwrap().sha256, None);
        assert_eq!(find_sha256(&r.body).as_deref(), Some("9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"));
        // Without the program file; an asset still uploading counts as missing.
        assert_eq!(parse_release(&sample("v1.2.0", false)).unwrap().exe, None);
        assert_eq!(parse_release(&sample("v1.2.0", true).replace("\"uploaded\"", "\"new\"")).unwrap().exe, None);
        // Odd answers.
        assert_eq!(parse_release(r#"{"message":"Not Found","documentation_url":"https://docs.github.com/rest","status":"404"}"#), Err(UpdError::BadAnswer));
        assert_eq!(parse_release("<html>"), Err(UpdError::BadAnswer));
        assert_eq!(parse_release(&sample("latest", true)), Err(UpdError::BadAnswer));
        let minimal = parse_release(r#"{"tag_name":"v1.3.0","assets":[]}"#).unwrap();
        assert_eq!((minimal.body.as_str(), minimal.page.as_str(), minimal.exe.is_none()), ("", RELEASES_PAGE, true));
    }

    #[test]
    fn checksums_in_files_and_texts() {
        let h = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(find_sha256(&format!("{h}  Grindwatch.exe\n")).as_deref(), Some(h));
        assert_eq!(find_sha256(&format!("{} *Grindwatch.exe", h.to_uppercase())).as_deref(), Some(h));
        assert_eq!(find_sha256(h).as_deref(), Some(h));
        assert_eq!(find_sha256(&format!("Neu: Update-Knopf\n\nSHA-256: `{h}`")).as_deref(), Some(h));
        // Two hashes: only the one named for the exe counts; two unnamed ones are ambiguous.
        let other = "0".repeat(64);
        assert_eq!(find_sha256(&format!("{other}  Anleitung.txt\n{h}  Grindwatch.exe")).as_deref(), Some(h));
        assert_eq!(find_sha256(&format!("a {other}\nb {h}")), None);
        assert_eq!(find_sha256("kein Hash hier, nur abc123"), None);
        assert_eq!(find_sha256(&format!("{}g", &h[..63])), None);
    }

    #[test]
    fn notes_for_players() {
        let r = parse_release(&sample("v1.2.0", true)).unwrap();
        assert_eq!(notes_plain(&r.body), "Neu\n• Update-Knopf im Tracker\n• Namen werden besser erkannt, siehe Hilfe");
        assert_eq!(notes_plain(""), "");
        assert_eq!(notes_plain("a\n\n\n\nb\n\n"), "a\n\nb");
        assert_eq!(notes_plain("* eins\n+ zwei\n-drei\n### Titel"), "• eins\n• zwei\n-drei\nTitel");
        assert!(notes_plain(&"x".repeat(5000)).ends_with(" …"));
    }

    #[test]
    fn download_sources() {
        assert!(download_allowed("https://vmd211150.contaboserver.net/download/Grindwatch.exe", DEFAULT_URL));
        assert!(!download_allowed("http://vmd211150.contaboserver.net/download/Grindwatch.exe", DEFAULT_URL));
        assert!(!download_allowed("https://vmd211150.contaboserver.net.evil.example/download/x.exe", DEFAULT_URL));
        assert!(!download_allowed("https://simulatedworlds.tail54f3fd.ts.net/download/Grindwatch.exe", DEFAULT_URL), "the old address of the PC");
        assert!(!download_allowed("https://github.com/I-am-Machine/grindwatch/releases/download/v1.2.0/Grindwatch.exe", DEFAULT_URL));
        assert!(!download_allowed("https://evil.example/Grindwatch.exe", DEFAULT_URL));
        // A test server serves its own files.
        assert!(download_allowed("http://127.0.0.1:8123/dl/Grindwatch.exe", "http://127.0.0.1:8123/latest"));
        assert!(!download_allowed("file:///C:/x.exe", "http://127.0.0.1:8123/latest"));
    }

    #[test]
    fn german_texts() {
        let all = [
            UpdError::Offline,
            UpdError::Timeout,
            UpdError::Tls,
            UpdError::RateLimited(None),
            UpdError::RateLimited(Some(unix_now() + 600)),
            UpdError::NoRelease,
            UpdError::Server(502),
            UpdError::Http(403),
            UpdError::BadAnswer,
            UpdError::NoAsset,
            UpdError::NoChecksum,
            UpdError::BadSource,
            UpdError::TooLarge,
            UpdError::Incomplete,
            UpdError::Mismatch,
            UpdError::NotAnExe,
            UpdError::Write("Zugriff verweigert".into()),
            UpdError::Replace("Zugriff verweigert".into()),
            UpdError::Start,
            UpdError::Blocked("Eine Anwendungssteuerungsrichtlinie hat diese Datei blockiert. (os error 4551)".into()),
            UpdError::RollbackFailed("Zugriff verweigert".into()),
            UpdError::Unsupported,
        ];
        for e in &all {
            let t = e.german();
            assert!(t.ends_with('.') || t.ends_with(RELEASES_PAGE), "{t}");
            assert!(!t.contains(" – ") && !t.contains("--"), "{t}");
            assert!(t.chars().next().unwrap().is_uppercase(), "{t}");
            assert!(t.len() < 300, "{t}");
        }
        assert!(UpdError::RateLimited(Some(unix_now() + 600)).german().contains(" Uhr"));
        assert!(UpdError::Server(502).german().contains("502"));
        assert!(UpdError::Mismatch.german().contains("nichts geändert"));
        assert!(UpdError::Start.german().contains("wiederhergestellt"));
        assert!(UpdError::RollbackFailed("x".into()).german().contains(RELEASES_PAGE));
        assert!(UpdError::Offline.transient() && UpdError::Server(503).transient());
        assert!(!UpdError::NoRelease.transient() && !UpdError::RateLimited(None).transient());
        // Tried again by itself: the server's and the connection's failures, and a download that
        // no longer matches what was announced; never what is wrong on this PC.
        for e in [UpdError::Offline, UpdError::Timeout, UpdError::Server(502), UpdError::BadAnswer, UpdError::RateLimited(None), UpdError::NoAsset, UpdError::Incomplete, UpdError::Mismatch] {
            assert!(e.retryable(), "{e:?}");
        }
        for e in [UpdError::Tls, UpdError::NoRelease, UpdError::NoChecksum, UpdError::BadSource, UpdError::TooLarge, UpdError::NotAnExe, UpdError::Write("x".into()), UpdError::Replace("x".into()), UpdError::Start, UpdError::Blocked("x".into()), UpdError::RollbackFailed("x".into()), UpdError::Unsupported] {
            assert!(!e.retryable(), "{e:?}");
        }
        // Windows' application control: not at once, but resumed later; any other start failure
        // stays with the player.
        assert!(UpdError::Blocked("x".into()).resumable() && !UpdError::Start.resumable());
        let os = |code: i32| std::io::Error::from_raw_os_error(code);
        assert_eq!(start_error(&os(4551)), UpdError::Blocked(os(4551).to_string()));
        assert_eq!(start_error(&os(4583)), UpdError::Blocked(os(4583).to_string()));
        assert_eq!(start_error(&os(5)), UpdError::Start);
        assert_eq!(start_error(&std::io::Error::other("x")), UpdError::Start);
    }

    /// An automatic install that gave up goes in again once the server answers since: at once
    /// the first time, a quarter of an hour later from the second give-up on, and an hour later
    /// when Windows' application control blocked the new version (a player's PC, 15.11.2026).
    #[test]
    fn a_given_up_install_resumes_after_its_wait() {
        let t0 = Instant::now();
        let mut s = State {
            current: Version::parse("1.3.289").unwrap(),
            disabled: false,
            checking: false,
            checked: None,
            available: None,
            newer_since: None,
            tested: None,
            install: Install::Failed(UpdError::Offline),
            retry_at: None,
            gave_up: Some(t0),
            gave_ups: 1,
            heard: Some(t0 + Duration::from_secs(1)),
            wanted: false,
            close_now: false,
            hinted_at: None,
            refuted: None,
            report: None,
        };
        assert!(s.resume_due(t0 + Duration::from_secs(2)));
        s.gave_ups = 2;
        assert!(!s.resume_due(t0 + Duration::from_secs(60)));
        assert!(s.resume_due(t0 + RETRY_AFTER_ERROR));
        s.install = Install::Failed(UpdError::Blocked("os error 4551".into()));
        s.gave_ups = 1;
        assert!(!s.resume_due(t0 + RETRY_AFTER_ERROR));
        assert!(s.resume_due(t0 + RETRY_AFTER_BLOCK));
        // Not before the server answered since the give-up.
        s.heard = Some(t0);
        assert!(!s.resume_due(t0 + RETRY_AFTER_BLOCK));
    }

    #[test]
    fn notes_file_stays_small() {
        let d = temp_dir("notes");
        let p = d.join("update-verlauf.txt");
        note(Some(&p), "Start");
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.ends_with("  Start\n") && t.len() == "2026-10-15 14:00:00  Start\n".len(), "{t:?}");
        note(Some(&p), "Prüfung: aktuell");
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 2);
        // Past the limit only the newest lines stay, whole ones.
        std::fs::write(&p, "x".repeat(LOG_MAX as usize + 10) + "\nalt\n").unwrap();
        note(Some(&p), "neu");
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.len() < LOG_KEEP && t.starts_with("alt\n") && t.ends_with("  neu\n"), "{} {:?}", t.len(), t.chars().take(20).collect::<String>());
        // Without a file: nothing happens.
        note(None, "nirgends");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("grindwatch-update-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn file_names_next_to_the_exe() {
        let exe = Path::new(r"C:\Users\x\AppData\Local\Programs\Grindwatch").join("Grindwatch.exe");
        assert_eq!(alt_path(&exe).file_name().unwrap(), "Grindwatch.alt.exe");
        assert_eq!(download_path(&exe).file_name().unwrap(), "Grindwatch.download");
        assert_eq!(alt_path(&exe).parent(), exe.parent());
        assert_eq!(alt_path(Path::new("/opt/grindwatch")).file_name().unwrap(), "grindwatch.alt.exe");
    }

    #[test]
    fn swap_and_roll_back() {
        let d = temp_dir("swap");
        let exe = d.join("Grindwatch.exe");
        let new = download_path(&exe);
        std::fs::write(&exe, b"MZ alt 1.1.0").unwrap();
        std::fs::write(&new, b"MZ neu 1.2.0").unwrap();
        let s = swap_in(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ neu 1.2.0");
        assert_eq!(std::fs::read(&s.alt).unwrap(), b"MZ alt 1.1.0");
        assert!(!new.exists());
        roll_back(&s).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ alt 1.1.0");
        assert!(!s.alt.exists() && !new.exists());

        // A leftover .alt.exe of an earlier update is replaced; clean_up removes it afterwards.
        std::fs::write(alt_path(&exe), b"MZ uralt 1.0.0").unwrap();
        std::fs::write(&new, b"MZ neu 1.2.0").unwrap();
        let s = swap_in(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&s.alt).unwrap(), b"MZ alt 1.1.0");
        assert!(clean_up(&d.join("fehlt.exe")), "nothing to remove");
        assert!(clean_up(&exe));
        assert!(!s.alt.exists());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ neu 1.2.0");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn swap_fails_cleanly() {
        let d = temp_dir("swapfail");
        let exe = d.join("Grindwatch.exe");
        let new = download_path(&exe);
        // No exe to set aside: nothing changes, the download is removed.
        std::fs::write(&new, b"MZ neu").unwrap();
        assert!(matches!(swap_in(&exe, &new), Err(UpdError::Replace(_))));
        assert!(!new.exists() && !exe.exists() && !alt_path(&exe).exists());
        // The download vanished before it could be moved in: the old exe stays in place, and
        // the install is tried again by itself.
        std::fs::write(&exe, b"MZ alt").unwrap();
        assert_eq!(swap_in(&exe, &new), Err(UpdError::Vanished));
        assert!(UpdError::Vanished.retryable());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ alt");
        assert!(!alt_path(&exe).exists());
        // Rolling back without the old exe fails loudly and leaves the exe where it is.
        let s = Swapped { exe: exe.clone(), alt: alt_path(&exe) };
        assert!(matches!(roll_back(&s), Err(UpdError::RollbackFailed(_))));
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ alt");
        let _ = std::fs::remove_dir_all(&d);
    }
}
