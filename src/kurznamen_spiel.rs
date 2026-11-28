//! Short item names in the game client on this PC, by a click on the market page: the same as
//! `tools/kurznamen.py --anwenden` and `--zurueck`, in the tracker. The game draws every letter
//! of a name through Windows in every picture, and stores full of long names cost frame rate.
//!
//! - `System\iteminfo_enUS.lub` (Lua 5.1 bytecode, the English names of every item): each
//!   identified and unidentified name gets a short one ("[Costume] Black Witch Hat with Earflaps
//!   (Bound)" -> "C-BlakWitchHatEarf(B)"), unique among all names ([`shorten_all`]). Written while
//!   clients run; a client takes it at its next start, the running ones keep the names they have.
//! - `data\msgstringtable_ml.csv` in `data.grf`, English column: the star crumbs of forged
//!   weapons "Very Strong" … "Very Very Very Strong" -> "VS ", "VVS ", "VVVS ". The game holds
//!   data.grf locked while any client runs: that waits in the background until all are closed.
//!
//! Before anything is written the original is kept in `%APPDATA%\Grindwatch\kurznamen\`, and
//! `kurznamen.tsv` there tells the readers which short name is which item ([`crate::kurznamen`]).
//! Files and state are the tool's: either may shorten, the other puts the names back. Back to the
//! game's names, the list stays until data.grf is free once (no client runs then, so none shows a
//! short name any more): a client started before still has the short names and is read right.
//! Names in `voll-lassen.txt` there (one game name a line) keep their full name.
//!
//! A patch of the game brings back its own files and with them the full names. While the
//! tracker runs it watches both files ([`watch`]): a new item file of the game is shortened again
//! at once, without a click, and data.grf, changed by someone else since the stars were put, is
//! looked at (it can be read while clients run) and gets the stars again once it is free.
//!
//! The market page shows each item's short name ([`short_of`]), shortened or not.

use crate::lub::{self, Key, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

const NAME_KEYS: [&[u8]; 2] = [b"identifiedDisplayName", b"unidentifiedDisplayName"];
const MSGTABLE: &[u8] = b"data\\msgstringtable_ml.csv";
/// The star crumbs of a forged weapon (msgstringtable_ml.csv, column 2 = English): key, full,
/// short. The client glues the maker's name to them; the short form ends in a space, which no
/// character name starts with (see `market::forge_words`).
const STARS: [(&str, &str, &str); 3] = [
    ("MSI_ONE_STARPIECE", "Very Strong", "VS "),
    ("MSI_TWO_STARPIECE", "Very Very Strong", "VVS "),
    ("MSI_THREE_STARPIECE", "Very Very Very Strong", "VVVS "),
];
const EN_COLUMN: usize = 2;

fn key(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn sha(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------------------------
// Lua 5.1 bytecode, read and written back byte for byte (the client's .lub files: 32-bit size_t,
// little endian, 8-byte numbers). No checksums or offsets: strings carry their length, so a name
// may get shorter. (`crate::lub` follows such a file; this keeps every byte to write it again.)

const HEADER: [u8; 12] = [0x1b, b'L', b'u', b'a', 0x51, 0, 1, 4, 4, 4, 8, 0];

#[derive(Clone, Debug, PartialEq)]
enum Konst {
    Nil,
    Bool(u8),
    Num([u8; 8]),
    Str(Option<Vec<u8>>),
}

#[derive(Clone, Debug)]
struct Func {
    source: Option<Vec<u8>>,
    /// Line defined and last line defined, as they are.
    lines: [u8; 8],
    /// Upvalues, parameters, vararg, stack size.
    head: [u8; 4],
    code: Vec<u32>,
    k: Vec<Konst>,
    protos: Vec<Func>,
    lineinfo: Vec<u32>,
    locvars: Vec<(Option<Vec<u8>>, [u8; 8])>,
    upvalues: Vec<Option<Vec<u8>>>,
}

struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let s = self.p.checked_add(n).and_then(|e| self.b.get(self.p..e)).ok_or("lub endet zu früh")?;
        self.p += n;
        Ok(s)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn arr<const N: usize>(&mut self) -> Result<[u8; N], String> {
        Ok(self.take(N)?.try_into().unwrap())
    }

    /// A count of what follows, each at least `size` bytes: no more than the file can hold.
    fn count(&mut self, size: usize) -> Result<usize, String> {
        let n = self.u32()? as usize;
        match n.checked_mul(size) {
            Some(b) if b <= self.b.len() - self.p => Ok(n),
            _ => Err("lub mit unmöglicher Anzahl".into()),
        }
    }

    fn string(&mut self) -> Result<Option<Vec<u8>>, String> {
        let n = self.count(1)?;
        if n == 0 {
            return Ok(None);
        }
        let s = self.take(n)?;
        if s[n - 1] != 0 {
            return Err("lub-Text ohne sein Ende".into());
        }
        Ok(Some(s[..n - 1].to_vec()))
    }
}

fn read_func(r: &mut Rd, depth: u32) -> Result<Func, String> {
    if depth > 64 {
        return Err("lub zu tief verschachtelt".into());
    }
    let source = r.string()?;
    let lines = r.arr::<8>()?;
    let head = r.arr::<4>()?;
    let n = r.count(4)?;
    let code = r.take(n * 4)?.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let n = r.count(1)?;
    let mut k = Vec::with_capacity(n);
    for _ in 0..n {
        k.push(match r.take(1)?[0] {
            0 => Konst::Nil,
            1 => Konst::Bool(r.take(1)?[0]),
            3 => Konst::Num(r.arr::<8>()?),
            4 => Konst::Str(r.string()?),
            t => return Err(format!("lub-Konstante der Art {t}")),
        });
    }
    let n = r.count(1)?;
    let protos = (0..n).map(|_| read_func(r, depth + 1)).collect::<Result<Vec<_>, _>>()?;
    let n = r.count(4)?;
    let lineinfo = r.take(n * 4)?.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let n = r.count(1)?;
    let mut locvars = Vec::with_capacity(n);
    for _ in 0..n {
        locvars.push((r.string()?, r.arr::<8>()?));
    }
    let n = r.count(1)?;
    let upvalues = (0..n).map(|_| r.string()).collect::<Result<Vec<_>, _>>()?;
    Ok(Func { source, lines, head, code, k, protos, lineinfo, locvars, upvalues })
}

fn put_string(out: &mut Vec<u8>, s: &Option<Vec<u8>>) {
    match s {
        None => out.extend_from_slice(&0u32.to_le_bytes()),
        Some(s) => {
            out.extend_from_slice(&(s.len() as u32 + 1).to_le_bytes());
            out.extend_from_slice(s);
            out.push(0);
        }
    }
}

fn write_func(f: &Func, out: &mut Vec<u8>) {
    put_string(out, &f.source);
    out.extend_from_slice(&f.lines);
    out.extend_from_slice(&f.head);
    out.extend_from_slice(&(f.code.len() as u32).to_le_bytes());
    for i in &f.code {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out.extend_from_slice(&(f.k.len() as u32).to_le_bytes());
    for k in &f.k {
        match k {
            Konst::Nil => out.push(0),
            Konst::Bool(b) => out.extend_from_slice(&[1, *b]),
            Konst::Num(n) => {
                out.push(3);
                out.extend_from_slice(n);
            }
            Konst::Str(s) => {
                out.push(4);
                put_string(out, s);
            }
        }
    }
    out.extend_from_slice(&(f.protos.len() as u32).to_le_bytes());
    for p in &f.protos {
        write_func(p, out);
    }
    out.extend_from_slice(&(f.lineinfo.len() as u32).to_le_bytes());
    for l in &f.lineinfo {
        out.extend_from_slice(&l.to_le_bytes());
    }
    out.extend_from_slice(&(f.locvars.len() as u32).to_le_bytes());
    for (name, range) in &f.locvars {
        put_string(out, name);
        out.extend_from_slice(range);
    }
    out.extend_from_slice(&(f.upvalues.len() as u32).to_le_bytes());
    for u in &f.upvalues {
        put_string(out, u);
    }
}

fn load_lub(data: &[u8]) -> Result<Func, String> {
    if !data.starts_with(&HEADER) {
        return Err("keine Lua-5.1-Datei der Art des Clients".into());
    }
    let mut r = Rd { b: data, p: HEADER.len() };
    let f = read_func(&mut r, 0)?;
    if r.p != data.len() {
        return Err(format!("lub hat {} Bytes nach ihrer Funktion", data.len() - r.p));
    }
    Ok(f)
}

fn dump_lub(f: &Func) -> Vec<u8> {
    let mut out = HEADER.to_vec();
    write_func(f, &mut out);
    out
}

// Lua 5.1 opcodes this needs: which read a constant (Bx or RK operands) and which write R(A).
const LOADK: u32 = 1;
const GETGLOBAL: u32 = 5;
const GETTABLE: u32 = 6;
const SETGLOBAL: u32 = 7;
const SETTABLE: u32 = 9;
const NEWTABLE: u32 = 10;
const RETURN: u32 = 30;
const SETLIST: u32 = 34;
const RK_B: [u32; 10] = [9, 12, 13, 14, 15, 16, 17, 23, 24, 25];
const RK_C: [u32; 12] = [6, 9, 11, 12, 13, 14, 15, 16, 17, 23, 24, 25];
const STRAIGHT: [u32; 9] = [0, LOADK, GETGLOBAL, GETTABLE, SETGLOBAL, SETTABLE, NEWTABLE, SETLIST, RETURN];

/// Where a display name is set from a constant: the LOADK that puts it in a register, or the
/// SETTABLE that takes it directly.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Site {
    LoadK(usize),
    Rk(usize),
}

/// The display names a function sets: per constant index (in the order first set), the
/// instructions that set a name from it, and how often each constant is used in all. Only for
/// straight table-building code (the item table); anything else is an error.
#[allow(clippy::type_complexity)]
fn name_uses(f: &Func) -> Result<(Vec<(usize, Vec<Site>)>, HashMap<usize, usize>), String> {
    let keys: HashSet<usize> = f.k.iter().enumerate().filter(|(_, k)| matches!(k, Konst::Str(Some(v)) if NAME_KEYS.contains(&v.as_slice()))).map(|(i, _)| i).collect();
    let mut used: HashMap<usize, usize> = HashMap::new();
    let mut names: Vec<(usize, Vec<Site>)> = Vec::new();
    let mut at: HashMap<usize, usize> = HashMap::new();
    if keys.is_empty() {
        return Ok((names, used));
    }
    let mut site = |k: usize, s: Site, names: &mut Vec<(usize, Vec<Site>)>| {
        let i = *at.entry(k).or_insert_with(|| {
            names.push((k, Vec::new()));
            names.len() - 1
        });
        names[i].1.push(s);
    };
    // Register -> pc of the LOADK that put a constant there.
    let mut loaded: HashMap<u32, usize> = HashMap::new();
    let code = &f.code;
    let mut pc = 0;
    while pc < code.len() {
        let ins = code[pc];
        let (op, a, c, b, bx) = (ins & 0x3f, (ins >> 6) & 0xff, (ins >> 14) & 0x1ff, (ins >> 23) & 0x1ff, (ins >> 14) as usize);
        if !STRAIGHT.contains(&op) {
            return Err(format!("Item-Tabelle mit Opcode {op} bei {pc}: kein reiner Tabellen-Code"));
        }
        if [LOADK, GETGLOBAL, SETGLOBAL].contains(&op) {
            *used.entry(bx).or_default() += 1;
        }
        if RK_B.contains(&op) && b >= 256 {
            *used.entry(b as usize - 256).or_default() += 1;
        }
        if RK_C.contains(&op) && c >= 256 {
            *used.entry(c as usize - 256).or_default() += 1;
        }
        if op == SETTABLE && b >= 256 && keys.contains(&(b as usize - 256)) {
            if c >= 256 {
                site(c as usize - 256, Site::Rk(pc), &mut names);
            } else if let Some(&l) = loaded.get(&c) {
                site((code[l] >> 14) as usize, Site::LoadK(l), &mut names);
            }
        }
        // What the instruction writes into R(A).
        if op == LOADK {
            loaded.insert(a, pc);
        } else if [0, GETGLOBAL, GETTABLE, NEWTABLE].contains(&op) {
            loaded.remove(&a);
        }
        if op == SETLIST && c == 0 {
            pc += 1; // the next word is SETLIST's count, no instruction
        }
        pc += 1;
    }
    Ok((names, used))
}

/// Puts `short[name]` in place of every display name of the function tree `f`. A constant used
/// for names only is changed where it is; one also used otherwise (a name that is a line of some
/// item's description too) gets a new constant for the names. Returns (names changed, constants
/// added).
fn rename(f: &mut Func, short: &HashMap<Vec<u8>, Vec<u8>>) -> Result<(usize, usize), String> {
    let (mut changed, mut added) = (0, 0);
    for p in &mut f.protos {
        let (c, a) = rename(p, short)?;
        changed += c;
        added += a;
    }
    let (names, used) = name_uses(f)?;
    let mut fresh: HashMap<Vec<u8>, usize> = HashMap::new();
    for (k, sites) in names {
        let Some(Konst::Str(Some(old))) = f.k.get(k).cloned() else { continue };
        let Some(new) = short.get(&old).filter(|n| **n != old).cloned() else { continue };
        if used.get(&k).copied().unwrap_or(0) == sites.len() {
            f.k[k] = Konst::Str(Some(new));
            changed += sites.len();
            continue;
        }
        for s in sites {
            let Site::LoadK(pc) = s else {
                return Err(format!("Name {:?} wird geteilt und direkt gesetzt", lub::text(&old)));
            };
            let j = match fresh.get(&new) {
                Some(&j) => j,
                None => {
                    f.k.push(Konst::Str(Some(new.clone())));
                    added += 1;
                    fresh.insert(new.clone(), f.k.len() - 1);
                    f.k.len() - 1
                }
            };
            if j > 0x3ffff {
                return Err("zu viele Konstanten".into());
            }
            f.code[pc] = (f.code[pc] & 0x3fff) | ((j as u32) << 14);
            changed += 1;
        }
    }
    Ok((changed, added))
}

// ---------------------------------------------------------------------------------------------
// The short names (the rules of tools/kurznamen.py, which the user chose 22.11.2026: "so kürzen,
// dass man es versteht")

fn tags() -> &'static HashMap<&'static str, &'static str> {
    static T: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    T.get_or_init(|| [("Costume", "C"), ("Event", "E"), ("GetPoring", "GP")].into_iter().collect())
}

/// Words written shorter than the general rule would: the ones the game uses most, each in a
/// form players know or read at once.
fn words() -> &'static HashMap<&'static str, &'static str> {
    static W: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    W.get_or_init(|| {
        [
            ("potion", "Pot"), ("yggdrasil", "Ygg"), ("refinement", "Ref"), ("package", "Pkg"), ("subjugation", "Subj"),
            ("enchantment", "Ench"), ("enchant", "Ench"), ("garment", "Garm"), ("weapon", "Wpn"), ("accessory", "Acc"),
            ("guarantee", "Guar"), ("achievement", "Achv"), ("celebration", "Celeb"), ("selection", "Sel"),
            ("advanced", "Adv"), ("premium", "Prem"), ("special", "Spec"), ("standard", "Std"), ("deluxe", "Dlx"),
            ("fragment", "Frag"), ("scroll", "Scrl"), ("costume", "Cos"), ("bound", "B"), ("middle", "Mid"),
            ("lower", "Low"), ("upper", "Up"), ("level", "Lv"), ("reward", "Rwd"), ("guild", "Gld"), ("device", "Dev"),
            ("black", "Blak"), ("white", "Whte"), ("green", "Gren"), ("yellow", "Yelo"), ("brown", "Brwn"),
            ("purple", "Purp"), ("golden", "Gold"), ("silver", "Silv"), ("essence", "Ess"), ("ticket", "Tkt"),
            ("knight", "Knght"),
            ("armor", "Armr"), ("battle", "Btl"), ("token", "Tok"), ("grade", "Gr"), ("event", "Evt"), ("first", "1st"),
            ("second", "2nd"), ("third", "3rd"), ("resist", "Res"), ("blessing", "Bless"), ("drooping", "Droop"),
            ("account", "Acct"), ("tolerance", "Tol"), ("footprint", "Foot"), ("coupon", "Cpn"), ("master", "Mstr"),
            ("exchange", "Exch"), ("stone", "Ston"), ("arrow", "Arw"), ("shoulder", "Shlder"), ("elemental", "Elem"),
            ("converter", "Conv"), ("experience", "Exp"), ("attack", "Atk"), ("defense", "Def"), ("magical", "Mag"),
        ]
        .into_iter()
        .collect()
    })
}

