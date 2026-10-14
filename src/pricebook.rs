//! The player's own item prices: what an item brings when sold to other players. A price set
//! here replaces the NPC sell price in Zeny/h and in the loot totals; items without one keep the
//! NPC price, or, when the player chose so, the market price from the player stores (see
//! `market`). Kept in `item-preise.json`.

use std::collections::BTreeMap;
use std::path::Path;

/// Extra a merchant's Overcharge (level 10) gets when selling to an NPC, in percent.
pub const OVERCHARGE_PCT: u64 = 24;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PriceBook {
    /// Item -> price per piece.
    pub custom: BTreeMap<String, u32>,
    /// The loot is sold to the NPC by a merchant with Overcharge: NPC prices +24 %.
    pub overcharge: bool,
    /// Items without an own price count at their market price where one is known ("Marktpreise
    /// verwenden").
    pub use_market: bool,
    /// Market prices per item (median of the vending shops of the last 7 days), filled by the
    /// window from the market server; not saved here.
    pub market: BTreeMap<String, u32>,
}

/// The defaults of `NpcSale` as of now: 2 since 1.3.8, Overcharge and market prices on (most
/// players sell through a merchant with Overcharge, and the market says best what the loot is
/// worth). A file of an earlier version gets them once; what the player sets afterwards stays.
const SALE_DEFAULTS: u32 = 2;

#[derive(serde::Serialize, serde::Deserialize)]
struct NpcSale {
    #[serde(default = "on")]
    overcharge: bool,
    #[serde(default = "on")]
    market: bool,
    /// Which defaults the file has seen (none: before 1.3.8).
    #[serde(default)]
    defaults: u32,
}

fn on() -> bool {
    true
}

impl Default for NpcSale {
    fn default() -> Self {
        Self { overcharge: true, market: true, defaults: SALE_DEFAULTS }
    }
}

impl PriceBook {
    /// The NPC-sale setting lives next to the price list, so the price file keeps its format.
    fn sale_path(path: &Path) -> std::path::PathBuf {
        path.with_file_name("npc-verkauf.json")
    }

