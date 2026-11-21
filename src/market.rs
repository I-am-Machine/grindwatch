//! Market prices from player stores, collected by every tracker that has sharing on and kept in
//! one database on the PC that runs the market server (see `market_server`).
//!
//! What a price is: an item with its unit price as a vending shop (a player sells) or a buying
//! store (a player buys) shows it, read by OCR from a store window on the screen (see
//! `market_ocr`): another player's store the player opened, or the player's own. Nothing else
//! goes out: no character names, no chat; only item, price, amount, the kind of store, the
//! title of another player's store, the map, an optional server label and the time. The server
//! keeps the store titles for a history by merchant; its API does not hand them out yet.
//!
//! This module holds the data types shared by tracker and server, the item names, the price
//! statistics, and the market thread of the tracker: it takes what the engine read, drops
//! repeats of the same store, keeps the rest in `markt-warteschlange.json` until the server took
//! it, runs the server when this PC is the one that collects, and answers the "Markt" page.

use crate::config::MarketConfig;
use crate::loot::Prices;
use crate::mapshare::{self, MapDetail, MapRank, MapUpload, Piece, RankingReply};
use crate::market_net::{self, enc, NetError};
use crate::{tr, trf};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Highest price a store can show (vending is capped at one billion Zeny).
pub const MAX_PRICE: u64 = 1_000_000_000;
/// Largest stack in the game.
pub const MAX_AMOUNT: u32 = 30_000;
/// The same store row (kind, item, price, map) is taken once in each hour of this length (UTC
/// hours, as the server keeps one row per offer and hour): a store looked at again and again is
/// one price, not many. In the next hour a store still there counts again: the price still holds.
/// Up to 1.3.140 a row was taken once in six hours, so a store looked at again within them never
/// reached the server (Bergerman at 08:40 and 12:20 on 17.10.2026: the second look was nowhere).
pub const DEDUP_SECS: i64 = 3600;
/// Prices waiting for the server are kept this long (the server takes nothing older).
pub const MAX_AGE_SECS: i64 = 14 * 86_400;
/// Most prices kept waiting; the oldest go first.
const MAX_PENDING: usize = 5000;
/// Pieces of equipment not stored for want of their item window, kept for the market page.
pub const UNCHECKED_KEPT: usize = 5;
/// Prices per upload.
pub const BATCH: usize = 200;
/// Waiting prices go out this long after the last upload at the latest: a store just read is in
/// the market page while the player still stands at it (up to 1.3.83 they waited up to two
/// minutes, 16.10.2026: four of five stores read missed in the market page). At most six uploads
/// a minute, below the server's ten (`market_server::Limits::uploads_per_min`).
const UPLOAD_GAP: Duration = Duration::from_secs(10);
/// After a failed upload the next comes this long after (or later, see `backoff`).
const UPLOAD_EVERY: Duration = Duration::from_secs(120);
/// The first try again after a failed upload of prices, doubled with every further failure up
/// to `BACKOFF_MAX`. The server's PC restarts for every release, a few seconds each time: up to
/// 1.3.138 the first try again came a minute after, and the prices read in that time waited for
/// it.
const RETRY_FIRST: Duration = Duration::from_secs(10);
const BACKOFF_MAX: Duration = Duration::from_secs(1800);
const TIMEOUT: Duration = Duration::from_secs(15);
/// Market prices of the price list are asked again after this long.
const BATCH_REFRESH: Duration = Duration::from_secs(600);
pub const QUEUE_FILE: &str = "markt-warteschlange.json";
/// Prices taken are on disk this long after at the latest, before an upload that may hang: a
/// tracker that dies or is closed while the server is away keeps them (up to 1.3.140 every 30 s).
const QUEUE_SAVE_GAP: Duration = Duration::from_secs(2);
/// Where the market server listens by default: this PC only (a tunnel on it forwards).
pub const DEFAULT_BIND: &str = "127.0.0.1:8787";
pub const DB_FILE: &str = "markt.sqlite";
/// Header carrying the upload key.
pub const KEY_HEADER: &str = "X-Market-Key";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoreKind {
    /// A vending shop: a player sells.
    Vending,
    /// A buying store: a player buys.
    Buying,
}

impl StoreKind {
    pub fn word(self) -> &'static str {
        match self {
            StoreKind::Vending => "vending",
            StoreKind::Buying => "buying",
        }
    }

    /// The kind named by `w` as `word` writes it ("vending", "buying").
    pub fn of_word(w: &str) -> Option<Self> {
        [StoreKind::Vending, StoreKind::Buying].into_iter().find(|k| k.word() == w)
    }
}

/// One price seen in a store.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    /// The market name: the item's name with the refine in front ("+7 Blade").
    pub item: String,
    /// Zeny per piece.
    pub price: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<u32>,
    pub kind: StoreKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Title of another player's store (the sign above the merchant), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shop: Option<String>,
    /// The character who sells or buys: the name in the window's title ("Merchant Shop - Name").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merchant: Option<String>,
    /// Random options of this piece of gear, as its item window lists them ("MATK +23").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affixes: Vec<String>,
    /// The cards in the piece, from its name ("Double Kingbird Gakkung Bow": two Archer Skeleton
    /// Cards, see `cards`); `item` is then the item without them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<String>,
    /// Where the row was read: empty for a store opened in the game, `SEARCH` for a hit of the
    /// game's shop search (store title, item, amount and price, but no merchant and no map).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// The item window of this piece was read: its options and enchants are known, also when
    /// there are none. A piece of gear (`gear`) without this says nothing about its worth and
    /// is not kept by the server.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checked: bool,
    /// Which of `affixes` are the enchantments in the piece's slots (its last ones), the others
    /// being its item window's random options: recorded since 1.3.52 (a name tells neither: an
    /// item window shows "DEF +17" in its middle option box, a slot may hold a "DEF"
    /// enchantment). `None` from older trackers and for rows without an item window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enchants: Option<Vec<String>>,
    /// The piece's slots as its item window shows them, left to right: `SLOT_EMPTY`, `SLOT_OTHER`
    /// (a card's picture), or the enchantment in it by its name (since 1.3.55).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<Vec<String>>,
    /// Where the character stood when the store's window was read: the map cells (x, y) the
    /// client prints under the minimap (`minimap::position`). A store's window opens on a click
    /// on its merchant, who stands within sight of there. None for a hit of the Shop Search
    /// (its store stands elsewhere), where the coordinates were not readable, and from older
    /// trackers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<(u16, u16)>,
    /// Unix seconds.
    pub seen_at: i64,
    /// The character whose game window the row was read in, so the server's operator can tell
    /// whose tracker sent what (`Offer::reader`, shown on the server's PC only). None while that
    /// window's name is unread, and from older trackers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader: Option<String>,
}

/// A slot of `Observation::slots` without card or enchantment, and one with a card's picture.
pub const SLOT_EMPTY: &str = "-";
pub const SLOT_OTHER: &str = "*";

/// `Observation::source` of a hit of the game's shop search.
pub const SEARCH: &str = "search";

/// Whether the row may go out as the market server keeps it: a store's row only with a map of
/// the game, which it then names in full (`mapnames::canonical`: "Prontera Market S" →
/// "Prontera Market Street"); a read that is no map ("Proht a Market S") or fits several stays
/// here. A hit of the shop search has no map and goes as it is.
pub fn full_map(o: &mut Observation) -> bool {
    if o.source == SEARCH {
        return true;
    }
    match o.map.as_deref().and_then(crate::mapnames::canonical) {
        Some(m) => {
            o.map = Some(m);
            true
        }
        None => false,
    }
}

impl Observation {
    /// What makes two observations the same store row (the same row with its options read is
    /// news: it goes out again).
    fn dedup_key(&self) -> String {
        // Pieces of gear alike go as one row with their number, sent again as it grows.
        let pieces = if self.checked { format!("|{}", self.amount.unwrap_or(1)) } else { String::new() };
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}{pieces}",
            self.kind.word(),
            self.item.to_lowercase(),
            self.price,
            self.map.as_deref().unwrap_or("").to_lowercase(),
            self.server.as_deref().unwrap_or("").to_lowercase(),
            self.shop.as_deref().unwrap_or("").to_lowercase(),
            self.merchant.as_deref().unwrap_or("").to_lowercase(),
            self.affixes.join("|").to_lowercase(),
            self.cards.join("|").to_lowercase(),
            self.source,
            self.checked
        )
    }
}

// ---------------------------------------------------------------------------------------
// Item names

/// The merchant's name in the title of a store window: "Merchant Shop - dashangren" (the
/// client's vending window; OCR may make the hyphen a dash, drop the spaces or read a speck in
/// front as letters). `None` for any other title, and for the title alone (see [`store_title`]).
pub fn merchant_in_title(title: &str) -> Option<String> {
    title_and_merchant(title).map(|(_, name)| name).filter(|name| !name.is_empty())
}

/// Whether a line is the title of another player's store: one that names its merchant (see
/// [`merchant_in_title`]), or the client's title alone, "Merchant Shop - " or "Buying Store - ",
/// as the title bar read from its pixels gives it where the name after it could not be read
/// (`market_ocr::pixel_title`): the window is another player's store, its merchant unknown.
pub fn store_title(title: &str) -> bool {
    title_and_merchant(title).is_some()
}

/// Whether a line is the title of another player's vending window, "Merchant Shop - <name>" (see
/// [`merchant_in_title`]) or the title alone whose name could not be read ([`store_title`]): only
/// that window has it. The player's own is "My Vending Shop", an NPC's "Shop Items".
pub fn vending_title(title: &str) -> bool {
    title_and_merchant(title).is_some_and(|(vending, _)| vending)
}

/// The mark in front of a store's title whose first words another window covered, as the title bar
/// read from its pixels gives it (`market_ocr::pixel_title_covered`): "…Shop - 100Merchant". Never
/// alone (`market_ocr::UNREAD_TAIL`, the same sign alone, is a name's unread second line).
pub const COVERED_TITLE: char = '…';

/// The tails a store's title shows where another window covers its first words: each title of
/// [`STORE_TITLES`] from a later word on ("Shop - " of "Merchant Shop - ", "Laden - " of "Händler
/// Laden - "), each with the kind of window it ends the title of, `Some(true)` for a vending
/// window's, `None` where titles of both kinds end so ("Shop - " also ends "Buying Shop - ").
pub fn title_tails() -> Vec<(&'static str, Option<bool>)> {
    let mut tails: Vec<(&'static str, Option<bool>)> = Vec::new();
    for (t, vending) in STORE_TITLES {
        for (i, _) in t.match_indices(' ') {
            let tail = &t[i + 1..];
            if !tail.starts_with(char::is_alphabetic) {
                continue;
            }
            match tails.iter_mut().find(|(s, _)| *s == tail) {
                Some((_, kind)) if *kind != Some(vending) => *kind = None,
                Some(_) => {}
                None => tails.push((tail, Some(vending))),
            }
        }
    }
    tails
}

/// The merchant of a store's title whose first words another window covered ("…Shop - 100Merchant",
/// see [`COVERED_TITLE`]), and the kind of window its tail tells where it tells one (see
/// [`title_tails`]): the name after the longest tail the title shows. -Sandra-'s skill bar lay over
/// the "Merchant" of "Merchant Shop - 100Merchant" (8.11.2026 18:34:20): the whole title was not
/// found, no merchant was read, and the Tower Keeper Card for 160,000,000 z went nowhere.
pub fn covered_title(title: &str) -> Option<(Option<bool>, String)> {
    let rest = title.trim().strip_prefix(COVERED_TITLE)?;
    let (tail, kind) = title_tails().into_iter().filter(|(t, _)| rest.starts_with(t)).max_by_key(|(t, _)| t.len())?;
    let name: String = rest[tail.len()..].split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
    (name.chars().filter(|c| c.is_alphanumeric()).count() >= 2).then_some((kind, name))
}

/// The titles as the client draws them, letter for letter, each with whether it is a vending
/// window's (else a buying store's), in every language of the client written in Latin letters
/// (`data\msgstringtable_ml.csv`: `MSI_ITEM_MERCHANT_STORE`, `MSI_BUYINGSTORE_SHOPWND_TITLE`;
/// a German client's "Händler Laden - TurkishCat", 17.10.2026). The title bar read from its
/// pixels (`uifont`, see `market_ocr::read_window`) gives exactly these.
pub const STORE_TITLES: [(&str, bool); 17] = [
    ("Merchant Shop - ", true),
    ("Buying Shop - ", false),
    ("Buying Store - ", false),
    // de
    ("Händler Laden - ", true),
    ("Kaufstand - ", false),
    // fr
    ("Boutique du marchand - ", true),
    ("Stand d'achat - ", false),
    // es, es (Latin America)
    ("Tienda de objetos del Comerciante - ", true),
    ("Tienda de compra - ", false),
    ("Tienda de objetos de Comerciante - ", true),
    ("Tienda de compras - ", false),
    // pt
    ("Itens de Mercador na Loja - ", true),
    ("Loja de compras - ", false),
    // id
    ("Toko Merchant - ", true),
    ("Vending Shop - ", false),
    // tr
    ("Tüccar Eşya Dükkân - ", true),
    ("Satın alma tezgahı - ", false),
];

/// [`merchant_in_title`], and whether the title is a vending window's ("Merchant Shop") rather
/// than a buying store's; the name empty for the client's title alone (see [`store_title`]).
fn title_and_merchant(title: &str) -> Option<(bool, String)> {
    let t = title.trim();
    if let Some((_, vending)) = STORE_TITLES.into_iter().find(|(p, _)| t == p.trim_end()) {
        return Some((vending, String::new()));
    }
    // The client's own title, letter for letter: the name after it as it stands, "~Broterwerb~"
    // with its tildes (18255_panel.png). Only a read that is off somewhere gets the signs an OCR
    // puts between the dash and the name taken off.
    let exact = STORE_TITLES.into_iter().find_map(|(p, vending)| t.strip_prefix(p).map(|rest| (vending, rest)));
    let (vending, rest) = match exact {
        Some(x) => x,
        None => {
            let lower = t.to_lowercase();
            // Where a prefix starts, at most a few characters in.
            let found = ["merchant shop", "merchantshop", "buying shop", "buyingshop", "buying store", "buyingstore"]
                .iter()
                .filter_map(|p| lower.find(p).filter(|&i| lower[..i].chars().count() <= 4).map(|i| (i, *p)))
                .min_by_key(|x| x.0);
            // Lower case keeps the byte positions of these ASCII words.
            let (vending, rest) = match found {
                Some((at, p)) => (p.starts_with("merchant"), t.get(at + p.len()..)?),
                None => {
                    let (at, vending) = garbled_shop_prefix(t)?;
                    (vending, t.get(at..)?)
                }
            };
            (vending, rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '—' | '‐' | '−' | ':' | '~' | '_' | '=' | '\u{fffd}')))
        }
    };
    let name: String = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
    (name.chars().filter(|c| c.is_alphanumeric()).count() >= 2).then_some((vending, name))
}

/// Where the dash after "Merchant Shop" (or "Buying Shop") ends when the OCR read the words a
/// letter or two off ("Merchant op—Lisel_Hexe": the title bar's gradient cost it the "Sh";
/// "Buyinq Shop� Ragnar", 16.10.2026, the dash read as a sign of no font), and whether it is a
/// vending window's. Only with the dash or such a sign, and only as close to the title as two
/// slips: "Merchant Bob - Cheap" is no title bar.
fn garbled_shop_prefix(t: &str) -> Option<(usize, bool)> {
    const DASHES: [char; 8] = ['-', '–', '—', '‐', '−', '~', '=', '\u{fffd}'];
    t.char_indices().filter(|(_, c)| DASHES.contains(c)).map(|(i, _)| i).find_map(|i| {
        let head: String = t[..i].chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
        // A speck read in front ("s— Merchant op— X").
        [("merchantshop", 'm', true), ("buyingshop", 'b', false), ("buyingstore", 'b', false)].into_iter().find_map(|(title, first, vending)| {
            let from = head.find(first).filter(|&m| m <= 3)?;
            (strsim::levenshtein(&head[from..], title) <= 2).then_some((i, vending))
        })
    })
}

/// Splits "+7 Blade" into the refine and the rest.
pub fn split_refine(name: &str) -> (Option<u8>, &str) {
    let t = name.trim();
    if let Some(rest) = t.strip_prefix('+') {
        let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if (1..=2).contains(&digits) {
            let after = &rest[digits..];
            if after.starts_with(' ') {
                if let Ok(r) = rest[..digits].parse::<u8>() {
                    return (Some(r), after.trim_start());
                }
            }
        }
    }
    (None, t)
}

/// Drops the slots ("Blade [4]" → "Blade"); the item has them anyway. A word in brackets in front
/// is part of the name ("[Costume] Kumamon Doll", "[Event] …"): the game has the costume of many
/// a piece ("[Costume] Nordfeld Platinum Helm" is no Nordfeld Platinum Helm).
fn strip_slots(s: &str) -> String {
    let t = s.trim_start();
    if let Some(end) = t.strip_prefix('[').and_then(|r| r.find(']')).map(|i| i + 2) {
        let word = &t[1..end - 1];
        if word.chars().any(char::is_alphabetic) && !word.chars().any(|c| c.is_ascii_digit()) {
            return format!("[{}] {}", word.trim(), strip_slots(&t[end..])).trim().to_string();
        }
    }
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The market name of an item read in a store window: the known item the OCR'd name stands for
/// (slips mended, slots dropped) with the refine in front, "+7 Blade". `None` for anything that is
/// no item of the game: OCR crumbs and anything else must not get into the shared prices. The
/// cards of a piece with cards ("Bloody Blade") are left out; `market_piece` keeps them.
pub fn market_item(raw: &str, db: &mut Prices) -> Option<String> {
    market_piece(raw, db).map(|(item, _)| item)
}

/// The refine of an OCR'd name and the rest without its slots: "+7 Blade [4]" is (7, "Blade").
/// OCR reads "+ 7 Blade" and "+7Blade" now and then: the refine belongs to the plus.
pub fn refine_and_base(raw: &str) -> (Option<u8>, String) {
    let t = raw.trim().replace('＋', "+");
    let t = match t.strip_prefix('+').map(str::trim_start) {
        Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => format!("+{}", rest),
        _ => t,
    };
    let t = match t.strip_prefix('+') {
        Some(rest) => {
            let d = rest.chars().take_while(|c| c.is_ascii_digit()).count();
            if (1..=2).contains(&d) && !rest[d..].starts_with(' ') {
                format!("+{} {}", &rest[..d], &rest[d..])
            } else {
                t.clone()
            }
        }
        None => t.clone(),
    };
    let (refine, rest) = split_refine(&t);
    (refine, strip_slots(rest))
}

/// A piece forged by a Blacksmith or brewed by an Alchemist, as the RO Zero client names it:
/// the star crumbs of a forged weapon, the maker's name, a genitive s, the element of a forged
/// weapon and the item, without apostrophe and mostly without spaces: "Lisel_HexesGladius"
/// ("Lisel_Hexe" drawn blue, "sGladius" black), "BanditosEmbryo", "Very Very Very
/// StrongBanditosFinger", "Very Very StrongNamelesss Wind..." (Zerato's axe, 17.10.2026). The
/// client puts it together from its texts (`msgstringtable`): `MSI_ONE_STARPIECE` ("Very Strong")
/// to `MSI_THREE_STARPIECE`, the name, then `MSI_MANUFACTURED_NORMAL_ITEM` ("s") or
/// `MSI_MANUFACTURED_FIRE_ITEM` ("s Fire"; Ice, Wind, Earth alike), then the item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crafted {
    /// The market name, the refine in front ("+7 Gladius").
    pub item: String,
    /// Who made it.
    pub maker: String,
    /// "Very Strong", "Very Very Strong" or "Very Very Very Strong": star crumbs forged in.
    pub stars: Option<String>,
    /// "Fire", "Ice", "Earth" or "Wind": the element forged in.
    pub element: Option<String>,
    /// The maker as the game drew it, read letter for letter from the pixels: not what the OCR
    /// made of it ("Sellings Man" for "Selling`Man", MesoMaker's +8 Gladius at 14,999,999 z on
    /// 17.10.2026), nor the client's stand-in for a name it has not loaded yet
    /// ([`nameless_maker`]). A piece goes out only with its maker so (the user's rule: no name
    /// rather than a wrong one).
    pub sure: bool,
}

/// The longest name a character may have (and so a maker): 23 characters.
pub const MAKER_MAX: usize = 23;

/// The affix of a crafted piece that names its maker: "Hergestellt von Fresh2Sell".
pub const MADE_BY: &str = "Hergestellt von ";

/// What the client draws in place of a maker's name it has not got from the game's server yet
/// (`MSI_NAMELESS_USER` of msgstringtable_ml.csv, every client language): "Nameless's Embryo"
/// for a few tenths of a second, then the maker's ("Fresh2Sell" in Sell.all.and.Nothing's store,
/// 17.10.2026 15:34:54 and :55). No maker: up to 1.3.163 such rows went out as made by
/// "Nameless", and the server kept them over the real maker's row of the same hour.
pub const NAMELESS_MAKERS: [&str; 11] = ["Nameless", "Unbekannt", "Sans nom", "Sem Nome", "Anónimo", "Sin nombre", "Tanpa nama", "İsimsiz", "Unknown", "未知", "무명"];

/// Whether a maker's name, as a row or window shows it (cut short with "..." too), is the
/// client's stand-in for one not known yet ([`NAMELESS_MAKERS`]).
pub fn nameless_maker(maker: &str) -> bool {
    let key = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let k = key(maker);
    NAMELESS_MAKERS.iter().any(|n| key(n) == k)
}

/// The star crumbs' words at the start of a crafted piece's name (the refine taken off): "Very
/// Very Very Strong", spaced or glued to what follows ("StrongBandito"). With the rest of the
/// name: the maker's, the element and the item.
pub fn forge_words(base: &str) -> (Option<String>, &str) {
    forge_words_of(base, !crate::kurznamen::get().is_empty())
}

