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
//! Searched and not found (the user, 29.11.2026: "ich bin gerade über eine markierte position
//! gelaufen und hab großzügig abgesucht und nichts gefunden ich würde erwarten das die markierung
//! von selbst verschwindet"): a character of this tracker alive within [`NEAR`] cells of a mark
//! for [`SEARCH`] seconds in all, without a line with its mini boss, takes the mark away. A mini
//! boss attacks a character in its sight, and the autohunt attacks it, so where nothing came of
//! that long a stay it has gone (killed by someone else, or wandered off).
//!
//! On the minimap of the game (the user, 29.11.2026: "ich wollte eine markierung als overlay auf
//! der minimap"): a small window of the tracker over the minimap of every client on that map
//! draws a ring where the mini boss was (`Mark::on_minimap`, switch `overlay_on`). The minimap
//! shows the whole map; where a cell is drawn on it depends on the map's size, which the
//! character's arrow tells while it fights (`minimap::map_side`), so a map name read wrongly does
//! not misplace the ring. The navigation table's size is taken where the two agree.
//!
//! And the game's own command `/navi <map> x/y`, to copy: pasted into the chat line, the game's
//! navigation shows the way there. Most maps run as six channels (a, b, c, d, y, z) besides the
//! original map, each with its own code, and nothing on the screen tells which channel a
//! character is on: the player picks the letter (`Mark::navi`).

use crate::hits::Hit;
use crate::miniboss::miniboss_named;
use crate::{tr, trf};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// A fight ends this many seconds after the last line between the character and the mini boss:
/// a getaway later than that is no getaway from it.
pub const LEAVE: f64 = 15.0;
/// A jump of the coordinates by this many cells (the larger of the two axes) or more...
pub const JUMP: u16 = 20;
/// ...faster than this many cells a second is a teleport: walking takes 0.15 s a cell, with a
/// speed potion or a mount about 0.1 s.
pub const WALK: f64 = 11.0;
/// The ring on the game's minimap (`AppConfig::miniboss_overlay`, on unless turned off).
static OVERLAY: AtomicBool = AtomicBool::new(true);

/// The channel the /navi commands are for (`AppConfig::navi_channel`): the letter last clicked,
/// for every character and over a restart. The game shows a character's channel nowhere the
/// tracker can read it (only the channel device leaves it out of its list), and the player's
/// characters keep to one (the user, 29.11.2026: "wir sind die ganze zeit auf channel d").
static CHANNEL: AtomicU32 = AtomicU32::new(0);

/// Sets the channel (`None`: the original map), at the start and when a letter is clicked.
pub fn set_channel(c: Option<char>) {
    CHANNEL.store(c.map_or(0, u32::from), Ordering::Relaxed);
}

/// The channel the /navi commands are for, `None` for the original map.
pub fn channel() -> Option<char> {
    char::from_u32(CHANNEL.load(Ordering::Relaxed)).filter(|c| *c != '\0')
}

/// Sets the switch, at the start and when it is clicked.
pub fn set_overlay(on: bool) {
    OVERLAY.store(on, Ordering::Relaxed);
}

/// Whether the marks show on the game's minimap.
pub fn overlay_on() -> bool {
    OVERLAY.load(Ordering::Relaxed)
}

/// A character this close to a mark (cells each way, about what its screen shows around it)...
pub const NEAR: u16 = 14;
/// ...this many seconds in all without meeting the mini boss: it is not there any more.
pub const SEARCH: f64 = 8.0;
/// Two reads of a character at most this many seconds apart count their time for the search (a
/// longer gap: the window was not read, a loading screen, it came from elsewhere).
const SEARCH_STEP: f64 = 2.0;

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
    /// The map's size in cells as the minimap draws it (see `decide_side`), where known.
    #[serde(default)]
    pub side: Option<f32>,
}

