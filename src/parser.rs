use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ParserConfig {
    pub line_filter: String,
    pub ignore_filter: String,
    pub base_keywords: Vec<String>,
    pub job_keywords: Vec<String>,
    pub custom_regex: String,
}

impl Default for ParserConfig {
    fn default() -> Self {
        Self {
            line_filter: r"(?i)(e\s?x\s?p|erfahr|experience)".into(),
            ignore_filter: r"\s:".into(),
            base_keywords: vec!["base".into(), "basis".into(), "8ase".into()],
            job_keywords: vec!["job".into(), "j0b".into(), "gob".into(), "yob".into(), "90b".into()],
            custom_regex: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ExpGain {
    pub base: u64,
    pub job: u64,
}

pub struct ExpParser {
    filter: Option<Regex>,
    ignore: Option<Regex>,
    base_before: Regex,
    base_after: Regex,
    job_before: Regex,
    job_after: Regex,
    base_kw: Regex,
    job_kw: Regex,
    custom: Option<Regex>,
    ro_zero: Regex,
}

/// Which counter an RO Zero battle-log line feeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RoKind {
    Base,
    Job,
}

const SEP: &[char] = &['.', ',', ';', ':', '\'', '’', ')', '/'];
/// Characters OCR returns for the quotes around RO Zero EXP numbers.
const QUOTES: &[char] = &['\'', '’', '‘', '`', '´', '"', '“', '”'];
/// RO Zero battle log: the words before the number (none in English and German), the number
/// (opened and closed by quotes, which OCR may drop or garble), the words after it.
const RO_ZERO: &str = r"^([^\d]*?)[^\p{L}\p{N}\s]{0,3}(\d{1,3}(?:[.,] ?\d{3})+|\d+)[^\p{L}\p{N}\s]{0,3}\s*([^\d\s].*)?$";
/// Letters of the RO Zero EXP messages in every language of the client written in Latin letters,
/// before and after the number, accents dropped: English as the client prints it ("1056' EXP
/// received"), the others from its message table (`MSI_GOT_EXPERIENCE_POINT_INT64` and
/// `MSI_GOT_JOB_EXPERIENCE_POINT_INT64` of `data\msgstringtable_ml.csv`; the German client prints
/// "7884' EXP erhalten." as written there).
const RO_LINES: &[(&str, &str, RoKind)] = &[
    ("", "expreceived", RoKind::Base),
    ("", "jobexpreceived", RoKind::Job),
    // The table's English.
    ("gained", "exp", RoKind::Base),
    ("gained", "jobexp", RoKind::Job),
    // German: "%lld EXP erhalten.", "%lld Job-EXP erhalten."
    ("", "experhalten", RoKind::Base),
    ("", "jobexperhalten", RoKind::Job),
    // French: "Expérience %lld obtenue", "Expérience de métier %lld obtenue".
    ("experience", "obtenue", RoKind::Base),
    ("experiencedemetier", "obtenue", RoKind::Job),
    // Spanish: "Has obtenido %lld de EXP", "Has obtenido %lld de EXP de oficio".
    ("hasobtenido", "deexp", RoKind::Base),
    ("hasobtenido", "deexpdeoficio", RoKind::Job),
    // Latin American Spanish: "EXP base %lld obtenida", "EXP de oficio %lld obtenida".
    ("expbase", "obtenida", RoKind::Base),
    ("expdeoficio", "obtenida", RoKind::Job),
    // Portuguese: "EXP %lld obtida", "EXP de Classe %lld obtida".
    ("exp", "obtida", RoKind::Base),
    ("expdeclasse", "obtida", RoKind::Job),
    // Indonesian: "Mendapatkan %lld EXP", "Mendapatkan %lld Job EXP".
    ("mendapatkan", "exp", RoKind::Base),
    ("mendapatkan", "jobexp", RoKind::Job),
    // Turkish: "%lld EXP kazandınız", "Meslek EXP +%lld".
    ("", "expkazandiniz", RoKind::Base),
    ("meslekexp", "", RoKind::Job),
];
/// OCR edits tolerated in the message words (insertions, deletions, swaps); one more for every
/// eight letters beyond sixteen.
const RO_MAX_EDITS: usize = 2;
const NUM: &str = r"(\d{1,3}(?:(?:\s?[.,;:'’)/]\s?|\s{1,2})\d{3})+|\d+)";

fn kw_alt(words: &[String]) -> String {
    let parts: Vec<String> = words
        .iter()
        .map(|w| w.trim())
        .filter(|w| !w.is_empty())
        .map(regex::escape)
        .collect();
    if parts.is_empty() {
        "(?:\u{0}nevermatch)".into()
    } else {
        format!("(?:{})", parts.join("|"))
    }
}

fn opt_regex(s: &str, what: &str) -> Result<Option<Regex>, String> {
    if s.trim().is_empty() {
        Ok(None)
    } else {
        Regex::new(s)
            .map(Some)
            .map_err(|e| format!("{}: {}", what, e))
    }
}

/// A lowercase letter without its accent ("é" "e", "ı" "i"), as the messages in `RO_LINES` are
/// written; OCR reads the accents now and then and leaves them out at other times.
pub(crate) fn plain(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ı' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ş' => 's',
        'ğ' => 'g',
        _ => c,
    }
}

fn to_num(s: &str) -> Option<u64> {
    let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.is_empty() || d.len() > 15 {
        None
    } else {
        d.parse().ok()
    }
}

pub fn fix_ocr_digits(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let is_d = |c: char| c.is_ascii_digit();
    let is_sep = |c: char| c == ',' || c == '.';
    let mut out = chars.clone();
    for i in 0..chars.len() {
        let c = chars[i];
        let rep = match c {
            'O' | 'o' | 'Q' | 'D' => '0',
            'l' | 'I' | '|' | 'i' | 'L' => '1',
            'Z' => '2',
            'S' => '5',
            'B' => '8',
            _ => continue,
        };
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        let next = chars.get(i + 1).copied();
        let prev_num = match prev {
            Some(p) if is_d(p) => true,
            Some(p) if is_sep(p) => i >= 2 && is_d(chars[i - 2]),
            _ => false,
        };
        let next_num = match next {
            Some(n) if is_d(n) => true,
            Some(n) if is_sep(n) => chars.get(i + 2).map_or(false, |c| is_d(*c)),
            _ => false,
        };
        let next_end = next.map_or(true, |n| n.is_whitespace() || is_sep(n) || n == ')' || QUOTES.contains(&n));
        if prev_num && (next_num || next_end) {
            out[i] = rep;
        } else if next_num && prev.map_or(true, |p| p.is_whitespace() || p == '+' || QUOTES.contains(&p)) {
            let mut j = i + 1;
            let mut digits = 0;
            while j < chars.len() && (is_d(chars[j]) || is_sep(chars[j])) {
                if is_d(chars[j]) {
                    digits += 1;
                }
                j += 1;
            }
            if digits >= 2 {
                out[i] = rep;
            }
        }
    }
    out.into_iter().collect()
}

fn truncated_before(before: &str) -> bool {
    let mut it = before.chars().rev();
    match it.next() {
        None => false,
        Some(c) if c.is_ascii_digit() => true,
        Some(c) if SEP.contains(&c) || c == '-' => it.next().map_or(false, |d| d.is_ascii_digit()),
        _ => false,
    }
}

fn continues_after(rest: &str) -> bool {
    let mut it = rest.chars();
    match it.next() {
        None => false,
        Some(c) if c.is_ascii_digit() || c.is_alphabetic() => true,
        Some(c) if SEP.contains(&c) => {
            let rest2: String = it.take(3).collect();
            let t = rest2.trim_start_matches(|c: char| SEP.contains(&c) || c == ' ');
            t.starts_with(|c: char| c.is_ascii_digit())
        }
        Some(c) if c.is_whitespace() => {
            let t = rest.trim_start();
            let gap = rest.len() - t.len();
            let d = t.chars().take_while(|c| c.is_ascii_digit()).count();
            gap <= 2 && d == 3 && !t[d..].starts_with(|c: char| c.is_alphabetic())
        }
        _ => false,
    }
}

impl ExpParser {
    pub fn new(cfg: &ParserConfig) -> Result<Self, String> {
        let b = kw_alt(&cfg.base_keywords);
        let j = kw_alt(&cfg.job_keywords);
        let mk = |p: String| Regex::new(&p).map_err(|e| e.to_string());
        let custom = opt_regex(&cfg.custom_regex, "Eigene Regex")?;
        if let Some(c) = &custom {
            let names: Vec<&str> = c.capture_names().flatten().collect();
            if !names.contains(&"base") && !names.contains(&"job") {
                return Err("Eigene Regex braucht eine Gruppe (?P<base>…) und/oder (?P<job>…)".into());
            }
        }
        Ok(Self {
            filter: opt_regex(&cfg.line_filter, "Zeilenfilter")?,
            ignore: opt_regex(&cfg.ignore_filter, "Ignorierfilter")?,
            base_before: mk(format!(r"(?i){NUM}\s*[,.]?\s*\+?\s*{b}"))?,
            base_after: mk(format!(r"(?i){b}[^\d\n]{{0,24}}?{NUM}"))?,
            job_before: mk(format!(r"(?i){NUM}\s*[,.]?\s*\+?\s*{j}"))?,
            job_after: mk(format!(r"(?i){j}[^\d\n]{{0,24}}?{NUM}"))?,
            base_kw: mk(format!(r"(?i){b}"))?,
            job_kw: mk(format!(r"(?i){j}"))?,
            custom,
            ro_zero: mk(RO_ZERO.into())?,
        })
    }

