//! The "Markt" page: a search over the prices of the player stores on the common market server,
//! and for the item picked its current prices in vending shops and buying stores with a chart
//! of the daily medians. Everything else runs by itself: store windows are read and shared,
//! the server is found through the download page. Also keeps the market prices of the price list
//! up to date.

use super::{duration_short, fmt_compact, fmt_int, reg, semi, zeny_short, App, BAD, BASE, BG, GOOD, JOB, LINE, MUTED, SP, SURFACE, TEXT, WARN};
use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use grindwatch::funnel::{self, FunnelState, Reach};
use grindwatch::itemdesc::{self, Tone};
use grindwatch::mapshare::{CharPoint, ClassRow, MapDetail, MapRank};
use grindwatch::market::{self, HistoryDay, ItemDetail, KindStats, MarketState, Offer, ServerStatus, StoreKind};
use grindwatch::pricebook::{PriceBook, OVERCHARGE_PCT};
use grindwatch::{tr, trf};
use std::time::{Duration, Instant};

/// The search goes out once the typing paused this long.
const TYPE_PAUSE: Duration = Duration::from_millis(350);
/// Market prices of the price list are asked again after this long (the market thread keeps
/// them longer when nothing changed).
const ASK_EVERY: Duration = Duration::from_secs(60);
/// A search or an item that could not be loaded is asked again after this long, and an open
/// item is refreshed this often.
const RETRY_EVERY: Duration = Duration::from_secs(15);
const REFRESH_EVERY: Duration = Duration::from_secs(120);
/// Characters listed in the tooltip of a map of all players; the map's card lists all.
const TIP_POINTS: usize = 12;
/// The list of items seen (no search typed) is asked again this often.
const LIST_EVERY: Duration = Duration::from_secs(30);
/// New prices on the server (`MarketState::fresh`) have the list, a search and an open item asked
/// again at once, but at most this often: one store's rows come in a few uploads.
const FRESH_GAP: Duration = Duration::from_secs(3);
/// What a store window shares, on hover of the line about sharing.
fn share_note() -> &'static str {
    tr!("Gesendet werden Item, Preis, Menge, Art des Shops (Verkauf oder Ankauf), Map, wo dein Char beim Öffnen des Shops stand (die Koordinaten unter der Minimap), Zeit, der Name des Händlers und die Affixe, wenn du ein Item im Shop öffnest, dazu der Name deines Chars, der den Shop geöffnet hat: den sieht nur der Betreiber des Marktservers, zur Fehlersuche, andere Spieler nie. Dein eigener Verkaufs- oder Kauf-Shop (auch über Part Timer) geht mit dem Namen deines Chars als Händler mit, sobald das Spiel ihn eröffnet hat; Bilder davon nie.")
}
const SEARCH_ID: &str = "market_query";
const AFFIX_ID: &str = "market_affix";
fn affix_query_tip() -> &'static str {
    tr!("Jede Bedingung muss passen, jede auf einem Affix des Stücks (ein Stück hat bis zu 4). Eine Zahl gehört zum Affix daneben und heißt „mindestens“: ATK 30 findet ATK +30 und mehr, aber nicht MATK +30. Bei Minus-Affixen zählt der Betrag (Demon 10 findet -10 %), mit % nur Prozentwerte. Ein Wort allein (MATK, Demon, Hydra) sucht ein Affix oder eine Karte mit diesem Wort.")
}
/// What the name in an offer is: a vending window names its merchant, the Shop Search the store.
fn who_merchant_tip() -> &'static str {
    tr!("Der Händler: sein Name steht in der Titelleiste des Verkaufsfensters. Den Ladennamen (das Schild über dem Händler) zeigt das Fenster nicht, ihn kennt nur die Shop-Suche. Klick zeigt das Stück.")
}
fn who_shop_tip() -> &'static str {
    tr!("Der Laden, wie die Shop-Suche ihn nennt (das Schild über dem Händler). Den Händler zeigt die Shop-Suche nicht; öffnest du den Laden selbst, steht er dabei. Klick zeigt das Stück.")
}
fn who_unknown_tip() -> &'static str {
    tr!("Weder Händler noch Laden gelesen. Klick zeigt das Stück.")
}
/// What the place "bei x, y" after the map is.
fn pos_tip() -> &'static str {
    tr!("„bei x, y“: dort stand der Char, der den Laden geöffnet hat (die Koordinaten unter seiner Minimap). Der Händler steht in Sichtweite davon: ein Laden öffnet sich nur, wenn man im Spiel auf den Händler klickt.")
}
/// What the /navi button under an offer's place does.
fn navi_tip() -> &'static str {
    tr!("Klick kopiert den Befehl. Im Spiel in die Chatzeile einfügen (Strg+V) und Enter drücken: die Navigation des Spiels zeigt dir den Weg zu der Stelle, an der der Char stand, der den Laden geöffnet hat. Der Händler steht in Sichtweite davon.")
}
/// The /navi button says "kopiert" this long after a click.
const NAVI_COPIED_FOR: Duration = Duration::from_secs(3);
/// Why a piece card shows no options, and what reads them.
fn no_affixes_tip() -> &'static str {
    tr!("Das Item-Fenster dieses Stücks zeigte keine Affixe, oder es wurde nicht gelesen. Grindwatch liest die Affixe aus dem Item-Fenster im Spiel: im Shop die Zeile anklicken und das Item-Fenster öffnen; Enchants kommen dazu, wenn ihr Fenster aus dem Slot geöffnet wird.")
}
/// What a median is and what stays out of the lowest and highest price.
fn median_rule() -> &'static str {
    tr!("Median = der mittlere Preis: alle Preise der Größe nach sortiert, der in der Mitte (bei gerader Anzahl der Schnitt der beiden mittleren). Die Hälfte der Angebote ist billiger, die Hälfte teurer; ein einzelner Wucher- oder Tippfehlerpreis verschiebt ihn kaum, anders als einen Durchschnitt.")
}
fn outlier_rule() -> &'static str {
    tr!("Niedrigster und höchster Preis lassen Ausreißer weg: Preise unter einem Zehntel oder über dem Zehnfachen des Medians (Tippfehler eines Händlers, falsch gelesene Ziffer).")
}
/// How the per-hour values of the map ranking come about: all players' (medians over the
/// characters) or the own characters' (their totals over their time).
fn rate_rule(own: bool) -> &'static str {
    if own {
        tr!("Rechnung: was deine Chars dort zusammen bekommen haben ÷ ihre Zeit dort zusammen.")
    } else {
        tr!("Rechnung: jeder Char für sich, sein Wert dort ÷ seine Zeit dort (ab 10 Minuten), davon der Median über die Chars: der mittlere Wert, die Hälfte der Chars liegt darüber, die Hälfte darunter. Ein einzelner Ausreißer-Char verschiebt ihn kaum.")
    }
}
/// How the Zeny of the maps are counted: as the "Zeny" page's settings say (own prices, "Marktpreise
/// verwenden", Overcharge), "wie auf deiner Zeny-Seite eingestellt: Marktpreis (wo bekannt), sonst
/// NPC-Preis mit Overcharge (+24 %)".
fn pricing_text(prices: &PriceBook) -> String {
    let mut steps = Vec::new();
    if !prices.custom.is_empty() {
        steps.push(tr!("dein eigener Preis").to_string());
    }
    if prices.use_market {
        steps.push(tr!("Marktpreis (wo bekannt)").to_string());
    }
    steps.push(if prices.overcharge { trf!("NPC-Preis mit Overcharge (+{} %)", OVERCHARGE_PCT) } else { tr!("NPC-Preis").to_string() });
    let mut t = trf!("wie auf deiner Zeny-Seite eingestellt: {}", steps.join(&format!(", {} ", tr!("sonst"))));
    if !prices.use_market {
        t.push_str("; ");
        t.push_str(tr!("„Marktpreise verwenden“ ist dort aus"));
    }
    t
}

/// The price an item of a map counts with (`MapItem::market` is its market price where known,
/// whatever the settings), its colour and what it is.
fn item_price(prices: &PriceBook, i: &grindwatch::mapshare::MapItem) -> (u64, Color32, String) {
    let own = prices.custom.iter().find(|(item, _)| item.to_lowercase() == i.item.to_lowercase()).map(|(_, p)| *p as u64);
    let npc = zeny_short(i.npc as f64);
    match (own, i.market.filter(|_| prices.use_market)) {
        (Some(p), _) => (
            p,
            BASE,
            match i.market {
                Some(m) => trf!("Dein eigener Preis (NPC: {}, Markt: {})", npc, zeny_short(m as f64)),
                None => trf!("Dein eigener Preis (NPC: {})", npc),
            },
        ),
        (None, Some(m)) => (m, BASE, trf!("Marktpreis (NPC: {})", npc)),
        (None, None) => {
            let mut t = if prices.overcharge { trf!("NPC-Preis mit Overcharge (+{} %), ohne: {}", OVERCHARGE_PCT, npc) } else { tr!("NPC-Preis").to_string() };
            match i.market {
                Some(m) => {
                    t.push_str(". ");
                    t.push_str(&trf!("Marktpreis {} zählt nicht: „Marktpreise verwenden“ ist auf der Zeny-Seite aus", zeny_short(m as f64)));
                }
                None => {
                    t.push_str(", ");
                    t.push_str(tr!("am Markt noch nicht gesehen"));
                }
            }
            (prices.npc(i.npc), MUTED, t)
        }
    }
}

/// "2 Chars, zusammen 5 h gefarmt": the own characters behind a map and their time there.
fn farmed(chars: u32, hours: f64) -> String {
    let time = duration_short(hours * 3600.0);
    if chars == 1 {
        trf!("{} Char, zusammen {} gefarmt", chars, time)
    } else {
        trf!("{} Chars, zusammen {} gefarmt", chars, time)
    }
}

/// Whether the value at NPC prices differs from the Zeny per hour enough to show beside it.
fn npc_differs(zeny: f64, npc: f64) -> bool {
    (zeny - npc).abs() > 0.005 * npc.max(1.0)
}

/// What the diagnostic reports send, and when, on hover of their switch.
fn diagnostics_note() -> &'static str {
    tr!("Hilft, Fehler des Trackers zu finden. Normalerweise bleibt das alles auf deinem PC (nur die letzten Bilder und Meldungen werden aufgehoben). Erst wenn der Betreiber des Marktservers mit dir einen Fehler sucht und dafür deinen Tracker anfragt, gehen bis zum Ende der Suche an den Marktserver: Bilder des Spielfensters, wenn der Tracker es falsch zu lesen scheint, und eins pro Char am Tag; die Protokolle des Trackers; Meldungen zu Namen, Maps, Beute und Shops, die er nicht lesen kann, mit Ausschnitten des Spielbilds; die Aufnahmen des Markt-Lesens. Darauf ist zu sehen, was das Spiel zeigt, auch Namen anderer Spieler und der Chat. Das sieht nur der Betreiber des Marktservers, andere Spieler nie, und kein Bild, solange ein anderes Fenster vor dem Spiel liegt. Aus: nichts davon wird gemacht oder gesendet, auch nicht auf Anfrage. Die Preise aus Shops gehen immer, die Map-Werte, solange sie geteilt werden.")
}

fn maps_note() -> &'static str {
    tr!("Gesendet wird pro Char und Map: die Map, was aufgehoben wurde (Items und Menge), Gewicht, Base-EXP und Kills mit der jeweils gemessenen Zeit, das Base-Level, die Klasse (aus dem Charakterfenster), ob er in einer Party war, und die Uhrzeit. Dazu für die EXP-Tabelle Strecken des EXP-Balkens: das Level, von welchem bis zu welchem Pixel der Balken lief und wie viel Base-EXP der Kampflog dazwischen zeigte. Kein Charname: ein Char ist nur eine Zufallskennung, die ohne deinen PC keinem Namen zuzuordnen ist.")
}

/// What the button for short item names in the game does, on hover.
fn short_names_tip() -> &'static str {
    tr!("BluePot statt Blue Potion, VVVS statt Very Very Very Strong: weniger Text im Bild, weniger Lag bei vielen Shops. Das Original bleibt aufgehoben, nach einem Patch kürzt Grindwatch von selbst neu, und an den Markt gehen immer die vollen Namen.")
}

/// On the market page, where this PC has the game: the button that writes short item names into
/// its client or puts the game's back (`kurznamen_spiel`), how it is now in one line, and a second
/// only while something waits (the stars for data.grf) or went wrong.
fn short_names_box(ui: &mut egui::Ui) {
    use grindwatch::kurznamen_spiel::{self as kurz, Client, Failure, Outcome};
    let s = kurz::status();
    if s.client == Client::Missing {
        return;
    }
    ui.add_space(8.0);
    egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let short = s.client == Client::Short;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let label = if s.busy {
                tr!("Einen Moment…")
            } else if short {
                tr!("Originalnamen im Spiel zurückholen")
            } else {
                tr!("Namen im Spiel kürzen")
            };
            let button = egui::Button::new(RichText::new(label).font(semi(12.5)).color(TEXT)).fill(BG).stroke(Stroke::new(1.0, LINE)).corner_radius(8);
            let enabled = !s.busy && s.client != Client::Foreign;
            if ui.add_enabled(enabled, button).on_hover_text(short_names_tip()).on_disabled_hover_text(short_names_tip()).clicked() {
                kurz::start(!short);
            }
            // The last click (or the shortening after a patch), else how the game has it.
            let restart = tr!("Gilt ab dem nächsten Client-Start.");
            let (now, color) = match &s.outcome {
                Some(Outcome::Shortened(n)) => (format!("{} {restart}", trf!("{} Namen gekürzt.", fmt_int(*n as u64))), GOOD),
                Some(Outcome::AfterPatch(n)) => (format!("{} {restart}", trf!("Nach dem Patch {} Namen neu gekürzt.", fmt_int(*n as u64))), GOOD),
                Some(Outcome::Restored) => (format!("{} {restart}", tr!("Originalnamen zurück.")), GOOD),
                Some(Outcome::Failed(Failure::Foreign)) => (tr!("Nichts geändert: Die Item-Datei hat fremde Kurznamen.").into(), BAD),
                Some(Outcome::Failed(Failure::Io(e))) => (trf!("Nichts geändert: Datei des Spiels nicht schreibbar ({}).", e), BAD),
                Some(Outcome::Failed(Failure::Check(e))) => (trf!("Nichts geändert: Gekürzte Datei fehlerhaft ({}).", e), BAD),
                None => match s.client {
                    Client::Short => (tr!("Kurze Namen sind an.").into(), MUTED),
                    Client::Foreign => (tr!("Die Item-Datei hat fremde Kurznamen: Grindwatch lässt sie.").into(), MUTED),
                    Client::Original | Client::Missing => (tr!("Weniger Lag bei vielen Shops.").into(), MUTED),
                },
            };
            ui.add(egui::Label::new(RichText::new(now).font(reg(12.0)).color(color)).wrap());
        });
        let line = |ui: &mut egui::Ui, text: String, color: Color32| {
            ui.add_space(3.0);
            ui.add(egui::Label::new(RichText::new(text).font(reg(11.5)).color(color)).wrap());
        };
        match s.waiting {
            Some(true) => line(ui, tr!("Sterne (VVVS) folgen, sobald alle Clients zu sind.").into(), MUTED),
            Some(false) => line(ui, tr!("Sterne kommen zurück, sobald alle Clients zu sind.").into(), MUTED),
            None => {}
        }
        if let Some(e) = &s.stars_failed {
            line(ui, trf!("Sterne nicht geändert ({}).", e), BAD);
        }
        if s.busy || s.waiting.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
    });
}

#[derive(Default)]
pub(super) struct MarketUi {
    /// The item name searched for (a part of the name is enough), and, when the affix search is
    /// switched on, the affixes the pieces must have too (an Arc Wand with MATK).
    query: String,
    affix: String,
    affix_on: bool,
    /// The item pictures shown so far (read from the game's data.grf, see `itemicons`); `None`
    /// for items without one.
    icons: std::collections::HashMap<String, Option<egui::TextureHandle>>,
    typed_at: Option<Instant>,
    /// The search last sent, when, whether a server was known then, and the server's prices as of
    /// then (`MarketState::fresh`).
    sent_query: Option<String>,
    sent_at: Option<Instant>,
    sent_with_server: bool,
    sent_fresh: u64,
    /// The item opened from the search, or only its pieces alike (see `market::Pick`).
    selected: Option<market::Pick>,
    detail_at: Option<Instant>,
    /// The open item (`Pick::key`) and the server's prices as of its last asking.
    detail_fresh: Option<(String, u64)>,
    /// All stores of the open item are listed, not only the latest.
    all_offers: bool,
    /// The order of the stores of the open item and of the pieces of the affix search.
    offer_sort: OfferSort,
    /// The order of the item list (with a search or without).
    list_sort: ListSort,
    /// The item list holds one entry per item (the view "Nach Item"), not every set of cards and
    /// options of a piece of gear apart.
    grouped: bool,
    /// Only vending shops or only buying stores, in the search, the affix search and the open
    /// item's stores (`None`: both).
    kind_filter: Option<StoreKind>,
    /// The piece opened from the offers (or a search by options): its card shows it like the
    /// game's item window. Kept as clicked, so it still shows when a refresh no longer lists it.
    piece: Option<Offer>,
    /// The piece card was just opened and is scrolled into view on its next frame.
    piece_scroll: bool,
    /// An entry of the list was just opened: on the next frame the list, then a few rows over the
    /// item's prices, is scrolled to its top (it held every item, the click may have been far down).
    list_scroll: bool,
    /// Card and enchantment descriptions unfolded in the piece card, by name.
    open_desc: std::collections::HashSet<String>,
    /// The item's own description is shown in its detail.
    item_desc_open: bool,
    /// The description shown, by name (lower case), for names the client has several for.
    desc_variant: std::collections::HashMap<String, usize>,
    /// The search field got the focus since the page was opened.
    focused: bool,
    /// The market thread's state as last copied, and its version.
    state: Option<MarketState>,
    state_ver: u64,
    /// Market prices copied into the price book at this version.
    synced_ver: u64,
    /// When the price list's market prices were last asked for, and for how many items.
    asked: Option<(Instant, usize)>,
    /// The maps of all players are shown on the Zeny page ("Alle Spieler") instead of the own
    /// ones; then the ranking's filter, the column it is sorted by, the map picked, and when the
    /// ranking and the map were last asked for (and with which filter).
    maps_shared: bool,
    own_selected: Option<String>,
    map_filter: MapFilter,
    map_sort: MapSort,
    map_selected: Option<String>,
    ranking_asked: Option<(Instant, String)>,
    map_detail_asked: Option<(Instant, String)>,
    /// The /navi command last copied from an offer, and when (see [`navi_button`]).
    navi_copied: Option<(String, Instant)>,
    /// The price alarms' fields (`pricealarm_ui`).
    alarm: pricealarm_ui::Form,
}

#[path = "pricealarm_ui.rs"]
pub(super) mod pricealarm_ui;

/// What the ranking is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MapFilter {
    days: u32,
    /// Index into `levels()`.
    level: usize,
    solo: bool,
}

impl Default for MapFilter {
    fn default() -> Self {
        Self { days: 30, level: 0, solo: false }
    }
}

/// Level ranges to pick from: label, from, to (0: open).
fn levels() -> [(&'static str, u32, u32); 5] {
    [(tr!("Alle Level"), 0, 0), (tr!("Level 1–49"), 1, 49), (tr!("Level 50–69"), 50, 69), (tr!("Level 70–89"), 70, 89), (tr!("Level 90+"), 90, 0)]
}
/// Periods to pick from, in days.
const PERIODS: [u32; 3] = [7, 30, 90];

impl MapFilter {
    fn query(&self) -> String {
        let levels = levels();
        let (_, from, to) = levels[self.level.min(levels.len() - 1)];
        format!("days={}&level_min={}&level_max={}&solo={}", self.days, from, to, self.solo as u8)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum MapSort {
    #[default]
    Zeny,
    Weight,
    Exp,
    Kills,
    Hours,
}

impl MapSort {
    fn value(self, m: &MapRank) -> Option<f64> {
        match self {
            MapSort::Zeny => m.zeny_market_per_h.or(m.zeny_npc_per_h),
            MapSort::Weight => m.weight_per_h,
            MapSort::Exp => m.exp_per_h,
            MapSort::Kills => m.kills_per_h,
            MapSort::Hours => Some(m.hours),
        }
    }
}

/// The maps ordered by a column, highest first; maps without that value last.
fn sorted_maps(maps: &[MapRank], by: MapSort) -> Vec<&MapRank> {
    let mut v: Vec<&MapRank> = maps.iter().collect();
    v.sort_by(|a, b| match (by.value(a), by.value(b)) {
        (Some(x), Some(y)) => y.total_cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b.hours.total_cmp(&a.hours),
    });
    v
}

/// The order of a list of offers: newest first (as the server sends them), or by price.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum OfferSort {
    #[default]
    Newest,
    PriceUp,
    PriceDown,
}

fn offer_sorts() -> [(&'static str, OfferSort, &'static str); 3] {
    [
        (tr!("Neueste zuerst"), OfferSort::Newest, tr!("Zuletzt gesehen oben")),
        (tr!("Preis aufsteigend"), OfferSort::PriceUp, tr!("Günstigster Preis oben, bei gleichem Preis das neueste")),
        (tr!("Preis absteigend"), OfferSort::PriceDown, tr!("Höchster Preis oben, bei gleichem Preis das neueste")),
    ]
}

/// The order of the item list: `Usual` is the newest first without a search and the best
/// match first with one (the server's ranking); the others are the same either way. By price
/// means the price at the right of the row; items without one stand last.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum ListSort {
    #[default]
    Usual,
    Newest,
    PriceUp,
    PriceDown,
}

/// The orders to pick from above the item list, with a search typed (`search`) or without.
fn list_sorts(search: bool) -> Vec<(&'static str, ListSort, &'static str)> {
    let up = tr!("Günstigster Preis oben: der große Preis rechts in der Zeile, zu dem das Item zuletzt gesehen wurde. Items ohne Preis stehen unten.");
    let down = tr!("Höchster Preis oben: der große Preis rechts in der Zeile, zu dem das Item zuletzt gesehen wurde. Items ohne Preis stehen unten.");
    let mut v = Vec::with_capacity(4);
    if search {
        v.push((tr!("Beste Treffer"), ListSort::Usual, tr!("Was am besten zum Suchtext passt oben")));
        v.push((tr!("Neueste zuerst"), ListSort::Newest, tr!("Zuletzt gesehen oben")));
    } else {
        v.push((tr!("Neueste zuerst"), ListSort::Usual, tr!("Zuletzt gesehen oben")));
    }
    v.push((tr!("Preis aufsteigend"), ListSort::PriceUp, up));
    v.push((tr!("Preis absteigend"), ListSort::PriceDown, down));
    v
}

/// The entries of the list in that order (`search`: a search was typed, the hits come in the
/// server's ranking); at the same price the newest first.
fn sorted_hits(hits: &[market::ItemHit], by: ListSort, search: bool) -> Vec<&market::ItemHit> {
    let mut v: Vec<&market::ItemHit> = hits.iter().collect();
    let newest = |a: &&market::ItemHit, b: &&market::ItemHit| b.last_seen.cmp(&a.last_seen);
    match by {
        ListSort::Usual if search => {}
        ListSort::Usual | ListSort::Newest => v.sort_by(newest),
        ListSort::PriceUp | ListSort::PriceDown => v.sort_by(|a, b| {
            // The big price of the row: the one it was seen at last (servers before 1.3.161: the
            // best of the 7 days).
            let price = match (a.last_price.or(a.price), b.last_price.or(b.price)) {
                (Some(x), Some(y)) if by == ListSort::PriceUp => x.cmp(&y),
                (Some(x), Some(y)) => y.cmp(&x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            };
            price.then_with(|| newest(a, b))
        }),
    }
    v
}

/// The choices of `MarketUi::grouped`: label, grouped, tooltip.
fn list_views() -> [(&'static str, bool, &'static str); 2] {
    [
        (tr!("Alle Varianten"), false, tr!("Jedes Ausrüstungsteil einmal je Kombination aus Karten, Affixen und Enchants, jede mit ihrem eigenen Preis. Materialien und Karten stehen einmal da.")),
        (
            tr!("Nach Item"),
            true,
            tr!("Eine Zeile pro Item: alle Stücke zusammen, egal mit welchen Karten, Affixen und Enchants, mit dem Preis des ganzen Items. Klick zeigt alle Angebote, jedes mit seinen Affixen. Verfeinerte Stücke (+7, +9 …) haben eine eigene Zeile: Sie kosten meist ein Vielfaches."),
        ),
    ]
}

/// "12 Varianten" under an entry of the view "Nach Item".
fn variant_count_text(n: u64) -> String {
    if n == 1 {
        trf!("{} Variante", fmt_int(n))
    } else {
        trf!("{} Varianten", fmt_int(n))
    }
}

/// What an entry of the view "Nach Item" stands for: all pieces of the item, `n` entries of the
/// view "Alle Varianten" (of the stores of `kind` only, when the list shows one kind).
fn group_tip(n: u64, kind: Option<StoreKind>) -> String {
    match kind {
        None => trf!("Alle Stücke dieses Items zusammen: {} verschiedene Kombinationen aus Karten, Affixen und Enchants in den letzten 30 Tagen, unter „Alle Varianten“ jede eine eigene Zeile. Klick zeigt alle Angebote, jedes mit seinen Affixen.", fmt_int(n)),
        Some(k) => trf!("Alle Stücke dieses Items zusammen: {} verschiedene Kombinationen aus Karten, Affixen und Enchants {} in den letzten 7 Tagen, unter „Alle Varianten“ jede eine eigene Zeile. Klick zeigt alle Angebote, jedes mit seinen Affixen.", fmt_int(n), kind_place(k)),
    }
}

/// The choices of `MarketUi::kind_filter`: label, kind, tooltip.
fn kind_filters() -> [(&'static str, Option<StoreKind>, &'static str); 3] {
    [
        (tr!("Alle Läden"), None, tr!("Verkaufsstände und Kauf-Shops")),
        (tr!("Verkaufsstände"), Some(StoreKind::Vending), tr!("Nur wer das Item verkauft („bietet an“): dort kaufst du es")),
        (tr!("Kauf-Shops"), Some(StoreKind::Buying), tr!("Nur wer das Item ankauft („kauft an“): dort verkaufst du es")),
    ]
}

/// The background of a buying store's row: it buys, there is nothing to buy there.
const BUY_ROW: Color32 = Color32::from_rgb(33, 62, 80);

/// "in Kauf-Shops", for texts about what a filter of one kind found.
fn kind_place(kind: StoreKind) -> &'static str {
    match kind {
        StoreKind::Vending => tr!("in Verkaufsständen"),
        StoreKind::Buying => tr!("in Kauf-Shops"),
    }
}

/// "bietet an" for a vending shop's offer, "kauft an" for a buying shop's.
fn offer_word(selling: bool) -> &'static str {
    if selling {
        tr!("bietet an")
    } else {
        tr!("kauft an")
    }
}

/// The offers in that order; at the same price the newest first.
fn sorted_offers(offers: &[Offer], by: OfferSort) -> Vec<Offer> {
    let mut v = offers.to_vec();
    v.sort_by(|a, b| {
        let price = match by {
            OfferSort::Newest => std::cmp::Ordering::Equal,
            OfferSort::PriceUp => a.price.cmp(&b.price),
            OfferSort::PriceDown => b.price.cmp(&a.price),
        };
        price.then(b.seen_at.cmp(&a.seen_at))
    });
    v
}

/// "1,2k", "850", "+1.240", for the weight and kills columns.
fn per_h(v: Option<f64>, signed: bool) -> String {
    match v {
        None => "–".into(),
        Some(v) if signed => format!("{}{}", if v < 0.0 { "−" } else { "+" }, fmt_int(v.abs().round() as u64)),
        Some(v) => fmt_int(v.round() as u64),
    }
}

/// "vor 5 Min." and the like, from Unix seconds.
fn ago(at: i64) -> String {
    let s = (chrono::Utc::now().timestamp() - at).max(0);
    match s {
        s if s < 90 => tr!("gerade eben").into(),
        s if s < 5400 => trf!("vor {} Min.", (s + 30) / 60),
        s if s < 129_600 => trf!("vor {} Std.", (s + 1800) / 3600),
        s => trf!("vor {} Tagen", (s + 43_200) / 86_400),
    }
}

/// "14.10. 12:22", from Unix seconds, in this PC's time.
fn seen_when(at: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt(at, 0).single().map_or_else(|| "–".into(), |t| t.format("%d.%m. %H:%M").to_string())
}

/// "2026-10-13" → "13.10."
fn short_date(d: &str) -> String {
    let p: Vec<&str> = d.split('-').collect();
    match p.as_slice() {
        [_, m, day] => format!("{}.{}.", day, m),
        _ => d.to_string(),
    }
}

