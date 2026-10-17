//! Records one client's whole window every 250 ms with its level bars (Basic Information window),
//! as material for the death animation reader (`deathwatch`): z_<n>.png and log.tsv
//! (frame, seconds, base and job bar).
//!   deathrec <hwnd> <seconds> <out dir>
#[cfg(windows)]
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let hwnd: isize = a[0].parse().unwrap();
    let secs: f64 = a[1].parse().unwrap();
    let out = std::path::PathBuf::from(&a[2]);
    let _ = std::fs::create_dir_all(&out);
    let mut wgc = grindwatch::win::wgc::Wgc::new().unwrap();
    wgc.watch(hwnd).unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<(std::path::PathBuf, grindwatch::imageops::Rgba)>();
    let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
    let writers: Vec<_> = (0..3)
        .map(|_| {
            let rx = rx.clone();
            std::thread::spawn(move || loop {
                let next = rx.lock().unwrap().recv();
                let Ok((path, img)) = next else { break };
                let _ = grindwatch::imageops::save_png_rgba(&path, &img);
            })
        })
        .collect();
    let t0 = std::time::Instant::now();
    let mut log = String::new();
    let mut n = 0;
    while t0.elapsed().as_secs_f64() < secs {
        let tick = std::time::Instant::now();
        let Ok(Some(full)) = wgc.grab_full(hwnd) else {
            std::thread::sleep(std::time::Duration::from_millis(20));
            continue;
        };
        let t = t0.elapsed().as_secs_f64();
        let bars = grindwatch::basicinfo::level_bars(&full.crop(-4, -2, 250, 150));
        log.push_str(&format!("{n}\t{t:.3}\t{bars:?}\n"));
        let _ = tx.send((out.join(format!("z_{n:04}.png")), full));
        n += 1;
        let spent = tick.elapsed();
        if spent < std::time::Duration::from_millis(250) {
            std::thread::sleep(std::time::Duration::from_millis(250) - spent);
        }
    }
    drop(tx);
    for w in writers {
        let _ = w.join();
    }
    let _ = std::fs::write(out.join("log.tsv"), log);
    println!("{n} frames");
}
#[cfg(not(windows))]
fn main() {}
