//! The cards in an item's name. The game names a piece with cards after them: a word before the
//! item for most cards ("Bloody Blade": a Hydra Card), "of …" after it for others ("Blade of
//! Champion"), and "Double", "Triple" or "Quadruple" for the same card more than once ("Double
//! Kingbird Gakkung Bow": two Archer Skeleton Cards). The words come from the client's
//! `cardprefixnametable_enus.txt` and `cardpostfixnametable.txt` (`assets/roz_cards.tsv`).
//!
//! `split` takes such a name apart into the item and its cards, so a store row of a piece with
//! cards counts as that item, and its cards can be searched like its random options.

use std::collections::HashMap;
use std::sync::OnceLock;

const TABLE: &str = include_str!("../assets/roz_cards.tsv");

/// How often the same card is in the piece, by the word before its name.
const TIMES: &[(&str, u8)] = &[("double", 2), ("triple", 3), ("quadruple", 4)];

struct Words {
    /// Lower-case word(s) before the item → the card(s) it may stand for.
    pre: HashMap<String, Vec<&'static str>>,
    /// Lower-case "of …" after the item → the card(s).
    post: HashMap<String, Vec<&'static str>>,
    /// Most words a name part has.
    longest: usize,
}

fn words() -> &'static Words {
    static W: OnceLock<Words> = OnceLock::new();
    W.get_or_init(|| {
        let mut w = Words { pre: HashMap::new(), post: HashMap::new(), longest: 1 };
        for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
            let mut f = line.split('\t');
            let (Some(text), Some(card), Some(kind)) = (f.next(), f.next(), f.next()) else { continue };
            let key = norm(text);
            w.longest = w.longest.max(key.split(' ').count());
            let map = if kind.trim() == "post" { &mut w.post } else { &mut w.pre };
            let cards = map.entry(key).or_default();
            if !cards.contains(&card) {
                cards.push(card);
            }
        }
        w
    })
}