/// Where an offer was seen, as the lists show it in place of the map: "Shop-Suche" for a hit of
/// the game's shop search (it names the store, but no map), else its map, with where the store
/// was opened when that is known ("Prontera Market Street bei 152, 87", see [`pos_tip`]); `None`
/// without a map.
fn offer_place(o: &Offer) -> Option<String> {
    if o.source == market::SEARCH {
        Some(tr!("Shop-Suche").to_string())
    } else if o.map.trim().is_empty() {
        None
    } else {
        Some(match o.pos {
            Some((x, y)) => trf!("{} bei {}, {}", map_name(&o.map), x, y),
            None => map_name(&o.map),
        })
    }
}

/// Who sent an offer, which the server tells its operator only (`Offer::reader`, `Offer::install`):
/// "Jaypee", the character whose game window read it; without one the sending tracker ("deinem
/// Tracker" for this PC's `own_install`, else "Tracker d1aa89c6"); with the hover text. Shown as
/// "gesendet von …" (see [`sender_job`]). `None` on every other market page.
fn offer_sender(o: &Offer, own_install: &str) -> Option<(String, String)> {
    if o.install.is_empty() {
        return None;
    }
    let own = own_install.starts_with(o.install.as_str());
    let label = match (o.reader.trim(), own) {
        ("", true) => tr!("deinem Tracker").to_string(),
        ("", false) => format!("Tracker {}", o.install),
        (r, _) => r.to_string(),
    };
    let who = if own { trf!("Gesendet von deinem Tracker ({}).", o.install) } else { trf!("Gesendet von dem Tracker {}.", o.install) };
    let char = match o.reader.trim() {
        "" => tr!("Den Char kennt der Server nicht: ältere Tracker schicken ihn nicht mit, und ohne gelesenen Namen gibt es keinen.").to_string(),
        r => trf!("Gelesen im Spielfenster von {}.", r),
    };
    Some((label, format!("{who} {char} {}", tr!("Das siehst nur du, als Betreiber des Marktservers."))))
}

/// The line under the merchant with who sent the offer (`who` of [`offer_sender`]): "gesendet
/// von" muted, the character in the text's colour, so it does not pass for the merchant.
fn sender_job(who: &str, size: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(&format!("{} ", tr!("gesendet von")), 0.0, egui::TextFormat { font_id: reg(size), color: MUTED, ..Default::default() });
    job.append(who, 0.0, egui::TextFormat { font_id: semi(size), color: TEXT, ..Default::default() });
    job
}

/// Whether [`offer_place`] names where the store was opened.
fn shows_pos(o: &Offer) -> bool {
    o.pos.is_some() && o.source != market::SEARCH && !o.map.trim().is_empty()
}

/// The game's command that guides a character to where an offer's store was opened ("/navi
/// prt_mk_g1 152/87"), where [`offer_place`] names that place and the game's navigation knows the
/// map (`mapnames::navi_command`).
fn offer_navi(o: &Offer) -> Option<String> {
    let (x, y) = o.pos.filter(|_| shows_pos(o))?;
    grindwatch::mapnames::navi_command(&o.map, x, y)
}

/// The /navi command `cmd` as a small button with "kopieren" after it, "kopiert" a while after a
/// click (`copied`, see `MarketUi::navi_copied`), `tip` on hover. A click copies the command; true
/// when clicked. Also the mini bosses' marks use it (`super::navi_picker`).
pub(super) fn navi_button(ui: &mut egui::Ui, cmd: &str, copied: bool, size: f32, tip: &str) -> bool {
    let mut job = egui::text::LayoutJob::default();
    job.append(cmd, 0.0, egui::TextFormat { font_id: semi(size), color: TEXT, ..Default::default() });
    let (note, color) = if copied { (tr!("kopiert"), GOOD) } else { (tr!("kopieren"), MUTED) };
    job.append(note, 8.0, egui::TextFormat { font_id: reg(size), color, ..Default::default() });
    let galley = ui.painter().layout_job(job);
    let (r, resp) = ui.allocate_exact_size(galley.size() + Vec2::new(14.0, 6.0), Sense::click());
    let p = ui.painter();
    // Its own ground: it stands out in a striped row and in the open piece's row alike.
    p.rect(r, CornerRadius::same(5), if resp.hovered() { SURFACE } else { BG }, Stroke::new(1.0, MUTED.gamma_multiply(0.45)), StrokeKind::Inside);
    p.galley(r.center() - galley.size() / 2.0, galley, TEXT);
    if copied {
        // "kopiert" goes again by itself.
        ui.ctx().request_repaint_after(NAVI_COPIED_FOR);
    }
    let clicked = resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    if clicked {
        ui.ctx().copy_text(cmd.to_string());
    }
    clicked
}

impl MarketUi {
    /// Whether the /navi command `cmd` was copied just now (says "kopiert").
    fn navi_just_copied(&self, cmd: &str) -> bool {
        self.navi_copied.as_ref().is_some_and(|(c, at)| c == cmd && at.elapsed() < NAVI_COPIED_FOR)
    }
}

/// A piece's options on one line, wrapped at `width`: its random options, then its enchantments,
/// in their colours (`enchants`: which are enchantments, see `market::options_and_enchants`;
/// where that is not recorded, all of them as recorded in `UNSORTED`; `item`'s name tells a
/// forged piece, see `options_apart`), " · " between.
fn affix_job(item: &str, affixes: &[String], enchants: Option<&[String]>, width: f32) -> egui::text::LayoutJob {
    let fmt = |color: Color32| egui::TextFormat { font_id: reg(11.5), color, ..Default::default() };
    let mut job = egui::text::LayoutJob::default();
    // Not recorded which is which: as recorded, in the colour of neither.
    let all: Vec<(&str, Color32)> = match options_apart(item, affixes, enchants) {
        Some((options, slots)) => options.into_iter().map(|a| (a, AFFIX)).chain(slots.into_iter().map(|a| (a, ENCHANT))).collect(),
        None => affixes.iter().map(|a| (a.as_str(), UNSORTED)).collect(),
    };
    for (i, (a, colour)) in all.into_iter().enumerate() {
        if i > 0 {
            job.append(" · ", 0.0, fmt(MUTED));
        }
        job.append(a, 0.0, fmt(colour));
    }
    job.wrap.max_width = width.max(80.0);
    job
}

/// The two prices at the right of an entry of the item list, each with what it is: big the price
/// it was really seen at last ("zuletzt"), in the colour of its kind of store; under it the best
/// of the 7 days (the lowest sold, or the highest bought when nobody sold it); and the tooltip
/// that says the same with the numbers. `kind`: the list shows one kind of store only. `None`
/// from servers before 1.3.161, which send no price of the last sighting.
fn hit_prices(h: &market::ItemHit, kind: Option<StoreKind>) -> Option<(egui::text::LayoutJob, egui::text::LayoutJob, String)> {
    let last = h.last_price?;
    let fmt = |font: egui::FontId, color: Color32| egui::TextFormat { font_id: font, color, valign: egui::Align::Center, ..Default::default() };
    let mut top = egui::text::LayoutJob::default();
    let (label, color) = if h.last_buying { (tr!("zuletzt Ankauf"), JOB) } else { (tr!("zuletzt"), BASE) };
    top.append(label, 0.0, fmt(reg(10.5), if h.last_buying { JOB } else { MUTED }));
    top.append(&format!("{} z", fmt_int(last)), 5.0, fmt(semi(14.0), color));
    let mut tip = if h.last_buying {
        trf!("Zuletzt gesehen am {} ({}): in einem Kauf-Shop für {} z angekauft. Das ist der Preis, der dort stand, nichts gemittelt.", seen_when(h.last_seen), ago(h.last_seen), fmt_int(last))
    } else {
        trf!("Zuletzt gesehen am {} ({}): in einem Verkaufsstand für {} z angeboten. Das ist der Preis, der dort stand, nichts gemittelt.", seen_when(h.last_seen), ago(h.last_seen), fmt_int(last))
    };
    let mut low = egui::text::LayoutJob::default();
    match h.price {
        Some(best) if h.buying => {
            low.append(tr!("Ankauf 7-Tage-Hoch"), 0.0, fmt(reg(10.5), JOB));
            low.append(&format!("{} z", fmt_int(best)), 4.0, fmt(semi(11.0), JOB));
            let line = if kind.is_none() {
                trf!("Darunter der höchste Ankaufspreis der letzten 7 Tage (verkauft hat es in den 7 Tagen niemand): {} z.", fmt_int(best))
            } else {
                trf!("Darunter der höchste Ankaufspreis der letzten 7 Tage: {} z.", fmt_int(best))
            };
            tip.push_str(&format!("\n{line}\n{}", outlier_rule()));
        }
        Some(best) => {
            low.append(tr!("7-Tage-Tief"), 0.0, fmt(reg(10.5), MUTED));
            low.append(&format!("{} z", fmt_int(best)), 4.0, fmt(semi(11.0), BASE));
            tip.push_str(&format!("\n{}\n{}", trf!("Darunter der niedrigste Verkaufspreis der letzten 7 Tage: {} z.", fmt_int(best)), outlier_rule()));
        }
        None => {
            low.append(tr!("in 7 Tagen nicht gesehen"), 0.0, fmt(reg(10.5), MUTED));
            tip.push('\n');
            tip.push_str(tr!("In den letzten 7 Tagen hat es niemand mit Grindwatch in einem Laden gesehen."));
        }
    }
    Some((top, low, tip))
}

/// What an entry of the search for pieces alike is (see `market::Pick`).
fn variant_tip(pick: &market::Pick) -> String {
    let mut lines = vec![pick.name()];
    lines.extend(card_lines(&pick.cards));
    lines.extend(pick.affixes.iter().cloned());
    lines.push(String::new());
    lines.push(match (pick.cards.is_empty(), pick.affixes.is_empty()) {
        (true, true) => tr!("Nur Stücke ohne Karten und Affixe: Preis und Angebote dieser Stücke allein.").to_string(),
        _ => tr!("Nur Stücke mit genau diesen Karten und Affixen: Preis und Angebote dieser Stücke allein.").to_string(),
    });
    lines.join("\n")
}

/// The tooltip of a line that names an offer's place: `tip`, and what "bei x, y" is when shown.
fn with_pos_tip(tip: &str, o: &Offer) -> String {
    if shows_pos(o) {
        format!("{tip}\n\n{}", pos_tip())
    } else {
        tip.to_string()
    }
}

/// "sograt desert" → "Sograt Desert"; map codes like "pay_fild08" stay as they are.
fn map_name(m: &str) -> String {
    let m = m.trim();
    if m.contains('_') {
        return m.to_string();
    }
    m.split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `text` cut to at most `max` characters, with "…" when cut.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(max.saturating_sub(1)).collect::<String>().trim_end())
    }
}

/// The random options of a piece.
const AFFIX: Color32 = Color32::from_rgb(190, 166, 255);
/// The cards in a piece.
const CARD: Color32 = Color32::from_rgb(238, 196, 120);
/// The enchantments in a piece's slots (see `market::options_and_enchants`).
const ENCHANT: Color32 = Color32::from_rgb(120, 220, 170);
/// Affixes of a row that does not say which are options and which enchantments (trackers before
/// 1.3.52): neither colour, and no slot.
const UNSORTED: Color32 = Color32::from_rgb(214, 214, 224);
fn unsorted_tip() -> &'static str {
    tr!("Ob Option oder Enchant, hat der Tracker bei diesem Eintrag nicht aufgezeichnet (vor 1.3.52). Grindwatch rät es nicht aus dem Namen: \"DEF +17\" kann eine Option im mittleren Kästchen sein, DEF auch ein Enchant im Slot.")
}

/// The item of a forged or brewed piece's full name with its refine ("+8 Gladius" of "+8
/// Selling`Man's Gladius", see `market::crafted_from_name`), by the client's list of items;
/// `None` for any other name.
fn crafted_base(item: &str) -> Option<String> {
    market::crafted_from_name(item, &|n| grindwatch::itemicons::known(n).then(|| n.to_string())).map(|c| c.item)
}

/// A piece's random options and its enchantments apart (`market::options_and_enchants`). A forged
/// or brewed piece has no slot an enchantment could go in (the game keeps its maker, element and
/// star crumbs where the cards and the enchantment would go), so all its affixes are the options
/// of its item window; its rows record no slots: "+8 Selling`Man's Gladius" showed its options
/// as "nicht aufgezeichnet ob Option oder Enchant" (17.10.2026).
fn options_apart<'a>(item: &str, affixes: &'a [String], enchants: Option<&[String]>) -> Option<(Vec<&'a str>, Vec<&'a str>)> {
    market::options_and_enchants(affixes, enchants).or_else(|| crafted_base(item).map(|_| (affixes.iter().map(String::as_str).collect(), Vec::new())))
}

/// The cards of a piece, each once with how often it is in: ("Archer Skeleton Card", 2).
fn card_counts(cards: &[String]) -> Vec<(&str, usize)> {
    let mut out: Vec<(&str, usize)> = Vec::new();
    for c in cards {
        match out.iter_mut().find(|(n, _)| *n == c) {
            Some((_, k)) => *k += 1,
            None => out.push((c, 1)),
        }
    }
    out
}

/// "2× Archer Skeleton Card"
fn card_line(card: &str, count: usize) -> String {
    if count > 1 {
        format!("{}× {}", count, card)
    } else {
        card.to_string()
    }
}

/// The cards of a piece, the same one counted: "2× Archer Skeleton Card".
fn card_lines(cards: &[String]) -> Vec<String> {
    card_counts(cards).into_iter().map(|(c, k)| card_line(c, k)).collect()
}

/// Whether two offers are the same piece: the same store, kind, price and map. The time seen is
/// left out, a refresh moves it on rows merged from several sightings.
fn same_store(a: &Offer, b: &Offer) -> bool {
    a.merchant == b.merchant && a.shop == b.shop && a.kind == b.kind && a.price == b.price && a.map == b.map
}

/// Where the piece is in a list of offers: with the same cards, else the same store.
fn piece_at(piece: &Offer, offers: &[Offer]) -> Option<usize> {
    offers.iter().position(|o| same_store(piece, o) && o.cards == piece.cards).or_else(|| offers.iter().position(|o| same_store(piece, o)))
}

/// A colour of the game's item window on this dark one, by its role (see `itemdesc::tone`).
/// A line of an item's data as the game writes it, its name, " : " and its value ("Type :
/// Accessory", "Required Level : 60"): the name (plain) and the value's spans. Text that only has
/// a colon in it ("Ratio: 1:2", a sentence ending in ":") is none.
fn desc_fact(spans: &[(Option<itemdesc::Rgb>, &str)]) -> Option<(String, Vec<(Option<itemdesc::Rgb>, String)>)> {
    let plain: String = spans.iter().map(|(_, t)| *t).collect();
    let at = plain.find(" : ")?;
    let name = plain[..at].trim();
    if name.is_empty() || name.chars().count() > 24 || !name.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '.' || c == '\'') || plain[at + 3..].trim().is_empty() {
        return None;
    }
    // The value's spans: what follows " : ", in its colours.
    let mut value = Vec::new();
    let mut pos = 0;
    for (c, t) in spans {
        let (start, end) = (pos, pos + t.len());
        pos = end;
        let from = start.max(at + 3);
        if from < end {
            value.push((*c, t[from - start..].to_string()));
        }
    }
    Some((name.to_string(), value))
}

fn game_colour(c: Option<itemdesc::Rgb>) -> Color32 {
    match itemdesc::tone(c) {
        Tone::Text => TEXT,
        Tone::Muted => MUTED,
        Tone::Blue => SP,
        Tone::Red => BAD,
        Tone::Green => GOOD,
    }
}

/// On the head of the list without a search.
fn list_tip() -> &'static str {
    tr!("Jedes Item, von dem jemand mit Grindwatch einen Preis gesehen hat, das zuletzt gesehene oben oder nach Preis, wie unter „Sortiert nach“ gewählt (mit „Verkaufsstände“ oder „Kauf-Shops“ die dieser Läden aus den letzten 7 Tagen). Ausrüstung steht je Kombination aus Karten und Optionen in einer eigenen Zeile, darum sind es mehr Zeilen als Items. Rechts groß der Preis, zu dem es zuletzt gesehen wurde, darunter der niedrigste Verkaufspreis der letzten 7 Tage.")
}

/// Rows of stores shown before "Alle anzeigen".
const OFFERS_SHOWN: usize = 8;

fn day_number(d: &str) -> Option<i64> {
    let date = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()?;
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp().div_euclid(86_400))
}

/// Whether there is a server to ask: this PC's own, or the common one.
fn has_server(st: &MarketState) -> bool {
    matches!(st.server, ServerStatus::Running { .. }) || market::server_url(&st.cfg, None).is_some()
}

/// Title and text of the notice while players do not reach the own server through Funnel
/// (`funnel::watch` saw it from outside); `None` while they do.
fn outage_text(url: &str, reach: &Reach) -> Option<(String, String)> {
    let Reach::Down { since, why, healed } = reach else { return None };
    let tried = match healed {
        Some(at) => trf!(
            "Grindwatch hat Tailscale Funnel um {} neu eingerichtet und versucht es höchstens alle {} Minuten wieder",
            funnel::hm(*at),
            funnel::HEAL_GAP.as_secs() / 60
        ),
        None => tr!("Grindwatch richtet Tailscale Funnel von selbst neu ein, wenn es so bleibt").to_string(),
    };
    Some((
        trf!("Öffentlich gestört seit {}", funnel::hm(*since)),
        trf!(
            "Spieler erreichen den Marktserver über {} gerade nicht: keine Updates, keine Preise. {}. Zuletzt von außen: {}. Was passiert ist, steht in {} im Datenordner.",
            url,
            tried,
            why,
            funnel::WATCH_LOG
        ),
    ))
}

/// The small status beside the title: word, colour of the dot, and the details on hover.
fn status(st: &MarketState) -> (&'static str, Color32, String) {
    let mine = if st.rejected > 0 {
        trf!(
            "Von dir heute: {} Preise gelesen, {} beim Server angekommen, {} vom Server abgelehnt, {} warten.",
            fmt_int(st.taken),
            fmt_int(st.sent),
            fmt_int(st.rejected),
            fmt_int(st.pending as u64)
        )
    } else {
        trf!("Von dir heute: {} Preise gelesen, {} beim Server angekommen, {} warten.", fmt_int(st.taken), fmt_int(st.sent), fmt_int(st.pending as u64))
    };
    match &st.server {
        ServerStatus::Running { stored, .. } => {
            let (color, reach) = match &st.funnel {
                // As the watch saw it from outside, the way players come in.
                FunnelState::Public(url) => match (funnel::reach_text(&st.funnel_reach), &st.funnel_reach) {
                    (Some(r), Reach::Down { .. }) => (BAD, trf!("Für alle unter {}: {}. Siehe unten.", url, r)),
                    (Some(r), _) => (GOOD, trf!("Für alle unter {}: {}.", url, r)),
                    (None, _) => (GOOD, trf!("Für alle erreichbar unter {}.", url)),
                },
                FunnelState::Off | FunnelState::Starting => (MUTED, tr!("Wird gerade für alle erreichbar gemacht.").to_string()),
                _ => (WARN, tr!("Noch nicht für alle erreichbar, siehe unten.").to_string()),
            };
            return (tr!("Server"), color, trf!("Dieser PC ist der Marktserver für alle: {} Preise gespeichert. {}", fmt_int(*stored), reach));
        }
        ServerStatus::Failed(e) => return (tr!("Server aus"), BAD, trf!("Der Marktserver auf diesem PC startet nicht: {}", e)),
        ServerStatus::Off => {}
    }
    if market::server_url(&st.cfg, None).is_none() {
        return (tr!("Verbinde"), MUTED, tr!("Grindwatch sucht den Marktserver.").into());
    }
    let error = match (&st.search.result, &st.upload) {
        (Some(Err(e)), _) | (_, Some((_, Err(e)))) => Some(e.clone()),
        _ => None,
    };
    match error {
        Some(e) => (tr!("Offline"), BAD, trf!("Der Markt ist gerade nicht erreichbar ({}). Gelesene Preise warten auf diesem PC und gehen später raus. {}", e, mine)),
        None => (tr!("Live"), GOOD, trf!("Verbunden mit dem Markt aller Grindwatch-Nutzer. {}", mine)),
    }
}

/// Other trackers count as "da" this long after they were last heard of (their update line
/// answers every minute, uploads come with every store).
const HEARD_RECENT: i64 = 15 * 60;

/// The light for downloads and updates on the server's PC: whether players come in through
/// Tailscale Funnel, as the watch saw it from outside (`funnel::watch`, every two minutes); colour
/// and what it means.
fn download_light(l: &market::ServerLights) -> (Color32, String) {
    if !matches!(l.server, ServerStatus::Running { .. }) {
        return (BAD, tr!("Download und Updates: aus. Der Marktserver auf diesem PC läuft nicht, also bekommen Spieler weder die Downloadseite noch Updates noch Preise.").into());
    }
    match &l.funnel {
        FunnelState::Public(url) => match &l.reach {
            Reach::Up { at, reached, of } if reached >= of => (
                GOOD,
                trf!("Download und Updates: von außen erreichbar. Um {} von außen geprüft, so wie Spieler {} aufrufen: alle {} Ingress-Adressen von Tailscale antworten.", funnel::hm(*at), url, of),
            ),
            Reach::Up { at, reached, of } => (
                WARN,
                trf!("Download und Updates: nur teilweise erreichbar. Um {} antworteten {} von {} Ingress-Adressen von Tailscale; wer gerade eine der anderen bekommt, kommt nicht durch.", funnel::hm(*at), reached, of),
            ),
            Reach::Down { since, why, healed } => (
                BAD,
                trf!(
                    "Download und Updates: von außen nicht erreichbar seit {}. Spieler bekommen {} nicht: keine Downloads, keine Updates, keine Preise. Zuletzt: {}. {} Verlauf in {} im Datenordner.",
                    funnel::hm(*since),
                    url,
                    why,
                    match healed {
                        Some(at) => trf!("Tailscale Funnel um {} neu eingerichtet.", funnel::hm(*at)),
                        None => tr!("Grindwatch richtet Tailscale Funnel von selbst neu ein, wenn es so bleibt.").to_string(),
                    },
                    funnel::WATCH_LOG
                ),
            ),
            Reach::Unknown { at, why } => (MUTED, trf!("Download und Updates: um {} von außen nicht prüfbar ({}). Das sagt nichts über Funnel.", funnel::hm(*at), why)),
            Reach::Unchecked => (MUTED, trf!("Download und Updates: unter {} noch nicht von außen geprüft (das erste Mal 2 Minuten nach dem Start).", url)),
        },
        FunnelState::Off | FunnelState::Starting => (MUTED, tr!("Download und Updates: Tailscale Funnel wird gerade eingerichtet.").into()),
        other => (BAD, trf!("Download und Updates: von außen nicht erreichbar. {}.", funnel::describe(other))),
    }
}

/// The light for the market server inside this tracker; colour and what it means. `now`: Unix
/// seconds.
fn server_light(l: &market::ServerLights, now: i64) -> (Color32, String) {
    match &l.server {
        ServerStatus::Running { stored, .. } => {
            let recent = l.heard.iter().filter(|&&t| now - t <= HEARD_RECENT).count();
            let last = l.last_heard.map_or_else(|| tr!("noch keiner").to_string(), |t| trf!("der letzte {}", ago(t)));
            (
                GOOD,
                trf!(
                    "Marktserver: läuft auf diesem PC, {} Preise gespeichert. Tracker anderer Spieler, die sich in den letzten 15 Minuten gemeldet haben: {} ({}).",
                    fmt_int(*stored),
                    recent,
                    last
                ),
            )
        }
        ServerStatus::Failed(e) => (BAD, trf!("Marktserver: startet nicht ({}). Spieler bekommen keine Downloads, keine Updates und keine Preise.", e)),
        ServerStatus::Off => (MUTED, tr!("Marktserver: startet gerade.").into()),
    }
}

/// What a light shows inside.
#[derive(Clone, Copy)]
enum LightGlyph {
    Download,
    Server,
}

