//! Replays a recording of the kill counter (`debug/killprobe.csv`, `killprobe_exp.csv`,
//! `killprobe_chars.csv`, written while `debug/killprobe.flag` runs) through the kill tracker
//! and the EXP sharing check: what each character's counter shows against its EXP messages.

use crate::killshare::{self, KillSituation, KillSource};
use crate::mobbars::{Bar, KillTracker};
use std::collections::BTreeMap;
use std::path::Path;

/// One client's samples: (seconds, bars in window coordinates).
pub type Samples = Vec<(f64, Vec<Bar>)>;

#[derive(Default)]
pub struct Recording {
    pub samples: BTreeMap<i64, Samples>,
    /// Base EXP messages per client: (seconds, base EXP). Recordings that log only the totals per
    /// battle log read split a read with several kills evenly.
    pub exp: BTreeMap<i64, Vec<(f64, u64)>>,
    /// Name and map per client.
    pub chars: BTreeMap<i64, (String, String)>,
    /// Share of the fight zone under game windows per client, where recorded.
    pub cover: BTreeMap<i64, Vec<f32>>,
}

/// `ms;window;[µs;count;]bars;born[;cover %]`, bars as `x,y,fill%,fill_max%,score%` joined by `|`.
pub fn parse_samples(text: &str, rec: &mut Recording) {
    for line in text.lines() {
        let f: Vec<&str> = line.trim().split(';').collect();
        if f.len() < 4 || f[1] == "round" {
            continue;
        }
        let (Ok(ms), Ok(id)) = (f[0].parse::<i64>(), f[1].parse::<i64>()) else { continue };
        let (bars, cover) = if f.len() >= 6 { (f[4], f.get(6)) } else { (f[2], None) };
        let list = bars
            .split('|')
            .filter(|b| !b.is_empty())
            .filter_map(|b| {
                let v: Vec<i64> = b.split(',').filter_map(|n| n.parse().ok()).collect();
                (v.len() == 5 && v[0] >= 0 && v[1] >= 0).then(|| Bar {
                    x: v[0] as u32,
                    y: v[1] as u32,
                    fill: v[2] as f32 / 100.0,
                    fill_max: v[3] as f32 / 100.0,
                    score: v[4] as f32 / 100.0,
                })
            })
            .collect();
        rec.samples.entry(id).or_default().push((ms as f64 / 1000.0, list));
        if let Some(c) = cover.and_then(|c| c.parse::<f32>().ok()) {
            rec.cover.entry(id).or_default().push(c / 100.0);
        }
    }
}

/// `ms;window;char;map;lines;base total[;messages]`: one row per battle log read that brought new
/// messages (`lines` counts base and job messages); `messages` lists each new base EXP message as
/// `base@seconds` (first read that long before the row), joined by `|`.
pub fn parse_exp(text: &str, rec: &mut Recording) {
    let mut prev: BTreeMap<i64, (u64, u64)> = BTreeMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.trim().split(';').collect();
        if f.len() < 6 {
            continue;
        }
        let (Ok(ms), Ok(id), Ok(lines), Ok(base)) = (f[0].parse::<i64>(), f[1].parse::<i64>(), f[4].parse::<u64>(), f[5].parse::<u64>()) else { continue };
        let t = ms as f64 / 1000.0;
        let out = rec.exp.entry(id).or_default();
        if let Some(vals) = f.get(6) {
            out.extend(vals.split('|').filter(|v| !v.is_empty()).filter_map(|v| {
                let (base, ago) = v.split_once('@').unwrap_or((v, "0"));
                Some((t - ago.parse::<f64>().ok()?, base.parse::<u64>().ok().filter(|b| *b > 0)?))
            }));
        } else if let Some((l0, b0)) = prev.get(&id) {
            // A kill brings a base and a job message.
            let gain = base.saturating_sub(*b0);
            let k = ((lines.saturating_sub(*l0) + 1) / 2).max(1);
            if gain > 0 {
                out.extend((0..k).map(|_| (t, gain / k)));
            }
        } else if base > 0 {
            // The first read: one kill of unknown EXP (0 never pairs with another message).
            out.push((t, 0));
        }
        prev.insert(id, (lines, base));
        rec.chars.entry(id).or_insert_with(|| (f[2].to_string(), f[3].to_string()));
    }
}

