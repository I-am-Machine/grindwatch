//! The frame rate of every game client, the way the tracker measures it (`grindwatch::fps`):
//! a capture of each window, the time of every picture it showed. Reads no pixels.
//!
//!   cargo run --example fpsprobe -- [seconds] [gap ms]
//!
//! Prints per client the pictures per second, the spread of the time between two pictures and
//! every gap of at least the given length (default 150 ms).

#[cfg(windows)]
fn main() {
    use grindwatch::fps::{clock as qpc_now, Meter, SEC};
    use grindwatch::win::wgc::Wgc;
    use std::collections::BTreeMap;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let secs: f64 = args.first().and_then(|a| a.parse().ok()).unwrap_or(20.0);
    let gap_ms: i64 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(150);
    let wins = grindwatch::win::capture::find_game_windows();
    let mut wgc = Wgc::new().expect("Fensteraufnahme");
    wgc.set_measure(true);
    for w in &wins {
        if let Err(e) = wgc.watch(w.hwnd) {
            println!("{:>8x} {}: {}", w.hwnd, w.title, e);
        }
    }
    let t0 = qpc_now();
    let mut all: BTreeMap<isize, Vec<i64>> = BTreeMap::new();
    let mut lag: BTreeMap<isize, i64> = BTreeMap::new();
    // Visible share of each window, per second of the run.
    let mut vis: BTreeMap<isize, BTreeMap<i64, f32>> = BTreeMap::new();
    let ids: Vec<isize> = wins.iter().map(|w| w.hwnd).collect();
    // CPU time of each client's process, of the tracker and of the desktop window manager.
    let mut procs: Vec<(String, u32)> = wins.iter().map(|w| (format!("{:x}", w.hwnd), pid_of(w.hwnd))).collect();
    procs.extend(pids_named(&["Grindwatch.exe", "dwm.exe"]));
    let mut cpu: BTreeMap<String, BTreeMap<i64, f64>> = BTreeMap::new();
    let mut cpu_last: BTreeMap<String, (i64, u64)> = BTreeMap::new();
    while ((qpc_now() - t0) as f64) < secs * SEC as f64 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let now = qpc_now();
        for (name, pid) in &procs {
            let Some(t) = cpu_time(*pid) else { continue };
            if let Some((t0, c0)) = cpu_last.insert(name.clone(), (now, t)) {
                // Share of one core in this step, charged to the second it ends in.
                *cpu.entry(name.clone()).or_default().entry(now / SEC).or_default() += (t - c0) as f64 / (now - t0) as f64 * 100.0 * (now - t0) as f64 / SEC as f64;
            }
        }
        for (id, share) in grindwatch::win::capture::visible_shares(&ids) {
            let e = vis.entry(id).or_default().entry(now / SEC).or_insert(1.0);
            *e = e.min(share);
        }
        for ft in wgc.take_frame_times() {
            if let Some(&last) = ft.times.last() {
                let l = lag.entry(ft.hwnd).or_default();
                *l = (*l).max(now - last);
            }
            all.entry(ft.hwnd).or_default().extend(ft.times);
        }
    }
    let end = qpc_now();
    for w in &wins {
        let times = all.get(&w.hwnd).cloned().unwrap_or_default();
        println!("\n{:>8x} {} ({}x{}{})", w.hwnd, w.title, w.w, w.h, if w.minimized { ", minimiert" } else { "" });
        if times.len() < 2 {
            println!("  {} Bilder", times.len());
            continue;
        }
        let mut m = Meter::default();
        let gaps = m.add(&times, gap_ms * SEC / 1000);
        let mut iv: Vec<i64> = times.windows(2).map(|p| p[1] - p[0]).collect();
        iv.sort_unstable();
        let q = |f: f64| iv[((iv.len() - 1) as f64 * f) as usize] as f64 / 1e4;
        let span = (times[times.len() - 1] - times[0]) as f64 / SEC as f64;
        let per_sec: Vec<u32> = (times[0] / SEC + 1..times[times.len() - 1] / SEC).map(|s| times.iter().filter(|t| **t / SEC == s).count() as u32).collect();
        println!(
            "  {} Bilder in {:.1} s = {:.1}/s, Sekunden min {} max {}, Abstand ms Median {:.1} p95 {:.1} p99 {:.1} max {:.1}, Verzug bis zur Abholung max {:.0} ms, nach dem letzten {:.0} ms",
            times.len(),
            span,
            (times.len() - 1) as f64 / span,
            per_sec.iter().min().unwrap_or(&0),
            per_sec.iter().max().unwrap_or(&0),
            q(0.5),
            q(0.95),
            q(0.99),
            q(1.0),
            lag.get(&w.hwnd).copied().unwrap_or(0) as f64 / 1e4,
            (end - times[times.len() - 1]) as f64 / 1e4,
        );
        println!("  je Sekunde: {:?}", per_sec);
        let v = vis.get(&w.hwnd).cloned().unwrap_or_default();
        let secs: Vec<i64> = (times[0] / SEC + 1..times[times.len() - 1] / SEC).collect();
        println!("  sichtbar %: {:?}", secs.iter().map(|s| v.get(s).map_or(-1, |x| (x * 100.0).round() as i32)).collect::<Vec<_>>());
        let c = cpu.get(&format!("{:x}", w.hwnd)).cloned().unwrap_or_default();
        println!("  CPU % Kern: {:?}", secs.iter().map(|s| c.get(s).map_or(-1, |x| x.round() as i32)).collect::<Vec<_>>());
        for g in gaps {
            println!("  Aussetzer bei {:.2} s: {:.0} ms", (g.start - t0) as f64 / SEC as f64, (g.end - g.start) as f64 / 1e4);
        }
    }
    print_cpu(&cpu, "Grindwatch.exe");
    print_cpu(&cpu, "dwm.exe");
}

#[cfg(windows)]
fn print_cpu(cpu: &std::collections::BTreeMap<String, std::collections::BTreeMap<i64, f64>>, name: &str) {
    for (n, per) in cpu.iter().filter(|(n, _)| n.as_str() == name) {
        println!("\n{} CPU % Kern je Sekunde: {:?}", n, per.values().map(|x| x.round() as i32).collect::<Vec<_>>());
    }
}

#[cfg(windows)]
fn pid_of(hwnd: isize) -> u32 {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid)) };
    pid
}

/// (name, pid) of the running processes with these names.
#[cfg(windows)]
fn pids_named(names: &[&str]) -> Vec<(String, u32)> {
    let out = std::process::Command::new("tasklist").args(["/fo", "csv", "/nh"]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split("\",\"").map(|x| x.trim_matches('"')).collect();
            let name = *f.first()?;
            names.iter().any(|n| n.eq_ignore_ascii_case(name)).then(|| Some((name.to_string(), f.get(1)?.parse().ok()?)))?
        })
        .collect()
}

/// CPU time of a process so far, 100 ns.
#[cfg(windows)]
fn cpu_time(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let r = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u);
        let _ = CloseHandle(h);
        r.ok()?;
        let v = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        Some(v(k) + v(u))
    }
}

#[cfg(not(windows))]
fn main() {
    println!("nur unter Windows");
}
