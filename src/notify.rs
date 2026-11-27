//! Notifications about a character: weight thresholds, death, autohunt stopped, cards and chosen
//! items found.
//! Decided by a small state machine per character from the same observations the tracker shows
//! (pixels and OCR only). The engine feeds it and forwards the events; [`Gate`] decides which of
//! them go out as Telegram messages (switches, muted characters, cooldown). The network part is
//! in [`crate::telegram`].

use crate::config::TelegramConfig;
use crate::hits::Hit;
use crate::hud::AutoHunt;
use crate::lobby::Lobby;
use crate::statusicons::Cc;
use crate::util::fmt_int;
use crate::vitals::Vital;
use crate::{tr, trf};
use std::collections::{HashMap, VecDeque};

/// Weight shares (in %) that send a message when crossed from below, unless set otherwise.
pub const WEIGHT_STEPS: [u8; 2] = [50, 65];
/// From this weight share (in %) the game stops the natural HP and SP regeneration (the player,
/// 16.10.2026: above 70 % "hört SP/HP reg auf"); a weight message at or above it says so.
pub const REGEN_STOP_PCT: u32 = 70;

/// Whether `cur` of `max` weight is at or above [`REGEN_STOP_PCT`].
pub fn regen_stopped(cur: u32, max: u32) -> bool {
    max > 0 && cur as u64 * 100 >= REGEN_STOP_PCT as u64 * max as u64
}
/// Points below a threshold the weight has to fall (storage run) before the next crossing counts.
pub const REARM_POINTS: f64 = 5.0;
/// Two weight reads further apart than this do not confirm each other.
pub const WEIGHT_CONFIRM_GAP: f64 = 120.0;
/// Seconds autohunt has to stay off after running before it counts as stopped (the icon
/// flickers during teleports and loading screens).
pub const AUTOHUNT_OFF_SECS: f64 = 60.0;
/// Autohunt read off for the first time, and the player pressed a key or used the mouse on its
/// window since the last read that showed it on (or this much before it, the icon changes a
/// moment after the click): clicked off by hand, which is no stop to report.
pub const PLAYER_OFF_MARGIN: f64 = 3.0;
/// RO Zero shows a dead character with HP 0 or 1 ("1 / 2781"): at most this many HP read count
/// as dead HP. 0 is a death at once; 1 also shows on a living character for a moment, so it is
/// a death only with the EXP bar falling (the death penalty) since the last living HP read.
pub const HP_DEAD_MAX: u32 = 1;
/// A client window that vanished while its character hunted: seconds it has to stay gone.
pub const GONE_SECS: f64 = 15.0;
/// HP, SP and monster counts are kept this long; a death looks back this far for the moment the
/// character was still healthy, and this far for the monsters fighting it.
pub const CAUSE_WINDOW: f64 = 120.0;
pub const CAUSE_LOOKBACK: f64 = 90.0;
pub const MOB_LOOKBACK: f64 = 15.0;
/// A death looks back this far for the hits the battle log named and for control states (Stun
/// and the like) seen on the character: what killed it, not what it fought a minute before.
pub const HIT_LOOKBACK: f64 = 10.0;
pub const CC_LOOKBACK: f64 = 20.0;
/// A control state seen this close before the death lasted until it (the next look found the
/// character dead).
const CC_UNTIL_DEATH: f64 = 1.6;
/// Monsters named one by one in a death's hits; the others are counted.
const HIT_NAMES: usize = 4;
/// An open incident is reported again after these waits (10 min, then 20 more, then hourly).
pub const REMIND_FIRST: f64 = 610.0;
pub const REMIND_SECOND: f64 = 1200.0;
pub const REMIND_LATER: f64 = 3600.0;
/// Dead and then in a town, this many map cells or more from where it was first seen there: it
/// walks, someone looks after it (`CharWatch::stands_at`).
pub const WALKED_CELLS: u16 = 3;
/// No EXP and no loot this long after at least `STEADY_SECS` of steady progress: a message. For
/// a character whose signs of progress come rarely, `NO_PROGRESS_GAPS` times the median gap
/// between its last `PROGRESS_SIGNS` signs, if that is longer (see `CharWatch::quiet_limit`).
pub const NO_PROGRESS_SECS: f64 = 300.0;
const NO_PROGRESS_GAPS: f64 = 6.0;
const PROGRESS_SIGNS: usize = 30;
/// An incident shorter than this ends without an "all green" message.
const RESOLVED_MIN: f64 = 60.0;
pub const STEADY_SECS: f64 = 900.0;
/// How long a card find stays visible in the overview.
pub const CARD_SHOW_SECS: f64 = 600.0;
/// At most one Telegram message per character and kind within this time.
pub const COOLDOWN_SECS: f64 = 600.0;

/// "2 h 10 min", "45 min" for messages.
pub fn duration_words(secs: f64) -> String {
    let m = (secs / 60.0).round() as u64;
    if m >= 60 {
        format!("{} h {} min", m / 60, m % 60)
    } else {
        format!("{} min", m.max(1))
    }
}

/// A weight share as "61 %" (English: "61%") for the overview.
fn pct0(share: f64) -> String {
    if crate::i18n::lang() == crate::i18n::Lang::En {
        format!("{:.0}%", share * 100.0)
    } else {
        format!("{:.0} %", share * 100.0)
    }
}

/// The switches on the settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    /// The first and the second weight warning (50 % and 65 % unless set otherwise).
    Weight55,
    Weight66,
    DeadOrStopped,
    Card,
    /// One of the items the player chose on the settings page was picked up (see
    /// `TelegramConfig::items_msg`).
    Item,
    /// No EXP and no loot for a while after a long steady run.
    NoProgress,
    /// The storage run planned for all characters is near.
    Plan,
    /// A character's SP or heal potions or its elemental converters run out.
    Pots,
    /// A hunting character's inventory is closed or not on the potion tab: nothing is counted.
    Inventory,
    /// The game announced an MVP (appeared, defeated, the boss alarm's time) or one is due soon
    /// (see `mvp`): for all characters, not one.
    Mvp,
    /// One of the characters meets a mini boss (see `miniboss`): one switch for all characters.
    Miniboss,
}

/// Towns of Ragnarok Zero Global as the map-name box shows them (the client's map name table),
/// with the short name used in messages. A dead character respawns at its save point, which is
/// always next to a Kafra in one of these.
const ZERO_TOWNS: [(&str, &str); 13] = [
    ("Prontera", "Prontera"),
    ("Izlude", "Izlude, the Satellite City"),
    ("Geffen", "Geffen, the City of Magic"),
    ("Payon", "Payon, the Mountain Village"),
    ("Payon Archer Village", "Payon Archer Village"),
    ("Morroc", "Morroc, the Desert City"),
    ("Morroc Ruins", "Morroc Ruins"),
    ("Alberta", "Alberta, the Port City"),
    ("Al De Baran", "Al De Baran, the Border City"),
    ("Comodo", "Comodo, the Beach Town"),
    ("Lutie", "Lutie, the Snow Village"),
    ("Umbala", "Utan Tribe's Village, Umbala"),
    ("Nordfeld", "Nordfeld"),
];

/// Towns of the main game that later episodes may bring; their box text is expected as the
/// bare name or "<Town>, the <description>" like the towns above.
const LATER_TOWNS: [&str; 29] = [
    "Juno",
    "Yuno",
    "Einbroch",
    "Einbech",
    "Lighthalzen",
    "Hugel",
    "Rachel",
    "Veins",
    "Amatsu",
    "Kunlun",
    "Gonryun",
    "Louyang",
    "Ayothaya",
    "Niflheim",
    "Moscovia",
    "Brasilis",
    "Dewata",
    "Malangdo",
    "Port Malaya",
    "Eclage",
    "Rockridge",
    "Lasagna",
    "Mora",
    "El Dicastes",
    "Splendide",
    "Manuk",
    "Midgard Camp",
    "Jawaii",
    "Xmas",
];

/// Lower-case letters and digits only.
fn key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// `key` with the usual OCR look-alikes merged.
fn loose(k: &str) -> String {
    k.replace("rn", "m")
        .chars()
        .map(|c| match c {
            '1' | 'i' | '|' => 'l',
            '0' => 'o',
            c => c,
        })
        .collect()
}

/// The town a map name read by OCR stands for (short name), if it is one. The box cuts long
/// names ("Comodo the Bea") and OCR slips a letter now and then; farm maps that start with a
/// town's name ("Nordfeld Cave 2F", "Prontera Field") are no town.
pub fn town_of(map: &str) -> Option<&'static str> {
    let k = key(map);
    if k.len() < 4 {
        return None;
    }
    // Floor numbers mark dungeons; 0 and 1 may be OCR slips of o and l.
    let digits = loose(&k).chars().any(|c| c.is_ascii_digit());
    let close = |full: &str| {
        // One or two OCR slips in what was read of the name (towns carry no floor numbers).
        if digits || k.len() < 6 {
            return false;
        }
        let (a, b) = (loose(&k), loose(full));
        let cut: String = b.chars().take(a.chars().count()).collect();
        let target = if b.len() > a.len() { cut } else { b };
        strsim::normalized_levenshtein(&a, &target) >= 0.85
    };
    for (short, full) in ZERO_TOWNS {
        let fk = key(full);
        if k == fk || (k.len() >= 6 && fk.starts_with(&k)) || close(&fk) {
            return Some(short);
        }
    }
    for town in LATER_TOWNS {
        let tk = key(town);
        if k == tk || k.starts_with(&format!("{}the", tk)) || (k.len() >= 6 && tk.starts_with(&k)) || close(&tk) {
            return Some(town);
        }
    }
    None
}

/// Whether a picked-up item is a card ("Poring Card"). A name that matched a known item (`known`,
/// from the price list) counts by that name; an unknown one by its last word: "Card", or "Card"
/// with one OCR slip ("Carcl", "Gard"). Names that merely contain "card" ("Black Keycard",
/// "Angelic Cardigan", "Lost Card1") are no card. Returns the name to show.
pub fn card_name(raw: &str, known: Option<&str>) -> Option<String> {
    if let Some(k) = known {
        return k.to_lowercase().ends_with(" card").then(|| k.to_string());
    }
    let name = raw.trim().trim_end_matches(|c: char| !c.is_alphanumeric());
    let words: Vec<&str> = name.split_whitespace().collect();
    if words.len() < 2 || key(words[..words.len() - 1].concat().as_str()).len() < 2 {
        return None;
    }
    let last = key(words[words.len() - 1]);
    let last = match last.strip_suffix("cl") {
        Some(head) => format!("{}d", head),
        None => last,
    };
    let slip = last.len() == 4
        && last.ends_with('d')
        && matches!(last.chars().next(), Some('c' | 'g' | 'e'))
        && strsim::levenshtein(&last, "card") <= 1;
    (last == "card" || slip).then(|| {
        let head = words[..words.len() - 1].join(" ");
        format!("{} Card", head)
    })
}

/// Why a character no longer hunts: one message per incident, re-armed when it hunts again.
#[derive(Clone, Debug, PartialEq)]
pub enum Incident {
    /// Changed from a farm map into a town: respawned at its save point. `full` holds the weight
    /// share when the inventory was full before (then it may also have gone to town on purpose).
    Town { town: String, from: String, full: Option<f64> },
    /// Left the farm map while hunting and autohunt is off on the new map (not a town): it
    /// respawned at a save point outside a town, or was moved by hand.
    Respawn { map: String, from: String },
    /// The HUD shows 0 HP.
    HpZero,
    /// Autohunt was on and has been off since then.
    AutohuntOff { since: f64 },
    /// The client lost the connection (its box stands on the picture), or it hangs (Windows
    /// counts its window as not responding).
    Disconnected,
    Frozen,
    /// The client window closed while the character hunted (crash or closed).
    Closed,
    /// No EXP and no loot since `since`, after a long steady run before. `max_level`: on the
    /// game's highest level, where no EXP comes: no loot and no walking seen.
    NoProgress { since: f64, max_level: bool },
    /// Out of the game while autohunt ran, not by the player's hand: the client shows a lobby
    /// screen (`kind`: login or server list, character select, or not told by its words).
    LeftGame { kind: Lobby },
}

/// Where a character thrown out of the game stands now.
fn left_words(kind: Lobby) -> &'static str {
    match kind {
        Lobby::Login => tr!("aus dem Spiel geworfen, der Client steht beim Login"),
        Lobby::CharSelect => tr!("ausgeloggt, steht in der Char-Auswahl"),
        Lobby::Unknown => tr!("nicht mehr im Spiel"),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// `step`: 0 for the first warning, 1 for the second; `full_in`: seconds until the
    /// inventory counts as full, when known; `no_loot`: it hunts but its inventory does not get
    /// full: it picks nothing up, or only now and then (`rare_loot`, a pickup within the last
    /// day: an autohunt that picks up cards only, say). `pots`: in pots mode, the weight of the
    /// autopot's potions in `cur`; the step was crossed by the weight without them.
    Weight { step: u8, pct: u8, cur: u32, max: u32, full_in: Option<f64>, no_loot: bool, rare_loot: bool, pots: Option<u32> },
    Incident(Incident),
    Card(String),
    /// One of the items chosen for messages was picked up (not a card: that is `Card`).
    Item(String),
    /// Reminder of the next storage run (the full text).
    Plan(String),
    /// SP potions (`hp`: heal potions) left (0: all used up) and how long they last.
    Pots { hp: bool, count: u32, left: Option<f64> },
    /// The elemental converters autohunt uses: how many are left (0: all used up) and how long
    /// they last.
    Converter { count: u32, left: Option<f64> },
    /// The arrows on the shortcut bar: how many are left (0: all used up) and how long they last.
    Arrows { count: u32, left: Option<f64> },
    /// The incident `was`, open since `since`, is over: hunting again, all green.
    Resolved { was: Incident, since: f64 },
    /// The inventory of a hunting character is closed (`tab`: open, but not on the potion tab),
    /// so its potions (and with it closed, its weight) cannot be read. `pots`: the character is in
    /// pots mode (else only a closed inventory is told, for the weight). `weight`: the weight is
    /// read from the inventory (not in the classic look, where the full Basic Information window
    /// shows it and a closed inventory costs only the potions).
    Inventory { tab: bool, pots: bool, weight: bool },
    /// In the game's classic look the weight shows only in the full Basic Information window: it
    /// has not been readable for a while. `short`: the window is there, but made small; `bar`: the
    /// game's hotkey bar lies over it; `open`: the full window is there, but something lies over the
    /// weight's numbers, mostly the game's mouse cursor (the game leaves it where the mouse last
    /// was in its window).
    WeightHidden { short: bool, bar: bool, open: bool },
    /// The SP potions are probably used up, seen without the inventory: the SP ran dry and no
    /// EXP came since `since` although autohunt is on.
    SpDry { since: f64 },
}

/// Something that happened to a character, at engine time `at` (seconds).
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub char: String,
    pub what: What,
    pub map: Option<String>,
    pub at: f64,
    /// For a death: what the tracker saw right before it ("HP in 3 s von 85 % auf 0, …").
    pub cause: Option<String>,
    /// A reminder: the incident is still open, since this moment.
    pub since: Option<f64>,
}

/// A message ready for the gate and the network thread.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub char: String,
    pub category: Category,
    /// Cooldown key within the character ("w55", "dead", "card:poringcard").
    pub key: String,
    pub text: String,
    /// The card or item found, for the list of chosen items (see `TelegramConfig::wants_note`).
    pub item: Option<String>,
}

/// What is fine again after an incident.
fn resolved_label(was: &Incident) -> &'static str {
    match was {
        Incident::HpZero | Incident::Town { full: None, .. } | Incident::Respawn { .. } => tr!("Nach dem Tod läuft der Autohunt wieder"),
        Incident::Town { full: Some(_), .. } | Incident::AutohuntOff { .. } | Incident::NoProgress { max_level: true, .. } => tr!("Der Autohunt läuft wieder"),
        Incident::Disconnected | Incident::Frozen => tr!("Wieder verbunden, der Autohunt läuft"),
        Incident::Closed => tr!("Der Client läuft wieder, Autohunt an"),
        Incident::NoProgress { .. } => tr!("Es kommt wieder EXP"),
        Incident::LeftGame { .. } => tr!("Wieder im Spiel, der Autohunt läuft"),
    }
}

impl Event {
    pub fn category(&self) -> Category {
        match &self.what {
            What::Weight { step: 1, .. } => Category::Weight66,
            What::Weight { .. } => Category::Weight55,
            What::Incident(Incident::NoProgress { .. }) | What::Resolved { was: Incident::NoProgress { .. }, .. } => Category::NoProgress,
            What::Resolved { .. } => Category::DeadOrStopped,
            What::Incident(_) => Category::DeadOrStopped,
            What::Card(_) => Category::Card,
            What::Item(_) => Category::Item,
            What::Plan(_) => Category::Plan,
            What::Pots { .. } | What::SpDry { .. } | What::Converter { .. } | What::Arrows { .. } => Category::Pots,
            What::Inventory { .. } | What::WeightHidden { .. } => Category::Inventory,
        }
    }

    fn cooldown_key(&self) -> String {
        match &self.what {
            What::Weight { step, .. } => format!("w{}", step),
            // A death right after "autohunt stopped" or "no EXP" still goes out.
            What::Incident(Incident::HpZero | Incident::Respawn { .. } | Incident::Town { full: None, .. }) => "dead".into(),
            // Thrown out after "autohunt hangs" or "no EXP" still goes out.
            What::Incident(Incident::LeftGame { .. }) => "out".into(),
            What::Incident(_) => "stop".into(),
            What::Card(item) => format!("card:{}", key(item)),
            What::Item(item) => format!("item:{}", key(item)),
            What::Plan(_) => "plan".into(),
            What::Pots { hp: false, count: 0, .. } | What::SpDry { .. } => "pots0".into(),
            What::Pots { hp: false, .. } => "pots".into(),
            What::Pots { hp: true, count: 0, .. } => "heal0".into(),
            What::Pots { hp: true, .. } => "heal".into(),
            What::Converter { count: 0, .. } => "conv0".into(),
            What::Converter { .. } => "conv".into(),
            What::Arrows { count: 0, .. } => "arrows0".into(),
            What::Arrows { .. } => "arrows".into(),
            What::Inventory { .. } => "inv".into(),
            What::WeightHidden { .. } => "weight-hidden".into(),
            What::Resolved { .. } => "ok".into(),
        }
    }

    /// The Telegram text; `clock` turns engine time into the time of day ("14:32").
    pub fn telegram_text(&self, clock: &dyn Fn(f64) -> String) -> String {
        let text = match &self.cause {
            Some(cause) => trf!("{}\nWie: {}", self.base_text(clock), cause),
            None => self.base_text(clock),
        };
        match self.since {
            Some(t) => trf!("🔁 Noch immer, seit {}: {}", clock(t), text),
            None => text,
        }
    }

