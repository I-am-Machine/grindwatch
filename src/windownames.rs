//! Which character each game window showed, kept over a restart of the tracker. Every update
//! restarts it (on 2026-10-16 more than 25 releases came out), and after a restart every name had
//! to be read anew: a character whose character window the player had closed stayed at "Name wird
//! erkannt…" until the window was opened again (two characters of a player all afternoon).
//!
//! The engine keeps, for each window with a confirmed name, the name, the level, the map and the
//! pixels of the EXP strip ([`FILE`] in the data folder, written every few seconds), under the
//! window's handle: it stays while the game window is open, a game started anew gets another. The
//! game process (id and start) is kept too where Windows tells it, but GameGuard hides the game
//! from the tracker (inside it `GetWindowThreadProcessId` gives 0 for every game window, while
//! another program asking gets the process; seen on 2026-10-16), so it is a check only when it is
//! known both times. After a restart a window gets its name back only when everything still fits
//! ([`matches`]): a pause of at most [`MAX_AGE_SECS`], the same map, and both bars of the EXP strip
//! at the same length and filled as far as before or by no more than the pause can have added.
//! Another character logged in meanwhile shows other bars (or another map); then nothing is taken
//! over and the name is read as always.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "fenster-namen.json";
/// Longest pause of the tracker after which names are taken over.
pub const MAX_AGE_SECS: i64 = 180;

/// One window's character when the tracker last saved it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Entry {
    pub hwnd: isize,
    /// The game process: id and start (FILETIME ticks); 0 when Windows did not tell it.
    pub pid: u32,
    pub started: u64,
    pub name: String,
    pub level: u32,
    pub map: String,
    /// The EXP strip: (filled, visible) pixels of the base and the job half.
    pub base_px: (u32, u32),
    pub job_px: (u32, u32),
    /// When it was saved (unix seconds).
    pub saved: i64,
}

/// The entries of `path` not older than `MAX_AGE_SECS` at `now`; none without the file.
pub fn load(path: &Path, now: i64) -> Vec<Entry> {
    let Ok(bytes) = std::fs::read(path) else { return Vec::new() };
    let all: Vec<Entry> = serde_json::from_slice(&bytes).unwrap_or_default();
    all.into_iter().filter(|e| (0..=MAX_AGE_SECS).contains(&(now - e.saved))).collect()
}

/// Writes the entries (through a temporary file, so a crash never leaves half of it).
pub fn save(path: &Path, entries: &[Entry]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.neu");
    std::fs::write(&tmp, serde_json::to_vec(entries).unwrap_or_default())?;
    std::fs::rename(&tmp, path)
}

/// Pixels a bar may have grown in `secs` seconds: 2, and one more for every 15 seconds (a
/// character hunting fast fills a few pixels a minute).
fn growth(secs: i64) -> u32 {
    2 + (secs.max(0) / 15) as u32
}

/// Whether the game process of `e` is still the one of the window: true when either is unknown.
pub fn same_process(e: &Entry, process: Option<(u32, u64)>) -> bool {
    match process {
        Some(p) if e.pid != 0 => p == (e.pid, e.started),
        _ => true,
    }
}

/// Whether the same window shows the character of `e` again `secs` seconds after it was saved:
/// the same game process (where known both times), the same map, and the EXP strip's base and job
/// half each at the same visible length and filled as far as then or by at most `growth(secs)`
/// pixels more.
pub fn matches(e: &Entry, process: Option<(u32, u64)>, map: &str, base_px: (u32, u32), job_px: (u32, u32), secs: i64) -> bool {
    let bar = |now: (u32, u32), then: (u32, u32)| now.1 == then.1 && now.1 > 0 && now.0 >= then.0 && now.0 <= then.0 + growth(secs);
    same_process(e, process) && !e.map.is_empty() && e.map == map && secs <= MAX_AGE_SECS && bar(base_px, e.base_px) && bar(job_px, e.job_px)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Entry {
        Entry { hwnd: 77, pid: 4321, started: 133_000_000_000, name: "Daemn".into(), level: 69, map: "Nordfeld Cave 2F".into(), base_px: (19, 421), job_px: (200, 421), saved: 1_000 }
    }

    /// The same game, map and bars after a restart: the name comes back; another process, another
    /// map, a bar shorter or grown too much, or a pause too long: it does not.
    #[test]
    fn a_name_comes_back_only_when_everything_fits() {
        let e = entry();
        let p = Some((4321, 133_000_000_000));
        let map = "Nordfeld Cave 2F";
        assert!(matches(&e, p, map, (19, 421), (200, 421), 20));
        assert!(matches(&e, p, map, (22, 421), (203, 421), 20), "a little EXP in the pause");
        assert!(matches(&e, p, map, (31, 421), (200, 421), 170), "more in a longer pause");
        for (what, ok) in [
            ("another run of the game", matches(&e, Some((4321, 133_000_000_001)), map, (19, 421), (200, 421), 20)),
            ("another process", matches(&e, Some((999, 133_000_000_000)), map, (19, 421), (200, 421), 20)),
            ("another map", matches(&e, p, "Labyrinth Forest 2F", (19, 421), (200, 421), 20)),
            ("base bar lower (another character, or a level up)", matches(&e, p, map, (18, 421), (200, 421), 20)),
            ("job bar grown too much", matches(&e, p, map, (19, 421), (210, 421), 20)),
            ("another length of the strip", matches(&e, p, map, (19, 300), (200, 300), 20)),
            ("pause too long", matches(&e, p, map, (19, 421), (200, 421), MAX_AGE_SECS + 1)),
            ("no map", matches(&Entry { map: String::new(), ..e.clone() }, p, "", (19, 421), (200, 421), 20)),
        ] {
            assert!(!ok, "{what}");
        }
    }

    /// GameGuard hides the game process from the tracker: a process unknown now or then is no
    /// reason to drop the name, the map and the bars still decide.
    #[test]
    fn an_unknown_process_leaves_the_map_and_the_bars_to_decide() {
        let hidden = Entry { pid: 0, started: 0, ..entry() };
        let map = "Nordfeld Cave 2F";
        assert!(matches(&hidden, None, map, (19, 421), (200, 421), 20), "unknown both times");
        assert!(matches(&hidden, Some((4321, 133_000_000_000)), map, (19, 421), (200, 421), 20), "unknown then");
        assert!(matches(&entry(), None, map, (19, 421), (200, 421), 20), "unknown now");
        assert!(!matches(&hidden, None, "Labyrinth Forest 2F", (19, 421), (200, 421), 20), "another map");
        assert!(!matches(&hidden, None, map, (25, 421), (200, 421), 20), "base bar grown too much");
        assert!(!matches(&hidden, None, map, (19, 421), (199, 421), 20), "job bar lower");
    }

    #[test]
    fn saved_entries_are_loaded_while_fresh() {
        let dir = std::env::temp_dir().join(format!("grindwatch_windownames_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        assert!(load(&path, 1_000).is_empty(), "no file");
        let old = Entry { hwnd: 78, saved: 700, ..entry() };
        save(&path, &[entry(), old]).unwrap();
        assert_eq!(load(&path, 1_100), vec![entry()], "the one of 400 seconds ago is too old");
        assert!(load(&path, 1_000 + MAX_AGE_SECS + 1).is_empty());
        std::fs::write(&path, b"kaputt").unwrap();
        assert!(load(&path, 1_000).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