/// Lower case, single spaces, without signs OCR adds or drops, and with the letters it mixes up
/// as one ("Fatal BouIder": l and I, i and 1; "rn" and "m"). No two card words of the game fall
/// together so.
fn norm(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let w = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase().replace("rn", "m");
            w.chars()
                .map(|c| match c {
                    'i' | '1' | '|' => 'l',
                    '0' => 'o',
                    c => c,
                })
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A card as stored with the piece: its name, or, where the word stands for several cards
/// ("Lucky": Poring or Lunatic), all of them.
fn card_text(cards: &[&str]) -> String {
    cards.join(" / ")
}

/// The cards named in `name` (no refine, no slots) and what is left of it, the item's name, in
/// its own spelling. Without known card words: no cards, the whole name. Words that could be
/// either are taken as cards only while something is left for the item.
pub fn split(name: &str) -> (Vec<String>, String) {
    let w = words();
    let orig: Vec<&str> = name.split_whitespace().collect();
    let low: Vec<String> = orig.iter().map(|x| norm(x)).collect();
    let mut cards = Vec::new();
    let (mut from, mut to) = (0, orig.len());
    // Before the item: [Double|Triple|Quadruple] word(s), again and again.
    loop {
        let mut at = from;
        let times = TIMES.iter().find(|(t, _)| low.get(at).is_some_and(|w| *w == norm(t))).map(|(_, n)| *n);
        if times.is_some() {
            at += 1;
        }
        let found = (1..=w.longest).rev().find_map(|n| {
            let end = at + n;
            // At least one word must stay for the item.
            if end >= to {
                return None;
            }
            w.pre.get(&low[at..end].join(" ")).map(|c| (end, c))
        });
        let Some((end, c)) = found else { break };
        for _ in 0..times.unwrap_or(1) {
            cards.push(card_text(c));
        }
        from = end;
    }
    // After the item: "of …", the longest first.
    loop {
        let found = (2..=w.longest + 1).rev().find_map(|n| {
            if to < from + 1 + n {
                return None;
            }
            let start = to - n;
            let text = low[start..to].join(" ");
            let times = TIMES.iter().find(|(t, _)| low[start..to].get(1).is_some_and(|w| *w == norm(t))).map(|(_, k)| *k);
            let key = match times {
                // "of Double Champion"
                Some(_) => format!("of {}", low[start + 2..to].join(" ")),
                None => text,
            };
            w.post.get(&key).map(|c| (start, c, times.unwrap_or(1)))
        });
        let Some((start, c, times)) = found else { break };
        for _ in 0..times {
            cards.push(card_text(c));
        }
        to = start;
    }
    (cards, orig[from..to].join(" "))
}

/// Most cards a card word cut short may stand for ("of Nord": six).
const MAX_CUT_CARDS: usize = 6;

/// [`split`] for a name the window cut short ("+7 Nordfeld Platinum Helm of Nord..."): its last
/// card word may be cut too, "of" and a word of three letters or more; it stands for every card
/// whose word starts so ("of Nord": Boulder Dwarf Siege Trooper, Cannon Boulder Dwarf, … Card),
/// as a word that names several cards does (see [`card_text`]). Returns also whether such a word
/// was cut: the item's name before it is then whole.
pub fn split_cut(name: &str) -> (Vec<String>, String, bool) {
    let w = words();
    let orig: Vec<&str> = name.split_whitespace().collect();
    let low: Vec<String> = orig.iter().map(|x| norm(x)).collect();
    if let Some(start) = (1..orig.len().saturating_sub(1)).rev().find(|&i| low[i] == "of") {
        let tail = low[start..].join(" ");
        if low[start + 1..].iter().map(|w| w.chars().count()).sum::<usize>() >= 3 {
            let mut cards: Vec<&str> = w.post.iter().filter(|(k, _)| k.starts_with(&tail) && **k != tail).flat_map(|(_, c)| c.iter().copied()).collect();
            cards.sort_unstable();
            cards.dedup();
            if (1..=MAX_CUT_CARDS).contains(&cards.len()) {
                let (mut before, item) = split(&orig[..start].join(" "));
                before.push(card_text(&cards));
                return (before, item, true);
            }
        }
    }
    let (cards, item) = split(name);
    (cards, item, false)
}

/// `split` for an item window's title the window cut short ( "+7 Double Bloody Fatal
/// Boulde...", without refine and dots): the card words in front may take all of it, and its end
/// may be the start of a card word, the only one that starts so ("Fatal Boulde": Fatal Boulder, a
/// Boulder Dwarf Captain Card), in front of the item or after it ("Blade of Cham": of Champion).
/// Returns the cards and what is left for the item: its name or the start of it, empty when the
/// window cut the name before the item. An end that is the start of several card words ("Fatal":
/// Boulder, Evil or Pisces) stays with the item. `None` when the end may lie inside a card word
/// that starts with one in the name ("Bloody Hard Co": a Hard Cover's word cut, or a Hard's and an
/// item "Co…"). The caller makes sure that no item's name starts with what is taken for a card
/// word here (see `split`, which leaves a word for the item). Store rows cut at a postfix word
/// use [`split_cut`].
pub fn split_cut_title(name: &str) -> Option<(Vec<String>, String)> {
    let w = words();
    let orig: Vec<&str> = name.split_whitespace().collect();
    let low: Vec<String> = orig.iter().map(|x| norm(x)).collect();
    let open = (0..low.len()).any(|p| {
        let tail = low[p..].join(" ");
        (1..=low.len() - p).any(|m| w.pre.contains_key(&low[p..p + m].join(" "))) && w.pre.keys().any(|k| k.len() > tail.len() && k.starts_with(&tail))
    });
    if open {
        return None;
    }
    let mut cards = Vec::new();
    let mut from = 0;
    // Before the item: [Double|Triple|Quadruple] word(s), all of them may be cards.
    loop {
        let times = TIMES.iter().find(|(t, _)| low.get(from).is_some_and(|w| w == t)).map(|(_, n)| *n);
        let at = from + usize::from(times.is_some());
        let found = (1..=w.longest).rev().find_map(|n| (at + n <= low.len()).then(|| w.pre.get(&low[at..at + n].join(" "))).flatten().map(|c| (at + n, c)));
        let Some((end, c)) = found else { break };
        for _ in 0..times.unwrap_or(1) {
            cards.push(card_text(c));
        }
        from = end;
    }
    // The only card word whose start `text` is, or which it is (lower case, words joined by single
    // spaces).
    let only = |map: &HashMap<String, Vec<&'static str>>, text: &str| -> Option<String> {
        let mut hits = map.iter().filter(|(k, _)| k.starts_with(text));
        let (_, c) = hits.next()?;
        hits.next().is_none().then(|| card_text(c))
    };
    let letters = |ws: &[String]| ws.iter().flat_map(|w| w.chars()).filter(|c| c.is_alphabetic()).count();
    // The card a cut end `ws` names (after `lead`: "of " behind the item) and how often: the card
    // word it is or the only one it is the start of, as it stands or after a "Double". Both, or a
    // "Double" with too little after it ("Double" may be "Double Force"), leave it open.
    let cut = |map: &HashMap<String, Vec<&'static str>>, lead: &str, ws: &[String]| -> Option<(u8, String)> {
        let card = |ws: &[String]| only(map, &format!("{lead}{}", ws.join(" ")));
        let whole = if letters(ws) >= 3 { card(ws) } else { None };
        let timed = match TIMES.iter().find(|(t, _)| ws.first().is_some_and(|w| w == t)) {
            None => Ok(None),
            Some(_) if letters(&ws[1..]) < 3 => Err(()),
            Some((_, n)) => Ok(card(&ws[1..]).map(|c| (*n, c))),
        };
        match (whole, timed) {
            (Some(c), Ok(None)) => Some((1, c)),
            (None, Ok(Some(c))) => Some(c),
            _ => None,
        }
    };
    let rest = &low[from..];
    // The rest the start of a card word in front of the item: nothing of the item shown.
    if let Some((n, c)) = cut(&w.pre, "", rest) {
        cards.extend(std::iter::repeat_n(c, n as usize));
        return Some((cards, String::new()));
    }
    // "of …" after the item, whole or its start.
    if let Some(of) = (1..rest.len().saturating_sub(1)).rev().find(|&i| rest[i] == "of") {
        if let Some((n, c)) = cut(&w.post, "of ", &rest[of + 1..]) {
            cards.extend(std::iter::repeat_n(c, n as usize));
            return Some((cards, orig[from..from + of].join(" ")));
        }
    }
    Some((cards, orig[from..].join(" ")))
}

