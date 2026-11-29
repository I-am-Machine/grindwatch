//! Where a mini boss was left alive: one mark per map and mini boss, from the moment one of the
//! characters gets away from it (a Fly Wing or another teleport, a warp to another map, its death)
//! until a character of this tracker meets it again. The user (28.11.2026): "kann man die
//! minibosse wenn man von denen weg wingt die auf der minikarte markieren?", then "bis man die
//! dann wieder gesehen hat soll eine markierung da bleiben".
//!
//! Where it was: the character's coordinates under the minimap (`minimap::position`) at its last
//! line with the mini boss in the battle log (see `miniboss`). A mini boss fights from close by,
//! so it stood within a few cells of there. Got away: within [`LEAVE`] seconds of that line the
//! character's coordinates jump farther than it can walk ([`JUMP`] cells or more, faster than
//! [`WALK`] cells a second), its map changes or it dies. No mark when it picked something up
//! after its last line with the mini boss (the drop of a mini boss it killed), nor when its last
//! line was longer ago (it was killed or the character walked off). Lines read within [`LATE`]
//! seconds after it got away are from before (the battle log is read a moment after it shows a
//! line): they neither take the mark away nor start a fight.
//!
//! The tracker draws nothing into the game. The mark comes with the game's own command
//! `/navi <map> x/y` (`mapnames::navi_command`): pasted into the chat line, the game's navigation
//! shows the way there.

use crate::hits::Hit;
use crate::miniboss::miniboss_named;
use crate::{tr, trf};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// A fight ends this many seconds after the last line between the character and the mini boss:
/// a getaway later than that is no getaway from it.
pub const LEAVE: f64 = 15.0;
/// A jump of the coordinates by this many cells (the larger of the two axes) or more...
pub const JUMP: u16 = 20;
/// ...faster than this many cells a second is a teleport: walking takes 0.15 s a cell, with a
/// speed potion or a mount about 0.1 s.
pub const WALK: f64 = 11.0;
/// Lines read this many seconds after a getaway were shown before it.
pub const LATE: f64 = 4.0;
/// At most this many marks are kept, the newest.
const KEEP: usize = 40;

/// How a character got away from a mini boss.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Away {
    /// Its coordinates jumped: a Fly Wing, the Teleport skill, the autohunt's teleport.
    Teleport,
    /// Another map: a Butterfly Wing, a warp, a portal.
    Map,
    /// It died there.
    Died,
}

impl Away {
    /// What the tracker shows for it.
    pub fn word(self) -> &'static str {
        match self {
            Away::Teleport => tr!("weggeflogen"),
            Away::Map => tr!("Map verlassen"),
            Away::Died => tr!("gestorben"),
        }
    }
}

/// A mini boss left alive at a place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub boss: String,
    /// Its map, as the tracker shows the map's name.
    pub map: String,
    /// The cell where the character stood at its last line with it.
    pub x: u16,
    pub y: u16,
    /// The character that got away from it.
    pub char: String,
    pub away: Away,
    /// When (Unix seconds).
    pub at: i64,
}

impl Mark {
    /// The game's command that guides a character there, where the game's navigation knows the
    /// map and its name stands for this map alone. "Clock Tower 1F" is the classic c_tower1 and
    /// Ragnarok Zero's own tow_d01_a to _z alike, and /navi knows only the first: the first mark,
    /// Sieglouse on 29.11.2026, would have been sent to the wrong map. Channel copies count as
    /// their map ("alde_d01_a" is "alde_dun01").
    pub fn navi(&self) -> Option<String> {
        let full = crate::mapnames::full_name(&self.map)?;
        if crate::mapnames::split_field(&full).1.is_none() {
            let key = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
            let name = key(crate::mapnames::base(&full));
            let mut maps: Vec<String> = crate::mapnames::codes().filter(|(_, n)| key(n) == name).map(|(c, _)| original(c)).collect();
            maps.sort();
            maps.dedup();
            if maps.len() > 1 {
                return None;
            }
        }
        crate::mapnames::navi_command(&self.map, self.x, self.y)
    }

