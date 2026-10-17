//! The market reading's test mode (`debug/markt-test.flag`) as a recording of a walk through the
//! stores, and its replay (`examples/walkreplay.rs`): which item window went with which row,
//! which enchantment with which piece, which row was picked, measured again on what the client
//! really showed, as often as the reading changes.
//!
//! The market reading itself (`ShopWatch::scan`) is not touched: [`scan`] runs it as the tracker
//! does and, in the test mode (`ShopWatch::dev`), notes what it looked at: the light panels of the
//! frame (found again here, as the reading finds them), the area read and every OCR call with
//! the lines it gave.
//!
//! In the test mode, a scan of a client keeps `<stem>_meta.json` in `debug/markt-test/` when it
//! read a panel, handed rows on, noted something, began the client's recording or saw other
//! panels (other places or fingerprints) than the client's last record: the client, its
//! character and map, the frame's size, the tick, every light panel of the frame (the area read,
//! the panel, the area's fingerprint and every bit of it as a number), the area read in this scan,
//! every OCR call with the lines exactly as they came, and what the tracker made of the scan. A
//! scan that read a panel keeps its picture too (`<stem>_panel.png`, its parsed lines in
//! `<stem>_panel.txt` for `examples/panelparse.rs`) and the merchant's title bar
//! (`<stem>_titel.png`): the market reading names them "<stamp>_panel" and "<stamp>_titel" in
//! `Outcome::dev`, the record "<stem>_panel" and "<stem>_titel". A scan that looked for the
//! store's picked row (a window appeared beside the store, `Outcome::picked_at`) keeps the store
//! window's picture as well (`<stem>_laden.png`) when its pixels were not kept yet: the store is
//! mostly not read in that scan, and the market reading takes the pick from its pixels (an item
//! window goes with the row picked when it appeared). The replay needs no full frame:
//! it builds each scan's frame from the panels' pictures ([`rebuild`]). Only the first scan of
//! each store a client opens keeps its whole frame (`<stem>_bild.png`, `Meta::whole`, since
//! 1.3.59): the signs over the merchants and the mouse pointer are in no window. The first record of a
//! resumed recording (see below) keeps the pictures of its other windows too
//! (`<stem>_fenster<n>.png`).
//!
//! The stem is the scan's time of day and the client's place among the clients' windows:
//! "1014-2140123-w0" is 14 October, 21:40:12.3, the first window. No two records share a stem: a
//! stem given already (two scans in the same tenth of a second) or on disk (the clock set back,
//! as at the end of summer time) gets "-2", "-3", ... ([`Recorder`], [`ScanRecord::write`]).
//!
//! What the replay cannot know, and how it shows it ([`Step`]):
//! - The exact pixels of a panel are kept when it is read. A panel not read in a scan is pasted
//!   from a picture of the same fingerprint (all the market reading compares of a panel not read):
//!   when its low bits were others live, the step counts it in `approx`. Every rebuilt frame is
//!   checked to show the recorded panels in the same places with the same fingerprints
//!   (`Step::rebuilt`).
//! - The replay starts each run and client with an empty `ShopWatch`. A client whose recording
//!   began while the tracker had been reading its windows (the test mode turned on while it ran:
//!   [`Meta::resumed`]) may come out other than live in its first scans, as live knew windows and
//!   rows from before: the replay reads the windows of the first scan (their pictures are kept)
//!   and hands rows on that live had handed on before. Those scans are `Step::warmup` until the
//!   first one that reads a store and comes out as live. Starting the tracker with the flag in
//!   place has none.
//! - The market reading notes no picked row of the Shop Search window (it keeps that window out
//!   of the stores): the replay shows all it notes, nothing more.

use crate::imageops::{load_png_rgba, save_png_rgba, Rgba};
use crate::loot::Prices;
use crate::market_ocr::{panel_for_ocr, picked_band, price_cells, read_area, with_flat_panels, Outcome, Rect, SearchOffer, ShopWatch, StoreRow};
use crate::TextLine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// The end of a record's file name.
pub const META: &str = "_meta.json";

// ---------------------------------------------------------------------------------------
// What a scan looked at

/// What one scan of `ShopWatch::scan` looked at, kept in its test mode ([`scan`]).
#[derive(Clone, Debug, Default)]
pub struct DevScan {
    /// The frame's size.
    pub frame: (u32, u32),
    /// The light panels of the frame in the order the market reading looks at them.
    pub panels: Vec<DevPanel>,
    /// The picture of each panel's area (kept on disk only when a recording resumes: see
    /// [`Recorder::record`]).
    pub crops: Vec<Rgba>,
    /// The area read by OCR in this scan, if one was: its picture is the "_panel" of
    /// `Outcome::dev`.
    pub read: Option<Rect>,
    /// Every OCR call of the scan in order, with the lines exactly as they came.
    pub ocr: Vec<DevOcr>,
    /// Where the scan looked for the store's picked row (`Outcome::picked_at`), if it did.
    pub picked: Option<Rect>,
}

/// A light panel of a frame as the market reading looks at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DevPanel {
    /// The area read (where its picture goes in the frame).
    pub area: Rect,
    /// The panel itself.
    pub rect: Rect,
    /// The fingerprint of the area's pixels (`Rgba::fingerprint`: the market reading's "same
    /// pixels", without the low bits).
    pub fp: u64,
    /// Every bit of the area's pixels ([`exact`]).
    pub exact: u64,
}

/// One OCR call of a scan in the test mode: the picture's size and fingerprint and the lines
/// it gave (`None`: the OCR failed).
#[derive(Clone, Debug, PartialEq)]
pub struct DevOcr {
    pub w: u32,
    pub h: u32,
    pub fp: u64,
    pub lines: Option<Vec<TextLine>>,
}

/// Every bit of a picture (and its size) as one number, the same in every build (FNV-1a):
/// `Rgba::fingerprint` leaves out the low three bits of each colour.
pub fn exact(img: &Rgba) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in img.w.to_le_bytes().iter().chain(&img.h.to_le_bytes()).chain(&img.data) {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// The light panels of a frame as the market reading finds them (`with_flat_panels`, the windows
/// on a light ground too, `read_area`), with the fingerprint and the exact pixels of each area.
/// Up to 1.3.134 the records took `find_panels` alone: on the light paving of Prontera's market
/// street a store window the reading read was missing from its record, the replay ended its
/// session after two scans and lost the pieces whose item windows came after (Toto, 16.10.2026
/// 15:56:33).
pub fn panels(frame: &Rgba) -> Vec<DevPanel> {
    panels_with_crops(frame).0
}

/// [`panels`] and the picture of each one's area.
fn panels_with_crops(frame: &Rgba) -> (Vec<DevPanel>, Vec<Rgba>) {
    with_flat_panels(frame)
        .iter()
        .filter_map(|p| {
            let area = read_area(frame, p)?;
            let crop = frame.crop(area.x as i32, area.y as i32, area.w, area.h);
            Some((DevPanel { area, rect: p.rect, fp: crop.fingerprint(), exact: exact(&crop) }, crop))
        })
        .unzip()
}

/// `ShopWatch::scan` as the tracker runs it; in the test mode (`ShopWatch::dev`) also what the
/// scan looked at. The outcome is the market reading's own: the OCR calls go through unchanged.
pub fn scan(watch: &mut ShopWatch, frame: &Rgba, now: f64, db: &mut Prices, capture: bool, ocr: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>) -> (Outcome, Option<DevScan>) {
    if !watch.dev {
        return (watch.scan(frame, now, db, capture, ocr), None);
    }
    let mut calls = Vec::new();
    let out = watch.scan(frame, now, db, capture, &mut |img: &Rgba| {
        let lines = ocr(img);
        calls.push(DevOcr { w: img.w, h: img.h, fp: img.fingerprint(), lines: lines.clone() });
        lines
    });
    let (panels, crops) = panels_with_crops(frame);
    // The area read is where the picture read lies, every bit of it (the reading reads at most
    // one panel a scan). Two panels of the very same pixels: the first, the same picture.
    let read = out.dev.iter().find(|(n, _, _)| n.ends_with("_panel")).and_then(|(_, pic, _)| {
        let e = exact(pic);
        panels.iter().find(|p| (p.area.w, p.area.h) == (pic.w, pic.h) && p.exact == e).map(|p| p.area)
    });
    let picked = out.picked_at;
    (out, Some(DevScan { frame: (frame.w, frame.h), panels, crops, read, ocr: calls, picked }))
}

// ---------------------------------------------------------------------------------------
// The record

/// `<stem>_meta.json`: one scan of one client in the test mode.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    /// The client's window (its handle) and its place among the clients' windows.
    pub client: i64,
    pub slot: usize,
    /// The character, as the header last read it.
    pub char: Option<String>,
    /// The map the prices go with (one read since the last warp), if any.
    pub map: Option<String>,
    /// Where the character stood: the coordinates under the minimap (`minimap::position`), if
    /// readable; the replay gives them to the market reading as live did (`ShopWatch::position`).
    /// None in records made before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<(u16, u16)>,
    /// When the tracker started ("2026-10-14 21:38:02"): the ticks of one run go together.
    pub run: String,
    /// The tracker's version that made the record (empty in records made before 1.3.124).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// The scan's date and time of day.
    pub wall: String,
    /// The scan's time in seconds since the tracker started, as the market reading got it.
    pub tick: f64,
    /// The client's recording began with this scan while its market reading had been running
    /// (the test mode turned on while the tracker ran): it knew windows and rows from before,
    /// which the replay does not.
    pub resumed: bool,
    /// The frame's width and height.
    pub frame: [u32; 2],
    /// The light panels of the frame in the order looked at.
    pub panels: Vec<MetaPanel>,
    /// The area read by OCR in this scan ([x, y, w, h] in the frame), if one was.
    pub read: Option<[u32; 4]>,
    /// The pictures of this scan's read: "<stem>_panel.png", "<stem>_titel.png".
    pub files: Vec<String>,
    /// The whole frame ("<stem>_bild.png"), kept for the first scan of each store a client opens
    /// (another merchant than its last): the signs over the merchants and the game's mouse
    /// pointer, which tell the store's title (the sign clicked) that its window does not show.
    /// Empty in other scans and in records made before 1.3.59; the replay does not need it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub whole: String,
    /// Every OCR call of the scan in order.
    pub ocr: Vec<MetaOcr>,
    /// What the tracker made of the scan.
    pub live: Live,
}

/// A light panel of a recorded frame.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MetaPanel {
    /// The area read ([x, y, w, h] in the frame): where its picture goes.
    pub area: [u32; 4],
    /// The panel itself.
    pub rect: [u32; 4],
    /// The fingerprint of the area's pixels (`Rgba::fingerprint`, hex).
    pub fp: String,
    /// Every bit of the area's pixels ([`exact`], hex; empty in records made before).
    pub exact: String,
    /// This record's picture of the area, if it keeps one: "<stem>_panel.png" for the area read,
    /// "<stem>_fenster<n>.png" for the other windows of a resumed recording's first scan,
    /// "<stem>_laden.png" for the store looked at for its picked row (see [`Recorder::record`];
    /// empty in records made before: the area read's picture is the "_panel.png" of
    /// `Meta::files`).
    pub pic: String,
}

impl MetaPanel {
    pub fn of(p: &DevPanel) -> Self {
        MetaPanel { area: arr(p.area), rect: arr(p.rect), fp: hex(p.fp), exact: hex(p.exact), pic: String::new() }
    }

    /// The same place and fingerprint (the exact pixels aside).
    pub fn same_place(&self, o: &MetaPanel) -> bool {
        (self.area, self.rect, &self.fp) == (o.area, o.rect, &o.fp)
    }
}

/// One OCR call of a recorded scan: the picture's width and height and fingerprint (hex), and
/// the lines it gave as [x, y, w, h, text] in the picture's pixels (`None`: the OCR failed).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetaOcr {
    pub size: [u32; 2],
    pub fp: String,
    pub lines: Option<Vec<(f32, f32, f32, f32, String)>>,
}