/// [`forge_words`], with the short words of a client whose names `tools/kurznamen.py` shortened
/// where `short`: "VS ", "VVS " and "VVVS " (always with the space: no character's name starts
/// with one, so "VS Bob" is no maker; the OCR may read "VV" as "W"). Never on another client:
/// there a maker may be named "VS Bob".
fn forge_words_of(base: &str, short: bool) -> (Option<String>, &str) {
    static STARS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static SHORT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let stars_re = STARS.get_or_init(|| regex::Regex::new(r"(?i)^((?:very\s*){1,3})strong\s*").unwrap());
    if let Some(c) = stars_re.captures(base) {
        let n = c[1].to_lowercase().matches("very").count();
        return (Some(format!("{}Strong", "Very ".repeat(n))), &base[c[0].len()..]);
    }
    if short {
        let short_re = SHORT.get_or_init(|| regex::Regex::new(r"^([VW]{1,3})S\s+").unwrap());
        if let Some(c) = short_re.captures(base) {
            let n: usize = c[1].chars().map(|v| if v == 'W' { 2 } else { 1 }).sum();
            if (1..=3).contains(&n) {
                return (Some(format!("{}Strong", "Very ".repeat(n))), &base[c[0].len()..]);
            }
        }
    }
    (None, base)
}

/// The elements a weapon is forged with, as the English client names them after the maker's
/// genitive ("s Fire", `MSI_MANUFACTURED_FIRE_ITEM` and its kin).
pub const FORGE_ELEMENTS: [&str; 4] = ["Fire", "Ice", "Wind", "Earth"];

/// The crafted piece ([`Crafted`]) a name stands for when it is no item of the game itself
/// (`market_piece` fails on it); `None` for anything else. For an item window's title: in a
/// store's row such a piece is no plain one (a forged Gladius has no slots, star crumbs and an
/// element add to its price), so `market_piece` leaves it out of the shared prices.
///
/// The item is what follows an "s" right after the maker's name (a letter, a digit or "_") and
/// right before a capital, leftmost first, or a forged element after that "s" ("s Wind",
/// spaced from the item or not). Names of the game with a genitive ("Guard's Boots", "Orc's
/// Fang") are no crafted pieces, also with the apostrophe lost ("GuardsBoots").
/// The maker is a name a character may have, 23 characters at most, each one a name may have
/// ([`crate::uifont::name_char`]): what the OCR made of a name it read in part ("ery Very Very
/// StrongSellroy" with the cursor over the "V" in 4136_panel.png, "Very Very Very Strlé
/// ongSellroy" in 178844_panel.png for a name wrapped after "Str") is no maker, and no maker is
/// better than a wrong one. The maker is never `sure` here: only the caller knows where the
/// name came from.
pub fn crafted_piece(raw: &str, db: &mut Prices) -> Option<Crafted> {
    let (refine, base) = refine_and_base(raw);
    if refine.is_some_and(|r| r > 20) {
        return None;
    }
    let (stars, rest) = forge_words(&base);
    let b = rest.as_bytes();
    for i in 2..b.len().saturating_sub(1) {
        // The maker's last letter may be one beyond ASCII ("Jörgü" + "sGladius").
        let last = rest.get(..i).and_then(|m| m.chars().next_back());
        if !(b[i] == b's' && last.is_some_and(|c| c.is_alphanumeric() || c == '_')) {
            continue;
        }
        // The element after the genitive "s", spaced in front, from the item or not.
        let after = &rest[i + 1..];
        let element = FORGE_ELEMENTS.iter().find(|e| after.strip_prefix(' ').and_then(|a| a.strip_prefix(**e)).is_some_and(|a| a.starts_with(|c: char| c == ' ' || c.is_ascii_uppercase())));
        let tail = match element {
            Some(e) => after[1 + e.len()..].trim_start(),
            None if after.starts_with(|c: char| c.is_ascii_uppercase()) => after,
            None => continue,
        };
        let maker = rest[..i].trim();
        if maker.chars().count() > MAKER_MAX || !maker.chars().all(crate::uifont::name_char) {
            continue;
        }
        // Cut short by the window ("Lisel_HexesGladi..."): the one item that starts so.
        let cut = tail.trim_end().trim_end_matches(['.', '…', ' ']);
        let name = if cut.len() < tail.trim_end().len() { db.game_item_starting(cut) } else { db.game_item(tail) };
        let Some(name) = name.filter(|n| cut.chars().filter(|c| c.is_alphabetic()).count() >= 4 && maker.chars().filter(|c| c.is_alphanumeric()).count() >= 2 && crate::gear::may_be_crafted(n)) else { continue };
        if element.is_none() && db.possessive_item_like(&base, &name) {
            continue;
        }
        return Some(Crafted { item: with_refine(refine, &name), maker: maker.to_string(), stars, element: element.map(|e| e.to_string()), sure: false });
    }
    None
}

/// The crafted piece an upload's options tell ([`MADE_BY`]): its maker, star crumbs and element,
/// and how many of the options they take; `None` for a piece no maker is named of.
pub fn made_by(affixes: &[String]) -> Option<(String, Option<String>, Option<String>, usize)> {
    let maker = affixes.first()?.strip_prefix(MADE_BY)?.trim().to_string();
    let mut n = 1;
    let stars = affixes.get(n).filter(|a| forge_words(a).0.as_deref() == Some(a.trim()) && forge_words(a).1.is_empty()).map(|a| a.trim().to_string());
    n += stars.is_some() as usize;
    let element = affixes.get(n).and_then(|a| FORGE_ELEMENTS.iter().find(|e| a.trim() == **e)).map(|e| e.to_string());
    n += element.is_some() as usize;
    Some((maker, stars, element, n))
}

/// A crafted piece's full name as the market keeps it: what its name in the game says, with the
/// maker's genitive written out: refine, star crumbs, "<Maker>'s", element, item ("+8 Selling`Man's
/// Gladius", "+9 Very Very Very Strong Bonkji's Saber", "Sumosell's Embryo"; the client draws
/// "+8 Selling`MansGladius"). Pieces of one item by different makers are offers of their own, as
/// the game names them.
pub fn crafted_name(c: &Crafted) -> String {
    let (refine, base) = split_refine(&c.item);
    let mut name = String::new();
    if let Some(r) = refine.filter(|r| *r > 0) {
        name.push_str(&format!("+{r} "));
    }
    for words in [c.stars.as_deref(), Some(&format!("{}'s", c.maker.trim())), c.element.as_deref()].into_iter().flatten() {
        name.push_str(words);
        name.push(' ');
    }
    name.push_str(base);
    name
}

/// A maker's name as the market takes it: a name a character may have ([`MAKER_MAX`] characters,
/// each one [`crate::uifont::name_char`], two letters or digits among them), or the start of one
/// the client cut ("Bonkji...", see `market_ocr::CutName`); never the client's stand-in.
pub fn maker_ok(m: &str) -> bool {
    let shown = m.strip_suffix("...").unwrap_or(m);
    let n = shown.chars().count();
    (1..=MAKER_MAX).contains(&n) && shown.chars().all(crate::uifont::name_char) && shown.chars().filter(|c| c.is_alphanumeric()).count() >= 2 && shown.trim() == shown && !nameless_maker(shown)
}

/// The crafted piece a full name stands for as [`crafted_name`] writes it, each part checked:
/// the item one of the game (`item` gives its name as the market keeps it), the maker one a
/// character may have ([`maker_ok`]). The maker's genitive is the leftmost "'s " after which the
/// rest is an item (with the element in front): "Selling`Man's Sage's Diary", "Bob's Mom's
/// Gladius".
pub fn crafted_from_name(name: &str, item: &dyn Fn(&str) -> Option<String>) -> Option<Crafted> {
    let (refine, rest) = split_refine(name);
    // An item of the game with a genitive of its own ("Guard's Boots") is none.
    if refine.is_some_and(|r| r > 20) || item(rest).is_some() {
        return None;
    }
    let (stars, rest) = match forge_words(rest) {
        // Spelt as `crafted_name` writes them.
        (Some(s), r) if rest.starts_with(&format!("{s} ")) => (Some(s), r),
        (Some(_), _) => return None,
        (None, r) => (None, r),
    };
    for (i, _) in rest.match_indices("'s ") {
        let (maker, tail) = (&rest[..i], &rest[i + 3..]);
        if !maker_ok(maker) {
            continue;
        }
        let forged = FORGE_ELEMENTS.iter().find_map(|e| tail.strip_prefix(*e).and_then(|t| t.strip_prefix(' ')).and_then(|t| item(t)).map(|base| (Some(e.to_string()), base)));
        // Only a weapon or no gear ("Hunter's Cap" is no Cap of a Hunter, see `gear::may_be_crafted`).
        if let Some((element, base)) = forged.or_else(|| item(tail).map(|base| (None, base))).filter(|(_, base)| crate::gear::may_be_crafted(base)) {
            return Some(Crafted { item: with_refine(refine, &base), maker: maker.to_string(), stars, element, sure: true });
        }
    }
    None
}

/// The item of a crafted piece's full name ([`crafted_name`]) with its refine ("+8 Gladius" of
/// "+8 Selling`Man's Gladius"), where `item` knows it; the name itself for any other.
pub fn crafted_item(name: &str, item: &dyn Fn(&str) -> Option<String>) -> String {
    crafted_from_name(name, item).map_or_else(|| name.to_string(), |c| c.item)
}

/// `market_item` and the cards named in the piece's name ("+9 Double Kingbird Gakkung Bow":
/// "+9 Gakkung Bow" with two Archer Skeleton Cards). A name the window cut short ("+9 Double
/// Kingbird Gakkung B...") is the one item whose name starts that way.
pub fn market_piece(raw: &str, db: &mut Prices) -> Option<(String, Vec<String>)> {
    piece(raw, db, false)
}

/// [`market_piece`] for the name of a store's row, which may also have lost a thin letter
/// ("Muffer": Muffler, see `Prices::game_item_thin`).
pub fn market_piece_in_row(raw: &str, db: &mut Prices) -> Option<(String, Vec<String>)> {
    piece(raw, db, true)
}

/// The pieces a name the window cut short may stand for where [`market_piece`] finds none for
/// sure: the client's items whose names go on as the name starts (`Prices::items_cut_from`: not
/// the NPC list's names, no bound items), each with the refine in front and the cards its words
/// name. "Athletic Subjugation Team..." (10001_panel.png) is the start of Subjugation Team Boots,
/// Subjugation Team's Armor, Ring and Shoulder Belt, each with a Kukre Card; "+9 Hard
/// Subjugation Team..." the same at +9 with a Pupa Card. For a reader
/// that tells them apart by something else the row shows: the item's picture left of a row of the
/// Shop Search (see `market_ocr`). Empty for a name that is not cut, and for one of which not even
/// the start of an item is shown ("Double Bloo...").
pub fn market_piece_choices(raw: &str, db: &mut Prices) -> Vec<(String, Vec<String>)> {
    let (refine, base) = refine_and_base(raw);
    let (base, cut_short) = uncut(base);
    if !cut_short || refine.is_some_and(|r| r > 20) || base.chars().filter(|c| c.is_alphabetic()).count() < 3 {
        return Vec::new();
    }
    // The whole name the start of an item's, or card words and the start of the item's after
    // them (a card word cut short behind the item leaves the item whole, see `split_cut`).
    let mut out: Vec<(String, Vec<String>)> = db.items_cut_from(&base).into_iter().map(|n| (with_refine(refine, &n), Vec::new())).collect();
    let (cards, rest, card_cut) = crate::cards::split_cut(&base);
    if !cards.is_empty() {
        let items = if card_cut { db.game_item(&rest).into_iter().collect() } else { db.items_cut_from(&rest) };
        out.extend(items.into_iter().map(|n| (with_refine(refine, &n), cards.clone())));
    }
    out
}

/// A name without the dots where the window cut it ("Gakkung B...", "Gakkung B…", the OCR also
/// ".." or ". . ."), and whether it is cut: so, or with a bracket left open ("Elemental Converter
/// (F" is the Fire one, never the plain "Elemental Converter" of the NPC list).
fn uncut(base: String) -> (String, bool) {
    let cut = base.trim_end().trim_end_matches(['.', '…', ' ']);
    let cut_short = cut.len() + 2 <= base.trim_end().len() || base.trim_end().ends_with('…');
    let base = if cut_short { cut.to_string() } else { base };
    let cut_short = cut_short || base.matches('(').count() > base.matches(')').count();
    (base, cut_short)
}

fn piece(raw: &str, db: &mut Prices, thin: bool) -> Option<(String, Vec<String>)> {
    let (refine, base) = refine_and_base(raw);
    let (base, cut_short) = uncut(base);
    if refine.is_some_and(|r| r > 20) || base.chars().filter(|c| c.is_alphabetic()).count() < 3 {
        return None;
    }
    // Cut short, or ending in a bit of a word (the dots may be lost in the cleaning): the one
    // item whose name starts that way.
    let item = |db: &mut Prices, name: &str| {
        let stub = name.split_whitespace().count() >= 2 && name.split_whitespace().last().is_some_and(|w| w.chars().count() <= 3);
        if cut_short {
            db.item_cut_from(name)
        } else {
            db.game_item(name).or_else(|| if stub { db.game_item_starting(name) } else { None }).or_else(|| if thin { db.game_item_thin(name) } else { None })
        }
    };
    // A name in another language of the client, letter for letter ("Nordfeld-Bier" of a German
    // client, 17.10.2026): the item under its English name, as the market keeps it. Before the
    // loose match, which would bend it into some English item; never over an English name.
    if !cut_short && db.exact_game_item(&base).is_none() {
        if let Some(name) = db.foreign_item(&base) {
            return Some((with_refine(refine, &name), Vec::new()));
        }
    }
    if let Some(name) = item(db, &base) {
        return Some((with_refine(refine, &name), Vec::new()));
    }
    // A name cut short in its last card word ("Helm of Nord..."): the item before it is whole.
    let (cards, rest, card_cut) = if cut_short {
        crate::cards::split_cut(&base)
    } else {
        let (cards, rest) = crate::cards::split(&base);
        (cards, rest, false)
    };
    if cards.is_empty() {
        return None;
    }
    let name = if card_cut { db.game_item(&rest) } else { item(db, &rest) }?;
    Some((with_refine(refine, &name), cards))
}

/// The item a name stands for that the OCR read one letter off where the name is too short for
/// the loose match of `market_piece` ("+7 Muffer" for "+7 Muffler": an item window draws the "fl"
/// tight): the one item of the game a single letter added, dropped or changed away from it, with
/// the refine in front. For an item window's title only (its "Type" line says it is an item);
/// names of six letters and more, no cards, and only when no other item is as close.
pub fn item_one_slip(raw: &str, db: &mut Prices) -> Option<String> {
    let (refine, base) = refine_and_base(raw);
    if refine.is_some_and(|r| r > 20) || raw.contains(['[', '(', ')', ']']) {
        return None;
    }
    let k: Vec<char> = base.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    if k.len() < 6 || !k.iter().all(|c| c.is_ascii_alphanumeric()) || db.exact_game_item(&base).is_some() {
        return None;
    }
    const SIGNS: &str = "abcdefghijklmnopqrstuvwxyz0123456789";
    let mut variants: Vec<String> = Vec::new();
    for i in 0..=k.len() {
        for c in SIGNS.chars() {
            // Added before position i, and position i changed.
            variants.push(k[..i].iter().chain(std::iter::once(&c)).chain(k[i..].iter()).collect());
            if i < k.len() && k[i] != c {
                variants.push(k[..i].iter().chain(std::iter::once(&c)).chain(k[i + 1..].iter()).collect());
            }
        }
        if i < k.len() {
            variants.push(k[..i].iter().chain(k[i + 1..].iter()).collect());
        }
    }
    let mut hits: Vec<String> = variants.iter().filter_map(|v| db.exact_game_item(v)).collect();
    hits.sort_by_key(|n| n.to_lowercase());
    hits.dedup_by_key(|n| n.to_lowercase());
    match hits.as_slice() {
        [one] => Some(with_refine(refine, one)),
        _ => None,
    }
}

/// The cards an upload names: each a card of the game (or several a card word may stand for,
/// "Poring Card / Lunatic Card"), at most four.
pub fn canonical_cards(cards: &[String], db: &Prices) -> Option<Vec<String>> {
    if cards.len() > 4 {
        return None;
    }
    cards
        .iter()
        .map(|c| {
            let parts: Option<Vec<String>> = c.split(" / ").map(|p| db.exact_game_item(p).filter(|n| n.ends_with(" Card"))).collect();
            parts.map(|p| p.join(" / "))
        })
        .collect()
}

fn with_refine(refine: Option<u8>, name: &str) -> String {
    match refine {
        Some(r) if r > 0 => format!("+{} {}", r, name),
        _ => name.to_string(),
    }
}

/// The server's check of an uploaded name: an item of the game exactly (case and signs aside),
/// with an optional refine; returns the name as the server keeps it.
pub fn canonical_item(name: &str, db: &Prices) -> Option<String> {
    if name.len() > 80 || name.chars().any(|c| c.is_control()) {
        return None;
    }
    let (refine, rest) = split_refine(name);
    if refine.is_some_and(|r| r > 20) || rest.chars().filter(|c| c.is_alphabetic()).count() < 3 {
        return None;
    }
    let base = db.exact_game_item(rest)?;
    Some(with_refine(refine, &base))
}

/// A name the market kept up to 1.3.234 in the NPC price table's spelling ("VIT Exchange
/// Stone(Lower)", "+7 Sting hat") as the game spells it ("VIT Exchange Stone (Lower)", "+7 Sting
/// Hat", see `loot::as_in_game`); `None` for a name spelled so already or no item's.
pub fn game_spelling(name: &str) -> Option<String> {
    let (_, rest) = split_refine(name);
    let game = crate::loot::as_in_game(rest);
    (game != rest).then(|| format!("{}{game}", &name[..name.trim_end().len() - rest.len()]))
}

// ---------------------------------------------------------------------------------------
// Statistics, shared by the server (computing) and the tracker (showing)

/// Median, range and count of prices.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub median: u64,
    pub min: u64,
    pub max: u64,
    pub count: u32,
}

/// One kind of store for one item: the last 24 hours, the last 7 days, the last sighting ever.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KindStats {
    pub day: Option<Stats>,
    pub week: Option<Stats>,
    pub last_seen: Option<i64>,
    /// The price of that last sighting as it was read (no outlier left out); of several pieces
    /// read in the same second the lowest sold, the highest bought (servers before 1.3.161: none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_price: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PriceInfo {
    pub item: String,
    pub vending: KindStats,
    pub buying: KindStats,
}

impl PriceInfo {
    /// The price an item is valued at: the median of the vending shops of the last 7 days, else
    /// of the buying stores.
    pub fn value(&self) -> Option<u64> {
        self.vending.week.as_ref().or(self.buying.week.as_ref()).map(|s| s.median)
    }

