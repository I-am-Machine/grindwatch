//! The frame rate of each game client while the tracker runs (`grindwatch::fps`): every minute
//! one line per client in `debug/fps-protokoll.csv`, and one line per gap with what the tracker
//! was doing in it (`perf`'s timeline), to see whether the tracker takes part in the jerks.

use crate::perf;
use grindwatch::config::data_dir;
use grindwatch::fps::{self, FrameTimes, Gap, Meter, Summary, GAP, SEC};
use std::collections::{HashMap, VecDeque};

/// A gap's line waits this long after it ended: by then the other clients' gaps of the same
/// moment are known too.
const SETTLE: i64 = 3 * SEC;
/// The minute's lines wait this long after it ended, for its last pictures.
const MINUTE_LAG: i64 = 2 * SEC;
/// Gap lines per client and minute; the minute's line counts all of them.
const GAP_LINES: u32 = 10;
/// The file starts anew beyond this size; the one before stays as `fps-protokoll.alt.csv`.
const MAX_BYTES: u64 = 20_000_000;

const HEADER: &str = "Datum;Uhrzeit;Art;Charakter;Map;Sichtbar %;Bilder/s;Schlechteste Sekunde;Aussetzer;Längster Aussetzer ms;Gemessen s;Ende nach Grindwatch-Takt ms;Grindwatch an diesem Client;Grindwatch sonst;Andere Clients mit Aussetzer";

/// What the lines say about a client: its character and map.
#[derive(Clone, Debug, Default)]
pub struct Who {
    pub name: Option<String>,
    pub map: Option<String>,
}

struct Pending {
    id: isize,
    gap: Gap,
    who: Who,
    /// How much of the window was to be seen (0..1).
    visible: Option<f32>,
}

pub struct FpsWatch {
    meters: HashMap<isize, Meter>,
    /// Visible share of each window in the running minute: sum and count of the looks.
    shown: HashMap<isize, (f32, u32)>,
    pending: Vec<Pending>,
    /// Gap lines written per client in the running minute.
    written: HashMap<isize, u32>,
    /// Every client's gaps of the last half minute: which happened at the same time.
    gaps: VecDeque<(isize, Gap, Option<String>)>,
    /// End of the running minute (clock of `grindwatch::fps`), on the wall clock's minute.
    minute_end: i64,
}

impl FpsWatch {
    pub fn new() -> Self {
        use chrono::Timelike;
        let now = chrono::Local::now();
        let into = now.second() as i64 * SEC + (now.nanosecond() % 1_000_000_000) as i64 / 100;
        Self {
            meters: HashMap::new(),
            shown: HashMap::new(),
            pending: Vec::new(),
            written: HashMap::new(),
            gaps: VecDeque::new(),
            minute_end: fps::clock() - into + 60 * SEC,
        }
    }

    /// Takes the pictures since the last tick (`shares`: how much of each window is to be
    /// seen) and writes the lines that are due.
    pub fn tick(&mut self, batches: Vec<FrameTimes>, shares: &[(isize, f32)], who: impl Fn(isize) -> Who) {
        let now = fps::clock();
        let mut lines = String::new();
        self.meters.retain(|id, _| batches.iter().any(|b| b.hwnd == *id));
        self.shown.retain(|id, _| batches.iter().any(|b| b.hwnd == *id));
        let share = |id: isize| shares.iter().find(|(h, _)| *h == id).map(|(_, s)| *s);
        for b in &batches {
            let m = self.meters.entry(b.hwnd).or_default();
            if b.fresh {
                m.pause();
            }
            let new = m.add(&b.times, GAP);
            if b.minimized {
                m.pause();
            } else if let Some(s) = share(b.hwnd) {
                let e = self.shown.entry(b.hwnd).or_default();
                *e = (e.0 + s, e.1 + 1);
            }
            if new.is_empty() {
                continue;
            }
            let w = who(b.hwnd);
            for gap in new {
                self.gaps.push_back((b.hwnd, gap, w.name.clone()));
                self.pending.push(Pending { id: b.hwnd, gap, who: w.clone(), visible: share(b.hwnd) });
            }
        }
        while self.gaps.front().is_some_and(|(_, g, _)| g.end < now - 30 * SEC) {
            self.gaps.pop_front();
        }
        let (due, wait): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut self.pending).into_iter().partition(|p| p.gap.end <= now - SETTLE);
        self.pending = wait;
        for p in due {
            let n = self.written.entry(p.id).or_default();
            *n += 1;
            if *n <= GAP_LINES {
                lines.push_str(&self.gap_line(&p, now));
            }
        }
        while now >= self.minute_end + MINUTE_LAG {
            let until = self.minute_end;
            let mut ids: Vec<isize> = self.meters.keys().copied().collect();
            ids.sort();
            for id in ids {
                let shown = self.shown.remove(&id).filter(|s| s.1 > 0).map(|(sum, n)| sum / n as f32);
                let Some(s) = self.meters.get_mut(&id).and_then(|m| m.summary(until)) else { continue };
                lines.push_str(&minute_line(&who(id), id, wall(until - 60 * SEC, now), shown, &s));
            }
            self.minute_end += 60 * SEC;
            self.written.clear();
        }
        if !lines.is_empty() {
            write(&lines);
        }
    }

    fn gap_line(&self, p: &Pending, now: i64) -> String {
        let work = perf::work_during(p.gap.start, p.gap.end);
        let own = fps::work_text(work.iter().filter(|(w, _)| w.client == p.id).map(|(w, d)| (perf::name(w.stage), *d)));
        let other = fps::work_text(work.iter().filter(|(w, _)| w.client != p.id).map(|(w, d)| (perf::name(w.stage), *d)));
        let mut others: Vec<String> = Vec::new();
        for (id, g, name) in &self.gaps {
            let n = name.clone().unwrap_or_else(|| client_label(*id));
            if *id != p.id && g.start < p.gap.end && p.gap.start < g.end && !others.contains(&n) {
                others.push(n);
            }
        }
        let at = wall(p.gap.start, now);
        format!(
            "{},{:03};Aussetzer;{};{};{};;;1;{};;{};{};{};{}\r\n",
            at.format("%d.%m.%Y;%H:%M:%S"),
            at.timestamp_subsec_millis(),
            char_label(&p.who, p.id),
            cell(p.who.map.as_deref().unwrap_or("")),
            pct(p.visible),
            p.gap.len() / (SEC / 1000),
            perf::since_tick(p.gap.end).map_or(String::new(), |d| (d / (SEC / 1000)).to_string()),
            cell(&own),
            cell(&other),
            cell(&others.join(", ")),
        )
    }
}

