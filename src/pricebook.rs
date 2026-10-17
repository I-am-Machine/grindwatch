//! The player's own item prices: what an item brings when sold to other players. A price set
//! here replaces the NPC sell price in Zeny/h and in the loot totals; items without one keep the
//! NPC price, or, when the player chose so, the market price from the player stores (see
//! `market`). Kept in `item-preise.json`. The maps of all players count with the same settings:
//! the tracker sends them with its question (`query`).

use std::collections::BTreeMap;
use std::path::Path;

/// Extra a merchant's Overcharge (level 10) gets when selling to an NPC, in percent.
pub const OVERCHARGE_PCT: u64 = 24;
/// The own prices in a question to the market server take at most this many characters (the
/// server reads at most 16 KB of a request's head), and the server takes at most `OWN_MAX`.
const OWN_QUERY: usize = 6000;
const OWN_MAX: usize = 1000;

/// Where the value of an item comes from (`PriceBook::source`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Own,
    Market,
    Npc,
}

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

    /// `npc`, for a rate (Zeny per hour at NPC prices).
    pub fn npc_rate(&self, per_h: f64) -> f64 {
        if self.overcharge {
            per_h * (100 + OVERCHARGE_PCT) as f64 / 100.0
        } else {
            per_h
        }
    }

    /// Where the value of `item` comes from: the own price, else the market price (when chosen
    /// and known), else the NPC price.
    pub fn source(&self, item: &str) -> Source {
        if self.custom.contains_key(item) {
            Source::Own
        } else if self.use_market && self.market.contains_key(item) {
            Source::Market
        } else {
            Source::Npc
        }
    }

    /// Value of `amount` pieces of `item` whose NPC value is `npc_total`, as `source` says.
    pub fn value(&self, item: &str, amount: u64, npc_total: u64) -> u64 {
        match self.source(item) {
            Source::Own => self.custom[item] as u64 * amount,
            Source::Market => self.market[item] as u64 * amount,
            Source::Npc => self.npc(npc_total),
        }
    }

    /// The settings as query parameters for the map values of all players (`market_server`,
    /// `GET /api/v1/maps`), so the server counts their loot as the "Zeny" page does: "market=0&oc=1",
    /// and the own prices as JSON ("own=…") when there are any, as many as fit in `OWN_QUERY`
    /// characters.
    pub fn query(&self) -> String {
        use crate::market_net::enc;
        let mut q = format!("market={}&oc={}", self.use_market as u8, self.overcharge as u8);
        // "{" and "}" take 3 characters each once encoded, every comma 3.
        let (mut entries, mut len) = (Vec::new(), 6);
        for (item, p) in &self.custom {
            let entry = format!("{}:{}", serde_json::to_string(item).unwrap_or_default(), p);
            len += enc(&entry).len() + 3;
            if len > OWN_QUERY {
                break;
            }
            entries.push(entry);
        }
        if !entries.is_empty() {
            q.push_str(&format!("&own={}", enc(&format!("{{{}}}", entries.join(",")))));
        }
        q
    }

    /// The settings a question names (`query`, the values decoded). Without them, as trackers
    /// before 1.3.158 ask: market prices where known, else NPC prices, no Overcharge.
    pub fn from_query(market: Option<&str>, oc: Option<&str>, own: Option<&str>) -> Self {
        let on = |v: Option<&str>, default: bool| v.map_or(default, |v| matches!(v, "1" | "true"));
        let mut custom: BTreeMap<String, u32> = own.and_then(|o| serde_json::from_str(o).ok()).unwrap_or_default();
        if custom.len() > OWN_MAX {
            custom = custom.into_iter().take(OWN_MAX).collect();
        }
        Self { custom, overcharge: on(oc, false), use_market: on(market, true), market: BTreeMap::new() }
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
    fn the_source_of_each_value() {
        let mut b = PriceBook { overcharge: true, ..Default::default() };
        b.market.insert("Elunium".into(), 100_000);
        b.custom.insert("Brigan".into(), 1000);
        assert_eq!((b.source("Brigan"), b.source("Elunium"), b.source("Jellopy")), (Source::Own, Source::Npc, Source::Npc));
        b.use_market = true;
        assert_eq!(b.source("Elunium"), Source::Market);
        assert!((b.npc_rate(100_000.0) - 124_000.0).abs() < 1e-6);
        b.overcharge = false;
        assert_eq!(b.npc_rate(100_000.0), 100_000.0);
    }

    /// The settings travel to the market server as the question for all players' maps.
    #[test]
    fn settings_as_a_question() {
        let mut b = PriceBook { overcharge: true, use_market: false, ..Default::default() };
        assert_eq!(b.query(), "market=0&oc=1");
        b.custom.insert("Old Blue Box".into(), 25_000);
        b.custom.insert("Jellopy".into(), 3);
        let q = b.query();
        assert_eq!(q, "market=0&oc=1&own=%7B%22Jellopy%22%3A3%2C%22Old%20Blue%20Box%22%3A25000%7D");
        // Read back as the server decodes it.
        let own = q.split("own=").nth(1).unwrap().replace("%7B", "{").replace("%7D", "}").replace("%22", "\"").replace("%3A", ":").replace("%2C", ",").replace("%20", " ");
        let back = PriceBook::from_query(Some("0"), Some("1"), Some(&own));
        assert_eq!((back.custom, back.overcharge, back.use_market), (b.custom.clone(), true, false));
        // Trackers before: market prices where known, no Overcharge; nonsense gives no own prices.
        let old = PriceBook::from_query(None, None, None);
        assert!(old.use_market && !old.overcharge && old.custom.is_empty());
        assert!(PriceBook::from_query(None, None, Some("{kaputt")).custom.is_empty());
        // Far too many own prices: as many as fit.
        for i in 0..2000 {
            b.custom.insert(format!("Item Nummer {i}"), i);
        }
        let q = b.query();
        assert!(q.len() < OWN_QUERY + 40 && q.ends_with("%7D"), "{}", q.len());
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
