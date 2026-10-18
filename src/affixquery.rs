//! The text of the search by options ("Affix-Suche") as conditions. "atk 30 crit 5" and "30atk 5
//! crit" both ask for ATK +30 or more and CRIT +5 or more, each on an option of its own; a word
//! alone ("matk", "demon", "hydra") asks for an option or card with that word only. A piece has
//! up to four options, so a search takes several conditions, all of which must hold.
//!
//! A word counts from the start of a word of the option, so "atk" is not "MATK" and "crit" finds
//! "CRIT +5" and "Critical". A number is the least amount of that option, whatever its sign
//! ("demon 10" finds "Damage Taken from Demon Monsters -10%"); with "%" only percentages count.

use crate::trf;

/// The amount of a number: without its sign, and whether it was a percentage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Amount {
    pub value: f64,
    pub percent: bool,
}

/// One condition: an option (or card) with a word that starts with `word` (lower case; empty:
/// any option) and, when `min` is given, at least that amount.
#[derive(Debug, Clone, PartialEq)]
pub struct Term {
    pub word: String,
    pub min: Option<Amount>,
}

/// More conditions than four options with names of a few words need are not taken.
pub const MAX_TERMS: usize = 12;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    Num { amount: Amount, signed: bool },
}

fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '’')
}

/// Words and numbers of a text. A word runs over letters (and an apostrophe between letters,
/// "Swordsman's"); a number takes its sign, thousands ("1,000"), decimals and a "%" right after.
/// Everything else only separates them.
fn tokens(text: &str) -> Vec<Tok> {
    let c: Vec<char> = text.chars().collect();
    let digit = |i: usize| c.get(i).is_some_and(|x| x.is_ascii_digit());
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if c[i].is_alphabetic() {
            let mut w = String::new();
            while i < c.len() && (c[i].is_alphabetic() || (is_apostrophe(c[i]) && c.get(i + 1).is_some_and(|x| x.is_alphabetic()))) {
                if is_apostrophe(c[i]) {
                    w.push('\'');
                } else {
                    w.extend(c[i].to_lowercase());
                }
                i += 1;
            }
            out.push(Tok::Word(w));
        } else if digit(i) || (matches!(c[i], '+' | '-' | '−') && digit(i + 1)) {
            let signed = !digit(i);
            if signed {
                i += 1;
            }
            let mut n = String::new();
            loop {
                while digit(i) {
                    n.push(c[i]);
                    i += 1;
                }
                // "1,000": a comma with exactly three digits after it groups thousands.
                if c.get(i) == Some(&',') && (1..=3).all(|k| digit(i + k)) && !digit(i + 4) {
                    i += 1;
                    continue;
                }
                break;
            }
            if c.get(i) == Some(&'.') && digit(i + 1) {
                n.push('.');
                i += 1;
                while digit(i) {
                    n.push(c[i]);
                    i += 1;
                }
            }
            let percent = c.get(i) == Some(&'%');
            if percent {
                i += 1;
            }
            out.push(Tok::Num { amount: Amount { value: n.parse().unwrap_or(0.0), percent }, signed });
        } else {
            i += 1;
        }
    }
    out
}

/// The conditions of a search text. A number belongs to a word next to it: a number that starts
/// the text to the word after it, one that ends it to the word before it; the others to the word
/// after them when the text starts with a number ("30 atk 5 crit"), else to the word before them
/// ("atk 30 crit 5"), or to the word on their other side when that one has a number already
/// ("30 matk flee 16 magical 7"). A number without a word asks for any option with at least that
/// amount.
pub fn parse(text: &str) -> Vec<Term> {
    let toks = tokens(text);
    let n = toks.len();
    let is_num = |i: usize| matches!(toks.get(i), Some(Tok::Num { .. }));
    let before = is_num(0);
    let mut min: Vec<Option<Amount>> = vec![None; n];
    let mut taken: Vec<bool> = vec![false; n];
    // The number at `i` to the first of `sides` that is a word without a number yet.
    let mut give = |i: usize, sides: [Option<usize>; 2]| {
        let Some(Tok::Num { amount, .. }) = toks.get(i) else { return };
        if taken[i] {
            return;
        }
        if let Some(j) = sides.into_iter().flatten().find(|&j| matches!(toks.get(j), Some(Tok::Word(_))) && min[j].is_none()) {
            min[j] = Some(*amount);
            taken[i] = true;
        }
    };
    if n > 0 {
        give(0, [Some(1), None]);
        give(n - 1, [(n - 1).checked_sub(1), None]);
    }
    for i in 0..n {
        let (next, prev) = (Some(i + 1), i.checked_sub(1));
        give(i, if before { [next, prev] } else { [prev, next] });
    }
    let alone: Vec<bool> = (0..n).map(|i| is_num(i) && !taken[i]).collect();
    let mut out: Vec<Term> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let term = match t {
            Tok::Word(w) => Term { word: w.clone(), min: min[i] },
            Tok::Num { amount, .. } if alone[i] => Term { word: String::new(), min: Some(*amount) },
            Tok::Num { .. } => continue,
        };
        if !out.contains(&term) {
            out.push(term);
        }
    }
    out.truncate(MAX_TERMS);
    out
}