    /// How long ago, at Unix time `now`: "12 min".
    pub fn ago(&self, now: i64) -> String {
        crate::notify::duration_words((now - self.at).max(0) as f64)
    }

    /// The line for the tracker's log.
    pub fn log_line(&self) -> String {
        format!("Miniboss {} markiert: {} bei {}, {} ({})", self.boss, self.map, self.x, self.y, self.away.word())
    }
}

/// What a tick changed.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The character got away from a mini boss: marked where it was.
    Marked(Mark),
    /// A character met a marked mini boss again: its mark is gone.
    Met(Mark),
}

/// What the engine read of one character in a tick.
pub struct Tick<'a> {
    pub char: &'a str,
    /// Its map, while it is certain.
    pub map: Option<&'a str>,
    /// Its coordinates, read in this tick (only while it fights a mini boss, see
    /// [`Marks::wants_position`]).
    pub pos: Option<(u16, u16)>,
    /// It is dead (HP 0).
    pub dead: bool,
    /// It picked something up.
    pub picked_up: bool,
    /// The battle log's new lines about damage.
    pub hits: &'a [Hit],
}

/// A character's fight with a mini boss.
#[derive(Clone, Debug)]
struct Fight {
    boss: &'static str,
    map: String,
    spot: Option<(u16, u16)>,
    /// The last line between the two (engine seconds).
    last: f64,
    /// It picked something up after that line.
    looted: bool,
}

/// What is kept per character.
#[derive(Clone, Debug, Default)]
struct Trail {
    /// Its coordinates as last read, and when.
    pos: Option<((u16, u16), f64)>,
    fight: Option<Fight>,
    /// When it last got away from a mini boss.
    left: Option<f64>,
}

/// The marks, and the fights they come from.
#[derive(Default)]
pub struct Marks {
    /// Newest last.
    pub marks: Vec<Mark>,
    chars: HashMap<String, Trail>,
    loaded: bool,
}

/// `miniboss-markierungen.json` in the data folder: the marks over a restart.
pub fn path() -> PathBuf {
    crate::config::data_dir().join("miniboss-markierungen.json")
}

/// The marks of this tracker, read from [`path`] on first use: one for all clients, read by the
/// engine and the window alike.
pub fn book() -> MutexGuard<'static, Marks> {
    static B: OnceLock<Mutex<Marks>> = OnceLock::new();
    let mut b = B.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if !b.loaded {
        b.loaded = true;
        if !cfg!(test) {
            b.marks = crate::config::load_json_or_keep(&path());
        }
    }
    b
}

/// The map a channel copy belongs to: "alde_d01_a" → "alde_dun01", "moc_f13_b" → "moc_fild13";
/// any other code as it is.
fn original(code: &str) -> String {
    let b = code.as_bytes();
    let n = b.len();
    if n >= 7 && b[n - 2] == b'_' && b[n - 1].is_ascii_lowercase() && b[n - 3].is_ascii_digit() && b[n - 4].is_ascii_digit() && b[n - 6] == b'_' && matches!(b[n - 5], b'd' | b'f') {
        let kind = if b[n - 5] == b'd' { "dun" } else { "fild" };
        return format!("{}_{}{}", &code[..n - 6], kind, &code[n - 4..n - 2]);
    }
    code.to_string()
}

/// Cells between two places (the larger of the two axes: the game walks diagonally as fast).
fn cells(a: (u16, u16), b: (u16, u16)) -> u16 {
    a.0.abs_diff(b.0).max(a.1.abs_diff(b.1))
}

impl Marks {
    /// Whether the engine should read the character's coordinates in this tick: it fights a mini
    /// boss, or one of its new lines names one.
    pub fn wants_position(&self, char: &str, now: f64, hits: &[Hit]) -> bool {
        hits.iter().any(|h| miniboss_named(&h.monster).is_some()) || self.chars.get(char).and_then(|t| t.fight.as_ref()).is_some_and(|f| now - f.last <= LEAVE)
    }

