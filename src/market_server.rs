//! The market server: runs inside the tracker on the one PC that collects the prices for
//! everyone ("Marktserver auf diesem PC betreiben"), keeps them in SQLite (`markt.sqlite`) and
//! answers a small JSON API. It listens on 127.0.0.1:8787 by default; a Cloudflare Tunnel (or
//! any reverse proxy) on the same PC makes it reachable from the internet (`docs/marktserver.md`).
//!
//! API (all JSON):
//! - `POST /api/v1/observations`: `{"install": "<id>", "client": "1.0.0", "observations": [...]}`
//!   (see [`crate::market::Observation`]), with the key in `X-Market-Key` when one is set. Every
//!   price is checked on its own (known item, price and amount in range, sensible time); the
//!   answer counts what was taken, what was a repeat and what was refused.
//! - `GET /api/v1/prices?item=Elunium`: median, lowest and highest price and count of the last
//!   24 hours and 7 days, the last sighting and its price, for vending shops and buying stores
//!   separately.
//! - `GET /api/v1/prices/batch?item=A&item=B`: the same for up to 100 items.
//! - `GET /api/v1/history?item=Elunium&days=30`: daily medians (UTC days).
//! - `GET /api/v1/items?q=elu`: item names with prices and what they go for (the best price of
//!   7 days and the price of the last sighting), all matches, the best first; without `q` every
//!   item, the one seen last first;
//!   with `variants=1` a piece of gear once per combination of cards and per set of options
//!   (`variant`, `cards`, `affixes`), its price only over the pieces alike; with `group=1` (the
//!   market page's view "Nach Item") one entry per item, a piece of gear with `variant_count`, how
//!   many entries it has with `variants=1`.
//! - `GET /api/v1/offers?item=Elunium&days=7`: the stores it was seen in lately (merchant, title
//!   of the store, kind, price, amount, map and where on it the store was read, last seen,
//!   options of the piece), newest first.
//! - `GET /api/v1/affixes?q=atk 30 crit 5&item=wand&days=30`: pieces whose options and cards
//!   meet every condition of `q` (see [`crate::affixquery`]: "matk demon" any amount, "atk 30"
//!   ATK +30 or more; without conditions: all pieces with options), of items whose name contains
//!   `item` (when given), newest first, with their item and store.
//! - `POST /api/v1/maps`: `{"install": "<id>", "client": "1.3.0", "server": null, "pieces": [...]}`
//!   (see [`crate::mapshare::Piece`]), the map values of the trackers that share them, with the
//!   key like prices. Each piece is checked on its own, implausible values are left out of it.
//! - `GET /api/v1/maps?days=30&level_min=&level_max=&solo=1&market=1&oc=0&own={…}`: the maps with
//!   the median Zeny/h (at NPC prices, and at the asking tracker's prices: own prices, market
//!   prices when `market=1`, NPC prices +24 % when `oc=1`; see `PriceBook::query`), weight/h,
//!   base EXP/h and kills/h per character, best first.
//! - `GET /api/v1/maps/detail?map=…`: the same for one map and what drops there per hour.
//! - `POST /api/v1/name-report`: a tracker whose character's name stays unreadable sends its
//!   name log and a picture of what it read (see [`crate::namereport`]), with the key like
//!   prices; kept in `namen-meldungen/` next to the database, at most 10 an hour per installation.
//! - `POST /api/v1/market-recording`: `{"install": "<id>", "client": "1.3.124", "records": [...]}`
//!   (see [`crate::marketrec::Sent`]), what the trackers' market reading looked at and made of it,
//!   with the key like prices; kept in `markt-aufnahmen/<install>/<day>/` next to the database as
//!   the test mode keeps a recording, so the replay and the balance of `examples/marktbilanz.rs`
//!   run on it. Bodies up to [`RECORDING_BODY`]; the oldest days go beyond [`RECORDINGS_CAP`].
//! - The debug data (name and market reports, records of the market reading, logs, diagnostic
//!   pictures) are taken only from installations the operator asks them of in
//!   `fehlersuche.json` next to the database (see [`crate::debugreq`]); the update line tells the
//!   tracker in `X-Grindwatch-Debug`. Unasked, they are refused the way older trackers drop them.
//! - The operator asks installations to update in `update-anfordern.json` next to the database
//!   (same form as `fehlersuche.json`); the update line tells the tracker in `X-Grindwatch-Update`,
//!   and from 1.3.280 it installs the tested version also with automatic updates off (see
//!   `crate::update`).
//! - The operator holds installations at their version in `update-sperre.json` next to the
//!   database (same form; see [`crate::updateblock`]): their update line hears of no release,
//!   no answer to them names the version on offer, and the check and the download page give them
//!   their own version (`held_release`, `held_answer`). They are not told.
//! - `GET /api/v1/health`.
//! - Not asked for but sent: every offer stored, changed or removed goes to the sites listed in
//!   `markt-weitergabe.json` next to the database (see [`crate::partnerfeed`], `docs/weitergabe.md`).
//! - `GET /api/v1/update`: the version players update to; `GET /api/v1/update/wait?have=1.3.85`:
//!   a tracker's update line, held until another version is on offer (see `wait_for_release`).
//! `prices`, `history` and `offers` take `variant=1` with `card=…` and `affix=…` (as often as the
//! piece has them) for the pieces alike of an entry of the search alone.
//! All take an optional `server=` (the server label of the prices). Every answer names the
//! version players can update to in `X-Grindwatch-Version` (none while nothing is on offer), so a
//! tracker hears of a release on its update line at once and with its next upload (see
//! `update::listen`, `update::hint`).
//!
//! Why a hand-written HTTP/1.1 server: the API is a handful of small requests, a tunnel or proxy
//! in front speaks plain HTTP/1.1 to it, and the whole thing stays inside the tracker's one exe
//! without an async runtime. Every connection gets one request and is closed; reads and writes
//! have timeouts, headers and bodies have size limits, and connections at a time are capped.
//!
//! Why SQLite (bundled, compiled into the exe): prices pile up for years, the questions are "by
//! item and time", and one file is easy to back up. A daily copy goes to `markt-sicherung/`.
//!
//! Nobody is identified: the server keeps the random installation id of the tracker that sent a
//! price (to remove a spammer's prices if it ever comes to that), never an IP address. Addresses
//! live only in memory for the rate limits; of an installation the operator holds at its version
//! the server keeps a salted mark of its addresses, not the addresses (`crate::updateblock`).

use crate::i18n::Lang;
use crate::loot::Prices;
use crate::mapshare::{self, CharTotals, MapDetail, MapItem, MapRank, MapUpload, Piece, RankingReply};
use crate::market::{self, canonical_item, daily_medians, day_date, day_of, stats, HistoryDay, ItemHit, KindStats, Observation, PriceInfo, StoreKind, Upload, UploadReply};
use crate::pricebook::PriceBook;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Largest request head.
const MAX_HEAD: usize = 16 * 1024;
/// The market reading's records (see `crate::marketrec::Sent`): their path, the largest body (a
/// store window's picture is up to a MB), records per minute and their MB per hour from one
/// installation, the most the folder keeps and for how many days.
pub const RECORDING_PATH: &str = "/api/v1/market-recording";
pub const RECORDING_BODY: usize = 4 << 20;
const RECORDINGS_PER_MIN: f64 = 60.0;
const RECORDING_MB_PER_HOUR: f64 = 300.0;
pub const RECORDINGS_CAP: u64 = 20 << 30;
pub const RECORDINGS_DAYS: i64 = 30;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Most items per batch price request.
const MAX_BATCH_ITEMS: usize = 100;
/// Items of a search, and of the list without one: every item the market has, this only keeps
/// the answer bounded (well under the 2 MB a tracker reads). It was 20: on 16.10.2026 the market
/// had 146 items and every tracker listed the 20 seen last, the rest only when searched by name,
/// and a search for "card" gave 20 of 64 cards.
const SEARCH_LIMIT: usize = 2000;
/// The search's entries with the pieces of gear split by cards and options (`Db::variants`): of
/// one item, of all, and how far back.
const VARIANTS_PER_ITEM: usize = 200;
const VARIANTS_LIMIT: usize = 3000;
const VARIANT_DAYS: i64 = 30;
/// Stores listed for one item, and pieces of a search by options: all of the days asked.
const OFFERS_LIMIT: usize = 500;
/// Daily copies of the database kept.
const BACKUPS: usize = 7;

/// The header with which the market page of the tracker that runs the server asks it (see
/// [`owner_key`]).
pub const OWNER_HEADER: &str = "X-Grindwatch-Owner";

/// A key made anew at every start of the tracker and never written anywhere: its own market
/// page sends it to its own server on this PC, and only a question with it is told who sent
/// each price (`Offer::reader` and `Offer::install`), to find out whose tracker reads what. A
/// question from the internet comes through the tunnel from this PC's address too, so the
/// address alone does not tell the operator.
pub fn owner_key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(market::new_install_id)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// Requests per minute from one address (every endpoint).
    pub requests_per_min: u32,
    /// Uploads per minute from one installation.
    pub uploads_per_min: u32,
    /// Prices per hour from one installation, and from one address.
    pub obs_per_hour_install: u32,
    pub obs_per_hour_ip: u32,
    /// Pieces of map values per hour from one installation (10 characters send about 40).
    pub pieces_per_hour_install: u32,
    /// Most prices in one upload, largest body, connections at a time.
    pub max_batch: usize,
    pub max_body: usize,
    pub max_conns: usize,
    /// Bytes a second of debug data from all asked trackers together (`debugreq::BUDGET`).
    pub debug_budget: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            requests_per_min: 120,
            uploads_per_min: 10,
            obs_per_hour_install: 3000,
            obs_per_hour_ip: 6000,
            pieces_per_hour_install: 1000,
            max_batch: 500,
            max_body: 512 * 1024,
            max_conns: 32,
            debug_budget: crate::debugreq::BUDGET,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub bind: String,
    pub db: PathBuf,
    /// Key uploads must carry in `X-Market-Key` (empty: none).
    pub key: String,
    pub limits: Limits,
    /// Where the daily copy goes (`None`: no copies).
    pub backup_dir: Option<PathBuf>,
    /// The version of the tracker this server runs in, and how long its window must have run
    /// before the same version on offer counts as tested here ([`Shared::tested`]).
    pub version: String,
    pub test_time: Duration,
    /// Told after every upload of prices that stored or completed rows (see [`OnStored`]).
    pub on_stored: Option<OnStored>,
    /// Told whenever the state of the feed to other sites changes (see `partnerfeed::Status`).
    pub on_feed: Option<crate::partnerfeed::OnStatus>,
}

impl Options {
    pub fn new(bind: &str, db: PathBuf, key: &str) -> Self {
        let backup_dir = db.parent().map(|p| p.join("markt-sicherung"));
        Self { bind: bind.trim().to_string(), db, key: key.to_string(), limits: Limits::default(), backup_dir, version: env!("CARGO_PKG_VERSION").to_string(), test_time: TEST_TIME, on_stored: None, on_feed: None }
    }
}

/// What the server tells the market page of its own PC once an upload is stored: how many prices
/// are new, and the items (lower case) whose offers changed. The page asks again then, instead of
/// at its next round (up to 1.3.138 the list half a minute, an open item two minutes, a search
/// typed never).
#[derive(Clone)]
pub struct OnStored(pub Arc<dyn Fn(u64, &[String]) + Send + Sync>);

impl std::fmt::Debug for OnStored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnStored")
    }
}

/// How long the window of the tracker on the server's PC must have run a release, without a
/// program error, before the trackers of the players with automatic updates take it at once (the
/// user on 2026-10-17, first "2min nachdem es bei mir im test gelaufen ist ohne probleme" in
/// 1.3.127, then "1min nachdem sie bei mir ohne fehler laufen"; before, they waited half an hour).
pub const TEST_TIME: Duration = Duration::from_secs(60);

/// The window's beats ([`window_alive`]) may pause this long and it still counts as running
/// (frames come every half second, a busy one may take a few).
const WINDOW_GAP: Duration = Duration::from_secs(10);

/// When the window of this process drew first and last ([`window_alive`]), in milliseconds since
/// `beat_base`; 0 for never.
static WINDOW_FIRST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WINDOW_LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn beat_base() -> Instant {
    static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

/// The tracker's window beats, from every frame: the release it runs is tested once it has gone
/// on for [`TEST_TIME`] without a pause longer than [`WINDOW_GAP`]. A window that hangs (1.3.109
/// and 1.3.110 did at the start) never gets there, and its release does not go out by itself.
pub fn window_alive() {
    let now = Instant::now().saturating_duration_since(beat_base()).as_millis() as u64 + 1;
    let last = WINDOW_LAST.swap(now, Ordering::SeqCst);
    if last == 0 || now.saturating_sub(last) > WINDOW_GAP.as_millis() as u64 {
        WINDOW_FIRST.store(now, Ordering::SeqCst);
    }
}

/// How long the window has run without a pause, as of now; `None` when it does not run.
fn window_running() -> Option<Duration> {
    let now = Instant::now().saturating_duration_since(beat_base()).as_millis() as u64 + 1;
    let (first, last) = (WINDOW_FIRST.load(Ordering::SeqCst), WINDOW_LAST.load(Ordering::SeqCst));
    (first > 0 && now.saturating_sub(last) <= WINDOW_GAP.as_millis() as u64).then(|| Duration::from_millis(now.saturating_sub(first)))
}

/// `window_running` in whole seconds, for the update line of the operator's tracker (`window=`,
/// see `wait_for_release`): the market server on the Linux VM has no window of its own.
pub fn window_running_secs() -> Option<u64> {
    window_running().map(|d| d.as_secs())
}

/// How long the operator's word on its update line holds: its lines come every
/// `update::LINE_HOLD`, so three missed ones mean its tracker is closed, and the version counts
/// as tested no more, as a window here that stopped (`tested_by_operator`).
const OPERATOR_FRESH: Duration = Duration::from_secs(crate::update::LINE_HOLD.as_secs() * 3 + 15);

/// The operator's installation (`betreiber.json` next to the database, `{"install": "…"}`): the
/// one tracker whose update line may test the version on offer.
fn operator_install(dir: &std::path::Path) -> Option<String> {
    let text = crate::textfile::read(&dir.join("betreiber.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("install")?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

// ---------------------------------------------------------------------------------------
// Storage

pub struct Db {
    conn: Connection,
    items: Prices,
    /// Where the database lies: `markt-abgelehnt.txt` goes beside it.
    dir: Option<PathBuf>,
    /// Prices and map pieces since the start: taken, known already, refused.
    pub counts: Counts,
    /// Items the monster table lacks a dropper for somewhere (`lootmap::contradicted`): they name
    /// no map for hunting put on a town.
    distrust: HashSet<String>,
}

/// One tracker of a player as the server knows it (`Db::installs`), for the market page of the
/// server's PC.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstallRow {
    /// The installation's random id.
    pub install: String,
    /// The version it last named; empty when it never did (trackers before 1.3.62 send none).
    pub version: String,
    /// Automatic updates on or off, as its update line said (trackers from 1.3.109); `None` when
    /// it never said.
    pub auto: Option<bool>,
    /// First and last heard of (Unix seconds): update line, prices, map values or a report.
    pub first_seen: i64,
    pub last_seen: i64,
    /// In the last 24 hours: store rows, Shop Search rows and map pieces taken from it.
    pub stores_day: u64,
    pub search_day: u64,
    pub pieces_day: u64,
    /// The characters whose windows read its prices in the week (trackers from 1.3.98).
    pub chars: Vec<String>,
}

/// What came in since the server started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub accepted: u64,
    pub duplicates: u64,
    pub rejected: u64,
}

/// What the server refused, one line each with the reason, beside the database: so the one who
/// runs it sees what the trackers send in vain (an item its list does not know, no merchant
/// read, gear without its item window). Past `REFUSED_MAX` the older half goes.
pub const REFUSED_FILE: &str = "markt-abgelehnt.txt";
const REFUSED_MAX: u64 = 256 * 1024;

fn note_refused(dir: Option<&std::path::Path>, lines: &[String]) {
    let Some(dir) = dir.filter(|_| !lines.is_empty()) else { return };
    let path = dir.join(REFUSED_FILE);
    let fresh = !path.exists();
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > REFUSED_MAX) {
        if let Ok(old) = std::fs::read_to_string(&path) {
            let cut = old.len() / 2;
            let from = old.as_bytes()[cut..].iter().position(|&b| b == b'\n').map_or(old.len(), |i| cut + i + 1);
            let _ = std::fs::write(&path, &old[from..]);
        }
    }
    use std::io::{Read, Write};
    // A file begun before the column of the version: its head line gets it.
    let mut head = vec![0u8; REFUSED_HEAD_OLD.len()];
    if std::fs::File::open(&path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == REFUSED_HEAD_OLD.as_bytes() {
        if let Ok(old) = std::fs::read_to_string(&path) {
            let _ = std::fs::write(&path, format!("{REFUSED_HEAD}{}", &old[REFUSED_HEAD_OLD.len()..]));
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        if fresh {
            let _ = f.write_all(REFUSED_HEAD.as_bytes());
        }
        let _ = f.write_all(lines.concat().as_bytes());
    }
}

const REFUSED_HEAD: &str = "Vom Marktserver abgelehnt: Zeit (UTC);Installation;Was;Item;Art;Preis;Map;Händler;Grund;Version\r\n";
const REFUSED_HEAD_OLD: &str = "Vom Marktserver abgelehnt: Zeit (UTC);Installation;Was;Item;Art;Preis;Map;Händler;Grund\r\n";

/// Text in a line of `markt-abgelehnt.txt`: no separators, no control characters.
fn refused_text(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && *c != ';').take(60).collect()
}

/// The tracker version an upload names (`Upload::client`), for `markt-abgelehnt.txt`.
fn refused_version(client: &str) -> String {
    refused_text(client).chars().take(20).collect()
}

fn refused_line(install: &str, client: &str, o: &Observation, why: &str) -> String {
    format!(
        "{};{};Preis;{};{};{};{};{};{};{}\r\n",
        chrono::Utc::now().format("%Y-%m-%d %H:%M:%S"),
        install.chars().take(8).collect::<String>(),
        refused_text(&o.item),
        if o.kind == StoreKind::Buying { "Ankauf" } else { "Verkauf" },
        o.price,
        refused_text(o.map.as_deref().unwrap_or("")),
        refused_text(o.merchant.as_deref().unwrap_or("")),
        why,
        refused_version(client)
    )
}

fn refused_piece_line(install: &str, client: &str, p: &Piece, why: &str) -> String {
    format!(
        "{};{};Map-Stück;;;;{};;{};{}\r\n",
        chrono::Utc::now().format("%Y-%m-%d %H:%M:%S"),
        install.chars().take(8).collect::<String>(),
        refused_text(&p.map),
        why,
        refused_version(client)
    )
}

fn kind_code(k: StoreKind) -> i64 {
    match k {
        StoreKind::Vending => 0,
        StoreKind::Buying => 1,
    }
}

/// When an item was seen last in stores of `kind` and at what price, of (time, price) rows: of
/// several pieces read in that same second the lowest sold or the highest bought, the price the
/// market list shows for that time.
fn last_sighting(rows: &[(i64, i64)], kind: StoreKind) -> Option<(i64, u64)> {
    let at = rows.iter().map(|r| r.0).max()?;
    let then = rows.iter().filter(|r| r.0 == at).map(|r| r.1.max(0) as u64);
    let price = if kind == StoreKind::Buying { then.max() } else { then.min() };
    price.map(|p| (at, p))
}

/// A map or server label as kept: trimmed, lower case, harmless characters only.
fn label(s: Option<&str>, max: usize) -> Option<String> {
    let t = s.unwrap_or("").trim().to_lowercase();
    let ok = t.chars().count() <= max && t.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.' | '\'' | ','));
    ok.then_some(t)
}

/// A map as kept: a map of the game under its full name, lower case, also where the tracker sent
/// a cut, misread or translated one ("Prontera Market S" from the name box, "Sograt-W ste" from a
/// German client), see `mapnames::canonical`; "" for none. `None` for a name that is no map of
/// the game or fits several ("Proht a Market S", "Nordfeld Cave"): it is neither kept nor shown.
fn map_label(s: Option<&str>) -> Option<String> {
    match s.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => crate::mapnames::canonical(s).map(|full| full.to_lowercase()),
        None => Some(String::new()),
    }
}

/// A store title as kept: printable characters, single spaces, at most 80 characters. Titles
/// are free text, so they never reject a price.
fn shop_title(s: Option<&str>) -> String {
    s.unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(80).collect()
}

/// `s` for a LIKE pattern with `ESCAPE '\'`: its own % and _ match only themselves.
fn like_escape(s: &str) -> String {
    s.chars().flat_map(|c| if matches!(c, '%' | '_' | '\\') { vec!['\\', c] } else { vec![c] }).collect()
}

/// A character name: the game allows 23 characters.
fn merchant_name(s: Option<&str>) -> String {
    s.unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(24).collect()
}

/// The installation as the operator's market page names a sender: its id's first eight
/// characters, as `markt-abgelehnt.txt` and the reports do.
fn short_install(id: &str) -> String {
    id.chars().take(8).collect()
}

/// Who sent the offers stays with the server's operator (see [`owner_key`]).
fn senders_for(offers: &mut [market::Offer], owner: bool) {
    if !owner {
        for o in offers {
            o.reader.clear();
            o.install.clear();
        }
    }
}

/// Separates the options of a piece in the database.
const AFFIX_SEP: &str = " | ";

/// Highest value one item's pickups of a character are taken at (a misread market price must
/// not make a map look like gold).
const MAX_VALUE: f64 = 1e12;
/// Items listed for one map.
const MAP_ITEMS: usize = 40;

/// Which pieces the map ranking is made of.
#[derive(Clone, Debug, PartialEq)]
pub struct HuntFilter {
    pub days: u32,
    /// Server label ('' all).
    pub server: String,
    /// Base level from and to (0: no bound).
    pub level_min: u32,
    pub level_max: u32,
    /// Only characters that did not share EXP with a party.
    pub solo: bool,
    /// How the loot is valued: the asking tracker's settings of its "Zeny" page (own prices,
    /// market prices on or off, Overcharge; `PriceBook::query`), without its market prices.
    pub prices: PriceBook,
}

impl Default for HuntFilter {
    fn default() -> Self {
        Self { days: 30, server: String::new(), level_min: 0, level_max: 0, solo: false, prices: PriceBook::from_query(None, None, None) }
    }
}

impl HuntFilter {
    fn from_request(req: &Request, server: &str) -> Self {
        let num = |k: &str| req.param(k).and_then(|v| v.trim().parse::<u32>().ok());
        Self {
            days: num("days").unwrap_or(30).clamp(1, 90),
            server: server.to_string(),
            level_min: num("level_min").unwrap_or(0).min(1000),
            level_max: num("level_max").unwrap_or(0).min(1000),
            solo: matches!(req.param("solo"), Some("1" | "true")),
            prices: PriceBook::from_query(req.param("market"), req.param("oc"), req.param("own")),
        }
    }
}

/// Rows listed in `markt-bereinigung.json` beside the database (`[{"id": 15, "item": "Matyr's
/// Leash"}]`): taken out once, the file then becomes `.erledigt`. For pieces of gear that were
/// stored without their options; which item is gear the server cannot tell by itself.
#[derive(serde::Deserialize)]
struct ListedRow {
    id: i64,
    item: String,
}

/// Version 4 keeps only complete offers: prices without a merchant or a map (trackers before
/// 1.2.3, or a name OCR could not read) go, and so do the rows listed for removal. The database
/// is copied to `markt-vor-bereinigung.sqlite` before anything is taken out, what went out is
/// listed in `markt-bereinigung.txt`, and items without prices left leave the item list.
fn clean_up(conn: &Connection, path: &std::path::Path) -> Result<(), String> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    let dir = path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    let list_path = dir.join("markt-bereinigung.json");
    let listed: Vec<ListedRow> = std::fs::read(&list_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let incomplete = "trim(merchant) = '' OR trim(map) = ''";
    let old: i64 = if version < 4 { conn.query_row(&format!("SELECT COUNT(*) FROM obs WHERE {}", incomplete), [], |r| r.get(0)).map_err(|e| e.to_string())? } else { 0 };
    if old > 0 || !listed.is_empty() {
        let backup = dir.join("markt-vor-bereinigung.sqlite");
        if !backup.exists() {
            conn.execute("VACUUM INTO ?1", params![backup.to_string_lossy()]).map_err(|e| e.to_string())?;
        }
        let mut report = String::new();
        let row_text = |id: i64| -> Option<String> {
            conn.query_row(
                "SELECT item, kind, price, map, merchant, shop, datetime(seen_at, 'unixepoch') FROM obs WHERE id = ?1",
                params![id],
                |r| Ok(format!("{};{};{};{};{};{};{}\r\n", r.get::<_, String>(0)?, if r.get::<_, i64>(1)? == 1 { "Ankauf" } else { "Verkauf" }, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, String>(6)?)),
            )
            .ok()
        };
        let mut gone: Vec<i64> = Vec::new();
        if old > 0 {
            let ids: Vec<i64> = conn
                .prepare(&format!("SELECT id FROM obs WHERE {} ORDER BY id", incomplete))
                .and_then(|mut s| s.query_map([], |r| r.get(0)).map(|rows| rows.filter_map(Result::ok).collect()))
                .map_err(|e| e.to_string())?;
            gone.extend(ids);
        }
        for l in &listed {
            let hit: Option<i64> = conn.query_row("SELECT id FROM obs WHERE id = ?1 AND item = ?2 AND affixes = ''", params![l.id, l.item], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
            if let Some(id) = hit.filter(|id| !gone.contains(id)) {
                gone.push(id);
            }
        }
        for id in &gone {
            if let Some(t) = row_text(*id) {
                report.push_str(&t);
            }
            conn.execute("DELETE FROM obs WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
        }
        conn.execute_batch(
            "DELETE FROM items WHERE item_key NOT IN (SELECT item_key FROM obs);
             UPDATE items SET count = (SELECT COUNT(*) FROM obs WHERE obs.item_key = items.item_key),
                 last_seen = (SELECT MAX(seen_at) FROM obs WHERE obs.item_key = items.item_key);",
        )
        .map_err(|e| e.to_string())?;
        if !gone.is_empty() {
            let head = format!("Aus der Marktdatenbank genommen am {} ({} Einträge, vorher gesichert in markt-vor-bereinigung.sqlite):\r\nItem;Art;Preis;Map;Händler;Shop;Gesehen (UTC)\r\n", chrono::Local::now().format("%d.%m.%Y %H:%M"), gone.len());
            let _ = std::fs::write(dir.join("markt-bereinigung.txt"), head + &report);
        }
        if !listed.is_empty() {
            let _ = std::fs::rename(&list_path, dir.join("markt-bereinigung.json.erledigt"));
        }
    }
    if version < 4 {
        conn.execute_batch("PRAGMA user_version = 4;").map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Prices and map values stored under a map's cut, misread or translated name ("prontera market
/// s", "wrontera market", "Sograt-W ste" of a German client) go under its full name, as trackers
/// from 1.3.11 send it. Those stored under a name that is no map of the game or fits several
/// ("proht a market s", "Nordfeld-H hle" for the 1. or 2. Ebene) go, after a copy of the database
/// (`markt-vor-mapnamen-<date>.sqlite`); `markt-mapnamen.txt` beside it says what went where.
/// Runs at every start; what is right already stays as it is.
fn full_map_names(conn: &Connection, path: &std::path::Path) -> Result<(), String> {
    let names = |sql: &str| -> Result<Vec<(String, i64)>, String> {
        conn.prepare(sql).and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.filter_map(Result::ok).collect())).map_err(|e| e.to_string())
    };
    // A stored map's full name: itself when it is one, else what its read stands for.
    let full = |old: &str| crate::mapnames::full_name(old).or_else(|| crate::mapnames::canonical(old));
    // (table, name stored, rows, full name or none)
    let mut changes: Vec<(&str, String, i64, Option<String>)> = Vec::new();
    for (old, n) in names("SELECT map, COUNT(*) FROM obs WHERE map != '' GROUP BY map")? {
        let new = full(&old).map(|f| f.to_lowercase());
        if new.as_ref() != Some(&old) {
            changes.push(("obs", old, n, new));
        }
    }
    let has_hunts = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'hunts'").and_then(|mut s| s.exists([])).map_err(|e| e.to_string())?;
    if has_hunts {
        for (old, n) in names("SELECT map, COUNT(*) FROM hunts GROUP BY map")? {
            let new = full(&old);
            if new.as_ref() != Some(&old) {
                changes.push(("hunts", old, n, new));
            }
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    let dir = path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    let backup = dir.join(format!("markt-vor-mapnamen-{}.sqlite", chrono::Local::now().format("%Y-%m-%d")));
    if changes.iter().any(|c| c.3.is_none()) && !backup.exists() && path.exists() {
        conn.execute("VACUUM INTO ?1", params![backup.to_string_lossy()]).map_err(|e| e.to_string())?;
    }
    let mut report = String::new();
    for (table, old, n, new) in &changes {
        let what = if *table == "obs" { "Preise" } else { "Map-Stücke" };
        match (table, new) {
            (&"obs", Some(new)) => {
                // A row that is there under both names already stays once.
                conn.execute("UPDATE OR IGNORE obs SET map = ?1 WHERE map = ?2", params![new, old]).map_err(|e| e.to_string())?;
                conn.execute("DELETE FROM obs WHERE map = ?1", params![old]).map_err(|e| e.to_string())?;
            }
            (_, Some(new)) => {
                conn.execute("UPDATE OR IGNORE hunts SET map = ?1, map_key = ?2 WHERE map = ?3", params![new, new.to_lowercase(), old]).map_err(|e| e.to_string())?;
                conn.execute("DELETE FROM hunt_items WHERE hunt IN (SELECT id FROM hunts WHERE map = ?1)", params![old]).map_err(|e| e.to_string())?;
                conn.execute("DELETE FROM hunts WHERE map = ?1", params![old]).map_err(|e| e.to_string())?;
            }
            (&"obs", None) => {
                conn.execute("DELETE FROM obs WHERE map = ?1", params![old]).map_err(|e| e.to_string())?;
            }
            (_, None) => {
                conn.execute("DELETE FROM hunt_items WHERE hunt IN (SELECT id FROM hunts WHERE map = ?1)", params![old]).map_err(|e| e.to_string())?;
                conn.execute("DELETE FROM hunts WHERE map = ?1", params![old]).map_err(|e| e.to_string())?;
            }
        }
        report.push_str(&format!("{what};{old};{n};{}\r\n", new.as_deref().unwrap_or("herausgenommen (keine Map des Spiels oder mehrere)")));
    }
    if changes.iter().any(|c| c.0 == "obs" && c.3.is_none()) {
        conn.execute_batch(
            "DELETE FROM items WHERE item_key NOT IN (SELECT item_key FROM obs);
             UPDATE items SET count = (SELECT COUNT(*) FROM obs WHERE obs.item_key = items.item_key),
                 last_seen = (SELECT MAX(seen_at) FROM obs WHERE obs.item_key = items.item_key);",
        )
        .map_err(|e| e.to_string())?;
    }
    let saved = if backup.exists() { format!(", vorher gesichert in {}", backup.file_name().unwrap_or_default().to_string_lossy()) } else { String::new() };
    let head = format!("Map-Namen bereinigt am {}{saved}:\r\nWas;Map vorher;Zeilen;Map jetzt\r\n", chrono::Local::now().format("%d.%m.%Y %H:%M"));
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(MAP_NAMES_REPORT)) {
        let _ = f.write_all((head + &report).as_bytes());
    }
    Ok(())
}

/// What `full_map_names` changed, beside the database.
pub const MAP_NAMES_REPORT: &str = "markt-mapnamen.txt";

/// The items of every stored piece, by piece.
fn hunt_items(conn: &Connection) -> Result<HashMap<i64, Vec<(String, u64)>>, String> {
    let mut items: HashMap<i64, Vec<(String, u64)>> = HashMap::new();
    let mut st = conn.prepare("SELECT hunt, item, amount FROM hunt_items").map_err(|e| e.to_string())?;
    let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))).map_err(|e| e.to_string())?;
    for (hunt, item, amount) in rows.filter_map(Result::ok) {
        items.entry(hunt).or_default().push((item, amount.max(0) as u64));
    }
    Ok(items)
}

/// Items the monster table lacks a dropper for, by the pieces on farm maps (`lootmap::contradicted`):
/// Gills of Western Cave Karu, Blue Herbs of Nordfeld Cave 2F.
fn loot_distrust(conn: &Connection) -> Result<HashSet<String>, String> {
    let maps: Vec<(i64, String)> = conn
        .prepare("SELECT id, map FROM hunts")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.filter_map(Result::ok).collect()))
        .map_err(|e| e.to_string())?;
    let items = hunt_items(conn)?;
    let mut out = HashSet::new();
    for (id, map) in maps {
        if let Some(loot) = items.get(&id) {
            out.extend(crate::lootmap::contradicted(&map, loot.iter().map(|(i, _)| i.as_str())));
        }
    }
    Ok(out)
}

/// Map values put on a town or on a name several fields share (see `lootmap::verdict`): the box
/// of a town kept while the character farmed elsewhere ("Al De Baran, the Border City" for three
/// hours of Mantis Scythes, 16.10.2026), "Geffen Field" without its field. Each piece goes under
/// the map its loot names; a piece on a town whose loot names none goes, nobody hunts there. A
/// copy of the database first (`markt-vor-lootmaps-<date>.sqlite`); `markt-mapnamen.txt` says
/// what went where. Runs at every start; what stands on a farm map stays as it is.
fn loot_map_names(conn: &Connection, path: &std::path::Path, distrust: &HashSet<String>) -> Result<(), String> {
    let hunts: Vec<(i64, String, i64)> = conn
        .prepare("SELECT id, map, kills FROM hunts")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|rows| rows.filter_map(Result::ok).collect()))
        .map_err(|e| e.to_string())?;
    let items = hunt_items(conn)?;
    // (piece, map stored, map of its loot or none)
    let mut changes: Vec<(i64, String, Option<String>)> = Vec::new();
    for (id, map, kills) in hunts {
        let loot = items.get(&id).map_or(&[][..], Vec::as_slice);
        match crate::lootmap::verdict(&map, loot.iter().map(|(i, n)| (i.as_str(), *n)), kills.max(0) as u64, distrust) {
            crate::lootmap::Verdict::Same => {}
            crate::lootmap::Verdict::Map(new) => changes.push((id, map, Some(new))),
            crate::lootmap::Verdict::Unknown => changes.push((id, map, None)),
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    let dir = path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    let backup = dir.join(format!("markt-vor-lootmaps-{}.sqlite", chrono::Local::now().format("%Y-%m-%d")));
    if !backup.exists() && path.exists() {
        conn.execute("VACUUM INTO ?1", params![backup.to_string_lossy()]).map_err(|e| e.to_string())?;
    }
    let mut counted: BTreeMap<(String, String), u64> = BTreeMap::new();
    for (id, old, new) in &changes {
        // A piece there under its new name already (the same quarter hour sent twice) stays once.
        let moved = match new {
            Some(new) => conn.execute("UPDATE OR IGNORE hunts SET map = ?1, map_key = ?2 WHERE id = ?3", params![new, new.to_lowercase(), id]).map_err(|e| e.to_string())? > 0,
            None => false,
        };
        if !moved {
            conn.execute("DELETE FROM hunt_items WHERE hunt = ?1", params![id]).map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM hunts WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
        }
        let to = new.clone().unwrap_or_else(|| "herausgenommen (Stadt ohne Monster, der Loot nennt keine Map)".into());
        *counted.entry((old.clone(), to)).or_default() += 1;
    }
    let mut report = format!(
        "Map-Namen nach dem Loot bestimmt am {}, vorher gesichert in {}:\r\nWas;Map vorher;Zeilen;Map jetzt\r\n",
        chrono::Local::now().format("%d.%m.%Y %H:%M"),
        backup.file_name().unwrap_or_default().to_string_lossy()
    );
    for ((old, to), n) in counted {
        report.push_str(&format!("Map-Stücke (Loot);{old};{n};{to}\r\n"));
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(MAP_NAMES_REPORT)) {
        let _ = f.write_all(report.as_bytes());
    }
    Ok(())
}

/// Gear kept from before 1.3.14 without its item window read: rows with options (the window
/// was read for them) are marked so, the rest goes, once, with a copy of the database before
/// (`markt-vor-ausruestung.sqlite`). A price of gear says nothing with its options unknown.
/// Once: the copy says it ran. Until 1.3.137 it ran at every start, and every release took out
/// what came in rightly without a window since (Subjugation Team's Armor below +9, and from
/// 1.3.136 on the accessories and headgear of `gear::bare`): Spiritsell's armor of 12:15 on
/// 17.10.2026 was gone at the restart of 12:26. Gear without options or enchants is no such row.
/// A buying store's row is no such row either: it has no item window.
fn gear_needs_window(conn: &Connection, path: &std::path::Path) -> Result<(), String> {
    let backup = path.with_file_name("markt-vor-ausruestung.sqlite");
    if backup.exists() {
        return Ok(());
    }
    let items: Vec<String> = conn
        .prepare("SELECT DISTINCT item FROM obs WHERE checked = 0")
        .and_then(|mut s| s.query_map([], |r| r.get(0)).map(|rows| rows.filter_map(Result::ok).collect()))
        .map_err(|e| e.to_string())?;
    let gear: Vec<String> = items.into_iter().filter(|i| crate::gear::is_gear(i) && !crate::gear::bare(i)).map(|i| i.to_lowercase()).collect();
    if gear.is_empty() {
        return Ok(());
    }
    let mut doomed = 0i64;
    for key in &gear {
        conn.execute("UPDATE obs SET checked = 1 WHERE item_key = ?1 AND checked = 0 AND affixes != ''", params![key]).map_err(|e| e.to_string())?;
        doomed += conn.query_row("SELECT COUNT(*) FROM obs WHERE item_key = ?1 AND checked = 0 AND kind = 0", params![key], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())?;
    }
    if doomed == 0 {
        return Ok(());
    }
    conn.execute("VACUUM INTO ?1", params![backup.to_string_lossy()]).map_err(|e| e.to_string())?;
    for key in &gear {
        conn.execute("DELETE FROM obs WHERE item_key = ?1 AND checked = 0 AND kind = 0", params![key]).map_err(|e| e.to_string())?;
    }
    conn.execute_batch(
        "DELETE FROM items WHERE item_key NOT IN (SELECT item_key FROM obs);
         UPDATE items SET count = (SELECT COUNT(*) FROM obs WHERE obs.item_key = items.item_key),
             last_seen = (SELECT MAX(seen_at) FROM obs WHERE obs.item_key = items.item_key);",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Copy of the database before any merchant's name is taken out, and the list of what was.
const NAMES_BACKUP: &str = "markt-vor-haendlernamen.sqlite";
pub const NAMES_REPORT: &str = "markt-haendlernamen.txt";

/// Whether a merchant's name is one the pixel reader can give (`uifont::readable_name`): 2 to 23
/// characters of printable ASCII with a letter among them and single spaces between words, as a
/// character's name in the game has them (the client: "Only alphabet and numbers are available.";
/// the names seen have "- _ ~ !" besides). What fails cannot have come from the title bar's pixels:
/// the OCR's reads from before 1.3.22 made accented letters, `<` and other scripts out of the
/// bar's gradient ("örnar-" for "Omar", "Monéi171iheBÅni<--" for "MoneyInTheBank"). Its misreads
/// in ASCII cannot be told from names and stay ("OePhiltns" for "DePhiltris"); on the server PC
/// the names in the database were checked by hand against the market captures on 2026-10-15.
/// Since 1.3.61 the pixel reader gives names beyond ASCII too ("Jürgen", the "Hödr" of a player
/// on 2026-10-16), but this migration only ever met rows from the OCR before it: there anything
/// beyond printable ASCII is the OCR's.
fn exact_name(name: &str) -> bool {
    let len = name.chars().count();
    (2..=23).contains(&len) && name.chars().all(|c| (' '..='~').contains(&c)) && name.chars().any(|c| c.is_ascii_alphabetic()) && crate::uifont::readable_name(name)
}

/// Version 5: a merchant's name the pixel reader cannot give (`exact_name` fails) is taken out
/// of its rows, once, with a copy of the database before (`markt-vor-haendlernamen.sqlite`): the
/// prices stay and the tracker shows them as "Händler unbekannt" (the user's choice over removing
/// the rows or guessing the name from a similar one). A row that would then double another row of
/// the same offer and hour without a merchant stays as it was read. What was taken out is listed
/// with the old name in `markt-haendlernamen.txt`. Rows without a merchant leave only databases
/// from before version 4 (`clean_up`), so these stay at later starts.
fn mend_merchant_names(conn: &Connection, path: &std::path::Path) -> Result<(), String> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if version >= 5 {
        return Ok(());
    }
    let misread: Vec<(i64, String)> = conn
        .prepare("SELECT id, merchant FROM obs WHERE merchant != '' ORDER BY id")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.filter_map(Result::ok).filter(|(_, m): &(i64, String)| !exact_name(m)).collect()))
        .map_err(|e| e.to_string())?;
    if !misread.is_empty() {
        let dir = path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let backup = dir.join(NAMES_BACKUP);
        if !backup.exists() {
            conn.execute("VACUUM INTO ?1", params![backup.to_string_lossy()]).map_err(|e| e.to_string())?;
        }
        let mut report = String::new();
        let mut taken = 0usize;
        for (id, old) in &misread {
            let row: Option<(String, i64, i64, String, String)> = conn
                .query_row("SELECT item, kind, price, map, datetime(seen_at, 'unixepoch') FROM obs WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                .optional()
                .map_err(|e| e.to_string())?;
            let Some((item, kind, price, map, seen)) = row else { continue };
            // The unique index: the same offer in the same hour without a merchant already.
            let changed = conn.execute("UPDATE OR IGNORE obs SET merchant = '' WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
            let after = if changed == 1 {
                taken += 1;
                "unbekannt"
            } else {
                "bleibt (derselbe Preis steht schon ohne Händler)"
            };
            report.push_str(&format!("{};{};{};{};{};{};{}\r\n", item, if kind == 1 { "Ankauf" } else { "Verkauf" }, price, map, old, after, seen));
        }
        let head = format!("Händlernamen geleert am {} ({} Einträge, vorher gesichert in markt-vor-haendlernamen.sqlite):\r\nItem;Art;Preis;Map;Vorher;Nachher;Gesehen (UTC)\r\n", chrono::Local::now().format("%d.%m.%Y %H:%M"), taken);
        let _ = std::fs::write(dir.join(NAMES_REPORT), head + &report);
    }
    conn.execute_batch("PRAGMA user_version = 5;").map_err(|e| e.to_string())
}

/// A piece of map values as the server keeps it, or `None` when it cannot be right (no map, a
/// bad key, impossible times or numbers). Values that are only implausible (more kills per hour
/// than an autohunt makes, an item the item list does not know) are left out of it, the rest of
/// the piece stays. Returns the map as kept and the items with amount and NPC value.
fn check_piece(p: &Piece, items: &Prices, now: i64) -> Option<(Piece, String, Vec<(String, u64, u64)>)> {
    // The map as the game names it (names are shown); none that is no map of the game.
    let map = crate::mapnames::canonical(&p.map)?;
    if !mapshare::valid_char_key(&p.char_key) || p.to < p.from || p.to - p.from > mapshare::MAX_PIECE_SPAN || p.to > now + 600 || p.from < now - mapshare::MAX_AGE_SECS {
        return None;
    }
    let span = (p.to - p.from) as f64 + mapshare::MAX_GAP * 2.0;
    let fine = |secs: f64| secs.is_finite() && (0.0..=span).contains(&secs);
    if ![p.loot_secs, p.weight_secs, p.exp_secs, p.kill_secs].into_iter().all(fine) || !p.base_exp.is_finite() || p.base_exp < 0.0 || !p.weight_gain.is_finite() || p.items.len() > mapshare::MAX_ITEMS {
        return None;
    }
    let mut q = p.clone();
    q.map = map.clone();
    q.level = p.level.filter(|l| (1..=255).contains(l));
    // Shown to every player: only a class of the game under its kept name.
    q.class = p.class.clone().filter(|c| crate::classes::known(c));
    let per_h = |v: f64, secs: f64| if secs > 0.0 { v / secs * 3600.0 } else { f64::INFINITY };
    if mapshare::exp_implausible(p.base_exp, p.exp_secs) {
        (q.base_exp, q.exp_secs) = (0.0, 0.0);
    }
    if p.kills > 0 && per_h(p.kills as f64, p.kill_secs) > mapshare::MAX_KILLS_PER_H {
        (q.kills, q.kill_secs) = (0, 0.0);
    }
    if p.weight_gain.abs() > mapshare::MAX_WEIGHT_GAIN || p.weight_gain != 0.0 && p.weight_secs <= 0.0 {
        (q.weight_gain, q.weight_secs) = (0.0, 0.0);
    }
    let mut found = Vec::new();
    if p.loot_secs >= 1.0 {
        for (item, amount) in &p.items {
            if !(1..=mapshare::MAX_ITEM_AMOUNT).contains(amount) {
                continue;
            }
            if let Some((name, npc)) = items.exact(item) {
                found.push((name, *amount, npc as u64 * amount));
            }
        }
    }
    q.items = found.iter().map(|(n, a, _)| (n.clone(), *a)).collect();
    (q.secs() >= 1.0).then_some((q, map, found))
}

/// A row just stored, for linking hits of the shop search with stores opened in the game.
struct Inserted {
    id: i64,
    key: String,
    price: i64,
    kind: i64,
    server: String,
    shop: String,
    merchant: String,
    map: String,
    affixes: String,
    search: bool,
    /// Where the character stood when the store was read (`Observation::pos`).
    pos: Option<(i64, i64)>,
    /// Which of `affixes` are enchantments (`Observation::enchants`), as stored.
    enchants: Option<String>,
    /// The slots in their places (`Observation::slots`), as stored.
    slots: Option<String>,
    /// When it was seen (Unix seconds).
    seen_at: i64,
}

/// `source` of a row known from the shop search and from the store opened in the game.
const SEARCH_AND_STORE: &str = "search+store";
/// How far back a hit of the shop search and an opened store are taken for the same store.
const LINK_SECS: i64 = 24 * 3600;
/// How far apart in time rows of one merchant are still one look at his store. A store shows one
/// title (the sign over the merchant) the whole time it is open, so the title the shop search
/// tells for some of its rows is the title of the others read then too.
const VISIT_SECS: i64 = 600;

/// A store's title and its merchant found to be one store, and when rows of it were seen.
struct Pair {
    server: String,
    kind: i64,
    merchant: String,
    map: String,
    title: String,
    times: Vec<i64>,
}

/// A place kept in `pos_x`, `pos_y`: both or none.
fn cell(x: Option<i64>, y: Option<i64>) -> Option<(u16, u16)> {
    Some((u16::try_from(x?).ok()?, u16::try_from(y?).ok()?))
}

/// Whether a row kept and one sent of the same item at the same price in the same store within
/// the hour are the same piece: every option of the one with fewer is among the other's (the same
/// piece read again, an option box or its enchant read only the other time; a piece without any
/// options has only enchantments fewer), and the cards are the same or one side read none. Two
/// pieces whose options differ are two offers.
/// Which entries are enchantments the tracker tells (`enchants`, the end of the list, from the
/// item window's slots): the game spells some enchantments like random options ("MHP +50",
/// "AGI +1"). Rows of trackers that did not tell go by the enchantments' names.
fn same_piece(kept_affixes: &str, kept_enchants: Option<&str>, affixes: &str, enchants: Option<&str>, kept_cards: &str, cards: &str) -> bool {
    let contains = |big: &[String], small: &[String]| {
        let mut left = big.to_vec();
        small.iter().all(|s| left.iter().position(|b| b == s).map(|i| left.remove(i)).is_some())
    };
    let (a, b) = (split_list(kept_affixes), split_list(affixes));
    let (big, small, big_enchants) = if a.len() >= b.len() { (&a, &b, kept_enchants) } else { (&b, &a, enchants) };
    let told = big_enchants.map(split_list);
    // A piece without options and one with: another piece unless all it has more is enchantments
    // (GeForce's +7 Nordfeld Platinum Helms at 4.499.999 z, 17.10.2026: the one without options
    // went into the row of the one with MHP +50 | HIT +1).
    let mut more = big.clone();
    for x in small.iter() {
        if let Some(i) = more.iter().position(|m| m == x) {
            more.remove(i);
        }
    }
    let enchantment = |m: &String| match &told {
        Some(e) => e.contains(m),
        None => crate::itemdesc::is_enchant(m),
    };
    // A list of some options that all are among the other's: the same piece, read in part once
    // (an option box over a store's sign, schaxty's Nordium Plate, 17.10.2026). No options at all
    // is a piece of its own (GeForce's helms).
    let options = contains(big, small) && (!small.is_empty() || more.iter().all(enchantment));
    let (c, d) = (split_list(kept_cards), split_list(cards));
    let mut sorted = (c.clone(), d.clone());
    sorted.0.sort();
    sorted.1.sort();
    options && (c.is_empty() || d.is_empty() || sorted.0 == sorted.1)
}

/// Of a list kept (`AFFIX_SEP` between) and one sent again for the same row, the one to keep:
/// the new one when it has more entries or holds every entry of the old one, else the old one.
fn fuller(old: &str, new: &str) -> String {
    let (o, n) = (split_list(old), split_list(new));
    if n.len() > o.len() || (!n.is_empty() && o.iter().all(|x| n.contains(x))) {
        new.to_string()
    } else {
        old.to_string()
    }
}

/// Of two option lists, the one that says more.
fn longer(a: &str, b: &str) -> String {
    if b.len() > a.len() { b.to_string() } else { a.to_string() }
}

/// The same store seen both ways: the shop search shows its title but no merchant and no map, the
/// store opened in the game its merchant and map but no title. Rows just stored (`inserted`) of
/// the one kind are matched against rows of the other kind seen within `window` (from, to; on an
/// upload the last `LINK_SECS`), by item and price: the one store (title, or merchant and map)
/// whose rows all lie among the others and share at least two of them, or one with the same
/// options, gets what it lacked, and the rows just stored for it go again. Two stores that fit,
/// or none: nothing is linked, unless the title is that merchant's already (`known_link`, one
/// piece in common is enough then). A linked store's other rows of the same look get its title
/// too (`spread_title`). Returns how many rows just stored went.
fn link_search_and_store(tx: &rusqlite::Transaction, inserted: &[Inserted], window: (i64, i64)) -> Result<u32, String> {
    use std::collections::{BTreeMap, BTreeSet};
    let fresh: BTreeSet<i64> = inserted.iter().map(|r| r.id).collect();
    let mut gone = 0u32;
    // One store per upload group: by title for search hits, by merchant and map for opened stores.
    let mut groups: BTreeMap<(bool, String, String, String, i64), Vec<&Inserted>> = BTreeMap::new();
    for r in inserted {
        let (a, b) = if r.search { (r.shop.clone(), String::new()) } else { (r.merchant.clone(), r.map.clone()) };
        groups.entry((r.search, a, b, r.server.clone(), r.kind)).or_default().push(r);
    }
    for ((search, _, _, server, kind), rows) in groups {
        let mine: BTreeMap<(String, i64), &Inserted> = rows.iter().map(|r| ((r.key.clone(), r.price), *r)).collect();
        // The other kind's rows, by their store: (id, item, price, options, seen).
        let sql = if search {
            "SELECT id, merchant || '|' || map, item_key, price, affixes, seen_at FROM obs
             WHERE source = '' AND shop = '' AND merchant != '' AND server = ?1 AND kind = ?2 AND seen_at BETWEEN ?3 AND ?4"
        } else {
            "SELECT id, shop, item_key, price, affixes, seen_at FROM obs
             WHERE source = 'search' AND merchant = '' AND shop != '' AND server = ?1 AND kind = ?2 AND seen_at BETWEEN ?3 AND ?4"
        };
        let mut stores: BTreeMap<String, Vec<(i64, String, i64, String, i64)>> = BTreeMap::new();
        let mut st = tx.prepare(sql).map_err(|e| e.to_string())?;
        let found = st
            .query_map(params![server, kind, window.0, window.1], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?))
            })
            .map_err(|e| e.to_string())?;
        for f in found.filter_map(Result::ok) {
            stores.entry(f.1).or_default().push((f.0, f.2, f.3, f.4, f.5));
        }
        drop(st);
        // Which of them fit: for an opened store, a title whose rows all are in it; for a search
        // hit, a merchant whose rows hold all of the hit's.
        let fits: Vec<&String> = stores
            .iter()
            .filter(|(_, theirs)| {
                let pairs: BTreeSet<(String, i64)> = theirs.iter().map(|t| (t.1.clone(), t.2)).collect();
                let shared: Vec<&(String, i64)> = if search { mine.keys().filter(|k| pairs.contains(*k)).collect() } else { pairs.iter().filter(|k| mine.contains_key(*k)).collect() };
                let covered = if search { shared.len() == mine.len() } else { shared.len() == pairs.len() };
                let same_options = || {
                    shared.len() == 1 && theirs.iter().any(|t| (t.1.clone(), t.2) == *shared[0] && !t.3.is_empty() && mine.get(shared[0]).is_some_and(|m| m.affixes == t.3))
                };
                covered && (shared.len() >= 2 || same_options())
            })
            .map(|(k, _)| k)
            .collect();
        let theirs: Vec<(i64, String, i64, String, i64)> = match fits.as_slice() {
            [store] => stores[*store].clone(),
            [] => known_link(tx, search, &rows, &server, kind, window)?,
            _ => continue,
        };
        let theirs: Vec<_> = theirs.into_iter().filter(|t| mine.contains_key(&(t.1.clone(), t.2))).collect();
        if theirs.is_empty() {
            continue;
        }
        for (id, key, price, affixes, _) in &theirs {
            let Some(m) = mine.get(&(key.clone(), *price)) else { continue };
            let options = longer(affixes, &m.affixes);
            // Which of them are enchantments, and the slots: as the row whose options are taken says.
            let taken = options == m.affixes;
            let (enchants, slots) = (taken.then_some(m.enchants.clone()).flatten(), taken.then_some(m.slots.clone()).flatten());
            if search {
                tx.execute(
                    "UPDATE OR IGNORE obs SET shop = ?1, source = ?2, affixes = ?3, enchants = coalesce(?4, enchants), slots = coalesce(?5, slots) WHERE id = ?6",
                    params![m.shop, SEARCH_AND_STORE, options, enchants, slots, id],
                )
            } else {
                let (x, y) = (m.pos.map(|p| p.0), m.pos.map(|p| p.1));
                tx.execute(
                    "UPDATE OR IGNORE obs SET merchant = ?1, map = ?2, source = ?3, affixes = ?4, pos_x = coalesce(?5, pos_x), pos_y = coalesce(?6, pos_y), enchants = coalesce(?7, enchants), slots = coalesce(?8, slots) WHERE id = ?9",
                    params![m.merchant, m.map, SEARCH_AND_STORE, options, x, y, enchants, slots, id],
                )
            }
            .map_err(|e| e.to_string())?;
        }
        // Which store it was.
        let (merchant, map, title) = if search {
            let (merchant, map): (String, String) = tx.query_row("SELECT merchant, map FROM obs WHERE id = ?1", params![theirs[0].0], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
            (merchant, map, rows[0].shop.clone())
        } else {
            let title: String = tx.query_row("SELECT shop FROM obs WHERE id = ?1", params![theirs[0].0], |r| r.get(0)).map_err(|e| e.to_string())?;
            (rows[0].merchant.clone(), rows[0].map.clone(), title)
        };
        // The rows just stored for that store were the same pieces: within the same hour they are
        // the same offer and go. Seen in another hour they are a sighting of their own and stay,
        // with what the link told (the title, or the merchant and map): the store's rows read at
        // 12:17 on 17.10.2026 went for a search hit of 18:13 the day before, and the market lost
        // that the offers still stood.
        let hour_of: BTreeMap<(String, i64), Vec<i64>> = theirs.iter().fold(BTreeMap::new(), |mut m, t| {
            m.entry((t.1.clone(), t.2)).or_default().push(t.4.div_euclid(3600));
            m
        });
        for r in rows.iter() {
            let Some(hours) = hour_of.get(&(r.key.clone(), r.price)) else { continue };
            let kept = !hours.contains(&r.seen_at.div_euclid(3600))
                && if search {
                    tx.execute("UPDATE OR IGNORE obs SET merchant = ?1, map = ?2, source = ?3 WHERE id = ?4", params![merchant, map, SEARCH_AND_STORE, r.id])
                } else {
                    tx.execute("UPDATE OR IGNORE obs SET shop = ?1, source = ?2 WHERE id = ?3", params![title, SEARCH_AND_STORE, r.id])
                }
                .map_err(|e| e.to_string())?
                    == 1;
            if !kept {
                tx.execute("DELETE FROM obs WHERE id = ?1", params![r.id]).map_err(|e| e.to_string())?;
                tx.execute("UPDATE items SET count = max(count - 1, 0) WHERE item_key = ?1", params![r.key]).map_err(|e| e.to_string())?;
                gone += 1;
            }
        }
        // The merchant's other rows of then get its title.
        let times = rows.iter().map(|r| r.seen_at).chain(theirs.iter().map(|t| t.4)).collect();
        gone += spread_title(tx, &Pair { server: server.clone(), kind, merchant, map, title, times }, &fresh)?;
    }
    Ok(gone)
}

/// A title that is one merchant's already (linked before; the only title he had and he the only
/// merchant with it within `window`) needs no second piece in common: the other kind's rows of
/// that store are the same pieces where item and price are those of `rows`. For hits of the shop
/// search, that merchant's rows of opened stores (with the title already or without); for an
/// opened store, the title's hits without a merchant. Rows as in `link_search_and_store`: (id,
/// item, price, options, seen).
fn known_link(tx: &rusqlite::Transaction, search: bool, rows: &[&Inserted], server: &str, kind: i64, window: (i64, i64)) -> Result<Vec<(i64, String, i64, String, i64)>, String> {
    let list = |sql: &str, a: &str, b: Option<&str>| -> Result<Vec<String>, String> {
        let mut st = tx.prepare(sql).map_err(|e| e.to_string())?;
        let get = |r: &rusqlite::Row| r.get::<_, String>(0);
        let rows = match b {
            Some(b) => st.query_map(params![a, b, server, kind, window.0, window.1], get).map(|rows| rows.filter_map(Result::ok).collect()),
            None => st.query_map(params![a, server, kind, window.0, window.1], get).map(|rows| rows.filter_map(Result::ok).collect()),
        };
        rows.map_err(|e| e.to_string())
    };
    let titles_of = |merchant: &str, map: &str| list("SELECT DISTINCT shop FROM obs WHERE merchant = ?1 AND map = ?2 AND shop != '' AND server = ?3 AND kind = ?4 AND seen_at BETWEEN ?5 AND ?6", merchant, Some(map));
    let merchants_of = |title: &str| list("SELECT DISTINCT merchant || '|' || map FROM obs WHERE shop = ?1 AND merchant != '' AND server = ?2 AND kind = ?3 AND seen_at BETWEEN ?4 AND ?5", title, None);
    let only = |v: Vec<String>| if v.len() == 1 { v.into_iter().next() } else { None };
    let title = if search { Some(rows[0].shop.clone()) } else { only(titles_of(&rows[0].merchant, &rows[0].map)?) };
    let Some(title) = title else { return Ok(Vec::new()) };
    let Some(store) = only(merchants_of(&title)?) else { return Ok(Vec::new()) };
    let Some((merchant, map)) = store.rsplit_once('|') else { return Ok(Vec::new()) };
    if titles_of(merchant, map)? != [title.clone()] {
        return Ok(Vec::new());
    }
    let row = |r: &rusqlite::Row| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?));
    let found: Vec<(i64, String, i64, String, i64)> = if search {
        let mut st = tx
            .prepare("SELECT id, item_key, price, affixes, seen_at FROM obs WHERE merchant = ?1 AND map = ?2 AND source != 'search' AND server = ?3 AND kind = ?4 AND seen_at BETWEEN ?5 AND ?6")
            .map_err(|e| e.to_string())?;
        let v = st.query_map(params![merchant, map, server, kind, window.0, window.1], row).map_err(|e| e.to_string())?.filter_map(Result::ok).collect();
        v
    } else {
        let mut st = tx
            .prepare("SELECT id, item_key, price, affixes, seen_at FROM obs WHERE source = 'search' AND merchant = '' AND shop = ?1 AND server = ?2 AND kind = ?3 AND seen_at BETWEEN ?4 AND ?5")
            .map_err(|e| e.to_string())?;
        let v = st.query_map(params![title, server, kind, window.0, window.1], row).map_err(|e| e.to_string())?.filter_map(Result::ok).collect();
        v
    };
    Ok(found)
}

/// The rows of a store's merchant (opened in the game, no title yet) read within `VISIT_SECS` of
/// any of `pair.times` get the store's title: the same look at the same store. A row that is
/// there with the title already (the same offer within the hour) goes instead. Returns how many
/// of `fresh` (rows just stored) went.
fn spread_title(conn: &Connection, pair: &Pair, fresh: &std::collections::BTreeSet<i64>) -> Result<u32, String> {
    let (Some(lo), Some(hi)) = (pair.times.iter().min(), pair.times.iter().max()) else { return Ok(0) };
    if pair.title.is_empty() || pair.merchant.is_empty() {
        return Ok(0);
    }
    let rows: Vec<(i64, String, i64, i64, i64)> = conn
        .prepare(
            "SELECT id, item_key, price, hour, seen_at FROM obs
             WHERE merchant = ?1 AND map = ?2 AND server = ?3 AND kind = ?4 AND shop = '' AND source = '' AND seen_at BETWEEN ?5 AND ?6",
        )
        .and_then(|mut s| {
            s.query_map(params![pair.merchant, pair.map, pair.server, pair.kind, lo - VISIT_SECS, hi + VISIT_SECS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                .map(|rows| rows.filter_map(Result::ok).collect())
        })
        .map_err(|e| e.to_string())?;
    let mut gone = 0;
    for (id, key, price, hour, seen) in rows {
        if !pair.times.iter().any(|t| (t - seen).abs() <= VISIT_SECS) {
            continue;
        }
        let twin = conn
            .prepare("SELECT 1 FROM obs WHERE item_key = ?1 AND kind = ?2 AND price = ?3 AND map = ?4 AND server = ?5 AND shop = ?6 AND merchant = ?7 AND hour = ?8")
            .and_then(|mut s| s.exists(params![key, pair.kind, price, pair.map, pair.server, pair.title, pair.merchant, hour]))
            .map_err(|e| e.to_string())?;
        if twin {
            conn.execute("DELETE FROM obs WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
            conn.execute("UPDATE items SET count = max(count - 1, 0) WHERE item_key = ?1", params![key]).map_err(|e| e.to_string())?;
            gone += fresh.contains(&id) as u32;
        } else {
            conn.execute("UPDATE obs SET shop = ?1 WHERE id = ?2", params![pair.title, id]).map_err(|e| e.to_string())?;
        }
    }
    Ok(gone)
}

/// Version 6: links of the shop search made before 1.3.59 gave the title only to the rows found
/// in both; the merchant's other rows of the same look get it now (`spread_title`), and hits of
/// the search that one piece ties to a title known for a merchant are linked (`known_link`), as
/// rows sent from now on are. Once, with a copy of the database before
/// (`markt-vor-ladentitel.sqlite`).
fn settle_titles(conn: &Connection, path: &std::path::Path, now: i64) -> Result<(), String> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if version >= 6 {
        return Ok(());
    }
    let searched: i64 = conn.query_row("SELECT COUNT(*) FROM obs WHERE source != ''", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if searched > 0 {
        let backup = path.with_file_name("markt-vor-ladentitel.sqlite");
        if !backup.exists() {
            conn.execute("VACUUM INTO ?1", params![backup.to_string_lossy()]).map_err(|e| e.to_string())?;
        }
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        // The links made: each merchant's rows of then.
        let mut pairs: std::collections::BTreeMap<(String, i64, String, String, String), Vec<i64>> = std::collections::BTreeMap::new();
        let linked: Vec<(String, i64, String, String, String, i64)> = tx
            .prepare("SELECT server, kind, merchant, map, shop, seen_at FROM obs WHERE source = ?1 AND merchant != '' AND shop != ''")
            .and_then(|mut s| s.query_map(params![SEARCH_AND_STORE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).map(|rows| rows.filter_map(Result::ok).collect()))
            .map_err(|e| e.to_string())?;
        for (server, kind, merchant, map, title, seen) in linked {
            pairs.entry((server, kind, merchant, map, title)).or_default().push(seen);
        }
        let none = std::collections::BTreeSet::new();
        for ((server, kind, merchant, map, title), times) in pairs {
            spread_title(&tx, &Pair { server, kind, merchant, map, title, times }, &none)?;
        }
        // The hits without a merchant, upload by upload as if sent now.
        let hits: Vec<(i64, Inserted)> = tx
            .prepare("SELECT id, item_key, price, kind, server, shop, affixes, enchants, seen_at, received_at, slots FROM obs WHERE source = ?1 AND merchant = '' AND shop != '' AND seen_at >= ?2 ORDER BY received_at, id")
            .and_then(|mut s| {
                s.query_map(params![market::SEARCH, now - market::MAX_AGE_SECS], |r| {
                    Ok((
                        r.get::<_, i64>(9)?,
                        Inserted {
                            id: r.get(0)?,
                            key: r.get(1)?,
                            price: r.get(2)?,
                            kind: r.get(3)?,
                            server: r.get(4)?,
                            shop: r.get(5)?,
                            merchant: String::new(),
                            map: String::new(),
                            affixes: r.get(6)?,
                            search: true,
                            pos: None,
                            enchants: r.get(7)?,
                            slots: r.get(10)?,
                            seen_at: r.get(8)?,
                        },
                    ))
                })
                .map(|rows| rows.filter_map(Result::ok).collect())
            })
            .map_err(|e| e.to_string())?;
        let mut batches: std::collections::BTreeMap<i64, Vec<Inserted>> = std::collections::BTreeMap::new();
        for (received, hit) in hits {
            batches.entry(received).or_default().push(hit);
        }
        for batch in batches.values() {
            let at = batch.iter().map(|h| h.seen_at).max().unwrap_or(now);
            link_search_and_store(&tx, batch, (at - LINK_SECS, at + LINK_SECS))?;
        }
        tx.commit().map_err(|e| e.to_string())?;
    }
    conn.execute_batch("PRAGMA user_version = 6;").map_err(|e| e.to_string())
}

/// Copy of the database before crafted pieces got their full names, and the list of what changed.
const CRAFTED_BACKUP: &str = "markt-vor-schmiedenamen.sqlite";
pub const CRAFTED_REPORT: &str = "markt-schmiedenamen.txt";

/// Version 7: forged and brewed pieces kept up to 1.3.171 as the plain item with "Hergestellt
/// von <Maker>" (and the star crumbs, the element) among their options go under their full name
/// (`market::crafted_name`: "Sumosell's Embryo"), their options alone as options, as pieces sent
/// from now on are. Those made by the client's stand-in for a name it had not loaded yet
/// ("Nameless", `market::nameless_maker`) go: who made them is not known, and no name is better
/// than a wrong one (the same Embryos of Sell.all.and.Nothing stood there twice, once by
/// "Fresh2Sell", once by "Nameless"). A row whose full name stands in the same offer already goes
/// too. Once, with a copy of the database before (`markt-vor-schmiedenamen.sqlite`);
/// `markt-schmiedenamen.txt` lists what changed.
fn crafted_names(conn: &Connection, path: &std::path::Path) -> Result<(), String> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if version >= 7 {
        return Ok(());
    }
    type Row = (i64, String, String, String, String, i64, i64, String, String);
    let rows: Vec<Row> = conn
        .prepare("SELECT id, item, affixes, cards, piece, kind, price, merchant, datetime(seen_at, 'unixepoch') FROM obs WHERE affixes LIKE ?1 ORDER BY id")
        .and_then(|mut s| s.query_map(params![format!("{}%", market::MADE_BY)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))).map(|rows| rows.filter_map(Result::ok).collect()))
        .map_err(|e| e.to_string())?;
    if !rows.is_empty() {
        let dir = path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let backup = dir.join(CRAFTED_BACKUP);
        if !backup.exists() && path.exists() {
            conn.execute("VACUUM INTO ?1", params![backup.to_string_lossy()]).map_err(|e| e.to_string())?;
        }
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut report = String::new();
        let (mut named, mut gone) = (0usize, 0usize);
        for (id, item, affixes, cards, piece, kind, price, merchant, seen) in rows {
            let list = split_list(&affixes);
            let Some((maker, stars, element, n)) = market::made_by(&list) else { continue };
            let options = affix_text(&list[n..]);
            let full = market::crafted_name(&market::Crafted { item: item.clone(), maker: maker.clone(), stars, element, sure: true });
            let moved = market::maker_ok(&maker)
                && tx
                    .execute(
                        "UPDATE OR IGNORE obs SET item = ?1, item_key = ?2, affixes = ?3, piece = ?4 WHERE id = ?5",
                        params![full, full.to_lowercase(), options, if piece.is_empty() { String::new() } else { [options.as_str(), cards.as_str()].join("\u{1}") }, id],
                    )
                    .map_err(|e| e.to_string())?
                    == 1;
            let after = if moved {
                named += 1;
                format!("{full};{options}")
            } else {
                tx.execute("DELETE FROM obs WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
                gone += 1;
                let why = if market::nameless_maker(&maker) { "herausgenommen (Hersteller vom Spiel noch nicht geladen)" } else if market::maker_ok(&maker) { "herausgenommen (steht unter dem vollen Namen schon da)" } else { "herausgenommen (Hersteller kein Name eines Chars)" };
                format!("{why};")
            };
            report.push_str(&format!("{};{};{};{};{};{};{}\r\n", item, affixes, after, if kind == 1 { "Ankauf" } else { "Verkauf" }, price, merchant, seen));
        }
        tx.execute_batch(
            "INSERT OR IGNORE INTO items (item_key, item, count, last_seen) SELECT item_key, item, 0, 0 FROM obs GROUP BY item_key;
             DELETE FROM items WHERE item_key NOT IN (SELECT item_key FROM obs);
             UPDATE items SET count = (SELECT COUNT(*) FROM obs WHERE obs.item_key = items.item_key),
                 last_seen = (SELECT MAX(seen_at) FROM obs WHERE obs.item_key = items.item_key);",
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        let head = format!(
            "Hergestellte Stücke unter vollem Namen am {} ({named} umbenannt, {gone} herausgenommen, vorher gesichert in {CRAFTED_BACKUP}):\r\nItem vorher;Optionen vorher;Item jetzt;Optionen jetzt;Art;Preis;Händler;Gesehen (UTC)\r\n",
            chrono::Local::now().format("%d.%m.%Y %H:%M")
        );
        let _ = std::fs::write(dir.join(CRAFTED_REPORT), head + &report);
    }
    conn.execute_batch("PRAGMA user_version = 7;").map_err(|e| e.to_string())
}

/// Copy of the database before the items got the game's spelling, and the list of what changed.
const SPELLING_BACKUP: &str = "markt-vor-schreibweise.sqlite";
pub const SPELLING_REPORT: &str = "markt-schreibweise.txt";

/// Version 8: items kept up to 1.3.234 as the NPC price table spells them go under the game's
/// spelling (`market::game_spelling`: "VIT Exchange Stone(Lower)" is "VIT Exchange Stone
/// (Lower)", "Costume Pig Nose" "[Costume] Pig Nose"), as rows sent from now on are; on
/// 22.10.2026 122 offers of 26 items. A row whose offer stands under the game's name already goes.
/// Once, with a copy of the database before (`markt-vor-schreibweise.sqlite`);
/// `markt-schreibweise.txt` lists what changed.
fn game_spellings(conn: &Connection, path: &std::path::Path) -> Result<(), String> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if version >= 8 {
        return Ok(());
    }
    let items: Vec<String> = conn
        .prepare("SELECT DISTINCT item FROM obs ORDER BY item")
        .and_then(|mut s| s.query_map([], |r| r.get(0)).map(|rows| rows.filter_map(Result::ok).collect()))
        .map_err(|e| e.to_string())?;
    let renamed: Vec<(String, String)> = items.into_iter().filter_map(|old| market::game_spelling(&old).map(|new| (old, new))).collect();
    if !renamed.is_empty() {
        let dir = path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let backup = dir.join(SPELLING_BACKUP);
        if !backup.exists() && path.exists() {
            conn.execute("VACUUM INTO ?1", params![backup.to_string_lossy()]).map_err(|e| e.to_string())?;
        }
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut report = String::new();
        let (mut moved, mut gone) = (0usize, 0usize);
        for (old, new) in &renamed {
            // The offers under the new name already go first, then the rest is renamed.
            let g = tx
                .execute(
                    "DELETE FROM obs WHERE item = ?1 AND EXISTS (SELECT 1 FROM obs o WHERE o.id != obs.id AND o.item_key = ?2 AND o.kind = obs.kind AND o.price = obs.price
                         AND o.map = obs.map AND o.server = obs.server AND o.shop = obs.shop AND o.merchant = obs.merchant AND o.hour = obs.hour AND o.piece = obs.piece)",
                    params![old, new.to_lowercase()],
                )
                .map_err(|e| e.to_string())?;
            let m = tx.execute("UPDATE obs SET item = ?1, item_key = ?2 WHERE item = ?3", params![new, new.to_lowercase(), old]).map_err(|e| e.to_string())?;
            // The list's name too where only the case changed ("+7 Sting hat"): the key stays.
            tx.execute("UPDATE items SET item = ?1 WHERE item_key = ?2", params![new, new.to_lowercase()]).map_err(|e| e.to_string())?;
            report.push_str(&format!("{old};{new};{m};{g}\r\n"));
            (moved, gone) = (moved + m, gone + g);
        }
        tx.execute_batch(
            "INSERT OR IGNORE INTO items (item_key, item, count, last_seen) SELECT item_key, item, 0, 0 FROM obs GROUP BY item_key;
             DELETE FROM items WHERE item_key NOT IN (SELECT item_key FROM obs);
             UPDATE items SET count = (SELECT COUNT(*) FROM obs WHERE obs.item_key = items.item_key),
                 last_seen = (SELECT MAX(seen_at) FROM obs WHERE obs.item_key = items.item_key);",
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        let head = format!(
            "Items in der Schreibweise des Spiels am {} ({} Items, {moved} Einträge umbenannt, {gone} schon unter dem neuen Namen da und herausgenommen, vorher gesichert in {SPELLING_BACKUP}):\r\nItem vorher;Item jetzt;Einträge umbenannt;herausgenommen\r\n",
            chrono::Local::now().format("%d.%m.%Y %H:%M"),
            renamed.len()
        );
        let _ = std::fs::write(dir.join(SPELLING_REPORT), head + &report);
    }
    conn.execute_batch("PRAGMA user_version = 8;").map_err(|e| e.to_string())
}

/// A list kept as one text (`AFFIX_SEP` between), as a list.
fn split_list(text: &str) -> Vec<String> {
    text.split(AFFIX_SEP).filter(|a| !a.trim().is_empty()).map(String::from).collect()
}

/// The pieces of a piece of gear that count as alike (`ItemHit::variant`): the same cards, in
/// whatever order, and the same random options and enchants. Materials and cards are one entry
/// per item.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Variant {
    pub cards: Vec<String>,
    pub affixes: Vec<String>,
}

impl Variant {
    /// From the columns `cards` and `affixes` of a row.
    fn of(cards: &str, affixes: &str) -> Variant {
        let mut cards = split_list(cards);
        cards.sort();
        Variant { cards, affixes: split_list(affixes) }
    }

    /// From a request's `variant=1` with its `card=` and `affix=` (each as often as there are),
    /// spelt as rows keep them; `None` without `variant=1` (all pieces of the item).
    fn asked(req: &Request) -> Option<Variant> {
        if req.param("variant") != Some("1") {
            return None;
        }
        let all = |name: &str| -> Vec<String> { req.query.iter().filter(|(k, _)| k == name).map(|(_, v)| v.clone()).take(10).collect() };
        let cards: Vec<String> = all("card").iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect();
        Some(Variant::of(&cards.join(AFFIX_SEP), &affix_text(&all("affix"))))
    }

    fn holds(v: Option<&Variant>, cards: &str, affixes: &str) -> bool {
        v.is_none_or(|v| *v == Variant::of(cards, affixes))
    }
}

/// The options of a piece as one text: at most 6, each at most 60 characters.
fn affix_text(affixes: &[String]) -> String {
    affixes
        .iter()
        .map(|a| a.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "/").chars().filter(|c| !c.is_control()).take(60).collect::<String>())
        .filter(|a| !a.is_empty())
        // Up to five random options and the enchantments in the slots.
        .take(10)
        .collect::<Vec<_>>()
        .join(AFFIX_SEP)
}

/// The log of changes of the offers for the feed to other sites (`partnerfeed`): the database
/// itself writes it, with triggers on `obs`, so no insert, update or removal is missed, whoever
/// makes it (the uploads, the repairs at the start, a hand-made `DELETE`). One row per offer with
/// the number of its latest change (`seq`, counting up over the whole log); a removed offer keeps
/// its row, so the sites hear of it. Where each site stands in it is in `partners` (`url`, the
/// last change it took, offers taken all told, when). An update of a column the sites never get
/// (`reader`, `checked`, `piece`) and an update that changes nothing are no change.
/// The first time (a database of 1.3.203 or older) every offer there is goes in, in the order it
/// was stored: a site seen for the first time gets the whole market.
///
/// The triggers write without a conflict clause of their own: in SQLite the clause of the
/// statement that fires a trigger takes the place of those in its body. Up to 1.3.236 they wrote
/// `INSERT OR REPLACE`, and every `UPDATE OR IGNORE obs` (the Shop Search's hits tied to their
/// store, a store's title spread to its rows, see `link_search_and_store`) made that an
/// `INSERT OR IGNORE`, which kept the offer's old number: the sites never heard of the change.
/// So did an `INSERT OR IGNORE INTO obs` of an upload that got the id of an offer removed just
/// before (the highest id is given again). Each trigger is made anew at every start.
fn feed_log(conn: &Connection) -> Result<(), String> {
    let fresh = !conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'feed'").and_then(|mut s| s.exists([])).map_err(|e| e.to_string())?;
    let next = "(SELECT ifnull(max(seq), 0) + 1 FROM feed)";
    // The offer's row gets the next number, or comes in with it: no statement that can conflict.
    let log = |id: &str| format!("UPDATE feed SET seq = {next} WHERE obs = {id}; INSERT INTO feed (obs, seq) SELECT {id}, {next} WHERE NOT EXISTS (SELECT 1 FROM feed WHERE obs = {id});");
    let changed = ["item", "kind", "price", "amount", "map", "server", "seen_at", "shop", "merchant", "affixes", "cards", "source", "pos_x", "pos_y", "enchants", "slots"];
    let when = changed.iter().map(|c| format!("NEW.{c} IS NOT OLD.{c}")).collect::<Vec<_>>().join(" OR ");
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS feed (obs INTEGER PRIMARY KEY, seq INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS feed_seq ON feed(seq);
         CREATE TABLE IF NOT EXISTS partners (url TEXT PRIMARY KEY, seq INTEGER NOT NULL DEFAULT 0, sent INTEGER NOT NULL DEFAULT 0, last_ok INTEGER);
         {seed}
         DROP TRIGGER IF EXISTS feed_insert;
         DROP TRIGGER IF EXISTS feed_update;
         DROP TRIGGER IF EXISTS feed_delete;
         CREATE TRIGGER feed_insert AFTER INSERT ON obs BEGIN
             {new}
         END;
         CREATE TRIGGER feed_update AFTER UPDATE OF {cols} ON obs WHEN {when} BEGIN
             {new}
         END;
         CREATE TRIGGER feed_delete AFTER DELETE ON obs BEGIN
             {old}
         END;",
        seed = if fresh { "INSERT OR IGNORE INTO feed (obs, seq) SELECT id, id FROM obs;" } else { "" },
        cols = changed.join(", "),
        new = log("NEW.id"),
        old = log("OLD.id"),
    ))
    .map_err(|e| e.to_string())
}

/// Version 9: every offer there is goes to the sites once more with a new number, the oldest
/// first. Which of them changed unheard up to 1.3.236 (see `feed_log`) no log tells: the sites
/// keep the state with the highest number per offer, so the whole market again is safe and
/// leaves none out. Removed offers were heard of (a `DELETE` kept its trigger's clause).
fn feed_resend(conn: &Connection) -> Result<(), String> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if version >= 9 {
        return Ok(());
    }
    let last: i64 = conn.query_row("SELECT ifnull(max(seq), 0) FROM feed", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    conn.execute("INSERT OR REPLACE INTO feed (obs, seq) SELECT id, ?1 + id FROM obs", params![last]).map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA user_version = 9;").map_err(|e| e.to_string())
}

/// Copy of the database before the items got the names of the client's list of 06.11.2026, and
/// the list of what changed.
const CLIENT_ITEMS_BACKUP: &str = "markt-vor-clientitems.sqlite";
pub const CLIENT_ITEMS_REPORT: &str = "markt-clientitems.txt";

/// What version 10 does with the offers of an item (see [`client_items`]).
#[derive(Debug, PartialEq)]
enum ClientItem {
    /// Under this name of the client, with the item window the gear needs.
    Renamed(String),
    /// No item of the game: the offers go.
    Unknown,
}

/// What version 10 does with the offers kept under `item` (`None`: nothing). The client's
/// Hunter’s Cape (a garment, new with the patch of 29.10.2026) went in as "Hunter's Cap": a hat
/// of the NPC price table that Ragnarok Zero does not have, a letter off (`loot::Prices::game_item`
/// up to 1.3.274); players name their stores "Hunter's Cape …", and the options of these pieces
/// are a garment's (FLEE, MHP, "Damage Taken from … Monsters"). Items stored under the NPC
/// table's spelling because the client's list here did not have them yet go under the client's
/// ("Costume Ghost Bat" is "[Costume] Ghost Bat"). A name that is neither the client's nor a
/// crafted piece's ("Elemental Converter", "Concentration I") is no item of the game.
fn client_item(item: &str, db: &Prices) -> Option<ClientItem> {
    let (refine, rest) = market::split_refine(item);
    let refine = refine.filter(|r| *r > 0).map_or(String::new(), |r| format!("+{r} "));
    if rest.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>() == "hunterscap" {
        return Some(ClientItem::Renamed(format!("{refine}Hunter’s Cape")));
    }
    match canonical_item(item, db) {
        Some(name) if name != item => Some(ClientItem::Renamed(name)),
        Some(_) => None,
        None if market::crafted_from_name(item, &|n| db.exact_game_item(n)).is_some() => None,
        None => Some(ClientItem::Unknown),
    }
}

/// Version 10: the offers kept up to 1.3.274 under names of the NPC price table that the client
/// does not show go under the client's names (`client_item`), and the offers of an item renamed so
/// that is gear needing its item window (`gear::bare` aside) stay only with the window read: with
/// options read they count as read (like `gear_needs_window`), the rest of a vending store goes. On
/// 06.11.2026: 290 offers of "Hunter's Cap", 137 of them without the window, and two of "Costume
/// Ghost Bat" without it; six offers of names no item has. Once, with a copy of the database
/// before (`markt-vor-clientitems.sqlite`); `markt-clientitems.txt` lists what changed.
fn client_items(conn: &Connection, path: &std::path::Path) -> Result<(), String> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if version >= 10 {
        return Ok(());
    }
    let items: Vec<String> = conn
        .prepare("SELECT DISTINCT item FROM obs ORDER BY item")
        .and_then(|mut s| s.query_map([], |r| r.get(0)).map(|rows| rows.filter_map(Result::ok).collect()))
        .map_err(|e| e.to_string())?;
    let db = Prices::embedded();
    let plan: Vec<(String, ClientItem)> = items.into_iter().filter_map(|old| client_item(&old, &db).map(|what| (old, what))).collect();
    if !plan.is_empty() {
        let dir = path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let backup = dir.join(CLIENT_ITEMS_BACKUP);
        if !backup.exists() && path.exists() {
            conn.execute("VACUUM INTO ?1", params![backup.to_string_lossy()]).map_err(|e| e.to_string())?;
        }
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut report = String::new();
        let (mut moved, mut windowless, mut unknown) = (0usize, 0usize, 0usize);
        for (old, what) in &plan {
            match what {
                ClientItem::Renamed(new) => {
                    let key = new.to_lowercase();
                    // The offers under the new name already go first, then the rest is renamed.
                    let twice = tx
                        .execute(
                            "DELETE FROM obs WHERE item = ?1 AND EXISTS (SELECT 1 FROM obs o WHERE o.id != obs.id AND o.item_key = ?2 AND o.kind = obs.kind AND o.price = obs.price
                                 AND o.map = obs.map AND o.server = obs.server AND o.shop = obs.shop AND o.merchant = obs.merchant AND o.hour = obs.hour AND o.piece = obs.piece)",
                            params![old, key],
                        )
                        .map_err(|e| e.to_string())?;
                    let m = tx.execute("UPDATE obs SET item = ?1, item_key = ?2 WHERE item = ?3", params![new, key, old]).map_err(|e| e.to_string())?;
                    let mut gone = 0;
                    if crate::gear::is_gear(new) && !crate::gear::bare(new) {
                        tx.execute("UPDATE obs SET checked = 1 WHERE item_key = ?1 AND kind = 0 AND checked = 0 AND affixes != ''", params![key]).map_err(|e| e.to_string())?;
                        gone = tx.execute("DELETE FROM obs WHERE item_key = ?1 AND kind = 0 AND checked = 0", params![key]).map_err(|e| e.to_string())?;
                    }
                    tx.execute("UPDATE items SET item = ?1 WHERE item_key = ?2", params![new, key]).map_err(|e| e.to_string())?;
                    report.push_str(&format!("{old};{new};{};{twice};{gone}\r\n", m - gone));
                    (moved, windowless) = (moved + m - gone, windowless + gone);
                }
                ClientItem::Unknown => {
                    let g = tx.execute("DELETE FROM obs WHERE item = ?1", params![old]).map_err(|e| e.to_string())?;
                    report.push_str(&format!("{old};kein Item des Spiels;0;0;{g}\r\n"));
                    unknown += g;
                }
            }
        }
        tx.execute_batch(
            "INSERT OR IGNORE INTO items (item_key, item, count, last_seen) SELECT item_key, item, 0, 0 FROM obs GROUP BY item_key;
             DELETE FROM items WHERE item_key NOT IN (SELECT item_key FROM obs);
             UPDATE items SET count = (SELECT COUNT(*) FROM obs WHERE obs.item_key = items.item_key),
                 last_seen = (SELECT MAX(seen_at) FROM obs WHERE obs.item_key = items.item_key);",
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        let head = format!(
            "Items mit den Namen des Clients am {} ({} Items, {moved} Einträge umbenannt, {windowless} Ausrüstung ohne Itemfenster und {unknown} ohne Item des Spiels herausgenommen, vorher gesichert in {CLIENT_ITEMS_BACKUP}):\r\nItem vorher;Item jetzt;Einträge umbenannt;schon unter dem neuen Namen da;ohne Itemfenster oder Item herausgenommen\r\n",
            chrono::Local::now().format("%d.%m.%Y %H:%M"),
            plan.len()
        );
        let _ = std::fs::write(dir.join(CLIENT_ITEMS_REPORT), head + &report);
    }
    conn.execute_batch("PRAGMA user_version = 10;").map_err(|e| e.to_string())
}

impl Db {
    pub fn open(path: &std::path::Path) -> Result<Db, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS obs (
                id INTEGER PRIMARY KEY,
                item TEXT NOT NULL,
                item_key TEXT NOT NULL,
                kind INTEGER NOT NULL,
                price INTEGER NOT NULL,
                amount INTEGER,
                map TEXT NOT NULL DEFAULT '',
                server TEXT NOT NULL DEFAULT '',
                seen_at INTEGER NOT NULL,
                hour INTEGER NOT NULL,
                received_at INTEGER NOT NULL,
                install TEXT NOT NULL,
                shop TEXT NOT NULL DEFAULT '',
                merchant TEXT NOT NULL DEFAULT '',
                affixes TEXT NOT NULL DEFAULT '',
                cards TEXT NOT NULL DEFAULT '',
                source TEXT NOT NULL DEFAULT '',
                checked INTEGER NOT NULL DEFAULT 0,
                pos_x INTEGER,
                pos_y INTEGER,
                enchants TEXT,
                slots TEXT,
                reader TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS obs_item ON obs(item_key, seen_at);
            CREATE TABLE IF NOT EXISTS items (
                item_key TEXT PRIMARY KEY,
                item TEXT NOT NULL,
                count INTEGER NOT NULL,
                last_seen INTEGER NOT NULL
            );
            ",
        )
        .map_err(|e| e.to_string())?;
        // Version 1 had no store titles, version 2 no merchants and options, 1.3.5 no cards, up to
        // 1.3.47 no place where the store was read (`pos_x`, `pos_y`, NULL when not known), and up
        // to 1.3.51 nothing told the enchantments among the options (`enchants`, the last of
        // `affixes`) nor up to 1.3.54 the slots in their places (`slots`; both NULL when not
        // known), and up to 1.3.97 nothing named the character whose window read the row
        // (`reader`, empty when not known), and up to 1.3.149 nothing told two pieces of the same
        // item at the same price in one store apart (`piece`, see `insert_from`; empty for the
        // first): the columns come in.
        // The same price of two merchants within the hour is two offers.
        for (col, def) in [("shop", "TEXT NOT NULL DEFAULT ''"), ("merchant", "TEXT NOT NULL DEFAULT ''"), ("affixes", "TEXT NOT NULL DEFAULT ''"), ("cards", "TEXT NOT NULL DEFAULT ''"), ("source", "TEXT NOT NULL DEFAULT ''"), ("checked", "INTEGER NOT NULL DEFAULT 0"), ("pos_x", "INTEGER"), ("pos_y", "INTEGER"), ("enchants", "TEXT"), ("slots", "TEXT"), ("reader", "TEXT NOT NULL DEFAULT ''"), ("piece", "TEXT NOT NULL DEFAULT ''")] {
            let has = conn
                .prepare("SELECT name FROM pragma_table_info('obs') WHERE name = ?1")
                .and_then(|mut s| s.exists([col]))
                .map_err(|e| e.to_string())?;
            if !has {
                conn.execute_batch(&format!("ALTER TABLE obs ADD COLUMN {} {};", col, def)).map_err(|e| e.to_string())?;
            }
        }
        // Trackers before 1.2.3 took the window's title "Merchant Shop - Name" for the store's
        // title: the name is the merchant.
        let mixed: Vec<(i64, String)> = conn
            .prepare("SELECT id, shop FROM obs WHERE merchant = '' AND (lower(shop) LIKE '%merchant%shop%' OR lower(shop) LIKE '%buying%store%')")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.filter_map(Result::ok).collect()))
            .map_err(|e| e.to_string())?;
        for (id, shop) in mixed {
            if let Some(name) = market::merchant_in_title(&shop) {
                let _ = conn.execute("UPDATE OR IGNORE obs SET merchant = ?1, shop = '' WHERE id = ?2", params![name, id]);
            }
        }
        // One offer per piece: two pieces of gear with other options at the same price are two.
        conn.execute_batch(
            "DROP INDEX IF EXISTS obs_once;
             DROP INDEX IF EXISTS obs_once_shop;
             DROP INDEX IF EXISTS obs_once_seller;
             CREATE UNIQUE INDEX IF NOT EXISTS obs_once_piece ON obs(item_key, kind, price, map, server, shop, merchant, hour, piece);",
        )
        .map_err(|e| e.to_string())?;
        feed_log(&conn)?;
        clean_up(&conn, path)?;
        full_map_names(&conn, path)?;
        gear_needs_window(&conn, path)?;
        mend_merchant_names(&conn, path)?;
        settle_titles(&conn, path, chrono::Utc::now().timestamp())?;
        crafted_names(&conn, path)?;
        game_spellings(&conn, path)?;
        feed_resend(&conn)?;
        client_items(&conn, path)?;
        // The map values (see `mapshare`): one row per piece, its items beside it with their NPC
        // value as the server's item list gives it.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS hunts (
                id INTEGER PRIMARY KEY,
                install TEXT NOT NULL,
                char_key TEXT NOT NULL,
                map TEXT NOT NULL,
                map_key TEXT NOT NULL,
                server TEXT NOT NULL DEFAULT '',
                level INTEGER,
                party INTEGER NOT NULL DEFAULT 0,
                from_at INTEGER NOT NULL,
                to_at INTEGER NOT NULL,
                received_at INTEGER NOT NULL,
                loot_secs REAL NOT NULL,
                weight_secs REAL NOT NULL,
                weight_gain REAL NOT NULL,
                exp_secs REAL NOT NULL,
                base_exp REAL NOT NULL,
                kill_secs REAL NOT NULL,
                kills INTEGER NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS hunts_once ON hunts(install, char_key, map_key, from_at);
            CREATE INDEX IF NOT EXISTS hunts_map ON hunts(map_key, to_at);
            CREATE INDEX IF NOT EXISTS hunts_time ON hunts(to_at);
            CREATE TABLE IF NOT EXISTS hunt_items (
                hunt INTEGER NOT NULL REFERENCES hunts(id) ON DELETE CASCADE,
                item TEXT NOT NULL,
                item_key TEXT NOT NULL,
                amount INTEGER NOT NULL,
                npc INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS hunt_items_hunt ON hunt_items(hunt);",
        )
        .map_err(|e| e.to_string())?;
        // Up to 1.3.124 no piece named the character's class (`class`, NULL when not known).
        let has_class = conn.prepare("SELECT name FROM pragma_table_info('hunts') WHERE name = 'class'").and_then(|mut s| s.exists([])).map_err(|e| e.to_string())?;
        if !has_class {
            conn.execute_batch("ALTER TABLE hunts ADD COLUMN class TEXT;").map_err(|e| e.to_string())?;
        }
        // The spans of the EXP bar (see `needbook`, `mapshare::Stretch`): what each level of the
        // game needs, added up per character and level (`tools/exptabelle.py`).
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS exp_stretches (
                id INTEGER PRIMARY KEY,
                install TEXT NOT NULL,
                client TEXT NOT NULL DEFAULT '',
                char_key TEXT NOT NULL,
                level INTEGER NOT NULL,
                len INTEGER NOT NULL,
                from_px INTEGER NOT NULL,
                to_px INTEGER NOT NULL,
                lines REAL NOT NULL,
                from_at INTEGER NOT NULL,
                to_at INTEGER NOT NULL,
                received_at INTEGER NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS exp_stretches_once ON exp_stretches(install, char_key, level, from_at, from_px);
            CREATE INDEX IF NOT EXISTS exp_stretches_level ON exp_stretches(level, to_at);",
        )
        .map_err(|e| e.to_string())?;
        // Every tracker heard of: its version and the switch for automatic updates (see
        // `Db::seen`).
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS installs (
                install TEXT PRIMARY KEY,
                version TEXT NOT NULL DEFAULT '',
                auto INTEGER,
                first_seen INTEGER NOT NULL,
                last_seen INTEGER NOT NULL
            );",
        )
        .map_err(|e| e.to_string())?;
        let distrust = loot_distrust(&conn)?;
        loot_map_names(&conn, path, &distrust)?;
        Ok(Db { conn, items: Prices::embedded(), dir: path.parent().map(std::path::Path::to_path_buf), counts: Counts::default(), distrust })
    }

    /// A tracker was heard of: its version (left as it was when it names none or no proper one)
    /// and, from its update line, whether automatic updates are on.
    pub fn seen(&self, install: &str, version: &str, auto: Option<bool>, now: i64) -> Result<(), String> {
        if !valid_install(install) {
            return Ok(());
        }
        let version = crate::update::Version::parse(version).map(|v| v.to_string()).unwrap_or_default();
        self.conn
            .execute(
                "INSERT INTO installs (install, version, auto, first_seen, last_seen) VALUES (?1, ?2, ?3, ?4, ?4)
                 ON CONFLICT(install) DO UPDATE SET version = CASE WHEN ?2 <> '' THEN ?2 ELSE version END, auto = COALESCE(?3, auto), last_seen = MAX(last_seen, ?4)",
                params![install, version, auto.map(i64::from), now],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The trackers heard of in the last week, the latest first: what each named of itself, and
    /// what it sent in the last 24 hours. Also those that sent prices or map values but never
    /// named themselves (before 1.3.109).
    pub fn installs(&self, now: i64) -> Result<Vec<InstallRow>, String> {
        let (day, week) = (now - 86_400, now - 7 * 86_400);
        let e = |e: rusqlite::Error| e.to_string();
        let mut all: BTreeMap<String, InstallRow> = BTreeMap::new();
        let row = |all: &mut BTreeMap<String, InstallRow>, install: String, seen: i64| {
            let r = all.entry(install.clone()).or_insert_with(|| InstallRow { install, first_seen: seen, last_seen: seen, ..Default::default() });
            r.last_seen = r.last_seen.max(seen);
            r.first_seen = r.first_seen.min(seen);
        };
        let mut q = self.conn.prepare("SELECT install, version, auto, first_seen, last_seen FROM installs WHERE last_seen >= ?1").map_err(e)?;
        let named = q
            .query_map([week], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?)))
            .map_err(e)?;
        for n in named.filter_map(Result::ok) {
            all.insert(n.0.clone(), InstallRow { install: n.0, version: n.1, auto: n.2.map(|a| a != 0), first_seen: n.3, last_seen: n.4, ..Default::default() });
        }
        let mut q = self
            .conn
            .prepare(
                "SELECT install, MIN(received_at), MAX(received_at), SUM(source = '' AND received_at >= ?2), SUM(source LIKE 'search%' AND received_at >= ?2)
                 FROM obs WHERE received_at >= ?1 GROUP BY install",
            )
            .map_err(e)?;
        let sent = q.query_map([week, day], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?))).map_err(e)?;
        for (install, first, last, stores, search) in sent.filter_map(Result::ok) {
            row(&mut all, install.clone(), last);
            if let Some(r) = all.get_mut(&install) {
                r.first_seen = r.first_seen.min(first);
                r.stores_day = stores.max(0) as u64;
                r.search_day = search.max(0) as u64;
            }
        }
        let mut q = self.conn.prepare("SELECT install, MIN(received_at), MAX(received_at), SUM(received_at >= ?2) FROM hunts WHERE received_at >= ?1 GROUP BY install").map_err(e)?;
        let pieces = q.query_map([week, day], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))).map_err(e)?;
        for (install, first, last, day_pieces) in pieces.filter_map(Result::ok) {
            row(&mut all, install.clone(), last);
            if let Some(r) = all.get_mut(&install) {
                r.first_seen = r.first_seen.min(first);
                r.pieces_day = day_pieces.max(0) as u64;
            }
        }
        let mut q = self.conn.prepare("SELECT install, reader FROM obs WHERE received_at >= ?1 AND reader <> '' GROUP BY install, reader ORDER BY MAX(received_at) DESC").map_err(e)?;
        let chars = q.query_map([week], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(e)?;
        for (install, name) in chars.filter_map(Result::ok) {
            if let Some(r) = all.get_mut(&install) {
                r.chars.push(name);
            }
        }
        let mut rows: Vec<InstallRow> = all.into_values().collect();
        rows.sort_by(|a, b| b.last_seen.cmp(&a.last_seen).then_with(|| a.install.cmp(&b.install)));
        Ok(rows)
    }

    /// Checks and stores the map values of one upload. A piece sent again (the answer to the
    /// first try got lost) is kept once.
    pub fn insert_hunts(&mut self, install: &str, server: Option<&str>, pieces: &[Piece], now: i64) -> Result<UploadReply, String> {
        self.insert_hunts_from(install, "", server, pieces, now)
    }

    /// `insert_hunts` for an upload of the tracker version `client`, which `markt-abgelehnt.txt`
    /// names with what the server refused.
    pub fn insert_hunts_from(&mut self, install: &str, client: &str, server: Option<&str>, pieces: &[Piece], now: i64) -> Result<UploadReply, String> {
        let mut rep = UploadReply::default();
        let mut refused: Vec<String> = Vec::new();
        let Some(server) = label(server, 30) else {
            rep.rejected = pieces.len() as u32;
            refused.extend(pieces.iter().map(|p| refused_piece_line(install, client, p, "Server-Label unbrauchbar")));
            note_refused(self.dir.as_deref(), &refused);
            self.counts.rejected += rep.rejected as u64;
            return Ok(rep);
        };
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        for p in pieces {
            if crate::mapnames::canonical(&p.map).is_none() {
                rep.rejected += 1;
                refused.push(refused_piece_line(install, client, p, "keine Map des Spiels"));
                continue;
            }
            let Some((p, map, items)) = check_piece(p, &self.items, now) else {
                rep.rejected += 1;
                refused.push(refused_piece_line(install, client, p, "Map, Zeit oder Zahlen unbrauchbar"));
                continue;
            };
            // Where the loot was picked up (`lootmap`): the box of a town kept while the
            // character farmed elsewhere, one of several fields of a name.
            let map = match crate::lootmap::verdict(&map, items.iter().map(|(i, n, _)| (i.as_str(), *n)), p.kills, &self.distrust) {
                crate::lootmap::Verdict::Same => map,
                crate::lootmap::Verdict::Map(m) => m,
                crate::lootmap::Verdict::Unknown => {
                    rep.rejected += 1;
                    refused.push(refused_piece_line(install, client, &p, "Stadt ohne Monster, der Loot nennt keine Map"));
                    continue;
                }
            };
            self.distrust.extend(crate::lootmap::contradicted(&map, items.iter().map(|(i, _, _)| i.as_str())));
            let n = tx
                .execute(
                    "INSERT OR IGNORE INTO hunts (install, char_key, map, map_key, server, level, party, from_at, to_at, received_at,
                        loot_secs, weight_secs, weight_gain, exp_secs, base_exp, kill_secs, kills, class)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
                    params![
                        install,
                        p.char_key,
                        map,
                        map.to_lowercase(),
                        server,
                        p.level.map(|l| l as i64),
                        p.party as i64,
                        p.from,
                        p.to,
                        now,
                        p.loot_secs,
                        p.weight_secs,
                        p.weight_gain,
                        p.exp_secs,
                        p.base_exp,
                        p.kill_secs,
                        p.kills as i64,
                        p.class
                    ],
                )
                .map_err(|e| e.to_string())?;
            if n == 0 {
                rep.duplicates += 1;
                continue;
            }
            let id = tx.last_insert_rowid();
            for (item, amount, npc) in items {
                tx.execute("INSERT INTO hunt_items (hunt, item, item_key, amount, npc) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, item, item.to_lowercase(), amount as i64, npc as i64])
                    .map_err(|e| e.to_string())?;
            }
            rep.accepted += 1;
        }
        tx.commit().map_err(|e| e.to_string())?;
        note_refused(self.dir.as_deref(), &refused);
        self.counts.accepted += rep.accepted as u64;
        self.counts.duplicates += rep.duplicates as u64;
        self.counts.rejected += rep.rejected as u64;
        Ok(rep)
    }

    /// Spans of the EXP bar from one upload: those `Stretch::valid` takes, each once (a
    /// tracker that sends again after a lost answer). Returns how many were new.
    pub fn insert_stretches(&mut self, install: &str, client: &str, stretches: &[mapshare::Stretch], now: i64) -> Result<u32, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let mut new = 0;
        for s in stretches.iter().filter(|s| s.valid(now)) {
            new += tx
                .execute(
                    "INSERT OR IGNORE INTO exp_stretches (install, client, char_key, level, len, from_px, to_px, lines, from_at, to_at, received_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![install, client, s.char_key, s.level, s.len, s.from_px, s.to_px, s.lines, s.from, s.to, now],
                )
                .map_err(|e| e.to_string())? as u32;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(new)
    }

    /// Pieces stored.
    pub fn hunt_count(&self) -> u64 {
        self.conn.query_row("SELECT COUNT(*) FROM hunts", [], |r| r.get::<_, i64>(0)).map_or(0, |n| n.max(0) as u64)
    }

    /// Market price of each item (the median of the vending shops of the last 7 days, else of
    /// the buying stores), for the items asked.
    fn market_values(&self, items: impl Iterator<Item = String>, server: &str, now: i64) -> HashMap<String, Option<u64>> {
        let mut out = HashMap::new();
        for item in items {
            if !out.contains_key(&item) {
                let v = self.prices(&item, server, now).ok().flatten().and_then(|p| p.value());
                out.insert(item, v);
            }
        }
        out
    }

    /// The price book the loot of `items` is valued with: the question's settings and own prices
    /// (an item's own price whatever the case of its name) and the market prices of the items.
    fn price_book(&self, items: &[String], prices: &PriceBook, server: &str, now: i64) -> PriceBook {
        let own: HashMap<String, u32> = prices.custom.iter().map(|(item, p)| (item.to_lowercase(), *p)).collect();
        let market = self.market_values(items.iter().cloned(), server, now);
        PriceBook {
            custom: items.iter().filter_map(|item| Some((item.clone(), *own.get(&item.to_lowercase())?))).collect(),
            market: market.into_iter().filter_map(|(item, v)| Some((item, v?.min(u32::MAX as u64) as u32))).collect(),
            ..prices.clone()
        }
    }

    /// Every character's totals per map (map key -> (map, characters)) for the pieces of the
    /// last `days` days that pass the filter; `map_key` limits it to one map.
    fn hunt_totals(&self, f: &HuntFilter, map_key: Option<&str>, now: i64) -> Result<BTreeMap<String, (String, Vec<CharTotals>)>, String> {
        let since = now - f.days as i64 * 86_400;
        let where_ = "h.to_at >= ?1 AND (?2 = '' OR h.server = ?2) AND (?3 IS NULL OR h.map_key = ?3)
             AND (?4 = 0 OR (h.level IS NOT NULL AND h.level >= ?4)) AND (?5 = 0 OR (h.level IS NOT NULL AND h.level <= ?5))
             AND (?6 = 0 OR h.party = 0)";
        let args = params![since, f.server, map_key, f.level_min as i64, f.level_max as i64, f.solo as i64];
        type Key = (String, String, String);
        let mut chars: BTreeMap<Key, (String, CharTotals)> = BTreeMap::new();
        {
            let mut st = self
                .conn
                .prepare(&format!(
                    "SELECT h.map_key, h.install, h.char_key, MAX(h.map), MAX(h.level),
                        SUM(max(h.loot_secs, h.weight_secs, h.exp_secs, h.kill_secs)), SUM(h.loot_secs), SUM(h.weight_secs), SUM(h.weight_gain),
                        SUM(h.exp_secs), SUM(h.base_exp), SUM(h.kill_secs), SUM(h.kills), MAX(h.to_at), MAX(h.party),
                        (SELECT c.class FROM hunts c WHERE c.install = h.install AND c.char_key = h.char_key AND c.map_key = h.map_key AND c.class IS NOT NULL
                         ORDER BY c.to_at DESC LIMIT 1)
                     FROM hunts h WHERE {} GROUP BY h.map_key, h.install, h.char_key",
                    where_
                ))
                .map_err(|e| e.to_string())?;
            let rows = st
                .query_map(args, |r| {
                    Ok((
                        (r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?),
                        r.get::<_, String>(3)?,
                        CharTotals {
                            player: r.get(1)?,
                            level: r.get::<_, Option<i64>>(4)?.map(|l| l.clamp(0, 1000) as u32),
                            secs: r.get(5)?,
                            loot_secs: r.get(6)?,
                            weight_secs: r.get(7)?,
                            weight_gain: r.get(8)?,
                            exp_secs: r.get(9)?,
                            base_exp: r.get(10)?,
                            kill_secs: r.get(11)?,
                            kills: r.get::<_, i64>(12)? as f64,
                            last: r.get(13)?,
                            party: r.get::<_, i64>(14)? != 0,
                            class: r.get(15)?,
                            ..Default::default()
                        },
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (k, map, t) = row.map_err(|e| e.to_string())?;
                chars.insert(k, (map, t));
            }
        }
        // The loot of each character, valued at NPC prices and at the prices asked for.
        let mut loot: Vec<(Key, String, u64, u64)> = Vec::new();
        {
            let mut st = self
                .conn
                .prepare(&format!(
                    "SELECT h.map_key, h.install, h.char_key, MAX(i.item), SUM(i.amount), SUM(i.npc)
                     FROM hunt_items i JOIN hunts h ON h.id = i.hunt WHERE {} GROUP BY h.map_key, h.install, h.char_key, i.item_key",
                    where_
                ))
                .map_err(|e| e.to_string())?;
            let rows = st
                .query_map(args, |r| Ok(((r.get(0)?, r.get(1)?, r.get(2)?), r.get::<_, String>(3)?, r.get::<_, i64>(4)?.max(0) as u64, r.get::<_, i64>(5)?.max(0) as u64)))
                .map_err(|e| e.to_string())?;
            for row in rows {
                loot.push(row.map_err(|e| e.to_string())?);
            }
        }
        let items: Vec<String> = loot.iter().map(|l| l.1.clone()).collect();
        let book = self.price_book(&items, &f.prices, &f.server, now);
        for (k, item, amount, npc) in loot {
            if let Some((_, t)) = chars.get_mut(&k) {
                t.zeny_npc += npc as f64;
                t.zeny_market += (book.value(&item, amount, npc) as f64).min(MAX_VALUE);
            }
        }
        let mut maps: BTreeMap<String, (String, Vec<CharTotals>)> = BTreeMap::new();
        for ((map_key, _, _), (map, t)) in chars {
            maps.entry(map_key).or_insert_with(|| (map, Vec::new())).1.push(t);
        }
        Ok(maps)
    }

    /// The maps farmed in the last `days` days, best first (see `mapshare::rank`).
    pub fn ranking(&self, f: &HuntFilter, now: i64) -> Result<Vec<MapRank>, String> {
        let mut out: Vec<MapRank> = self.hunt_totals(f, None, now)?.values().map(|(map, chars)| mapshare::rank(map, chars)).collect();
        mapshare::sort_ranking(&mut out);
        Ok(out)
    }

    /// One map: its ranking row and what drops there, the most worth per hour first. `None`
    /// when nobody farmed it in that time.
    pub fn map_detail(&self, map: &str, f: &HuntFilter, now: i64) -> Result<Option<MapDetail>, String> {
        let key = map.trim().to_lowercase();
        let totals = self.hunt_totals(f, Some(&key), now)?;
        let Some((name, chars)) = totals.get(&key) else { return Ok(None) };
        let rank = mapshare::rank(name, chars);
        let since = now - f.days as i64 * 86_400;
        let loot_secs: f64 = chars.iter().map(|c| c.loot_secs).sum();
        let mut st = self
            .conn
            .prepare(
                "SELECT MAX(i.item), SUM(i.amount), SUM(i.npc) FROM hunt_items i JOIN hunts h ON h.id = i.hunt
                 WHERE h.to_at >= ?1 AND (?2 = '' OR h.server = ?2) AND h.map_key = ?3
                   AND (?4 = 0 OR (h.level IS NOT NULL AND h.level >= ?4)) AND (?5 = 0 OR (h.level IS NOT NULL AND h.level <= ?5))
                   AND (?6 = 0 OR h.party = 0)
                 GROUP BY i.item_key",
            )
            .map_err(|e| e.to_string())?;
        let rows: Vec<(String, u64, u64)> = st
            .query_map(params![since, f.server, key, f.level_min as i64, f.level_max as i64, f.solo as i64], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?.max(0) as u64, r.get::<_, i64>(2)?.max(0) as u64)))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        let names: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
        let book = self.price_book(&names, &f.prices, &f.server, now);
        let hours = (loot_secs / 3600.0).max(1e-9);
        let mut items: Vec<MapItem> = rows
            .into_iter()
            .map(|(item, amount, npc)| {
                let value = book.value(&item, amount, npc) as f64;
                MapItem { npc: npc / amount.max(1), market: book.market.get(&item).map(|m| *m as u64), per_h: amount as f64 / hours, zeny_per_h: value / hours, amount, item }
            })
            .collect();
        items.sort_by(|a, b| b.zeny_per_h.total_cmp(&a.zeny_per_h).then(b.amount.cmp(&a.amount)));
        items.truncate(MAP_ITEMS);
        Ok(Some(MapDetail { rank, items }))
    }

    pub fn count(&self) -> u64 {
        self.conn.query_row("SELECT COUNT(*) FROM obs", [], |r| r.get::<_, i64>(0)).map_or(0, |n| n.max(0) as u64)
    }

    /// The changes of the offers after the change `seq` (see [`feed_log`]), oldest first, at most
    /// `limit`: each offer as it is now, `row: None` for one removed.
    pub fn feed_after(&self, seq: i64, limit: usize) -> Result<Vec<crate::partnerfeed::Change>, String> {
        let mut q = self
            .conn
            .prepare(
                "SELECT f.seq, f.obs, o.item, o.kind, o.price, o.amount, o.map, o.server, o.seen_at, o.shop, o.merchant, o.affixes, o.cards, o.source, o.pos_x, o.pos_y, o.enchants, o.slots
                 FROM feed f LEFT JOIN obs o ON o.id = f.obs WHERE f.seq > ?1 ORDER BY f.seq LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = q
            .query_map(params![seq, limit.min(i64::MAX as usize) as i64], |r| {
                let item: Option<String> = r.get(2)?;
                let row = match item {
                    None => None,
                    Some(item) => Some(crate::partnerfeed::Row {
                        item,
                        kind: if r.get::<_, i64>(3)? == kind_code(StoreKind::Buying) { StoreKind::Buying } else { StoreKind::Vending },
                        price: r.get::<_, i64>(4)?.max(0) as u64,
                        amount: r.get::<_, Option<i64>>(5)?.and_then(|a| u32::try_from(a).ok()),
                        map: r.get(6)?,
                        server: r.get(7)?,
                        seen_at: r.get(8)?,
                        shop: r.get(9)?,
                        merchant: r.get(10)?,
                        affixes: split_list(&r.get::<_, String>(11)?),
                        cards: split_list(&r.get::<_, String>(12)?),
                        source: r.get(13)?,
                        pos: cell(r.get(14)?, r.get(15)?),
                        enchants: r.get::<_, Option<String>>(16)?.map(|e| split_list(&e)),
                        slots: r.get::<_, Option<String>>(17)?.map(|e| split_list(&e)),
                    }),
                };
                Ok(crate::partnerfeed::Change { seq: r.get(0)?, id: r.get(1)?, row })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    /// Changes after the change `seq`.
    pub fn feed_waiting(&self, seq: i64) -> Result<u64, String> {
        self.conn.query_row("SELECT COUNT(*) FROM feed WHERE seq > ?1", params![seq], |r| r.get::<_, i64>(0)).map(|n| n.max(0) as u64).map_err(|e| e.to_string())
    }

    /// A site's place in the log of changes (0: none sent yet, so it gets everything), the offers
    /// it took all told and when it last did.
    pub fn partner_place(&self, url: &str) -> Result<(i64, u64, Option<i64>), String> {
        self.conn
            .query_row("SELECT seq, sent, last_ok FROM partners WHERE url = ?1", params![url.trim()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?.max(0) as u64, r.get::<_, Option<i64>>(2)?)))
            .optional()
            .map(|p| p.unwrap_or((0, 0, None)))
            .map_err(|e| e.to_string())
    }

    /// The site took the changes up to `seq`, `offers` of them offers: its place moves there.
    /// Never back: two feeds of one database at once (the program restarting) may answer late.
    pub fn partner_sent(&self, url: &str, seq: i64, offers: u64, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO partners (url, seq, sent, last_ok) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(url) DO UPDATE SET seq = max(seq, excluded.seq), sent = sent + excluded.sent, last_ok = excluded.last_ok",
                params![url.trim(), seq, offers as i64, now],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Checks and stores the prices of one upload. The same store row seen by several players
    /// within the same hour is kept once (the unique index): it is one price, not several.
    pub fn insert(&mut self, install: &str, obs: &[Observation], now: i64) -> Result<UploadReply, String> {
        self.insert_from(install, "", obs, now)
    }

    /// `insert` for an upload of the tracker version `client`, which `markt-abgelehnt.txt` names
    /// with what the server refused.
    pub fn insert_from(&mut self, install: &str, client: &str, obs: &[Observation], now: i64) -> Result<UploadReply, String> {
        let mut rep = UploadReply::default();
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let mut inserted: Vec<Inserted> = Vec::new();
        let mut refused: Vec<String> = Vec::new();
        for o in obs {
            // A forged or brewed piece goes under its full name, its maker's in it, as the game
            // names it ("+8 Selling`Man's Gladius", `market::crafted_name`), with its options alone
            // as options: the tracker names maker, star crumbs and element in front of them
            // (`market::made_by`). Up to 1.3.171 they were kept as the plain item with "Hergestellt
            // von <Maker>" among the options (the user, 17.10.2026: "mit vollen Namen und Prefix
            // vom Schmied und den richtigen Affixen").
            let made = market::made_by(&o.affixes);
            let options = &o.affixes[made.as_ref().map_or(0, |m| m.3)..];
            let valid: Result<(String, String, String, String), &str> = (|| {
                let (item, base) = match &made {
                    Some((maker, stars, element, _)) => {
                        let base = canonical_item(&o.item, &self.items).ok_or("Item unbekannt")?;
                        if market::nameless_maker(maker) {
                            return Err("Hersteller noch nicht geladen (Nameless)");
                        }
                        if !market::maker_ok(maker) {
                            return Err("Hersteller kein Name eines Chars");
                        }
                        let c = market::Crafted { item: base.clone(), maker: maker.clone(), stars: stars.clone(), element: element.clone(), sure: true };
                        (market::crafted_name(&c), base)
                    }
                    None => match canonical_item(&o.item, &self.items) {
                        Some(item) => (item.clone(), item),
                        None => {
                            let c = market::crafted_from_name(&o.item, &|n| self.items.exact_game_item(n)).ok_or("Item unbekannt")?;
                            (market::crafted_name(&c), c.item)
                        }
                    },
                };
                if !(1..=market::MAX_PRICE).contains(&o.price) {
                    return Err("Preis außerhalb");
                }
                if !o.amount.is_none_or(|a| (1..=market::MAX_AMOUNT).contains(&a)) {
                    return Err("Menge außerhalb");
                }
                if o.seen_at < now - market::MAX_AGE_SECS {
                    return Err("zu alt");
                }
                if o.seen_at > now + 600 {
                    return Err("Zeit in der Zukunft (Uhr des PCs)");
                }
                let map = map_label(o.map.as_deref()).ok_or("keine Map des Spiels")?;
                let server = label(o.server.as_deref(), 30).ok_or("Server-Label unbrauchbar")?;
                Ok((item, base, map, server))
            })();
            // Cards that are no cards of the game are left out, the price stays.
            let cards = market::canonical_cards(&o.cards, &self.items).unwrap_or_default().join(AFFIX_SEP);
            let (item, base, map, server) = match valid {
                Ok(v) => v,
                Err(why) => {
                    rep.rejected += 1;
                    refused.push(refused_line(install, client, o, why));
                    continue;
                }
            };
            let key = item.to_lowercase();
            // A piece of gear may carry options or enchants only its item window shows: a price
            // without the window read says nothing and is not kept, from the shop search either.
            // Gear without options and enchantments by the game's rules needs no window. Nor does
            // a buying store's row: it asks for the item, whatever options it carries, and has no
            // item window to read (the tracker hands it on as it is; up to 1.3.140 the server
            // refused every one of them, NuclearCat's +8 Jur on 17.10.2026). A crafted piece by its
            // item: a forged weapon is gear.
            if crate::gear::is_gear(&base) && !o.checked && !crate::gear::bare(&base) && o.kind != StoreKind::Buying {
                rep.rejected += 1;
                refused.push(refused_line(install, client, o, "Ausrüstung ohne gelesenes Itemfenster"));
                continue;
            }
            let (mut shop, mut merchant, affixes) = (shop_title(o.shop.as_deref()), merchant_name(o.merchant.as_deref()), affix_text(options));
            // Trackers before 1.2.3 send the window's title "Merchant Shop - Name" as the store's.
            if merchant.is_empty() {
                if let Some(m) = market::merchant_in_title(&shop) {
                    merchant = merchant_name(Some(&m));
                    shop.clear();
                }
            }
            // A price nobody can be asked for (no merchant read) or found (no map) is no offer;
            // a hit of the game's shop search has neither, but its store's title, which the
            // search finds again.
            let search = o.source == market::SEARCH;
            let lacks = if search {
                shop.is_empty().then_some("Shop-Suche ohne Ladentitel")
            } else if merchant.is_empty() {
                Some("kein Händler gelesen")
            } else if map.is_empty() {
                Some("keine Map")
            } else {
                None
            };
            if let Some(why) = lacks {
                rep.rejected += 1;
                refused.push(refused_line(install, client, o, why));
                continue;
            }
            let source = if search { market::SEARCH } else { "" };
            // Where the character stood when the store was read: map cells as the client prints
            // them (three digits at most); none for a hit of the shop search, whose store stands
            // elsewhere.
            let pos = o.pos.filter(|&(x, y)| !search && x < 1000 && y < 1000).map(|(x, y)| (x as i64, y as i64));
            let (pos_x, pos_y) = (pos.map(|p| p.0), pos.map(|p| p.1));
            // Which options are enchantments: the last ones, as the tracker read them; a list that
            // is not the end of the options is not kept.
            let enchants = o.enchants.as_ref().map(|e| affix_text(e)).filter(|e| {
                let (all, end) = (split_list(&affixes), split_list(e));
                end.len() <= all.len() && all[all.len() - end.len()..] == end[..]
            });
            // The slots in their places: four at most, each empty, another picture, or one of the
            // enchantments in their order; else not kept.
            let slots = o.slots.as_ref().filter(|s| (1..=4).contains(&s.len())).and_then(|s| {
                let text = s.iter().map(|x| x.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "/")).collect::<Vec<_>>();
                let named: Vec<String> = text.iter().filter(|x| *x != market::SLOT_EMPTY && *x != market::SLOT_OTHER).cloned().collect();
                let fits = enchants.as_deref().is_some_and(|e| split_list(e) == named) && text.iter().all(|x| !x.is_empty() && x.chars().count() <= 60);
                fits.then(|| text.join(AFFIX_SEP))
            });
            let hour = o.seen_at.div_euclid(3600);
            let reader = merchant_name(o.reader.as_deref());
            // The rows kept of this item at this price in this store within the hour: the same
            // piece again (its options and cards fit, see `same_piece`) is no new offer; another
            // piece is one of its own (`piece`). Up to 1.3.149 every row there was the same offer:
            // on 17.10.2026 the user opened all 12 item windows of a store of 3 kinds of shoes, 4
            // pieces each, with 2 Archeologist's Shoes at 100,000 z, 2 Guard's Boots at 300,000 z
            // and 3 Hill Patrol Boots at 250,000 z, and the server kept 6 of the 10 pieces sent.
            let group: Vec<(i64, String, String, Option<String>)> = {
                let mut st = tx
                    .prepare("SELECT id, affixes, cards, enchants FROM obs WHERE item_key = ?1 AND kind = ?2 AND price = ?3 AND map = ?4 AND server = ?5 AND shop = ?6 AND merchant = ?7 AND hour = ?8 ORDER BY id")
                    .map_err(|e| e.to_string())?;
                let rows = st
                    .query_map(params![key, kind_code(o.kind), o.price as i64, map, server, shop, merchant, hour], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                    .map_err(|e| e.to_string())?;
                rows.filter_map(Result::ok).collect()
            };
            let same = group.iter().find(|(_, a, c, e)| same_piece(a, e.as_deref(), &affixes, enchants.as_deref(), c, &cards)).map(|(id, a, c, _)| (*id, a.clone(), c.clone()));
            let piece = if group.is_empty() { String::new() } else { [affixes.as_str(), cards.as_str()].join("\u{1}") };
            let n = if same.is_some() {
                0
            } else {
                tx.execute(
                    "INSERT OR IGNORE INTO obs (item, item_key, kind, price, amount, map, server, seen_at, hour, received_at, install, shop, merchant, affixes, cards, source, checked, pos_x, pos_y, enchants, slots, reader, piece)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
                    params![
                        item,
                        key,
                        kind_code(o.kind),
                        o.price as i64,
                        o.amount.map(|a| a as i64),
                        map,
                        server,
                        o.seen_at,
                        hour,
                        now,
                        install,
                        shop,
                        merchant,
                        affixes,
                        cards,
                        source,
                        o.checked,
                        pos_x,
                        pos_y,
                        enchants,
                        slots,
                        reader,
                        piece
                    ],
                )
                .map_err(|e| e.to_string())?
            };
            if n == 0 {
                // The same row again from the tracker that sent it first, now with its character
                // read: the row kept names it.
                if !reader.is_empty() {
                    tx.execute(
                        "UPDATE obs SET reader = ?1 WHERE item_key = ?2 AND kind = ?3 AND price = ?4 AND map = ?5 AND server = ?6 AND shop = ?7 AND merchant = ?8 AND hour = ?9 AND install = ?10 AND reader = ''",
                        params![reader, key, kind_code(o.kind), o.price as i64, map, server, shop, merchant, hour, install],
                    )
                    .map_err(|e| e.to_string())?;
                }
                // The same row again: where the store was read, if the row kept has no place yet.
                if pos.is_some() {
                    tx.execute(
                        "UPDATE obs SET pos_x = ?1, pos_y = ?2 WHERE item_key = ?3 AND kind = ?4 AND price = ?5 AND map = ?6 AND server = ?7 AND shop = ?8 AND merchant = ?9 AND hour = ?10 AND pos_x IS NULL",
                        params![pos_x, pos_y, key, kind_code(o.kind), o.price as i64, map, server, shop, merchant, hour],
                    )
                    .map_err(|e| e.to_string())?;
                }
                // The same row again, now with more of the piece read (its options, then its
                // enchants; the cards from the item window's title where the list cut the name):
                // a fuller list replaces the one kept, a shorter one never does.
                if !affixes.is_empty() || !cards.is_empty() || o.checked {
                    // More pieces alike of that offer (the tracker counts them as their windows
                    // are read): the row keeps the most.
                    if let (Some((id, _, _)), true, Some(a)) = (&same, o.checked, o.amount) {
                        tx.execute("UPDATE obs SET amount = max(ifnull(amount, 0), ?1) WHERE id = ?2", params![a as i64, id]).map_err(|e| e.to_string())?;
                    }
                    if let Some((id, old_affixes, old_cards)) = same {
                        let (a, c) = (fuller(&old_affixes, &affixes), fuller(&old_cards, &cards));
                        // The enchantments among them as the row whose options are kept says.
                        let (e, sl) = ((a == affixes).then_some(enchants.clone()).flatten(), (a == affixes).then_some(slots.clone()).flatten());
                        tx.execute(
                            "UPDATE obs SET affixes = ?1, cards = ?2, checked = max(checked, ?3), enchants = CASE WHEN ?5 IS NOT NULL THEN ?5 WHEN affixes = ?1 THEN enchants END,
                             slots = CASE WHEN ?6 IS NOT NULL THEN ?6 WHEN affixes = ?1 THEN slots END WHERE id = ?4",
                            params![a, c, o.checked, id, e, sl],
                        )
                        .map_err(|e| e.to_string())?;
                    }
                }
                rep.duplicates += 1;
                rep.items.push(key);
                continue;
            }
            rep.accepted += 1;
            rep.items.push(key.clone());
            inserted.push(Inserted { id: tx.last_insert_rowid(), key: key.clone(), price: o.price as i64, kind: kind_code(o.kind), server: server.clone(), shop: shop.clone(), merchant: merchant.clone(), map: map.clone(), affixes: affixes.clone(), search, pos, enchants: enchants.clone(), slots: slots.clone(), seen_at: o.seen_at });
            tx.execute(
                "INSERT INTO items (item_key, item, count, last_seen) VALUES (?1, ?2, 1, ?3)
                 ON CONFLICT(item_key) DO UPDATE SET count = count + 1, last_seen = max(last_seen, excluded.last_seen)",
                params![key, item, o.seen_at],
            )
            .map_err(|e| e.to_string())?;
        }
        let merged = link_search_and_store(&tx, &inserted, (now - LINK_SECS, i64::MAX))?;
        rep.accepted -= merged;
        rep.duplicates += merged;
        tx.commit().map_err(|e| e.to_string())?;
        rep.items.sort();
        rep.items.dedup();
        note_refused(self.dir.as_deref(), &refused);
        self.counts.accepted += rep.accepted as u64;
        self.counts.duplicates += rep.duplicates as u64;
        self.counts.rejected += rep.rejected as u64;
        Ok(rep)
    }

    /// The name the server keeps for an item asked for (any case), also in the NPC price table's
    /// spelling, which trackers up to 1.3.234 ask with for some items ("VIT Exchange
    /// Stone(Lower)", see `market::game_spelling`).
    fn item_name(&self, item: &str) -> Result<Option<String>, String> {
        let kept = |name: &str| {
            self.conn
                .query_row("SELECT item FROM items WHERE item_key = ?1", params![name.trim().to_lowercase()], |r| r.get::<_, String>(0))
                .optional()
                .map_err(|e| e.to_string())
        };
        match kept(item)? {
            Some(name) => Ok(Some(name)),
            None => market::game_spelling(item.trim()).map_or(Ok(None), |game| kept(&game)),
        }
    }

    /// Current prices of an item; `None` when nobody has seen it in a store yet.
    pub fn prices(&self, item: &str, server: &str, now: i64) -> Result<Option<PriceInfo>, String> {
        self.prices_of(item, None, server, now)
    }

    /// [`Db::prices`] of the item's pieces alike to `variant` only (all of them for `None`).
    pub fn prices_of(&self, item: &str, variant: Option<&Variant>, server: &str, now: i64) -> Result<Option<PriceInfo>, String> {
        let Some(name) = self.item_name(item)? else { return Ok(None) };
        let key = name.to_lowercase();
        let kind_stats = |kind: StoreKind| -> Result<KindStats, String> {
            if let Some(v) = variant {
                let mut q = self
                    .conn
                    .prepare("SELECT seen_at, price, cards, affixes FROM obs WHERE item_key = ?1 AND kind = ?2 AND (?3 = '' OR server = ?3) ORDER BY seen_at DESC LIMIT 50000")
                    .map_err(|e| e.to_string())?;
                let rows: Vec<(i64, i64)> = q
                    .query_map(params![key, kind_code(kind), server], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
                    .map_err(|e| e.to_string())?
                    .filter_map(Result::ok)
                    .filter(|r| Variant::holds(Some(v), &r.2, &r.3))
                    .map(|r| (r.0, r.1))
                    .collect();
                let week: Vec<u64> = rows.iter().filter(|r| r.0 >= now - 7 * 86_400).map(|r| r.1 as u64).collect();
                let day: Vec<u64> = rows.iter().filter(|r| r.0 >= now - 86_400).map(|r| r.1 as u64).collect();
                let last = last_sighting(&rows, kind);
                return Ok(KindStats { day: stats(&day), week: stats(&week), last_seen: last.map(|l| l.0), last_price: last.map(|l| l.1) });
            }
            let mut q = self
                .conn
                .prepare(
                    "SELECT seen_at, price FROM obs WHERE item_key = ?1 AND kind = ?2 AND seen_at >= ?3 AND (?4 = '' OR server = ?4)
                     ORDER BY seen_at DESC LIMIT 50000",
                )
                .map_err(|e| e.to_string())?;
            let rows: Vec<(i64, i64)> = q
                .query_map(params![key, kind_code(kind), now - 7 * 86_400, server], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .collect();
            let week: Vec<u64> = rows.iter().map(|r| r.1 as u64).collect();
            let day: Vec<u64> = rows.iter().filter(|r| r.0 >= now - 86_400).map(|r| r.1 as u64).collect();
            // The newest rows of all time: pieces of one store read in the same second among them.
            let newest: Vec<(i64, i64)> = self
                .conn
                .prepare("SELECT seen_at, price FROM obs WHERE item_key = ?1 AND kind = ?2 AND (?3 = '' OR server = ?3) ORDER BY seen_at DESC LIMIT 32")
                .map_err(|e| e.to_string())?
                .query_map(params![key, kind_code(kind), server], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .collect();
            let last = last_sighting(&newest, kind);
            Ok(KindStats { day: stats(&day), week: stats(&week), last_seen: last.map(|l| l.0), last_price: last.map(|l| l.1) })
        };
        Ok(Some(PriceInfo { item: name.clone(), vending: kind_stats(StoreKind::Vending)?, buying: kind_stats(StoreKind::Buying)? }))
    }

    /// The stores an item was seen in during the last `days` days, newest first: one row per
    /// merchant, store, kind, price and map, with the amount of its last sighting and the
    /// options of the piece once read.
    pub fn offers(&self, item: &str, days: u32, server: &str, now: i64, limit: usize) -> Result<Option<Vec<market::Offer>>, String> {
        self.offers_of(item, None, days, server, now, limit)
    }

    /// [`Db::offers`] of the item's pieces alike to `variant` only (all of them for `None`).
    pub fn offers_of(&self, item: &str, variant: Option<&Variant>, days: u32, server: &str, now: i64, limit: usize) -> Result<Option<Vec<market::Offer>>, String> {
        let Some(name) = self.item_name(item)? else { return Ok(None) };
        let mut q = self
            .conn
            .prepare(
                "SELECT shop, merchant, kind, price, amount, map, seen_at, affixes, cards, source, pos_x, pos_y, enchants, slots, reader, install FROM obs
                 WHERE item_key = ?1 AND seen_at >= ?2 AND (?3 = '' OR server = ?3)
                 ORDER BY seen_at DESC LIMIT 20000",
            )
            .map_err(|e| e.to_string())?;
        let since = now - days.clamp(1, 30) as i64 * 86_400;
        let rows = q
            .query_map(params![name.to_lowercase(), since, server], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    cell(r.get::<_, Option<i64>>(10)?, r.get::<_, Option<i64>>(11)?),
                    r.get::<_, Option<String>>(12)?.map(|e| split_list(&e)),
                    r.get::<_, Option<String>>(13)?.map(|e| split_list(&e)),
                    (r.get::<_, String>(14)?, short_install(&r.get::<_, String>(15)?)),
                ))
            })
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok);
        let mut out: Vec<market::Offer> = Vec::new();
        // Per store of a merchant (merchant, title, kind): when it was last seen, and the pieces
        // (cards, options, price) of that last visit.
        let mut last_visit: HashMap<(String, String, StoreKind), i64> = HashMap::new();
        let mut visited: Vec<((String, String, StoreKind), Vec<String>, Vec<String>, u64)> = Vec::new();
        for (shop, merchant, kind, price, amount, map, seen_at, affixes, cards, source, pos, enchants, slots, (reader, install)) in rows {
            if !Variant::holds(variant, &cards, &affixes) {
                continue;
            }
            let cards = split_list(&cards);
            let kind = if kind == kind_code(StoreKind::Buying) { StoreKind::Buying } else { StoreKind::Vending };
            let price = price.max(0) as u64;
            let affixes: Vec<String> = affixes.split(AFFIX_SEP).filter(|a| !a.trim().is_empty()).map(String::from).collect();
            // A price the merchant's store had before its last visit, where that visit showed the
            // same piece at another price, is gone: Elunium's Baby Shark Card stood at 19,999,999 z
            // on 16.10.2026 and at 11,499,999 z when the store was read again on 17.10., and both
            // stood in the list as offers. Several prices of one visit all stay (two stacks), and a
            // piece the last visit did not show stays as it was seen.
            if !merchant.is_empty() {
                let store = (merchant.clone(), shop.clone(), kind);
                let last = *last_visit.entry(store.clone()).or_insert(seen_at);
                let same = |(s, c, a, _): &&(_, Vec<String>, Vec<String>, u64)| *s == store && (*c == cards || c.is_empty() || cards.is_empty()) && *a == affixes;
                if seen_at >= last - VISIT_SECS {
                    visited.push((store, cards.clone(), affixes.clone(), price));
                } else if visited.iter().filter(same).all(|v| v.3 != price) && visited.iter().any(|v| same(&v)) {
                    continue;
                }
            }
            // Newest first: the first row of a store is its last sighting.
            if let Some(o) = out.iter_mut().find(|o| o.shop == shop && o.merchant == merchant && o.kind == kind && o.price == price && o.map == map && (o.cards == cards || o.cards.is_empty() || cards.is_empty())) {
                if o.affixes.is_empty() && !affixes.is_empty() {
                    o.affixes = affixes;
                    (o.enchants, o.slots) = (enchants, slots);
                } else if o.enchants.is_none() && o.affixes == affixes {
                    (o.enchants, o.slots) = (enchants, slots);
                }
                if o.cards.is_empty() && !cards.is_empty() {
                    o.cards = cards;
                }
                o.pos = o.pos.or(pos);
                // Its character, from an older sighting by the same tracker.
                if o.reader.is_empty() && o.install == install {
                    o.reader = reader;
                }
                continue;
            }
            if out.len() >= limit {
                continue;
            }
            out.push(market::Offer { item: String::new(), shop, merchant, affixes, enchants, slots, cards, source, kind, price, amount: amount.map(|a| a.clamp(0, u32::MAX as i64) as u32), map, pos, seen_at, reader, install });
        }
        Ok(Some(out))
    }

    /// The vending stores a price alarm of `alarms` waits for, newest first: seen within the
    /// last hour and stored after the row `since` (none: among the latest rows). `next`: the
    /// mark for the next look.
    pub fn alarm_offers(&self, alarms: &[crate::pricealarm::Alarm], since: Option<i64>, now: i64) -> Result<crate::pricealarm::Answer, String> {
        let next: i64 = self.conn.query_row("SELECT ifnull(max(id), 0) FROM obs", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        let from = since.unwrap_or(next - ALARM_LOOK_BACK);
        let mut st = self
            .conn
            .prepare(
                "SELECT item, shop, merchant, price, amount, map, seen_at, affixes, cards, source, pos_x, pos_y, enchants, slots FROM obs
                 WHERE id > ?1 AND kind = ?2 AND seen_at >= ?3 ORDER BY id DESC LIMIT ?4",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map(params![from, kind_code(StoreKind::Vending), now - crate::pricealarm::RECENT_SECS, ALARM_LOOK_BACK], |r| {
                Ok(market::Offer {
                    item: r.get(0)?,
                    shop: r.get(1)?,
                    merchant: r.get(2)?,
                    kind: StoreKind::Vending,
                    price: r.get::<_, i64>(3)?.max(0) as u64,
                    amount: r.get::<_, Option<i64>>(4)?.map(|a| a.clamp(0, u32::MAX as i64) as u32),
                    map: r.get(5)?,
                    seen_at: r.get(6)?,
                    affixes: split_list(&r.get::<_, String>(7)?),
                    cards: split_list(&r.get::<_, String>(8)?),
                    source: r.get(9)?,
                    pos: cell(r.get::<_, Option<i64>>(10)?, r.get::<_, Option<i64>>(11)?),
                    enchants: r.get::<_, Option<String>>(12)?.map(|e| split_list(&e)),
                    slots: r.get::<_, Option<String>>(13)?.map(|e| split_list(&e)),
                    reader: String::new(),
                    install: String::new(),
                })
            })
            .map_err(|e| e.to_string())?;
        let hits = rows.filter_map(Result::ok).filter(|o| alarms.iter().any(|a| crate::pricealarm::matches(a, &o.item, o.price))).take(crate::pricealarm::MAX_HITS).collect();
        Ok(crate::pricealarm::Answer { next, hits })
    }

    /// Pieces of any item whose options or cards meet every condition of `q` (see
    /// [`crate::affixquery`]: "matk", "hydra", "atk 30 crit 5"), newest first: one row per item,
    /// merchant, store, kind, price and map.
    pub fn affix_search(&self, q: &str, item: &str, days: u32, server: &str, now: i64, limit: usize) -> Result<Vec<market::Offer>, String> {
        self.affix_search_of(q, item, None, days, server, now, limit)
    }

    /// [`Db::affix_search`] of stores of `kind` only (all for `None`).
    #[allow(clippy::too_many_arguments)]
    pub fn affix_search_of(&self, q: &str, item: &str, kind: Option<StoreKind>, days: u32, server: &str, now: i64, limit: usize) -> Result<Vec<market::Offer>, String> {
        let terms = crate::affixquery::parse(q);
        // Without conditions: the newest pieces with any options. The database only narrows
        // them down by the first word; the conditions are checked on each piece below.
        let first = terms.iter().map(|t| t.word.as_str()).find(|w| !w.is_empty()).unwrap_or_default();
        let esc = like_escape(first);
        let mut st = self
            .conn
            .prepare(
                "SELECT item, shop, merchant, kind, price, amount, map, seen_at, affixes, cards, source, pos_x, pos_y, enchants, slots, reader, install FROM obs
                 WHERE (affixes != '' OR cards != '') AND lower(affixes || ' ' || cards) LIKE ?1 ESCAPE '\\' AND seen_at >= ?2 AND (?3 = '' OR server = ?3)
                   AND item_key LIKE ?4 ESCAPE '\\' AND (?5 < 0 OR kind = ?5)
                 ORDER BY seen_at DESC LIMIT 5000",
            )
            .map_err(|e| e.to_string())?;
        let since = now - days.clamp(1, 90) as i64 * 86_400;
        let code = kind.map_or(-1, kind_code);
        let rows = st
            .query_map(params![format!("%{}%", esc), since, server, format!("%{}%", like_escape(&item.trim().to_lowercase())), code], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    cell(r.get::<_, Option<i64>>(11)?, r.get::<_, Option<i64>>(12)?),
                    r.get::<_, Option<String>>(13)?.map(|e| split_list(&e)),
                    r.get::<_, Option<String>>(14)?.map(|e| split_list(&e)),
                    (r.get::<_, String>(15)?, short_install(&r.get::<_, String>(16)?)),
                ))
            })
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok);
        let mut out: Vec<market::Offer> = Vec::new();
        for (item, shop, merchant, kind, price, amount, map, seen_at, affixes, cards, source, pos, enchants, slots, (reader, install)) in rows {
            let (affixes, cards) = (split_list(&affixes), split_list(&cards));
            if !crate::affixquery::matches(&terms, affixes.iter().chain(&cards).map(String::as_str)) {
                continue;
            }
            let kind = if kind == kind_code(StoreKind::Buying) { StoreKind::Buying } else { StoreKind::Vending };
            let price = price.max(0) as u64;
            if out.iter().any(|o| o.item == item && o.shop == shop && o.merchant == merchant && o.kind == kind && o.price == price && o.map == map) {
                continue;
            }
            out.push(market::Offer { item, shop, merchant, affixes, enchants, slots, cards, source, kind, price, amount: amount.map(|a| a.clamp(0, u32::MAX as i64) as u32), map, pos, seen_at, reader, install });
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    /// Daily medians of the last `days` days (today included), oldest first; days without
    /// prices are left out.
    pub fn history(&self, item: &str, days: u32, server: &str, now: i64) -> Result<Option<market::History>, String> {
        self.history_of(item, None, days, server, now)
    }

    /// [`Db::history`] of the item's pieces alike to `variant` only (all of them for `None`).
    pub fn history_of(&self, item: &str, variant: Option<&Variant>, days: u32, server: &str, now: i64) -> Result<Option<market::History>, String> {
        let Some(name) = self.item_name(item)? else { return Ok(None) };
        let since = (day_of(now) - days.clamp(1, 365) as i64 + 1) * 86_400;
        let mut q = self
            .conn
            .prepare("SELECT seen_at, price, kind, cards, affixes FROM obs WHERE item_key = ?1 AND seen_at >= ?2 AND (?3 = '' OR server = ?3) ORDER BY seen_at LIMIT 500000")
            .map_err(|e| e.to_string())?;
        let rows: Vec<(i64, i64, i64)> = q
            .query_map(params![name.to_lowercase(), since, server], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?)))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .filter(|r| Variant::holds(variant, &r.3, &r.4))
            .map(|r| (r.0, r.1, r.2))
            .collect();
        let per_kind = |k: i64| -> Vec<(i64, market::DayStat)> {
            let v: Vec<(i64, u64)> = rows.iter().filter(|r| r.2 == k).map(|r| (r.0, r.1 as u64)).collect();
            daily_medians(&v)
        };
        let (vend, buy) = (per_kind(0), per_kind(1));
        let mut days_seen: Vec<i64> = vend.iter().chain(buy.iter()).map(|d| d.0).collect();
        days_seen.sort_unstable();
        days_seen.dedup();
        let days = days_seen
            .into_iter()
            .map(|d| HistoryDay {
                date: day_date(d),
                vending: vend.iter().find(|x| x.0 == d).map(|x| x.1.clone()),
                buying: buy.iter().find(|x| x.0 == d).map(|x| x.1.clone()),
            })
            .collect();
        Ok(Some(market::History { item: name, days }))
    }

    /// Items with prices that match `q`, the most relevant first (see `itemsearch`: the whole
    /// name, its start, a word's start, inside it, one typo), so "elu" finds Elunium, Rough Elunium
    /// and Enriched Elunium. An empty `q` gives the items seen last.
    pub fn search(&self, q: &str, limit: usize) -> Result<Vec<ItemHit>, String> {
        self.search_of(q, limit, None, 0)
    }

    /// [`Db::search`] among the items seen in stores of `kind` in the last 7 days before `now`
    /// only (all items for `None`). Without a search the most recently seen of that kind first.
    pub fn search_of(&self, q: &str, limit: usize, kind: Option<StoreKind>, now: i64) -> Result<Vec<ItemHit>, String> {
        let q = q.trim().to_lowercase();
        // -1: any kind.
        let (code, since) = kind.map_or((-1, 0), |k| (kind_code(k), now - 7 * 86_400));
        let hit = |r: &rusqlite::Row<'_>| -> rusqlite::Result<ItemHit> { Ok(ItemHit { item: r.get(0)?, count: r.get::<_, i64>(1)?.max(0) as u64, last_seen: r.get(2)?, ..Default::default() }) };
        if !q.is_empty() {
            let mut st = self
                .conn
                .prepare(
                    "SELECT item, count, last_seen FROM items
                     WHERE ?1 < 0 OR item_key IN (SELECT item_key FROM obs WHERE kind = ?1 AND seen_at >= ?2)",
                )
                .map_err(|e| e.to_string())?;
            let mut all: std::collections::HashMap<String, ItemHit> = st
                .query_map(params![code, since], hit)
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .map(|h| (h.item.clone(), h))
                .collect();
            let names: Vec<(String, u64)> = all.values().map(|h| (h.item.clone(), h.count)).collect();
            return Ok(crate::itemsearch::rank_in(&q, &names, limit).into_iter().filter_map(|(n, _)| all.remove(&n)).collect());
        }
        let mut st = self
            .conn
            .prepare(
                "SELECT i.item, i.count, CASE WHEN ?1 < 0 THEN i.last_seen ELSE (SELECT MAX(seen_at) FROM obs o WHERE o.item_key = i.item_key AND o.kind = ?1) END AS seen
                 FROM items i
                 WHERE ?1 < 0 OR i.item_key IN (SELECT item_key FROM obs WHERE kind = ?1 AND seen_at >= ?2)
                 ORDER BY seen DESC, i.count DESC, i.item_key LIMIT ?3",
            )
            .map_err(|e| e.to_string())?;
        let hits = st.query_map(params![code, since, limit as i64], hit).map_err(|e| e.to_string())?.filter_map(Result::ok).collect();
        Ok(hits)
    }

    /// The entries of a search (`/api/v1/items?variants=1`): each piece of gear of `hits` split
    /// into its pieces alike ([`Variant`]) seen in the last `VARIANT_DAYS` days, the newest first,
    /// at most `per_item` of an item; the other items, and gear not seen in that time, as they
    /// are. "+9 Subjugation Team's Armor" with a Pupa Card is another entry than without, and so
    /// is every piece with options of its own.
    pub fn variants(&self, hits: Vec<ItemHit>, now: i64, per_item: usize) -> Result<Vec<ItemHit>, String> {
        let mut st = self.conn.prepare("SELECT cards, affixes, seen_at, enchants FROM obs WHERE item_key = ?1 AND seen_at >= ?2 ORDER BY seen_at DESC").map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for h in hits {
            if !crate::gear::is_gear(&h.item) {
                out.push(h);
                continue;
            }
            // Per entry: how often and when last seen, and which options are enchantments (as the
            // newest row that knows says).
            #[allow(clippy::type_complexity)]
            let mut seen: std::collections::BTreeMap<Variant, (u64, i64, Option<Vec<String>>)> = std::collections::BTreeMap::new();
            let rows = st
                .query_map(params![h.item.to_lowercase(), now - VARIANT_DAYS * 86_400], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<String>>(3)?)))
                .map_err(|e| e.to_string())?;
            for (cards, affixes, at, enchants) in rows.filter_map(Result::ok) {
                let e = seen.entry(Variant::of(&cards, &affixes)).or_insert((0, at, None));
                e.0 += 1;
                e.1 = e.1.max(at);
                if e.2.is_none() {
                    e.2 = enchants.map(|x| split_list(&x));
                }
            }
            if seen.is_empty() {
                out.push(h);
                continue;
            }
            #[allow(clippy::type_complexity)]
            let mut all: Vec<(Variant, (u64, i64, Option<Vec<String>>))> = seen.into_iter().collect();
            all.sort_by(|a, b| b.1 .1.cmp(&a.1 .1));
            out.extend(all.into_iter().take(per_item).map(|(v, (count, last_seen, enchants))| ItemHit { item: h.item.clone(), count, last_seen, variant: true, cards: v.cards, affixes: v.affixes, enchants, ..Default::default() }));
        }
        Ok(out)
    }

    /// For the list of one entry per item (`/api/v1/items?group=1`): how many entries of pieces
    /// alike ([`Variant`]) `item` has in the split list, its sets of cards and options seen in the
    /// last `VARIANT_DAYS` days; of one kind of store, those of that kind's stores in the last 7
    /// days (the split list of one kind keeps only the entries with a price of those).
    pub fn variant_count(&self, item: &str, kind: Option<StoreKind>, now: i64) -> Result<u64, String> {
        // -1: any kind.
        let (code, since) = kind.map_or((-1, now - VARIANT_DAYS * 86_400), |k| (kind_code(k), now - 7 * 86_400));
        let mut st = self.conn.prepare("SELECT cards, affixes FROM obs WHERE item_key = ?1 AND seen_at >= ?2 AND (?3 < 0 OR kind = ?3)").map_err(|e| e.to_string())?;
        let rows = st.query_map(params![item.to_lowercase(), since, code], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
        let alike: std::collections::BTreeSet<Variant> = rows.filter_map(Result::ok).map(|(cards, affixes)| Variant::of(&cards, &affixes)).collect();
        Ok(alike.len() as u64)
    }

    /// A copy of the database (`VACUUM INTO`: consistent while the server runs).
    pub fn backup(&self, to: &std::path::Path) -> Result<(), String> {
        let _ = std::fs::remove_file(to);
        self.conn.execute("VACUUM INTO ?1", params![to.to_string_lossy()]).map(|_| ()).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------------------
// Rate limits

struct Bucket {
    tokens: f64,
    at: Instant,
}

/// Token buckets per key ("ip:…", "install:…"), in memory only.
#[derive(Default)]
struct RateLimiter {
    buckets: HashMap<String, Bucket>,
}

impl RateLimiter {
    /// Takes `cost` tokens of a bucket holding `capacity` and refilling `per_sec`; on failure
    /// the seconds until they are there.
    fn take(&mut self, key: &str, cost: f64, capacity: f64, per_sec: f64, now: Instant) -> Result<(), u64> {
        if self.buckets.len() > 50_000 {
            self.buckets.retain(|_, b| now.duration_since(b.at) < Duration::from_secs(3600));
        }
        let b = self.buckets.entry(key.to_string()).or_insert(Bucket { tokens: capacity, at: now });
        b.tokens = (b.tokens + now.duration_since(b.at).as_secs_f64() * per_sec).min(capacity);
        b.at = now;
        if b.tokens >= cost {
            b.tokens -= cost;
            Ok(())
        } else {
            Err((((cost - b.tokens) / per_sec.max(1e-9)).ceil() as u64).clamp(1, 3600))
        }
    }
}

// ---------------------------------------------------------------------------------------
// HTTP

struct Shared {
    db: Arc<Mutex<Db>>,
    /// The feed to other sites, woken after every stored upload.
    feed: crate::partnerfeed::Feed,
    key: String,
    limits: Limits,
    rate: Mutex<RateLimiter>,
    conns: AtomicUsize,
    /// Update lines held (`Line`).
    lines: AtomicUsize,
    /// Raised with every upload that stored or completed rows.
    stored: AtomicUsize,
    stop: AtomicBool,
    /// The version players update to (see `release_files`): `release` next to the database.
    release_dir: Option<PathBuf>,
    /// The version on offer for the header of every answer.
    offer: OfferCache,
    /// One line per download of the program in `zugriffe` next to the database, without addresses.
    access: Option<crate::accesslog::AccessLog>,
    /// Requests and their bytes per kind and ten minutes, beside it (`crate::traffic`).
    traffic: Option<crate::traffic::Tally>,
    /// Where the reports of unreadable names go (`namen-meldungen` next to the database).
    reports_dir: Option<PathBuf>,
    /// Where the reports of market reading without a store row go (`markt-meldungen`); those of
    /// a map not read after a loading screen go beside it (`map-meldungen`).
    market_reports_dir: Option<PathBuf>,
    /// This tracker's version and the time its window must run it (`Options::version`, `test_time`).
    version: Option<String>,
    test_time: Duration,
    /// Where the trackers' records of the market reading go (`markt-aufnahmen`), and the bytes
    /// in it (counted at the first record, `None` before).
    recordings_dir: Option<PathBuf>,
    recordings_bytes: Mutex<Option<u64>>,
    /// Where the trackers' own logs go (`protokoll-meldungen`, see `logreport`).
    logs_dir: Option<PathBuf>,
    /// Where the diagnostic pictures of the trackers go (`diagreport`).
    diag_dir: Option<PathBuf>,
    /// Whom the operator asks for debug data (`debugreq::FILE` next to the database), the asked
    /// trackers whose update line came lately (for their share of `debugreq::BUDGET`), and the
    /// bodies of debug uploads being read (`DebugBody`).
    debug: crate::debugreq::Book,
    /// Whom the operator asks to update (`update::WANTED_FILE` next to the database).
    update_wanted: crate::debugreq::Book,
    /// Whom the operator holds at their version (`updateblock::FILE` next to the database).
    update_block: crate::updateblock::Block,
    debug_lines: Mutex<HashMap<String, Instant>>,
    debug_bodies: AtomicUsize,
    /// The program on offer packed for the clients that take it (`PackedExe`).
    packed_exe: PackedExe,
    /// The lists of items sent lately, for the differences to them (`list_answer`).
    lists: SentLists,
    /// The versions offered before and the differences from them (`crate::delta`), next to the
    /// release.
    delta: Option<crate::delta::Store>,
    on_stored: Option<OnStored>,
    /// The operator's tracker (`betreiber.json` next to the database), whose update line says how
    /// long its window has run its version (`window=`), and the version it named lately with a
    /// minute's run and when: tested like a run here (`tested_by_operator`).
    operator: Option<String>,
    operator_tested: Mutex<Option<(String, Instant)>>,
    /// `release/getestet.txt`, a version checked by hand, read at most every `OFFER_FRESH`.
    tested_file: Mutex<Option<(Instant, Option<String>)>>,
}

pub struct Server {
    addr: SocketAddr,
    bind: String,
    shared: Arc<Shared>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Server {
    pub fn start(opts: Options) -> Result<Server, String> {
        let db = Db::open(&opts.db).map_err(|e| format!("Datenbank {}: {}", opts.db.display(), e))?;
        let listener = TcpListener::bind(opts.bind.as_str()).map_err(|e| format!("{} lässt sich nicht öffnen: {}", opts.bind, e))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let db = Arc::new(Mutex::new(db));
        let feed = crate::partnerfeed::Feed::start(opts.db.parent().map(std::path::Path::to_path_buf).unwrap_or_default(), db.clone(), opts.version.clone(), opts.on_feed.clone());
        let shared = Arc::new(Shared {
            db,
            feed,
            key: opts.key.clone(),
            limits: opts.limits.clone(),
            rate: Mutex::new(RateLimiter::default()),
            conns: AtomicUsize::new(0),
            lines: AtomicUsize::new(0),
            stored: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            release_dir: opts.db.parent().map(|d| d.join("release")),
            offer: OfferCache::default(),
            access: opts.db.parent().map(|d| crate::accesslog::AccessLog::new(d.join("zugriffe"))),
            traffic: opts.db.parent().map(|d| crate::traffic::Tally::new(d.join("zugriffe"))),
            reports_dir: opts.db.parent().map(|d| d.join(crate::namereport::DIR)),
            market_reports_dir: opts.db.parent().map(|d| d.join(crate::marketreport::DIR)),
            version: crate::update::Version::parse(&opts.version).map(|v| v.to_string()),
            test_time: opts.test_time,
            recordings_dir: opts.db.parent().map(|d| d.join(crate::marketrec::UPLOAD_DIR)),
            recordings_bytes: Mutex::new(None),
            logs_dir: opts.db.parent().map(|d| d.join(crate::logreport::DIR)),
            diag_dir: opts.db.parent().map(|d| d.join(crate::diagreport::DIR)),
            debug: crate::debugreq::Book::new(opts.db.parent()),
            update_wanted: crate::debugreq::Book::named(opts.db.parent(), crate::update::WANTED_FILE),
            update_block: crate::updateblock::Block::new(opts.db.parent()),
            debug_lines: Mutex::new(HashMap::new()),
            debug_bodies: AtomicUsize::new(0),
            packed_exe: PackedExe::default(),
            lists: SentLists::default(),
            delta: opts.db.parent().map(|d| crate::delta::Store::new(&d.join("release"))),
            on_stored: opts.on_stored.clone(),
            operator: opts.db.parent().and_then(operator_install),
            operator_tested: Mutex::new(None),
            tested_file: Mutex::new(None),
        });
        let sh = shared.clone();
        let accept = std::thread::Builder::new().name("markt-server".into()).spawn(move || accept_loop(listener, sh)).map_err(|e| e.to_string())?;
        let mut threads = vec![accept];
        if let Some(dir) = opts.backup_dir.clone() {
            let sh = shared.clone();
            if let Ok(t) = std::thread::Builder::new().name("markt-sicherung".into()).spawn(move || backup_loop(sh, dir)) {
                threads.push(t);
            }
        }
        Ok(Server { addr, bind: opts.bind, shared, threads })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The address as it was asked for (to tell whether the settings changed).
    pub fn bind(&self) -> &str {
        &self.bind
    }

    pub fn key(&self) -> &str {
        &self.shared.key
    }

    /// Prices stored.
    pub fn stored(&self) -> u64 {
        self.shared.db.lock().map_or(0, |d| d.count())
    }

    /// The trackers of the players (`Db::installs`).
    pub fn installs(&self) -> Vec<InstallRow> {
        self.shared.db.lock().ok().and_then(|d| d.installs(chrono::Utc::now().timestamp()).ok()).unwrap_or_default()
    }

    /// Switches the feed to the site `name` on or off (`partnerfeed::Feed::switch`).
    pub fn switch_partner(&self, name: &str, on: bool) {
        self.shared.feed.switch(name, on);
    }

    pub fn stop(mut self) {
        self.shared.feed.stop();
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop, which then sees the flag.
        let wake = if self.addr.ip().is_unspecified() { SocketAddr::new(IpAddr::from([127, 0, 0, 1]), self.addr.port()) } else { self.addr };
        let _ = TcpStream::connect_timeout(&wake, Duration::from_secs(1));
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        if let Some(t) = &self.shared.traffic {
            t.flush();
        }
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(mut stream) = stream else { continue };
        if shared.conns.load(Ordering::SeqCst) >= shared.limits.max_conns {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let _ = write_response(&mut stream, &Response::error(503, "busy"), shared.offered().as_deref(), shared.tested().as_deref());
            continue;
        }
        shared.conns.fetch_add(1, Ordering::SeqCst);
        let sh = shared.clone();
        let spawned = std::thread::Builder::new().name("markt-anfrage".into()).spawn(move || {
            handle_conn(stream, &sh);
            sh.conns.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            shared.conns.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// A copy of the database a minute after the start and then once a day; the last `BACKUPS` are
/// kept.
fn backup_loop(shared: Arc<Shared>, dir: PathBuf) {
    let mut next = Instant::now() + Duration::from_secs(60);
    while !shared.stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(500));
        if Instant::now() < next {
            continue;
        }
        next = Instant::now() + Duration::from_secs(86_400);
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(format!("markt-{}.sqlite", chrono::Local::now().format("%Y-%m-%d")));
        if let Ok(db) = shared.db.lock() {
            let _ = db.backup(&file);
        }
        let mut old: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("markt-"))).collect())
            .unwrap_or_default();
        old.sort();
        while old.len() > BACKUPS {
            let _ = std::fs::remove_file(old.remove(0));
        }
    }
}

struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    /// Names in lower case.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// Bytes read for it: head and body as they came (packed).
    size: usize,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn param(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

struct Response {
    status: u16,
    body: Vec<u8>,
    content_type: &'static str,
    retry_after: Option<u64>,
    /// Seconds the asking tracker sends its debug data and the bytes a second it sends them at
    /// (`debugreq::HEADER`, `debugreq::PACE_HEADER`; update line only).
    debug: Option<(u64, u64)>,
    /// Seconds left of the operator's request to update the asking tracker
    /// (`update::WANTED_HEADER`; update line only).
    wanted: Option<u64>,
    /// The body is packed with gzip (`Content-Encoding`, see `takes_gzip`).
    packed: bool,
}

impl Response {
    fn json(status: u16, v: &impl serde::Serialize) -> Self {
        Self { status, body: serde_json::to_vec(v).unwrap_or_else(|_| b"{}".to_vec()), content_type: "application/json; charset=utf-8", retry_after: None, debug: None, wanted: None, packed: false }
    }

    fn file(body: Vec<u8>, content_type: &'static str) -> Self {
        Self { status: 200, body, content_type, retry_after: None, debug: None, wanted: None, packed: false }
    }

    /// The answer of an update line: nothing but the headers.
    fn line(debug: Option<(u64, u64)>, wanted: Option<u64>) -> Self {
        Self { status: 204, body: Vec::new(), content_type: "text/plain; charset=utf-8", retry_after: None, debug, wanted, packed: false }
    }

    /// Packed with gzip for a client that takes it (`takes_gzip`): an answer of text (the
    /// market page's lists, the release's notes, the download page) of `PACK_MIN` bytes or more.
    fn pack_for(&mut self, req: &Request) {
        if !self.packed && takes_gzip(req) && self.body.len() >= PACK_MIN && (self.content_type.starts_with("application/json") || self.content_type.starts_with("text/")) {
            self.body = crate::market_net::gzip(&self.body);
            self.packed = true;
        }
    }

    fn error(status: u16, msg: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": msg }))
    }

    fn limited(secs: u64) -> Self {
        Self { retry_after: Some(secs), ..Self::error(429, "rate limit") }
    }
}

const EXE_TYPE: &str = "application/vnd.microsoft.portable-executable";
/// The difference from a version offered before to the one on offer (`crate::delta`), and how
/// long a tracker asking for it waits while another one is being made (a few seconds each; its
/// own wait for an answer is half a minute). Without it in time it downloads the whole program.
const PATCH_TYPE: &str = "application/x-grindwatch-patch";
const PATCH_WAIT: Duration = Duration::from_secs(20);

/// The version on offer: `release/` next to the database holds `Grindwatch.exe`,
/// `version.txt` ("1.3.3") and `notizen.md` (what is new), put there by `tools/vm/release.sh`
/// (`tools/release-local.ps1` on the PC). From 1.3.213 to 1.3.298 the source code of the version
/// lay beside it (`grindwatch-<version>-source.zip`) and the download page linked it; since
/// 2026-11-20 it is no longer shared (the user: "Quellcode nicht mehr teilen im release"), and a
/// zip left there is neither linked nor served. The text files are read as their bytes say (`textfile::read`: a
/// byte order mark, UTF-16 or ANSI from PowerShell would otherwise make the version unreadable or
/// the notes empty), and notes that went through a console's code page get their umlauts back
/// (`textfile::unmangle`; up to 1.3.57 every release's notes came out so).
struct ReleaseFiles {
    version: String,
    exe: PathBuf,
    size: u64,
    sha256: String,
    notes: String,
}

fn release_files(dir: &std::path::Path) -> Option<ReleaseFiles> {
    use crate::textfile;
    let version = textfile::read(&dir.join("version.txt")).ok()?.trim().to_string();
    // A version taken back is offered neither as update nor as download.
    crate::update::Version::parse(&version).filter(|v| !v.banned())?;
    let exe = dir.join(crate::update::EXE_ASSET);
    let size = std::fs::metadata(&exe).ok()?.len();
    let sha256 = crate::update::find_sha256(&textfile::read(&dir.join(crate::update::SHA_ASSET)).ok()?)?;
    let notes = textfile::unmangle(&textfile::read(&dir.join("notizen.md")).unwrap_or_default());
    Some(ReleaseFiles { version, exe, size, sha256, notes })
}

/// How long the version on offer is kept for the header before `release_files` reads it again;
/// the open update lines hear of a release within this time.
const OFFER_FRESH: Duration = Duration::from_secs(2);

/// The version on offer, for the `X-Grindwatch-Version` header of every answer: trackers read
/// it off their update line (`wait_for_release`) and their market traffic and check for the
/// update at once (`update::hint`) instead of up to an hour later. `release_files` reads several
/// files, so its answer is kept for `OFFER_FRESH`. Each reading goes to `seen` (the archive of
/// versions for the differences, `crate::delta::Store::seen`).
#[derive(Default)]
struct OfferCache(Mutex<Option<(Instant, Option<String>)>>);

impl OfferCache {
    fn get(&self, dir: Option<&std::path::Path>, now: Instant, seen: &dyn Fn(&ReleaseFiles)) -> Option<String> {
        let mut c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, v)) = c.as_ref().filter(|(at, _)| now.saturating_duration_since(*at) < OFFER_FRESH) {
            return v.clone();
        }
        let r = dir.and_then(release_files);
        if let Some(r) = &r {
            seen(r);
        }
        // Written as `Version` writes it: digits, dots and letters only, whatever the file holds.
        let v = r.and_then(|r| crate::update::Version::parse(&r.version)).map(|v| v.to_string());
        *c = Some((now, v.clone()));
        v
    }
}

impl Shared {
    /// What the update line of `install` names while the operator asks it for its debug data: the
    /// seconds left and its share of `debugreq::BUDGET`, split among the asked trackers whose line
    /// came within `DEBUG_LINE_FRESH` (each line counts itself here).
    fn debug_for(&self, install: &str) -> Option<(u64, u64)> {
        let left = self.debug.left(install)?;
        let now = Instant::now();
        let mut lines = self.debug_lines.lock().unwrap_or_else(|e| e.into_inner());
        lines.insert(install.trim().to_ascii_lowercase(), now);
        lines.retain(|k, at| now.duration_since(*at) < DEBUG_LINE_FRESH && self.debug.left(k).is_some());
        let asked = lines.len().max(1) as u64;
        Some((left, (self.limits.debug_budget / asked).max(crate::debugreq::MIN_PACE)))
    }

    fn offered(&self) -> Option<String> {
        self.offer.get(self.release_dir.as_deref(), Instant::now(), &|r| {
            if let Some(d) = &self.delta {
                d.seen(&r.exe, &r.version, &r.sha256);
            }
        })
    }

    /// The version on offer once it is tested here: it is the one this tracker runs, the
    /// tracker's window has run it for `test_time` (`window_running`), and no program error
    /// (panic, in `fehler.txt`) happened in this run (`update::panicked`). Named in
    /// `READY_HEADER`; trackers with automatic updates then install it at once
    /// (`update::auto_due`).
    fn tested(&self) -> Option<String> {
        self.tested_as_of(window_running(), crate::update::panicked()).or_else(|| self.tested_by_operator(Instant::now())).or_else(|| self.tested_by_file(Instant::now()))
    }

    /// The update line of `install` said its window has run version `mine` for `window`: from
    /// the operator's installation (`betreiber.json`), a minute (`test_time`) makes `mine` the
    /// version tested lately. The server on the Linux VM has no window of its own, so this is how
    /// the tracker on the operator's PC tests a release for it (its line comes every
    /// `update::LINE_HOLD`; a run with a program error sends no `window`).
    fn operator_line(&self, install: &str, mine: &str, window: Duration) {
        if self.operator.as_deref() != Some(install) || window < self.test_time {
            return;
        }
        if let Some(v) = crate::update::Version::parse(mine).map(|v| v.to_string()) {
            *self.operator_tested.lock().unwrap_or_else(|e| e.into_inner()) = Some((v, Instant::now()));
        }
    }

    /// The version on offer once the operator's tracker ran it a minute, as its update line said
    /// within `OPERATOR_FRESH` of `now`; a tracker closed since counts no more.
    fn tested_by_operator(&self, now: Instant) -> Option<String> {
        let offered = self.offered()?;
        let op = self.operator_tested.lock().unwrap_or_else(|e| e.into_inner());
        let (v, at) = op.as_ref()?;
        (*v == offered && now.saturating_duration_since(*at) < OPERATOR_FRESH).then_some(offered)
    }

    /// The version on offer when `release/getestet.txt` names it: checked by hand where no tracker
    /// reports (the first release from the VM, whose operator tracker sends no `window` yet).
    fn tested_by_file(&self, now: Instant) -> Option<String> {
        let offered = self.offered()?;
        let mut c = self.tested_file.lock().unwrap_or_else(|e| e.into_inner());
        let named = match c.as_ref().filter(|(at, _)| now.saturating_duration_since(*at) < OFFER_FRESH) {
            Some((_, v)) => v.clone(),
            None => {
                let v = self.release_dir.as_deref().and_then(|d| crate::textfile::read(&d.join("getestet.txt")).ok()).and_then(|t| crate::update::Version::parse(t.trim())).map(|v| v.to_string());
                *c = Some((now, v.clone()));
                v
            }
        };
        (named.as_deref() == Some(offered.as_str())).then_some(offered)
    }

    /// `tested` with how long the window runs (`window_running`) and whether this run had a
    /// program error.
    fn tested_as_of(&self, running: Option<Duration>, panicked: bool) -> Option<String> {
        let offered = self.offered()?;
        (self.version.as_deref() == Some(offered.as_str()) && running.is_some_and(|t| t >= self.test_time) && !panicked).then_some(offered)
    }
}

/// Update lines open at a time. They are not counted in `Limits::max_conns`, so trackers waiting
/// for a release never take the places of uploads and questions.
const MAX_LINES: usize = 1000;

/// The latest rows a price alarm's first request looks through.
const ALARM_LOOK_BACK: i64 = 20_000;

/// An open update line: while it is held, its connection counts here instead of in `conns`.
struct Line<'a>(&'a Shared);

impl<'a> Line<'a> {
    fn open(shared: &'a Shared) -> Option<Line<'a>> {
        if shared.lines.fetch_add(1, Ordering::SeqCst) >= MAX_LINES {
            shared.lines.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        shared.conns.fetch_sub(1, Ordering::SeqCst);
        Some(Line(shared))
    }
}

impl Drop for Line<'_> {
    fn drop(&mut self) {
        self.0.conns.fetch_add(1, Ordering::SeqCst);
        self.0.lines.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `GET /api/v1/update/wait?have=1.3.85`, a tracker's update line (`update::listen`): answered
/// as soon as the version on offer is another than `have`, else after `update::LINE_HOLD`, both
/// times "204" with the version in the header like every answer. Without a release on offer it
/// waits too. Stopping (the tracker restarting for a release) answers at once; the tracker asks
/// the new one. A tracker that says which version it knows as tested here (`tested`, empty for
/// none; from 1.3.127) is answered as soon as that changes too, with the tested one in
/// `update::READY_HEADER`. Every answer names the seconds the tracker sends its debug data in
/// `debugreq::HEADER` while the operator asks for them; a tracker that says whether it sends them
/// (`debug`, from 1.3.226) is answered as soon as that should change. The same for the operator's
/// request to update (`update::WANTED_HEADER`, `wanted` from 1.3.280). An installation the
/// operator holds at its version (`updateblock`) hears of no release, no tested version and no
/// request to update; its version and address are noted for its checks and downloads.
fn wait_for_release(req: &Request, ip: IpAddr, shared: &Shared) -> Response {
    let have = req.param("have").and_then(crate::update::Version::parse).map(|v| v.to_string());
    let knows_tested = req.param("tested").map(|t| crate::update::Version::parse(t).map(|v| v.to_string()));
    let held = req.param("install").and_then(|i| shared.update_block.note(i, req.param("mine"), ip, chrono::Utc::now().timestamp())).is_some();
    let debug = || req.param("install").and_then(|i| shared.debug.left(i));
    let sends = req.param("debug").map(|d| d == "1");
    let wanted = || req.param("install").filter(|_| !held).and_then(|i| shared.update_wanted.left(i));
    let believes_wanted = req.param("wanted").map(|w| w == "1");
    // An asked tracker counts for the budget's split while its line is held.
    let share = || req.param("install").and_then(|i| shared.debug_for(i));
    share();
    // Who asks (trackers from 1.3.109): its version and the switch for automatic updates, for the
    // list of trackers on this PC's market page.
    if let Some(install) = req.param("install") {
        let auto = match req.param("auto") {
            Some("1") => Some(true),
            Some("0") => Some(false),
            _ => None,
        };
        if let Ok(db) = shared.db.lock() {
            let _ = db.seen(install, req.param("mine").unwrap_or(""), auto, chrono::Utc::now().timestamp());
        }
        // The operator's tracker says how long its window has run its version (`window`, from
        // 1.3.255): a minute makes that version tested here, as a window in this process would.
        if let (Some(mine), Some(window)) = (req.param("mine"), req.param("window").and_then(|w| w.parse::<u64>().ok())) {
            shared.operator_line(install, mine, Duration::from_secs(window));
        }
    }
    if line_locks_window(req.param("mine")) {
        return Response::line(None, None);
    }
    let Some(_line) = Line::open(shared) else { return Response::error(503, "busy") };
    let until = Instant::now() + crate::update::LINE_HOLD;
    while Instant::now() < until && !shared.stop.load(Ordering::SeqCst) {
        if !held && shared.offered().is_some_and(|v| Some(v) != have) {
            break;
        }
        if !held && knows_tested.as_ref().is_some_and(|k| *k != shared.tested()) {
            break;
        }
        if sends.is_some_and(|s| s != debug().is_some()) {
            break;
        }
        if believes_wanted.is_some_and(|w| w != wanted().is_some()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Response::line(share(), wanted())
}

/// `POST /api/v1/alarm/wait`, a tracker's price alarms (`pricealarm`): without `since` answered
/// at once with the matching stores of the last hour, else as soon as a matching price is
/// stored, or after `update::LINE_HOLD` with none. Held like an update line (`Line`).
fn wait_for_price(req: &Request, shared: &Shared, unix: i64) -> Response {
    let Ok(ask) = serde_json::from_slice::<crate::pricealarm::Ask>(&req.body) else { return Response::error(400, "bad json") };
    if !valid_install(&ask.install) {
        return Response::error(400, "bad install id");
    }
    if ask.alarms.len() > crate::pricealarm::MAX_ALARMS || ask.alarms.iter().any(|a| a.item.len() > 100) {
        return Response::error(413, "too many alarms");
    }
    let Some(_line) = Line::open(shared) else { return Response::error(503, "busy") };
    let started = Instant::now();
    let mut since = ask.since;
    loop {
        let seen = shared.stored.load(Ordering::SeqCst);
        let now = unix + started.elapsed().as_secs() as i64;
        let answer = match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.alarm_offers(&ask.alarms, since, now)) {
            Ok(a) => a,
            Err(_) => return Response::error(500, "storage failed"),
        };
        if since.is_none() || !answer.hits.is_empty() {
            return Response::json(200, &answer);
        }
        since = Some(answer.next);
        while shared.stored.load(Ordering::SeqCst) == seen {
            if started.elapsed() >= crate::update::LINE_HOLD || shared.stop.load(Ordering::SeqCst) {
                return Response::json(200, &answer);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// How long an asked tracker counts for the split of `debugreq::BUDGET` after its update line
/// came: two lines' time (`update::LINE_HOLD`) and some.
const DEBUG_LINE_FRESH: Duration = Duration::from_secs(120);

/// Debug uploads whose bodies are read at a time outside `Limits::max_conns`.
const MAX_DEBUG_BODIES: usize = 64;

/// The body of a debug upload being read: it comes at the tracker's pace (`debugreq`), a minute
/// or more for a picture, and meanwhile its connection counts here instead of in `conns`, so
/// slow uploads of many asked trackers never take the places of prices and questions.
struct DebugBody<'a>(&'a Shared);

impl<'a> DebugBody<'a> {
    fn open(shared: &'a Shared) -> Option<DebugBody<'a>> {
        if shared.debug_bodies.fetch_add(1, Ordering::SeqCst) >= MAX_DEBUG_BODIES {
            shared.debug_bodies.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        shared.conns.fetch_sub(1, Ordering::SeqCst);
        Some(DebugBody(shared))
    }
}

impl Drop for DebugBody<'_> {
    fn drop(&mut self) {
        self.0.conns.fetch_add(1, Ordering::SeqCst);
        self.0.debug_bodies.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A body packed with gzip (`Content-Encoding`, the trackers' debug uploads from 1.3.227),
/// unpacked to at most `max` bytes: beyond is refused like a body too large, whatever its packed
/// size.
fn gunzip(packed: &[u8], max: usize) -> Result<Vec<u8>, Response> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(packed).take(max as u64 + 1).read_to_end(&mut out).map_err(|_| Response::error(400, "bad gzip"))?;
    if out.len() > max {
        return Err(Response::error(413, "body too large"));
    }
    Ok(out)
}

/// Answers from this size on go packed to a client that takes it: below, gzip's frame costs
/// more than it saves.
const PACK_MIN: usize = 1024;

/// Whether the client takes answers packed with gzip (`Accept-Encoding`): the trackers from
/// 1.3.228 (WinHTTP unpacks them), browsers, and Tailscale's proxy, which unpacks for a client
/// behind it that does not. Packed, the program goes in 10.8 MB instead of 27.1 MB and the market
/// page's list of all items in 17 KB instead of 119 KB (20.10.2026).
fn takes_gzip(req: &Request) -> bool {
    req.header("accept-encoding").is_some_and(|v| {
        v.split(',').any(|e| {
            let mut parts = e.split(';');
            parts.next().is_some_and(|name| name.trim().eq_ignore_ascii_case("gzip")) && !parts.any(|q| q.trim().strip_prefix("q=").and_then(|x| x.trim().parse::<f32>().ok()) == Some(0.0))
        })
    })
}

/// The program on offer packed with gzip, made once per release (about a second for 27 MB): the
/// file as read at a download, and its packed bytes. Kept for the very bytes read, whatever the
/// file's size and time say.
#[derive(Default)]
struct PackedExe(Mutex<Option<(Vec<u8>, Vec<u8>)>>);

impl PackedExe {
    fn get(&self, plain: &[u8]) -> Vec<u8> {
        let mut kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, packed)) = kept.as_ref().filter(|(p, _)| p.as_slice() == plain) {
            return packed.clone();
        }
        let packed = crate::market_net::gzip(plain);
        *kept = Some((plain.to_vec(), packed.clone()));
        packed
    }
}

/// The lists of items (`/api/v1/items`) sent lately, by their mark (`market::list_mark`). A
/// market page asks for its list every 30 seconds while it is open (and after each upload of its
/// tracker); the list of all items is 119 KB, 17 KB packed, and mostly the same as half a minute
/// before. A tracker that names the mark of the list it has (`stand`, from 1.3.233) gets the new
/// one as the difference to it (`list_diff`): a few bytes on a quiet market, the changed rows on
/// a busy one. Kept in memory; after a restart every tracker gets its list whole once.
#[derive(Default)]
struct SentLists(Mutex<std::collections::VecDeque<(String, Arc<Vec<String>>)>>);

/// Lists kept: the market pages ask few different ones (all items in two views, of one kind of
/// store); typed searches push the oldest out. About 120 KB each at most.
const SENT_LISTS: usize = 32;

impl SentLists {
    fn get(&self, mark: &str) -> Option<Arc<Vec<String>>> {
        let lists = self.0.lock().unwrap_or_else(|e| e.into_inner());
        lists.iter().find(|(m, _)| m == mark).map(|(_, rows)| rows.clone())
    }

    /// Keeps `rows` as the newest; the oldest beyond `SENT_LISTS` go.
    fn keep(&self, mark: &str, rows: Arc<Vec<String>>) {
        let mut lists = self.0.lock().unwrap_or_else(|e| e.into_inner());
        lists.retain(|(m, _)| m != mark);
        lists.push_front((mark.to_string(), rows));
        lists.truncate(SENT_LISTS);
    }
}

/// The list `rows` (each an entry as JSON) as the difference to `old`, a JSON array whose
/// entries are either `[a, b]` (the entries a to b of `old`, in their order) or an entry of its
/// own. The tracker builds the list from its old one (`market::list_rows`) and checks it against
/// the list's mark.
fn list_diff(old: &[String], rows: &[String]) -> String {
    let mut at: HashMap<&str, usize> = HashMap::with_capacity(old.len());
    for (k, r) in old.iter().enumerate().rev() {
        at.insert(r.as_str(), k);
    }
    let mut out = String::from("[");
    let mut run: Option<(usize, usize)> = None;
    let mut first = true;
    let mut put = |out: &mut String, part: &str| {
        if !std::mem::take(&mut first) {
            out.push(',');
        }
        out.push_str(part);
    };
    for r in rows {
        // The entry after the run's end when it is the same, else where it stands first.
        let next = run.map(|(_, b)| b + 1).filter(|&k| old.get(k) == Some(r));
        match next.or_else(|| at.get(r.as_str()).copied()) {
            Some(k) if next.is_some() => run = run.map(|(a, _)| (a, k)),
            Some(k) => {
                if let Some((a, b)) = run.replace((k, k)) {
                    put(&mut out, &format!("[{a},{b}]"));
                }
            }
            None => {
                if let Some((a, b)) = run.take() {
                    put(&mut out, &format!("[{a},{b}]"));
                }
                put(&mut out, r);
            }
        }
    }
    if let Some((a, b)) = run {
        put(&mut out, &format!("[{a},{b}]"));
    }
    out.push(']');
    out
}

/// The answer of `/api/v1/items`: the list whole with its mark (`stand`), or, to a tracker that
/// names the mark of a list sent lately, as the difference to it (`aus`) when that is shorter.
/// Trackers before 1.3.233 read `items` and pass the mark by.
fn list_answer(items: &[ItemHit], stand: Option<&str>, sent: &SentLists) -> Response {
    let rows: Vec<String> = items.iter().map(|h| serde_json::to_string(h).unwrap_or_else(|_| "{}".into())).collect();
    let mark = market::list_mark(&rows);
    let rows = Arc::new(rows);
    let old = stand.and_then(|s| sent.get(s));
    sent.keep(&mark, rows.clone());
    let whole = format!("{{\"items\":[{}],\"stand\":\"{}\"}}", rows.join(","), mark);
    let body = match old.map(|old| format!("{{\"aus\":{},\"stand\":\"{}\"}}", list_diff(&old, &rows), mark)) {
        Some(diff) if diff.len() < whole.len() => diff,
        _ => whole,
    };
    Response::file(body.into_bytes(), "application/json; charset=utf-8")
}

/// Debug data from an installation the operator does not ask them of (`debugreq`): refused with
/// `status`, chosen by how the trackers up to 1.3.225 take it, which send them unasked. 400 drops
/// a name or market report, the logs and a diagnostic picture without another try (anything else
/// would send the same picture again every 15 seconds); 404 clears the records of the market
/// reading waiting there and holds the next ones back for an hour.
fn unasked(shared: &Shared, install: &str, status: u16) -> Option<Response> {
    shared.debug.left(install).is_none().then(|| Response::error(status, "nicht angefordert"))
}

/// The versions taken back (`update::BANNED`, 1.3.109 and 1.3.110) hold a lock of their window
/// while their update line waits (`update::listen`), so a held line hangs their window. They are
/// answered at once: their line asks again after a pause (5 seconds, doubling up to a quarter
/// hour) with the window free in between, and still hears of a new version, which their window
/// can then install.
fn line_locks_window(mine: Option<&str>) -> bool {
    mine.and_then(crate::update::Version::parse).is_some_and(|m| m.banned())
}

/// The address this server is reached at, as the request named it: through Tailscale Funnel
/// "https://name.ts.net", on this PC "http://127.0.0.1:port".
fn public_base(req: &Request) -> String {
    let host = req.header("host").unwrap_or("127.0.0.1").trim();
    let tls = req.header("x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https")) || host.ends_with(".ts.net");
    format!("{}://{}", if tls { "https" } else { "http" }, host)
}

/// Whether the asking tracker installs the release its last check found (up to 1.3.27), by its
/// User-Agent ("Grindwatch/1.3.13"). Browsers and anything else count as new.
fn installs_stale_release(user_agent: Option<&str>) -> bool {
    let fixed = crate::update::Version::parse("1.3.28").expect("version");
    tracker_version(user_agent).is_some_and(|v| v < fixed)
}

/// The asking tracker's version by its User-Agent ("Grindwatch/1.3.13"); none for a browser and
/// for the market traffic ("Grindwatch").
fn tracker_version(user_agent: Option<&str>) -> Option<crate::update::Version> {
    user_agent.and_then(|ua| ua.trim().strip_prefix("Grindwatch/")).and_then(|v| crate::update::Version::parse(v.split_whitespace().next().unwrap_or("")))
}

/// Whether a question for the release (the check, the download page and its files) is held at
/// its version by the operator (`updateblock`): a check naming its installation (from 1.3.299,
/// and its downloads through the addresses `update_json` names) by that one, anything else by
/// the address.
fn held_release(req: &Request, ip: IpAddr, shared: &Shared, unix: i64) -> Option<crate::updateblock::Held> {
    let path = req.path.trim_end_matches('/');
    if req.method != "GET" || !(path == "/api/v1/update" || path == "/download" || path.starts_with("/download/")) {
        return None;
    }
    match req.param("install") {
        Some(install) => shared.update_block.note(install, tracker_version(req.header("user-agent")).map(|v| v.to_string()).as_deref(), ip, unix),
        None => shared.update_block.held(None, ip, unix),
    }
}

/// What a request held at its version (`held_release`) gets: that version (the asking tracker's,
/// else the one its update line named) as the one on offer, its program from the archive of
/// versions offered before (`delta::Store::kept`), no difference to the version on offer.
/// Without a kept copy the download page says what it says without a release; the
/// check still names the version, so the tracker finds itself the newest.
fn held_answer(req: &Request, held: &crate::updateblock::Held, shared: &Shared) -> Response {
    use crate::update::{EXE_ASSET, PATCH_ASSET, SHA_ASSET};
    let version = tracker_version(req.header("user-agent")).map(|v| v.to_string()).or_else(|| held.version.clone());
    let kept = version.as_ref().and_then(|v| {
        let (exe, sha256) = shared.delta.as_ref()?.kept(v)?;
        let size = std::fs::metadata(&exe).ok()?.len();
        Some(ReleaseFiles { version: v.clone(), exe, size, sha256, notes: String::new() })
    });
    match req.path.trim_end_matches('/') {
        "/api/v1/update" => match (&kept, &version) {
            (Some(r), _) => Response::json(200, &update_json(r, &public_base(req), installs_stale_release(req.header("user-agent")), req.param("install"))),
            (None, Some(v)) => Response::json(200, &serde_json::json!({ "tag_name": format!("v{v}"), "name": format!("Grindwatch {v}"), "body": "", "html_url": format!("{}/download", public_base(req)), "draft": false, "assets": [] })),
            (None, None) => Response::error(404, "no release"),
        },
        "/download" => Response::file(download_page(kept.as_ref(), page_lang(req)).into_bytes(), "text/html; charset=utf-8"),
        p if p == format!("/download/{EXE_ASSET}") => match kept.and_then(|r| std::fs::read(&r.exe).ok()) {
            Some(bytes) => Response::file(bytes, EXE_TYPE),
            None => Response::error(404, "no release"),
        },
        p if p == format!("/download/{SHA_ASSET}") => match kept {
            Some(r) => Response::file(format!("{}  {}\n", r.sha256, EXE_ASSET).into_bytes(), "text/plain; charset=utf-8"),
            None => Response::error(404, "no release"),
        },
        p if p == format!("/download/{PATCH_ASSET}") => Response::error(404, "not the version on offer"),
        _ => Response::error(404, "not found"),
    }
}

/// The version on offer in the form of a GitHub release (`update::parse_release` reads both).
///
/// Trackers up to 1.3.27 (`stale_safe`) get no size for the program. They install the release
/// their last check found, with the size it named, but fetch the checksum fresh and download
/// whatever `/download/Grindwatch.exe` serves at the click. A release landing between their
/// check and the click (on 15.10.2026 one came 15 minutes after the other) made the sizes
/// differ, and every try ended as "Der Download ist unvollständig" until their next check, up to
/// six hours later. Without a size they skip that comparison and check the file against the
/// fresh checksum alone, which still refuses any wrong byte; their progress shows "Lade
/// herunter …" without megabytes. From 1.3.28 on the tracker checks again before installing
/// and gets the size for its progress bar.
///
/// A check that names its installation (`install`, from 1.3.299) gets the addresses of the files
/// with it: the download then names it too, so a tracker at the address of one the operator
/// holds at its version (`updateblock`, one household) gets the version on offer.
fn update_json(r: &ReleaseFiles, base: &str, stale_safe: bool, install: Option<&str>) -> serde_json::Value {
    use crate::update::{EXE_ASSET, PATCH_ASSET, SHA_ASSET};
    let tail = install.filter(|i| valid_install(i)).map_or(String::new(), |i| format!("?install={i}"));
    serde_json::json!({
        "tag_name": format!("v{}", r.version),
        "name": format!("Grindwatch {}", r.version),
        "body": r.notes,
        "html_url": format!("{}/download", base),
        "draft": false,
        "assets": [
            { "name": EXE_ASSET, "browser_download_url": format!("{}/download/{}{}", base, EXE_ASSET, tail), "size": if stale_safe { 0 } else { r.size }, "state": "uploaded", "digest": format!("sha256:{}", r.sha256) },
            { "name": SHA_ASSET, "browser_download_url": format!("{}/download/{}{}", base, SHA_ASSET, tail), "size": 82, "state": "uploaded" },
            { "name": PATCH_ASSET, "browser_download_url": format!("{}/download/{}{}", base, PATCH_ASSET, tail), "size": 0, "state": "uploaded" },
        ],
    })
}

/// The texts of the download page in one language. The page is for players who have no tracker
/// yet, so it cannot follow the tracker's language setting (`i18n::lang`, one for the whole
/// program, here the server PC's): each request gets its own (`page_lang`). The release notes
/// stay as written, German with the English, French and Spanish summary after " · ".
struct PageTexts {
    about: &'static str,
    version: &'static str,
    button: &'static str,
    /// Megabytes.
    mb: &'static str,
    system: &'static str,
    new: &'static str,
    none: &'static str,
}

fn page_texts(l: Lang) -> PageTexts {
    match l {
        Lang::De => PageTexts {
            about: "Farm-Monitor für Ragnarok Zero Global. Liest nur Bildschirmpixel, kein Eingriff ins Spiel.",
            version: "Version",
            button: "Grindwatch.exe herunterladen",
            mb: "MB",
            system: "Windows 10 und 11 · Doppelklick startet und installiert, Updates kommen danach über den Knopf im Programm.",
            new: "Neu",
            none: "Gerade ist keine Version bereitgestellt. Bitte später noch mal versuchen.",
        },
        Lang::En => PageTexts {
            about: "Farm tracker for Ragnarok Zero Global. Reads only screen pixels, never touches the game.",
            version: "Version",
            button: "Download Grindwatch.exe",
            mb: "MB",
            system: "Windows 10 and 11 · A double-click starts and installs it, after that updates come through the button in the program.",
            new: "What's new",
            none: "No version is on offer right now. Please try again later.",
        },
        Lang::Fr => PageTexts {
            about: "Suivi de farm pour Ragnarok Zero Global. Lit uniquement les pixels de l'écran, sans toucher au jeu.",
            version: "Version",
            button: "Télécharger Grindwatch.exe",
            mb: "Mo",
            system: "Windows 10 et 11 · Un double-clic le lance et l'installe, ensuite les mises à jour arrivent par le bouton dans le programme.",
            new: "Nouveautés",
            none: "Aucune version n'est proposée pour le moment. Réessayez plus tard.",
        },
        Lang::Es => PageTexts {
            about: "Monitor de farmeo para Ragnarok Zero Global. Solo lee píxeles de la pantalla, sin tocar el juego.",
            version: "Versión",
            button: "Descargar Grindwatch.exe",
            mb: "MB",
            system: "Windows 10 y 11 · Un doble clic lo inicia y lo instala; después, las actualizaciones llegan con el botón del programa.",
            new: "Novedades",
            none: "Ahora mismo no hay ninguna versión disponible. Vuelve a intentarlo más tarde.",
        },
    }
}

/// The language of the download page: the one its links name (`?lang=fr`), else the first of
/// the four the browser asks for (`Accept-Language: fr-CH, fr;q=0.9, en;q=0.8`, by weight, the
/// browser's order among equal ones), English for every other language and without the header.
fn page_lang(req: &Request) -> Lang {
    if let Some(l) = req.param("lang").and_then(Lang::from_code) {
        return l;
    }
    let mut asked: Vec<(f32, Lang)> = req
        .header("accept-language")
        .unwrap_or("")
        .split(',')
        .filter_map(|part| {
            let mut it = part.split(';');
            let l = Lang::from_code(it.next()?)?;
            let q = match it.find_map(|p| p.trim().strip_prefix("q=")) {
                Some(q) => q.trim().parse::<f32>().ok()?,
                None => 1.0,
            };
            (q > 0.0).then_some((q, l))
        })
        .collect();
    asked.sort_by(|a, b| b.0.total_cmp(&a.0));
    asked.first().map_or(Lang::En, |(_, l)| *l)
}

/// The download page for new players in their language (`page_lang`): the newest version, its
/// checksum and what is new, and links to the other languages.
fn download_page(r: Option<&ReleaseFiles>, l: Lang) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let t = page_texts(l);
    // "12.3" in English, "12,3" in the others, as the tracker writes numbers (`i18n::decimal`).
    let mb = |bytes: u64| {
        let s = format!("{:.1}", bytes as f64 / 1_048_576.0);
        if l == Lang::En {
            s
        } else {
            s.replace('.', ",")
        }
    };
    let body = match r {
        Some(r) => format!(
            "<p class=v>{version} {v}</p>\
             <a class=btn href=\"/download/{exe}\">{button}</a>\
             <p class=m>{size} {unit} · {system}</p>\
             <p class=m>SHA-256: <code>{sha}</code></p>{notes}",
            version = t.version,
            v = esc(&r.version),
            exe = crate::update::EXE_ASSET,
            button = t.button,
            size = mb(r.size),
            unit = t.mb,
            system = t.system,
            sha = r.sha256,
            // A version kept from before (`held_answer`) has no notes: no empty heading.
            notes = if r.notes.trim().is_empty() { String::new() } else { format!("<h2>{}</h2><pre>{}</pre>", t.new, esc(&crate::update::notes_plain(&r.notes))) },
        ),
        None => format!("<p class=m>{}</p>", t.none),
    };
    let langs = Lang::ALL
        .iter()
        .map(|o| if *o == l { format!("<b>{}</b>", o.name()) } else { format!("<a href=\"?lang={}\">{}</a>", o.code(), o.name()) })
        .collect::<Vec<_>>()
        .join(" · ");
    format!(
        "<!doctype html><html lang={code}><head><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Grindwatch</title>\
         <style>body{{background:#141625;color:#e8e9f3;font:15px/1.5 system-ui,sans-serif;max-width:640px;margin:48px auto;padding:0 16px}}\
         h1{{font-size:28px;margin:0 0 4px}}h2{{font-size:16px;margin-top:28px}}.v{{color:#9ea3c0;margin:0 0 20px}}\
         .btn{{display:inline-block;background:#6cd49a;color:#0d1a12;font-weight:600;padding:12px 20px;border-radius:10px;text-decoration:none}}\
         .m{{color:#9ea3c0;font-size:13px}}.m a{{color:#8fb8ff}}.m b{{color:#e8e9f3;font-weight:600}}code{{font-size:12px;word-break:break-all}}pre{{white-space:pre-wrap;font:13px/1.5 system-ui,sans-serif;color:#c9cbe0}}</style></head>\
         <body><p class=m>{langs}</p><h1>Grindwatch</h1><p class=m>{about}</p>{body}</body></html>",
        code = l.code(),
        about = t.about,
    )
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

/// `offered`: the version on offer (`Shared::offered`), named in every answer; `tested`: the
/// same once it is tested here (`Shared::tested`).
fn write_response(stream: &mut TcpStream, r: &Response, offered: Option<&str>, tested: Option<&str>) -> std::io::Result<usize> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nX-Content-Type-Options: nosniff\r\n",
        r.status,
        reason(r.status),
        r.content_type,
        r.body.len()
    );
    if let Some(s) = r.retry_after {
        head.push_str(&format!("Retry-After: {}\r\n", s));
    }
    if let Some(v) = offered {
        head.push_str(&format!("{}: {}\r\n", crate::update::VERSION_HEADER, v));
    }
    if let Some(v) = tested {
        head.push_str(&format!("{}: {}\r\n", crate::update::READY_HEADER, v));
    }
    if let Some((secs, pace)) = r.debug {
        head.push_str(&format!("{}: {}\r\n{}: {}\r\n", crate::debugreq::HEADER, secs, crate::debugreq::PACE_HEADER, pace));
    }
    if let Some(secs) = r.wanted {
        head.push_str(&format!("{}: {}\r\n", crate::update::WANTED_HEADER, secs));
    }
    if r.content_type == EXE_TYPE {
        head.push_str(&format!("Content-Disposition: attachment; filename=\"{}\"\r\n", crate::update::EXE_ASSET));
    }
    if r.packed {
        head.push_str("Content-Encoding: gzip\r\nVary: Accept-Encoding\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&r.body)?;
    stream.flush()?;
    Ok(head.len() + r.body.len())
}

/// "%C3%84" and "+" decoded.
fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_request(stream: &mut TcpStream, shared: &Shared) -> Result<Request, Response> {
    let max_body = shared.limits.max_body;
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > MAX_HEAD {
            return Err(Response::error(431, "header too large"));
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Response::error(400, "incomplete request")),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return Err(Response::error(408, "timeout")),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split(' ');
    let (method, target, version) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if method.is_empty() || !target.starts_with('/') || !version.starts_with("HTTP/1.") {
        return Err(Response::error(400, "bad request line"));
    }
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect();
    if headers.iter().any(|(k, _)| k == "transfer-encoding") {
        return Err(Response::error(411, "content-length required"));
    }
    let len = match headers.iter().find(|(k, _)| k == "content-length") {
        Some((_, v)) => v.parse::<usize>().map_err(|_| Response::error(400, "bad content-length"))?,
        None => 0,
    };
    // The market reading's records carry pictures of store windows.
    let max_body = match (method, target.split('?').next()) {
        ("POST", Some(RECORDING_PATH)) => max_body.max(RECORDING_BODY),
        ("POST", Some(crate::logreport::PATH)) => max_body.max(crate::logreport::BODY),
        ("POST", Some(crate::diagreport::PATH)) => max_body.max(crate::diagreport::BODY),
        _ => max_body,
    };
    if len > max_body {
        // Read (and drop) what the client sends anyway, up to a point: closing a socket with
        // unread data resets the connection, and the client would never see the answer.
        let mut left = (len - buf.len().saturating_sub(head_end + 4)).min(1 << 20);
        while left > 0 {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => left = left.saturating_sub(n),
            }
        }
        return Err(Response::error(413, "body too large"));
    }
    let slow = method == "POST" && matches!(target.split('?').next(), Some(RECORDING_PATH | crate::logreport::PATH | crate::diagreport::PATH | "/api/v1/name-report" | "/api/v1/market-report"));
    let body_slot = if slow { DebugBody::open(shared) } else { None };
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Response::error(400, "incomplete body")),
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(_) => return Err(Response::error(408, "timeout")),
        }
    }
    drop(body_slot);
    body.truncate(len);
    let body = match headers.iter().find(|(k, _)| k == "content-encoding").map(|(_, v)| v.to_ascii_lowercase()) {
        Some(e) if e == "gzip" => gunzip(&body, max_body)?,
        Some(e) if !e.is_empty() && e != "identity" => return Err(Response::error(415, "unknown content-encoding")),
        _ => body,
    };
    let (path, qs) = target.split_once('?').unwrap_or((target, ""));
    let query = qs
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (url_decode(k), url_decode(v))
        })
        .collect();
    Ok(Request { method: method.to_string(), path: url_decode(path), query, headers, body, size: head_end + 4 + len })
}

/// The address a request comes from. Behind a tunnel or proxy on this PC every connection comes
/// from 127.0.0.1, and the proxy names the real one (Cloudflare: `CF-Connecting-IP`); from
/// anywhere else such a header could be made up, so it only counts from a loopback peer.
fn client_ip(peer: IpAddr, req: &Request) -> IpAddr {
    if peer.is_loopback() {
        let named = req
            .header("cf-connecting-ip")
            .and_then(|v| v.trim().parse().ok())
            .or_else(|| req.header("x-forwarded-for").and_then(|v| v.split(',').next()).and_then(|v| v.trim().parse().ok()));
        if let Some(ip) = named {
            return ip;
        }
    }
    peer
}

fn handle_conn(mut stream: TcpStream, shared: &Shared) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let Ok(peer) = stream.peer_addr() else { return };
    let mut seen = None;
    let mut counted = None;
    // An answer to an installation held at its version (`updateblock`), or to its address, names
    // no version on offer: the header would start a check (`update::hint`).
    let mut held = false;
    let resp = match read_request(&mut stream, shared) {
        Ok(req) => {
            let ip = client_ip(peer.ip(), &req);
            seen = Some((ip, req.method.clone(), req.path.clone(), req.header("user-agent").map(str::to_string)));
            // From outside: Tailscale names the player's address (its Funnel), the trackers and
            // pages on this PC come straight.
            counted = Some((crate::traffic::kind(&req.method, &req.path), peer.ip().is_loopback() && req.header("x-forwarded-for").is_some(), req.size));
            let mut resp = route(&req, ip, shared, Instant::now(), chrono::Utc::now().timestamp());
            resp.pack_for(&req);
            held = shared.update_block.held(req.param("install"), ip, chrono::Utc::now().timestamp()).is_some();
            resp
        }
        Err(r) => r,
    };
    let (offered, tested) = if held { (None, None) } else { (shared.offered(), shared.tested()) };
    let written = write_response(&mut stream, &resp, offered.as_deref(), tested.as_deref());
    let sent = written.is_ok();
    if let (Some(t), Some((kind, outside, size))) = (&shared.traffic, counted) {
        t.count(chrono::Utc::now().timestamp(), &kind, outside, size, written.unwrap_or(0));
    }
    // Only the program's downloads are logged.
    if let (Some(log), Some((ip, method, path, ua))) = (&shared.access, seen) {
        if crate::accesslog::what(&method, &path) == "download" {
            // A download broken off counts as status 499, not as a download; the bytes as sent
            // (packed from 1.3.228 for the trackers that unpack).
            log.record(ip, &method, &path, if sent { resp.status } else { 499 }, resp.body.len(), ua.as_deref());
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// Same bytes, compared in constant time (the key must not be guessable from response times).
fn same_key(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn valid_install(id: &str) -> bool {
    (8..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn route(req: &Request, ip: IpAddr, shared: &Shared, now: Instant, unix: i64) -> Response {
    let lim = &shared.limits;
    let take = |key: String, cost: f64, cap: f64, per_sec: f64| shared.rate.lock().map_or(Ok(()), |mut r| r.take(&key, cost, cap, per_sec, now));
    if let Err(wait) = take(format!("ip:{}", ip), 1.0, lim.requests_per_min as f64, lim.requests_per_min as f64 / 60.0) {
        return Response::limited(wait);
    }
    let server = req.param("server").unwrap_or("").trim().to_lowercase();
    // The operator's own market page (see `owner_key`): it is told who sent each price.
    let owner = req.header(&OWNER_HEADER.to_ascii_lowercase()).is_some_and(|k| same_key(k, owner_key()));
    if let Some(held) = held_release(req, ip, shared, unix) {
        return held_answer(req, &held, shared);
    }
    match (req.method.as_str(), req.path.trim_end_matches('/')) {
        ("POST", "/api/v1/observations") => {
            if !shared.key.is_empty() && !req.header("x-market-key").is_some_and(|k| same_key(k, &shared.key)) {
                return Response::error(401, "key missing or wrong");
            }
            let Ok(up) = serde_json::from_slice::<Upload>(&req.body) else { return Response::error(400, "bad json") };
            if up.observations.len() > lim.max_batch {
                return Response::error(413, "too many observations");
            }
            if !valid_install(&up.install) {
                return Response::error(400, "bad install id");
            }
            let n = up.observations.len() as f64;
            if let Err(w) = take(format!("upload:{}", up.install), 1.0, lim.uploads_per_min as f64, lim.uploads_per_min as f64 / 60.0) {
                return Response::limited(w);
            }
            if let Err(w) = take(format!("obs:{}", up.install), n, lim.obs_per_hour_install as f64, lim.obs_per_hour_install as f64 / 3600.0) {
                return Response::limited(w);
            }
            if let Err(w) = take(format!("obsip:{}", ip), n, lim.obs_per_hour_ip as f64, lim.obs_per_hour_ip as f64 / 3600.0) {
                return Response::limited(w);
            }
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|mut db| {
                let _ = db.seen(&up.install, &up.client, None, unix);
                db.insert_from(&up.install, &up.client, &up.observations, unix)
            }) {
                Ok(rep) => {
                    // The database is free again: the market page may ask at once, and what is new
                    // or more complete goes to the other sites.
                    if let Some(f) = shared.on_stored.as_ref().filter(|_| !rep.items.is_empty()) {
                        (f.0)(rep.accepted as u64, &rep.items);
                    }
                    if !rep.items.is_empty() {
                        shared.feed.poke();
                        // The price alarms held look at the new rows (`wait_for_price`).
                        shared.stored.fetch_add(1, Ordering::SeqCst);
                    }
                    Response::json(200, &rep)
                }
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/prices") => {
            let Some(item) = req.param("item").filter(|i| !i.trim().is_empty() && i.len() <= 100) else { return Response::error(400, "item missing") };
            let variant = Variant::asked(req);
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.prices_of(item, variant.as_ref(), &server, unix)) {
                Ok(Some(p)) => Response::json(200, &p),
                Ok(None) => Response::error(404, "no prices for this item"),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/prices/batch") => {
            let items: Vec<&str> = req.query.iter().filter(|(k, _)| k == "item").map(|(_, v)| v.as_str()).filter(|v| !v.trim().is_empty() && v.len() <= 100).collect();
            if items.is_empty() || items.len() > MAX_BATCH_ITEMS {
                return Response::error(400, "1 to 100 items");
            }
            let Ok(db) = shared.db.lock() else { return Response::error(500, "storage failed") };
            let prices: Vec<PriceInfo> = items.iter().filter_map(|i| db.prices(i, &server, unix).ok().flatten()).collect();
            Response::json(200, &serde_json::json!({ "prices": prices }))
        }
        ("GET", "/api/v1/history") => {
            let Some(item) = req.param("item").filter(|i| !i.trim().is_empty() && i.len() <= 100) else { return Response::error(400, "item missing") };
            let days = req.param("days").and_then(|d| d.parse::<u32>().ok()).unwrap_or(30).clamp(1, 365);
            let variant = Variant::asked(req);
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.history_of(item, variant.as_ref(), days, &server, unix)) {
                Ok(Some(h)) => Response::json(200, &h),
                Ok(None) => Response::error(404, "no prices for this item"),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/offers") => {
            let Some(item) = req.param("item").filter(|i| !i.trim().is_empty() && i.len() <= 100) else { return Response::error(400, "item missing") };
            let days = req.param("days").and_then(|d| d.parse::<u32>().ok()).unwrap_or(7).clamp(1, 30);
            let variant = Variant::asked(req);
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.offers_of(item, variant.as_ref(), days, &server, unix, OFFERS_LIMIT)) {
                Ok(Some(mut offers)) => {
                    senders_for(&mut offers, owner);
                    Response::json(200, &serde_json::json!({ "offers": offers }))
                }
                Ok(None) => Response::error(404, "no prices for this item"),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/affixes") => {
            // Four options with names of a few words each and their amounts.
            let q: String = req.param("q").unwrap_or("").chars().take(160).collect();
            let item: String = req.param("item").unwrap_or("").chars().take(60).collect();
            let days = req.param("days").and_then(|d| d.parse::<u32>().ok()).unwrap_or(30).clamp(1, 90);
            let kind = req.param("kind").and_then(StoreKind::of_word);
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.affix_search_of(&q, &item, kind, days, &server, unix, OFFERS_LIMIT)) {
                Ok(mut offers) => {
                    senders_for(&mut offers, owner);
                    Response::json(200, &serde_json::json!({ "offers": offers }))
                }
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/items") => {
            let q: String = req.param("q").unwrap_or("").chars().take(60).collect();
            // Only items of vending shops or of buying stores ("kind=buying", trackers from 1.3.71).
            let kind = req.param("kind").and_then(StoreKind::of_word);
            let found = shared.db.lock().map_err(|e| e.to_string()).and_then(|db| {
                let mut hits = db.search_of(&q, SEARCH_LIMIT, kind, unix)?;
                // Trackers from 1.3.51 on list the pieces of gear alike apart (older ones would
                // show one item's name several times).
                if req.param("variants") == Some("1") {
                    hits = db.variants(hits, unix, VARIANTS_PER_ITEM)?;
                    hits.truncate(VARIANTS_LIMIT);
                } else if req.param("group") == Some("1") {
                    // The market page's view "Nach Item": one entry per item, and how many of the
                    // split list's entries each piece of gear stands for.
                    for h in hits.iter_mut().filter(|h| crate::gear::is_gear(&h.item)) {
                        h.variant_count = Some(db.variant_count(&h.item, kind, unix)?).filter(|n| *n > 0);
                    }
                }
                // What each goes for, so the list shows prices without opening every item.
                for h in hits.iter_mut() {
                    let variant = h.variant.then(|| Variant { cards: h.cards.clone(), affixes: h.affixes.clone() });
                    if let Ok(Some(p)) = db.prices_of(&h.item, variant.as_ref(), &server, unix) {
                        h.price = p.best();
                        h.buying = p.vending.week.is_none() && p.buying.week.is_some();
                        // And the price it was really seen at last, in a store of either kind.
                        h.last_buying = p.buying.last_seen > p.vending.last_seen;
                        h.last_price = if h.last_buying { p.buying.last_price } else { p.vending.last_price };
                        // Of one kind: its best price (lowest sold, highest bought), how many prices
                        // and when last, of the 7 days.
                        if let Some(k) = kind {
                            let ks = if k == StoreKind::Buying { &p.buying } else { &p.vending };
                            h.price = ks.week.as_ref().map(|s| if k == StoreKind::Buying { s.max } else { s.min });
                            h.count = ks.week.as_ref().map_or(0, |s| s.count as u64);
                            h.last_seen = ks.last_seen.unwrap_or(h.last_seen);
                            h.buying = k == StoreKind::Buying;
                            h.last_price = ks.last_price;
                            h.last_buying = h.buying;
                        }
                    } else if kind.is_some() {
                        h.price = None;
                    }
                }
                // Of one kind: only what such stores had in the 7 days (a piece of gear alike
                // may have been seen in the other kind only).
                if kind.is_some() {
                    hits.retain(|h| h.price.is_some());
                }
                Ok(hits)
            });
            match found {
                Ok(items) => list_answer(&items, req.param("stand"), &shared.lists),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("POST", "/api/v1/maps") => {
            if !shared.key.is_empty() && !req.header("x-market-key").is_some_and(|k| same_key(k, &shared.key)) {
                return Response::error(401, "key missing or wrong");
            }
            let Ok(up) = serde_json::from_slice::<MapUpload>(&req.body) else { return Response::error(400, "bad json") };
            if up.pieces.len() > mapshare::MAX_PIECES || up.stretches.len() > mapshare::MAX_STRETCHES {
                return Response::error(413, "too many pieces");
            }
            if !valid_install(&up.install) {
                return Response::error(400, "bad install id");
            }
            if let Err(w) = take(format!("mapup:{}", up.install), 1.0, lim.uploads_per_min as f64, lim.uploads_per_min as f64 / 60.0) {
                return Response::limited(w);
            }
            let n = up.pieces.len() as f64;
            if let Err(w) = take(format!("pieces:{}", up.install), n, lim.pieces_per_hour_install as f64, lim.pieces_per_hour_install as f64 / 3600.0) {
                return Response::limited(w);
            }
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|mut db| {
                let _ = db.seen(&up.install, &up.client, None, unix);
                let mut rep = db.insert_hunts_from(&up.install, &up.client, up.server.as_deref(), &up.pieces, unix)?;
                rep.stretches = db.insert_stretches(&up.install, &up.client, &up.stretches, unix)?;
                Ok(rep)
            }) {
                Ok(rep) => Response::json(200, &rep),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/maps") => {
            let f = HuntFilter::from_request(req, &server);
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.ranking(&f, unix)) {
                Ok(maps) => Response::json(200, &RankingReply { maps, days: f.days }),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/maps/detail") => {
            let Some(map) = req.param("map").filter(|m| !m.trim().is_empty() && m.len() <= 60) else { return Response::error(400, "map missing") };
            let f = HuntFilter::from_request(req, &server);
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.map_detail(map, &f, unix)) {
                Ok(Some(d)) => Response::json(200, &d),
                Ok(None) => Response::error(404, "no data for this map"),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("POST", "/api/v1/name-report") => {
            if !shared.key.is_empty() && !req.header("x-market-key").is_some_and(|k| same_key(k, &shared.key)) {
                return Response::error(401, "key missing or wrong");
            }
            let Ok(r) = serde_json::from_slice::<crate::namereport::NameReport>(&req.body) else { return Response::error(400, "bad json") };
            let png = match r.check() {
                Ok(png) => png,
                Err(why) => return Response::error(400, why),
            };
            if let Some(no) = unasked(shared, &r.install, 400) {
                return no;
            }
            if let Err(w) = take(format!("namereport:{}", r.install), 1.0, 10.0, 10.0 / 3600.0) {
                return Response::limited(w);
            }
            let Some(dir) = shared.reports_dir.as_deref() else { return Response::error(500, "storage failed") };
            if let Ok(db) = shared.db.lock() {
                let _ = db.seen(&r.install, &r.client, None, unix);
            }
            match crate::namereport::store(dir, &r, &png, chrono::Local::now()) {
                Ok(_) => Response::json(200, &serde_json::json!({ "ok": true })),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("POST", "/api/v1/market-report") => {
            if !shared.key.is_empty() && !req.header("x-market-key").is_some_and(|k| same_key(k, &shared.key)) {
                return Response::error(401, "key missing or wrong");
            }
            let Ok(r) = serde_json::from_slice::<crate::marketreport::MarketReport>(&req.body) else { return Response::error(400, "bad json") };
            let png = match r.check() {
                Ok(png) => png,
                Err(why) => return Response::error(400, why),
            };
            if let Some(no) = unasked(shared, &r.install, 400) {
                return no;
            }
            if let Err(w) = take(format!("marketreport:{}:{}", r.reason, r.install), 1.0, 10.0, 10.0 / 3600.0) {
                return Response::limited(w);
            }
            // A map not read after a loading screen, and loot without item messages, go to their
            // own folders beside the market's.
            let dir = shared.market_reports_dir.as_deref().and_then(|d| d.parent()).map(|p| r.folder(p));
            let Some(dir) = dir.as_deref() else { return Response::error(500, "storage failed") };
            if let Ok(db) = shared.db.lock() {
                let _ = db.seen(&r.install, &r.client, None, unix);
            }
            match crate::marketreport::store(dir, &r, &png, chrono::Local::now()) {
                Ok(_) => Response::json(200, &serde_json::json!({ "ok": true })),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("POST", RECORDING_PATH) => {
            if !shared.key.is_empty() && !req.header("x-market-key").is_some_and(|k| same_key(k, &shared.key)) {
                return Response::error(401, "key missing or wrong");
            }
            let Ok(up) = serde_json::from_slice::<crate::marketrec::RecordingUpload>(&req.body) else { return Response::error(400, "bad json") };
            if !valid_install(&up.install) {
                return Response::error(400, "bad install id");
            }
            if up.client.is_empty() || up.client.len() > 20 || !up.client.chars().all(|c| c.is_ascii_digit() || c == '.') {
                return Response::error(400, "bad client version");
            }
            if up.records.is_empty() || up.records.len() > crate::marketrec::SENT_RECORDS {
                return Response::error(413, "too many records");
            }
            let checked = match up.records.iter().map(|r| r.check().map(|f| (r, f))).collect::<Result<Vec<_>, _>>() {
                Ok(c) => c,
                Err(why) => return Response::error(400, why),
            };
            if let Some(no) = unasked(shared, &up.install, 404) {
                return no;
            }
            if let Err(w) = take(format!("recording:{}", up.install), 1.0, RECORDINGS_PER_MIN, RECORDINGS_PER_MIN / 60.0) {
                return Response::limited(w);
            }
            let mb = req.body.len() as f64 / 1e6;
            if let Err(w) = take(format!("recmb:{}", up.install), mb, RECORDING_MB_PER_HOUR, RECORDING_MB_PER_HOUR / 3600.0) {
                return Response::limited(w);
            }
            let Some(root) = shared.recordings_dir.as_deref() else { return Response::error(500, "storage failed") };
            if let Ok(db) = shared.db.lock() {
                let _ = db.seen(&up.install, &up.client, None, unix);
            }
            let today = chrono::Local::now().date_naive();
            let dir = root.join(&up.install).join(today.format("%Y-%m-%d").to_string());
            let mut total = shared.recordings_bytes.lock().unwrap_or_else(|e| e.into_inner());
            let mut bytes = *total.get_or_insert_with(|| crate::marketrec::dir_bytes(root));
            for (r, files) in &checked {
                match r.store(&dir, files) {
                    Ok((_, n)) => bytes += n,
                    Err(_) => return Response::error(500, "storage failed"),
                }
            }
            if bytes > RECORDINGS_CAP {
                bytes = crate::marketrec::prune(root, RECORDINGS_CAP / 10 * 9, RECORDINGS_DAYS, today);
            }
            *total = Some(bytes);
            Response::json(200, &serde_json::json!({ "ok": true, "stored": checked.len() }))
        }
        ("POST", crate::logreport::PATH) => {
            if !shared.key.is_empty() && !req.header("x-market-key").is_some_and(|k| same_key(k, &shared.key)) {
                return Response::error(401, "key missing or wrong");
            }
            let Ok(r) = serde_json::from_slice::<crate::logreport::LogReport>(&req.body) else { return Response::error(400, "bad json") };
            if let Err(why) = r.check() {
                return Response::error(400, why);
            }
            if let Some(no) = unasked(shared, &r.install, 400) {
                return no;
            }
            if let Err(w) = take(format!("logreport:{}", r.install), 1.0, 6.0, 6.0 / 3600.0) {
                return Response::limited(w);
            }
            let Some(root) = shared.logs_dir.as_deref() else { return Response::error(500, "storage failed") };
            if let Ok(db) = shared.db.lock() {
                let _ = db.seen(&r.install, &r.client, None, unix);
            }
            match crate::logreport::store(root, &r, chrono::Local::now()) {
                Ok(_) => Response::json(200, &serde_json::json!({ "ok": true })),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("POST", crate::diagreport::PATH) => {
            if !shared.key.is_empty() && !req.header("x-market-key").is_some_and(|k| same_key(k, &shared.key)) {
                return Response::error(401, "key missing or wrong");
            }
            let Ok(r) = serde_json::from_slice::<crate::diagreport::DiagReport>(&req.body) else { return Response::error(400, "bad json") };
            let png = match r.check() {
                Ok(png) => png,
                Err(why) => return Response::error(400, why),
            };
            if let Some(no) = unasked(shared, &r.install, 400) {
                return no;
            }
            if let Err(w) = take(format!("diagreport:{}", r.install), 1.0, 30.0, 30.0 / 3600.0) {
                return Response::limited(w);
            }
            let Some(root) = shared.diag_dir.as_deref() else { return Response::error(500, "storage failed") };
            if let Ok(db) = shared.db.lock() {
                let _ = db.seen(&r.install, &r.client, None, unix);
            }
            match crate::diagreport::store(root, &r, &png, chrono::Local::now()) {
                Ok(_) => Response::json(200, &serde_json::json!({ "ok": true })),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/update/wait") => wait_for_release(req, ip, shared),
        ("POST", crate::pricealarm::PATH) => wait_for_price(req, shared, unix),
        // Where the common market server is (`market::DEFAULT_SERVER_FILE`): `markt.json` next
        // to the database, `{"server_url": "https://…"}`, so the trackers follow a move without a
        // new version; nothing there means the built-in address.
        ("GET", "/markt.json") => match shared.release_dir.as_deref().and_then(|r| r.parent()).and_then(|d| std::fs::read(d.join("markt.json")).ok()) {
            Some(bytes) => Response::file(bytes, "application/json"),
            None => Response::error(404, "no markt.json"),
        },
        ("GET", "/api/v1/update") => match shared.release_dir.as_deref().and_then(release_files) {
            Some(r) => Response::json(200, &update_json(&r, &public_base(req), installs_stale_release(req.header("user-agent")), req.param("install"))),
            None => Response::error(404, "no release"),
        },
        ("GET", "/download" | "/download/") => Response::file(download_page(shared.release_dir.as_deref().and_then(release_files).as_ref(), page_lang(req)).into_bytes(), "text/html; charset=utf-8"),
        ("GET", p) if p == format!("/download/{}", crate::update::EXE_ASSET) => {
            match shared.release_dir.as_deref().and_then(release_files).and_then(|r| std::fs::read(&r.exe).ok()) {
                Some(bytes) if takes_gzip(req) && bytes.len() >= PACK_MIN => Response { packed: true, ..Response::file(shared.packed_exe.get(&bytes), EXE_TYPE) },
                Some(bytes) => Response::file(bytes, EXE_TYPE),
                None => Response::error(404, "no release"),
            }
        }
        ("GET", p) if p == format!("/download/{}", crate::update::PATCH_ASSET) => {
            let (Some(from), Some(to)) = (req.param("von"), req.param("zu")) else { return Response::error(400, "von and zu required") };
            match (&shared.delta, shared.release_dir.as_deref().and_then(release_files)) {
                (Some(d), Some(r)) if r.sha256.eq_ignore_ascii_case(to) => match d.patch(from, &r.exe, &r.sha256, PATCH_WAIT) {
                    Some(bytes) => Response::file(bytes, PATCH_TYPE),
                    None => Response::error(404, "no difference from this version"),
                },
                _ => Response::error(404, "not the version on offer"),
            }
        }
        ("GET", p) if p == format!("/download/{}", crate::update::SHA_ASSET) => match shared.release_dir.as_deref().and_then(release_files) {
            Some(r) => Response::file(format!("{}  {}\n", r.sha256, crate::update::EXE_ASSET).into_bytes(), "text/plain; charset=utf-8"),
            None => Response::error(404, "no release"),
        },
        ("GET", "/api/v1/health") | ("GET", "") => {
            let (stored, hunts, c) = shared.db.lock().map_or((0, 0, Counts::default()), |d| (d.count(), d.hunt_count(), d.counts));
            Response::json(
                200,
                &serde_json::json!({ "ok": true, "service": "Grindwatch Marktserver", "version": env!("CARGO_PKG_VERSION"), "stored": stored, "map_pieces": hunts,
                    "since_start": { "accepted": c.accepted, "duplicates": c.duplicates, "rejected": c.rejected } }),
            )
        }
        (_, "/api/v1/observations" | "/api/v1/name-report" | "/api/v1/market-report" | RECORDING_PATH | crate::logreport::PATH | crate::diagreport::PATH | "/api/v1/prices" | "/api/v1/prices/batch" | "/api/v1/history" | "/api/v1/offers" | "/api/v1/affixes" | "/api/v1/items" | "/api/v1/maps" | "/api/v1/maps/detail" | "/api/v1/health" | crate::pricealarm::PATH) => {
            Response::error(405, "method not allowed")
        }
        _ => Response::error(404, "not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::market::{Observation, StoreKind};
    use crate::market_net;

    fn temp_db(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("grindwatch_market_srv_{}_{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("markt.sqlite")
    }

    fn opts(tag: &str, key: &str, limits: Limits) -> Options {
        Options { bind: "127.0.0.1:0".into(), db: temp_db(tag), key: key.into(), limits, backup_dir: None, version: env!("CARGO_PKG_VERSION").into(), test_time: TEST_TIME, on_stored: None, on_feed: None }
    }

    /// The operator asks `who` (an installation, its start or "alle") for its debug data, until
    /// far ahead (`debugreq::FILE` next to the database `db`).
    fn ask(db: &std::path::Path, who: &str) {
        let dir = db.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(crate::debugreq::FILE), format!("{{\"{who}\": \"2099-01-01 00:00\"}}")).unwrap();
    }

    fn o(item: &str, price: u64, kind: StoreKind, ago: i64) -> Observation {
        Observation { item: item.into(), price, amount: Some(2), kind, map: Some("prontera".into()), server: None, shop: None, merchant: Some("Annex".into()), affixes: Vec::new(), cards: Vec::new(), source: String::new(), checked: true, enchants: None, slots: None, pos: None, seen_at: chrono::Utc::now().timestamp() - ago, reader: None }
    }

    fn upload(url: &str, key: Option<&str>, install: &str, obs: Vec<Observation>) -> market_net::Reply {
        let body = serde_json::to_vec(&Upload { install: install.into(), client: "test".into(), observations: obs }).unwrap();
        let headers: Vec<(&str, &str)> = key.map(|k| vec![("X-Market-Key", k)]).unwrap_or_default();
        market_net::post_json(&format!("{}/api/v1/observations", url), &headers, &body, Duration::from_secs(5)).unwrap()
    }

    fn get(url: &str, path: &str) -> market_net::Reply {
        market_net::get(&format!("{}{}", url, path), &[], Duration::from_secs(5)).unwrap()
    }

    /// The download page as a browser asking for `accept` (`Accept-Language`) gets it.
    fn page_in(url: &str, path: &str, accept: &str) -> String {
        market_net::get(&format!("{}{}", url, path), &[("Accept-Language", accept)], Duration::from_secs(5)).unwrap().body
    }

    /// What an upload stored reaches the market page of the server's PC as it is stored: how many
    /// prices are new and their items. A row again (it may complete the one kept) names its item
    /// too; an upload refused whole says nothing; the items do not go back to the tracker.
    #[test]
    fn stored_prices_reach_the_page_at_once() {
        let told: Arc<Mutex<Vec<(u64, Vec<String>)>>> = Default::default();
        let mut opt = opts("onstored", "", Limits::default());
        let t = told.clone();
        opt.on_stored = Some(OnStored(Arc::new(move |added, items| t.lock().unwrap().push((added, items.to_vec())))));
        let s = Server::start(opt).unwrap();
        let url = format!("http://{}", s.addr());
        let r = upload(&url, None, "onstored-install-1", vec![o("Oridecon", 13_000, StoreKind::Vending, 30), o("Elunium", 9_000, StoreKind::Vending, 30), o("elunium", 9_500, StoreKind::Vending, 30)]);
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(!r.body.contains("items"), "{}", r.body);
        assert_eq!(upload(&url, None, "onstored-install-1", vec![o("Elunium", 9_000, StoreKind::Vending, 30)]).status, 200);
        assert_eq!(upload(&url, None, "onstored-install-1", vec![o("Elunlum", 9_000, StoreKind::Vending, 30)]).status, 200);
        s.stop();
        assert_eq!(*told.lock().unwrap(), vec![(3, vec!["elunium".to_string(), "oridecon".to_string()]), (0, vec!["elunium".to_string()])]);
    }

    /// A tracker's report of an unreadable name: kept as picture and text in `namen-meldungen`
    /// next to the database, with the key where one is set; a wrong one refused; more than ten an
    /// hour from one installation held off.
    #[test]
    fn name_reports_are_kept_next_to_the_database() {
        let o = opts("namereport", "geheim", Limits::default());
        let dir = o.db.parent().unwrap().join(crate::namereport::DIR);
        let db = o.db.clone();
        let s = Server::start(o).unwrap();
        let url = format!("http://{}", s.addr());
        let img = crate::imageops::Rgba { w: 250, h: 150, data: vec![255; 250 * 150 * 4] };
        let png = crate::imageops::png_bytes_rgba(img.w, img.h, &img.data).unwrap();
        let mut r = crate::namereport::NameReport::new((1024, 768), "fenster", &["Basic Information (groß) bei (-4, -2): Name aus den Pixeln: „Hödr“".to_string()], &png);
        r.install = "test-install-1".into();
        let post = |r: &crate::namereport::NameReport, key: &str| {
            let body = serde_json::to_vec(r).unwrap();
            market_net::post_json(&format!("{url}/api/v1/name-report"), &[("X-Market-Key", key)], &body, Duration::from_secs(5)).unwrap().status
        };
        assert_eq!(post(&r, "falsch"), 401);
        assert_eq!(post(&crate::namereport::NameReport { what: "bild".into(), ..r.clone() }, "geheim"), 400);
        assert_eq!(post(&r, "geheim"), 400, "nobody asked for it");
        assert!(!dir.exists());
        ask(&db, "test-install-1");
        assert_eq!(post(&r, "geheim"), 200);
        let files: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(files.len(), 2, "{files:?}");
        let txt = files.iter().find(|f| f.ends_with(".txt")).unwrap();
        assert!(std::fs::read_to_string(dir.join(txt)).unwrap().contains("„Hödr“"));
        assert_eq!(std::fs::read(dir.join(txt.replace(".txt", ".png"))).unwrap(), png);
        // Ten an hour from one installation; the eleventh waits.
        for _ in 1..10 {
            assert_eq!(post(&r, "geheim"), 200);
        }
        assert_eq!(post(&r, "geheim"), 429);
        assert_eq!(get(&url, "/api/v1/name-report").status, 405);
        s.stop();
    }

    /// The update line names the seconds a tracker sends its debug data while the operator asks
    /// for them (`debugreq`), and answers at once when the tracker believes otherwise: a search
    /// begun or ended reaches it within a moment, not after the line's 55 seconds.
    #[test]
    fn the_update_line_tells_whom_the_operator_asks() {
        let o = opts("debugline", "", Limits::default());
        let db = o.db.clone();
        let s = Server::start(o).unwrap();
        let url = format!("http://{}", s.addr());
        let mine = env!("CARGO_PKG_VERSION");
        let line = |install: &str, sends: bool| {
            let t = Instant::now();
            let r = get(&url, &format!("/api/v1/update/wait?have={mine}&tested=&mine={mine}&install={install}&auto=1&debug={}", if sends { 1 } else { 0 }));
            assert_eq!(r.status, 204);
            (r.debug, t.elapsed())
        };
        ask(&db, "b382af66");
        let (debug, took) = line("b382af6668ba9c4b", false);
        assert!(took < Duration::from_secs(5), "answered at once: {took:?}");
        assert_eq!(debug, Some(crate::debugreq::MAX_SECS as u64), "asked, a week at most");
        let (debug, took) = line(INSTALL, true);
        assert!(took < Duration::from_secs(5) && debug.is_none(), "another one is not asked: told at once ({took:?})");
        // A tracker that knows it is asked waits; the search ends: answered within a moment.
        let srv_db = db.clone();
        let end = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            std::fs::write(srv_db.parent().unwrap().join(crate::debugreq::FILE), "{}").unwrap();
        });
        let (debug, took) = line("b382af6668ba9c4b", true);
        end.join().unwrap();
        assert!(debug.is_none() && took >= Duration::from_secs(2) && took < Duration::from_secs(10), "{debug:?} after {took:?}");
        s.stop();
    }

    /// The operator asks installations to update (`update::WANTED_FILE`; 2026-11-11 a player with
    /// automatic updates off stayed on 1.3.276, which read nothing at 250 % UI scaling, and
    /// nothing the server said could change that): the update line names the request in
    /// `update::WANTED_HEADER`, at once when the tracker believes otherwise, apart from the debug
    /// data. The tracker's updater, its switch off, takes it (`update::State::wanted`, which makes
    /// the window install the tested version, `update_ui`) and hears within moments when it is
    /// taken back.
    #[test]
    fn the_update_line_tells_whom_the_operator_wants_updated() {
        use crate::update;
        let mut o = opts("wantedline", "", Limits::default());
        o.version = "9.9.9".into();
        let dir = o.db.parent().unwrap().to_path_buf();
        offer_release(&o, "9.9.9");
        let wanted_file = dir.join(update::WANTED_FILE);
        let s = Server::start(o).unwrap();
        let url = format!("http://{}", s.addr());
        let line = |install: &str, believes: bool| {
            let t = Instant::now();
            let r = get(&url, &format!("/api/v1/update/wait?have=9.9.9&tested=&mine=9.9.9&install={install}&auto=0&debug=0&wanted={}", u8::from(believes)));
            assert_eq!(r.status, 204);
            (r.wanted, r.debug, t.elapsed())
        };
        let (wanted, _, took) = line("b382af6668ba9c4b", true);
        assert!(wanted.is_none() && took < Duration::from_secs(5), "no list: nobody, told at once ({took:?})");
        std::fs::write(&wanted_file, r#"{"B382AF66": "2099-01-01 00:00"}"#).unwrap();
        let (wanted, debug, took) = line("b382af6668ba9c4b", false);
        assert!(took < Duration::from_secs(5), "answered at once: {took:?}");
        assert_eq!((wanted, debug), (Some(crate::debugreq::MAX_SECS as u64), None), "asked to update, a week at most; no debug data");
        let (wanted, _, took) = line(INSTALL, true);
        assert!(wanted.is_none() && took < Duration::from_secs(5), "another one is not asked: told at once ({took:?})");

        // The tracker, automatic updates off: its line hears the request.
        let log = dir.join("tracker-verlauf.txt");
        let u = update::Updater::spawn(update::Options {
            url: Some(format!("{url}/api/v1/update")),
            exe: dir.join("installiert").join(update::EXE_ASSET),
            current: update::Version::parse("1.0.0").unwrap(),
            first_check: Duration::from_secs(3600),
            watch: Duration::from_secs(1),
            wake: None,
            log: Some(log.clone()),
            hint_gap: update::HINT_GAP,
            retries: &update::INSTALL_RETRIES,
        });
        u.set_report("b382af6668ba9c4b", false);
        // The first line may have gone before the installation was known: it is answered at once
        // (9.9.9 on offer), the next names it. Held a whole line only should the start be slow.
        let wait_for = |what: &str, at_most: Duration, done: &dyn Fn(&update::State) -> bool| {
            let t = Instant::now();
            while !done(&u.state()) {
                assert!(t.elapsed() < at_most, "{what}: {:?}", u.state());
                std::thread::sleep(Duration::from_millis(50));
            }
            t.elapsed()
        };
        wait_for("asked", update::LINE_HOLD + Duration::from_secs(15), &|s| s.wanted && s.available.is_some());
        assert_eq!(u.state().install, update::Install::Idle, "the updater itself installs nothing: the window decides");
        std::fs::write(&wanted_file, "{}").unwrap();
        let took = wait_for("taken back", Duration::from_secs(10), &|s| !s.wanted);
        assert!(took < Duration::from_secs(5), "within moments, not after the line's hold: {took:?}");
        let notes = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(notes.contains("der Betreiber fordert das Update an") && notes.contains("Update-Anforderung des Betreibers vorbei"), "{notes}");
        s.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Unasked, the tracker keeps its debug data at home: the name report and the diagnostic
    /// picture wait, no log goes. Once the server asks, what waits goes at once, the logs as
    /// they are.
    #[test]
    fn the_tracker_sends_its_debug_data_only_when_asked() {
        let o = opts("worker_asked", "k", Limits::default());
        let base = o.db.parent().unwrap().to_path_buf();
        ask(&o.db, "alle");
        let srv = Server::start(o).unwrap();
        let dir = std::env::temp_dir().join(format!("grindwatch_market_worker_asked_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("debug")).unwrap();
        std::fs::write(dir.join("gewicht-protokoll.csv"), "20.10.2026;01:12:00;Kasuu;Nordfeld Cave 2F;an;100;5800;1,7\r\n").unwrap();
        crate::logreport::skip(&dir);
        let r = crate::diagreport::DiagReport::new(crate::diagreport::REASON_EXP, 1, (640, 480), &["Char: Tester".to_string()]);
        crate::diagreport::queue(&dir, r, None, chrono::Local::now()).unwrap();
        let cfg = crate::config::MarketConfig { server_url: format!("http://{}", srv.addr()), upload_key: "k".into(), ..Default::default() };
        let mut w = market::Worker::new(cfg, None, dir.clone());
        w.set_asked(|| false);
        let png = crate::imageops::png_bytes_rgba(64, 8, &[30; 64 * 8 * 4]).unwrap();
        w.command(market::Cmd::NameReport(crate::namereport::NameReport::new((1024, 768), "zeile", &["Zeile über der HP-Leiste: keine Zeile".to_string()], &png)));
        let count = |d: &str| walk(&base.join(d));
        for _ in 0..3 {
            w.tick();
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!((count(crate::namereport::DIR), count(crate::diagreport::DIR), count(crate::logreport::DIR)), (0, 0, 0), "unasked: nothing goes");
        assert_eq!(crate::diagreport::queued(&dir).len(), 1, "the picture waits at home");
        w.set_asked(|| true);
        let t = Instant::now();
        // The picture's thread takes it out of the queue only after the server stored it.
        let waiting = || count(crate::namereport::DIR) == 0 || count(crate::diagreport::DIR) == 0 || count(crate::logreport::DIR) == 0 || !crate::diagreport::queued(&dir).is_empty();
        while waiting() && t.elapsed() < Duration::from_secs(20) {
            w.tick();
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(count(crate::namereport::DIR) > 0 && count(crate::diagreport::DIR) > 0, "asked: what waited goes at once");
        assert!(count(crate::logreport::DIR) > 0, "and the logs as they are, though nothing changed since they last counted as sent");
        assert!(crate::diagreport::queued(&dir).is_empty());
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Asked, the debug data still must not choke the server PC's line (`debugreq::BUDGET`): the
    /// update line names each asked tracker its share of the budget, two asked trackers half each,
    /// an unasked one nothing. A tracker sends packed with gzip and piece by piece at its pace: the
    /// picture arrives whole (the very PNG), takes the time its pace asks, and while its body comes
    /// it takes no place of prices and questions (`Limits::max_conns`). Unpacked beyond the
    /// largest body a report is refused like one too large, packed in a way the server does not
    /// know as such.
    #[test]
    fn debug_data_come_packed_and_slowly_within_one_budget() {
        use crate::debugreq::BUDGET;
        let o = opts("debugpace", "", Limits::default());
        let dir = o.db.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::debugreq::FILE), r#"{"b382af66": "2099-01-01 00:00", "cbedea42": "2099-01-01 00:00"}"#).unwrap();
        let s = Server::start(o).unwrap();
        let url = format!("http://{}", s.addr());
        let mine = env!("CARGO_PKG_VERSION");
        // Told at once: the asked ones say they send nothing, the unasked one that it sends.
        let line = |install: &str, sends: bool| {
            let r = get(&url, &format!("/api/v1/update/wait?have={mine}&tested=&mine={mine}&install={install}&auto=1&debug={}", u8::from(sends)));
            (r.debug.is_some(), r.pace)
        };
        assert_eq!(line("b382af6668ba9c4b", false), (true, Some(BUDGET)), "the only one asked: the whole budget");
        assert_eq!(line("cbedea42f6efa6f2", false), (true, Some(BUDGET / 2)));
        assert_eq!(line("b382af6668ba9c4b", false), (true, Some(BUDGET / 2)), "two asked: half each");
        assert_eq!(line(INSTALL, true), (false, None), "an unasked one is told nothing");

        // A picture as a game picture nearly is: hardly to be packed.
        let mut x = 0x9e37_79b9u32;
        let rgba: Vec<u8> = (0..200 * 200 * 4)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                if i % 4 == 3 {
                    255
                } else {
                    x as u8
                }
            })
            .collect();
        let picture = crate::imageops::png_bytes_opaque(200, 200, &rgba).unwrap();
        let mut r = crate::diagreport::DiagReport::new(crate::diagreport::REASON_EXP, 1, (200, 200), &["Char: Tester".to_string()]);
        r.install = "b382af6668ba9c4b".into();
        r.png = crate::namereport::base64_encode(&picture);
        let body = serde_json::to_vec(&r).unwrap();
        let packed = market_net::gzip(&body).len();
        assert!(packed * 10 < body.len() * 8, "the base64 of the picture packs back: {packed} of {}", body.len());
        const RATE: u64 = 40_000;
        let to = format!("{url}{}", crate::diagreport::PATH);
        let t = Instant::now();
        let sending = std::thread::spawn(move || {
            let pacer = crate::debugreq::Pacer::new();
            let reply = market_net::post_packed(&to, &[], &body, Duration::from_secs(60), Some(RATE), &pacer, true).unwrap();
            (reply.status, t.elapsed())
        });
        // Piece by piece only through WinHTTP: the Linux transport (`ureq`, the tests on the build
        // VM) waits the whole pace and then sends at once, so the body is seen coming on Windows only.
        #[cfg(windows)]
        {
            while s.shared.debug_bodies.load(Ordering::SeqCst) == 0 {
                assert!(t.elapsed() < Duration::from_secs(10) && !sending.is_finished(), "the body comes");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(s.shared.conns.load(Ordering::SeqCst), 0, "a debug body coming holds no place of the prices");
        }
        let (status, took) = sending.join().unwrap();
        assert_eq!(status, 200);
        let paced = Duration::from_secs_f64(packed as f64 / RATE as f64) - crate::debugreq::AHEAD;
        assert!(took >= paced && took < paced * 4, "{took:?} for {packed} bytes at {RATE}/s");
        let day = dir.join(crate::diagreport::DIR).join("b382af6668ba9c4b").join(chrono::Local::now().format("%Y-%m-%d").to_string());
        let pngs: Vec<_> = std::fs::read_dir(&day).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "png")).collect();
        assert_eq!(pngs.len(), 1);
        assert_eq!(std::fs::read(&pngs[0]).unwrap(), picture, "unpacked to the very PNG");

        // 17 MB of nothing packed into a few KB: refused like a body too large.
        let bomb = market_net::gzip(&vec![b' '; 17 << 20]);
        assert!(bomb.len() < 100_000);
        let post = |body: &[u8], enc: &str| market_net::post_json(&format!("{url}{}", crate::diagreport::PATH), &[("Content-Encoding", enc)], body, Duration::from_secs(10)).unwrap().status;
        assert_eq!(post(&bomb, "gzip"), 413);
        assert_eq!(post(b"kein gzip", "gzip"), 400);
        assert_eq!(post(b"{}", "br"), 415);
        assert_eq!(s.shared.debug_bodies.load(Ordering::SeqCst), 0);
        s.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Files under `dir`, in all its folders.
    fn walk(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| if e.path().is_dir() { walk(&e.path()) } else { 1 }).sum()
    }

    /// The list of trackers: the update line names version and switch, uploads name the
    /// version, and one that only sent prices before 1.3.109 is listed without them.
    #[test]
    fn trackers_name_themselves() {
        let with = opts("installs", "", Limits::default());
        // A release on offer that the lines below have not heard of: they are answered at once.
        let rel = with.db.parent().unwrap().join("release");
        std::fs::create_dir_all(&rel).unwrap();
        let exe = b"MZ Grindwatch 9.9.9".to_vec();
        std::fs::write(rel.join(crate::update::EXE_ASSET), &exe).unwrap();
        std::fs::write(rel.join(crate::update::SHA_ASSET), format!("{}  Grindwatch.exe
", crate::update::sha256::digest_hex(&exe))).unwrap();
        std::fs::write(rel.join("version.txt"), "9.9.9
").unwrap();
        let s = Server::start(with).unwrap();
        let url = format!("http://{}", s.addr());
        // An update line, as a tracker from 1.3.109 opens it.
        let line = get(&url, "/api/v1/update/wait?have=1.3.108&mine=1.3.108&install=b382af6668ba9c4b&auto=1");
        assert_eq!(line.status, 204);
        assert_eq!(upload(&url, None, INSTALL, vec![o("Elunium", 95_000, StoreKind::Vending, 30)]).status, 200);
        // A broken one names nothing.
        get(&url, "/api/v1/update/wait?have=1.3.108&install=x&auto=1");
        let rows = s.installs();
        assert_eq!(rows.len(), 2, "{rows:?}");
        let line_row = rows.iter().find(|r| r.install == "b382af6668ba9c4b").unwrap();
        assert_eq!((line_row.version.as_str(), line_row.auto, line_row.stores_day), ("1.3.108", Some(true), 0));
        let up = rows.iter().find(|r| r.install == INSTALL).unwrap();
        // The test uploads name "test", no version.
        assert_eq!((up.version.as_str(), up.auto, up.stores_day), ("", None, 1));
        // Switched off later; an upload naming no proper version leaves the version as it was.
        get(&url, "/api/v1/update/wait?have=1.3.108&mine=1.3.109&install=b382af6668ba9c4b&auto=0");
        s.shared.db.lock().unwrap().seen("b382af6668ba9c4b", "", None, chrono::Utc::now().timestamp()).unwrap();
        let again = s.installs().into_iter().find(|r| r.install == "b382af6668ba9c4b").unwrap();
        assert_eq!((again.version.as_str(), again.auto), ("1.3.109", Some(false)));
        s.stop();
    }

    /// Trackers 1.3.109 and 1.3.110 hang their window while their line is held: theirs is
    /// answered at once, also with nothing new on offer (the request gives up after 5 seconds).
    #[test]
    fn the_line_of_a_tracker_that_hangs_on_it_is_not_held() {
        let s = Server::start(opts("line109", "", Limits::default())).unwrap();
        let url = format!("http://{}", s.addr());
        for mine in ["1.3.109", "1.3.110"] {
            assert_eq!(get(&url, &format!("/api/v1/update/wait?have={mine}&mine={mine}&install=b382af6668ba9c4b&auto=1")).status, 204, "{mine}");
        }
        assert!([Some("1.3.108"), Some("1.3.111"), None].iter().all(|m| !line_locks_window(*m)));
        s.stop();
    }

    /// A version taken back in the release folder is offered neither as update nor as download.
    #[test]
    fn a_banned_version_is_not_offered() {
        use crate::update;
        let o = opts("banned", "", Limits::default());
        let rel = o.db.parent().unwrap().join("release");
        let srv = Server::start(o).unwrap();
        let url = format!("http://{}", srv.addr());
        std::fs::create_dir_all(&rel).unwrap();
        let exe = b"MZ Grindwatch 1.3.110".to_vec();
        std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
        std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::digest_hex(&exe))).unwrap();
        std::fs::write(rel.join("version.txt"), "1.3.110\n").unwrap();
        assert_eq!(get(&url, "/api/v1/update").status, 404);
        assert!(page_in(&url, "/download", "de-DE,de;q=0.9").contains("keine Version"));
        // The next one is offered again.
        std::fs::write(rel.join("version.txt"), "1.3.111\n").unwrap();
        std::thread::sleep(OFFER_FRESH);
        assert_eq!(get(&url, "/api/v1/update").status, 200);
        srv.stop();
    }

    /// A tracker's own logs (`logreport`), a megabyte and more, go to `protokoll-meldungen` per
    /// installation and day; a file not among the logs is refused.
    #[test]
    fn tracker_logs_are_kept_next_to_the_database() {
        let o = opts("logreport", "geheim", Limits::default());
        let root = o.db.parent().unwrap().join(crate::logreport::DIR);
        let db = o.db.clone();
        let s = Server::start(o).unwrap();
        let url = format!("http://{}", s.addr());
        let market: String = (0..6000).map(|i| format!("17.10. 11:11:{:02}  Kasuu (Prontera Market Street)  Verkaufsstand: Händler Nr{i} (Pixel), 3 Zeilen, 1 neu\r\n", i % 60)).collect();
        assert!(market.len() > 512 * 1024, "beyond the body of other requests");
        let file = |name: &str, text: &str| crate::logreport::LogFile { name: name.into(), text: text.into() };
        let r = crate::logreport::LogReport { install: "test-install-3".into(), client: "1.3.131".into(), files: vec![file("markt-protokoll.txt", &market[..300 * 1024]), file("gewicht-protokoll.csv", "17.10.2026;11:12:00;Kasuu;Prontera Market Street;aus;100;5800;1,7\r\n")] };
        let post = |r: &crate::logreport::LogReport, key: &str| {
            let body = serde_json::to_vec(r).unwrap();
            market_net::post_json(&format!("{url}{}", crate::logreport::PATH), &[("X-Market-Key", key)], &body, Duration::from_secs(10)).unwrap().status
        };
        assert_eq!(post(&r, "falsch"), 401);
        let mut bad = r.clone();
        bad.files.push(file("config.json", "{}"));
        assert_eq!(post(&bad, "geheim"), 400);
        assert_eq!(post(&r, "geheim"), 400, "nobody asked for them");
        assert!(!root.exists());
        ask(&db, "alle");
        assert_eq!(post(&r, "geheim"), 200);
        let day = root.join("test-install-3").join(chrono::Local::now().format("%Y-%m-%d").to_string());
        let mut files: Vec<String> = std::fs::read_dir(&day).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        files.sort();
        assert_eq!(files.len(), 3, "{files:?}");
        assert!(files[1].ends_with("_markt-protokoll.txt"), "{files:?}");
        assert_eq!(std::fs::read_to_string(day.join(&files[1])).unwrap(), r.files[0].text);
        assert_eq!(get(&url, crate::logreport::PATH).status, 405);
    }

    /// A tracker's diagnostic picture (`diagreport`), a whole game window of megabytes, goes to
    /// `diagnose-meldungen` per installation and day with its sheet; a report of no known reason
    /// is refused.
    #[test]
    fn diagnostic_pictures_are_kept_next_to_the_database() {
        let o = opts("diagreport", "geheim", Limits::default());
        let root = o.db.parent().unwrap().join(crate::diagreport::DIR);
        let db = o.db.clone();
        let s = Server::start(o).unwrap();
        let url = format!("http://{}", s.addr());
        // Noise compresses badly: a picture of 1920 x 400 is several megabytes as PNG.
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let pixels: Vec<u8> = (0..1920 * 400 * 4)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect();
        let png = crate::imageops::png_bytes_rgba(1920, 400, &pixels).unwrap();
        assert!(png.len() > 2 << 20, "{} bytes", png.len());
        let mut r = crate::diagreport::DiagReport::new(crate::diagreport::REASON_BLIP, 2, (1920, 400), &["Client 2 von 2, Char: Zanstealzu, Lv. 65".to_string()]);
        r.install = "cbedea42f6efa6f2".into();
        r.png = crate::namereport::base64_encode(&png);
        let post = |r: &crate::diagreport::DiagReport, key: &str| {
            let body = serde_json::to_vec(r).unwrap();
            market_net::post_json(&format!("{url}{}", crate::diagreport::PATH), &[("X-Market-Key", key)], &body, Duration::from_secs(30)).unwrap().status
        };
        assert_eq!(post(&r, "falsch"), 401);
        let mut bad = r.clone();
        bad.reason = "sonstwas".into();
        assert_eq!(post(&bad, "geheim"), 400);
        // Unasked: refused so that a tracker up to 1.3.225 drops the picture, never sends it again.
        assert_eq!(post(&r, "geheim"), 400);
        ask(&db, "0123456789");
        assert_eq!(post(&r, "geheim"), 400, "another installation asked");
        assert!(!root.exists());
        ask(&db, "cbedea42");
        assert_eq!(post(&r, "geheim"), 200);
        let day = root.join("cbedea42f6efa6f2").join(chrono::Local::now().format("%Y-%m-%d").to_string());
        let mut files: Vec<String> = std::fs::read_dir(&day).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        files.sort();
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files[0].ends_with("_2_lobby-kurz.png") && files[1].ends_with("_2_lobby-kurz.txt"), "{files:?}");
        assert_eq!(std::fs::read(day.join(&files[0])).unwrap(), png);
        assert!(std::fs::read_to_string(day.join(&files[1])).unwrap().contains("Char: Zanstealzu"));
        assert_eq!(get(&url, crate::diagreport::PATH).status, 405);
        s.stop();
    }

    /// A tracker whose market reading sent no store row reports its market log; the server keeps
    /// it in `markt-meldungen`, apart from the name reports.
    #[test]
    fn market_reports_are_kept_next_to_the_database() {
        let o = opts("marketreport", "geheim", Limits::default());
        let o_dir = o.db.parent().unwrap().to_path_buf();
        let dir = o_dir.join(crate::marketreport::DIR);
        let db = o.db.clone();
        let s = Server::start(o).unwrap();
        let url = format!("http://{}", s.addr());
        let state = ["Map: keine frisch gelesen".to_string()];
        let log = ["16.10. 18:20:01  (Prontera Market Street)  Map nicht frisch gelesen: 12 Zeilen warten auf sie".to_string()];
        let mut r = crate::marketreport::MarketReport::new((1920, 1080), &state, &log, None);
        r.install = "test-install-2".into();
        let post = |r: &crate::marketreport::MarketReport, key: &str| {
            let body = serde_json::to_vec(r).unwrap();
            market_net::post_json(&format!("{url}/api/v1/market-report"), &[("X-Market-Key", key)], &body, Duration::from_secs(5)).unwrap().status
        };
        assert_eq!(post(&r, "falsch"), 401);
        assert_eq!(post(&crate::marketreport::MarketReport { log: Vec::new(), ..r.clone() }, "geheim"), 400);
        assert_eq!(post(&r, "geheim"), 400, "nobody asked for it");
        assert!(!dir.exists());
        ask(&db, "alle");
        assert_eq!(post(&r, "geheim"), 200);
        let files: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(files.len(), 1, "text only, no picture: {files:?}");
        assert!(std::fs::read_to_string(dir.join(&files[0])).unwrap().contains("12 Zeilen warten auf sie"));
        assert_eq!(get(&url, "/api/v1/market-report").status, 405);
        // A map not read after a loading screen, with the corner of the picture: in its own
        // folder.
        let img = crate::imageops::Rgba { w: 180, h: 250, data: vec![90; 180 * 250 * 4] };
        let png = crate::imageops::png_bytes_rgba(img.w, img.h, &img.data).unwrap();
        let state = ["Map vor dem Ladebildschirm: Al De Baran, the Border City".to_string()];
        let log = ["16.10. 20:07:58  Ladebildschirm (Map davor: Al De Baran, the Border City)".to_string()];
        let mut m = crate::marketreport::MarketReport::new((1920, 1113), &state, &log, Some(&png));
        (m.install, m.picture, m.reason) = ("test-install-2".into(), crate::marketreport::PICTURE_CORNER.into(), crate::marketreport::REASON_MAP.into());
        assert_eq!(post(&m, "geheim"), 200);
        let maps = o_dir.join(crate::marketreport::MAP_DIR);
        let mut files: Vec<String> = std::fs::read_dir(&maps).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        files.sort();
        assert_eq!(files.len(), 2, "text and picture: {files:?}");
        assert_eq!(std::fs::read(maps.join(&files[0])).unwrap(), png);
        let text = std::fs::read_to_string(maps.join(&files[1])).unwrap();
        assert!(text.contains("Spielfenster: 1920 x 1113") && text.contains("Anlass: nach dem Ladebildschirm") && text.contains("Map davor: Al De Baran"), "{text}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "the market reports stay apart");
        // Loot without item messages, with the chat windows: in a third folder.
        let state = ["Client 1 von 3: NinaAckermann".to_string()];
        let log = ["Fenster 1: x 4 y 1166 (580 x 251), 16 Zeilen, erster Tab vorn: ja, zeigt: EXP-Zeilen".to_string()];
        let mut l = crate::marketreport::MarketReport::new((1280, 960), &state, &log, Some(&png));
        (l.install, l.picture, l.reason) = ("test-install-2".into(), crate::marketreport::PICTURE_CHAT.into(), crate::marketreport::REASON_LOOT.into());
        assert_eq!(post(&l, "geheim"), 200);
        let loot = o_dir.join(crate::marketreport::LOOT_DIR);
        let mut files: Vec<String> = std::fs::read_dir(&loot).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        files.sort();
        assert_eq!(files.len(), 2, "text and picture: {files:?}");
        let text = std::fs::read_to_string(loot.join(&files[1])).unwrap();
        assert!(text.contains("Bild: Chatfenster des Spiels") && text.contains("keine einzige Item-Meldung") && text.contains("NinaAckermann"), "{text}");
        assert_eq!((std::fs::read_dir(&dir).unwrap().count(), std::fs::read_dir(&maps).unwrap().count()), (1, 2), "the other reports stay apart");
        // An interface drawn larger than 1:1, with pieces of the picture: in a fourth folder.
        let state = ["Client 1 von 2: Name nicht gelesen".to_string()];
        let log = ["Zeile über der HP-Leiste mit OCR [\"Lv.59 hellyy\"]: keine Zeile „Lv.“ zu sehen, kein Name".to_string()];
        let mut d = crate::marketreport::MarketReport::new((1920, 1080), &state, &log, Some(&png));
        (d.install, d.picture, d.reason) = ("test-install-3".into(), crate::marketreport::PICTURE_UI.into(), crate::marketreport::REASON_DISPLAY.into());
        assert_eq!(post(&d, "geheim"), 200);
        let shown = o_dir.join(crate::marketreport::DISPLAY_DIR);
        let mut files: Vec<String> = std::fs::read_dir(&shown).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        files.sort();
        assert_eq!(files.len(), 2, "text and picture: {files:?}");
        let text = std::fs::read_to_string(shown.join(&files[1])).unwrap();
        assert!(text.contains("Bild: Stücke des Spielbilds") && text.contains("UI-Skalierung des Spiels ist an") && text.contains("hellyy"), "{text}");
        assert_eq!(std::fs::read_dir(&loot).unwrap().count(), 2, "the other reports stay apart");
        s.stop();
    }

    /// The trackers' records of the market reading are kept per installation and day as a
    /// recording, also with a picture beyond the usual body limit; a wrong key or a record with
    /// strange names is refused.
    #[test]
    fn market_recordings_are_kept_per_installation_and_day() {
        let o = opts("recording", "geheim", Limits::default());
        let root = o.db.parent().unwrap().join(crate::marketrec::UPLOAD_DIR);
        let _ = std::fs::remove_dir_all(&root);
        let db = o.db.clone();
        let s = Server::start(o).unwrap();
        let url = format!("http://{}", s.addr());
        // A picture larger than the 512 KB of other requests.
        let mut img = crate::imageops::Rgba::new(420, 420);
        let mut x: u64 = 88172645463325252;
        for b in img.data.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x >> 32) as u8;
        }
        let png = crate::imageops::png_bytes_rgba(img.w, img.h, &img.data).unwrap();
        assert!(png.len() > 512 * 1024);
        let stem = "1017-1432051-w0";
        let meta = crate::marketrec::Meta {
            client: 7,
            files: vec![format!("{stem}_panel.png")],
            live: crate::marketrec::Live { kind: Some("vending".into()), merchant: Some("Bandito".into()), ..Default::default() },
            ..Default::default()
        };
        let files = vec![
            crate::marketrec::SentFile { name: format!("{stem}_panel.png"), data: crate::namereport::base64_encode(&png) },
            crate::marketrec::SentFile { name: format!("{stem}_panel.txt"), data: "10 20 80 12 | Elunium\n".into() },
        ];
        let rec = crate::marketrec::Sent { stem: stem.into(), meta, files };
        let post = |records: Vec<crate::marketrec::Sent>, key: &str| {
            let body = serde_json::to_vec(&crate::marketrec::RecordingUpload { install: INSTALL.into(), client: "1.3.124".into(), records }).unwrap();
            market_net::post_json(&format!("{url}{RECORDING_PATH}"), &[("X-Market-Key", key)], &body, Duration::from_secs(10)).unwrap().status
        };
        assert_eq!(post(vec![rec.clone()], "falsch"), 401);
        let mut bad = rec.clone();
        bad.files[1].name = "../markt.sqlite".into();
        assert_eq!(post(vec![bad], "geheim"), 400);
        assert_eq!(post(Vec::new(), "geheim"), 413);
        // Unasked: refused so that a tracker up to 1.3.225 drops what waits and pauses an hour.
        assert_eq!(post(vec![rec.clone()], "geheim"), 404);
        assert!(!root.exists());
        ask(&db, INSTALL);
        assert_eq!(post(vec![rec.clone()], "geheim"), 200);
        let day = root.join(INSTALL).join(chrono::Local::now().format("%Y-%m-%d").to_string());
        assert_eq!(std::fs::read(day.join(format!("{stem}_panel.png"))).unwrap(), png);
        let scans = crate::marketrec::load(&day).unwrap();
        assert_eq!((scans.len(), scans[0].meta.live.merchant.as_deref()), (1, Some("Bandito")));
        // The same record again: beside the first, nothing overwritten.
        assert_eq!(post(vec![rec], "geheim"), 200);
        assert_eq!(crate::marketrec::load(&day).unwrap().len(), 2);
        assert_eq!(get(&url, RECORDING_PATH).status, 405);
        s.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    const INSTALL: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn merchants_taken_for_store_titles_are_moved() {
        // Version 2: the window's title "Merchant Shop - Name" was stored as the store's title.
        let path = temp_db("v2");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE obs (id INTEGER PRIMARY KEY, item TEXT NOT NULL, item_key TEXT NOT NULL, kind INTEGER NOT NULL,
                    price INTEGER NOT NULL, amount INTEGER, map TEXT NOT NULL DEFAULT '', server TEXT NOT NULL DEFAULT '',
                    seen_at INTEGER NOT NULL, hour INTEGER NOT NULL, received_at INTEGER NOT NULL, install TEXT NOT NULL,
                    shop TEXT NOT NULL DEFAULT '');
                 CREATE UNIQUE INDEX obs_once_shop ON obs(item_key, kind, price, map, server, shop, hour);
                 CREATE TABLE items (item_key TEXT PRIMARY KEY, item TEXT NOT NULL, count INTEGER NOT NULL, last_seen INTEGER NOT NULL);
                 INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install, shop)
                    VALUES ('Andre Card', 'andre card', 0, 190000, 'sograt desert', 1, 0, 1, 'x', 'Merchant Shop—Annex'),
                           ('Jur', 'jur', 0, 650000, 'prontera', 1, 0, 1, 'x', 's- Merchant Shop— Seller_9'),
                           ('Hammer', 'hammer', 0, 250000, 'prontera', 1, 0, 1, 'x', 'Cheap Hammers');
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        let rows: Vec<(String, String)> = db
            .conn
            .prepare("SELECT shop, merchant FROM obs ORDER BY item")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        // The hammer's merchant was never read: no offer, it goes. The Jur is gear whose options
        // were never read (see `gear_needs_window`): it goes as well, the card stays.
        assert_eq!(rows, [("".to_string(), "Annex".to_string())]);
        drop(db);
        assert_eq!(Db::open(&path).unwrap().count(), 1, "opening again changes nothing");
    }

    #[test]
    fn incomplete_prices_leave_and_are_refused() {
        // Version 3 as it was on the server PC: some rows without merchant or map.
        let path = temp_db("v3");
        let dir = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        {
            let mut db = Db::open(&path).unwrap();
            let now = chrono::Utc::now().timestamp();
            let rows = [
                Observation { seen_at: now - 60, ..o("Hydra Card", 510_000, StoreKind::Vending, 60) },
                Observation { seen_at: now - 60, ..o("Orcish Axe", 425_000, StoreKind::Vending, 60) },
                Observation { seen_at: now - 60, merchant: Some("Mage_Shop".into()), affixes: vec!["MATK +5%".into()], ..o("Arc Wand", 99_000, StoreKind::Vending, 60) },
            ];
            assert_eq!(db.insert(INSTALL, &rows, now).unwrap().accepted, 3);
            db.conn
                .execute_batch(
                    "INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install, merchant)
                        VALUES ('Jur', 'jur', 0, 650000, 'prontera', 1, 0, 1, 'x', ''),
                               ('Mummy Card', 'mummy card', 0, 300000, '', 1, 0, 1, 'x', 'Luna');
                     INSERT INTO items (item_key, item, count, last_seen) VALUES ('jur', 'Jur', 1, 1), ('mummy card', 'Mummy Card', 1, 1);
                     PRAGMA user_version = 3;",
                )
                .unwrap();
            // Without merchant or map nothing is taken any more.
            let rep = db.insert(INSTALL, &[Observation { merchant: None, ..o("Elunium", 100_000, StoreKind::Vending, 60) }, Observation { map: None, ..o("Elunium", 100_000, StoreKind::Vending, 60) }], now).unwrap();
            assert_eq!((rep.accepted, rep.rejected), (0, 2));
            let log = std::fs::read_to_string(dir.join(REFUSED_FILE)).unwrap();
            assert!(log.contains(";kein Händler gelesen") && log.contains(";keine Map"), "{log}");
            assert_eq!(db.counts, Counts { accepted: 3, duplicates: 0, rejected: 2 });
        }
        // The axe was stored without its options: listed for removal (the id of another item, or of a
        // piece with options, is left alone).
        std::fs::write(dir.join("markt-bereinigung.json"), r#"[{"id": 2, "item": "Orcish Axe"}, {"id": 1, "item": "Orcish Axe"}, {"id": 3, "item": "Arc Wand"}]"#).unwrap();
        let db = Db::open(&path).unwrap();
        let items: Vec<String> = db.conn.prepare("SELECT item FROM obs ORDER BY item").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(items, ["Arc Wand", "Hydra Card"]);
        let listed: Vec<String> = db.conn.prepare("SELECT item FROM items ORDER BY item").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(listed, ["Arc Wand", "Hydra Card"], "items without prices leave the search");
        assert!(dir.join("markt-vor-bereinigung.sqlite").exists());
        assert!(dir.join("markt-bereinigung.json.erledigt").exists() && !dir.join("markt-bereinigung.json").exists());
        let report = std::fs::read_to_string(dir.join("markt-bereinigung.txt")).unwrap();
        assert!(report.contains("3 Einträge") && report.contains("Jur;") && report.contains("Mummy Card;") && report.contains("Orcish Axe;"), "{report}");
        let backup = Connection::open(dir.join("markt-vor-bereinigung.sqlite")).unwrap();
        assert_eq!(backup.query_row("SELECT COUNT(*) FROM obs", [], |r| r.get::<_, i64>(0)).unwrap(), 5);
        drop(db);
        assert_eq!(Db::open(&path).unwrap().count(), 2, "opening again changes nothing");
    }

    #[test]
    fn store_titles_are_kept_and_old_databases_take_them() {
        // A database of version 1: no titles, one price per row and hour.
        let path = temp_db("v1");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE obs (id INTEGER PRIMARY KEY, item TEXT NOT NULL, item_key TEXT NOT NULL, kind INTEGER NOT NULL,
                    price INTEGER NOT NULL, amount INTEGER, map TEXT NOT NULL DEFAULT '', server TEXT NOT NULL DEFAULT '',
                    seen_at INTEGER NOT NULL, hour INTEGER NOT NULL, received_at INTEGER NOT NULL, install TEXT NOT NULL);
                 CREATE UNIQUE INDEX obs_once ON obs(item_key, kind, price, map, server, hour);
                 CREATE TABLE items (item_key TEXT PRIMARY KEY, item TEXT NOT NULL, count INTEGER NOT NULL, last_seen INTEGER NOT NULL);
                 INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install)
                    VALUES ('Elunium', 'elunium', 0, 100000, 'prontera', 1, 0, 1, 'x');
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        let mut db = Db::open(&path).unwrap();
        assert_eq!(db.count(), 0, "prices of version 1 name no merchant: they go");
        let now = chrono::Utc::now().timestamp();
        let titled = |shop: Option<&str>| Observation { shop: shop.map(String::from), seen_at: now - 60, ..o("Hammer", 250_000, StoreKind::Vending, 60) };
        let rep = db.insert(INSTALL, &[titled(Some("Cheap  Hammers\u{7}")), titled(Some("Weapons 4 U")), titled(Some("Cheap Hammers")), titled(None)], now).unwrap();
        assert_eq!((rep.accepted, rep.duplicates, rep.rejected), (3, 1, 0), "the same price in another store is another offer");
        let mut shops: Vec<String> = db
            .conn
            .prepare("SELECT shop FROM obs WHERE item_key = 'hammer' ORDER BY shop")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        shops.sort();
        assert_eq!(shops, ["", "Cheap Hammers", "Weapons 4 U"]);
        // The medians do not name the stores; the list of stores does, newest first.
        let info = serde_json::to_string(&db.prices("Hammer", "", now).unwrap().unwrap()).unwrap();
        assert!(!info.contains("Hammers") && !info.contains("Weapons"), "{info}");
        let earlier = Observation { shop: Some("Weapons 4 U".into()), amount: Some(5), seen_at: now - 3 * 3600, ..o("Hammer", 250_000, StoreKind::Vending, 0) };
        let older = Observation { shop: Some("Old stock".into()), seen_at: now - 9 * 86_400, ..o("Hammer", 200_000, StoreKind::Vending, 0) };
        let buyer = Observation { shop: Some("B> Hammer".into()), seen_at: now - 120, ..o("Hammer", 180_000, StoreKind::Buying, 120) };
        db.insert(INSTALL, &[earlier, older, buyer], now).unwrap();
        let offers = db.offers("hammer", 7, "", now, 60).unwrap().unwrap();
        let seen: Vec<(&str, StoreKind, u64, Option<u32>)> = offers.iter().map(|x| (x.shop.as_str(), x.kind, x.price, x.amount)).collect();
        assert_eq!(seen.len(), 4, "{seen:?}");
        let mut latest = vec![seen[0].0, seen[1].0, seen[2].0];
        latest.sort();
        assert_eq!(latest, ["", "Cheap Hammers", "Weapons 4 U"]);
        assert_eq!(seen[3], ("B> Hammer", StoreKind::Buying, 180_000, Some(2)));
        let weapons = offers.iter().find(|x| x.shop == "Weapons 4 U").unwrap();
        assert_eq!((weapons.seen_at, weapons.amount), (now - 60, Some(2)), "one row per store, with its last sighting");
        assert!(offers.iter().all(|x| x.shop != "Old stock"), "only the last 7 days");
        assert_eq!(offers.last().unwrap().shop, "B> Hammer");
        assert_eq!(offers.iter().find(|x| x.shop == "Cheap Hammers").unwrap().map, "prontera");
        assert_eq!(db.offers("nothing", 7, "", now, 60).unwrap(), None);
        // The merchant and the options of the piece from its item window; its enchantment, read
        // from the slot later, fills up the row.
        let wand = |affixes: &[&str], enchants: &[&str]| Observation {
            merchant: Some("Shopkeeper_7".into()),
            affixes: affixes.iter().map(|a| a.to_string()).collect(),
            enchants: Some(enchants.iter().map(|a| a.to_string()).collect()),
            seen_at: now - 30,
            ..o("Arc Wand", 2_599_999, StoreKind::Vending, 30)
        };
        assert_eq!(db.insert(INSTALL, &[wand(&["MATK +23"], &[])], now).unwrap().accepted, 1);
        assert_eq!(db.insert(INSTALL, &[wand(&["MATK +23", "Variable Casting Time -10%"], &["Variable Casting Time -10%"])], now).unwrap().duplicates, 1, "the same row");
        let offers = db.offers("Arc Wand", 7, "", now, 60).unwrap().unwrap();
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].merchant, "Shopkeeper_7");
        assert_eq!(offers[0].affixes, ["MATK +23", "Variable Casting Time -10%"], "the options go with the row");
        // Looking for options across items: every word must be in them.
        let staff = Observation { merchant: Some("Mage_Shop".into()), affixes: vec!["MATK +5%".into(), "Magical Damage to Demon Monsters +5%".into()], seen_at: now - 10, ..o("Staff", 99_000, StoreKind::Vending, 10) };
        db.insert(INSTALL, &[staff], now).unwrap();
        let found = |q: &str| db.affix_search(q, "", 30, "", now, 60).unwrap().iter().map(|o| (o.item.clone(), o.price)).collect::<Vec<_>>();
        assert_eq!(found("matk"), [("Staff".to_string(), 99_000), ("Arc Wand".to_string(), 2_599_999)], "newest first");
        assert_eq!(found("demon matk"), [("Staff".to_string(), 99_000)]);
        assert_eq!(found("Variable casting"), [("Arc Wand".to_string(), 2_599_999)]);
        assert!(found("hit +").is_empty() && found("100%_").is_empty());
        assert_eq!(found("").len(), 2, "without words: every piece with options");
        // Name and options together.
        let both = |item: &str, q: &str| db.affix_search(q, item, 30, "", now, 60).unwrap().iter().map(|o| o.item.clone()).collect::<Vec<_>>();
        assert_eq!(both("wand", "matk"), ["Arc Wand"]);
        assert_eq!(both("Staff", "demon"), ["Staff"]);
        assert_eq!(both("staff", "variable"), Vec::<String>::new(), "the options of another item");
        assert_eq!(both("arc wand", ""), ["Arc Wand"], "all pieces of the item with options");
        assert_eq!(both("%", "matk"), Vec::<String>::new(), "no pattern from the name");
        // A piece with cards: kept with the item, found by a card's name, also with options.
        let skel = "Archer Skeleton Card".to_string();
        let bow = Observation { merchant: Some("Bow_Shop".into()), cards: vec![skel.clone(), skel.clone(), "Elunium".into()], affixes: vec!["ATK +29".into()], seen_at: now - 5, ..o("+9 Gakkung Bow", 1_500_000, StoreKind::Vending, 5) };
        assert_eq!(db.insert(INSTALL, &[bow.clone()], now).unwrap().accepted, 1, "no card among them: the cards go, the price stays");
        let bow = Observation { cards: vec![skel.clone(), skel.clone()], ..bow };
        assert_eq!(db.insert(INSTALL, &[bow], now).unwrap().duplicates, 1);
        let offers = db.offers("+9 Gakkung Bow", 7, "", now, 60).unwrap().unwrap();
        assert_eq!((offers[0].cards.clone(), offers[0].affixes.clone()), (vec![skel.clone(), skel.clone()], vec!["ATK +29".to_string()]), "cards and options go with the row");
        let hits = db.affix_search("skeleton", "", 30, "", now, 60).unwrap();
        assert_eq!(hits.iter().map(|o| (o.item.as_str(), o.price)).collect::<Vec<_>>(), [("+9 Gakkung Bow", 1_500_000)]);
        assert_eq!(db.affix_search("archer atk", "gakkung", 30, "", now, 60).unwrap().len(), 1);
        // An amount goes with its option and is the least one; "atk" is not MATK.
        let items = |q: &str| db.affix_search(q, "", 30, "", now, 60).unwrap().into_iter().map(|o| o.item).collect::<Vec<_>>();
        assert_eq!(items("atk"), ["+9 Gakkung Bow"]);
        assert_eq!(items("atk 29"), ["+9 Gakkung Bow"]);
        assert!(items("30 atk").is_empty());
        assert_eq!(items("matk 20"), ["Arc Wand"], "MATK +23, not the Staff's MATK +5%");
        assert_eq!(items("matk 5% demon 5"), ["Staff"]);
        assert_eq!(items("matk 20 variable casting 10"), ["Arc Wand"]);
        assert!(items("matk 20 variable casting 11").is_empty());
        // Of one kind of store: only the hammer has a buying store, the others are sold.
        let names = |q: &str, k: Option<StoreKind>| db.search_of(q, 20, k, now).unwrap().into_iter().map(|h| h.item).collect::<Vec<_>>();
        assert_eq!(names("", Some(StoreKind::Buying)), ["Hammer"]);
        assert_eq!(names("hammer", Some(StoreKind::Buying)), ["Hammer"]);
        assert!(names("staff", Some(StoreKind::Buying)).is_empty());
        assert_eq!(names("staff", Some(StoreKind::Vending)), ["Staff"]);
        let sold = names("", Some(StoreKind::Vending));
        assert!(sold.len() == 4 && sold.contains(&"Hammer".to_string()), "{sold:?}");
        assert_eq!(names("", None).len(), 4);
        let pieces = |k: Option<StoreKind>| db.affix_search_of("matk", "", k, 30, "", now, 60).unwrap().len();
        assert_eq!((pieces(None), pieces(Some(StoreKind::Vending)), pieces(Some(StoreKind::Buying))), (2, 2, 0));
        // An older tracker's upload: the window's title as the store's title.
        let old = Observation { shop: Some("Merchant Shop—Annex".into()), merchant: None, seen_at: now - 20, ..o("Arc Wand", 3_000_000, StoreKind::Vending, 20) };
        db.insert(INSTALL, &[old], now).unwrap();
        let offers = db.offers("Arc Wand", 7, "", now, 60).unwrap().unwrap();
        assert_eq!((offers[0].merchant.as_str(), offers[0].shop.as_str()), ("Annex", ""));
        drop(db);
        assert_eq!(Db::open(&path).unwrap().count(), 10, "opening again changes nothing");
    }

    #[test]
    fn misread_merchants_become_unknown() {
        // Names the pixel reader gives (ASCII, as names in the game are), and the OCR's reads of
        // the title bar from before it that it cannot tell from names: made of ASCII.
        assert!(["Omar", "~Broterwerb~", "Deal_with_Chipi", "Merchant-Seller", "xwdp", "Van2Merc", "Two Words", "ThisIsSeller!", "OePhiltns", "Bjoggs-", "Shopi6i", "K-enn;firiu"].iter().all(|n| exact_name(n)));
        // No name the reader can give: too short or long, no letter, spaces at the ends or two in a
        // row, a control character, anything beyond ASCII (accents, other scripts, symbols).
        assert!(![
            "", "a", "123", "<--", " Omar", "Omar ", "Two  Spaces", "Tab\there", "abcdefghijklmnopqrstuvwx", "Vivin\u{4e2d}", "\u{110}uro", "Jürgen", "Łukasz", "★Silk", "Ёлка", "김민준", "örnar-", "MerchiÖerchi", "Monéi171iheBÅni<--",
            "Khigfiférini"
        ]
        .iter()
        .any(|n| exact_name(n)));
        // Version 4 with names the reader cannot give among the merchants.
        let path = temp_db("v4");
        let dir = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        drop(Db::open(&path).unwrap());
        assert!(!dir.join(NAMES_REPORT).exists(), "an empty database has nothing to report");
        // 2026-10-14 (UTC), hour and minute.
        let at = |h: i64, m: i64| 1_791_936_000 + h * 3600 + m * 60;
        let street = "prontera market street";
        let rows: Vec<(&str, i64, &str, i64)> = vec![
            // (merchant, price, item, seen_at)
            ("Omar", 698_999, "Mithril Ore", at(13, 3)),
            // The same store six hours on, its title misread by the OCR of then: no name, the
            // merchant goes; a misread in ASCII stays.
            ("örnar-", 698_999, "Mithril Ore", at(19, 21)),
            ("MerchiÖerchi", 50_444_444, "Elunium", at(19, 21)),
            ("OePhiltns", 800_000, "Pickaxe Boulder Dwarf Card", at(18, 19)),
            // Characters beyond ASCII, which names in the game do not have.
            ("Jürgen", 175_000, "Peco Peco Egg", at(19, 23)),
            ("★Silk", 220, "Jellopy", at(19, 19)),
            ("Ёлка", 940_000, "Dokebi Card", at(19, 28)),
            // Names the reader cannot give: the merchant goes, the price stays.
            ("Vivin\u{4e2d}", 6_500, "Royal Jelly", at(10, 33)),
            ("\u{110}uro", 12_000, "Apple", at(11, 0)),
            ("Two  Spaces", 1_000, "Red Potion", at(12, 0)),
            // Two reads of one offer in the same hour: the first loses its merchant, the second
            // would double it and stays as it was read.
            ("Kaito\u{4e2d}", 950_000, "Yoyo Card", at(19, 19)),
            ("Kaito\u{534e}", 950_000, "Yoyo Card", at(19, 20)),
        ];
        {
            let c = Connection::open(&path).unwrap();
            let mut ins = c.prepare("INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install, merchant) VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9)").unwrap();
            for (merchant, price, item, seen) in &rows {
                ins.execute(params![item, item.to_lowercase(), price, street, seen, seen.div_euclid(3600), seen + 7200, INSTALL, merchant]).unwrap();
            }
            c.execute_batch(
                "INSERT INTO items (item_key, item, count, last_seen) SELECT item_key, item, COUNT(*), MAX(seen_at) FROM obs GROUP BY item_key;
                 PRAGMA user_version = 4;",
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        let merchants = |db: &Db| -> Vec<(String, i64)> {
            db.conn.prepare("SELECT merchant, COUNT(*) FROM obs GROUP BY merchant ORDER BY merchant").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        let want: Vec<(String, i64)> = [("", 9), ("Kaito\u{534e}", 1), ("OePhiltns", 1), ("Omar", 1)].iter().map(|(m, n)| (m.to_string(), *n)).collect();
        assert_eq!(merchants(&db), want);
        assert_eq!(db.count(), rows.len() as u64, "no price goes");
        let unknown = db.offers("royal jelly", 7, "", at(20, 0), 60).unwrap().unwrap();
        assert_eq!(unknown.iter().map(|o| o.merchant.as_str()).collect::<Vec<_>>(), [""], "the tracker shows the row as Händler unbekannt");
        // 5 for the names, 6 for the stores' titles (`settle_titles`), 7 and 8 for the items' names, 9 for the sites, 10 for the client's names.
        assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 10);
        let backup = Connection::open(dir.join(NAMES_BACKUP)).unwrap();
        assert_eq!(backup.query_row("SELECT COUNT(*) FROM obs WHERE merchant IN ('Vivin\u{4e2d}', '\u{110}uro', 'Kaito\u{4e2d}')", [], |r| r.get::<_, i64>(0)).unwrap(), 3, "the copy holds the names as they were");
        let report = std::fs::read_to_string(dir.join(NAMES_REPORT)).unwrap();
        assert!(report.contains("(9 Einträge, vorher gesichert in markt-vor-haendlernamen.sqlite)"), "{report}");
        assert!(report.contains("Peco Peco Egg;Verkauf;175000;prontera market street;Jürgen;unbekannt;"), "{report}");
        assert!(report.contains("Royal Jelly;Verkauf;6500;prontera market street;Vivin\u{4e2d};unbekannt;2026-10-14 10:33:00\r\n"), "{report}");
        assert!(report.contains("Yoyo Card;Verkauf;950000;prontera market street;Kaito\u{4e2d};unbekannt;2026-10-14 19:19:00\r\n"), "{report}");
        assert!(report.contains("Yoyo Card;Verkauf;950000;prontera market street;Kaito\u{534e};bleibt (derselbe Preis steht schon ohne Händler);2026-10-14 19:20:00\r\n"), "{report}");
        assert!(!report.contains("OePhiltns") && !report.contains(";Omar;"), "{report}");
        drop(db);
        let db = Db::open(&path).unwrap();
        assert_eq!(merchants(&db), want, "opening again changes nothing: the rows without a merchant stay");
        assert_eq!(std::fs::read_to_string(dir.join(NAMES_REPORT)).unwrap(), report, "and writes no new report");
    }

    /// A price alarm: the first request names the matching stores of the last hour at once, the
    /// next one is held until a matching price is stored, then answered with it.
    #[test]
    fn a_price_alarm_is_told_when_the_price_is_stored() {
        let srv = Server::start(opts("alarm", "", Limits::default())).unwrap();
        let url = format!("http://{}", srv.addr());
        let old = vec![
            o("Elunium", 9_000, StoreKind::Vending, 600),
            o("Elunium", 4_000, StoreKind::Vending, 2 * 3600),
            o("Elunium", 4_500, StoreKind::Buying, 600),
            o("+7 Blade", 90_000, StoreKind::Vending, 600),
        ];
        assert_eq!(upload(&url, None, INSTALL, old).status, 200);
        let alarms = vec![crate::pricealarm::Alarm { item: "Elunium".into(), max_price: 9_500, on: true }, crate::pricealarm::Alarm { item: "Blade".into(), max_price: 100_000, on: true }];
        let mut ask = crate::pricealarm::Ask { install: INSTALL.into(), alarms, since: None };
        let first = crate::pricealarm::ask(&url, &ask).unwrap();
        let got: Vec<(&str, u64)> = first.hits.iter().map(|h| (h.item.as_str(), h.price)).collect();
        assert_eq!(got, [("+7 Blade", 90_000), ("Elunium", 9_000)], "newest first, not older than an hour, no buying store");
        assert!(first.hits.iter().all(|h| h.install.is_empty() && h.reader.is_empty()));
        ask.since = Some(first.next);
        let started = Instant::now();
        let (u, held) = (url.clone(), ask.clone());
        let line = std::thread::spawn(move || crate::pricealarm::ask(&u, &held).unwrap());
        std::thread::sleep(Duration::from_millis(700));
        // Too dear, and another item: the line stays held.
        assert_eq!(upload(&url, None, INSTALL, vec![o("Elunium", 9_600, StoreKind::Vending, 5), o("Oridecon", 100, StoreKind::Vending, 5)]).status, 200);
        std::thread::sleep(Duration::from_millis(700));
        assert!(!line.is_finished(), "held until a matching price");
        assert_eq!(upload(&url, None, INSTALL, vec![o("Elunium", 8_000, StoreKind::Vending, 5)]).status, 200);
        let next = line.join().unwrap();
        assert_eq!(next.hits.iter().map(|h| h.price).collect::<Vec<_>>(), [8_000]);
        assert!(!next.hits[0].merchant.is_empty() && !next.hits[0].map.is_empty(), "{:?}", next.hits[0]);
        assert!(next.next > first.next && started.elapsed() < Duration::from_secs(20));
        ask.install = "x".into();
        assert_eq!(crate::pricealarm::ask(&url, &ask).unwrap_err(), Some(400));
    }

    #[test]
    fn uploads_and_prices() {
        let srv = Server::start(opts("api", "geheim", Limits::default())).unwrap();
        let url = format!("http://{}", srv.addr());
        // No key, wrong key: refused.
        assert_eq!(upload(&url, None, INSTALL, vec![o("Elunium", 100_000, StoreKind::Vending, 60)]).status, 401);
        assert_eq!(upload(&url, Some("falsch"), INSTALL, vec![o("Elunium", 100_000, StoreKind::Vending, 60)]).status, 401);
        let batch = vec![
            o("Elunium", 100_000, StoreKind::Vending, 3600),
            o("elunium", 120_000, StoreKind::Vending, 7200),
            o("Elunium", 110_000, StoreKind::Vending, 2 * 86_400),
            o("Elunium", 90_000, StoreKind::Buying, 600),
            o("+7 Blade", 2_500_000, StoreKind::Vending, 600),
            // Refused one by one: unknown item, no price, too dear, no amount, from the future, too old.
            o("Elunlum", 100_000, StoreKind::Vending, 60),
            o("Elunium", 0, StoreKind::Vending, 60),
            o("Elunium", market::MAX_PRICE + 1, StoreKind::Vending, 60),
            Observation { amount: Some(0), ..o("Elunium", 5, StoreKind::Vending, 60) },
            o("Elunium", 100_000, StoreKind::Vending, -3600),
            o("Elunium", 100_000, StoreKind::Vending, 15 * 86_400),
            Observation { map: Some("<script>".into()), ..o("Elunium", 7, StoreKind::Vending, 60) },
        ];
        let r = upload(&url, Some("geheim"), INSTALL, batch.clone());
        assert_eq!(r.status, 200, "{}", r.body);
        let rep: UploadReply = serde_json::from_str(&r.body).unwrap();
        assert_eq!((rep.accepted, rep.duplicates, rep.rejected), (5, 0, 7));
        // What was refused and why stands beside the database, and the health counts it.
        let log = std::fs::read_to_string(std::env::temp_dir().join(format!("grindwatch_market_srv_api_{}", std::process::id())).join(REFUSED_FILE)).unwrap();
        let lines: Vec<&str> = log.lines().skip(1).collect();
        assert_eq!(lines.len(), 7, "{log}");
        assert!(lines[0].ends_with(";01234567;Preis;Elunlum;Verkauf;100000;prontera;Annex;Item unbekannt;test"), "{log}");
        for why in ["Preis außerhalb", "Menge außerhalb", "Zeit in der Zukunft", "zu alt", "keine Map des Spiels"] {
            assert!(log.contains(why), "{why}: {log}");
        }
        let health: serde_json::Value = serde_json::from_str(&get(&url, "/api/v1/health").body).unwrap();
        assert_eq!((health["since_start"]["accepted"].as_u64(), health["since_start"]["rejected"].as_u64()), (Some(5), Some(7)));
        // The same store rows again (another player, the same hour): kept once.
        let rep: UploadReply = serde_json::from_str(&upload(&url, Some("geheim"), "another-install-0001", batch[..5].to_vec()).body).unwrap();
        assert_eq!((rep.accepted, rep.duplicates), (0, 5));
        assert_eq!(srv.stored(), 5);

        let p: PriceInfo = serde_json::from_str(&get(&url, "/api/v1/prices?item=ELUNIUM").body).unwrap();
        assert_eq!(p.item, "Elunium");
        let day = p.vending.day.clone().unwrap();
        assert_eq!((day.median, day.min, day.max, day.count), (110_000, 100_000, 120_000, 2));
        let week = p.vending.week.clone().unwrap();
        assert_eq!((week.median, week.count), (110_000, 3));
        assert_eq!(p.buying.day.as_ref().unwrap().median, 90_000);
        assert!(p.vending.last_seen.unwrap() > p.buying.last_seen.unwrap() - 7200);
        assert_eq!(p.value(), Some(110_000));
        let blade: PriceInfo = serde_json::from_str(&get(&url, "/api/v1/prices?item=%2B7%20Blade").body).unwrap();
        assert_eq!(blade.vending.week.unwrap().median, 2_500_000);
        assert!(blade.buying.week.is_none());
        assert_eq!(get(&url, "/api/v1/prices?item=Jellopy").status, 404);
        assert_eq!(get(&url, "/api/v1/prices").status, 400);

        let b: serde_json::Value = serde_json::from_str(&get(&url, "/api/v1/prices/batch?item=Elunium&item=Jellopy&item=%2B7+Blade").body).unwrap();
        assert_eq!(b["prices"].as_array().unwrap().len(), 2);

        let h: market::History = serde_json::from_str(&get(&url, "/api/v1/history?item=elunium&days=7").body).unwrap();
        assert!(!h.days.is_empty() && h.days.len() <= 3, "{:?}", h);
        let last = h.days.last().unwrap();
        assert!(last.vending.is_some() || last.buying.is_some());
        let total: u32 = h.days.iter().map(|d| d.vending.as_ref().map_or(0, |v| v.count) + d.buying.as_ref().map_or(0, |v| v.count)).sum();
        assert_eq!(total, 4);
        // One day back: only today's prices.
        let today: market::History = serde_json::from_str(&get(&url, "/api/v1/history?item=Elunium&days=1").body).unwrap();
        assert!(today.days.len() <= 1);

        let items: serde_json::Value = serde_json::from_str(&get(&url, "/api/v1/items?q=elu").body).unwrap();
        assert_eq!(items["items"][0]["item"], "Elunium");
        assert_eq!(items["items"][0]["count"], 4);
        // The price of each kind's last sighting as read; in the list the newest of both (a
        // buying store 10 minutes ago) beside the lowest sold of the 7 days.
        assert_eq!((p.vending.last_price, p.buying.last_price), (Some(100_000), Some(90_000)));
        let elu = &items["items"][0];
        assert_eq!((elu["price"].as_u64(), elu["last_price"].as_u64(), elu["last_buying"].as_bool()), (Some(100_000), Some(90_000), Some(true)), "{elu}");
        let sold: serde_json::Value = serde_json::from_str(&get(&url, "/api/v1/items?q=elu&kind=vending").body).unwrap();
        let elu = &sold["items"][0];
        assert_eq!((elu["price"].as_u64(), elu["last_price"].as_u64(), elu["last_buying"].as_bool()), (Some(100_000), Some(100_000), None), "{elu}");
        let all: serde_json::Value = serde_json::from_str(&get(&url, "/api/v1/items?q=").body).unwrap();
        assert_eq!(all["items"].as_array().unwrap().len(), 2);
        let none: serde_json::Value = serde_json::from_str(&get(&url, "/api/v1/items?q=%25").body).unwrap();
        assert_eq!(none["items"].as_array().unwrap().len(), 0, "a % is no wildcard");

        assert_eq!(get(&url, "/api/v1/health").status, 200);
        assert_eq!(get(&url, "/nope").status, 404);
        assert_eq!(get(&url, "/api/v1/observations").status, 405);
        srv.stop();
    }

    /// The list without a search and a search give every item the market has, and every piece
    /// alike of a piece of gear; until 16.10.2026 both stopped at 20 (20 of 146 items listed).
    #[test]
    fn lists_hold_every_item() {
        let srv = Server::start(opts("everyitem", "", Limits::default())).unwrap();
        let url = format!("http://{}", srv.addr());
        let cards = [
            "Alligator Card", "Andre Card", "Archer Skeleton Card", "Baby Shark Card", "Baphomet Jr. Card", "Bigfoot Card", "Bongun Card", "Boulder Dwarf Captain Card",
            "Boulder Dwarf Siege Trooper Card", "Boulder Dwarf Squad Leader Card", "Cannon Boulder Dwarf Card", "Caramel Card", "Coco Card", "Creamy Card", "Dokebi Card",
            "Drainliar Card", "Driller Card", "Dryad Card", "Earth Petite Card", "Fabre Card", "Familiar Card", "Goblin Card", "Greatest General Card", "Horong Card",
            "Hunter Fly Card", "Hydra Card", "Isis Card", "Lunatic Card", "Mandragora Card", "Marc Card",
        ];
        let mut obs: Vec<Observation> = cards.iter().enumerate().map(|(i, c)| o(c, 10_000 + i as u64, StoreKind::Vending, 600 + i as i64)).collect();
        // One piece of gear seen 25 times, each with options of its own.
        obs.extend((1..=25).map(|n| Observation { affixes: vec![format!("ATK +{n}")], ..o("Hill Patrol Boots", 100_000 + n, StoreKind::Vending, 60 + n as i64) }));
        let r = upload(&url, None, INSTALL, obs);
        let rep: UploadReply = serde_json::from_str(&r.body).unwrap();
        assert_eq!((rep.accepted, rep.rejected), (55, 0), "{}", r.body);
        let entries = |path: &str| -> Vec<serde_json::Value> { serde_json::from_str::<serde_json::Value>(&get(&url, path).body).unwrap()["items"].as_array().unwrap().clone() };
        let all = entries("/api/v1/items?q=");
        assert_eq!(all.len(), 31);
        assert_eq!(all[0]["item"], "Hill Patrol Boots", "the one seen last first");
        assert_eq!(entries("/api/v1/items?q=card").len(), 30);
        // The boots split into their 25 pieces alike, the cards as they are.
        let split = entries("/api/v1/items?q=&variants=1");
        assert_eq!(split.len(), 55);
        assert_eq!(split.iter().filter(|h| h["item"] == "Hill Patrol Boots").count(), 25);
        // Each piece alike with the price it was seen at, not the item's lowest.
        let atk7 = split.iter().find(|h| h["affixes"][0] == "ATK +7").unwrap();
        assert_eq!((atk7["last_price"].as_u64(), atk7["price"].as_u64()), (Some(100_007), Some(100_007)), "{atk7}");
        assert_eq!(entries("/api/v1/items?q=&variants=1&kind=vending").len(), 55);
        srv.stop();
    }

    /// The last sighting of a kind: the newest row; of pieces read in the same second the lowest
    /// sold or the highest bought.
    #[test]
    fn the_last_sighting_and_its_price() {
        let rows = [(50, 900), (80, 1_500), (80, 1_200), (60, 100)];
        assert_eq!(last_sighting(&rows, StoreKind::Vending), Some((80, 1_200)));
        assert_eq!(last_sighting(&rows, StoreKind::Buying), Some((80, 1_500)));
        assert_eq!(last_sighting(&[], StoreKind::Vending), None);
    }

    /// Who sent a price (the character whose window read it, the tracker) is told to the
    /// server's own market page only, which asks with `owner_key`: everyone else, the tunnel's
    /// questions from this PC's address too, gets the offers without it.
    #[test]
    fn senders_are_told_to_the_operator_only() {
        let srv = Server::start(opts("senders", "", Limits::default())).unwrap();
        let url = format!("http://{}", srv.addr());
        let at = |o: Observation, reader: Option<&str>| Observation { reader: reader.map(String::from), ..o };
        let r = upload(
            &url,
            None,
            "d1aa89c6b2f902374ca2987ef5b2e443",
            vec![at(o("Elunium", 100_000, StoreKind::Vending, 60), Some("Jaypee")), Observation { merchant: Some("Seller_2".into()), ..o("Elunium", 110_000, StoreKind::Vending, 120) }],
        );
        assert_eq!(serde_json::from_str::<UploadReply>(&r.body).unwrap().accepted, 2, "{}", r.body);
        // The same row again from the same tracker, now with its character read: the row names it.
        upload(&url, None, "d1aa89c6b2f902374ca2987ef5b2e443", vec![at(Observation { merchant: Some("Seller_2".into()), ..o("Elunium", 110_000, StoreKind::Vending, 120) }, Some("Jaypee"))]);
        let offers = |headers: &[(&str, &str)]| -> Vec<market::Offer> {
            let body = market_net::get(&format!("{url}/api/v1/offers?item=Elunium"), headers, Duration::from_secs(5)).unwrap().body;
            serde_json::from_value(serde_json::from_str::<serde_json::Value>(&body).unwrap()["offers"].clone()).unwrap()
        };
        let mine = offers(&[(OWNER_HEADER, owner_key())]);
        assert_eq!(mine.iter().map(|o| (o.price, o.reader.as_str(), o.install.as_str())).collect::<Vec<_>>(), [(100_000, "Jaypee", "d1aa89c6"), (110_000, "Jaypee", "d1aa89c6")]);
        for others in [offers(&[]), offers(&[(OWNER_HEADER, "falsch")])] {
            assert_eq!(others.len(), 2);
            assert!(others.iter().all(|o| o.reader.is_empty() && o.install.is_empty()), "{others:?}");
        }
        let raw = get(&url, "/api/v1/offers?item=Elunium").body;
        assert!(!raw.contains("Jaypee") && !raw.contains("d1aa89c6"), "{raw}");
        // The search by options names them alike.
        upload(&url, None, INSTALL, vec![Observation { affixes: vec!["MATK +23".into()], ..at(o("Arc Wand", 2_000_000, StoreKind::Vending, 30), Some("ThisIsAFK!")) }]);
        let pieces = |headers: &[(&str, &str)]| market_net::get(&format!("{url}/api/v1/affixes?q=matk"), headers, Duration::from_secs(5)).unwrap().body;
        assert!(pieces(&[(OWNER_HEADER, owner_key())]).contains("\"reader\":\"ThisIsAFK!\""));
        assert!(!pieces(&[]).contains("ThisIsAFK!"));
        srv.stop();
    }

    #[test]
    fn bad_requests() {
        let lim = Limits { max_batch: 3, max_body: 4096, ..Limits::default() };
        let srv = Server::start(opts("bad", "", lim)).unwrap();
        let url = format!("http://{}", srv.addr());
        let post = |body: &[u8]| market_net::post_json(&format!("{}/api/v1/observations", url), &[], body, Duration::from_secs(5)).unwrap();
        assert_eq!(post(b"{ kaputt").status, 400);
        assert_eq!(post(br#"{"install": "x", "observations": []}"#).status, 400, "install id too short");
        let four = vec![o("Elunium", 1, StoreKind::Vending, 1); 4];
        assert_eq!(upload(&url, None, INSTALL, four).status, 413);
        let big = vec![b' '; 5000];
        assert_eq!(post(&big).status, 413);
        // Without a key set on the server, uploads need none.
        assert_eq!(upload(&url, None, INSTALL, vec![o("Elunium", 1000, StoreKind::Vending, 1)]).status, 200);
        // Raw garbage on the socket gets an answer, not a hang.
        let mut s = TcpStream::connect(srv.addr()).unwrap();
        s.write_all(b"HELLO\r\n\r\n").unwrap();
        let mut answer = String::new();
        s.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 400"), "{}", answer);
        srv.stop();
    }

    /// A market page asks for its list again and again. A tracker that names the list it has
    /// (`stand`) gets the difference: on a quiet market a few bytes, after new prices the changed
    /// entries and the rest as ranges of its own list. Built from it, the list is the very one a
    /// whole answer brings. A mark the server does not know (after a restart) and a tracker
    /// before 1.3.233 (none) get the whole list as before.
    #[test]
    fn a_list_asked_again_comes_as_the_difference() {
        let srv = Server::start(opts("listendiff", "", Limits::default())).unwrap();
        let url = format!("http://{}", srv.addr());
        let cards = [
            "Alligator Card", "Andre Card", "Archer Skeleton Card", "Baby Shark Card", "Baphomet Jr. Card", "Bigfoot Card", "Bongun Card", "Boulder Dwarf Captain Card",
            "Boulder Dwarf Siege Trooper Card", "Boulder Dwarf Squad Leader Card", "Cannon Boulder Dwarf Card", "Caramel Card", "Coco Card", "Creamy Card", "Dokebi Card",
            "Drainliar Card", "Driller Card", "Dryad Card", "Earth Petite Card", "Fabre Card", "Familiar Card", "Goblin Card", "Greatest General Card", "Horong Card",
            "Hunter Fly Card", "Hydra Card", "Isis Card", "Lunatic Card", "Mandragora Card", "Marc Card",
        ];
        let mut obs: Vec<Observation> = cards.iter().enumerate().map(|(i, c)| o(c, 10_000 + i as u64, StoreKind::Vending, 600 + i as i64)).collect();
        obs.extend((1..=30).map(|n| Observation { affixes: vec![format!("ATK +{n}")], ..o("Hill Patrol Boots", 100_000 + n, StoreKind::Vending, 60 + n as i64) }));
        let r = upload(&url, None, INSTALL, obs);
        assert_eq!(serde_json::from_str::<UploadReply>(&r.body).unwrap().accepted, 60, "{}", r.body);
        let path = "/api/v1/items?q=&variants=1";
        let whole = get(&url, path).body;
        let v: serde_json::Value = serde_json::from_str(&whole).unwrap();
        assert_eq!(v["items"].as_array().unwrap().len(), 60);
        let mark = v["stand"].as_str().unwrap().to_string();
        let (old, _) = market::list_rows(&whole, None).unwrap();

        // Nothing new: the whole list as one range of the old one.
        let again = get(&url, &format!("{path}&stand={mark}")).body;
        assert_eq!(again, format!("{{\"aus\":[[0,59]],\"stand\":\"{mark}\"}}"));
        assert_eq!(market::list_rows(&again, Some(&old)).unwrap().0, old);

        // A new price: that entry anew, the rest as ranges of the old list.
        assert_eq!(upload(&url, None, INSTALL, vec![o("Coco Card", 900, StoreKind::Vending, 1)]).status, 200);
        let diff = get(&url, &format!("{path}&stand={mark}")).body;
        assert!(diff.starts_with("{\"aus\":[") && diff.contains("Coco Card") && diff.len() < whole.len() / 5, "{diff}");
        let (rows, mark2) = market::list_rows(&diff, Some(&old)).unwrap();
        let fresh = get(&url, path).body;
        assert_eq!(market::list_rows(&fresh, None).unwrap(), (rows.clone(), mark2.clone()), "built from the difference = asked whole");
        assert_ne!(mark2.as_deref(), Some(mark.as_str()));
        // Built on another list than the one named, the mark does not fit.
        let mut other = old.clone();
        other.swap(0, 1);
        assert_eq!(market::list_rows(&diff, Some(&other)), None);

        // Unknown marks and trackers without one: whole.
        assert!(get(&url, &format!("{path}&stand=0123456789abcdef")).body.starts_with("{\"items\":["));
        let plain: serde_json::Value = serde_json::from_str(&get(&url, path).body).unwrap();
        assert_eq!(plain["items"].as_array().unwrap().len(), 60);

        // The tracker's own way: the first time whole, then as the difference, the same items.
        let query = format!("{url}{path}");
        let first = market::fetch_list(&query).unwrap();
        assert_eq!(upload(&url, None, INSTALL, vec![Observation { affixes: vec!["ATK +3".into()], ..o("Hill Patrol Boots", 800, StoreKind::Vending, 1) }]).status, 200);
        let second = market::fetch_list(&query).unwrap();
        assert_eq!(second, market::list_rows(&get(&url, path).body, None).unwrap().0.iter().map(|r| serde_json::from_str::<ItemHit>(r).unwrap()).collect::<Vec<_>>());
        assert_eq!(first.len(), 60);
        assert!(second.iter().any(|h| h.affixes == ["ATK +3"] && h.last_price == Some(800)), "{second:?}");
        srv.stop();
    }

    /// Every request is counted with its bytes in `zugriffe/verkehr-…csv` (`crate::traffic`): by
    /// kind, from outside (Tailscale names the player's address) apart from this PC, the answer's
    /// bytes as sent; the counted ten minutes are written at the latest when the server stops.
    #[test]
    fn requests_are_counted_by_kind_and_origin() {
        let o = opts("verkehr", "", Limits::default());
        let dir = o.db.parent().unwrap().to_path_buf();
        let srv = Server::start(o).unwrap();
        let ask = |extra: &str| {
            let mut s = TcpStream::connect(srv.addr()).unwrap();
            let head = format!("GET /api/v1/health HTTP/1.1\r\nHost: x\r\n{extra}\r\n");
            s.write_all(head.as_bytes()).unwrap();
            let mut answer = Vec::new();
            s.read_to_end(&mut answer).unwrap();
            (head.len(), answer.len())
        };
        let (here_in, here_out) = ask("");
        let (out_in, out_out) = ask("X-Forwarded-For: 203.0.113.7\r\n");
        let mut s = TcpStream::connect(srv.addr()).unwrap();
        s.write_all(b"GET /wp-login.php HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let _ = s.read_to_end(&mut Vec::new());
        srv.stop();
        let file = std::fs::read_dir(dir.join("zugriffe")).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains("verkehr-")).expect("the file");
        let text = std::fs::read_to_string(file).unwrap();
        let sums = crate::traffic::summary(&text, "");
        let sum = |origin: &str| sums[&("GET /api/v1/health".to_string(), origin.to_string())];
        assert_eq!(sum("lokal"), crate::traffic::Sum { requests: 1, bytes_in: here_in as u64, bytes_out: here_out as u64 }, "{text}");
        assert_eq!(sum("Funnel"), crate::traffic::Sum { requests: 1, bytes_in: out_in as u64, bytes_out: out_out as u64 }, "{text}");
        assert_eq!(sums[&("andere".to_string(), "lokal".to_string())].requests, 1, "no made-up path in the file: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rate_limits() {
        let lim = Limits { uploads_per_min: 2, requests_per_min: 6, obs_per_hour_install: 5, ..Limits::default() };
        let srv = Server::start(opts("rate", "", lim)).unwrap();
        let url = format!("http://{}", srv.addr());
        let one = |p: u64| vec![o("Elunium", p, StoreKind::Vending, 1)];
        assert_eq!(upload(&url, None, INSTALL, one(1000)).status, 200);
        assert_eq!(upload(&url, None, INSTALL, one(1001)).status, 200);
        let r = upload(&url, None, INSTALL, one(1002));
        assert_eq!(r.status, 429, "third upload within the minute");
        assert!(r.retry_after.is_some_and(|s| (1..=60).contains(&s)), "{:?}", r.retry_after);
        // Another installation has uploads of its own, but not more prices than allowed.
        let six: Vec<Observation> = (0..6).map(|i| o("Elunium", 2000 + i, StoreKind::Vending, 1)).collect();
        assert_eq!(upload(&url, None, "second-install-01", six).status, 429);
        // Requests per address: the 7th in the minute is refused; another address (as named by
        // a tunnel on this PC) is not.
        let mut codes = Vec::new();
        for _ in 0..4 {
            codes.push(get(&url, "/api/v1/health").status);
        }
        assert_eq!(codes.last(), Some(&429), "{:?}", codes);
        let other = market_net::get(&format!("{}/api/v1/health", url), &[("CF-Connecting-IP", "203.0.113.7")], Duration::from_secs(5)).unwrap();
        assert_eq!(other.status, 200);
        srv.stop();
    }

    #[test]
    fn header_from_tunnel_counts_only_from_loopback() {
        let req = Request { method: "GET".into(), path: "/".into(), query: vec![], headers: vec![("cf-connecting-ip".into(), "203.0.113.7".into())], body: vec![], size: 0 };
        assert_eq!(client_ip("127.0.0.1".parse().unwrap(), &req), "203.0.113.7".parse::<IpAddr>().unwrap());
        assert_eq!(client_ip("198.51.100.2".parse().unwrap(), &req), "198.51.100.2".parse::<IpAddr>().unwrap());
        assert_eq!(url_decode("%2B7+Blade%"), "+7 Blade%");
        assert_eq!(url_decode("Stra%C3%9Fe"), "Straße");
    }

    #[test]
    fn data_stays_after_a_restart_and_backs_up() {
        let o1 = opts("restart", "", Limits::default());
        let db_path = o1.db.clone();
        let srv = Server::start(o1.clone()).unwrap();
        let url = format!("http://{}", srv.addr());
        assert_eq!(upload(&url, None, INSTALL, vec![o("Oridecon", 80_000, StoreKind::Buying, 10)]).status, 200);
        srv.stop();
        let srv = Server::start(o1).unwrap();
        assert_eq!(srv.stored(), 1);
        let copy = db_path.with_file_name("kopie.sqlite");
        srv.shared.db.lock().unwrap().backup(&copy).unwrap();
        assert_eq!(Db::open(&copy).unwrap().count(), 1);
        srv.stop();
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }

    /// The version in `release/` next to the database goes out as the update and the download:
    /// the tracker's updater finds it, downloads it and checks it, like a GitHub release.
    #[test]
    fn serves_the_version_players_update_to() {
        use crate::update;
        let o = opts("release", "", Limits::default());
        let rel = o.db.parent().unwrap().join("release");
        let srv = Server::start(o).unwrap();
        let url = format!("http://{}", srv.addr());
        assert_eq!(get(&url, "/api/v1/update").status, 404, "nothing on offer yet");
        assert!(page_in(&url, "/download", "de-DE,de;q=0.9").contains("keine Version"));
        std::fs::create_dir_all(&rel).unwrap();
        let exe = b"MZ Grindwatch 9.9.9".to_vec();
        let mut h = update::sha256::Sha256::new();
        h.update(&exe);
        let sha = update::sha256::hex(&h.finish());
        std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
        std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", sha)).unwrap();
        std::fs::write(rel.join("version.txt"), "9.9.9\n").unwrap();
        std::fs::write(rel.join("notizen.md"), "## Neu in 9.9.9\n\n- Markt als Tabelle\n").unwrap();
        let api = format!("{}/api/v1/update", url);
        let found = update::Checker::new(&api, update::Version::parse("1.3.2").unwrap()).check().unwrap();
        let update::Found::Newer(r) = found else { panic!("{:?}", found) };
        assert_eq!((r.version.to_string().as_str(), r.exe.as_ref().unwrap().size), ("9.9.9", exe.len() as u64));
        let dir = std::env::temp_dir().join(format!("grindwatch_release_dl_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let got = update::download(&r, &dir.join("Grindwatch.exe"), &api, &mut |_, _| {}).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), exe);
        let page = page_in(&url, "/download", "de-DE,de;q=0.9");
        assert!(page.contains("Version 9.9.9") && page.contains(&sha) && page.contains("Markt als Tabelle"), "{}", page);
        assert!(get(&url, "/download/Grindwatch.exe.sha256").body.starts_with(&sha));

        // No source code since 2026-11-20: a zip left in the release folder (1.3.213 to 1.3.298
        // put one there) is neither linked nor served.
        assert!(!page.contains("Quellcode") && !page.contains("source.zip"), "{}", page);
        std::fs::write(rel.join("grindwatch-9.9.9-source.zip"), "PK 9.9.9").unwrap();
        let page = page_in(&url, "/download", "de-DE,de;q=0.9");
        assert!(!page.contains("Quellcode") && !page.contains("source.zip"), "{}", page);
        assert_eq!(get(&url, "/download/grindwatch-9.9.9-source.zip").status, 404);
        assert_eq!(get(&url, "/download/..%2Fversion.txt-source.zip").status, 404);

        // A tracker up to 1.3.27 installs the release its last check found. It gets no size, so
        // a release landing between its check and the click still installs (checked against the
        // fresh checksum) instead of failing as "incomplete" until its next check.
        let ask_as = |ua: &str| -> String {
            let mut s = TcpStream::connect(srv.addr()).unwrap();
            s.write_all(format!("GET /api/v1/update HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nConnection: close\r\n\r\n", srv.addr(), ua).as_bytes()).unwrap();
            let mut answer = String::new();
            s.read_to_string(&mut answer).unwrap();
            answer.split_once("\r\n\r\n").unwrap().1.to_string()
        };
        let old = update::parse_release(&ask_as("Grindwatch/1.3.13")).unwrap();
        assert_eq!(old.exe.as_ref().unwrap().size, 0);
        assert_eq!(update::parse_release(&ask_as("Grindwatch/1.3.27")).unwrap().exe.unwrap().size, 0);
        assert_eq!(update::parse_release(&ask_as("Grindwatch/1.3.28")).unwrap().exe.unwrap().size, exe.len() as u64);
        assert_eq!(update::parse_release(&ask_as("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")).unwrap().exe.unwrap().size, exe.len() as u64);
        let newer = b"MZ Grindwatch 9.9.10 mit mehr Bytes als vorher".to_vec();
        let mut h = update::sha256::Sha256::new();
        h.update(&newer);
        std::fs::write(rel.join(update::EXE_ASSET), &newer).unwrap();
        std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::hex(&h.finish()))).unwrap();
        std::fs::write(rel.join("version.txt"), "9.9.10\n").unwrap();
        // With the size the stale release named it would fail, without it the newer file goes in.
        assert_eq!(update::download(&r, &dir.join("Grindwatch.exe"), &api, &mut |_, _| {}), Err(update::UpdError::Incomplete));
        let got = update::download(&old, &dir.join("Grindwatch.exe"), &api, &mut |_, _| {}).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), newer);
        // A damaged file is still refused.
        std::fs::write(rel.join(update::EXE_ASSET), b"MZ Grindwatch 9.9.10 mit mehr Bytes als vorhe!").unwrap();
        assert_eq!(update::download(&old, &dir.join("Grindwatch.exe"), &api, &mut |_, _| {}), Err(update::UpdError::Mismatch));

        // An older version on offer is no update.
        std::fs::write(rel.join("version.txt"), "1.0.0").unwrap();
        assert_eq!(update::Checker::new(&api, update::Version::parse("1.3.2").unwrap()).check().unwrap(), update::Found::Current);
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Big answers go packed with gzip to a client that takes it (`Accept-Encoding`) and to no
    /// other: the download page, and the program itself, which the tracker's own download
    /// (WinHTTP) asks for packed, unpacks and checks against its checksum as always; it crosses
    /// the line in a fraction of its size, as the access log counts it. Small answers and a client
    /// that refuses gzip (`q=0`) get them as they are.
    #[test]
    fn big_answers_go_packed_to_who_unpacks_them() {
        use crate::update;
        let o = opts("packed", "", Limits::default());
        let dir = o.db.parent().unwrap().to_path_buf();
        let rel = dir.join("release");
        std::fs::create_dir_all(&rel).unwrap();
        let mut exe = b"MZ".to_vec();
        for i in 0..20_000u32 {
            exe.extend_from_slice(format!("Grindwatch {i} liest Shops, Maps und EXP. ").as_bytes());
        }
        let mut h = update::sha256::Sha256::new();
        h.update(&exe);
        std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
        std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::hex(&h.finish()))).unwrap();
        std::fs::write(rel.join("version.txt"), "9.9.9\n").unwrap();
        std::fs::write(rel.join("notizen.md"), "## Neu in 9.9.9\n\n- Antworten gepackt\n").unwrap();
        let srv = Server::start(o).unwrap();
        let url = format!("http://{}", srv.addr());
        let raw = |path: &str, accept: Option<&str>| -> (String, Vec<u8>) {
            let mut s = TcpStream::connect(srv.addr()).unwrap();
            let ae = accept.map(|a| format!("Accept-Encoding: {a}\r\n")).unwrap_or_default();
            s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {}\r\n{ae}Connection: close\r\n\r\n", srv.addr()).as_bytes()).unwrap();
            let mut answer = Vec::new();
            s.read_to_end(&mut answer).unwrap();
            let at = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            (String::from_utf8_lossy(&answer[..at]).to_lowercase(), answer[at + 4..].to_vec())
        };
        let unpack = |b: &[u8]| {
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(b).read_to_end(&mut out).unwrap();
            out
        };
        let (head, page) = raw("/download", None);
        assert!(!head.contains("content-encoding") && page.len() >= PACK_MIN, "{head}");
        let (head, packed) = raw("/download", Some("gzip, deflate, br"));
        assert!(head.contains("content-encoding: gzip\r\n") && packed.len() < page.len(), "{head}");
        assert_eq!(unpack(&packed), page);
        assert!(!raw("/download", Some("gzip;q=0")).0.contains("content-encoding"), "gzip refused");
        assert!(!raw("/download/Grindwatch.exe.sha256", Some("gzip")).0.contains("content-encoding"), "small: as it is");
        assert_eq!(market_net::get(&format!("{url}/download"), &[], Duration::from_secs(5)).unwrap().body.as_bytes(), &page[..], "the tracker unpacks");
        let (head, packed) = raw("/download/Grindwatch.exe", Some("gzip"));
        assert!(head.contains("content-encoding: gzip\r\n") && head.contains("content-disposition: attachment"), "{head}");
        assert_eq!(unpack(&packed), exe, "a browser saves the program as it is");

        let api = format!("{url}/api/v1/update");
        let found = update::Checker::new(&api, update::Version::parse("1.3.2").unwrap()).check().unwrap();
        let update::Found::Newer(r) = found else { panic!("{:?}", found) };
        let got_dir = std::env::temp_dir().join(format!("grindwatch_packed_dl_{}", std::process::id()));
        std::fs::create_dir_all(&got_dir).unwrap();
        let got = update::download(&r, &got_dir.join("Grindwatch.exe"), &api, &mut |_, _| {}).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), exe);
        // The tracker's own download goes packed through WinHTTP; the Linux transport (`ureq`, the
        // tests on the build VM) asks for nothing packed, so this holds on Windows only.
        #[cfg(windows)]
        {
            let log = dir.join("zugriffe").join(format!("{}.csv", chrono::Local::now().format("%Y-%m")));
            let t = Instant::now();
            let sent = loop {
                let text = std::fs::read_to_string(&log).unwrap_or_default();
                let lines: Vec<&str> = text.lines().filter(|l| l.contains("/download/Grindwatch.exe;")).collect();
                if lines.len() >= 2 || t.elapsed() > Duration::from_secs(5) {
                    break lines.last().map(|l| l.split(';').nth(5).unwrap().parse::<usize>().unwrap());
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            assert!(sent.is_some_and(|b| b * 4 < exe.len()), "the tracker's download crossed the line packed: {sent:?} of {} bytes", exe.len());
        }
        srv.stop();
        let _ = std::fs::remove_dir_all(&got_dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The download page speaks the language the browser asks for (`Accept-Language`, by
    /// weight) when it is one of the tracker's four, English for every other and without the
    /// header; a language its links name (`?lang=`) comes first. The release notes stay as
    /// written.
    #[test]
    fn download_page_speaks_the_browsers_language() {
        use crate::update;
        let o = opts("release-sprache", "", Limits::default());
        let rel = o.db.parent().unwrap().join("release");
        let srv = Server::start(o).unwrap();
        let url = format!("http://{}", srv.addr());
        assert!(page_in(&url, "/download", "en-US,en;q=0.9").contains("No version is on offer right now."));
        assert!(page_in(&url, "/download", "de-DE,de;q=0.9").contains("Gerade ist keine Version bereitgestellt."));
        std::fs::create_dir_all(&rel).unwrap();
        let exe = vec![b'M'; 1_572_864];
        std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
        std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::digest_hex(&exe))).unwrap();
        std::fs::write(rel.join("version.txt"), "9.9.9\n").unwrap();
        std::fs::write(rel.join("notizen.md"), "## Neu in 9.9.9\n\n- Markt als Tabelle · Market as a table\n").unwrap();

        let en = page_in(&url, "/download", "en-US,en;q=0.9");
        for t in [
            "<html lang=en>",
            "Farm tracker for Ragnarok Zero Global. Reads only screen pixels",
            "Version 9.9.9",
            ">Download Grindwatch.exe</a>",
            "1.5 MB · Windows 10 and 11 · A double-click",
            "<h2>What's new</h2>",
            "• Markt als Tabelle · Market as a table",
            "<b>English</b>",
            "<a href=\"?lang=de\">Deutsch</a>",
        ] {
            assert!(en.contains(t), "{t}\n{en}");
        }
        for t in ["herunterladen", "Quellcode", "<h2>Neu</h2>", "Bildschirmpixel", "Doppelklick"] {
            assert!(!en.contains(t), "{t}\n{en}");
        }
        let de = page_in(&url, "/download", "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7");
        for t in [
            "<html lang=de>",
            "Farm-Monitor für Ragnarok Zero Global. Liest nur Bildschirmpixel",
            "Version 9.9.9",
            ">Grindwatch.exe herunterladen</a>",
            "1,5 MB · Windows 10 und 11 · Doppelklick",
            "<h2>Neu</h2>",
            "• Markt als Tabelle · Market as a table",
            "<b>Deutsch</b>",
            "<a href=\"?lang=en\">English</a>",
        ] {
            assert!(de.contains(t), "{t}\n{de}");
        }
        for t in ["Download Grindwatch.exe", "Source code", "What's new", "screen pixels"] {
            assert!(!de.contains(t), "{t}\n{de}");
        }
        let fr = page_in(&url, "/download", "fr-CH, fr;q=0.9, en;q=0.8, de;q=0.7, *;q=0.5");
        assert!(fr.contains(">Télécharger Grindwatch.exe</a>") && fr.contains("1,5 Mo · Windows 10 et 11") && fr.contains("<h2>Nouveautés</h2>"), "{fr}");
        let es = page_in(&url, "/download", "es-MX");
        assert!(es.contains("Versión 9.9.9") && es.contains(">Descargar Grindwatch.exe</a>") && es.contains("<h2>Novedades</h2>"), "{es}");

        // Which language a browser gets.
        let lang_of = |page: &str| page.split("<html lang=").nth(1).and_then(|r| r.split('>').next()).unwrap_or("").to_string();
        assert_eq!(lang_of(&get(&url, "/download").body), "en", "no header");
        for (accept, want) in [
            ("", "en"),
            ("pt-BR,pt;q=0.9", "en"),
            ("zh-CN,zh;q=0.9,ko;q=0.8", "en"),
            ("pt-BR,pt;q=0.9,es;q=0.8,en;q=0.7", "es"),
            ("en;q=0.5,de;q=0.8", "de"),
            ("de;q=0,en", "en"),
            ("de;q=0.0, fr;q=0.1", "fr"),
            ("FR-fr", "fr"),
            ("*", "en"),
            ("de;q=kaputt, es", "es"),
        ] {
            assert_eq!(lang_of(&page_in(&url, "/download", accept)), want, "{accept:?}");
        }
        assert_eq!(lang_of(&page_in(&url, "/download?lang=fr", "de-DE,de;q=0.9")), "fr");
        assert_eq!(lang_of(&page_in(&url, "/download/?lang=es", "en-US")), "es");
        assert_eq!(lang_of(&page_in(&url, "/download?lang=xx", "de-DE")), "de");
        srv.stop();
    }

    /// The release notes reach the tracker with every umlaut, through the server and the
    /// updater's own download (WinHTTP on Windows), into the text the update panel shows: written
    /// right, as release 1.3.54 offered them (UTF-8 read in code page 850: "H├ñnger"), and as
    /// PowerShell 5.1 writes files with `>` (UTF-16) and `Set-Content` (ANSI). A byte order mark
    /// before the version keeps the release on offer.
    #[test]
    fn release_notes_keep_their_umlauts() {
        use crate::update;
        let o = opts("release-umlaute", "", Limits::default());
        let rel = o.db.parent().unwrap().join("release");
        let srv = Server::start(o).unwrap();
        let url = format!("http://{}", srv.addr());
        let api = format!("{}/api/v1/update", url);
        std::fs::create_dir_all(&rel).unwrap();
        let exe = b"MZ Grindwatch 9.9.9".to_vec();
        let mut h = update::sha256::Sha256::new();
        h.update(&exe);
        std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
        std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::hex(&h.finish()))).unwrap();
        std::fs::write(rel.join("version.txt"), "\u{feff}9.9.9\r\n").unwrap();
        let notes = "## Neu in 9.9.9\n\n- Hänger: „Client hängt“ nur noch, wenn Windows „Keine Rückmeldung“ führt – Größe … 5 € · ÄÖÜß éàç\n- Ökonomie: Übersicht\n";
        let shown = "Neu in 9.9.9\n\n• Hänger: „Client hängt“ nur noch, wenn Windows „Keine Rückmeldung“ führt – Größe … 5 € · ÄÖÜß éàç\n• Ökonomie: Übersicht";
        let cp850 = crate::textfile::as_console_850(notes);
        assert!(cp850.contains("H\u{251c}\u{f1}nger"), "{cp850}");
        let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain(notes.replace('\n', "\r\n").encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        for (how, bytes) in [("UTF-8", notes.as_bytes().to_vec()), ("Codepage 850", cp850.into_bytes()), ("UTF-16", utf16), ("ANSI", crate::textfile::as_ansi(notes))] {
            std::fs::write(rel.join("notizen.md"), &bytes).unwrap();
            let found = update::Checker::new(&api, update::Version::parse("1.3.54").unwrap()).check().unwrap();
            let update::Found::Newer(r) = found else { panic!("{how}: {:?}", found) };
            assert_eq!(r.version.to_string(), "9.9.9", "{how}");
            assert_eq!(update::notes_plain(&r.body), shown, "{how}");
            let page = get(&url, "/download").body;
            assert!(page.contains("<meta charset=utf-8>") && page.contains("• Hänger: „Client hängt“") && page.contains("• Ökonomie: Übersicht"), "{how}: {page}");
        }
        srv.stop();
    }

    /// Every answer names the version on offer, so the market traffic of trackers brings a
    /// release along within minutes; without a release there is no such header.
    #[test]
    fn every_answer_names_the_version_on_offer() {
        use crate::update;
        let srv = Server::start(opts("offer-none", "", Limits::default())).unwrap();
        let url = format!("http://{}", srv.addr());
        assert_eq!(get(&url, "/api/v1/update").version, None);
        assert_eq!(upload(&url, None, INSTALL, vec![o("Elunium", 95_000, StoreKind::Vending, 30)]).version, None);
        srv.stop();

        let with = opts("offer", "", Limits::default());
        let rel = with.db.parent().unwrap().join("release");
        std::fs::create_dir_all(&rel).unwrap();
        let exe = b"MZ Grindwatch 9.9.9".to_vec();
        let release = |version: &str| {
            std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
            std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::digest_hex(&exe))).unwrap();
            std::fs::write(rel.join("version.txt"), format!("{}\r\n", version)).unwrap();
        };
        release("v9.9.9");
        let srv = Server::start(with).unwrap();
        let url = format!("http://{}", srv.addr());
        // Uploads, questions, errors, the update itself: all of them.
        let up = upload(&url, None, INSTALL, vec![o("Elunium", 95_000, StoreKind::Vending, 30)]);
        assert_eq!((up.status, up.version.as_deref()), (200, Some("9.9.9")));
        assert_eq!(get(&url, "/api/v1/prices?item=Elunium").version.as_deref(), Some("9.9.9"));
        assert_eq!(get(&url, "/api/v1/items?q=elu").version.as_deref(), Some("9.9.9"));
        let missing = get(&url, "/gibt-es-nicht");
        assert_eq!((missing.status, missing.version.as_deref()), (404, Some("9.9.9")));
        assert_eq!(get(&url, "/api/v1/update").version.as_deref(), Some("9.9.9"));
        srv.stop();

        // Read again at most every `OFFER_FRESH`; gone with the release.
        let cache = OfferCache::default();
        let t0 = Instant::now();
        assert_eq!(cache.get(Some(&rel), t0, &|_| {}).as_deref(), Some("9.9.9"));
        release("9.9.10");
        assert_eq!(cache.get(Some(&rel), t0 + OFFER_FRESH - Duration::from_secs(1), &|_| {}).as_deref(), Some("9.9.9"));
        assert_eq!(cache.get(Some(&rel), t0 + OFFER_FRESH, &|_| {}).as_deref(), Some("9.9.10"));
        std::fs::remove_file(rel.join(update::EXE_ASSET)).unwrap();
        assert_eq!(cache.get(Some(&rel), t0 + OFFER_FRESH * 2, &|_| {}), None, "no program, no offer");
        release("kaputt");
        assert_eq!(cache.get(Some(&rel), t0 + OFFER_FRESH * 3, &|_| {}), None, "no version");
        assert_eq!(cache.get(None, t0 + OFFER_FRESH * 4, &|_| {}), None);
        let _ = std::fs::remove_dir_all(rel.parent().unwrap());
    }

    /// The update line: a tracker whose first check is an hour away shows the button within
    /// seconds of a release, with no market traffic. Lines are held while nothing else is on
    /// offer, answered at once for an older version, and leave the places for uploads free. The
    /// release goes in by itself only once it is tested on the server's PC: the server runs it
    /// (here 9.9.9, tested after no time at all) and its window beats; the line tells at once.
    #[test]
    fn the_update_line_brings_a_release_at_once() {
        use crate::update;
        let mut with = opts("line", "", Limits { max_conns: 2, ..Limits::default() });
        (with.version, with.test_time) = ("9.9.9".into(), Duration::ZERO);
        let rel = with.db.parent().unwrap().join("release");
        let srv = Server::start(with).unwrap();
        let url = format!("http://{}", srv.addr());
        let line = |have: &str| {
            let u = format!("{url}/api/v1/update/wait?have={have}");
            std::thread::spawn(move || market_net::get(&u, &[], Duration::from_secs(30)).unwrap())
        };
        let u = update::Updater::spawn(update::Options {
            url: Some(format!("{url}/api/v1/update")),
            exe: rel.join("installiert").join(update::EXE_ASSET),
            current: update::Version::parse("1.0.0").unwrap(),
            first_check: Duration::from_secs(3600),
            watch: Duration::from_secs(1),
            wake: None,
            log: None,
            hint_gap: update::HINT_GAP,
            retries: &update::INSTALL_RETRIES,
        });
        // One after another, as trackers come: a connection takes one of the two places until
        // its request is read.
        let open = |n: usize| {
            let t = Instant::now();
            while srv.shared.lines.load(Ordering::SeqCst) < n {
                assert!(t.elapsed() < Duration::from_secs(10), "{n} lines open");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        open(1);
        let held: Vec<_> = (2..=4)
            .map(|n| {
                let h = line("9.9.9");
                open(n);
                h
            })
            .collect();
        assert_eq!(upload(&url, None, INSTALL, vec![o("Elunium", 95_000, StoreKind::Vending, 30)]).status, 200, "uploads past two connections at a time");

        std::fs::create_dir_all(&rel).unwrap();
        let exe = b"MZ Grindwatch 9.9.9".to_vec();
        std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
        std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::digest_hex(&exe))).unwrap();
        std::fs::write(rel.join("version.txt"), "9.9.9\n").unwrap();
        let t = Instant::now();
        while u.state().available.is_none() {
            assert!(t.elapsed() < Duration::from_secs(15), "{:?}", u.state());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(u.state().available.as_ref().map(|r| r.version.to_string()), Some("9.9.9".to_string()));
        // Automatic updates: not before the server's window has run it.
        assert!(u.state().newer_since.is_some());
        assert_eq!(u.state().tested, None);
        assert_eq!(get(&url, "/api/v1/health").tested, None);
        assert!(!u.auto(true), "not tested on the server's PC yet");
        window_alive();
        let t = Instant::now();
        while u.state().tested.is_none() {
            assert!(t.elapsed() < Duration::from_secs(10), "the line tells of the tested version: {:?}", u.state());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(u.state().tested.as_ref().map(|v| v.to_string()), Some("9.9.9".to_string()));
        assert_eq!(get(&url, "/api/v1/health").tested.as_deref(), Some("9.9.9"), "every answer names it");
        {
            let s = u.state();
            assert!(update::auto_due(s.available.as_ref().map(|r| &r.version), s.tested.as_ref()));
        }
        assert!(!u.auto(false), "a store is open: nothing starts");
        assert_eq!(u.state().install, update::Install::Idle);

        let t = Instant::now();
        let older = line("1.3.84").join().unwrap();
        assert_eq!((older.status, older.version.as_deref()), (204, Some("9.9.9")));
        assert!(t.elapsed() < Duration::from_secs(5), "an older version is answered at once");
        assert!(held.iter().all(|h| !h.is_finished()), "the version they have: held");
        srv.stop();
        for h in held {
            let r = h.join().unwrap();
            assert_eq!((r.status, r.version.as_deref()), (204, Some("9.9.9")), "stopping answers them");
        }
        let _ = std::fs::remove_dir_all(rel.parent().unwrap());
        // The window's beats count for every server of this process (`window_alive`), so this
        // runs here, after the part that needs none, and not as a test of its own.
        an_automatic_install_takes_the_tested_version_only();
    }

    /// An automatic install takes only the version tested on the server's PC: a newer one
    /// released as it starts (the server restarting for it is what fails a first try and brings
    /// the tries again) waits until it is tested too, and nothing is downloaded.
    fn an_automatic_install_takes_the_tested_version_only() {
        use crate::update;
        let mut with = opts("line-auto", "", Limits::default());
        (with.version, with.test_time) = ("9.9.9".into(), Duration::ZERO);
        let dir = with.db.parent().unwrap().to_path_buf();
        let rel = dir.join("release");
        let release = |version: &str| {
            let exe = format!("MZ Grindwatch {version}").into_bytes();
            std::fs::create_dir_all(&rel).unwrap();
            std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
            std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::digest_hex(&exe))).unwrap();
            std::fs::write(rel.join("version.txt"), format!("{version}\n")).unwrap();
        };
        release("9.9.9");
        let srv = Server::start(with).unwrap();
        let url = format!("http://{}", srv.addr());
        let log = dir.join("tracker-verlauf.txt");
        let u = update::Updater::spawn(update::Options {
            url: Some(format!("{url}/api/v1/update")),
            exe: dir.join("installiert").join(update::EXE_ASSET),
            current: update::Version::parse("1.0.0").unwrap(),
            first_check: Duration::from_secs(3600),
            watch: Duration::from_secs(1),
            wake: None,
            log: Some(log.clone()),
            hint_gap: update::HINT_GAP,
            retries: &update::INSTALL_RETRIES,
        });
        let wait_for = |what: &str, done: &dyn Fn(&update::State) -> bool| {
            let t = Instant::now();
            loop {
                window_alive();
                let ok = done(&u.state());
                if ok {
                    break;
                }
                assert!(t.elapsed() < Duration::from_secs(15), "{what}: {:?}", u.state());
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        wait_for("9.9.9 shown and tested", &|s| s.tested.is_some() && s.available.is_some());
        release("99.0.0");
        assert!(u.auto(true), "9.9.9 is shown and tested");
        wait_for("the install given up", &|s| s.install == update::Install::Idle);
        let notes = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(notes.contains("automatisch: Version 99.0.0 ist auf dem Server-PC noch nicht getestet, sie wartet"), "{notes}");
        assert!(!notes.contains("heruntergeladen"), "{notes}");
        wait_for("99.0.0 shown, not tested", &|s| s.tested.is_none() && s.available.as_ref().is_some_and(|r| r.version.to_string() == "99.0.0"));
        assert!(!u.auto(true), "99.0.0 runs nowhere");
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A release counts as tested here once the window ran it a whole minute, and never in a run
    /// with a program error (a panic in any thread, `update::note_panic`).
    #[test]
    fn a_version_is_tested_by_a_minute_without_errors() {
        use crate::update;
        let mut with = opts("tested", "", Limits::default());
        with.version = "9.9.9".into();
        let dir = with.db.parent().unwrap().to_path_buf();
        let rel = dir.join("release");
        std::fs::create_dir_all(&rel).unwrap();
        let exe = b"MZ Grindwatch 9.9.9".to_vec();
        std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
        std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::digest_hex(&exe))).unwrap();
        std::fs::write(rel.join("version.txt"), "9.9.9\n").unwrap();
        let srv = Server::start(with).unwrap();
        let ran = |secs: u64| Some(Duration::from_secs(secs));
        assert_eq!(TEST_TIME, Duration::from_secs(60), "the user: a minute");
        assert_eq!(srv.shared.tested_as_of(ran(59), false), None, "not a minute yet");
        assert_eq!(srv.shared.tested_as_of(ran(60), false).as_deref(), Some("9.9.9"));
        assert_eq!(srv.shared.tested_as_of(None, false), None, "the window does not run");
        assert_eq!(srv.shared.tested_as_of(ran(3600), true), None, "a program error in this run");
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A release on offer with the files of `version`, next to the database of `with`.
    fn offer_release(with: &Options, version: &str) -> PathBuf {
        use crate::update;
        let rel = with.db.parent().unwrap().join("release");
        std::fs::create_dir_all(&rel).unwrap();
        let exe = format!("MZ Grindwatch {version}").into_bytes();
        std::fs::write(rel.join(update::EXE_ASSET), &exe).unwrap();
        std::fs::write(rel.join(update::SHA_ASSET), format!("{}  Grindwatch.exe\n", update::sha256::digest_hex(&exe))).unwrap();
        std::fs::write(rel.join("version.txt"), format!("{version}\n")).unwrap();
        rel
    }

    /// The operator holds an installation at its version (`updateblock`; 2026-11-20): its update
    /// line hears of no release, no tested version and no request to update; no answer to its
    /// address names the version on offer; its check finds itself the newest (by its installation
    /// with the tracker's own `update::Checker`, by its address without one); the download page
    /// and its files give its address the version its line named, from the archive of versions
    /// offered before, with no difference to the new one. Another tracker at the same address that
    /// names itself, any other address and this PC's own (the proxy in front naming none) get the
    /// version on offer; once the operator lifts the block, so does the held one.
    #[test]
    fn an_installation_held_at_its_version_hears_of_no_release() {
        use crate::update;
        let mut o = opts("updateblock", "", Limits::default());
        o.version = "9.9.9".into();
        let dir = o.db.parent().unwrap().to_path_buf();
        let rel = offer_release(&o, "9.9.9");
        // The version its tracker runs, as its line and its check (User-Agent) name it.
        let mine = update::Version::current().to_string();
        let old = format!("MZ Grindwatch {mine}").into_bytes();
        let old_sha = update::sha256::digest_hex(&old);
        std::fs::create_dir_all(rel.join(crate::delta::ARCHIVE)).unwrap();
        std::fs::write(rel.join(crate::delta::ARCHIVE).join(format!("{mine}_{old_sha}.exe")), &old).unwrap();
        std::fs::write(dir.join(crate::updateblock::FILE), r#"{"B382AF66": "2099-12-31 23:59"}"#).unwrap();
        let s = Server::start(o).unwrap();
        let url = format!("http://{}", s.addr());
        // Behind Caddy every request comes from 127.0.0.1 and names the player's address.
        let there = [("X-Forwarded-For", "203.0.113.7"), ("Accept-Language", "de-DE")];
        let elsewhere = [("X-Forwarded-For", "198.51.100.1"), ("Accept-Language", "de-DE")];
        let from = |path: &str, headers: &[(&str, &str)]| market_net::get(&format!("{url}{path}"), headers, Duration::from_secs(5)).unwrap();

        // Its line: `debug=1` unasked and `wanted=1` have it answered at once, without the
        // version on offer, a tested one or a request.
        let t = Instant::now();
        let line = from(&format!("/api/v1/update/wait?have={mine}&tested=&mine={mine}&install=b382af6668ba9c4b&auto=1&debug=1&wanted=1"), &there);
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!((line.status, line.version, line.tested, line.wanted), (204, None, None, None));
        // Another installation elsewhere hears of 9.9.9 at once.
        let t = Instant::now();
        let other = from(&format!("/api/v1/update/wait?have={mine}&tested=&mine={mine}&install={INSTALL}&auto=1&debug=0"), &elsewhere);
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!(other.version.as_deref(), Some("9.9.9"));
        assert_eq!(from("/api/v1/health", &there).version, None, "no answer to its address names the version");
        assert_eq!(from("/api/v1/health", &elsewhere).version.as_deref(), Some("9.9.9"));
        assert_eq!(from("/api/v1/health", &[]).version.as_deref(), Some("9.9.9"), "this PC is never held by its address");

        // Its check up to 1.3.298 (no installation) by its address: its own version.
        let anon = from("/api/v1/update", &there);
        assert_eq!(update::parse_release(&anon.body).map(|r| r.version.to_string()), Ok(mine.clone()), "{}", anon.body);
        assert_eq!(update::parse_release(&from("/api/v1/update", &elsewhere).body).map(|r| r.version.to_string()), Ok("9.9.9".into()));
        // From 1.3.299 by its installation, wherever it asks from (the tracker's own check, from
        // this PC): it finds itself the newest.
        let api = format!("{url}/api/v1/update");
        let mut check = update::Checker::new(&api, update::Version::current());
        check.set_install(Some("b382af6668ba9c4b".into()));
        assert_eq!(check.check(), Ok(update::Found::Current));
        // Another tracker that names itself gets 9.9.9, and its downloads name it.
        check.set_install(Some(INSTALL.into()));
        match check.check() {
            Ok(update::Found::Newer(r)) => {
                assert_eq!(r.version.to_string(), "9.9.9");
                assert!(r.exe.as_ref().unwrap().url.ends_with(&format!("/download/Grindwatch.exe?install={INSTALL}")), "{:?}", r.exe);
            }
            other => panic!("{other:?}"),
        }

        // The download link at its address: the version its line named, from the archive.
        let page = from("/download", &there).body;
        assert!(page.contains(&mine) && page.contains(&old_sha), "{page}");
        assert!(!page.contains("9.9.9"), "{page}");
        assert_eq!(from("/download/Grindwatch.exe", &there).body.as_bytes(), old.as_slice());
        assert!(from("/download/Grindwatch.exe.sha256", &there).body.starts_with(&old_sha));
        assert_eq!(from(&format!("/download/Grindwatch.exe.patch?von={old_sha}&zu=x"), &there).status, 404);
        assert_eq!(from(&format!("/download/Grindwatch.exe?install={INSTALL}"), &there).body, "MZ Grindwatch 9.9.9");
        assert!(from("/download", &elsewhere).body.contains("9.9.9"));
        assert_eq!(from("/download/Grindwatch.exe", &elsewhere).body, "MZ Grindwatch 9.9.9");

        // Lifted: everything as for anyone.
        std::fs::write(dir.join(crate::updateblock::FILE), "{}").unwrap();
        assert_eq!(from("/api/v1/health", &there).version.as_deref(), Some("9.9.9"));
        assert!(from("/download", &there).body.contains("9.9.9"));
        check.set_install(Some("b382af6668ba9c4b".into()));
        assert!(matches!(check.check(), Ok(update::Found::Newer(_))));
        let kept = std::fs::read_to_string(dir.join(crate::updateblock::STATE_FILE)).unwrap();
        assert!(!kept.contains("203.0.113.7"), "no address kept: {kept}");
        s.stop();
    }

    /// On the Linux VM no window runs the version on offer: the tracker on the operator's PC says
    /// on its update line (`window=`, from 1.3.255) how long its window has run its version
    /// (`mine`). From the installation named in `betreiber.json` a minute makes the version on
    /// offer tested, for `OPERATOR_FRESH` after its last such line (three lines missed: the
    /// tracker is closed); any other installation, a shorter run or another version says nothing.
    #[test]
    fn the_operators_tracker_tests_a_version_over_its_update_line() {
        let mut with = opts("operator", "", Limits::default());
        with.version = "0.0.0".into();
        let dir = with.db.parent().unwrap().to_path_buf();
        offer_release(&with, "9.9.9");
        std::fs::write(dir.join("betreiber.json"), "{\"install\": \"b382af6668ba9c4b\"}\n").unwrap();
        let srv = Server::start(with).unwrap();
        let now = Instant::now();
        assert_eq!(srv.shared.operator.as_deref(), Some("b382af6668ba9c4b"));
        assert_eq!(srv.shared.tested(), None, "no window runs it, nobody said so");
        srv.shared.operator_line("someone-else", "9.9.9", Duration::from_secs(600));
        assert_eq!(srv.shared.tested_by_operator(now), None, "not the operator");
        srv.shared.operator_line("b382af6668ba9c4b", "9.9.9", Duration::from_secs(59));
        assert_eq!(srv.shared.tested_by_operator(now), None, "not a minute yet");
        srv.shared.operator_line("b382af6668ba9c4b", "9.9.8", Duration::from_secs(600));
        assert_eq!(srv.shared.tested_by_operator(now), None, "another version than the one on offer");
        srv.shared.operator_line("b382af6668ba9c4b", "9.9.9", Duration::from_secs(60));
        assert_eq!(srv.shared.tested_by_operator(now).as_deref(), Some("9.9.9"));
        assert_eq!(srv.shared.tested().as_deref(), Some("9.9.9"));
        assert_eq!(srv.shared.tested_by_operator(Instant::now() + OPERATOR_FRESH), None, "the tracker closed since");
        // Over the line itself, as the tracker sends it: the answer names the version as tested.
        let url = format!("http://{}/api/v1/update/wait?have=9.9.9&tested=&mine=9.9.9&install=b382af6668ba9c4b&auto=1&debug=0&window=61", srv.addr());
        let r = market_net::get(&url, &[], Duration::from_secs(70)).unwrap();
        assert_eq!(r.tested.as_deref(), Some("9.9.9"), "{:?}", r.status);
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `release/getestet.txt` names a version checked by hand (the first release from the VM, whose
    /// operator tracker sends no `window` yet): on offer, it counts as tested; another version in
    /// the file, or none, does not.
    #[test]
    fn a_version_checked_by_hand_is_named_in_getestet_txt() {
        let mut with = opts("getestet", "", Limits::default());
        with.version = "0.0.0".into();
        let dir = with.db.parent().unwrap().to_path_buf();
        let rel = offer_release(&with, "9.9.9");
        let srv = Server::start(with).unwrap();
        let now = Instant::now();
        assert_eq!(srv.shared.tested_by_file(now), None, "no file");
        std::fs::write(rel.join("getestet.txt"), "9.9.8\n").unwrap();
        assert_eq!(srv.shared.tested_by_file(now + OFFER_FRESH), None, "another version named");
        std::fs::write(rel.join("getestet.txt"), "9.9.9\n").unwrap();
        assert_eq!(srv.shared.tested_by_file(now + OFFER_FRESH * 2).as_deref(), Some("9.9.9"));
        assert_eq!(srv.shared.tested().as_deref(), Some("9.9.9"));
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `GET /markt.json`: the file next to the database as it is (`market::DEFAULT_SERVER_FILE`,
    /// the trackers follow a move of the server by it), 404 without one.
    #[test]
    fn markt_json_next_to_the_database_is_served() {
        let with = opts("marktjson", "", Limits::default());
        let dir = with.db.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        let srv = Server::start(with).unwrap();
        let url = format!("http://{}/markt.json", srv.addr());
        assert_eq!(market_net::get(&url, &[], Duration::from_secs(5)).unwrap().status, 404);
        std::fs::write(dir.join("markt.json"), "{\"server_url\": \"https://markt.example.de\"}\n").unwrap();
        let r = market_net::get(&url, &[], Duration::from_secs(5)).unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(crate::market::parse_default_server(&r.body), Some(Some("https://markt.example.de".to_string())));
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A hit of the game's shop search: no merchant and no map, but the store's title.
    #[test]
    fn hits_of_the_shop_search() {
        let path = temp_db("search");
        let now = chrono::Utc::now().timestamp();
        let mut db = Db::open(&path).unwrap();
        let hit = |shop: Option<&str>, price: u64| Observation { shop: shop.map(String::from), merchant: None, map: None, source: market::SEARCH.into(), seen_at: now - 30, ..o("Elunium", price, StoreKind::Vending, 30) };
        let rep = db.insert(INSTALL, &[hit(Some("Dungeon Stuff"), 95_000), hit(None, 96_000)], now).unwrap();
        assert_eq!((rep.accepted, rep.rejected), (1, 1), "a hit needs its store's title");
        // The same hit again within the hour: once.
        assert_eq!(db.insert(INSTALL, &[hit(Some("Dungeon Stuff"), 95_000)], now).unwrap().duplicates, 1);
        // A store opened without merchant or map stays out, as before.
        assert_eq!(db.insert(INSTALL, &[Observation { merchant: None, map: None, ..o("Elunium", 97_000, StoreKind::Vending, 30) }], now).unwrap().rejected, 1);
        let offers = db.offers("Elunium", 7, "", now, 60).unwrap().unwrap();
        let found = offers.iter().find(|x| x.price == 95_000).unwrap();
        assert_eq!((found.shop.as_str(), found.merchant.as_str(), found.map.as_str(), found.source.as_str()), ("Dungeon Stuff", "", "", market::SEARCH));
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Gear without its item window read says nothing: not kept, from a store or the shop
    /// search; a material needs no window. Gear kept from before without options goes once.
    #[test]
    fn gear_needs_its_item_window() {
        let path = temp_db("gear");
        let now = chrono::Utc::now().timestamp();
        let mut db = Db::open(&path).unwrap();
        let unchecked = |item: &str| Observation { checked: false, seen_at: now - 30, ..o(item, 100_000, StoreKind::Vending, 30) };
        let rep = db.insert(INSTALL, &[unchecked("+7 Blade"), unchecked("Hood"), unchecked("[Costume] Angel's Veil"), unchecked("Elunium")], now).unwrap();
        assert_eq!((rep.accepted, rep.rejected), (1, 3), "only the material");
        // Gear without options or enchantments by the game's rules: no window needed.
        let rep = db.insert(INSTALL, &[unchecked("Subjugation Team's Armor"), unchecked("+9 Subjugation Team's Armor")], now).unwrap();
        assert_eq!((rep.accepted, rep.rejected), (1, 1), "below +9 it takes no essence");
        // A buying store asks for the item, whatever its options: it has no item window.
        let wanted = Observation { kind: StoreKind::Buying, ..unchecked("+8 Jur") };
        assert_eq!(db.insert(INSTALL, &[wanted], now).unwrap().accepted, 1);
        let hit = Observation { shop: Some("Dungeon Stuff".into()), merchant: None, map: None, source: market::SEARCH.into(), ..unchecked("Hood") };
        assert_eq!(db.insert(INSTALL, &[hit], now).unwrap().rejected, 1, "the shop search shows no options either");
        // The window read: kept, also with no options at all.
        assert_eq!(db.insert(INSTALL, &[Observation { seen_at: now - 20, ..o("Hood", 100_000, StoreKind::Vending, 20) }], now).unwrap().accepted, 1);
        let checked: i64 = db.conn.query_row("SELECT checked FROM obs WHERE item_key = 'hood'", [], |r| r.get(0)).unwrap();
        assert_eq!(checked, 1);
        // Rows of an older version: gear with options was read, gear without goes, a material stays.
        for (item, affixes) in [("Blade", ""), ("Arc Wand", "MATK +23"), ("Jellopy", "")] {
            db.conn
                .execute(
                    "INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install, merchant, affixes)
                     VALUES (?1, ?2, 0, 5000, 'prontera', ?3, ?4, ?3, ?5, 'Annex', ?6)",
                    params![item, item.to_lowercase(), now - 100, (now - 100) / 3600, INSTALL, affixes],
                )
                .unwrap();
            db.conn.execute("INSERT OR IGNORE INTO items (item_key, item, count, last_seen) VALUES (?1, ?2, 1, ?3)", params![item.to_lowercase(), item, now - 100]).unwrap();
        }
        drop(db);
        let db = Db::open(&path).unwrap();
        let keys = |db: &Db| -> Vec<(String, i64)> { db.conn.prepare("SELECT item_key, checked FROM obs ORDER BY item_key").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect() };
        let kept = keys(&db);
        // The Subjugation Team's Armor came in rightly without a window (`gear::bare`) and stays,
        // so does the buying store's row.
        assert_eq!(kept, [("+8 jur".to_string(), 0), ("arc wand".to_string(), 1), ("elunium".to_string(), 0), ("hood".to_string(), 1), ("jellopy".to_string(), 0), ("subjugation team's armor".to_string(), 0)]);
        assert!(path.with_file_name("markt-vor-ausruestung.sqlite").exists());
        assert_eq!(db.item_name("blade").unwrap(), None, "left the item list");
        // Once: a row kept since (an item a newer item list counts as gear) stays at every start.
        db.conn
            .execute(
                "INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install, merchant) VALUES ('Sandals', 'sandals', 0, 5000, 'prontera', ?1, ?2, ?1, ?3, 'Annex')",
                params![now - 50, (now - 50) / 3600, INSTALL],
            )
            .unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        assert!(keys(&db).iter().any(|(k, _)| k == "sandals"), "{:?}", keys(&db));
        assert_eq!(keys(&db).len(), 7);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Two pieces of one merchant at one price with other options are two offers (GeForce's +7
    /// Nordfeld Platinum Helms, 17.10.2026: the one without options went into the other's row);
    /// more pieces alike raise the number; an enchantment read later fills up its piece's row.
    #[test]
    fn pieces_with_other_options_are_rows_of_their_own() {
        let path = temp_db("pieces-options");
        let now = chrono::Utc::now().timestamp().div_euclid(3600) * 3600 + 1800;
        let mut db = Db::open(&path).unwrap();
        let helm = |affixes: &[&str], enchants: &[&str], amount: u32| Observation {
            affixes: affixes.iter().map(|a| a.to_string()).collect(),
            enchants: Some(enchants.iter().map(|a| a.to_string()).collect()),
            amount: Some(amount),
            seen_at: now - 60,
            ..o("+7 Nordfeld Platinum Helm", 4_499_999, StoreKind::Vending, 60)
        };
        let rows = |db: &Db| -> Vec<(String, Option<i64>)> {
            db.conn.prepare("SELECT affixes, amount FROM obs ORDER BY affixes").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(db.insert(INSTALL, &[helm(&[], &[], 1)], now).unwrap().accepted, 1);
        assert_eq!(db.insert(INSTALL, &[helm(&["MHP +50", "HIT +1"], &[], 1)], now).unwrap().accepted, 1, "another piece");
        assert_eq!(rows(&db), [(String::new(), Some(1)), ("MHP +50 | HIT +1".to_string(), Some(1))]);
        // The fourth helm without options read: one offer, four of them.
        assert_eq!(db.insert(INSTALL, &[helm(&[], &[], 4)], now).unwrap().duplicates, 1);
        assert_eq!(rows(&db), [(String::new(), Some(4)), ("MHP +50 | HIT +1".to_string(), Some(1))]);
        // The second helm's slot read later: its row takes the enchantment, no new row.
        assert_eq!(db.insert(INSTALL, &[helm(&["MHP +50", "HIT +1", "AGI +1"], &["AGI +1"], 1)], now).unwrap().duplicates, 1);
        assert_eq!(rows(&db), [(String::new(), Some(4)), ("MHP +50 | HIT +1 | AGI +1".to_string(), Some(1))]);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A forged or brewed piece is kept under its full name, the maker's prefix in it as the game
    /// names it, with its options alone as options: MesoMaker's +8 Gladius by Selling`Man (sent as
    /// "+8 Gladius" with "Hergestellt von Selling`Man" in front of its options, as trackers send
    /// it). A maker the client had not loaded yet ("Nameless") makes no offer; a forged weapon
    /// without its item window neither. A full name sent as such is taken too.
    #[test]
    fn crafted_pieces_are_kept_under_their_full_name() {
        let path = temp_db("crafted");
        let now = chrono::Utc::now().timestamp();
        let mut db = Db::open(&path).unwrap();
        let made = |item: &str, affixes: &[&str], price: u64| Observation { affixes: affixes.iter().map(|a| a.to_string()).collect(), seen_at: now - 30, ..o(item, price, StoreKind::Vending, 30) };
        let gladius = made("+8 Gladius", &["Hergestellt von Selling`Man", "ATK +39", "ASPD +14% (After Attack Delay Reduction)", "MHP +352"], 14_999_999);
        let saber = made("+9 Saber", &["Hergestellt von Bonkji", "Very Very Very Strong", "Fire", "ATK +20"], 79_999_999);
        let embryo = Observation { checked: false, ..made("Embryo", &["Hergestellt von Sumosell"], 55_555) };
        let rep = db.insert(INSTALL, &[gladius, saber, embryo], now).unwrap();
        assert_eq!((rep.accepted, rep.rejected), (3, 0));
        let rows = |db: &Db| -> Vec<(String, String, String)> {
            db.conn.prepare("SELECT item, item_key, affixes FROM obs ORDER BY price").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(
            rows(&db),
            [
                ("Sumosell's Embryo".to_string(), "sumosell's embryo".to_string(), String::new()),
                ("+8 Selling`Man's Gladius".to_string(), "+8 selling`man's gladius".to_string(), "ATK +39 | ASPD +14% (After Attack Delay Reduction) | MHP +352".to_string()),
                ("+9 Very Very Very Strong Bonkji's Fire Saber".to_string(), "+9 very very very strong bonkji's fire saber".to_string(), "ATK +20".to_string()),
            ]
        );
        assert_eq!(db.item_name("+8 selling`man's gladius").unwrap().as_deref(), Some("+8 Selling`Man's Gladius"));
        // The client's stand-in for a maker, a name no character has, a forged weapon unread.
        let nameless = made("Embryo", &["Hergestellt von Nameless"], 60_000);
        let garbled = made("Alcohol", &["Hergestellt von Merchant-Sellers-GreatGuild"], 19_999);
        let unread = Observation { checked: false, ..made("Gladius", &["Hergestellt von Selling`Man"], 9_000_000) };
        let rep = db.insert(INSTALL, &[nameless, garbled, unread], now).unwrap();
        assert_eq!((rep.accepted, rep.rejected), (0, 3));
        // The full name itself, as a re-added row has it; a plain item's genitive is none.
        let full = made("+8 Selling`Man's Gladius", &["ATK +39"], 13_000_000);
        let boots = made("Guard's Boots", &["MHP +200"], 150_000);
        assert_eq!(db.insert(INSTALL, &[full, boots], now).unwrap().accepted, 2);
        let names: Vec<String> = db.conn.prepare("SELECT item FROM obs WHERE price IN (13000000, 150000) ORDER BY price").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(names, ["Guard's Boots", "+8 Selling`Man's Gladius"]);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Crafted pieces kept before as the plain item with "Hergestellt von" among the options get
    /// their full name once, with a copy of the database before; those by the client's stand-in
    /// "Nameless" go, as does one whose full name stands in the same offer already.
    #[test]
    fn crafted_pieces_kept_before_get_their_full_name() {
        let path = temp_db("crafted-before");
        let now = chrono::Utc::now().timestamp().div_euclid(3600) * 3600 + 1800;
        let db = Db::open(&path).unwrap();
        let rows = [
            ("Embryo", "Hergestellt von Fresh2Sell", 60_000, "Sell.all.and.Nothing", "Hergestellt von Fres\u{1}"),
            ("Embryo", "Hergestellt von Nameless", 60_000, "Sell.all.and.Nothing", "Hergestellt von Nameless\u{1}"),
            ("Alcohol", "Hergestellt von Moafacturing", 14_999, "Moafacturing", ""),
            ("Alcohol", "Hergestellt von Moafacturing", 14_998, "Moafacturing", ""),
            ("+8 Gladius", "Hergestellt von Selling`Man | Very Strong | Wind | ATK +39 | MHP +352", 14_999_999, "MesoMaker", ""),
            ("Moafacturing's Alcohol", "", 14_998, "Moafacturing", ""),
            ("Elunium", "", 80_000, "Hayz", ""),
        ];
        for (item, affixes, price, merchant, piece) in rows {
            db.conn
                .execute(
                    "INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install, merchant, affixes, piece, checked)
                     VALUES (?1, ?2, 0, ?3, 'prontera market street', ?4, ?5, ?4, ?6, ?7, ?8, ?9, 1)",
                    params![item, item.to_lowercase(), price, now - 100, (now - 100) / 3600, INSTALL, merchant, affixes, piece],
                )
                .unwrap();
            db.conn.execute("INSERT OR IGNORE INTO items (item_key, item, count, last_seen) VALUES (?1, ?2, 1, ?3)", params![item.to_lowercase(), item, now - 100]).unwrap();
        }
        db.conn.execute_batch("PRAGMA user_version = 6;").unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        let kept: Vec<(String, i64, String, String)> =
            db.conn.prepare("SELECT item, price, affixes, piece FROM obs ORDER BY price, item").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(|r| r.unwrap()).collect();
        let row = |item: &str, price: i64, affixes: &str, piece: &str| (item.to_string(), price, affixes.to_string(), piece.to_string());
        assert_eq!(
            kept,
            [
                row("Moafacturing's Alcohol", 14_998, "", ""),
                row("Moafacturing's Alcohol", 14_999, "", ""),
                row("Fresh2Sell's Embryo", 60_000, "", "\u{1}"),
                row("Elunium", 80_000, "", ""),
                row("+8 Very Strong Selling`Man's Wind Gladius", 14_999_999, "ATK +39 | MHP +352", ""),
            ]
        );
        assert_eq!(db.item_name("embryo").unwrap(), None, "the plain Embryo left the item list");
        assert!(db.item_name("fresh2sell's embryo").unwrap().is_some());
        assert!(path.with_file_name(CRAFTED_BACKUP).exists());
        let report = std::fs::read_to_string(path.with_file_name(CRAFTED_REPORT)).unwrap();
        assert!(report.contains("(3 umbenannt, 2 herausgenommen,"), "{report}");
        assert!(report.contains("Embryo;Hergestellt von Nameless;herausgenommen (Hersteller vom Spiel noch nicht geladen);"), "{report}");
        assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 10);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Items kept up to 1.3.234 as the NPC price table spells them get the game's spelling once,
    /// with a copy of the database before, and the sites the market goes to hear of it; an offer
    /// that stands under the game's name already goes. A tracker of then, which asks with the
    /// table's spelling, still finds them.
    #[test]
    fn items_kept_in_the_tables_spelling_get_the_games() {
        let path = temp_db("spelling-before");
        let now = chrono::Utc::now().timestamp().div_euclid(3600) * 3600 + 1800;
        let db = Db::open(&path).unwrap();
        let rows = [
            ("VIT Exchange Stone(Lower)", 9_000_000, "Patoz"),
            ("VIT Exchange Stone(Lower)", 11_000_000, "Patoz"),
            ("Costume Pig Nose", 1_399_000, "Electron"),
            ("[Costume] Pig Nose", 1_399_000, "Electron"),
            ("+7 Sting hat", 500_000, "Hayz"),
            ("Elunium", 80_000, "Hayz"),
        ];
        for (item, price, merchant) in rows {
            db.conn
                .execute(
                    "INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install, merchant, checked)
                     VALUES (?1, ?2, 0, ?3, 'prontera market street', ?4, ?5, ?4, ?6, ?7, 1)",
                    params![item, item.to_lowercase(), price, now - 100, (now - 100) / 3600, INSTALL, merchant],
                )
                .unwrap();
            db.conn.execute("INSERT OR IGNORE INTO items (item_key, item, count, last_seen) VALUES (?1, ?2, 1, ?3)", params![item.to_lowercase(), item, now - 100]).unwrap();
        }
        let fed: i64 = db.conn.query_row("SELECT max(seq) FROM feed", [], |r| r.get(0)).unwrap();
        db.conn.execute_batch("PRAGMA user_version = 7;").unwrap();
        game_spellings(&db.conn, &path).unwrap();
        let kept: Vec<(String, String, i64)> = db.conn.prepare("SELECT item, item_key, price FROM obs ORDER BY price").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect();
        let row = |item: &str, price: i64| (item.to_string(), item.to_lowercase(), price);
        assert_eq!(kept, [row("Elunium", 80_000), row("+7 Sting Hat", 500_000), row("[Costume] Pig Nose", 1_399_000), row("VIT Exchange Stone (Lower)", 9_000_000), row("VIT Exchange Stone (Lower)", 11_000_000)]);
        let listed: Vec<(String, i64)> = db.conn.prepare("SELECT item, count FROM items ORDER BY item").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
        let entry = |item: &str, n: i64| (item.to_string(), n);
        assert_eq!(listed, [entry("+7 Sting Hat", 1), entry("Elunium", 1), entry("VIT Exchange Stone (Lower)", 2), entry("[Costume] Pig Nose", 1)]);
        // Three renamed, one gone: the sites get four changes.
        assert_eq!(db.conn.query_row("SELECT COUNT(*) FROM feed WHERE seq > ?1", params![fed], |r| r.get::<_, i64>(0)).unwrap(), 4);
        for asked in ["VIT Exchange Stone(Lower)", "vit exchange stone(lower)", "vit exchange stone (lower)"] {
            assert_eq!(db.item_name(asked).unwrap().as_deref(), Some("VIT Exchange Stone (Lower)"), "{asked}");
            assert_eq!(db.offers(asked, 7, "", now, 60).unwrap().map(|o| o.len()), Some(2), "{asked}");
        }
        assert_eq!(db.item_name("Costume Pig Nose").unwrap().as_deref(), Some("[Costume] Pig Nose"));
        assert_eq!(db.item_name("Royal Jelly").unwrap(), None);
        assert!(!path.with_file_name(CLIENT_ITEMS_BACKUP).exists(), "nothing for version 10 to do");
        assert!(path.with_file_name(SPELLING_BACKUP).exists());
        let report = std::fs::read_to_string(path.with_file_name(SPELLING_REPORT)).unwrap();
        assert!(report.contains("(3 Items, 3 Einträge umbenannt, 1 schon unter dem neuen Namen da und herausgenommen,"), "{report}");
        assert!(report.contains("VIT Exchange Stone(Lower);VIT Exchange Stone (Lower);2;0\r\n"), "{report}");
        assert!(report.contains("Costume Pig Nose;[Costume] Pig Nose;0;1\r\n"), "{report}");
        assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 8);
        drop(db);
        // Once: a database at version 8 stays as it is.
        let db = Db::open(&path).unwrap();
        assert_eq!(db.count(), 5);
        assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 10);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// The client's Hunter’s Cape (a garment, new with the patch of 29.10.2026) went in up to
    /// 1.3.274 as the NPC list's "Hunter's Cap", a hat Ragnarok Zero does not have, and so without
    /// the item window a garment needs. Once: the pieces with their options read go under the
    /// client's name and count as read, those without the window go (a buying store's row needs
    /// none); so do a costume the client's list did not have yet, kept in the NPC list's spelling
    /// without its window, and names no item of the game has. Crafted pieces and items of the
    /// client stay as they are, the sites hear of every change.
    #[test]
    fn offers_under_names_the_client_does_not_have_get_the_clients() {
        let path = temp_db("clientitems");
        let now = chrono::Utc::now().timestamp().div_euclid(3600) * 3600 + 1800;
        let db = Db::open(&path).unwrap();
        // Item, kind, price, options, read with the window.
        let rows = [
            ("Hunter's Cap", 0, 4_000_000, "", false),
            ("Hunter's Cap", 0, 8_500_000, "MHP +169 | FLEE +13", false),
            ("Hunter's Cap", 0, 10_000_000, "MHP +183 | FLEE +15 | Damage Taken from Formless Monsters -6%", true),
            ("Hunter's Cap", 1, 900_000, "", false),
            ("+7 Hunter's Cap", 0, 14_888_888, "MHP +217 | Variable Casting Time -9%", false),
            ("Costume Ghost Bat", 0, 10_000_000, "", false),
            ("Elemental Converter", 0, 19_999, "", false),
            ("Concentration I", 0, 1_600, "", false),
            ("AlixFey's Embryo", 0, 450_000, "", false),
            ("Elunium", 0, 80_000, "", false),
            ("+7 Jur", 0, 2_000_000, "", false),
        ];
        for (item, kind, price, affixes, checked) in rows {
            db.conn
                .execute(
                    "INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install, merchant, affixes, checked)
                     VALUES (?1, ?2, ?3, ?4, 'prontera market street', ?5, ?6, ?5, ?7, 'Cydix', ?8, ?9)",
                    params![item, item.to_lowercase(), kind, price, now - 100, (now - 100) / 3600, INSTALL, affixes, checked],
                )
                .unwrap();
        }
        db.conn.execute_batch("INSERT OR IGNORE INTO items (item_key, item, count, last_seen) SELECT item_key, item, COUNT(*), MAX(seen_at) FROM obs GROUP BY item_key;").unwrap();
        let fed: i64 = db.conn.query_row("SELECT max(seq) FROM feed", [], |r| r.get(0)).unwrap();
        db.conn.execute_batch("PRAGMA user_version = 9;").unwrap();
        client_items(&db.conn, &path).unwrap();
        let kept: Vec<(String, String, i64, i64, bool)> = db
            .conn
            .prepare("SELECT item, item_key, kind, price, checked FROM obs ORDER BY price")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        let row = |item: &str, kind: i64, price: i64, checked: bool| (item.to_string(), item.to_lowercase(), kind, price, checked);
        assert_eq!(
            kept,
            [
                row("Elunium", 0, 80_000, false),
                row("AlixFey's Embryo", 0, 450_000, false),
                row("Hunter’s Cape", 1, 900_000, false),
                row("+7 Jur", 0, 2_000_000, false),
                row("Hunter’s Cape", 0, 8_500_000, true),
                row("Hunter’s Cape", 0, 10_000_000, true),
                row("+7 Hunter’s Cape", 0, 14_888_888, true),
            ]
        );
        let listed: Vec<(String, i64)> = db.conn.prepare("SELECT item, count FROM items ORDER BY item").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
        let entry = |item: &str, n: i64| (item.to_string(), n);
        assert_eq!(listed, [entry("+7 Hunter’s Cape", 1), entry("+7 Jur", 1), entry("AlixFey's Embryo", 1), entry("Elunium", 1), entry("Hunter’s Cape", 3)]);
        // Four renamed, four gone (the window-less cape and costume, the two names of no item).
        assert_eq!(db.conn.query_row("SELECT COUNT(*) FROM feed WHERE seq > ?1", params![fed], |r| r.get::<_, i64>(0)).unwrap(), 4 + 4);
        for asked in ["Hunter’s Cape", "Hunter's Cape", "hunter's cape"] {
            assert_eq!(db.item_name(asked).unwrap().as_deref(), Some("Hunter’s Cape"), "{asked}");
        }
        assert_eq!(db.item_name("Hunter's Cap").unwrap(), None);
        assert!(path.with_file_name(CLIENT_ITEMS_BACKUP).exists());
        let report = std::fs::read_to_string(path.with_file_name(CLIENT_ITEMS_REPORT)).unwrap();
        assert!(report.contains("(5 Items, 4 Einträge umbenannt, 2 Ausrüstung ohne Itemfenster und 2 ohne Item des Spiels herausgenommen,"), "{report}");
        assert!(report.contains("Hunter's Cap;Hunter’s Cape;3;0;1\r\n"), "{report}");
        assert!(report.contains("+7 Hunter's Cap;+7 Hunter’s Cape;1;0;0\r\n"), "{report}");
        assert!(report.contains("Costume Ghost Bat;[Costume] Ghost Bat;0;0;1\r\n"), "{report}");
        assert!(report.contains("Elemental Converter;kein Item des Spiels;0;0;1\r\n"), "{report}");
        assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 10);
        // Once: a database at version 10 stays as it is.
        db.conn.execute("UPDATE obs SET item = 'Hunter''s Cap', item_key = 'hunter''s cap' WHERE price = 900000", []).unwrap();
        client_items(&db.conn, &path).unwrap();
        assert_eq!(db.count(), 7);
        assert_eq!(db.conn.query_row("SELECT COUNT(*) FROM obs WHERE item = 'Hunter''s Cap'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A tracker of 1.3.274 or older still sends the client's Hunter’s Cape as "Hunter's Cap", a
    /// name only the NPC price table has: the server keeps no offer under it. The cape itself
    /// is gear and needs its item window.
    #[test]
    fn a_name_only_the_npc_list_has_is_refused() {
        let path = temp_db("npconly");
        let mut db = Db::open(&path).unwrap();
        let now = chrono::Utc::now().timestamp();
        let mut cap = o("Hunter's Cap", 4_000_000, StoreKind::Vending, 30);
        cap.affixes = vec!["MHP +169".into(), "FLEE +13".into()];
        let mut bare = o("Hunter's Cape", 3_000_000, StoreKind::Vending, 30);
        bare.checked = false;
        let rep = db.insert(INSTALL, &[cap, bare, o("Hunter's Cape", 5_000_000, StoreKind::Vending, 30)], now).unwrap();
        assert_eq!((rep.accepted, rep.rejected), (1, 2));
        let kept: Vec<(String, i64)> = db.conn.prepare("SELECT item, price FROM obs").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(kept, [("Hunter’s Cape".to_string(), 5_000_000)]);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Shields and hats carry no options, only the Nordfeld helm does (the user, 17.10.2026):
    /// their rows are kept without the item window, the helm's is not.
    #[test]
    fn shields_and_hats_need_no_window() {
        let path = temp_db("shields");
        let now = chrono::Utc::now().timestamp();
        let mut db = Db::open(&path).unwrap();
        let unchecked = |item: &str| Observation { checked: false, seen_at: now - 30, ..o(item, 100_000, StoreKind::Vending, 30) };
        let rep = db.insert(INSTALL, &[unchecked("Guard"), unchecked("+4 Silver Guard"), unchecked("Corsair"), unchecked("+7 Nordfeld Platinum Helm")], now).unwrap();
        assert_eq!((rep.accepted, rep.rejected), (3, 1));
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Minokko's store on 17.10.2026 14:24 ("Shoes for everyone"): 3 kinds of shoes, 4 pieces
    /// each, several at the same price, every item window opened. Each piece is an offer of its
    /// own; the same piece sent again, also with more read, or another tracker's read of it, is
    /// none; cards tell pieces apart too.
    #[test]
    fn pieces_at_the_same_price_are_each_kept() {
        let path = temp_db("pieces");
        let now = chrono::Utc::now().timestamp();
        let mut db = Db::open(&path).unwrap();
        let shoe = |item: &str, price: u64, affixes: &[&str]| Observation {
            merchant: Some("Minokko".into()),
            affixes: affixes.iter().map(|a| a.to_string()).collect(),
            seen_at: now - 60,
            ..o(item, price, StoreKind::Vending, 60)
        };
        let store = vec![
            shoe("Archeologist's Shoes", 100_000, &["MHP +188", "FLEE +15"]),
            shoe("Archeologist's Shoes", 100_000, &["MHP +194", "FLEE +14"]),
            shoe("Archeologist's Shoes", 250_000, &["MHP +5%", "FLEE +13", "MHP +251"]),
            shoe("Archeologist's Shoes", 175_000, &["MSP +32", "FLEE +10", "Damage Taken from Brute Monsters -7%"]),
            shoe("Guard's Boots", 300_000, &["MHP +209", "FLEE +12", "MSP +34"]),
            shoe("Guard's Boots", 300_000, &["MHP +234", "FLEE +13", "Damage Taken from Formless Monsters -6%"]),
            shoe("Guard's Boots", 250_000, &["MHP +205", "DEF +40", "MSP +45"]),
            shoe("Guard's Boots", 400_000, &["MHP +239", "FLEE +15", "MHP +248"]),
            shoe("Hill Patrol Boots", 250_000, &["MHP +151", "FLEE +11", "Damage Taken from Demon Monsters -7%"]),
            shoe("Hill Patrol Boots", 250_000, &["MHP +212", "HIT +10", "MSP +40"]),
            shoe("Hill Patrol Boots", 250_000, &["MHP +202", "FLEE +12", "Damage Taken from Formless Monsters -6%"]),
            shoe("Hill Patrol Boots", 200_000, &["MHP +160", "AGI +3"]),
        ];
        let rep = db.insert(INSTALL, &store, now).unwrap();
        assert_eq!((rep.accepted, rep.duplicates, rep.rejected), (12, 0, 0), "up to 1.3.149: 8, the others counted as there");
        // The store read again (the tracker sends a row once an hour, another tracker the same).
        let rep = db.insert_from("second-install-01", "1.3.150", &store, now).unwrap();
        assert_eq!((rep.accepted, rep.duplicates), (0, 12));
        // A piece first without its enchant, then with it: one row, the fuller list kept.
        let early = shoe("Hood", 90_000, &["MHP +100"]);
        let full = shoe("Hood", 90_000, &["MHP +100", "Swordsman's Essence Lv.1"]);
        assert_eq!(db.insert(INSTALL, &[early, full], now).unwrap().accepted, 1);
        let hoods: Vec<String> = db.conn.prepare("SELECT affixes FROM obs WHERE item_key = 'hood'").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(hoods, ["MHP +100 | Swordsman's Essence Lv.1"]);
        // Other cards at the same price: two pieces; no card read on one side: the same.
        let carded = |cards: &[&str]| Observation { cards: cards.iter().map(|c| c.to_string()).collect(), ..shoe("Guard", 500_000, &[]) };
        assert_eq!(db.insert(INSTALL, &[carded(&["Thara Frog Card"]), carded(&["Horn Card"]), carded(&[])], now).unwrap().accepted, 2);
        let offers: i64 = db.conn.query_row("SELECT count(*) FROM obs", [], |r| r.get(0)).unwrap();
        assert_eq!(offers, 15);
        drop(db);
        // Opened again (the index from before the pieces is replaced once): all still there.
        let db = Db::open(&path).unwrap();
        let offers: i64 = db.conn.query_row("SELECT count(*) FROM obs", [], |r| r.get(0)).unwrap();
        assert_eq!(offers, 15);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        // An enchantment or an option read later makes the same piece fuller.
        assert!(same_piece("DEF +15", None, "DEF +15 | Swordsman's Essence Lv.1", None, "", "") && same_piece("A | B", None, "B | A", None, "", ""));
        // Some options read once, more another time: the same piece read in part.
        assert!(same_piece("DEF +15", None, "DEF +15 | MDEF +2", Some(""), "", ""));
        // What the tracker told: "MHP +50" is an enchantment's name too, but here no slot gave it.
        assert!(!same_piece("", None, "MHP +50 | HIT +1", Some(""), "", "") && same_piece("MHP +50", Some(""), "MHP +50 | AGI +1", Some("AGI +1"), "", ""));
        assert!(!same_piece("MHP +188 | FLEE +15", None, "MHP +194 | FLEE +14", None, "", "") && !same_piece("A | A", None, "A | B", None, "", ""));
    }

    /// A piece sent again with its enchantment read later: its row takes the fuller list, and
    /// the piece sent once more as before changes nothing.
    #[test]
    fn options_sent_again_fill_up() {
        let path = temp_db("fuller");
        let now = chrono::Utc::now().timestamp();
        let mut db = Db::open(&path).unwrap();
        let row = |affixes: &[&str], enchants: &[&str]| Observation {
            affixes: affixes.iter().map(|a| a.to_string()).collect(),
            enchants: Some(enchants.iter().map(|a| a.to_string()).collect()),
            seen_at: now - 30,
            ..o("Guard", 400_000, StoreKind::Vending, 30)
        };
        let kept = |db: &Db| -> Vec<String> { db.conn.prepare("SELECT affixes FROM obs").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect() };
        let long = ["DEF +15", "MDEF +2", "Swordsman's Essence Lv.1"];
        db.insert(INSTALL, &[row(&["DEF +15", "MDEF +2"], &[])], now).unwrap();
        assert_eq!(db.insert(INSTALL, &[row(&long, &["Swordsman's Essence Lv.1"])], now).unwrap().duplicates, 1);
        assert_eq!(kept(&db), [long.join(AFFIX_SEP)], "the enchant came later");
        assert_eq!(db.insert(INSTALL, &[row(&long, &["Swordsman's Essence Lv.1"])], now).unwrap().duplicates, 1);
        assert_eq!(kept(&db), [long.join(AFFIX_SEP)], "sent again as it is");
        // schaxty's Nordium Plate (17.10.2026 16:08): read once without the option box over a
        // store's sign, then whole when the store was opened again: one row, the whole list.
        let plate = |affixes: &[&str]| Observation {
            affixes: affixes.iter().map(|a| a.to_string()).collect(),
            enchants: Some(Vec::new()),
            seen_at: now - 30,
            ..o("Nordium Plate", 990_000, StoreKind::Vending, 30)
        };
        assert_eq!(db.insert(INSTALL, &[plate(&["MHP +238"])], now).unwrap().accepted, 1);
        assert_eq!(db.insert(INSTALL, &[plate(&["MHP +238", "Variable Casting Time -9%"])], now).unwrap().duplicates, 1);
        assert_eq!(db.insert(INSTALL, &[plate(&["MHP +238"])], now).unwrap().duplicates, 1, "the part again changes nothing");
        let plates: Vec<String> = db.conn.prepare("SELECT affixes FROM obs WHERE item_key = 'nordium plate'").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(plates, ["MHP +238 | Variable Casting Time -9%"]);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        assert_eq!(fuller("A | B", "B | A | C"), "B | A | C");
        assert_eq!(fuller("A | B", "C"), "A | B");
        assert_eq!(fuller("", "C"), "C");
    }

    /// The same store from the shop search and opened in the game becomes one: whichever comes
    /// first, the other fills in what it lacked; two stores that fit link nothing.
    #[test]
    fn shop_search_and_opened_store_become_one() {
        // The middle of an hour: the hit and the store read 4 minutes apart lie in one hour.
        let now = chrono::Utc::now().timestamp().div_euclid(3600) * 3600 + 1800;
        let hit = |shop: &str, item: &str, price: u64| Observation { shop: Some(shop.into()), merchant: None, map: None, source: market::SEARCH.into(), seen_at: now - 300, ..o(item, price, StoreKind::Vending, 300) };
        let opened = |merchant: &str, item: &str, price: u64| Observation { shop: None, merchant: Some(merchant.into()), map: Some("Prontera Market Street".into()), seen_at: now - 60, ..o(item, price, StoreKind::Vending, 60) };
        let rows = |db: &Db| -> Vec<(String, String, String, String, i64)> {
            db.conn
                .prepare("SELECT item_key, shop, merchant, source, price FROM obs ORDER BY item_key, price")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        // The search first, then the store opened: the hits get merchant and map, nothing twice.
        let path = temp_db("link1");
        let mut db = Db::open(&path).unwrap();
        db.insert(INSTALL, &[hit("Dungeon Stuff", "Elunium", 95_000), hit("Dungeon Stuff", "Oridecon", 80_000)], now).unwrap();
        let rep = db.insert(INSTALL, &[opened("Seller_1", "Elunium", 95_000), opened("Seller_1", "Oridecon", 80_000), opened("Seller_1", "Jellopy", 10)], now).unwrap();
        assert_eq!((rep.accepted, rep.duplicates), (1, 2), "only the Jellopy is new");
        let r = rows(&db);
        assert_eq!(r.len(), 3);
        assert!(r.iter().filter(|x| x.0 != "jellopy").all(|x| x.1 == "Dungeon Stuff" && x.2 == "Seller_1" && x.3 == SEARCH_AND_STORE), "{r:?}");
        // The Jellopy was in the same store at the same look: its title too, as seen in the store.
        assert!(r.iter().any(|x| x.0 == "jellopy" && x.1 == "Dungeon Stuff" && x.2 == "Seller_1" && x.3.is_empty()), "{r:?}");
        drop(db);
        // The store first, then the search: the store's rows get the title.
        let path2 = temp_db("link2");
        let mut db = Db::open(&path2).unwrap();
        db.insert(INSTALL, &[opened("Seller_1", "Elunium", 95_000), opened("Seller_1", "Oridecon", 80_000), opened("Seller_1", "Jellopy", 10)], now).unwrap();
        let rep = db.insert(INSTALL, &[hit("Dungeon Stuff", "Elunium", 95_000), hit("Dungeon Stuff", "Oridecon", 80_000)], now).unwrap();
        assert_eq!((rep.accepted, rep.duplicates), (0, 2));
        let r = rows(&db);
        assert_eq!(r.len(), 3);
        assert!(r.iter().all(|x| x.1 == "Dungeon Stuff" && x.2 == "Seller_1"), "the Jellopy too: {r:?}");
        drop(db);
        // Two titles with the same rows: which one is the opened store cannot be told.
        let path3 = temp_db("link3");
        let mut db = Db::open(&path3).unwrap();
        db.insert(INSTALL, &[hit("Shop A", "Elunium", 95_000), hit("Shop A", "Oridecon", 80_000), hit("Shop B", "Elunium", 95_000), hit("Shop B", "Oridecon", 80_000)], now).unwrap();
        assert_eq!(db.insert(INSTALL, &[opened("Seller_1", "Elunium", 95_000), opened("Seller_1", "Oridecon", 80_000)], now).unwrap().accepted, 2, "ambiguous: kept apart");
        drop(db);
        // One row in common only (the same price in two stores): no link.
        let path4 = temp_db("link4");
        let mut db = Db::open(&path4).unwrap();
        db.insert(INSTALL, &[hit("Shop A", "Elunium", 95_000)], now).unwrap();
        assert_eq!(db.insert(INSTALL, &[opened("Seller_2", "Elunium", 95_000), opened("Seller_2", "Oridecon", 70_000)], now).unwrap().accepted, 2);
        assert!(rows(&db).iter().any(|x| x.1 == "Shop A" && x.2.is_empty()), "the hit stays a hit");
        drop(db);
        for p in [path, path2, path3, path4] {
            let _ = std::fs::remove_dir_all(p.parent().unwrap());
        }
    }

    /// A hit of the shop search and the store opened in another hour (lessMA's "Nord", hit on
    /// 16.10.2026 18:13, store read 17.10. 12:17): one store, but two sightings. The hit gets the
    /// merchant and map, the store's rows the title, and both stay: before, the store's rows went
    /// as the hit's pieces and the market kept only the day before.
    #[test]
    fn a_store_seen_hours_after_its_search_hit_keeps_its_rows() {
        let now = chrono::Utc::now().timestamp().div_euclid(3600) * 3600 + 1800;
        let hit = |item: &str, price: u64| Observation { shop: Some("Nord".into()), merchant: None, map: None, source: market::SEARCH.into(), seen_at: now - 18 * 3600, ..o(item, price, StoreKind::Vending, 18 * 3600) };
        let opened = |item: &str, price: u64| Observation { shop: None, merchant: Some("lessMA".into()), map: Some("Prontera Market Street".into()), seen_at: now - 60, ..o(item, price, StoreKind::Vending, 60) };
        let path = temp_db("link-hours");
        let mut db = Db::open(&path).unwrap();
        db.insert(INSTALL, &[hit("Elemental Converter (Earth)", 19_000), hit("Elemental Converter (Wind)", 19_000)], now).unwrap();
        let rep = db.insert(INSTALL, &[opened("Elemental Converter (Earth)", 19_000), opened("Elemental Converter (Wind)", 19_000), opened("Iron Ore", 1_750)], now).unwrap();
        assert_eq!((rep.accepted, rep.duplicates), (3, 0), "{rep:?}");
        let r: Vec<(String, String, String, i64)> = db
            .conn
            .prepare("SELECT item_key, shop, merchant, seen_at FROM obs ORDER BY item_key, seen_at")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(r.len(), 5, "{r:?}");
        assert!(r.iter().all(|x| x.1 == "Nord" && x.2 == "lessMA"), "{r:?}");
        assert_eq!(r.iter().filter(|x| x.3 == now - 60).count(), 3, "today's sightings stay: {r:?}");
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A store's title found by the shop search goes to every row of the merchant read at that
    /// look, in later uploads too; a title known for one merchant needs one piece in common with
    /// a later hit; without a piece in common, or with a title two merchants had, nothing moves.
    #[test]
    fn a_stores_title_reaches_all_its_rows() {
        let now = chrono::Utc::now().timestamp();
        let path = temp_db("titles");
        let mut db = Db::open(&path).unwrap();
        let opened = |merchant: &str, item: &str, price: u64, ago: i64| Observation {
            merchant: Some(merchant.into()),
            map: Some("Prontera Market Street".into()),
            pos: Some((152, 87)),
            seen_at: now - ago,
            ..o(item, price, StoreKind::Vending, ago)
        };
        let hit = |shop: &str, item: &str, price: u64, ago: i64| Observation { shop: Some(shop.into()), merchant: None, map: None, source: market::SEARCH.into(), seen_at: now - ago, ..o(item, price, StoreKind::Vending, ago) };
        let row = |db: &Db, item: &str, price: i64| -> Vec<(String, String, String, Option<i64>)> {
            db.conn
                .prepare("SELECT shop, merchant, source, pos_x FROM obs WHERE item_key = ?1 AND price = ?2 ORDER BY seen_at")
                .unwrap()
                .query_map(params![item.to_lowercase(), price], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        // One look at Seller_1's store, sent in two uploads (two scans), then two hits of its title.
        db.insert(INSTALL, &[opened("Seller_1", "Elunium", 95_000, 7200), opened("Seller_1", "Oridecon", 80_000, 7200)], now).unwrap();
        db.insert(INSTALL, &[opened("Seller_1", "Jellopy", 10, 7170), opened("Seller_1", "Phracon", 500, 7170)], now).unwrap();
        // Seller_2 sells a Jellopy for 10 too.
        db.insert(INSTALL, &[opened("Seller_2", "Jellopy", 10, 7000), opened("Seller_2", "Emperium", 9_000_000, 7000)], now).unwrap();
        db.insert(INSTALL, &[hit("Dungeon Stuff", "Elunium", 95_000, 3600), hit("Dungeon Stuff", "Oridecon", 80_000, 3600)], now).unwrap();
        // The hits came an hour after the look: a sighting of their own, with the merchant now.
        for item in ["Elunium", "Oridecon"] {
            assert_eq!(
                row(&db, item, if item == "Elunium" { 95_000 } else { 80_000 }),
                [("Dungeon Stuff".to_string(), "Seller_1".to_string(), SEARCH_AND_STORE.to_string(), Some(152)), ("Dungeon Stuff".to_string(), "Seller_1".to_string(), SEARCH_AND_STORE.to_string(), None)]
            );
        }
        assert_eq!(row(&db, "Phracon", 500), [("Dungeon Stuff".to_string(), "Seller_1".to_string(), String::new(), Some(152))], "the same look, another upload");
        assert!(row(&db, "Emperium", 9_000_000).iter().all(|r| r.0.is_empty()), "another merchant's store keeps no title");
        // A later hit of the title with one piece: Seller_1's Jellopy, not Seller_2's.
        let rep = db.insert(INSTALL, &[hit("Dungeon Stuff", "Jellopy", 10, 600)], now).unwrap();
        assert_eq!((rep.accepted, rep.duplicates), (1, 0), "the same piece, seen hours later");
        let j = row(&db, "Jellopy", 10);
        assert_eq!(j.len(), 3);
        assert!(j.contains(&("Dungeon Stuff".to_string(), "Seller_1".to_string(), SEARCH_AND_STORE.to_string(), Some(152))), "{j:?}");
        assert!(j.contains(&("Dungeon Stuff".to_string(), "Seller_1".to_string(), SEARCH_AND_STORE.to_string(), None)), "{j:?}");
        assert!(j.contains(&(String::new(), "Seller_2".to_string(), String::new(), Some(152))), "{j:?}");
        // A hit of the title with a piece the merchant did not have: stays a hit.
        db.insert(INSTALL, &[hit("Dungeon Stuff", "Steel", 24_000, 600)], now).unwrap();
        assert_eq!(row(&db, "Steel", 24_000), [("Dungeon Stuff".to_string(), String::new(), market::SEARCH.to_string(), None)]);
        // Seller_1 opened again hours later: no hit says what the store is called now.
        db.insert(INSTALL, &[opened("Seller_1", "Elunium", 96_000, 60)], now).unwrap();
        assert_eq!(row(&db, "Elunium", 96_000), [(String::new(), "Seller_1".to_string(), String::new(), Some(152))]);
        // One piece only, and the title known for nobody: nothing linked.
        db.insert(INSTALL, &[hit("Cheap Stuff", "Emperium", 9_000_000, 60)], now).unwrap();
        assert!(row(&db, "Emperium", 9_000_000).iter().any(|r| r.0 == "Cheap Stuff" && r.1.is_empty()));
        assert!(row(&db, "Emperium", 9_000_000).iter().any(|r| r.0.is_empty() && r.1 == "Seller_2"));
        drop(db);
        // A title two merchants had: one piece says nothing.
        let path2 = temp_db("titles2");
        let mut db = Db::open(&path2).unwrap();
        for (seller, ago) in [("Seller_1", 7200), ("Seller_2", 7100)] {
            db.insert(INSTALL, &[opened(seller, "Elunium", 95_000 + ago as u64, ago), opened(seller, "Oridecon", 80_000 + ago as u64, ago), opened(seller, "Jellopy", 10, ago)], now).unwrap();
            db.insert(INSTALL, &[hit("Cards", "Elunium", 95_000 + ago as u64, ago - 50), hit("Cards", "Oridecon", 80_000 + ago as u64, ago - 50)], now).unwrap();
        }
        db.insert(INSTALL, &[hit("Cards", "Jellopy", 10, 60)], now).unwrap();
        assert_eq!(row(&db, "Jellopy", 10).iter().filter(|r| r.2 == market::SEARCH).count(), 1, "{:?}", row(&db, "Jellopy", 10));
        drop(db);
        for p in [path, path2] {
            let _ = std::fs::remove_dir_all(p.parent().unwrap());
        }
    }

    /// Links made before the title went to the whole look: once at the start, the merchant's
    /// other rows of then get it and a hit with one piece of a known title is linked, with a copy
    /// of the database before. As in the database of 16.10.2026 (Alabasta, "Nordfeldshop b...").
    #[test]
    fn titles_of_earlier_links_reach_their_rows_once() {
        let now = chrono::Utc::now().timestamp();
        let path = temp_db("settle");
        drop(Db::open(&path).unwrap());
        {
            let c = Connection::open(&path).unwrap();
            let t = now - 3 * 3600;
            let add = |item: &str, price: i64, seen: i64, shop: &str, merchant: &str, map: &str, source: &str, received: i64| {
                c.execute(
                    "INSERT INTO obs (item, item_key, kind, price, amount, map, seen_at, hour, received_at, install, shop, merchant, source, checked)
                     VALUES (?1, ?2, 0, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1)",
                    params![item, item.to_lowercase(), price, map, seen, seen.div_euclid(3600), received, INSTALL, shop, merchant, source],
                )
                .unwrap();
                c.execute("INSERT OR IGNORE INTO items (item_key, item, count, last_seen) VALUES (?1, ?2, 1, ?3)", params![item.to_lowercase(), item, seen]).unwrap();
            };
            let street = "prontera market street";
            for (item, price) in [("Nordium Golem Card", 250_000), ("Pickaxe Boulder Dwarf Card", 750_000), ("Cannon Boulder Dwarf Card", 750_000)] {
                add(item, price, t, "Nordfeldshop b...", "Alabasta", street, SEARCH_AND_STORE, t + 60);
            }
            for (item, price, seen) in [("Peco Peco Card", 425_000, t), ("Advanced Boulder Dwarf Token", 950, t), ("+5 Hill Patrol Boots", 450_000, t + 12)] {
                add(item, price, seen, "", "Alabasta", street, "", t + 60);
            }
            // Alabasta read again two hours later, and the hit of the token since.
            add("Alligator Card", 550_000, t + 7200, "", "Alabasta", street, "", t + 7260);
            add("Advanced Boulder Dwarf Token", 950, now - 600, "Nordfeldshop b...", "", "", market::SEARCH, now - 590);
            c.execute_batch("PRAGMA user_version = 5;").unwrap();
        }
        let db = Db::open(&path).unwrap();
        let all: Vec<(String, String, String, String)> = db
            .conn
            .prepare("SELECT item, shop, merchant, source FROM obs ORDER BY item")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        let of = |item: &str| all.iter().find(|r| r.0 == item).map(|r| (r.1.as_str(), r.2.as_str(), r.3.as_str()));
        // The hit of the token came hours after the look: it stays, with the merchant.
        assert_eq!(all.len(), 8, "the hit is the token: {all:?}");
        assert_eq!(all.iter().filter(|r| r.0 == "Advanced Boulder Dwarf Token" && r.2 == "Alabasta" && r.3 == SEARCH_AND_STORE).count(), 2, "{all:?}");
        assert_eq!(of("Advanced Boulder Dwarf Token"), Some(("Nordfeldshop b...", "Alabasta", SEARCH_AND_STORE)));
        assert_eq!(of("Peco Peco Card"), Some(("Nordfeldshop b...", "Alabasta", "")));
        assert_eq!(of("+5 Hill Patrol Boots"), Some(("Nordfeldshop b...", "Alabasta", "")));
        assert_eq!(of("Alligator Card"), Some(("", "Alabasta", "")), "another look, nothing says the title");
        assert!(path.with_file_name("markt-vor-ladentitel.sqlite").exists());
        let version: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 10);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A store read again with another price for the same piece no longer offers it at the old
    /// one (Elunium's Baby Shark Card, 19,999,999 z on 16.10.2026, 11,499,999 z on 17.10.): two
    /// prices of one visit stay, as do a piece the last visit did not show, another merchant's
    /// store and a store of the shop search without a merchant.
    #[test]
    fn an_older_price_of_a_store_read_again_is_gone() {
        let path = temp_db("lastvisit");
        let mut db = Db::open(&path).unwrap();
        let now = chrono::Utc::now().timestamp();
        let at = |merchant: &str, item: &str, price: u64, ago: i64| Observation { merchant: Some(merchant.into()), seen_at: now - ago, ..o(item, price, StoreKind::Vending, ago) };
        let rows = [
            at("Elunium", "Baby Shark Card", 19_999_999, 22 * 3600),
            at("Elunium", "Baby Shark Card", 11_499_999, 13 * 3600),
            // Two stacks at two prices, read in one visit, and a price of the visit before.
            at("Vendingg", "Baby Shark Card", 12_000_000, 3 * 3600),
            at("Vendingg", "Baby Shark Card", 12_500_000, 3 * 3600 - 20),
            at("Vendingg", "Baby Shark Card", 13_000_000, 20 * 3600),
            // Another merchant's price stays, and a title of the shop search.
            at("Gold_Yellow", "Baby Shark Card", 8_250_000, 2 * 3600),
            Observation { shop: Some("BabyShark-This...".into()), merchant: None, source: market::SEARCH.into(), seen_at: now - 26 * 3600, ..o("Baby Shark Card", 19_999_999, StoreKind::Vending, 26 * 3600) },
        ];
        assert_eq!(db.insert(INSTALL, &rows, now).unwrap().accepted as usize, rows.len());
        let offers = db.offers("Baby Shark Card", 7, "", now, 60).unwrap().unwrap();
        let mut seen: Vec<(String, u64)> = offers.iter().map(|x| (format!("{}{}", x.merchant, x.shop), x.price)).collect();
        seen.sort();
        let want: Vec<(String, u64)> =
            [("BabyShark-This...", 19_999_999), ("Elunium", 11_499_999), ("Gold_Yellow", 8_250_000), ("Vendingg", 12_000_000), ("Vendingg", 12_500_000)].iter().map(|(s, p)| (s.to_string(), *p)).collect();
        assert_eq!(seen, want);
        // A piece of gear with other options than the one the last visit showed stays.
        let bow = |affixes: &[&str], price: u64, ago: i64| Observation { affixes: affixes.iter().map(|a| a.to_string()).collect(), ..at("Bow_Shop", "Gakkung Bow", price, ago) };
        let pieces = [bow(&["ATK +29"], 1_500_000, 600), bow(&["ATK +10"], 300_000, 5 * 3600), bow(&["ATK +29"], 1_900_000, 5 * 3600)];
        assert_eq!(db.insert(INSTALL, &pieces, now).unwrap().accepted, 3);
        let offers = db.offers("Gakkung Bow", 7, "", now, 60).unwrap().unwrap();
        let mut seen: Vec<u64> = offers.iter().map(|x| x.price).collect();
        seen.sort();
        assert_eq!(seen, [300_000, 1_500_000], "the ATK +29 bow costs 1,500,000 z now");
    }

    /// Where the store was read goes with its offers, from the upload to `/api/v1/offers`: in a
    /// database made before the place was kept, from trackers that send none, never for a hit of
    /// the shop search.
    #[test]
    fn where_the_store_was_read_goes_with_its_offers() {
        let options = opts("pos", "", Limits::default());
        let path = options.db.clone();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let now = chrono::Utc::now().timestamp();
        {
            // A database as up to 1.3.47: no place, an offer of before.
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE obs (id INTEGER PRIMARY KEY, item TEXT NOT NULL, item_key TEXT NOT NULL, kind INTEGER NOT NULL,
                    price INTEGER NOT NULL, amount INTEGER, map TEXT NOT NULL DEFAULT '', server TEXT NOT NULL DEFAULT '',
                    seen_at INTEGER NOT NULL, hour INTEGER NOT NULL, received_at INTEGER NOT NULL, install TEXT NOT NULL,
                    shop TEXT NOT NULL DEFAULT '', merchant TEXT NOT NULL DEFAULT '', affixes TEXT NOT NULL DEFAULT '',
                    cards TEXT NOT NULL DEFAULT '', source TEXT NOT NULL DEFAULT '', checked INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE items (item_key TEXT PRIMARY KEY, item TEXT NOT NULL, count INTEGER NOT NULL, last_seen INTEGER NOT NULL);
                 PRAGMA user_version = 5;",
            )
            .unwrap();
            c.execute(
                "INSERT INTO obs (item, item_key, kind, price, map, seen_at, hour, received_at, install, merchant) VALUES ('Oridecon', 'oridecon', 0, 80000, 'Prontera Market Street', ?1, ?2, ?1, 'x', 'Old_Seller')",
                params![now - 600, (now - 600).div_euclid(3600)],
            )
            .unwrap();
            c.execute("INSERT INTO items VALUES ('oridecon', 'Oridecon', 1, ?1)", params![now - 600]).unwrap();
        }
        let srv = Server::start(options).unwrap();
        let url = format!("http://{}", srv.addr());
        let at = |merchant: &str, pos: Option<(u16, u16)>| Observation { merchant: Some(merchant.into()), map: Some("Prontera Market Street".into()), pos, ..o("Oridecon", 75_000, StoreKind::Vending, 60) };
        let hit = Observation { shop: Some("Dungeon Stuff".into()), merchant: None, map: None, source: market::SEARCH.into(), pos: Some((150, 90)), ..o("Oridecon", 79_000, StoreKind::Vending, 60) };
        let r = upload(&url, None, INSTALL, vec![at("Seller_1", Some((152, 87))), at("Seller_2", None), at("Seller_3", Some((1000, 87))), hit]);
        assert_eq!(r.status, 200, "{}", r.body);
        // A tracker before the place was sent: the same JSON without it.
        let old = format!(r#"{{"install":"{INSTALL}","client":"1.3.47","observations":[{{"item":"Oridecon","price":70000,"kind":"vending","map":"Prontera Market Street","merchant":"Seller_4","seen_at":{}}}]}}"#, now - 30);
        let no_key: [(&str, &str); 0] = [];
        assert_eq!(market_net::post_json(&format!("{url}/api/v1/observations"), &no_key, old.as_bytes(), Duration::from_secs(5)).unwrap().status, 200);
        let body = get(&url, "/api/v1/offers?item=Oridecon&days=7").body;
        assert!(body.contains(r#""pos":[152,87]"#), "{body}");
        let offers: Vec<market::Offer> = serde_json::from_str::<serde_json::Value>(&body).map(|v| serde_json::from_value(v["offers"].clone()).unwrap()).unwrap();
        let place = |who: &str| offers.iter().find(|x| x.merchant == who || x.shop == who).map(|x| x.pos);
        assert_eq!(place("Seller_1"), Some(Some((152, 87))));
        assert_eq!(place("Seller_2"), Some(None), "none read");
        assert_eq!(place("Seller_3"), Some(None), "no place of the game: left out, the offer kept");
        assert_eq!(place("Seller_4"), Some(None), "an older tracker");
        assert_eq!(place("Old_Seller"), Some(None), "stored before");
        assert_eq!(place("Dungeon Stuff"), Some(None), "the shop search's store stands elsewhere");
        // The same row again within the hour: a place where none was kept, never another one.
        assert_eq!(upload(&url, None, INSTALL, vec![at("Seller_2", Some((160, 95))), at("Seller_1", Some((10, 10)))]).status, 200);
        let offers: Vec<market::Offer> = srv.shared.db.lock().unwrap().offers("Oridecon", 7, "", now, 60).unwrap().unwrap();
        let place = |who: &str| offers.iter().find(|x| x.merchant == who).and_then(|x| x.pos);
        assert_eq!((place("Seller_1"), place("Seller_2")), (Some((152, 87)), Some((160, 95))));
        srv.stop();
        // A search hit linked to the store opened later (within the hour: the middle of one) gets
        // the store's place.
        let now = now.div_euclid(3600) * 3600 + 1800;
        let path = temp_db("poslink");
        let mut db = Db::open(&path).unwrap();
        let hit = |item: &str, price: u64| Observation { shop: Some("Dungeon Stuff".into()), merchant: None, map: None, source: market::SEARCH.into(), seen_at: now - 300, ..o(item, price, StoreKind::Vending, 300) };
        let opened = |item: &str, price: u64| Observation { merchant: Some("Seller_1".into()), map: Some("Prontera Market Street".into()), pos: Some((152, 87)), seen_at: now - 60, ..o(item, price, StoreKind::Vending, 60) };
        db.insert(INSTALL, &[hit("Elunium", 95_000), hit("Oridecon", 80_000)], now).unwrap();
        assert_eq!(db.insert(INSTALL, &[opened("Elunium", 95_000), opened("Oridecon", 80_000)], now).unwrap().duplicates, 2);
        let linked = db.offers("Elunium", 7, "", now, 60).unwrap().unwrap();
        assert_eq!(linked.iter().map(|x| (x.shop.as_str(), x.merchant.as_str(), x.pos)).collect::<Vec<_>>(), [("Dungeon Stuff", "Seller_1", Some((152, 87)))]);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A piece of gear with a card is another entry of the search than without, and so is every
    /// piece with options of its own, each with its own price and offers; materials stay one
    /// entry. A tracker that does not ask for it gets the list as before.
    #[test]
    fn pieces_alike_are_entries_of_their_own() {
        let srv = Server::start(opts("variants", "", Limits::default())).unwrap();
        let url = format!("http://{}", srv.addr());
        const ARMOR: &str = "+9 Subjugation Team's Armor";
        let piece = |merchant: &str, cards: &[&str], affixes: &[&str], price: u64, ago: i64| Observation {
            merchant: Some(merchant.into()),
            cards: cards.iter().map(|c| c.to_string()).collect(),
            affixes: affixes.iter().map(|a| a.to_string()).collect(),
            ..o(ARMOR, price, StoreKind::Vending, ago)
        };
        let r = upload(
            &url,
            None,
            INSTALL,
            vec![
                piece("Seller_1", &["Pupa Card"], &[], 16_000_000, 300),
                piece("Seller_2", &[], &[], 9_000_000, 600),
                piece("Seller_3", &[], &[], 10_000_000, 900),
                piece("Seller_4", &[], &["Thief's Essence Lv.1"], 12_000_000, 1200),
                o("Elunium", 100_000, StoreKind::Vending, 60),
                Observation { merchant: Some("Seller_5".into()), ..o("Elunium", 120_000, StoreKind::Vending, 120) },
            ],
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let items = |q: &str| -> Vec<market::ItemHit> { serde_json::from_value(serde_json::from_str::<serde_json::Value>(&get(&url, q).body).unwrap()["items"].clone()).unwrap() };
        // As before: one entry per item, priced with the lowest of all four pieces (the median
        // up to 1.3.83: 11.000.000 z).
        let plain = items("/api/v1/items?q=subjugation");
        assert_eq!(plain.iter().map(|h| (h.item.as_str(), h.variant, h.price)).collect::<Vec<_>>(), [(ARMOR, false, Some(9_000_000))]);
        // Asked for: the armor with the Pupa Card, the plain ones and the piece with options
        // apart, newest first, each priced alone.
        let split = items("/api/v1/items?q=subjugation&variants=1");
        let got: Vec<(Vec<String>, Vec<String>, u64, Option<u64>)> = split.iter().map(|h| (h.cards.clone(), h.affixes.clone(), h.count, h.price)).collect();
        let strings = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            got,
            [
                (strings(&["Pupa Card"]), vec![], 1, Some(16_000_000)),
                (vec![], vec![], 2, Some(9_000_000)),
                (vec![], strings(&["Thief's Essence Lv.1"]), 1, Some(12_000_000)),
            ]
        );
        assert!(split.iter().all(|h| h.variant && h.item == ARMOR));
        // Materials stay one entry.
        let elu = items("/api/v1/items?q=elunium&variants=1");
        assert_eq!(elu.iter().map(|h| (h.variant, h.count, h.price)).collect::<Vec<_>>(), [(false, 2, Some(100_000))]);
        // The entry's prices, history and offers are its pieces' alone.
        let q = |path: &str, pick: &market::Pick| format!("{path}?{}", pick.query());
        let hard = market::Pick::of(&split[0]);
        assert_eq!(hard.name(), "+9 Hard Subjugation Team's Armor");
        let p: PriceInfo = serde_json::from_str(&get(&url, &q("/api/v1/prices", &hard)).body).unwrap();
        assert_eq!(p.vending.week.map(|s| (s.median, s.count)), Some((16_000_000, 1)));
        let offers: serde_json::Value = serde_json::from_str(&get(&url, &format!("{}&days=7", q("/api/v1/offers", &hard))).body).unwrap();
        assert_eq!(offers["offers"].as_array().unwrap().iter().map(|o| o["merchant"].as_str().unwrap()).collect::<Vec<_>>(), ["Seller_1"]);
        let bare = market::Pick::of(&split[1]);
        let offers: serde_json::Value = serde_json::from_str(&get(&url, &format!("{}&days=7", q("/api/v1/offers", &bare))).body).unwrap();
        let mut who: Vec<&str> = offers["offers"].as_array().unwrap().iter().map(|o| o["merchant"].as_str().unwrap()).collect();
        who.sort();
        assert_eq!(who, ["Seller_2", "Seller_3"], "no card, no options: those two alone");
        let h: market::History = serde_json::from_str(&get(&url, &format!("{}&days=7", q("/api/v1/history", &market::Pick::of(&split[2])))).body).unwrap();
        assert_eq!(h.days.iter().filter_map(|d| d.vending.as_ref()).map(|v| (v.median, v.count)).collect::<Vec<_>>(), [(12_000_000, 1)]);
        // Without `variant=1` all pieces, as for older trackers.
        let all: PriceInfo = serde_json::from_str(&get(&url, &format!("/api/v1/prices?item={}", market_net::enc(ARMOR))).body).unwrap();
        assert_eq!(all.vending.week.map(|s| s.count), Some(4));
        // The view "Nach Item": one entry per item as before, the armor saying it stands for the
        // three entries of the split list; a material has none.
        let grouped = items("/api/v1/items?q=subjugation&group=1");
        assert_eq!(grouped.iter().map(|h| (h.item.as_str(), h.variant, h.price, h.variant_count)).collect::<Vec<_>>(), [(ARMOR, false, Some(9_000_000), Some(3))]);
        assert_eq!(items("/api/v1/items?q=elunium&group=1").iter().map(|h| h.variant_count).collect::<Vec<_>>(), [None]);
        assert_eq!(items("/api/v1/items?q=subjugation").iter().map(|h| h.variant_count).collect::<Vec<_>>(), [None], "not asked for: not counted");
        // Of one kind of store: only the pieces such stores had in the 7 days.
        let r = upload(&url, None, INSTALL, vec![Observation { kind: StoreKind::Buying, ..piece("Buyer_1", &[], &["MDEF +2"], 5_000_000, 60) }]);
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(items("/api/v1/items?q=subjugation&group=1").iter().map(|h| h.variant_count).collect::<Vec<_>>(), [Some(4)]);
        assert_eq!(items("/api/v1/items?q=subjugation&group=1&kind=buying").iter().map(|h| h.variant_count).collect::<Vec<_>>(), [Some(1)]);
        assert_eq!(items("/api/v1/items?q=subjugation&group=1&kind=vending").iter().map(|h| h.variant_count).collect::<Vec<_>>(), [Some(3)]);
        // As many as the split list of that kind has.
        assert_eq!(items("/api/v1/items?q=subjugation&variants=1&kind=buying").len(), 1);
        assert_eq!(items("/api/v1/items?q=subjugation&variants=1&kind=vending").len(), 3);
        // The cards in any order are the same entry.
        assert_eq!(Variant::of("Pupa Card | Hydra Card", ""), Variant::of("Hydra Card | Pupa Card", ""));
        srv.stop();
    }

    /// Which affixes are enchantments goes with the offer as the tracker read it, with the pieces
    /// of two recorded item windows: a Nordfeld Soldier's Armor with "MHP +313", "DEF +17" (its
    /// middle option box) and "MSP +25" and empty slots (1015-1203086-w0_panel.png), a
    /// Subjugation Team's Ring with "INT +1" in a slot (1016-1016171-w0_panel.png). Rows of older
    /// trackers have nothing of it, and a list that is not the end of the affixes is not kept.
    #[test]
    fn enchantments_stay_apart_from_options() {
        let path = temp_db("enchants");
        let mut db = Db::open(&path).unwrap();
        let now = chrono::Utc::now().timestamp();
        const ARMOR: &str = "Nordfeld Soldier's Armor";
        const RING: &str = "Subjugation Team's Ring";
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let piece = |item: &str, merchant: &str, affixes: &[&str], enchants: Option<&[&str]>| Observation { merchant: Some(merchant.into()), affixes: s(affixes), enchants: enchants.map(s), seen_at: now - 60, ..o(item, 400_000, StoreKind::Vending, 60) };
        let armor = ["MHP +313", "DEF +17", "MSP +25"];
        let rep = db
            .insert(
                INSTALL,
                &[
                    piece(ARMOR, "Seller_1", &armor, Some(&[])),
                    piece(ARMOR, "Old_Tracker", &armor, None),
                    piece(ARMOR, "Wrong_List", &armor, Some(&["INT +1"])),
                    Observation { slots: Some(s(&["-", "-", "-", "INT +1"])), ..piece(RING, "Seller_2", &["INT +1"], Some(&["INT +1"])) },
                ],
                now,
            )
            .unwrap();
        assert_eq!(rep.accepted, 4);
        let offers = db.offers(ARMOR, 7, "", now, 60).unwrap().unwrap();
        let of = |who: &str| offers.iter().find(|x| x.merchant == who).unwrap().clone();
        assert_eq!(of("Seller_1").enchants, Some(vec![]), "the three options, no enchantment");
        assert_eq!(market::options_and_enchants(&of("Seller_1").affixes, of("Seller_1").enchants.as_deref()), Some((armor.to_vec(), vec![])));
        assert_eq!(of("Old_Tracker").enchants, None, "not known");
        assert_eq!(market::options_and_enchants(&of("Old_Tracker").affixes, None), None, "and not guessed");
        assert_eq!(of("Wrong_List").enchants, None, "not the end of its affixes: not kept");
        let ring = db.offers(RING, 7, "", now, 60).unwrap().unwrap();
        assert_eq!(ring[0].enchants, Some(s(&["INT +1"])));
        assert_eq!(ring[0].slots, Some(s(&["-", "-", "-", "INT +1"])), "the enchantment in the fourth slot, as read");
        // Slots that do not hold the enchantments read are not kept.
        let wrong = Observation { slots: Some(s(&["INT +1", "-", "-", "-", "-"])), merchant: Some("Seller_3".into()), ..piece(RING, "x", &["INT +1"], Some(&["INT +1"])) };
        let other = Observation { slots: Some(s(&["-", "LUK +1", "-", "-"])), merchant: Some("Seller_4".into()), ..piece(RING, "x", &["INT +1"], Some(&["INT +1"])) };
        db.insert(INSTALL, &[wrong, other], now).unwrap();
        let ring = db.offers(RING, 7, "", now, 60).unwrap().unwrap();
        assert!(ring.iter().filter(|x| x.merchant != "Seller_2").all(|x| x.slots.is_none()), "{ring:?}");
        // The old tracker's row seen again in the hour by a new one: now known.
        db.insert(INSTALL, &[piece(ARMOR, "Old_Tracker", &armor, Some(&[]))], now).unwrap();
        let offers = db.offers(ARMOR, 7, "", now, 60).unwrap().unwrap();
        assert_eq!(offers.iter().find(|x| x.merchant == "Old_Tracker").unwrap().enchants, Some(vec![]));
        // The search by options finds options and enchantments, and says which is which.
        let found = db.affix_search("int +1", "", 30, "", now, 60).unwrap();
        assert!(found.len() == 3 && found.iter().all(|x| x.item == RING && x.enchants == Some(s(&["INT +1"]))), "{found:?}");
        assert_eq!(db.affix_search("def +17", "", 30, "", now, 60).unwrap().len(), 3);
        // The search's entries know it too.
        let hits = db.variants(db.search("subjugation team's ring", 20).unwrap(), now, 20).unwrap();
        assert_eq!(hits.iter().map(|h| h.enchants.clone()).collect::<Vec<_>>(), [Some(s(&["INT +1"]))]);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Maps under their full names: sent cut or misread, and stored so by an older version.
    #[test]
    fn maps_under_their_full_names() {
        let path = temp_db("mapnames");
        let now = chrono::Utc::now().timestamp();
        {
            let mut db = Db::open(&path).unwrap();
            let at = |map: &str, price: u64| Observation { map: Some(map.into()), seen_at: now - 60, ..o("Elunium", price, StoreKind::Vending, 60) };
            assert_eq!(db.insert(INSTALL, &[at("Wrontera Market", 100_000), at("Prontera Market S", 110_000), at("Morroc the Deser", 120_000)], now).unwrap().accepted, 3);
            let maps: Vec<String> = db.conn.prepare("SELECT DISTINCT map FROM obs ORDER BY map").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
            assert_eq!(maps, ["morroc, the desert city", "prontera market street"]);
            // As an older version kept it.
            db.conn.execute("UPDATE obs SET map = 'northern cave lu' WHERE price = 120000", []).unwrap();
        }
        let db = Db::open(&path).unwrap();
        let maps: Vec<String> = db.conn.prepare("SELECT DISTINCT map FROM obs ORDER BY map").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(maps, ["northern cave luanda", "prontera market street"]);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Only maps of the game are kept: a German client's name goes under the English one, a read
    /// that is no map or fits several is refused, with the tracker's version in the log. Such
    /// names kept by an older version are renamed or go, after a copy of the database.
    #[test]
    fn only_maps_of_the_game() {
        let path = temp_db("realmaps");
        let dir = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        // A log begun before the column of the version.
        std::fs::write(dir.join(REFUSED_FILE), format!("{REFUSED_HEAD_OLD}2026-10-16 01:11:48;cbedea42;Preis;Pupa Card;Verkauf;480000;;Picotto;keine Map\r\n")).unwrap();
        let now = chrono::Utc::now().timestamp();
        let maps = |db: &Db, sql: &str| -> Vec<String> { db.conn.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect() };
        let key = |name: &str| crate::mapshare::char_key("s", name);
        {
            let mut db = Db::open(&path).unwrap();
            let at = |map: &str, price: u64| Observation { map: Some(map.into()), seen_at: now - 60, ..o("Elunium", price, StoreKind::Vending, 60) };
            let rep = db.insert_from(INSTALL, "1.3.12", &[at("Sograt-W ste", 100_000), at("Proht a Market S", 110_000), at("Nordfeld Cave", 120_000)], now).unwrap();
            assert_eq!((rep.accepted, rep.rejected), (1, 2));
            assert_eq!(maps(&db, "SELECT DISTINCT map FROM obs"), ["sograt desert"]);
            let log = std::fs::read_to_string(dir.join(REFUSED_FILE)).unwrap();
            assert!(log.starts_with(&format!("{REFUSED_HEAD}2026-10-16 01:11:48;cbedea42;")), "{log}");
            assert!(log.contains(";Proht a Market S;Annex;keine Map des Spiels;1.3.12\r\n") && log.contains(";Nordfeld Cave;Annex;keine Map des Spiels;1.3.12\r\n"), "{log}");
            let pieces = [piece("Nordfeld-H hle 2", "anna", 1.0, &[("Jellopy", 10)], 60, false), piece("Nordfeld-H hle", "bert", 1.0, &[("Jellopy", 10)], 60, false)];
            let rep = db.insert_hunts_from(INSTALL, "1.3.12", None, &pieces, now).unwrap();
            assert_eq!((rep.accepted, rep.rejected), (1, 1));
            assert_eq!(maps(&db, "SELECT map FROM hunts"), ["Nordfeld Cave 2F"]);
            assert!(std::fs::read_to_string(dir.join(REFUSED_FILE)).unwrap().contains(";Map-Stück;;;;Nordfeld-H hle;;keine Map des Spiels;1.3.12\r\n"));
            // As an older version kept them: under the name read.
            assert_eq!(db.insert(INSTALL, &[at("Prontera Market Street", 130_000), at("Prontera Market Street", 140_000)], now).unwrap().accepted, 2);
            let more = [piece("Sograt Desert", "carl", 1.0, &[("Jellopy", 10)], 60, false), piece("Nordfeld Cave 1F", "bert", 1.0, &[("Jellopy", 10)], 60, false), piece("Prontera Field", "dora", 1.0, &[("Jellopy", 10)], 60, false)];
            assert_eq!(db.insert_hunts(INSTALL, None, &more, now).unwrap().accepted, 3);
            db.conn
                .execute_batch(&format!(
                    "UPDATE obs SET map = 'proht a market s' WHERE price = 130000;
                     UPDATE obs SET map = 'sograt-w ste' WHERE price = 140000;
                     UPDATE hunts SET map = 'Sograt-W ste', map_key = 'sograt-w ste' WHERE char_key = '{}';
                     UPDATE hunts SET map = 'Nordfeld-H hle', map_key = 'nordfeld-h hle' WHERE char_key = '{}';
                     UPDATE hunts SET map = 'Nordfeld Cave', map_key = 'nordfeld cave' WHERE char_key = '{}';",
                    key("carl"),
                    key("bert"),
                    key("dora")
                ))
                .unwrap();
            assert_eq!(db.conn.query_row("SELECT COUNT(*) FROM hunt_items", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(maps(&db, "SELECT map FROM obs ORDER BY price"), ["sograt desert", "sograt desert"], "the German name renamed, the misread gone");
        assert_eq!(maps(&db, "SELECT map || '/' || map_key FROM hunts ORDER BY map"), ["Nordfeld Cave 2F/nordfeld cave 2f", "Sograt Desert/sograt desert"]);
        assert_eq!(db.conn.query_row("SELECT COUNT(*) FROM hunt_items", [], |r| r.get::<_, i64>(0)).unwrap(), 2, "the items of the pieces gone go too");
        let backup = dir.join(format!("markt-vor-mapnamen-{}.sqlite", chrono::Local::now().format("%Y-%m-%d")));
        let copy = Connection::open(&backup).unwrap();
        assert_eq!(copy.query_row("SELECT COUNT(*) FROM obs", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
        assert_eq!(copy.query_row("SELECT COUNT(*) FROM hunts", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
        drop(copy);
        let report = std::fs::read_to_string(dir.join(MAP_NAMES_REPORT)).unwrap();
        for line in ["Preise;proht a market s;1;herausgenommen", "Preise;sograt-w ste;1;sograt desert", "Map-Stücke;Sograt-W ste;1;Sograt Desert", "Map-Stücke;Nordfeld-H hle;1;herausgenommen", "Map-Stücke;Nordfeld Cave;1;herausgenommen"] {
            assert!(report.contains(line), "{line}: {report}");
        }
        drop(db);
        drop(Db::open(&path).unwrap());
        assert_eq!(std::fs::read_to_string(dir.join(MAP_NAMES_REPORT)).unwrap(), report, "opening again changes nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Another player's character farmed Mantis and Hunter Fly for three hours on 16.10.2026 with
    /// its box at "Al De Baran, the Border City", another one killed for an hour in "Comodo, the
    /// Beach Town" without loot. Coming in, such pieces go under the map their loot names, or not
    /// at all; kept by an older version, they move or go at the next start, after a copy.
    #[test]
    fn hunting_put_on_a_town_goes_where_its_loot_was() {
        const ALDE: &str = "Al De Baran, the Border City";
        let path = temp_db("lootmaps");
        let dir = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        let now = chrono::Utc::now().timestamp();
        let maps = |db: &Db| -> Vec<String> { db.conn.prepare("SELECT map || '/' || map_key FROM hunts ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect() };
        let mantis = [("Mantis Scythe", 36), ("Solid Shell", 18), ("Scell", 6), ("Zargon", 3), ("Dagger", 1)];
        let quarter = |map: &str, who: &str, items: &[(&str, u64)]| Piece { kills: 112, ..piece(map, who, 0.25, items, 67, false) };
        {
            let mut db = Db::open(&path).unwrap();
            let pieces = [quarter(ALDE, "anna", &mantis), quarter("Comodo, the Beach Town", "bert", &[]), quarter("Nordfeld Cave 2F", "carl", &[("Jellopy", 10)])];
            let rep = db.insert_hunts_from(INSTALL, "1.3.94", None, &pieces, now).unwrap();
            assert_eq!((rep.accepted, rep.rejected), (2, 1));
            assert_eq!(maps(&db), ["Mt. Mjolnir Northern Foot/mt. mjolnir northern foot", "Nordfeld Cave 2F/nordfeld cave 2f"]);
            let log = std::fs::read_to_string(dir.join(REFUSED_FILE)).unwrap();
            assert!(log.contains(";Map-Stück;;;;Comodo, the Beach Town;;Stadt ohne Monster, der Loot nennt keine Map;1.3.94\r\n"), "{log}");
            // As a server up to 1.3.107 kept them: under the town.
            let more = [quarter("Prontera Field", "bert", &[])];
            assert_eq!(db.insert_hunts(INSTALL, None, &more, now).unwrap().accepted, 1);
            db.conn
                .execute_batch(&format!(
                    "UPDATE hunts SET map = '{ALDE}', map_key = lower('{ALDE}') WHERE map = 'Mt. Mjolnir Northern Foot';
                     UPDATE hunts SET map = 'Comodo, the Beach Town', map_key = 'comodo, the beach town' WHERE map = 'Prontera Field';"
                ))
                .unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(maps(&db), ["Mt. Mjolnir Northern Foot/mt. mjolnir northern foot", "Nordfeld Cave 2F/nordfeld cave 2f"]);
        let items: i64 = db.conn.query_row("SELECT COUNT(*) FROM hunt_items", [], |r| r.get(0)).unwrap();
        assert_eq!(items, 6, "the Mantis piece's five items and the Jellopy");
        let backup = dir.join(format!("markt-vor-lootmaps-{}.sqlite", chrono::Local::now().format("%Y-%m-%d")));
        let copy = Connection::open(&backup).unwrap();
        assert_eq!(copy.query_row("SELECT COUNT(*) FROM hunts", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
        drop(copy);
        let report = std::fs::read_to_string(dir.join(MAP_NAMES_REPORT)).unwrap();
        for line in [format!("Map-Stücke (Loot);{ALDE};1;Mt. Mjolnir Northern Foot"), "Map-Stücke (Loot);Comodo, the Beach Town;1;herausgenommen".to_string()] {
            assert!(report.contains(&line), "{line}: {report}");
        }
        drop(db);
        drop(Db::open(&path).unwrap());
        assert_eq!(std::fs::read_to_string(dir.join(MAP_NAMES_REPORT)).unwrap(), report, "opening again changes nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_taken_port_is_reported() {
        let first = Server::start(opts("port1", "", Limits::default())).unwrap();
        let mut second = opts("port2", "", Limits::default());
        second.bind = first.addr().to_string();
        let err = Server::start(second).err().unwrap();
        assert!(err.contains("lässt sich nicht öffnen"), "{}", err);
        first.stop();
    }

    fn piece(map: &str, key: &str, hours: f64, items: &[(&str, u64)], level: u32, party: bool) -> Piece {
        let now = chrono::Utc::now().timestamp();
        let secs = hours * 3600.0;
        Piece {
            map: map.into(),
            char_key: crate::mapshare::char_key("s", key),
            level: Some(level),
            class: None,
            party,
            from: now - secs as i64 - 60,
            to: now - 60,
            loot_secs: secs,
            items: items.iter().map(|(i, n)| (i.to_string(), *n)).collect(),
            weight_secs: secs,
            weight_gain: 1000.0 * hours,
            exp_secs: secs,
            base_exp: 2_000_000.0 * hours,
            kill_secs: secs,
            kills: (400.0 * hours) as u64,
        }
    }

    fn upload_maps(url: &str, key: Option<&str>, install: &str, pieces: Vec<Piece>) -> market_net::Reply {
        let body = serde_json::to_vec(&MapUpload { install: install.into(), client: "test".into(), server: None, pieces, stretches: Vec::new() }).unwrap();
        let headers: Vec<(&str, &str)> = key.map(|k| vec![("X-Market-Key", k)]).unwrap_or_default();
        market_net::post_json(&format!("{}/api/v1/maps", url), &headers, &body, Duration::from_secs(5)).unwrap()
    }

    #[test]
    fn map_values_make_a_ranking() {
        let srv = Server::start(opts("maps", "geheim", Limits::default())).unwrap();
        let url = format!("http://{}", srv.addr());
        // Elunium goes for 100k in the stores; the NPC pays far less.
        assert_eq!(upload(&url, Some("geheim"), INSTALL, vec![o("Elunium", 100_000, StoreKind::Vending, 600)]).status, 200);
        let field = "Prontera Field";
        let mut bad_key = piece(field, "x", 0.5, &[], 50, false);
        bad_key.char_key = "Khabib".into();
        let mut future = piece(field, "y", 0.5, &[], 50, false);
        future.to += 7200;
        let mut wild = piece("Nordfeld Cave 2F", "z", 0.5, &[("Jellopy", 10), ("Erfundenes Item", 3)], 70, false);
        wild.kills = 1_000_000;
        // Their classes: one the game has, one it has not (kept without).
        let class = |p: Piece, c: &str| Piece { class: Some(c.into()), ..p };
        let batch = vec![
            class(piece(field, "anna", 1.0, &[("Jellopy", 300), ("Elunium", 1)], 50, false), "Priest"),
            class(piece(field, "bert", 2.0, &[("Jellopy", 1200)], 60, false), "Hacker"),
            piece("Nordfeld Cave 2F", "anna", 1.0, &[("Jellopy", 50)], 50, true),
            bad_key,
            future,
            piece("<script>", "x", 1.0, &[], 50, false),
            wild,
        ];
        assert_eq!(upload_maps(&url, None, INSTALL, batch.clone()).status, 401);
        let r = upload_maps(&url, Some("geheim"), INSTALL, batch.clone());
        assert_eq!(r.status, 200, "{}", r.body);
        let rep: UploadReply = serde_json::from_str(&r.body).unwrap();
        assert_eq!((rep.accepted, rep.duplicates, rep.rejected), (4, 0, 3));
        // Sent again (the answer got lost): kept once.
        let rep: UploadReply = serde_json::from_str(&upload_maps(&url, Some("geheim"), INSTALL, batch[..3].to_vec()).body).unwrap();
        assert_eq!((rep.accepted, rep.duplicates), (0, 3));
        // A second player on the field.
        let rep: UploadReply = serde_json::from_str(&upload_maps(&url, Some("geheim"), "another-install-0001", vec![class(piece(field, "anna", 1.0, &[("Jellopy", 600)], 80, false), "Sage")]).body).unwrap();
        assert_eq!(rep.accepted, 1);

        let jellopy = Prices::embedded().exact("Jellopy").unwrap().1 as f64;
        let elunium = Prices::embedded().exact("Elunium").unwrap().1 as f64;
        let r: RankingReply = serde_json::from_str(&get(&url, "/api/v1/maps").body).unwrap();
        assert_eq!(r.days, 30);
        let names: Vec<&str> = r.maps.iter().map(|m| m.map.as_str()).collect();
        assert_eq!(names, [field, "Nordfeld Cave 2F"]);
        let f = &r.maps[0];
        assert_eq!((f.chars, f.players, f.level), (3, 2, Some(60)));
        assert!((f.hours - 4.0).abs() < 1e-6);
        // Per character and hour: anna 300 Jellopy + 1 Elunium, bert 600, the other anna 600.
        let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() < 1e-3 * b.max(1.0));
        assert!(near(f.zeny_npc_per_h, 600.0 * jellopy), "{:?}", f.zeny_npc_per_h);
        assert!(near(f.zeny_market_per_h, 600.0 * jellopy), "{:?}", f.zeny_market_per_h);
        assert!(near(f.exp_per_h, 2_000_000.0) && near(f.kills_per_h, 400.0) && near(f.weight_per_h, 1000.0));
        // Every character behind them with level and class, the most Zeny first: anna with the
        // Elunium at its market price.
        let points: Vec<(Option<u32>, Option<&str>)> = f.points.iter().map(|p| (p.level, p.class.as_deref())).collect();
        assert_eq!(points[0], (Some(50), Some("Priest")));
        assert!(near(f.points[0].zeny_per_h, 300.0 * jellopy + 100_000.0), "{:?}", f.points[0].zeny_per_h);
        let mut rest = points[1..].to_vec();
        rest.sort();
        assert_eq!(rest, [(Some(60), None), (Some(80), Some("Sage"))]);
        assert!(f.points.iter().all(|p| !p.party && near(p.exp_per_h, 2_000_000.0)));
        // The cave: kills that cannot be left out, the made-up item too.
        let cave = &r.maps[1];
        assert_eq!(cave.chars, 2);
        assert!(near(cave.kills_per_h, 400.0), "{:?}", cave.kills_per_h);
        assert_eq!(cave.points.iter().filter(|p| p.party).count(), 1, "anna shared EXP there");

        // Only characters on their own, and a level range.
        let solo: RankingReply = serde_json::from_str(&get(&url, "/api/v1/maps?solo=1").body).unwrap();
        assert_eq!(solo.maps.iter().find(|m| m.map == "Nordfeld Cave 2F").map(|m| m.chars), Some(1));
        let low: RankingReply = serde_json::from_str(&get(&url, "/api/v1/maps?level_max=55").body).unwrap();
        assert_eq!(low.maps.iter().find(|m| m.map == field).map(|m| m.chars), Some(1));

        let d: MapDetail = serde_json::from_str(&get(&url, "/api/v1/maps/detail?map=prontera%20field").body).unwrap();
        assert_eq!(d.rank.map, field);
        assert_eq!(d.rank.points, f.points);
        let items: Vec<&str> = d.items.iter().map(|i| i.item.as_str()).collect();
        assert_eq!(items, ["Elunium", "Jellopy"], "the market price puts Elunium first");
        assert_eq!(d.items[1].amount, 2100);
        assert!((d.items[1].per_h - 525.0).abs() < 1e-6);
        assert_eq!(d.items[0].market, Some(100_000));
        assert!(elunium < 100_000.0);

        // Asked with the settings of a "Zeny" page with market prices off and Overcharge on: all
        // loot at NPC prices +24 %, the Elunium too; the market price still comes along.
        let npc: RankingReply = serde_json::from_str(&get(&url, "/api/v1/maps?market=0&oc=1").body).unwrap();
        let g = npc.maps.iter().find(|m| m.map == field).unwrap();
        assert!(near(g.zeny_market_per_h, 600.0 * jellopy * 1.24), "{:?}", g.zeny_market_per_h);
        assert!(near(g.zeny_npc_per_h, 600.0 * jellopy));
        let anna = g.points.iter().find(|p| p.class.as_deref() == Some("Priest")).unwrap();
        assert!(near(anna.zeny_per_h, (300.0 * jellopy + elunium) * 1.24), "{:?}", anna.zeny_per_h);
        let d: MapDetail = serde_json::from_str(&get(&url, "/api/v1/maps/detail?map=prontera%20field&market=0&oc=1").body).unwrap();
        let elu = d.items.iter().find(|i| i.item == "Elunium").unwrap();
        assert_eq!(elu.market, Some(100_000));
        assert!((elu.zeny_per_h - (elunium * 1.24).floor() / 4.0).abs() < 1.0, "{}", elu.zeny_per_h);
        // An own price counts first, whatever the case of the name: Jellopy at 1000 each.
        let own = format!("/api/v1/maps?market=1&oc=1&own={}", market_net::enc(r#"{"jellopy":1000}"#));
        let mine: RankingReply = serde_json::from_str(&get(&url, &own).body).unwrap();
        let g = mine.maps.iter().find(|m| m.map == field).unwrap();
        // anna 300 Jellopy + the Elunium at its market price, bert and the other anna 600 Jellopy.
        assert!(near(g.zeny_market_per_h, 600_000.0), "{:?}", g.zeny_market_per_h);
        assert!(near(g.points.iter().find(|p| p.class.as_deref() == Some("Priest")).unwrap().zeny_per_h, 400_000.0));
        let d: MapDetail = serde_json::from_str(&get(&url, &format!("/api/v1/maps/detail?map=prontera%20field&{}", own.split_once('?').unwrap().1)).body).unwrap();
        assert_eq!(d.items[0].item, "Jellopy");
        assert!((d.items[0].zeny_per_h - 525_000.0).abs() < 1.0, "{}", d.items[0].zeny_per_h);
        assert_eq!(get(&url, "/api/v1/maps/detail?map=Nirgendwo").status, 404);
        assert_eq!(get(&url, "/api/v1/maps/detail").status, 400);
        let health: serde_json::Value = serde_json::from_str(&get(&url, "/api/v1/health").body).unwrap();
        assert_eq!(health["map_pieces"], 5);
        srv.stop();
    }

    #[test]
    fn the_tracker_sends_map_values_only_when_shared() {
        let o = opts("worker_maps", "k", Limits::default());
        let db_path = o.db.clone();
        let srv = Server::start(o).unwrap();
        let url = format!("http://{}", srv.addr());
        let dir = std::env::temp_dir().join(format!("grindwatch_market_worker_maps_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = crate::config::MarketConfig { server_url: url.clone(), upload_key: "k".into(), share_maps: false, ..Default::default() };
        let mut w = market::Worker::new(cfg.clone(), None, dir.clone());
        let p = |name: &str| (name.to_string(), Piece { char_key: String::new(), ..piece("Prontera Field", "x", 0.5, &[("Jellopy", 50)], 60, false) });
        w.command(market::Cmd::MapPieces(vec![p("Khabib")]));
        assert_eq!(w.maps_pending(), 0, "switched off: dropped");
        let secret = w.state().lock().unwrap().cfg.map_secret.clone();
        assert!(!secret.is_empty());
        let shared = crate::config::MarketConfig { share_maps: true, map_secret: String::new(), ..w.state().lock().unwrap().cfg.clone() };
        w.command(market::Cmd::Config(shared));
        w.command(market::Cmd::MapPieces(vec![p("Khabib"), p("OnlySage")]));
        assert_eq!(w.maps_pending(), 2);
        w.upload_maps(&url);
        assert_eq!(w.maps_pending(), 0);
        let st = w.state();
        assert!(matches!(st.lock().unwrap().maps_upload, Some((_, Ok(2)))));
        assert_eq!(st.lock().unwrap().cfg.map_secret, secret, "the secret stays");
        // No names on the server, only the keys.
        let c = Connection::open(&db_path).unwrap();
        let keys: Vec<String> = c.prepare("SELECT char_key FROM hunts ORDER BY char_key").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        let mut want = vec![crate::mapshare::char_key(&secret, "Khabib"), crate::mapshare::char_key(&secret, "OnlySage")];
        want.sort();
        assert_eq!(keys, want);
        let dump: String = c.prepare("SELECT * FROM hunts").unwrap().query_map([], |r| Ok(format!("{:?}", (r.get::<_, String>(1)?, r.get::<_, String>(2)?)))).unwrap().map(|r| r.unwrap()).collect();
        assert!(!dump.contains("Khabib") && !dump.contains("OnlySage"));
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spans of the EXP bar go with the map values: only while they are shared, under the
    /// character's key, each stored once; what cannot be a span of a bar stays out.
    #[test]
    fn the_tracker_sends_spans_of_the_exp_bar_with_the_map_values() {
        let o = opts("worker_stretches", "k", Limits::default());
        let db_path = o.db.clone();
        let srv = Server::start(o).unwrap();
        let url = format!("http://{}", srv.addr());
        let dir = std::env::temp_dir().join(format!("grindwatch_market_worker_stretches_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = crate::config::MarketConfig { server_url: url.clone(), upload_key: "k".into(), share_maps: false, ..Default::default() };
        let mut w = market::Worker::new(cfg, None, dir.clone());
        let now = chrono::Utc::now().timestamp();
        // Holycashcow at 69 from pixel 200 to 210 of 421 with 13.5 M EXP of lines; one with the
        // pixels backwards; Fiese_Hexe at 67.
        let span = |level, from_px, to_px, lines: f64| crate::needbook::Span { level, len: 421, from_px, to_px, lines, from_t: 1000.0, to_t: 1600.0 };
        let stretches = || {
            vec![
                ("Holycashcow".to_string(), mapshare::Stretch::of(&span(69, 200, 210, 13_500_000.0), 1700.0, now)),
                ("Holycashcow".to_string(), mapshare::Stretch::of(&span(69, 210, 205, 1_000.0), 1700.0, now)),
                ("Fiese_Hexe".to_string(), mapshare::Stretch::of(&span(67, 40, 52, 11_300_000.0), 1700.0, now)),
            ]
        };
        w.command(market::Cmd::ExpStretches(stretches()));
        assert_eq!(w.stretches_pending(), 0, "nicht geteilt: verworfen");
        let shared = crate::config::MarketConfig { share_maps: true, map_secret: String::new(), ..w.state().lock().unwrap().cfg.clone() };
        w.command(market::Cmd::Config(shared));
        let secret = w.state().lock().unwrap().cfg.map_secret.clone();
        w.command(market::Cmd::ExpStretches(stretches()));
        assert_eq!((w.stretches_pending(), w.maps_pending()), (3, 0));
        w.upload_maps(&url);
        assert_eq!(w.stretches_pending(), 0, "gesendet, auch ohne Map-Stücke");
        // The same again (the answer got lost): nothing twice.
        w.command(market::Cmd::ExpStretches(stretches()));
        w.upload_maps(&url);
        let c = Connection::open(&db_path).unwrap();
        let rows: Vec<(String, u32, u32, u32, u32, f64, i64, i64)> = c
            .prepare("SELECT char_key, level, len, from_px, to_px, lines, from_at, to_at FROM exp_stretches ORDER BY level")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                (mapshare::char_key(&secret, "Fiese_Hexe"), 67, 421, 40, 52, 11_300_000.0, now - 700, now - 100),
                (mapshare::char_key(&secret, "Holycashcow"), 69, 421, 200, 210, 13_500_000.0, now - 700, now - 100),
            ]
        );
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The engine hands a report of an unreadable name to the market worker without an
    /// installation id; the worker fills it in and sends it with the key at its next tick.
    #[test]
    fn the_tracker_sends_a_name_report() {
        let o = opts("worker_namereport", "k", Limits::default());
        let reports = o.db.parent().unwrap().join(crate::namereport::DIR);
        ask(&o.db, "alle");
        let srv = Server::start(o).unwrap();
        let url = format!("http://{}", srv.addr());
        let dir = std::env::temp_dir().join(format!("grindwatch_market_worker_namereport_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = crate::config::MarketConfig { server_url: url, upload_key: "k".into(), ..Default::default() };
        let mut w = market::Worker::new(cfg, None, dir.clone());
        w.set_asked(|| true);
        let install = w.state().lock().unwrap().cfg.install_id.clone();
        let img = crate::imageops::Rgba { w: 640, h: 48, data: vec![30; 640 * 48 * 4] };
        let png = crate::imageops::png_bytes_rgba(img.w, img.h, &img.data).unwrap();
        w.command(market::Cmd::NameReport(crate::namereport::NameReport::new((1024, 768), "zeile", &["Zeile über der HP-Leiste: keine Zeile".to_string()], &png)));
        w.tick();
        let txt: Vec<String> = std::fs::read_dir(&reports).unwrap().flatten().map(|e| e.path().to_string_lossy().to_string()).filter(|p| p.ends_with(".txt")).collect();
        assert_eq!(txt.len(), 1);
        let text = std::fs::read_to_string(&txt[0]).unwrap();
        assert!(text.contains(&format!("Installation: {install}")) && text.contains("Zeile über der HP-Leiste"), "{text}");
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The diagnostic reports are on unless the player switches them off (also in a settings
    /// file of an older tracker without the setting). Off, a report the engine hands over never
    /// reaches the server, and the pictures waiting in the queue go, at once and at the next
    /// start, so nothing made before goes later.
    #[test]
    fn switched_off_the_tracker_sends_no_diagnostics() {
        let old: crate::config::MarketConfig = serde_json::from_str(r#"{"server_url":"http://127.0.0.1:9","share_maps":false}"#).unwrap();
        assert!(old.diagnostics, "on unless switched off");
        let o = opts("worker_diag_off", "k", Limits::default());
        let names = o.db.parent().unwrap().join(crate::namereport::DIR);
        // Asked by the server: only the player's switch holds them back.
        ask(&o.db, "alle");
        let srv = Server::start(o).unwrap();
        let dir = std::env::temp_dir().join(format!("grindwatch_market_worker_diag_off_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let picture = || {
            let r = crate::diagreport::DiagReport::new(crate::diagreport::REASON_DAY, 1, (640, 480), &["Char: Tester".to_string()]);
            crate::diagreport::queue(&dir, r, None, chrono::Local::now()).unwrap();
        };
        picture();
        let cfg = crate::config::MarketConfig { server_url: format!("http://{}", srv.addr()), upload_key: "k".into(), ..Default::default() };
        let mut w = market::Worker::new(cfg, None, dir.clone());
        w.set_asked(|| true);
        assert_eq!(crate::diagreport::queued(&dir).len(), 1, "on: the picture waits for the server");
        let off = crate::config::MarketConfig { diagnostics: false, ..w.state().lock().unwrap().cfg.clone() };
        w.command(market::Cmd::Config(off.clone()));
        assert!(!w.state().lock().unwrap().cfg.diagnostics);
        assert!(crate::diagreport::queued(&dir).is_empty(), "switched off: the waiting picture is gone");
        let png = crate::imageops::png_bytes_rgba(64, 8, &[30; 64 * 8 * 4]).unwrap();
        w.command(market::Cmd::NameReport(crate::namereport::NameReport::new((1024, 768), "zeile", &["Zeile über der HP-Leiste: keine Zeile".to_string()], &png)));
        w.tick();
        let sent = std::fs::read_dir(&names).map(|d| d.count()).unwrap_or(0);
        assert_eq!(sent, 0, "no name report reaches the server");
        // A picture left from a run before the switch goes at the next start.
        picture();
        drop(w);
        let _w = market::Worker::new(off, None, dir.clone());
        assert!(crate::diagreport::queued(&dir).is_empty());
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tracker_uploads_its_queue() {
        let srv = Server::start(opts("worker", "k", Limits::default())).unwrap();
        let dir = std::env::temp_dir().join(format!("grindwatch_market_worker_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Switched off in an earlier version: shops are shared all the same.
        let cfg = crate::config::MarketConfig { server_url: format!("http://{}", srv.addr()), upload_key: "k".into(), share: false, ..Default::default() };
        let mut w = market::Worker::new(cfg.clone(), None, dir.clone());
        assert!(w.state().lock().unwrap().cfg.share);
        w.command(market::Cmd::Config(crate::config::MarketConfig { share: false, ..cfg }));
        assert!(w.state().lock().unwrap().cfg.share, "it cannot be switched off");
        // The repeat in the same hour (the tracker takes a row once per hour, as the server keeps it).
        let hour = (chrono::Utc::now().timestamp() - 60).div_euclid(market::DEDUP_SECS) * market::DEDUP_SECS;
        let at = |ob: Observation, t: i64| Observation { seen_at: hour + t, ..ob };
        w.command(market::Cmd::Observe(vec![at(o("Elunium", 100_000, StoreKind::Vending, 30), 1), at(o("Elunium", 100_000, StoreKind::Vending, 20), 2), o("Jellopy", 12, StoreKind::Buying, 10)]));
        assert_eq!(w.pending(), 2, "the repeat is dropped");
        w.upload(&format!("http://{}", srv.addr()));
        assert_eq!(w.pending(), 0);
        assert_eq!(srv.stored(), 2);
        let st = w.state();
        let st = st.lock().unwrap();
        assert_eq!(st.sent, 2);
        assert!(matches!(st.upload, Some((_, Ok(2)))));
        drop(st);
        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A brewed item made by "Nameless" (the client's stand-in for a maker it has not loaded yet)
    /// is refused; the same row with its maker, sent a moment later by trackers up to 1.3.163, is
    /// kept (AlixFey's Embryo, 17.10.2026 14:29:23: the server kept the "Nameless" one).
    #[test]
    fn a_brewed_item_made_by_nameless_is_refused() {
        let path = temp_db("nameless");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut db = Db::open(&path).unwrap();
        let now = chrono::Utc::now().timestamp();
        let made = |maker: &str| Observation { merchant: Some("AlixFey".into()), affixes: vec![format!("{}{maker}", market::MADE_BY)], seen_at: now - 60, ..o("Embryo", 60_000, StoreKind::Vending, 60) };
        let rep = db.insert(INSTALL, &[made("Nameless"), made("AlixFey"), made("Unbekannt")], now).unwrap();
        assert_eq!((rep.accepted, rep.rejected), (1, 2));
        // Under its full name since 1.3.172, its maker's in it (no options).
        let offers = db.offers("AlixFey's Embryo", 7, "", now, 60).unwrap().unwrap();
        assert_eq!(offers.iter().map(|x| x.affixes.clone()).collect::<Vec<_>>(), [Vec::<String>::new()]);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A request a site of the feed's tests got, and what it answered.
    struct SiteRequest {
        headers: HashMap<String, String>,
        body: Vec<u8>,
        status: u16,
    }

    impl SiteRequest {
        fn json(&self) -> serde_json::Value {
            serde_json::from_slice(&self.body).unwrap()
        }
        fn ids(&self) -> Vec<i64> {
            self.json()["offers"].as_array().unwrap().iter().map(|o| o["id"].as_i64().unwrap()).collect()
        }
    }

    type Answer = Box<dyn FnMut(&serde_json::Value) -> (u16, String) + Send>;

    /// A site for the feed (`partnerfeed`) on this PC: keeps every request, answers as `answer`
    /// says (`{"ok":true}` unless set otherwise).
    struct Site {
        url: String,
        got: Arc<Mutex<Vec<SiteRequest>>>,
        answer: Arc<Mutex<Answer>>,
    }

    impl Site {
        fn start() -> Site {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/market-api/ingest.php", l.local_addr().unwrap());
            let got: Arc<Mutex<Vec<SiteRequest>>> = Default::default();
            let answer: Arc<Mutex<Answer>> = Arc::new(Mutex::new(Box::new(|_| (200, r#"{"ok":true}"#.to_string()))));
            let (g, a) = (got.clone(), answer.clone());
            std::thread::spawn(move || {
                for c in l.incoming() {
                    let Ok(mut c) = c else { continue };
                    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
                    let (mut buf, mut b) = (Vec::new(), [0u8; 8192]);
                    let head_end = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(i + 4);
                        }
                        match c.read(&mut b) {
                            Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
                            _ => break None,
                        }
                    };
                    let Some(h) = head_end else { continue };
                    let head = String::from_utf8_lossy(&buf[..h]).to_string();
                    let headers: HashMap<String, String> = head.lines().skip(1).filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
                    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                    while buf.len() < h + len {
                        match c.read(&mut b) {
                            Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
                            _ => break,
                        }
                    }
                    let body = buf[h..(h + len).min(buf.len())].to_vec();
                    let v = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
                    let (status, text) = (a.lock().unwrap())(&v);
                    g.lock().unwrap().push(SiteRequest { headers, body, status });
                    let _ = c.write_all(format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes());
                }
            });
            Site { url, got, answer }
        }

        /// Waits up to `secs` for the `n`th request.
        fn wait(&self, n: usize, secs: u64) -> bool {
            let until = Instant::now() + Duration::from_secs(secs);
            while Instant::now() < until {
                if self.got.lock().unwrap().len() >= n {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        }

        fn count(&self) -> usize {
            self.got.lock().unwrap().len()
        }

        /// Sets up this site in `markt-weitergabe.json` next to the database, without a secret
        /// (the feed makes one).
        fn set_up(&self, db: &std::path::Path, on: bool) {
            let dir = db.parent().unwrap();
            std::fs::create_dir_all(dir).unwrap();
            let file = serde_json::json!({ "partners": [{ "name": "Testseite", "url": self.url, "secret": "", "on": on }] });
            std::fs::write(dir.join(crate::partnerfeed::FILE), serde_json::to_vec_pretty(&file).unwrap()).unwrap();
        }
    }

    /// The secret the feed made for the test site (it writes it into the file as it starts).
    fn site_secret(db: &std::path::Path) -> String {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(s) = crate::partnerfeed::secret_of(db.parent().unwrap(), "Testseite") {
                return s;
            }
            assert!(Instant::now() < until, "no secret made");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Every offer stored goes to the site at once, signed so the site can check it came from
    /// here and now, with the client's item id, map code and /navi; who read and sent it stays
    /// here. A row read again with more of it goes again, the same row again does not, and a row
    /// removed by hand in the database goes as removed.
    #[test]
    fn feed_sends_every_change_signed_at_once() {
        let site = Site::start();
        let opt = opts("feed1", "", Limits::default());
        let path = opt.db.clone();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        site.set_up(&path, true);
        let s = Server::start(opt).unwrap();
        let url = format!("http://{}", s.addr());
        let secret = site_secret(&path);
        assert_eq!(secret.len(), 64);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(site.count(), 0, "an empty market sends nothing");
        let reader = Observation { reader: Some("Lesechar".into()), ..o("Elunium", 9_000, StoreKind::Vending, 30) };
        let blade = Observation { map: Some("Prontera Market Street".into()), ..o("+7 Blade", 250_000, StoreKind::Vending, 30) };
        let sent_at = Instant::now();
        assert_eq!(upload(&url, None, INSTALL, vec![reader.clone(), blade.clone()]).status, 200);
        assert!(site.wait(1, 5), "nothing reached the site");
        assert!(sent_at.elapsed() < Duration::from_secs(4), "took {:?}", sent_at.elapsed());
        {
            let got = site.got.lock().unwrap();
            let r = &got[0];
            let ts: i64 = r.headers["x-grindwatch-timestamp"].parse().unwrap();
            assert!((chrono::Utc::now().timestamp() - ts).abs() <= 5);
            assert_eq!(r.headers["x-grindwatch-signature"], crate::partnerfeed::sign(&secret, ts, &r.body), "signature");
            assert_ne!(r.headers["x-grindwatch-signature"], crate::partnerfeed::sign("someone else's", ts, &r.body));
            assert!(r.headers["content-type"].starts_with("application/json"));
            let v = r.json();
            assert_eq!((v["schema"].as_u64(), v["source"].as_str(), v["more"].as_bool()), (Some(1), Some("grindwatch"), Some(false)));
            assert_eq!(v["delivery"].as_str(), Some(r.headers["x-grindwatch-delivery"].as_str()));
            let offers = v["offers"].as_array().unwrap();
            assert_eq!(offers.len(), 2);
            let elu = offers.iter().find(|o| o["item"] == "Elunium").unwrap();
            assert_eq!((elu["item_id"].as_u64(), elu["price"].as_u64(), elu["amount"].as_u64(), elu["kind"].as_str(), elu["merchant"].as_str()), (Some(985), Some(9_000), Some(2), Some("vending"), Some("Annex")));
            assert_eq!((elu["map"].as_str(), elu["map_code"].as_str(), elu["source"].as_str()), (Some("Prontera"), Some("prontera"), Some("store")));
            let b = offers.iter().find(|o| o["item"] == "+7 Blade").unwrap();
            assert_eq!((b["base_item"].as_str(), b["refine"].as_u64(), b["item_id"].is_null(), b["map_code"].as_str()), (Some("Blade"), Some(7), true, Some("prt_mk_g1")));
            let text = String::from_utf8_lossy(&r.body);
            assert!(!text.contains("Lesechar") && !text.contains(INSTALL) && !text.contains("reader") && !text.contains("install"), "{text}");
        }
        let elu_id = site.got.lock().unwrap()[0].json()["offers"].as_array().unwrap().iter().find(|o| o["item"] == "Elunium").unwrap()["id"].as_i64().unwrap();
        // Read again, now with the place where the store was: the offer goes again, with it.
        assert_eq!(upload(&url, None, INSTALL, vec![Observation { pos: Some((150, 90)), ..reader.clone() }]).status, 200);
        assert!(site.wait(2, 5));
        {
            let got = site.got.lock().unwrap();
            let v = got[1].json();
            assert_eq!(got[1].ids(), vec![elu_id]);
            assert_eq!((v["offers"][0]["x"].as_u64(), v["offers"][0]["y"].as_u64(), v["offers"][0]["navi"].as_str()), (Some(150), Some(90), Some("/navi prontera 150/90")));
        }
        // The same row once more (another tracker in the same store): nothing changed, nothing goes.
        assert_eq!(upload(&url, None, "another-install-1", vec![Observation { pos: Some((150, 90)), ..reader.clone() }]).status, 200);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(site.count(), 2, "an unchanged row went again");
        // Removed by hand, in another connection: it goes as removed with the next wake.
        let c = Connection::open(&path).unwrap();
        c.execute("DELETE FROM obs WHERE id = ?1", params![elu_id]).unwrap();
        drop(c);
        assert_eq!(upload(&url, None, INSTALL, vec![o("Oridecon", 13_000, StoreKind::Vending, 30)]).status, 200);
        assert!(site.wait(3, 5));
        {
            let got = site.got.lock().unwrap();
            let v = got[2].json();
            assert_eq!(v["removed"].as_array().unwrap().iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), [elu_id]);
            let seqs: Vec<i64> = got.iter().flat_map(|r| r.json()["offers"].as_array().unwrap().iter().map(|o| o["seq"].as_i64().unwrap()).collect::<Vec<_>>()).collect();
            assert!(seqs.windows(2).all(|w| w[0] < w[1]) && v["removed"][0]["seq"].as_i64().unwrap() > seqs[seqs.len() - 2], "changes numbered in order: {seqs:?}");
            assert_eq!(v["offers"].as_array().unwrap().iter().map(|o| o["item"].as_str().unwrap()).collect::<Vec<_>>(), ["Oridecon"]);
        }
        s.stop();
        assert!(std::fs::read_to_string(path.parent().unwrap().join(crate::partnerfeed::LOG)).unwrap().contains("Testseite: verbunden"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A site that fails gets the same changes again until it says it kept them (nothing lost,
    /// nothing skipped); the window hears why it fails. After a restart of the program nothing it
    /// kept goes again, only what is new. A site switched off gets nothing until it is on again,
    /// then everything since.
    #[test]
    fn feed_retries_until_kept_and_survives_a_restart() {
        let site = Site::start();
        let mut opt = opts("feed2", "", Limits::default());
        let path = opt.db.clone();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        site.set_up(&path, true);
        let told: Arc<Mutex<Vec<crate::partnerfeed::Status>>> = Default::default();
        let t = told.clone();
        opt.on_feed = Some(crate::partnerfeed::OnStatus(Arc::new(move |all| *t.lock().unwrap() = all)));
        let mut fails = 2;
        *site.answer.lock().unwrap() = Box::new(move |_| {
            if fails > 0 {
                fails -= 1;
                (503, r#"{"ok":false,"error":"ingest_not_configured"}"#.into())
            } else {
                (200, r#"{"ok":true}"#.into())
            }
        });
        let s = Server::start(opt.clone()).unwrap();
        let url = format!("http://{}", s.addr());
        assert_eq!(upload(&url, None, INSTALL, vec![o("Elunium", 9_000, StoreKind::Vending, 30), o("Oridecon", 13_000, StoreKind::Vending, 30)]).status, 200);
        assert!(site.wait(1, 5));
        // The window hears of the failure.
        let until = Instant::now() + Duration::from_secs(5);
        while told.lock().unwrap().first().is_none_or(|st| st.error.is_none()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let failing = told.lock().unwrap()[0].clone();
        assert!(failing.error.as_deref().is_some_and(|e| e.contains("503") && e.contains("ingest_not_configured")), "{failing:?}");
        assert!(site.wait(3, 10), "no retries");
        {
            let got = site.got.lock().unwrap();
            assert_eq!(got.iter().map(|r| r.status).collect::<Vec<_>>(), [503, 503, 200]);
            assert_eq!(got[0].ids(), got[2].ids(), "the same changes again");
            assert_eq!(got[2].ids().len(), 2);
        }
        let until = Instant::now() + Duration::from_secs(5);
        while told.lock().unwrap().first().is_none_or(|st| st.error.is_some() || st.sent != 2) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let ok = told.lock().unwrap()[0].clone();
        assert_eq!((ok.sent, ok.waiting, ok.error.is_none(), ok.last_ok.is_some()), (2, 0, true, true), "{ok:?}");
        s.stop();
        // A restart: what the site kept does not go again.
        let s = Server::start(opt.clone()).unwrap();
        let url = format!("http://{}", s.addr());
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(site.count(), 3, "kept changes went again after the restart");
        assert_eq!(upload(&url, None, INSTALL, vec![o("Jellopy", 10, StoreKind::Vending, 30)]).status, 200);
        assert!(site.wait(4, 5));
        assert_eq!(site.got.lock().unwrap()[3].json()["offers"].as_array().unwrap().iter().map(|o| o["item"].as_str().unwrap()).collect::<Vec<_>>(), ["Jellopy"]);
        // Off: nothing goes, and the file says so.
        s.switch_partner("Testseite", false);
        let until = Instant::now() + Duration::from_secs(5);
        while crate::partnerfeed::load(path.parent().unwrap()).first().is_none_or(|p| p.on) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!crate::partnerfeed::load(path.parent().unwrap())[0].on);
        assert_eq!(upload(&url, None, INSTALL, vec![o("Elunium", 9_100, StoreKind::Vending, 30)]).status, 200);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(site.count(), 4, "a site switched off got something");
        // On again: what came meanwhile goes.
        s.switch_partner("Testseite", true);
        assert!(site.wait(5, 5));
        assert_eq!(site.got.lock().unwrap()[4].json()["offers"][0]["price"].as_u64(), Some(9_100));
        s.stop();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A database from before the feed (1.3.203 and older): every offer in it goes to a site seen
    /// for the first time, oldest first, in batches; a site that finds a batch too large (413)
    /// gets smaller ones; each offer arrives once.
    #[test]
    fn feed_sends_the_whole_market_to_a_new_site() {
        let opt = opts("feed3", "", Limits::default());
        let path = opt.db.clone();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let now = chrono::Utc::now().timestamp();
        {
            let mut db = Db::open(&path).unwrap();
            let items = ["Elunium", "Oridecon", "Jellopy", "Phracon", "Emveretarcon", "Red Potion", "Blue Herb"];
            for (i, item) in items.iter().enumerate() {
                db.insert(INSTALL, &[o(item, 1_000 + i as u64, StoreKind::Vending, 60 - i as i64)], now).unwrap();
            }
            // As an older version left it: no log of changes.
            db.conn.execute_batch("DROP TRIGGER feed_insert; DROP TRIGGER feed_update; DROP TRIGGER feed_delete; DROP TABLE feed; DROP TABLE partners;").unwrap();
        }
        let site = Site::start();
        site.set_up(&path, true);
        *site.answer.lock().unwrap() = Box::new(|v| if v["offers"].as_array().map_or(0, Vec::len) > 3 { (413, r#"{"ok":false,"error":"too_large"}"#.into()) } else { (200, r#"{"ok":true}"#.into()) });
        let s = Server::start(opt).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let kept = |site: &Site| site.got.lock().unwrap().iter().filter(|r| r.status == 200).flat_map(|r| r.ids()).collect::<Vec<i64>>();
        while kept(&site).len() < 7 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let ids = kept(&site);
        assert_eq!(ids, (1..=7).collect::<Vec<i64>>(), "each offer once, oldest first");
        let got = site.got.lock().unwrap();
        let ok: Vec<&SiteRequest> = got.iter().filter(|r| r.status == 200).collect();
        assert_eq!(ok.iter().map(|r| r.json()["more"].as_bool().unwrap()).collect::<Vec<_>>(), [true, true, false]);
        drop(got);
        s.stop();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// The log of changes in the database: an update of what the sites get is a change, one of
    /// who read it or one that changes nothing is none; a removed offer stays in the log.
    #[test]
    fn feed_log_holds_each_offer_with_its_latest_change() {
        let path = temp_db("feedlog");
        let mut db = Db::open(&path).unwrap();
        let now = chrono::Utc::now().timestamp();
        db.insert(INSTALL, &[o("Elunium", 9_000, StoreKind::Vending, 30), o("Oridecon", 13_000, StoreKind::Buying, 30)], now).unwrap();
        let all = db.feed_after(0, 10).unwrap();
        assert_eq!(all.iter().map(|c| (c.seq, c.id)).collect::<Vec<_>>(), [(1, 1), (2, 2)]);
        assert_eq!(all[1].row.as_ref().map(|r| (r.kind, r.price, r.merchant.as_str())), Some((StoreKind::Buying, 13_000, "Annex")));
        db.conn.execute("UPDATE obs SET reader = 'Lesechar', checked = 1 WHERE id = 1", []).unwrap();
        db.conn.execute("UPDATE obs SET price = price WHERE id = 1", []).unwrap();
        assert_eq!(db.feed_waiting(2).unwrap(), 0, "no change the sites get");
        db.conn.execute("UPDATE obs SET shop = 'Billig' WHERE id = 1", []).unwrap();
        let after = db.feed_after(2, 10).unwrap();
        assert_eq!(after.iter().map(|c| (c.seq, c.id, c.row.as_ref().map(|r| r.shop.clone()))).collect::<Vec<_>>(), [(3, 1, Some("Billig".to_string()))]);
        db.conn.execute("DELETE FROM obs WHERE id = 2", []).unwrap();
        assert_eq!(db.feed_after(3, 10).unwrap(), vec![crate::partnerfeed::Change { seq: 4, id: 2, row: None }]);
        assert_eq!(db.feed_after(0, 10).unwrap().len(), 2, "one row per offer");
        assert_eq!(db.partner_place("https://x.de/i").unwrap(), (0, 0, None));
        db.partner_sent("https://x.de/i", 3, 2, now).unwrap();
        db.partner_sent("https://x.de/i", 1, 0, now).unwrap();
        assert_eq!(db.partner_place("https://x.de/i").unwrap(), (3, 2, Some(now)), "never back");
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A change made under a conflict clause reaches the sites too. Up to 1.3.236 an
    /// `UPDATE OR IGNORE obs` (a Shop Search hit tied to its store) turned the triggers'
    /// `INSERT OR REPLACE` into `INSERT OR IGNORE`, the offer kept its old number and the sites
    /// never heard of it; so did an upload that got the id of an offer removed just before. The
    /// triggers of a database of then are made anew at the start.
    #[test]
    fn feed_hears_of_changes_under_a_conflict_clause() {
        let path = temp_db("feedclause");
        let mut db = Db::open(&path).unwrap();
        let now = chrono::Utc::now().timestamp();
        let old = |id: &str| format!("INSERT OR REPLACE INTO feed (obs, seq) VALUES ({id}, (SELECT ifnull(max(seq), 0) + 1 FROM feed));");
        db.conn
            .execute_batch(&format!(
                "DROP TRIGGER feed_insert; DROP TRIGGER feed_update; DROP TRIGGER feed_delete;
                 CREATE TRIGGER feed_insert AFTER INSERT ON obs BEGIN {} END;
                 CREATE TRIGGER feed_update AFTER UPDATE OF shop, item ON obs BEGIN {} END;
                 CREATE TRIGGER feed_delete AFTER DELETE ON obs BEGIN {} END;",
                old("NEW.id"),
                old("NEW.id"),
                old("OLD.id")
            ))
            .unwrap();
        db.insert(INSTALL, &[o("Elunium", 9_000, StoreKind::Vending, 30), o("Oridecon", 13_000, StoreKind::Vending, 30)], now).unwrap();
        db.conn.execute("UPDATE OR IGNORE obs SET shop = 'Billig' WHERE id = 1", []).unwrap();
        assert_eq!(db.feed_waiting(2).unwrap(), 0, "the triggers of 1.3.236: not heard of");
        drop(db);
        let mut db = Db::open(&path).unwrap();
        db.conn.execute("UPDATE OR IGNORE obs SET shop = 'Teuer' WHERE id = 1", []).unwrap();
        let after = db.feed_after(2, 10).unwrap();
        assert_eq!(after.iter().map(|c| (c.seq, c.id, c.row.as_ref().map(|r| r.shop.clone()))).collect::<Vec<_>>(), [(3, 1, Some("Teuer".to_string()))]);
        // The highest id is given again once its offer is removed: the new offer is a change.
        db.conn.execute("DELETE FROM obs WHERE id = 2", []).unwrap();
        db.insert(INSTALL, &[o("Phracon", 200, StoreKind::Vending, 20)], now).unwrap();
        let after = db.feed_after(3, 10).unwrap();
        assert_eq!(after.iter().map(|c| (c.seq, c.id, c.row.as_ref().map(|r| r.item.clone()))).collect::<Vec<_>>(), [(5, 2, Some("Phracon".to_string()))], "the removal (4) came first");
        assert_eq!(db.feed_after(0, 10).unwrap().len(), 2, "one row per offer");
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Once after 1.3.236 every offer goes to the sites again with a new number, the oldest first:
    /// which of them changed unheard before (see `feed_hears_of_changes_under_a_conflict_clause`)
    /// no log tells. A removed one was heard of and does not come again; nor does any at the next
    /// start.
    #[test]
    fn feed_sends_every_offer_once_more_after_the_clause_fix() {
        let path = temp_db("feedresend");
        let mut db = Db::open(&path).unwrap();
        let now = chrono::Utc::now().timestamp();
        db.insert(INSTALL, &[o("Elunium", 9_000, StoreKind::Vending, 30), o("Oridecon", 13_000, StoreKind::Vending, 30), o("Phracon", 200, StoreKind::Vending, 30)], now).unwrap();
        db.conn.execute("DELETE FROM obs WHERE id = 2", []).unwrap();
        db.partner_sent("https://x.de/i", 4, 3, now).unwrap();
        db.conn.execute_batch("PRAGMA user_version = 8;").unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        let again = db.feed_after(4, 10).unwrap();
        assert_eq!(again.iter().map(|c| (c.seq, c.id, c.row.as_ref().map(|r| r.item.clone()))).collect::<Vec<_>>(), [(5, 1, Some("Elunium".to_string())), (7, 3, Some("Phracon".to_string()))]);
        assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 10);
        drop(db);
        let db = Db::open(&path).unwrap();
        assert_eq!(db.feed_waiting(7).unwrap(), 0, "once");
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