/// An option (or card) as the conditions see it: its words, and its amount (the first number
/// with a sign, "+30" of "ATK +30"; else the last number, "1" of "Crit Lv.1").
struct Line {
    words: Vec<String>,
    amount: Option<Amount>,
}

fn line(text: &str) -> Line {
    let toks = tokens(text);
    let nums = || toks.iter().filter_map(|t| if let Tok::Num { amount, signed } = t { Some((*amount, *signed)) } else { None });
    let amount = nums().find(|n| n.1).or_else(|| nums().last()).map(|n| n.0);
    let words = toks.into_iter().filter_map(|t| if let Tok::Word(w) = t { Some(w) } else { None }).collect();
    Line { words, amount }
}

impl Term {
    fn holds(&self, l: &Line) -> bool {
        (self.word.is_empty() || l.words.iter().any(|w| w.starts_with(&self.word)))
            && self.min.is_none_or(|m| l.amount.is_some_and(|a| a.value + 1e-9 >= m.value && (a.percent || !m.percent)))
    }
}

/// Whether a piece with these options and cards meets every condition (no conditions: any
/// piece). Each condition may be met by another option.
pub fn matches<'a>(terms: &[Term], lines: impl IntoIterator<Item = &'a str>) -> bool {
    let lines: Vec<Line> = lines.into_iter().map(line).collect();
    terms.iter().all(|t| lines.iter().any(|l| t.holds(l)))
}

/// The amount as written in the player's language ("30", "1,5", "5 %").
fn amount_text(a: Amount) -> String {
    let n = if a.value.fract() == 0.0 { format!("{}", a.value as u64) } else { crate::i18n::decimal(&format!("{}", a.value)) };
    if a.percent {
        format!("{n} %")
    } else {
        n
    }
}

/// Names of options the game writes in capitals ("ATK +30"), shown that way.
const CAPITALS: &[&str] = &["atk", "matk", "def", "mdef", "hit", "flee", "crit", "aspd", "str", "agi", "vit", "int", "dex", "luk", "hp", "sp", "mhp", "msp"];