/// `window;char;map;autohunt;level`
pub fn parse_chars(text: &str, rec: &mut Recording) {
    for line in text.lines() {
        let f: Vec<&str> = line.trim().split(';').collect();
        if let (Some(Ok(id)), Some(name), Some(map)) = (f.first().map(|s| s.parse::<i64>()), f.get(1), f.get(2)) {
            rec.chars.insert(id, (name.to_string(), map.to_string()));
        }
    }
}

pub fn load(dir: &Path) -> Result<Recording, String> {
    let read = |n: &str| std::fs::read_to_string(dir.join(n)).map_err(|e| format!("{}: {}", n, e));
    let mut rec = Recording::default();
    parse_samples(&read("killprobe.csv")?, &mut rec);
    parse_exp(&read("killprobe_exp.csv").unwrap_or_default(), &mut rec);
    if let Ok(c) = read("killprobe_chars.csv") {
        parse_chars(&c, &mut rec);
    }
    Ok(rec)
}

/// What the counter makes of one client's recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Replayed {
    pub id: i64,
    pub name: String,
    pub map: String,
    /// Kills from the EXP messages (one per base EXP message).
    pub exp_kills: u64,
    /// Monsters whose filled bar showed first, and those first seen dying.
    pub bars_alive: u64,
    pub bars_dying: u64,
    /// Characters it shares EXP with (`None`: could not be told).
    pub partners: Option<Vec<String>>,
    pub covered: bool,
    pub source: KillSource,
    /// What the counter shows at the end.
    pub shown: u64,
}

/// End of the recording, with time for the last EXP messages to pair up.
fn end(rec: &Recording) -> f64 {
    let samples = rec.samples.values().filter_map(|s| s.last().map(|x| x.0));
    let exp = rec.exp.values().filter_map(|e| e.last().map(|x| x.0));
    samples.chain(exp).fold(0.0, f64::max) + killshare::SETTLE
}

/// Who shares EXP with whom (by name) at the end of the recording, map by map; `None` where it
/// could not be told.
pub fn share_partners(rec: &Recording) -> BTreeMap<i64, Option<Vec<String>>> {
    let end = end(rec);
    let mut partners = BTreeMap::new();
    let mut maps: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for (id, (_, map)) in &rec.chars {
        maps.entry(map.as_str()).or_default().push(*id);
    }
    let none = Vec::new();
    for (map, ids) in maps {
        let lines = |i: usize| rec.exp.get(&ids[i]).unwrap_or(&none);
        let groups = if map.is_empty() { vec![None; ids.len()] } else { killshare::share_groups(ids.len(), |i, j| killshare::shares(lines(i), lines(j), 0.0, end)) };
        for (i, g) in groups.into_iter().enumerate() {
            partners.insert(ids[i], g.map(|g| g.into_iter().map(|j| rec.chars[&ids[j]].0.clone()).collect()));
        }
    }
    partners
}

/// Feeds every client's samples through a fresh tracker and decides the source of its count the
/// way the engine does at the end of the recording. `covered` overrides the recorded window
/// cover per client.
pub fn replay(rec: &Recording, covered: &BTreeMap<i64, bool>) -> Vec<Replayed> {
    let partners = share_partners(rec);
    let mut out = Vec::new();
    for (id, samples) in &rec.samples {
        let mut k = KillTracker::default();
        for (t, bars) in samples {
            k.update(*t, bars);
        }
        let (name, map) = rec.chars.get(id).cloned().unwrap_or_default();
        let exp = rec.exp.get(id).cloned().unwrap_or_default();
        let partners = partners.get(id).cloned().flatten();
        let cover = covered.get(id).copied().unwrap_or_else(|| {
            let mut c = rec.cover.get(id).cloned().unwrap_or_default();
            c.sort_by(|a, b| a.total_cmp(b));
            c.get(c.len() / 2).map_or(false, |m| *m >= crate::mobbars::COVERED)
        });
        let sit = KillSituation {
            exp_works: !exp.is_empty(),
            sharing: partners.as_ref().map(|p| p.len()),
            covered: cover,
            bars_recent: k.kills,
            exp_recent: exp.len() as u64,
        };
        let source = killshare::kill_source(&sit, KillSource::Bars);
        out.push(Replayed {
            id: *id,
            name,
            map,
            exp_kills: exp.len() as u64,
            bars_alive: k.kills - k.seen_dying,
            bars_dying: k.seen_dying,
            partners,
            covered: cover,
            source,
            shown: if source == KillSource::Bars { k.kills } else { exp.len() as u64 },
        });
    }
    out
}