const FILLERS: [&str; 11] = ["of", "the", "with", "and", "in", "a", "an", "for", "to", "on", "from"];
/// How far each level shortens: letters a long word keeps, drop fillers, words glued. Past the
/// last: the name itself.
const LEVELS: [(usize, bool, bool); 3] = [(4, true, true), (6, false, true), (0, false, false)];

fn re(pattern: &'static str, cell: &'static OnceLock<regex::Regex>) -> &'static regex::Regex {
    cell.get_or_init(|| regex::Regex::new(pattern).unwrap())
}

fn token_re() -> &'static regex::Regex {
    static R: OnceLock<regex::Regex> = OnceLock::new();
    re(r"[^\W\d_](?:[^\W\d_]|['’])*|\d+(?:[.,]\d+)*[^\W_]*|\S", &R)
}

/// Upper case as Python's `str.isupper`: a cased letter at least, none in lower case.
fn is_upper(s: &str) -> bool {
    s.chars().any(|c| c.is_uppercase() || c.is_lowercase()) && !s.chars().any(char::is_lowercase)
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn short_word(w: &str, keep: usize) -> String {
    let base = w.strip_suffix("'s").or_else(|| w.strip_suffix("’s")).unwrap_or(w);
    let base: String = base.chars().filter(|&c| c != '\'' && c != '’').collect();
    if base.is_empty() {
        return String::new();
    }
    if is_upper(&base) && base.chars().count() <= 4 {
        return base;
    }
    if let Some(hit) = words().get(base.to_lowercase().as_str()) {
        return hit.to_string();
    }
    let base: String = if base.chars().count() > 5 { base.chars().take(keep).collect() } else { base };
    capital(&base)
}

#[derive(Clone, Copy, PartialEq)]
enum Tok {
    Word,
    Num,
    Sign,
}

fn short_body(text: &str, level: usize) -> String {
    let (keep, drop, _) = LEVELS[level];
    let tokens: Vec<&str> = token_re().find_iter(text).map(|m| m.as_str()).collect();
    let first = |t: &str| t.chars().next().unwrap_or(' ');
    let last_word = tokens.iter().rposition(|t| first(t).is_alphabetic());
    let mut out: Vec<(Tok, String)> = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        let c = first(t);
        if c.is_alphabetic() {
            if drop && FILLERS.contains(t) {
                continue;
            }
            let lower = t.to_lowercase();
            if Some(i) == last_word && i > 0 && lower == "card" {
                out.push((Tok::Word, "C".into()));
            } else if (lower == "day" || lower == "days") && out.last().is_some_and(|(k, _)| *k == Tok::Num) {
                out.push((Tok::Word, "D".into()));
            } else {
                out.push((Tok::Word, short_word(t, keep)));
            }
        } else if c.is_numeric() {
            out.push((Tok::Num, t.to_string()));
        } else {
            out.push((Tok::Sign, t.to_string()));
        }
    }
    let mut s = String::new();
    let mut prev = None;
    for (kind, t) in out {
        if t.is_empty() {
            continue;
        }
        // Two numbers keep a space between them ("10 20"), else everything is glued.
        if prev == Some(Tok::Num) && kind == Tok::Num {
            s.push(' ');
        }
        s += &t;
        prev = Some(kind);
    }
    s
}

fn short_tag(tag: &str) -> String {
    if let Some(t) = tags().get(tag) {
        return format!("{t}-");
    }
    static R: OnceLock<regex::Regex> = OnceLock::new();
    let words: Vec<&str> = re(r"[^\W_]+", &R).find_iter(tag).map(|m| m.as_str()).collect();
    if words.len() > 1 {
        return words.iter().map(|w| capital(&w.chars().take(1).collect::<String>())).collect::<String>() + "-";
    }
    words.first().map_or(String::new(), |w| w.chars().take(4).collect::<String>() + "-")
}

/// `name` shortened at `level` (0 shortest; past the last level: the name itself).
fn short_name(name: &str, level: usize) -> String {
    if level >= LEVELS.len() {
        return name.to_string();
    }
    let mut text = name.trim();
    let mut tag = String::new();
    static TAG: OnceLock<regex::Regex> = OnceLock::new();
    if let Some(c) = re(r"^\[([^\]]+)\]\s*", &TAG).captures(text) {
        tag = short_tag(&c[1]);
        text = &text[c[0].len()..];
    }
    if !LEVELS[level].2 {
        // Last level: the game's words, only the tag and "(Bound)" shorter.
        let body = text.replace("(Bound)", "(B)");
        return if tag.is_empty() { body } else { (tag + &body).trim().to_string() };
    }
    // A group in brackets ("(Bound)", "(Mid Grade)") is shortened on its own.
    static GROUP: OnceLock<regex::Regex> = OnceLock::new();
    let mut body = String::new();
    let mut from = 0;
    for m in re(r"\([^)]*\)", &GROUP).find_iter(text) {
        body += &short_body(&text[from..m.start()], level);
        body += &format!("({})", short_body(&text[m.start() + 1..m.end() - 1], level));
        from = m.end();
    }
    body += &short_body(&text[from..], level);
    tag + &body
}

fn letters(s: &str) -> usize {
    s.chars().filter(|c| c.is_alphanumeric()).count()
}

