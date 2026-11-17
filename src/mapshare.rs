//! Map values of all Grindwatch users: what a character makes per hour on a map (Zeny from its
//! loot, weight, base EXP, kills), sent by every tracker whose player turned "Map-Werte teilen" on
//! and kept by the market server (see `market_server`), which answers a ranking of the maps.
//!
//! What goes out: pieces of at most a quarter of an hour of hunting, each for one character on
//! one map: the map, the items picked up with their amounts, the weight gained, the base EXP and
//! the kills, the seconds each of these was measured in, the base level and the class, whether it
//! shared EXP with a party, the time and an optional server label. No character names: a
//! character is a random-looking key that only says "the same character as in the other pieces
//! of this installation" (a hash of its name with a secret that never leaves the PC).
//!
//! With them go the spans of the EXP bar (`Stretch`, see `needbook`): for a character (the same
//! key) the level, the pixels of the bar from and to, the battle log's base EXP in between and the
//! time. Added up over all trackers they say how much EXP each level of the game needs.
//!
//! Every value has its own seconds, because each is measured under its own conditions: loot
//! while the battle log shows item messages, weight while the inventory is open, EXP while the
//! battle log delivers EXP lines, kills while they are counted. A rate is always value / its own
//! seconds.
//!
//! The ranking is the median over characters of each character's own rate (once it has
//! `MIN_SECS` of that value on the map): one character farming for days weighs no more than one
//! farming an hour, and a single misread stays an outlier.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// A piece is closed after this much wall time, or when nothing came for `IDLE_SECS`.
pub const PIECE_SECS: i64 = 900;
pub const IDLE_SECS: i64 = 300;
/// Gaps between two updates longer than this are not counted (as in the loot and weight logs).
pub const MAX_GAP: f64 = 90.0;
/// A piece with less measured time than this is not sent.
pub const MIN_PIECE_SECS: f64 = 60.0;
/// Seconds of a value a character needs on a map before its rate counts in the ranking.
pub const MIN_SECS: f64 = 600.0;
/// Pieces waiting at most, and how old one may be (the server takes nothing older).
const MAX_PENDING: usize = 3000;
pub const MAX_AGE_SECS: i64 = 14 * 86_400;
pub const QUEUE_FILE: &str = "maps-warteschlange.json";
/// What the server checks a piece against.
pub const MAX_PIECE_SPAN: i64 = 2 * 3600;
pub const MAX_ITEMS: usize = 200;
pub const MAX_ITEM_AMOUNT: u64 = 5000;
pub const MAX_KILLS_PER_H: f64 = 10_000.0;
pub const MAX_EXP_PER_H: f64 = 1e10;
pub const MAX_WEIGHT_GAIN: f64 = 30_000.0;
pub const MAX_PIECES: usize = 200;
/// Spans of the EXP bar in one upload, and waiting at most.
pub const MAX_STRETCHES: usize = 500;
const MAX_PENDING_STRETCHES: usize = 5000;

/// Base EXP the server does not take (faster than `MAX_EXP_PER_H`, or measured in under a
/// second): a counting error, not hunting. The tracker drops it as well before it goes into the
/// own map values and the pace history.
pub fn exp_implausible(base_exp: f64, exp_secs: f64) -> bool {
    let per_h = if exp_secs > 0.0 { base_exp / exp_secs * 3600.0 } else { f64::INFINITY };
    base_exp > 0.0 && per_h > MAX_EXP_PER_H || exp_secs > 0.0 && exp_secs < 1.0
}

/// One character on one map for a while.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Piece {
    pub map: String,
    /// See `char_key`; filled by the market thread before the piece is kept for sending.
    pub char_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
    /// The character's class (`classes`, its English name) as its Basic Information window
    /// showed it last; `None` while no window showed it (the small line over the HP bar has none)
    /// and from trackers before 1.3.125.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// It shared EXP with a party on the map (its EXP and kills are then a party's share).
    pub party: bool,
    /// Unix seconds.
    pub from: i64,
    pub to: i64,
    pub loot_secs: f64,
    /// Item (the name the tracker's item list gives it) -> amount picked up.
    pub items: BTreeMap<String, u64>,
    pub weight_secs: f64,
    pub weight_gain: f64,
    pub exp_secs: f64,
    pub base_exp: f64,
    pub kill_secs: f64,
    pub kills: u64,
}

impl Piece {
    /// The longest any of its values was measured.
    pub fn secs(&self) -> f64 {
        self.loot_secs.max(self.weight_secs).max(self.exp_secs).max(self.kill_secs)
    }
}

/// A span of a character's EXP bar (`needbook::Span`): at `level` the bar stepped from `from_px`
/// to `to_px` of `len` pixels while the battle log's lines gave `lines` base EXP, between the unix
/// seconds `from` and `to`. The level's EXP is `lines / ((to_px - from_px) / len)`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Stretch {
    /// See `char_key`; filled by the market thread.
    pub char_key: String,
    pub level: u32,
    pub len: u32,
    pub from_px: u32,
    pub to_px: u32,
    pub lines: f64,
    pub from: i64,
    pub to: i64,
}