/// The recording as a kill watch would have seen it that looks at each client every `fast`
/// seconds while bars are around (`busy_secs` after the last one) and every `slow` seconds
/// otherwise: of the recorded samples, the first at or after each look was due. Recorded looks
/// come a few milliseconds early or late, so a sample counts as due `JITTER` before its time.
pub fn resample(rec: &Recording, fast: f64, slow: f64, busy_secs: f64) -> Recording {
    const JITTER: f64 = 0.02;
    let mut out = Recording { samples: BTreeMap::new(), exp: rec.exp.clone(), chars: rec.chars.clone(), cover: rec.cover.clone() };
    for (id, samples) in &rec.samples {
        let mut k = KillTracker::default();
        let mut due = f64::NEG_INFINITY;
        let mut kept = Vec::new();
        for (t, bars) in samples {
            if *t < due - JITTER {
                continue;
            }
            k.update(*t, bars);
            due = t + if k.busy(*t, busy_secs) { fast } else { slow };
            kept.push((*t, bars.clone()));
        }
        out.samples.insert(*id, kept);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brutalus() -> Recording {
        // 3 minutes on 10 clients: the four on Northern Cave Lu with their bars (Brutalus_Maximus
        // and ThatIsAFK! share EXP, Goldpiggies and Gregor_Kurzweilmann hunt on their own), the
        // EXP messages of all ten (five share EXP on Nordfeld Cave 2F).
        load(&crate::testdata::path().join("killprobe_brutalus")).unwrap()
    }

    #[test]
    fn reads_both_log_formats() {
        let mut rec = Recording::default();
        parse_samples("82;7;1767;0;;\r\n98;7;1603;2;874,751,0,0,92|1046,795,78,100,77;12d;64\r\n98;round;1955\r\n143;9;;\r\n", &mut rec);
        assert_eq!(rec.samples[&7].len(), 2);
        assert_eq!(rec.samples[&7][1].1[1], Bar { x: 1046, y: 795, fill: 0.78, fill_max: 1.0, score: 0.77 });
        assert_eq!(rec.cover[&7], vec![0.64]);
        assert_eq!(rec.samples[&9], vec![(0.143, vec![])]);
        // With each message's base EXP and how long before the row it was first read; job-only
        // reads list nothing.
        parse_exp("1263;8;ThatIsAFK!;Northern Cave Lu;3376;3624299;2370@1.5|2262@0.2\r\n2100;8;ThatIsAFK!;Northern Cave Lu;3377;3624299;\r\n", &mut rec);
        assert_eq!(rec.exp[&8], vec![(1.263 - 1.5, 2370), (1.263 - 0.2, 2262)]);
        // Older recordings: totals per read only.
        parse_exp("5000;4;A;M;10;1000\r\n7000;4;A;M;14;5000\r\n", &mut rec);
        assert_eq!(rec.exp[&4], vec![(5.0, 0), (7.0, 2000), (7.0, 2000)]);
    }

    #[test]
    fn who_shares_exp() {
        crate::skip_without_fixtures!();
        let rec = brutalus();
        let p = share_partners(&rec);
        let of = |name: &str| {
            let id = rec.chars.iter().find(|c| c.1 .0 == name).unwrap().0;
            let mut v = p[id].clone().unwrap();
            v.sort();
            v
        };
        assert_eq!(of("Brutalus_Maximus"), vec!["ThatIsAFK!"]);
        assert_eq!(of("ThatIsAFK!"), vec!["Brutalus_Maximus"]);
        assert!(of("Goldpiggies").is_empty());
        assert!(of("Gregor_Kurzweilmann").is_empty());
        assert!(of("ThatIsNuts!").is_empty());
        assert_eq!(of("Bandito"), vec!["-Bianca-", "I-Loot-Everything", "JustAutoHunt", "Lisel_Hexe"]);
        assert_eq!(of("JustAutoHunt").len(), 4);
        // Hunting apart on one map: clearly not sharing (a quarter of the messages pair up by
        // chance, with the same monsters at full and at shared EXP).
        let lines = |name: &str| rec.exp[rec.chars.iter().find(|c| c.1 .0 == name).unwrap().0].clone();
        let end = 190.0;
        assert_eq!(killshare::shares(&lines("Goldpiggies"), &lines("Gregor_Kurzweilmann"), 0.0, end), Some(false));
        assert_eq!(killshare::shares(&lines("Goldpiggies"), &lines("ThatIsAFK!"), 0.0, end), Some(false));
        assert_eq!(killshare::shares(&lines("Gregor_Kurzweilmann"), &lines("Brutalus_Maximus"), 0.0, end), Some(false));
        assert_eq!(killshare::shares(&lines("Brutalus_Maximus"), &lines("ThatIsAFK!"), 0.0, end), Some(true));
    }

    #[test]
    fn half_the_looks_count_the_same_kills() {
        crate::skip_without_fixtures!();
        // The kill watch's gaps since 1.3.274 (240 ms while bars are around, else 400 ms) against
        // the recording taken at 120 and 300 ms: about half the looks, and on no client more than
        // one kill fewer (at 600 ms ThatIsAFK! lost 2 of 24).
        let rec = brutalus();
        let base = replay(&rec, &BTreeMap::new());
        let half = resample(&rec, 0.24, 0.4, 3.0);
        let looks = |r: &Recording| r.samples.values().map(Vec::len).sum::<usize>();
        assert!(looks(&half) * 10 <= looks(&rec) * 6, "{} of {} looks", looks(&half), looks(&rec));
        let rows = replay(&half, &BTreeMap::new());
        for b in &base {
            let n = rows.iter().find(|r| r.id == b.id).unwrap();
            let (k0, k1) = (b.bars_alive + b.bars_dying, n.bars_alive + n.bars_dying);
            assert!(k1 + 1 >= k0, "{}: {} kills, at half the looks {}", b.name, k0, k1);
        }
    }

    #[test]
    fn counts_of_the_recording() {
        crate::skip_without_fixtures!();
        let rec = brutalus();
        let id = |name: &str| *rec.chars.iter().find(|c| c.1 .0 == name).unwrap().0;
        // The fight zone of Brutalus_Maximus lies under its inventory and equipment windows
        // (measured on its frames, see `mobbars::tests::windows_over_the_fight_zone`).
        let covered = BTreeMap::from([(id("Brutalus_Maximus"), true)]);
        let rows = replay(&rec, &covered);
        let row = |name: &str| rows.iter().find(|r| r.name == name).unwrap().clone();
        let k = row("Brutalus_Maximus");
        // It never saw a filled bar (the window), only ten of its monsters dying beside it; its
        // party of two killed 52 monsters, which never count as its kills.
        assert_eq!((k.bars_alive, k.bars_dying, k.exp_kills), (0, 10, 52));
        assert_eq!((k.source, k.shown), (KillSource::Bars, 10));
        let a = row("ThatIsAFK!");
        assert_eq!((a.source, a.shown, a.exp_kills), (KillSource::Bars, 24, 53));
        // Hunting alone on a map with others: its EXP messages are its kills. The bars agree
        // once monsters first seen dying count (one each of these was missed before).
        let h = row("Goldpiggies");
        assert_eq!((h.source, h.shown), (KillSource::OwnExp, 29));
        assert_eq!(h.bars_alive + h.bars_dying, 29);
        let kh = row("Gregor_Kurzweilmann");
        assert_eq!((kh.source, kh.shown), (KillSource::OwnExp, 23));
        assert_eq!(kh.bars_alive + kh.bars_dying, 22);
    }
}