impl MetaOcr {
    pub fn of(o: &DevOcr) -> Self {
        let lines = o.lines.as_ref().map(|ls| ls.iter().map(|l| (l.x, l.y, l.w, l.h, l.text.clone())).collect());
        MetaOcr { size: [o.w, o.h], fp: hex(o.fp), lines }
    }

    pub fn lines(&self) -> Option<Vec<TextLine>> {
        self.lines.as_ref().map(|ls| ls.iter().map(|(x, y, w, h, t)| TextLine { text: t.clone(), x: *x, y: *y, w: *w, h: *h }).collect())
    }
}

/// What the market reading made of a scan: the store, the rows it handed on, its notes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Live {
    pub kind: Option<String>,
    pub shop: Option<String>,
    pub merchant: Option<String>,
    /// Where the character stood when the store was read (`Outcome::pos`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pos: Option<(u16, u16)>,
    pub rows: Vec<LiveRow>,
    pub notes: Vec<String>,
    /// Offers of the Shop Search handed on, each with its store's title (`LiveRow::shop`). Not
    /// kept in records made before 1.3.124 (`Meta::version` empty).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub search: Vec<LiveRow>,
}

/// A row handed on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveRow {
    pub item: String,
    pub price: u64,
    pub amount: Option<u32>,
    pub cards: Vec<String>,
    pub affixes: Vec<String>,
    /// The store's title of an offer of the Shop Search.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shop: Option<String>,
}

impl LiveRow {
    pub fn of(r: &StoreRow) -> Self {
        LiveRow { item: r.item.clone(), price: r.price, amount: r.amount, cards: r.cards.clone(), affixes: r.affixes.clone(), shop: None }
    }

    pub fn of_offer(o: &SearchOffer) -> Self {
        LiveRow { shop: Some(o.shop.clone()), ..LiveRow::of(&o.row) }
    }
}

impl Live {
    /// `notes`: the outcome's notes (the tracker takes them out before, and the Shop Search's
    /// offers: it sets `search` itself).
    pub fn of(out: &Outcome, notes: &[String]) -> Self {
        Live {
            kind: out.kind.map(|k| k.word().to_string()),
            shop: out.shop.clone(),
            merchant: out.merchant.clone(),
            pos: out.pos,
            rows: out.rows.iter().map(LiveRow::of).collect(),
            notes: notes.to_vec(),
            search: out.search.iter().map(LiveRow::of_offer).collect(),
        }
    }
}

fn hex(fp: u64) -> String {
    format!("{fp:016x}")
}

/// A fingerprint as the records write it.
pub fn parse_fp(s: &str) -> Option<u64> {
    u64::from_str_radix(s, 16).ok()
}

fn arr(r: Rect) -> [u32; 4] {
    [r.x, r.y, r.w, r.h]
}

// ---------------------------------------------------------------------------------------
// Recording

/// Who and when for the record of a scan.
#[derive(Clone, Debug)]
pub struct ScanInfo {
    pub client: isize,
    /// The client's place among the clients' windows (one past the last when it has none).
    pub slot: usize,
    pub char: Option<String>,
    pub map: Option<String>,
    /// The coordinates under the minimap in the scan's frame.
    pub position: Option<(u16, u16)>,
    /// When the tracker started.
    pub run: String,
    pub wall: chrono::DateTime<chrono::Local>,
    pub tick: f64,
}

/// The files of one scan's record, written by [`ScanRecord::write`].
#[derive(Clone, Debug)]
pub struct ScanRecord {
    pub stem: String,
    pub meta: Meta,
    /// The pictures read and their parsed lines (file name without ".png", "<stem>_...").
    pub pictures: Vec<(String, Rgba, String)>,
    /// The pictures of windows not read, kept when a recording resumes and of the store looked at
    /// for its picked row (file name without ".png").
    pub windows: Vec<(String, Rgba)>,
    /// The whole frame, when the record keeps it (`Meta::whole`).
    pub whole: Option<Rgba>,
}

impl ScanRecord {
    /// Writes the pictures, their lines and `<stem>_meta.json` to `dir`, under the next free
    /// stem ("<stem>-2", ...) when a record of the stem is there already: nothing recorded is
    /// overwritten. Returns the stem written.
    pub fn write(&self, dir: &Path) -> Result<String, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut stem = self.stem.clone();
        let mut n = 1;
        while dir.join(format!("{stem}{META}")).exists() {
            n += 1;
            stem = format!("{}-{n}", self.stem);
        }
        let name = |f: &str| format!("{stem}{}", f.strip_prefix(self.stem.as_str()).unwrap_or(f));
        for (pic, img, lines) in &self.pictures {
            save_png_rgba(&dir.join(format!("{}.png", name(pic))), img)?;
            std::fs::write(dir.join(format!("{}.txt", name(pic))), lines).map_err(|e| e.to_string())?;
        }
        for (pic, img) in &self.windows {
            save_png_rgba(&dir.join(format!("{}.png", name(pic))), img)?;
        }
        let whole = match &self.whole {
            Some(img) => {
                let file = format!("{stem}_bild.png");
                save_png_rgba(&dir.join(&file), img)?;
                file
            }
            None => String::new(),
        };
        let panels = self.meta.panels.iter().map(|p| MetaPanel { pic: if p.pic.is_empty() { String::new() } else { name(&p.pic) }, ..p.clone() }).collect();
        let meta = Meta { files: self.meta.files.iter().map(|f| name(f)).collect(), panels, whole, ..self.meta.clone() };
        let json = serde_json::to_string(&meta).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(format!("{stem}{META}")), json).map_err(|e| e.to_string())?;
        Ok(stem)
    }
}

/// The panels of a scan's frame (places and fingerprints, as the market reading tells panels
/// apart) as one number: a record is kept when it changes.
pub fn signature(scan: &DevScan) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    scan.frame.hash(&mut h);
    for p in &scan.panels {
        (p.area, p.rect, p.fp).hash(&mut h);
    }
    h.finish()
}

/// The stem of a scan's files: time of day to the tenth and the client's place.
pub fn stem(info: &ScanInfo) -> String {
    format!("{}{}-w{}", info.wall.format("%m%d-%H%M%S"), info.wall.timestamp_subsec_millis() / 100, info.slot)
}

/// The records of the test mode, for all clients: what each client's last record showed, whose
/// recording began, the stems given.
#[derive(Debug, Default)]
pub struct Recorder {
    /// Per client: the [`signature`] of its last record.
    last: Vec<(isize, u64)>,
    /// Clients whose recording began, until their next record: whether it resumed (see
    /// [`Meta::resumed`]).
    begun: Vec<(isize, bool)>,
    /// The last stems given (records in flight are not on disk yet).
    stems: VecDeque<String>,
    /// Every bit ([`exact`]) of the pictures of panels kept so far: a store's picture looked at
    /// for its picked row is kept only when it is not among them.
    kept: BTreeSet<u64>,
}

/// How many stems the [`Recorder`] remembers: more than the records of one tenth of a second.
const STEMS: usize = 64;

impl Recorder {
    pub const fn new() -> Self {
        Recorder { last: Vec::new(), begun: Vec::new(), stems: VecDeque::new(), kept: BTreeSet::new() }
    }

    /// The recording of `client` begins with its next scan (the test mode turned on, or the
    /// client's first scan in it), which is kept whatever it shows. `resumed`: the client's market
    /// reading had been running before.
    pub fn begin(&mut self, client: isize, resumed: bool) {
        self.last.retain(|(c, _)| *c != client);
        self.begun.retain(|(c, _)| *c != client);
        self.begun.push((client, resumed));
    }

    /// The record of a scan (`scan` and `dev` from [`scan`] and its `Outcome`, `live` what it
    /// handed on), when it is worth keeping: it read a panel, handed rows on or noted something,
    /// began the client's recording, or the frame's panels are not those of the client's last
    /// record. (A scan whose OCR call failed changed nothing: the reading tries again.) The first
    /// record of a resumed recording keeps the pictures of all its windows: live may know them
    /// from before, unchanged, and read none of them again. A scan that looked for the store's
    /// picked row keeps the picture of the store's window (the panel holding `DevScan::picked`)
    /// when no record kept those very pixels yet: the replay finds the pick in it as live did.
    pub fn record(&mut self, info: ScanInfo, scan: DevScan, dev: Vec<(String, Rgba, String)>, live: Live) -> Option<ScanRecord> {
        let sig = signature(&scan);
        let at = self.last.iter().position(|(c, _)| *c == info.client);
        let changed = at.is_none_or(|i| self.last[i].1 != sig);
        if scan.read.is_none() && dev.is_empty() && live.rows.is_empty() && live.notes.is_empty() && !changed {
            return None;
        }
        match at {
            Some(i) => self.last[i].1 = sig,
            None => self.last.push((info.client, sig)),
        }
        let resumed = self.begun.iter().position(|(c, _)| *c == info.client).is_some_and(|i| self.begun.remove(i).1);
        let stem = self.free_stem(stem(&info));
        // "<stamp>_panel" of the market reading: "<stem>_panel".
        let pictures: Vec<(String, Rgba, String)> = dev
            .into_iter()
            .map(|(name, img, lines)| {
                let what = name.split_once('_').map_or(name.as_str(), |(_, w)| w).to_string();
                (format!("{stem}_{what}"), img, lines)
            })
            .collect();
        let mut panels: Vec<MetaPanel> = scan.panels.iter().map(MetaPanel::of).collect();
        if let Some(i) = scan.read.and_then(|r| scan.panels.iter().position(|p| p.area == r)).filter(|_| pictures.iter().any(|(n, _, _)| n.ends_with("_panel"))) {
            panels[i].pic = format!("{stem}_panel.png");
            self.kept.insert(scan.panels[i].exact);
        }
        let mut windows = Vec::new();
        // The store looked at for its picked row, not read in this scan.
        let holds = |a: &Rect, r: &Rect| (a.x..a.x + a.w).contains(&(r.x + r.w / 2)) && (a.y..a.y + a.h).contains(&(r.y + r.h / 2));
        if let Some(i) = scan.picked.and_then(|r| scan.panels.iter().position(|p| holds(&p.area, &r))) {
            if panels[i].pic.is_empty() && self.kept.insert(scan.panels[i].exact) {
                if let Some(crop) = scan.crops.get(i) {
                    let name = format!("{stem}_laden");
                    panels[i].pic = format!("{name}.png");
                    windows.push((name, crop.clone()));
                }
            }
        }
        if resumed {
            for (n, ((p, crop), d)) in panels.iter_mut().zip(scan.crops).zip(&scan.panels).enumerate() {
                if p.pic.is_empty() {
                    let name = format!("{stem}_fenster{}", n + 1);
                    p.pic = format!("{name}.png");
                    windows.push((name, crop));
                    self.kept.insert(d.exact);
                }
            }
        }
        let meta = Meta {
            client: info.client as i64,
            slot: info.slot,
            char: info.char,
            map: info.map,
            position: info.position,
            run: info.run,
            version: env!("CARGO_PKG_VERSION").to_string(),
            wall: info.wall.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
            tick: info.tick,
            resumed,
            frame: [scan.frame.0, scan.frame.1],
            panels,
            read: scan.read.map(arr),
            files: pictures.iter().map(|(n, _, _)| format!("{n}.png")).collect(),
            whole: String::new(),
            ocr: scan.ocr.iter().map(MetaOcr::of).collect(),
            live,
        };
        Some(ScanRecord { stem, meta, pictures, windows, whole: None })
    }

    /// `stem`, or "<stem>-2", "<stem>-3", ... when it was given lately.
    fn free_stem(&mut self, stem: String) -> String {
        let mut s = stem.clone();
        let mut n = 1;
        while self.stems.contains(&s) {
            n += 1;
            s = format!("{stem}-{n}");
        }
        self.stems.push_back(s.clone());
        if self.stems.len() > STEMS {
            self.stems.pop_front();
        }
        s
    }
}

// ---------------------------------------------------------------------------------------
// Records from every tracker

