//! Which items are gear: weapons, armour, headgear, shields, garments, shoes, accessories,
//! costumes and shadow gear, from the client's item texts ("Type : Sword", see
//! `tools/equipment.py` and `assets/roz_equipment.txt`). A piece of gear may carry random
//! options or enchants, which only its item window shows: a price of it says nothing without
//! them, so the market keeps such a price only when the window was read (`Observation::checked`).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const TABLE: &str = include_str!("../assets/roz_equipment.txt");

fn table() -> &'static HashMap<String, &'static str> {
    static T: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    T.get_or_init(|| {
        TABLE
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let (name, kind) = l.split_once('\t')?;
                Some((key(name), kind.trim()))
            })
            .collect()
    })
}

/// Lower-case letters and digits only, like the market's item keys.
fn key(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The kind of gear the item is ("Sword", "Armor", "Headgear", "Costume", ...), `None` for
/// anything else (materials, cards, potions). The refine in front ("+7 Blade") is no part of
/// the name.
pub fn kind(item: &str) -> Option<&'static str> {
    let (_, rest) = crate::market::split_refine(item);
    table().get(&key(rest)).copied()
}

/// Whether the item is gear that may carry random options or enchants.
pub fn is_gear(item: &str) -> bool {
    kind(item).is_some()
}

/// Kinds of gear the game never makes a crafted piece of: a Blacksmith forges weapons, an
/// Alchemist brews potions, bottles and Embryos; armour, hats, garments, shoes, accessories,
/// shields and costumes come only as they drop or are given.
const NEVER_CRAFTED: [&str; 10] = ["Armor", "Shoes", "Garment", "Headgear", "Helmet", "Helm", "Accessory", "Shield", "Shadow Equipment", "Special Equipment"];

/// Whether a crafted piece, its maker's name in front ("Fresh2Sell's Embryo", "+8 Selling`Man's
/// Gladius"), may be of this item: a weapon or no gear. "Hunter's Cap" is no Cap of a maker named
/// Hunter: trackers up to 1.3.274 sent the client's Hunter’s Cape so, as a hat of the NPC list.
pub fn may_be_crafted(item: &str) -> bool {
    kind(item).is_none_or(|k| !NEVER_CRAFTED.contains(&k) && !k.starts_with("Costume"))
}

/// Gear an NPC enchants by the client's enchant list (`tools/enchantable.py`).
const ENCHANTABLE: &str = include_str!("../assets/roz_enchantable.txt");

fn enchantable() -> &'static HashSet<String> {
    static T: OnceLock<HashSet<String>> = OnceLock::new();
    T.get_or_init(|| ENCHANTABLE.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(key).collect())
}

/// Kinds of gear that carry no random options: in every item window read up to 17.10.2026 (the
/// market recordings and the market's database) accessories and the classic headgear showed
/// none (Glove, Earring, Silver Ring, Matyr's Leash, Kitty Band, Masquerade, Fancy Flower),
/// while weapons, armours, garments, shoes, books and the Nordfeld helms ("Helm") had them on
/// almost every piece. Shields and hats have none, only the Nordfeld helm (the user, on
/// 17.10.2026); the windows say the same: 44 of shields (Shield, Silver Guard) and 102 of hats
/// in 6270 market recordings, none with options. "Helmet" are hats too (Corsair, Wanderer's
/// Sakkat). Costumes carry no options either, but take the costume enchant stones in their 4th
/// slot, also those listed as a hat ("[Costume] Pagdaya" is a "Helmet").
const NO_OPTIONS: [&str; 4] = ["Accessory", "Headgear", "Helmet", "Shield"];

