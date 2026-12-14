//! The price alarms of `grindwatch::pricealarm` in the window: the list on the market page, the
//! field on an item's page, and the small window that pops up over everything when a price is
//! found. Part of `market_ui`, whose palette and words for a store it shares.

use super::*;
use grindwatch::{itemsearch, pricealarm, sound};

/// What the player is typing.
#[derive(Default)]
pub(super) struct Form {
    /// The list of alarms is unfolded.
    open: bool,
    item: String,
    price: String,
    /// The price typed on an item's page, and the item it was typed for.
    quick: (String, String),
    /// Why the last alarm was not added.
    note: Option<String>,
}

fn title() -> &'static str {
    tr!("Preisalarm")
}

fn price_hint() -> &'static str {
    tr!("max. Zeny")
}

/// The item as the market names it, for what was typed: a name the game or the market knows, a
/// refine in front kept ("+7 blade" → "+7 Blade").
fn known_item(typed: &str, market: &[(String, u64)]) -> Option<String> {
    let (refine, base) = grindwatch::market::split_refine(typed.trim());
    let want = itemsearch::norm(base);
    if want.is_empty() {
        return None;
    }
    let found = market
        .iter()
        .map(|(n, _)| grindwatch::market::split_refine(n).1)
        .find(|n| itemsearch::norm(n) == want)
        .map(str::to_string)
        .or_else(|| itemsearch::catalog().iter().find(|n| itemsearch::norm(n) == want).cloned())?;
    Some(match refine {
        Some(r) => format!("+{r} {found}"),
        None => found,
    })
}

/// A field of the price alarms.
fn field(ui: &mut egui::Ui, id: &str, text: &mut String, hint: &str, width: f32) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).id(egui::Id::new(id)).hint_text(hint).desired_width(width).font(reg(13.0)).margin(egui::Margin::symmetric(8, 5)))
}