    /// Recognises an RO Zero EXP line in any language of the client (`1056' EXP received`, `'212'
    /// Job EXP received`, `7884' EXP erhalten.`, `RO_LINES`) and returns its number text and kind.
    /// The words before and after the number are matched by edit distance so OCR slips stay
    /// readable; a line that fits a base and a job message alike is none. A line that starts with
    /// a name (chat) has letters before its number that no message has.
    fn ro_zero<'a>(&self, line: &'a str) -> Option<(&'a str, RoKind)> {
        let caps = self.ro_zero.captures(line)?;
        let num = caps.get(2)?;
        let rest = caps.get(3).map_or("", |m| m.as_str());
        if rest.chars().filter(|c| c.is_ascii_digit()).count() > 1 {
            return None;
        }
        let letters = |s: &str| -> String { s.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).map(plain).collect() };
        let ahead = &line[..num.start()];
        let (head, tail) = (letters(ahead), letters(rest));
        // The fewest edits to a base and to a job message.
        let (mut base, mut job) = (usize::MAX, usize::MAX);
        for &(pre, post, kind) in RO_LINES {
            // Without words before the number only its quotes stand there.
            if pre.is_empty() && (!head.is_empty() || ahead.chars().count() > 3) {
                continue;
            }
            let d = strsim::osa_distance(&head, pre) + strsim::osa_distance(&tail, post);
            if d > RO_MAX_EDITS + (pre.len() + post.len()).saturating_sub(16) / 8 {
                continue;
            }
            let best = if kind == RoKind::Base { &mut base } else { &mut job };
            *best = (*best).min(d);
        }
        let kind = match base.min(job) {
            usize::MAX => return None,
            _ if base == job => return None,
            d if d == base => RoKind::Base,
            _ => RoKind::Job,
        };
        Some((num.as_str(), kind))
    }

    fn first(re: &Regex, s: &str, after_mode: bool) -> Result<Option<u64>, ()> {
        let Some(m) = re.captures(s).and_then(|c| c.get(1)) else {
            return Ok(None);
        };
        if truncated_before(&s[..m.start()]) {
            return Err(());
        }
        if after_mode && continues_after(&s[m.end()..]) {
            return Err(());
        }
        Ok(to_num(m.as_str()))
    }

    fn matches_ignore(&self, line: &str) -> bool {
        self.ignore.as_ref().map_or(false, |ig| ig.is_match(line))
    }

    /// True for RO Zero battle-log EXP lines. They start with the number, so they are never chat.
    pub fn is_battle_log(&self, raw: &str) -> bool {
        self.ro_zero(&fix_ocr_digits(raw.trim())).is_some()
    }

    /// True for lines that must never count, e.g. player chat. Battle-log lines are exempt, so OCR
    /// noise like a trailing " :" cannot hide them.
    pub fn is_ignored(&self, raw: &str) -> bool {
        self.matches_ignore(raw) && !self.is_battle_log(raw)
    }

    pub fn parse(&self, raw: &str) -> Option<ExpGain> {
        let line = fix_ocr_digits(raw.trim());
        if line.is_empty() {
            return None;
        }
        if let Some(c) = &self.custom {
            if self.matches_ignore(&line) {
                return None;
            }
            let caps = c.captures(&line)?;
            let base = caps.name("base").and_then(|m| to_num(m.as_str())).unwrap_or(0);
            let job = caps.name("job").and_then(|m| to_num(m.as_str())).unwrap_or(0);
            return if base + job > 0 { Some(ExpGain { base, job }) } else { None };
        }
        if let Some((num, kind)) = self.ro_zero(&line) {
            // RO never prints leading zeros, so "074" is a misread "974" and must not count as 74.
            let n = to_num(num).filter(|n| *n > 0 && !num.starts_with('0'))?;
            return Some(match kind {
                RoKind::Base => ExpGain { base: n, job: 0 },
                RoKind::Job => ExpGain { base: 0, job: n },
            });
        }
        if self.matches_ignore(&line) {
            return None;
        }
        if let Some(f) = &self.filter {
            if !f.is_match(&line) {
                return None;
            }
        }
        let bb = Self::first(&self.base_before, &line, false);
        let jb = Self::first(&self.job_before, &line, false);
        let ba = Self::first(&self.base_after, &line, true);
        let ja = Self::first(&self.job_after, &line, true);
        let count = |a: &Result<Option<u64>, ()>, b: &Result<Option<u64>, ()>| {
            matches!(a, Ok(Some(_)) | Err(_)) as u8 + matches!(b, Ok(Some(_)) | Err(_)) as u8
        };
        let (pa, pb) = if count(&ba, &ja) > count(&bb, &jb) { (ba, ja) } else { (bb, jb) };
        let (Ok(b), Ok(j)) = (pa, pb) else {
            return None;
        };
        if (b.is_none() && self.base_kw.is_match(&line)) || (j.is_none() && self.job_kw.is_match(&line)) {
            return None;
        }
        let (base, job) = (b.unwrap_or(0), j.unwrap_or(0));
        if base + job == 0 {
            None
        } else {
            Some(ExpGain { base, job })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p() -> ExpParser {
        ExpParser::new(&ParserConfig::default()).unwrap()
    }

    fn g(base: u64, job: u64) -> Option<ExpGain> {
        Some(ExpGain { base, job })
    }

    #[test]
    fn number_before_keyword() {
        assert_eq!(p().parse("You gained 1,234 Base EXP and 567 Job EXP."), g(1234, 567));
        assert_eq!(p().parse("You gained 1,234 Base EXP."), g(1234, 0));
        assert_eq!(p().parse("You gained 98 Job EXP"), g(0, 98));
        assert_eq!(p().parse("Erhalten: 17.801.700 Basis-EXP, 2.000 Job-EXP"), g(17_801_700, 2000));
    }

    #[test]
    fn number_after_keyword() {
        assert_eq!(p().parse("Base EXP 1,234 Job EXP 567"), g(1234, 567));
        assert_eq!(p().parse("Experience gained: Base 12,345 / Job 6,789"), g(12345, 6789));
        assert_eq!(p().parse("Base EXP +1.234.567, Job EXP +89"), g(1_234_567, 89));
        assert_eq!(p().parse("[EXP] Base: 250 Job: 125"), g(250, 125));
        assert_eq!(p().parse("EXP acquired - Base 45 Job 30"), g(45, 30));
    }

    #[test]
    fn big_numbers_and_spaces() {
        assert_eq!(p().parse("Base EXP + 835.891.572.900"), g(835_891_572_900, 0));
        assert_eq!(p().parse("You gained 1 234 567 Base EXP"), g(1_234_567, 0));
    }

    #[test]
    fn ocr_noise() {
        assert_eq!(p().parse("You gained 1,2O4 Base EXP and 5l7 Job EXP"), g(1204, 517));
        assert_eq!(p().parse("You gained 1,234 BASE EXP and 567 JOB EXP"), g(1234, 567));
        assert_eq!(p().parse("You gained 1,234 8ase EXP"), g(1234, 0));
    }

    #[test]
    fn garbled_numbers_are_unreadable_not_wrong() {
        assert_eq!(p().parse("You gained 489215.300 Base EXP and 31,204,100.Job EXP."), None);
        assert_eq!(p().parse("You gained 37/900,200 Base EXP and 22,310,400 Job EXP."), g(37_900_200, 22_310_400));
        assert_eq!(p().parse("Experience gained: Base 48,215 300 / Job 31,204,100"), g(48_215_300, 31_204_100));
        assert_eq!(p().parse("You gained 61,442 700 Base EXP and 40,118,900 Job EXP."), g(61_442_700, 40_118_900));
        assert_eq!(p().parse("You gained 37,900,200 Base EXP. and 22,310,400 Job EXP."), g(37_900_200, 22_310_400));
    }

    #[test]
    fn tesseract_comma_variants() {
        let cases: &[(&str, Option<ExpGain>)] = &[
            ("Experience gained: Base 37,900,200 / Job 22;310 400", g(37_900_200, 22_310_400)),
            ("Experience gained: Base 37,900,200 / Job 22)310 400", g(37_900_200, 22_310_400)),
            ("Experience gained: Base 37,900,200 / Job 22,310, 400", g(37_900_200, 22_310_400)),
            ("Experience gained: Base 37 900/200 / Job 22,310,400", g(37_900_200, 22_310_400)),
            ("Experience gained: Base 48 215.300 / Job 31,204,100", g(48_215_300, 31_204_100)),
            ("Experience gained: Base 48,215 300 / Job31,204,100", g(48_215_300, 31_204_100)),
            ("Experience gained: Base 37,900,200 7 Job 22,310 400", g(37_900_200, 22_310_400)),
            ("Experience gained: Base 37,900,2007 Job 22,310 400", None),
            ("Experience gained: Base 48,215 300 / Joby3L,204,100", g(48_215_300, 31_204_100)),
            ("Experience gained: Base 48,215 300 / Job 31,2049100", None),
            ("Experience gained: Base 48,215 300 / Job 31,/204:100", None),
            ("Expenence gained: Base 61442 700 / Job 40,118 900", None),
            ("Experience gained: Base 61,442  700 / Job 40,118,900", g(61_442_700, 40_118_900)),
            ("You gained 61,442,700 Base EXP and 40,118, 900 Job EXP.", g(61_442_700, 40_118_900)),
            ("You gained 1,234Base EXP", g(1234, 0)),
            ("Experience gained: Base 37 ,900,200,/ Job 22,310,400", g(37_900_200, 22_310_400)),
            ("You gained 48,215 300,Base EXP and 31,204,100Job EXP.", g(48_215_300, 31_204_100)),
            ("You gained 48,215,300 Base EXP and 31,204,100 gob EXP.", g(48_215_300, 31_204_100)),
        ];
        for (l, want) in cases {
            assert_eq!(p().parse(l), *want, "{}", l);
        }
    }

    #[test]
    fn rejects_non_exp_lines() {
        assert_eq!(p().parse("Picked up Jellopy x 3"), None);
        assert_eq!(p().parse("Critical damage 12,345"), None);
        assert_eq!(p().parse("Seller123 : selling base exp 1000 manual"), None);
        assert_eq!(p().parse("[Party] Robert : job 50 exp now"), None);
        assert_eq!(p().parse("Kafra Lover :need party exp 1234 base pls"), None);
        assert_eq!(p().parse("EXP boost active"), None);
        assert_eq!(p().parse(""), None);
    }

    #[test]
    fn custom_regex() {
        let cfg = ParserConfig {
            custom_regex: r"(?i)gained\s+(?P<base>[\d.,]+)\s*/\s*(?P<job>[\d.,]+)".into(),
            ..Default::default()
        };
        let p = ExpParser::new(&cfg).unwrap();
        assert_eq!(p.parse("You gained 1.000 / 500"), g(1000, 500));
        let bad = ParserConfig { custom_regex: r"(\d+)".into(), ..Default::default() };
        assert!(ExpParser::new(&bad).is_err());
    }

    #[test]
    fn ro_zero_battle_log() {
        let cases: &[(&str, Option<ExpGain>)] = &[
            ("1056' EXP received", g(1056, 0)),
            ("'1056' EXP received", g(1056, 0)),
            ("'212' Job EXP received", g(0, 212)),
            ("212' Job EXP received", g(0, 212)),
            ("'212'Job EXP received", g(0, 212)),
            ("1056'EXPreceived", g(1056, 0)),
            ("12,345' EXP received", g(12_345, 0)),
            ("1.234.567' EXP received", g(1_234_567, 0)),
            ("'1, 234' Job EXP received", g(0, 1234)),
        ];
        for (l, want) in cases {
            assert_eq!(p().parse(l), *want, "{}", l);
        }
    }

    #[test]
    fn ro_zero_ocr_slips() {
        let cases: &[(&str, Option<ExpGain>)] = &[
            ("'1O56' EXP recieved", g(1056, 0)),
            ("1O5l' EXP received", g(1051, 0)),
            ("‘'690' Job EXP received", g(0, 690)),
            ("2099\" EXP received", g(2099, 0)),
            ("2099 EXP received", g(2099, 0)),
            ("’555’ Job EXP received", g(0, 555)),
            ("1056' EXP received :", g(1056, 0)),
            ("'395' Job EXP received (<", g(0, 395)),
            ("1982' EXP received ‘a", g(1982, 0)),
            ("'212' lob EXP received", g(0, 212)),
            ("'212' Iob EXP received", g(0, 212)),
            ("'212' J0b EXP received", g(0, 212)),
            ("'212' ]ob EXP received", g(0, 212)),
            ("'212' ob EXP received", g(0, 212)),
            ("'212' Jab EXF received", g(0, 212)),
            ("1056' EKP receivcd", g(1056, 0)),
            ("1056' EXP rece1ved", g(1056, 0)),
        ];
        for (l, want) in cases {
            assert_eq!(p().parse(l), *want, "{}", l);
        }
    }

    #[test]
    fn ro_zero_rejects_other_lines() {
        for l in [
            "'O74' Job EXP received",
            "074' Job EXP received",
            "0' EXP received",
            "12,34' EXP received",
            "1056' EXP received '212' Job EXP received",
            "1056' EXP received 12",
            "'212' Job EXP",
            "EXP received",
            "1000' Zeny received",
            "Robert : 1056' EXP received",
            "System Message: Vending View feature is currently ON. (/showshop)",
            "You cannot send the same message more than three times consecutively.",
            "Please move your equipment to the inventory. And close the equipment window.",
            "Press the Enter key to start chatting.",
        ] {
            assert_eq!(p().parse(l), None, "{}", l);
        }
        assert!(!p().is_ignored("1056' EXP received :"));
        assert!(p().is_ignored("Robert : 1056' EXP received"));
    }

    /// The battle log of the clients in other languages: the German one as Windows OCR read the
    /// user's I-Farm-Everything on 2026-10-17 01:04 (the "Kampfmeldung" window; none of its lines
    /// counted before), the others as the client's message table writes them, with and without
    /// accents. The loot and buff lines around them, chat and Zeny count nothing.
    #[test]
    fn ro_zero_battle_log_in_every_language() {
        let cases: &[(&str, Option<ExpGain>)] = &[
            ("8168' EXP erhalten.", g(8168, 0)),
            ("1561' Job-EXP erhalten.", g(0, 1561)),
            ("1561' Job-EXP erhalten,", g(0, 1561)),
            ("11408' EXP erhalten.", g(11408, 0)),
            ("766' Job-EXP erhalten.", g(0, 766)),
            ("'7884' EXP erhaIten", g(7884, 0)),
            ("1.234.567' EXP erhalten.", g(1_234_567, 0)),
            ("Expérience 1234 obtenue", g(1234, 0)),
            ("Experience 1234 obtenue", g(1234, 0)),
            ("Expérience de métier 567 obtenue", g(0, 567)),
            ("Has obtenido 1234 de EXP", g(1234, 0)),
            ("Has obtenido 567 de EXP de oficio", g(0, 567)),
            ("EXP base 1234 obtenida", g(1234, 0)),
            ("EXP de oficio 567 obtenida", g(0, 567)),
            ("EXP 1234 obtida", g(1234, 0)),
            ("EXP de Classe 567 obtida", g(0, 567)),
            ("Mendapatkan 1234 EXP", g(1234, 0)),
            ("Mendapatkan 567 Job EXP", g(0, 567)),
            ("1234 EXP kazandınız", g(1234, 0)),
            ("1234 EXP kazandiniz", g(1234, 0)),
            ("Meslek EXP +567", g(0, 567)),
            ("Gained 1234 EXP", g(1234, 0)),
            ("Gained 567 Job EXP", g(0, 567)),
            ("Blaues Kraut x 1 erhalten", None),
            ("Hochrangiges Zeichen des Felsenzwergs x 1 erhalten", None),
            ("von Holycashcow Die SP-Regenerationsgeschwindigkeit wurde erhöht.", None),
            ("Bitte versuchen Sie es erneut, nachdem Sie die laufende Aktion (NPC-Dialog, Herstellung usw.)", None),
            ("1000' Zeny erhalten.", None),
            ("Robert : 7884' EXP erhalten.", None),
            ("Robert : Expérience 1234 obtenue", None),
            ("Robert : Has obtenido 1234 de EXP", None),
            ("8168' EXP erhalten. 1561' Job-EXP erhalten.", None),
            ("074' Job-EXP erhalten.", None),
        ];
        for (l, want) in cases {
            assert_eq!(p().parse(l), *want, "{}", l);
        }
        assert!(p().is_battle_log("8168' EXP erhalten."));
        assert!(!p().is_ignored("8168' EXP erhalten. :"));
        assert!(p().is_ignored("Robert : 8168' EXP erhalten."));
    }

    #[test]
    fn digit_fixer_leaves_words() {
        assert_eq!(fix_ocr_digits("Sonic Blow lvl 10"), "Sonic Blow lvl 10");
        assert_eq!(fix_ocr_digits("1,2O4 Base"), "1,204 Base");
        assert_eq!(fix_ocr_digits("gained l23 Base"), "gained 123 Base");
        assert_eq!(fix_ocr_digits("'1O56' EXP"), "'1056' EXP");
        assert_eq!(fix_ocr_digits("‘O74' Job"), "‘074' Job");
    }
}