impl Mark {
    /// The map's code (channels counted as their map), when its name stands for one map.
    pub fn code(&self) -> Option<&'static str> {
        crate::mapnames::map_code(&self.map)
    }

    /// Whether the map's name fits the map the arrow measured: the navigation's size of the
    /// named map is the size the minimap drew (within `SIDE_AGREE`), or nothing was measured.
    /// Clock Tower B1F (320 cells) once read as "Clock Tower 1F" (400) from the minimap of the
    /// classic look (29.11.2026): a /navi to it would guide to another map.
    pub fn name_fits(&self) -> bool {
        match (self.code().and_then(named_side), self.side) {
            (Some(n), Some(s)) => (s - n).abs() <= SIDE_AGREE * n,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    /// The game's command that guides a character there: on the channel with the letter
    /// `channel` ('a' to 'z'), or on the original map (`None`). `None` where the navigation does
    /// not know the map, the map has no such channel, or the name does not fit (`name_fits`).
    pub fn navi(&self, channel: Option<char>) -> Option<String> {
        let code = self.code().filter(|_| self.name_fits())?;
        let target = match channel {
            Some(c) => crate::mapnames::channels_of(code).iter().find(|(l, _)| *l == c)?.1,
            None => code,
        };
        crate::mapnames::navi_command_code(target, self.x, self.y)
    }

    /// The letters of the map's channels ("abcdyz"), none for a map without.
    pub fn channels(&self) -> Vec<char> {
        self.code().map_or_else(Vec::new, |c| crate::mapnames::channels_of(c).iter().map(|(l, _)| *l).collect())
    }

    /// Where the ring goes on the minimap (pixels from its top left corner, 128 x 128), when the
    /// map's size is known: as the arrow told it, else the navigation's (a mark of 1.3.320 and
    /// 1.3.321, before the arrow was read; a fight the arrow told nothing in).
    pub fn on_minimap(&self) -> Option<(f32, f32)> {
        let side = self.side.or_else(|| self.code().and_then(named_side))?;
        Some(crate::minimap::cell_on_minimap((self.x, self.y), side))
    }

    /// How long ago, at Unix time `now`: "12 min".
    pub fn ago(&self, now: i64) -> String {
        crate::notify::duration_words((now - self.at).max(0) as f64)
    }

    /// The line for the tracker's log.
    pub fn log_line(&self) -> String {
        format!("Miniboss {} markiert: {} bei {}, {} ({})", self.boss, self.map, self.x, self.y, self.away.word())
    }

    /// Puts the floor right where the arrow measured another floor of the same name
    /// (`mapnames::floor_by_size`): marks saved up to 1.3.322 on Clock Tower B1F say "Clock Tower
    /// 1F". True when it changed.
    fn fix_floor(&mut self) -> bool {
        let Some(name) = self.side.filter(|_| !self.name_fits()).and_then(|s| crate::mapnames::floor_by_size(&self.map, s, SIDE_AGREE)) else { return false };
        self.map = name.to_string();
        true
    }
}

/// The marks as read from the file, with their floors put right (`Mark::fix_floor`) and one per
/// mini boss and map, the newest. True when any changed.
fn fixed_floors(marks: &mut Vec<Mark>) -> bool {
    let mut changed = false;
    for m in marks.iter_mut() {
        changed |= m.fix_floor();
    }
    if changed {
        let mut kept: Vec<Mark> = Vec::new();
        for m in marks.drain(..).rev() {
            if !kept.iter().any(|k| k.boss == m.boss && crate::mapnames::same_map(&k.map, &m.map)) {
                kept.push(m);
            }
        }
        kept.reverse();
        *marks = kept;
    }
    changed
}

/// What a tick changed.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The character got away from a mini boss: marked where it was.
    Marked(Mark),
    /// A character met a marked mini boss again: its mark is gone.
    Met(Mark),
    /// Characters searched around a mark long enough without meeting the mini boss: gone.
    Searched(Mark),
    /// A fight ended without a mark, and why (for the tracker's log: when a mark is missed, the
    /// log tells whether the coordinates were read at all).
    Over { boss: String, map: String, why: &'static str },
}

impl Change {
    /// The line for the tracker's log.
    pub fn log_line(&self) -> String {
        match self {
            Change::Marked(m) => m.log_line(),
            Change::Met(m) => format!("Miniboss {} wieder getroffen: Markierung bei {}, {} weg", m.boss, m.x, m.y),
            Change::Searched(m) => format!("Miniboss {} bei {}, {} abgesucht und nicht gefunden: Markierung weg", m.boss, m.x, m.y),
            Change::Over { boss, map, why } => format!("Miniboss {boss} auf {map}: keine Markierung, {why}"),
        }
    }
}

/// What the engine read of one character in a tick.
pub struct Tick<'a> {
    pub char: &'a str,
    /// Its map, while it is certain.
    pub map: Option<&'a str>,
    /// Its coordinates, read in this tick (only while it fights a mini boss, see
    /// [`Marks::wants_position`]).
    pub pos: Option<(u16, u16)>,
    /// The map's size its arrow on the minimap tells in this tick (`minimap::map_side`).
    pub side: Option<f32>,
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
    /// The map's sizes its arrow told during the fight (at most `SIDES` kept).
    sides: Vec<f32>,
}

