//! The character names the tracker accepts, kept in `namen.json`.
//!
//! A header read names a character only through this book: a confirmed name, or an OCR variant
//! of exactly one confirmed name (see `names::snap`), stands for that name. A name nobody knows
//! yet becomes confirmed only after `CONFIRM_READS` identical reads over at least
//! `CONFIRM_SECS` seconds (counted per client by the engine), and only when it looks like a name
//! (`names::plausible`), is no variant of a confirmed one and was not removed by the player.
//! Everything stored per character (kills, weight, loot, potions, messages, calculator data) is
//! kept under confirmed names only.
//!
//! `tidy` brings the stored files of earlier versions in line once per start: data kept under an
//! OCR variant of a confirmed name joins that name, data under reads that cannot be names goes.

use crate::calc::CharData;
use crate::config::{save_json, AppConfig};
use crate::killshare::KillTotal;
use crate::lootlog::LootLog;
use crate::names::{self, Snap};
use crate::weightlog::WeightLog;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE: &str = "namen.json";
/// Identical reads of a new name, and the seconds they must span at least, before it counts:
/// a misread rarely holds that long, a character standing in the game always does.
pub const CONFIRM_READS: u32 = 3;
pub const CONFIRM_SECS: f64 = 10.0;
/// Without a `namen.json` (the first start of this version), names with this many seconds of
/// logged data are taken over as confirmed (OCR slips of earlier versions have a few seconds).
pub const SEED_SECS: f64 = 300.0;
/// Each file the tidying changes is kept once as it was, as `<file>.vor-namen-bereinigung`.
const BACKUP_SUFFIX: &str = "vor-namen-bereinigung";
/// What the tidying did, one line per change, for the player to look up.
const REPORT: &str = "namen-bereinigung.txt";

/// The confirmed character names and the ones the player removed.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct NameBook {
    /// Confirmed names, sorted without regard to case.
    pub names: Vec<String>,
    /// Names the player removed: no read takes them (or a variant of them) again until restored.
    pub removed: Vec<String>,
    /// Confirmed names a read from the pixels alone showed letter for letter. A look-alike read
    /// exactly beside one of them ("helIyy" beside "heIIyy") is another character, not an OCR
    /// variant of it (see `classify_as`).
    pub exact: Vec<String>,
    /// Where the book is kept (`None`: in memory only).
    #[serde(skip)]
    path: Option<PathBuf>,
    /// Changes with every change of the book, so readers notice one cheaply.
    #[serde(skip)]
    pub version: u64,
}

/// What a header read is in the light of the book.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Read {
    /// A confirmed name (the read itself or the confirmed name it is a variant of).
    Known(String),
    /// A name that may be new: it still has to be confirmed.
    New(String),
    /// Nothing to go by: a slip, a removed name, or a variant of two names alike.
    Junk,
}

/// What becomes of data stored under a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    /// A confirmed name, or one that may be real (kept, but shown nowhere until confirmed).
    Keep,
    /// An OCR variant of this confirmed name: the data joins it.
    Into(String),
    /// No name at all.
    Drop,
}

impl NameBook {
    /// The book of the data folder `dir`; empty when there is none yet.
    pub fn open(dir: &Path) -> NameBook {
        let path = dir.join(FILE);
        let mut book = read_json::<NameBook>(&path).unwrap_or_default();
        book.path = Some(path);
        book
    }

    /// A book in memory only (tests, tools).
    pub fn with_names<S: AsRef<str>>(names: &[S]) -> NameBook {
        let mut book = NameBook::default();
        for n in names {
            book.insert(n.as_ref());
        }
        book
    }

    pub fn save(&self) -> std::io::Result<()> {
        match &self.path {
            Some(p) => save_json(p, self),
            None => Ok(()),
        }
    }

    pub fn contains(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }

    fn insert(&mut self, name: &str) {
        if !self.contains(name) {
            self.names.push(name.to_string());
            self.names.sort_by_key(|n| n.to_lowercase());
        }
    }

    /// Whether `raw` is a removed name or a variant of one.
    fn is_removed(&self, raw: &str) -> bool {
        self.removed.iter().any(|r| r == raw || names::variant_distance(raw, r).is_some())
    }

    /// What a (pixel-checked) header read with OCR stands for.
    pub fn classify(&self, raw: &str) -> Read {
        match names::snap(raw, &self.names) {
            Snap::Name(n) => Read::Known(n.to_string()),
            Snap::Ambiguous => Read::Junk,
            Snap::Other if !names::plausible(raw) || self.is_removed(raw) => Read::Junk,
            Snap::Other => Read::New(raw.to_string()),
        }
    }

