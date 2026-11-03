//! The battle log's lines about damage the own character received, when the player shows them
//! (the battle message window's settings): which monster hit it and how hard. The game prints
//! the monster's name, so a miniboss is told from a monster that looks like it (General Orc and
//! the High Orcs of Clock Tower B2F), which no picture of the monster could do.
//!
//! The lines are the client's `MSI_I_RECEIVED_DAMAGE` of `data\msgstringtable_ml.csv` in its
//! languages; `MSI_I_GAVE_DAMAGE` (the own hits on a monster) looks much alike and is never
//! taken. The English client prints its texts from that table's English column ("You got %s
//! (%d)." for a pickup, as seen live), so its line should read "[Orc Archer] inflicted '345'
//! damage."; no such line was seen on a real client yet (3.11.2026). The Spanish, Portuguese
//! and Turkish texts of both lines are the same in the table ("Has recibido '{1}' de daño de
//! [{0}]." either way), so their lines say nothing about who was hit and are not read. A party
//! member's lines name two (`MSI_PARTY_RECEIVED_DAMAGE`) and are not read either.

use crate::parser::{fix_ocr_digits, plain};
use regex::Regex;
use std::sync::OnceLock;

/// One hit the own character took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The monster, by its name in the game where the read is that close to one.
    pub from: String,
    pub dmg: u32,
}

/// The words of a damage line before, between and after its two parts (letters only, lower
/// case, accents dropped), whether the name comes first, and whether it is damage received.
struct Form {
    received: bool,
    name_first: bool,
    pre: &'static str,
    mid: &'static str,
    post: &'static str,
}

const FORMS: [Form; 8] = [
    // MSI_I_RECEIVED_DAMAGE. English: "[{0}] inflicted '{1}' damage."
    Form { received: true, name_first: true, pre: "", mid: "inflicted", post: "damage" },
    // German: "Sie haben von [{0}] '{1}' Schaden erhalten."
    Form { received: true, name_first: true, pre: "siehabenvon", mid: "", post: "schadenerhalten" },
    // French: "[{0}] vous a infligé '{1}' dégâts."
    Form { received: true, name_first: true, pre: "", mid: "vousainflige", post: "degats" },
    // Indonesian: "Kamu menerima '{0}' damage dari [{1}]." (the table swaps the two: the number
    // is the one in quotes either way).
    Form { received: true, name_first: false, pre: "kamumenerima", mid: "damagedari", post: "" },
    // MSI_I_GAVE_DAMAGE, the own hits: "[{0}] received '{1}' damage.", "Sie haben [{0}] '{1}'
    // Schaden zugefügt.", "Vous avez infligé '{1}' dégâts à [{0}].", "[{0}] menerima '{1}' damage."
    Form { received: false, name_first: true, pre: "", mid: "received", post: "damage" },
    Form { received: false, name_first: true, pre: "siehaben", mid: "", post: "schadenzugefugt" },
    Form { received: false, name_first: false, pre: "vousavezinflige", mid: "degatsa", post: "" },
    Form { received: false, name_first: true, pre: "", mid: "menerima", post: "damage" },
];

/// OCR edits tolerated in a line's words, as for the EXP lines: two, one more for every eight
/// letters beyond sixteen.
const MAX_EDITS: usize = 2;
/// More damage than this in one hit is a misread.
const DMG_MAX: u32 = 5_000_000;

fn number() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\d{1,3}(?:[.,]\d{3})+|\d+").expect("regex"))
}

fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).map(plain).collect()
}

/// The span of the one bracketed part of `line` ("[Orc Archer]"; OCR reads a bracket as a round
/// or curly one now and then), as (open, close) byte positions. `None` without one, and with two
/// (a party member's line).
fn bracket(line: &str) -> Option<(usize, usize)> {
    let open = |c: char| matches!(c, '[' | '(' | '{');
    let close = |c: char| matches!(c, ']' | ')' | '}');
    let o = line.find(open)?;
    let c = o + line[o..].find(close)?;
    let rest = &line[c + 1..];
    if let Some(o2) = rest.find(open) {
        if rest[o2..].find(close).is_some_and(|c2| rest[o2..o2 + c2].chars().any(char::is_alphabetic)) {
            return None;
        }
    }
    Some((o, c))
}

/// The monster a line names: the game's name where the read is at most an OCR slip away from
/// exactly one (`lootmap::monster_names`), else the read itself. Champions and minibosses the
/// table lacks ("Solid High Orc") keep the read.
fn monster(read: &str) -> String {
    let read = read.trim_matches(|c: char| !c.is_alphanumeric()).split_whitespace().collect::<Vec<_>>().join(" ");
    let k = crate::lootmap::key(&read);
    let allowed = if k.len() <= 6 { 1 } else { 2 };
    let mut best: Option<(usize, &str)> = None;
    let mut tie = false;
    for &name in crate::lootmap::monster_names() {
        let d = strsim::osa_distance(&k, &crate::lootmap::key(name));
        match best {
            Some((b, _)) if d > b => {}
            Some((b, _)) if d == b => tie = true,
            _ => {
                best = Some((d, name));
                tie = false;
            }
        }
    }
    match best {
        Some((d, name)) if d <= allowed && !tie => name.to_string(),
        _ => read,
    }
}

