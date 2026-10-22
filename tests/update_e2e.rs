//! The update against a local stand-in for GitHub (a std TcpListener): the release JSON with
//! ETag and rate limit, release files behind a redirect, the checksum file. Drives check,
//! download and verification as the tracker does; on Unix also the swap, the start of the new
//! version and the rollback, with shell scripts standing in for the exe.

use grindwatch::update::{self, download_path, sha256, Checker, Found, Install, Options, UpdError, Updater, Version, INSTALL_RETRIES};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LATEST: &str = "/repos/I-am-Machine/grindwatch/releases/latest";

struct Request {
    path: String,
    headers: HashMap<String, String>,
}

type Answer = (u16, Vec<(String, String)>, Vec<u8>);

/// A tiny HTTP server on localhost: answers each GET with `answer(request)` and records it.
fn serve(answer: impl Fn(&Request, &str) -> Answer + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<Request>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let log = Arc::new(Mutex::new(Vec::new()));
    let (lg, b) = (log.clone(), base.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
            let head = String::from_utf8_lossy(&buf).to_string();
            let mut lines = head.split("\r\n");
            let path = lines.next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("").to_string();
            let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect();
            let req = Request { path, headers };
            let (status, extra, body) = answer(&req, &b);
            lg.lock().unwrap().push(req);
            let mut resp = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n", status, body.len());
            for (k, v) in extra {
                resp.push_str(&format!("{}: {}\r\n", k, v));
            }
            resp.push_str("\r\n");
            let _ = s.write_all(resp.as_bytes());
            let _ = s.write_all(&body);
        }
    });
    (base, log)
}

/// The release JSON as GitHub sends it, its files on the test server.
fn release_json(base: &str, tag: &str, exe_size: usize, with_sha_file: bool, body: &str) -> String {
    let sha = if with_sha_file {
        format!(
            r#",{{"url":"{base}/api/assets/2","id":2,"name":"Grindwatch.exe.sha256","label":"","content_type":"text/plain","state":"uploaded","size":85,"digest":null,"download_count":0,"created_at":"2026-10-13T09:00:05Z","updated_at":"2026-10-13T09:00:05Z","browser_download_url":"{base}/dl/{tag}/Grindwatch.exe.sha256"}}"#
        )
    } else {
        String::new()
    };
    serde_json::json!({
        "url": format!("{base}/api/releases/1"),
        "html_url": format!("{base}/releases/tag/{tag}"),
        "id": 1,
        "tag_name": tag,
        "target_commitish": "main",
        "name": format!("Grindwatch {tag}"),
        "draft": false,
        "prerelease": false,
        "created_at": "2026-10-13T08:59:00Z",
        "published_at": "2026-10-13T09:00:06Z",
        "assets": [],
        "body": body,
    })
    .to_string()
    .replace(
        r#""assets":[]"#,
        &format!(
            r#""assets":[{{"url":"{base}/api/assets/1","id":1,"name":"Grindwatch.exe","label":"","content_type":"application/vnd.microsoft.portable-executable","state":"uploaded","size":{exe_size},"digest":null,"download_count":0,"created_at":"2026-10-13T09:00:00Z","updated_at":"2026-10-13T09:00:05Z","browser_download_url":"{base}/dl/{tag}/Grindwatch.exe"}}{sha}]"#
        ),
    )
}

