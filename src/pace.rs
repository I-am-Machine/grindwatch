//! The pace a character hunts at on a map, from the quarter-hour pieces of its earlier hunts
//! (`mapshare::Collector` closes one every 15 minutes): what "Level-Up in" leans on while the
//! session is still short, and how much the pace varies from one quarter hour to the next, for
//! the range it shows.
//!
//! A piece holds the base EXP of the time the battle log delivered lines (scaled by the bar like
//! EXP/h) and that time in wall seconds while hunting, short pauses included, as they are in the
//! hours a forecast looks ahead. The pieces of the character's current level come first; with
//! less than `SAME_LEVEL_SECS` of them, the other levels on the map count too (a monster gives
//! the same EXP whatever the level, so the pace changes little from one level to the next).
//! Kept per character and map in `tempo-verlauf.json`; on the PC with the market server the
//! pieces it already holds of this installation are taken over once per character, elsewhere the
//! totals of `maps-privat.json` stand in until pieces come.

use crate::mapshare::{OwnTotals, Piece};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Pieces kept per character and map: 120 hours.
pub const KEEP: usize = 480;
/// A piece with less EXP time than this says little and is not kept.
pub const MIN_PIECE_SECS: f64 = 300.0;
/// Hunting time at the current level from which only its pieces count.
pub const SAME_LEVEL_SECS: f64 = 2.0 * 3600.0;
/// Hunting time the history needs before it counts at all.
pub const MIN_SECS: f64 = 900.0;
/// The history weighs at most like this much hunting time of the session (see `blend`).
pub const PRIOR_SECS: f64 = 3600.0;
/// Pieces of a quarter hour, give or take: the ones the spread is taken from; and how many of
/// them it needs.
pub const QUARTER: f64 = 900.0;
pub const SPREAD_MIN: usize = 8;

/// One piece: level, end (unix seconds), EXP time and base EXP.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Quarter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
    pub to: i64,
    pub secs: f64,
    pub exp: f64,
}

impl Quarter {
    fn rate(&self) -> f64 {
        self.exp / self.secs * 3600.0
    }

    /// A quarter hour of hunting (not the totals that stand in for pieces).
    fn whole(&self) -> bool {
        (0.66 * QUARTER..=1.5 * QUARTER).contains(&self.secs)
    }
}

/// The pace of earlier hunts of a character on a map.
#[derive(Clone, Debug, PartialEq)]
pub struct Prior {
    /// Base EXP per hour, and the hunting seconds and pieces behind it.
    pub rate: f64,
    pub secs: f64,
    pub pieces: usize,
    /// Only pieces of this level count (enough of them), else all levels on the map.
    pub level: Option<u32>,
    /// EXP per hour of each whole quarter hour among them, oldest first.
    quarters: Vec<f64>,
}

fn quantile(v: &mut [f64], q: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    let i = q * (v.len() - 1) as f64;
    let (a, b) = (i.floor() as usize, i.ceil() as usize);
    v[a] + (v[b] - v[a]) * (i - a as f64)
}

impl Prior {
    /// How far the pace over the next `horizon` seconds may lie from the usual one, as factors
    /// (low, high): the 10th and 90th percentile of the means of as many consecutive quarter
    /// hours as the horizon holds, against the mean of all. With too few of them for that many,
    /// the means of fewer, shrunk by the square root of the ratio (quarters vary less together
    /// than alone). `None` with fewer than `SPREAD_MIN` quarter hours.
    pub fn spread(&self, horizon: f64) -> Option<(f64, f64)> {
        let q = &self.quarters;
        if q.len() < SPREAD_MIN {
            return None;
        }
        let mean = q.iter().sum::<f64>() / q.len() as f64;
        if mean <= 0.0 {
            return None;
        }
        let want = ((horizon / QUARTER).round() as usize).max(1);
        let k = want.min(q.len() + 1 - SPREAD_MIN);
        let mut means: Vec<f64> = q.windows(k).map(|w| w.iter().sum::<f64>() / k as f64).collect();
        let (lo, hi) = (quantile(&mut means, 0.1) / mean, quantile(&mut means, 0.9) / mean);
        let shrink = (k as f64 / want as f64).sqrt();
        Some((1.0 - (1.0 - lo) * shrink, 1.0 + (hi - 1.0) * shrink))
    }
}