fn entered(ui: &egui::Ui, r: &egui::Response) -> bool {
    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

impl MarketUi {
    /// The alarms, on top of the market page: one line, unfolded on a click.
    pub(super) fn alarm_box(&mut self, ui: &mut egui::Ui, st: &MarketState) {
        let alarms = pricealarm::alarms();
        let active = alarms.iter().filter(|a| a.on).count();
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let head = ui.horizontal(|ui| {
                ui.label(RichText::new(title()).font(semi(14.0)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mark = if self.alarm.open { "⏷" } else { "⏵" };
                    let n = if active == 0 { tr!("keiner aktiv").to_string() } else { trf!("{} aktiv", active) };
                    ui.label(RichText::new(format!("{n}  {mark}")).font(reg(12.0)).color(if active == 0 { MUTED } else { GOOD }));
                });
            });
            if ui.interact(head.response.rect, egui::Id::new("alarm_head"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.alarm.open = !self.alarm.open;
            }
            if !self.alarm.open {
                return;
            }
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(tr!("Sobald irgendein Grindwatch-Nutzer das Item in einem Verkaufsstand zu deinem Preis oder billiger sieht, kommt ein Ton und ein Fenster mit Händler und /navi.")).font(reg(11.5)).color(MUTED)).wrap());
            ui.add_space(6.0);
            let mut changed: Option<Vec<pricealarm::Alarm>> = None;
            for (i, a) in alarms.iter().enumerate() {
                ui.horizontal(|ui| {
                    let mut on = a.on;
                    if ui.checkbox(&mut on, "").on_hover_text(tr!("Alarm an oder aus")).changed() {
                        let mut list = alarms.clone();
                        list[i].on = on;
                        changed = Some(list);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text(tr!("Alarm löschen")).clicked() {
                            let mut list = alarms.clone();
                            list.remove(i);
                            changed = Some(list);
                        }
                        ui.label(RichText::new(trf!("bis {} z", fmt_int(a.max_price))).font(semi(12.5)).color(BASE));
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(&a.item).font(reg(13.0)).color(if a.on { TEXT } else { MUTED })).truncate());
                        });
                    });
                });
            }
            if let Some(list) = changed {
                pricealarm::change(list);
            }
            ui.add_space(4.0);
            // Names the market has, for the suggestions and the spelling.
            let market: Vec<(String, u64)> = match &st.search.result {
                Some(Ok(hits)) => hits.iter().map(|h| (h.item.clone(), h.count)).collect(),
                _ => Vec::new(),
            };
            let mut add = false;
            ui.horizontal(|ui| {
                let wide = (ui.available_width() - 190.0).max(100.0);
                let item = field(ui, "alarm_item", &mut self.alarm.item, tr!("Item, z. B. Elunium"), wide);
                if item.changed() {
                    self.alarm.note = None;
                }
                let price = field(ui, "alarm_price", &mut self.alarm.price, price_hint(), 100.0);
                add = entered(ui, &price) || ui.button(RichText::new(tr!("Anlegen")).font(reg(12.5))).clicked();
            });
            let typed = self.alarm.item.trim().to_string();
            if typed.chars().count() >= 2 && known_item(&typed, &market).is_none() {
                ui.horizontal_wrapped(|ui| {
                    for (name, _) in itemsearch::search(&typed, &market, 6) {
                        if ui.button(RichText::new(&name).font(reg(11.5))).clicked() {
                            self.alarm.item = name;
                            ui.memory_mut(|m| m.request_focus(egui::Id::new("alarm_price")));
                        }
                    }
                });
            }
            if add {
                match (known_item(&typed, &market), pricealarm::parse_price(&self.alarm.price)) {
                    (None, _) => self.alarm.note = Some(tr!("Dieses Item kennt Grindwatch nicht: nimm einen der Vorschläge.").to_string()),
                    (_, None) => self.alarm.note = Some(tr!("Preis nicht verstanden, z. B. 5000, 300k oder 1,5m.").to_string()),
                    (Some(item), Some(price)) => {
                        if pricealarm::set(&item, price) {
                            (self.alarm.item, self.alarm.price, self.alarm.note) = (String::new(), String::new(), None);
                        } else {
                            self.alarm.note = Some(trf!("Höchstens {} Alarme.", pricealarm::MAX_ALARMS));
                        }
                    }
                }
            }
            if let Some(note) = &self.alarm.note {
                ui.add(egui::Label::new(RichText::new(note).font(reg(11.5)).color(WARN)).wrap());
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let mut on = pricealarm::sound_wanted();
                if ui.checkbox(&mut on, RichText::new(tr!("Ton")).font(reg(12.0)).color(TEXT)).changed() {
                    pricealarm::set_sound(on);
                }
                if ui.button(RichText::new(tr!("Ton anhören")).font(reg(11.5))).clicked() {
                    sound::preview(sound::Sound::PriceAlarm);
                }
            });
        });
    }

    /// On an item's page: the alarm for this item, or a field to set one.
    pub(super) fn alarm_of_item(&mut self, ui: &mut egui::Ui, item: &str) {
        let alarms = pricealarm::alarms();
        ui.horizontal(|ui| {
            if let Some(a) = alarms.iter().find(|a| a.on && a.item.eq_ignore_ascii_case(item)) {
                ui.label(RichText::new(trf!("Preisalarm bis {} z", fmt_int(a.max_price))).font(semi(12.5)).color(GOOD));
                if ui.button(RichText::new(tr!("Alarm löschen")).font(reg(11.5))).clicked() {
                    pricealarm::change(alarms.iter().filter(|a| !a.item.eq_ignore_ascii_case(item)).cloned().collect());
                }
                return;
            }
            if self.alarm.quick.0 != item {
                self.alarm.quick = (item.to_string(), String::new());
            }
            let price = field(ui, "alarm_quick", &mut self.alarm.quick.1, price_hint(), 130.0);
            let go = entered(ui, &price) || ui.button(RichText::new(tr!("Preisalarm setzen")).font(reg(12.0))).clicked();
            if go {
                match pricealarm::parse_price(&self.alarm.quick.1) {
                    Some(p) => {
                        if pricealarm::set(item, p) {
                            self.alarm.quick.1.clear();
                        } else {
                            // The list is full: said where the alarms are.
                            self.alarm.open = true;
                            self.alarm.note = Some(trf!("Höchstens {} Alarme.", pricealarm::MAX_ALARMS));
                        }
                    }
                    None => {
                        price.request_focus();
                    }
                }
            }
        });
    }
}

const WINDOW_WIDTH: f32 = 360.0;
const CARD_HEIGHT: f32 = 112.0;
const CARDS_SHOWN: usize = 4;

/// The window of the stores found, while there are any: over everything, in the lower right
/// corner, without taking the focus from the game.
pub(in super::super) fn alarm_window(ctx: &egui::Context, own: Vec<String>) {
    pricealarm::set_own_names(own);
    let hits = pricealarm::pending();
    if hits.is_empty() {
        return;
    }
    let size = Vec2::new(WINDOW_WIDTH, 40.0 + CARD_HEIGHT * hits.len().min(CARDS_SHOWN) as f32);
    let screen = ctx.input(|i| i.viewport().monitor_size).unwrap_or(Vec2::new(1920.0, 1080.0));
    let builder = egui::ViewportBuilder::default()
        .with_title(tr!("Grindwatch Preisalarm"))
        .with_always_on_top()
        .with_active(false)
        .with_resizable(false)
        .with_minimize_button(false)
        .with_maximize_button(false)
        .with_position(Pos2::new((screen.x - size.x - 16.0).max(0.0), (screen.y - size.y - 100.0).max(0.0)))
        .with_inner_size(size);
    let id = egui::ViewportId::from_hash_of("grindwatch_price_alarm");
    ctx.show_viewport_deferred(id, builder, |ui, _| paint(ui));
    // A store found while the window is open: drawn at once, and "gerade eben" grows old.
    ctx.request_repaint_of(id);
}

