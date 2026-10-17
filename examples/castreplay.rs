//! Plays a log of `sprec` (seconds, SP, SP max, weight, EXP bars) through `castwatch` as the
//! tracker reads it: the cast cost found, the casts, the bar steps and whether they follow the casts.
//!   castreplay <log.tsv>...
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            println!("{path}: nicht lesbar");
            continue;
        };
        let mut cw = grindwatch::castwatch::CastWatch::default();
        let (mut casts, mut reads, mut steps) = (0, 0, 0);
        let mut last_bars = None;
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 5 {
                continue;
            }
            let t: f64 = f[0].parse().unwrap_or(0.0);
            let sp = f[1].parse().ok();
            let weight = f[3].parse().ok();
            // "[(54, 110), (53, 110)]"
            let nums: Vec<u32> = f[4].split(|c: char| !c.is_ascii_digit()).filter_map(|s| s.parse().ok()).collect();
            let bars = (nums.len() >= 4).then(|| (nums[0], nums[2]));
            if bars.is_some() && last_bars.is_some() && bars != last_bars {
                steps += 1;
            }
            if bars.is_some() {
                last_bars = bars;
            }
            let n = cw.read(t, sp, weight, bars);
            if n > 0 {
                println!("  {t:7.1} s  Cast (SP {sp:?})");
            }
            casts += n;
            reads += 1;
        }
        println!("{path}: {reads} Messungen, Kosten {:?}, {casts} Casts, {steps} Balkenschritte, EXP folgt den Casts: {}", cw.cost(), cw.exp_follows());
    }
}
