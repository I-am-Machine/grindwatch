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
//!   24 hours and 7 days, the last sighting, for vending shops and buying stores separately.
//! - `GET /api/v1/prices/batch?item=A&item=B`: the same for up to 100 items.
//! - `GET /api/v1/history?item=Elunium&days=30`: daily medians (UTC days).
//! - `GET /api/v1/items?q=elu`: item names with prices and what they go for, best matches first.
//! - `GET /api/v1/offers?item=Elunium&days=7`: the stores it was seen in lately (merchant, title
//!   of the store, kind, price, amount, map, last seen, options of the piece), newest first.
//! - `GET /api/v1/affixes?q=matk demon&item=wand&days=30`: pieces whose options contain all the
//!   words (without words: all pieces with options), of items whose name contains `item` (when
//!   given), newest first, with their item and store.
//! - `GET /api/v1/health`.
//! All take an optional `server=` (the server label of the prices).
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
//! live only in memory for the rate limits.

use crate::loot::Prices;
use crate::market::{self, canonical_item, daily_medians, day_date, day_of, stats, HistoryDay, ItemHit, KindStats, Observation, PriceInfo, StoreKind, Upload, UploadReply};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Largest request head.
const MAX_HEAD: usize = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Most items per batch price request, and search results.
const MAX_BATCH_ITEMS: usize = 100;
const SEARCH_LIMIT: usize = 20;
/// Stores listed for one item.
const OFFERS_LIMIT: usize = 60;
/// Daily copies of the database kept.
const BACKUPS: usize = 7;

#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// Requests per minute from one address (every endpoint).
    pub requests_per_min: u32,
    /// Uploads per minute from one installation.
    pub uploads_per_min: u32,
    /// Prices per hour from one installation, and from one address.
    pub obs_per_hour_install: u32,
    pub obs_per_hour_ip: u32,
    /// Most prices in one upload, largest body, connections at a time.
    pub max_batch: usize,
    pub max_body: usize,
    pub max_conns: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            requests_per_min: 120,
            uploads_per_min: 10,
            obs_per_hour_install: 3000,
            obs_per_hour_ip: 6000,
            max_batch: 500,
            max_body: 512 * 1024,
            max_conns: 32,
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
}

impl Options {
    pub fn new(bind: &str, db: PathBuf, key: &str) -> Self {
        let backup_dir = db.parent().map(|p| p.join("markt-sicherung"));
        Self { bind: bind.trim().to_string(), db, key: key.to_string(), limits: Limits::default(), backup_dir }
    }
}

// ---------------------------------------------------------------------------------------
// Storage

pub struct Db {
    conn: Connection,
    items: Prices,
}

fn kind_code(k: StoreKind) -> i64 {
    match k {
        StoreKind::Vending => 0,
        StoreKind::Buying => 1,
    }
}

/// A map or server label as kept: trimmed, lower case, harmless characters only.
fn label(s: Option<&str>, max: usize) -> Option<String> {
    let t = s.unwrap_or("").trim().to_lowercase();
    let ok = t.chars().count() <= max && t.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.' | '\''));
    ok.then_some(t)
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

/// Separates the options of a piece in the database.
const AFFIX_SEP: &str = " | ";