/// How the search text was understood, for the line under the search box: "ATK ab 30 · CRIT ab
/// 5 · demon". `None` without conditions.
pub fn describe(terms: &[Term]) -> Option<String> {
    let parts: Vec<String> = terms
        .iter()
        .map(|t| {
            let word = if CAPITALS.contains(&t.word.as_str()) { t.word.to_uppercase() } else { t.word.clone() };
            match (t.word.is_empty(), t.min) {
                (true, Some(m)) => trf!("irgendein Affix ab {}", amount_text(m)),
                (_, Some(m)) => trf!("{} ab {}", word, amount_text(m)),
                _ => word,
            }
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(word: &str, min: Option<f64>) -> Term {
        Term { word: word.into(), min: min.map(|value| Amount { value, percent: false }) }
    }

    #[test]
    fn numbers_go_with_their_word_either_way_round() {
        let want = [t("atk", Some(30.0)), t("crit", Some(5.0))];
        for q in ["30atk 5 crit", "30 atk 5 crit", "atk 30 crit 5", "atk30 crit5", "ATK +30, CRIT +5", "atk+30 crit+5", "atk 30 5 crit", "30 atk crit 5"] {
            assert_eq!(parse(q), want, "{q:?}");
        }
        assert_eq!(parse("30 matk flee 16 magical 7"), [t("matk", Some(30.0)), t("flee", Some(16.0)), t("magical", Some(7.0))], "both ways in one text");
        assert_eq!(parse("5 crit atk 30"), [t("crit", Some(5.0)), t("atk", Some(30.0))]);
        assert_eq!(parse("atk crit 5"), [t("atk", None), t("crit", Some(5.0))]);
        assert_eq!(parse("30 atk crit"), [t("atk", Some(30.0)), t("crit", None)]);
        assert_eq!(parse("matk"), [t("matk", None)]);
        assert_eq!(parse("  "), []);
        assert_eq!(parse("30"), [t("", Some(30.0))], "a number alone: any option");
        assert_eq!(parse("hit +"), [t("hit", None)], "a sign without a number is no number");
        // Four options at once, and a percentage.
        assert_eq!(
            parse("atk 30 crit 5 flee 10 mhp 3%"),
            [t("atk", Some(30.0)), t("crit", Some(5.0)), t("flee", Some(10.0)), Term { word: "mhp".into(), min: Some(Amount { value: 3.0, percent: true }) }]
        );
        assert_eq!(parse("mhp 1,000 flee 1.5"), [t("mhp", Some(1000.0)), t("flee", Some(1.5))]);
        assert_eq!(parse("Swordsman's Essence"), [t("swordsman's", None), t("essence", None)]);
        assert_eq!(parse("Swordsman’s"), [t("swordsman's", None)], "either apostrophe");
    }

    #[test]
    fn a_number_counts_on_the_option_of_its_word() {
        let piece = ["MATK +30", "ATK +20", "CRIT +5", "FLEE +12"];
        let ok = |q: &str| matches(&parse(q), piece);
        assert!(ok("crit 5") && ok("crit 4") && !ok("crit 6"));
        assert!(ok("atk 20") && !ok("atk 30"), "the 30 of MATK is not ATK's");
        assert!(ok("matk 30") && ok("30 matk 5 crit"));
        assert!(ok("atk crit flee matk") && !ok("atk crit hit"));
        assert!(ok("atk 20 crit 5 flee 10 matk 25"), "four options");
        assert!(!ok("atk 20 crit 5 flee 13"));
        assert!(!ok("crit 5%"), "a percentage only on a percentage");
        assert!(ok("12") && !ok("31"), "a number alone: any option");
        assert!(matches(&[], piece) && matches(&parse(""), []));
        // A word from the start of a word of the option: "atk" is not MATK.
        assert!(!matches(&parse("atk"), ["MATK +30"]));
        assert!(matches(&parse("crit"), ["Critical +3"]) && matches(&parse("crit"), ["Crit Lv.1"]));
    }

    #[test]
    fn options_of_every_shape() {
        let ok = |q: &str, l: &str| matches(&parse(q), [l]);
        assert!(ok("demon 10", "Damage Taken from Demon Monsters -10%"), "the amount without its sign");
        assert!(ok("demon 10%", "Damage Taken from Demon Monsters -10%") && !ok("demon 11", "Damage Taken from Demon Monsters -10%"));
        assert!(ok("aspd 14%", "ASPD +14% (After Attack Delay Reduction)"));
        assert!(ok("demi human 7", "Damage Taken from Demi-Human Monsters -7%"));
        assert!(ok("crit 1", "Crit Lv.1") && !ok("crit 2", "Crit Lv.1"));
        assert!(ok("swordsman", "Swordsman's Essence Lv.1") && ok("Swordsman's Essence", "Swordsman's Essence Lv.1"));
        assert!(ok("variable casting 10", "Variable Casting Time -10%"));
        assert!(ok("hydra", "Hydra Card") && !ok("hydra 1", "Hydra Card"), "a card has no amount");
        assert!(ok("mhp 1000", "MHP +1,000"));
    }

    #[test]
    fn says_how_it_was_understood() {
        assert_eq!(describe(&parse("30atk 5 crit")).as_deref(), Some("ATK ab 30 · CRIT ab 5"));
        assert_eq!(describe(&parse("demon 10% matk")).as_deref(), Some("demon ab 10 % · MATK"));
        assert_eq!(describe(&parse("flee 1.5 30")).as_deref(), Some("FLEE ab 1,5 · irgendein Affix ab 30"));
        assert_eq!(describe(&parse("")), None);
    }
}