/// What is kept per character.
#[derive(Clone, Debug, Default)]
struct Trail {
    /// Its coordinates as last read, and when.
    pos: Option<((u16, u16), f64)>,
    fight: Option<Fight>,
    /// When it last got away from a mini boss.
    left: Option<f64>,
    /// When its coordinates were last read on a map with a mark (for the time it searched).
    near_read: Option<f64>,
}

/// The marks, and the fights they come from.
#[derive(Default)]
pub struct Marks {
    /// Newest last.
    pub marks: Vec<Mark>,
    chars: HashMap<String, Trail>,
    /// Per mark (mini boss, map): seconds the characters searched around it so far.
    searched: HashMap<(String, String), f64>,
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
            if fixed_floors(&mut b.marks) {
                b.save();
            }
        }
    }
    b
}

/// The navigation's size of a square map, by its code.
fn named_side(code: &str) -> Option<f32> {
    crate::mapnames::navi_size(code).filter(|(w, h)| w == h).map(|(w, _)| f32::from(w))
}

/// Sizes of a map the arrow told agree with the navigation's this closely, or the name is another
/// map (300 against 320 cells is 6 %).
const SIDE_AGREE: f32 = 0.04;
/// Sizes kept per fight.
const SIDES: usize = 40;

/// The size the minimap draws the map `map` at, from what the arrow told during the fight
/// (`sides`): the navigation's exact size where the middle one agrees with it, else the middle
/// one (the name was read wrongly), else the navigation's.
pub fn decide_side(map: &str, sides: &[f32]) -> Option<f32> {
    let named = crate::mapnames::map_code(map).and_then(named_side);
    let measured = (!sides.is_empty()).then(|| {
        let mut v = sides.to_vec();
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    });
    match (named, measured) {
        (Some(n), Some(m)) if (m - n).abs() <= SIDE_AGREE * n => Some(n),
        (_, Some(m)) => Some(m),
        (n, None) => n,
    }
}

/// Cells between two places (the larger of the two axes: the game walks diagonally as fast).
fn cells(a: (u16, u16), b: (u16, u16)) -> u16 {
    a.0.abs_diff(b.0).max(a.1.abs_diff(b.1))
}