impl App {
    /// The two lights in the header, only on the PC with the market server: downloads and
    /// updates from outside, and the market server itself. A click opens the market page with
    /// the whole story.
    pub(super) fn server_lights(&mut self, ui: &mut egui::Ui) {
        let Some(l) = market::server_lights() else { return };
        let now = chrono::Utc::now().timestamp();
        // Right to left: the server, then downloads to its left.
        let lights = [(LightGlyph::Server, server_light(&l, now)), (LightGlyph::Download, download_light(&l))];
        for (glyph, (color, tip)) in lights {
            if Self::light(ui, glyph, color).on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.show_market = true;
                self.show_prices = false;
                self.notify = None;
                self.show_clips = false;
                self.show_woe = false;
                self.show_mvp = false;
            }
        }
        // The watch looks every two minutes; the colour follows without other reasons to paint.
        ui.ctx().request_repaint_after(Duration::from_secs(10));
    }

    /// One light: a lamp in its colour with a soft glow, the glyph cut out of it.
    fn light(ui: &mut egui::Ui, glyph: LightGlyph, color: Color32) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(r, CornerRadius::same(7), SURFACE);
        }
        let c = r.center();
        p.circle_filled(c, 10.5, color.gamma_multiply(0.22));
        p.circle_filled(c, 8.0, color);
        let s = Stroke::new(1.7, BG);
        match glyph {
            LightGlyph::Download => {
                // An arrow pointing down.
                p.line_segment([c + Vec2::new(0.0, -4.6), c + Vec2::new(0.0, 3.4)], s);
                p.line_segment([c + Vec2::new(-3.4, 0.2), c + Vec2::new(0.0, 3.6)], s);
                p.line_segment([c + Vec2::new(3.4, 0.2), c + Vec2::new(0.0, 3.6)], s);
            }
            LightGlyph::Server => {
                // Two units of a server rack, each with its lamp.
                for y in [-2.3, 2.3] {
                    p.rect_filled(Rect::from_center_size(c + Vec2::new(0.0, y), Vec2::new(8.6, 3.2)), CornerRadius::same(1), BG);
                    p.circle_filled(c + Vec2::new(2.4, y), 0.9, color);
                }
            }
        }
        resp
    }

    /// The market button in the header: a market stall (our own drawing) with a red and white
    /// striped awning, wooden posts and counter, and a Red and a Blue Potion on the counter, the
    /// goods of the game's stores. Brighter while hovered or open.
    pub(super) fn market_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        let lit = resp.hovered() || active;
        if lit {
            p.rect_filled(r, CornerRadius::same(7), if active { LINE } else { SURFACE });
        }
        let lift = |col: Color32| if lit { col.gamma_multiply(1.12) } else { col };
        let (red, cream) = (lift(Color32::from_rgb(222, 68, 84)), lift(Color32::from_rgb(244, 234, 214)));
        let (wood, board) = (lift(Color32::from_rgb(146, 96, 56)), lift(Color32::from_rgb(196, 138, 82)));
        let c = r.center() + Vec2::new(0.0, 0.5);
        let v = |x: f32, y: f32| c + Vec2::new(x, y);
        let block = |x0: f32, y0: f32, x1: f32, y1: f32, col: Color32| p.rect_filled(Rect::from_min_max(v(x0, y0), v(x1, y1)), CornerRadius::ZERO, col);
        // The posts behind everything.
        for x in [-8.0, 8.0] {
            p.line_segment([v(x, -4.0), v(x, 7.5)], Stroke::new(1.6, wood));
        }
        // The awning: four stripes, red and cream, each with a round edge below.
        for i in 0..4 {
            let x = -9.5 + i as f32 * 4.75;
            let fill = if i % 2 == 0 { red } else { cream };
            block(x, -10.0, x + 4.75, -5.5, fill);
            p.circle_filled(v(x + 2.375, -5.5), 2.375, fill);
        }
        // Two potions standing on the counter: a round bottle, its neck, a cork and a shine.
        for (x, liquid) in [(-3.6, lift(Color32::from_rgb(226, 52, 64))), (3.4, lift(Color32::from_rgb(76, 136, 238)))] {
            p.circle_filled(v(x, 0.3), 2.7, liquid);
            block(x - 0.8, -3.6, x + 0.8, -1.8, liquid);
            block(x - 1.0, -4.6, x + 1.0, -3.4, board);
            p.circle_filled(v(x - 0.9, -0.5), 0.75, Color32::from_white_alpha(210));
        }
        // The counter: a light board on top of the wooden front.
        block(-10.0, 3.0, 10.0, 8.5, wood);
        block(-10.0, 3.0, 10.0, 4.4, board);
        resp
    }

    /// Keeps the market prices of the found items in the price book (for the "Markt" column and,
    /// when chosen, Zeny/h), asking the market thread for them now and then.
    pub(super) fn market_sync(&mut self) {
        let ver = market::state_ver();
        if ver != self.market.synced_ver {
            self.market.synced_ver = ver;
            if let Some(st) = market::state() {
                let map: std::collections::BTreeMap<String, u32> =
                    st.batch.values().filter_map(|p| Some((p.item.clone(), p.value()?.min(u32::MAX as u64) as u32))).collect();
                let mut s = self.shared.lock().unwrap();
                if s.prices.market != map {
                    s.prices.market = map;
                }
            }
        }
        let (want, items) = {
            let s = self.shared.lock().unwrap();
            (self.show_prices || s.prices.use_market, s.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>())
        };
        if want && !items.is_empty() && self.market.asked.is_none_or(|(t, n)| t.elapsed() >= ASK_EVERY || n != items.len()) {
            self.market.asked = Some((Instant::now(), items.len()));
            market::want_prices(items);
        }
    }

    fn market_state(&mut self) -> MarketState {
        let ver = market::state_ver();
        if self.market.state.is_none() || ver != self.market.state_ver {
            self.market.state = market::state();
            self.market.state_ver = ver;
        }
        self.market.state.clone().unwrap_or_default()
    }

    pub(super) fn market_view(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        if ui.add(egui::Button::new(RichText::new(tr!("‹  Zurück")).font(reg(13.0)).color(MUTED)).frame(false)).clicked() {
            self.show_market = false;
            self.market.focused = false;
        }
        let st = self.market_state();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!("Markt")).font(semi(18.0)).color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (word, color, hover) = status(&st);
                Self::status_chip(ui, word, color).on_hover_text(hover);
            });
        });
        ui.add(egui::Label::new(RichText::new(tr!("Preise aus Verkaufsständen und Kauf-Shops, gesammelt von allen Grindwatch-Nutzern.")).font(reg(12.0)).color(MUTED)).wrap());
        short_names_box(ui);
        ui.add_space(8.0);
        self.market.alarm_box(ui, &st);
        ui.add_space(10.0);
        self.market_search(ui, &st);
        if let Some(pick) = self.market.selected.clone() {
            ui.add_space(10.0);
            self.market.market_detail(ui, &st, &pick);
        }
        if st.cfg.server_on {
            Self::server_notice(ui, &st);
            Self::player_trackers(ui, &st);
            Self::partner_feed(ui, &st);
        }
        ui.add_space(18.0);
        Self::share_footer(ui);
        ui.add_space(8.0);
    }

    /// On the Zeny page, beside "Maps": the own characters' maps ("Privat", from this PC) or what
    /// all players share ("Alle Spieler", from the market server); the two never mix. True while
    /// all players' are shown.
    pub(super) fn maps_scope(&mut self, ui: &mut egui::Ui) -> bool {
        {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (shared, label, tip) in [
                    (false, tr!("Privat"), tr!("Nur deine Chars, aus den Daten auf diesem PC")),
                    (true, tr!("Alle Spieler"), tr!("Alle Grindwatch-Nutzer, die Map-Werte teilen, jeweils der Median über die Chars")),
                ] {
                    let on = self.market.maps_shared == shared;
                    let galley = ui.painter().layout_no_wrap(label.to_string(), if on { semi(12.0) } else { reg(12.0) }, Color32::PLACEHOLDER);
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 24.0), Sense::click());
                    let p = ui.painter();
                    p.rect_filled(r, CornerRadius::same(12), if on { LINE } else if resp.hovered() { SURFACE } else { Color32::TRANSPARENT });
                    p.rect_stroke(r, CornerRadius::same(12), Stroke::new(1.0, LINE), StrokeKind::Inside);
                    p.galley(r.center() - galley.size() / 2.0, galley, if on { TEXT } else { MUTED });
                    if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.market.maps_shared = shared;
                    }
                }
            });
        }
        self.market.maps_shared
    }

    /// On the Zeny page: the maps of all players, and whether this PC shares its own.
    pub(super) fn all_players_maps(&mut self, ui: &mut egui::Ui) {
        let st = self.market_state();
        self.shared_maps_view(ui, &st);
        ui.add_space(12.0);
        Self::maps_footer(ui, &st);
    }

    /// The ranking of the maps: what one character makes per hour on each, from the values all
    /// players share, with a filter and columns to sort by; a map picked shows what drops there.
    fn shared_maps_view(&mut self, ui: &mut egui::Ui, st: &MarketState) {
        let mut f = self.market.map_filter;
        ui.horizontal_wrapped(|ui| {
            let days = |d: u32| trf!("{} Tage", d);
            egui::ComboBox::from_id_salt("map_days")
                .selected_text(RichText::new(days(if PERIODS.contains(&f.days) { f.days } else { 30 })).font(reg(12.5)))
                .width(90.0)
                .show_ui(ui, |ui| {
                    for d in PERIODS {
                        ui.selectable_value(&mut f.days, d, days(d));
                    }
                });
            let levels = levels();
            egui::ComboBox::from_id_salt("map_level")
                .selected_text(RichText::new(levels[f.level].0).font(reg(12.5)))
                .width(110.0)
                .show_ui(ui, |ui| {
                    for (i, l) in levels.iter().enumerate() {
                        ui.selectable_value(&mut f.level, i, l.0);
                    }
                });
            ui.checkbox(&mut f.solo, RichText::new(tr!("Nur ohne Party")).font(reg(12.5)))
                .on_hover_text(tr!("Nur Chars, die ihre EXP mit niemandem geteilt haben. In einer Party teilen sich die Chars EXP und Kills."));
        });
        // The server counts the loot as the "Zeny" page does: with its settings and own prices.
        let prices = {
            let s = self.shared.lock().unwrap();
            PriceBook { custom: s.prices.custom.clone(), overcharge: s.prices.overcharge, use_market: s.prices.use_market, market: Default::default() }
        };
        let filter = format!("{}&{}", f.query(), prices.query());
        let changed = f != self.market.map_filter;
        self.market.map_filter = f;
        let failed = st.ranking.key == filter && !st.ranking.busy && matches!(st.ranking.result, Some(Err(_)));
        let due = if failed { RETRY_EVERY } else { REFRESH_EVERY };
        let stale = self.market.ranking_asked.as_ref().is_none_or(|(t, q)| *q != filter || t.elapsed() >= due);
        if changed || stale {
            self.market.ranking_asked = Some((Instant::now(), filter.clone()));
            market::ranking(&filter);
        }
        ui.ctx().request_repaint_after(due);
        ui.add_space(8.0);
        let muted = |ui: &mut egui::Ui, text: &str| {
            ui.add(egui::Label::new(RichText::new(text).font(reg(12.5)).color(MUTED)).wrap());
        };
        let result = (st.ranking.key == filter).then_some(st.ranking.result.as_ref()).flatten();
        match result {
            None => muted(ui, tr!("Lade Maps…")),
            Some(Err(e)) => muted(ui, &trf!("{}. Grindwatch versucht es weiter.", e)),
            Some(Ok(maps)) if maps.is_empty() => muted(
                ui,
                if f == MapFilter::default() {
                    tr!("Noch keine Map-Werte. Sobald Grindwatch-Nutzer mit „Map-Werte teilen“ im Autohunt farmen, stehen die Maps hier.")
                } else {
                    tr!("Keine Map mit Werten für diese Auswahl.")
                },
            ),
            Some(Ok(maps)) => {
                let maps = maps.clone();
                self.maps_table(ui, &maps, false, &prices);
            }
        }
        if let Some(map) = self.market.map_selected.clone() {
            ui.add_space(10.0);
            self.map_card(ui, st, &map, &filter, &prices);
        }
    }

    /// The maps as a list: name and Zeny/h, below them weight, EXP and kills per hour and how
    /// much data stands behind them; the value sorted by stands out. Chips above pick the order.
    fn maps_table(&mut self, ui: &mut egui::Ui, maps: &[MapRank], own: bool, prices: &PriceBook) {
        let zeny_tip = trf!("Wert der Beute pro Stunde und Char, gezählt {}", pricing_text(prices));
        let sorts: [(&str, MapSort, &str); 5] = [
            ("Zeny/h", MapSort::Zeny, &zeny_tip),
            (tr!("Gewicht/h"), MapSort::Weight, tr!("Wie schnell das Inventar pro Stunde voll wird (hängt auch davon ab, was der Autohunt aufhebt)")),
            ("EXP/h", MapSort::Exp, tr!("Base-EXP pro Stunde und Char, gezählt aus der Kampfmeldung")),
            ("Kills/h", MapSort::Kills, tr!("Kills pro Stunde und Char")),
            (tr!("Daten"), MapSort::Hours, tr!("Wo am längsten gemessen wurde")),
        ];
        // Every chip says how its value comes about.
        let sorts = sorts.map(|(label, sort, tip)| (label, sort, format!("{tip}.\n{}", rate_rule(own))));
        let sorts: Vec<(&str, MapSort, &str)> = sorts.iter().map(|(l, s, t)| (*l, *s, t.as_str())).collect();
        Self::sort_chips(ui, &sorts, &mut self.market.map_sort);
        ui.add_space(4.0);
        let by = self.market.map_sort;
        for m in sorted_maps(maps, by) {
            let selected = if own { &self.market.own_selected } else { &self.market.map_selected };
            let picked = selected.as_deref() == Some(m.map.as_str());
            let (r, row) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
            let p = ui.painter();
            if picked || row.hovered() {
                p.rect_filled(r, CornerRadius::same(8), if picked { LINE } else { SURFACE });
            }
            let zeny = m.zeny_market_per_h.or(m.zeny_npc_per_h);
            let price = zeny.map_or("–".into(), |z| format!("{} /h", zeny_short(z)));
            let price_w = p.layout_no_wrap(price.clone(), semi(14.0), BASE).size().x;
            let room = ((r.width() - price_w - 36.0) / 7.6).max(8.0) as usize;
            let top = r.top() + 13.0;
            p.text(Pos2::new(r.left() + 10.0, top), Align2::LEFT_CENTER, cut(&map_name(&m.map), room), if by == MapSort::Zeny { semi(13.5) } else { reg(13.5) }, TEXT);
            p.text(Pos2::new(r.right() - 12.0, top), Align2::RIGHT_CENTER, price, semi(14.0), if zeny.is_some() { BASE } else { MUTED });
            // The other values, the one sorted by in full colour.
            let mut job = egui::text::LayoutJob::default();
            let parts = [
                (MapSort::Weight, trf!("Gewicht {}", per_h(m.weight_per_h, true))),
                (MapSort::Exp, format!("EXP {}", m.exp_per_h.map_or("–".into(), fmt_compact))),
                (MapSort::Kills, format!("Kills {}", per_h(m.kills_per_h, false))),
                (MapSort::Hours, if m.chars == 1 { trf!("{} Char, {}", m.chars, duration_short(m.hours * 3600.0)) } else { trf!("{} Chars, {}", m.chars, duration_short(m.hours * 3600.0)) }),
            ];
            for (i, (sort, text)) in parts.iter().enumerate() {
                if i > 0 {
                    job.append(" · ", 0.0, egui::TextFormat { font_id: reg(11.0), color: MUTED, ..Default::default() });
                }
                let (font, color) = if *sort == by { (semi(11.0), TEXT) } else { (reg(11.0), MUTED) };
                job.append(text, 0.0, egui::TextFormat { font_id: font, color, ..Default::default() });
            }
            job.wrap.max_width = r.width() - 20.0;
            job.wrap.max_rows = 1;
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(Pos2::new(r.left() + 10.0, top + 17.0 - galley.size().y / 2.0), galley, MUTED);
            let mut tip = if own {
                farmed(m.chars, m.hours)
            } else {
                trf!("{} Spieler, zusammen {} gemessen, zuletzt {}", m.players, duration_short(m.hours * 3600.0), ago(m.last))
            };
            if let Some(l) = m.level {
                tip.push_str(". ");
                tip.push_str(&trf!("Typisches Level: {}", l));
            }
            if let Some(z) = zeny {
                tip.push_str(".\n");
                tip.push_str(&trf!("Zeny/h {} gezählt {}", zeny_short(z), pricing_text(prices)));
                if let Some(npc) = m.zeny_npc_per_h.map(|n| prices.npc_rate(n)).filter(|n| npc_differs(z, *n)) {
                    tip.push_str("; ");
                    tip.push_str(&if prices.overcharge { trf!("nur zum NPC-Preis mit Overcharge {}", zeny_short(npc)) } else { trf!("nur zum NPC-Preis {}", zeny_short(npc)) });
                }
            }
            // All players' maps: every character behind the numbers, with level and class.
            tip.push_str(&format!(".\n{}", rate_rule(own)));
            let row = if m.points.is_empty() {
                tip.push('\n');
                tip.push_str(tr!("Klick zeigt, was dort droppt."));
                row.on_hover_text(tip)
            } else {
                row.on_hover_ui(|ui| {
                    ui.label(tip);
                    ui.add_space(6.0);
                    Self::char_points(ui, &m.points, TIP_POINTS, "map_points_tip");
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr!("Klick zeigt alle Chars, die Klassen im Vergleich und was dort droppt.")).font(reg(11.5)).color(MUTED));
                })
            };
            if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                let pick = if picked { None } else { Some(m.map.clone()) };
                if own {
                    self.market.own_selected = pick;
                } else {
                    self.market.map_selected = pick;
                    self.market.map_detail_asked = None;
                }
            }
        }
    }

    /// The characters behind a map of all players (`MapRank::points`): level, class, Zeny and EXP
    /// per hour and how long they were measured there, the most Zeny per hour first; at most
    /// `limit` of them, with a line for the rest. A rate under 10 minutes measured is "–".
    fn char_points(ui: &mut egui::Ui, points: &[CharPoint], limit: usize, id: &str) {
        ui.label(RichText::new(tr!("Je Char, die meisten Zeny/h zuerst. „–“: noch keine 10 Minuten gemessen. Klasse unbekannt: Charakterfenster nie offen gesehen oder Tracker vor 1.3.125.")).font(reg(11.0)).color(MUTED));
        ui.add_space(2.0);
        egui::Grid::new(id).num_columns(5).striped(true).spacing(Vec2::new(12.0, 3.0)).show(ui, |ui| {
            for h in [tr!("Level"), tr!("Klasse"), "Zeny/h", "EXP/h", tr!("Gemessen")] {
                ui.label(RichText::new(h).font(reg(11.0)).color(MUTED));
            }
            ui.end_row();
            for p in points.iter().take(limit) {
                ui.label(RichText::new(p.level.map_or("–".into(), |l| l.to_string())).font(reg(12.0)).color(TEXT));
                match &p.class {
                    Some(c) => ui.label(RichText::new(c).font(reg(12.0)).color(TEXT)),
                    None => ui.label(RichText::new(tr!("unbekannt")).font(reg(12.0)).color(MUTED)),
                };
                ui.label(RichText::new(p.zeny_per_h.map_or("–".into(), zeny_short)).font(semi(12.0)).color(BASE));
                let exp = p.exp_per_h.map_or("–".into(), fmt_compact);
                ui.label(RichText::new(if p.party { trf!("{} (Party)", exp) } else { exp }).font(reg(12.0)).color(JOB));
                ui.label(RichText::new(duration_short(p.hours * 3600.0)).font(reg(12.0)).color(MUTED));
                ui.end_row();
            }
        });
        if points.len() > limit {
            ui.label(RichText::new(trf!("und {} weitere", points.len() - limit)).font(reg(11.5)).color(MUTED));
        }
    }

    /// The classes on a map of all players (`mapshare::by_class`): how many characters of each
    /// and the median of their Zeny and EXP per hour, the most Zeny first.
    fn class_rows(ui: &mut egui::Ui, rows: &[ClassRow]) {
        ui.label(RichText::new(tr!("Je Klasse der Mittelwert (Median) ihrer Chars; „–“: kein Char der Klasse 10 Minuten gemessen.")).font(reg(11.0)).color(MUTED));
        ui.add_space(2.0);
        egui::Grid::new("map_classes").num_columns(4).striped(true).spacing(Vec2::new(12.0, 3.0)).show(ui, |ui| {
            for h in [tr!("Klasse"), tr!("Chars"), "Zeny/h", "EXP/h"] {
                ui.label(RichText::new(h).font(reg(11.0)).color(MUTED));
            }
            ui.end_row();
            for c in rows {
                match &c.class {
                    Some(name) => ui.label(RichText::new(name).font(semi(12.0)).color(TEXT)),
                    None => ui.label(RichText::new(tr!("unbekannt")).font(reg(12.0)).color(MUTED)),
                };
                ui.label(RichText::new(c.chars.to_string()).font(reg(12.0)).color(TEXT));
                ui.label(RichText::new(c.zeny_per_h.map_or("–".into(), zeny_short)).font(semi(12.0)).color(BASE));
                ui.label(RichText::new(c.exp_per_h.map_or("–".into(), fmt_compact)).font(reg(12.0)).color(JOB));
                ui.end_row();
            }
        });
    }

    /// One map: its numbers and what drops there per hour, the most worth first.
    fn map_card(&mut self, ui: &mut egui::Ui, st: &MarketState, map: &str, filter: &str, prices: &PriceBook) {
        let key = format!("{}|{}", map, filter);
        let mine = st.map_detail.key == key;
        let failed = mine && !st.map_detail.busy && matches!(st.map_detail.result, Some(Err(_)));
        let due = if failed { RETRY_EVERY } else { REFRESH_EVERY };
        if self.market.map_detail_asked.as_ref().is_none_or(|(t, k)| *k != key || t.elapsed() >= due) {
            self.market.map_detail_asked = Some((Instant::now(), key.clone()));
            market::map_detail(map, filter);
        }
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(map_name(map)).font(semi(16.0)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text(tr!("Schließen")).clicked() {
                        self.market.map_selected = None;
                    }
                });
            });
            match mine.then_some(st.map_detail.result.as_ref()).flatten() {
                None => {
                    ui.label(RichText::new(tr!("Lade…")).font(reg(12.0)).color(MUTED));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).font(reg(12.0)).color(MUTED));
                }
                Some(Ok(d)) => Self::map_numbers(ui, d, false, prices),
            }
        });
    }

    /// The numbers of a map and what drops there, the Zeny counted as `prices` say (the server
    /// did so already, see `PriceBook::query`).
    fn map_numbers(ui: &mut egui::Ui, d: &MapDetail, own: bool, prices: &PriceBook) {
        let r = &d.rank;
        let zeny = r.zeny_market_per_h.or(r.zeny_npc_per_h);
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            let stat = |ui: &mut egui::Ui, label: &str, value: String, color: Color32| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(label).font(reg(11.0)).color(MUTED));
                    ui.label(RichText::new(value).font(semi(15.0)).color(color));
                });
            };
            stat(ui, "Zeny/h", zeny.map_or("–".into(), zeny_short), BASE);
            // At NPC prices only where the prices make a difference.
            if let (Some(z), Some(npc)) = (zeny, r.zeny_npc_per_h.map(|n| prices.npc_rate(n))) {
                if npc_differs(z, npc) {
                    stat(ui, if prices.overcharge { tr!("NPC-Wert/h (Overcharge)") } else { tr!("NPC-Wert/h") }, zeny_short(npc), TEXT);
                }
            }
            stat(ui, tr!("Gewicht/h"), per_h(r.weight_per_h, true), TEXT);
            stat(ui, "EXP/h", r.exp_per_h.map_or("–".into(), fmt_compact), JOB);
            stat(ui, "Kills/h", per_h(r.kills_per_h, false), TEXT);
        });
        let mut basis = if own {
            farmed(r.chars, r.hours)
        } else {
            let time = duration_short(r.hours * 3600.0);
            match (r.chars == 1, r.players == 1) {
                (true, true) => trf!("{} Char von {} Spieler, {} gemessen", r.chars, r.players, time),
                (true, false) => trf!("{} Char von {} Spielern, {} gemessen", r.chars, r.players, time),
                (false, true) => trf!("{} Chars von {} Spieler, {} gemessen", r.chars, r.players, time),
                (false, false) => trf!("{} Chars von {} Spielern, {} gemessen", r.chars, r.players, time),
            }
        };
        if let Some(l) = r.level {
            basis.push_str(", ");
            basis.push_str(&trf!("typisch Level {}", l));
        }
        ui.add_space(4.0);
        ui.label(RichText::new(basis).font(reg(11.5)).color(MUTED));
        ui.add(egui::Label::new(RichText::new(trf!("Zeny gezählt {}.", pricing_text(prices))).font(reg(11.5)).color(MUTED)).wrap());
        if !own && !r.points.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new(tr!("Nach Klasse")).font(semi(13.5)).color(TEXT));
            ui.add_space(4.0);
            Self::class_rows(ui, &grindwatch::mapshare::by_class(&r.points));
            ui.add_space(12.0);
            ui.label(RichText::new(tr!("Chars")).font(semi(13.5)).color(TEXT));
            ui.add_space(4.0);
            Self::char_points(ui, &r.points, usize::MAX, "map_points");
        }
        if d.items.is_empty() {
            return;
        }
        ui.add_space(12.0);
        ui.label(RichText::new(tr!("Beute pro Stunde")).font(semi(13.5)).color(TEXT));
        ui.add_space(4.0);
        let item_w = (ui.available_width() - 3.0 * 76.0 - 3.0 * 8.0).max(90.0);
        egui::Grid::new("map_items").num_columns(4).striped(true).spacing(Vec2::new(8.0, 4.0)).show(ui, |ui| {
            for h in [tr!("Item"), tr!("Stück/h"), tr!("Preis"), tr!("Wert/h")] {
                ui.label(RichText::new(h).font(reg(11.0)).color(MUTED));
            }
            ui.end_row();
            for i in &d.items {
                ui.allocate_ui_with_layout(Vec2::new(item_w, 16.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(item_w);
                    ui.add(egui::Label::new(RichText::new(&i.item).font(reg(12.0)).color(TEXT)).truncate());
                });
                let n = if i.per_h >= 10.0 { fmt_int(i.per_h.round() as u64) } else { grindwatch::i18n::decimal(&format!("{:.1}", i.per_h)) };
                ui.label(RichText::new(n).font(reg(12.0)).color(TEXT));
                let (price, color, tip) = item_price(prices, i);
                ui.label(RichText::new(zeny_short(price as f64)).font(reg(12.0)).color(color)).on_hover_text(tip);
                ui.label(RichText::new(zeny_short(i.zeny_per_h)).font(semi(12.0)).color(BASE));
                ui.end_row();
            }
        });
    }

    /// The switch for sharing the own map values, and what happened to them.
    fn maps_footer(ui: &mut egui::Ui, st: &MarketState) {
        let mut on = st.cfg.share_maps;
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut on, RichText::new(tr!("Map-Werte meiner Chars teilen")).font(reg(12.0)).color(TEXT)).on_hover_text(maps_note()).changed() {
                let mut cfg = st.cfg.clone();
                cfg.share_maps = on;
                market::set_config(cfg);
            }
        });
        let line = if !st.cfg.share_maps {
            tr!("Aus: deine Chars fließen nicht in die Liste ein, ansehen kannst du sie trotzdem.").to_string()
        } else {
            match &st.maps_upload {
                Some((_, Err(e))) => trf!("{}. {} warten auf dem PC.", e, fmt_int(st.maps_pending as u64)),
                Some((at, Ok(_))) => trf!("Zuletzt gesendet {}, seit dem Start {} Stücke, {} warten.", ago(*at), fmt_int(st.maps_sent), fmt_int(st.maps_pending as u64)),
                None => trf!("Geht alle Viertelstunde raus. {} warten.", fmt_int(st.maps_pending as u64)),
            }
        };
        ui.label(RichText::new(line).font(reg(11.0)).color(MUTED)).on_hover_text(maps_note());
    }

    /// The switch for the diagnostic reports, in the footer beside "Auto-Update": on unless the
    /// player turns it off (`MarketConfig::diagnostics`); beside it, while the market server asks
    /// this tracker for them (`debugreq`), that a search for a fault runs.
    pub(super) fn diagnostics_toggle(&mut self, ui: &mut egui::Ui) {
        let mut on = market::diagnostics();
        let toggle = egui::Checkbox::new(&mut on, RichText::new(tr!("Diagnose")).font(reg(11.5)).color(MUTED));
        if ui.add(toggle).on_hover_text(diagnostics_note()).changed() {
            if let Some(mut cfg) = market::state().map(|s| s.cfg) {
                cfg.diagnostics = on;
                market::set_config(cfg);
            }
        }
        if market::debug_sending() {
            ui.label(RichText::new(tr!("Fehlersuche läuft")).font(reg(11.5)).color(WARN))
                .on_hover_text(tr!("Der Betreiber des Marktservers sucht gerade mit dir einen Fehler: Bis zum Ende der Suche gehen die Diagnose-Daten an den Marktserver."));
        }
    }

    /// A small rounded status: a coloured dot and a word.
    fn status_chip(ui: &mut egui::Ui, word: &str, color: Color32) -> egui::Response {
        let galley = ui.painter().layout_no_wrap(word.to_string(), reg(11.5), TEXT);
        let size = Vec2::new(galley.size().x + 28.0, 22.0);
        let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, CornerRadius::same(11), SURFACE);
        p.circle_filled(Pos2::new(r.left() + 12.0, r.center().y), 3.5, color);
        p.galley(Pos2::new(r.left() + 20.0, r.center().y - galley.size().y / 2.0), galley, TEXT);
        resp
    }

    /// A search field: a rounded box with its sign (a magnifier, or the spark of the options),
    /// cleared with the cross. Returns whether the text changed.
    fn search_box(ui: &mut egui::Ui, id: &str, text: &mut String, hint: &str, width: f32, spark: bool) -> (egui::Response, bool) {
        let id = egui::Id::new(id);
        let focused = ui.memory(|m| m.has_focus(id));
        let frame = egui::Frame::NONE
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, if focused { if spark { AFFIX.gamma_multiply(0.8) } else { BASE.gamma_multiply(0.75) } } else { LINE }))
            .corner_radius(10)
            .inner_margin(egui::Margin { left: 32, right: 6, top: 7, bottom: 7 });
        let mut edit = None;
        let mut cleared = false;
        let shown = ui.allocate_ui(Vec2::new(width, 36.0), |ui| {
            frame.show(ui, |ui| {
                ui.set_width(width - 38.0);
                ui.horizontal(|ui| {
                    let clear = !text.is_empty();
                    let w = ui.available_width() - if clear { 22.0 } else { 0.0 };
                    let r = ui.add(egui::TextEdit::singleline(text).id(id).frame(egui::Frame::NONE).hint_text(RichText::new(hint).color(MUTED)).desired_width(w).font(reg(14.0)));
                    if clear && ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text(tr!("Leeren")).clicked() {
                        text.clear();
                        cleared = true;
                        r.request_focus();
                    }
                    edit = Some(r);
                });
            })
        });
        let rect = shown.inner.response.rect;
        let p = ui.painter();
        let c = Pos2::new(rect.left() + 16.0, rect.center().y);
        let col = if focused { TEXT } else { MUTED };
        if spark {
            // A small four-pointed spark: the options of a piece.
            let (a, b) = (6.0, 2.0);
            let pts = vec![
                c + Vec2::new(0.0, -a),
                c + Vec2::new(b, -b),
                c + Vec2::new(a, 0.0),
                c + Vec2::new(b, b),
                c + Vec2::new(0.0, a),
                c + Vec2::new(-b, b),
                c + Vec2::new(-a, 0.0),
                c + Vec2::new(-b, -b),
            ];
            p.add(egui::Shape::convex_polygon(pts, if focused { AFFIX } else { MUTED }, Stroke::NONE));
        } else {
            let c = c - Vec2::new(1.0, 1.0);
            let s = Stroke::new(1.6, col);
            p.circle_stroke(c, 5.5, s);
            p.line_segment([c + Vec2::new(4.0, 4.0), c + Vec2::new(8.0, 8.0)], s);
        }
        let edit = edit.expect("search field shown");
        let changed = edit.changed() || cleared;
        (edit, changed)
    }

}

impl MarketUi {
    /// The picture of an item as a texture, once read from the game (in the background: the page
    /// repaints a moment later).
    fn item_icon(&mut self, ctx: &egui::Context, item: &str) -> Option<egui::TextureId> {
        if let Some(t) = self.icons.get(item) {
            return t.as_ref().map(|t| t.id());
        }
        // A forged or brewed piece's full name ("+8 Selling`Man's Gladius"): its item's picture.
        let shown = if grindwatch::itemicons::known(item) { item.to_string() } else { grindwatch::market::crafted_item(item, &|n| grindwatch::itemicons::known(n).then(|| n.to_string())) };
        match grindwatch::itemicons::get(&shown) {
            Some(icon) => {
                let img = egui::ColorImage::from_rgba_unmultiplied([icon.w as usize, icon.h as usize], &icon.rgba);
                let tex = ctx.load_texture(format!("item:{}", item), img, egui::TextureOptions::NEAREST);
                let id = tex.id();
                self.icons.insert(item.to_string(), Some(tex));
                Some(id)
            }
            None => {
                if !grindwatch::itemicons::known(&shown) {
                    self.icons.insert(item.to_string(), None);
                } else if grindwatch::itemicons::pending() {
                    ctx.request_repaint_after(Duration::from_millis(150));
                }
                None
            }
        }
    }
}

