//! The random options of the game client, as an item window shows them in the boxes under a
//! piece: "MHP +191", "Variable Casting Time -10%", and options without a number ("Enchant Armor
//! with Fire-Property", "Unbreakable"). The texts come from the client's
//! `addrandomoptionnametable_<language>.lub` (`assets/roz_options.tsv`, from `tools/options.py`),
//! in each of its languages: a German client writes "HP-Regenerationsrate +38%" where the English
//! one writes "HP Recovery Rate +38%".
//!
//! [`english`] tells whether a text is one of them and gives it as the English client writes it,
//! which is how the market keeps a piece's options.

use std::collections::HashMap;
use std::sync::OnceLock;

const TABLE: &str = include_str!("../assets/roz_options.tsv");

/// One option as a language of the client writes it: the text before its number and the text
/// after it, or the whole text of an option without a number.
struct Text {
    num: u32,
    head: String,
    tail: Option<String>,
}

impl Text {
    fn parse(num: u32, text: &str) -> Text {
        let text = norm(text);
        match text.split_once("%d") {
            Some((head, tail)) => Text { num, head: head.replace("%%", "%"), tail: Some(tail.replace("%%", "%")) },
            None => Text { num, head: text.replace("%%", "%"), tail: None },
        }
    }

    /// Whether `t` (see [`norm`]) is this option: `Some` with its number (`None` for an option
    /// without one).
    fn matches<'a>(&self, t: &'a str) -> Option<Option<&'a str>> {
        let Some(tail) = &self.tail else { return (t == self.head).then_some(None) };
        let n = t.strip_prefix(self.head.as_str())?.strip_suffix(tail.as_str())?;
        ((1..=5).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())).then_some(Some(n))
    }

    /// The option with that number (`None` where one has a number and the other not).
    fn with(&self, n: Option<&str>) -> Option<String> {
        match (&self.tail, n) {
            (Some(tail), Some(n)) => Some(format!("{}{n}{tail}", self.head)),
            (None, None) => Some(self.head.clone()),
            _ => None,
        }
    }
}

struct Table {
    english: HashMap<u32, Text>,
    all: Vec<Text>,
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Table { english: HashMap::new(), all: Vec::new() };
        for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
            let mut f = line.split('\t');
            let (Some(num), Some(lang), Some(text)) = (f.next().and_then(|n| n.parse().ok()), f.next(), f.next()) else { continue };
            if lang == "en" {
                t.english.entry(num).or_insert_with(|| Text::parse(num, text));
            }
            t.all.push(Text::parse(num, text));
        }
        t
    })
}

/// A text as the options are compared: one space between words, the client's two apostrophes
/// ("l’arme", "l'armure") as one.
fn norm(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").replace('’', "'")
}

/// The option `text` is, as the English client writes it: one of the client's options in one of
/// its languages, with its number where it has one ("Verzaubert die Rüstung mit dem
/// Feuer-Element" is "Enchant Armor with Fire-Property"). `None` for any other text, and for one
/// two options of different English texts would be.
pub fn english(text: &str) -> Option<String> {
    let t = norm(text);
    let table = table();
    let mut found: Option<String> = None;
    for o in &table.all {
        let Some(n) = o.matches(&t) else { continue };
        let e = table.english.get(&o.num).and_then(|e| e.with(n))?;
        match &found {
            Some(f) if *f != e => return None,
            Some(_) => {}
            None => found = Some(e),
        }
    }
    found
}

/// Whether `text` is one of the client's options as the English client writes it.
pub fn is_option(text: &str) -> bool {
    english(text).is_some_and(|e| e == text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_options_of_the_client() {
        for t in ["MHP +191", "MHP +3%", "HP Recovery Rate +38%", "ASPD +14% (After Attack Delay Reduction)", "Variable Casting Time -10%", "Reflect 5% Melee Physical Damage", "All Property Resistance (Except for Neutral) +3%"] {
            assert_eq!(english(t).as_deref(), Some(t), "{t}");
        }
        // Without a number (the fourth option of Ilwasto's Hard Nordfeld Soldier's Armor).
        for t in ["Enchant Armor with Fire-Property", "Enchant Weapon with Shadow-Property", "Remove Size Penalty on Weapon", "Unbreakable"] {
            assert!(is_option(t), "{t}");
        }
        // What the OCR made of options is none of them.
        for t in ["TK +13", "MA TK +9", "Physical Damage Taken from Small Size Enemi -4%", "Damage Taken from Formless Monsters -3", "MHP +", "MHP +191.", "Enchant Armor with Fire-Property +5", "ATK +123456"] {
            assert_eq!(english(t), None, "{t}");
        }
    }

    #[test]
    fn other_languages_in_english() {
        assert_eq!(english("HP-Regenerationsrate +38%").as_deref(), Some("HP Recovery Rate +38%"));
        assert_eq!(english("Verzaubert die Rüstung mit dem Feuer-Element").as_deref(), Some("Enchant Armor with Fire-Property"));
        assert_eq!(english("Confère l'élément Feu à l'arme").as_deref(), Some("Enchant Weapon with Fire-Property"), "the apostrophe the client writes is ’");
        assert_eq!(english("Unzerstörbar").as_deref(), Some("Unbreakable"));
        // Spaces as read count once.
        assert_eq!(english("Variable  Casting Time -7%").as_deref(), Some("Variable Casting Time -7%"));
        assert!(!is_option("HP-Regenerationsrate +38%"), "the market keeps them in English");
    }
}