/// A short name for each of `names`, as {name: short}; a name kept as it is maps to itself, so
/// does each in `keep_full` (game names' keys). Two names the tracker keys alike are one item to
/// it, so one short name serves both. A short name is never what the tracker keys another item
/// as, nor another item's short name, and has four letters or digits at least: a name whose
/// short form would clash takes the next longer level ([`LEVELS`]), at last its own name.
pub fn shorten_all(names: &BTreeSet<String>, keep_full: &HashSet<String>) -> BTreeMap<String, String> {
    let keys: HashSet<String> = names.iter().map(|n| key(n)).collect();
    let mut level: HashMap<&str, usize> = names.iter().map(|n| (n.as_str(), if keep_full.contains(&key(n)) { LEVELS.len() } else { 0 })).collect();
    loop {
        let short: BTreeMap<String, String> = names.iter().map(|n| (n.clone(), short_name(n, level[n.as_str()]))).collect();
        let mut by_key: HashMap<String, HashSet<String>> = HashMap::new();
        for (n, s) in &short {
            by_key.entry(key(s)).or_default().insert(key(n));
        }
        let mut bump = Vec::new();
        for (n, s) in &short {
            if level[n.as_str()] >= LEVELS.len() {
                continue;
            }
            let (ks, kn) = (key(s), key(n));
            // Shares its key with another item's short name or full name, or too short to tell.
            let other_item = by_key[&ks].iter().any(|k| *k != kn) || (keys.contains(&ks) && ks != kn);
            if other_item || letters(s) < letters(n).min(4) || ks.is_empty() {
                bump.push(n.as_str());
            }
        }
        if bump.is_empty() {
            return short;
        }
        for n in bump {
            *level.get_mut(n).unwrap() += 1;
        }
    }
}

/// The display names of a client's item table (`tbl_string`), each once.
fn display_names(tbl: &lub::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (_, v) in tbl.iter() {
        let Some(item) = v.as_table() else { continue };
        for f in NAME_KEYS {
            if let Some(Value::Str(b)) = item.get(&Key::Str(f.to_vec())) {
                if let Ok(n) = std::str::from_utf8(b) {
                    if !n.trim().is_empty() {
                        out.insert(n.to_string());
                    }
                }
            }
        }
    }
    out
}

/// Whether a client item file holds short names (of this or the tool, its state lost): the
/// game's has some thousand "[Costume]" names, a short one none.
fn looks_short(data: &[u8]) -> bool {
    data.windows(9).filter(|w| *w == b"[Costume]").count() < 50
}

/// The item table of a client item file.
fn item_table(globals: &HashMap<String, Value>) -> Result<&lub::Table, String> {
    globals.get("tbl_string").and_then(Value::as_table).ok_or_else(|| "Item-Datei ohne tbl_string".to_string())
}

struct Shortened {
    lub: Vec<u8>,
    short: BTreeMap<String, String>,
}

/// The short bytecode and {name: short} for the client's original item file, checked: read back,
/// every item is as before but its two display names, and every other global is as it was.
fn shortened(original: &[u8], keep_full: &HashSet<String>) -> Result<Shortened, String> {
    if looks_short(original) {
        return Err("iteminfo_enUS.lub hat schon kurze Namen".into());
    }
    let before = lub::globals(original).ok_or("keine Lua-Datei der Art des Clients")?;
    let tbl = item_table(&before)?;
    let names = display_names(tbl);
    if names.is_empty() {
        return Err("keine Itemnamen in der Datei".into());
    }
    let short = shorten_all(&names, keep_full);
    let mut f = load_lub(original)?;
    if dump_lub(&f) != original {
        return Err("lub nicht Byte für Byte wieder geschrieben".into());
    }
    let by_bytes: HashMap<Vec<u8>, Vec<u8>> = short.iter().filter(|(n, s)| n != s).map(|(n, s)| (n.as_bytes().to_vec(), s.as_bytes().to_vec())).collect();
    rename(&mut f, &by_bytes)?;
    let new = dump_lub(&f);
    let after = lub::globals(&new).ok_or("gekürzte Datei nicht lesbar")?;
    if after.len() != before.len() || before.iter().any(|(k, v)| k != "tbl_string" && after.get(k) != Some(v)) {
        return Err("andere Werte der Datei nach dem Kürzen anders".into());
    }
    let tbl2 = item_table(&after)?;
    if tbl.len() != tbl2.len() {
        return Err("andere Items nach dem Kürzen".into());
    }
    for (id, v) in tbl.iter() {
        let w = tbl2.get(id).ok_or("ein Item fehlt nach dem Kürzen")?;
        let (Some(a), Some(b)) = (v.as_table(), w.as_table()) else {
            if v != w {
                return Err(format!("Item {id:?} nach dem Kürzen anders"));
            }
            continue;
        };
        if a.len() != b.len() {
            return Err(format!("Item {id:?}: andere Felder nach dem Kürzen"));
        }
        for (field, want) in a.iter() {
            let name_field = matches!(field, Key::Str(f) if NAME_KEYS.contains(&f.as_slice()));
            let want = match want {
                Value::Str(n) if name_field => match std::str::from_utf8(n).ok().and_then(|n| short.get(n)) {
                    Some(s) => Value::Str(s.as_bytes().to_vec()),
                    None => want.clone(),
                },
                _ => want.clone(),
            };
            if b.get(field) != Some(&want) {
                return Err(format!("Item {id:?} Feld {field:?} nach dem Kürzen anders"));
            }
        }
    }
    Ok(Shortened { lub: new, short })
}

// ---------------------------------------------------------------------------------------------
// data.grf (version 0x300 "Event Horizon", as this client has it): one file replaced by
// appending its new contents and a new file table at the end and pointing the header at the
// table. Nothing that was there is overwritten except the table's 8-byte offset in the header.

const GRF_HEAD: u64 = 46;

#[derive(Clone, Debug, PartialEq)]
struct GrfEntry {
    name: Vec<u8>,
    csize: u32,
    csize_aligned: u32,
    size: u32,
    flags: u8,
    offset: u64,
}

fn inflate(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).read_to_end(&mut out).map_err(|e| format!("zlib: {e}"))?;
    Ok(out)
}

fn deflate(data: &[u8], level: u32) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(level));
    z.write_all(data).expect("in memory");
    z.finish().expect("in memory")
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

fn grf_read_table(f: &mut File) -> Result<(u64, [u8; 4], Vec<GrfEntry>), String> {
    let mut h = [0u8; GRF_HEAD as usize];
    f.seek(SeekFrom::Start(0)).map_err(io)?;
    f.read_exact(&mut h).map_err(io)?;
    if &h[..13] != b"Event Horizon" || u32::from_le_bytes(h[42..46].try_into().unwrap()) != 0x300 {
        return Err("data.grf einer anderen Version".into());
    }
    let toff = u64::from_le_bytes(h[30..38].try_into().unwrap());
    f.seek(SeekFrom::Start(GRF_HEAD + toff)).map_err(io)?;
    let mut pre = [0u8; 4];
    let mut sizes = [0u8; 8];
    f.read_exact(&mut pre).map_err(io)?;
    f.read_exact(&mut sizes).map_err(io)?;
    let (csize, size) = (u32::from_le_bytes(sizes[..4].try_into().unwrap()), u32::from_le_bytes(sizes[4..].try_into().unwrap()));
    if csize > 1 << 30 {
        return Err("Dateitabelle der data.grf unlesbar".into());
    }
    let mut packed = vec![0u8; csize as usize];
    f.read_exact(&mut packed).map_err(io)?;
    let tbl = inflate(&packed)?;
    if tbl.len() != size as usize {
        return Err("Dateitabelle der data.grf unlesbar".into());
    }
    let mut entries = Vec::new();
    let mut p = 0;
    while p < tbl.len() {
        let e = tbl[p..].iter().position(|&b| b == 0).map(|i| p + i).ok_or("Dateitabelle der data.grf unlesbar")?;
        let rest = tbl.get(e + 1..e + 22).ok_or("Dateitabelle der data.grf unlesbar")?;
        let u = |i: usize| u32::from_le_bytes(rest[i..i + 4].try_into().unwrap());
        entries.push(GrfEntry { name: tbl[p..e].to_vec(), csize: u(0), csize_aligned: u(4), size: u(8), flags: rest[12], offset: u64::from_le_bytes(rest[13..21].try_into().unwrap()) });
        p = e + 22;
    }
    Ok((toff, pre, entries))
}

fn grf_find(entries: &[GrfEntry], name: &[u8]) -> Result<usize, String> {
    entries.iter().position(|e| e.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("{} nicht in der data.grf", lub::text(name)))
}

fn grf_get(f: &mut File, entries: &[GrfEntry], name: &[u8]) -> Result<Vec<u8>, String> {
    let e = &entries[grf_find(entries, name)?];
    if e.flags & 6 != 0 || e.flags & 1 == 0 || e.csize > e.csize_aligned || e.csize_aligned > 1 << 30 {
        return Err(format!("{} ist in der data.grf verschlüsselt", lub::text(name)));
    }
    f.seek(SeekFrom::Start(GRF_HEAD + e.offset)).map_err(io)?;
    let mut packed = vec![0u8; e.csize_aligned as usize];
    f.read_exact(&mut packed).map_err(io)?;
    inflate(&packed[..e.csize as usize])
}

fn set_table_offset(f: &mut File, toff: u64) -> Result<(), String> {
    f.seek(SeekFrom::Start(30)).map_err(io)?;
    f.write_all(&toff.to_le_bytes()).map_err(io)?;
    f.flush().map_err(io)?;
    f.sync_all().map_err(io)
}

/// What replacing a file appends to data.grf, worked out before data.grf is opened for writing:
/// it is held for writing only as long as the writing takes, since a client starting meanwhile
/// could not open it.
struct GrfPut {
    /// The length of data.grf and the offset of its table this was worked out for.
    end: u64,
    old_toff: u64,
    /// The packed file and the new table after it, and the new table's offset.
    tail: Vec<u8>,
    toff: u64,
    entries: usize,
}

/// `name` replaced with `content` in a data.grf of length `end` whose table at `old_toff` holds
/// `entries` (its entry of `name` is changed to the new place).
fn grf_prepare(end: u64, old_toff: u64, entries: &mut [GrfEntry], pre: [u8; 4], name: &[u8], content: &[u8]) -> Result<GrfPut, String> {
    let i = grf_find(entries, name)?;
    let packed = deflate(content, 9);
    let e = &mut entries[i];
    (e.csize, e.csize_aligned, e.size, e.flags, e.offset) = (packed.len() as u32, packed.len() as u32, content.len() as u32, 1, end - GRF_HEAD);
    let mut tbl = Vec::new();
    for e in entries.iter() {
        tbl.extend_from_slice(&e.name);
        tbl.push(0);
        for v in [e.csize, e.csize_aligned, e.size] {
            tbl.extend_from_slice(&v.to_le_bytes());
        }
        tbl.push(e.flags);
        tbl.extend_from_slice(&e.offset.to_le_bytes());
    }
    let ctbl = deflate(&tbl, 6);
    let toff = end + packed.len() as u64 - GRF_HEAD;
    let mut tail = packed;
    tail.extend_from_slice(&pre);
    tail.extend_from_slice(&(ctbl.len() as u32).to_le_bytes());
    tail.extend_from_slice(&(tbl.len() as u32).to_le_bytes());
    tail.extend_from_slice(&ctbl);
    Ok(GrfPut { end, old_toff, tail, toff, entries: entries.len() })
}