    /// The best price of the last 7 days, as the market page shows it: the lowest of the vending
    /// shops, else the highest of the buying stores (prices more than ten times off the median
    /// left out, see [`stats`]).
    pub fn best(&self) -> Option<u64> {
        self.vending.week.as_ref().map(|s| s.min).or_else(|| self.buying.week.as_ref().map(|s| s.max))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DayStat {
    pub median: u64,
    pub count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HistoryDay {
    /// "2026-10-13" (UTC).
    pub date: String,
    pub vending: Option<DayStat>,
    pub buying: Option<DayStat>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    pub item: String,
    pub days: Vec<HistoryDay>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemHit {
    pub item: String,
    pub count: u64,
    pub last_seen: i64,
    /// What it goes for: the lowest price of the vending shops of the last 7 days, else the
    /// highest of the buying stores (older servers send the median; before 1.2.2 none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<u64>,
    /// The price is from buying stores (nobody sold it in the last 7 days).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub buying: bool,
    /// The price it was really seen at at `last_seen` (see `KindStats::last_price`), not only
    /// in the last 7 days (servers before 1.3.161: none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_price: Option<u64>,
    /// `last_price` is of a buying store.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub last_buying: bool,
    /// The entry stands for the pieces of the item with exactly `cards` and `affixes` (also
    /// none), not for all of it: a search with `variants=1` lists every combination of cards of a
    /// piece of gear, and every set of random options and enchants, as an entry of its own, with
    /// its own price (servers before 1.3.51 list each item once).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub variant: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affixes: Vec<String>,
    /// Which of `affixes` are enchantments (see `Observation::enchants`), if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enchants: Option<Vec<String>>,
    /// In the list of one entry per item (`group=1`, the view "Nach Item"): how many entries of
    /// pieces alike the item of gear has, the rows the list with `variants=1` would show for it
    /// (its sets of cards and options of the last 30 days; of one kind of store, those of that
    /// kind's stores in the last 7 days). `None` for materials and cards, gear not seen in that
    /// time, and from older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_count: Option<u64>,
}

/// A piece's random options and its enchantments, apart, as the tracker read them
/// (`Observation::enchants`, the last of the affixes). `None` where that was not recorded (rows
/// of trackers before 1.3.52): which is which is then not known, and not guessed from the names,
/// which options and enchantments share (an item window shows "DEF +17" in its middle option box,
/// and a slot may hold a "DEF" enchantment).
pub fn options_and_enchants<'a>(affixes: &'a [String], enchants: Option<&[String]>) -> Option<(Vec<&'a str>, Vec<&'a str>)> {
    let e = enchants.filter(|e| e.len() <= affixes.len() && affixes[affixes.len() - e.len()..] == **e)?;
    let (options, slots) = affixes.split_at(affixes.len() - e.len());
    Some((options.iter().map(String::as_str).collect(), slots.iter().map(String::as_str).collect()))
}

/// What the market page opens from its search: an item, or (`variant`) only its pieces with
/// exactly these cards and options (see `ItemHit::variant`); `enchants` only tells which of the
/// options are enchantments, and is no part of what is opened.
#[derive(Clone, Debug, Default)]
pub struct Pick {
    pub item: String,
    pub variant: bool,
    pub cards: Vec<String>,
    pub affixes: Vec<String>,
    pub enchants: Option<Vec<String>>,
}

impl PartialEq for Pick {
    fn eq(&self, o: &Pick) -> bool {
        (&self.item, self.variant, &self.cards, &self.affixes) == (&o.item, o.variant, &o.cards, &o.affixes)
    }
}

impl Eq for Pick {}

impl Pick {
    /// All of an item.
    pub fn item(item: &str) -> Pick {
        Pick { item: item.to_string(), ..Default::default() }
    }

    pub fn of(h: &ItemHit) -> Pick {
        Pick { item: h.item.clone(), variant: h.variant, cards: h.cards.clone(), affixes: h.affixes.clone(), enchants: h.enchants.clone() }
    }

    /// The pieces of an offer alike to it: its item with its cards and, for a piece of gear,
    /// its options.
    pub fn of_piece(item: &str, o: &Offer) -> Pick {
        if crate::gear::is_gear(item) {
            Pick { item: item.to_string(), variant: true, cards: o.cards.clone(), affixes: o.affixes.clone(), enchants: o.enchants.clone() }
        } else {
            Pick::item(item)
        }
    }

    /// What the answer is kept under (`MarketState::detail.key`): the item's name for all of it.
    pub fn key(&self) -> String {
        if self.variant {
            format!("{}\u{1}{}\u{1}{}", self.item, self.cards.join("\u{2}"), self.affixes.join("\u{2}"))
        } else {
            self.item.clone()
        }
    }

    /// The query of the item's prices, history and offers on the server: the item, and for a
    /// variant its cards and options.
    pub fn query(&self) -> String {
        let mut q = format!("item={}", enc(&self.item));
        if self.variant {
            q.push_str("&variant=1");
            for c in &self.cards {
                q.push_str(&format!("&card={}", enc(c)));
            }
            for a in &self.affixes {
                q.push_str(&format!("&affix={}", enc(a)));
            }
        }
        q
    }

    /// The name the page shows: as the game names the piece with its card ("+9 Hard Subjugation
    /// Team's Armor", see `cards::name`), else the item with its cards in brackets.
    pub fn name(&self) -> String {
        if self.cards.is_empty() {
            return self.item.clone();
        }
        crate::cards::name(&self.item, &self.cards).unwrap_or_else(|| format!("{} [{}]", self.item, self.cards.join(", ")))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UploadReply {
    pub accepted: u32,
    pub duplicates: u32,
    pub rejected: u32,
    /// Spans of the EXP bar stored new (map uploads since 22.10.2026).
    #[serde(default)]
    pub stretches: u32,
    /// On the server: the items (lower case) whose offers the upload stored or completed, for the
    /// market page of its PC (`market_server::OnStored`). Not sent.
    #[serde(skip)]
    pub items: Vec<String>,
}

/// The body of an upload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Upload {
    pub install: String,
    #[serde(default)]
    pub client: String,
    pub observations: Vec<Observation>,
}

/// Median of sorted values (the mean of the middle two for an even count).
pub fn median(sorted: &[u64]) -> Option<u64> {
    let n = sorted.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(sorted[n / 2]),
        _ => Some((sorted[n / 2 - 1] + sorted[n / 2]) / 2),
    }
}

/// Median, lowest and highest price. The range leaves out prices more than ten times off the
/// median: one typo of a seller (or a misread digit) would otherwise be the "lowest price" for a
/// week, while the median does not care. The count is of all prices.
pub fn stats(prices: &[u64]) -> Option<Stats> {
    let mut v = prices.to_vec();
    v.sort_unstable();
    let med = median(&v)?;
    let (lo, hi) = (med / 10, med.saturating_mul(10));
    let kept: Vec<u64> = v.iter().copied().filter(|p| (lo..=hi).contains(p)).collect();
    Some(Stats { median: med, min: *kept.first().unwrap_or(&med), max: *kept.last().unwrap_or(&med), count: v.len() as u32 })
}

/// Day number (UTC) of Unix seconds.
pub fn day_of(secs: i64) -> i64 {
    secs.div_euclid(86_400)
}

pub fn day_date(day: i64) -> String {
    chrono::DateTime::from_timestamp(day * 86_400, 0).map_or_else(String::new, |d| d.format("%Y-%m-%d").to_string())
}

/// Median and count per day (UTC) of (time, price) pairs, oldest day first.
pub fn daily_medians(obs: &[(i64, u64)]) -> Vec<(i64, DayStat)> {
    let mut by_day: BTreeMap<i64, Vec<u64>> = BTreeMap::new();
    for (t, p) in obs {
        by_day.entry(day_of(*t)).or_default().push(*p);
    }
    by_day
        .into_iter()
        .filter_map(|(d, mut v)| {
            v.sort_unstable();
            Some((d, DayStat { median: median(&v)?, count: v.len() as u32 }))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------
// The waiting prices

/// Prices waiting for the server, and what was taken lately (to drop repeats); kept in
/// `markt-warteschlange.json` so nothing is lost by a restart or a server that is down.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Queue {
    pub pending: Vec<Observation>,
    /// Dedup key → when it was taken (Unix seconds).
    pub recent: BTreeMap<String, i64>,
    /// The prices read, those the server took and those it refused on the local day `day`
    /// ("2026-10-17"): what the market page says the player gave today. A count since the start
    /// said "0 gesendet" to a player whose tracker had just installed an update (Jaypie,
    /// 17.10.2026: four restarts in 25 minutes).
    pub day: String,
    pub counts: DayCounts,
}

/// See [`Queue::day`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DayCounts {
    pub taken: u64,
    pub sent: u64,
    pub rejected: u64,
}

/// The local day ("2026-10-17") the queue counts the player's prices for ([`Queue::count`]).
fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

impl Queue {
    /// Adds `more` to the counts of the local day `today` (another day starts from nothing);
    /// returns the day's counts.
    pub fn count(&mut self, today: &str, more: DayCounts) -> DayCounts {
        if self.day != today {
            (self.day, self.counts) = (today.to_string(), DayCounts::default());
        }
        let c = &mut self.counts;
        (c.taken, c.sent, c.rejected) = (c.taken + more.taken, c.sent + more.sent, c.rejected + more.rejected);
        *c
    }

    pub fn load(path: &Path) -> Self {
        crate::config::load_json_or_keep(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::config::save_json(path, self)
    }

    /// Takes an observation unless the same store row, seen in the same hour, was taken already
    /// (`DEDUP_SECS`); returns whether it was new. `now`: Unix seconds.
    pub fn add(&mut self, o: Observation, now: i64) -> bool {
        self.prune(now);
        let key = o.dedup_key();
        if self.recent.get(&key).is_some_and(|t| t.div_euclid(DEDUP_SECS) == o.seen_at.div_euclid(DEDUP_SECS)) {
            return false;
        }
        self.recent.insert(key, o.seen_at);
        self.pending.push(o);
        if self.pending.len() > MAX_PENDING {
            let over = self.pending.len() - MAX_PENDING;
            self.pending.drain(..over);
        }
        true
    }

    /// Forgets old repeats and prices the server would not take any more.
    pub fn prune(&mut self, now: i64) {
        self.recent.retain(|_, t| now - *t < 2 * DEDUP_SECS && *t <= now + 600);
        self.pending.retain(|o| now - o.seen_at < MAX_AGE_SECS);
    }

    /// The oldest waiting prices, at most `BATCH`.
    pub fn batch(&self) -> &[Observation] {
        &self.pending[..self.pending.len().min(BATCH)]
    }

    /// The first `n` went to the server.
    pub fn sent(&mut self, n: usize) {
        self.pending.drain(..n.min(self.pending.len()));
    }
}

/// Rows read in a store window while the character's map was not known (not read since the
/// last warp or relog, see the engine): they wait for it here, per client window, and go out
/// with it once it is read. A loading screen, the lobby, another character or another map
/// confirmed drops them: they were read somewhere else. The server keeps no price without a map.
#[derive(Debug, Default)]
pub struct Held {
    /// The rows and the tick they were read at.
    rows: Vec<(Observation, f64)>,
}

/// How long rows wait for the map at most.
pub const HELD_SECS: f64 = 1800.0;
/// Most rows waiting per client window; the oldest go first.
const HELD_MAX: usize = 500;

impl Held {
    pub fn add(&mut self, rows: impl IntoIterator<Item = Observation>, now: f64) {
        self.rows.extend(rows.into_iter().map(|o| (o, now)));
        if self.rows.len() > HELD_MAX {
            let over = self.rows.len() - HELD_MAX;
            self.rows.drain(..over);
        }
    }

    /// The rows waiting, with `map` put in; those read longer than `HELD_SECS` ago are dropped.
    pub fn take(&mut self, map: &str, now: f64) -> Vec<Observation> {
        std::mem::take(&mut self.rows)
            .into_iter()
            .filter(|(_, at)| now - at <= HELD_SECS)
            .map(|(mut o, _)| {
                o.map = Some(map.to_string());
                o
            })
            .collect()
    }

    /// [`Held::take`] of the rows read at `from` or later only; the others go on waiting.
    pub fn take_from(&mut self, map: &str, now: f64, from: f64) -> Vec<Observation> {
        let (later, before): (Vec<_>, Vec<_>) = std::mem::take(&mut self.rows).into_iter().partition(|(_, at)| *at >= from);
        self.rows = before;
        Held { rows: later }.take(map, now)
    }

    pub fn clear(&mut self) {
        self.rows.clear();
    }

    /// Drops the rows read before `at` (another map's); how many.
    pub fn drop_before(&mut self, at: f64) -> usize {
        let before = self.rows.len();
        self.rows.retain(|(_, t)| *t >= at);
        before - self.rows.len()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The rows waiting, as they are (to keep them over a restart, see [`HeldSaved`]).
    pub fn rows(&self) -> Vec<Observation> {
        self.rows.iter().map(|(o, _)| o.clone()).collect()
    }

    /// Rows read before this run of the tracker (see [`HeldSaved`]): each waits from when it was
    /// read (`seen_at`), on the engine's clock whose `now` is `unix_now`, so it ticks before the
    /// start (below 0) and [`Held::drop_before`] with 0 takes exactly these.
    pub fn add_saved(&mut self, rows: Vec<Observation>, now: f64, unix_now: i64) {
        let rows = rows.into_iter().map(|o| {
            let at = now - (unix_now - o.seen_at).max(0) as f64;
            (o, at.min(-1.0))
        });
        self.rows.extend(rows);
        if self.rows.len() > HELD_MAX {
            let over = self.rows.len() - HELD_MAX;
            self.rows.drain(..over);
        }
    }
}

/// Rows a game window had waiting for its map when the tracker closed, kept in [`HELD_FILE`] in
/// the data folder. Every update restarts the tracker, on the PC with the market server with
/// every release (eight times from 12:10 to 13:24 on 17.10.2026), and up to 1.3.142 the rows
/// waiting went with it: the 8 rows of lessMW read at 12:52:27, ten seconds after the start of
/// 1.3.137, were gone with the restart for 1.3.138 at 12:57:43. A window gets them back after a
/// restart when it is the same game window (its handle stays while the game runs), the pause was
/// short ([`HELD_RESTORE_SECS`]: a warp in it would not be seen), and, once its name is read, the
/// same character; then they wait for the map as before (`Held`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeldSaved {
    pub hwnd: isize,
    /// The character the window showed, when its name was confirmed.
    pub char: Option<String>,
    pub rows: Vec<Observation>,
    /// When it was saved (unix seconds).
    pub saved: i64,
}

pub const HELD_FILE: &str = "markt-wartend.json";
/// Longest pause of the tracker after which rows waiting are taken over: an update's restart
/// takes 10 to 20 seconds.
pub const HELD_RESTORE_SECS: i64 = 90;

/// The rows waiting of the windows (none: the file goes).
pub fn save_held(path: &Path, held: &[HeldSaved]) -> std::io::Result<()> {
    if held.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    crate::config::save_json(path, &held.to_vec())
}

/// The rows waiting when the tracker closed, of a pause of at most [`HELD_RESTORE_SECS`], each
/// read at most [`HELD_SECS`] ago.
pub fn load_held(path: &Path, unix_now: i64) -> Vec<HeldSaved> {
    let all: Vec<HeldSaved> = crate::config::load_json_or_keep(path);
    all.into_iter()
        .filter(|h| (0..=HELD_RESTORE_SECS).contains(&(unix_now - h.saved)))
        .map(|mut h| {
            h.rows.retain(|o| (unix_now - o.seen_at) as f64 <= HELD_SECS);
            h
        })
        .filter(|h| !h.rows.is_empty())
        .collect()
}

/// A random id for this installation: the server's rate limits count per installation. It says
/// nothing about the player or the PC.
pub fn new_install_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    // Every RandomState is seeded from the system's random source.
    (0..2u64)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(nanos);
            h.write_u32(std::process::id());
            format!("{:016x}", h.finish())
        })
        .collect()
}

// ---------------------------------------------------------------------------------------
// The market thread of the tracker

/// Where the prices go and the "Markt" page asks: the own server when it runs, else the URL from
/// `GRINDWATCH_MARKET_URL` or the settings. Without a trailing '/'.
pub fn server_url(cfg: &MarketConfig, own: Option<std::net::SocketAddr>) -> Option<String> {
    if let Some(a) = own {
        let ip = if a.ip().is_unspecified() {
            if a.is_ipv4() {
                "127.0.0.1".to_string()
            } else {
                "[::1]".to_string()
            }
        } else if a.is_ipv6() {
            format!("[{}]", a.ip())
        } else {
            a.ip().to_string()
        };
        return Some(format!("http://{}:{}", ip, a.port()));
    }
    let env = std::env::var("GRINDWATCH_MARKET_URL").ok().filter(|u| !u.trim().is_empty());
    let url = env.unwrap_or_else(|| cfg.server_url.clone());
    let url = url.trim().trim_end_matches('/').to_string();
    if !url.is_empty() {
        return Some(url);
    }
    default_server()
}

/// Where the common market server is, as the download page says (`markt.json`): set without a
/// new version when the server moves.
pub const DEFAULT_SERVER_FILE: &str = "https://vmd211150.contaboserver.net/markt.json";
const DEFAULT_REFRESH: Duration = Duration::from_secs(6 * 3600);
static DEFAULT_SERVER: Mutex<Option<String>> = Mutex::new(None);

/// The common market server built in: since 3.11.2026 the Linux VM that collects for everyone
/// (`docs/marktserver.md`, "Auf der Linux-VM"; before, the operator's PC through Tailscale Funnel
/// as `https://simulatedworlds.tail54f3fd.ts.net`). `markt.json` on the server
/// (`DEFAULT_SERVER_FILE`) overrides it, so it can move without a new version.
pub const BUILTIN_SERVER: &str = "https://vmd211150.contaboserver.net";

/// The common market server: from the download page once read, else the built-in one.
pub fn default_server() -> Option<String> {
    DEFAULT_SERVER.lock().unwrap_or_else(|e| e.into_inner()).clone().or_else(|| Some(BUILTIN_SERVER.to_string()))
}

/// The address in `markt.json` (`{"server_url": "https://…"}`); an empty one means none.
pub fn parse_default_server(json: &str) -> Option<Option<String>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let url = v.get("server_url")?.as_str()?.trim().trim_end_matches('/').to_string();
    if url.is_empty() {
        return Some(None);
    }
    let ok = url.starts_with("https://") && url.len() <= 200 && url[8..].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '/'));
    ok.then_some(Some(url))
}

/// An answer the "Markt" page waits for.
#[derive(Clone, Debug, Default)]
pub struct Query<T> {
    /// What was asked (the search text, the item).
    pub key: String,
    pub busy: bool,
    pub result: Option<Result<T, String>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemDetail {
    pub prices: PriceInfo,
    pub history: Vec<HistoryDay>,
    /// The stores it was seen in lately, newest first.
    pub offers: Vec<Offer>,
}

/// One store an item was seen in: who (the merchant's name, the store's title), what for, how
/// many, where, when last, and the options of the piece when its item window was opened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// The item, in lists across items (the search by options); empty in an item's own list.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    /// Empty: no title known.
    #[serde(default)]
    pub shop: String,
    /// Empty: not read (the own store, or an older tracker).
    #[serde(default)]
    pub merchant: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affixes: Vec<String>,
    /// Which of `affixes` are enchantments (see `Observation::enchants`), if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enchants: Option<Vec<String>>,
    /// The piece's slots in their places (see `Observation::slots`), if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<Vec<String>>,
    /// The cards in the piece (see `Observation::cards`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<String>,
    /// `SEARCH`: seen in the game's shop search, so no merchant and no map.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub kind: StoreKind,
    pub price: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<u32>,
    #[serde(default)]
    pub map: String,
    /// Where the character stood on `map` when the store's window was read (see
    /// `Observation::pos`), if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<(u16, u16)>,
    pub seen_at: i64,
    /// Who sent it, for the server's operator only (empty for everyone else): the character
    /// whose window read it (`Observation::reader`, empty from older trackers) and the first
    /// eight characters of the sending tracker's installation id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reader: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub install: String,
}