impl App {

    /// An item picture 24 px high with its left edge at `left`, centred on `y`.
    fn paint_icon(p: &egui::Painter, tex: Option<egui::TextureId>, left: f32, y: f32) {
        if let Some(id) = tex {
            let r = Rect::from_min_size(Pos2::new(left, y - 12.0), Vec2::splat(24.0));
            p.image(id, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
    }

    fn market_search(&mut self, ui: &mut egui::Ui, st: &MarketState) {
        // The item search by name (a part of it is enough). The affix search is switched on
        // beside it and then works together with the name: an Arc Wand with MATK.
        let full = ui.available_width();
        let toggle_w = 124.0;
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (edit, c) = Self::search_box(ui, SEARCH_ID, &mut self.market.query, tr!("Item, z. B. Arc Wand oder nur arc"), full - toggle_w - 8.0, false);
            changed |= c;
            if !self.market.focused {
                self.market.focused = true;
                edit.request_focus();
            }
            let on = self.market.affix_on;
            let label = RichText::new(tr!("Affix-Suche")).font(semi(12.5)).color(if on { BG } else { MUTED });
            let button = egui::Button::new(label).fill(if on { AFFIX } else { SURFACE }).stroke(Stroke::new(1.0, if on { AFFIX } else { LINE })).corner_radius(10);
            let tip = if on { tr!("Affix-Suche aus: nur nach dem Itemnamen suchen") } else { tr!("Affix-Suche an: zusätzlich nach Affixen der Stücke suchen, zusammen mit dem Itemnamen") };
            if ui.add_sized(Vec2::new(toggle_w, 36.0), button).on_hover_text(tip).clicked() {
                self.market.affix_on = !on;
                changed = true;
                if self.market.affix_on {
                    ui.memory_mut(|m| m.request_focus(egui::Id::new(AFFIX_ID)));
                }
            }
        });
        if self.market.affix_on {
            ui.add_space(6.0);
            let (_, c) = Self::search_box(ui, AFFIX_ID, &mut self.market.affix, tr!("Affixe, z. B. ATK 30 CRIT 5 oder MATK"), full, true);
            changed |= c;
            // How the text was understood: which number goes with which option.
            if let Some(text) = grindwatch::affixquery::describe(&grindwatch::affixquery::parse(&self.market.affix)) {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(trf!("Gesucht: {}", text)).font(reg(11.5)).color(MUTED)).wrap()).on_hover_text(affix_query_tip());
            }
        }
        // Who: everyone, only who sells or only who buys; in the colours of their prices.
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new(tr!("Zeigen")).font(reg(11.5)).color(MUTED));
            for (label, kind, tip) in kind_filters() {
                let color = match kind {
                    None => TEXT,
                    Some(StoreKind::Vending) => BASE,
                    Some(StoreKind::Buying) => JOB,
                };
                let on = self.market.kind_filter == kind;
                if Self::chip(ui, label, color, on).on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.market.kind_filter = kind;
                }
            }
        });
        // How the item list holds gear: every set of cards and options apart, or one entry per
        // item. The affix search lists single pieces, either way.
        if !self.market.affix_on {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(tr!("Ansicht")).font(reg(11.5)).color(MUTED));
                for (label, grouped, tip) in list_views() {
                    let on = self.market.grouped == grouped;
                    if Self::chip(ui, label, TEXT, on).on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.market.grouped = grouped;
                    }
                }
            });
        }
        if changed {
            self.market.typed_at = Some(Instant::now());
            if self.market.selected.as_ref().map(|p| p.item.as_str()) != Some(self.market.query.trim()) {
                self.market.selected = None;
            }
        }
        let q = self.market.query.trim().to_string();
        let affix = if self.market.affix_on { self.market.affix.trim().to_string() } else { String::new() };
        let by_affix = !affix.is_empty();
        let kind = self.market.kind_filter;
        let grouped = self.market.grouped;
        let key = if by_affix { market::affix_key(&q, &affix, kind) } else { market::search_key(&q, kind, grouped) };
        let send = |q: &str, affix: &str| if affix.is_empty() { market::search(q, kind, grouped) } else { market::affix_search(q, affix, kind) };
        // The server is asked for the names it has prices of: all of them (the most priced
        // first) when the page opens, then what matches the typed text once the typing paused.
        // The suggestions are ranked here, so a typo still finds the item. With options typed,
        // it is asked for the pieces that have them (of that item, when a name is typed too).
        if self.market.sent_query.is_none() && q.is_empty() && !by_affix {
            self.market.sent_query = Some(key.clone());
            self.market.sent_fresh = st.fresh;
            send("", "");
        }
        let paused = self.market.typed_at.is_none_or(|t| t.elapsed() >= TYPE_PAUSE);
        let server = has_server(st);
        let failed = if by_affix {
            matches!(st.affix_search.result, Some(Err(_))) && !st.affix_search.busy
        } else {
            matches!(st.search.result, Some(Err(_))) && !st.search.busy
        };
        // Asked again by itself: the text changed, a server turned up, the server has new prices,
        // or the last try failed. The list without a search shows what was seen last, so it is
        // asked again now and then too (prices of other players reach a tracker without a server
        // on its PC only so).
        let stale = q.is_empty() && !by_affix && self.market.sent_at.is_none_or(|t| t.elapsed() >= LIST_EVERY);
        let news = st.fresh != self.market.sent_fresh && self.market.sent_at.is_none_or(|t| t.elapsed() >= FRESH_GAP);
        let again = self.market.sent_query.as_deref() != Some(key.as_str())
            || (server && !self.market.sent_with_server)
            || stale
            || news
            || (failed && self.market.sent_at.is_none_or(|t| t.elapsed() >= RETRY_EVERY));
        if paused && again {
            self.market.sent_query = Some(key.clone());
            self.market.sent_at = Some(Instant::now());
            self.market.sent_with_server = server;
            self.market.sent_fresh = st.fresh;
            send(&q, &affix);
        }
        if !paused {
            ui.ctx().request_repaint_after(TYPE_PAUSE);
        } else if q.is_empty() && !by_affix {
            ui.ctx().request_repaint_after(LIST_EVERY);
        } else if failed {
            ui.ctx().request_repaint_after(RETRY_EVERY);
        }
        ui.add_space(8.0);
        let muted = |ui: &mut egui::Ui, text: &str| {
            ui.add(egui::Label::new(RichText::new(text).font(reg(12.5)).color(MUTED)).wrap());
        };
        if by_affix {
            self.affix_hits(ui, st, &key, &q);
            return;
        }
        // A result stays while the same search is asked again.
        match &st.search.result {
            None if st.search.busy => muted(ui, tr!("Suche…")),
            None => muted(ui, tr!("Verbinde mit dem Markt…")),
            Some(Err(_)) => muted(ui, tr!("Der Markt ist gerade nicht erreichbar. Grindwatch versucht es weiter.")),
            Some(Ok(hits)) if hits.is_empty() && q.is_empty() => match kind {
                None => muted(ui, tr!("Noch keine Preise gesammelt. Sobald jemand mit Grindwatch im Spiel einen Shop öffnet, stehen sie hier.")),
                Some(StoreKind::Vending) => muted(ui, tr!("In den letzten 7 Tagen hat niemand mit Grindwatch einen Verkaufsstand geöffnet.")),
                Some(StoreKind::Buying) => muted(ui, tr!("In den letzten 7 Tagen hat niemand mit Grindwatch einen Kauf-Shop geöffnet. Sobald jemand im Spiel einen öffnet, steht hier, was dort angekauft wird.")),
            },
            Some(Ok(hits)) if hits.is_empty() => match kind {
                None => muted(ui, tr!("Kein Item mit Preisen gefunden.")),
                Some(k) => muted(ui, &trf!("Kein passendes Item {} der letzten 7 Tage.", kind_place(k))),
            },
            Some(Ok(hits)) => self.market.hit_list(ui, hits, !q.is_empty()),
        }
    }

    /// Pieces whose options match the search text ("MATK", "Demon"), across all items.
    fn affix_hits(&mut self, ui: &mut egui::Ui, st: &MarketState, key: &str, item: &str) {
        let muted = |ui: &mut egui::Ui, text: &str| {
            ui.add(egui::Label::new(RichText::new(text).font(reg(12.5)).color(MUTED)).wrap());
        };
        // Only the answer to what is typed now (an older one stays while the same is asked again).
        let result = st.affix_search.result.as_ref().filter(|_| st.affix_search.key == key);
        let all = match result {
            None if st.affix_search.busy || st.affix_search.key != key => return muted(ui, tr!("Suche…")),
            None => return muted(ui, tr!("Verbinde mit dem Markt…")),
            Some(Err(_)) => return muted(ui, tr!("Der Markt ist gerade nicht erreichbar. Grindwatch versucht es weiter.")),
            Some(Ok(h)) => h,
        };
        // Of one kind of store only (the server asked does that too).
        let kind = self.market.kind_filter;
        let place = kind.map_or(String::new(), |k| format!(" {}", kind_place(k)));
        let mut hits = sorted_offers(all, self.market.offer_sort);
        hits.retain(|o| kind.is_none_or(|k| o.kind == k));
        if hits.is_empty() && item.is_empty() {
            return muted(ui, &trf!("Kein Stück mit diesen Affixen oder Karten{} gesehen. Karten stehen im Namen des Items, Affixe nimmt Grindwatch auf, wenn jemand im Spiel in einem Shop ein Item öffnet.", place));
        }
        if hits.is_empty() {
            return muted(ui, &trf!("Kein {} mit diesen Affixen oder Karten{} gesehen.", item, place));
        }
        let found = if hits.len() == 1 { trf!("{} Stück mit diesen Affixen oder Karten{}", hits.len(), place) } else { trf!("{} Stücke mit diesen Affixen oder Karten{}", hits.len(), place) };
        ui.label(RichText::new(found).font(semi(11.5)).color(MUTED));
        if hits.len() > 1 {
            Self::sort_chips(ui, &offer_sorts(), &mut self.market.offer_sort);
        }
        ui.add_space(2.0);
        for o in hits.iter().take(if self.market.selected.is_some() { 4 } else { usize::MAX }) {
            let (r, row) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::click());
            let tex = self.market.item_icon(ui.ctx(), &o.item);
            let p = ui.painter();
            let selling = o.kind == StoreKind::Vending;
            // A buying store on its own background: there is nothing to buy there.
            if !selling {
                p.rect_filled(r, CornerRadius::same(8), BUY_ROW);
            }
            if row.hovered() {
                if selling {
                    p.rect_filled(r, CornerRadius::same(8), SURFACE);
                } else {
                    p.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, JOB.gamma_multiply(0.6)), StrokeKind::Inside);
                }
            }
            let color = if selling { BASE } else { JOB };
            let price = zeny_short(o.price as f64);
            let room = ((r.width() - 72.0 - price.chars().count() as f32 * 9.0) / 7.4).max(8.0) as usize;
            let top = r.top() + 12.0;
            Self::paint_icon(p, tex, r.left() + 8.0, r.center().y);
            let x = r.left() + 42.0;
            p.text(Pos2::new(x, top), Align2::LEFT_CENTER, cut(&o.item, room), reg(13.5), TEXT);
            p.text(Pos2::new(r.right() - 12.0, top), Align2::RIGHT_CENTER, price, semi(14.0), color);
            let (text, color) = match (card_lines(&o.cards), o.affixes.is_empty()) {
                (c, true) if !c.is_empty() => (c.join(" · "), CARD),
                (c, _) => (c.into_iter().chain(o.affixes.iter().cloned()).collect::<Vec<_>>().join(" · "), AFFIX),
            };
            p.text(Pos2::new(x, top + 17.0), Align2::LEFT_CENTER, cut(&text, ((r.width() - 56.0) / 6.4) as usize), reg(11.0), color);
            // "kauft an" in the colour of the buying stores, the rest muted.
            let what = p.layout_no_wrap(offer_word(selling).to_string(), if selling { reg(11.0) } else { semi(11.0) }, if selling { MUTED } else { JOB });
            let what_w = what.size().x;
            p.galley(Pos2::new(x, top + 33.0 - what.size().y / 2.0), what, MUTED);
            let mut parts = Vec::new();
            match (o.merchant.trim(), o.shop.trim()) {
                ("", "") => {}
                ("", s) => parts.push(cut(s, 24)),
                (m, _) => parts.push(cut(m, 24)),
            }
            if let Some(place) = offer_place(o) {
                parts.push(place);
            }
            parts.push(ago(o.seen_at));
            // Whose tracker sent it: on the server's own PC only.
            let sender = offer_sender(o, &st.cfg.install_id);
            parts.extend(sender.as_ref().map(|s| trf!("gesendet von {}", s.0)));
            p.text(Pos2::new(x + what_w, top + 33.0), Align2::LEFT_CENTER, format!(" · {}", parts.join(" · ")), reg(11.0), MUTED);
            let mut tip: Vec<String> = card_lines(&o.cards).into_iter().chain(o.affixes.iter().cloned()).collect();
            if shows_pos(o) {
                tip.push(pos_tip().into());
            }
            tip.extend(sender.map(|s| s.1));
            tip.push(tr!("Klick zeigt das Stück mit allen Beschreibungen.").into());
            let row = row.on_hover_text(tip.join("\n"));
            if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                // The piece's entry: the pieces alike to it, its card open.
                let pick = market::Pick::of_piece(&o.item, o);
                self.market.selected = Some(pick.clone());
                self.market.detail_at = Some(Instant::now());
                self.market.all_offers = false;
                self.market.piece = Some(o.clone());
                self.market.piece_scroll = true;
                market::detail(&pick);
            }
        }
    }

}

impl MarketUi {
    /// The list of the search (`search`: a text was typed) or, without one, of every item seen,
    /// in the order picked above it; with an item open only the first few, its prices below.
    fn hit_list(&mut self, ui: &mut egui::Ui, hits: &[market::ItemHit], search: bool) {
        // Without a search "newest first" is the usual order.
        if !search && self.list_sort == ListSort::Newest {
            self.list_sort = ListSort::Usual;
        }
        let by = self.list_sort;
        let hits = sorted_hits(hits, by, search);
        // The short names beside the items are being worked out (once, a moment).
        if grindwatch::kurznamen_spiel::preview_pending() {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        }
        if !search {
            let place = self.kind_filter.map_or(String::new(), |k| format!(" {}", kind_place(k)));
            let items = hits.iter().map(|h| h.item.as_str()).collect::<std::collections::HashSet<_>>().len();
            let count = if items == 1 { trf!("{} Item", fmt_int(items as u64)) } else { trf!("{} Items", fmt_int(items as u64)) };
            let head = match by {
                ListSort::Usual | ListSort::Newest => trf!("Zuletzt{} gesehen · {}", place, count),
                ListSort::PriceUp | ListSort::PriceDown => format!("{count}{place}"),
            };
            ui.label(RichText::new(head).font(semi(11.5)).color(MUTED)).on_hover_text(list_tip());
        }
        if hits.len() > 1 {
            App::sort_chips(ui, &list_sorts(search), &mut self.list_sort);
        }
        ui.add_space(2.0);
        if self.selected.is_some() && std::mem::take(&mut self.list_scroll) {
            ui.scroll_to_cursor(Some(egui::Align::TOP));
        }
        for h in hits.into_iter().take(if self.selected.is_some() { 5 } else { usize::MAX }) {
            self.hit_row(ui, h);
        }
    }