    fn base_text(&self, clock: &dyn Fn(f64) -> String) -> String {
        let c = &self.char;
        let on_map = self.map.as_ref().map_or(String::new(), |m| format!(" · {}", m));
        let at = clock(self.at);
        match &self.what {
            What::Weight { pct, cur, max, full_in, no_loot, rare_loot, pots, .. } => {
                let mut full = match full_in {
                    _ if *no_loot => format!(" · {}", if *rare_loot { tr!("lootet selten") } else { tr!("lootet nicht") }),
                    Some(s) if *s > 0.0 => format!(" · {}", trf!("Inventar voll in etwa {} (gegen {})", duration_words(*s), clock(self.at + s))),
                    _ => String::new(),
                };
                // By the whole weight, potions included: that is what the game goes by.
                if regen_stopped(*cur, *max) {
                    full.insert_str(0, &format!(" · {}", trf!("⚠️ HP/SP-Regeneration ist aus (ab {} % Gewicht)", REGEN_STOP_PCT)));
                }
                match pots {
                    // Pots mode: the potions still to be drunk do not fill the inventory.
                    Some(p) => trf!(
                        "⚖️ {}: Gewicht ohne Pots {} % ({}/{}), mit Pots {:.0} %{}{} · {}",
                        c,
                        pct,
                        cur.saturating_sub(*p),
                        max,
                        *cur as f64 * 100.0 / (*max).max(1) as f64,
                        full,
                        on_map,
                        at
                    ),
                    None => trf!("⚖️ {}: Gewicht {} % ({}/{}){}{} · {}", c, pct, cur, max, full, on_map, at),
                }
            }
            What::Card(item) => trf!("🃏 {} hat eine Karte gefunden: {}{} · {}", c, item, on_map, at),
            What::Item(item) => trf!("🎁 {} hat {} gefunden{} · {}", c, item, on_map, at),
            What::Plan(text) => format!("🧺 {}", text),
            What::Pots { hp: true, count: 0, .. } => trf!("❤️ {}: Heal-Pots sind alle{} · {}", c, on_map, at),
            What::Pots { hp: false, count: 0, .. } => trf!("🧪 {}: SP-Pots sind alle{} · {}", c, on_map, at),
            // The last one was just taken: it lasts its 20 minutes, then the element is gone.
            What::Converter { count: 0, .. } => trf!(
                "📜 {}: Converter sind alle. Der zuletzt genommene wirkt noch etwa {} (bis gegen {}), dann verliert die Waffe ihr Element{} · {}",
                c,
                duration_words(crate::pots::CONVERTER_SECS),
                clock(self.at + crate::pots::CONVERTER_SECS),
                on_map,
                at
            ),
            What::Converter { count, left } => match left {
                Some(s) => trf!("📜 {}: noch {} Converter, reichen etwa {} (bis gegen {}){} · {}", c, count, duration_words(*s), clock(self.at + s), on_map, at),
                None => trf!("📜 {}: noch {} Converter{} · {}", c, count, on_map, at),
            },
            What::Arrows { count: 0, .. } => trf!("🏹 {}: Pfeile sind alle{} · {}", c, on_map, at),
            What::Arrows { count, left } => match left {
                Some(s) => trf!("🏹 {}: noch {} Pfeile, reichen etwa {} (bis gegen {}){} · {}", c, count, duration_words(*s), clock(self.at + s), on_map, at),
                None => trf!("🏹 {}: noch {} Pfeile{} · {}", c, count, on_map, at),
            },
            What::Resolved { was, since } => trf!(
                "✅ {}: wieder alles grün. {} (Problem seit {}, {}){} · {}",
                c,
                resolved_label(was),
                clock(*since),
                duration_words(self.at - since),
                on_map,
                at
            ),
            What::Inventory { tab: false, pots: true, weight: true } => trf!("🎒 {}: Inventar ist zu, Pots und Gewicht werden nicht gelesen. Bitte das Inventar im Tab mit den Tränken offen lassen{} · {}", c, on_map, at),
            What::Inventory { tab: false, pots: true, weight: false } => trf!("🎒 {}: Inventar ist zu, die Pots werden nicht gezählt. Bitte das Inventar im Tab mit den Tränken offen lassen{} · {}", c, on_map, at),
            What::Inventory { tab: false, pots: false, .. } => trf!("🎒 {}: Inventar ist zu, das Gewicht wird nicht gelesen. Bitte das Inventar offen lassen{} · {}", c, on_map, at),
            What::Inventory { tab: true, .. } => trf!("🎒 {}: Inventar steht nicht im Tab mit den Tränken, Pots und Converter werden nicht gezählt{} · {}", c, on_map, at),
            What::WeightHidden { short: true, .. } => trf!(
                "🎒 {}: Gewicht wird nicht gelesen, das Basic-Information-Fenster ist klein. Bitte groß machen (runder Knopf oben rechts im Fenster){} · {}",
                c, on_map, at
            ),
            What::WeightHidden { short: false, bar: true, .. } => trf!(
                "🎒 {}: Gewicht wird nicht gelesen, die Skill-Leiste liegt über dem Basic-Information-Fenster. Bitte die Leiste oder das Fenster zur Seite schieben{} · {}",
                c, on_map, at
            ),
            What::WeightHidden { short: false, bar: false, open: true } => trf!(
                "🎒 {}: Gewicht wird nicht gelesen, über der Gewichtszahl im Basic-Information-Fenster liegt etwas, meist der Mauszeiger des Spiels (er bleibt stehen, wo die Maus zuletzt im Spielfenster war). Bitte die Maus im Spielfenster kurz zur Seite bewegen{} · {}",
                c, on_map, at
            ),
            What::WeightHidden { short: false, bar: false, open: false } => trf!("🎒 {}: Gewicht wird nicht gelesen. Bitte das Basic-Information-Fenster groß offen lassen (Alt+V), die Gewichtszeile frei{} · {}", c, on_map, at),
            What::SpDry { since } => trf!(
                "🧪 {}: SP leer und seit {} keine EXP mehr, obwohl Autohunt an ist. Die SP-Pots sind vermutlich alle (Inventar war zu, darum nicht gezählt){} · {}",
                c,
                clock(*since),
                on_map,
                at
            ),
            What::Pots { hp: true, count, left } => match left {
                Some(s) => trf!("❤️ {}: noch {} Heal-Pots, reichen etwa {} (bis gegen {}){} · {}", c, count, duration_words(*s), clock(self.at + s), on_map, at),
                None => trf!("❤️ {}: noch {} Heal-Pots{} · {}", c, count, on_map, at),
            },
            What::Pots { hp: false, count, left } => match left {
                Some(s) => trf!("🧪 {}: noch {} SP-Pots, reichen etwa {} (bis gegen {}){} · {}", c, count, duration_words(*s), clock(self.at + s), on_map, at),
                None => trf!("🧪 {}: noch {} SP-Pots{} · {}", c, count, on_map, at),
            },
            What::Incident(i) => match i {
                Incident::Town { town, from, full: None } => trf!("☠️ {} ist gestorben: jetzt in {} (vorher {}) · {}", c, town, from, at),
                Incident::Town { town, from, full: Some(s) } => {
                    trf!("🏠 {} ist in die Stadt gewechselt: jetzt in {} (vorher {}), das Inventar war voll ({:.0} %) · {}", c, town, from, s * 100.0, at)
                }
                Incident::Respawn { map, from } => trf!("☠️ {} ist gestorben: Map gewechselt nach {} (vorher {}), Autohunt aus · {}", c, map, from, at),
                Incident::HpZero => trf!("☠️ {} ist tot{} · {}", c, on_map, at),
                Incident::AutohuntOff { since } => trf!("⏸️ {}: Autohunt läuft nicht mehr (seit {}){}", c, clock(*since), on_map),
                Incident::Disconnected => trf!("🔌 {}: Verbindung getrennt{} · {}", c, on_map, at),
                Incident::Frozen => trf!("🔌 {}: Client hängt (Windows meldet keine Rückmeldung){} · {}", c, on_map, at),
                Incident::Closed => trf!("🔌 {}: Client geschlossen oder abgestürzt{} · {}", c, on_map, at),
                Incident::LeftGame { kind } => trf!("🔌 {}: {}{} · {}", c, left_words(*kind), on_map, at),
                Incident::NoProgress { since, max_level: true } => trf!(
                    "⏳ {}: seit {} keine Beute und keine Bewegung mehr gesehen{} (Höchststufe ohne EXP, vorher lange gleichmäßig). Disconnect, Tod oder hängt der Autohunt?",
                    c,
                    clock(*since),
                    on_map
                ),
                Incident::NoProgress { since, max_level: false } => trf!(
                    "⏳ {}: seit {} keine EXP und kein Zeny mehr{} (vorher lange gleichmäßig). Disconnect, Tod oder hängt der Autohunt?",
                    c,
                    clock(*since),
                    on_map
                ),
            },
        }
    }

    /// Text for the alert banner in the tracker (no emoji: the UI font has none). Weight steps,
    /// lost connections and frozen clients have their own alerts already.
    pub fn alert_text(&self) -> Option<String> {
        // Reminders only go to Telegram; the tracker shows the open incident anyway.
        if self.since.is_some() {
            return None;
        }
        let text = self.base_alert()?;
        Some(match &self.cause {
            Some(cause) => format!("{} ({})", text, cause),
            None => text,
        })
    }

    fn base_alert(&self) -> Option<String> {
        let c = &self.char;
        match &self.what {
            What::Card(item) => Some(trf!("{} hat eine Karte gefunden: {}", c, item)),
            What::Item(item) => Some(trf!("{} hat {} gefunden", c, item)),
            What::Plan(text) => Some(text.clone()),
            What::Pots { hp: true, count: 0, .. } => Some(trf!("{}: Heal-Pots sind alle", c)),
            What::Pots { hp: false, count: 0, .. } => Some(trf!("{}: SP-Pots sind alle", c)),
            What::SpDry { .. } => Some(trf!("{}: SP leer, SP-Pots vermutlich alle", c)),
            What::Pots { hp: true, count, .. } => Some(trf!("{}: nur noch {} Heal-Pots", c, count)),
            What::Pots { hp: false, count, .. } => Some(trf!("{}: nur noch {} SP-Pots", c, count)),
            What::Converter { count: 0, .. } => Some(trf!("{}: Converter sind alle", c)),
            What::Converter { count, .. } => Some(trf!("{}: nur noch {} Converter", c, count)),
            What::Arrows { count: 0, .. } => Some(trf!("{}: Pfeile sind alle", c)),
            What::Arrows { count, .. } => Some(trf!("{}: nur noch {} Pfeile", c, count)),
            What::Inventory { tab: false, pots: true, .. } => Some(trf!("{}: Inventar ist zu, Pots werden nicht gezählt", c)),
            What::Inventory { tab: false, pots: false, .. } => Some(trf!("{}: Inventar ist zu, Gewicht wird nicht gelesen", c)),
            What::Resolved { .. } => Some(trf!("{}: wieder alles grün", c)),
            What::Inventory { tab: true, .. } => Some(trf!("{}: Inventar nicht im Tab mit den Tränken", c)),
            What::WeightHidden { bar: true, .. } => Some(trf!("{}: Gewicht verdeckt (Skill-Leiste)", c)),
            What::WeightHidden { short: false, open: true, .. } => Some(trf!("{}: Gewicht verdeckt (meist der Mauszeiger)", c)),
            What::WeightHidden { .. } => Some(trf!("{}: Gewicht wird nicht gelesen", c)),
            What::Weight { .. } => None,
            What::Incident(i) => match i {
                Incident::Town { town, from, full: None } => Some(trf!("{} ist gestorben: jetzt in {} (vorher {})", c, town, from)),
                Incident::Town { town, full: Some(_), .. } => Some(trf!("{} ist in die Stadt gewechselt ({}), das Inventar war voll", c, town)),
                Incident::Respawn { map, from } => Some(trf!("{} ist gestorben: jetzt auf {} (vorher {}), Autohunt aus", c, map, from)),
                Incident::HpZero => Some(trf!("{} ist tot", c)),
                Incident::AutohuntOff { .. } => Some(trf!("{}: Autohunt läuft nicht mehr", c)),
                Incident::Closed => Some(trf!("{}: Client geschlossen oder abgestürzt", c)),
                Incident::LeftGame { kind } => Some(trf!("{}: {}", c, left_words(*kind))),
                Incident::NoProgress { max_level: true, .. } => Some(trf!("{}: keine Beute und keine Bewegung mehr", c)),
                Incident::NoProgress { .. } => Some(trf!("{}: keine EXP und kein Zeny mehr", c)),
                Incident::Disconnected | Incident::Frozen => None,
            },
        }
    }

    pub fn note(&self, clock: &dyn Fn(f64) -> String) -> Note {
        let item = match &self.what {
            What::Card(i) | What::Item(i) => Some(i.clone()),
            _ => None,
        };
        Note { char: self.char.clone(), category: self.category(), key: self.cooldown_key(), text: self.telegram_text(clock), item }
    }
}

/// State of one weight threshold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arm {
    /// No confirmed reading yet.
    Unknown,
    /// Below the threshold: the next crossing sends a message.
    Armed,
    /// Crossed (or above since the start): waits for the weight to fall well below.
    Fired,
}

/// Everything the notifications need to remember about one character.
#[derive(Clone, Debug)]
pub struct CharWatch {
    name: String,
    map: Option<String>,
    /// Last fresh weight read (time, current, max; in pots mode without the autopot's potions),
    /// and the share of the last confirmed pair (with them: the real weight).
    weight_prev: Option<(f64, u32, u32)>,
    weight_share: Option<f64>,
    arms: [Arm; 2],
    /// The last fresh HP read from a live picture was dead HP (0, or 1 confirmed).
    hp_dead: bool,
    /// Since the last living HP read: HP 1 was read, and the EXP bar fell (the death penalty, or
    /// a misread: alone it is no death). The dead HP read last, for the message.
    hp_one: bool,
    exp_dropped: bool,
    dead_hp: Option<Vital>,
    /// The map it died on (HP 0), and whether HP above 0 was read since that death.
    died_on: Option<String>,
    alive_again: bool,
    /// The open "autohunt off" is what a death left behind: brought back to life where it fell
    /// (see `alive_on_death_map`).
    after_death: bool,
    /// The game's own death box (`deathbox`): looked for yet; seen hunting without it since it
    /// was last seen (so the next box is a new death); and whether the death being started now
    /// is told by it.
    box_looked: bool,
    box_armed: bool,
    box_death: bool,
    /// Since it last hunted, the game showed a death: dead HP (0 or 1) read, or its death box.
    /// Only then is leaving the farm map a death (respawned); without it the player moved it.
    death_seen: bool,
    /// Left a farm map where it hunted for a town with no death seen: (from, town). A death box
    /// read there afterwards tells it died and respawned after all.
    trip: Option<(String, String)>,
    /// Autohunt: any read at all, the last read, the last time it was seen on, on-reads in a
    /// row, and since when (and how many reads) it is off after running.
    hunt_read: bool,
    hunt_last: Option<AutoHunt>,
    last_on: Option<f64>,
    on_reads: u32,
    off_since: Option<f64>,
    off_reads: u32,
    /// The player's last key press or mouse action on this character's window, and whether
    /// autohunt went off while they were at it (clicked off by hand: no incident).
    player_at: Option<f64>,
    off_by_player: bool,
    /// Thrown out of the game (see `left_game`): the message waits until the lobby screen is
    /// told (see `lobby`).
    left_pending: bool,
    incident: Option<Incident>,
    /// Since when the client window is gone (while the character hunted).
    gone_since: Option<f64>,
    cards: VecDeque<(f64, String)>,
    /// Left a farm map while hunting: (from, to). Autohunt read off on the new map then means it
    /// died and respawned, read on that it moved on purpose.
    moved: Option<(String, String)>,
    /// The last two minutes of HP and SP shares, and of monsters fighting the character (their
    /// HP bars on its screen), to tell how it died.
    vitals: VecDeque<(f64, Option<f64>, Option<f64>)>,
    mobs: VecDeque<(f64, usize)>,
    /// The character's max HP as last read alive, to tell the HP it lost in numbers.
    hp_max: Option<u32>,
    /// The last two minutes of hits the battle log named (when the player shows those lines),
    /// and of looks at the status icons with the control states they showed (none: an empty
    /// list).
    hits: VecDeque<(f64, Hit)>,
    states: VecDeque<(f64, Vec<Cc>)>,
    /// How the last death came about, shown with "Tot" in the tracker.
    cause: Option<String>,
    /// The current run of EXP or loot: (first, last) moment with progress, gaps under
    /// `quiet_limit`, and the last moments with progress.
    streak: Option<(f64, f64)>,
    signs: VecDeque<f64>,
    progress_seen: Option<f64>,
    /// On the game's highest level: no EXP comes any more, a stop is told without it.
    max_level: bool,
    /// The open incident: when it started, reminders sent, and the last message about it.
    incident_at: f64,
    reminders: u32,
    last_note: f64,
    /// Incidents ended since the engine last asked, as (`incident_at`, end): their line in the
    /// autohunt protocol gets the end.
    ended: Vec<(f64, f64)>,
    /// While a death is open: where it was first seen in a town since (map cells), and whether
    /// it walked away from there since (see `stands_at`).
    death_spot: Option<(u16, u16)>,
    death_walked: bool,
}