/// Writes `put` into the open (read and write) data.grf `f`, then reads the table and `name`
/// (`content`) back; anything amiss puts the header back on the old table. `Ok(false)`: data.grf
/// is no longer the file `put` was worked out for (the patcher wrote it meanwhile), nothing was
/// written.
fn grf_commit(f: &mut File, put: &GrfPut, name: &[u8], content: &[u8]) -> Result<bool, String> {
    let mut h = [0u8; GRF_HEAD as usize];
    f.seek(SeekFrom::Start(0)).map_err(io)?;
    f.read_exact(&mut h).map_err(io)?;
    let end = f.seek(SeekFrom::End(0)).map_err(io)?;
    if end != put.end || u64::from_le_bytes(h[30..38].try_into().unwrap()) != put.old_toff {
        return Ok(false);
    }
    f.write_all(&put.tail).map_err(io)?;
    f.flush().map_err(io)?;
    f.sync_all().map_err(io)?;
    // Only now the header points at the new table: stopped before this, the file is as it was.
    set_table_offset(f, put.toff)?;
    let ok = grf_read_table(f).ok().is_some_and(|(_, _, back)| back.len() == put.entries && grf_get(f, &back, name).ok().as_deref() == Some(content));
    if !ok {
        set_table_offset(f, put.old_toff)?;
        return Err("data.grf nach dem Schreiben nicht wie gewollt: alte Tabelle zurück".into());
    }
    Ok(true)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { B64[(n >> (18 - 6 * i) & 63) as usize] } else { b'=' });
        }
    }
    out
}

fn b64_decode(s: &[u8]) -> Option<Vec<u8>> {
    let s = s.strip_suffix(b"==").or_else(|| s.strip_suffix(b"=")).unwrap_or(s);
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in s {
        acc = acc << 6 | B64.iter().position(|&b| b == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// The key of a line of msgstringtable_ml.csv (base64 in its first field).
fn line_key(fields: &[&[u8]]) -> Option<String> {
    String::from_utf8(b64_decode(fields.first()?)?).ok()
}

/// msgstringtable_ml.csv with the English star crumbs short or full.
fn with_stars(csv: &[u8], short: bool) -> Result<Vec<u8>, String> {
    let mut lines: Vec<Vec<u8>> = csv.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
    let mut done = 0;
    for line in &mut lines {
        let cr = line.ends_with(b"\r");
        let body = &line[..line.len() - cr as usize];
        let mut fields: Vec<Vec<u8>> = body.split(|&b| b == b',').map(<[u8]>::to_vec).collect();
        let Some(k) = line_key(&fields.iter().map(Vec::as_slice).collect::<Vec<_>>()) else { continue };
        for (skey, full, sh) in STARS {
            if k == skey && fields.len() > EN_COLUMN {
                fields[EN_COLUMN] = b64_encode(if short { sh } else { full }.as_bytes());
                let mut new = fields.join(&b","[..]);
                if cr {
                    new.push(b'\r');
                }
                *line = new;
                done += 1;
                break;
            }
        }
    }
    if done != STARS.len() {
        return Err(format!("Sterne-Texte nicht in msgstringtable_ml.csv ({done})"));
    }
    Ok(lines.join(&b"\n"[..]))
}

/// The English star crumb texts the table holds, by key.
fn stars_now(csv: &[u8]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in csv.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let fields: Vec<&[u8]> = line.split(|&b| b == b',').collect();
        let Some(k) = line_key(&fields) else { continue };
        if STARS.iter().any(|s| s.0 == k) {
            if let Some(t) = fields.get(EN_COLUMN).and_then(|f| b64_decode(f)).and_then(|t| String::from_utf8(t).ok()) {
                out.insert(k, t);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Files and state: in the data folder's `kurznamen\`, as tools/kurznamen.py keeps them
// (`zustand.json`: iteminfo_original, iteminfo_short, grf_tabelle_vorher, grf_short; Grindwatch
// adds `ziel_kurz`, what was clicked last, and `grf_stempel`, data.grf as the stars were put or
// last looked at: [`file_stamp`]).

/// Where the game's files and the kept ones are.
#[derive(Clone, Debug)]
struct Places {
    game: PathBuf,
    keep: PathBuf,
}

impl Places {
    fn iteminfo(&self) -> PathBuf {
        self.game.join("System").join("iteminfo_enUS.lub")
    }

    fn kept_iteminfo(&self) -> PathBuf {
        self.keep.join("iteminfo_enUS.lub")
    }

    fn mapping(&self) -> PathBuf {
        self.keep.join("kurznamen.tsv")
    }

    fn grf(&self) -> PathBuf {
        self.game.join("data.grf")
    }
}

type State = serde_json::Map<String, serde_json::Value>;

fn load_state(p: &Places) -> State {
    std::fs::read_to_string(p.keep.join("zustand.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_state(p: &Places, st: &State) -> Result<(), String> {
    std::fs::create_dir_all(&p.keep).map_err(io)?;
    let text = serde_json::to_string_pretty(st).map_err(|e| e.to_string())?;
    write_atomic(&p.keep.join("zustand.json"), text.as_bytes())
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".kurznamen-tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data).map_err(io)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(e)
    })
}

fn st_str<'a>(st: &'a State, k: &str) -> Option<&'a str> {
    st.get(k).and_then(|v| v.as_str())
}

fn st_bool(st: &State, k: &str) -> Option<bool> {
    st.get(k).and_then(|v| v.as_bool())
}

/// The client's item file in `game_dir` as the game has it: the file itself, or, while it holds
/// Grindwatch's short names, the original Grindwatch kept of it (only the names differ, so the
/// descriptions are the same and every item has the game's name). The kept original is looked for
/// in the data folder and in the installed tracker's own (`%APPDATA%\Grindwatch`): a test run or a
/// tracker with a data folder of its own (`GRINDWATCH_HOME`) reads the client of this PC as the
/// game has it too. It is taken only for exactly the short file it was kept for.
pub fn games_item_file(game_dir: &Path) -> Option<Vec<u8>> {
    let mut keeps = vec![crate::config::data_dir().join("kurznamen")];
    if let Some(a) = std::env::var_os("APPDATA").filter(|a| !a.is_empty()) {
        let own = PathBuf::from(a).join("Grindwatch").join("kurznamen");
        if !keeps.contains(&own) {
            keeps.push(own);
        }
    }
    games_item_file_with(game_dir, keeps)
}

fn games_item_file_with(game_dir: &Path, keeps: Vec<PathBuf>) -> Option<Vec<u8>> {
    let live = std::fs::read(game_dir.join("System").join("iteminfo_enUS.lub")).ok()?;
    let live_sha = sha(&live);
    for keep in keeps {
        let p = Places { game: game_dir.to_path_buf(), keep };
        let st = load_state(&p);
        if st_str(&st, "iteminfo_short") != Some(live_sha.as_str()) {
            continue;
        }
        if let Ok(kept) = std::fs::read(p.kept_iteminfo()) {
            if st_str(&st, "iteminfo_original").is_none_or(|o| o == sha(&kept)) {
                return Some(kept);
            }
        }
    }
    Some(live)
}

/// The names that keep their full name (`voll-lassen.txt`: a game name a line, "#" a remark), by
/// key.
fn keep_full(p: &Places) -> HashSet<String> {
    let text = std::fs::read_to_string(p.keep.join("voll-lassen.txt")).unwrap_or_default();
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(key).collect()
}

/// kurznamen.tsv for the readers: short name, tab, the game's name.
fn write_mapping(p: &Places, short: &BTreeMap<String, String>) -> Result<(), String> {
    std::fs::create_dir_all(&p.keep).map_err(io)?;
    let mut rows: Vec<(&String, &String)> = short.iter().filter(|(n, s)| n != s).collect();
    rows.sort_by_key(|(n, _)| n.to_lowercase());
    let mut text = String::from("# Kurznamen dieses PCs (Grindwatch, tools/kurznamen.py): Kurzname, Tab, Name des Spiels\n");
    for (full, s) in rows {
        text += &format!("{s}\t{full}\n");
    }
    write_atomic(&p.mapping(), text.as_bytes())
}

/// How the client's item file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    /// No client on this PC (no `System\iteminfo_enUS.lub` in a game folder).
    Missing,
    /// The game's names.
    Original,
    /// The short names of Grindwatch or the tool.
    Short,
    /// Short names, but not of Grindwatch or the tool: left as they are.
    Foreign,
}

fn client_of(p: &Places) -> (Client, Option<Vec<u8>>) {
    let Ok(live) = std::fs::read(p.iteminfo()) else { return (Client::Missing, None) };
    let st = load_state(p);
    if st_str(&st, "iteminfo_short") == Some(sha(&live).as_str()) {
        return (Client::Short, Some(live));
    }
    if looks_short(&live) {
        return (Client::Foreign, Some(live));
    }
    (Client::Original, Some(live))
}

/// Why a click changed nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The client's item file has short names that are not of Grindwatch or the tool.
    Foreign,
    /// A file could not be read or written (Windows' reason).
    Io(String),
    /// The shortened file did not read back as it must; nothing was written.
    Check(String),
}

/// The client gets the short names (the tool's `--anwenden`, without the stars: [`stars`]).
/// The number of names shortened.
fn apply(p: &Places) -> Result<usize, Failure> {
    let live = std::fs::read(p.iteminfo()).map_err(|e| Failure::Io(io(e)))?;
    let mut st = load_state(p);
    let original = if st_str(&st, "iteminfo_short") == Some(sha(&live).as_str()) {
        // Short already: once more from the kept original (the names to keep full may have
        // changed).
        let kept = std::fs::read(p.kept_iteminfo()).map_err(|e| Failure::Io(io(e)))?;
        if looks_short(&kept) {
            return Err(Failure::Check("aufgehobenes Original hat kurze Namen".into()));
        }
        kept
    } else {
        if looks_short(&live) {
            return Err(Failure::Foreign);
        }
        live
    };
    let s = shortened(&original, &keep_full(p)).map_err(Failure::Check)?;
    std::fs::create_dir_all(&p.keep).map_err(|e| Failure::Io(io(e)))?;
    // The client's own file (new after a patch, or never shortened): kept before anything.
    if st_str(&st, "iteminfo_original") != Some(sha(&original).as_str()) || !p.kept_iteminfo().is_file() {
        write_atomic(&p.kept_iteminfo(), &original).map_err(Failure::Io)?;
        st.insert("iteminfo_original".into(), sha(&original).into());
    }
    st.insert("iteminfo_short".into(), sha(&s.lub).into());
    st.insert("ziel_kurz".into(), true.into());
    save_state(p, &st).map_err(Failure::Io)?;
    // The readers' list first, then the game's file: the tracker never sees a short name it
    // does not know.
    write_mapping(p, &s.short).map_err(Failure::Io)?;
    write_atomic(&p.iteminfo(), &s.lub).map_err(Failure::Io)?;
    Ok(s.short.iter().filter(|(n, s)| n != s).count())
}

/// The client gets the game's names back (the tool's `--zurueck`, without the stars). The list
/// stays until [`stars`] finds data.grf free.
fn restore(p: &Places) -> Result<(), Failure> {
    let live = std::fs::read(p.iteminfo()).map_err(|e| Failure::Io(io(e)))?;
    let mut st = load_state(p);
    if st_str(&st, "iteminfo_short") == Some(sha(&live).as_str()) {
        let kept = std::fs::read(p.kept_iteminfo()).map_err(|e| Failure::Io(io(e)))?;
        if looks_short(&kept) {
            return Err(Failure::Check("aufgehobenes Original hat kurze Namen".into()));
        }
        write_atomic(&p.iteminfo(), &kept).map_err(Failure::Io)?;
    } else if looks_short(&live) {
        return Err(Failure::Foreign);
    }
    st.remove("iteminfo_short");
    st.insert("ziel_kurz".into(), false.into());
    save_state(p, &st).map_err(Failure::Io)
}

/// What became of the star crumbs.
#[derive(Debug, PartialEq)]
enum Stars {
    Done,
    /// A client (or the patcher) holds data.grf: again later.
    Held,
    /// No data.grf here.
    NoGrf,
}

/// data.grf for writing: only while no client and no patcher holds it.
fn open_grf_rw(p: &Places) -> Result<File, Stars> {
    match std::fs::OpenOptions::new().read(true).write(true).open(p.grf()) {
        Ok(f) => Ok(f),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Stars::NoGrf),
        Err(_) => Err(Stars::Held),
    }
}

/// Whether all three star crumbs in `now` are short (or all full).
fn stars_are(now: &HashMap<String, String>, short: bool) -> bool {
    STARS.iter().all(|(k, full, s)| now.get(*k).map(String::as_str) == Some(if short { s } else { full }))
}

/// The star crumbs as `short` says, worked out for data.grf as it is now: read with a handle the
/// clients allow beside theirs, so while they run, and ready to be written the moment the last one
/// is closed ([`stars_commit`]).
struct StarsPrep {
    short: bool,
    /// data.grf as it was read ([`file_stamp`]).
    stamp: Option<String>,
    /// What goes into data.grf; `None` when the stars are so already.
    put: Option<(GrfPut, Vec<u8>)>,
}

/// `Err(Stars::NoGrf)` without a data.grf, `Err(Stars::Held)` while it cannot even be read (the
/// patcher writes it).
fn stars_prepare(p: &Places, short: bool) -> Result<Result<StarsPrep, Stars>, String> {
    let stamp = file_stamp(&p.grf());
    let mut f = match File::open(p.grf()) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Err(Stars::NoGrf)),
        Err(_) => return Ok(Err(Stars::Held)),
    };
    let end = f.seek(SeekFrom::End(0)).map_err(io)?;
    let (toff, pre, mut entries) = grf_read_table(&mut f)?;
    let csv = grf_get(&mut f, &entries, MSGTABLE)?;
    drop(f);
    let now = stars_now(&csv);
    if stars_are(&now, short) {
        return Ok(Ok(StarsPrep { short, stamp, put: None }));
    }
    if short && stars_are(&now, false) {
        // The game's own table, kept before its stars are changed.
        std::fs::create_dir_all(&p.keep).map_err(io)?;
        write_atomic(&p.keep.join("msgstringtable_ml.csv"), &csv)?;
        let mut st = load_state(p);
        st.insert("grf_tabelle_vorher".into(), toff.into());
        save_state(p, &st)?;
    }
    let new = with_stars(&csv, short)?;
    let put = grf_prepare(end, toff, &mut entries, pre, MSGTABLE, &new)?;
    Ok(Ok(StarsPrep { short, stamp, put: Some((put, new)) }))
}

