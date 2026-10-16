//! Which items are gear: weapons, armour, headgear, shields, garments, shoes, accessories,
//! costumes and shadow gear, from the client's item texts ("Type : Sword", see
//! `tools/equipment.py` and `assets/roz_equipment.txt`). A piece of gear may carry random
//! options or enchants, which only its item window shows: a price of it says nothing without
//! them, so the market keeps such a price only when the window was read (`Observation::checked`).

use std::collections::HashMap;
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

/// Gear that by the game's rules carries neither random options nor an enchantment: its price
/// tells all without its item window, and it goes to the market as it is. Subjugation Team's
/// Armor never has random options and takes an essence only from refine +9 on (the user, on
/// 16.10.2026; in the market so far: essences only on +9 armors, the +0 one's window showed no
/// option and empty slots). Its ring takes enchantments at any refine ("AGI +1"), so it is not.
pub fn bare(item: &str) -> bool {
    let (refine, rest) = crate::market::split_refine(item);
    key(rest) == "subjugationteamsarmor" && refine.unwrap_or(0) < 9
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
    fn subjugation_armor_below_nine_is_bare() {
        assert!(bare("Subjugation Team's Armor") && bare("+0 Subjugation Team's Armor") && bare("+8 Subjugation Team's Armor"));
        assert!(!bare("+9 Subjugation Team's Armor") && !bare("+10 Subjugation Team's Armor"));
        assert!(!bare("Subjugation Team's Ring") && !bare("Nordfeld Soldier's Armor"));
        assert!(is_gear("Subjugation Team's Armor"));
    }
}