impl Stretch {
    /// The span of the engine's look `now` (its seconds) at unix second `unix`.
    pub fn of(s: &crate::needbook::Span, now: f64, unix: i64) -> Stretch {
        let at = |t: f64| unix - (now - t).max(0.0).round() as i64;
        Stretch { char_key: String::new(), level: s.level, len: s.len, from_px: s.from_px, to_px: s.to_px, lines: s.lines.round(), from: at(s.from_t), to: at(s.to_t) }
    }

    /// Whether the server takes it: a level of the game, a bar of a sane length, pixels forward
    /// within it, EXP and times that can be.
    pub fn valid(&self, now: i64) -> bool {
        valid_char_key(&self.char_key)
            && (1..=300).contains(&self.level)
            && (50..=2000).contains(&self.len)
            && self.from_px < self.to_px
            && self.to_px <= self.len
            && self.lines.is_finite()
            && self.lines > 0.0
            && self.lines < 1e13
            && self.from <= self.to
            && self.to - self.from <= 2 * 86_400
            && self.to <= now + 300
            && now - self.to < MAX_AGE_SECS
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MapUpload {
    pub install: String,
    #[serde(default)]
    pub client: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    pub pieces: Vec<Piece>,
    /// Spans of the EXP bar (from trackers since 22.10.2026; older ones send none).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stretches: Vec<Stretch>,
}

/// Whether the piece may go out as the market server keeps it: only on a map of the game, which
/// it then names in full (`mapnames::canonical`, "Nordfeld-H hle 2" of a German client →
/// "Nordfeld Cave 2F"); a read that is no map or fits several ("Nordfeld Cave") stays here.
pub fn full_map(p: &mut Piece) -> bool {
    match crate::mapnames::canonical(&p.map) {
        Some(m) => {
            p.map = m;
            true
        }
        None => false,
    }
}

/// The key a character goes by: the first 16 hex digits of SHA-256 over the secret of this
/// installation and the name (case aside). Without the secret nobody can tell which name it is.
pub fn char_key(secret: &str, name: &str) -> String {
    let mut h = crate::update::sha256::Sha256::new();
    h.update(secret.as_bytes());
    h.update(b"\n");
    h.update(name.trim().to_lowercase().as_bytes());
    crate::update::sha256::hex(&h.finish())[..16].to_string()
}

pub fn valid_char_key(k: &str) -> bool {
    k.len() == 16 && k.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

// ---------------------------------------------------------------------------------------
// Collecting in the tracker

struct Open {
    piece: Piece,
    /// Unix seconds of the last value added.
    touched: i64,
    /// Engine time of the last tick whose EXP seconds and kill seconds were counted: two windows
    /// under one name count the time once.
    exp_at: f64,
    kill_at: f64,
}

/// What the character's counters on one window were at the last update, to take the difference.
#[derive(Clone, Debug, PartialEq)]
struct Mark {
    map: String,
    at: f64,
    base: f64,
    kills: u64,
    kill_secs: f64,
}

/// The pieces of every character being farmed, by (character, map); closed ones wait in
/// `done` for the market thread. The engine feeds it with the same values and under the same
/// conditions as the loot and weight logs.
///
/// The counters it takes the difference of belong to one client window: for a while two windows
/// can show the same name (the character logged in on another window while the old one still
/// shows it, 16.10.2026: OnlyAutoHunt), each with counters of its own. A difference between the
/// counters of two windows is no EXP: taken by name alone, the old window's session total against
/// the new one's came to 4.4 billion EXP in one quarter hour, and "Level-Up in" of a level with
/// 88 million EXP left said 17 minutes.
#[derive(Default)]
pub struct Collector {
    open: BTreeMap<(String, String), Open>,
    /// By (character, client window).
    marks: BTreeMap<(String, isize), Mark>,
    /// Closed pieces with the character's name (it becomes a key in the market thread).
    pub done: Vec<(String, Piece)>,
    /// The class of each character (by name) as its window showed it last
    /// (`basicinfo::pixel_class`); every piece of it closed carries it. Kept across restarts by
    /// the engine (`klassen.json`).
    pub classes: BTreeMap<String, String>,
}

impl Collector {
    /// A collector that knows the characters' classes already (from the last run).
    pub fn with_classes(classes: BTreeMap<String, String>) -> Self {
        Collector { classes, ..Default::default() }
    }

    fn open_entry(&mut self, char: &str, map: &str, unix: i64) -> &mut Open {
        let o = self.open.entry((char.to_string(), map.to_string())).or_insert_with(|| Open {
            piece: Piece { map: map.to_string(), from: unix, to: unix, ..Default::default() },
            touched: unix,
            exp_at: f64::NEG_INFINITY,
            kill_at: f64::NEG_INFINITY,
        });
        o.touched = unix;
        o.piece.to = unix;
        o
    }

    fn open(&mut self, char: &str, map: &str, unix: i64) -> &mut Piece {
        &mut self.open_entry(char, map, unix).piece
    }

    /// Hunting time counted in the loot log (`dt` seconds).
    pub fn loot_time(&mut self, char: &str, map: &str, dt: f64, unix: i64) {
        if dt > 0.0 && dt <= MAX_GAP {
            self.open(char, map, unix).loot_secs += dt;
        }
    }

    /// A pickup counted in the loot log.
    pub fn pickup(&mut self, char: &str, map: &str, item: &str, amount: u32, unix: i64) {
        *self.open(char, map, unix).items.entry(item.to_string()).or_default() += amount as u64;
    }

    /// A weight change the weight log learned from.
    pub fn weight(&mut self, char: &str, map: &str, dt: f64, gain: f64, unix: i64) {
        if dt > 0.0 && dt <= MAX_GAP {
            let p = self.open(char, map, unix);
            p.weight_secs += dt;
            p.weight_gain += gain;
        }
    }

    /// The character's counters on client window `client` this tick (`now`, the same for every
    /// window of the tick): base EXP gained this session (`None` while the battle log delivers no
    /// EXP lines), all its kills and the seconds they were counted in. What grew since the last
    /// tick of the same window on the same map counts while it hunts; the seconds of a tick count
    /// once however many windows show the name.
    #[allow(clippy::too_many_arguments)]
    pub fn progress(&mut self, char: &str, client: isize, map: &str, now: f64, unix: i64, hunting: bool, base: Option<f64>, kills: u64, kill_secs: f64, level: Option<u32>, party: bool) {
        let mark = Mark { map: map.to_string(), at: now, base: base.unwrap_or(f64::NAN), kills, kill_secs };
        let prev = self.marks.insert((char.to_string(), client), mark);
        let Some(prev) = prev.filter(|p| p.map == map && hunting) else { return };
        let dt = now - prev.at;
        if dt <= 0.0 || dt > MAX_GAP {
            return;
        }
        let d_exp = base.map(|b| b - prev.base).filter(|d| d.is_finite() && *d >= 0.0);
        let d_kills = kills.checked_sub(prev.kills);
        let d_kill_secs = kill_secs - prev.kill_secs;
        if d_exp.is_none() && !(d_kills.is_some() && d_kill_secs > 0.0) {
            return;
        }
        let o = self.open_entry(char, map, unix);
        if let Some(d) = d_exp {
            if o.exp_at != now {
                o.exp_at = now;
                o.piece.exp_secs += dt;
            }
            o.piece.base_exp += d;
        }
        if let (Some(k), true) = (d_kills, d_kill_secs > 0.0 && d_kill_secs <= MAX_GAP) {
            if o.kill_at != now {
                o.kill_at = now;
                o.piece.kill_secs += d_kill_secs;
            }
            o.piece.kills += k;
        }
        if level.is_some() {
            o.piece.level = level;
        }
        o.piece.party |= party;
    }

    /// The map of the counters marked last on window `client`: what they grew by since then is
    /// on `map` (`Some`), or on no map known (`None`: dropped at the next update). The engine
    /// holds back its updates while the character's map is in doubt after a loading screen and
    /// says here where that time was spent once a map is confirmed.
    pub fn moved(&mut self, char: &str, client: isize, map: Option<&str>) {
        let key = (char.to_string(), client);
        match map {
            Some(m) => {
                if let Some(mark) = self.marks.get_mut(&key) {
                    mark.map = m.to_string();
                }
            }
            None => {
                self.marks.remove(&key);
            }
        }
    }

    /// Closes the pieces that are long enough or got nothing for a while; `all` closes every
    /// one (the tracker ends). EXP the server would not take is dropped here already.
    pub fn close(&mut self, unix: i64, all: bool) {
        let ripe: Vec<(String, String)> = self.open.iter().filter(|(_, o)| all || unix - o.piece.from >= PIECE_SECS || unix - o.touched >= IDLE_SECS).map(|(k, _)| k.clone()).collect();
        for k in ripe {
            if let Some(mut o) = self.open.remove(&k) {
                if exp_implausible(o.piece.base_exp, o.piece.exp_secs) {
                    (o.piece.base_exp, o.piece.exp_secs) = (0.0, 0.0);
                }
                if o.piece.secs() >= MIN_PIECE_SECS {
                    o.piece.class = self.classes.get(&k.0).cloned();
                    self.done.push((k.0, o.piece));
                }
            }
        }
    }

    pub fn take(&mut self) -> Vec<(String, Piece)> {
        std::mem::take(&mut self.done)
    }
}

// ---------------------------------------------------------------------------------------
// The player's own values

/// EXP and kills of one character on one map, from the pieces closed on this PC.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct OwnTotals {
    pub exp_secs: f64,
    pub base_exp: f64,
    pub kill_secs: f64,
    pub kills: u64,
    pub level: Option<u32>,
    /// Unix seconds of the newest piece.
    pub last: i64,
}

/// The base EXP and kills of the player's own characters per map (`maps-privat.json`), kept on
/// this PC whether the values are shared or not. Zeny and weight per map are in the loot and
/// weight logs already; together they make the "Privat" view of the maps, which never mixes
/// with what other players share.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct OwnMaps {
    /// Map -> character -> totals.
    pub maps: BTreeMap<String, BTreeMap<String, OwnTotals>>,
}

pub const OWN_FILE: &str = "maps-privat.json";

impl OwnMaps {
    pub fn load(path: &Path) -> Self {
        crate::config::load_json_or_keep(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::config::save_json(path, self)
    }

    pub fn add(&mut self, char: &str, p: &Piece) {
        let t = self.maps.entry(p.map.clone()).or_default().entry(char.to_string()).or_default();
        t.exp_secs += p.exp_secs;
        t.base_exp += p.base_exp;
        t.kill_secs += p.kill_secs;
        t.kills += p.kills;
        if p.level.is_some() {
            t.level = p.level;
        }
        t.last = t.last.max(p.to);
    }

    /// Takes the EXP of a piece added earlier out again (a piece with EXP the server would not
    /// take, see `pace::PaceLog::drop_implausible`).
    pub fn take_back(&mut self, char: &str, map: &str, exp_secs: f64, base_exp: f64) {
        if let Some(t) = self.maps.get_mut(map).and_then(|m| m.get_mut(char)) {
            t.exp_secs = (t.exp_secs - exp_secs).max(0.0);
            t.base_exp = (t.base_exp - base_exp).max(0.0);
        }
    }

    /// Base EXP and kills per hour and character on a map (all own characters together), once
    /// `MIN_SECS` of each were measured; the median level; the newest piece.
    pub fn rates(&self, map: &str) -> (Option<f64>, Option<f64>, Option<u32>, i64) {
        let Some(chars) = self.maps.get(map) else { return (None, None, None, 0) };
        let sum = |f: fn(&OwnTotals) -> (f64, f64)| {
            let (v, secs) = chars.values().map(f).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
            (secs >= MIN_SECS).then(|| v / secs * 3600.0)
        };
        let levels: Vec<f64> = chars.values().filter_map(|t| t.level).map(|l| l as f64).collect();
        (sum(|t| (t.base_exp, t.exp_secs)), sum(|t| (t.kills as f64, t.kill_secs)), median_f(levels).map(|l| l.round() as u32), chars.values().map(|t| t.last).max().unwrap_or(0))
    }

    /// Forgets a map (its data was reset in the "Zeny" page).
    pub fn reset_map(&mut self, map: &str) {
        self.maps.remove(map);
    }

    pub fn reset_all(&mut self) {
        self.maps.clear();
    }

    /// Gives maps their full names (see `LootLog::rename_maps`), adding up each character's
    /// totals under both. Returns whether anything changed.
    pub fn rename_maps(&mut self, full: impl Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        let names: Vec<String> = self.maps.keys().cloned().collect();
        for old in names {
            let Some(new) = full(&old).filter(|n| *n != old) else { continue };
            let from = self.maps.remove(&old).unwrap_or_default();
            let into = self.maps.entry(new).or_default();
            for (char, f) in from {
                let t = into.entry(char).or_default();
                t.exp_secs += f.exp_secs;
                t.base_exp += f.base_exp;
                t.kill_secs += f.kill_secs;
                t.kills += f.kills;
                t.level = t.level.or(f.level);
                t.last = t.last.max(f.last);
            }
            changed = true;
        }
        changed
    }
}

// ---------------------------------------------------------------------------------------
// Waiting for the server

/// Pieces and spans of the EXP bar waiting for the server; kept in `maps-warteschlange.json`
/// across restarts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Queue {
    pub pending: Vec<Piece>,
    pub stretches: Vec<Stretch>,
}

impl Queue {
    pub fn load(path: &Path) -> Self {
        crate::config::load_json_or_keep(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::config::save_json(path, self)
    }

    pub fn add(&mut self, p: Piece) {
        self.pending.push(p);
        if self.pending.len() > MAX_PENDING {
            let over = self.pending.len() - MAX_PENDING;
            self.pending.drain(..over);
        }
    }

    pub fn add_stretch(&mut self, s: Stretch) {
        self.stretches.push(s);
        if self.stretches.len() > MAX_PENDING_STRETCHES {
            let over = self.stretches.len() - MAX_PENDING_STRETCHES;
            self.stretches.drain(..over);
        }
    }

    pub fn prune(&mut self, unix: i64) {
        self.pending.retain(|p| unix - p.to < MAX_AGE_SECS - 3600);
        self.stretches.retain(|s| unix - s.to < MAX_AGE_SECS - 3600);
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.stretches.is_empty()
    }

    pub fn batch(&self) -> &[Piece] {
        &self.pending[..self.pending.len().min(MAX_PIECES)]
    }

    pub fn stretch_batch(&self) -> &[Stretch] {
        &self.stretches[..self.stretches.len().min(MAX_STRETCHES)]
    }

    /// The first `pieces` pieces and `stretches` spans reached the server (or it refused them).
    pub fn sent(&mut self, pieces: usize, stretches: usize) {
        self.pending.drain(..pieces.min(self.pending.len()));
        self.stretches.drain(..stretches.min(self.stretches.len()));
    }

    pub fn clear(&mut self) {
        self.pending.clear();
        self.stretches.clear();
    }
}

// ---------------------------------------------------------------------------------------
// The ranking

/// One map of the ranking: medians over the characters that farmed it (per hour and
/// character), with how much data stands behind them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapRank {
    pub map: String,
    /// Characters and installations (players) with data on the map.
    pub chars: u32,
    pub players: u32,
    /// Hours of hunting measured there, all characters together.
    pub hours: f64,
    /// Median base level of the characters.
    pub level: Option<u32>,
    /// Loot at NPC prices, and at the prices the question asked for (the asking tracker's "Zeny"
    /// page: own price, market price when chosen and known, NPC price with Overcharge when
    /// chosen; without them market prices where known, else NPC; `PriceBook::query`).
    pub zeny_npc_per_h: Option<f64>,
    pub zeny_market_per_h: Option<f64>,
    pub weight_per_h: Option<f64>,
    pub exp_per_h: Option<f64>,
    pub kills_per_h: Option<f64>,
    /// Unix seconds of the newest data.
    pub last: i64,
    /// The characters behind the medians, the most Zeny per hour first (at most `MAX_POINTS`):
    /// which classes make how much there. Empty in the own view and from servers before 1.3.125.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<CharPoint>,
}

/// Characters listed per map at most ([`MapRank::points`]).
pub const MAX_POINTS: usize = 50;

/// One character behind a map's ranking row: its level and class and what it made there per
/// hour. Nothing that tells who it is or which player's it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CharPoint {
    pub level: Option<u32>,
    /// `None` where no piece of it named one (its window never showed it, trackers before 1.3.125).
    pub class: Option<String>,
    /// Its loot at the prices asked for (as the ranking's `zeny_market_per_h`), its base EXP and
    /// kills, each per hour; `None` with less than `MIN_SECS` of it measured.
    pub zeny_per_h: Option<f64>,
    pub exp_per_h: Option<f64>,
    pub kills_per_h: Option<f64>,
    /// Hours measured on the map.
    pub hours: f64,
    /// It shared EXP with a party there (its EXP and kills are then a party's share).
    pub party: bool,
}