/// Writes what [`stars_prepare`] worked out, when data.grf is free (no client, no patcher): it is
/// held for writing only for that. The list goes when the names are full and no client runs.
/// `Held` also when data.grf changed since it was read: worked out again.
fn stars_commit(p: &Places, prep: &StarsPrep) -> Result<Stars, String> {
    let short = prep.short;
    if prep.put.is_some() || !short {
        let mut f = match open_grf_rw(p) {
            Ok(f) => f,
            Err(s) => return Ok(s),
        };
        if let Some((put, new)) = &prep.put {
            if !grf_commit(&mut f, put, MSGTABLE, new)? {
                return Ok(Stars::Held);
            }
        }
    }
    let mut st = load_state(p);
    st.insert("grf_short".into(), short.into());
    if let Some(stamp) = file_stamp(&p.grf()) {
        st.insert("grf_stempel".into(), stamp.into());
    }
    save_state(p, &st)?;
    if !short {
        drop_mapping(p);
    }
    Ok(Stars::Done)
}

/// Worked out and written at once.
#[cfg(test)]
fn stars(p: &Places, short: bool) -> Result<Stars, String> {
    match stars_prepare(p, short)? {
        Ok(prep) => stars_commit(p, &prep),
        Err(s) => Ok(s),
    }
}

/// A file as it is now: its length and time of change, to see that someone else (the game's
/// patcher) wrote it.
fn file_stamp(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let t = m.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("{}:{t}", m.len()))
}

/// After a patch: the game's own item file is back in the client while short names are wanted
/// (clicked last, the tool's `--anwenden` too): shortened again from it, without a click; each
/// client takes the names at its next start. Not after the game's names were put back (by a
/// click or by the tool, which drops `iteminfo_short`), nor for short names of someone else.
fn reshorten_after_patch(p: &Places) -> Option<Result<usize, Failure>> {
    let st = load_state(p);
    if st_bool(&st, "ziel_kurz") != Some(true) {
        return None;
    }
    let short = st_str(&st, "iteminfo_short")?;
    let live = std::fs::read(p.iteminfo()).ok()?;
    if sha(&live) == short || looks_short(&live) {
        return None;
    }
    Some(apply(p))
}

/// After a patch: data.grf, changed by someone else since the stars were put, may hold the
/// game's stars again. Looked at with a handle the clients allow (so also while they run), and
/// when they are full, `grf_short` says so: the stars are due again ([`stars_due`]). `Ok(false)`:
/// data.grf cannot be read now (the patcher holds it), again later.
fn recheck_stars(p: &Places) -> Result<bool, String> {
    let mut st = load_state(p);
    if st_bool(&st, "ziel_kurz") != Some(true) || st_bool(&st, "grf_short") != Some(true) {
        return Ok(true);
    }
    let Some(stamp) = file_stamp(&p.grf()) else { return Ok(true) };
    if st_str(&st, "grf_stempel") == Some(stamp.as_str()) {
        return Ok(true);
    }
    let Ok(mut f) = File::open(p.grf()) else { return Ok(false) };
    let (_, _, entries) = grf_read_table(&mut f)?;
    let now = stars_now(&grf_get(&mut f, &entries, MSGTABLE)?);
    drop(f);
    if stars_are(&now, true) {
        st.insert("grf_stempel".into(), stamp.into());
    } else {
        st.insert("grf_short".into(), false.into());
    }
    save_state(p, &st)?;
    Ok(true)
}

fn drop_mapping(p: &Places) {
    let _ = std::fs::remove_file(p.mapping());
}

/// Whether the stars or the list still wait for data.grf: what was clicked last (true: short),
/// and whether the stars are not so yet.
fn stars_due(p: &Places) -> Option<(bool, bool)> {
    let st = load_state(p);
    let want = st_bool(&st, "ziel_kurz")?;
    let stars = st_bool(&st, "grf_short").unwrap_or(false) != want;
    (stars || (!want && p.mapping().is_file())).then_some((want, stars))
}

// ---------------------------------------------------------------------------------------------
// For the market page

/// What happened on the last click.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// So many names shortened.
    Shortened(usize),
    /// So many names shortened again, without a click: a patch of the game had brought its item
    /// file back ([`reshorten_after_patch`]).
    AfterPatch(usize),
    Restored,
    Failed(Failure),
}

#[derive(Clone, Debug)]
pub struct Status {
    pub client: Client,
    /// A click is being carried out.
    pub busy: bool,
    /// The star crumbs (or, back to the game's names, the end of the list) wait until no client
    /// runs, for this target (true: short).
    pub waiting: Option<bool>,
    pub outcome: Option<Outcome>,
    /// Why the star crumbs could not be changed.
    pub stars_failed: Option<String>,
}

#[derive(Default)]
enum Preview {
    #[default]
    None,
    Busy,
    /// For the original file of this hash: the key of a game's name -> its short name.
    Ready(String, Arc<HashMap<String, String>>),
}

struct Shared {
    status: Status,
    places: Option<Places>,
    looked: Option<Instant>,
    stamp: Option<(u64, Option<SystemTime>)>,
    /// The hash of the file the names are shortened from (the kept original while short).
    source: Option<String>,
    /// A click since the stars last could not be changed: [`watch`] tries again.
    retry_stars: bool,
    preview: Preview,
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(Shared {
            status: Status { client: Client::Missing, busy: false, waiting: None, outcome: None, stars_failed: None },
            places: None,
            looked: None,
            stamp: None,
            source: None,
            retry_stars: false,
            preview: Preview::None,
        })
    })
}

/// Only one of a click and a look at data.grf works on the files at a time.
fn files_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// How often [`status`] looks whether the client's file changed (a patch, the tool).
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// How often [`watch`] looks at the game's two files: their size and time of change.
const WATCH_EVERY: Duration = Duration::from_secs(1);
/// How often, while the stars are worked out and wait for data.grf, it is asked for writing (that
/// fails at once while a client runs): the stars go in within a moment after the last client is
/// closed, before the next one starts, and in the moment between the patcher and the first.
const FREE_EVERY: Duration = Duration::from_millis(250);
/// So long data.grf must be unchanged before the stars are written: the patcher is done with it.
const GRF_SETTLE: Duration = Duration::from_secs(2);

/// The game folder whose client has an English item file, and the data folder's `kurznamen\`.
fn places() -> Option<Places> {
    let game = crate::itemicons::game_dirs().into_iter().find(|d| d.join("System").join("iteminfo_enUS.lub").is_file())?;
    Some(Places { game, keep: crate::config::data_dir().join("kurznamen") })
}

fn refresh(s: &mut Shared) {
    if s.looked.is_some_and(|t| t.elapsed() < LOOK_EVERY) || s.status.busy {
        return;
    }
    s.looked = Some(Instant::now());
    s.places = places();
    let Some(p) = s.places.clone() else {
        s.status.client = Client::Missing;
        return;
    };
    let stamp = std::fs::metadata(p.iteminfo()).ok().map(|m| (m.len(), m.modified().ok()));
    if stamp.is_some() && stamp == s.stamp {
        return;
    }
    s.stamp = stamp;
    let (client, live) = client_of(&p);
    s.status.client = client;
    s.source = match client {
        Client::Original => live.as_deref().map(sha),
        Client::Short => std::fs::read(p.kept_iteminfo()).ok().map(|k| sha(&k)),
        Client::Missing | Client::Foreign => None,
    };
}

/// The client's state and the last click's outcome (cheap: looked at every few seconds).
pub fn status() -> Status {
    let mut s = shared().lock().unwrap_or_else(|e| e.into_inner());
    refresh(&mut s);
    s.status.clone()
}

/// At the start: the watch over the game's files begins ([`watch`]); stars or a list still
/// waiting from a click before go on waiting.
pub fn resume() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| spawn(watch));
}

fn spawn(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("grindwatch-kurznamen".into()).spawn(f);
}

/// The click: short names into the client (`short`) or the game's back.
pub fn start(short: bool) {
    let mut s = shared().lock().unwrap_or_else(|e| e.into_inner());
    if s.status.busy {
        return;
    }
    let Some(p) = places() else { return };
    s.status.busy = true;
    s.status.outcome = None;
    s.status.stars_failed = None;
    s.retry_stars = true;
    drop(s);
    // The stars (and the list) after it: the watch, within a second.
    resume();
    spawn(move || {
        let outcome = {
            let _files = files_lock();
            if short {
                apply(&p).map(Outcome::Shortened)
            } else {
                restore(&p).map(|_| Outcome::Restored)
            }
        }
        .unwrap_or_else(Outcome::Failed);
        let mut s = shared().lock().unwrap_or_else(|e| e.into_inner());
        s.status.busy = false;
        s.status.outcome = Some(outcome);
        s.looked = None;
        s.stamp = None;
    });
}