    /// What a read stands for: with OCR (`classify`), or, `exact`, from the pixels alone (the
    /// line read glyph by glyph, `names::read_header_exact`, `basicinfo::pixel_name`). An exact
    /// read is the name: it stands for a confirmed name only when it is that name or OCR's
    /// look-alikes of it (`names::ident`: "This1sAFK!" confirmed from an OCR read of earlier
    /// versions; "Knight2" stays apart from "Knight3"), never for one a slip apart ("Hödr" is not
    /// "Hodr", "Jürgen" not "Jurgen"), and may hold every letter a name may have
    /// (`names::plausible_exact`). A look-alike the pixels once showed letter for letter
    /// (`exact`) is a character of its own: Helly's Rogue "heIIyy" and his Assassin "helIyy"
    /// (17.10.2026) were both filed as "heIIyy", with one class and one portrait for both.
    ///
    /// A name OCR confirmed without a sign the pixels show is no name at all, only OCR's
    /// spelling of it: Swalley's Acolyte ".Vaer" (dot in front) was confirmed as "Vaer" on
    /// 16.10.2026, before names were read from the pixels, and kept that name ever after, every
    /// exact read of ".Vaer" standing for "Vaer". An exact read that differs from such a name
    /// only in its signs (`names::differs_in_signs_only`) is new and replaces it once confirmed
    /// (`confirm_as`). Nor does the player's removing that spelling keep the exact name out: a
    /// "Vaer" removed as the wrong name would leave ".Vaer" without any name for good.
    pub fn classify_as(&self, raw: &str, exact: bool) -> Read {
        if !exact {
            return self.classify(raw);
        }
        if let Some(n) = self.names.iter().find(|n| *n == raw) {
            return Read::Known(n.clone());
        }
        let alike = |n: &str| names::ident(n) == names::ident(raw);
        let same: Vec<&String> = self.names.iter().filter(|n| alike(n) && !self.exact.contains(n)).collect();
        let removed = || self.removed.iter().any(|r| alike(r) && !names::differs_in_signs_only(r, raw));
        match same[..] {
            [n] if !names::differs_in_signs_only(n, raw) => Read::Known(n.clone()),
            [_, _, ..] => Read::Junk,
            _ if !names::plausible_exact(raw) || removed() => Read::Junk,
            _ => Read::New(raw.to_string()),
        }
    }

    /// The confirmed names an exact read of `name` replaces when it is confirmed: OCR's spellings
    /// of it without a sign the pixels show, never read exactly themselves (see `classify_as`).
    pub fn respelled_by(&self, name: &str) -> Vec<String> {
        self.names.iter().filter(|n| names::differs_in_signs_only(n, name) && names::ident(n) == names::ident(name) && !self.exact.contains(n)).cloned().collect()
    }

    /// What `classify_as` makes of a read, in words for the name log (`debug/namen-protokoll.txt`
    /// of the engine): known as which name, new, or why it is nothing.
    pub fn explain(&self, raw: &str, exact: bool) -> String {
        match self.classify_as(raw, exact) {
            Read::Known(n) if n == raw => "bestätigter Name".into(),
            Read::Known(n) => format!("steht für den bestätigten Namen „{n}“"),
            Read::New(_) if exact && !self.respelled_by(raw).is_empty() => {
                format!("genaue Schreibweise von „{}“, ersetzt ihn nach 3 gleichen Lesungen über 10 Sekunden", self.respelled_by(raw).join("“, „"))
            }
            Read::New(_) => "neuer Name, wird nach 3 gleichen Lesungen über 10 Sekunden bestätigt".into(),
            Read::Junk if !(names::plausible(raw) || exact && names::plausible_exact(raw)) => "kann kein Name sein".into(),
            Read::Junk if self.removed.iter().any(|r| r == raw || names::ident(r) == names::ident(raw) || !exact && names::variant_distance(raw, r).is_some()) => {
                "vom Spieler entfernt (Liste „entfernt“ in namen.json)".into()
            }
            Read::Junk => "passt zu zwei bestätigten Namen".into(),
        }
    }

    /// Takes a new name whose reads held (see `CONFIRM_READS`), if it still is one: it may have
    /// become a variant of a name confirmed meanwhile. Saves the book. Returns whether it was
    /// taken.
    pub fn confirm(&mut self, name: &str) -> bool {
        self.confirm_as(name, false)
    }

    /// `confirm` for a read with OCR or, `exact`, from the pixels alone (`classify_as`).
    pub fn confirm_as(&mut self, name: &str, exact: bool) -> bool {
        if self.classify_as(name, exact) != Read::New(name.to_string()) {
            return false;
        }
        if exact {
            // OCR's spelling goes; the data kept under it joins the name at the next start
            // (`tidy`: it is an OCR variant of the name).
            let old = self.respelled_by(name);
            self.names.retain(|n| !old.contains(n));
        }
        self.insert(name);
        if exact && !self.exact.iter().any(|n| n == name) {
            self.exact.push(name.to_string());
        }
        self.changed();
        true
    }

    /// A read from the pixels alone showed the confirmed `name` letter for letter: from now on a
    /// look-alike read exactly is another character (`classify_as`). Saves the book the first
    /// time only.
    pub fn saw_exact(&mut self, name: &str) {
        if self.contains(name) && !self.exact.iter().any(|n| n == name) {
            self.exact.push(name.to_string());
            self.changed();
        }
    }

    /// Whether another confirmed name is an OCR look-alike of `name` ("helIyy" of "heIIyy").
    pub fn has_alike(&self, name: &str) -> bool {
        let key = names::ident(name);
        self.names.iter().any(|n| n != name && names::ident(n) == key)
    }

    /// The key a character's files (its portrait) are kept under: the identity of the name
    /// (`names::ident`, the key of earlier versions), and for a name with a look-alike in the book
    /// its own letters on top, capitals marked with `^` and other signs by their code, since
    /// Windows file names ignore case ("heIIyy" `hellyy~he^i^iyy`, "helIyy" `hellyy~hel^iyy`).
    pub fn file_key(&self, name: &str) -> String {
        let key: String = names::ident(name).chars().filter(|c| c.is_alphanumeric()).collect();
        if !self.has_alike(name) {
            return key;
        }
        let mut own = String::new();
        for c in name.chars() {
            if c.is_uppercase() {
                own.push('^');
                own.extend(c.to_lowercase());
            } else if c.is_alphanumeric() {
                own.push(c);
            } else {
                own.push_str(&format!("%{:x}", c as u32));
            }
        }
        format!("{key}~{own}")
    }