/// The name the game gives a piece of `item` (with its refine in front, "+9 Subjugation Team's
/// Armor") with `cards` in it, where they are one card, once or more often: "+9 Hard Subjugation
/// Team's Armor", "Double Kingbird Gakkung Bow", "Blade of Champion". `None` for different cards
/// (in which order the game puts their words is not known here), for more than four, and for a
/// card without a word of its own; the name has to read back as these cards and this item
/// ([`split`]).
pub fn name(item: &str, cards: &[String]) -> Option<String> {
    let card = cards.first()?;
    if cards.len() > TIMES.len() + 1 || cards.iter().any(|c| c != card) {
        return None;
    }
    // The word of the card (of all the cards a stored "Poring Card / Lunatic Card" stands for).
    let mut by_word: Vec<(&str, &str, Vec<&str>)> = Vec::new();
    for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
        let mut f = line.split('\t');
        let (Some(text), Some(c), Some(kind)) = (f.next(), f.next(), f.next()) else { continue };
        match by_word.iter_mut().find(|(t, k, _)| *t == text && *k == kind.trim()) {
            Some(e) => e.2.push(c),
            None => by_word.push((text, kind.trim(), vec![c])),
        }
    }
    let mut found = by_word.iter().filter(|(_, _, cs)| card_text(cs) == *card);
    let (text, kind, _) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let (refine, base) = match item.split_once(' ') {
        Some((r, rest)) if r.starts_with('+') && r[1..].chars().all(|c| c.is_ascii_digit()) && r.len() > 1 => (format!("{r} "), rest),
        _ => (String::new(), item),
    };
    let times = match cards.len() {
        1 => "",
        n => TIMES.iter().find(|(_, k)| *k as usize == n).map(|(t, _)| *t)?,
    };
    let times = if times.is_empty() { String::new() } else { format!("{}{} ", times[..1].to_uppercase(), &times[1..]) };
    let named = match (*kind, text.strip_prefix("of ")) {
        ("post", Some(rest)) => format!("{base} of {times}{rest}"),
        _ => format!("{times}{text} {base}"),
    };
    (split(&named) == (cards.to_vec(), base.to_string())).then(|| format!("{refine}{named}"))
}

