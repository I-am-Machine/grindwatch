//! The tracker's own texts in the player's language: German (written in the code), English,
//! French and Spanish.
//!
//! A text a player sees goes through `tr!("German text")`; with values in it through
//! `trf!("{} Kills in {}", kills, map)` (placeholders `{}` or `{0}`, `{1}` in a changed order,
//! with a precision `{:.1}` if needed). The German text in the code is the key, its translations
//! stand in `assets/i18n/<part>.txt` in blocks of four lines, one empty line between blocks:
//!
//! ```text
//! de: Alle Charaktere
//! en: All characters
//! fr: Tous les personnages
//! es: Todos los personajes
//! ```
//!
//! Where one German word needs another translation in one place (a short label in the narrow
//! overlay), `tr!("Heal-Pots", "Overlay")` names a context, and its block has the line
//! `ctx: Overlay` after `de:`. German shows the text as it is.
//!
//! A line break inside a text is written `\n`, a backslash `\\`. Lines starting with `#` are
//! comments. The test `every_text_has_its_translations` fails as long as a `tr!`/`trf!` text has
//! no block (or a block has no text in the code any more): changing a German text means
//! changing the `de:` line of its block too.
//!
//! What stays German: logs, debug files, CSVs and everything that goes to the market server.
//! Item, monster and map names are the game's (English) in every language.
//!
//! Words the translations keep the same everywhere: Grindwatch, Tracker, Autohunt, Autopot,
//! EXP, Base, Job, Zeny, Kills, Storage Plan, Overlay, Telegram, WhatsApp, Landgris, WoE.
//! Char = EN "char", FR "perso", ES "pj"; Pots = EN "pots", FR "potions", ES "pociones";
//! Inventar = inventory / inventaire / inventario; Gewicht = weight / poids / peso;
//! Kampfmeldung/Kampflog = battle log / journal de combat / registro de combate;
//! Skillleiste = skill bar / barre de compétences / barra de habilidades;
//! Markt = market / marché / mercado; Händler = merchant / marchand / mercader;
//! Messung = measurement / mesure / medición.

use std::collections::HashMap;
use std::fmt::{Display, Write as _};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    De,
    En,
    Fr,
    Es,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::De, Lang::En, Lang::Fr, Lang::Es];

    /// The code in the settings and the translation files.
    pub fn code(self) -> &'static str {
        match self {
            Lang::De => "de",
            Lang::En => "en",
            Lang::Fr => "fr",
            Lang::Es => "es",
        }
    }

    /// The language's name in that language, for the choice.
    pub fn name(self) -> &'static str {
        match self {
            Lang::De => "Deutsch",
            Lang::En => "English",
            Lang::Fr => "Français",
            Lang::Es => "Español",
        }
    }

    /// From a code or a language tag of Windows ("fr", "fr-CA", "es_MX"); None for others.
    pub fn from_code(tag: &str) -> Option<Lang> {
        let primary = tag.trim().split(['-', '_', '.']).next().unwrap_or("").to_ascii_lowercase();
        Lang::ALL.into_iter().find(|l| l.code() == primary)
    }

    /// Column of the translations (German is the key).
    fn column(self) -> Option<usize> {
        match self {
            Lang::De => None,
            Lang::En => Some(0),
            Lang::Fr => Some(1),
            Lang::Es => Some(2),
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// The language texts are shown in now.
pub fn lang() -> Lang {
    Lang::ALL[CURRENT.load(Ordering::Relaxed) as usize % Lang::ALL.len()]
}

pub fn set_lang(l: Lang) {
    CURRENT.store(Lang::ALL.iter().position(|x| *x == l).unwrap_or(0) as u8, Ordering::Relaxed);
}

/// The language of a setting (`AppConfig::ui_language`): one of the codes, or "auto" (also
/// empty or unknown) for the language of Windows.
pub fn resolve(setting: &str) -> Lang {
    Lang::from_code(setting).unwrap_or_else(system_lang)
}

/// The first of the four languages in the player's Windows language list; English when Windows
/// has none of them, German when the list cannot be read (as before there was a choice).
pub fn system_lang() -> Lang {
    let tags = system_tags();
    if tags.is_empty() {
        return Lang::De;
    }
    tags.iter().find_map(|t| Lang::from_code(t)).unwrap_or(Lang::En)
}

#[cfg(windows)]
fn system_tags() -> Vec<String> {
    use windows::Globalization::ApplicationLanguages;
    let Ok(list) = ApplicationLanguages::Languages() else { return Vec::new() };
    list.into_iter().map(|t| t.to_string()).collect()
}

#[cfg(not(windows))]
fn system_tags() -> Vec<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).filter(|v| !v.is_empty() && v != "C" && v != "POSIX").take(1).collect()
}