/// Runs while the tracker does. After a patch of the game: its new item file is shortened again
/// at once (clients may run; each takes the names at its next start), and data.grf is looked at
/// for the game's stars. The stars as clicked last are worked out while clients run and put the
/// moment data.grf is free (no client, no patcher), and the list goes after the game's names came
/// back.
fn watch() {
    // The item file as looked at last, data.grf as seen and since when, and data.grf as it was
    // when its stars could not be read or changed (not again until it changes or a click); the
    // stars worked out and waiting for data.grf.
    let mut item_seen: Option<String> = None;
    let mut grf_seen: Option<(Option<String>, Instant)> = None;
    let mut recheck_failed: Option<String> = None;
    let mut stars_failed: Option<Option<String>> = None;
    let mut prep: Option<StarsPrep> = None;
    loop {
        if let Some(p) = places() {
            let _files = files_lock();
            let item = file_stamp(&p.iteminfo());
            if item != item_seen {
                if let Some(done) = reshorten_after_patch(&p) {
                    let mut s = shared().lock().unwrap_or_else(|e| e.into_inner());
                    s.status.outcome = Some(done.map(Outcome::AfterPatch).unwrap_or_else(Outcome::Failed));
                    s.looked = None;
                    s.stamp = None;
                }
                item_seen = file_stamp(&p.iteminfo());
            }
            let grf = file_stamp(&p.grf());
            if grf_seen.as_ref().is_none_or(|(g, _)| *g != grf) {
                grf_seen = Some((grf.clone(), Instant::now()));
            }
            if grf.is_some() && recheck_failed != grf {
                match recheck_stars(&p) {
                    Ok(_) => recheck_failed = None,
                    Err(_) => recheck_failed = grf.clone(),
                }
            }
            if std::mem::take(&mut shared().lock().unwrap_or_else(|e| e.into_inner()).retry_stars) {
                stars_failed = None;
            }
            let due = stars_due(&p);
            let settled = grf_seen.as_ref().is_some_and(|(_, since)| since.elapsed() >= GRF_SETTLE);
            let mut failed = None;
            match due.filter(|_| settled && stars_failed.as_ref() != Some(&grf)) {
                Some((want, _)) => {
                    if prep.as_ref().is_none_or(|x| x.short != want || x.stamp != grf) {
                        prep = match stars_prepare(&p, want) {
                            Ok(Ok(x)) => Some(x),
                            // The patcher writes it: again in a moment.
                            Ok(Err(Stars::Held | Stars::Done)) => None,
                            // Nothing to do without a data.grf, until there is one.
                            Ok(Err(Stars::NoGrf)) => {
                                stars_failed = Some(grf.clone());
                                None
                            }
                            Err(e) => {
                                stars_failed = Some(grf.clone());
                                failed = Some(e);
                                None
                            }
                        };
                    }
                    if let Some(x) = &prep {
                        match stars_commit(&p, x) {
                            // A client runs: asked again in a moment (FREE_EVERY).
                            Ok(Stars::Held) => {}
                            Ok(Stars::Done) => prep = None,
                            Ok(Stars::NoGrf) => {
                                stars_failed = Some(file_stamp(&p.grf()));
                                prep = None;
                            }
                            Err(e) => {
                                stars_failed = Some(file_stamp(&p.grf()));
                                failed = Some(e);
                                prep = None;
                            }
                        }
                    }
                }
                None => prep = None,
            }
            let due = stars_due(&p).filter(|_| stars_failed.as_ref() != Some(&file_stamp(&p.grf())));
            let mut s = shared().lock().unwrap_or_else(|e| e.into_inner());
            s.status.waiting = due.and_then(|(want, differ)| differ.then_some(want));
            if failed.is_some() {
                s.status.stars_failed = failed;
            }
        }
        std::thread::sleep(if prep.is_some() { FREE_EVERY } else { WATCH_EVERY });
    }
}

/// The short name an item has (or would have) in this PC's client, where it is not its name:
/// "BluePot" for Blue Potion, "+7 NordSoldArmr" for a refined piece. Worked out in the
/// background from the client's original file; `None` until then, and without a client of the
/// game's names.
pub fn short_of(item: &str) -> Option<String> {
    static PLUS: OnceLock<regex::Regex> = OnceLock::new();
    let (plus, base) = match re(r"^\+\d+\s*", &PLUS).find(item) {
        Some(m) => (&item[..m.end()], &item[m.end()..]),
        None => ("", item),
    };
    let mut s = shared().lock().unwrap_or_else(|e| e.into_inner());
    refresh(&mut s);
    let source = s.source.clone()?;
    match &s.preview {
        Preview::Ready(of, map) if *of == source => return map.get(&key(base)).map(|s| format!("{plus}{s}")),
        Preview::Busy => return None,
        _ => {}
    }
    let p = s.places.clone()?;
    s.preview = Preview::Busy;
    let short = s.status.client == Client::Short;
    drop(s);
    spawn(move || {
        let file = if short { p.kept_iteminfo() } else { p.iteminfo() };
        let names = std::fs::read(&file).ok().and_then(|d| lub::globals(&d)).and_then(|g| item_table(&g).ok().map(display_names)).unwrap_or_default();
        let map: HashMap<String, String> = shorten_all(&names, &keep_full(&p)).into_iter().filter(|(n, s)| n != s).map(|(n, s)| (key(&n), s)).collect();
        let mut s = shared().lock().unwrap_or_else(|e| e.into_inner());
        s.preview = Preview::Ready(source, Arc::new(map));
    });
    None
}

