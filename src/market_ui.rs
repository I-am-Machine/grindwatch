//! The "Markt" page: prices of the player stores from the market server (search, current prices
//! of vending shops and buying stores, a chart of the daily medians), the sharing settings and
//! the server of this PC. Also keeps the market prices of the price list up to date.

use super::{fmt_int, reg, semi, zeny_short, App, BAD, BASE, BG, GOOD, JOB, LINE, MUTED, SURFACE, TEXT, WARN};
use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use grindwatch::market::{self, HistoryDay, ItemDetail, KindStats, MarketState, ServerStatus};
use std::time::{Duration, Instant};

/// The search goes out once the typing paused this long.
const TYPE_PAUSE: Duration = Duration::from_millis(350);
/// Market prices of the price list are asked again after this long (the market thread keeps
/// them longer when nothing changed).
const ASK_EVERY: Duration = Duration::from_secs(60);
pub(super) const SHARE_NOTE: &str = "Gesendet werden Item, Preis, Menge, Art des Shops (Verkauf oder Ankauf), Map, Zeit und der Titel fremder Shops. Keine Spielernamen.";

#[derive(Default)]
pub(super) struct MarketUi {
    query: String,
    /// The highlighted suggestion (arrow keys), and the names the server has prices of
    /// (name, number of prices, last seen) as learnt from its answers.
    cursor: usize,
    known: Vec<(String, u64, i64)>,
    typed_at: Option<Instant>,
    sent_query: Option<String>,
    selected: Option<String>,
    settings_open: bool,
    /// Text fields while they are edited (`None`: shown from the settings).
    url: Option<String>,
    upload_key: Option<String>,
    bind: Option<String>,
    server_key: Option<String>,
    /// The market thread's state as last copied, and its version.
    state: Option<MarketState>,
    state_ver: u64,
    /// Market prices copied into the price book at this version.
    synced_ver: u64,
    /// When the price list's market prices were last asked for, and for how many items.
    asked: Option<(Instant, usize)>,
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

/// "2026-10-13" → "13.10."
fn short_date(d: &str) -> String {
    let p: Vec<&str> = d.split('-').collect();
    match p.as_slice() {
        [_, m, day] => format!("{}.{}.", day, m),
        _ => d.to_string(),
    }
}

fn day_number(d: &str) -> Option<i64> {
    let date = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()?;
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp().div_euclid(86_400))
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
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Markt").font(semi(18.0)).color(TEXT));
        ui.add(
            egui::Label::new(
                RichText::new("Preise aus Verkaufsständen und Kauf-Shops anderer Spieler, gesammelt von allen Trackern, die Marktpreise teilen.").font(reg(12.0)).color(MUTED),
            )
            .wrap(),
        );
        let st = self.market_state();
        let have_server = market::server_url(&st.cfg, None).is_some() || matches!(st.server, ServerStatus::Running { .. });
        ui.add_space(8.0);
        if !have_server {
            Self::notice(
                ui,
                "Noch kein Marktserver eingestellt",
                "Unter Einstellungen die Adresse des Marktservers eintragen. Bis dahin warten gelesene Preise auf diesem PC.",
                WARN,
            );
            ui.add_space(8.0);
        }
        self.market_search(ui, &st);
        if let Some(item) = self.market.selected.clone() {
            ui.add_space(10.0);
            self.market_detail(ui, &st, &item);
        }
        ui.add_space(14.0);
        if Self::fold_button(ui, "Einstellungen", self.market.settings_open).clicked() {
            self.market.settings_open = !self.market.settings_open;
        }
        if self.market.settings_open {
            ui.add_space(4.0);
            self.market_settings(ui, &st);
        } else if st.cfg.share {
            ui.add(egui::Label::new(RichText::new(format!("Marktpreise teilen ist an. {}", SHARE_NOTE)).font(reg(11.5)).color(MUTED)).wrap());
        }
        ui.add_space(8.0);
    }

    fn market_search(&mut self, ui: &mut egui::Ui, st: &MarketState) {
        // The search field: a magnifier and the text, in a rounded frame.
        let mut submit = false;
        let (up, down, enter) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter)));
        let resp = egui::Frame::NONE
            .fill(BG)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(10)
            .inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 6 })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    let p = ui.painter();
                    p.circle_stroke(r.center() + Vec2::new(-1.5, -1.5), 5.5, Stroke::new(1.8, MUTED));
                    p.line_segment([r.center() + Vec2::new(2.5, 2.5), r.center() + Vec2::new(7.0, 7.0)], Stroke::new(2.0, MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.market.query)
                            .id(egui::Id::new("market_query"))
                            .hint_text(RichText::new("Item suchen, z. B. Elu").color(MUTED))
                            .frame(egui::Frame::NONE)
                            .desired_width(ui.available_width())
                            .font(reg(15.0)),
                    )
                })
                .inner
            })
            .inner;
        if resp.changed() {
            self.market.typed_at = Some(Instant::now());
            self.market.cursor = 0;
            if self.market.selected.as_deref() != Some(self.market.query.trim()) {
                self.market.selected = None;
            }
        }
        let q = self.market.query.trim().to_string();
        // The server is asked for the names it has prices of: all of them (the most priced
        // first) when the page opens, then what matches the typed text once the typing paused.
        // The suggestions are ranked here, so a typo still finds the item.
        if self.market.sent_query.is_none() && q.is_empty() {
            self.market.sent_query = Some(String::new());
            market::search("");
        }
        let paused = self.market.typed_at.is_none_or(|t| t.elapsed() >= TYPE_PAUSE);
        if paused && !q.is_empty() && self.market.sent_query.as_deref() != Some(q.as_str()) {
            self.market.sent_query = Some(q.clone());
            market::search(&q);
        }
        if !paused {
            ui.ctx().request_repaint_after(TYPE_PAUSE);
        }
        if let Some(Ok(hits)) = &st.search.result {
            for h in hits {
                match self.market.known.iter_mut().find(|k| k.0 == h.item) {
                    Some(k) => *k = (h.item.clone(), h.count, h.last_seen),
                    None => self.market.known.push((h.item.clone(), h.count, h.last_seen)),
                }
            }
        }
        if q.is_empty() || self.market.selected.as_deref() == Some(q.as_str()) {
            return;
        }
        // Only items the market has prices of: what can really be bought or sold in a store.
        let market: Vec<(String, u64)> = self.market.known.iter().filter(|k| k.1 > 0).map(|k| (k.0.clone(), k.1)).collect();
        let hits = grindwatch::itemsearch::rank_in(&q, &market, 10);
        ui.add_space(4.0);
        if hits.is_empty() {
            let text = if st.search.busy || !paused {
                "Suche…".to_string()
            } else if market.is_empty() {
                "Noch keine Marktpreise gesammelt. Sobald Shops gelesen wurden, findest du die Items hier.".to_string()
            } else {
                format!("Keine Marktpreise zu „{}“.", q)
            };
            ui.add(egui::Label::new(RichText::new(text).font(reg(12.5)).color(MUTED)).wrap());
            return;
        }
        // Arrow keys move the highlight, Enter opens it.
        if down {
            self.market.cursor = (self.market.cursor + 1).min(hits.len() - 1);
        }
        if up {
            self.market.cursor = self.market.cursor.saturating_sub(1);
        }
        if enter && resp.lost_focus() {
            submit = true;
        }
        let cursor = self.market.cursor.min(hits.len() - 1);
        let mut chosen: Option<String> = None;
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
            for (k, (name, count)) in hits.iter().enumerate() {
                let (r, row) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
                let p = ui.painter();
                if k == cursor || row.hovered() {
                    p.rect_filled(r, CornerRadius::same(7), LINE);
                }
                // The name with the typed part in the accent colour.
                let lower = name.to_lowercase();
                let at = lower.find(&q.to_lowercase());
                let mut job = egui::text::LayoutJob::default();
                let plain = egui::TextFormat { font_id: reg(13.5), color: TEXT, ..Default::default() };
                let strong = egui::TextFormat { font_id: semi(13.5), color: BASE, ..Default::default() };
                match at.filter(|a| name.is_char_boundary(*a) && name.is_char_boundary(*a + q.len())) {
                    Some(a) => {
                        job.append(&name[..a], 0.0, plain.clone());
                        job.append(&name[a..a + q.len()], 0.0, strong);
                        job.append(&name[a + q.len()..], 0.0, plain);
                    }
                    None => job.append(name, 0.0, plain),
                }
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                p.galley(Pos2::new(r.left() + 10.0, r.center().y - galley.size().y / 2.0), galley, TEXT);
                let info = match self.market.known.iter().find(|k| &k.0 == name) {
                    Some((_, c, seen)) if *count > 0 => format!("{} {} · {}", fmt_int(*c), if *c == 1 { "Preis" } else { "Preise" }, ago(*seen)),
                    _ => "noch keine Preise".to_string(),
                };
                p.text(Pos2::new(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, info, reg(11.5), if *count > 0 { GOOD } else { MUTED });
                if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    chosen = Some(name.clone());
                }
            }
        });
        if submit {
            chosen = Some(hits[cursor].0.clone());
        }
        if let Some(name) = chosen {
            self.market.query = name.clone();
            self.market.selected = Some(name.clone());
            market::detail(&name);
        }
    }

    fn market_detail(&mut self, ui: &mut egui::Ui, st: &MarketState, item: &str) {
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(item).font(semi(15.0)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("×").font(reg(14.0)).color(MUTED)).frame(false)).on_hover_text("Schließen").clicked() {
                        self.market.selected = None;
                    }
                    if ui.add(egui::Button::new(RichText::new("Neu laden").font(reg(11.5)).color(MUTED)).frame(false)).clicked() {
                        market::detail(item);
                    }
                });
            });
            // The NPC price is always known: what the item brings at any NPC, as a floor.
            static NPC: std::sync::OnceLock<grindwatch::loot::Prices> = std::sync::OnceLock::new();
            if let Some((_, npc)) = NPC.get_or_init(grindwatch::loot::Prices::embedded).exact(item).filter(|p| p.1 > 0) {
                ui.label(RichText::new(format!("NPC-Preis {} z", fmt_int(npc as u64))).font(reg(12.5)).color(MUTED));
            }
            let detail = (st.detail.key == item).then_some(&st.detail);
            match detail.and_then(|d| if d.busy { None } else { d.result.as_ref() }) {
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
                    ui.label(RichText::new(e).font(reg(12.0)).color(BAD));
                }
                Some(Ok(d)) => Self::market_prices(ui, d),
            }
        });
    }

    fn market_prices(ui: &mut egui::Ui, d: &ItemDetail) {
        ui.add_space(4.0);
        ui.columns(2, |cols| {
            Self::kind_card(&mut cols[0], "Verkaufsstände", "Spieler verkaufen", &d.prices.vending, BASE);
            Self::kind_card(&mut cols[1], "Kauf-Shops", "Spieler kaufen an", &d.prices.buying, JOB);
        });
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
        ui.label(RichText::new(zeny_short(week.median as f64)).font(semi(18.0)).color(TEXT))
            .on_hover_text(format!("Median der letzten 7 Tage: {} z", fmt_int(week.median)));
        let count = |n: u32| format!("{} {}", fmt_int(n as u64), if n == 1 { "Preis" } else { "Preise" });
        let line = |ui: &mut egui::Ui, label: &str, s: &market::Stats| {
            ui.label(RichText::new(format!("{}: {} · {}", label, zeny_short(s.median as f64), count(s.count))).font(reg(11.5)).color(MUTED))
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
            ui.label(RichText::new(format!("{} bis {}", zeny_short(week.min as f64), zeny_short(week.max as f64))).font(reg(11.5)).color(MUTED))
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

    /// A text field of the settings, applied when it loses the focus or with Enter.
    fn settings_field(ui: &mut egui::Ui, buf: &mut Option<String>, current: &str, hint: &str, password: bool, width: f32) -> Option<String> {
        let text = buf.get_or_insert_with(|| current.to_string());
        let resp = ui.add(egui::TextEdit::singleline(text).hint_text(RichText::new(hint).color(MUTED)).password(password).desired_width(width).font(reg(12.5)));
        if resp.lost_focus() {
            let v = text.trim().to_string();
            *buf = None;
            return (v != current).then_some(v);
        }
        if !resp.has_focus() && text != current {
            // Changed elsewhere (another field saved): show the saved value.
            *buf = None;
        }
        None
    }

    fn market_settings(&mut self, ui: &mut egui::Ui, st: &MarketState) {
        let mut cfg = st.cfg.clone();
        let mut changed = false;
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            changed |= ui
                .checkbox(&mut cfg.share, RichText::new("Marktpreise teilen").font(reg(13.0)).color(TEXT))
                .on_hover_text("Aus: Der Tracker liest keine Shops mehr, und was noch wartet, wird verworfen. Die Suche hier geht weiter.")
                .changed();
            ui.add(egui::Label::new(RichText::new(SHARE_NOTE).font(reg(11.5)).color(MUTED)).wrap());
            // What happened to the prices read on this PC.
            let mut status = format!("{} gelesen, {} gesendet, {} warten", fmt_int(st.taken), fmt_int(st.sent), fmt_int(st.pending as u64));
            let mut color = MUTED;
            if let Some((at, r)) = &st.upload {
                match r {
                    Ok(n) => status.push_str(&format!(". Zuletzt gesendet {} ({} neu)", ago(*at), n)),
                    Err(e) => {
                        status.push_str(&format!(". {} ({})", e, ago(*at)));
                        color = WARN;
                    }
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(status).font(reg(11.5)).color(color));
                if st.pending > 0 && cfg.share && ui.add(egui::Button::new(RichText::new("Jetzt senden").font(reg(11.5)).color(MUTED)).frame(false)).clicked() {
                    market::flush();
                }
            });
            ui.add_space(8.0);
            ui.label(RichText::new("Marktserver").font(reg(12.0)).color(MUTED));
            let env_url = std::env::var("GRINDWATCH_MARKET_URL").ok().filter(|u| !u.trim().is_empty());
            if let Some(u) = &env_url {
                ui.label(RichText::new(format!("{} (aus GRINDWATCH_MARKET_URL)", u)).font(reg(12.0)).color(TEXT));
            } else if let Some(v) = {
                let w = ui.available_width();
                // Empty: the common server named on the download page.
                let hint = market::default_server().map_or_else(|| "https://markt.beispiel.de".to_string(), |u| format!("{} (Standard)", u));
                Self::settings_field(ui, &mut self.market.url, &cfg.server_url, &hint, false, w)
            } {
                cfg.server_url = v;
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Schlüssel").font(reg(12.0)).color(MUTED))
                    .on_hover_text("Nur nötig, wenn der Marktserver einen Schlüssel für das Senden verlangt.");
                if let Some(v) = Self::settings_field(ui, &mut self.market.upload_key, &cfg.upload_key, "keiner", true, 160.0) {
                    cfg.upload_key = v;
                    changed = true;
                }
            });
            ui.add_space(10.0);
            changed |= ui
                .checkbox(&mut cfg.server_on, RichText::new("Marktserver auf diesem PC betreiben").font(reg(13.0)).color(TEXT))
                .on_hover_text("Dieser PC sammelt die Preise aller Tracker in markt.sqlite im Datenordner. Andere erreichen ihn über einen Tunnel, siehe docs/marktserver.md.")
                .changed();
            if cfg.server_on {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Adresse").font(reg(12.0)).color(MUTED));
                    if let Some(v) = Self::settings_field(ui, &mut self.market.bind, &cfg.server_bind, market::DEFAULT_BIND, false, 130.0) {
                        cfg.server_bind = if v.is_empty() { market::DEFAULT_BIND.to_string() } else { v };
                        changed = true;
                    }
                    ui.label(RichText::new("Schlüssel").font(reg(12.0)).color(MUTED)).on_hover_text("Tracker müssen ihn zum Senden mitschicken. Leer: jeder darf senden.");
                    if let Some(v) = Self::settings_field(ui, &mut self.market.server_key, &cfg.server_key, "keiner", true, 120.0) {
                        cfg.server_key = v;
                        changed = true;
                    }
                });
                let (text, color) = match &st.server {
                    ServerStatus::Running { addr, stored } => (format!("Läuft auf {}, {} Preise gespeichert", addr, fmt_int(*stored)), GOOD),
                    ServerStatus::Failed(e) => (format!("Startet nicht: {}", e), BAD),
                    ServerStatus::Off => ("Startet…".to_string(), MUTED),
                };
                ui.add(egui::Label::new(RichText::new(text).font(reg(11.5)).color(color)).wrap());
                use grindwatch::funnel::FunnelState;
                let (text, color) = match &st.funnel {
                    FunnelState::Off => (String::new(), MUTED),
                    FunnelState::Starting => ("Tailscale Funnel wird eingerichtet…".to_string(), MUTED),
                    FunnelState::NotInstalled => ("Von außen nicht erreichbar: Tailscale ist auf diesem PC nicht installiert (kostenlos auf tailscale.com).".to_string(), WARN),
                    FunnelState::NotConnected => ("Von außen nicht erreichbar: Tailscale ist nicht angemeldet oder nicht verbunden.".to_string(), WARN),
                    FunnelState::NeedsApproval(_) => ("Funnel muss einmal in deinem Tailscale-Konto erlaubt werden:".to_string(), WARN),
                    FunnelState::Public(url) => (format!("Von außen erreichbar unter {}", url), GOOD),
                    FunnelState::Failed(e) => (format!("Tailscale Funnel: {}", e), BAD),
                };
                if !text.is_empty() {
                    ui.add(egui::Label::new(RichText::new(text).font(reg(11.5)).color(color)).wrap());
                }
                if let FunnelState::NeedsApproval(link) = &st.funnel {
                    ui.horizontal(|ui| {
                        ui.hyperlink_to(RichText::new("Funnel erlauben").font(reg(12.0)), link);
                        if ui.button(RichText::new("Erneut versuchen").font(reg(12.0))).clicked() {
                            market::retry_funnel();
                        }
                    });
                }
                ui.add(
                    egui::Label::new(
                        RichText::new("Der Tracker auf diesem PC sendet direkt an diesen Server. Mit Tailscale macht Grindwatch ihn kostenlos von außen erreichbar, ohne Domain und ohne Router-Einstellungen.")
                            .font(reg(11.5))
                            .color(MUTED),
                    )
                    .wrap(),
                );
            }
        });
        if changed {
            market::set_config(cfg);
            if let Some(s) = self.market.state.as_mut() {
                s.cfg = market::state().map(|s| s.cfg).unwrap_or_default();
            }
        }
    }
}