    /// The player removes a name that is none (or no longer wanted): it disappears from every
    /// list, and no read takes it again until it is restored. Data kept under it stays.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.names.len();
        self.names.retain(|n| n != name);
        if self.names.len() == before {
            return false;
        }
        if !self.removed.iter().any(|r| r == name) {
            self.removed.push(name.to_string());
        }
        self.changed();
        true
    }

    /// Takes a removed name back.
    pub fn restore(&mut self, name: &str) -> bool {
        let before = self.removed.len();
        self.removed.retain(|r| r != name);
        if self.removed.len() == before {
            return false;
        }
        self.insert(name);
        self.changed();
        true
    }

    fn changed(&mut self) {
        self.version += 1;
        let _ = self.save();
    }

    /// What becomes of data stored under `key`.
    pub fn fate(&self, key: &str) -> Fate {
        match names::snap(key, &self.names) {
            Snap::Name(n) if n == key => Fate::Keep,
            Snap::Name(n) => Fate::Into(n.to_string()),
            _ if names::plausible(key) || names::plausible_exact(key) => Fate::Keep,
            _ => Fate::Drop,
        }
    }

    /// The book for data of an earlier version: names with `SEED_SECS` of logged data, most
    /// data first, each one only if it looks like a name and is no variant of a name taken
    /// before it (a slip has far less data than the real name).
    pub fn seeded(logged: &[(String, f64)]) -> NameBook {
        let mut by_data: Vec<&(String, f64)> = logged.iter().filter(|(n, secs)| *secs >= SEED_SECS && (names::plausible(n) || names::plausible_exact(n))).collect();
        by_data.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut book = NameBook::default();
        for (n, _) in by_data {
            if names::snap(n, &book.names) == Snap::Other {
                book.insert(n);
            }
        }
        book
    }
}

/// A JSON file of the tracker, `None` when it is missing or cannot be read (left alone then:
/// the reader that owns it keeps a damaged file as `.defekt`).
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Seconds of logged data per name in the data folder: kill totals, loot and weight log.
pub fn logged_secs(dir: &Path) -> Vec<(String, f64)> {
    let mut data: Vec<(String, f64)> = Vec::new();
    let mut add = |n: &str, secs: f64| match data.iter_mut().find(|(k, _)| k == n) {
        Some(e) => e.1 += secs,
        None => data.push((n.to_string(), secs)),
    };
    if let Some(kills) = read_json::<BTreeMap<String, KillTotal>>(&dir.join("kills-gesamt.json")) {
        for (n, k) in &kills {
            add(n, k.secs.max(k.party_secs));
        }
    }
    if let Some(loot) = read_json::<LootLog>(&dir.join("loot-maps.json")) {
        for n in loot.chars.keys() {
            add(n, loot.char_secs(n));
        }
    }
    if let Some(weight) = read_json::<WeightLog>(&dir.join("gewicht-maps.json")) {
        for (n, maps) in &weight.chars {
            add(n, maps.values().map(|m| m.secs).sum());
        }
    }
    data
}

/// One change of the tidying: in which file, which name, and into which name it went (`None`:
/// removed).
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub file: &'static str,
    pub name: String,
    pub into: Option<String>,
}

impl Change {
    fn line(&self) -> String {
        match &self.into {
            Some(to) => format!("{}: „{}“ zu „{}“ zusammengeführt", self.file, self.name, to),
            None => format!("{}: „{}“ entfernt (kein Charaktername)", self.file, self.name),
        }
    }
}

/// Brings the data folder `dir` in line with the name book, once per start before anything
/// reads the files: the book is made from the logged data if there is none yet, data under OCR
/// variants of a confirmed name joins that name, data under reads that cannot be names goes,
/// names that may be real stay as they are. Every changed file is kept once as it was before.
/// Returns the book and what changed.
pub fn tidy(dir: &Path) -> (NameBook, Vec<Change>) {
    let path = dir.join(FILE);
    let mut book = match read_json::<NameBook>(&path) {
        Some(b) => b,
        None => {
            if path.exists() {
                let _ = std::fs::copy(&path, dir.join(format!("{}.defekt", FILE)));
            }
            let b = NameBook::seeded(&logged_secs(dir));
            let _ = save_json(&path, &b);
            b
        }
    };
    book.path = Some(path);
    let mut changes = Vec::new();
    tidy_kills(dir, &book, &mut changes);
    tidy_weight(dir, &book, &mut changes);
    tidy_loot(dir, &book, &mut changes);
    tidy_calc(dir, &book, &mut changes);
    tidy_config(dir, &book, &mut changes);
    if !changes.is_empty() {
        use std::io::Write;
        let at = chrono::Local::now().format("%d.%m.%Y %H:%M:%S");
        let text: String = changes.iter().map(|c| format!("{}  {}\r\n", at, c.line())).collect();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(REPORT)) {
            let _ = f.write_all(text.as_bytes());
        }
    }
    (book, changes)
}

/// Keeps `path` once as it was before the first tidying.
fn backup(path: &Path) {
    let mut b = path.as_os_str().to_owned();
    b.push(".");
    b.push(BACKUP_SUFFIX);
    let b = PathBuf::from(b);
    if !b.exists() {
        let _ = std::fs::copy(path, b);
    }
}

/// The fates of `keys` that change something, noted in `changes`.
fn plan(book: &NameBook, file: &'static str, keys: impl IntoIterator<Item = String>, changes: &mut Vec<Change>) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    for k in keys {
        let into = match book.fate(&k) {
            Fate::Keep => continue,
            Fate::Into(n) => Some(n),
            Fate::Drop => None,
        };
        changes.push(Change { file, name: k.clone(), into: into.clone() });
        out.push((k, into));
    }
    out
}