    /// One entry of the search's list: an item, or its pieces with these cards and options (each
    /// combination an entry with its own price), with the name as the game gives it with its
    /// card, the options right under it, how often and when it was seen, what it goes for. A
    /// click opens it.
    fn hit_row(&mut self, ui: &mut egui::Ui, h: &market::ItemHit) {
        let pick = market::Pick::of(h);
        let selected = self.selected.as_ref() == Some(&pick);
        let width = ui.available_width();
        // The prices at the right first: the name and the options take the room beside them.
        let price_col = hit_prices(h, self.kind_filter);
        let price_w = price_col.as_ref().map_or(0.0, |(top, low, _)| {
            let w = |j: &egui::text::LayoutJob| ui.painter().layout_job(j.clone()).size().x;
            w(top).max(w(low))
        });
        let room = width - 42.0 - price_w.max(98.0) - 22.0;
        let options = (!h.affixes.is_empty()).then(|| ui.painter().layout_job(affix_job(&h.item, &h.affixes, h.enchants.as_deref(), room)));
        let extra = options.as_ref().map_or(0.0, |g| g.size().y + 2.0);
        let (r, row) = ui.allocate_exact_size(Vec2::new(width, 42.0 + extra), Sense::click());
        // The list holds every item: rows scrolled out of sight only take their room.
        if !ui.is_rect_visible(r) {
            return;
        }
        let tex = self.item_icon(ui.ctx(), &h.item);
        let p = ui.painter();
        // A price of buying stores on their background, as in the offers.
        let buying = h.buying && h.price.is_some();
        if selected {
            p.rect_filled(r, CornerRadius::same(8), LINE);
        } else if buying {
            p.rect_filled(r, CornerRadius::same(8), BUY_ROW);
            if row.hovered() {
                p.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, JOB.gamma_multiply(0.6)), StrokeKind::Inside);
            }
        } else if row.hovered() {
            p.rect_filled(r, CornerRadius::same(8), SURFACE);
        }
        let mid = r.top() + 21.0;
        App::paint_icon(p, tex, r.left() + 8.0, mid);
        let x = r.left() + 42.0;
        let name = pick.name();
        // Beside the name, grey: the item's short name in this PC's client (`kurznamen_spiel`),
        // shortened there or not; the name gives it room up to 40 % of its own.
        let short_name = grindwatch::kurznamen_spiel::short_of(&h.item);
        let short = short_name.clone().map(|s| p.layout_no_wrap(s, reg(11.5), MUTED));
        let name_room = short.as_ref().map_or(room, |g| (room - g.size().x - 10.0).max(room * 0.6));
        let at = p.text(Pos2::new(x, mid - 8.0), Align2::LEFT_CENTER, cut(&name, (name_room / 7.4).max(12.0) as usize), reg(13.5), TEXT);
        if let Some(g) = short.filter(|g| at.right() + 8.0 + g.size().x <= x + room) {
            p.galley(Pos2::new(at.right() + 8.0, mid - 8.0 - g.size().y / 2.0), g, MUTED);
        }
        if let Some(g) = options {
            p.galley(Pos2::new(x, mid + 1.0), g, AFFIX);
        }
        // Of one kind of store the server counts its prices of the 7 days, else all ever seen.
        let one = h.count == 1;
        let mut prices = match self.kind_filter {
            None => if one { trf!("{} Preis", fmt_int(h.count)) } else { trf!("{} Preise", fmt_int(h.count)) },
            Some(StoreKind::Vending) => if one { trf!("{} Verkaufspreis in 7 Tagen", fmt_int(h.count)) } else { trf!("{} Verkaufspreise in 7 Tagen", fmt_int(h.count)) },
            Some(StoreKind::Buying) => if one { trf!("{} Ankaufpreis in 7 Tagen", fmt_int(h.count)) } else { trf!("{} Ankaufpreise in 7 Tagen", fmt_int(h.count)) },
        };
        // An item of the view "Nach Item": how many entries of "Alle Varianten" it holds.
        let group = h.variant_count.filter(|_| !h.variant);
        if let Some(n) = group {
            prices = format!("{} · {prices}", variant_count_text(n));
        }
        let info = trf!("{} · zuletzt {} ({})", prices, seen_when(h.last_seen), ago(h.last_seen));
        // Beside the 7-day price under the prices it ends with "…" where the row is narrow.
        let mut info = egui::text::LayoutJob::simple_singleline(info, reg(11.0), MUTED);
        info.wrap = egui::text::TextWrapping::truncate_at_width(if extra > 0.0 { width - 54.0 } else { room });
        let info = p.layout_job(info);
        p.galley(Pos2::new(x, mid + 9.0 + extra - info.size().y / 2.0), info, MUTED);
        let right = r.right() - 12.0;
        let tip = match price_col {
            // The price it was really seen at last, big; under it the best of the 7 days.
            Some((top, low, tip)) => {
                let top = p.layout_job(top);
                p.galley(Pos2::new(right - top.size().x, mid - 8.0 - top.size().y / 2.0), top, TEXT);
                let low = p.layout_job(low);
                p.galley(Pos2::new(right - low.size().x, mid + 9.0 - low.size().y / 2.0), low, TEXT);
                Some(tip)
            }
            // Servers before 1.3.161: what it goes for, the lowest price sold for or the highest
            // bought for when nobody sells it; which, under it.
            None => {
                match h.price {
                    Some(v) => {
                        let (color, word) = if h.buying { (JOB, tr!("Ankauf")) } else { (BASE, tr!("Verkauf")) };
                        p.text(Pos2::new(right, mid - 8.0), Align2::RIGHT_CENTER, format!("{} z", fmt_int(v)), semi(14.0), color);
                        p.text(Pos2::new(right, mid + 9.0), Align2::RIGHT_CENTER, word, reg(10.5), color);
                    }
                    None => {
                        p.text(Pos2::new(right, mid), Align2::RIGHT_CENTER, "–", reg(13.0), MUTED);
                    }
                }
                None
            }
        };
        let short_tip = short_name.map(|s| trf!("Kurzname im Spiel: {}", s));
        let tip: Vec<String> = pick.variant.then(|| variant_tip(&pick)).into_iter().chain(group.map(|n| group_tip(n, self.kind_filter))).chain(tip).chain(short_tip).collect();
        let row = if tip.is_empty() { row } else { row.on_hover_text(tip.join("\n\n")) };
        if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.selected = Some(pick.clone());
            self.detail_at = Some(Instant::now());
            self.all_offers = false;
            self.piece = None;
            self.list_scroll = true;
            market::detail(&pick);
        }
    }

    /// A card in a slot of the piece card, its description on hover and unfolded on a click
    /// (`unfold`); "Poring Card / Lunatic Card": the name of the item fits either.
    fn card_chips<'a>(&mut self, ui: &mut egui::Ui, c: &'a str, unfold: &mut Vec<(&'a str, Color32)>) {
        let either: Vec<&str> = c.split(" / ").map(str::trim).filter(|n| !n.is_empty()).collect();
        for (i, n) in either.iter().enumerate() {
            if i > 0 {
                ui.label(RichText::new(tr!("oder")).font(reg(11.5)).color(MUTED)).on_hover_text(tr!("Eine dieser Karten: der Name des Items passt zu mehreren, das Item-Fenster im Spiel zeigt welche."));
            }
            if self.desc_chip(ui, n, CARD) && !unfold.iter().any(|(u, _)| u == n) {
                unfold.push((n, CARD));
            }
        }
    }

    fn market_detail(&mut self, ui: &mut egui::Ui, st: &MarketState, pick: &market::Pick) {
        let item = pick.item.as_str();
        let detail = (st.detail.key == pick.key()).then_some(&st.detail);
        let failed = detail.is_some_and(|d| !d.busy && matches!(d.result, Some(Err(_))));
        let due = if failed { RETRY_EVERY } else { REFRESH_EVERY };
        // New prices of this item on the server since it was asked (or opened, by a click that
        // asked): asked again at once.
        let key = pick.key();
        if self.detail_fresh.as_ref().is_none_or(|(k, _)| *k != key) {
            self.detail_fresh = Some((key.clone(), st.fresh));
        }
        let asked = self.detail_fresh.as_ref().map_or(st.fresh, |(_, f)| *f);
        let news = st.fresh_items.get(&item.to_lowercase()).is_some_and(|&f| f > asked) && self.detail_at.is_none_or(|t| t.elapsed() >= FRESH_GAP);
        if news || self.detail_at.is_none_or(|t| t.elapsed() >= due) {
            self.detail_at = Some(Instant::now());
            self.detail_fresh = Some((key, st.fresh));
            market::detail(pick);
        }
        ui.ctx().request_repaint_after(due);
        let tex = self.item_icon(ui.ctx(), item);
        // A piece open and shown (the filter of the kind of store can hide it).
        let piece_shown = self.piece.as_ref().is_some_and(|p| self.kind_filter.is_none_or(|k| p.kind == k));
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some(id) = tex {
                    ui.add(egui::Image::new((id, Vec2::splat(24.0))));
                }
                let title = ui.add(egui::Label::new(RichText::new(pick.name()).font(semi(16.0)).color(TEXT)).wrap());
                if pick.variant {
                    title.on_hover_text(variant_tip(pick));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text(tr!("Schließen")).clicked() {
                        self.selected = None;
                        self.piece = None;
                    }
                    // The item's text; an open piece card shows it already.
                    let open = self.item_desc_open;
                    let label = RichText::new(tr!("Beschreibung")).font(reg(12.5)).color(if open { TEXT } else { MUTED });
                    if !piece_shown && ui.add(egui::Button::new(label).frame(false)).on_hover_text(if open { tr!("Beschreibung ausblenden") } else { tr!("Die Beschreibung des Items, wie das Item-Fenster im Spiel sie zeigt") }).clicked() {
                        self.item_desc_open = !open;
                    }
                });
            });
            // Only the pieces alike: their options, or that they have none.
            if pick.variant {
                if pick.affixes.is_empty() {
                    ui.label(RichText::new(if pick.cards.is_empty() { tr!("Nur Stücke ohne Karten und Affixe") } else { tr!("Nur Stücke mit diesen Karten, ohne Affixe") }).font(reg(12.0)).color(MUTED));
                } else {
                    ui.add(egui::Label::new(affix_job(&pick.item, &pick.affixes, pick.enchants.as_deref(), ui.available_width())).wrap());
                }
            }
            // The item's short name in this PC's client, shortened there or not.
            if let Some(s) = grindwatch::kurznamen_spiel::short_of(item) {
                ui.label(RichText::new(trf!("Kurzname im Spiel: {}", s)).font(reg(12.5)).color(MUTED)).on_hover_text(short_names_tip());
            }
            // The NPC price is always known: what the item brings at any NPC, as a floor.
            static NPC: std::sync::OnceLock<grindwatch::loot::Prices> = std::sync::OnceLock::new();
            if let Some((_, npc)) = NPC.get_or_init(grindwatch::loot::Prices::embedded).exact(item).filter(|p| p.1 > 0) {
                ui.label(RichText::new(trf!("NPC-Preis {} z", fmt_int(npc as u64))).font(reg(12.5)).color(MUTED));
            }
            ui.add_space(4.0);
            self.alarm_of_item(ui, item);
            // The item's text from the game, also when nobody offers it; with a piece open its card
            // shows it.
            if self.item_desc_open && !piece_shown {
                ui.add_space(6.0);
                egui::Frame::NONE.fill(BG).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // A forged or brewed piece: its item's text (the game shows that one).
                    self.description(ui, &crafted_base(item).unwrap_or_else(|| item.to_string()));
                });
            }
            // The last answer stays while a refresh runs.
            match detail.and_then(|d| d.result.as_ref()) {
                None => {
                    ui.label(RichText::new(tr!("Lade Preise…")).font(reg(12.0)).color(MUTED));
                }
                Some(Err(e)) if st.cfg.server_url.trim().is_empty() && std::env::var_os("GRINDWATCH_MARKET_URL").is_none() => {
                    let _ = e;
                    ui.add(
                        egui::Label::new(
                            RichText::new(tr!("Marktpreise kommen vom Marktserver. Sobald seine Adresse unter Einstellungen steht, siehst du hier die Preise aus Verkaufsständen und Kauf-Shops."))
                                .font(reg(12.5))
                                .color(WARN),
                        )
                        .wrap(),
                    );
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).font(reg(12.0)).color(MUTED));
                }
                Some(Ok(d)) => {
                    ui.add_space(8.0);
                    self.offers_list(ui, item, &d.offers, &st.cfg.install_id);
                    // The piece opened: as listed now, else as it was clicked.
                    // Not while the filter hides its kind of store (it shows again with it).
                    let kind = self.kind_filter;
                    let piece = self.piece.as_ref().filter(|p| kind.is_none_or(|k| p.kind == k)).map(|p| piece_at(p, &d.offers).map_or_else(|| p.clone(), |i| d.offers[i].clone()));
                    if let Some(piece) = piece {
                        ui.add_space(10.0);
                        self.piece_card(ui, item, &piece, &st.cfg.install_id);
                    }
                    ui.add_space(14.0);
                    App::market_prices(ui, d);
                }
            }
        });
    }

    /// Every price the item was seen at lately, newest first or by price as picked above it, as a
    /// table: the exact price, who sells or buys (the merchant, or the store's title of the Shop
    /// Search) and where, the day and time, and the piece's cards, enchantments and options under
    /// the merchant (descriptions on hover). A click on a row or "Details" opens the piece's card
    /// below the table. `item`: whose offers they are.
    fn offers_list(&mut self, ui: &mut egui::Ui, item: &str, offers: &[Offer], own_install: &str) {
        let kind = self.kind_filter;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!("Angebote")).font(semi(14.0)).color(TEXT));
            let sub = match kind {
                None => tr!("letzte 7 Tage"),
                Some(StoreKind::Vending) => tr!("letzte 7 Tage, nur Verkaufsstände"),
                Some(StoreKind::Buying) => tr!("letzte 7 Tage, nur Kauf-Shops"),
            };
            ui.label(RichText::new(sub).font(reg(11.5)).color(MUTED));
        });
        ui.add_space(4.0);
        if offers.is_empty() {
            ui.label(RichText::new(tr!("Noch keinen Shop mit diesem Item gesehen.")).font(reg(12.0)).color(MUTED));
            return;
        }
        let mut list = sorted_offers(offers, self.offer_sort);
        list.retain(|o| kind.is_none_or(|k| o.kind == k));
        if list.is_empty() {
            let text = match kind {
                Some(StoreKind::Buying) => tr!("Kein Kauf-Shop mit diesem Item in den letzten 7 Tagen, nur Verkaufsstände. „Alle Läden“ oben zeigt sie."),
                _ => tr!("Kein Verkaufsstand mit diesem Item in den letzten 7 Tagen, nur Kauf-Shops. „Alle Läden“ oben zeigt sie."),
            };
            ui.add(egui::Label::new(RichText::new(text).font(reg(12.0)).color(MUTED)).wrap());
            return;
        }
        if list.len() > 1 {
            App::sort_chips(ui, &offer_sorts(), &mut self.offer_sort);
            ui.add_space(4.0);
        }
        let offers = &list[..];
        let all = self.all_offers;
        let shown = if all { offers.len() } else { offers.len().min(OFFERS_SHOWN) };
        let open = self.piece.as_ref().and_then(|p| piece_at(p, &offers[..shown]));
        let mut clicked = None;
        // The /navi commands copied in the table, and which says "kopiert".
        let mut copied = None;
        let navi: Vec<Option<(String, bool)>> = offers[..shown]
            .iter()
            .map(|o| {
                let cmd = offer_navi(o)?;
                let on = self.navi_just_copied(&cmd);
                Some((cmd, on))
            })
            .collect();
        // The middle column takes what price and time leave: the table spans the page.
        let who_w = (ui.available_width() - 200.0).max(160.0);
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.label(RichText::new(t).font(semi(11.0)).color(MUTED));
        };
        // Striped, a buying store's row on its own background, the open piece's row (the header
        // is row 0) stands out.
        let buying: Vec<bool> = offers[..shown].iter().map(|o| o.kind == StoreKind::Buying).collect();
        let rows = move |row: usize, style: &egui::Style| match row {
            r if open.is_some_and(|i| i + 1 == r) => Some(LINE),
            r if r >= 1 && buying.get(r - 1) == Some(&true) => Some(BUY_ROW),
            r if r % 2 == 1 => Some(style.visuals.faint_bg_color),
            _ => None,
        };
        egui::Grid::new("market_offers").num_columns(3).with_row_color(rows).spacing(Vec2::new(14.0, 7.0)).min_col_width(40.0).show(ui, |ui| {
            head(ui, tr!("Preis"));
            head(ui, tr!("Händler oder Laden · Ort"));
            head(ui, tr!("Gesehen"));
            ui.end_row();
            for (i, o) in offers[..shown].iter().enumerate() {
                let selling = o.kind == StoreKind::Vending;
                let color = if selling { BASE } else { JOB };
                let is_open = open == Some(i);
                // Price and time open the piece too (the merchant's cell has its own links, and
                // the tooltips of its cards and enchantments).
                let opens = |r: egui::Response| r.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                // The price on one line: a number broken over three is no price to read.
                let price = ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(format!("{} z", fmt_int(o.price))).font(semi(13.5)).color(color)).wrap_mode(egui::TextWrapMode::Extend));
                    let mut sub = offer_word(selling).to_string();
                    if let Some(a) = o.amount.filter(|a| *a > 1) {
                        sub.push_str(" · ");
                        sub.push_str(&trf!("{} Stk.", fmt_int(a as u64)));
                    }
                    let sub = if selling { RichText::new(sub).font(reg(10.5)).color(MUTED) } else { RichText::new(sub).font(semi(10.5)).color(JOB) };
                    ui.add(egui::Label::new(sub).wrap_mode(egui::TextWrapMode::Extend));
                });
                if opens(price.response) {
                    clicked = Some(i);
                }
                ui.vertical(|ui| {
                    ui.set_min_width(who_w);
                    ui.set_max_width(who_w);
                    // Who: a vending window names its merchant (its title bar), the Shop Search the
                    // store's title (the sign over the merchant) and no merchant.
                    let (merchant, shop) = (o.merchant.trim(), o.shop.trim());
                    let (name, tip) = match (merchant, shop) {
                        ("", "") => (RichText::new(tr!("Händler unbekannt")).font(reg(13.0)).color(MUTED), who_unknown_tip()),
                        ("", s) => (RichText::new(trf!("„{}“", s)).font(semi(13.0)).color(TEXT), who_shop_tip()),
                        (m, _) => (RichText::new(m).font(semi(13.0)).color(TEXT), who_merchant_tip()),
                    };
                    let name = ui.add(egui::Label::new(name).sense(Sense::click()));
                    if name.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        clicked = Some(i);
                    }
                    // What the name is, and where: the map, or the Shop Search (no map).
                    let mut sub: Vec<String> = match (merchant, shop) {
                        ("", "") => Vec::new(),
                        ("", _) => vec![tr!("Laden, Händler unbekannt").to_string()],
                        (_, "") => vec![tr!("Händler").to_string()],
                        (_, s) => vec![trf!("Händler, Laden „{}“", s)],
                    };
                    sub.extend(offer_place(o));
                    if !sub.is_empty() {
                        ui.add(egui::Label::new(RichText::new(sub.join(" · ")).font(reg(10.5)).color(MUTED)).wrap()).on_hover_text(with_pos_tip(tip, o));
                    }
                    // The way there, for the game's chat.
                    if let Some((cmd, on)) = &navi[i] {
                        if navi_button(ui, cmd, *on, 10.5, navi_tip()) {
                            copied = Some(cmd.clone());
                        }
                    }
                    // Whose tracker sent it, under the merchant: on the server's own PC only.
                    if let Some((who, tip)) = offer_sender(o, own_install) {
                        ui.add(egui::Label::new(sender_job(&who, 10.5)).wrap()).on_hover_text(tip);
                    }
                    for (c, k) in card_counts(&o.cards) {
                        ui.label(RichText::new(card_line(c, k)).font(reg(11.5)).color(CARD)).on_hover_ui(|ui| App::desc_tooltip(ui, c));
                    }
                    // The random options, then the enchantments in the slots (as read, see
                    // `market::options_and_enchants`); not recorded which is which: as recorded.
                    match options_apart(item, &o.affixes, o.enchants.as_deref()) {
                        Some((options, slots)) => {
                            for a in options {
                                ui.label(RichText::new(a).font(reg(11.5)).color(AFFIX));
                            }
                            for a in slots {
                                ui.label(RichText::new(a).font(reg(11.5)).color(ENCHANT)).on_hover_ui(|ui| App::desc_tooltip(ui, a));
                            }
                        }
                        None => {
                            for a in &o.affixes {
                                ui.label(RichText::new(a).font(reg(11.5)).color(UNSORTED)).on_hover_text(unsorted_tip());
                            }
                        }
                    }
                    let details = RichText::new(if is_open { tr!("Details schließen") } else { tr!("Details ›") }).font(reg(11.0)).color(if is_open { TEXT } else { MUTED });
                    if ui.add(egui::Label::new(details).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        clicked = Some(i);
                    }
                });
                let seen = ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(seen_when(o.seen_at)).font(reg(12.0)).color(TEXT)).wrap_mode(egui::TextWrapMode::Extend));
                    ui.add(egui::Label::new(RichText::new(ago(o.seen_at)).font(reg(10.5)).color(MUTED)).wrap_mode(egui::TextWrapMode::Extend));
                });
                if opens(seen.response) {
                    clicked = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(cmd) = copied {
            self.navi_copied = Some((cmd, Instant::now()));
        }
        if let Some(i) = clicked {
            if open == Some(i) {
                self.piece = None;
            } else {
                self.piece = Some(offers[i].clone());
                self.piece_scroll = true;
            }
        }
        if offers.len() > OFFERS_SHOWN {
            let text = if all { tr!("Weniger anzeigen").to_string() } else { trf!("Alle {} anzeigen", offers.len()) };
            if ui.add(egui::Button::new(RichText::new(text).font(reg(12.0)).color(MUTED)).frame(false)).clicked() {
                self.all_offers = !all;
            }
        }
    }

    /// A piece of the offers as the game's item window shows it, top down: the window with the
    /// picture, the name with refine (and slots) and the item's own description; under it the
    /// boxes of the piece's random options, one each; under those the row of its slots with the
    /// cards and enchantments (their descriptions on hover, unfolded below on a click) and the
    /// free ones. Where no options were read for the piece, the box says so, and how they are
    /// read.
    fn piece_card(&mut self, ui: &mut egui::Ui, item: &str, o: &Offer, own_install: &str) {
        let tex = self.item_icon(ui.ctx(), item);
        // A forged or brewed piece's full name ("+8 Selling`Man's Gladius"): its item's
        // description, no slots (the game keeps the maker where the cards would go).
        let base = crafted_base(item).unwrap_or_else(|| item.to_string());
        let info = itemdesc::get(&base);
        let slots = info.as_ref().and_then(|i| i.slots).filter(|s| *s > 0 && base == item);
        let gear = grindwatch::gear::is_gear(&base) || slots.is_some() || !o.affixes.is_empty() || !o.cards.is_empty();
        let top = ui.cursor().top();
        egui::Frame::NONE.fill(BG).stroke(Stroke::new(1.0, LINE)).corner_radius(10).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                // The client's 24 px picture, doubled without smoothing.
                if let Some(id) = tex {
                    ui.add(egui::Image::new((id, Vec2::splat(48.0))));
                    ui.add_space(4.0);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text(tr!("Schließen")).clicked() {
                        self.piece = None;
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        let title = match slots {
                            Some(s) => format!("{} [{}]", item, s),
                            None => item.to_string(),
                        };
                        ui.add(egui::Label::new(RichText::new(title).font(semi(15.0)).color(TEXT)).wrap());
                        // The price, then who, where and when on a line of their own.
                        let selling = o.kind == StoreKind::Vending;
                        let mut job = egui::text::LayoutJob::default();
                        job.append(&format!("{} ", if selling { tr!("Angebot") } else { tr!("Ankauf") }), 0.0, egui::TextFormat { font_id: reg(12.0), color: MUTED, ..Default::default() });
                        job.append(&format!("{} z", fmt_int(o.price)), 0.0, egui::TextFormat { font_id: semi(12.0), color: if selling { BASE } else { JOB }, ..Default::default() });
                        ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
                        let mut rest = Vec::new();
                        match (o.merchant.trim(), o.shop.trim()) {
                            ("", "") => {}
                            ("", s) => rest.push(trf!("Laden „{}“", s)),
                            (m, "") => rest.push(trf!("Händler {}", m)),
                            (m, s) => rest.push(trf!("Händler {}, Laden „{}“", m, s)),
                        }
                        if let Some(place) = offer_place(o) {
                            rest.push(place);
                        }
                        rest.push(ago(o.seen_at));
                        let line = ui.add(egui::Label::new(RichText::new(rest.join(" · ")).font(reg(11.5)).color(MUTED)).wrap());
                        if shows_pos(o) {
                            line.on_hover_text(pos_tip());
                        }
                        // The way there, for the game's chat.
                        if let Some(cmd) = offer_navi(o) {
                            ui.add_space(2.0);
                            if navi_button(ui, &cmd, self.navi_just_copied(&cmd), 11.5, navi_tip()) {
                                self.navi_copied = Some((cmd, Instant::now()));
                            }
                        }
                        // Whose tracker sent it: on the server's own PC only.
                        if let Some((who, tip)) = offer_sender(o, own_install) {
                            ui.add(egui::Label::new(sender_job(&who, 11.5)).wrap()).on_hover_text(tip);
                        }
                    });
                });
            });
            // The item's text, as the window shows it under the name (a forged piece's: its item's).
            ui.add_space(8.0);
            self.description(ui, &base);
        });
        // The boxes under the window: the piece's random options, one box each as the game
        // draws them. Gear without any says so (its window showed none, or was not read: the
        // options are read from the item window opened over the store, nothing else shows them).
        // Where the row does not say which affixes are options and which enchantments, they stand
        // as recorded, in no box and no slot.
        let split = options_apart(item, &o.affixes, o.enchants.as_deref());
        let unsorted = split.is_none() && !o.affixes.is_empty();
        let (options, enchants) = split.unwrap_or_default();
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for a in &options {
                App::option_box(ui, a, AFFIX);
            }
            if unsorted {
                ui.label(RichText::new(tr!("Affixe, nicht aufgezeichnet ob Option oder Enchant:")).font(reg(11.5)).color(MUTED)).on_hover_text(unsorted_tip());
                ui.horizontal_wrapped(|ui| {
                    for a in &o.affixes {
                        App::chip(ui, a, UNSORTED, false).on_hover_text(unsorted_tip());
                    }
                });
            } else if options.is_empty() && gear {
                App::option_box(ui, tr!("Keine Affixe"), MUTED).on_hover_text(no_affixes_tip());
            }
        });
        // The slots in their places as the item window showed them, where that was recorded:
        // empty, a card, an enchantment by its name (its description on hover, unfolded on a
        // click; the game shows only the picture). Else the cards, then the enchantments, then
        // the free card slots (when the client knows how many the item has).
        let free = slots.map_or(0, |s| (s as usize).saturating_sub(o.cards.len()));
        let layout = o.slots.as_ref().filter(|l| {
            let named: Vec<&str> = l.iter().map(String::as_str).filter(|x| *x != market::SLOT_EMPTY && *x != market::SLOT_OTHER).collect();
            !unsorted && named == enchants
        });
        let mut unfold: Vec<(&str, Color32)> = Vec::new();
        if layout.is_some() || !o.cards.is_empty() || !enchants.is_empty() || free > 0 {
            ui.add_space(6.0);
            egui::Frame::NONE.fill(BG).stroke(Stroke::new(1.0, LINE)).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    match layout {
                        Some(l) => {
                            let mut cards = o.cards.iter();
                            for slot in l {
                                match slot.as_str() {
                                    market::SLOT_EMPTY => {
                                        App::chip(ui, tr!("leer"), MUTED, false).on_hover_text(tr!("Freier Slot: keine Karte und kein Enchant"));
                                    }
                                    market::SLOT_OTHER => match cards.next() {
                                        Some(c) => self.card_chips(ui, c, &mut unfold),
                                        None => {
                                            App::chip(ui, tr!("Karte"), CARD, false).on_hover_text(tr!("Im Slot steckt ein Bild, das kein Enchant ist; welche Karte, sagt der Name des Items nicht."));
                                        }
                                    },
                                    e => {
                                        if self.desc_chip(ui, e, ENCHANT) && !unfold.iter().any(|(u, _)| *u == e) {
                                            unfold.push((e, ENCHANT));
                                        }
                                    }
                                }
                            }
                            for c in cards {
                                self.card_chips(ui, c, &mut unfold);
                            }
                        }
                        None => {
                            for c in &o.cards {
                                self.card_chips(ui, c, &mut unfold);
                            }
                            for e in &enchants {
                                if self.desc_chip(ui, e, ENCHANT) && !unfold.iter().any(|(u, _)| u == e) {
                                    unfold.push((*e, ENCHANT));
                                }
                            }
                            for _ in 0..free {
                                if unsorted {
                                    App::chip(ui, "?", MUTED, false).on_hover_text(unsorted_tip());
                                } else {
                                    App::chip(ui, tr!("leer"), MUTED, false).on_hover_text(tr!("Freier Slot: keine Karte und kein Enchant gelesen"));
                                }
                            }
                        }
                    }
                });
            });
        }
        for (name, colour) in unfold {
            ui.add_space(8.0);
            egui::Frame::NONE.fill(BG).stroke(Stroke::new(1.0, LINE)).corner_radius(10).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(name).font(semi(12.5)).color(colour));
                ui.add_space(2.0);
                self.description(ui, name);
            });
        }
        if std::mem::take(&mut self.piece_scroll) {
            let shown = Rect::from_min_max(Pos2::new(ui.min_rect().left(), top), Pos2::new(ui.min_rect().right(), ui.cursor().top()));
            ui.scroll_to_rect(shown, None);
        }
    }
}

impl App {

    /// One of the boxes under an item window, as the game draws them: a thin frame across the
    /// window's width with the option's text.
    fn option_box(ui: &mut egui::Ui, text: &str, colour: Color32) -> egui::Response {
        egui::Frame::NONE
            .fill(BG)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(text).font(reg(12.0)).color(colour)).wrap());
            })
            .response
    }

    /// "Sortiert nach" and a chip per order (label, order, tooltip), the one in `by` filled; a
    /// click picks another.
    fn sort_chips<T: Copy + PartialEq>(ui: &mut egui::Ui, sorts: &[(&str, T, &str)], by: &mut T) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(tr!("Sortiert nach")).font(reg(11.5)).color(MUTED));
            for &(label, sort, tip) in sorts {
                let on = *by == sort;
                let galley = ui.painter().layout_no_wrap(label.to_string(), reg(11.5), Color32::PLACEHOLDER);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 16.0, 22.0), Sense::click());
                let p = ui.painter();
                p.rect_filled(r, CornerRadius::same(11), if on { LINE } else if resp.hovered() { SURFACE } else { Color32::TRANSPARENT });
                p.galley(r.center() - galley.size() / 2.0, galley, if on { TEXT } else { MUTED });
                if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    *by = sort;
                }
            }
        });
    }

    /// A rounded chip with a name in its colour, filled while `on`.
    fn chip(ui: &mut egui::Ui, text: &str, color: Color32, on: bool) -> egui::Response {
        let galley = ui.painter().layout_no_wrap(text.to_string(), reg(12.0), color);
        let (r, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 24.0), Sense::click());
        let p = ui.painter();
        let fill = if on {
            color.gamma_multiply(0.22)
        } else if resp.hovered() {
            SURFACE
        } else {
            Color32::TRANSPARENT
        };
        p.rect_filled(r, CornerRadius::same(12), fill);
        p.rect_stroke(r, CornerRadius::same(12), Stroke::new(1.0, color.gamma_multiply(0.7)), StrokeKind::Inside);
        p.galley(r.center() - galley.size() / 2.0, galley, color);
        resp
    }

}

impl MarketUi {
    /// A card or enchantment of the piece as a chip: its description on hover, unfolded below the
    /// slots on a click. Returns whether it is unfolded.
    fn desc_chip(&mut self, ui: &mut egui::Ui, name: &str, color: Color32) -> bool {
        let on = self.open_desc.contains(name);
        let resp = App::chip(ui, name, color, on).on_hover_cursor(egui::CursorIcon::PointingHand);
        let resp = if on { resp } else { resp.on_hover_ui(|ui| App::desc_tooltip(ui, name)) };
        if resp.clicked() {
            if on {
                self.open_desc.remove(name);
            } else {
                self.open_desc.insert(name.to_string());
            }
            return !on;
        }
        on
    }
}

impl App {

    /// A thin line across: the game's rule of dashes.
    fn rule(ui: &mut egui::Ui) {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 9.0), Sense::hover());
        ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, LINE));
    }

    /// A description as the game's item window shows it: its colours by their role on this dark
    /// window, a line of dashes as a thin rule, an empty line as a small gap. The item's data
    /// under the rule ("Type : Accessory", "Weight : 10") as a table: the names in one column,
    /// the values beside them.
    fn desc_block(ui: &mut egui::Ui, lines: &[String]) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let mut colour = None;
            let mut facts: Vec<(String, Vec<(Option<itemdesc::Rgb>, String)>)> = Vec::new();
            let mut table = 0;
            let mut flush = |ui: &mut egui::Ui, facts: &mut Vec<(String, Vec<(Option<itemdesc::Rgb>, String)>)>| {
                if facts.is_empty() {
                    return;
                }
                table += 1;
                egui::Grid::new(ui.id().with(("desc_facts", table))).num_columns(2).spacing(Vec2::new(14.0, 3.0)).show(ui, |ui| {
                    for (name, value) in facts.drain(..) {
                        ui.label(RichText::new(name).font(reg(12.0)).color(MUTED));
                        let mut job = egui::text::LayoutJob::default();
                        for (c, t) in &value {
                            // The game greys its values out; beside their names they are the text.
                            let tone = match game_colour(*c) {
                                MUTED => TEXT,
                                other => other,
                            };
                            job.append(t, 0.0, egui::TextFormat { font_id: reg(12.0), color: tone, ..Default::default() });
                        }
                        ui.add(egui::Label::new(job).wrap());
                        ui.end_row();
                    }
                });
            };
            for line in lines {
                let (spans, end) = itemdesc::spans(line, colour);
                colour = end;
                if let Some(fact) = desc_fact(&spans) {
                    facts.push(fact);
                    continue;
                }
                flush(ui, &mut facts);
                if itemdesc::is_rule(line) {
                    Self::rule(ui);
                    continue;
                }
                if spans.iter().all(|(_, t)| t.trim().is_empty()) {
                    ui.add_space(6.0);
                    continue;
                }
                let mut job = egui::text::LayoutJob::default();
                for (c, t) in spans {
                    job.append(t, 0.0, egui::TextFormat { font_id: reg(12.0), color: game_colour(c), ..Default::default() });
                }
                ui.add(egui::Label::new(job).wrap());
            }
            flush(ui, &mut facts);
        });
    }

    /// Why there is no description: still being read, no game on this PC, or none in the game.
    fn no_description(ui: &mut egui::Ui) {
        let text = if itemdesc::pending() {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
            tr!("Lade Beschreibung…")
        } else if itemdesc::missing() {
            tr!("Keine Beschreibung: Grindwatch liest sie aus dem Spielclient, der auf diesem PC nicht gefunden wurde.")
        } else {
            tr!("Keine Beschreibung im Spiel.")
        };
        ui.add(egui::Label::new(RichText::new(text).font(reg(12.0)).color(MUTED)).wrap());
    }

    /// The description of a card or enchantment in a tooltip: its name and its (first) text.
    fn desc_tooltip(ui: &mut egui::Ui, name: &str) {
        ui.set_max_width(320.0);
        ui.label(RichText::new(name).font(semi(12.5)).color(TEXT));
        ui.add_space(2.0);
        match itemdesc::get(name).filter(|i| !i.texts.is_empty()) {
            Some(item) => Self::desc_block(ui, &item.texts[0].lines),
            None => Self::no_description(ui),
        }
    }

}

impl MarketUi {
    /// The description of an item and, for names the client has several texts for (Sword with 3
    /// or 4 slots), a switch between them.
    fn description(&mut self, ui: &mut egui::Ui, name: &str) {
        let Some(item) = itemdesc::get(name).filter(|i| !i.texts.is_empty()) else {
            return App::no_description(ui);
        };
        let n = item.texts.len();
        let key = item.name.to_lowercase();
        let at = self.desc_variant.get(&key).copied().unwrap_or(0).min(n - 1);
        App::desc_block(ui, &item.texts[at].lines);
        if n > 1 {
            ui.add_space(2.0);
            let label = RichText::new(trf!("Variante {} von {} ›", at + 1, n)).font(reg(11.5)).color(MUTED);
            let tip = tr!("Das Spiel hat für diesen Namen mehrere Beschreibungen, etwa für verschiedene Slots. Welche das Stück hat, zeigt das Item-Fenster im Spiel.");
            if ui.add(egui::Button::new(label).frame(false)).on_hover_text(tip).clicked() {
                self.desc_variant.insert(key, (at + 1) % n);
            }
        }
    }
}

impl App {