#[derive(Deserialize)]
pub(crate) struct OffersReply {
    pub offers: Vec<Offer>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ServerStatus {
    #[default]
    Off,
    /// Listening on this address, with the prices stored.
    Running { addr: String, stored: u64 },
    Failed(String),
}

/// What the window shows of the market thread.
#[derive(Clone, Debug, Default)]
pub struct MarketState {
    pub cfg: MarketConfig,
    /// On the PC with the market server: the players' trackers it heard of (version, automatic
    /// updates, what they sent), refreshed every half minute.
    pub installs: Vec<crate::market_server::InstallRow>,
    /// On the PC with the market server: the sites the market goes to (`markt-weitergabe.json`)
    /// and how it goes, as the feed tells it (see `partnerfeed`).
    pub partners: Vec<crate::partnerfeed::Status>,
    /// Prices waiting for the server.
    pub pending: usize,
    /// Prices read in stores today (repeats left out), and taken by the server ([`Queue::count`]:
    /// over restarts).
    pub taken: u64,
    pub sent: u64,
    /// Prices the server refused (unknown item, no merchant, gear without its item window; the
    /// reasons stand in `markt-abgelehnt.txt` on the server's PC), and ones it had already.
    pub rejected: u64,
    pub duplicates: u64,
    /// Pieces of equipment the stores showed that went nowhere because their item window was not
    /// read (see `market_ocr::Unchecked`), with when (Unix seconds), the newest last and the
    /// last [`UNCHECKED_KEPT`] only; and how many since the start.
    pub unchecked: Vec<(i64, crate::market_ocr::Unchecked)>,
    pub unchecked_total: u64,
    /// The last upload: when (Unix seconds) and how many the server took, or what went wrong.
    pub upload: Option<(i64, Result<u32, String>)>,
    pub server: ServerStatus,
    /// The own server on the internet through Tailscale Funnel.
    pub funnel: crate::funnel::FunnelState,
    /// Whether players reach it through Funnel, as the watch saw from outside (`funnel::watch`).
    pub funnel_reach: crate::funnel::Reach,
    pub search: Query<Vec<ItemHit>>,
    /// Pieces whose options match the search text.
    pub affix_search: Query<Vec<Offer>>,
    pub detail: Query<ItemDetail>,
    /// Map values waiting for the server, sent since the start, and the last upload of them.
    pub maps_pending: usize,
    pub maps_sent: u64,
    pub maps_upload: Option<(i64, Result<u32, String>)>,
    /// The ranking of the maps (the key is the filter asked with) and one map's details.
    pub ranking: Query<Vec<MapRank>>,
    pub map_detail: Query<MapDetail>,
    /// Market prices for the price list, by item (lower case).
    pub batch: HashMap<String, PriceInfo>,
    pub batch_items: Vec<String>,
    pub batch_at: Option<Instant>,
    /// Bumped whenever prices reached the server: an upload of this tracker the server took, or
    /// on the server's PC an upload of any tracker it stored (`market_server::OnStored`). The
    /// market page asks again then, instead of waiting for its next round.
    pub fresh: u64,
    /// The items (lower case) of those prices, each with the `fresh` it came with: an open item
    /// is asked again only when its own offers changed. The last [`FRESH_ITEMS`] or so only.
    pub fresh_items: HashMap<String, u64>,
    /// Bumped with every change, so the window can tell.
    pub ver: u64,
}

/// Items `MarketState::fresh_items` keeps about.
pub const FRESH_ITEMS: usize = 200;

impl MarketState {
    /// Prices of these items (any case) reached the server, `added` of them new to it.
    pub fn stored(&mut self, added: u64, items: impl IntoIterator<Item = String>) {
        self.fresh += 1;
        let fresh = self.fresh;
        for i in items {
            self.fresh_items.insert(i.to_lowercase(), fresh);
        }
        if self.fresh_items.len() > FRESH_ITEMS {
            let mut revs: Vec<u64> = self.fresh_items.values().copied().collect();
            revs.sort_unstable();
            let cut = revs[revs.len() - FRESH_ITEMS];
            self.fresh_items.retain(|_, r| *r >= cut);
        }
        if let ServerStatus::Running { stored, .. } = &mut self.server {
            *stored += added;
        }
        self.ver += 1;
    }
}

pub enum Cmd {
    Observe(Vec<Observation>),
    /// Pieces of equipment that went nowhere for want of their item window.
    Unchecked(Vec<crate::market_ocr::Unchecked>),
    Config(MarketConfig),
    /// Items whose name fits, of stores of that kind only when given; one entry per item
    /// (`.2`) or the pieces of gear split by cards and options.
    Search(String, Option<StoreKind>, bool),
    /// Pieces whose options contain the words (`.1`), of items whose name contains `.0`, of
    /// stores of that kind only when given.
    AffixSearch(String, String, Option<StoreKind>),
    Detail(Pick),
    Batch(Vec<String>),
    /// Upload now (tests, and a click on "Jetzt senden").
    Flush,
    /// Set up Tailscale Funnel again (after it was allowed in the account, or while players
    /// cannot reach the server through it).
    RetryFunnel,
    /// Closed pieces of map values with the character's name (see `mapshare`).
    MapPieces(Vec<(String, Piece)>),
    /// Spans of the EXP bar with the character's name (see `needbook`), sent with the map values.
    ExpStretches(Vec<(String, mapshare::Stretch)>),
    /// A character's name stayed unreadable: its name log and picture for the server.
    NameReport(crate::namereport::NameReport),
    /// A client saw stores but not one store row went out: its market log for the server.
    MarketReport(crate::marketreport::MarketReport),
    /// The ranking of the maps, with the query string of its filter ("days=30&solo=1").
    Ranking(String),
    /// One map's details, with the filter's query string.
    MapDetail(String, String),
    /// The feed of the own server to the site named so: on or off (see `partnerfeed`).
    SwitchPartner(String, bool),
    Stop,
}

/// The market thread: the waiting prices, the uploads and the server of this PC.
pub struct Worker {
    state: Arc<Mutex<MarketState>>,
    cfg: MarketConfig,
    config_path: Option<PathBuf>,
    data_dir: PathBuf,
    queue: Queue,
    queue_dirty: bool,
    next_save: Instant,
    next_upload: Instant,
    backoff: Duration,
    /// The last upload failed; when one was last tried.
    failing: bool,
    last_try: Option<Instant>,
    server: Option<crate::market_server::Server>,
    next_server_stats: Instant,
    /// A Funnel attempt runs (it may wait a while for the approval).
    funnel_busy: Arc<std::sync::atomic::AtomicBool>,
    /// The watch of the own server's Funnel from outside; a new one with every start of the
    /// server.
    funnel_watch: Arc<crate::funnel::WatchCtl>,
    /// Map values waiting for the server (`maps-warteschlange.json`), and when they are sent.
    maps: mapshare::Queue,
    maps_dirty: bool,
    next_maps_upload: Instant,
    maps_backoff: Duration,
    /// Reports of unreadable names waiting for the server, with the tries so far (see
    /// `send_name_report`), and when the next goes.
    name_reports: Vec<(crate::namereport::NameReport, u32)>,
    next_name_report: Instant,
    /// Reports of market reading where no store row went out, the same way.
    market_reports: Vec<(crate::marketreport::MarketReport, u32)>,
    next_market_report: Instant,
    /// Where the records of the market reading go, for their own thread (see `recordings_loop`).
    rec_target: Arc<Mutex<RecTarget>>,
    /// When the own logs are looked at next (`logreport`), and whether the last sending, on a
    /// thread of its own, failed (`Some(false)`: again in five minutes).
    next_log_report: Instant,
    log_report_done: Arc<Mutex<Option<bool>>>,
    /// When the queue of diagnostic pictures (`diagreport`) is looked at next, and whether a
    /// sending runs (on a thread of its own: pictures of megabytes on a slow line).
    next_diag_report: Instant,
    diag_busy: Arc<std::sync::atomic::AtomicBool>,
    /// Whether the market server asks for the debug data now (`debugreq::requested`; tests ask
    /// their own), whether it did at the last tick, and whether the logs go at once as they are
    /// (the search just began: what happened before it is what the operator wants to see).
    asked: fn() -> bool,
    was_asked: bool,
    logs_now: bool,
}

/// The server the records of the market reading go to, its key and the installation (the
/// market thread keeps it up to date, the thread of the records reads it).
#[derive(Clone, Debug, Default)]
struct RecTarget {
    url: Option<String>,
    key: String,
    install: String,
    /// The debug data go now (the player's `MarketConfig::diagnostics` and the server asks, see
    /// `debugreq`); else the records waiting go.
    diagnostics: bool,
}

/// Name reports kept waiting at most, and tries for each.
const NAME_REPORTS_KEPT: usize = 3;
const NAME_REPORT_TRIES: u32 = 5;

impl Worker {
    /// `config_path`: where changed settings are saved (`None` in tests).
    pub fn new(mut cfg: MarketConfig, config_path: Option<PathBuf>, data_dir: PathBuf) -> Self {
        // Shops are always shared; a setting from an earlier version that switched it off is undone.
        let forced = !cfg.share;
        cfg.share = true;
        if forced || cfg.install_id.is_empty() || cfg.map_secret.is_empty() {
            if cfg.install_id.is_empty() {
                cfg.install_id = new_install_id();
            }
            if cfg.map_secret.is_empty() {
                cfg.map_secret = new_install_id();
            }
            if let Some(p) = &config_path {
                let _ = crate::config::save_market(p, &cfg);
            }
        }
        let mut queue = Queue::load(&data_dir.join(QUEUE_FILE));
        queue.prune(chrono::Utc::now().timestamp());
        // Waiting since an older tracker: only what the server keeps (see `full_map`).
        queue.pending.retain_mut(full_map);
        let mut maps = mapshare::Queue::load(&data_dir.join(mapshare::QUEUE_FILE));
        maps.prune(chrono::Utc::now().timestamp());
        maps.pending.retain_mut(mapshare::full_map);
        let c = queue.count(&today(), DayCounts::default());
        // Diagnostic pictures waiting from a run before the player switched them off.
        if !cfg.diagnostics {
            crate::diagreport::clear(&data_dir);
        }
        let rec_target = RecTarget { diagnostics: cfg.diagnostics, ..Default::default() };
        let state = Arc::new(Mutex::new(MarketState {
            cfg: cfg.clone(),
            pending: queue.pending.len(),
            maps_pending: maps.pending.len(),
            taken: c.taken,
            sent: c.sent,
            rejected: c.rejected,
            ..Default::default()
        }));
        let now = Instant::now();
        let mut w = Self {
            state,
            cfg,
            config_path,
            data_dir,
            queue,
            queue_dirty: false,
            next_save: now,
            next_upload: now + Duration::from_secs(20),
            backoff: RETRY_FIRST,
            failing: false,
            last_try: None,
            server: None,
            next_server_stats: now,
            funnel_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            funnel_watch: Arc::new(crate::funnel::WatchCtl::default()),
            maps,
            maps_dirty: false,
            next_maps_upload: now + Duration::from_secs(30),
            maps_backoff: Duration::from_secs(60),
            name_reports: Vec::new(),
            next_name_report: now,
            market_reports: Vec::new(),
            next_market_report: now,
            rec_target: Arc::new(Mutex::new(rec_target)),
            next_log_report: now + crate::logreport::FIRST_AFTER,
            log_report_done: Arc::new(Mutex::new(None)),
            next_diag_report: now + Duration::from_secs(20),
            diag_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            asked: crate::debugreq::requested,
            was_asked: false,
            logs_now: false,
        };
        w.apply_server();
        w
    }

    /// The market server's wish for the debug data as the tests set it (one static for the whole
    /// process would let them disturb each other).
    #[cfg(test)]
    pub(crate) fn set_asked(&mut self, asked: fn() -> bool) {
        self.asked = asked;
    }

    /// Whether the debug data go now: the player lets them be made and the server asks.
    fn debug_sending(&self) -> bool {
        self.cfg.diagnostics && (self.asked)()
    }

    pub fn state(&self) -> Arc<Mutex<MarketState>> {
        self.state.clone()
    }

    /// The player switched the diagnostic reports off: what waits for the server goes, here and
    /// in the queue of pictures on disk (the records of the market reading on their thread, see
    /// `recordings_loop`).
    fn drop_diagnostics(&mut self) {
        self.name_reports.clear();
        self.market_reports.clear();
        crate::diagreport::clear(&self.data_dir);
    }

    fn st(&self) -> MutexGuard<'_, MarketState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn own_addr(&self) -> Option<std::net::SocketAddr> {
        self.server.as_ref().map(|s| s.addr())
    }

    fn url(&self) -> Option<String> {
        server_url(&self.cfg, self.own_addr())
    }

    /// The key that goes with uploads: the own server's when it is the target.
    fn key(&self) -> String {
        if self.server.is_some() {
            self.cfg.server_key.clone()
        } else {
            self.cfg.upload_key.clone()
        }
    }