/// The options of a piece as one text: at most 6, each at most 60 characters.
fn affix_text(affixes: &[String]) -> String {
    affixes
        .iter()
        .map(|a| a.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "/").chars().filter(|c| !c.is_control()).take(60).collect::<String>())
        .filter(|a| !a.is_empty())
        .take(6)
        .collect::<Vec<_>>()
        .join(AFFIX_SEP)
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
                affixes TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS obs_item ON obs(item_key, seen_at);
            CREATE TABLE IF NOT EXISTS items (
                item_key TEXT PRIMARY KEY,
                item TEXT NOT NULL,
                count INTEGER NOT NULL,
                last_seen INTEGER NOT NULL
            );
            PRAGMA user_version = 3;",
        )
        .map_err(|e| e.to_string())?;
        // Version 1 had no store titles, version 2 no merchants and options: the columns come in.
        // The same price of two merchants within the hour is two offers.
        for (col, def) in [("shop", "TEXT NOT NULL DEFAULT ''"), ("merchant", "TEXT NOT NULL DEFAULT ''"), ("affixes", "TEXT NOT NULL DEFAULT ''")] {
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
        conn.execute_batch(
            "DROP INDEX IF EXISTS obs_once;
             DROP INDEX IF EXISTS obs_once_shop;
             CREATE UNIQUE INDEX IF NOT EXISTS obs_once_seller ON obs(item_key, kind, price, map, server, shop, merchant, hour);",
        )
        .map_err(|e| e.to_string())?;
        Ok(Db { conn, items: Prices::embedded() })
    }

    pub fn count(&self) -> u64 {
        self.conn.query_row("SELECT COUNT(*) FROM obs", [], |r| r.get::<_, i64>(0)).map_or(0, |n| n.max(0) as u64)
    }

    /// Checks and stores the prices of one upload. The same store row seen by several players
    /// within the same hour is kept once (the unique index): it is one price, not several.
    pub fn insert(&mut self, install: &str, obs: &[Observation], now: i64) -> Result<UploadReply, String> {
        let mut rep = UploadReply::default();
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        for o in obs {
            let valid = (|| {
                let item = canonical_item(&o.item, &self.items)?;
                let ok = (1..=market::MAX_PRICE).contains(&o.price)
                    && o.amount.is_none_or(|a| (1..=market::MAX_AMOUNT).contains(&a))
                    && o.seen_at >= now - market::MAX_AGE_SECS
                    && o.seen_at <= now + 600;
                let map = label(o.map.as_deref(), 40)?;
                let server = label(o.server.as_deref(), 30)?;
                ok.then_some((item, map, server))
            })();
            let Some((item, map, server)) = valid else {
                rep.rejected += 1;
                continue;
            };
            let key = item.to_lowercase();
            let (mut shop, mut merchant, affixes) = (shop_title(o.shop.as_deref()), merchant_name(o.merchant.as_deref()), affix_text(&o.affixes));
            // Trackers before 1.2.3 send the window's title "Merchant Shop - Name" as the store's.
            if merchant.is_empty() {
                if let Some(m) = market::merchant_in_title(&shop) {
                    merchant = merchant_name(Some(&m));
                    shop.clear();
                }
            }
            let hour = o.seen_at.div_euclid(3600);
            let n = tx
                .execute(
                    "INSERT OR IGNORE INTO obs (item, item_key, kind, price, amount, map, server, seen_at, hour, received_at, install, shop, merchant, affixes)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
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
                        affixes
                    ],
                )
                .map_err(|e| e.to_string())?;
            if n == 0 {
                // The same row again, now with the options of the piece read: they go with it.
                if !affixes.is_empty() {
                    tx.execute(
                        "UPDATE obs SET affixes = ?1 WHERE item_key = ?2 AND kind = ?3 AND price = ?4 AND map = ?5 AND server = ?6 AND shop = ?7 AND merchant = ?8 AND hour = ?9 AND affixes = ''",
                        params![affixes, key, kind_code(o.kind), o.price as i64, map, server, shop, merchant, hour],
                    )
                    .map_err(|e| e.to_string())?;
                }
                rep.duplicates += 1;
                continue;
            }
            rep.accepted += 1;
            tx.execute(
                "INSERT INTO items (item_key, item, count, last_seen) VALUES (?1, ?2, 1, ?3)
                 ON CONFLICT(item_key) DO UPDATE SET count = count + 1, last_seen = max(last_seen, excluded.last_seen)",
                params![key, item, o.seen_at],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(rep)
    }

    /// The name the server keeps for an item asked for (any case).
    fn item_name(&self, item: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT item FROM items WHERE item_key = ?1", params![item.trim().to_lowercase()], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Current prices of an item; `None` when nobody has seen it in a store yet.
    pub fn prices(&self, item: &str, server: &str, now: i64) -> Result<Option<PriceInfo>, String> {
        let Some(name) = self.item_name(item)? else { return Ok(None) };
        let key = name.to_lowercase();
        let kind_stats = |kind: StoreKind| -> Result<KindStats, String> {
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
            let last_seen: Option<i64> = self
                .conn
                .query_row("SELECT MAX(seen_at) FROM obs WHERE item_key = ?1 AND kind = ?2 AND (?3 = '' OR server = ?3)", params![key, kind_code(kind), server], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            Ok(KindStats { day: stats(&day), week: stats(&week), last_seen })
        };
        Ok(Some(PriceInfo { item: name.clone(), vending: kind_stats(StoreKind::Vending)?, buying: kind_stats(StoreKind::Buying)? }))
    }

    /// The stores an item was seen in during the last `days` days, newest first: one row per
    /// merchant, store, kind, price and map, with the amount of its last sighting and the
    /// options of the piece once read.
    pub fn offers(&self, item: &str, days: u32, server: &str, now: i64, limit: usize) -> Result<Option<Vec<market::Offer>>, String> {
        let Some(name) = self.item_name(item)? else { return Ok(None) };
        let mut q = self
            .conn
            .prepare(
                "SELECT shop, merchant, kind, price, amount, map, seen_at, affixes FROM obs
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
                ))
            })
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok);
        let mut out: Vec<market::Offer> = Vec::new();
        for (shop, merchant, kind, price, amount, map, seen_at, affixes) in rows {
            let kind = if kind == kind_code(StoreKind::Buying) { StoreKind::Buying } else { StoreKind::Vending };
            let price = price.max(0) as u64;
            let affixes: Vec<String> = affixes.split(AFFIX_SEP).filter(|a| !a.trim().is_empty()).map(String::from).collect();
            // Newest first: the first row of a store is its last sighting.
            if let Some(o) = out.iter_mut().find(|o| o.shop == shop && o.merchant == merchant && o.kind == kind && o.price == price && o.map == map) {
                if o.affixes.is_empty() && !affixes.is_empty() {
                    o.affixes = affixes;
                }
                continue;
            }
            if out.len() >= limit {
                continue;
            }
            out.push(market::Offer { item: String::new(), shop, merchant, affixes, kind, price, amount: amount.map(|a| a.clamp(0, u32::MAX as i64) as u32), map, seen_at });
        }
        Ok(Some(out))
    }

    /// Pieces of any item whose options contain every word of `q` (case aside), newest first: one
    /// row per item, merchant, store, kind, price and map.
    pub fn affix_search(&self, q: &str, item: &str, days: u32, server: &str, now: i64, limit: usize) -> Result<Vec<market::Offer>, String> {
        let words: Vec<String> = q.to_lowercase().split_whitespace().map(String::from).take(6).collect();
        // Without words: the newest pieces with any options.
        let first = words.first().cloned().unwrap_or_default();
        let esc: String = first.chars().flat_map(|c| if matches!(c, '%' | '_' | '\\') { vec!['\\', c] } else { vec![c] }).collect();
        let mut st = self
            .conn
            .prepare(
                "SELECT item, shop, merchant, kind, price, amount, map, seen_at, affixes FROM obs
                 WHERE affixes != '' AND lower(affixes) LIKE ?1 ESCAPE '\\' AND seen_at >= ?2 AND (?3 = '' OR server = ?3)
                   AND item_key LIKE ?4 ESCAPE '\\'
                 ORDER BY seen_at DESC LIMIT 5000",
            )
            .map_err(|e| e.to_string())?;
        let since = now - days.clamp(1, 90) as i64 * 86_400;
        let rows = st
            .query_map(params![format!("%{}%", esc), since, server, format!("%{}%", like_escape(&item.trim().to_lowercase()))], |r| {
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
                ))
            })
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok);
        let mut out: Vec<market::Offer> = Vec::new();
        for (item, shop, merchant, kind, price, amount, map, seen_at, affixes) in rows {
            let lower = affixes.to_lowercase();
            if !words.iter().all(|w| lower.contains(w.as_str())) {
                continue;
            }
            let kind = if kind == kind_code(StoreKind::Buying) { StoreKind::Buying } else { StoreKind::Vending };
            let price = price.max(0) as u64;
            if out.iter().any(|o| o.item == item && o.shop == shop && o.merchant == merchant && o.kind == kind && o.price == price && o.map == map) {
                continue;
            }
            let affixes = affixes.split(AFFIX_SEP).filter(|a| !a.trim().is_empty()).map(String::from).collect();
            out.push(market::Offer { item, shop, merchant, affixes, kind, price, amount: amount.map(|a| a.clamp(0, u32::MAX as i64) as u32), map, seen_at });
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    /// Daily medians of the last `days` days (today included), oldest first; days without
    /// prices are left out.
    pub fn history(&self, item: &str, days: u32, server: &str, now: i64) -> Result<Option<market::History>, String> {
        let Some(name) = self.item_name(item)? else { return Ok(None) };
        let since = (day_of(now) - days.clamp(1, 365) as i64 + 1) * 86_400;
        let mut q = self
            .conn
            .prepare("SELECT seen_at, price, kind FROM obs WHERE item_key = ?1 AND seen_at >= ?2 AND (?3 = '' OR server = ?3) ORDER BY seen_at LIMIT 500000")
            .map_err(|e| e.to_string())?;
        let rows: Vec<(i64, i64, i64)> = q
            .query_map(params![name.to_lowercase(), since, server], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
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
    /// and Enriched Elunium. An empty `q` gives the most seen items.
    pub fn search(&self, q: &str, limit: usize) -> Result<Vec<ItemHit>, String> {
        let q = q.trim().to_lowercase();
        if !q.is_empty() {
            let mut st = self.conn.prepare("SELECT item, count, last_seen FROM items").map_err(|e| e.to_string())?;
            let mut all: std::collections::HashMap<String, ItemHit> = st
                .query_map([], |r| Ok(ItemHit { item: r.get(0)?, count: r.get::<_, i64>(1)?.max(0) as u64, last_seen: r.get(2)?, price: None, buying: false }))
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .map(|h| (h.item.clone(), h))
                .collect();
            let names: Vec<(String, u64)> = all.values().map(|h| (h.item.clone(), h.count)).collect();
            return Ok(crate::itemsearch::rank_in(&q, &names, limit).into_iter().filter_map(|(n, _)| all.remove(&n)).collect());
        }
        let esc: String = q.chars().flat_map(|c| if matches!(c, '%' | '_' | '\\') { vec!['\\', c] } else { vec![c] }).collect();
        let mut st = self
            .conn
            .prepare(
                "SELECT item, count, last_seen FROM items WHERE item_key LIKE ?1 ESCAPE '\\'
                 ORDER BY (item_key LIKE ?2 ESCAPE '\\') DESC, count DESC, item_key LIMIT ?3",
            )
            .map_err(|e| e.to_string())?;
        let hits = st
            .query_map(params![format!("%{}%", esc), format!("{}%", esc), limit as i64], |r| {
                Ok(ItemHit { item: r.get(0)?, count: r.get::<_, i64>(1)?.max(0) as u64, last_seen: r.get(2)?, price: None, buying: false })
            })
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        Ok(hits)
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
    db: Mutex<Db>,
    key: String,
    limits: Limits,
    rate: Mutex<RateLimiter>,
    conns: AtomicUsize,
    stop: AtomicBool,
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
        let shared = Arc::new(Shared {
            db: Mutex::new(db),
            key: opts.key.clone(),
            limits: opts.limits.clone(),
            rate: Mutex::new(RateLimiter::default()),
            conns: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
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

    pub fn stop(mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop, which then sees the flag.
        let wake = if self.addr.ip().is_unspecified() { SocketAddr::new(IpAddr::from([127, 0, 0, 1]), self.addr.port()) } else { self.addr };
        let _ = TcpStream::connect_timeout(&wake, Duration::from_secs(1));
        for t in self.threads.drain(..) {
            let _ = t.join();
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
            let _ = write_response(&mut stream, &Response::error(503, "busy"));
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
    body: String,
    retry_after: Option<u64>,
}

impl Response {
    fn json(status: u16, v: &impl serde::Serialize) -> Self {
        Self { status, body: serde_json::to_string(v).unwrap_or_else(|_| "{}".into()), retry_after: None }
    }

    fn error(status: u16, msg: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": msg }))
    }

    fn limited(secs: u64) -> Self {
        Self { retry_after: Some(secs), ..Self::error(429, "rate limit") }
    }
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
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

fn write_response(stream: &mut TcpStream, r: &Response) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nX-Content-Type-Options: nosniff\r\n",
        r.status,
        reason(r.status),
        r.body.len()
    );
    if let Some(s) = r.retry_after {
        head.push_str(&format!("Retry-After: {}\r\n", s));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(r.body.as_bytes())?;
    stream.flush()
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

fn read_request(stream: &mut TcpStream, max_body: usize) -> Result<Request, Response> {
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
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Response::error(400, "incomplete body")),
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(_) => return Err(Response::error(408, "timeout")),
        }
    }
    body.truncate(len);
    let (path, qs) = target.split_once('?').unwrap_or((target, ""));
    let query = qs
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (url_decode(k), url_decode(v))
        })
        .collect();
    Ok(Request { method: method.to_string(), path: url_decode(path), query, headers, body })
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
    let resp = match read_request(&mut stream, shared.limits.max_body) {
        Ok(req) => route(&req, client_ip(peer.ip(), &req), shared, Instant::now(), chrono::Utc::now().timestamp()),
        Err(r) => r,
    };
    let _ = write_response(&mut stream, &resp);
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
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|mut db| db.insert(&up.install, &up.observations, unix)) {
                Ok(rep) => Response::json(200, &rep),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/prices") => {
            let Some(item) = req.param("item").filter(|i| !i.trim().is_empty() && i.len() <= 100) else { return Response::error(400, "item missing") };
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.prices(item, &server, unix)) {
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
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.history(item, days, &server, unix)) {
                Ok(Some(h)) => Response::json(200, &h),
                Ok(None) => Response::error(404, "no prices for this item"),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/offers") => {
            let Some(item) = req.param("item").filter(|i| !i.trim().is_empty() && i.len() <= 100) else { return Response::error(400, "item missing") };
            let days = req.param("days").and_then(|d| d.parse::<u32>().ok()).unwrap_or(7).clamp(1, 30);
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.offers(item, days, &server, unix, OFFERS_LIMIT)) {
                Ok(Some(offers)) => Response::json(200, &serde_json::json!({ "offers": offers })),
                Ok(None) => Response::error(404, "no prices for this item"),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/affixes") => {
            let q: String = req.param("q").unwrap_or("").chars().take(60).collect();
            let item: String = req.param("item").unwrap_or("").chars().take(60).collect();
            let days = req.param("days").and_then(|d| d.parse::<u32>().ok()).unwrap_or(30).clamp(1, 90);
            match shared.db.lock().map_err(|e| e.to_string()).and_then(|db| db.affix_search(&q, &item, days, &server, unix, OFFERS_LIMIT)) {
                Ok(offers) => Response::json(200, &serde_json::json!({ "offers": offers })),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/items") => {
            let q: String = req.param("q").unwrap_or("").chars().take(60).collect();
            let found = shared.db.lock().map_err(|e| e.to_string()).and_then(|db| {
                let mut hits = db.search(&q, SEARCH_LIMIT)?;
                // What each goes for, so the list shows prices without opening every item.
                for h in hits.iter_mut() {
                    if let Ok(Some(p)) = db.prices(&h.item, &server, unix) {
                        h.price = p.value();
                        h.buying = p.vending.week.is_none() && p.buying.week.is_some();
                    }
                }
                Ok(hits)
            });
            match found {
                Ok(items) => Response::json(200, &serde_json::json!({ "items": items })),
                Err(_) => Response::error(500, "storage failed"),
            }
        }
        ("GET", "/api/v1/health") | ("GET", "") => {
            let stored = shared.db.lock().map_or(0, |d| d.count());
            Response::json(200, &serde_json::json!({ "ok": true, "service": "Grindwatch Marktserver", "version": env!("CARGO_PKG_VERSION"), "stored": stored }))
        }
        (_, "/api/v1/observations" | "/api/v1/prices" | "/api/v1/prices/batch" | "/api/v1/history" | "/api/v1/offers" | "/api/v1/affixes" | "/api/v1/items" | "/api/v1/health") => Response::error(405, "method not allowed"),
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
        Options { bind: "127.0.0.1:0".into(), db: temp_db(tag), key: key.into(), limits, backup_dir: None }
    }

    fn o(item: &str, price: u64, kind: StoreKind, ago: i64) -> Observation {
        Observation { item: item.into(), price, amount: Some(2), kind, map: Some("prontera".into()), server: None, shop: None, merchant: None, affixes: Vec::new(), seen_at: chrono::Utc::now().timestamp() - ago }
    }

    fn upload(url: &str, key: Option<&str>, install: &str, obs: Vec<Observation>) -> market_net::Reply {
        let body = serde_json::to_vec(&Upload { install: install.into(), client: "test".into(), observations: obs }).unwrap();
        let headers: Vec<(&str, &str)> = key.map(|k| vec![("X-Market-Key", k)]).unwrap_or_default();
        market_net::post_json(&format!("{}/api/v1/observations", url), &headers, &body, Duration::from_secs(5)).unwrap()
    }

    fn get(url: &str, path: &str) -> market_net::Reply {
        market_net::get(&format!("{}{}", url, path), &[], Duration::from_secs(5)).unwrap()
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
        assert_eq!(rows, [("".to_string(), "Annex".to_string()), ("Cheap Hammers".to_string(), "".to_string()), ("".to_string(), "Seller_9".to_string())]);
        drop(db);
        assert_eq!(Db::open(&path).unwrap().count(), 3, "opening again changes nothing");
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
        assert_eq!(db.count(), 1, "old prices stay");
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
        // The merchant and, read later from the item window, the options of the piece.
        let wand = |affixes: &[&str]| Observation {
            merchant: Some("Shopkeeper_7".into()),
            affixes: affixes.iter().map(|a| a.to_string()).collect(),
            seen_at: now - 30,
            ..o("Arc Wand", 2_599_999, StoreKind::Vending, 30)
        };
        assert_eq!(db.insert(INSTALL, &[wand(&[])], now).unwrap().accepted, 1);
        assert_eq!(db.insert(INSTALL, &[wand(&["MATK +23", "Variable Casting Time -10%"])], now).unwrap().duplicates, 1, "the same row");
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
        // An older tracker's upload: the window's title as the store's title.
        let old = Observation { shop: Some("Merchant Shop—Annex".into()), seen_at: now - 20, ..o("Arc Wand", 3_000_000, StoreKind::Vending, 20) };
        db.insert(INSTALL, &[old], now).unwrap();
        let offers = db.offers("Arc Wand", 7, "", now, 60).unwrap().unwrap();
        assert_eq!((offers[0].merchant.as_str(), offers[0].shop.as_str()), ("Annex", ""));
        drop(db);
        assert_eq!(Db::open(&path).unwrap().count(), 10, "opening again changes nothing");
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
        let all: serde_json::Value = serde_json::from_str(&get(&url, "/api/v1/items?q=").body).unwrap();
        assert_eq!(all["items"].as_array().unwrap().len(), 2);
        let none: serde_json::Value = serde_json::from_str(&get(&url, "/api/v1/items?q=%25").body).unwrap();
        assert_eq!(none["items"].as_array().unwrap().len(), 0, "a % is no wildcard");

        assert_eq!(get(&url, "/api/v1/health").status, 200);
        assert_eq!(get(&url, "/nope").status, 404);
        assert_eq!(get(&url, "/api/v1/observations").status, 405);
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
        assert!(r.retry_after.is_some_and(|s| (1..=60).contains(&s)));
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
        let req = Request { method: "GET".into(), path: "/".into(), query: vec![], headers: vec![("cf-connecting-ip".into(), "203.0.113.7".into())], body: vec![] };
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

    #[test]
    fn a_taken_port_is_reported() {
        let first = Server::start(opts("port1", "", Limits::default())).unwrap();
        let mut second = opts("port2", "", Limits::default());
        second.bind = first.addr().to_string();
        let err = Server::start(second).err().unwrap();
        assert!(err.contains("lässt sich nicht öffnen"), "{}", err);
        first.stop();
    }

    #[test]
    fn the_tracker_uploads_its_queue() {
        let srv = Server::start(opts("worker", "k", Limits::default())).unwrap();
        let dir = std::env::temp_dir().join(format!("grindwatch_market_worker_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = crate::config::MarketConfig { server_url: format!("http://{}", srv.addr()), upload_key: "k".into(), ..Default::default() };
        let mut w = market::Worker::new(cfg, None, dir.clone());
        w.command(market::Cmd::Observe(vec![o("Elunium", 100_000, StoreKind::Vending, 30), o("Elunium", 100_000, StoreKind::Vending, 20), o("Jellopy", 12, StoreKind::Buying, 10)]));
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
}