/// An item farmed on a map: how many come per hour of hunting (all characters together) and
/// what they are worth.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapItem {
    pub item: String,
    pub amount: u64,
    pub per_h: f64,
    pub npc: u64,
    /// Its market price where the market knows it, whether it counts or not.
    pub market: Option<u64>,
    /// Value per hour at the prices asked for (see `MapRank::zeny_market_per_h`).
    pub zeny_per_h: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapDetail {
    pub rank: MapRank,
    pub items: Vec<MapItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RankingReply {
    pub maps: Vec<MapRank>,
    pub days: u32,
}

/// One character's totals on one map, from which the ranking is made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CharTotals {
    pub player: String,
    pub level: Option<u32>,
    /// The class its newest piece on the map named.
    pub class: Option<String>,
    /// One of its pieces there shared EXP with a party.
    pub party: bool,
    pub secs: f64,
    pub loot_secs: f64,
    pub zeny_npc: f64,
    pub zeny_market: f64,
    pub weight_secs: f64,
    pub weight_gain: f64,
    pub exp_secs: f64,
    pub base_exp: f64,
    pub kill_secs: f64,
    pub kills: f64,
    pub last: i64,
}

fn median_f(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

/// The ranking row of a map from the totals of its characters.
pub fn rank(map: &str, chars: &[CharTotals]) -> MapRank {
    let rate = |value: fn(&CharTotals) -> (f64, f64)| median_f(chars.iter().map(value).filter(|(_, s)| *s >= MIN_SECS).map(|(v, s)| v / s * 3600.0).collect());
    let mut players: Vec<&str> = chars.iter().map(|c| c.player.as_str()).collect();
    players.sort_unstable();
    players.dedup();
    let levels: Vec<f64> = chars.iter().filter_map(|c| c.level).map(|l| l as f64).collect();
    let per_h = |v: f64, secs: f64| (secs >= MIN_SECS).then(|| v / secs * 3600.0);
    let mut points: Vec<CharPoint> = chars
        .iter()
        .map(|c| CharPoint {
            level: c.level,
            class: c.class.clone(),
            zeny_per_h: per_h(c.zeny_market, c.loot_secs),
            exp_per_h: per_h(c.base_exp, c.exp_secs),
            kills_per_h: per_h(c.kills, c.kill_secs),
            hours: c.secs / 3600.0,
            party: c.party,
        })
        .collect();
    points.sort_by(|a, b| match (a.zeny_per_h, b.zeny_per_h) {
        (Some(x), Some(y)) => y.total_cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b.hours.total_cmp(&a.hours),
    });
    points.truncate(MAX_POINTS);
    MapRank {
        map: map.to_string(),
        chars: chars.len() as u32,
        players: players.len() as u32,
        hours: chars.iter().map(|c| c.secs).sum::<f64>() / 3600.0,
        level: median_f(levels).map(|l| l.round() as u32),
        zeny_npc_per_h: rate(|c| (c.zeny_npc, c.loot_secs)),
        zeny_market_per_h: rate(|c| (c.zeny_market, c.loot_secs)),
        weight_per_h: rate(|c| (c.weight_gain, c.weight_secs)),
        exp_per_h: rate(|c| (c.base_exp, c.exp_secs)),
        kills_per_h: rate(|c| (c.kills, c.kill_secs)),
        last: chars.iter().map(|c| c.last).max().unwrap_or(0),
        points,
    }
}

/// One class among the characters of a map ([`by_class`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClassRow {
    /// `None`: the characters whose class is not known.
    pub class: Option<String>,
    pub chars: u32,
    /// The median over its characters with a rate.
    pub zeny_per_h: Option<f64>,
    pub exp_per_h: Option<f64>,
}

