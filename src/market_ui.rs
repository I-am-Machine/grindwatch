//! The "Markt" page: a search over the prices of the player stores on the common market server,
//! and for the item picked its current prices in vending shops and buying stores with a chart
//! of the daily medians. Everything else runs by itself: store windows are read and shared,
//! the server is found through the download page. Also keeps the market prices of the price list
//! up to date.

use super::{duration_short, fmt_compact, fmt_int, reg, semi, zeny_short, App, BAD, BASE, BG, GOOD, JOB, LINE, MUTED, SURFACE, TEXT, WARN};
use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use grindwatch::funnel::FunnelState;
use grindwatch::mapshare::{MapDetail, MapRank};
use grindwatch::market::{self, HistoryDay, ItemDetail, KindStats, MarketState, Offer, ServerStatus, StoreKind};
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
/// The list of items seen (no search typed) is asked again this often.
const LIST_EVERY: Duration = Duration::from_secs(30);
pub(super) const SHARE_NOTE: &str = "Gesendet werden Item, Preis, Menge, Art des Shops (Verkauf oder Ankauf), Map, Zeit, der Name des Händlers und die Affixe, wenn du ein Item im Shop öffnest. Dein eigener Shop bleibt bei dir.";
const SEARCH_ID: &str = "market_query";
const AFFIX_ID: &str = "market_affix";
const MAPS_NOTE: &str = "Gesendet wird pro Char und Map: die Map, was aufgehoben wurde (Items und Menge), Gewicht, Base-EXP und Kills mit der jeweils gemessenen Zeit, das Base-Level, ob er in einer Party war, und die Uhrzeit. Kein Charname: ein Char ist nur eine Zufallskennung, die ohne deinen PC keinem Namen zuzuordnen ist.";

#[derive(Default)]
pub(super) struct MarketUi {
    /// The item name searched for, and the options (both may be given: an Arc Wand with MATK).
    query: String,
    affix: String,
    typed_at: Option<Instant>,
    /// The search last sent, when, and whether a server was known then.
    sent_query: Option<String>,
    sent_at: Option<Instant>,
    sent_with_server: bool,
    selected: Option<String>,
    detail_at: Option<Instant>,
    /// All stores of the open item are listed, not only the latest.
    all_offers: bool,
    /// The search field got the focus since the page was opened.
    focused: bool,
    /// The market thread's state as last copied, and its version.
    state: Option<MarketState>,
    state_ver: u64,
    /// Market prices copied into the price book at this version.
    synced_ver: u64,
    /// When the price list's market prices were last asked for, and for how many items.
    asked: Option<(Instant, usize)>,
    /// The "Maps" tab is open, its filter, the column it is sorted by, the map picked, and when
    /// the ranking and the map were last asked for (and with which filter).
    maps_tab: bool,
    /// The values all players share ("Shared", only where the market server runs) instead of the
    /// own characters' ("Privat"), and the map picked among the own ones.
    maps_shared: bool,
    own_selected: Option<String>,
    map_filter: MapFilter,
    map_sort: MapSort,
    map_selected: Option<String>,
    ranking_asked: Option<(Instant, String)>,
    map_detail_asked: Option<(Instant, String)>,
}

/// What the ranking is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MapFilter {
    days: u32,
    /// Index into `LEVELS`.
    level: usize,
    solo: bool,
}

impl Default for MapFilter {
    fn default() -> Self {
        Self { days: 30, level: 0, solo: false }
    }
}

/// Level ranges to pick from: label, from, to (0: open).
const LEVELS: &[(&str, u32, u32)] = &[("Alle Level", 0, 0), ("Level 1–49", 1, 49), ("Level 50–69", 50, 69), ("Level 70–89", 70, 89), ("Level 90+", 90, 0)];
const PERIODS: &[(u32, &str)] = &[(7, "7 Tage"), (30, "30 Tage"), (90, "90 Tage")];