fn tidy_kills(dir: &Path, book: &NameBook, changes: &mut Vec<Change>) {
    let file = "kills-gesamt.json";
    let path = dir.join(file);
    let Some(mut totals) = read_json::<BTreeMap<String, KillTotal>>(&path) else { return };
    let todo = plan(book, file, totals.keys().cloned().collect::<Vec<_>>(), changes);
    if todo.is_empty() {
        return;
    }
    for (from, into) in todo {
        let Some(t) = totals.remove(&from) else { continue };
        if let Some(into) = into {
            totals.entry(into).or_default().absorb(&t);
        }
    }
    backup(&path);
    let _ = save_json(&path, &totals);
}

fn tidy_weight(dir: &Path, book: &NameBook, changes: &mut Vec<Change>) {
    let file = "gewicht-maps.json";
    let path = dir.join(file);
    let Some(mut log) = read_json::<WeightLog>(&path) else { return };
    let todo = plan(book, file, log.char_names(), changes);
    if todo.is_empty() {
        return;
    }
    for (from, into) in todo {
        match into {
            Some(into) => log.merge_char(&from, &into),
            None => log.drop_char(&from),
        }
    }
    backup(&path);
    let _ = log.save(&path);
}

fn tidy_loot(dir: &Path, book: &NameBook, changes: &mut Vec<Change>) {
    let file = "loot-maps.json";
    let path = dir.join(file);
    let Some(mut log) = read_json::<LootLog>(&path) else { return };
    let todo = plan(book, file, log.char_names(), changes);
    if todo.is_empty() {
        return;
    }
    for (from, into) in todo {
        match into {
            Some(into) => log.merge_char(&from, &into),
            None => log.drop_char(&from),
        }
    }
    backup(&path);
    let _ = log.save(&path);
}

/// The calculator's data per character: a variant fills what the confirmed name lacks.
fn tidy_calc(dir: &Path, book: &NameBook, changes: &mut Vec<Change>) {
    let file = "rechner-chars.json";
    let path = dir.join(file);
    let Some(mut chars) = read_json::<BTreeMap<String, CharData>>(&path) else { return };
    let todo = plan(book, file, chars.keys().cloned().collect::<Vec<_>>(), changes);
    if todo.is_empty() {
        return;
    }
    for (from, into) in todo {
        let Some(d) = chars.remove(&from) else { continue };
        let Some(into) = into else { continue };
        let t = chars.entry(into).or_default();
        if t.base_level.is_none() {
            t.base_level = d.base_level;
        }
        if t.job_level.is_none() {
            t.job_level = d.job_level;
        }
        if t.classid.is_none() {
            t.classid = d.classid;
        }
        if t.stats.is_none() {
            (t.stats, t.stats_at) = (d.stats, d.stats_at);
        }
        if t.equip.is_none() {
            (t.equip, t.equip_at) = (d.equip, d.equip_at);
        }
        if t.special.is_none() {
            (t.special, t.special_at) = (d.special, d.special_at);
        }
        if t.seen.is_empty() {
            t.seen = d.seen;
        }
    }
    backup(&path);
    let _ = save_json(&path, &chars);
}