/// The list of alarms unfolded with `typed` in its field, and the window's cards for `hits`, as
/// pictures (`market_ui::tests::price_alarm_picture`).
#[cfg(test)]
pub(super) fn for_picture(ui: &mut egui::Ui, m: &mut MarketUi, st: &MarketState, typed: &str, hits: &[pricealarm::Hit]) {
    m.alarm.open = true;
    m.alarm.item = typed.to_string();
    m.alarm_box(ui, st);
    ui.add_space(12.0);
    m.alarm_of_item(ui, "Oridecon");
    ui.add_space(12.0);
    ui.allocate_ui(Vec2::new(WINDOW_WIDTH - 16.0, 0.0), |ui| hit_cards(ui, hits));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_item_is_named_as_the_market_names_it() {
        let market = vec![("+7 Blade".to_string(), 3)];
        assert_eq!(known_item("elunium", &[]).as_deref(), Some("Elunium"));
        assert_eq!(known_item(" blade ", &market).as_deref(), Some("Blade"));
        assert_eq!(known_item("+9 blade", &market).as_deref(), Some("+9 Blade"));
        assert_eq!(known_item("Elunlum", &[]), None);
        assert_eq!(known_item("", &[]), None);
    }
}

fn paint(ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if ctx.input(|i| i.viewport().close_requested()) {
        pricealarm::dismiss_all();
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    egui::CentralPanel::no_frame().frame(egui::Frame::NONE.fill(BG).inner_margin(8)).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| hit_cards(ui, &pricealarm::pending()));
    });
}

/// The window's heading and one card per store found.
fn hit_cards(ui: &mut egui::Ui, hits: &[pricealarm::Hit]) {
    let ctx = ui.ctx().clone();
    let again = || ctx.request_repaint_of(egui::ViewportId::ROOT);
    let copied_key = egui::Id::new("alarm_navi_copied");
    let copied = ctx.data(|d| d.get_temp::<(String, Instant)>(copied_key)).filter(|(_, t)| t.elapsed() < NAVI_COPIED_FOR).map(|(c, _)| c);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title()).font(semi(14.0)).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let word = if hits.len() > 1 { trf!("Alle {} schließen", hits.len()) } else { tr!("Schließen").to_string() };
            if ui.button(RichText::new(word).font(reg(11.5))).clicked() {
                pricealarm::dismiss_all();
                again();
            }
        });
    });
    for h in hits {
        let o = &h.offer;
        egui::Frame::NONE.fill(SURFACE).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("×").font(reg(15.0)).color(MUTED)).frame(false)).on_hover_text(tr!("Schließen")).clicked() {
                        pricealarm::dismiss(h.id);
                        again();
                    }
                    ui.label(RichText::new(format!("{} z", fmt_int(o.price))).font(semi(15.0)).color(BASE));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&o.item).font(semi(14.0)).color(TEXT)).truncate());
                    });
                });
            });
            let who = match (o.merchant.trim(), o.shop.trim()) {
                ("", "") => String::new(),
                ("", s) => trf!("Laden „{}“", s),
                (m, "") => trf!("Händler {}", m),
                (m, s) => trf!("Händler {}, Laden „{}“", m, s),
            };
            ui.add(egui::Label::new(RichText::new(who).font(reg(12.0)).color(TEXT)).truncate());
            let mut rest: Vec<String> = offer_place(o).into_iter().collect();
            if let Some(n) = o.amount {
                rest.push(trf!("{} Stück", fmt_int(n as u64)));
            }
            let options: Vec<&str> = o.cards.iter().chain(&o.affixes).map(String::as_str).collect();
            if !options.is_empty() {
                rest.push(options.join(", "));
            }
            rest.push(ago(o.seen_at));
            let line = rest.join(" · ");
            ui.add(egui::Label::new(RichText::new(&line).font(reg(11.0)).color(MUTED)).truncate()).on_hover_text(&line);
            if let Some(cmd) = offer_navi(o) {
                if navi_button(ui, &cmd, copied.as_deref() == Some(cmd.as_str()), 11.5, navi_tip()) {
                    ctx.data_mut(|d| d.insert_temp(copied_key, (cmd, Instant::now())));
                }
            }
        });
        ui.add_space(4.0);
    }
}