    /// The marks on the map `map`, newest first.
    pub fn on_map<'a>(&'a self, map: &'a str) -> impl Iterator<Item = &'a Mark> + 'a {
        self.marks.iter().rev().filter(move |m| crate::mapnames::same_map(&m.map, map))
    }

    /// Takes the mark of `boss` on `map` away (the player's click).
    pub fn remove(&mut self, boss: &str, map: &str) {
        let before = self.marks.len();
        self.marks.retain(|m| !(m.boss == boss && m.map == map));
        if self.marks.len() != before {
            self.save();
        }
    }

    /// One tick of a character (`now` engine seconds, `unix` the same moment as Unix time): what
    /// changed.
    pub fn tick(&mut self, t: &Tick, now: f64, unix: i64) -> Vec<Change> {
        let mut out = Vec::new();
        let trail = self.chars.entry(t.char.to_string()).or_default();
        let jumped = match (trail.pos, t.pos) {
            (Some((p, at)), Some(q)) => {
                let d = cells(p, q);
                d >= JUMP && f64::from(d) > WALK * (now - at)
            }
            _ => false,
        };
        // The spot before this tick's read: where it stood with the mini boss.
        let before = trail.pos.filter(|p| now - p.1 <= 3.0).map(|p| p.0);
        if let Some(q) = t.pos {
            trail.pos = Some((q, now));
        }
        if let Some(f) = trail.fight.take() {
            let fresh = now - f.last <= LEAVE;
            let other_map = t.map.is_some_and(|m| !crate::mapnames::same_map(m, &f.map));
            let away = if !fresh {
                None
            } else if t.dead {
                Some(Away::Died)
            } else if other_map {
                Some(Away::Map)
            } else if jumped {
                Some(Away::Teleport)
            } else {
                None
            };
            match (away, f.spot) {
                (Some(away), Some((x, y))) => {
                    trail.left = Some(now);
                    if !f.looted {
                        let m = Mark { boss: f.boss.to_string(), map: f.map, x, y, char: t.char.to_string(), away, at: unix };
                        self.marks.retain(|o| !(o.boss == m.boss && crate::mapnames::same_map(&o.map, &m.map)));
                        self.marks.push(m.clone());
                        if self.marks.len() > KEEP {
                            let cut = self.marks.len() - KEEP;
                            self.marks.drain(..cut);
                        }
                        out.push(Change::Marked(m));
                    }
                }
                (Some(_), None) => trail.left = Some(now),
                (None, _) if fresh => trail.fight = Some(f),
                // Over: killed, or it walked off. Its coordinates are not read until the next.
                (None, _) => trail.pos = None,
            }
        }
        let late = trail.left.is_some_and(|l| now - l < LATE);
        let met = t.hits.iter().rev().find_map(|h| miniboss_named(&h.monster));
        match (met, late) {
            (Some(boss), false) => {
                let same = trail.fight.as_ref().filter(|f| f.boss == boss);
                let map = t.map.map(str::to_string).or_else(|| same.map(|f| f.map.clone()));
                let spot = t.pos.or(before).or_else(|| same.and_then(|f| f.spot));
                if let Some(map) = map {
                    if let Some(i) = self.marks.iter().position(|m| m.boss == boss && crate::mapnames::same_map(&m.map, &map)) {
                        out.push(Change::Met(self.marks.remove(i)));
                    }
                    trail.fight = Some(Fight { boss, map, spot, last: now, looted: false });
                }
            }
            (Some(_), true) => {}
            (None, _) => {
                if let Some(f) = trail.fight.as_mut().filter(|_| t.picked_up) {
                    f.looted = true;
                }
            }
        }
        if !out.is_empty() {
            self.save();
        }
        out
    }

    fn save(&self) {
        if cfg!(test) {
            return;
        }
        let (path, marks) = (path(), self.marks.clone());
        crate::writer::later("miniboss-markierungen.json", move || {
            let _ = crate::config::save_json(&path, &marks);
        });
    }
}

