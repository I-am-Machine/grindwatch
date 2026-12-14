//! Worker thread: watches every Ragnarok client and publishes exactly one [`CharView`] per client
//! window. Everything is read from pixels of the window (captured in the background, so windows
//! may be covered by others); nothing is ever sent to the game.

use crate::grabber::{GameWin, Grabber};
use crate::killwatch::{self, KillShared, Probe, WinKills};
use crate::perf::{self, Stage};
use crate::platform;
use grindwatch::bar::{BarEvent, BarTracker};
use grindwatch::barsteps::{self, BarSteps};
use grindwatch::character::{CharRuntime, Verdict};
use grindwatch::chatbox::{find_chat_boxes, find_covered_logs, first_tab_open, mask_fingerprint, prepare_mask, read_part_n, slot_lines, text_mask};
use grindwatch::chatwins::{ChatTick, ChatWins};
use grindwatch::expratio::{LineShare, Share};
use grindwatch::config::{data_dir, AppConfig};
use grindwatch::display::{self, Problem};
use grindwatch::exptable::{need, ExpTable};
use grindwatch::hud::{self, AutoHunt};
use grindwatch::hunt::{HuntConfig, HuntStatus, IncidentKind};
use grindwatch::imageops::{load_png_rgba, prepare_for_ocr_ex, save_png_rgba, Rgba, OCR_PAD};
use grindwatch::namebook::{self, NameBook};
use grindwatch::marketreport;
use grindwatch::namereport;
use grindwatch::windownames;
use grindwatch::names;
use grindwatch::notify::{card_name, CharWatch, Event as NotifyEvent, Incident, What};
use grindwatch::parser::ExpParser;
use grindwatch::inventory;
use grindwatch::killshare::{self, KillSituation, KillSource, KillTotal};
use grindwatch::lobby::{self, Lobby};
use grindwatch::mobbars::COVERED;
use grindwatch::loot::{self, Prices};
use grindwatch::lootlog::LootLog;
use grindwatch::pricebook::PriceBook;
use grindwatch::portrait;
use grindwatch::rozero::{read_bars, Bars, HEADER, STRIP_H};
use grindwatch::telegram::{Cmd, Notifier};
use grindwatch::vitals::{self, Vital};
use grindwatch::weightlog::{self, WeightLog};
use grindwatch::TextLine;
use grindwatch::{tr, trf};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(750);
/// The name a character shows under until its own is read.
pub const UNNAMED: &str = "Name wird erkannt…";
/// Seconds between header reads once the name is known (and while it is not).
const HEADER_EVERY: (f64, f64) = (6.0, 2.0);
/// One client gets a full-frame scan (chat box, map, autohunt, portrait) per tick, in turn.
const SCAN_MIN_GAP: f64 = 4.0;
/// ... a client in the background that hunts settled on a known map only this often (see
/// `scan_gap`): its full scans find the same each time, and what does change there shows in the
/// reads of every tick first, which bring its scan forward (`HUD_LOST_TICKS`). With 9 clients
/// the full scans were a third of the tracker's work (5.11.2026).
const SCAN_SETTLED_GAP: f64 = 20.0;
/// Ticks in a row in which the reads of every tick find neither HP, SP nor the EXP strip of a
/// client that showed them: its HUD is gone (a loading screen, the lobby, the "connection lost"
/// screen), its full scan comes at once. Two, so the fade of a teleport (well under a second)
/// does not call for one.
const HUD_LOST_TICKS: u32 = 2;
/// How long full scans skip pictures the teleport fade dimmed (see `Engine::scan_client`); a
/// fade takes well under a second, after this the picture counts as it looks.
const DIM_SKIP_SECS: f64 = 3.0;
/// How often a client whose autohunt toggles are neither beside the minimap nor where they were
/// found before is searched for them in the whole picture while the rest of its HUD shows.
const TOGGLES_SEARCH_EVERY: f64 = 20.0;
/// How long one look at the waiting pictures of the game window in front may take
/// (`Engine::market_front`); one picture is always read. Up to 1.3.293 every waiting picture was
/// read in one go: with stores open up to 30 of them (`frontfeed::QUEUE`), about a second each,
/// and for half a minute nothing else was read. On 19.11.2026, 16:45 to 16:48, four ticks took 33
/// to 36 s each (`debug/stillstand.txt`), the battle logs of all characters were read about half
/// as often as usual (39 and 42 reads a minute instead of 67 to 83 before), and EXP lines
/// scrolled out of them unread.
const MARKET_FRONT_BUDGET: Duration = Duration::from_millis(300);
/// How often the game window in front is looked at for stores (see `Engine::market_front`).
const MARKET_FRONT_GAP: f64 = 1.5;
/// ... and while a store is open in it: five times a second, between the ticks too. An item
/// window looked at for a moment and closed again went unseen at 1.5 s (16.10.2026: of about 13
/// item windows the player opened in six minutes on the market, 6 were never read; the player
/// keeps many open for less than a second).
const MARKET_FRONT_SHOP_GAP: f64 = 0.2;
/// ... and so for this long after the last store or Shop Search closed: walking the market, the
/// next store opens a moment later and may be closed again within a second (up to 1.3.140 the
/// gap went back to 1.5 s at once, and a store open for less than that could go unseen).
const MARKET_TOUR_SECS: f64 = 60.0;
/// ... and in a town without a store open yet: the first store of a walk is caught as quickly.
const MARKET_FRONT_TOWN_GAP: f64 = 0.5;
/// Longest pause of the tracker after which the map a window showed counts as read once (see
/// `Client::map_before`): an update's restart takes 10 to 20 seconds.
const MAP_RESTORE_SECS: i64 = 90;
/// Consecutive reads of another confirmed name before the client counts as switched to it.
const SWITCH_READS: u32 = 3;
/// Reads of another name further apart than this start its count over.
const PENDING_STALE: f64 = 60.0;
/// The market reading skipping a window for a loading screen, noted in the market log only when
/// the screen lasts this long (a warp takes a few seconds).
const LOADING_OFF: &str = "Ladebildschirm";
const MARKET_OFF_LOADING_SECS: f64 = 20.0;
/// Seconds between searches for the character window when it is not where it was; the search of
/// the whole picture by OCR (for the big window) only every `UI_SEARCH_FULL` seconds.
const UI_SEARCH: f64 = 8.0;
const UI_SEARCH_FULL: f64 = 45.0;
/// The longest pause between two OCRs of the whole picture of a client whose character window
/// stays unfound (covered, another program in front, a layout no reader knows).
const UI_SEARCH_FULL_MAX: f64 = 600.0;
/// Searches for a character window per tick, over all clients: after a start or an update all
/// clients searched in the same tick, each with up to 8 OCRs and every 45 s one of the whole
/// picture in tiles at twice its size (27.10.2026). The others wait for the next tick.
const UI_SEARCHES_PER_TICK: u32 = 1;
/// Where the "L" of "Lv." sits in the small HUD line at its usual place.
const HUD_L: (i32, i32) = vitals::LEVEL_AT;
/// A client without a name this long keeps pictures of its reads (`debug/name_*`), for a few
/// seconds every `NAME_DIAG_EVERY`, at most `NAME_SAVES` per run.
const NAME_DIAG_AFTER: f64 = 60.0;
const NAME_DIAG_EVERY: f64 = 900.0;
const NAME_SAVES: usize = 24;
/// The name log in the debug folder (`Engine::name_log`): a line per read of a client without a
/// name, the same line again only after `NAME_LOG_EVERY` seconds; past `NAME_LOG_MAX` bytes the
/// file starts over (the old one kept as `namen-protokoll.alt.txt`).
const NAME_LOG: &str = "namen-protokoll.txt";
const NAME_LOG_EVERY: f64 = 30.0;
const NAME_LOG_MAX: u64 = 1 << 20;
/// Seconds between reads of the big window: it carries the HP and SP numbers.
const BASIC_EVERY: f64 = 1.5;
/// While the pixels of the full window give its name, level, HP, SP and weight, OCR reads it only
/// this often (it found the window and told the full one from the short one; the pixels read all
/// of it exactly since 1.3.217). OCR of the window was a fifth of the tracker's work with 9
/// clients (5.11.2026: 260 reads a minute, 60 ms of every second).
const BASIC_OCR_EVERY: f64 = 60.0;
/// Level readings kept, and how many must agree before the level shown changes.
const LEVEL_READS: usize = 7;
const LEVEL_AGREE: usize = 3;
/// Length of the sliding window for EXP/h, so every client is measured over the same real time.
const RATE_WINDOW: f64 = 900.0;
/// The short window beside it: EXP/h of the last 5 minutes, which shows a change of the pace (a
/// new spot, a pause, a buff) long before the 15 minutes do.
const RATE_SHORT: f64 = 300.0;
/// The bars of a party pooled this long ago still size a character's lines (`Stats::group_share`,
/// pooled every 5 s while its partners are known); after that its own bar does.
const GROUP_SHARE_FRESH: f64 = 20.0;
/// Active seconds of hunting behind "Level-Up in": a forecast over hours needs a steadier rate
/// than the 15 minutes of EXP/h (see `Stats::hour_rate`).
const FORECAST_WINDOW: f64 = 3600.0;
/// A strip reading at most this old is the fill of now; an older one (the strip not read for a
/// while) is carried forward with the EXP counted since, like a covered fill.
const BARS_FRESH: f64 = 15.0;
/// "Level-Up in" shows the range the EXP left allows instead of one time when the range is
/// wider than this share of the time.
const ETA_RANGE_SHOWN: f64 = 0.3;
/// Largest amount one pickup of a monster drop brings; more in one message is a trade or storage.
const MAX_DROP_STACK: u32 = 2;
/// Seconds the battle log is read without an item message before the hint "Item-Meldungen
/// fehlen" may come; and the weight that came in meanwhile beyond which it comes even for a
/// character whose item messages were read before (see `Stats::items_unseen`). With the item
/// messages on, a single line read in all that time is enough to keep it away.
const NO_ITEMS_SECS: f64 = 600.0;
const NO_ITEMS_RISE: u32 = 100;
/// Falls of a character's HP, while its battle log shows EXP or item lines, with not one damage
/// line read before the hint "Schadensmeldungen fehlen" comes (see `DamageLines`). With the damage
/// messages on, a single line read in all that time keeps it away.
const NO_HITS_FALLS: u32 = 30;
/// An EXP or item line this recent: the battle log is read and shows what the game prints there
/// (`ChatWins::log_seen`).
const DAMAGE_LOG_LATELY: f64 = 300.0;
/// For a character whose item messages were never read: the weight that has to come in while
/// the battle log is read before it counts as looting without item messages. A card weighs 1:
/// one or two cards whose lines the OCR missed are no reason for the hint, ten of the lightest
/// items are.
const NO_ITEMS_PICKED: u32 = 10;
/// How long a pickup seen while hunting tells that a character loots, if only now and then
/// (`CharView::looted_ago`): an autohunt that picks up cards only goes hours without one.
const LOOTED_MEMORY: f64 = 24.0 * 3600.0;
/// Seconds without a single changed pixel before a client's picture counts as standing still: a
/// lost connection freezes it behind its message box, a hanging client stops drawing. Only
/// watched while autohunt runs (a live client may stand still too, see `still_hunting`).
const FROZEN_AFTER: f64 = 20.0;
/// Seconds Windows has to count a game window as not responding, without a break, before the
/// client counts as hanging. Windows says so after 5 s without the window taking messages; a
/// live client takes them with every picture it draws.
const HUNG_AFTER: f64 = 20.0;
/// Seconds a hang has to last before it is reported (Telegram, the banner, "Client hängt" in the
/// status line); a shorter one is a stutter, shown as "Client ruckelt" and told nowhere. When
/// the PC is busy all its clients stop answering together and come back by themselves: on the
/// user's PC from 19. to 22.10.2026 76 hangs were reported (52 Telegram messages, mostly all
/// hunting clients within seconds), every one over on its own, 67 within 80 s, the longest
/// after 4 min 50 s. The user took them for disconnects ("das ist too much"). A real hang lasts
/// hours (see `hunt_halted`).
const HANG_TOLD_AFTER: f64 = 300.0;
/// Reads in a row that miss a "connection lost" box found before, until it counts as gone (a
/// single read can fail).
const BOX_MISSES: u8 = 2;
/// Seconds of chat reading without any EXP line before the battle-log hint is shown (once the
/// bar moved more than `BAR_AFTER_LINE` seconds after the last EXP line: kills the chat did not
/// show).
const NO_EXP_HINT_AFTER: f64 = 60.0;
const BAR_AFTER_LINE: f64 = 15.0;
/// Autohunt counts as stuck when it is on, the character has not moved for `STUCK_STILL` seconds
/// and no EXP arrived for `STUCK_NO_EXP` seconds: it keeps hitting a monster that is already gone.
const STUCK_STILL: f64 = 60.0;
const STUCK_NO_EXP: f64 = 90.0;
/// Input at most this many seconds old goes to the window in front now (see `note_player`,
/// called every 50 ms between the ticks).
const PLAYER_INPUT_FRESH: f64 = 1.0;
/// SP potions that last less than this get a message (and again when they are used up).
const POTS_LOW: f64 = 3600.0;
/// EXP this recent counts as hunting (by hand, autohunt off) for the messages about running out
/// of potions, converters and arrows (`Client::uses_supplies`).
const SUPPLY_HUNT_SECS: f64 = 300.0;

/// What is due about converters: 2 all used up, 1 last less than `POTS_LOW`, else 0.
fn conv_stage(count: u32, left: Option<f64>) -> u8 {
    if count == 0 {
        2
    } else if left.is_some_and(|l| l < POTS_LOW) {
        1
    } else {
        0
    }
}
/// A hunting character whose inventory is closed or off the potion tab this long gets one
/// message (nothing can be counted then).
const INV_CLOSED_MSG: f64 = 600.0;
/// In the classic look: a weight older than this is no longer to be seen (the full Basic
/// Information window shows it on every read).
const WEIGHT_HIDDEN_AFTER: f64 = 60.0;
/// The classic look counts this long after the Basic Information window was last read.
const CLASSIC_KEEP: f64 = 120.0;

/// What a client's inventory window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub enum InvView {
    Closed,
    OtherTab,
    #[cfg_attr(test, default)]
    Potions,
}
/// SP potions gone while the inventory is not in sight: the SP fell under `SP_DRY` of its maximum
/// after the last EXP, autohunt is still on and no EXP came for `SP_DRY_NO_EXP` seconds. With
/// potions left, autohunt drinks one long before the SP is that low.
const SP_DRY: f64 = 0.10;
const SP_DRY_NO_EXP: f64 = 180.0;
/// What the Gym Pass adds to the weight limit (10 levels of 200), and below which weight limit
/// a hunting character probably lacks it (with it, nearly every character is above).
const GYM_PASS_WEIGHT: f64 = 2000.0;
const GYM_HINT_BELOW: u32 = 4500;
/// An inventory may stand full this long when that saves a whole storage run (half an hour of
/// one character's loot against a trip to the PC).
const PLAN_WAIT: f64 = 1800.0;
/// Window over which the weight gain is measured for "inventory full in". Chosen on 230 hours
/// of logged hunting: the last 3 hours against 1.5 hours' worth of history predicted the next
/// 3 to 8 hours best (about a third less error than 1 hour against 20 minutes).
const WEIGHT_WINDOW: f64 = 3.0 * 3600.0;
/// A weight read that moved more than this share of the maximum since the last accepted one is
/// only taken when the next read shows the same number (misreads of a covered inventory).
const WEIGHT_STEP: f64 = 0.03;
/// How many seconds of logged history the live weight trend is weighed against: pickups come in
/// bursts, so a short live window alone swings wildly (a quarter of an hour counts 14 %); after
/// three hours of live data the current pace counts two thirds.
pub const WEIGHT_PRIOR_SECS: f64 = 5400.0;
fn day_plan_path() -> PathBuf {
    data_dir().join("telegram-tagesplan.txt")
}

/// The storage plan for the next 24 hours as a short message: one line per run.
fn day_plan_text(day: &[grindwatch::storageplan::Run], _nights: &[grindwatch::storageplan::Block], _sleep: Option<grindwatch::storageplan::Sleep>) -> String {
    let now = chrono::Local::now();
    let at = |secs: f64| (now + chrono::Duration::seconds(secs as i64)).format("%H:%M").to_string();
    let runs: Vec<&grindwatch::storageplan::Run> = day.iter().filter(|r| r.until <= 24.0 * 3600.0).collect();
    if runs.is_empty() {
        return tr!("🗓️ Storage Plan: in den nächsten 24 Stunden musst du kein Inventar entleeren.").into();
    }
    let mut text = trf!("🗓️ Storage Plan, nächste 24 Stunden: {}× Inventare entleeren", runs.len());
    for r in &runs {
        let when = if r.until <= 60.0 { tr!("jetzt").to_string() } else { trf!("bis {}", at(r.until)) };
        let mark = if r.before_woe {
            format!(" · {}", tr!("vor der WoE"))
        } else if r.before_away {
            format!(" · {}", tr!("bevor du weg bist"))
        } else if r.before_sleep {
            format!(" · {}", tr!("vor dem Schlafen"))
        } else if r.everyone {
            format!(" · {}", tr!("einmal alle"))
        } else {
            String::new()
        };
        text.push_str(&format!("\n{}  {}{}", when, r.chars.join(", "), mark));
    }
    text
}

/// The last reminder of a storage run comes this long before its deadline; the plan is made
/// this often (every 10 s up to 1.3.292).
const PLAN_LAST_SECS: f64 = 900.0;
const PLAN_EVERY: f64 = 30.0;

/// The message about the next storage run, short: whom to empty by when, and when the one
/// after comes. `last`: the reminder a quarter of an hour before the deadline.
fn plan_text(plan: &[grindwatch::storageplan::Run], _invs: &[grindwatch::storageplan::Inventory], last: bool) -> String {
    let now = chrono::Local::now();
    let at = |secs: f64| (now + chrono::Duration::seconds(secs as i64)).format("%H:%M").to_string();
    let Some(next) = plan.first() else { return String::new() };
    let why = if next.before_woe {
        format!(" ({})", tr!("vor der WoE"))
    } else if next.before_away {
        format!(" ({})", tr!("bevor du weg bist"))
    } else if next.before_sleep {
        format!(" ({})", tr!("vor dem Schlafen"))
    } else {
        String::new()
    };
    let what = next.inventories();
    let mut text = if last {
        trf!("Noch 15 Minuten: bis {} {} entleeren{}: {}", at(next.until), what, why, next.chars.join(", "))
    } else if next.until <= 60.0 {
        trf!("Jetzt {} entleeren{}: {}", what, why, next.chars.join(", "))
    } else {
        trf!("{} entleeren bis {}{}: {}", what, at(next.until), why, next.chars.join(", "))
    };
    if !next.full_at_night.is_empty() {
        let late: Vec<String> = next.full_at_night.iter().map(|(n, t)| format!("{} ~{}", n, at(*t))).collect();
        text.push('\n');
        text.push_str(&trf!("Trotzdem vorher voll: {}", late.join(", ")));
    }
    if let Some(after) = plan.get(1) {
        text.push('\n');
        text.push_str(&trf!("Danach erst wieder gegen {}", at(after.until)));
    }
    text
}

/// An incident whose character the header has not shown again since goes out after this many
/// seconds anyway: a header that stays unreadable must not swallow it. Nothing is ever dropped
/// because of time, only because of what the client showed (see `flush_events`).
const INCIDENT_HOLD_MAX: f64 = 180.0;
/// A new portrait must be seen this often, over at least this many seconds, before it replaces
/// the stored one (the first portrait of a character is taken at once).
const PORTRAIT_SEEN: u32 = 3;
const PORTRAIT_STEADY_SECS: f64 = 20.0;
/// Weight share from which a character can no longer cast (game rule).
const WEIGHT_NO_CAST: f64 = 0.9;
/// OCR calls per tick (headers + chats); further reads wait for the next tick so the loop
/// keeps its pace with many clients. A small battle log is read every tick (see `chatwins`).
const OCR_PER_TICK: u32 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub enum Tone {
    Good,
    Warn,
    Bad,
    #[cfg_attr(test, default)]
    Quiet,
}

/// What a map brought so far, from the loot and weight logs (all characters).
#[derive(Clone, Debug)]
pub struct MapRow {
    pub name: String,
    /// Zeny per hour and character (own prices, else NPC), once 10 minutes are logged.
    pub zeny_per_h: Option<f64>,
    /// Hours of farming logged there (all characters added up).
    pub hours: f64,
    pub zeny: u64,
    /// Weight gain per hour and character while autohunting there.
    pub weight_per_h: Option<f64>,
}

/// Where the weight-gain rate for the "inventory full" forecast comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WeightSource {
    /// Measured in this session only (no history on this map yet).
    Live,
    /// This session's minutes weighed against the logged hours on this map (own data or all
    /// characters').
    Blend { live_min: f64, hist_h: f64, own: bool },
    /// Logged earlier for this character on this map (hours of data).
    OwnHistory(f64),
    /// Logged earlier for all characters on this map (hours of data).
    MapHistory(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub enum ClientState {
    #[cfg_attr(test, default)]
    Live,
    Loading,
    Minimized,
    /// Out of the game: title, login, server list or character select.
    Lobby,
}

/// A client out of the game, for the tracker: short label ("Char-Auswahl", "Login", "nicht im
/// Spiel"), since when (time of day) and the line for the overview.
#[derive(Clone, Debug, PartialEq)]
pub struct LobbyView {
    pub label: String,
    pub since: String,
    pub line: String,
}

/// An item of the SP potion frame: signature (hex), icon and count once the inventory showed it,
/// uses while hunting lately, and whether the player took it out of the SP potions.
#[derive(Clone)]
pub struct PotItem {
    pub sig: String,
    /// The item's name where it is a known one (the inventory shows icons only).
    pub name: Option<&'static str>,
    pub icon: Option<Arc<Rgba>>,
    pub count: Option<u32>,
    pub uses: u32,
    pub removed: bool,
}

/// The weight of the autopot's potions a character carries now: in pots mode, their counts times
/// the weight of one piece (see `pots::piece_weight`). They are drunk while hunting, so they never
/// fill the inventory. `None` otherwise (pots mode off, no potion known yet, not counted yet, or
/// one whose weight is still being measured).
fn pot_load(pots: &grindwatch::pots::PotWatch, cfg: &grindwatch::config::TelegramConfig, name: &str, now: f64) -> Option<f64> {
    if !cfg.pots_active(name) {
        return None;
    }
    let stocks: Vec<grindwatch::pots::Stock> = [false, true].into_iter().map(|hp| cfg.pot_sigs(name, hp)).filter(|s| !s.is_empty()).map(|s| pots.stock(&s, now)).collect::<Option<_>>()?;
    let load = stocks.iter().map(|s| s.weight_now()).sum::<Option<f64>>()?;
    (!stocks.is_empty()).then_some(load)
}

/// Why the weight of the autopot's potions is not known in pots mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PotWeightGap {
    /// The inventory has not shown them since the start: their counts are not known.
    Uncounted,
    /// One of them is no item the tracker knows the weight of (`pots::piece_weight`): the weight
    /// of one piece is measured from the inventory weight while the autopot takes them.
    Measuring,
}

/// An elemental converter the character's autohunt uses: icon and count once the inventory
/// showed it, and pieces used while hunting lately.
#[derive(Clone)]
pub struct ConvItem {
    pub element: grindwatch::pots::Element,
    pub icon: Option<Arc<Rgba>>,
    pub count: Option<u32>,
    pub uses: u32,
}

/// A character's stay on the map it farms (see `grindwatch::mapstay`).
#[derive(Clone, Debug, PartialEq)]
pub struct StayView {
    pub map: String,
    /// Since when (clock time: "14:05", or "15.10. 22:10" on another day).
    pub since: String,
    /// Its own kills with the seconds they were counted in, and the loot's value with the seconds
    /// of hunting.
    pub kills: u64,
    pub kill_secs: f64,
    pub zeny: u64,
    pub zeny_secs: f64,
    /// What it picked up there, item by item with the amount (most first), for the items the
    /// player can choose for the line (`config::MapTotalShow`); counted in `zeny_secs`.
    pub items: Vec<(String, u64)>,
    /// Its own damage there in the seconds of fighting, and the damage per second of it once
    /// there is enough fighting (`mapstay::Stay::dps`).
    pub dmg: u64,
    pub dmg_secs: f64,
    pub dps: Option<f64>,
    /// Seconds since it left that map, while it visits another one.
    pub away: Option<f64>,
}

/// (`Default` only for tests: a character with nothing read yet.)
#[derive(Clone)]
#[cfg_attr(test, derive(Default))]
pub struct CharView {
    /// Stable per client window; used by the UI for selection.
    pub id: isize,
    pub name: String,
    pub level: Option<u32>,
    pub map: Option<String>,
    pub autohunt: Option<bool>,
    /// Front portrait from the equipment window, else the best front view from the game world.
    pub avatar: Option<(u64, Arc<Rgba>)>,
    /// The portrait was cut out of the game world (no equipment window seen yet).
    pub avatar_from_world: bool,
    /// SP potions counted for this character: on/off, and (count, used per hour, seconds since
    /// the inventory showed it) of all its SP items together once one is known. The SP items
    /// themselves, and items used up while hunting that are not counted (not judged yet, or
    /// taken out by the player); HP potions are left out.
    pub pots_on: bool,
    pub pots: Option<(u32, Option<f64>, f64)>,
    pub pot_items: Vec<PotItem>,
    pub pot_open: Vec<PotItem>,
    /// The same for the heal potions the autopot drinks.
    pub heal_on: bool,
    pub heal: Option<(u32, Option<f64>, f64)>,
    pub heal_items: Vec<PotItem>,
    /// The elemental converters its autohunt uses, counted like the potions: on/off, all of them
    /// together (count, used per hour, seconds since seen), and each element.
    pub conv_on: bool,
    pub conv: Option<(u32, Option<f64>, f64)>,
    pub conv_items: Vec<ConvItem>,
    /// Converters used up while hunting that the player took out (to count them again).
    pub conv_open: Vec<ConvItem>,
    /// The arrows on its shortcut bars, once a slot with arrows was seen: all of them together
    /// (count, used per hour, seconds since the bars showed them), and each slot (`removed` and
    /// `sig` unused).
    pub arrows_on: bool,
    pub arrows: Option<(u32, Option<f64>, f64)>,
    pub arrow_items: Vec<PotItem>,
    /// Weight of the autopot's potions in the inventory and taken off per hour, once known.
    pub pot_weight: Option<(f64, f64)>,
    /// What the inventory window shows, and for how many seconds already.
    pub inv_view: InvView,
    /// The character window is the short Basic Information window: no weight anywhere on screen.
    pub basic_short: bool,
    /// The full Basic Information window is where it was at its last read (open and big).
    pub basic_open: bool,
    /// The game's hotkey bar lies over the full Basic Information window: its weight row is hidden.
    pub basic_bar_over: bool,
    /// The classic look, where the weight shows only in the full Basic Information window, and
    /// it has not been readable for a minute.
    pub weight_hidden: bool,
    /// The weight is read from the full Basic Information window: a closed inventory costs
    /// only the potions' counts, not the weight.
    pub weight_basic: bool,
    pub inv_since: f64,
    /// The SP ran dry while hunting with the inventory closed: the potions are probably gone.
    pub pots_dry: bool,
    /// Pots mode: as the player set it (`None`: automatic), what automatic says now (one of the
    /// autopot's potions is known), and whether it is on. Off, everything about potions above
    /// stays empty.
    pub pots_mode: Option<bool>,
    pub pots_auto: bool,
    pub pots_active: bool,
    /// In pots mode: the weight without the autopot's potions once their weight is known, and
    /// why it is not known yet where the potions are.
    pub loot_weight: Option<u32>,
    pub pot_weight_gap: Option<PotWeightGap>,
    /// What that weight gains per hour: the loot alone (learnt on the weight without potions).
    pub loot_per_h: Option<f64>,
    /// (current, max, seconds since read) from the inventory window.
    pub weight: Option<(u32, u32, f64)>,
    pub hp: Option<Vital>,
    pub sp: Option<Vital>,
    pub base_per_h: Option<f64>,
    /// The same EXP of the lines over the last 5 minutes (`RATE_SHORT`) only, and whether most of
    /// it was estimated. Only from the battle log: the bar's pixel steps are far too coarse for 5
    /// minutes.
    pub base_per_h_short: Option<f64>,
    pub short_estimated: bool,
    /// The rate comes from the battle log (exact) rather than the bar.
    pub rate_from_chat: bool,
    /// The battle log misses lines, by the bar (see `grindwatch::expratio`), and EXP/h is the
    /// lines sized by the bar through the EXP table (`Stats::exp_rate`): the factor, and the bars
    /// it was measured on (more than one: the party sharing EXP).
    pub sized: Option<(f64, usize)>,
    /// The rate is a rough estimate from the EXP bar's pixel steps (battle log shows no EXP).
    pub rate_estimated: bool,
    /// The player switched the character's EXP/h to the bar's steps (`barsteps::by_bar`), and
    /// the steps its rate rests on: 1000 for the share of the small character window (0.1 %),
    /// else the strip's pixels.
    pub rate_by_bar: bool,
    pub bar_step_len: Option<u32>,
    /// Pixel steps of the Base bar seen so far and how many the estimate needs.
    pub bar_steps: (usize, usize),
    /// The numbers behind the rates, for the explanations: the battle log's EXP in the window of
    /// EXP/h and its seconds; without lines, the bar's pixel steps (pixels, EXP of one pixel,
    /// seconds); the kills and the loot value in their windows with the seconds.
    pub exp_window: Option<(u64, f64)>,
    pub bar_window: Option<(f64, f64, f64)>,
    pub kill_window: Option<(usize, f64)>,
    pub zeny_window: Option<(u64, f64)>,
    /// NPC sell value of the pickups per hour (battle-log item messages), and in total.
    pub zeny_per_h: Option<f64>,
    /// The Zeny/h comes from the per-map loot log: (hours of data, the character's own).
    pub zeny_hist: Option<(f64, bool)>,
    /// NPC value of all loot since the recording started (all maps, kept across restarts), and
    /// the day it started.
    pub zeny_total: Option<(u64, String, f64)>,
    /// Kills and loot on the map it farms, since it came there (see `grindwatch::mapstay`).
    pub stay: Option<StayView>,
    pub loot_zeny: u64,
    /// Monsters this character hit (each counted once, see `grindwatch::mobbars`), and per hour.
    /// Kills of the current measurement (the score), all kills since recording, when the
    /// measurement started (clock time), and kills per hour.
    pub kills: Option<u64>,
    pub kills_total: u64,
    pub kills_total_secs: f64,
    pub kills_wall_since: Option<String>,
    /// How long the kill score and the Zeny of this map have been measured (seconds).
    pub kills_secs: Option<f64>,
    pub zeny_secs: Option<f64>,
    pub kills_per_h: Option<f64>,
    /// Damage per second from the battle log's lines about the damage it deals (see
    /// `grindwatch::dps`): the last 5 minutes and this measurement.
    pub dps: grindwatch::dps::DpsView,
    /// Where the count comes from; with `KillSource::Party` the count, rate and total are the
    /// party's kills (its EXP messages).
    pub kills_source: KillSource,
    /// Characters it shares EXP with on this map (once known).
    pub kills_partners: Vec<String>,
    /// This measurement's monsters hit by itself (bars).
    pub kills_bars: u64,
    /// Share of the fight zone around the character under game windows.
    pub kills_cover: f32,
    /// Kills from EXP messages since the recording started, and the seconds counted.
    pub party_total: u64,
    pub party_total_secs: f64,
    /// Picked-up items with amount and NPC value, most valuable first.
    pub loot: Vec<(String, u32, u64)>,
    /// Picked-up items without a known NPC price.
    pub loot_unknown: Vec<String>,
    pub base_frac: Option<f64>,
    /// While the end of the Base fill is covered: the last visible value carried forward with the
    /// EXP counted since, or at least the visible part.
    pub base_frac_est: Option<f64>,
    pub base_frac_min: Option<f64>,
    pub base_hidden: bool,
    pub job_frac: Option<f64>,
    pub job_pct_per_h: Option<f64>,
    /// The Job bar's (filled, length) pixels while its fill is read.
    pub job_fill_px: Option<(u32, u32)>,
    /// "Job-Level-Up in" (see `job_eta`): seconds, and how early and how late the job level may
    /// come.
    pub job_eta: Option<(f64, f64, f64)>,
    pub eta_secs: Option<f64>,
    /// How early and how late the level may come (see `LevelEta`), corrected like `eta_secs`.
    pub eta_range: Option<(f64, f64)>,
    /// The EXP left alone is known too roughly for one time (the last pixels of a level): the
    /// forecast is not judged in the protocol.
    pub eta_exp_wide: bool,
    /// The range holds how the pace of earlier quarter hours varied, not only the EXP left.
    pub eta_spread: bool,
    /// What "Level-Up in" rests on, for the tooltip: the pace and the EXP left; both together
    /// for the forecast protocol.
    pub eta_pace: String,
    pub eta_fill: String,
    /// At the highest base level: no EXP/h, no "Level-Up in" any more.
    pub max_level: bool,
    /// Where the fill comes from (see `LevelEta`): the character window, or the bar's pixels
    /// (filled, length); and whether the pace holds earlier hunting on the map.
    pub eta_fill_window: bool,
    pub eta_fill_px: Option<(u32, u32)>,
    pub eta_earlier: bool,
    pub eta_basis: String,
    /// The calculation of "Level-Up in": EXP left, EXP of the whole level, pace (EXP per hour).
    pub eta_calc: Option<(f64, f64, f64)>,
    /// The last levels of the character the tracker saw from start to end, against the EXP table
    /// (see `grindwatch::levelrun`), oldest first.
    pub level_check: Vec<String>,
    /// What the battle log says about the table's entry for the current level (see
    /// `grindwatch::needbook`).
    pub table_check: Option<String>,
    /// How the level-up forecasts of all characters did so far.
    pub level_quality_all: Option<grindwatch::prognose::Quality>,
    /// The forecasts as calculated, before the correction learnt from earlier ones (by
    /// `prognose::Kind::index`), and how the forecasts of each kind did for this character.
    pub forecast_raw: [Option<f64>; 5],
    pub forecast_quality: Vec<(grindwatch::prognose::Kind, grindwatch::prognose::Quality)>,
    /// Seconds until the inventory counts as full (`weight_full`), 0 when it already is.
    pub weight_full_secs: Option<f64>,
    /// Pots mode: the whole weight is at the limit only because of the potions, so nothing is
    /// picked up; with the seconds until the autopot has drunk it below (at its usual pace).
    pub pots_over: Option<Option<f64>>,
    /// Weight share at which the inventory counts as full (the autohunt setting, 68 %).
    pub weight_full: f64,
    /// Weight shares for the red warning and the yellow "almost full".
    pub weight_warn: f64,
    pub weight_soon: f64,
    /// The weight is not rising (nothing picked up lately).
    pub weight_steady: bool,
    /// It hunts but picks nothing up (see `loot::LootWatch`), or the player marked it so
    /// (`loot_off`): its inventory never gets full, so there is no forecast, no storage run and no
    /// "full" message for it.
    pub no_loot: bool,
    /// The player marked it as not looting (switch in the overview): no hints about missing item
    /// messages, a closed inventory or a weight that cannot be read.
    pub loot_off: bool,
    /// Seconds since it last picked something up while hunting (an item message, or its weight
    /// rose), within `LOOTED_MEMORY`; not for one marked as not looting. With `no_loot` it loots
    /// only now and then ("lootet selten"): an autohunt that picks up cards only, say.
    pub looted_ago: Option<f64>,
    /// Weight gain per hour behind the forecast and where it comes from.
    pub weight_per_h: Option<(f64, WeightSource)>,
    pub spark: Vec<f32>,
    pub active_secs: f64,
    pub control: (Tone, String),
    /// (short overview line, title, how to fix) when a setting in the game needs attention
    /// (battle log, the window with the name, the minimap).
    pub chat_hint: Vec<(String, String, String)>,
    pub hunt: (Tone, String),
    pub state: ClientState,
    /// Out of the game since a moment (the values shown are from before).
    pub lobby: Option<LobbyView>,
    /// "Karte gefunden: Poring Card" for some minutes after a card was picked up.
    pub card: Option<String>,
    /// Every card found since the tracker started: (time of day, name).
    pub cards: Vec<(String, String)>,
    /// Where the minimap is (its top left corner) in a picture of this size (client pixels, the
    /// game's UI scaling undone), as the full scans last found it: the ring of a mini boss's mark
    /// goes over it (see `grindwatch::bossmarks`).
    pub minimap_at: Option<((u32, u32), (u32, u32))>,
}

pub struct Shared {
    pub views: Vec<CharView>,
    pub status: String,
    pub alerts: Vec<String>,
    /// Client id whose measurement the UI asked to restart.
    pub reset: Option<isize>,
    /// The UI asked to restart the measurement of every character at once ("Sitzung neu
    /// starten" above the overview); the totals and the maps' values stay.
    pub reset_all: bool,
    /// The UI asked to delete everything recorded on this PC ("Alle Daten löschen"): the Zeny
    /// total, every map's values, the items found and the kill totals of every character.
    pub reset_zeny_total: bool,
    /// The UI asked to forget everything logged on this map (Zeny and weight, all characters).
    pub reset_map: Option<String>,
    pub started_wall: chrono::DateTime<chrono::Local>,
    /// The player's own item prices (edited in the UI, used by the engine).
    pub prices: PriceBook,
    /// Every item found since the recording started, for the price list.
    pub items: Vec<ItemRow>,
    /// The maps of the own characters as the "Markt > Maps > Privat" view shows them.
    pub own_maps: Vec<grindwatch::mapshare::MapDetail>,
    /// Loot value of all characters together since the recording started, and the day it began.
    pub zeny_all: Option<(u64, String)>,
    /// Per map, from the loot log: (map, Zeny per character-hour once 10 minutes are logged,
    /// hours farmed by all characters together, loot value).
    pub maps: Vec<MapRow>,
    /// The confirmed character names (`namen.json`): the only names anything is kept under or
    /// shown with. The UI lists them and lets the player remove one; the engine confirms new ones.
    pub names: NameBook,
    /// The next storage runs (seconds from the moment they were planned, characters) and when
    /// they were planned.
    pub plan: Vec<grindwatch::storageplan::Run>,
    pub plan_at: Option<std::time::Instant>,
    /// Hunting characters with a low weight limit, probably without the Gym Pass: (name,
    /// weight limit, hours from emptied to full now, the same with the Gym Pass).
    pub gym_hints: Vec<(String, u32, f64, f64)>,
    /// The day's storage plan with the overview, waiting for the UI to add a picture of the
    /// tracker; the UI asks for one with `status_wanted` (button on the Telegram page).
    pub status_request: Option<String>,
    pub status_wanted: bool,
    /// Problems of this PC rather than of one client (no OCR, no background capture, settings
    /// not saved), shown above the clients.
    pub notices: Vec<Notice>,
    /// Windows draws its yellow border around every game window the tracker reads (Windows 10).
    pub capture_border: bool,
    /// A store or the Shop Search is open in a client, or store rows wait for their map: no time
    /// for an automatic update (its restart would lose them).
    pub market_busy: bool,
}

/// A problem with Windows or the PC, with what helps.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// Button label and the Settings page (`ms-settings:` URI) it opens.
    pub action: Option<(String, String)>,
}

/// One found item for the price list.
#[derive(Clone, Debug)]
pub struct ItemRow {
    pub name: String,
    /// Pieces found, all characters and maps.
    pub found: u64,
    /// NPC sell price per piece.
    pub npc: u32,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            views: Vec::new(),
            status: tr!("Starte…").into(),
            alerts: Vec::new(),
            reset: None,
            reset_all: false,
            reset_zeny_total: false,
            reset_map: None,
            started_wall: chrono::Local::now(),
            prices: PriceBook::load(&prices_path()),
            items: Vec::new(),
            zeny_all: None,
            maps: Vec::new(),
            own_maps: Vec::new(),
            names: NameBook::open(&data_dir()),
            plan: Vec::new(),
            gym_hints: Vec::new(),
            plan_at: None,
            status_request: None,
            status_wanted: false,
            notices: Vec::new(),
            capture_border: false,
            market_busy: false,
        }
    }
}

/// Whether the data folder takes files: Err((folder, reason)) when not.
fn data_writable() -> Result<(), (String, String)> {
    let dir = data_dir();
    let probe = dir.join(".schreibtest");
    let r = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&probe, b"ok"));
    let _ = std::fs::remove_file(&probe);
    r.map_err(|e| (dir.display().to_string(), e.to_string()))
}

pub fn prices_path() -> PathBuf {
    data_dir().join("item-preise.json")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatHint {
    /// The battle log shows EXP but no item messages, so no Zeny/h.
    NoItems,
    /// No chat window with the battle-log layout found.
    NoTab,
    /// Another tab than "Kampfmeldung" is open.
    WrongTab,
    /// Chat windows are there, but none shows EXP lines (the battle log closed, or its EXP
    /// messages switched off).
    NoExp,
    /// The battle log is there, but another game window lies over it (`ChatWins::covered`).
    Covered,
    /// The battle log shows EXP or item lines and the HP keeps falling, but not one damage line:
    /// the game's damage messages are off (`DamageLines`).
    NoHits,
}

impl ChatHint {
    pub fn texts(self) -> (String, String) {
        let (title, body) = match self {
            ChatHint::NoExp => (
                tr!("Kampflog nicht erkannt: keine EXP-Meldungen"),
                tr!("Kein Chatfenster zeigt EXP-Meldungen. Im Spiel den Kampflog offen lassen (Tab „Kampfmeldung“, vorn im Chatfenster oder als eigenes Fenster) und dort in den Einstellungen die EXP-Meldungen anhaken. Bis dahin misst der Tracker nur über den EXP-Balken."),
            ),
            ChatHint::WrongTab => (
                tr!("Kampflog nicht erkannt: anderer Chat-Tab offen"),
                tr!("Im Spiel im Chatfenster den ersten Tab links anklicken (deutscher Client: „Kampfmeldung“). Gerade ist ein anderer Tab offen, deshalb sieht der Tracker die Kampfmeldungen nicht."),
            ),
            ChatHint::NoItems => (
                tr!("Item-Meldungen fehlen, keine Zeny/h"),
                tr!("Im Spiel im Chatfenster beim ersten Tab links (deutscher Client: „Kampfmeldung“) die Einstellungen öffnen und die Item-Meldungen („You got …“, deutsch „… x 1 erhalten“) anhaken. Dann rechnet der Tracker die Zeny pro Stunde nach NPC-Preis."),
            ),
            ChatHint::NoTab => (
                tr!("Kampflog nicht erkannt"),
                tr!("Der Tracker findet den Kampflog nicht: das Chatfenster ist zu, von einem anderen Spielfenster verdeckt oder aus dem Bild geschoben. Im Spiel das Chatfenster offen und frei lassen, mit dem ersten Tab (deutscher Client: „Kampfmeldung“) vorn; eine Zeile Höhe reicht. Bis dahin misst der Tracker nur über den EXP-Balken."),
            ),
            ChatHint::NoHits => (
                tr!("Schadensmeldungen fehlen im Kampflog"),
                tr!("Der Char verliert immer wieder HP, aber im Kampflog steht keine einzige Schadenszeile („Sie haben von [Monster] … Schaden erhalten.“): im Spiel sind die Kampfmeldungen über Schaden aus. Ohne sie gibt es keinen Miniboss-Alarm und keine Miniboss-Markierung auf der Minimap, keine DPS, keine Schadenszeilen im Todesbericht und keine WoE-Clips. Im Spiel im Chatfenster beim ersten Tab links (deutscher Client: „Kampfmeldung“) die Einstellungen öffnen und „Kampfmeldung“ anhaken. Alle Spielfenster teilen sich diese Einstellung, und das zuletzt geschlossene gibt sie beim nächsten Start allen anderen mit: darum in jedem Spielfenster anhaken."),
            ),
            ChatHint::Covered => (
                tr!("Kampflog verdeckt: ein anderes Fenster liegt darüber"),
                tr!("Im Spiel liegt ein anderes Fenster (etwa Skill Tree oder Inventar) über dem Kampflog. Der Tracker sieht nur dessen Rand und den Anfang der EXP-Zeilen und kann sie nicht lesen. Das Fenster schließen oder zur Seite schieben, bis der Kampflog ganz frei ist. Bis dahin misst der Tracker nur über den EXP-Balken."),
            ),
        };
        (title.into(), body.into())
    }

    /// Short line for the overview.
    pub fn short(self) -> &'static str {
        match self {
            ChatHint::NoExp => tr!("Kampflog nicht erkannt: keine EXP-Meldungen"),
            ChatHint::WrongTab => tr!("Kampflog nicht erkannt: ersten Chat-Tab öffnen"),
            ChatHint::NoTab => tr!("Kampflog nicht erkannt"),
            ChatHint::NoItems => tr!("Kampfmeldungen: Item-Meldungen einschalten (Zeny/h)"),
            ChatHint::Covered => tr!("Kampflog verdeckt: Fenster darüber wegschieben"),
            ChatHint::NoHits => tr!("Kampfmeldungen: Schadensmeldungen einschalten (Minibosse, DPS)"),
        }
    }
}

/// What a client's chat windows look like right now.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChatState {
    /// A chat window delivers EXP lines: one came lately, or the bar has not moved since the
    /// last one (nothing killed meanwhile).
    pub exp_box: bool,
    pub box_found: bool,
    pub first_tab_open: Option<bool>,
    pub scans_failed: u32,
    /// Seconds the chat windows have been read without any EXP line (since the last one).
    pub silent_secs: f64,
    /// The character is expected to receive EXP (autohunt on or bar moving).
    pub expects_exp: bool,
    /// A battle log with EXP lines lies under another game window (`ChatWins::covered`).
    pub covered: bool,
}

/// Whether the chat windows deliver EXP lines: the last one (`exp_seen`) came lately, or the bar
/// has not moved since (nothing was killed meanwhile). A battle log closed while hunting stops
/// delivering once the bar moves without a line.
fn exp_delivering(exp_seen: Option<f64>, bar_moved_at: Option<f64>, now: f64) -> bool {
    exp_seen.is_some_and(|t| now - t < NO_EXP_HINT_AFTER || bar_moved_at.map_or(true, |b| b <= t + BAR_AFTER_LINE))
}

/// Decides whether a client needs a hint about its battle log.
pub fn chat_hint(c: ChatState) -> Option<ChatHint> {
    if c.exp_box {
        None
    } else if c.covered && c.expects_exp && (c.silent_secs >= NO_EXP_HINT_AFTER || (!c.box_found && c.scans_failed >= 3)) {
        // Before any other: the battle log is there, a window over it is what keeps it unread.
        Some(ChatHint::Covered)
    } else if !c.box_found {
        (c.scans_failed >= 3).then_some(ChatHint::NoTab)
    } else if c.first_tab_open == Some(false) {
        Some(ChatHint::WrongTab)
    } else if c.expects_exp && c.silent_secs >= NO_EXP_HINT_AFTER {
        Some(ChatHint::NoExp)
    } else {
        None
    }
}

/// "Level-Up in": the EXP left of the level over the pace of the last hour hunted.
///
/// The EXP left is only known to one step of the drawn fill: one pixel of the strip is 0.24 % of
/// the level, at level 67 nearly 940,000 EXP or eight minutes of a party's hunting. While the end
/// of the fill is under the chat window, the fill is the last one seen carried forward with the
/// EXP counted since, as exact as that count. Near the end of a slow level the EXP left is then
/// smaller than what it is known to: a forecast of six minutes may be fourteen (the one level-up
/// forecast judged so far, 15.10.2026: Khabib_Normagomedov at level 67, 6.4 minutes forecast, 14.3
/// real, one pixel of EXP apart). `exp_lo` and `exp_hi` say how early and how late the level can
/// come at the pace by that alone.
///
/// The pace is the session's last hour hunted blended with the character's earlier hunts on the
/// map (see `grindwatch::pace`): while the session is short mostly the history's. How much the
/// pace of the time ahead may vary comes from the quarter hours of those hunts; with the EXP
/// left that gives `lo` and `hi`. Whether the pace holds over the hours to come is what the
/// forecast protocol judges.
#[derive(Clone, Debug, PartialEq)]
struct LevelEta {
    secs: f64,
    lo: f64,
    hi: f64,
    /// The same from the EXP left alone, at the pace.
    exp_lo: f64,
    exp_hi: f64,
    /// `lo` and `hi` hold the pace's spread too.
    spread: bool,
    /// What it rests on: the fill ("Füllung 420/421 px") and the pace ("7,3 M EXP/h: …"), in
    /// German for the forecast protocol, and the same in the player's language for the tooltip.
    fill: String,
    pace: String,
    fill_shown: String,
    pace_shown: String,
    /// Where the fill comes from, for the tooltip: the character window (to 0.1 %), or the
    /// pixels of the bar (filled, length); neither while its end is covered.
    fill_window: bool,
    fill_px: Option<(u32, u32)>,
    /// The pace holds earlier hunting on this map.
    earlier: bool,
    /// The numbers of the calculation: EXP left to the next level, EXP of the whole level, and
    /// the pace (EXP per hour) the time rests on.
    left: f64,
    need: f64,
    rate: f64,
}

impl LevelEta {
    /// The EXP left is known too roughly for one time: not a forecast to judge.
    fn wide(&self) -> bool {
        self.exp_hi - self.exp_lo > ETA_RANGE_SHOWN * self.secs.max(1.0)
    }

    fn basis(&self) -> String {
        format!("{}; {}", self.fill, self.pace)
    }
}

/// Base EXP per hour, short: "7,3 M", "640.000".
fn per_h(r: f64) -> String {
    if r >= 1e6 {
        format!("{:.1} M", r / 1e6).replace('.', ",")
    } else {
        grindwatch::util::fmt_int(r.round() as u64)
    }
}

/// What the EXP pipeline needs besides the readings of a tick (see `Stats::tick_exp`).
struct ExpSetup<'a> {
    parser: &'a ExpParser,
    table: &'a ExpTable,
    ptable: &'a ExpTable,
    hunt_cfg: &'a HuntConfig,
    idle_secs: f64,
    tolerance_pct: f64,
}

/// EXP statistics of the character currently logged in on a client. Replaced when another
/// character logs in on that client.
struct Stats {
    rt: CharRuntime,
    level: u32,
    job: BarTracker,
    job_level: u32,
    /// (active seconds, total base EXP) samples for the sparkline.
    hist: VecDeque<(f64, f64)>,
    last_sample: f64,
    consistent: VecDeque<bool>,
    bars: Option<Bars>,
    /// Bar EXP total when the chat box was first found, to judge "bar moves, chat silent".
    chat_gain0: Option<f64>,
    /// When reading the battle log started, and (time, base EXP) of every counted line since.
    chat_since: Option<f64>,
    gains: VecDeque<(f64, u64)>,
    counted_base: u64,
    /// The bar against the lines (see `grindwatch::expratio`): this character's own bar
    /// (`own_share`), the bars of all characters it shares EXP with pooled (`group_share`, with
    /// the moment it was pooled, see `Engine::update_sharing`), the one that counts
    /// (`line_share`: the pool while it is fresh, else its own), the factor it finds (above 1 when
    /// the battle log misses lines), and the line EXP so scaled, added up as it came. EXP/h
    /// (`exp_rate`) and "Level-Up in" are sized by the factor; the EXP totals (level runs, quarter
    /// hours, map values) stay the lines added up.
    share: LineShare,
    own_share: Option<Share>,
    group_share: Option<(Share, f64)>,
    line_share: Option<Share>,
    factor: f64,
    scaled_base: f64,
    /// Base EXP lines a partner's battle log showed and this one missed (see
    /// `killshare::missed`), with the partner's name, waiting for the next tick to be counted.
    partner_lines: Vec<(u64, String)>,
    /// Last time the bar's EXP total grew.
    bar_moved_at: Option<f64>,
    /// Lines of the chat window EXP counts from: another size of window misses another share of
    /// the lines, so the comparison with the bar starts over.
    exp_slots: Option<usize>,
    /// Last bar fraction that was fully visible, with the base EXP total and the level at that
    /// moment, so the fraction can be carried forward while the end of the fill is covered.
    known_frac: Option<(f64, f64, u32)>,
    /// When the strip (or the character window's bars) was last read: `bars` is that reading.
    bars_at: Option<f64>,
    /// Stretches of the bar against the battle log, for the EXP table (`grindwatch::needbook`).
    need_probe: grindwatch::needbook::Probe,
    /// Pixel steps of the Base bar for the rough rate when the battle log shows no EXP.
    steps: BarSteps,
    /// The same for the Job bar (see `job_rate`).
    job_steps: BarSteps,
    /// Pickups from the battle log: item -> (amount, NPC value), and (time, value) per pickup.
    loot: BTreeMap<String, (u32, u64)>,
    /// (time, item, amount, NPC value) of every pickup, for the rate.
    loot_times: VecDeque<(f64, String, u32, u64)>,
    loot_zeny: u64,
    loot_unknown: BTreeMap<String, u32>,
    /// Inventory weight when reading the battle log started.
    weight_at_chat: Option<u32>,
    /// What came into the inventory while hunting since then: the rises of the weight added up
    /// (potions and arrows only take weight off), see `items_unseen`.
    weight_rise: u32,
    /// Loot and Zeny/h count from entering the current map.
    loot_since: Option<f64>,
    /// Item messages were seen at all this session (the battle log shows them).
    loot_ever: bool,
    /// Last moment counted as hunting time in the per-map loot log.
    loot_clock: Option<f64>,
}

impl Stats {
    fn new(level: u32) -> Self {
        Self {
            rt: CharRuntime::default(),
            level,
            job: BarTracker::default(),
            job_level: 1,
            hist: VecDeque::new(),
            last_sample: -1e9,
            consistent: VecDeque::new(),
            bars: None,
            chat_gain0: None,
            chat_since: None,
            gains: VecDeque::new(),
            counted_base: 0,
            share: LineShare::default(),
            own_share: None,
            group_share: None,
            line_share: None,
            factor: 1.0,
            scaled_base: 0.0,
            partner_lines: Vec::new(),
            bar_moved_at: None,
            exp_slots: None,
            known_frac: None,
            bars_at: None,
            need_probe: Default::default(),
            steps: BarSteps::default(),
            job_steps: BarSteps::default(),
            loot: BTreeMap::new(),
            loot_times: VecDeque::new(),
            loot_zeny: 0,
            loot_unknown: BTreeMap::new(),
            weight_at_chat: None,
            weight_rise: 0,
            loot_since: None,
            loot_ever: false,
            loot_clock: None,
        }
    }

    /// The battle log, read for `NO_ITEMS_SECS`, showed not one item message ("You got …") while
    /// `NO_ITEMS_RISE` of weight came into the inventory while hunting: the character loots, and
    /// its item messages are switched off or not where the tracker reads (with them on, the OCR
    /// reads at least some of the lines). On 17.10.2026 NinaAckermann looted Hoods and Sandals on
    /// Geffen Field for more than five hours (300 weight a quarter hour) with not one line read,
    /// and the hint stayed away because a card had been read on another map the day before.
    fn items_unseen(&self, now: f64) -> bool {
        !self.loot_ever && self.weight_rise >= NO_ITEMS_RISE && self.chat_since.is_some_and(|t| now - t >= NO_ITEMS_SECS)
    }

    /// Whether the hint "Item-Meldungen fehlen" shows for a character in the game (`live`) the
    /// player did not mark as not looting (`loot_off`): its battle log delivers EXP lines but
    /// showed not one item message for `NO_ITEMS_SECS`, while the weight rose since by more than
    /// a few cards (`picked_up`; `None` while the weight is not read: then many kills stand for
    /// pickups). A weight read that barely rose means there was hardly anything to show: an
    /// autohunt that picks up cards only (ThisIsNuts!, 3.11.2026, item messages on). A character
    /// whose item messages were read before (`items_known`) has them switched on: a quiet spell
    /// (it picks up little, one line was misread) is no reason for the hint, unless far more came
    /// in (`items_unseen`).
    fn no_items(&self, live: bool, loot_off: bool, picked_up: Option<bool>, items_known: bool, now: f64) -> bool {
        let s = &self.rt.session;
        let looted = picked_up.unwrap_or(s.lines - s.est_lines >= 160);
        live && !loot_off
            && s.lines > 0
            && !self.loot_ever
            && self.chat_since.is_some_and(|t| now - t >= NO_ITEMS_SECS)
            && ((!items_known && looted) || self.items_unseen(now))
    }

    /// Starts the loot tally over, on entering another map.
    fn reset_loot(&mut self, now: f64) {
        self.loot.clear();
        self.loot_times.clear();
        self.loot_zeny = 0;
        self.loot_unknown.clear();
        self.loot_since = Some(now);
    }

    fn restart(&mut self) {
        self.rt.reset();
        self.job.reset_counters();
        self.job.forget();
        self.hist.clear();
        self.chat_gain0 = None;
        self.chat_since = None;
        self.gains.clear();
        self.counted_base = 0;
        self.share.clear();
        self.own_share = None;
        self.group_share = None;
        self.line_share = None;
        self.factor = 1.0;
        self.scaled_base = 0.0;
        self.partner_lines.clear();
        self.bar_moved_at = None;
        self.exp_slots = None;
        self.steps.reset();
        self.job_steps.reset();
        self.loot.clear();
        self.loot_times.clear();
        self.loot_zeny = 0;
        self.loot_unknown.clear();
        self.weight_at_chat = None;
        self.weight_rise = 0;
    }

    /// Value of the pickups per hour (own prices where set, else NPC), over the same window as
    /// the EXP rate.
    fn zeny_rate(&self, now: f64, book: &PriceBook) -> Option<f64> {
        self.zeny_window(now, book).map(|(z, span)| z as f64 / span * 3600.0)
    }

    /// What `zeny_rate` rests on: the value picked up in its window and the window's seconds.
    fn zeny_window(&self, now: f64, book: &PriceBook) -> Option<(u64, f64)> {
        let since = self.chat_since?.max(self.loot_since.unwrap_or(f64::MIN));
        let span = (now - since).min(RATE_WINDOW);
        let picked = !self.loot.is_empty() || !self.loot_unknown.is_empty();
        (span >= 90.0 && picked).then(|| (self.loot_times.iter().filter(|l| l.0 >= now - span).map(|l| book.value(&l.1, l.2 as u64, l.3)).sum::<u64>(), span))
    }

    /// Value of everything picked up on this map (own prices where set, else NPC).
    fn loot_value(&self, book: &PriceBook) -> u64 {
        self.loot.iter().map(|(item, (n, npc))| book.value(item, *n as u64, *npc)).sum()
    }

    /// Feeds one reading of the Job bar: fraction `f` of a bar `len` px long, `filled` px of it.
    /// A Job bar that grew is hunting, like a Base bar that grew (see `CharRuntime::tick_chat`):
    /// the session counts it as activity, so a character whose battle log shows no EXP is not
    /// paused as idle between two Base pixels while its Job bar moves, and the gain is credited
    /// even when the session had paused meanwhile.
    fn job_bar(&mut self, now: f64, f: f64, filled: u32, len: u32, ptable: &ExpTable) {
        if self.job.settled.is_some_and(|prev| f > prev + self.job.noise() || f < prev - 0.3) {
            self.rt.session.wake(now);
        }
        let credit = self.rt.session.crediting();
        let ev = self.job.update(f, len, credit, ptable, &mut self.job_level);
        if matches!(ev, BarEvent::Gain(_) | BarEvent::LevelUp | BarEvent::NoTable(_)) {
            self.rt.session.activity(now);
        }
        self.job_steps.update(now, filled, len);
    }

    /// Base EXP per hour over the last `RATE_WINDOW` seconds of real time (or since reading the
    /// battle log started), the same window for every client: the EXP of the lines added up (with
    /// those of a partner's battle log this one missed), not scaled by the bar.
    fn chat_rate(&self, now: f64) -> Option<f64> {
        self.chat_window(now).map(|(sum, span)| sum as f64 / span * 3600.0)
    }

    /// EXP/h as shown: the lines of `chat_rate`, sized by the bar through the EXP table where the
    /// battle log misses lines (`factor`, measured over the last hour on this character's bar or,
    /// while it shares EXP, on the bars of the whole party). The lines tell the pace of the last
    /// 15 minutes, the bar how much of the EXP they show: a small battle log in a party shows
    /// three quarters or less, and every character's bar knows all of it.
    fn exp_rate(&self, now: f64) -> Option<f64> {
        self.chat_rate(now).map(|r| r * self.factor)
    }

    /// The same over the last `RATE_SHORT` seconds.
    fn exp_rate_short(&self, now: f64) -> Option<f64> {
        self.short_rate(now).map(|r| r * self.factor)
    }

    /// The same over the last `RATE_SHORT` seconds only (or since reading the battle log started).
    fn short_rate(&self, now: f64) -> Option<f64> {
        self.chat_window_of(now, RATE_SHORT).map(|(sum, span)| sum as f64 / span * 3600.0)
    }

    /// What `chat_rate` rests on: the EXP of the lines in its window and the window's seconds.
    fn chat_window(&self, now: f64) -> Option<(u64, f64)> {
        self.chat_window_of(now, RATE_WINDOW)
    }

    /// The EXP of the lines in the last `window` seconds and the seconds it covers: since reading
    /// the battle log started, while that is shorter.
    fn chat_window_of(&self, now: f64, window: f64) -> Option<(u64, f64)> {
        let span = (now - self.chat_since?).min(window);
        if span < 90.0 || self.rt.session.lines == 0 {
            return None;
        }
        Some((self.gains.iter().filter(|g| g.0 >= now - span).map(|g| g.1).sum(), span))
    }

    /// Base EXP per hour over the last `FORECAST_WINDOW` seconds of the session's active time,
    /// for "Level-Up in". The 15 minutes of `chat_rate` are right for the rate shown, but far
    /// too short for a forecast over hours: a party pause, a teleport or a minute without
    /// monsters moves the time by a multiple. The battle log's lines (estimated ones included,
    /// as in `chat_rate`), for this forecast scaled by the bar where the battle log misses lines
    /// (see `grindwatch::expratio`); pauses the session drops as idle do
    /// not count, a shorter pause does. Before the lines cover a whole hour, all the hunting
    /// time since the first one, once that is `RATE_WINDOW` (until then the 15-minute rate
    /// serves): after a restart a fast quarter of an hour would otherwise stand for the next
    /// hours. Returns the rate and the hunting seconds it rests on.
    fn hour_rate(&self) -> Option<(f64, f64)> {
        let s = &self.rt.session;
        let first = s.events.first()?.0;
        let span = (s.active_secs - first).min(FORECAST_WINDOW);
        if span < RATE_WINDOW {
            return None;
        }
        let from = s.active_secs - span;
        let sum: u64 = s.events.iter().filter(|e| e.0 >= from).map(|e| e.1).sum();
        Some((sum as f64 / span * 3600.0 * self.factor, span))
    }

    /// The fill of the level now, and the base EXP it was carried forward with: the strip's
    /// reading if it is fresh and shows the end of the fill, else the last one that did, carried
    /// forward with the EXP counted since (the end of the fill under the chat window, or the
    /// strip not read for a while).
    fn fill_now(&self, now: f64, table: &ExpTable) -> Option<(f64, Option<f64>)> {
        let fresh = self.bars_at.is_some_and(|t| now - t <= BARS_FRESH);
        if let Some(f) = self.bars.filter(|_| fresh).and_then(|b| b.base) {
            return Some((f, None));
        }
        let (f, total, _) = self.known_frac.filter(|k| k.2 == self.level)?;
        let carried = (self.forecast_total() - total).max(0.0);
        Some(((f + carried / need(table, self.level)? as f64).min(1.0), Some(carried)))
    }

    /// "Level-Up in" (see `LevelEta`): the EXP left over the pace of the last hour hunted (the
    /// 15-minute rate `base_per_h` before there is a quarter of an hour of lines, or without
    /// lines the bar's steps), blended with the character's earlier hunts on the map (`prior`).
    #[allow(clippy::too_many_arguments)]
    fn level_eta(&self, now: f64, table: &ExpTable, lines_live: bool, base_per_h: Option<f64>, tolerance_pct: f64, prior: Option<&grindwatch::pace::Prior>) -> Option<LevelEta> {
        let n = need(table, self.level)? as f64;
        let bars = self.bars?;
        let (frac, carried) = self.fill_now(now, table)?;
        // The session's pace and the hunting time behind it.
        let s = &self.rt.session;
        let hunted = s.events.first().map_or(0.0, |e| s.active_secs - e.0);
        let hour = if lines_live { self.hour_rate() } else { None };
        let session = match hour {
            Some((r, _)) => Some((r, hunted)),
            None if lines_live => base_per_h.map(|r| (r * self.factor, self.chat_since.map_or(0.0, |t| (now - t).min(RATE_WINDOW)))),
            None => base_per_h.map(|r| (r, RATE_WINDOW / 3.0)),
        };
        let (rate, history) = grindwatch::pace::blend(session, prior)?;
        let left = (1.0 - frac) * n;
        // The drawn fill ends on a whole step (a pixel of the strip, a tenth of a per cent in the
        // short character window); whether the game rounds the part of a step up or down is not
        // known, so the EXP left lies within one step either way.
        let step = n / bars.len.max(1) as f64;
        let (mut lo, mut hi) = (left - step, left + step);
        if let Some(c) = carried {
            match (lines_live, self.line_share) {
                // Counted by lines checked against the bar: as exact as that check.
                (true, Some(sh)) => {
                    lo -= c * sh.allowed(tolerance_pct);
                    hi += c * sh.allowed(tolerance_pct);
                }
                // Lines not checked against the bar yet may show as little as half of the EXP
                // (a party's small battle log; they never show more).
                (true, None) => lo -= c,
                // Without lines nothing counts what comes while the fill is covered.
                (false, _) => lo = 0.0,
            }
        }
        let secs = |exp: f64| exp.max(0.0) / rate * 3600.0;
        let center = secs(left);
        // How much the pace over that time may vary, from the quarter hours of earlier hunts.
        let spread = prior.and_then(|p| p.spread(center));
        let (f_lo, f_hi) = spread.unwrap_or((1.0, 1.0));
        let pct = |f: f64| format!("{:.2} %", f * 100.0).replace('.', ",");
        let fill = match carried {
            None if bars.len == 1000 => format!("Füllung {} (Charakterfenster)", pct(frac)),
            None => format!("Füllung {}/{} px", bars.base_px.0, bars.len),
            Some(c) => format!(
                "Füllung verdeckt: zuletzt {} gesehen, seitdem {} EXP gezählt",
                pct(self.known_frac.map_or(frac, |k| k.0)),
                grindwatch::util::fmt_int(c as u64)
            ),
        };
        // Only this forecast sizes the lines by the bar; EXP/h shows them as read.
        let sized = if self.factor > 1.0 { format!(", Kampfmeldung nach dem Balken +{:.0} %", (self.factor - 1.0) * 100.0) } else { String::new() };
        let own = match (hour, session) {
            (Some(_), Some((r, _))) => format!("{:.0} min Jagdzeit dieser Sitzung ({}{sized})", (hunted / 60.0).max(1.0), per_h(r)),
            (None, Some((r, _))) if lines_live => format!("EXP/h der letzten Viertelstunde ({}{sized})", per_h(r)),
            (None, Some((r, _))) => format!("Balkenschritte ({})", per_h(r)),
            _ => String::new(),
        };
        let earlier = prior.filter(|_| history > 0.0).map(|p| {
            let at = p.level.map_or(" (alle Level)".to_string(), |l| format!(", Lv. {l}"));
            format!("{} h frühere Jagd auf dieser Map ({}{at})", format!("{:.1}", p.secs / 3600.0).replace('.', ","), per_h(p.rate))
        });
        let pace = match (own.is_empty(), earlier) {
            (false, Some(e)) => format!("{} EXP/h aus {own} und {e}, diese zu {:.0} %", per_h(rate), history * 100.0),
            (true, Some(e)) => format!("{} EXP/h aus {e}", per_h(rate)),
            _ => format!("{} EXP/h aus {own}", per_h(rate)),
        };
        // The same in the player's language for the tooltip (the German ones above go into the
        // forecast protocol).
        let pct_shown = |f: f64| grindwatch::i18n::decimal(&format!("{:.2} %", f * 100.0));
        let per_h_shown = |r: f64| if r >= 1e6 { grindwatch::i18n::decimal(&format!("{:.1} M", r / 1e6)) } else { grindwatch::util::fmt_int(r.round() as u64) };
        let fill_shown = match carried {
            None if bars.len == 1000 => trf!("Füllung {} (Charakterfenster)", pct_shown(frac)),
            None => trf!("Füllung {}/{} px", bars.base_px.0, bars.len),
            Some(c) => trf!(
                "Füllung verdeckt: zuletzt {} gesehen, seitdem {} EXP gezählt",
                pct_shown(self.known_frac.map_or(frac, |k| k.0)),
                grindwatch::util::fmt_int(c as u64)
            ),
        };
        let sized_shown = if self.factor > 1.0 { format!(", {}", trf!("Kampfmeldung nach dem Balken +{:.0} %", (self.factor - 1.0) * 100.0)) } else { String::new() };
        let own_shown = match (hour, session) {
            (Some(_), Some((r, _))) => trf!("{:.0} min Jagdzeit dieser Sitzung ({}{})", (hunted / 60.0).max(1.0), per_h_shown(r), sized_shown),
            (None, Some((r, _))) if lines_live => trf!("EXP/h der letzten Viertelstunde ({}{})", per_h_shown(r), sized_shown),
            (None, Some((r, _))) => trf!("Balkenschritte ({})", per_h_shown(r)),
            _ => String::new(),
        };
        let earlier_shown = prior.filter(|_| history > 0.0).map(|p| {
            let at = p.level.map_or(format!(" ({})", tr!("alle Level")), |l| format!(", Lv. {l}"));
            trf!("{} h frühere Jagd auf dieser Map ({}{})", grindwatch::i18n::decimal(&format!("{:.1}", p.secs / 3600.0)), per_h_shown(p.rate), at)
        });
        let earlier = earlier_shown.is_some();
        let pace_shown = match (own_shown.is_empty(), earlier_shown) {
            (false, Some(e)) => trf!("{} EXP/h aus {} und {}, diese zu {:.0} %", per_h_shown(rate), own_shown, e, history * 100.0),
            (true, Some(e)) => trf!("{} EXP/h aus {}", per_h_shown(rate), e),
            _ => trf!("{} EXP/h aus {}", per_h_shown(rate), own_shown),
        };
        Some(LevelEta {
            secs: center,
            lo: secs(lo) / f_hi,
            hi: secs(hi) / f_lo,
            exp_lo: secs(lo),
            exp_hi: secs(hi),
            spread: spread.is_some(),
            fill,
            pace,
            fill_shown,
            pace_shown,
            fill_window: carried.is_none() && bars.len == 1000,
            fill_px: (carried.is_none() && bars.len != 1000).then_some((bars.base_px.0, bars.len)),
            earlier,
            left,
            need: n,
            rate,
        })
    }

    /// Base EXP gained this session: the battle log's lines added up once it delivers them (with
    /// those of a partner's battle log this one missed), else the bar.
    fn base_total(&self) -> f64 {
        if self.rt.session.lines > 0 {
            self.rt.session.base as f64
        } else {
            self.rt.bar.gained
        }
    }

    /// The same for "Level-Up in" only: the lines scaled by the bar where the battle log misses
    /// lines, to carry the fill forward under a cover.
    fn forecast_total(&self) -> f64 {
        if self.rt.session.lines > 0 {
            self.scaled_base
        } else {
            self.rt.bar.gained
        }
    }

    /// Takes this tick's line EXP and bar EXP into the comparison of the two; `px_exp`: EXP of
    /// one bar pixel (`None` while the level or bar length is unknown).
    fn compare_bar(&mut self, now: f64, bar_before: f64, px_exp: Option<f64>, exp_slots: Option<usize>, tolerance_pct: f64) {
        if exp_slots.is_some() && exp_slots != self.exp_slots {
            self.share.clear();
            self.exp_slots = exp_slots;
        }
        let base = self.rt.session.base;
        self.scaled_base += base.saturating_sub(self.counted_base) as f64 * self.factor;
        let bar = self.rt.bar.gained;
        if bar > bar_before {
            self.bar_moved_at = Some(now);
            // Right on a pixel step: both totals for the comparison.
            self.share.sample(now, base as f64, bar);
        }
        self.own_share = px_exp.and_then(|px| self.share.share(px));
        // The party's bars while they were pooled lately; its own bar once it shares with nobody
        // (or its battle log is not read).
        self.line_share = self.group_share.filter(|g| now - g.1 <= GROUP_SHARE_FRESH).map(|g| g.0).or(self.own_share);
        self.factor = self.line_share.map_or(1.0, |s| s.factor(tolerance_pct));
    }

    /// One engine tick of the EXP pipeline: the strip read now (`None` when it could not be
    /// read), the battle log's read with what its line memory made of it, and the size of the
    /// chat window EXP counts from. Feeds the session, the bars, their comparison, the gains
    /// behind EXP/h and the fill carried forward under a cover. Returns what the tick counted,
    /// for the level runs (see `grindwatch::levelrun`).
    fn tick_exp(&mut self, now: f64, bars: Option<Bars>, exp: Option<(&[String], grindwatch::lines::UpdateOut)>, exp_slots: Option<usize>, k: &ExpSetup) -> grindwatch::levelrun::Delta {
        if let Some(b) = bars {
            if b.base.is_some() {
                self.steps.update(now, b.base_px.0, b.len);
            }
            self.consistent.push_back(b.consistent);
            while self.consistent.len() > 40 {
                self.consistent.pop_front();
            }
            if let Some(j) = b.job {
                self.job_bar(now, j, b.job_px.0, b.len, k.ptable);
            }
            // The end of the Base fill under a cover (the chat window): the bar is at least as
            // full as read last, so a much lower reading later is the next level.
            if b.base.is_none() {
                self.rt.bar.hidden = true;
            }
            self.bars = Some(b);
            self.bars_at = Some(now);
        }
        let s = &self.rt.session;
        let before = ((s.base - s.est_base) as f64, s.est_base as f64, self.base_total(), self.rt.bar.gained, s.active_secs);
        let bar_before = self.rt.bar.gained;
        let mut level = self.level;
        self.rt.tick_chat(now, exp, bars.and_then(|b| b.base.map(|f| (f, b.len))), k.parser, k.table, k.idle_secs, &mut level, k.hunt_cfg);
        self.level = level;
        // Lines a partner read that this battle log missed: read lines too, the game gave them
        // to both.
        for (base, from) in std::mem::take(&mut self.partner_lines) {
            let g = grindwatch::parser::ExpGain { base, job: 0 };
            if self.rt.session.add(now, g) {
                self.rt.recent.push_front((format!("{} EXP (Kampflog von {from})", grindwatch::util::fmt_int(base)), g));
                self.rt.recent.truncate(15);
            }
        }
        // The bar against the lines: EXP of one bar pixel at this level.
        let px_exp = self.bars.and_then(|b| need(k.table, self.level).map(|n| n as f64 / b.len.max(1) as f64));
        self.compare_bar(now, bar_before, px_exp, exp_slots, k.tolerance_pct);
        let base = self.rt.session.base;
        if base > self.counted_base {
            self.gains.push_back((now, base - self.counted_base));
            while self.gains.front().map_or(false, |g| g.0 < now - RATE_WINDOW - 60.0) {
                self.gains.pop_front();
            }
        }
        self.counted_base = base;
        // Only a reading of this tick that shows the end of the fill is where it stands now.
        if let Some(f) = bars.and_then(|b| b.base) {
            self.known_frac = Some((f, self.forecast_total(), self.level));
        }
        let s = &self.rt.session;
        let fill = bars.and_then(|b| b.base.map(|_| (b.base_px.0, b.len)));
        let stretch = self.need_probe.look(now, self.level, fill, (s.base - s.est_base) as f64, s.est_base as f64);
        let span = self.need_probe.span.take();
        if self.rt.session.active_secs - self.last_sample >= 15.0 {
            self.last_sample = self.rt.session.active_secs;
            let total = self.base_total();
            self.hist.push_back((self.rt.session.active_secs, total));
            while self.hist.len() > 400 {
                self.hist.pop_front();
            }
        }
        let s = &self.rt.session;
        grindwatch::levelrun::Delta {
            read: (s.base - s.est_base) as f64 - before.0,
            estimated: s.est_base as f64 - before.1,
            counted: (self.base_total() - before.2).max(0.0),
            bar: self.rt.bar.gained - before.3,
            active: s.active_secs - before.4,
            covered: self.bars.is_some_and(|b| b.base.is_none()),
            stretch,
            span,
        }
    }
}

/// Everything known about one client window.
/// What the last view of a client said about its forecasts, for matching them with the events
/// (see `Engine::learn_forecasts`).
#[derive(Clone, Debug, Default)]
struct ForecastPrev {
    name: Option<String>,
    full: bool,
    weight: Option<u32>,
    /// Counts of the SP items, the heal items and the converters.
    counts: [Option<u32>; 3],
    dry: bool,
    level: Option<u32>,
}

struct Client {
    id: isize,
    name: Option<String>,
    level: Option<u32>,
    /// Last level readings of the header: OCR misreads a digit now and then (66 as 69), so the
    /// level shown is the one most of them agree on.
    level_reads: VecDeque<u32>,
    /// Another name the header shows, while its reads are counted (a character change, or a
    /// new name being confirmed). Nothing read meanwhile goes to the client's character.
    switch: Option<Pending>,
    next_header: f64,
    last_scan: f64,
    /// The reads of every tick find its HUD (HP, SP or the EXP strip), and in how many ticks in a
    /// row they did not; its full scan is due at once (see `HUD_LOST_TICKS`).
    hud_tick: bool,
    hud_misses: u32,
    scan_now: bool,
    /// Where the full scan last found the autohunt toggles (the sword's top left corner): a
    /// settled client is looked at there every tick (`Engine::watch_toggles`).
    sword_at: Option<(u32, u32)>,
    /// Ticks in a row in which the toggles there showed the other state.
    sword_diff: u32,
    /// When the window was last looked at for stores while in front, and when the last of
    /// those looks found a store or the Shop Search open (see `MARKET_TOUR_SECS`).
    market_front_at: f64,
    market_store_at: f64,
    /// The character's own vending shop is open: since when (engine seconds), from the moment
    /// the game opened it (its setup window read, then the opening: `Outcome::own` of a vending
    /// store). Ends with the game (a lobby screen, the window gone) or with hunting again. A
    /// shop's client is watched for the "connection lost" box like a hunting one (`watched_still`),
    /// and told as thrown out of the game like one (the shop is gone then).
    vending: Option<f64>,
    /// Store rows read while the map was not known: they go out with it (see `market::Held`).
    market_held: grindwatch::market::Held,
    /// Rows of `market_held` dropped since the last market scan and why, for the market log.
    market_drops: Vec<String>,
    /// Rows of `market_held` read before the tracker restarted (`market::HeldSaved`) and the
    /// character the window showed then: they wait until the window's name is read and go only
    /// if it is that character (or none was known), see `Engine::market_scan`.
    restored_char: Option<Option<String>>,
    /// The map the window showed, confirmed and fresh, when the tracker closed (`windownames`),
    /// after a restart's pause: one read of it confirms it (see `Client::map_confirmed`). Gone
    /// with the first map confirmed or a loading screen.
    map_before: Option<String>,
    /// The time of its last market reading: pictures of the front feed taken earlier are read
    /// as of then (the market reading's sessions go by time and never back).
    market_t: f64,
    /// From when rows waiting for the map belong to the next map confirmed: the last loading
    /// screen, else the first read of another map than the current one (a warp whose loading
    /// screen fell between two scans). `None` once a map is confirmed.
    held_from: Option<f64>,
    /// The client's lines of the market log this run (as in `debug/markt-protokoll.txt`), for a
    /// report to the market server (`marketreport`), and when the first came; the store rows it
    /// read and handed on; whether it reported; its newest tuning picture of a store (PNG).
    market_lines: VecDeque<String>,
    market_since: Option<f64>,
    market_read: usize,
    market_out: usize,
    market_reported: bool,
    market_picture: Option<Vec<u8>>,
    /// Why the market reading skips the window (a name being switched, a loading screen, the
    /// header not confirmed after a lobby screen, a lobby screen), noted in the market log when it
    /// begins and ends: the reason, since when, whether it is in the log.
    market_off: Option<(&'static str, f64, bool)>,
    /// Every chat window of the client, each with its own line memory (see `grindwatch::chatwins`).
    chats: ChatWins,
    map: Option<String>,
    map_reads: VecDeque<String>,
    /// `map` was confirmed by reads since the last loading screen or lobby: only then is it
    /// where the character stands now (store prices take no map from before a relog or warp).
    map_fresh: bool,
    /// The map whose minimap was learnt on this visit.
    minimap_learnt: Option<String>,
    /// Where several fields share the name the box shows ("Prontera Field"): what the minimap
    /// told of the field on this visit (`which_field`).
    field: Option<FieldSeen>,
    /// Since a loading screen (or a read of another map) until a map is confirmed: `map` may be
    /// the map left, so loot, farming time and kills wait here for the map behind it.
    doubt: Option<MapDoubt>,
    /// What happened to the client's map lately (loading screens, maps confirmed, what waited
    /// and where it went), for the report when no map is read after a loading screen
    /// (`map_report`); whether that report went out this run.
    map_events: VecDeque<String>,
    map_reported: bool,
    /// Its chat windows went to the market server this run because it looted without one item
    /// message read (`loot_report`).
    loot_reported: bool,
    /// What it did since EXP last came in while it farms (`exp_report_due`).
    exp_quiet: ExpQuiet,
    /// Whether the game prints its damage messages for it (`DamageLines`).
    damage_lines: DamageLines,
    /// Where the name box under the minimap was last found, for this size of the picture: in a
    /// crowded market the merchants' signs cover its frame, but the box stays in its place.
    label_at: Option<((u32, u32), (i32, i32, u32, u32))>,
    /// Where the minimap was when its coordinates were last read, for this size of the picture:
    /// read there first (the market scans of an open store come five times a second).
    minimap_at: Option<((u32, u32), (u32, u32))>,
    /// Where the autohunt toggles were last found away from the minimap (the classic look draws
    /// them where the player put them), for this size of the picture: looked for there first.
    toggles_at: Option<((u32, u32), (u32, u32))>,
    /// When the whole picture may next be searched for the toggles while other parts of the HUD
    /// are to be seen (`Engine::toggles_elsewhere`).
    toggles_search_at: f64,
    /// Since when the full scans have seen only pictures the teleport fade dimmed
    /// (`hud::dimmed`): they are skipped for `DIM_SKIP_SECS`.
    dim_since: Option<f64>,
    /// `map` came from the minimap's picture, not from its name: good enough for hunting maps,
    /// but two maps may look alike (Sograt Desert and Prontera Market Street did).
    map_by_minimap: bool,
    autohunt: Option<AutoHunt>,
    loading: bool,
    minimized: bool,
    portrait_tried: bool,
    /// The file key the portrait was loaded under and is saved under (`NameBook::file_key`).
    portrait_key: String,
    avatar: Option<(u64, Arc<Rgba>, u64)>,
    /// Score of the portrait when it was cut out of the game world (none from the equipment
    /// window yet); a clearer front view replaces it.
    avatar_world: Option<f32>,
    /// Next time a front view is looked for in the game world.
    next_world: f64,
    /// Item counts of the inventory, for the SP potions, and what was reported about them
    /// (1: last less than an hour, 2: used up).
    pots: grindwatch::pots::PotWatch,
    pot_stage: u8,
    heal_stage: u8,
    conv_stage: u8,
    /// The arrows on the shortcut bars (skill bar, quick slots), counted there like the potions
    /// in the inventory (`hotbar`), and what is due about them (see `conv_stage`).
    arrows: grindwatch::hotbar::ArrowWatch,
    arrow_stage: u8,
    /// What the inventory shows (closed, another tab, the potions) and since when, and whether
    /// the player was told that nothing can be counted.
    inv_view: (InvView, f64),
    inv_sent: bool,
    /// The last time the SP was nearly empty, and whether "used up" came from the SP alone.
    sp_dry_at: f64,
    pot_guess: bool,
    weight: Option<(u32, u32, f64)>,
    /// (time, current weight) of the last reads, for the time until the inventory is full.
    weight_hist: VecDeque<(f64, u32)>,
    /// Last weight read that the per-map log continues from.
    weight_prev: Option<(f64, u32, Option<String>)>,
    /// Whether the two above follow the weight without the autopot's potions (pots mode).
    weight_pots: bool,
    /// Whether the character picks anything up while hunting (see `loot::LootWatch`), and
    /// whether the last view said it does not (its weight then stays out of the per-map log).
    loot_watch: loot::LootWatch,
    /// The weight rose between two reads while autohunt ran, not yet taken by the tick: the char
    /// picked something up (see `farm_weight`).
    weight_up: bool,
    no_loot: bool,
    /// The last raw weight read, to confirm a big change by a second identical read.
    weight_raw: Option<(u32, u32)>,
    fc_prev: ForecastPrev,
    /// A portrait seen in the equipment window: fingerprint, first seen, times seen in a row,
    /// the picture. Kept after the window closes until the name confirms it.
    portrait_cand: Option<(u64, f64, u32, Arc<Rgba>)>,
    /// Last time the header showed this client's character (and no other name).
    name_seen: f64,
    next_weight_csv: f64,
    hp: Option<Vital>,
    sp: Option<Vital>,
    /// Signature of the map coordinates and since when it is unchanged.
    position: Option<(u64, f64)>,
    /// The coordinates changed since the last tick: it walked (a sign of progress on the
    /// highest level, see `update_client`).
    walked: bool,
    /// HP and SP falls: a fight seen on the HUD, without any log (see `FightSigns`).
    fight: grindwatch::hunt::FightSigns,
    /// The HUD showed a fight this tick.
    fought: bool,
    stuck_since: Option<f64>,
    /// How often each EXP bar half length was measured (see `typical_bar_len`).
    bar_lens: HashMap<u32, u32>,
    map_scan: usize,
    stats: Stats,
    /// Kills of the character on this client (one per monster it hit): when each happened, how
    /// many in total, and since when they are counted.
    kill_times: VecDeque<f64>,
    /// Kills in the current measurement (since the tracker started, "Messung neu starten", the
    /// last map change or the character logged in), and all kills since the recording started
    /// (kept on disk).
    kill_session: u64,
    kill_total: u64,
    /// Seconds the kill total was counted in, and the last moment added to it.
    kill_total_secs: f64,
    kill_clock: Option<f64>,
    kills_since: Option<f64>,
    /// The character's damage per second in this measurement, from the battle log's lines about
    /// the damage it deals (see `grindwatch::dps`).
    dps: grindwatch::dps::DpsMeter,
    /// The last reads of the window the hits come from that brought new lines (at most
    /// `HIT_LOG`, oldest first), and whether its sample of the damage per second went this run
    /// (`dps_report`, `diagreport::REASON_DPS`).
    hit_log: VecDeque<HitLog>,
    dps_probed: bool,
    /// The window's bar-kill count already taken over from the kill thread.
    bar_seen: Option<u64>,
    /// Where the kill count shown comes from (see `killshare::kill_source`).
    kill_source: KillSource,
    /// Base EXP messages of the last minutes (time, base EXP): who gets the same messages shares
    /// EXP with this character.
    exp_log: VecDeque<(f64, u64)>,
    /// Base EXP lines it has besides those its battle log read (time first read, base EXP):
    /// repeats estimated from the monsters dying, and lines taken over from a partner whose battle
    /// log read them (see `killshare::missed`), so that none is taken twice.
    extra_log: VecDeque<(f64, u64)>,
    /// Since when the character is on its current map.
    map_since: f64,
    /// Last time the map name was read and accepted, and the HUD (autohunt) read from a moving
    /// picture: what a held death report is checked against.
    map_at: f64,
    hud_at: f64,
    /// The other characters it shares EXP with on this map, once that could be told.
    partners: Option<Vec<String>>,
    /// This measurement's kills from the EXP messages (the party's while it shares EXP) and from
    /// its own monster bars, with their times.
    exp_session: u64,
    exp_times: VecDeque<f64>,
    bar_session: u64,
    bar_times: VecDeque<f64>,
    /// Kills from the EXP messages since the recording started, the seconds they were counted in
    /// and the last moment added to them.
    party_total: u64,
    party_total_secs: f64,
    party_clock: Option<f64>,
    /// Share of the fight zone around the character under game windows.
    cover: f32,
    /// EXP lines already written to the kill probe log.
    probe_lines: u64,
    /// Pixels of the last header and map label that went through OCR: unchanged pixels need no
    /// new OCR (the chat windows keep theirs).
    header_fp: Option<u64>,
    /// The level the header read of `header_fp` showed for the client's own character (`None`:
    /// its level row hidden, or another name): unchanged pixels are one more reading of it
    /// (`header_unchanged`).
    fp_level: Option<u32>,
    /// Where the character window is: the small HUD line ("Lv.53 Name" over the HP and SP bars,
    /// offset from its usual place at the top left), or the big "Basic Information" window (Alt+V
    /// switches between them; both may be dragged anywhere). `win_at` is the small one's offset.
    /// Searched again when neither shows where it was, at most every `UI_SEARCH` seconds.
    win_at: (i32, i32),
    basic_at: Option<(i32, i32)>,
    /// Own casts from the SP every tick, and the kills they make that no HP bar shows.
    casts: grindwatch::castwatch::CastWatch,
    ui_search_at: f64,
    ui_full_at: f64,
    /// The pause before the next OCR of the whole picture (`find_character_window`): from
    /// `UI_SEARCH_FULL`, doubling up to `UI_SEARCH_FULL_MAX` while it finds nothing.
    ui_full_gap: f64,
    /// The last read of the big window not yet taken by the tick (HP and SP), the weight it showed
    /// last, and the reads in a row that did not find it.
    basic_read: Option<grindwatch::basicinfo::Basic>,
    basic_weight: Option<(u32, u32)>,
    /// The game's hotkey bar lies over the full window (`basicinfo::bar_over`), as of its last read.
    basic_bar_over: bool,
    basic_misses: u32,
    /// HP and SP maximum of the read before: a value of the big window counts only when its
    /// maximum shows twice in a row (a digit OCR got wrong rarely does so twice).
    basic_max: (Option<u32>, Option<u32>),
    /// EXP bars as the big window shows them (in the look without the EXP strip at the bottom).
    basic_bars: Option<Bars>,
    /// The big window shows the highest base level: no bar on its level row, no EXP any more
    /// (`basicinfo::base_bar_left_out`). Until it shows a bar again or another character comes.
    max_level: bool,
    basic_short: bool,
    /// When OCR last read the big window (`BASIC_OCR_EVERY`).
    basic_ocr_at: f64,
    /// In the classic look: since when the weight has not been readable, and whether the player
    /// was told.
    weight_hidden_since: Option<f64>,
    weight_hidden_sent: bool,
    /// When the client last showed the Basic Information window, and how often it was lost
    /// since the start (read again from scratch after reads that did not find it).
    classic_seen_at: f64,
    basic_lost: u32,
    /// The inventory in the classic look (no Zeny line, see `pots::classic_inventory`), and when
    /// it may be looked for again.
    inv_at: Option<(i32, i32)>,
    inv_search_at: f64,
    /// Since when pictures of the reads that found no name are kept (see `name_diag`), and
    /// whether one of the Basic Information window without HP or SP was kept this run.
    name_diag_from: f64,
    vitals_diag: bool,
    /// The last line of the name log for this client and when it was written (`Engine::name_log`).
    name_log: Option<(String, f64)>,
    /// The client's last lines of the name log, for a report to the market server
    /// (`namereport`), and whether it sent one this run.
    name_lines: VecDeque<String>,
    name_reported: bool,
    /// The EXP strip's (filled, visible) pixels of the base and job half at the last read, and
    /// the game process (id, start): what `windownames` keeps over a restart.
    strip_px: Option<((u32, u32), (u32, u32))>,
    process: Option<(u32, u64)>,
    map_fp: Option<u64>,
    /// The frozen picture was checked for the "connection lost" box: Some(found). Once found, the
    /// reads in a row that missed it and since when it stands (see `box_after`).
    disconnected: Option<bool>,
    box_misses: u8,
    box_since: Option<Instant>,
    /// Since when Windows counts the window as not responding, without a break, and whether
    /// that makes the client hang (see `hangs`). A still picture is none.
    hung_since: Option<Instant>,
    hangs: bool,
    frozen_alerted: bool,
    /// Why the client's picture cannot be read (fullscreen, Windows display scaling), and the
    /// verdicts from its pixels that are not yet certain.
    display: Option<Problem>,
    display_seen: display::Persist,
    /// Pieces of its picture went to the market server this run because the game draws its
    /// interface larger than 1:1 (`display_report`).
    display_reported: bool,
    /// The game's UI scaling as the pixels tell it (`uiscale`): the stretch its pictures are
    /// undone by (the grabber's), since when, a different verdict waiting for its second look,
    /// and when the pixels are looked at next.
    stretch: Option<grindwatch::uiscale::Stretch>,
    stretch_since: f64,
    stretch_seen: Option<(Option<grindwatch::uiscale::Stretch>, u32)>,
    stretch_check_at: f64,
    /// The stretch was taken over from another window of this PC (`borrowed_stretch`), its own
    /// pixels have not told it; and from when another may be taken over again.
    stretch_borrowed: bool,
    stretch_borrow_at: f64,
    /// The stretch was taken where none was while the name had been read 1:1 a moment before
    /// (`stretch_in_doubt`): until the readers read with it, a lobby picture does not count
    /// (`stretch_unproven`).
    stretch_doubt: bool,
    /// How many pictures this run told a stretch where none was while the game's own text in
    /// them read 1:1 (`lobby::drawn_one_to_one`), and when the last one did.
    stretch_refuted: (u32, f64),
    /// Last time a read of the window's name line or Basic Information window gave a name (or
    /// showed the very pixels of the last one that did): the readers work at the size the window
    /// is read at. Unlike `hud_at`, which a picture as it came from a stretched game passes too.
    read_at: f64,
    /// When the window was found, for hints about what never showed up in it.
    first_seen: f64,
    /// Out of the game (title, login, server list, character select): since when the full scans
    /// in a row showed no HUD (and no loading screen), and the screen with since when, once that
    /// lasted `lobby::START_SECS`. `lobby_kind` is what OCR last told about the screen.
    lobby_seen: Option<f64>,
    lobby: Option<(Lobby, f64)>,
    lobby_kind: Lobby,
    /// A lobby picture was seen since the HUD was last there.
    away: bool,
    /// Pictures taken for a lobby screen so far (the test run reports them).
    lobby_pictures: u32,
    /// Next OCR read of the lobby screen, the reads so far, and the pixels of the last one with
    /// how often they were read (each read takes the other text polarity).
    lobby_next_ocr: f64,
    lobby_reads: u32,
    lobby_fp: Option<(u64, u32)>,
    /// Since when OCR has called the screen the character select, and the pixels (of the OCR
    /// area) and words of that read.
    charselect_since: Option<f64>,
    charselect_text: Option<(u64, String)>,
    /// After a lobby screen, the header has to show a name again before anything counts for the
    /// character: another one may have logged in on this client.
    confirm: bool,
    /// When the HUD came back after the client was out of the game. Waits (no EXP, SP dry,
    /// standing still) count from here, never through the time outside.
    back_at: f64,
    /// The autohunt icon on the last live picture of the confirmed map (whether it hunted there
    /// when it leaves it).
    hunt_on_map: Option<AutoHunt>,
    /// The first picture taken for a lobby or loading screen while the character played, when,
    /// and what the tracker knew then (`Engine::diagnose_lobby`).
    diag_blip: Option<(f64, Rgba, Vec<String>)>,
    /// When a full scan last saw the game (also on a picture that did not change).
    diag_game_at: f64,
    /// A diagnostic picture went for the present time out of the game.
    diag_out_sent: bool,
}

/// What a full scan saw of the HUD, for the out-of-game state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    /// Some part of the HUD: in the game.
    Hud,
    /// No HUD, and neither a loading screen nor a fade: a lobby screen.
    Lobby,
    /// A loading screen or the dark fade of a map change.
    Other,
}

/// How the out-of-game state changed with a scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LobbyStep {
    None,
    Entered,
    Left,
}

/// Seconds a visible client may go without a readable name before the hint comes.
const NAME_HINT_AFTER: f64 = 30.0;
/// Full-frame scans without a map name before the minimap hint comes.
const MAP_HINT_SCANS: usize = 15;

/// What one tick brought for a character's kill count.
struct KillInput<'a> {
    /// No other character is on its map.
    solo: bool,
    /// Its battle log delivers EXP messages.
    exp_works: bool,
    /// Base EXP messages finalized in this tick: (first read, base EXP).
    exp: &'a [(f64, u64)],
    /// On the highest base level, the job EXP messages that came alone in this tick
    /// (`CharRuntime::last_job`): each is a kill's message there.
    job: u64,
    /// The kill thread's count of monster bars on its window, and how much of the fight zone
    /// windows cover.
    bar_total: Option<u64>,
    cover: f32,
    /// Kills estimated in this tick (repeats the battle log could not show, see `chatwins`).
    est: u64,
}

/// Another name read in a client's header, and its reads so far.
#[derive(Clone, Debug, PartialEq)]
struct Pending {
    name: String,
    reads: u32,
    first: f64,
    last: f64,
}

/// What a header read did to the client's name.
#[derive(Clone, Debug, PartialEq, Eq)]
enum NameStep {
    /// No name in it (unreadable, a slip, a removed name).
    Junk,
    /// The client's own character, or another name still being counted.
    Kept,
    /// The client took the name; `switched`: another character had it before.
    Took { switched: bool },
    /// A new name held: the client takes it once the name book confirms it.
    Confirm(String),
}

/// What became of a name read, in words for the name log (`Engine::name_log`).
fn step_text(step: &NameStep, c: &Client, now: f64) -> String {
    match step {
        NameStep::Junk => "kein Name".into(),
        NameStep::Took { .. } => format!("übernommen: „{}“", c.name.as_deref().unwrap_or("?")),
        NameStep::Kept => match &c.switch {
            Some(p) => format!("Lesung {} von {} über {:.0} Sekunden für „{}“", p.reads, namebook::CONFIRM_READS, now - p.first, p.name),
            None => "bleibt".into(),
        },
        NameStep::Confirm(n) => format!("„{n}“ zu bestätigen"),
    }
}

impl Client {
    fn new(id: isize) -> Self {
        Self {
            first_seen: 0.0,
            id,
            name: None,
            level: None,
            level_reads: VecDeque::new(),
            switch: None,
            next_header: 0.0,
            last_scan: -1e9,
            hud_tick: false,
            hud_misses: 0,
            scan_now: false,
            sword_at: None,
            sword_diff: 0,
            market_front_at: -1e9,
            market_store_at: -1e9,
            vending: None,
            market_held: Default::default(),
            market_drops: Vec::new(),
            restored_char: None,
            map_before: None,
            market_t: f64::NEG_INFINITY,
            held_from: None,
            market_lines: VecDeque::new(),
            market_since: None,
            market_read: 0,
            market_off: None,
            market_out: 0,
            market_reported: false,
            market_picture: None,
            chats: ChatWins::default(),
            map: None,
            map_reads: VecDeque::new(),
            map_fresh: false,
            minimap_learnt: None,
            field: None,
            doubt: None,
            map_events: VecDeque::new(),
            map_reported: false,
            loot_reported: false,
            exp_quiet: ExpQuiet::default(),
            damage_lines: DamageLines::default(),
            label_at: None,
            minimap_at: None,
            toggles_at: None,
            toggles_search_at: 0.0,
            dim_since: None,
            map_by_minimap: false,
            autohunt: None,
            loading: false,
            minimized: false,
            portrait_tried: false,
            portrait_key: String::new(),
            avatar: None,
            avatar_world: None,
            next_world: 0.0,
            pots: Default::default(),
            pot_stage: 0,
            heal_stage: 0,
            conv_stage: 0,
            arrows: Default::default(),
            arrow_stage: 0,
            inv_view: (InvView::Potions, 0.0),
            inv_sent: false,
            sp_dry_at: f64::NEG_INFINITY,
            pot_guess: false,
            weight: None,
            weight_hist: VecDeque::new(),
            weight_prev: None,
            weight_pots: false,
            loot_watch: Default::default(),
            weight_up: false,
            no_loot: false,
            weight_raw: None,
            fc_prev: ForecastPrev::default(),
            portrait_cand: None,
            name_seen: f64::MIN,
            next_weight_csv: 0.0,
            hp: None,
            sp: None,
            position: None,
            walked: false,
            fight: Default::default(),
            fought: false,
            stuck_since: None,
            bar_lens: HashMap::new(),
            map_scan: 0,
            stats: Stats::new(1),
            kill_times: VecDeque::new(),
            kill_session: 0,
            kill_total: 0,
            kill_total_secs: 0.0,
            kill_clock: None,
            kills_since: None,
            dps: Default::default(),
            hit_log: VecDeque::new(),
            dps_probed: false,
            bar_seen: None,
            kill_source: KillSource::Bars,
            exp_log: VecDeque::new(),
            extra_log: VecDeque::new(),
            map_since: 0.0,
            map_at: 0.0,
            hud_at: 0.0,
            partners: None,
            exp_session: 0,
            exp_times: VecDeque::new(),
            bar_session: 0,
            bar_times: VecDeque::new(),
            party_total: 0,
            party_total_secs: 0.0,
            party_clock: None,
            cover: 0.0,
            probe_lines: 0,
            header_fp: None,
            fp_level: None,
            win_at: (0, 0),
            basic_at: None,
            casts: Default::default(),
            ui_search_at: 0.0,
            ui_full_at: 0.0,
            ui_full_gap: UI_SEARCH_FULL,
            basic_read: None,
            basic_weight: None,
            basic_bar_over: false,
            basic_misses: 0,
            basic_max: (None, None),
            basic_bars: None,
            max_level: false,
            basic_short: false,
            basic_ocr_at: f64::NEG_INFINITY,
            weight_hidden_since: None,
            weight_hidden_sent: false,
            classic_seen_at: f64::NEG_INFINITY,
            basic_lost: 0,
            inv_at: None,
            inv_search_at: 0.0,
            name_diag_from: f64::NEG_INFINITY,
            vitals_diag: false,
            name_log: None,
            name_lines: VecDeque::new(),
            name_reported: false,
            strip_px: None,
            process: None,
            map_fp: None,
            disconnected: None,
            box_misses: 0,
            box_since: None,
            hung_since: None,
            hangs: false,
            frozen_alerted: false,
            display: None,
            display_seen: display::Persist::default(),
            display_reported: false,
            stretch: None,
            stretch_since: 0.0,
            stretch_seen: None,
            stretch_check_at: f64::NEG_INFINITY,
            stretch_borrowed: false,
            stretch_borrow_at: f64::NEG_INFINITY,
            stretch_doubt: false,
            stretch_refuted: (0, f64::NEG_INFINITY),
            read_at: f64::NEG_INFINITY,
            lobby_seen: None,
            lobby: None,
            lobby_kind: Lobby::Unknown,
            away: false,
            lobby_pictures: 0,
            lobby_next_ocr: 0.0,
            lobby_reads: 0,
            lobby_fp: None,
            charselect_since: None,
            charselect_text: None,
            confirm: false,
            back_at: f64::NEG_INFINITY,
            hunt_on_map: None,
            diag_blip: None,
            diag_game_at: f64::NEG_INFINITY,
            diag_out_sent: false,
        }
    }

    /// Why the market reading skips the window, if it does (see `Engine::market_scan`): a lobby
    /// screen, the header not confirmed after one, a loading screen. Not a name switch still
    /// open: stores need no name.
    fn market_skip(&self) -> Option<&'static str> {
        if self.lobby.is_some() {
            Some("Lobby-Bild")
        } else if self.confirm {
            Some("Name nach einem Lobby-Bild noch nicht bestätigt")
        } else if self.loading {
            Some(LOADING_OFF)
        } else {
            None
        }
    }

    /// Out of the game, or a lobby picture seen since the HUD was last there.
    fn out_of_game(&self) -> bool {
        self.lobby.is_some() || self.away
    }

    /// Its autohunt is on but does not hunt: it stands still without EXP (`stuck_since`), the
    /// server cut the connection, or its window hangs. It gets no EXP, kills nothing and loots
    /// nothing, and that time is no hunting time of its map for the map values
    /// (`grindwatch::mapshare`): on 19.10.2026 nico and Peta hung in Nordfeld Cave 2F from 01:50
    /// to 07:05, and 42 pieces of 15 minutes with 0 EXP went to the market server as hunting
    /// there (the bar standing still kept the battle log "delivering", see `exp_delivering`).
    fn hunt_halted(&self) -> bool {
        self.stuck_since.is_some() || self.disconnected == Some(true) || self.hangs
    }

    /// Whether its EXP and kills count for its map's values now: autohunt on, in the game, its
    /// own name in the header, and not halted (`hunt_halted`).
    fn hunts_for_map(&self) -> bool {
        self.autohunt == Some(AutoHunt::On) && self.switch.is_none() && !self.out_of_game() && !self.hunt_halted()
    }

    /// It stands where nobody hunts (a town, the inside of one: `mapnames::no_hunting`), by the
    /// last map confirmed. Nothing about hunting goes out from there.
    fn in_town(&self) -> bool {
        self.map.as_deref().is_some_and(grindwatch::mapnames::no_hunting)
    }

    /// Whether running out of potions, converters or arrows is worth a message: it hunts
    /// (autohunt on, or EXP within `SUPPLY_HUNT_SECS`: by hand), and not in a town. Mafioso, a
    /// merchant standing in Prontera Market Street with autohunt off, got 27 messages like "noch
    /// 126 SP-Pots, reichen etwa 59 min" from 19. to 22.10.2026, up to 11 a day (its map often
    /// unread), by the pace learnt where it once hunted.
    fn uses_supplies(&self, now: f64) -> bool {
        let by_hand = self.stats.rt.hunt.last_gain.is_some_and(|t| now - t <= SUPPLY_HUNT_SECS);
        !self.in_town() && (self.autohunt == Some(AutoHunt::On) || by_hand)
    }

    /// Takes what a full scan (or, for `Seen::Hud`, the HP/SP lines) showed. The first lobby
    /// picture already holds back everything counted for the character until its name is read
    /// again; the state shows after `lobby::START_SECS`, and ends as soon as the HUD is back.
    fn lobby_step(&mut self, now: f64, seen: Seen) -> LobbyStep {
        match seen {
            Seen::Lobby => {
                self.away = true;
                self.lobby_pictures += 1;
                let since = *self.lobby_seen.get_or_insert(now);
                if self.name.is_some() && !self.confirm {
                    self.confirm = true;
                    // A real read, not the shortcut over unchanged header pixels.
                    self.header_fp = None;
                }
                if self.lobby.is_none() && now - since >= lobby::START_SECS {
                    self.lobby = Some((self.lobby_kind, since));
                    self.enter_lobby();
                    return LobbyStep::Entered;
                }
            }
            // A loading screen or fade starts the count of lobby pictures over; a lobby state
            // already shown stays until the HUD is back (logging in loads the map first).
            Seen::Other => self.lobby_seen = None,
            Seen::Hud => {
                self.lobby_seen = None;
                if std::mem::take(&mut self.away) || self.lobby.is_some() {
                    self.lobby = None;
                    self.lobby_kind = Lobby::Unknown;
                    self.lobby_fp = None;
                    self.lobby_reads = 0;
                    self.charselect_since = None;
                    self.charselect_text = None;
                    self.back_at = now;
                    // Who is back is the first thing to know.
                    self.next_header = now;
                    return LobbyStep::Left;
                }
            }
        }
        LobbyStep::None
    }

    /// Out of the game for good: what was measured stays, but what the client showed before
    /// (HP, autohunt, position) is no longer true, and the time outside counts for nothing.
    fn enter_lobby(&mut self) {
        // Logged out (character select, login): the same character comes back where it was,
        // so its map stays for its measurements, but it has to be read again before store
        // prices take it (another character clears everything, see `forget_scene`).
        self.map_reads.clear();
        self.map_fp = None;
        self.map_fresh = false;
        self.field = None;
        self.drop_held("Lobby (ausgeloggt)");
        self.autohunt = None;
        self.hunt_on_map = None;
        self.hp = None;
        self.sp = None;
        self.position = None;
        self.walked = false;
        self.fight.forget();
        self.fought = false;
        self.sp_dry_at = f64::NEG_INFINITY;
        // Kill bars, weight and hunting time continue from fresh reads after the return.
        self.bar_seen = None;
        self.weight_prev = None;
        self.weight_raw = None;
        self.loot_watch.reset();
        self.stats.loot_clock = None;
        // "No EXP since …" starts over with the first EXP (or loot) after the return.
        self.stats.rt.hunt.forget_signs();
    }

    /// Keeps the market reading's `notes` of a scan for the report to the market server, as the
    /// market log writes them. Its clock starts with a store read: an item window alone ("kein
    /// Shop offen") or the Shop Search, whose rows go out without a map, is no store.
    fn keep_market_notes(&mut self, notes: &[String], stamp: &str, map_label: &str, now: f64) {
        if notes.iter().any(|n| n.starts_with("Verkaufsstand") || n.starts_with("Kauf-Shop")) {
            self.market_since.get_or_insert(now);
        }
        // The Shop Search notes every page several times a second: its last ones only.
        let search = |l: &String| l.contains("  Shop-Suche");
        for n in notes {
            let line = format!("{stamp}  ({map_label})  {n}");
            if search(&line) && self.market_lines.iter().filter(|l| search(l)).count() >= marketreport::SEARCH_LINES {
                if let Some(i) = self.market_lines.iter().position(search) {
                    self.market_lines.remove(i);
                }
            }
            self.market_lines.push_back(line);
        }
        while self.market_lines.len() > marketreport::MAX_LINES {
            self.market_lines.pop_front();
        }
    }

    /// The rows of `market_held` read before the tracker restarted (`restored_char`): once the
    /// window's name is read, they wait on with the others if it is the character of then (or
    /// none was known then), and go nowhere if another one logged in meanwhile. Whether they still
    /// wait for the name, and a line for the market log when they were dropped.
    fn settle_restored(&mut self) -> (bool, Option<String>) {
        let Some(was) = self.restored_char.clone() else { return (false, None) };
        match (self.name.clone().filter(|_| self.switch.is_none()), was) {
            (Some(n), Some(was)) if n != was => {
                self.restored_char = None;
                let gone = self.market_held.drop_before(0.0);
                (false, (gone > 0).then(|| format!("verworfen: {gone} Zeilen von vor dem Neustart: das Fenster zeigt jetzt {n} statt {was}")))
            }
            (Some(_), _) | (None, None) => {
                self.restored_char = None;
                (false, None)
            }
            (None, Some(_)) => (true, None),
        }
    }

    /// Whether the reads of the map name (`map_reads`) confirm `best`: two of them, or one where it
    /// is the map the window showed before the tracker restarted (`map_before`). Every update
    /// restarts the tracker, on the PC with the market server with every release, and a client
    /// whose map is told by its minimap's picture (the classic look) may need minutes for a second
    /// read: a vendor's sign over the minimap on 17.10.2026 15:16, and the 12 store rows read
    /// meanwhile waited for the map (up to 1.3.155).
    fn map_confirmed(&self, best: &str) -> bool {
        let n = self.map_reads.iter().filter(|m| m.as_str() == best).count();
        n >= 2 || (n >= 1 && self.map_before.as_deref().is_some_and(|m| same_map(m, best)))
    }

    /// Drops the rows waiting for the map (read somewhere else than where the character is now),
    /// with a line for the market log: they never reach the server, so the log says it.
    fn drop_held(&mut self, why: &str) {
        if !self.market_held.is_empty() {
            self.market_drops.push(format!("verworfen: {} Zeilen, die auf die Map gewartet haben: {}", self.market_held.len(), why));
        }
        self.market_held.clear();
        // The map of before the restart is no longer where the character is either.
        self.map_before = None;
    }

    /// A loading screen (`fresh`: the first picture of it): another map lies behind it. The rows
    /// waiting were read on the one left; rows read from now on belong to the map read next, and
    /// so do loot, farming time and kills (see `MapDoubt`).
    fn loading_seen(&mut self, now: f64, fresh: bool) {
        self.map_reads.clear();
        self.map_fresh = false;
        self.map_before = None;
        self.field = None;
        self.drop_held("Ladebildschirm");
        self.held_from = Some(now);
        if fresh {
            let before = self.map.clone().unwrap_or_else(|| "keine".into());
            self.map_event(format!("Ladebildschirm (Map davor: {before})"));
        }
        let d = self.doubt.get_or_insert_with(|| MapDoubt::new(now));
        if fresh || d.warps == 0 {
            d.warps += 1;
        }
        // The wait for the map starts again after every loading screen (a lobby screen is one
        // too: minutes at the character select are no time without a map).
        (d.since, d.last_loading, d.stale) = (now, now, false);
    }

    /// The map in doubt longer than `MAP_HOLD`: nothing waits for it any more, and the pickups
    /// that waited are handed back to go into the loot protocol without a map (once).
    fn doubt_expired(&mut self, now: f64) -> Vec<HeldPickup> {
        let gone = match self.doubt.as_mut().filter(|d| !d.stale && d.too_long(now)) {
            Some(d) => {
                d.stale = true;
                (d.loot_secs, d.kills, d.kill_secs) = (0.0, 0, 0.0);
                std::mem::take(&mut d.loot)
            }
            None => return Vec::new(),
        };
        self.map_event(format!("{MAP_HOLD:.0} s nach dem Ladebildschirm keine Map gelesen: {} Pickups ohne Map, bis zur nächsten Lesung zählt nichts für eine Map", gone.len()));
        gone
    }

    /// A line of what happened to the client's map, with the time (`map_events`).
    fn map_event(&mut self, what: String) {
        self.map_events.push_back(format!("{}  {what}", chrono::Local::now().format("%d.%m. %H:%M:%S")));
        while self.map_events.len() > MAP_EVENTS {
            self.map_events.pop_front();
        }
    }

    /// The map to show and to name in messages: `map`, unless it has been in doubt longer than
    /// `MAP_HOLD` (a loading screen, and no map read since).
    fn map_shown(&self, now: f64) -> Option<&String> {
        self.map.as_ref().filter(|_| !self.doubt.as_ref().is_some_and(|d| d.too_long(now)))
    }

    /// The map that records per map take now: `map` while it is not in doubt.
    fn map_sure(&self) -> Option<&String> {
        self.map.as_ref().filter(|_| self.doubt.is_none())
    }

    /// Another map than the current one is confirmed: rows waiting for it since the loading
    /// screen or since its first read go out with it, only older ones are dropped. On 16.10.2026
    /// 22:27 a player warped to the market, read three stores in the 5 s before its name was
    /// confirmed, and all 8 rows were dropped "for another map": the market itself.
    fn other_map_confirmed(&mut self) {
        let gone = match self.held_from {
            Some(from) => self.market_held.drop_before(from),
            None => std::mem::replace(&mut self.market_held, Default::default()).len(),
        };
        if gone > 0 {
            self.market_drops.push(format!("verworfen: {gone} Zeilen, die auf die Map gewartet haben, gelesen vor dem Wechsel auf eine andere Map"));
        }
    }

    /// Another character took over the client: nothing the client showed of the one before
    /// (map, autohunt, position, weight trend, kill bars) carries over, so no map change between
    /// the two counts as a death and no weight of one is logged for the other.
    fn forget_scene(&mut self) {
        self.map = None;
        self.map_reads.clear();
        self.map_fresh = false;
        self.field = None;
        // What the one before got while its map was in doubt is gone with its map.
        self.doubt = None;
        self.drop_held("ein anderer Char im Fenster");
        self.map_fp = None;
        self.map_scan = 0;
        self.autohunt = None;
        self.hunt_on_map = None;
        self.position = None;
        self.walked = false;
        self.hp = None;
        self.sp = None;
        self.weight_hist.clear();
        self.weight_prev = None;
        self.weight_raw = None;
        self.loot_watch.reset();
        self.bar_seen = None;
    }

    /// A weight read (`cur` of `max`; `before`, the read before it): the live trend for
    /// "inventory full in", the storage base and the per-map log. In pots mode (`potter`) they
    /// follow the weight without the autopot's potions (`load`; `None` while their weight is not
    /// known): drinking them empties no inventory, and potions taken out of storage while the
    /// autohunt runs are no loot. Returns what was learnt for the map (seconds, gain) and
    /// whether the storage base was set.
    #[allow(clippy::too_many_arguments)]
    fn track_weight(&mut self, now: f64, cur: u32, max: u32, before: Option<u32>, potter: bool, load: Option<f64>, log: &mut WeightLog) -> (Option<(f64, f64)>, bool) {
        let track = if potter { load.map(|l| (cur as f64 - l).max(0.0).round() as u32) } else { Some(cur) };
        // Pots mode switched on or off: both continue from fresh reads.
        if self.weight_pots != potter {
            self.weight_pots = potter;
            self.weight_hist.clear();
            self.weight_prev = None;
        }
        let step = |from: Option<u32>, to: Option<u32>, down: f64, up: f64| match (from, to) {
            (Some(a), Some(b)) => (b as f64) < a as f64 - max as f64 * down || b as f64 > a as f64 + max as f64 * up,
            _ => false,
        };
        let dropped = step(before, Some(cur), weightlog::BIG_DROP, f64::INFINITY);
        // Storage, selling, buying, taken out of storage: no pickups, the live trend starts over.
        if step(before, Some(cur), weightlog::BIG_DROP, weightlog::BIG_JUMP) || step(self.weight_prev.as_ref().map(|p| p.1), track, weightlog::BIG_DROP, weightlog::BIG_JUMP) {
            self.weight_hist.clear();
        }
        // What stays after a storage run: where the inventory starts filling again.
        let mut based = false;
        if let (true, Some(n), true, Some(base)) = (dropped, &self.name, self.switch.is_none(), track) {
            log.bases.insert(n.clone(), base);
            based = true;
        }
        // The live trend only covers autohunt time: standing around says nothing about how
        // fast the inventory fills while hunting.
        if self.autohunt != Some(AutoHunt::On) || track.is_none() {
            self.weight_hist.clear();
        }
        if let Some(w) = track {
            self.weight_hist.push_back((now, w));
        }
        while self.weight_hist.front().map_or(false, |w| w.0 < now - WEIGHT_WINDOW) {
            self.weight_hist.pop_front();
        }
        // Learn the gain per character and map, only while autohunt runs.
        let mut learnt = None;
        // Not while the map is in doubt (after a loading screen): the gain may be another map's.
        if let (Some(name), Some(map), Some((t, from, prev_map)), Some(to)) = (&self.name, self.map_sure(), &self.weight_prev, track) {
            // A character that loots nothing says nothing about what the map brings.
            if self.autohunt == Some(AutoHunt::On) && prev_map.as_ref() == Some(map) && self.switch.is_none() && !self.no_loot {
                let added = if potter { log.add_loot(name, map, now - t, *from, to, max) } else { log.add(name, map, now - t, *from, to, max) };
                if added {
                    learnt = Some((now - t, to as f64 - *from as f64));
                }
            }
        }
        self.weight_prev = track.map(|w| (now, w, self.map_sure().cloned()));
        (learnt, based)
    }

    /// Takes a pixel-checked header read. The name book says what it stands for: a confirmed
    /// name (also when the read is an OCR variant of one), a name to be confirmed, or nothing.
    /// A new name is confirmed in the book once it held (see `observe_name`), never by one read.
    /// `exact`: the read comes from the pixels alone (`names::read_header_exact`,
    /// `basicinfo::pixel_name`), not from OCR (see `NameBook::classify_as`). `level` `None`: the
    /// name was to be seen but not the level (the hotkey bar over the character window's level
    /// row). An exact read of a confirmed name marks it in the book: a look-alike read exactly
    /// is another character from then on.
    fn header_read(&mut self, level: Option<u32>, raw: &str, exact: bool, book: &mut NameBook, now: f64) -> NameStep {
        self.fp_level = None;
        let (name, known) = match book.classify_as(raw, exact) {
            namebook::Read::Known(n) => {
                if exact && n == raw {
                    book.saw_exact(&n);
                }
                (n, true)
            }
            namebook::Read::New(n) => (n, false),
            namebook::Read::Junk => return NameStep::Junk,
        };
        match self.observe_name(level, name, known, now) {
            NameStep::Confirm(n) if book.confirm_as(&n, exact) => NameStep::Took { switched: self.take(level, n) },
            NameStep::Confirm(_) => {
                self.switch = None;
                NameStep::Kept
            }
            step => step,
        }
    }

    /// Takes a header reading of a confirmed name (`known`) or of a new one. The client's own
    /// name keeps it; another name has to hold first: a confirmed one at once on a client without
    /// a character or back from a lobby screen, else for `SWITCH_READS` reads in a row; a new
    /// one for `CONFIRM_READS` identical reads over `CONFIRM_SECS` seconds at least.
    fn observe_name(&mut self, level: Option<u32>, name: String, known: bool, now: f64) -> NameStep {
        if self.name.as_deref() == Some(name.as_str()) {
            self.switch = None;
            self.confirm = false;
            self.fp_level = level;
            if let Some(level) = level {
                self.observe_level(level);
            }
            return NameStep::Kept;
        }
        let p = match self.switch.take() {
            Some(p) if p.name == name && now - p.last <= PENDING_STALE => Pending { reads: p.reads + 1, last: now, ..p },
            _ => Pending { name: name.clone(), reads: 1, first: now, last: now },
        };
        let held = if known {
            p.reads >= if self.name.is_none() || self.confirm { 1 } else { SWITCH_READS }
        } else {
            p.reads >= namebook::CONFIRM_READS && now - p.first >= namebook::CONFIRM_SECS
        };
        if !held {
            self.switch = Some(p);
            return NameStep::Kept;
        }
        if !known {
            self.switch = Some(p);
            return NameStep::Confirm(name);
        }
        NameStep::Took { switched: self.take(level, name) }
    }

    /// The client shows `name` from now on (at `level`, `None` while it is not to be seen);
    /// returns whether another character had it before.
    fn take(&mut self, level: Option<u32>, name: String) -> bool {
        let switched = self.name.is_some();
        if switched {
            self.forget_scene();
        }
        self.adopt(level, name);
        switched
    }

    /// The player removed the client's name: nothing is kept for it any more, the header is
    /// read anew.
    fn forget_name(&mut self) {
        self.forget_scene();
        self.name = None;
        self.level = None;
        self.level_reads.clear();
        self.switch = None;
        self.confirm = false;
        self.header_fp = None;
        self.next_header = 0.0;
    }

    /// Takes a level reading: the level changes once three of the last seven readings agree on
    /// another value (a level-up, or the first readings were wrong).
    fn observe_level(&mut self, level: u32) {
        self.level_reads.push_back(level);
        while self.level_reads.len() > LEVEL_READS {
            self.level_reads.pop_front();
        }
        let mut counts: HashMap<u32, usize> = HashMap::new();
        for l in &self.level_reads {
            *counts.entry(*l).or_default() += 1;
        }
        // `max_by_key` keeps the last of equal maxima, so ties go to the most recent reading.
        let best = self.level_reads.iter().max_by_key(|l| counts[l]).copied();
        if let Some(b) = best.filter(|b| counts[b] >= LEVEL_AGREE) {
            self.level = Some(b);
        }
    }

    /// Whether the header shows the same pixels as at its last good read (`header_fp`) of the
    /// client's own character: then it needs no new read, and it counts as one more reading of
    /// the level that read showed. The level shown changes only once readings agree
    /// (`observe_level`), and after a level-up the line of a character at full HP and SP changes
    /// once and then stands still: without this the old level held until something else moved
    /// there, and it overruled the bar's own level-up (one install's characters on 22./23.10.2026
    /// 30 and 55 minutes and 2 h 20 one level too low: "Level-Up in", the bar's EXP and the EXP
    /// table measurement all went by the level below).
    fn header_unchanged(&mut self, fp: u64, now: f64) -> bool {
        if self.name.is_none() || self.switch.is_some() || self.confirm || self.header_fp != Some(fp) {
            return false;
        }
        self.name_seen = now;
        self.read_at = now;
        if let Some(l) = self.fp_level {
            self.observe_level(l);
        }
        true
    }

    /// A new measurement ("Messung neu starten" or another map): the kill score and its clock
    /// start at 0, the total stays. The damage per second starts over too.
    fn restart_kills(&mut self) {
        self.kill_times.clear();
        self.kill_session = 0;
        self.kills_since = None;
        self.exp_times.clear();
        self.exp_session = 0;
        self.bar_times.clear();
        self.bar_session = 0;
        self.dps.reset();
    }

    /// The kill totals since the recording started (own and party kills with their counting
    /// time) start at 0: another character took over the client, or the player deleted all data.
    fn reset_kill_totals(&mut self) {
        self.kill_total = 0;
        self.kill_total_secs = 0.0;
        self.kill_clock = None;
        self.party_total = 0;
        self.party_total_secs = 0.0;
        self.party_clock = None;
    }

    /// Another map: who shares EXP is checked anew.
    fn new_map(&mut self, now: f64) {
        self.map_since = now;
        self.exp_log.clear();
        self.extra_log.clear();
        self.partners = None;
    }

    /// Notes base EXP lines it has besides its battle log's reads: estimated ones, and those taken
    /// over from a partner (see `extra_log`).
    fn note_extra(&mut self, now: f64, lines: &[(f64, u64)]) {
        self.extra_log.extend(lines.iter().copied());
        while self.extra_log.front().map_or(false, |m| m.0 < now - killshare::KEEP_SECS) {
            self.extra_log.pop_front();
        }
    }

    /// Takes this tick's kills. Sharing EXP with nobody here (alone on the map, or no other
    /// character gets the same EXP messages): its EXP messages, exact, one-hit kills included.
    /// Otherwise the monster HP bars only this character sees; or, while it shares EXP and its
    /// own bars stay far below its party's kills (it supports, or windows hide its fights), its
    /// EXP messages as the kills of its party.
    fn count_kills(&mut self, now: f64, k: KillInput) {
        let bar_new = match (k.bar_total, self.bar_seen) {
            (Some(t), Some(seen)) => t.saturating_sub(seen),
            _ => 0,
        };
        if k.bar_total.is_some() {
            self.bar_seen = k.bar_total;
        }
        // Its EXP messages: the base EXP lines, and on the highest base level the job EXP lines
        // alone (the game prints no base EXP there). Only the base lines tell who shares EXP
        // (`exp_log`): a character there that may share counts from the bars.
        let exp_new = k.exp.len() as u64 + k.job;
        self.cover = k.cover;
        self.exp_log.extend(k.exp.iter().copied());
        while self.exp_log.front().map_or(false, |m| m.0 < now - killshare::KEEP_SECS) {
            self.exp_log.pop_front();
        }
        let keep = |times: &mut VecDeque<f64>, new: u64| {
            times.extend(std::iter::repeat(now).take(new as usize));
            while times.front().map_or(false, |t| *t < now - RATE_WINDOW - 60.0) {
                times.pop_front();
            }
        };
        self.bar_session += bar_new;
        keep(&mut self.bar_times, bar_new);
        self.exp_session += exp_new;
        keep(&mut self.exp_times, exp_new);
        let recent = |times: &VecDeque<f64>| times.iter().filter(|t| **t >= now - killshare::WINDOW).count() as u64;
        let situation = KillSituation {
            exp_works: k.exp_works,
            // On the highest base level its log holds no base EXP to compare: with others on its
            // map, whether it shares stays unknown (the bars count).
            sharing: if k.solo {
                Some(0)
            } else if self.max_level {
                None
            } else {
                self.partners.as_ref().map(Vec::len)
            },
            covered: k.cover >= COVERED,
            bars_recent: recent(&self.bar_times),
            exp_recent: recent(&self.exp_times),
        };
        self.kill_source = killshare::kill_source(&situation, self.kill_source);
        if k.exp_works || k.bar_total.is_some() {
            self.kills_since.get_or_insert(now);
        }
        // The character's own kills: its EXP messages only while it shares them with nobody.
        let new = if self.kill_source == KillSource::OwnExp { exp_new + k.est } else { bar_new };
        // Counting time behind the totals: while kills are counted (short gaps only).
        let tick = |clock: &mut Option<f64>, secs: &mut f64, on: bool| {
            if let (Some(t), true) = (*clock, on) {
                let dt = now - t;
                if dt > 0.0 && dt <= 10.0 {
                    *secs += dt;
                }
            }
            *clock = on.then_some(now);
        };
        tick(&mut self.kill_clock, &mut self.kill_total_secs, self.kills_since.is_some());
        tick(&mut self.party_clock, &mut self.party_total_secs, k.exp_works);
        self.kill_session += new;
        self.kill_total += new;
        self.party_total += exp_new;
        keep(&mut self.kill_times, new);
        // Monsters dying around it, for whether it loots: its own bars or the EXP messages.
        self.loot_watch.kills(now, bar_new.max(exp_new));
    }

    /// Whether enough readings agree on the level shown.
    fn level_confirmed(&self) -> bool {
        self.level.map_or(false, |l| self.level_reads.iter().filter(|r| **r == l).count() >= LEVEL_AGREE)
    }

    fn adopt(&mut self, level: Option<u32>, name: String) {
        self.confirm = false;
        self.name = Some(name);
        self.level = level;
        self.fp_level = level;
        self.level_reads.clear();
        self.level_reads.extend(level);
        self.switch = None;
        self.portrait_tried = false;
        self.avatar = None;
        self.avatar_world = None;
        self.next_world = 0.0;
        self.pots = Default::default();
        self.pot_stage = 0;
        self.heal_stage = 0;
        self.conv_stage = 0;
        self.arrows = Default::default();
        self.arrow_stage = 0;
        self.inv_sent = false;
        self.sp_dry_at = f64::NEG_INFINITY;
        self.pot_guess = false;
        self.portrait_cand = None;
        self.weight = None;
        // Another character: what the last one picked up says nothing about it.
        self.loot_watch = Default::default();
        self.no_loot = false;
        self.stuck_since = None;
        // Without a level the EXP table waits for one (`Engine::read_basic` gives it the one the
        // character's level run holds).
        self.stats = Stats::new(level.unwrap_or(0));
        // The bars and the highest level were the character's before.
        self.max_level = false;
        self.basic_bars = None;
        self.restart_kills();
        self.reset_kill_totals();
        self.exp_log.clear();
        self.extra_log.clear();
        self.partners = None;
        self.kill_source = KillSource::Bars;
    }
}

/// For characters on one map, whose partners (sharing EXP) are known: the base EXP lines each
/// takes over from its partners' battle logs because its own one missed them (see
/// `killshare::missed`), with the partner's name. Only for a character whose battle log is read
/// (`readable`); each line once, also when several partners read it.
fn partner_lines(cs: &[&Client], partners: &[Option<&Vec<String>>], readable: &[bool], now: f64) -> Vec<Vec<(f64, u64, String)>> {
    let mut taken: Vec<Vec<(f64, u64, String)>> = vec![Vec::new(); cs.len()];
    let logs: Vec<Vec<(f64, u64)>> = cs.iter().map(|c| c.exp_log.iter().copied().collect()).collect();
    for i in (0..cs.len()).filter(|&i| readable[i]) {
        let Some(partners) = partners[i] else { continue };
        let mut have: Vec<(f64, u64)> = logs[i].iter().chain(cs[i].extra_log.iter()).copied().collect();
        for j in (0..cs.len()).filter(|&j| j != i && cs[j].name.as_ref().is_some_and(|n| partners.contains(n))) {
            let got = killshare::missed(&have, &logs[j], cs[i].map_since.max(cs[j].map_since), now);
            have.extend(&got);
            taken[i].extend(got.into_iter().map(|m| (m.0, m.1, cs[j].name.clone().unwrap_or_default())));
        }
    }
    taken
}

/// For characters on one map, whose partners (sharing EXP) are known: the bars of each one's party
/// against their lines, pooled (see `grindwatch::expratio::pool`), for a character whose battle
/// log is read (`readable`) and that shares EXP with at least one other whose battle log is read
/// too and whose bar was measured. Only those: a battle log not read gets no partner lines, so its
/// lines miss more than the party's. And only where the character's own share agrees with the
/// pool (`expratio::agrees`): one whose bar shows clearly more misses lines the partners did not
/// make up for, and its own share sizes them.
fn pooled_shares(cs: &[&Client], partners: &[Option<&Vec<String>>], readable: &[bool], tolerance_pct: f64) -> Vec<Option<Share>> {
    (0..cs.len())
        .map(|i| {
            let partners = partners[i].filter(|_| readable[i])?;
            let party: Vec<Share> = (0..cs.len())
                .filter(|&j| j == i || (readable[j] && cs[j].name.as_ref().is_some_and(|n| partners.contains(n))))
                .filter_map(|j| cs[j].stats.own_share)
                .collect();
            let pooled = (party.len() >= 2).then(|| grindwatch::expratio::pool(&party)).flatten()?;
            let own = cs[i].stats.own_share;
            own.is_none_or(|o| grindwatch::expratio::agrees(&o, &pooled, tolerance_pct)).then_some(pooled)
        })
        .collect()
}

/// What Windows itself reports about the game window: DPI stretching, exclusive fullscreen, the
/// DPI the game is told.
fn window_state(id: isize) -> Option<display::WindowState> {
    #[cfg(windows)]
    {
        grindwatch::win::capture::display_state(id)
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        None
    }
}

/// Job EXP per hour in percent of the job level. While the battle log delivers EXP lines, the
/// Job bar's total over the session's active time (the lines tell when the character hunts, so
/// its pauses are real); else from the Job bar's pixel steps in real time, like the Base rate.
/// A character whose only sign of hunting is a bar that moves every few minutes is auto-paused
/// for most of them: its active seconds are a fraction of the hunting time, and the total over
/// them many times too high.
fn job_rate(st: &Stats, ptable: &ExpTable, lines_live: bool, enough: bool, now: f64) -> Option<f64> {
    if lines_live {
        (enough && st.job.settled.is_some()).then(|| st.job.gained / st.rt.session.active_secs * 3600.0)
    } else {
        st.job_steps.rate(need(ptable, st.job_level)? as f64, now)
    }
}

/// "Job-Level-Up in": the part of the Job bar still empty over the Job progress per hour
/// (`pct_per_h`, per cent of a job level, as "Job pro Stunde" shows it), in seconds. The bar
/// shows its fill to a whole pixel (`filled` of `len`), and whether the game rounds the part of a
/// pixel up or down is not known (as for the Base bar, see `Stats::level_eta`), so the level may
/// come one pixel's time earlier or later: (time, earliest, latest). Nothing while the bar does
/// not move, and nothing for a full bar: the highest job level, where the game gives no Job EXP.
fn job_eta(filled: u32, len: u32, pct_per_h: f64) -> Option<(f64, f64, f64)> {
    if !(pct_per_h > 0.0 && pct_per_h.is_finite()) || filled >= len {
        return None;
    }
    let secs = |px: u32| px as f64 / len as f64 * 100.0 / pct_per_h * 3600.0;
    let left = len - filled;
    Some((secs(left), secs(left - 1), secs(left + 1)))
}

/// Readings a bar length needs to count as a frame column seen, not a one-off.
const MIN_FRAME_READS: u32 = 3;
/// How many pixels past the frame column stray map pixels extend a reading at most.
const STRAY_PX: u32 = 10;

/// The true bar length is the longest one seen regularly: covered frames measure less, stray map
/// pixels after a frame occasionally a few pixels more. A cover's edge (the chat window's border
/// imitates a frame column) is read on nearly every tick while the true frame shows only when
/// nothing covers it, so a few readings of a much longer length outweigh any number of a shorter
/// one; within the few pixels strays reach, the length read most often wins. (A shorter length
/// taken for the true one scales every bar gain up by the ratio and reads a fill that runs under
/// the cover as full.)
fn typical_bar_len(counts: &HashMap<u32, u32>) -> Option<u32> {
    // Neighbouring lengths (±1) are the same measurement.
    let support = |l: u32| (l.saturating_sub(1)..=l + 1).filter_map(|k| counts.get(&k)).sum::<u32>();
    let regular = || counts.keys().copied().filter(|&l| support(l) >= MIN_FRAME_READS);
    let longest = regular().max()?;
    let best = regular().filter(|&l| l + STRAY_PX >= longest).max_by_key(|&l| (support(l), std::cmp::Reverse(l)))?;
    (best.saturating_sub(1)..=best + 1).filter(|k| counts.contains_key(k)).max_by_key(|k| counts[k])
}

/// Whether a death guessed from a map change turned out to be none, from what the client showed
/// after it (`at`) and after a relog since: hunting again, or back on the map it was on (a
/// relog shows the same signs as a death for a moment: another or no map name, autohunt off).
/// `None` while the map was not read since. HP 0 is never held (it is seen, not guessed), other
/// incidents are never undone here.
fn death_undone(inc: &Incident, c: &Client, at: f64) -> Option<bool> {
    let from = match inc {
        Incident::Respawn { from, .. } | Incident::Town { from, full: None, .. } => from.as_str(),
        _ => return Some(false),
    };
    let after = at.max(c.back_at);
    if c.hud_at > after && c.autohunt == Some(AutoHunt::On) {
        return Some(true);
    }
    if c.map_at <= after {
        return None;
    }
    Some(c.map.as_deref().is_some_and(|m| same_map(m, from)))
}

/// The rows a market reading hands on (`Outcome::rows`) as observations for the market thread:
/// the store's kind, title, merchant and place, the map as known (none: they wait for it), the
/// character that read them, and whether each went out with its item window read.
fn store_observations(out: &mut grindwatch::market_ocr::Outcome, map: &Option<String>, reader: &Option<String>, notes: &mut Vec<String>) -> Vec<grindwatch::market::Observation> {
    let Some(kind) = out.kind.filter(|_| !out.rows.is_empty()) else { return Vec::new() };
    let at = chrono::Utc::now().timestamp();
    let server = grindwatch::market::region();
    // The player's own store (its setup window): its merchant is the character whose window read
    // it, by name, as other players' trackers read it over his store. Without a sure name (none
    // read yet, or a switch pending) the rows go nowhere: a store without its merchant is none.
    let merchant = if out.own { reader.clone() } else { out.merchant.clone() };
    if out.own && merchant.is_none() {
        notes.push(format!("verworfen: {} Zeilen des eigenen Ladens, Name des Chars nicht sicher gelesen", out.rows.len()));
        out.rows.clear();
        return Vec::new();
    }
    let (shop, pos) = (out.shop.clone(), out.pos);
    let checked = std::mem::take(&mut out.checked);
    std::mem::take(&mut out.rows)
        .into_iter()
        .map(|r| grindwatch::market::Observation {
            checked: checked.iter().any(|(i, p)| *i == r.item && *p == r.price),
            item: r.item,
            price: r.price,
            amount: r.amount,
            kind,
            map: map.clone(),
            server: server.clone(),
            shop: shop.clone(),
            merchant: merchant.clone(),
            affixes: r.affixes,
            cards: r.cards,
            source: String::new(),
            enchants: r.enchants,
            slots: r.slots,
            pos,
            seen_at: at,
            reader: reader.clone(),
        })
        .collect()
}

/// Whether two map names read by OCR are the same map ("Northern Cave Lu" and "Northern Cave
/// Lut" are one map read slightly differently).
fn same_map(a: &str, b: &str) -> bool {
    grindwatch::mapnames::same_map(a, b)
}

/// What the minimap told of the field on a visit to a name several fields share.
#[derive(Clone, Debug, Default, PartialEq)]
struct FieldSeen {
    /// The name in the box ("Prontera Field").
    name: String,
    /// The field taken, shown by the minimap twice in a row ("prt_fild08").
    code: Option<String>,
    /// A field the minimap showed once: taken when it shows it again (right after a warp it may
    /// still show the map left, and one picture may fit badly).
    maybe: Option<String>,
    /// Scans whose minimap told no field.
    open: u32,
}

/// Scans with a name several fields share ("Prontera Field") whose minimap did not tell which
/// field before the name alone counts: covered, zoomed or not drawn, it may stay silent all visit.
const FIELD_WAIT: u32 = 3;

/// How long loot, farming time and kills after a loading screen wait for the map behind it
/// (`MapDoubt`). The author's clients confirm it within a scan or two (with nine clients each
/// is looked at every 7 s or so, a field of a shared name a few scans more). Longer, the name
/// box is not read there: on 16.10.2026 a player's client (1920 x 1113) kept the town it had
/// left for three hours, and its Mantis loot went to "Al De Baran, the Border City". What waited
/// longer counts for no map; well below the 90 s the per-map logs take in one step.
const MAP_HOLD: f64 = 60.0;

/// A pickup that waits for the map: when (and the clock, for the loot protocol), what, how
/// many, its NPC value.
#[derive(Clone, Debug, PartialEq)]
struct HeldPickup {
    at: f64,
    wall: chrono::DateTime<chrono::Local>,
    item: String,
    amount: u32,
    zeny: Option<u64>,
}

/// What a character got while its map was in doubt (since a loading screen, or a read of another
/// map, until a map is confirmed), for the map then confirmed. The user's rule: the exact map,
/// else none, never a wrong one.
#[derive(Clone, Debug, Default, PartialEq)]
struct MapDoubt {
    /// The last loading screen, else the first read of another map.
    since: f64,
    /// The last loading screen in it, and how many there were: after a second one the map
    /// between them was never read (a warp on), only what came after the last is on the map
    /// confirmed.
    last_loading: f64,
    warps: u32,
    loot: Vec<HeldPickup>,
    /// Farming time and the kills with their counting time.
    loot_secs: f64,
    kills: u64,
    kill_secs: f64,
    /// Older than `MAP_HOLD`: what was held went to no map, and nothing more is held.
    stale: bool,
}

impl MapDoubt {
    fn new(now: f64) -> Self {
        Self { since: now, last_loading: f64::NEG_INFINITY, ..Default::default() }
    }

    /// Whether it lasted longer than `MAP_HOLD` (also when no tick marked it so yet).
    fn too_long(&self, now: f64) -> bool {
        self.stale || now - self.since > MAP_HOLD
    }
}

/// Where the held things of a `MapDoubt` go once `map` is confirmed (`was`: the map before).
#[derive(Debug, Default, PartialEq)]
struct Settled {
    /// Pickups on `map`, and those whose map is not known.
    to_map: Vec<HeldPickup>,
    no_map: Vec<HeldPickup>,
    loot_secs: f64,
    kills: u64,
    kill_secs: f64,
    /// The EXP and kills since the last map value mark (taken before the doubt) are on `map`.
    exp_too: bool,
}

/// Whether the newest map read of `c` ends its `MapDoubt`: it shows the map now taken, and that
/// map was confirmed with it (`confirmed`: two reads) or is the map the character was on, read
/// in the box (one read is enough: a teleport, the same map after the loading screen). Not the
/// minimap's picture alone, which right after a warp may still show the map left.
fn doubt_settles(c: &Client, confirmed: bool, from_minimap: bool) -> bool {
    let shows = c.map.as_ref().zip(c.map_reads.back()).is_some_and(|(cur, r)| same_map(r, cur) || grindwatch::mapnames::canonical(r).is_some_and(|f| same_map(&f, cur)));
    c.doubt.is_some() && shows && (confirmed || !from_minimap)
}

/// Everything held goes to `map` when it came through one loading screen at most (a warp, the
/// map behind it confirmed) or `map` is the one left (a teleport). After two loading screens and
/// another map only the pickups after the last one are known to be on it; the rest of the loot
/// counts without a map, the time, kills and EXP not at all. A stale doubt holds nothing more:
/// what came after it counts for no map either.
fn settle_doubt(d: MapDoubt, was: Option<&str>, map: &str) -> Settled {
    if d.stale {
        return Settled { no_map: d.loot, ..Default::default() };
    }
    if d.warps <= 1 || was.is_some_and(|w| same_map(w, map)) {
        return Settled { to_map: d.loot, loot_secs: d.loot_secs, kills: d.kills, kill_secs: d.kill_secs, exp_too: true, ..Default::default() };
    }
    let (to_map, no_map) = d.loot.into_iter().partition(|p| p.at >= d.last_loading);
    Settled { to_map, no_map, ..Default::default() }
}

/// Lines kept of what happened to a client's map (`Client::map_events`).
const MAP_EVENTS: usize = 40;

/// What the tracker knows of client `c` (window `slot` of `clients`) for a diagnostic picture
/// (`diagreport`): character, map, autohunt, the out-of-game state, the places it remembers of
/// the HUD, the display and its last map events.
fn diag_state(c: &Client, slot: usize, clients: usize, screen_read: bool, now: f64) -> Vec<String> {
    let yes = |b: bool| if b { "ja" } else { "nein" };
    let ago = |t: f64| format!("vor {:.0} s", (now - t).max(0.0));
    let mut lines = vec![
        format!("Client {slot} von {clients}, Char: {}, Lv. {}", c.name.as_deref().unwrap_or("kein Name"), c.level.map_or("?".to_string(), |l| l.to_string())),
        format!("Map: {} ({})", c.map.as_deref().unwrap_or("keine"), if c.map_by_minimap { "aus dem Bild der Minimap" } else { "aus dem Namensfeld" }),
        format!("Autohunt: {}", match c.autohunt {
            Some(AutoHunt::On) => "an",
            Some(AutoHunt::Off) => "aus",
            None => "nicht gesehen",
        }),
        format!(
            "Außerhalb des Spiels: {}, Name nach einem Lobby-Bild unbestätigt: {}, Ladebild: {}",
            c.lobby.map_or("nein".to_string(), |(k, t)| format!("{} seit {}", k.label(), ago(t))),
            yes(c.confirm),
            yes(c.loading)
        ),
        format!("HUD zuletzt gesehen: {}", ago(c.hud_at)),
        format!(
            "UI-Skalierung des Spiels: {} seit {}",
            c.stretch.map_or("100 % (keine erkannt)".to_string(), |s| format!(
                "{} % (es zeichnet {} x {}){}",
                s.percent(),
                s.inner.0,
                s.inner.1,
                if c.stretch_borrowed { ", von einem anderen Client übernommen" } else { "" }
            )),
            ago(c.stretch_since)
        ) + &match c.stretch_refuted {
            (0, _) => String::new(),
            (n, at) => format!("; {n} Bilder sagten eine, die Schrift des Spiels las sich darin aber 1:1 (zuletzt {})", ago(at)),
        },
        format!(
            "Gemerkte Stellen: Map-Kasten {:?}, Minimap {:?}, Autohunt-Knöpfe {:?}, Basic Information {:?}",
            c.label_at.map(|(_, r)| r),
            c.minimap_at.map(|(_, p)| p),
            c.toggles_at.map(|(_, p)| p),
            c.basic_at
        ),
        format!("Anzeige: {}, vom Bildschirm gelesen: {}", c.display.map_or("in Ordnung".to_string(), |p| p.summary_de()), yes(screen_read)),
    ];
    lines.extend(c.map_events.iter().rev().take(8).rev().map(|e| format!("Map-Ereignis: {e}")));
    lines
}

/// Hands a diagnostic report of window `slot` to the queue (`diagreport::queue`): the sheet
/// `lines`, then what each reader sees in `frame` (`lobby::explain`), and the picture, unless the
/// window is read from the screen (it could show another program). Made by the side work
/// (`throttle::later`), below the client in front, one after the other: the readers and the PNG
/// of a whole picture take a while.
fn diag_queue(slot: usize, screen_read: bool, reason: &'static str, frame: Rgba, mut lines: Vec<String>) {
    // The player switched the diagnostic reports off.
    if !grindwatch::market::diagnostics() {
        return;
    }
    if screen_read {
        lines.push(SCREEN_NO_PICTURE.to_string());
    }
    let dir = data_dir();
    grindwatch::throttle::later(move || {
        lines.push(String::new());
        lines.push("Was die Leser in diesem Bild sehen:".to_string());
        lines.extend(lobby::explain(&frame));
        // Without the alpha channel, which a game picture never uses: 15 % smaller, same pixels.
        let png = if screen_read { None } else { grindwatch::imageops::png_bytes_opaque(frame.w, frame.h, &frame.data).ok() };
        let r = grindwatch::diagreport::DiagReport::new(reason, slot as u32, (frame.w, frame.h), &lines);
        let _ = grindwatch::diagreport::queue(&dir, r, png.as_deref(), chrono::Local::now());
    });
}

/// Whether client `c` reports its map now (`map_report`): in the game with its name read, a map
/// known from before the loading screen, and no map read for `marketreport::MAP_AFTER_SECS`
/// since; once per client and run.
fn map_report_due(c: &Client, now: f64) -> bool {
    !c.map_reported
        && c.name.is_some()
        && c.map.is_some()
        && !c.confirm
        && !c.loading
        && !c.out_of_game()
        && c.doubt.as_ref().is_some_and(|d| now - d.since >= marketreport::MAP_AFTER_SECS)
}

/// What client `c` (window `slot` of `clients`) tells the market server when it read no map for
/// minutes after a loading screen (`marketreport::REASON_MAP`): the map it knew, what each map
/// reader makes of this picture `frame` (the box found by its dark fill at `found`, the place
/// remembered, the usual place, under the minimap found at `minimap`), where the box's yellow
/// text is drawn at all, the coordinates, its last map events, and the top right corner of the
/// picture: no picture of a window read from the screen (`from_screen`), which could show
/// another program in front of the game. On 16.10.2026 a player's tracker kept a town for three
/// hours, and nothing told why.
#[allow(clippy::too_many_arguments)]
fn map_report(c: &Client, slot: usize, clients: usize, frame: &Rgba, found: Option<(i32, i32, u32, u32)>, minimap: Option<(u32, u32)>, from_screen: bool, now: f64) -> marketreport::MarketReport {
    let text = |t: Option<String>| t.map_or("nichts lesbar".to_string(), |t| format!("„{t}“"));
    let place = |r: (i32, i32, u32, u32)| format!("x {} y {} ({} x {}), Text {}", r.0, r.1, r.2, r.3, text(hud::read_map_label(&frame.crop(r.0, r.1, r.2, r.3))));
    let remembered = c.label_at.filter(|(size, _)| *size == (frame.w, frame.h)).map(|(_, r)| r);
    let (since, warps) = c.doubt.as_ref().map_or((0, 0), |d| ((now - d.since) as i64, d.warps));
    let reads: Vec<&str> = c.map_reads.iter().map(String::as_str).collect();
    let ink: Vec<String> = hud::label_ink_rows(frame).iter().map(|(a, b)| format!("{a}–{b}")).collect();
    let state = vec![
        format!("Client {slot} von {clients}, Name gelesen"),
        format!("Map vor dem Ladebildschirm: {} ({})", c.map.as_deref().unwrap_or("keine"), if c.map_by_minimap { "aus dem Bild der Minimap" } else { "aus dem Namensfeld" }),
        format!("Letzter Ladebildschirm vor {since} s, Ladebildschirme seit der letzten bestätigten Map: {warps}"),
        format!("Lesungen des Map-Namens seitdem: {}", if reads.is_empty() { "keine".to_string() } else { reads.join(" | ") }),
        format!("Kasten an seiner dunklen Füllung gefunden: {}", found.map_or("nein".to_string(), place)),
        format!("Gemerkte Stelle des Kastens: {}", remembered.map_or("keine".to_string(), place)),
        format!("Übliche Stelle (x {}, y 162): Text {}", frame.w.saturating_sub(142), text(hud::usual_label_text(frame))),
        format!(
            "Minimap gefunden: {} (üblich x {}, y 16)",
            minimap.map_or("nein".to_string(), |m| format!("x {} y {}, Text darunter {}", m.0, m.1, text(hud::label_text_under(frame, m)))),
            frame.w.saturating_sub(144)
        ),
        format!("Koordinaten: {}", grindwatch::minimap::coordinates(frame).map_or("nicht gelesen".to_string(), |(at, (x, y))| format!("{x}, {y} (unter der Minimap bei x {} y {})", at.0, at.1))),
        format!("Gelbe Schrift des Kastens in den Zeilen: {}", if ink.is_empty() { "keine (gesucht in Zeilen 100 bis 320)".to_string() } else { ink.join(", ") }),
        format!(
            "Autohunt-Symbol: {}, Minimap-Bilder des Spiels (data.grf): {}",
            hud::autohunt_state(frame).map_or("nicht gefunden", |a| if a == AutoHunt::On { "an" } else { "aus" }),
            if grindwatch::maptex::bank().is_some() { "gelesen" } else { "nicht gelesen" }
        ),
    ];
    let mut log: Vec<String> = c.map_events.iter().cloned().collect();
    if log.is_empty() {
        log.push("keine Map-Ereignisse in diesem Lauf".to_string());
    }
    let png = if from_screen {
        log.push(SCREEN_NO_PICTURE.to_string());
        None
    } else {
        // The corner; where its PNG is too large (a busy scene), a shorter one.
        let cw = marketreport::CORNER.0.min(frame.w);
        [marketreport::CORNER.1, 200].into_iter().find_map(|h| {
            let img = frame.crop((frame.w - cw) as i32, 0, cw, h.min(frame.h));
            grindwatch::imageops::png_bytes_rgba(img.w, img.h, &img.data).ok().filter(|p| p.len() <= marketreport::MAX_PICTURE)
        })
    };
    let mut r = marketreport::MarketReport::new((frame.w, frame.h), &state, &log, png.as_deref());
    r.reason = marketreport::REASON_MAP.to_string();
    if !r.png.is_empty() {
        r.picture = marketreport::PICTURE_CORNER.to_string();
    }
    r
}

/// Whether the weight rose since the last tick while the character farms (`up`, set by the
/// weight reads and taken here): it picked something up, a sign of the hunt like a "You got …"
/// line. Potions and arrows only take weight off, and buying, trading or the storage happen with
/// autohunt off. NinaAckermann (18.10.2026, Geffen Field) showed why it counts: her battle log
/// held only "1817' EXP received" three times (Job Lv. 50, so no job line), so a kill left its
/// picture as it was, and while the kill thread saw no monster die, no EXP came for minutes. From
/// 18:22 to 18:47 her weight rose almost every minute (475 to 898) while the overview said "Keine
/// EXP mehr" eight times; her item messages are not in a window the tracker reads.
fn farm_weight(up: &mut bool, farming: bool) -> bool {
    std::mem::take(up) && farming
}

/// What came into the inventory between the accepted weight reads `before` and `now` (same
/// maximum), counted only while the battle log is read (`reading`): potions and arrows only
/// take weight off, so a rise is something picked up.
fn weight_rise(before: Option<(u32, u32, f64)>, (cur, max): (u32, u32), reading: bool) -> u32 {
    match before {
        Some((was, m, _)) if reading && m == max => cur.saturating_sub(was),
        _ => 0,
    }
}

/// Whether client `c` reports its chat windows now (`loot_report`): in the game with its name
/// read, hunting, chat windows found, and looting without one item message read
/// (`Stats::items_unseen`); once per client and run.
fn loot_report_due(c: &Client, now: f64) -> bool {
    !c.loot_reported
        && c.name.is_some()
        && c.switch.is_none()
        && !c.confirm
        && !c.loading
        && !c.out_of_game()
        && c.autohunt == Some(AutoHunt::On)
        && c.chats.found()
        && c.stats.items_unseen(now)
}

/// Rows above a chat window's message area that go into its picture: its tabs.
const CHAT_TABS: i32 = 24;
/// The bottom left corner of the game window, where the game puts its chat, as it goes into the
/// picture beside the windows found (a chat window the tracker did not find shows there).
const CHAT_CORNER: (u32, u32) = (600, 260);
/// Rows of each window the picture keeps when it is too large whole (its newest lines).
const CHAT_KEEP: [u32; 3] = [160, 100, 60];

/// The chat windows of `frame` (message areas `rects`, each with its tabs above it) and its
/// bottom left corner where no window found covers most of it, one under the other, as a PNG
/// within `marketreport::MAX_PICTURE`. The colours keep 5 bits each: the text reads as well,
/// and the scene behind see-through windows takes less than half the bytes (the chat of a
/// 1920 x 1440 autohunt picture: 252 KB whole, 105 KB so); where it is still too large, only
/// the newest rows of each.
fn chat_picture(frame: &Rgba, rects: &[grindwatch::chatwins::Rect]) -> Option<Vec<u8>> {
    type Area = (i32, i32, u32, u32);
    let clip = |(x, y, w, h): Area| {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w as i32).min(frame.w as i32), (y + h as i32).min(frame.h as i32));
        (x1 > x0 && y1 > y0).then(|| (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
    };
    let common = |a: Area, b: Area| {
        let w = ((a.0 + a.2 as i32).min(b.0 + b.2 as i32) - a.0.max(b.0)).max(0) as u64;
        let h = ((a.1 + a.3 as i32).min(b.1 + b.3 as i32) - a.1.max(b.1)).max(0) as u64;
        w * h
    };
    let mut parts: Vec<Area> = rects.iter().map(|&(x, y, w, h)| (x - 4, y - CHAT_TABS, w + 8, h + CHAT_TABS as u32 + 4)).filter_map(clip).collect();
    if let Some(corner) = clip((0, frame.h as i32 - CHAT_CORNER.1 as i32, CHAT_CORNER.0, CHAT_CORNER.1)) {
        if parts.iter().map(|p| common(*p, corner)).sum::<u64>() * 2 < corner.2 as u64 * corner.3 as u64 {
            parts.push(corner);
        }
    }
    [u32::MAX].into_iter().chain(CHAT_KEEP).find_map(|keep| {
        let cuts: Vec<Area> = parts.iter().map(|&(x, y, w, h)| (x, y + h.saturating_sub(keep) as i32, w, h.min(keep))).collect();
        stacked_png(frame, &cuts, true)
    })
}

/// The areas `parts` of `frame` (clipped to it) one under the other, magenta between them, as a
/// PNG within `marketreport::MAX_PICTURE`; `coarse` keeps 5 bits of each colour. `None` when
/// nothing of them is in the frame or the PNG is too large.
fn stacked_png(frame: &Rgba, parts: &[(i32, i32, u32, u32)], coarse: bool) -> Option<Vec<u8>> {
    const GAP: u32 = 6;
    let cuts: Vec<Rgba> = parts
        .iter()
        .filter_map(|&(x, y, w, h)| {
            let (x0, y0) = (x.max(0), y.max(0));
            let (x1, y1) = ((x + w as i32).min(frame.w as i32), (y + h as i32).min(frame.h as i32));
            (x1 > x0 && y1 > y0).then(|| frame.crop(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
        })
        .map(|mut p| {
            if coarse {
                p.data.chunks_exact_mut(4).for_each(|px| px[..3].iter_mut().for_each(|v| *v &= 0xF8));
            }
            p
        })
        .collect();
    let w = cuts.iter().map(|p| p.w).max()?;
    let h = cuts.iter().map(|p| p.h).sum::<u32>() + GAP * (cuts.len() as u32 - 1);
    let mut img = Rgba { w, h, data: [255u8, 0, 255, 255].repeat((w * h) as usize) };
    let mut top = 0;
    for p in &cuts {
        for row in 0..p.h {
            let (from, to) = ((row * p.w * 4) as usize, (((top + row) * w) * 4) as usize);
            img.data[to..to + (p.w * 4) as usize].copy_from_slice(&p.data[from..from + (p.w * 4) as usize]);
        }
        top += p.h + GAP;
    }
    grindwatch::imageops::png_bytes_rgba(img.w, img.h, &img.data).ok().filter(|p| p.len() <= marketreport::MAX_PICTURE)
}

/// Seconds from when a client was first seen before it reports its game's UI scaling: time for
/// its name and values to be read from the undone pictures, so the report tells whether they
/// were.
const DISPLAY_AFTER_SECS: f64 = 90.0;
/// Seconds between looks at a window's pixels for the game's UI scaling (`check_stretch`): while
/// the verdict holds and the readers found the HUD with it, while it holds and they have not
/// (since it was taken: a verdict under which nothing is read is put right within seconds, not
/// a minute later; a lobby screen is looked at this often too), while another one waits for its
/// second look, while the picture tells nothing.
const STRETCH_HOLDS: f64 = 60.0;
const STRETCH_UNREAD: f64 = 15.0;
const STRETCH_AGAIN: f64 = 3.0;
const STRETCH_UNKNOWN: f64 = 5.0;
/// Seconds after the readers last found the HUD with the stretch held during which a loading
/// screen or a fade (`Client::loading`) is not looked at for the setting: the stretch was right a
/// moment ago, and such a picture tells nothing about it (the game may draw its loading picture
/// 1:1, a plain verdict whose second look took the stretch away).
const STRETCH_LOADING: f64 = 30.0;

/// Seconds until the next look at the UI scaling of client `c` whose verdict held: a minute once
/// the readers found the HUD with the stretch it has (`hud_at` after `stretch_since`), else
/// `STRETCH_UNREAD`.
fn stretch_holds_for(c: &Client) -> f64 {
    if c.hud_at > c.stretch_since { STRETCH_HOLDS } else { STRETCH_UNREAD }
}

/// Seconds before a window takes over another window's UI scaling again (`borrowed_stretch`)
/// after the one it took let the readers find nothing and went.
const STRETCH_BORROW_AGAIN: f64 = 120.0;

/// The UI scaling window `c` (its picture `outer` pixels as captured) takes over from another
/// window of this PC, with that window's id, while its own pixels do not tell one. The setting is
/// the game's, one for all its clients (`RenderScalingPercent` in the shared
/// `savedata\OptionInfo.lua`): another client of the same size, told by its own pixels, whose
/// name the readers read with its stretch shows it. Only for a window without a stretch whose
/// name has not been read for `STRETCH_UNREAD` seconds since it was found, and not within
/// `STRETCH_BORROW_AGAIN` of one taken over that did not help (a client started before the
/// setting changed draws 1:1). Thargod (install e4767c17, 3840 x 2048 at 145 %, the classic
/// look, 03.11.2026): his picture told the setting only after 100 s in the game, until then the
/// corner checks saw no HUD in the picture as it came and he counted as "Lobby-Bild", while his
/// other two clients had been read at 145 % for minutes. Not the HUD but the name decides: after
/// the start at 22:29 the corner checks took his picture as it came for the game, and for four
/// minutes it took nothing over, the name unread all along.
fn borrowed_stretch<'a>(c: &Client, outer: (u32, u32), others: impl IntoIterator<Item = (&'a isize, &'a Client)>, now: f64) -> Option<(grindwatch::uiscale::Stretch, isize)> {
    if c.stretch.is_some() || now < c.stretch_borrow_at || now - c.read_at < STRETCH_UNREAD || now - c.first_seen < STRETCH_UNREAD {
        return None;
    }
    others.into_iter().find_map(|(id, o)| o.stretch.filter(|s| s.outer == outer && !o.stretch_borrowed && o.read_at > o.stretch_since).map(|s| (s, *id)))
}

/// Whether a stretch taken over from another window (`borrowed_stretch`) stays although the
/// pixels of client `c` tell none: the readers read its name with it, the last time less than
/// `STRETCH_UNREAD` seconds ago. Read 1:1 they read none.
fn borrowed_holds(c: &Client, now: f64) -> bool {
    c.stretch.is_some() && c.stretch_borrowed && c.read_at > c.stretch_since && now - c.read_at < STRETCH_UNREAD
}

/// Seconds after the name was last read 1:1 during which a stretch the pixels tell, where a
/// window has none, needs a second look like any other change (`stretch_in_doubt`). A real change
/// of the game's setting while a character plays is rare; a wrong verdict on a dark picture was
/// not: the operator's seven clients at 100 % in Clock Tower B4F (02.12.2026) were told "110 %"
/// 44 times that day, taken at once, and each time nothing read any more and the character was
/// "nicht mehr im Spiel" for 5 to 50 s, with a message (see `lobby::drawn_one_to_one`).
const STRETCH_DOUBT: f64 = 120.0;
/// Seconds after a stretch taken in doubt during which a lobby picture does not count while the
/// readers read nothing with it (`stretch_unproven`).
const STRETCH_UNPROVEN: f64 = 60.0;

/// Whether a stretch the pixels of client `c` tell, where it has none, waits for a second look
/// (`STRETCH_AGAIN` later): its name was read less than `STRETCH_DOUBT` seconds ago, so the
/// readers worked as it is read now. A client just found, or one whose name was never read, takes
/// it at once: until then nothing of it reads (Helly at 130 %, Thargod at 145 %).
fn stretch_in_doubt(c: &Client, now: f64) -> bool {
    c.stretch.is_none() && now - c.read_at < STRETCH_DOUBT
}

/// Whether the lobby pictures of client `c` wait: its stretch was taken in doubt
/// (`stretch_in_doubt`) less than `STRETCH_UNPROVEN` seconds ago, and the readers have read
/// neither its name nor its HUD with it. A wrong stretch hides every part of the game; the next
/// looks at the pixels put it right, and the character never counted as out of the game.
fn stretch_unproven(c: &Client, now: f64) -> bool {
    c.stretch.is_some() && c.stretch_doubt && c.read_at <= c.stretch_since && c.hud_at <= c.stretch_since && now - c.stretch_since < STRETCH_UNPROVEN
}

/// The same setting of the game told twice: the same picture size and inner width (its height and
/// the graphics card's steps wobble between pictures, see `uiscale::detect_held`).
fn same_setting(a: grindwatch::uiscale::Stretch, b: grindwatch::uiscale::Stretch) -> bool {
    a.outer == b.outer && a.inner.0.abs_diff(b.inner.0) <= 1
}

/// Whether the look at the UI scaling of client `c` due now waits: its last scan showed a
/// loading screen or a fade (`loading`) less than `STRETCH_LOADING` seconds after the readers
/// found the HUD with the stretch it has.
fn stretch_look_waits(c: &Client, now: f64) -> bool {
    c.hud_at > c.stretch_since && c.loading && now - c.hud_at < STRETCH_LOADING
}

/// Whether client `c` sends pieces of its picture now (`display_report`): in the game for
/// `DISPLAY_AFTER_SECS` with its game's UI scaling on: told by its pixels and undone
/// (`c.stretch`), or not told yet while the EXP strip's label of the picture the readers get
/// measures wider (`scale`, from `display::ui_scale`). Windows' DPI says nothing about it: the
/// user's clients get 144 DPI and draw 1:1. Once per client and run.
fn display_report_due(c: &Client, scale: Option<f32>, now: f64) -> bool {
    let larger = c.stretch.is_some() || scale.is_some_and(|s| s >= 1.1);
    !c.display_reported && larger && !c.loading && !c.out_of_game() && now - c.first_seen >= DISPLAY_AFTER_SECS
}

/// Pieces of a picture as the game stretched it, where the readers look: the top left corner
/// (the line over the HP bar, the Basic Information window), the middle of the bottom edge (the
/// EXP strip's label), the top right corner (minimap, map box) and the bottom left one (chat).
/// In full colour where that fits `marketreport::MAX_PICTURE` (the stretch can only be checked
/// on exact pixels), else smaller, else with 5 bits each.
fn ui_picture(frame: &Rgba) -> Option<Vec<u8>> {
    let (w, h) = (frame.w as i32, frame.h as i32);
    let pieces = |tl: (u32, u32), strip: (u32, u32), tr: (u32, u32), bl: (u32, u32)| {
        [(0, 0, tl.0, tl.1), (w / 2 - strip.0 as i32 / 2, h - strip.1 as i32, strip.0, strip.1), (w - tr.0 as i32, 0, tr.0, tr.1), (0, h - bl.1 as i32, bl.0, bl.1)]
    };
    let big = pieces((560, 260), (640, 40), (280, 340), (560, 260));
    let small = pieces((440, 200), (640, 32), (240, 300), (440, 180));
    let tries = [(&big[..], false), (&small[..], false), (&small[..2], false), (&big[..], true), (&small[..], true), (&small[..2], true)];
    tries.iter().find_map(|&(parts, coarse)| stacked_png(frame, parts, coarse))
}

/// What client `c` (window `slot` of `clients`) tells the market server when its game's UI
/// scaling is on (`marketreport::REASON_DISPLAY`): its name state, the scaling its pixels told
/// and whether the pictures are undone, how wide the EXP strip's label of the undone picture
/// measured (`scale`), what Windows tells the game, the hint the tracker shows, the client's name
/// log, and pieces of `frame`, the picture as the game stretched it (`ui_picture`): none of a
/// window read from the screen (`from_screen`), which could show another program in front of the
/// game.
#[allow(clippy::too_many_arguments)]
fn display_report(c: &Client, slot: usize, clients: usize, frame: &Rgba, scale: Option<f32>, state: Option<display::WindowState>, from_screen: bool, now: f64) -> marketreport::MarketReport {
    let lines = vec![
        format!("Client {slot} von {clients}: Name {}", c.name.as_deref().map_or("nicht gelesen".to_string(), |n| format!("gelesen ({n})"))),
        format!("Spielfenster {} x {}, seit {:.0} s gesehen", frame.w, frame.h, now - c.first_seen),
        match c.stretch {
            Some(s) => format!("UI-Skalierung des Spiels erkannt: {} % (es zeichnet {} x {}), die Bilder werden vor dem Lesen zurückgerechnet", s.percent(), s.inner.0, s.inner.1),
            None => "UI-Skalierung des Spiels: aus den Pixeln noch nicht erkannt".to_string(),
        },
        format!("EXP-Leiste unten gemessen (im zurückgerechneten Bild): {}", scale.map_or("nicht zu sehen".to_string(), |s| format!("{:.0} % der normalen Breite", s * 100.0))),
        match state {
            Some(s) => format!(
                "Windows meldet dem Spiel {} DPI ({} %, sagt nichts über die UI-Skalierung des Spiels); Windows streckt das Bild {}",
                s.dpi,
                s.percent(),
                if s.stretch >= 1.1 { format!("auf {:.0} %", s.stretch * 100.0) } else { "nicht".to_string() }
            ),
            None => "Windows-Angaben zum Spielfenster: keine".to_string(),
        },
        format!("Hinweis des Trackers: {}", c.display.map_or("keiner".to_string(), |p| p.summary_de())),
    ];
    let mut log: Vec<String> = c.name_lines.iter().cloned().collect();
    if log.is_empty() {
        log.push("Keine Zeilen im Namensprotokoll".to_string());
    }
    let png = if from_screen {
        log.push(SCREEN_NO_PICTURE.to_string());
        None
    } else {
        ui_picture(frame)
    };
    let mut r = marketreport::MarketReport::new((frame.w, frame.h), &lines, &log, png.as_deref());
    r.reason = marketreport::REASON_DISPLAY.to_string();
    if !r.png.is_empty() {
        r.picture = marketreport::PICTURE_UI.to_string();
    }
    r
}

/// Each chat window of client `c`, for the reports: where, how many lines, whether its first tab
/// is open, what it showed, whether EXP or items count from it, and the lines of its last read.
fn chat_window_lines(c: &Client, now: f64) -> Vec<String> {
    use grindwatch::chatwins::Kind;
    let clean = |l: &str| l.chars().filter(|ch| !ch.is_control()).collect::<String>();
    let (exp_src, item_src) = c.chats.sources();
    let mut log = Vec::new();
    for (i, w) in c.chats.wins.iter().enumerate() {
        let (x, y, ww, hh) = w.rect;
        let (exp, items) = w.counts(now);
        let shows = match w.kind(now) {
            Kind::Exp => "EXP-Zeilen",
            Kind::Hits => "Zeilen mit erhaltenem Schaden, keine EXP-Zeilen",
            Kind::Items => "nur Item-Zeilen",
            Kind::Learning => "noch unbekannt (neu)",
            Kind::Quiet => "weder EXP- noch Item-Zeilen",
        };
        let tab = match w.first_tab {
            Some(true) => "ja",
            Some(false) => "nein",
            None => "nicht erkennbar",
        };
        let counts = match (exp_src == Some(w.id), item_src == Some(w.id)) {
            (true, true) => ", EXP und Items zählen von hier",
            (true, false) => ", EXP zählt von hier",
            (false, true) => ", Items zählen von hier",
            (false, false) => "",
        };
        let repeat = if w.repeating() { ", zeigt nur Wiederholungen eines Kills (ein weiterer ändert das Bild nicht)" } else { "" };
        log.push(format!(
            "Fenster {}: x {x} y {y} ({ww} x {hh}), {} Zeilen, erster Tab vorn: {tab}, zeigt: {shows}, in 10 min {exp} EXP- und {items} Item-Zeilen, {}-mal gelesen{counts}{repeat}",
            i + 1,
            w.slots(),
            w.ocr_reads
        ));
        log.extend(w.last_lines().iter().map(|l| format!("  „{}“", clean(l))));
    }
    log
}

/// Whether the game prints its damage messages for a client ("Sie haben von [Sieglouse] '534'
/// Schaden erhalten.", "Sie haben [Sieglouse] '1627' Schaden zugefügt."): the mini boss alarm and
/// marks, the DPS, the leech's alarm on a hit, the battle log of the death report and the WoE
/// clips all come from them. They are a switch of their own in the battle log's settings
/// ("Kampfmeldung"), and the game windows share their chat settings (`savedata\ChatWndInfo_U.lua`,
/// written by the window closed last): one window with them off turns them off for all at the
/// next start. So it went on 03.12.2026 with the user's seven windows (only Mafioso had them off
/// before); no mini boss was marked for days and nothing told why. A character whose HP keeps
/// falling while its battle log shows EXP or item lines (at the highest level, as three of the
/// user's characters on Clock Tower B4F, only item lines come), with not one damage line read,
/// has them off.
#[derive(Clone, Copy, Debug, Default)]
struct DamageLines {
    /// A damage line was read since the tracker started: the messages are on.
    seen: bool,
    /// Falls of the HP counted while the battle log showed EXP or item lines, and the HP last
    /// read.
    falls: u32,
    hp: Option<Vital>,
}

impl DamageLines {
    /// One look at the character: its HP read now (`None`: not read, or nothing to go by), the
    /// damage lines of this read of its chat windows, and whether its battle log showed an EXP or
    /// item line lately (with the battle log away, no line could be read: no fall counts then).
    fn look(&mut self, hp: Option<Vital>, hits: usize, log_lately: bool) {
        if hits > 0 {
            self.seen = true;
        }
        let Some(v) = hp.filter(|v| v.max > 0) else { return };
        // A fall of at least 1 % of the same maximum, still alive: a hit taken.
        if let Some(before) = self.hp.filter(|b| b.max == v.max) {
            if log_lately && v.cur > 0 && v.cur < before.cur && (before.cur - v.cur) as u64 * 100 >= v.max as u64 {
                self.falls = self.falls.saturating_add(1);
            }
        }
        self.hp = Some(v);
    }

    /// The hint "Schadensmeldungen fehlen" is due: `NO_HITS_FALLS` falls and no line.
    fn off(&self) -> bool {
        !self.seen && self.falls >= NO_HITS_FALLS
    }
}

/// What a farming character did since EXP last came in (read from its battle log or estimated),
/// for the diagnostic picture of a hunt the tracker gets no EXP from (`exp_report_due`).
#[derive(Clone, Copy, Debug, Default)]
struct ExpQuiet {
    /// Since when (`None`: not farming), the EXP counted then, the kill thread's count of
    /// monsters hit then, and how often the weight rose since.
    since: Option<f64>,
    base: u64,
    hits: Option<u64>,
    weight_ups: u32,
    /// The picture went this run.
    sent: bool,
}

impl ExpQuiet {
    /// One tick: whether it farms (autohunt on, in the game, its name confirmed), the EXP counted
    /// so far, the kill thread's monsters hit, and whether its weight rose.
    fn track(&mut self, now: f64, farming: bool, base: u64, hits: Option<u64>, weighed: bool) {
        if !farming {
            *self = ExpQuiet { sent: self.sent, ..ExpQuiet::default() };
            return;
        }
        if self.since.is_none() || base != self.base {
            *self = ExpQuiet { since: Some(now), base, hits, weight_ups: 0, sent: self.sent };
            return;
        }
        self.hits = self.hits.or(hits);
        self.weight_ups += weighed as u32;
    }

    /// Monsters the kill thread saw hit since, by its count `hits` now.
    fn hit_since(&self, hits: Option<u64>) -> u64 {
        match (self.hits, hits) {
            (Some(a), Some(b)) => b.saturating_sub(a),
            _ => 0,
        }
    }
}

/// Farming without EXP this long before the picture goes, and what must show meanwhile that it
/// hunts: the weight rising this often, this many monsters hit, or the EXP bar moving.
const EXP_QUIET_SECS: f64 = 600.0;
const EXP_QUIET_WEIGHT_UPS: u32 = 3;
const EXP_QUIET_HITS: u64 = 10;

/// Whether client `c` sends its picture of farming without EXP now (`exp_report`):
/// `EXP_QUIET_SECS` of autohunt in the game without one EXP line read or estimated, while its
/// weight rose, the kill thread saw monsters hit or its EXP bar moved; once per client and run.
/// NinaAckermann (18.10.2026) got no EXP from 18:22 to 18:47 while her weight rose, and her
/// character nico none from 22:08 on for hours while the kill thread saw 44 monsters hit every
/// quarter hour; neither sent anything that told why.
fn exp_report_due(c: &Client, now: f64) -> bool {
    let q = &c.exp_quiet;
    let Some(since) = q.since else { return false };
    let hunts = q.weight_ups >= EXP_QUIET_WEIGHT_UPS || q.hit_since(c.bar_seen) >= EXP_QUIET_HITS || c.stats.bar_moved_at.is_some_and(|t| t > since);
    // At the highest level no EXP comes: nothing to explain (Khabib_Normagomedov and -Sandra- at
    // level 70 on 2026-10-20 sent such pictures).
    !q.sent && !c.max_level && c.name.is_some() && c.switch.is_none() && now - since >= EXP_QUIET_SECS && hunts
}

/// Whether client `c` on the highest level sends its picture of farming without a kill seen
/// (`diagreport::REASON_KILLS`, the sheet of `exp_report`): `EXP_QUIET_SECS` of autohunt in the
/// game (no EXP comes there, so the quiet never ends by itself) while the kill thread saw no
/// monster hit; once per client and run, like the picture of farming without EXP, which the
/// highest level never sends. Thargod (Knight, level 70, 03.11.2026, 3840 x 2048 at 145 %):
/// 0 or 1 kill a quarter hour for hours, and no picture of his window ever came.
fn kills_report_due(c: &Client, now: f64) -> bool {
    let q = &c.exp_quiet;
    let Some(since) = q.since else { return false };
    !q.sent && c.max_level && c.name.is_some() && c.switch.is_none() && now - since >= EXP_QUIET_SECS && q.hit_since(c.bar_seen) == 0
}

/// The sheet of the picture of farming without EXP (`diagreport::REASON_EXP`, window `slot` of
/// `clients`): the client as for every picture (`diag_state`), what showed it hunts since its last
/// EXP, what the kill thread sees (`kills`), what the battle log brought so far and where EXP
/// counts from, and each chat window with its last lines.
fn exp_report(c: &Client, slot: usize, clients: usize, screen_read: bool, kills: Option<&killwatch::WinKills>, now: f64) -> Vec<String> {
    let st = &c.stats;
    let s = &st.rt.session;
    let q = &c.exp_quiet;
    let since = q.since.unwrap_or(now);
    let mut lines = diag_state(c, slot, clients, screen_read, now);
    lines.push(if c.max_level {
        format!("Höchststufe: das Spiel gibt keine EXP-Zeilen, Kills kommen nur aus den Monster-Balken; seit {:.0} min Autohunt an", (now - since) / 60.0)
    } else {
        format!("Seit {:.0} min keine EXP gezählt (weder aus Kampflog-Zeilen noch geschätzt), Autohunt die ganze Zeit an", (now - since) / 60.0)
    });
    lines.push(format!(
        "Seitdem: Gewicht {}-mal gestiegen (jetzt {}), Monster getroffen (Kill-Thread) {}, EXP-Balken bewegt: {}",
        q.weight_ups,
        c.weight.map_or("nicht gelesen".to_string(), |(w, m, _)| format!("{w} / {m}")),
        q.hit_since(c.bar_seen),
        if st.bar_moved_at.is_some_and(|t| t > since) { "ja" } else { "nein" }
    ));
    lines.push(match kills {
        Some(k) => format!(
            "Kill-Thread: Monster getroffen {}, davon sterbend gesehen {}, gerade {} Balken zu sehen, Kampfplatz zu {:.0} % unter Fenstern; {}",
            k.total,
            k.died,
            k.visible,
            k.cover * 100.0,
            match k.first_look.map(|t| t.elapsed().as_secs_f64()).filter(|s| *s > 0.0) {
                Some(secs) => format!("{} Blicke in {:.0} s ({:.1} je Sekunde, ein Balken steht mindestens 0,3 s), je Blick zuletzt {:.0} ms", k.looks, secs, k.looks as f64 / secs, k.look_ms),
                None => "noch kein Blick".to_string(),
            }
        ),
        None => "Kill-Thread: sieht dieses Fenster nicht".to_string(),
    });
    lines.push(format!(
        "Kampflog bisher: {} Zeilen gelesen, {} geschätzt, {} EXP gezählt (davon {} geschätzt); Kills zählen aus {:?}, Share-Partner: {}",
        s.lines,
        s.est_lines,
        s.base,
        s.est_base,
        c.kill_source,
        c.partners.as_ref().map_or("noch nicht geprüft".to_string(), |p| if p.is_empty() { "keine".to_string() } else { p.join(", ") })
    ));
    lines.push(format!("Chatfenster: {}", c.chats.describe(now)));
    if let Some((x, y, w, h)) = c.chats.covered {
        lines.push(format!("Verdeckter Kampflog mit EXP-Zeilen: x {x} y {y} ({w} x {h}), ein anderes Fenster liegt über seiner rechten Seite"));
    }
    lines.extend(chat_window_lines(c, now));
    lines
}

/// One read of the window the hits come from that brought new lines (`Client::hit_log`): when,
/// the read, the own hits in its new lines with their damage, and what it added to the damage
/// per second (`None`: nothing, it opened a fight or held no own hit).
#[derive(Clone, Debug)]
struct HitLog {
    at: f64,
    read: grindwatch::chatwins::HitRead,
    own: u32,
    damage: u64,
    fought: Option<grindwatch::dps::Fought>,
}

/// Reads a client remembers for its sample of the damage per second.
const HIT_LOG: usize = 25;
/// Samples of the damage per second per run (one per client), and what a client needs to make
/// one: this many own hits read in the last minute, and this many reads with new lines kept.
const DPS_PROBES: usize = 6;
const DPS_PROBE_HITS: u32 = 10;
const DPS_PROBE_READS: usize = 20;

/// Whether client `c` makes its sample of the damage per second now (`dps_report`, asked only
/// while the market server wants this tracker's debug data): named, in the game, hitting monsters
/// lately, with enough reads kept to show how its battle log ran; once per client and run.
fn dps_probe_due(c: &Client, now: f64) -> bool {
    let recent: u32 = c.hit_log.iter().filter(|h| now - h.at <= 60.0).map(|h| h.own).sum();
    !c.dps_probed && c.name.is_some() && c.switch.is_none() && c.lobby.is_none() && !c.loading && c.hit_log.len() >= DPS_PROBE_READS && recent >= DPS_PROBE_HITS
}

/// The sheet of the sample of the damage per second (`diagreport::REASON_DPS`, window `slot` of
/// `clients`): the client as for every picture (`diag_state`), its rates as the overview shows
/// them, its last reads of the window the hits come from (`hit_log_lines`), and each chat window
/// with its last lines. Together with the picture: whether the lines of a caster's spells are read
/// as they stand, and whether more of them come in between two reads than the window shows.
fn dps_report(c: &Client, slot: usize, clients: usize, screen_read: bool, now: f64) -> Vec<String> {
    use grindwatch::util::fmt_int;
    let v = c.dps.view(now);
    let rate = |r: Option<grindwatch::dps::Rate>| match r {
        Some(r) => format!(
            "{} pro Sekunde: {} Schaden in {:.1} s Kampf, {} Treffer ({:.2} je Sekunde), im Schnitt {} je Treffer, der stärkste {}",
            fmt_int(r.dps.round() as u64),
            fmt_int(r.damage),
            r.secs,
            r.hits,
            r.hits_per_sec,
            fmt_int(r.per_hit.round() as u64),
            fmt_int(r.max_hit as u64)
        ),
        None => "noch keine (unter 5 s Kampf oder 3 Treffern)".to_string(),
    };
    let mut lines = diag_state(c, slot, clients, screen_read, now);
    lines.push(format!("DPS der letzten 5 Minuten (Karte): {}", rate(v.recent)));
    lines.push(format!("DPS seit Beginn der Messung: {}", rate(v.session)));
    lines.push(format!(
        "Eigene Treffer gelesen in dieser Messung: {}, der letzte vor {}",
        v.hits_seen,
        v.last_hit_ago.map_or("-".to_string(), |a| format!("{a:.1} s"))
    ));
    let src = c.chats.hit_source().and_then(|id| c.chats.wins.iter().position(|w| w.id == id));
    lines.push(format!("Treffer kommen aus: {}", src.map_or("keinem Fenster".to_string(), |i| format!("Fenster {}", i + 1))));
    lines.extend(hit_log_lines(&c.hit_log, now));
    lines.push(format!("Chatfenster: {}", c.chats.describe(now)));
    lines.extend(chat_window_lines(c, now));
    lines
}

/// The reads of the window the hits come from (`Client::hit_log`, oldest first), two lines each:
/// when, how long after the read before, how many new lines of how many the window shows, the own
/// hits in them with their damage, what that added to the damage per second, and how the read
/// fitted the frame before (lines that ran past unread show there); then its new lines, each
/// marked: "+<damage>" an own hit as read, "-<damage>" a hit taken, "?" a line with a bracket and
/// a number that reads as neither (perhaps a misread damage line), "·" any other line.
fn hit_log_lines(log: &VecDeque<HitLog>, now: f64) -> Vec<String> {
    use grindwatch::util::fmt_int;
    let mut out = vec![format!("Die letzten {} Lesungen des Trefferfensters mit neuen Zeilen, die älteste zuerst:", log.len())];
    let mut before: Option<f64> = None;
    for h in log {
        let gap = before.map_or(String::new(), |b| format!(", {:.1} s nach der vorigen", h.at - b));
        before = Some(h.at);
        let dps = match (h.own, h.fought) {
            (0, _) => "keine eigenen Treffer".to_string(),
            (n, Some(f)) => format!("{n} eigene Treffer, {} Schaden; DPS: {:.1} s Kampf und dieser Schaden gezählt", fmt_int(h.damage), f.secs),
            (n, None) => format!("{n} eigene Treffer, {} Schaden; DPS: neuer Kampf (über 5 s seit dem letzten eigenen Treffer), nur die Uhr startet", fmt_int(h.damage)),
        };
        let fit = match (h.read.resynced, h.read.pending) {
            (_, true) => "; passt zu nichts im Bild davor (mehr neue Zeilen als das Fenster zeigt, oder etwas lag darüber), wartet auf die nächste Lesung",
            (true, false) => "; erst über die Lesung davor wiedergefunden: was dazwischen kam, lief ungelesen durch",
            (false, false) => "",
        };
        out.push(format!("vor {:.1} s{gap}: {} neue Zeilen (das Fenster zeigt {}), {dps}{fit}", now - h.at, h.read.fresh.len(), h.read.slots));
        if !h.read.fresh.is_empty() {
            let marked: Vec<String> = h.read.fresh.iter().map(|l| format!("{} {l}", hit_mark(l))).collect();
            out.push(format!("    {}", marked.join(" ‖ ")));
        }
    }
    out
}

/// How `hit_log_lines` marks a line read in the window the hits come from.
fn hit_mark(line: &str) -> String {
    match grindwatch::hits::parse_hit(line) {
        Some(h) if h.taken => format!("-{}", h.dmg),
        Some(h) => format!("+{}", h.dmg),
        None if line.contains(['[', '(', '{']) && line.chars().any(|c| c.is_ascii_digit()) => "?".to_string(),
        None => "·".to_string(),
    }
}

/// What client `c` (window `slot` of `clients`) tells the market server when it loots without
/// one item message read (`marketreport::REASON_LOOT`): the character, its map, how long the
/// battle log was read and what weight came in meanwhile, each chat window found (where, how
/// many lines, whether its first tab is open, what it showed, whether EXP or items count from
/// it) with the lines of its last read, and the picture of the windows and of the bottom left
/// corner (`chat_picture`): none of a window read from the screen (`from_screen`), which could
/// show another program in front of the game.
fn loot_report(c: &Client, slot: usize, clients: usize, frame: &Rgba, from_screen: bool, now: f64) -> marketreport::MarketReport {
    let st = &c.stats;
    let state = vec![
        format!("Client {slot} von {clients}: {}", c.name.as_deref().unwrap_or("?")),
        format!("Map: {}, Autohunt an", c.map.as_deref().unwrap_or("keine")),
        format!(
            "Kampflog gelesen seit {:.0} min, keine einzige Item-Meldung („You got …“) gelesen; dabei Gewicht dazugekommen: {} (jetzt {})",
            st.chat_since.map_or(0.0, |t| (now - t) / 60.0),
            st.weight_rise,
            c.weight.map_or("nicht gelesen".to_string(), |(w, m, _)| format!("{w} / {m}"))
        ),
        format!("EXP aus den Kampflog-Zeilen gezählt: {}", st.counted_base),
        format!("Chatfenster gefunden: {}", c.chats.wins.len()),
    ];
    let mut log = chat_window_lines(c, now);
    let png = if from_screen {
        log.push(SCREEN_NO_PICTURE.to_string());
        None
    } else {
        let rects: Vec<_> = c.chats.wins.iter().map(|w| w.rect).collect();
        chat_picture(frame, &rects)
    };
    let mut r = marketreport::MarketReport::new((frame.w, frame.h), &state, &log, png.as_deref());
    r.reason = marketreport::REASON_LOOT.to_string();
    if !r.png.is_empty() {
        r.picture = marketreport::PICTURE_CHAT.to_string();
    }
    r
}

/// The map of this scan with its field where several fields share the name in the box (`read`:
/// the name read now, `None` when the box was not read again): "Prontera Field (prt_fild08)"
/// when the minimap shows prt_fild08 (twice in a row), or showed it since the last loading
/// screen. Without the field the name waits `FIELD_WAIT` scans for it, and a field shown once
/// waits for the next scan (then `true`: the box is read again next time), so a visit does not
/// start under the bare name or a wrong field and change map a moment later. `look` asks the
/// minimap about a name (`maptex::field`).
fn which_field(c: &mut Client, read: Option<String>, look: impl FnOnce(&str) -> grindwatch::maptex::Field) -> (Option<String>, bool) {
    use grindwatch::mapnames::{base, split_field, with_field};
    use grindwatch::maptex::Field;
    if read.as_deref().is_some_and(|r| split_field(r).1.is_some()) {
        return (read, false);
    }
    // The box unchanged: the name of this visit, else of the confirmed map.
    let name = match (&read, &c.field, &c.map) {
        (Some(r), _, _) => base(r).to_string(),
        (None, Some(f), _) => f.name.clone(),
        (None, None, Some(m)) => base(m).to_string(),
        (None, None, None) => return (None, false),
    };
    let found = look(&name);
    if found == Field::One {
        c.field = None;
        return (read, false);
    }
    if c.field.as_ref().is_none_or(|f| f.name != name) {
        c.field = Some(FieldSeen { name: name.clone(), ..Default::default() });
    }
    let Some(seen) = c.field.as_mut() else { return (read, false) };
    match found {
        Field::Is(code) if seen.code.as_ref() == Some(&code) => seen.maybe = None,
        Field::Is(code) if seen.maybe.as_ref() == Some(&code) => (seen.code, seen.maybe) = (Some(code), None),
        Field::Is(code) => seen.maybe = Some(code),
        _ => {
            seen.open += 1;
            seen.maybe = None;
        }
    }
    if seen.maybe.is_some() {
        return (None, read.is_some());
    }
    match (&seen.code, read) {
        (Some(code), read) => {
            let full = with_field(&name, code);
            // The box unchanged: news only when the confirmed map is another field.
            let news = read.is_some() || c.map.as_deref() != Some(full.as_str());
            (news.then_some(full), false)
        }
        (None, Some(r)) if seen.open >= FIELD_WAIT => (Some(r), false),
        (None, Some(_)) => (None, true),
        (None, None) => (None, false),
    }
}

/// The spelling already in use for a map (by another client or in the logs), so one map never
/// splits into several.
/// A minimap is learnt once its map has stood this long (seconds): right after a warp the name
/// box shows the new map while the minimap may still show the old one.
const MINIMAP_LEARN_AFTER: f64 = 5.0;

/// The map of the minimap at `at` by its picture, if it is known and no other map looks alike:
/// learnt next to its name (`book`), else among the client's own minimap pictures (`maptex`).
/// Not located (`minimap::locate`: on Prontera's light paving the magnifier is lost and the
/// coordinates under it often do not read either): where the client draws it, named only by the
/// client's own pictures, whose match itself shows a minimap there (the market comes to 0.86,
/// lobby pictures to 0.46 at most). Mafioso's store rows in the classic look waited for a map
/// after every restart on 17.10.2026 (11:25 23 rows, 12:52 9 rows), standing where the digits
/// did not read.
fn by_minimap_at(frame: &Rgba, at: Option<(u32, u32)>, book: &grindwatch::minimap::MapBook) -> Option<String> {
    let Some(at) = at else {
        return grindwatch::minimap::usual_place(frame).and_then(|u| grindwatch::maptex::lookup(frame, u));
    };
    grindwatch::minimap::print(frame, at).and_then(|p| book.lookup(&p).map(str::to_string)).or_else(|| grindwatch::maptex::lookup(frame, at))
}

fn canonical_map(name: String, known: &[String]) -> String {
    known.iter().find(|k| same_map(k, &name)).cloned().unwrap_or(name)
}

fn majority(v: &VecDeque<String>) -> Option<String> {
    let mut counts: HashMap<&String, usize> = HashMap::new();
    for n in v {
        *counts.entry(n).or_default() += 1;
    }
    // Ties go to the most recent reading (`max_by_key` keeps the last of equal maxima).
    v.iter().max_by_key(|n| counts[n]).cloned()
}

fn pct_table() -> ExpTable {
    (1..=300u32).map(|l| (l, 100u64)).collect()
}

/// What becomes of a picture seen in the equipment window (fingerprint, first seen, times seen):
/// `Some(true)` take it, `Some(false)` drop it (it is the stored one), `None` wait. It is taken
/// once the header has shown the character's name again since it was first seen, at once for a
/// character without a picture, after `PORTRAIT_SEEN` sightings over `PORTRAIT_STEADY_SECS` to
/// replace one.
fn portrait_take(cand: (u64, f64, u32), stored: Option<u64>, name_seen: f64, switching: bool, now: f64) -> Option<bool> {
    let (fp, since, seen) = cand;
    if stored == Some(fp) {
        return Some(false);
    }
    let confirmed = !switching && name_seen > since;
    let enough = stored.is_none() || (seen >= PORTRAIT_SEEN && now - since >= PORTRAIT_STEADY_SECS);
    (confirmed && enough).then_some(true)
}

/// Front portraits are kept per character so they survive restarts, under the character's file
/// key (`NameBook::file_key`).
fn portrait_path(key: &str) -> PathBuf {
    data_dir().join("portraits").join(format!("{}.png", if key.is_empty() { "_" } else { key }))
}

/// The portrait cut out of the game world, until one from the equipment window exists.
fn world_portrait_path(key: &str) -> PathBuf {
    portrait_path(key).with_extension("spiel.png")
}

/// Score a front view from the game world needs (clean shot times visible face).
const WORLD_PORTRAIT_MIN: f32 = 0.6;
/// Seconds between two looks for a front view in the game world (per client).
const WORLD_PORTRAIT_EVERY: f64 = 30.0;

/// Hands a file of the tracker's records to the writer thread (`grindwatch::writer`): its text is
/// made here, the writing waits its turn there. Up to 1.3.293 the reading wrote each of them
/// itself, up to a dozen at once every minute, and stood whenever the disk did.
fn save_later<T: serde::Serialize>(path: PathBuf, value: &T) {
    let Ok(text) = serde_json::to_string_pretty(value) else { return };
    let what = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    grindwatch::writer::later(&what, move || {
        let _ = grindwatch::config::write_replace(&path, &text);
    });
}

/// Appends `line` to the debug log `file` in `debug/`, on the writer thread.
fn debug_line_later(file: &'static str, line: String) {
    grindwatch::writer::later(file, move || {
        use std::io::Write;
        let dir = data_dir().join("debug");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(file)) {
            let _ = f.write_all(line.as_bytes());
        }
    });
}

fn weight_log_path() -> PathBuf {
    data_dir().join("gewicht-maps.json")
}

fn usage_path() -> PathBuf {
    data_dir().join("verbrauch.json")
}

fn forecasts_path() -> PathBuf {
    data_dir().join("prognosen.json")
}

fn level_runs_path() -> PathBuf {
    data_dir().join("level-laeufe.json")
}

fn levelup_log_path() -> PathBuf {
    data_dir().join("levelup-protokoll.csv")
}

fn pace_path() -> PathBuf {
    data_dir().join("tempo-verlauf.json")
}

fn needs_path() -> PathBuf {
    data_dir().join("exp-tabelle-gelernt.json")
}

/// The stock's pace with what was logged for the character worked in (`grindwatch::verbrauch`)
/// and corrected by how the forecasts of that kind did for it (`grindwatch::prognose`). Returns
/// the seconds the stock lasts by the plain calculation, before the correction.
fn learned_stock(
    usage: &grindwatch::verbrauch::UsageLog,
    forecasts: &grindwatch::prognose::ForecastLog,
    name: &str,
    map: Option<&str>,
    kind: grindwatch::prognose::Kind,
    stock: &mut grindwatch::pots::Stock,
) -> Option<f64> {
    let prior = usage.rate(name, kind.key(), map).map(|(r, _, _)| (r, grindwatch::verbrauch::prior_secs(kind.key())));
    grindwatch::pots::apply_prior(stock, prior);
    let raw = stock.rate.filter(|r| *r > 0.0).map(|r| stock.count as f64 / r * 3600.0);
    if let Some(f) = forecasts.factor(name, kind) {
        grindwatch::pots::calibrate(stock, f);
    }
    raw
}

const FORECAST_HEADER: &str = "Datum;Uhrzeit;Charakter;Was;Gerechnet (min);Angezeigt (min);Tatsächlich (min);Abweichung (%);Eingetreten;Grundlage\r\n";

/// One line per forecast matched with its event in `prognose-protokoll.csv`, readable in Excel:
/// when it was made, what the plain calculation and the shown (corrected) time said, what it
/// really took, when the event came, and what the forecast rested on.
fn log_forecast(r: &grindwatch::prognose::Resolved) {
    let path = data_dir().join("prognose-protokoll.csv");
    let de = |v: f64| format!("{:.1}", v).replace('.', ",");
    let noted = chrono::DateTime::from_timestamp(r.noted_at, 0).map(|t| t.with_timezone(&chrono::Local));
    let line = format!(
        "{};{};{};{};{};{};{};{};{};{}\r\n",
        noted.map_or(String::new(), |t| t.format("%d.%m.%Y").to_string()),
        noted.map_or(String::new(), |t| t.format("%H:%M:%S").to_string()),
        r.char.replace(';', ","),
        r.kind.label(),
        de(r.predicted / 60.0),
        de(r.shown / 60.0),
        de(r.actual / 60.0),
        de((r.actual - r.shown) / r.shown.max(1.0) * 100.0),
        chrono::Local::now().format("%H:%M:%S"),
        r.basis.replace(';', ",")
    );
    grindwatch::writer::later("prognose-protokoll.csv", move || {
        grindwatch::csvlog::upgrade_header(&path, FORECAST_HEADER);
        let _ = grindwatch::csvlog::append(&path, FORECAST_HEADER, &line);
    });
}

fn map_book_path() -> PathBuf {
    data_dir().join("minimaps.json")
}

/// A log of this PC with the maps under their full names (`mapnames::canonical`: earlier
/// versions kept the name box's text, "Northern Cave Lu"), saved again when that changed it; the
/// file before stays beside it (`….vor-mapnamen`).
fn full_map_names<T>(mut log: T, path: &std::path::Path, rename: impl FnOnce(&mut T) -> bool, save: impl FnOnce(&T, &std::path::Path) -> std::io::Result<()>) -> T {
    if rename(&mut log) && path.exists() {
        let mut keep = path.as_os_str().to_owned();
        keep.push(".vor-mapnamen");
        let keep = PathBuf::from(keep);
        if !keep.exists() {
            let _ = std::fs::copy(path, &keep);
        }
        let _ = save(&log, path);
    }
    log
}

/// The maps learnt on this PC and those shipped with the program, put right (see
/// `MapBook::tidy`): pictures learnt under a wrong name go, the file is saved again without them
/// (the one before stays as `minimaps-vor-bereinigung.json`).
fn load_map_book() -> grindwatch::minimap::MapBook {
    let path = map_book_path();
    let mut book: grindwatch::minimap::MapBook = grindwatch::config::load_json_or_keep(&path);
    let before = book.clone();
    book.tidy();
    book.merge(&grindwatch::minimap::MapBook::shipped());
    book.tidy();
    if book != before && path.exists() {
        let keep = path.with_file_name("minimaps-vor-bereinigung.json");
        if !keep.exists() {
            let _ = std::fs::copy(&path, keep);
        }
        let _ = grindwatch::config::save_json(&path, &book);
    }
    book
}

fn own_maps_path() -> PathBuf {
    data_dir().join(grindwatch::mapshare::OWN_FILE)
}

fn loot_log_path() -> PathBuf {
    data_dir().join("loot-maps.json")
}

fn kills_path() -> PathBuf {
    data_dir().join("kills-gesamt.json")
}

/// The class of every character as its window showed it last (`mapshare::Collector::classes`).
fn classes_path() -> PathBuf {
    data_dir().join("klassen.json")
}

fn stays_path() -> PathBuf {
    data_dir().join("map-gesamt.json")
}

/// When a stay on a map began, as shown: the time of day, with the day when it was not today.
fn stay_since(unix: i64) -> String {
    use chrono::TimeZone;
    let Some(t) = chrono::Local.timestamp_opt(unix, 0).single() else { return String::new() };
    if t.date_naive() == chrono::Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%d.%m. %H:%M").to_string()
    }
}

/// The items picked up during a stay with their amounts, most first (by name when equal).
fn stay_items(s: &grindwatch::mapstay::Stay) -> Vec<(String, u64)> {
    let mut items: Vec<(String, u64)> = s.loot.items.iter().filter(|(_, v)| v.0 > 0).map(|(k, v)| (k.clone(), v.0)).collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items
}

/// The per-map loot log. Files of earlier versions know only the day the recording started;
/// the time is taken once from the first pickup of that day in `loot-protokoll.csv`.
fn load_loot_log() -> LootLog {
    let path = loot_log_path();
    let mut log = LootLog::load(&path);
    if log.since.as_ref().map_or(false, |s| !s.contains(':')) {
        if let Ok(bytes) = std::fs::read(data_dir().join("loot-protokoll.csv")) {
            if log.complete_since(&String::from_utf8_lossy(&bytes)) {
                let _ = log.save(&path);
            }
        }
    }
    if apply_loot_cleanup(&data_dir(), &mut log) {
        let _ = log.save(&path);
    }
    log
}

/// One pickup to take out again, as named in `loot-bereinigung.json`.
#[derive(serde::Deserialize)]
struct BogusPickup {
    datum: String,
    uhrzeit: String,
    charakter: String,
    item: String,
}

/// Takes pickups that were counted by mistake out of `loot-protokoll.csv` and the per-map log,
/// once: they are listed in `loot-bereinigung.json` in the data folder (Datum, Uhrzeit,
/// Charakter, Item as in the protocol). Both files are kept as `.vor-loot-bereinigung` first, what
/// was taken out goes to `loot-bereinigung.txt`, and the list is renamed to `.erledigt`. Returns
/// whether the log changed. A build of 13.10.2026 counted lines that were still visible in a chat
/// window again each time it switched windows; this is how those are cleaned up.
fn apply_loot_cleanup(dir: &std::path::Path, log: &mut LootLog) -> bool {
    let list_path = dir.join("loot-bereinigung.json");
    let Ok(list) = std::fs::read(&list_path) else { return false };
    let Ok(bogus) = serde_json::from_slice::<Vec<BogusPickup>>(&list) else { return false };
    let csv_path = dir.join("loot-protokoll.csv");
    let Ok(csv) = std::fs::read(&csv_path) else { return false };
    let csv = String::from_utf8_lossy(&csv).into_owned();
    let _ = std::fs::copy(&csv_path, dir.join("loot-protokoll.csv.vor-loot-bereinigung"));
    let _ = std::fs::copy(dir.join("loot-maps.json"), dir.join("loot-maps.json.vor-loot-bereinigung"));
    let (mut kept, mut report) = (String::with_capacity(csv.len()), String::new());
    for line in csv.split_inclusive('\n') {
        let f: Vec<&str> = line.trim_end_matches(['\r', '\n']).split(';').collect();
        let hit = f.len() >= 7 && bogus.iter().any(|b| f[0].trim_start_matches('\u{feff}') == b.datum && f[1] == b.uhrzeit && f[2] == b.charakter && f[4] == b.item);
        if hit {
            let amount = f[5].parse().unwrap_or(1);
            let zeny = f[6].parse().unwrap_or(0);
            log.remove_pickup(f[2], f[3], f[4], amount, zeny);
            report.push_str(line);
        } else {
            kept.push_str(line);
        }
    }
    let changed = !report.is_empty();
    if changed {
        let _ = std::fs::write(&csv_path, kept);
    }
    let _ = std::fs::write(dir.join("loot-bereinigung.txt"), format!("Herausgenommen ({}):\r\n{}", chrono::Local::now().format("%d.%m.%Y %H:%M"), report));
    let _ = std::fs::rename(&list_path, dir.join("loot-bereinigung.json.erledigt"));
    changed
}

/// Kill totals per character. Counts of earlier versions have no counting time behind them, so
/// they start over: a total always comes with the time it was collected in.
fn load_kill_totals() -> BTreeMap<String, KillTotal> {
    let t: BTreeMap<String, KillTotal> = grindwatch::config::load_json_or_keep(&kills_path());
    t.into_iter().filter(|(_, k)| k.timed).collect()
}

/// One line per pickup in `loot-protokoll.csv`, readable in Excel, at the time it was picked up
/// (`now`); the map empty where it is not known (no map read after a loading screen, see
/// `MapDoubt`).
fn log_pickup(now: chrono::DateTime<chrono::Local>, name: &str, map: &str, item: &str, amount: u32, zeny: Option<u64>) {
    let line = format!(
        "{};{};{};{};{};{};{}\r\n",
        now.format("%d.%m.%Y"),
        now.format("%H:%M:%S"),
        name.replace(';', ","),
        map.replace(';', ","),
        item.replace(';', ","),
        amount,
        zeny.map_or(String::new(), |z| z.to_string())
    );
    grindwatch::csvlog::append_later("loot-protokoll.csv", &data_dir().join("loot-protokoll.csv"), "Datum;Uhrzeit;Charakter;Map;Item;Menge;NPC-Wert (Zeny)\r\n", line);
}

/// The logs per map that what waited while the map was in doubt (`MapDoubt`) goes into.
struct MapLogs<'a> {
    loot: &'a mut LootLog,
    stays: &'a mut grindwatch::mapstay::Stays,
    values: &'a mut grindwatch::mapshare::Collector,
    /// The loot protocol's line per pickup (`log_pickup`).
    protocol: fn(chrono::DateTime<chrono::Local>, &str, &str, &str, u32, Option<u64>),
}

impl MapLogs<'_> {
    /// `s` of character `name` on window `client`, booked on `map` as the ticks would have done
    /// had the map been known at once (the stay visited first, as every tick does); whether the
    /// loot log changed.
    fn book(&mut self, s: Settled, name: &str, client: isize, map: &str, now: f64) -> bool {
        let unix = chrono::Utc::now().timestamp();
        self.stays.visit(name, map, now, unix, same_map);
        let mut changed = false;
        for p in &s.to_map {
            (self.protocol)(p.wall, name, map, &p.item, p.amount, p.zeny);
            if let Some(z) = p.zeny {
                self.loot.add_pickup(name, map, &p.item, p.amount, z);
                self.stays.add_pickup(name, &p.item, p.amount, z);
                self.values.pickup(name, map, &p.item, p.amount, unix);
                changed = true;
            }
        }
        for p in &s.no_map {
            (self.protocol)(p.wall, name, "", &p.item, p.amount, p.zeny);
        }
        if s.loot_secs > 0.0 {
            changed |= self.loot.add_time(name, map, s.loot_secs);
            self.stays.add_time(name, s.loot_secs);
            self.values.loot_time(name, map, s.loot_secs, unix);
        }
        self.stays.add_kills(name, s.kills, s.kill_secs);
        self.values.moved(name, client, s.exp_too.then_some(map));
        changed
    }
}

/// One line per character and minute in `gewicht-protokoll.csv`, readable in Excel.
fn log_weight(name: &str, map: Option<&str>, autohunt: Option<AutoHunt>, cur: u32, max: u32) {
    let now = chrono::Local::now();
    let ah = match autohunt {
        Some(AutoHunt::On) => "an",
        Some(AutoHunt::Off) => "aus",
        None => "",
    };
    let line = format!(
        "{};{};{};{};{};{};{};{}\r\n",
        now.format("%d.%m.%Y"),
        now.format("%H:%M:%S"),
        name.replace(';', ","),
        map.unwrap_or("").replace(';', ","),
        ah,
        cur,
        max,
        format!("{:.1}", cur as f64 * 100.0 / max.max(1) as f64).replace('.', ",")
    );
    grindwatch::csvlog::append_later("gewicht-protokoll.csv", &data_dir().join("gewicht-protokoll.csv"), "Datum;Uhrzeit;Charakter;Map;Autohunt;Gewicht;Maximum;Prozent\r\n", line);
}

fn incident_log_path() -> PathBuf {
    data_dir().join("autohunt-protokoll.csv")
}

const INCIDENT_HEADER: &str = "Datum;Charakter;Problem;Beginn;Ende;Dauer (min)\r\n";

/// A line of `autohunt-protokoll.csv`, without its line end; without `end` the last two cells
/// stay empty.
fn incident_line(name: &str, kind: &str, start: chrono::DateTime<chrono::Local>, end: Option<chrono::DateTime<chrono::Local>>) -> String {
    let dur = end.map(|e| format!("{:.1}", (e - start).num_seconds() as f64 / 60.0).replace('.', ",")).unwrap_or_default();
    format!(
        "{};{};{};{};{};{}",
        start.format("%d.%m.%Y"),
        name.replace(';', ","),
        kind,
        start.format("%H:%M:%S"),
        end.map(|e| e.format("%H:%M:%S").to_string()).unwrap_or_default(),
        dur
    )
}

pub fn log_incident(name: &str, kind: &str, start: chrono::DateTime<chrono::Local>, end: Option<chrono::DateTime<chrono::Local>>) {
    let _ = grindwatch::csvlog::append(&incident_log_path(), INCIDENT_HEADER, &format!("{}\r\n", incident_line(name, kind, start, end)));
}

/// How long a completed line waits when Excel held the protocol open.
const INCIDENT_RETRY_SECS: f64 = 30.0;

/// The incidents of the notifications (`CharWatch`: disconnected, dead, autohunt stopped …) in
/// the autohunt protocol, one line each with start, end and duration, as Excel sorts, filters and
/// adds them up. The line is written when the incident goes out, with the end empty, and
/// completed where it stands when the incident ends. An incident still open when the tracker
/// ends or crashes keeps its line with an empty end.
struct IncidentRows {
    path: PathBuf,
    open: Vec<OpenRow>,
    /// Incidents that ended while their message was still held back (character, the `at` of its
    /// first event, end): the line is written with the end when it goes out.
    ended: Vec<(String, f64, chrono::DateTime<chrono::Local>)>,
    /// No write before this: Excel held the file open.
    retry: f64,
}

/// A line written with an empty end.
struct OpenRow {
    char: String,
    /// The `at` of the incident's first event.
    at: f64,
    kind: &'static str,
    start: chrono::DateTime<chrono::Local>,
    /// When it ended, the line not yet completed in the file.
    end: Option<chrono::DateTime<chrono::Local>>,
}

impl OpenRow {
    fn line(&self, end: Option<chrono::DateTime<chrono::Local>>) -> String {
        incident_line(&self.char, self.kind, self.start, end)
    }
}

impl IncidentRows {
    fn new(path: PathBuf) -> Self {
        Self { path, open: Vec::new(), ended: Vec::new(), retry: f64::MIN }
    }

    /// The incident of `char` whose first event came at `at` goes out: its line, complete if it
    /// ended already.
    fn started(&mut self, char: &str, at: f64, kind: &'static str, start: chrono::DateTime<chrono::Local>) {
        let row = OpenRow { char: char.to_string(), at, kind, start, end: None };
        match self.ended.iter().position(|(c, a, _)| c == char && *a == at) {
            Some(i) => {
                let (_, _, end) = self.ended.remove(i);
                let _ = grindwatch::csvlog::append(&self.path, INCIDENT_HEADER, &format!("{}\r\n", row.line(Some(end))));
            }
            None => {
                let _ = grindwatch::csvlog::append(&self.path, INCIDENT_HEADER, &format!("{}\r\n", row.line(None)));
                self.open.push(row);
            }
        }
    }

    /// The incident of `char` whose first event came at `at` ended.
    fn ended(&mut self, char: &str, at: f64, end: chrono::DateTime<chrono::Local>) {
        match self.open.iter_mut().find(|r| r.char == char && r.at == at && r.end.is_none()) {
            Some(r) => r.end = Some(end),
            None => self.ended.push((char.to_string(), at, end)),
        }
    }

    /// The character is no longer followed (its name was removed): its open lines end now.
    fn forget(&mut self, char: &str, end: chrono::DateTime<chrono::Local>) {
        for r in self.open.iter_mut().filter(|r| r.char == char && r.end.is_none()) {
            r.end = Some(end);
        }
        self.ended.retain(|(c, ..)| c != char);
    }

    /// Completes the lines of ended incidents in the file. Ends of incidents that never went out
    /// and wait for nothing (`held` says which still wait) are dropped: a character change, not an
    /// incident.
    fn settle(&mut self, now: f64, held: impl Fn(&str, f64) -> bool) {
        self.ended.retain(|(c, at, _)| held(c, *at));
        if now < self.retry {
            return;
        }
        while let Some(i) = self.open.iter().position(|r| r.end.is_some()) {
            let r = &self.open[i];
            if grindwatch::csvlog::replace_line(&self.path, INCIDENT_HEADER, &r.line(None), &r.line(r.end)).is_err() {
                self.retry = now + INCIDENT_RETRY_SECS;
                return;
            }
            self.open.remove(i);
        }
    }
}

/// One line in `debug/tod-protokoll.txt`: HP 0 read and alive again, and incidents dropped
/// while held. What a missed or wrong death message was based on, without guessing.
fn death_note(name: &str, text: &str) {
    debug_line_later("tod-protokoll.txt", format!("{}  {}  {}\r\n", chrono::Local::now().format("%d.%m. %H:%M:%S"), name, text));
}

/// An alarm of the leech mode in `debug/leech-protokoll.txt`, with what set it off (the "Miss"
/// found and where, the HP, the lines), so a false or missed alarm can be checked afterwards.
fn leech_note(name: &str, text: &str) {
    debug_line_later("leech-protokoll.txt", format!("{}  {}  {}\r\n", chrono::Local::now().format("%d.%m. %H:%M:%S"), name, text));
}

/// A death in `debug/tod-protokoll.txt`: how it came about as told, and the lines of the
/// client's chat windows as last read, so which damage lines a client prints (and what the
/// battle log showed then) can be checked afterwards.
fn death_evidence(name: &str, cause: Option<&str>, chats: &ChatWins) {
    if let Some(cause) = cause {
        death_note(name, &format!("Wie: {cause}"));
    }
    for (i, cw) in chats.wins.iter().enumerate() {
        death_note(name, &format!("Chatfenster {} {:?}: {:?}", i + 1, cw.rect, cw.last_lines()));
    }
}

/// One line in `debug/pots-protokoll.txt`: an item the tracker put into or took out of a
/// character's SP or heal potions by itself, and why. What a missing or wrong pots cell rested
/// on, readable afterwards (on 16.10.2026 I-Farm-Everything's Cheese left the SP-Pots unseen).
fn pots_note(name: &str, text: &str) {
    debug_line_later("pots-protokoll.txt", format!("{}  {}  {}\r\n", chrono::Local::now().format("%d.%m. %H:%M:%S"), name, text));
}

/// An item for the pots protocol: its name by the client's data, else the start of its icon's
/// signature.
fn pot_label(sig: &grindwatch::pots::Sig) -> String {
    match grindwatch::pots::item_name(sig) {
        Some(n) => n.to_string(),
        None => format!("Item {}", &grindwatch::pots::sig_hex(sig)[18..30]),
    }
}

/// Pots mode: the potions alone lift the whole weight (`weight`: current, maximum) over the
/// limit (`full`, a share), and then the autohunt picks nothing up until the autopot has drunk it
/// below again. On 16.10.2026 I-Farm-Everything with 649 Cheese picked nothing up from 18:01 to
/// 18:57 at 70 to 73 %. `Some` with the seconds until the autopot's usual pace (`drunk_per_h`:
/// weight an hour) takes it below the limit, where known. The storage plan stays with the loot:
/// emptying it would not help.
fn full_by_pots(weight: Option<(u32, u32, f64)>, loot_weight: Option<u32>, full: f64, drunk_per_h: Option<f64>) -> Option<Option<f64>> {
    let (cur, max, _) = weight?;
    let limit = max as f64 * full;
    (cur as f64 >= limit && (loot_weight? as f64) < limit).then(|| drunk_per_h.filter(|r| *r > 0.0).map(|r| (cur as f64 - limit) / r * 3600.0))
}

fn hunt_line(
    st: &HuntStatus,
    autohunt: Option<AutoHunt>,
    stuck_since: Option<f64>,
    max_level: bool,
    now: f64,
    wall: chrono::DateTime<chrono::Local>,
    last_gain: Option<f64>,
) -> (Tone, String) {
    let at = |t: f64| (wall + chrono::Duration::milliseconds((t * 1000.0) as i64)).format("%H:%M").to_string();
    let mins = |secs: f64| {
        let m = (secs / 60.0).round() as i64;
        if m < 1 {
            tr!("unter 1 min").to_string()
        } else if m < 60 {
            format!("{} min", m)
        } else {
            format!("{} h {} min", m / 60, m % 60)
        }
    };
    // On the highest level no EXP comes anyway: there it stands still without loot.
    match stuck_since {
        Some(since) if max_level => return (Tone::Bad, trf!("Autohunt hängt seit {}: steht still ohne Beute (Monster schon weg?)", at(since))),
        Some(since) => return (Tone::Bad, trf!("Autohunt hängt seit {}: steht still ohne EXP (Monster schon weg?)", at(since))),
        None => {}
    }
    if autohunt == Some(AutoHunt::Off) {
        return match last_gain {
            Some(g) if now - g < 90.0 => (Tone::Warn, tr!("Autohunt aus, bekommt aber EXP").into()),
            Some(g) => (Tone::Warn, trf!("Autohunt aus, letzte EXP vor {}", mins(now - g))),
            None => (Tone::Warn, tr!("Autohunt aus").into()),
        };
    }
    match st {
        HuntStatus::Off => (Tone::Quiet, tr!("Überwachung aus").into()),
        HuntStatus::Unknown => (Tone::Quiet, tr!("Wartet auf die erste EXP").into()),
        HuntStatus::Ok => {
            let ago = last_gain.map_or(0.0, |g| now - g);
            (Tone::Good, if ago < 60.0 { tr!("Läuft").into() } else { trf!("Läuft, letzte EXP vor {}", mins(ago)) })
        }
        HuntStatus::Looting => (
            Tone::Good,
            match last_gain {
                Some(g) => trf!("Läuft, sammelt ohne EXP (letzte EXP vor {})", mins(now - g)),
                None => tr!("Läuft, sammelt ohne EXP").into(),
            },
        ),
        HuntStatus::Warning(_, since) => (Tone::Warn, trf!("EXP/h eingebrochen seit {} ({})", at(*since), mins(now - since))),
        HuntStatus::Problem(k, since) => {
            let (at, mins) = (at(*since), mins(now - since));
            let line = match k {
                IncidentKind::NoExp | IncidentKind::Death => trf!("Keine EXP seit {} ({})", at, mins),
                IncidentKind::NotVisible => trf!("Balken nicht lesbar seit {} ({})", at, mins),
                IncidentKind::RateDrop => trf!("EXP/h eingebrochen seit {} ({})", at, mins),
                IncidentKind::NoLoot => trf!("Keine EXP und keine Beute seit {} ({})", at, mins),
            };
            (Tone::Bad, line)
        }
    }
}

/// Maps OCR line boxes from a `prepare_for_ocr_ex` image back to source pixels.
fn to_native(lines: Vec<TextLine>, factor: u32) -> Vec<TextLine> {
    let s = factor.max(1) as f32;
    let pad = OCR_PAD as f32;
    lines.into_iter().map(|l| TextLine { x: l.x / s - pad, y: l.y / s - pad, w: l.w / s, h: l.h / s, ..l }).collect()
}

/// Characters in one party with even share receive identical EXP, so clients on the same map
/// cross-check each other: the battle-log rate of each is compared with the median of the others.
/// The own characters' maps for "Markt > Maps > Privat": Zeny/h exactly as in the "Zeny" page
/// (own prices, else market or NPC as chosen there) and weight/h from the loot and weight logs,
/// base EXP and kills from the own pieces, and what drops there per hour. Only data of this PC.
fn own_maps(loot: &LootLog, weight: &WeightLog, own: &grindwatch::mapshare::OwnMaps, book: &PriceBook) -> Vec<grindwatch::mapshare::MapDetail> {
    use grindwatch::mapshare::{MapDetail, MapItem, MapRank};
    let mut names: Vec<&String> = loot.maps.iter().filter(|(_, m)| m.secs >= 60.0).map(|(n, _)| n).chain(own.maps.keys()).collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|map| {
            let l = loot.maps.get(map);
            let secs = l.map_or(0.0, |l| l.secs);
            let (exp, kills, level, last) = own.rates(map);
            let mut chars: Vec<&String> = loot.chars.iter().filter(|(_, m)| m.contains_key(map)).map(|(c, _)| c).chain(own.maps.get(map).into_iter().flat_map(|m| m.keys())).collect();
            chars.sort();
            chars.dedup();
            let own_secs: f64 = own.maps.get(map).map_or(0.0, |m| m.values().map(|t| t.exp_secs.max(t.kill_secs)).sum());
            let rank = MapRank {
                map: map.clone(),
                chars: chars.len() as u32,
                players: 1,
                hours: secs.max(own_secs) / 3600.0,
                level,
                zeny_npc_per_h: l.filter(|l| l.secs >= grindwatch::lootlog::MIN_SECS).map(|l| l.zeny as f64 / l.secs * 3600.0),
                zeny_market_per_h: l.and_then(|l| l.per_hour(book)),
                weight_per_h: weight.get(map).and_then(|w| w.per_hour()),
                exp_per_h: exp,
                kills_per_h: kills,
                last,
                points: Vec::new(),
            };
            let mut items: Vec<MapItem> = l
                .filter(|l| l.secs > 0.0)
                .map(|l| {
                    l.items
                        .iter()
                        .map(|(item, (n, npc))| {
                            let value = book.value(item, *n, *npc);
                            let market = book.market.get(item).map(|m| *m as u64);
                            MapItem { item: item.clone(), amount: *n, per_h: *n as f64 / l.secs * 3600.0, npc: npc / (*n).max(1), market, zeny_per_h: value as f64 / l.secs * 3600.0 }
                        })
                        .collect()
                })
                .unwrap_or_default();
            items.sort_by(|a, b| b.zeny_per_h.total_cmp(&a.zeny_per_h).then(b.amount.cmp(&a.amount)));
            items.truncate(40);
            MapDetail { rank, items }
        })
        .collect()
}

/// The fullest inventory first (weight share in whole percent, so two close ones keep their
/// place), then the characters whose weight is not known, then those whose name is still being
/// read; the name breaks ties. In pots mode the weight once the autopot's potions are drunk
/// counts (`loot_weight`): they never fill the inventory.
fn sort_by_weight(views: &mut [CharView]) {
    views.sort_by_key(|v| {
        let pct = v.weight.filter(|w| w.1 > 0).map(|(cur, max, _)| (v.loot_weight.unwrap_or(cur) as u64 * 100 / max as u64) as u32);
        (v.name.starts_with("Name wird"), std::cmp::Reverse(pct), v.name.to_lowercase())
    });
}

fn party_check(views: &mut [CharView]) {
    let rates: Vec<(Option<String>, Option<f64>)> =
        views.iter().map(|v| (v.map.clone(), v.base_per_h.filter(|_| v.rate_from_chat && v.state == ClientState::Live))).collect();
    for (i, v) in views.iter_mut().enumerate() {
        let (Some(map), Some(rate)) = (&rates[i].0, rates[i].1) else { continue };
        let mut others: Vec<f64> =
            rates.iter().enumerate().filter(|(j, r)| *j != i && r.0.as_ref() == Some(map)).filter_map(|(_, r)| r.1).collect();
        if others.len() < 2 {
            continue;
        }
        others.sort_by(|a, b| a.total_cmp(b));
        let median = others[others.len() / 2];
        if median <= 0.0 {
            continue;
        }
        let dev = (rate - median) / median;
        let pct = format!("{:.0}", dev.abs() * 100.0);
        v.control = if dev.abs() <= 0.03 {
            (Tone::Good, trf!("Gleiche EXP wie die {} anderen Chars auf der Map", others.len()))
        } else if dev > 0.0 {
            // Seen in practice: a char with an EXP buff gets a constant extra share per kill.
            (Tone::Good, trf!("{} % mehr EXP als die anderen Chars auf der Map (EXP-Bonus)", pct))
        } else {
            (Tone::Warn, trf!("{} % weniger EXP als die anderen Chars auf der Map", pct))
        };
    }
}

/// Starts the engine on a thread of its own until `stop`; `done` answers once it has handed on
/// and saved what it closes on the way out (and hangs up if the thread dies), for the market
/// thread to stop only then (`market::after_engine`).
pub fn spawn(shared: Arc<Mutex<Shared>>, cfg: AppConfig, notifier: Option<Notifier>, repaint: impl Fn() + Send + 'static, stop: Arc<AtomicBool>, done: std::sync::mpsc::Sender<()>) {
    let kills = Arc::new(Mutex::new(KillShared::default()));
    std::thread::Builder::new()
        .name("grindwatch-engine".into())
        .spawn(move || {
            let engine = Engine::new(shared, cfg, kills.clone(), notifier);
            killwatch::spawn(kills, engine.grabber.share(), stop.clone());
            crate::frontfeed::spawn(engine.front.clone(), engine.grabber.share(), stop.clone());
            engine.run(repaint, stop);
            let _ = done.send(());
        })
        .expect("Engine-Thread");
}

/// How long a client may go without a full scan (see `SCAN_SETTLED_GAP`). Settled: in the
/// background (the window in front is where the player opens the inventory, a store, the
/// equipment window, read by the full scan), in the game under a name, on a confirmed map,
/// its HUD found by the reads of every tick (the classic look without HP lines and EXP strip is
/// not), nothing about it in doubt (no loading screen, no fade, no lost connection, no frozen
/// picture, no display problem), and busy as before: vending, or hunting with autohunt on where
/// the last full scan saw the toggles (`Engine::watch_toggles` looks at them every tick).
/// Never where a window lies over the toggles: the party window over them on four of the user's
/// clients (5.11.2026) lets the full scan see them only now and then, and each look counts. At
/// every 20 s, ThisIsAFK!'s autohunt was known only 68 min after a restart (at every ~7 s within
/// 2 min), and without it no loot counted and "keine EXP" was told while it hunted.
fn scan_gap(c: &Client, front: bool, frozen: bool) -> f64 {
    let settled = !front
        && !frozen
        && c.name.is_some()
        && !c.confirm
        && !c.loading
        && c.lobby.is_none()
        && c.display.is_none()
        && c.dim_since.is_none()
        && c.disconnected != Some(true)
        && c.hud_tick
        && c.map.is_some()
        && c.doubt.is_none()
        && (c.vending.is_some() || (c.autohunt == Some(AutoHunt::On) && c.sword_at.is_some()));
    if settled {
        SCAN_SETTLED_GAP
    } else {
        SCAN_MIN_GAP
    }
}

/// Since when the client's picture has not changed, once that is long enough to call it frozen.
fn frozen_since(wk: Option<&WinKills>, now: Instant) -> Option<Instant> {
    wk?.still_since.filter(|t| now.saturating_duration_since(*t).as_secs_f64() >= FROZEN_AFTER)
}

/// Since when the picture of a character with autohunt on stands still. Only then does a still
/// picture say something: a hunting character always moves. One leeching in a party, played by
/// hand or with autohunt off stands still on many maps where nothing moves, for as long as it
/// likes (V4nilla in Sograt Desert, 16.10.2026).
fn still_hunting(wk: Option<&WinKills>, autohunt: Option<AutoHunt>, now: Instant) -> Option<Instant> {
    frozen_since(wk, now).filter(|_| autohunt == Some(AutoHunt::On))
}

/// Whether a client's still picture is worth watching for the "connection lost" box: it hunts
/// (`still_hunting`), or its character's own vending shop is open (`Client::vending`): a shop's
/// client stands still by nature, and a lost connection takes the shop with it (the user,
/// 3.11.2026: "shops von grindwatch erkannt werden und da auch eine meldung bei DCs").
fn watched_still(autohunt: Option<AutoHunt>, vending: Option<f64>) -> bool {
    autohunt == Some(AutoHunt::On) || vending.is_some()
}

/// Since when the picture of a watched client (`watched_still`) stands still.
fn still_watched(wk: Option<&WinKills>, autohunt: Option<AutoHunt>, vending: Option<f64>, now: Instant) -> Option<Instant> {
    frozen_since(wk, now).filter(|_| watched_still(autohunt, vending))
}

/// Since when Windows counts a client's window as not responding, after this tick's answer
/// (`not_responding`): one answer in between starts it over.
fn hung_since(since: Option<Instant>, not_responding: bool, now: Instant) -> Option<Instant> {
    not_responding.then(|| since.unwrap_or(now))
}

/// Whether a client hangs: Windows has counted its window as not responding for `HUNG_AFTER`
/// seconds without a break, while autohunt ran (see `still_hunting`), in the game. Nothing of
/// the picture counts. A still one may be a character standing (V4nilla leeching in Sograt
/// Desert at Chris', 16.10.2026, version 1.3.53: "Client hängt" every time the party stood),
/// and one read from the visible screen may show another window lying over the game, a still
/// one or a moving one. Windows asks the window itself, covered or not.
fn hangs(hung_since: Option<Instant>, autohunt: Option<AutoHunt>, out_of_game: bool, now: Instant) -> bool {
    autohunt == Some(AutoHunt::On) && !out_of_game && hung_since.is_some_and(|t| now.saturating_duration_since(t).as_secs_f64() >= HUNG_AFTER)
}

/// Whether a hang (`hangs`, see there) has lasted long enough to be reported
/// (`HANG_TOLD_AFTER`). Its time counts from the moment Windows first said "not responding".
fn hang_told(hangs: bool, hung_since: Option<Instant>, now: Instant) -> bool {
    hangs && hung_since.is_some_and(|t| now.saturating_duration_since(t).as_secs_f64() >= HANG_TOLD_AFTER)
}

/// What a client's standstill is reported as: Some(true) the connection is lost (the box was
/// found on a hunting character's still picture, `boxed`), Some(false) the client hangs (see
/// `hangs`), None nothing.
fn standstill(boxed: bool, hangs: bool) -> Option<bool> {
    if boxed {
        Some(true)
    } else {
        hangs.then_some(false)
    }
}

/// One tick of a client's standstill watch (`frozen`: see `still_hunting`, `found`: the box,
/// `hangs`: see `hangs`): what to report (see `standstill`), once per standstill. `alerted` is
/// kept from tick to tick; it ends once the client answers again and its picture lives (see
/// `picture_live`).
fn standstill_alert(frozen: bool, found: Option<bool>, hangs: bool, alerted: &mut bool) -> Option<bool> {
    let lost = standstill(frozen && found == Some(true), hangs).filter(|_| !*alerted);
    if lost.is_some() {
        *alerted = true;
    } else if !hangs && picture_live(frozen, found) {
        *alerted = false;
    }
    lost
}

/// Whether this scan reads the middle of the picture for the "connection lost" box. A hunting
/// character's frozen picture is read at every scan until the box is found: it may come up only
/// after the picture stopped, and a read can fail. A lobby screen may stand still for good: it is
/// read once per standstill (a box coming up moves the picture). A box found is read again
/// whenever the picture moves, and after a read that missed it, until it is gone: the client
/// draws on behind it (Fiese_Hexe, 16.10.2026: the picture moved every one to three minutes for
/// five hours).
fn box_check(frozen: bool, hunting: bool, found: Option<bool>, misses: u8, lobby_look: bool) -> bool {
    match found {
        Some(true) => !frozen || misses > 0,
        None => frozen && hunting,
        Some(false) => frozen && hunting && !lobby_look,
    }
}

/// The "connection lost" box after this scan's read (`read`: Some(found), None: not read), and
/// the reads in a row that missed it. A picture that moves again ends a check without the box;
/// a box found ends only when `BOX_MISSES` reads in a row miss it, never by the picture moving.
fn box_after(frozen: bool, found: Option<bool>, read: Option<bool>, misses: u8) -> (Option<bool>, u8) {
    match (found, read) {
        (Some(true), Some(false)) if misses + 1 >= BOX_MISSES => (None, 0),
        (Some(true), Some(false)) => (Some(true), misses + 1),
        (Some(true), Some(true)) => (Some(true), 0),
        (Some(true), None) => (Some(true), misses),
        _ if !frozen => (None, 0),
        (_, Some(found)) => (Some(found), 0),
        (found, None) => (found, 0),
    }
}

/// The picture moves and no "connection lost" box stands on it: what it shows is news (the
/// autohunt icon), and a standstill after it is a new one. Behind the box the client may still
/// draw a little, but everything on it is from before the connection was lost.
fn picture_live(frozen: bool, found: Option<bool>) -> bool {
    !frozen && found != Some(true)
}

/// Kills of a character since it logged in on its client, and per hour over the same sliding
/// window as the EXP rate.
fn kill_view(c: &Client, now: f64) -> (Option<u64>, Option<f64>) {
    if c.kills_since.is_none() {
        return (None, None);
    }
    // From the EXP messages all of this measurement's (also from before it was clear that the
    // character shares EXP with nobody); from the bars its own kills as counted.
    let n = if c.kill_source == KillSource::Bars { c.kill_session } else { c.exp_session };
    (Some(n), kill_window(c, now).map(|(k, span)| k as f64 / span * 3600.0))
}

/// What the kills per hour rest on: the kills in the sliding window and the window's seconds,
/// once it is 90 seconds long.
fn kill_window(c: &Client, now: f64) -> Option<(usize, f64)> {
    let span = (now - c.kills_since?).min(RATE_WINDOW);
    let times = if c.kill_source == KillSource::Bars { &c.kill_times } else { &c.exp_times };
    (span >= 90.0).then(|| (times.iter().filter(|t| **t >= now - span).count(), span))
}

struct Engine {
    shared: Arc<Mutex<Shared>>,
    cfg: AppConfig,
    hunt_cfg: HuntConfig,
    grabber: Grabber,
    ocr: Option<platform::OcrHandle>,
    /// Why there is no OCR (German, for the notice).
    ocr_error: Option<String>,
    /// The data folder cannot be written: (folder, error).
    data_problem: Option<(String, String)>,
    parser: ExpParser,
    ptable: ExpTable,
    t0: Instant,
    wall0: chrono::DateTime<chrono::Local>,
    wins: Vec<GameWin>,
    clients: HashMap<isize, Client>,
    order: Vec<isize>,
    scan_cursor: usize,
    avatar_ver: u64,
    alerts: Vec<String>,
    ocr_left: u32,
    /// Searches for a character window left this tick (`UI_SEARCHES_PER_TICK`).
    ui_searches_left: u32,
    weight_log: WeightLog,
    weight_log_dirty: bool,
    /// Potions and converters used per character (`verbrauch.json`), and the forecasts against
    /// what then happened (`prognosen.json`, `prognose-protokoll.csv`).
    usage: grindwatch::verbrauch::UsageLog,
    usage_dirty: bool,
    forecasts: grindwatch::prognose::ForecastLog,
    /// Every character's level as far as the tracker saw it (`level-laeufe.json`), each finished
    /// one in `levelup-protokoll.csv`: the EXP counted against the table.
    level_runs: grindwatch::levelrun::LevelRuns,
    /// The frame rate of every client and its gaps (`debug/fps-protokoll.csv`), measured only on
    /// the PC that runs the market server, and there only on demand (`watch_fps`).
    fps: crate::fpswatch::FpsWatch,
    fps_on: bool,
    /// `debug/bildrate.flag` exists, and when that was last looked at.
    fps_flag: (bool, Option<f64>),
    /// The pace of every character's earlier hunts per map (`tempo-verlauf.json`).
    pace: grindwatch::pace::PaceLog,
    /// The EXP table against the battle log (`exp-tabelle-gelernt.json`), and the table in use:
    /// the configured one with the levels it lacks as learnt.
    needs: grindwatch::needbook::NeedBook,
    table: ExpTable,
    loot_log: LootLog,
    loot_log_dirty: bool,
    /// Maps known by their minimap (see `grindwatch::minimap`), and whether it changed.
    map_book: grindwatch::minimap::MapBook,
    map_book_dirty: bool,
    /// The player's own item prices, copied from the UI.
    book: PriceBook,
    /// All kills per character since the recording started, kept across restarts.
    kills_total: BTreeMap<String, KillTotal>,
    kills_total_dirty: bool,
    /// Kills and loot of every character on the map it farms, kept across restarts.
    stays: grindwatch::mapstay::Stays,
    /// Pieces of map values: kept for the own maps (EXP and kills, `maps-privat.json`) and sent
    /// to the market server while the player shares them.
    map_values: grindwatch::mapshare::Collector,
    /// A class read that its classes do not hold yet (saved with the logs).
    classes_dirty: bool,
    own_maps: grindwatch::mapshare::OwnMaps,
    own_maps_dirty: bool,
    /// When it is next checked who shares EXP with whom.
    next_share: f64,
    /// Debug: (client, until, frame number) while recording a burst of frames.
    burst: Option<(isize, f64, u32)>,
    prices: Prices,
    kills: Arc<Mutex<KillShared>>,
    /// Pictures of the game window in front, taken by a thread of their own, for the market
    /// reading (see `market_front`).
    front: Arc<Mutex<crate::frontfeed::FrontFeed>>,
    /// Notification state per character (death, autohunt, weight steps, cards), and the events
    /// of this tick, handed to the alerts and the Telegram thread in `publish`.
    watches: HashMap<String, CharWatch>,
    /// The characters' fights with mini bosses, for their sound (see `miniboss`).
    minibosses: grindwatch::miniboss::Fights,
    /// The characters in the leech mode, for their alarms (see `grindwatch::leech`).
    leeches: HashMap<String, grindwatch::leech::Watch>,
    events: Vec<NotifyEvent>,
    /// Incidents waiting for the client to show what they were (see `flush_events`), with when they came.
    held: Vec<(NotifyEvent, f64)>,
    /// The incidents' lines in the autohunt protocol, completed when they end.
    incident_rows: IncidentRows,
    notifier: Option<Notifier>,
    /// The version of the name book last checked for removed names (see `drop_removed_names`).
    names_version: u64,
    /// The version of the name book whose names the WoE sound's check last saw (`woesound`),
    /// `u64::MAX` before the first.
    woe_names_checked: u64,
    /// The storage run messages went out for: its deadline (engine time) and how far (1: window
    /// open, 2: last reminder); when the plan is next computed.
    plan_reminded: Option<(f64, u8)>,
    next_plan: f64,
    /// When the day's plan was handed to the UI for its picture.
    status_since: Option<f64>,
    /// Clients whose character select was considered for `debug/` this run, and the pictures
    /// saved (see `save_lobby`).
    lobby_tried: HashSet<isize>,
    lobby_saves: usize,
    /// "Connection lost" boxes kept this run (see `BOX_SAVES`).
    box_saves: usize,
    /// Pictures kept of character windows whose name could not be read, this run.
    name_saves: usize,
    /// Reports of unreadable names sent to the market server this run (`namereport::PER_RUN`).
    name_reports: usize,
    /// Reports of market reading without a store row sent this run (`marketreport::PER_RUN`).
    market_reports: usize,
    /// Reports of a map not read after a loading screen sent this run (`marketreport::PER_RUN`).
    map_reports: usize,
    /// Reports of loot without item messages sent this run (`marketreport::PER_RUN`).
    loot_reports: usize,
    /// Diagnostic pictures of moments taken for a lobby screen and of minutes out of the game
    /// sent this run (`DIAG_BLIPS`, `DIAG_OUTS`).
    diag_blips: usize,
    diag_outs: usize,
    /// Diagnostic pictures of farming without EXP sent this run (`DIAG_EXPS`).
    diag_exps: usize,
    /// Samples of the damage per second made this run (`DPS_PROBES`).
    dps_probes: usize,
    /// Reports of an interface drawn larger than 1:1 sent this run (`marketreport::PER_RUN`).
    display_reports: usize,
    /// The picture of the big character window `read_basic` took this tick: the reads of own
    /// casts in the same tick take it instead of a picture of their own.
    basic_shot: Option<(isize, f64, Rgba)>,
    /// The names the windows showed before the tracker restarted, still to be taken over
    /// (`windownames`), and when they were last saved.
    window_names: Vec<windownames::Entry>,
    window_names_saved: f64,
    /// Rows the windows had waiting for their map when the tracker closed (`market::HeldSaved`),
    /// still to be given back to their windows, and the rows waiting as last saved.
    held_saved: Vec<grindwatch::market::HeldSaved>,
    held_written: Vec<(isize, usize)>,
    /// Store windows per client window (market prices, see `market_scan`), and the tuning
    /// pictures of them saved in this run (with the last time).
    shops: HashMap<isize, grindwatch::market_ocr::ShopWatch>,
    shop_saves: (usize, f64),
    /// Test mode of the market reading is on, and when that was last looked at.
    market_test: (bool, Option<f64>),
    /// Client windows whose recording in the test mode began (see `market_scan`).
    market_testing: HashSet<isize>,
    /// Test mode: whole frames kept in this run (`marketrec::Meta::whole`), and the merchant
    /// whose store each client window showed last.
    whole_frames: (usize, HashMap<isize, String>),
}

/// Pictures of a character select saved per run, for tuning the lobby detection.
const LOBBY_SAVES: usize = 3;
/// "Connection lost" boxes kept per run in the market test mode (see `scan_client`).
const BOX_SAVES: usize = 5;
/// Tuning pictures of store windows per run (one a minute at most).
const SHOP_SAVES: usize = 10;
/// Whole frames the test mode keeps per run: one per store opened (about 4 MB each).
const WHOLE_FRAMES: usize = 300;
/// Diagnostic pictures (`diagreport`) per run: of moments a playing character's window was taken
/// for a lobby screen, and of minutes out of the game with words of no lobby screen.
const DIAG_BLIPS: usize = 4;
const DIAG_OUTS: usize = 2;
/// Diagnostic pictures per run of a character farming without EXP (`exp_report_due`).
const DIAG_EXPS: usize = 3;
/// A lobby picture counts as such a moment when the HUD was seen this shortly before, and goes
/// when the HUD is back within `DIAG_BACK_SECS` (a real lobby screen takes longer than
/// `lobby::START_SECS` and so never goes this way); out of the game this long, a picture goes.
const DIAG_HUD_SECS: f64 = 10.0;
const DIAG_BACK_SECS: f64 = 60.0;
const DIAG_OUT_SECS: f64 = 60.0;
/// The last line of a report to the market server that goes without its picture, because the
/// game window was read from the visible screen (`Grabber::screen_read`).
const SCREEN_NO_PICTURE: &str = "Kein Bild: dieses Spielfenster wird vom Bildschirm gelesen (keine Fensteraufnahme), ein Bild davon könnte andere Programme zeigen";

impl Engine {
    fn new(shared: Arc<Mutex<Shared>>, cfg: AppConfig, kills: Arc<Mutex<KillShared>>, notifier: Option<Notifier>) -> Self {
        platform::ocr_thread_init();
        let (ocr, ocr_error) = match platform::make_ocr(&cfg.ocr.language) {
            Ok(o) => (Some(o), None),
            Err(e) => (None, Some(e)),
        };
        let parser = ExpParser::new(&cfg.parser).unwrap_or_else(|_| ExpParser::new(&Default::default()).unwrap());
        let wall0 = shared.lock().unwrap().started_wall;
        let needs = grindwatch::needbook::NeedBook::load(&needs_path());
        let table = needs.complete(&cfg.base_exp_table);
        // Pieces with EXP the server would not take out of the pace history, and their EXP out of
        // the own map values (see `PaceLog::drop_implausible`).
        let mut pace = grindwatch::pace::PaceLog::load(&pace_path());
        let mut own_maps = full_map_names(grindwatch::mapshare::OwnMaps::load(&own_maps_path()), &own_maps_path(), |l| l.rename_maps(grindwatch::mapnames::canonical), |l, p| l.save(p));
        let dropped = pace.drop_implausible();
        if !dropped.is_empty() {
            for (char, map, q) in &dropped {
                own_maps.take_back(char, map, q.secs, q.exp);
            }
            let _ = pace.save(&pace_path());
            let _ = own_maps.save(&own_maps_path());
            pace.dirty = false;
        }
        let mut weight_log = full_map_names(WeightLog::load(&weight_log_path()), &weight_log_path(), |l| l.rename_maps(grindwatch::mapnames::canonical), |l, p| l.save(p));
        // Characters in pots mode: their storage base held the potions they had taken out, and
        // their drinking pulled the maps' rates down (once, see `WeightLog::without_pots`).
        if let Some(n) = &notifier {
            let cfg = n.state().cfg.clone();
            if weight_log.without_pots(|c| cfg.pots_active(c)) {
                let _ = weight_log.save(&weight_log_path());
            }
        }
        Self {
            hunt_cfg: cfg.hunt_cfg(),
            shared,
            cfg,
            grabber: Grabber::new(),
            ocr,
            ocr_error,
            data_problem: data_writable().err(),
            parser,
            ptable: pct_table(),
            t0: Instant::now(),
            wall0,
            wins: Vec::new(),
            clients: HashMap::new(),
            order: Vec::new(),
            scan_cursor: 0,
            avatar_ver: 1,
            alerts: Vec::new(),
            ocr_left: OCR_PER_TICK,
            ui_searches_left: UI_SEARCHES_PER_TICK,
            weight_log,
            weight_log_dirty: false,
            usage: grindwatch::verbrauch::UsageLog::load(&usage_path()),
            usage_dirty: false,
            forecasts: grindwatch::prognose::ForecastLog::load(&forecasts_path()),
            level_runs: grindwatch::levelrun::LevelRuns::load(&level_runs_path()),
            fps: crate::fpswatch::FpsWatch::new(),
            fps_on: false,
            fps_flag: (false, None),
            pace,
            needs,
            table,
            loot_log: full_map_names(load_loot_log(), &loot_log_path(), |l| l.rename_maps(grindwatch::mapnames::canonical), |l, p| l.save(p)),
            loot_log_dirty: false,
            map_book: load_map_book(),
            map_book_dirty: false,
            book: PriceBook::load(&prices_path()),
            kills_total: load_kill_totals(),
            kills_total_dirty: false,
            stays: grindwatch::mapstay::Stays::load(&stays_path()),
            map_values: grindwatch::mapshare::Collector::with_classes(grindwatch::config::load_json_or_keep(&classes_path())),
            classes_dirty: false,
            own_maps,
            own_maps_dirty: false,
            next_share: 0.0,
            burst: None,
            prices: Prices::embedded(),
            kills,
            front: Arc::new(Mutex::new(crate::frontfeed::FrontFeed::default())),
            watches: HashMap::new(),
            minibosses: grindwatch::miniboss::Fights::default(),
            leeches: HashMap::new(),
            held: Vec::new(),
            incident_rows: IncidentRows::new(incident_log_path()),
            events: Vec::new(),
            notifier,
            names_version: 0,
            woe_names_checked: u64::MAX,
            plan_reminded: None,
            next_plan: 0.0,
            status_since: None,
            lobby_tried: HashSet::new(),
            lobby_saves: 0,
            box_saves: 0,
            name_saves: 0,
            name_reports: 0,
            market_reports: 0,
            map_reports: 0,
            loot_reports: 0,
            diag_blips: 0,
            diag_outs: 0,
            diag_exps: 0,
            dps_probes: 0,
            display_reports: 0,
            basic_shot: None,
            window_names: windownames::load(&data_dir().join(windownames::FILE), chrono::Utc::now().timestamp()),
            window_names_saved: f64::NEG_INFINITY,
            held_saved: grindwatch::market::load_held(&data_dir().join(grindwatch::market::HELD_FILE), chrono::Utc::now().timestamp()),
            held_written: Vec::new(),
            shops: HashMap::new(),
            shop_saves: (0, -1e9),
            market_test: (false, None),
            market_testing: HashSet::new(),
            whole_frames: (0, HashMap::new()),
        }
    }

    /// Engine time as time of day ("14:32").
    fn clock(&self, t: f64) -> String {
        self.wall(t).format("%H:%M").to_string()
    }

    /// Engine time as the time of day.
    fn wall(&self, t: f64) -> chrono::DateTime<chrono::Local> {
        self.wall0 + chrono::Duration::milliseconds((t * 1000.0) as i64)
    }

    fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    fn run(mut self, repaint: impl Fn(), stop: Arc<AtomicBool>) {
        let mut next_enum = 0.0;
        let mut next_dump = 5.0;
        let mut next_report = 0.0;
        let mut next_mvp = 0.0;
        let mut next_weight_save = 60.0;
        let mut next_ocr_try = 30.0;
        let mut perf_report = perf::Reporter::new();
        // Where the reading stands, should it stand (`debug/stillstand.txt`, `grindwatch::stall`);
        // not in a test run on pictures.
        if !crate::grabber::pictures() {
            grindwatch::stall::watch(data_dir().join("debug").join("stillstand.txt"));
        }
        while !stop.load(Ordering::Relaxed) {
            let tick = Instant::now();
            perf::tick_started();
            grindwatch::stall::tick();
            let now = self.now();
            if now >= next_enum {
                grindwatch::stall::step("Fensterliste");
                self.enumerate();
                next_enum = now + 2.0;
            }
            grindwatch::stall::step("Befehle des Fensters");
            // "Alle Daten löschen": everything this PC recorded (Zeny, every map, weight, the own
            // map values, the kill totals of every character). The market's data on the server
            // stays; it is not the player's.
            if std::mem::take(&mut self.shared.lock().unwrap().reset_zeny_total) {
                self.loot_log.reset_all();
                self.weight_log.reset_all();
                self.own_maps.reset_all();
                self.usage.reset_all();
                self.forecasts.reset_all();
                self.level_runs.reset_all();
                self.pace.reset_all();
                self.needs.reset_all();
                self.table = self.cfg.base_exp_table.clone();
                // The clients hold their totals too and would write them back with the next
                // tick: they start at 0 as well, and so do the kills and kills per hour of the
                // running measurement.
                self.kills_total.clear();
                self.kills_total_dirty = false;
                self.stays.reset_all();
                save_later(stays_path(), &self.stays);
                self.stays.dirty = false;
                for c in self.clients.values_mut() {
                    c.reset_kill_totals();
                    c.restart_kills();
                }
                save_later(loot_log_path(), &self.loot_log);
                save_later(weight_log_path(), &self.weight_log);
                save_later(own_maps_path(), &self.own_maps);
                save_later(usage_path(), &self.usage);
                save_later(forecasts_path(), &self.forecasts);
                self.forecasts.dirty = false;
                save_later(level_runs_path(), &self.level_runs);
                self.level_runs.dirty = false;
                save_later(pace_path(), &self.pace);
                self.pace.dirty = false;
                save_later(needs_path(), &self.needs);
                self.needs.dirty = false;
                save_later(kills_path(), &self.kills_total);
            }
            let reset_map = self.shared.lock().unwrap().reset_map.take();
            if let Some(map) = reset_map {
                self.loot_log.reset_map(&map);
                self.weight_log.reset_map(&map);
                self.own_maps.reset_map(&map);
                save_later(loot_log_path(), &self.loot_log);
                save_later(weight_log_path(), &self.weight_log);
                save_later(own_maps_path(), &self.own_maps);
            }
            if let Some(id) = self.shared.lock().unwrap().reset.take() {
                if let Some(c) = self.clients.get_mut(&id) {
                    c.stats.restart();
                    c.restart_kills();
                }
            }
            // The same for every character: this session's EXP/h, Kills, Kills/h and Zeny/h start
            // over, the totals and the per-map values keep running.
            if std::mem::take(&mut self.shared.lock().unwrap().reset_all) {
                for c in self.clients.values_mut() {
                    c.stats.restart();
                    c.restart_kills();
                }
            }
            grindwatch::stall::step("Markt im vorderen Fenster");
            self.market_front(now);
            grindwatch::stall::step("Vollbild");
            self.full_scan(now);
            grindwatch::stall::step("Spieler und Kill-Takt");
            self.note_player(now);
            self.kill_calm();
            grindwatch::stall::step("Markt im vorderen Fenster");
            self.market_front(self.now());
            self.ocr_left = OCR_PER_TICK;
            self.ui_searches_left = UI_SEARCHES_PER_TICK;
            // Rotate the starting client so the OCR budget is shared fairly.
            let mut ids = self.order.clone();
            if !ids.is_empty() {
                let k = (now / TICK.as_secs_f64()) as usize % ids.len();
                ids.rotate_left(k);
            }
            grindwatch::stall::step("EXP-Teilen");
            self.update_sharing(now);
            for id in ids {
                grindwatch::stall::step("Client lesen");
                self.update_client(id, now);
            }
            if now >= next_mvp {
                next_mvp = now + 10.0;
                self.mvp_reminders(now);
            }
            grindwatch::stall::step("Fensternamen und wartende Marktzeilen");
            self.save_window_names(now);
            self.save_held(false);
            self.watch_fps(now);
            // The test run reports every second, so a test ends once the tracker has read what
            // it waits for, however busy the PC is (not after a fixed time).
            if crate::grabber::pictures() && now >= next_report {
                next_report = now + 1.0;
                self.testlauf_report();
            }
            if now >= next_dump {
                next_dump = now + 3.0;
                grindwatch::stall::step("Schalterdateien prüfen");
                self.debug_dump();
                self.debug_burst_start(now);
                self.debug_killprobe_start();
            }
            self.debug_burst(now);
            grindwatch::stall::step("Daten für den Schreiber vorbereiten");
            if (self.weight_log_dirty || self.loot_log_dirty || self.kills_total_dirty || self.stays.dirty || self.map_book_dirty || self.own_maps_dirty || self.usage_dirty || self.forecasts.dirty || self.level_runs.dirty || self.pace.dirty || self.needs.dirty || self.classes_dirty) && now >= next_weight_save {
                next_weight_save = now + 60.0;
                if std::mem::take(&mut self.classes_dirty) {
                    save_later(classes_path(), &self.map_values.classes);
                }
                if std::mem::take(&mut self.own_maps_dirty) {
                    save_later(own_maps_path(), &self.own_maps);
                }
                if std::mem::take(&mut self.map_book_dirty) {
                    save_later(map_book_path(), &self.map_book);
                }
                if std::mem::take(&mut self.weight_log_dirty) {
                    save_later(weight_log_path(), &self.weight_log);
                }
                if std::mem::take(&mut self.usage_dirty) {
                    save_later(usage_path(), &self.usage);
                }
                if std::mem::take(&mut self.forecasts.dirty) {
                    save_later(forecasts_path(), &self.forecasts);
                }
                if std::mem::take(&mut self.level_runs.dirty) {
                    save_later(level_runs_path(), &self.level_runs);
                }
                if std::mem::take(&mut self.pace.dirty) {
                    save_later(pace_path(), &self.pace);
                }
                if std::mem::take(&mut self.needs.dirty) {
                    save_later(needs_path(), &self.needs);
                    // Levels the table lacks, as learnt so far.
                    self.table = self.needs.complete(&self.cfg.base_exp_table);
                }
                self.apply_loot_corrections();
                if std::mem::take(&mut self.loot_log_dirty) {
                    save_later(loot_log_path(), &self.loot_log);
                }
                if std::mem::take(&mut self.kills_total_dirty) {
                    save_later(kills_path(), &self.kills_total);
                }
                if std::mem::take(&mut self.stays.dirty) {
                    save_later(stays_path(), &self.stays);
                }
            }
            grindwatch::stall::step("Map-Werte");
            self.drop_removed_names(now);
            self.map_values.close(chrono::Utc::now().timestamp(), false);
            self.hand_on_pieces();
            grindwatch::stall::step("Anzeige füllen");
            self.publish(now);
            grindwatch::stall::step("Lagerplan");
            self.plan_storage(now);
            grindwatch::stall::step("Leistungszeile");
            perf_report.tick();
            grindwatch::stall::step("Fenster wecken");
            repaint();
            if self.ocr.is_none() && now >= next_ocr_try {
                // A language added in the Windows settings meanwhile brings its OCR.
                next_ocr_try = now + 30.0;
                grindwatch::stall::step("Texterkennung anlegen");
                match platform::make_ocr(&self.cfg.ocr.language) {
                    Ok(o) => (self.ocr, self.ocr_error) = (Some(o), None),
                    Err(e) => self.ocr_error = Some(e),
                }
            }
            // The rest of the tick; the game window in front is looked at for its open store
            // meanwhile (`market_front` decides by its own gap, so nothing else runs faster).
            while !stop.load(Ordering::Relaxed) {
                let left = TICK.saturating_sub(tick.elapsed());
                if left.is_zero() {
                    break;
                }
                grindwatch::stall::step("Pause bis zum nächsten Takt");
                std::thread::sleep(left.min(Duration::from_millis(50)));
                if tick.elapsed() < TICK {
                    let now = self.now();
                    grindwatch::stall::step("Markt im vorderen Fenster");
                    self.note_player(now);
                    self.market_front(now);
                }
            }
        }
        grindwatch::stall::done();
        // What the writer thread still has is written first (20 s at most); the saves below are
        // then written here, in their order.
        grindwatch::writer::finish(Duration::from_secs(20));
        // The open pieces of map values: into the own maps, and to the market thread, which saves
        // them for the next start.
        self.map_values.close(chrono::Utc::now().timestamp(), true);
        self.hand_on_pieces();
        // Stores open now: what they have complete goes out; rows waiting for the map are kept
        // for the next start (every update restarts the tracker).
        self.finish_market();
        self.save_held(true);
        if crate::grabber::pictures() {
            self.testlauf_report();
        }
        if self.classes_dirty {
            let _ = grindwatch::config::save_json(&classes_path(), &self.map_values.classes);
        }
        if self.own_maps_dirty {
            let _ = self.own_maps.save(&own_maps_path());
        }
        if self.level_runs.dirty {
            let _ = self.level_runs.save(&level_runs_path());
        }
        if self.pace.dirty {
            let _ = self.pace.save(&pace_path());
        }
        if self.needs.dirty {
            let _ = self.needs.save(&needs_path());
        }
    }

    /// The test run on pictures (`--testlauf`): what the tracker made of each window, for the
    /// tests of the program (`tests/market_exe.rs`), in `testlauf-ergebnis.json` in the data
    /// folder: the character, its level, map and autohunt, whether it counts as out of the game and
    /// how many pictures it took for a lobby screen, the EXP lines and kills counted, the pickups,
    /// HP, SP and weight, as the window would show them, the chat windows found and whether it is
    /// at the highest level. Every second while it runs, and at its end.
    fn testlauf_report(&self) {
        let clients: Vec<serde_json::Value> = self
            .order
            .iter()
            .enumerate()
            .filter_map(|(i, id)| Some((i, self.clients.get(id)?)))
            .map(|(i, c)| {
                let st = &c.stats;
                serde_json::json!({
                    "window": i + 1,
                    "name": c.name,
                    "level": c.level,
                    "map": c.map,
                    "autohunt": c.autohunt.map(|a| a == AutoHunt::On),
                    "out_of_game": c.out_of_game(),
                    "lobby_pictures": c.lobby_pictures,
                    "exp_lines": st.rt.session.lines,
                    "base_exp": st.rt.session.base,
                    "job_exp": st.rt.session.job,
                    "kills": c.exp_session.max(c.kill_session),
                    "loot": st.loot.iter().map(|(item, (n, _))| serde_json::json!([item, n])).collect::<Vec<_>>(),
                    "hp": c.hp.map(|v| [v.cur, v.max]),
                    "sp": c.sp.map(|v| [v.cur, v.max]),
                    "weight": c.weight.map(|(cur, max, _)| [cur, max]),
                    "chat_windows": c.chats.wins.iter().map(|w| serde_json::json!([w.rect.0, w.rect.1, w.rect.2, w.rect.3])).collect::<Vec<_>>(),
                    "max_level": c.max_level,
                })
            })
            .collect();
        let _ = std::fs::write(data_dir().join("testlauf-ergebnis.json"), serde_json::to_string_pretty(&clients).unwrap_or_default());
    }

    /// The frame rate of every client (`fpswatch`): the pictures each showed since the last tick.
    /// Only where the market server runs (the author's PC), and there only while
    /// `debug/bildrate.flag` exists (looked for every few seconds); the players' trackers measure
    /// nothing. Measuring takes every picture of every client from the graphics card the moment it
    /// is shown, ~60 a second each, ~540 with 9 clients, where the reading takes one only when it
    /// reads. Before the PC went off on 24. and 27.10.2026 the clients' pictures had stopped for
    /// minutes; the user: "alles drosseln" (28.10.2026).
    fn watch_fps(&mut self, now: f64) {
        if self.fps_flag.1.is_none_or(|t: f64| now - t >= 5.0) {
            self.fps_flag = (data_dir().join("debug").join("bildrate.flag").exists(), Some(now));
        }
        let on = self.fps_flag.0 && grindwatch::market::server_running();
        if on != self.fps_on {
            self.fps_on = on;
            self.grabber.set_measure(on);
            perf::set_timeline(on);
            self.fps = crate::fpswatch::FpsWatch::new();
        }
        if !on {
            return;
        }
        let batches = self.grabber.frame_times();
        let ids: Vec<isize> = batches.iter().map(|b| b.hwnd).collect();
        let shares = self.grabber.visible_shares(&ids);
        let clients = &self.clients;
        self.fps.tick(batches, &shares, |id| {
            clients.get(&id).map_or_else(Default::default, |c| crate::fpswatch::Who { name: c.name.clone(), map: c.map.clone() })
        });
    }

    /// Closed pieces of map values: their EXP and kills into the own maps, and all of them to the
    /// market thread (which drops them unless the player shares map values).
    fn hand_on_pieces(&mut self) {
        let pieces = self.map_values.take();
        if pieces.is_empty() {
            return;
        }
        for (name, p) in &pieces {
            self.own_maps.add(name, p);
            self.pace.add(name, p);
        }
        self.own_maps_dirty = true;
        grindwatch::market::map_pieces(pieces);
    }

    fn enumerate(&mut self) {
        let now = self.now();
        self.wins = self.grabber.windows();
        // A client window that vanished while its character hunted (crash or closed).
        for (id, c) in &self.clients {
            // Closed from a lobby screen: on purpose, the character was not hunting.
            if c.out_of_game() {
                continue;
            }
            if let (false, Some(n)) = (self.wins.iter().any(|w| w.id == *id), &c.name) {
                if let Some(w) = self.watches.get_mut(n) {
                    w.gone(now);
                }
            }
        }
        self.clients.retain(|id, _| self.wins.iter().any(|w| w.id == *id));
        self.shops.retain(|id, _| self.wins.iter().any(|w| w.id == *id));
        for w in &self.wins {
            self.clients.entry(w.id).or_insert_with(|| Client { first_seen: now, ..Client::new(w.id) }).minimized = w.minimized;
            let unix = chrono::Utc::now().timestamp();
            let before = self.window_names.iter().find(|e| e.hwnd == w.id && e.fresh && (0..=MAP_RESTORE_SECS).contains(&(unix - e.saved))).map(|e| e.map.clone());
            if let (Some(c), Some(m)) = (self.clients.get_mut(&w.id), before) {
                if c.map.is_none() && c.map_before.is_none() && c.map_reads.is_empty() {
                    c.map_before = Some(m);
                }
            }
            if let Some(i) = self.held_saved.iter().position(|h| h.hwnd == w.id) {
                let h = self.held_saved.remove(i);
                if let Some(c) = self.clients.get_mut(&w.id) {
                    let n = h.rows.len();
                    c.market_held.add_saved(h.rows, now, chrono::Utc::now().timestamp());
                    c.restored_char = Some(h.char.clone());
                    c.market_drops.push(format!("Nach dem Neustart: {n} Zeilen, die auf die Map gewartet haben, übernommen ({})", h.char.as_deref().unwrap_or("Char unbekannt")));
                }
            }
            // Where the game lies, for the item pictures of the market (once per window).
            grindwatch::itemicons::hint_window(w.id);
        }
        self.order = self.wins.iter().map(|w| w.id).collect();
    }

    fn grab(&mut self, id: isize, x: i32, y: i32, w: u32, h: u32) -> Option<Rgba> {
        let _at = grindwatch::stall::enter("Bild holen");
        perf::timed(Stage::Grabs, || self.grabber.grab(id, x, y, w, h))
    }

    /// Looks at the pixels of window `id` for the game's UI scaling (`uiscale::detect_held`) when
    /// it is due, and switches how the grabber reads the window: a stretch where none was at once
    /// (until then nothing of it could be read), another stretch or none again only when seen
    /// twice in a row. Never a stretch where none was when the game's own text in the very
    /// picture reads 1:1 (`lobby::drawn_one_to_one`), and only when seen twice in a row while the
    /// name was read a moment ago (`stretch_in_doubt`); one taken so goes again at the first look
    /// that tells none while nothing was read with it (`stretch_unproven`). Every `STRETCH_HOLDS`
    /// seconds while the verdict holds and the readers found
    /// the HUD with it, `STRETCH_UNREAD` while they have not, `STRETCH_AGAIN` while a new one
    /// waits, `STRETCH_UNKNOWN` while the picture tells nothing (white, black, a loading screen
    /// right after the HUD was read).
    fn check_stretch(&mut self, id: isize, now: f64) {
        let Some(c) = self.clients.get(&id).filter(|c| now >= c.stretch_check_at && !c.minimized) else {
            return;
        };
        if stretch_look_waits(c, now) {
            if let Some(c) = self.clients.get_mut(&id) {
                c.stretch_check_at = now + STRETCH_UNKNOWN;
            }
            return;
        }
        let t = Instant::now();
        let (verdict, raw) = self.grabber.detect_stretch(id).map_or((None, None), |(v, f)| (Some(v), Some(f)));
        // A stretch where the window has none, but the game's own text in the very picture reads
        // 1:1: it is drawn 1:1, a dark picture fooled the fit (02.12.2026, `STRETCH_DOUBT`).
        let fresh = matches!(verdict, Some(grindwatch::uiscale::Verdict::Stretched { .. })) && self.clients.get(&id).is_some_and(|c| c.stretch.is_none());
        let refuted = fresh && raw.as_ref().is_some_and(lobby::drawn_one_to_one);
        drop(raw);
        perf::add(Stage::FullScan, t.elapsed());
        if refuted && self.market_test.0 {
            let percent = match &verdict {
                Some(grindwatch::uiscale::Verdict::Stretched { stretch, .. }) => stretch.percent(),
                _ => 0,
            };
            let name = self.clients.get(&id).and_then(|c| c.name.clone()).unwrap_or_else(|| "?".into());
            let line = format!("{}  {}  UI-Skalierung {} % laut Bild verworfen: die Schrift des Spiels liest sich 1:1\r\n", chrono::Local::now().format("%d.%m. %H:%M:%S"), name, percent);
            debug_line_later("lobby-protokoll.txt", line);
        }
        // The pixels tell no stretch: perhaps another window of this PC does (the window's size
        // as captured, since it has no stretch then).
        let borrowed = match (&verdict, self.win(id), self.clients.get(&id)) {
            (Some(grindwatch::uiscale::Verdict::Plain { .. } | grindwatch::uiscale::Verdict::Unknown), Some(w), Some(c)) => {
                borrowed_stretch(c, (w.w, w.h), self.clients.iter().filter(|(o, _)| **o != id), now)
            }
            _ => None,
        };
        let Some(c) = self.clients.get_mut(&id) else { return };
        if refuted {
            c.stretch_refuted = (c.stretch_refuted.0 + 1, now);
        }
        let seen = match verdict {
            Some(grindwatch::uiscale::Verdict::Stretched { stretch, .. }) if !refuted => Some(stretch),
            Some(grindwatch::uiscale::Verdict::Stretched { .. }) => None,
            _ if borrowed.is_some() => borrowed.map(|(s, _)| s),
            Some(grindwatch::uiscale::Verdict::Plain { .. }) => None,
            _ => {
                c.stretch_check_at = now + STRETCH_UNKNOWN;
                return;
            }
        };
        if seen == c.stretch {
            // Told by its own pixels now (or none at all).
            c.stretch_borrowed = false;
            c.stretch_seen = None;
            c.stretch_check_at = now + stretch_holds_for(c);
            return;
        }
        // Taken over, and the readers read the name with it: the pixels alone do not count.
        if seen.is_none() && borrowed_holds(c, now) {
            c.stretch_seen = None;
            c.stretch_check_at = now + stretch_holds_for(c);
            return;
        }
        // Taken in doubt, and nothing read with it: the pixels telling none put it right at once.
        let unproven = seen.is_none() && stretch_unproven(c, now);
        if c.stretch.is_some() && !unproven && !matches!(c.stretch_seen, Some((s, _)) if s == seen) {
            c.stretch_seen = Some((seen, 1));
            c.stretch_check_at = now + STRETCH_AGAIN;
            return;
        }
        // One where none was while the name read 1:1 a moment ago: told twice in a row first.
        let doubt = borrowed.is_none() && stretch_in_doubt(c, now);
        if doubt && !matches!((c.stretch_seen, seen), (Some((Some(s), _)), Some(n)) if same_setting(s, n)) {
            c.stretch_seen = Some((seen, 1));
            c.stretch_check_at = now + STRETCH_AGAIN;
            return;
        }
        let before = c.stretch;
        // One taken over that the readers found nothing with: not again for a while.
        if seen.is_none() && c.stretch_borrowed {
            c.stretch_borrow_at = now + STRETCH_BORROW_AGAIN;
        }
        c.stretch_borrowed = borrowed.is_some();
        c.stretch_doubt = doubt;
        let next = if doubt { STRETCH_AGAIN } else { STRETCH_UNREAD };
        (c.stretch, c.stretch_since, c.stretch_seen, c.stretch_check_at) = (seen, now, None, now + next);
        // Places found in the picture of the other size are gone.
        (c.basic_at, c.inv_at, c.win_at, c.header_fp) = (None, None, (0, 0), None);
        c.chats = Default::default();
        self.grabber.set_stretch(id, seen);
        self.wins = self.grabber.windows();
        let from = borrowed.map_or(String::new(), |(_, other)| {
            let slot = self.order.iter().position(|o| *o == other).map_or("?".to_string(), |i| (i + 1).to_string());
            format!(" (von Client {slot} übernommen, dieses Bild allein sagt sie nicht: alle Clients des PCs haben dieselbe Einstellung)")
        });
        let text = match (seen, before) {
            (Some(s), _) => format!(
                "UI-Skalierung des Spiels {} %{from}: es zeichnet {} x {} und zieht das auf {} x {}, jedes Bild wird vor dem Lesen zurückgerechnet",
                s.percent(),
                s.inner.0,
                s.inner.1,
                s.outer.0,
                s.outer.1
            ),
            (None, Some(b)) => format!("UI-Skalierung des Spiels wieder 100 % (vorher {} %)", b.percent()),
            (None, None) => return,
        };
        self.name_log(id, text, now);
    }

    fn win(&self, id: isize) -> Option<GameWin> {
        self.wins.iter().find(|w| w.id == id).cloned()
    }

    /// The character's coordinates under the minimap and the map's size its arrow tells (see
    /// `minimap::map_side`), from the small part of the window's picture where the full scans last
    /// found the minimap (`Client::minimap_at`, for a picture of `size`).
    fn read_minimap(&mut self, id: isize, size: (u32, u32)) -> (Option<(u16, u16)>, Option<f32>) {
        let Some((at_size, at)) = self.clients.get(&id).and_then(|c| c.minimap_at) else { return (None, None) };
        if at_size != size {
            return (None, None);
        }
        let (w, h) = grindwatch::minimap::READ_AREA;
        let Some(part) = self.grab(id, at.0 as i32, at.1 as i32, w, h) else { return (None, None) };
        let pos = grindwatch::minimap::position(&part, (0, 0));
        (pos, pos.and_then(|p| grindwatch::minimap::map_side(&part, (0, 0), p)))
    }

    /// The autohunt toggles of window `id` when the corner left of the minimap shows none: where
    /// they were found before, else anywhere in `frame` (`hud::toggles_anywhere`, ~30 ms), never
    /// in a part that shows another window: of 871 saved pictures, the 24 with toggles found away
    /// from the corner were read from the screen and showed another client's there. None looked
    /// for in a fade or a loading screen. The whole picture is searched when `search` says so (no
    /// other part of the HUD to be seen), else at most every `TOGGLES_SEARCH_EVERY` seconds: the
    /// player may put them anywhere in the Zero look too (Zantetzu's next to his hotkey bar, at
    /// x 523: "Autohunt: nicht gesehen" on 18.10.2026, the toggles only looked for while no HUD
    /// was to be seen).
    /// Whether the client's classic Basic Information window stands readable where it was found
    /// (`basicinfo::shown_at`): the game, though the picture shows no other part of the HUD.
    fn basic_window_shown(&self, id: isize, frame: &Rgba) -> bool {
        self.clients.get(&id).and_then(|c| c.basic_at).is_some_and(|at| grindwatch::basicinfo::shown_at(frame, at))
    }

    fn toggles_elsewhere(&mut self, id: isize, frame: &Rgba, search: bool, now: f64) -> Option<hud::AutoHuntIcon> {
        if hud::is_fade(frame) || hud::loading_bar(frame).is_some() {
            return None;
        }
        let size = (frame.w, frame.h);
        let c = self.clients.get(&id)?;
        let at = c.toggles_at.filter(|(sz, _)| *sz == size).map(|(_, at)| at);
        let search = search || now >= c.toggles_search_at;
        let found = at
            .and_then(|at| hud::toggles_near(frame, at))
            .or_else(|| search.then(|| hud::toggles_anywhere(frame)).flatten())
            .filter(|t| !self.grabber.foreign(id, t.x as i32, t.y as i32, t.size * 3, t.size));
        if let Some(c) = self.clients.get_mut(&id) {
            match found {
                Some(t) => c.toggles_at = Some((size, (t.x, t.y))),
                None if search => c.toggles_search_at = now + TOGGLES_SEARCH_EVERY,
                None => {}
            }
        }
        found
    }

    /// The diagnostic pictures around the out-of-game detection of window `id` (`diagreport`).
    /// The first picture taken for a lobby or loading screen within `DIAG_HUD_SECS` of the HUD
    /// while the character is known is kept; when the HUD is back within `DIAG_BACK_SECS` and the
    /// out-of-game state never began, it goes (`REASON_BLIP`): what hid every part of the HUD
    /// there. Out of the game for `DIAG_OUT_SECS` with the screen's words telling no lobby screen
    /// and nothing a login shows: one picture of it (`REASON_OUT`).
    fn diagnose_lobby(&mut self, id: isize, frame: &Rgba, lobby_look: bool, step: LobbyStep, lobby_text: Option<&str>, now: f64) {
        let slot = self.order.iter().position(|o| *o == id).unwrap_or(0) + 1;
        let (clients, screen_read) = (self.clients.len(), self.grabber.screen_read(id));
        let Some(c) = self.clients.get_mut(&id) else { return };
        if step == LobbyStep::Entered {
            // Out of the game for good: perhaps a real lobby screen, never sent this way.
            c.diag_blip = None;
        }
        let mut send = None;
        if lobby_look {
            if c.name.is_some() && c.lobby.is_none() && c.diag_blip.is_none() && now - c.diag_game_at <= DIAG_HUD_SECS && self.diag_blips < DIAG_BLIPS {
                c.diag_blip = Some((now, frame.clone(), diag_state(c, slot, clients, screen_read, now)));
            }
            let words = match (lobby_text, c.lobby) {
                (Some(text), Some((Lobby::Unknown, since))) if now - since >= DIAG_OUT_SECS && lobby::classify(text) == Lobby::Unknown && !lobby::private_text(text) => Some(text),
                _ => None,
            };
            if let (Some(text), false, true) = (words, c.diag_out_sent, self.diag_outs < DIAG_OUTS) {
                c.diag_out_sent = true;
                self.diag_outs += 1;
                let mut lines = diag_state(c, slot, clients, screen_read, now);
                let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
                lines.push(format!("Texte in der Bildmitte (OCR): {}", if text.is_empty() { "keine" } else { text.as_str() }));
                send = Some((grindwatch::diagreport::REASON_OUT, frame.clone(), lines));
            }
        } else if !c.loading {
            c.diag_game_at = now;
            c.diag_out_sent = false;
            if let Some((t, picture, mut lines)) = c.diag_blip.take() {
                if now - t <= DIAG_BACK_SECS && self.diag_blips < DIAG_BLIPS {
                    self.diag_blips += 1;
                    lines.push(format!("Wieder im Spiel nach {:.0} s", now - t));
                    send = Some((grindwatch::diagreport::REASON_BLIP, picture, lines));
                }
            }
        }
        if let Some((reason, picture, lines)) = send {
            diag_queue(slot, screen_read, reason, picture, lines);
        }
    }

    /// Whether the last picture of window `id` was read from the visible screen with another
    /// window in front of the game somewhere in it (`Grabber::foreign` over the whole client
    /// area). Such a picture is never kept: it may show another program.
    fn shows_other(&self, id: isize) -> bool {
        self.win(id).is_some_and(|w| self.grabber.foreign(id, 0, 0, w.w, w.h))
    }

    fn ocr_lines(&mut self, img: &Rgba, scale: u32, dark_text: Option<bool>) -> Option<Vec<TextLine>> {
        let o = self.ocr.as_mut()?;
        let _at = grindwatch::stall::enter("Texterkennung");
        let (g, f) = prepare_for_ocr_ex(img, scale, true, o.max_dim, dark_text);
        o.engine.recognize_lines(&g).ok().map(|v| to_native(v, f))
    }

    /// The arrows of the character, counted on its shortcut bars (the skill bar and the quick
    /// slots, see `hotbar`): every cell with a count is read like an inventory slot, and the
    /// cells whose picture is an arrow icon are the arrow slots. Running out is told like the
    /// converters: once when they last less than an hour, once when they are gone, again after
    /// new ones came in. Only while the header shows the character (no switch under way).
    fn arrows_scan(&mut self, id: isize, frame: &Rgba, now: f64) {
        use grindwatch::hotbar;
        let Some(c) = self.clients.get_mut(&id) else { return };
        let Some(name) = c.name.clone().filter(|_| c.switch.is_none()) else { return };
        let cells = hotbar::cells(frame);
        let mut reads = Vec::new();
        for slot in hotbar::read(frame, &cells) {
            // A slot already known as arrows keeps its name; a new one is tried against the
            // arrow icons of the client (read in the background the first time).
            let known = c.arrows.items().into_iter().find(|(sig, ..)| grindwatch::pots::same(sig, &slot.sig)).map(|(_, n, ..)| n);
            let Some(arrow) = known.or_else(|| hotbar::arrow_in(frame, cells[slot.index])) else { continue };
            reads.push(hotbar::ArrowRead { sig: slot.sig, name: arrow, count: slot.count, icon: slot.icon });
        }
        let hunting = c.autohunt == Some(AutoHunt::On) && !c.out_of_game();
        c.arrows.observe(now, &reads, !cells.is_empty(), hunting);
        let Some((count, rate, _)) = c.arrows.stock(now) else { return };
        let left = rate.filter(|r| *r > 0.0).map(|r| count as f64 / r * 3600.0);
        let stage = conv_stage(count, left);
        if stage > c.arrow_stage && c.uses_supplies(now) {
            c.arrow_stage = stage;
            self.events.push(NotifyEvent { char: name, what: What::Arrows { count, left }, map: c.map_shown(now).cloned(), at: now, cause: None, since: None });
        } else if stage == 0 && left.is_none_or(|l| l > 2.0 * POTS_LOW) {
            c.arrow_stage = 0;
        }
    }

    /// OCR of a whole client picture in tiles the OCR takes at scale 2, overlapping so a window
    /// cut by one tile is whole in the next; lines in frame pixels, doubles of the overlap once.
    fn ocr_tiles(&mut self, frame: &Rgba, dark: bool) -> Vec<TextLine> {
        let max_dim = self.ocr.as_ref().map_or(2600, |o| o.max_dim);
        let tile = (max_dim / 2).saturating_sub(24).clamp(400, 1300);
        let overlap = 320u32.min(tile / 2);
        let starts = |total: u32| -> Vec<u32> {
            if total <= tile {
                return vec![0];
            }
            let mut v: Vec<u32> = (0..).map(|i| i * (tile - overlap)).take_while(|p| p + tile < total).collect();
            v.push(total - tile);
            v
        };
        let mut out: Vec<TextLine> = Vec::new();
        for y in starts(frame.h) {
            for x in starts(frame.w) {
                let crop = frame.crop(x as i32, y as i32, tile.min(frame.w - x), tile.min(frame.h - y));
                for l in self.ocr_lines(&crop, 2, Some(dark)).unwrap_or_default() {
                    let l = TextLine { x: l.x + x as f32, y: l.y + y as f32, ..l };
                    if !out.iter().any(|o| o.text == l.text && (o.x - l.x).abs() < 6.0 && (o.y - l.y).abs() < 6.0) {
                        out.push(l);
                    }
                }
            }
        }
        out
    }

    /// The words in the middle of a lobby screen, read at most every `lobby::OCR_EVERY` seconds
    /// once the HUD has been missing for two scans in a row (a single odd frame gets no OCR).
    /// Dialogs have dark text on light ground, pictures light text, so the reads take turns;
    /// unchanged pixels read both ways need no further read. A big OCR read takes its time, so
    /// once the screen is known (or a few reads told nothing) it is read only now and then: a
    /// client stays on a lobby screen until it logs in.
    /// Returns the fingerprint of the area read, and the text when it was read now.
    fn lobby_text(&mut self, id: isize, frame: &Rgba, now: f64) -> (u64, Option<String>) {
        let (x, y, w, h) = lobby::ocr_area(frame.w, frame.h);
        let crop = frame.crop(x, y, w, h);
        let fp = crop.fingerprint();
        let Some(c) = self.clients.get_mut(&id) else { return (fp, None) };
        if c.lobby_seen.is_none() || now < c.lobby_next_ocr {
            return (fp, None);
        }
        let reads = match c.lobby_fp {
            Some((f, n)) if f == fp => n,
            _ => 0,
        };
        if reads >= 2 {
            return (fp, None);
        }
        c.lobby_reads += 1;
        let settled = c.lobby_kind != Lobby::Unknown || c.lobby_reads >= 4;
        c.lobby_next_ocr = now + if settled { lobby::OCR_SETTLED } else { lobby::OCR_EVERY };
        c.lobby_fp = Some((fp, reads + 1));
        let t = Instant::now();
        let lines = self.ocr_lines(&crop, lobby::OCR_SCALE, Some(reads % 2 == 0));
        // Full-scan OCR, like the map label.
        perf::add(Stage::OcrMap, t.elapsed());
        (fp, lines.map(|l| l.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join("\n")))
    }

    /// Saves one character select per client and run (at most `LOBBY_SAVES`) with its OCR text
    /// to `debug/lobby_<time>_<window>.png/.txt`, to tune the detection later. The caller has
    /// checked the words of the middle (`text`); the whole picture is read once more, both text
    /// polarities, and nothing is saved when any of it may be login data or cannot be read, or
    /// when another window lies in front (`shows_other`; a later look may be free).
    fn save_lobby(&mut self, id: isize, frame: &Rgba, text: &str) {
        if self.shows_other(id) {
            return;
        }
        self.lobby_tried.insert(id);
        let mut all = String::new();
        for dark in [true, false] {
            let Some(lines) = self.ocr_lines(frame, 1, Some(dark)) else { return };
            let words = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
            if lobby::private_text(&words) {
                return;
            }
            all.push_str(&format!("\n\n-- ganzes Bild, {} --\n{}", if dark { "dunkle Schrift" } else { "helle Schrift" }, words));
        }
        self.lobby_saves += 1;
        let win = self.order.iter().position(|o| *o == id).unwrap_or(0);
        let stem = format!("lobby_{}_{}", chrono::Local::now().format("%H%M%S"), win);
        let dir = data_dir().join("debug");
        let (frame, text) = (frame.clone(), format!("-- Mitte (Erkennung) --\n{}{}", text, all));
        // A full PNG takes a moment to write: not in the engine's tick.
        grindwatch::throttle::later(move || {
            let _ = std::fs::create_dir_all(&dir);
            let _ = save_png_rgba(&dir.join(format!("{stem}.png")), &frame);
            let _ = std::fs::write(dir.join(format!("{stem}.txt")), text);
        });
    }

    /// One client per tick gets a full frame: loading screen, chat box, map, autohunt, portrait.
    /// A client whose HUD the reads of every tick lost goes first.
    fn full_scan(&mut self, now: f64) {
        let urgent = self.order.iter().copied().find(|id| self.clients.get(id).is_some_and(|c| c.scan_now && !c.minimized));
        if let Some(id) = urgent {
            self.scan_client(id, now);
            return;
        }
        let front = platform::foreground();
        let n = self.order.len();
        for _ in 0..n {
            self.scan_cursor = (self.scan_cursor + 1) % n;
            let id = self.order[self.scan_cursor];
            let frozen = frozen_since(self.kills.lock().unwrap().wins.get(&id), Instant::now()).is_some();
            // The others keep the turn they had before: one full scan a tick goes round all clients
            // (with 9 every 6.75 s), the settled ones only leave their turns empty. At 4 s the
            // others took the turns the settled left (5.11.2026, 15:17: 70 full scans a minute
            // instead of 85, the unsettled read every 4 s instead of every 6.75 s).
            let gap = |c: &Client| {
                let gap = scan_gap(c, front == Some(id), frozen);
                if gap == SCAN_SETTLED_GAP {
                    gap
                } else {
                    gap.max(n as f64 * TICK.as_secs_f64())
                }
            };
            let due = self.clients.get(&id).map_or(false, |c| !c.minimized && now - c.last_scan >= gap(c));
            if due {
                self.scan_client(id, now);
                return;
            }
        }
    }

    /// A settled client (see `scan_gap`) gets its full scan only every 20 s: whether its autohunt
    /// went off or on is looked at every tick on the toggles alone (a part of about 100 x 50
    /// where the full scan found them). The other state there two ticks in a row brings the full
    /// scan now. Toggles not found there (the fade of a teleport darkens them for a moment, a
    /// window over them) call for nothing: a HUD gone for longer brings the scan by itself
    /// (`HUD_LOST_TICKS`), toggles gone for good the next full scan.
    fn watch_toggles(&mut self, id: isize, frozen: bool) {
        let front = platform::foreground() == Some(id);
        let Some(c) = self.clients.get(&id) else { return };
        let Some(at) = c.sword_at.filter(|_| scan_gap(c, front, frozen) == SCAN_SETTLED_GAP) else { return };
        let was = c.autohunt;
        let (x, y, w, h) = hud::toggles_area(at);
        let seen = self.grab(id, x as i32, y as i32, w, h).and_then(|part| hud::toggles_near(&part, (at.0 - x, at.1 - y))).map(|t| t.state);
        let Some(c) = self.clients.get_mut(&id) else { return };
        match seen {
            Some(state) if Some(state) != was => {
                c.sword_diff += 1;
                if c.sword_diff >= 2 {
                    c.sword_diff = 0;
                    c.scan_now = true;
                }
            }
            _ => c.sword_diff = 0,
        }
    }

    /// Tells the kill thread which windows can see no monster now: in a town (no monster spawns
    /// on one), out of the game or on a loading screen. It looks at them only every few seconds.
    fn kill_calm(&mut self) {
        let calm = self
            .clients
            .iter()
            .filter(|(_, c)| c.out_of_game() || c.loading || c.map.as_deref().is_some_and(grindwatch::mapnames::no_hunting))
            .map(|(id, _)| *id)
            .collect();
        // And which ones are on a WoE map, for the WoE sound (`woesound`).
        let woe = self
            .clients
            .iter()
            .filter(|(_, c)| !c.out_of_game() && !c.loading && c.map.as_deref().is_some_and(grindwatch::mapnames::is_siege))
            .map(|(id, _)| *id)
            .collect();
        {
            let mut k = self.kills.lock().unwrap();
            k.calm = calm;
            k.woe = woe;
        }
        // The characters of the players the WoE sound is not for (see `woesound`): the names of
        // the book and of the windows.
        {
            let s = self.shared.lock().unwrap();
            if self.woe_names_checked != s.names.version {
                self.woe_names_checked = s.names.version;
                grindwatch::woesound::note_names(s.names.names.iter().map(String::as_str));
            }
        }
        grindwatch::woesound::note_names(self.clients.values().filter_map(|c| c.name.as_deref()));
    }

    /// Key presses and mouse actions go to the window in front: on a game window they are the
    /// player's own doing there, so autohunt going off right then was clicked off by hand (see
    /// `CharWatch::player_input`). Only input of the last moment counts, the window in front may
    /// have changed since older input.
    fn note_player(&mut self, now: f64) {
        let Some(idle) = platform::input_idle_secs().filter(|s| *s <= PLAYER_INPUT_FRESH) else { return };
        let Some(name) = platform::foreground().and_then(|id| self.clients.get(&id)).and_then(|c| c.name.clone()) else { return };
        self.watches.entry(name.clone()).or_insert_with(|| CharWatch::new(&name)).player_input(now - idle);
    }

    /// The game window the player works in is looked at for stores far more often than the full
    /// scan comes round (with many clients every few seconds): a store opened for a moment is
    /// read too. Only the market part, and its OCR only when a window's pixels changed.
    /// First every picture the front feed took of it since (`frontfeed`): each change of its
    /// windows, an item window open for a tenth of a second too, read in the order taken.
    fn market_front(&mut self, now: f64) {
        let front = platform::foreground().filter(|id| self.clients.contains_key(id));
        // Pictures are taken while the market may be read there: a character in a town (stores
        // stand in towns) or one whose map is not known yet, in the game.
        let target = front.filter(|id| self.clients.get(id).is_some_and(|c| !c.minimized && c.lobby.is_none() && c.map.as_deref().map_or(true, grindwatch::mapnames::is_town)));
        // Ten pictures a second only at a store or in the Shop Search, and for a while after one
        // closed (walking the market, the next store opens a moment later).
        let fast = target.is_some_and(|id| self.shops.get(&id).is_some_and(|w| w.at_store()) || self.clients.get(&id).is_some_and(|c| now - c.market_store_at <= MARKET_TOUR_SECS));
        let dropped = {
            let mut f = self.front.lock().unwrap();
            f.target = target;
            f.fast = fast;
            std::mem::take(&mut f.dropped)
        };
        // The pictures waiting, oldest first, one at least and then for `MARKET_FRONT_BUDGET` at
        // most; the rest stay in the queue for the next look, in their order.
        let began = Instant::now();
        let mut read = Vec::new();
        loop {
            let Some(shot) = self.front.lock().unwrap().frames.pop_front() else { break };
            let t = shot.taken.saturating_duration_since(self.t0).as_secs_f64();
            let _client = perf::client(shot.id);
            let dur = self.market_scan(shot.id, &shot.frame, t);
            perf::add(Stage::OcrMap, dur);
            read.push(shot.id);
            if began.elapsed() >= MARKET_FRONT_BUDGET {
                break;
            }
        }
        for id in &read {
            if let Some(c) = self.clients.get_mut(id) {
                c.market_front_at = now;
                if dropped > 0 {
                    c.market_drops.push(format!("Bilder verworfen: {dropped} Bilder des Fensters, die Warteschlange war voll"));
                }
            }
        }
        let Some(id) = front else { return };
        if read.contains(&id) {
            return;
        }
        // The front feed takes pictures of this window: one that did not change at all brings no
        // shot, and there is nothing new to read in it either. Up to 1.3.273 the engine took a
        // whole picture of its own then, twice a second. Its own look only where the feed takes
        // none (a window read from the screen, which may show another program).
        if target == Some(id) && !self.grabber.screen_read(id) {
            return;
        }
        let _client = perf::client(id);
        let at_store = self.shops.get(&id).is_some_and(|w| w.at_store());
        let Some(c) = self.clients.get(&id) else { return };
        let gap = if at_store || now - c.market_store_at <= MARKET_TOUR_SECS {
            MARKET_FRONT_SHOP_GAP
        } else if c.map.as_deref().and_then(grindwatch::mapnames::canonical).is_some_and(|m| grindwatch::mapnames::is_town(&m)) {
            MARKET_FRONT_TOWN_GAP
        } else {
            MARKET_FRONT_GAP
        };
        let due = !c.minimized && now - c.last_scan >= gap && now - c.market_front_at >= gap;
        if !due {
            return;
        }
        let Some(w) = self.win(id) else { return };
        let Some(frame) = self.grab(id, 0, 0, w.w, w.h) else { return };
        if let Some(c) = self.clients.get_mut(&id) {
            c.market_front_at = now;
        }
        // The window the player works in leaves the game or comes back (a relog by hand): its
        // full scan comes now, not when its turn comes round (every 7 s or so with nine clients,
        // and leaving takes two scans 5 s apart; 16.10.2026: Fiese_Hexe's character select
        // showed in the row only after a while). A lobby screen has no store.
        let out = self.clients.get(&id).is_some_and(|c| c.lobby.is_some());
        let changed = if out {
            lobby::hud_visible(&frame) || self.toggles_elsewhere(id, &frame, true, now).is_some()
        } else {
            lobby::out_of_game(&frame) && hud::is_loading_screen(&frame) && self.toggles_elsewhere(id, &frame, true, now).is_none() && !self.basic_window_shown(id, &frame)
        };
        if changed {
            self.scan_client(id, now);
            return;
        }
        let dur = self.market_scan(id, &frame, now);
        perf::add(Stage::OcrMap, dur);
    }

    fn scan_client(&mut self, id: isize, now: f64) {
        if let Some(c) = self.clients.get_mut(&id) {
            c.scan_now = false;
        }
        // The game's UI scaling first: it decides the size every reader sees the window at.
        self.check_stretch(id, now);
        let Some(w) = self.win(id) else { return };
        let _client = perf::client(id);
        let scan_start = Instant::now();
        let known_maps: Vec<String> = self
            .clients
            .iter()
            .filter(|(o, _)| **o != id)
            .filter_map(|(_, oc)| oc.map.clone())
            .chain(self.loot_log.maps.keys().cloned())
            .chain(self.weight_log.maps.keys().cloned())
            .collect();
        let frame = self.grab(id, 0, 0, w.w, w.h);
        // Fullscreen and Windows display scaling make the picture unreadable: say so instead of
        // reading nothing (or a loading screen) from it. Windows' own report counts at once, the
        // pixels only when they keep saying it.
        let seen = frame.as_ref().and_then(display::inspect);
        // The EXP strip's label wider than 1:1 although no stretch is undone: the game's UI
        // scaling, not told by its pixels yet (a picture with little detail). Looked for again
        // at the next scan; never a reason to stop reading or to point at Windows, whose own
        // stretching `state` tells.
        let seen = match seen {
            Some(Problem::Stretched { .. }) => {
                if let Some(c) = self.clients.get_mut(&id) {
                    c.stretch_check_at = c.stretch_check_at.min(now);
                }
                None
            }
            other => other,
        };
        let state = window_state(id);
        // A game with its UI scaling on: once, pieces of the picture as it came go to the market
        // server (`display_report`), to see on the server PC that undoing it works there too.
        let scale = frame.as_ref().and_then(display::ui_scale);
        let due = self.display_reports < marketreport::PER_RUN && grindwatch::market::diagnostics() && self.clients.get(&id).is_some_and(|c| display_report_due(c, scale, now));
        if let (true, Some(f)) = (due, frame.as_ref()) {
            self.display_reports += 1;
            let slot = self.order.iter().position(|o| *o == id).unwrap_or(0) + 1;
            let from_screen = self.grabber.screen_read(id) || self.shows_other(id);
            let outer = self.clients.get(&id).and_then(|c| c.stretch).map_or((f.w, f.h), |s| s.outer);
            let raw = self.grabber.grab_raw(id, 0, 0, outer.0, outer.1);
            if let Some(c) = self.clients.get_mut(&id) {
                c.display_reported = true;
            }
            if let Some(c) = self.clients.get(&id) {
                grindwatch::market::market_report(display_report(c, slot, self.clients.len(), raw.as_ref().unwrap_or(f), scale, state, from_screen, now));
            }
        }
        if let Some(c) = self.clients.get_mut(&id) {
            let problem = state.and_then(|s| s.problem()).or_else(|| c.display_seen.update(now, seen));
            if let Some(p) = problem.filter(|_| c.display != problem) {
                let who = c.name.clone().unwrap_or_else(|| tr!("Ein Client").into());
                self.alerts.push(format!("{}: {}. {}", who, p.summary(), p.remedy()));
            }
            c.display = problem;
            if problem.is_some() {
                c.last_scan = now;
                c.loading = false;
                return;
            }
        }
        let Some(frame) = frame else { return };
        let no_hud = hud::is_loading_screen(&frame);
        // The autohunt toggles left of the minimap, else where the player put them: with no part
        // of the HUD there (the classic look has neither the HP lines nor the map box) they tell
        // the game is on, Zantetzu's hunting character showed "Nicht im Spiel" on 17.10.2026;
        // and they tell whether it hunts in either look.
        let toggles = match hud::find_autohunt_icon(&frame) {
            None => self.toggles_elsewhere(id, &frame, no_hud, now),
            corner => corner,
        };
        // Nor the classic Basic Information window where it stands: a dead character in a dark
        // map shows neither the toggles nor any of the Zero HUD (Zanstealzu, 15./16.11.2026).
        let loading = no_hud && toggles.is_none() && !self.basic_window_shown(id, &frame);
        // A picture the fade around a teleport dimmed (autohunt teleports all the time): the HUD
        // is in it, too dark for every check. It tells nothing, neither a lobby nor a loading
        // screen; the client is looked at again at the next tick, after the fade. Zantetzu's
        // hunting characters (17.10.2026) were taken out of the game by such pictures again and
        // again, and while every scan caught one, never named at all.
        let dim = loading && !hud::is_fade(&frame) && hud::dimmed(&frame);
        if let Some(c) = self.clients.get_mut(&id) {
            match (dim, c.dim_since) {
                (true, Some(since)) if now - since >= DIM_SKIP_SECS => {}
                (true, since) => {
                    c.dim_since = since.or(Some(now));
                    c.last_scan = now - SCAN_MIN_GAP;
                    return;
                }
                (false, _) => c.dim_since = None,
            }
        }
        // Out of the game (title, login, server list, character select): no part of the HUD,
        // and neither a loading screen nor the fade of a map change. Not while a stretch taken a
        // moment ago in doubt has let nothing be read yet: it hides the game, wrong as it may be.
        let lobby_look = loading && lobby::out_of_game(&frame) && !self.clients.get(&id).is_some_and(|c| stretch_unproven(c, now));
        // Back in the game, but the header has not shown who plays yet: nothing is read for the
        // character (a map or weight of another one would go into its logs).
        let confirming = self.clients.get(&id).map_or(false, |c| c.confirm);
        let (lobby_fp, lobby_text) = if lobby_look { self.lobby_text(id, &frame, now) } else { (0, None) };
        // OCR misreads depend on the scale, so the map name is read at alternating scales and
        // voted over the last reads; an unchanged label with a known map needs no new read.
        let scale = self.clients.get(&id).map_or(3, |c| [3, 4, 2][c.map_scan % 3]);
        let (known_fp, map_known) = self.clients.get(&id).map_or((None, false), |c| (c.map_fp, c.map.is_some() && c.map_reads.len() >= 3));
        let mut map_fp = known_fp;
        let mut ocr_dur = Duration::ZERO;
        let found_box = if loading || confirming { None } else { hud::map_label_box(&frame) };
        let size = (frame.w, frame.h);
        // Not found (the frame covered): the place it had in a picture of this size, read only
        // when the text there is a map of the game.
        let remembered = match (found_box, loading || confirming) {
            (None, false) => self.clients.get(&id).and_then(|c| c.label_at).filter(|(sz, _)| *sz == size).map(|(_, r)| r),
            _ => None,
        };
        let label = found_box.or(remembered);
        // The box not found: its text at the place the box always has, read exactly. Over
        // Prontera's light paving the box shows no dark fill and is not found, and after a
        // restart no place is remembered: on 16.10.2026 the shopping character's store rows
        // waited for the map from 15:57 on (5 of 19 pictures of the market found the box, the
        // usual place read 19).
        // Nor there: under the minimap where it was found (a picture with more above the game's).
        let minimap = grindwatch::minimap::locate(&frame);
        let usual = match (label, loading || confirming) {
            (None, false) => hud::usual_map_label(&frame).or_else(|| minimap.and_then(|at| hud::map_label_under(&frame, at))),
            _ => None,
        };
        // Without the name box (the classic look): the map by its minimap, if it is known.
        let by_minimap = match (label, &usual, loading || confirming) {
            (None, None, false) => by_minimap_at(&frame, minimap, &self.map_book),
            _ => None,
        };
        let map = if loading || confirming {
            None
        } else if label.is_none() {
            usual.clone().or(by_minimap)
        } else {
            label.and_then(|(x, y, bw, bh)| {
                let crop = frame.crop(x, y, bw, bh);
                let fp = crop.fingerprint();
                if map_known && known_fp == Some(fp) {
                    return None;
                }
                map_fp = Some(fp);
                // The name in the window font, read exactly: the floor of "Nordfeld-Höhle 2...."
                // the OCR loses, and no OCR time. The OCR only where the pixels give no map.
                if let Some(full) = hud::read_map_label(&crop).and_then(|t| grindwatch::mapnames::canonical(&t)) {
                    return Some(full);
                }
                let t = Instant::now();
                let lines = self.ocr_lines(&crop, scale, None);
                ocr_dur = t.elapsed();
                perf::add(Stage::OcrMap, ocr_dur);
                let read = hud::clean_map_name(&lines?.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" "))?;
                // The map's full name ("Prontera Market S" is cut, "Wrontera" misread), and only
                // a map of the game: a dark box of something else read as one ("Arrow of Wind
                // 955", 16.10.2026) kept that player's store rows waiting for a map for hours.
                grindwatch::mapnames::canonical(&read)
            })
        };
        // A box that held a map now, or the same pixels as at the last read: only such a box is
        // remembered as the place of the map's name.
        let box_unchanged = label.is_some() && map_known && known_fp == map_fp;
        let box_good = map.is_some() || box_unchanged;
        // A box that holds no map: the usual place and the place under the minimap, as without one.
        let usual = match (label.is_some() && !box_good, loading || confirming) {
            (true, false) => hud::usual_map_label(&frame).or_else(|| minimap.and_then(|at| hud::map_label_under(&frame, at))),
            _ => usual,
        };
        let map = map.or_else(|| usual.clone().filter(|_| label.is_some() && !box_good));
        // The remembered place held nothing readable: the minimap's picture, as without the box.
        let read_box = map.is_some();
        let map = if map.is_none() && remembered.is_some() && !(map_known && known_fp == map_fp) { by_minimap_at(&frame, minimap, &self.map_book) } else { map };
        let from_minimap = map.is_some() && usual.is_none() && (label.is_none() || !read_box);
        // Fields that share the name in the box ("Prontera Field" is each of prt_fild00 to
        // prt_fild11): which one, by the minimap. A read that waits for it is read again.
        let (map, from_minimap) = match (loading || confirming, self.clients.get_mut(&id)) {
            (false, Some(c)) => {
                let read_now = map.is_some();
                let (map, waits) = which_field(c, map, |name| grindwatch::maptex::field(&frame, minimap, name));
                if waits {
                    map_fp = None;
                }
                (map, if read_now { from_minimap } else { c.map_by_minimap })
            }
            _ => (map, from_minimap),
        };
        let still = frozen_since(self.kills.lock().unwrap().wins.get(&id), Instant::now());
        let frozen = still.is_some();
        // The message box sits in the middle of the window.
        let (cw, ch) = (900u32.min(frame.w), 500u32.min(frame.h));
        let (bx, by) = ((frame.w - cw) as i32 / 2, (frame.h - ch) as i32 / 2);
        // Only while autohunt runs (see `still_hunting`), and until a box found is gone. Read
        // from the screen with another window in front, the middle shows that window's words.
        let check = self.clients.get(&id).is_some_and(|c| box_check(frozen, watched_still(c.autohunt, c.vending), c.disconnected, c.box_misses, lobby_look))
            && !self.grabber.foreign(id, bx, by, cw, ch);
        let lost = if check {
            let crop = frame.crop(bx, by, cw, ch);
            let read = self.ocr_lines(&crop, 2, Some(true)).map(|l| l.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join("\n"));
            let lost = read.as_ref().map(|raw| {
                let text = raw.to_lowercase();
                // The server list of a lobby screen names servers all along.
                if lobby_look {
                    lobby::disconnect_text(&text)
                } else {
                    text.contains("connection") || text.contains("disconnect") || text.contains("verbindung") || text.contains("server")
                }
            });
            // Market test mode: the first box of each lost connection in the game is kept with
            // its words, to check what the box really says (no picture of it existed on
            // 16.10.2026). Never one over a lobby screen: that may show login data.
            if let (Some(true), Some(raw), false) = (lost, &read, lobby_look) {
                if self.market_test.0 && self.clients.get(&id).is_some_and(|c| c.disconnected != Some(true)) && self.box_saves < BOX_SAVES {
                    self.box_saves += 1;
                    let win = self.order.iter().position(|o| *o == id).unwrap_or(0);
                    let stem = format!("trennbox_{}_{}", chrono::Local::now().format("%H%M%S"), win);
                    let dir = data_dir().join("debug");
                    let text = raw.clone();
                    grindwatch::throttle::later(move || {
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = save_png_rgba(&dir.join(format!("{stem}.png")), &crop);
                        let _ = std::fs::write(dir.join(format!("{stem}.txt")), text);
                    });
                }
            }
            lost
        } else {
            None
        };
        let Some(c) = self.clients.get_mut(&id) else { return };
        c.map_fp = map_fp;
        if let (Some(r), true) = (found_box, box_good) {
            c.label_at = Some((size, r));
        }
        (c.disconnected, c.box_misses) = box_after(frozen, c.disconnected, lost, c.box_misses);
        c.box_since = if c.disconnected == Some(true) { c.box_since.or(still).or_else(|| Some(Instant::now())) } else { None };
        c.last_scan = now;
        let fresh_loading = loading && !c.loading;
        c.loading = loading;
        c.map_scan += 1;
        if let Some(text) = &lobby_text {
            match lobby::classify(text) {
                // In the market test mode a screen out of the game the words do not tell is kept
                // too (once, without login data): to see what the character select really shows.
                Lobby::Unknown if self.market_test.0 => {
                    c.charselect_since.get_or_insert(now);
                    c.charselect_text = Some((lobby_fp, text.clone()));
                }
                Lobby::Unknown => {}
                kind => {
                    c.lobby_kind = kind;
                    if kind == Lobby::CharSelect {
                        c.charselect_since.get_or_insert(now);
                        c.charselect_text = Some((lobby_fp, text.clone()));
                    } else {
                        c.charselect_since = None;
                        c.charselect_text = None;
                    }
                }
            }
        }
        let seen = if lobby_look {
            Seen::Lobby
        } else if loading {
            Seen::Other
        } else {
            Seen::Hud
        };
        let step = c.lobby_step(now, seen);
        if step == LobbyStep::Entered {
            // Nothing of the character stays open while it is out: no "no EXP since", no
            // autohunt stop counted through the lobby time. Thrown out while hunting, it is told
            // below.
            // A vending shop's client too: the shop is gone with the game, told like a hunter
            // thrown out (its watch may be new, nothing else happened to it).
            if let Some(n) = c.name.as_ref() {
                if c.vending.is_some() || self.watches.contains_key(n) {
                    let w = self.watches.entry(n.clone()).or_insert_with(|| CharWatch::new(n));
                    w.left_game(now, c.vending);
                }
            }
            c.vending = None;
        }
        // Market test mode: every way out of the game and back in goes to
        // `debug/lobby-protokoll.txt`, to check the character select is seen.
        if self.market_test.0 && step != LobbyStep::None {
            let what = if step == LobbyStep::Entered { format!("aus dem Spiel ({})", c.lobby_kind.label()) } else { "zurück im Spiel".to_string() };
            let line = format!("{}  {}  {}
", chrono::Local::now().format("%d.%m. %H:%M:%S"), c.name.as_deref().unwrap_or("?"), what);
            debug_line_later("lobby-protokoll.txt", line);
        }
        if let Some((kind, _)) = &mut c.lobby {
            *kind = c.lobby_kind;
            // Thrown out of the game: told where to once the screen's words say it, or two reads
            // said nothing.
            if let Some(w) = c.name.as_ref().and_then(|n| self.watches.get_mut(n)) {
                self.events.extend(w.lobby(now, c.lobby_kind, c.lobby_reads >= 2));
            }
        }
        // A character select seen for a while: one picture for tuning, never with login data. The
        // words go with the very pixels they were read from.
        let save = c.charselect_text.clone().filter(|(fp, text)| {
            lobby_look
                && *fp == lobby_fp
                && (c.lobby_kind == Lobby::CharSelect || (self.market_test.0 && c.lobby_kind == Lobby::Unknown))
                && c.charselect_since.is_some_and(|t| now - t >= lobby::START_SECS)
                && !lobby::private_text(text)
                && !self.lobby_tried.contains(&id)
                && self.lobby_saves < LOBBY_SAVES
        });
        if let Some((_, text)) = save {
            self.save_lobby(id, &frame, &text);
            return;
        }
        // Pictures only when something looks wrong: the day picture of every character (up to
        // 1.3.226, 441 MB from all trackers on 19.10.2026) is no more.
        self.diagnose_lobby(id, &frame, lobby_look, step, lobby_text.as_deref(), now);
        // A portrait is cut only from a picture of the game alone.
        let foreign_look = self.shows_other(id);
        let n_clients = self.clients.len();
        // The game's own word that the character died: its box in the middle of the window (see
        // `deathbox`), from the game's own picture only (through a window in front the middle
        // shows that window).
        let (dx, dy, dw, dh) = grindwatch::deathbox::area(frame.w, frame.h);
        let death_box = (!loading && !self.grabber.foreign(id, dx, dy, dw, dh)).then(|| grindwatch::deathbox::shown(&frame));
        let Some(c) = self.clients.get_mut(&id) else { return };
        if loading {
            // Behind a loading screen lies another map: its name is taken from fresh reads, and
            // store rows waiting for the map were read on the one left.
            c.loading_seen(now, fresh_loading);
            return;
        }
        if c.confirm {
            return;
        }
        if !frozen {
            c.hud_at = now;
        }
        c.sword_at = toggles.as_ref().map(|t| (t.x, t.y));
        let hunt_state = toggles.map(|t| t.state);
        // Before the autohunt icon: the box is what makes leaving the map with autohunt off a
        // death (`CharWatch::autohunt`, `map_changed`).
        if let (Some(shown), true, Some(n)) = (death_box, picture_live(frozen, c.disconnected), &c.name) {
            let w = self.watches.entry(n.clone()).or_insert_with(|| CharWatch::new(n));
            let ev = w.death_window(now, shown, hunt_state == Some(AutoHunt::On));
            if ev.is_some() {
                death_note(n, &format!("Todes-Fenster des Spiels gesehen (HP {:?}, Autohunt {:?}, Map {})", c.hp, hunt_state, c.map.as_deref().unwrap_or("?")));
                death_evidence(n, w.cause(), &c.chats);
            }
            self.events.extend(ev);
        }
        if let Some(state) = hunt_state {
            c.autohunt = Some(state);
            // A frozen picture keeps showing the last state, so does one behind the "connection
            // lost" box: no news about hunting (an "on" there would end the lost connection).
            if let (true, Some(n)) = (picture_live(frozen, c.disconnected), &c.name) {
                let w = self.watches.entry(n.clone()).or_insert_with(|| CharWatch::new(n));
                self.events.extend(w.autohunt(now, state));
            }
            // Hunting again: the shop is closed (a character cannot do both).
            if state == AutoHunt::On {
                c.vending = None;
            }
        }
        if let (Some(m), true) = (&map, picture_live(frozen, c.disconnected)) {
            // The icon on a picture of the confirmed map: whether it hunted there, for when it
            // leaves (pictures of the next map come before that one is confirmed).
            if let (Some(state), true) = (hunt_state, c.map.as_ref().is_some_and(|cur| same_map(cur, m))) {
                c.hunt_on_map = Some(state);
            }
        }
        // The map this picture shows: read now, or the confirmed one while the box holds the very
        // pixels it was last read from (then it is not read again). A character resurrected where
        // it fell stands still and leaves the box as it was: OnlySage on 18.10.2026, alive 8 s
        // after its death at 03:46, was still reminded of as dead at 06:16, the fourth time.
        let shown = map.clone().or_else(|| c.map.clone().filter(|cur| box_unchanged && c.map_reads.back().is_some_and(|r| same_map(r, cur))));
        if let (Some(m), true) = (&shown, picture_live(frozen, c.disconnected)) {
            // Alive again (HP read since the death) on the map it died on: resurrected there.
            if let Some(w) = c.name.as_ref().and_then(|n| self.watches.get_mut(n)) {
                if w.died_on().is_some_and(|d| same_map(d, m)) {
                    w.alive_on_death_map();
                }
            }
        }
        // Where the minimap is, for the reads of its coordinates between full scans (while the
        // character fights a mini boss, see `bossmarks`).
        if let Some(at) = minimap {
            c.minimap_at = Some(((frame.w, frame.h), at));
        }
        if let Some(sig) = hud::position_signature(&frame).or_else(|| minimap.and_then(|at| grindwatch::minimap::position_signature(&frame, at))) {
            if c.position.map_or(true, |p| p.0 != sig) {
                c.walked |= c.position.is_some();
                c.position = Some((sig, now));
            }
        }
        // Dead and in a town: where it stands, read exactly, tells whether it walks there
        // (`CharWatch::stands_at`).
        if let (Some(w), true) = (c.name.as_ref().and_then(|n| self.watches.get_mut(n)), picture_live(frozen, c.disconnected)) {
            if let Some(xy) = minimap.filter(|_| w.wants_spot()).and_then(|at| grindwatch::minimap::position(&frame, at)) {
                w.stands_at(xy);
            }
        }
        if let Some(m) = map {
            let was = c.map.clone();
            // Another map than the one shown: a warp whose loading screen fell between two scans
            // (with many clients each is looked at only every few seconds). Store prices wait
            // until the new map is confirmed, and so do loot, farming time and kills.
            if c.map.as_ref().is_some_and(|cur| !same_map(cur, &m) && !grindwatch::mapnames::refines(cur, &m)) {
                c.map_fresh = false;
                c.held_from.get_or_insert(now);
                if c.doubt.is_none() {
                    c.doubt = Some(MapDoubt::new(now));
                    let line = format!("Andere Map gelesen: {m} (bestätigt war {})", c.map.as_deref().unwrap_or("keine"));
                    c.map_event(line);
                }
            }
            c.map_reads.push_back(m);
            while c.map_reads.len() > 9 {
                c.map_reads.pop_front();
            }
            // A name has to be read twice before it is shown or logged (single OCR slips); two
            // reads in a row of the same new map win over older reads of the one before.
            let last_two = c.map_reads.iter().rev().take(2).collect::<Vec<_>>();
            let best = match last_two.as_slice() {
                [a, b] if a == b => Some((*a).clone()),
                _ => majority(&c.map_reads),
            };
            let confirmed = best.as_ref().is_some_and(|b| c.map_confirmed(b));
            if confirmed {
                c.map_before = None;
                c.map_by_minimap = from_minimap;
                let best = best.map(|b| canonical_map(b, &known_maps));
                // Zeny/h and the kill score belong to the map: another map starts a new
                // measurement (the totals stay).
                // Its field told ("Prontera Field" → "Prontera Field (prt_fild08)") it left nothing.
                let left = c.map.clone().filter(|m| best.as_ref().map_or(true, |b| !same_map(m, b) && !grindwatch::mapnames::refines(m, b)));
                if left.is_some() {
                    c.stats.reset_loot(now);
                    c.restart_kills();
                    c.other_map_confirmed();
                }
                c.held_from = None;
                if left.is_some() || c.map.is_none() {
                    c.new_map(now);
                    let line = format!("Map bestätigt: {} ({})", best.as_deref().unwrap_or("?"), if from_minimap { "aus dem Bild der Minimap" } else { "aus dem Namensfeld" });
                    c.map_event(line);
                }
                // From a farm map where it hunted into a town: respawned at the save point.
                let hunt_there = if left.is_some() { c.hunt_on_map.take() } else { None };
                if let (Some(n), Some(b)) = (&c.name, &best) {
                    let w = self.watches.entry(n.clone()).or_insert_with(|| CharWatch::new(n));
                    match &left {
                        Some(old) => self.events.extend(w.map_changed(now, old, b, self.cfg.weight_full_pct / 100.0, hunt_there)),
                        None => w.set_map(b),
                    }
                }
                // Fresh only while the newest read shows it too: a read of another map keeps
                // store prices waiting, though older reads still hold the old map.
                c.map_fresh = c.map_reads.back().zip(best.as_ref()).is_some_and(|(r, b)| same_map(r, b) || grindwatch::mapnames::canonical(r).is_some_and(|f| same_map(&f, b)));
                c.map = best;
                c.map_at = now;
            }
            // What the character got while its map was in doubt goes to the map now taken.
            if doubt_settles(c, confirmed, from_minimap) {
                if let (Some(d), Some(n), Some(cur)) = (c.doubt.take(), c.name.clone(), c.map.clone()) {
                    let waited = now - d.since;
                    let s = settle_doubt(d, was.as_deref(), &cur);
                    let none = if s.no_map.is_empty() { String::new() } else { format!(", {} ohne Map", s.no_map.len()) };
                    let line = format!("Map gelesen nach {waited:.0} s: {cur}, zurückgehalten waren {} Pickups{none}", s.to_map.len());
                    let mut logs = MapLogs { loot: &mut self.loot_log, stays: &mut self.stays, values: &mut self.map_values, protocol: log_pickup };
                    self.loot_log_dirty |= logs.book(s, &n, id, &cur, now);
                    c.map_event(line);
                }
            }
        }
        // A map whose name box was read: its minimap is learnt, for the classic look (once per
        // visit and map).
        if let (Some(m), Some(at), true) = (c.map.clone(), minimap, found_box.is_some() && !c.map_by_minimap && c.map_fresh && now - c.map_since >= MINIMAP_LEARN_AFTER) {
            if c.minimap_learnt.as_deref() != Some(m.as_str()) && c.map_reads.iter().filter(|r| same_map(r, &m)).count() >= 3 {
                c.minimap_learnt = Some(m.clone());
                if let Some(p) = grindwatch::minimap::print(&frame, at) {
                    self.map_book_dirty |= self.map_book.learn(&m, &p);
                }
            }
        }
        // No map read for minutes after a loading screen: once, what each map reader makes of
        // this picture and its top right corner go to the market server (`map_report`).
        if self.map_reports < marketreport::PER_RUN && grindwatch::market::diagnostics() && map_report_due(c, now) {
            c.map_reported = true;
            self.map_reports += 1;
            let slot = self.order.iter().position(|o| *o == id).unwrap_or(0) + 1;
            let r = map_report(c, slot, n_clients, &frame, found_box, minimap, self.grabber.screen_read(id) || foreign_look, now);
            let line = format!("Meldung an den Marktserver geschickt ({})", if r.png.is_empty() { "ohne Bild" } else { "mit Bild der Minimap-Ecke" });
            c.map_event(line);
            grindwatch::market::market_report(r);
        }
        // Every chat window, each with its own line memory: a new one (or one that moved) only
        // sets where its count starts.
        let boxes = find_chat_boxes(&frame);
        c.chats.scan(now, &boxes, |b| first_tab_open(&frame, b));
        // A battle log under another game window cannot be read; the rest of its frame tells the
        // hint so (OnlyAutoHunt's Skill Tree over it, 3.11.2026). Only while no window delivers EXP
        // lines: it takes one more pass over the picture.
        let quiet = c.chats.exp_seen().map_or(true, |t| now - t >= NO_EXP_HINT_AFTER);
        c.chats.covered = if quiet && !c.max_level { find_covered_logs(&frame, &boxes).into_iter().next() } else { None };
        // A read close to the last accepted one counts at once; a big change (storage, a misread
        // digit of a partly covered inventory) only when the next read confirms it.
        // The big character window shows the weight too.
        let weight_read = inventory::read_weight(&frame).or(c.basic_at.and(c.basic_weight)).and_then(|(cur, max)| {
            let near = c.weight.map_or(false, |(pc, pm, _)| pm == max && (cur as f64 - pc as f64).abs() <= max as f64 * WEIGHT_STEP);
            let confirmed = c.weight_raw == Some((cur, max));
            c.weight_raw = Some((cur, max));
            (near || confirmed).then_some((cur, max))
        });
        // Whether it picks anything up: judged from the weight reads while hunting only.
        if c.autohunt != Some(AutoHunt::On) || c.switch.is_some() {
            c.loot_watch.reset();
        } else if let Some((cur, max)) = weight_read {
            c.loot_watch.weight(now, cur);
            c.stats.weight_rise += weight_rise(c.weight, (cur, max), c.stats.chat_since.is_some());
            c.weight_up |= weight_rise(c.weight, (cur, max), true) > 0;
        }
        if let Some((cur, max)) = weight_read {
            let was = c.weight.map_or(0.0, |w| w.0 as f64 / w.1.max(1) as f64);
            let share = cur as f64 / max.max(1) as f64;
            let warn = self.cfg.weight_warn_pct / 100.0;
            // In pots mode the inventory is full by the weight without the autopot's potions:
            // drinking them frees what they weigh.
            let (potter, load) = match (&c.name, &self.notifier) {
                (Some(n), Some(tg)) => {
                    let st = tg.state();
                    (st.cfg.pots_active(n), pot_load(&c.pots, &st.cfg, n, now))
                }
                _ => (false, None),
            };
            let loaded = |w: u32| (w as f64 - load.unwrap_or(0.0)).max(0.0) / max.max(1) as f64;
            let (full_was, full_now) = (c.weight.map_or(0.0, |w| loaded(w.0)), loaded(cur));
            // Their weight not known yet: the whole weight holds what the autopot will drink,
            // and no message may call it full (`CharWatch::weight_pots_unknown`).
            let pots_unknown = potter && load.is_none();
            // During a character change the weight may be the new one's: it goes to nobody.
            if let Some(n) = c.name.as_ref().filter(|_| c.switch.is_none()) {
                if share >= WEIGHT_NO_CAST && was < WEIGHT_NO_CAST {
                    self.alerts.push(trf!("{}: Gewicht {:.0} %, ab 90 % kann der Char nicht mehr casten", n, share * 100.0));
                } else if full_now >= warn && full_was < warn && !pots_unknown {
                    match load {
                        Some(_) => self.alerts.push(trf!("{}: Inventar voll ({:.0} % Gewicht ohne Pots)", n, full_now * 100.0)),
                        None => self.alerts.push(trf!("{}: Inventar voll ({:.0} % Gewicht)", n, share * 100.0)),
                    }
                }
            }
            let before = c.weight.map(|w| w.0);
            c.weight = Some((cur, max, now));
            if let Some(n) = c.name.as_ref().filter(|_| c.switch.is_none()) {
                let w = self.watches.entry(n.clone()).or_insert_with(|| CharWatch::new(n));
                let steps = self.notifier.as_ref().map_or(grindwatch::notify::WEIGHT_STEPS, |n| n.state().cfg.weight_steps());
                if pots_unknown {
                    w.weight_pots_unknown(cur, max);
                } else {
                    self.events.extend(w.weight_with_pots(now, cur, max, steps, load.map(|l| (l.round() as u32).min(cur))));
                }
            }
            let (learnt, based) = c.track_weight(now, cur, max, before, potter, load, &mut self.weight_log);
            self.weight_log_dirty |= based || learnt.is_some();
            if let (Some((dt, gain)), Some(name), Some(map)) = (learnt, &c.name, &c.map) {
                self.map_values.weight(name, map, dt, gain, chrono::Utc::now().timestamp());
            }
            if now >= c.next_weight_csv && c.switch.is_none() {
                c.next_weight_csv = now + 60.0;
                if let Some(name) = &c.name {
                    log_weight(name, c.map_shown(now).map(String::as_str), c.autohunt, cur, max);
                }
            }
        }
        // Looting without one item message read: once, its chat windows and what was read in
        // them go to the market server (`loot_report`).
        let loot_off = c.name.as_ref().zip(self.notifier.as_ref()).is_some_and(|(n, tg)| tg.state().cfg.loots_nothing(n));
        if self.loot_reports < marketreport::PER_RUN && !loot_off && grindwatch::market::diagnostics() && loot_report_due(c, now) {
            c.loot_reported = true;
            self.loot_reports += 1;
            let slot = self.order.iter().position(|o| *o == id).unwrap_or(0) + 1;
            grindwatch::market::market_report(loot_report(c, slot, n_clients, &frame, self.grabber.screen_read(id) || foreign_look, now));
        }
        // Farming without any EXP coming in, or on the highest level without a kill seen: once,
        // the whole picture with what the battle log and the kill thread made of it
        // (`exp_report`).
        let reason = if exp_report_due(c, now) {
            Some(grindwatch::diagreport::REASON_EXP)
        } else if kills_report_due(c, now) {
            Some(grindwatch::diagreport::REASON_KILLS)
        } else {
            None
        };
        if let (true, Some(reason)) = (self.diag_exps < DIAG_EXPS, reason) {
            c.exp_quiet.sent = true;
            self.diag_exps += 1;
            let slot = self.order.iter().position(|o| *o == id).unwrap_or(0) + 1;
            let kills = self.kills.lock().unwrap().wins.get(&id).cloned();
            let lines = exp_report(c, slot, n_clients, self.grabber.screen_read(id), kills.as_ref(), now);
            diag_queue(slot, self.grabber.screen_read(id) || foreign_look, reason, frame.clone(), lines);
        }
        // While the market server asks for this tracker's debug data: once per client and run, a
        // character hitting monsters, the battle log in the picture and what the damage per
        // second made of its last reads (`dps_report`).
        if self.dps_probes < DPS_PROBES && grindwatch::market::debug_sending() && dps_probe_due(c, now) {
            c.dps_probed = true;
            self.dps_probes += 1;
            let slot = self.order.iter().position(|o| *o == id).unwrap_or(0) + 1;
            let lines = dps_report(c, slot, n_clients, self.grabber.screen_read(id), now);
            diag_queue(slot, self.grabber.screen_read(id) || foreign_look, grindwatch::diagreport::REASON_DPS, frame.clone(), lines);
        }
        // Only the equipment window shows the character from the front on a plain background;
        // shots from the game world were mostly backs and pets, so they are not used.
        let Some(name) = c.name.clone() else {
            // Stores need no name: a character whose name is not read (yet) has its stores read
            // here too, not only while its window is in front (`market_front`).
            let shop_dur = self.market_scan(id, &frame, now);
            perf::add(Stage::OcrMap, shop_dur);
            return;
        };
        if !c.portrait_tried {
            c.portrait_tried = true;
            c.portrait_key = self.shared.lock().unwrap().names.file_key(&name);
            if let Ok(img) = load_png_rgba(&portrait_path(&c.portrait_key)) {
                self.avatar_ver += 1;
                c.avatar = Some((self.avatar_ver, Arc::new(img.clone()), img.fingerprint()));
            } else if let Ok(img) = load_png_rgba(&world_portrait_path(&c.portrait_key)) {
                self.avatar_ver += 1;
                c.avatar = Some((self.avatar_ver, Arc::new(img.clone()), img.fingerprint()));
                c.avatar_world = Some(WORLD_PORTRAIT_MIN);
            }
        }
        // Potions, for every character: the counts in the inventory. Items used up while hunting
        // that the bars show to lift the SP or the HP are the potions the autopot drinks; they
        // join the character's SP or heal potions by themselves (the player may take one out).
        if c.switch.is_none() {
            // Whether the inventory is open on the potion tab: otherwise nothing can be counted,
            // and the player is told when it stays like that while hunting.
            let tab = grindwatch::pots::potion_tab(&frame);
            // The classic look shows the inventory without the Zeny line: the same window and
            // slots, found by its title button.
            let classic = if tab.is_some() {
                None
            } else if c.inv_at.is_some_and(|at| grindwatch::pots::classic_inventory(&frame, at)) {
                c.inv_at
            } else if now >= c.inv_search_at {
                c.inv_search_at = now + 10.0;
                c.inv_at = grindwatch::basicinfo::windows(&frame).into_iter().find(|&at| grindwatch::pots::classic_inventory(&frame, at));
                c.inv_at
            } else {
                None
            };
            let tab = tab.or(classic.map(|at| grindwatch::pots::classic_potion_tab(&frame, at)));
            let view = match tab {
                None => InvView::Closed,
                Some(false) => InvView::OtherTab,
                Some(true) => InvView::Potions,
            };
            if c.inv_view.0 != view {
                c.inv_view = (view, now);
            }
            // Out of pots mode only a closed inventory matters (the weight shows on every tab),
            // unless the character's converters are counted. A character the player marked as not
            // looting needs no weight: then only the potions matter.
            let (active, loot_off) = self.notifier.as_ref().map_or((false, false), |n| {
                let cfg = &n.state().cfg;
                (cfg.pots_active(&name) || !cfg.conv_elements(&name).is_empty(), cfg.loots_nothing(&name))
            });
            // In the classic look the weight is in the full Basic Information window, not in the
            // inventory: the inventory matters for the potions only, the weight on its own.
            // A Basic Information window lost for a few reads (a tooltip over it, an OCR slip) is
            // still the classic look: the time without weight runs on.
            if c.basic_at.is_some() {
                c.classic_seen_at = now;
            }
            let classic_look = now - c.classic_seen_at < CLASSIC_KEEP;
            let missing = if active { view != InvView::Potions } else { view == InvView::Closed && !classic_look && !loot_off };
            if loot_off || c.weight.is_some_and(|w| now - w.2 < WEIGHT_HIDDEN_AFTER) || !classic_look {
                (c.weight_hidden_since, c.weight_hidden_sent) = (None, false);
            } else if c.weight_hidden_since.is_none() {
                c.weight_hidden_since = Some(now);
            }
            if !missing {
                c.inv_sent = false;
            }
            let hunting = c.autohunt == Some(AutoHunt::On);
            // Where nobody hunts the inventory and the weight are the player's business.
            let told = hunting && !c.in_town();
            if missing && told && !c.inv_sent && now - c.inv_view.1 >= INV_CLOSED_MSG && now - c.back_at >= INV_CLOSED_MSG {
                c.inv_sent = true;
                self.events.push(NotifyEvent {
                    char: name.clone(),
                    what: What::Inventory { tab: view == InvView::OtherTab, pots: active, weight: !classic_look && !loot_off },
                    map: c.map_shown(now).cloned(),
                    at: now,
                    cause: None,
                    since: None,
                });
            }
            if told && !c.weight_hidden_sent && c.weight_hidden_since.is_some_and(|t| now - t >= INV_CLOSED_MSG) && now - c.back_at >= INV_CLOSED_MSG {
                c.weight_hidden_sent = true;
                self.events.push(NotifyEvent {
                    char: name.clone(),
                    what: What::WeightHidden { short: c.basic_short, bar: c.basic_bar_over, open: c.basic_at.is_some() && !c.basic_short },
                    map: c.map_shown(now).cloned(),
                    at: now,
                    cause: None,
                    since: None,
                });
            }
            let first = classic.map(|at| (at.0 + grindwatch::pots::CLASSIC_FIRST.0, at.1 + grindwatch::pots::CLASSIC_FIRST.1));
            let slots = match (view == InvView::Potions, first) {
                (false, _) => Vec::new(),
                (true, None) => grindwatch::pots::read_slots(&frame),
                (true, Some(f)) => grindwatch::pots::read_grid(&frame, f, grindwatch::pots::CLASSIC_ROWS),
            };
            if !slots.is_empty() {
                let icons = match first {
                    None => grindwatch::pots::icons(&frame),
                    Some(f) => grindwatch::pots::grid_icons(&frame, f, grindwatch::pots::CLASSIC_ROWS),
                };
                c.pots.observe_with(now, &slots, &icons, hunting);
                if grindwatch::pots::whole_tab(&icons, first.is_some()) {
                    c.pots.saw_whole_tab(now);
                }
                c.pots.weight(now, weight_read.map(|w| w.0));
                if let Some(n) = &self.notifier {
                    let mut st = n.state();
                    let mut added = false;
                    // Found while hunting: loot. If it was taken for a potion before, it leaves the
                    // lists again (not as "taken out by the player", so it may come back if the
                    // autopot really drinks it).
                    for sig in c.pots.looted() {
                        for hp in [false, true] {
                            if grindwatch::pots::listed(st.cfg.pot_items(&name, hp), &sig) {
                                st.cfg.unlist_pot_item(&name, hp, &sig);
                                added = true;
                                let (used, found) = c.pots.uses_and_finds(&sig);
                                pots_note(&name, &format!("{} aus den {}: beim Farmen {}-mal aufgehoben, {} verbraucht, also Loot", pot_label(&sig), if hp { "Heal-Pots" } else { "SP-Pots" }, found, used));
                            }
                        }
                    }
                    for u in c.pots.consumables() {
                        if u.loot {
                            continue;
                        }
                        let hp = match u.kind {
                            Some(grindwatch::pots::PotKind::Sp) => false,
                            Some(grindwatch::pots::PotKind::Hp) => true,
                            _ => continue,
                        };
                        if !st.cfg.pot_removed(&name, hp, &u.sig) && st.cfg.add_pot_item(&name, hp, &u.sig) {
                            added = true;
                            pots_note(&name, &format!("{} zu den {}: beim Farmen {}-mal verbraucht, die {}-Leiste stieg dabei", pot_label(&u.sig), if hp { "Heal-Pots" } else { "SP-Pots" }, u.uses, if hp { "HP" } else { "SP" }));
                        }
                    }
                    // Known potions of a kind its autopot is seen to drink count with them, before
                    // it takes them: the second SP item of the autopot (Blue Herbs behind Cheese)
                    // waits until the first runs out. Not what was picked up while hunting.
                    for (sig, kind) in c.pots.known_in_stock(now) {
                        let hp = kind == grindwatch::pots::PotKind::Hp;
                        let drinks = !st.cfg.pot_items(&name, hp).is_empty();
                        if drinks && !st.cfg.pot_removed(&name, hp, &sig) && !grindwatch::pots::listed(st.cfg.pot_items(&name, hp), &sig) && st.cfg.add_pot_item(&name, hp, &sig) {
                            added = true;
                            pots_note(&name, &format!("{} zu den {}: bekanntes {}-Item im Inventar, der Autopot nimmt solche", pot_label(&sig), if hp { "Heal-Pots" } else { "SP-Pots" }, if hp { "Heil" } else { "SP" }));
                        }
                    }
                    // A converter used up while hunting: the character's autohunt uses it. One use
                    // says so already, nothing else takes one away while hunting.
                    for (e, _, _, used) in c.pots.converters() {
                        if used >= 1 && !st.cfg.conv_removed(&name, e) {
                            added |= st.cfg.add_conv(&name, e);
                        }
                    }
                    // Items of known kind that were learnt wrong earlier move to their kind.
                    for hp in [false, true] {
                        for sig in st.cfg.pot_sigs(&name, hp) {
                            let right = match grindwatch::pots::known_kind(&sig) {
                                Some(grindwatch::pots::PotKind::Sp) => false,
                                Some(grindwatch::pots::PotKind::Hp) => true,
                                _ => continue,
                            };
                            if right != hp && !st.cfg.pot_removed(&name, right, &sig) {
                                added |= st.cfg.add_pot_item(&name, right, &sig);
                            }
                        }
                    }
                    drop(st);
                    if added {
                        n.send(grindwatch::telegram::Cmd::Save);
                    }
                }
                // Running out (all SP items together, all heal items together): once when they
                // last less than an hour, once when they are gone; again after new ones came in.
                // Only in pots mode (just found the first potion: on from now).
                let active = self.notifier.as_ref().is_some_and(|n| n.state().cfg.pots_active(&name));
                // What the consumption log learns from this read: the hunting seconds watched
                // since the last one, and the pieces that went in them.
                let (watched, fresh) = c.pots.take_watched();
                let used_of = |is: &dyn Fn(&grindwatch::pots::Sig) -> bool| fresh.iter().filter(|(s, _)| is(s)).map(|f| f.1).sum::<u32>();
                // Told only while it hunts, not in a town: a step not told waits for then.
                let warn = c.uses_supplies(now);
                for hp in [false, true].into_iter().filter(|_| active) {
                    let sigs = self.notifier.as_ref().map_or(Vec::new(), |n| n.state().cfg.pot_sigs(&name, hp));
                    let Some(mut stock) = c.pots.stock(&sigs, now) else { continue };
                    let kind = if hp { grindwatch::prognose::Kind::Hp } else { grindwatch::prognose::Kind::Sp };
                    let used = used_of(&|s| sigs.iter().any(|x| grindwatch::pots::same(x, s)));
                    if watched > 0.0 && (stock.count > 0 || used > 0) && self.usage.add(&name, kind.key(), c.map_sure().map(String::as_str), watched, used) {
                        self.usage_dirty = true;
                    }
                    learned_stock(&self.usage, &self.forecasts, &name, c.map_shown(now).map(String::as_str), kind, &mut stock);
                    let grindwatch::pots::Stock { count, rate, .. } = stock;
                    let left = rate.filter(|r| *r > 0.0).map(|r| count as f64 / r * 3600.0);
                    let stage = if count == 0 {
                        2
                    } else if left.is_some_and(|l| l < POTS_LOW) {
                        1
                    } else {
                        0
                    };
                    let current = if hp { &mut c.heal_stage } else { &mut c.pot_stage };
                    if stage > *current && warn {
                        *current = stage;
                        self.events.push(NotifyEvent { char: name.clone(), what: What::Pots { hp, count, left }, map: c.map_shown(now).cloned(), at: now, cause: None, since: None });
                        if !hp {
                            c.pot_guess = false;
                        }
                    } else if count > 0 && left.is_none_or(|l| l > 2.0 * POTS_LOW) {
                        *current = 0;
                        if !hp {
                            c.pot_guess = false;
                        }
                    }
                }
                // The converters the same way (all elements it uses together).
                let elements = self.notifier.as_ref().map_or(Vec::new(), |n| n.state().cfg.conv_elements(&name));
                // Their pace is the game's (see `pots::CONVERTER_SECS`): nothing logged or learnt
                // changes it.
                if let Some(stock) = c.pots.converter_stock(&elements, now) {
                    let used = used_of(&|s| grindwatch::pots::converter(s).is_some_and(|e| elements.contains(&e)));
                    if watched > 0.0 && (stock.count > 0 || used > 0) && self.usage.add(&name, grindwatch::verbrauch::CONV, c.map_sure().map(String::as_str), watched, used) {
                        self.usage_dirty = true;
                    }
                    let grindwatch::pots::Stock { count, rate, .. } = stock;
                    let left = rate.filter(|r| *r > 0.0).map(|r| count as f64 / r * 3600.0);
                    let stage = conv_stage(count, left);
                    if stage > c.conv_stage && warn {
                        c.conv_stage = stage;
                        self.events.push(NotifyEvent { char: name.clone(), what: What::Converter { count, left }, map: c.map_shown(now).cloned(), at: now, cause: None, since: None });
                    } else if stage == 0 && left.is_none_or(|l| l > 2.0 * POTS_LOW) {
                        c.conv_stage = 0;
                    }
                }
            }
        }
        // The equipment window (Alt+Q) shows the character from the front. One look at it is
        // enough for a character without a picture, so a new character gets one as soon as its
        // equipment window was open once. The picture is kept after the window closes and taken
        // when the header has shown the same name again since (a character logged in on this
        // client in between would have changed it). Replacing an existing picture needs the
        // new one to stay the same for a while: a quick look at another player's equipment must
        // not replace this character's portrait.
        if let Some(img) = portrait::from_equip_window(&frame).filter(|_| c.switch.is_none() && !foreign_look) {
            let fp = img.fingerprint();
            match &mut c.portrait_cand {
                Some((f, _, seen, _)) if *f == fp => *seen += 1,
                _ => c.portrait_cand = Some((fp, now, 1, Arc::new(img))),
            }
        }
        if let Some((fp, since, seen, img)) = c.portrait_cand.clone() {
            // A picture from the game world gives way to the first one from the equipment window.
            let stored = c.avatar.as_ref().filter(|_| c.avatar_world.is_none()).map(|a| a.2);
            let take = portrait_take((fp, since, seen), stored, c.name_seen, c.switch.is_some(), now);
            if take == Some(false) {
                c.portrait_cand = None;
            } else if take == Some(true) {
                // Packed and written by the writer thread, the picture from the game world removed
                // after it, in this order.
                let (p, world, pic) = (portrait_path(&c.portrait_key), world_portrait_path(&c.portrait_key), img.clone());
                grindwatch::writer::later("Porträt", move || {
                    let _ = std::fs::create_dir_all(p.parent().unwrap());
                    let _ = save_png_rgba(&p, &pic);
                    let _ = std::fs::remove_file(world);
                });
                self.avatar_ver += 1;
                c.avatar = Some((self.avatar_ver, img, fp));
                c.avatar_world = None;
                c.portrait_cand = None;
            }
        }
        // Without the equipment window, the character is cut out of the game world above its own
        // HP/SP bar, and only when it faces the camera (two eyes in the face). Autohunting, it
        // turns every way, so a clear front view comes along; a clearer one replaces it later.
        // Only while the header confirms the name and no character change is under way.
        let world_wanted = c.avatar.is_none() || c.avatar_world.is_some();
        if world_wanted && c.portrait_cand.is_none() && c.switch.is_none() && !c.loading && !foreign_look && now - c.name_seen <= 15.0 && now >= c.next_world {
            c.next_world = now + WORLD_PORTRAIT_EVERY;
            if let Some((img, score)) = portrait::world_portrait(&frame) {
                let better = c.avatar_world.map_or(true, |cur| score > cur + 0.1);
                if score >= WORLD_PORTRAIT_MIN && better {
                    let (p, pic) = (world_portrait_path(&c.portrait_key), img.clone());
                    grindwatch::writer::later("Porträt", move || {
                        let _ = std::fs::create_dir_all(p.parent().unwrap());
                        let _ = save_png_rgba(&p, &pic);
                    });
                    self.avatar_ver += 1;
                    let fp = img.fingerprint();
                    c.avatar = Some((self.avatar_ver, Arc::new(img), fp));
                    c.avatar_world = Some(score);
                }
            }
        }
        // The arrows on the shortcut bars.
        self.arrows_scan(id, &frame, now);
        // Prices in player stores (market).
        let shop_dur = self.market_scan(id, &frame, now);
        perf::add(Stage::OcrMap, shop_dur);
        // Pixel work of the scan, without the map OCR measured above; on the timeline the whole
        // scan.
        let all = scan_start.elapsed();
        perf::add_span(Stage::FullScan, all.saturating_sub(ocr_dur + shop_dur), all);
    }

    /// The tracker closes: each store open in a window ends as if it had closed
    /// (`ShopWatch::finish`), what it has complete goes to the market thread, or, while the map is
    /// not read, waits with the other rows for it in `market_held`, which `save_held` keeps for the
    /// next start. Notes into the market log at once: the process ends right after.
    fn finish_market(&mut self) {
        let now = self.now();
        let ids: Vec<isize> = self.shops.keys().copied().collect();
        let mut text = String::new();
        let stamp = chrono::Local::now().format("%d.%m. %H:%M:%S").to_string();
        for id in ids {
            let Some(watch) = self.shops.get_mut(&id) else { continue };
            let mut out = watch.finish(now);
            grindwatch::market::unchecked(std::mem::take(&mut out.unchecked));
            let Some(c) = self.clients.get_mut(&id) else { continue };
            let map = c.map.clone().filter(|m| c.map_fresh && (!c.map_by_minimap || grindwatch::mapnames::is_town(m))).and_then(|m| grindwatch::mapnames::canonical(&m));
            let reader = c.name.clone().filter(|_| c.switch.is_none());
            let mut notes = std::mem::take(&mut out.notes);
            let obs = store_observations(&mut out, &map, &reader, &mut notes);
            if !obs.is_empty() {
                if map.is_some() {
                    notes.push(format!("Tracker wird beendet: {} Zeilen des offenen Ladens gehen raus", obs.len()));
                    grindwatch::market::observe(obs);
                } else {
                    c.market_held.add(obs, now);
                    notes.push(format!("Tracker wird beendet: Map nicht frisch gelesen, {} Zeilen warten auf sie (für den nächsten Start gesichert)", c.market_held.len()));
                }
            }
            let who = c.name.clone().unwrap_or_else(|| format!("Fenster {}", id));
            let map_label = map.unwrap_or_default();
            for n in notes {
                text.push_str(&format!("{stamp}  {who} ({map_label})  {n}\r\n"));
            }
        }
        if !text.is_empty() {
            debug_line_later("markt-protokoll.txt", text);
        }
    }

    /// Keeps the rows the windows have waiting for their map (`market::HeldSaved`, the file
    /// `market::HELD_FILE`) when they changed since the last save, and always with `force` (the
    /// tracker closes). Rows of the last run whose window has not turned up again stay in it.
    fn save_held(&mut self, force: bool) {
        let mut sig: Vec<(isize, usize)> = self.clients.iter().filter(|(_, c)| !c.market_held.is_empty()).map(|(id, c)| (*id, c.market_held.len())).collect();
        sig.sort_unstable();
        sig.push((0, self.held_saved.len()));
        if !force && sig == self.held_written {
            return;
        }
        self.held_written = sig;
        let unix = chrono::Utc::now().timestamp();
        let mut all: Vec<grindwatch::market::HeldSaved> = self
            .clients
            .iter()
            .filter(|(_, c)| !c.market_held.is_empty())
            .map(|(id, c)| grindwatch::market::HeldSaved {
                hwnd: *id,
                // The character of the rows of before the restart while it is not confirmed yet.
                char: c.restored_char.clone().unwrap_or_else(|| c.name.clone().filter(|_| c.switch.is_none())),
                rows: c.market_held.rows(),
                saved: unix,
            })
            .collect();
        all.extend(self.held_saved.iter().cloned());
        // By the writer thread like the other records; closing (`force`), the writer is closed
        // already and this is written here and now.
        grindwatch::writer::later(grindwatch::market::HELD_FILE, move || {
            let _ = grindwatch::market::save_held(&data_dir().join(grindwatch::market::HELD_FILE), &all);
        });
    }

    /// Prices in player stores (see `grindwatch::market_ocr`): the light windows of the picture
    /// are looked at, at most one read by OCR per scan and only when its pixels changed, and the
    /// rows of a store window go to the market thread. While the character hunts, only a window
    /// whose title bar shows a store gets the OCR (`ShopWatch::hunting`): vendors stand at the
    /// farm spots too, and up to 1.3.26 a hunting character's stores went unread. Returns the
    /// OCR time. Nothing is sent to the game; it is all read from the picture.
    fn market_scan(&mut self, id: isize, frame: &Rgba, now: f64) -> Duration {
        if !grindwatch::market::scanning() {
            return Duration::ZERO;
        }
        let Some(c) = self.clients.get_mut(&id) else { return Duration::ZERO };
        let now = now.max(c.market_t);
        c.market_t = now;
        // Why the window is skipped goes into the market log when it begins and ends (a loading
        // screen only when it lasts): on 17.10.2026 a player's tracker read 14 stores and none of
        // the 200 more he opened, and nothing on the server told why. A name switch still open
        // skips nothing: that day the player had logged his merchant into the hunter's window,
        // the merchant's name was read once, and the store windows, which open over the
        // character window, kept the switch from ever being confirmed; stores need no name.
        let off = c.market_skip();
        let line = match (off, c.market_off) {
            (Some(w), Some((was, since, logged))) if w == was => {
                let due = !logged && now - since >= MARKET_OFF_LOADING_SECS;
                c.market_off = Some((was, since, logged || due));
                due.then(|| format!("Markt-Lesen aus: {w} (seit {} s)", (now - since) as i64))
            }
            (Some(w), was) => {
                let logged = w != LOADING_OFF;
                c.market_off = Some((w, now, logged));
                let ended = was.filter(|o| o.2).map(|o| format!("Markt-Lesen wieder an (war aus: {}), ", o.0)).unwrap_or_default();
                let pending = c.switch.as_ref().filter(|_| w != LOADING_OFF).map(|p| format!(" ({}, {} mal)", p.name, p.reads)).unwrap_or_default();
                (logged || !ended.is_empty()).then(|| if logged { format!("{ended}Markt-Lesen aus: {w}{pending}") } else { ended.trim_end_matches(", ").to_string() })
            }
            (None, Some((was, since, true))) => {
                c.market_off = None;
                Some(format!("Markt-Lesen wieder an (war {} s aus: {was})", (now - since) as i64))
            }
            (None, _) => {
                c.market_off = None;
                None
            }
        };
        if let Some(line) = line {
            let stamp = chrono::Local::now().format("%d.%m. %H:%M:%S").to_string();
            let who = c.name.clone().unwrap_or_else(|| format!("Fenster {}", id));
            let map_label = c.map.clone().unwrap_or_default();
            let path = data_dir().join("debug").join("markt-protokoll.txt");
            grindwatch::throttle::later(move || {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                    let _ = f.write_all(format!("{stamp}  {who} ({map_label})  {line}\r\n").as_bytes());
                }
            });
        }
        if off.is_some() {
            return Duration::ZERO;
        }
        let Some(c) = self.clients.get(&id) else { return Duration::ZERO };
        // A hunting character's scans stay cheap: only a window whose title bar shows a store
        // gets the OCR (see `ShopWatch::hunting`).
        let hunting = c.autohunt == Some(AutoHunt::On);
        // Only a map read since the last warp or relog: a stale one put prices on the old farm map.
        // Stores stand in towns: a map known only by its minimap's picture counts when it is one.
        // And only a map of the game, under its full name: a read that is none ("Proht a Market S",
        // 15.10.2026) or fits several ("Nordfeld Cave") keeps the rows waiting like no map.
        let map = c.map.clone().filter(|m| c.map_fresh && (!c.map_by_minimap || grindwatch::mapnames::is_town(m))).and_then(|m| grindwatch::mapnames::canonical(&m));
        let who = c.name.clone().unwrap_or_else(|| format!("Fenster {}", id));
        // The rows name the character that read them, for the server's operator; none while
        // another name is being read (another character may have logged into the window).
        let reader = c.name.clone().filter(|_| c.switch.is_none());
        // The client's market reading ran before this scan (the test mode's record notes it).
        let known = self.shops.contains_key(&id);
        let mut watch = self.shops.remove(&id).unwrap_or_default();
        watch.hunting = hunting;
        // Where the character stands (the coordinates under the minimap): a store read in this
        // scan goes out with it, its merchant within sight of there. Read where the minimap was
        // last (exact or nothing: the digits are only there with the minimap), else looked for.
        let size = (frame.w, frame.h);
        let last = c.minimap_at.filter(|(sz, _)| *sz == size).map(|(_, at)| at);
        let coords = last.and_then(|at| grindwatch::minimap::position(frame, at).map(|xy| (at, xy))).or_else(|| grindwatch::minimap::coordinates(frame));
        watch.position = coords.map(|(_, xy)| xy);
        let position = watch.position;
        let capture = self.shop_saves.0 < SHOP_SAVES && now - self.shop_saves.1 >= 60.0;
        // The scans are recorded (`grindwatch::marketrec`) while the market server asks this
        // tracker for its debug data (`grindwatch::debugreq`): the records of the market go to
        // the server (`marketrec::of_market`), to check there that every row of every store came
        // through. In the test mode for the market reading (`debug/markt-test.flag`, looked for
        // every few seconds only) all records go to `debug/markt-test/` as a walk to replay
        // (`examples/walkreplay.rs`). A client's recording begins with its first scan recorded,
        // its test mode's with its first scan in it (resumed when its market reading ran before).
        if self.market_test.1.is_none_or(|t: f64| now - t >= 5.0) {
            self.market_test = (data_dir().join("debug").join("markt-test.flag").exists(), Some(now));
            if !self.market_test.0 {
                self.market_testing.clear();
            }
        }
        let record = self.market_test.0 || grindwatch::market::debug_sending();
        let begins = if !record {
            None
        } else if !watch.dev {
            Some(false)
        } else if self.market_test.0 && !self.market_testing.contains(&id) {
            Some(known)
        } else {
            None
        };
        if self.market_test.0 {
            self.market_testing.insert(id);
        }
        watch.dev = record;
        // A store or the Shop Search being looked at before the scan: its records go to the
        // server, unless the store is the player's own.
        let (at_store, own) = (watch.at_store(), watch.at_own_store());
        let ocr = &mut self.ocr;
        let mut spent = Duration::ZERO;
        // Dark text on the windows' white.
        let mut read = |img: &Rgba| {
            let o = ocr.as_mut()?;
            let t = Instant::now();
            let (g, f) = prepare_for_ocr_ex(img, 3, true, o.max_dim, Some(true));
            let lines = o.engine.recognize_lines(&g).ok().map(|v| to_native(v, f));
            spent += t.elapsed();
            lines
        };
        let (mut out, dev_scan) = grindwatch::marketrec::scan(&mut watch, frame, now, &mut self.prices, capture, &mut read);
        self.shops.insert(id, watch);
        // Offers of the game's Shop Search: the store's title from the search, no merchant, and no
        // map (the store stands wherever it stands, not where the character is). A piece of gear
        // comes out of the search only with its item window read (checked), unless it could have
        // neither options nor enchantments (`gear::bare`): then no window was read.
        let search = std::mem::take(&mut out.search);
        let search_live: Vec<grindwatch::marketrec::LiveRow> = search.iter().map(grindwatch::marketrec::LiveRow::of_offer).collect();
        if !search.is_empty() {
            let at = chrono::Utc::now().timestamp();
            let server = grindwatch::market::region();
            grindwatch::market::observe(
                search
                    .into_iter()
                    .map(|o| grindwatch::market::Observation {
                        checked: grindwatch::gear::is_gear(&o.row.item) && !grindwatch::gear::bare(&o.row.item),
                        item: o.row.item,
                        price: o.row.price,
                        amount: o.row.amount,
                        kind: o.kind,
                        map: None,
                        server: server.clone(),
                        shop: Some(o.shop),
                        merchant: None,
                        affixes: o.row.affixes,
                        cards: o.row.cards,
                        source: grindwatch::market::SEARCH.to_string(),
                        enchants: o.row.enchants,
                        slots: o.row.slots,
                        pos: None,
                        seen_at: at,
                        reader: reader.clone(),
                    })
                    .collect(),
            );
        }
        // Pieces of equipment that went nowhere for want of their item window: the market page
        // names them, so the player can tell the store was seen and what is missing.
        grindwatch::market::unchecked(std::mem::take(&mut out.unchecked));
        // What the market reading saw and decided, for checking it (`debug/markt-protokoll.txt`).
        let mut notes = std::mem::take(&mut out.notes);
        let dev = std::mem::take(&mut out.dev);
        // Test mode: the scan as part of a recorded walk (`grindwatch::marketrec`, replayed by
        // `examples/walkreplay.rs`): the pictures read, where every panel was, the OCR's lines
        // and what came of it. Kept when it read or handed on something, began the client's
        // recording or saw other panels (`Recorder::record`).
        let rec = dev_scan.and_then(|scan| {
            static REC: Mutex<grindwatch::marketrec::Recorder> = Mutex::new(grindwatch::marketrec::Recorder::new());
            let mut recorder = REC.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(resumed) = begins {
                recorder.begin(id, resumed);
            }
            let info = grindwatch::marketrec::ScanInfo {
                client: id,
                slot: self.order.iter().position(|o| *o == id).unwrap_or(self.order.len()),
                char: self.clients.get(&id).and_then(|c| c.name.clone()),
                map: map.clone(),
                position,
                run: self.wall0.format("%Y-%m-%d %H:%M:%S").to_string(),
                wall: chrono::Local::now(),
                tick: now,
            };
            let mut live = grindwatch::marketrec::Live::of(&out, &notes);
            live.search = search_live;
            recorder.record(info, scan, dev, live)
        });
        // Test mode: the whole frame of the first scan of each store the client opens, with the
        // signs over the merchants and the mouse pointer, which no window shows: what ties a
        // store's title (the sign clicked) to its window can be measured on them.
        let rec = rec.map(|mut r| {
            if let Some(m) = out.merchant.as_ref().filter(|_| out.kind.is_some() && self.market_test.0) {
                if self.whole_frames.0 < WHOLE_FRAMES && self.whole_frames.1.get(&id) != Some(m) {
                    self.whole_frames.1.insert(id, m.clone());
                    self.whole_frames.0 += 1;
                    r.whole = Some(frame.clone());
                }
            }
            r
        });
        // The rows read, for the market thread. Without the map (not read since the last warp
        // or relog) they wait for it in `market_held` and go out with it, unless the character
        // leaves meanwhile (see `market::Held`): the server keeps no price without a map.
        if self.shops.get(&id).is_some_and(|w| w.at_store()) {
            if let Some(c) = self.clients.get_mut(&id) {
                c.market_store_at = now;
            }
        }
        let mut obs = store_observations(&mut out, &map, &reader, &mut notes);
        if let Some(c) = self.clients.get_mut(&id) {
            c.market_read += obs.len();
            // The game opened the character's own vending shop: from now on its client is watched
            // like a hunting one (the shop goes with a lost connection or a lobby screen).
            if out.own && out.kind == Some(grindwatch::market::StoreKind::Vending) {
                if c.vending.is_none() {
                    notes.push("Verkaufsstand eröffnet: der Client wird auf Verbindungsabbruch und Rauswurf beobachtet".to_string());
                }
                c.vending = Some(now);
            }
            notes.splice(0..0, c.market_drops.drain(..));
            if let Some((at, _)) = coords {
                c.minimap_at = Some((size, at));
            }
            let (restored_wait, note) = c.settle_restored();
            notes.extend(note);
            match &map {
                Some(m) if restored_wait => {
                    // The rows of before wait for the name; those of this run go now.
                    let waited = c.market_held.take_from(m, now, 0.0);
                    if !waited.is_empty() {
                        notes.push(format!("Map {}: {} Zeilen, die auf sie gewartet haben, gehen raus", m, waited.len()));
                        obs.extend(waited);
                    }
                }
                Some(m) => {
                    let waited = c.market_held.take(m, now);
                    if !waited.is_empty() {
                        notes.push(format!("Map {}: {} Zeilen, die auf sie gewartet haben, gehen raus", m, waited.len()));
                        obs.extend(waited);
                    }
                }
                None if !obs.is_empty() => {
                    c.market_held.add(obs.drain(..), now);
                    notes.push(format!("Map nicht frisch gelesen: {} Zeilen warten auf sie", c.market_held.len()));
                }
                None => {}
            }
        }
        let stamp = chrono::Local::now().format("%d.%m. %H:%M:%S").to_string();
        let map_label = map.clone().unwrap_or_default();
        if let Some(c) = self.clients.get_mut(&id) {
            c.market_out += obs.len();
            c.keep_market_notes(&notes, &stamp, &map_label, now);
            if let Some((img, _)) = &out.capture {
                c.market_picture = grindwatch::imageops::png_bytes_rgba(img.w, img.h, &img.data).ok();
            }
        }
        if let Some(sent) = self.market_report(id, now) {
            notes.push(sent);
        }
        // Pictures of the scan (test recording, tuning picture) only of the game alone.
        let covered = (rec.is_some() || out.capture.is_some()) && self.shows_other(id);
        let (rec, capture) = if covered {
            notes.push("Bilder verworfen: vom Bildschirm gelesen, ein anderes Fenster lag vor dem Spiel".to_string());
            (None, None)
        } else {
            (rec, out.capture.take())
        };
        // The records of the market go to the server; read from the screen (where another
        // program may have lain in front before), without their pictures. The test mode keeps
        // every record at home.
        let rec = rec.and_then(|r| {
            let test = self.market_test.0;
            let after = self.shops.get(&id);
            let own = own || after.is_some_and(|w| w.at_own_store());
            if own || !grindwatch::marketrec::of_market(&r, at_store || after.is_some_and(|w| w.at_store())) {
                return test.then_some(r);
            }
            let (mut up, keep) = if test { (r.clone(), Some(r)) } else { (r, None) };
            if self.grabber.screen_read(id) {
                up.drop_pictures();
            }
            grindwatch::market::recording(up);
            keep
        });
        if !notes.is_empty() || rec.is_some() {
            let dir = data_dir().join("debug");
            grindwatch::throttle::later(move || {
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join("markt-protokoll.txt");
                // Kept small: past 256 KB the older half goes.
                if std::fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
                    if let Ok(old) = std::fs::read(&path) {
                        let _ = std::fs::write(&path, newer_half(&old));
                    }
                }
                let text: String = notes.iter().map(|n| format!("{stamp}  {who} ({map_label})  {n}\r\n")).collect();
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                    let _ = f.write_all(text.as_bytes());
                }
                if let Some(rec) = rec {
                    let _ = rec.write(&dir.join("markt-test"));
                }
            });
        }
        if !obs.is_empty() {
            grindwatch::market::observe(obs);
        }
        // A tuning picture: only the window, with every text but item rows and window words
        // painted over (see `market_ocr::tuning_picture`).
        if let Some((img, text)) = capture {
            self.shop_saves = (self.shop_saves.0 + 1, now);
            let stem = format!("shop_{}", chrono::Local::now().format("%H%M%S"));
            let dir = data_dir().join("debug");
            grindwatch::throttle::later(move || {
                let _ = std::fs::create_dir_all(&dir);
                let _ = save_png_rgba(&dir.join(format!("{stem}.png")), &img);
                let _ = std::fs::write(dir.join(format!("{stem}.txt")), text);
            });
        }
        spent
    }

    fn read_header(&mut self, id: isize, w: &GameWin, now: f64) {
        if let Some(at) = self.clients.get(&id).and_then(|c| c.basic_at) {
            self.read_basic(id, at, now);
            return;
        }
        let (ox, oy) = self.clients.get(&id).map_or((0, 0), |c| c.win_at);
        let (hw, hh) = (HEADER.0.min(w.w), HEADER.1.min(w.h));
        let Some(img) = self.grab(id, ox, oy, hw, hh) else { return };
        // The same pixels as at the last good read: the same name, no OCR needed. Not while
        // another name waits for its next read (a character standing still would never get it).
        let fp = img.fingerprint();
        if let Some(c) = self.clients.get_mut(&id) {
            if c.header_unchanged(fp, now) {
                c.next_header = now + HEADER_EVERY.0;
                return;
            }
        }
        // The line moved a little (the window dragged): the HP and SP lines are read there too.
        let anchors = names::level_anchors(&img);
        if let (Some(&(lx, ly)), Some(c)) = (anchors.first(), self.clients.get_mut(&id)) {
            c.win_at = (ox + lx as i32 - HUD_L.0, oy + ly as i32 - HUD_L.1);
        }
        // The line read glyph by glyph from its pixels: the exact name with every letter a name
        // may have ("Hödr"), and no OCR needed.
        if let Some((lv, raw)) = names::read_header_exact(&img) {
            let Some(c) = self.clients.get_mut(&id) else { return };
            let before = c.name.clone();
            let mut shared = self.shared.lock().unwrap();
            let why = shared.names.explain(&raw, true);
            let step = c.header_read(Some(lv), &raw, true, &mut shared.names, now);
            drop(shared);
            let text = format!("Zeile über der HP-Leiste aus den Pixeln: Lv.{lv} „{raw}“ ({why}), {}", step_text(&step, c, now));
            self.after_name_read(id, before, step, fp, HEADER_EVERY.0, now);
            self.name_log(id, text, now);
            return;
        }
        // "Lv.52" and nothing after it: the game draws the name as nothing (`names::blank_header`).
        // The character goes by a stand-in while the client has no name of its own: the class in
        // brackets it had from the character window (Alt+V switches), else "(ohne Namen)".
        if let Some(lv) = names::blank_header(&img) {
            let Some(c) = self.clients.get_mut(&id) else { return };
            if c.name.as_deref().is_none_or(names::is_stand_in) || c.confirm {
                let before = c.name.clone();
                let raw = c.name.clone().filter(|n| names::is_stand_in(n)).unwrap_or_else(|| names::stand_in(None));
                let mut shared = self.shared.lock().unwrap();
                let why = shared.names.explain(&raw, true);
                let step = c.header_read(Some(lv), &raw, true, &mut shared.names, now);
                drop(shared);
                let text = format!("Zeile über der HP-Leiste aus den Pixeln: Lv.{lv} ohne Namen (das Spiel zeichnet keinen, Name aus unsichtbaren Zeichen), geführt als „{raw}“ ({why}), {}", step_text(&step, c, now));
                self.after_name_read(id, before, step, fp, HEADER_EVERY.0, now);
                self.name_log(id, text, now);
                return;
            }
        }
        self.ocr_left = self.ocr_left.saturating_sub(1);
        let t = Instant::now();
        let lines = self.ocr_lines(&img, 3, Some(false));
        perf::add(Stage::OcrHeader, t.elapsed());
        let Some(lines) = lines else { return };
        // Only pixel-verified names are used; an unreadable header simply waits for the next read.
        // The name book decides what a read stands for: a slightly misread name of a confirmed
        // character is that character, a new name is taken only after it held for a while, and
        // nothing else ever becomes a character.
        let mut read = names::read_header(&img, &lines);
        // The line is there but OCR made nothing of it (a bright town behind the text): once
        // more with only the glyphs.
        let mut lines = lines;
        if read.is_none() && !anchors.is_empty() {
            self.ocr_left = self.ocr_left.saturating_sub(1);
            if let Some(clean) = self.ocr_lines(&names::text_only(&img), 3, Some(true)) {
                read = names::read_header(&img, &clean);
                lines = clean;
            }
        }
        if read.is_none() {
            let note = format!("kleine Zeile bei {:?}, L von Lv. bei {:?}", (ox, oy), anchors);
            self.name_diag(id, "zeile", &img, &lines, note, now);
        }
        // No line where it was: the window was dragged away, or switched to the big one.
        if read.is_none() && anchors.is_empty() {
            self.find_character_window(id, w, now);
        }
        let ocr: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        let mut text = format!("Zeile über der HP-Leiste mit OCR {ocr:?}: ");
        let Some(c) = self.clients.get_mut(&id) else { return };
        let before = c.name.clone();
        let step = match &read {
            Some((lv, raw)) => {
                let mut shared = self.shared.lock().unwrap();
                text.push_str(&format!("Lv.{lv} „{raw}“ ({})", shared.names.explain(raw, false)));
                c.header_read(Some(*lv), raw, false, &mut shared.names, now)
            }
            None if anchors.is_empty() => {
                text.push_str("keine Zeile „Lv.“ zu sehen");
                NameStep::Junk
            }
            None => {
                text.push_str("Zeile da, Name nicht sicher lesbar");
                NameStep::Junk
            }
        };
        text.push_str(&format!(", {}", step_text(&step, c, now)));
        self.after_name_read(id, before, step, fp, HEADER_EVERY.0, now);
        self.name_log(id, text, now);
    }

    /// Reads the big "Basic Information" window at `at`: name and level like the small line, and
    /// HP, SP and weight for the tick and the full scan.
    fn read_basic(&mut self, id: isize, at: (i32, i32), now: f64) {
        let (bw, bh) = grindwatch::basicinfo::SIZE;
        let Some(img) = self.grab(id, at.0, at.1, bw, bh) else { return };
        self.basic_shot = Some((id, now, img.clone()));
        let fp = img.fingerprint();
        if let Some(c) = self.clients.get_mut(&id) {
            if c.header_unchanged(fp, now) {
                c.next_header = now + BASIC_EVERY;
                return;
            }
        }
        // The full window as before, its name, level and values all in its pixels: no OCR.
        let ocr_due = self.clients.get(&id).is_none_or(|c| c.basic_short || now - c.basic_ocr_at >= BASIC_OCR_EVERY);
        let pixels_only = if ocr_due { None } else { grindwatch::basicinfo::read_pixels(&img) };
        let without_ocr = pixels_only.is_some();
        let (lines, read) = match pixels_only {
            Some(b) => (Vec::new(), Some(b)),
            None => {
                self.ocr_left = self.ocr_left.saturating_sub(1);
                let t = Instant::now();
                // Its black letters only.
                let lines = self.ocr_lines(&grindwatch::basicinfo::ink(&img), 3, Some(true));
                perf::add(Stage::OcrHeader, t.elapsed());
                let Some(lines) = lines else { return };
                if let Some(c) = self.clients.get_mut(&id) {
                    c.basic_ocr_at = now;
                }
                let read = grindwatch::basicinfo::parse(&lines);
                (lines, read)
            }
        };
        // The name from the window's pixels where they show the window (exact, every letter a
        // name may have), OCR's only where they do not; a window whose name the pixels do not
        // give has none (no OCR guess at a name with letters OCR cannot tell).
        // The pixels as they look without the fade around a teleport (`basicinfo::undim`).
        let px = grindwatch::basicinfo::undim(&img);
        let pixel = read.as_ref().map(|b| grindwatch::basicinfo::pixel_name(&px, b.short));
        // The class under the name (in the short window's level row), from the pixels only: it
        // goes with the character's map values.
        let class_px = read.as_ref().and_then(|b| grindwatch::basicinfo::pixel_class(&px, b.short));
        // The game drew nothing at all where the window shows the name (a name of characters it
        // draws as nothing, a Blacksmith on a player's screenshot of 2026-11-15): the character
        // goes by its class in brackets ("(Blacksmith)"), only while the client has no name of
        // its own, so a real name hidden for a moment never becomes one.
        let blank = matches!(pixel, Some(Some(None))) && read.as_ref().is_some_and(|b| grindwatch::basicinfo::blank_name(&px, b.short));
        let may_stand_in = self.clients.get(&id).is_some_and(|c| c.name.as_deref().is_none_or(names::is_stand_in) || c.confirm);
        // The level from the pixels too where they show its label (the full window): OCR reads
        // "Base Lv. 64" as "Base 14/.64" now and then. Only where they do not, OCR's level. In
        // the short window OCR read "Lv.70" as "Lv.7Cl" (level 7 on four PCs from 12.11.2026):
        // its level row from the pixels where it reads, else OCR's.
        let level_px = match &read {
            Some(b) if b.short => grindwatch::basicinfo::pixel_short_level(&px).filter(|l| l.is_some()),
            Some(_) => grindwatch::basicinfo::pixel_level(&px),
            None => None,
        };
        // A character window whose left edge another window of the game covers. On 19.11.2026
        // the hotkey bar lay over the first letter of Mafioso's: the pixels did not show the
        // window, OCR read ")fioso", and from 20:57 on the character had no name for hours while
        // it hunted in an EXP share, nothing of it counted. Where the pixels show the level and
        // the read shows the end of a name (`names::covered_start`), a client waiting for its
        // name keeps the one it carried into the loading screen, at the same level; else, and on
        // a client without a name (after a restart of the tracker), it is the one confirmed name
        // of this player whose run stands at that level and ends so, if there is only one. Never
        // a new name, and never on a client whose name is settled.
        let covered: Option<String> = match (&read, &pixel, level_px) {
            (Some(b), Some(None), Some(Some(level))) => {
                let own = self.clients.get(&id).filter(|c| c.confirm && c.level == Some(level)).and_then(|c| c.name.clone()).filter(|n| names::covered_start(&b.name, n));
                let open = self.clients.get(&id).is_some_and(|c| c.confirm || c.name.is_none());
                own.or_else(|| {
                    if !open {
                        return None;
                    }
                    let book = self.shared.lock().unwrap().names.names.clone();
                    let mut fits = book.into_iter().filter(|n| names::covered_start(&b.name, n) && self.level_runs.runs.get(n).is_some_and(|r| r.level == level));
                    match (fits.next(), fits.next()) {
                        (Some(n), None) => Some(n),
                        _ => None,
                    }
                })
            }
            _ => None,
        };
        let named: Option<(String, bool)> = match (&read, &pixel) {
            (Some(_), Some(Some(Some(n)))) if names::plausible_exact(n) => Some((n.clone(), true)),
            (Some(_), Some(Some(None))) if blank && may_stand_in => match class_px {
                Some(Some(class)) => Some((names::stand_in(Some(class)), true)),
                _ => None,
            },
            // OCR's first row under the title is the class when the name row was lost: no name.
            (Some(b), Some(None)) if names::plausible(&b.name) && !grindwatch::classes::is_class_read(&b.name) => Some((b.name.clone(), false)),
            (Some(_), Some(None)) if covered.is_some() => covered.clone().map(|name| (name, false)),
            _ => None,
        };
        let pixel_text = match &pixel {
            Some(Some(Some(n))) => format!("„{n}“"),
            Some(Some(None)) if blank => "leer, das Spiel zeichnet dort nichts (Name aus unsichtbaren Zeichen)".to_string(),
            Some(Some(None)) => "nicht lesbar".to_string(),
            Some(None) => "Fenster in den Pixeln nicht gefunden".to_string(),
            None => "-".to_string(),
        };
        let pixel_text = match &covered {
            Some(n) if matches!(named, Some((_, false))) && named.as_ref().is_some_and(|(taken, _)| taken == n) => format!("{pixel_text}; Anfang des Namens verdeckt, der Rest passt zu „{n}“ auf derselben Stufe"),
            _ => pixel_text,
        };
        let level_from = match level_px {
            Some(Some(_)) => " (aus den Pixeln)",
            Some(None) => " (Zeile in den Pixeln, Zahl nicht lesbar)",
            None => "",
        };
        // HP, SP and weight from the pixels too where they show the full window: OCR loses them
        // most of the time and misreads the weight's maximum now and then ("15800" for 5800).
        // Where the pixels show the window, only they count; a row they do not read is not read.
        let values_px = read.as_ref().filter(|b| !b.short).and_then(|_| grindwatch::basicinfo::pixel_values(&px));
        let read = read.map(|b| {
            let b = match &named {
                Some((n, true)) => grindwatch::basicinfo::Basic { name: n.clone(), ..b },
                _ => b,
            };
            let b = match values_px {
                Some(v) => grindwatch::basicinfo::Basic { hp: v.hp, sp: v.sp, weight: v.weight, ..b },
                None => b,
            };
            match level_px {
                Some(level) => grindwatch::basicinfo::Basic { level, ..b },
                None => b,
            }
        });
        if read.as_ref().is_none_or(|b| b.level.is_none()) || named.is_none() {
            self.name_diag(id, "fenster", &img, &lines, format!("Basic Information bei {:?}: {:?}, Name aus den Pixeln: {}, Version {}", at, read, pixel_text, env!("CARGO_PKG_VERSION")), now);
        } else if read.as_ref().is_some_and(|b| b.hp.is_none() || b.sp.is_none() || (!b.short && b.weight.is_none())) && self.name_saves < NAME_SAVES && !self.shows_other(id) {
            // Name read, but no HP, SP or weight: one picture per client and run shows why (never
            // one with another window in front).
            if let Some(c) = self.clients.get_mut(&id).filter(|c| !c.vitals_diag) {
                c.vitals_diag = true;
                self.name_saves += 1;
                let win = self.order.iter().position(|o| *o == id).unwrap_or(0);
                let stem = format!("werte_{}_{}", win, chrono::Local::now().format("%H%M%S"));
                let mut text = format!("Basic Information bei {:?}: {:?}", at, read);
                for l in &lines {
                    text.push_str(&format!("\n{:>5.0} {:>5.0} {:>4.0}x{:<3.0} {}", l.x, l.y, l.w, l.h, l.text));
                }
                let (dir, img) = (data_dir().join("debug"), img.clone());
                grindwatch::throttle::later(move || {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = save_png_rgba(&dir.join(format!("{stem}.png")), &img);
                    let _ = std::fs::write(dir.join(format!("{stem}.txt")), text);
                });
            }
        }
        let ocr: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        let Some(c) = self.clients.get_mut(&id) else { return };
        let Some(b) = read else {
            let text = format!("Basic Information bei {at:?}: nicht erkannt (OCR {ocr:?}), Fehlversuch {}", c.basic_misses + 1);
            // Not there on a few reads in a row (closed, switched to the small line, dragged
            // away, or a tooltip over it): looked for anew.
            c.basic_misses += 1;
            c.next_header = now + HEADER_EVERY.1;
            if c.basic_misses >= 3 {
                c.basic_lost += 1;
                c.basic_at = None;
                c.basic_misses = 0;
                c.header_fp = None;
                c.basic_weight = None;
            }
            self.name_log(id, text, now);
            return;
        };
        c.basic_misses = 0;
        let before = c.name.clone();
        let mut text = format!(
            "Basic Information ({}{}) bei {at:?}: OCR-Name „{}“, Stufe {}{level_from}, Name aus den Pixeln: {pixel_text}, Klasse {}",
            if b.short { "klein" } else { "groß" },
            if without_ocr { ", nur Pixel" } else { "" },
            b.name,
            b.level.map_or("nicht lesbar".to_string(), |l| l.to_string()),
            match class_px {
                Some(Some(class)) => class,
                Some(None) => "nicht lesbar",
                None => "-",
            }
        );
        let step = match (b.level, &named) {
            // A name read exactly counts also while the level row is not to be seen (the user's
            // hotkey bar over the lower half of the window: -Sandra- and ThisIsAFK! without a name
            // for half an hour on 2026-10-16); OCR's name only with its level.
            (level, Some((n, exact))) if level.is_some() || *exact => {
                let mut shared = self.shared.lock().unwrap();
                text.push_str(&format!(" ({})", shared.names.explain(n, *exact)));
                c.header_read(level, n, *exact, &mut shared.names, now)
            }
            _ => NameStep::Junk,
        };
        // Taken without a level: the EXP table counts with the level the character's run holds
        // until the window shows one.
        if matches!(step, NameStep::Took { .. }) && c.level.is_none() {
            if let Some(lv) = c.name.as_ref().and_then(|n| self.level_runs.runs.get(n)).map(|r| r.level) {
                c.stats.level = lv;
            }
        }
        text.push_str(&format!(", {}", step_text(&step, c, now)));
        // The short window shows no weight: the last one read is no longer to be seen. Where the
        // pixels show the window, a weight they do not read is gone (the hotkey bar over it): the
        // last one must not go on as if it were read. OCR keeps the last one over a read it lost.
        c.basic_weight = match values_px {
            _ if b.short => None,
            Some(_) => b.weight,
            None => b.weight.or(c.basic_weight),
        };
        c.basic_bar_over = values_px.is_some_and(|v| v.bar_over);
        c.basic_short = b.short;
        // The EXP bars: the short window prints the base share, the full one draws both bars.
        // The full one without a bar where its level row has one (`base_bar_left_out`): the
        // highest level. Then no bar of before goes on: -Sandra-'s last fill of level 69 (99.8 %)
        // counted as 681 million EXP of level 70 on 2026-10-20.
        let level_bars = if b.short { Vec::new() } else { grindwatch::basicinfo::level_bars(&img) };
        if !level_bars.is_empty() {
            c.max_level = false;
            // A bar on the level taken for the highest: it is not (the game raised it).
            if b.level.is_some() && self.level_runs.top_level == b.level {
                self.level_runs.top_level = None;
                self.level_runs.dirty = true;
            }
        } else if !b.short
            && grindwatch::basicinfo::base_bar_left_out(&px)
            // Below the game's highest level a window without a bar is no highest level (level 70
            // until the patch of 12.11.2026, 80 since).
            && b.level.or(c.level).map_or(true, |l| l >= grindwatch::exptable::TOP_LEVEL)
        {
            if !c.max_level {
                text.push_str(", Höchststufe: kein EXP-Balken im Fenster");
            }
            c.max_level = true;
            if b.level.is_some() && self.level_runs.top_level != b.level {
                self.level_runs.top_level = b.level;
                self.level_runs.dirty = true;
            }
        }
        c.basic_bars = match b.exp {
            _ if c.max_level => None,
            Some(f) => Some(Bars { base: Some(f), job: None, len: 1000, consistent: true, base_px: ((f * 1000.0).round() as u32, 1000), job_px: (0, 0) }),
            None => {
                let bars = level_bars;
                bars.first().map(|&(b0, len)| {
                    let job = bars.get(1).copied();
                    Bars {
                        base: Some(b0 as f64 / len as f64),
                        job: job.map(|(j, l)| j as f64 / l.max(1) as f64),
                        len,
                        consistent: true,
                        base_px: (b0, len),
                        job_px: job.unwrap_or((0, 0)),
                    }
                })
            }
        }
        .or(if c.max_level { None } else { c.basic_bars });
        // The small window's share ("Exp. 45.3 %") goes to the bar's steps as read, beside the
        // EXP strip: a step of 0.1 % is a ninth of a strip pixel, and the rate of a character
        // switched to the bar (`barsteps::by_bar`) rests on the length with the most steps.
        if let Some(Bars { len: 1000, base_px: (px, _), .. }) = c.basic_bars.filter(|_| b.exp.is_some() && !c.max_level) {
            c.stats.steps.update(now, px, 1000);
        }
        let (hp_max, sp_max) = (b.hp.map(|v| v.max), b.sp.map(|v| v.max));
        let held = |v: Option<Vital>, before: Option<u32>| v.filter(|v| before == Some(v.max));
        let b = grindwatch::basicinfo::Basic { hp: held(b.hp, c.basic_max.0), sp: held(b.sp, c.basic_max.1), ..b };
        c.basic_max = (hp_max.or(c.basic_max.0), sp_max.or(c.basic_max.1));
        // A value held back is read again even if the picture stays the same.
        let again = (hp_max.is_some() && b.hp.is_none()) || (sp_max.is_some() && b.sp.is_none());
        c.basic_read = Some(b);
        self.after_name_read(id, before, step, fp, BASIC_EVERY, now);
        // The class goes to the name the window shows, once the client goes by that name.
        if let (Some(Some(class)), Some((n, _))) = (class_px, &named) {
            let shown = self.clients.get(&id).and_then(|c| c.name.as_deref()) == Some(n.as_str());
            if shown && self.map_values.classes.get(n).map(String::as_str) != Some(class) {
                self.map_values.classes.insert(n.clone(), class.to_string());
                self.classes_dirty = true;
            }
        }
        self.name_log(id, text, now);
        if let Some(c) = self.clients.get_mut(&id).filter(|_| again) {
            c.header_fp = None;
        }
    }

    /// Looks for the character window when it is not where it was: the small line anywhere in
    /// the picture (with its HP and SP lines below it), else the Basic Information window (full or
    /// short) among the classic windows, and when none of them is it, by OCR of the top left and,
    /// more rarely, of the whole picture.
    fn find_character_window(&mut self, id: isize, w: &GameWin, now: f64) {
        let Some(c) = self.clients.get_mut(&id) else { return };
        if now < c.ui_search_at || c.loading || c.out_of_game() {
            return;
        }
        // One search a tick over all clients; this one is due again at the next tick.
        if self.ui_searches_left == 0 {
            return;
        }
        self.ui_searches_left -= 1;
        c.ui_search_at = now + UI_SEARCH;
        let whole = now >= c.ui_full_at;
        let Some(frame) = self.grab(id, 0, 0, w.w, w.h) else { return };
        let (vw, vh) = vitals::AREA;
        for (lx, ly) in names::level_anchors(&frame) {
            let at = (lx as i32 - HUD_L.0, ly as i32 - HUD_L.1);
            let (hp, sp) = vitals::read_vitals(&frame.crop(at.0, at.1, vw, vh));
            if hp.is_some() || sp.is_some() {
                if let Some(c) = self.clients.get_mut(&id) {
                    (c.win_at, c.header_fp, c.next_header) = (at, None, now);
                    c.ui_full_gap = UI_SEARCH_FULL;
                }
                self.name_log(id, format!("Suche: Zeile über der HP-Leiste bei {at:?} gefunden"), now);
                return;
            }
        }
        // The classic windows by their title button, each read until one is the character window.
        let (bw, bh) = grindwatch::basicinfo::SIZE;
        let buttons = grindwatch::basicinfo::windows(&frame);
        let mut others = Vec::new();
        for at in buttons.iter().copied().take(6) {
            // Each read counts against the tick's OCRs (`OCR_PER_TICK`); the rest at the next search.
            if self.ocr_left == 0 {
                break;
            }
            self.ocr_left -= 1;
            let crop = frame.crop(at.0, at.1, bw, bh);
            let lines = self.ocr_lines(&grindwatch::basicinfo::ink(&crop), 3, Some(true)).unwrap_or_default();
            if grindwatch::basicinfo::parse(&lines).is_none() {
                self.name_diag(id, "kandidat", &crop, &lines, format!("Fenster mit Titelknopf bei {:?}, kein Charakterfenster", at), now);
                others.push(lines.first().map_or(String::new(), |l| l.text.clone()));
                continue;
            }
            if let Some(c) = self.clients.get_mut(&id) {
                (c.basic_at, c.basic_misses, c.header_fp, c.next_header) = (Some(at), 0, None, now);
                c.ui_full_gap = UI_SEARCH_FULL;
            }
            self.name_log(id, format!("Suche: Basic Information am Titelknopf bei {at:?} gefunden"), now);
            return;
        }
        // Else OCR of the top left, and more rarely of the whole picture; with this tick's OCRs
        // used up, at the next search.
        if self.ocr_left == 0 {
            self.name_log(id, format!("Suche: kein Charakterfenster ({} Fenster mit Titelknopf, keins davon: {others:?}; OCR oben links beim nächsten Mal)", buttons.len()), now);
            return;
        }
        self.ocr_left -= 1;
        let corner = frame.crop(0, 0, frame.w.min(640), frame.h.min(420));
        let mut lines = self.ocr_lines(&corner, 2, Some(true)).unwrap_or_default();
        // The whole picture is read in tiles at twice its size, several OCRs at once: only with
        // OCRs of the tick left, and less often while it finds nothing (`UI_SEARCH_FULL_MAX`).
        if grindwatch::basicinfo::title(&lines).is_none() && whole && self.ocr_left >= 2 {
            if let Some(c) = self.clients.get_mut(&id) {
                c.ui_full_at = now + c.ui_full_gap;
                c.ui_full_gap = (c.ui_full_gap * 2.0).min(UI_SEARCH_FULL_MAX);
            }
            lines = self.ocr_tiles(&frame, true);
            self.ocr_left = 0;
        }
        let Some(t) = grindwatch::basicinfo::title(&lines) else {
            let text = format!("Suche: kein Charakterfenster ({} Fenster mit Titelknopf, keins davon: {others:?}; OCR oben links ohne Titel)", buttons.len());
            self.name_log(id, text, now);
            return;
        };
        let (dx, dy) = grindwatch::basicinfo::FROM_TITLE;
        let at = (t.x.round() as i32 + dx, t.y.round() as i32 + dy);
        if let Some(c) = self.clients.get_mut(&id) {
            (c.basic_at, c.basic_misses, c.header_fp, c.next_header) = (Some(at), 0, None, now);
            c.ui_full_gap = UI_SEARCH_FULL;
        }
        self.name_log(id, format!("Suche: Basic Information über OCR des Titels „{}“ bei {at:?} gefunden", t.text), now);
    }

    /// Keeps, every 10 seconds, which character each window shows (`windownames`): name, level,
    /// map and EXP strip of every window with a confirmed name in the game, and its game process
    /// where Windows tells it (GameGuard hides it from the tracker, then 0). Names not taken over
    /// yet after a restart stay in the file until they are too old or the window has a name.
    fn save_window_names(&mut self, now: f64) {
        if now < self.window_names_saved + 10.0 {
            return;
        }
        self.window_names_saved = now;
        let unix = chrono::Utc::now().timestamp();
        let ids: Vec<isize> = self.clients.keys().copied().collect();
        let mut out = Vec::new();
        for id in ids {
            let known = self.clients.get(&id).and_then(|c| c.process);
            let process = known.or_else(|| platform::window_process(id));
            let Some(c) = self.clients.get_mut(&id) else { continue };
            c.process = process;
            if c.confirm || c.out_of_game() || c.loading {
                continue;
            }
            // Also without a level read and without an EXP strip (the classic look): see
            // `windownames::matches_without_strip`.
            let (Some(name), Some(map)) = (c.name.clone(), c.map.clone()) else { continue };
            let ((base_px, job_px), level) = (c.strip_px.unwrap_or_default(), c.level.unwrap_or(0));
            let (pid, started) = c.process.unwrap_or((0, 0));
            out.push(windownames::Entry { hwnd: id, pid, started, name, level, map, fresh: c.map_fresh, base_px, job_px, saved: unix });
        }
        // A window that has its name again (read or taken over) needs no old one any more.
        let named = |hwnd: isize| self.clients.get(&hwnd).is_some_and(|c| c.name.is_some());
        let left: Vec<windownames::Entry> = self.window_names.iter().filter(|e| !named(e.hwnd) && unix - e.saved <= windownames::MAX_AGE_SECS).cloned().collect();
        self.window_names = left;
        for e in &self.window_names {
            if !out.iter().any(|o| o.hwnd == e.hwnd) {
                out.push(e.clone());
            }
        }
        grindwatch::writer::later(windownames::FILE, move || {
            let _ = windownames::save(&data_dir().join(windownames::FILE), &out);
        });
    }

    /// Gives a window without a name after a restart the name it showed before, when it still is
    /// that character (`windownames::matches`): the same window (and game process, where Windows
    /// tells it), the same map, the EXP strip as it was or a little further. Waits for the map and
    /// a readable strip; anything that does not fit drops the old name, and the name is read as
    /// always. A window that had no EXP strip and shows none now (the classic look, its bars in a
    /// character window maybe covered) gets it back on the same map after a restart's pause
    /// (`windownames::matches_without_strip`).
    fn restore_name(&mut self, id: isize, w: &GameWin, now: f64) {
        let Some(i) = self.window_names.iter().position(|e| e.hwnd == id) else { return };
        let e = self.window_names[i].clone();
        let age = chrono::Utc::now().timestamp() - e.saved;
        let process = platform::window_process(id);
        if !windownames::same_process(&e, process) || age > windownames::MAX_AGE_SECS {
            self.window_names.remove(i);
            self.name_log(id, format!("Nach dem Neustart: „{}“ nicht übernommen (anderer Spielprozess oder {} s Pause)", e.name, age), now);
            return;
        }
        let Some(map) = self.clients.get(&id).and_then(|c| c.map.clone()) else { return };
        let map = if same_map(&map, &e.map) { e.map.clone() } else { map };
        let known = self.shared.lock().unwrap().names.contains(&e.name);
        let level = (e.level > 0).then_some(e.level);
        let Some(bars) = self.grab(id, 0, w.h as i32 - STRIP_H as i32, w.w, STRIP_H).and_then(|s| read_bars(&s)) else {
            if e.has_strip() {
                return;
            }
            self.window_names.remove(i);
            if !known || !windownames::matches_without_strip(&e, process, &map, age) {
                let text = format!("Nach dem Neustart: „{}“ nicht übernommen (ohne EXP-Leiste: Karte {} statt {}, {} s Pause{})", e.name, map, e.map, age, if known { "" } else { ", nicht in der Namensliste" });
                self.name_log(id, text, now);
                return;
            }
            self.name_log(id, format!("Nach dem Neustart: „{}“ übernommen (dasselbe Spielfenster, Karte {}, ohne EXP-Leiste, {} s Pause)", e.name, map, age), now);
            let Some(c) = self.clients.get_mut(&id) else { return };
            let step = NameStep::Took { switched: c.take(level, e.name.clone()) };
            self.after_name_read(id, None, step, 0, HEADER_EVERY.0, now);
            return;
        };
        self.window_names.remove(i);
        if !known || !windownames::matches(&e, process, &map, bars.base_px, bars.job_px, age) {
            let text = format!(
                "Nach dem Neustart: „{}“ nicht übernommen (Karte {} statt {}, EXP-Leiste Base {:?} Job {:?} statt {:?} {:?} vor {} s{})",
                e.name,
                map,
                e.map,
                bars.base_px,
                bars.job_px,
                e.base_px,
                e.job_px,
                age,
                if known { "" } else { ", nicht in der Namensliste" }
            );
            self.name_log(id, text, now);
            return;
        }
        let run = if process.is_some() && e.pid != 0 { "derselbe Spielprozess" } else { "dasselbe Spielfenster" };
        self.name_log(id, format!("Nach dem Neustart: „{}“ übernommen ({}, Karte {}, EXP-Leiste wie vor {} s)", e.name, run, map, age), now);
        let Some(c) = self.clients.get_mut(&id) else { return };
        let step = NameStep::Took { switched: c.take(level, e.name.clone()) };
        self.after_name_read(id, None, step, 0, HEADER_EVERY.0, now);
    }

    /// Sends what a client without a name for `namereport::AFTER_SECS` read to the market server
    /// (`namereport`), once per client and run: its last lines of the name log and a picture of
    /// the Basic Information window where it was found, else of the strip with the line over the
    /// HP bar. A name the reader misses on a player's PC is seen on the server PC without asking
    /// him for files. A window read from the visible screen sends no picture (`screen_read`): it
    /// could show another program in front of the game.
    fn name_report(&mut self, id: isize, now: f64) {
        let Some(w) = self.win(id) else { return };
        let Some(c) = self.clients.get_mut(&id) else { return };
        c.name_reported = true;
        self.name_reports += 1;
        let mut lines: Vec<String> = c.name_lines.iter().cloned().collect();
        let (what, (x, y), (pw, ph)) = match c.basic_at {
            Some(at) => ("fenster", at, grindwatch::basicinfo::SIZE),
            None => ("zeile", c.win_at, (HEADER.0.min(w.w), HEADER.1.min(w.h))),
        };
        let Some(img) = self.grab(id, x, y, pw, ph) else { return };
        let png = if self.grabber.screen_read(id) {
            lines.push(SCREEN_NO_PICTURE.to_string());
            Vec::new()
        } else {
            let Ok(png) = grindwatch::imageops::png_bytes_rgba(img.w, img.h, &img.data) else { return };
            png
        };
        let with = if png.is_empty() { "ohne Bild".to_string() } else { format!("Bild {what}") };
        grindwatch::market::name_report(namereport::NameReport::new((w.w, w.h), what, &lines, &png));
        let text = format!("Meldung an den Marktserver geschickt ({} Zeilen, {with}, {} s ohne Namen)", lines.len(), (now - self.clients.get(&id).map_or(now, |c| c.first_seen)) as i64);
        self.name_log(id, text, now);
    }

    /// Sends a client's market log to the market server (`marketreport`), once per client and
    /// run: when its market reading has noted things for `marketreport::AFTER_SECS` and still not
    /// one store row went out. Rows held back on a player's PC (no map, no merchant, gear without
    /// its item window) never reach the server; so the server PC sees why without asking him for
    /// files. The line for the market log when it went.
    fn market_report(&mut self, id: isize, now: f64) -> Option<String> {
        if self.market_reports >= marketreport::PER_RUN || !grindwatch::market::diagnostics() {
            return None;
        }
        let w = self.win(id)?;
        let slot = self.order.iter().position(|o| *o == id).unwrap_or(0) + 1;
        let clients = self.clients.len();
        let c = self.clients.get_mut(&id)?;
        if c.market_reported || c.market_out > 0 || !c.market_since.is_some_and(|t| now - t >= marketreport::AFTER_SECS) {
            return None;
        }
        c.market_reported = true;
        self.market_reports += 1;
        let map = match (&c.map, c.map_fresh, c.map_by_minimap) {
            (None, _, _) => "noch keine gelesen".to_string(),
            (Some(m), true, false) => format!("{m} (frisch, aus dem Namensfeld)"),
            (Some(m), true, true) => format!("{m} (frisch, aus dem Bild der Minimap)"),
            (Some(m), false, _) => format!("{m} (nicht frisch: seit dem letzten Warp oder Relog nicht bestätigt)"),
        };
        let reads: Vec<&str> = c.map_reads.iter().map(String::as_str).collect();
        let state = vec![
            format!("Client {slot} von {clients}, Name {}", if c.name.is_some() { "gelesen" } else { "nicht gelesen" }),
            format!("Map: {map}"),
            format!("Letzte Lesungen des Map-Namens: {}", if reads.is_empty() { "keine".to_string() } else { reads.join(" | ") }),
            format!("Ladenzeilen gelesen: {}, rausgegangen: {}, warten gerade auf die Map: {}", c.market_read, c.market_out, c.market_held.len()),
            format!("Erster Eintrag im Markt-Protokoll vor {} s", (now - c.market_since.unwrap_or(now)) as i64),
        ];
        let mut lines: Vec<String> = c.market_lines.iter().cloned().collect();
        let store_picture = c.market_picture.take();
        // Rows waiting for the map: the top right corner (minimap, map box, coordinates) says why
        // the map was not read; else the newest store window. None from a window read from the
        // visible screen: it could show another program in front of the game.
        let no_map = !(c.map.is_some() && c.map_fresh) || !c.market_held.is_empty();
        let (kind, picture) = if self.grabber.screen_read(id) {
            lines.push(SCREEN_NO_PICTURE.to_string());
            (marketreport::PICTURE_STORE, None)
        } else if no_map {
            let (cw, ch) = (marketreport::CORNER.0.min(w.w), marketreport::CORNER.1.min(w.h));
            let corner = self.grab(id, (w.w - cw) as i32, 0, cw, ch).and_then(|img| grindwatch::imageops::png_bytes_rgba(img.w, img.h, &img.data).ok());
            // The corner itself may be the first read from the screen.
            (marketreport::PICTURE_CORNER, corner.filter(|_| !self.grabber.screen_read(id)))
        } else {
            (marketreport::PICTURE_STORE, store_picture)
        };
        let mut r = marketreport::MarketReport::new((w.w, w.h), &state, &lines, picture.as_deref());
        if !r.png.is_empty() {
            r.picture = kind.to_string();
        }
        let with_picture = if r.png.is_empty() { "ohne Bild" } else if no_map { "mit Bild der Minimap-Ecke" } else { "mit Ladenbild" };
        grindwatch::market::market_report(r);
        Some(format!("Meldung an den Marktserver geschickt ({} Zeilen, {with_picture}, noch keine Ladenzeile rausgegangen)", lines.len()))
    }

    /// One line of the name log (`debug/namen-protokoll.txt`) for a client without a name, or
    /// confirming one after a lobby screen: which way its name was read this time, what OCR and
    /// the pixels gave, what the name book made of it. The same line again only after
    /// `NAME_LOG_EVERY` seconds. A player whose character stays at "Name wird erkannt…" sends this
    /// one file: it says where the name got lost.
    fn name_log(&mut self, id: isize, what: String, now: f64) {
        let Some(c) = self.clients.get_mut(&id) else { return };
        if c.name.is_some() && !c.confirm {
            c.name_log = None;
            c.name_lines.clear();
            return;
        }
        let report = c.name.is_none() && !c.name_reported && !c.name_lines.is_empty() && now - c.first_seen >= namereport::AFTER_SECS && self.name_reports < namereport::PER_RUN && grindwatch::market::diagnostics();
        if c.name_log.as_ref().is_some_and(|(t, at)| *t == what && now - at < NAME_LOG_EVERY) {
            if report {
                self.name_report(id, now);
            }
            return;
        }
        c.name_log = Some((what.clone(), now));
        let win = self.order.iter().position(|o| *o == id).unwrap_or(0);
        let line = format!("{}  {}  Client {}  {}\r\n", chrono::Local::now().format("%d.%m.%Y %H:%M:%S"), env!("CARGO_PKG_VERSION"), win + 1, what);
        c.name_lines.push_back(line.trim_end().to_string());
        while c.name_lines.len() > namereport::MAX_LINES {
            c.name_lines.pop_front();
        }
        if report {
            self.name_report(id, now);
        }
        grindwatch::writer::later(NAME_LOG, move || {
            let dir = data_dir().join("debug");
            let path = dir.join(NAME_LOG);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > NAME_LOG_MAX) {
                let _ = std::fs::rename(&path, dir.join(NAME_LOG.replace(".txt", ".alt.txt")));
            }
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                use std::io::Write;
                let _ = f.write_all(line.as_bytes());
            }
        });
    }

    /// Keeps the picture of a read that found no name and what OCR made of it
    /// (`debug/name_<window>_<time>_<what>.png/.txt`): a client without a name for a minute
    /// shows why, also on a friend's PC. Only the window read, never the whole picture, and none
    /// with another window in front (`shows_other`).
    fn name_diag(&mut self, id: isize, what: &str, img: &Rgba, lines: &[TextLine], note: String, now: f64) {
        if self.shows_other(id) {
            return;
        }
        let Some(c) = self.clients.get_mut(&id) else { return };
        if c.name.is_some() || now - c.first_seen < NAME_DIAG_AFTER || self.name_saves >= NAME_SAVES {
            return;
        }
        // Every read of a few seconds, then a long pause.
        if now - c.name_diag_from > NAME_DIAG_EVERY {
            c.name_diag_from = now;
        }
        if now - c.name_diag_from > 6.0 {
            return;
        }
        self.name_saves += 1;
        let win = self.order.iter().position(|o| *o == id).unwrap_or(0);
        let stem = format!("name_{}_{}_{}{}", win, chrono::Local::now().format("%H%M%S"), what, self.name_saves);
        let mut text = note;
        for l in lines {
            text.push_str(&format!("\n{:>5.0} {:>5.0} {:>4.0}x{:<3.0} {}", l.x, l.y, l.w, l.h, l.text));
        }
        let dir = data_dir().join("debug");
        let img = img.clone();
        grindwatch::throttle::later(move || {
            let _ = std::fs::create_dir_all(&dir);
            let _ = save_png_rgba(&dir.join(format!("{stem}.png")), &img);
            let _ = std::fs::write(dir.join(format!("{stem}.txt")), text);
        });
    }

    /// What follows a read of the name from either window (`before`: the name until then, `fp`:
    /// the pixels read, `every`: seconds to the next read while the name holds).
    fn after_name_read(&mut self, id: isize, before: Option<String>, step: NameStep, fp: u64, every: f64, now: f64) {
        let Some(c) = self.clients.get_mut(&id) else { return };
        // A name still to be confirmed after a lobby screen is read as often as an unknown one.
        c.next_header = now + if c.name.is_some() && !c.confirm { every } else { HEADER_EVERY.1 };
        c.header_fp = (step != NameStep::Junk).then_some(fp);
        if step != NameStep::Junk {
            c.read_at = now;
        }
        if step == NameStep::Junk || c.name.is_none() {
            return;
        }
        // The header shows the same character (not another one being read).
        if c.switch.is_none() {
            c.name_seen = now;
        }
        let first = step == NameStep::Took { switched: false };
        let switched = step == NameStep::Took { switched: true };
        // The character logged out to another one: what was open for it is no incident.
        if switched {
            if let Some(w) = before.and_then(|b| self.watches.get_mut(&b)) {
                w.clear(now);
            }
        }
        // The kill total continues after a restart of the tracker.
        if first || switched {
            let t = c.name.as_ref().and_then(|n| self.kills_total.get(n)).copied().unwrap_or_default();
            c.kill_total = t.kills;
            c.kill_total_secs = t.secs;
            c.kill_clock = None;
            c.party_total = t.party;
            c.party_total_secs = t.party_secs;
            c.party_clock = None;
        }
        if switched {
            c.chats.clear();
        }
    }

    /// Reads the client's chat windows that are due (see `grindwatch::chatwins`): each one through
    /// the OCR when its text changed, and what EXP and pickups the counting windows brought.
    fn read_chats(&mut self, id: isize, now: f64) -> ChatTick {
        let Some(due) = self.clients.get(&id).map(|c| c.chats.due(now)) else { return ChatTick::default() };
        for i in due {
            if self.ocr_left == 0 || self.ocr.is_none() {
                break;
            }
            let Some(c) = self.clients.get_mut(&id) else { break };
            let plan = c.chats.plan(i, now);
            let (x, y, _, h) = plan.rect;
            let Some(area) = self.grab(id, x, y, plan.w, h) else { continue };
            // A window of any size: a big one is read where its newest lines are, like a normal
            // one (see `chatbox::read_part_n`), so its OCR costs no more and keeps its scale.
            let part = read_part_n(&area, plan.slots, plan.w);
            let mask = text_mask(&part);
            let Some(c) = self.clients.get_mut(&id) else { break };
            let Some(scale) = c.chats.want_ocr(i, mask_fingerprint(&mask), now) else { continue };
            self.ocr_left -= 1;
            let Some(o) = self.ocr.as_mut() else { break };
            let t = Instant::now();
            let (g, s) = prepare_mask(mask, scale, o.max_dim);
            let lines = o.engine.recognize_lines(&g).ok().map(|v| slot_lines(&v, s, part.h));
            perf::add(Stage::OcrChat, t.elapsed());
            if let (Some(lines), Some(c)) = (lines, self.clients.get_mut(&id)) {
                c.chats.take(i, now, lines, &self.parser);
            }
        }
        self.clients.get_mut(&id).map_or_else(ChatTick::default, |c| c.chats.settle(now))
    }

    fn update_client(&mut self, id: isize, now: f64) {
        let Some(w) = self.win(id) else { return };
        let _client = perf::client(id);
        let Some(c) = self.clients.get(&id) else { return };
        if c.minimized || c.display.is_some() || w.w < 400 || w.h < 300 {
            return;
        }
        // Out of the game there is no name to read. The HP/SP lines show at once when the game
        // is back, sooner than the next full scan.
        if c.out_of_game() {
            let (vw, vh) = vitals::AREA;
            let (ox, oy) = c.win_at;
            let back = self.grab(id, ox, oy, vw.min(w.w), vh.min(w.h)).is_some_and(|img| {
                let (hp, sp) = vitals::read_vitals(&img);
                hp.is_some() || sp.is_some()
            });
            match self.clients.get_mut(&id) {
                Some(c) if back => {
                    c.lobby_step(now, Seen::Hud);
                }
                _ => return,
            }
        }
        let Some(c) = self.clients.get(&id) else { return };
        if now >= c.next_header && self.ocr_left > 0 {
            self.read_header(id, &w, now);
        }
        // After a restart of the tracker (every update): the name this window showed before, when
        // the game, the map and the EXP strip still fit (see `windownames`).
        let Some(c) = self.clients.get(&id) else { return };
        if c.name.is_none() && !c.loading && !c.out_of_game() && self.window_names.iter().any(|e| e.hwnd == id) {
            self.restore_name(id, &w, now);
        }
        let Some(c) = self.clients.get(&id) else { return };
        // Nothing counts for the character until its name is read again after a lobby screen.
        if c.name.is_none() || c.loading || c.confirm {
            return;
        }
        // Monsters seen dying on this window, and own casts that killed without an HP bar: while
        // the battle log only repeats one EXP pair, they stand for the kills it cannot show
        // (settled inside read_chats).
        let seen = self.kills.lock().unwrap().wins.get(&id).map(|w| (w.died, w.total, w.visible));
        if let Some(c) = self.clients.get_mut(&id) {
            let alone = c.kill_source == KillSource::OwnExp;
            let died = c.casts.kills(now, seen.map(|k| k.0), seen.map(|k| k.1), seen.map_or(0, |k| k.2), alone);
            c.chats.mob_kills(now, died);
        }
        // A leech (the switch "Leech" in its row, see `grindwatch::leech`): every chat window is
        // read at least every 2 s, for the game's line when its hiding ends.
        let name_now = self.clients.get(&id).and_then(|c| c.name.clone());
        let leech = name_now.clone().filter(|n| self.notifier.as_ref().is_some_and(|nt| nt.state().cfg.is_leech(n)));
        if let Some(n) = &name_now {
            // For the sound's own check (`grindwatch::sound`).
            grindwatch::leech::mark(n, leech.is_some());
        }
        if let Some(c) = self.clients.get_mut(&id) {
            c.chats.watch(leech.is_some(), now);
        }
        let mut chat = self.read_chats(id, now);
        let hits = std::mem::take(&mut chat.hits);
        let hide = std::mem::take(&mut chat.hide);
        // Its damage per second: the own hits of this read (see `grindwatch::dps`). What they
        // add to it also goes to the "Map gesamt" line (`mapstay`), like its kills: not while the
        // map is in doubt or another character takes over the window.
        let mut fought = None;
        if !hits.is_empty() {
            if let Some(c) = self.clients.get_mut(&id) {
                fought = c.dps.add(now, &hits);
                if let (Some(f), Some(name), None, None) = (fought, &c.name, &c.doubt, &c.switch) {
                    self.stays.add_damage(name, f);
                }
            }
        }
        // The reads of that window with new lines, for the sample of the damage per second
        // (`dps_report`).
        if let (Some(read), Some(c)) = (chat.hit_read.take().filter(|r| !r.fresh.is_empty() || r.pending), self.clients.get_mut(&id)) {
            let own = || hits.iter().filter(|h| !h.taken);
            c.hit_log.push_back(HitLog { at: now, read, own: own().count() as u32, damage: own().map(|h| h.dmg as u64).sum(), fought });
            while c.hit_log.len() > HIT_LOG {
                c.hit_log.pop_front();
            }
        }
        // Mini bosses (when switched on, the MVP page): the first hit between a character and
        // one brings the sound, a message per Telegram or WhatsApp (each its own switch) and a
        // line on top (see `miniboss`).
        let sound = grindwatch::miniboss::sound_on();
        let message = !hits.is_empty() && self.notifier.as_ref().is_some_and(|n| n.state().cfg.miniboss_msg);
        if (sound || message) && !hits.is_empty() {
            if let Some((name, map)) = self.clients.get(&id).and_then(|c| Some((c.name.clone()?, c.map.clone()))) {
                let met = self.minibosses.fights(&name, now, &hits);
                for boss in &met {
                    self.alerts.push(match &map {
                        Some(m) => trf!("{}: Miniboss {} ({})", name, boss, m),
                        None => trf!("{}: Miniboss {}", name, boss),
                    });
                    if message {
                        self.miniboss_note(&name, boss, map.as_deref(), now);
                    }
                }
                if sound && !met.is_empty() && self.minibosses.ring(now) {
                    grindwatch::sound::play(grindwatch::sound::Sound::Miniboss, &name, &met.join(", "));
                }
            }
        }
        // Mini bosses left alive (see `bossmarks`): while a character fights one, its coordinates
        // are read every tick. When it gets away (a teleport, another map, its death), a mark
        // stays where it fought, on the cards of the characters on that map and on the MVP page,
        // until a character meets it again.
        let who = self.clients.get(&id).and_then(|c| Some((c.name.clone()?, c.map.clone().filter(|_| c.doubt.is_none() && c.switch.is_none()))));
        if let Some((name, map)) = who {
            if grindwatch::bossmarks::book().wants_position(&name, map.as_deref(), now, &hits) {
                let (pos, side) = self.read_minimap(id, (w.w, w.h));
                let unix = self.wall(now).timestamp();
                if let Some(c) = self.clients.get_mut(&id) {
                    let dead = c.hp.is_some_and(|v| v.cur == 0);
                    let tick = grindwatch::bossmarks::Tick { char: &name, map: map.as_deref(), pos, side, dead, picked_up: !chat.items.is_empty(), hits: &hits };
                    let changes = grindwatch::bossmarks::book().tick(&tick, now, unix);
                    for change in changes {
                        c.map_event(change.log_line());
                    }
                }
            }
        }
        // WoE-Clips (when switched on): the character's hits on players and the players it knocked
        // down; a kill makes a clip for it and for the characters that hit that player shortly
        // before (see `deathclip::WoeWatch`).
        let slain = std::mem::take(&mut chat.slain);
        if let Some(c) = self.clients.get(&id).filter(|_| grindwatch::deathclip::woe_enabled()) {
            if let Some(name) = c.name.clone() {
                let unix = self.wall(now).timestamp_millis() as f64 / 1000.0;
                grindwatch::deathclip::woe_lines(&name, c.map.as_deref(), id, unix, &hits, &slain);
            }
        }
        // MVP announcements and the game's boss alarm in this client's chat (see `mvp`): the
        // timers of the MVP tab, and a message when switched on. All clients show an
        // announcement; the book takes it once.
        let mvp_lines = std::mem::take(&mut chat.mvp);
        if !mvp_lines.is_empty() && grindwatch::mvp::enabled() {
            let who = self.clients.get(&id).and_then(|c| c.name.clone()).unwrap_or_default();
            let unix = self.wall(now).timestamp();
            for (line, s) in mvp_lines {
                let change = grindwatch::mvp::book().heard(&who, &line, &s, unix);
                if let Some(c) = change {
                    use grindwatch::mvp::Kind;
                    let (what, due) = match c.kind {
                        Kind::Spawned => ("spawn", Some(unix / 600)),
                        Kind::Killed => ("kill", Some(unix / 600)),
                        Kind::DueIn(_) => ("due", c.due),
                    };
                    self.mvp_note(grindwatch::mvp::note_key(&c.mvp, what, due), grindwatch::mvp::message(&c, unix), false);
                }
            }
        }
        // Alone on its map (among the clients here), a character shares EXP with nobody.
        let solo = self.clients.get(&id).and_then(|c| c.map.clone()).map_or(false, |m| {
            !self.clients.iter().any(|(o, oc)| *o != id && !oc.out_of_game() && oc.map.as_ref().map_or(false, |om| same_map(om, &m)))
        });
        let (bar_total, frozen, cover, mobs) = {
            let k = self.kills.lock().unwrap();
            let w = k.wins.get(&id);
            (w.map(|w| w.total), frozen_since(w, Instant::now()).is_some(), w.map_or(0.0, |w| w.cover), w.map_or(0, |w| w.visible))
        };
        // HP and SP: the lines of the small window every tick, or the numbers of the big one as
        // often as it is read.
        let (vw, vh) = vitals::AREA;
        let big = self.clients.get_mut(&id).and_then(|c| c.basic_at.map(|_| c.basic_read.take()));
        let (hp, sp) = match big {
            Some(read) => read.map_or((None, None), |b| (b.hp, b.sp)),
            None => {
                let (ox, oy) = self.clients.get(&id).map_or((0, 0), |c| c.win_at);
                self.grab(id, ox, oy, vw, vh).map_or((None, None), |img| vitals::read_vitals(&img))
            }
        };
        let bars = self.grab(id, 0, w.h as i32 - STRIP_H as i32, w.w, STRIP_H).and_then(|s| read_bars(&s));
        // Own casts: the SP every tick, from the big window's pixels (no OCR) with its weight
        // (an SP item shows there) and EXP bars, or from the small window's line.
        let full_at = self.clients.get(&id).filter(|c| !c.basic_short).and_then(|c| c.basic_at);
        let cast_read = match full_at {
            Some(at) => {
                let (bw, bh) = grindwatch::basicinfo::SIZE;
                let taken = self.basic_shot.take().filter(|(i, t, _)| *i == id && *t == now).map(|(_, _, img)| img);
                taken.or_else(|| self.grab(id, at.0, at.1, bw, bh)).map(|img| {
                    let v = grindwatch::basicinfo::pixel_values(&grindwatch::basicinfo::undim(&img));
                    let lb = grindwatch::basicinfo::level_bars(&img);
                    let px = match lb.as_slice() {
                        [b, j, ..] => Some((b.0, j.0)),
                        _ => None,
                    };
                    (v.as_ref().and_then(|v| v.sp).map(|s| s.cur), v.and_then(|v| v.weight).map(|w| w.0), px)
                })
            }
            None => Some((sp.map(|s| s.cur), None, bars.as_ref().map(|b| (b.base_px.0, b.job_px.0)))),
        };
        // Its HUD gone from the reads of this tick and the last: its full scan comes now. The big
        // window counts by its pixels of this tick (`cast_read`): its own read (`hp`, `sp`) comes
        // only every few ticks, and on the highest level the EXP strip shows no bar.
        let window_seen = full_at.is_some() && cast_read.as_ref().is_some_and(|(sp, weight, px)| sp.is_some() || weight.is_some() || px.is_some());
        if let Some(c) = self.clients.get_mut(&id) {
            if hp.is_some() || sp.is_some() || bars.is_some() || window_seen {
                c.hud_tick = true;
                c.hud_misses = 0;
            } else if c.hud_tick {
                c.hud_misses += 1;
                if c.hud_misses >= HUD_LOST_TICKS {
                    c.hud_tick = false;
                    c.hud_misses = 0;
                    c.scan_now = true;
                }
            }
        }
        self.watch_toggles(id, frozen);
        if let (Some((cast_sp, cast_weight, cast_bars)), Some(c)) = (cast_read, self.clients.get_mut(&id)) {
            c.casts.read(now, cast_sp, cast_weight, cast_bars);
        }
        // The status icons under the minimap: control states (Stun and the like) on the
        // character, for how a death came about. Not in a town, nor while the icons of the game
        // are still being read.
        let town = self.clients.get(&id).and_then(|c| c.name.as_ref()).and_then(|n| self.watches.get(n)).is_some_and(|w| w.in_town());
        let cc = match grindwatch::statusicons::icons().zip(grindwatch::statusicons::area(w.w, w.h)) {
            Some((icons, (x, y, aw, ah))) if !town && !frozen => self.grab(id, x, y, aw, ah).map(|img| icons.read(&img)),
            _ => None,
        };
        // The leech's alarms: a monster attacks it (the game's "Miss" over it, its HP down, a line
        // of damage taken), and its hiding ends (the game's line in the chat). Not while its
        // picture stands still or a map loads; no "Miss" looked for in a town.
        let loading = self.clients.get(&id).is_none_or(|c| c.loading);
        if let Some(name) = leech.as_ref().filter(|_| !frozen && !loading) {
            let found = match grindwatch::leech::miss_area(w.w, w.h) {
                Some((x, y, aw, ah)) if !town => {
                    let t = Instant::now();
                    let found = self.grab(id, x, y, aw, ah).map(|img| grindwatch::leech::find_miss(&img, w.h)).unwrap_or_default();
                    perf::add(Stage::Grabs, t.elapsed());
                    found
                }
                _ => Vec::new(),
            };
            let misses = found.iter().map(|m| (m.x, m.y)).collect();
            let look = grindwatch::leech::Look {
                hp: hp.map(|v| (v.cur, v.max)),
                misses,
                hit_lines: hits.iter().filter(|h| h.taken).map(|h| h.dmg).collect(),
                // Its own lines have no name in front; a party member's name its own.
                hide: hide.iter().filter(|(who, _)| who.as_deref().is_none_or(|who| grindwatch::names::same_name(who, name))).map(|(_, on)| *on).collect(),
            };
            let alarms = self.leeches.entry(name.clone()).or_default().look(now, &look);
            for (k, a) in alarms.iter().enumerate() {
                use grindwatch::leech::Alarm;
                let line = match a {
                    Alarm::Missed => trf!("{}: Leech angegriffen (Miss)", name),
                    Alarm::Hit(d) => trf!("{}: Leech angegriffen ({} Schaden)", name, grindwatch::util::fmt_int(*d as u64)),
                    Alarm::Uncloaked => trf!("{}: Leech nicht mehr im Cloak", name),
                };
                // What set it off, and the HP with it (a "Miss" with the HP never falling may be
                // one over a character on the same spot).
                let seen = match a {
                    Alarm::Missed => format!("{:?} in {}x{}, HP {:?}", found, w.w, w.h, hp.map(|v| (v.cur, v.max))),
                    _ => format!("HP {:?}, Schadenszeilen {:?}, Cloak-Zeilen {:?}", hp.map(|v| (v.cur, v.max)), look.hit_lines, look.hide),
                };
                // The first alarm sounds (the cloak's wins, see `leech::Watch::look`).
                if k == 0 {
                    grindwatch::leech::play(a, name, &seen);
                }
                leech_note(name, &format!("{a:?}: {seen}"));
                self.alerts.push(line);
            }
        }
        let table = &self.table;
        let Some(c) = self.clients.get_mut(&id) else { return };
        if let Some(b) = &bars {
            c.strip_px = Some((b.base_px, b.job_px));
        }
        let name = c.name.clone().unwrap_or_default();
        let bars = bars.map(|b| {
            *c.bar_lens.entry(b.len).or_default() += 1;
            b.with_len(typical_bar_len(&c.bar_lens).unwrap_or(b.len))
        });
        // Without the EXP strip (the classic look): the bars of the big character window.
        let bars = bars.or(c.basic_at.and(c.basic_bars));
        // The game's damage messages: a line read, or a fall of the HP while the battle log shows
        // EXP or item lines (`DamageLines`). Not from a picture that stands still or a loading
        // screen.
        let log_lately = c.chats.log_seen().is_some_and(|t| now - t < DAMAGE_LOG_LATELY);
        let hp_seen = if frozen || c.loading { None } else { hp };
        c.damage_lines.look(hp_seen, hits.len(), log_lately);
        c.hp = hp.or(c.hp);
        c.sp = sp.or(c.sp);
        // A fight on the HUD: HP or SP falling again and again, no log needed.
        c.fought = !frozen && !c.loading && c.fight.look(now, hp, sp);
        if !frozen && sp.is_some_and(|v| v.max > 0 && v.share() < SP_DRY) {
            c.sp_dry_at = now;
        }
        // Only this tick's own reading counts for HP 0, never the one carried over.
        let watch = self.watches.entry(name.clone()).or_insert_with(|| CharWatch::new(&name));
        if !frozen && !c.loading {
            watch.observe(now, hp, sp, mobs);
            watch.hits(now, &hits);
            if let Some(cc) = cc {
                watch.states(now, cc);
            }
        }
        let was_dead = watch.dead();
        // Also from a picture that stands still: a dead character lies where nothing may move.
        self.events.extend(watch.hp(now, hp, !c.loading));
        // Dead HP that is no death yet (HP 1 without the EXP penalty seen): the game's death box
        // decides, looked for by the full scan, now rather than in up to 20 s.
        if !c.loading && !watch.dead() && hp.is_some_and(|v| v.max > grindwatch::notify::HP_DEAD_MAX && v.cur <= grindwatch::notify::HP_DEAD_MAX) {
            c.scan_now = true;
        }
        if watch.dead() != was_dead {
            let what = if was_dead { "lebt wieder" } else { "HP 0/1 gelesen" };
            death_note(&name, &format!("{} ({:?}, Autohunt {:?}, Map {})", what, hp, c.autohunt, c.map.as_deref().unwrap_or("?")));
            if !was_dead {
                death_evidence(&name, watch.cause(), &c.chats);
            }
        }
        let header_level = c.level.filter(|_| c.level_confirmed());
        // On the game's highest level (`LevelRuns::top_level`, seen in any character window)
        // also while its own window's level row is hidden (the level then from its run).
        let level_now = header_level.unwrap_or(c.stats.level);
        if level_now > 0 && Some(level_now) == self.level_runs.top_level {
            c.max_level = true;
        }
        let max_level = c.max_level;
        let st = &mut c.stats;
        if c.fought {
            st.rt.hunt.fight(now);
        }
        // The header's level, once readings agree, is what the EXP table uses.
        if let Some(l) = header_level {
            st.level = l;
        }
        // At the highest level there is no bar any more, and none of before goes on.
        st.rt.max_level = max_level;
        if max_level {
            st.bars = None;
        }
        if c.chats.found() && st.chat_gain0.is_none() {
            st.chat_gain0 = Some(st.rt.bar.gained);
        }
        if chat.read && st.chat_since.is_none() {
            st.chat_since = Some(now);
        }
        if st.chat_since.is_some() && st.weight_at_chat.is_none() {
            st.weight_at_chat = c.weight.map(|w| w.0);
        }
        let gain_before = st.rt.hunt.last_gain;
        // The read of the window EXP counts from (its own line memory followed it already).
        let ChatTick { exp: exp_read, items: pickups, .. } = chat;
        let (exp_raw, exp_out) = exp_read.map_or((None, None), |(r, o)| (Some(r), Some(o)));
        let exp_tick = exp_raw.is_some();
        let setup = ExpSetup { parser: &self.parser, table, ptable: &self.ptable, hunt_cfg: &self.hunt_cfg, idle_secs: self.cfg.idle_pause_secs as f64, tolerance_pct: self.cfg.tolerance_pct };
        let counted = st.tick_exp(now, bars.filter(|_| !max_level), exp_raw.as_deref().zip(exp_out), c.chats.exp_window().map(|w| w.slots()), &setup);
        // The EXP bar fell: with dead HP around it, the death penalty (see `CharWatch::exp_drop`).
        if let Some(at) = st.rt.bar_drop.take() {
            if let Some(w) = self.watches.get_mut(&name) {
                let ev = w.exp_drop(at);
                death_note(&name, &format!("EXP-Balken gefallen ({}, Map {})", if w.dead() { "HP 0/1 gelesen" } else { "HP nicht tot" }, c.map.as_deref().unwrap_or("?")));
                if ev.is_some() {
                    death_evidence(&name, w.cause(), &c.chats);
                }
                self.events.extend(ev);
            }
        }
        // Every level from start to end against the EXP table (see `grindwatch::levelrun`).
        let unix = chrono::Utc::now().timestamp();
        if let Some(done) = self.level_runs.feed(&name, header_level, now, unix, &counted, table) {
            let _ = grindwatch::levelrun::append_csv(&levelup_log_path(), &name, &done);
            save_later(level_runs_path(), &self.level_runs);
        }
        // The battle log against the table, per bar pixel (see `grindwatch::needbook`).
        if let Some((lv, lines, frac)) = counted.stretch {
            self.needs.add(lv, &name, lines, frac, unix);
        }
        // Its spans to the market server, which adds them up over all trackers (dropped unless
        // the player shares map values).
        if let Some(s) = counted.span {
            grindwatch::market::exp_stretches(vec![(name.clone(), grindwatch::mapshare::Stretch::of(&s, now, unix))]);
        }
        // The character's earlier hunts, once: the market database's pieces of this
        // installation where it runs, else its totals per map.
        if !self.pace.seeded.contains(&name) {
            let m = &self.cfg.market;
            let pieces = grindwatch::pace::pieces_in_db(&data_dir().join(grindwatch::market::DB_FILE), &m.install_id, &grindwatch::mapshare::char_key(&m.map_secret, &name));
            let totals: Vec<(&str, &grindwatch::mapshare::OwnTotals)> = self.own_maps.maps.iter().filter_map(|(map, chars)| chars.get(&name).map(|t| (map.as_str(), t))).collect();
            self.pace.seed(&name, pieces, &totals);
        }
        // Base EXP messages finalized in this tick: one per monster killed (with the time each
        // was first read, and its base EXP).
        let exp_vals: Vec<(f64, u64)> = if exp_tick { st.rt.last_exp.clone() } else { Vec::new() };
        // On the highest base level, its job EXP lines alone: one per monster killed there.
        let job_kills = if exp_tick { st.rt.last_job.len() as u64 } else { 0 };
        let exp_works = st.rt.session.lines > st.rt.session.est_lines;
        let est_kills = if exp_tick { st.rt.last_estimated.len() as u64 } else { 0 };
        let est_vals: Vec<(f64, u64)> = if exp_tick { st.rt.last_estimated.clone() } else { Vec::new() };
        if st.rt.session.lines > c.probe_lines {
            if let Some(p) = self.kills.lock().unwrap().probe.clone().filter(|p| p.active(Instant::now())) {
                // The base EXP of each new message too, to tell who shares EXP, and how many
                // seconds before this row it was first read ("2370@1.9").
                let vals: Vec<String> = exp_vals.iter().map(|v| format!("{}@{:.1}", v.1, now - v.0)).collect();
                killwatch::append(
                    "killprobe_exp.csv",
                    &format!(
                        "{};{};{};{};{};{};{}\r\n",
                        p.ms(Instant::now()),
                        id,
                        name,
                        c.map.as_deref().unwrap_or(""),
                        st.rt.session.lines,
                        st.rt.session.base,
                        vals.join("|")
                    ),
                );
            }
            c.probe_lines = st.rt.session.lines;
        }
        if let Some(k) = st.rt.hunt.new_problem {
            self.alerts.push(format!("{}: {}", name, k.shown()));
        }
        for inc in st.rt.hunt.incidents.iter_mut().filter(|i| i.end.is_some() && !i.logged) {
            inc.logged = true;
            let wa = self.wall0 + chrono::Duration::milliseconds((inc.start * 1000.0) as i64);
            let wb = inc.end.map(|e| self.wall0 + chrono::Duration::milliseconds((e * 1000.0) as i64));
            log_incident(&name, inc.kind.label(), wa, wb);
        }
        // Never through the time outside the game: after a lobby screen it counts from the return.
        // Loot picked up counts like EXP: a character hunting where it gets none still hunts.
        let quiet_since = st.rt.hunt.last_sign().or(st.chat_since).unwrap_or(now).max(c.back_at);
        // A dead character also lies still without EXP, with the icon on: that is no hanging
        // autohunt.
        let dead = self.watches.get(&name).is_some_and(|w| w.dead());
        let stuck = c.autohunt == Some(AutoHunt::On)
            && !dead
            && now - quiet_since >= STUCK_NO_EXP
            && c.position.map_or(false, |p| now - p.1 >= STUCK_STILL);
        // The bars around each use tell SP potions from heal potions.
        if !frozen {
            let share = |v: Option<Vital>| v.filter(|v| v.max > 0).map(|v| v.share());
            c.pots.vitals(now, share(hp), share(sp));
        }
        // SP potions used up while the inventory is closed (so they could not be counted): the SP
        // ran dry after the last EXP and nothing comes in although autohunt is on. Only for a
        // character in pots mode known to drink SP potions.
        let pots_on = self.notifier.as_ref().is_some_and(|n| {
            let st = n.state();
            st.cfg.pots_active(&name) && !st.cfg.pot_items(&name, false).is_empty()
        });
        let sigs = self.notifier.as_ref().map_or(Vec::new(), |n| n.state().cfg.sp_sigs(&name));
        let pots_seen = c.pots.stock(&sigs, now).is_some_and(|s| s.count > 0 && s.age < 120.0);
        if pots_on
            && !frozen
            && c.pot_stage < 2
            && !pots_seen
            && c.autohunt == Some(AutoHunt::On)
            && !c.in_town()
            && now - quiet_since >= SP_DRY_NO_EXP
            && c.sp_dry_at >= quiet_since - 60.0
        {
            self.events.push(NotifyEvent { char: name.clone(), what: What::SpDry { since: quiet_since }, map: c.map_shown(now).cloned(), at: now, cause: None, since: None });
            c.pot_stage = 2;
            c.pot_guess = true;
        } else if c.pot_guess && now - quiet_since < 30.0 && c.sp.is_some_and(|v| v.share() > 0.5) {
            // Hunting again with full SP: new potions.
            c.pot_stage = 0;
            c.pot_guess = false;
        }
        match (stuck, c.stuck_since) {
            (true, None) => {
                c.stuck_since = Some(c.position.map_or(now, |p| p.1).max(quiet_since));
                self.alerts.push(trf!("{}: Autohunt hängt, steht still ohne EXP", name));
            }
            (false, Some(start)) => {
                let wall = |t: f64| self.wall0 + chrono::Duration::milliseconds((t * 1000.0) as i64);
                log_incident(&name, "Autohunt hing (steht still ohne EXP)", wall(start), Some(wall(now)));
                c.stuck_since = None;
            }
            _ => {}
        }
        let priced: Vec<(String, u32, Option<(String, u32)>)> = pickups.into_iter().map(|(n, k)| {
            let p = self.prices.lookup(&n);
            (n, k, p)
        }).collect();
        // The items the player wants a message for (Telegram/WhatsApp page, "Bestimmte Items").
        let wanted = if priced.is_empty() { Vec::new() } else { self.notifier.as_ref().map_or(Vec::new(), |n| n.state().cfg.items_msg.clone()) };
        let Some(c) = self.clients.get_mut(&id) else { return };
        // No map read for longer than `MAP_HOLD` since a loading screen: what waited for it goes
        // to no map, and nothing waits any more until a map is read (see `MapDoubt`).
        for p in c.doubt_expired(now) {
            log_pickup(p.wall, &name, "", &p.item, p.amount, p.zeny);
        }
        // Its stay on the map it farms: a short visit elsewhere, or a longer map change. Not on
        // a map in doubt: it may be the one left.
        if let (Some(map), None, None) = (&c.map, &c.switch, &c.doubt) {
            self.stays.visit(&name, map, now, chrono::Utc::now().timestamp(), same_map);
        }
        let halted = c.hunt_halted();
        let st = &mut c.stats;
        // Hunting time on the map for the per-map loot log: battle log with item messages read,
        // autohunt on. Not for the map values while the autohunt is halted (`hunt_halted`).
        let hunting = c.chats.found() && st.loot_ever && c.autohunt == Some(AutoHunt::On);
        match (&c.map, hunting, st.loot_clock) {
            // The map in doubt: the time waits for it.
            (Some(_), true, Some(t)) if c.doubt.is_some() => {
                if let (Some(d), None) = (c.doubt.as_mut().filter(|d| !d.stale), &c.switch) {
                    d.loot_secs += now - t;
                }
                st.loot_clock = Some(now);
            }
            (Some(map), true, Some(t)) => {
                self.loot_log_dirty |= self.loot_log.add_time(&name, map, now - t);
                if c.switch.is_none() {
                    self.stays.add_time(&name, now - t);
                }
                if !halted {
                    self.map_values.loot_time(&name, map, now - t, chrono::Utc::now().timestamp());
                }
                st.loot_clock = Some(now);
            }
            (Some(_), true, None) => st.loot_clock = Some(now),
            _ => st.loot_clock = None,
        }
        // Only loot from farming counts: items received in a trade, bought at an NPC or taken
        // from storage also show "You got …", but then autohunt is off. A monster's drop is
        // picked up one piece at a time (in the logs: 5.681 pickups of 1, 3 of 2, every larger
        // stack came from a trade or the storage).
        // Loot counts while autohunt runs, and not while another character's name shows in the
        // header (a character change on this client).
        let farming = c.autohunt == Some(AutoHunt::On) && c.switch.is_none();
        let mut looted = false;
        for (raw, amount, price) in priced {
            st.loot_ever = true;
            if !farming || amount > MAX_DROP_STACK {
                continue;
            }
            looted = true;
            c.loot_watch.pickup(now);
            if let Some(card) = card_name(&raw, price.as_ref().map(|p| p.0.as_str())) {
                // A chosen card goes out as a card too, even with the card switch off.
                let w = self.watches.entry(name.clone()).or_insert_with(|| CharWatch::new(&name));
                self.events.push(w.card(now, &card));
            } else {
                let item = price.as_ref().map_or(raw.as_str(), |p| p.0.as_str());
                if grindwatch::config::item_listed(&wanted, item) {
                    let w = self.watches.entry(name.clone()).or_insert_with(|| CharWatch::new(&name));
                    self.events.push(w.item(now, item));
                }
            }
            if let Some(map) = &c.map {
                let item = price.as_ref().map_or(raw.as_str(), |p| p.0.as_str());
                let zeny = price.as_ref().map(|p| p.1 as u64 * amount as u64);
                match c.doubt.as_mut() {
                    // The map in doubt: the pickup waits for it, after `MAP_HOLD` it has none.
                    Some(d) if !d.stale => d.loot.push(HeldPickup { at: now, wall: chrono::Local::now(), item: item.to_string(), amount, zeny }),
                    Some(_) => log_pickup(chrono::Local::now(), &name, "", item, amount, zeny),
                    None => {
                        log_pickup(chrono::Local::now(), &name, map, item, amount, zeny);
                        if let Some(z) = zeny {
                            self.loot_log.add_pickup(&name, map, item, amount, z);
                            self.stays.add_pickup(&name, item, amount, z);
                            self.map_values.pickup(&name, map, item, amount, chrono::Utc::now().timestamp());
                            self.loot_log_dirty = true;
                        }
                    }
                }
            }
            match price {
                Some((item, sell)) => {
                    let zeny = sell as u64 * amount as u64;
                    st.loot_times.push_back((now, item.clone(), amount, zeny));
                    let e = st.loot.entry(item).or_default();
                    e.0 += amount;
                    e.1 += zeny;
                    st.loot_zeny += zeny;
                }
                None => *st.loot_unknown.entry(raw).or_default() += amount,
            }
        }
        while st.loot_times.front().map_or(false, |l| l.0 < now - RATE_WINDOW - 60.0) {
            st.loot_times.pop_front();
        }
        // The weight rose while it farms: something picked up, read or not (`farm_weight`).
        let weighed = farm_weight(&mut c.weight_up, farming);
        let looted = looted || weighed;
        // Without EXP the loot shows the hunt goes on (the status line, see `HuntMonitor::loot`).
        if looted {
            st.rt.hunt.loot(now, &self.hunt_cfg);
        }
        // EXP or loot this tick: a long steady run that stops for 5 minutes is reported. On the
        // highest level no EXP comes, and loot alone comes far apart: on 3.11.2026, seven
        // characters on Clock Tower B2F, Holycashcow and -Sandra- (level 70) went five minutes
        // without a pickup while they walked on hunting, and were told "keine EXP und kein Zeny
        // mehr". There its walking counts too: a hanging autohunt stands still (Khabib at 20:12,
        // ten minutes on one spot).
        let gained = st.rt.hunt.last_gain.is_some() && st.rt.hunt.last_gain != gain_before;
        let walked = std::mem::take(&mut c.walked) && c.max_level;
        // A long fight without a kill (a boss) is no stop: the HUD shows it.
        let fought = c.fought;
        if c.name.is_some() && c.switch.is_none() {
            let w = self.watches.entry(name.clone()).or_insert_with(|| CharWatch::new(&name));
            w.set_max_level(c.max_level);
            self.events.extend(w.progress(now, gained || looted || walked || fought, !c.minimized));
        }
        let before = (c.kill_total, c.kill_total_secs);
        c.count_kills(now, KillInput { solo, exp_works, exp: &exp_vals, job: job_kills, est: est_kills, bar_total, cover });
        c.note_extra(now, &est_vals);
        let base = c.stats.rt.session.base;
        let hunting = farming && !c.out_of_game() && !c.loading && !c.confirm;
        c.exp_quiet.track(now, hunting, base, bar_total, weighed);
        if c.switch.is_none() {
            let (kills, secs) = (c.kill_total.saturating_sub(before.0), c.kill_total_secs - before.1);
            match c.doubt.as_mut() {
                // The map in doubt: the kills wait for it.
                Some(d) => {
                    if !d.stale {
                        d.kills += kills;
                        d.kill_secs += secs.max(0.0);
                    }
                }
                None => self.stays.add_kills(&name, kills, secs),
            }
        }
        // The map values (see `grindwatch::mapshare`): what grew while it hunted on its map. Not
        // while the map is in doubt: the counters' last mark stays, and once the map is confirmed
        // what grew since goes to it (`MapLogs::book`). Nor while the autohunt is halted
        // (`hunts_for_map`): its marks move on, so that time stays out.
        if let (Some(name), Some(map), None) = (&c.name, &c.map, &c.doubt) {
            let hunting = c.hunts_for_map();
            let st = &c.stats;
            // At the highest level its 0 EXP say nothing about the map's EXP (Khabib_Normagomedov's
            // quarters at level 70 on 2026-10-20 went out as hunting there without EXP).
            let exact = !c.max_level
                && st.rt.session.lines > st.rt.session.est_lines
                && st.rt.session.estimated_share(600.0).map_or(true, |x| x < 0.5)
                && exp_delivering(c.chats.exp_seen(), st.bar_moved_at, now);
            let party = c.partners.as_ref().is_some_and(|p| !p.is_empty());
            self.map_values.progress(name, id, map, now, chrono::Utc::now().timestamp(), hunting, exact.then(|| st.base_total()), c.kill_total, c.kill_total_secs, c.level, party);
        }
        if let Some(name) = c.name.clone() {
            let t = KillTotal { kills: c.kill_total, secs: c.kill_total_secs, timed: true, party: c.party_total, party_secs: c.party_total_secs };
            if self.kills_total.get(&name) != Some(&t) {
                self.kills_total.insert(name, t);
                self.kills_total_dirty = true;
            }
        }
    }

    fn view(&self, c: &Client, now: f64, kills: &HashMap<isize, WinKills>) -> CharView {
        let (kill_count, kills_per_h) = kill_view(c, now);
        // Potions, in pots mode only: all SP items together and all heal items together, each of
        // them, and what else is used up and not counted (the bars hint at a potion but it is not
        // settled yet, or the player took it out).
        let used = c.pots.consumables();
        let (sp_sigs, hp_sigs, removed, pots_mode, pots_auto): (Vec<grindwatch::pots::Sig>, Vec<grindwatch::pots::Sig>, Vec<bool>, Option<bool>, bool) = match (&c.name, &self.notifier) {
            (Some(name), Some(n)) => {
                let st = n.state();
                let removed = used.iter().map(|u| st.cfg.pot_removed(name, false, &u.sig) || st.cfg.pot_removed(name, true, &u.sig)).collect();
                let (mode, auto) = (st.cfg.pots_mode(name), st.cfg.pots_auto(name));
                // Out of pots mode nothing about potions shows.
                if !mode.unwrap_or(auto) {
                    (Vec::new(), Vec::new(), Vec::new(), mode, auto)
                } else {
                    (st.cfg.pot_sigs(name, false), st.cfg.pot_sigs(name, true), removed, mode, auto)
                }
            }
            _ => Default::default(),
        };
        let pots_active = pots_mode.unwrap_or(pots_auto);
        let loot_off = match (&c.name, &self.notifier) {
            (Some(name), Some(n)) => n.state().cfg.loots_nothing(name),
            _ => false,
        };
        let vname = c.name.as_deref().unwrap_or("");
        // The forecasts by the plain calculation, before the correction learnt from earlier
        // ones (see `learn_forecasts`).
        let mut forecast_raw: [Option<f64>; 5] = [None; 5];
        // None of them in the potion tab read whole: none left (shown only, no message: after
        // every restart of the tracker it would come again).
        let mut sp_stock = c.pots.stock_seen(&sp_sigs, now);
        let mut hp_stock = c.pots.stock_seen(&hp_sigs, now);
        for (stock, kind) in [(&mut sp_stock, grindwatch::prognose::Kind::Sp), (&mut hp_stock, grindwatch::prognose::Kind::Hp)] {
            if let Some(s) = stock.as_mut() {
                forecast_raw[kind.index()] = learned_stock(&self.usage, &self.forecasts, vname, c.map_shown(now).map(String::as_str), kind, s);
            }
        }
        let items_of = |sigs: &[grindwatch::pots::Sig]| {
            let mut shown = Vec::new();
            let mut items = Vec::new();
            for sig in sigs {
                let seen = c.pots.item(sig);
                // Two signatures of one item show once.
                if let Some((id, ..)) = seen {
                    if shown.contains(&id) {
                        continue;
                    }
                    shown.push(id);
                }
                let uses = used.iter().find(|u| grindwatch::pots::same(&u.sig, sig)).map_or(0, |u| u.uses);
                items.push(PotItem { sig: grindwatch::pots::sig_hex(sig), name: grindwatch::pots::known_name(sig), icon: seen.as_ref().map(|s| Arc::new(s.1.clone())), count: seen.map(|s| s.2), uses, removed: false });
            }
            items
        };
        let (pot_items, heal_items) = (items_of(&sp_sigs), items_of(&hp_sigs));
        let mut pot_open = Vec::new();
        for (u, removed) in used.iter().zip(removed) {
            let counted = sp_sigs.iter().chain(&hp_sigs).any(|s| grindwatch::pots::same(s, &u.sig));
            if !counted && !grindwatch::pots::never_a_potion(&u.sig) && (removed || u.promising) {
                pot_open.push(PotItem { sig: grindwatch::pots::sig_hex(&u.sig), name: grindwatch::pots::known_name(&u.sig), icon: Some(Arc::new(u.icon.clone())), count: Some(u.count), uses: u.uses, removed });
            }
        }
        let pots_on = !sp_sigs.is_empty();
        let heal_on = !hp_sigs.is_empty();
        // Converters: the elements its autohunt uses, each with what the inventory showed.
        let seen = c.pots.converters();
        let (elements, conv_open) = match (&c.name, &self.notifier) {
            (Some(name), Some(n)) => {
                let st = n.state();
                let open = seen
                    .iter()
                    .filter(|s| s.3 > 0 && st.cfg.conv_removed(name, s.0))
                    .map(|s| ConvItem { element: s.0, icon: Some(Arc::new(s.1.clone())), count: Some(s.2), uses: s.3 })
                    .collect();
                (st.cfg.conv_elements(name), open)
            }
            _ => Default::default(),
        };
        let conv_items: Vec<ConvItem> = elements
            .iter()
            .map(|e| {
                let s = seen.iter().find(|s| s.0 == *e);
                ConvItem { element: *e, icon: s.map(|s| Arc::new(s.1.clone())), count: s.map(|s| s.2), uses: s.map_or(0, |s| s.3) }
            })
            .collect();
        let conv = c.pots.converter_stock(&elements, now).map(|s| {
            forecast_raw[grindwatch::prognose::Kind::Conv.index()] = s.rate.filter(|r| *r > 0.0).map(|r| s.count as f64 / r * 3600.0);
            (s.count, s.rate, s.age)
        });
        let pots = sp_stock.as_ref().map(|s| (s.count, s.rate, s.age));
        let heal = hp_stock.as_ref().map(|s| (s.count, s.rate, s.age));
        // The autopot's potions take weight off while they last (see `pots::time_to_limit`):
        // per kind, how long the pieces left last and the weight they take off per second.
        let pot_flows: Vec<(f64, f64)> = [&sp_stock, &hp_stock]
            .into_iter()
            .filter_map(|s| {
                let s = s.as_ref()?;
                let r = s.rate.filter(|r| *r > 0.0)?;
                let per_h = s.weight_per_h?;
                let left = (s.count as f64 - r * s.age / 3600.0).max(0.0);
                Some((left / r * 3600.0, per_h / 3600.0))
            })
            .collect();
        let pot_weight = {
            let parts: Vec<(f64, f64)> = [&sp_stock, &hp_stock].into_iter().flatten().filter_map(|s| Some((s.weight?, s.weight_per_h?))).collect();
            (!parts.is_empty()).then(|| parts.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1)))
        };
        // In pots mode the inventory is full by the weight without the autopot's potions, once
        // the weight of each is known (each list with what it holds now, see `pot_load`).
        let pot_lists: Vec<&Option<grindwatch::pots::Stock>> = [(&sp_sigs, &sp_stock), (&hp_sigs, &hp_stock)].into_iter().filter(|(s, _)| !s.is_empty()).map(|(_, st)| st).collect();
        let load = pot_lists.iter().map(|s| s.as_ref().and_then(|s| s.weight_now())).sum::<Option<f64>>().filter(|_| !pot_lists.is_empty());
        let pot_weight_gap = (!pot_lists.is_empty() && load.is_none()).then(|| if pot_lists.iter().any(|s| s.is_none()) { PotWeightGap::Uncounted } else { PotWeightGap::Measuring });
        let loot_weight = c.weight.zip(load).map(|((cur, _, _), l)| (cur as f64 - l).max(0.0).round() as u32);
        // Zeny/h of this visit; until it is measured long enough, what was logged on the map.
        let zeny_live = c.stats.zeny_rate(now, &self.book);
        let zeny_hist = match (&c.name, c.map_shown(now)) {
            (Some(n), Some(m)) if c.stats.loot_ever => self.loot_log.rate(n, m, &self.book),
            _ => None,
        };
        let table = &self.table;
        let st = &c.stats;
        let s = &st.rt.session;
        let need_lv = need(table, st.level);
        let px_per_exp = match (need_lv, st.bars) {
            (Some(n), Some(b)) if n > 0 => Some(b.len as f64 / n as f64),
            _ => None,
        };
        let moved_px = px_per_exp.map_or(0.0, |k| st.rt.bar.gained * k);
        let enough = s.active_secs >= 90.0 && (moved_px >= 6.0 || s.lines >= 6 || s.active_secs >= 600.0);
        // A chat window delivers EXP lines: one came lately, or the bar has not moved since the
        // last one (nothing killed meanwhile).
        let exp_seen = c.chats.exp_seen();
        let exp_box = exp_delivering(exp_seen, st.bar_moved_at, now);
        // The player switched this character to the bar (a click on its EXP/h): it kills packs
        // of monsters at once, more alike lines than its battle log can show.
        let by_bar = c.name.as_deref().is_some_and(barsteps::by_bar);
        let lines_live = s.lines > 0 && exp_box && !by_bar;
        // From the battle log; without it a rough estimate from the bar's pixel steps. The lines
        // as read go to "Level-Up in" (it sizes them by the bar itself), EXP/h shows them sized
        // by the bar through the EXP table where the battle log misses lines (`Stats::exp_rate`).
        let lines_per_h = if lines_live {
            st.chat_rate(now)
        } else {
            need_lv.and_then(|n| st.steps.rate(n as f64, now))
        };
        let base_per_h = if lines_live { st.exp_rate(now) } else { lines_per_h };
        let sized = (lines_live && st.factor > 1.0).then(|| (st.factor, st.line_share.map_or(1, |sh| sh.bars)));
        let job_pct_per_h = job_rate(st, &self.ptable, lines_live, enough, now);
        let job_fill_px = st.bars.and_then(|b| b.job.map(|f| ((f * b.len as f64).round() as u32, b.len)));
        let job_eta = job_fill_px.zip(job_pct_per_h).filter(|_| !c.max_level).and_then(|((filled, len), r)| job_eta(filled, len, r));
        let base_frac = st.bars.and_then(|b| b.base);
        // While the end of the fill is covered, the last visible fill carried forward with the
        // EXP counted since.
        let frac_now = st.fill_now(now, table).map(|f| f.0);
        // The forecast over hours rests on the last hour hunted, not on the 15 minutes of EXP/h
        // (see `Stats::hour_rate`); a character without EXP lines keeps the bar's estimate.
        // The character's earlier hunts on this map, for the pace while the session is short.
        let prior = match (&c.name, c.map_shown(now)) {
            (Some(n), Some(m)) => self.pace.prior(n, m, st.level),
            _ => None,
        };
        let level_eta = st.level_eta(now, table, lines_live, lines_per_h, self.cfg.tolerance_pct, prior.as_ref());
        forecast_raw[grindwatch::prognose::Kind::Level.index()] = level_eta.as_ref().map(|e| e.secs);
        // Corrected by how the level-up forecasts of this character did so far.
        let level_factor = self.forecasts.factor(vname, grindwatch::prognose::Kind::Level).unwrap_or(1.0);
        let eta = level_eta.as_ref().map(|e| e.secs * level_factor);
        // Weight gain per hour: the character's long-term rate on this map from the weight log
        // (all earlier sessions, grows more reliable with every hour hunted there), refined by
        // the current session. Pickups come in bursts, so the live part counts in proportion to
        // its length against an hour of history. In pots mode both are of the weight without
        // the autopot's potions: the loot alone (see `Client::track_weight`).
        let live = match (c.weight_hist.front(), c.weight_hist.back()) {
            (Some(a), Some(b)) if b.0 - a.0 >= 120.0 => Some((b.1 as f64 - a.1 as f64, b.0 - a.0)),
            _ => None,
        };
        let hist = match (&c.name, c.map_shown(now)) {
            (Some(name), Some(map)) => self.weight_log.rate_with_secs(name, map, c.weight_pots),
            _ => None,
        };
        let weight_per_h = match (hist, live) {
            (Some((r, secs, own)), Some((gain, span))) => {
                let rate = (gain + r / 3600.0 * WEIGHT_PRIOR_SECS) / (span + WEIGHT_PRIOR_SECS) * 3600.0;
                Some((rate, WeightSource::Blend { live_min: span / 60.0, hist_h: secs / 3600.0, own }))
            }
            (Some((r, secs, true)), None) => Some((r, WeightSource::OwnHistory(secs / 3600.0))),
            (Some((r, secs, false)), None) => Some((r, WeightSource::MapHistory(secs / 3600.0))),
            (None, Some((gain, span))) if span >= 600.0 => Some((gain / span * 3600.0, WeightSource::Live)),
            _ => None,
        };
        // Corrected by how the "inventory full" forecasts of this character did so far.
        let full_factor = self.forecasts.factor(vname, grindwatch::prognose::Kind::Full).unwrap_or(1.0);
        let weight_rate = weight_per_h.map(|(r, _)| r / 3600.0 / full_factor);
        // Counted down to the autohunt's limit (68 %), and only while autohunt runs: without it
        // nothing is picked up and the inventory never fills.
        let full = self.cfg.weight_full_pct / 100.0;
        // A character that picks nothing up while hunting never fills its inventory either (not
        // claimed once it is full: the autohunt stops picking up there). The potions its autopot
        // drinks take weight off; where their weight is not known yet, each piece counts light.
        let pots_per_h: f64 = [&sp_stock, &hp_stock]
            .into_iter()
            .flatten()
            .filter_map(|s| s.weight_per_h.or_else(|| s.rate.map(|r| r * loot::MIN_POT_WEIGHT)))
            .sum();
        // By the whole weight, potions too: the autohunt picks nothing up above its limit, and a
        // character over it only because of its potions would else be told "lootet nicht".
        let below_full = c.weight.is_some_and(|(cur, max, _)| (cur as f64) < max as f64 * full);
        let no_loot = loot_off || (c.autohunt == Some(AutoHunt::On) && c.switch.is_none() && below_full && c.loot_watch.not_looting(now, pots_per_h));
        // Whether it loots at all, if only now and then: its last pickup while hunting, seen
        // now or noted before a restart (an update), within `LOOTED_MEMORY`.
        let looted_ago = if loot_off {
            None
        } else {
            let unix = chrono::Utc::now().timestamp();
            let noted = c.name.as_deref().and_then(|n| self.weight_log.looted(n)).map(|t| (unix - t).max(0) as f64);
            c.loot_watch.looted().map(|t| now - t).into_iter().chain(noted).reduce(f64::min).filter(|s| *s <= LOOTED_MEMORY)
        };
        // The weight without the potions gains what is picked up.
        let loot_rate = loot_weight.and(weight_rate).filter(|_| c.weight_pots);
        let weight_full_secs = match (c.autohunt, c.weight, weight_rate) {
            _ if no_loot => None,
            // Pots mode: full once the weight without the potions reaches the limit (what the
            // autopot drinks never fills the inventory).
            (Some(AutoHunt::On), Some((_, max, _)), _) if loot_weight.is_some() => {
                let (now_w, limit) = (loot_weight.unwrap_or(0) as f64, max as f64 * full);
                if now_w >= limit {
                    Some(0.0)
                } else {
                    loot_rate.filter(|r| *r > 0.0).map(|r| (limit - now_w) / r)
                }
            }
            // Otherwise a character that pots a lot frees weight with the potions still to be
            // drunk, so the time counts on until they are used up (in pots mode, until their
            // weight is known, the whole weight counts against the loot).
            (Some(AutoHunt::On), Some((cur, max, _)), Some(r)) if !pot_flows.is_empty() && !c.weight_pots => grindwatch::pots::time_to_limit(cur as f64, max as f64 * full, r, &pot_flows),
            (Some(AutoHunt::On), Some((cur, max, _)), _) if cur as f64 >= max as f64 * full => Some(0.0),
            (Some(AutoHunt::On), Some((cur, max, _)), Some(r)) if r > 0.0 => Some((max as f64 * full - cur as f64) / r),
            _ => None,
        };
        forecast_raw[grindwatch::prognose::Kind::Full.index()] = weight_full_secs.map(|s| s / full_factor);
        let pots_over = (c.autohunt == Some(AutoHunt::On) && !no_loot).then(|| full_by_pots(c.weight, loot_weight, full, pot_weight.map(|p| p.1))).flatten();
        let mut spark = Vec::new();
        if let Some(&(t_end, _)) = st.hist.back() {
            let at = |t: f64| st.hist.iter().rev().find(|e| e.0 <= t).map(|e| e.1);
            for k in (0..12).rev() {
                let t1 = t_end - k as f64 * 300.0;
                if let (Some(a), Some(b)) = (at(t1 - 300.0), at(t1)) {
                    spark.push(((b - a) / 300.0 * 3600.0) as f32);
                }
            }
        }
        let px_since_chat = match (st.chat_gain0, px_per_exp) {
            (Some(g0), Some(k)) => Some((st.rt.bar.gained - g0).max(0.0) * k),
            _ => None,
        };
        let state = if c.minimized {
            ClientState::Minimized
        } else if c.lobby.is_some() {
            ClientState::Lobby
        } else if c.loading {
            ClientState::Loading
        } else {
            ClientState::Live
        };
        let chat = ChatState {
            exp_box,
            box_found: c.chats.found(),
            first_tab_open: c.chats.first_tab(),
            scans_failed: c.chats.scans_failed,
            silent_secs: st.chat_since.map_or(0.0, |t| now - exp_seen.map_or(t, |e| e.max(t))),
            // At the highest level no EXP line is to be expected.
            expects_exp: !c.max_level && (c.autohunt == Some(AutoHunt::On) || px_since_chat.map_or(false, |p| p >= 1.0)),
            covered: c.chats.covered.is_some(),
        };
        let hint = if state == ClientState::Live { chat_hint(chat) } else { None };
        // Items were picked up (the weight rose, or many kills passed) but no "You got" line.
        let picked_up = st.weight_at_chat.zip(c.weight).map(|(w0, (w, _, _))| w >= w0.saturating_add(NO_ITEMS_PICKED));
        let items_known = c.name.as_ref().and_then(|n| self.loot_log.chars.get(n)).map_or(false, |m| m.values().any(|l| !l.items.is_empty()));
        // Its weight shows it picks up nothing, or only now and then: no item message to miss.
        let no_items = !no_loot && st.no_items(state == ClientState::Live, loot_off, picked_up, items_known, now);
        // Its HP keeps falling while the battle log shows EXP or item lines (at the highest level
        // only item lines come), and not one damage line.
        let log_read = c.chats.log_seen().is_some_and(|t| now - t < DAMAGE_LOG_LATELY);
        let no_hits = state == ClientState::Live && log_read && c.damage_lines.off();
        let hints: Vec<ChatHint> = hint.into_iter().chain(no_items.then_some(ChatHint::NoItems)).chain(no_hits.then_some(ChatHint::NoHits)).collect();
        let mut setting_hints: Vec<(String, String, String)> = hints.iter().map(|h| (h.short().to_string(), h.texts().0, h.texts().1)).collect();
        let visible = state == ClientState::Live && c.display.is_none() && self.ocr.is_some();
        if visible && c.name.is_none() && now - c.first_seen >= NAME_HINT_AFTER {
            setting_hints.push((
                tr!("Name nicht lesbar: Charakterfenster offen lassen (Alt+V)").into(),
                tr!("Name und Level nicht lesbar").into(),
                tr!("Der Tracker erkennt den Char am Namen in seinem Charakterfenster: entweder die kleine Zeile mit Lv, Name, HP und SP \
                 oder das große Fenster „Basic Information“ (Alt+V schaltet um). Beide dürfen irgendwo im Spielfenster stehen, \
                 sie müssen nur offen und nicht von anderen Fenstern verdeckt sein. Ohne den Namen misst der Tracker bei diesem Client nichts.")
                    .into(),
            ));
        }
        // The classic look has no map name under its minimap: nothing the player could change.
        if visible && c.name.is_some() && !c.confirm && c.map.is_none() && c.map_scan >= MAP_HINT_SCANS && c.basic_at.is_none() {
            setting_hints.push((
                tr!("Kartenname nicht lesbar: Minimap oben rechts zeigen").into(),
                tr!("Kartenname nicht lesbar").into(),
                tr!("Den Namen der Map liest der Tracker unter der Minimap oben rechts im Spielfenster. Bitte die Minimap eingeblendet lassen. \
                 Ohne Kartennamen fehlen die Werte pro Map (Zeny/h-Schätzung, Loot-Statistik) und die Kills zählen nur über die HP-Leisten.")
                    .into(),
            ));
        }
        // A loading screen and no map read since: what it gets now counts for no map.
        if visible && c.name.is_some() && !c.confirm && c.map.is_some() && c.doubt.as_ref().is_some_and(|d| d.too_long(now)) {
            setting_hints.push((
                tr!("Map nach dem Teleport nicht gelesen: Minimap oben rechts zeigen").into(),
                tr!("Map nach dem Teleport nicht gelesen").into(),
                tr!("Seit dem letzten Ladebildschirm konnte der Tracker den Namen der Map unter der Minimap nicht lesen. Loot, Kills und EXP \
                 zählen beim Char weiter, aber für keine Map: lieber keine Map als die, die er verlassen hat. Sobald der Name wieder \
                 lesbar ist, zählt alles wieder für die Map. Bitte die Minimap eingeblendet und unverdeckt lassen.")
                    .into(),
            ));
        }
        let cons_ok = !st.consistent.is_empty() && st.consistent.iter().filter(|b| **b).count() * 100 >= st.consistent.len() * 95;
        let lobby = c.lobby.filter(|_| state == ClientState::Lobby).map(|(kind, since)| {
            let at = self.clock(since);
            LobbyView { label: kind.label().to_string(), line: kind.since_text(&at), since: at }
        });
        // Back in the game, the header has not shown the name yet; after a while that is a hint.
        let confirming = c.confirm && state == ClientState::Live;
        if visible && confirming && now - c.back_at >= NAME_HINT_AFTER {
            setting_hints.push((
                tr!("Name nicht lesbar: Charakterfenster offen lassen (Alt+V)").into(),
                tr!("Name nach dem Login nicht lesbar").into(),
                tr!("Nach der Char-Auswahl misst der Tracker erst weiter, wenn er den Namen im Charakterfenster gelesen hat: \
                 es könnte ein anderer Char eingeloggt sein. Bitte das Charakterfenster (kleine Zeile oder großes Fenster, Alt+V schaltet um) offen lassen.")
                    .into(),
            ));
        }
        let control = if state == ClientState::Minimized {
            (Tone::Quiet, tr!("Fenster minimiert, wird nicht gelesen").to_string())
        } else if state == ClientState::Lobby {
            (Tone::Quiet, tr!("Misst weiter, sobald der Char im Spiel ist und sein Name gelesen wurde").to_string())
        } else if confirming {
            (Tone::Quiet, tr!("Wieder im Spiel, wartet auf den Namen im Charakterfenster").to_string())
        } else if let Some(p) = c.display {
            (Tone::Bad, p.summary())
        } else if c.name.is_none() && self.ocr.is_none() {
            (Tone::Bad, tr!("Texterkennung von Windows fehlt, siehe Hinweis oben").to_string())
        } else if c.name.is_none() {
            (Tone::Quiet, tr!("Wartet auf Name und Level im Charakterfenster (Alt+V)").to_string())
        } else if c.max_level {
            (Tone::Quiet, tr!("Höchststufe erreicht: keine Base-EXP mehr").to_string())
        } else if st.bars.is_none() {
            (Tone::Bad, tr!("EXP-Balken nicht lesbar").to_string())
        } else if let Some(h) = hint {
            (Tone::Warn, h.texts().0)
        } else if s.lines > 0 {
            let tol = self.cfg.tolerance_pct;
            let verdict = st.rt.verdict(table, st.level, tol);
            let off = |dev: f64| match verdict {
                Verdict::Mismatch { level_hint: Some(l), .. } => trf!("Kampfmeldung weicht {} % ab, passt zu Lv {}", format!("{:+.0}", dev * 100.0), l),
                _ => trf!("Kampfmeldung weicht {} % vom Balken ab", format!("{:+.0}", dev * 100.0)),
            };
            let signed = |pct: f64| grindwatch::i18n::decimal(&format!("{:+.1}", pct));
            // The bar against the lines of the last hour first (see `grindwatch::expratio`); before
            // that, all of the session.
            match (st.line_share, &verdict) {
                // EXP/h is sized by the bar (`Stats::exp_rate`); a bigger window shows more of the
                // lines and makes the 15 minutes more exact.
                (Some(sh), _) if sh.missing(tol) => (Tone::Warn, trf!("Kampfmeldung verpasst Zeilen: EXP/h nach Balken und EXP-Tabelle +{:.0} %", (sh.ratio - 1.0) * 100.0)),
                (Some(sh), _) if sh.excess(tol) => (Tone::Warn, off(1.0 / sh.ratio - 1.0)),
                (Some(sh), _) => (Tone::Good, trf!("Kampfmeldung und Balken stimmen überein ({} %)", signed((1.0 / sh.ratio - 1.0) * 100.0))),
                (None, Verdict::Confirmed { dev, .. }) => (Tone::Good, trf!("Kampfmeldung und Balken stimmen überein ({} %)", signed(dev * 100.0))),
                (None, Verdict::Mismatch { dev, .. }) => (Tone::Warn, off(*dev)),
                (None, Verdict::Collecting { .. }) => (Tone::Good, tr!("Kampfmeldung wird gelesen, Abgleich mit dem Balken läuft").to_string()),
                (None, Verdict::NoTable(l)) => (Tone::Warn, trf!("Keine EXP-Tabelle für Lv {}", l)),
                (None, Verdict::NoBar) => (Tone::Good, tr!("Kampfmeldung wird gelesen, Balken verdeckt").to_string()),
            }
        } else if cons_ok {
            (Tone::Good, tr!("Balken doppelt gelesen, beide Werte gleich").to_string())
        } else {
            (Tone::Warn, tr!("Balken teilweise verdeckt").to_string())
        };
        let at = |t: Instant| (chrono::Local::now() - chrono::Duration::milliseconds(Instant::now().saturating_duration_since(t).as_millis() as i64)).format("%H:%M").to_string();
        let frozen = still_hunting(kills.get(&c.id), c.autohunt, Instant::now());
        // Dead, or autohunt stopped: shown in the status line while it lasts.
        let watch = c.name.as_ref().and_then(|n| self.watches.get(n));
        // Not while it is still being checked (a character change looks the same for a moment).
        let held = c.name.as_ref().is_some_and(|n| self.held.iter().any(|(e, _)| &e.char == n));
        let incident = watch.filter(|_| !held).and_then(|w| w.status(&|t| self.clock(t)));
        let hunt = match (state, frozen) {
            (ClientState::Minimized, _) => (Tone::Quiet, tr!("Fenster minimiert").to_string()),
            // A fullscreen client's capture stands still: not a hanging client.
            (_, _) if c.display.is_some() => (Tone::Bad, c.display.map(|p| p.remedy()).unwrap_or_default()),
            // Until the box is gone, even when the picture behind it moves a little.
            (_, _) if c.disconnected == Some(true) => (Tone::Bad, trf!("Verbindung getrennt seit {}", at(c.box_since.unwrap_or_else(Instant::now)))),
            // A lobby screen may stand still: that is no hanging client.
            (ClientState::Lobby, _) => (Tone::Quiet, lobby.as_ref().map(|l| l.line.clone()).unwrap_or_default()),
            (_, Some(_)) if c.out_of_game() => (Tone::Quiet, tr!("Lädt oder nicht im Spiel").to_string()),
            (_, _) if hang_told(c.hangs, c.hung_since, Instant::now()) => (Tone::Bad, trf!("Client hängt seit {}", at(c.hung_since.unwrap_or_else(Instant::now)))),
            // Not answering for less than `HANG_TOLD_AFTER`: mostly the whole PC stutters.
            (_, _) if c.hangs => (Tone::Warn, trf!("Client ruckelt seit {}", at(c.hung_since.unwrap_or_else(Instant::now)))),
            (_, _) if incident.is_some() => (Tone::Bad, incident.unwrap_or_default()),
            (ClientState::Loading, _) => (Tone::Quiet, tr!("Lädt (Teleport)").to_string()),
            (ClientState::Live, _) if confirming => (Tone::Quiet, tr!("Wieder im Spiel, liest den Namen").to_string()),
            // The character's own vending shop stands: no hunting to judge, the shop is the job.
            (ClientState::Live, _) if c.vending.is_some() && c.autohunt != Some(AutoHunt::On) => (Tone::Good, trf!("Verkaufsstand offen seit {}", self.clock(c.vending.unwrap_or(now)))),
            (ClientState::Live, _) => hunt_line(&st.rt.hunt.status(&self.hunt_cfg), c.autohunt, c.stuck_since, c.max_level, now, self.wall0, st.rt.hunt.last_gain),
        };
        CharView {
            id: c.id,
            name: c.name.clone().unwrap_or_else(|| UNNAMED.into()),
            level: c.level,
            map: c.map_shown(now).cloned(),
            autohunt: c.autohunt.filter(|_| lobby.is_none()).map(|a| a == AutoHunt::On),
            avatar: c.avatar.as_ref().map(|a| (a.0, a.1.clone())),
            avatar_from_world: c.avatar_world.is_some(),
            pots_on,
            pots,
            pot_items,
            pot_open,
            heal_on,
            heal,
            heal_items,
            conv_on: !elements.is_empty(),
            conv,
            conv_items,
            conv_open,
            arrows_on: !c.arrows.is_empty(),
            arrows: c.arrows.stock(now),
            arrow_items: c
                .arrows
                .items()
                .into_iter()
                .map(|(sig, name, icon, count, uses)| PotItem { sig: grindwatch::pots::sig_hex(&sig), name: Some(name), icon: Some(Arc::new(icon)), count: Some(count), uses, removed: false })
                .collect(),
            pot_weight,
            inv_view: c.inv_view.0,
            basic_short: c.basic_at.is_some() && c.basic_short,
            basic_open: c.basic_at.is_some() && !c.basic_short,
            basic_bar_over: c.basic_at.is_some() && c.basic_bar_over,
            weight_hidden: c.weight_hidden_since.is_some(),
            weight_basic: c.basic_at.is_some() && !c.basic_short && c.basic_weight.is_some(),
            inv_since: now - c.inv_view.1,
            pots_dry: c.pot_guess && pots_active,
            pots_mode,
            pots_auto,
            pots_active,
            loot_weight,
            pot_weight_gap,
            loot_per_h: loot_rate.map(|r| r * 3600.0),
            weight: c.weight.map(|(cur, max, at)| (cur, max, now - at)),
            hp: c.hp.filter(|_| lobby.is_none()),
            sp: c.sp.filter(|_| lobby.is_none()),
            base_per_h,
            base_per_h_short: if lines_live { st.exp_rate_short(now) } else { None },
            short_estimated: s.estimated_share(RATE_SHORT).is_some_and(|x| x > 0.5),
            rate_from_chat: lines_live,
            sized,
            rate_estimated: !by_bar && ((!lines_live && base_per_h.is_some()) || s.estimated_share(RATE_WINDOW).is_some_and(|x| x > 0.5)),
            rate_by_bar: by_bar,
            bar_step_len: need_lv.zip(st.steps.rate_parts(need_lv.unwrap_or(0) as f64, now)).map(|(n, (_, per_px, _))| (n as f64 / per_px).round() as u32),
            bar_steps: (st.steps.count(), barsteps::NEEDED),
            exp_window: if lines_live { st.chat_window(now) } else { None },
            bar_window: if lines_live { None } else { need_lv.and_then(|n| st.steps.rate_parts(n as f64, now)) },
            kill_window: kill_window(c, now),
            zeny_window: if zeny_live.is_some() { c.stats.zeny_window(now, &self.book) } else { None },
            zeny_per_h: zeny_live.or(zeny_hist.map(|h| h.0)),
            zeny_hist: if zeny_live.is_none() { zeny_hist.map(|h| (h.1, h.2)) } else { None },
            zeny_total: c.name.as_ref().and_then(|n| {
                Some((self.loot_log.char_total(n, &self.book)?, self.loot_log.totals_since().unwrap_or_default(), self.loot_log.char_total_secs(n)))
            }),
            stay: c.name.as_ref().and_then(|n| self.stays.get(n, now)).map(|(s, away)| StayView {
                map: s.map.clone(),
                since: stay_since(s.since),
                kills: s.kills,
                kill_secs: s.kill_secs,
                zeny: s.zeny(&self.book),
                zeny_secs: s.loot.secs,
                items: stay_items(s),
                dmg: s.dmg,
                dmg_secs: s.dmg_secs,
                dps: s.dps(),
                away,
            }),
            loot_zeny: st.loot_value(&self.book),
            kills: kill_count,
            kills_total: c.kill_total,
            kills_total_secs: c.kill_total_secs,
            kills_wall_since: c.kills_since.map(|t| (self.wall0 + chrono::Duration::milliseconds((t * 1000.0) as i64)).format("%H:%M").to_string()),
            kills_per_h,
            dps: c.dps.view(now),
            kills_source: c.kill_source,
            kills_partners: c.partners.clone().unwrap_or_default(),
            kills_bars: c.bar_session,
            kills_cover: c.cover,
            party_total: c.party_total,
            party_total_secs: c.party_total_secs,
            kills_secs: c.kills_since.map(|t| now - t),
            zeny_secs: c.stats.chat_since.filter(|_| c.stats.loot_ever).map(|t| now - t.max(c.stats.loot_since.unwrap_or(f64::MIN))),
            loot: {
                let mut l: Vec<(String, u32, u64)> = st.loot.iter().map(|(n, (k, z))| (n.clone(), *k, self.book.value(n, *k as u64, *z))).collect();
                l.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.cmp(&a.1)));
                l
            },
            loot_unknown: st.loot_unknown.keys().cloned().collect(),
            base_frac,
            base_frac_est: if base_frac.is_none() { frac_now } else { None },
            base_frac_min: st.bars.filter(|b| b.base.is_none()).map(|b| b.base_px.1.min(b.len) as f64 / b.len.max(1) as f64),
            base_hidden: st.bars.map_or(false, |b| b.base.is_none()),
            job_frac: st.bars.and_then(|b| b.job),
            job_pct_per_h,
            job_fill_px,
            job_eta,
            eta_secs: eta,
            eta_range: level_eta.as_ref().map(|e| (e.lo * level_factor, e.hi * level_factor)),
            eta_exp_wide: level_eta.as_ref().is_some_and(|e| e.wide()),
            eta_spread: level_eta.as_ref().is_some_and(|e| e.spread),
            eta_basis: level_eta.as_ref().map(|e| e.basis()).unwrap_or_default(),
            eta_pace: level_eta.as_ref().map(|e| e.pace_shown.clone()).unwrap_or_default(),
            eta_calc: level_eta.as_ref().map(|e| (e.left, e.need, e.rate)),
            eta_fill_window: level_eta.as_ref().is_some_and(|e| e.fill_window),
            eta_fill_px: level_eta.as_ref().and_then(|e| e.fill_px),
            eta_earlier: level_eta.as_ref().is_some_and(|e| e.earlier),
            eta_fill: level_eta.map(|e| e.fill_shown).unwrap_or_default(),
            max_level: c.max_level,
            level_check: c.name.as_ref().and_then(|n| self.level_runs.recent.get(n)).map_or(Vec::new(), |v| v.iter().filter_map(|d| d.summary()).collect()),
            table_check: self.needs.check(st.level, &self.cfg.base_exp_table).map(|k| k.text(st.level)),
            level_quality_all: self.forecasts.quality_all(grindwatch::prognose::Kind::Level),
            forecast_raw,
            forecast_quality: grindwatch::prognose::Kind::ALL.iter().filter_map(|k| Some((*k, self.forecasts.quality(vname, *k)?))).collect(),
            weight_full_secs,
            pots_over,
            weight_full: full,
            weight_warn: self.cfg.weight_red_pct / 100.0,
            weight_soon: self.cfg.weight_yellow_pct / 100.0,
            weight_steady: loot_rate.or(weight_rate).is_some_and(|r| r <= 0.0),
            no_loot,
            loot_off,
            looted_ago,
            weight_per_h,
            spark,
            active_secs: s.active_secs,
            control,
            chat_hint: setting_hints,
            hunt,
            state,
            lobby,
            card: watch.and_then(|w| w.recent_card(now)).map(|n| trf!("Karte gefunden: {}", n)),
            cards: watch.map_or(Vec::new(), |w| w.cards().map(|(t, n)| (self.clock(*t), n.clone())).collect()),
            minimap_at: c.minimap_at.filter(|_| c.lobby.is_none() && !c.loading),
        }
    }

    /// Matches the forecasts shown with what then happens (see `grindwatch::prognose`): notes
    /// "Inventar voll in", "reicht ~" and "Level-Up in" while the character hunts and resolves
    /// them when the inventory is full, the potions are gone or the level came; a storage run,
    /// refilled potions, another character on the client or a stopped hunt drop the notes. A
    /// "Level-Up in" shown as a range (the EXP left known only to a pixel) is not noted: it is
    /// no one time to judge.
    fn learn_forecasts(&mut self, v: &CharView, now: f64) {
        use grindwatch::prognose::Kind;
        let Some(c) = self.clients.get_mut(&v.id) else { return };
        let prev = &mut c.fc_prev;
        if prev.name.as_deref() != Some(v.name.as_str()) {
            if let Some(old) = prev.name.take() {
                self.forecasts.void_all(&old);
            }
            *prev = ForecastPrev { name: Some(v.name.clone()), ..Default::default() };
        }
        if v.name.is_empty() {
            return;
        }
        let unix = chrono::Utc::now().timestamp();
        let hunting = v.autohunt == Some(true) && v.state == ClientState::Live;
        // Not hunting for a moment (a teleport's loading screen, a tick without the autohunt
        // icon) is no stop: the notes go once it lasts.
        let stopped = self.forecasts.stopped(&v.name, now, hunting);
        let mut done = Vec::new();
        // The inventory: a storage run (a big drop) says nothing about the forecast any more.
        if let (Some((cur, max, _)), Some(was)) = (v.weight, prev.weight) {
            if (cur as f64) < was as f64 - max as f64 * weightlog::BIG_DROP {
                self.forecasts.void(&v.name, Kind::Full);
            }
        }
        prev.weight = v.weight.map(|w| w.0);
        match v.weight_full_secs {
            Some(s) if s <= 0.0 => {
                if !prev.full {
                    done.extend(self.forecasts.resolve(now, &v.name, Kind::Full));
                }
                prev.full = true;
            }
            Some(s) if hunting && !v.no_loot => {
                prev.full = false;
                if let Some(raw) = v.forecast_raw[Kind::Full.index()] {
                    self.forecasts.note(now, unix, &v.name, Kind::Full, raw, s, "");
                }
            }
            _ => prev.full = false,
        }
        if stopped {
            self.forecasts.void(&v.name, Kind::Full);
        }
        // The potions and converters: gone is the event, more of them a refill.
        for (i, kind, stock) in [(0usize, Kind::Sp, v.pots), (1, Kind::Hp, v.heal), (2, Kind::Conv, v.conv)] {
            let Some((count, rate, _)) = stock else {
                prev.counts[i] = None;
                continue;
            };
            let was = prev.counts[i];
            if count == 0 {
                if was.is_some_and(|w| w > 0) {
                    done.extend(self.forecasts.resolve(now, &v.name, kind));
                }
            } else if was.is_some_and(|w| count > w) {
                self.forecasts.void(&v.name, kind);
            } else if hunting && kind != Kind::Conv {
                // The converters' pace is the game's (`pots::CONVERTER_SECS`): nothing to learn.
                if let (Some(raw), Some(r)) = (v.forecast_raw[kind.index()], rate.filter(|r| *r > 0.0)) {
                    self.forecasts.note(now, unix, &v.name, kind, raw, count as f64 / r * 3600.0, "");
                }
            }
            if stopped {
                self.forecasts.void(&v.name, kind);
            }
            prev.counts[i] = Some(count);
        }
        // The SP ran dry with the inventory closed: the potions are gone.
        if v.pots_dry && !prev.dry {
            done.extend(self.forecasts.resolve(now, &v.name, Kind::Sp));
        }
        prev.dry = v.pots_dry;
        // The level: one up is the event, while the bar stands at the start of the new level
        // (`prognose::LEVEL_UP_FILL`); shown one up with the bar further on, the level-up came
        // earlier unseen, and the time to judge is not known. Any other change (a misread,
        // another character) is nothing to judge either.
        let fill = v.base_frac.or(v.base_frac_est);
        match (prev.level, v.level) {
            (Some(a), Some(b)) if b == a + 1 && fill.is_some_and(|f| f <= grindwatch::prognose::LEVEL_UP_FILL) => done.extend(self.forecasts.resolve(now, &v.name, Kind::Level)),
            (Some(a), Some(b)) if b != a => self.forecasts.void(&v.name, Kind::Level),
            _ => {}
        }
        prev.level = v.level;
        match (v.eta_secs, v.forecast_raw[Kind::Level.index()]) {
            (Some(e), Some(raw)) if hunting && !v.eta_exp_wide => self.forecasts.note(now, unix, &v.name, Kind::Level, raw, e, &v.eta_basis),
            _ if stopped => self.forecasts.void(&v.name, Kind::Level),
            _ => {}
        }
        for r in done {
            log_forecast(&r);
        }
    }

    fn publish(&mut self, now: f64) {
        // Prices the player set in the UI; and the found items for its price list.
        {
            let mut s = self.shared.lock().unwrap();
            if self.loot_log_dirty || s.prices != self.book {
                self.book = s.prices.clone();
            }
            s.items = self
                .loot_log
                .items()
                .into_iter()
                .map(|(name, (found, npc))| ItemRow { npc: (npc / found.max(1)) as u32, name, found })
                .collect();
            let all = self.loot_log.all_total(&self.book);
            s.zeny_all = self.loot_log.totals_since().map(|since| (all, since));
            let mut maps: Vec<MapRow> = self
                .loot_log
                .maps
                .iter()
                .filter(|(_, m)| m.secs >= 60.0)
                .map(|(name, m)| MapRow {
                    name: name.clone(),
                    zeny_per_h: m.per_hour(&self.book),
                    hours: m.secs / 3600.0,
                    zeny: m.value(&self.book),
                    weight_per_h: self.weight_log.get(name).and_then(|w| w.per_hour()),
                })
                .collect();
            maps.sort_by(|a, b| b.zeny_per_h.unwrap_or(0.0).total_cmp(&a.zeny_per_h.unwrap_or(0.0)).then(b.hours.total_cmp(&a.hours)));
            s.maps = maps;
            s.own_maps = own_maps(&self.loot_log, &self.weight_log, &self.own_maps, &self.book);
        }
        let kills = self.kills.lock().unwrap().wins.clone();
        for id in self.order.clone() {
            let Some(c) = self.clients.get_mut(&id) else { continue };
            // A hunting client's still picture, or a vending shop's (`watched_still`).
            let frozen = still_watched(kills.get(&id), c.autohunt, c.vending, Instant::now()).is_some();
            c.hung_since = hung_since(c.hung_since, platform::not_responding(id), Instant::now());
            c.hangs = hangs(c.hung_since, c.autohunt, c.out_of_game(), Instant::now());
            // A stutter is no report (see `HANG_TOLD_AFTER`); the box of a lost connection is.
            let told = hang_told(c.hangs, c.hung_since, Instant::now());
            if let Some(disconnected) = standstill_alert(frozen, c.disconnected, told, &mut c.frozen_alerted) {
                let shop = disconnected && c.vending.is_some();
                if let Some(n) = &c.name {
                    let w = self.watches.entry(n.clone()).or_insert_with(|| CharWatch::new(n));
                    self.events.extend(if shop { w.lost_shop(now) } else { w.lost(now, disconnected) });
                }
                let name = c.name.clone().unwrap_or_else(|| tr!("Ein Client").into());
                self.alerts.push(if shop {
                    trf!("{}: Verkaufsstand weg, Verbindung zum Server getrennt", name)
                } else if disconnected {
                    trf!("{}: Verbindung zum Server getrennt", name)
                } else {
                    trf!("{}: Client hängt, Windows meldet keine Rückmeldung", name)
                });
            }
        }
        self.flush_events(now);
        let mut views: Vec<CharView> = self.order.iter().filter_map(|id| self.clients.get(id)).map(|c| self.view(c, now, &kills)).collect();
        self.forecasts.expire(now);
        for v in &views {
            self.learn_forecasts(v, now);
        }
        let unix = chrono::Utc::now().timestamp();
        for v in &views {
            if let Some(c) = self.clients.get_mut(&v.id) {
                // Looting again: the flat weight of the time without says nothing about the pace.
                if c.no_loot && !v.no_loot {
                    c.weight_hist.clear();
                }
                c.no_loot = v.no_loot;
                // Its last pickup while hunting, kept over a restart (`CharView::looted_ago`).
                if let (Some(name), Some(t)) = (&c.name, c.loot_watch.looted()) {
                    self.weight_log_dirty |= self.weight_log.note_looted(name, unix - (now - t).round() as i64);
                }
            }
        }
        sort_by_weight(&mut views);
        party_check(&mut views);
        let named = self.clients.values().filter(|c| c.name.is_some()).count();
        let capture = self.grabber.capture_info();
        let notices = self.notices(&capture);
        let market_busy = self.shops.values().any(|w| w.at_store()) || self.clients.values().any(|c| !c.market_held.is_empty());
        let mut s = self.shared.lock().unwrap();
        s.notices = notices;
        s.capture_border = capture.border;
        s.market_busy = market_busy;
        s.views = views;
        s.status = if self.wins.is_empty() {
            tr!("Kein Ragnarok-Client geöffnet").into()
        } else if self.ocr.is_none() {
            tr!("Texterkennung nicht verfügbar").into()
        } else if named < self.wins.len() {
            trf!("{} Clients, {} erkannt", self.wins.len(), named)
        } else if self.wins.len() == 1 {
            tr!("1 Client erkannt").into()
        } else {
            trf!("{} Clients erkannt", self.wins.len())
        };
        s.alerts.append(&mut self.alerts);
    }

    /// Hands this tick's notification events to the alert banner, the autohunt log and the
    /// Telegram thread (which drops them when it is not set up; it never blocks).
    fn flush_events(&mut self, now: f64) {
        let present: HashSet<&String> = self.clients.values().filter_map(|c| c.name.as_ref()).collect();
        for (name, w) in self.watches.iter_mut().filter(|(_, w)| w.waiting_gone()) {
            self.events.extend(w.present(now, present.contains(name)));
        }
        // Incidents that stay open are reported again (still disconnected, still dead …).
        for w in self.watches.values_mut() {
            self.events.extend(w.remind(now));
        }
        // Incidents guessed from a map change or a stop wait until the client shows what they
        // were: a character change (logging out to another character) looks like a death or a
        // stop for a moment. Another name in the header or the character gone: a change. The
        // same character read again, and the map since: it stands. HP 0 is seen, not guessed,
        // and no change shows it: it goes out at once. So does a lobby screen after the game.
        let mut ready = Vec::new();
        for e in std::mem::take(&mut self.events) {
            if matches!(e.what, What::Incident(ref i) if !matches!(i, Incident::HpZero | Incident::LeftGame { .. })) && e.since.is_none() {
                self.held.push((e, now));
            } else {
                ready.push(e);
            }
        }
        let mut keep = Vec::new();
        for (e, at) in std::mem::take(&mut self.held) {
            let client = self.clients.values().find(|c| c.name.as_deref() == Some(e.char.as_str()));
            let changing = client.is_some_and(|c| c.switch.is_some());
            let closed = matches!(e.what, What::Incident(Incident::Closed));
            let gone = client.is_none() && !closed;
            // Still the same character after the incident: its name read again in the header.
            let confirmed = closed || client.is_some_and(|c| c.name_seen > at);
            // A death is checked against what the client shows since: back on its map and alive,
            // or hunting again, it was a relog (or a misread map), not a death.
            let undone = match (&e.what, client) {
                (What::Incident(inc), Some(c)) => death_undone(inc, c, at),
                _ => Some(false),
            };
            if changing || gone || undone == Some(true) {
                if let Some(w) = self.watches.get_mut(&e.char) {
                    w.clear(now);
                }
                let why = if changing {
                    "anderer Char im Fenster"
                } else if gone {
                    "Char nicht mehr im Fenster"
                } else {
                    "zurück auf der Map oder jagt wieder (Relog)"
                };
                death_note(&e.char, &format!("verworfen: {:?} ({})", e.what, why));
            } else if (confirmed && undone == Some(false)) || now - at >= INCIDENT_HOLD_MAX {
                ready.push(e);
            } else {
                keep.push((e, at));
            }
        }
        self.held = keep;
        for mut e in ready {
            // A weight warning says when the inventory will be full (the forecast shown in the row).
            if let What::Weight { full_in, no_loot, rare_loot, .. } = &mut e.what {
                let s = self.shared.lock().unwrap();
                let v = s.views.iter().find(|v| v.name == e.char);
                *full_in = v.and_then(|v| v.weight_full_secs);
                *no_loot = v.is_some_and(|v| v.no_loot);
                *rare_loot = v.is_some_and(|v| v.looted_ago.is_some());
            }
            if let Some(a) = e.alert_text() {
                self.alerts.push(a);
            }
            // Todes-Clips (when switched on): the seconds before the death out of the recording of
            // the character's own window, in the background. Only a death seen (HP 0/1, the EXP
            // penalty, the game's box), not one guessed later from a town: its moment is known.
            if let (What::Incident(Incident::HpZero), None) = (&e.what, e.since) {
                let hwnd = self.clients.iter().find(|(_, c)| c.name.as_deref() == Some(e.char.as_str())).map(|(id, _)| *id);
                let died = self.wall(e.at).timestamp_millis() as f64 / 1000.0;
                grindwatch::deathclip::died(&e.char, e.map.as_deref(), died, e.cause.as_deref(), hwnd);
            }
            if let (What::Incident(i), None) = (&e.what, e.since) {
                let kind = match i {
                    Incident::Town { full: None, .. } => "Gestorben (Wechsel in eine Stadt)",
                    Incident::Town { .. } => "In die Stadt gewechselt (Inventar voll)",
                    Incident::Respawn { .. } => "Gestorben (Map gewechselt, Autohunt aus)",
                    Incident::HpZero => "Tot (HP 0/1 oder Todes-Fenster des Spiels)",
                    Incident::AutohuntOff { .. } => "Autohunt gestoppt",
                    Incident::Disconnected => "Verbindung getrennt",
                    Incident::Frozen => "Client hängt",
                    Incident::Closed => "Client geschlossen",
                    Incident::LeftGame { kind: Lobby::Login } => "Aus dem Spiel geworfen (Login)",
                    Incident::LeftGame { kind: Lobby::CharSelect } => "Ausgeloggt (Char-Auswahl)",
                    Incident::LeftGame { kind: Lobby::Unknown } => "Nicht mehr im Spiel",
                    Incident::NoProgress { max_level: true, .. } => "Keine Beute/Bewegung mehr (Höchststufe)",
                    Incident::NoProgress { .. } => "Keine EXP/Zeny mehr",
                };
                let start = match i {
                    Incident::AutohuntOff { since } | Incident::NoProgress { since, .. } => *since,
                    _ => e.at,
                };
                // With the end empty: it is filled in when the incident ends.
                let start = self.wall(start);
                self.incident_rows.started(&e.char, e.at, kind, start);
            }
            if let Some(n) = &self.notifier {
                // Short and to the point: the event, then in one or two lines what else is wrong
                // and when the next storage run is due.
                let mut note = e.note(&|t| self.clock(t));
                let brief = self.brief_text(&e.char, matches!(e.what, What::Plan(_)));
                if !brief.is_empty() {
                    note.text = format!("{}\n{}", note.text, brief);
                }
                n.send(Cmd::Note(note));
            }
        }
        // Incidents that ended (all green again, logged out, back in the lobby): their line in
        // the protocol gets the end.
        for (name, w) in self.watches.iter_mut() {
            for (at, end) in w.take_ended() {
                let end = self.wall0 + chrono::Duration::milliseconds((end * 1000.0) as i64);
                self.incident_rows.ended(name, at, end);
            }
        }
        let held = &self.held;
        self.incident_rows.settle(now, |c, at| held.iter().any(|(e, _)| e.char == c && e.at == at));
    }

    /// The inventories of all hunting characters, for the storage plan.
    fn inventories(views: &[CharView], bases: &BTreeMap<String, u32>) -> Vec<grindwatch::storageplan::Inventory> {
        views
            .iter()
            // A character that loots nothing never needs emptying.
            .filter(|v| v.autohunt == Some(true) && v.state != ClientState::Minimized && !v.no_loot)
            .filter_map(|v| {
                let (cur, max, _) = v.weight?;
                let full_in = v.weight_full_secs?;
                // In pots mode by the weight without the autopot's potions and the loot alone.
                let rate = v.loot_per_h.or(v.weight_per_h.map(|r| r.0)).filter(|r| *r > 0.0)? / 3600.0;
                let full = max as f64 * v.weight_full;
                let now_w = v.loot_weight.unwrap_or(cur);
                // After storage it keeps what it had after the last run (in pots mode without the
                // potions), else about 15 %. Equipment always weighs something: a stored base near
                // 0 was a misread. Without potions it cannot have kept more than it carries now.
                let base = bases.get(&v.name).map(|b| *b as f64).filter(|b| *b >= max as f64 * 0.02).unwrap_or(max as f64 * 0.15);
                let base = if v.loot_weight.is_some() { base.min(now_w as f64) } else { base };
                let base = base.min(full * 0.8);
                Some(grindwatch::storageplan::Inventory { name: v.name.clone(), full_in, refill: (full - base) / rate, share: now_w as f64 / max.max(1) as f64 })
            })
            .collect()
    }

    /// Plans the next storage runs for all hunting characters (every few seconds). A message
    /// goes out when the window of the next run opens, and a last reminder shortly before its
    /// deadline unless the inventories were emptied by then.
    fn plan_storage(&mut self, now: f64) {
        if now < self.next_plan {
            return;
        }
        self.next_plan = now + PLAN_EVERY;
        let views = self.shared.lock().unwrap().views.clone();
        let invs = Self::inventories(&views, &self.weight_log.bases);
        let sleep = self.notifier.as_ref().and_then(|n| n.state().cfg.sleep());
        let local = chrono::Local::now();
        let now_min = chrono::Timelike::hour(&local) as f64 * 60.0 + chrono::Timelike::minute(&local) as f64 + chrono::Timelike::second(&local) as f64 / 60.0;
        let utc = chrono::Utc::now();
        let utc_min = chrono::Timelike::hour(&utc) as f64 * 60.0 + chrono::Timelike::minute(&utc) as f64 + chrono::Timelike::second(&utc) as f64 / 60.0;
        let woe = match self.notifier.as_ref().map(|n| {
            let st = n.state();
            (st.cfg.woe_on, st.cfg.woe_sea)
        }) {
            Some((true, sea)) => grindwatch::storageplan::woe_blocks(&grindwatch::storageplan::official_woe(sea), chrono::Datelike::weekday(&utc).num_days_from_monday(), utc_min),
            _ => Vec::new(),
        };
        // Times away from the PC (work, out), in local time like the night.
        let away = self.notifier.as_ref().and_then(|n| n.state().cfg.away());
        let away_blocks = away.map_or(Vec::new(), |a| grindwatch::storageplan::away_blocks(&a, chrono::Datelike::weekday(&local).num_days_from_monday(), now_min));
        let nights = grindwatch::storageplan::blocks(&grindwatch::storageplan::nights(sleep, now_min), woe.into_iter().chain(away_blocks).collect());
        // The Gym Pass adds 2000 to the weight limit (10 levels of 200). A hunting character far
        // below the others probably lacks it: how much longer it would last with it.
        let marked = self.notifier.as_ref().map_or(Vec::new(), |n| n.state().cfg.gym_pass.clone());
        let full_pct = self.cfg.weight_full_pct / 100.0;
        let gym_hints: Vec<(String, u32, f64, f64)> = views
            .iter()
            .filter(|v| v.autohunt == Some(true) && !v.no_loot && !marked.iter().any(|m| names::same_name(m, &v.name)))
            .filter_map(|v| {
                let (_, max, _) = v.weight?;
                let rate = v.weight_per_h.map(|r| r.0).filter(|r| *r > 20.0)?;
                if max >= GYM_HINT_BELOW {
                    return None;
                }
                let base = self.weight_log.bases.get(&v.name).map(|b| *b as f64).filter(|b| *b >= max as f64 * 0.02).unwrap_or(max as f64 * 0.15);
                let hours = |limit: f64| (limit * full_pct - base).max(0.0) / rate;
                Some((v.name.clone(), max, hours(max as f64), hours(max as f64 + GYM_PASS_WEIGHT)))
            })
            .collect();
        self.shared.lock().unwrap().gym_hints = gym_hints;
        // Made once: the plan of the messages is the first three runs of the day's (each run
        // depends only on the ones before). Up to 1.3.292 both were searched every 10 s, up to a
        // second of a processor each time on the reading thread.
        let day = grindwatch::storageplan::plan_with(&invs, 12, &nights, PLAN_WAIT);
        let plan: Vec<grindwatch::storageplan::Run> = day.iter().take(3).cloned().collect();
        let wanted = {
            let mut s = self.shared.lock().unwrap();
            // The window shows every run of the next 24 hours (the first is the same in both).
            s.plan = day.iter().filter(|r| r.from <= 24.0 * 3600.0).cloned().collect();
            s.plan_at = Some(Instant::now());
            std::mem::take(&mut s.status_wanted)
        };
        // The plan always shows in the window; messages about it only with the storage plan
        // switched on in the Telegram settings (on by default).
        if !self.notifier.as_ref().map_or(false, |n| n.state().cfg.wants(grindwatch::notify::Category::Plan)) {
            self.plan_reminded = None;
            return;
        }
        // The day's plan with a picture of the tracker: on request, and once a day after getting
        // up (or at the first plan of the day). The UI adds the picture; without a window to
        // take it from, the text goes alone.
        let wake_min = sleep.map_or(0.0, |s| (s.start_min as f64 + s.hours * 60.0) % 1440.0);
        let today = local.format("%d.%m.%Y").to_string();
        let daily = !day.is_empty() && now_min >= wake_min && std::fs::read_to_string(day_plan_path()).map_or(true, |d| d.trim() != today);
        if (wanted || daily) && self.status_since.is_none() {
            if daily {
                let _ = std::fs::write(day_plan_path(), &today);
            }
            let text = day_plan_text(&day, &nights, sleep);
            self.shared.lock().unwrap().status_request = Some(text);
            self.status_since = Some(now);
        }
        if let Some(t) = self.status_since {
            let mut s = self.shared.lock().unwrap();
            if s.status_request.is_none() {
                self.status_since = None;
            } else if now - t > 20.0 {
                let text = s.status_request.take().unwrap_or_default();
                drop(s);
                self.status_since = None;
                if let Some(n) = &self.notifier {
                    n.send(Cmd::Status { text, png: None });
                }
            }
        }
        let Some(next) = plan.first() else { return };
        // The same run as before (its deadline moves a little with the rates)?
        let deadline = now + next.until;
        let stage = match self.plan_reminded {
            Some((d, stage)) if (d - deadline).abs() < 1800.0 => stage,
            _ => 0,
        };
        let due = if stage == 0 && next.from <= 0.0 {
            Some(false)
        } else if stage < 2 && next.until <= PLAN_LAST_SECS {
            Some(true)
        } else {
            None
        };
        if let Some(last) = due {
            self.plan_reminded = Some((deadline, if last { 2 } else { 1 }));
            let text = plan_text(&plan, &invs, last);
            self.events.push(NotifyEvent { char: "Alle Chars".into(), what: What::Plan(text), map: None, at: now, cause: None, since: None });
        } else if stage > 0 {
            self.plan_reminded = Some((deadline, stage));
        }
    }

    /// A message about MVPs, for all characters (see `mvp`): an announcement with the switch for
    /// them on, a reminder (`remind`) with its own (both off by default).
    fn mvp_note(&self, key: String, text: String, remind: bool) {
        use grindwatch::notify::{Category, Note};
        if let Some(n) = self.notifier.as_ref().filter(|n| {
            let s = n.state();
            if remind { s.cfg.mvp_remind } else { s.cfg.mvp_msg }
        }) {
            n.send(Cmd::Note(Note { char: "Alle Chars".into(), category: Category::Mvp, key, text, item: None }));
        }
    }

    /// A message that a character meets a mini boss (see `miniboss`), with the switch for it on:
    /// for all characters (a muted one too, the switch is for all), held back per character and
    /// mini boss for 10 minutes (`notify::Gate`).
    fn miniboss_note(&self, who: &str, boss: &str, map: Option<&str>, now: f64) {
        use grindwatch::notify::{Category, Note};
        if let Some(n) = self.notifier.as_ref().filter(|n| n.state().cfg.miniboss_msg) {
            let text = grindwatch::miniboss::message(who, boss, map, self.wall(now).timestamp());
            n.send(Cmd::Note(Note { char: "Alle Chars".into(), category: Category::Miniboss, key: grindwatch::miniboss::note_key(who, boss), text, item: None }));
        }
    }

    /// The reminders of MVPs due within five minutes (see `mvp::Timers::reminders`).
    fn mvp_reminders(&mut self, now: f64) {
        if !grindwatch::mvp::enabled() {
            return;
        }
        let unix = self.wall(now).timestamp();
        let due = grindwatch::mvp::book().reminders(unix);
        for (mvp, at, exact) in due {
            self.mvp_note(grindwatch::mvp::note_key(&mvp, "soon", Some(at)), grindwatch::mvp::reminder(&mvp, at, exact, unix), true);
        }
    }

    /// What goes with a message in short: other characters' problems, and the next storage run
    /// (not for a message about the plan itself).
    fn brief_text(&self, about: &str, plan_message: bool) -> String {
        let (views, plan) = {
            let s = self.shared.lock().unwrap();
            (s.views.clone(), s.plan.clone())
        };
        let mut out = Vec::new();
        let others: Vec<String> = views
            .iter()
            .filter(|v| v.name != about && !v.name.starts_with("Name wird") && v.hunt.0 == Tone::Bad)
            .map(|v| format!("{} ({})", v.name, v.hunt.1))
            .collect();
        if !others.is_empty() {
            out.push(trf!("Außerdem: {}", others.join(", ")));
        }
        let plan_on = self.notifier.as_ref().map_or(false, |n| n.state().cfg.wants(grindwatch::notify::Category::Plan));
        if !plan_message && plan_on {
            if let Some(r) = plan.first() {
                let now = chrono::Local::now();
                let at = |secs: f64| (now + chrono::Duration::seconds(secs as i64)).format("%H:%M").to_string();
                let when = if r.until <= 60.0 { tr!("jetzt").to_string() } else { trf!("bis {}", at(r.until)) };
                out.push(trf!("Nächstes Entleeren {}: {}", when, r.chars.join(", ")));
            }
        }
        out.join("\n")
    }

    /// The overview for messages, from what the window shows right now.
    #[allow(dead_code)]
    fn overview_text(&self, low_pct: u8) -> String {
        let views = self.shared.lock().unwrap().views.clone();
        let lines: Vec<grindwatch::notify::CharLine> = views
            .iter()
            .filter(|v| !v.name.starts_with("Name wird"))
            .map(|v| grindwatch::notify::CharLine {
                name: v.name.clone(),
                map: v.map.clone(),
                share: v.weight.map(|(cur, max, _)| cur as f64 / max.max(1) as f64),
                full_in: v.weight_full_secs,
                no_loot: v.no_loot,
                rare_loot: v.looted_ago.is_some(),
                autohunt: v.autohunt,
                problem: (v.hunt.0 == Tone::Bad).then(|| v.hunt.1.clone()),
            })
            .collect();
        let now = chrono::Local::now();
        let at = |secs: f64| (now + chrono::Duration::seconds(secs as i64)).format("%H:%M").to_string();
        let mut text = grindwatch::notify::overview(&lines, low_pct, &now.format("%H:%M").to_string(), &at);
        let plan = self.shared.lock().unwrap().plan.clone();
        if !plan.is_empty() {
            text.push('\n');
            text.push_str(tr!("Storage Plan (Inventare entleeren, so selten wie möglich an den PC):"));
            for (k, r) in plan.iter().enumerate() {
                let when = if r.until <= 60.0 {
                    tr!("jetzt").to_string()
                } else if r.from <= 60.0 {
                    trf!("bis {}", at(r.until))
                } else {
                    trf!("{} bis {}", at(r.from), at(r.until))
                };
                let all = if r.everyone { format!(" ({})", tr!("einmal alle")) } else { String::new() };
                let bed = if r.before_sleep { format!(" ({})", tr!("vor dem Schlafen")) } else { String::new() };
                text.push_str(&format!("\n{}. {}: {}{}{}", k + 1, when, r.chars.join(", "), all, bed));
            }
        }
        text
    }

    /// A name the player removed from the name book leaves its client at once: nothing more is
    /// kept for it, its open reports are dropped, and the header is read anew. Its incidents in
    /// the protocol end now. A name whose file key changed (a look-alike of it was confirmed)
    /// loads its portrait anew from its own file.
    fn drop_removed_names(&mut self, now: f64) {
        let (names, keys) = {
            let s = self.shared.lock().unwrap();
            if s.names.version == self.names_version {
                return;
            }
            self.names_version = s.names.version;
            let keys: HashMap<isize, String> = self.clients.iter().filter_map(|(id, c)| Some((*id, s.names.file_key(c.name.as_ref()?)))).collect();
            (s.names.names.clone(), keys)
        };
        let wall0 = self.wall0;
        let wall = |t: f64| wall0 + chrono::Duration::milliseconds((t * 1000.0) as i64);
        for (id, c) in self.clients.iter_mut() {
            if c.portrait_tried && keys.get(id).is_some_and(|k| *k != c.portrait_key) {
                c.portrait_tried = false;
                c.avatar = None;
                c.avatar_world = None;
                c.portrait_cand = None;
                c.next_world = 0.0;
            }
            let Some(n) = c.name.clone().filter(|n| !names.contains(n)) else { continue };
            c.forget_name();
            if let Some(mut w) = self.watches.remove(&n) {
                for (at, end) in w.take_ended() {
                    self.incident_rows.ended(&n, at, wall(end));
                }
            }
            self.incident_rows.forget(&n, wall(now));
            self.held.retain(|(e, _)| e.char != n);
        }
    }

    fn notices(&self, capture: &crate::grabber::CaptureInfo) -> Vec<Notice> {
        let mut out = Vec::new();
        if self.ocr.is_none() {
            out.push(Notice {
                title: grindwatch::ocrlang::missing_title().into(),
                body: format!("{} {}", self.ocr_error.clone().unwrap_or_default(), grindwatch::ocrlang::missing_steps()),
                action: Some((tr!("Spracheinstellungen öffnen").into(), "ms-settings:regionlanguage".into())),
            });
        }
        if let Some(p) = &capture.problem {
            out.push(Notice {
                title: tr!("Spielfenster nur lesbar, solange sie sichtbar sind").into(),
                body: trf!(
                    "Windows liefert die Spielfenster nicht im Hintergrund ({}). Der Tracker liest sie deshalb vom Bildschirm: \
                     nur Spielfenster, die nicht minimiert und nicht von anderen Fenstern verdeckt sind. \
                     Abhilfe: Windows über Windows Update aktualisieren (Windows 10 ab Version 1903 oder Windows 11) und den Grafiktreiber aktuell halten.",
                    p
                ),
                action: None,
            });
        }
        if let Some((dir, e)) = &self.data_problem {
            out.push(Notice {
                title: tr!("Einstellungen werden nicht gespeichert").into(),
                body: trf!(
                    "Der Ordner {} lässt sich nicht beschreiben ({}). Der Tracker misst trotzdem, vergisst aber beim Beenden eigene Preise, Kill- und Loot-Summen. \
                     Bitte im Explorer prüfen, ob der Ordner schreibgeschützt ist (Rechtsklick, Eigenschaften).",
                    dir,
                    e
                ),
                action: None,
            });
        }
        out
    }

    /// Starts recording the window centre of one client (name in `debug/burst.flag`, else the
    /// first) every tick for 60 s into `debug/burst/`, to study what the client shows over time.
    fn debug_burst_start(&mut self, now: f64) {
        let flag = data_dir().join("debug").join("burst.flag");
        let Ok(want) = std::fs::read_to_string(&flag) else { return };
        let _ = std::fs::remove_file(&flag);
        let want = want.trim().to_lowercase();
        let id = self
            .order
            .iter()
            .find(|id| self.clients.get(id).and_then(|c| c.name.as_ref()).map_or(false, |n| want.is_empty() || n.to_lowercase() == want))
            .copied();
        if let Some(id) = id {
            let _ = std::fs::create_dir_all(data_dir().join("debug").join("burst"));
            self.burst = Some((id, now + 60.0, 0));
        }
    }

    fn debug_burst(&mut self, now: f64) {
        let Some((id, until, n)) = self.burst else { return };
        if now > until {
            self.burst = None;
            return;
        }
        if let Some(w) = self.win(id) {
            let (cw, ch) = (960u32.min(w.w), 760u32.min(w.h));
            let (x, y) = ((w.w - cw) as i32 / 2, (w.h - ch) as i32 / 2);
            if let Some(img) = self.grabber.grab(id, x, y, cw, ch).filter(|_| !self.grabber.foreign(id, x, y, cw, ch)) {
                let _ = save_png_rgba(&data_dir().join("debug").join("burst").join(format!("f{:03}.png", n)), &img);
            }
        }
        self.burst = Some((id, until, n + 1));
    }

    /// Takes back pickups listed in `loot-korrektur.json` (wrongly counted loot, e.g. a trade
    /// counted by an older version) from the loot log, once, and removes the file.
    fn apply_loot_corrections(&mut self) {
        #[derive(serde::Deserialize)]
        struct Correction {
            char: String,
            map: String,
            item: String,
            amount: u32,
            zeny: u64,
        }
        let path = data_dir().join("loot-korrektur.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let _ = std::fs::remove_file(&path);
        let Ok(list) = serde_json::from_str::<Vec<Correction>>(&text) else { return };
        for c in &list {
            self.loot_log.remove_pickup(&c.char, &c.map, &c.item, c.amount, c.zeny);
        }
        self.loot_log_dirty = true;
    }

    /// Who shares EXP with whom: characters on one map whose battle logs show the same EXP
    /// messages (see `killshare`). A character whose battle log is not read cannot be checked;
    /// until a check can tell, what was known on this map stays.
    fn update_sharing(&mut self, now: f64) {
        if now < self.next_share {
            return;
        }
        self.next_share = now + 5.0;
        let mut maps: Vec<(String, Vec<isize>)> = Vec::new();
        for id in &self.order {
            let Some(c) = self.clients.get(id) else { continue };
            if c.out_of_game() {
                continue;
            }
            let (Some(_), Some(map)) = (&c.name, &c.map) else { continue };
            match maps.iter_mut().find(|(m, _)| same_map(m, map)) {
                Some((_, ids)) => ids.push(*id),
                None => maps.push((map.clone(), vec![*id])),
            }
        }
        for (_, ids) in maps.into_iter().filter(|(_, ids)| ids.len() >= 2) {
            let cs: Vec<&Client> = ids.iter().filter_map(|id| self.clients.get(id)).collect();
            let readable: Vec<bool> = cs.iter().map(|c| c.chats.exp_window().is_some() && !c.minimized && !c.loading && c.stats.rt.session.lines > 0).collect();
            let logs: Vec<Vec<(f64, u64)>> = cs.iter().map(|c| c.exp_log.iter().copied().collect()).collect();
            let groups = killshare::share_groups(cs.len(), |i, j| {
                (readable[i] && readable[j]).then(|| killshare::shares(&logs[i], &logs[j], cs[i].map_since.max(cs[j].map_since), now)).flatten()
            });
            let found: Vec<Option<Vec<String>>> = groups.into_iter().map(|g| g.map(|g| g.into_iter().filter_map(|j| cs[j].name.clone()).collect())).collect();
            let partners: Vec<Option<&Vec<String>>> = found.iter().zip(&cs).map(|(f, c)| f.as_ref().or(c.partners.as_ref())).collect();
            let taken = partner_lines(&cs, &partners, &readable, now);
            let pooled = pooled_shares(&cs, &partners, &readable, self.cfg.tolerance_pct);
            let probe = self.kills.lock().unwrap().probe.clone().filter(|p| p.active(Instant::now()));
            for (((id, partners), got), pooled) in ids.iter().zip(found).zip(taken).zip(pooled) {
                let Some(c) = self.clients.get_mut(id) else { continue };
                if let Some(p) = partners {
                    c.partners = Some(p);
                }
                c.stats.group_share = pooled.map(|sh| (sh, now));
                if got.is_empty() {
                    continue;
                }
                if let Some(p) = &probe {
                    let vals: Vec<String> = got.iter().map(|g| format!("{}@{:.1}@{}", g.1, now - g.0, g.2)).collect();
                    killwatch::append("killprobe_partner.csv", &format!("{};{};{};{}\r\n", p.ms(Instant::now()), id, c.name.as_deref().unwrap_or(""), vals.join("|")));
                }
                let lines: Vec<(f64, u64)> = got.iter().map(|g| (g.0, g.1)).collect();
                c.note_extra(now, &lines);
                c.stats.partner_lines.extend(got.into_iter().map(|g| (g.1, g.2)));
            }
        }
    }

    /// Starts a 3-minute recording of the kill counter when `debug/killprobe.flag` exists: every
    /// sample's bars, new monsters ("d": first seen dying) and the share of the fight zone under
    /// game windows (`killprobe.csv`), every battle log read that brought EXP messages, with each
    /// message's base EXP (`killprobe_exp.csv`), the lines taken over from a partner's battle log
    /// (`killprobe_partner.csv`: base EXP, seconds since first read, partner), the characters
    /// (`killprobe_chars.csv`) and 30 s of frames of the client named in the flag.
    /// `examples/killreplay` replays it.
    fn debug_killprobe_start(&mut self) {
        let dir = data_dir().join("debug");
        let Ok(want) = std::fs::read_to_string(dir.join("killprobe.flag")) else { return };
        let _ = std::fs::remove_file(dir.join("killprobe.flag"));
        // "<name>" saves 12 s of that client's frames, "<name>|voll" scans whole windows.
        let full = want.contains("|voll") || want.contains("|schnell");
        let fast = want.contains("|schnell");
        let want = want.split('|').next().unwrap_or("").trim().to_lowercase();
        let start = Instant::now();
        let mut frames = None;
        let mut chars = String::new();
        for id in &self.order {
            let Some(c) = self.clients.get(id) else { continue };
            let name = c.name.clone().unwrap_or_default();
            if !want.is_empty() && name.to_lowercase() == want {
                frames = Some((*id, start + Duration::from_secs(30)));
            }
            chars += &format!("{};{};{};{:?};{:?}\r\n", id, name, c.map.as_deref().unwrap_or(""), c.autohunt, c.level);
        }
        let fast_id = if fast { frames.map(|f| f.0) } else { None };
        // A fast probe measures timing only: no frames are saved, they would slow it down.
        let frames = if fast { None } else { frames };
        let until = start + Duration::from_secs(if fast { 90 } else { 180 });
        // The files of a probe before are cleared under the lock the kill thread writes them
        // under, so none of its rows and frames still queued lands in this one's (see
        // `killwatch::while_probe`).
        {
            let mut kills = self.kills.lock().unwrap();
            for f in ["killprobe.csv", "killprobe_exp.csv", "killprobe_chars.csv", "killprobe_partner.csv"] {
                let _ = std::fs::remove_file(dir.join(f));
            }
            let _ = std::fs::remove_dir_all(dir.join("killprobe"));
            kills.probe = Some(Probe { start, until, frames, full, fast: fast_id });
        }
        killwatch::append("killprobe_chars.csv", &chars);
    }

    /// Writes full frames and the per-client state to `debug/` when `debug/dump.flag` exists.
    fn debug_dump(&mut self) {
        let now = self.now();
        let dir = data_dir().join("debug");
        let flag = dir.join("dump.flag");
        if !flag.exists() {
            return;
        }
        let _ = std::fs::remove_file(&flag);
        let mut txt = String::new();
        for (i, w) in self.wins.clone().iter().enumerate() {
            if let Some(img) = self.grabber.grab(w.id, 0, 0, w.w, w.h).filter(|_| !self.shows_other(w.id)) {
                let _ = save_png_rgba(&dir.join(format!("win{}.png", i)), &img);
            }
            if let Some(c) = self.clients.get(&w.id) {
                let st = &c.stats;
                txt.push_str(&format!(
                    "win{} hwnd={} {}x{} min={} name={:?} lv={:?} map={:?} autohunt={:?} loading={} lobby={:?} confirm={} chat={} chatfail={} lines={} base={} job={} bar_gain={:.0} share={:?} bars={:?} avatar={}\r\n",
                    i,
                    w.id,
                    w.w,
                    w.h,
                    c.minimized,
                    c.name,
                    c.level,
                    c.map,
                    c.autohunt,
                    c.loading,
                    c.lobby.map(|(k, _)| k),
                    c.confirm,
                    c.chats.describe(now),
                    c.chats.scans_failed,
                    st.rt.session.lines,
                    st.rt.session.base,
                    st.rt.session.job,
                    st.rt.bar.gained,
                    (st.line_share, st.rt.bar.levelups, st.rt.bar.false_levelups),
                    st.bars,
                    format!(
                        "{} weight={:?} hp={:?} sp={:?} window={} kills={} base_lines={} source={:?} bar_kills={} exp_kills={} partners={:?} cover={:.2} kills_secs={:.0} hoechststufe={} scan_vor={:.0}s scan_abstand={:.0}s hud={} schwert={:?} map_reads={} dim={} getrennt={:?} anzeige={:?} laden={} schadenszeilen={}",
                        if c.avatar_world.is_some() { "world" } else if c.avatar.is_some() { "front" } else { "-" },
                        c.weight,
                        c.hp,
                        c.sp,
                        match c.basic_at {
                            Some(at) => format!(
                                "gross@{:?}{}{}/verloren{}",
                                at,
                                if c.basic_short { "/klein" } else { "" },
                                c.weight_hidden_since.map_or(String::new(), |t| format!("/gewicht-nicht-lesbar-seit-{:.0}s", self.now() - t)),
                                c.basic_lost
                            ),
                            None => format!("klein@{:?}", c.win_at),
                        },
                        c.kill_session,
                        st.rt.session.events.iter().filter(|e| e.1 > 0).count(),
                        c.kill_source,
                        c.bar_session,
                        c.exp_session,
                        c.partners,
                        c.cover,
                        c.kills_since.map_or(0.0, |t| self.now() - t),
                        c.max_level,
                        now - c.last_scan,
                        scan_gap(c, platform::foreground() == Some(w.id), frozen_since(self.kills.lock().unwrap().wins.get(&w.id), Instant::now()).is_some()),
                        c.hud_tick,
                        c.sword_at,
                        c.map_reads.len(),
                        c.dim_since.is_some(),
                        c.disconnected,
                        c.display,
                        c.vending.is_some(),
                        // Whether the game prints its damage messages here (`DamageLines`).
                        if c.damage_lines.seen { "gesehen".to_string() } else { format!("keine/{}-hp-einbrueche", c.damage_lines.falls) }
                    ),
                ));
                // What happened to its map, the mini boss marks and fights included (a missed
                // mark, 03.12.2026: whether its coordinates were read at all).
                for e in &c.map_events {
                    txt.push_str(&format!("    Map-Ereignis: {e}\r\n"));
                }
            }
        }
        let _ = std::fs::write(dir.join("dump.txt"), txt);
    }
}

/// The newer half of a log file: from the first line that starts in its second half (nothing if
/// none does). Cut on bytes, a line end is always a character's end: the middle may lie inside a
/// character, and the market log's notes are German. Cut as text, the "ü" in the middle of
/// `markt-protokoll.txt` panicked on 17.10.2026 at 21:17:32 and 21:17:33 (1.3.179): the notes and
/// the market recording of those moments were lost, and the panic stood in `fehler.txt`.
fn newer_half(old: &[u8]) -> &[u8] {
    let cut = old.len() / 2;
    let from = old[cut..].iter().position(|&b| b == b'\n').map_or(old.len(), |i| cut + i + 1);
    &old[from..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_market_log_is_halved_at_a_line_also_with_an_umlaut_in_the_middle() {
        // Lines as in markt-protokoll.txt, the last one longer byte by byte until the middle byte
        // lies inside an "ü" (as on 17.10.2026 at 21:17:32: byte 131117, inside 131116..131118).
        let lines: String = (0..20).map(|i| format!("17.10. 21:17:{i:02}  Mafioso (Prontera Market Street)  Stand für Stand geprüft\r\n")).collect();
        let old = (0..200)
            .map(|n| format!("{lines}17.10. 21:17:33  {}\r\n", "x".repeat(n)))
            .find(|t| !t.is_char_boundary(t.len() / 2))
            .expect("die Mitte in einem Zeichen");
        let kept = std::str::from_utf8(newer_half(old.as_bytes())).expect("ganze Zeichen");
        assert!(old.ends_with(kept) && kept.starts_with("17.10. 21:17:"), "{kept}");
        // The newer half, from the first whole line after the middle.
        assert!(kept.len() <= old.len() / 2 && kept.len() + 120 > old.len() / 2, "{} von {}", kept.len(), old.len());
        // No line starts after the middle: nothing stays (as before).
        assert_eq!(newer_half(b"eine Zeile \xc3\xbc\r\n"), b"");
        assert_eq!(newer_half(b""), b"");
    }

    #[test]
    fn a_still_picture_counts_only_while_autohunt_runs() {
        let now = Instant::now();
        let Some(since) = now.checked_sub(Duration::from_secs(30)) else { return };
        let wk = WinKills { still_since: Some(since), ..WinKills::default() };
        assert_eq!(still_hunting(Some(&wk), Some(AutoHunt::On), now), Some(since));
        // Leeching, played by hand, autohunt off or never read: standing still is fine.
        assert_eq!(still_hunting(Some(&wk), Some(AutoHunt::Off), now), None);
        assert_eq!(still_hunting(Some(&wk), None, now), None);
        // Still for a moment only.
        let wk = WinKills { still_since: now.checked_sub(Duration::from_secs(5)), ..wk };
        assert_eq!(still_hunting(Some(&wk), Some(AutoHunt::On), now), None);
    }

    #[test]
    fn a_still_picture_alone_is_no_hanging_client() {
        // V4nilla leeching in Sograt Desert (Chris, 16.10.2026, version 1.3.53): nothing moves,
        // no box, Windows says the client responds.
        assert_eq!(standstill(false, false), None);
        // Windows says it does not respond (see `hangs`): it hangs, box or no box looked for.
        assert_eq!(standstill(false, true), Some(false));
        // The "connection lost" box counts with or without an answer from the window.
        assert_eq!(standstill(true, false), Some(true));
        assert_eq!(standstill(true, true), Some(true));
    }

    #[test]
    fn only_windows_saying_not_responding_makes_a_client_hang() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        // A tick a second; Windows says "not responding" from 10 s on: it hangs from 30 s on.
        let (mut since, mut first) = (None, None);
        for s in 0..60 {
            since = hung_since(since, s >= 10, at(s));
            if first.is_none() && hangs(since, Some(AutoHunt::On), false, at(s)) {
                first = Some(s);
            }
        }
        assert_eq!((since, first), (Some(at(10)), Some(30)));
        // One answer in between starts over.
        let mut since = None;
        for s in 0..40 {
            since = hung_since(since, s != 25, at(s));
        }
        assert_eq!(since, Some(at(26)));
        assert!(!hangs(since, Some(AutoHunt::On), false, at(39)));
        // Only while autohunt runs (a stopped leech shows as "no EXP"), only in the game.
        let since = Some(at(0));
        assert!(hangs(since, Some(AutoHunt::On), false, at(20)));
        assert!(!hangs(since, Some(AutoHunt::Off), false, at(20)));
        assert!(!hangs(since, None, false, at(20)));
        assert!(!hangs(since, Some(AutoHunt::On), true, at(20)));
        // A window that answers never hangs: whatever its picture does, whatever lies over it.
        assert!(!hangs(None, Some(AutoHunt::On), false, at(3600)));
    }

    #[test]
    fn a_hang_behind_a_window_is_reported_a_covered_window_is_not() {
        // An hour, a tick a second, both clients hunting and read from the visible screen, where
        // another window lies over them: their looks never stand still (`killwatch::still_after`),
        // so `frozen` stays false. A hangs from 600 s to 1500 s behind a window that keeps
        // changing (Windows says so from 605 s on, told after `HANG_TOLD_AFTER`); B answers all
        // along under a still window.
        let t0 = Instant::now();
        for (name, hang, want) in [("A", true, vec![(905, false)]), ("B", false, vec![])] {
            let (mut since, mut alerted, mut alerts) = (None, false, Vec::new());
            for s in 0..3600u64 {
                let now = t0 + Duration::from_secs(s);
                since = hung_since(since, hang && (605..1500).contains(&s), now);
                let told = hang_told(hangs(since, Some(AutoHunt::On), false, now), since, now);
                if let Some(disconnected) = standstill_alert(false, None, told, &mut alerted) {
                    alerts.push((s, disconnected));
                }
            }
            assert_eq!(alerts, want, "{}", name);
        }
        // Hanging with the picture standing still (the window capture sees it so): one report,
        // not one per tick, and a new one only for a new hang after the picture moved again.
        let mut alerted = false;
        assert_eq!(standstill_alert(true, None, true, &mut alerted), Some(false));
        assert_eq!(standstill_alert(true, None, true, &mut alerted), None);
        assert_eq!(standstill_alert(true, None, false, &mut alerted), None);
        assert_eq!(standstill_alert(false, None, false, &mut alerted), None);
        assert_eq!(standstill_alert(true, None, true, &mut alerted), Some(false));
    }

    #[test]
    fn a_stutter_of_the_whole_pc_is_no_hang_report() {
        // How long Windows said "not responding" on the user's PC (autohunt-protokoll.csv: 20 s
        // until the report plus its length): Knechtus_Maximus 22.10.2026 09:05:53 (44 s),
        // Holycashcow 10:19:45 (87 s), I-Farm-Everything 20.10. 17:12:32 (191 s), Holycashcow
        // 19.10. 15:12:41 (290 s, the longest), all over by themselves, all reported. And a
        // client that hangs for good (nico and Peta, 19.10., five hours).
        let t0 = Instant::now();
        for (secs, want) in [(44u64, vec![]), (87, vec![]), (191, vec![]), (290, vec![]), (5 * 3600, vec![(400u64, false)])] {
            let (mut since, mut alerted, mut alerts) = (None, false, Vec::new());
            let mut lines = Vec::new();
            for s in 0..6 * 3600u64 {
                let now = t0 + Duration::from_secs(s);
                // The picture stands still while the client does not draw.
                let not_responding = (100..100 + secs).contains(&s);
                since = hung_since(since, not_responding, now);
                let hung = hangs(since, Some(AutoHunt::On), false, now);
                let told = hang_told(hung, since, now);
                if let Some(disconnected) = standstill_alert(not_responding, None, told, &mut alerted) {
                    alerts.push((s, disconnected));
                }
                // What the status line says (see `CharView::hunt`): "hängt" only once told.
                let line = if told { "hängt" } else if hung { "ruckelt" } else { "" };
                if lines.last() != Some(&line) {
                    lines.push(line);
                }
            }
            assert_eq!(alerts, want, "{} s", secs);
            let shown: &[&str] = if want.is_empty() { &["", "ruckelt", ""] } else { &["", "ruckelt", "hängt", ""] };
            assert_eq!(lines, shown, "{} s", secs);
        }
    }

    #[test]
    fn a_box_found_ends_only_when_reads_miss_it() {
        // A hunting character's frozen picture is read until the box is found; not hunting, not.
        assert!(box_check(true, true, None, 0, false));
        assert!(!box_check(true, false, None, 0, false));
        assert!(!box_check(false, true, None, 0, false));
        // Found: a frozen picture still shows it, one that moves is read again (also with
        // autohunt off: after a relog the box has to be seen gone).
        assert!(!box_check(true, true, Some(true), 0, false));
        assert!(box_check(false, false, Some(true), 0, false));
        // The picture moving ends no box found …
        assert_eq!(box_after(false, Some(true), None, 0), (Some(true), 0));
        assert_eq!(box_after(false, Some(true), Some(true), 0), (Some(true), 0));
        // … one read that misses it neither, and it is followed up even on a still picture …
        assert_eq!(box_after(false, Some(true), Some(false), 0), (Some(true), 1));
        assert!(box_check(true, true, Some(true), 1, false));
        assert_eq!(box_after(false, Some(true), Some(true), 1), (Some(true), 0));
        // … two in a row do.
        assert_eq!(box_after(true, Some(true), Some(false), 1), (None, 0));
        // Without a box the picture moving starts over, as before.
        assert_eq!(box_after(false, Some(false), None, 0), (None, 0));
        assert_eq!(box_after(true, None, Some(false), 0), (Some(false), 0));
        assert_eq!(box_after(true, Some(false), None, 0), (Some(false), 0));
        assert!(!picture_live(false, Some(true)));
        assert!(picture_live(false, Some(false)));
        assert!(!picture_live(true, None));
    }

    #[test]
    fn a_connection_lost_for_hours_stays_one_incident() {
        // Fiese_Hexe, 16.10.2026 02:41–07:57: the box stood for five hours, but the client drew
        // on behind it and the picture moved every one to three minutes. The autohunt icon behind
        // the box read "on" then, ended the incident ("Wieder verbunden"), and the next standstill
        // opened a new one: 181 in the log. Here: a scan every 5 s, the box from 60 s to 5 h, the
        // picture moving once every 2 minutes, one read in between that misses the box.
        const END: f64 = 18000.0;
        let mut w = CharWatch::new("Fiese_Hexe");
        w.set_map("Nordfeld Cave 2F");
        let (mut found, mut misses, mut alerted, mut changed) = (None, 0u8, false, 0.0);
        let (mut incidents, mut reminders, mut resolved) = (Vec::new(), Vec::new(), Vec::new());
        let mut t = 0.0;
        while t < END + 60.0 {
            let shown = (60.0..END).contains(&t);
            // Live, the picture changes all the time; behind the box only now and then.
            if !shown || (t - 60.0) % 120.0 == 100.0 {
                changed = t;
            }
            let frozen = t - changed >= FROZEN_AFTER;
            let read = box_check(frozen, true, found, misses, false).then_some(shown && t != 1000.0);
            (found, misses) = box_after(frozen, found, read, misses);
            let mut events = Vec::new();
            if picture_live(frozen, found) {
                events.extend(w.autohunt(t, AutoHunt::On));
            }
            if let Some(disconnected) = standstill_alert(frozen, found, false, &mut alerted) {
                events.extend(w.lost(t, disconnected));
            }
            events.extend(w.remind(t));
            for e in events {
                match e.what {
                    What::Incident(Incident::Disconnected) if e.since.is_none() => incidents.push(t),
                    What::Incident(_) => reminders.push(t),
                    What::Resolved { .. } => resolved.push(t),
                    _ => {}
                }
            }
            t += 5.0;
        }
        // Still for 20 s since the last change at 55 s, the box read: one incident.
        assert_eq!(incidents, vec![75.0], "one incident");
        // Reminders after 10 and 30 minutes, then every hour.
        assert_eq!(reminders, vec![685.0, 1885.0, 5485.0, 9085.0, 12685.0, 16285.0]);
        // The box gone (two reads miss it), then autohunt seen on twice: connected again.
        assert_eq!(resolved, vec![END + 10.0]);
    }

    #[test]
    fn incidents_stand_in_the_protocol_with_their_end() {
        use chrono::TimeZone;
        let dir = std::env::temp_dir().join(format!("grindwatch_vorfaelle_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("autohunt-protokoll.csv");
        let t0 = chrono::Local.with_ymd_and_hms(2026, 10, 16, 2, 40, 0).unwrap();
        let wall = |t: f64| t0 + chrono::Duration::milliseconds((t * 1000.0) as i64);
        let lines = || std::fs::read_to_string(&path).unwrap().lines().skip(1).map(String::from).collect::<Vec<_>>();
        let none_held = |_: &str, _: f64| false;
        let mut rows = IncidentRows::new(path.clone());
        // Fiese_Hexe disconnected at 02:41:10, Bandito dead at 02:46:40: both lines stand at once,
        // the end empty while it lasts (and so after a crash or the end of the tracker).
        rows.started("Fiese_Hexe", 70.0, "Verbindung getrennt", wall(70.0));
        rows.started("Bandito", 400.0, "Tot (HP 0)", wall(400.0));
        rows.settle(500.0, none_held);
        assert_eq!(lines(), ["16.10.2026;Fiese_Hexe;Verbindung getrennt;02:41:10;;", "16.10.2026;Bandito;Tot (HP 0);02:46:40;;"]);
        // Connected again five hours later: the same line gets end and duration, not a new one.
        rows.ended("Fiese_Hexe", 70.0, wall(19030.0));
        rows.settle(19031.0, none_held);
        assert_eq!(lines(), ["16.10.2026;Fiese_Hexe;Verbindung getrennt;02:41:10;07:57:10;316,0", "16.10.2026;Bandito;Tot (HP 0);02:46:40;;"]);
        // Over while its message was still held back (autohunt on again within the hold): the
        // line comes complete when it goes out, from when autohunt went off.
        rows.ended("Holycashcow", 20000.0, wall(20030.0));
        rows.settle(20031.0, |c, at| c == "Holycashcow" && at == 20000.0);
        rows.started("Holycashcow", 20000.0, "Autohunt gestoppt", wall(19940.0));
        rows.settle(20046.0, none_held);
        assert_eq!(lines()[2], "16.10.2026;Holycashcow;Autohunt gestoppt;08:12:20;08:13:50;1,5");
        // A character change undid the held message: no line, nothing kept.
        rows.ended("OnlySage", 21000.0, wall(21010.0));
        rows.settle(21011.0, none_held);
        assert!(rows.ended.is_empty() && rows.open.len() == 1);
        // A name removed from the name book: its open line ends then.
        rows.started("Khabib", 22000.0, "Client hängt", wall(22000.0));
        rows.forget("Khabib", wall(22060.0));
        rows.settle(22061.0, none_held);
        assert_eq!(lines()[3], "16.10.2026;Khabib;Client hängt;08:46:40;08:47:40;1,0");
        // Excel holds the file open: the end waits and is written 30 s later.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let excel = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
            rows.ended("Bandito", 400.0, wall(1000.0));
            rows.settle(23000.0, none_held);
            assert_eq!(rows.open.len(), 1, "waits while the file is held");
            drop(excel);
            rows.settle(23010.0, none_held);
            assert_eq!(rows.open.len(), 1, "not again at once");
            rows.settle(23030.0, none_held);
        }
        #[cfg(not(windows))]
        {
            rows.ended("Bandito", 400.0, wall(1000.0));
            rows.settle(23000.0, none_held);
        }
        assert!(rows.open.is_empty());
        assert_eq!(
            lines(),
            [
                "16.10.2026;Fiese_Hexe;Verbindung getrennt;02:41:10;07:57:10;316,0",
                "16.10.2026;Bandito;Tot (HP 0);02:46:40;02:56:40;10,0",
                "16.10.2026;Holycashcow;Autohunt gestoppt;08:12:20;08:13:50;1,5",
                "16.10.2026;Khabib;Client hängt;08:46:40;08:47:40;1,0",
            ]
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("\u{feff}Datum;Charakter;Problem;Beginn;Ende;Dauer (min)\r\n") && text.matches("\r\n").count() == 5, "{text:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn potions_over_the_limit_keep_the_autohunt_from_picking_up() {
        // I-Farm-Everything at 18:25: 3.998 of 5.500, 3.245 of it Cheese, drunk at 960 an hour.
        let w = Some((3998, 5500, 0.0));
        let s = full_by_pots(w, Some(753), 0.68, Some(960.0)).unwrap().unwrap();
        assert!((s - 258.0 / 960.0 * 3600.0).abs() < 1.0, "{s}");
        // The pace not known: full by the potions all the same.
        assert_eq!(full_by_pots(w, Some(753), 0.68, None), Some(None));
        // Below the limit, the loot itself over it (full as ever), or no potions counted.
        assert_eq!(full_by_pots(Some((3700, 5500, 0.0)), Some(455), 0.68, Some(960.0)), None);
        assert_eq!(full_by_pots(w, Some(3800), 0.68, Some(960.0)), None);
        assert_eq!(full_by_pots(w, None, 0.68, Some(960.0)), None);
    }

    #[test]
    fn the_fullest_inventory_comes_first() {
        let v = |name: &str, weight: Option<(u32, u32, f64)>| CharView { name: name.into(), weight, ..Default::default() };
        let mut views = vec![
            v("Name wird gelesen", Some((5000, 5000, 0.0))),
            v("Anna", Some((1000, 5000, 0.0))),
            v("Khabib", None),
            v("Bert", Some((4000, 5000, 0.0))),
            v("OnlySage", Some((2100, 3000, 0.0))),
            // 80.4 % and 80.0 % are both 80 %: the name decides, so they do not swap back and forth.
            v("Zora", Some((4020, 5000, 0.0))),
            v("Holycashcow", Some((0, 0, 0.0))),
        ];
        sort_by_weight(&mut views);
        let names: Vec<&str> = views.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["Bert", "Zora", "OnlySage", "Anna", "Holycashcow", "Khabib", "Name wird gelesen"]);
        // Pots mode: 90 % with the potions, 22 % once they are drunk: placed by the 22 %.
        let mut views = vec![v("Anna", Some((1000, 5000, 0.0))), v("Bert", Some((4000, 5000, 0.0))), CharView { loot_weight: Some(1100), ..v("Potter", Some((4500, 5000, 0.0))) }];
        sort_by_weight(&mut views);
        let names: Vec<&str> = views.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["Bert", "Potter", "Anna"]);
    }

    #[test]
    fn listed_bogus_pickups_leave_protocol_and_map_log() {
        let dir = std::env::temp_dir().join(format!("grindwatch-lootfix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let csv = "\u{feff}Datum;Uhrzeit;Charakter;Map;Item;Menge;NPC-Wert (Zeny)\r\n\
                   13.10.2026;18:16:27;JustSage;Sograt Desert;Helm;1;22000\r\n\
                   13.10.2026;18:18:34;JustSage;Sograt Desert;Helm;1;22000\r\n\
                   13.10.2026;18:19:00;Lisel_Hexe;Nordfeld Cave 2F;Brigan;1;373\r\n";
        std::fs::write(dir.join("loot-protokoll.csv"), csv).unwrap();
        std::fs::write(dir.join("loot-bereinigung.json"), r#"[{"datum":"13.10.2026","uhrzeit":"18:18:34","charakter":"JustSage","item":"Helm"}]"#).unwrap();
        let mut log = LootLog::default();
        log.add_pickup("JustSage", "Sograt Desert", "Helm", 1, 22000);
        log.add_pickup("JustSage", "Sograt Desert", "Helm", 1, 22000);
        assert!(apply_loot_cleanup(&dir, &mut log));
        let left = std::fs::read_to_string(dir.join("loot-protokoll.csv")).unwrap();
        assert!(left.contains("18:16:27") && !left.contains("18:18:34") && left.contains("Brigan"));
        assert_eq!(log.chars["JustSage"]["Sograt Desert"].items["Helm"], (1, 22000));
        assert_eq!(log.chars["JustSage"]["Sograt Desert"].zeny, 22000);
        // Done once: the list is put aside, a second start changes nothing.
        assert!(dir.join("loot-bereinigung.json.erledigt").exists());
        assert!(!apply_loot_cleanup(&dir, &mut log));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_hunter_with_its_toggles_seen_is_read_less_often() {
        // ThisIsAFK! on 5.11.2026: the party window over its toggles, killing all along. Read
        // every 20 s, its autohunt was known only after 68 min; it keeps the usual turn.
        let mut c = Client::new(1);
        c.name = Some("ThisIsAFK!".into());
        c.map = Some("Clock Tower B2F".into());
        c.hud_tick = true;
        c.bar_times.push_back(100.0);
        assert_eq!(scan_gap(&c, false, false), SCAN_MIN_GAP, "Zustand unbekannt, Schwert verdeckt");
        c.autohunt = Some(AutoHunt::On);
        assert_eq!(scan_gap(&c, false, false), SCAN_MIN_GAP, "Schwert verdeckt");
        c.sword_at = Some((1680, 102));
        assert_eq!(scan_gap(&c, false, false), SCAN_SETTLED_GAP);
        assert_eq!(scan_gap(&c, true, false), SCAN_MIN_GAP, "das Fenster vorne");
        assert_eq!(scan_gap(&c, false, true), SCAN_MIN_GAP, "stehendes Bild");
        c.autohunt = None;
        assert_eq!(scan_gap(&c, false, false), SCAN_MIN_GAP, "Zustand unbekannt");
        c.vending = Some(50.0);
        assert_eq!(scan_gap(&c, false, false), SCAN_SETTLED_GAP, "eigener Laden");
    }

    /// Three minutes of a character's kill count, one tick per second: an EXP message every
    /// `exp_every` seconds, a monster bar every `bar_every` seconds (0: none), windows covering
    /// `cover` of its fight zone; who it shares EXP with becomes known after `known_after`.
    fn three_minutes(solo: bool, partners: Option<Vec<&str>>, known_after: f64, exp_every: u32, bar_every: u32, cover: f32) -> Client {
        let mut c = Client::new(1);
        c.name = Some("Brutalus_Maximus".into());
        let mut bars = 0;
        for s in 1..=180u32 {
            let now = s as f64;
            if now >= known_after {
                c.partners = partners.as_ref().map(|p| p.iter().map(|n| n.to_string()).collect());
            }
            if bar_every > 0 && s % bar_every == 0 {
                bars += 1;
            }
            let exp: Vec<(f64, u64)> = if s % exp_every == 0 { vec![(now - 1.0, 2370)] } else { Vec::new() };
            c.count_kills(now, KillInput { solo, exp_works: s >= exp_every, exp: &exp, job: 0, est: 0, bar_total: Some(bars), cover });
        }
        c
    }

    #[test]
    fn party_kills_never_count() {
        // Brutalus_Maximus: shares EXP with ThatIsAFK!, ten monsters of its own seen in 3
        // minutes, an EXP message every 3 s: it shows its own 10, not the party's 60.
        let c = three_minutes(false, Some(vec!["ThatIsAFK!"]), 30.0, 3, 18, 0.58);
        assert_eq!(c.kill_source, KillSource::Bars);
        assert_eq!(kill_view(&c, 180.0).0, Some(10));
        assert_eq!(c.kill_total, 10);
    }

    #[test]
    fn fighters_and_loners_keep_their_own_kills() {
        // ThatIsAFK!: shares with Brutalus_Maximus and hits about half of the monsters itself.
        let c = three_minutes(false, Some(vec!["Brutalus_Maximus"]), 30.0, 3, 7, 0.0);
        assert_eq!((c.kill_source, kill_view(&c, 180.0).0), (KillSource::Bars, Some(25)));
        assert_eq!(c.party_total, 60);
        // Goldpiggies: on the same map, but nobody gets its EXP messages: they are its kills,
        // the one-hit kills its bars miss included.
        let c = three_minutes(false, Some(vec![]), 40.0, 6, 7, 0.0);
        assert_eq!((c.kill_source, kill_view(&c, 180.0).0), (KillSource::OwnExp, Some(30)));
        // Alone on its map: right away.
        let c = three_minutes(true, None, 0.0, 6, 7, 0.0);
        assert_eq!((c.kill_source, kill_view(&c, 180.0).0, c.kill_total), (KillSource::OwnExp, Some(30), 30));
        // While it cannot be told whether it shares EXP: its bars, as before.
        let c = three_minutes(false, None, 0.0, 3, 7, 0.58);
        assert_eq!((c.kill_source, kill_view(&c, 180.0).0), (KillSource::Bars, Some(25)));
    }

    #[test]
    fn chat_hint_rules() {
        let base = ChatState { box_found: true, first_tab_open: Some(true), expects_exp: true, ..Default::default() };
        assert_eq!(chat_hint(base), None, "gerade erst gefunden");
        assert_eq!(chat_hint(ChatState { silent_secs: 61.0, ..base }), Some(ChatHint::NoExp));
        assert_eq!(chat_hint(ChatState { silent_secs: 61.0, expects_exp: false, ..base }), None, "kein Hunt, keine Aussage");
        assert_eq!(chat_hint(ChatState { silent_secs: 600.0, exp_box: true, ..base }), None, "ein Fenster liefert EXP");
        assert_eq!(chat_hint(ChatState { first_tab_open: Some(false), ..base }), Some(ChatHint::WrongTab));
        assert_eq!(chat_hint(ChatState { box_found: false, scans_failed: 2, ..base }), None);
        assert_eq!(chat_hint(ChatState { box_found: false, scans_failed: 3, ..base }), Some(ChatHint::NoTab));
        // The battle log closed while the chat stays: no window delivers EXP any more.
        assert_eq!(chat_hint(ChatState { silent_secs: 61.0, exp_box: false, ..base }), Some(ChatHint::NoExp));
        assert!(ChatHint::NoExp.short().starts_with("Kampflog nicht erkannt"));
        assert!(ChatHint::NoTab.short().starts_with("Kampflog nicht erkannt"));
        // OnlyAutoHunt on 3.11.2026: his Skill Tree over his battle log, the general chat showing
        // buffs only, and its first tab open: the window over it is told, not the tab or the
        // messages switched off.
        let covered = ChatState { covered: true, ..base };
        assert_eq!(chat_hint(covered), None, "erst nach einer Minute ohne EXP");
        assert_eq!(chat_hint(ChatState { silent_secs: 61.0, ..covered }), Some(ChatHint::Covered));
        assert_eq!(chat_hint(ChatState { silent_secs: 61.0, first_tab_open: Some(false), ..covered }), Some(ChatHint::Covered));
        assert_eq!(chat_hint(ChatState { box_found: false, scans_failed: 3, ..covered }), Some(ChatHint::Covered), "kein anderes Chatfenster");
        assert_eq!(chat_hint(ChatState { silent_secs: 61.0, expects_exp: false, ..covered }), None, "kein Hunt, keine Aussage");
        assert_eq!(chat_hint(ChatState { silent_secs: 600.0, exp_box: true, ..covered }), None, "ein Fenster liefert EXP");
    }

    #[test]
    fn damage_messages_off_show_once_the_hp_fell_often_without_a_line() {
        // HolyMorningStar from 03.12.2026 on: the HP falls under the hits of the Clock Tower's
        // monsters, the battle log shows EXP and loot lines, not one damage line.
        let hp = |cur: u32| Some(Vital { cur, max: 4622 });
        let fall = |d: &mut DamageLines, log_lately: bool| {
            d.look(hp(4622), 0, log_lately);
            d.look(hp(4000), 0, log_lately);
        };
        let mut d = DamageLines::default();
        for _ in 0..NO_HITS_FALLS - 1 {
            fall(&mut d, true);
        }
        assert!(!d.off(), "noch zu wenige Treffer");
        fall(&mut d, true);
        assert!(d.off());
        // One damage line read: the messages are on, whatever came before.
        d.look(hp(3900), 1, true);
        assert!(!d.off());
        fall(&mut d, true);
        assert!(!d.off());

        let mut d = DamageLines::default();
        for _ in 0..NO_HITS_FALLS * 2 {
            fall(&mut d, false);
        }
        assert!(!d.off(), "ohne EXP- und Item-Zeilen ist der Kampflog nicht gelesen");
        // Less than 1 %, the death itself, another maximum (a level up, a buff), nothing read:
        // no fall.
        let mut d = DamageLines::default();
        for _ in 0..NO_HITS_FALLS * 2 {
            d.look(hp(4622), 0, true);
            d.look(hp(4590), 0, true);
            d.look(hp(0), 0, true);
            d.look(Some(Vital { cur: 4000, max: 5000 }), 0, true);
            d.look(None, 0, true);
        }
        assert_eq!(d.falls, 0);
        // A gain is no fall either; the HP read before a gap counts on after it.
        let mut d = DamageLines::default();
        d.look(hp(3000), 0, true);
        d.look(hp(4622), 0, true);
        d.look(None, 0, true);
        d.look(hp(4500), 0, true);
        assert_eq!(d.falls, 1);
    }

    #[test]
    fn a_closed_battle_log_stops_delivering_once_the_bar_moves() {
        assert!(!exp_delivering(None, Some(50.0), 100.0), "nie eine EXP-Zeile");
        assert!(exp_delivering(Some(90.0), Some(95.0), 100.0), "gerade eben");
        // Nothing killed for minutes (no monster around): still delivering.
        assert!(exp_delivering(Some(100.0), Some(104.0), 400.0));
        // Closed: the bar moves on, no line comes.
        assert!(!exp_delivering(Some(100.0), Some(250.0), 400.0));
        assert!(exp_delivering(Some(100.0), Some(250.0), 150.0), "noch keine Minute still");
    }

    /// The user's characters, as the name book knows them.
    fn book() -> NameBook {
        NameBook::with_names(&[
            "-Bianca-",
            "Lisel_Hexe",
            "Goldpiggies",
            "I-Loot-Everything",
            "Gregor_Kurzweilmann",
            "Brutalus_Maximus",
            "Bandito",
            "JustAutoHunt",
            "JustSage",
            "ThatIsAFK!",
            "ThatIsNuts!",
        ])
    }

    /// One header read at `now` through the name book; whether another character took the
    /// client.
    fn read(c: &mut Client, book: &mut NameBook, level: u32, raw: &str, now: f64) -> bool {
        c.header_read(Some(level), raw, false, book, now) == NameStep::Took { switched: true }
    }

    /// A name with umlauts read from the pixels ("Hödr", 2026-10-16: the Basic Information window
    /// open, the card stuck at "Name wird erkannt…") becomes the client's name like any other:
    /// three identical reads over ten seconds. It is never the confirmed "Hodr" of another
    /// character, and an OCR read with the umlaut is still nothing, as before.
    #[test]
    fn an_exact_read_with_umlauts_becomes_the_name() {
        let mut book = NameBook::with_names(&["Hodr"]);
        let mut c = Client::new(1);
        for t in [0.0, 2.0, 4.0] {
            c.header_read(Some(50), "Hödr", true, &mut book, t);
        }
        assert_eq!(c.name, None, "three reads within a moment");
        c.header_read(Some(50), "Hödr", true, &mut book, 12.0);
        assert_eq!(c.name.as_deref(), Some("Hödr"));
        assert!(book.contains("Hödr") && book.contains("Hodr"));
        // The other character is still taken for itself, and an exact read is never a slip of it.
        let mut d = Client::new(2);
        d.header_read(Some(60), "Hodr", true, &mut book, 0.0);
        assert_eq!(d.name.as_deref(), Some("Hodr"));
        let mut e = Client::new(3);
        for k in 0..10 {
            read(&mut e, &mut book, 40, "Jürgen", k as f64 * 5.0);
        }
        assert_eq!(e.name, None, "OCR: no name with an umlaut");
        for k in 0..4 {
            e.header_read(Some(40), "Jürgen", true, &mut book, 100.0 + k as f64 * 5.0);
        }
        assert_eq!(e.name.as_deref(), Some("Jürgen"));
    }

    /// Swalley's ".Vaer" (dot in front): his book of 16.10.2026 has OCR's "Vaer", and the window
    /// kept that name after a restart (`fenster-namen.json`). The pixels' ".Vaer" takes the
    /// window like a new name, and OCR's "Vaer" is gone from the book.
    #[test]
    fn the_exact_spelling_takes_over_from_ocr_s() {
        let mut book = NameBook::with_names(&["Daemn", "Vaer"]);
        let mut c = Client::new(1);
        c.header_read(Some(46), "Vaer", false, &mut book, 0.0);
        assert_eq!(c.name.as_deref(), Some("Vaer"));
        let mut took = None;
        for t in [2.0, 4.0, 6.0, 8.0, 10.0, 12.0] {
            if c.header_read(Some(46), ".Vaer", true, &mut book, t) == (NameStep::Took { switched: true }) {
                took = Some(t);
            }
        }
        assert_eq!(took, Some(12.0), "three reads over ten seconds, as any new name");
        assert_eq!(c.name.as_deref(), Some(".Vaer"));
        assert_eq!(book.names, [".Vaer", "Daemn"]);
        // OCR's read without the dot keeps the name.
        assert_eq!(c.header_read(Some(46), "Vaer", false, &mut book, 14.0), NameStep::Kept);
        assert_eq!(c.name.as_deref(), Some(".Vaer"));
    }

    /// Helly's two windows (17.10.2026 23:41, his name log): the Assassin "helIyy" (small L,
    /// capital i) and the Rogue "heIIyy" (two capital i), both new, read from the pixels every
    /// two seconds side by side. The first one confirmed took the other window too, as OCR's
    /// look-alike of it: two cards "heIIyy", both with the Assassin's class and portrait. Each
    /// window keeps its own character now, also after the update with the book of then (only
    /// "heIIyy", never marked as read exactly).
    #[test]
    fn look_alike_names_in_two_windows_stay_two_characters() {
        let mut book = NameBook::default();
        let (mut assassin, mut rogue) = (Client::new(1), Client::new(2));
        for t in [0.0, 2.0, 4.0, 6.0, 9.0, 11.0, 13.0] {
            assassin.header_read(Some(62), "helIyy", true, &mut book, t);
            rogue.header_read(Some(59), "heIIyy", true, &mut book, t);
        }
        assert_eq!((assassin.name.as_deref(), rogue.name.as_deref()), (Some("helIyy"), Some("heIIyy")));
        assert_eq!(book.names, ["heIIyy", "helIyy"]);

        let mut book = NameBook::with_names(&["heIIyy"]);
        let (mut assassin, mut rogue) = (Client::new(1), Client::new(2));
        assassin.header_read(Some(63), "helIyy", true, &mut book, 0.0);
        rogue.header_read(Some(59), "heIIyy", true, &mut book, 0.0);
        assert_eq!(assassin.name.as_deref(), Some("heIIyy"), "before the Rogue's name was read exactly");
        let mut took = None;
        for t in [2.0, 4.0, 6.0, 8.0, 10.0, 12.0] {
            if assassin.header_read(Some(63), "helIyy", true, &mut book, t) == (NameStep::Took { switched: true }) {
                took = Some(t);
            }
            rogue.header_read(Some(59), "heIIyy", true, &mut book, t);
        }
        assert_eq!(took, Some(12.0), "three reads over ten seconds, as any new name");
        assert_eq!((assassin.name.as_deref(), rogue.name.as_deref()), (Some("helIyy"), Some("heIIyy")));
        assert_eq!(book.exact, ["heIIyy", "helIyy"]);
    }

    /// The user's -Sandra- and ThisIsAFK! (2026-10-16 23:17 to 23:59): the hotkey bar over the
    /// level row of the Basic Information window, the name read exactly every half minute but no
    /// level, and the card stayed at "Name wird erkannt…". A confirmed name read exactly is the
    /// character without its level too; the level comes once readings of it agree, and a read
    /// without one leaves it as it is.
    #[test]
    fn an_exact_name_counts_without_its_level() {
        let mut book = book();
        let mut c = Client::new(1);
        assert_eq!(c.header_read(None, "-Bianca-", true, &mut book, 0.0), NameStep::Took { switched: false });
        assert_eq!((c.name.as_deref(), c.level), (Some("-Bianca-"), None));
        for t in [2.0, 4.0] {
            c.header_read(Some(68), "-Bianca-", true, &mut book, t);
        }
        assert_eq!(c.level, None, "two readings of the level");
        c.header_read(Some(68), "-Bianca-", true, &mut book, 6.0);
        assert_eq!(c.level, Some(68));
        assert!(c.level_confirmed());
        c.header_read(None, "-Bianca-", true, &mut book, 8.0);
        assert_eq!((c.name.as_deref(), c.level), (Some("-Bianca-"), Some(68)));
        // A new name without its level is confirmed like any other, over ten seconds.
        let mut d = Client::new(2);
        for t in [0.0, 5.0, 11.0] {
            d.header_read(None, "Hödr", true, &mut book, t);
        }
        assert_eq!((d.name.as_deref(), d.level), (Some("Hödr"), None));
    }

    #[test]
    fn a_single_misread_never_creates_a_name() {
        // Nothing confirmed yet (a new data folder): a slip read once is nothing ...
        let mut book = NameBook::default();
        let mut c = Client::new(1);
        read(&mut c, &mut book, 40, "Yandito", 0.0);
        assert_eq!(c.name, None);
        // ... and so is a name read three times within a moment.
        for t in [2.0, 4.0, 6.0] {
            read(&mut c, &mut book, 40, "Bandito", t);
        }
        assert_eq!(c.name, None);
        assert!(book.names.is_empty());
        // Three identical reads over ten seconds make it a name; another read in between starts
        // the count over.
        read(&mut c, &mut book, 40, "Bandita", 8.0);
        for t in [10.0, 14.0, 19.0] {
            read(&mut c, &mut book, 40, "Bandito", t);
        }
        assert_eq!(c.name, None);
        read(&mut c, &mut book, 40, "Bandito", 20.0);
        assert_eq!(c.name.as_deref(), Some("Bandito"));
        assert_eq!(book.names, ["Bandito"]);
        // From now on its slips are that character, however often they come.
        for (k, slip) in ["Yandito", "&andito", "0'andito", "Bandita"].iter().cycle().take(40).enumerate() {
            assert!(!read(&mut c, &mut book, 40, slip, 30.0 + k as f64 * 6.0), "{slip}");
        }
        assert_eq!((c.name.as_deref(), book.names.len()), (Some("Bandito"), 1));
        // Reads that cannot be names never count, however long they hold.
        let mut d = Client::new(2);
        for k in 0..30 {
            for slip in ["•sel_Hexe", "Goldpiggiës", "I-å%ot-Everything"] {
                read(&mut d, &mut book, 66, slip, k as f64 * 2.0);
            }
        }
        assert_eq!(d.name, None);
        assert_eq!(book.names, ["Bandito"]);
        // A confirmed character is taken at once on a client without one.
        let mut known = self::book();
        let mut e = Client::new(3);
        read(&mut e, &mut known, 66, "Goldpiggies", 0.0);
        assert_eq!(e.name.as_deref(), Some("Goldpiggies"));
    }

    #[test]
    fn a_misread_held_for_minutes_stays_the_character() {
        // What happened on the user's PC: one client's header read "I-Loot-Ever thin" (and
        // later "I-Loot-Every&hiQÖ") for over ten minutes. Earlier versions switched the client to
        // that "character" after three reads and counted its kills there.
        let mut book = book();
        let mut c = Client::new(1);
        read(&mut c, &mut book, 53, "I-Loot-Everything", 0.0);
        c.kill_total = 5894;
        for k in 1..=120 {
            let slip = if k < 60 { "I-Loot-Ever thin" } else { "I-Loot-Every&hiQÖ" };
            assert!(!read(&mut c, &mut book, 53, slip, k as f64 * 6.0), "{slip}");
            assert!(c.switch.is_none(), "{slip} is no other name");
        }
        assert_eq!((c.name.as_deref(), c.kill_total), (Some("I-Loot-Everything"), 5894));
        assert_eq!(book.names.len(), 11, "no name was added");
    }

    #[test]
    fn relog_is_no_death() {
        let respawn = Incident::Respawn { map: "qrQet".into(), from: "Prontera Field".into() };
        let mut c = Client::new(1);
        c.map = Some("Prontera Field".into());
        c.map_at = 90.0;
        c.autohunt = Some(AutoHunt::Off);
        c.hud_at = 90.0;
        // Nothing read since the report: wait.
        assert_eq!(death_undone(&respawn, &c, 100.0), None);
        // Logged out and in again: back on the same map.
        c.map_at = 130.0;
        assert_eq!(death_undone(&respawn, &c, 100.0), Some(true));
        // Respawned in a town: a death.
        c.map = Some("Prontera".into());
        assert_eq!(death_undone(&respawn, &c, 100.0), Some(false));
        // Hunting again: no death, wherever it is.
        c.autohunt = Some(AutoHunt::On);
        c.hud_at = 125.0;
        assert_eq!(death_undone(&respawn, &c, 100.0), Some(true));
        // Out of the game since: only what it showed after coming back counts.
        c.back_at = 128.0;
        assert_eq!(death_undone(&respawn, &c, 100.0), Some(false), "icon read before the relog");
        c.map_at = 127.0;
        assert_eq!(death_undone(&respawn, &c, 100.0), None, "map read before the relog");
        // Other incidents are not checked here.
        assert_eq!(death_undone(&Incident::Disconnected, &c, 100.0), Some(false));
    }

    #[test]
    fn hp_zero_is_never_undone() {
        // I-Farm-Everything, 16.10.2026 in Nordfeld Cave 2F: HP 0, the autohunt icon still on
        // while it lay there, resurrected on the spot. The death was held 45 s and dropped as
        // "hunting again" or "alive on its map"; only "Autohunt gestoppt" went out. HP 0 is no
        // longer held at all, and nothing the client shows afterwards takes it back.
        let mut c = Client::new(1);
        c.map = Some("Nordfeld Cave 2F".into());
        c.map_at = 130.0;
        c.autohunt = Some(AutoHunt::On);
        c.hud_at = 125.0;
        c.hp = Some(Vital { cur: 340, max: 3393 });
        assert_eq!(death_undone(&Incident::HpZero, &c, 100.0), Some(false));
        c.back_at = 120.0;
        assert_eq!(death_undone(&Incident::HpZero, &c, 100.0), Some(false));
    }

    #[test]
    fn first_portrait_is_taken_after_one_look() {
        // No picture yet: one sighting is enough once the name was read again since.
        assert_eq!(portrait_take((7, 100.0, 1), None, 99.0, false, 101.0), None, "name not confirmed yet");
        assert_eq!(portrait_take((7, 100.0, 1), None, 104.0, false, 110.0), Some(true));
        // Another character was logged in on the client meanwhile: never taken.
        assert_eq!(portrait_take((7, 100.0, 1), None, 104.0, true, 110.0), None);
        // The stored picture again: nothing to do.
        assert_eq!(portrait_take((7, 100.0, 5), Some(7), 104.0, false, 130.0), Some(false));
        // Replacing a picture needs it to stay the same for a while.
        assert_eq!(portrait_take((8, 100.0, 1), Some(7), 104.0, false, 110.0), None);
        assert_eq!(portrait_take((8, 100.0, 3), Some(7), 104.0, false, 110.0), None);
        assert_eq!(portrait_take((8, 100.0, 3), Some(7), 104.0, false, 121.0), Some(true));
    }

    #[test]
    fn misread_levels_do_not_stick() {
        let mut book = book();
        let mut c = Client::new(1);
        let mut t = 0.0;
        let mut seen = |c: &mut Client, level: u32, name: &str| {
            t += 6.0;
            read(c, &mut book, level, name, t);
        };
        seen(&mut c, 66, "Lisel_Hexe");
        for l in [66, 69, 66, 66, 68, 66] {
            seen(&mut c, l, "Lisel_Hexe");
        }
        assert_eq!(c.level, Some(66), "einzelne Fehllesungen (69, 68) zählen nicht");
        // A level-up shows after three agreeing readings.
        seen(&mut c, 67, "Lisel_Hexe");
        seen(&mut c, 67, "lisel Hexe");
        assert_eq!(c.level, Some(66));
        seen(&mut c, 67, "Lisel_Hexe");
        assert_eq!(c.level, Some(67));
        // A wrong first reading is corrected.
        let mut d = Client::new(2);
        seen(&mut d, 69, "Goldpiggies");
        for _ in 0..3 {
            seen(&mut d, 66, "Goldpiggies");
        }
        assert_eq!(d.level, Some(66));
    }

    /// After a level-up the line of a character at full HP and SP changes once and then stands
    /// still (one install's characters on 22./23.10.2026: up to 2 h 20 one level too low, since
    /// unchanged pixels were no reading). Now they are one more reading of the level they showed,
    /// and the new level shows after a few; pixels read for another name count for nothing.
    #[test]
    fn an_unchanged_line_is_one_more_reading_of_its_level() {
        let mut book = book();
        let mut c = Client::new(1);
        let mut t = 0.0;
        for _ in 0..7 {
            t += 6.0;
            read(&mut c, &mut book, 56, "Lisel_Hexe", t);
        }
        c.header_fp = Some(1);
        assert_eq!(c.level, Some(56));
        // The level-up: "Lv.57" read once, then the same pixels on every look.
        t += 6.0;
        read(&mut c, &mut book, 57, "Lisel_Hexe", t);
        c.header_fp = Some(2);
        assert_eq!(c.level, Some(56));
        let mut looks = 0;
        while c.level != Some(57) {
            t += 6.0;
            assert!(c.header_unchanged(2, t));
            looks += 1;
            assert!(looks <= 3, "Lv 57 nach {looks} unveränderten Bildern noch nicht");
        }
        assert!(!c.header_unchanged(3, t), "andere Pixel: neu lesen");
        // A line without its level row is no reading of any level.
        read(&mut c, &mut book, 57, "Lisel_Hexe", t);
        c.header_read(None, "Lisel_Hexe", false, &mut book, t);
        let before = c.level_reads.clone();
        assert!(c.header_unchanged(2, t + 6.0));
        assert_eq!(c.level_reads, before);
        // Another name on the line: read until it held, its pixels never stand for this one.
        read(&mut c, &mut book, 66, "Goldpiggies", t + 12.0);
        assert!(!c.header_unchanged(2, t + 18.0));
        assert_eq!(c.level, Some(57));
    }

    #[test]
    fn map_names_read_differently_are_one_map() {
        assert!(same_map("Northern Cave Lu", "Northern Cave Lut"));
        assert!(same_map("Nordfeld Cave 2F", "Nordfeld Cave 2F"));
        assert!(!same_map("Nordfeld Cave 2F", "Nordfeld Cave 1F"), "andere Etage");
        assert!(same_map("Undersea Cave 1F", "Undersea Cave 1E"));
        assert!(!same_map("Nordfeld Cave 2F", "Northern Cave Lu"));
        assert!(!same_map("Undersea Cave 1F", "Nordfeld Cave 2F"));
        let known = vec!["Northern Cave Lu".to_string()];
        assert_eq!(canonical_map("Northern Cave Lut".into(), &known), "Northern Cave Lu");
        assert_eq!(canonical_map("Undersea Cave 1F".into(), &known), "Undersea Cave 1F");
        // The basement is no slip of the floor above: Clock Tower B1F, named right by its
        // minimap, became the known Clock Tower 1F up to 1.3.322 (HolyMorningStar, 29.11.2026).
        let known = vec!["Clock Tower 1F".to_string()];
        assert_eq!(canonical_map("Clock Tower B1F".into(), &known), "Clock Tower B1F");
        // Fields of one name: each its own map, the bare name none of them.
        assert!(same_map("Prontera Field (prt_fild08)", "Prontera Field (prt_fild08)"));
        assert!(!same_map("Prontera Field (prt_fild08)", "Prontera Field (prt_fild07)"));
        assert!(!same_map("Prontera Field (prt_fild08)", "Prontera Field"));
        let known = vec!["Prontera Field".to_string(), "Prontera Field (prt_fild07)".to_string()];
        assert_eq!(canonical_map("Prontera Field (prt_fild08)".into(), &known), "Prontera Field (prt_fild08)");
    }

    /// The field of "Prontera Field" from the minimap: taken when the minimap shows it twice in
    /// a row, kept while the minimap is covered, the bare name only after `FIELD_WAIT` silent
    /// scans, forgotten on a read of another map.
    #[test]
    fn fields_of_one_name_by_the_minimap() {
        use grindwatch::maptex::Field;
        let pf = || Some("Prontera Field".to_string());
        let field = |code: &str| Some(format!("Prontera Field ({code})"));
        let is = |code: &str| {
            let code = code.to_string();
            move |_: &str| Field::Is(code)
        };
        let mut c = Client::new(1);
        // Shown once: the box waits whether the minimap stays (after a warp it may show the map left).
        assert_eq!(which_field(&mut c, pf(), is("prt_fild08")), (None, true));
        assert_eq!(which_field(&mut c, pf(), is("prt_fild08")), (field("prt_fild08"), false));
        // Covered: the field seen on this visit.
        assert_eq!(which_field(&mut c, pf(), |_| Field::Open), (field("prt_fild08"), false));
        c.map = field("prt_fild08");
        // The box unchanged: nothing new, unless the minimap shows another field twice.
        assert_eq!(which_field(&mut c, None, is("prt_fild08")), (None, false));
        assert_eq!(which_field(&mut c, None, is("prt_fild07")), (None, false));
        assert_eq!(which_field(&mut c, None, is("prt_fild07")), (field("prt_fild07"), false));
        c.map = field("prt_fild07");
        // Another field once is no change.
        assert_eq!(which_field(&mut c, pf(), is("prt_fild02")), (None, true));
        assert_eq!(which_field(&mut c, pf(), is("prt_fild07")), (field("prt_fild07"), false));
        // A name of one map goes as it is, and the field is forgotten.
        assert_eq!(which_field(&mut c, Some("Prontera".into()), |_| Field::One), (Some("Prontera".into()), false));
        assert_eq!(c.field, None);
        // Back on a field with the minimap silent: the box waits, then the bare name counts.
        c.map = Some("Prontera".into());
        for _ in 0..FIELD_WAIT - 1 {
            assert_eq!(which_field(&mut c, pf(), |_| Field::Open), (None, true));
        }
        assert_eq!(which_field(&mut c, pf(), |_| Field::Open), (pf(), false));
        c.map = pf();
        // The minimap tells it later: the confirmed map gets its field without a new box read.
        assert_eq!(which_field(&mut c, None, is("prt_fild03")), (None, false));
        assert_eq!(which_field(&mut c, None, is("prt_fild03")), (field("prt_fild03"), false));
        // A name read with its field already (a minimap learnt so) stays as it is.
        assert_eq!(which_field(&mut c, Some("Sograt Desert (moc_fild13)".into()), |_| unreachable!()), (Some("Sograt Desert (moc_fild13)".into()), false));
    }

    #[test]
    fn zeny_rate_starts_over_on_another_map() {
        let mut st = Stats::new(66);
        st.chat_since = Some(0.0);
        let book = PriceBook::default();
        st.loot.insert("Fly Wing".into(), (10, 1250));
        for k in 0..10 {
            st.loot_times.push_back((10.0 + k as f64 * 20.0, "Fly Wing".into(), 1, 125));
        }
        st.loot_zeny = 1250;
        let r = st.zeny_rate(300.0, &book).unwrap();
        assert!((r - 1250.0 / 300.0 * 3600.0).abs() < 1e-6);
        st.reset_loot(300.0);
        assert_eq!(st.loot_zeny, 0);
        assert_eq!(st.zeny_rate(330.0, &book), None, "zu kurz auf der neuen Map");
        st.loot.insert("Jellopy".into(), (4, 12));
        st.loot_times.push_back((350.0, "Jellopy".into(), 4, 12));
        let r = st.zeny_rate(420.0, &book).unwrap();
        assert!((r - 12.0 / 120.0 * 3600.0).abs() < 1e-6, "{}", r);
        // An own price counts instead of the NPC price.
        let mut own = PriceBook::default();
        own.custom.insert("Jellopy".into(), 100);
        let r = st.zeny_rate(420.0, &own).unwrap();
        assert!((r - 400.0 / 120.0 * 3600.0).abs() < 1e-6, "{}", r);
        assert_eq!(st.loot_value(&own), 400);
    }

    #[test]
    fn bar_length_ignores_covered_and_stray_reads() {
        let lens = |v: &[(u32, u32)]| typical_bar_len(&v.iter().copied().collect::<HashMap<u32, u32>>());
        assert_eq!(lens(&[(421, 40), (282, 30), (424, 2), (428, 1), (422, 5)]), Some(421));
        // The chat window's edge imitates a frame column at 282 px on nearly every tick, the
        // true frame at 421 px shows only while nothing covers the Job bar's end: three readings
        // of it are enough. (Taken for 282, every bar gain would be scaled by 421/282 and a Base
        // fill running under the chat window would read as full instead of unknown.)
        assert_eq!(lens(&[(282, 50), (421, 3)]), Some(421));
        // One or two readings of anything are not a frame.
        assert_eq!(lens(&[(282, 50), (421, 2)]), Some(282));
        assert_eq!(lens(&[(421, 2)]), None);
        // Strays after the frame accumulated over hours stay strays: within a few pixels of the
        // longest, the length read most often is the frame.
        assert_eq!(lens(&[(421, 40), (424, 5), (428, 3), (282, 500)]), Some(421));
        assert_eq!(lens(&[(421, 2), (422, 1), (282, 500)]), Some(421));
    }

    #[test]
    fn job_rate_of_a_bar_only_character_is_measured_in_real_time() {
        use grindwatch::session::State;
        // Lv 66 with a battle log that shows no EXP: the Base bar gains a pixel every 8 minutes,
        // the Job bar one every 13, the idle pause is 5 minutes. Between two pixels the session
        // pauses as idle (the pixels are all it sees), so its active seconds are a fraction of
        // the three hours hunted.
        let (table, ptable) = (grindwatch::exptable::default_base_table(), pct_table());
        let parser = ExpParser::new(&grindwatch::parser::ParserConfig::default()).unwrap();
        let mut st = Stats::new(66);
        let mut level = 66u32;
        let (base_s, job_s) = (480.0, 780.0);
        let (mut t, mut paused) = (0.0, 0);
        while t <= 3.0 * 3600.0 {
            let (base_px, job_px) = (100 + (t / base_s) as u32, 50 + (t / job_s) as u32);
            st.job_bar(t, job_px as f64 / 421.0, job_px, 421, &ptable);
            st.rt.tick_chat(t, None, Some((base_px as f64 / 421.0, 421)), &parser, &table, 300.0, &mut level, &HuntConfig::default());
            paused += (st.rt.session.state == State::AutoPaused) as u32;
            t += 5.0;
        }
        let s = &st.rt.session;
        assert!(paused > 0 && s.active_secs < 0.5 * t, "{} s aktiv von {t}, {paused} Ticks pausiert", s.active_secs);
        // Every Job pixel was credited, also the ones read while the session was paused.
        let px = (t / job_s) as u32;
        assert!((st.job.gained - px as f64 * 100.0 / 421.0).abs() < 1e-6, "{} statt {px} px", st.job.gained);
        // One pixel of 421 in 13 minutes: 100 / 421 * 60 / 13 = 1,10 % per hour.
        let want = 100.0 / 421.0 * 3600.0 / job_s;
        let r = job_rate(&st, &ptable, false, true, t).expect("Rate aus den Pixelschritten");
        assert!((r - want).abs() / want < 0.12, "{r} statt {want}");
        // Over the session's active seconds the same gain reads several times too high.
        let over_active = st.job.gained / s.active_secs * 3600.0;
        assert!(over_active > 2.0 * want, "{over_active} zu {want}");
        // With EXP lines the session's pauses are real, and the rate is the total over its time.
        assert_eq!(job_rate(&st, &ptable, true, true, t), Some(over_active));
    }

    #[test]
    fn job_level_up_is_the_bar_left_over_job_per_hour() {
        // 266 of 421 px at +12,4 % per hour: 155 px left, 36,8 % of the level, 2,97 hours.
        let (t, lo, hi) = job_eta(266, 421, 12.4).expect("Zeit");
        assert!((t - 155.0 / 421.0 / 0.124 * 3600.0).abs() < 1e-6, "{t}");
        // The fill is known to a pixel: one pixel of 421 is 69 seconds at this pace, either way.
        let px = 1.0 / 421.0 / 0.124 * 3600.0;
        assert!((t - lo - px).abs() < 1e-6 && (hi - t - px).abs() < 1e-6, "{lo} {t} {hi}");
        // On the last pixel the level may come any moment.
        assert_eq!(job_eta(420, 421, 12.4).map(|e| e.1), Some(0.0));
        // A bar that does not move, or a full one (the highest job level, no Job EXP): no time.
        assert_eq!(job_eta(266, 421, 0.0), None);
        assert_eq!(job_eta(266, 421, f64::INFINITY), None);
        assert_eq!(job_eta(421, 421, 12.4), None);
    }

    /// A battle log that delivers a line of 1000 base EXP every 30 seconds (120 000 per hour),
    /// one engine tick every 10 seconds, the idle pause at 5 minutes.
    fn hunt(st: &mut Stats, t: &mut f64, until: f64, lines: bool, estimated: bool) {
        use grindwatch::parser::ExpGain;
        while *t < until {
            *t += 10.0;
            st.rt.session.tick(*t, 300.0);
            if lines && (*t as u64) % 30 == 0 {
                let g = ExpGain { base: 1000, job: 100 };
                if estimated {
                    st.rt.session.add_estimated(*t, g);
                } else {
                    st.rt.session.add(*t, g);
                }
                st.gains.push_back((*t, 1000));
                while st.gains.front().map_or(false, |g| g.0 < *t - RATE_WINDOW - 60.0) {
                    st.gains.pop_front();
                }
            }
        }
    }

    #[test]
    fn level_up_forecast_rests_on_the_last_hour_hunted() {
        use grindwatch::session::State;
        let want = 120_000.0;
        let close = |r: f64, to: f64| (r - to).abs() / to < 0.04;
        let mut st = Stats::new(66);
        st.chat_since = Some(0.0);
        st.rt.session.start(0.0);
        let mut t = 0.0;
        // Ten minutes in: EXP/h is there, the forecast rests on it (not a quarter hour of lines).
        hunt(&mut st, &mut t, 600.0, true, false);
        assert!(close(st.chat_rate(t).unwrap(), want), "{:?}", st.chat_rate(t));
        assert_eq!(st.hour_rate(), None, "noch keine Viertelstunde Jagdzeit");
        // Half an hour in: the forecast rests on all of it, not on the last 15 minutes.
        hunt(&mut st, &mut t, 1800.0, true, false);
        let (r, span) = st.hour_rate().unwrap();
        assert!(close(r, want) && (span - 1770.0).abs() < 1.0, "{r} {span}");
        // Two hours in: both agree, the forecast over the last hour.
        hunt(&mut st, &mut t, 7200.0, true, false);
        assert!(close(st.chat_rate(t).unwrap(), want));
        assert!(close(st.hour_rate().unwrap().0, want), "{:?}", st.hour_rate());
        assert_eq!(st.hour_rate().unwrap().1, FORECAST_WINDOW);
        // The party stands still for 4 minutes (under the idle pause, so the time counts):
        // EXP/h drops by a quarter, the forecast's rate by a few percent.
        hunt(&mut st, &mut t, 7440.0, false, false);
        assert_eq!(st.rt.session.state, State::Running);
        let (short, long) = (st.chat_rate(t).unwrap(), st.hour_rate().unwrap().0);
        assert!(short < 0.8 * want, "{short}");
        assert!(long > 0.9 * want && long < 0.96 * want, "{long}");
        // Hunting again, then a 10-minute storage run: the session pauses as idle, EXP/h falls
        // below half, the forecast's rate stays where it was (the run is not hunting time).
        hunt(&mut st, &mut t, 9000.0, true, false);
        let before = st.hour_rate().unwrap();
        hunt(&mut st, &mut t, 9600.0, false, false);
        assert_eq!(st.rt.session.state, State::AutoPaused);
        assert!(st.chat_rate(t).unwrap() < 0.5 * want, "{:?}", st.chat_rate(t));
        assert_eq!(st.hour_rate(), Some(before));
        // Lines the window could only show as repeats (estimated) count like read ones, so a
        // small battle log in a party keeps its forecast.
        hunt(&mut st, &mut t, 13_200.0, true, true);
        assert!(st.rt.session.est_lines >= 118, "{}", st.rt.session.est_lines);
        assert!(close(st.hour_rate().unwrap().0, want), "{:?}", st.hour_rate());
        // Sized by the bar like EXP/h when the battle log misses lines.
        let plain = st.hour_rate().unwrap().0;
        st.factor = 1.5;
        assert!((st.hour_rate().unwrap().0 - 1.5 * plain).abs() < 1e-6);
        // A new measurement starts over.
        st.restart();
        assert_eq!(st.hour_rate(), None);
    }

    #[test]
    fn five_minute_rate_follows_the_pace_sooner() {
        let want = 120_000.0;
        let mut st = Stats::new(66);
        st.chat_since = Some(0.0);
        st.rt.session.start(0.0);
        let mut t = 0.0;
        // Before 90 seconds of battle log nothing, then the time since the start (like EXP/h).
        hunt(&mut st, &mut t, 60.0, true, false);
        assert_eq!(st.short_rate(t), None);
        hunt(&mut st, &mut t, 240.0, true, false);
        assert_eq!(st.short_rate(t), st.chat_rate(t));
        // Half an hour of hunting: both about the same (11 lines of 1000 in the last 300 s).
        hunt(&mut st, &mut t, 1800.0, true, false);
        assert_eq!(st.short_rate(t), Some(11_000.0 / 300.0 * 3600.0));
        // Standing still for 4 minutes: the 5 minutes keep a fifth, the 15 still three quarters.
        hunt(&mut st, &mut t, 2040.0, false, false);
        let (short, long) = (st.short_rate(t).unwrap(), st.chat_rate(t).unwrap());
        assert!(short < 0.35 * want && long > 0.7 * want, "{short} {long}");
        // Five minutes of hunting again: the 5 minutes are back at the pace, the 15 still low.
        hunt(&mut st, &mut t, 2340.0, true, false);
        let (short, long) = (st.short_rate(t).unwrap(), st.chat_rate(t).unwrap());
        assert!((short - want).abs() < 1.0, "{short}");
        assert!(long < 0.8 * want, "{long}");
    }

    #[test]
    fn characters_sharing_exp_add_the_lines_a_partner_read() {
        // Three of the user's characters in one party without EXP bonus, Nordfeld Cave 2F on
        // 17.10.2026 at 02:57, four minutes of `killprobe_exp.csv`: every base EXP line each
        // battle log read (seconds, base EXP). The game gave all three the same lines; each
        // battle log missed some of them (a burst scrolled by, a repeat), so their sums differed
        // by 7 %.
        // A: 97 lines, 618517
        const A: &str = "2.2:850 3.0:2601 70.0:3066 70.0:7276 70.1:12523 75.2:415 79.7:12523 86.1:337 86.1:12523 89.9:12523 91.0:3597 94.6:9157 95.2:12523 96.8:9475 97.5:7707 99.0:6975 102.6:724 103.5:1746 107.2:12523 108.1:994 112.4:12523 112.5:10701 116.9:3384 116.9:5160 117.9:12801 119.2:7984 120.7:6526 123.7:1608 123.7:9105 124.5:51 126.8:4039 131.3:8364 135.7:12801 138.0:9811 140.2:3318 144.7:4954 144.8:3439 144.8:1272 147.8:46 150.0:1188 150.0:3027 150.1:46 154.1:12075 154.5:6907 156.7:2692 157.5:1459 161.5:11185 161.5:13011 162.0:4348 164.9:2181 165.0:13041 165.7:4312 168.0:811 168.7:5353 171.0:7099 171.0:5197 171.1:5998 171.7:12523 177.6:184 177.6:6682 178.4:3852 179.2:5830 182.1:6189 182.1:1897 182.2:12523 189.6:6900 189.7:291 191.2:388 192.7:8895 194.1:3451 194.8:8520 197.0:955 197.9:4285 199.4:7111 200.9:1099 204.6:13011 205.5:5886 206.2:13011 209.9:5128 209.9:5140 211.4:7093 212.1:8578 217.4:12801 217.4:8026 217.4:42 218.9:7242 220.4:762 221.1:11067 228.0:3471 228.0:6450 232.6:12405 235.4:7534 236.2:13767 237.8:7918 242.1:12801 242.9:8671 244.5:8263";
        // B: 91 lines, 585891
        const B: &str = "69.3:3066 69.3:12523 69.9:7276 75.3:415 79.7:12523 85.9:337 85.9:12523 90.1:12523 95.3:9157 95.3:12523 95.6:3597 98.3:6975 98.3:7707 98.3:9475 102.7:724 103.5:1746 107.2:12523 108.0:994 110.3:10701 111.7:12523 117.0:3384 117.0:5160 117.8:12801 119.2:7984 120.7:6526 123.8:1608 123.8:9105 125.2:51 126.0:4039 132.1:8364 135.8:12801 138.7:9811 140.2:3318 145.5:1272 145.5:3439 145.5:4954 147.7:46 149.9:1188 150.0:3027 150.0:46 154.4:12075 154.8:6907 155.2:2692 157.5:1459 161.5:11185 161.5:13011 161.9:4348 164.3:2181 165.0:13041 165.8:4312 167.1:811 168.6:5353 170.9:5197 171.1:7099 171.1:5998 171.8:12523 176.9:6682 176.9:8391 176.9:184 178.3:3852 179.8:5830 182.1:6189 182.2:1897 186.7:4101 188.1:291 189.7:6900 191.2:388 192.6:8895 193.4:3451 194.9:8520 204.6:13011 204.7:7111 208.4:5128 208.4:5140 208.4:12577 211.4:7093 212.9:8578 213.6:4816 214.4:42 216.0:12801 217.4:8026 218.9:7242 220.4:762 221.1:11067 228.0:3471 228.0:6450 232.4:12405 239.3:7918 242.3:12801 242.8:8671 243.8:8263";
        // C: 99 lines, 633126
        const C: &str = "2.9:850 2.9:2601 72.2:3066 72.2:7276 75.3:415 79.8:12523 86.9:12523 88.7:337 88.7:12523 94.1:3597 94.1:9157 95.5:12523 95.9:9475 96.7:7707 99.1:6975 102.7:724 103.5:1746 107.2:12523 108.7:994 112.5:10701 112.5:12523 116.9:3384 116.9:5160 117.8:12801 119.3:7984 120.8:6526 124.5:51 124.5:1608 124.6:9105 126.1:4039 131.3:8364 135.8:12801 138.7:9811 140.2:3318 144.0:4954 144.0:3439 144.0:9870 144.8:1272 147.8:46 152.2:1188 152.2:3027 152.9:12075 154.9:6907 155.2:2692 156.7:1459 161.4:11185 161.4:13011 162.0:4348 164.3:2181 164.9:13041 165.7:4312 167.3:811 168.8:5353 171.0:5998 171.0:7099 171.1:5197 171.9:12523 176.9:6682 176.9:184 177.0:8391 177.6:3852 179.1:5830 180.7:12523 182.2:6189 183.0:1897 186.7:4101 188.2:291 189.6:6900 191.1:388 192.6:8895 193.5:3451 194.9:8520 197.1:955 197.8:4285 199.3:7111 200.3:1099 204.6:13011 205.5:5886 206.2:13011 209.9:5128 209.9:5140 211.4:7093 212.1:8578 215.9:4816 215.9:12801 216.0:42 217.4:8026 218.8:7242 219.5:762 221.9:11067 227.9:3471 227.9:6450 232.4:12405 235.4:7534 236.2:13767 237.7:7918 242.4:12801 242.9:8671 243.7:8263";
        // From 69 s on all three were recorded (the recording started there; two lines before
        // it were on screen since the tracker's start and finished reading only then, in two of
        // the windows).
        let parse = |s: &str| -> Vec<(f64, u64)> { s.split(' ').map(|m| m.split_once(':').map(|(t, v)| (t.parse().unwrap(), v.parse().unwrap())).unwrap()).filter(|m: &(f64, u64)| m.0 >= 69.0).collect() };
        let names = ["-Sandra-", "Holycashcow", "OnlyAutoHunt"];
        let mut cs: Vec<Client> = [A, B, C]
            .iter()
            .zip(names)
            .enumerate()
            .map(|(i, (l, n))| {
                let mut c = Client::new(i as isize + 1);
                c.name = Some(n.to_string());
                c.exp_log = parse(l).into();
                c
            })
            .collect();
        let read: Vec<u64> = cs.iter().map(|c| c.exp_log.iter().map(|m| m.1).sum()).collect();
        let now = cs.iter().filter_map(|c| c.exp_log.back()).map(|m| m.0).fold(0.0, f64::max) + killshare::MISSED_AFTER + 1.0;
        let all: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let others = |i: usize| -> Vec<String> { all.iter().filter(|n| *n != names[i]).cloned().collect() };
        let partners: Vec<Vec<String>> = (0..3).map(others).collect();
        let refs: Vec<&Client> = cs.iter().collect();
        let taken = partner_lines(&refs, &partners.iter().map(Some).collect::<Vec<_>>(), &[true; 3], now);
        let with: Vec<u64> = (0..3).map(|i| read[i] + taken[i].iter().map(|m| m.1).sum::<u64>()).collect();
        eprintln!("gelesen {read:?}, mit den Zeilen der Partner {with:?}, übernommen {:?}", taken.iter().map(Vec::len).collect::<Vec<_>>());
        // Every one gets lines from the others, and the three sums come within 2 % of each
        // other (left: the same line read with another digit on one side, in a burst).
        assert!((0..3).all(|i| !taken[i].is_empty()), "{taken:?}");
        let (lo, hi) = (*with.iter().min().unwrap() as f64, *with.iter().max().unwrap() as f64);
        let (rlo, rhi) = (*read.iter().min().unwrap() as f64, *read.iter().max().unwrap() as f64);
        assert!(hi / lo < 1.02 && rhi / rlo > 1.05, "{read:?} {with:?}");
        // Taken over, they are its lines: the next look takes nothing again.
        for (c, t) in cs.iter_mut().zip(&taken) {
            c.note_extra(now, &t.iter().map(|m| (m.0, m.1)).collect::<Vec<_>>());
        }
        let refs: Vec<&Client> = cs.iter().collect();
        let again = partner_lines(&refs, &partners.iter().map(Some).collect::<Vec<_>>(), &[true; 3], now + 5.0);
        assert!(again.iter().all(Vec::is_empty), "{again:?}");
        // A partner with an EXP bonus (Khabib_Normagomedov: +6.67 %, C's lines times 1.0667) gets
        // other values for the same kills. Until 1.3.303 nothing was taken from him or for him:
        // the lines his battle log missed stayed missing, and of a party the character with the
        // most EXP showed the least EXP/h. Now the lines pair up at the factor and come in at the
        // value the character got: his sum stays his partner's times his bonus.
        let mut bonus = Client::new(9);
        bonus.name = Some("Khabib_Normagomedov".into());
        bonus.exp_log = parse(C).iter().map(|m| (m.0 + 0.3, (m.1 as f64 * 1.0667) as u64)).collect();
        let mut fresh = Client::new(1);
        fresh.name = Some(names[0].into());
        fresh.exp_log = parse(A).into();
        let k = vec!["Khabib_Normagomedov".to_string()];
        let s = vec![names[0].to_string()];
        let got = partner_lines(&[&fresh, &bonus], &[Some(&k), Some(&s)], &[true; 2], now);
        let sum = |c: &Client, t: &Vec<(f64, u64, String)>| c.exp_log.iter().map(|m| m.1).sum::<u64>() + t.iter().map(|m| m.1).sum::<u64>();
        let (a, b) = (sum(&fresh, &got[0]), sum(&bonus, &got[1]));
        let (ra, rb) = (fresh.exp_log.iter().map(|m| m.1).sum::<u64>(), bonus.exp_log.iter().map(|m| m.1).sum::<u64>());
        eprintln!("mit Bonus: gelesen {ra} / {rb} ({:.4}), mit den Zeilen des Partners {a} / {b} ({:.4}), übernommen {} / {}", rb as f64 / ra as f64, b as f64 / a as f64, got[0].len(), got[1].len());
        assert!(!got[0].is_empty() && !got[1].is_empty(), "{got:?}");
        // The bonus changes nothing but the values: the same lines are taken as from the same
        // partner without it, for him at his values, from him at the partner's.
        let mut plain = Client::new(9);
        plain.name = bonus.name.clone();
        plain.exp_log = parse(C).iter().map(|m| (m.0 + 0.3, m.1)).collect();
        let same = partner_lines(&[&fresh, &plain], &[Some(&k), Some(&s)], &[true; 2], now);
        for (side, f) in [(0, 1.0), (1, 1.0667)] {
            assert_eq!(got[side].len(), same[side].len(), "{got:?} {same:?}");
            assert!(got[side].iter().zip(&same[side]).all(|(g, p)| g.0 == p.0 && (g.1 as f64 - p.1 as f64 * f).abs() <= 2.0), "{got:?} {same:?}");
        }
        // His sum is his partner's times his bonus but for the lines only he read.
        let only_his: u64 = same[0].iter().map(|m| m.1).sum::<u64>() - got[0].iter().map(|m| m.1).sum::<u64>();
        assert_eq!(only_his, 0);
    }

    #[test]
    fn a_party_with_two_exp_bonuses_gets_every_line_at_each_ones_factor() {
        // The user's party on Clock Tower B4F on 21.11.2026 at 20:00, 141 s of `killprobe_exp.csv`
        // (cut where no character had a line near): five characters sharing EXP, 40 kills. The
        // three without bonus read the same 40 lines (952,428); Holycashcow has +4.35 % (19,448 where
        // they get 18,638) and read all 40 (993,824); Mafioso has +31.08 % (24,431), his battle log
        // shows a job line per kill too and scrolls twice as fast: he read 37 (1,175,179). Until
        // 1.3.303 only characters without bonus took each other's lines, so Mafioso, who gets the
        // most, kept 5.9 % less than he got, and in the four hours before this probe his lines
        // showed the least EXP of the five (100.7 M against 105-108 M).
        const KNECHTUS: &str = "4.9:18638 4.9:20748 6.9:18638 18.2:18638 20.7:18638 29.8:656 29.8:18638 32.0:18638 36.6:20748 38.7:18638 41.2:20748 43.1:18638 45.5:18638 45.5:18638 50.0:18638 59.1:18638 59.1:18638 70.9:18638 72.6:18638 77.3:10356 77.3:11428 81.6:20748 84.0:279560 84.6:18638 86.4:18638 93.2:18638 93.2:18638 97.7:20748 104.9:6128 104.9:15656 104.9:18638 108.0:346 108.0:19222 111.0:18638 116.5:18638 118.7:18638 120.0:20748 124.5:18638 126.9:18638 136.0:18638";
        const SANDRA: &str = "4.7:20748 7.0:18638 9.3:18638 18.2:18638 20.6:18638 30.0:656 30.0:18638 32.0:18638 38.8:18638 38.8:20748 40.9:20748 45.4:18638 45.4:18638 45.4:18638 49.2:18638 56.2:18638 56.9:18638 69.6:18638 72.0:18638 76.4:10356 76.4:11428 81.0:20748 83.3:18638 83.3:279560 85.7:18638 92.4:18638 94.8:18638 97.2:20748 106.7:6128 106.7:15656 106.7:18638 108.0:346 108.0:19222 111.1:18638 116.4:18638 118.4:18638 120.0:20748 123.8:18638 126.0:18638 137.6:18638";
        const KHABIB_N: &str = "4.6:18638 4.6:20748 7.1:18638 18.1:18638 20.6:18638 29.8:656 29.8:18638 32.0:18638 36.6:20748 38.6:18638 41.2:20748 43.2:18638 45.4:18638 45.4:18638 50.1:18638 56.8:18638 56.8:18638 70.9:18638 72.7:18638 77.3:10356 77.3:11428 79.6:20748 84.5:18638 84.5:279560 88.7:18638 93.2:18638 93.2:18638 97.7:20748 104.9:18638 107.1:6128 107.1:15656 109.4:346 109.4:19222 111.9:18638 116.3:18638 118.7:18638 120.8:20748 123.0:18638 125.2:18638 136.7:18638";
        const HOLYCASH: &str = "4.7:19448 4.7:21650 9.3:19448 18.2:19448 20.5:19448 29.9:684 29.9:19448 32.1:19448 36.4:21650 38.8:19448 43.3:19448 43.3:21650 45.4:19448 45.4:19448 52.5:19448 56.9:19448 56.9:19448 70.8:19448 72.8:19448 77.4:10806 77.4:11924 79.5:21650 84.5:19448 84.5:291714 86.2:19448 93.2:19448 93.2:19448 97.8:21650 104.7:6394 104.7:16336 104.7:19448 108.0:361 108.0:20057 110.3:19448 116.3:19448 118.6:19448 120.0:21650 124.5:19448 127.0:19448 135.9:19448";
        const MAFIOSO: &str = "3.9:27197 6.1:24431 8.5:24431 17.7:24431 22.0:24431 28.9:859 28.9:24431 31.4:24431 37.8:24431 37.8:27197 42.7:24431 42.7:27197 44.7:24431 47.0:24431 49.4:24431 56.2:24431 76.5:13574 76.5:14980 78.7:27197 83.3:24431 83.3:366466 85.6:24431 92.4:24431 95.2:24431 97.2:27197 106.4:8033 106.4:20522 106.4:24431 108.0:453 108.0:25197 110.2:24431 118.0:24431 118.4:24431 120.1:27197 123.7:24431 126.0:24431 135.2:24431";
        let parse = |s: &str| -> Vec<(f64, u64)> { s.split(' ').map(|m| m.split_once(':').map(|(t, v)| (t.parse().unwrap(), v.parse().unwrap())).unwrap()).collect() };
        let names = ["Knechtus_Maximus", "-Sandra-", "Khabib_Normagomedov", "Holycashcow", "Mafioso"];
        let cs: Vec<Client> = [KNECHTUS, SANDRA, KHABIB_N, HOLYCASH, MAFIOSO]
            .iter()
            .zip(names)
            .enumerate()
            .map(|(i, (l, n))| {
                let mut c = Client::new(i as isize + 1);
                c.name = Some(n.to_string());
                c.exp_log = parse(l).into();
                c
            })
            .collect();
        let now = cs.iter().filter_map(|c| c.exp_log.back()).map(|m| m.0).fold(0.0, f64::max) + killshare::MISSED_AFTER + 1.0;
        let partners: Vec<Vec<String>> = (0..5).map(|i| names.iter().filter(|n| **n != names[i]).map(|n| n.to_string()).collect()).collect();
        let refs: Vec<&Client> = cs.iter().collect();
        let taken = partner_lines(&refs, &partners.iter().map(Some).collect::<Vec<_>>(), &[true; 5], now);
        let read: Vec<u64> = cs.iter().map(|c| c.exp_log.iter().map(|m| m.1).sum()).collect();
        let with: Vec<u64> = (0..5).map(|i| read[i] + taken[i].iter().map(|m| m.1).sum::<u64>()).collect();
        eprintln!("gelesen {read:?}, mit den Zeilen der Partner {with:?}, übernommen {:?}", taken.iter().map(Vec::len).collect::<Vec<_>>());
        // Nobody without a gap takes anything: the lines read by all stay as read.
        assert!(taken[..4].iter().all(Vec::is_empty), "{taken:?}");
        // Mafioso gets the three kills he missed, at his value of them: his sum is the party's
        // times his bonus, to the rounding of each line to a whole EXP.
        assert_eq!(taken[4].len(), 3, "{:?}", taken[4]);
        let party = read[0] as f64;
        for (i, f) in [(3, 19_448.0 / 18_638.0), (4, 24_431.0 / 18_638.0)] {
            let want = party * f;
            // Each of the 40 lines rounded down to a whole EXP by the game.
            assert!((with[i] as f64 - want).abs() <= 41.0, "{}: {} statt {want:.0}", names[i], with[i]);
        }
        // So the one with the most EXP shows the most, and per kill of the party all five agree.
        assert!(with[4] > with[3] && with[3] > with[0], "{with:?}");
    }

    #[test]
    fn one_client_one_character() {
        let mut book = book();
        let mut c = Client::new(1);
        assert!(!read(&mut c, &mut book, 65, "Brutalus_Maximus", 0.0));
        // Partial and misread variants stay the same character, and its name stays as it is.
        for (k, n) in ["Brutalus", "Brutalus Maximus", "Brutalus_Maximus", "Brutalus_Maxirnus", "Brutalus_Maxirnus", "Brutalus_Maxirnus"].iter().enumerate() {
            assert!(!read(&mut c, &mut book, 65, n, 6.0 * (k + 1) as f64));
        }
        assert_eq!(c.name.as_deref(), Some("Brutalus_Maximus"));
        // A single stray read of another name does not switch.
        assert!(!read(&mut c, &mut book, 66, "Bandito", 50.0));
        assert!(!read(&mut c, &mut book, 65, "Brutalus_Maximus", 56.0));
        assert_eq!(c.name.as_deref(), Some("Brutalus_Maximus"));
        // A real relog does, after consistent reads.
        assert!(!read(&mut c, &mut book, 66, "Bandito", 62.0));
        assert!(!read(&mut c, &mut book, 66, "Bandito", 68.0));
        assert!(read(&mut c, &mut book, 66, "Bandito", 74.0));
        assert_eq!(c.name.as_deref(), Some("Bandito"));
        assert_eq!(c.level, Some(66));
    }

    #[test]
    fn a_removed_name_leaves_its_client() {
        let mut book = book();
        let mut c = hunting("JustSage");
        assert!(book.remove("JustSage"));
        // The engine drops it from the client (`drop_removed_names`) ...
        c.forget_name();
        assert_eq!((c.name.clone(), c.map.clone(), c.next_header), (None, None, 0.0));
        // ... and the header, still showing it, never brings it back by itself.
        for k in 0..20 {
            read(&mut c, &mut book, 99, "JustSage", k as f64 * 2.0);
        }
        assert_eq!(c.name, None);
        assert!(book.restore("JustSage"));
        read(&mut c, &mut book, 99, "JustSage", 50.0);
        assert_eq!(c.name.as_deref(), Some("JustSage"));
    }

    fn hunting(name: &str) -> Client {
        let mut c = Client::new(1);
        c.observe_name(Some(99), name.into(), true, 0.0);
        c.map = Some("Nordfeld Cave 2F".into());
        c.map_reads = ["Nordfeld Cave 2F".to_string(), "Nordfeld Cave 2F".to_string()].into_iter().collect();
        c.autohunt = Some(AutoHunt::On);
        c.hp = Some(Vital { cur: 2000, max: 2650 });
        c.position = Some((7, 10.0));
        c.weight = Some((1500, 2650, 10.0));
        c.weight_prev = Some((10.0, 1500, c.map.clone()));
        c.bar_seen = Some(40);
        c.kill_total = 120;
        c.kill_session = 30;
        c.stats.loot_zeny = 5000;
        c.stats.loot_clock = Some(10.0);
        c.stats.rt.hunt.last_gain = Some(10.0);
        c
    }

    /// Running out of potions, converters or arrows is told only while it hunts (autohunt on, or
    /// EXP of late: by hand), never in a town. Mafioso, a merchant standing in Prontera Market
    /// Street, got "noch 126 SP-Pots" up to 11 times a day (19. to 22.10.2026).
    #[test]
    fn supplies_are_told_only_while_hunting_outside_towns() {
        let mut c = hunting("Mafioso");
        assert!(c.uses_supplies(100.0));
        for town in ["Prontera Market Street", "Pronteva Market S", "Inside Prontera", "Prontera"] {
            c.map = Some(town.into());
            assert!(c.in_town() && !c.uses_supplies(100.0), "{town}");
        }
        // Autohunt off on a farm map: only with EXP of the last minutes (hunting by hand).
        c.map = Some("Nordfeld Cave 2F".into());
        c.autohunt = Some(AutoHunt::Off);
        c.stats.rt.hunt.last_gain = Some(100.0 - SUPPLY_HUNT_SECS - 1.0);
        assert!(!c.in_town() && !c.uses_supplies(100.0));
        c.stats.rt.hunt.last_gain = Some(90.0);
        assert!(c.uses_supplies(100.0));
        assert!(!c.uses_supplies(90.0 + SUPPLY_HUNT_SECS + 1.0));
        // Its map not read: by the autohunt alone.
        c.map = None;
        c.stats.rt.hunt.last_gain = None;
        assert!(!c.uses_supplies(100.0));
        c.autohunt = Some(AutoHunt::On);
        assert!(c.uses_supplies(100.0));
    }

    #[test]
    fn pots_mode_weight_follows_the_loot() {
        // I-Farm-Everything on 16.10.2026: about 190 Blue Herbs an hour drunk (22 weight a
        // minute), one weight a minute picked up, and every two to three hours 3300 weight of
        // potions taken out of storage while the autohunt runs.
        let max = 5500;
        let read = |c: &mut Client, log: &mut WeightLog, t: f64, pots: f64, counted: f64, loot: f64| {
            let cur = (pots + loot).round() as u32;
            let before = c.weight.map(|w| w.0);
            c.weight = Some((cur, max, t));
            c.track_weight(t, cur, max, before, true, Some(counted), log)
        };
        let live = |c: &Client| c.weight_hist.back().unwrap().1 as f64 - c.weight_hist.front().unwrap().1 as f64;
        let mut c = hunting("I-Farm-Everything");
        let mut log = WeightLog::default();
        let mut t = 10.0;
        let (mut pots, mut loot) = (1400.0, 1300.0);
        for _ in 0..60 {
            (t, pots, loot) = (t + 60.0, pots - 22.0, loot + 1.0);
            read(&mut c, &mut log, t, pots, pots, loot);
        }
        // What the trend and the log saw is the loot alone: +60 an hour, not -1260.
        assert_eq!(live(&c), 59.0);
        let (rate, own) = log.rate("I-Farm-Everything", "Nordfeld Cave 2F", true).unwrap();
        assert!(own && (rate - 60.0).abs() < 1e-6, "{rate}");
        assert!(log.get("Nordfeld Cave 2F").unwrap().gain > 0.0);
        assert!(log.chars.is_empty());
        // Potions out of storage while hunting, their count read a moment later: no loot.
        t += 60.0;
        let (learnt, _) = read(&mut c, &mut log, t, pots + 3300.0, pots, loot + 1.0);
        assert_eq!(learnt, None);
        (t, pots, loot) = (t + 1.0, pots + 3300.0, loot + 1.0);
        read(&mut c, &mut log, t, pots, pots, loot);
        for _ in 0..30 {
            (t, pots, loot) = (t + 60.0, pots - 22.0, loot + 1.0);
            read(&mut c, &mut log, t, pots, pots, loot);
        }
        assert_eq!(live(&c), 30.0);
        let (rate, _) = log.rate("I-Farm-Everything", "Nordfeld Cave 2F", true).unwrap();
        assert!((rate - 60.0).abs() < 1.0, "{rate}");
        // Storage run: the base is what it keeps without the potions.
        (t, loot) = (t + 30.0, 700.0);
        let (_, based) = read(&mut c, &mut log, t, pots, pots, loot);
        assert!(based);
        assert_eq!(log.bases["I-Farm-Everything"], 700);
        // Without pots mode, taking 3300 out of storage while hunting starts the trend over too.
        let mut c = hunting("Anna");
        for k in 1..=10 {
            let before = c.weight.map(|w| w.0);
            let cur = if k < 10 { 1500 + k * 10 } else { 4900 };
            c.weight = Some((cur, max, 10.0 + k as f64 * 60.0));
            c.track_weight(10.0 + k as f64 * 60.0, cur, max, before, false, None, &mut log);
        }
        assert_eq!(c.weight_hist.len(), 1);
        assert!(log.chars["Anna"]["Nordfeld Cave 2F"].gain < 100.0);
    }

    #[test]
    fn lobby_needs_five_seconds_and_ends_with_the_hud() {
        let mut c = hunting("JustSage");
        // One lobby picture holds back everything counted for the character at once ...
        assert_eq!(c.lobby_step(100.0, Seen::Lobby), LobbyStep::None);
        assert!(c.confirm && c.lobby.is_none());
        // ... the state shows after five seconds of lobby pictures in a row.
        assert_eq!(c.lobby_step(104.0, Seen::Lobby), LobbyStep::None);
        assert_eq!(c.lobby_step(108.0, Seen::Lobby), LobbyStep::Entered);
        assert_eq!(c.lobby, Some((Lobby::Unknown, 100.0)));
        // What the client showed before is no longer true; the time outside counts for nothing.
        assert_eq!((c.autohunt, c.hp, c.position, c.bar_seen, c.weight_prev.is_some()), (None, None, None, None, false));
        assert_eq!((c.stats.loot_clock, c.stats.rt.hunt.last_gain), (None, None));
        // Logging in loads the map first: still out of the game.
        assert_eq!(c.lobby_step(120.0, Seen::Other), LobbyStep::None);
        assert!(c.lobby.is_some());
        // The HUD is back: the state ends, the name is read next.
        assert_eq!(c.lobby_step(125.0, Seen::Hud), LobbyStep::Left);
        assert_eq!((c.lobby, c.back_at, c.next_header), (None, 125.0, 125.0));
        assert!(c.confirm, "name not read yet");
        // Loading screens and fades never start it.
        let mut d = hunting("Goldpiggies");
        for t in 0..20 {
            assert_eq!(d.lobby_step(t as f64, Seen::Other), LobbyStep::None);
        }
        assert!(!d.confirm && d.lobby.is_none());
        // A single lobby picture between loading screens does not either, but the name is
        // read again before anything counts (a quick relog to another character).
        d.lobby_step(30.0, Seen::Lobby);
        d.lobby_step(34.0, Seen::Other);
        assert_eq!(d.lobby_step(38.0, Seen::Lobby), LobbyStep::None);
        assert!(d.lobby.is_none() && d.confirm);
        d.lobby_step(42.0, Seen::Other);
        assert_eq!(d.lobby_step(46.0, Seen::Hud), LobbyStep::Left);
        assert_eq!((d.back_at, d.confirm), (46.0, true));
        // In the game nothing changes.
        assert_eq!(d.lobby_step(50.0, Seen::Hud), LobbyStep::None);
    }

    #[test]
    fn a_character_that_loots_nothing_is_told_by_its_kills_and_weight() {
        // Alone on its map, two EXP messages per weight read (every 8 s), the weight stays put.
        let hunt = |c: &mut Client, from: f64, reads: u32| {
            for k in 0..reads {
                let now = from + k as f64 * 8.0;
                c.loot_watch.weight(now, 1500);
                c.count_kills(now, KillInput { solo: true, exp_works: true, exp: &[(now - 3.0, 900), (now - 1.0, 900)], job: 0, est: 0, bar_total: None, cover: 0.0 });
            }
        };
        let mut c = hunting("JustAutoHunt");
        hunt(&mut c, 20.0, 70);
        assert!(!c.loot_watch.not_looting(572.0, 0.0), "erst 9 Minuten");
        hunt(&mut c, 580.0, 11);
        assert!(c.loot_watch.not_looting(660.0, 0.0));
        // Out of the game and back: it starts over.
        c.lobby_step(700.0, Seen::Lobby);
        assert_eq!(c.lobby_step(708.0, Seen::Lobby), LobbyStep::Entered);
        assert!(!c.loot_watch.not_looting(708.0, 0.0));
        // Another character on the client: nothing carries over.
        let mut d = hunting("JustAutoHunt");
        hunt(&mut d, 20.0, 81);
        d.forget_scene();
        assert!(!d.loot_watch.not_looting(660.0, 0.0));
        // What it picked up stays over the lobby and a map change (the same autohunt), not with
        // another character.
        let mut e = hunting("ThisIsNuts!");
        hunt(&mut e, 20.0, 81);
        e.loot_watch.pickup(668.0);
        assert!(e.loot_watch.rare());
        e.lobby_step(700.0, Seen::Lobby);
        assert_eq!(e.lobby_step(708.0, Seen::Lobby), LobbyStep::Entered);
        e.forget_scene();
        assert!(e.loot_watch.rare() && e.loot_watch.looted() == Some(668.0));
        e.take(Some(60), "ThisIsAFK!".into());
        assert!(!e.loot_watch.rare() && e.loot_watch.looted().is_none());
    }

    #[test]
    fn same_name_after_the_lobby_keeps_the_session() {
        let mut book = book();
        let mut c = hunting("JustSage");
        c.lobby_step(100.0, Seen::Lobby);
        c.lobby_step(106.0, Seen::Lobby);
        c.lobby_step(200.0, Seen::Hud);
        assert!(!read(&mut c, &mut book, 99, "JustSage", 201.0));
        assert!(!c.confirm);
        assert_eq!(c.name.as_deref(), Some("JustSage"));
        assert_eq!((c.kill_total, c.kill_session, c.stats.loot_zeny), (120, 30, 5000));
        assert_eq!(c.map.as_deref(), Some("Nordfeld Cave 2F"));
        assert!(!c.map_fresh, "store prices wait for a fresh read of the map");
    }

    /// After a restart one read of the map the window showed before confirms it; any other map
    /// still needs two reads, and a loading screen or the lobby ends the shortcut (17.10.2026
    /// 15:16: a vendor's sign over Mafioso's minimap, one read in four minutes, 12 rows waiting).
    #[test]
    fn the_map_of_before_a_restart_is_confirmed_by_one_read() {
        let mut c = Client::new(5);
        c.map_reads.push_back("Prontera Market Street".into());
        assert!(!c.map_confirmed("Prontera Market Street"), "one read alone");
        c.map_before = Some("Prontera Market Street".into());
        assert!(c.map_confirmed("Prontera Market Street"));
        let mut d = Client::new(6);
        d.map_before = Some("Prontera Market Street".into());
        d.map_reads.push_back("Prontera".into());
        assert!(!d.map_confirmed("Prontera"), "another map needs its second read");
        d.map_reads.push_back("Prontera".into());
        assert!(d.map_confirmed("Prontera"));
        let mut e = Client::new(7);
        e.map_before = Some("Prontera Market Street".into());
        e.loading_seen(3.0, true);
        e.map_reads.push_back("Prontera Market Street".into());
        assert!(!e.map_confirmed("Prontera Market Street"), "a loading screen lay between");
    }

    /// Rows that waited for the map when the tracker restarted (an update) come back to their
    /// window: those of this run go with the map at once, those of before wait for the window's
    /// name and go on with the map if it is the character of then; another character logged in
    /// meanwhile, they go nowhere. lessMW's 8 rows of 12:52:27 on 17.10.2026 went with the
    /// restart for 1.3.138.
    #[test]
    fn rows_waiting_for_the_map_come_back_after_a_restart() {
        let row = |item: &str, seen_at: i64| grindwatch::market::Observation {
            item: item.into(),
            price: 17000,
            amount: Some(48),
            kind: grindwatch::market::StoreKind::Vending,
            map: None,
            server: None,
            shop: None,
            merchant: Some("lessMW".into()),
            affixes: Vec::new(),
            cards: Vec::new(),
            source: String::new(),
            checked: false,
            enchants: None,
            slots: None,
            pos: Some((182, 168)),
            seen_at,
            reader: Some("Mafioso".into()),
        };
        let unix = 1_792_234_000;
        // The same character: the rows of before go on waiting with the others and go with the map.
        let mut c = Client::new(7);
        c.market_held.add_saved(vec![row("Karvodailnirol", unix - 20), row("Elunium", unix - 20)], 2.0, unix);
        c.restored_char = Some(Some("Mafioso".into()));
        c.market_held.add([row("Orc Lady Card", unix + 3)], 5.0);
        assert_eq!(c.settle_restored(), (true, None), "the name not read yet");
        let now = c.market_held.take_from("Prontera Market Street", 6.0, 0.0);
        assert_eq!(now.iter().map(|o| o.item.as_str()).collect::<Vec<_>>(), ["Orc Lady Card"], "this run's rows do not wait for the name");
        assert_eq!(c.market_held.len(), 2);
        c.name = Some("Mafioso".into());
        assert_eq!(c.settle_restored(), (false, None));
        let went = c.market_held.take("Prontera Market Street", 7.0);
        assert_eq!(went.len(), 2);
        assert!(went.iter().all(|o| o.map.as_deref() == Some("Prontera Market Street")));
        // Another character in the window now: they go nowhere, and the log says so.
        let mut d = Client::new(8);
        d.market_held.add_saved(vec![row("Elunium", unix - 20)], 2.0, unix);
        d.market_held.add([row("Orc Lady Card", unix + 3)], 5.0);
        d.restored_char = Some(Some("Mafioso".into()));
        d.name = Some("Kasuu".into());
        let (wait, note) = d.settle_restored();
        assert!(!wait);
        assert_eq!(note.as_deref(), Some("verworfen: 1 Zeilen von vor dem Neustart: das Fenster zeigt jetzt Kasuu statt Mafioso"));
        assert_eq!(d.market_held.rows().iter().map(|o| o.item.as_str()).collect::<Vec<_>>(), ["Orc Lady Card"], "this run's row stays");
        // No character known then: nothing to check, they go with the map.
        let mut e = Client::new(9);
        e.market_held.add_saved(vec![row("Elunium", unix - 20)], 2.0, unix);
        e.restored_char = Some(None);
        assert_eq!(e.settle_restored(), (false, None));
        assert_eq!(e.market_held.take("Prontera Market Street", 3.0).len(), 1);
        // A loading screen after the restart: read on the map left, they go as any waiting row.
        let mut f = Client::new(10);
        f.market_held.add_saved(vec![row("Elunium", unix - 20)], 2.0, unix);
        f.loading_seen(4.0, true);
        assert!(f.market_held.is_empty());
    }

    /// Rows waiting for the map that a logout drops leave a line for the market log (and so for
    /// the report to the server): before, they went without a trace.
    #[test]
    fn held_rows_dropped_at_the_lobby_are_noted() {
        let mut c = hunting("JustSage");
        let row = grindwatch::market::Observation {
            item: "Elunium".into(),
            price: 20000,
            amount: None,
            kind: grindwatch::market::StoreKind::Vending,
            map: None,
            server: None,
            shop: None,
            merchant: Some("Merchant-Seller".into()),
            affixes: Vec::new(),
            cards: Vec::new(),
            source: String::new(),
            checked: false,
            enchants: None,
            slots: None,
            pos: None,
            seen_at: 0,
            reader: None,
        };
        c.market_held.add([row.clone(), row], 90.0);
        c.lobby_step(100.0, Seen::Lobby);
        c.lobby_step(106.0, Seen::Lobby);
        assert!(c.market_held.is_empty());
        assert_eq!(c.market_drops, vec!["verworfen: 2 Zeilen, die auf die Map gewartet haben: Lobby (ausgeloggt)".to_string()]);
        // Nothing waiting: no line.
        c.lobby_step(200.0, Seen::Hud);
        c.lobby_step(300.0, Seen::Lobby);
        c.lobby_step(306.0, Seen::Lobby);
        assert_eq!(c.market_drops.len(), 1);
    }

    fn held(at: f64, item: &str) -> HeldPickup {
        HeldPickup { at, wall: chrono::Local::now(), item: item.into(), amount: 1, zeny: Some(98) }
    }

    fn no_protocol(_: chrono::DateTime<chrono::Local>, _: &str, _: &str, _: &str, _: u32, _: Option<u64>) {}

    /// 16.10.2026: a player's client warped on from Al De Baran and read no name box after it,
    /// and three hours of Mantis loot went to the town. Loot, farming time, kills and EXP after a
    /// loading screen wait for the map behind it; confirmed in time, it gets all of them, the map
    /// left none.
    #[test]
    fn after_a_loading_screen_loot_waits_for_the_map_behind_it() {
        let (town, field) = ("Al De Baran, the Border City", "Mt. Mjolnir Northern Foot");
        let mut c = hunting("Pew");
        c.map = Some(town.into());
        c.map_reads = [town.to_string(), town.to_string()].into_iter().collect();
        let (mut loot, mut stays, mut values) = (LootLog::default(), grindwatch::mapstay::Stays::default(), grindwatch::mapshare::Collector::default());
        let unix = 1_760_000_000;
        // The counters' last mark before the warp, on the town.
        values.progress("Pew", 1, town, 100.0, unix, true, Some(1000.0), 120, 50.0, Some(67), false);
        c.loading_seen(101.0, true);
        assert_eq!(c.map_sure(), None, "nothing per map while the map is in doubt");
        assert_eq!(c.map_shown(101.0).map(String::as_str), Some(town), "shown for a moment, as before");
        // What the ticks hold meanwhile.
        let d = c.doubt.as_mut().unwrap();
        d.loot.extend([held(110.0, "Mantis Scythe"), held(120.0, "Solid Shell")]);
        (d.loot_secs, d.kills, d.kill_secs) = (55.0, 5, 30.0);
        // One read of another map is not enough, the second one confirms it.
        c.map_reads.push_back(field.into());
        assert!(!doubt_settles(&c, false, false));
        c.map_reads.push_back(field.into());
        c.map = Some(field.into());
        assert!(doubt_settles(&c, true, false));
        let s = settle_doubt(c.doubt.take().unwrap(), Some(town), field);
        let mut logs = MapLogs { loot: &mut loot, stays: &mut stays, values: &mut values, protocol: no_protocol };
        assert!(logs.book(s, "Pew", 1, field, 150.0));
        // The next tick: what the counters grew by since the mark is the field's.
        values.progress("Pew", 1, field, 151.0, unix + 51, true, Some(5000.0), 125, 115.0, Some(67), false);
        values.close(unix + 60, true);
        let pieces = values.take();
        assert_eq!(pieces.len(), 1);
        let p = &pieces[0].1;
        assert_eq!((p.map.as_str(), p.items.len(), p.loot_secs, p.base_exp, p.kills), (field, 2, 55.0, 4000.0, 5));
        assert_eq!(loot.maps.keys().collect::<Vec<_>>(), vec![field]);
        assert_eq!(loot.maps[field].secs, 55.0);
        let (stay, _) = stays.get("Pew", 150.0).unwrap();
        assert_eq!((stay.map.as_str(), stay.kills, stay.loot.items.len()), (field, 5, 2));
    }

    /// The name box never read after the loading screen: after `MAP_HOLD` what waited goes to no
    /// map, and nothing more waits. The map read hours later gets none of it, nor the EXP since.
    #[test]
    fn a_map_never_read_after_the_loading_screen_gets_nothing() {
        let mut c = hunting("Pew");
        let (mut loot, mut stays, mut values) = (LootLog::default(), grindwatch::mapstay::Stays::default(), grindwatch::mapshare::Collector::default());
        let unix = 1_760_000_000;
        values.progress("Pew", 1, "Nordfeld Cave 2F", 100.0, unix, true, Some(1000.0), 120, 50.0, Some(67), false);
        c.loading_seen(101.0, true);
        c.doubt.as_mut().unwrap().loot.push(held(110.0, "Mantis Scythe"));
        assert!(c.doubt_expired(150.0).is_empty(), "still waiting");
        assert_eq!(c.doubt_expired(162.0).len(), 1, "a minute: the pickup goes to no map");
        assert!(c.doubt_expired(170.0).is_empty(), "once");
        assert_eq!(c.map_shown(170.0), None);
        assert!(c.doubt.as_ref().is_some_and(|d| d.stale && d.loot.is_empty()));
        // The map it had left is read again (one read of the map it was on is enough).
        c.map_reads.push_back("Nordfeld Cave 2F".into());
        assert!(doubt_settles(&c, false, false));
        let s = settle_doubt(c.doubt.take().unwrap(), c.map.as_deref(), "Nordfeld Cave 2F");
        assert!(!s.exp_too && s.to_map.is_empty() && s.loot_secs == 0.0 && s.kills == 0);
        let mut logs = MapLogs { loot: &mut loot, stays: &mut stays, values: &mut values, protocol: no_protocol };
        assert!(!logs.book(s, "Pew", 1, "Nordfeld Cave 2F", 180.0));
        values.progress("Pew", 1, "Nordfeld Cave 2F", 181.0, unix + 81, true, Some(9000.0), 160, 120.0, Some(67), false);
        values.close(unix + 90, true);
        assert!(values.take().is_empty(), "the EXP of the minute without a map goes nowhere");
        assert!(loot.maps.is_empty());
        assert_eq!(c.map_shown(180.0).map(String::as_str), Some("Nordfeld Cave 2F"));
    }

    /// 19.10.2026: nico and Peta hung in Nordfeld Cave 2F from 01:50 to 07:05 ("Autohunt hing
    /// (steht still ohne EXP)"), and every quarter hour went to the market server as 900 s of
    /// hunting with 0 EXP. The time its autohunt is halted is no hunting time of the map: 10
    /// minutes hunting, 15 standing still, 5 hunting again give 15 minutes of EXP and kills.
    #[test]
    fn a_halted_autohunt_adds_no_time_to_the_map_values() {
        let mut c = hunting("nico");
        let mut values = grindwatch::mapshare::Collector::default();
        let unix = 1_760_000_000;
        let (mut base, mut kills, mut kill_secs) = (1_000_000.0, 120, 50.0);
        for t in 0..=1800 {
            let now = 100.0 + t as f64;
            // Set once it stood still without EXP, cleared by the next EXP (the engine's tick).
            let stuck = (600..1500).contains(&t);
            c.stuck_since = stuck.then_some(700.0);
            if !stuck && t % 6 == 0 {
                base += 15_000.0;
                kills += 1;
            }
            // The kill clock runs on while it stands still.
            kill_secs += 1.0;
            values.progress("nico", 1, "Nordfeld Cave 2F", now, unix + t, c.hunts_for_map(), Some(base), kills, kill_secs, Some(68), true);
            values.close(unix + t, false);
        }
        values.close(unix + 1801, true);
        let pieces = values.take();
        let sum = |f: fn(&grindwatch::mapshare::Piece) -> f64| pieces.iter().map(|(_, p)| f(p)).sum::<f64>();
        assert_eq!(sum(|p| p.exp_secs), 900.0, "{pieces:?}");
        assert_eq!(sum(|p| p.kill_secs), 900.0);
        assert_eq!(sum(|p| p.base_exp), 150.0 * 15_000.0);
        assert_eq!(sum(|p| p.kills as f64), 150.0);
        // Cut off from the server or the window hanging: halted as well.
        c.stuck_since = None;
        assert!(c.hunts_for_map());
        c.disconnected = Some(true);
        assert!(!c.hunts_for_map());
        c.disconnected = Some(false);
        c.hangs = true;
        assert!(!c.hunts_for_map());
    }

    /// A teleport on the map it farms: one read of that map after the loading screen gives it
    /// all, the same after two loading screens. After two loading screens and another map only
    /// what came after the last one is known to be that map's.
    #[test]
    fn warps_on_through_a_map_never_read_leave_its_loot_without_a_map() {
        let mut c = hunting("Pew");
        c.loading_seen(100.0, true);
        c.loading_seen(100.5, false);
        assert_eq!(c.doubt.as_ref().map(|d| d.warps), Some(1), "one loading screen seen twice");
        c.doubt.as_mut().unwrap().loot.push(held(105.0, "Iron Ore"));
        c.loading_seen(110.0, true);
        c.doubt.as_mut().unwrap().loot.push(held(115.0, "Mantis Scythe"));
        let d = c.doubt.clone().unwrap();
        assert_eq!((d.warps, d.last_loading), (2, 110.0));
        // Back on the map it was on: a teleport, everything is its.
        let s = settle_doubt(d.clone(), Some("Nordfeld Cave 2F"), "Nordfeld Cave 2F");
        assert_eq!((s.to_map.len(), s.no_map.len(), s.exp_too), (2, 0, true));
        // On another map: only the pickup after the last loading screen.
        let s = settle_doubt(d, Some("Nordfeld Cave 2F"), "Mt. Mjolnir Northern Foot");
        assert_eq!(s.to_map.iter().map(|p| p.item.as_str()).collect::<Vec<_>>(), vec!["Mantis Scythe"]);
        assert_eq!(s.no_map.iter().map(|p| p.item.as_str()).collect::<Vec<_>>(), vec!["Iron Ore"]);
        assert!(!s.exp_too && s.loot_secs == 0.0);
        // One loading screen and another map: all of it is the new map's.
        let mut one = MapDoubt::new(100.0);
        one.warps = 1;
        one.loot.push(held(105.0, "Mantis Scythe"));
        assert_eq!(settle_doubt(one, Some("Nordfeld Cave 2F"), "Mt. Mjolnir Northern Foot").to_map.len(), 1);
    }

    /// Five minutes at the character select (lobby pictures count as loading screens) and back:
    /// the wait for the map starts when the game shows again, as after every loading screen.
    #[test]
    fn the_wait_for_the_map_starts_after_the_last_loading_screen() {
        let mut c = hunting("Pew");
        for t in (100..=400).step_by(5) {
            c.loading_seen(t as f64, t == 100);
        }
        assert!(c.doubt_expired(430.0).is_empty());
        assert_eq!(c.map_shown(430.0).map(String::as_str), Some("Nordfeld Cave 2F"));
        assert_eq!(c.doubt.as_ref().map(|d| (d.warps, d.stale)), Some((1, false)));
        // Gone stale, a new loading screen gives the next map its minute again.
        assert!(c.doubt_expired(470.0).is_empty());
        assert!(c.doubt.as_ref().is_some_and(|d| d.stale));
        c.loading_seen(500.0, true);
        assert_eq!(c.doubt.as_ref().map(|d| (d.warps, d.stale)), Some((2, false)));
        assert!(!c.doubt.as_ref().unwrap().too_long(550.0));
    }

    /// Three minutes after the loading screen without a map read, once per client and run, in
    /// the game only.
    #[test]
    fn the_map_report_comes_once_three_minutes_after_the_loading_screen() {
        let mut c = hunting("Pew");
        assert!(!map_report_due(&c, 1000.0), "no loading screen, nothing to report");
        c.loading_seen(100.0, true);
        assert!(!map_report_due(&c, 279.0));
        assert!(map_report_due(&c, 280.0));
        c.confirm = true;
        assert!(!map_report_due(&c, 300.0), "not while the name is confirmed after a lobby");
        c.confirm = false;
        c.map_reported = true;
        assert!(!map_report_due(&c, 300.0), "once per run");
        // A map read in time: nothing to report.
        let mut d = hunting("Pew");
        d.loading_seen(100.0, true);
        d.doubt = None;
        assert!(!map_report_due(&d, 300.0));
    }

    /// The report of a client like the one of 16.10.2026 (1920 x 1113, the name in the box drawn
    /// lower than usual): no reader finds it, the yellow rows say where it is, the corner of the
    /// picture goes along; not from a window read from the screen.
    #[test]
    fn the_map_report_tells_what_each_reader_saw() {
        let (w, h) = (1920u32, 1113u32);
        let mut frame = Rgba { w, h, data: [40u8, 40, 40, 255].repeat((w * h) as usize) };
        let name = "Mt. Mjolnir Northe...";
        let pen = (w - 142) as i32 + (119 - grindwatch::uifont::width(name).unwrap()) / 2;
        grindwatch::uifont::paint(&mut frame, pen + 1, 173, name, [0, 0, 0, 255]);
        grindwatch::uifont::paint(&mut frame, pen, 172, name, [255, 239, 57, 255]);
        assert_eq!(hud::usual_label_text(&frame), None, "ten rows lower than usual");
        let mut c = hunting("Pew");
        c.map = Some("Al De Baran, the Border City".into());
        c.loading_seen(100.0, true);
        let mut r = map_report(&c, 2, 2, &frame, None, None, false, 290.0);
        assert_eq!((r.reason.as_str(), r.picture.as_str(), r.window), (marketreport::REASON_MAP, marketreport::PICTURE_CORNER, (1920, 1113)));
        assert!(!r.png.is_empty());
        let state = r.state.join("\n");
        for want in ["Map vor dem Ladebildschirm: Al De Baran, the Border City", "Letzter Ladebildschirm vor 190 s", "Übliche Stelle (x 1778, y 162): Text nichts lesbar", "Minimap gefunden: nein", "Gelbe Schrift des Kastens in den Zeilen: 1"] {
            assert!(state.contains(want), "{want}\n{state}");
        }
        assert!(r.log.iter().any(|l| l.ends_with("Ladebildschirm (Map davor: Al De Baran, the Border City)")), "{:?}", r.log);
        r.install = "77bb9ab65974034d103fc7eeef2ed523".into();
        assert!(r.check().is_ok_and(|png| !png.is_empty()));
        // Read from the screen: the words only.
        let bare = map_report(&c, 2, 2, &frame, None, None, true, 290.0);
        assert!(bare.png.is_empty() && bare.picture.is_empty());
        assert_eq!(bare.log.last().map(String::as_str), Some(SCREEN_NO_PICTURE));
        // The map left a minute later: noted for the report.
        assert!(c.doubt_expired(161.0).is_empty());
        assert!(c.map_events.back().is_some_and(|l| l.contains("60 s nach dem Ladebildschirm keine Map gelesen: 0 Pickups ohne Map")), "{:?}", c.map_events);
    }

    /// NinaAckermann, 17.10.2026: more than five hours of Hoods and Sandals on Geffen Field, her
    /// weight up about 300 a quarter hour, not one "You got" line read, so no Zeny/h; and no
    /// hint, because a card had been read on another map the day before. What came in tells:
    /// the rises of the weight while the battle log is read, never what potions or arrows took
    /// off. A pickup or two the OCR missed, or one line read, keep the hint away.
    #[test]
    fn looting_without_one_item_line_is_told_whatever_was_read_before() {
        assert_eq!(weight_rise(Some((1164, 2630, 0.0)), (1170, 2630), true), 6);
        assert_eq!(weight_rise(Some((1695, 2630, 0.0)), (1329, 2630), true), 0, "arrows, potions, selling");
        assert_eq!(weight_rise(Some((1164, 2630, 0.0)), (1170, 2630), false), 0, "battle log not read yet");
        assert_eq!(weight_rise(Some((1164, 2630, 0.0)), (1170, 2700), true), 0, "another maximum");
        assert_eq!(weight_rise(None, (1170, 2630), true), 0);
        let mut st = Stats::new(45);
        st.chat_since = Some(0.0);
        st.rt.session.lines = 40;
        // Her weight from 21:47 to 22:08: storage and arrows took weight off between the rises.
        let mut weight = Some((1972u32, 2630u32, 0.0));
        for (t, w) in [(0.0, 1164), (60.0, 1170), (120.0, 1241), (180.0, 1250), (240.0, 1323), (300.0, 1340), (360.0, 1369), (420.0, 1390)] {
            st.weight_rise += weight_rise(weight, (w, 2630), true);
            weight = Some((w, 2630, t));
        }
        assert_eq!(st.weight_rise, 226);
        let picked_up = Some(false); // below the weight when the battle log was first read
        assert!(!st.no_items(true, false, picked_up, true, NO_ITEMS_SECS - 1.0), "read too short");
        assert!(st.no_items(true, false, picked_up, true, NO_ITEMS_SECS), "a card read the day before keeps it away no more");
        assert!(!st.no_items(true, true, picked_up, true, NO_ITEMS_SECS), "marked as not looting");
        assert!(!st.no_items(false, false, picked_up, true, NO_ITEMS_SECS), "not in the game");
        // A quiet spell of a character with its item messages on: a line or two missed.
        st.weight_rise = NO_ITEMS_RISE - 1;
        assert!(!st.no_items(true, false, Some(true), true, 3600.0));
        assert!(st.no_items(true, false, Some(true), false, 3600.0), "nothing read ever: the rise is enough, as before");
        // ThisIsNuts! (3.11.2026): its autohunt picks up cards only, +1 in an hour and a half.
        // The weight read barely rose: no item message to miss, also after 100 kills.
        assert!(!st.no_items(true, false, Some(false), false, 3600.0), "eine Karte ist kein Beweis");
        st.rt.session.lines = 200;
        assert!(!st.no_items(true, false, Some(false), false, 3600.0), "Gewicht gelesen und kaum gestiegen");
        assert!(st.no_items(true, false, None, false, 3600.0), "Gewicht nicht lesbar: 100 Kills ohne Item-Zeile, wie bisher");
        st.weight_rise = 300;
        st.loot_ever = true;
        assert!(!st.items_unseen(3600.0) && !st.no_items(true, false, Some(true), false, 3600.0), "one item line read: the messages are on");
        st.restart();
        assert_eq!(st.weight_rise, 0);
    }

    /// Looting without one item line read: once per client and run, the chat windows and what was
    /// read in them go to the market server, with a picture of the windows and of the bottom left
    /// corner (a real autohunt picture, 1920 x 1440); none of a window read from the screen.
    #[test]
    fn looting_without_item_lines_reports_the_chat_windows() {
        grindwatch::skip_without_fixtures!();
        let frame = load_png_rgba(&grindwatch::testdata::path().join("jagd_autohunt_sograt_1.png")).unwrap();
        let mut c = hunting("NinaAckermann");
        c.map = Some("Geffen Field (gef_fild09)".into());
        let boxes = find_chat_boxes(&frame);
        assert!(!boxes.is_empty());
        c.chats.scan(0.0, &boxes, |b| first_tab_open(&frame, b));
        c.stats.chat_since = Some(0.0);
        c.stats.weight_rise = 300;
        assert!(!loot_report_due(&c, NO_ITEMS_SECS - 1.0));
        assert!(loot_report_due(&c, NO_ITEMS_SECS));
        c.autohunt = Some(AutoHunt::Off);
        assert!(!loot_report_due(&c, NO_ITEMS_SECS), "only while hunting");
        c.autohunt = Some(AutoHunt::On);
        let mut r = loot_report(&c, 1, 3, &frame, false, 1200.0);
        assert_eq!((r.reason.as_str(), r.picture.as_str(), r.window), (marketreport::REASON_LOOT, marketreport::PICTURE_CHAT, (1920, 1440)));
        let state = r.state.join("\n");
        for want in ["Client 1 von 3: NinaAckermann", "Map: Geffen Field (gef_fild09), Autohunt an", "Kampflog gelesen seit 20 min", "Gewicht dazugekommen: 300 (jetzt 1500 / 2650)"] {
            assert!(state.contains(want), "{want}\n{state}");
        }
        assert!(r.log[0].starts_with("Fenster 1: x ") && r.log[0].contains("erster Tab vorn"), "{:?}", r.log);
        r.install = "f19f7ab0a2b2465a8aea86bf43fbaa03".into();
        let png = r.check().unwrap();
        let pic = grindwatch::imageops::load_png_rgba_bytes(&png).unwrap();
        // The window found, whole and with its tabs; the corner it covers comes no second time.
        let (x, y, w, h) = c.chats.wins[0].rect;
        assert!(pic.h == h + CHAT_TABS as u32 + 4 && pic.w + 4 >= w + 8, "{} x {} for {:?}", pic.w, pic.h, c.chats.wins[0].rect);
        assert_eq!(pic.px(pic.w / 2, pic.h / 2), { let p = frame.px(x as u32 + pic.w / 2 - 4, (y - CHAT_TABS) as u32 + pic.h / 2); [p[0] & 0xF8, p[1] & 0xF8, p[2] & 0xF8, p[3]] });
        assert!(png.len() <= marketreport::MAX_PICTURE);
        // A battle log elsewhere: the corner, where the chat usually is, comes along.
        let other = grindwatch::imageops::load_png_rgba_bytes(&chat_picture(&frame, &[(1500, 300, 300, 80)]).unwrap()).unwrap();
        assert_eq!((other.w, other.h), (CHAT_CORNER.0, 80 + CHAT_TABS as u32 + 4 + 6 + CHAT_CORNER.1));
        // Read from the screen: the words only.
        let bare = loot_report(&c, 1, 3, &frame, true, 1200.0);
        assert!(bare.png.is_empty() && bare.picture.is_empty());
        assert_eq!(bare.log.last().map(String::as_str), Some(SCREEN_NO_PICTURE));
        c.loot_reported = true;
        assert!(!loot_report_due(&c, 1200.0), "once per run");
    }

    /// A weight rise while farming is a sign of the hunt, taken once; without autohunt none.
    #[test]
    fn a_weight_rise_while_farming_counts_once() {
        let mut up = true;
        assert!(farm_weight(&mut up, true));
        assert!(!farm_weight(&mut up, true), "taken");
        up = true;
        assert!(!farm_weight(&mut up, false), "autohunt off: buying, trading, the storage");
        assert!(!up);
    }

    /// Farming ten minutes without EXP (NinaAckermann, 18.10.2026 18:22: her battle log showed
    /// one kill again and again, the kill thread saw no monster die): once per client and run the
    /// whole picture goes, with what showed the hunt, the kill thread's counts and the windows.
    #[test]
    fn farming_without_exp_sends_one_picture() {
        let mut c = hunting("NinaAckermann");
        c.map = Some("Geffen Field (gef_fild09)".into());
        c.stats.rt.session.base = 5000;
        c.exp_quiet.track(0.0, true, 5000, Some(40), false);
        for t in 1..=700 {
            c.exp_quiet.track(t as f64, true, 5000, Some(40), t % 60 == 0);
        }
        assert_eq!(c.exp_quiet.weight_ups, 11);
        assert!(!exp_report_due(&c, 599.0));
        assert!(exp_report_due(&c, 700.0));
        // Nothing that shows it hunts: a character standing in the field sends nothing.
        let mut idle = c.exp_quiet;
        idle.weight_ups = 0;
        let mut still = hunting("NinaAckermann");
        still.exp_quiet = idle;
        assert!(!exp_report_due(&still, 700.0));
        // The kill thread saw monsters hit: that shows it too (nico, 18.10.2026 from 22:08).
        still.bar_seen = Some(55);
        assert!(exp_report_due(&still, 700.0));
        // EXP came in: it starts over.
        c.exp_quiet.track(701.0, true, 6817, Some(40), false);
        assert!(!exp_report_due(&c, 1200.0));
        // Autohunt off: nothing farms.
        c.exp_quiet.track(1300.0, false, 6817, Some(40), true);
        assert_eq!(c.exp_quiet.since, None);
        let kills = killwatch::WinKills { total: 312, died: 4, visible: 1, cover: 0.31, ..Default::default() };
        let lines = exp_report(&still, 1, 3, false, Some(&kills), 700.0);
        let sheet = lines.join("\n");
        for want in [
            "Client 1 von 3, Char: NinaAckermann",
            "Seit 12 min keine EXP gezählt",
            "Monster getroffen (Kill-Thread) 15",
            "Kill-Thread: Monster getroffen 312, davon sterbend gesehen 4, gerade 1 Balken zu sehen, Kampfplatz zu 31 % unter Fenstern",
            "Kampflog bisher: 0 Zeilen gelesen",
            "Chatfenster: [",
        ] {
            assert!(sheet.contains(want), "{want}\n{sheet}");
        }
        let r = grindwatch::diagreport::DiagReport { install: "f19f7ab0a2b2465a8aea86bf43fbaa03".into(), ..grindwatch::diagreport::DiagReport::new(grindwatch::diagreport::REASON_EXP, 1, (1280, 960), &lines) };
        assert!(r.check().is_ok(), "the server takes it");
        still.exp_quiet.sent = true;
        assert!(!exp_report_due(&still, 700.0), "once per run");
    }

    /// The sample of the damage per second (Artjom, 29.11.2026: "sein sage macht 50-60k hits
    /// aber die dps ist low"): once a character hits monsters, while asked, its last reads of the
    /// battle log go with the picture, each with its new lines as read, what counted for the
    /// damage per second and where lines ran past unread.
    #[test]
    fn the_sample_of_the_damage_per_second_shows_each_read() {
        use grindwatch::chatwins::HitRead;
        let mut c = hunting("Artjom");
        let line = |dmg: u32| format!("[Clock] received '{}' damage.", grindwatch::util::fmt_int(dmg as u64).replace('.', ","));
        let push = |c: &mut Client, at: f64, fresh: Vec<String>, resynced: bool, pending: bool| {
            let hits: Vec<grindwatch::hits::Hit> = fresh.iter().filter_map(|l| grindwatch::hits::parse_hit(l)).collect();
            let fought = c.dps.add(at, &hits);
            let own = hits.iter().filter(|h| !h.taken);
            c.hit_log.push_back(HitLog { at, own: own.clone().count() as u32, damage: own.map(|h| h.dmg as u64).sum(), fought, read: HitRead { fresh, resynced, pending, slots: 12 } });
        };
        // A caster hitting every 2 s for 40 s, one line per spell.
        for k in 0..20 {
            if k == 19 {
                assert!(!dps_probe_due(&c, 138.0), "not yet with {} reads", c.hit_log.len());
            }
            push(&mut c, 100.0 + 2.0 * k as f64, vec![line(55_000 + 100 * k), "4512' EXP received".into()], false, false);
        }
        // Then a burst: the read fits nothing, the next one finds it again, what came between
        // ran past unread; and a damage line misread.
        push(&mut c, 140.7, Vec::new(), false, true);
        push(&mut c, 141.4, (0..12).map(|k| line(54_000 + k)).collect(), true, false);
        push(&mut c, 143.0, vec!["[Clock] recievd '5S,OOO' darnaqe.".into(), "[Clock] inflicted '812' damage.".into()], false, false);
        assert!(dps_probe_due(&c, 143.0));
        let lines = dps_report(&c, 2, 5, false, 143.0);
        let sheet = lines.join("\n");
        for want in [
            "Client 2 von 5, Char: Artjom",
            "DPS der letzten 5 Minuten (Karte): ",
            "Eigene Treffer gelesen in dieser Messung: 32",
            "Die letzten 23 Lesungen des Trefferfensters mit neuen Zeilen, die älteste zuerst:",
            "vor 43.0 s: 2 neue Zeilen (das Fenster zeigt 12), 1 eigene Treffer, 55.000 Schaden; DPS: neuer Kampf",
            "vor 41.0 s, 2.0 s nach der vorigen: 2 neue Zeilen (das Fenster zeigt 12), 1 eigene Treffer, 55.100 Schaden; DPS: 2.0 s Kampf und dieser Schaden gezählt",
            "    +55100 [Clock] received '55,100' damage. ‖ · 4512' EXP received",
            "0 neue Zeilen (das Fenster zeigt 12), keine eigenen Treffer; passt zu nichts im Bild davor",
            "12 neue Zeilen (das Fenster zeigt 12), 12 eigene Treffer, 648.066 Schaden; DPS: 3.4 s Kampf und dieser Schaden gezählt; erst über die Lesung davor wiedergefunden",
            "? [Clock] recievd '5S,OOO' darnaqe. ‖ -812 [Clock] inflicted '812' damage.",
            "Treffer kommen aus: keinem Fenster",
            "Chatfenster: [",
        ] {
            assert!(sheet.contains(want), "{want}\n{sheet}");
        }
        assert!(lines.len() <= grindwatch::diagreport::MAX_LINES - 20, "{} lines leave room for what the readers see", lines.len());
        let r = grindwatch::diagreport::DiagReport { install: "59f7a4baa8d5ae60f3b25f74e0cbfd10".into(), ..grindwatch::diagreport::DiagReport::new(grindwatch::diagreport::REASON_DPS, 2, (1280, 1024), &lines) };
        assert!(r.check().is_ok(), "the server takes it");
        // Once per run; and only the newest `HIT_LOG` reads are kept by the engine.
        c.dps_probed = true;
        assert!(!dps_probe_due(&c, 143.0));
    }

    /// SchwengelSchwinger (Priest, base level 70, 04.11.2026): alone in Clock Tower B2F his battle
    /// log's job EXP lines made the tracker count from the EXP messages, and on the highest level
    /// none of them was ever a base line: 0 kills in 45 minutes of looting. Each job line alone
    /// counts there now; with another character on its map whether it shares stays unknown, and
    /// the bars count as before.
    #[test]
    fn the_highest_level_counts_its_kills_from_job_lines() {
        let mut alone = hunting("SchwengelSchwinger");
        alone.max_level = true;
        let before = alone.kill_session;
        for t in 0..10 {
            alone.count_kills(100.0 + t as f64 * 5.0, KillInput { solo: true, exp_works: true, exp: &[], job: 1, est: 0, bar_total: Some(40), cover: 0.0 });
        }
        assert_eq!((alone.kill_source, alone.kill_session - before), (KillSource::OwnExp, 10));
        let mut below = hunting("SchwengelSchwinger");
        let before = below.kill_session;
        below.count_kills(100.0, KillInput { solo: true, exp_works: true, exp: &[(99.0, 1056)], job: 0, est: 0, bar_total: Some(40), cover: 0.0 });
        assert_eq!(below.kill_session - before, 1, "below it the base line is the kill");
        let mut with_others = hunting("SchwengelSchwinger");
        (with_others.max_level, with_others.partners) = (true, Some(Vec::new()));
        let before = with_others.kill_session;
        for t in 0..10 {
            with_others.count_kills(100.0 + t as f64 * 5.0, KillInput { solo: false, exp_works: true, exp: &[], job: 1, est: 0, bar_total: Some(40 + t), cover: 0.0 });
        }
        assert_eq!((with_others.kill_source, with_others.kill_session - before), (KillSource::Bars, 9), "the bars, one more each look but the first");
    }

    /// Thargod (Knight, level 70, 03.11.2026): 0 or 1 kill a quarter hour for hours, and the
    /// picture of farming without EXP never comes on the highest level. There ten minutes of
    /// autohunt without one monster hit by the kill thread's count send the picture, with how
    /// often and how fast the kill thread looked at the window; a monster hit meanwhile, or a
    /// character below the highest level, sends none of it.
    #[test]
    fn the_highest_level_without_a_kill_sends_one_picture() {
        let mut c = hunting("Thargod");
        c.max_level = true;
        for t in 0..=700 {
            c.exp_quiet.track(t as f64, true, 0, Some(40), false);
        }
        assert!(!exp_report_due(&c, 700.0), "no EXP comes there: nothing to explain");
        assert!(!kills_report_due(&c, 599.0));
        assert!(kills_report_due(&c, 700.0));
        let mut hit = hunting("Thargod");
        (hit.max_level, hit.exp_quiet, hit.bar_seen) = (true, c.exp_quiet, Some(41));
        assert!(!kills_report_due(&hit, 700.0), "the kill thread saw one hit");
        let mut low = hunting("Thargod");
        low.exp_quiet = c.exp_quiet;
        assert!(!kills_report_due(&low, 700.0), "below the highest level: the EXP picture's rules");
        let kills = killwatch::WinKills { first_look: Instant::now().checked_sub(Duration::from_secs(600)), looks: 900, look_ms: 480.0, ..Default::default() };
        let sheet = exp_report(&c, 2, 3, false, Some(&kills), 700.0).join("\n");
        for want in ["Char: Thargod", "Höchststufe: das Spiel gibt keine EXP-Zeilen", "Kill-Thread: Monster getroffen 0", "900 Blicke in 600 s (1.5 je Sekunde", "je Blick zuletzt 480 ms"] {
            assert!(sheet.contains(want), "{want}\n{sheet}");
        }
        let r = grindwatch::diagreport::DiagReport { install: "e4767c1762e464d69cbf7d564fa1f7f1".into(), ..grindwatch::diagreport::DiagReport::new(grindwatch::diagreport::REASON_KILLS, 2, (2648, 1412), &sheet.lines().map(String::from).collect::<Vec<_>>()) };
        assert!(r.check().is_ok(), "the server takes it");
        c.exp_quiet.sent = true;
        assert!(!kills_report_due(&c, 700.0), "once per run");
    }

    /// -Sandra- at 130 % (18.10.2026): two looks in a row that told her dark cave "100 %" took
    /// the stretch away, and nothing was read until the next look a minute later. Now the next
    /// look comes after `STRETCH_UNREAD` seconds while the readers have not found the HUD with
    /// the stretch taken, a minute only once they have; a loading screen or fade right after the
    /// HUD was read is not looked at, one that lasts may hide a wrong stretch and is.
    #[test]
    fn the_ui_scaling_is_looked_at_again_soon_while_nothing_is_read() {
        let mut c = Client::new(7);
        assert_eq!(stretch_holds_for(&c), STRETCH_UNREAD, "nothing read yet");
        c.hud_at = 100.0;
        assert_eq!(stretch_holds_for(&c), STRETCH_HOLDS);
        c.stretch_since = 120.0;
        assert_eq!(stretch_holds_for(&c), STRETCH_UNREAD, "a new verdict, nothing read with it yet");
        c.hud_at = 125.0;
        assert_eq!(stretch_holds_for(&c), STRETCH_HOLDS);
        assert!(!stretch_look_waits(&c, 130.0), "the game to be seen");
        c.loading = true;
        assert!(stretch_look_waits(&c, 130.0));
        assert!(!stretch_look_waits(&c, 125.0 + STRETCH_LOADING));
        c.stretch_since = 126.0;
        assert!(!stretch_look_waits(&c, 130.0), "nothing read with the stretch taken");
    }

    /// The operator's seven clients at 100 % (02.12.2026, the classic look, Clock Tower B4F): a
    /// dark picture told "110 %" now and then, it was taken at once, nothing read any more and the
    /// character was "nicht mehr im Spiel" for 5 to 50 s, 44 times that day with a message. A
    /// stretch where none was waits for a second look of the same setting while the name was read
    /// lately; taken so, a lobby picture does not count until the readers read with it, and for
    /// `STRETCH_UNPROVEN` seconds at most. A client whose name never read takes it at once.
    #[test]
    fn a_new_ui_scaling_waits_while_the_name_reads_and_hides_no_lobby() {
        use grindwatch::uiscale::Stretch;
        let s = Stretch { inner: (1746, 1309), outer: (1920, 1440), steps: (32, 32) };
        assert!(!stretch_in_doubt(&Client::new(1), 10.0), "never read: at once");
        let read = Client { read_at: 100.0, ..Client::new(1) };
        assert!(stretch_in_doubt(&read, 105.0));
        assert!(!stretch_in_doubt(&read, 100.0 + STRETCH_DOUBT), "not read for a while");
        assert!(!stretch_in_doubt(&Client { stretch: Some(s), read_at: 100.0, ..Client::new(1) }, 105.0), "another change: two looks anyway");
        assert!(same_setting(s, Stretch { inner: (1747, 1310), steps: (64, 32), ..s }), "height and steps wobble");
        assert!(!same_setting(s, Stretch { inner: (1640, 1230), ..s }));
        assert!(!same_setting(s, Stretch { outer: (1920, 1080), ..s }));

        let taken = |read_at: f64, hud_at: f64, doubt: bool| Client { stretch: Some(s), stretch_since: 110.0, stretch_doubt: doubt, read_at, hud_at, ..Client::new(1) };
        assert!(stretch_unproven(&taken(100.0, 100.0, true), 112.0));
        assert!(!stretch_unproven(&taken(100.0, 100.0, true), 110.0 + STRETCH_UNPROVEN), "not forever");
        assert!(!stretch_unproven(&taken(100.0, 111.0, true), 112.0), "the HUD read with it");
        assert!(!stretch_unproven(&taken(111.0, 100.0, true), 112.0), "the name read with it");
        assert!(!stretch_unproven(&taken(100.0, 100.0, false), 112.0), "taken at once: a client just found");
        assert!(!stretch_unproven(&Client { stretch: None, ..taken(100.0, 100.0, true) }, 112.0));
    }

    /// Thargod (03.11.2026, 3840 x 2048 at 145 %, the classic look): his picture told the
    /// setting only after 100 s in the game, counted "Lobby-Bild" until then, while his other two
    /// clients had been read at 145 % for minutes. A window whose pixels tell no stretch and whose
    /// name is not read takes over the stretch of another window of the same size that the
    /// readers read a name with; never one of another size, one nothing was read with yet, one
    /// taken over itself, nor while its own name is read 1:1 or right after it was found; and not
    /// again for a while after one taken over let the readers read nothing. A HUD seen in the
    /// picture as it came does not hold it back (after the start at 22:29 his corner checks took
    /// it for the game, and for four minutes nothing was taken over). Taken over, it stays while
    /// the readers read the name with it, whatever the pixels alone say.
    #[test]
    fn a_window_takes_over_the_ui_scaling_of_the_others() {
        use grindwatch::uiscale::Stretch;
        let s = Stretch { inner: (2648, 1412), outer: (3840, 2048), steps: (32, 32) };
        let (big, id) = ((3840, 2048), 2isize);
        let read_with = |read_at: f64, stretch_borrowed: bool| Client { stretch: Some(s), stretch_since: 10.0, read_at, stretch_borrowed, ..Client::new(id) };
        let other = read_with(12.0, false);
        let at = |c: &Client, o: &Client, outer: (u32, u32), now: f64| borrowed_stretch(c, outer, [(&id, o)], now);
        let c = Client::new(1);
        assert_eq!(at(&c, &other, big, 20.0), Some((s, id)));
        assert_eq!(at(&Client { first_seen: 10.0, ..Client::new(1) }, &other, big, 20.0), None, "just found: its own pixels first");
        assert_eq!(at(&c, &other, (1920, 1080), 20.0), None, "another size");
        assert_eq!(at(&Client { read_at: 18.0, ..Client::new(1) }, &other, big, 20.0), None, "its name read 1:1");
        assert_eq!(at(&Client { hud_at: 19.0, ..Client::new(1) }, &other, big, 20.0), Some((s, id)), "a HUD in the picture as it came, the name unread");
        let hud_only = Client { stretch: Some(s), stretch_since: 10.0, hud_at: 12.0, ..Client::new(id) };
        assert_eq!(at(&c, &hud_only, big, 20.0), None, "the other's HUD seen, its name not read");
        assert_eq!(at(&Client { stretch: Some(s), ..Client::new(1) }, &other, big, 20.0), None, "a stretch of its own");
        assert_eq!(at(&Client { stretch_borrow_at: 140.0, ..Client::new(1) }, &other, big, 20.0), None, "one taken over did not help");
        assert_eq!(at(&Client { stretch_borrow_at: 140.0, ..Client::new(1) }, &other, big, 140.0), Some((s, id)));
        assert_eq!(at(&c, &read_with(9.0, false), big, 20.0), None, "nothing read with it yet");
        assert_eq!(at(&c, &read_with(12.0, true), big, 20.0), None, "taken over itself");
        assert_eq!(at(&c, &Client::new(id), big, 20.0), None, "the other at 100 %");

        let taken = |read_at: f64, stretch_borrowed: bool| Client { stretch: Some(s), stretch_borrowed, stretch_since: 20.0, read_at, ..Client::new(1) };
        assert!(!borrowed_holds(&taken(0.0, true), 30.0), "nothing read with it yet");
        assert!(borrowed_holds(&taken(25.0, true), 30.0));
        assert!(!borrowed_holds(&taken(25.0, true), 25.0 + STRETCH_UNREAD), "the name not read for a while");
        assert!(!borrowed_holds(&taken(25.0, false), 30.0), "told by its own pixels: they decide");
        assert!(!borrowed_holds(&Client { hud_at: 29.0, ..taken(0.0, true) }, 30.0), "a HUD seen, the name never read with it");
    }

    /// Helly, 17.10.2026: his game's UI scaling at 130 %, not one name was read and no picture
    /// came. Now a client whose game stretches its picture (told by the pixels, `uiscale`) sends,
    /// once per run and after `DISPLAY_AFTER_SECS`, pieces of the picture as the game drew it, with
    /// the scaling found and whether its name was read; a game at 100 % sends nothing, whatever
    /// DPI Windows tells it (the user's clients get 144 and draw 1:1).
    #[test]
    fn a_game_with_its_ui_scaling_on_sends_pieces_of_its_picture() {
        grindwatch::skip_without_fixtures!();
        let frame = load_png_rgba(&grindwatch::testdata::path().join("uiskalierung_117.png")).unwrap();
        let stretch = grindwatch::uiscale::Stretch { inner: (1640, 1230), outer: (1920, 1440), steps: (32, 32) };
        let told = display::WindowState { stretch: 1.0, exclusive_fullscreen: false, dpi: 144, monitor_dpi: 144 };
        let mut c = Client { first_seen: 0.0, ..Client::new(7) };
        assert!(!display_report_due(&c, Some(1.0), DISPLAY_AFTER_SECS + 1.0), "100 %, whatever Windows tells the game");
        assert!(display_report_due(&c, Some(1.17), DISPLAY_AFTER_SECS), "the strip wider, the scaling not told yet");
        c.stretch = Some(stretch);
        assert!(!display_report_due(&c, Some(1.0), DISPLAY_AFTER_SECS - 1.0), "time to read the name first");
        assert!(display_report_due(&c, Some(1.0), DISPLAY_AFTER_SECS));
        c.name = Some("OnlyAutoHunt".into());
        let mut r = display_report(&c, 3, 9, &frame, Some(1.0), Some(told), false, 120.0);
        assert_eq!((r.reason.as_str(), r.picture.as_str(), r.window), (marketreport::REASON_DISPLAY, marketreport::PICTURE_UI, (1920, 1440)));
        let state = r.state.join("\n");
        for want in ["Client 3 von 9: Name gelesen (OnlyAutoHunt)", "UI-Skalierung des Spiels erkannt: 117 % (es zeichnet 1640 x 1230)", "100 % der normalen Breite", "144 DPI (150 %, sagt nichts", "streckt das Bild nicht"] {
            assert!(state.contains(want), "{want}\n{state}");
        }
        assert_eq!(r.log, vec!["Keine Zeilen im Namensprotokoll".to_string()]);
        r.install = "c84894c6e5c8b6e9392148439bd11d84".into();
        let png = r.check().unwrap();
        assert!(png.len() <= marketreport::MAX_PICTURE);
        // The top left corner first, at the pixels as the game drew them.
        let pic = grindwatch::imageops::load_png_rgba_bytes(&png).unwrap();
        assert!(pic.w >= 440 && pic.h >= 200 + 6 + 32, "{} x {}", pic.w, pic.h);
        let (a, b) = (pic.px(100, 50), frame.px(100, 50));
        assert!(a == b || a[..3] == [b[0] & 0xF8, b[1] & 0xF8, b[2] & 0xF8], "{a:?} {b:?}");
        // Read from the screen: the words only.
        let bare = display_report(&c, 3, 9, &frame, Some(1.0), Some(told), true, 120.0);
        assert!(bare.png.is_empty() && bare.picture.is_empty());
        assert_eq!(bare.log.last().map(String::as_str), Some(SCREEN_NO_PICTURE));
        c.display_reported = true;
        assert!(!display_report_due(&c, Some(1.0), 600.0), "once per run");
    }

    /// The minimap's picture may still show the map left right after the warp: one such read of
    /// the old map ends nothing, one read of its name box does. Another character in the window
    /// takes nothing of the one before.
    #[test]
    fn only_the_name_box_ends_the_doubt_with_one_read() {
        let mut c = hunting("Pew");
        c.loading_seen(100.0, true);
        c.map_reads.push_back("Nordfeld Cave 2F".into());
        assert!(!doubt_settles(&c, false, true));
        assert!(doubt_settles(&c, false, false));
        assert!(doubt_settles(&c, true, true), "two reads confirm it either way");
        c.forget_scene();
        assert!(c.doubt.is_none(), "another character: what waited was the one before's");
    }

    /// While the map is in doubt the weight log learns nothing: the gain may be another map's.
    #[test]
    fn weight_learns_nothing_on_a_map_in_doubt() {
        let mut c = hunting("Pew");
        let mut log = WeightLog::default();
        c.loading_seen(20.0, true);
        let (learnt, _) = c.track_weight(30.0, 1520, 2650, Some(1500), false, None, &mut log);
        assert_eq!(learnt, None);
        assert_eq!(c.weight_prev.as_ref().map(|w| w.2.clone()), Some(None), "the next step starts without a map");
        let mut d = hunting("Pew");
        let (learnt, _) = d.track_weight(30.0, 1520, 2650, Some(1500), false, None, &mut log);
        assert!(learnt.is_some(), "the same step on a sure map is learnt");
    }

    /// Rows read after the warp to the market, while its name was not confirmed yet, go out with
    /// it (16.10.2026 22:27: 8 rows of three stores were dropped "for another map"); rows read
    /// before a warp whose loading screen no scan saw are still dropped.
    #[test]
    fn rows_read_after_a_warp_wait_for_the_new_map() {
        let row = |item: &str| grindwatch::market::Observation {
            item: item.into(),
            price: 20000,
            amount: None,
            kind: grindwatch::market::StoreKind::Vending,
            map: None,
            server: None,
            shop: None,
            merchant: Some("Deal_with_Chipi".into()),
            affixes: Vec::new(),
            cards: Vec::new(),
            source: String::new(),
            checked: false,
            enchants: None,
            slots: None,
            pos: None,
            seen_at: 0,
            reader: None,
        };
        let mut c = hunting("JustSage");
        c.loading_seen(100.0, true);
        c.market_held.add([row("Elunium"), row("Oridecon")], 103.0);
        c.other_map_confirmed();
        assert_eq!(c.market_held.len(), 2, "read after the loading screen: on the new map");
        assert!(c.market_drops.is_empty());
        // No loading screen seen: only what was read since the first read of the new map.
        let mut d = hunting("JustSage");
        d.market_held.add([row("Steel")], 90.0);
        d.held_from = Some(95.0);
        d.market_held.add([row("Elunium")], 96.0);
        d.other_map_confirmed();
        assert_eq!(d.market_held.len(), 1);
        assert_eq!(d.market_drops.len(), 1);
        // Nothing known about when: all of it goes, as before.
        let mut e = hunting("JustSage");
        e.market_held.add([row("Steel")], 90.0);
        e.other_map_confirmed();
        assert!(e.market_held.is_empty());
    }

    /// The report's clock starts with a store read, not with an item window of the own gear or
    /// the Shop Search (16.10.2026 19:14: the own tracker reported its Hill Patrol Boots in
    /// Nordfeld Cave 2F); the Shop Search's many lines leave room for the store's.
    #[test]
    fn the_market_report_waits_for_a_store() {
        let mut c = hunting("JustSage");
        let window = "Item-Fenster: Hill Patrol Boots, Affixe: FLEE +15, kein Shop offen, nicht zugeordnet".to_string();
        c.keep_market_notes(&[window], "16.10. 19:11:18", "Nordfeld Cave 2F", 10.0);
        let search = |i: u32| format!("Shop-Suche (Verkauf): {i} Zeilen gelesen");
        for i in 0..30 {
            c.keep_market_notes(&[search(i)], "16.10. 19:25:13", "", 20.0 + i as f64);
        }
        assert_eq!(c.market_since, None);
        c.keep_market_notes(&["Verkaufsstand: Händler Marty (Pixel), 3 Zeilen, 0 neu".to_string()], "16.10. 19:25:34", "", 60.0);
        c.keep_market_notes(&["Map nicht frisch gelesen: 23 Zeilen warten auf sie".to_string()], "16.10. 19:25:55", "", 61.0);
        assert_eq!(c.market_since, Some(60.0));
        let lines: Vec<&String> = c.market_lines.iter().collect();
        assert_eq!(lines.iter().filter(|l| l.contains("Shop-Suche")).count(), marketreport::SEARCH_LINES);
        assert!(lines[1].ends_with(&search(10)), "the oldest search lines went: {lines:?}");
        assert!(lines[0].contains("Hill Patrol Boots") && lines.last().unwrap().contains("23 Zeilen warten"));
    }

    /// 17.10.2026: a player logged his merchant into his hunter's window, the merchant's name was
    /// read once, and the store windows over the character window kept the switch from being
    /// confirmed; the market reading skipped the window for every one of 200 stores. A switch
    /// still open reads the stores; a lobby screen and the header after one do not.
    #[test]
    fn a_name_switch_still_open_keeps_the_market_reading() {
        let mut c = hunting("Kasuu");
        assert_eq!(c.market_skip(), None);
        c.observe_name(Some(80), "Kasumerchant".into(), false, 100.0);
        assert!(c.switch.is_some(), "the new name waits to be confirmed");
        assert_eq!(c.market_skip(), None);
        c.loading = true;
        assert_eq!(c.market_skip(), Some(LOADING_OFF));
        c.loading = false;
        c.lobby_step(200.0, Seen::Lobby);
        assert!(c.confirm);
        assert!(c.market_skip().is_some(), "after a lobby screen the header comes first");
    }

    #[test]
    fn another_character_after_the_lobby_is_taken_at_once() {
        let mut book = book();
        // A confirmed character: one read.
        let mut c = hunting("JustSage");
        c.lobby_step(100.0, Seen::Lobby);
        c.lobby_step(200.0, Seen::Hud);
        assert!(read(&mut c, &mut book, 85, "Goldpiggies", 201.0));
        assert_eq!((c.name.as_deref(), c.level, c.confirm), (Some("Goldpiggies"), Some(85), false));
        // Nothing of the one before: its map (no death by "changing" into a town), weight,
        // kills and loot.
        assert_eq!((c.map.clone(), c.map_reads.len(), c.weight, c.weight_prev.is_some()), (None, 0, None, false));
        assert_eq!((c.kill_session, c.stats.loot_zeny, c.bar_seen), (0, 0, None));
        // A name nobody knows has to be confirmed first; a slip in between starts over.
        let mut d = hunting("JustSage");
        d.lobby_step(100.0, Seen::Lobby);
        d.lobby_step(200.0, Seen::Hud);
        for t in [201.0, 203.0, 205.0] {
            assert!(!read(&mut d, &mut book, 40, "Newbie", t));
        }
        assert!(!read(&mut d, &mut book, 40, "Newbie2", 207.0));
        for t in [209.0, 211.0, 213.0, 215.0, 217.0] {
            assert!(!read(&mut d, &mut book, 40, "Newbie", t));
        }
        assert_eq!(d.name.as_deref(), Some("JustSage"));
        assert!(d.confirm, "still nothing counted");
        assert!(read(&mut d, &mut book, 40, "Newbie", 219.0));
        assert_eq!(d.name.as_deref(), Some("Newbie"));
        assert!(book.contains("Newbie") && !book.contains("Newbie2"));
        // In the game, without a lobby screen before, a confirmed name still needs three reads.
        let mut e = hunting("JustSage");
        assert!(!read(&mut e, &mut book, 85, "Goldpiggies", 10.0));
        assert!(!read(&mut e, &mut book, 85, "Goldpiggies", 16.0));
        assert!(read(&mut e, &mut book, 85, "Goldpiggies", 22.0));
        assert_eq!(e.map, None, "the map of the one before is forgotten here too");
    }

    // Replays of hunts through the EXP pipeline ------------------------------------------------

    /// The battle log in a window of its own, four lines tall, as on the user's party clients.
    const LOG4: grindwatch::chatwins::Rect = (16, 1036, 286, 62);
    const LEN: u32 = 421;
    const T0: i64 = 1_792_000_000;

    /// One look at a replayed hunt: when, EXP/h shown and the game's over the last 15 minutes,
    /// "Level-Up in", and the base EXP the game still needed for the level.
    struct Look {
        t: f64,
        /// The lines as read (`chat_rate`), and EXP/h as shown (`exp_rate`: sized by the bar).
        lines: Option<f64>,
        shown: Option<f64>,
        truth: f64,
        eta: Option<LevelEta>,
        left: f64,
    }

    /// A hunt replayed through the engine's EXP pipeline as `update_client` drives it, one tick
    /// every 0.75 s: the battle log's lines read by the chat windows' reader (`ChatWins`), the
    /// strip's Base fill as whole pixels of 421, the header's level 15 s behind the game, all into
    /// `Stats::tick_exp`, and what it counted into the level runs. The game's side: the kills of
    /// a party as a Poisson process, two lines each ("5970' EXP received", "'1134' Job EXP
    /// received"), the same monster again now and then; the truth is what the game gave.
    struct Replay {
        st: Stats,
        cw: ChatWins,
        parser: ExpParser,
        /// The game's table, the configured one (`base`), and the tracker's: the configured one
        /// with the levels it lacks as learnt from the battle log (`needs`), renewed every minute
        /// like the engine's.
        game: ExpTable,
        base: ExpTable,
        table: ExpTable,
        needs: grindwatch::needbook::NeedBook,
        /// The character's earlier hunts on the map (see `grindwatch::pace`).
        prior: Option<grindwatch::pace::Prior>,
        ptable: ExpTable,
        hunt_cfg: HuntConfig,
        log: Vec<String>,
        rng: u64,
        t: f64,
        next_scan: f64,
        /// Kills per second, the base EXP of the monsters, the chance of the same one again.
        per_s: f64,
        mobs: Vec<u64>,
        same: f64,
        mob: usize,
        /// The game: level, base EXP into it, (time, base EXP) of every kill, the level-ups.
        level: u32,
        exp: f64,
        kills: Vec<(f64, f64)>,
        level_ups: Vec<f64>,
        /// The fill drawn rounded up (else down) to whole pixels; the chat window over the Base
        /// bar from this pixel on.
        ceil: bool,
        cover: Option<u32>,
        runs: grindwatch::levelrun::LevelRuns,
        done: Vec<grindwatch::levelrun::Done>,
    }

    /// The table before the patch of 12.11.2026 (2,500 for level 1, 1.2 times per level): the
    /// game the hunts recorded in October ran in.
    fn before_patch() -> ExpTable {
        let mut t = ExpTable::new();
        let mut exp = 2_500u64;
        for level in 1..=109u32 {
            t.insert(level, exp);
            exp = exp * 12 / 10 / 100 * 100;
        }
        t
    }

    impl Replay {
        fn new(seed: u64, level: u32, frac: f64, per_s: f64, mobs: &[u64], same: f64) -> Self {
            Self::with_game(grindwatch::exptable::default_base_table(), seed, level, frac, per_s, mobs, same)
        }

        /// A hunt recorded before the patch of 12.11.2026: the game and the tracker on the table
        /// of then ([`before_patch`]).
        fn before_patch(seed: u64, level: u32, frac: f64, per_s: f64, mobs: &[u64], same: f64) -> Self {
            let old = before_patch();
            let mut r = Self::with_game(old.clone(), seed, level, frac, per_s, mobs, same);
            r.base = old.clone();
            r.table = old;
            r
        }

        fn with_game(game: ExpTable, seed: u64, level: u32, frac: f64, per_s: f64, mobs: &[u64], same: f64) -> Self {
            let table = grindwatch::exptable::default_base_table();
            let exp = frac * need(&game, level).unwrap() as f64;
            let mut st = Stats::new(level);
            st.chat_since = Some(0.0);
            Self {
                st,
                cw: ChatWins::default(),
                parser: ExpParser::new(&grindwatch::parser::ParserConfig::default()).unwrap(),
                game,
                base: table.clone(),
                table,
                needs: Default::default(),
                prior: None,
                ptable: pct_table(),
                hunt_cfg: HuntConfig::default(),
                log: vec!["Welcome to Ragnarok Zero".to_string(); 4],
                rng: seed,
                t: 0.0,
                next_scan: 0.0,
                per_s,
                mobs: mobs.to_vec(),
                same,
                mob: 0,
                level,
                exp,
                kills: Vec::new(),
                level_ups: Vec::new(),
                ceil: false,
                cover: None,
                runs: Default::default(),
                done: Vec::new(),
            }
        }

        fn rand(&mut self) -> f64 {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            (self.rng >> 11) as f64 / (1u64 << 53) as f64
        }

        fn poisson(&mut self, mean: f64) -> u32 {
            let (limit, mut p, mut n) = ((-mean).exp(), 1.0, 0);
            loop {
                p *= self.rand();
                if p <= limit {
                    return n;
                }
                n += 1;
            }
        }

        fn need(&self) -> f64 {
            need(&self.game, self.level).unwrap() as f64
        }

        /// What the strip shows now.
        fn bars(&self) -> Bars {
            let f = self.exp / self.need() * LEN as f64;
            let px = (if self.ceil { f.ceil() } else { f.floor() }).min(LEN as f64) as u32;
            let visible = self.cover.unwrap_or(LEN).min(LEN);
            let filled = px.min(visible);
            let base = (filled < visible || visible + 3 >= LEN).then(|| filled as f64 / LEN as f64);
            Bars { base, job: None, len: LEN, consistent: true, base_px: (filled, visible), job_px: (0, 0) }
        }

        /// The level the header shows: the game's, 15 s after a level-up.
        fn header(&self) -> u32 {
            self.level - self.level_ups.last().is_some_and(|u| self.t - u < 15.0) as u32
        }

        fn tick(&mut self) {
            use std::hash::{Hash, Hasher};
            self.t += 0.75;
            let now = self.t;
            for _ in 0..self.poisson(self.per_s * 0.75) {
                if self.rand() >= self.same {
                    self.mob = (self.mob + 1 + (self.rand() * 3.0) as usize) % self.mobs.len();
                }
                let b = self.mobs[self.mob];
                self.log.push(format!("{b}' EXP received"));
                self.log.push(format!("'{}' Job EXP received", b * 19 / 100));
                self.kills.push((now, b as f64));
                self.exp += b as f64;
                if self.exp >= self.need() {
                    self.exp -= self.need();
                    self.level += 1;
                    self.level_ups.push(now);
                }
            }
            if self.log.len() > 40 {
                self.log.drain(..self.log.len() - 40);
            }
            if now >= self.next_scan {
                self.cw.scan(now, &[LOG4], |_| None);
                self.next_scan = now + 6.75;
            }
            for i in self.cw.due(now) {
                let plan = self.cw.plan(i, now);
                let n = grindwatch::chatbox::line_slots(plan.rect.3).min(plan.slots as usize);
                let mut lines = self.log[self.log.len().saturating_sub(n)..].to_vec();
                lines.resize(n, String::new());
                let mut h = std::collections::hash_map::DefaultHasher::new();
                lines.hash(&mut h);
                if self.cw.want_ocr(i, h.finish(), now).is_some() {
                    self.cw.take(i, now, lines, &self.parser);
                }
            }
            let tick = self.cw.settle(now);
            let (raw, out) = tick.exp.map_or((None, None), |(r, o)| (Some(r), Some(o)));
            let (header, bars) = (self.header(), self.bars());
            self.st.level = header;
            let setup = ExpSetup { parser: &self.parser, table: &self.table, ptable: &self.ptable, hunt_cfg: &self.hunt_cfg, idle_secs: 300.0, tolerance_pct: 3.0 };
            let slots = self.cw.exp_window().map(|w| w.slots());
            let d = self.st.tick_exp(now, Some(bars), raw.as_deref().zip(out), slots, &setup);
            if let Some(done) = self.runs.feed("Khabib", Some(header), now, T0 + now as i64, &d, &self.table) {
                self.done.push(done);
            }
            if let Some((lv, lines, frac)) = d.stretch {
                self.needs.add(lv, "Khabib", lines, frac, T0 + now as i64);
            }
            if (now / 60.0).floor() != ((now - 0.75) / 60.0).floor() {
                self.table = self.needs.complete(&self.base);
            }
        }

        /// "Level-Up in" now, as `view` makes it, with the history (`prior`) or without.
        fn eta(&self, prior: Option<&grindwatch::pace::Prior>) -> Option<LevelEta> {
            let lines_live = self.st.rt.session.lines > 0;
            let rate = if lines_live { self.st.chat_rate(self.t) } else { None };
            self.st.level_eta(self.t, &self.table, lines_live, rate, 3.0, prior)
        }

        /// Runs until `until`, looking every minute.
        fn run(&mut self, until: f64) -> Vec<Look> {
            let mut out = Vec::new();
            let mut next = self.t + 60.0;
            while self.t < until {
                self.tick();
                if self.t >= next {
                    next += 60.0;
                    let truth = self.kills.iter().filter(|k| k.0 > self.t - RATE_WINDOW).map(|k| k.1).sum::<f64>() / RATE_WINDOW * 3600.0;
                    let eta = self.eta(self.prior.as_ref());
                    out.push(Look { t: self.t, lines: self.st.chat_rate(self.t), shown: self.st.exp_rate(self.t), truth, eta, left: self.need() - self.exp });
                }
            }
            out
        }

        /// Seconds from `t` to the game's next level-up.
        fn until_level(&self, t: f64) -> Option<f64> {
            self.level_ups.iter().find(|u| **u > t).map(|u| u - t)
        }
    }

    #[test]
    fn a_replayed_party_hunt_through_two_level_ups_meets_the_truth() {
        // The user's party (a kill every 1.9 s, four monsters of about 5,950 base EXP, the same
        // one again in two of five kills: 11.4 M EXP per hour) with a battle log of four lines
        // that keeps up with about half of the kills. Level 54 from 55 %, all of level 55, into
        // 56: 5.7 hours (on the table before the patch of 12.11.2026). Once with the fill drawn
        // rounded down and in sight all the time, once rounded up and under the chat window for
        // the last 30 % of each level.
        for (ceil, cover) in [(false, None), (true, Some(295))] {
            let mut r = Replay::before_patch(0x9e37_79b9_7f4a_7c15, 54, 0.55, 0.53, &[5970, 5917, 6044, 5885], 0.4);
            (r.ceil, r.cover) = (ceil, cover);
            let looks = r.run(5.7 * 3600.0);
            assert_eq!((r.level, r.level_ups.len()), (56, 2));
            // The lines alone show what the battle log read (and the repeats estimated from the
            // monsters dying), never more than the game gave: about three quarters.
            let errs = |f: fn(&Look) -> Option<f64>| -> Vec<f64> { looks.iter().filter(|l| l.t >= 1800.0).filter_map(|l| Some(f(l)? / l.truth - 1.0)).collect() };
            let stats = |e: &[f64]| (e.iter().sum::<f64>() / e.len() as f64, e.iter().fold(f64::MIN, |m, x| m.max(*x)), e.iter().fold(f64::MAX, |m, x| m.min(*x)));
            let (mean, max, _) = stats(&errs(|l| l.lines));
            eprintln!("Zeilen ({ceil}, {cover:?}): im Mittel {:+.1} %, höchstens {:+.1} % gegen das Spiel", mean * 100.0, max * 100.0);
            assert!(max < 0.02 && mean < -0.05, "{mean} {max}");
            // EXP/h as shown: the lines sized by the bar through the EXP table, within a few per
            // cent of the game in the mean. The 15 minutes against the hour behind the factor
            // swing with the kills, both ways.
            let shown = errs(|l| l.shown);
            let (mean, max, min) = stats(&shown);
            let abs = shown.iter().map(|e| e.abs()).sum::<f64>() / shown.len() as f64;
            eprintln!("EXP/h ({ceil}, {cover:?}): {} Blicke, im Mittel {:+.1} % ({:.1} % daneben), {:+.1} bis {:+.1} % gegen das Spiel", shown.len(), mean * 100.0, abs * 100.0, min * 100.0, max * 100.0);
            assert!(mean.abs() < 0.02 && abs < 0.04 && max < 0.1 && min > -0.1, "{mean} {abs} {min} {max}");
            // "Level-Up in" against the time the level really took, from the first half hour on:
            // more than 20 minutes ahead within 10 % in the mean and 25 % at most (the pace of
            // the hour behind against the kills to come); nearer, the truth within the range,
            // give or take 25 % of the pace.
            let (mut far, mut near_out) = (Vec::new(), 0);
            for l in looks.iter().filter(|l| l.t >= 1800.0) {
                let (Some(e), Some(real)) = (&l.eta, r.until_level(l.t)) else { continue };
                if real > 1200.0 {
                    far.push(e.secs / real - 1.0);
                } else if real < e.lo * 0.75 || real > e.hi * 1.25 {
                    near_out += 1;
                    eprintln!("t {:.0}: Level in {real:.0} s, angezeigt {:.0} s ({:.0}..{:.0}), {}", l.t, e.secs, e.lo, e.hi, e.basis());
                }
            }
            let mean = far.iter().map(|e| e.abs()).sum::<f64>() / far.len() as f64;
            let max = far.iter().fold(0.0f64, |m, e| m.max(e.abs()));
            eprintln!("Level-Up in ({ceil}, {cover:?}): {} Blicke über 20 min, im Mittel {:.1} %, höchstens {:.1} % daneben", far.len(), mean * 100.0, max * 100.0);
            assert!(mean < 0.10 && max < 0.25, "{mean} {max}");
            assert_eq!(near_out, 0);
            // The level seen from start to end against the table: what EXP/h counted for it is
            // exactly the lines added up, read and estimated; the bar knows the rest.
            let done = r.done.iter().find(|d| d.run.level == 55).expect("Level 55 ganz gesehen");
            let dev = done.deviation().unwrap();
            eprintln!("Level 55 ({ceil}, {cover:?}): gezählt {:+.2} %, Kampflog gelesen {:.0} %, Balken {:+.2} %, verdeckt {:.1} h", dev * 100.0, done.run.read / done.need.unwrap() as f64 * 100.0, done.bar_deviation().unwrap() * 100.0, done.run.covered / 3600.0);
            assert!(done.complete() && done.checked(), "{done:?}");
            assert!((done.run.counted - done.run.read - done.run.estimated).abs() < 1.0, "{done:?}");
            assert!(done.bar_deviation().unwrap().abs() < 0.03, "{done:?}");
            assert!(done.run.read < 0.9 * done.need.unwrap() as f64, "der Kampflog zeigt nur einen Teil");
            assert_eq!(done.run.covered > 0.0, cover.is_some());
            // The battle log shows three quarters per bar pixel: the table is not confirmed by
            // it, and not contradicted.
            match r.needs.check(55, &r.base) {
                Some(grindwatch::needbook::Check::Unconfirmed { dev, .. }) => assert!(dev < -0.1 && dev > -0.4, "{dev}"),
                c => panic!("{c:?}"),
            }
        }
    }

    #[test]
    fn the_last_pixel_of_a_slow_level_is_a_range_not_a_time() {
        // Khabib_Normagomedov on 15.10.2026: level 67, where a pixel of the strip is 938,000 EXP;
        // the party at 7.2 M EXP per hour (112 kills in 15 minutes), eight minutes a pixel. At
        // 18:15:45 "Level-Up in 6 min" (6.4 minutes), the level came after 14.3. With the fill
        // drawn rounded up, 1.75 pixels of EXP left show as one: the time by the strip is half
        // the real one, and nothing the tracker reads can tell it better. (The table before the
        // patch of 12.11.2026: level 67 needs 159 M since, a pixel 378,000.)
        let need67 = need(&before_patch(), 67).unwrap() as f64;
        let px = need67 / LEN as f64;
        let mut r = Replay::before_patch(0x2545_f491_4f6c_dd1d, 67, (LEN as f64 - 10.0) / LEN as f64, 0.125, &[15_900, 16_100, 16_000, 15_950], 0.4);
        r.ceil = true;
        let looks = r.run(5400.0);
        let up = r.level_ups[0];
        let l = looks.iter().find(|l| l.left <= 1.8 * px && l.t < up).expect("ein Blick 1,8 Pixel vor dem Level");
        let e = l.eta.clone().unwrap();
        let real = up - l.t;
        eprintln!("{:.2} px übrig: Level in {:.1} min, gerechnet {:.1} min, Spanne {:.1} bis {:.1} min, {}", l.left / px, real / 60.0, e.secs / 60.0, e.lo / 60.0, e.hi / 60.0, e.basis());
        // The time by the strip, as the tracker showed it: far too short.
        assert!(e.secs < 0.65 * real, "{} {}", e.secs, real);
        assert_eq!(e.fill, "Füllung 420/421 px");
        assert!(e.pace.contains(" min Jagdzeit dieser Sitzung (7,"), "{}", e.pace);
        // Now the range: from now to two pixels' EXP, which holds the real time; too wide for one
        // time, so it shows as "< 16 min" and is not noted as a forecast to judge.
        assert!(e.wide() && e.lo < 60.0, "{e:?}");
        assert!(real <= e.hi, "{real} {}", e.hi);
        // The tracker's rate is the game's within a few per cent: the pace was not the problem.
        let rate = need67 / LEN as f64 / (e.hi - e.secs) * 3600.0;
        assert!((rate / 7_200_000.0 - 1.0).abs() < 0.08, "{rate}");
        // With nine pixels left the same pixel is a ninth: one time, no range. (At level 67 the
        // range shows from about 50 minutes before the level on, as "≈".)
        let early = looks.iter().find(|l| l.t >= 300.0).and_then(|l| l.eta.clone()).unwrap();
        assert!(!early.wide() && early.secs > 3600.0, "{early:?}");
        // Under the chat window the carried fill knows the EXP left no better: a range too.
        let mut r = Replay::before_patch(0x2545_f491_4f6c_dd1d, 67, (LEN as f64 - 10.0) / LEN as f64, 0.125, &[15_900, 16_100, 16_000, 15_950], 0.4);
        (r.ceil, r.cover) = (true, Some(LEN - 7));
        let looks = r.run(5400.0);
        let up = r.level_ups[0];
        let l = looks.iter().find(|l| l.left <= 1.8 * px && l.t < up).unwrap();
        let e = l.eta.clone().unwrap();
        let real = up - l.t;
        eprintln!("verdeckt, {:.2} px übrig: Level in {:.1} min, gerechnet {:.1} min, Spanne {:.1} bis {:.1} min, {}", l.left / px, real / 60.0, e.secs / 60.0, e.lo / 60.0, e.hi / 60.0, e.basis());
        assert!(e.fill.starts_with("Füllung verdeckt"), "{}", e.fill);
        assert!(e.wide() && e.lo <= real && real <= e.hi, "{e:?} {real}");
    }

    /// Khabib's quarter hours on Nordfeld Cave 2F at level 67 (15.10.2026, market `hunts`, M EXP
    /// per hour): his earlier hunts there.
    const KHABIB: [f64; 24] = [6.0, 5.4, 5.8, 4.4, 5.6, 6.8, 7.1, 6.6, 5.8, 6.9, 6.4, 6.1, 6.8, 5.8, 6.3, 6.6, 6.7, 6.6, 6.7, 6.9, 6.3, 6.5, 6.9, 8.5];

    fn khabib_history() -> grindwatch::pace::Prior {
        let mut log = grindwatch::pace::PaceLog::default();
        for (i, r) in KHABIB.iter().enumerate() {
            let p = grindwatch::mapshare::Piece { map: "Nordfeld Cave 2F".into(), level: Some(67), to: T0 - 86_400 + 900 * i as i64, exp_secs: 900.0, base_exp: r * 1e6 / 4.0, ..Default::default() };
            log.add("Khabib", &p);
        }
        log.prior("Khabib", "Nordfeld Cave 2F", 67).unwrap()
    }

    #[test]
    fn a_short_session_leans_on_the_earlier_hunts() {
        // The tracker restarted 20 minutes ago at level 67, 2.6 hours of EXP before the level.
        // The party's pace is his usual 6.4 M EXP per hour, but the first 20 minutes went a
        // third faster (a good spawn). By the session alone the level comes far too soon; with
        // his 24 quarter hours on the map before, close to when it comes, inside the range.
        let left0 = 16_500_000.0;
        let n67 = need(&grindwatch::exptable::default_base_table(), 67).unwrap() as f64;
        let history = khabib_history();
        let mobs = [15_900, 16_100, 16_000, 15_950, 16_050, 15_980, 16_020, 15_930];
        let mut r = Replay::new(0x1405_7b7e_f767_814f, 67, 1.0 - left0 / n67, 0.148, &mobs, 0.0);
        r.prior = Some(history.clone());
        r.run(1200.0);
        r.per_s = 0.111;
        let t = r.t;
        let alone = r.eta(None).unwrap();
        let both = r.eta(Some(&history)).unwrap();
        r.run(4.0 * 3600.0);
        let real = r.until_level(t).expect("Level-Up");
        eprintln!(
            "Level in {:.0} min; nur Sitzung {:.0} min, mit früherer Jagd {:.0} min ({:.0} bis {:.0}); {}",
            real / 60.0,
            alone.secs / 60.0,
            both.secs / 60.0,
            both.lo / 60.0,
            both.hi / 60.0,
            both.pace
        );
        assert!(alone.secs < 0.85 * real, "{} {real}", alone.secs);
        assert!((both.secs / real - 1.0).abs() < 0.12, "{} {real}", both.secs);
        assert!(both.spread && both.lo <= real && real <= both.hi, "{both:?} {real}");
        assert!(both.hi - both.lo < 0.5 * both.secs, "{both:?}");
        assert!(both.pace.contains("h frühere Jagd auf dieser Map (6,4 M, Lv. 67), diese zu 7"), "{}", both.pace);
        // Without the session's lines yet, the history alone.
        let st = Stats::new(67);
        assert!(st.level_eta(0.0, &r.table, false, None, 3.0, Some(&history)).is_none(), "ohne Balken kein Rest");
    }

    #[test]
    fn a_level_the_table_lacks_is_learnt_on_the_way() {
        // OnlySage at level 48, here taken out of the configured table (until 1.3.217 the table
        // began at 50; the game needs 12,362,400): alone, a kill every 5 s at 3,600 base EXP,
        // every line read. Before the battle log covered a fifth of the level there is no
        // "Level-Up in"; after it, the level's EXP is learnt and the forecast meets the truth.
        // (The table before the patch of 12.11.2026, as then.)
        let mobs = [3600, 3590, 3610, 3605, 3620, 3580, 3595, 3615];
        let mean = mobs.iter().sum::<u64>() as f64 / mobs.len() as f64;
        let mut r = Replay::before_patch(0x9e37_79b9_7f4a_7c15, 48, 0.02, 0.2, &mobs, 0.0);
        r.base.remove(&48);
        r.table = r.base.clone();
        let early = r.run(1800.0);
        assert!(early.iter().all(|l| l.eta.is_none()), "Lv 48 noch nicht gelernt");
        let looks = r.run(2.5 * 3600.0);
        let learnt = *r.table.get(&48).expect("Lv 48 gelernt") as f64;
        eprintln!("Lv 48 gelernt: {learnt:.0} ({:+.2} %)", (learnt / 12_362_400.0 - 1.0) * 100.0);
        assert!((learnt / 12_362_400.0 - 1.0).abs() < 0.01, "{learnt}");
        let l = looks.last().unwrap();
        let e = l.eta.clone().expect("Level-Up in");
        let real = l.left / (0.2 * mean);
        assert!((e.secs / real - 1.0).abs() < 0.1, "{} {real}", e.secs);
        assert!(matches!(r.needs.check(48, &r.base), Some(grindwatch::needbook::Check::Learned { .. })));
    }

    #[test]
    fn a_battle_log_that_keeps_up_confirms_the_table() {
        // Alone at level 52, a kill every 8 s: the four lines of the battle log show every one.
        // Two and a half hours give stretches over a fifth of the level, which confirm its entry.
        let mut r = Replay::new(0x2545_f491_4f6c_dd1d, 52, 0.1, 0.125, &[5800, 5790, 5810, 5805, 5820, 5780, 5795, 5815], 0.0);
        r.run(2.5 * 3600.0);
        match r.needs.check(52, &grindwatch::exptable::default_base_table()) {
            Some(grindwatch::needbook::Check::Confirmed { dev, frac, .. }) => assert!(dev.abs() < 0.01 && frac >= 0.1, "{dev} {frac}"),
            c => panic!("{c:?}"),
        }
        // With an entry 5 % too small it says so.
        let mut small = grindwatch::exptable::default_base_table();
        small.insert(52, need(&small, 52).unwrap() * 100 / 105);
        assert!(matches!(r.needs.check(52, &small), Some(grindwatch::needbook::Check::Contradicted { .. })));
    }
}
