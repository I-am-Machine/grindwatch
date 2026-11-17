//! The market server's feed to other sites ("Weitergabe"): every offer the server stores, every
//! change of one (more of the piece read, a store title found by the shop search) and every one
//! it removes goes to the sites listed in `markt-weitergabe.json` next to the database, as soon as
//! it is stored. einh-guild.de asked for it on 2026-10-18, for the market page of its own Ragnarok
//! Zero database; the format is ours, written down for the sites in `docs/weitergabe.md`.
//!
//! Why push, and why a log in the database: the user wants the data to go where it is wanted the
//! moment it is there, not on a timer, and nothing may be lost when a site or this PC is down.
//! The database itself writes every change of `obs` into the table `feed` (triggers, see
//! `market_server::Db::open`), one row per offer with the number of its latest change; each site
//! has its place in that log (`partners`). After every stored upload the server wakes the feed,
//! which sends what lies after the site's place, oldest change first, up to [`BATCH`] offers a
//! request, and moves the place only once the site answered that it kept them. A site that is
//! down gets the same changes again later, a site seen for the first time gets everything there
//! is; the changes of one offer come as its state at the time of sending, so a site keeps one row
//! per offer id.
//!
//! Safety: only https (plain http only to this PC, for the tests). Every request is signed with
//! HMAC-SHA256 of a secret only this PC and the site know, over the time of sending and the body
//! (`X-Grindwatch-Signature`, `X-Grindwatch-Timestamp`): the secret itself never travels, the
//! site can tell our batches from anyone else's and refuse replays of old ones. Redirects are not
//! followed. What goes out is what every tracker gets from the market API anyway (item, price,
//! store, map, place, time, options); who read a store (`obs.reader`) and which tracker sent it
//! (`obs.install`) stay here. The secret stays in the file and in memory, never in a log, an
//! error text or the window's state.

use crate::loot::Prices;
use crate::market::{self, StoreKind};
use crate::market_server::Db;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The sites, next to the database: `{"partners": [{"name", "url", "secret", "on"}]}`.
pub const FILE: &str = "markt-weitergabe.json";
/// What happened, a line per change of state (connected, failing, all sent), next to the file.
pub const LOG: &str = "markt-weitergabe.txt";
/// The version of the format (`Batch::schema`); a site can refuse what it does not know.
pub const SCHEMA: u32 = 1;
pub const SIGNATURE_HEADER: &str = "X-Grindwatch-Signature";
pub const TIMESTAMP_HEADER: &str = "X-Grindwatch-Timestamp";
pub const DELIVERY_HEADER: &str = "X-Grindwatch-Delivery";
/// Offers in one request at most; a site that answers 413 gets half as many until it takes them.
pub const BATCH: usize = 500;
/// How long a site may take to answer.
const TIMEOUT: Duration = Duration::from_secs(20);
/// Between two requests to one site at least, unless more is waiting at once (a site seen for the
/// first time gets the whole market in a few seconds).
const GAP: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(1) };
/// After a failed request the next one comes this much later, doubling up to `RETRY_MAX`: a site
/// that sets up its key or comes back is served again within five minutes.
const RETRY_FIRST: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(10) };
const RETRY_MAX: Duration = Duration::from_secs(300);
/// The shortest secret taken: 32 characters (`new_secret` makes 64 hex digits, 256 bits).
pub const SECRET_MIN: usize = 32;
/// The log keeps the newer half beyond this.
const LOG_MAX: u64 = 256 * 1024;

/// A site the market goes to. The secret is like a password: no derived `Debug`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Partner {
    /// How the site is named in the window and the log ("einh-guild.de").
    pub name: String,
    /// Where the batches go (`POST`).
    pub url: String,
    /// Shared with the site; made here when empty ([`new_secret`]).
    pub secret: String,
    /// Off: nothing goes out, the site's place in the log stays where it is.
    pub on: bool,
}

impl std::fmt::Debug for Partner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Partner").field("name", &self.name).field("url", &self.url).field("secret", &if self.secret.is_empty() { "" } else { "<gesetzt>" }).field("on", &self.on).finish()
    }
}