impl CharWatch {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            map: None,
            weight_prev: None,
            weight_share: None,
            arms: [Arm::Unknown; 2],
            hp_dead: false,
            hp_one: false,
            exp_dropped: false,
            dead_hp: None,
            died_on: None,
            alive_again: false,
            after_death: false,
            box_looked: false,
            box_armed: false,
            box_death: false,
            death_seen: false,
            trip: None,
            hunt_read: false,
            hunt_last: None,
            last_on: None,
            on_reads: 0,
            off_since: None,
            off_reads: 0,
            player_at: None,
            off_by_player: false,
            left_pending: false,
            incident: None,
            gone_since: None,
            cards: VecDeque::new(),
            moved: None,
            vitals: VecDeque::new(),
            mobs: VecDeque::new(),
            hp_max: None,
            hits: VecDeque::new(),
            states: VecDeque::new(),
            cause: None,
            streak: None,
            signs: VecDeque::new(),
            progress_seen: None,
            max_level: false,
            incident_at: 0.0,
            reminders: 0,
            last_note: 0.0,
            ended: Vec::new(),
            death_spot: None,
            death_walked: false,
        }
    }

    pub fn incident(&self) -> Option<&Incident> {
        self.incident.as_ref()
    }

    fn event(&self, now: f64, what: What) -> Event {
        Event { char: self.name.clone(), what, map: self.map.clone(), at: now, cause: None, since: None }
    }

    /// Ends the open incident at `now`, noted for the protocol however it ended.
    fn end(&mut self, now: f64) -> Option<Incident> {
        let was = self.incident.take()?;
        self.ended.push((self.incident_at, now));
        Some(was)
    }

    /// Incidents that ended since the last call, as (start, end). The start is the `at` of the
    /// incident's first event, which tells the incidents of a character apart.
    pub fn take_ended(&mut self) -> Vec<(f64, f64)> {
        std::mem::take(&mut self.ended)
    }

    /// Ends the open incident: a message that all is green again, unless it lasted only a
    /// moment (a quick blip is not worth two messages).
    fn resolve(&mut self, now: f64) -> Option<Event> {
        let was = self.end(now)?;
        (now - self.incident_at >= RESOLVED_MIN).then(|| self.event(now, What::Resolved { was, since: self.incident_at }))
    }

    /// Starts an incident unless one is already open (one message per incident). A death is
    /// what happened even while a lesser problem is open: it replaces "no EXP", and HP 0 seen
    /// also "autohunt stopped" (a trip to town after a stop is no death).
    fn start(&mut self, now: f64, inc: Incident) -> Option<Event> {
        let death = matches!(inc, Incident::HpZero | Incident::Respawn { .. } | Incident::Town { full: None, .. });
        match &self.incident {
            None => {}
            Some(Incident::NoProgress { .. }) if death => {}
            Some(Incident::AutohuntOff { .. }) if inc == Incident::HpZero => {}
            Some(_) => return None,
        }
        if inc == Incident::HpZero {
            self.died_on = self.map.clone();
        }
        if death {
            // The game's death box that comes with this death is this death, not another.
            self.box_armed = false;
        }
        self.cause = if death { self.death_cause(now) } else { None };
        // What the death was seen by, so a wrong message can be told from a right one.
        if inc == Incident::HpZero || self.box_death {
            let mut seen = Vec::new();
            if let Some(v) = self.dead_hp.filter(|_| self.hp_dead || self.hp_one) {
                seen.push(trf!("HP {}/{} gelesen", v.cur, v.max));
            }
            if self.exp_dropped {
                seen.push(tr!("EXP-Balken gefallen").to_string());
            }
            if self.box_death {
                seen.push(tr!("Todes-Fenster des Spiels „The player has died.“").to_string());
            }
            if !seen.is_empty() {
                let seen = seen.join(", ");
                self.cause = Some(match self.cause.take() {
                    Some(c) => format!("{}; {}", c, seen),
                    None => seen,
                });
            }
        }
        self.incident = Some(inc.clone());
        self.incident_at = now;
        self.reminders = 0;
        self.last_note = now;
        self.after_death = false;
        (self.death_spot, self.death_walked) = (None, false);
        // Hunting again has to be seen afresh before the next incident can start.
        self.on_reads = 0;
        let mut ev = self.event(now, What::Incident(inc));
        ev.cause = self.cause.clone();
        Some(ev)
    }

    /// Called every tick: while an incident stays open (still dead, still disconnected, autohunt
    /// still off), it is reported again after 10 and 30 minutes, then every hour. A client
    /// closed on purpose and a trip to town with a full inventory are told once, and so is a
    /// death after which it walked in a town (`stands_at`): someone looks after it. Standing on
    /// the spot it respawned on, nobody does: that is reminded of. Brought back to life where it
    /// fell (`revived`), the death was told and nothing of it is told again but that it hunts.
    pub fn remind(&mut self, now: f64) -> Option<Event> {
        let inc = self.incident.clone()?;
        if matches!(inc, Incident::Closed | Incident::Town { full: Some(_), .. }) || (self.death_walked && self.death_open()) || self.revived() {
            return None;
        }
        let wait = match self.reminders {
            0 => REMIND_FIRST,
            1 => REMIND_SECOND,
            _ => REMIND_LATER,
        };
        if now - self.last_note < wait {
            return None;
        }
        self.reminders += 1;
        self.last_note = now;
        let mut ev = self.event(now, What::Incident(inc));
        ev.cause = self.cause.clone();
        ev.since = Some(self.incident_at);
        Some(ev)
    }

    /// HP and SP read this tick (`None`: unreadable), and how many monster HP bars the
    /// character's screen shows: kept for two minutes to tell how a death came about.
    pub fn observe(&mut self, now: f64, hp: Option<Vital>, sp: Option<Vital>, mobs: usize) {
        let share = |v: Option<Vital>| v.filter(|v| v.max > 0).map(|v| v.share());
        // Dead HP shows as 1 too: it counts as 0 for when and how the character died.
        let hp_share = hp.filter(|v| v.max > HP_DEAD_MAX).map(|v| if v.cur <= HP_DEAD_MAX { 0.0 } else { v.share() });
        if hp.is_some() || sp.is_some() {
            self.vitals.push_back((now, hp_share, share(sp)));
        }
        if let Some(v) = hp.filter(|v| v.max > HP_DEAD_MAX && v.cur > HP_DEAD_MAX) {
            self.hp_max = Some(v.max);
        }
        self.mobs.push_back((now, mobs));
        self.forget(now);
    }

    /// Drops what is older than `CAUSE_WINDOW`.
    fn forget(&mut self, now: f64) {
        while self.vitals.front().is_some_and(|v| v.0 < now - CAUSE_WINDOW) {
            self.vitals.pop_front();
        }
        while self.mobs.front().is_some_and(|m| m.0 < now - CAUSE_WINDOW) {
            self.mobs.pop_front();
        }
        while self.hits.front().is_some_and(|h| h.0 < now - CAUSE_WINDOW) {
            self.hits.pop_front();
        }
        while self.states.front().is_some_and(|s| s.0 < now - CAUSE_WINDOW) {
            self.states.pop_front();
        }
    }

    /// Hits the battle log named this tick (new lines of damage received, see `hits`): kept for
    /// two minutes to tell how a death came about.
    pub fn hits(&mut self, now: f64, hits: &[Hit]) {
        self.hits.extend(hits.iter().map(|h| (now, h.clone())));
        self.forget(now);
    }

    /// A look at the character's status icons and the control states they showed (none: an
    /// empty list), see `statusicons`.
    pub fn states(&mut self, now: f64, seen: Vec<Cc>) {
        self.states.push_back((now, seen));
        self.forget(now);
    }

    /// What the last two minutes show about a death: how fast the HP fell, the SP left, how
    /// many monsters were fighting the character, an overloaded inventory. The game itself
    /// names no killer, so this is what can be seen.
    pub fn death_cause(&self, now: f64) -> Option<String> {
        // The moment of death: the first HP 0 of the last run of zeros, also when it was read
        // alive again since (resurrected, respawned). Without any HP 0 read (a respawn seen
        // only through the map change) the HP and SP before "now" are those after the respawn,
        // and tell nothing.
        let mut died = None;
        for (t, hp, _) in self.vitals.iter().rev() {
            match hp {
                Some(h) if *h <= 0.0 => died = Some(*t),
                Some(_) if died.is_some() => break,
                _ => {}
            }
        }
        let seen = died.is_some();
        let died = died.unwrap_or(now);
        let before: Vec<&(f64, Option<f64>, Option<f64>)> = self.vitals.iter().filter(|v| seen && v.0 < died && v.0 >= died - CAUSE_LOOKBACK).collect();
        let mut parts = Vec::new();
        // From the last time it was healthy (half HP or more), else from its best moment.
        let healthy = before.iter().rev().find(|v| v.1.is_some_and(|h| h >= 0.5));
        let best = before.iter().filter(|v| v.1.is_some()).max_by(|a, b| a.1.unwrap_or(0.0).total_cmp(&b.1.unwrap_or(0.0)));
        if let Some((t, Some(h), _)) = healthy.or(best).map(|v| **v) {
            if h > 0.0 {
                let secs = (died - t).max(0.0);
                // Under ten seconds to a tenth ("1,5 s"): the HP per second below are of these.
                let secs_shown = if secs < 10.0 { (secs * 10.0).round() / 10.0 } else { secs.round() };
                let shown = if secs_shown.fract() == 0.0 { format!("{secs_shown:.0}") } else { crate::i18n::decimal(&format!("{secs_shown:.1}")) };
                let from = h * 100.0;
                parts.push(if secs <= 3.0 {
                    trf!("HP fast auf einen Schlag von {:.0} % auf 0 ({} s)", from, shown)
                } else if secs <= 15.0 {
                    trf!("HP schnell von {:.0} % auf 0 ({} s)", from, shown)
                } else {
                    trf!("HP langsam von {:.0} % auf 0 ({} s)", from, shown)
                });
                // In numbers, from the max HP read alive: what it lost (less what potions healed
                // meanwhile), per second, and the biggest fall between two looks at the HP.
                if let Some(max) = self.hp_max {
                    let hp = |share: f64| (share * max as f64).round() as u64;
                    parts.push(trf!("{} HP verloren, {} pro Sekunde", fmt_int(hp(h)), fmt_int(hp(h / secs_shown.max(0.5)))));
                    let steps: Vec<(f64, f64)> = before.iter().filter(|v| v.0 >= t).filter_map(|v| v.1.map(|s| (v.0, s))).chain([(died, 0.0)]).collect();
                    let (drop, gap) = steps.windows(2).map(|w| (w[0].1 - w[1].1, w[1].0 - w[0].0)).fold((0.0, 0.0), |b, x| if x.0 > b.0 { x } else { b });
                    if steps.len() >= 3 && drop > 0.0 && drop < h {
                        parts.push(trf!("größter Einbruch {} HP in {} s", fmt_int(hp(drop)), crate::i18n::decimal(&format!("{:.1}", gap))));
                    }
                }
            }
        }
        // Control states seen on it (its status icons), most serious first: how long, and until
        // when. Several looks without one rule them out.
        let looks: Vec<&(f64, Vec<Cc>)> = self.states.iter().filter(|s| seen && s.0 >= died - CC_LOOKBACK && s.0 <= died).collect();
        let mut ccs: Vec<(Cc, f64, f64)> = Vec::new();
        for (t, list) in &looks {
            for cc in list {
                match ccs.iter_mut().find(|c| c.0 == *cc) {
                    Some(c) => c.2 = *t,
                    None => ccs.push((*cc, *t, *t)),
                }
            }
        }
        ccs.sort_by_key(|c| c.0);
        for &(cc, first, last) in &ccs {
            let long = (last - first).round().max(1.0);
            parts.push(if died - last <= CC_UNTIL_DEATH {
                trf!("{} bis zum Tod ({} s lang gesehen)", cc.name(), long)
            } else {
                trf!("{} bis {} s vor dem Tod ({} s lang gesehen)", cc.name(), (died - last).round(), long)
            });
        }
        if ccs.is_empty() && looks.len() >= 3 {
            parts.push(tr!("kein Stun, Frozen oder Sleep gesehen").to_string());
        }
        // The hits the battle log named, by monster: who did the damage, and whom the character
        // fought itself (a monster it hit is one it stood against, also when its own hits on the
        // character went unread).
        let hits: Vec<&Hit> = self.hits.iter().filter(|h| seen && h.0 >= died - HIT_LOOKBACK && h.0 <= died).map(|h| &h.1).collect();
        let by_monster = |taken: bool| {
            let mut by: Vec<(&str, u32, u64, u32)> = Vec::new();
            for h in hits.iter().filter(|h| h.taken == taken) {
                match by.iter_mut().find(|b| b.0 == h.monster) {
                    Some(b) => {
                        b.1 += 1;
                        b.2 += h.dmg as u64;
                        b.3 = b.3.max(h.dmg);
                    }
                    None => by.push((h.monster.as_str(), 1, h.dmg as u64, h.dmg)),
                }
            }
            by
        };
        let mut taken = by_monster(true);
        if !taken.is_empty() {
            let (count, total) = taken.iter().fold((0, 0), |(c, t), b| (c + b.1, t + b.2));
            taken.sort_by(|a, b| b.2.cmp(&a.2));
            let mut names: Vec<String> = taken
                .iter()
                .take(HIT_NAMES)
                .map(|&(n, k, sum, max)| if k > 1 { trf!("{} {}× zusammen {} (größter {})", n, k, fmt_int(sum), fmt_int(max as u64)) } else { trf!("{} 1× {}", n, fmt_int(sum)) })
                .collect();
            if taken.len() > HIT_NAMES {
                names.push(trf!("{} weitere Monster", taken.len() - HIT_NAMES));
            }
            parts.push(trf!("Kampflog der letzten {} s: {} Treffer erhalten, {} Schaden: {}", HIT_LOOKBACK, count, fmt_int(total), names.join(", ")));
        }
        let mut dealt = by_monster(false);
        if !dealt.is_empty() {
            dealt.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));
            let mut names: Vec<String> = dealt.iter().take(HIT_NAMES).map(|&(n, k, _, _)| format!("{n} {k}×")).collect();
            if dealt.len() > HIT_NAMES {
                names.push(trf!("{} weitere Monster", dealt.len() - HIT_NAMES));
            }
            parts.push(trf!("selbst angegriffen: {}", names.join(", ")));
        }
        if let Some(sp) = before.iter().rev().find_map(|v| v.2) {
            if sp < 0.1 {
                parts.push(trf!("SP fast leer ({:.0} %)", sp * 100.0));
            }
        }
        let mobs = self.mobs.iter().filter(|m| seen && m.0 >= died - MOB_LOOKBACK && m.0 <= died + 1.0).map(|m| m.1).max().unwrap_or(0);
        if mobs >= 2 {
            parts.push(trf!("{} Monster gleichzeitig im Kampf", mobs));
        } else if mobs == 1 {
            parts.push(tr!("gegen ein Monster").to_string());
        }
        if self.weight_share.is_some_and(|w| w >= 0.9) {
            parts.push(tr!("Gewicht über 90 %: keine Skills mehr").to_string());
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    /// Called every tick: whether the character got EXP or picked up loot, and whether its
    /// window can be read at all (not minimized). After at least `STEADY_SECS` of steady progress,
    /// `quiet_limit` without any is reported once (a disconnect, a death, a stuck autohunt).
    pub fn progress(&mut self, now: f64, progressed: bool, readable: bool) -> Option<Event> {
        // Not watched for a while (minimized, tracker busy): nothing is known about that time.
        let watched = self.progress_seen.replace(now).is_some_and(|t| now - t <= 30.0);
        // In a town nobody hunts: no EXP there is no stop. A stop told before (no EXP, autohunt
        // off) is the player's trip to town to sell, buy or store: it ends without a message and
        // without reminders while the character walks around there. I-Farm-Everything on
        // 22.10.2026 21:31 in Prontera Market Street: "keine EXP und kein Zeny mehr", again at
        // 21:41 and 22:01.
        if self.in_town() {
            self.streak = None;
            if matches!(self.incident, Some(Incident::NoProgress { .. } | Incident::AutohuntOff { .. })) {
                self.end(now);
            }
            return None;
        }
        if !readable || !watched {
            self.streak = None;
        }
        let quiet = self.quiet_limit();
        if progressed {
            self.streak = match self.streak {
                Some((start, last)) if now - last < quiet => Some((start, now)),
                _ => Some((now, now)),
            };
            self.signs.push_back(now);
            while self.signs.len() > PROGRESS_SIGNS {
                self.signs.pop_front();
            }
            if matches!(self.incident, Some(Incident::NoProgress { .. })) {
                return self.resolve(now);
            }
            return None;
        }
        let (start, last) = self.streak?;
        if now - last < quiet {
            return None;
        }
        self.streak = None;
        if last - start < STEADY_SECS {
            return None;
        }
        self.start(now, Incident::NoProgress { since: last, max_level: self.max_level })
    }

    /// Whether the character is on the game's highest level, where no EXP comes: its signs of
    /// progress are then its loot and its walking (see the engine), and a stop is told so.
    pub fn set_max_level(&mut self, on: bool) {
        self.max_level = on;
    }

    /// How long without EXP or loot counts as a stop: `NO_PROGRESS_SECS`, or `NO_PROGRESS_GAPS`
    /// times the median gap between the last signs of progress where those come rarely. -Sandra-
    /// (18.10.2026), her battle log under her chat window, had EXP only from her bar (a pixel in
    /// about 24 minutes at level 69) and her pickups, 96 s apart in the median and 16 times in
    /// nine hours 5 minutes or more apart: five messages "keine EXP und kein Zeny mehr" while her
    /// party hunted on beside her, each time her next pickup two to three minutes later. A
    /// character whose battle log is read gets EXP every few seconds and keeps the 5 minutes.
    fn quiet_limit(&self) -> f64 {
        if self.signs.len() < 4 {
            return NO_PROGRESS_SECS;
        }
        let mut gaps: Vec<f64> = self.signs.iter().zip(self.signs.iter().skip(1)).map(|(a, b)| b - a).collect();
        gaps.sort_by(f64::total_cmp);
        (gaps[gaps.len() / 2] * NO_PROGRESS_GAPS).max(NO_PROGRESS_SECS)
    }

    /// The character logged out (another one took its client) at `now`: nothing of it stays
    /// open.
    pub fn clear(&mut self, now: f64) {
        self.end(now);
        self.hp_dead = false;
        self.hp_one = false;
        self.exp_dropped = false;
        self.dead_hp = None;
        self.died_on = None;
        self.alive_again = false;
        self.moved = None;
        self.death_seen = false;
        self.trip = None;
        self.streak = None;
        self.signs.clear();
        self.off_since = None;
        self.off_reads = 0;
        self.off_by_player = false;
        self.left_pending = false;
        self.cause = None;
    }

    /// The player pressed a key or used the mouse on this character's window at `at`.
    pub fn player_input(&mut self, at: f64) {
        self.player_at = Some(self.player_at.map_or(at, |t| t.max(at)));
    }

    /// The character's client went to a lobby screen (title, login, character select): nothing
    /// stays open, and hunting has to be seen again before a stop or a death counts. A relog
    /// on purpose ends with autohunt off; only a hunt started after it can stop.
    /// The character left the game for a lobby screen at `now`. While autohunt ran and the
    /// player gave its window no key or mouse since autohunt was last seen on (a relog by hand is
    /// theirs), it was thrown out: the message follows once the screen is told (see `lobby`). A
    /// lost connection found before stays open as it is (the box was clicked away). Everything
    /// else of it ends: no "no EXP since", no autohunt stop counted through the lobby time.
    /// A vending shop's client (`vending`: since when the shop stood) is thrown out the same
    /// way: the player gave its window nothing since the shop opened.
    pub fn left_game(&mut self, now: f64, vending: Option<f64>) {
        let untouched_since = |since: f64| !self.player_at.is_some_and(|t| t >= since - PLAYER_OFF_MARGIN);
        let thrown = (self.hunt_last == Some(AutoHunt::On) && self.last_on.is_some_and(untouched_since)) || vending.is_some_and(untouched_since);
        // Out before `clear`, which ends any other incident.
        let lost = self.incident.take_if(|i| *i == Incident::Disconnected);
        self.clear(now);
        self.last_on = None;
        self.on_reads = 0;
        self.progress_seen = None;
        self.left_pending = thrown && lost.is_none();
        self.incident = lost;
    }

    /// Called every scan while the character is out of the game, with what the lobby screen is
    /// (`told`: the reads so far are all there will be for a while). Thrown out (see
    /// `left_game`): the incident starts once the screen is known, and stays open until it hunts
    /// again.
    pub fn lobby(&mut self, now: f64, kind: Lobby, told: bool) -> Option<Event> {
        if !self.left_pending || (kind == Lobby::Unknown && !told) {
            return None;
        }
        self.left_pending = false;
        self.start(now, Incident::LeftGame { kind })
    }

    /// How the last death came about, while it shows.
    pub fn cause(&self) -> Option<&str> {
        self.cause.as_deref()
    }

    /// The last fresh HP read from a live picture was 0.
    pub fn dead(&self) -> bool {
        self.hp_dead
    }

    fn hunted_recently(&self, now: f64, secs: f64) -> bool {
        match self.last_on {
            Some(t) => now - t <= secs,
            None => !self.hunt_read,
        }
    }

    /// A fresh weight read from the inventory window. A threshold counts as crossed when two
    /// consecutive reads (same maximum, at most `WEIGHT_CONFIRM_GAP` apart) are both at or
    /// above it while it was armed; both reads `REARM_POINTS` below arm it again. When one read
    /// pair crosses both thresholds, only the higher one is sent.
    pub fn weight(&mut self, now: f64, cur: u32, max: u32, steps: [u8; 2]) -> Vec<Event> {
        self.weight_with_pots(now, cur, max, steps, None)
    }

    /// The same in pots mode: `pots` is the weight of the autopot's potions in `cur`. They are
    /// drunk while hunting and do not fill the inventory, so the steps go by the weight without
    /// them: drinking and looting no longer move the weight up and down across a step.
    pub fn weight_with_pots(&mut self, now: f64, cur: u32, max: u32, steps: [u8; 2], pots: Option<u32>) -> Vec<Event> {
        let load = cur.saturating_sub(pots.unwrap_or(0));
        let prev = self.weight_prev.replace((now, load, max));
        let mut out = Vec::new();
        let Some((t, pcur, pmax)) = prev else { return out };
        if max == 0 || pmax != max || now - t > WEIGHT_CONFIRM_GAP {
            return out;
        }
        let (a, b) = (pcur as f64 * 100.0 / max as f64, load as f64 * 100.0 / max as f64);
        let (lo, hi) = (a.min(b), a.max(b));
        self.weight_share = Some(cur as f64 / max as f64);
        let mut fired = None;
        for (i, step) in steps.iter().enumerate() {
            let s = *step as f64;
            let arm = &mut self.arms[i];
            if lo >= s {
                if *arm == Arm::Armed {
                    fired = Some((i as u8, *step));
                }
                *arm = Arm::Fired;
            } else if hi <= s - REARM_POINTS || (hi < s && *arm == Arm::Unknown) {
                *arm = Arm::Armed;
            }
        }
        // In a town the weight changes by hand (bought, sold, stored): the step counts as
        // crossed, without a message.
        if let Some((step, pct)) = fired.filter(|_| !self.in_town()) {
            out.push(self.event(now, What::Weight { step, pct, cur, max, full_in: None, no_loot: false, rare_loot: false, pots }));
        }
        out
    }

    /// A weight read in pots mode while the weight of the autopot's potions in it is not known
    /// (not counted since the start, the weight of one piece still being measured). The steps go
    /// by the weight without them, so this read says nothing about them: no message, and the
    /// steps stay as they were. A char on 19.10.2026 at 16:45, right after about 2900 weight of
    /// potions out of storage: "Gewicht 65 % (4804/5500)", of which 1900 were loot.
    /// The whole weight still counts where the potions weigh too (over 90 % no skills).
    pub fn weight_pots_unknown(&mut self, cur: u32, max: u32) {
        if max > 0 {
            self.weight_share = Some(cur as f64 / max as f64);
        }
    }

    /// It stands where nobody hunts (a town, the inside of one: `mapnames::no_hunting`), by the
    /// last map confirmed. Nothing about hunting goes out from there.
    pub fn in_town(&self) -> bool {
        self.map.as_deref().is_some_and(crate::mapnames::no_hunting)
    }

    /// The open incident is a death (HP 0 read, or a respawn seen by the map).
    fn death_open(&self) -> bool {
        matches!(self.incident, Some(Incident::HpZero | Incident::Respawn { .. } | Incident::Town { full: None, .. }))
    }

    /// The open incident is a death it was brought back from where it fell (a priest, a leaf):
    /// HP above 0 read since and not in a town (there it respawned, see `stands_at`), or the
    /// autohunt it left off (`alive_on_death_map`). The user on 23.10.2026: players complain
    /// about messages after their character was resurrected, the death they still want told.
    /// Holycashcow on 19.10.2026 lived again in the second it died, at 19:16, and got "noch
    /// immer tot" at 19:26 and 19:46; OnlySage, resurrected 8 s after its death on 18.10. at
    /// 03:46, four of them until 06:16; I-Farm-Everything, alive 6 s after its death on 21.10.
    /// at 06:49, "noch immer tot" at 06:59 and 07:19, then "Autohunt läuft nicht mehr" at 08:19
    /// and 09:19.
    fn revived(&self) -> bool {
        match &self.incident {
            Some(Incident::HpZero) => self.alive_again && !self.hp_dead && !self.in_town(),
            Some(Incident::AutohuntOff { .. }) => self.after_death,
            _ => false,
        }
    }

    /// Whether `stands_at` wants where it stands: dead, in a town, and not seen walking yet.
    pub fn wants_spot(&self) -> bool {
        self.death_open() && !self.death_walked && self.in_town()
    }

    /// Where it stands (map cells, read exactly under the minimap) while dead and in a town. Once
    /// `WALKED_CELLS` or more from where it was first seen there, it walks: the player looks
    /// after it, the death is reminded of no more (also when it leaves the town). The user on
    /// 23.10.2026: when it died and stands in town but never moved from the spawn it is
    /// different, but when it moves in town the reminders are senseless.
    pub fn stands_at(&mut self, xy: (u16, u16)) {
        if !self.wants_spot() {
            return;
        }
        match self.death_spot {
            None => self.death_spot = Some(xy),
            Some((x, y)) => self.death_walked = x.abs_diff(xy.0).max(y.abs_diff(xy.1)) >= WALKED_CELLS,
        }
    }

    /// The confirmed map, first read or unchanged.
    pub fn set_map(&mut self, map: &str) {
        self.map = Some(map.to_string());
    }

    /// The confirmed map changed. `hunt_there`: the autohunt icon on the last picture that still
    /// showed the map it left (None: not read there). From a farm map where it hunted into a
    /// town, after the game showed its death (`death_seen`: dead HP or its death box), the
    /// character respawned at its save point; `full_share` is the weight share at which the
    /// inventory counts as full. Without a death seen it is the player's trip to town (to empty
    /// the inventory, say), never a death: up to 1.3.282 such trips went out as "vermutlich
    /// gestorben" (-Sandra- 8.11.2026 18:29 to Prontera, I-Farm-Everything 19.10. to Prontera
    /// Market Street, Khabib_Normagomedov 21.10. a floor up to Nordfeld Cave 1F: 13 of the 44
    /// such messages sent from the server PC since 15.10. had no dead HP read before them, the
    /// other 31 all had). Left with autohunt
    /// off (stopped, walked by hand) it is no death either; a death then shows by its HP 0.
    pub fn map_changed(&mut self, now: f64, from: &str, to: &str, full_share: f64, hunt_there: Option<AutoHunt>) -> Option<Event> {
        self.map = Some(to.to_string());
        self.moved = None;
        self.trip = None;
        let town = town_of(to);
        if self.incident == Some(Incident::HpZero) {
            // Already reported dead (HP 0): now it shows where it respawned.
            if let Some(t) = town {
                self.incident = Some(Incident::Town { town: t.to_string(), from: from.to_string(), full: None });
            }
            return None;
        }
        let hunting = match hunt_there {
            Some(state) => state == AutoHunt::On,
            None => !self.hunt_read,
        };
        if town_of(from).is_some() || !hunting {
            return None;
        }
        let Some(town) = town else {
            // Another map that is no town: decided by the autohunt icon on the new map.
            self.moved = Some((from.to_string(), to.to_string()));
            return None;
        };
        let full = self.weight_share.filter(|s| *s >= full_share);
        if full.is_none() && !self.death_seen {
            self.trip = Some((from.to_string(), town.to_string()));
            return None;
        }
        self.start(now, Incident::Town { town: town.to_string(), from: from.to_string(), full })
    }

    /// A fresh HP read (`None`: unreadable this time). `live`: the client shows the game (not
    /// loading, minimized or frozen); other reads never count. HP 0 is a death at once: the
    /// digits are matched pixel for pixel and the printed percentage must agree, so "0 / 3393
    /// 0%" is never a misread, and no relog or character change shows it. Nothing waits for a
    /// second read: a resurrection may come before it.
    pub fn hp(&mut self, now: f64, hp: Option<Vital>, live: bool) -> Option<Event> {
        if !live {
            return None;
        }
        let v = hp.filter(|v| v.max > HP_DEAD_MAX)?;
        if v.cur > HP_DEAD_MAX {
            // Alive: what the bar did before belongs to the time alive.
            self.hp_one = false;
            self.exp_dropped = false;
            if std::mem::take(&mut self.hp_dead) {
                self.alive_again = true;
            }
            return None;
        }
        // RO Zero shows a dead character with HP 1 too ("1 / 2781"), but a living one may stand
        // at 1 for a moment: dead when the EXP bar fell since it was last read alive.
        self.dead_hp = Some(v);
        self.death_seen = true;
        if v.cur > 0 {
            self.hp_one = true;
            if !self.exp_dropped {
                return None;
            }
        }
        self.died(now)
    }

    /// The EXP bar fell, two readings agreeing: the death penalty when HP 1 is read with no
    /// living HP read in between. Alone it is no death (a bar partly covered or a loading screen
    /// reads short too).
    pub fn exp_drop(&mut self, now: f64) -> Option<Event> {
        self.exp_dropped = true;
        if self.hp_one && !self.hp_dead {
            self.died(now)
        } else {
            None
        }
    }

    /// Dead HP read (0, or 1 confirmed): a death, unless this one is told already.
    fn died(&mut self, now: f64) -> Option<Event> {
        if std::mem::replace(&mut self.hp_dead, true) {
            return None;
        }
        // Dead again after it was alive since the last death: that one is over, this is new.
        if self.death_open() && self.alive_again {
            self.end(now);
        }
        self.alive_again = false;
        self.start(now, Incident::HpZero)
    }

    /// A look at the middle of the window for the game's death box ("The player has died.
    /// Automatic hunting has been stopped.", see `deathbox`): `shown` or not, and whether the
    /// same picture shows autohunt on (`hunting`). The box stays open until the player clicks it
    /// away, so a death is a box after the character was seen hunting without one: a box that
    /// only went missing for a look (the mouse pointer over it) is the same box, and so is one
    /// left open while it hunts again. Open already at the first look it may be hours old (the
    /// character resurrected since): a death only with dead HP read now (HP 1 without the EXP
    /// penalty seen, say). In a town after a trip with no death seen (`trip`): it died there
    /// and respawned.
    pub fn death_window(&mut self, now: f64, shown: bool, hunting: bool) -> Option<Event> {
        let armed = self.box_armed;
        let first = !std::mem::replace(&mut self.box_looked, true);
        if !shown {
            self.box_armed |= hunting;
            return None;
        }
        self.box_armed = false;
        let fresh = armed || (first && (self.hp_dead || self.hp_one));
        // Left open while it hunts again, the box tells nothing about now.
        self.death_seen |= fresh || !hunting;
        if !fresh || (self.death_open() && !self.alive_again) {
            return None;
        }
        if self.death_open() {
            self.end(now);
        }
        self.box_death = true;
        let inc = match self.trip.take() {
            Some((from, town)) if self.in_town() => Incident::Town { town, from, full: None },
            _ => Incident::HpZero,
        };
        if matches!(self.incident, Some(Incident::AutohuntOff { .. })) {
            // The stop it caused was told first (the box is looked for less often than the icon).
            self.end(now);
        }
        let ev = self.start(now, inc);
        self.box_death = false;
        // Dead by the game's word: alive again only by HP read above 1 from now on.
        self.hp_dead = true;
        self.alive_again = false;
        ev
    }

    /// The map it died on, while that death is open.
    pub fn died_on(&self) -> Option<&str> {
        (self.incident == Some(Incident::HpZero)).then_some(self.died_on.as_deref()).flatten()
    }

    /// A picture shows the map it died on, after HP above 0 was read: resurrected there (a
    /// priest, a leaf), not respawned elsewhere. What stays open is that autohunt is off, until
    /// it hunts again: shown in the tracker, never reminded of (see `revived`).
    pub fn alive_on_death_map(&mut self) {
        if self.incident == Some(Incident::HpZero) && self.alive_again && !self.hp_dead {
            self.incident = Some(Incident::AutohuntOff { since: self.incident_at });
            self.cause = None;
            self.after_death = true;
        }
    }

    /// A fresh read of the autohunt icon from a live (not frozen) picture.
    pub fn autohunt(&mut self, now: f64, state: AutoHunt) -> Option<Event> {
        self.hunt_read = true;
        self.hunt_last = Some(state);
        match state {
            AutoHunt::On => {
                self.moved = None;
                self.last_on = Some(now);
                self.on_reads += 1;
                self.off_since = None;
                self.off_reads = 0;
                self.off_by_player = false;
                // Hunting again: what showed a death before is over.
                if self.on_reads >= 2 && !self.hp_dead && !self.hp_one {
                    self.death_seen = false;
                    self.trip = None;
                }
                // Hunting again: the next incident may send a message.
                let in_town = self.map.as_deref().and_then(town_of).is_some();
                if self.incident.is_some() && self.on_reads >= 2 && !self.hp_dead && !in_town {
                    return self.resolve(now);
                }
                None
            }
            AutoHunt::Off => {
                self.on_reads = 0;
                self.last_on?;
                // Left the farm map while hunting, and autohunt is off here: respawned, when the
                // game showed the death (else the player moved it: a stop like any other).
                if let Some((from, to)) = self.moved.take().filter(|_| self.death_seen) {
                    if let Some(ev) = self.start(now, Incident::Respawn { map: to, from }) {
                        return Some(ev);
                    }
                }
                // In a town autohunt off is no stop: nobody hunts there. A stop counts from the
                // first read outside it.
                if self.in_town() {
                    (self.off_since, self.off_reads) = (None, 0);
                    return None;
                }
                if self.off_since.is_none() {
                    let last_on = self.last_on.unwrap_or(now);
                    self.off_by_player = self.player_at.is_some_and(|t| t >= last_on - PLAYER_OFF_MARGIN);
                }
                let since = *self.off_since.get_or_insert(now);
                self.off_reads += 1;
                // Clicked off by hand: the player knows, until it runs again.
                if self.off_by_player {
                    return None;
                }
                (now - since >= AUTOHUNT_OFF_SECS && self.off_reads >= 2).then(|| self.start(now, Incident::AutohuntOff { since })).flatten()
            }
        }
    }

    /// The client lost its connection (`disconnected`) or hangs (Windows counts its window as not
    /// responding).
    pub fn lost(&mut self, now: f64, disconnected: bool) -> Option<Event> {
        self.start(now, if disconnected { Incident::Disconnected } else { Incident::Frozen })
    }

    /// The client of the character's own vending shop lost its connection: the shop is gone with
    /// it, which the message says ("Wie: der Verkaufsstand war offen").
    pub fn lost_shop(&mut self, now: f64) -> Option<Event> {
        let mut e = self.start(now, Incident::Disconnected)?;
        let cause = tr!("der Verkaufsstand war offen").to_string();
        e.cause = Some(cause.clone());
        self.cause = Some(cause);
        Some(e)
    }

    /// The character's client window vanished.
    pub fn gone(&mut self, now: f64) {
        if self.incident.is_none() && self.hunted_recently(now, 120.0) && self.last_on.is_some() {
            self.gone_since.get_or_insert(now);
        }
    }

    /// Called every tick: whether the character is on one of the client windows.
    pub fn present(&mut self, now: f64, present: bool) -> Option<Event> {
        if present {
            self.gone_since = None;
            return None;
        }
        let since = self.gone_since?;
        if now - since < GONE_SECS {
            return None;
        }
        self.gone_since = None;
        self.start(now, Incident::Closed)
    }

    pub fn waiting_gone(&self) -> bool {
        self.gone_since.is_some()
    }

    /// A card was picked up while farming.
    pub fn card(&mut self, now: f64, item: &str) -> Event {
        self.cards.push_back((now, item.to_string()));
        while self.cards.len() > 20 {
            self.cards.pop_front();
        }
        self.event(now, What::Card(item.to_string()))
    }

    /// One of the items chosen for messages was picked up while farming.
    pub fn item(&mut self, now: f64, item: &str) -> Event {
        self.event(now, What::Item(item.to_string()))
    }

    /// The newest card found within `CARD_SHOW_SECS`.
    pub fn recent_card(&self, now: f64) -> Option<&str> {
        self.cards.back().filter(|c| now - c.0 <= CARD_SHOW_SECS).map(|c| c.1.as_str())
    }

    /// All cards found since the tracker started (time, name), oldest first.
    pub fn cards(&self) -> impl Iterator<Item = &(f64, String)> {
        self.cards.iter()
    }

    /// Status line for the character's row while an incident shows, e.g. "Tot · jetzt in
    /// Prontera". Lost connections and frozen clients are shown by the tracker already.
    pub fn status(&self, clock: &dyn Fn(f64) -> String) -> Option<String> {
        let town = self.map.as_deref().and_then(town_of);
        match self.incident.as_ref()? {
            Incident::HpZero | Incident::Town { full: None, .. } => {
                if self.hp_dead {
                    Some(tr!("Tot").into())
                } else if let Some(t) = town {
                    Some(trf!("Tot · jetzt in {}", t))
                } else {
                    // Alive again, the picture has not told where yet.
                    Some(tr!("Nach dem Tod wieder am Leben").into())
                }
            }
            Incident::Town { full: Some(_), .. } => town.map(|t| trf!("In der Stadt · {} (Inventar war voll)", t)),
            Incident::Respawn { map, .. } => (self.map.as_deref() == Some(map.as_str())).then(|| trf!("Tot · jetzt auf {}", map)),
            Incident::AutohuntOff { since } => (self.hunt_last == Some(AutoHunt::Off)).then(|| trf!("Autohunt gestoppt seit {}", clock(*since))),
            Incident::NoProgress { since, max_level: true } => Some(trf!("Keine Beute/Bewegung seit {}", clock(*since))),
            Incident::NoProgress { since, max_level: false } => Some(trf!("Keine EXP/Zeny seit {}", clock(*since))),
            Incident::Disconnected | Incident::Frozen | Incident::Closed | Incident::LeftGame { .. } => None,
        }
    }
}

