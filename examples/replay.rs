use grindwatch::bar;
use grindwatch::character::{vote, CharRuntime, TickInput};
use grindwatch::config::AppConfig;
use grindwatch::imageops::{load_png_rgba, prepare_for_ocr, save_png_gray};
use grindwatch::parser::ExpParser;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tesseract(img: &Path) -> Vec<String> {
    let out = Command::new("tesseract")
        .arg(img)
        .arg("stdout")
        .args(["--psm", "6", "-l", "eng"])
        .output()
        .expect("tesseract fehlt");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn ocr_all(dir: &Path, ticks: usize, threads: usize, cfg: &AppConfig) -> Vec<Vec<String>> {
    let cache = dir.join(format!("ocr_cache_s{}_i{}.json", cfg.ocr.scale, cfg.ocr.invert));
    if let Ok(s) = std::fs::read_to_string(&cache) {
        return serde_json::from_str(&s).unwrap();
    }
    let tmp = std::env::temp_dir().join("grindwatch_replay");
    std::fs::create_dir_all(&tmp).unwrap();
    let mut ocr: Vec<Vec<String>> = vec![Vec::new(); ticks];
    let results: Vec<Vec<(usize, Vec<String>)>> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads)
            .map(|k| {
                let (dir, tmp, ocfg) = (dir.to_path_buf(), tmp.clone(), cfg.ocr.clone());
                s.spawn(move || {
                    (k..ticks)
                        .step_by(threads)
                        .map(|i| {
                            let img = load_png_rgba(&dir.join(format!("chat_{:05}.png", i))).unwrap();
                            let g = prepare_for_ocr(&img, ocfg.scale, ocfg.invert, 2600);
                            let p = tmp.join(format!("ocr_{}_{:05}.png", k, i));
                            save_png_gray(&p, &g).unwrap();
                            (i, tesseract(&p))
                        })
                        .collect()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for r in results {
        for (i, l) in r {
            ocr[i] = l;
        }
    }
    std::fs::write(&cache, serde_json::to_string(&ocr).unwrap()).unwrap();
    ocr
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("Frame-Ordner angeben"));
    let threads: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(2);
    let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).unwrap()).unwrap();
    let events: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("events.json")).unwrap()).unwrap();
    let ticks = meta["ticks"].as_u64().unwrap() as usize;
    let cfg = AppConfig::default();
    let ocr = ocr_all(&dir, ticks, threads, &cfg);

    let parser = ExpParser::new(&cfg.parser).unwrap();
    let cal = bar::calibrate(&load_png_rgba(&dir.join("bar_00000.png")).unwrap()).expect("Kalibrierung");
    let mut level = meta["start_level"].as_u64().unwrap() as u32;
    let mut c = CharRuntime::default();
    let mut max_bar_err: f64 = 0.0;
    let mut counted: BTreeMap<(u64, u64), i64> = BTreeMap::new();
    let mut timeline = String::new();
    let mut truth_cum = 0i64;
    let mut cnt_cum = 0i64;
    let mut hist: Vec<(i64, i64)> = Vec::new();
    let dbg = std::env::var("DEBUG_DIFF").is_ok();
    for i in 0..ticks {
        let b = load_png_rgba(&dir.join(format!("bar_{:05}.png", i))).unwrap();
        let f = bar::measure(&b, &cal);
        if let Some(f) = f {
            let truth = events[i]["frac"].as_f64().unwrap();
            let q = (truth * b.w as f64).floor() / b.w as f64;
            max_bar_err = max_bar_err.max((f - q).abs());
        }
        let n_before = c.session.events.len();
        c.tick(
            TickInput { now: i as f64, ocr_lines: Some(&ocr[i]), bar: f.map(|f| (f, b.w)) },
            &parser,
            &cfg.base_exp_table,
            cfg.idle_pause_secs as f64,
            &mut level,
        );
        for (r, v) in &c.last_finalized {
            if let Some(g) = v {
                if (g.base > 0 && g.job == 0) || (g.base == 0 && g.job > 0) {
                    eprintln!("t={} partial {:?} <- {:?}", i, g, r);
                }
            }
        }
        if i > 0 {
            for l in events[i]["new"].as_array().unwrap() {
                let l = l.as_str().unwrap();
                if !l.contains(" : ") && parser.parse(l).is_some() {
                    truth_cum += 1;
                }
            }
        }
        cnt_cum += (c.session.events.len() - n_before) as i64;
        hist.push((truth_cum, cnt_cum));
        if dbg && i >= 4 {
            let d_now = hist[i - 3].0 - cnt_cum;
            let d_prev = hist[i - 4].0 - hist[i - 1].1;
            if d_now != d_prev {
                eprintln!("--- t={} diff {} -> {} (resyncs {}, glitches {})", i, d_prev, d_now, c.lines.resyncs, c.lines.dropped_glitches);
                for k in i.saturating_sub(4)..=i {
                    eprintln!("  t={} truth_new={:?}", k, events[k]["new"]);
                    eprintln!("       ocr={:?}", ocr[k]);
                }
            }
        }
        for e in &c.session.events[n_before..] {
            *counted.entry((e.1, e.2)).or_default() += 1;
            timeline.push_str(&format!("t={} +{} / +{}\n", i, e.1, e.2));
        }
    }
    for f in c.lines.flush() {
        if let Some(g) = vote(&parser, &f.readings) {
            c.session.add(ticks as f64, g);
            *counted.entry((g.base, g.job)).or_default() += 1;
        }
    }
    let mut truth: BTreeMap<(u64, u64), i64> = BTreeMap::new();
    for i in 1..ticks {
        for l in events[i]["new"].as_array().unwrap() {
            let l = l.as_str().unwrap();
            if l.contains(" : ") {
                continue;
            }
            if let Some(g) = parser.parse(l) {
                *truth.entry((g.base, g.job)).or_default() += 1;
            }
        }
    }
    let mut diff = String::new();
    let keys: std::collections::BTreeSet<(u64, u64)> = truth.keys().chain(counted.keys()).copied().collect();
    for k in keys {
        let (t, g) = (truth.get(&k).copied().unwrap_or(0), counted.get(&k).copied().unwrap_or(0));
        if t != g {
            diff.push_str(&format!("  {:?}: Soll {} Ist {}\n", k, t, g));
        }
    }
    let tmp = std::env::temp_dir().join("grindwatch_replay");
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("timeline.txt"), &timeline).unwrap();

    let tb = meta["truth_base"].as_u64().unwrap() as f64;
    let tj = meta["truth_job"].as_u64().unwrap() as f64;
    let tl = meta["truth_lines"].as_u64().unwrap();
    let eb = (c.session.base as f64 - tb) / tb;
    let ej = (c.session.job as f64 - tj) / tj;
    let ebar = (c.bar.gained - tb) / tb;
    println!("Frames: {}", ticks);
    println!("EXP-Zeilen   Soll {}  Ist {}", tl, c.session.lines);
    println!("Base EXP     Soll {:.0}  Log {}  Abw {:+.3}%", tb, c.session.base, eb * 100.0);
    println!("Job EXP      Soll {:.0}  Log {}  Abw {:+.3}%", tj, c.session.job, ej * 100.0);
    println!("Base Balken  Soll {:.0}  Bar {:.0}  Abw {:+.3}%  Level-Ups {}", tb, c.bar.gained, ebar * 100.0, c.bar.levelups);
    println!("Level Ende   Soll {}  Ist {}", meta["end_level"], level);
    println!("Balken max. Messfehler {:.5} ({:.2} px)", max_bar_err, max_bar_err * 180.0);
    println!("Resyncs {}  verworfene Glitches {}", c.lines.resyncs, c.lines.dropped_glitches);
    println!("Base/h Log {:.0}  Base/h Balken {:.0}", c.session.per_hour(c.session.base as f64).unwrap_or(0.0), c.bar_per_hour().unwrap_or(0.0));
    println!("Urteil: {:?}", c.verdict(&cfg.base_exp_table, level, cfg.tolerance_pct));
    println!("Werte-Differenzen (Soll vs Ist):\n{}", if diff.is_empty() { "  keine\n".into() } else { diff });
    let ok = eb.abs() < 0.005 && ej.abs() < 0.005 && ebar.abs() < 0.03 && level == meta["end_level"].as_u64().unwrap() as u32;
    std::process::exit(if ok { 0 } else { 1 });
}