    fn market_prices(ui: &mut egui::Ui, d: &ItemDetail) {
        ui.label(RichText::new(tr!("Preise")).font(semi(14.0)).color(TEXT));
        ui.add_space(2.0);
        ui.columns(2, |cols| {
            Self::kind_card(&mut cols[0], tr!("Verkaufsstände"), tr!("Spieler bieten an"), &d.prices.vending, BASE, false);
            Self::kind_card(&mut cols[1], tr!("Kauf-Shops"), tr!("Spieler kaufen an"), &d.prices.buying, JOB, true);
        });
        // A line needs prices on two days at least; one dot in an empty chart says nothing.
        if d.history.iter().filter(|h| h.vending.is_some() || h.buying.is_some()).count() < 2 {
            return;
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!("Tagesmedian, 30 Tage")).font(reg(12.0)).color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(tr!("Kauf-Shops")).font(reg(11.0)).color(JOB));
                ui.label(RichText::new(tr!("Verkaufsstände")).font(reg(11.0)).color(BASE));
            });
        });
        Self::history_chart(ui, &d.history);
    }

    /// One kind of store's prices in a box: the 7 days' best price large (the lowest of the
    /// vending stores, the highest of the buying stores: `buying`), under it a small table of the
    /// last 24 hours, the count, the median, the range and the last sighting.
    fn kind_card(ui: &mut egui::Ui, title: &str, sub: &str, k: &KindStats, color: Color32, buying: bool) {
        egui::Frame::NONE.fill(BG).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).font(semi(12.5)).color(color)).on_hover_text(sub);
            let Some(week) = &k.week else {
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(tr!("keine Preise in den letzten 7 Tagen")).font(reg(11.5)).color(MUTED)).wrap());
                if let Some(t) = k.last_seen {
                    ui.label(RichText::new(trf!("zuletzt gesehen {}", ago(t))).font(reg(11.5)).color(MUTED));
                }
                return;
            };
            // The best price of the week large: the lowest a store sells for, the highest one buys
            // for (the user asked for the lowest instead of the median, 16.10.2026). Prices more
            // than ten times off the median stay out (see `market::stats`).
            let best = if buying { week.max } else { week.min };
            let week_tip = if buying {
                trf!("Höchster Ankaufspreis der letzten 7 Tage: {} z. Median {} z.", fmt_int(best), fmt_int(week.median))
            } else {
                trf!("Niedrigster Preis der letzten 7 Tage: {} z. Median {} z.", fmt_int(best), fmt_int(week.median))
            };
            ui.add(egui::Label::new(RichText::new(format!("{} z", fmt_int(best))).font(semi(18.0)).color(TEXT)).wrap_mode(egui::TextWrapMode::Extend))
                .on_hover_text(format!("{week_tip}\n{}", outlier_rule()));
            ui.label(RichText::new(if buying { tr!("Höchster, 7 Tage") } else { tr!("Niedrigster, 7 Tage") }).font(reg(10.5)).color(MUTED));
            ui.add_space(6.0);
            let count = |n: u32| if n == 1 { trf!("{} Preis", fmt_int(n as u64)) } else { trf!("{} Preise", fmt_int(n as u64)) };
            egui::Grid::new(ui.id().with(buying)).num_columns(2).spacing(Vec2::new(10.0, 3.0)).show(ui, |ui| {
                let row = |ui: &mut egui::Ui, name: &str, value: String, more: String| {
                    ui.label(RichText::new(name).font(reg(11.5)).color(MUTED));
                    let mut job = egui::text::LayoutJob::default();
                    job.append(&value, 0.0, egui::TextFormat { font_id: reg(11.5), color: TEXT, ..Default::default() });
                    if !more.is_empty() {
                        job.append(&format!("  {more}"), 0.0, egui::TextFormat { font_id: reg(11.5), color: MUTED, ..Default::default() });
                    }
                    let r = ui.add(egui::Label::new(job).wrap());
                    ui.end_row();
                    r
                };
                match &k.day {
                    Some(day) => {
                        let best = if buying { day.max } else { day.min };
                        let day_tip = if buying {
                            trf!("Höchster Ankaufspreis der letzten 24 Stunden; Median {} z, {} bis {} z.", fmt_int(day.median), fmt_int(day.min), fmt_int(day.max))
                        } else {
                            trf!("Niedrigster Preis der letzten 24 Stunden; Median {} z, {} bis {} z.", fmt_int(day.median), fmt_int(day.min), fmt_int(day.max))
                        };
                        row(ui, tr!("24 Std."), format!("{} z", fmt_int(best)), count(day.count)).on_hover_text(format!("{day_tip}\n{}\n{}", median_rule(), outlier_rule()));
                    }
                    None => {
                        row(ui, tr!("24 Std."), "–".into(), tr!("keine Preise").into());
                    }
                }
                row(ui, tr!("7 Tage"), count(week.count), String::new()).on_hover_text(tr!("So oft wurde das Item in den letzten 7 Tagen mit Preis gesehen, von allen Grindwatch-Nutzern zusammen. Gezählt werden alle, auch Ausreißer."));
                row(ui, tr!("Median"), format!("{} z", fmt_int(week.median)), String::new()).on_hover_text(format!("{}\n{}", trf!("Median der letzten 7 Tage aus {}.", count(week.count)), median_rule()));
                if week.min != week.max {
                    row(ui, tr!("Spanne"), format!("{} – {} z", fmt_int(week.min), fmt_int(week.max)), String::new())
                        .on_hover_text(format!("{}\n{}", tr!("Niedrigster und höchster Preis der letzten 7 Tage."), outlier_rule()));
                }
                if let Some(t) = k.last_seen {
                    row(ui, tr!("Zuletzt"), ago(t), String::new());
                }
            });
        });
    }

    /// Daily medians of both kinds as lines over the last 30 days; the day under the pointer is
    /// spelled out at the top.
    fn history_chart(ui: &mut egui::Ui, days: &[HistoryDay]) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 150.0), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(8), BG);
        let today = market::day_of(chrono::Utc::now().timestamp());
        let first = today - 29;
        let pts = |vending: bool| -> Vec<(i64, u64, u32)> {
            days.iter()
                .filter_map(|d| {
                    let n = day_number(&d.date)?;
                    let s = if vending { d.vending.as_ref() } else { d.buying.as_ref() }?;
                    (n >= first).then_some((n, s.median, s.count))
                })
                .collect()
        };
        let (vend, buy) = (pts(true), pts(false));
        if vend.is_empty() && buy.is_empty() {
            p.text(rect.center(), Align2::CENTER_CENTER, tr!("Noch kein Verlauf"), reg(12.0), MUTED);
            return;
        }
        let all: Vec<u64> = vend.iter().chain(buy.iter()).map(|x| x.1).collect();
        let (lo, hi) = (*all.iter().min().unwrap() as f64, *all.iter().max().unwrap() as f64);
        let pad = ((hi - lo) * 0.12).max(hi * 0.05).max(1.0);
        let (lo, hi) = ((lo - pad).max(0.0), hi + pad);
        // The prices at the lines, top, middle and bottom: the plot starts right of the widest.
        let marks = [hi, (hi + lo) / 2.0, lo];
        let label_w = marks.iter().map(|v| p.layout_no_wrap(zeny_short(*v), reg(10.0), MUTED).size().x).fold(0.0, f32::max);
        let plot = Rect::from_min_max(rect.min + Vec2::new(label_w + 18.0, 22.0), rect.max - Vec2::new(12.0, 22.0));
        let x_of = |n: i64| plot.left() + (n - first) as f32 / 29.0 * plot.width();
        let y_of = |v: u64| plot.bottom() - ((v as f64 - lo) / (hi - lo)) as f32 * plot.height();
        for (k, v) in marks.iter().enumerate() {
            let y = plot.bottom() - ((v - lo) / (hi - lo)) as f32 * plot.height();
            let line = if k == 1 { LINE.gamma_multiply(0.6) } else { LINE };
            p.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], Stroke::new(1.0, line));
            p.text(Pos2::new(plot.left() - 8.0, y), Align2::RIGHT_CENTER, zeny_short(*v), reg(10.0), MUTED);
        }
        // A date every week back from today, and the first day.
        let date = |n: i64| short_date(&market::day_date(n));
        for n in [first, today - 21, today - 14, today - 7, today] {
            let x = x_of(n);
            let align = if n == first {
                Align2::LEFT_CENTER
            } else if n == today {
                Align2::RIGHT_CENTER
            } else {
                Align2::CENTER_CENTER
            };
            if n != first && n != today {
                p.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], Stroke::new(1.0, LINE.gamma_multiply(0.45)));
            }
            p.text(Pos2::new(x, rect.bottom() - 10.0), align, date(n), reg(10.0), MUTED);
        }
        for (series, color) in [(&buy, JOB), (&vend, BASE)] {
            let line: Vec<Pos2> = series.iter().map(|(n, v, _)| Pos2::new(x_of(*n), y_of(*v))).collect();
            if line.len() >= 2 {
                p.add(egui::Shape::line(line.clone(), Stroke::new(1.8, color)));
            }
            for q in line {
                p.circle_filled(q, 2.6, color);
            }
        }
        if let Some(pos) = resp.hover_pos().filter(|pos| plot.expand(6.0).contains(*pos)) {
            let n = (first + (((pos.x - plot.left()) / plot.width()) * 29.0).round() as i64).clamp(first, today);
            p.line_segment([Pos2::new(x_of(n), plot.top()), Pos2::new(x_of(n), plot.bottom())], Stroke::new(1.0, MUTED));
            let part = |s: &[(i64, u64, u32)], word: &str| s.iter().find(|x| x.0 == n).map(|x| format!("{} {} ({})", word, zeny_short(x.1 as f64), x.2));
            let text = [part(&vend, tr!("Angebote")), part(&buy, tr!("Ankauf"))].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            let text = if text.is_empty() { trf!("{}: keine Preise", date(n)) } else { format!("{}: {}", date(n), text) };
            p.text(Pos2::new(rect.right() - 8.0, rect.top() + 10.0), Align2::RIGHT_CENTER, text, reg(11.0), TEXT);
        }
    }

    /// Only on the PC that is the market server, and only while something is in the way of the
    /// others reaching it.
    fn server_notice(ui: &mut egui::Ui, st: &MarketState) {
        if let (ServerStatus::Running { .. }, FunnelState::Public(url)) = (&st.server, &st.funnel) {
            if let Some((title, body)) = outage_text(url, &st.funnel_reach) {
                ui.add_space(12.0);
                Self::notice(ui, &title, &body, BAD);
                ui.add_space(4.0);
                if ui.button(RichText::new(tr!("Jetzt neu einrichten")).font(reg(12.0))).clicked() {
                    market::retry_funnel();
                }
            }
            return;
        }
        let (title, body) = match (&st.server, &st.funnel) {
            (ServerStatus::Failed(e), _) => (tr!("Marktserver startet nicht"), e.clone()),
            (ServerStatus::Running { .. }, FunnelState::NotInstalled) => {
                (tr!("Marktserver nur auf diesem PC"), tr!("Für alle erreichbar wird er mit Tailscale (kostenlos, tailscale.com). Danach Grindwatch neu starten.").to_string())
            }
            (ServerStatus::Running { .. }, FunnelState::NotConnected) => {
                (tr!("Marktserver nur auf diesem PC"), tr!("Tailscale ist nicht angemeldet oder nicht verbunden. Sobald es verbunden ist, auf „Erneut versuchen“ klicken.").to_string())
            }
            (ServerStatus::Running { .. }, FunnelState::NeedsApproval(_)) => {
                (tr!("Ein Klick fehlt noch"), tr!("Funnel einmal in deinem Tailscale-Konto erlauben. Danach ist der Server von selbst für alle erreichbar.").to_string())
            }
            (ServerStatus::Running { .. }, FunnelState::Failed(e)) => (tr!("Marktserver nur auf diesem PC"), format!("Tailscale Funnel: {}", e)),
            _ => return,
        };
        ui.add_space(12.0);
        Self::notice(ui, title, &body, WARN);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if let FunnelState::NeedsApproval(link) = &st.funnel {
                ui.hyperlink_to(RichText::new(tr!("Funnel erlauben")).font(reg(12.5)), link);
                ui.add_space(8.0);
            }
            if matches!(st.server, ServerStatus::Running { .. }) && ui.button(RichText::new(tr!("Erneut versuchen")).font(reg(12.0))).clicked() {
                market::retry_funnel();
            }
        });
    }

    /// On the PC with the market server: every player's tracker heard of in the week, the latest
    /// first, with its version, whether automatic updates are on and what it sent in the last 24
    /// hours. A tracker on an old version, or one that sends no store rows, shows here.
    fn player_trackers(ui: &mut egui::Ui, st: &MarketState) {
        if st.installs.is_empty() {
            return;
        }
        let current = env!("CARGO_PKG_VERSION");
        ui.add_space(14.0);
        egui::CollapsingHeader::new(RichText::new(trf!("Tracker der Spieler ({})", st.installs.len())).font(semi(13.5)).color(TEXT))
            .id_salt("player_trackers")
            .default_open(true)
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(tr!("Jede Installation, von der dieser Server in den letzten 7 Tagen gehört hat. Version und Auto-Update sagt der Tracker selbst (ab 1.3.109), die Zahlen zählen, was in den letzten 24 Stunden ankam."))
                            .font(reg(11.5))
                            .color(MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                for r in &st.installs {
                    let own = r.install == st.cfg.install_id;
                    egui::Frame::NONE.fill(SURFACE).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let short = &r.install[..8.min(r.install.len())];
                            let who = match (own, r.chars.is_empty()) {
                                (true, _) => tr!("Dieser PC").to_string(),
                                (false, true) => trf!("Installation {}", short),
                                (false, false) => r.chars.join(", "),
                            };
                            ui.label(RichText::new(who).font(semi(12.5)).color(TEXT)).on_hover_text(trf!("Installation {}", r.install));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let (auto, auto_color, auto_tip) = match r.auto {
                                    Some(true) => (tr!("Auto-Update an"), GOOD, tr!("Der Tracker installiert neue Versionen selbst.")),
                                    Some(false) => (tr!("Auto-Update aus"), MUTED, tr!("Neue Versionen nur mit Klick des Spielers.")),
                                    None => (tr!("Auto-Update ?"), MUTED, tr!("Dieser Tracker sagt es nicht (vor 1.3.109).")),
                                };
                                ui.label(RichText::new(auto).font(reg(11.5)).color(auto_color)).on_hover_text(auto_tip);
                                ui.add_space(8.0);
                                let (version, color, tip) = match r.version.as_str() {
                                    "" => ("v?".to_string(), MUTED, tr!("Dieser Tracker hat seine Version nie genannt.").to_string()),
                                    v if grindwatch::update::Version::parse(v).is_some_and(|v| v.banned()) => (
                                        trf!("v{} gesperrt", v),
                                        BAD,
                                        trf!("Diese Version hängt beim Start und ist gesperrt. Der Tracker braucht v{}: von selbst mit Auto-Update, sonst mit Klick des Spielers.", current),
                                    ),
                                    v if v == current => (format!("v{v}"), GOOD, tr!("Die neueste Version.").to_string()),
                                    v => (format!("v{v}"), WARN, trf!("Nicht die neueste (v{}).", current)),
                                };
                                ui.label(RichText::new(version).font(semi(11.5)).color(color)).on_hover_text(tip);
                            });
                        });
                        let sent = trf!(
                            "zuletzt {} · Läden {} · Shop-Suche {} · Map-Stücke {}",
                            ago(r.last_seen),
                            fmt_int(r.stores_day),
                            fmt_int(r.search_day),
                            fmt_int(r.pieces_day)
                        );
                        ui.label(RichText::new(sent).font(reg(11.5)).color(MUTED)).on_hover_text(trf!("Zuerst gehört: {}, zuletzt: {}", seen_when(r.first_seen), seen_when(r.last_seen)));
                    });
                    ui.add_space(4.0);
                }
            });
    }

    /// On the PC with the market server: the sites the market goes to (`markt-weitergabe.json`,
    /// see `partnerfeed`), each with how it goes, a switch and its key to hand over. Nothing
    /// while no site is set up.
    fn partner_feed(ui: &mut egui::Ui, st: &MarketState) {
        if st.partners.is_empty() {
            return;
        }
        ui.add_space(14.0);
        egui::CollapsingHeader::new(RichText::new(format!("Weitergabe an andere Seiten ({})", st.partners.len())).font(semi(13.5)).color(TEXT))
            .id_salt("partner_feed")
            .default_open(true)
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new("Jedes Angebot, das hier ankommt, geht sofort an diese Seiten, signiert mit dem Schlüssel der Seite. Wer gelesen und gesendet hat, geht nicht mit. Ist eine Seite nicht erreichbar, geht nichts verloren: Sie bekommt alles, sobald sie wieder antwortet.")
                            .font(reg(11.5))
                            .color(MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                for p in &st.partners {
                    egui::Frame::NONE.fill(SURFACE).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&p.name).font(semi(12.5)).color(TEXT)).on_hover_text(&p.url);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let (word, color) = match (p.on, &p.problem, &p.error) {
                                    (false, _, _) => ("Aus", MUTED),
                                    (true, Some(_), _) => ("Einrichtung fehlt", BAD),
                                    (true, None, Some(_)) => ("Gestört", BAD),
                                    (true, None, None) if p.last_ok.is_none() => ("Wartet auf Antwort", WARN),
                                    (true, None, None) => ("Verbunden", GOOD),
                                };
                                Self::status_chip(ui, word, color);
                            });
                        });
                        let line = match (&p.problem, &p.error, p.last_ok) {
                            (Some(why), _, _) => format!("{why}. In {} neben der Datenbank einstellen.", grindwatch::partnerfeed::FILE),
                            (None, Some(why), _) => format!(
                                "{why}. Gestört seit {}, nächster Versuch {}. {} Änderungen warten.",
                                p.failing_since.map_or_else(|| "–".into(), seen_when),
                                p.next_try.map_or_else(|| "gleich".into(), seen_when),
                                fmt_int(p.waiting)
                            ),
                            (None, None, Some(at)) => format!("Zuletzt angenommen {} · {} Angebote insgesamt · {} warten", ago(at), fmt_int(p.sent), fmt_int(p.waiting)),
                            (None, None, None) => format!("Noch nichts angenommen · {} Änderungen warten", fmt_int(p.waiting)),
                        };
                        let color = if p.on && (p.problem.is_some() || p.error.is_some()) { BAD } else { MUTED };
                        ui.add(egui::Label::new(RichText::new(line).font(reg(11.5)).color(color)).wrap());
                        ui.horizontal(|ui| {
                            let mut on = p.on;
                            if ui.checkbox(&mut on, RichText::new("Senden").font(reg(12.0)).color(TEXT)).on_hover_text("Aus: nichts geht an diese Seite. Beim Einschalten bekommt sie alles, was seitdem dazukam.").changed() {
                                market::switch_partner(&p.name, on);
                            }
                            ui.add_space(8.0);
                            let copied_id = egui::Id::new(("partner_key_copied", &p.name));
                            let copied = ui.data(|d| d.get_temp::<Instant>(copied_id)).is_some_and(|t| t.elapsed() < Duration::from_secs(3));
                            let label = if copied { "Schlüssel kopiert" } else { "Schlüssel kopieren" };
                            let tip = "Kopiert den Schlüssel dieser Seite. Nur der Seite selbst geben, auf einem sicheren Weg: Sie trägt ihn bei sich ein und prüft damit, dass jede Sendung von hier kommt. Der Schlüssel selbst geht nie mit.";
                            if ui.button(RichText::new(label).font(reg(12.0))).on_hover_text(tip).clicked() {
                                if let Some(secret) = market::partner_secret(&p.name) {
                                    ui.ctx().copy_text(secret);
                                    ui.data_mut(|d| d.insert_temp(copied_id, Instant::now()));
                                    ui.ctx().request_repaint_after(Duration::from_secs(3));
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            });
    }

    /// One quiet line about sharing: the shops opened in the game always go to the market.
    fn share_footer(ui: &mut egui::Ui) {
        ui.label(RichText::new(tr!("Shops, die du im Spiel öffnest, teilt Grindwatch automatisch.")).font(reg(11.0)).color(MUTED)).on_hover_text(share_note());
    }
}

/// The offscreen drawing of the tests, for the other pages' tests (the MVP sign).
#[cfg(test)]
pub(in crate::ui) use tests::draw_offscreen;

#[cfg(test)]
mod tests {
    use super::*;