impl Marks {
    /// Whether the engine should read the character's coordinates in this tick: it fights a mini
    /// boss (or did: the first tick after [`LEAVE`] ends the fight), one of its new lines names
    /// one, or its map (`map`) has a mark it may search around.
    pub fn wants_position(&self, char: &str, map: Option<&str>, _now: f64, hits: &[Hit]) -> bool {
        hits.iter().any(|h| miniboss_named(&h.monster).is_some())
            || self.chars.get(char).is_some_and(|t| t.fight.is_some())
            || map.is_some_and(|m| self.on_map(m).next().is_some())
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
            let over = |f: &Fight, why: &'static str| Change::Over { boss: f.boss.to_string(), map: f.map.clone(), why };
            match (away, f.spot) {
                (Some(_), Some(_)) if f.looted => {
                    trail.left = Some(now);
                    out.push(over(&f, "nach der letzten Zeile etwas aufgehoben (besiegt?), dann weg"));
                }
                (Some(away), Some((x, y))) => {
                    trail.left = Some(now);
                    let side = decide_side(&f.map, &f.sides);
                    let m = Mark { boss: f.boss.to_string(), map: f.map, x, y, char: t.char.to_string(), away, at: unix, side };
                    self.marks.retain(|o| !(o.boss == m.boss && crate::mapnames::same_map(&o.map, &m.map)));
                    self.searched.retain(|(boss, map), _| !(*boss == m.boss && crate::mapnames::same_map(map, &m.map)));
                    self.marks.push(m.clone());
                    if self.marks.len() > KEEP {
                        let cut = self.marks.len() - KEEP;
                        self.marks.drain(..cut);
                    }
                    out.push(Change::Marked(m));
                }
                (Some(_), None) => {
                    trail.left = Some(now);
                    out.push(over(&f, "weg, aber die Koordinaten unter der Minimap wurden im Kampf nie gelesen"));
                }
                (None, _) if fresh => trail.fight = Some(f),
                // Over: killed, or it walked off. Its coordinates are not read until the next.
                (None, spot) => {
                    trail.pos = None;
                    out.push(over(
                        &f,
                        if spot.is_some() {
                            "15 s ohne Zeile und ohne Wegflug (besiegt oder weggegangen)"
                        } else {
                            "15 s ohne Zeile, die Koordinaten unter der Minimap wurden im Kampf nie gelesen"
                        },
                    ));
                }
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
                    let sides = same.map(|f| f.sides.clone()).unwrap_or_default();
                    trail.fight = Some(Fight { boss, map, spot, last: now, looted: false, sides });
                }
            }
            (Some(_), true) => {}
            (None, _) => {
                if let Some(f) = trail.fight.as_mut().filter(|_| t.picked_up) {
                    f.looted = true;
                }
            }
        }
        // Searched around a mark without meeting its mini boss: the time counts, and once it is
        // enough the mark goes.
        let step = trail.near_read.map(|at| now - at).filter(|d| (0.0..=SEARCH_STEP).contains(d));
        trail.near_read = None;
        if let (Some(map), Some(pos), false) = (t.map, t.pos, t.dead) {
            trail.near_read = Some(now);
            let near: Vec<(String, String)> = self
                .marks
                .iter()
                .filter(|m| crate::mapnames::same_map(&m.map, map) && cells(pos, (m.x, m.y)) <= NEAR && met != Some(m.boss.as_str()))
                .map(|m| (m.boss.clone(), m.map.clone()))
                .collect();
            for key in near {
                let done = self.searched.entry(key.clone()).or_insert(0.0);
                *done += step.unwrap_or(0.0);
                if *done >= SEARCH {
                    self.searched.remove(&key);
                    if let Some(i) = self.marks.iter().position(|m| m.boss == key.0 && m.map == key.1) {
                        out.push(Change::Searched(self.marks.remove(i)));
                    }
                }
            }
        }
        // What the arrow told of the map's size, while the fight goes on.
        if let (Some(side), Some(f)) = (t.side, trail.fight.as_mut()) {
            if f.sides.len() < SIDES {
                f.sides.push(side);
            }
        }
        if out.iter().any(|c| !matches!(c, Change::Over { .. })) {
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

/// What a click on a mark's command does (`cmd`, the one shown), and where the mark comes from.
pub fn tip(m: &Mark, cmd: Option<&str>) -> String {
    let how = trf!("{} war bei ihm, dann {} ({}).", m.char, m.away.word(), crate::mvp::clock(m.at));
    match cmd {
        Some(cmd) => format!("{how}\n{}", trf!("Klick kopiert {}. Im Spiel in die Chatzeile einfügen (Strg+V) und Enter drücken: die Navigation des Spiels zeigt dir den Weg dorthin. Die Markierung bleibt, bis einer deiner Chars den Miniboss wieder trifft oder 8 Sekunden lang in seiner Nähe war, ohne ihn zu treffen.", cmd)),
        None => format!("{how}\n{}", tr!("Für diese Map gibt es keinen sicheren /navi-Befehl: die Navigation des Spiels kennt sie nicht, oder ihr Name steht im Spiel für mehrere Maps. Die Markierung bleibt, bis einer deiner Chars den Miniboss wieder trifft oder 8 Sekunden lang in seiner Nähe war, ohne ihn zu treffen.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(monster: &str, taken: bool) -> Hit {
        Hit { monster: monster.into(), dmg: 500, taken }
    }

    fn tick<'a>(map: &'a str, pos: Option<(u16, u16)>, hits: &'a [Hit]) -> Tick<'a> {
        Tick { char: "Foo", map: Some(map), pos, side: None, dead: false, picked_up: false, hits }
    }

    const MAP: &str = "Prontera Field (prt_fild08)";

    /// The user's case: the character fights Mastering, then a Fly Wing takes it far off on the
    /// same map. The mark stays where it fought, and goes when a character meets it again.
    #[test]
    fn a_fly_wing_away_from_a_mini_boss_marks_it_until_met_again() {
        let mut b = Marks::default();
        let fight = [hit("Mastering", true), hit("Mastering", false)];
        assert!(b.tick(&tick(MAP, Some((120, 80)), &fight), 0.0, 1000).is_empty());
        assert!(b.wants_position("Foo", Some(MAP), 5.0, &[]));
        assert!(b.tick(&tick(MAP, Some((121, 80)), &fight), 0.75, 1001).is_empty());
        // Walking is no getaway.
        assert!(b.tick(&tick(MAP, Some((125, 82)), &[]), 1.5, 1002).is_empty());
        let c = b.tick(&tick(MAP, Some((30, 200)), &[]), 3.0, 1003);
        let m = Mark { boss: "Mastering".into(), map: MAP.into(), x: 121, y: 80, char: "Foo".into(), away: Away::Teleport, at: 1003, side: Some(400.0) };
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
        let c = b.tick(&tick(MAP, Some((20, 20)), &[]), 3.0, 1003);
        assert!(matches!(&c[..], [Change::Over { boss, why, .. }] if boss == "Mastering" && why.contains("aufgehoben")), "{c:?}");
        assert!(b.marks.is_empty());
    }

    /// A teleport long after the last line: the fight was over. No mark, and no more reads. The
    /// first tick after `LEAVE` ends the fight, and the log tells whether its coordinates were
    /// read (when a mark is missed, that is the first question).
    #[test]
    fn a_teleport_long_after_the_fight_is_no_getaway() {
        let mut b = Marks::default();
        b.tick(&tick(MAP, Some((120, 80)), &[hit("Vocal", true)]), 0.0, 1000);
        assert!(b.wants_position("Foo", Some(MAP), LEAVE + 1.0, &[]));
        let c = b.tick(&tick(MAP, None, &[]), LEAVE + 1.0, 1016);
        assert_eq!(c.iter().map(Change::log_line).collect::<Vec<_>>(), ["Miniboss Vocal auf Prontera Field (prt_fild08): keine Markierung, 15 s ohne Zeile und ohne Wegflug (besiegt oder weggegangen)"]);
        assert!(!b.wants_position("Foo", Some(MAP), LEAVE + 2.0, &[]));
        assert!(b.tick(&tick(MAP, Some((10, 10)), &[]), LEAVE + 3.0, 1018).is_empty());
        assert!(b.marks.is_empty());
        // Coordinates never read in the fight: a getaway leaves no mark, and the log says why.
        let mut b = Marks::default();
        b.tick(&tick(MAP, None, &[hit("Vocal", true)]), 0.0, 1000);
        let c = b.tick(&Tick { dead: true, ..tick(MAP, None, &[]) }, 1.0, 1001);
        assert!(matches!(&c[..], [Change::Over { why, .. }] if why.contains("nie gelesen")), "{c:?}");
        assert!(b.marks.is_empty());
    }

    /// Marks saved up to 1.3.322 on Clock Tower B1F carry "Clock Tower 1F" (the arrow measured
    /// 320 cells, 1F has 400): read again, they are on B1F, where HolyMorningStar's card and
    /// minimap show them again (02.12.2026: "miniboss funktion geht nicht mehr mit markieren auf
    /// der karte bei HolyMorningStar"). Of two marks of one mini boss on one map the newer stays.
    #[test]
    fn marks_on_the_floor_above_are_put_on_their_floor() {
        let old = Mark { boss: "Sieglouse".into(), map: "Clock Tower 1F".into(), x: 100, y: 130, char: "HolyMorningStar".into(), away: Away::Teleport, at: 1795969588, side: Some(320.62457) };
        let mut marks = vec![old.clone()];
        assert!(fixed_floors(&mut marks));
        assert_eq!(marks, vec![Mark { map: "Clock Tower B1F".into(), ..old.clone() }]);
        let b = Marks { marks, ..Default::default() };
        assert!(b.wants_position("HolyMorningStar", Some("Clock Tower B1F"), 0.0, &[]));
        assert_eq!(b.on_map("Clock Tower B1F").count(), 1);
        assert_eq!(b.marks[0].navi(Some('d')).as_deref(), Some("/navi alde_d01_d 100/130"));
        // Right ones stay as they are; a really measured 1F too.
        let mut right = vec![Mark { map: "Clock Tower B1F".into(), ..old.clone() }, Mark { boss: "Extra Joker".into(), map: "Clock Tower B4F".into(), side: Some(300.0), ..old.clone() }, Mark { side: Some(399.0), ..old.clone() }, Mark { side: None, ..old.clone() }];
        let before = right.clone();
        assert!(!fixed_floors(&mut right));
        assert_eq!(right, before);
        // The old one and a newer one on B1F: the newer stays.
        let newer = Mark { map: "Clock Tower B1F".into(), x: 200, at: old.at + 3600, ..old.clone() };
        let mut two = vec![old.clone(), newer.clone()];
        assert!(fixed_floors(&mut two));
        assert_eq!(two, vec![newer]);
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

    /// Searched and not found: a character near the mark for `SEARCH` seconds without a line with
    /// its mini boss takes it away; far off, dead, or meeting the boss does not search.
    #[test]
    fn a_mark_searched_without_the_boss_goes() {
        let mark = |b: &mut Marks| {
            b.tick(&tick(MAP, Some((100, 100)), &[hit("Mastering", true)]), 0.0, 1000);
            assert!(matches!(&b.tick(&tick(MAP, Some((300, 300)), &[]), 1.0, 1001)[..], [Change::Marked(_)]));
        };
        let other = |pos: (u16, u16)| Tick { char: "Bar", ..tick(MAP, Some(pos), &[]) };
        let mut b = Marks::default();
        mark(&mut b);
        // A character on the map with a mark has its coordinates read.
        assert!(b.wants_position("Bar", Some(MAP), 100.0, &[]));
        assert!(!b.wants_position("Bar", Some("Prontera"), 100.0, &[]));
        // Far off: nothing.
        for i in 0..20 {
            assert!(b.tick(&other((140, 100)), 100.0 + i as f64 * 0.75, 1100).is_empty());
        }
        // Near: the first read starts the search, every further one adds its time. After 7.5 s
        // still there, at 8.25 s gone.
        let mut when = None;
        for i in 0..=12 {
            let c = b.tick(&other((110, 92)), 200.0 + i as f64 * 0.75, 1200);
            if !c.is_empty() {
                assert!(matches!(&c[..], [Change::Searched(m)] if m.boss == "Mastering"), "{c:?}");
                when = Some(i);
            }
        }
        assert_eq!(when, Some(11));
        assert!(b.marks.is_empty());
        // Dead on the spot: no search.
        let mut b = Marks::default();
        mark(&mut b);
        for i in 0..30 {
            let dead = Tick { dead: true, ..other((100, 100)) };
            assert!(b.tick(&dead, 100.0 + i as f64 * 0.75, 1100).is_empty());
        }
        assert_eq!(b.marks.len(), 1);
        // A long gap between reads counts a little only.
        let mut b = Marks::default();
        mark(&mut b);
        for i in 0..4 {
            assert!(b.tick(&other((100, 101)), 100.0 + i as f64 * 60.0, 1100).is_empty());
        }
        assert_eq!(b.marks.len(), 1);
    }

    /// The channel kept for every character.
    #[test]
    fn the_channel_is_kept() {
        assert_eq!(channel(), None);
        set_channel(Some('d'));
        assert_eq!(channel(), Some('d'));
        set_channel(None);
        assert_eq!(channel(), None);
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
        let m = Mark { boss: "Mastering".into(), map: MAP.into(), x: 121, y: 80, char: "Foo".into(), away: Away::Teleport, at: 1000, side: None };
        assert_eq!(m.navi(None).as_deref(), Some("/navi prt_fild08 121/80"));
        // A channel: its own code (the user, 29.11.2026: "das nav klappt nicht" with the map's).
        assert_eq!(m.navi(Some('b')).as_deref(), Some("/navi prt_f08_b 121/80"));
        assert_eq!(m.navi(Some('q')), None);
        assert_eq!(m.channels().into_iter().collect::<String>(), "abcdyz");
        assert_eq!(m.log_line(), "Miniboss Mastering markiert: Prontera Field (prt_fild08) bei 121, 80 (weggeflogen)");
        // A map the game's navigation does not know: no command.
        assert_eq!(Mark { map: "Nowhere Land".into(), ..m.clone() }.navi(None), None);
        // Clock Tower 1F is c_tower1 with Zero's tow_d01_a to _z as its channels.
        let ct = Mark { map: "Clock Tower 1F".into(), x: 294, y: 243, ..m.clone() };
        assert_eq!(ct.navi(Some('a')).as_deref(), Some("/navi tow_d01_a 294/243"));
        // ... but an arrow that told 320 cells: that was Clock Tower B1F, read as 1F. No command.
        assert_eq!(Mark { side: Some(320.0), ..ct.clone() }.navi(None), None);
        assert_eq!(Mark { side: Some(401.0), ..ct.clone() }.navi(None).as_deref(), Some("/navi c_tower1 294/243"));
        let b4 = Mark { map: "Clock Tower B4F".into(), x: 243, y: 192, side: Some(300.0), ..m.clone() };
        assert_eq!(b4.navi(Some('b')).as_deref(), Some("/navi alde_d04_b 243/192"));
        assert_eq!(card_line(&m, 1000 + 720), "Miniboss Mastering hier zuletzt bei 121, 80 · vor 12 min");
        // The ring on the minimap: where the cell is drawn.
        let (x, y) = Mark { x: 174, y: 134, ..b4.clone() }.on_minimap().unwrap();
        assert!((x - 74.5).abs() < 1.0 && (y - 70.6).abs() < 1.0, "{x} {y}");
        // Without a measured size the navigation's: prt_fild08 has 400 x 400 cells.
        let (x, y) = m.on_minimap().unwrap();
        assert!((x - 38.9).abs() < 0.2 && (y - 102.2).abs() < 0.2, "{x} {y}");
        assert_eq!(Mark { map: "Nowhere Land".into(), ..m.clone() }.on_minimap(), None);
    }

    /// The size the ring is drawn by: the navigation's where the arrow agrees, the arrow's where
    /// the name is another map, the navigation's without an arrow.
    #[test]
    fn the_size_comes_from_the_arrow_and_the_name() {
        assert_eq!(decide_side("Clock Tower B4F", &[301.5, 298.0, 299.0]), Some(300.0));
        assert_eq!(decide_side("Clock Tower 1F", &[319.0, 321.0, 320.5]), Some(320.5));
        assert_eq!(decide_side("Clock Tower B4F", &[]), Some(300.0));
        assert_eq!(decide_side("Nowhere Land", &[250.0]), Some(250.0));
        assert_eq!(decide_side("Nowhere Land", &[]), None);
        // A fight tells the size tick by tick; the mark takes it.
        let mut b = Marks::default();
        let fight = [hit("Extra Joker", true)];
        for (i, side) in [Some(301.0), None, Some(299.5)].into_iter().enumerate() {
            let t = Tick { side, ..tick("Clock Tower B4F", Some((240, 190)), &fight) };
            b.tick(&t, i as f64 * 0.75, 1000);
        }
        let c = b.tick(&tick("Clock Tower B4F", Some((40, 40)), &[]), 3.0, 1003);
        assert!(matches!(&c[..], [Change::Marked(m)] if m.side == Some(300.0)), "{c:?}");
    }
}