/// The text in the current language (`de`: the German text of the code).
pub fn tr(de: &str) -> &str {
    tr_in(lang(), de)
}

/// The text in `l`; the German one when its translation is missing.
pub fn tr_in(l: Lang, de: &str) -> &str {
    let Some(col) = l.column() else { return de };
    match table().get(de) {
        Some(t) if !t[col].is_empty() => t[col],
        _ => de,
    }
}

/// The text in the current language as translated for `ctx` (see the module text).
pub fn tr_ctx(ctx: &'static str, de: &'static str) -> &'static str {
    tr_ctx_in(lang(), ctx, de)
}

pub fn tr_ctx_in(l: Lang, ctx: &'static str, de: &'static str) -> &'static str {
    let Some(col) = l.column() else { return de };
    match ctx_table().get(&(ctx, de)) {
        Some(t) if !t[col].is_empty() => t[col],
        _ => de,
    }
}

/// `template` with its placeholders replaced: `{}` takes the next value, `{1}` a given one,
/// `{:.2}`/`{1:.2}` with a precision; `{{` and `}}` stand for the braces themselves.
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16 * args.len());
    let mut next = 0;
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        if tail.starts_with('}') {
            out.push('}');
            rest = &tail[1..];
            continue;
        }
        let Some(end) = tail.find('}') else {
            out.push_str(tail);
            rest = "";
            break;
        };
        match placeholder(&tail[1..end]) {
            Some((index, precision)) => {
                let index = index.unwrap_or_else(|| {
                    next += 1;
                    next - 1
                });
                if let Some(arg) = args.get(index) {
                    let _ = match precision {
                        Some(p) => write!(out, "{:.*}", p, arg),
                        None => write!(out, "{}", arg),
                    };
                }
            }
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The inside of a placeholder: an optional index and an optional `:.N` precision.
fn placeholder(inner: &str) -> Option<(Option<usize>, Option<usize>)> {
    let (index, spec) = match inner.split_once(':') {
        Some((i, s)) => (i, Some(s)),
        None => (inner, None),
    };
    let index = if index.is_empty() { None } else { Some(index.parse().ok()?) };
    let precision = match spec {
        None => None,
        Some(s) => Some(s.strip_prefix('.')?.parse().ok()?),
    };
    Some((index, precision))
}

/// The text in the current language: `tr!("Alle Charaktere")`.
#[macro_export]
macro_rules! tr {
    ($de:literal) => {
        $crate::i18n::tr($de)
    };
    ($de:literal, $ctx:literal) => {
        $crate::i18n::tr_ctx($ctx, $de)
    };
}

/// The text in the current language with values: `trf!("{} Kills", n)`. The values only need
/// `Display`; `{:.1}` gives a precision.
#[macro_export]
macro_rules! trf {
    ($de:literal $(, $arg:expr)* $(,)?) => {
        $crate::i18n::fill($crate::i18n::tr($de), &[$(&$arg as &dyn ::std::fmt::Display),*])
    };
}

/// A number with a decimal point (`format!("{:.1}")`) as the language writes it: a comma
/// except in English.
pub fn decimal(s: &str) -> String {
    if lang() == Lang::En {
        s.to_string()
    } else {
        s.replace('.', ",")
    }
}

/// The translation files, one per part of the program.
const FILES: &[(&str, &str)] = &[
    ("app", include_str!("../assets/i18n/app.txt")),
    ("ui", include_str!("../assets/i18n/ui.txt")),
    ("market", include_str!("../assets/i18n/market.txt")),
    ("engine", include_str!("../assets/i18n/engine.txt")),
    ("notify", include_str!("../assets/i18n/notify.txt")),
    ("overlay", include_str!("../assets/i18n/overlay.txt")),
];

/// One block of a translation file: the German text and its translations, with the line of
/// its `de:`.
struct Entry {
    #[cfg_attr(not(test), allow(dead_code))]
    line: usize,
    de: String,
    /// The context of a `tr!(…, "ctx")`, empty for none.
    ctx: String,
    tr: [Option<String>; 3],
}

/// Reads a translation file; the errors name the line.
fn parse(text: &str) -> (Vec<Entry>, Vec<String>) {
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    let mut cur: Option<Entry> = None;
    let finish = |cur: &mut Option<Entry>, entries: &mut Vec<Entry>| {
        if let Some(e) = cur.take() {
            entries.push(e);
        }
    };
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            finish(&mut cur, &mut entries);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let Some((code, value)) = line.split_once(": ").or_else(|| line.strip_suffix(':').map(|c| (c, ""))) else {
            errors.push(format!("Zeile {}: kein „de:“, „en:“, „fr:“ oder „es:“ am Anfang", n + 1));
            continue;
        };
        let value = unescape(value);
        match (code, &mut cur) {
            ("de", _) => {
                if cur.is_some() {
                    errors.push(format!("Zeile {}: neues „de:“ ohne Leerzeile davor", n + 1));
                }
                finish(&mut cur, &mut entries);
                cur = Some(Entry { line: n + 1, de: value, ctx: String::new(), tr: [None, None, None] });
            }
            ("ctx", Some(e)) => e.ctx = value,
            (c, Some(e)) if Lang::from_code(c).and_then(|l| l.column()).is_some() && c.len() == 2 => {
                let col = Lang::from_code(c).and_then(|l| l.column()).unwrap();
                if e.tr[col].is_some() {
                    errors.push(format!("Zeile {}: „{}:“ zweimal im selben Block", n + 1, c));
                }
                e.tr[col] = Some(value);
            }
            (c, None) => errors.push(format!("Zeile {}: „{}:“ ohne „de:“ davor", n + 1, c)),
            (c, Some(_)) => errors.push(format!("Zeile {}: unbekannte Sprache „{}“", n + 1, c)),
        }
    }
    finish(&mut cur, &mut entries);
    (entries, errors)
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

type Tables = (HashMap<&'static str, [&'static str; 3]>, HashMap<(&'static str, &'static str), [&'static str; 3]>);

/// All translations by German text, and those with a context by (context, German text), read
/// once.
fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let (mut plain, mut ctx) = (HashMap::new(), HashMap::new());
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        for (_, text) in FILES {
            for e in parse(text).0 {
                let [en, fr, es] = e.tr.map(|t| leak(t.unwrap_or_default()));
                if e.ctx.is_empty() {
                    plain.insert(leak(e.de), [en, fr, es]);
                } else {
                    ctx.insert((leak(e.ctx), leak(e.de)), [en, fr, es]);
                }
            }
        }
        (plain, ctx)
    })
}