/// The wall clock time of a moment on the clock of the frame times.
fn wall(t: i64, now: i64) -> chrono::DateTime<chrono::Local> {
    chrono::Local::now() - chrono::Duration::microseconds((now - t) / 10)
}

fn client_label(id: isize) -> String {
    format!("Client {:x}", id)
}

fn char_label(who: &Who, id: isize) -> String {
    cell(&who.name.clone().unwrap_or_else(|| client_label(id)))
}

fn cell(s: &str) -> String {
    s.replace(';', ",")
}

fn dec(v: f64, places: usize) -> String {
    format!("{:.*}", places, v).replace('.', ",")
}

fn pct(share: Option<f32>) -> String {
    share.map_or(String::new(), |s| format!("{:.0}", s * 100.0))
}

fn minute_line(who: &Who, id: isize, at: chrono::DateTime<chrono::Local>, shown: Option<f32>, s: &Summary) -> String {
    format!(
        "{};Minute;{};{};{};{};{};{};{};{};;;;\r\n",
        at.format("%d.%m.%Y;%H:%M"),
        char_label(who, id),
        cell(who.map.as_deref().unwrap_or("")),
        pct(shown),
        s.fps().map_or(String::new(), |f| dec(f, 1)),
        s.worst.map_or(String::new(), |w| w.to_string()),
        s.gaps,
        if s.gaps > 0 { (s.longest / (SEC / 1000)).to_string() } else { String::new() },
        dec(s.watched, 0),
    )
}

fn write(lines: &str) {
    let path = data_dir().join("debug").join("fps-protokoll.csv");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&path, path.with_extension("alt.csv"));
    }
    let _ = grindwatch::csvlog::append(&path, &format!("{HEADER}\r\n"), lines);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minute_line_has_a_cell_for_every_column() {
        let s = Summary { frames: 3000, watched: 60.0, worst: Some(31), gaps: 2, longest: 820 * (SEC / 1000) };
        let who = Who { name: Some("Khabib".into()), map: Some("prt_fild08".into()) };
        let at = chrono::Local::now();
        let line = minute_line(&who, 0x1a, at, Some(0.426), &s);
        let cells: Vec<&str> = line.trim_end().split(';').collect();
        assert_eq!(cells.len(), HEADER.split(';').count(), "{line}");
        assert_eq!(&cells[2..11], &["Minute", "Khabib", "prt_fild08", "43", "50,0", "31", "2", "820", "60"]);
        // Without a name the window stands in; nothing seen of the window, no share.
        let line = minute_line(&Who::default(), 0x1a, at, None, &Summary { gaps: 0, longest: 0, ..s });
        let cells: Vec<&str> = line.trim_end().split(';').collect();
        assert_eq!(&cells[3..10], &["Client 1a", "", "", "50,0", "31", "0", ""]);
    }
}