/// The pace for "Level-Up in": the session's own (`session`: EXP per hour and the hunting
/// seconds behind it) and the history's, each weighed by its time, the history by
/// `PRIOR_SECS` at most: while the session is short its pace is mostly the history's, after an
/// hour half, after three a quarter. Returns the rate and the history's share in it.
pub fn blend(session: Option<(f64, f64)>, prior: Option<&Prior>) -> Option<(f64, f64)> {
    let h = prior.map(|p| (p.rate, p.secs.min(PRIOR_SECS)));
    match (session.filter(|s| s.0 > 0.0 && s.1 > 0.0), h.filter(|h| h.0 > 0.0)) {
        (Some((r, w)), Some((rh, wh))) => Some(((r * w + rh * wh) / (w + wh), wh / (w + wh))),
        (Some((r, _)), None) => Some((r, 0.0)),
        (None, Some((rh, _))) => Some((rh, 1.0)),
        (None, None) => None,
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct PaceLog {
    /// Character -> map -> pieces, oldest first.
    pub chars: BTreeMap<String, BTreeMap<String, Vec<Quarter>>>,
    /// Characters whose earlier pieces were looked for once (market database, own totals).
    #[serde(default)]
    pub seeded: BTreeSet<String>,
    #[serde(skip)]
    pub dirty: bool,
}

impl PaceLog {
    pub fn load(path: &Path) -> Self {
        crate::config::load_json_or_keep(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::config::save_json(path, self)
    }

    fn push(&mut self, char: &str, map: &str, q: Quarter) {
        let v = self.chars.entry(char.to_string()).or_default().entry(map.to_string()).or_default();
        if v.iter().any(|o| o.to == q.to && o.secs == q.secs) {
            return;
        }
        let at = v.partition_point(|o| o.to <= q.to);
        v.insert(at, q);
        if v.len() > KEEP {
            let n = v.len() - KEEP;
            v.drain(..n);
        }
        self.dirty = true;
    }

    /// A piece closed on this PC.
    pub fn add(&mut self, char: &str, p: &Piece) {
        if p.exp_secs >= MIN_PIECE_SECS && p.base_exp.is_finite() && p.base_exp >= 0.0 && !p.map.is_empty() {
            self.push(char, &p.map, Quarter { level: p.level, to: p.to, secs: p.exp_secs, exp: p.base_exp });
        }
    }

    /// Once per character: its earlier pieces (`pieces`, map -> pieces, from the market
    /// database) or, without them, its totals per map from `maps-privat.json`, each as one piece
    /// that stands for the pace until real pieces are there.
    pub fn seed(&mut self, char: &str, pieces: Option<BTreeMap<String, Vec<Quarter>>>, totals: &[(&str, &OwnTotals)]) {
        if !self.seeded.insert(char.to_string()) {
            return;
        }
        self.dirty = true;
        match pieces.filter(|p| !p.is_empty()) {
            Some(maps) => {
                for (map, qs) in maps {
                    for q in qs.into_iter().filter(|q| q.secs >= MIN_PIECE_SECS) {
                        self.push(char, &map, q);
                    }
                }
            }
            None => {
                for (map, t) in totals {
                    let has = self.chars.get(char).is_some_and(|m| m.contains_key(*map));
                    if !has && t.exp_secs >= MIN_SECS && t.base_exp > 0.0 {
                        self.push(char, map, Quarter { level: t.level, to: t.last, secs: t.exp_secs, exp: t.base_exp });
                    }
                }
            }
        }
    }

    /// The character's pace on the map at `level`, once there is `MIN_SECS` of it.
    pub fn prior(&self, char: &str, map: &str, level: u32) -> Option<Prior> {
        let all = self.chars.get(char)?.get(map)?;
        let same: Vec<&Quarter> = all.iter().filter(|q| q.level == Some(level)).collect();
        let (used, level) = if same.iter().map(|q| q.secs).sum::<f64>() >= SAME_LEVEL_SECS { (same, Some(level)) } else { (all.iter().collect(), None) };
        let secs: f64 = used.iter().map(|q| q.secs).sum();
        let exp: f64 = used.iter().map(|q| q.exp).sum();
        (secs >= MIN_SECS && exp > 0.0).then(|| Prior {
            rate: exp / secs * 3600.0,
            secs,
            pieces: used.len(),
            level,
            quarters: used.iter().filter(|q| q.whole()).map(|q| q.rate()).collect(),
        })
    }

    /// Takes out the pieces with EXP the server would not take (`mapshare::exp_implausible`) and
    /// returns them with character and map, so the own map values can give their EXP back. Until
    /// 16.10.2026 two windows under one name could add up to such a piece (see
    /// `mapshare::Collector`).
    pub fn drop_implausible(&mut self) -> Vec<(String, String, Quarter)> {
        let mut out = Vec::new();
        for (char, maps) in &mut self.chars {
            for (map, qs) in maps.iter_mut() {
                qs.retain(|q| {
                    let bad = crate::mapshare::exp_implausible(q.exp, q.secs);
                    if bad {
                        out.push((char.clone(), map.clone(), *q));
                    }
                    !bad
                });
            }
        }
        self.dirty |= !out.is_empty();
        out
    }

    pub fn reset_all(&mut self) {
        self.chars.clear();
        self.dirty = true;
    }
}

/// The pieces of one character of this installation in the market database (`markt.sqlite`, on
/// the PC that runs the market server), per map.
pub fn pieces_in_db(db: &Path, install: &str, char_key: &str) -> Option<BTreeMap<String, Vec<Quarter>>> {
    if !db.exists() || install.is_empty() {
        return None;
    }
    let c = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    let mut st = c.prepare("SELECT map, level, to_at, exp_secs, base_exp FROM hunts WHERE install = ?1 AND char_key = ?2 ORDER BY to_at").ok()?;
    let rows = st
        .query_map(rusqlite::params![install, char_key], |r| {
            Ok((r.get::<_, String>(0)?, Quarter { level: r.get::<_, Option<i64>>(1)?.map(|l| l as u32), to: r.get(2)?, secs: r.get(3)?, exp: r.get(4)? }))
        })
        .ok()?;
    let mut out: BTreeMap<String, Vec<Quarter>> = BTreeMap::new();
    for (map, q) in rows.flatten() {
        out.entry(map).or_default().push(q);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Khabib's quarter hours on Nordfeld Cave 2F at level 67 (15.10.2026, `hunts`, M EXP/h).
    const KHABIB: [f64; 24] = [6.0, 5.4, 5.8, 4.4, 5.6, 6.8, 7.1, 6.6, 5.8, 6.9, 6.4, 6.1, 6.8, 5.8, 6.3, 6.6, 6.7, 6.6, 6.7, 6.9, 6.3, 6.5, 6.9, 8.5];

    fn khabib() -> PaceLog {
        let mut log = PaceLog::default();
        for (i, r) in KHABIB.iter().enumerate() {
            let p = Piece { map: "Nordfeld Cave 2F".into(), level: Some(67), to: 1_792_000_000 + 900 * i as i64, exp_secs: 900.0, base_exp: r * 1e6 / 4.0, ..Default::default() };
            log.add("Khabib", &p);
        }
        log
    }

    #[test]
    fn the_history_stands_in_while_the_session_is_short() {
        let log = khabib();
        let p = log.prior("Khabib", "Nordfeld Cave 2F", 67).unwrap();
        assert_eq!((p.pieces, p.level), (24, Some(67)));
        assert!((p.rate / 1e6 - 6.396).abs() < 0.001, "{}", p.rate);
        // A fast first quarter hour after a restart (8.5 M/h): the forecast's pace is mostly the
        // history's; after three hours of the session mostly the session's.
        let (r, share) = blend(Some((8.5e6, 900.0)), Some(&p)).unwrap();
        assert!((r / 1e6 - 6.817).abs() < 0.001 && (share - 0.8).abs() < 1e-9, "{r} {share}");
        let (r, share) = blend(Some((8.5e6, 3.0 * 3600.0)), Some(&p)).unwrap();
        assert!((r / 1e6 - 7.974).abs() < 0.001 && (share - 0.25).abs() < 1e-9, "{r} {share}");
        assert_eq!(blend(None, Some(&p)).unwrap(), (p.rate, 1.0));
        assert_eq!(blend(Some((8.5e6, 900.0)), None).unwrap(), (8.5e6, 0.0));
        // At the next level: too few pieces of it, so all levels on the map count.
        let mut more = log.clone();
        more.add("Khabib", &Piece { map: "Nordfeld Cave 2F".into(), level: Some(68), to: 1_793_000_000, exp_secs: 900.0, base_exp: 2e6, ..Default::default() });
        let p68 = more.prior("Khabib", "Nordfeld Cave 2F", 68).unwrap();
        assert_eq!((p68.pieces, p68.level), (25, None));
        // Nothing on another map, nor for another character.
        assert_eq!(log.prior("Khabib", "Northern Cave Luanda", 67), None);
        assert_eq!(log.prior("Sinx", "Nordfeld Cave 2F", 67), None);
    }

    #[test]
    fn the_range_narrows_with_the_horizon() {
        let p = khabib().prior("Khabib", "Nordfeld Cave 2F", 67).unwrap();
        // A quarter hour ahead the pace varies by about a seventh either way.
        let (lo1, hi1) = p.spread(900.0).unwrap();
        assert!(lo1 > 0.75 && lo1 < 0.95 && hi1 > 1.04 && hi1 < 1.25, "{lo1} {hi1}");
        // Two hours ahead (eight quarter hours) much less.
        let (lo8, hi8) = p.spread(7200.0).unwrap();
        assert!(lo8 > lo1 && hi8 < hi1 && hi8 - lo8 < 0.6 * (hi1 - lo1), "{lo8} {hi8}");
        // Twenty hours ahead: more quarter hours than there are windows, the spread shrinks on.
        let (lo80, hi80) = p.spread(72_000.0).unwrap();
        assert!(hi80 - lo80 < hi8 - lo8, "{lo80} {hi80}");
        // Too few quarter hours: no spread.
        let mut few = PaceLog::default();
        for i in 0..5 {
            few.add("A", &Piece { map: "M".into(), level: Some(60), to: i * 900, exp_secs: 900.0, base_exp: 1e6, ..Default::default() });
        }
        assert_eq!(few.prior("A", "M", 60).unwrap().spread(900.0), None);
    }

    /// OnlyAutoHunt's quarter hours on Nordfeld Cave 2F at level 63 (16.10.2026, 03:18 to 07:48,
    /// `tempo-verlauf.json`, EXP), and the one of 08:03 two windows under its name made.
    const ONLY: [f64; 19] = [
        1632259.0, 1758167.0, 1587126.0, 1803231.0, 1549865.0, 1613298.0, 1537584.0, 1557200.0, 1506040.0, 1922608.0, 2050901.0, 1833487.0, 1619353.0, 1614011.0, 1656634.0, 2050818.0, 1988520.0,
        1994919.0, 1839594.0,
    ];
    const ONLY_BAD: (f64, f64) = (880.6047788999967, 4395408749.76447);

    #[test]
    fn a_quarter_hour_the_server_would_not_take_goes() {
        let piece = |i: usize, secs: f64, exp: f64| Piece { map: "Nordfeld Cave 2F".into(), level: Some(63), to: 1_792_116_000 + 900 * i as i64, exp_secs: secs, base_exp: exp, ..Default::default() };
        let mut log = PaceLog::default();
        let mut own = crate::mapshare::OwnMaps::default();
        for (i, e) in ONLY.iter().enumerate() {
            log.add("OnlyAutoHunt", &piece(i, 901.0, *e));
            own.add("OnlyAutoHunt", &piece(i, 901.0, *e));
        }
        let bad = piece(ONLY.len(), ONLY_BAD.0, ONLY_BAD.1);
        log.add("OnlyAutoHunt", &bad);
        own.add("OnlyAutoHunt", &bad);
        // With it these 20 quarter hours make 886 M EXP/h (the 61 of level 63 in the file made
        // 314 M EXP/h: "Level-Up in 17 min" for 88 M EXP left).
        let before = log.prior("OnlyAutoHunt", "Nordfeld Cave 2F", 63).unwrap();
        assert!(before.rate > 8e8, "{}", before.rate);
        let dropped = log.drop_implausible();
        assert_eq!(dropped.len(), 1);
        assert_eq!((dropped[0].0.as_str(), dropped[0].1.as_str(), dropped[0].2.exp), ("OnlyAutoHunt", "Nordfeld Cave 2F", ONLY_BAD.1));
        assert!(log.dirty && log.drop_implausible().is_empty());
        for (char, map, q) in &dropped {
            own.take_back(char, map, q.secs, q.exp);
        }
        let after = log.prior("OnlyAutoHunt", "Nordfeld Cave 2F", 63).unwrap();
        let mean = ONLY.iter().sum::<f64>() / (ONLY.len() as f64 * 901.0) * 3600.0;
        assert!((after.rate - mean).abs() < 1.0 && (after.rate / 1e6 - 7.0).abs() < 0.1, "{}", after.rate);
        assert_eq!(after.pieces, ONLY.len());
        assert!((own.rates("Nordfeld Cave 2F").0.unwrap() - mean).abs() < 1.0);
        // 46.1 % of level 63 left (190,464,100 EXP), two hours of the session at 5.4 M EXP/h:
        // about 15 hours, not 17 minutes.
        let left = 0.461 * 190_464_100.0;
        let (rate, _) = blend(Some((5.4e6, 2.0 * 3600.0)), Some(&after)).unwrap();
        assert!(left / rate > 12.0 && left / rate < 16.0, "{} h", left / rate);
    }

    #[test]
    fn earlier_hunts_are_taken_over_once() {
        let mut log = PaceLog::default();
        let totals = OwnTotals { exp_secs: 36_000.0, base_exp: 7.0e7, level: Some(66), last: 1_792_000_000, ..Default::default() };
        // No market database here: the totals stand in, once.
        log.seed("Fiese", None, &[("Northern Cave Luanda", &totals)]);
        log.seed("Fiese", None, &[("Northern Cave Luanda", &totals)]);
        let p = log.prior("Fiese", "Northern Cave Luanda", 66).unwrap();
        assert_eq!(p.pieces, 1);
        assert!((p.rate - 7.0e6).abs() < 1e-3 && p.spread(900.0).is_none());
        // With the database's pieces those come instead.
        let mut maps = BTreeMap::new();
        maps.insert("Nordfeld Cave 2F".to_string(), vec![Quarter { level: Some(67), to: 5, secs: 900.0, exp: 1.5e6 }, Quarter { level: Some(67), to: 6, secs: 100.0, exp: 1e5 }]);
        log.seed("Khabib", Some(maps), &[("Nordfeld Cave 2F", &totals)]);
        assert_eq!(log.chars["Khabib"]["Nordfeld Cave 2F"].len(), 1, "zu kurze Stücke nicht");
        // Kept across a restart; the same piece twice is one.
        let dir = std::env::temp_dir().join(format!("grindwatch_tempo_{}", std::process::id()));
        let path = dir.join("tempo-verlauf.json");
        log.save(&path).unwrap();
        let mut again = PaceLog::load(&path);
        assert_eq!(again.chars, log.chars);
        assert!(again.seeded.contains("Khabib"));
        again.add("Khabib", &Piece { map: "Nordfeld Cave 2F".into(), level: Some(67), to: 5, exp_secs: 900.0, base_exp: 1.5e6, ..Default::default() });
        assert_eq!(again.chars["Khabib"]["Nordfeld Cave 2F"].len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_market_database_gives_the_pieces_of_this_installation() {
        let dir = std::env::temp_dir().join(format!("grindwatch_tempo_db_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("markt.sqlite");
        let _ = std::fs::remove_file(&db);
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE hunts (id INTEGER PRIMARY KEY, install TEXT, char_key TEXT, map TEXT, level INTEGER, to_at INTEGER, exp_secs REAL, base_exp REAL);
             INSERT INTO hunts (install, char_key, map, level, to_at, exp_secs, base_exp) VALUES
               ('mine', 'k1', 'Nordfeld Cave 2F', 67, 20, 900.0, 1600000.0),
               ('mine', 'k1', 'Nordfeld Cave 2F', 67, 10, 900.0, 1500000.0),
               ('mine', 'k2', 'Nordfeld Cave 2F', 63, 10, 900.0, 2000000.0),
               ('other', 'k1', 'Nordfeld Cave 2F', 67, 30, 900.0, 9000000.0);",
        )
        .unwrap();
        drop(c);
        let got = pieces_in_db(&db, "mine", "k1").unwrap();
        assert_eq!(got.len(), 1);
        let qs = &got["Nordfeld Cave 2F"];
        assert_eq!(qs.iter().map(|q| q.to).collect::<Vec<_>>(), vec![10, 20]);
        assert_eq!(qs[1], Quarter { level: Some(67), to: 20, secs: 900.0, exp: 1_600_000.0 });
        assert!(pieces_in_db(&dir.join("fehlt.sqlite"), "mine", "k1").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
