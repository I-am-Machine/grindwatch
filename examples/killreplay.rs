//! Replays a kill counter recording (the files `debug/killprobe*.csv` and the frames in
//! `debug/killprobe/`) and prints per character what the counter shows against its EXP messages:
//! `cargo run --release --example killreplay -- <debug folder>`
//!
//! Columns: EXP kills (base EXP messages), the bar count before (filled bars only) and now
//! (plus monsters first seen dying), the characters it shares EXP with, whether windows cover
//! its fight zone (from the frames, where saved), and what the counter shows before and now.

use grindwatch::imageops::load_png_rgba;
use grindwatch::killreplay::{load, replay};
use grindwatch::killshare::KillSource;
use grindwatch::mobbars::{find_bars, ui_cover, Bar, Pixels, COVERED};
use std::collections::BTreeMap;
use std::path::Path;

/// The tracker as it was before monsters first seen dying counted (for the "before" column).
#[derive(Default)]
struct OldTracker {
    tracks: Vec<(f32, f32, f32, f64)>,
    pending: Vec<(f32, f32, f32, f64)>,
    kills: u64,
}

impl OldTracker {
    fn update(&mut self, now: f64, bars: &[Bar]) {
        let mut pairs = Vec::new();
        for (ti, t) in self.tracks.iter().enumerate() {
            let reach = 40.0 + 900.0 * (now - t.3) as f32;
            for (bi, b) in bars.iter().enumerate() {
                let (bx, by) = b.centre();
                let d = (bx - t.0).hypot(by - t.1);
                if d <= reach && b.fill <= t.2 + 0.08 {
                    pairs.push((d, ti, bi));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut tu, mut bu) = (vec![false; self.tracks.len()], vec![false; bars.len()]);
        for (_, ti, bi) in pairs {
            if tu[ti] || bu[bi] {
                continue;
            }
            (tu[ti], bu[bi]) = (true, true);
            let (x, y) = bars[bi].centre();
            let t = &mut self.tracks[ti];
            *t = (x, y, t.2.min(bars[bi].fill_max), now);
        }
        self.pending.retain(|p| now - p.3 <= 8.0);
        for (bi, b) in bars.iter().enumerate() {
            if bu[bi] {
                continue;
            }
            let (x, y) = b.centre();
            let back = self.pending.iter().enumerate().filter(|(_, p)| (x - p.0).hypot(y - p.1) <= 250.0 && b.fill <= p.2 + 0.08).min_by(|a, c| (x - a.1 .0).hypot(y - a.1 .1).total_cmp(&(x - c.1 .0).hypot(y - c.1 .1))).map(|(i, _)| i);
            if let Some(i) = back {
                let p = self.pending.swap_remove(i);
                self.tracks.push((x, y, p.2.min(b.fill_max), now));
                continue;
            }
            self.tracks.push((x, y, b.fill_max, now));
            if b.fill_max > 0.02 {
                self.kills += 1;
            }
        }
        let (keep, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.tracks).into_iter().partition(|t| now - t.3 <= 0.6);
        self.tracks = keep;
        self.pending.extend(gone.into_iter().filter(|t| t.2 > 0.02));
    }
}

fn main() -> Result<(), String> {
    let dir = std::env::args().nth(1).ok_or("usage: killreplay <debug folder>")?;
    let dir = Path::new(&dir);
    let rec = load(dir)?;
    // Frames are named f<no>_<ms>.png; they belong to the client sampled at that moment.
    let mut covered: BTreeMap<i64, bool> = BTreeMap::new();
    let mut frames: Vec<(i64, std::path::PathBuf)> = std::fs::read_dir(dir.join("killprobe"))
        .map(|r| {
            r.filter_map(|e| e.ok().map(|e| e.path()))
                .filter_map(|p| {
                    let ms: i64 = p.file_stem()?.to_str()?.split('_').nth(1)?.parse().ok()?;
                    Some((ms, p))
                })
                .collect()
        })
        .unwrap_or_default();
    frames.sort();
    // The probed client: the one most frame times belong to (older frames may lie around).
    let at = |ms: i64| rec.samples.iter().find_map(|(id, s)| s.iter().find(|x| (x.0 - ms as f64 / 1000.0).abs() < 0.0005).map(|x| (*id, x.1.clone())));
    let mut votes: BTreeMap<i64, usize> = BTreeMap::new();
    for (ms, _) in &frames {
        if let Some((id, _)) = at(*ms) {
            *votes.entry(id).or_default() += 1;
        }
    }
    let probed = votes.iter().max_by_key(|v| *v.1).filter(|v| *v.1 >= 5).map(|v| *v.0);
    let mut cover = Vec::new();
    let (mut found, mut logged) = (0usize, 0usize);
    for (ms, path) in &frames {
        let Some((id, bars)) = at(*ms) else { continue };
        if Some(id) != probed {
            continue;
        }
        let Ok(f) = load_png_rgba(path) else { continue };
        let p = Pixels::packed(&f.data, f.w, f.h, false);
        cover.push(ui_cover(&p, f.w as i32 / 2, f.h as i32 / 2));
        found += find_bars(&p).len();
        logged += bars.len();
    }
    if let Some(id) = probed.filter(|_| !cover.is_empty()) {
        cover.sort_by(|a, b| a.total_cmp(b));
        let med = cover[cover.len() / 2];
        println!("frames of {:?}: {}, windows cover {:.0} % of the fight zone (median)", rec.chars.get(&id).map(|c| &c.0), cover.len(), med * 100.0);
        covered.insert(id, med >= COVERED);
    }
    if !frames.is_empty() {
        println!("bars in the frames now: {}, logged while recording: {}", found, logged);
    }
    // What the engine's check of who shares EXP costs (it runs every 5 s).
    let t = std::time::Instant::now();
    for _ in 0..20 {
        std::hint::black_box(grindwatch::killreplay::share_partners(&rec));
    }
    println!("sharing check for all {} characters: {:.2} ms", rec.chars.len(), t.elapsed().as_secs_f64() * 1000.0 / 20.0);
    println!();
    println!("{:<20} {:<18} {:>5} {:>7} {:>9} {:>6}  {:<28} {:>7}  {:>6}  {:>6}", "char", "map", "EXP", "bars", "bars now", "dying", "shares EXP with", "covered", "before", "now");
    let rows = replay(&rec, &covered);
    for r in &rows {
        let alone = !rows.iter().any(|o| o.id != r.id && o.map == r.map);
        let mut old = OldTracker::default();
        for (t, bars) in &rec.samples[&r.id] {
            old.update(*t, bars);
        }
        let before = if alone && r.exp_kills > 0 { r.exp_kills } else { old.kills };
        let partners = match &r.partners {
            None => "?".to_string(),
            Some(p) if p.is_empty() => "-".to_string(),
            Some(p) => p.join(", "),
        };
        let tag = match r.source {
            KillSource::Bars => "",
            KillSource::OwnExp => " EXP",
            KillSource::Party => " Party",
        };
        println!(
            "{:<20} {:<18} {:>5} {:>7} {:>9} {:>6}  {:<28} {:>7}  {:>6}  {:>6}{}",
            r.name,
            r.map,
            r.exp_kills,
            old.kills,
            r.bars_alive + r.bars_dying,
            r.bars_dying,
            partners,
            if r.covered { "yes" } else { "" },
            before,
            r.shown,
            tag
        );
    }
    Ok(())
}