/// GitHub-like: the latest release (304 for a matching ETag), the exe behind a redirect to
/// another path (as GitHub sends release files from its storage host), the checksum file.
fn github_like(tag: &'static str, exe: Vec<u8>, sha_line: String, size: Option<usize>) -> impl Fn(&Request, &str) -> Answer + Send + Sync + 'static {
    move |req, base| {
        let json = |h: Vec<(String, String)>, b: String| (200, h, b.into_bytes());
        match req.path.as_str() {
            LATEST => {
                if req.headers.get("if-none-match").map(String::as_str) == Some("W/\"rel-1\"") {
                    return (304, vec![("ETag".into(), "W/\"rel-1\"".into())], Vec::new());
                }
                json(
                    vec![
                        ("Content-Type".into(), "application/json; charset=utf-8".into()),
                        ("ETag".into(), "W/\"rel-1\"".into()),
                        ("X-RateLimit-Limit".into(), "60".into()),
                        ("X-RateLimit-Remaining".into(), "59".into()),
                    ],
                    release_json(base, tag, size.unwrap_or(exe.len()), true, "## Neu\r\n- Update-Knopf"),
                )
            }
            p if p == format!("/dl/{tag}/Grindwatch.exe") => (302, vec![("Location".into(), format!("{base}/storage/exe-{tag}"))], Vec::new()),
            p if p == format!("/storage/exe-{tag}") => (200, vec![("Content-Type".into(), "application/octet-stream".into())], exe.clone()),
            p if p == format!("/dl/{tag}/Grindwatch.exe.sha256") => (200, vec![], sha_line.clone().into_bytes()),
            _ => (404, vec![], br#"{"message":"Not Found"}"#.to_vec()),
        }
    }
}

/// What the market server of this PC offers: the newest version behind fixed addresses
/// (`/update`, `/download/Grindwatch.exe`, `/download/Grindwatch.exe.sha256`), which a release
/// changes while trackers run.
struct Offer {
    tag: String,
    exe: Vec<u8>,
    /// This many requests for the exe fail with 502 first (the tunnel to the server down).
    broken: usize,
    /// Requests for the exe so far.
    hits: usize,
}

fn market_like(offer: Arc<Mutex<Offer>>) -> impl Fn(&Request, &str) -> Answer + Send + Sync + 'static {
    move |req, base| {
        let mut o = offer.lock().unwrap();
        match req.path.as_str() {
            "/update" => {
                let json = release_json(base, &o.tag, o.exe.len(), true, "## Neu").replace(&format!("/dl/{}/", o.tag), "/download/");
                (200, vec![("Content-Type".into(), "application/json; charset=utf-8".into())], json.into_bytes())
            }
            "/download/Grindwatch.exe" => {
                o.hits += 1;
                if o.hits <= o.broken {
                    (502, vec![], b"<html>Bad Gateway</html>".to_vec())
                } else {
                    (200, vec![("Content-Type".into(), "application/vnd.microsoft.portable-executable".into())], o.exe.clone())
                }
            }
            "/download/Grindwatch.exe.sha256" => (200, vec![], format!("{}  Grindwatch.exe\n", sha256::digest_hex(&o.exe)).into_bytes()),
            _ => (404, vec![], Vec::new()),
        }
    }
}

/// An updater on a stand-in exe in `dir`, checking at once, with its notes in the folder.
fn updater(url: &str, dir: &std::path::Path, old: &[u8]) -> (Updater, PathBuf, PathBuf) {
    updater_with_gap(url, dir, old, update::HINT_GAP)
}

fn updater_with_gap(url: &str, dir: &std::path::Path, old: &[u8], hint_gap: Duration) -> (Updater, PathBuf, PathBuf) {
    let exe = dir.join("Grindwatch.exe");
    std::fs::write(&exe, old).unwrap();
    let notes = dir.join("update-verlauf.txt");
    let u = Updater::spawn(Options {
        url: Some(url.to_string()),
        exe: exe.clone(),
        current: v("1.1.0"),
        first_check: Duration::ZERO,
        watch: Duration::from_millis(500),
        wake: None,
        log: Some(notes.clone()),
        hint_gap,
        retries: &INSTALL_RETRIES,
    });
    (u, exe, notes)
}

/// Waits for the state to satisfy `done`, at most `at_most`.
fn wait_for(u: &Updater, at_most: Duration, done: impl Fn(&update::State) -> bool) {
    let t = Instant::now();
    while !done(&u.state()) {
        assert!(t.elapsed() < at_most, "{:?}", u.state());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The button appeared for one version, the click comes after a newer one landed on the server:
/// the install checks again first and takes what is on offer now (the stale release would make
/// every download "incomplete", since the same address serves the newest file).
#[test]
fn install_takes_the_version_on_offer_at_the_click() {
    let first = fake_exe("neu 9.7.0");
    let offer = Arc::new(Mutex::new(Offer { tag: "v9.7.0".into(), exe: first, broken: 0, hits: 0 }));
    let (base, log) = serve(market_like(offer.clone()));
    let url = format!("{base}/update");
    let dir = temp_dir("fresh");
    let old = fake_exe("alt 1.1.0");
    let (u, exe, notes) = updater(&url, &dir, &old);
    wait_for(&u, Duration::from_secs(20), |s| s.checked.is_some());
    let stale = u.state().available.clone().expect("the button");
    assert_eq!(stale.version, v("9.7.0"));

    // A newer version lands before the click: another size, another checksum.
    let mut second = fake_exe("neu 9.8.0");
    second.extend_from_slice(b" und noch ein paar Bytes mehr");
    *offer.lock().unwrap() = Offer { tag: "v9.8.0".into(), exe: second, broken: 0, hits: 0 };
    assert_eq!(update::download(&stale, &exe, &url, &mut |_, _| {}), Err(UpdError::Incomplete), "the stale release never matches");
    let before = log.lock().unwrap().len();

    u.install();
    wait_for(&u, Duration::from_secs(20), |s| s.close_now || matches!(s.install, Install::Failed(_)));
    let s = u.state();
    assert_eq!(s.available.as_ref().map(|r| r.version.clone()), Some(v("9.8.0")), "checked again before the download");
    // The stand-in is no program: swapped in, found not to start, rolled back. Nothing about
    // the server, so no try by itself.
    assert_eq!(s.install, Install::Failed(UpdError::Start));
    assert!(s.retry_at.is_none());
    drop(s);
    assert_eq!(std::fs::read(&exe).unwrap(), old);
    let paths: Vec<String> = log.lock().unwrap()[before..].iter().map(|r| r.path.clone()).collect();
    assert_eq!(paths, ["/update", "/download/Grindwatch.exe.sha256", "/download/Grindwatch.exe"]);
    let text = std::fs::read_to_string(&notes).unwrap();
    assert!(text.contains("Installation angefordert") && text.contains("Version 9.8.0 heruntergeladen und geprüft") && text.contains("zurück zur bisherigen"), "{text}");
    assert!(text.contains("fehlgeschlagen: Start; kein weiterer Versuch"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The market server names a newer version in the answer to an upload (`update::hint`): the
/// updater checks at once instead of up to an hour later, once however many hints come. Hints
/// within the gap wait, versions not newer do nothing, and one the check does not find on offer
/// (a stale or wrong header) asks no more.
#[test]
fn a_hint_from_the_market_server_checks_at_once() {
    let offer = Arc::new(Mutex::new(Offer { tag: "v1.1.0".into(), exe: fake_exe("1.1.0"), broken: 0, hits: 0 }));
    let (base, log) = serve(market_like(offer.clone()));
    let url = format!("{base}/update");
    let dir = temp_dir("hint");
    let gap = Duration::from_secs(3);
    let (u, _, notes) = updater_with_gap(&url, &dir, &fake_exe("alt 1.1.0"), gap);
    let checks = || log.lock().unwrap().iter().filter(|r| r.path == "/update").count();
    let settled = |s: &update::State| s.checked.is_some() && !s.checking;
    wait_for(&u, Duration::from_secs(20), settled);
    assert_eq!((checks(), u.state().available.is_none()), (1, true), "the check at the start");
    // Not newer than this version: nothing.
    assert!(!u.nudge(&v("1.1.0")) && !u.nudge(&v("1.0.9")));

    // A release lands, the next uploads name it: one check, the button.
    *offer.lock().unwrap() = Offer { tag: "v9.10.0".into(), exe: fake_exe("neu 9.10.0"), broken: 0, hits: 0 };
    assert_eq!((0..10).filter(|_| u.nudge(&v("9.10.0"))).count(), 1);
    // Taken after the hint, never before: the updater counts the gap from its own clock, and under
    // the load of the release gate (all test programs at once) a clock taken before the call ran
    // ahead of it, and the sleep below ended just within the gap (1.3.235's first gate).
    let hinted = Instant::now();
    wait_for(&u, Duration::from_secs(20), |s| settled(s) && s.available.is_some());
    assert_eq!(u.state().available.as_ref().map(|r| r.version.clone()), Some(v("9.10.0")));
    assert_eq!(checks(), 2);
    // Known now: no more checks for it.
    assert!(!u.nudge(&v("9.10.0")) && !u.nudge(&v("9.9.0")));
    // A header naming a version not on offer: within the gap it waits, after it one check,
    // which does not find it, and then it asks no more.
    if hinted.elapsed() + Duration::from_millis(500) < gap {
        assert!(!u.nudge(&v("9.11.0")), "within the gap");
    }
    std::thread::sleep(gap.saturating_sub(hinted.elapsed()));
    assert!(u.nudge(&v("9.11.0")));
    let hinted = Instant::now();
    wait_for(&u, Duration::from_secs(20), settled);
    assert_eq!(checks(), 3);
    assert_eq!(u.state().available.as_ref().map(|r| r.version.clone()), Some(v("9.10.0")), "the check, not the hint, decides");
    std::thread::sleep(gap.saturating_sub(hinted.elapsed()));
    assert!(!u.nudge(&v("9.11.0")), "not found on offer, asks no more");
    assert_eq!(checks(), 3);

    // The way the market thread passes it on: the header's text, to the updater of the process.
    *offer.lock().unwrap() = Offer { tag: "v9.12.0".into(), exe: fake_exe("neu 9.12.0"), broken: 0, hits: 0 };
    assert!(!update::hint("9.12.0"), "no updater takes hints yet");
    u.take_hints();
    assert!(!update::hint("kein Versionstext"));
    assert!(update::hint("9.12.0"));
    wait_for(&u, Duration::from_secs(20), |s| settled(s) && s.available.as_ref().is_some_and(|r| r.version == v("9.12.0")));
    assert_eq!(checks(), 4);
    let text = std::fs::read_to_string(&notes).unwrap();
    assert!(text.contains("Hinweis vom Marktserver: Version 9.10.0 im Angebot") && text.contains("Version 9.10.0 wird angeboten"), "{text}");
    assert!(text.contains("Hinweis auf 9.11.0 nicht bestätigt"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The server does not answer at the click (the tunnel down for a moment): the install is tried
/// again by itself after a short pause, with a fresh check; "Später" ends that.
#[test]
fn failed_install_tries_again_by_itself() {
    let offer = Arc::new(Mutex::new(Offer { tag: "v9.9.0".into(), exe: fake_exe("neu 9.9.0"), broken: 1, hits: 0 }));
    let (base, _) = serve(market_like(offer.clone()));
    let url = format!("{base}/update");
    let dir = temp_dir("retry");
    let old = fake_exe("alt 1.1.0");
    let (u, exe, notes) = updater(&url, &dir, &old);
    wait_for(&u, Duration::from_secs(20), |s| s.checked.is_some());

    u.install();
    wait_for(&u, Duration::from_secs(20), |s| matches!(s.install, Install::Failed(_)));
    {
        let s = u.state();
        assert_eq!(s.install, Install::Failed(UpdError::Server(502)));
        let at = s.retry_at.expect("a try by itself");
        assert!(at.saturating_duration_since(Instant::now()) <= INSTALL_RETRIES[0]);
    }
    // The try by itself: the server answers now; the stand-in cannot start, which ends it.
    wait_for(&u, INSTALL_RETRIES[0] + Duration::from_secs(20), |s| matches!(s.install, Install::Failed(UpdError::Start)));
    assert!(u.state().retry_at.is_none(), "not the server's fault");
    assert_eq!(offer.lock().unwrap().hits, 2);
    assert_eq!(std::fs::read(&exe).unwrap(), old);
    let text = std::fs::read_to_string(&notes).unwrap();
    assert!(text.contains("fehlgeschlagen: Server(502); neuer Versuch in 5 s") && text.contains("Versuch 2 von selbst"), "{text}");

    // "Später": no more tries by themselves.
    {
        let mut o = offer.lock().unwrap();
        o.broken = usize::MAX;
        o.hits = 0;
    }
    u.install();
    wait_for(&u, Duration::from_secs(20), |s| matches!(s.install, Install::Failed(UpdError::Server(502))));
    assert!(u.state().retry_at.is_some());
    u.cancel_retry();
    std::thread::sleep(INSTALL_RETRIES[0] + Duration::from_secs(2));
    assert_eq!(offer.lock().unwrap().hits, 1, "no try after Später");
    assert!(u.state().retry_at.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The server stays out of reach longer than the tries by themselves (2026-10-17: Funnel down
/// 21:08–21:20, two trackers with automatic updates gave up on 1.3.179 at 21:16 and stayed on
/// 1.3.177 with "Das Update hat nicht geklappt"): with automatic updates on, the install starts
/// again by itself once the server answers, without a click. A second give-up waits a quarter of
/// an hour, "Später" ends it.
#[test]
fn an_automatic_install_starts_again_once_the_server_answers() {
    let offer = Arc::new(Mutex::new(Offer { tag: "v9.9.0".into(), exe: fake_exe("neu 9.9.0"), broken: usize::MAX, hits: 0 }));
    let (base, _) = serve(market_like(offer.clone()));
    let url = format!("{base}/update");
    let dir = temp_dir("resume");
    let exe = dir.join("Grindwatch.exe");
    let old = fake_exe("alt 1.1.0");
    std::fs::write(&exe, &old).unwrap();
    let notes = dir.join("update-verlauf.txt");
    static QUICK: [Duration; 2] = [Duration::from_millis(20), Duration::from_millis(20)];
    let u = Updater::spawn(Options {
        url: Some(url.clone()),
        exe: exe.clone(),
        current: v("1.1.0"),
        first_check: Duration::ZERO,
        watch: Duration::from_millis(500),
        wake: None,
        log: Some(notes.clone()),
        hint_gap: update::HINT_GAP,
        retries: &QUICK,
    });
    u.set_report("e2e", true);
    wait_for(&u, Duration::from_secs(20), |s| s.checked.is_some() && !s.checking);
    // Tested on the server's PC (the market server's line names it; this stand-in has none).
    u.state().tested = Some(v("9.9.0"));

    // The exe does not come through: three tries, then it gives up.
    assert!(u.auto(true));
    wait_for(&u, Duration::from_secs(20), |s| s.gave_up.is_some());
    {
        let s = u.state();
        assert_eq!(s.install, Install::Failed(UpdError::Server(502)));
        assert!(s.retry_at.is_none());
        assert!(!s.resume_due(Instant::now()), "the server has not answered since");
    }
    assert_eq!(offer.lock().unwrap().hits, 3);
    assert!(!u.auto(true), "nothing new from the server: no new start");
    let text = std::fs::read_to_string(&notes).unwrap();
    assert!(text.contains("fehlgeschlagen: Server(502); kein weiterer Versuch von selbst, automatisch wieder, sobald der Server antwortet"), "{text}");

    // The server answers again (here a check; on the market server the update line): the
    // automatic install starts again by itself. The stand-in cannot start, which ends it.
    offer.lock().unwrap().broken = 0;
    u.check_now();
    wait_for(&u, Duration::from_secs(20), |s| !s.checking && s.heard.is_some_and(|h| s.gave_up.is_some_and(|g| h > g)));
    assert!(u.state().resume_due(Instant::now()));
    assert!(u.auto(true), "again without a click");
    wait_for(&u, Duration::from_secs(20), |s| s.install == Install::Failed(UpdError::Start));
    assert_eq!(offer.lock().unwrap().hits, 4, "downloaded once more");
    assert!(u.state().gave_up.is_none(), "not the server's fault: no more starts by themselves");
    assert!(!u.auto(true));
    assert_eq!(std::fs::read(&exe).unwrap(), old);

    // Out of reach once more: the second give-up of this run waits a quarter of an hour after
    // the server answers again, so a connection that breaks every download does not turn into
    // one download after another.
    {
        let mut o = offer.lock().unwrap();
        o.broken = usize::MAX;
        o.hits = 0;
    }
    u.install();
    wait_for(&u, Duration::from_secs(20), |s| s.gave_up.is_some());
    offer.lock().unwrap().broken = 0;
    u.check_now();
    wait_for(&u, Duration::from_secs(20), |s| !s.checking && s.heard.is_some_and(|h| s.gave_up.is_some_and(|g| h > g)));
    assert!(!u.state().resume_due(Instant::now()));
    assert!(u.state().resume_due(Instant::now() + update::RETRY_AFTER_ERROR));
    assert!(!u.auto(true));
    // "Später": the player decides when.
    u.cancel_retry();
    assert!(!u.state().resume_due(Instant::now() + update::RETRY_AFTER_ERROR));
    assert_eq!(offer.lock().unwrap().hits, 3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The update as the difference to the running version (`grindwatch::delta`), against the real
/// market server: it keeps the version it offers, makes the difference to the next one at the
/// first ask, and the tracker builds the new exe from its own and checks it like a download.
/// Its download is a fraction of the program and counts in the server's download log. A tracker
/// on a version never offered there, or a damaged difference, gets the whole program as before.
#[test]
fn an_update_comes_as_the_difference_to_the_running_version() {
    use grindwatch::market_server::{Options as ServerOptions, Server};
    let dir = temp_dir("delta");
    let mut opts = ServerOptions::new("127.0.0.1:0", dir.join("markt.sqlite"), "");
    opts.backup_dir = None;
    let srv = Server::start(opts).unwrap();
    let url = format!("http://{}/api/v1/update", srv.addr());
    let release = dir.join("release");
    std::fs::create_dir_all(&release).unwrap();
    let offer = |version: &str, exe: &[u8]| {
        std::fs::write(release.join("Grindwatch.exe"), exe).unwrap();
        std::fs::write(release.join("Grindwatch.exe.sha256"), format!("{}  Grindwatch.exe\n", sha256::digest_hex(exe))).unwrap();
        std::fs::write(release.join("notizen.md"), "## Neu").unwrap();
        std::fs::write(release.join("version.txt"), version).unwrap();
    };
    // Stand-ins that do not pack: a difference has to be small by itself.
    let mut x = 0x9e37_79b9u32;
    let mut old = b"MZ Version 9.1.0 ".to_vec();
    old.extend((0..400_000).map(|_| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as u8
    }));
    let mut new = old.clone();
    new.splice(9..14, b"9.2.0 und mehr".iter().copied());
    for i in (20_000..380_000).step_by(4093) {
        new[i] ^= 0x5a;
    }

    // The server keeps the version it offers, as soon as it reads it.
    offer("9.1.0", &old);
    assert!(matches!(Checker::new(&url, v("1.1.0")).check(), Ok(Found::Newer(_))));
    let kept = release.join(grindwatch::delta::ARCHIVE).join(format!("9.1.0_{}.exe", sha256::digest_hex(&old)));
    let t = Instant::now();
    while !kept.is_file() {
        assert!(t.elapsed() < Duration::from_secs(10), "9.1.0 not kept");
        std::thread::sleep(Duration::from_millis(50));
    }
    offer("9.2.0", &new);
    let Ok(Found::Newer(rel)) = Checker::new(&url, v("9.1.0")).check() else { panic!("9.2.0 not on offer") };
    assert!(rel.patch.as_ref().is_some_and(|p| p.url.ends_with("/download/Grindwatch.exe.patch")), "{:?}", rel.patch);

    let tracker = |name: &str, bytes: &[u8]| {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("Grindwatch.exe");
        std::fs::write(&exe, bytes).unwrap();
        exe
    };
    let get = |exe: &PathBuf| {
        let mut notes = Vec::new();
        let mut seen = Vec::new();
        let path = update::download_noting(&rel, exe, &url, &mut |done, total| seen.push((done, total)), &mut |t| notes.push(t)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), new);
        let _ = std::fs::remove_file(&path);
        (notes.join("\n"), seen)
    };

    // On 9.1.0: the difference only, the same for a second tracker (kept on the server).
    let (notes, seen) = get(&tracker("eins", &old));
    assert!(notes.contains("als Unterschied zur laufenden Version geladen"), "{notes}");
    assert_eq!(seen.last(), Some(&(new.len() as u64, new.len() as u64)));
    let (notes, _) = get(&tracker("zwei", &old));
    assert!(notes.contains("als Unterschied"), "{notes}");
    // The server notes a download once it has sent it, a moment after the tracker has it.
    let access_log = |lines: &str, n: usize| {
        let t = Instant::now();
        loop {
            let file = std::fs::read_dir(dir.join("zugriffe")).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "csv")));
            let log = file.and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
            if log.matches(lines).count() >= n || t.elapsed() > Duration::from_secs(10) {
                return log;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let log = access_log(";/download/Grindwatch.exe.patch;download;200;", 2);
    let patches: Vec<u64> = log.lines().filter(|l| l.contains(";/download/Grindwatch.exe.patch;download;200;")).map(|l| l.split(';').nth(5).unwrap().parse().unwrap()).collect();
    assert_eq!(patches.len(), 2, "{log}");
    assert!(patches.iter().all(|&b| b < new.len() as u64 / 10), "{patches:?} for {} bytes", new.len());
    assert!(!log.contains(";/download/Grindwatch.exe;"), "{log}");

    // A version never offered here: the whole program.
    let (notes, _) = get(&tracker("fremd", &fake_exe("selbst gebaut")));
    assert!(notes.contains("nicht genutzt (der Server hat keinen)"), "{notes}");

    // A damaged difference on the server: refused on the tracker, the whole program.
    let made = std::fs::read_dir(release.join(grindwatch::delta::PATCHES)).unwrap().flatten().next().unwrap().path();
    let mut bytes = std::fs::read(&made).unwrap();
    let k = bytes.len() - 100;
    bytes[k] ^= 0xff;
    std::fs::write(&made, bytes).unwrap();
    let (notes, _) = get(&tracker("drei", &old));
    assert!(notes.contains("nicht genutzt"), "{notes}");
    let log = access_log(";/download/Grindwatch.exe;download;200;", 2);
    assert_eq!(log.matches(";/download/Grindwatch.exe;download;200;").count(), 2, "{log}");
    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Stand-in for a program: a Windows build insists on "MZ" at the start.
fn fake_exe(text: &str) -> Vec<u8> {
    let mut v = b"MZ".to_vec();
    v.extend_from_slice(text.as_bytes());
    v.extend((0..200_000u32).map(|i| (i % 251) as u8));
    v
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("grindwatch-update-e2e-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn v(s: &str) -> Version {
    Version::parse(s).unwrap()
}

#[test]
fn check_download_verify() {
    let exe_bytes = fake_exe("neu 9.1.0");
    let hash = sha256::digest_hex(&exe_bytes);
    let (base, log) = serve(github_like("v9.1.0", exe_bytes.clone(), format!("{hash}  Grindwatch.exe\n"), None));
    let url = format!("{base}{LATEST}");
    let mut checker = Checker::new(&url, v("1.1.0"));

    let Ok(Found::Newer(rel)) = checker.check() else { panic!("no update found") };
    assert_eq!(rel.version, v("9.1.0"));
    assert_eq!(update::notes_plain(&rel.body), "Neu\n• Update-Knopf");
    {
        let log = log.lock().unwrap();
        let first = &log[0];
        assert!(first.headers["user-agent"].starts_with("Grindwatch/"), "{:?}", first.headers);
        assert_eq!(first.headers["accept"], "application/vnd.github+json");
        assert!(!first.headers.contains_key("authorization"), "never a token");
    }
    // The next check is conditional; the 304 still knows the release.
    assert_eq!(checker.check(), Ok(Found::Newer(rel.clone())));
    assert_eq!(log.lock().unwrap()[1].headers.get("if-none-match").map(String::as_str), Some("W/\"rel-1\""));
    // Up to date: the same release seen from 9.1.0.
    assert_eq!(Checker::new(&url, v("9.1.0")).check(), Ok(Found::Current));

    let dir = temp_dir("ok");
    let exe = dir.join("Grindwatch.exe");
    std::fs::write(&exe, fake_exe("alt 1.1.0")).unwrap();
    let mut seen = Vec::new();
    let path = update::download(&rel, &exe, &url, &mut |done, total| seen.push((done, total))).unwrap();
    assert_eq!(path, download_path(&exe));
    assert_eq!(std::fs::read(&path).unwrap(), exe_bytes);
    assert_eq!(sha256::digest_hex(&std::fs::read(&path).unwrap()), hash);
    assert_eq!(seen.last(), Some(&(exe_bytes.len() as u64, exe_bytes.len() as u64)));
    assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0));
    assert_eq!(std::fs::read(&exe).unwrap(), fake_exe("alt 1.1.0"), "the running exe is untouched until the swap");
    // The exe came through the redirect.
    assert!(log.lock().unwrap().iter().any(|r| r.path == "/storage/exe-v9.1.0"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn damaged_or_short_downloads_leave_nothing_behind() {
    let good = fake_exe("neu 9.2.0");
    let hash = sha256::digest_hex(&good);
    let mut bad = good.clone();
    bad[1000] ^= 0xff;
    let dir = temp_dir("bad");
    let exe = dir.join("Grindwatch.exe");
    std::fs::write(&exe, b"MZ alt").unwrap();

    // One byte off: the checksum catches it.
    let (base, _) = serve(github_like("v9.2.0", bad, format!("{hash}  Grindwatch.exe"), None));
    let url = format!("{base}{LATEST}");
    let Ok(Found::Newer(rel)) = Checker::new(&url, v("1.1.0")).check() else { panic!() };
    assert_eq!(update::download(&rel, &exe, &url, &mut |_, _| {}), Err(UpdError::Mismatch));
    assert!(!download_path(&exe).exists());

    // Shorter than the release says.
    let (base, _) = serve(github_like("v9.2.0", good.clone(), format!("{hash}  Grindwatch.exe"), Some(good.len() + 10)));
    let url = format!("{base}{LATEST}");
    let Ok(Found::Newer(rel)) = Checker::new(&url, v("1.1.0")).check() else { panic!() };
    assert_eq!(update::download(&rel, &exe, &url, &mut |_, _| {}), Err(UpdError::Incomplete));
    assert!(!download_path(&exe).exists());

    // A checksum file without a checksum.
    let (base, _) = serve(github_like("v9.2.0", good.clone(), "nichts".into(), None));
    let url = format!("{base}{LATEST}");
    let Ok(Found::Newer(rel)) = Checker::new(&url, v("1.1.0")).check() else { panic!() };
    assert_eq!(update::download(&rel, &exe, &url, &mut |_, _| {}), Err(UpdError::NoChecksum));

    // From the official API, files from anywhere but GitHub are refused before any download.
    assert_eq!(update::download(&rel, &exe, update::DEFAULT_URL, &mut |_, _| {}), Err(UpdError::BadSource));
    assert_eq!(std::fs::read(&exe).unwrap(), b"MZ alt");
    assert!(!download_path(&exe).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Helly, 18.10.2026 00:13: his tracker started with a download left from the run before
/// (`Grindwatch.download`), the automatic install began at once into the same file, and the
/// clean-up of leftovers, 10 s after the start, deleted it under the running download: "0 Bytes",
/// then "not found" for the swap, and no further try by itself. The clean-up keeps its hands off
/// while this tracker installs; a download gone anyway (a virus scanner) is `Vanished`, never
/// checked, and tried again by itself.
#[test]
fn a_leftover_download_never_takes_the_running_one() {
    let good = fake_exe("neu 9.3.0");
    let hash = sha256::digest_hex(&good);
    let (base, _) = serve(github_like("v9.3.0", good.clone(), format!("{hash}  Grindwatch.exe\n"), None));
    let url = format!("{base}{LATEST}");
    let Ok(Found::Newer(rel)) = Checker::new(&url, v("1.1.0")).check() else { panic!("no update found") };
    let dir = temp_dir("leftover");
    let exe = dir.join("Grindwatch.exe");
    std::fs::write(&exe, fake_exe("alt 1.1.0")).unwrap();
    std::fs::write(download_path(&exe), b"MZ halb, vom Lauf davor").unwrap();
    // The clean-up comes along in the middle of the download.
    let mut cleaned = None;
    let path = update::download(&rel, &exe, &url, &mut |done, _| {
        if done > 0 && cleaned.is_none() {
            cleaned = Some(update::clean_up(&exe));
        }
    })
    .unwrap();
    assert_eq!(cleaned, Some(false), "nothing removed while the install runs");
    assert_eq!(std::fs::read(&path).unwrap(), good);
    // Afterwards it removes a leftover as before.
    assert!(update::clean_up(&exe) && !download_path(&exe).exists());

    // Deleted under the running download all the same: gone, not "checked".
    let gone = update::download(&rel, &exe, &url, &mut |done, _| {
        if done > 0 {
            let _ = std::fs::remove_file(download_path(&exe));
        }
    });
    assert_eq!(gone, Err(UpdError::Vanished));
    assert!(UpdError::Vanished.retryable() && UpdError::Vanished.resumable(), "tried again by itself");
    assert_eq!(update::swap_in(&exe, &download_path(&exe)), Err(UpdError::Vanished));
    assert_eq!(std::fs::read(&exe).unwrap(), fake_exe("alt 1.1.0"), "the exe untouched");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn checksum_from_the_release_text() {
    let exe_bytes = fake_exe("neu 9.3.0");
    let hash = sha256::digest_hex(&exe_bytes);
    let body = format!("Neu: schnellere Erkennung\n\nSHA-256 (Grindwatch.exe): {hash}");
    let served = exe_bytes.clone();
    let (base, _) = serve(move |req, base| match req.path.as_str() {
        LATEST => (200, vec![], release_json(base, "v9.3.0", served.len(), false, &body).into_bytes()),
        "/dl/v9.3.0/Grindwatch.exe" => (200, vec![], served.clone()),
        _ => (404, vec![], Vec::new()),
    });
    let url = format!("{base}{LATEST}");
    let Ok(Found::Newer(rel)) = Checker::new(&url, v("1.1.0")).check() else { panic!() };
    assert!(rel.sha_file.is_none());
    assert_eq!(update::notes_plain(&rel.body), "Neu: schnellere Erkennung", "no checksum in the notes for players");
    let dir = temp_dir("body");
    let exe = dir.join("Grindwatch.exe");
    let path = update::download(&rel, &exe, &url, &mut |_, _| {}).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), exe_bytes);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rate_limit_missing_release_and_unfinished_upload() {
    let reset = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 1800;
    let (base, log) = serve(move |req, base| match req.path.as_str() {
        "/limited" => (
            403,
            vec![("X-RateLimit-Limit".into(), "60".into()), ("X-RateLimit-Remaining".into(), "0".into()), ("X-RateLimit-Reset".into(), reset.to_string())],
            br#"{"message":"API rate limit exceeded for 203.0.113.7. (But here's the good news: Authenticated requests get a higher rate limit.)","documentation_url":"https://docs.github.com/rest/overview/resources-in-the-rest-api#rate-limiting"}"#.to_vec(),
        ),
        "/secondary" => (429, vec![("Retry-After".into(), "90".into())], Vec::new()),
        "/forbidden" => (403, vec![], br#"{"message":"Repository access blocked"}"#.to_vec()),
        "/broken" => (502, vec![], b"<html>Bad Gateway</html>".to_vec()),
        "/garbage" => (200, vec![], b"<html>captive portal</html>".to_vec()),
        "/uploading" => {
            let json = release_json(base, "v9.4.0", 10, false, "");
            (200, vec![], json.replace(r#""state":"uploaded""#, r#""state":"new""#).into_bytes())
        }
        _ => (404, vec![], br#"{"message":"Not Found","documentation_url":"https://docs.github.com/rest/releases/releases#get-the-latest-release","status":"404"}"#.to_vec()),
    });
    let mut limited = Checker::new(&format!("{base}/limited"), v("1.1.0"));
    assert_eq!(limited.check(), Err(UpdError::RateLimited(Some(reset))));
    let asked = log.lock().unwrap().len();
    // Waits for the reset instead of asking again.
    assert_eq!(limited.check(), Err(UpdError::RateLimited(Some(reset))));
    assert_eq!(log.lock().unwrap().len(), asked);

    let Err(UpdError::RateLimited(Some(until))) = Checker::new(&format!("{base}/secondary"), v("1.1.0")).check() else { panic!() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert!((now + 85..=now + 95).contains(&until));
    assert_eq!(Checker::new(&format!("{base}/forbidden"), v("1.1.0")).check(), Err(UpdError::Http(403)));
    assert_eq!(Checker::new(&format!("{base}/broken"), v("1.1.0")).check(), Err(UpdError::Server(502)));
    assert_eq!(Checker::new(&format!("{base}/garbage"), v("1.1.0")).check(), Err(UpdError::BadAnswer));
    assert_eq!(Checker::new(&format!("{base}/none"), v("1.1.0")).check(), Err(UpdError::NoRelease));
    assert_eq!(Checker::new(&format!("{base}/uploading"), v("1.1.0")).check(), Ok(Found::NotReady(v("9.4.0"))));
    // Nobody listening.
    assert!(matches!(Checker::new("http://127.0.0.1:9/latest", v("1.1.0")).check(), Err(UpdError::Offline | UpdError::Timeout)));
}

/// The whole update with the background thread: shell scripts play the old and the new exe.
#[cfg(unix)]
#[test]
fn updater_swaps_starts_and_rolls_back() {
    use grindwatch::update::alt_path;
    use std::os::unix::fs::PermissionsExt;

    fn wait(u: &Updater, done: impl Fn(&update::State) -> bool) {
        let t = Instant::now();
        while !done(&u.state()) {
            assert!(t.elapsed() < Duration::from_secs(20), "{:?}", u.state());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    for (name, script, works) in [("works", "#!/bin/sh\nsleep 4\n", true), ("broken", "#!/bin/sh\nexit 7\n", false)] {
        let new = script.as_bytes().to_vec();
        let hash = sha256::digest_hex(&new);
        let tag: &'static str = if works { "v9.5.0" } else { "v9.6.0" };
        let (base, _) = serve(github_like(tag, new.clone(), format!("{hash}  Grindwatch.exe"), None));
        let dir = temp_dir(name);
        let exe = dir.join("grindwatch");
        let old = b"#!/bin/sh\necho alt\n";
        std::fs::write(&exe, old).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let wakes = Arc::new(Mutex::new(0u32));
        let woken = wakes.clone();
        let u = Updater::spawn(Options {
            url: Some(format!("{base}{LATEST}")),
            exe: exe.clone(),
            current: v("1.1.0"),
            first_check: Duration::ZERO,
            watch: Duration::from_millis(1500),
            wake: Some(Arc::new(move || *woken.lock().unwrap() += 1)),
            log: None,
            hint_gap: update::HINT_GAP,
            retries: &update::INSTALL_RETRIES,
        });
        wait(&u, |s| s.checked.is_some());
        assert_eq!(u.state().available.as_ref().map(|r| r.tag.as_str()), Some(tag));
        assert_eq!(u.state().install, Install::Idle, "nothing happens without the click");
        u.install();
        if works {
            wait(&u, |s| s.close_now);
            assert_eq!(std::fs::read(&exe).unwrap(), new);
            assert_eq!(std::fs::read(alt_path(&exe)).unwrap(), old);
            assert!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o111 != 0);
            assert!(update::clean_up(&exe));
        } else {
            wait(&u, |s| matches!(s.install, Install::Failed(_)));
            assert_eq!(u.state().install, Install::Failed(UpdError::Start));
            assert!(!u.state().close_now);
            assert_eq!(std::fs::read(&exe).unwrap(), old, "the old version is back");
            assert!(!alt_path(&exe).exists() && !download_path(&exe).exists());
        }
        assert!(*wakes.lock().unwrap() >= 4, "the window is woken for every change");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn no_checks_without_a_source() {
    let u = update::Updater::spawn(update::Options {
        url: None,
        exe: PathBuf::from("Grindwatch.exe"),
        current: v("1.1.0"),
        first_check: Duration::ZERO,
        watch: Duration::from_secs(1),
        wake: None,
        log: None,
        hint_gap: update::HINT_GAP,
        retries: &INSTALL_RETRIES,
    });
    assert!(!u.nudge(&v("9.0.0")), "no checks, no hints");
    assert!(u.state().disabled);
    u.check_now();
    assert_eq!(u.state().checked.as_ref().map(|c| c.1.clone()), Some(Err(UpdError::Unsupported)));
    u.install();
    assert_eq!(u.state().install, update::Install::Idle);
}
