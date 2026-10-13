//! The update against a local stand-in for GitHub (a std TcpListener): the release JSON with
//! ETag and rate limit, release files behind a redirect, the checksum file. Drives check,
//! download and verification as the tracker does; on Unix also the swap, the start of the new
//! version and the rollback, with shell scripts standing in for the exe.

use grindwatch::update::{self, download_path, sha256, Checker, Found, UpdError, Version};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
    use grindwatch::update::{alt_path, Install, Options, Updater};
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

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
    });
    assert!(u.state().disabled);
    u.check_now();
    assert_eq!(u.state().checked.as_ref().map(|c| c.1.clone()), Some(Err(UpdError::Unsupported)));
    u.install();
    assert_eq!(u.state().install, update::Install::Idle);
}
