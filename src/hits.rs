//! The battle log's lines about damage between the own character and a monster, when the player
//! shows them (the battle message window's settings): which monster hit it and how hard, and
//! which monsters it hit itself. The game prints the monster's name, so a miniboss is told from a
//! monster that looks like it: General Orc, High Orc and the champion High Orc of Clock Tower
//! B2F have the very same picture in the client (`general_orc.spr` and `high_orc.spr` are the
//! same bytes, 4.11.2026), which no reading of the picture can tell apart.
//!
//! The lines are the client's `MSI_I_RECEIVED_DAMAGE` (damage taken) and `MSI_I_GAVE_DAMAGE`
//! (damage dealt) of `data\msgstringtable_ml.csv` in its languages. The English client prints its
//! texts from that table's English column ("You got %s (%d)." for a pickup, as seen live), so its
//! lines should read "[Orc Archer] inflicted '345' damage." and "[Orc Archer] received '345'
//! damage."; no such line was seen on a real client yet (4.11.2026). The Spanish, Portuguese and
//! Turkish texts of both lines are the same in the table ("Has recibido '{1}' de daño de [{0}]."
//! either way), so their lines say nothing about who was hit and are not read. A party member's
//! lines name two (`MSI_PARTY_RECEIVED_DAMAGE`, `MSI_PARTY_GAVE_DAMAGE`) and are not read either.

use crate::parser::{fix_ocr_digits, plain};
use regex::Regex;
use std::sync::OnceLock;

/// One hit between the own character and a monster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The monster, by its name in the game where the read is that close to one.
    pub monster: String,
    pub dmg: u32,
    /// The character took the hit (the monster hit it); else the character hit the monster.
    pub taken: bool,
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

/// The hit a battle log line tells, taken or dealt by the own character, if it is such a line.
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
    // The fewest edits to a line of damage received and to one of damage dealt: the closer one
    // tells which it is, a tie neither.
    let (mut got, mut gave) = (usize::MAX, usize::MAX);
    for f in FORMS.iter().filter(|f| f.name_first == name_first) {
        let d = strsim::osa_distance(&pre, f.pre) + strsim::osa_distance(&mid, f.mid) + strsim::osa_distance(&post, f.post);
        if d > MAX_EDITS + (f.pre.len() + f.mid.len() + f.post.len()).saturating_sub(16) / 8 {
            continue;
        }
        let best = if f.received { &mut got } else { &mut gave };
        *best = (*best).min(d);
    }
    if got == gave {
        return None;
    }
    // RO never prints leading zeros: "074" is a misread.
    let digits: String = num.chars().filter(char::is_ascii_digit).collect();
    let dmg: u32 = digits.parse().ok().filter(|d| *d > 0 && *d <= DMG_MAX && !digits.starts_with('0'))?;
    Some(Hit { monster: monster(name), dmg, taken: got < gave })
}

/// The words before and after the name in the line of a player the own character knocked down
/// (`MSI_SLAIN`), letters only as `letters` gives them. Not its sister `MSI_SLAINBY` ("You have
/// been knocked down by %s."), whose words differ by far more than the edits allowed.
const SLAIN: [(&str, &str); 8] = [
    // English "You have knocked down %s."
    ("youhaveknockeddown", ""),
    // German "Du hast %s kampfunfähig gemacht."
    ("duhast", "kampfunfahiggemacht"),
    // French "Vous avez mis %s hors de combat."
    ("vousavezmis", "horsdecombat"),
    // Spanish (two tables) "Has dejado fuera de combate a %s.", "Derribaste a %s."
    ("hasdejadofueradecombatea", ""),
    ("derribastea", ""),
    // Portuguese "Você foi derrubado %s." (the one knocked down by someone ends in "por %s")
    ("vocefoiderrubado", ""),
    // Indonesian "%s telah dibuat tidak dapat bertarung."
    ("", "telahdibuattidakdapatbertarung"),
    // Turkish "%s'yi savaş dışı bıraktınız."
    ("", "savasdisibiraktiniz"),
];