impl Partner {
    /// Why nothing can go to this site as it is set up, if so.
    pub fn problem(&self) -> Option<String> {
        let Some(u) = crate::market_net::parse_url(&self.url) else {
            return Some("Die Adresse ist keine gültige https-Adresse".into());
        };
        // Plain http only to this PC (the tests): on the way through the internet anyone could
        // read the market there, and change it.
        let local = matches!(u.host.trim_start_matches('[').trim_end_matches(']'), "127.0.0.1" | "::1" | "localhost");
        if !u.https && !local {
            return Some("Die Adresse muss mit https:// beginnen".into());
        }
        if self.secret.trim().len() < SECRET_MIN {
            return Some(format!("Der Schlüssel fehlt oder ist kürzer als {SECRET_MIN} Zeichen"));
        }
        None
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct PartnerFile {
    partners: Vec<Partner>,
}

/// A new secret for a site: 32 bytes from the system's random source as 64 hex digits; `None`
/// when the system gives none (then the site stays without one and is not sent to).
pub fn new_secret() -> Option<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).ok()?;
    Some(hex(&b))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The signature of a request: `sha256=` and the hex digits of HMAC-SHA256 with the secret as key
/// over the time of sending (Unix seconds, as in `X-Grindwatch-Timestamp`), a dot and the body.
/// The same as PHP's `hash_hmac('sha256', $timestamp . '.' . $body, $secret)`.
pub fn sign(secret: &str, timestamp: i64, body: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.trim().as_bytes()).expect("HMAC takes a key of any length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    format!("sha256={}", hex(&mac.finalize().into_bytes()))
}

/// The sites of the file in `dir`; one without a secret gets one, and the file is written back.
/// No file: none.
pub fn load(dir: &Path) -> Vec<Partner> {
    let Ok(text) = crate::textfile::read(&dir.join(FILE)) else { return Vec::new() };
    let Ok(mut file) = serde_json::from_str::<PartnerFile>(&text) else {
        note(dir, &format!("{FILE} lässt sich nicht lesen (kein gültiges JSON), nichts geht raus"));
        return Vec::new();
    };
    let mut made = false;
    for p in &mut file.partners {
        p.name = p.name.trim().to_string();
        p.url = p.url.trim().to_string();
        if p.name.is_empty() {
            p.name = crate::market_net::parse_url(&p.url).map_or_else(|| "Seite".to_string(), |u| u.host);
        }
        if p.secret.trim().is_empty() {
            if let Some(s) = new_secret() {
                p.secret = s;
                made = true;
                note(dir, &format!("{}: neuer Schlüssel erzeugt, er muss bei {} eingetragen werden", p.name, p.name));
            }
        }
    }
    if made {
        let _ = save(dir, &file.partners);
    }
    file.partners
}

fn save(dir: &Path, partners: &[Partner]) -> std::io::Result<()> {
    crate::config::save_json(&dir.join(FILE), &PartnerFile { partners: partners.to_vec() })
}

/// The secret of the site named `name` in the file in `dir`, for the window's "Schlüssel
/// kopieren" (it is never part of the window's state).
/// Only reads: the feed thread alone writes the file.
pub fn secret_of(dir: &Path, name: &str) -> Option<String> {
    let file: PartnerFile = serde_json::from_str(&crate::textfile::read(&dir.join(FILE)).ok()?).ok()?;
    file.partners.into_iter().find(|p| p.name.trim() == name).map(|p| p.secret.trim().to_string()).filter(|s| !s.is_empty())
}

/// One change of the offers after a site's place (see `Db::feed_after`): the offer as it is now,
/// or `None` where it was removed.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub seq: i64,
    pub id: i64,
    pub row: Option<Row>,
}

/// An offer as the server keeps it (`obs`), without who read and sent it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub item: String,
    pub kind: StoreKind,
    pub price: u64,
    pub amount: Option<u32>,
    /// Full English name in lower case; empty for a hit of the shop search.
    pub map: String,
    pub server: String,
    pub seen_at: i64,
    pub shop: String,
    pub merchant: String,
    pub affixes: Vec<String>,
    pub cards: Vec<String>,
    /// "" (read in the store), `market::SEARCH`, or "search+store" (both, merged).
    pub source: String,
    pub pos: Option<(u16, u16)>,
    pub enchants: Option<Vec<String>>,
    pub slots: Option<Vec<String>>,
}