/// The hit a battle log line tells the own character took, if it is such a line.
pub fn parse_hit(line: &str) -> Option<Hit> {
    let line = line.trim();
    let (o, c) = bracket(line)?;
    let name = &line[o + 1..c];
    if name.chars().filter(|c| c.is_alphabetic()).count() < 2 {
        return None;
    }
    let (before, after) = (fix_ocr_digits(&line[..o]), fix_ocr_digits(&line[c + 1..]));
    let (nb, na) = (number().find_iter(&before).count(), number().find_iter(&after).count());
    let (name_first, num, pre, mid, post) = match (nb, na) {
        (0, 1) => {
            let m = number().find(&after)?;
            (true, m.as_str().to_string(), letters(&before), letters(&after[..m.start()]), letters(&after[m.end()..]))
        }
        (1, 0) => {
            let m = number().find(&before)?;
            (false, m.as_str().to_string(), letters(&before[..m.start()]), letters(&before[m.end()..]), letters(&after))
        }
        _ => return None,
    };
    // The fewest edits to a line of damage received and to one of damage dealt.
    let (mut got, mut gave) = (usize::MAX, usize::MAX);
    for f in FORMS.iter().filter(|f| f.name_first == name_first) {
        let d = strsim::osa_distance(&pre, f.pre) + strsim::osa_distance(&mid, f.mid) + strsim::osa_distance(&post, f.post);
        if d > MAX_EDITS + (f.pre.len() + f.mid.len() + f.post.len()).saturating_sub(16) / 8 {
            continue;
        }
        let best = if f.received { &mut got } else { &mut gave };
        *best = (*best).min(d);
    }
    if got == usize::MAX || got >= gave {
        return None;
    }
    // RO never prints leading zeros: "074" is a misread.
    let digits: String = num.chars().filter(char::is_ascii_digit).collect();
    let dmg: u32 = digits.parse().ok().filter(|d| *d > 0 && *d <= DMG_MAX && !digits.starts_with('0'))?;
    Some(Hit { from: monster(name), dmg })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(from: &str, dmg: u32) -> Option<Hit> {
        Some(Hit { from: from.into(), dmg })
    }

    #[test]
    fn damage_received_in_every_language_with_two_texts() {
        assert_eq!(parse_hit("[Orc Archer] inflicted '345' damage."), hit("Orc Archer", 345));
        assert_eq!(parse_hit("Sie haben von [High Orc] '1.204' Schaden erhalten."), hit("High Orc", 1204));
        assert_eq!(parse_hit("[Brilight] vous a infligé '87' dégâts."), hit("Brilight", 87));
        assert_eq!(parse_hit("Kamu menerima '2950' damage dari [General Orc]."), hit("General Orc", 2950));
    }

    #[test]
    fn own_hits_party_lines_and_other_lines_are_no_hit() {
        for l in [
            "[Orc Archer] received '345' damage.",
            "Sie haben [High Orc] '1204' Schaden zugefügt.",
            "Vous avez infligé '87' dégâts à [Brilight].",
            "[Knechtus_Maximus] received damage from [High Orc] for '512'.",
            "[Khabib] hat von [High Orc] '512' Schaden erhalten.",
            "1056' EXP received",
            "'212' Job EXP received",
            "You got Fly Wing (1).",
            "Has recibido '345' de daño de [Orc Archer].",
            "[Orc Archer] inflicted damage.",
        ] {
            assert_eq!(parse_hit(l), None, "{l}");
        }
    }

    /// What the OCR makes of such a line: quotes as other quotes or lost, a digit read as a
    /// letter, a bracket as a round one, a letter of the words or of the name missing.
    #[test]
    fn ocr_slips_keep_the_hit() {
        assert_eq!(parse_hit("[Orc Archer] inflicted ‘3,4O5’ damage"), hit("Orc Archer", 3405));
        assert_eq!(parse_hit("(High Orc) inflicted 512' damage."), hit("High Orc", 512));
        assert_eq!(parse_hit("[0rc Archer] inflictd '345' damage."), hit("Orc Archer", 345));
        assert_eq!(parse_hit("[Hgh Orc] inflicted '345' darnage."), hit("High Orc", 345));
        assert_eq!(parse_hit("Sie haben von [General Orc] 2950 Schaden erhaIten."), hit("General Orc", 2950));
    }

    /// A monster the table does not know by that name keeps its read: a champion is no other
    /// monster ("Solid High Orc" is not "High Orc").
    #[test]
    fn names_the_table_lacks_stay_as_read() {
        assert_eq!(parse_hit("[Solid High Orc] inflicted '812' damage."), hit("Solid High Orc", 812));
        assert_eq!(parse_hit("[General Orc] inflicted '2,950' damage."), hit("General Orc", 2950));
    }

    #[test]
    fn misread_numbers_are_no_hit() {
        assert_eq!(parse_hit("[Orc Archer] inflicted '074' damage."), None);
        assert_eq!(parse_hit("[Orc Archer] inflicted '0' damage."), None);
        assert_eq!(parse_hit("[Orc Archer] inflicted '12' '34' damage."), None);
    }
}