/// Gear that by the game's rules carries neither random options nor an enchantment: its price
/// tells all without its item window, and it goes to the market as it is (the user's rule: the
/// window is needed only for an item that could have affixes or enchants). Pieces of a kind
/// without options (`NO_OPTIONS`) that nothing enchants: not in the client's enchant list (Taming
/// Ring, Poring Village Carrot and Leek), not the Subjugation Team's Ring (it takes "AGI +1",
/// "Crit Lv.1" and the like at any refine). And Subjugation Team's Armor below +9: it never has
/// random options and takes an essence only from refine +9 on (the user, on 16.10.2026). The
/// Shoulder Belt and the Boots of the same set (a reward, no drop) neither: 1,291 belt and 258
/// boots windows of every tracker up to 20.10.2026 showed no option, the market's rows of them
/// no enchant; their +9 waits for its window like the armor's.
pub fn bare(item: &str) -> bool {
    let (refine, rest) = crate::market::split_refine(item);
    let k = key(rest);
    if matches!(k.as_str(), "subjugationteamsarmor" | "subjugationteamsshoulderbelt" | "subjugationteamboots" | "subjugationteamsboots") {
        return refine.unwrap_or(0) < 9;
    }
    kind(item).is_some_and(|kind| NO_OPTIONS.contains(&kind)) && !k.starts_with("costume") && k != "subjugationteamsring" && !enchantable().contains(&k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gear_and_not_gear() {
        assert_eq!(kind("Gakkung Bow"), Some("Bow"));
        assert_eq!(kind("+9 Gakkung Bow"), Some("Bow"));
        assert_eq!(kind("guard"), Some("Shield"));
        assert_eq!(kind("Nordfeld Mantle"), Some("Armor"));
        assert_eq!(kind("Hill Patrol Boots"), Some("Shoes"));
        assert!(is_gear("Sunglasses") && is_gear("Ring") && is_gear("[Costume] Angel's Veil"));
        for not in ["Elunium", "Poring Card", "Fly Wing", "Red Potion", "Arrow", "Poring Egg", "Jellopy", ""] {
            assert!(!is_gear(not), "{not}");
        }
        assert!(table().len() > 1500);
    }

    #[test]
    fn crafted_pieces_are_weapons_or_no_gear() {
        for crafted in ["Gladius", "+8 Gladius", "Two-Handed Axe", "Saber", "Stunner", "Haedonggum", "Embryo", "Alcohol", "Blue Potion", "Glistening Coat", "Plant Bottle"] {
            assert!(may_be_crafted(crafted), "{crafted}");
        }
        for never in ["Cap", "Hunter’s Cape", "Boots", "Nordfeld Mantle", "Glove", "Guard", "[Costume] Ghost Bat", "Nordfeld Platinum Helm"] {
            assert!(!may_be_crafted(never), "{never}");
        }
    }

    #[test]
    fn subjugation_armor_below_nine_is_bare() {
        assert!(bare("Subjugation Team's Armor") && bare("+0 Subjugation Team's Armor") && bare("+8 Subjugation Team's Armor"));
        assert!(!bare("+9 Subjugation Team's Armor") && !bare("+10 Subjugation Team's Armor"));
        assert!(!bare("Subjugation Team's Ring") && !bare("Nordfeld Soldier's Armor"));
        assert!(is_gear("Subjugation Team's Armor"));
        // The belt and the boots of the set alike (the client spells "Subjugation Team Boots").
        for piece in ["Subjugation Team's Shoulder Belt", "Subjugation Team Boots", "Subjugation Team's Boots"] {
            assert!(bare(piece) && bare(&format!("+8 {piece}")), "{piece}");
            assert!(!bare(&format!("+9 {piece}")) && !bare(&format!("+10 {piece}")), "{piece}");
        }
        assert!(is_gear("Subjugation Team's Shoulder Belt") && is_gear("Subjugation Team Boots"));
    }

    /// The window only for an item that could have affixes or enchants (the user's rule): the
    /// accessories, hats and shields go without it, every kind whose windows showed options (the
    /// Nordfeld helms among the hats), the enchantable ones and the costumes still need it.
    #[test]
    fn only_what_could_carry_options_or_enchants_needs_its_window() {
        for plain in [
            "Glove", "Earring", "Silver Ring", "Kitty Band", "+4 Kitty Band", "Fancy Flower", "Masquerade", "Cigarette", "Corsair", "Wanderer's Sakkat", "Guard", "+7 Guard",
            "Silver Guard", "Shield", "Buckler", "Mirror Shield", "Memory Book",
        ] {
            assert!(is_gear(plain) && bare(plain), "{plain}");
        }
        // Options seen on these kinds; enchants by the client's list, the Subjugation ring and
        // the costume enchant stones (also on a costume listed as a hat).
        for window in [
            "Jacket", "Hood", "Wand", "Club", "Book", "Sage's Diary", "Hill Patrol Boots", "Nordfeld Platinum Helm", "+7 Nordfeld Onyx Helm",
            "Taming Ring", "Poring Village Leek", "Poring Village Carrot", "Subjugation Team's Ring", "[Costume] Panda Rabbit", "[Costume] Pagdaya",
            "[Costume] Nordfeld Platinum Helm", "+9 Subjugation Team's Shoulder Belt", "+9 Subjugation Team's Armor",
        ] {
            assert!(is_gear(window) && !bare(window), "{window}");
        }
        assert!(enchantable().len() >= 3, "{:?}", enchantable());
    }
}