impl Default for Row {
    fn default() -> Self {
        Row { item: String::new(), kind: StoreKind::Vending, price: 0, amount: None, map: String::new(), server: String::new(), seen_at: 0, shop: String::new(), merchant: String::new(), affixes: Vec::new(), cards: Vec::new(), source: String::new(), pos: None, enchants: None, slots: None }
    }
}

/// An offer as a site gets it (see `docs/weitergabe.md`).
#[derive(Serialize, Debug, PartialEq)]
struct Record {
    id: i64,
    /// The number of the offer's latest change: a site keeps the state with the highest (a batch
    /// delivered twice or late never undoes a newer one).
    seq: i64,
    item: String,
    base_item: String,
    item_id: Option<u32>,
    item_ids: Vec<u32>,
    refine: u8,
    crafted: Option<Made>,
    kind: &'static str,
    price: u64,
    amount: Option<u32>,
    merchant: Option<String>,
    shop: Option<String>,
    map: Option<String>,
    map_code: Option<&'static str>,
    x: Option<u16>,
    y: Option<u16>,
    navi: Option<String>,
    server: String,
    source: &'static str,
    seen_at: i64,
    cards: Vec<String>,
    affixes: Vec<String>,
    enchants: Option<Vec<String>>,
    slots: Option<Vec<String>>,
}

#[derive(Serialize, Debug, PartialEq)]
struct Made {
    maker: String,
    stars: Option<String>,
    element: Option<String>,
}

/// An offer removed (merged into another, taken out as wrong), with the number of that change.
#[derive(Serialize, Debug, PartialEq)]
struct Removed {
    id: i64,
    seq: i64,
}

/// One request's body.
#[derive(Serialize)]
struct Batch<'a> {
    schema: u32,
    source: &'static str,
    client: &'a str,
    /// The numbers of the first and last change in it ("1205-1704"), also in `X-Grindwatch-Delivery`.
    delivery: String,
    sent_at: i64,
    offers: Vec<Record>,
    removed: Vec<Removed>,
    /// More changes wait and follow at once.
    more: bool,
}

/// The client's item ids by English name in lower case (`assets/roz_item_ids.tsv`, written by
/// `tools/item_names.py` from the client's `iteminfo_enUS.lub`).
fn item_ids() -> &'static HashMap<String, Vec<u32>> {
    static IDS: OnceLock<HashMap<String, Vec<u32>>> = OnceLock::new();
    IDS.get_or_init(|| {
        include_str!("../assets/roz_item_ids.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let (name, ids) = l.split_once('\t')?;
                Some((name.trim().to_lowercase(), ids.split(',').filter_map(|i| i.trim().parse().ok()).collect()))
            })
            .collect()
    })
}

fn game_items() -> &'static Prices {
    static P: OnceLock<Prices> = OnceLock::new();
    P.get_or_init(Prices::embedded)
}

/// The item of the game under a market name, its refine and who made it: "+7 Blade" is Blade +7,
/// "+8 Selling`Man's Gladius" a Gladius +8 made by Selling`Man.
fn piece_of(item: &str) -> (String, u8, Option<Made>) {
    let items = game_items();
    let (refine, rest) = market::split_refine(item);
    if let Some(base) = items.exact_game_item(rest) {
        return (base, refine.unwrap_or(0), None);
    }
    if let Some(c) = market::crafted_from_name(item, &|n| items.exact_game_item(n)) {
        let (refine, base) = market::split_refine(&c.item);
        return (base.to_string(), refine.unwrap_or(0), Some(Made { maker: c.maker, stars: c.stars, element: c.element }));
    }
    (rest.to_string(), refine.unwrap_or(0), None)
}