/// The line on a character's card for a mark on its map, at Unix time `now`.
pub fn card_line(m: &Mark, now: i64) -> String {
    trf!("Miniboss {} hier zuletzt bei {}, {} · vor {}", m.boss, m.x, m.y, m.ago(now))
}

/// What a click on a mark's line does, and where the mark comes from.
pub fn tip(m: &Mark) -> String {
    let how = trf!("{} war bei ihm, dann {} ({}).", m.char, m.away.word(), crate::mvp::clock(m.at));
    match m.navi() {
        Some(cmd) => format!("{how}\n{}", trf!("Klick kopiert {}. Im Spiel in die Chatzeile einfügen (Strg+V) und Enter drücken: die Navigation des Spiels zeigt dir den Weg dorthin. Die Markierung bleibt, bis einer deiner Chars den Miniboss wieder trifft.", cmd)),
        None => format!("{how}\n{}", tr!("Für diese Map gibt es keinen sicheren /navi-Befehl: die Navigation des Spiels kennt sie nicht, oder ihr Name steht im Spiel für mehrere Maps. Die Markierung bleibt, bis einer deiner Chars den Miniboss wieder trifft.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(monster: &str, taken: bool) -> Hit {
        Hit { monster: monster.into(), dmg: 500, taken }
    }

    fn tick<'a>(map: &'a str, pos: Option<(u16, u16)>, hits: &'a [Hit]) -> Tick<'a> {
        Tick { char: "Foo", map: Some(map), pos, dead: false, picked_up: false, hits }
    }

    const MAP: &str = "Prontera Field (prt_fild08)";

    /// The user's case: the character fights Mastering, then a Fly Wing takes it far off on the
    /// same map. The mark stays where it fought, and goes when a character meets it again.
    #[test]
    fn a_fly_wing_away_from_a_mini_boss_marks_it_until_met_again() {
        let mut b = Marks::default();
        let fight = [hit("Mastering", true), hit("Mastering", false)];
        assert!(b.tick(&tick(MAP, Some((120, 80)), &fight), 0.0, 1000).is_empty());
        assert!(b.wants_position("Foo", 5.0, &[]));
        assert!(b.tick(&tick(MAP, Some((121, 80)), &fight), 0.75, 1001).is_empty());
        // Walking is no getaway.
        assert!(b.tick(&tick(MAP, Some((125, 82)), &[]), 1.5, 1002).is_empty());
        let c = b.tick(&tick(MAP, Some((30, 200)), &[]), 3.0, 1003);
        let m = Mark { boss: "Mastering".into(), map: MAP.into(), x: 121, y: 80, char: "Foo".into(), away: Away::Teleport, at: 1003 };
        assert_eq!(c, vec![Change::Marked(m.clone())]);
        assert_eq!(b.on_map(MAP).collect::<Vec<_>>(), vec![&m]);
        // Its lines read a moment later are from before the jump: the mark stays.
        assert!(b.tick(&tick(MAP, Some((30, 200)), &fight), 3.75, 1004).is_empty());
        assert_eq!(b.marks.len(), 1);
        // Much later another character meets it: the mark goes.
        let other = Tick { char: "Bar", ..tick(MAP, Some((140, 90)), &fight) };
        assert_eq!(b.tick(&other, 600.0, 1600), vec![Change::Met(m)]);
        assert!(b.marks.is_empty());
    }

    /// Killed: its drop picked up after the last line, then the teleport. No mark.
    #[test]
    fn a_mini_boss_looted_and_left_is_not_marked() {
        let mut b = Marks::default();
        b.tick(&tick(MAP, Some((120, 80)), &[hit("Mastering", false)]), 0.0, 1000);
        let loot = Tick { picked_up: true, ..tick(MAP, Some((120, 81)), &[]) };
        b.tick(&loot, 2.0, 1002);
        assert!(b.tick(&tick(MAP, Some((20, 20)), &[]), 3.0, 1003).is_empty());
        assert!(b.marks.is_empty());
    }

    /// A teleport long after the last line: the fight was over. No mark, and no more reads.
    #[test]
    fn a_teleport_long_after_the_fight_is_no_getaway() {
        let mut b = Marks::default();
        b.tick(&tick(MAP, Some((120, 80)), &[hit("Vocal", true)]), 0.0, 1000);
        assert!(b.tick(&tick(MAP, None, &[]), LEAVE + 1.0, 1016).is_empty());
        assert!(!b.wants_position("Foo", LEAVE + 2.0, &[]));
        assert!(b.tick(&tick(MAP, Some((10, 10)), &[]), LEAVE + 3.0, 1018).is_empty());
        assert!(b.marks.is_empty());
    }

    /// Another map (a Butterfly Wing) or its death: marked as well, on the map of the fight.
    #[test]
    fn another_map_or_death_marks_it_too() {
        let mut b = Marks::default();
        b.tick(&tick(MAP, Some((120, 80)), &[hit("Eclipse", true)]), 0.0, 1000);
        let c = b.tick(&tick("Prontera", Some((150, 100)), &[]), 6.0, 1006);
        assert!(matches!(&c[..], [Change::Marked(m)] if m.map == MAP && m.away == Away::Map && (m.x, m.y) == (120, 80)));
        let mut b = Marks::default();
        b.tick(&tick(MAP, Some((60, 60)), &[hit("Toad", true)]), 0.0, 1000);
        let dead = Tick { dead: true, ..tick(MAP, Some((60, 60)), &[]) };
        assert!(matches!(&b.tick(&dead, 1.0, 1001)[..], [Change::Marked(m)] if m.away == Away::Died));
    }

    /// One mark per mini boss and map: the newer getaway replaces the older.
    #[test]
    fn one_mark_per_boss_and_map() {
        let mut b = Marks::default();
        for (start, x) in [(0.0, 50u16), (100.0, 90)] {
            b.tick(&tick(MAP, Some((x, 50)), &[hit("Vagabond Wolf", true)]), start, 1000 + start as i64);
            b.tick(&tick(MAP, Some((x + 100, 150)), &[]), start + 1.0, 1001 + start as i64);
        }
        assert_eq!(b.marks.len(), 1);
        assert_eq!(b.marks[0].x, 90);
    }

    #[test]
    fn the_command_and_the_lines() {
        let m = Mark { boss: "Mastering".into(), map: MAP.into(), x: 121, y: 80, char: "Foo".into(), away: Away::Teleport, at: 1000 };
        assert_eq!(m.navi().as_deref(), Some("/navi prt_fild08 121/80"));
        assert_eq!(m.log_line(), "Miniboss Mastering markiert: Prontera Field (prt_fild08) bei 121, 80 (weggeflogen)");
        // A map the game's navigation does not know: no command.
        assert_eq!(Mark { map: "Nowhere Land".into(), ..m.clone() }.navi(), None);
        // A name of two maps (the classic c_tower1 and Zero's tow_d01_*): no command, it could
        // send the player to the wrong one. Channel copies of one map are that map.
        assert_eq!(Mark { map: "Clock Tower 1F".into(), x: 294, y: 243, ..m.clone() }.navi(), None);
        assert_eq!(Mark { map: "Clock Tower B1F".into(), x: 100, y: 100, ..m.clone() }.navi().as_deref(), Some("/navi alde_dun01 100/100"));
        assert_eq!(
            [original("alde_d01_a"), original("moc_f13_b"), original("tow_d01_z"), original("c_tower1"), original("prt_fild08")],
            ["alde_dun01", "moc_fild13", "tow_dun01", "c_tower1", "prt_fild08"]
        );
        assert_eq!(card_line(&m, 1000 + 720), "Miniboss Mastering hier zuletzt bei 121, 80 · vor 12 min");
    }
}