impl MapFilter {
    fn query(&self) -> String {
        let (_, from, to) = LEVELS[self.level.min(LEVELS.len() - 1)];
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
        s if s < 90 => "gerade eben".into(),
        s if s < 5400 => format!("vor {} Min.", (s + 30) / 60),
        s if s < 129_600 => format!("vor {} Std.", (s + 1800) / 3600),
        s => format!("vor {} Tagen", (s + 43_200) / 86_400),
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

/// The cards of a piece, the same one counted: "2× Archer Skeleton Card".
fn card_lines(cards: &[String]) -> Vec<String> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for c in cards {
        match out.iter_mut().find(|(n, _)| n == c) {
            Some((_, k)) => *k += 1,
            None => out.push((c.clone(), 1)),
        }
    }
    out.into_iter().map(|(c, k)| if k > 1 { format!("{}× {}", k, c) } else { c }).collect()
}

/// Pieces listed for a search by options.
const OFFERS_LIMIT_SHOWN: usize = 30;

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

/// The small status beside the title: word, colour of the dot, and the details on hover.
fn status(st: &MarketState) -> (&'static str, Color32, String) {
    let mine = format!(
        "Von dir seit dem Start: {} Preise gelesen, {} gesendet, {} warten.",
        fmt_int(st.taken),
        fmt_int(st.sent),
        fmt_int(st.pending as u64)
    );
    match &st.server {
        ServerStatus::Running { stored, .. } => {
            let (color, reach) = match &st.funnel {
                FunnelState::Public(url) => (GOOD, format!("Für alle erreichbar unter {}.", url)),
                FunnelState::Off | FunnelState::Starting => (MUTED, "Wird gerade für alle erreichbar gemacht.".to_string()),
                _ => (WARN, "Noch nicht für alle erreichbar, siehe unten.".to_string()),
            };
            return ("Server", color, format!("Dieser PC ist der Marktserver für alle: {} Preise gespeichert. {}", fmt_int(*stored), reach));
        }
        ServerStatus::Failed(e) => return ("Server aus", BAD, format!("Der Marktserver auf diesem PC startet nicht: {}", e)),
        ServerStatus::Off => {}
    }
    if market::server_url(&st.cfg, None).is_none() {
        return ("Verbinde", MUTED, "Grindwatch sucht den Marktserver.".into());
    }
    let error = match (&st.search.result, &st.upload) {
        (Some(Err(e)), _) | (_, Some((_, Err(e)))) => Some(e.clone()),
        _ => None,
    };
    match error {
        Some(e) => ("Offline", BAD, format!("Der Markt ist gerade nicht erreichbar ({}). Gelesene Preise warten auf diesem PC und gehen später raus. {}", e, mine)),
        None => ("Live", GOOD, format!("Verbunden mit dem Markt aller Grindwatch-Nutzer. {}", mine)),
    }
}

impl App {
    /// The market button in the header: a small stall with an awning.
    pub(super) fn market_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        if resp.hovered() || active {
            p.rect_filled(r, CornerRadius::same(7), if active { LINE } else { SURFACE });
        }
        let col = if active || resp.hovered() { TEXT } else { MUTED };
        let c = r.center();
        let (left, right, top) = (c.x - 8.0, c.x + 8.0, c.y - 8.0);
        // Awning in four stripes with a scalloped edge.
        for i in 0..4 {
            let x = left + i as f32 * 4.0;
            let fill = if i % 2 == 0 { BASE } else { col };
            p.rect_filled(Rect::from_min_max(Pos2::new(x, top), Pos2::new(x + 4.0, top + 5.0)), CornerRadius::ZERO, fill);
            p.circle_filled(Pos2::new(x + 2.0, top + 5.0), 2.0, fill);
        }
        // Posts and counter.
        let s = Stroke::new(1.4, col);
        p.line_segment([Pos2::new(left + 1.0, top + 7.0), Pos2::new(left + 1.0, c.y + 8.0)], s);
        p.line_segment([Pos2::new(right - 1.0, top + 7.0), Pos2::new(right - 1.0, c.y + 8.0)], s);
        p.rect_stroke(Rect::from_min_max(Pos2::new(left - 0.5, c.y + 2.0), Pos2::new(right + 0.5, c.y + 7.5)), CornerRadius::same(1), s, StrokeKind::Middle);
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
        if ui.add(egui::Button::new(RichText::new("‹  Zurück").font(reg(13.0)).color(MUTED)).frame(false)).clicked() {
            self.show_market = false;
            self.market.focused = false;
        }
        let st = self.market_state();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Markt").font(semi(18.0)).color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (word, color, hover) = status(&st);
                Self::status_chip(ui, word, color).on_hover_text(hover);
            });
        });
        let intro = if self.market.maps_tab && self.shared_maps_shown(&st) {
            "Was ein Char pro Stunde auf jeder Map macht, gemessen beim Autohunt von allen Grindwatch-Nutzern, die Map-Werte teilen. Jeweils der Median über die Chars."
        } else if self.market.maps_tab {
            "Was deine Chars pro Stunde auf jeder Map machen, seit Beginn der Aufzeichnung auf diesem PC. Nur deine Daten, getrennt von den Werten anderer Spieler."
        } else {
            "Preise aus Verkaufsständen und Kauf-Shops, gesammelt von allen Grindwatch-Nutzern."
        };
        ui.add(egui::Label::new(RichText::new(intro).font(reg(12.0)).color(MUTED)).wrap());
        ui.add_space(10.0);
        self.page_switch(ui);
        ui.add_space(8.0);
        if self.market.maps_tab {
            self.maps_view(ui, &st);
        } else {
            self.market_search(ui, &st);
            if let Some(item) = self.market.selected.clone() {
                ui.add_space(10.0);
                self.market_detail(ui, &st, &item);
            }
        }
        if st.cfg.server_on {
            Self::server_notice(ui, &st);
        }
        ui.add_space(18.0);
        if self.market.maps_tab {
            Self::maps_footer(ui, &st);
        } else {
            Self::share_footer(ui);
        }
        ui.add_space(8.0);
    }

    /// The shared ranking is a feature of the PC that runs the market server only.
    fn shared_maps_shown(&self, st: &MarketState) -> bool {
        st.cfg.server_on && self.market.maps_shared
    }

    /// The maps: the own characters' ("Privat"), and on the PC with the market server also what
    /// all players share ("Shared"). The two never mix.
    fn maps_view(&mut self, ui: &mut egui::Ui, st: &MarketState) {
        if st.cfg.server_on {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (shared, label, tip) in [(false, "Privat", "Nur deine Chars, aus den Daten auf diesem PC"), (true, "Shared", "Alle Grindwatch-Nutzer, die Map-Werte teilen (nur in deiner Version, weil hier der Marktserver läuft)")] {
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
            ui.add_space(8.0);
        }
        if self.shared_maps_shown(st) {
            self.shared_maps_view(ui, st);
        } else {
            self.own_maps_view(ui);
        }
    }

    /// The own characters' maps, from the engine (only data of this PC).
    fn own_maps_view(&mut self, ui: &mut egui::Ui) {
        let own = self.shared.lock().unwrap().own_maps.clone();
        if own.is_empty() {
            ui.add(egui::Label::new(RichText::new("Noch keine Map-Werte. Sobald deine Chars im Autohunt farmen, stehen ihre Maps hier.").font(reg(12.5)).color(MUTED)).wrap());
            return;
        }
        let ranks: Vec<MapRank> = own.iter().map(|d| d.rank.clone()).collect();
        self.maps_table(ui, &ranks, true);
        if let Some(d) = self.market.own_selected.as_ref().and_then(|m| own.iter().find(|d| &d.rank.map == m)) {
            ui.add_space(10.0);
            let mut close = false;
            egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(map_name(&d.rank.map)).font(semi(16.0)).color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text("Schließen").clicked();
                    });
                });
                Self::map_numbers(ui, d, true);
            });
            if close {
                self.market.own_selected = None;
            }
        }
    }

    /// The ranking of the maps: what one character makes per hour on each, from the values all
    /// players share, with a filter and columns to sort by; a map picked shows what drops there.
    fn shared_maps_view(&mut self, ui: &mut egui::Ui, st: &MarketState) {
        let mut f = self.market.map_filter;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("map_days")
                .selected_text(RichText::new(PERIODS.iter().find(|p| p.0 == f.days).map_or("30 Tage", |p| p.1)).font(reg(12.5)))
                .width(90.0)
                .show_ui(ui, |ui| {
                    for (d, label) in PERIODS {
                        ui.selectable_value(&mut f.days, *d, *label);
                    }
                });
            egui::ComboBox::from_id_salt("map_level")
                .selected_text(RichText::new(LEVELS[f.level].0).font(reg(12.5)))
                .width(110.0)
                .show_ui(ui, |ui| {
                    for (i, l) in LEVELS.iter().enumerate() {
                        ui.selectable_value(&mut f.level, i, l.0);
                    }
                });
            ui.checkbox(&mut f.solo, RichText::new("Nur ohne Party").font(reg(12.5)))
                .on_hover_text("Nur Chars, die ihre EXP mit niemandem geteilt haben. In einer Party teilen sich die Chars EXP und Kills.");
        });
        let filter = f.query();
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
            None => muted(ui, "Lade Maps…"),
            Some(Err(e)) => muted(ui, &format!("{}. Grindwatch versucht es weiter.", e)),
            Some(Ok(maps)) if maps.is_empty() => muted(
                ui,
                if f == MapFilter::default() {
                    "Noch keine Map-Werte. Sobald Grindwatch-Nutzer mit „Map-Werte teilen“ im Autohunt farmen, stehen die Maps hier."
                } else {
                    "Keine Map mit Werten für diese Auswahl."
                },
            ),
            Some(Ok(maps)) => {
                let maps = maps.clone();
                self.maps_table(ui, &maps, false);
            }
        }
        if let Some(map) = self.market.map_selected.clone() {
            ui.add_space(10.0);
            self.map_card(ui, st, &map, &filter);
        }
    }

    /// The maps as a list: name and Zeny/h, below them weight, EXP and kills per hour and how
    /// much data stands behind them; the value sorted by stands out. Chips above pick the order.
    fn maps_table(&mut self, ui: &mut egui::Ui, maps: &[MapRank], own: bool) {
        let sorts: [(&str, MapSort, &str); 5] = [
            ("Zeny/h", MapSort::Zeny, if own { "Wert der Beute pro Stunde und Char, wie auf der Zeny-Seite (deine Preise, sonst Markt- oder NPC-Preis)" } else { "Wert der Beute pro Stunde und Char, zum Marktpreis wo bekannt, sonst NPC-Preis" }),
            ("Gewicht/h", MapSort::Weight, "Wie schnell das Inventar pro Stunde voll wird (hängt auch davon ab, was der Autohunt aufhebt)"),
            ("EXP/h", MapSort::Exp, "Base-EXP pro Stunde und Char"),
            ("Kills/h", MapSort::Kills, "Kills pro Stunde und Char"),
            ("Daten", MapSort::Hours, "Wo am längsten gemessen wurde"),
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new("Sortiert nach").font(reg(11.5)).color(MUTED));
            for (label, sort, tip) in sorts {
                let on = self.market.map_sort == sort;
                let galley = ui.painter().layout_no_wrap(label.to_string(), reg(11.5), Color32::PLACEHOLDER);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 16.0, 22.0), Sense::click());
                let p = ui.painter();
                p.rect_filled(r, CornerRadius::same(11), if on { LINE } else if resp.hovered() { SURFACE } else { Color32::TRANSPARENT });
                p.galley(r.center() - galley.size() / 2.0, galley, if on { TEXT } else { MUTED });
                if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.market.map_sort = sort;
                }
            }
        });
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
                (MapSort::Weight, format!("Gewicht {}", per_h(m.weight_per_h, true))),
                (MapSort::Exp, format!("EXP {}", m.exp_per_h.map_or("–".into(), fmt_compact))),
                (MapSort::Kills, format!("Kills {}", per_h(m.kills_per_h, false))),
                (MapSort::Hours, format!("{} {}, {}", m.chars, if m.chars == 1 { "Char" } else { "Chars" }, duration_short(m.hours * 3600.0))),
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
                format!("{} {}, zusammen {} gefarmt", m.chars, if m.chars == 1 { "Char" } else { "Chars" }, duration_short(m.hours * 3600.0))
            } else {
                format!("{} Spieler, zusammen {} gemessen, zuletzt {}", m.players, duration_short(m.hours * 3600.0), ago(m.last))
            };
            if let Some(l) = m.level {
                tip.push_str(&format!(". Typisches Level: {}", l));
            }
            if let (Some(market), Some(npc)) = (m.zeny_market_per_h, m.zeny_npc_per_h) {
                tip.push_str(&format!(".\nZeny/h {}, nur zum NPC-Preis {}", zeny_short(market), zeny_short(npc)));
            }
            tip.push_str(".\nKlick zeigt, was dort droppt.");
            if row.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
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

    /// One map: its numbers and what drops there per hour, the most worth first.
    fn map_card(&mut self, ui: &mut egui::Ui, st: &MarketState, map: &str, filter: &str) {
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
                    if ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text("Schließen").clicked() {
                        self.market.map_selected = None;
                    }
                });
            });
            match mine.then_some(st.map_detail.result.as_ref()).flatten() {
                None => {
                    ui.label(RichText::new("Lade…").font(reg(12.0)).color(MUTED));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).font(reg(12.0)).color(MUTED));
                }
                Some(Ok(d)) => Self::map_numbers(ui, d, false),
            }
        });
    }

    fn map_numbers(ui: &mut egui::Ui, d: &MapDetail, own: bool) {
        let r = &d.rank;
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            let stat = |ui: &mut egui::Ui, label: &str, value: String, color: Color32| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(label).font(reg(11.0)).color(MUTED));
                    ui.label(RichText::new(value).font(semi(15.0)).color(color));
                });
            };
            stat(ui, "Zeny/h", r.zeny_market_per_h.or(r.zeny_npc_per_h).map_or("–".into(), zeny_short), BASE);
            stat(ui, "NPC-Wert/h", r.zeny_npc_per_h.map_or("–".into(), zeny_short), TEXT);
            stat(ui, "Gewicht/h", per_h(r.weight_per_h, true), TEXT);
            stat(ui, "EXP/h", r.exp_per_h.map_or("–".into(), fmt_compact), JOB);
            stat(ui, "Kills/h", per_h(r.kills_per_h, false), TEXT);
        });
        let mut basis = if own {
            format!("{} {}, zusammen {} gefarmt", r.chars, if r.chars == 1 { "Char" } else { "Chars" }, duration_short(r.hours * 3600.0))
        } else {
            format!("{} {} von {} Spieler{}, {} gemessen", r.chars, if r.chars == 1 { "Char" } else { "Chars" }, r.players, if r.players == 1 { "" } else { "n" }, duration_short(r.hours * 3600.0))
        };
        if let Some(l) = r.level {
            basis.push_str(&format!(", typisch Level {}", l));
        }
        ui.add_space(4.0);
        ui.label(RichText::new(basis).font(reg(11.5)).color(MUTED));
        if d.items.is_empty() {
            return;
        }
        ui.add_space(12.0);
        ui.label(RichText::new("Beute pro Stunde").font(semi(13.5)).color(TEXT));
        ui.add_space(4.0);
        let item_w = (ui.available_width() - 3.0 * 76.0 - 3.0 * 8.0).max(90.0);
        egui::Grid::new("map_items").num_columns(4).striped(true).spacing(Vec2::new(8.0, 4.0)).show(ui, |ui| {
            for h in ["Item", "Stück/h", "Preis", "Wert/h"] {
                ui.label(RichText::new(h).font(reg(11.0)).color(MUTED));
            }
            ui.end_row();
            for i in &d.items {
                ui.allocate_ui_with_layout(Vec2::new(item_w, 16.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(item_w);
                    ui.add(egui::Label::new(RichText::new(&i.item).font(reg(12.0)).color(TEXT)).truncate());
                });
                let n = if i.per_h >= 10.0 { fmt_int(i.per_h.round() as u64) } else { format!("{:.1}", i.per_h).replace('.', ",") };
                ui.label(RichText::new(n).font(reg(12.0)).color(TEXT));
                let (price, market) = match i.market {
                    Some(m) => (zeny_short(m as f64), true),
                    None => (zeny_short(i.npc as f64), false),
                };
                ui.label(RichText::new(price).font(reg(12.0)).color(if market { BASE } else { MUTED }))
                    .on_hover_text(match (market, own) {
                        (true, true) => format!("Dein Preis oder Marktpreis (NPC: {})", zeny_short(i.npc as f64)),
                        (true, false) => format!("Marktpreis (NPC: {})", zeny_short(i.npc as f64)),
                        (false, true) => "NPC-Preis".to_string(),
                        (false, false) => "NPC-Preis, am Markt noch nicht gesehen".to_string(),
                    });
                ui.label(RichText::new(zeny_short(i.zeny_per_h)).font(semi(12.0)).color(BASE));
                ui.end_row();
            }
        });
    }

    /// The switch for sharing the own map values, and what happened to them.
    fn maps_footer(ui: &mut egui::Ui, st: &MarketState) {
        let mut on = st.cfg.share_maps;
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut on, RichText::new("Map-Werte meiner Chars teilen").font(reg(12.0)).color(TEXT)).on_hover_text(MAPS_NOTE).changed() {
                let mut cfg = st.cfg.clone();
                cfg.share_maps = on;
                market::set_config(cfg);
            }
        });
        let line = if !st.cfg.share_maps {
            "Aus: deine Chars fließen nicht in die Liste ein, ansehen kannst du sie trotzdem.".to_string()
        } else {
            match &st.maps_upload {
                Some((_, Err(e))) => format!("{}. {} warten auf dem PC.", e, fmt_int(st.maps_pending as u64)),
                Some((at, Ok(_))) => format!("Zuletzt gesendet {}, seit dem Start {} Stücke, {} warten.", ago(*at), fmt_int(st.maps_sent), fmt_int(st.maps_pending as u64)),
                None => format!("Geht alle Viertelstunde raus. {} warten.", fmt_int(st.maps_pending as u64)),
            }
        };
        ui.label(RichText::new(line).font(reg(11.0)).color(MUTED)).on_hover_text(MAPS_NOTE);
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

    /// Prices or maps: two tabs above the page.
    fn page_switch(&mut self, ui: &mut egui::Ui) {
        let tabs = [(false, "Preise"), (true, "Maps")];
        let font = semi(12.5);
        let widths: Vec<f32> = tabs.iter().map(|(_, t)| ui.painter().layout_no_wrap(t.to_string(), font.clone(), TEXT).size().x + 28.0).collect();
        let (outer, _) = ui.allocate_exact_size(Vec2::new(widths.iter().sum::<f32>() + 6.0, 30.0), Sense::hover());
        ui.painter().rect_filled(outer, CornerRadius::same(9), SURFACE);
        let mut x = outer.left() + 3.0;
        for ((maps, label), w) in tabs.iter().zip(widths) {
            let r = Rect::from_min_size(Pos2::new(x, outer.top() + 3.0), Vec2::new(w, outer.height() - 6.0));
            x += w;
            let resp = ui.interact(r, egui::Id::new(("market_page", *label)), Sense::click());
            let active = self.market.maps_tab == *maps;
            let p = ui.painter();
            if active {
                p.rect_filled(r, CornerRadius::same(7), LINE);
            }
            let color = if active || resp.hovered() { TEXT } else { MUTED };
            p.text(r.center(), Align2::CENTER_CENTER, *label, font.clone(), color);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !active {
                self.market.maps_tab = *maps;
                self.market.focused = false;
            }
        }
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
                    if clear && ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text("Leeren").clicked() {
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

    fn market_search(&mut self, ui: &mut egui::Ui, st: &MarketState) {
        // Two fields side by side: the item's name and its options, alone or together.
        let full = ui.available_width();
        let item_w = ((full - 8.0) * 0.56).floor();
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (edit, c) = Self::search_box(ui, SEARCH_ID, &mut self.market.query, "Item, z. B. Arc Wand", item_w, false);
            changed |= c;
            if !self.market.focused {
                self.market.focused = true;
                edit.request_focus();
            }
            let (_, c) = Self::search_box(ui, AFFIX_ID, &mut self.market.affix, "Affix oder Karte, z. B. MATK", full - item_w - 8.0, true);
            changed |= c;
        });
        if changed {
            self.market.typed_at = Some(Instant::now());
            if self.market.selected.as_deref() != Some(self.market.query.trim()) {
                self.market.selected = None;
            }
        }
        let q = self.market.query.trim().to_string();
        let affix = self.market.affix.trim().to_string();
        let by_affix = !affix.is_empty();
        let key = market::affix_key(&q, &affix);
        let send = |q: &str, affix: &str| if affix.is_empty() { market::search(q) } else { market::affix_search(q, affix) };
        // The server is asked for the names it has prices of: all of them (the most priced
        // first) when the page opens, then what matches the typed text once the typing paused.
        // The suggestions are ranked here, so a typo still finds the item. With options typed,
        // it is asked for the pieces that have them (of that item, when a name is typed too).
        if self.market.sent_query.is_none() && q.is_empty() && !by_affix {
            self.market.sent_query = Some(key.clone());
            send("", "");
        }
        let paused = self.market.typed_at.is_none_or(|t| t.elapsed() >= TYPE_PAUSE);
        let server = has_server(st);
        let failed = if by_affix {
            matches!(st.affix_search.result, Some(Err(_))) && !st.affix_search.busy
        } else {
            matches!(st.search.result, Some(Err(_))) && !st.search.busy
        };
        // Asked again by itself: the text changed, a server turned up, or the last try failed.
        // The list without a search shows what was seen last, so it is asked again now and then.
        let stale = q.is_empty() && !by_affix && self.market.sent_at.is_none_or(|t| t.elapsed() >= LIST_EVERY);
        let again = self.market.sent_query.as_deref() != Some(key.as_str())
            || (server && !self.market.sent_with_server)
            || stale
            || (failed && self.market.sent_at.is_none_or(|t| t.elapsed() >= RETRY_EVERY));
        if paused && again {
            self.market.sent_query = Some(key.clone());
            self.market.sent_at = Some(Instant::now());
            self.market.sent_with_server = server;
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
            None if st.search.busy => muted(ui, "Suche…"),
            None => muted(ui, "Verbinde mit dem Markt…"),
            Some(Err(_)) => muted(ui, "Der Markt ist gerade nicht erreichbar. Grindwatch versucht es weiter."),
            Some(Ok(hits)) if hits.is_empty() && q.is_empty() => {
                muted(ui, "Noch keine Preise gesammelt. Sobald jemand mit Grindwatch im Spiel einen Shop öffnet, stehen sie hier.")
            }
            Some(Ok(hits)) if hits.is_empty() => muted(ui, "Kein Item mit Preisen gefunden."),
            Some(Ok(hits)) => {
                // Without a search: what was seen last first. A search keeps the server's ranking.
                let mut hits: Vec<_> = hits.iter().collect();
                if q.is_empty() {
                    hits.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
                    ui.label(RichText::new("Zuletzt gesehen").font(semi(11.5)).color(MUTED));
                    ui.add_space(2.0);
                }
                for h in hits.into_iter().take(if self.market.selected.is_some() { 5 } else { 20 }) {
                    let selected = self.market.selected.as_deref() == Some(h.item.as_str());
                    let (r, row) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
                    let p = ui.painter();
                    if selected || row.hovered() {
                        p.rect_filled(r, CornerRadius::same(8), if selected { LINE } else { SURFACE });
                    }
                    p.text(Pos2::new(r.left() + 10.0, r.center().y - 8.0), Align2::LEFT_CENTER, &h.item, reg(13.5), TEXT);
                    let info = format!("{} {} · zuletzt {} ({})", fmt_int(h.count), if h.count == 1 { "Preis" } else { "Preise" }, seen_when(h.last_seen), ago(h.last_seen));
                    p.text(Pos2::new(r.left() + 10.0, r.center().y + 9.0), Align2::LEFT_CENTER, info, reg(11.0), MUTED);
                    // What it goes for: sellers' median, or buyers' when nobody sells it.
                    let right = Pos2::new(r.right() - 12.0, r.center().y);
                    match h.price {
                        Some(v) => {
                            p.text(right, Align2::RIGHT_CENTER, format!("{} z", fmt_int(v)), semi(14.0), if h.buying { JOB } else { BASE });
                        }
                        None => {
                            p.text(right, Align2::RIGHT_CENTER, "–", reg(13.0), MUTED);
                        }
                    }
                    if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.market.selected = Some(h.item.clone());
                        self.market.detail_at = Some(Instant::now());
                        self.market.all_offers = false;
                        market::detail(&h.item);
                    }
                }
            }
        }
    }

    /// Pieces whose options match the search text ("MATK", "Demon"), across all items.
    fn affix_hits(&mut self, ui: &mut egui::Ui, st: &MarketState, key: &str, item: &str) {
        let muted = |ui: &mut egui::Ui, text: &str| {
            ui.add(egui::Label::new(RichText::new(text).font(reg(12.5)).color(MUTED)).wrap());
        };
        // Only the answer to what is typed now (an older one stays while the same is asked again).
        let result = st.affix_search.result.as_ref().filter(|_| st.affix_search.key == key);
        let hits = match result {
            None if st.affix_search.busy || st.affix_search.key != key => return muted(ui, "Suche…"),
            None => return muted(ui, "Verbinde mit dem Markt…"),
            Some(Err(_)) => return muted(ui, "Der Markt ist gerade nicht erreichbar. Grindwatch versucht es weiter."),
            Some(Ok(h)) if h.is_empty() && item.is_empty() => return muted(ui, "Kein Stück mit diesen Affixen oder Karten gesehen. Karten stehen im Namen des Items, Affixe nimmt Grindwatch auf, wenn jemand im Spiel in einem Shop ein Item öffnet."),
            Some(Ok(h)) if h.is_empty() => return muted(ui, &format!("Kein {} mit diesen Affixen oder Karten gesehen.", item)),
            Some(Ok(h)) => h,
        };
        ui.label(RichText::new(format!("{} {} mit diesen Affixen oder Karten", hits.len().min(OFFERS_LIMIT_SHOWN), if hits.len() == 1 { "Stück" } else { "Stücke" })).font(semi(11.5)).color(MUTED));
        ui.add_space(2.0);
        for o in hits.iter().take(if self.market.selected.is_some() { 4 } else { OFFERS_LIMIT_SHOWN }) {
            let (r, row) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::click());
            let p = ui.painter();
            if row.hovered() {
                p.rect_filled(r, CornerRadius::same(8), SURFACE);
            }
            let selling = o.kind == StoreKind::Vending;
            let color = if selling { BASE } else { JOB };
            let price = zeny_short(o.price as f64);
            let room = ((r.width() - 40.0 - price.chars().count() as f32 * 9.0) / 7.4).max(8.0) as usize;
            let top = r.top() + 12.0;
            p.text(Pos2::new(r.left() + 10.0, top), Align2::LEFT_CENTER, cut(&o.item, room), reg(13.5), TEXT);
            p.text(Pos2::new(r.right() - 12.0, top), Align2::RIGHT_CENTER, price, semi(14.0), color);
            let (text, color) = match (card_lines(&o.cards), o.affixes.is_empty()) {
                (c, true) if !c.is_empty() => (c.join(" · "), CARD),
                (c, _) => (c.into_iter().chain(o.affixes.iter().cloned()).collect::<Vec<_>>().join(" · "), AFFIX),
            };
            p.text(Pos2::new(r.left() + 10.0, top + 17.0), Align2::LEFT_CENTER, cut(&text, ((r.width() - 24.0) / 6.4) as usize), reg(11.0), color);
            let mut parts = vec![if selling { "verkauft" } else { "kauft an" }.to_string()];
            match (o.merchant.trim(), o.shop.trim()) {
                ("", "") => {}
                ("", s) => parts.push(cut(s, 24)),
                (m, _) => parts.push(cut(m, 24)),
            }
            if !o.map.trim().is_empty() {
                parts.push(map_name(&o.map));
            }
            parts.push(ago(o.seen_at));
            p.text(Pos2::new(r.left() + 10.0, top + 33.0), Align2::LEFT_CENTER, parts.join(" · "), reg(11.0), MUTED);
            let row = row.on_hover_text(card_lines(&o.cards).into_iter().chain(o.affixes.iter().cloned()).collect::<Vec<_>>().join("\n"));
            if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.market.selected = Some(o.item.clone());
                self.market.detail_at = Some(Instant::now());
                self.market.all_offers = false;
                market::detail(&o.item);
            }
        }
    }

    fn market_detail(&mut self, ui: &mut egui::Ui, st: &MarketState, item: &str) {
        let detail = (st.detail.key == item).then_some(&st.detail);
        let failed = detail.is_some_and(|d| !d.busy && matches!(d.result, Some(Err(_))));
        let due = if failed { RETRY_EVERY } else { REFRESH_EVERY };
        if self.market.detail_at.is_none_or(|t| t.elapsed() >= due) {
            self.market.detail_at = Some(Instant::now());
            market::detail(item);
        }
        ui.ctx().request_repaint_after(due);
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(item).font(semi(16.0)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text("Schließen").clicked() {
                        self.market.selected = None;
                    }
                });
            });
            // The NPC price is always known: what the item brings at any NPC, as a floor.
            static NPC: std::sync::OnceLock<grindwatch::loot::Prices> = std::sync::OnceLock::new();
            if let Some((_, npc)) = NPC.get_or_init(grindwatch::loot::Prices::embedded).exact(item).filter(|p| p.1 > 0) {
                ui.label(RichText::new(format!("NPC-Preis {} z", fmt_int(npc as u64))).font(reg(12.5)).color(MUTED));
            }
            // The last answer stays while a refresh runs.
            match detail.and_then(|d| d.result.as_ref()) {
                None => {
                    ui.label(RichText::new("Lade Preise…").font(reg(12.0)).color(MUTED));
                }
                Some(Err(e)) if st.cfg.server_url.trim().is_empty() && std::env::var_os("GRINDWATCH_MARKET_URL").is_none() => {
                    let _ = e;
                    ui.add(
                        egui::Label::new(
                            RichText::new("Marktpreise kommen vom Marktserver. Sobald seine Adresse unter Einstellungen steht, siehst du hier die Preise aus Verkaufsständen und Kauf-Shops.")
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
                    Self::offers_list(ui, &d.offers, &mut self.market.all_offers);
                    ui.add_space(14.0);
                    Self::market_prices(ui, d);
                }
            }
        });
    }

    /// Every price the item was seen at lately, newest first, as a table: the exact price, who
    /// sells or buys (and the store's title), the map, the day and time, and the piece's options
    /// under the merchant.
    fn offers_list(ui: &mut egui::Ui, offers: &[Offer], all: &mut bool) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Angebote").font(semi(14.0)).color(TEXT));
            ui.label(RichText::new("letzte 7 Tage, neueste zuerst").font(reg(11.5)).color(MUTED));
        });
        ui.add_space(4.0);
        if offers.is_empty() {
            ui.label(RichText::new("Noch keinen Shop mit diesem Item gesehen.").font(reg(12.0)).color(MUTED));
            return;
        }
        let shown = if *all { offers.len() } else { offers.len().min(OFFERS_SHOWN) };
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.label(RichText::new(t).font(semi(11.0)).color(MUTED));
        };
        egui::Grid::new("market_offers").num_columns(4).striped(true).spacing(Vec2::new(14.0, 7.0)).min_col_width(40.0).show(ui, |ui| {
            head(ui, "Preis");
            head(ui, "Händler · Shop");
            head(ui, "Map");
            head(ui, "Gesehen");
            ui.end_row();
            for o in &offers[..shown] {
                let selling = o.kind == StoreKind::Vending;
                let color = if selling { BASE } else { JOB };
                ui.vertical(|ui| {
                    ui.label(RichText::new(format!("{} z", fmt_int(o.price))).font(semi(13.5)).color(color));
                    let mut sub = if selling { "verkauft" } else { "kauft an" }.to_string();
                    if let Some(a) = o.amount.filter(|a| *a > 1) {
                        sub.push_str(&format!(" · {} Stk.", fmt_int(a as u64)));
                    }
                    ui.label(RichText::new(sub).font(reg(10.5)).color(MUTED));
                });
                ui.vertical(|ui| {
                    ui.set_max_width(260.0);
                    let (merchant, shop) = (o.merchant.trim(), o.shop.trim());
                    match merchant {
                        "" => ui.label(RichText::new("Händler unbekannt").font(reg(13.0)).color(MUTED)),
                        m => ui.label(RichText::new(m).font(semi(13.0)).color(TEXT)),
                    };
                    if !shop.is_empty() {
                        ui.add(egui::Label::new(RichText::new(format!("„{}“", shop)).font(reg(11.0)).color(MUTED)).wrap());
                    }
                    for c in card_lines(&o.cards) {
                        ui.label(RichText::new(c).font(reg(11.5)).color(CARD));
                    }
                    for a in &o.affixes {
                        ui.label(RichText::new(a).font(reg(11.5)).color(AFFIX));
                    }
                });
                let map = if o.map.trim().is_empty() { "–".to_string() } else { map_name(&o.map) };
                ui.label(RichText::new(map).font(reg(12.0)).color(TEXT));
                ui.vertical(|ui| {
                    ui.label(RichText::new(seen_when(o.seen_at)).font(reg(12.0)).color(TEXT));
                    ui.label(RichText::new(ago(o.seen_at)).font(reg(10.5)).color(MUTED));
                });
                ui.end_row();
            }
        });
        if offers.len() > OFFERS_SHOWN {
            let text = if *all { "Weniger anzeigen".to_string() } else { format!("Alle {} anzeigen", offers.len()) };
            if ui.add(egui::Button::new(RichText::new(text).font(reg(12.0)).color(MUTED)).frame(false)).clicked() {
                *all = !*all;
            }
        }
    }

    fn market_prices(ui: &mut egui::Ui, d: &ItemDetail) {
        ui.columns(2, |cols| {
            Self::kind_card(&mut cols[0], "Verkaufsstände", "Spieler verkaufen", &d.prices.vending, BASE);
            Self::kind_card(&mut cols[1], "Kauf-Shops", "Spieler kaufen an", &d.prices.buying, JOB);
        });
        // A line needs prices on two days at least; one dot in an empty chart says nothing.
        if d.history.iter().filter(|h| h.vending.is_some() || h.buying.is_some()).count() < 2 {
            return;
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Tagesmedian, 30 Tage").font(reg(12.0)).color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new("Kauf-Shops").font(reg(11.0)).color(JOB));
                ui.label(RichText::new("Verkaufsstände").font(reg(11.0)).color(BASE));
            });
        });
        Self::history_chart(ui, &d.history);
    }

    fn kind_card(ui: &mut egui::Ui, title: &str, sub: &str, k: &KindStats, color: Color32) {
        ui.label(RichText::new(title).font(semi(13.0)).color(color)).on_hover_text(sub);
        let Some(week) = &k.week else {
            ui.label(RichText::new("keine Preise in den letzten 7 Tagen").font(reg(11.5)).color(MUTED));
            if let Some(t) = k.last_seen {
                ui.label(RichText::new(format!("zuletzt gesehen {}", ago(t))).font(reg(11.5)).color(MUTED));
            }
            return;
        };
        ui.label(RichText::new(format!("{} z", fmt_int(week.median))).font(semi(17.0)).color(TEXT)).on_hover_text("Median der letzten 7 Tage");
        let count = |n: u32| format!("{} {}", fmt_int(n as u64), if n == 1 { "Preis" } else { "Preise" });
        let line = |ui: &mut egui::Ui, label: &str, s: &market::Stats| {
            ui.label(RichText::new(format!("{}: {} z · {}", label, fmt_int(s.median), count(s.count))).font(reg(11.5)).color(MUTED))
                .on_hover_text(format!("Median {} z, niedrigster {} z, höchster {} z (ohne Ausreißer über dem Zehnfachen)", fmt_int(s.median), fmt_int(s.min), fmt_int(s.max)));
        };
        match &k.day {
            Some(day) => line(ui, "24 Std.", day),
            None => {
                ui.label(RichText::new("24 Std.: keine Preise").font(reg(11.5)).color(MUTED));
            }
        }
        line(ui, "7 Tage", week);
        if week.min != week.max {
            ui.label(RichText::new(format!("{} bis {} z", fmt_int(week.min), fmt_int(week.max))).font(reg(11.5)).color(MUTED))
                .on_hover_text("Niedrigster und höchster Preis der letzten 7 Tage (ohne Ausreißer über dem Zehnfachen)");
        }
        if let Some(t) = k.last_seen {
            ui.label(RichText::new(format!("zuletzt gesehen {}", ago(t))).font(reg(11.5)).color(MUTED));
        }
    }

    /// Daily medians of both kinds as lines over the last 30 days; the day under the pointer is
    /// spelled out at the top.
    fn history_chart(ui: &mut egui::Ui, days: &[HistoryDay]) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 130.0), Sense::hover());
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
            p.text(rect.center(), Align2::CENTER_CENTER, "Noch kein Verlauf", reg(12.0), MUTED);
            return;
        }
        let all: Vec<u64> = vend.iter().chain(buy.iter()).map(|x| x.1).collect();
        let (lo, hi) = (*all.iter().min().unwrap() as f64, *all.iter().max().unwrap() as f64);
        let pad = ((hi - lo) * 0.12).max(hi * 0.05).max(1.0);
        let (lo, hi) = ((lo - pad).max(0.0), hi + pad);
        let plot = Rect::from_min_max(rect.min + Vec2::new(54.0, 22.0), rect.max - Vec2::new(10.0, 20.0));
        let x_of = |n: i64| plot.left() + (n - first) as f32 / 29.0 * plot.width();
        let y_of = |v: u64| plot.bottom() - ((v as f64 - lo) / (hi - lo)) as f32 * plot.height();
        for (v, align) in [(hi, plot.top()), (lo, plot.bottom())] {
            p.line_segment([Pos2::new(plot.left(), align), Pos2::new(plot.right(), align)], Stroke::new(1.0, LINE));
            p.text(Pos2::new(plot.left() - 6.0, align), Align2::RIGHT_CENTER, zeny_short(v), reg(10.0), MUTED);
        }
        let date = |n: i64| short_date(&market::day_date(n));
        p.text(Pos2::new(plot.left(), rect.bottom() - 9.0), Align2::LEFT_CENTER, date(first), reg(10.0), MUTED);
        p.text(Pos2::new(plot.right(), rect.bottom() - 9.0), Align2::RIGHT_CENTER, date(today), reg(10.0), MUTED);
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
            let text = [part(&vend, "Verkauf"), part(&buy, "Ankauf")].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            let text = if text.is_empty() { format!("{}: keine Preise", date(n)) } else { format!("{}: {}", date(n), text) };
            p.text(Pos2::new(rect.right() - 8.0, rect.top() + 10.0), Align2::RIGHT_CENTER, text, reg(11.0), TEXT);
        }
    }

    /// Only on the PC that is the market server, and only while something is in the way of the
    /// others reaching it.
    fn server_notice(ui: &mut egui::Ui, st: &MarketState) {
        let (title, body) = match (&st.server, &st.funnel) {
            (ServerStatus::Failed(e), _) => ("Marktserver startet nicht", e.clone()),
            (ServerStatus::Running { .. }, FunnelState::NotInstalled) => {
                ("Marktserver nur auf diesem PC", "Für alle erreichbar wird er mit Tailscale (kostenlos, tailscale.com). Danach Grindwatch neu starten.".to_string())
            }
            (ServerStatus::Running { .. }, FunnelState::NotConnected) => {
                ("Marktserver nur auf diesem PC", "Tailscale ist nicht angemeldet oder nicht verbunden. Sobald es verbunden ist, auf „Erneut versuchen“ klicken.".to_string())
            }
            (ServerStatus::Running { .. }, FunnelState::NeedsApproval(_)) => {
                ("Ein Klick fehlt noch", "Funnel einmal in deinem Tailscale-Konto erlauben. Danach ist der Server von selbst für alle erreichbar.".to_string())
            }
            (ServerStatus::Running { .. }, FunnelState::Failed(e)) => ("Marktserver nur auf diesem PC", format!("Tailscale Funnel: {}", e)),
            _ => return,
        };
        ui.add_space(12.0);
        Self::notice(ui, title, &body, WARN);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if let FunnelState::NeedsApproval(link) = &st.funnel {
                ui.hyperlink_to(RichText::new("Funnel erlauben").font(reg(12.5)), link);
                ui.add_space(8.0);
            }
            if matches!(st.server, ServerStatus::Running { .. }) && ui.button(RichText::new("Erneut versuchen").font(reg(12.0))).clicked() {
                market::retry_funnel();
            }
        });
    }

    /// One quiet line about sharing: the shops opened in the game always go to the market.
    fn share_footer(ui: &mut egui::Ui) {
        ui.label(RichText::new("Shops, die du im Spiel öffnest, teilt Grindwatch automatisch.").font(reg(11.0)).color(MUTED)).on_hover_text(SHARE_NOTE);
    }
}