fn record(id: i64, seq: i64, r: &Row) -> Record {
    let (base_item, refine, crafted) = piece_of(&r.item);
    let ids = item_ids().get(&base_item.to_lowercase()).cloned().unwrap_or_default();
    let map = (!r.map.is_empty()).then(|| crate::mapnames::full_name(&r.map).unwrap_or_else(|| r.map.clone()));
    let map_code = map.as_deref().and_then(crate::mapnames::navi_code);
    let navi = match (&map, r.pos) {
        (Some(m), Some((x, y))) => crate::mapnames::navi_command(m, x, y),
        _ => None,
    };
    let text = |s: &str| (!s.is_empty()).then(|| s.to_string());
    Record {
        id,
        seq,
        item: r.item.clone(),
        base_item,
        item_id: (ids.len() == 1).then(|| ids[0]),
        item_ids: ids,
        refine,
        crafted,
        kind: r.kind.word(),
        price: r.price,
        amount: r.amount,
        merchant: text(&r.merchant),
        shop: text(&r.shop),
        map,
        map_code,
        x: r.pos.map(|p| p.0),
        y: r.pos.map(|p| p.1),
        navi,
        server: r.server.clone(),
        source: match r.source.as_str() {
            "" => "store",
            s if s == market::SEARCH => "search",
            _ => "search+store",
        },
        seen_at: r.seen_at,
        cards: r.cards.clone(),
        affixes: r.affixes.clone(),
        enchants: r.enchants.clone(),
        slots: r.slots.clone(),
    }
}

/// The body of a request with these changes (oldest first).
pub fn body(changes: &[Change], more: bool, client: &str, now: i64) -> Vec<u8> {
    let (first, last) = (changes.first().map_or(0, |c| c.seq), changes.last().map_or(0, |c| c.seq));
    let b = Batch {
        schema: SCHEMA,
        source: "grindwatch",
        client,
        delivery: format!("{first}-{last}"),
        sent_at: now,
        offers: changes.iter().filter_map(|c| c.row.as_ref().map(|r| record(c.id, c.seq, r))).collect(),
        removed: changes.iter().filter(|c| c.row.is_none()).map(|c| Removed { id: c.id, seq: c.seq }).collect(),
        more,
    };
    serde_json::to_vec(&b).unwrap_or_default()
}

/// What the window shows of a site.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub name: String,
    pub url: String,
    pub on: bool,
    /// Why nothing can go out as it is set up (`Partner::problem`).
    pub problem: Option<String>,
    /// Offers the site took, all told (the batches it answered "ok"), and when it last did.
    pub sent: u64,
    pub last_ok: Option<i64>,
    /// Changes waiting for it.
    pub waiting: u64,
    /// The last request failed: why, since when it fails, when the next one goes.
    pub error: Option<String>,
    pub failing_since: Option<i64>,
    pub next_try: Option<i64>,
}

/// Told the state of every site whenever it changes (the window on the server's PC).
#[derive(Clone)]
pub struct OnStatus(pub Arc<dyn Fn(Vec<Status>) + Send + Sync>);

impl std::fmt::Debug for OnStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnStatus")
    }
}

/// The feed thread's handle (see the module): woken after every stored upload.
pub struct Feed {
    ctl: Arc<Ctl>,
}

#[derive(Default)]
struct Ctl {
    m: Mutex<Wake>,
    cv: Condvar,
}

#[derive(Default)]
struct Wake {
    poked: bool,
    stop: bool,
    done: bool,
    /// Sites switched on or off in the window, for the thread to write into the file.
    switch: Vec<(String, bool)>,
}