/// Where the market server keeps the records the trackers send: `markt-aufnahmen/<install>/<day>/`
/// next to its database, each folder a recording as `debug/markt-test/` holds one (walkreplay,
/// panelparse and the balance of `examples/marktbilanz.rs` take it as it is).
pub const UPLOAD_DIR: &str = "markt-aufnahmen";
/// Most files of one record sent (a resumed recording's first record keeps every window).
pub const SENT_FILES: usize = 16;
/// Largest picture and text of a record sent, and its meta as JSON.
pub const SENT_PNG: usize = 1536 * 1024;
pub const SENT_TEXT: usize = 64 * 1024;
pub const SENT_META: usize = 256 * 1024;
/// Records in one upload, and its size as JSON the tracker aims below (the server takes up to
/// `market_server::RECORDING_BODY`).
pub const SENT_RECORDS: usize = 40;
pub const SENT_BATCH: usize = 1536 * 1024;
/// Records waiting on the tracker at most (beyond, new ones stay home), and the pictures' bytes
/// an hour (beyond, records go without their pictures till the hour is over).
pub const OUTBOX_BYTES: usize = 32 << 20;
pub const OUTBOX_HOUR_BYTES: usize = 150 << 20;
/// Pictures remembered as sent (their client and lines), before the memory starts afresh.
const OUTBOX_SEEN: usize = 20_000;

/// Whether a record goes to the market server: a store or the Shop Search was being looked at
/// before or after the scan (`at_store`), the scan handed rows on or read a store, or it read a
/// window that shows a price in the client's price font: a store window the reading did not take
/// for one is just what has to be looked at. Item windows of the character's own things ("kein
/// Shop offen") and the other windows of a hunting client stay home.
pub fn of_market(rec: &ScanRecord, at_store: bool) -> bool {
    let live = &rec.meta.live;
    at_store
        || live.kind.is_some()
        || !live.rows.is_empty()
        || !live.search.is_empty()
        || rec.pictures.iter().any(|(n, img, _)| n.ends_with("_panel") && !price_cells(&panel_for_ocr(img, picked_band(img))).is_empty())
}

/// One file of a record sent: its name ("<stem>_panel.png") and its content, a picture as PNG in
/// base64, a text as it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SentFile {
    pub name: String,
    pub data: String,
}

/// A record as it goes to the market server (`POST /api/v1/market-recording`): its stem, its meta
/// and its files, without the whole frame (a test mode's own, kept at home).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sent {
    pub stem: String,
    pub meta: Meta,
    pub files: Vec<SentFile>,
}

/// An upload of records: the tracker's installation and version, the records.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingUpload {
    pub install: String,
    pub client: String,
    pub records: Vec<Sent>,
}

impl ScanRecord {
    /// The record as it goes to the server: the pictures read with their lines and the windows
    /// kept, as PNG. Without the whole frame.
    pub fn sent(&self) -> Sent {
        let png = |img: &Rgba| crate::imageops::png_bytes_rgba(img.w, img.h, &img.data).map(|b| crate::namereport::base64_encode(&b)).unwrap_or_default();
        let mut files = Vec::new();
        for (name, img, lines) in &self.pictures {
            files.push(SentFile { name: format!("{name}.png"), data: png(img) });
            files.push(SentFile { name: format!("{name}.txt"), data: lines.clone() });
        }
        for (name, img) in &self.windows {
            files.push(SentFile { name: format!("{name}.png"), data: png(img) });
        }
        Sent { stem: self.stem.clone(), meta: Meta { whole: String::new(), ..self.meta.clone() }, files }
    }

    /// Leaves every picture out of the record (the meta alone).
    pub fn drop_pictures(&mut self) {
        let names: Vec<String> = self.pictures.iter().map(|p| p.0.clone()).chain(self.windows.iter().map(|w| w.0.clone())).collect();
        for n in names {
            self.drop_picture(&n);
        }
        self.whole = None;
    }

    /// Leaves the picture `name` ("<stem>_panel") out of the record, and the meta's mention of it.
    pub fn drop_picture(&mut self, name: &str) {
        self.pictures.retain(|(n, _, _)| n != name);
        self.windows.retain(|(n, _)| n != name);
        let png = format!("{name}.png");
        self.meta.files.retain(|f| *f != png);
        for p in &mut self.meta.panels {
            if p.pic == png {
                p.pic.clear();
            }
        }
    }
}

/// The records of the market on their way to the server, on the tracker ([`of_market`]): a
/// picture goes once per client (the same lines read again, as when the cursor moved over the
/// window, leave it home), at most [`OUTBOX_HOUR_BYTES`] of pictures an hour (beyond, records go
/// without them), at most [`OUTBOX_BYTES`] waiting (beyond, new records stay home).
#[derive(Debug, Default)]
pub struct Outbox {
    waiting: VecDeque<(Sent, usize)>,
    bytes: usize,
    seen: std::collections::HashSet<u64>,
    /// When the hour began and the pictures' bytes taken in it.
    hour: Option<(std::time::Instant, usize)>,
    /// Records left home for want of room, and records that went without their pictures.
    pub dropped: usize,
    pub bare: usize,
}

impl Outbox {
    pub fn add(&mut self, mut rec: ScanRecord, now: std::time::Instant) {
        use std::hash::{Hash, Hasher};
        let again: Vec<String> = rec
            .pictures
            .iter()
            .filter(|(name, img, lines)| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (rec.meta.client, name.rsplit('_').next(), img.w, img.h, lines).hash(&mut h);
                !self.seen.insert(h.finish())
            })
            .map(|(name, _, _)| name.clone())
            .collect();
        if self.seen.len() > OUTBOX_SEEN {
            self.seen.clear();
        }
        for name in again {
            rec.drop_picture(&name);
        }
        let mut sent = rec.sent();
        let pictures: usize = sent.files.iter().map(|f| f.data.len()).sum();
        let hour = self.hour.get_or_insert((now, 0));
        if now.duration_since(hour.0).as_secs() >= 3600 {
            *hour = (now, 0);
        }
        if hour.1 + pictures > OUTBOX_HOUR_BYTES || pictures + SENT_META > SENT_BATCH {
            sent.bare();
            self.bare += 1;
        } else {
            hour.1 += pictures;
        }
        let size = serde_json::to_vec(&sent).map_or(0, |v| v.len());
        if self.bytes + size > OUTBOX_BYTES {
            self.dropped += 1;
            return;
        }
        self.bytes += size;
        self.waiting.push_back((sent, size));
    }

    /// The oldest records that go together: at most [`SENT_RECORDS`] and [`SENT_BATCH`] bytes.
    pub fn batch(&self) -> Vec<Sent> {
        let mut size = 0;
        let mut out = Vec::new();
        for (s, n) in &self.waiting {
            if !out.is_empty() && (size + n > SENT_BATCH || out.len() >= SENT_RECORDS) {
                break;
            }
            size += n;
            out.push(s.clone());
        }
        out
    }

    /// The oldest `n` records went (or were refused).
    pub fn done(&mut self, n: usize) {
        for (_, size) in self.waiting.drain(..n.min(self.waiting.len())) {
            self.bytes -= size;
        }
    }

    pub fn clear(&mut self) {
        self.waiting.clear();
        self.bytes = 0;
    }

    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

/// A stem as the [`Recorder`] gives them ("1017-1432051-w0", "-2" when taken): letters, digits
/// and '-', not first.
fn plain_stem(s: &str) -> bool {
    (1..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !s.starts_with('-')
}

impl Sent {
    /// The record without its pictures (the meta alone: what was looked at and made of it).
    pub fn bare(&mut self) {
        self.files.clear();
        self.meta.files.clear();
        for p in &mut self.meta.panels {
            p.pic.clear();
        }
    }

    /// Whether the server keeps it: a proper stem, at most [`SENT_FILES`] files each named
    /// "<stem>_<what>.png" or ".txt" (what: small letters and digits), pictures that are PNG and
    /// texts within their sizes, the meta's files and pictures among them, no whole frame. The
    /// files' names and bytes.
    pub fn check(&self) -> Result<Vec<(String, Vec<u8>)>, &'static str> {
        if !plain_stem(&self.stem) {
            return Err("bad stem");
        }
        if self.files.len() > SENT_FILES {
            return Err("too many files");
        }
        if !self.meta.whole.is_empty() {
            return Err("no whole frames");
        }
        if serde_json::to_vec(&self.meta).map_or(true, |m| m.len() > SENT_META) {
            return Err("meta too large");
        }
        let mut out: Vec<(String, Vec<u8>)> = Vec::new();
        for f in &self.files {
            let what = f.name.strip_prefix(self.stem.as_str()).and_then(|r| r.strip_prefix('_'));
            let (what, ext) = what.and_then(|w| w.rsplit_once('.')).ok_or("bad file name")?;
            if what.is_empty() || what.len() > 20 || !what.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) || out.iter().any(|(n, _)| *n == f.name) {
                return Err("bad file name");
            }
            let bytes = match ext {
                "png" => {
                    if f.data.len() > SENT_PNG * 4 / 3 + 4 {
                        return Err("picture too large");
                    }
                    let b = crate::namereport::base64_decode(&f.data).ok_or("bad picture")?;
                    if b.len() > SENT_PNG || !b.starts_with(b"\x89PNG\r\n\x1a\n") {
                        return Err("bad picture");
                    }
                    b
                }
                "txt" if f.data.len() <= SENT_TEXT => f.data.clone().into_bytes(),
                "txt" => return Err("text too large"),
                _ => return Err("bad file name"),
            };
            out.push((f.name.clone(), bytes));
        }
        let named = |n: &str| n.is_empty() || out.iter().any(|(f, _)| f == n);
        if !self.meta.files.iter().all(|f| named(f)) || !self.meta.panels.iter().all(|p| named(&p.pic)) {
            return Err("meta names missing files");
        }
        Ok(out)
    }

    /// Writes a checked record (`files` from [`Sent::check`]) to `dir` as [`ScanRecord::write`]
    /// does, under the next free stem. The stem written and the bytes.
    pub fn store(&self, dir: &Path, files: &[(String, Vec<u8>)]) -> std::io::Result<(String, u64)> {
        std::fs::create_dir_all(dir)?;
        let mut stem = self.stem.clone();
        let mut n = 1;
        while dir.join(format!("{stem}{META}")).exists() {
            n += 1;
            stem = format!("{}-{n}", self.stem);
        }
        let name = |f: &str| if f.is_empty() { String::new() } else { format!("{stem}{}", f.strip_prefix(self.stem.as_str()).unwrap_or(f)) };
        let mut bytes = 0;
        for (f, b) in files {
            std::fs::write(dir.join(name(f)), b)?;
            bytes += b.len() as u64;
        }
        let panels = self.meta.panels.iter().map(|p| MetaPanel { pic: name(&p.pic), ..p.clone() }).collect();
        let meta = Meta { files: self.meta.files.iter().map(|f| name(f)).collect(), panels, ..self.meta.clone() };
        let json = serde_json::to_vec(&meta).map_err(std::io::Error::other)?;
        bytes += json.len() as u64;
        std::fs::write(dir.join(format!("{stem}{META}")), json)?;
        Ok((stem, bytes))
    }
}

/// The bytes of the files under `dir`.
pub fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map_or(0, |rd| {
        rd.flatten()
            .map(|e| match e.file_type() {
                Ok(t) if t.is_dir() => dir_bytes(&e.path()),
                _ => e.metadata().map_or(0, |m| m.len()),
            })
            .sum()
    })
}

/// Keeps the records the server got (`<root>/<install>/<day>/`) within `cap` bytes and
/// `keep_days` days before `today`: the day folders go oldest first, of all installations. The
/// bytes left.
pub fn prune(root: &Path, cap: u64, keep_days: i64, today: chrono::NaiveDate) -> u64 {
    let mut days: Vec<(String, PathBuf, u64)> = Vec::new();
    for install in std::fs::read_dir(root).into_iter().flatten().flatten() {
        for day in std::fs::read_dir(install.path()).into_iter().flatten().flatten() {
            let name = day.file_name().to_string_lossy().into_owned();
            if day.file_type().is_ok_and(|t| t.is_dir()) {
                let bytes = dir_bytes(&day.path());
                days.push((name, day.path(), bytes));
            }
        }
    }
    days.sort();
    let mut total: u64 = days.iter().map(|d| d.2).sum();
    let oldest = today - chrono::Duration::days(keep_days);
    for (name, path, bytes) in &days {
        let old = chrono::NaiveDate::parse_from_str(name, "%Y-%m-%d").is_ok_and(|d| d < oldest);
        if (total > cap || old) && std::fs::remove_dir_all(path).is_ok() {
            total -= bytes;
        }
    }
    total
}