    /// Starts, stops or moves the own server as the settings say.
    fn apply_server(&mut self) {
        let want = self.cfg.server_on.then(|| (self.cfg.server_bind.trim().to_string(), self.cfg.server_key.clone()));
        let same = match (&self.server, &want) {
            (Some(s), Some((bind, key))) => s.bind() == bind && s.key() == key,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if let Some(s) = self.server.take() {
            s.stop();
        }
        self.funnel_watch.stop();
        self.funnel_watch = Arc::new(crate::funnel::WatchCtl::default());
        let status = match want {
            None => ServerStatus::Off,
            Some((bind, key)) => {
                let mut opts = crate::market_server::Options::new(&bind, self.data_dir.join(DB_FILE), &key);
                // Whoever's prices it stores, the market page here shows them at once.
                let state = self.state.clone();
                opts.on_stored = Some(crate::market_server::OnStored(Arc::new(move |added, items| {
                    state.lock().unwrap_or_else(|e| e.into_inner()).stored(added, items.iter().cloned());
                })));
                // How the market goes to other sites, for the window.
                let state = self.state.clone();
                opts.on_feed = Some(crate::partnerfeed::OnStatus(Arc::new(move |all| {
                    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                    st.partners = all;
                    st.ver += 1;
                })));
                match crate::market_server::Server::start(opts) {
                    Ok(s) => {
                        let st = ServerStatus::Running { addr: s.addr().to_string(), stored: s.stored() };
                        self.server = Some(s);
                        st
                    }
                    Err(e) => ServerStatus::Failed(e),
                }
            }
        };
        let local = self.server.as_ref().map(|s| s.addr()).filter(|a| a.ip().is_loopback());
        {
            let mut st = self.st();
            if self.server.is_none() {
                st.partners.clear();
            }
            st.server = status;
            st.funnel = crate::funnel::FunnelState::Off;
            st.funnel_reach = crate::funnel::Reach::Unchecked;
            st.ver += 1;
        }
        if let Some(addr) = local {
            self.open_funnel(addr.port());
        }
    }

    /// Puts the own server on the internet with Tailscale Funnel (Windows; a development build
    /// leaves the PC's Tailscale alone). Where it is reachable, or why not, also goes to
    /// `markt-adresse.txt`. One attempt at a time: one waiting for the approval goes on by itself.
    /// Once public, the thread goes on as the watch of the public path (`funnel::watch`, history
    /// in `funnel-verlauf.txt`) until the server stops or moves.
    fn open_funnel(&self, port: u16) {
        if !cfg!(windows) || self.funnel_busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let state = self.state.clone();
        let busy = self.funnel_busy.clone();
        let file = self.data_dir.join("markt-adresse.txt");
        let ctl = self.funnel_watch.clone();
        let log = self.data_dir.join(crate::funnel::WATCH_LOG);
        let (reach_state, reach_ctl) = (self.state.clone(), ctl.clone());
        let reach = move |r: &crate::funnel::Reach| {
            let mut st = reach_state.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(st.server, ServerStatus::Running { .. }) && !reach_ctl.stopped() && st.funnel_reach != *r {
                st.funnel_reach = r.clone();
                st.ver += 1;
            }
        };
        let show = move |r: &crate::funnel::FunnelState| {
            let _ = std::fs::write(&file, format!("{}\r\n", crate::funnel::describe(r)));
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(st.server, ServerStatus::Running { .. }) {
                st.funnel = r.clone();
                st.ver += 1;
            }
        };
        show(&crate::funnel::FunnelState::Starting);
        let spawned = std::thread::Builder::new().name("markt-funnel".into()).spawn(move || {
            let (r, name) = crate::funnel::open(port, &show);
            show(&r);
            busy.store(false, std::sync::atomic::Ordering::SeqCst);
            // Also when the funnel command failed or gave no answer: Funnel may stand from before,
            // the watch looks and sets it up again if players do not get through.
            if let Some((url, sure)) = crate::funnel::watch_target(&r, name) {
                let why = match &r {
                    crate::funnel::FunnelState::Failed(e) if !sure => Some(e.clone()),
                    _ => None,
                };
                crate::funnel::watch(&url, port, &ctl, &busy, &log, &show, &reach, why.as_deref());
            }
        });
        if spawned.is_err() {
            self.funnel_busy.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn handle(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::SwitchPartner(name, on) => {
                if let Some(s) = &self.server {
                    s.switch_partner(&name, on);
                }
            }
            Cmd::RetryFunnel => {
                // Public already: the watch sets it up again from scratch (`funnel reset`).
                if let Some(addr) = self.own_addr().filter(|a| a.ip().is_loopback()) {
                    if !self.funnel_watch.heal_now() {
                        self.open_funnel(addr.port());
                    }
                }
            }
            Cmd::Observe(obs) if self.cfg.share => {
                let now = chrono::Utc::now().timestamp();
                let mut new = 0;
                for mut o in obs {
                    if full_map(&mut o) && self.queue.add(o, now) {
                        new += 1;
                    }
                }
                if new > 0 {
                    self.queue_dirty = true;
                    let c = self.queue.count(&today(), DayCounts { taken: new, ..Default::default() });
                    let mut st = self.st();
                    (st.taken, st.sent, st.rejected) = (c.taken, c.sent, c.rejected);
                    st.pending = self.queue.pending.len();
                    st.ver += 1;
                }
            }
            Cmd::Observe(_) => {}
            Cmd::Unchecked(pieces) => {
                let now = chrono::Utc::now().timestamp();
                let mut st = self.st();
                st.unchecked_total += pieces.len() as u64;
                st.unchecked.extend(pieces.into_iter().map(|p| (now, p)));
                let over = st.unchecked.len().saturating_sub(UNCHECKED_KEPT);
                st.unchecked.drain(..over);
                st.ver += 1;
            }
            Cmd::MapPieces(pieces) if self.cfg.share_maps => {
                for (name, mut p) in pieces {
                    if !mapshare::full_map(&mut p) {
                        continue;
                    }
                    p.char_key = mapshare::char_key(&self.cfg.map_secret, &name);
                    self.maps.add(p);
                }
                self.maps_dirty = true;
                let mut st = self.st();
                st.maps_pending = self.maps.pending.len();
                st.ver += 1;
            }
            Cmd::MapPieces(_) => {}
            Cmd::ExpStretches(stretches) if self.cfg.share_maps => {
                for (name, mut s) in stretches {
                    s.char_key = mapshare::char_key(&self.cfg.map_secret, &name);
                    self.maps.add_stretch(s);
                }
                self.maps_dirty = true;
            }
            Cmd::ExpStretches(_) => {}
            Cmd::NameReport(mut r) if self.cfg.diagnostics => {
                r.install = self.cfg.install_id.clone();
                if self.name_reports.len() < NAME_REPORTS_KEPT {
                    self.name_reports.push((r, 0));
                }
                self.next_name_report = Instant::now();
            }
            Cmd::MarketReport(mut r) if self.cfg.diagnostics => {
                r.install = self.cfg.install_id.clone();
                if self.market_reports.len() < NAME_REPORTS_KEPT {
                    self.market_reports.push((r, 0));
                }
                self.next_market_report = Instant::now();
            }
            Cmd::NameReport(_) | Cmd::MarketReport(_) => {}
            Cmd::Ranking(filter) => self.query_ranking(filter),
            Cmd::MapDetail(map, filter) => self.query_map_detail(map, filter),
            Cmd::Config(cfg) => {
                let mut cfg = cfg;
                if cfg.install_id.is_empty() {
                    cfg.install_id = self.cfg.install_id.clone();
                }
                if cfg.map_secret.is_empty() {
                    cfg.map_secret = self.cfg.map_secret.clone();
                }
                cfg.share = true;
                if cfg != self.cfg {
                    if !cfg.share_maps && !self.maps.is_empty() {
                        self.maps.clear();
                        self.maps_dirty = true;
                    }
                    if cfg.diagnostics != self.cfg.diagnostics {
                        if cfg.diagnostics {
                            crate::logreport::skip(&self.data_dir);
                        } else {
                            self.drop_diagnostics();
                        }
                    }
                    self.next_maps_upload = Instant::now();
                    self.maps_backoff = Duration::from_secs(60);
                    self.cfg = cfg;
                    if let Some(p) = &self.config_path {
                        let _ = crate::config::save_market(p, &self.cfg);
                    }
                    self.apply_server();
                    // A new address or key: try at once.
                    self.next_upload = Instant::now();
                    self.backoff = RETRY_FIRST;
                    self.failing = false;
                    let mut st = self.st();
                    st.cfg = self.cfg.clone();
                    st.pending = self.queue.pending.len();
                    st.maps_pending = self.maps.pending.len();
                    st.batch.clear();
                    st.batch_at = None;
                    st.ver += 1;
                }
            }
            Cmd::Search(q, kind, grouped) => self.query_search(q, kind, grouped),
            Cmd::AffixSearch(item, words, kind) => self.query_affixes(item, words, kind),
            Cmd::Detail(pick) => self.query_detail(pick),
            Cmd::Batch(items) => self.query_batch(items),
            Cmd::Flush => self.next_upload = Instant::now(),
            Cmd::Stop => return false,
        }
        true
    }

    /// Saves the waiting prices now and then, uploads when it is time, refreshes the server's
    /// numbers.
    pub fn tick(&mut self) {
        let now = Instant::now();
        if self.queue_dirty && now >= self.next_save {
            self.save_queue();
        }
        // New prices go out within `UPLOAD_GAP`, unless the server is having trouble.
        let soon = !self.failing && self.last_try.is_none_or(|t| now >= t + UPLOAD_GAP);
        if (now >= self.next_upload || soon) && self.cfg.share && !self.queue.pending.is_empty() {
            if let Some(url) = self.url() {
                self.upload(&url);
            }
        }
        if self.maps_dirty && now >= self.next_save {
            self.save_queue();
        }
        if now >= self.next_maps_upload && self.cfg.share_maps && !self.maps.is_empty() {
            if let Some(url) = self.url() {
                self.upload_maps(&url);
            }
        }
        // The debug data wait at home until the market server asks for them (`debugreq`); then
        // what waits goes at once, the logs as they are.
        let asked = self.debug_sending();
        if asked && !self.was_asked {
            (self.next_name_report, self.next_market_report, self.next_diag_report, self.next_log_report) = (now, now, now, now);
            self.logs_now = true;
        }
        self.was_asked = asked;
        if asked && now >= self.next_name_report && !self.name_reports.is_empty() {
            if let Some(url) = self.url() {
                self.send_name_report(&url);
            }
        }
        if asked && now >= self.next_market_report && !self.market_reports.is_empty() {
            if let Some(url) = self.url() {
                self.send_market_report(&url);
            }
        }
        *self.rec_target.lock().unwrap_or_else(|e| e.into_inner()) = RecTarget { url: self.url(), key: self.key(), install: self.cfg.install_id.clone(), diagnostics: asked };
        if self.log_report_done.lock().unwrap_or_else(|e| e.into_inner()).take() == Some(false) {
            self.next_log_report = self.next_log_report.min(now + Duration::from_secs(300));
            self.logs_now = true;
        }
        if asked && now >= self.next_log_report && !self.cfg.install_id.is_empty() {
            if let Some(url) = self.url() {
                // A body of up to a megabyte on a slow line: never in the way of the prices.
                self.next_log_report = now + crate::logreport::EVERY;
                let all = std::mem::take(&mut self.logs_now);
                let (data, install, key, done) = (self.data_dir.clone(), self.cfg.install_id.clone(), self.key(), self.log_report_done.clone());
                let _ = std::thread::Builder::new().name("protokolle".into()).spawn(move || {
                    // The logs read, packed and sent: below the game clients (`throttle`).
                    let _below = crate::throttle::background();
                    let ok = crate::logreport::send(&data, &url, &install, &key, all);
                    *done.lock().unwrap_or_else(|e| e.into_inner()) = Some(ok);
                });
            }
        }
        if asked && now >= self.next_diag_report && !self.cfg.install_id.is_empty() && !self.diag_busy.load(std::sync::atomic::Ordering::SeqCst) {
            self.next_diag_report = now + Duration::from_secs(15);
            if let (Some(url), false) = (self.url(), crate::diagreport::queued(&self.data_dir).is_empty()) {
                let (data, install, key, busy) = (self.data_dir.clone(), self.cfg.install_id.clone(), self.key(), self.diag_busy.clone());
                busy.store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = std::thread::Builder::new().name("diagnose".into()).spawn(move || {
                    let _below = crate::throttle::background();
                    crate::diagreport::send(&data, &url, &install, &key);
                    busy.store(false, std::sync::atomic::Ordering::SeqCst);
                });
            }
        }
        if now >= self.next_server_stats {
            self.next_server_stats = now + Duration::from_secs(30);
            if let Some(s) = &self.server {
                let stored = s.stored();
                let installs = s.installs();
                let mut st = self.st();
                if st.installs != installs {
                    st.installs = installs;
                    st.ver += 1;
                }
                if let ServerStatus::Running { stored: n, .. } = &mut st.server {
                    if *n != stored {
                        *n = stored;
                        st.ver += 1;
                    }
                }
            }
        }
    }

    fn save_queue(&mut self) {
        self.next_save = Instant::now() + QUEUE_SAVE_GAP;
        if std::mem::take(&mut self.queue_dirty) {
            let _ = self.queue.save(&self.data_dir.join(QUEUE_FILE));
        }
        if std::mem::take(&mut self.maps_dirty) {
            let _ = self.maps.save(&self.data_dir.join(mapshare::QUEUE_FILE));
        }
    }

    /// Sends the oldest waiting map values and spans of the EXP bar, like `upload` does with
    /// prices. A server that does not know them yet (before 1.3.0) keeps them waiting.
    pub fn upload_maps(&mut self, url: &str) {
        let batch = self.maps.batch().to_vec();
        let stretches = self.maps.stretch_batch().to_vec();
        if batch.is_empty() && stretches.is_empty() {
            return;
        }
        let region = self.cfg.region.trim();
        let sizes = (batch.len(), stretches.len());
        let body = MapUpload { install: self.cfg.install_id.clone(), client: env!("CARGO_PKG_VERSION").into(), server: (!region.is_empty()).then(|| region.to_string()), pieces: batch, stretches };
        let body = serde_json::to_vec(&body).unwrap_or_default();
        let key = self.key();
        let mut headers = Vec::new();
        if !key.is_empty() {
            headers.push((KEY_HEADER, key.as_str()));
        }
        let reply = market_net::post_json(&format!("{}/api/v1/maps", url), &headers, &body, TIMEOUT);
        heard(&reply);
        let now = chrono::Utc::now().timestamp();
        let backoff = self.maps_backoff;
        let (result, wait) = match reply {
            Ok(r) if r.status == 200 => {
                let rep: UploadReply = serde_json::from_str(&r.body).unwrap_or_default();
                self.maps.sent(sizes.0, sizes.1);
                self.maps_dirty = true;
                self.maps_backoff = Duration::from_secs(60);
                self.st().maps_sent += rep.accepted as u64;
                (Ok(rep.accepted), if self.maps.is_empty() { UPLOAD_EVERY } else { Duration::from_secs(5) })
            }
            Ok(r) if r.status == 429 => (Err(tr!("Marktserver: zu viele Map-Werte auf einmal, später weiter").to_string()), Duration::from_secs(r.retry_after.unwrap_or(300).clamp(30, 3600))),
            Ok(r) if r.status == 401 || r.status == 403 => (Err(tr!("Marktserver: Schlüssel fehlt oder ist falsch").to_string()), BACKOFF_MAX),
            Ok(r) if r.status == 404 || r.status == 405 => (Err(tr!("Der Marktserver kennt Map-Werte noch nicht").to_string()), BACKOFF_MAX),
            Ok(r) if r.status == 400 || r.status == 413 || r.status == 422 => {
                self.maps.sent(sizes.0, sizes.1);
                self.maps_dirty = true;
                (Err(trf!("Marktserver hat {} Map-Werte abgelehnt", sizes.0)), UPLOAD_EVERY)
            }
            Ok(r) => (Err(trf!("Marktserver: Fehler {}", r.status)), backoff),
            Err(e) => (Err(e.text()), backoff),
        };
        if wait == backoff && result.is_err() {
            self.maps_backoff = (self.maps_backoff * 2).min(BACKOFF_MAX);
        }
        self.next_maps_upload = Instant::now() + wait;
        let mut st = self.st();
        st.maps_upload = Some((now, result));
        st.maps_pending = self.maps.pending.len();
        st.ver += 1;
    }

    fn query_ranking(&self, filter: String) {
        let f = filter.clone();
        self.ask(filter, |s| &mut s.ranking, move |url| {
            // Nothing there (404): a server that does not know map values yet.
            let r: RankingReply = get_json_or(&format!("{}/api/v1/maps?{}", url, f), || tr!("Der Marktserver kennt Map-Werte noch nicht"))?;
            Ok(r.maps)
        });
    }

    fn query_map_detail(&self, map: String, filter: String) {
        let (m, f) = (map.clone(), filter.clone());
        self.ask(format!("{}|{}", map, filter), |s| &mut s.map_detail, move |url| {
            get_json_or::<MapDetail>(&format!("{}/api/v1/maps/detail?map={}&{}", url, enc(&m), f), || tr!("Noch keine Werte für diese Map"))
        });
    }

    /// Sends the oldest waiting report of an unreadable name. Taken or refused as wrong, it goes;
    /// no answer, too many at once or a server without the address: tried again in five minutes,
    /// `NAME_REPORT_TRIES` times at most.
    fn send_name_report(&mut self, url: &str) {
        let Some((r, tries)) = self.name_reports.first_mut() else { return };
        *tries += 1;
        let body = serde_json::to_vec(&*r).unwrap_or_default();
        let done = self.post_report(&format!("{}/api/v1/name-report", url), &body);
        if done || self.name_reports[0].1 >= NAME_REPORT_TRIES {
            self.name_reports.remove(0);
        }
        self.next_name_report = Instant::now() + if done { Duration::from_secs(5) } else { Duration::from_secs(300) };
    }

    /// Sends the oldest waiting market report, as `send_name_report` does.
    fn send_market_report(&mut self, url: &str) {
        let Some((r, tries)) = self.market_reports.first_mut() else { return };
        *tries += 1;
        let body = serde_json::to_vec(&*r).unwrap_or_default();
        let done = self.post_report(&format!("{}/api/v1/market-report", url), &body);
        if done || self.market_reports[0].1 >= NAME_REPORT_TRIES {
            self.market_reports.remove(0);
        }
        self.next_market_report = Instant::now() + if done { Duration::from_secs(5) } else { Duration::from_secs(300) };
    }

    /// Posts a report with the upload key; whether it is done (taken, or refused as wrong).
    fn post_report(&self, url: &str, body: &[u8]) -> bool {
        let key = self.key();
        let mut headers = Vec::new();
        if !key.is_empty() {
            headers.push((KEY_HEADER, key.as_str()));
        }
        // Small (a picture of at most 256 KB): at once, never holding up the prices on this thread.
        let reply = market_net::post_debug(url, &headers, body, TIMEOUT, false);
        heard(&reply);
        matches!(&reply, Ok(r) if r.status == 200 || r.status == 400 || r.status == 401 || r.status == 413)
    }

    /// Sends the oldest waiting prices. Waits longer after each failure; a batch the server
    /// refuses as wrong is dropped (sending it again would not make it right).
    pub fn upload(&mut self, url: &str) {
        let batch = self.queue.batch().to_vec();
        if batch.is_empty() {
            return;
        }
        let body = Upload { install: self.cfg.install_id.clone(), client: env!("CARGO_PKG_VERSION").into(), observations: batch.clone() };
        let body = serde_json::to_vec(&body).unwrap_or_default();
        let key = self.key();
        let mut headers = Vec::new();
        if !key.is_empty() {
            headers.push((KEY_HEADER, key.as_str()));
        }
        let reply = market_net::post_json(&format!("{}/api/v1/observations", url), &headers, &body, TIMEOUT);
        heard(&reply);
        let now = chrono::Utc::now().timestamp();
        let (result, wait) = match reply {
            // An answer that is no market server's (a login page of a hotel's network, say) took
            // nothing: the prices stay (up to 1.3.140 they counted as sent and were gone).
            Ok(r) if r.status == 200 && serde_json::from_str::<UploadReply>(&r.body).is_err() => {
                let w = self.backoff;
                self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
                (Err(tr!("Marktserver: Antwort nicht lesbar, die Preise warten").to_string()), w)
            }
            Ok(r) if r.status == 200 => {
                let rep: UploadReply = serde_json::from_str(&r.body).unwrap_or_default();
                self.queue.sent(batch.len());
                self.queue_dirty = true;
                self.backoff = RETRY_FIRST;
                let c = self.queue.count(&today(), DayCounts { sent: rep.accepted as u64, rejected: rep.rejected as u64, ..Default::default() });
                let mut st = self.st();
                (st.taken, st.sent, st.rejected) = (c.taken, c.sent, c.rejected);
                st.duplicates += rep.duplicates as u64;
                // The own prices are in: the market page shows them without waiting for its next
                // round (a server on this PC counts them itself, `apply_server`).
                if rep.accepted + rep.duplicates > 0 {
                    st.stored(0, batch.iter().map(|o| o.item.clone()));
                }
                drop(st);
                // More waiting: the next batch soon.
                let wait = if self.queue.pending.is_empty() { UPLOAD_EVERY } else { Duration::from_secs(5) };
                (Ok(rep.accepted), wait)
            }
            Ok(r) if r.status == 429 => (Err(tr!("Marktserver: zu viele Preise auf einmal, später weiter").to_string()), Duration::from_secs(r.retry_after.unwrap_or(300).clamp(30, 3600))),
            Ok(r) if r.status == 401 || r.status == 403 => (Err(tr!("Marktserver: Schlüssel fehlt oder ist falsch").to_string()), BACKOFF_MAX),
            Ok(r) if r.status == 400 || r.status == 413 || r.status == 422 => {
                self.queue.sent(batch.len());
                self.queue_dirty = true;
                (Err(trf!("Marktserver hat {} Preise abgelehnt", batch.len())), UPLOAD_EVERY)
            }
            Ok(r) => {
                let w = self.backoff;
                self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
                (Err(trf!("Marktserver: Fehler {}", r.status)), w)
            }
            Err(e) => {
                let w = self.backoff;
                self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
                (Err(e.text()), w)
            }
        };
        self.next_upload = Instant::now() + wait;
        self.last_try = Some(Instant::now());
        self.failing = result.is_err();
        let mut st = self.st();
        st.upload = Some((now, result));
        st.pending = self.queue.pending.len();
        st.ver += 1;
    }

    /// Runs a request of the "Markt" page on a thread of its own (an upload may be under way) and
    /// puts the answer into the state, if it is still the one asked for.
    fn ask<T: Send + 'static>(&self, key: String, pick: fn(&mut MarketState) -> &mut Query<T>, f: impl FnOnce(&str) -> Result<T, String> + Send + 'static) {
        let Some(url) = self.url() else {
            let mut st = self.st();
            *pick(&mut st) = Query { key, busy: false, result: Some(Err(tr!("Kein Marktserver eingestellt").into())) };
            st.ver += 1;
            return;
        };
        {
            let mut st = self.st();
            // The same question again (a refresh): the last answer stays until the new one.
            let q = pick(&mut st);
            let keep = if q.key == key { q.result.take() } else { None };
            *q = Query { key: key.clone(), busy: true, result: keep };
            st.ver += 1;
        }
        let state = self.state.clone();
        std::thread::Builder::new()
            .name("markt-abfrage".into())
            .spawn(move || {
                let r = f(&url);
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                let q = pick(&mut st);
                if q.key == key {
                    q.busy = false;
                    q.result = Some(r);
                    st.ver += 1;
                }
            })
            .ok();
    }

    /// Items whose name fits `q`; with a kind, only those of such stores in the last 7 days, with
    /// their price, count and time of that kind (servers before 1.3.71 ignore it). `grouped`: one
    /// entry per item with the number of its pieces alike, else every set of cards and options of
    /// a piece of gear an entry of its own.
    fn query_search(&self, q: String, kind: Option<StoreKind>, grouped: bool) {
        let text = q.trim().to_string();
        let view = if grouped { "group=1" } else { "variants=1" };
        self.ask(search_key(&q, kind, grouped), |s| &mut s.search, move |url| fetch_list(&format!("{}/api/v1/items?q={}&{}{}", url, enc(&text), view, kind_param(kind))));
    }

    /// Pieces whose options meet the conditions ("MATK", "Demon", "ATK 30 CRIT 5"; see
    /// [`crate::affixquery`]), of items whose name contains `item` when given. The answer is
    /// kept under the key `affix_key(item, words, kind)`.
    fn query_affixes(&self, item: String, words: String, kind: Option<StoreKind>) {
        let key = affix_key(&item, &words, kind);
        let (item, words) = (item.trim().to_string(), words.trim().to_string());
        self.ask(key, |s| &mut s.affix_search, move |url| {
            let v: OffersReply = get_json(&format!("{}/api/v1/affixes?q={}&item={}&days=30{}", url, enc(&words), enc(&item), kind_param(kind)))?;
            Ok(v.offers)
        });
    }

    fn query_detail(&self, pick: Pick) {
        let q = pick.query();
        self.ask(pick.key(), |s| &mut s.detail, move |url| {
            let prices: PriceInfo = get_json(&format!("{}/api/v1/prices?{}", url, q))?;
            let history: History = get_json(&format!("{}/api/v1/history?{}&days=30", url, q))?;
            // Servers before 1.2.2 do not know the stores yet.
            let offers = get_json::<OffersReply>(&format!("{}/api/v1/offers?{}&days=7", url, q)).map_or_else(|_| Vec::new(), |r| r.offers);
            Ok(ItemDetail { prices, history: history.days, offers })
        });
    }

    fn query_batch(&self, items: Vec<String>) {
        let fresh = {
            let st = self.st();
            st.batch_items == items && st.batch_at.is_some_and(|t| t.elapsed() < BATCH_REFRESH)
        };
        let Some(url) = self.url().filter(|_| !fresh && !items.is_empty()) else { return };
        {
            let mut st = self.st();
            st.batch_items = items.clone();
            st.batch_at = Some(Instant::now());
        }
        let state = self.state.clone();
        std::thread::Builder::new()
            .name("markt-preise".into())
            .spawn(move || {
                let mut got = HashMap::new();
                for chunk in items.chunks(50) {
                    let q: Vec<String> = chunk.iter().map(|i| format!("item={}", enc(i))).collect();
                    match get_json::<BatchReply>(&format!("{}/api/v1/prices/batch?{}", url, q.join("&"))) {
                        Ok(b) => got.extend(b.prices.into_iter().map(|p| (p.item.to_lowercase(), p))),
                        Err(_) => return,
                    }
                }
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                st.batch = got;
                st.ver += 1;
            })
            .ok();
    }

    /// The thread's loop until `Cmd::Stop` (or the window is gone).
    pub fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(cmd) => {
                    if !self.handle(cmd) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.tick();
        }
        // Map values the engine closed while it stopped, and prices of its last scans: into the
        // file with the rest (up to 1.3.140 prices behind the stop were dropped).
        while let Ok(cmd) = rx.try_recv() {
            if matches!(cmd, Cmd::MapPieces(_) | Cmd::ExpStretches(_) | Cmd::Observe(_)) {
                self.handle(cmd);
            }
        }
        if self.queue_dirty || self.maps_dirty {
            self.save_queue();
        }
        self.funnel_watch.stop();
        if let Some(s) = self.server.take() {
            s.stop();
        }
    }

    /// Handles a command at once (tests drive the worker without its thread).
    pub fn command(&mut self, cmd: Cmd) {
        self.handle(cmd);
    }

    pub fn pending(&self) -> usize {
        self.queue.pending.len()
    }

    pub fn maps_pending(&self) -> usize {
        self.maps.pending.len()
    }

    pub fn stretches_pending(&self) -> usize {
        self.maps.stretches.len()
    }
}

#[derive(Deserialize)]
pub(crate) struct BatchReply {
    pub prices: Vec<PriceInfo>,
}

/// The version on offer the market server named in its answer goes to the updater, which
/// checks at once when it is new (`update::hint`): a release shows with the next upload.
fn heard(reply: &Result<market_net::Reply, NetError>) {
    if let Some(v) = reply.as_ref().ok().and_then(|r| r.version.as_deref()) {
        crate::update::hint(v);
    }
}

fn get_json<T: serde::de::DeserializeOwned>(url: &str) -> Result<T, String> {
    get_json_or(url, || tr!("Noch keine Preise für dieses Item"))
}

/// `get_json` with `missing` as the error when the server has nothing there (404). The errors
/// are the player's language: they are shown, never compared.
fn get_json_or<T: serde::de::DeserializeOwned>(url: &str, missing: fn() -> &'static str) -> Result<T, String> {
    serde_json::from_str(&get_body(url, missing)?).map_err(|_| unexpected())
}

fn unexpected() -> String {
    tr!("Unerwartete Antwort vom Marktserver").to_string()
}

/// The body of a successful answer (200), else the error as `get_json_or` names it.
fn get_body(url: &str, missing: fn() -> &'static str) -> Result<String, String> {
    // A question to a server on this PC, the own one: with this tracker's owner key, so the
    // operator's market page shows who sent each price (see `market_server::owner_key`).
    let own = market_net::parse_url(url).is_some_and(|u| matches!(u.host.as_str(), "127.0.0.1" | "localhost" | "[::1]"));
    let owner = [(crate::market_server::OWNER_HEADER, crate::market_server::owner_key())];
    let r = market_net::get(url, if own { &owner } else { &[] }, TIMEOUT);
    heard(&r);
    let r = r.map_err(|e: NetError| e.text())?;
    match r.status {
        200 => Ok(r.body),
        404 => Err(missing().to_string()),
        429 => Err(tr!("Marktserver: zu viele Anfragen, gleich noch einmal versuchen").to_string()),
        s => Err(trf!("Marktserver: Fehler {}", s)),
    }
}

/// The mark of a list of items (`/api/v1/items`): the first 16 hex digits of the SHA-256 of its
/// entries as the server sent them, joined by commas. The server names it with every list
/// (`stand`, from 1.3.233), and a list built from a difference must come out with it.
pub fn list_mark(rows: &[String]) -> String {
    let mut h = crate::update::sha256::Sha256::new();
    for (k, r) in rows.iter().enumerate() {
        if k > 0 {
            h.update(b",");
        }
        h.update(r.as_bytes());
    }
    crate::update::sha256::hex(&h.finish())[..16].to_string()
}

#[derive(Deserialize)]
struct ListReply<'a> {
    #[serde(borrow, default)]
    items: Option<Vec<&'a serde_json::value::RawValue>>,
    #[serde(borrow, default)]
    aus: Option<Vec<&'a serde_json::value::RawValue>>,
    #[serde(default)]
    stand: Option<String>,
}

/// The entries of a list answer, each as the server sent it, and the list's mark: a whole list
/// (`items`), or the difference to `old` (`aus`: `[a, b]` for the entries a to b of `old`, else
/// an entry of its own; see `market_server::list_diff`). `None` for a difference without an
/// old list, one that does not fit it, and a list that does not come out with its mark.
pub fn list_rows(body: &str, old: Option<&[String]>) -> Option<(Vec<String>, Option<String>)> {
    let reply: ListReply = serde_json::from_str(body).ok()?;
    let rows: Vec<String> = match (reply.items, reply.aus) {
        (Some(items), _) => items.iter().map(|r| r.get().to_string()).collect(),
        (None, Some(aus)) => {
            let old = old?;
            let mut rows = Vec::new();
            for part in aus {
                let text = part.get();
                if text.starts_with('[') {
                    let [a, b]: [usize; 2] = serde_json::from_str(text).ok()?;
                    rows.extend_from_slice(old.get(a..=b)?);
                } else {
                    rows.push(text.to_string());
                }
            }
            rows
        }
        (None, None) => return None,
    };
    if reply.stand.as_ref().is_some_and(|m| *m != list_mark(&rows)) {
        return None;
    }
    Some((rows, reply.stand))
}

/// The lists of items last got, by their question: their mark and entries as the server sent
/// them. Asked again (every 30 seconds while the market page is open, and after each upload of
/// this tracker), a list comes as the difference to the one here: on 20.10.2026 the list of all
/// items was 17 KB packed every time, mostly the same as before. Servers before 1.3.233 send it
/// whole and no mark; then nothing is kept.
static LISTS: Mutex<Vec<(String, String, Arc<Vec<String>>)>> = Mutex::new(Vec::new());
/// Questions kept: the list of all items in its views, and a search or two.
const LISTS_KEPT: usize = 4;

/// The items of the list `query` (`/api/v1/items?…`), as the difference to the one got before
/// where there is one. A difference that does not fit asks for the whole list at once.
pub(crate) fn fetch_list(query: &str) -> Result<Vec<ItemHit>, String> {
    let lists = || LISTS.lock().unwrap_or_else(|e| e.into_inner());
    let base = lists().iter().find(|(q, _, _)| q == query).map(|(_, mark, rows)| (mark.clone(), rows.clone()));
    let missing = || tr!("Noch keine Preise für dieses Item");
    let got = match &base {
        Some((mark, old)) => list_rows(&get_body(&format!("{query}&stand={mark}"), missing)?, Some(old)),
        None => None,
    };
    let (rows, mark) = match got {
        Some(got) => got,
        None => list_rows(&get_body(query, missing)?, None).ok_or_else(unexpected)?,
    };
    let items = rows.iter().map(|r| serde_json::from_str::<ItemHit>(r)).collect::<Result<Vec<_>, _>>().map_err(|_| unexpected())?;
    let mut kept = lists();
    kept.retain(|(q, _, _)| q != query);
    if let Some(mark) = mark {
        kept.insert(0, (query.to_string(), mark, Arc::new(rows)));
        kept.truncate(LISTS_KEPT);
    }
    Ok(items)
}

// ---------------------------------------------------------------------------------------
// The thread's handle for the engine and the window

struct Handle {
    tx: SyncSender<Cmd>,
    /// The records of the market reading, for their own thread (see `recordings_loop`).
    recs: SyncSender<crate::marketrec::ScanRecord>,
    state: Arc<Mutex<MarketState>>,
    /// Gets a message when the thread has finished (waiting prices saved, server stopped).
    done: Mutex<Receiver<()>>,
    /// Where the market's files lie (the database, `markt-weitergabe.json`).
    data_dir: PathBuf,
}

static HANDLE: OnceLock<Handle> = OnceLock::new();