/// Whether `text` is a card word of a piece's name, before or after the item.
pub fn is_card_word(text: &str) -> bool {
    let k = norm(text);
    words().pre.contains_key(&k) || words().post.contains_key(&k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_in_names() {
        assert_eq!(split("Double Kingbird Gakkung Bow"), (vec!["Archer Skeleton Card".to_string(), "Archer Skeleton Card".to_string()], "Gakkung Bow".to_string()));
        assert_eq!(split("Bloody Blade"), (vec!["Hydra Card".to_string()], "Blade".to_string()));
        assert_eq!(split("Blade of Champion"), (vec!["Roda Frog Card".to_string()], "Blade".to_string()));
        let (c, item) = split("Bloody Kingbird Blade of Champion");
        assert_eq!((c.len(), item.as_str()), (3, "Blade"));
        assert!(c.contains(&"Hydra Card".to_string()) && c.contains(&"Roda Frog Card".to_string()));
        // Several cards share a word: all of them, so a search for either finds the piece.
        assert!(split("Lucky Sandals").0[0].contains("Poring Card"));
        // No card words: the whole name; a card word alone is no piece with a card.
        assert_eq!(split("Gakkung Bow"), (vec![], "Gakkung Bow".to_string()));
        assert_eq!(split("Bloody"), (vec![], "Bloody".to_string()));
        assert!(is_card_word("Kingbird") && is_card_word("of Champion") && !is_card_word("Gakkung"));
    }

    /// The Gatchaman cards (client patch of 29.10.2026) name a piece with signs in their words
    /// ("Take Flight!!", "I'll Smash You!"). The Bird Missile Card's "Fire!" is left out of the
    /// table on purpose: without its "!" it is the first word of Fire Arrow, which would then be
    /// read as an Arrow with that card.
    #[test]
    fn gatchaman_cards_in_names() {
        assert_eq!(split("Take Flight!! Stiletto"), (vec!["Gatchaman Card".to_string()], "Stiletto".to_string()));
        assert_eq!(split("I'll Smash You! Stiletto"), (vec!["Galactor Army Card".to_string()], "Stiletto".to_string()));
        assert_eq!(split("Fire Arrow"), (vec![], "Fire Arrow".to_string()));
    }

    /// A piece's name as the game gives it, from its item and its card, and back.
    #[test]
    fn names_of_pieces_with_cards() {
        let cards = |c: &[&str]| c.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(name("+9 Subjugation Team's Armor", &cards(&["Pupa Card"])).as_deref(), Some("+9 Hard Subjugation Team's Armor"));
        assert_eq!(name("Gakkung Bow", &cards(&["Archer Skeleton Card", "Archer Skeleton Card"])).as_deref(), Some("Double Kingbird Gakkung Bow"));
        assert_eq!(name("Blade", &cards(&["Roda Frog Card"])).as_deref(), Some("Blade of Champion"));
        assert_eq!(name("+7 Blade", &cards(&["Hydra Card"])).as_deref(), Some("+7 Bloody Blade"));
        // A word for several cards: the piece as stored with all of them.
        let lucky = split("Lucky Sandals").0;
        assert_eq!(name("Sandals", &lucky).as_deref(), Some("Lucky Sandals"));
        // Different cards, none, or a card the table has no word for: no name.
        assert_eq!(name("Blade", &cards(&["Hydra Card", "Roda Frog Card"])), None);
        assert_eq!(name("Blade", &[]), None);
        assert_eq!(name("Blade", &cards(&["Nonexistent Card"])), None);
    }

    #[test]
    fn a_card_word_cut_short() {
        // 8569_panel.png: "+7 Nordfeld Platinum Helm of Nord...": one of the six "of Nord" cards.
        let (cards, item, cut) = split_cut("Nordfeld Platinum Helm of Nord");
        assert_eq!((item.as_str(), cut, cards.len()), ("Nordfeld Platinum Helm", true, 1));
        assert_eq!(cards[0].split(" / ").count(), 6);
        assert!(cards[0].contains("Cannon Boulder Dwarf Card") && cards[0].contains("Nordium Golem Card"));
        // With the cards in front of the item as well.
        let (cards, item, _) = split_cut("Bloody Blade of Nord");
        assert_eq!((cards.len(), item.as_str()), (2, "Blade"));
        assert_eq!(cards[0], "Hydra Card");
        // A whole card word, none, or too little of one: as `split` takes it.
        assert_eq!(split_cut("Blade of Champion"), (vec!["Roda Frog Card".to_string()], "Blade".to_string(), false));
        assert_eq!(split_cut("Gakkung B"), (vec![], "Gakkung B".to_string(), false));
        assert_eq!(split_cut("Helm of N").2, false);
        assert_eq!(split_cut("Helm of Qwx").2, false);
    }

    #[test]
    fn card_words_with_slips_of_the_ocr() {
        // 3913_panel.png: "+7 Triple Fatal Bou" over "Ider Gladius", an I for the l.
        let captain = || "Boulder Dwarf Captain Card".to_string();
        assert_eq!(split("Triple Fatal BouIder Gladius"), (vec![captain(), captain(), captain()], "Gladius".to_string()));
        assert_eq!(split("Doub1e Kingbird Gakkung Bow").0.len(), 2);
        assert_eq!(split("Blade of Charnpion"), (vec!["Roda Frog Card".to_string()], "Blade".to_string()));
        // No two card words of the game fall together so.
        let mut seen = std::collections::HashMap::new();
        for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 3 {
                continue;
            }
            let k = (norm(f[0]), f[2].trim());
            if let Some(other) = seen.insert(k.clone(), f[0].to_lowercase()) {
                assert_eq!(other, f[0].to_lowercase(), "{k:?}");
            }
        }
    }

    #[test]
    fn cards_in_names_cut_short() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // 18236_panel.png: "+7 Double Bloody Fatal Boulde..." cut before the item; "Fatal Boulde"
        // is the start of one card word only.
        assert_eq!(split_cut_title("Double Bloody Fatal Boulde"), Some((s(&["Hydra Card", "Hydra Card", "Boulder Dwarf Captain Card"]), String::new())));
        assert_eq!(split_cut_title("Double Bloody Fatal Boulder"), Some((s(&["Hydra Card", "Hydra Card", "Boulder Dwarf Captain Card"]), String::new())));
        // Cut after whole card words: all of them cards, no item.
        assert_eq!(split_cut_title("Double Kingbird"), Some((s(&["Archer Skeleton Card", "Archer Skeleton Card"]), String::new())));
        assert_eq!(split_cut_title("Double Bloo"), Some((s(&["Hydra Card", "Hydra Card"]), String::new())));
        // The start of several card words (Fatal Boulder, Evil, Pisces) stays with the item, and
        // so does a "Double" that may be "Double Force" or two of a card.
        assert_eq!(split_cut_title("Double Bloody Fatal"), Some((s(&["Hydra Card", "Hydra Card"]), "Fatal".to_string())));
        assert_eq!(split_cut_title("Bloody Double"), Some((s(&["Hydra Card"]), "Double".to_string())));
        assert_eq!(split_cut_title("Bloody Double Fo"), Some((s(&["Hydra Card"]), "Double Fo".to_string())));
        // Cut in the item's name: the item's start is left, the card words in front taken.
        assert_eq!(split_cut_title("Double Kingbird Gakkung B"), Some((s(&["Archer Skeleton Card", "Archer Skeleton Card"]), "Gakkung B".to_string())));
        assert_eq!(split_cut_title("Gakkung"), Some((Vec::new(), "Gakkung".to_string())));
        // Cut behind the item: "of Cham" is the start of "of Champion" only.
        assert_eq!(split_cut_title("Blade of Cham"), Some((s(&["Roda Frog Card"]), "Blade".to_string())));
        assert_eq!(split_cut_title("Bloody Blade of Champion"), Some((s(&["Hydra Card", "Roda Frog Card"]), "Blade".to_string())));
        // Too little of a word to tell.
        assert_eq!(split_cut_title("Blade of C"), Some((Vec::new(), "Blade of C".to_string())));
        // "Hard" is a card word (Pupa) and the start of "Hard Cover" (Parasite) and "Hardened":
        // cut there, any of them may be meant.
        assert_eq!(split_cut_title("Bloody Hard Co"), None);
        assert_eq!(split_cut_title("Bloody Hard"), None);
        assert_eq!(split_cut_title("Bloody Hard Cover"), Some((s(&["Hydra Card", "Parasite Card"]), String::new())));
    }
}