    /// A page drawn without a window, for looking at its layout: the app's look and fonts, its
    /// shapes cut into triangles by egui and filled here by hand (textures sampled between their
    /// pixels, colours premultiplied as egui gives them), on the page's ground. `frames` passes
    /// let the layout settle; the picture ends under what was drawn.
    pub(in crate::ui) fn draw_offscreen(width: f32, frames: usize, mut paint: impl FnMut(&mut egui::Ui)) -> grindwatch::imageops::Rgba {
        type Texture = (usize, usize, Vec<Color32>);
        let ctx = egui::Context::default();
        super::super::set_app_look(&ctx);
        let size = Vec2::new(width, 4000.0);
        let mut textures: std::collections::HashMap<egui::TextureId, Texture> = std::collections::HashMap::new();
        let mut last = None;
        let mut bottom = 0.0f32;
        for _ in 0..frames {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin::same(12)).show(ui, |ui| paint(ui));
                bottom = ui.min_rect().bottom();
            });
            for (id, delta) in std::mem::take(&mut out.textures_delta.set).into_iter().flat_map(|(id, ds)| ds.into_iter().map(move |d| (id, d))) {
                let egui::ImageData::Color(img) = &delta.image;
                let [w, h] = img.size;
                match delta.pos {
                    None => {
                        textures.insert(id, (w, h, img.pixels.clone()));
                    }
                    Some([x0, y0]) => {
                        let t = textures.get_mut(&id).expect("a texture patched before it was set");
                        for y in 0..h {
                            for x in 0..w {
                                t.2[(y0 + y) * t.0 + x0 + x] = img.pixels[y * w + x];
                            }
                        }
                    }
                }
            }
            out.textures_delta.free.clear();
            last = Some(out);
        }
        let out = last.expect("one frame at least");
        let ppp = out.pixels_per_point;
        let (w, h) = ((width * ppp) as usize, ((bottom + 12.0).min(size.y) * ppp) as usize);
        let f = |c: Color32| [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, c.a() as f32 / 255.0];
        let mut px = vec![f(BG); w * h];
        let sample = |t: &Texture, uv: Pos2| -> [f32; 4] {
            let (fx, fy) = (uv.x * t.0 as f32 - 0.5, uv.y * t.1 as f32 - 0.5);
            let (x0, y0) = (fx.floor(), fy.floor());
            let (ax, ay) = (fx - x0, fy - y0);
            let at = |x: f32, y: f32| f(t.2[(y.clamp(0.0, t.1 as f32 - 1.0) as usize) * t.0 + x.clamp(0.0, t.0 as f32 - 1.0) as usize]);
            let (a, b, c, d) = (at(x0, y0), at(x0 + 1.0, y0), at(x0, y0 + 1.0), at(x0 + 1.0, y0 + 1.0));
            std::array::from_fn(|i| (a[i] * (1.0 - ax) + b[i] * ax) * (1.0 - ay) + (c[i] * (1.0 - ax) + d[i] * ax) * ay)
        };
        for prim in ctx.tessellate(out.shapes, ppp) {
            let egui::epaint::Primitive::Mesh(mesh) = prim.primitive else { continue };
            let Some(tex) = textures.get(&mesh.texture_id) else { continue };
            let clip = prim.clip_rect;
            let (cx0, cy0) = ((clip.min.x * ppp).max(0.0) as usize, (clip.min.y * ppp).max(0.0) as usize);
            let (cx1, cy1) = (((clip.max.x * ppp).ceil().max(0.0) as usize).min(w), ((clip.max.y * ppp).ceil().max(0.0) as usize).min(h));
            for tri in mesh.indices.chunks_exact(3) {
                let v: Vec<&egui::epaint::Vertex> = tri.iter().map(|&i| &mesh.vertices[i as usize]).collect();
                let p: Vec<Pos2> = v.iter().map(|v| (v.pos.to_vec2() * ppp).to_pos2()).collect();
                let edge = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
                let area = edge(p[0], p[1], p[2]);
                if area.abs() < 1e-6 {
                    continue;
                }
                let x0 = (p.iter().map(|q| q.x).fold(f32::MAX, f32::min).floor().max(0.0) as usize).max(cx0);
                let y0 = (p.iter().map(|q| q.y).fold(f32::MAX, f32::min).floor().max(0.0) as usize).max(cy0);
                let x1 = (p.iter().map(|q| q.x).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(cx1);
                let y1 = (p.iter().map(|q| q.y).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(cy1);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let c = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                        let (b0, b1) = (edge(p[1], p[2], c) / area, edge(p[2], p[0], c) / area);
                        let b2 = 1.0 - b0 - b1;
                        if b0 < -1e-4 || b1 < -1e-4 || b2 < -1e-4 {
                            continue;
                        }
                        let uv = Pos2::new(v[0].uv.x * b0 + v[1].uv.x * b1 + v[2].uv.x * b2, v[0].uv.y * b0 + v[1].uv.y * b1 + v[2].uv.y * b2);
                        let (c0, c1, c2) = (f(v[0].color), f(v[1].color), f(v[2].color));
                        let t = sample(tex, uv);
                        let src: [f32; 4] = std::array::from_fn(|i| t[i] * (c0[i] * b0 + c1[i] * b1 + c2[i] * b2));
                        let dst = &mut px[y * w + x];
                        for i in 0..4 {
                            dst[i] = src[i] + dst[i] * (1.0 - src[3]);
                        }
                    }
                }
            }
        }
        let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        let data = px.iter().flat_map(|p| [byte(p[0]), byte(p[1]), byte(p[2]), 255]).collect();
        grindwatch::imageops::Rgba { w: w as u32, h: h as u32, data }
    }

    /// The players' trackers on the server's market page, saved as a picture beside the item's
    /// (`GRINDWATCH_UI_SHOT=<file.png>` gives `<file>.tracker.png`): a current one with automatic
    /// updates, an old one, one that never named itself, and this PC.
    #[test]
    fn player_trackers_picture() {
        let now = chrono::Utc::now().timestamp();
        let row = |install: &str, version: &str, auto: Option<bool>, ago: i64, stores: u64, search: u64, pieces: u64, chars: &[&str]| grindwatch::market_server::InstallRow {
            install: install.into(),
            version: version.into(),
            auto,
            first_seen: now - 86_400,
            last_seen: now - ago,
            stores_day: stores,
            search_day: search,
            pieces_day: pieces,
            chars: chars.iter().map(|c| c.to_string()).collect(),
        };
        let mut st = MarketState::default();
        st.cfg.install_id = "2389f8caaa3bd90358ce53f0e42b3dbb".into();
        st.installs = vec![
            row("3e6f8a44c3a7bfa525f2836a465da94b", env!("CARGO_PKG_VERSION"), Some(true), 40, 22, 0, 3, &["Swallnetic"]),
            row("2389f8caaa3bd90358ce53f0e42b3dbb", env!("CARGO_PKG_VERSION"), Some(false), 60, 151, 20, 55, &["-Sandra-", "Knechtus_Maximus"]),
            row("b382af6668ba9c4b01d2e5ae0f295c61", "1.3.105", Some(false), 900, 0, 0, 10, &[]),
            row("c13bad05b631a2e4f0d9e8c7b6a59483", "1.3.109", Some(true), 300, 0, 0, 0, &["Swallnetic"]),
            row("f9689651c19e0efe783098cb9d80713d", "", None, 7_200, 0, 0, 12, &[]),
        ];
        let img = draw_offscreen(560.0, 3, |ui| App::player_trackers(ui, &st));
        if let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") {
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("tracker.png"), &img).unwrap();
        }
        assert!(img.h > 150, "four trackers drawn: {} px", img.h);
    }

    /// The sites the market goes to, on the server's PC (`GRINDWATCH_UI_SHOT=<file.png>` gives
    /// `<file>.weitergabe.png`): connected, failing with the site's own word for it, switched off,
    /// and one set up without https. Nothing while no site is set up.
    #[test]
    fn partner_feed_picture() {
        let now = chrono::Utc::now().timestamp();
        let site = |name: &str, on: bool| grindwatch::partnerfeed::Status { name: name.into(), url: format!("https://{name}/market-api/ingest.php"), on, ..Default::default() };
        let mut st = MarketState::default();
        assert_eq!(draw_offscreen(560.0, 3, |ui| App::partner_feed(ui, &st)).h, draw_offscreen(560.0, 3, |_| {}).h, "nothing without a site");
        st.partners = vec![
            grindwatch::partnerfeed::Status { sent: 4_211, last_ok: Some(now - 20), ..site("einh-guild.de", true) },
            grindwatch::partnerfeed::Status {
                error: Some("andere-seite.de antwortet 503 („ingest_not_configured“)".into()),
                failing_since: Some(now - 600),
                next_try: Some(now + 240),
                waiting: 4_211,
                ..site("andere-seite.de", true)
            },
            site("dritte-seite.de", false),
            grindwatch::partnerfeed::Status { problem: Some("Die Adresse muss mit https:// beginnen".into()), url: "http://vierte.de/x".into(), ..site("vierte.de", true) },
        ];
        let img = draw_offscreen(560.0, 3, |ui| App::partner_feed(ui, &st));
        if let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") {
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("weitergabe.png"), &img).unwrap();
        }
        assert!(img.h > 250, "four sites drawn: {} px", img.h);
    }

    /// A map of all players opened on the Zeny page: its numbers, the classes compared and every
    /// character behind them (`GRINDWATCH_UI_SHOT=<file.png>` gives `<file>.mapklassen.png`),
    /// and the same list as its tooltip, cut after `TIP_POINTS`.
    /// The maps count with the settings of the "Zeny" page: market prices off and Overcharge on
    /// make every item an NPC price +24 %, and the texts say so.
    #[test]
    fn map_prices_follow_the_zeny_page() {
        let i = grindwatch::mapshare::MapItem { item: "Elunium".into(), amount: 2, per_h: 1.0, npc: 1100, market: Some(100_000), zeny_per_h: 0.0 };
        let mut b = PriceBook { overcharge: true, use_market: false, ..Default::default() };
        let (p, _, tip) = item_price(&b, &i);
        assert_eq!(p, 1364);
        assert!(tip.contains("Overcharge") && tip.contains("zählt nicht"), "{tip}");
        assert_eq!(pricing_text(&b), "wie auf deiner Zeny-Seite eingestellt: NPC-Preis mit Overcharge (+24 %); „Marktpreise verwenden“ ist dort aus");
        let unseen = grindwatch::mapshare::MapItem { market: None, ..i.clone() };
        assert!(item_price(&b, &unseen).2.ends_with("am Markt noch nicht gesehen"));
        b.use_market = true;
        assert_eq!(item_price(&b, &i).0, 100_000);
        b.overcharge = false;
        assert_eq!(item_price(&b, &unseen).0, 1100);
        // The own price first, whatever the case of the name.
        b.custom.insert("elunium".into(), 90_000);
        assert_eq!(item_price(&b, &i).0, 90_000);
        assert_eq!(pricing_text(&b), "wie auf deiner Zeny-Seite eingestellt: dein eigener Preis, sonst Marktpreis (wo bekannt), sonst NPC-Preis");
        // The NPC value beside the Zeny/h only where it differs.
        assert!(!npc_differs(1_240_000.0, 1_240_001.0) && npc_differs(1_240_000.0, 1_000_000.0));
    }

    #[test]
    fn map_classes_picture() {
        use grindwatch::mapshare::CharPoint;
        let p = |level: u32, class: Option<&str>, zeny: Option<f64>, exp: Option<f64>, hours: f64, party: bool| CharPoint { level: Some(level), class: class.map(String::from), zeny_per_h: zeny, exp_per_h: exp, kills_per_h: None, hours, party };
        let points = vec![
            p(66, Some("Priest"), Some(1_480_000.0), Some(3_400_000.0), 12.5, false),
            p(64, Some("Sage"), Some(1_210_000.0), Some(2_900_000.0), 6.0, false),
            p(67, Some("Priest"), Some(990_000.0), Some(3_100_000.0), 3.2, false),
            p(61, Some("Monk"), Some(870_000.0), Some(1_800_000.0), 1.1, true),
            p(70, None, Some(640_000.0), None, 0.9, false),
            p(58, Some("Sage"), None, None, 0.1, false),
        ];
        let d = MapDetail { rank: MapRank { map: "Nordfeld Cave 2F".into(), chars: 6, players: 4, hours: 23.8, level: Some(65), zeny_market_per_h: Some(1_100_000.0), zeny_npc_per_h: Some(400_000.0), points: points.clone(), ..Default::default() },
            items: vec![
                grindwatch::mapshare::MapItem { item: "Elunium".into(), amount: 30, per_h: 1.3, npc: 1100, market: Some(100_000), zeny_per_h: 130_000.0 },
                grindwatch::mapshare::MapItem { item: "Jellopy".into(), amount: 3000, per_h: 126.0, npc: 3, market: None, zeny_per_h: 378.0 },
            ],
        };
        let img = draw_offscreen(560.0, 3, |ui| App::map_numbers(ui, &d, false, &PriceBook { use_market: true, ..Default::default() }));
        if let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") {
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(&path).with_extension("mapklassen.png"), &img).unwrap();
            // Market prices off, Overcharge on: as the server answers then (the numbers above stay
            // the picture's, only the texts and item prices follow the settings).
            let npc = draw_offscreen(560.0, 3, |ui| App::map_numbers(ui, &d, false, &PriceBook { overcharge: true, ..Default::default() }));
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("mapnpc.png"), &npc).unwrap();
        }
        let own = draw_offscreen(560.0, 3, |ui| App::map_numbers(ui, &d, true, &PriceBook { use_market: true, ..Default::default() }));
        assert!(img.h > own.h + 150, "classes and characters drawn: {} px, own view {} px", img.h, own.h);
        let many: Vec<CharPoint> = (0..20).map(|i| p(60 + i, Some("Priest"), Some(1e6 - i as f64 * 1e4), None, 1.0, false)).collect();
        let tip = draw_offscreen(420.0, 3, |ui| App::char_points(ui, &many, TIP_POINTS, "tip"));
        let all = draw_offscreen(420.0, 3, |ui| App::char_points(ui, &many, usize::MAX, "all"));
        assert!(tip.h + 100 < all.h, "the tooltip cut: {} px, all: {} px", tip.h, all.h);
    }

    /// The open item of the market page as the window shows it, saved as a picture
    /// (`GRINDWATCH_UI_SHOT=<file.png>`, with the game installed for the texts and pictures), for
    /// looking at its layout; skipped without. A ring with an offer from a vending window (its
    /// merchant), one of the Shop Search (its store's title), the piece card of the first, and a
    /// month of prices.
    #[test]
    fn a_forged_pieces_affixes_are_its_options() {
        // "+8 Selling`Man's Gladius" (17.10.2026): no slot for an enchantment, so the options of
        // its item window, and the Gladius's description; its rows record no slots.
        let affixes: Vec<String> = ["ATK +39", "ASPD +14% (After Attack Delay Reduction)", "MHP +352"].map(String::from).to_vec();
        assert_eq!(crafted_base("+8 Selling`Man's Gladius").as_deref(), Some("+8 Gladius"));
        assert_eq!(crafted_base("Sumosell's Embryo").as_deref(), Some("Embryo"));
        assert_eq!(options_apart("+8 Selling`Man's Gladius", &affixes, None), Some((affixes.iter().map(String::as_str).collect(), Vec::new())));
        // Any other piece without that record: not known which is which.
        assert_eq!(options_apart("+8 Gladius", &affixes, None), None);
        assert_eq!(crafted_base("Guard's Boots"), None, "an item of the game with a genitive");
        // Recorded: as recorded.
        let e = vec!["MHP +352".to_string()];
        assert_eq!(options_apart("+8 Gladius", &affixes, Some(&e)), Some((vec!["ATK +39", "ASPD +14% (After Attack Delay Reduction)"], vec!["MHP +352"])));
    }

    #[test]
    fn price_alarm_picture() {
        let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") else { return };
        use grindwatch::pricealarm::{Alarm, Hit};
        let alarm = |item: &str, max_price: u64, on: bool| Alarm { item: item.into(), max_price, on };
        // Not started: nothing saved, nothing asked.
        grindwatch::pricealarm::change(vec![alarm("Elunium", 5_000, true), alarm("Subjugation Team's Ring", 1_500_000, true), alarm("+7 Blade", 300_000, false)]);
        let now = chrono::Utc::now().timestamp();
        let offer = |item: &str, price: u64, merchant: &str, shop: &str, map: &str, pos: Option<(u16, u16)>, source: &str| Offer {
            item: item.into(), shop: shop.into(), merchant: merchant.into(), affixes: Vec::new(), enchants: None, slots: None, cards: Vec::new(), source: source.into(),
            kind: StoreKind::Vending, price, amount: Some(37), map: map.into(), pos, seen_at: now - 20, reader: String::new(), install: String::new(),
        };
        let hits = vec![
            Hit { id: 1, offer: offer("Elunium", 4_500, "MoneyInTheBank", "Elus und mehr", "prontera market street", Some((152, 87)), "") },
            Hit { id: 2, offer: Offer { affixes: vec!["AGI +1".into(), "Crit Lv.1".into()], amount: Some(1), ..offer("Subjugation Team's Ring", 1_200_000, "", "ALDI NORD", "", None, market::SEARCH) } },
        ];
        let st = MarketState::default();
        let mut m = MarketUi::default();
        let img = draw_offscreen(520.0, 3, |ui| pricealarm_ui::for_picture(ui, &mut m, &st, "elu", &hits));
        grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("alarm.png"), &img).unwrap();
        grindwatch::pricealarm::change(Vec::new());
    }

    #[test]
    fn market_detail_picture() {
        let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") else { return };
        const RING: &str = "Subjugation Team's Ring";
        let _ = grindwatch::itemdesc::all_descriptions(Duration::from_secs(30));
        let _ = grindwatch::itemicons::get_now(RING);
        let now = chrono::Utc::now().timestamp();
        let ring = |merchant: &str, shop: &str, price: u64, affixes: &[&str], source: &str, map: &str, ago: i64| Offer {
            item: String::new(),
            shop: shop.into(),
            merchant: merchant.into(),
            affixes: affixes.iter().map(|a| a.to_string()).collect(),
            enchants: None,
            slots: None,
            cards: Vec::new(),
            source: source.into(),
            kind: StoreKind::Vending,
            price,
            amount: Some(1),
            map: map.into(),
            pos: None,
            seen_at: now - ago,
            reader: String::new(),
            install: String::new(),
        };
        let offers = vec![
            // As the server's own page sees them: who sent each (a character, this PC's tracker).
            Offer { pos: Some((152, 87)), reader: "Jaypee".into(), install: "d1aa89c6".into(), ..ring("MoneyInTheBank", "", 2_500_000, &["AGI +1"], "", "prontera market street", 600) },
            ring("", "ALDI NORD", 2_999_999, &["MHP +100"], market::SEARCH, "", 1800),
            Offer { install: "2389f8ca".into(), ..ring("Eitr", "", 900_000, &["Crit Lv.1"], "", "prontera market street", 7200) },
            Offer { kind: StoreKind::Buying, amount: Some(3), ..ring("Hayz", "", 450_000, &[], "", "prontera market street", 20_000) },
        ];
        let stats = |median: u64, min: u64, max: u64, count: u32| market::Stats { median, min, max, count };
        let prices = market::PriceInfo {
            item: RING.into(),
            vending: market::KindStats { day: Some(stats(2_500_000, 900_000, 2_999_999, 3)), week: Some(stats(1_800_000, 900_000, 5_000_000, 14)), last_seen: Some(now - 600), last_price: Some(2_500_000) },
            buying: market::KindStats { day: None, week: Some(stats(450_000, 400_000, 500_000, 2)), last_seen: Some(now - 20_000), last_price: Some(450_000) },
        };
        let today = market::day_of(now);
        let history = (0..30)
            .map(|k| {
                let n = today - 29 + k;
                HistoryDay {
                    date: market::day_date(n),
                    vending: (k % 4 != 1).then(|| market::DayStat { median: 1_500_000 + (k as u64 * 37_000) % 900_000, count: 2 + (k % 5) as u32 }),
                    buying: (k % 6 == 0).then(|| market::DayStat { median: 400_000 + (k as u64 * 9_000) % 100_000, count: 1 }),
                }
            })
            .collect();
        let mut st = MarketState::default();
        st.cfg.install_id = "2389f8caaa3bd90358ce53f0e42b3dbb".into();
        st.detail.key = RING.into();
        st.detail.result = Some(Ok(ItemDetail { prices, history, offers: offers.clone() }));
        let mut m = MarketUi { selected: Some(market::Pick::item(RING)), detail_at: Some(Instant::now()), item_desc_open: true, piece: Some(offers[0].clone()), ..Default::default() };
        let img = draw_offscreen(560.0, 4, |ui| m.market_detail(ui, &st, &market::Pick::item(RING)));
        let path = std::path::PathBuf::from(path);
        grindwatch::imageops::save_png_rgba(&path, &img).unwrap();
        // The /navi command of the open piece just copied: "kopiert" in its row and its card.
        m.navi_copied = Some(("/navi prt_mk_g1 152/87".into(), Instant::now()));
        m.icons.clear();
        let img = draw_offscreen(560.0, 4, |ui| m.market_detail(ui, &st, &market::Pick::item(RING)));
        grindwatch::imageops::save_png_rgba(&path.with_extension("navi.png"), &img).unwrap();
        m.navi_copied = None;
        // The same, the cheapest first (the pictures loaded anew, as below).
        m.offer_sort = OfferSort::PriceUp;
        m.icons.clear();
        let img = draw_offscreen(560.0, 4, |ui| m.market_detail(ui, &st, &market::Pick::item(RING)));
        grindwatch::imageops::save_png_rgba(&path.with_extension("preis.png"), &img).unwrap();
        m.offer_sort = OfferSort::Newest;
        // Only the buying stores.
        m.kind_filter = Some(StoreKind::Buying);
        m.icons.clear();
        let img = draw_offscreen(560.0, 4, |ui| m.market_detail(ui, &st, &market::Pick::item(RING)));
        grindwatch::imageops::save_png_rgba(&path.with_extension("kauf.png"), &img).unwrap();
        m.kind_filter = None;
        // The search's list: the +9 armor with a Pupa Card, without card and options, and a piece
        // with options of its own, each its own entry with its own price, beside a material.
        const ARMOR: &str = "+9 Subjugation Team's Armor";
        // Each with the price of its last sighting beside the best of the 7 days.
        let hit = |item: &str, variant: bool, cards: &[&str], affixes: &[&str], price: u64, last: u64, count: u64, ago: i64| market::ItemHit {
            item: item.into(),
            count,
            last_seen: now - ago,
            price: Some(price),
            last_price: Some(last),
            variant,
            cards: cards.iter().map(|c| c.to_string()).collect(),
            affixes: affixes.iter().map(|a| a.to_string()).collect(),
            ..Default::default()
        };
        let hits = [
            hit(ARMOR, true, &["Pupa Card"], &[], 16_000_000, 18_500_000, 1, 300),
            hit(ARMOR, true, &[], &[], 9_500_000, 9_500_000, 2, 600),
            hit("Subjugation Team's Ring", true, &[], &["INT +1"], 990_000, 1_499_999, 1, 1200),
            hit("Elunium", false, &[], &[], 110_000, 130_000, 14, 60),
            // Seen last in a buying store, sold cheaper in the 7 days.
            market::ItemHit { last_buying: true, ..hit("Hydra Card", false, &[], &[], 349_000, 300_000, 15, 120) },
            // Nobody sells it, a buying store pays this much.
            market::ItemHit { buying: true, last_buying: true, ..hit("Oridecon", false, &[], &[], 90_000, 85_000, 3, 900) },
            // Seen last 9 days ago: no price of the 7 days.
            market::ItemHit { price: None, ..hit("Jur", false, &[], &[], 0, 3_000_000, 5, 9 * 86_400) },
            // From a server before 1.3.161: the best of the 7 days only.
            market::ItemHit { last_price: None, ..hit("Iron", false, &[], &[], 2_500, 0, 4, 1500) },
        ];
        let _ = grindwatch::itemicons::get_now(ARMOR);
        let mut list = MarketUi::default();
        let img = draw_offscreen(560.0, 4, |ui| {
            for h in &hits {
                list.hit_row(ui, h);
            }
        });
        grindwatch::imageops::save_png_rgba(&path.with_extension("suche.png"), &img).unwrap();
        // Narrow: the lines at the left end with "…" before the prices.
        list.icons.clear();
        let img = draw_offscreen(400.0, 4, |ui| {
            for h in &hits {
                list.hit_row(ui, h);
            }
        });
        grindwatch::imageops::save_png_rgba(&path.with_extension("suche-schmal.png"), &img).unwrap();
        // The list of every item, the cheapest first, with the chips to pick the order.
        list.list_sort = ListSort::PriceUp;
        list.icons.clear();
        let img = draw_offscreen(560.0, 4, |ui| list.hit_list(ui, &hits, false));
        grindwatch::imageops::save_png_rgba(&path.with_extension("liste-preis.png"), &img).unwrap();
        // The view "Nach Item" of a search for "nordfeld": one entry per item, each piece of gear
        // saying how many entries of "Alle Varianten" it holds; the refined ones apart.
        let _ = grindwatch::itemicons::get_now(SOLDIER);
        let grouped = [
            market::ItemHit { variant_count: Some(23), ..hit(SOLDIER, false, &[], &[], 120_000, 35_000_000, 40, 300) },
            market::ItemHit { variant_count: Some(4), ..hit("+7 Nordfeld Soldier's Armor", false, &[], &[], 6_500_000, 6_500_000, 4, 3_600) },
            market::ItemHit { variant_count: Some(1), ..hit("+9 Nordfeld Soldier's Armor", false, &[], &[], 43_999_999, 44_444_444, 3, 80_000) },
        ];
        let mut list = MarketUi { grouped: true, ..Default::default() };
        let img = draw_offscreen(560.0, 4, |ui| list.hit_list(ui, &grouped, true));
        grindwatch::imageops::save_png_rgba(&path.with_extension("nach-item.png"), &img).unwrap();
        list.icons.clear();
        let img = draw_offscreen(400.0, 4, |ui| list.hit_list(ui, &grouped, true));
        grindwatch::imageops::save_png_rgba(&path.with_extension("nach-item-schmal.png"), &img).unwrap();
        // The piece of a recorded item window (1015-1203086-w0_panel.png): a Nordfeld Soldier's
        // Armor with "MHP +313", "DEF +17" in the middle box and "MSP +25", its slots empty.
        const SOLDIER: &str = "Nordfeld Soldier's Armor";
        let _ = grindwatch::itemicons::get_now(SOLDIER);
        let soldier = Offer {
            affixes: vec!["MHP +313".into(), "DEF +17".into(), "MSP +25".into()],
            enchants: Some(Vec::new()),
            slots: Some(vec!["-".to_string(); 4]),
            ..ring("Seller_1", "", 399_999, &[], "", "prontera market street", 300)
        };
        let mut card = MarketUi::default();
        let img = draw_offscreen(560.0, 4, |ui| card.piece_card(ui, SOLDIER, &soldier, ""));
        grindwatch::imageops::save_png_rgba(&path.with_extension("stueck.png"), &img).unwrap();
        // The ring of another recorded window (1016-1016171-w0_panel.png): no option boxes, "INT
        // +1" in the fourth slot, the three before it empty.
        let int_ring = Offer {
            affixes: vec!["INT +1".into()],
            enchants: Some(vec!["INT +1".into()]),
            slots: Some(["-", "-", "-", "INT +1"].iter().map(|x| x.to_string()).collect()),
            ..ring("Seller_2", "", 990_000, &[], "", "prontera market street", 600)
        };
        let mut card = MarketUi::default();
        let img = draw_offscreen(560.0, 4, |ui| card.piece_card(ui, RING, &int_ring, ""));
        grindwatch::imageops::save_png_rgba(&path.with_extension("ring.png"), &img).unwrap();
        // And without a piece open: the item's own description at the top (the pictures are
        // the first drawing's textures, loaded anew).
        m.piece = None;
        m.icons.clear();
        let img = draw_offscreen(560.0, 4, |ui| m.market_detail(ui, &st, &market::Pick::item(RING)));
        grindwatch::imageops::save_png_rgba(&path.with_extension("beschreibung.png"), &img).unwrap();
    }

    fn offer(merchant: &str, price: u64, cards: &[&str], seen_at: i64) -> Offer {
        Offer {
            item: String::new(),
            shop: "Cheap Stuff".into(),
            merchant: merchant.into(),
            affixes: Vec::new(),
            enchants: None,
            slots: None,
            cards: cards.iter().map(|c| c.to_string()).collect(),
            source: String::new(),
            kind: StoreKind::Vending,
            price,
            amount: None,
            map: "prontera".into(),
            pos: None,
            seen_at,
            reader: String::new(),
            install: String::new(),
        }
    }

    #[test]
    fn the_open_piece_in_a_refreshed_list() {
        let offers = vec![offer("Merchant-Seller", 500, &[], 10), offer("Merchant-Seller", 900, &[], 10), offer("Merchant-Seller", 900, &["Hydra Card"], 10)];
        // Seen again later: the time moved, it is the same piece.
        assert_eq!(piece_at(&offer("Merchant-Seller", 900, &["Hydra Card"], 99), &offers), Some(2));
        assert_eq!(piece_at(&offer("Merchant-Seller", 900, &[], 99), &offers), Some(1));
        // From the search by options with other cards (a card word that fits several): the same
        // store and price.
        assert_eq!(piece_at(&offer("Merchant-Seller", 900, &["Poring Card"], 99), &offers), Some(1));
        assert_eq!(piece_at(&offer("Bandito", 900, &[], 10), &offers), None);
        assert_eq!(card_lines(&["Hydra Card".into(), "Poring Card".into(), "Hydra Card".into()]), ["2× Hydra Card", "Poring Card"]);
    }

    /// New prices of the open item on the server have it asked again at once, not after two
    /// minutes; prices of other items leave it be, and a store's rows coming in a few uploads ask
    /// once per `FRESH_GAP`.
    #[test]
    fn an_open_item_asks_again_when_its_prices_come_in() {
        let pick = market::Pick::item("Elunium");
        let opened = Instant::now() - Duration::from_secs(10);
        let mut m = MarketUi { selected: Some(pick.clone()), detail_at: Some(opened), ..Default::default() };
        let mut st = MarketState::default();
        let draw = |m: &mut MarketUi, st: &MarketState| {
            draw_offscreen(560.0, 1, |ui| m.market_detail(ui, st, &pick));
            m.detail_at
        };
        assert_eq!(draw(&mut m, &st), Some(opened), "asked when opened");
        st.stored(1, ["Oridecon".to_string()]);
        assert_eq!(draw(&mut m, &st), Some(opened), "another item");
        st.stored(1, ["Elunium".to_string()]);
        let asked = draw(&mut m, &st);
        assert!(asked > Some(opened));
        st.stored(1, ["Elunium".to_string()]);
        assert_eq!(draw(&mut m, &st), asked, "within FRESH_GAP");
        // Another item opened: what came before it counts as asked.
        let other = market::Pick::item("Oridecon");
        m.selected = Some(other.clone());
        m.detail_at = Some(opened);
        draw_offscreen(560.0, 1, |ui| m.market_detail(ui, &st, &other));
        assert_eq!(m.detail_at, Some(opened));
    }

    #[test]
    fn the_sender_is_the_reading_character_else_the_tracker() {
        let own = "2389f8caaa3bd90358ce53f0e42b3dbb";
        let from = |reader: &str, install: &str| offer_sender(&Offer { reader: reader.into(), install: install.into(), ..offer("Annex", 100, &[], 10) }, own).map(|s| s.0);
        assert_eq!(from("Mafioso", "2389f8ca").as_deref(), Some("Mafioso"));
        assert_eq!(from("Swallnetic", "3e6f8a44").as_deref(), Some("Swallnetic"));
        assert_eq!(from("", "2389f8ca").as_deref(), Some("deinem Tracker"));
        assert_eq!(from("", "d1aa89c6").as_deref(), Some("Tracker d1aa89c6"));
        // Any other market page: the server tells nobody else who sent it.
        assert_eq!(from("", ""), None);
    }

    #[test]
    fn offers_by_time_or_price() {
        let offers = vec![offer("Old", 500, &[], 10), offer("Dear", 900, &[], 30), offer("New", 500, &[], 40), offer("Cheap", 100, &[], 20)];
        let names = |by: OfferSort| sorted_offers(&offers, by).into_iter().map(|o| o.merchant).collect::<Vec<_>>();
        assert_eq!(names(OfferSort::Newest), ["New", "Dear", "Cheap", "Old"]);
        // The same price: the newest first.
        assert_eq!(names(OfferSort::PriceUp), ["Cheap", "New", "Old", "Dear"]);
        assert_eq!(names(OfferSort::PriceDown), ["Dear", "New", "Old", "Cheap"]);
    }

    #[test]
    fn the_views_of_the_list_are_asked_apart() {
        // An answer of "Alle Varianten" never stands in "Nach Item", nor the other way round.
        assert_ne!(market::search_key("arc", None, false), market::search_key("arc", None, true));
        assert_ne!(market::search_key("", Some(StoreKind::Buying), false), market::search_key("", Some(StoreKind::Buying), true));
        assert_eq!(market::search_key("arc", None, false), "arc", "as before");
    }

    #[test]
    fn item_list_by_time_or_price() {
        // From servers before 1.3.161: the best price of the 7 days only.
        let hit = |item: &str, price: Option<u64>, last_seen: i64| market::ItemHit { item: item.into(), count: 1, last_seen, price, ..Default::default() };
        // As the server ranked them for a search. "Gone up" sold for 50 z in the 7 days, but was
        // seen last at 1.000 z: the big price of its row.
        let gone_up = market::ItemHit { last_price: Some(1_000), ..hit("Gone up", Some(50), 15) };
        let hits = vec![hit("Best", Some(500), 10), hit("Unpriced", None, 50), hit("Dear", Some(900), 30), hit("New", Some(500), 40), hit("Cheap", Some(100), 20), gone_up];
        let names = |by: ListSort, search: bool| sorted_hits(&hits, by, search).into_iter().map(|h| h.item.as_str()).collect::<Vec<_>>();
        // The usual order: newest first without a search, the server's ranking with one.
        assert_eq!(names(ListSort::Usual, false), ["Unpriced", "New", "Dear", "Cheap", "Gone up", "Best"]);
        assert_eq!(names(ListSort::Usual, true), ["Best", "Unpriced", "Dear", "New", "Cheap", "Gone up"]);
        assert_eq!(names(ListSort::Newest, true), ["Unpriced", "New", "Dear", "Cheap", "Gone up", "Best"]);
        // By the price shown big: the same price newest first, no price last either way.
        assert_eq!(names(ListSort::PriceUp, true), ["Cheap", "New", "Best", "Dear", "Gone up", "Unpriced"]);
        assert_eq!(names(ListSort::PriceDown, false), ["Gone up", "Dear", "New", "Best", "Cheap", "Unpriced"]);
    }

    /// On the server's PC: whether players reach it, as the Funnel watch saw from outside, in the
    /// status and, while they do not, in a notice.
    #[test]
    fn the_server_says_whether_players_reach_it() {
        let url = "https://pc.tail1a2b3c.ts.net";
        let mut st = MarketState { server: ServerStatus::Running { addr: "127.0.0.1:8787".into(), stored: 12 }, funnel: FunnelState::Public(url.into()), ..Default::default() };
        // Not looked yet.
        assert_eq!((status(&st).0, status(&st).1), ("Server", GOOD));
        assert!(status(&st).2.ends_with("Für alle erreichbar unter https://pc.tail1a2b3c.ts.net."), "{}", status(&st).2);
        assert_eq!(outage_text(url, &st.funnel_reach), None);
        let now = chrono::Utc::now().timestamp();
        st.funnel_reach = Reach::Up { at: now, reached: 3, of: 3 };
        assert_eq!(status(&st).1, GOOD);
        assert!(status(&st).2.ends_with(&format!("Für alle unter {}: öffentlich erreichbar (geprüft {}).", url, funnel::hm(now))), "{}", status(&st).2);
        assert_eq!(outage_text(url, &st.funnel_reach), None);
        // Down since ten minutes, Funnel set up again a minute later.
        st.funnel_reach = Reach::Down { since: now - 600, why: "185.40.234.37: keine Verbindung".into(), healed: Some(now - 540) };
        assert_eq!(status(&st).1, BAD);
        let gone = format!("öffentlich gestört seit {}, Funnel um {} neu eingerichtet. Siehe unten.", funnel::hm(now - 600), funnel::hm(now - 540));
        assert!(status(&st).2.ends_with(&gone), "{}", status(&st).2);
        let (title, body) = outage_text(url, &st.funnel_reach).unwrap();
        assert_eq!(title, format!("Öffentlich gestört seit {}", funnel::hm(now - 600)));
        assert_eq!(
            body,
            format!(
                "Spieler erreichen den Marktserver über {} gerade nicht: keine Updates, keine Preise. Grindwatch hat Tailscale Funnel um {} neu eingerichtet und versucht es höchstens alle 10 Minuten wieder. Zuletzt von außen: 185.40.234.37: keine Verbindung. Was passiert ist, steht in funnel-verlauf.txt im Datenordner.",
                url,
                funnel::hm(now - 540)
            )
        );
        st.funnel_reach = Reach::Down { since: now - 30, why: "185.40.234.37: keine Antwort".into(), healed: None };
        assert!(outage_text(url, &st.funnel_reach).unwrap().1.contains("Grindwatch richtet Tailscale Funnel von selbst neu ein, wenn es so bleibt."));
    }

    /// The two lights in the header: only on the PC with the market server; downloads green while
    /// the watch reaches every ingress, yellow for some, red for none (the evening of 2026-10-17)
    /// or with the server down; the server red when it does not start.
    #[test]
    fn the_lights_of_the_server_pc() {
        let url = "https://pc.tail1a2b3c.ts.net";
        let now = chrono::Utc::now().timestamp();
        let mut st = MarketState { server: ServerStatus::Running { addr: "127.0.0.1:8787".into(), stored: 1234 }, funnel: FunnelState::Public(url.into()), ..Default::default() };
        st.cfg.install_id = "eigene".into();
        let row = |install: &str, last_seen: i64| grindwatch::market_server::InstallRow { install: install.into(), last_seen, ..Default::default() };
        st.installs = vec![row("eigene", now), row("a", now - 300), row("b", now - 3600)];
        assert_eq!(st.server_lights(), None, "players' trackers show none");
        st.cfg.server_on = true;
        let l = st.server_lights().unwrap();
        assert_eq!((l.heard.len(), l.last_heard), (2, Some(now - 300)), "the own tracker does not count");

        let (color, tip) = server_light(&l, now);
        assert_eq!(color, GOOD);
        assert!(tip.contains("1.234 Preise gespeichert") && tip.contains("in den letzten 15 Minuten gemeldet haben: 1 (der letzte vor 5 Min.)"), "{tip}");
        assert_eq!(download_light(&l).0, MUTED, "not looked from outside yet");

        let light = |reach: Reach| {
            let mut s = st.clone();
            s.funnel_reach = reach;
            download_light(&s.server_lights().unwrap())
        };
        let (color, tip) = light(Reach::Up { at: now, reached: 3, of: 3 });
        assert_eq!(color, GOOD);
        assert!(tip.contains("von außen erreichbar") && tip.contains("alle 3 Ingress-Adressen"), "{tip}");
        let (color, tip) = light(Reach::Up { at: now, reached: 1, of: 3 });
        assert_eq!(color, WARN);
        assert!(tip.contains("1 von 3"), "{tip}");
        let (color, tip) = light(Reach::Down { since: now - 600, why: "176.58.88.82: keine Verbindung".into(), healed: Some(now - 540) });
        assert_eq!(color, BAD);
        assert!(tip.contains(&format!("nicht erreichbar seit {}", funnel::hm(now - 600))) && tip.contains("176.58.88.82: keine Verbindung"), "{tip}");
        assert_eq!(light(Reach::Unknown { at: now, why: "öffentliches DNS nicht erreichbar".into() }).0, MUTED, "no look possible says nothing");

        // Funnel not set up, or the server down: no downloads either.
        st.funnel = FunnelState::NotConnected;
        assert_eq!(download_light(&st.server_lights().unwrap()).0, BAD);
        st.server = ServerStatus::Failed("Port 8787 belegt".into());
        let l = st.server_lights().unwrap();
        assert_eq!(download_light(&l).0, BAD);
        let (color, tip) = server_light(&l, now);
        assert_eq!(color, BAD);
        assert!(tip.contains("startet nicht (Port 8787 belegt)"), "{tip}");

        // As the header shows them, beside the market button (`GRINDWATCH_UI_SHOT=<file.png>`
        // gives `<file>.lampen.png`): green, yellow, red, grey.
        let img = draw_offscreen(240.0, 3, |ui| {
            for color in [GOOD, WARN, BAD, MUTED] {
                ui.horizontal(|ui| {
                    App::light(ui, LightGlyph::Download, color);
                    App::light(ui, LightGlyph::Server, color);
                    App::market_button(ui, false);
                });
            }
        });
        if let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") {
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("lampen.png"), &img).unwrap();
        }
        assert!(img.h > 4 * 28, "four rows drawn: {} px", img.h);
    }

    #[test]
    fn a_hit_of_the_shop_search_stands_where_the_map_would() {
        let mut o = offer("", 850_000, &[], 10);
        assert_eq!(offer_place(&o).as_deref(), Some("Prontera"));
        // Where the store was opened, after the map.
        let at = Offer { pos: Some((152, 87)), ..o.clone() };
        assert_eq!(offer_place(&at).as_deref(), Some("Prontera bei 152, 87"));
        assert!(with_pos_tip("Der Händler.", &at).ends_with(pos_tip()));
        assert_eq!(with_pos_tip("Der Händler.", &o), "Der Händler.");
        o.map.clear();
        assert_eq!(offer_place(&o), None);
        o.source = market::SEARCH.into();
        assert_eq!(offer_place(&o).as_deref(), Some("Shop-Suche"));
    }

    /// The /navi command goes where "bei x, y" stands, on the map's code, and nowhere else.
    #[test]
    fn navi_to_where_the_store_was_opened() {
        let o = Offer { map: "prontera market street".into(), ..offer("Seller_1", 850_000, &[], 10) };
        assert_eq!(offer_navi(&o), None);
        let at = Offer { pos: Some((152, 87)), ..o.clone() };
        assert_eq!(offer_navi(&at).as_deref(), Some("/navi prt_mk_g1 152/87"));
        // A hit of the Shop Search: its store stands elsewhere.
        assert_eq!(offer_navi(&Offer { source: market::SEARCH.into(), ..at.clone() }), None);
        assert_eq!(offer_navi(&Offer { map: String::new(), ..at.clone() }), None);
        // A field of twelve of that name: no code to go to.
        assert_eq!(offer_navi(&Offer { map: "prontera field".into(), ..at.clone() }), None);
        assert_eq!(offer_navi(&Offer { map: "Prontera Field (prt_fild08)".into(), ..at.clone() }).as_deref(), Some("/navi prt_fild08 152/87"));
        // "kopiert" for the command copied, a while.
        let mut m = MarketUi::default();
        assert!(!m.navi_just_copied("/navi prt_mk_g1 152/87"));
        m.navi_copied = Some(("/navi prt_mk_g1 152/87".into(), Instant::now()));
        assert!(m.navi_just_copied("/navi prt_mk_g1 152/87") && !m.navi_just_copied("/navi prt_mk_g1 150/90"));
        m.navi_copied = Some(("/navi prt_mk_g1 152/87".into(), Instant::now() - NAVI_COPIED_FOR));
        assert!(!m.navi_just_copied("/navi prt_mk_g1 152/87"));
    }

    /// The item's data lines of a description ("Type : Accessory") go into the table, with the
    /// value's colour; text that only has a colon in it stays text.
    #[test]
    fn data_lines_of_a_description() {
        let fact = |line: &str| desc_fact(&itemdesc::spans(line, None).0);
        assert_eq!(fact("Type : ^777777Accessory^000000"), Some(("Type".to_string(), vec![(Some([0x77, 0x77, 0x77]), "Accessory".to_string())])));
        assert_eq!(fact("Required Level : 60").map(|f| f.0), Some("Required Level".to_string()));
        assert_eq!(fact("Equippable by : All Jobs").map(|f| f.1.iter().map(|(_, t)| t.clone()).collect::<String>()), Some("All Jobs".to_string()));
        for text in ["Ratio: 1:2", "STR +2, INT +2.", "When equipped with the following items :", "For every 2 levels of Overcharge, ASPD increases : 1%."] {
            assert_eq!(fact(text), None, "{text}");
        }
    }

    /// With the game installed: every description of the client draws with the app's fonts (no
    /// sign falls back to the empty box), and the piece card's parts draw without trouble.
    #[test]
    fn descriptions_draw_with_the_app_fonts() {
        let Some(d) = grindwatch::itemicons::game_dirs().iter().find_map(|dir| itemdesc::Descriptions::read(dir)) else { return };
        let ctx = egui::Context::default();
        ctx.set_fonts(super::super::font_definitions());
        let mut missing = std::collections::BTreeSet::new();
        let mut height = 0.0;
        // No window takes the textures (the fonts' atlas): dropped on purpose.
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            // The check itself: a sign of the private plane is in none of the fonts. (The game's
            // "─", which `itemdesc` makes "-", has been in Segoe UI since 1.3.58.)
            assert!(!ui.painter().fonts_mut(|f| f.has_glyph(&reg(12.0), '\u{10fffd}')));
            for item in d.items() {
                for t in &item.texts {
                    for l in &t.lines {
                        for c in itemdesc::plain(l).chars() {
                            if !ui.painter().fonts_mut(|f| f.has_glyph(&reg(12.0), c)) {
                                missing.insert(c);
                            }
                        }
                    }
                }
            }
            for name in ["Hydra Card", "Fighting Spirit Lv.4", "Blade"] {
                let item = d.get(name).unwrap();
                let top = ui.cursor().top();
                App::desc_block(ui, &item.texts[0].lines);
                height += ui.cursor().top() - top;
            }
            App::chip(ui, "Hydra Card", CARD, true);
            App::rule(ui);
        });
        out.textures_delta.clear();
        assert!(missing.is_empty(), "ohne Zeichen in der Schrift: {:?}", missing);
        assert!(height > 100.0, "{}", height);
    }

    /// The release notes of 1.3.54 in the update panel, as they reached the players ("H├ñnger")
    /// and as the market server gives them now, next to lines of the Telegram "Verlauf" with
    /// their emoji and names in other scripts. The emoji from Segoe UI Emoji leave ink, and the
    /// variation selector after "⚖" takes no room (no empty box). `GRINDWATCH_UI_SHOT=<file.png>`
    /// saves the picture as `<file>.umlaute.png`.
    #[test]
    fn umlauts_emoji_and_names_draw() {
        let offered = "## Neu in 1.3.54\n\n- H\u{251c}\u{f1}nger: Ein stillstehendes Bild allein ist kein h\u{251c}\u{f1}ngender Client mehr. \"Client h\u{251c}\u{f1}ngt\" kommt jetzt nur noch, wenn Windows das Fenster zus\u{251c}\u{f1}tzlich als \"Keine R\u{251c}\u{255d}ckmeldung\" f\u{251c}\u{255d}hrt.\n";
        let now = grindwatch::textfile::unmangle(offered);
        assert!(now.contains("Hänger") && now.contains("Rückmeldung") && now.contains("führt"), "{now}");
        let history = [
            "⚖️ Holycashcow: Gewicht 50 % (2917/5800) · Inventar voll in etwa 2 h 28 min (gegen 21:59) · Northern Cave Lu",
            "🔌 ThisIsNuts!: Client reagiert nicht · Undersea Cave 1F · 18:58",
            "🧪 Fiese_Hexe: Pots reichen noch ~40 min · 🧺 Übergewicht · 🏹 Pfeile leer · 🗓️ Storage Plan",
        ];
        let names = "김민준 · สมชาย · Արմեն · გიორგი · Μαρία · Мария · Łukasz · Đorđe";
        let img = draw_offscreen(560.0, 3, |ui| {
            for (title, body) in [("Vorher (1.3.54 wie ausgeliefert)", offered), ("Jetzt (vom Marktserver)", now.as_str())] {
                egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(title).font(semi(15.0)).color(TEXT));
                    ui.push_id(title, |ui| super::super::update_ui::release_notes(ui, body));
                });
                ui.add_space(8.0);
            }
            for h in history {
                ui.add(egui::Label::new(RichText::new(h).font(reg(12.5)).color(TEXT)).wrap());
            }
            ui.add_space(6.0);
            ui.label(RichText::new(names).font(semi(13.0)).color(TEXT));
        });
        if let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") {
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("umlaute.png"), &img).unwrap();
        }
        // Ink of one sign: the pixels that differ from the page's ground.
        let ink = |s: &str| {
            let one = draw_offscreen(120.0, 2, |ui| {
                ui.label(RichText::new(s).font(reg(20.0)).color(TEXT));
            });
            one.data.chunks_exact(4).filter(|p| p[..3] != one.data[..3]).count()
        };
        for c in ["🧪", "🧺", "🏹", "🗓", "🔌", "김", "ส", "Ä"] {
            assert!(ink(c) > 20, "{c}: {}", ink(c));
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(super::super::font_definitions());
        let mut widths = (0.0, 0.0);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let w = |s: &str| ui.painter().layout_no_wrap(s.to_string(), reg(12.5), TEXT).size().x;
            widths = (w("⚖ Gewicht"), w("⚖\u{fe0f} Gewicht"));
        });
        out.textures_delta.clear();
        assert!((widths.0 - widths.1).abs() < 0.5, "{widths:?}");
    }

    /// The "Map gesamt" line of a row in the overview (kills, Zeny, DPS, chosen items): on the map
    /// the character farms, and on a short visit elsewhere, where the map the totals belong to follows them. Nothing without a
    /// stay. `GRINDWATCH_UI_SHOT=<file.png>` saves the picture as `<file>.mapgesamt.png`.
    #[test]
    fn map_total_line_draws() {
        use crate::engine::{CharView, StayView};
        use grindwatch::config::MapTotalShow;
        let items = vec![("Jellopy".to_string(), 300), ("Witch Starsand".to_string(), 57)];
        let stay = StayView { map: "Payon Cave 1F".into(), since: "14:05".into(), kills: 1234, kill_secs: 3600.0, zeny: 1_234_567, zeny_secs: 3600.0, items, dmg: 3_702_000, dmg_secs: 300.0, dps: Some(12_340.0), away: None };
        let here = CharView { name: "Sinx".into(), map: Some("Payon Cave 1F".into()), kills: Some(80), stay: Some(stay.clone()), ..Default::default() };
        let away = CharView { map: Some("Payon".into()), stay: Some(StayView { away: Some(200.0), ..stay.clone() }), ..here.clone() };
        let none = CharView { stay: None, ..here.clone() };
        let plain = MapTotalShow::default();
        let starsand = MapTotalShow { kills: false, zeny: true, dps: false, items: vec!["Witch Starsand".into()] };
        let img = draw_offscreen(420.0, 3, |ui| {
            super::super::stay_line(ui, &here, &plain);
            super::super::stay_line(ui, &away, &plain);
            super::super::stay_line(ui, &here, &starsand);
        });
        if let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") {
            grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path).with_extension("mapgesamt.png"), &img).unwrap();
        }
        let empty = draw_offscreen(420.0, 3, |ui| {
            super::super::stay_line(ui, &none, &plain);
        });
        assert!(img.h >= empty.h + 30, "{} {}", img.h, empty.h);
        let tip = super::super::stay_tip(&away, away.stay.as_ref().unwrap(), &plain);
        assert!(tip.starts_with("Auf Payon Cave 1F seit 14:05 Uhr") && tip.contains("Gerade auf Payon (seit 3 min weg)") && tip.contains("in 7 min neu"), "{tip}");
        // What shows follows the choice: plain = kills and Zeny; the Starsand choice = Zeny and the
        // item's amount with its rate (57 in one hour of farm time), not the kills.
        let texts = |show: &MapTotalShow| super::super::stay_parts(&here, &stay, show).into_iter().map(|(a, r)| format!("{a} {}", r.unwrap_or_default())).collect::<Vec<_>>();
        assert_eq!(texts(&plain), ["1.234 Kills 1.234/h", "1,23 Mio z 1,2M/h", "12,3k DPS "]);
        // The DPS: its calculation in the tooltip; without enough fighting no figure, the tooltip
        // says why.
        let tip = super::super::stay_tip(&here, &stay, &plain);
        assert!(tip.contains("
DPS: 3.702.000 Schaden in 5 min Kampf = 12,3k pro Sekunde."), "{tip}");
        let calm = StayView { dmg: 0, dmg_secs: 0.0, dps: None, ..stay.clone() };
        assert_eq!(texts(&plain).len(), 3);
        assert_eq!(super::super::stay_parts(&here, &calm, &plain).len(), 2);
        assert!(super::super::stay_tip(&here, &calm, &plain).contains("noch zu wenig Kampf auf der Map"));
        assert_eq!(texts(&starsand), ["1,23 Mio z 1,2M/h", "57 Witch Starsand 57/h"]);
        // An item chosen on another map shows 0 here; a rare one keeps a decimal per hour.
        let other = MapTotalShow { kills: false, zeny: false, dps: false, items: vec!["Elunium".into(), "Witch Starsand".into()] };
        assert_eq!(texts(&other), ["0 Elunium 0/h", "57 Witch Starsand 57/h"]);
        let few = StayView { items: vec![("Witch Starsand".into(), 3)], zeny_secs: 7200.0, ..stay.clone() };
        assert_eq!(super::super::stay_parts(&here, &few, &starsand)[1].1.as_deref(), Some("1,5/h"));
        let tip = super::super::stay_tip(&here, &stay, &starsand);
        assert!(tip.contains("\nWitch Starsand: 57 Witch Starsand in 1 Stunde = 57 pro Stunde."), "{tip}");
        // All off: the line stays (with its "Map gesamt" to choose again), plain with nothing
        // counted yet: no line.
        let off = MapTotalShow { kills: false, zeny: false, dps: false, items: vec![] };
        let blank = StayView { kills: 0, kill_secs: 0.0, zeny: 0, zeny_secs: 0.0, items: vec![], dmg: 0, dmg_secs: 0.0, dps: None, ..stay.clone() };
        let fresh = CharView { kills: None, stay: Some(blank), ..here.clone() };
        let with_off = draw_offscreen(420.0, 3, |ui| {
            super::super::stay_line(ui, &here, &off);
        });
        let fresh_plain = draw_offscreen(420.0, 3, |ui| {
            super::super::stay_line(ui, &fresh, &plain);
        });
        assert!(with_off.h >= empty.h + 10 && fresh_plain.h == empty.h, "{} {} {}", with_off.h, fresh_plain.h, empty.h);
    }

    /// The window's pages in one language, for a look at the layout with the translations:
    /// `GRINDWATCH_UI_SHOT=<file.png> GRINDWATCH_UI_LANG=fr cargo test --bin grindwatch
    /// window_picture` gives `<file>.fenster-fr.png` (overview, a character's page, the Telegram
    /// page). Only then the language of the whole test run is set, so run it alone.
    #[test]
    fn window_picture() {
        use crate::engine::{CharView, ClientState, PotItem, Shared, StayView, Tone, WeightSource};
        let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") else { return };
        let lang = std::env::var("GRINDWATCH_UI_LANG").unwrap_or_default();
        grindwatch::i18n::set_lang(grindwatch::i18n::Lang::from_code(&lang).unwrap_or(grindwatch::i18n::Lang::De));
        let notifier = grindwatch::telegram::Notifier::spawn_with(Default::default(), "http://127.0.0.1:9", "http://127.0.0.1:9", Box::new(|_| Ok(())));
        let mut app = App {
            shared: std::sync::Arc::new(std::sync::Mutex::new(Shared::new())),
            selected: None,
            tex: Default::default(),
            pot_tex: Default::default(),
            icon: None,
            banner: None,
            first: false,
            start_minimized: false,
            show_prices: false,
            price_edit: Default::default(),
            notifier,
            notify: None,
            tg_token: String::new(),
            tg_token_seen: String::new(),
            tg_show: false,
            wa_phone: String::new(),
            wa_key: String::new(),
            wa_seen: Default::default(),
            wa_show: false,
            capture: None,
            overlay: Default::default(),
            show_plan: false,
            zeny_reset_ask: None,
            show_market: false,
            market: Default::default(),
            map_reset_ask: None,
            char_reset_ask: None,
            session_reset_ask: false,
            name_remove_ask: None,
            update: super::super::update_ui::UpdateUi::offline(),
            background: Default::default(),
            lang: super::super::lang_ui::LangUi::new(),
            show_clips: false,
            clips: Default::default(),
            show_woe: false,
            show_mvp: false,
            woe: Default::default(),
        };
        let farmer = CharView {
            id: 1,
            name: "I-Farm-Everything".into(),
            state: ClientState::Live,
            level: Some(66),
            map: Some("Payon Cave 1F".into()),
            autohunt: Some(true),
            hunt: (Tone::Good, "läuft".into()),
            rate_from_chat: true,
            base_per_h: Some(1_649_200.0),
            exp_window: Some((412_300, 900.0)),
            base_frac: Some(266.0 / 421.0),
            eta_fill: "Füllung 266/421 px".into(),
            eta_fill_px: Some((266, 421)),
            eta_calc: Some((883_200.0, 2_400_000.0, 1_200_000.0)),
            eta_secs: Some(44.16 * 60.0),
            job_frac: Some(180.0 / 421.0),
            job_pct_per_h: Some(12.4),
            job_fill_px: Some((180, 421)),
            job_eta: Some((16_618.0, 16_549.0, 16_687.0)),
            active_secs: 2700.0,
            kills: Some(310),
            kills_per_h: Some(492.0),
            kill_window: Some((123, 900.0)),
            kills_total: 18_240,
            kills_total_secs: 40.0 * 3600.0,
            loot: vec![("Jellopy".into(), 30, 90), ("Elunium".into(), 2, 220_000)],
            loot_zeny: 220_090,
            zeny_per_h: Some(181_200.0),
            zeny_window: Some((45_300, 900.0)),
            zeny_secs: Some(2700.0),
            weight: Some((2_100, 5_500, 0.0)),
            weight_full: 0.68,
            weight_warn: 0.6,
            weight_soon: 0.5,
            weight_per_h: Some((410.0, WeightSource::Live)),
            weight_full_secs: Some((3_740.0 - 2_100.0) / 410.0 * 3600.0),
            pots_on: true,
            pots_active: true,
            pots: Some((649, Some(192.0), 0.0)),
            pot_items: vec![PotItem { sig: "b1".into(), name: Some("Blue Potion"), icon: None, count: Some(649), uses: 0, removed: false }],
            heal_on: true,
            heal: Some((88, Some(40.0), 0.0)),
            stay: Some(StayView { map: "Payon Cave 1F".into(), since: "14:05".into(), kills: 1234, kill_secs: 7800.0, zeny: 1_234_567, zeny_secs: 7600.0, items: vec![], dmg: 0, dmg_secs: 0.0, dps: None, away: None }),
            ..Default::default()
        };
        let unnamed = CharView { id: 2, name: crate::engine::UNNAMED.into(), state: ClientState::Live, hunt: (Tone::Warn, "Autohunt aus".into()), ..Default::default() };
        let views = vec![farmer.clone(), unnamed];
        let shot = |name: &str, img: &grindwatch::imageops::Rgba| {
            let file = std::path::PathBuf::from(&path).with_extension(format!("{name}-{}.png", grindwatch::i18n::lang().code()));
            grindwatch::imageops::save_png_rgba(&file, img).unwrap();
        };
        let img = draw_offscreen(900.0, 4, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| app.language_choice(ui));
            });
            app.overview(ui, &views);
        });
        shot("fenster", &img);
        // The picture the bot sends on "Status": the same overview, drawn on its own layer.
        let img = draw_offscreen(520.0 + 24.0, 4, |ui| {
            let (shapes, size) = app.overview_shapes(ui.ctx(), &views, "Status um 14:32");
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().rect_filled(rect, 0, BG);
            super::super::overlay::shot::replay(ui.ctx(), ui.layer_id(), &shapes, rect.min.to_vec2());
        });
        shot("statusbild", &img);
        // The circular arrow among the header buttons with its question open.
        app.session_reset_ask = true;
        let img = draw_offscreen(900.0, 4, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    app.language_choice(ui);
                    ui.add_space(4.0);
                    app.session_reset_button(ui);
                    App::zeny_bag(ui, false);
                    App::market_button(ui, false);
                });
            });
            app.session_reset_panel(ui);
        });
        assert!(app.session_reset_ask);
        shot("sitzung", &img);
        let img = draw_offscreen(900.0, 4, |ui| app.detail(ui, &farmer));
        shot("char", &img);
        let img = draw_offscreen(900.0, 4, |ui| app.notify_view(ui, &views, super::super::Channel::Telegram));
        shot("telegram", &img);
        let img = draw_offscreen(900.0, 4, |ui| app.plan_panel(ui));
        shot("plan", &img);
        // The footer with "Spenden" in the corner, and its window as it looks with a payment link.
        let img = draw_offscreen(900.0, 4, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("2 Clients").font(reg(11.5)).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| app.update_footer(ui));
            });
            ui.add_space(16.0);
            egui::Frame::window(ui.style()).show(ui, |ui| super::super::update_ui::donate_window_body(ui, "https://buy.stripe.com/beispiel", "DE00 0000 0000 0000 0000 00"));
        });
        shot("spenden", &img);
        // The "Map gesamt" line with Witch Starsand chosen, and its choice as the click opens it.
        let items = vec![("Jellopy".to_string(), 412), ("Witch Starsand".to_string(), 57), ("Elunium".to_string(), 2)];
        let stay = StayView { items, zeny_secs: 3600.0, ..farmer.stay.clone().unwrap() };
        let starsand = grindwatch::config::MapTotalShow { kills: true, zeny: false, dps: true, items: vec!["Witch Starsand".into()] };
        let row = CharView { stay: Some(stay.clone()), ..farmer.clone() };
        let img = draw_offscreen(520.0, 4, |ui| {
            let _ = super::super::stay_line(ui, &row, &starsand);
            ui.add_space(6.0);
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                let _ = super::super::map_total_menu(ui, &stay, &starsand);
            });
        });
        shot("mapgesamt-wahl", &img);
        // The market page's search for "nordfeld" in the view "Nach Item".
        let now = chrono::Utc::now().timestamp();
        let hit = |item: &str, variants: u64, count: u64, price: u64, last: u64, ago: i64| market::ItemHit { item: item.into(), count, last_seen: now - ago, price: Some(price), last_price: Some(last), variant_count: Some(variants), ..Default::default() };
        let mut st = MarketState::default();
        st.search.result = Some(Ok(vec![hit("Nordfeld Soldier's Armor", 23, 40, 120_000, 35_000_000, 300), hit("+7 Nordfeld Soldier's Armor", 4, 4, 6_500_000, 6_500_000, 3_600)]));
        app.market.query = "nordfeld".into();
        app.market.grouped = true;
        // With a client in the folder of GRINDWATCH_GRF: its short names beside the items, once
        // worked out, and the button for them.
        let _ = grindwatch::kurznamen_spiel::short_of("Fly Wing");
        let asked = Instant::now();
        while grindwatch::kurznamen_spiel::preview_pending() && asked.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let img = draw_offscreen(900.0, 4, |ui| app.market_search(ui, &st));
        shot("markt", &img);
        for w in [900.0, 420.0] {
            let img = draw_offscreen(w, 4, short_names_box);
            shot(&format!("kurznamen{w}"), &img);
        }
    }

    /// The explanations of a character's values as their tooltips show them (500 px wide), for a
    /// look at them: `GRINDWATCH_UI_SHOT=<png> cargo test --bin grindwatch explanations_picture`.
    #[test]
    fn explanations_picture() {
        use crate::engine::{CharView, ClientState, StayView, WeightSource};
        let Some(path) = std::env::var_os("GRINDWATCH_UI_SHOT") else { return };
        let c = CharView {
            name: "I-Farm-Everything".into(),
            state: ClientState::Live,
            level: Some(66),
            autohunt: Some(true),
            rate_from_chat: true,
            base_per_h: Some(1_649_200.0),
            exp_window: Some((412_300, 900.0)),
            base_frac: Some(266.0 / 421.0),
            eta_fill: "Füllung 266/421 px".into(),
            eta_fill_px: Some((266, 421)),
            eta_earlier: true,
            eta_calc: Some((883_200.0, 2_400_000.0, 1_200_000.0)),
            eta_secs: Some(44.16 * 60.0),
            eta_pace: "1,2 M EXP/h aus 45 min Jagdzeit dieser Sitzung (1,1 M) und 3,2 h frühere Jagd auf dieser Map (1,3 M, Lv. 66), diese zu 57 %".into(),
            job_frac: Some(180.0 / 421.0),
            job_pct_per_h: Some(12.4),
            job_fill_px: Some((180, 421)),
            job_eta: Some((16_618.0, 16_549.0, 16_687.0)),
            active_secs: 2700.0,
            kills: Some(310),
            kills_per_h: Some(492.0),
            kill_window: Some((123, 900.0)),
            kills_total: 18_240,
            kills_total_secs: 40.0 * 3600.0,
            loot: vec![("Jellopy".into(), 30, 90), ("Elunium".into(), 2, 220_000)],
            loot_zeny: 220_090,
            zeny_per_h: Some(181_200.0),
            zeny_window: Some((45_300, 900.0)),
            zeny_secs: Some(2700.0),
            weight: Some((2_100, 5_500, 0.0)),
            weight_full: 0.68,
            weight_warn: 0.6,
            weight_soon: 0.5,
            weight_per_h: Some((410.0, WeightSource::Blend { live_min: 45.0, hist_h: 3.2, own: true })),
            weight_full_secs: Some((3_740.0 - 2_100.0) / 410.0 * 3600.0),
            pots_on: true,
            pots: Some((649, Some(192.0), 0.0)),
            stay: Some(StayView { map: "Payon Cave 1F".into(), since: "14:05".into(), kills: 1234, kill_secs: 7800.0, zeny: 1_234_567, zeny_secs: 7600.0, items: vec![], dmg: 0, dmg_secs: 0.0, dps: None, away: None }),
            ..Default::default()
        };
        let tips = [
            ("EXP/h", super::super::exp_tip(&c)),
            ("Level-Up in", super::super::level_tip(&c)),
            ("Kills", super::super::kills_cell(&c).3),
            ("Zeny/h", super::super::zeny_tip(&c)),
            ("Inventar voll in", super::super::full_tip(&c)),
            ("Gewicht", super::super::weight_tip(&c)),
            ("SP-Pots", super::super::pots_cell(&c, false).3),
            ("Lv · %", super::super::base_tip(&c)),
            ("Job pro Stunde", super::super::job_tip(&c)),
            ("Job-Level-Up in", super::super::job_up_tip(&c)),
            ("Map gesamt", super::super::stay_tip(&c, c.stay.as_ref().unwrap(), &grindwatch::config::MapTotalShow::default())),
            ("Zeny / h alle Accounts", super::super::zeny_rate_all_tip(std::slice::from_ref(&c))),
        ];
        let img = draw_offscreen(560.0, 3, |ui| {
            for (label, tip) in &tips {
                ui.label(RichText::new(*label).font(semi(12.0)).color(MUTED));
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(ui.spacing().tooltip_width);
                    ui.label(tip);
                });
                ui.add_space(10.0);
            }
        });
        grindwatch::imageops::save_png_rgba(&std::path::PathBuf::from(path), &img).unwrap();
    }

    /// Every sign the program writes in its window draws with the app's fonts, regular and
    /// semibold: the umlauts, „“, –, …, € and the other signs of all texts in the code (without
    /// the tests) and of the guide. With the fonts of Windows (`system_fallbacks`) also the emoji
    /// of the Telegram messages, which "Verlauf" shows, and names in the scripts the game writes:
    /// Hangul, Thai, Armenian, Georgian, Han, next to Greek and Cyrillic, which Inter has.
    #[test]
    fn texts_of_the_program_draw_with_the_app_fonts() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut text = std::fs::read_to_string(src_dir.parent().unwrap().join("Anleitung.txt")).unwrap();
        for e in std::fs::read_dir(&src_dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let code = std::fs::read_to_string(&p).unwrap().replace("\r\n", "\n");
            let code = code.split("#[cfg(test)]\nmod tests").next().unwrap();
            for l in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
                text.push_str(l);
            }
        }
        // Not drawn: what `itemdesc` turns into "-", the full-width plus that `equip` reads
        // ("＋5"), the byte order mark.
        let mut chars: std::collections::BTreeSet<char> = text.chars().filter(|c| !c.is_ascii() && !"─＋\u{feff}".contains(*c)).collect();
        assert!(chars.len() > 80 && "äöüÄÖÜß„“–…•·×≈🔌🎒".chars().all(|c| chars.contains(&c)), "{chars:?}");
        let windows = super::super::system_fallbacks().len() == 5;
        let emoji = |c: &char| *c as u32 >= 0x2300 && !('\u{2500}'..'\u{2600}').contains(c) || *c == '\u{fe0f}';
        if !windows {
            chars.retain(|c| !emoji(c));
        }
        chars.extend("€‚‘’‹›«»°±²³µ¼½¾¡¿ÀÉÈÊÑÇØÅÆŒœŠšŽžŸ".chars());
        if windows {
            chars.extend("김민준 갡 걙 สมชาย Արմեն გიორგი 恨无涯".chars().filter(|c| !c.is_whitespace()));
        }
        chars.extend("Μαρία Мария Łukasz Şükrü Đorđe".chars().filter(|c| !c.is_whitespace() && !c.is_ascii()));
        let ctx = egui::Context::default();
        let started = Instant::now();
        ctx.set_fonts(super::super::font_definitions());
        let mut missing = std::collections::BTreeSet::new();
        let mut from = std::collections::BTreeMap::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for font in [reg(12.0), semi(12.0)] {
                // By the fonts' own lists: `has_glyph` says no for whatever the font with egui's
                // empty box "◻" has (its emoji font).
                let have = ui.painter().fonts_mut(|f| f.fonts.font(&font.family).characters().clone());
                for &c in &chars {
                    match have.get(&c) {
                        Some(fonts) => {
                            from.insert(c, fonts[0].clone());
                        }
                        None => {
                            missing.insert(format!("U+{:04X} {c}", c as u32));
                        }
                    }
                }
            }
        });
        out.textures_delta.clear();
        if let Some(p) = std::env::var_os("GRINDWATCH_GLYPH_FONTS") {
            std::fs::write(p, from.iter().map(|(c, f)| format!("U+{:04X} {c} {f}\n", *c as u32)).collect::<String>()).unwrap();
        }
        assert!(missing.is_empty(), "ohne Zeichen in der Schrift: {:?}", missing);
        // Mapped, not read: a few hundred milliseconds alone. In the release's test run (a
        // thousand tests at once) 2 s were once not enough (4.6 s, 17.10.2026); a hang still shows.
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
        #[cfg(windows)]
        assert!(windows, "Segoe UI, Leelawadee UI, Malgun Gothic, MS Gothic und Segoe UI Emoji gehören zu Windows 10 und 11");
    }
}