/// Whether the diagnostic reports are made and sent (`MarketConfig::diagnostics`), for the
/// engine without a lock: set when the market thread starts and with every change of the
/// setting.
static DIAGNOSTICS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether the player lets the tracker make diagnostic reports (on unless switched off): pictures
/// of the game, the logs, the reports of names, maps, loot and stores, the records of the market
/// reading. They wait at home and go only while the market server asks for them
/// ([`debug_sending`]).
pub fn diagnostics() -> bool {
    DIAGNOSTICS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the diagnostic reports go to the market server now: the player lets them be made and
/// the server's operator looks for a fault with this tracker (`debugreq::requested`).
pub fn debug_sending() -> bool {
    diagnostics() && crate::debugreq::requested()
}

/// Starts the market thread (once per process).
pub fn start(cfg: MarketConfig, config_path: PathBuf, data_dir: PathBuf) {
    if HANDLE.get().is_some() {
        return;
    }
    DIAGNOSTICS.store(cfg.diagnostics, std::sync::atomic::Ordering::Relaxed);
    // Room for the engine's commands while an upload (up to `TIMEOUT`) keeps the thread busy:
    // every client window sends one per scan, and a full channel drops them (see `send`).
    let (tx, rx) = sync_channel(1024);
    let (done_tx, done_rx) = sync_channel(1);
    let worker = Worker::new(cfg, Some(config_path), data_dir.clone());
    let state = worker.state();
    let watch = state.clone();
    // The records of the market reading go on a thread of their own: an upload of pictures may
    // take a while and must not hold up the prices, nor fill their channel.
    let (recs, recs_rx) = sync_channel(64);
    let target = worker.rec_target.clone();
    let _ = std::thread::Builder::new().name("markt-aufnahmen".into()).spawn(move || {
        // Pictures packed and sent for the diagnosis: below the game clients (`throttle`).
        let _below = crate::throttle::background();
        recordings_loop(recs_rx, target)
    });
    let _ = std::thread::Builder::new().name("markt-adresse".into()).spawn(move || loop {
        if let Ok(r) = market_net::get(DEFAULT_SERVER_FILE, &[], TIMEOUT) {
            if let Some(url) = (r.status == 200).then(|| parse_default_server(&r.body)).flatten() {
                let changed = { std::mem::replace(&mut *DEFAULT_SERVER.lock().unwrap_or_else(|e| e.into_inner()), url.clone()) != url };
                if changed {
                    watch.lock().unwrap_or_else(|e| e.into_inner()).ver += 1;
                }
            }
        }
        std::thread::sleep(DEFAULT_REFRESH);
    });
    if HANDLE.set(Handle { tx, recs, state, done: Mutex::new(done_rx), data_dir }).is_ok() {
        let _ = std::thread::Builder::new().name("markt".into()).spawn(move || {
            worker.run(rx);
            let _ = done_tx.send(());
        });
    }
}

fn send(cmd: Cmd) {
    if let Some(h) = HANDLE.get() {
        // The engine never waits for the market: a full queue drops the command.
        let _ = h.tx.try_send(cmd);
    }
}

/// Whether the engine should look for store windows: only while prices are shared.
pub fn scanning() -> bool {
    HANDLE.get().is_some_and(|h| h.state.lock().unwrap_or_else(|e| e.into_inner()).cfg.share)
}

/// This installation's random id (see `new_install_id`), once the market thread runs.
pub fn install_id() -> Option<String> {
    HANDLE.get().map(|h| h.state.lock().unwrap_or_else(|e| e.into_inner()).cfg.install_id.clone()).filter(|i| !i.is_empty())
}

/// The server label set for this PC (sent with every price), if any.
pub fn region() -> Option<String> {
    HANDLE.get().and_then(|h| {
        let r = h.state.lock().unwrap_or_else(|e| e.into_inner()).cfg.region.trim().to_string();
        (!r.is_empty()).then_some(r)
    })
}

/// Pieces of map values the engine closed; dropped unless the player shares them.
pub fn map_pieces(pieces: Vec<(String, Piece)>) {
    if !pieces.is_empty() {
        send(Cmd::MapPieces(pieces));
    }
}

/// Spans of the EXP bar the engine finished; they go with the map values, so only while the
/// player shares those.
pub fn exp_stretches(stretches: Vec<(String, mapshare::Stretch)>) {
    if !stretches.is_empty() {
        send(Cmd::ExpStretches(stretches));
    }
}

/// The ranking of the maps; `filter` is the query string ("days=30&solo=1").
pub fn ranking(filter: &str) {
    send(Cmd::Ranking(filter.to_string()));
}

pub fn map_detail(map: &str, filter: &str) {
    send(Cmd::MapDetail(map.to_string(), filter.to_string()));
}

pub fn observe(obs: Vec<Observation>) {
    if !obs.is_empty() {
        send(Cmd::Observe(obs));
    }
}

/// Pieces of equipment the stores showed that went nowhere because their item window was not
/// read: the market page names them (`MarketState::unchecked`).
pub fn unchecked(pieces: Vec<crate::market_ocr::Unchecked>) {
    if !pieces.is_empty() {
        send(Cmd::Unchecked(pieces));
    }
}

/// A character's name stayed unreadable: its name log and picture go to the market server (see
/// `namereport`), when one is set and the player sends diagnostic reports.
pub fn name_report(r: crate::namereport::NameReport) {
    if diagnostics() {
        send(Cmd::NameReport(r));
    }
}

/// A client saw stores but not one store row went out: its market log goes to the server, when
/// the player sends diagnostic reports.
pub fn market_report(r: crate::marketreport::MarketReport) {
    if diagnostics() {
        send(Cmd::MarketReport(r));
    }
}

/// A record of the market reading (`marketrec::of_market`) goes to the server: what the
/// client's market reading looked at and made of it, to check on the server PC that every row of
/// every store came through (`examples/marktbilanz.rs`). The engine never waits: a full channel
/// leaves the record home. Only while the server asks for the debug data ([`debug_sending`]);
/// nothing of them is kept for later.
pub fn recording(rec: crate::marketrec::ScanRecord) {
    if !debug_sending() {
        return;
    }
    if let Some(h) = HANDLE.get() {
        let _ = h.recs.try_send(rec);
    }
}

/// How long one upload of records may take (pictures of store windows, up to
/// `marketrec::SENT_BATCH`).
const RECORDING_TIMEOUT: Duration = Duration::from_secs(60);

/// The thread of the records of the market reading: takes them into its `marketrec::Outbox`
/// and sends the oldest to the server every few seconds. Taken or refused as wrong, they go; a
/// server that does not know them (before 1.3.124) gets none for an hour; too many at once,
/// no key or no answer: later, waiting longer each time.
fn recordings_loop(rx: Receiver<crate::marketrec::ScanRecord>, target: Arc<Mutex<RecTarget>>) {
    let mut outbox = crate::marketrec::Outbox::default();
    let mut next = Instant::now();
    let mut backoff = Duration::from_secs(30);
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(r) => outbox.add(r, Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(r) = rx.try_recv() {
            outbox.add(r, Instant::now());
        }
        if outbox.is_empty() || Instant::now() < next {
            continue;
        }
        let t = target.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if !t.diagnostics {
            outbox.clear();
            continue;
        }
        let Some(url) = t.url.filter(|_| !t.install.is_empty()) else { continue };
        let records = outbox.batch();
        let n = records.len();
        let body = serde_json::to_vec(&crate::marketrec::RecordingUpload { install: t.install, client: env!("CARGO_PKG_VERSION").into(), records }).unwrap_or_default();
        let mut headers = Vec::new();
        if !t.key.is_empty() {
            headers.push((KEY_HEADER, t.key.as_str()));
        }
        let reply = market_net::post_debug(&format!("{url}{}", crate::market_server::RECORDING_PATH), &headers, &body, RECORDING_TIMEOUT, true);
        heard(&reply);
        let now = Instant::now();
        next = match reply {
            Ok(r) if r.status == 200 || r.status == 400 || r.status == 413 => {
                outbox.done(n);
                backoff = Duration::from_secs(30);
                now + Duration::from_secs(2)
            }
            Ok(r) if r.status == 404 || r.status == 405 => {
                outbox.clear();
                now + Duration::from_secs(3600)
            }
            Ok(r) if r.status == 429 => now + Duration::from_secs(r.retry_after.unwrap_or(300).clamp(30, 3600)),
            Ok(r) if r.status == 401 || r.status == 403 => now + BACKOFF_MAX,
            _ => {
                let w = backoff;
                backoff = (backoff * 2).min(BACKOFF_MAX);
                now + w
            }
        };
    }
}

/// Sets up Tailscale Funnel for the own server again.
pub fn retry_funnel() {
    send(Cmd::RetryFunnel);
}

/// Switches the own server's feed to the site `name` on or off.
pub fn switch_partner(name: &str, on: bool) {
    send(Cmd::SwitchPartner(name.to_string(), on));
}

/// The secret shared with the site `name`, read from `markt-weitergabe.json` when asked for (the
/// window's "Schlüssel kopieren"); it is never part of the window's state.
pub fn partner_secret(name: &str) -> Option<String> {
    HANDLE.get().and_then(|h| crate::partnerfeed::secret_of(&h.data_dir, name))
}

pub fn set_config(mut cfg: MarketConfig) {
    cfg.share = true;
    if let Some(h) = HANDLE.get() {
        DIAGNOSTICS.store(cfg.diagnostics, std::sync::atomic::Ordering::Relaxed);
        // Shown at once; the thread saves it and starts or stops the server.
        h.state.lock().unwrap_or_else(|e| e.into_inner()).cfg = cfg.clone();
        let _ = h.tx.send(Cmd::Config(cfg));
    }
}

/// The search by options of the pieces, of items whose name contains `item` (empty: any), of
/// stores of that kind only when given.
pub fn affix_search(item: &str, words: &str, kind: Option<StoreKind>) {
    send(Cmd::AffixSearch(item.to_string(), words.to_string(), kind));
}

/// What an answer of `affix_search` is kept under (`MarketState::affix_search.key`).
pub fn affix_key(item: &str, words: &str, kind: Option<StoreKind>) -> String {
    format!("{}\u{1}{}\u{1}{}", item.trim(), words.trim(), kind.map_or("", StoreKind::word))
}

/// The search by name, of stores of that kind only when given; `grouped`: one entry per item
/// (the view "Nach Item"), else the pieces of gear split by cards and options.
pub fn search(q: &str, kind: Option<StoreKind>, grouped: bool) {
    send(Cmd::Search(q.to_string(), kind, grouped));
}

/// What an answer of `search` is kept under (`MarketState::search.key`).
pub fn search_key(q: &str, kind: Option<StoreKind>, grouped: bool) -> String {
    let mut key = match kind {
        None => q.to_string(),
        Some(k) => format!("{}\u{1}{}", q, k.word()),
    };
    if grouped {
        key.push_str("\u{1}item");
    }
    key
}

/// "&kind=buying" for a query of one kind of store, nothing for all.
fn kind_param(kind: Option<StoreKind>) -> String {
    kind.map_or(String::new(), |k| format!("&kind={}", k.word()))
}

/// The prices, history and offers of an item or of its pieces alike (see [`Pick`]).
pub fn detail(pick: &Pick) {
    send(Cmd::Detail(pick.clone()));
}

/// Market prices for these items (the price list); asked again only after a while.
pub fn want_prices(items: Vec<String>) {
    send(Cmd::Batch(items));
}

pub fn flush() {
    send(Cmd::Flush);
}

/// How long the end of the tracker waits for the engine to hand on what it closes on the way
/// out ([`after_engine`]). A new version waits 8 s for the old one to end
/// (`win::shell::close_running_instance`); this and the market thread's 3 s stay about within.
pub const ENGINE_FINISH: Duration = Duration::from_secs(5);

/// Ends the market thread (`stop`, [`stop`] in the tracker) once the engine is done: on the way
/// out the engine closes the open pieces of map values and hands them to the market thread,
/// which saves them for the next start. Stopped first, the market thread was gone before they
/// came, and every close of the tracker lost up to a quarter of an hour of every character's map
/// values (17.10.2026: with releases every 5 to 12 minutes, nothing of this PC's reached the
/// server from 02:24 to 03:52). `engine_done` answers or hangs up when the engine is done; it is
/// waited for at most `wait`.
pub fn after_engine(engine_done: &Receiver<()>, wait: Duration, stop: impl FnOnce()) {
    let _ = engine_done.recv_timeout(wait);
    stop();
}

/// Ends the market thread and waits a moment for it (the waiting prices are saved).
pub fn stop() {
    if let Some(h) = HANDLE.get() {
        if h.tx.send(Cmd::Stop).is_ok() {
            if let Ok(rx) = h.done.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(3));
            }
        }
    }
}