// ---------------------------------------------------------------------------------------
// Replay

/// A record read back.
#[derive(Clone, Debug)]
pub struct RecScan {
    pub stem: String,
    pub meta: Meta,
}

/// The records in `dir`, in the order they were made: per run by tick, the clients in turn.
pub fn load(dir: &Path) -> Result<Vec<RecScan>, String> {
    load_where(dir, &|_| true)
}

/// [`load`] of the records whose stem `keep` takes ("1016-1552598-w0": day and time first, so a
/// stretch of a long recording is read without opening the rest).
pub fn load_where(dir: &Path, keep: &dyn Fn(&str) -> bool) -> Result<Vec<RecScan>, String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(META).filter(|s| keep(s)) else { continue };
        let Some(meta) = std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Meta>(&t).ok()) else { continue };
        out.push(RecScan { stem: stem.to_string(), meta });
    }
    out.sort_by(|a, b| a.meta.run.cmp(&b.meta.run).then(a.meta.tick.total_cmp(&b.meta.tick)).then(a.meta.slot.cmp(&b.meta.slot)).then(a.stem.cmp(&b.stem)));
    Ok(out)
}

/// The colour of a rebuilt frame where no panel's picture is: neither light nor ink to
/// `find_panels`, so a cell at the edge of a picture is no panel's, as the game world there was
/// none's, and every panel pasted is found where it was, with the same area and pixels.
pub const BLANK: [u8; 4] = [128, 128, 128, 255];

/// The frame of a recorded scan: [`BLANK`] with the pictures of its panels where they were
/// (`pics`: the picture of each of `meta.panels`, if there is one of its size). Also returns
/// how many panels had no picture.
pub fn rebuild(meta: &Meta, pics: &[Option<&Rgba>]) -> (Rgba, usize) {
    let [w, h] = meta.frame;
    let mut f = Rgba::new(w, h);
    for px in f.data.chunks_exact_mut(4) {
        px.copy_from_slice(&BLANK);
    }
    let mut missing = 0;
    for (i, p) in meta.panels.iter().enumerate() {
        let [x0, y0, pw, ph] = p.area;
        let Some(img) = pics.get(i).copied().flatten().filter(|c| (c.w, c.h) == (pw, ph)) else {
            missing += 1;
            continue;
        };
        let cols = pw.min(w.saturating_sub(x0)) as usize;
        for y in 0..ph.min(h.saturating_sub(y0)) {
            let (i, j) = ((((y0 + y) * w + x0) * 4) as usize, ((y * pw) * 4) as usize);
            f.data[i..i + 4 * cols].copy_from_slice(&img.data[j..j + 4 * cols]);
        }
    }
    (f, missing)
}

/// How the OCR calls of a replayed scan were answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Served {
    /// With the lines the same picture gave in this scan live.
    pub recorded: usize,
    /// With the lines the same picture gave in another scan.
    pub elsewhere: usize,
    /// By the fallback: no lines were recorded for the picture.
    pub fallback: usize,
}

/// One scan replayed.
pub struct Step<'a> {
    pub scan: &'a RecScan,
    /// The rebuilt frame.
    pub frame: Rgba,
    /// What the market reading made of it.
    pub out: Outcome,
    /// Panels of the scan whose picture is not in the recording (they were not read with these
    /// pixels: not due, or another panel was read in that scan).
    pub missing: usize,
    /// Panels pasted from a picture of the same fingerprint whose low bits were others live
    /// (their exact pixels were not read, so not kept).
    pub approx: usize,
    /// The rebuilt frame shows the recorded panels: the same places and fingerprints.
    pub rebuilt: bool,
    pub served: Served,
    /// The scan comes before the replay of a resumed recording caught up with live (see
    /// [`Meta::resumed`]): live knew windows and rows from before the recording, so a difference
    /// may come from there.
    pub warmup: bool,
}

impl Step<'_> {
    /// The replay's outcome as the record keeps the live one.
    pub fn replayed(&self) -> Live {
        Live::of(&self.out, &self.out.notes)
    }

    /// The replay made of the scan what the tracker made of it live: it read a panel when live
    /// did, and handed on and noted the same. A record made before 1.3.124 kept no offers of the
    /// Shop Search: they are not compared there.
    pub fn same_as_live(&self) -> bool {
        let mut replayed = self.replayed();
        if self.scan.meta.version.is_empty() {
            replayed.search.clear();
        }
        self.out.read == self.scan.meta.read.is_some() && replayed == self.scan.meta.live
    }
}

/// Replays `scans` (from [`load`] of `dir`) in order through one `ShopWatch` per run and client,
/// each on its rebuilt frame at its tick. A panel gets the picture of its exact pixels when the
/// recording has one, else one of the same fingerprint (`Step::approx`). An OCR call gets the
/// lines the same picture (size and fingerprint) gave in that scan, else in any scan of the
/// recording, else from `fallback` (Windows OCR, or nothing). `each` gets every scan's outcome.
pub fn replay(dir: &Path, scans: &[RecScan], db: &mut Prices, fallback: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>, each: &mut dyn FnMut(Step)) {
    replay_with(dir, scans, db, fallback, &mut ShopWatch::default, each)
}