/// The per-character lists of the settings. A muted misread goes: muting the real character
/// instead would silence it, and the player only muted the misread because it was listed.
fn tidy_config(dir: &Path, book: &NameBook, changes: &mut Vec<Change>) {
    let file = "config.json";
    let path = dir.join(file);
    if read_json::<serde_json::Value>(&path).is_none() {
        return;
    }
    let mut cfg = AppConfig::load(&path);
    let tg = &mut cfg.telegram;
    let mut changed = false;
    let muted: Vec<String> = tg.muted.clone();
    for m in muted {
        if book.fate(&m) != Fate::Keep {
            tg.muted.retain(|x| *x != m);
            changes.push(Change { file, name: m, into: None });
            changed = true;
        }
    }
    let gym: Vec<String> = tg.gym_pass.clone();
    for (from, into) in plan(book, file, gym, changes) {
        tg.gym_pass.retain(|m| *m != from);
        if let Some(into) = into.filter(|i| !tg.gym_pass.contains(i)) {
            tg.gym_pass.push(into);
        }
        changed = true;
    }
    let no_loot: Vec<String> = tg.no_loot.clone();
    for (from, into) in plan(book, file, no_loot, changes) {
        tg.no_loot.retain(|m| *m != from);
        if let Some(into) = into.filter(|i| !tg.no_loot.contains(i)) {
            tg.no_loot.push(into);
        }
        changed = true;
    }
    for map in [&mut tg.sp_pot_items, &mut tg.sp_pot_removed, &mut tg.hp_pot_items, &mut tg.hp_pot_removed] {
        let keys: Vec<String> = map.keys().cloned().collect();
        for (from, into) in plan(book, file, keys, changes) {
            let Some(sigs) = map.remove(&from) else { continue };
            if let Some(into) = into {
                let list = map.entry(into).or_default();
                for s in sigs {
                    if !list.contains(&s) {
                        list.push(s);
                    }
                }
            }
            changed = true;
        }
    }
    if !changed {
        return;
    }
    backup(&path);
    let _ = cfg.save(&path);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user's characters (confirmed by him).
    const REAL: [&str; 14] = [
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
        "ThatIsSeller!",
        "JustPriest",
        "I-Sell-to-Vendor",
    ];

    fn fixture(name: &str) -> PathBuf {
        crate::testdata::path().join("namen").join(name)
    }

    /// A fresh data folder with copies of the user's files.
    fn data_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("grindwatch_namen_{}_{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["kills-gesamt.json", "gewicht-maps.json", "loot-maps.json", "config.json", "rechner-chars.json"] {
            std::fs::copy(fixture(f), dir.join(f)).unwrap();
        }
        dir
    }

    #[test]
    fn misreads_from_the_user_pc_snap_to_his_characters() {
        let book = NameBook::with_names(&REAL);
        for (read, name) in [
            ("I-Loot-Ever thin", "I-Loot-Everything"),
            ("I-Loot-Every&hiQÖ", "I-Loot-Everything"),
            ("I-å%ot-Everything", "I-Loot-Everything"),
            ("I-Loot-±verything", "I-Loot-Everything"),
            ("1-Loot-Eyerything", "I-Loot-Everything"),
            ("&andito", "Bandito"),
            ("0'andito", "Bandito"),
            ("Yandito", "Bandito"),
            ("•sel_Hexe", "Lisel_Hexe"),
            ("lisel Hexe", "Lisel_Hexe"),
            ("-Biancæ-", "-Bianca-"),
            ("Goldpiggiës", "Goldpiggies"),
            ("JustAutoHunü", "JustAutoHunt"),
            ("FhatIsAFK!", "ThatIsAFK!"),
            ("That1sNuts", "ThatIsNuts!"),
            ("Brutalus", "Brutalus_Maximus"),
            ("Bandito", "Bandito"),
        ] {
            assert_eq!(book.classify(read), Read::Known(name.into()), "{read}");
            assert_eq!(book.fate(read), if read == name { Fate::Keep } else { Fate::Into(name.into()) }, "{read}");
        }
        // His characters stay apart from each other.
        for (i, a) in REAL.iter().enumerate() {
            for b in &REAL[i + 1..] {
                assert_eq!(names::variant_distance(a, b), None, "{a} / {b}");
            }
        }
        // Names that may be real are new, never another character; junk is nothing.
        for n in ["Hungrige_Biess", "StilleFischer", "Knight2", "Sinx"] {
            assert_eq!(book.classify(n), Read::New(n.into()), "{n}");
        }
        for n in ["Charakter!&", "x", " Sinx", "Ab  cd", "Äpfelchen"] {
            assert_eq!(book.classify(n), Read::Junk, "{n}");
        }
        // Alts that differ in a digit are different characters.
        let alts = NameBook::with_names(&["Knight2"]);
        assert_eq!(alts.classify("Knight3"), Read::New("Knight3".into()));
        assert_eq!(alts.classify("Knight"), Read::New("Knight".into()));
        assert_eq!(alts.classify("Kniqht2"), Read::Known("Knight2".into()));
    }

    /// A read from the pixels alone is the name: a confirmed name or OCR's look-alike of it is that
    /// name, a name a slip apart ("Hödr" and "Hodr", "Jürgen" and "Jurgen") another character,
    /// letters beyond ASCII and the signs of the names' characters count; removed names stay out.
    #[test]
    fn exact_reads_are_the_name() {
        let mut book = NameBook::with_names(&["Hodr", "This1sAFK!", "Knight2"]);
        assert_eq!(book.classify_as("Hödr", true), Read::New("Hödr".into()));
        // With OCR an umlaut is a slip, as before ("Goldpiggiës"); the engine gives OCR's names
        // here only in ASCII (`names::plausible`).
        assert_eq!(book.classify_as("Hödr", false), Read::Known("Hodr".into()));
        assert_eq!(book.classify_as("Jürgen", false), Read::Junk);
        assert_eq!(book.classify_as("Hodr", true), Read::Known("Hodr".into()));
        assert_eq!(book.classify_as("Hodx", true), Read::New("Hodx".into()), "no slip of Hodr");
        assert_eq!(book.classify_as("Hodx", false), Read::Known("Hodr".into()));
        assert_eq!(book.classify_as("ThisIsAFK!", true), Read::Known("This1sAFK!".into()), "OCR's look-alike confirmed before");
        assert_eq!(book.classify_as("Knight3", true), Read::New("Knight3".into()));
        for n in ["Jürgen", "~Ölf~", "Señor", "Straße", "Łukasz", "x_Ølaf_x", "Café'Bar"] {
            assert_eq!(book.classify_as(n, true), Read::New(n.into()), "{n}");
            assert!(names::plausible_exact(n) && !names::plausible(n), "{n}");
        }
        for n in ["x", " Hödr", "Hö  dr", "123", "Мария", "★Silk", "abcdefghijklmnopqrstuvwx"] {
            assert_eq!(book.classify_as(n, true), Read::Junk, "{n}");
        }
        assert!(book.confirm_as("Hödr", true) && !book.confirm_as("Hödr", true));
        assert!(!book.confirm("Jürgen"), "OCR");
        assert!(book.remove("Hödr"));
        assert_eq!(book.classify_as("Hödr", true), Read::Junk);
        // In words, for the name log.
        assert_eq!(book.explain("Hödr", true), "vom Spieler entfernt (Liste „entfernt“ in namen.json)");
        assert!(book.explain("Jürgen", true).starts_with("neuer Name"));
        assert_eq!(book.explain("Jürgen", false), "kann kein Name sein");
        assert_eq!(book.explain("Hodr", true), "bestätigter Name");
        assert_eq!(book.explain("ThisIsAFK!", true), "steht für den bestätigten Namen „This1sAFK!“");
        // Kept when the data folder is tidied, and taken into a first book.
        assert_eq!(book.fate("Jürgen"), Fate::Keep);
        let seeded = NameBook::seeded(&[("Jürgen".into(), 900.0), ("Jurgen".into(), 400.0), ("Мария".into(), 900.0)]);
        assert_eq!(seeded.names, ["Jürgen"], "Jurgen is a slip of the one with more data");
    }

    /// Swalley's Acolyte ".Vaer" (16.10.2026): OCR read "Vaer" without the dot in front, and
    /// that spelling was confirmed before names were read from the pixels. Every exact read of
    /// ".Vaer" since stood for "Vaer"; with "Vaer" removed as the wrong name, the exact ".Vaer"
    /// would be "vom Spieler entfernt" for good, the character without any name. The exact
    /// spelling replaces OCR's now; a name the pixels showed letter for letter stays, and a name
    /// with other letters ("Hodr", "This1sAFK!") is no spelling of it.
    #[test]
    fn the_exact_spelling_replaces_one_ocr_dropped_a_sign_of() {
        let mut book = NameBook::with_names(&["Daemn", "Vaer"]);
        assert_eq!(book.classify_as(".Vaer", true), Read::New(".Vaer".into()));
        assert_eq!(book.explain(".Vaer", true), "genaue Schreibweise von „Vaer“, ersetzt ihn nach 3 gleichen Lesungen über 10 Sekunden");
        assert_eq!(book.classify_as("Vaer", false), Read::Known("Vaer".into()), "until it is confirmed");
        assert!(book.confirm_as(".Vaer", true));
        assert_eq!(book.names, [".Vaer", "Daemn"]);
        assert_eq!(book.exact, [".Vaer"]);
        // OCR's reads, with the dot or without, are the name now, and the data kept under OCR's
        // spelling joins it at the next start.
        for read in ["Vaer", ".Vaer"] {
            assert_eq!(book.classify_as(read, false), Read::Known(".Vaer".into()), "{read}");
        }
        assert_eq!(book.fate("Vaer"), Fate::Into(".Vaer".into()));
        assert_eq!(book.classify_as("Vaer", true), Read::New("Vaer".into()), "the pixels without the dot: another character");

        // Removed as the wrong name: the exact spelling still comes, the removed one does not.
        let mut book = NameBook::with_names(&["Vaer"]);
        assert!(book.remove("Vaer"));
        assert_eq!(book.classify_as(".Vaer", true), Read::New(".Vaer".into()));
        assert_eq!(book.classify_as("Vaer", true), Read::Junk);
        assert!(book.confirm_as(".Vaer", true));
        assert_eq!((book.names.as_slice(), book.removed.as_slice()), ([".Vaer".to_string()].as_slice(), ["Vaer".to_string()].as_slice()));

        // A "Vaer" the pixels showed letter for letter is a character of its own.
        let mut book = NameBook::with_names(&["Vaer"]);
        book.saw_exact("Vaer");
        assert!(book.respelled_by(".Vaer").is_empty());
        assert!(book.confirm_as(".Vaer", true));
        assert_eq!(book.names, [".Vaer", "Vaer"]);
        // Other letters are no spelling: as before.
        let book = NameBook::with_names(&["Hodr", "This1sAFK!"]);
        assert_eq!(book.classify_as("ThisIsAFK!", true), Read::Known("This1sAFK!".into()));
        assert_eq!(book.classify_as("Hödr", true), Read::New("Hödr".into()));
        assert!(book.respelled_by("Hödr").is_empty() && book.respelled_by("ThisIsAFK!").is_empty());
        // Other signs OCR dropped or mistook.
        let book = NameBook::with_names(&["Bianca", "LiselHexe", "MrX"]);
        for (exact, ocr) in [("-Bianca-", "Bianca"), ("Lisel Hexe", "LiselHexe"), ("Mr.X", "MrX")] {
            assert_eq!(book.respelled_by(exact), [ocr], "{exact}");
        }
    }

    /// A character whose name the game draws as nothing goes by its class in brackets
    /// (`names::stand_in`). Where OCR once took the class row of its window for its name
    /// ("Merchant", "Sage" and "priest" stood in the user's book that way), the stand-in takes
    /// that name's place and, at the next start, its data.
    #[test]
    fn a_stand_in_takes_the_place_of_the_class_read_as_a_name() {
        let mut book = NameBook::with_names(&["Blacksmith", "Knechtus_Maximus"]);
        let stand_in = names::stand_in(Some("Blacksmith"));
        assert_eq!(book.classify_as(&stand_in, true), Read::New(stand_in.clone()));
        assert!(book.confirm_as(&stand_in, true));
        assert_eq!(book.fate("Blacksmith"), Fate::Into(stand_in.clone()));
        assert_eq!(book.classify_as(&stand_in, true), Read::Known(stand_in.clone()));
        assert_eq!(book.classify_as("Knechtus_Maximus", true), Read::Known("Knechtus_Maximus".into()));
    }

    /// Helly's two characters (17.10.2026): the Rogue "heIIyy" (two capital i) and the Assassin
    /// "helIyy" (small L, capital i), read exactly from the pixels in two windows at once. OCR's
    /// look-alikes of one name, so the Assassin was filed as "heIIyy": one class, one portrait
    /// and one weight log for both. A name the pixels showed letter for letter keeps its
    /// look-alikes apart; one never read exactly (an OCR read of earlier versions) still takes
    /// them.
    #[test]
    fn look_alikes_read_exactly_are_two_characters() {
        let mut book = NameBook::default();
        assert!(book.confirm_as("heIIyy", true));
        assert_eq!(book.classify_as("helIyy", true), Read::New("helIyy".into()));
        assert!(book.confirm_as("helIyy", true));
        assert_eq!(book.names, ["heIIyy", "helIyy"]);
        for n in ["heIIyy", "helIyy"] {
            assert_eq!(book.classify_as(n, true), Read::Known(n.into()), "{n}");
            assert_eq!(book.classify_as(n, false), Read::Known(n.into()), "{n} with OCR");
            assert_eq!(book.explain(n, true), "bestätigter Name");
            assert_eq!(book.fate(n), Fate::Keep, "{n}");
        }
        assert_eq!(book.classify_as("hellyy", false), Read::Junk, "OCR cannot tell which one");
        assert_eq!(book.classify_as("hellyy", true), Read::New("hellyy".into()), "a third look-alike");
        // Their portraits are kept apart, also on a file system without case; a name without a
        // look-alike keeps the key of earlier versions.
        assert_eq!((book.file_key("heIIyy").as_str(), book.file_key("helIyy").as_str()), ("hellyy~he^i^iyy", "hellyy~hel^iyy"));
        assert_eq!(NameBook::with_names(&["heIIyy"]).file_key("heIIyy"), "hellyy");
        assert_eq!(NameBook::with_names(&["Anna_B", "AnnaB"]).file_key("Anna_B"), "annab~^anna%5f^b");

        // A book of this version's predecessors: "heIIyy" was confirmed, nothing marked. The
        // first exact read of it marks it, from then on "helIyy" is a character of its own.
        let mut book = NameBook::with_names(&["heIIyy"]);
        assert_eq!(book.classify_as("helIyy", true), Read::Known("heIIyy".into()), "may be an OCR name of earlier versions");
        book.saw_exact("heIIyy");
        assert_eq!(book.classify_as("helIyy", true), Read::New("helIyy".into()));
        assert!(book.confirm_as("helIyy", true));
        // The OCR name of earlier versions: never read exactly, so the exact read stands for it.
        let book = NameBook::with_names(&["This1sAFK!", "Bandito"]);
        assert_eq!(book.classify_as("ThisIsAFK!", true), Read::Known("This1sAFK!".into()));
    }

    #[test]
    fn plausible_names_only() {
        for n in ["-Bianca-", "ThatIsAFK!", "Brutalus_Maximus", "I-Loot-Everything", "JustSage", "Lisel Hexe", "Mr.X", "Knight2"] {
            assert!(names::plausible(n), "{n}");
        }
        for n in ["Goldpiggiës", "•sel_Hexe", "I-å%ot-Everything", "I-Loot-±verything", "&andito", "0'andito", "x", "I-Loot-Every&hiQÖ", " Bandito", "Bandito ", "Ba  ndito", "123", "a/b", "Name wird erkannt…", "abcdefghijklmnopqrstuvwx"] {
            assert!(!names::plausible(n), "{n}");
        }
    }

    #[test]
    fn a_removed_name_never_comes_back_by_itself() {
        let dir = std::env::temp_dir().join(format!("grindwatch_namen_rm_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut book = NameBook::open(&dir);
        assert!(book.confirm("Hungrige_Biess"));
        assert!(!book.confirm("Hungrige_Biess"), "already there");
        assert!(book.confirm("Bandito"));
        assert!(!book.confirm("Yandito"), "a variant of a confirmed name");
        assert!(!book.confirm("•sel_Hexe"), "no name");
        let v = book.version;
        assert!(book.remove("Hungrige_Biess"));
        assert!(book.version > v);
        assert_eq!(book.classify("Hungrige_Biess"), Read::Junk);
        assert_eq!(book.classify("Hungrige_Biesz"), Read::Junk);
        assert!(!book.confirm("Hungrige_Biess"));
        // Kept on disk.
        let back = NameBook::open(&dir);
        assert_eq!((back.names.clone(), back.removed.clone()), (vec!["Bandito".to_string()], vec!["Hungrige_Biess".to_string()]));
        assert!(book.restore("Hungrige_Biess"));
        assert_eq!(book.classify("Hungrige_Biess"), Read::Known("Hungrige_Biess".into()));
        assert_eq!(NameBook::open(&dir).names, vec!["Bandito".to_string(), "Hungrige_Biess".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_book_comes_from_the_logged_data() {
        crate::skip_without_fixtures!();
        let dir = data_dir("seed");
        let book = NameBook::seeded(&logged_secs(&dir));
        let mut want: Vec<String> = REAL.iter().map(|s| s.to_string()).collect();
        want.sort_by_key(|n| n.to_lowercase());
        assert_eq!(book.names, want, "his characters, none of the misreads");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tidying_the_user_files() {
        crate::skip_without_fixtures!();
        let dir = data_dir("tidy");
        let kills_before: BTreeMap<String, KillTotal> = read_json(&dir.join("kills-gesamt.json")).unwrap();
        let weight_before: WeightLog = read_json(&dir.join("gewicht-maps.json")).unwrap();
        let loot_before: LootLog = read_json(&dir.join("loot-maps.json")).unwrap();
        let (book, changes) = tidy(&dir);
        assert!(dir.join(FILE).exists());
        assert_eq!(book.names.len(), REAL.len());

        // Kills: the misreads joined the real names, with their time.
        let kills: BTreeMap<String, KillTotal> = read_json(&dir.join("kills-gesamt.json")).unwrap();
        let mut names: Vec<&str> = kills.keys().map(String::as_str).collect();
        names.sort_by_key(|n| n.to_lowercase());
        let mut want: Vec<&str> = REAL.iter().copied().chain(["Hungrige_Biess", "StilleFischer"]).collect();
        want.sort_by_key(|n| n.to_lowercase());
        assert_eq!(names, want);
        let sum = |names: &[&str], f: fn(&KillTotal) -> f64| names.iter().map(|n| f(&kills_before[*n])).sum::<f64>();
        let farm = ["I-Loot-Everything", "I-Loot-Ever thin", "I-Loot-Every&hiQÖ"];
        assert_eq!(kills["I-Loot-Everything"].kills as f64, sum(&farm, |k| k.kills as f64));
        assert_eq!(kills["I-Loot-Everything"].kills, 5894 + 81 + 95);
        assert!((kills["I-Loot-Everything"].secs - sum(&farm, |k| k.secs)).abs() < 1e-6);
        assert_eq!(kills["I-Loot-Everything"].party, 42116 + 313 + 303);
        let mafia = ["Bandito", "&andito", "0'andito", "Yandito"];
        assert!((kills["Bandito"].secs - sum(&mafia, |k| k.secs)).abs() < 1e-6);
        assert_eq!(kills["-Bianca-"].kills, 19637 + 1);
        assert!(kills["Lisel_Hexe"].secs > kills_before["Lisel_Hexe"].secs, "•sel_Hexe joined");
        assert_eq!(kills["Hungrige_Biess"], kills_before["Hungrige_Biess"], "may be real: untouched");
        assert_eq!(kills.values().map(|k| k.kills).sum::<u64>(), kills_before.values().map(|k| k.kills).sum::<u64>(), "no kill lost");

        // Weight: misread entries joined, map totals unchanged.
        let weight: WeightLog = read_json(&dir.join("gewicht-maps.json")).unwrap();
        assert_eq!(weight.maps, weight_before.maps);
        for gone in ["-Biancæ-", "FhatIsAFK!", "JustAutoHunü", "•sel_Hexe"] {
            assert!(!weight.chars.contains_key(gone), "{gone}");
        }
        let secs = |w: &WeightLog, n: &str| w.chars.get(n).map_or(0.0, |m| m.values().map(|s| s.secs).sum::<f64>());
        assert!((secs(&weight, "ThatIsAFK!") - secs(&weight_before, "ThatIsAFK!") - secs(&weight_before, "FhatIsAFK!")).abs() < 1e-6);
        assert!((secs(&weight, "JustAutoHunt") - secs(&weight_before, "JustAutoHunt") - secs(&weight_before, "JustAutoHunü")).abs() < 1e-6);
        assert_eq!(weight.bases, weight_before.bases, "all bases are under real names");

        // Loot: the same, Hungrige_Biess stays.
        let loot: LootLog = read_json(&dir.join("loot-maps.json")).unwrap();
        assert_eq!(loot.maps, loot_before.maps);
        assert!(!loot.chars.contains_key("JustAutoHunü"));
        assert!(loot.chars.contains_key("Hungrige_Biess"));
        assert!((loot.char_secs("JustAutoHunt") - loot_before.char_secs("JustAutoHunt") - loot_before.char_secs("JustAutoHunü")).abs() < 1e-6);
        assert_eq!(loot.totals, loot_before.totals, "the Zeny totals hold real names only");

        // Settings: the muted misread goes (it must not mute JustAutoHunt), the rest stays.
        let cfg = AppConfig::load(&dir.join("config.json"));
        assert_eq!(cfg.telegram.muted, vec!["StilleFischer".to_string()]);
        assert!(!cfg.telegram.is_muted("JustAutoHunt"));
        // The potions learnt with the old rules are learnt anew once (`migrate_pot_rules`).
        assert!(cfg.telegram.sp_pot_items.is_empty(), "{:?}", cfg.telegram.sp_pot_items);

        // Calculator: the misread's data fills the real name.
        let calc: BTreeMap<String, CharData> = read_json(&dir.join("rechner-chars.json")).unwrap();
        assert_eq!(calc.keys().collect::<Vec<_>>(), ["Goldpiggies", "Lisel_Hexe"]);
        assert_eq!(calc["Goldpiggies"].job_level, Some(50));

        // Every changed file is kept once as it was; the report says what happened.
        for f in ["kills-gesamt.json", "gewicht-maps.json", "loot-maps.json", "config.json", "rechner-chars.json"] {
            let b = dir.join(format!("{f}.{BACKUP_SUFFIX}"));
            assert_eq!(std::fs::read(&b).unwrap(), std::fs::read(fixture(f)).unwrap(), "{f}");
        }
        assert!(changes.contains(&Change { file: "kills-gesamt.json", name: "I-Loot-Ever thin".into(), into: Some("I-Loot-Everything".into()) }));
        assert!(changes.contains(&Change { file: "config.json", name: "JustAutoHunü".into(), into: None }), "removed, not moved");
        let report = std::fs::read_to_string(dir.join(REPORT)).unwrap();
        assert!(report.contains("„I-Loot-Every&hiQÖ“ zu „I-Loot-Everything“ zusammengeführt"), "{report}");

        // A second start changes nothing and keeps the first backups.
        let (again, more) = tidy(&dir);
        assert_eq!(again.names, book.names);
        assert!(more.is_empty(), "{more:?}");
        let b = dir.join(format!("kills-gesamt.json.{BACKUP_SUFFIX}"));
        assert_eq!(std::fs::read(&b).unwrap(), std::fs::read(fixture("kills-gesamt.json")).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_files_are_left_alone() {
        let dir = std::env::temp_dir().join(format!("grindwatch_namen_bad_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kills-gesamt.json"), b"{\"&andito\": kaputt").unwrap();
        let (book, changes) = tidy(&dir);
        assert!(book.names.is_empty() && changes.is_empty());
        assert_eq!(std::fs::read(dir.join("kills-gesamt.json")).unwrap(), b"{\"&andito\": kaputt");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