/// One character in the overview that goes with every message.
#[derive(Clone, Debug, PartialEq)]
pub struct CharLine {
    pub name: String,
    pub map: Option<String>,
    /// Weight share (0..1) and seconds until the inventory counts as full.
    pub share: Option<f64>,
    pub full_in: Option<f64>,
    /// It hunts but its inventory does not get full: it picks nothing up, or only now and then
    /// (`rare_loot`).
    pub no_loot: bool,
    pub rare_loot: bool,
    pub autohunt: Option<bool>,
    /// What is wrong, as the tracker shows it ("Tot · jetzt in Prontera", "Verbindung getrennt …").
    pub problem: Option<String>,
}

/// Inventories that fill within this time count as "bald voll".
pub const SOON_FULL_SECS: f64 = 7200.0;

/// The overview added to every message: who is dead or stopped, who is soon full and when, and
/// every character's weight. `at` turns seconds from now into a time of day ("19:20").
pub fn overview(chars: &[CharLine], low_pct: u8, now_text: &str, at: &dyn Fn(f64) -> String) -> String {
    let mut out = trf!("Übersicht {}:", now_text);
    let problems: Vec<&CharLine> = chars.iter().filter(|c| c.problem.is_some()).collect();
    if !problems.is_empty() {
        out.push('\n');
        out.push_str(tr!("Probleme:"));
        for c in &problems {
            out.push('\n');
            out.push_str(&trf!("• {}: {}", c.name, c.problem.as_deref().unwrap_or_default()));
        }
    }
    let mut soon: Vec<&CharLine> = chars
        .iter()
        .filter(|c| c.autohunt == Some(true) && !c.no_loot && (c.full_in.is_some_and(|s| s <= SOON_FULL_SECS) || c.share.is_some_and(|w| w * 100.0 >= low_pct as f64)))
        .collect();
    soon.sort_by(|a, b| a.full_in.unwrap_or(f64::MAX).total_cmp(&b.full_in.unwrap_or(f64::MAX)));
    if soon.is_empty() {
        let next = chars.iter().filter(|c| c.autohunt == Some(true)).filter_map(|c| c.full_in.map(|s| (s, c))).min_by(|a, b| a.0.total_cmp(&b.0));
        out.push('\n');
        match next {
            Some((s, c)) => out.push_str(&trf!("Bald voll: keiner. Als Nächstes {} in {} (gegen {})", c.name, duration_words(s), at(s))),
            None => out.push_str(tr!("Bald voll: keiner")),
        }
    } else {
        out.push('\n');
        out.push_str(tr!("Bald voll:"));
        for c in &soon {
            let share = c.share.map_or(String::new(), |w| format!("{}, ", pct0(w)));
            out.push('\n');
            match c.full_in {
                Some(s) if s <= 0.0 => out.push_str(&trf!("• {}: {}voll", c.name, share)),
                Some(s) => out.push_str(&trf!("• {}: {}voll in {} (gegen {})", c.name, share, duration_words(s), at(s))),
                None => out.push_str(&trf!("• {}: {}Zeit noch unbekannt", c.name, share)),
            }
        }
    }
    out.push('\n');
    out.push_str(tr!("Alle Chars:"));
    for c in chars {
        let mut parts = vec![c.share.map_or(tr!("Gewicht ?").to_string(), pct0)];
        match (c.autohunt, c.full_in) {
            (Some(false), _) => parts.push(tr!("Autohunt aus").into()),
            _ if c.no_loot => parts.push(if c.rare_loot { tr!("lootet selten") } else { tr!("lootet nicht") }.into()),
            (_, Some(s)) if s <= 0.0 => parts.push(tr!("voll").into()),
            (_, Some(s)) => parts.push(trf!("voll in {}", duration_words(s))),
            _ => {}
        }
        if let Some(m) = &c.map {
            parts.push(m.clone());
        }
        let mark = if c.problem.is_some() { " ⚠️" } else { "" };
        out.push('\n');
        out.push_str(&trf!("• {}{}: {}", c.name, mark, parts.join(" · ")));
    }
    out
}

/// Decides which notes go out: connected, the switch for the kind on, the character not muted,
/// and not the same kind for the same character within `COOLDOWN_SECS`.
#[derive(Default)]
pub struct Gate {
    sent: HashMap<(String, String), f64>,
}