/// The characters of a map by class: how many of each, and the median of their Zeny and EXP per
/// hour (over those with a rate), the most Zeny first; the characters without a class last.
pub fn by_class(points: &[CharPoint]) -> Vec<ClassRow> {
    let mut groups: BTreeMap<Option<&str>, Vec<&CharPoint>> = BTreeMap::new();
    for p in points {
        groups.entry(p.class.as_deref()).or_default().push(p);
    }
    let mut rows: Vec<ClassRow> = groups
        .into_iter()
        .map(|(class, ps)| ClassRow {
            class: class.map(String::from),
            chars: ps.len() as u32,
            zeny_per_h: median_f(ps.iter().filter_map(|p| p.zeny_per_h).collect()),
            exp_per_h: median_f(ps.iter().filter_map(|p| p.exp_per_h).collect()),
        })
        .collect();
    rows.sort_by(|a, b| {
        a.class.is_none().cmp(&b.class.is_none()).then_with(|| match (a.zeny_per_h, b.zeny_per_h) {
            (Some(x), Some(y)) => y.total_cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b.chars.cmp(&a.chars),
        })
    });
    rows
}

/// Best maps first: by Zeny/h at the prices asked for, maps still without a rate last (most data
/// first among them).
pub fn sort_ranking(maps: &mut [MapRank]) {
    maps.sort_by(|a, b| {
        let za = a.zeny_market_per_h.or(a.zeny_npc_per_h);
        let zb = b.zeny_market_per_h.or(b.zeny_npc_per_h);
        match (za, zb) {
            (Some(x), Some(y)) => y.total_cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b.hours.total_cmp(&a.hours),
        }
        .then_with(|| a.map.cmp(&b.map))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_hide_the_name_but_stay_the_same() {
        let a = char_key("geheim", "Khabib");
        assert!(valid_char_key(&a));
        assert_eq!(a, char_key("geheim", " khabib "));
        assert_ne!(a, char_key("anderes", "Khabib"));
        assert_ne!(a, char_key("geheim", "OnlySage"));
        assert!(!valid_char_key("Khabib"));
        assert!(!valid_char_key(&a.to_uppercase()));
    }

    /// A piece goes out only on a map of the game, under its full name.
    #[test]
    fn pieces_go_out_only_on_a_map_of_the_game() {
        for (read, full) in [("Nordfeld-H hle 2", "Nordfeld Cave 2F"), ("Sograt-W ste", "Sograt Desert"), ("Northern Cave Lu", "Northern Cave Luanda"), ("Sograt Desert", "Sograt Desert"), ("Westh hle Karu", "Western Cave Karu")] {
            let mut p = Piece { map: read.into(), ..Default::default() };
            assert!(full_map(&mut p), "{read}");
            assert_eq!(p.map, full);
        }
        // No map, or one name for two (the floor of the German "Nordfeld-Höhle" read as "l"
        // and dropped, 16.10.2026).
        for read in ["Nordfeld-H hle", "Nordfeld Cave", "Proht a Market S", ""] {
            assert!(!full_map(&mut Piece { map: read.into(), ..Default::default() }), "{read}");
        }
    }

    #[test]
    fn pieces_take_what_grew_while_hunting() {
        let mut c = Collector::default();
        let t0 = 1_800_000_000;
        // First tick: only the mark.
        c.progress("Anna", 1, "Prontera Field", 0.0, t0, true, Some(1000.0), 10, 100.0, Some(60), false);
        for i in 1..=60 {
            let now = i as f64 * 5.0;
            c.progress("Anna", 1, "Prontera Field", now, t0 + i * 5, true, Some(1000.0 + i as f64 * 500.0), 10 + i as u64, 100.0 + now, Some(60), false);
            c.loot_time("Anna", "Prontera Field", 5.0, t0 + i * 5);
        }
        c.pickup("Anna", "Prontera Field", "Jellopy", 7, t0 + 300);
        c.weight("Anna", "Prontera Field", 300.0, 12.0, t0 + 300); // gap too long: not counted
        c.weight("Anna", "Prontera Field", 60.0, 12.0, t0 + 300);
        // Autohunt off: nothing counts, and the next tick starts from the new mark.
        c.progress("Anna", 1, "Prontera Field", 305.0, t0 + 305, false, Some(99_000.0), 500, 405.0, Some(60), false);
        c.progress("Anna", 1, "Prontera Field", 310.0, t0 + 310, true, Some(99_100.0), 501, 410.0, Some(61), true);
        c.close(t0 + 310, false);
        assert!(c.done.is_empty(), "not ripe yet");
        // The class her window showed last goes with the piece.
        c.classes.insert("Anna".into(), "Acolyte".into());
        c.classes.insert("Anna".into(), "Priest".into());
        c.close(t0 + PIECE_SECS, false);
        let done = c.take();
        assert_eq!(done.len(), 1);
        let (name, p) = &done[0];
        assert_eq!(name, "Anna");
        assert_eq!(p.map, "Prontera Field");
        assert_eq!((p.exp_secs, p.base_exp), (305.0, 30_100.0));
        assert_eq!((p.kill_secs, p.kills), (305.0, 61));
        assert_eq!(p.loot_secs, 300.0);
        assert_eq!(p.items.get("Jellopy"), Some(&7));
        assert_eq!((p.weight_secs, p.weight_gain), (60.0, 12.0));
        assert_eq!((p.level, p.party), (Some(61), true));
        assert_eq!(p.class.as_deref(), Some("Priest"));
        assert_eq!((p.from, p.to), (t0 + 5, t0 + 310));
        // Sent as "class", left out while not known (as a server before it reads it).
        let json = serde_json::to_value(p).unwrap();
        assert_eq!(json["class"], "Priest");
        let none = serde_json::to_value(Piece::default()).unwrap();
        assert!(none.get("class").is_none());
        assert_eq!(serde_json::from_value::<Piece>(none).unwrap().class, None);
    }

    #[test]
    fn a_map_change_or_a_new_session_starts_over() {
        let mut c = Collector::default();
        let t = 1_800_000_000;
        c.progress("Bert", 1, "A", 0.0, t, true, Some(0.0), 0, 0.0, None, false);
        // Another map: no difference taken across.
        c.progress("Bert", 1, "B", 5.0, t + 5, true, Some(5000.0), 5, 5.0, None, false);
        // The session restarted: its counters went down.
        c.progress("Bert", 1, "B", 10.0, t + 10, true, Some(10.0), 6, 10.0, None, false);
        // The battle log stopped delivering EXP: kills still count.
        c.progress("Bert", 1, "B", 15.0, t + 15, true, None, 7, 15.0, None, false);
        c.close(t + 15, true);
        let done = c.take();
        // Only 10 s of kills: below the minimum, not sent.
        assert!(done.is_empty());
    }

    /// 16.10.2026, 07:55: OnlyAutoHunt logged in on a second window while the old one still
    /// showed the name, with its session total of the night. Every tick the engine goes through
    /// the windows in another order (`Engine::run` rotates them).
    #[test]
    fn two_windows_under_one_name_count_only_what_each_gained() {
        let mut c = Collector::default();
        let t = 1_792_130_100;
        let n = 1200;
        for i in 0..n {
            let now = i as f64 * 0.75;
            let unix = t + (now as i64);
            let order: [isize; 2] = if (i / 5) % 2 == 0 { [1, 2] } else { [2, 1] };
            for w in order {
                // Window 1: the old one, its counters stand. Window 2: the new one, from 0.
                let (base, kills, kill_secs) = if w == 1 { (51_000_000.0, 9000, 40_000.0) } else { (1500.0 * i as f64, 9000 + i as u64 / 10, now) };
                c.progress("OnlyAutoHunt", w, "Nordfeld Cave 2F", now, unix, true, Some(base), kills, kill_secs, Some(63), false);
            }
        }
        c.close(t + PIECE_SECS, false);
        let done = c.take();
        assert_eq!(done.len(), 1);
        let p = &done[0].1;
        // Only window 2's gains, and the time once.
        assert_eq!(p.base_exp, 1500.0 * (n - 1) as f64);
        assert!((p.exp_secs - 0.75 * (n - 1) as f64).abs() < 1e-6, "{}", p.exp_secs);
        assert_eq!(p.kills, (n as u64 - 1) / 10);
        assert!((p.kill_secs - 0.75 * (n - 1) as f64).abs() < 1e-6, "{}", p.kill_secs);
    }

    #[test]
    fn exp_the_server_would_not_take_is_not_kept() {
        assert!(exp_implausible(4_395_408_749.8, 880.6));
        assert!(!exp_implausible(1_839_594.0, 901.0));
        assert!(exp_implausible(10.0, 0.5) && exp_implausible(10.0, 0.0) && !exp_implausible(0.0, 0.0));
        let mut c = Collector::default();
        let t = 1_800_000_000;
        for i in 0..=120 {
            let now = i as f64 * 5.0;
            // One read of 5 billion in the middle.
            let base = if i < 60 { i as f64 * 2000.0 } else { 5e9 + i as f64 * 2000.0 };
            c.progress("Anna", 1, "Map", now, t + i * 5, true, Some(base), i as u64, now, Some(60), false);
        }
        c.close(t + PIECE_SECS, false);
        let done = c.take();
        let p = &done[0].1;
        assert_eq!((p.base_exp, p.exp_secs), (0.0, 0.0));
        assert_eq!((p.kills, p.kill_secs), (120, 600.0), "the kills stay");
    }

    #[test]
    fn idle_pieces_close_and_short_ones_are_dropped() {
        let mut c = Collector::default();
        let t = 1_800_000_000;
        for i in 0..30 {
            c.loot_time("Zora", "Map", 5.0, t + i * 5);
        }
        c.loot_time("Kurz", "Map", 5.0, t);
        c.close(t + 150 + IDLE_SECS, false);
        let done = c.take();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].0, "Zora");
        assert_eq!(done[0].1.loot_secs, 150.0);
    }

    #[test]
    fn own_values_add_up_per_map() {
        let mut own = OwnMaps::default();
        let p = |exp: f64, kills: u64, secs: f64, level: u32, to: i64| Piece { map: "Map".into(), exp_secs: secs, base_exp: exp, kill_secs: secs, kills, level: Some(level), to, ..Default::default() };
        own.add("Anna", &p(1_000_000.0, 100, 300.0, 60, 10));
        assert_eq!(own.rates("Map").0, None, "too little time yet");
        own.add("Anna", &p(1_000_000.0, 100, 300.0, 61, 20));
        own.add("Bert", &p(4_000_000.0, 400, 600.0, 80, 15));
        let (exp, kills, level, last) = own.rates("Map");
        assert_eq!(exp, Some(6_000_000.0 / 1200.0 * 3600.0));
        assert_eq!(kills, Some(600.0 / 1200.0 * 3600.0));
        assert_eq!((level, last), (Some(71), 20));
        assert_eq!(own.rates("Other"), (None, None, None, 0));
        // A piece taken back: its EXP and time, not its kills.
        own.take_back("Bert", "Map", 600.0, 4_000_000.0);
        let (exp, kills, _, _) = own.rates("Map");
        assert_eq!((exp, kills), (Some(2_000_000.0 / 600.0 * 3600.0), Some(600.0 / 1200.0 * 3600.0)));
        own.take_back("Nobody", "Map", 1.0, 1.0);
        own.reset_map("Map");
        assert!(own.maps.is_empty());
    }

    fn ct(player: &str, zeny: f64, loot_secs: f64, level: u32) -> CharTotals {
        CharTotals { player: player.into(), level: Some(level), secs: loot_secs, loot_secs, zeny_npc: zeny, zeny_market: zeny * 2.0, weight_secs: loot_secs, weight_gain: zeny / 100.0, ..Default::default() }
    }

    #[test]
    fn the_ranking_takes_the_median_of_the_characters() {
        let chars = vec![ct("p1", 100_000.0, 3600.0, 60), ct("p1", 300_000.0, 3600.0, 70), ct("p2", 50_000.0, 1800.0, 80), ct("p3", 9e9, 300.0, 90)];
        let r = rank("Map", &chars);
        assert_eq!((r.chars, r.players), (4, 3));
        // The last one has too little time to count; the others: 100k, 300k, 100k per hour.
        assert_eq!(r.zeny_npc_per_h, Some(100_000.0));
        assert_eq!(r.zeny_market_per_h, Some(200_000.0));
        assert_eq!(r.weight_per_h, Some(1000.0));
        assert_eq!(r.exp_per_h, None);
        assert_eq!(r.level, Some(75));
        assert!((r.hours - 2.5833).abs() < 0.001);
        // Every character behind it, the most Zeny per hour first; too little time, no rate.
        let points: Vec<(Option<u32>, Option<f64>)> = r.points.iter().map(|p| (p.level, p.zeny_per_h)).collect();
        assert_eq!(points, [(Some(70), Some(600_000.0)), (Some(60), Some(200_000.0)), (Some(80), Some(200_000.0)), (Some(90), None)]);
    }

    #[test]
    fn the_classes_compare_by_their_median() {
        let p = |class: Option<&str>, zeny: Option<f64>, exp: Option<f64>| CharPoint { class: class.map(String::from), zeny_per_h: zeny, exp_per_h: exp, ..Default::default() };
        let points = [
            p(Some("Priest"), Some(1e6), Some(4e6)),
            p(None, Some(9e6), None),
            p(Some("Sage"), Some(2e6), None),
            p(Some("Priest"), Some(3e6), Some(2e6)),
            p(Some("Priest"), None, None),
            p(Some("Monk"), None, Some(1e6)),
        ];
        let rows = by_class(&points);
        let got: Vec<(Option<&str>, u32, Option<f64>, Option<f64>)> = rows.iter().map(|r| (r.class.as_deref(), r.chars, r.zeny_per_h, r.exp_per_h)).collect();
        assert_eq!(
            got,
            [(Some("Priest"), 3, Some(2e6), Some(3e6)), (Some("Sage"), 1, Some(2e6), None), (Some("Monk"), 1, None, Some(1e6)), (None, 1, Some(9e6), None)]
        );
    }

    #[test]
    fn maps_without_a_rate_go_last() {
        let m = |name: &str, z: Option<f64>, hours: f64| MapRank { map: name.into(), zeny_market_per_h: z, hours, ..Default::default() };
        let mut v = vec![m("a", None, 1.0), m("b", Some(10.0), 1.0), m("c", Some(30.0), 0.5), m("d", None, 3.0)];
        sort_ranking(&mut v);
        let names: Vec<&str> = v.iter().map(|m| m.map.as_str()).collect();
        assert_eq!(names, ["c", "b", "d", "a"]);
    }
}