/// The player a battle log or chat line says the own character knocked down (the game's line when
/// it kills a player, in PvP and the War of Emperium), as read.
pub fn parse_slain(line: &str) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    // Every split of the line into fixed words, name and fixed words is tried; the one closest to
    // a form wins (the first one within the edits allowed took "a Mateo" for the Spanish "… de
    // combate a Mateo", one edit from the words without the "a").
    let mut best: Option<(usize, String)> = None;
    for (pre, post) in SLAIN {
        for p in 0..=words.len() {
            if pre.is_empty() && p > 0 {
                break;
            }
            let dp = strsim::osa_distance(&letters(&words[..p].join(" ")), pre);
            if dp > MAX_EDITS.min(pre.len() / 4) {
                continue;
            }
            for q in 0..words.len().saturating_sub(p) {
                if post.is_empty() && q > 0 {
                    break;
                }
                let dq = strsim::osa_distance(&letters(&words[words.len() - q..].join(" ")), post);
                if dq > MAX_EDITS.min(post.len() / 4) {
                    continue;
                }
                let mut name = words[p..words.len() - q].join(" ");
                // The sentence's full stop, and the Turkish suffix after the name ("'yi").
                name = name.trim_end_matches(['.', ',', '!']).to_string();
                if post.starts_with("savas") {
                    if let Some(i) = name.rfind(['\'', '’', '`']) {
                        name.truncate(i);
                    }
                }
                let name = name.trim().to_string();
                // Portuguese: "Você foi derrubado por %s." is the own character knocked down.
                if pre == "vocefoiderrubado" && name.split_whitespace().next().is_some_and(|w| letters(w) == "por") {
                    continue;
                }
                if name.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
                    continue;
                }
                if best.as_ref().is_none_or(|b| dp + dq < b.0) {
                    best = Some((dp + dq, name));
                }
            }
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(monster: &str, dmg: u32) -> Option<Hit> {
        Some(Hit { monster: monster.into(), dmg, taken: true })
    }

    fn dealt(monster: &str, dmg: u32) -> Option<Hit> {
        Some(Hit { monster: monster.into(), dmg, taken: false })
    }

    #[test]
    fn damage_taken_and_dealt_in_every_language_with_two_texts() {
        assert_eq!(parse_hit("[Orc Archer] inflicted '345' damage."), taken("Orc Archer", 345));
        assert_eq!(parse_hit("Sie haben von [High Orc] '1.204' Schaden erhalten."), taken("High Orc", 1204));
        assert_eq!(parse_hit("[Brilight] vous a infligé '87' dégâts."), taken("Brilight", 87));
        assert_eq!(parse_hit("Kamu menerima '2950' damage dari [General Orc]."), taken("General Orc", 2950));
        assert_eq!(parse_hit("[Orc Archer] received '5940' damage."), dealt("Orc Archer", 5940));
        assert_eq!(parse_hit("Sie haben [High Orc] '1204' Schaden zugefügt."), dealt("High Orc", 1204));
        assert_eq!(parse_hit("Vous avez infligé '87' dégâts à [Brilight]."), dealt("Brilight", 87));
        assert_eq!(parse_hit("[General Orc] menerima '414' damage."), dealt("General Orc", 414));
    }

    #[test]
    fn party_lines_and_other_lines_are_no_hit() {
        for l in [
            "[Knechtus_Maximus] received damage from [High Orc] for '512'.",
            "[Khabib] hat von [High Orc] '512' Schaden erhalten.",
            "[Khabib] hat [High Orc] '512' Schaden zugefügt.",
            "1056' EXP received",
            "'212' Job EXP received",
            "-45843494' EXP lost",
            "You got Fly Wing (1).",
            "[Holycashcow]Speed has increased.",
            "[Salon**] has obtained '[Costume] Alien Sunglasses - Red (Bound)' from [Orc Skeleton].",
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
        assert_eq!(parse_hit("[Orc Archer] inflicted ‘3,4O5’ damage"), taken("Orc Archer", 3405));
        assert_eq!(parse_hit("(High Orc) inflicted 512' damage."), taken("High Orc", 512));
        assert_eq!(parse_hit("[0rc Archer] inflictd '345' damage."), taken("Orc Archer", 345));
        assert_eq!(parse_hit("[Hgh Orc] inflicted '345' darnage."), taken("High Orc", 345));
        assert_eq!(parse_hit("Sie haben von [General Orc] 2950 Schaden erhaIten."), taken("General Orc", 2950));
        assert_eq!(parse_hit("[General 0rc] recieved '5,940' damage"), dealt("General Orc", 5940));
    }

    /// A monster the table does not know by that name keeps its read: a champion is no other
    /// monster ("Solid High Orc" is not "High Orc").
    #[test]
    fn names_the_table_lacks_stay_as_read() {
        assert_eq!(parse_hit("[Solid High Orc] inflicted '812' damage."), taken("Solid High Orc", 812));
        assert_eq!(parse_hit("[General Orc] inflicted '2,950' damage."), taken("General Orc", 2950));
    }

    #[test]
    fn misread_numbers_are_no_hit() {
        assert_eq!(parse_hit("[Orc Archer] inflicted '074' damage."), None);
        assert_eq!(parse_hit("[Orc Archer] inflicted '0' damage."), None);
        assert_eq!(parse_hit("[Orc Archer] inflicted '12' '34' damage."), None);
    }
    #[test]
    fn the_player_the_own_character_knocked_down_in_every_language() {
        let slain = |l: &str| parse_slain(l);
        assert_eq!(slain("You have knocked down Lisel_Hexe."), Some("Lisel_Hexe".into()));
        assert_eq!(slain("Du hast -Sandra- kampfunfähig gemacht."), Some("-Sandra-".into()));
        assert_eq!(slain("Vous avez mis Big Boss hors de combat."), Some("Big Boss".into()));
        assert_eq!(slain("Has dejado fuera de combate a Mateo."), Some("Mateo".into()));
        assert_eq!(slain("Derribaste a Mateo."), Some("Mateo".into()));
        assert_eq!(slain("Você foi derrubado Mateo."), Some("Mateo".into()));
        assert_eq!(slain("Mateo telah dibuat tidak dapat bertarung."), Some("Mateo".into()));
        assert_eq!(slain("Mateo'yi savaş dışı bıraktınız."), Some("Mateo".into()));
        // OCR slips in the words.
        assert_eq!(slain("You have knocked dovvn Lisel_Hexe"), Some("Lisel_Hexe".into()));
        assert_eq!(slain("Du hast -Sandra- kampfunfahig gemacht"), Some("-Sandra-".into()));
    }

    #[test]
    fn being_knocked_down_and_other_lines_are_no_kill() {
        for l in [
            "You have been knocked down by Lisel_Hexe.",
            "Du wurdest von -Sandra- kampfunfähig gemacht.",
            "Vous avez été mis hors de combat par Big Boss.",
            "Has quedado fuera de combate a manos de Mateo.",
            "Te derribó Mateo.",
            "Você foi derrubado por Mateo.",
            "Menjadi tidak dapat bertarung oleh Mateo.",
            "Mateo tarafından savaş dışı bırakıldınız.",
            "You are incapacitated. Press the ESC key to open the selection window.",
            "[Lisel_Hexe] received '5940' damage.",
            "You got Fly Wing (1).",
            "1056' EXP received",
        ] {
            assert_eq!(parse_slain(l), None, "{l}");
        }
    }
}