/// A copy of what the window shows (`None` before `start`).
pub fn state() -> Option<MarketState> {
    HANDLE.get().map(|h| h.state.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

/// The market server runs inside this tracker (the PC that collects for everyone).
pub fn server_running() -> bool {
    HANDLE.get().is_some_and(|h| h.state.lock().unwrap_or_else(|e| e.into_inner()).server_running())
}

impl MarketState {
    pub fn server_running(&self) -> bool {
        matches!(self.server, ServerStatus::Running { .. })
    }

    /// What the two lights in the window's header show on the PC with the market server; `None`
    /// on every other PC (the market server is off in its settings).
    pub fn server_lights(&self) -> Option<ServerLights> {
        if !self.cfg.server_on {
            return None;
        }
        let own = self.cfg.install_id.as_str();
        let others = || self.installs.iter().filter(|i| i.install != own);
        Some(ServerLights {
            server: self.server.clone(),
            funnel: self.funnel.clone(),
            reach: self.funnel_reach.clone(),
            last_heard: others().map(|i| i.last_seen).max(),
            heard: others().map(|i| i.last_seen).collect(),
        })
    }
}

/// The two lights in the header of the PC with the market server: the server inside this
/// tracker, and whether players come in through Tailscale Funnel for downloads, updates and
/// prices (asked for by the user on 2026-10-17 after the Funnel outages of that evening).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerLights {
    pub server: ServerStatus,
    pub funnel: crate::funnel::FunnelState,
    pub reach: crate::funnel::Reach,
    /// When the other trackers were last heard of (Unix seconds, update line or uploads), and
    /// the latest of them.
    pub heard: Vec<i64>,
    pub last_heard: Option<i64>,
}

/// The lights of this tracker, cheap enough for every frame; `None` without a market thread or
/// on a PC without the market server.
pub fn server_lights() -> Option<ServerLights> {
    HANDLE.get().and_then(|h| h.state.lock().unwrap_or_else(|e| e.into_inner()).server_lights())
}

/// The version counter of the state, to tell whether a copy is worth taking.
pub fn state_ver() -> u64 {
    HANDLE.get().map_or(0, |h| h.state.lock().unwrap_or_else(|e| e.into_inner()).ver)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list answer whole or as the difference to the old list: ranges and entries of its own
    /// in order; a difference without the old list, with a range beyond it, or that does not come
    /// out with its mark is refused (the tracker then asks for the whole list).
    #[test]
    fn a_list_is_built_from_its_difference() {
        let rows = |r: &[&str]| r.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        let old = rows(&[r#"{"item":"A","count":1}"#, r#"{"item":"B","count":2}"#, r#"{"item":"C","count":3}"#]);
        let mark = list_mark(&old);
        let whole = format!(r#"{{"items":[{}],"stand":"{mark}"}}"#, old.join(","));
        assert_eq!(list_rows(&whole, None), Some((old.clone(), Some(mark.clone()))));
        // From a server before 1.3.233: whole and without a mark.
        assert_eq!(list_rows(&format!(r#"{{"items":[{}]}}"#, old.join(",")), None), Some((old.clone(), None)));

        let new = rows(&[r#"{"item":"B","count":3}"#, r#"{"item":"A","count":1}"#, r#"{"item":"C","count":3}"#, r#"{"item":"D","count":1}"#]);
        let m2 = list_mark(&new);
        let diff = format!(r#"{{"aus":[{},[0,0],[2,2],{}],"stand":"{m2}"}}"#, new[0], new[3]);
        assert_eq!(list_rows(&diff, Some(&old)), Some((new.clone(), Some(m2.clone()))));
        assert_eq!(list_rows(&diff, None), None, "no old list");
        assert_eq!(list_rows(&format!(r#"{{"aus":[[0,3]],"stand":"{m2}"}}"#), Some(&old)), None, "beyond the old list");
        assert_eq!(list_rows(&format!(r#"{{"aus":[[2,0]],"stand":"{m2}"}}"#), Some(&old)), None, "backwards");
        assert_eq!(list_rows(&format!(r#"{{"aus":[[0,2]],"stand":"{m2}"}}"#), Some(&old)), None, "not the marked list");
        assert_eq!(list_rows("<html>", Some(&old)), None);
        assert_ne!(list_mark(&old), list_mark(&new));
    }

    #[test]
    fn only_a_running_server_counts_as_the_server_pc() {
        let mut st = MarketState::default();
        assert!(!st.server_running());
        st.server = ServerStatus::Failed("Port belegt".into());
        assert!(!st.server_running());
        st.server = ServerStatus::Running { addr: "127.0.0.1:8787".into(), stored: 0 };
        assert!(st.server_running());
        // Before the market thread starts there is no server.
        assert!(HANDLE.get().is_some() || !server_running());
    }

    /// The end of the tracker: the engine closes the open pieces of map values on the way out
    /// and hands them on, a moment after the window closed (its last tick ends first). Stopped
    /// after it (`after_engine`), the market thread keeps them for the next start; stopped first,
    /// as up to 1.3.129, it was gone before they came.
    #[test]
    fn map_values_closed_on_the_way_out_are_kept() {
        let end = |after: bool| -> usize {
            let dir = std::env::temp_dir().join(format!("grindwatch_market_end_{}_{}", std::process::id(), after));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            // Nowhere to send to: what waits stays waiting.
            let cfg = MarketConfig { server_url: "http://127.0.0.1:9".into(), share_maps: true, ..Default::default() };
            let worker = Worker::new(cfg, None, dir.clone());
            let (tx, rx) = sync_channel(16);
            let market = std::thread::spawn(move || worker.run(rx));
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let to_market = tx.clone();
            let close = move || {
                let now = chrono::Utc::now().timestamp();
                let piece = Piece { map: "Prontera Field".into(), from: now - 600, to: now, loot_secs: 600.0, ..Default::default() };
                let _ = to_market.send(Cmd::MapPieces(vec![("Khabib".into(), piece)]));
                let _ = done_tx.send(());
            };
            let stop = move || {
                let _ = tx.send(Cmd::Stop);
                market.join().unwrap();
            };
            if after {
                let engine = std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(300));
                    close();
                });
                after_engine(&done_rx, ENGINE_FINISH, stop);
                engine.join().unwrap();
            } else {
                // The market thread ended before the engine closed its pieces. (Stopped while
                // the engine's last tick ran, a busy PC let the pieces in before the stop was
                // handled, and the test failed: since 1.3.141 the thread keeps what is left.)
                stop();
                close();
            }
            let kept = mapshare::Queue::load(&dir.join(mapshare::QUEUE_FILE)).pending.len();
            let _ = std::fs::remove_dir_all(&dir);
            kept
        };
        assert_eq!(end(true), 1, "stopped after the engine: kept");
        assert_eq!(end(false), 0, "stopped before it: lost");
        // An engine that never started (the window failed) or died: no waiting.
        let (gone_tx, gone) = std::sync::mpsc::channel::<()>();
        drop(gone_tx);
        let t = Instant::now();
        after_engine(&gone, ENGINE_FINISH, || {});
        assert!(t.elapsed() < ENGINE_FINISH, "{:?}", t.elapsed());
    }

    fn obs(item: &str, price: u64, kind: StoreKind, map: &str, t: i64) -> Observation {
        Observation { item: item.into(), price, amount: Some(1), kind, map: Some(map.into()), server: None, shop: None, merchant: None, affixes: Vec::new(), cards: Vec::new(), source: String::new(), checked: false, enchants: None, slots: None, pos: None, seen_at: t, reader: None }
    }

    /// A store's row goes out only with a map of the game, under its full name; a hit of the shop
    /// search has none and goes as it is.
    #[test]
    fn rows_go_out_only_with_a_map_of_the_game() {
        for (read, full) in [("Prontera Market S", "Prontera Market Street"), ("Sograt-W ste", "Sograt Desert"), ("prontera market street", "Prontera Market Street")] {
            let mut o = obs("Elunium", 100_000, StoreKind::Vending, read, 0);
            assert!(full_map(&mut o), "{read}");
            assert_eq!(o.map.as_deref(), Some(full));
        }
        // Reads of 15.10.2026 that are no map, one that fits two, none.
        for read in ["Proht a Market S", "Como the Bea", "Nordfeld Cave", ""] {
            assert!(!full_map(&mut obs("Elunium", 100_000, StoreKind::Vending, read, 0)), "{read}");
        }
        assert!(!full_map(&mut Observation { map: None, ..obs("Elunium", 100_000, StoreKind::Vending, "", 0) }));
        let mut hit = Observation { map: None, source: SEARCH.into(), ..obs("Elunium", 100_000, StoreKind::Vending, "", 0) };
        assert!(full_map(&mut hit) && hit.map.is_none());
        // The same in the market thread: what it would send, and what waited from before.
        let dir = std::env::temp_dir().join(format!("grindwatch_market_fullmap_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = chrono::Utc::now().timestamp();
        let waiting = Queue { pending: vec![obs("Oridecon", 70_000, StoreKind::Vending, "Proht a Market S", now), obs("Oridecon", 71_000, StoreKind::Vending, "Prontera Market S", now)], ..Default::default() };
        waiting.save(&dir.join(QUEUE_FILE)).unwrap();
        let mut w = Worker::new(crate::config::MarketConfig::default(), None, dir.clone());
        assert_eq!(w.pending(), 1, "what waited from an older tracker");
        w.command(Cmd::Observe(vec![obs("Elunium", 100_000, StoreKind::Vending, "Proht a Market S", now), obs("Elunium", 101_000, StoreKind::Vending, "Prontera Market S", now)]));
        assert_eq!(w.pending(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An item named in another language of the client is the item under its English name,
    /// letter for letter only; English names stay what they were, also where another language
    /// calls a different item so.
    #[test]
    fn items_named_in_other_languages() {
        let mut db = Prices::embedded();
        assert_eq!(market_item("Nordfeld-Bier", &mut db).as_deref(), Some("Nordfeld Beer"));
        assert_eq!(market_item("Roter Trank", &mut db).as_deref(), Some("Red Potion"));
        assert_eq!(market_item("Potion rouge", &mut db).as_deref(), Some("Red Potion"));
        assert_eq!(market_item("+7 Nordfeld-Bier", &mut db).as_deref(), Some("+7 Nordfeld Beer"));
        assert_eq!(market_item("Red Potion", &mut db).as_deref(), Some("Red Potion"));
        assert_eq!(db.foreign_item("Elunium"), None, "an English name stays English");
        // Every foreign name that is an English item's too is that English item.
        let foreign = include_str!("../assets/roz_items_lang.tsv");
        for l in foreign.lines().filter(|l| !l.starts_with('#')).take(4000) {
            let mut f = l.split('\t');
            let (Some(_), Some(_), Some(name)) = (f.next(), f.next(), f.next()) else { continue };
            if let Some(en) = db.exact_game_item(name) {
                assert_eq!(db.foreign_item(name), None, "{name} is the English {en}");
            }
        }
    }

    #[test]
    fn the_merchant_from_the_window_title() {
        assert_eq!(merchant_in_title("Merchant Shop - dashangren").as_deref(), Some("dashangren"));
        // The client's title letter for letter (the title bar read from its pixels): the name as
        // it stands, signs, digits, spaces and case and all.
        assert_eq!(merchant_in_title("Merchant Shop - ~Broterwerb~").as_deref(), Some("~Broterwerb~"));
        assert_eq!(merchant_in_title("Merchant Shop - _Deal-with Chipi 2_").as_deref(), Some("_Deal-with Chipi 2_"));
        assert_eq!(merchant_in_title("Buying Store - -=Testkaeufer=-").as_deref(), Some("-=Testkaeufer=-"));
        // The client's buying store, from the pixels and as the OCR read it (16.10.2026).
        assert_eq!(title_and_merchant("Buying Shop - Ragnar"), Some((false, "Ragnar".to_string())));
        assert_eq!(title_and_merchant("Buyinq Shop\u{fffd} Ragnar"), Some((false, "Ragnar".to_string())));
        assert!(!vending_title("Buying Store - -=Testkaeufer=-"));
        assert_eq!(merchant_in_title("Merchant Shop - ~"), None, "no name of two letters or digits");
        // An OCR read off somewhere: a sign between the dash and the name is the OCR's.
        assert_eq!(merchant_in_title("Merchant Shop—~Broterwerb~").as_deref(), Some("Broterwerb~"));
        assert_eq!(merchant_in_title("Merchant Shop—Annex").as_deref(), Some("Annex"));
        assert_eq!(merchant_in_title("merchant shop – Luna Moon ").as_deref(), Some("Luna Moon"));
        assert_eq!(merchant_in_title("MerchantShop-X_Y").as_deref(), Some("X_Y"));
        assert_eq!(merchant_in_title("s- Merchant Shop— Seller_9").as_deref(), Some("Seller_9"), "a speck read in front");
        assert_eq!(merchant_in_title("Best prices, Merchant Shop - X"), None, "only at the start");
        assert_eq!(merchant_in_title("Merchant Shop - "), None);
        assert_eq!(merchant_in_title("Cheap Hammers"), None);
        assert_eq!(merchant_in_title("Shop Items"), None);
        // "Shop" a letter or two off, as the panel read of a market walk gave it (910_panel.txt),
        // with the dash after it.
        assert_eq!(merchant_in_title("Merchant op—Lisel_Hexe").as_deref(), Some("Lisel_Hexe"));
        assert_eq!(merchant_in_title("s— Merchant 5hop - Bandito").as_deref(), Some("Bandito"));
        assert_eq!(merchant_in_title("MerchantShoo-Bandito").as_deref(), Some("Bandito"));
        // Not the title bar: other words, no dash, or the bar split in two by the OCR
        // (17983_panel.txt: "Merc ant" and "op an2Merc -").
        assert_eq!(merchant_in_title("Merchant Bob - Cheap"), None);
        assert_eq!(merchant_in_title("Merchants welcome - cheap"), None);
        assert_eq!(merchant_in_title("Merchant Guild"), None);
        assert_eq!(merchant_in_title("Merchant's Essence Lv. 1"), None);
        assert_eq!(merchant_in_title("Merc ant"), None);
        assert_eq!(merchant_in_title("op an2Merc -"), None);
        assert_eq!(merchant_in_title("[Wanderer Merchant]"), None);
    }

    #[test]
    fn the_vending_windows_title() {
        assert!(vending_title("Merchant Shop - Bandito"));
        assert!(vending_title("e— Merchant Shop— Merchant-Seller"));
        assert!(vending_title("Merchant op—Bandito"), "a letter or two off");
        assert!(!vending_title("Buying Store - Bandito"), "a buying store's");
        for other in ["My Vending Shop", "Shop Items", "Merchant's Essence Lv, 1", "Merc ant", "Merchant Shop"] {
            assert!(!vending_title(other), "{other}");
        }
        // The client's title alone, as the title bar read from its pixels gives it where the name
        // after it could not be read: another player's vending window (buying store), the
        // merchant unknown.
        assert!(vending_title("Merchant Shop - ") && store_title("Merchant Shop - ") && store_title("Merchant Shop -"));
        assert!(!vending_title("Buying Store - ") && store_title("Buying Store - "));
        assert_eq!((merchant_in_title("Merchant Shop - "), merchant_in_title("Buying Store - ")), (None, None));
        assert!(store_title("Merchant Shop - Bandito") && !store_title("Shop Items") && !store_title("My Vending Shop"));
    }

    #[test]
    fn costumes_and_other_names_in_brackets() {
        let mut db = Prices::embedded();
        // The word in brackets in front is part of the name: a costume is no piece of gear.
        assert_eq!(market_item("[Costume] Kumamon Doll", &mut db), Some("[Costume] Kumamon Doll".into()));
        assert_eq!(market_item("[Costume] Nordfeld Platinum Helm", &mut db), Some("[Costume] Nordfeld Platinum Helm".into()));
        assert_eq!(market_item("Nordfeld Platinum Helm [1]", &mut db), Some("Nordfeld Platinum Helm".into()));
        // As Windows OCR read them (17916_panel.png): "rn" for "m", the second line joined.
        assert_eq!(market_item("[Costurne] Ternari Candy Hair", &mut db), Some("[Costume] Temari Candy Hair".into()), "as the client spells it");
        assert_eq!(market_item("[Costurne] Fluffi Bunny Cape", &mut db), Some("[Costume] Fluffy Bunny Cape".into()));
        // Slots stay out of the name, wherever they are.
        assert_eq!(market_item("+7 Blade [4]", &mut db), Some("+7 Blade".into()));
        assert_eq!(market_item("[4] Blade", &mut db), Some("Blade".into()));
        assert_eq!(canonical_item("[Costume] Kumamon Doll", &db), Some("[Costume] Kumamon Doll".into()));
    }

    /// A name the NPC price table spells otherwise than the game goes in as the game spells it,
    /// also from a tracker of 1.3.234 or older, which sent the table's spelling (see
    /// `loot::as_in_game`).
    #[test]
    fn names_as_the_game_spells_them() {
        let mut db = Prices::embedded();
        assert_eq!(market_item("VIT Exchange Stone (Lower)", &mut db), Some("VIT Exchange Stone (Lower)".into()));
        assert_eq!(market_item("+7 Sting hat", &mut db), Some("+7 Sting Hat".into()));
        for (sent, kept) in [("VIT Exchange Stone(Lower)", "VIT Exchange Stone (Lower)"), ("AGI Exchange Stone(Middle)", "AGI Exchange Stone (Middle)"), ("Costume Pig Nose", "[Costume] Pig Nose"), ("Tri Joint Card", "Tri-Joint Card"), ("+7 Sting hat", "+7 Sting Hat"), ("+7 Blade", "+7 Blade")] {
            assert_eq!(canonical_item(sent, &db).as_deref(), Some(kept), "{sent}");
            assert_eq!(game_spelling(sent).as_deref(), (sent != kept).then_some(kept), "{sent}");
        }
        assert_eq!(game_spelling("+8 Selling`Man's Gladius"), None, "a forged piece's name");
    }

    /// A cut name several items start with: what it may be, for the Shop Search to tell by the
    /// item's picture.
    #[test]
    fn the_pieces_a_cut_name_may_be() {
        let mut db = Prices::embedded();
        let shown = |v: &[(String, Vec<String>)]| v.iter().map(|(i, c)| format!("{i} {}", c.join("+"))).collect::<Vec<_>>();
        // 10001_panel.png: four items of the client start with "Subjugation Team" (the NPC list's
        // "Subjugation Team's Boots" is no name the client shows, since 1.3.89 no choice).
        assert_eq!(market_piece("Athletic Subjugation Team...", &mut db), None);
        assert_eq!(
            shown(&market_piece_choices("Athletic Subjugation Team...", &mut db)),
            ["Subjugation Team Boots Kukre Card", "Subjugation Team's Armor Kukre Card", "Subjugation Team's Ring Kukre Card", "Subjugation Team's Shoulder Belt Kukre Card"]
        );
        assert_eq!(market_piece("+9 Hard Subjugation Team...", &mut db), None);
        let hard = market_piece_choices("+9 Hard Subjugation Team...", &mut db);
        assert_eq!(hard.len(), 4, "{hard:?}");
        assert!(hard.iter().all(|(i, c)| i.starts_with("+9 Subjugation Team") && c == &["Pupa Card"]), "{hard:?}");
        // One item: what `market_piece` gives.
        assert_eq!(shown(&market_piece_choices("+9 Subjugation Team's Ar...", &mut db)), ["+9 Subjugation Team's Armor "]);
        // Cut where the item's name ends: its slots followed ("Subjugation Team's Armor [1]" in
        // the Shop Search, 17.10.2026 14:51).
        assert_eq!(market_piece("Subjugation Team's Armor...", &mut db), Some(("Subjugation Team's Armor".into(), vec![])));
        assert_eq!(market_piece("+4 Subjugation Team's Armor...", &mut db), Some(("+4 Subjugation Team's Armor".into(), vec![])));
        assert_eq!(shown(&market_piece_choices("Subjugation Team's Armor...", &mut db)), ["Subjugation Team's Armor "]);
        // Not cut, cut before the item, or too short: nothing.
        assert!(market_piece_choices("Subjugation Team's Ring [1]", &mut db).is_empty());
        assert!(market_piece_choices("Double Bloo...", &mut db).is_empty());
        assert!(market_piece_choices("Su...", &mut db).is_empty());
    }

    #[test]
    fn a_name_cut_short_in_its_card_word() {
        let mut db = Prices::embedded();
        // 8569_panel.png: the item whole, its card one of six.
        let (item, cards) = market_piece("+7 Nordfeld Platinum Helm of Nord...", &mut db).unwrap();
        assert_eq!((item.as_str(), cards.len()), ("+7 Nordfeld Platinum Helm", 1));
        assert_eq!(canonical_cards(&cards, &db), Some(cards.clone()), "cards of the game, one of them");
        // Not cut short: "of Nord" is no card word.
        assert_eq!(market_piece("+7 Nordfeld Platinum Helm of Nord", &mut db), None);
        // Cut in the item's name after the cards: the one item it starts.
        let (item, cards) = market_piece("+9 Double Kingbird Gakkung B...", &mut db).unwrap();
        assert_eq!((item.as_str(), cards.len()), ("+9 Gakkung Bow", 2));
    }

    #[test]
    fn a_rows_name_that_lost_a_thin_letter() {
        let mut db = Prices::embedded();
        // 8501_panel.png: "Muffer" for Muffler, twice.
        assert_eq!(market_piece_in_row("Muffer", &mut db), Some(("Muffler".into(), vec![])));
        assert_eq!(market_piece_in_row("+7 Muffer", &mut db), Some(("+7 Muffler".into(), vec![])));
        // Not for an item window's title (its options are read with it), nor short names.
        assert_eq!(market_piece("Muffer", &mut db), None);
        assert_eq!(market_piece_in_row("Bade", &mut db), None);
        assert_eq!(market_piece_in_row("Qwxzy Gizmo", &mut db), None);
    }

    #[test]
    fn a_look_alike_inside_a_letter_pair_the_ocr_merges() {
        let mut db = Prices::embedded();
        // The "l" of "Mantle" read as an I or a 1: the "tl" that may be an "h" read wrong (see
        // `loot::merged`) does not keep the piece from its name.
        assert_eq!(market_piece("Nordfeld MantIe", &mut db), Some(("Nordfeld Mantle".into(), vec![])));
        assert_eq!(market_piece("+7 Nordfeld MantIe", &mut db), Some(("+7 Nordfeld Mantle".into(), vec![])));
        assert_eq!(market_piece_in_row("+7 Nordfeld Mant1e", &mut db), Some(("+7 Nordfeld Mantle".into(), vec![])));
    }

    #[test]
    fn forged_pieces_with_the_short_names_of_this_pcs_client() {
        // tools/kurznamen.py shortened the client's names ("Glad") and star crumbs ("VVVS ").
        let _t = crate::kurznamen::trial("Glad\tGladius\nStun\tStunner\n");
        let mut db = Prices::embedded();
        let piece = |item: &str, maker: &str, stars: Option<&str>, element: Option<&str>| {
            Some(Crafted { item: item.into(), maker: maker.into(), stars: stars.map(String::from), element: element.map(String::from), sure: false })
        };
        assert_eq!(crafted_piece("VVVS BonkjisGlad", &mut db), piece("Gladius", "Bonkji", Some("Very Very Very Strong"), None));
        assert_eq!(crafted_piece("+9 VVVS BonkjisStun", &mut db), piece("+9 Stunner", "Bonkji", Some("Very Very Very Strong"), None));
        assert_eq!(crafted_piece("VVS Banditos Ice Glad", &mut db), piece("Gladius", "Bandito", Some("Very Very Strong"), Some("Ice")));
        assert_eq!(crafted_piece("VS SellroysSaber", &mut db), piece("Saber", "Sellroy", Some("Very Strong"), None));
        // The OCR's "W" for a "VV".
        assert_eq!(crafted_piece("WVS BonkjisGlad", &mut db), piece("Gladius", "Bonkji", Some("Very Very Very Strong"), None));
        assert_eq!(crafted_piece("Lisel_HexesGlad", &mut db), piece("Gladius", "Lisel_Hexe", None, None));
        // The game's words still.
        assert_eq!(crafted_piece("Very Very Very StrongBanditosFinger", &mut db), piece("Finger", "Bandito", Some("Very Very Very Strong"), None));
        // No star crumbs: four, none glued, any other client (a maker may be named "VS Bob").
        assert_eq!(forge_words_of("VVVVS Bob", true).0, None);
        assert_eq!(forge_words_of("VVSBob", true).0, None);
        assert_eq!(forge_words_of("VS Bob", false), (None, "VS Bob"));
        assert_eq!(forge_words_of("VVS Bob", true), (Some("Very Very Strong".into()), "Bob"));
    }

    #[test]
    fn forged_and_brewed_pieces() {
        let mut db = Prices::embedded();
        let piece = |item: &str, maker: &str, stars: Option<&str>, element: Option<&str>| {
            Some(Crafted { item: item.into(), maker: maker.into(), stars: stars.map(String::from), element: element.map(String::from), sure: false })
        };
        // As the client names them (2643, 29134, 1584 and 4257_panel.txt of a market walk, the
        // makers' names replaced): maker, genitive s and item glued together.
        assert_eq!(crafted_piece("Lisel_HexesGladius", &mut db), piece("Gladius", "Lisel_Hexe", None, None));
        // A maker whose name ends in a letter beyond ASCII.
        assert_eq!(crafted_piece("JörgüsGladius", &mut db), piece("Gladius", "Jörgü", None, None));
        assert_eq!(crafted_piece("HödrsEmbryo", &mut db), piece("Embryo", "Hödr", None, None));
        assert_eq!(crafted_piece("BanditosEmbryo", &mut db), piece("Embryo", "Bandito", None, None));
        assert_eq!(crafted_piece("Fresh2SellsEmbryo", &mut db), piece("Embryo", "Fresh2Sell", None, None));
        assert_eq!(crafted_piece("Merchant-SellersAlcohol", &mut db), piece("Alcohol", "Merchant-Seller", None, None));
        assert_eq!(crafted_piece("Very Very Very StrongBanditosFinger", &mut db), piece("Finger", "Bandito", Some("Very Very Very Strong"), None));
        // The element after the maker's genitive, as the client's texts put it ("s Fire"),
        // spaced from the item or not; a maker's name that ends in "s" (the client's stand-in).
        assert_eq!(crafted_piece("Very StrongLisel_Hexes FireGladius", &mut db), piece("Gladius", "Lisel_Hexe", Some("Very Strong"), Some("Fire")));
        assert_eq!(crafted_piece("Very Very StrongBanditos Ice Gladius", &mut db), piece("Gladius", "Bandito", Some("Very Very Strong"), Some("Ice")));
        assert_eq!(crafted_piece("Very Very StrongNamelesss Wind Gladius", &mut db), piece("Gladius", "Nameless", Some("Very Very Strong"), Some("Wind")));
        assert_eq!(crafted_piece("Selling`Mans EarthGladius", &mut db), piece("Gladius", "Selling`Man", None, Some("Earth")));
        // Cut right after the element: no item to tell.
        assert_eq!(crafted_piece("Very Very StrongNamelesss Wind...", &mut db), None);
        // A maker whose name begins like an element is a maker.
        assert_eq!(crafted_piece("Very StrongFiresGladius", &mut db), piece("Gladius", "Fire", Some("Very Strong"), None));
        assert_eq!(crafted_piece("+7 Lisel_HexesGladius", &mut db), piece("+7 Gladius", "Lisel_Hexe", None, None));
        // A maker whose name has an "s" before a capital: the cut that gives an item.
        assert_eq!(crafted_piece("JamesBondsGladius", &mut db), piece("Gladius", "JamesBond", None, None));
        // Items of the game with a genitive, also with the apostrophe glued or lost by the OCR.
        for name in ["Gnarb'sBoots", "Ore'sFang", "Nordfeld soldier'sA Ü", "Nordfeld Soldier's Armor", "GuardsBoots", "Subiugation TearnsRing", "Zenorcs Fang"] {
            assert_eq!(crafted_piece(name, &mut db), None, "{name}");
        }
        // Too little of the item, or no maker.
        assert_eq!(crafted_piece("Lisel_HexesGl...", &mut db), None);
        assert_eq!(crafted_piece("sGladius", &mut db), None);
        assert_eq!(crafted_piece("Archeologistis Shoes", &mut db), None);
        // A maker no character may be called: what the OCR read of a name in part.
        assert_eq!(crafted_piece("ery Very Very StrongSellroysFinger", &mut db), None);
        assert_eq!(crafted_piece("Very Very Very Strlé ongSellroysSaber", &mut db), None);
        assert_eq!(crafted_piece("Very Very Very StrongSellroysSaber", &mut db), piece("Saber", "Sellroy", Some("Very Very Very Strong"), None));
        assert_eq!(crafted_piece("Deal with Chipi 2sGladius", &mut db), piece("Gladius", "Deal with Chipi 2", None, None));
        // A store's row stays without them: no plain piece's price.
        assert_eq!(market_piece("Lisel_HexesGladius", &mut db), None);
        assert_eq!(market_piece("Very Very Very StrongBanditosFinger", &mut db), None);
    }

    /// A crafted piece in the market under its full name: the maker's prefix as the game names it,
    /// its options alone as options (the user, 17.10.2026: "mit vollen Namen und Prefix vom
    /// Schmied und den richtigen Affixen").
    #[test]
    fn a_crafted_pieces_full_name() {
        let db = Prices::embedded();
        let item = |n: &str| db.exact_game_item(n);
        let made = |item: &str, maker: &str, stars: Option<&str>, element: Option<&str>| Crafted { item: item.into(), maker: maker.into(), stars: stars.map(String::from), element: element.map(String::from), sure: true };
        let cases = [
            (made("+8 Gladius", "Selling`Man", None, None), "+8 Selling`Man's Gladius"),
            (made("+9 Saber", "Bonkji", Some("Very Very Very Strong"), Some("Fire")), "+9 Very Very Very Strong Bonkji's Fire Saber"),
            (made("Embryo", "Sumosell", None, None), "Sumosell's Embryo"),
            (made("Sage's Diary", "Selling`Man", None, None), "Selling`Man's Sage's Diary"),
            (made("Gladius", "Bob's Mom", None, None), "Bob's Mom's Gladius"),
            (made("+9 Saber", "Bonkji...", Some("Very Very Very Strong"), None), "+9 Very Very Very Strong Bonkji...'s Saber"),
        ];
        for (c, name) in cases {
            assert_eq!(crafted_name(&c), name);
            assert_eq!(crafted_from_name(name, &item), Some(c.clone()), "{name}");
            assert_eq!(crafted_item(name, &item), c.item);
        }
        // No crafted piece: an item of the game, a stand-in for the maker, no item after the maker.
        for name in ["Guard's Boots", "+7 Archeologist's Shoes", "Nameless's Gladius", "Bonkji's Sabre", "+8 Very Strong", "Very  Strong Bonkji's Saber"] {
            assert_eq!(crafted_from_name(name, &item), None, "{name}");
        }
        assert_eq!(crafted_item("+7 Guard's Boots", &item), "+7 Guard's Boots");
        // The upload's options: maker, star crumbs and element in front of the options.
        let affixes: Vec<String> = ["Hergestellt von Selling`Man", "Very Strong", "Wind", "ATK +39", "MHP +352"].map(String::from).to_vec();
        assert_eq!(made_by(&affixes), Some(("Selling`Man".into(), Some("Very Strong".into()), Some("Wind".into()), 3)));
        assert_eq!(made_by(&affixes[3..]), None);
        let embryo: Vec<String> = vec!["Hergestellt von Sumosell".into()];
        assert_eq!(made_by(&embryo), Some(("Sumosell".into(), None, None, 1)));
        // The client's stand-in for a name not loaded yet, in its languages, is no maker.
        for m in ["Nameless", "nameless", "Unbekannt", "Sans nom", "Tanpa nama"] {
            assert!(nameless_maker(m) && !maker_ok(m), "{m}");
        }
        for m in ["Selling`Man", "Bonkji...", "Hödr", "Deal with Chipi 2"] {
            assert!(maker_ok(m), "{m}");
        }
        for m in ["", "x", "...", " Bonkji", "Selling`Man the Twenty-Fourth"] {
            assert!(!maker_ok(m), "{m:?}");
        }
    }

    #[test]
    fn item_names_from_store_windows() {
        let mut db = Prices::embedded();
        assert_eq!(market_item("Elunium", &mut db), Some("Elunium".into()));
        assert_eq!(market_item("Elunlum", &mut db), Some("Elunium".into()));
        assert_eq!(market_item("+7 Blade [4]", &mut db), Some("+7 Blade".into()));
        assert_eq!(market_item("+7Blade[4]", &mut db), Some("+7 Blade".into()));
        assert_eq!(market_item("+ 7 Blade [4]", &mut db), Some("+7 Blade".into()));
        assert_eq!(market_item("+0 Blade", &mut db), Some("Blade".into()));
        assert_eq!(market_item("Poring Card", &mut db), Some("Poring Card".into()));
        assert_eq!(market_item("S> Elu billig", &mut db), None);
        // Pieces with cards: the item, the cards apart; a name the window cut short.
        assert_eq!(market_item("Bloody Blade", &mut db), Some("Blade".into()));
        let skel = || "Archer Skeleton Card".to_string();
        assert_eq!(market_piece("+9 Double Kingbird Gakkung Bow", &mut db), Some(("+9 Gakkung Bow".into(), vec![skel(), skel()])));
        assert_eq!(market_piece("+9 Double Kingbird Gakkung B...", &mut db), Some(("+9 Gakkung Bow".into(), vec![skel(), skel()])));
        assert_eq!(market_piece("Gakkung B…", &mut db), Some(("Gakkung Bow".into(), vec![])));
        assert_eq!(market_piece("Kingbird Nichtda", &mut db), None, "card words alone make no item");
        // A bracket the window left open (1584_panel.txt): the one converter it fits, else none.
        assert_eq!(market_item("Elemental Converter (F", &mut db), Some("Elemental Converter (Fire)".into()));
        assert_eq!(market_item("Elemental Converter (W", &mut db), None, "Water or Wind");
        assert_eq!(market_item("LUK Stone (Upper)", &mut db), Some("LUK Stone (Upper)".into()));
        assert_eq!(canonical_cards(&[skel(), "Poring Card / Lunatic Card".into()], &db), Some(vec![skel(), "Poring Card / Lunatic Card".into()]));
        assert_eq!(canonical_cards(&["Elunium".into()], &db), None, "no card");
        assert_eq!(market_item("+77 Blade", &mut db), None);
        assert_eq!(market_item("|||", &mut db), None);
        // The server takes exact names only.
        assert_eq!(canonical_item("elunium", &db), Some("Elunium".into()));
        assert_eq!(canonical_item("+7 Blade", &db), Some("+7 Blade".into()));
        assert_eq!(canonical_item("Elunlum", &db), None);
        assert_eq!(canonical_item("DROP TABLE obs", &db), None);
    }

    #[test]
    fn an_item_windows_title_one_letter_off() {
        let mut db = Prices::embedded();
        // 14248_panel.png: "+7 Muffler" read as "+7 Muffer"; too short for the loose match.
        assert_eq!(market_piece("+7 Muffer", &mut db), None);
        assert_eq!(item_one_slip("+7 Muffer", &mut db), Some("+7 Muffler".into()));
        assert_eq!(item_one_slip("Mufflerr", &mut db), Some("Muffler".into()));
        // An item itself, short names, cards or brackets: nothing to mend.
        assert_eq!(item_one_slip("Muffler", &mut db), None);
        assert_eq!(item_one_slip("Bladf", &mut db), None, "five letters");
        assert_eq!(item_one_slip("[Costume] Muffer", &mut db), None);
        // Two items one letter away ("Garlet" and "Garnet"): no guess; nothing near: none.
        assert_eq!(item_one_slip("Garqet", &mut db), None);
        assert_eq!(item_one_slip("Garlet", &mut db), None, "an item as read");
        assert_eq!(item_one_slip("Qwxzyvb", &mut db), None);
    }

    #[test]
    fn medians_and_ranges() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[5]), Some(5));
        assert_eq!(median(&[1, 3, 10]), Some(3));
        assert_eq!(median(&[1, 3, 10, 20]), Some(6));
        let s = stats(&[100_000, 120_000, 110_000, 1, 95_000_000]).unwrap();
        assert_eq!(s.median, 110_000);
        // The typo and the misread are no "lowest" and "highest" price.
        assert_eq!((s.min, s.max, s.count), (100_000, 120_000, 5));
        assert_eq!(stats(&[]), None);
        let one = stats(&[42]).unwrap();
        assert_eq!((one.median, one.min, one.max, one.count), (42, 42, 42, 1));
    }

    #[test]
    fn daily_medians_by_utc_day() {
        let d0 = 20_000 * 86_400;
        let v = daily_medians(&[(d0 + 10, 100), (d0 + 3600, 300), (d0 + 7200, 200), (d0 + 86_400 + 5, 500), (d0 - 1, 7)]);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], (19_999, DayStat { median: 7, count: 1 }));
        assert_eq!(v[1], (20_000, DayStat { median: 200, count: 3 }));
        assert_eq!(v[2].1.median, 500);
        assert_eq!(day_date(20_000), "2024-10-04");
    }

    /// New prices on the server bump `fresh` and name their items in lower case, the newest
    /// [`FRESH_ITEMS`] kept; on the server's PC its count of prices goes up at once.
    #[test]
    fn stored_prices_are_fresh() {
        let mut st = MarketState { server: ServerStatus::Running { addr: "127.0.0.1:8787".into(), stored: 10 }, ..Default::default() };
        st.stored(2, ["Elunium".to_string(), "oridecon".to_string()]);
        assert_eq!((st.fresh, st.fresh_items.get("elunium"), st.fresh_items.get("oridecon")), (1, Some(&1), Some(&1)));
        assert_eq!(st.server, ServerStatus::Running { addr: "127.0.0.1:8787".into(), stored: 12 });
        let ver = st.ver;
        for i in 0..FRESH_ITEMS + 50 {
            st.stored(0, [format!("Item {i}")]);
        }
        assert_eq!(st.fresh_items.len(), FRESH_ITEMS);
        assert_eq!(st.fresh_items.get(&format!("item {}", FRESH_ITEMS + 49)), Some(&st.fresh));
        assert!(!st.fresh_items.contains_key("elunium"), "the oldest go");
        assert!(st.ver > ver);
    }

    /// An upload the server took tells the market page at once, with its items. One that failed
    /// is tried again after `RETRY_FIRST` (a restart of the server's PC takes seconds), then
    /// twice as long each time; up to 1.3.138 the first try again came after a minute.
    #[test]
    fn prices_taken_show_at_once_and_a_failure_is_tried_soon() {
        let dir = std::env::temp_dir().join(format!("grindwatch_market_fresh_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A server of its own, not the Worker's: that one would put the PC's Tailscale Funnel on it.
        let s = crate::market_server::Server::start(crate::market_server::Options::new("127.0.0.1:0", dir.join("srv").join(DB_FILE), "")).unwrap();
        let url = format!("http://{}", s.addr());
        let mut w = Worker::new(MarketConfig { server_url: url.clone(), ..Default::default() }, None, dir.clone());
        let now = chrono::Utc::now().timestamp();
        let row = |item: &str, price: u64| Observation { merchant: Some("Annex".into()), ..obs(item, price, StoreKind::Vending, "Prontera Market Street", now) };
        w.command(Cmd::Observe(vec![row("Elunium", 9_000)]));
        let state = w.state();
        let before = state.lock().unwrap().fresh;
        w.upload(&url);
        {
            let st = state.lock().unwrap();
            assert_eq!(st.upload.as_ref().map(|u| u.1.clone()), Some(Ok(1)));
            assert_eq!(st.fresh, before + 1);
            assert_eq!(st.fresh_items.get("elunium"), Some(&st.fresh));
        }
        s.stop();
        w.command(Cmd::Observe(vec![row("Oridecon", 13_000)]));
        let fresh = state.lock().unwrap().fresh;
        for wait in [RETRY_FIRST, RETRY_FIRST * 2] {
            w.upload(&url);
            let left = w.next_upload.saturating_duration_since(Instant::now());
            assert!(left <= wait && left + Duration::from_secs(3) > wait, "{left:?} instead of {wait:?}");
        }
        assert_eq!(state.lock().unwrap().fresh, fresh, "nothing reached the server");
        assert_eq!(w.pending(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The rows waiting for the map are kept over a restart: back after a short pause, gone after
    /// a long one (a warp would not have been seen) or once read longer than the wait allows; no
    /// rows, no file. Their ticks lie before the start, so `drop_before(0.0)` takes just them.
    #[test]
    fn rows_waiting_for_the_map_are_kept_over_a_restart() {
        let dir = std::env::temp_dir().join(format!("grindwatch_held_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(HELD_FILE);
        let unix = 1_792_234_000;
        let row = |item: &str, seen: i64| obs(item, 17_000, StoreKind::Vending, "", seen);
        let saved = HeldSaved { hwnd: 4242, char: Some("Mafioso".into()), rows: vec![row("Elunium", unix - 30), row("Steel", unix - HELD_SECS as i64 - 5)], saved: unix };
        save_held(&path, &[saved.clone()]).unwrap();
        let back = load_held(&path, unix + 20);
        assert_eq!(back.len(), 1);
        assert_eq!((back[0].hwnd, back[0].char.as_deref()), (4242, Some("Mafioso")));
        assert_eq!(back[0].rows.iter().map(|o| o.item.as_str()).collect::<Vec<_>>(), ["Elunium"], "read too long ago");
        assert!(load_held(&path, unix + HELD_RESTORE_SECS + 1).is_empty(), "too long a pause");
        let mut h = Held::default();
        h.add(vec![row("Jellopy", unix + 25)], 3.0);
        h.add_saved(back[0].rows.clone(), 3.0, unix + 25);
        assert_eq!(h.len(), 2);
        assert_eq!(h.take_from("Prontera Market Street", 4.0, 0.0).iter().map(|o| o.item.as_str()).collect::<Vec<_>>(), ["Jellopy"]);
        assert_eq!(h.drop_before(0.0), 1);
        save_held(&path, &[]).unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_same_store_counts_once() {
        let mut q = Queue::default();
        let t = 1_760_000_000;
        assert!(q.add(obs("Elunium", 100_000, StoreKind::Vending, "prontera", t), t));
        // Looked at again a minute later, an amount sold meanwhile: the same row.
        let mut again = obs("Elunium", 100_000, StoreKind::Vending, "prontera", t + 60);
        again.amount = Some(3);
        assert!(!q.add(again.clone(), t + 60));
        // Another price, another kind, another map: new rows.
        assert!(q.add(obs("Elunium", 95_000, StoreKind::Vending, "prontera", t), t + 61));
        assert!(q.add(obs("Elunium", 100_000, StoreKind::Buying, "prontera", t), t + 62));
        assert!(q.add(obs("Elunium", 100_000, StoreKind::Vending, "geffen", t), t + 63));
        assert_eq!(q.pending.len(), 4);
        // Still there in the next hour: the price still holds and counts again (the server keeps
        // one row per offer and hour).
        let next_hour = (t / DEDUP_SECS + 1) * DEDUP_SECS + 5;
        assert!(q.add(Observation { seen_at: next_hour, ..again.clone() }, next_hour));
        assert_eq!(q.pending.len(), 5);
        assert!(!q.add(Observation { seen_at: next_hour + 600, ..again }, next_hour + 600));
    }

    #[test]
    fn waiting_prices_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("grindwatch_market_queue_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(QUEUE_FILE);
        let now = chrono::Utc::now().timestamp();
        let mut q = Queue::default();
        q.add(obs("Elunium", 100_000, StoreKind::Vending, "prontera", now), now);
        q.add(obs("Oridecon", 90_000, StoreKind::Buying, "prontera", now), now);
        q.save(&path).unwrap();
        let mut back = Queue::load(&path);
        assert_eq!(back, q);
        // The repeat is still known after the restart.
        assert!(!back.add(obs("Elunium", 100_000, StoreKind::Vending, "prontera", now + 5), now + 5));
        // Too old for the server: dropped.
        back.pending.push(obs("Jellopy", 10, StoreKind::Vending, "prontera", now - MAX_AGE_SECS - 1));
        back.prune(now);
        assert_eq!(back.pending.len(), 2);
        back.sent(1);
        assert_eq!(back.pending[0].item, "Oridecon");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The player's counts of the day survive a restart (an update installs one), another day
    /// starts from nothing.
    #[test]
    fn the_days_counts_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("grindwatch_market_counts_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(QUEUE_FILE);
        let mut q = Queue::default();
        q.count("2026-10-17", DayCounts { taken: 12, ..Default::default() });
        q.count("2026-10-17", DayCounts { sent: 9, rejected: 1, ..Default::default() });
        q.save(&path).unwrap();
        let mut back = Queue::load(&path);
        assert_eq!(back.count("2026-10-17", DayCounts::default()), DayCounts { taken: 12, sent: 9, rejected: 1 });
        assert_eq!(back.count("2026-10-18", DayCounts { taken: 2, ..Default::default() }), DayCounts { taken: 2, sent: 0, rejected: 0 });
        // A queue of a tracker before: no counts, nothing else lost.
        std::fs::write(&path, r#"{"pending":[],"recent":{"x":1}}"#).unwrap();
        let old = Queue::load(&path);
        assert_eq!((old.recent.len(), old.counts), (1, DayCounts::default()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queue_is_capped() {
        let mut q = Queue::default();
        let t = 1_760_000_000;
        for i in 0..(MAX_PENDING as u64 + 10) {
            q.add(obs("Jellopy", 10 + i, StoreKind::Vending, "prontera", t), t);
        }
        assert_eq!(q.pending.len(), MAX_PENDING);
        assert_eq!(q.pending[0].price, 20, "the oldest went first");
        assert_eq!(q.batch().len(), BATCH);
    }

    #[test]
    fn rows_without_a_map_wait_for_it() {
        let mut h = Held::default();
        let o = |item: &str| Observation { map: None, ..obs(item, 100, StoreKind::Vending, "", 1_760_000_000) };
        h.add(vec![o("Elunium"), o("Jellopy")], 10.0);
        h.add(vec![o("Oridecon")], 20.0 + HELD_SECS);
        assert_eq!(h.len(), 3);
        // The map read: the first two waited too long by now, the third goes with it.
        let out = h.take("Prontera", 25.0 + HELD_SECS);
        assert_eq!(out.iter().map(|o| (o.item.as_str(), o.map.as_deref())).collect::<Vec<_>>(), [("Oridecon", Some("Prontera"))]);
        assert!(h.is_empty());
        // Left the map: dropped.
        h.add(vec![o("Elunium")], 30.0);
        h.clear();
        assert!(h.take("Geffen", 31.0).is_empty());
        // Capped, the oldest first.
        for i in 0..(HELD_MAX + 5) {
            h.add(vec![o(&format!("Item{i}"))], 40.0);
        }
        assert_eq!(h.len(), HELD_MAX);
        assert_eq!(h.take("Prontera", 41.0)[0].item, "Item5");
    }

    #[test]
    fn install_ids_are_random() {
        let (a, b) = (new_install_id(), new_install_id());
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn the_own_server_comes_first() {
        let mut cfg = MarketConfig { server_url: " https://markt.example.de/ ".into(), ..Default::default() };
        if std::env::var_os("GRINDWATCH_MARKET_URL").is_none() {
            assert_eq!(server_url(&cfg, None), Some("https://markt.example.de".into()));
        }
        let own: std::net::SocketAddr = "0.0.0.0:8787".parse().unwrap();
        assert_eq!(server_url(&cfg, Some(own)), Some("http://127.0.0.1:8787".into()));
        cfg.server_url.clear();
        if std::env::var_os("GRINDWATCH_MARKET_URL").is_none() {
            // Nothing set and the download page not read: the server built in.
            assert_eq!(server_url(&cfg, None), Some(BUILTIN_SERVER.to_string()));
        }
    }

    #[test]
    fn the_common_server_from_the_download_page() {
        assert_eq!(parse_default_server(r#"{"server_url": "https://pc.tail1a2b3c.ts.net/"}"#), Some(Some("https://pc.tail1a2b3c.ts.net".into())));
        assert_eq!(parse_default_server(r#"{"server_url": ""}"#), Some(None), "no common server (yet)");
        assert_eq!(parse_default_server(r#"{"server_url": "http://unsicher.example"}"#), None);
        assert_eq!(parse_default_server(r#"{"server_url": "https://x.example/<script>"}"#), None);
        assert_eq!(parse_default_server("kaputt"), None);
    }

    /// What the page asks the server for an entry of the search, and how it names it.
    #[test]
    fn an_entry_of_the_search_and_its_query() {
        let hit = ItemHit { item: "+9 Subjugation Team's Armor".into(), variant: true, cards: vec!["Pupa Card".into()], ..Default::default() };
        let pick = Pick::of(&hit);
        assert_eq!(pick.name(), "+9 Hard Subjugation Team's Armor");
        assert_eq!(pick.query(), "item=%2B9%20Subjugation%20Team%27s%20Armor&variant=1&card=Pupa%20Card");
        assert_ne!(pick.key(), Pick::item(&hit.item).key(), "another answer than all of the item");
        assert_eq!(Pick::item("Elunium").query(), "item=Elunium");
        assert_eq!(Pick::item("Elunium").key(), "Elunium");
        // Two different cards: the item with its cards in brackets.
        let two = Pick { cards: vec!["Hydra Card".into(), "Pupa Card".into()], ..pick.clone() };
        assert_eq!(two.name(), "+9 Subjugation Team's Armor [Hydra Card, Pupa Card]");
        // A piece of the search by options opens the pieces alike to it; a card stays all of it.
        let o = Offer { item: String::new(), shop: String::new(), merchant: "X".into(), affixes: vec!["INT +1".into()], enchants: None, slots: None, cards: Vec::new(), source: String::new(), kind: StoreKind::Vending, price: 1, amount: None, map: String::new(), pos: None, seen_at: 0, reader: String::new(), install: String::new() };
        assert_eq!(Pick::of_piece("Subjugation Team's Ring", &o), Pick { item: "Subjugation Team's Ring".into(), variant: true, cards: vec![], affixes: vec!["INT +1".into()], enchants: None });
        assert_eq!(Pick::of_piece("Hydra Card", &o), Pick::item("Hydra Card"));
        // Older servers' answers have none of it.
        let old: ItemHit = serde_json::from_str(r#"{"item":"Elunium","count":3,"last_seen":1}"#).unwrap();
        assert!(!old.variant && old.cards.is_empty() && old.affixes.is_empty());
    }

    /// Options and enchantments apart as read, from the item windows of two recorded walks:
    /// a Nordfeld Soldier's Armor with "DEF +17" in its middle option box and empty slots
    /// (1015-1203086-w0_panel.png), a Subjugation Team's Ring without option boxes and "INT +1"
    /// in its fourth slot (1016-1016171-w0_panel.png). Not recorded: not known, not guessed.
    #[test]
    fn options_and_enchantments_apart() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let armor = s(&["MHP +313", "DEF +17", "MSP +25"]);
        assert_eq!(options_and_enchants(&armor, Some(&[])), Some((vec!["MHP +313", "DEF +17", "MSP +25"], vec![])));
        let ring = s(&["INT +1"]);
        assert_eq!(options_and_enchants(&ring, Some(&ring)), Some((vec![], vec!["INT +1"])));
        assert_eq!(options_and_enchants(&armor, None), None);
        assert_eq!(options_and_enchants(&ring, None), None);
        assert_eq!(options_and_enchants(&armor, Some(&ring)), None, "an answer that is not the end of the affixes");
        // Sent and taken back; older trackers send none.
        let o = Observation { affixes: ring.clone(), enchants: Some(ring.clone()), ..obs("Subjugation Team's Ring", 990_000, StoreKind::Vending, "prontera", 1) };
        let j = serde_json::to_string(&o).unwrap();
        assert!(j.contains(r#""enchants":["INT +1"]"#), "{j}");
        assert_eq!(serde_json::from_str::<Observation>(&j).unwrap(), o);
    }

    #[test]
    fn observations_as_json() {
        let o = obs("+7 Blade", 1_500_000, StoreKind::Buying, "prontera", 1_760_000_000);
        let j = serde_json::to_string(&o).unwrap();
        assert_eq!(j, r#"{"item":"+7 Blade","price":1500000,"amount":1,"kind":"buying","map":"prontera","seen_at":1760000000}"#);
        let back: Observation = serde_json::from_str(r#"{"item":"Elunium","price":5,"kind":"vending","seen_at":1}"#).unwrap();
        assert_eq!((back.amount, back.map, back.server, back.pos), (None, None, None, None));
        // Where the character stood: two numbers, which older servers leave aside.
        let at = Observation { pos: Some((152, 87)), ..o };
        let j = serde_json::to_string(&at).unwrap();
        assert!(j.contains(r#""pos":[152,87]"#), "{j}");
        assert_eq!(serde_json::from_str::<Observation>(&j).unwrap(), at);
    }
}