impl Ctl {
    fn lock(&self) -> std::sync::MutexGuard<'_, Wake> {
        self.m.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Feed {
    /// Starts the thread for the database `db` lying in `dir` (where the file is read).
    pub fn start(dir: PathBuf, db: Arc<Mutex<Db>>, client: String, on_status: Option<OnStatus>) -> Feed {
        let ctl = Arc::new(Ctl::default());
        let c = ctl.clone();
        let spawned = std::thread::Builder::new().name("markt-weitergabe".into()).spawn(move || {
            Runner { dir, db, client, on_status, runs: HashMap::new(), shown: None }.run(&c);
            c.lock().done = true;
            c.cv.notify_all();
        });
        if spawned.is_err() {
            ctl.lock().done = true;
        }
        Feed { ctl }
    }

    /// New changes in the database: send them.
    pub fn poke(&self) {
        self.ctl.lock().poked = true;
        self.ctl.cv.notify_all();
    }

    /// Switches the site `name` on or off (written into the file).
    pub fn switch(&self, name: &str, on: bool) {
        let mut w = self.ctl.lock();
        w.switch.push((name.to_string(), on));
        w.poked = true;
        drop(w);
        self.ctl.cv.notify_all();
    }

    /// Ends the thread: at once while it waits, after the request under way (up to 3 seconds are
    /// waited for; what a request cut off by the end of the program sent goes again at the next
    /// start).
    pub fn stop(&self) {
        let mut w = self.ctl.lock();
        w.stop = true;
        self.ctl.cv.notify_all();
        let until = Instant::now() + Duration::from_secs(3);
        while !w.done {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            w = self.ctl.cv.wait_timeout(w, left).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
    }
}

/// A site's state in this run of the program.
struct Run {
    next_try: Instant,
    backoff: Duration,
    limit: usize,
    error: Option<String>,
    failing_since: Option<i64>,
    next_try_at: Option<i64>,
    /// Whether this run reached the site yet, and whether everything waiting was sent since.
    reached: bool,
    caught_up: bool,
}

impl Default for Run {
    fn default() -> Self {
        Run { next_try: Instant::now(), backoff: RETRY_FIRST, limit: BATCH, error: None, failing_since: None, next_try_at: None, reached: false, caught_up: false }
    }
}

/// How a request ended.
enum Outcome {
    Kept,
    TooLarge,
    Failed(String, Option<Duration>),
}

struct Runner {
    dir: PathBuf,
    db: Arc<Mutex<Db>>,
    client: String,
    on_status: Option<OnStatus>,
    runs: HashMap<String, Run>,
    shown: Option<Vec<Status>>,
}

impl Runner {
    fn db(&self) -> std::sync::MutexGuard<'_, Db> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The site's place in the log, the offers it took and when it last did (each a lock of its
    /// own: the database is the server's, which answers the trackers meanwhile).
    fn place(&self, url: &str) -> Result<(i64, u64, Option<i64>), String> {
        self.db().partner_place(url)
    }

    fn waiting(&self, seq: i64) -> u64 {
        self.db().feed_waiting(seq).unwrap_or(0)
    }

    fn run(&mut self, ctl: &Ctl) {
        let mut partners = load(&self.dir);
        let mut stamp = file_stamp(&self.dir);
        for p in partners.iter().filter(|p| p.on) {
            let waiting = self.place(&p.url).map_or(0, |(seq, _, _)| self.waiting(seq));
            match p.problem() {
                Some(why) => note(&self.dir, &format!("{}: {}, nichts geht raus", p.name, why)),
                None => note(&self.dir, &format!("{}: Weitergabe an {}, {} Änderungen warten", p.name, p.url, waiting)),
            }
        }
        loop {
            let switch = {
                let mut w = ctl.lock();
                if w.stop {
                    return;
                }
                w.poked = false;
                std::mem::take(&mut w.switch)
            };
            // The file edited by hand: read again (at the next stored upload, or a switch).
            let now_stamp = file_stamp(&self.dir);
            if now_stamp != stamp {
                partners = load(&self.dir);
                stamp = file_stamp(&self.dir);
                note(&self.dir, &format!("{FILE} neu gelesen: {}", partners.iter().map(|p| format!("{} {}", p.name, if p.on { "an" } else { "aus" })).collect::<Vec<_>>().join(", ")));
            }
            if !switch.is_empty() {
                for (name, on) in switch {
                    if let Some(p) = partners.iter_mut().find(|p| p.name == name).filter(|p| p.on != on) {
                        p.on = on;
                        note(&self.dir, &format!("{}: Weitergabe {}", p.name, if on { "eingeschaltet" } else { "ausgeschaltet" }));
                        if on {
                            // Switched on again: try at once.
                            self.runs.remove(&p.url);
                        }
                    }
                }
                let _ = save(&self.dir, &partners);
                stamp = file_stamp(&self.dir);
            }
            let mut again = false;
            let mut wait: Option<Duration> = None;
            for p in partners.iter().filter(|p| p.on && p.problem().is_none()) {
                let now = Instant::now();
                let next = self.runs.entry(p.url.clone()).or_default().next_try;
                if now < next {
                    wait = Some(wait.map_or(next - now, |w| w.min(next - now)));
                    continue;
                }
                if self.send(p) {
                    again = true;
                } else if let Some(next) = self.runs.get(&p.url).map(|r| r.next_try).filter(|&t| t > Instant::now()) {
                    let left = next - Instant::now();
                    wait = Some(wait.map_or(left, |w| w.min(left)));
                }
                if ctl.lock().stop {
                    return;
                }
            }
            self.show(&partners);
            if again {
                continue;
            }
            let mut w = ctl.lock();
            while !w.poked && !w.stop {
                match wait {
                    Some(d) => {
                        let (g, t) = ctl.cv.wait_timeout(w, d).unwrap_or_else(|e| e.into_inner());
                        w = g;
                        if t.timed_out() {
                            break;
                        }
                    }
                    None => w = ctl.cv.wait(w).unwrap_or_else(|e| e.into_inner()),
                }
            }
        }
    }

    /// Sends the next changes to `p`, if any wait; true when more wait right after.
    fn send(&mut self, p: &Partner) -> bool {
        let limit = self.runs.entry(p.url.clone()).or_default().limit;
        let got = self.place(&p.url).and_then(|(seq, _, _)| {
            let db = self.db();
            db.feed_after(seq, limit + 1)
        });
        let mut changes = match got {
            Ok(c) => c,
            Err(e) => {
                self.fail(p, format!("Datenbank: {e}"), None);
                return false;
            }
        };
        if changes.is_empty() {
            let run = self.runs.entry(p.url.clone()).or_default();
            if run.reached && !run.caught_up {
                run.caught_up = true;
                let sent = self.place(&p.url).map_or(0, |(_, sent, _)| sent);
                note(&self.dir, &format!("{}: alles übertragen, {} Angebote insgesamt angenommen", p.name, sent));
            }
            return false;
        }
        let more = changes.len() > limit;
        changes.truncate(limit);
        let now = chrono::Utc::now().timestamp();
        let body = body(&changes, more, &self.client, now);
        let (first, last) = (changes[0].seq, changes[changes.len() - 1].seq);
        let delivery = format!("{first}-{last}");
        let signature = sign(&p.secret, now, &body);
        let stamp = now.to_string();
        let headers = [(TIMESTAMP_HEADER, stamp.as_str()), (SIGNATURE_HEADER, signature.as_str()), (DELIVERY_HEADER, delivery.as_str())];
        let outcome = match crate::market_net::post_json_direct(&p.url, &headers, &body, TIMEOUT) {
            Err(e) => Outcome::Failed(
                match e {
                    crate::market_net::NetError::BadUrl => "Adresse ungültig".to_string(),
                    crate::market_net::NetError::Offline => format!("{} nicht erreichbar", p.name),
                    crate::market_net::NetError::Timeout => format!("{} antwortet nicht", p.name),
                    crate::market_net::NetError::Tls => format!("Sichere Verbindung zu {} fehlgeschlagen", p.name),
                },
                None,
            ),
            Ok(r) if (200..300).contains(&r.status) && kept(&r.body) => Outcome::Kept,
            Ok(r) if r.status == 413 => Outcome::TooLarge,
            Ok(r) => {
                let said = said(&r.body).map(|s| format!(" („{s}“)")).unwrap_or_default();
                let why = match r.status {
                    200..=299 => format!("{} antwortet {} ohne {{\"ok\": true}}{}", p.name, r.status, said),
                    401 | 403 => format!("{} lehnt die Signatur ab ({}){}: ist der Schlüssel dort eingetragen?", p.name, r.status, said),
                    s => format!("{} antwortet {}{}", p.name, s, said),
                };
                Outcome::Failed(why, (r.status == 429).then(|| Duration::from_secs(r.retry_after.unwrap_or(60).clamp(5, 3600))))
            }
        };
        match outcome {
            Outcome::Kept => {
                let offers = changes.iter().filter(|c| c.row.is_some()).count() as u64;
                let stored = self.db().partner_sent(&p.url, last, offers, now);
                if let Err(e) = stored {
                    self.fail(p, format!("Datenbank: {e}"), None);
                    return false;
                }
                let run = self.runs.entry(p.url.clone()).or_default();
                let back = run.error.is_some() || !run.reached;
                if back {
                    let waiting = self.waiting(last);
                    note(&self.dir, &format!("{}: verbunden, {} Änderungen angenommen, {} warten noch", p.name, changes.len(), waiting));
                }
                let run = self.runs.entry(p.url.clone()).or_default();
                run.reached = true;
                run.caught_up = run.caught_up && !more;
                run.error = None;
                run.failing_since = None;
                run.next_try_at = None;
                run.backoff = RETRY_FIRST;
                run.next_try = Instant::now() + if more { Duration::ZERO } else { GAP };
                more
            }
            Outcome::TooLarge if limit > 1 => {
                let run = self.runs.entry(p.url.clone()).or_default();
                run.limit = (limit / 2).max(1);
                note(&self.dir, &format!("{}: Anfrage zu groß (413), ab jetzt {} Angebote je Anfrage", p.name, run.limit));
                true
            }
            Outcome::TooLarge => {
                self.fail(p, format!("{} nimmt nicht einmal ein Angebot an (413)", p.name), None);
                false
            }
            Outcome::Failed(why, after) => {
                self.fail(p, why, after);
                false
            }
        }
    }

    fn fail(&mut self, p: &Partner, why: String, after: Option<Duration>) {
        let now = chrono::Utc::now().timestamp();
        let run = self.runs.entry(p.url.clone()).or_default();
        let wait = after.unwrap_or(run.backoff);
        if after.is_none() {
            run.backoff = (run.backoff * 2).min(RETRY_MAX);
        }
        run.next_try = Instant::now() + wait;
        run.next_try_at = Some(now + wait.as_secs() as i64);
        run.failing_since.get_or_insert(now);
        if run.error.as_deref() != Some(why.as_str()) {
            note(&self.dir, &format!("{}: {}; nächster Versuch in {} s, nichts geht verloren", p.name, why, wait.as_secs()));
        }
        run.error = Some(why);
    }

    /// Tells the window, when anything changed.
    fn show(&mut self, partners: &[Partner]) {
        let Some(f) = self.on_status.clone() else { return };
        let all: Vec<Status> = partners
            .iter()
            .map(|p| {
                let (seq, sent, last_ok) = self.place(&p.url).unwrap_or((0, 0, None));
                let waiting = self.waiting(seq);
                let run = self.runs.get(&p.url);
                Status {
                    name: p.name.clone(),
                    url: p.url.clone(),
                    on: p.on,
                    problem: p.problem(),
                    sent,
                    last_ok,
                    waiting,
                    error: run.and_then(|r| r.error.clone()).filter(|_| p.on),
                    failing_since: run.and_then(|r| r.failing_since).filter(|_| p.on),
                    next_try: run.and_then(|r| r.next_try_at).filter(|_| p.on),
                }
            })
            .collect();
        if self.shown.as_ref() != Some(&all) {
            self.shown = Some(all.clone());
            (f.0)(all);
        }
    }
}

/// Whether a site's answer says it kept the batch: `{"ok": true, …}`. A 200 from anything else
/// (a proxy's page, a host's error page) does not move the place, the batch goes again.
fn kept(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body).ok().and_then(|v| v.get("ok").and_then(serde_json::Value::as_bool)) == Some(true)
}

/// What a site said was wrong (`"error"` of its JSON answer), as plain short text.
fn said(body: &str) -> Option<String> {
    let v = serde_json::from_str::<serde_json::Value>(body).ok()?;
    let e = v.get("error")?.as_str()?;
    let t: String = e.chars().filter(|c| !c.is_control()).take(80).collect();
    (!t.trim().is_empty()).then(|| t.trim().to_string())
}

fn file_stamp(dir: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(dir.join(FILE)).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// A line in the log next to the file, with the local time; beyond `LOG_MAX` the older half goes
/// (cut after a line's end, never inside a character).
fn note(dir: &Path, line: &str) {
    use std::io::Write;
    let path = dir.join(LOG);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX) {
        if let Ok(old) = std::fs::read_to_string(&path) {
            let cut = old.len() / 2;
            let from = old.as_bytes()[cut..].iter().position(|&b| b == b'\n').map_or(old.len(), |i| cut + i + 1);
            let _ = std::fs::write(&path, &old[from..]);
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = write!(f, "{} {}\r\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4231, test case 2 ("Jefe"), and the signed text as PHP builds it.
    #[test]
    fn signature_is_hmac_sha256_of_time_and_body() {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(b"Jefe").unwrap();
        mac.update(b"what do ya want for nothing?");
        assert_eq!(hex(&mac.finalize().into_bytes()), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        // "what do ya want " . "for nothing?" split as timestamp, dot and body would not be one;
        // the text signed is "<timestamp>.<body>".
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(b"geheim-geheim-geheim-geheim-geheim").unwrap();
        mac.update(b"1760781234.{\"a\":1}");
        assert_eq!(sign("geheim-geheim-geheim-geheim-geheim", 1_760_781_234, b"{\"a\":1}"), format!("sha256={}", hex(&mac.finalize().into_bytes())));
        assert_ne!(sign("geheim-geheim-geheim-geheim-geheim", 1_760_781_235, b"{\"a\":1}"), sign("geheim-geheim-geheim-geheim-geheim", 1_760_781_234, b"{\"a\":1}"));
    }

    #[test]
    fn secrets_are_random_and_long() {
        let (a, b) = (new_secret().unwrap(), new_secret().unwrap());
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn only_https_with_a_secret_goes_out() {
        let p = |url: &str, secret: &str| Partner { name: "x".into(), url: url.into(), secret: secret.into(), on: true };
        let s = "0123456789abcdef0123456789abcdef";
        assert_eq!(p("https://einh-guild.de/market-api/ingest.php", s).problem(), None);
        assert!(p("http://einh-guild.de/market-api/ingest.php", s).problem().unwrap().contains("https://"));
        assert_eq!(p("http://127.0.0.1:9/x", s).problem(), None, "this PC (tests)");
        assert!(p("einh-guild.de", s).problem().is_some());
        assert!(p("https://einh-guild.de/x", "kurz").problem().unwrap().contains("Schlüssel"));
        // The secret is never shown.
        assert!(!format!("{:?}", p("https://e.de/x", s)).contains(s));
    }

    /// Item ids, refine, maker, map code and /navi of the records; who read and sent stays out.
    #[test]
    fn records_name_the_game_item_and_place() {
        let row = |item: &str| Row { item: item.into(), price: 1000, map: "prontera market street".into(), pos: Some((152, 87)), merchant: "Annex".into(), ..Default::default() };
        let r = record(7, 1, &row("Elunium"));
        assert_eq!((r.base_item.as_str(), r.item_id, r.item_ids.clone(), r.refine), ("Elunium", Some(985), vec![985], 0));
        assert_eq!((r.map.as_deref(), r.map_code, r.navi.as_deref(), r.x, r.y), (Some("Prontera Market Street"), Some("prt_mk_g1"), Some("/navi prt_mk_g1 152/87"), Some(152), Some(87)));
        assert_eq!((r.merchant.as_deref(), r.shop.as_deref(), r.source, r.kind), (Some("Annex"), None, "store", "vending"));
        // A name of several ids (the weapon with other slots): all of them, none picked.
        let r = record(8, 2, &row("+7 Blade"));
        assert_eq!((r.base_item.as_str(), r.refine, r.item_id, r.item_ids.clone()), ("Blade", 7, None, vec![1107, 500085, 500099]));
        let r = record(9, 3, &row("+8 Selling`Man's Gladius"));
        assert_eq!((r.base_item.as_str(), r.refine), ("Gladius", 8));
        assert_eq!(r.crafted, Some(Made { maker: "Selling`Man".into(), stars: None, element: None }));
        // A hit of the shop search: no merchant, map or place.
        let r = record(10, 4, &Row { item: "Elunium".into(), source: market::SEARCH.into(), shop: "Cheap Elu".into(), ..Default::default() });
        assert_eq!((r.map, r.map_code, r.navi, r.merchant, r.shop.as_deref(), r.source), (None, None, None, None, Some("Cheap Elu"), "search"));
        let text = String::from_utf8(body(&[Change { seq: 3, id: 7, row: Some(row("Elunium")) }, Change { seq: 4, id: 2, row: None }], false, "1.3.0", 5)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["delivery"], "3-4");
        assert_eq!(v["removed"], serde_json::json!([{"id": 2, "seq": 4}]));
        assert_eq!((v["offers"][0]["id"].as_i64(), v["offers"][0]["seq"].as_i64()), (Some(7), Some(3)));
        assert!(!text.contains("reader") && !text.contains("install"), "{text}");
    }

    #[test]
    fn a_site_keeps_a_batch_only_when_it_says_so() {
        assert!(kept(r#"{"ok":true,"stored":3}"#));
        assert!(!kept(r#"{"ok":false,"error":"ingest_not_configured"}"#));
        assert!(!kept("<html>Wartung</html>"));
        assert_eq!(said(r#"{"ok":false,"error":"ingest_not_configured"}"#).as_deref(), Some("ingest_not_configured"));
        assert_eq!(said("<html>"), None);
    }
}