    pub fn load(path: &Path) -> Self {
        let sale_path = Self::sale_path(path);
        let mut sale: NpcSale = crate::config::load_json_or_keep(&sale_path);
        if sale.defaults < SALE_DEFAULTS {
            sale = NpcSale::default();
            let _ = crate::config::save_json(&sale_path, &sale);
        }
        Self { custom: crate::config::load_json_or_keep(path), overcharge: sale.overcharge, use_market: sale.market, market: BTreeMap::new() }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&self.custom).unwrap_or_default())?;
        std::fs::rename(tmp, path)?;
        crate::config::save_json(&Self::sale_path(path), &NpcSale { overcharge: self.overcharge, market: self.use_market, defaults: SALE_DEFAULTS })
    }

    /// NPC value with Overcharge if it is on.
    pub fn npc(&self, npc_total: u64) -> u64 {
        if self.overcharge {
            npc_total * (100 + OVERCHARGE_PCT) / 100
        } else {
            npc_total
        }
    }

    /// Value of `amount` pieces of `item` whose NPC value is `npc_total`: the own price, else the
    /// market price (when chosen and known), else the NPC price.
    pub fn value(&self, item: &str, amount: u64, npc_total: u64) -> u64 {
        if let Some(p) = self.custom.get(item) {
            return *p as u64 * amount;
        }
        match self.market.get(item).filter(|_| self.use_market) {
            Some(p) => *p as u64 * amount,
            None => self.npc(npc_total),
        }
    }

    /// Parses a price as typed: "1500", "1.500", "12k", "1,5k", "2m", "1,2 Mio". `Some(None)` for
    /// an empty field (back to the NPC price), `None` for something that is no price.
    pub fn parse(text: &str) -> Option<Option<u32>> {
        let t = text.trim().to_lowercase().replace(' ', "");
        if t.is_empty() {
            return Some(None);
        }
        let (num, factor) = if let Some(n) = t.strip_suffix("mio").or_else(|| t.strip_suffix('m')) {
            (n, 1_000_000.0)
        } else if let Some(n) = t.strip_suffix("tsd").or_else(|| t.strip_suffix('k')) {
            (n, 1_000.0)
        } else {
            (t.as_str(), 1.0)
        };
        let num = if factor > 1.0 {
            // "1,5k": the comma is a decimal point.
            num.replace(',', ".")
        } else {
            // "1.500" or "1,500": thousands separators.
            num.replace(['.', ','], "")
        };
        let v: f64 = num.parse().ok()?;
        let p = (v * factor).round();
        (p.is_finite() && p >= 0.0 && p <= u32::MAX as f64).then_some(Some(p as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_as_typed() {
        assert_eq!(PriceBook::parse("1500"), Some(Some(1500)));
        assert_eq!(PriceBook::parse("1.500"), Some(Some(1500)));
        assert_eq!(PriceBook::parse("12k"), Some(Some(12_000)));
        assert_eq!(PriceBook::parse("1,5k"), Some(Some(1500)));
        assert_eq!(PriceBook::parse("2m"), Some(Some(2_000_000)));
        assert_eq!(PriceBook::parse("1,2 Mio"), Some(Some(1_200_000)));
        assert_eq!(PriceBook::parse(""), Some(None));
        assert_eq!(PriceBook::parse("viel"), None);
    }

    #[test]
    fn own_price_replaces_npc_price() {
        let mut b = PriceBook::default();
        assert_eq!(b.value("Brigan", 10, 3730), 3730);
        b.custom.insert("Brigan".into(), 1000);
        assert_eq!(b.value("Brigan", 10, 3730), 10_000);
        assert_eq!(b.value("Jellopy", 5, 15), 15);
        // Overcharge raises the NPC price by 24 %, not the own prices.
        b.overcharge = true;
        assert_eq!(b.value("Jellopy", 100, 1500), 1860);
        assert_eq!(b.value("Brigan", 10, 3730), 10_000);
    }

    #[test]
    fn market_price_only_when_chosen() {
        let mut b = PriceBook::default();
        b.market.insert("Elunium".into(), 100_000);
        assert_eq!(b.value("Elunium", 2, 1100), 1100, "off by default: NPC price");
        b.use_market = true;
        assert_eq!(b.value("Elunium", 2, 1100), 200_000);
        assert_eq!(b.value("Jellopy", 5, 15), 15, "no market price: NPC price");
        // The own price still comes first.
        b.custom.insert("Elunium".into(), 90_000);
        assert_eq!(b.value("Elunium", 2, 1100), 180_000);
    }

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("grindwatch_prices_{}", std::process::id()));
        let path = dir.join("item-preise.json");
        let mut b = PriceBook::default();
        b.custom.insert("Brigan".into(), 1000);
        b.overcharge = true;
        b.use_market = true;
        b.save(&path).unwrap();
        assert_eq!(PriceBook::load(&path), b);
        // Switched off by the player: stays off.
        b.overcharge = false;
        b.use_market = false;
        b.save(&path).unwrap();
        assert_eq!(PriceBook::load(&path), b);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn overcharge_and_market_prices_by_default() {
        let dir = std::env::temp_dir().join(format!("grindwatch_prices_defaults_{}", std::process::id()));
        let path = dir.join("item-preise.json");
        let _ = std::fs::remove_dir_all(&dir);
        // A new installation.
        let b = PriceBook::load(&path);
        assert!(b.overcharge && b.use_market);
        // A file of an earlier version with both off: on once.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("npc-verkauf.json"), r#"{"overcharge": false, "market": false}"#).unwrap();
        let b = PriceBook::load(&path);
        assert!(b.overcharge && b.use_market);
        assert!(std::fs::read_to_string(dir.join("npc-verkauf.json")).unwrap().contains("\"defaults\": 2"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