impl Gate {
    pub fn pass(&mut self, note: &Note, cfg: &TelegramConfig, now: f64) -> bool {
        if !cfg.any_channel() || !cfg.wants_note(note) || cfg.silenced(&note.char, note.category) {
            return false;
        }
        let k = (note.char.to_lowercase(), note.key.clone());
        if self.sent.get(&k).map_or(false, |t| now - t < COOLDOWN_SECS) {
            return false;
        }
        self.sent.insert(k, now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: f64 = 0.68;

    fn clock(t: f64) -> String {
        let m = 14 * 60 + 30 + (t / 60.0) as i64;
        format!("{:02}:{:02}", m / 60, m % 60)
    }

    /// A map change, the last picture of the old map showing the icon as last read.
    fn left(w: &mut CharWatch, now: f64, from: &str, to: &str, full: f64) -> Option<Event> {
        let there = w.hunt_last;
        w.map_changed(now, from, to, full, there)
    }

    fn hunting(name: &str, map: &str) -> CharWatch {
        let mut w = CharWatch::new(name);
        w.set_map(map);
        w.autohunt(0.0, AutoHunt::On);
        w.autohunt(5.0, AutoHunt::On);
        w
    }

    fn kinds(evs: &[Event]) -> Vec<What> {
        evs.iter().map(|e| e.what.clone()).collect()
    }

    #[test]
    fn town_names_from_the_map_box() {
        for (read, town) in [
            ("Prontera", "Prontera"),
            ("Pr0ntera", "Prontera"),
            ("Comodo the Bea", "Comodo"),
            ("Comodo the Beach Town", "Comodo"),
            ("Cornodo the Bea", "Comodo"),
            ("Izlude the Satellite", "Izlude"),
            ("Geffen the City of", "Geffen"),
            ("Geffen the Clty of", "Geffen"),
            ("Payon the Mountain", "Payon"),
            ("Payon Archer Village", "Payon Archer Village"),
            ("Morroc the Desert", "Morroc"),
            ("Morroc Ruins", "Morroc Ruins"),
            ("Alberta the Port City", "Alberta"),
            ("Al De Baran the Bor", "Al De Baran"),
            ("Lutie the Snow Village", "Lutie"),
            ("Utan Tribe's Vil", "Umbala"),
            ("Nordfeld", "Nordfeld"),
            ("NordfeId", "Nordfeld"),
            ("Juno", "Juno"),
            ("Hugel the City of Bad", "Hugel"),
            ("Lighthalz", "Lighthalzen"),
        ] {
            assert_eq!(town_of(read), Some(town), "{read:?}");
        }
    }

    #[test]
    fn farm_maps_are_no_town() {
        for read in [
            "Nordfeld Cave 2F",
            "Nordfeld Cave 1F",
            "Nordfeld Hills",
            "Nordfeld Plains",
            "Nordfeld Defense Battle",
            "Inside Nordfeld",
            "Prontera Field",
            "Prontera Market Street",
            "Prontera Castle B1F",
            "Inside Prontera",
            "Payon Cave 1F",
            "Payon Forest",
            "Payon Market Street",
            "Geffen Field",
            "Geffen Tower",
            "Geffen Dungeon B1F",
            "Izlude Shipwreck 1F",
            "Undersea Cave 1F",
            "Northern Cave Lu",
            "Comodo Small Theater",
            "Lutie Field",
            "Lutie Plaza",
            "Morroc Eden",
            "Sograt Desert 04",
            "Clock Tower 1F",
            "Glast Heim",
            "Orc Village",
            "Umbala Hoomga Forest",
            "Rachel Field",
            "Byalan Island 1F",
            "Ant Hell",
            "Culvert",
            "Mora",
        ] {
            // "Mora" alone is a town of the main game; the others must never match.
            if read == "Mora" {
                continue;
            }
            assert_eq!(town_of(read), None, "{read:?}");
        }
        assert_eq!(town_of(""), None);
        assert_eq!(town_of("Pro"), None);
    }

    #[test]
    fn weight_crossings_with_confirmation_and_rearm() {
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        let mut all = Vec::new();
        let mut t = 10.0;
        let mut read = |w: &mut CharWatch, cur: u32| {
            t += 5.0;
            let e = w.weight(t, cur, 3500, [55, 66]);
            all.extend(e.clone());
            e
        };
        assert!(read(&mut w, 1800).is_empty(), "51 %: below");
        assert!(read(&mut w, 1850).is_empty());
        assert!(read(&mut w, 1925).is_empty(), "first read at 55 %: not yet confirmed");
        let e = read(&mut w, 1930);
        assert_eq!(kinds(&e), vec![What::Weight { step: 0, pct: 55, cur: 1930, max: 3500, full_in: None, no_loot: false, rare_loot: false, pots: None }]);
        assert_eq!(e[0].map.as_deref(), Some("Nordfeld Cave 2F"));
        assert!(read(&mut w, 1940).is_empty(), "one message per crossing");
        // Dropping a little below and back does not re-arm.
        assert!(read(&mut w, 1850).is_empty());
        assert!(read(&mut w, 1840).is_empty());
        assert!(read(&mut w, 1930).is_empty());
        assert!(read(&mut w, 1935).is_empty());
        // 66 %.
        assert!(read(&mut w, 2310).is_empty());
        assert_eq!(kinds(&read(&mut w, 2320)), vec![What::Weight { step: 1, pct: 66, cur: 2320, max: 3500, full_in: None, no_loot: false, rare_loot: false, pots: None }]);
        // Storage run: well below both, then up again.
        assert!(read(&mut w, 500).is_empty());
        assert!(read(&mut w, 510).is_empty());
        assert!(read(&mut w, 1930).is_empty());
        assert_eq!(kinds(&read(&mut w, 1931)), vec![What::Weight { step: 0, pct: 55, cur: 1931, max: 3500, full_in: None, no_loot: false, rare_loot: false, pots: None }]);
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn weight_misreads_and_stale_reads_do_not_count() {
        let mut w = hunting("Bandito", "Nordfeld Cave 2F");
        assert!(w.weight(10.0, 1000, 3500, [55, 66]).is_empty());
        assert!(w.weight(15.0, 1010, 3500, [55, 66]).is_empty());
        // A single misread spike.
        assert!(w.weight(20.0, 2500, 3500, [55, 66]).is_empty());
        assert!(w.weight(25.0, 1020, 3500, [55, 66]).is_empty());
        // Two high reads, but with a different maximum (misread) or too far apart (stale).
        assert!(w.weight(30.0, 2400, 3500, [55, 66]).is_empty());
        assert!(w.weight(35.0, 2400, 3600, [55, 66]).is_empty());
        assert!(w.weight(500.0, 2410, 3600, [55, 66]).is_empty(), "minutes apart");
        // Already above at the start: no crossing seen, no message.
        let mut s = hunting("Sinx", "Payon Cave 1F");
        assert!(s.weight(0.0, 2000, 3500, [55, 66]).is_empty());
        assert!(s.weight(5.0, 2001, 3500, [55, 66]).is_empty());
        assert!(s.weight(10.0, 2350, 3500, [55, 66]).is_empty());
        assert_eq!(kinds(&s.weight(15.0, 2352, 3500, [55, 66])), vec![What::Weight { step: 1, pct: 66, cur: 2352, max: 3500, full_in: None, no_loot: false, rare_loot: false, pots: None }], "66 % armed from 57 %");
        // Jumping over both thresholds sends only the higher one.
        let mut j = hunting("Jump", "Payon Cave 1F");
        j.weight(0.0, 1000, 3500, [55, 66]);
        j.weight(5.0, 1000, 3500, [55, 66]);
        j.weight(10.0, 2400, 3500, [55, 66]);
        let e = j.weight(15.0, 2400, 3500, [55, 66]);
        assert_eq!(kinds(&e), vec![What::Weight { step: 1, pct: 66, cur: 2400, max: 3500, full_in: None, no_loot: false, rare_loot: false, pots: None }]);
    }

    #[test]
    fn heavy_potters_get_one_message_per_step_of_their_loot() {
        // JustSage carries 2050 weight of Blue Herbs and drinks 5 weight of them at every read,
        // while a heavy pickup brings 500 every 100 reads: the real weight swings between 60 and
        // 74 % across the 65 % step, the weight without the herbs only climbs.
        let (mut real, mut plain) = (hunting("JustSage", "Northern Cave Lu"), hunting("JustSage", "Northern Cave Lu"));
        let (mut sent, mut sent_plain) = (Vec::new(), Vec::new());
        for k in 0..400u32 {
            let t = k as f64 * 5.0;
            let loot = 290 + 500 * ((k + 50) / 100);
            let herbs = 2050 - 5 * k;
            sent.extend(real.weight_with_pots(t, loot + herbs, 3500, [50, 65], Some(herbs)));
            sent_plain.extend(plain.weight(t, loot + herbs, 3500, [50, 65]));
        }
        // By the real weight, 65 % was crossed again with every pickup.
        assert_eq!(sent_plain.len(), 4, "{sent_plain:#?}");
        // By the weight without the herbs: 50 % once, 65 % once.
        let steps: Vec<u8> = sent.iter().map(|e| if let What::Weight { pct, .. } = e.what { pct } else { 0 }).collect();
        assert_eq!(steps, vec![50, 65], "{sent:#?}");
        let t = sent[1].telegram_text(&clock);
        assert!(t.starts_with("⚖️ JustSage: Gewicht ohne Pots 65 % (2290/3500), mit Pots "), "{t}");
    }

    #[test]
    fn pots_mode_without_the_potions_weight_sends_no_weight_message() {
        // A char on 19.10.2026: 1900 of 5500 loot, then about 2900 weight of potions out of
        // storage, their count not read yet: 87 % with them, 35 % without.
        let (mut w, mut whole) = (hunting("Potter", "Nordfeld Cave 2F"), hunting("Potter", "Nordfeld Cave 2F"));
        let steps = [50, 65];
        for (t, cur) in [(0.0, 2000), (5.0, 2003)] {
            assert!(w.weight_with_pots(t, cur, 5500, steps, Some(100)).is_empty());
            assert!(whole.weight(t, cur, 5500, steps).is_empty());
        }
        let mut by_whole = Vec::new();
        for (t, cur) in [(10.0, 4804), (15.0, 4804), (20.0, 4806)] {
            w.weight_pots_unknown(cur, 5500);
            by_whole.extend(whole.weight(t, cur, 5500, steps));
        }
        // By the whole weight that was the message of 16:45 ...
        assert_eq!(kinds(&by_whole), vec![What::Weight { step: 1, pct: 65, cur: 4804, max: 5500, full_in: None, no_loot: false, rare_loot: false, pots: None }]);
        // ... while the whole weight is still known here (over 90 % no skills).
        assert_eq!(w.weight_share, Some(4806.0 / 5500.0));
        // Counted at last: 1906 without them, nothing to say.
        assert!(w.weight_with_pots(25.0, 4806, 5500, steps, Some(2900)).is_empty());
        // The steps were left alone: the loot reaching 50 % is reported, once.
        assert!(w.weight_with_pots(30.0, 4260, 5500, steps, Some(1500)).is_empty(), "first read at 50 %");
        let e = w.weight_with_pots(35.0, 4262, 5500, steps, Some(1500));
        assert_eq!(kinds(&e), vec![What::Weight { step: 0, pct: 50, cur: 4262, max: 5500, full_in: None, no_loot: false, rare_loot: false, pots: Some(1500) }]);
    }

    #[test]
    fn town_change_after_a_death_seen_is_death() {
        let v = |cur| Some(Vital { cur, max: 3121 });
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        // HP 1 read (dead, the EXP penalty not seen), then it respawns in town.
        assert!(w.hp(50.0, v(1), true).is_none());
        let e = left(&mut w, 60.0, "Nordfeld Cave 2F", "Prontera", FULL).expect("tot");
        assert_eq!(e.what, What::Incident(Incident::Town { town: "Prontera".into(), from: "Nordfeld Cave 2F".into(), full: None }));
        assert_eq!(e.telegram_text(&clock), "☠️ Lisel_Hexe ist gestorben: jetzt in Prontera (vorher Nordfeld Cave 2F) · 14:31");
        assert_eq!(w.status(&clock).as_deref(), Some("Tot · jetzt in Prontera"));
        // Walking around in town, and back out: no further message.
        assert!(left(&mut w, 70.0, "Prontera", "Prontera Field", FULL).is_none());
        assert!(left(&mut w, 80.0, "Prontera Field", "Prontera", FULL).is_none());
        // Hunting again on the farm map re-arms, and what showed the death is over.
        left(&mut w, 100.0, "Prontera", "Nordfeld Cave 2F", FULL);
        w.hp(105.0, v(3121), true);
        w.autohunt(110.0, AutoHunt::On);
        assert!(w.incident().is_some(), "one read is not enough");
        w.autohunt(115.0, AutoHunt::On);
        assert!(w.incident().is_none());
        assert!(left(&mut w, 200.0, "Nordfeld Cave 2F", "Comodo the Bea", FULL).is_none(), "a trip to town");
        left(&mut w, 300.0, "Comodo the Bea", "Nordfeld Cave 2F", FULL);
        w.autohunt(310.0, AutoHunt::On);
        w.autohunt(315.0, AutoHunt::On);
        w.hp(400.0, v(0), true).expect("dead");
        assert!(left(&mut w, 420.0, "Nordfeld Cave 2F", "Comodo the Bea", FULL).is_none(), "told by its HP 0 already");
        assert_eq!(w.status(&clock).as_deref(), Some("Tot"));
    }

    /// Up to 1.3.282 every change from a farm map into a town with autohunt on was "vermutlich
    /// gestorben": -Sandra- on 8.11.2026 at 18:29 to Prontera, I-Farm-Everything on 19.10. to
    /// Prontera Market Street, with no HP 0 before. A trip to town is the player's unless the
    /// game showed a death.
    #[test]
    fn town_trip_without_a_death_seen_is_no_death() {
        let mut w = hunting("-Sandra-", "Clock Tower B4F");
        assert!(w.death_window(10.0, false, true).is_none());
        assert!(left(&mut w, 60.0, "Clock Tower B4F", "Prontera", FULL).is_none());
        assert!(w.incident().is_none());
        assert_eq!(w.status(&clock), None);
        // Autohunt off in town is no stop either.
        assert!(w.autohunt(70.0, AutoHunt::Off).is_none());
        assert!(w.autohunt(200.0, AutoHunt::Off).is_none());
        assert!(w.incident().is_none());
        // The game's death box in town after all: it died before and respawned there.
        let e = w.death_window(210.0, true, false).expect("tot");
        assert_eq!(e.what, What::Incident(Incident::Town { town: "Prontera".into(), from: "Clock Tower B4F".into(), full: None }));
        assert_eq!(e.telegram_text(&clock), "☠️ -Sandra- ist gestorben: jetzt in Prontera (vorher Clock Tower B4F) · 14:33\nWie: Todes-Fenster des Spiels „The player has died.“");
        assert!(w.death_window(220.0, true, false).is_none(), "the same box");
    }

    #[test]
    fn the_games_death_box_is_a_death() {
        let v = |cur| Some(Vital { cur, max: 6094 });
        let mut w = hunting("ThisIsAFK!", "Clock Tower B2F");
        assert!(w.hp(5.0, v(3000), true).is_none());
        assert!(w.death_window(10.0, false, true).is_none(), "hunting, no box");
        // Dead with HP 1, the EXP penalty not seen (the bar unreadable): the box tells it.
        assert!(w.hp(20.0, v(1), true).is_none());
        let e = w.death_window(24.0, true, false).expect("tot");
        assert_eq!(e.what, What::Incident(Incident::HpZero));
        assert_eq!(e.telegram_text(&clock), "☠️ ThisIsAFK! ist tot · Clock Tower B2F · 14:30\nWie: HP 1/6094 gelesen, Todes-Fenster des Spiels „The player has died.“");
        assert_eq!(w.status(&clock).as_deref(), Some("Tot"));
        // The mouse pointer over it for a look, then the same box again: no second death.
        assert!(w.death_window(30.0, false, false).is_none());
        assert!(w.death_window(40.0, true, false).is_none());
        assert!(w.hp(45.0, v(1), true).is_none());
        // Resurrected, the box left open, hunting again with it: still that box.
        assert!(w.hp(50.0, v(300), true).is_none());
        assert!(w.death_window(55.0, true, true).is_none());
        w.autohunt(56.0, AutoHunt::On);
        w.autohunt(57.0, AutoHunt::On);
        assert!(w.incident().is_none(), "hunts again");
        // Stopped by the player, the old box still open: no death.
        assert!(w.death_window(70.0, true, false).is_none());
        // The box clicked away while hunting, then a new one: a new death.
        assert!(w.death_window(80.0, false, true).is_none());
        assert_eq!(w.death_window(90.0, true, false).map(|e| e.what), Some(What::Incident(Incident::HpZero)));
    }

    #[test]
    fn a_box_open_since_before_the_tracker_looked() {
        let v = |cur| Some(Vital { cur, max: 6094 });
        // Alive, the box hours old: nothing.
        let mut w = CharWatch::new("ThisIsAFK!");
        w.set_map("Clock Tower B2F");
        assert!(w.hp(1.0, v(6094), true).is_none());
        assert!(w.death_window(2.0, true, false).is_none());
        assert!(w.incident().is_none());
        // Lying there dead (HP 1) with it: dead.
        let mut d = CharWatch::new("ThisIsAFK!");
        d.set_map("Clock Tower B2F");
        assert!(d.hp(1.0, v(1), true).is_none());
        assert_eq!(d.death_window(2.0, true, false).map(|e| e.what), Some(What::Incident(Incident::HpZero)));
    }

    #[test]
    fn hp_and_box_of_one_death_are_one_message() {
        let v = |cur| Some(Vital { cur, max: 5153 });
        let mut w = hunting("Holycashcow", "Clock Tower B2F");
        assert!(w.death_window(1.0, false, true).is_none());
        w.hp(10.0, v(1), true);
        assert!(w.exp_drop(10.5).is_some(), "dead by HP 1 and the EXP penalty");
        // Resurrected 6 s later (13.11.2026 16:08:27 → 16:08:33), then the scan sees the box.
        assert!(w.hp(16.0, v(183), true).is_none());
        assert!(w.death_window(18.0, true, false).is_none(), "the box of that death");
    }

    #[test]
    fn overview_names_who_is_soon_full_and_who_has_problems() {
        let line = |name: &str, share: f64, full_in: Option<f64>, hunt: bool, problem: Option<&str>| CharLine {
            name: name.into(),
            map: Some("Nordfeld Cave 2F".into()),
            share: Some(share),
            full_in,
            no_loot: false,
            rare_loot: false,
            autohunt: Some(hunt),
            problem: problem.map(String::from),
        };
        let chars = vec![
            line("-Bianca-", 0.14, Some(80000.0), true, None),
            line("JustAutoHunt", 0.61, Some(2100.0), true, None),
            line("Lisel_Hexe", 0.52, Some(9000.0), true, None),
            line("Bandito", 0.31, None, false, Some("Tot · jetzt in Prontera")),
            // Hunts without picking anything up, its weight high from before: never "soon full".
            CharLine { no_loot: true, ..line("JustSage", 0.58, None, true, None) },
            // Its autohunt picks up cards only: it loots, but its inventory does not fill either.
            CharLine { no_loot: true, rare_loot: true, ..line("ThisIsNuts!", 0.32, None, true, None) },
        ];
        let at = |s: f64| format!("+{}m", (s / 60.0).round());
        let o = overview(&chars, 50, "18:45", &at);
        assert!(o.starts_with("Übersicht 18:45:"), "{o}");
        assert!(o.contains("Probleme:\n• Bandito: Tot · jetzt in Prontera"), "{o}");
        assert!(o.contains("Bald voll:\n• JustAutoHunt: 61 %, voll in 35 min (gegen +35m)\n• Lisel_Hexe: 52 %, voll in 2 h 30 min (gegen +150m)"), "{o}");
        assert!(o.contains("• -Bianca-: 14 % · voll in 22 h 13 min · Nordfeld Cave 2F"), "{o}");
        assert!(o.contains("• Bandito ⚠️: 31 % · Autohunt aus"), "{o}");
        assert!(o.contains("• JustSage: 58 % · lootet nicht · Nordfeld Cave 2F"), "{o}");
        assert!(o.contains("• ThisIsNuts!: 32 % · lootet selten · Nordfeld Cave 2F"), "{o}");
        assert!(!o.contains("JustSage: 58 %, "), "{o}");
        let calm = overview(&chars[..1], 50, "18:45", &at);
        assert!(calm.contains("Bald voll: keiner. Als Nächstes -Bianca- in 22 h 13 min"), "{calm}");
    }

    /// Where nobody hunts (a town, the inside of one) nothing about hunting goes out: no "no EXP",
    /// no stopped autohunt, no weight step; a stop told before ends there without a message.
    #[test]
    fn walking_around_in_town_sends_nothing() {
        let steady = |w: &mut CharWatch, until: f64| {
            let mut t = 0.0;
            while t <= until {
                w.progress(t, true, true);
                t += 10.0;
            }
        };
        // Then nothing for 5 minutes, read every 10 s: what it tells.
        let quiet = |w: &mut CharWatch, from: f64| {
            let mut told = None;
            let mut t = from;
            while t <= from + 300.0 {
                told = told.or(w.progress(t, false, true));
                t += 10.0;
            }
            told
        };
        // I-Farm-Everything on 22.10.2026: a long run with autohunt off (by hand), then into
        // Prontera Market Street.
        let mut w = hunting("I-Farm-Everything", "Nordfeld Cave 2F");
        w.player_input(8.0);
        assert_eq!(w.autohunt(10.0, AutoHunt::Off), None);
        steady(&mut w, 1200.0);
        assert!(left(&mut w, 1205.0, "Nordfeld Cave 2F", "Prontera Market Street", FULL).is_none());
        for k in 0..400 {
            let now = 1210.0 + k as f64 * 10.0;
            assert_eq!(w.progress(now, false, true), None, "{now}");
            assert_eq!(w.autohunt(now, AutoHunt::Off), None, "{now}");
            assert_eq!(w.remind(now), None, "{now}");
        }
        assert_eq!(w.incident(), None);
        // Back out on the farm map: the quiet time in town is no stop either.
        assert!(left(&mut w, 5300.0, "Prontera Market Street", "Nordfeld Cave 2F", FULL).is_none());
        assert_eq!(w.progress(5310.0, false, true), None);
        assert_eq!(w.progress(5700.0, false, true), None);

        // "No EXP" told on the farm map, then to town to sort it out: ends without a message, no
        // reminders, and no "all green" when it hunts again.
        let mut w = hunting("Khabib_Normagomedov", "Nordfeld Cave 2F");
        steady(&mut w, 1200.0);
        quiet(&mut w, 1210.0).expect("no progress");
        w.autohunt(1510.0, AutoHunt::Off);
        assert!(left(&mut w, 1520.0, "Nordfeld Cave 2F", "Inside Prontera", FULL).is_none());
        assert_eq!(w.progress(1530.0, false, true), None);
        assert_eq!(w.incident(), None);
        assert_eq!(w.take_ended(), vec![(1500.0, 1530.0)], "its line in the protocol gets the end");
        assert_eq!(w.remind(2200.0), None);
        assert!(left(&mut w, 2300.0, "Inside Prontera", "Nordfeld Cave 2F", FULL).is_none());
        w.autohunt(2310.0, AutoHunt::On);
        assert_eq!(w.autohunt(2315.0, AutoHunt::On), None);

        // Autohunt on in town, then off: no stop. Outside it counts again.
        let mut w = hunting("Mafioso", "Prontera Market Street");
        w.autohunt(10.0, AutoHunt::Off);
        assert_eq!(w.autohunt(200.0, AutoHunt::Off), None);
        assert!(left(&mut w, 210.0, "Prontera Market Street", "Prontera Field (prt_fild08)", FULL).is_none());
        w.autohunt(220.0, AutoHunt::On);
        w.autohunt(230.0, AutoHunt::Off);
        assert!(w.autohunt(300.0, AutoHunt::Off).is_some());

        // Buying in town lifts the weight over a step: crossed, without a message, and no message
        // for it on the farm map after.
        let mut w = hunting("OnlySage", "Prontera");
        for (t, cur) in [(10.0, 1800), (15.0, 1810), (20.0, 1930), (25.0, 1935)] {
            assert!(w.weight(t, cur, 3500, [55, 66]).is_empty());
        }
        assert!(left(&mut w, 30.0, "Prontera", "Nordfeld Cave 2F", FULL).is_none());
        assert!(w.weight(35.0, 1940, 3500, [55, 66]).is_empty());
        assert!(w.weight(40.0, 1945, 3500, [55, 66]).is_empty());
        // The Nordfeld Defense Battle is fought in, though the client counts it among its towns.
        let mut w = hunting("Fiese_Hexe", "Nordfeld Defense Battle");
        steady(&mut w, 1200.0);
        assert!(quiet(&mut w, 1210.0).is_some());
    }

    /// Dead and respawned in a town: reminded of while it stands on the spot it respawned on
    /// (nobody looks after it), no more once it walks there (the user on 23.10.2026).
    #[test]
    fn a_death_in_town_is_reminded_of_until_the_char_walks() {
        let dead = |w: &mut CharWatch, t: f64| w.hp(t, Some(Vital { cur: 0, max: 3033 }), true).expect("dead");
        // Knechtus_Maximus on 21.10.2026: dead in Nordfeld Cave 2F at 02:45, respawned in Morroc,
        // reminded of hourly until 08:15 while it stood there.
        let mut w = hunting("Knechtus_Maximus", "Nordfeld Cave 2F");
        dead(&mut w, 100.0);
        assert!(!w.wants_spot(), "not in a town yet");
        assert!(left(&mut w, 110.0, "Nordfeld Cave 2F", "Morroc, the Desert City", FULL).is_none());
        assert!(w.wants_spot());
        w.stands_at((156, 46));
        // A cell or two is no walking.
        w.stands_at((157, 46));
        w.stands_at((156, 48));
        for t in [711.0, 1911.0, 5511.0, 9111.0] {
            assert!(w.remind(t).is_some(), "{t}");
        }
        // It walks: no more reminders, also after it left the town.
        w.stands_at((150, 60));
        assert!(!w.wants_spot());
        assert_eq!(w.remind(12711.0), None);
        assert!(left(&mut w, 12800.0, "Morroc, the Desert City", "Sograt Desert", FULL).is_none());
        assert_eq!(w.remind(16400.0), None);
        assert!(w.incident().is_some(), "the death stays open until it hunts again");
        // Alive, dead again, respawned in town: this death is reminded of again.
        w.hp(17000.0, Some(Vital { cur: 2500, max: 3033 }), true);
        dead(&mut w, 17100.0);
        assert!(left(&mut w, 17110.0, "Sograt Desert", "Morroc, the Desert City", FULL).is_none());
        w.stands_at((156, 46));
        assert!(w.remind(17711.0).is_some());
        // Walked in town after a death read on the farm map: the same.
        w.stands_at((170, 46));
        assert_eq!(w.remind(18911.0), None);
    }

    #[test]
    fn open_incidents_are_reported_again() {
        let mut w = hunting("ThatIsNuts!", "Undersea Cave 1F");
        let first = w.lost(100.0, true).expect("disconnected");
        assert_eq!(first.since, None);
        assert_eq!(w.remind(500.0), None);
        let again = w.remind(710.0).expect("after 10 minutes");
        assert_eq!(again.since, Some(100.0));
        assert!(again.telegram_text(&clock).starts_with("🔁 Noch immer, seit "), "{}", again.telegram_text(&clock));
        assert_eq!(again.alert_text(), None);
        assert_eq!(w.remind(1500.0), None);
        assert!(w.remind(1910.0).is_some(), "30 minutes");
        assert_eq!(w.remind(4000.0), None);
        assert!(w.remind(5510.0).is_some(), "then hourly");
    }

    /// -Sandra- on 18.10.2026: her battle log under her chat window, EXP only from a bar pixel
    /// every 24 minutes, her pickups about 96 s apart. A pause of six minutes between two
    /// pickups is her hunt going on, not a stop; a stop shows after six of her usual gaps.
    #[test]
    fn no_progress_waits_longer_for_a_character_whose_signs_come_rarely() {
        let mut w = hunting("-Bianca-", "Nordfeld Cave 2F");
        let pickups = [0.0, 80.0, 190.0, 260.0, 380.0, 470.0, 560.0, 700.0, 790.0, 880.0, 1000.0, 1090.0, 1200.0];
        let mut t = 0.0;
        while t <= 1200.0 {
            assert_eq!(w.progress(t, pickups.contains(&t), true), None);
            t += 10.0;
        }
        assert_eq!(w.quiet_limit(), 6.0 * 90.0, "the median gap 90 s");
        while t < 1560.0 {
            assert_eq!(w.progress(t, false, true), None, "six minutes without a pickup at {t}");
            t += 10.0;
        }
        assert_eq!(w.progress(1560.0, true, true), None);
        let mut t = 1570.0;
        while t < 1560.0 + w.quiet_limit() {
            assert_eq!(w.progress(t, false, true), None);
            t += 10.0;
        }
        let ev = w.progress(t, false, true).expect("six of her gaps without anything");
        assert_eq!(ev.what, What::Incident(Incident::NoProgress { since: 1560.0, max_level: false }));
    }

    #[test]
    fn no_progress_after_a_long_run() {
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        // 20 minutes with EXP every 30 s (ticks every 10 s).
        let mut t = 0.0;
        while t <= 1200.0 {
            assert_eq!(w.progress(t, (t as u64) % 30 == 0, true), None);
            t += 10.0;
        }
        let mut t = 1210.0;
        while t < 1500.0 {
            assert_eq!(w.progress(t, false, true), None, "under 5 minutes");
            t += 10.0;
        }
        let ev = w.progress(1500.0, false, true).expect("5 minutes without EXP or Zeny");
        assert_eq!(ev.what, What::Incident(Incident::NoProgress { since: 1200.0, max_level: false }));
        assert_eq!(ev.category(), Category::NoProgress);
        assert_eq!(w.progress(1510.0, false, true), None, "once");
        // Progress again clears it.
        assert_eq!(w.progress(1520.0, true, true), None);
        assert!(w.incident().is_none());
        // Minimized or not watched for a while: that time says nothing.
        let mut w = hunting("Sinx", "Payon Cave 1F");
        let mut t = 0.0;
        while t <= 1200.0 {
            w.progress(t, true, true);
            t += 10.0;
        }
        assert_eq!(w.progress(1300.0, false, false), None);
        assert_eq!(w.progress(1600.0, false, true), None, "minimized in between");
        // A short run before does not count.
        let mut w = hunting("Bandito", "Nordfeld Cave 2F");
        let mut t = 0.0;
        while t <= 100.0 {
            w.progress(t, true, true);
            t += 10.0;
        }
        while t <= 500.0 {
            assert_eq!(w.progress(t, false, true), None);
            t += 10.0;
        }
    }

    /// Holycashcow on 3.11.2026, level 70 on Clock Tower B2F with six more characters: no EXP on
    /// the highest level, and from 19:43:39 to 19:48:56 no pickup either while she walked on
    /// hunting; "keine EXP und kein Zeny mehr" went out at 19:48:40. Her walking is her sign of
    /// progress (the engine passes it); standing still without loot is told without EXP.
    #[test]
    fn no_progress_on_the_highest_level_is_told_without_exp() {
        let mut w = hunting("Holycashcow", "Clock Tower B2F");
        w.set_max_level(true);
        let mut t = 0.0;
        while t <= 1200.0 {
            assert_eq!(w.progress(t, (t as u64) % 60 == 0, true), None);
            t += 10.0;
        }
        // Five and a half minutes without a pickup, walking every scan.
        while t <= 1530.0 {
            assert_eq!(w.progress(t, true, true), None, "walking at {t}");
            t += 10.0;
        }
        while t < 1830.0 {
            assert_eq!(w.progress(t, false, true), None, "under 5 minutes at {t}");
            t += 10.0;
        }
        let ev = w.progress(1830.0, false, true).expect("5 minutes without loot and standing still");
        assert_eq!(ev.what, What::Incident(Incident::NoProgress { since: 1530.0, max_level: true }));
        let text = ev.telegram_text(&clock);
        assert!(!text.contains("EXP und"), "{text}");
        assert!(text.contains("keine Beute und keine Bewegung mehr gesehen"), "{text}");
        assert_eq!(ev.alert_text().as_deref(), Some("Holycashcow: keine Beute und keine Bewegung mehr"));
        assert_eq!(w.status(&clock).as_deref(), Some("Keine Beute/Bewegung seit 14:55"));
        assert_eq!(w.progress(1900.0, true, true).map(|e| e.what), Some(What::Resolved { was: Incident::NoProgress { since: 1530.0, max_level: true }, since: 1830.0 }));
    }

    #[test]
    fn death_says_how_it_happened() {
        let v = |cur: u32| Some(Vital { cur, max: 1000 });
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        for k in 0..20 {
            w.observe(10.0 + k as f64, v(900), v(400), 2);
        }
        w.observe(30.0, v(850), v(30), 6);
        w.observe(31.0, v(400), v(20), 6);
        w.observe(32.0, v(0), v(20), 5);
        let ev = w.hp(32.0, v(0), true).expect("dead");
        let cause = ev.cause.clone().unwrap();
        assert!(cause.contains("HP fast auf einen Schlag von 85 % auf 0 (2 s)"), "{cause}");
        assert!(cause.contains("SP fast leer (2 %)"), "{cause}");
        assert!(cause.contains("6 Monster"), "{cause}");
        assert!(ev.telegram_text(&clock).contains("\nWie: HP fast auf einen Schlag"));
        assert_eq!(w.cause(), Some(cause.as_str()));
        // A slow death over half a minute.
        let mut w = hunting("Bandito", "Nordfeld Cave 2F");
        for k in 0..40 {
            w.observe(10.0 + k as f64, v(1000 - k * 25), v(500), 1);
        }
        w.observe(50.0, v(0), v(500), 1);
        w.observe(51.0, v(0), v(500), 1);
        assert!(w.death_cause(51.0).unwrap().starts_with("HP langsam von 50 % auf 0 (20 s)"), "{:?}", w.death_cause(51.0));
    }

    /// Clock Tower B2F as on 3.11.2026 17:18 (OnlyAutoHunt, 94 % to 0 in 4 s), with what the
    /// tracker can tell now: the HP in numbers, a Stun on its status icons, and the hits the
    /// battle log named (General Orc beside High Orcs that look like it), taken and dealt.
    #[test]
    fn death_names_the_hp_in_numbers_the_control_states_and_the_hits() {
        let (hp, sp) = (|cur: u32| Some(Vital { cur, max: 4535 }), Some(Vital { cur: 300, max: 400 }));
        let hit = |monster: &str, dmg: u32, taken: bool| Hit { monster: monster.into(), dmg, taken };
        let mut w = hunting("OnlyAutoHunt", "Clock Tower B2F");
        for k in 0..11 {
            w.observe(100.0 + k as f64, hp(4300), sp, 1);
            w.states(100.0 + k as f64, vec![]);
        }
        w.hits(110.5, &[hit("General Orc", 1200, true), hit("General Orc", 5940, false), hit("High Orc", 800, false)]);
        w.observe(111.0, hp(2900), sp, 1);
        w.states(111.0, vec![Cc::Stun]);
        w.hits(111.5, &[hit("Solid High Orc", 410, true), hit("General Orc", 1750, true)]);
        w.observe(112.0, hp(900), sp, 2);
        w.states(112.0, vec![Cc::Stun]);
        w.hits(113.0, &[hit("General Orc", 600, true), hit("Solid High Orc", 300, true), hit("General Orc", 414, false)]);
        w.observe(113.0, hp(0), sp, 2);
        w.states(113.0, vec![]);
        let ev = w.hp(113.0, hp(0), true).expect("tot");
        assert_eq!(
            ev.cause.as_deref(),
            Some(
                "HP fast auf einen Schlag von 64 % auf 0 (2 s); 2.900 HP verloren, 1.450 pro Sekunde; größter Einbruch 2.000 HP in 1,0 s; \
                 Stun bis zum Tod (1 s lang gesehen); \
                 Kampflog der letzten 10 s: 5 Treffer erhalten, 4.260 Schaden: General Orc 3× zusammen 3.550 (größter 1.750), Solid High Orc 2× zusammen 710 (größter 410); \
                 selbst angegriffen: General Orc 2×, High Orc 1×; \
                 2 Monster gleichzeitig im Kampf; HP 0/4535 gelesen"
            )
        );
        // As OnlyAutoHunt on 4.11. 09:54: 94 % to 0 between two looks 1.5 s apart. The seconds
        // are told as measured, and the HP per second are of them (it said "(2 s)" with 2,841
        // per second then).
        let mut w = hunting("OnlyAutoHunt", "Clock Tower B2F");
        for k in 0..4 {
            w.observe(200.0 + k as f64 * 0.75, hp(4263), sp, 1);
        }
        w.observe(203.75, hp(0), sp, 1);
        let ev = w.hp(203.75, hp(0), true).expect("tot");
        assert_eq!(ev.cause.as_deref(), Some("HP fast auf einen Schlag von 94 % auf 0 (1,5 s); 4.263 HP verloren, 2.842 pro Sekunde; gegen ein Monster; HP 0/4535 gelesen"));
        // A Sleep that ended before, and looks without any control state.
        let mut w = hunting("OnlySage", "Clock Tower B2F");
        for k in 0..30 {
            w.observe(100.0 + k as f64, hp(4000 - 100 * k), sp, 1);
            w.states(100.0 + k as f64, if (10..=14).contains(&k) { vec![Cc::Sleep] } else { vec![] });
        }
        w.observe(130.0, hp(0), sp, 1);
        let cause = w.hp(130.0, hp(0), true).and_then(|e| e.cause).expect("Wie");
        assert!(cause.contains("Sleep bis 16 s vor dem Tod (4 s lang gesehen)"), "{cause}");
        let mut w = hunting("Bandito", "Clock Tower B2F");
        for k in 0..5 {
            w.observe(100.0 + k as f64, hp(4000 - 900 * k), sp, 1);
            w.states(100.0 + k as f64, vec![]);
        }
        w.observe(105.0, hp(0), sp, 1);
        let cause = w.hp(105.0, hp(0), true).and_then(|e| e.cause).expect("Wie");
        assert!(cause.contains("kein Stun, Frozen oder Sleep gesehen") && !cause.contains("Kampflog"), "{cause}");
    }

    #[test]
    fn leaving_the_farm_map_with_autohunt_off_is_death() {
        let dead = Some(Vital { cur: 1, max: 3000 });
        let mut w = hunting("JustAutoHunt", "Nordfeld Cave 2F");
        w.hp(90.0, dead, true);
        assert_eq!(left(&mut w, 100.0, "Nordfeld Cave 2F", "Nordfeld Hills", 0.68), None);
        let ev = w.autohunt(110.0, AutoHunt::Off).expect("death");
        assert_eq!(ev.what, What::Incident(Incident::Respawn { map: "Nordfeld Hills".into(), from: "Nordfeld Cave 2F".into() }));
        assert!(ev.telegram_text(&clock).contains("ist gestorben: Map gewechselt nach Nordfeld Hills"));
        assert_eq!(w.status(&clock).as_deref(), Some("Tot · jetzt auf Nordfeld Hills"));
        // No time limit: the first read of the icon on the new map decides, however late.
        let mut w = hunting("JustSage", "Nordfeld Cave 2F");
        w.hp(90.0, dead, true);
        assert_eq!(left(&mut w, 100.0, "Nordfeld Cave 2F", "Nordfeld Hills", 0.68), None);
        assert!(w.autohunt(2000.0, AutoHunt::Off).is_some());
        // No death seen (Khabib_Normagomedov on 21.10.2026, walked a floor up to Nordfeld Cave
        // 1F and stopped there): a stop, told as one.
        let mut w = hunting("Khabib_Normagomedov", "Nordfeld Cave 2F");
        assert_eq!(left(&mut w, 100.0, "Nordfeld Cave 2F", "Nordfeld Cave 1F", 0.68), None);
        assert_eq!(w.autohunt(110.0, AutoHunt::Off), None);
        let ev = w.autohunt(110.0 + AUTOHUNT_OFF_SECS, AutoHunt::Off).expect("stop");
        assert!(matches!(ev.what, What::Incident(Incident::AutohuntOff { .. })));
        // Moved on purpose with autohunt still running: no message.
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        assert_eq!(left(&mut w, 100.0, "Nordfeld Cave 2F", "Nordfeld Cave 1F", 0.68), None);
        assert_eq!(w.autohunt(110.0, AutoHunt::On), None);
        assert_eq!(w.autohunt(120.0, AutoHunt::Off), None);
        // Left with autohunt off (stopped by hand): no death, however soon after the stop.
        let mut w = hunting("Bandito", "Nordfeld Cave 2F");
        w.player_input(8.0);
        w.autohunt(10.0, AutoHunt::Off);
        assert_eq!(left(&mut w, 12.0, "Nordfeld Cave 2F", "Nordfeld Hills", 0.68), None);
        assert_eq!(w.autohunt(14.0, AutoHunt::Off), None);
    }

    #[test]
    fn town_changes_that_are_no_death() {
        // Town to town.
        let mut a = hunting("A", "Prontera");
        assert!(left(&mut a, 10.0, "Prontera", "Izlude the Satellite", FULL).is_none());
        // Farm map to farm map.
        let mut b = hunting("B", "Nordfeld Cave 1F");
        assert!(left(&mut b, 10.0, "Nordfeld Cave 1F", "Nordfeld Cave 2F", FULL).is_none());
        // Autohunt off on the last picture of the farm map: the player went to town by hand, a
        // second after the stop as well as long after it.
        let mut c = hunting("C", "Payon Cave 1F");
        c.autohunt(10.0, AutoHunt::Off);
        assert!(left(&mut c, 11.0, "Payon Cave 1F", "Payon Archer Village", FULL).is_none());
        let mut c = hunting("C", "Payon Cave 1F");
        c.autohunt(10.0, AutoHunt::Off);
        assert!(left(&mut c, 400.0, "Payon Cave 1F", "Payon Archer Village", FULL).is_none());
        // Inventory full: reported, but as a return to town.
        let mut d = hunting("D", "Nordfeld Cave 2F");
        d.weight(10.0, 2390, 3500, [55, 66]);
        d.weight(15.0, 2400, 3500, [55, 66]);
        let e = left(&mut d, 20.0, "Nordfeld Cave 2F", "Nordfeld", FULL).unwrap();
        assert!(e.telegram_text(&clock).starts_with("🏠 D ist in die Stadt gewechselt: jetzt in Nordfeld (vorher Nordfeld Cave 2F), das Inventar war voll (69 %)"));
        assert_eq!(d.status(&clock).as_deref(), Some("In der Stadt · Nordfeld (Inventar war voll)"));
    }

    #[test]
    fn hp_one_with_the_exp_penalty_is_death() {
        // RO Zero shows a dead character with HP 1 ("1 / 2781"), and the death takes EXP off.
        let v = |cur| Some(Vital { cur, max: 2781 });
        let mut w = hunting("I-Farm-Everything", "Nordfeld Cave 2F");
        assert!(w.hp(100.0, v(1), true).is_none(), "HP 1 alone may still be alive");
        assert!(w.hp(100.75, v(1), true).is_none());
        let e = w.exp_drop(101.5).expect("HP 1 and the EXP penalty: dead");
        assert_eq!(e.what, What::Incident(Incident::HpZero));
        assert_eq!(e.telegram_text(&clock), "☠️ I-Farm-Everything ist tot · Nordfeld Cave 2F · 14:31\nWie: HP 1/2781 gelesen, EXP-Balken gefallen");
        assert!(w.exp_drop(103.0).is_none(), "one message per death");
        assert!(w.hp(104.0, v(1), true).is_none());
        // The bar falling first counts as well, with no living HP read in between (unreadable
        // reads are none).
        let mut d = hunting("Holycashcow", "Nordfeld Cave 2F");
        assert!(d.exp_drop(50.0).is_none(), "a falling bar alone is no death");
        assert!(d.hp(50.75, None, true).is_none());
        assert_eq!(d.hp(51.5, v(1), true).map(|e| e.what), Some(What::Incident(Incident::HpZero)));
        // A drop while it was still read alive belongs to that time; HP 1 without the bar
        // falling is no death however long it is read (no clock decides).
        let mut h = hunting("-Sandra-", "Nordfeld Cave 2F");
        h.exp_drop(10.0);
        assert!(h.hp(10.75, v(2400), true).is_none());
        for k in 0..100 {
            assert!(h.hp(11.5 + k as f64 * 0.75, v(1), true).is_none(), "{}", k);
        }
        assert_eq!(h.exp_drop(90.0).map(|e| e.what), Some(What::Incident(Incident::HpZero)), "the penalty seen now");
        // HP 1 for a moment, then alive again: no death, and the bar falling then neither.
        let mut a = hunting("Khabib_Normagomedov", "Nordfeld Cave 2F");
        a.hp(10.0, v(1), true);
        assert!(a.hp(11.5, v(900), true).is_none());
        assert!(a.exp_drop(12.0).is_none());
        assert!(a.incident().is_none());
    }

    #[test]
    fn hp_zero_is_a_death_at_once() {
        let v = |cur| Some(Vital { cur, max: 3121 });
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        assert!(w.hp(10.0, v(1200), true).is_none());
        assert!(w.hp(10.75, v(0), false).is_none(), "loading/minimized/frozen");
        assert!(w.hp(11.5, None, true).is_none(), "unreadable");
        let e = w.hp(12.25, v(0), true).expect("one read is enough");
        assert_eq!(e.telegram_text(&clock), "☠️ Lisel_Hexe ist tot · Nordfeld Cave 2F · 14:30\nWie: HP 0/3121 gelesen");
        assert_eq!(w.status(&clock).as_deref(), Some("Tot"));
        assert!(w.hp(13.0, v(0), true).is_none(), "one message per death");
        // Autohunt still shows on while dead: no re-arm.
        w.autohunt(14.0, AutoHunt::On);
        w.autohunt(18.0, AutoHunt::On);
        assert!(w.incident().is_some());
        assert!(w.hp(500.0, v(0), true).is_none(), "lying there for long");
        // Respawn in town: no second message. Alive before the town is confirmed, then the
        // row shows where.
        assert!(w.hp(560.0, v(1560), true).is_none());
        assert_eq!(w.status(&clock).as_deref(), Some("Nach dem Tod wieder am Leben"));
        assert!(left(&mut w, 566.0, "Nordfeld Cave 2F", "Prontera", FULL).is_none());
        assert_eq!(w.status(&clock).as_deref(), Some("Tot · jetzt in Prontera"));
        // Low HP is no death, nor a bar without a maximum.
        let mut l = hunting("L", "Nordfeld Cave 2F");
        for t in 0..5 {
            assert!(l.hp(t as f64, v(1), true).is_none());
        }
        assert!(l.hp(9.0, Some(Vital { cur: 0, max: 0 }), true).is_none());
    }

    #[test]
    fn resurrected_on_the_spot_leaves_autohunt_off_open() {
        // I-Farm-Everything, 16.10.2026: dies in Nordfeld Cave 2F, is resurrected there, autohunt
        // stays off.
        let v = |cur| Some(Vital { cur, max: 3393 });
        let mut w = hunting("I-Farm-Everything", "Nordfeld Cave 2F");
        let e = w.hp(100.0, v(0), true).expect("tot");
        assert_eq!(e.what, What::Incident(Incident::HpZero));
        assert_eq!(w.died_on(), Some("Nordfeld Cave 2F"));
        w.autohunt(102.0, AutoHunt::On);
        w.autohunt(106.0, AutoHunt::On);
        assert_eq!(w.incident(), Some(&Incident::HpZero), "icon still on while dead");
        // A picture of the map while it still lies there changes nothing.
        w.alive_on_death_map();
        assert_eq!(w.incident(), Some(&Incident::HpZero));
        for k in 0..40 {
            w.autohunt(110.0 + k as f64 * 4.0, AutoHunt::Off);
        }
        assert_eq!(w.incident(), Some(&Incident::HpZero), "no second message for the stop");
        // Resurrected: HP read again, then a picture of the same map.
        assert!(w.hp(140.0, v(340), true).is_none());
        assert_eq!(w.incident(), Some(&Incident::HpZero), "where it lives is not seen yet");
        w.alive_on_death_map();
        assert_eq!(w.incident(), Some(&Incident::AutohuntOff { since: 100.0 }));
        assert_eq!(w.status(&clock).as_deref(), Some("Autohunt gestoppt seit 14:31"));
        assert_eq!(w.remind(720.0), None, "the death was told, the autohunt it left off is not reminded of");
        // It dies again: a new death message.
        let e = w.hp(800.0, v(0), true).expect("again dead");
        assert_eq!(e.what, What::Incident(Incident::HpZero));
        // Alive again with the map box unreadable, and dead once more: a new death too.
        w.hp(810.0, v(1500), true);
        assert!(w.hp(820.0, v(0), true).is_some(), "dead a third time");
        // Hunting again after the resurrection: all green.
        w.hp(830.0, v(1500), true);
        w.autohunt(890.0, AutoHunt::On);
        let ok = w.autohunt(894.0, AutoHunt::On).expect("green");
        assert!(matches!(ok.what, What::Resolved { was: Incident::HpZero, .. }));
        // Respawned in town instead: the town shows, never a resurrection.
        let mut t = hunting("Fiese_Hexe", "Nordfeld Cave 2F");
        t.hp(100.0, v(0), true).expect("tot");
        assert!(t.hp(130.0, v(1700), true).is_none());
        assert!(left(&mut t, 136.0, "Nordfeld Cave 2F", "Nordfeld", FULL).is_none());
        assert_eq!(t.died_on(), None, "the engine no longer looks for the death map");
        assert_eq!(t.status(&clock).as_deref(), Some("Tot · jetzt in Nordfeld"));
    }

    /// Brought back to life where it fell: the death is told, then nothing of it until it hunts
    /// again (the user on 23.10.2026: players complain about messages after a resurrection, the
    /// death they still want told). Lying dead, it is reminded of as before.
    #[test]
    fn a_resurrected_character_is_not_reminded_of_its_death() {
        let v = |cur| Some(Vital { cur, max: 2593 });
        // OnlySage on 18.10.2026: dead in Northern Cave Luanda at 03:46:06, 13 HP at 03:46:14,
        // autohunt off; "noch immer tot" at 03:56, 04:16, 05:16 and 06:16.
        let mut w = hunting("OnlySage", "Northern Cave Luanda");
        let e = w.hp(100.0, v(0), true).expect("dead");
        assert!(e.telegram_text(&clock).starts_with("☠️ OnlySage ist tot"), "{}", e.telegram_text(&clock));
        assert!(w.hp(108.0, v(13), true).is_none());
        for k in 0..30 {
            assert!(w.autohunt(110.0 + k as f64 * 4.0, AutoHunt::Off).is_none());
        }
        // No picture of the map since (the box unchanged, covered): alive where it fell all the same.
        assert_eq!(w.status(&clock).as_deref(), Some("Nach dem Tod wieder am Leben"));
        for t in [711.0, 1911.0, 5511.0, 9111.0] {
            assert_eq!(w.remind(t), None, "{t}");
        }
        w.alive_on_death_map();
        assert_eq!(w.incident(), Some(&Incident::AutohuntOff { since: 100.0 }));
        for t in [12711.0, 16311.0] {
            assert_eq!(w.remind(t), None, "{t}");
        }
        // Hunting again: all green, that one still goes out.
        assert!(w.autohunt(17000.0, AutoHunt::On).is_none());
        let ok = w.autohunt(17004.0, AutoHunt::On).expect("green");
        assert!(ok.telegram_text(&clock).contains("wieder alles grün"), "{}", ok.telegram_text(&clock));
        // A later stop of its own is reminded of again.
        w.autohunt(18000.0, AutoHunt::Off);
        w.autohunt(18070.0, AutoHunt::Off).expect("stopped");
        assert!(w.remind(18690.0).is_some(), "a stop is no death it was brought back from");
        // Dead and lying there: reminded of, until it lives again.
        let mut d = hunting("Holycashcow", "Nordfeld Cave 2F");
        d.hp(100.0, v(0), true).expect("dead");
        for t in [711.0, 1911.0] {
            let again = d.remind(t).expect("still dead");
            assert!(again.telegram_text(&clock).contains("ist tot"), "{}", again.telegram_text(&clock));
        }
        d.hp(2000.0, v(17), true);
        assert_eq!(d.remind(5511.0), None);
        // Dead again after it was brought back: a new death, reminded of while it lies there.
        let e = d.hp(6000.0, v(0), true).expect("dead again");
        assert_eq!(e.what, What::Incident(Incident::HpZero));
        assert!(d.remind(6611.0).is_some());
        // Respawned in a town instead: reminded of while it stands on the spot (see
        // `a_death_in_town_is_reminded_of_until_the_char_walks`).
        d.hp(6700.0, v(2593), true);
        assert!(left(&mut d, 6710.0, "Nordfeld Cave 2F", "Prontera", FULL).is_none());
        assert!(d.remind(7811.0).is_some());
    }

    #[test]
    fn one_hp_zero_read_before_a_quick_resurrection_is_a_death() {
        let v = |cur| Some(Vital { cur, max: 3393 });
        let mut w = hunting("I-Farm-Everything", "Nordfeld Cave 2F");
        for k in 0..10 {
            w.observe(80.0 + k as f64, v(3000), v(700), 3);
        }
        w.observe(90.0, v(0), v(650), 3);
        let e = w.hp(90.0, v(0), true).expect("death");
        assert!(e.cause.as_deref().is_some_and(|c| c.starts_with("HP fast auf einen Schlag von 88 % auf 0 (1 s)")), "{:?}", e.cause);
        w.observe(91.0, v(300), v(650), 3);
        assert!(w.hp(91.0, v(300), true).is_none());
        w.alive_on_death_map();
        // Autohunt stays off: that is part of the death, no second message.
        assert!(w.autohunt(92.0, AutoHunt::Off).is_none());
        assert!(w.autohunt(152.0, AutoHunt::Off).is_none());
        assert_eq!(w.incident(), Some(&Incident::AutohuntOff { since: 90.0 }));
    }

    #[test]
    fn a_death_is_told_while_a_lesser_problem_is_open() {
        let v = |cur| Some(Vital { cur, max: 3393 });
        // No EXP for a while (the battle log covered), then it dies.
        let mut w = hunting("Holycashcow", "Western Cave Karu");
        let mut t = 0.0;
        while t <= 1200.0 {
            w.progress(t, true, true);
            t += 10.0;
        }
        while t < 1500.0 {
            w.progress(t, false, true);
            t += 10.0;
        }
        w.progress(1500.0, false, true).expect("no progress");
        let e = w.hp(1600.0, v(0), true).expect("death after no progress");
        assert_eq!(e.what, What::Incident(Incident::HpZero));
        // Autohunt stopped, then it dies.
        let mut w = hunting("Knechtus_Maximus", "Nordfeld Cave 2F");
        w.autohunt(10.0, AutoHunt::Off);
        w.autohunt(80.0, AutoHunt::Off).expect("stopped");
        assert_eq!(w.hp(100.0, v(0), true).map(|e| e.what), Some(What::Incident(Incident::HpZero)));
        // But a trip to town after a stop is no death: the player went to buy pots.
        let mut w = hunting("OnlyAutoHunt", "Nordfeld Cave 2F");
        w.autohunt(10.0, AutoHunt::Off);
        w.autohunt(80.0, AutoHunt::Off).expect("stopped");
        assert!(left(&mut w, 120.0, "Nordfeld Cave 2F", "Prontera", FULL).is_none());
    }

    #[test]
    fn respawn_without_hp_zero_tells_no_hp_story() {
        // Only the map change and the game's death box (open from before) show the death; the
        // HP read since are those after the respawn.
        let v = |cur| Some(Vital { cur, max: 3393 });
        let mut w = hunting("Holycashcow", "Western Cave Karu");
        assert!(left(&mut w, 100.0, "Western Cave Karu", "Nordfeld Cave 1F", FULL).is_none());
        w.observe(101.0, v(3393), v(700), 4);
        assert!(w.death_window(101.5, true, false).is_none(), "never seen hunting without it");
        let e = w.autohunt(102.0, AutoHunt::Off).expect("respawn");
        assert!(matches!(e.what, What::Incident(Incident::Respawn { .. })));
        assert_eq!(e.cause, None, "no 'HP von 100 % auf 0 (1 s)' from the reads after the respawn");
    }

    #[test]
    fn autohunt_clicked_off_by_hand_is_no_stop() {
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        w.autohunt(20.0, AutoHunt::On);
        // The player clicks in the game window, the next read shows autohunt off.
        w.player_input(23.0);
        assert!(w.autohunt(26.0, AutoHunt::Off).is_none());
        assert!(w.autohunt(90.0, AutoHunt::Off).is_none());
        assert!(w.autohunt(400.0, AutoHunt::Off).is_none(), "clicked off by hand");
        assert_eq!(w.status(&clock), None);
        // Running again; the click long ago says nothing about the next stop.
        w.autohunt(500.0, AutoHunt::On);
        w.autohunt(505.0, AutoHunt::On);
        assert!(w.autohunt(520.0, AutoHunt::Off).is_none());
        let e = w.autohunt(590.0, AutoHunt::Off).expect("stopped by itself");
        assert_eq!(e.what, What::Incident(Incident::AutohuntOff { since: 520.0 }));
        // A click a moment before the last read that still showed it on counts too: the icon
        // changes a moment after the click.
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        w.player_input(4.0);
        assert!(w.autohunt(12.0, AutoHunt::Off).is_none());
        assert!(w.autohunt(200.0, AutoHunt::Off).is_none());
    }

    #[test]
    fn autohunt_off_is_debounced() {
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        // Flicker during a teleport.
        assert!(w.autohunt(10.0, AutoHunt::Off).is_none());
        assert!(w.autohunt(17.0, AutoHunt::On).is_none());
        assert!(w.autohunt(24.0, AutoHunt::Off).is_none());
        assert!(w.autohunt(60.0, AutoHunt::Off).is_none());
        let e = w.autohunt(84.0, AutoHunt::Off).expect("gestoppt");
        assert_eq!(e.what, What::Incident(Incident::AutohuntOff { since: 24.0 }));
        assert_eq!(e.telegram_text(&clock), "⏸️ Lisel_Hexe: Autohunt läuft nicht mehr (seit 14:30) · Nordfeld Cave 2F");
        assert_eq!(w.status(&clock).as_deref(), Some("Autohunt gestoppt seit 14:30"));
        assert!(w.autohunt(200.0, AutoHunt::Off).is_none(), "one message");
        // Running again: one message that all is green, with how long it was off.
        assert!(w.autohunt(260.0, AutoHunt::On).is_none(), "one read is not enough");
        let ok = w.autohunt(266.0, AutoHunt::On).expect("wieder grün");
        assert_eq!(ok.what, What::Resolved { was: Incident::AutohuntOff { since: 24.0 }, since: 84.0 });
        assert!(ok.telegram_text(&clock).starts_with("✅ Lisel_Hexe: wieder alles grün. Der Autohunt läuft wieder (Problem seit 14:31"), "{}", ok.telegram_text(&clock));
        assert_eq!(ok.category(), Category::DeadOrStopped);
        assert!(w.autohunt(272.0, AutoHunt::On).is_none());
        // Never on since the tracker started: nothing to report.
        let mut n = CharWatch::new("Idle");
        for t in 0..20 {
            assert!(n.autohunt(t as f64 * 10.0, AutoHunt::Off).is_none());
        }
        // Already reported dead: autohunt going off adds nothing.
        let mut d = hunting("D", "Nordfeld Cave 2F");
        assert!(d.hp(10.0, Some(Vital { cur: 0, max: 100 }), true).is_some());
        d.autohunt(12.0, AutoHunt::Off);
        assert!(d.autohunt(90.0, AutoHunt::Off).is_none());
    }

    #[test]
    fn every_incident_end_is_noted_for_the_protocol() {
        // Autohunt stopped at 10 s, told at 70 s, running again from 200 s (two reads).
        let mut w = hunting("Fiese_Hexe", "Nordfeld Cave 2F");
        w.autohunt(10.0, AutoHunt::Off);
        let ev = w.autohunt(70.0, AutoHunt::Off).expect("stop told");
        assert!(w.take_ended().is_empty(), "still open");
        w.autohunt(200.0, AutoHunt::On);
        assert!(w.autohunt(205.0, AutoHunt::On).is_some_and(|e| matches!(e.what, What::Resolved { .. })));
        // The start is the moment of the first event, which the engine logged the line with.
        assert_eq!(w.take_ended(), vec![(ev.at, 205.0)]);
        assert!(w.take_ended().is_empty(), "handed out once");
        // Over within a minute: no "all green" message, but the end all the same.
        let ev = w.lost(300.0, true).expect("disconnected");
        w.autohunt(320.0, AutoHunt::On);
        assert_eq!(w.autohunt(325.0, AutoHunt::On), None);
        assert_eq!(w.take_ended(), vec![(ev.at, 325.0)]);
        // Logged out to another character, and off to the character select.
        let ev = w.lost(400.0, false).expect("frozen");
        w.clear(450.0);
        let ev2 = hunting_again(&mut w, 500.0).lost(600.0, false).expect("frozen again");
        w.left_game(700.0, None);
        assert_eq!(w.take_ended(), vec![(ev.at, 450.0), (ev2.at, 700.0)]);
        // Nothing open: nothing ends.
        w.clear(800.0);
        w.left_game(900.0, None);
        assert!(w.take_ended().is_empty());
        // Dead, up again (resurrected), dead again: the first death ends where the second starts.
        let first = w.hp(1000.0, Some(Vital { cur: 0, max: 100 }), true).expect("dead");
        w.hp(1010.0, Some(Vital { cur: 80, max: 100 }), true);
        let second = w.hp(1020.0, Some(Vital { cur: 0, max: 100 }), true).expect("dead again");
        assert_eq!(w.take_ended(), vec![(first.at, second.at)]);
    }

    fn hunting_again(w: &mut CharWatch, t: f64) -> &mut CharWatch {
        w.autohunt(t, AutoHunt::On);
        w.autohunt(t + 5.0, AutoHunt::On);
        w
    }

    #[test]
    fn back_from_a_lobby_screen_nothing_is_counted_through() {
        let mut w = hunting("JustSage", "Nordfeld Cave 2F");
        let mut t = 0.0;
        while t <= 1200.0 {
            w.progress(t, true, true);
            t += 10.0;
        }
        // Autohunt switched off, then off to the character select.
        assert!(w.autohunt(1210.0, AutoHunt::Off).is_none());
        w.left_game(1215.0, None);
        // Back after 10 minutes, autohunt still off: no stop, no "no EXP since".
        for k in 0..20 {
            let now = 1810.0 + k as f64 * 10.0;
            assert!(w.autohunt(now, AutoHunt::Off).is_none());
            assert_eq!(w.progress(now, false, true), None);
        }
        // A town is no death either while autohunt was not seen on since.
        assert!(left(&mut w, 2100.0, "Nordfeld Cave 2F", "Prontera", 0.68).is_none());
        // Hunting again: a stop counts as before.
        assert!(left(&mut w, 2150.0, "Prontera", "Nordfeld Cave 2F", 0.68).is_none());
        w.autohunt(2200.0, AutoHunt::On);
        w.autohunt(2210.0, AutoHunt::Off);
        assert!(w.autohunt(2300.0, AutoHunt::Off).is_some());
    }

    #[test]
    fn lost_connection_and_closed_window() {
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        let e = w.lost(30.0, true).unwrap();
        assert_eq!(e.telegram_text(&clock), "🔌 Lisel_Hexe: Verbindung getrennt · Nordfeld Cave 2F · 14:30");
        assert!(w.lost(31.0, false).is_none());
        assert_eq!(w.status(&clock), None, "the tracker shows it already");
        let mut g = hunting("G", "Nordfeld Cave 2F");
        g.gone(10.0);
        assert!(g.present(20.0, false).is_none());
        assert!(g.present(26.0, false).is_some());
        let mut back = hunting("B", "Nordfeld Cave 2F");
        back.gone(10.0);
        assert!(back.present(12.0, true).is_none());
        assert!(back.present(40.0, false).is_none(), "came back in time");
        // Not hunting: closing the game is no incident.
        let mut idle = CharWatch::new("I");
        idle.gone(10.0);
        assert!(idle.present(40.0, false).is_none());
    }

    #[test]
    fn thrown_out_of_the_game_is_told_a_relog_by_hand_is_not() {
        // Hunting, nobody at its window: out to the character select. Told once the screen's
        // words say where, once, and open until it hunts again.
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        w.left_game(15.0, None);
        assert!(w.lobby(20.0, Lobby::Unknown, false).is_none(), "the screen is not told yet");
        let e = w.lobby(25.0, Lobby::CharSelect, false).unwrap();
        assert_eq!(e.telegram_text(&clock), "🔌 Lisel_Hexe: ausgeloggt, steht in der Char-Auswahl · Nordfeld Cave 2F · 14:30");
        assert_eq!(e.alert_text().as_deref(), Some("Lisel_Hexe: ausgeloggt, steht in der Char-Auswahl"));
        assert!(w.lobby(30.0, Lobby::CharSelect, false).is_none(), "once");
        assert!(w.autohunt(300.0, AutoHunt::On).is_none());
        assert!(matches!(w.autohunt(305.0, AutoHunt::On).map(|e| e.what), Some(What::Resolved { was: Incident::LeftGame { kind: Lobby::CharSelect }, .. })));
        // The login screen, and one whose words never tell it (two reads said nothing).
        let mut l = hunting("L", "Nordfeld Cave 2F");
        l.left_game(15.0, None);
        assert!(l.lobby(20.0, Lobby::Login, false).unwrap().telegram_text(&clock).starts_with("🔌 L: aus dem Spiel geworfen, der Client steht beim Login"));
        let mut u = hunting("U", "Nordfeld Cave 2F");
        u.left_game(15.0, None);
        assert!(u.lobby(20.0, Lobby::Unknown, false).is_none());
        assert_eq!(kinds(&u.lobby(25.0, Lobby::Unknown, true).into_iter().collect::<Vec<_>>()), vec![What::Incident(Incident::LeftGame { kind: Lobby::Unknown })]);
        // A relog by hand: a key or click on its window since autohunt was last seen on (5 s).
        let mut r = hunting("R", "Nordfeld Cave 2F");
        r.player_input(6.0);
        r.left_game(15.0, None);
        assert!(r.lobby(20.0, Lobby::CharSelect, false).is_none());
        // Input long before autohunt ran on is not the relog.
        let mut o = CharWatch::new("O");
        o.set_map("Nordfeld Cave 2F");
        o.player_input(1.0);
        o.autohunt(10.0, AutoHunt::On);
        o.autohunt(15.0, AutoHunt::On);
        o.left_game(20.0, None);
        assert!(o.lobby(30.0, Lobby::CharSelect, false).is_some());
        // Autohunt off (leeching, played by hand): no message.
        let mut f = hunting("F", "Nordfeld Cave 2F");
        f.autohunt(10.0, AutoHunt::Off);
        f.left_game(15.0, None);
        assert!(f.lobby(20.0, Lobby::CharSelect, false).is_none());
        // A lost connection found before stays the one incident when its box is clicked away.
        let mut d = hunting("D", "Nordfeld Cave 2F");
        assert!(d.lost(10.0, true).is_some());
        d.left_game(15.0, None);
        assert!(d.lobby(20.0, Lobby::Login, false).is_none());
        assert_eq!(d.incident(), Some(&Incident::Disconnected));
        assert!(d.take_ended().is_empty(), "its line in the protocol stays open too");
    }

    #[test]
    fn card_names() {
        for (raw, known, card) in [
            ("Poring Card", Some("Poring Card"), Some("Poring Card")),
            ("Porlng Card", Some("Poring Card"), Some("Poring Card")),
            ("PoringCard", Some("Poring Card"), Some("Poring Card")),
            ("Fly Wing", Some("Fly Wing"), None),
            ("Black Keycard", Some("Black Keycard"), None),
            ("Angelic Cardigan", Some("Angelic Cardigan"), None),
            ("Lost Card1", Some("Lost Card1"), None),
            ("Nordfeld Golem Card", None, Some("Nordfeld Golem Card")),
            ("Nordfeld Golem Card.", None, Some("Nordfeld Golem Card")),
            ("Nordfeld Golem card", None, Some("Nordfeld Golem Card")),
            ("Nordfeld Golem Carcl", None, Some("Nordfeld Golem Card")),
            ("Nordfeld Golem Gard", None, Some("Nordfeld Golem Card")),
            ("Nordfeld Golem Cand", None, Some("Nordfeld Golem Card")),
            ("Card", None, None),
            ("Red Keycard", None, None),
            ("Cardinal Robe", None, None),
            ("Costume Candy Cart", None, None),
            ("Crucian Carp", None, None),
            ("Magic Cards", None, None),
            ("Antique Hard", None, None),
            ("Card Album", None, None),
            ("Mercenary Guard", None, None),
            ("Lost Card1", None, None),
        ] {
            assert_eq!(card_name(raw, known).as_deref(), card, "{raw:?}");
        }
    }

    #[test]
    fn card_events_and_display() {
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        let e = w.card(100.0, "Poring Card");
        assert_eq!(e.telegram_text(&clock), "🃏 Lisel_Hexe hat eine Karte gefunden: Poring Card · Nordfeld Cave 2F · 14:31");
        assert_eq!(e.alert_text().as_deref(), Some("Lisel_Hexe hat eine Karte gefunden: Poring Card"));
        assert_eq!(w.recent_card(400.0), Some("Poring Card"));
        assert_eq!(w.recent_card(100.0 + CARD_SHOW_SECS + 1.0), None);
        assert_eq!(w.cards().count(), 1);
    }

    #[test]
    fn sp_pots_running_low_and_empty() {
        let ev = |what: What, at: f64| Event { char: "JustSage".into(), what, map: Some("Northern Cave Lu".into()), at, cause: None, since: None };
        let low = ev(What::Pots { hp: false, count: 40, left: Some(3000.0) }, 0.0);
        let text = low.telegram_text(&clock);
        assert!(text.starts_with("🧪 JustSage: noch 40 SP-Pots, reichen etwa"), "{}", text);
        assert!(text.contains("Northern Cave Lu"), "{}", text);
        let empty = ev(What::Pots { hp: false, count: 0, left: None }, 60.0);
        let note_dead = || ev(What::Incident(Incident::HpZero), 0.0).note(&clock);
        assert!(empty.telegram_text(&clock).starts_with("🧪 JustSage: SP-Pots sind alle"));
        assert_eq!(empty.alert_text().as_deref(), Some("JustSage: SP-Pots sind alle"));
        // "Low" and "empty" are separate steps; both go out, and only while switched on.
        let mut gate = Gate::default();
        let mut c = cfg();
        assert!(gate.pass(&low.note(&clock), &c, 0.0));
        assert!(gate.pass(&empty.note(&clock), &c, 60.0));
        // Seen without the inventory: the same step as "all used up".
        let dry = ev(What::SpDry { since: 0.0 }, 240.0);
        assert!(dry.telegram_text(&clock).starts_with("🧪 JustSage: SP leer und seit 14:30 keine EXP mehr"), "{}", dry.telegram_text(&clock));
        assert_eq!(dry.note(&clock).key, empty.note(&clock).key);
        // Heal potions: their own steps beside the SP ones.
        let heal = ev(What::Pots { hp: true, count: 0, left: None }, 70.0);
        assert!(heal.telegram_text(&clock).starts_with("❤️ JustSage: Heal-Pots sind alle"), "{}", heal.telegram_text(&clock));
        assert_ne!(heal.note(&clock).key, empty.note(&clock).key);
        assert!(gate.pass(&heal.note(&clock), &c, 70.0));
        // The inventory closed: its own switch, quiet for a muted char.
        let inv = ev(What::Inventory { tab: false, pots: true, weight: true }, 80.0);
        assert!(inv.telegram_text(&clock).starts_with("🎒 JustSage: Inventar ist zu"), "{}", inv.telegram_text(&clock));
        assert_eq!(inv.category(), Category::Inventory);
        assert!(gate.pass(&inv.note(&clock), &c, 80.0));
        // Without pots mode only the weight is missed.
        let plain = ev(What::Inventory { tab: false, pots: false, weight: true }, 80.0).telegram_text(&clock);
        assert!(plain.starts_with("🎒 JustSage: Inventar ist zu, das Gewicht wird nicht gelesen") && !plain.contains("Pots"), "{plain}");
        // The classic look: the weight is in the Basic Information window, the inventory only
        // counts the potions.
        let classic = ev(What::Inventory { tab: false, pots: true, weight: false }, 80.0).telegram_text(&clock);
        assert!(classic.starts_with("🎒 JustSage: Inventar ist zu, die Pots werden nicht gezählt") && !classic.contains("Gewicht"), "{classic}");
        // The classic look: the weight is not to be seen.
        let bar = ev(What::WeightHidden { short: false, bar: true, open: true }, 80.0).telegram_text(&clock);
        assert!(bar.starts_with("🎒 JustSage: Gewicht wird nicht gelesen, die Skill-Leiste liegt über dem Basic-Information-Fenster"), "{bar}");
        // The full window open, its weight's numbers covered: mostly the game's mouse cursor, left
        // where the mouse last was (Holycashcow 2026-10-21 10:14 to 11:04).
        let cursor = ev(What::WeightHidden { short: false, bar: false, open: true }, 80.0).telegram_text(&clock);
        assert!(cursor.starts_with("🎒 JustSage: Gewicht wird nicht gelesen, über der Gewichtszahl") && cursor.contains("Mauszeiger") && !cursor.contains("Alt+V"), "{cursor}");
        let closed = ev(What::WeightHidden { short: false, bar: false, open: false }, 80.0).telegram_text(&clock);
        assert!(closed.starts_with("🎒 JustSage: Gewicht wird nicht gelesen. Bitte das Basic-Information-Fenster groß offen lassen (Alt+V)"), "{closed}");
        let hidden = ev(What::WeightHidden { short: true, bar: false, open: false }, 80.0);
        assert!(hidden.telegram_text(&clock).starts_with("🎒 JustSage: Gewicht wird nicht gelesen, das Basic-Information-Fenster ist klein"), "{}", hidden.telegram_text(&clock));
        assert_eq!(hidden.category(), Category::Inventory);
        assert_ne!(hidden.note(&clock).key, inv.note(&clock).key);
        // Potion messages were asked for: a char muted for the rest still gets these.
        c.set_muted("JustSage", true);
        let mut gate = Gate::default();
        assert!(gate.pass(&empty.note(&clock), &c, 0.0));
        assert!(!gate.pass(&note_dead(), &c, 0.0));
        assert!(!gate.pass(&inv.note(&clock), &c, 0.0));
        c.pots_msg = false;
        let mut gate = Gate::default();
        assert!(!gate.pass(&empty.note(&clock), &c, 0.0));
    }

    #[test]
    fn weight_message_names_the_forecast_or_that_it_loots_nothing() {
        let ev = |full_in, no_loot| Event {
            char: "JustSage".into(),
            what: What::Weight { step: 1, pct: 66, cur: 2320, max: 3500, full_in, no_loot, rare_loot: false, pots: None },
            map: Some("Northern Cave Lu".into()),
            at: 0.0,
            cause: None,
            since: None,
        };
        let t = ev(Some(5400.0), false).telegram_text(&clock);
        assert!(t.contains(" · Inventar voll in etwa "), "{t}");
        let t = ev(None, true).telegram_text(&clock);
        assert!(t.starts_with("⚖️ JustSage: Gewicht 66 % (2320/3500) · lootet nicht · Northern Cave Lu"), "{t}");
        assert!(!t.contains("voll"), "{t}");
        let mut rare = ev(None, true);
        if let What::Weight { rare_loot, .. } = &mut rare.what {
            *rare_loot = true;
        }
        let t = rare.telegram_text(&clock);
        assert!(t.starts_with("⚖️ JustSage: Gewicht 66 % (2320/3500) · lootet selten · Northern Cave Lu"), "{t}");
    }

    #[test]
    fn weight_message_from_70_percent_says_the_regeneration_is_off() {
        let ev = |pct, cur, pots| Event {
            char: "JustSage".into(),
            what: What::Weight { step: 1, pct, cur, max: 3500, full_in: Some(5400.0), no_loot: false, rare_loot: false, pots },
            map: Some("Northern Cave Lu".into()),
            at: 0.0,
            cause: None,
            since: None,
        };
        let t = ev(70, 2450, None).telegram_text(&clock);
        assert!(t.starts_with("⚖️ JustSage: Gewicht 70 % (2450/3500) · ⚠️ HP/SP-Regeneration ist aus (ab 70 % Gewicht) · Inventar voll in etwa "), "{t}");
        // 2449 of 3500 is 69.97 %: the regeneration still runs.
        let t = ev(70, 2449, None).telegram_text(&clock);
        assert!(!t.contains("Regeneration"), "{t}");
        let t = ev(66, 2320, None).telegram_text(&clock);
        assert!(!t.contains("Regeneration"), "{t}");
        // Pots mode: 66 % without the potions, 71 % with them, which the game goes by.
        let t = ev(66, 2490, Some(180)).telegram_text(&clock);
        assert!(t.contains("mit Pots 71 % · ⚠️ HP/SP-Regeneration ist aus (ab 70 % Gewicht)"), "{t}");
        assert!(regen_stopped(2450, 3500) && !regen_stopped(2449, 3500) && !regen_stopped(0, 0));
    }

    #[test]
    fn arrows_running_low_and_empty() {
        let ev = |what: What, at: f64| Event { char: "Bandito".into(), what, map: Some("Stalactic Cave".into()), at, cause: None, since: None };
        let low = ev(What::Arrows { count: 320, left: Some(2400.0) }, 0.0);
        let text = low.telegram_text(&clock);
        assert!(text.starts_with("🏹 Bandito: noch 320 Pfeile, reichen etwa"), "{}", text);
        let empty = ev(What::Arrows { count: 0, left: None }, 60.0);
        assert!(empty.telegram_text(&clock).starts_with("🏹 Bandito: Pfeile sind alle"), "{}", empty.telegram_text(&clock));
        assert_eq!(empty.alert_text().as_deref(), Some("Bandito: Pfeile sind alle"));
        assert_eq!(low.alert_text().as_deref(), Some("Bandito: nur noch 320 Pfeile"));
        // The potion switch, with steps of their own beside potions and converters.
        assert_eq!(empty.category(), Category::Pots);
        let conv = ev(What::Converter { count: 0, left: None }, 60.0);
        assert_ne!(empty.note(&clock).key, conv.note(&clock).key);
        assert_ne!(empty.note(&clock).key, low.note(&clock).key);
    }

    #[test]
    fn converters_running_low_and_empty() {
        let ev = |what: What, at: f64| Event { char: "Bandito".into(), what, map: Some("Stalactic Cave".into()), at, cause: None, since: None };
        let low = ev(What::Converter { count: 2, left: Some(2400.0) }, 0.0);
        let text = low.telegram_text(&clock);
        assert!(text.starts_with("📜 Bandito: noch 2 Converter, reichen etwa"), "{}", text);
        assert!(text.contains("Stalactic Cave"), "{}", text);
        let empty = ev(What::Converter { count: 0, left: None }, 60.0);
        assert!(empty.telegram_text(&clock).starts_with("📜 Bandito: Converter sind alle"), "{}", empty.telegram_text(&clock));
        // The stack is gone when the last one is taken: the weapon keeps its element 20 minutes.
        assert!(empty.telegram_text(&clock).contains("wirkt noch etwa 20 min"), "{}", empty.telegram_text(&clock));
        assert_eq!(empty.alert_text().as_deref(), Some("Bandito: Converter sind alle"));
        assert_eq!(low.alert_text().as_deref(), Some("Bandito: nur noch 2 Converter"));
        // The potion switch, steps of their own beside the SP and heal potions.
        assert_eq!(empty.category(), Category::Pots);
        let sp = ev(What::Pots { hp: false, count: 0, left: None }, 60.0);
        assert_ne!(empty.note(&clock).key, sp.note(&clock).key);
        assert_ne!(empty.note(&clock).key, low.note(&clock).key);
        let mut gate = Gate::default();
        let mut c = cfg();
        assert!(gate.pass(&low.note(&clock), &c, 0.0));
        assert!(gate.pass(&empty.note(&clock), &c, 60.0));
        assert!(gate.pass(&sp.note(&clock), &c, 60.0));
        c.pots_msg = false;
        let mut gate = Gate::default();
        assert!(!gate.pass(&empty.note(&clock), &c, 0.0));
    }

    fn cfg() -> TelegramConfig {
        TelegramConfig { token: "123456:ABCdefGHIjklMNOpqrSTUvwxYZ0123456789".into(), chat_id: Some(42), ..Default::default() }
    }

    #[test]
    fn gate_filters_kinds_chars_and_repeats() {
        let note = |char: &str, what: What| Event { char: char.into(), what, map: None, at: 0.0, cause: None, since: None }.note(&clock);
        let w55 = || What::Weight { step: 0, pct: 55, cur: 1925, max: 3500, full_in: None, no_loot: false, rare_loot: false, pots: None };
        let dead = || What::Incident(Incident::HpZero);
        let mut gate = Gate::default();
        let mut c = cfg();
        // Weight steps and the storage plan both go out by default.
        assert!(gate.pass(&note("Lisel_Hexe", w55()), &c, 0.0));
        assert!(gate.pass(&note("Bandito", What::Plan("Jetzt Inventare entleeren".into())), &c, 0.0), "plan on by default");
        c.plan_msg = false;
        assert!(!gate.pass(&note("Bandito", What::Plan("Bis 22:10 Inventare entleeren".into())), &c, 5000.0), "plan switched off");
        c.plan_msg = true;
        assert!(gate.pass(&note("Lisel_Hexe", dead()), &c, 0.0));
        assert!(!gate.pass(&note("Lisel_Hexe", dead()), &c, 60.0), "cooldown");
        assert!(gate.pass(&note("Lisel_Hexe", What::Card("Hydra Card".into())), &c, 61.0), "other kind");
        assert!(gate.pass(&note("Bandito", dead()), &c, 62.0), "other char");
        assert!(gate.pass(&note("Lisel_Hexe", dead()), &c, 601.0), "after the cooldown");
        // A death right after "autohunt stopped" goes out too.
        assert!(gate.pass(&note("Fiese_Hexe", What::Incident(Incident::AutohuntOff { since: 600.0 })), &c, 650.0));
        assert!(gate.pass(&note("Fiese_Hexe", dead()), &c, 660.0), "death after a stop");
        assert!(!gate.pass(&note("Fiese_Hexe", What::Incident(Incident::Frozen)), &c, 670.0), "stops share one cooldown");
        // Cards: each card counts on its own.
        assert!(gate.pass(&note("Lisel_Hexe", What::Card("Poring Card".into())), &c, 700.0));
        assert!(gate.pass(&note("Lisel_Hexe", What::Card("Drops Card".into())), &c, 701.0));
        assert!(!gate.pass(&note("Lisel_Hexe", What::Card("Poring Card".into())), &c, 702.0));
        // Switched-off kinds and muted characters.
        c.dead_or_stopped = false;
        assert!(!gate.pass(&note("Neu", What::Incident(Incident::HpZero)), &c, 800.0));
        c.dead_or_stopped = true;
        c.set_muted("Goldpiggies", true);
        assert!(!gate.pass(&note("goldpiggies", What::Incident(Incident::HpZero)), &c, 800.0));
        assert!(gate.pass(&note("Neu", What::Incident(Incident::HpZero)), &c, 800.0), "new chars default to on");
        // Not connected: nothing goes out.
        let off = TelegramConfig::default();
        assert!(!gate.pass(&note("Neu2", What::Card("Poring Card".into())), &off, 900.0));
    }

    /// Items chosen on the settings page: a message each, a chosen card even with the card
    /// switch off, nothing once taken out of the list again.
    #[test]
    fn chosen_items_and_cards() {
        let note = |what: What| Event { char: "Lisel_Hexe".into(), what, map: None, at: 0.0, cause: None, since: None }.note(&clock);
        let mut w = hunting("Lisel_Hexe", "Nordfeld Cave 2F");
        let e = w.item(100.0, "Witch Starsand");
        assert_eq!(e.category(), Category::Item);
        assert_eq!(e.telegram_text(&clock), "🎁 Lisel_Hexe hat Witch Starsand gefunden · Nordfeld Cave 2F · 14:31");
        assert_eq!(e.alert_text().as_deref(), Some("Lisel_Hexe hat Witch Starsand gefunden"));
        assert_eq!(e.note(&clock).item.as_deref(), Some("Witch Starsand"));

        let mut c = cfg();
        let mut gate = Gate::default();
        assert!(!c.wants(Category::Item), "no items chosen by default");
        assert!(!gate.pass(&note(What::Item("Witch Starsand".into())), &c, 0.0));
        c.toggle_item_msg("Witch Starsand");
        assert!(gate.pass(&note(What::Item("witch starsand".into())), &c, 1.0), "case aside");
        assert!(!gate.pass(&note(What::Item("Witch Starsand".into())), &c, 2.0), "cooldown per item");
        assert!(!gate.pass(&note(What::Item("Elunium".into())), &c, 3.0), "not chosen");

        // The mini bosses' cards of the Clock Tower, chosen with the card switch off.
        c.card = false;
        assert!(!gate.pass(&note(What::Card("Poring Card".into())), &c, 10.0), "card switch off");
        c.toggle_item_msg("Sieglouse Card");
        c.toggle_item_msg("Erzsebet Card");
        assert!(gate.pass(&note(What::Card("Sieglouse Card".into())), &c, 11.0));
        assert!(gate.pass(&note(What::Card("Erzsebet Card".into())), &c, 12.0));
        assert!(!gate.pass(&note(What::Card("Extra Joker Card".into())), &c, 13.0), "not chosen");
        // Taken out again: no message any more.
        c.toggle_item_msg("sieglouse card");
        assert!(!c.wants_item("Sieglouse Card"));
        assert!(!gate.pass(&note(What::Card("Sieglouse Card".into())), &c, 1000.0));
    }

    /// A vending shop's client (`left_game` with the shop's start): thrown out of the game like
    /// a hunter when the player gave the window nothing since the shop opened; with their input
    /// after it, the lobby is theirs. And a lost connection with the shop open says so.
    #[test]
    fn a_vending_shop_is_watched_for_the_way_out() {
        let clock = |t: f64| format!("{:02}:{:02}", (t / 3600.0) as u32, ((t % 3600.0) / 60.0) as u32);
        let mut s = CharWatch::new("S");
        s.left_game(100.0, Some(50.0));
        let e = s.lobby(105.0, Lobby::Login, false).expect("thrown out with the shop");
        assert_eq!(e.what, What::Incident(Incident::LeftGame { kind: Lobby::Login }));
        // The player logged out themselves after opening the shop: nothing.
        let mut p = CharWatch::new("P");
        p.player_input(80.0);
        p.left_game(100.0, Some(50.0));
        assert!(p.lobby(105.0, Lobby::CharSelect, false).is_none());
        // No shop, no hunting: nothing either.
        let mut n = CharWatch::new("N");
        n.left_game(100.0, None);
        assert!(n.lobby(105.0, Lobby::Login, true).is_none());
        // The connection lost with the shop open: the message says what was lost.
        let mut d = CharWatch::new("D");
        let e = d.lost_shop(200.0).expect("one incident");
        assert_eq!(e.what, What::Incident(Incident::Disconnected));
        assert!(e.telegram_text(&clock).contains("Wie: der Verkaufsstand war offen"), "{}", e.telegram_text(&clock));
        assert!(d.lost_shop(210.0).is_none(), "one message per incident");
    }
}
