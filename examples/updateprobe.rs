//! Runs the tracker's update path against the real update server, step by step, the way the
//! window does it (same `grindwatch::update` code, same WinHTTP client), but into a temporary
//! folder with a stand-in exe, so nothing on this PC changes:
//!
//!   cargo run --example updateprobe -- [url] [current version]
//!
//! Default: the official server and version 1.3.10 (any version below the one on offer shows
//! the whole path: check, checksum file, download, verification, swap).

use grindwatch::update::{self, Checker, Found, DEFAULT_URL};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let url = args.first().cloned().unwrap_or_else(|| DEFAULT_URL.to_string());
    let current = update::Version::parse(args.get(1).map(String::as_str).unwrap_or("1.3.10")).expect("version");
    println!("server   {}", url);
    println!("current  {}", current);

    let mut checker = Checker::new(&url, current);
    let t = Instant::now();
    let found = checker.check();
    println!("check    {:?} ({:.1?})", found.as_ref().map(|f| match f {
        Found::Newer(r) => format!("newer {} exe={:?} sha_file={:?}", r.version, r.exe.as_ref().map(|a| (&a.url, a.size)), r.sha_file.as_ref().map(|a| &a.url)),
        Found::Current => "current".into(),
        Found::NotReady(v) => format!("not ready {}", v),
    }), t.elapsed());
    // A second check right after, as the 6-hour cycle does it (ETag / cached answer).
    let t = Instant::now();
    let again = checker.check();
    println!("check 2  {:?} ({:.1?})", again.as_ref().map(|f| matches!(f, Found::Newer(_))), t.elapsed());
    let Ok(Found::Newer(rel)) = found else {
        println!("nothing to install");
        return;
    };

    let dir = std::env::temp_dir().join(format!("grindwatch-updateprobe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("Grindwatch.exe");
    std::fs::write(&exe, b"MZ stand-in for the running tracker").unwrap();

    let t = Instant::now();
    let mut last = Instant::now();
    let mut first_byte: Option<std::time::Duration> = None;
    let result = update::download(&rel, &exe, &url, &mut |done, total| {
        if done > 0 && first_byte.is_none() {
            first_byte = Some(t.elapsed());
        }
        if last.elapsed().as_secs_f32() > 2.0 || (total > 0 && done == total) {
            println!("  {:>6.1} MB / {:.1} MB  ({:.1?})", done as f64 / 1048576.0, total as f64 / 1048576.0, t.elapsed());
            last = Instant::now();
        }
    });
    println!("download {:?} ({:.1?}, first byte after {:?})", result.as_ref().map(|p| p.display().to_string()), t.elapsed(), first_byte);
    match &result {
        Ok(path) => {
            let bytes = std::fs::read(path).unwrap();
            let mut h = update::sha256::Sha256::new();
            h.update(&bytes);
            println!("file     {} bytes, sha256 {}", bytes.len(), update::sha256::hex(&h.finish()));
            let swapped = update::swap_in(&exe, path);
            println!("swap     {:?}", swapped.as_ref().map(|s| (s.exe.display().to_string(), s.alt.display().to_string())));
            if let Ok(s) = swapped {
                let now_exe = std::fs::metadata(&s.exe).map(|m| m.len()).unwrap_or(0);
                let alt = std::fs::read(&s.alt).unwrap_or_default();
                println!("after    exe {} bytes, alt {:?}", now_exe, String::from_utf8_lossy(&alt));
                println!("rollback {:?}", update::roll_back(&s));
            }
        }
        Err(e) => println!("german   {}", e.german()),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