/// The short names are still being worked out ([`short_of`]).
pub fn preview_pending() -> bool {
    matches!(shared().lock().unwrap_or_else(|e| e.into_inner()).preview, Preview::Busy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_shortened_as_the_tool_does() {
        // From the tool's list of 22.11.2026 (all 4,201 names of the client: the ignored test
        // below).
        let rows = [
            ("1 Carat Diamond", "1CaratDiam"),
            ("1st Class Pork Belly", "1stClassPorkBelly"),
            ("Blue Potion", "BluePot"),
            ("Hydra Card", "HydraC"),
            ("[Costume] Black Witch Hat with Earflaps (Bound)", "C-BlakWitchHatEarf(B)"),
            ("[Event] Account Death Penalty Buff - 7 Days", "E-AcctDeathPenaBuff-7D"),
            ("[Event] 1-Month Subscription Reward", "E-1-MonthSubsRwd"),
            ("[Costume] Adventurer's Hat (Bound)", "C-AdveHat(B)"),
            ("[Costume] Bloody’s Ears", "C-BlooEars"),
            ("★ Bastard Sword Forging Token", "★BastSwordForgTok"),
            ("[Amon Ra] Doll Reward (High Grade)", "AR-DollRwd(HighGr)"),
            // "Acc" would be too short to tell: the name stays.
            ("Accessory", "Accessory"),
        ];
        let names: BTreeSet<String> = rows.iter().map(|r| r.0.to_string()).collect();
        let short = shorten_all(&names, &HashSet::new());
        for (n, s) in rows {
            assert_eq!(short[n], s, "{n}");
        }
    }

    #[test]
    fn a_short_name_never_is_another_items() {
        // "Red Potion" and "Red Pot" (an item of its own) would both be "RedPot": the potion takes
        // a longer form, and no short name keys as another item's name.
        let names: BTreeSet<String> = ["Red Potion", "Red Pot", "Card", "Poring Card"].iter().map(|s| s.to_string()).collect();
        let short = shorten_all(&names, &HashSet::new());
        let keys: HashMap<String, &String> = names.iter().map(|n| (key(n), n)).collect();
        for (n, s) in &short {
            if let Some(other) = keys.get(&key(s)) {
                assert_eq!(*other, n, "{n} -> {s}");
            }
        }
        assert_ne!(key(&short["Red Potion"]), "redpot");
        assert_eq!(key(&short["Red Pot"]), "redpot");
    }

    #[test]
    fn names_to_keep_stay_full() {
        let names: BTreeSet<String> = ["Extra Joker Card", "Joker Card"].iter().map(|s| s.to_string()).collect();
        let short = shorten_all(&names, &[key("Extra Joker Card")].into_iter().collect());
        assert_eq!(short["Extra Joker Card"], "Extra Joker Card");
        assert_eq!(short["Joker Card"], "JokerC");
    }

    // A small item file as the client's: straight code building tbl_string.
    fn abc(op: u32, a: u32, b: u32, c: u32) -> u32 {
        op | a << 6 | c << 14 | b << 23
    }

    fn abx(op: u32, a: u32, bx: u32) -> u32 {
        op | a << 6 | bx << 14
    }

    /// `n` items: id 1000+i, identified name from a constant used for the name only, unidentified
    /// name "Hat" set directly (RK), a description line that is the name too (shared constant).
    fn item_file(names: &[String]) -> Vec<u8> {
        let mut k: Vec<Konst> = Vec::new();
        let konst = |s: Konst, k: &mut Vec<Konst>| {
            k.iter().position(|x| *x == s).unwrap_or_else(|| {
                k.push(s);
                k.len() - 1
            }) as u32
        };
        let s = |t: &str| Konst::Str(Some(t.as_bytes().to_vec()));
        let mut code = vec![abc(NEWTABLE, 0, 0, 0)];
        let ident = konst(s("identifiedDisplayName"), &mut k);
        let unident = konst(s("unidentifiedDisplayName"), &mut k);
        let desc = konst(s("identifiedDescriptionName"), &mut k);
        for (i, n) in names.iter().enumerate() {
            let name = konst(s(n), &mut k);
            let hat = konst(s("Hat"), &mut k);
            let id = konst(Konst::Num((1000.0 + i as f64).to_le_bytes()), &mut k);
            code.push(abc(NEWTABLE, 1, 0, 0));
            code.push(abx(LOADK, 2, name));
            code.push(abc(SETTABLE, 1, 256 + ident, 2));
            code.push(abc(SETTABLE, 1, 256 + unident, 256 + hat));
            if i % 2 == 0 {
                // The name is a line of the description too: the constant is shared.
                code.push(abc(NEWTABLE, 3, 0, 0));
                code.push(abx(LOADK, 4, name));
                code.push(abc(SETLIST, 3, 1, 1));
                code.push(abc(SETTABLE, 1, 256 + desc, 3));
            }
            code.push(abc(SETTABLE, 0, 256 + id, 1));
        }
        let tbl = konst(s("tbl_string"), &mut k);
        code.push(abx(SETGLOBAL, 0, tbl));
        code.push(abc(RETURN, 0, 1, 0));
        let f = Func {
            source: Some(b"@items".to_vec()),
            lines: [0; 8],
            head: [0, 0, 2, 8],
            lineinfo: vec![1; code.len()],
            code,
            k,
            protos: vec![],
            locvars: vec![],
            upvalues: vec![],
        };
        dump_lub(&f)
    }

    fn costume_names() -> Vec<String> {
        let mut names: Vec<String> = (0..60).map(|i| format!("[Costume] Drooping Cat {i} (Bound)")).collect();
        names.extend(["Blue Potion", "Hydra Card", "Fly Wing", "Very Long Name of the Black Knight"].map(String::from));
        names
    }

    #[test]
    fn an_item_file_is_read_and_written_byte_for_byte() {
        let data = item_file(&costume_names());
        let f = load_lub(&data).unwrap();
        assert_eq!(dump_lub(&f), data);
        assert!(load_lub(&data[..data.len() - 1]).is_err());
        assert!(load_lub(b"\x1bLuaR").is_err());
    }

    #[test]
    fn the_short_file_has_only_its_names_changed() {
        let data = item_file(&costume_names());
        let s = shortened(&data, &HashSet::new()).unwrap();
        let g = lub::globals(&s.lub).unwrap();
        let tbl = item_table(&g).unwrap();
        let item = |id: i64| tbl.get(&Key::Int(id)).and_then(Value::as_table).unwrap();
        let text = |t: &lub::Table, f: &str| t.field(f).and_then(Value::as_text).unwrap();
        // Blue Potion is item 1060: renamed in place.
        assert_eq!(text(item(1060), "identifiedDisplayName"), "BluePot");
        assert_eq!(text(item(1060), "unidentifiedDisplayName"), "Hat");
        // Item 1000's name is also its description line: that line stays the game's.
        assert_eq!(text(item(1000), "identifiedDisplayName"), "C-DroopCat0(B)");
        let line = item(1000).field("identifiedDescriptionName").and_then(Value::as_table).unwrap().index(1).and_then(Value::as_text).unwrap();
        assert_eq!(line, "[Costume] Drooping Cat 0 (Bound)");
        assert_eq!(s.short["Hydra Card"], "HydraC");
        // A short file is not shortened again.
        assert!(shortened(&s.lub, &HashSet::new()).is_err());
    }

    /// A data.grf of version 0x300 with these files (packed, as the client's).
    fn grf(files: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut out = vec![0u8; GRF_HEAD as usize];
        out[..13].copy_from_slice(b"Event Horizon");
        out[42..46].copy_from_slice(&0x300u32.to_le_bytes());
        let mut tbl = Vec::new();
        for (name, content) in files {
            let packed = deflate(content, 6);
            let off = out.len() as u64 - GRF_HEAD;
            out.extend_from_slice(&packed);
            tbl.extend_from_slice(name);
            tbl.push(0);
            for v in [packed.len() as u32, packed.len() as u32, content.len() as u32] {
                tbl.extend_from_slice(&v.to_le_bytes());
            }
            tbl.push(1);
            tbl.extend_from_slice(&off.to_le_bytes());
        }
        let toff = out.len() as u64 - GRF_HEAD;
        out[30..38].copy_from_slice(&toff.to_le_bytes());
        let ctbl = deflate(&tbl, 6);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(ctbl.len() as u32).to_le_bytes());
        out.extend_from_slice(&(tbl.len() as u32).to_le_bytes());
        out.extend_from_slice(&ctbl);
        out
    }

    fn msg_table() -> Vec<u8> {
        let line = |k: &str, en: &str| {
            let mut l = b64_encode(k.as_bytes());
            l.extend_from_slice(b",");
            l.extend_from_slice(&b64_encode("한국어".as_bytes()));
            l.extend_from_slice(b",");
            l.extend_from_slice(&b64_encode(en.as_bytes()));
            l.extend_from_slice(b",");
            l.extend_from_slice(&b64_encode(b"Deutsch"));
            l.extend_from_slice(b"\r");
            l
        };
        let mut lines = vec![line("MSI_FIRST", "First")];
        lines.extend(STARS.iter().map(|(k, full, _)| line(k, full)));
        lines.push(line("MSI_LAST", "Last"));
        lines.join(&b"\n"[..])
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("grindwatch-kurz-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("game").join("System")).unwrap();
        d
    }

    #[test]
    fn base64_like_the_rfc() {
        for (raw, enc) in [(&b""[..], &b""[..]), (b"f", b"Zg=="), (b"fo", b"Zm8="), (b"foo", b"Zm9v"), (b"foobar", b"Zm9vYmFy")] {
            assert_eq!(b64_encode(raw), enc);
            assert_eq!(b64_decode(enc).unwrap(), raw);
        }
        assert!(b64_decode(b"Zm9v!").is_none());
    }

    #[test]
    fn the_stars_in_data_grf_short_and_back() {
        let d = temp("sterne");
        let p = Places { game: d.join("game"), keep: d.join("keep") };
        let other = b"another file".to_vec();
        std::fs::write(p.grf(), grf(&[(b"data\\other.txt", &other), (MSGTABLE, &msg_table())])).unwrap();
        let read = |p: &Places| {
            let mut f = File::open(p.grf()).unwrap();
            let (_, _, e) = grf_read_table(&mut f).unwrap();
            (stars_now(&grf_get(&mut f, &e, MSGTABLE).unwrap()), grf_get(&mut f, &e, b"DATA\\OTHER.TXT").unwrap())
        };
        assert_eq!(stars(&p, true), Ok(Stars::Done));
        let (now, o) = read(&p);
        assert_eq!(now["MSI_THREE_STARPIECE"], "VVVS ");
        assert_eq!(now["MSI_ONE_STARPIECE"], "VS ");
        assert_eq!(o, other);
        assert_eq!(st_bool(&load_state(&p), "grf_short"), Some(true));
        assert!(p.keep.join("msgstringtable_ml.csv").is_file());
        // Back: the list goes too (no client runs, data.grf was free).
        std::fs::write(p.mapping(), "BluePot\tBlue Potion\n").unwrap();
        assert_eq!(stars(&p, false), Ok(Stars::Done));
        let (now, o) = read(&p);
        assert_eq!(now["MSI_THREE_STARPIECE"], "Very Very Very Strong");
        assert_eq!(o, other);
        assert!(!p.mapping().exists());
        // The other lines of the table are as they were.
        let mut f = File::open(p.grf()).unwrap();
        let (_, _, e) = grf_read_table(&mut f).unwrap();
        assert_eq!(grf_get(&mut f, &e, MSGTABLE).unwrap(), msg_table());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_click_shortens_and_the_next_puts_the_games_names_back() {
        let d = temp("klick");
        let p = Places { game: d.join("game"), keep: d.join("keep") };
        let original = item_file(&costume_names());
        std::fs::write(p.iteminfo(), &original).unwrap();
        assert_eq!(client_of(&p).0, Client::Original);
        let n = apply(&p).unwrap();
        assert_eq!(n, 64);
        assert_eq!(client_of(&p).0, Client::Short);
        assert_eq!(std::fs::read(p.kept_iteminfo()).unwrap(), original);
        let list = std::fs::read_to_string(p.mapping()).unwrap();
        assert!(list.contains("BluePot\tBlue Potion\n"), "{list}");
        // The readers take it as the tool's list.
        let k = crate::kurznamen::Kurznamen::parse(&list);
        assert_eq!(k.full("BluePot"), Some("Blue Potion"));
        // No data.grf here: the stars are due but cannot be done.
        assert_eq!(stars_due(&p), Some((true, true)));
        assert_eq!(stars(&p, true), Ok(Stars::NoGrf));
        restore(&p).unwrap();
        assert_eq!(std::fs::read(p.iteminfo()).unwrap(), original);
        assert_eq!(client_of(&p).0, Client::Original);
        // The list stays for clients still running with the short names, until data.grf is free.
        assert!(p.mapping().is_file());
        assert_eq!(stars_due(&p), Some((false, false)));
        // Names to keep: a second shortening keeps them full.
        std::fs::write(p.keep.join("voll-lassen.txt"), "# bleibt\nHydra Card\n").unwrap();
        apply(&p).unwrap();
        let s = std::fs::read(p.iteminfo()).unwrap();
        let g = lub::globals(&s).unwrap();
        let tbl = item_table(&g).unwrap();
        assert_eq!(tbl.get(&Key::Int(1061)).and_then(Value::as_table).unwrap().field("identifiedDisplayName").and_then(Value::as_text).unwrap(), "Hydra Card");
        // Short already, a click more: from the kept original, never the short file.
        apply(&p).unwrap();
        assert_eq!(std::fs::read(p.kept_iteminfo()).unwrap(), original);
        // Short names of someone else are left alone.
        let _ = std::fs::remove_dir_all(&p.keep);
        assert_eq!(client_of(&p).0, Client::Foreign);
        assert_eq!(apply(&p), Err(Failure::Foreign));
        assert_eq!(restore(&p), Err(Failure::Foreign));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_patched_item_file_is_shortened_again_without_a_click() {
        let d = temp("patch");
        let p = Places { game: d.join("game"), keep: d.join("keep") };
        std::fs::write(p.iteminfo(), item_file(&costume_names())).unwrap();
        // Never shortened: nothing happens.
        assert_eq!(reshorten_after_patch(&p), None);
        apply(&p).unwrap();
        // Short as written: nothing to do.
        assert_eq!(reshorten_after_patch(&p), None);
        // The patcher brings the game's file, with an item more.
        let mut names = costume_names();
        names.push("Blue Herb of the Patch".into());
        let patched = item_file(&names);
        std::fs::write(p.iteminfo(), &patched).unwrap();
        assert_eq!(client_of(&p).0, Client::Original);
        assert_eq!(reshorten_after_patch(&p), Some(Ok(65)));
        assert_eq!(client_of(&p).0, Client::Short);
        // The patched file is the kept original now, and the list knows the new item.
        assert_eq!(std::fs::read(p.kept_iteminfo()).unwrap(), patched);
        assert!(std::fs::read_to_string(p.mapping()).unwrap().contains("\tBlue Herb of the Patch\n"));
        assert_eq!(reshorten_after_patch(&p), None);
        // The game's names put back by a click: a patch after it stays as the game has it.
        restore(&p).unwrap();
        std::fs::write(p.iteminfo(), item_file(&costume_names())).unwrap();
        assert_eq!(reshorten_after_patch(&p), None);
        // Put back by the tool, which drops iteminfo_short (an older one left ziel_kurz): neither.
        apply(&p).unwrap();
        std::fs::write(p.iteminfo(), std::fs::read(p.kept_iteminfo()).unwrap()).unwrap();
        let mut st = load_state(&p);
        st.remove("iteminfo_short");
        save_state(&p, &st).unwrap();
        assert_eq!(reshorten_after_patch(&p), None);
        // Short names of someone else after a patch are left alone.
        apply(&p).unwrap();
        std::fs::write(p.iteminfo(), item_file(&["Blue Potion".to_string()])).unwrap();
        assert_eq!(reshorten_after_patch(&p), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The readers of the client's descriptions get the game's file: the kept original while
    /// Grindwatch's short names are in the client, looked for in every data folder given; the
    /// client's own file otherwise.
    #[test]
    fn the_games_item_file_also_while_shortened() {
        let d = temp("spieldatei");
        let p = Places { game: d.join("game"), keep: d.join("keep") };
        let original = item_file(&costume_names());
        std::fs::write(p.iteminfo(), &original).unwrap();
        let elsewhere = d.join("anderer-datenordner");
        assert_eq!(games_item_file_with(&p.game, vec![p.keep.clone()]).unwrap(), original);
        apply(&p).unwrap();
        let short = std::fs::read(p.iteminfo()).unwrap();
        assert_ne!(short, original);
        assert_eq!(games_item_file_with(&p.game, vec![p.keep.clone()]).unwrap(), original);
        assert_eq!(games_item_file_with(&p.game, vec![elsewhere.clone(), p.keep.clone()]).unwrap(), original);
        assert_eq!(games_item_file_with(&p.game, vec![elsewhere.clone()]).unwrap(), short);
        // A patch brought the game's new file: that one, not the original kept before.
        let mut names = costume_names();
        names.push("Blue Herb of the Patch".into());
        std::fs::write(p.iteminfo(), item_file(&names)).unwrap();
        assert_eq!(games_item_file_with(&p.game, vec![p.keep.clone()]).unwrap(), item_file(&names));
        // A kept file that is not the original noted: the client's own.
        apply(&p).unwrap();
        let short = std::fs::read(p.iteminfo()).unwrap();
        std::fs::write(p.kept_iteminfo(), b"something else").unwrap();
        assert_eq!(games_item_file_with(&p.game, vec![p.keep.clone()]).unwrap(), short);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_patched_data_grf_gets_the_stars_again() {
        let d = temp("patch-grf");
        let p = Places { game: d.join("game"), keep: d.join("keep") };
        let game_grf = grf(&[(b"data\\other.txt", b"another file"), (MSGTABLE, &msg_table())]);
        std::fs::write(p.grf(), &game_grf).unwrap();
        let mut st = load_state(&p);
        st.insert("ziel_kurz".into(), true.into());
        save_state(&p, &st).unwrap();
        assert_eq!(stars_due(&p), Some((true, true)));
        assert_eq!(stars(&p, true), Ok(Stars::Done));
        assert_eq!(stars_due(&p), None);
        // Unchanged since the stars were put: nothing to look at, nothing due.
        assert_eq!(recheck_stars(&p), Ok(true));
        assert_eq!(stars_due(&p), None);
        // The patcher writes the game's data.grf, the stars full again: due once more.
        std::fs::write(p.grf(), &game_grf).unwrap();
        assert_eq!(recheck_stars(&p), Ok(true));
        assert_eq!(st_bool(&load_state(&p), "grf_short"), Some(false));
        assert_eq!(stars_due(&p), Some((true, true)));
        assert_eq!(stars(&p, true), Ok(Stars::Done));
        assert_eq!(stars_due(&p), None);
        let mut f = File::open(p.grf()).unwrap();
        let (_, _, e) = grf_read_table(&mut f).unwrap();
        assert_eq!(stars_now(&grf_get(&mut f, &e, MSGTABLE).unwrap())["MSI_THREE_STARPIECE"], "VVVS ");
        assert_eq!(grf_get(&mut f, &e, b"data\\other.txt").unwrap(), b"another file");
        drop(f);
        // A patch that leaves the stars short: only the new data.grf is noted.
        std::fs::OpenOptions::new().append(true).open(p.grf()).unwrap().write_all(b"patch").unwrap();
        assert_eq!(recheck_stars(&p), Ok(true));
        assert_eq!(st_str(&load_state(&p), "grf_stempel"), file_stamp(&p.grf()).as_deref());
        assert_eq!(stars_due(&p), None);
        // The game's names put back by a click: a patch is no reason to look.
        let mut st = load_state(&p);
        st.insert("ziel_kurz".into(), false.into());
        save_state(&p, &st).unwrap();
        std::fs::write(p.grf(), &game_grf).unwrap();
        assert_eq!(recheck_stars(&p), Ok(true));
        assert_eq!(st_bool(&load_state(&p), "grf_short"), Some(true));
        // data.grf written between working out and writing: nothing is written.
        let mut f = File::open(p.grf()).unwrap();
        let end = f.seek(SeekFrom::End(0)).unwrap();
        let (toff, pre, mut entries) = grf_read_table(&mut f).unwrap();
        drop(f);
        let new = with_stars(&msg_table(), true).unwrap();
        let put = grf_prepare(end, toff, &mut entries, pre, MSGTABLE, &new).unwrap();
        std::fs::OpenOptions::new().append(true).open(p.grf()).unwrap().write_all(b"more").unwrap();
        let before = std::fs::read(p.grf()).unwrap();
        let mut f = std::fs::OpenOptions::new().read(true).write(true).open(p.grf()).unwrap();
        assert_eq!(grf_commit(&mut f, &put, MSGTABLE, &new), Ok(false));
        drop(f);
        assert_eq!(std::fs::read(p.grf()).unwrap(), before);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// While a client holds data.grf (it lets others read beside it, never write), the stars
    /// wait, but whether a patch brought the game's back is seen.
    #[cfg(windows)]
    #[test]
    fn a_held_data_grf_is_read_but_not_written() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = temp("gehalten");
        let p = Places { game: d.join("game"), keep: d.join("keep") };
        std::fs::write(p.grf(), grf(&[(MSGTABLE, &msg_table())])).unwrap();
        let mut st = load_state(&p);
        st.insert("ziel_kurz".into(), true.into());
        st.insert("grf_short".into(), true.into());
        save_state(&p, &st).unwrap();
        // FILE_SHARE_READ only, as a client opens it.
        let client = std::fs::OpenOptions::new().read(true).share_mode(1).open(p.grf()).unwrap();
        assert_eq!(recheck_stars(&p), Ok(true));
        assert_eq!(stars_due(&p), Some((true, true)));
        assert_eq!(stars(&p, true), Ok(Stars::Held));
        // Worked out while the client runs, written the moment it is closed.
        let prep = stars_prepare(&p, true).unwrap().unwrap();
        assert!(prep.put.is_some());
        assert_eq!(stars_commit(&p, &prep), Ok(Stars::Held));
        assert_eq!(stars_due(&p), Some((true, true)));
        drop(client);
        let t = Instant::now();
        assert_eq!(stars_commit(&p, &prep), Ok(Stars::Done));
        assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
        assert_eq!(stars_due(&p), None);
        let mut f = File::open(p.grf()).unwrap();
        let (_, _, e) = grf_read_table(&mut f).unwrap();
        assert_eq!(stars_now(&grf_get(&mut f, &e, MSGTABLE).unwrap())["MSI_THREE_STARPIECE"], "VVVS ");
        drop(f);
        // Worked out, then the patcher writes data.grf: nothing is written, it is worked out anew.
        let mut st = load_state(&p);
        st.insert("grf_short".into(), false.into());
        save_state(&p, &st).unwrap();
        std::fs::write(p.grf(), grf(&[(MSGTABLE, &msg_table())])).unwrap();
        let prep = stars_prepare(&p, true).unwrap().unwrap();
        std::fs::OpenOptions::new().append(true).open(p.grf()).unwrap().write_all(b"patch").unwrap();
        let before = std::fs::read(p.grf()).unwrap();
        assert_eq!(stars_commit(&p, &prep), Ok(Stars::Held));
        assert_eq!(std::fs::read(p.grf()).unwrap(), before);
        assert_ne!(prep.stamp, file_stamp(&p.grf()));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The stars in a copy of the client's real data.grf (GRINDWATCH_KURZ_GRF; it is changed):
    /// short, back, and every other file still read by the tracker's own reader.
    #[test]
    #[ignore]
    fn the_stars_in_a_real_data_grf() {
        let grf_path = PathBuf::from(std::env::var_os("GRINDWATCH_KURZ_GRF").unwrap());
        let d = temp("echte-grf");
        let p = Places { game: grf_path.parent().unwrap().to_path_buf(), keep: d.join("keep") };
        let star = |p: &Places| {
            let mut f = File::open(p.grf()).unwrap();
            let (_, _, e) = grf_read_table(&mut f).unwrap();
            stars_now(&grf_get(&mut f, &e, MSGTABLE).unwrap())["MSI_THREE_STARPIECE"].clone()
        };
        let files = |p: &Places| {
            let mut f = File::open(p.grf()).unwrap();
            grf_read_table(&mut f).unwrap().2.into_iter().filter(|e| !e.name.eq_ignore_ascii_case(MSGTABLE)).collect::<Vec<_>>()
        };
        // The tracker's own reader of the GRF (icons, minimaps): every file, and the contents of
        // some.
        let reader = |p: &Places| crate::itemicons::Grf::open_where(&p.grf(), &|_| true).unwrap();
        let some: Vec<Vec<u8>> = files(&p).iter().filter(|e| e.flags & 1 == 1 && e.size < 1 << 20).step_by(997).take(40).map(|e| e.name.to_ascii_lowercase()).collect();
        let read = |p: &Places| {
            let mut g = reader(p);
            (g.len(), some.iter().map(|n| g.read_file(n)).collect::<Vec<_>>())
        };
        let before = files(&p);
        let seen = read(&p);
        assert!(seen.1.iter().all(Option::is_some));
        let full = star(&p);
        for short in [full != "VVVS ", full == "VVVS "] {
            // Worked out first (clients may run meanwhile); data.grf is held for writing only
            // for the writing, so briefly that no client starting after the last one closed
            // meets it.
            let t = Instant::now();
            let prep = stars_prepare(&p, short).unwrap().unwrap();
            let worked = t.elapsed();
            let t = Instant::now();
            assert_eq!(stars_commit(&p, &prep), Ok(Stars::Done));
            let held = t.elapsed();
            eprintln!("Sterne {}: ausgerechnet in {worked:?}, data.grf zum Schreiben offen {held:?}", if short { "kurz" } else { "voll" });
            assert!(held < Duration::from_secs(1), "{held:?}");
            assert_eq!(star(&p), if short { "VVVS " } else { "Very Very Very Strong" });
            assert_eq!(files(&p), before);
            assert_eq!(read(&p), seen);
            assert!(reader(&p).read_file(MSGTABLE).is_some());
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The whole client against the tool: GRINDWATCH_KURZ_LUB = the client's original
    /// iteminfo_enUS.lub, GRINDWATCH_KURZ_ORAKEL = the tool's list of it ("name\tshort" lines),
    /// GRINDWATCH_KURZ_SHA = the sha256 of the tool's short file, GRINDWATCH_KURZ_VOLL = names
    /// kept full ("|" between them).
    #[test]
    #[ignore]
    fn the_whole_client_as_the_tool() {
        let lub = std::fs::read(std::env::var_os("GRINDWATCH_KURZ_LUB").unwrap()).unwrap();
        let orakel = std::fs::read_to_string(std::env::var_os("GRINDWATCH_KURZ_ORAKEL").unwrap()).unwrap();
        let keep: HashSet<String> = std::env::var("GRINDWATCH_KURZ_VOLL").unwrap_or_default().split('|').filter(|n| !n.is_empty()).map(key).collect();
        let got = shortened(&lub, &keep).unwrap();
        let want: BTreeMap<String, String> = orakel.lines().filter_map(|l| l.split_once('\t')).map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let differ: Vec<_> = want.iter().filter(|(n, w)| got.short.get(*n) != Some(*w)).take(20).map(|(n, w)| (n.clone(), w.clone(), got.short.get(n).cloned())).collect();
        assert!(differ.is_empty(), "{differ:?}");
        assert_eq!(got.short.len(), want.len());
        // The file byte for byte as the tool writes it (its hash, or the start of it).
        if let Some(sha_want) = std::env::var_os("GRINDWATCH_KURZ_SHA") {
            let got_sha = sha(&got.lub);
            assert!(got_sha.starts_with(&*sha_want.to_string_lossy()), "{got_sha}");
        }
    }
}