/// [`replay`] with `watch` making the `ShopWatch` of each run and client (an empty one in the
/// replay; the tests give one that takes the client's descriptions as read, as their live watch
/// does).
pub fn replay_with(dir: &Path, scans: &[RecScan], db: &mut Prices, fallback: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>, watch: &mut dyn FnMut() -> ShopWatch, each: &mut dyn FnMut(Step)) {
    // The pictures: every panel's a record keeps (the area read, the windows of a resumed
    // recording's first scan), by its exact pixels and by its fingerprint with the scan's place
    // in the walk.
    let mut by_exact: HashMap<u64, PathBuf> = HashMap::new();
    let mut by_fp: HashMap<u64, Vec<(usize, PathBuf)>> = HashMap::new();
    for (i, s) in scans.iter().enumerate() {
        for p in &s.meta.panels {
            let file = if !p.pic.is_empty() {
                Some(p.pic.as_str())
            } else if s.meta.read == Some(p.area) {
                // A record made before `MetaPanel::pic`.
                s.meta.files.iter().find(|f| f.ends_with("_panel.png")).map(|f| f.as_str())
            } else {
                None
            };
            let Some(f) = file else { continue };
            if let Some(e) = parse_fp(&p.exact) {
                by_exact.entry(e).or_insert_with(|| dir.join(f));
            }
            if let Some(fp) = parse_fp(&p.fp) {
                by_fp.entry(fp).or_default().push((i, dir.join(f)));
            }
        }
    }
    // Every OCR call's lines by picture.
    let mut anywhere: HashMap<(u32, u32, u64), Option<Vec<TextLine>>> = HashMap::new();
    for s in scans {
        for o in &s.meta.ocr {
            if let Some(fp) = parse_fp(&o.fp) {
                anywhere.entry((o.size[0], o.size[1], fp)).or_insert_with(|| o.lines());
            }
        }
    }
    let mut watches: HashMap<(String, i64), ShopWatch> = HashMap::new();
    // Run and client of a resumed recording, until the replay caught up with live.
    let mut warm: HashMap<(String, i64), bool> = HashMap::new();
    // The pictures of the last scan's panels (fingerprint, exact pixels, picture): most stay from
    // one scan to the next.
    let mut kept: Vec<(u64, u64, Rgba)> = Vec::new();
    for (i, s) in scans.iter().enumerate() {
        let mut approx = 0;
        let pics: Vec<Option<Rgba>> = s
            .meta
            .panels
            .iter()
            .map(|p| {
                let fp = parse_fp(&p.fp)?;
                let want = parse_fp(&p.exact);
                if let Some(e) = want {
                    let img = kept.iter().find(|k| k.1 == e).map(|k| k.2.clone()).or_else(|| by_exact.get(&e).and_then(|f| load_png_rgba(f).ok()).filter(|img| exact(img) == e));
                    if img.is_some() {
                        return img;
                    }
                }
                // The same fingerprint: the picture of the last scan, else the one read last
                // before this scan, else the first after.
                let img = kept.iter().find(|k| k.0 == fp).map(|k| k.2.clone()).or_else(|| {
                    let files = by_fp.get(&fp)?;
                    let before = files.iter().rev().filter(|(j, _)| *j <= i);
                    let after = files.iter().filter(|(j, _)| *j > i);
                    before.chain(after).filter_map(|(_, f)| load_png_rgba(f).ok()).find(|img| img.fingerprint() == fp)
                })?;
                if want.is_some_and(|e| exact(&img) != e) {
                    approx += 1;
                }
                Some(img)
            })
            .collect();
        let (frame, missing) = rebuild(&s.meta, &pics.iter().map(|p| p.as_ref()).collect::<Vec<_>>());
        let found: Vec<MetaPanel> = panels(&frame).iter().map(MetaPanel::of).collect();
        let rebuilt = found.len() == s.meta.panels.len() && found.iter().zip(&s.meta.panels).all(|(a, b)| a.same_place(b));
        kept = s
            .meta
            .panels
            .iter()
            .zip(pics)
            .filter_map(|(p, img)| {
                let img = img?;
                Some((parse_fp(&p.fp)?, exact(&img), img))
            })
            .collect();
        let mut here: HashMap<(u32, u32, u64), VecDeque<Option<Vec<TextLine>>>> = HashMap::new();
        for o in &s.meta.ocr {
            if let Some(fp) = parse_fp(&o.fp) {
                here.entry((o.size[0], o.size[1], fp)).or_default().push_back(o.lines());
            }
        }
        let key = (s.meta.run.clone(), s.meta.client);
        if s.meta.resumed {
            warm.insert(key.clone(), true);
        }
        let warmup = warm.get(&key).copied().unwrap_or(false);
        let mut served = Served::default();
        let watch = watches.entry(key.clone()).or_insert_with(&mut *watch);
        let out = {
            let mut ocr = |img: &Rgba| {
                let key = (img.w, img.h, img.fingerprint());
                if let Some(lines) = here.get_mut(&key).and_then(|q| q.pop_front()) {
                    served.recorded += 1;
                    return lines;
                }
                if let Some(lines) = anywhere.get(&key) {
                    served.elsewhere += 1;
                    return lines.clone();
                }
                served.fallback += 1;
                fallback(img)
            };
            watch.position = s.meta.position;
            watch.scan(&frame, s.meta.tick, db, false, &mut ocr)
        };
        let step = Step { scan: s, frame, out, missing, approx, rebuilt, served, warmup };
        // Caught up: a store read as live read it (its rows handed on as live handed them on).
        if warmup && step.out.read && step.out.kind.is_some() && step.same_as_live() {
            warm.insert(key, false);
        }
        each(step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(t: &str, x: f32, y: f32) -> TextLine {
        TextLine { text: t.into(), x, y, w: 7.0 * t.chars().count() as f32, h: 12.0 }
    }

    fn rows(rows: &[&[(&str, f32)]]) -> Vec<TextLine> {
        rows.iter().enumerate().flat_map(|(r, ls)| ls.iter().map(move |(t, x)| line(t, *x, 40.0 + 20.0 * r as f32))).collect()
    }

    /// Game world: no light panel anywhere.
    fn world() -> Rgba {
        let mut f = Rgba::new(800, 600);
        for (i, px) in f.data.chunks_mut(4).enumerate() {
            let v = 40 + (i * 7 % 23) as u8;
            px.copy_from_slice(&[v, v + 5, v / 2, 255]);
        }
        f
    }

    /// A window of the client's look (title bar, white body, rows of black strokes) at
    /// (x0, y0), `w` x `h`, over `f`.
    fn window(f: &mut Rgba, x0: u32, y0: u32, w: u32, h: u32) {
        let grad: [[u8; 3]; 14] = [
            [173, 189, 222], [206, 214, 239], [181, 198, 231], [181, 198, 239], [156, 173, 222], [165, 189, 231], [156, 181, 231], [189, 206, 247], [173, 198, 247],
            [206, 222, 255], [189, 222, 247], [222, 247, 255], [198, 222, 247], [214, 239, 255],
        ];
        let fw = f.w;
        let mut set = |x: u32, y: u32, c: [u8; 3]| {
            let i = ((y * fw + x) * 4) as usize;
            f.data[i..i + 3].copy_from_slice(&c);
        };
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let dy = y - y0;
                set(x, y, if dy < 14 { grad[dy as usize] } else if dy == 14 { [0, 0, 0] } else { [255, 255, 255] });
            }
        }
        for r in 0..(h - 40) / 22 {
            let y = y0 + 30 + r * 22;
            for x in (x0 + 20..x0 + w - 30).filter(|x| x % 7 < 3) {
                for yy in y..y + 9 {
                    set(x, yy, [0, 0, 0]);
                }
            }
        }
    }

    fn frame(windows: &[(u32, u32, u32, u32)]) -> Rgba {
        let mut f = world();
        for &(x, y, w, h) in windows {
            window(&mut f, x, y, w, h);
        }
        f
    }

    /// `f` with one white pixel of the window at (x0, y0) a little less white: other low bits,
    /// the same fingerprint.
    fn low_bits(mut f: Rgba, x0: u32, y0: u32) -> Rgba {
        let i = (((y0 + 20) * f.w + x0 + 5) * 4) as usize;
        assert_eq!(&f.data[i..i + 3], &[255, 255, 255]);
        f.data[i..i + 3].copy_from_slice(&[250, 249, 251]);
        f
    }

    const ARMOR: &str = "+7 Nordfeld Soldier's Armor";
    const ESSENCE: &str = "Merchant's Essence Lv.1";
    /// The random option the armor's item window shows.
    const OPTION: &str = "MSP +48";

    /// The windows of the walk in the world (x, y, width, height), apart from each other (one
    /// panel each): Bandito's store, the item window of its armor, the enchantment's window
    /// opened from the armor's slot; and another merchant's store elsewhere, narrower.
    const STORE: (u32, u32, u32, u32) = (200, 100, 320, 180);
    const ITEM: (u32, u32, u32, u32) = (40, 330, 320, 230);
    const ENCHANT: (u32, u32, u32, u32) = (560, 100, 230, 320);
    const OTHER: (u32, u32, u32, u32) = (40, 40, 300, 180);

    fn strings(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    /// The OCR of the walk: what each window shows, by the size of the picture read (the pictures
    /// the market reading makes of a window keep its size). The title bar alone is low; a store's
    /// window is under 200 px high (Bandito's as wide as [`STORE`], Wanderer's narrower); the
    /// item window of the armor under 300 px; the enchantment's window higher.
    fn fake_ocr(img: &Rgba) -> Option<Vec<TextLine>> {
        let wanderer = img.w < 310;
        // The title bar alone (`title_for_ocr`): low.
        if img.h < 60 {
            let title = format!("Merchant Shop - {}", if wanderer { "Wanderer" } else { "Bandito" });
            return Some(vec![TextLine { text: title, x: 15.0, y: 2.0, w: 160.0, h: 13.0 }]);
        }
        let store = if wanderer {
            rows(&[&[("Merchant Shop - Wanderer", 20.0)], &[("Mithril Ore", 20.0), ("698,999 z", 200.0)], &[("Buying Items", 250.0)]])
        } else {
            rows(&[&[("Merchant Shop - Bandito", 20.0)], &[(ARMOR, 20.0), ("1,150,000 z", 200.0)], &[("Elunium", 20.0), ("80,000 z", 200.0)], &[("Buying Items", 250.0)]])
        };
        let piece = vec![
            TextLine { text: ARMOR.into(), x: 168.0, y: 46.0, w: 190.0, h: 11.0 },
            TextLine { text: "Armor for Soldiers made by a".into(), x: 172.0, y: 69.0, w: 190.0, h: 13.0 },
            TextLine { text: "Type : Armor".into(), x: 172.0, y: 143.0, w: 84.0, h: 12.0 },
            TextLine { text: "Weight :".into(), x: 172.0, y: 179.0, w: 56.0, h: 13.0 },
            TextLine { text: OPTION.into(), x: 90.0, y: 368.0, w: 49.0, h: 10.0 },
        ];
        let essence = vec![
            TextLine { text: "Merchant's Essence Lv. 1".into(), x: 100.0, y: 22.0, w: 168.0, h: 11.0 },
            TextLine { text: "For every 1 level of Discount,".into(), x: 104.0, y: 45.0, w: 210.0, h: 13.0 },
            TextLine { text: "ATK +2.".into(), x: 104.0, y: 64.0, w: 49.0, h: 10.0 },
        ];
        Some(match img.h {
            h if h < 200 => store,
            h if h < 300 => piece,
            _ => essence,
        })
    }

    fn info(slot: usize, tick: f64) -> ScanInfo {
        let wall = chrono::DateTime::from_timestamp(1_790_000_000, 0).unwrap().with_timezone(&chrono::Local) + chrono::Duration::milliseconds((tick * 1000.0) as i64);
        ScanInfo { client: 100 + slot as isize, slot, char: Some("Tester".into()), map: Some("prontera".into()), position: None, run: "2026-10-14 21:00:00".into(), wall, tick }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("grindwatch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// A watcher for which the client's descriptions count as read (no client in the tests), its
    /// pieces going out with the drawn item windows alone (they have no slots).
    fn ready_watch() -> ShopWatch {
        let mut w = ShopWatch::default();
        w.loading = Some(|| false);
        w.slots_off = true;
        w
    }

    fn dev_watch() -> ShopWatch {
        let mut w = ready_watch();
        w.dev = true;
        w
    }

    /// One scan as the tracker makes it in the test mode: the outcome, and its record if kept
    /// (written to `dir`).
    fn live_scan(w: &mut ShopWatch, rec: &mut Recorder, dir: &Path, slot: usize, tick: f64, f: &Rgba, db: &mut Prices) -> Live {
        let (mut out, dev_scan) = scan(w, f, tick, db, false, &mut fake_ocr);
        let notes = std::mem::take(&mut out.notes);
        let dev = std::mem::take(&mut out.dev);
        let live = Live::of(&out, &notes);
        if let Some(r) = dev_scan.and_then(|s| rec.record(ScanInfo { position: w.position, ..info(slot, tick) }, s, dev, live.clone())) {
            r.write(dir).unwrap();
        }
        live
    }

    struct Seen {
        tick: f64,
        same: bool,
        replayed: Live,
        served: Served,
        missing: usize,
        approx: usize,
        rebuilt: bool,
        warmup: bool,
        frame: Rgba,
    }

    /// The replay of `dir`, its watches taking the client's descriptions as read, as the live
    /// watch of the tests does.
    fn replay_all(dir: &Path, db: &mut Prices, fallback: &mut dyn FnMut(&Rgba) -> Option<Vec<TextLine>>) -> Vec<Seen> {
        let scans = load(dir).unwrap();
        let mut seen = Vec::new();
        replay_with(dir, &scans, db, fallback, &mut ready_watch, &mut |st| {
            seen.push(Seen {
                tick: st.scan.meta.tick,
                same: st.same_as_live(),
                replayed: st.replayed(),
                served: st.served,
                missing: st.missing,
                approx: st.approx,
                rebuilt: st.rebuilt,
                warmup: st.warmup,
                frame: st.frame,
            })
        });
        seen
    }

    #[test]
    fn a_walk_replays_as_it_went_live() {
        let dir = temp_dir("walkrec");
        let mut db = Prices::embedded();
        // The store opens (its Elunium goes out, its armor is held for its item window), the
        // armor's item window beside it, the enchantment's window from the armor's slot, the same
        // frame again, the armor's windows closed (the armor goes out), all closed, still closed;
        // a second client with the store alone in between.
        let walk: Vec<(usize, f64, Rgba)> = vec![
            (0, 10.0, frame(&[STORE])),
            (1, 10.5, frame(&[(40, 40, 320, 180)])),
            (0, 11.5, frame(&[STORE, ITEM])),
            (0, 15.0, frame(&[STORE, ITEM, ENCHANT])),
            (0, 16.5, frame(&[STORE, ITEM, ENCHANT])),
            (0, 20.0, frame(&[STORE])),
            (0, 21.5, world()),
            (0, 23.0, world()),
        ];
        let mut watches: HashMap<usize, ShopWatch> = HashMap::new();
        let mut rec = Recorder::new();
        let mut lives = Vec::new();
        for (slot, tick, f) in &walk {
            let w = watches.entry(*slot).or_insert_with(|| {
                rec.begin(100 + *slot as isize, false);
                let mut w = dev_watch();
                // The first client's character stands at 152, 87; the second one's coordinates
                // are not readable.
                w.position = (*slot == 0).then_some((152, 87));
                w
            });
            lives.push(live_scan(w, &mut rec, &dir, *slot, *tick, f, &mut db));
        }
        // The store's rows go out with where the character stood when it was read.
        assert_eq!((lives[0].pos, lives[5].pos, lives[1].pos), (Some((152, 87)), Some((152, 87)), None), "{lives:?}");
        // The live walk itself: the armor went out once, in the scan its item window was closed,
        // with its option and the enchantment; the item window and the enchantment's window
        // handed nothing on themselves.
        let armor: Vec<(f64, Vec<String>)> = walk.iter().zip(&lives).flat_map(|((_, t, _), l)| l.rows.iter().filter(|r| r.item == ARMOR).map(move |r| (*t, r.affixes.clone()))).collect();
        assert_eq!(armor, [(20.0, strings(&[OPTION, ESSENCE]))], "{lives:?}");
        assert!(lives[2].rows.is_empty() && lives[3].rows.is_empty(), "{lives:?}");
        assert!(lives[3].notes.iter().any(|n| n.starts_with("Enchant-Fenster: Merchant's Essence Lv.1, an +7 Nordfeld")), "{:?}", lives[3].notes);

        // Unchanged frames keep no record (16.5), nor a second scan without windows that decides
        // nothing (23.0); the windows closed do (20.0 hands the armor on, 21.5 shows no panel).
        let scans = load(&dir).unwrap();
        let ticks: Vec<f64> = scans.iter().map(|s| s.meta.tick).collect();
        assert_eq!(ticks, [10.0, 10.5, 11.5, 15.0, 20.0, 21.5]);
        assert!(scans[5].meta.panels.is_empty() && scans[5].meta.read.is_none());
        assert_eq!((scans[0].meta.position, scans[1].meta.position), (Some((152, 87)), None));
        // One window read per scan, each where it stands: the store, the item window, the
        // enchantment's window; at 20.0 none (the store as it was read).
        assert_eq!(scans[0].meta.read, Some(scans[0].meta.panels[0].area));
        for s in [&scans[2], &scans[3]] {
            assert!(s.meta.panels.iter().any(|p| Some(p.area) == s.meta.read), "{}", s.stem);
        }
        let mut reads: Vec<Option<[u32; 4]>> = [0, 2, 3].iter().map(|&i| scans[i].meta.read).collect();
        reads.dedup();
        assert_eq!((reads.len(), scans[4].meta.read, scans[4].meta.panels.len()), (3, None, 1));
        assert!(scans.iter().all(|s| !s.meta.resumed));
        // The store's read keeps its picture and its title bar's, the item window's its picture.
        assert_eq!(scans[0].meta.files, [format!("{}_panel.png", scans[0].stem), format!("{}_titel.png", scans[0].stem)]);
        assert_eq!(scans[2].meta.files, [format!("{}_panel.png", scans[2].stem)]);
        assert!(scans[0].stem.ends_with("-w0") && scans[1].stem.ends_with("-w1"), "{}", scans[0].stem);
        assert!(dir.join(format!("{}_panel.txt", scans[0].stem)).exists());

        // Every panel of every scan was read in some scan with the very pixels: each rebuilt
        // frame shows the panels where they were, with every bit of their pixels.
        let pics: HashMap<String, Rgba> = scans
            .iter()
            .flat_map(|s| s.meta.files.iter())
            .filter(|f| f.ends_with("_panel.png"))
            .map(|f| load_png_rgba(&dir.join(f)).unwrap())
            .map(|i| (hex(exact(&i)), i))
            .collect();
        for s in &scans {
            let (f, missing) = rebuild(&s.meta, &s.meta.panels.iter().map(|p| pics.get(&p.exact)).collect::<Vec<_>>());
            assert_eq!(missing, 0, "{}", s.stem);
            let found: Vec<MetaPanel> = panels(&f).iter().map(MetaPanel::of).collect();
            let bits = |ps: &[MetaPanel]| ps.iter().map(|p| (p.area, p.rect, p.fp.clone(), p.exact.clone())).collect::<Vec<_>>();
            assert_eq!(bits(&found), bits(&s.meta.panels), "{}", s.stem);
        }

        // The replay makes of every scan what the tracker made of it, from the recorded lines
        // and pictures alone: the OCR calls of the store and its title bar (both clients), of
        // the item window and of the enchantment's window, none after.
        let mut fallbacks = 0;
        let seen = replay_all(&dir, &mut db, &mut |_| {
            fallbacks += 1;
            None
        });
        assert_eq!(fallbacks, 0);
        for s in &seen {
            assert!(s.same, "{}: {:?}", s.tick, s.replayed);
            assert_eq!((s.served.elsewhere, s.served.fallback, s.missing, s.approx, s.rebuilt, s.warmup), (0, 0, 0, 0, true, false), "{}", s.tick);
        }
        assert_eq!(seen.iter().map(|s| s.served.recorded).collect::<Vec<_>>(), [2, 2, 1, 1, 0, 0]);
        assert_eq!((seen[0].replayed.pos, seen[4].replayed.pos), (Some((152, 87)), Some((152, 87))), "the recorded place given to the replay");
        let enchanted: Vec<(f64, &LiveRow)> = seen.iter().flat_map(|s| s.replayed.rows.iter().map(move |r| (s.tick, r))).filter(|(_, r)| r.item == ARMOR).collect();
        assert_eq!(enchanted.len(), 1);
        assert_eq!((enchanted[0].0, enchanted[0].1.price, &enchanted[0].1.affixes), (20.0, 1_150_000, &strings(&[OPTION, ESSENCE])));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A click picks a row and opens its item window; the store is read again only after that
    /// window was closed. The market reading takes the pick from the store's pixels in the scan
    /// the window appears in, where only the window is read: the record keeps the store's picture
    /// of that scan ("_laden"), once, and the replay matches the window as live did. Without it
    /// the replay showed the store grey there and matched no window (the tour of 16.10.2026: 36
    /// windows matched by old and new reading alike).
    #[test]
    fn the_store_beside_a_new_item_window_is_kept_for_its_picked_row() {
        let dir = temp_dir("walkpick");
        let mut db = Prices::embedded();
        let mut ocr = |img: &Rgba| -> Option<Vec<TextLine>> {
            if img.h < 60 {
                return Some(vec![TextLine { text: "Merchant Shop - Bandito".into(), x: 15.0, y: 2.0, w: 160.0, h: 13.0 }]);
            }
            Some(if img.h < 200 {
                rows(&[&[("Merchant Shop - Bandito", 20.0)], &[(ARMOR, 20.0), ("1,150,000 z", 200.0)], &[(ARMOR, 20.0), ("1,250,000 z", 200.0)], &[("Buying Items", 250.0)]])
            } else {
                vec![
                    TextLine { text: ARMOR.into(), x: 168.0, y: 46.0, w: 190.0, h: 11.0 },
                    TextLine { text: "Armor for Soldiers made by a".into(), x: 172.0, y: 69.0, w: 190.0, h: 13.0 },
                    TextLine { text: "Type : Armor".into(), x: 172.0, y: 143.0, w: 84.0, h: 12.0 },
                    TextLine { text: "Weight :".into(), x: 172.0, y: 179.0, w: 56.0, h: 13.0 },
                    TextLine { text: OPTION.into(), x: 90.0, y: 368.0, w: 49.0, h: 10.0 },
                ]
            })
        };
        // The second armor row picked: the client's blue over it, its price in the price font.
        let store = panels(&frame(&[STORE])).into_iter().find(|p| (p.area.x..p.area.x + p.area.w).contains(&(STORE.0 + 10)) && (p.area.y..p.area.y + p.area.h).contains(&(STORE.1 + 10))).unwrap().area;
        let picked = |mut f: Rgba| {
            let y0 = store.y + 80 - 3;
            for y in y0..y0 + 20 {
                for x in STORE.0 + 30..STORE.0 + 300 {
                    let i = ((y * f.w + x) * 4) as usize;
                    f.data[i..i + 3].copy_from_slice(&[115, 156, 239]);
                }
            }
            crate::market_ocr::tests::draw_price(&mut f, store.x + 200, y0 + 6, "1,250,000 Z", [0, 0, 0], None);
            f
        };
        let walk = [(10.0, frame(&[STORE])), (11.0, picked(frame(&[STORE, ITEM]))), (12.0, picked(frame(&[STORE]))), (13.0, picked(frame(&[STORE, ITEM])))];
        let mut w = dev_watch();
        let mut rec = Recorder::new();
        rec.begin(100, false);
        let mut lives = Vec::new();
        for (tick, f) in &walk {
            let (mut out, dev_scan) = scan(&mut w, f, *tick, &mut db, false, &mut ocr);
            let notes = std::mem::take(&mut out.notes);
            let dev = std::mem::take(&mut out.dev);
            let live = Live::of(&out, &notes);
            if let Some(r) = dev_scan.and_then(|s| rec.record(info(0, *tick), s, dev, live.clone())) {
                r.write(&dir).unwrap();
            }
            lives.push(live);
        }
        assert!(lives[1].notes.iter().any(|n| n.contains("an die beim Öffnen markierte Zeile +7 Nordfeld Soldier's Armor (1.250.000 z)")), "{:?}", lives[1].notes);
        assert_eq!(lives[2].rows.iter().map(|r| (r.item.as_str(), r.price, r.affixes.clone())).collect::<Vec<_>>(), [(ARMOR, 1_250_000, strings(&[OPTION]))], "{lives:?}");
        // The scan the window appeared in read the window; the store's picture is kept beside
        // it, once: the same store again with the window (13.0) keeps none.
        let scans = load(&dir).unwrap();
        let at = |t: f64| scans.iter().find(|s| s.meta.tick == t).unwrap();
        let s11 = at(11.0);
        let store_rec = s11.meta.panels.iter().find(|p| p.area == [store.x, store.y, store.w, store.h]).unwrap();
        assert_ne!(s11.meta.read, Some(store_rec.area), "the window was read, not the store");
        assert_eq!(store_rec.pic, format!("{}_laden.png", s11.stem));
        assert!(dir.join(&store_rec.pic).exists());
        let laden = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with("_laden.png")).count();
        assert_eq!(laden, 1);
        // The replay: every panel with its picture, every scan as live.
        let seen = replay_all(&dir, &mut db, &mut |_| None);
        for s in &seen {
            assert!(s.same, "{}: {:?}", s.tick, s.replayed);
            assert_eq!((s.missing, s.rebuilt), (0, true), "{}", s.tick);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_recording_leaves_the_market_reading_as_it_is() {
        let mut db = Prices::embedded();
        let walk = [(10.0, frame(&[STORE])), (11.5, frame(&[STORE, ITEM])), (15.0, frame(&[STORE, ITEM, ENCHANT])), (20.0, frame(&[STORE])), (21.5, world())];
        let (mut plain, mut rec) = (ready_watch(), dev_watch());
        for (tick, f) in &walk {
            let mut calls = 0;
            let a = plain.scan(f, *tick, &mut db, false, &mut |img: &Rgba| {
                calls += 1;
                fake_ocr(img)
            });
            let (b, d) = scan(&mut rec, f, *tick, &mut db, false, &mut fake_ocr);
            assert_eq!(Live::of(&a, &a.notes), Live::of(&b, &b.notes), "{tick}");
            assert_eq!(a.read, b.read);
            let d = d.unwrap();
            assert_eq!(d.ocr.len(), calls, "{tick}");
            assert_eq!(d.panels, panels(f));
            assert_eq!(d.read.is_some(), b.read);
        }
        // Outside the test mode: the scan alone.
        let mut off = ready_watch();
        assert!(scan(&mut off, &walk[0].1, 10.0, &mut db, false, &mut fake_ocr).1.is_none());
    }

    #[test]
    fn without_recorded_lines_the_fallback_reads() {
        let dir = temp_dir("walkrec-fallback");
        let mut db = Prices::embedded();
        let f = frame(&[STORE]);
        let mut w = dev_watch();
        let (mut out, d) = scan(&mut w, &f, 10.0, &mut db, false, &mut fake_ocr);
        let notes = std::mem::take(&mut out.notes);
        let dev = std::mem::take(&mut out.dev);
        let live = Live::of(&out, &notes);
        let mut r = Recorder::new().record(info(0, 10.0), d.unwrap(), dev, live).unwrap();
        // A record without the OCR's lines (written by hand, say).
        r.meta.ocr.clear();
        r.write(&dir).unwrap();
        let mut calls = 0;
        let seen = replay_all(&dir, &mut db, &mut |img| {
            calls += 1;
            fake_ocr(img)
        });
        assert_eq!(seen.iter().map(|s| (s.same, s.served.fallback)).collect::<Vec<_>>(), [(true, 2)], "the window and its title");
        assert_eq!(calls, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stems_name_the_time_and_the_client() {
        use chrono::TimeZone;
        let wall = chrono::Local.with_ymd_and_hms(2026, 10, 14, 21, 40, 12).unwrap() + chrono::Duration::milliseconds(345);
        assert_eq!(stem(&ScanInfo { wall, ..info(2, 1.0) }), "1014-2140123-w2");
    }

    #[test]
    fn no_record_overwrites_another() {
        let dir = temp_dir("walkrec-stems");
        let mut db = Prices::embedded();
        let mut rec = Recorder::new();
        // Two clients without a window of their own (the same place) in the same tenth of a
        // second, then the clock set back over the first record.
        let f = frame(&[STORE]);
        let mut stems = Vec::new();
        for (n, (client, ms)) in [(7, 0), (8, 40), (7, 0)].into_iter().enumerate() {
            if n == 2 {
                // Records given out long ago are known on disk only.
                rec.stems.clear();
            }
            let mut w = dev_watch();
            let (mut out, d) = scan(&mut w, &f, 10.0, &mut db, false, &mut fake_ocr);
            let dev = std::mem::take(&mut out.dev);
            let live = Live::of(&out, &out.notes);
            let i = ScanInfo { client, wall: info(3, 10.0).wall + chrono::Duration::milliseconds(ms), ..info(3, 10.0) };
            let r = rec.record(i, d.unwrap(), dev, live).unwrap();
            stems.push((r.stem.clone(), r.write(&dir).unwrap()));
        }
        let base = stems[0].0.clone();
        assert_eq!(stems[0], (base.clone(), base.clone()));
        assert_eq!(stems[1], (format!("{base}-2"), format!("{base}-2")));
        assert_eq!(stems[2], (base.clone(), format!("{base}-3")));
        let scans = load(&dir).unwrap();
        let mut written: Vec<&str> = scans.iter().map(|s| s.stem.as_str()).collect();
        written.sort();
        assert_eq!(written, [base.clone(), format!("{base}-2"), format!("{base}-3")]);
        // Each record names its own pictures, all of them there.
        for s in &scans {
            assert_eq!(s.meta.files[0], format!("{}_panel.png", s.stem));
            assert!(s.meta.files.iter().all(|f| dir.join(f).exists()), "{:?}", s.meta.files);
            assert!(dir.join(format!("{}_panel.txt", s.stem)).exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A record that keeps its whole frame writes it under its own stem and names it in the meta;
    /// the others name none, and loading the recording takes both.
    #[test]
    fn a_record_keeps_its_whole_frame_when_asked() {
        let dir = temp_dir("walkrec-whole");
        let mut db = Prices::embedded();
        let mut rec = Recorder::new();
        let f = frame(&[STORE]);
        let mut written = Vec::new();
        for (n, client) in [7, 8].into_iter().enumerate() {
            let mut w = dev_watch();
            let (mut out, d) = scan(&mut w, &f, 10.0, &mut db, false, &mut fake_ocr);
            let dev = std::mem::take(&mut out.dev);
            let live = Live::of(&out, &out.notes);
            let mut r = rec.record(ScanInfo { client, ..info(3, 10.0) }, d.unwrap(), dev, live).unwrap();
            if n == 0 {
                r.whole = Some(f.clone());
            }
            written.push(r.write(&dir).unwrap());
        }
        let scans = load(&dir).unwrap();
        let of = |stem: &str| scans.iter().find(|s| s.stem == stem).unwrap();
        assert_eq!(of(&written[0]).meta.whole, format!("{}_bild.png", written[0]));
        let back = load_png_rgba(&dir.join(&of(&written[0]).meta.whole)).unwrap();
        assert_eq!((back.w, back.h, back.data == f.data), (f.w, f.h, true));
        assert_eq!(of(&written[1]).meta.whole, "");
        assert!(!std::fs::read_to_string(dir.join(format!("{}{META}", written[1]))).unwrap().contains("whole"), "not written when empty");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_gone_from_the_recording_leaves_its_panel_out() {
        let dir = temp_dir("walkrec-gone");
        let mut db = Prices::embedded();
        let mut w = dev_watch();
        let mut rec = Recorder::new();
        // The store read; the same store again beside it (the same merchant: nothing new), read.
        for (tick, f) in [(10.0, frame(&[STORE])), (11.0, frame(&[STORE, (40, 420, 320, 160)]))] {
            live_scan(&mut w, &mut rec, &dir, 0, tick, &f, &mut db);
        }
        let scans = load(&dir).unwrap();
        assert_eq!(scans[1].meta.panels.len(), 2);
        // The second window's picture deleted: the first stays as it was, the second is missing,
        // and the replay cannot read what live read.
        std::fs::remove_file(dir.join(format!("{}_panel.png", scans[1].stem))).unwrap();
        let seen = replay_all(&dir, &mut db, &mut |_| None);
        let got: Vec<(usize, bool, bool)> = seen.iter().map(|s| (s.missing, s.rebuilt, s.same)).collect();
        assert_eq!(got, [(0, true, true), (1, false, false)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_window_read_again_is_pasted_with_its_own_pixels() {
        let dir = temp_dir("walkrec-exact");
        let mut db = Prices::embedded();
        let mut w = dev_watch();
        let mut rec = Recorder::new();
        // The store read; a second window beside it a while later (the store as it was, not read
        // again); ten minutes after its read the store alone with one pixel of other low bits
        // (the same fingerprint), read again: the reading forgot it.
        let first = frame(&[STORE]);
        let beside = frame(&[STORE, (40, 420, 320, 160)]);
        let again = low_bits(first.clone(), 200, 100);
        for (tick, f) in [(10.0, &first), (300.0, &beside), (700.0, &again)] {
            live_scan(&mut w, &mut rec, &dir, 0, tick, f, &mut db);
        }
        let scans = load(&dir).unwrap();
        assert_eq!(scans.iter().map(|s| s.meta.read).collect::<Vec<_>>(), [Some(scans[0].meta.panels[0].area), Some(scans[1].meta.panels[1].area), Some(scans[0].meta.panels[0].area)]);
        assert_eq!(scans[0].meta.panels[0].fp, scans[2].meta.panels[0].fp);
        assert_ne!(scans[0].meta.panels[0].exact, scans[2].meta.panels[0].exact);
        let seen = replay_all(&dir, &mut db, &mut |_| None);
        let [x, y, pw, ph] = scans[2].meta.panels[0].area;
        let own = load_png_rgba(&dir.join(format!("{}_panel.png", scans[2].stem))).unwrap();
        assert_eq!(seen[2].frame.crop(x as i32, y as i32, pw, ph).data, own.data);
        assert!(seen.iter().all(|s| s.same && s.rebuilt && s.approx == 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_window_not_read_with_other_low_bits_counts_as_approximate() {
        let dir = temp_dir("walkrec-approx");
        let mut db = Prices::embedded();
        let mut w = dev_watch();
        let mut rec = Recorder::new();
        // An item window read (no store); then the same window with one pixel of other low bits
        // (not read: the same to the reading) and a second window read beside it.
        let first = frame(&[ITEM]);
        let next = low_bits(frame(&[ITEM, ENCHANT]), ITEM.0, ITEM.1);
        for (tick, f) in [(10.0, &first), (11.0, &next)] {
            live_scan(&mut w, &mut rec, &dir, 0, tick, f, &mut db);
        }
        let seen = replay_all(&dir, &mut db, &mut |_| None);
        let got: Vec<(usize, usize, bool, bool)> = seen.iter().map(|s| (s.missing, s.approx, s.rebuilt, s.same)).collect();
        assert_eq!(got, [(0, 0, true, true), (0, 1, true, true)]);
        let _ = std::fs::remove_dir_all(&dir);
        // A store instead: a window appearing beside it has the reading look for the store's
        // picked row, so the record keeps the store's very pixels ("_laden") and nothing is
        // approximate.
        let dir = temp_dir("walkrec-approx-store");
        let mut w = dev_watch();
        let mut rec = Recorder::new();
        let first = frame(&[STORE]);
        let next = low_bits(frame(&[STORE, (40, 420, 320, 160)]), 200, 100);
        for (tick, f) in [(10.0, &first), (11.0, &next)] {
            live_scan(&mut w, &mut rec, &dir, 0, tick, f, &mut db);
        }
        let seen = replay_all(&dir, &mut db, &mut |_| None);
        let got: Vec<(usize, usize, bool, bool)> = seen.iter().map(|s| (s.missing, s.approx, s.rebuilt, s.same)).collect();
        assert_eq!(got, [(0, 0, true, true), (0, 0, true, true)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recording_begun_mid_session_is_marked_until_it_caught_up() {
        let dir = temp_dir("walkrec-resumed");
        let mut db = Prices::embedded();
        let mut rec = Recorder::new();
        // The store read before the test mode (its Elunium handed on, its armor held for its item
        // window); then the test mode on with the store still open (live: nothing new), another
        // merchant's store elsewhere (the first one's session ends, its armor goes nowhere, the
        // new store's row goes out), all closed.
        let mut w = ready_watch();
        let store = frame(&[STORE]);
        assert!(scan(&mut w, &store, 10.0, &mut db, false, &mut fake_ocr).1.is_none());
        w.dev = true;
        rec.begin(100, true);
        let walk = [(20.0, store.clone()), (30.0, frame(&[OTHER])), (40.0, world())];
        let lives: Vec<Live> = walk.iter().map(|(tick, f)| live_scan(&mut w, &mut rec, &dir, 0, *tick, f, &mut db)).collect();
        assert!(lives[0].rows.is_empty(), "{lives:?}");
        assert_eq!(lives[1].rows.iter().map(|r| r.item.as_str()).collect::<Vec<_>>(), ["Mithril Ore"], "{lives:?}");
        assert!(lives[1].notes.iter().any(|n| n.starts_with("verworfen: 1 Ausrüstung nicht vollständig erkannt: +7 Nordfeld")), "{:?}", lives[1].notes);
        let scans = load(&dir).unwrap();
        assert_eq!(scans.iter().map(|s| s.meta.resumed).collect::<Vec<_>>(), [true, false, false]);
        // The first record keeps the picture of the store live did not read again.
        assert!(scans[0].meta.read.is_none());
        assert_eq!(scans[0].meta.panels[0].pic, format!("{}_fenster1.png", scans[0].stem));
        assert!(dir.join(&scans[0].meta.panels[0].pic).exists());
        assert!(scans[1].meta.panels[0].pic.ends_with("_panel.png") && scans[1].meta.files[0] == scans[1].meta.panels[0].pic);
        // The OCR of the walk for what live did not read.
        let seen = replay_all(&dir, &mut db, &mut fake_ocr);
        // The replay reads the store live knew already and hands its Elunium on, the armor held
        // as live held it before the recording: other than live, in the warm-up; the next
        // merchant's store comes out as live (the first one's session ending the same way) and
        // ends it.
        let got: Vec<(f64, bool, bool, usize, bool)> = seen.iter().map(|s| (s.tick, s.same, s.warmup, s.missing, s.rebuilt)).collect();
        assert_eq!(got, [(20.0, false, true, 0, true), (30.0, true, true, 0, true), (40.0, true, false, 0, true)]);
        assert_eq!(seen[0].replayed.rows.iter().map(|r| r.item.as_str()).collect::<Vec<_>>(), ["Elunium"]);
        assert_eq!(seen[0].served.fallback, 2, "the store's window and its title bar, which live did not read in the recording");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn records_keep_the_ocr_lines_exactly() {
        let o = DevOcr { w: 3, h: 4, fp: u64::MAX - 5, lines: Some(vec![TextLine { text: "Elunium 1,150,000 z".into(), x: 12.333_333, y: -0.1, w: 1e-7, h: 1234.567_9 }]) };
        let m = MetaOcr::of(&o);
        let back: MetaOcr = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(back.lines(), o.lines);
        assert_eq!(parse_fp(&back.fp), Some(o.fp));
        assert_eq!(MetaOcr::of(&DevOcr { lines: None, ..o }).lines(), None);
    }

    #[test]
    fn exact_sees_every_bit_and_records_before_it_still_load() {
        let a = frame(&[(200, 100, 320, 180)]);
        let b = low_bits(a.clone(), 200, 100);
        assert_eq!(a.fingerprint(), b.fingerprint());
        assert_ne!(exact(&a), exact(&b));
        assert_eq!(exact(&a), exact(&a.clone()));
        // A record of the first version (no exact pixels, no "resumed") reads as before.
        let old = r#"{"client":5,"slot":0,"run":"r","wall":"w","tick":1.5,"frame":[10,10],"panels":[{"area":[1,2,3,4],"rect":[0,0,5,6],"fp":"00000000000000ff"}],"read":null,"files":[],"ocr":[],"live":{}}"#;
        let m: Meta = serde_json::from_str(old).unwrap();
        assert_eq!((m.panels[0].exact.as_str(), m.resumed, parse_fp(&m.panels[0].fp)), ("", false, Some(255)));
    }

    #[test]
    fn rebuilt_client_frames_show_the_same_panels() {
        crate::skip_without_fixtures!();
        for name in ["shop_frame_affixes.png", "shop_vending_picked.png"] {
            let f = load_png_rgba(&crate::testdata::path().join(name)).unwrap();
            let found = panels(&f);
            assert!(!found.is_empty(), "{name}");
            let meta = Meta { frame: [f.w, f.h], panels: found.iter().map(MetaPanel::of).collect(), ..Default::default() };
            let pics: Vec<Rgba> = found.iter().map(|p| f.crop(p.area.x as i32, p.area.y as i32, p.area.w, p.area.h)).collect();
            let (g, missing) = rebuild(&meta, &pics.iter().map(Some).collect::<Vec<_>>());
            assert_eq!(missing, 0);
            assert_eq!(panels(&g), found, "{name}");
            // One panel's picture alone: that panel, as it was.
            for (p, pic) in meta.panels.iter().zip(&pics) {
                let one = Meta { panels: vec![p.clone()], ..meta.clone() };
                let (g, _) = rebuild(&one, &[Some(pic)]);
                assert_eq!(panels(&g).iter().map(MetaPanel::of).collect::<Vec<_>>(), one.panels, "{name}");
            }
        }
    }

    /// The scan of `f` as the tracker makes it: its record (if kept) and whether a store or the
    /// Shop Search was looked at before or after it.
    fn record_scan(w: &mut ShopWatch, rec: &mut Recorder, slot: usize, tick: f64, f: &Rgba, db: &mut Prices) -> Option<(ScanRecord, bool)> {
        let before = w.at_store();
        let (mut out, dev_scan) = scan(w, f, tick, db, false, &mut fake_ocr);
        let notes = std::mem::take(&mut out.notes);
        let dev = std::mem::take(&mut out.dev);
        let live = Live::of(&out, &notes);
        dev_scan.and_then(|s| rec.record(info(slot, tick), s, dev, live)).map(|r| (r, before || w.at_store()))
    }

    /// The records of the market go to the server as the test mode keeps them at home: checked
    /// there and written as a recording, which replays as the walk went live, without the whole
    /// frames (kept at home only).
    #[test]
    fn the_market_records_go_to_the_server_and_replay_there_as_live() {
        let home = temp_dir("rec-home");
        let server = temp_dir("rec-server");
        let mut db = Prices::embedded();
        let walk: Vec<(usize, f64, Rgba)> = vec![
            (0, 10.0, frame(&[STORE])),
            (1, 10.5, frame(&[(40, 40, 320, 180)])),
            (0, 11.5, frame(&[STORE, ITEM])),
            (0, 15.0, frame(&[STORE, ITEM, ENCHANT])),
            (0, 20.0, frame(&[STORE])),
            (0, 21.5, world()),
            (0, 23.0, world()),
        ];
        let mut watches: HashMap<usize, ShopWatch> = HashMap::new();
        let mut rec = Recorder::new();
        let mut outbox = Outbox::default();
        let start = std::time::Instant::now();
        for (slot, tick, f) in &walk {
            let w = watches.entry(*slot).or_insert_with(|| {
                rec.begin(100 + *slot as isize, false);
                dev_watch()
            });
            if let Some((mut r, at_store)) = record_scan(w, &mut rec, *slot, *tick, f, &mut db) {
                assert!(of_market(&r, at_store), "every record of the walk is of the market: {}", r.meta.tick);
                r.whole = Some(f.clone());
                r.write(&home).unwrap();
                outbox.add(r, start);
            }
        }
        assert_eq!(outbox.len(), 6);
        let mut stored = 0;
        while !outbox.is_empty() {
            let batch = outbox.batch();
            for s in &batch {
                assert!(s.meta.whole.is_empty() && !s.files.iter().any(|f| f.name.ends_with("_bild.png")), "{}", s.stem);
                let files = s.check().unwrap();
                s.store(&server, &files).unwrap();
                stored += 1;
            }
            outbox.done(batch.len());
        }
        assert_eq!(stored, 6);
        assert!(std::fs::read_dir(&home).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with("_bild.png")));
        assert!(!std::fs::read_dir(&server).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with("_bild.png")));
        let seen = replay_all(&server, &mut db, &mut |_| None);
        assert_eq!(seen.len(), 6);
        for s in &seen {
            assert!(s.same && s.rebuilt && s.missing == 0, "{}: {:?}", s.tick, s.replayed);
        }
        // The version that made them is in every record.
        assert!(load(&server).unwrap().iter().all(|s| s.meta.version == env!("CARGO_PKG_VERSION")));
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&server);
    }

    /// Light paving (cobbles near white, every pixel another shade): the ground's cells are light
    /// too, and a window on it runs together with the ground into one patch too big to be read.
    /// The market reading finds the window by its flat cells (`with_flat_panels`), and so must its
    /// record, or the replay sees no store there and ends its session (Toto, 16.10.2026 15:56:33:
    /// three Hoods whose item windows came after went nowhere in the replay).
    #[test]
    fn a_window_on_light_paving_is_in_its_record() {
        let mut f = Rgba::new(1600, 1200);
        for (i, px) in f.data.chunks_mut(4).enumerate() {
            let (x, y) = (i % 1600, i / 1600);
            let v = 180 + ((x * 31 + y * 17) % 61) as u8;
            px.copy_from_slice(&[v, v - 3, (v as usize + (x * 7 + y * 3) % 9).min(250) as u8, 255]);
        }
        window(&mut f, 208, 112, 320, 160);
        let readable = |ps: Vec<crate::market_ocr::Panel>| ps.iter().filter_map(|p| read_area(&f, p)).collect::<Vec<_>>();
        assert!(readable(crate::market_ocr::find_panels(&f)).is_empty(), "the panels alone give no window to read");
        let mut db = Prices::embedded();
        let mut rec = Recorder::new();
        rec.begin(100, false);
        let mut w = dev_watch();
        let (r, at_store) = record_scan(&mut w, &mut rec, 0, 1.0, &f, &mut db).unwrap();
        assert_eq!((r.meta.live.kind.as_deref(), at_store), (Some("vending"), true), "{:?}", r.meta.live);
        let read = r.meta.read.expect("the store's read area in the record");
        assert!(r.meta.panels.iter().any(|p| p.area == read && p.pic.ends_with("_panel.png")), "{:?}", r.meta.panels);
        assert_eq!(readable(with_flat_panels(&f)).len(), r.meta.panels.len());
    }

    /// The character's own item window, read with no store open, stays home; a window with a
    /// price in the client's price font goes, store or not (a store the reading did not take for
    /// one is just what has to be looked at).
    #[test]
    fn only_records_of_the_market_go_to_the_server() {
        let mut db = Prices::embedded();
        let mut rec = Recorder::new();
        let mut w = dev_watch();
        rec.begin(100, false);
        let (r, at_store) = record_scan(&mut w, &mut rec, 0, 1.0, &frame(&[ITEM]), &mut db).unwrap();
        assert!(!r.meta.files.is_empty() && !at_store && r.meta.live.kind.is_none(), "{:?}", r.meta.live);
        assert!(!of_market(&r, at_store));
        let mut priced = frame(&[ITEM]);
        // Below the window's last row of strokes, on white.
        crate::market_ocr::tests::draw_price(&mut priced, ITEM.0 + 60, ITEM.1 + 200, "1,234,500 Z", [0, 0, 0], None);
        let mut w = dev_watch();
        let (r, at_store) = record_scan(&mut w, &mut rec, 0, 2.0, &priced, &mut db).unwrap();
        assert!(!at_store && r.meta.live.kind.is_none());
        assert!(of_market(&r, at_store));
    }

    fn picture_record(client: i64, stem: &str, lines: &str, img: Rgba) -> ScanRecord {
        let pic = format!("{stem}_panel.png");
        let meta = Meta { client, files: vec![pic.clone()], panels: vec![MetaPanel { pic, ..Default::default() }], ..Default::default() };
        ScanRecord { stem: stem.into(), meta, pictures: vec![(format!("{stem}_panel"), img, lines.into())], windows: Vec::new(), whole: None }
    }

    /// A picture whose lines a client's records sent already stays home (the cursor moved over
    /// the window, the same rows read again): its record goes without it, and still holds
    /// together. Another client's goes. A picture too large for one upload never goes.
    #[test]
    fn a_picture_read_again_goes_once() {
        let now = std::time::Instant::now();
        let store = frame(&[STORE]).crop(194, 76, 332, 210);
        let mut outbox = Outbox::default();
        outbox.add(picture_record(1, "1017-1000000-w0", "10 20 30 12 | Elunium\n", store.clone()), now);
        outbox.add(picture_record(1, "1017-1000010-w0", "10 20 30 12 | Elunium\n", low_bits(store.clone(), 6, 24)), now);
        outbox.add(picture_record(2, "1017-1000020-w1", "10 20 30 12 | Elunium\n", store.clone()), now);
        outbox.add(picture_record(1, "1017-1000030-w0", "10 20 30 12 | Oridecon\n", store.clone()), now);
        let batch = outbox.batch();
        let files: Vec<usize> = batch.iter().map(|s| s.files.len()).collect();
        assert_eq!(files, [2, 0, 2, 2], "picture and lines, then the same lines of the same client: none");
        for s in &batch {
            s.check().unwrap();
        }
        assert!(batch[1].meta.files.is_empty() && batch[1].meta.panels[0].pic.is_empty());
        // Noise as large as a whole upload: the record goes without it.
        let mut noise = Rgba::new(900, 900);
        let mut x: u64 = 88172645463325252;
        for b in noise.data.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x >> 32) as u8;
        }
        outbox.add(picture_record(1, "1017-1000040-w0", "a\n", noise), now);
        assert_eq!(outbox.bare, 1);
        let last = outbox.batch().into_iter().last().unwrap();
        assert!(last.files.is_empty() && last.check().is_ok());
    }

    /// The server keeps a record only with proper names: no path in them, only its own pictures
    /// and lines, PNGs that are PNGs, every file the meta names among them.
    #[test]
    fn sent_records_are_checked() {
        let store = frame(&[STORE]).crop(194, 76, 332, 210);
        let good = picture_record(1, "1017-1000000-w0", "1 2 3 4 | Elunium\n", store).sent();
        assert_eq!(good.check().unwrap().len(), 2);
        let with = |f: &dyn Fn(&mut Sent)| {
            let mut s = good.clone();
            f(&mut s);
            s
        };
        for bad in [
            with(&|s| s.stem = "../x".into()),
            with(&|s| s.files[0].name = "1017-1000000-w0_../../a.png".into()),
            with(&|s| s.files[1].name = "1017-1000000-w0_panel.exe".into()),
            with(&|s| s.files[0].name = "other_panel.png".into()),
            with(&|s| s.files[0].data = crate::namereport::base64_encode(b"GIF89a")),
            with(&|s| s.meta.files.push("1017-1000000-w0_titel.png".into())),
            with(&|s| s.meta.whole = "1017-1000000-w0_bild.png".into()),
            with(&|s| s.files.push(s.files[0].clone())),
        ] {
            assert!(bad.check().is_err(), "{:?}", (&bad.stem, bad.files.iter().map(|f| &f.name).collect::<Vec<_>>()));
        }
        // Stored twice: the second under the next free stem, its meta naming its own files.
        let dir = temp_dir("rec-stems");
        let files = good.check().unwrap();
        let (a, _) = good.store(&dir, &files).unwrap();
        let (b, bytes) = good.store(&dir, &files).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("1017-1000000-w0", "1017-1000000-w0-2"));
        assert!(bytes > 0);
        let metas = load(&dir).unwrap();
        let second = metas.iter().find(|m| m.stem == b).unwrap();
        assert_eq!(second.meta.files, [format!("{b}_panel.png")]);
        assert!(dir.join(format!("{b}_panel.png")).exists() && dir.join(format!("{b}_panel.txt")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The records on the server stay within their room and days: the oldest days go first, of
    /// all installations, and days past the limit go anyway.
    #[test]
    fn the_oldest_days_of_records_go_first() {
        let root = temp_dir("rec-prune");
        for (install, day, bytes) in [("aaaaaaaa", "2026-09-01", 10), ("aaaaaaaa", "2026-10-16", 100), ("bbbbbbbb", "2026-10-15", 100), ("bbbbbbbb", "2026-10-17", 100)] {
            let d = root.join(install).join(day);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("x_meta.json"), vec![b'x'; bytes]).unwrap();
        }
        assert_eq!(dir_bytes(&root), 310);
        let today = chrono::NaiveDate::from_ymd_opt(2026, 10, 17).unwrap();
        assert_eq!(prune(&root, 1000, 30, today), 300, "past 30 days");
        assert!(!root.join("aaaaaaaa").join("2026-09-01").exists());
        assert_eq!(prune(&root, 150, 30, today), 100);
        assert!(root.join("bbbbbbbb").join("2026-10-17").exists() && !root.join("aaaaaaaa").join("2026-10-16").exists() && !root.join("bbbbbbbb").join("2026-10-15").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The Shop Search's offers are in the record, so a recording tells what the search handed
    /// on; records made before kept none, and the replay does not hold that against them.
    #[test]
    fn the_shop_search_offers_are_kept_and_old_records_still_compare() {
        let row = StoreRow { item: "Elunium".into(), price: 80_000, amount: Some(3), lines: Vec::new(), affixes: Vec::new(), cards: Vec::new(), enchants: None, slots: None };
        let out = Outcome { search: vec![SearchOffer { kind: crate::market::StoreKind::Vending, shop: "Cheap Stuff".into(), row }], ..Default::default() };
        let live = Live::of(&out, &[]);
        assert_eq!(live.search.len(), 1);
        assert_eq!((live.search[0].shop.as_deref(), live.search[0].price), (Some("Cheap Stuff"), 80_000));
        let json = serde_json::to_string(&live).unwrap();
        assert!(json.contains("Cheap Stuff"));
        assert!(!serde_json::to_string(&Live::default()).unwrap().contains("search"), "no field where nothing was searched");
    }
}