fn table() -> &'static HashMap<&'static str, [&'static str; 3]> {
    &tables().0
}

fn ctx_table() -> &'static HashMap<(&'static str, &'static str), [&'static str; 3]> {
    &tables().1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    #[test]
    fn fill_puts_the_values_in() {
        assert_eq!(fill("{} Kills in {}", &[&12, &"Prontera"]), "12 Kills in Prontera");
        assert_eq!(fill("{1} en {0}", &[&"a", &"b"]), "b en a");
        assert_eq!(fill("{:.1} % und {:.0}", &[&45.67, &2.4f64]), "45.7 % und 2");
        assert_eq!(fill("{1:.2}/{0}", &[&1, &3.14159]), "3.14/1");
        assert_eq!(fill("{{}} {}", &[&7]), "{} 7");
        assert_eq!(fill("ohne Wert {name}", &[]), "ohne Wert {name}");
        assert_eq!(fill("zu wenig {} {}", &[&1]), "zu wenig 1 ");
    }

    #[test]
    fn languages_come_from_codes_and_windows_tags() {
        assert_eq!(Lang::from_code("fr-CA"), Some(Lang::Fr));
        assert_eq!(Lang::from_code("es_MX.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::from_code("EN"), Some(Lang::En));
        assert_eq!(Lang::from_code("de"), Some(Lang::De));
        assert_eq!(Lang::from_code("it-IT"), None);
        assert_eq!(Lang::from_code("auto"), None);
        assert_eq!(resolve("fr"), Lang::Fr);
    }

    #[test]
    fn german_is_the_text_itself() {
        assert_eq!(tr_in(Lang::De, "irgendein Text, den es nicht gibt"), "irgendein Text, den es nicht gibt");
        assert_eq!(tr_in(Lang::Fr, "irgendein Text, den es nicht gibt"), "irgendein Text, den es nicht gibt");
    }

    #[test]
    fn blocks_are_read() {
        let (entries, errors) = parse("# Kommentar\nde: Eins\\nZwei\nen: One\\nTwo\nfr: Un\nes: Uno\n\nde: Leer\nen: Empty\nfr: Vide\nes: Vacío\n");
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].de, "Eins\nZwei");
        assert_eq!(entries[0].tr[0].as_deref(), Some("One\nTwo"));
        assert_eq!(entries[1].tr[2].as_deref(), Some("Vacío"));
        let (_, errors) = parse("en: One\n");
        assert_eq!(errors.len(), 1);
        let (entries, errors) = parse("de: Heal-Pots\nctx: Overlay\nen: Heal pots\nfr: Pots soin\nes: Poc. cura\n");
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(entries[0].ctx, "Overlay");
    }

    #[test]
    fn literals_and_contexts_are_found() {
        assert_eq!(literal_rest(r#""a\"b", "Ctx")"#).map(|(t, r)| (t, r.to_string())), Some(("a\"b".to_string(), r#", "Ctx")"#.to_string())));
        // A backslash at the end of a line drops the line break and the blanks after it.
        assert_eq!(literal("  \"zwei\\\n   Zeilen\""), Some("zweiZeilen".to_string()));
        assert_eq!(literal(r##"r#"roh "x""#"##), Some(r#"roh "x""#.to_string()));
    }

    /// A `tr!`/`trf!` text found in the code.
    struct Use {
        file: String,
        line: usize,
        text: String,
        ctx: String,
        format: bool,
    }

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// The string literal at the start of `s` (after blanks), unescaped as Rust does.
    fn literal(s: &str) -> Option<String> {
        literal_rest(s).map(|(t, _)| t)
    }

    /// The same, and what follows its closing quote.
    fn literal_rest(s: &str) -> Option<(String, &str)> {
        let s = s.trim_start();
        if let Some(raw) = s.strip_prefix('r') {
            let hashes = raw.chars().take_while(|c| *c == '#').count();
            let body = raw[hashes..].strip_prefix('"')?;
            let close = format!("\"{}", "#".repeat(hashes));
            let end = body.find(&close)?;
            return Some((body[..end].to_string(), &body[end + close.len()..]));
        }
        let body = s.strip_prefix('"')?;
        let mut chars = body.char_indices().peekable();
        let mut out = String::new();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => return Some((out, &body[i + 1..])),
                '\\' => match chars.next()?.1 {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    'u' => {
                        let hex: String = chars.by_ref().skip(1).map(|(_, c)| c).take_while(|c| *c != '}').collect();
                        out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                    }
                    'x' => {
                        let hex: String = chars.by_ref().take(2).map(|(_, c)| c).collect();
                        out.push(u8::from_str_radix(&hex, 16).ok()? as char);
                    }
                    '\n' | '\r' => {
                        while chars.peek().is_some_and(|(_, c)| c.is_whitespace()) {
                            chars.next();
                        }
                    }
                    _ => return None,
                },
                c => out.push(c),
            }
        }
        None
    }

    fn uses() -> (Vec<Use>, Vec<String>) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        rust_files(&root.join("src"), &mut files);
        files.sort();
        let mut out = Vec::new();
        let mut bad = Vec::new();
        for f in files {
            // This file shows the macros in its examples and searches for them.
            if f.ends_with("i18n.rs") {
                continue;
            }
            let Ok(src) = std::fs::read_to_string(&f) else { continue };
            let name = f.strip_prefix(root).unwrap_or(&f).display().to_string().replace('\\', "/");
            for (pat, format) in [("tr!(", false), ("trf!(", true)] {
                let mut from = 0;
                while let Some(i) = src[from..].find(pat).map(|i| i + from) {
                    from = i + pat.len();
                    // "trf!(" contains no "tr!(", but "xtr!(" is another macro.
                    if src[..i].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let line_start = src[..i].rfind('\n').map_or(0, |p| p + 1);
                    if src[line_start..i].contains("//") {
                        continue;
                    }
                    let line = src[..i].matches('\n').count() + 1;
                    match literal_rest(&src[from..]) {
                        Some((text, rest)) => {
                            // tr!("Text", "Kontext"): a second text is the context.
                            let ctx = match rest.trim_start().strip_prefix(',') {
                                Some(more) if !format => literal(more).unwrap_or_default(),
                                _ => String::new(),
                            };
                            out.push(Use { file: name.clone(), line, text, ctx, format })
                        }
                        None => bad.push(format!("{name}:{line}: {pat} ohne Text in Anführungszeichen")),
                    }
                }
            }
        }
        (out, bad)
    }

    /// The placeholders of a text, by index (`{}` counted in order).
    fn holes(t: &str) -> Option<BTreeSet<usize>> {
        let mut set = BTreeSet::new();
        let mut next = 0;
        let mut rest = t;
        while let Some(i) = rest.find(['{', '}']) {
            let tail = &rest[i..];
            if tail.starts_with("{{") || tail.starts_with("}}") {
                rest = &tail[2..];
                continue;
            }
            if tail.starts_with('}') {
                return None;
            }
            let end = tail.find('}')?;
            let (index, _) = placeholder(&tail[1..end])?;
            set.insert(index.unwrap_or_else(|| {
                next += 1;
                next - 1
            }));
            rest = &tail[end + 1..];
        }
        Some(set)
    }

    #[test]
    fn every_text_has_its_translations() {
        let mut problems = Vec::new();
        let mut blocks: BTreeMap<(String, String), (String, usize, [Option<String>; 3])> = BTreeMap::new();
        for (part, text) in FILES {
            let (entries, errors) = parse(text);
            for e in errors {
                problems.push(format!("assets/i18n/{part}.txt {e}"));
            }
            for e in entries {
                let key = (e.ctx.clone(), e.de.clone());
                if let Some((p, l, tr)) = blocks.get(&key) {
                    if *tr != e.tr {
                        problems.push(format!("assets/i18n/{part}.txt Zeile {}: derselbe Text steht schon anders übersetzt in {p}.txt Zeile {l}: {:?}", e.line, e.de));
                    }
                    continue;
                }
                blocks.insert(key, (part.to_string(), e.line, e.tr));
            }
        }
        let (uses, bad) = uses();
        problems.extend(bad);
        let mut used = BTreeSet::new();
        for u in &uses {
            used.insert((u.ctx.clone(), u.text.clone()));
            if u.format && holes(&u.text).is_none() {
                problems.push(format!("{}:{}: trf! kann nur {{}}, {{0}}, {{:.1}} und {{0:.1}}, nicht diese Platzhalter: {:?}", u.file, u.line, u.text));
            }
            let Some((part, line, tr)) = blocks.get(&(u.ctx.clone(), u.text.clone())) else {
                let ctx = if u.ctx.is_empty() { String::new() } else { format!(" (ctx: {})", u.ctx) };
                problems.push(format!("{}:{}: keine Übersetzung in assets/i18n/*.txt für {:?}{ctx}", u.file, u.line, u.text));
                continue;
            };
            for (lang, t) in [Lang::En, Lang::Fr, Lang::Es].iter().zip(tr) {
                match t {
                    None => problems.push(format!("assets/i18n/{part}.txt Zeile {line}: „{}:“ fehlt ({}:{})", lang.code(), u.file, u.line)),
                    Some(t) if t.trim().is_empty() && !u.text.trim().is_empty() => problems.push(format!("assets/i18n/{part}.txt Zeile {line}: „{}:“ ist leer", lang.code())),
                    Some(t) if u.format && holes(t) != holes(&u.text) => {
                        problems.push(format!("assets/i18n/{part}.txt Zeile {line}: „{}:“ hat andere Platzhalter als der deutsche Text ({}:{})", lang.code(), u.file, u.line))
                    }
                    _ => {}
                }
            }
        }
        for (key @ (_, de), (part, line, _)) in &blocks {
            if !used.contains(key) {
                problems.push(format!("assets/i18n/{part}.txt Zeile {line}: kein tr!/trf! im Code hat diesen Text (geändert oder entfernt?): {de:?}"));
            }
        }
        assert!(problems.is_empty(), "{} Probleme mit den Übersetzungen:\n{}", problems.len(), problems.join("\n"));
    }
}
