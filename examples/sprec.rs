//! Logs one character's SP, weight and level bars (Basic Information window) five times a second,
//! as evidence for counting casts and kills: log.tsv (seconds, SP, SP max, weight, base bar, job
//! bar) and the whole window as b_<n>.png whenever a bar moves, once a minute m_<n>.png.
//!   sprec <character name> <seconds> <out dir>
#[cfg(windows)]
fn main() {
    use grindwatch::basicinfo;
    let a: Vec<String> = std::env::args().skip(1).collect();
    let name = &a[0];
    let secs: f64 = a[1].parse().unwrap();
    let out = std::path::PathBuf::from(&a[2]);
    let _ = std::fs::create_dir_all(&out);
    let mut wgc = grindwatch::win::wgc::Wgc::new().unwrap();
    let mut hwnd = None;
    for w in grindwatch::win::capture::find_game_windows() {
        if wgc.watch(w.hwnd).is_err() {
            continue;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        let Ok(Some(img)) = wgc.grab_full(w.hwnd) else { continue };
        let img = basicinfo::undim(&img).into_owned();
        let found = basicinfo::pixel_name(&img, false).flatten().or_else(|| basicinfo::pixel_name(&img, true).flatten());
        println!("{} {:?}", w.hwnd, found);
        if found.as_deref() == Some(name.as_str()) {
            hwnd = Some(w.hwnd);
            break;
        }
    }
    let Some(hwnd) = hwnd else {
        println!("{name} nicht gefunden");
        return;
    };
    let t0 = std::time::Instant::now();
    let mut log = String::new();
    let mut last_bars = None;
    let mut minute = -1i64;
    let mut n = 0u32;
    while t0.elapsed().as_secs_f64() < secs {
        let tick = std::time::Instant::now();
        let Ok(Some(full)) = wgc.grab_full(hwnd) else {
            std::thread::sleep(std::time::Duration::from_millis(20));
            continue;
        };
        let t = t0.elapsed().as_secs_f64();
        let img = basicinfo::undim(&full).into_owned();
        let v = basicinfo::pixel_values(&img);
        let bars = basicinfo::level_bars(&img.crop(-4, -2, 250, 150));
        let sp = v.as_ref().and_then(|v| v.sp);
        let weight = v.as_ref().and_then(|v| v.weight);
        log.push_str(&format!(
            "{t:.3}\t{}\t{}\t{}\t{:?}\n",
            sp.map_or("-".into(), |s| s.cur.to_string()),
            sp.map_or("-".into(), |s| s.max.to_string()),
            weight.map_or("-".into(), |w| w.0.to_string()),
            bars
        ));
        if !bars.is_empty() {
            if last_bars.as_ref().is_some_and(|l| *l != bars) {
                let _ = grindwatch::imageops::save_png_rgba(&out.join(format!("b_{n:05}.png")), &full);
            }
            last_bars = Some(bars);
        }
        if (t / 60.0) as i64 != minute {
            minute = (t / 60.0) as i64;
            let _ = grindwatch::imageops::save_png_rgba(&out.join(format!("m_{n:05}.png")), &full);
            let _ = std::fs::write(out.join("log.tsv"), &log);
        }
        n += 1;
        let spent = tick.elapsed();
        if spent < std::time::Duration::from_millis(200) {
            std::thread::sleep(std::time::Duration::from_millis(200) - spent);
        }
    }
    let _ = std::fs::write(out.join("log.tsv"), log);
    println!("{n} Messungen");
}
#[cfg(not(windows))]
fn main() {}
