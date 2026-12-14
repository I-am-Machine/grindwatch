use grindwatch::telegram::SendResult;
use crate::engine::{prices_path, CharView, ClientState, InvView, Notice, PotWeightGap, Shared, StayView, Tone, WeightSource, UNNAMED};
use grindwatch::pricebook::PriceBook;
use grindwatch::config::{MapTotalShow, TelegramConfig};
use grindwatch::telegram::{Cmd, Notifier, Status};
use grindwatch::vitals::Vital;
use crate::platform;
use eframe::egui::{self, Align, Color32, CornerRadius, FontFamily, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use grindwatch::imageops::Rgba;
use grindwatch::killshare::KillSource;
use grindwatch::mobbars::COVERED;
use grindwatch::util::{fmt_compact, fmt_int};
use grindwatch::i18n::decimal;
use grindwatch::{tr, trf};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(26, 28, 48);
const SURFACE: Color32 = Color32::from_rgb(35, 38, 66);
const LINE: Color32 = Color32::from_rgb(52, 56, 92);
const TEXT: Color32 = Color32::from_rgb(233, 234, 244);
const MUTED: Color32 = Color32::from_rgb(150, 154, 186);
const BASE: Color32 = Color32::from_rgb(255, 173, 33);
const JOB: Color32 = Color32::from_rgb(123, 222, 231);
const GOOD: Color32 = Color32::from_rgb(108, 212, 154);
const WARN: Color32 = Color32::from_rgb(255, 196, 92);
const BAD: Color32 = Color32::from_rgb(255, 107, 94);
/// The Telegram page's accent (the paper plane's blue) and the edge of its cards.
const TG: Color32 = Color32::from_rgb(84, 169, 235);
/// WhatsApp's green, for its logo and button.
const WA: Color32 = Color32::from_rgb(37, 211, 102);
const CARD_EDGE: Color32 = Color32::from_rgb(45, 49, 82);
/// Filled buttons of the Telegram page: deep enough for white text.
const TG_FILL: Color32 = Color32::from_rgb(36, 129, 204);
const HP: Color32 = Color32::from_rgb(92, 214, 92);
const SP: Color32 = Color32::from_rgb(86, 150, 255);
/// Marks the elemental converters where only a dot tells what a number is (the overlays).
const CONV: Color32 = Color32::from_rgb(222, 132, 232);
/// Marks the arrows counted on the shortcut bar.
const ARROWS: Color32 = Color32::from_rgb(214, 170, 96);

fn all_chars() -> &'static str {
    tr!("Alle Charaktere")
}

/// How a character gets its picture.
fn portrait_how() -> &'static str {
    tr!("Der Tracker holt sich das Bild selbst aus dem Spiel, sobald der Char beim Farmen einmal frei von vorne zu sehen ist. Sofort und am schärfsten geht es mit dem Ausrüstungsfenster (Alt+Q), etwa 10 Sekunden offen lassen.")
}

/// A text as a label: its first letter capital (the translations of some words are lower case
/// for sentences).
fn cap(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The name of a character as shown: the engine's placeholder while it is read, in the language.
fn shown_name(name: &str) -> &str {
    if name == UNNAMED {
        tr!("Name wird erkannt…")
    } else {
        name
    }
}

/// Width the buttons and the character list on the right of the header take, with some space.
const HEADER_RIGHT: f32 = 644.0;
const REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.otf");
const SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.otf");
const ICON: &[u8] = include_bytes!("../assets/icon_128.png");

fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semi".into()))
}

fn reg(size: f32) -> FontId {
    FontId::proportional(size)
}

fn tone_color(t: Tone) -> Color32 {
    match t {
        Tone::Good => GOOD,
        Tone::Warn => WARN,
        Tone::Bad => BAD,
        Tone::Quiet => MUTED,
    }
}

fn duration_text(secs: f64) -> String {
    let m = (secs / 60.0).round() as i64;
    if m < 60 {
        format!("{} min", m.max(0))
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

/// A potion cell (`hp`: heal potions, else SP potions): count of all items of that kind
/// together, how long they last at the current pace, colour and tooltip.
fn pots_cell(c: &CharView, hp: bool) -> (String, String, Color32, String) {
    let what = if hp { tr!("Heal-Pots") } else { tr!("SP-Pots") };
    if c.pots_dry && !hp {
        return (
            tr!("alle?").into(),
            tr!("SP leer").into(),
            BAD,
            tr!("Die SP sind leer und es kommt keine EXP mehr, obwohl Autohunt an ist: die SP-Pots sind vermutlich alle. Gezählt werden konnten sie nicht, weil das Inventar zu war.").into(),
        );
    }
    let (stock, items) = if hp { (c.heal, &c.heal_items) } else { (c.pots, &c.pot_items) };
    // Which items: known ones by name, the others as "Item" (the inventory shows icons only).
    let parts: Vec<String> = items.iter().filter_map(|p| p.count.map(|n| format!("{} {}", p.name.unwrap_or(tr!("Item")), fmt_int(n as u64)))).collect();
    let kind = if hp { grindwatch::prognose::Kind::Hp } else { grindwatch::prognose::Kind::Sp };
    let rule = trf!(
        "Verbrauch pro Stunde: die Stück, die der Autopot beim Farmen genommen hat (bis 3 Stunden zurück), ÷ die Zeit seit dem ersten davon (mindestens 15 Minuten), verrechnet mit dem früheren Verbrauch dieses Chars, der wie {:.0} Minuten Messung zählt.",
        grindwatch::verbrauch::PRIOR_POTS / 60.0
    );
    stock_cell(what, stock, &parts, trf!("Der Autopot nimmt {} dieses Chars, sie waren aber noch nicht im offenen Inventar zu sehen.", what), &rule, learnt_line(c, kind))
}

/// The converter cell, like the potion cells: all elements the autohunt uses together. How
/// long they last is the game's: one lasts 20 minutes.
fn conv_cell(c: &CharView) -> (String, String, Color32, String) {
    let parts: Vec<String> = c.conv_items.iter().filter_map(|p| p.count.map(|n| format!("{} {}", p.element.short(), fmt_int(n as u64)))).collect();
    let mins = grindwatch::pots::CONVERTER_SECS / 60.0;
    let why = trf!(
        "Ein Converter hält {:.0} Minuten (Item-Text des Spiels), beim Farmen nimmt der Autohunt also {:.0} pro Stunde. Dazu kommt der Rest des gerade laufenden.",
        mins,
        60.0 / mins
    );
    stock_cell(tr!("Converter"), c.conv, &parts, tr!("Der Autohunt nimmt Converter, sie waren aber noch nicht im offenen Inventar zu sehen.").to_string(), &why, None)
}

/// The arrow cell: the arrows on the shortcut bar, all slots together, like the potion cells.
/// The count is as old as the last look at the bar: covered for a while, it says so.
fn arrows_cell(c: &CharView) -> (String, String, Color32, String) {
    let Some((count, rate, age)) = c.arrows else {
        return ("–".to_string(), String::new(), MUTED, tr!("Noch keine Pfeile auf der Skillleiste gesehen.").to_string());
    };
    let left = rate.filter(|r| *r > 0.0).map(|r| count as f64 / r * 3600.0);
    let color = match left {
        _ if count == 0 => BAD,
        Some(s) if s < 3600.0 => BAD,
        Some(s) if s < 3.0 * 3600.0 => WARN,
        _ => TEXT,
    };
    let sub = if age > 900.0 {
        tr!("Leiste verdeckt").to_string()
    } else if count == 0 {
        tr!("alle").to_string()
    } else {
        left.map_or(String::new(), |s| trf!("reicht ~{}", duration_short(s)))
    };
    let parts: Vec<String> = c.arrow_items.iter().filter_map(|p| p.count.map(|n| format!("{} {}", p.name.unwrap_or(tr!("Pfeile")), fmt_int(n as u64)))).collect();
    let mut tip = trf!("{} Pfeile auf der Skillleiste", fmt_int(count as u64));
    if !parts.is_empty() {
        tip.push_str(&format!(": {}", parts.join(", ")));
    }
    tip.push('.');
    match (rate, left) {
        (Some(r), Some(s)) => tip.push_str(&trf!(
            "\nRechnung: {} Pfeile ÷ {} pro Stunde = reicht {}.\nVerbrauch pro Stunde: die verschossenen Pfeile der letzten Stunde ÷ die Zeit seit dem ersten davon (mindestens 10 Minuten).",
            fmt_int(count as u64),
            fmt_int(r.round() as u64),
            duration_text(s)
        )),
        (Some(r), None) => tip.push_str(&trf!("\nVerbrauch beim Farmen: {}/h", fmt_int(r.round() as u64))),
        (None, _) => tip.push_str(tr!("\nDer Verbrauch zeigt sich nach ein paar Minuten Farmen. Dann: Pfeile ÷ Verbrauch pro Stunde = wie lange sie reichen.")),
    }
    if age > 900.0 {
        tip.push_str(&trf!("\nZuletzt vor {} gesehen: die Skillleiste muss zu sehen sein (nicht von Fenstern verdeckt).", duration_short(age)));
    }
    (fmt_int(count as u64), sub, color, tip)
}

/// A cell for something used up while hunting (potions, converters): the count of all its items
/// together (`parts`: each of them), how long they last at the current pace, colour and tooltip.
/// `rule`: how the use per hour comes about.
fn stock_cell(what: &str, stock: Option<(u32, Option<f64>, f64)>, parts: &[String], unseen: String, rule: &str, learnt: Option<String>) -> (String, String, Color32, String) {
    match stock {
        Some((count, rate, age)) => {
            let left = rate.filter(|r| *r > 0.0).map(|r| count as f64 / r * 3600.0);
            let color = match left {
                _ if count == 0 => BAD,
                Some(s) if s < 3600.0 => BAD,
                Some(s) if s < 3.0 * 3600.0 => WARN,
                _ => TEXT,
            };
            // An old count (inventory closed): no warning can come, so say so where it is seen.
            let sub = if age > 900.0 {
                tr!("Inventar zu").to_string()
            } else if count == 0 {
                tr!("alle").to_string()
            } else {
                left.map_or(String::new(), |s| trf!("reicht ~{}", duration_short(s)))
            };
            let mut tip = trf!("{} {} im Inventar", fmt_int(count as u64), what);
            if !parts.is_empty() {
                tip.push_str(&format!(": {}", parts.join(", ")));
            }
            if let Some(r) = rate {
                tip.push_str(&trf!(", verbraucht etwa {:.0} pro Stunde beim Farmen", r));
            }
            if age > 120.0 {
                tip.push_str(&trf!(
                    ". Zuletzt gesehen vor {}. Gezählt und gewarnt wird nur, solange das Inventar im Tab mit den Tränken offen ist.",
                    duration_short(age)
                ));
            }
            if !tip.ends_with('.') {
                tip.push('.');
            }
            match (rate, left) {
                (Some(r), Some(s)) => tip.push_str(&trf!("\nRechnung: {} Stück ÷ {} pro Stunde = reicht {}.", fmt_int(count as u64), rate_num(r), duration_text(s))),
                _ if count > 0 => tip.push_str(tr!("\nWie lange sie reichen, zeigt sich, sobald ein paar beim Farmen genommen wurden: Anzahl ÷ Verbrauch pro Stunde.")),
                _ => {}
            }
            tip.push('\n');
            tip.push_str(rule);
            if let Some(l) = learnt {
                tip.push('\n');
                tip.push_str(&l);
            }
            (fmt_int(count as u64), sub, if age > 900.0 { MUTED } else { color }, tip)
        }
        None => ("–".into(), tr!("noch nicht gesehen").into(), MUTED, unseen),
    }
}

/// What to tell about the inventory window of a hunting character: closed, or another tab in
/// front, for a minute or longer (a quick look elsewhere is fine). Out of pots mode only a closed
/// inventory matters: the weight shows on every tab.
fn inv_hint(c: &CharView) -> Option<&'static str> {
    // The classic look: the weight is in the full Basic Information window only.
    if c.weight_hidden {
        return Some(if c.basic_short {
            tr!("Gewicht nicht lesbar: das Basic-Information-Fenster ist klein. Bitte groß machen (runder Knopf oben rechts im Fenster).")
        } else if c.basic_bar_over {
            tr!("Gewicht verdeckt: die Skill-Leiste liegt über dem Basic-Information-Fenster. Bitte die Leiste oder das Fenster zur Seite schieben, so dass die Zeile mit dem Gewicht frei ist.")
        } else if c.basic_open {
            tr!("Gewicht verdeckt: das Basic-Information-Fenster ist offen, aber über den Zahlen des Gewichts liegt etwas, meist der Mauszeiger des Spiels (er bleibt stehen, wo die Maus zuletzt im Spielfenster war). Bitte die Maus im Spielfenster kurz zur Seite bewegen.")
        } else {
            tr!("Gewicht nicht lesbar: bitte das Basic-Information-Fenster groß offen lassen (Alt+V).")
        });
    }
    if c.autohunt != Some(true) || c.inv_since < 60.0 {
        return None;
    }
    // The weight comes from the full Basic Information window, or the character loots nothing
    // and needs none: the inventory is needed for the potions only.
    let no_weight = c.weight_basic || c.loot_off;
    match c.inv_view {
        InvView::Closed if no_weight && c.pots_active => Some(tr!("Inventar zu: die Pots werden nicht gezählt. Bitte im Tab mit den Tränken offen lassen.")),
        InvView::Closed if no_weight && c.conv_on => Some(tr!("Inventar zu: die Converter werden nicht gezählt. Bitte im Tab mit den Tränken offen lassen.")),
        InvView::Closed if no_weight => None,
        InvView::Closed if c.pots_active => Some(tr!("Inventar zu: Pots und Gewicht werden nicht gelesen. Bitte im Tab mit den Tränken offen lassen.")),
        InvView::Closed if c.conv_on => Some(tr!("Inventar zu: Converter und Gewicht werden nicht gelesen. Bitte im Tab mit den Tränken offen lassen.")),
        InvView::Closed => Some(tr!("Inventar zu: das Gewicht wird nicht gelesen. Bitte das Inventar offen lassen (Alt+E).")),
        InvView::OtherTab if c.pots_active => Some(tr!("Inventar steht nicht im Tab mit den Tränken: die Pots werden nicht gezählt.")),
        InvView::OtherTab if c.conv_on => Some(tr!("Inventar steht nicht im Tab mit den Tränken: die Converter werden nicht gezählt.")),
        _ => None,
    }
}

/// In pots mode while none of the autopot's potions is known yet (switched on by the player):
/// what helps to find them, short and in full.
fn pots_search_hint(c: &CharView) -> Option<(&'static str, &'static str)> {
    if !c.pots_active || c.pots_on || c.heal_on || c.pots_dry || c.lobby.is_some() {
        return None;
    }
    Some(if c.inv_view != InvView::Potions {
        (tr!("Pots-Modus: Tränke-Tab öffnen"), tr!("Pots-Modus: Inventar im Tab mit den Tränken öffnen. Dann erkennt der Tracker beim Farmen, welche Pots der Autopot nimmt."))
    } else {
        (tr!("sucht die Pots des Autopots…"), tr!("Das Inventar steht im Tab mit den Tränken. Ein Item zählt als Pot, sobald der Autopot es beim Farmen nimmt und die SP- oder HP-Leiste dabei immer wieder deutlich steigt."))
    })
}

/// In pots mode, once the weight of the potions is known: room left until the inventory counts
/// as full, by the weight without the autopot's potions.
fn free_without_pots(c: &CharView) -> Option<u32> {
    let (_, max, _) = c.weight?;
    Some((max as f64 * c.weight_full - c.loot_weight? as f64).max(0.0).round() as u32)
}

/// In pots mode: the weight without the autopot's potions, for tooltips ("ohne Pots 40 %, 1.400"),
/// or why it is not known yet.
fn weight_without_pots(c: &CharView) -> Option<String> {
    let (_, max, _) = c.weight?;
    match c.loot_weight {
        Some(l) => Some(trf!("Ohne Pots: {:.0} % ({} / {})", l as f64 * 100.0 / max.max(1) as f64, fmt_int(l as u64), fmt_int(max as u64))),
        None => c.pot_weight_gap.map(|g| pot_gap_text(g).into()),
    }
}

/// Why the weight of the potions is not known yet, in one line.
fn pot_gap_text(gap: PotWeightGap) -> &'static str {
    match gap {
        PotWeightGap::Uncounted => tr!("Pots noch nicht gezählt (Inventar im Tab mit den Tränken öffnen): bis dahin zählt das ganze Gewicht."),
        PotWeightGap::Measuring => tr!("Ein Pot ist kein Item mit bekanntem Gewicht, sein Stückgewicht wird gemessen: bis dahin zählt das ganze Gewicht."),
    }
}

/// In pots mode: the weight once the autopot has drunk all its potions, for a line of its own
/// under the weight: share, current / max, colour like the weight, its share as bar (`None` while
/// the potions' weight is not known yet), and a tooltip.
fn after_pots(c: &CharView) -> Option<(String, String, Color32, Option<f64>, String)> {
    if !c.pots_active {
        return None;
    }
    let (_, max, _) = c.weight?;
    match c.loot_weight {
        Some(l) => {
            let share = l as f64 / max.max(1) as f64;
            let color = if share >= c.weight_warn {
                BAD
            } else if share >= c.weight_soon {
                WARN
            } else {
                TEXT
            };
            let pots = c.weight.map_or(0, |(cur, _, _)| cur.saturating_sub(l));
            let tip = trf!(
                "Gewicht, wenn der Autopot alle Pots getrunken hat.\nRechnung: {} jetzt − {} für die Pots = {}, das sind {} ÷ {} = {:.0} %.\nDie Pots wiegen Anzahl × Stückgewicht (Item-Daten des Spiels, bei unbekannten Pots gemessen). Voll ist das Inventar erst, wenn dieses Gewicht {:.0} % erreicht.",
                fmt_int(c.weight.map_or(0, |w| w.0) as u64),
                fmt_int(pots as u64),
                fmt_int(l as u64),
                fmt_int(l as u64),
                fmt_int(max as u64),
                share * 100.0,
                c.weight_full * 100.0
            );
            Some((format!("{:.0} %", share * 100.0), format!("{}/{}", fmt_int(l as u64), fmt_int(max as u64)), color, Some(share), tip))
        }
        None => c.pot_weight_gap.map(|g| match g {
            PotWeightGap::Uncounted => (
                tr!("ungezählt").into(),
                String::new(),
                MUTED,
                None,
                tr!("Die Pots sind noch nicht gezählt: Sobald das Inventar im Tab mit den Tränken offen ist, steht ihr Gewicht fest (Anzahl mal Stückgewicht aus den Item-Daten des Spiels).").into(),
            ),
            PotWeightGap::Measuring => (
                tr!("misst…").into(),
                String::new(),
                MUTED,
                None,
                tr!("Ein Pot ist kein Item, dessen Gewicht der Tracker kennt: Sein Stückgewicht steht fest, sobald der Autopot einen nimmt und sich das Gewicht im Inventar genau darum ändert. Bekannte Pots (Blue Herb, Blue Potion, Cheese, Red Potion und die anderen Heil- und SP-Items des Spiels) wiegen sofort Anzahl mal Stückgewicht.").into(),
            ),
        }),
    }
}

/// The inventory hint in two words, for the overview row.
fn inv_short(c: &CharView) -> &'static str {
    if c.weight_hidden && c.basic_bar_over {
        tr!("Skill-Leiste über Gewicht")
    } else if c.weight_hidden && c.basic_open && !c.basic_short {
        tr!("Gewicht verdeckt")
    } else if c.weight_hidden {
        tr!("Gewicht nicht lesbar")
    } else if c.inv_view == InvView::Closed {
        tr!("Inventar zu")
    } else {
        tr!("Falscher Inventar-Tab")
    }
}

/// Short duration for the overview cells: "45 min", "2:15 h", "109 h".
fn duration_short(secs: f64) -> String {
    let m = (secs / 60.0).round() as i64;
    if m < 60 {
        format!("{} min", m.max(0))
    } else if m < 600 {
        format!("{}:{:02} h", m / 60, m % 60)
    } else {
        format!("{} h", (m + 30) / 60)
    }
}

/// Tiny Zeny amount for the overview cells (the label says Zeny): "8.436", "82,7k", "1,2M".
fn zeny_tiny(z: f64) -> String {
    if z >= 1_000_000.0 {
        decimal(&format!("{:.1}M", z / 1_000_000.0))
    } else if z >= 100_000.0 {
        format!("{:.0}k", z / 1000.0)
    } else if z >= 10_000.0 {
        decimal(&format!("{:.1}k", z / 1000.0))
    } else {
        fmt_int(z.round() as u64)
    }
}

/// Short Zeny amount: "8.436 z", "82,7k z", "1,24 Mio z".
fn zeny_short(z: f64) -> String {
    if z >= 1_000_000.0 {
        format!("{} z", fmt_compact(z))
    } else if z >= 10_000.0 {
        decimal(&format!("{:.1}k z", z / 1000.0))
    } else {
        format!("{} z", fmt_int(z.round() as u64))
    }
}

/// Zeny per hour of all characters in the game together: their live rate, or the rate learned
/// on their map while the live measurement is still short. Returns the sum, how many characters
/// it covers and whether learned rates are part of it.
fn zeny_rate_all(views: &[CharView]) -> (f64, usize, bool) {
    let mut sum = 0.0;
    let mut counted = 0;
    let mut estimated = false;
    for v in views.iter().filter(|v| v.state == ClientState::Live) {
        if let Some(z) = v.zeny_per_h {
            sum += z;
            counted += 1;
            estimated |= v.zeny_hist.is_some();
        }
    }
    (sum, counted, estimated)
}

fn zeny_rate_all_tip(views: &[CharView]) -> String {
    let (sum, counted, estimated) = zeny_rate_all(views);
    let live: Vec<&CharView> = views.iter().filter(|v| v.state == ClientState::Live).collect();
    let parts: Vec<String> = live.iter().filter_map(|v| Some(format!("{}{} {}", if v.zeny_hist.is_some() { "≈" } else { "" }, zeny_short(v.zeny_per_h?), v.name))).collect();
    let mut tip = if counted == 1 {
        trf!("Zeny pro Stunde aller eingeloggten Chars zusammen ({} Char).", counted)
    } else {
        trf!("Zeny pro Stunde aller eingeloggten Chars zusammen ({} Chars).", counted)
    };
    if !parts.is_empty() {
        tip.push_str(&trf!("\nRechnung: {} = {}.", parts.join(" + "), zeny_short(sum)));
    }
    tip.push_str(tr!("\nJeder Wert ist das Zeny/h dieses Chars: Wert seines Loots der letzten 15 Minuten × 4."));
    tip.push(' ');
    tip.push_str(price_rule());
    let missing: Vec<&str> = live.iter().filter(|v| v.zeny_per_h.is_none()).map(|v| v.name.as_str()).collect();
    if !missing.is_empty() {
        tip.push_str(&trf!("\nOhne Wert, zählt mit 0: {} (noch kein Loot gemessen).", missing.join(", ")));
    }
    if estimated {
        tip.push_str(tr!("\n≈: Bei Chars, die erst kurz auf ihrer Map sind, zählt der dort früher gemessene Wert."));
    }
    tip
}

fn pct(v: f64) -> String {
    decimal(&format!("{:.1} %", v * 100.0))
}

/// Minutes for the calculations in the explanations: "15", "6,5".
fn mins_num(secs: f64) -> String {
    let m = secs / 60.0;
    if m >= 9.95 {
        format!("{:.0}", m)
    } else {
        decimal(&format!("{:.1}", m))
    }
}

/// A small rate for the calculations: "192", "3", "2,5".
fn rate_num(r: f64) -> String {
    if r >= 10.0 || (r - r.round()).abs() < 0.05 {
        fmt_int(r.round() as u64)
    } else {
        decimal(&format!("{:.1}", r))
    }
}

/// A total over `secs` seconds turned into a rate per hour, the calculation spelled out for the
/// explanations: "412.300 EXP in den letzten 15 Minuten × 4 = 1.649.200 pro Stunde", shorter
/// windows "÷ 6,5 × 60", longer ones "in 2,4 Stunden ÷ 2,4". `last`: the window ends now.
fn per_hour_calc(amount: &str, secs: f64, last: bool, rate: &str) -> String {
    if (secs - 900.0).abs() < 1.0 {
        return if last { trf!("{} in den letzten 15 Minuten × 4 = {} pro Stunde", amount, rate) } else { trf!("{} in 15 Minuten × 4 = {} pro Stunde", amount, rate) };
    }
    if secs < 3570.0 {
        let m = mins_num(secs);
        return if last {
            trf!("{0} in den letzten {1} Minuten ÷ {1} × 60 = {2} pro Stunde", amount, m, rate)
        } else {
            trf!("{0} in {1} Minuten ÷ {1} × 60 = {2} pro Stunde", amount, m, rate)
        };
    }
    let h = format!("{:.1}", secs / 3600.0);
    if h == "1.0" {
        if last {
            trf!("{} in den letzten 1 Stunde = {} pro Stunde", amount, rate)
        } else {
            trf!("{} in 1 Stunde = {} pro Stunde", amount, rate)
        }
    } else {
        let h = decimal(&h);
        if last {
            trf!("{0} in den letzten {1} Stunden ÷ {1} = {2} pro Stunde", amount, h, rate)
        } else {
            trf!("{0} in {1} Stunden ÷ {1} = {2} pro Stunde", amount, h, rate)
        }
    }
}

/// What the HP and SP numbers are.
fn vitals_tip() -> &'static str {
    tr!("HP und SP so, wie das Spiel sie zeigt: aktuell / maximal, gelesen aus den HP- und SP-Leisten oben links im Spiel (oder dem großen Basic-Information-Fenster). Nichts gerechnet. Die HP stehen rot, wenn sie unter 25 % sind.")
}

/// What the Zeny total of all characters is, since the start of the recording.
fn zeny_all_tip(since: Option<&str>) -> String {
    let what = tr!("Wert des Loots aller Chars zusammen.\nRechnung: jedes aufgehobene Item × sein Preis, über alle Chars und alle Maps zusammengezählt. Preis je Item: dein eigener, sonst der Marktpreis, wenn „Marktpreise verwenden“ an ist, sonst der NPC-Preis.\nGelesen aus den Item-Meldungen („You got …“) der Kampfmeldung, gespeichert über Neustarts. „Alle Daten löschen“ auf der Zeny-Seite fängt neu an.");
    match since {
        Some(s) => trf!("Seit {}: {}", since_text(s), what),
        None => what.to_string(),
    }
}

/// Which price an item counts with, wherever loot is valued.
fn price_rule() -> &'static str {
    tr!("Preis je Item: dein eigener (Zeny-Seite), sonst der Marktpreis, wenn „Marktpreise verwenden“ an ist, sonst der NPC-Preis (mit Overcharge +24 %, wenn an).")
}

/// What EXP/h means and how it is calculated, with the character's own numbers.
fn exp_tip(c: &CharView) -> String {
    let mut t = match (c.base_per_h, c.exp_window, c.bar_window) {
        _ if c.max_level => tr!("Höchststufe erreicht: Das Spiel zeichnet im Charakterfenster keinen Base-Balken mehr und gibt keine Base-EXP mehr (die Kampfmeldung zeigt keine EXP-Zeilen). Darum gibt es hier kein EXP pro Stunde und kein „Level-Up in“; Kills, Beute und Zeny pro Stunde zählen weiter.").to_string(),
        _ if c.rate_by_bar => return exp_bar_tip(c),
        (Some(r), Some((sum, span)), _) if c.sized.is_some() => {
            let (f, bars) = c.sized.unwrap_or((1.0, 1));
            let lines = sum as f64 / span * 3600.0;
            let from = if bars > 1 { trf!("an den Balken der {} Chars, die sich die EXP teilen", bars) } else { tr!("an seinem Balken").to_string() };
            trf!(
                "Base EXP pro Stunde: die Zeilen der Kampfmeldung, nach dem EXP-Balken und der EXP-Tabelle hochgerechnet.\nRechnung: {}, × {} = {} pro Stunde.\nDie Kampfmeldung verpasst Zeilen (in einer Party kommt ein kleines Fenster nicht mit). Der Balken sieht jede EXP: Wie weit er gerückt ist, mal die EXP des Levels laut Tabelle, ergibt in der letzten Stunde {} % mehr EXP, als die gelesenen Zeilen zeigen, gemessen {}. Mit diesem Faktor rechnet der Tracker die Zeilen der letzten 15 Minuten hoch. Ein EXP-Bonus steckt in den Zeilen und im Balken eines Chars gleich und bleibt erhalten. Ein größeres Fenster der Kampfmeldung macht die Zahl genauer.",
                per_hour_calc(&format!("{} EXP", fmt_int(sum)), span, true, &fmt_int(lines.round() as u64)),
                grindwatch::i18n::decimal(&format!("{f:.3}")),
                fmt_int(r.round() as u64),
                format!("{:.0}", (f - 1.0) * 100.0),
                from
            )
        }
        (Some(r), Some((sum, span)), _) => trf!(
            "Base EXP pro Stunde, aus der Kampfmeldung gezählt.\nRechnung: {}.\nJede Zeile „You gained … Base EXP“ der Kampfmeldung wird gelesen und addiert. Teilt der Char EXP mit einem anderen Char hier, kommen dessen Zeilen dazu, die das eigene Fenster verpasst hat (mit EXP-Bonus auf einer Seite umgerechnet). Der EXP-Balken prüft mit der EXP-Tabelle, ob die Zeilen alles zeigen; verpassen sie Zeilen, rechnet der Tracker sie damit hoch.\nImmer die letzten 15 Minuten, bei allen Chars gleich: so zeigt die Zahl das Tempo von jetzt, eine Pause oder ein Mapwechsel schlägt nach wenigen Minuten durch. In den ersten 15 Minuten zählt die Zeit seit Beginn der Messung. „Level-Up in“ rechnet ruhiger, mit der letzten Stunde Jagd.",
            per_hour_calc(&format!("{} EXP", fmt_int(sum)), span, true, &fmt_int(r.round() as u64))
        ),
        (Some(r), None, Some((px, per_px, secs))) => trf!(
            "Base EXP pro Stunde, grob geschätzt: die Kampfmeldung dieses Chars zeigt keine EXP, darum misst der Tracker am EXP-Balken.\nRechnung: Der Base-Balken ist um {} Pixel gewachsen. Ein Pixel sind {} EXP (die EXP, die das ganze Level braucht, geteilt durch die Länge des Balkens in Pixeln), zusammen {} × {} = {} EXP. {}.\nDie Zeit läuft vom ersten bis zum letzten gesehenen Schritt; steht der Balken länger als üblich still, zählt die Wartezeit mit und der Wert sinkt. Ungenau, weil ein Pixel viel EXP ist: mit jedem weiteren Schritt wird es genauer. Exakt wird es, sobald die EXP-Meldungen in der Kampfmeldung an sind.",
            fmt_int(px.round() as u64),
            fmt_int(per_px.round() as u64),
            fmt_int(px.round() as u64),
            fmt_int(per_px.round() as u64),
            fmt_int((px * per_px).round() as u64),
            per_hour_calc(&format!("{} EXP", fmt_int((px * per_px).round() as u64)), secs, false, &fmt_int(r.round() as u64))
        ),
        (Some(r), _, _) => trf!("Base EXP pro Stunde: {}.", fmt_int(r.round() as u64)),
        (None, _, _) if !c.rate_from_chat && c.bar_steps.0 > 0 => trf!(
            "Misst noch: die Kampfmeldung dieses Chars zeigt keine EXP, darum schätzt der Tracker über den EXP-Balken. Bisher {} von {} nötigen Pixel-Schritten des Base-Balkens gesehen.\nDann: gewachsene Pixel × EXP pro Pixel ÷ Zeit. Exakt wird es, sobald die EXP-Meldungen in der Kampfmeldung an sind.",
            c.bar_steps.0, c.bar_steps.1
        ),
        (None, _, _) => tr!("Misst noch: die erste Zahl kommt nach etwa 2 Minuten Hunten.\nDann: die EXP aller Zeilen der Kampfmeldung zusammengezählt ÷ Minuten × 60, ab 15 Minuten immer die EXP der letzten 15 Minuten × 4.").to_string(),
    };
    if c.rate_estimated && c.exp_window.is_some() {
        t.push_str(tr!("\n≈: Über die Hälfte dieser EXP sind Wiederholungen. Tötet der Char dasselbe Monster kurz hintereinander, zeigt die Kampfmeldung nur eine Zeile; der Tracker zählt die übrigen dazu, so weit der EXP-Balken Platz dafür hat."));
    }
    if !c.max_level {
        t.push_str(tr!("\nKlick: EXP/h dieses Chars aus dem EXP-Balken messen statt aus der Kampfmeldung. Für Jagden, die viele gleiche Monster auf einmal töten: Deren Zeilen sind alle gleich, und die Kampfmeldung zeigt nur so viele davon, wie sie Zeilen hat."));
    }
    t
}

/// EXP/h of a character switched to the bar's steps (a click on EXP/h, `barsteps::by_bar`).
fn exp_bar_tip(c: &CharView) -> String {
    let step = match c.bar_step_len {
        Some(1000) => tr!("0,1 % im kleinen Charakterfenster").to_string(),
        Some(len) => trf!("ein Pixel des Balkens ({} Pixel lang)", len),
        None => tr!("ein Pixel des Balkens oder 0,1 % im kleinen Charakterfenster").to_string(),
    };
    let calc = match (c.base_per_h, c.bar_window) {
        (Some(r), Some((px, per_px, secs))) => trf!(
            "Rechnung: {} Schritte × {} EXP = {} EXP. {}.",
            fmt_int(px.round() as u64),
            fmt_int(per_px.round() as u64),
            fmt_int((px * per_px).round() as u64),
            per_hour_calc(&format!("{} EXP", fmt_int((px * per_px).round() as u64)), secs, false, &fmt_int(r.round() as u64))
        ),
        _ => trf!("Misst noch: bisher {} von {} nötigen Schritten gesehen.", c.bar_steps.0, c.bar_steps.1),
    };
    trf!(
        "Base EXP pro Stunde aus dem EXP-Balken (für diesen Char eingeschaltet).\n{}\nEin Schritt ist {}: die EXP, die das ganze Level braucht, geteilt durch die Zahl der Schritte. Von einem Schritt zum nächsten ist genau so viel EXP dazugekommen, ganz gleich, wie viele Monster auf einmal gestorben sind; die Zeit läuft vom ersten bis zum letzten gesehenen Schritt. Mit dem kleinen Charakterfenster (der Knopf oben links im Charakterfenster, es zeigt „Exp. 45.3 %“) ist ein Schritt 0,1 %, mit dem großen ein Pixel des Balkens (etwa 0,9 %): Je kleiner der Schritt, desto schneller und genauer die Zahl.\nKlick: zurück zur Kampfmeldung.",
        calc,
        step
    )
}

/// What the Base share beside the level means, and where it comes from.
fn base_tip(c: &CharView) -> String {
    let lv = c.level.map_or(String::new(), |l| trf!("Base-Level {}.", l) + " ");
    match (c.base_frac, c.base_frac_est, c.base_frac_min) {
        (Some(f), _, _) => {
            let from = if c.eta_fill_window {
                tr!("aus dem Charakterfenster gelesen, auf 0,1 % genau").to_string()
            } else if let Some((a, b)) = c.eta_fill_px {
                trf!("{} gefüllte Pixel ÷ {} Pixel Länge des Balkens = {}", a, b, pct(f))
            } else {
                tr!("gefüllte Pixel des Base-Balkens ÷ seine Länge in Pixeln").to_string()
            };
            trf!("{}Der Base-Balken ist zu {} gefüllt.\nRechnung: {}.", lv, pct(f), from)
        }
        (None, Some(f), _) => trf!(
            "{}Der Base-Balken ist zu etwa {} gefüllt. Sein Ende ist im Spiel verdeckt (Chat-Eingabezeile).\nRechnung: zuletzt gesehener Stand + seitdem gezählte EXP ÷ EXP des ganzen Levels.{}",
            lv,
            pct(f),
            if c.eta_fill.is_empty() { String::new() } else { format!(" {}.", c.eta_fill) }
        ),
        (None, None, Some(m)) => trf!("{}Das Ende des Base-Balkens ist verdeckt: zu sehen ist nur, dass er über {:.0} % gefüllt ist.", lv, m * 100.0),
        _ => trf!("{}Der Base-Balken ist noch nicht gelesen.", lv),
    }
}

/// What Job per hour means and how it is calculated.
fn job_tip(c: &CharView) -> String {
    match c.job_pct_per_h {
        Some(v) if c.rate_from_chat => trf!(
            "Fortschritt des Job-Levels pro Stunde, in Prozent eines Job-Levels.\nRechnung: {}.\nGemessen am Job-Balken. Gezählt wird nur Jagdzeit: Pausen ohne Kampf lässt die Messung aus.",
            per_hour_calc(&trf!("Job-Balken +{}", pct(v * c.active_secs / 3600.0 / 100.0)), c.active_secs, false, &format!("+{}", pct(v / 100.0)))
        ),
        Some(v) => trf!(
            "Fortschritt des Job-Levels pro Stunde, in Prozent eines Job-Levels: +{}.\nRechnung: gewachsene Pixel des Job-Balkens ÷ seine Länge in Pixeln ÷ Zeit, wie die Schätzung der Base EXP ohne Kampfmeldung.",
            pct(v / 100.0)
        ),
        None => tr!("Misst noch: kommt nach 90 Sekunden Jagd, sobald der Job-Balken ein paar Pixel gewachsen ist.\nDann: Zunahme des Job-Balkens in Prozent ÷ Jagdzeit × 60 Minuten.").to_string(),
    }
}

/// What the weight cell means: share of the limit, its colours, and pots mode.
fn weight_tip(c: &CharView) -> String {
    let Some((cur, max, _)) = c.weight else {
        return tr!("Gewicht aus dem Inventar (Alt+E) oder dem großen Basic-Information-Fenster: noch nicht gelesen.").to_string();
    };
    let mut t = trf!(
        "Gewicht {}, aktuell und maximal.\nRechnung: {} ÷ {} = {:.0} %.\nGelb ab {:.0} %, rot ab {:.0} % (Vollwarnung), voll für den Autohunt bei {:.0} %.",
        if c.weight_basic { tr!("aus dem Basic-Information-Fenster") } else { tr!("aus dem Inventar") },
        fmt_int(cur as u64),
        fmt_int(max as u64),
        cur as f64 * 100.0 / max.max(1) as f64,
        c.weight_soon * 100.0,
        c.weight_warn * 100.0,
        c.weight_full * 100.0
    );
    match weight_without_pots(c) {
        Some(w) if c.loot_weight.is_some() => t.push_str(&trf!("\n{}. Im Pots-Modus richtet sich die Farbe nach dem Gewicht ohne Pots: was der Autopot trinkt, füllt das Inventar nicht.", w)),
        Some(w) => t.push_str(&format!("\n{}", w)),
        None => {}
    }
    t
}

/// Weight share and its colour: yellow from `weight_soon` ("almost full"), red from
/// `weight_warn` (the full warning, a little before the autohunt's own limit). In pots mode the
/// colour goes by the weight without the autopot's potions: they never fill the inventory.
fn weight_share((cur, max, _): (u32, u32, f64), c: &CharView) -> (f64, Color32) {
    let share = cur as f64 / max.max(1) as f64;
    let full = c.loot_weight.map_or(share, |l| l as f64 / max.max(1) as f64);
    (share, if full >= c.weight_warn { BAD } else if full >= c.weight_soon { WARN } else { MUTED })
}

/// Base EXP share as text: exact, estimated while covered in the game, or a lower bound.
fn base_pct(c: &CharView) -> Option<String> {
    match (c.base_frac, c.base_frac_est, c.base_frac_min) {
        (Some(f), _, _) => Some(pct(f)),
        (None, Some(f), _) => Some(format!("≈ {}", pct(f))),
        (None, None, Some(m)) => Some(trf!("über {:.0} %", m * 100.0)),
        _ => None,
    }
}

/// What "lootet nicht" in place of the time until the inventory is full means.
fn no_loot_tip() -> &'static str {
    tr!("Hebt beim Farmen nichts auf: das Gewicht steigt nicht. Darum wird das Inventar nicht voll.")
}

/// "lootet selten" (it picked something up while hunting, within the last day) or "lootet
/// nicht", for a character whose inventory does not fill (`no_loot`).
fn no_loot_word(c: &CharView) -> &'static str {
    if c.looted_ago.is_some() {
        tr!("lootet selten")
    } else {
        tr!("lootet nicht")
    }
}

/// What "lootet selten" means: when it last picked something up.
fn rare_loot_tip(ago: f64) -> String {
    trf!(
        "Hebt beim Farmen nur selten etwas auf, zuletzt vor {}: etwa ein Autohunt, der nur Karten aufhebt. Das Gewicht steigt kaum, darum wird das Inventar so bald nicht voll.",
        duration_text(ago.max(60.0))
    )
}

fn loot_off_full_tip() -> &'static str {
    tr!("Loot ist für diesen Char ausgeschaltet (Schalter „Loot“ in der Übersicht): er hebt nichts auf, das Inventar wird nicht voll.")
}

/// The loot switch in a row of the overview, on and off.
fn loot_tip(on: bool) -> &'static str {
    if on {
        tr!("Loot an: der Char hebt beim Farmen Items auf.\nAusschalten für Chars, die nichts looten (z. B. Leecher): dann keine Hinweise zu Item-Meldungen, geschlossenem Inventar oder unlesbarem Gewicht, keine Vorhersage „Inventar voll“ und kein Entleeren. Pots und Converter zählen weiter.")
    } else {
        tr!("Loot aus: der Char hebt nichts auf. Keine Hinweise zu Item-Meldungen, geschlossenem Inventar oder unlesbarem Gewicht, keine Vorhersage „Inventar voll“ und kein Entleeren. Pots und Converter zählen weiter.\nEinschalten, sobald er wieder lootet.")
    }
}

/// The leech switch in a row of the overview, on and off.
fn leech_tip(on: bool) -> &'static str {
    if on {
        tr!("Leech an: ein tiefes, schnelles Summen, sobald ein Monster den Char angreift, auch wenn es verfehlt (das „Miss“ über ihm), und drei fallende Töne (zweimal), sobald er nicht mehr im Cloak ist. Welcher Ton wann und warum kam, steht in debug/ton-protokoll.txt.\nAusschalten, wenn der Char nicht mehr leecht.")
    } else {
        tr!("Leech aus. Einschalten für einen Char, der im Cloak mitläuft: dann ein tiefes, schnelles Summen bei jedem Angriff eines Monsters auf ihn, auch wenn es verfehlt (das „Miss“ über ihm), und drei fallende Töne (zweimal), sobald er nicht mehr im Cloak ist.")
    }
}

/// The pots switch beside it: the pots mode of the character's view, on and off, and whether it
/// is still automatic.
fn pots_tip(on: bool, auto: bool) -> String {
    let tip = if on {
        tr!("Pots an: der Tracker zählt die Pots, die der Autopot nimmt, und zeigt, wie lange sie noch reichen.\nAusschalten für Chars ohne Autopot: dann keine Pots, keine Nachrichten über Pots, das Gewicht zählt ganz. Converter zählen weiter.")
    } else {
        tr!("Pots aus: keine Pots, keine Nachrichten über Pots, das Gewicht zählt ganz. Converter zählen weiter.\nEinschalten, sobald der Char Pots nimmt: der Tracker sagt dann, was er zum Zählen braucht.")
    };
    if auto {
        format!("{tip}\n{}", tr!("Steht auf „Automatisch“: geht von selbst an, sobald der Tracker die Pots des Autopots erkannt hat. Ein Klick stellt fest auf an oder aus; „Automatisch“ gibt es wieder unter „Pots“ in der Ansicht des Chars."))
    } else {
        tip.to_string()
    }
}

/// "Messung neu starten" of a character, in its view and as the circular arrow in its row.
fn restart_tip() -> &'static str {
    tr!("Messung neu starten: Kills, Kills/h und Zeny/h dieses Chars zählen ab jetzt, wie nach einem Mapwechsel. Die Gesamtwerte laufen weiter.\nEinmal klicken, dann innerhalb von 10 Sekunden noch einmal.")
}

/// What the circular arrow among the header buttons does: the same as `restart_tip` for every
/// character, after a question.
fn session_restart_tip() -> &'static str {
    tr!("Sitzung neu starten: EXP/h, Kills, Kills/h und Zeny/h aller Chars zählen ab jetzt. Gesamt-Zeny, Gesamt-Kills und die Werte der Maps laufen weiter.")
}

fn full_tip(c: &CharView) -> String {
    let mut tip = full_tip_plain(c);
    if let Some(l) = learnt_line(c, grindwatch::prognose::Kind::Full) {
        tip.push('\n');
        tip.push_str(&l);
    }
    tip
}

fn full_tip_plain(c: &CharView) -> String {
    if c.autohunt != Some(true) {
        return tr!("Autohunt ist aus: der Char hebt nichts auf, das Inventar wird nicht voll.").into();
    }
    if c.loot_off {
        return loot_off_full_tip().into();
    }
    if c.no_loot {
        return c.looted_ago.map_or_else(|| no_loot_tip().into(), rare_loot_tip);
    }
    if let (Some(free_in), Some((cur, max, _))) = (c.pots_over, c.weight) {
        let max_f = max.max(1) as f64;
        let loot = c.loot_weight.unwrap_or(0);
        let when = match free_in {
            Some(s) => trf!("Beim üblichen Tempo des Autopots ist es in etwa {} wieder darunter, dann hebt er wieder auf.", duration_text(s)),
            None => tr!("Wie schnell der Autopot die Pots trinkt, ist noch nicht gemessen.").to_string(),
        };
        return trf!(
            "Voll durch die Pots: mit ihnen wiegt das Inventar {} von {} ({:.0} %), über der Grenze von {:.0} %. Darüber hebt der Autohunt nichts auf. Die Pots wiegen {}, ohne sie wären es {} ({:.0} %).\n{}\nDamit er sofort wieder aufhebt: {} weniger tragen, etwa Pots ins Lager bringen.",
            fmt_int(cur as u64),
            fmt_int(max as u64),
            cur as f64 * 100.0 / max_f,
            c.weight_full * 100.0,
            fmt_int(c.pot_weight.map_or(0.0, |p| p.0).round() as u64),
            fmt_int(loot as u64),
            loot as f64 * 100.0 / max_f,
            when,
            // (Less a hair against floating point: 5.500 times 0.7 is 3.849,99….)
            fmt_int((cur as f64 - max_f * c.weight_full - 1e-6).ceil().max(1.0) as u64)
        );
    }
    let source = match c.weight_per_h {
        Some((r, WeightSource::Live)) => trf!("Zunahme in dieser Sitzung: {} pro Stunde (für diese Map gibt es noch keine Daten von früher).", format!("{:+.0}", r)),
        Some((r, WeightSource::Blend { live_min, hist_h, own })) => trf!(
            "Zunahme {} pro Stunde: {} {} auf dieser Map, verrechnet mit den letzten {:.0} Minuten. Die früheren Daten zählen wie {} Stunden Messung, die aktuellen mit ihrer Dauer, jetzt also zu {:.0} %: Loot kommt in Schüben, eine kurze Messung allein schwankt zu stark. Je länger auf einer Map gefarmt wurde, desto genauer wird der Wert.",
            format!("{:+.0}", r),
            hours_text(hist_h),
            if own { trf!("Daten von {}", c.name) } else { tr!("Daten aller Chars").to_string() },
            live_min,
            decimal(&format!("{:.1}", crate::engine::WEIGHT_PRIOR_SECS / 3600.0)),
            live_min * 60.0 * 100.0 / (live_min * 60.0 + crate::engine::WEIGHT_PRIOR_SECS)
        ),
        Some((r, WeightSource::OwnHistory(h))) => {
            trf!("Geschätzt aus {} Daten von {} auf dieser Map: {} pro Stunde. Ab 2 Minuten fließt die aktuelle Zunahme mit ein.", hours_text(h), c.name, format!("{:+.0}", r))
        }
        Some((r, WeightSource::MapHistory(h))) => {
            trf!("Geschätzt aus {} Daten aller Chars auf dieser Map: {} pro Stunde. Ab 2 Minuten fließt die aktuelle Zunahme mit ein.", hours_text(h), format!("{:+.0}", r))
        }
        None => tr!("Noch keine Daten: auf bekannten Maps sofort, sonst nach 10 Minuten Autohunt.").into(),
    };
    // Pots mode: the inventory is full by the weight without the autopot's potions.
    let pots = match (c.loot_weight, free_without_pots(c), c.pot_weight) {
        (Some(l), Some(free), Some((w, _))) => trf!(
            "\nPots-Modus: voll erst, wenn das Gewicht ohne die Pots die Grenze erreicht. Ohne Pots {} ({:.0} %), bis zur Grenze noch {} frei. Die Pots wiegen {:.0}; was der Autopot trinkt, füllt das Inventar nicht. Die Zunahme oben ist nur, was er aufhebt: Pots, die er dazubekommt (etwa aus dem Lager), zählen nicht.",
            fmt_int(l as u64),
            c.weight.map_or(0.0, |(_, max, _)| l as f64 * 100.0 / max.max(1) as f64),
            fmt_int(free as u64),
            w
        ),
        _ => match (c.pot_weight_gap, c.pot_weight) {
            (Some(g), _) => format!("\n{}", pot_gap_text(g)),
            // The potions the autopot drinks free weight while they last: counted in.
            (None, Some((w, per_h))) => trf!(
                "\nMit eingerechnet: die Pots des Autopots wiegen {:.0} und werden mit etwa {:.0} pro Stunde verbraucht. Das macht Gewicht frei, bis sie alle sind.",
                w, per_h
            ),
            (None, None) => String::new(),
        },
    };
    trf!(
        "Zeit bis {:.0} % Gewicht, ab da gilt das Inventar für den Autohunt als voll. Die Vollwarnung kommt schon bei {:.0} %, ab 90 % kann der Char nicht mehr casten.\n{}{}{}",
        c.weight_full * 100.0,
        c.weight_warn * 100.0,
        full_calc(c).map_or(String::new(), |t| format!("{}\n", t)),
        source,
        pots
    )
}

/// The calculation behind "Inventar voll in" with the character's numbers: room left to the
/// limit over the gain per hour; why the time shown differs where it does.
fn full_calc(c: &CharView) -> Option<String> {
    let (cur, max, _) = c.weight?;
    let (rate, _) = c.weight_per_h?;
    let limit = max as f64 * c.weight_full;
    // Pots mode: the weight without the autopot's potions counts.
    let (now_w, what) = match c.loot_weight {
        Some(l) => (l as f64, tr!("Gewicht ohne Pots")),
        None => (cur as f64, tr!("Gewicht jetzt")),
    };
    let free = (limit - now_w).max(0.0);
    let mut t = trf!(
        "Rechnung: Grenze {} ({:.0} % von {}) − {} {} = {} frei.",
        fmt_int(limit.floor() as u64),
        c.weight_full * 100.0,
        fmt_int(max as u64),
        what,
        fmt_int(now_w as u64),
        fmt_int(free.round() as u64)
    );
    if free <= 0.0 {
        return Some(t);
    }
    if rate <= 0.0 {
        t.push(' ');
        t.push_str(tr!("Das Gewicht steigt hier nicht, also kein Ende in Sicht."));
        return Some(t);
    }
    let plain = free / rate * 3600.0;
    t.push(' ');
    t.push_str(&trf!("{} ÷ {} Zunahme pro Stunde = {}.", fmt_int(free.round() as u64), format!("{:+.0}", rate), duration_text(plain)));
    if let Some(shown) = c.weight_full_secs.filter(|s| (s - plain).abs() >= 60.0) {
        let mut why = Vec::new();
        if c.loot_weight.is_none() && c.pot_weight.is_some() {
            why.push(tr!("die Pots, die der Autopot noch trinkt, machen Gewicht frei, bis sie alle sind"));
        }
        let learnt = c.forecast_raw[grindwatch::prognose::Kind::Full.index()].is_some_and(|raw| raw > 0.0 && (shown / raw - 1.0).abs() >= 0.005);
        if learnt {
            why.push(tr!("die Zeit wird nach früheren Prognosen korrigiert (siehe unten)"));
        }
        let why = match why[..] {
            [] => None,
            [one] => Some(one.to_string()),
            [a, b, ..] => Some(trf!("{}, und {}", a, b)),
        };
        if let Some(why) = why {
            t.push(' ');
            t.push_str(&trf!("Angezeigt {}: {}.", duration_text(shown), why));
        }
    }
    Some(t)
}

/// Game windows over the character hide the bars of its monsters: how much, if that matters.
fn cover_text(c: &CharView) -> Option<String> {
    (c.kills_cover >= COVERED).then(|| {
        trf!(
            "Fenster im Spiel (Inventar, Ausrüstung o. ä.) liegen über dem Char und verdecken {:.0} % des Bereichs, in dem die HP-Leisten seiner Monster erscheinen. Die Fenster dürfen offen bleiben, nur nicht direkt unter dem Char: zur Seite schieben, dann zählt der Tracker wieder die eigenen Kills.",
            c.kills_cover * 100.0
        )
    })
}

/// Kill count for the overview, the note behind it ("Party"), and the explanation.
fn kills_cell(c: &CharView) -> (String, Color32, String, String) {
    let with = c.kills_partners.join(", ");
    let source = match c.kills_source {
        KillSource::OwnExp => tr!("aus den eigenen EXP-Meldungen: der Char teilt EXP mit keinem anderen Char hier (allein auf der Map oder außer Reichweite der anderen), jede Meldung ist also ein Monster, das er getötet hat, auch mit einem Schlag").to_string(),
        KillSource::Party => trf!(
            "als Party-Kills aus den EXP-Meldungen: der Char teilt EXP mit {}, jede Meldung ist ein Monster, das einer von ihnen getötet hat. Seine eigenen Kills über die HP-Leisten sind hier nicht verlässlich, {} (Leisten von {} Monstern gesehen)",
            if with.is_empty() { tr!("anderen Chars") } else { &with },
            if c.kills_cover >= COVERED { tr!("Fenster verdecken seine Kämpfe") } else { tr!("er trifft selbst kaum Monster (etwa als Support)") },
            fmt_int(c.kills_bars)
        ),
        KillSource::Bars => {
            let mut t = tr!("über die HP-Leisten der Monster: das Spiel zeigt sie nur dem Char, der das Monster getroffen hat, jedes zählt einmal. Nur eigene Kills, keine der Party. Monster, die vom ersten Treffer sterben, bekommen keine Leiste und fehlen").to_string();
            if !with.is_empty() {
                t.push(' ');
                t.push_str(&trf!("(er teilt EXP mit {}, deshalb zählen seine EXP-Meldungen nicht als seine Kills)", with));
            }
            t
        }
    };
    let party = c.kills_source == KillSource::Party;
    let since = match (&c.kills_wall_since, c.kills_secs) {
        (Some(t), Some(d)) => format!(" {}", trf!("(seit {}, {})", t, duration_text(d))),
        (Some(t), None) => format!(" {}", trf!("seit {}", t)),
        _ => String::new(),
    };
    let what = if party { tr!("Party-Kills") } else { "Kills" };
    let rate = match (c.kills_per_h, c.kill_window) {
        (Some(r), Some((k, span))) => trf!("Rechnung pro Stunde: {}.", per_hour_calc(&format!("{} {}", fmt_int(k as u64), what), span, true, &fmt_int(r.round() as u64))),
        (Some(r), None) => trf!("{} pro Stunde.", fmt_int(r.round() as u64)),
        (None, _) => tr!("Kills pro Stunde kommen nach 90 Sekunden: dann die Kills seit Beginn ÷ Minuten × 60, ab 15 Minuten immer die Kills der letzten 15 Minuten × 4.").to_string(),
    };
    let (total, secs) = if party { (c.party_total, c.party_total_secs) } else { (c.kills_total, c.kills_total_secs) };
    let total_rate = if secs >= 300.0 { trf!(", im Schnitt {} pro Stunde", fmt_int((total as f64 / secs * 3600.0).round() as u64)) } else { String::new() };
    let warn = match (c.kills_source, cover_text(c)) {
        (KillSource::OwnExp, _) | (_, None) => String::new(),
        (_, Some(t)) => trf!("\nAchtung: {}", t),
    };
    match c.kills {
        Some(n) => (
            fmt_int(n),
            TEXT,
            if party { tr!("Party").into() } else { String::new() },
            trf!(
                "{} {} in dieser Messung{}.\n{}\nGesamt seit Beginn der Aufzeichnung: {} in {} Zählzeit{}.\nGezählt {}.{}",
                fmt_int(n),
                what,
                since,
                rate,
                fmt_int(total),
                duration_text(secs),
                total_rate,
                source,
                warn
            ),
        ),
        None => ("–".into(), MUTED, String::new(), tr!("Kills werden gezählt, sobald der Client sichtbar ist (nicht minimiert).").into()),
    }
}

/// Seconds without an own hit after which the DPS of the last 5 minutes is shown muted: the
/// character is not fighting now, the value is from before.
const DPS_IDLE: f64 = 60.0;

/// Seconds of fighting: "45 s" below 90 seconds, else minutes.
fn fight_time(secs: f64) -> String {
    if secs < 90.0 {
        format!("{} s", secs.round() as i64)
    } else {
        duration_text(secs)
    }
}

/// Damage per second of the last 5 minutes (`grindwatch::dps`) and its colour: muted while the
/// character has not hit anything for a minute, "misst…" while it hits but has fought too few
/// seconds yet, "–" without own hits in the last 5 minutes.
fn dps_cell(c: &CharView) -> (String, Color32) {
    let d = &c.dps;
    match d.recent {
        Some(r) if d.last_hit_ago.is_some_and(|a| a > DPS_IDLE) => (zeny_tiny(r.dps), MUTED),
        Some(r) => (zeny_tiny(r.dps), TEXT),
        None if d.last_hit_ago.is_some_and(|a| a <= grindwatch::dps::WINDOW) => (tr!("misst…").to_string(), MUTED),
        None => ("–".to_string(), MUTED),
    }
}

/// Why a character has no DPS: its client's battle log never showed one of its own hits since
/// the tracker started.
fn dps_missing(c: &CharView) -> Option<&'static str> {
    if c.dps.dealt_ever {
        return None;
    }
    Some(if c.dps.taken_only {
        tr!("Der Kampflog zeigt nur den Schaden, den der Char erhält. Für DPS im Spiel in den Einstellungen der Kampfmeldungen auch den zugefügten Schaden einschalten.")
    } else {
        tr!("Noch keine Zeile über Schaden, den der Char zufügt. Dafür müssen im Spiel die Kampfmeldungen über zugefügten Schaden an sein, im Chatfenster, das der Tracker liest. Spanische, portugiesische und türkische Clients schreiben zugefügten und erhaltenen Schaden mit denselben Worten: dort gibt es keine DPS.")
    })
}

/// What the DPS means and what it rests on.
fn dps_tip(c: &CharView) -> String {
    let d = &c.dps;
    let mut t = tr!("Schaden pro Sekunde im Kampf, aus den Kampfmeldungen über den Schaden, den dieser Char zufügt.").to_string();
    if let Some(r) = d.recent {
        t.push_str(&trf!("\nLetzte 5 Minuten: {} Schaden in {} Kampf = {} pro Sekunde.", fmt_int(r.damage), fight_time(r.secs), fmt_int(r.dps.round() as u64)));
        t.push_str(&trf!(
            "\n{} Treffer pro Sekunde, im Schnitt {} Schaden je Treffer, der stärkste {}.",
            decimal(&format!("{:.1}", r.hits_per_sec)),
            fmt_int(r.per_hit.round() as u64),
            fmt_int(r.max_hit as u64)
        ));
    }
    if let Some(s) = d.session {
        t.push_str(&trf!("\nSeit Beginn der Messung: {} pro Sekunde in {} Kampf.", fmt_int(s.dps.round() as u64), fight_time(s.secs)));
    }
    if let Some(a) = d.last_hit_ago.filter(|a| *a > DPS_IDLE) {
        t.push_str(&trf!("\nLetzter eigener Treffer vor {}.", fight_time(a)));
    }
    match dps_missing(c) {
        Some(why) => {
            t.push('\n');
            t.push_str(why);
        }
        None if d.recent.is_none() && d.session.is_none() => t.push_str(tr!("\nDie erste Zahl kommt nach 5 Sekunden Kampf.")),
        None => {}
    }
    t.push_str(tr!("\nKampfzeit zählt von Treffer zu Treffer. Eine Pause von mehr als 5 Sekunden ohne eigenen Treffer beendet den Kampf und zählt nicht; der erste Treffer danach startet nur die Uhr. „Messung neu starten“ und ein Mapwechsel fangen neu an."));
    t
}

/// What the session clock means.
fn session_tip(c: &CharView) -> String {
    let mut t = trf!(
        "Messung läuft seit {}{}: Kills, Kills pro Stunde und Zeny/h zählen ab hier.\nEine neue Messung beginnt bei jedem Mapwechsel und mit „Messung neu starten“ (Kreispfeil rechts in der Zeile des Chars oder oben in seiner Ansicht). Die Gesamtwerte laufen weiter, „Map gesamt“ bis zu einem längeren Mapwechsel.",
        c.kills_wall_since.clone().unwrap_or_default(),
        c.kills_secs.map_or(String::new(), |d| format!(" ({})", duration_text(d)))
    );
    // Zeny/h may have started later (the battle log was readable only then).
    if let (Some(z), Some(k)) = (c.zeny_secs, c.kills_secs) {
        if k - z > 60.0 {
            t.push_str(&trf!("\nZeny/h misst seit {}.", duration_text(z)));
        }
    }
    t
}

/// A mini boss left alive on the character's map (see `grindwatch::bossmarks`), lines of its card
/// under "Map gesamt" (the user's "Minianzeige"): which one, where, how long ago, and the game's
/// /navi command to copy with the channel to pick (`navi_picker`, the user, 29.11.2026: "in der
/// minianzeige das cmd einfach kopieren können um das nav zu aktiveren").
fn boss_mark_line(ui: &mut egui::Ui, m: &grindwatch::bossmarks::Mark, who: &str, now: i64) {
    let line = grindwatch::bossmarks::card_line(m, now);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 12.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 3.0, WARN);
        ui.add(egui::Label::new(RichText::new(line).font(reg(10.5)).color(WARN)).truncate()).on_hover_text(grindwatch::bossmarks::tip(m, None));
    });
    ui.horizontal_wrapped(|ui| {
        ui.add_space(10.0);
        navi_picker(ui, m, who, 10.5);
    });
}

/// A mark's /navi command to copy (see `grindwatch::bossmarks::Mark::navi`): the command as a
/// button like the market's ("/navi alde_d04_d 243/192  kopieren"), for the channel kept for all
/// characters (`bossmarks::channel`), then the letters of the map's channels and "ohne" (the
/// original map). Nothing on the screen tells the channel a character is on: a letter copies the
/// command for that channel at once and is kept from then on, for every character and over a
/// restart, so the player clicks it once.
pub(super) fn navi_picker(ui: &mut egui::Ui, m: &grindwatch::bossmarks::Mark, who: &str, size: f32) {
    let ctx = ui.ctx().clone();
    let chans = m.channels();
    let channel = grindwatch::bossmarks::channel().filter(|c| chans.contains(c));
    let copied_key = egui::Id::new(("navi-copied", who, &m.map, &m.boss));
    let copied = ctx.data(|d| d.get_temp::<(String, Instant)>(copied_key)).filter(|(_, t)| t.elapsed() < Duration::from_secs(3)).map(|(c, _)| c);
    let copy = |cmd: String, pick: Option<Option<char>>| {
        ctx.copy_text(cmd.clone());
        ctx.data_mut(|d| d.insert_temp(copied_key, (cmd, Instant::now())));
        if let Some(c) = pick {
            grindwatch::bossmarks::set_channel(c);
            let _ = grindwatch::config::save_navi_channel(&grindwatch::config::config_path(), c);
        }
        ctx.request_repaint_after(Duration::from_secs(3));
    };
    let Some(cmd) = m.navi(channel) else {
        // No command: the navigation does not know the map, or its name does not fit the map the
        // minimap showed. The cell, to find it by the coordinates under the minimap.
        ui.label(RichText::new(trf!("bei {}, {}", m.x, m.y)).font(reg(size)).color(MUTED)).on_hover_text(grindwatch::bossmarks::tip(m, None));
        return;
    };
    let tip = grindwatch::bossmarks::tip(m, Some(&cmd));
    if market_ui::navi_button(ui, &cmd, copied.as_deref() == Some(cmd.as_str()), size, &tip) {
        copy(cmd.clone(), None);
    }
    if chans.is_empty() {
        return;
    }
    ui.label(RichText::new(tr!("Kanal")).font(reg(size)).color(MUTED)).on_hover_text(channel_tip());
    ui.spacing_mut().item_spacing.x = 2.0;
    for c in chans.iter().copied().map(Some).chain(std::iter::once(None)) {
        let label = c.map_or_else(|| tr!("ohne").to_string(), |c| c.to_string());
        let on = channel == c;
        let text = RichText::new(label).font(semi(size)).color(if on { TEXT } else { MUTED });
        if ui.add(egui::Button::new(text).small().selected(on)).on_hover_text(channel_tip()).clicked() {
            if let Some(cmd) = m.navi(c) {
                copy(cmd, Some(c));
            }
        }
    }
}

/// What the channel letters beside a /navi command do.
fn channel_tip() -> &'static str {
    tr!("Die Map läuft auf Kanälen (a, b, c, d, y, z) und als Original-Map. Die Navigation braucht den Kanal, auf dem dein Char steht, und das Spiel zeigt ihn nirgends an. Klick auf den Buchstaben kopiert den Befehl für diesen Kanal, „ohne“ den für die Original-Map. Der Tracker merkt sich die Wahl für alle Chars, auch nach einem Neustart: einmal anklicken reicht, bis du den Kanal wechselst.")
}

/// The "Map gesamt" line of a character's row in the overview: what it got on the map it farms,
/// since it came there (a short visit elsewhere keeps it, a longer map change starts it over, see
/// `grindwatch::mapstay`). What shows is the player's choice (`show`): its kills, the loot's
/// Zeny, and how many of chosen items it picked up there ("1.234 Witch Starsand"), each amount in
/// semibold with its average per hour beside it; how long it was counted shows in the tooltip.
/// A click on "Map gesamt" opens the choice; the new one comes back once the player changed it.
fn stay_line(ui: &mut egui::Ui, c: &CharView, show: &MapTotalShow) -> Option<MapTotalShow> {
    let s = c.stay.as_ref()?;
    let parts = stay_parts(c, s, show);
    // Nothing counted yet and nothing chosen: no line, as before the choice. A choice of the
    // player's always shows the line, so the menu stays in reach.
    if parts.is_empty() && *show == MapTotalShow::default() {
        return None;
    }
    let tip = stay_tip(c, s, show);
    let mut changed = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        // "Map gesamt" with a small arrow: a click opens the choice (only for a named character,
        // the choice is kept by name).
        let choosable = c.name != UNNAMED;
        let sense = if choosable { Sense::click() } else { Sense::hover() };
        let label = ui.add(egui::Label::new(RichText::new(tr!("Map gesamt")).font(reg(10.0)).color(MUTED)).sense(sense));
        let resp = if choosable {
            let (r, arrow) = ui.allocate_exact_size(Vec2::new(8.0, 10.0), Sense::click());
            let hot = label.hovered() || arrow.hovered();
            let col = if hot { TEXT } else { MUTED };
            let m = Pos2::new(r.center().x, r.center().y + 1.5);
            ui.painter().line_segment([m + Vec2::new(-3.0, -2.5), m], Stroke::new(1.3, col));
            ui.painter().line_segment([m + Vec2::new(3.0, -2.5), m], Stroke::new(1.3, col));
            let both = label.union(arrow);
            if both.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            both.on_hover_text(format!("{}\n\n{}", tr!("Klicken: auswählen, was in dieser Zeile steht (Kills, Zeny, Items wie Witch Starsand)."), tip))
        } else {
            label.on_hover_text(&tip)
        };
        if choosable {
            // Kept by the character's name: the rows of the overview move with the weight.
            let id = egui::Id::new(("map-gesamt-wahl", &c.name));
            egui::Popup::menu(&resp).id(id).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                changed = map_total_menu(ui, s, show);
            });
        }
        for (k, part) in parts.iter().enumerate() {
            if k > 0 {
                ui.add_space(8.0);
            }
            ui.label(RichText::new(&part.0).font(semi(11.0)).color(TEXT)).on_hover_text(&tip);
            if let Some(r) = &part.1 {
                ui.label(RichText::new(r).font(reg(10.0)).color(MUTED)).on_hover_text(&tip);
            }
        }
        // On a short visit elsewhere: which map the totals belong to.
        if s.away.is_some() {
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(trf!("auf {}", s.map)).font(reg(10.0)).color(MUTED)).truncate()).on_hover_text(&tip);
        }
    });
    changed
}

/// The amounts of the "Map gesamt" line in the order shown, each with its average per hour once
/// 5 minutes are behind it: the kills ("1.234 Kills", "317/h"), the loot's Zeny ("1,23 Mio z",
/// "317k/h"), the damage per second over the fighting there ("12,3k DPS", once there is enough of
/// it) and the chosen items ("57 Witch Starsand", "14/h"; 0 while none was picked up).
fn stay_parts(c: &CharView, s: &StayView, show: &MapTotalShow) -> Vec<(String, Option<String>)> {
    let mut parts = Vec::new();
    if show.kills && c.kills.is_some() {
        let rate = (s.kill_secs >= 300.0).then(|| format!("{}/h", fmt_int((s.kills as f64 / s.kill_secs * 3600.0).round() as u64)));
        parts.push((format!("{} Kills", fmt_int(s.kills)), rate));
    }
    if show.zeny && (s.zeny > 0 || s.zeny_secs > 0.0) {
        let rate = (s.zeny_secs >= 300.0).then(|| format!("{}/h", zeny_tiny(s.zeny as f64 / s.zeny_secs * 3600.0)));
        parts.push((zeny_short(s.zeny as f64), rate));
    }
    // Damage per second over the fighting on the map, once there are 5 seconds of it.
    if let (true, Some(dps)) = (show.dps, s.dps) {
        parts.push((format!("{} DPS", zeny_tiny(dps)), None));
    }
    for item in &show.items {
        let n = stay_item(s, item);
        parts.push((format!("{} {}", fmt_int(n), item), (s.zeny_secs >= 300.0).then(|| format!("{}/h", items_per_hour(n, s.zeny_secs)))));
    }
    parts
}

/// The choice of the "Map gesamt" line: kills, Zeny, DPS, and every item picked up on the map (most
/// first, with the amount), ticked on and off. Items chosen earlier that were not picked up here
/// stay in the list (with 0) so they can be ticked off. Returns the new choice once it changed.
fn map_total_menu(ui: &mut egui::Ui, s: &StayView, show: &MapTotalShow) -> Option<MapTotalShow> {
    let mut next = show.clone();
    ui.set_min_width(220.0);
    ui.label(RichText::new(tr!("In der Zeile „Map gesamt“ zeigen:")).font(semi(12.0)).color(TEXT));
    ui.add_space(2.0);
    ui.checkbox(&mut next.kills, RichText::new(tr!("Kills auf der Map")).font(reg(12.0)));
    ui.checkbox(&mut next.zeny, RichText::new(tr!("Zeny (Wert des Loots)")).font(reg(12.0)));
    ui.checkbox(&mut next.dps, RichText::new(tr!("DPS (Schaden pro Sekunde)")).font(reg(12.0)));
    ui.separator();
    ui.label(RichText::new(trf!("Aufgehoben auf {}:", s.map)).font(reg(11.0)).color(MUTED));
    let gone: Vec<&String> = show.items.iter().filter(|i| !s.items.iter().any(|(k, _)| k == *i)).collect();
    if s.items.is_empty() && gone.is_empty() {
        ui.label(RichText::new(tr!("noch nichts")).font(reg(11.5)).color(MUTED));
    }
    egui::ScrollArea::vertical().id_salt("map_total_items").max_height(260.0).show(ui, |ui| {
        let rows = s.items.iter().map(|(k, n)| (k, *n)).chain(gone.into_iter().map(|k| (k, 0)));
        for (item, n) in rows {
            let mut on = next.items.contains(item);
            if ui.checkbox(&mut on, RichText::new(format!("{} ({})", item, fmt_int(n))).font(reg(12.0))).changed() {
                next.toggle_item(item);
            }
        }
    });
    (next != *show).then_some(next)
}

/// How many of the item the character picked up during the stay.
fn stay_item(s: &StayView, item: &str) -> u64 {
    s.items.iter().find(|(k, _)| k == item).map_or(0, |(_, n)| *n)
}

/// Items per hour: whole numbers, one decimal under 10 ("2,5"), so a rare drop does not read 0.
fn items_per_hour(n: u64, secs: f64) -> String {
    let r = n as f64 / secs * 3600.0;
    if n > 0 && r < 10.0 {
        decimal(&format!("{:.1}", r))
    } else {
        fmt_int(r.round() as u64)
    }
}

/// What the "Map gesamt" line of the overview counts (see `grindwatch::mapstay`).
fn stay_tip(c: &CharView, s: &StayView, show: &MapTotalShow) -> String {
    let away_min = (grindwatch::mapstay::AWAY_SECS / 60.0).round();
    // The averages beside the totals, spelled out once there are 5 minutes behind them.
    let kills = if s.kill_secs >= 300.0 {
        per_hour_calc(&format!("{} Kills", fmt_int(s.kills)), s.kill_secs, false, &fmt_int((s.kills as f64 / s.kill_secs * 3600.0).round() as u64))
    } else {
        trf!("{} in {} Zählzeit (pro Stunde ab 5 Minuten)", fmt_int(s.kills), duration_text(s.kill_secs))
    };
    let zeny = if s.zeny_secs >= 300.0 {
        per_hour_calc(&zeny_text(s.zeny as f64), s.zeny_secs, false, &zeny_text(s.zeny as f64 / s.zeny_secs * 3600.0))
    } else {
        trf!("{} in {} Farmzeit (pro Stunde ab 5 Minuten)", zeny_text(s.zeny as f64), duration_text(s.zeny_secs))
    };
    let mut t = trf!(
        "Auf {} seit {} Uhr: was der Char dort bekommen hat, daneben der Durchschnitt pro Stunde (Summe ÷ gezählte Zeit).\nKills: {}. Nur die eigenen des Chars, gezählt wird die Zeit, in der Kills gezählt werden konnten.\nZeny: {}. Farmzeit = Autohunt an und Item-Meldungen gelesen. {}\nEin kurzer Abstecher auf eine andere Map (Lager, Tod, Pots kaufen) setzt nichts zurück und zählt nicht mit. Erst wenn der Char {} Minuten am Stück nicht auf {} ist, beginnt die Summe neu, auf der Map, auf der er dann ist, mit dem, was er dort seit seiner Ankunft bekommen hat.",
        s.map,
        s.since,
        kills,
        zeny,
        price_rule(),
        away_min,
        s.map
    );
    // The chosen items, counted like the Zeny in the farm time.
    for item in &show.items {
        let n = stay_item(s, item);
        let amount = format!("{} {}", fmt_int(n), item);
        let calc = if s.zeny_secs >= 300.0 {
            per_hour_calc(&amount, s.zeny_secs, false, &items_per_hour(n, s.zeny_secs))
        } else {
            trf!("{} in {} Farmzeit (pro Stunde ab 5 Minuten)", amount, duration_text(s.zeny_secs))
        };
        t.push_str(&format!("\n{}: {}.", item, calc));
    }
    // The damage per second: as in the row above, only the time of fighting counts.
    if show.dps {
        t.push_str(&match s.dps {
            Some(dps) => trf!("\nDPS: {} Schaden in {} Kampf = {} pro Sekunde. Kampfzeit wie bei der DPS oben: Pausen von mehr als 5 Sekunden ohne eigenen Treffer zählen nicht.", fmt_int(s.dmg), fight_time(s.dmg_secs), zeny_tiny(dps)),
            None => tr!("\nDPS: noch zu wenig Kampf auf der Map (ab 5 Sekunden und 3 eigenen Treffern in der Kampfmeldung).").to_string(),
        });
    }
    if let Some(away) = s.away {
        let now_on = c.map.as_ref().map_or(tr!("auf einer anderen Map").to_string(), |m| trf!("auf {}", m));
        t.push_str(&trf!(
            "\nGerade {} (seit {} weg): kommt er nicht zurück, beginnt die Summe in {} neu.",
            now_on,
            duration_text(away),
            duration_text((grindwatch::mapstay::AWAY_SECS - away).max(60.0))
        ));
    }
    t.push_str(tr!("\nAlles seit Beginn der Aufzeichnung, über alle Maps: in der Ansicht des Chars (Klick auf die Zeile)."));
    t
}

fn zeny_text(z: f64) -> String {
    if z >= 1_000_000.0 {
        format!("{} z", fmt_compact(z))
    } else {
        format!("{} z", fmt_int(z.round() as u64))
    }
}

/// Start of the recording: "11.10.2026 01:05 Uhr" (files of earlier versions: the day only).
fn since_text(since: &str) -> String {
    if since.contains(':') {
        trf!("{} Uhr", since)
    } else {
        since.to_string()
    }
}

fn zeny_tip(c: &CharView) -> String {
    let total = c.zeny_total.as_ref().map_or(String::new(), |(z, since, secs)| {
        trf!("\nGesamt seit Beginn der Aufzeichnung ({}): {} in {} Farmzeit (Autohunt an, Item-Meldungen gelesen)", since_text(since), zeny_text(*z as f64), duration_text(*secs))
    });
    zeny_tip_rate(c) + &total
}

fn zeny_tip_rate(c: &CharView) -> String {
    if let (Some(z), Some((h, own))) = (c.zeny_per_h, c.zeny_hist) {
        let calc = per_hour_calc(&zeny_text(z * h), h * 3600.0, false, &zeny_text(z));
        return if own {
            trf!(
                "Zeny pro Stunde, geschätzt: auf dieser Map läuft die Messung noch keine 90 Sekunden.\nRechnung: früherer Loot von {} auf dieser Map, {}.\nNach 90 Sekunden auf der Map zählt der aktuelle Loot. {}",
                c.name,
                calc,
                price_rule()
            )
        } else {
            trf!(
                "Zeny pro Stunde, geschätzt: auf dieser Map läuft die Messung noch keine 90 Sekunden.\nRechnung: früherer Loot aller Chars auf dieser Map, {}.\nNach 90 Sekunden auf der Map zählt der aktuelle Loot. {}",
                calc,
                price_rule()
            )
        };
    }
    if c.loot.is_empty() && c.loot_unknown.is_empty() {
        return tr!("Wert der aufgehobenen Items pro Stunde. Dafür im Spiel beim ersten Chat-Tab (deutscher Client: „Kampfmeldung“) die Item-Meldungen („You got …“, deutsch „… x 1 erhalten“) einschalten.\nDann: Wert des Loots der letzten 15 Minuten × 4.").into();
    }
    let calc = match (c.zeny_per_h, c.zeny_window) {
        (Some(z), Some((w, span))) => trf!("Rechnung: {}.", per_hour_calc(&trf!("{} Loot", zeny_text(w as f64)), span, true, &zeny_text(z))),
        _ => tr!("Misst noch: Zeny/h kommt nach 90 Sekunden auf der Map. Dann: Wert des Loots seit Betreten der Map ÷ Minuten × 60, ab 15 Minuten immer der Loot der letzten 15 Minuten × 4.").to_string(),
    };
    let mut t = trf!(
        "Wert der aufgehobenen Items pro Stunde.\n{}\nGelesen aus den Item-Meldungen („You got …“) der Kampfmeldung. {}\nSeit Betreten der Map{}: {}",
        calc,
        price_rule(),
        c.zeny_secs.map_or(String::new(), |d| format!(" {}", trf!("({} gemessen)", duration_text(d)))),
        zeny_text(c.loot_zeny as f64)
    );
    for (name, n, z) in c.loot.iter().take(6) {
        t.push_str(&format!("\n{} × {}: {}", n, name, zeny_text(*z as f64)));
    }
    if !c.loot_unknown.is_empty() {
        t.push_str(&trf!("\nOhne bekannten NPC-Preis: {}", c.loot_unknown.join(", ")));
    }
    t
}


fn hours_text(h: f64) -> String {
    if h < 1.0 {
        format!("{:.0} min", h * 60.0)
    } else {
        decimal(&format!("{:.1} h", h))
    }
}

/// "≈" in front of forecasts that rest on logged data rather than this session's.
fn estimated(c: &CharView, text: String) -> String {
    match c.weight_per_h {
        Some((_, WeightSource::OwnHistory(_) | WeightSource::MapHistory(_))) => format!("≈ {}", text),
        _ => text,
    }
}

/// How the forecasts of the kind did for the character so far, and what the tracker makes of
/// it (see `grindwatch::prognose`); nothing before the first event was judged.
fn learnt_line(c: &CharView, kind: grindwatch::prognose::Kind) -> Option<String> {
    let (_, q) = c.forecast_quality.iter().find(|(k, _)| *k == kind)?;
    let mut s = if q.n == 1 {
        trf!("Gelernt aus dem, was eintrat: {} Prognose dieser Art bisher, im Mittel {:.0} % daneben.", q.n, q.err_pct)
    } else {
        trf!("Gelernt aus dem, was eintrat: {} Prognosen dieser Art bisher, im Mittel {:.0} % daneben.", q.n, q.err_pct)
    };
    s.push(' ');
    match q.factor {
        Some(f) if (f - 1.0).abs() >= 0.005 => s.push_str(&trf!("Die Zeit wird darum mit Faktor {:.2} korrigiert.", f)),
        Some(_) => s.push_str(tr!("Die Zeit stimmt im Mittel, nichts zu korrigieren.")),
        None => s.push_str(&trf!("Ab {} eingetretenen korrigiert der Tracker die Zeit damit.", grindwatch::prognose::MIN_SAMPLES)),
    }
    Some(s)
}

fn level_tip(c: &CharView) -> String {
    let mut lines: Vec<String> = vec![tr!("Zeit bis zum nächsten Base-Level.").to_string()];
    match c.eta_calc {
        Some((left, need, rate)) if rate > 0.0 => {
            let left = left.max(0.0);
            let raw = left / rate * 3600.0;
            lines.push(trf!(
                "Rechnung: {} fehlende EXP ÷ {} EXP pro Stunde = {}.",
                fmt_int(left.round() as u64),
                fmt_int(rate.round() as u64),
                duration_text(raw)
            ));
            // Corrected by how the earlier level-up forecasts of the character did.
            if let Some(eta) = c.eta_secs.filter(|e| raw > 0.0 && (e - raw).abs() >= 30.0) {
                lines.push(trf!(
                    "Das mal {} (gelernt aus früheren Level-Up-Prognosen, siehe unten) = {}.",
                    decimal(&format!("{:.2}", eta / raw)),
                    duration_text(eta)
                ));
            }
            lines.push(trf!(
                "Fehlende EXP: das Level braucht {} EXP, davon fehlen noch {} ({}).",
                fmt_int(need.round() as u64),
                pct(left / need.max(1.0)),
                if c.eta_fill.is_empty() { tr!("Füllung des Base-Balkens").to_string() } else { c.eta_fill.clone() }
            ));
        }
        _ => lines.push(tr!("Rechnung: fehlende EXP bis zum Level ÷ EXP pro Stunde. Dafür braucht der Tracker das Level, die Füllung des Base-Balkens und ein Tempo.").to_string()),
    }
    if !c.eta_pace.is_empty() {
        lines.push(trf!("Tempo: {}.", c.eta_pace));
        // Earlier hunting on the map is part of the pace ("2,5 h frühere Jagd auf dieser Map").
        if c.eta_earlier {
            lines.push(tr!("Gemischt nach Zeit: die eigene Jagd dieser Sitzung zählt mit ihrer Dauer, die frühere Jagd auf dieser Map höchstens wie 1 Stunde. Am Anfang zählt also fast nur die frühere, nach 1 Stunde beide halb, nach 3 Stunden die frühere noch ein Viertel.").to_string());
        }
        lines.push(tr!("Nicht EXP/h der Übersicht: deren 15 Minuten schwanken zu stark für eine Prognose über Stunden (eine Pause, ein Teleport), darum die letzte Stunde Jagdzeit.").to_string());
    }
    if let (Some((lo, hi)), Some(_)) = (c.eta_range, c.eta_secs) {
        let mut why = tr!("was vom Level noch fehlt, ist nur auf einen Pixel des Balkens genau zu sehen").to_string();
        if c.base_frac.is_none() {
            why.push_str(tr!(", und solange sein Ende verdeckt ist, nur so genau wie die seitdem gezählte EXP"));
        }
        if c.eta_spread {
            why.push_str(tr!("; das Tempo schwankt, wie es die Viertelstunden früherer Jagd auf dieser Map taten"));
        }
        lines.push(trf!("Irgendwann zwischen {} und {}: {}.", duration_text(lo), duration_text(hi), why));
    }
    if let Some(l) = learnt_line(c, grindwatch::prognose::Kind::Level) {
        lines.push(l);
    }
    if let Some(q) = c.level_quality_all {
        lines.push(trf!("Alle Chars zusammen: {} Level-Up-Prognosen bewertet, im Median {:.0} % daneben.", q.n, q.err_pct));
    }
    if let Some(t) = &c.table_check {
        lines.push(t.clone());
    }
    if !c.level_check.is_empty() {
        lines.push(tr!("Echtdaten, Level ganz gesehen:").to_string());
        lines.extend(c.level_check.iter().map(|l| format!("  {l}")));
    }
    lines.join("\n")
}

/// A range of times: "1:40–2:05 h", "40–55 min", "12–15 h"; `None` when both ends read the same.
fn range_text(lo: f64, hi: f64) -> Option<String> {
    let (a, b) = ((lo / 60.0).round() as i64, (hi / 60.0).round() as i64);
    if a == b {
        return None;
    }
    Some(if b < 60 {
        format!("{a}–{b} min")
    } else if b < 600 {
        format!("{}:{:02}–{}:{:02} h", a / 60, a % 60, b / 60, b % 60)
    } else {
        let (a, b) = ((a + 30) / 60, (b + 30) / 60);
        if a == b {
            return None;
        }
        format!("{a}–{b} h")
    })
}

/// "Level-Up in" as text (`short`: for the overview and the game overlay, one time): the range
/// how early and late the level may come, at the end of a level only its upper end ("< 14 min");
/// one time where the range has no room, "≈" in front where the EXP left is known too roughly.
fn level_up_text(c: &CharView, short: bool) -> Option<String> {
    let e = c.eta_secs?;
    let d = |s: f64| if short { duration_short(s) } else { duration_text(s) };
    Some(match c.eta_range {
        Some((lo, hi)) if lo < 60.0 => format!("< {}", d((hi / 60.0).ceil() * 60.0)),
        Some((lo, hi)) if !short => range_text(lo, hi).unwrap_or_else(|| d(e)),
        _ if c.eta_exp_wide => format!("≈ {}", d(e)),
        _ => d(e),
    })
}

/// The range under the one time of the overview ("1:40–2:05 h").
fn level_up_sub(c: &CharView) -> String {
    match (c.eta_secs, c.eta_range) {
        (Some(_), Some((lo, hi))) if lo >= 60.0 => range_text(lo, hi).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Time to the next base level at the current pace, for the overview and the game overlay.
fn level_up_cell(c: &CharView) -> (String, Color32) {
    if c.max_level {
        return (tr!("Höchststufe").to_string(), MUTED);
    }
    match (level_up_text(c, true), c.base_per_h) {
        (Some(t), _) => (t, TEXT),
        (None, None) => (tr!("misst…").to_string(), MUTED),
        (None, Some(_)) => ("–".to_string(), MUTED),
    }
}

/// "Job-Level-Up in" as text, like `level_up_text`: in the character's view the range how early
/// and late the job level may come, one time in the overview and the game overlay ("short"),
/// only the upper end where it may come any moment ("< 7 min").
fn job_up_text(c: &CharView, short: bool) -> Option<String> {
    let (e, lo, hi) = c.job_eta?;
    let d = |s: f64| if short { duration_short(s) } else { duration_text(s) };
    Some(match range_text(lo, hi) {
        _ if lo < 60.0 => format!("< {}", d((hi / 60.0).ceil() * 60.0)),
        Some(r) if !short => r,
        _ => d(e),
    })
}

/// Time to the next job level, for the overview and the game overlay: "misst…" while there is no
/// Job progress per hour yet, "–" while the bar does not move or its fill is not read.
fn job_up_cell(c: &CharView) -> (String, Color32) {
    match (job_up_text(c, true), c.job_pct_per_h) {
        _ if c.max_level => ("–".to_string(), MUTED),
        (Some(t), _) => (t, TEXT),
        (None, None) => (tr!("misst…").to_string(), MUTED),
        (None, Some(_)) => ("–".to_string(), MUTED),
    }
}

/// What "Job-Level-Up in" means and how it is calculated.
fn job_up_tip(c: &CharView) -> String {
    let mut lines: Vec<String> = vec![tr!("Zeit bis zum nächsten Job-Level.").to_string()];
    match (c.job_eta, c.job_fill_px, c.job_pct_per_h) {
        (Some((e, lo, hi)), Some((filled, len)), Some(r)) => {
            let left = 1.0 - filled as f64 / len.max(1) as f64;
            lines.push(trf!("Rechnung: {} fehlen am Job-Balken ÷ {} Job pro Stunde = {}.", pct(left), format!("+{}", pct(r / 100.0)), duration_text(e)));
            lines.push(trf!(
                "Gefüllt sind {} von {} Pixeln des Job-Balkens. Das Spiel zeigt ihn nur auf einen Pixel genau, darum irgendwann zwischen {} und {}.",
                filled,
                len,
                duration_text(lo),
                duration_text(hi)
            ));
            lines.push(tr!("Das Tempo ist „Job pro Stunde“ dieser Messung. Ein höheres Job-Level braucht mehr Job-EXP: Liegt in der Messung schon ein Job-Level-Up, zählt das schnellere alte Level mit, und die Zeit kann etwas zu kurz sein.").to_string());
        }
        _ if c.job_frac.is_some_and(|f| f >= 1.0) => lines.push(tr!("Der Job-Balken ist voll: das höchste Job-Level, das Spiel gibt dort keine Job-EXP mehr.").to_string()),
        (_, Some(_), Some(_)) => lines.push(tr!("Der Job-Balken wächst gerade nicht, darum keine Zeit.").to_string()),
        (_, None, Some(_)) => lines.push(tr!("Die Füllung des Job-Balkens ist nicht zu sehen (Fenster darüber oder Ende verdeckt), darum keine Zeit.").to_string()),
        _ => lines.push(tr!("Rechnung: was am Job-Balken noch fehlt ÷ Job pro Stunde. Kommt nach 90 Sekunden Jagd, sobald der Job-Balken ein paar Pixel gewachsen ist.").to_string()),
    }
    lines.join("\n")
}

/// Time until the inventory is full for the autohunt, coloured by how soon.
fn full_cell(c: &CharView) -> (String, Color32) {
    match (c.weight_full_secs, c.weight, c.weight_steady) {
        _ if c.autohunt == Some(false) => ("–".to_string(), MUTED),
        _ if c.no_loot => (no_loot_word(c).to_string(), MUTED),
        // Full by its potions: nothing picked up now, but the autopot frees it by itself.
        _ if c.pots_over.is_some() => (tr!("voll").to_string(), WARN),
        (Some(s), _, _) if s <= 0.0 => (tr!("voll").to_string(), BAD),
        (Some(s), _, _) => (estimated(c, duration_short(s)), if s < 600.0 { BAD } else if s < 1800.0 { WARN } else { TEXT }),
        (None, None, _) if c.basic_short => (tr!("Fenster groß").to_string(), MUTED),
        (None, None, _) => ("Alt+E".to_string(), MUTED),
        (None, Some(_), true) => (tr!("steigt nicht").to_string(), MUTED),
        (None, Some(_), false) => (tr!("misst…").to_string(), MUTED),
    }
}

/// Zeny per hour in short; "≈" while it rests on what was earned on the map before.
fn zeny_cell(c: &CharView) -> (String, Color32) {
    match c.zeny_per_h {
        Some(z) if c.zeny_hist.is_some() => (format!("≈{}", zeny_tiny(z)), MUTED),
        Some(z) => (zeny_tiny(z), TEXT),
        None if !c.loot.is_empty() || !c.loot_unknown.is_empty() => (tr!("misst…").to_string(), MUTED),
        None => ("–".to_string(), MUTED),
    }
}

fn weight_text(w: (u32, u32, f64)) -> String {
    let share = w.0 as f64 / w.1.max(1) as f64;
    let age = if w.2 >= 120.0 { trf!(", vor {}", duration_text(w.2)) } else { String::new() };
    format!("{} / {} ({:.0} %{})", fmt_int(w.0 as u64), fmt_int(w.1 as u64), share * 100.0, age)
}

// The game overlay lives in its own file but inside this module, so it shares the palette, the
// helpers and the portrait textures of the overview.
#[path = "overlay.rs"]
mod overlay;
// In-app updates: the header button, its panel and the line on the help page.
#[path = "update_ui.rs"]
mod update_ui;
// The "Markt" page: prices of the player stores, sharing and the market server.
#[path = "market_ui.rs"]
mod market_ui;
// The "×" hides the window behind its icon in the notification area; the tracker goes on.
#[path = "background_ui.rs"]
mod background_ui;
// The language of the texts: the choice at the top right.
#[path = "lang_ui.rs"]
mod lang_ui;
// The death clips: the skull among the buttons at the top.
#[path = "clips_ui.rs"]
mod clips_ui;
// The MVP timers: the MVP sign among the buttons at the top.
#[path = "mvp_ui.rs"]
mod mvp_ui;

/// A notifications page: Telegram (paper plane at the top) or WhatsApp (green bubble next to it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Channel {
    Telegram,
    WhatsApp,
}

pub struct App {
    shared: Arc<Mutex<Shared>>,
    /// Selected client, `None` = overview.
    selected: Option<isize>,
    tex: HashMap<isize, (u64, TextureHandle)>,
    /// Icons of inventory items (SP potions), by signature.
    pot_tex: HashMap<String, TextureHandle>,
    icon: Option<TextureHandle>,
    banner: Option<(String, Instant)>,
    first: bool,
    start_minimized: bool,
    /// The price list is open (Zeny bag at the top).
    show_prices: bool,
    /// Text in each item's price field while it is edited.
    price_edit: HashMap<String, String>,
    /// Notifications: the network thread and which page is open (the Telegram one at the paper
    /// plane, the WhatsApp one at the green bubble at the top).
    notifier: Notifier,
    notify: Option<Channel>,
    /// Telegram: the token field (and the saved token it was last filled from), and whether it
    /// shows the token.
    tg_token: String,
    tg_token_seen: String,
    tg_show: bool,
    /// WhatsApp: number and key fields, the saved pair they were last filled from, key shown.
    wa_phone: String,
    wa_key: String,
    wa_seen: (String, String),
    wa_show: bool,
    /// The guide is open ("?" at the top; by itself on the very first start).
    /// A picture of the overview is being taken for Telegram (since when).
    capture: Option<Instant>,
    /// The game overlay: its settings panel and the state of its window.
    overlay: overlay::OverlayUi,
    /// The night-rest setting is open under the header (moon next to the name).
    show_plan: bool,
    /// "Gesamt auf 0 setzen" was clicked once and waits for the confirmation (since when).
    zeny_reset_ask: Option<Instant>,
    /// The "Markt" page is open (stall at the top), and its state.
    show_market: bool,
    market: market_ui::MarketUi,
    /// The reset button of this map was clicked once and waits for the confirmation.
    map_reset_ask: Option<(String, Instant)>,
    /// "Messung neu starten" of this client was clicked once and waits for the second click.
    char_reset_ask: Option<(isize, Instant)>,
    /// The circular arrow among the header buttons ("Sitzung neu starten") was clicked: its
    /// question shows under the header until it is answered.
    session_reset_ask: bool,
    /// "Entfernen" was clicked at this character name and waits for the confirmation.
    name_remove_ask: Option<(String, Instant)>,
    /// Updates: the check in the background and their place in the window.
    update: update_ui::UpdateUi,
    background: background_ui::Background,
    /// The language choice at the top right.
    lang: lang_ui::LangUi,
    /// The page of the death clips is open (skull at the top), and its state.
    show_clips: bool,
    clips: clips_ui::ClipsUi,
    /// The page of the WoE clips is open (the castle with "WoE" at the top), and its state.
    show_woe: bool,
    /// The MVP page is open (the MVP sign at the top).
    show_mvp: bool,
    woe: clips_ui::ClipsUi,
}

/// Fonts of Windows for what Inter and egui's own fonts lack: the scripts that names in the game
/// may have (the game writes them with Tahoma and a second font, see `uifont`), Segoe UI for
/// Armenian, Georgian, Hebrew and Arabic, Leelawadee UI for Thai, Malgun Gothic for Hangul, MS
/// Gothic for the Han ideographs (a merchant "恨无涯", read from the pixels since `uifont::HAN`); and
/// Segoe UI Emoji for the emoji of the Telegram messages in "Verlauf" (🔌, 🎒, 🏠). Without them
/// a Korean merchant or character showed as a row of empty boxes. Mapped from the file once for
/// the whole run, not read: only the pages egui reads are loaded, shared with the file cache of
/// Windows (the five together are 37 MB), and egui copies the bytes of a font that is not
/// `'static` for every window.
fn system_fallbacks() -> &'static [(&'static str, &'static [u8])] {
    static FONTS: std::sync::OnceLock<Vec<(&'static str, &'static [u8])>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        let dir = std::env::var_os("WINDIR").map(|w| std::path::PathBuf::from(w).join("Fonts")).unwrap_or_else(|| "C:\\Windows\\Fonts".into());
        let map = |file: &str| -> Option<&'static [u8]> {
            let f = std::fs::File::open(dir.join(file)).ok()?;
            // Safety: the fonts of Windows are not written while Windows runs (an update replaces
            // them at the restart), so the mapped bytes do not change under egui.
            let m = unsafe { memmap2::Mmap::map(&f) }.ok()?;
            Some(&**Box::leak(Box::new(m)))
        };
        [("segoe-ui", "segoeui.ttf"), ("leelawadee-ui", "LeelawUI.ttf"), ("malgun-gothic", "malgun.ttf"), ("ms-gothic", "msgothic.ttc"), ("segoe-ui-emoji", "seguiemj.ttf")]
            .into_iter()
            .filter_map(|(name, file)| Some((name, map(file)?)))
            .collect()
    })
}

/// Inter for all text: regular as the proportional font, semibold as the family "semi" (see
/// `semi`). After egui's own fonts come those of Windows for other scripts (`system_fallbacks`).
fn font_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("inter".into(), Arc::new(egui::FontData::from_static(REGULAR)));
    fonts.font_data.insert("inter-semi".into(), Arc::new(egui::FontData::from_static(SEMIBOLD)));
    for &(name, data) in system_fallbacks() {
        fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_static(data)));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().push(name.into());
    }
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "inter".into());
    let mut semi_fam = vec!["inter-semi".to_string()];
    semi_fam.extend(fonts.families.get(&FontFamily::Proportional).unwrap().iter().skip(1).cloned());
    fonts.families.insert(FontFamily::Name("semi".into()), semi_fam);
    fonts
}

/// The app's fonts and look: dark, its colours, rounded widgets.
fn set_app_look(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
    let mut style = (*ctx.global_style()).clone();
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.extreme_bg_color = BG;
    v.widgets.noninteractive.bg_fill = SURFACE;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.bg_fill = SURFACE;
    v.widgets.inactive.weak_bg_fill = SURFACE;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.corner_radius = CornerRadius::same(8);
    v.widgets.hovered.bg_fill = LINE;
    v.widgets.hovered.weak_bg_fill = LINE;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, MUTED);
    v.widgets.hovered.corner_radius = CornerRadius::same(8);
    v.widgets.active.bg_fill = LINE;
    v.widgets.active.weak_bg_fill = LINE;
    v.widgets.active.corner_radius = CornerRadius::same(8);
    v.widgets.open.bg_fill = LINE;
    v.widgets.open.weak_bg_fill = LINE;
    v.widgets.open.corner_radius = CornerRadius::same(8);
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(255, 173, 33, 60);
    v.selection.stroke = Stroke::new(1.0, BASE);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_stroke = Stroke::new(1.0, LINE);
    style.visuals = v;
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.interaction.selectable_labels = false;
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.text_styles.insert(egui::TextStyle::Body, reg(14.0));
    style.text_styles.insert(egui::TextStyle::Button, reg(14.0));
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_global_style(style);
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<Mutex<Shared>>, notifier: Notifier, start_minimized: bool, _first_start: bool) -> Self {
        set_app_look(&cc.egui_ctx);
        // The watch over the game's files: short names again after a patch, and star crumbs
        // still waiting for data.grf from a click on the market page before.
        grindwatch::kurznamen_spiel::resume();

        let icon = grindwatch::imageops::load_png_rgba_bytes(ICON).ok().map(|i| {
            cc.egui_ctx.load_texture("icon", egui::ColorImage::from_rgba_unmultiplied([i.w as usize, i.h as usize], &i.data), TextureOptions::LINEAR)
        });
        Self {
            shared,
            selected: None,
            tex: HashMap::new(),
            pot_tex: HashMap::new(),
            icon,
            banner: None,
            first: true,
            start_minimized,
            show_prices: false,
            price_edit: HashMap::new(),
            notifier,
            notify: None,
            tg_token: String::new(),
            tg_token_seen: String::new(),
            tg_show: false,
            wa_phone: String::new(),
            wa_key: String::new(),
            wa_seen: (String::new(), String::new()),
            wa_show: false,
            capture: None,
            overlay: Default::default(),
            show_plan: false,
            zeny_reset_ask: None,
            map_reset_ask: None,
            char_reset_ask: None,
            session_reset_ask: false,
            name_remove_ask: None,
            update: update_ui::UpdateUi::new(&cc.egui_ctx),
            background: Default::default(),
            lang: lang_ui::LangUi::new(),
            show_market: false,
            market: Default::default(),
            show_clips: false,
            clips: Default::default(),
            show_woe: false,
            show_mvp: false,
            woe: Default::default(),
        }
    }

    fn avatar_tex(&mut self, ctx: &egui::Context, id: isize, av: &Option<(u64, Arc<Rgba>)>) -> Option<TextureHandle> {
        let (ver, img) = av.as_ref()?;
        if let Some((v, t)) = self.tex.get(&id) {
            if v == ver {
                return Some(t.clone());
            }
        }
        let t = ctx.load_texture(
            format!("av_{}_{}", id, ver),
            egui::ColorImage::from_rgba_unmultiplied([img.w as usize, img.h as usize], &img.data),
            TextureOptions::LINEAR,
        );
        self.tex.insert(id, (*ver, t.clone()));
        Some(t)
    }

    /// The icon of an inventory item (SP potions), made once per signature.
    fn pot_icon(&mut self, ctx: &egui::Context, sig: &str, icon: &Rgba) -> TextureHandle {
        self.pot_tex
            .entry(sig.to_string())
            .or_insert_with(|| ctx.load_texture(format!("pot_{}", sig), egui::ColorImage::from_rgba_unmultiplied([icon.w as usize, icon.h as usize], &icon.data), TextureOptions::NEAREST))
            .clone()
    }

    fn avatar(&mut self, ui: &mut egui::Ui, c: &CharView, size: f32) {
        let ctx = ui.ctx().clone();
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        let r = CornerRadius::same((size * 0.22) as u8);
        ui.painter().rect_filled(rect, r, SURFACE);
        if let Some(t) = self.avatar_tex(&ctx, c.id, &c.avatar) {
            egui::Image::new((t.id(), Vec2::splat(size))).corner_radius(r).paint_at(ui, rect);
        } else {
            let initial = c.name.chars().find(|ch| ch.is_alphanumeric()).unwrap_or('?').to_uppercase().to_string();
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, initial, semi(size * 0.42), MUTED);
            if !c.name.starts_with("Name wird") {
                resp.on_hover_text(portrait_how());
            }
        }
        if c.state == ClientState::Minimized {
            ui.painter().rect_filled(rect, r, Color32::from_rgba_unmultiplied(26, 28, 48, 150));
        }
    }

    /// Thin in-game style bar; red below a quarter for HP.
    fn vital_bar(p: &egui::Painter, rect: Rect, v: Option<Vital>, color: Color32) {
        p.rect_filled(rect, CornerRadius::same(2), Color32::from_rgb(40, 43, 74));
        if let Some(v) = v {
            let fill = if color == HP && v.share() < 0.25 { BAD } else { color };
            let w = rect.width() * v.share().clamp(0.0, 1.0) as f32;
            p.rect_filled(Rect::from_min_size(rect.min, Vec2::new(w, rect.height())), CornerRadius::same(2), fill);
        }
    }

    fn vital_text(label: &str, v: Option<Vital>) -> String {
        match v {
            Some(v) => format!("{} {} / {} ({:.0} %)", label, fmt_int(v.cur as u64), fmt_int(v.max as u64), v.share() * 100.0),
            None => format!("{} –", label),
        }
    }

    fn exp_strip(ui: &mut egui::Ui, c: &CharView) {
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 14.0), Sense::hover());
        let p = ui.painter();
        let label_w = 64.0;
        let mid = rect.center().x;
        let left = Rect::from_min_max(rect.min, Pos2::new(mid - label_w / 2.0 - 3.0, rect.max.y));
        let right = Rect::from_min_max(Pos2::new(mid + label_w / 2.0 + 3.0, rect.min.y), rect.max);
        let track = Color32::from_rgb(40, 43, 74);
        p.rect_filled(left, CornerRadius::same(4), track);
        p.rect_filled(right, CornerRadius::same(4), track);
        if let Some(b) = c.base_frac.or(c.base_frac_est) {
            let fw = left.width() * b as f32;
            let color = if c.base_frac.is_some() { BASE } else { BASE.gamma_multiply(0.7) };
            p.rect_filled(Rect::from_min_max(Pos2::new(left.max.x - fw, left.min.y), left.max), CornerRadius::same(4), color);
        } else if c.base_hidden {
            // Hatched: the end of the fill is covered in the game (chat input line).
            let mut x = left.min.x;
            while x < left.max.x {
                p.line_segment([Pos2::new(x, left.max.y), Pos2::new((x + 8.0).min(left.max.x), left.min.y)], Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 173, 33, 90)));
                x += 6.0;
            }
        }
        if let Some(j) = c.job_frac {
            let fw = right.width() * j as f32;
            p.rect_filled(Rect::from_min_max(right.min, Pos2::new(right.min.x + fw, right.max.y)), CornerRadius::same(4), JOB);
        }
        for k in 1..10 {
            for r in [left, right] {
                let x = r.min.x + r.width() * k as f32 / 10.0;
                p.line_segment([Pos2::new(x, r.min.y + 4.0), Pos2::new(x, r.max.y - 4.0)], Stroke::new(1.0, Color32::from_rgba_unmultiplied(26, 28, 48, 90)));
            }
        }
        let lab = Rect::from_center_size(rect.center(), Vec2::new(label_w, rect.height() + 6.0));
        p.rect_filled(lab, CornerRadius::same(5), BG);
        p.text(lab.center(), egui::Align2::CENTER_CENTER, c.level.map_or("Lv –".into(), |l| format!("Lv {}", l)), semi(12.0), TEXT);
    }

    fn spark(ui: &mut egui::Ui, c: &CharView) {
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 46.0), Sense::hover());
        let p = ui.painter();
        if c.spark.len() < 2 {
            let y = rect.max.y - 1.0;
            let mut x = rect.min.x;
            while x < rect.max.x {
                p.line_segment([Pos2::new(x, y), Pos2::new((x + 4.0).min(rect.max.x), y)], Stroke::new(1.0, LINE));
                x += 9.0;
            }
            p.text(Pos2::new(rect.min.x, rect.max.y - 8.0), egui::Align2::LEFT_BOTTOM, tr!("Der Verlauf erscheint nach den ersten 10 Minuten"), reg(12.0), MUTED);
            return;
        }
        let hi = c.spark.iter().cloned().fold(f32::MIN, f32::max);
        let lo = c.spark.iter().cloned().fold(f32::MAX, f32::min);
        let mid = (hi + lo) / 2.0;
        let half = ((hi - lo) / 2.0).max(mid.abs() * 0.08).max(1.0) * 1.25;
        let n = c.spark.len();
        let pts: Vec<Pos2> = c
            .spark
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let t = ((v - (mid - half)) / (2.0 * half)).clamp(0.0, 1.0);
                Pos2::new(rect.min.x + rect.width() * i as f32 / (n - 1) as f32, rect.max.y - 3.0 - (rect.height() - 8.0) * t)
            })
            .collect();
        let mut mesh = egui::Mesh::default();
        for (i, pt) in pts.iter().enumerate() {
            let a = (i * 2) as u32;
            mesh.colored_vertex(*pt, Color32::from_rgba_unmultiplied(255, 173, 33, 46));
            mesh.colored_vertex(Pos2::new(pt.x, rect.max.y), Color32::from_rgba_unmultiplied(255, 173, 33, 0));
            if i > 0 {
                mesh.add_triangle(a - 2, a - 1, a);
                mesh.add_triangle(a - 1, a, a + 1);
            }
        }
        p.add(mesh);
        p.add(egui::Shape::line(pts.clone(), Stroke::new(2.0, BASE)));
        if let Some(last) = pts.last() {
            p.circle_filled(*last, 3.5, BASE);
        }
        if resp.hovered() {
            if let Some(h) = ui.ctx().pointer_hover_pos() {
                let i = (((h.x - rect.min.x) / rect.width()) * (n - 1) as f32).round().clamp(0.0, (n - 1) as f32) as usize;
                let mins = (n - 1 - i) * 5;
                let v = c.spark[i] as f64;
                resp.on_hover_text(trf!(
                    "{} EXP pro Stunde in den 5 Minuten Jagdzeit bis vor {} min.\nRechnung: {} EXP in diesen 5 Minuten × 12 = {} pro Stunde. Jagdzeit: Pausen ohne Kampf zählen nicht.",
                    fmt_compact(v),
                    mins,
                    fmt_int((v / 12.0).round().max(0.0) as u64),
                    fmt_int(v.round().max(0.0) as u64)
                ));
            }
        }
    }

    fn status_row(ui: &mut egui::Ui, label: &str, (tone, text): &(Tone, String)) -> egui::Response {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 18.0), Sense::hover());
            ui.painter().circle_filled(Pos2::new(r.center().x, r.center().y + 1.0), 4.0, tone_color(*tone));
            ui.add_sized(Vec2::new(78.0, 18.0), egui::Label::new(RichText::new(label).font(reg(13.0)).color(MUTED)));
            ui.add(egui::Label::new(RichText::new(text).font(reg(13.5)).color(TEXT)).wrap());
        })
        .response
    }

    /// A labelled value on one line: muted label, the value in semibold, an optional second
    /// value after it.
    fn stat(ui: &mut egui::Ui, label: &str, value: &str, sub: &str, color: Color32, tip: &str) -> egui::Response {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(label).font(reg(10.0)).color(MUTED)).on_hover_text(tip);
            ui.add(egui::Label::new(RichText::new(value).font(semi(12.5)).color(color)).truncate()).on_hover_text(tip);
            if !sub.is_empty() {
                ui.add(egui::Label::new(RichText::new(sub).font(reg(10.0)).color(MUTED)).truncate()).on_hover_text(tip);
            }
        })
        .response
    }

    /// The Zeny bag button at the top: opens the price list.
    fn zeny_bag(ui: &mut egui::Ui, active: bool) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        if resp.hovered() || active {
            p.rect_filled(r, CornerRadius::same(7), if active { LINE } else { SURFACE });
        }
        let c = r.center();
        let gold = BASE;
        let dark = Color32::from_rgb(200, 128, 18);
        // Neck and tie, then the round body with a "z".
        p.add(egui::Shape::convex_polygon(
            vec![c + Vec2::new(-4.5, -9.0), c + Vec2::new(4.5, -9.0), c + Vec2::new(2.5, -4.5), c + Vec2::new(-2.5, -4.5)],
            dark,
            Stroke::NONE,
        ));
        p.circle_filled(c + Vec2::new(0.0, 2.5), 7.5, gold);
        p.line_segment([c + Vec2::new(-3.5, -4.5), c + Vec2::new(3.5, -4.5)], Stroke::new(1.6, Color32::from_rgb(120, 70, 10)));
        p.text(c + Vec2::new(0.0, 2.8), egui::Align2::CENTER_CENTER, "z", semi(11.0), BG);
        resp
    }

    /// The night-rest chip next to the name: a crescent moon and the times ("23:30–08:30").
    /// Small circular-arrow button that resets something; `armed` while its confirmation is open.
    fn reset_icon(ui: &mut egui::Ui, armed: bool) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(20.0, 17.0), Sense::click());
        let p = ui.painter();
        if resp.hovered() || armed {
            p.rect_filled(r.expand(1.0), CornerRadius::same(5), if armed { Color32::from_rgba_unmultiplied(255, 196, 92, 40) } else { LINE });
        }
        let col = if armed { WARN } else if resp.hovered() { TEXT } else { MUTED };
        reset_arrow(p, r.center(), col);
        resp
    }

    /// The circular arrow among the header buttons: starts the session of every character over,
    /// once the question under the header was answered with yes (`session_reset_panel`).
    fn session_reset_button(&mut self, ui: &mut egui::Ui) {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let active = self.session_reset_ask;
        let p = ui.painter();
        if resp.hovered() || active {
            p.rect_filled(r, CornerRadius::same(7), if active { LINE } else { SURFACE });
        }
        reset_arrow_sized(p, r.center(), 1.5, if active || resp.hovered() { TEXT } else { MUTED });
        if resp.on_hover_text(session_restart_tip()).clicked() {
            self.session_reset_ask = !active;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.session_reset_ask = false;
        }
    }

    /// The question of the circular arrow among the header buttons, under the header.
    fn session_reset_panel(&mut self, ui: &mut egui::Ui) {
        if !self.session_reset_ask {
            return;
        }
        ui.add_space(6.0);
        egui::Frame::NONE.fill(SURFACE).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr!("Alle Daten der Sitzung für EXP und Zeny zurücksetzen?")).font(semi(13.0)).color(TEXT));
            ui.add(
                egui::Label::new(RichText::new(tr!("EXP/h, Kills, Kills/h und Zeny/h aller Chars fangen neu an. Gesamt-Zeny, Gesamt-Kills und die Werte der Maps bleiben.")).font(reg(12.0)).color(MUTED))
                    .wrap(),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new(tr!("Ja, zurücksetzen")).font(reg(12.0)).color(WARN))).clicked() {
                    self.session_reset_ask = false;
                    self.reset_all_chars();
                }
                if ui.add(egui::Button::new(RichText::new(tr!("Abbrechen")).font(reg(12.0)).color(MUTED))).clicked() {
                    self.session_reset_ask = false;
                }
            });
        });
    }

    /// The button under a character's name that starts its measurement over: the circular
    /// arrow and the label in a framed button. `armed` after the first click: in warning colour,
    /// asking for the second one (like the arrow beside the overlay).
    fn restart_button(ui: &mut egui::Ui, armed: bool) -> egui::Response {
        let text = if armed { tr!("Nochmal klicken: Messung neu starten") } else { tr!("Messung neu starten") };
        let galley = ui.painter().layout_no_wrap(text.to_string(), semi(12.5), Color32::PLACEHOLDER);
        let (r, resp) = ui.allocate_exact_size(Vec2::new(34.0 + galley.size().x + 12.0, 28.0), Sense::click());
        let (fill, edge, arrow, label) = if armed {
            (Color32::from_rgba_unmultiplied(255, 196, 92, 40), WARN.gamma_multiply(0.7), WARN, WARN)
        } else if resp.hovered() {
            (LINE, MUTED.gamma_multiply(0.6), TEXT, TEXT)
        } else {
            (SURFACE, LINE, MUTED, TEXT)
        };
        if ui.is_rect_visible(r) {
            let p = ui.painter();
            p.rect(r, CornerRadius::same(7), fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
            reset_arrow(p, Pos2::new(r.left() + 17.0, r.center().y), arrow);
            p.galley(Pos2::new(r.left() + 34.0, r.center().y - galley.size().y / 2.0), galley, label);
        }
        resp
    }

    /// The bell of the storage plan, a hand bell like the Kafra service's (our own drawing),
    /// about 14 × 18 around `c`: wooden grip with a knob, a ribbon tied round its foot, the bell
    /// in `col` with a flared rim and a little shine, and the clapper below.
    fn paint_bell(p: &egui::Painter, c: Pos2, col: Color32) {
        const K: f32 = 0.9;
        let v = |x: f32, y: f32| c + Vec2::new(x * K, y * K);
        let wood = Color32::from_rgb(186, 120, 66);
        let ribbon = if col == BAD { TEXT } else { Color32::from_rgb(240, 98, 132) };
        // Grip and knob.
        p.rect_filled(Rect::from_min_max(v(-1.3, -10.2), v(1.3, -4.4)), CornerRadius::same(1), wood);
        p.circle_filled(v(0.0, -10.8), 2.0 * K, wood);
        // The bell: a rounded top widening downwards, then the flared rim.
        let mut body: Vec<Pos2> = (0..=10)
            .map(|i| {
                let a = std::f32::consts::PI * i as f32 / 10.0;
                v(-4.0 * a.cos(), -1.6 - 2.8 * a.sin())
            })
            .collect();
        body.extend([v(5.6, 3.0), v(-5.6, 3.0)]);
        p.add(egui::Shape::convex_polygon(body, col, Stroke::NONE));
        p.rect_filled(Rect::from_min_max(v(-7.4, 2.4), v(7.4, 4.9)), CornerRadius::same(2), col);
        p.line_segment([v(-1.8, -2.6), v(-3.2, 1.8)], Stroke::new(1.1, Color32::from_white_alpha(120)));
        // Clapper.
        p.circle_filled(v(0.0, 6.5), 1.7 * K, col.gamma_multiply(0.8));
        // The ribbon round the foot of the grip, with its two short ends.
        p.rect_filled(Rect::from_min_max(v(-2.4, -5.4), v(2.4, -3.9)), CornerRadius::same(1), ribbon);
        p.line_segment([v(0.6, -4.6), v(3.4, -2.2)], Stroke::new(1.3, ribbon));
        p.line_segment([v(0.6, -4.6), v(2.0, -1.6)], Stroke::new(1.3, ribbon));
    }

    /// The storage plan in the header, one of the buttons on the right: the bell (our own
    /// drawing), red with a dot when the next run is due within 15 minutes; the deadline is in
    /// the tooltip.
    fn bell_button(ui: &mut egui::Ui, active: bool, urgent: bool) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        if resp.hovered() || active {
            p.rect_filled(r, CornerRadius::same(7), if active { LINE } else { SURFACE });
        }
        Self::paint_bell(p, Pos2::new(r.center().x, r.center().y + 2.0), if urgent { BAD } else { BASE });
        if urgent {
            p.circle_filled(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, BAD);
            p.circle_stroke(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, Stroke::new(1.5, BG));
        }
        resp
    }

    /// A time of day as two drag values (hours : minutes); true when it changed.
    fn time_edit(ui: &mut egui::Ui, minutes: &mut u32) -> bool {
        let mut h = *minutes / 60 % 24;
        let mut m = *minutes % 60;
        let ch = ui.add(egui::DragValue::new(&mut h).range(0..=23).custom_formatter(|v, _| format!("{:02}", v as u32))).changed();
        ui.label(RichText::new(":").font(reg(13.0)).color(TEXT));
        let cm = ui.add(egui::DragValue::new(&mut m).range(0..=59).speed(0.5).custom_formatter(|v, _| format!("{:02}", v as u32))).changed();
        if ch || cm {
            *minutes = h * 60 + m;
        }
        ch || cm
    }

    /// A small rounded tag: the window of a storage run, a weekday, a mode.
    fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) -> egui::Response {
        Self::tag(ui, text, semi(12.0), fg, bg, None)
    }

    /// A rounded tag drawn in one piece (so that a row of them wraps as a whole): a small
    /// picture in front if given, then the text.
    fn tag(ui: &mut egui::Ui, text: &str, font: FontId, fg: Color32, bg: Color32, pic: Option<egui::TextureId>) -> egui::Response {
        const PIC: f32 = 16.0;
        let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
        let left = if pic.is_some() { 2.0 + PIC + 5.0 } else { 7.0 };
        let size = Vec2::new(left + galley.size().x + 7.0, (galley.size().y + 4.0).max(PIC + 4.0).round());
        let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
        if ui.is_rect_visible(r) {
            let p = ui.painter();
            p.rect_filled(r, CornerRadius::same(6), bg);
            if let Some(t) = pic {
                let at = Rect::from_min_size(Pos2::new(r.left() + 2.0, r.center().y - PIC / 2.0), Vec2::splat(PIC));
                egui::Image::new((t, Vec2::splat(PIC))).corner_radius(4).paint_at(ui, at);
            }
            p.galley(Pos2::new(r.left() + left, r.center().y - galley.size().y / 2.0), galley, fg);
        }
        resp
    }

    /// A character of a storage run as a small tag: its portrait while its client is open, and
    /// the name.
    fn char_chip(&mut self, ui: &mut egui::Ui, name: &str, views: &[CharView], color: Color32) {
        let ctx = ui.ctx().clone();
        let pic = views
            .iter()
            .find(|v| v.avatar.is_some() && grindwatch::names::same_name(&v.name, name))
            .and_then(|v| self.avatar_tex(&ctx, v.id, &v.avatar))
            .map(|t| t.id());
        Self::tag(ui, name, reg(12.5), color, BG, pic);
    }

    /// Why a storage run comes when it does, for the texts after its time.
    fn run_reason(r: &grindwatch::storageplan::Run) -> &'static str {
        if r.before_woe {
            tr!("vor der WoE")
        } else if r.before_away {
            tr!("bevor du weg bist")
        } else if r.before_sleep {
            tr!("vor dem Schlafen")
        } else if r.everyone {
            tr!("einmal alle")
        } else {
            ""
        }
    }

    /// The time tag of a storage run, `from` and `until` in seconds from now: text and colours.
    /// `next`: the next run (its colour says how urgent it is); `words`: "zwischen 01:10 und
    /// 02:30" instead of "01:10–02:30".
    fn run_when(from: f64, until: f64, next: bool, words: bool) -> (String, Color32, Color32) {
        run_when_at(from, until, next, words, |secs| (chrono::Local::now() + chrono::Duration::seconds(secs as i64)).format("%H:%M").to_string())
    }
}

/// `App::run_when` with the clock given: `clock(secs)` is the time of day `secs` from now. The
/// game overlay shares it, and its tests pass a fixed clock.
fn run_when_at(from: f64, until: f64, next: bool, words: bool, clock: impl Fn(f64) -> String) -> (String, Color32, Color32) {
    let (text, open) = if until <= 60.0 {
        (tr!("jetzt").to_string(), true)
    } else if from <= 60.0 {
        (trf!("bis {}", clock(until)), true)
    } else if words {
        (trf!("zwischen {} und {}", clock(from), clock(until)), false)
    } else {
        (format!("{}–{}", clock(from), clock(until)), false)
    };
    let (fg, bg) = match (next, open) {
        (true, true) if until <= 900.0 => (BG, BAD),
        (true, true) => (BG, BASE),
        _ => (TEXT, LINE),
    };
    (text, fg, bg)
}

/// A circular arrow ("start over") around `c`, about 12 points across: an open circle from the
/// top right round to the top left, the arrow head at its start.
fn reset_arrow(p: &egui::Painter, c: Pos2, col: Color32) {
    reset_arrow_sized(p, c, 1.0, col);
}

/// `reset_arrow` scaled by `k` (1.5 for the header buttons, like their other pictures).
fn reset_arrow_sized(p: &egui::Painter, c: Pos2, k: f32, col: Color32) {
    let rad = 5.0 * k;
    let pts: Vec<Pos2> = (0..=24)
        .map(|i| {
            let a = (-55.0 + i as f32 * 12.5_f32).to_radians();
            Pos2::new(c.x + rad * a.cos(), c.y + rad * a.sin())
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.4 * k.sqrt(), col)));
    let a = (-55.0_f32).to_radians();
    let start = Pos2::new(c.x + rad * a.cos(), c.y + rad * a.sin());
    let dir = Vec2::new(a.sin(), -a.cos()) * k;
    let perp = Vec2::new(-dir.y, dir.x);
    p.add(egui::Shape::convex_polygon(vec![start + dir * 3.0, start - dir * 1.2 + perp * 2.6, start - dir * 1.2 - perp * 2.6], col, Stroke::NONE));
}

impl App {
    /// The bell under the header: the times the storage plan keeps free (night, away from the PC,
    /// WoE). The plan itself shows in the overview, so it is not repeated here.
    fn plan_panel(&mut self, ui: &mut egui::Ui) {
        let mut cfg = self.notifier.state().cfg.clone();
        let mut changed = false;
        ui.add_space(6.0);
        egui::Frame::NONE.fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // The plan itself shows in the overview; here only the times it has to keep free.
            ui.label(RichText::new(tr!("Wann bist du nicht am PC?")).font(semi(15.0)).color(TEXT));
            ui.add(
                egui::Label::new(
                    RichText::new(
                        tr!("Hier trägst du ein, wann du nicht spielen kannst. In diesen Zeiten schickt dich Grindwatch nie zum Lager. Würde ein Inventar in so einer Zeit voll, sagt Grindwatch dir vorher Bescheid, damit du es noch ins Lager bringst, solange du am PC bist."),
                    )
                    .font(reg(12.0))
                    .color(MUTED),
                )
                .wrap(),
            );
            ui.add_space(4.0);
            {
                egui::Grid::new("plan_times").num_columns(2).spacing(Vec2::new(10.0, 6.0)).show(ui, |ui| {
                    // Night rest: bedtime and hours.
                    changed |= ui.checkbox(&mut cfg.sleep_on, RichText::new(tr!("Nachtruhe")).font(reg(13.0)).color(TEXT)).changed();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        changed |= Self::time_edit(ui, &mut cfg.sleep_start_min);
                        ui.label(RichText::new(tr!("für")).font(reg(12.5)).color(MUTED));
                        changed |= ui.add(egui::DragValue::new(&mut cfg.sleep_hours).range(1.0..=16.0).speed(0.1).fixed_decimals(1).suffix(" h")).changed();
                    });
                    ui.end_row();
                    // Away from the PC: from, to and the weekdays.
                    changed |= ui
                        .checkbox(&mut cfg.away_on, RichText::new(tr!("Nicht am PC")).font(reg(13.0)).color(TEXT))
                        .on_hover_text(tr!("Zum Beispiel die Arbeitszeit"))
                        .changed();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        changed |= Self::time_edit(ui, &mut cfg.away_start_min);
                        ui.label(RichText::new("–").font(reg(12.5)).color(MUTED));
                        changed |= Self::time_edit(ui, &mut cfg.away_end_min);
                    });
                    ui.end_row();
                    ui.label("");
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        for (i, d) in [tr!("Mo"), tr!("Di"), tr!("Mi"), tr!("Do"), tr!("Fr"), tr!("Sa"), tr!("So")].iter().enumerate() {
                            let on = cfg.away_days & (1 << i) != 0;
                            let (fg, bg) = if on && cfg.away_on { (BG, BASE) } else if on { (TEXT, LINE) } else { (MUTED, SURFACE) };
                            if Self::pill(ui, d, fg, bg).interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                cfg.away_days ^= 1 << i;
                                changed = true;
                            }
                        }
                    });
                    ui.end_row();
                    // War of Emperium, official times in local time.
                    let local = |m: u32| (chrono::Utc::now().date_naive().and_hms_opt(m / 60, m % 60, 0).map(|t| chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(t, chrono::Utc).with_timezone(&chrono::Local).format("%H:%M").to_string())).unwrap_or_default();
                    let (a, b) = if cfg.woe_sea { (14 * 60, 15 * 60) } else { (19 * 60, 20 * 60) };
                    changed |= ui
                        .checkbox(&mut cfg.woe_on, RichText::new("WoE").font(reg(13.0)).color(TEXT))
                        .on_hover_text(tr!("Während der WoE schickt dich Grindwatch nie zum Lager (offizielle Zeiten von Ragnarok Zero Global). Muss vorher noch etwas ins Lager, sagt Grindwatch dir das in der Stunde vor der WoE."))
                        .changed();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(RichText::new(trf!("Mi + So {}–{}", local(a), local(b))).font(reg(12.5)).color(MUTED));
                        changed |= ui.selectable_value(&mut cfg.woe_sea, false, RichText::new("EU").font(reg(12.0))).changed();
                        changed |= ui.selectable_value(&mut cfg.woe_sea, true, RichText::new("SEA").font(reg(12.0))).changed();
                    });
                    ui.end_row();
                });
                ui.add_space(4.0);
                changed |= ui.checkbox(&mut cfg.plan_show, RichText::new(tr!("In der Übersicht anzeigen")).font(reg(12.5)).color(MUTED)).changed();
                // The blinking taskbar button at a warning, also on the Telegram and WhatsApp pages.
                changed |= ui
                    .checkbox(&mut cfg.flash_taskbar, RichText::new(tr!("Symbol in der Taskleiste blinkt bei einer Warnung")).font(reg(12.5)).color(MUTED))
                    .on_hover_text(tr!("Das Grindwatch-Symbol in der Taskleiste blinkt bei einer Warnung, bis das Fenster geöffnet wird."))
                    .changed();
            }
        });
        if changed {
            {
                let mut s = self.notifier.state();
                s.cfg.plan_show = cfg.plan_show;
                s.cfg.sleep_on = cfg.sleep_on;
                s.cfg.sleep_start_min = cfg.sleep_start_min;
                s.cfg.sleep_hours = cfg.sleep_hours;
                s.cfg.away_on = cfg.away_on;
                s.cfg.away_start_min = cfg.away_start_min;
                s.cfg.away_end_min = cfg.away_end_min;
                s.cfg.away_days = cfg.away_days;
                s.cfg.woe_on = cfg.woe_on;
                s.cfg.woe_sea = cfg.woe_sea;
                s.cfg.flash_taskbar = cfg.flash_taskbar;
            }
            self.notifier.send(Cmd::Save);
        }
    }

    /// The Telegram button at the top (a paper plane): opens the Telegram settings. The dot:
    /// connected (green), or the last message failed (red).
    fn telegram_button(ui: &mut egui::Ui, active: bool, dot: Option<Color32>) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        if resp.hovered() || active {
            p.rect_filled(r, CornerRadius::same(7), if active { LINE } else { SURFACE });
        }
        let c = r.center() + Vec2::new(-0.5, 0.5);
        let col = if active || resp.hovered() { TEXT } else { Color32::from_rgb(120, 190, 240) };
        // Paper plane flying to the upper right: the wing, the fold and the tail.
        let (tip, left, tail, fold) = (c + Vec2::new(7.5, -6.5), c + Vec2::new(-7.5, -0.5), c + Vec2::new(1.0, 7.0), c + Vec2::new(-1.2, 2.2));
        p.add(egui::Shape::convex_polygon(vec![left, tip, fold], col, Stroke::NONE));
        p.add(egui::Shape::convex_polygon(vec![fold, tip, tail], col.gamma_multiply(0.75), Stroke::NONE));
        p.line_segment([fold, tip], Stroke::new(1.2, BG));
        if let Some(dot) = dot {
            p.circle_filled(r.right_top() + Vec2::new(-6.0, 7.0), 3.4, dot);
            p.circle_stroke(r.right_top() + Vec2::new(-6.0, 7.0), 3.4, Stroke::new(1.5, BG));
        }
        resp
    }

    /// The speech bubble with the handset, centred on `c`, `r` the bubble's radius.
    fn wa_glyph(p: &egui::Painter, c: Pos2, r: f32, col: Color32, bg: Color32) {
        let w = (r * 0.2).max(1.4);
        // The bubble and its tail at the lower left.
        p.circle_stroke(c, r, Stroke::new(w, col));
        let tail = c + Vec2::new(-r * 0.95, r * 0.95);
        p.add(egui::Shape::convex_polygon(vec![c + Vec2::new(-r * 0.78, r * 0.35), tail, c + Vec2::new(-r * 0.3, r * 0.82)], col, Stroke::NONE));
        p.circle_filled(c, r - w * 0.5, bg);
        // The handset: an arc bulging to the lower left, earpiece at the upper left, mouthpiece at
        // the lower right, both round.
        let pts: Vec<Pos2> = (0..=12)
            .map(|i| {
                let a = (70.0 + 130.0 * i as f32 / 12.0).to_radians();
                c + Vec2::new(r * 0.12, -r * 0.12) + Vec2::new(a.cos(), a.sin()) * r * 0.44
            })
            .collect();
        let hw = (r * 0.2).max(1.4);
        p.add(egui::Shape::line(pts.clone(), Stroke::new(hw, col)));
        for end in [pts[0], pts[pts.len() - 1]] {
            p.circle_filled(end, hw * 0.95, col);
        }
    }

    fn whatsapp_button(ui: &mut egui::Ui, active: bool, dot: Option<Color32>) -> egui::Response {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
        let p = ui.painter();
        let bg = if resp.hovered() || active { if active { LINE } else { SURFACE } } else { BG };
        if resp.hovered() || active {
            p.rect_filled(r, CornerRadius::same(7), bg);
        }
        let col = if active || resp.hovered() { TEXT } else { Color32::from_rgb(110, 214, 146) };
        Self::wa_glyph(p, r.center() + Vec2::new(0.5, -0.5), 8.0, col, bg);
        if let Some(dot) = dot {
            p.circle_filled(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, dot);
            p.circle_stroke(r.right_top() + Vec2::new(-5.0, 7.0), 3.4, Stroke::new(1.5, BG));
        }
        resp
    }

    /// The WhatsApp logo: the white bubble on a green rounded square, `size` points wide.
    fn wa_logo(ui: &mut egui::Ui, size: f32) {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, CornerRadius::same((size * 0.26) as u8), WA);
        Self::wa_glyph(p, r.center() + Vec2::new(0.5, -0.5), size * 0.3, Color32::WHITE, WA);
    }

    /// A card of the notifications page with a logo before its title.
    fn channel_card<R>(ui: &mut egui::Ui, logo: impl FnOnce(&mut egui::Ui), title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        egui::Frame::NONE
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, CARD_EDGE))
            .corner_radius(12)
            .inner_margin(egui::Margin { left: 16, right: 16, top: 14, bottom: 14 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    logo(ui);
                    ui.label(RichText::new(title).font(semi(14.5)).color(TEXT));
                });
                ui.add_space(10.0);
                add(ui)
            })
            .inner
    }

    /// A section of the Telegram page: a rounded card with its title, an optional line below it
    /// and the content.
    fn tg_card<R>(ui: &mut egui::Ui, title: &str, sub: Option<&str>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        egui::Frame::NONE
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, CARD_EDGE))
            .corner_radius(12)
            .inner_margin(egui::Margin { left: 16, right: 16, top: 14, bottom: 14 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(title).font(semi(14.5)).color(TEXT));
                if let Some(sub) = sub {
                    ui.add_space(1.0);
                    ui.add(egui::Label::new(RichText::new(sub).font(reg(11.5)).color(MUTED)).wrap());
                }
                ui.add_space(10.0);
                add(ui)
            })
            .inner
    }

    /// A thin line between the rows of a card, over its whole width.
    fn tg_rule(ui: &mut egui::Ui) {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, CARD_EDGE));
    }

    /// An on/off switch in the page's blue; true when it was flipped.
    fn tg_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
        let (r, mut resp) = ui.allocate_exact_size(Vec2::new(34.0, 20.0), Sense::click());
        if resp.clicked() {
            *on = !*on;
            resp.mark_changed();
        }
        if ui.is_rect_visible(r) {
            let t = ui.ctx().animate_bool_responsive(resp.id, *on);
            let p = ui.painter();
            let track = if *on { TG } else { LINE };
            p.rect_filled(r, CornerRadius::same(10), if resp.hovered() { track.gamma_multiply(1.15) } else { track });
            let x = egui::lerp((r.left() + 10.0)..=(r.right() - 10.0), t);
            p.circle_filled(Pos2::new(x, r.center().y), 7.0, if *on { Color32::WHITE } else { MUTED });
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    }

    /// One setting of the page: the label (its explanation on hover), on the right an optional
    /// share in % and the switch. True when something changed.
    fn tg_setting(ui: &mut egui::Ui, label: &str, tip: &str, on: &mut bool, pct: Option<&mut u8>) -> bool {
        let mut changed = false;
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
            let text = ui.add(egui::Label::new(RichText::new(label).font(reg(13.5)).color(if *on { TEXT } else { MUTED })).sense(Sense::click()));
            if !tip.is_empty() {
                text.clone().on_hover_text(tip);
            }
            // A click on the label flips the switch too.
            if text.clicked() {
                *on = !*on;
                changed = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let s = Self::tg_switch(ui, on);
                changed |= s.changed();
                if !tip.is_empty() {
                    s.on_hover_text(tip);
                }
                if let Some(pct) = pct {
                    ui.add_space(6.0);
                    changed |= ui.add_enabled(*on, egui::DragValue::new(pct).range(5..=95).suffix(" %")).changed();
                }
            });
        });
        changed
    }

    /// The items that send a message when a char picks one up, chosen from the items found so
    /// far (`found`: name and pieces): the chosen ones as small buttons that take them out again
    /// (also those no longer in the found list), and below a list to tick them on and off, with a
    /// search field.
    fn tg_items_setting(ui: &mut egui::Ui, found: &[(String, u64)], cfg: &mut TelegramConfig) -> bool {
        let mut changed = false;
        let on = !cfg.items_msg.is_empty();
        let tip = tr!("Eine Nachricht, sobald ein Char beim Farmen eines der gewählten Items aufhebt, höchstens eine pro Char und Item in 10 Minuten. Zur Wahl stehen jedes Item und jede Karte des Spiels; ohne Suche die Items, die deine Chars schon gefunden haben. Eine Karte hier kommt auch, wenn „Karte gefunden“ aus ist.");
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(tr!("Bestimmte Items gefunden")).font(reg(13.5)).color(if on { TEXT } else { MUTED }))).on_hover_text(tip);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let n = cfg.items_msg.len();
                let word = if n == 0 { tr!("keine gewählt").to_string() } else { trf!("{} gewählt", n) };
                ui.label(RichText::new(word).font(reg(12.0)).color(if on { GOOD } else { MUTED })).on_hover_text(tip);
            });
        });
        if on {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for item in cfg.items_msg.clone() {
                    let chip = egui::Button::new(RichText::new(format!("{}  ×", item)).font(reg(12.0)).color(TEXT)).fill(TG.gamma_multiply(0.14)).stroke(Stroke::NONE).corner_radius(11);
                    if ui.add(chip).on_hover_text(tr!("Klicken: keine Nachricht mehr für dieses Item")).clicked() {
                        cfg.toggle_item_msg(&item);
                        changed = true;
                    }
                }
            });
            ui.add_space(6.0);
        }
        egui::CollapsingHeader::new(RichText::new(tr!("Items auswählen")).font(semi(12.5)).color(TEXT)).id_salt("items_msg_pick").default_open(false).show(ui, |ui| {
            // The search and "only cards" stay while the page is open (kept by egui, not saved).
            let id = egui::Id::new("items_msg_filter");
            let (mut filter, mut cards): (String, bool) = ui.data(|d| d.get_temp(id)).unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 6.0);
                ui.add(
                    egui::TextEdit::singleline(&mut filter)
                        .id(egui::Id::new("items_msg_search"))
                        .desired_width(ui.available_width().min(260.0))
                        .margin(egui::Margin::symmetric(8, 6))
                        .hint_text(RichText::new(tr!("Item oder Monster suchen, z. B. Erzsebet")).color(MUTED))
                        .font(reg(12.5)),
                );
                ui.checkbox(&mut cards, RichText::new(tr!("nur Karten")).font(reg(12.5)).color(TEXT));
            });
            ui.data_mut(|d| d.insert_temp(id, (filter.clone(), cards)));
            let f = filter.trim().to_lowercase();
            let pieces: HashMap<String, u64> = found.iter().map(|(n, k)| (n.to_lowercase(), *k)).collect();
            // Without a search: the items found so far. With one, or with "only cards": every item
            // of the game (and found ones the game's list lacks), a card also by its monster.
            let mut rows: Vec<&str> = if f.is_empty() && !cards {
                found.iter().map(|(n, _)| n.as_str()).collect()
            } else {
                let game = grindwatch::loot::game_item_names();
                // The game's list is sorted by its lower-case names.
                let extra = found.iter().map(|(n, _)| n.as_str()).filter(|n| {
                    let k = n.to_lowercase();
                    game.binary_search_by(|g| g.to_lowercase().cmp(&k)).is_err()
                });
                game.iter()
                    .copied()
                    .chain(extra)
                    .filter(|n| !cards || n.ends_with(" Card"))
                    .filter(|n| f.is_empty() || n.to_lowercase().contains(&f) || grindwatch::lootmap::droppers(n).iter().any(|(m, _)| m.to_lowercase().contains(&f)))
                    .collect()
            };
            rows.sort_by_cached_key(|n| n.to_lowercase());
            ui.add_space(4.0);
            if rows.is_empty() {
                let none = if f.is_empty() && !cards { tr!("Noch keine Items gefunden. Die Suche findet jedes Item und jede Karte des Spiels.") } else { tr!("Kein Item des Spiels passt.") };
                ui.add(egui::Label::new(RichText::new(none).font(reg(12.0)).color(MUTED)).wrap());
                return;
            }
            if f.is_empty() && !cards {
                ui.add(egui::Label::new(RichText::new(tr!("Hier stehen die Items, die deine Chars schon gefunden haben. Die Suche zeigt jedes Item und jede Karte des Spiels, auch nach dem Monster: „Erzsebet“ findet Erzsebet Card, Cute Broom und Rabbit Pattern Shirt.")).font(reg(11.5)).color(MUTED)).wrap());
                ui.add_space(4.0);
            }
            let row_h = 24.0;
            egui::ScrollArea::vertical().id_salt("items_msg_list").max_height(280.0).auto_shrink([false, true]).show_rows(ui, row_h, rows.len(), |ui, range| {
                for item in &rows[range] {
                    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), row_h), Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let mut tick = cfg.wants_item(item);
                        if ui.checkbox(&mut tick, RichText::new(*item).font(reg(12.5)).color(TEXT)).changed() {
                            cfg.toggle_item_msg(item);
                            changed = true;
                        }
                        // Who drops it: one or two monsters by name, more as a count; with a
                        // monster searched for, that one first.
                        let by = grindwatch::lootmap::droppers(item);
                        let mut more = Vec::new();
                        let named: Vec<&(&str, u32)> = if by.len() <= 2 {
                            by.iter().collect()
                        } else {
                            by.iter().filter(|(m, _)| !f.is_empty() && m.to_lowercase().contains(&f)).take(2).collect()
                        };
                        for (m, lv) in &named {
                            more.push(format!("{} Lv {}", m, lv));
                        }
                        if by.len() > named.len() {
                            more.push(if named.is_empty() { trf!("von {} Monstern", by.len()) } else { trf!("und {} weiteren", by.len() - named.len()) });
                        }
                        if let Some(n) = pieces.get(&item.to_lowercase()) {
                            more.push(trf!("{}× gefunden", fmt_int(*n)));
                        }
                        if !more.is_empty() {
                            ui.add(egui::Label::new(RichText::new(more.join(" · ")).font(reg(11.5)).color(MUTED)).truncate());
                        }
                    });
                }
            });
        });
        changed
    }

    /// A small rounded word with a dot in front, in the colour of what it says.
    fn tg_chip(ui: &mut egui::Ui, word: &str, color: Color32) -> egui::Response {
        let galley = ui.painter().layout_no_wrap(word.to_string(), semi(11.5), color);
        let (r, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 26.0, 22.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, CornerRadius::same(11), color.gamma_multiply(0.14));
        p.circle_filled(Pos2::new(r.left() + 11.0, r.center().y), 3.5, color);
        p.galley(Pos2::new(r.left() + 18.0, r.center().y - galley.size().y / 2.0), galley, color);
        resp
    }

    /// The buttons of the page: the main one filled blue, the others quiet.
    fn tg_button(ui: &mut egui::Ui, text: &str, primary: bool, enabled: bool) -> egui::Response {
        let (fill, fg, stroke) = if primary { (TG_FILL, Color32::WHITE, Stroke::NONE) } else { (Color32::TRANSPARENT, TEXT, Stroke::new(1.0, LINE)) };
        let b = egui::Button::new(RichText::new(text).font(if primary { semi(13.0) } else { reg(13.0) }).color(fg))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(8)
            .min_size(Vec2::new(0.0, 30.0));
        ui.add_enabled(enabled, b)
    }

    /// The paper plane on a blue tile, at the head of the page.
    fn tg_logo(ui: &mut egui::Ui) {
        Self::tg_logo_sized(ui, 34.0);
    }

    fn tg_logo_sized(ui: &mut egui::Ui, size: f32) {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, CornerRadius::same((size * 0.26) as u8), TG);
        let k = size / 34.0;
        let c = r.center() + Vec2::new(-0.5, 0.5) * k;
        let (tip, left, tail, fold) = (c + Vec2::new(8.5, -7.5) * k, c + Vec2::new(-8.5, -0.5) * k, c + Vec2::new(1.2, 8.0) * k, c + Vec2::new(-1.4, 2.6) * k);
        p.add(egui::Shape::convex_polygon(vec![left, tip, fold], Color32::WHITE, Stroke::NONE));
        p.add(egui::Shape::convex_polygon(vec![fold, tip, tail], Color32::from_rgb(214, 234, 250), Stroke::NONE));
        p.line_segment([fold, tip], Stroke::new(1.2, TG));
    }

    /// One step of the guide: a number, then text with the commands and names to type in gold
    /// (written between asterisks in `text`, so that a translation can move them).
    fn guide_step(ui: &mut egui::Ui, n: usize, text: &str) {
        let parts: Vec<(&str, bool)> = text.split('*').enumerate().map(|(k, s)| (s, k % 2 == 1)).collect();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (r, _) = ui.allocate_exact_size(Vec2::new(22.0, 20.0), Sense::hover());
            let c = Pos2::new(r.center().x, r.top() + 10.0);
            ui.painter().circle_filled(c, 10.0, TG.gamma_multiply(0.18));
            ui.painter().text(c, egui::Align2::CENTER_CENTER, n.to_string(), semi(11.5), TG);
            let mut job = egui::text::LayoutJob::default();
            for (text, strong) in &parts {
                let fmt = egui::TextFormat { font_id: if *strong { semi(12.5) } else { reg(12.5) }, color: if *strong { BASE } else { TEXT }, line_height: Some(18.0), ..Default::default() };
                job.append(text, 0.0, fmt);
            }
            ui.add(egui::Label::new(job).wrap());
        });
        ui.add_space(6.0);
    }

    /// Where the token is kept, as the player would look for it.
    fn config_place() -> String {
        #[cfg(windows)]
        if std::env::var_os("GRINDWATCH_HOME").is_none() {
            return "%APPDATA%\\Grindwatch\\config.json".into();
        }
        grindwatch::config::config_path().display().to_string()
    }

    fn notify_guide(ui: &mut egui::Ui) {
        Self::guide_step(ui, 1, tr!("In Telegram nach *@BotFather* suchen (das offizielle Konto mit blauem Haken) und den Chat öffnen."));
        Self::guide_step(ui, 2, tr!("*/newbot* schicken und einen Namen für den Bot wählen, z. B. *RO Tracker*."));
        Self::guide_step(ui, 3, tr!("Einen Benutzernamen wählen: 5 bis 32 Zeichen, nur Buchstaben, Zahlen und _, am Ende *bot*, z. B. *mein_ro_bot*. Er lässt sich später nicht mehr ändern."));
        Self::guide_step(ui, 4, tr!("BotFather antwortet mit dem Token, er sieht so aus: *123456789:ABC…xyz*. Kopieren und unten bei Bot-Token einfügen."));
        Self::guide_step(ui, 5, tr!("Den Chat mit deinem Bot öffnen (Link *t.me/…* in der Antwort von BotFather), auf *Starten* tippen oder irgendeine Nachricht schicken, z. B. */start*."));
        Self::guide_step(ui, 6, tr!("Hier auf *Verbinden* klicken, spätestens 24 Stunden nach deiner Nachricht. Der Tracker prüft den Token und merkt sich den Chat, aus dem die letzte Nachricht an den Bot kam."));
        Self::guide_step(ui, 7, tr!("*Testnachricht senden*: Kommt sie in Telegram an, ist alles fertig."));
        ui.add_space(4.0);
        Self::notice(
            ui,
            tr!("Der Token ist wie ein Passwort"),
            &trf!(
                "Wer ihn hat, kann über deinen Bot Nachrichten schicken. Er bleibt nur auf diesem PC in {} und geht nur an api.telegram.org. Gerät er doch in fremde Hände: bei BotFather mit /token einen neuen erzeugen und hier neu verbinden.",
                Self::config_place()
            ),
            WARN,
        );
    }

    fn wa_guide(ui: &mut egui::Ui) {
        use grindwatch::whatsapp::{ACTIVATE_TEXT, BOT_NUMBER};
        Self::guide_step(ui, 1, &trf!("Die Nummer *{}* im Handy als Kontakt speichern, Name egal, z. B. *CallMeBot*.", BOT_NUMBER));
        Self::guide_step(ui, 2, &trf!("In WhatsApp diesem Kontakt genau das schicken: *{}*", ACTIVATE_TEXT));
        Self::guide_step(ui, 3, tr!("Nach ein paar Sekunden kommt die Antwort mit deinem Key: *Your APIKEY is 123456*. Kommt nach 2 Minuten nichts, erst nach 24 Stunden noch mal versuchen."));
        Self::guide_step(ui, 4, &trf!("Unten deine eigene Handynummer mit Ländervorwahl eintragen, z. B. *{}*, und den Key einfügen.", tr!("+49 151 12345678")));
        Self::guide_step(ui, 5, tr!("Auf *Verbinden* klicken: Der Tracker schickt eine Testnachricht. Kommt sie in WhatsApp an, ist alles fertig."));
        ui.add_space(4.0);
        Self::notice(
            ui,
            tr!("CallMeBot ist ein fremder Dienst"),
            &trf!(
                "Die Nachrichten gehen über api.callmebot.com an deine eigene Nummer, kostenlos für den privaten Gebrauch. Nur Text, das Bild der Übersicht kommt per WhatsApp nicht mit. Nummer und Key bleiben nur auf diesem PC in {}.",
                Self::config_place()
            ),
            WARN,
        );
    }

    /// The page of one channel: its guide and connection, then what to send for whom and what was
    /// sent, which both channels share.
    fn notify_view(&mut self, ui: &mut egui::Ui, views: &[CharView], channel: Channel) {
        ui.add_space(6.0);
        if ui.add(egui::Button::new(RichText::new(tr!("‹  Zurück")).font(reg(13.0)).color(MUTED)).frame(false)).clicked() {
            self.notify = None;
        }
        let (cfg, status, wa_status) = {
            let s = self.notifier.state();
            (s.cfg.clone(), s.status.clone(), s.wa_status.clone())
        };
        let telegram = channel == Channel::Telegram;
        let connected = if telegram { cfg.connected() } else { cfg.wa_connected() };

        // The head: the channel's logo and name, and whether it is connected.
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if telegram {
                Self::tg_logo(ui);
            } else {
                Self::wa_logo(ui, 34.0);
            }
            ui.label(RichText::new(if telegram { "Telegram" } else { "WhatsApp" }).font(semi(18.0)).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if connected {
                    Self::tg_chip(ui, tr!("Verbunden"), GOOD);
                } else {
                    Self::tg_chip(ui, tr!("Nicht verbunden"), MUTED);
                }
            });
        });
        ui.add_space(6.0);
        let intro = if telegram {
            tr!("Über deinen eigenen Telegram-Bot schickt der Tracker dir eine Nachricht aufs Handy, wenn bei einem Char etwas passiert. WhatsApp geht daneben auch, über die grüne Sprechblase oben.")
        } else {
            tr!("Per WhatsApp schickt der Tracker dir eine Nachricht aufs Handy, wenn bei einem Char etwas passiert. Nur Text, das Bild der Übersicht kommt nur per Telegram. Telegram geht daneben auch, über den Papierflieger oben.")
        };
        ui.add(egui::Label::new(RichText::new(intro).font(reg(12.0)).color(MUTED)).wrap());
        ui.add_space(12.0);

        if telegram {
            self.telegram_card(ui, &cfg, &status);
        } else {
            self.whatsapp_card(ui, &cfg, &wa_status);
        }
        ui.add_space(12.0);
        self.notify_settings(ui, views, cfg);
    }

    /// Telegram: the guide while the bot is not connected, then token, state and the three actions.
    fn telegram_card(&mut self, ui: &mut egui::Ui, cfg: &TelegramConfig, status: &Status) {
        // The field follows the saved token (cleaned up after "Verbinden", empty after "Trennen").
        if cfg.token != self.tg_token_seen {
            self.tg_token = cfg.token.clone();
            self.tg_token_seen = cfg.token.clone();
        }
        let connected = cfg.connected();
        let busy = matches!(status, Status::Busy(_));
        if !connected {
            Self::tg_card(ui, tr!("So richtest du Telegram ein"), None, Self::notify_guide);
            ui.add_space(12.0);
        }

        // The connection: token, state and the three actions.
        Self::channel_card(ui, |ui| Self::tg_logo_sized(ui, 22.0), "Telegram", |ui| {
            let (line, color) = if connected {
                let bot = if cfg.bot_username.is_empty() { trf!("„{}“", cfg.bot_name) } else { trf!("„{}“ (@{})", cfg.bot_name, cfg.bot_username) };
                let to = if cfg.chat_name.is_empty() { String::new() } else { trf!(", Nachrichten gehen an {}", cfg.chat_name) };
                (trf!("Verbunden mit {}{}", bot, to), GOOD)
            } else {
                (tr!("Nicht verbunden").to_string(), MUTED)
            };
            egui::Frame::NONE.fill(color.gamma_multiply(0.10)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 18.0), Sense::hover());
                    ui.painter().circle_filled(Pos2::new(r.center().x, r.center().y + 0.5), 4.5, color);
                    ui.add(egui::Label::new(RichText::new(line).font(reg(13.0)).color(if connected { TEXT } else { MUTED })).wrap());
                });
            });
            ui.add_space(12.0);
            ui.label(RichText::new(tr!("Bot-Token")).font(semi(12.5)).color(MUTED));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let w = (ui.available_width() - 92.0).max(120.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.tg_token)
                        .id(egui::Id::new("tg_token"))
                        .password(!self.tg_show)
                        .desired_width(w)
                        .margin(egui::Margin::symmetric(8, 6))
                        .hint_text(RichText::new("123456789:AAH…").color(MUTED))
                        .font(reg(13.0)),
                );
                let label = if self.tg_show { tr!("Verbergen") } else { tr!("Zeigen") };
                if Self::tg_button(ui, label, false, true).clicked() {
                    self.tg_show = !self.tg_show;
                }
            });
            let note = match &status {
                Status::Idle => None,
                Status::Busy(t) => Some((t.as_str(), MUTED)),
                Status::Done(t) => Some((t.as_str(), GOOD)),
                Status::Failed(t) => Some((t.as_str(), BAD)),
            };
            if let Some((t, c)) = note {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(t).font(reg(12.5)).color(c)).wrap());
            }
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                let has_token = !self.tg_token.trim().is_empty();
                if Self::tg_button(ui, tr!("Verbinden"), !connected, has_token && !busy).clicked() {
                    self.notifier.act(Cmd::Connect(self.tg_token.clone()), tr!("verbinde…"));
                }
                if Self::tg_button(ui, tr!("Testnachricht senden"), connected, connected && !busy).clicked() {
                    self.notifier.act(Cmd::Test, tr!("sende…"));
                }
                let saved = !cfg.token.is_empty() || cfg.chat_id.is_some();
                if Self::tg_button(ui, tr!("Trennen"), false, saved && !busy).on_hover_text(tr!("Entfernt Token und Chat von diesem PC. Die Einstellungen unten bleiben.")).clicked() {
                    self.notifier.act(Cmd::Disconnect, tr!("trenne…"));
                }
            });
            if connected {
                ui.add_space(10.0);
                Self::tg_rule(ui);
                let mut on = cfg.status_cmd;
                let tip = tr!("Schick dem Bot „Status“ oder /status, dann kommt ein Bild der kompakten Übersicht aller Chars mit allen Werten zurück, so wie das Fenster des Trackers sie unter „Alle Chars“ zeigt. Das geht auch, wenn das Fenster des Trackers minimiert ist. Nur Nachrichten aus deinem Chat mit dem Bot zählen.");
                if Self::tg_setting(ui, tr!("Auf „Status“ mit der Übersicht antworten"), tip, &mut on, None) {
                    self.notifier.state().cfg.status_cmd = on;
                    self.notifier.send(Cmd::Save);
                }
                ui.add(egui::Label::new(RichText::new(tip).font(reg(12.0)).color(MUTED)).wrap());
            }
            if connected {
                ui.add_space(10.0);
                Self::tg_rule(ui);
                ui.add_space(4.0);
                egui::CollapsingHeader::new(RichText::new(tr!("Anleitung")).font(semi(13.0)).color(TEXT)).id_salt("tg_guide").default_open(false).show(ui, |ui| {
                    ui.add_space(4.0);
                    Self::notify_guide(ui);
                });
            }
        });
    }

    /// WhatsApp through CallMeBot: the guide while it is not connected, then number, key, state
    /// and the three actions.
    fn whatsapp_card(&mut self, ui: &mut egui::Ui, cfg: &TelegramConfig, wa_status: &Status) {
        // The fields follow the saved pair (cleaned up after "Verbinden", empty after "Trennen").
        if (cfg.wa_phone.clone(), cfg.wa_key.clone()) != self.wa_seen {
            self.wa_seen = (cfg.wa_phone.clone(), cfg.wa_key.clone());
            self.wa_phone = cfg.wa_phone.clone();
            self.wa_key = cfg.wa_key.clone();
        }
        let wa_connected = cfg.wa_connected();
        let wa_busy = matches!(wa_status, Status::Busy(_));
        if !wa_connected {
            Self::tg_card(ui, tr!("So richtest du WhatsApp ein"), None, Self::wa_guide);
            ui.add_space(12.0);
        }

        Self::channel_card(ui, |ui| Self::wa_logo(ui, 22.0), "WhatsApp", |ui| {
            let (line, color) = if wa_connected { (trf!("Verbunden, Nachrichten gehen an {}", cfg.wa_phone), GOOD) } else { (tr!("Nicht verbunden").to_string(), MUTED) };
            egui::Frame::NONE.fill(color.gamma_multiply(0.10)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 18.0), Sense::hover());
                    ui.painter().circle_filled(Pos2::new(r.center().x, r.center().y + 0.5), 4.5, color);
                    ui.add(egui::Label::new(RichText::new(line).font(reg(13.0)).color(if wa_connected { TEXT } else { MUTED })).wrap());
                });
            });
            ui.add_space(12.0);
            ui.label(RichText::new(tr!("Deine Handynummer")).font(semi(12.5)).color(MUTED));
            ui.add_space(2.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.wa_phone)
                    .id(egui::Id::new("wa_phone"))
                    .desired_width(ui.available_width().min(260.0))
                    .margin(egui::Margin::symmetric(8, 6))
                    .hint_text(RichText::new(tr!("+49 151 12345678")).color(MUTED))
                    .font(reg(13.0)),
            );
            ui.add_space(8.0);
            ui.label(RichText::new(tr!("CallMeBot-Key")).font(semi(12.5)).color(MUTED));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add(
                    egui::TextEdit::singleline(&mut self.wa_key)
                        .id(egui::Id::new("wa_key"))
                        .password(!self.wa_show)
                        .desired_width(160.0)
                        .margin(egui::Margin::symmetric(8, 6))
                        .hint_text(RichText::new("123456").color(MUTED))
                        .font(reg(13.0)),
                );
                let label = if self.wa_show { tr!("Verbergen") } else { tr!("Zeigen") };
                if Self::tg_button(ui, label, false, true).clicked() {
                    self.wa_show = !self.wa_show;
                }
            });
            let note = match &wa_status {
                Status::Idle => None,
                Status::Busy(t) => Some((t.as_str(), MUTED)),
                Status::Done(t) => Some((t.as_str(), GOOD)),
                Status::Failed(t) => Some((t.as_str(), BAD)),
            };
            if let Some((t, c)) = note {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(t).font(reg(12.5)).color(c)).wrap());
            }
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                let filled = !self.wa_phone.trim().is_empty() && !self.wa_key.trim().is_empty();
                let changed = (self.wa_phone.trim(), self.wa_key.trim()) != (cfg.wa_phone.as_str(), cfg.wa_key.as_str());
                if Self::tg_button(ui, tr!("Verbinden"), !wa_connected || changed, filled && !wa_busy && (!wa_connected || changed)).clicked() {
                    self.notifier.act(Cmd::WaConnect { phone: self.wa_phone.clone(), key: self.wa_key.clone() }, tr!("verbinde und schicke eine Testnachricht…"));
                }
                if Self::tg_button(ui, tr!("Testnachricht senden"), wa_connected && !changed, wa_connected && !wa_busy).clicked() {
                    self.notifier.act(Cmd::WaTest, tr!("sende…"));
                }
                if Self::tg_button(ui, tr!("Trennen"), false, wa_connected && !wa_busy).on_hover_text(tr!("Entfernt Nummer und Key von diesem PC. Die Einstellungen unten bleiben.")).clicked() {
                    self.notifier.act(Cmd::WaDisconnect, tr!("trenne…"));
                }
            });
            if wa_connected {
                ui.add_space(10.0);
                Self::tg_rule(ui);
                ui.add_space(4.0);
                egui::CollapsingHeader::new(RichText::new(tr!("Anleitung")).font(semi(13.0)).color(TEXT)).id_salt("wa_guide").default_open(false).show(ui, |ui| {
                    ui.add_space(4.0);
                    Self::wa_guide(ui);
                });
            }
        });
    }

    /// What to send, for whom, and what was sent: the same for Telegram and WhatsApp, so both
    /// pages show it.
    fn notify_settings(&mut self, ui: &mut egui::Ui, views: &[CharView], mut cfg: TelegramConfig) {
        let any = cfg.connected() || cfg.wa_connected();
        let sub = if any { tr!("Gilt für Telegram und WhatsApp gleich.") } else { tr!("Gilt für Telegram und WhatsApp gleich, sobald eins von beiden verbunden ist.") };
        let mut changed = false;
        // Every item found so far (all chars and maps), to choose the ones that send a message.
        let found: Vec<(String, u64)> = self.shared.lock().unwrap().items.iter().map(|i| (i.name.clone(), i.found)).collect();
        Self::tg_card(ui, tr!("Nachricht bei"), Some(sub), |ui| {
            // The weight warnings: two steps, each message with the time until the inventory is full.
            let weight_tip = tr!("Einmal, wenn ein Char diesen Anteil erreicht, mit der Zeit, bis das Inventar bei 68 % für den Autohunt voll ist. Im Pots-Modus zählt das Gewicht ohne die Pots des Autopots; solange sie nicht gezählt sind, kommt keine.");
            changed |= Self::tg_setting(ui, tr!("Gewicht erreicht"), weight_tip, &mut cfg.weight_55, Some(&mut cfg.weight_low_pct));
            Self::tg_rule(ui);
            changed |= Self::tg_setting(ui, tr!("Gewicht erreicht"), weight_tip, &mut cfg.weight_66, Some(&mut cfg.weight_high_pct));
            Self::tg_rule(ui);
            changed |= Self::tg_setting(
                ui,
                "Storage Plan",
                tr!("Wenn das nächste Entleeren der Inventare ansteht und kurz vor seinem Ende noch einmal, mit den Chars, die dran sind. Einmal am Tag nach dem Aufstehen kommt der Plan für die nächsten 24 Stunden mit einem Bild der Übersicht. Die Zeiten, in denen nichts geplant wird, stellst du an der Glocke oben ein."),
                &mut cfg.plan_msg,
                None,
            );
            for (value, label, tip) in [
                (
                    &mut cfg.dead_or_stopped,
                    tr!("Tod oder Autohunt gestoppt"),
                    tr!("Tod: Wechsel von der Farm-Map in eine Stadt, Map-Wechsel mit Autohunt aus danach, oder HP 0 (auch wenn er gleich an Ort und Stelle wiederbelebt wird), mit der Ursache. Autohunt gestoppt: über eine Minute aus, ohne dass du ihn selbst im Spielfenster ausgeklickt hast. Verbindung getrennt (die Box steht im Bild), Client hängt (Windows meldet 20 Sekunden keine Rückmeldung), aus dem Spiel geworfen (der Client steht beim Login oder in der Char-Auswahl, ohne dass du selbst umgeloggt hast), Client geschlossen. Das alles nur bei laufendem Autohunt; im Leech darf das Bild stillstehen. Läuft der Char danach wieder, kommt eine Nachricht, dass alles wieder grün ist."),
                ),
                (&mut cfg.no_progress, tr!("Keine EXP und kein Zeny mehr"), tr!("Nach mindestens 15 Minuten Farmen 5 Minuten nichts mehr: Disconnect, Tod oder hängender Autohunt. Kommen EXP und Beute bei einem Char nur selten (Kampflog nicht lesbar, nur ab und zu Beute), wartet die Meldung das Sechsfache seiner üblichen Pause. Auf der Höchststufe (dort gibt es keine EXP) zählen Beute und Bewegung: die Meldung kommt erst, wenn er 5 Minuten nichts aufhebt und still steht.")),
                (&mut cfg.card, tr!("Karte gefunden"), tr!("Sobald die Kampfmeldung eine Karte zeigt.")),
                (
                    &mut cfg.pots_msg,
                    tr!("Pots, Converter oder Pfeile gehen aus"),
                    tr!("Wenn die SP- oder Heal-Pots eines Chars im Pots-Modus, seine Converter oder seine Pfeile auf der Skillleiste nur noch etwa eine Stunde reichen, und wenn sie alle sind. Auch für Chars, die unten sonst ausgeschaltet sind."),
                ),
                (
                    &mut cfg.mvp_msg,
                    tr!("MVP-Ansagen"),
                    tr!("Wenn das Spiel ein MVP ansagt (erschienen oder besiegt) und wenn der Boss-Alarm des Spiels sagt, wann es erscheint, für alle Chars. Die Timer stehen auf der MVP-Seite (das MVP-Zeichen oben); dort lässt sich der MVP-Timer auch ganz ausschalten."),
                ),
                (
                    &mut cfg.mvp_remind,
                    tr!("MVP-Erinnerung"),
                    tr!("Fünf Minuten bevor ein MVP erscheint, so weit der MVP-Timer die Zeit kennt: laut Boss-Alarm des Spiels oder gelernt aus den Ansagen."),
                ),
                (
                    &mut cfg.miniboss_msg,
                    tr!("Miniboss gesichtet"),
                    tr!("Sobald ein Miniboss wie Sieglouse oder Jeniffer einen deiner Chars angreift oder der Char ihn, für alle Chars: welcher Miniboss, bei welchem Char, auf welcher Map. Höchstens eine Nachricht alle 10 Minuten je Char und Miniboss. Den Signalton dazu gibt es auf der MVP-Seite (das MVP-Zeichen oben). Dafür müssen im Spiel die Kampfmeldungen über Schaden an sein."),
                ),
                (
                    &mut cfg.miniboss_card_msg,
                    tr!("Miniboss-Karte gefunden"),
                    tr!("Sobald einer deiner Chars die Karte eines Minibosses findet (Sieglouse Card, Orc General Card, Jeniffer Card und die anderen), auch wenn „Karte gefunden“ aus ist. Den Schalter gibt es auch auf der MVP-Seite (das MVP-Zeichen oben)."),
                ),
                (
                    &mut cfg.inv_msg,
                    tr!("Inventar zu"),
                    tr!("Wenn das Inventar eines farmenden Chars 10 Minuten zu ist: dann kann das Gewicht nicht gelesen werden. Im Pots-Modus oder mit Convertern auch, wenn es nicht im Tab mit den Tränken steht: dann werden sie nicht gezählt."),
                ),
            ] {
                Self::tg_rule(ui);
                changed |= Self::tg_setting(ui, label, tip, value, None);
            }
            Self::tg_rule(ui);
            changed |= Self::tg_items_setting(ui, &found, &mut cfg);
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(tr!("Hält ein Problem an, kommt nach 10 und 30 Minuten und dann stündlich eine Erinnerung. An einen Tod nicht mehr, sobald der Char wiederbelebt ist.")).font(reg(11.5)).color(MUTED)).wrap());
        });
        ui.add_space(12.0);

        // The blinking taskbar button at a warning, on or off.
        Self::tg_card(ui, tr!("Taskleiste"), None, |ui| {
            let mut flash = cfg.flash_taskbar;
            if ui
                .checkbox(&mut flash, RichText::new(tr!("Symbol blinkt bei einer Warnung")).font(reg(13.0)).color(TEXT))
                .on_hover_text(tr!("Das Grindwatch-Symbol in der Taskleiste blinkt bei einer Warnung, bis das Fenster geöffnet wird."))
                .changed()
            {
                self.notifier.state().cfg.flash_taskbar = flash;
                self.notifier.send(Cmd::Save);
            }
        });
        ui.add_space(12.0);

        // For whom.
        let online: Vec<&str> = views.iter().filter(|v| !v.name.starts_with("Name wird")).map(|v| v.name.as_str()).collect();
        // Only confirmed names: the tracker keeps nothing under any other.
        let (chars, removed) = {
            let s = self.shared.lock().unwrap();
            (s.names.names.clone(), s.names.removed.clone())
        };
        if self.name_remove_ask.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(15)) {
            self.name_remove_ask = None;
        }
        Self::tg_card(ui, tr!("Charaktere"), Some(tr!("Nachrichten für diesen Char:")), |ui| {
            if chars.is_empty() {
                ui.add(egui::Label::new(RichText::new(tr!("Noch keine Chars bekannt. Sobald der Tracker einen Char erkennt, steht er hier.")).font(reg(12.5)).color(MUTED)).wrap());
            }
            for (k, name) in chars.iter().enumerate() {
                if k > 0 {
                    Self::tg_rule(ui);
                }
                let mut on = !cfg.is_muted(name);
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add(egui::Label::new(RichText::new(name).font(reg(13.5)).color(if on { TEXT } else { MUTED })).truncate());
                    if online.iter().any(|o| o == name) {
                        Self::tag(ui, tr!("im Spiel"), reg(11.0), GOOD, GOOD.gamma_multiply(0.14), None);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        if Self::tg_switch(ui, &mut on).changed() {
                            cfg.set_muted(name, !on);
                            changed = true;
                        }
                        if ui
                            .add(egui::Button::new(RichText::new(tr!("Entfernen")).font(reg(11.5)).color(MUTED)).frame(false))
                            .on_hover_text(tr!("Für einen falsch erkannten Namen: er verschwindet aus allen Listen, und der Tracker nimmt ihn nicht wieder an."))
                            .clicked()
                        {
                            self.name_remove_ask = Some((name.clone(), Instant::now()));
                        }
                    });
                });
            }
            if let Some((name, _)) = self.name_remove_ask.clone() {
                ui.add_space(8.0);
                egui::Frame::NONE.fill(WARN.gamma_multiply(0.09)).stroke(Stroke::new(1.0, WARN.gamma_multiply(0.28))).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(trf!(
                                "„{}“ entfernen? Der Name verschwindet aus allen Listen, und der Tracker nimmt ihn nicht wieder an, bis du ihn zurückholst. Die gemessenen Daten bleiben.",
                                name
                            ))
                            .font(reg(12.0))
                            .color(TEXT),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let yes = egui::Button::new(RichText::new(tr!("Ja, entfernen")).font(semi(12.5)).color(BG)).fill(WARN).corner_radius(8).min_size(Vec2::new(0.0, 28.0));
                        if ui.add(yes).clicked() {
                            // The engine sees the changed book with its next tick and lets the client
                            // read its header anew.
                            self.shared.lock().unwrap().names.remove(&name);
                            self.name_remove_ask = None;
                        }
                        if Self::tg_button(ui, tr!("Abbrechen"), false, true).clicked() {
                            self.name_remove_ask = None;
                        }
                    });
                });
            }
            if !removed.is_empty() {
                ui.add_space(12.0);
                ui.label(RichText::new(tr!("Entfernte Namen")).font(semi(12.5)).color(MUTED));
                ui.add_space(2.0);
                for name in &removed {
                    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 28.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(name).font(reg(12.5)).color(MUTED)).truncate());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(egui::Button::new(RichText::new(tr!("Zurückholen")).font(reg(11.5)).color(TG)).frame(false)).clicked() {
                                self.shared.lock().unwrap().names.restore(name);
                            }
                        });
                    });
                }
            }
        });
        if changed {
            {
                let mut s = self.notifier.state();
                s.cfg.weight_55 = cfg.weight_55;
                s.cfg.weight_66 = cfg.weight_66;
                s.cfg.weight_low_pct = cfg.weight_low_pct;
                s.cfg.weight_high_pct = cfg.weight_high_pct;
                s.cfg.plan_msg = cfg.plan_msg;
                s.cfg.dead_or_stopped = cfg.dead_or_stopped;
                s.cfg.no_progress = cfg.no_progress;
                s.cfg.sleep_on = cfg.sleep_on;
                s.cfg.sleep_start_min = cfg.sleep_start_min;
                s.cfg.sleep_hours = cfg.sleep_hours;
                s.cfg.woe_on = cfg.woe_on;
                s.cfg.woe_sea = cfg.woe_sea;
                s.cfg.card = cfg.card;
                s.cfg.items_msg = cfg.items_msg.clone();
                s.cfg.pots_msg = cfg.pots_msg;
                s.cfg.inv_msg = cfg.inv_msg;
                s.cfg.mvp_msg = cfg.mvp_msg;
                s.cfg.mvp_remind = cfg.mvp_remind;
                s.cfg.miniboss_msg = cfg.miniboss_msg;
                s.cfg.miniboss_card_msg = cfg.miniboss_card_msg;
                s.cfg.muted = cfg.muted.clone();
            }
            self.notifier.send(Cmd::Save);
        }
        ui.add_space(12.0);

        // What was sent, newest first, and why something was not sent.
        let history = self.notifier.state().history.clone();
        Self::tg_card(ui, tr!("Verlauf"), None, |ui| {
            if history.is_empty() {
                ui.add(egui::Label::new(RichText::new(tr!("Noch keine Nachrichten. Sobald etwas passiert, steht hier, was gesendet wurde.")).font(reg(12.5)).color(MUTED)).wrap());
            }
            for (k, h) in history.iter().rev().enumerate() {
                if k > 0 {
                    ui.add_space(8.0);
                    Self::tg_rule(ui);
                    ui.add_space(8.0);
                }
                let (state, color) = match &h.result {
                    SendResult::Sent => (tr!("gesendet").to_string(), GOOD),
                    SendResult::Failed(e) => (trf!("Fehler: {}", e), BAD),
                    SendResult::Skipped(why) => (trf!("nicht gesendet: {}", why), MUTED),
                };
                let skipped = matches!(h.result, SendResult::Skipped(_));
                let top = ui.cursor().top();
                ui.horizontal_top(|ui| {
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 18.0), Layout::left_to_right(Align::Center), |ui| {
                            // The storage plan's entries are kept under "Alle Chars".
                            let who = if h.char == "Alle Chars" { tr!("Alle Chars") } else { h.char.as_str() };
                            ui.add(egui::Label::new(RichText::new(who).font(semi(13.0)).color(TEXT)).truncate());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(&h.at).font(reg(11.0)).color(MUTED));
                            });
                        });
                        ui.add(egui::Label::new(RichText::new(state).font(reg(11.5)).color(color)).wrap());
                        // The event itself; the overview of all chars that went with it folds out.
                        let text = h.text.replace(" / ", "\n");
                        let (event, overview) = text.split_once("\n\n").unwrap_or((text.as_str(), ""));
                        ui.add(egui::Label::new(RichText::new(event).font(reg(12.5)).color(if skipped { MUTED } else { TEXT })).wrap());
                        if !overview.is_empty() {
                            egui::CollapsingHeader::new(RichText::new(tr!("Übersicht aller Chars")).font(reg(11.5)).color(MUTED)).id_salt(("tg_hist", k, &h.at)).show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(overview).font(reg(11.5)).color(MUTED)).wrap());
                            });
                        }
                    });
                });
                // A bar in the colour of the result down the side of the entry.
                let bottom = ui.min_rect().bottom();
                let x = ui.min_rect().left();
                ui.painter().rect_filled(Rect::from_min_max(Pos2::new(x, top + 2.0), Pos2::new(x + 3.0, bottom - 1.0)), CornerRadius::same(2), color.gamma_multiply(0.85));
            }
        });
        ui.add_space(12.0);
    }

    /// Problems of the PC (no OCR, no background capture, settings not saved), above the clients.
    fn notices(ui: &mut egui::Ui, notices: &[Notice]) {
        for n in notices {
            ui.add_space(6.0);
            Self::notice(ui, &n.title, &n.body, BAD);
            if let Some((label, target)) = &n.action {
                if ui.button(RichText::new(label).font(reg(12.5))).clicked() {
                    platform::open(target);
                }
            }
        }
        if !notices.is_empty() {
            ui.add_space(8.0);
        }
    }

    /// Found items with NPC price and the player's own price, editable.
    fn prices_view(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        if ui.add(egui::Button::new(RichText::new(tr!("‹  Zurück")).font(reg(13.0)).color(MUTED)).frame(false)).clicked() {
            self.show_prices = false;
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Zeny").font(semi(18.0)).color(TEXT));
        // All characters together: what comes in now and what came in since the recording began.
        let (zeny_all, (rate_all, counted, estimated), rate_tip) = {
            let s = self.shared.lock().unwrap();
            (s.zeny_all.clone(), zeny_rate_all(&s.views), zeny_rate_all_tip(&s.views))
        };
        let total_tip = zeny_all_tip(zeny_all.as_ref().map(|(_, since)| since.as_str()));
        egui::Grid::new("zeny_all").num_columns(2).spacing(Vec2::new(14.0, 2.0)).show(ui, |ui| {
            ui.label(RichText::new(tr!("Zeny pro Stunde, alle Accounts")).font(reg(12.0)).color(MUTED)).on_hover_text(&rate_tip);
            ui.label(
                RichText::new(if counted > 0 { format!("{}{} / h", if estimated { "≈ " } else { "" }, zeny_short(rate_all)) } else { "–".into() })
                    .font(semi(14.0))
                    .color(BASE),
            )
            .on_hover_text(&rate_tip);
            ui.end_row();
            ui.label(RichText::new(tr!("Gesamt, alle Accounts")).font(reg(12.0)).color(MUTED)).on_hover_text(&total_tip);
            ui.label(
                RichText::new(zeny_all.as_ref().map_or("–".into(), |(z, since)| trf!("{} seit {}", zeny_short(*z as f64), since_text(since))))
                    .font(semi(14.0))
                    .color(BASE),
            )
            .on_hover_text(&total_tip);
            ui.end_row();
        });
        // Start the total over; the per-map values below keep all their data.
        if self.zeny_reset_ask.map_or(false, |t| t.elapsed() > Duration::from_secs(10)) {
            self.zeny_reset_ask = None;
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let small = |t: &str, c: Color32| egui::Button::new(RichText::new(t).font(reg(12.0)).color(c));
            if self.zeny_reset_ask.is_none() {
                // Red with a warning sign: it cannot be undone.
                let danger = egui::Button::new(RichText::new(tr!("⚠  Alle Daten löschen")).font(semi(12.0)).color(BAD))
                    .fill(BAD.gamma_multiply(0.12))
                    .stroke(Stroke::new(1.0, BAD.gamma_multiply(0.6)));
                if ui
                    .add(danger)
                    .on_hover_text(tr!("Löscht alles, was dieser PC aufgezeichnet hat: Gesamt-Zeny, Kills, Kills/h und Gesamt-Kills aller Chars, die Werte aller Maps und die gefundenen Items. Deine eigenen Preise, die Einstellungen und die Marktdaten bleiben."))
                    .clicked()
                {
                    self.zeny_reset_ask = Some(Instant::now());
                }
            } else {
                ui.label(RichText::new(tr!("⚠ Wirklich alle deine Daten auf diesem PC löschen? Auch Kills, Kills/h und Gesamt-Kills aller Chars fangen bei 0 an.")).font(reg(12.0)).color(BAD));
                if ui.add(small(tr!("Ja, alles löschen"), BAD)).clicked() {
                    // Shown at once; the engine forgets the same with its next update.
                    let mut s = self.shared.lock().unwrap();
                    s.reset_zeny_total = true;
                    s.zeny_all = Some((0, chrono::Local::now().format(grindwatch::lootlog::SINCE_FORMAT).to_string()));
                    s.maps.clear();
                    s.items.clear();
                    drop(s);
                    self.zeny_reset_ask = None;
                }
                if ui.add(small(tr!("Abbrechen"), MUTED)).clicked() {
                    self.zeny_reset_ask = None;
                }
            }
        });
        // What each map brings: from everything logged there by the own characters ("Privat"), or
        // from all players who share their map values ("Alle Spieler").
        ui.add_space(12.0);
        let mut all = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!("Maps")).font(semi(15.0)).color(TEXT));
            ui.add_space(8.0);
            all = self.maps_scope(ui);
        });
        ui.add_space(4.0);
        let maps = if all { Vec::new() } else { self.shared.lock().unwrap().maps.clone() };
        if all {
            self.all_players_maps(ui);
        } else if maps.is_empty() {
            ui.label(RichText::new(tr!("Noch keine Map-Werte. Sobald deine Chars im Autohunt farmen, stehen ihre Maps hier.")).font(reg(12.0)).color(MUTED));
        }
        if !maps.is_empty() {
            ui.add(egui::Label::new(RichText::new(tr!("Pro Stunde und Char auf jeder Map: Zeny aus allem, was dort gefarmt wurde, und wie schnell das Gewicht steigt (ab 10 Minuten Daten). Wird mit jeder Stunde Farmen genauer.")).font(reg(11.5)).color(MUTED)).wrap());
            if self.map_reset_ask.as_ref().map_or(false, |(_, t)| t.elapsed() > Duration::from_secs(10)) {
                self.map_reset_ask = None;
            }
            // The map column takes what the number columns and the reset button leave.
            let map_w = (ui.available_width() - 4.0 * 66.0 - 72.0).max(90.0);
            egui::Grid::new("maps").num_columns(6).striped(true).spacing(Vec2::new(10.0, 4.0)).show(ui, |ui| {
                for (h, tip) in [
                    (tr!("Map"), ""),
                    ("Zeny / h", tr!("Zeny pro Stunde und Char. Rechnung: Gesamt ÷ Farmzeit (beide über alle Chars zusammengezählt).")),
                    (tr!("Gewicht / h"), tr!("Gewichtszunahme pro Stunde und Char im Autohunt: wie schnell das Inventar dort voll wird. Rechnung: Zunahme aller Chars dort ÷ ihre Farmzeit zusammen.")),
                    (tr!("Farmzeit"), tr!("Gemessene Farmzeit aller Chars zusammen (Autohunt an, Item-Meldungen lesbar)")),
                    (tr!("Gesamt"), tr!("Wert von allem, was dort gefarmt wurde: jedes Item × sein Preis, alle Chars zusammen")),
                ] {
                    let r = ui.label(RichText::new(h).font(reg(11.0)).color(MUTED));
                    if !tip.is_empty() {
                        r.on_hover_text(tip);
                    }
                }
                ui.end_row();
                for m in &maps {
                    ui.allocate_ui_with_layout(Vec2::new(map_w, 17.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_width(map_w);
                        ui.add(egui::Label::new(RichText::new(&m.name).font(reg(12.5)).color(TEXT)).truncate()).on_hover_text(&m.name);
                    });
                    let zeny_tip = match m.zeny_per_h {
                        Some(z) => trf!(
                            "Zeny pro Stunde und Char auf {}.\nRechnung: {}. Die Farmzeit aller Chars ist zusammengezählt, darum ist es pro Char.\n{}",
                            m.name,
                            per_hour_calc(&trf!("Gesamt {}", zeny_text(m.zeny as f64)), m.hours * 3600.0, false, &zeny_text(z)),
                            price_rule()
                        ),
                        None => tr!("Misst noch: ab 10 Minuten Farmzeit auf dieser Map. Dann: Gesamt ÷ Farmzeit aller Chars × 60 Minuten.").to_string(),
                    };
                    let weight_tip = match m.weight_per_h {
                        Some(w) => trf!(
                            "Gewichtszunahme pro Stunde und Char im Autohunt auf {}: {}.\nRechnung: Zunahme des Gewichts im Inventar beim Farmen (aufgehobenes minus verbrauchtes) aller Chars zusammen ÷ ihre Farmzeit zusammen. Daraus rechnet „Inventar voll in“, wenn ein Char neu auf diese Map kommt.",
                            m.name,
                            format!("{:+.0}", w)
                        ),
                        None => tr!("Noch keine 10 Minuten Gewicht auf dieser Map gemessen.").to_string(),
                    };
                    ui.label(RichText::new(m.zeny_per_h.map_or(tr!("misst…").into(), zeny_short)).font(semi(12.5)).color(if m.zeny_per_h.is_some() { BASE } else { MUTED })).on_hover_text(zeny_tip);
                    ui.label(RichText::new(m.weight_per_h.map_or("–".into(), |w| format!("{:+.0}", w))).font(reg(12.0)).color(TEXT)).on_hover_text(weight_tip);
                    ui.label(RichText::new(duration_short(m.hours * 3600.0)).font(reg(12.0)).color(MUTED))
                        .on_hover_text(tr!("Farmzeit aller Chars auf dieser Map zusammengezählt: Zeit mit Autohunt an und lesbaren Item-Meldungen."));
                    ui.label(RichText::new(zeny_short(m.zeny as f64)).font(reg(12.0)).color(MUTED))
                        .on_hover_text(trf!("Wert von allem, was dort gefarmt wurde: jedes aufgehobene Item × sein Preis, alle Chars zusammen.\n{}", price_rule()));
                    let armed = self.map_reset_ask.as_ref().map_or(false, |(n, _)| *n == m.name);
                    if Self::reset_icon(ui, armed)
                        .on_hover_text(tr!("Daten dieser Map zurücksetzen: Zeny/h, Gewicht/h, Farmzeit und Gesamt fangen für alle Chars neu an. Die Gesamt-Zeny oben und die anderen Maps bleiben."))
                        .clicked()
                    {
                        self.map_reset_ask = if armed { None } else { Some((m.name.clone(), Instant::now())) };
                    }
                    ui.end_row();
                }
            });
            if let Some((map, _)) = self.map_reset_ask.clone() {
                ui.add_space(6.0);
                egui::Frame::NONE.fill(SURFACE).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(trf!("„{}“ zurücksetzen? Zeny/h, Gewicht/h, Farmzeit und Gesamt dieser Map fangen für alle Chars neu an. Die Gesamt-Zeny oben bleibt.", map))
                                .font(reg(12.0))
                                .color(TEXT),
                        )
                        .wrap(),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(tr!("Ja, zurücksetzen")).font(reg(12.0)).color(WARN))).clicked() {
                            // Gone from the table at once; the engine forgets the data with its next update.
                            let mut s = self.shared.lock().unwrap();
                            s.reset_map = Some(map.clone());
                            s.maps.retain(|m| m.name != map);
                            drop(s);
                            self.map_reset_ask = None;
                        }
                        if ui.add(egui::Button::new(RichText::new(tr!("Abbrechen")).font(reg(12.0)).color(MUTED))).clicked() {
                            self.map_reset_ask = None;
                        }
                    });
                });
            }
        }
        ui.add_space(12.0);
        ui.label(RichText::new(tr!("Item-Preise")).font(semi(15.0)).color(TEXT));
        ui.add(
            egui::Label::new(
                RichText::new(tr!("Verkaufst du ein Item an Spieler teurer als beim NPC, trag hier deinen Preis ein. Er zählt dann in Zeny/h und Σ statt des NPC-Preises. Leer lassen = NPC-Preis. Eingabe z. B. 1500, 12k oder 1,5m."))
                    .font(reg(12.0))
                    .color(MUTED),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        let (items, mut book) = {
            let s = self.shared.lock().unwrap();
            (s.items.clone(), s.prices.clone())
        };
        // Sold to the NPC by a merchant with Overcharge: all NPC prices +24 %.
        let mut oc = book.overcharge;
        if ui
            .checkbox(&mut oc, RichText::new(trf!("Overcharge-Preise (Merchant, +{} % beim NPC)", grindwatch::pricebook::OVERCHARGE_PCT)).font(reg(13.0)).color(TEXT))
            .on_hover_text(tr!("An: Der Loot wird von einem Merchant mit Overcharge Lv 10 an den NPC verkauft. Gilt nur für Items ohne eigenen Preis und ohne Marktpreis: deren NPC-Preis zählt dann 24 % mehr, in Zeny/h, den Gesamtwerten und bei den Maps (Privat und Alle Spieler, auch je Char). Eigene Preise und Marktpreise bleiben, wie sie sind."))
            .changed()
        {
            book.overcharge = oc;
            let _ = book.save(&prices_path());
            self.shared.lock().unwrap().prices = book.clone();
        }
        // Market prices from the player stores instead of the NPC price, where known.
        let mut um = book.use_market;
        if ui
            .checkbox(&mut um, RichText::new(tr!("Marktpreise verwenden")).font(reg(13.0)).color(TEXT))
            .on_hover_text(tr!("An: Items ohne eigenen Preis zählen in Zeny/h, den Gesamtwerten und bei den Maps (Privat und Alle Spieler, auch je Char) mit ihrem Marktpreis (Median der Verkaufsstände der letzten 7 Tage), wo einer bekannt ist. Sonst bleibt der NPC-Preis.\nAus: überall nur NPC-Preise (mit Overcharge, wenn an) und deine eigenen."))
            .changed()
        {
            book.use_market = um;
            let _ = book.save(&prices_path());
            self.shared.lock().unwrap().prices = book.clone();
        }
        ui.add_space(8.0);
        if items.is_empty() {
            ui.label(RichText::new(tr!("Noch keine Items gefunden. Sobald die Kampfmeldung Item-Meldungen zeigt, erscheinen sie hier.")).font(reg(13.0)).color(MUTED));
            return;
        }
        let mut items = items;
        // Sorted by NPC value found, which typing a price does not change (rows stay in place).
        items.sort_by_key(|i| (std::cmp::Reverse(i.npc as u64 * i.found), i.name.clone()));
        let mut changed = false;
        let w = ui.available_width();
        egui::Grid::new("prices").num_columns(5).striped(true).spacing(Vec2::new(8.0, 6.0)).min_col_width(0.0).show(ui, |ui| {
            for (h, tip) in [
                (tr!("Item"), ""),
                (tr!("Gefunden"), ""),
                (tr!("NPC"), ""),
                (tr!("Markt"), tr!("Marktpreis: Median der Verkaufsstände der letzten 7 Tage (sonst der Kauf-Shops), vom Marktserver")),
                (tr!("Dein Preis"), ""),
            ] {
                let r = ui.label(RichText::new(h).font(reg(11.0)).color(MUTED));
                if !tip.is_empty() {
                    r.on_hover_text(tip);
                }
            }
            ui.end_row();
            for it in &items {
                ui.allocate_ui_with_layout(Vec2::new((w - 290.0).max(90.0), 20.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_width((w - 290.0).max(90.0));
                    ui.add(egui::Label::new(RichText::new(&it.name).font(reg(13.0)).color(TEXT)).truncate());
                });
                ui.label(RichText::new(format!("× {}", fmt_int(it.found))).font(reg(12.0)).color(MUTED));
                ui.label(RichText::new(zeny_short(book.npc(it.npc as u64) as f64)).font(reg(12.0)).color(if book.overcharge { BASE } else { MUTED }));
                match book.market.get(&it.name) {
                    Some(m) => {
                        let r = ui.label(RichText::new(zeny_short(*m as f64)).font(reg(12.0)).color(if book.use_market { BASE } else { JOB }));
                        r.on_hover_text(trf!("Marktpreis {} z (Median der letzten 7 Tage). Im Markt nachsehen: Klick auf den Stand oben.", fmt_int(*m as u64)));
                    }
                    None => {
                        ui.label(RichText::new("–").font(reg(12.0)).color(MUTED));
                    }
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let own = book.custom.get(&it.name).copied();
                    let text = self.price_edit.entry(it.name.clone()).or_insert_with(|| own.map_or(String::new(), |p| fmt_int(p as u64)));
                    let valid = PriceBook::parse(text).is_some();
                    let resp = ui.add(
                        egui::TextEdit::singleline(text)
                            .id(egui::Id::new(("price", &it.name)))
                            .desired_width(64.0)
                            .hint_text(RichText::new(tr!("NPC")).color(MUTED))
                            .text_color(if valid { BASE } else { BAD })
                            .font(reg(13.0)),
                    );
                    // Parsed after the edit: the text now holds this frame's keystrokes.
                    if resp.changed() {
                        if let Some(p) = PriceBook::parse(text) {
                            match p {
                                Some(v) => book.custom.insert(it.name.clone(), v),
                                None => book.custom.remove(&it.name),
                            };
                            changed = true;
                        }
                    }
                    if own.is_some() && ui.add(egui::Button::new(RichText::new("×").font(reg(13.0)).color(MUTED)).frame(false)).on_hover_text(tr!("Zurück auf den NPC-Preis")).clicked() {
                        book.custom.remove(&it.name);
                        self.price_edit.insert(it.name.clone(), String::new());
                        changed = true;
                    }
                });
                ui.end_row();
            }
        });
        if changed {
            let _ = book.save(&prices_path());
            self.shared.lock().unwrap().prices = book;
        }
    }

    /// How long the measurement runs: a small clock and the time, drawn (no font glyph needed).
    fn session_clock(ui: &mut egui::Ui, secs: f64, tip: &str) {
        let text = ui.label(RichText::new(duration_short(secs)).font(reg(11.0)).color(MUTED)).on_hover_text(tip);
        let (r, resp) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
        resp.on_hover_text(tip);
        let _ = text;
        let p = ui.painter();
        let c = r.center();
        let stroke = Stroke::new(1.2, MUTED);
        p.circle_stroke(c, 5.0, stroke);
        p.line_segment([c, c + Vec2::new(0.0, -3.2)], stroke);
        p.line_segment([c, c + Vec2::new(2.4, 0.0)], stroke);
    }

    /// A switch in a row of the overview: its word ("Loot", "Pots") and a small switch, on while
    /// the character picks up its loot, or while its pots are counted.
    fn row_switch(ui: &mut egui::Ui, word: &str, on: bool) -> egui::Response {
        let galley = ui.painter().layout_no_wrap(word.to_string(), reg(10.5), Color32::PLACEHOLDER);
        let (r, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 4.0 + 20.0, 14.0), Sense::click());
        if ui.is_rect_visible(r) {
            let p = ui.painter();
            let hot = resp.hovered();
            p.galley(Pos2::new(r.left(), r.center().y - galley.size().y / 2.0), galley, if hot { TEXT } else { MUTED });
            let track = Rect::from_min_size(Pos2::new(r.right() - 20.0, r.center().y - 5.5), Vec2::new(20.0, 11.0));
            p.rect_filled(track, CornerRadius::same(6), if on { GOOD.gamma_multiply(0.55) } else { LINE });
            let x = if on { track.right() - 5.5 } else { track.left() + 5.5 };
            p.circle_filled(Pos2::new(x, track.center().y), 4.0, if on || hot { TEXT } else { MUTED });
        }
        resp
    }

    fn autohunt_tag(ui: &mut egui::Ui, on: Option<bool>) {
        let (text, color) = match on {
            Some(true) => (tr!("Autohunt an"), GOOD),
            Some(false) => (tr!("Autohunt aus"), WARN),
            None => return,
        };
        egui::Frame::NONE
            .fill(color.gamma_multiply(0.16))
            .corner_radius(5)
            .inner_margin(egui::Margin::symmetric(5, 0))
            .show(ui, |ui| ui.label(RichText::new(text).font(reg(10.5)).color(color)));
    }

    fn notice(ui: &mut egui::Ui, title: &str, body: &str, color: Color32) {
        egui::Frame::NONE
            .fill(color.gamma_multiply(0.09))
            .stroke(Stroke::new(1.0, color.gamma_multiply(0.28)))
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(title).font(semi(13.5)).color(color));
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(body).font(reg(12.5)).color(TEXT)).wrap());
            });
    }

    fn detail(&mut self, ui: &mut egui::Ui, c: &CharView) {
        ui.add_space(6.0);
        if ui.add(egui::Button::new(RichText::new(tr!("‹  Alle Charaktere")).font(reg(13.0)).color(MUTED)).frame(false)).clicked() {
            self.selected = None;
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            self.avatar(ui, c, 72.0);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new(shown_name(&c.name)).font(semi(22.0)).color(TEXT));
                let mut sub = c.level.map_or(String::new(), |l| format!("Base Lv {}", l));
                if let Some(m) = &c.map {
                    sub.push_str(&format!(", {}", m));
                }
                if c.active_secs >= 60.0 {
                    sub.push_str(&trf!(", gemessen seit {}", duration_text(c.active_secs)));
                }
                ui.label(RichText::new(sub).font(reg(13.0)).color(MUTED));
                Self::autohunt_tag(ui, c.autohunt);
            });
        });
        // Right under the name, so it is there without scrolling (at the end of the view it was
        // out of reach for players who cannot scroll the window well).
        ui.add_space(8.0);
        let armed = self.restart_armed(c.id);
        if Self::restart_button(ui, armed).on_hover_text(restart_tip()).clicked() {
            self.restart_click(c.id, armed);
        }
        ui.add_space(10.0);
        if let Some(l) = &c.lobby {
            ui.label(RichText::new(trf!("{}. Die Werte unten sind von vorher.", l.line)).font(reg(12.5)).color(WARN))
                .on_hover_text(tr!("Der Tracker misst weiter, sobald der Char wieder im Spiel ist und sein Name im Charakterfenster gelesen wurde."));
            ui.add_space(8.0);
        }
        for (label, v, color) in [("HP", c.hp, HP), ("SP", c.sp, SP)] {
            ui.horizontal(|ui| {
                ui.add_sized(Vec2::new(26.0, 14.0), egui::Label::new(RichText::new(label).font(semi(12.0)).color(MUTED)));
                let (r, _) = ui.allocate_exact_size(Vec2::new((ui.available_width() - 130.0).max(60.0), 14.0), Sense::hover());
                Self::vital_bar(ui.painter(), Rect::from_center_size(r.center(), Vec2::new(r.width(), 6.0)), v, color);
                let t = v.map_or("–".to_string(), |v| format!("{} / {}  {:.0} %", fmt_int(v.cur as u64), fmt_int(v.max as u64), v.share() * 100.0));
                let tip = v.map_or(vitals_tip().to_string(), |v| trf!("{}\nRechnung Prozent: {} ÷ {} = {:.0} %.", vitals_tip(), fmt_int(v.cur as u64), fmt_int(v.max as u64), v.share() * 100.0));
                ui.label(RichText::new(t).font(reg(12.5)).color(TEXT)).on_hover_text(tip);
            });
        }
        ui.add_space(16.0);
        let exp_tip = exp_tip(c);
        ui.horizontal(|ui| {
            match c.base_per_h {
                _ if c.max_level => ui.label(RichText::new(tr!("Höchststufe")).font(semi(30.0)).color(MUTED)),
                Some(v) if c.rate_estimated => ui.label(RichText::new(format!("≈ {}", fmt_compact(v))).font(semi(46.0)).color(MUTED)),
                Some(v) => ui.label(RichText::new(fmt_compact(v)).font(semi(46.0)).color(TEXT)),
                None => ui.label(RichText::new(tr!("Messung läuft")).font(semi(30.0)).color(MUTED)),
            }
            .on_hover_text(&exp_tip);
            ui.vertical(|ui| {
                ui.add_space(16.0);
                ui.label(RichText::new(tr!("Base EXP pro Stunde")).font(reg(14.0)).color(MUTED)).on_hover_text(&exp_tip);
                match c.base_per_h {
                    _ if c.max_level => ui.label(RichText::new(tr!("keine Base-EXP mehr: das Spiel gibt auf der höchsten Stufe keine")).font(reg(12.0)).color(MUTED)),
                    Some(v) => ui.label(RichText::new(fmt_int(v.round() as u64)).font(reg(12.0)).color(MUTED)),
                    None => ui.label(RichText::new(tr!("erste Zahl nach etwa 2 Minuten Hunten")).font(reg(12.0)).color(MUTED)),
                }
                .on_hover_text(&exp_tip);
            });
        });
        ui.add_space(6.0);
        Self::spark(ui, c);
        ui.add_space(18.0);
        Self::exp_strip(ui, c);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let base = base_pct(c).unwrap_or_else(|| "–".into());
            ui.label(RichText::new(base).font(semi(13.0)).color(BASE)).on_hover_text(base_tip(c));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let job = match c.job_frac {
                    Some(j) => trf!("Der Job-Balken ist zu {} gefüllt.\nRechnung: gefüllte Pixel des Job-Balkens ÷ seine Länge in Pixeln.", pct(j)),
                    None => tr!("Der Job-Balken ist noch nicht gelesen.").to_string(),
                };
                ui.label(RichText::new(c.job_frac.map_or("–".into(), pct)).font(semi(13.0)).color(JOB)).on_hover_text(job);
            });
        });
        ui.add_space(14.0);
        let level_tip = level_tip(c);
        let job_tip = job_tip(c);
        ui.columns(3, |cols| {
            cols[0].label(RichText::new(tr!("Level-Up in")).font(reg(12.5)).color(MUTED)).on_hover_text(&level_tip);
            cols[0].label(RichText::new(level_up_text(c, false).unwrap_or_else(|| "–".into())).font(semi(17.0)).color(TEXT)).on_hover_text(&level_tip);
            cols[1].label(RichText::new(tr!("Inventar voll in")).font(reg(12.5)).color(MUTED))
                .on_hover_text(full_tip(c));
            let full = match (c.weight_full_secs, c.weight_steady) {
                _ if c.autohunt == Some(false) => tr!("– (Autohunt aus)").into(),
                _ if c.no_loot => no_loot_word(c).into(),
                _ if c.pots_over.is_some() => tr!("voll (durch Pots)").into(),
                (Some(s), _) if s <= 0.0 => tr!("voll").into(),
                (Some(s), _) => estimated(c, duration_text(s)),
                // Pots mode: how much room is left without the potions.
                (None, true) => match free_without_pots(c) {
                    Some(free) => trf!("steigt nicht · {} frei", fmt_int(free as u64)),
                    None => tr!("steigt nicht").into(),
                },
                _ => "–".into(),
            };
            cols[1].label(RichText::new(full).font(semi(17.0)).color(TEXT)).on_hover_text(full_tip(c));
            cols[2].label(RichText::new(tr!("Job pro Stunde")).font(reg(12.5)).color(MUTED)).on_hover_text(&job_tip);
            cols[2].label(RichText::new(c.job_pct_per_h.map_or("–".into(), |v| format!("+{}", pct(v / 100.0)))).font(semi(17.0)).color(TEXT)).on_hover_text(&job_tip);
        });
        // The job level under the Job progress, in the column of the Job bar.
        ui.add_space(8.0);
        let job_up_tip = job_up_tip(c);
        ui.columns(3, |cols| {
            cols[2].label(RichText::new(tr!("Job-Level-Up in")).font(reg(12.5)).color(MUTED)).on_hover_text(&job_up_tip);
            let (value, color) = match job_up_text(c, false) {
                Some(t) => (t, TEXT),
                None => job_up_cell(c),
            };
            cols[2].label(RichText::new(value).font(semi(17.0)).color(color)).on_hover_text(&job_up_tip);
        });
        ui.add_space(18.0);
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter().line_segment([r.left_center(), r.right_center()], Stroke::new(1.0, LINE));
        ui.add_space(10.0);
        let _ = Self::status_row(ui, tr!("Status"), &c.hunt);
        if let (Some(since), Some(secs)) = (&c.kills_wall_since, c.kills_secs) {
            ui.add_space(2.0);
            let zeny = c.zeny_secs.filter(|z| secs - z > 60.0).map_or(String::new(), |z| trf!(", Zeny/h seit {}", duration_text(z)));
            Self::status_row(ui, tr!("Messung"), &(Tone::Good, trf!("seit {} ({}){}", since, duration_text(secs), zeny))).on_hover_text(session_tip(c));
        }
        ui.add_space(2.0);
        // Why the weight of the classic look is not to be seen.
        let hidden = if c.basic_short {
            tr!("Basic Information groß machen (runder Knopf oben rechts)")
        } else if c.basic_bar_over {
            tr!("die Skill-Leiste liegt über dem Basic-Information-Fenster, bitte zur Seite schieben")
        } else if c.basic_open {
            tr!("über der Gewichtszahl liegt etwas, meist der Mauszeiger des Spiels: Maus im Spielfenster kurz zur Seite bewegen")
        } else {
            tr!("Basic Information groß offen lassen (Alt+V)")
        };
        let weight = match c.weight {
            Some(w) if c.weight_hidden => (Tone::Warn, trf!("zuletzt {}, jetzt nicht lesbar: {}", weight_text(w), hidden)),
            // Not read since the start: the reason, not the inventory of the other look.
            None if c.weight_hidden && !c.basic_short => (Tone::Warn, trf!("nicht lesbar: {}", hidden)),
            Some(w) => {
                let tone = match weight_share(w, c).1 {
                    BAD => Tone::Bad,
                    WARN => Tone::Warn,
                    _ => Tone::Good,
                };
                let without = c.loot_weight.map_or(String::new(), |l| trf!(", ohne Pots {:.0} %", l as f64 * 100.0 / w.1.max(1) as f64));
                (tone, format!("{}{}", weight_text(w), without))
            }
            None if c.basic_short => (
                Tone::Quiet,
                tr!("Das kleine Basic-Information-Fenster zeigt kein Gewicht: dort oben rechts auf den runden Knopf klicken (groß), dann steht hier das Gewicht").to_string(),
            ),
            None => (Tone::Quiet, tr!("Inventar im Spiel offen lassen (Alt+E), dann steht hier das Gewicht").to_string()),
        };
        Self::status_row(ui, tr!("Gewicht"), &weight).on_hover_text(weight_tip(c));
        ui.add_space(2.0);
        let party = c.kills_source == KillSource::Party;
        let total = if party { c.party_total } else { c.kills_total };
        let span = c.kills_secs.map_or(tr!("dieser Messung").into(), duration_text);
        let kills = match (c.kills, c.kills_per_h) {
            (Some(n), Some(r)) if party => (Tone::Good, trf!("{} Party-Kills in {}, {} pro Stunde, gesamt {}", fmt_int(n), span, fmt_int(r.round() as u64), fmt_int(total))),
            (Some(n), Some(r)) => (Tone::Good, trf!("{} in {}, {} pro Stunde, gesamt {}", fmt_int(n), span, fmt_int(r.round() as u64), fmt_int(total))),
            (Some(n), None) if party => (Tone::Good, trf!("{} Party-Kills in {}, gesamt {}", fmt_int(n), span, fmt_int(total))),
            (Some(n), None) => (Tone::Good, trf!("{} in {}, gesamt {}", fmt_int(n), span, fmt_int(total))),
            _ => (Tone::Quiet, tr!("Client nicht sichtbar").to_string()),
        };
        let r = Self::status_row(ui, "Kills", &kills);
        r.on_hover_text(kills_cell(c).3);
        if let Some(t) = cover_text(c).filter(|_| c.kills_source != KillSource::OwnExp) {
            ui.add_space(6.0);
            Self::notice(ui, tr!("Fenster verdecken die Kämpfe"), &t, WARN);
            ui.add_space(4.0);
        }
        // Damage per second: the last 5 minutes, the whole measurement, and what it is made of.
        ui.add_space(2.0);
        let d = &c.dps;
        let dps = match (d.recent, d.session) {
            (Some(r), session) => {
                let mut s = trf!(
                    "{} pro Sekunde (letzte 5 Min.), Ø Treffer {}, der stärkste {}, {} Treffer/s",
                    fmt_int(r.dps.round() as u64),
                    fmt_int(r.per_hit.round() as u64),
                    fmt_int(r.max_hit as u64),
                    decimal(&format!("{:.1}", r.hits_per_sec))
                );
                if let Some(m) = session {
                    s.push_str(&trf!(", seit Beginn der Messung {}", fmt_int(m.dps.round() as u64)));
                }
                let tone = if d.last_hit_ago.is_some_and(|a| a > DPS_IDLE) { Tone::Quiet } else { Tone::Good };
                (tone, s)
            }
            (None, Some(m)) => (Tone::Quiet, trf!("seit Beginn der Messung {} pro Sekunde, in den letzten 5 Min. kein Kampf", fmt_int(m.dps.round() as u64))),
            (None, None) => match dps_missing(c) {
                Some(why) => (Tone::Quiet, why.to_string()),
                None => (Tone::Quiet, dps_cell(c).0),
            },
        };
        Self::status_row(ui, "DPS", &dps).on_hover_text(dps_tip(c));
        if let Some((z, since, secs)) = &c.zeny_total {
            ui.add_space(2.0);
            let mut tip = trf!(
                "Wert des Loots dieses Chars seit {}, über alle Maps.\nRechnung: jedes aufgehobene Item × sein Preis, zusammengezählt. {}",
                since_text(since),
                price_rule()
            );
            if *secs >= 300.0 {
                tip.push_str(&trf!("\nIm Schnitt: {}.", per_hour_calc(&zeny_text(*z as f64), *secs, false, &zeny_text(*z as f64 / secs * 3600.0))));
            }
            tip.push_str(tr!("\nFarmzeit = Autohunt an und Item-Meldungen gelesen."));
            Self::status_row(ui, tr!("Zeny gesamt"), &(Tone::Good, trf!("{} in {} Farmzeit seit {}, alle Maps", zeny_text(*z as f64), duration_text(*secs), since_text(since)))).on_hover_text(tip);
        }
        ui.add_space(2.0);
        let _ = Self::status_row(ui, tr!("Kontrolle"), &c.control);
        if !c.cards.is_empty() {
            ui.add_space(2.0);
            let list: Vec<String> = c.cards.iter().rev().map(|(at, name)| format!("{} ({})", name, at)).collect();
            let _ = Self::status_row(ui, tr!("Karten"), &(Tone::Good, list.join(", ")));
        }
        if !c.loot.is_empty() || !c.loot_unknown.is_empty() {
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("Loot, NPC-Wert")).font(semi(13.5)).color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let here = match c.zeny_per_h {
                        Some(z) => trf!("{} / h, auf dieser Map {}", zeny_text(z), zeny_text(c.loot_zeny as f64)),
                        None => trf!("auf dieser Map {}", zeny_text(c.loot_zeny as f64)),
                    };
                    ui.label(RichText::new(here).font(reg(12.5)).color(MUTED)).on_hover_text(zeny_tip(c));
                });
            });
            ui.add_space(2.0);
            for (name, n, z) in c.loot.iter().take(8) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} × {}", n, name)).font(reg(12.5)).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let each = if *n > 0 { format!("{} × {} = {}", n, zeny_text(*z as f64 / *n as f64), zeny_text(*z as f64)) } else { zeny_text(*z as f64) };
                        ui.label(RichText::new(zeny_text(*z as f64)).font(reg(12.5)).color(MUTED)).on_hover_text(trf!("Rechnung: {}.\n{}", each, price_rule()));
                    });
                });
            }
            if !c.loot_unknown.is_empty() {
                ui.label(RichText::new(trf!("Ohne bekannten NPC-Preis: {}", c.loot_unknown.join(", "))).font(reg(12.0)).color(MUTED));
            }
        }
        for (_, title, how) in &c.chat_hint {
            ui.add_space(10.0);
            Self::notice(ui, title, how, WARN);
        }
        if c.avatar.is_none() {
            ui.add_space(10.0);
            Self::notice(ui, tr!("Charakterbild fehlt noch"), portrait_how(), MUTED);
        } else if c.avatar_from_world {
            ui.add_space(10.0);
            Self::notice(ui, tr!("Charakterbild aus dem Spiel"), tr!("Automatisch aus der Spielwelt geschnitten. Ein schärferes Bild kommt aus dem Ausrüstungsfenster (Alt+Q), etwa 10 Sekunden offen lassen."), MUTED);
        }
        // Potions: what the autopot drinks for SP and for HP, found by itself; the player can
        // move an item to the other kind or take it out. All of it in pots mode only, which is
        // automatic unless the player sets it. The converters the autohunt uses below.
        ui.add_space(10.0);
        egui::Frame::NONE.fill(SURFACE).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut mode = c.pots_mode;
            ui.horizontal(|ui| {
                ui.label(RichText::new(if c.conv_on { tr!("Pots und Converter") } else { tr!("Pots") }).font(semi(13.0)).color(TEXT)).on_hover_text(
                    tr!("Zählt die Pots, die der Autopot nimmt, und die Converter, die der Autohunt nimmt, im offenen Inventar (Tab mit den Tränken) und zeigt, wie lange sie beim Farmen noch reichen. Nimmt er mehrere Items für SP oder HP, zählen sie zusammen."),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let auto = if c.pots_auto { tr!("Automatisch (an)") } else { tr!("Automatisch (aus)") };
                    ui.selectable_value(&mut mode, Some(false), RichText::new(tr!("Aus")).font(reg(11.5)))
                        .on_hover_text(tr!("Pots-Modus aus: keine Pots, keine Nachrichten über Pots, das Gewicht zählt ganz."));
                    ui.selectable_value(&mut mode, Some(true), RichText::new(tr!("An")).font(reg(11.5)))
                        .on_hover_text(tr!("Pots-Modus an, auch solange noch keine Pots erkannt sind: der Tracker sagt, was er dafür braucht."));
                    ui.selectable_value(&mut mode, None, RichText::new(auto).font(reg(11.5)))
                        .on_hover_text(tr!("Der Pots-Modus geht von selbst an, sobald der Tracker die Pots des Autopots erkannt hat (Inventar beim Farmen im Tab mit den Tränken offen)."));
                });
            });
            if mode != c.pots_mode {
                self.notifier.state().cfg.set_pots_mode(&c.name, mode);
                self.notifier.send(Cmd::Save);
            }
            if !c.pots_active {
                let how = if c.pots_mode == Some(false) {
                    tr!("Pots-Modus aus: keine Pots, keine Nachrichten über Pots. Das Gewicht zählt ganz.")
                } else {
                    tr!("Pots-Modus: geht von selbst an, sobald der Tracker sieht, dass der Autopot ein Item nimmt und die SP- oder HP-Leiste dabei steigt. Dafür das Inventar beim Farmen im Tab mit den Tränken offen lassen.")
                };
                ui.add(egui::Label::new(RichText::new(how).font(reg(11.5)).color(MUTED)).wrap());
                // The converters count without pots mode.
                if !c.conv_on {
                    return;
                }
            }
            if let Some(hint) = inv_hint(c) {
                ui.add(egui::Label::new(RichText::new(hint).font(reg(12.5)).color(WARN)).wrap());
            } else if let Some((_, hint)) = pots_search_hint(c) {
                ui.add(egui::Label::new(RichText::new(hint).font(reg(12.5)).color(MUTED)).wrap());
            }
            if let Some(w) = weight_without_pots(c) {
                ui.add(egui::Label::new(RichText::new(w).font(reg(12.0)).color(MUTED)).wrap());
            }
            if c.pots_dry {
                ui.add(
                    egui::Label::new(
                        RichText::new(tr!("SP leer und keine EXP mehr: die SP-Pots sind vermutlich alle. Das Inventar war zu, darum konnten sie nicht gezählt werden."))
                            .font(reg(12.5))
                            .color(BAD),
                    )
                    .wrap(),
                );
            }
            let ctx = ui.ctx().clone();
            let mut add: Option<(String, bool)> = None;
            let mut remove: Option<(String, bool)> = None;
            // Per kind: the total, how long it lasts, and the items as chips (icon, count, a
            // cross to stop counting one).
            for hp in [false, true] {
                let (on, items, label) = if hp { (c.heal_on, &c.heal_items, tr!("Heal-Pots")) } else { (c.pots_on || c.pots_dry, &c.pot_items, tr!("SP-Pots")) };
                if !on {
                    continue;
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let (value, sub, color, tip) = pots_cell(c, hp);
                    ui.label(RichText::new(cap(label)).font(reg(12.0)).color(MUTED));
                    ui.label(RichText::new(value).font(semi(14.0)).color(color)).on_hover_text(&tip);
                    if !sub.is_empty() {
                        ui.label(RichText::new(sub).font(reg(12.0)).color(MUTED));
                    }
                    ui.add_space(4.0);
                    for p in items {
                        let tex = p.icon.as_ref().map(|icon| self.pot_icon(&ctx, &p.sig, icon));
                        let chip = egui::Frame::NONE.fill(LINE).corner_radius(6).inner_margin(egui::Margin { left: 4, right: 2, top: 2, bottom: 2 }).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.horizontal(|ui| {
                                match &tex {
                                    Some(t) => {
                                        ui.image((t.id(), Vec2::splat(20.0)));
                                    }
                                    None => {
                                        ui.label(RichText::new("?").font(semi(12.0)).color(MUTED));
                                    }
                                }
                                ui.label(RichText::new(p.count.map_or("–".to_string(), |n| fmt_int(n as u64))).font(reg(12.5)).color(TEXT));
                                // Learnt wrong: one click moves it to the other kind.
                                let move_tip = if hp { tr!("Ist ein SP-Pot: dorthin verschieben") } else { tr!("Ist ein Heal-Pot: dorthin verschieben") };
                                if ui.add(egui::Button::new(RichText::new(if hp { tr!("zu SP") } else { tr!("zu Heal") }).font(reg(11.0)).color(MUTED)).frame(false)).on_hover_text(move_tip).clicked() {
                                    add = Some((p.sig.clone(), !hp));
                                }
                                let drop_tip = if hp { tr!("Nicht mehr als Heal-Pot zählen") } else { tr!("Nicht mehr als SP-Pot zählen") };
                                if ui.add(egui::Button::new(RichText::new("×").font(reg(13.0)).color(MUTED)).frame(false)).on_hover_text(drop_tip).clicked() {
                                    remove = Some((p.sig.clone(), hp));
                                }
                            });
                        });
                        let tip = match p.count {
                            Some(n) if p.uses > 0 => trf!("{} Stück, {} beim Farmen verbraucht", fmt_int(n as u64), p.uses),
                            Some(n) => trf!("{} Stück", fmt_int(n as u64)),
                            None => tr!("War seit dem Start noch nicht im offenen Inventar zu sehen").to_string(),
                        };
                        let tip = match p.name {
                            Some(name) => format!("{}: {}", name, tip),
                            None => tip,
                        };
                        chip.response.on_hover_text(tip);
                    }
                });
            }
            // The converters its autohunt uses, as chips like the potions (they are known by their
            // icons, so there is nothing to move to another kind).
            let mut conv_remove: Option<grindwatch::pots::Element> = None;
            if c.conv_on {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let (value, sub, color, tip) = conv_cell(c);
                    ui.label(RichText::new(tr!("Converter")).font(reg(12.0)).color(MUTED));
                    ui.label(RichText::new(value).font(semi(14.0)).color(color)).on_hover_text(&tip);
                    if !sub.is_empty() {
                        ui.label(RichText::new(sub).font(reg(12.0)).color(MUTED));
                    }
                    ui.add_space(4.0);
                    for p in &c.conv_items {
                        let key = format!("conv-{}", p.element.key());
                        let tex = p.icon.as_ref().map(|icon| self.pot_icon(&ctx, &key, icon));
                        let chip = egui::Frame::NONE.fill(LINE).corner_radius(6).inner_margin(egui::Margin { left: 4, right: 2, top: 2, bottom: 2 }).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.horizontal(|ui| {
                                match &tex {
                                    Some(t) => {
                                        ui.image((t.id(), Vec2::splat(20.0)));
                                    }
                                    None => {
                                        ui.label(RichText::new(p.element.short()).font(reg(11.5)).color(MUTED));
                                    }
                                }
                                ui.label(RichText::new(p.count.map_or("–".to_string(), |n| fmt_int(n as u64))).font(reg(12.5)).color(TEXT));
                                if ui.add(egui::Button::new(RichText::new("×").font(reg(13.0)).color(MUTED)).frame(false)).on_hover_text(tr!("Nicht mehr zählen")).clicked() {
                                    conv_remove = Some(p.element);
                                }
                            });
                        });
                        let tip = match p.count {
                            Some(n) if p.uses > 0 => trf!("{}: {} Stück, {} beim Farmen verbraucht", p.element.name(), fmt_int(n as u64), p.uses),
                            Some(n) => trf!("{}: {} Stück", p.element.name(), fmt_int(n as u64)),
                            None => trf!("{}: war seit dem Start noch nicht im offenen Inventar zu sehen", p.element.name()),
                        };
                        chip.response.on_hover_text(tip);
                    }
                });
            }
            // Taken out by the player but still used: one click counts it again.
            let mut conv_add: Option<grindwatch::pots::Element> = None;
            for p in &c.conv_open {
                let key = format!("conv-{}", p.element.key());
                let tex = p.icon.as_ref().map(|icon| self.pot_icon(&ctx, &key, icon));
                ui.horizontal(|ui| {
                    if let Some(t) = &tex {
                        ui.add(egui::Image::new((t.id(), Vec2::splat(20.0))).tint(Color32::from_white_alpha(150)));
                    }
                    ui.label(RichText::new(trf!("{}  nicht gezählt", p.count.map_or("–".to_string(), |n| fmt_int(n as u64)))).font(reg(12.0)).color(MUTED))
                        .on_hover_text(trf!("{}: von dir herausgenommen, wird aber beim Farmen verbraucht", p.element.name()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new(tr!("Converter")).font(reg(11.5)).color(MUTED)).frame(false)).on_hover_text(tr!("Wieder als Converter zählen")).clicked() {
                            conv_add = Some(p.element);
                        }
                    });
                });
            }
            if let Some(e) = conv_remove {
                self.notifier.state().cfg.remove_conv(&c.name, e);
                self.notifier.send(Cmd::Save);
            }
            if let Some(e) = conv_add {
                self.notifier.state().cfg.add_conv(&c.name, e);
                self.notifier.send(Cmd::Save);
            }
            // Used up but not counted: not judged yet, or taken out by the player.
            for p in &c.pot_open {
                let tex = p.icon.as_ref().map(|icon| self.pot_icon(&ctx, &p.sig, icon));
                ui.horizontal(|ui| {
                    if let Some(t) = &tex {
                        ui.add(egui::Image::new((t.id(), Vec2::splat(20.0))).tint(Color32::from_white_alpha(150)));
                    }
                    let state = if p.removed { tr!("nicht gezählt") } else { tr!("wird noch geprüft") };
                    let tip = if p.removed {
                        tr!("Von dir herausgenommen")
                    } else {
                        tr!("Wird beim Farmen verbraucht, und die Leisten stiegen dabei bisher. Zum Pot wird es, wenn das bei den meisten Malen so bleibt.")
                    };
                    ui.label(RichText::new(format!("{}  {}", p.count.map_or("–".to_string(), |n| fmt_int(n as u64)), state)).font(reg(12.0)).color(MUTED)).on_hover_text(tip);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new(tr!("Heal-Pot")).font(reg(11.5)).color(MUTED)).frame(false)).on_hover_text(tr!("Als Heal-Pot zählen")).clicked() {
                            add = Some((p.sig.clone(), true));
                        }
                        if ui.add(egui::Button::new(RichText::new(tr!("SP-Pot")).font(reg(11.5)).color(MUTED)).frame(false)).on_hover_text(tr!("Als SP-Pot zählen")).clicked() {
                            add = Some((p.sig.clone(), false));
                        }
                    });
                });
            }
            let how = if !c.pots_on && !c.heal_on && !c.conv_on && c.pot_open.is_empty() {
                tr!("Erkennt automatisch, welche Pots der Autopot für SP und HP nimmt und welche Converter der Autohunt nimmt. Dafür das Inventar beim Farmen im Tab mit den Tränken offen lassen.")
            } else {
                tr!("Erkennt automatisch, welche Pots der Autopot für SP und HP nimmt und welche Converter der Autohunt nimmt. Voll ist das Inventar erst, wenn das Gewicht ohne diese Pots die Grenze erreicht.")
            };
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(how).font(reg(11.5)).color(MUTED)).wrap());
            if let Some((sig, hp)) = add.and_then(|(h, hp)| grindwatch::pots::sig_from_hex(&h).map(|s| (s, hp))) {
                self.notifier.state().cfg.add_pot_item(&c.name, hp, &sig);
                self.notifier.send(Cmd::Save);
            }
            if let Some((sig, hp)) = remove.and_then(|(h, hp)| grindwatch::pots::sig_from_hex(&h).map(|s| (s, hp))) {
                self.notifier.state().cfg.remove_pot_item(&c.name, hp, &sig);
                self.notifier.send(Cmd::Save);
            }
        });
        // A low weight limit: probably no Gym Pass yet, and how much longer the character would last.
        let gym = self.shared.lock().unwrap().gym_hints.iter().find(|h| h.0 == c.name).cloned();
        if let Some((name, max, now_h, gym_h)) = gym {
            ui.add_space(10.0);
            egui::Frame::NONE
                .fill(JOB.gamma_multiply(0.09))
                .stroke(Stroke::new(1.0, JOB.gamma_multiply(0.28)))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(tr!("Tipp: Gym Pass")).font(semi(13.5)).color(JOB));
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(trf!(
                                "Gewichtslimit {}: vermutlich noch ohne Gym Pass. Mit Gym Pass (+2000) hält der Char etwa {} statt {}, bis das Inventar voll ist.",
                                fmt_int(max as u64),
                                duration_short(gym_h * 3600.0),
                                duration_short(now_h * 3600.0)
                            ))
                            .font(reg(12.5))
                            .color(TEXT),
                        )
                        .wrap(),
                    );
                    ui.add_space(4.0);
                    if ui.add(egui::Button::new(RichText::new(tr!("Hat schon Gym Pass")).font(reg(12.0)).color(MUTED))).clicked() {
                        let mut st = self.notifier.state();
                        if !st.cfg.gym_pass.iter().any(|n| n == &name) {
                            st.cfg.gym_pass.push(name.clone());
                        }
                        drop(st);
                        self.notifier.send(Cmd::Save);
                        self.shared.lock().unwrap().gym_hints.retain(|h| h.0 != name);
                    }
                });
        }
    }

    /// Whether the character's "Messung neu starten" waits for its second click; a first click
    /// is forgotten after 10 seconds.
    fn restart_armed(&mut self, id: isize) -> bool {
        if self.char_reset_ask.map_or(false, |(_, t)| t.elapsed() > Duration::from_secs(10)) {
            self.char_reset_ask = None;
        }
        self.char_reset_ask.map_or(false, |(i, _)| i == id)
    }

    /// A click on a character's restart button (in its view or its row of the overview): the
    /// first arms it, the second within 10 seconds starts the measurement over, like the circular
    /// arrow beside the overlay.
    fn restart_click(&mut self, id: isize, armed: bool) {
        if armed {
            self.char_reset_ask = None;
            self.reset_char(id);
        } else {
            self.char_reset_ask = Some((id, Instant::now()));
        }
    }

    /// The storage plan as a card above the characters: how often the inventories have to be
    /// emptied in the next 24 hours, and the best times with the characters for each. A click
    /// opens the whole plan with its settings.
    fn plan_card(&mut self, ui: &mut egui::Ui, views: &[CharView]) {
        if !self.notifier.state().cfg.plan_show {
            return;
        }
        let (plan, planned) = {
            let s = self.shared.lock().unwrap();
            (s.plan.clone(), s.plan_at)
        };
        let Some(next) = plan.first() else { return };
        let elapsed = planned.map_or(0.0, |t| t.elapsed().as_secs_f64());
        let n = plan.len();
        let head = if n == 1 && next.chars.len() == 1 {
            tr!("Heute 1× Inventar entleeren").to_string()
        } else if n == 1 {
            tr!("Heute 1× Inventare entleeren").to_string()
        } else {
            trf!("Heute {}× Inventare entleeren", n)
        };
        let lead = if n == 1 { tr!("Die beste Zeit:") } else { tr!("Die besten Zeiten:") };
        ui.add_space(6.0);
        let mut card = egui::Frame::NONE.fill(SURFACE).stroke(Stroke::new(1.0, SURFACE)).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).begin(ui);
        {
            let ui = &mut card.content_ui;
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (tile, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                ui.painter().rect_filled(tile, CornerRadius::same(8), BASE.gamma_multiply(0.14));
                Self::paint_bell(ui.painter(), tile.center() + Vec2::new(0.0, 2.5), BASE);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                        ui.label(RichText::new(head).font(semi(14.5)).color(TEXT));
                        ui.label(RichText::new(lead).font(reg(12.5)).color(MUTED));
                    });
                    // Every run of the next 24 hours: when (the first one coloured by how urgent
                    // it is), the characters, and why it lies there.
                    for (k, r) in plan.iter().enumerate().take(5) {
                        let (from, until) = ((r.from - elapsed).max(0.0), r.until - elapsed);
                        let (when, fg, bg) = Self::run_when(from, until, k == 0, false);
                        let mut side: Vec<String> = Vec::new();
                        if k == 0 && until > 60.0 && from <= 60.0 {
                            side.push(trf!("noch {}", duration_short(until)));
                        }
                        let reason = Self::run_reason(r);
                        if !reason.is_empty() {
                            side.push(reason.to_string());
                        }
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                            Self::pill(ui, &when, fg, bg);
                            if !side.is_empty() {
                                ui.add(egui::Label::new(RichText::new(side.join(" · ")).font(reg(12.0)).color(MUTED)).wrap_mode(egui::TextWrapMode::Extend));
                            }
                            for name in &r.chars {
                                self.char_chip(ui, name, views, if k == 0 { TEXT } else { MUTED });
                            }
                        });
                    }
                    if n > 5 {
                        ui.label(RichText::new(trf!("und {} weitere im Storage Plan", n - 5)).font(reg(12.0)).color(MUTED));
                    }
                });
            });
        }
        let mut tip = tr!("Damit du so selten wie möglich an den PC musst, entleerst du gleich auch die Inventare, die sonst vor dem nächsten Mal voll wären. Wann genau du im Zeitfenster entleerst, ändert den Plan nicht.\nRechnung: für jeden Char „Inventar voll in“ (Platz bis zur Grenze ÷ Zunahme pro Stunde) und wie lange ein leeres Inventar wieder braucht. Spätestens wenn das erste Inventar voll ist, musst du ran. Der Tracker probiert für die nächsten 24 Stunden durch, wen du jedes Mal mit entleerst, und nimmt den Plan mit den wenigsten Malen, dann den mit den wenigsten Inventaren. Nachts plant er nichts: was nachts voll würde, kommt vor dem Schlafengehen dran.").to_string();
        if next.everyone {
            tip.push_str(tr!("\nEinmal alle: danach sind alle Chars im selben Rhythmus."));
        }
        tip.push_str(tr!("\nKlicken für den ganzen Plan und die Zeiten."));
        let resp = card.allocate_space(ui).interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.hovered() || self.show_plan {
            card.frame.stroke = Stroke::new(1.0, LINE);
        }
        card.paint(ui);
        if resp.on_hover_text(tip).clicked() {
            self.show_plan = !self.show_plan;
        }
    }

    fn overview(&mut self, ui: &mut egui::Ui, views: &[CharView]) {
        ui.add_space(2.0);
        // What all characters together bring in per hour right now, and in total since the
        // recording started.
        let zeny_all = self.shared.lock().unwrap().zeny_all.clone();
        if views.iter().any(|v| v.state == ClientState::Live) || zeny_all.is_some() {
            let (rate, counted, estimated) = zeny_rate_all(views);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let tip = zeny_rate_all_tip(views);
                ui.label(RichText::new(tr!("Zeny / h alle Accounts")).font(reg(12.0)).color(MUTED)).on_hover_text(&tip);
                let value = if counted == 0 { tr!("misst…").to_string() } else { format!("{}{} / h", if estimated { "≈ " } else { "" }, zeny_short(rate)) };
                ui.label(RichText::new(value).font(semi(14.0)).color(if counted == 0 { MUTED } else { BASE })).on_hover_text(&tip);
                if let Some((total, since)) = &zeny_all {
                    let tip = zeny_all_tip(Some(since));
                    ui.label(RichText::new(tr!("· gesamt")).font(reg(12.0)).color(MUTED)).on_hover_text(&tip);
                    ui.label(RichText::new(zeny_short(*total as f64)).font(semi(13.0)).color(TEXT)).on_hover_text(&tip);
                }
            });
        }
        // The next storage run: when, and whom to empty so that runs are as rare as possible.
        self.plan_card(ui, views);
        ui.add_space(2.0);
        for c in views {
            // The row is as tall as its content; the hover background is painted behind it
            // afterwards into a slot reserved now.
            let bg = ui.painter().add(egui::Shape::Noop);
            // The whole row is clickable. Its click area goes in before the contents (with the size
            // of the last frame), so the values on top of it still show their explanations.
            let row_id = ui.id().with(("row", c.id));
            let last: Option<Rect> = ui.ctx().data(|d| d.get_temp(row_id));
            let resp = last.map(|r| ui.interact(r, row_id, Sense::click()));
            ui.add_space(4.0);
            let row = ui.horizontal_top(|child| {
            child.allocate_ui_with_layout(Vec2::new(34.0, 60.0), Layout::top_down(Align::Center), |ui| {
                self.avatar(ui, c, 34.0);
                let (bars, resp) = ui.allocate_exact_size(Vec2::new(34.0, 10.0), Sense::hover());
                let p = ui.painter();
                Self::vital_bar(p, Rect::from_min_size(bars.min + Vec2::new(0.0, 2.0), Vec2::new(34.0, 3.0)), c.hp, HP);
                Self::vital_bar(p, Rect::from_min_size(bars.min + Vec2::new(0.0, 7.0), Vec2::new(34.0, 3.0)), c.sp, SP);
                resp.on_hover_text(format!("{}\n{}", Self::vital_text("HP", c.hp), Self::vital_text("SP", c.sp)));
            });
            child.add_space(8.0);
            child.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                // Name and how long the measurement runs
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 17.0), Layout::right_to_left(Align::Center), |ui| {
                    // Starts this character's measurement over (two clicks); on top of the
                    // row's click area, so it does not open the character.
                    let armed = self.restart_armed(c.id);
                    if Self::reset_icon(ui, armed).on_hover_text(restart_tip()).clicked() {
                        self.restart_click(c.id, armed);
                    }
                    if armed {
                        ui.label(RichText::new(tr!("nochmal klicken")).font(reg(10.5)).color(WARN));
                    }
                    ui.add_space(2.0);
                    if let Some(secs) = c.kills_secs {
                        Self::session_clock(ui, secs, &session_tip(c));
                        ui.add_space(6.0);
                    }
                    // Loot and pots on or off, set by the player; read from the settings, so the
                    // switches move at once (the row follows with the next reading). Pots is the
                    // pots mode of the character's view: a click sets it on or off for good, out
                    // of "automatic".
                    if c.name != UNNAMED {
                        let (pots, auto) = {
                            let st = self.notifier.state();
                            (st.cfg.pots_active(&c.name), st.cfg.pots_mode(&c.name).is_none())
                        };
                        if Self::row_switch(ui, tr!("Pots"), pots).on_hover_text(pots_tip(pots, auto)).clicked() {
                            self.notifier.state().cfg.set_pots_mode(&c.name, Some(!pots));
                            self.notifier.send(Cmd::Save);
                        }
                        ui.add_space(4.0);
                        let loots = !self.notifier.state().cfg.loots_nothing(&c.name);
                        if Self::row_switch(ui, "Loot", loots).on_hover_text(loot_tip(loots)).clicked() {
                            self.notifier.state().cfg.set_loots_nothing(&c.name, loots);
                            self.notifier.send(Cmd::Save);
                        }
                        ui.add_space(4.0);
                        let leech = self.notifier.state().cfg.is_leech(&c.name);
                        if Self::row_switch(ui, "Leech", leech).on_hover_text(leech_tip(leech)).clicked() {
                            self.notifier.state().cfg.set_leech(&c.name, !leech);
                            self.notifier.send(Cmd::Save);
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(shown_name(&c.name)).font(semi(13.0)).color(if c.lobby.is_some() { MUTED } else { TEXT })).truncate());
                    });
                });
                // Out of the game: the values are from before, so the row only says where it is.
                if let Some(l) = &c.lobby {
                    ui.label(RichText::new(&l.line).font(reg(10.5)).color(MUTED));
                    return;
                }
                // Autohunt, map, level
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 15.0), Layout::right_to_left(Align::Center), |ui| {
                    let lv = c.level.map_or(String::new(), |l| format!("Lv {}", l));
                    let p = base_pct(c).map_or(String::new(), |t| format!(" · {}", t));
                    // After the base level's fill the time to the next job level, once there is one;
                    // a space's width apart, like the parts of the level.
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        if let Some(t) = job_up_text(c, true) {
                            let tip = job_up_tip(c);
                            ui.label(RichText::new(t).font(semi(10.5)).color(TEXT)).on_hover_text(&tip);
                            let dot = if lv.is_empty() && p.is_empty() { "" } else { "· " };
                            ui.label(RichText::new(format!("{dot}{}", tr!("Job-Level-Up in"))).font(reg(10.5)).color(MUTED)).on_hover_text(&tip);
                        }
                        ui.label(RichText::new(format!("{}{}", lv, p)).font(reg(10.5)).color(MUTED)).on_hover_text(base_tip(c));
                    });
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        Self::autohunt_tag(ui, c.autohunt);
                        if let Some(m) = &c.map {
                            ui.add(egui::Label::new(RichText::new(m).font(reg(10.5)).color(MUTED)).truncate()).on_hover_text(m);
                        }
                    });
                });
                ui.add_space(1.0);
                // Three rows in fixed columns: progress (EXP/h, level-up, kills) above, loot and
                // inventory (Zeny/h, inventory full, weight) in the middle, fighting (DPS) below.
                let exp = match c.base_per_h {
                    _ if c.max_level => (tr!("Höchststufe").to_string(), MUTED, exp_tip(c)),
                    Some(v) if c.rate_by_bar => (fmt_compact(v), TEXT, exp_tip(c)),
                    Some(v) if c.rate_estimated => (format!("≈ {}", fmt_compact(v)), MUTED, exp_tip(c)),
                    Some(v) => (fmt_compact(v), TEXT, exp_tip(c)),
                    None if !c.rate_from_chat && c.bar_steps.0 > 0 => (trf!("misst… {}/{}", c.bar_steps.0, c.bar_steps.1), MUTED, exp_tip(c)),
                    None => (tr!("misst…").to_string(), MUTED, exp_tip(c)),
                };
                let level_up = level_up_cell(c);
                let level_sub = level_up_sub(c);
                let full = full_cell(c);
                // Pots mode: the room left without the potions while nothing comes in.
                let full_sub = match free_without_pots(c) {
                    _ if c.pots_over.is_some() => tr!("durch Pots").to_string(),
                    Some(free) if c.autohunt != Some(false) && !c.no_loot && c.weight_full_secs.is_none() && c.weight_steady => trf!("{} frei", fmt_int(free as u64)),
                    _ => String::new(),
                };
                let weight = match c.weight {
                    Some(w) => {
                        let (share, color) = weight_share(w, c);
                        (format!("{:.0} %", share * 100.0), format!("{}/{}", fmt_int(w.0 as u64), fmt_int(w.1 as u64)), if color == MUTED { TEXT } else { color })
                    }
                    None => ("–".to_string(), String::new(), MUTED),
                };
                let weight_tip = weight_tip(c);
                let zeny = zeny_cell(c);
                let kills = kills_cell(c);
                // The cells show this measurement; the totals get a line of their own below.
                // Kills per hour next to the count, once there are 90 seconds behind it.
                let kills_sub = match (c.kills, c.kills_per_h) {
                    (Some(_), Some(r)) => format!("{}/h", fmt_int(r.round() as u64)),
                    _ => kills.2.clone(),
                };
                let zeny_sub = String::new();
                // EXP/h from the bar's steps (a click on it switches): where they come from.
                let exp_sub = match c.bar_step_len {
                    _ if !c.rate_by_bar || c.max_level => String::new(),
                    Some(1000) => tr!("aus %").to_string(),
                    _ => tr!("vom Balken").to_string(),
                };
                // Fighting: damage per second of the last 5 minutes, and what it is made of (the
                // average hit, hits per second); without own hits in the battle log, why.
                let dps = dps_cell(c);
                let dps_tip = dps_tip(c);
                let dps_sub = if dps_missing(c).is_some() { tr!("keine Schadenszeilen").to_string() } else { String::new() };
                let (per_hit, per_sec) = match c.dps.recent {
                    Some(r) => (zeny_tiny(r.per_hit), decimal(&format!("{:.1}", r.hits_per_sec))),
                    None => (String::new(), String::new()),
                };
                let (hit_label, speed_label) = if c.dps.recent.is_some() { (tr!("Ø Treffer"), tr!("Treffer/s")) } else { ("", "") };
                let w = ui.available_width();
                let widths = [w * 0.32, w * 0.34, w * 0.34];
                let rows: [[(&str, String, &str, Color32, String); 3]; 3] = [
                    [
                        ("EXP/h", exp.0, &exp_sub, exp.1, exp.2),
                        (tr!("Level-Up in"), level_up.0, &level_sub, level_up.1, level_tip(c)),
                        ("Kills", kills.0, &kills_sub, kills.1, kills.3.clone()),
                    ],
                    [
                        ("Zeny/h", zeny.0, &zeny_sub, zeny.1, zeny_tip(c)),
                        (tr!("Inventar voll in"), full.0, &full_sub, full.1, full_tip(c)),
                        (tr!("Gewicht"), weight.0, &weight.1, weight.2, weight_tip),
                    ],
                    [
                        ("DPS", dps.0, &dps_sub, dps.1, dps_tip.clone()),
                        (hit_label, per_hit, "", dps.1, dps_tip.clone()),
                        (speed_label, per_sec, "", dps.1, dps_tip),
                    ],
                ];
                for (ri, row) in rows.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (ci, ((label, value, sub, color, tip), cw)) in row.iter().zip(widths).enumerate() {
                            let cell = ui.allocate_ui_with_layout(Vec2::new(cw, 17.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_width(cw);
                                Self::stat(ui, label, value, sub, *color, tip)
                            });
                            // EXP/h: a click switches the character between its battle log and
                            // the bar's steps (`barsteps::by_bar`), kept in the settings.
                            if ri == 0 && ci == 0 && !c.max_level && !c.name.is_empty() && c.name != UNNAMED && cell.inner.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                let names = grindwatch::barsteps::toggle_by_bar(&c.name);
                                let _ = grindwatch::config::save_exp_from_bar(&grindwatch::config::config_path(), &names);
                            }
                        }
                    });
                }
                // Potions the autopot drinks (SP and heal), the converters the autohunt uses, and a
                // closed inventory that keeps them from being counted; in pots mode without any
                // known yet, what helps to find them.
                let hint = inv_hint(c);
                let search = pots_search_hint(c).filter(|_| hint.is_none());
                let cells = [(0, c.pots_on || c.pots_dry, tr!("SP-Pots")), (1, c.heal_on, tr!("Heal-Pots")), (2, c.conv_on, tr!("Converter"))];
                let on: Vec<(usize, &str)> = cells.iter().filter(|x| x.1).map(|x| (x.0, x.2)).collect();
                // Pots mode: the weight after the potions right under the weight (third column);
                // the cells fill the columns before it, a third one moves it to a line of its own.
                let after = after_pots(c);
                let pinned = after.is_some() && on.len() < 3;
                let used = widths[..on.len()].iter().sum::<f32>() + if pinned { widths[2] } else { 0.0 };
                // Room left beside the cells for the inventory hint; without it, a line of its own.
                let free = widths.iter().sum::<f32>() - used;
                let after_cell = |ui: &mut egui::Ui, cw: f32| {
                    if let Some((value, sub, color, _, tip)) = &after {
                        ui.allocate_ui_with_layout(Vec2::new(cw, 17.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.set_width(cw);
                            Self::stat(ui, tr!("nach Pots"), value, sub, *color, tip);
                        });
                    }
                };
                if !on.is_empty() || hint.is_some() || search.is_some() || after.is_some() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (pos, (col, label)) in on.iter().copied().enumerate() {
                            let (value, sub, color, tip) = if col == 2 { conv_cell(c) } else { pots_cell(c, col == 1) };
                            let cw = widths[pos];
                            // Which items: their icons, the name where it is known.
                            let icons: Vec<(String, Arc<Rgba>, String)> = if col == 2 {
                                c.conv_items
                                    .iter()
                                    .filter_map(|p| Some((format!("conv-{}", p.element.key()), p.icon.clone()?, format!("{}: {}", p.element.name(), p.count.map_or("–".to_string(), |n| fmt_int(n as u64))))))
                                    .collect()
                            } else {
                                let items = if col == 1 { &c.heal_items } else { &c.pot_items };
                                items
                                    .iter()
                                    .filter_map(|p| Some((p.sig.clone(), p.icon.clone()?, format!("{}: {}", p.name.unwrap_or(tr!("Item")), p.count.map_or("–".to_string(), |n| fmt_int(n as u64))))))
                                    .collect()
                            };
                            let ctx = ui.ctx().clone();
                            ui.allocate_ui_with_layout(Vec2::new(cw, 17.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_width(cw);
                                ui.spacing_mut().item_spacing.x = 3.0;
                                Self::stat(ui, &cap(label), &value, "", color, &tip);
                                for (key, icon, what) in icons.iter().take(3) {
                                    let t = self.pot_icon(&ctx, key, icon);
                                    ui.add(egui::Image::new((t.id(), Vec2::splat(15.0)))).on_hover_text(what);
                                }
                                if !sub.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(sub).font(reg(10.0)).color(MUTED)).truncate()).on_hover_text(&tip);
                                }
                            });
                        }
                        // Between the cells and the weight after the potions: the hint, or room.
                        let gap = widths.iter().sum::<f32>() - widths[..on.len()].iter().sum::<f32>() - if pinned { widths[2] } else { 0.0 };
                        if let Some(h) = hint.filter(|_| free >= 80.0) {
                            ui.allocate_ui_with_layout(Vec2::new(gap, 17.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_width(gap);
                                ui.add(egui::Label::new(RichText::new(inv_short(c)).font(semi(11.5)).color(WARN)).truncate()).on_hover_text(h);
                            });
                        } else if let Some((short, long)) = search.filter(|_| gap >= 80.0 || !pinned) {
                            ui.allocate_ui_with_layout(Vec2::new(gap.max(80.0), 17.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_width(gap.max(80.0));
                                ui.add(egui::Label::new(RichText::new(short).font(reg(11.0)).color(MUTED)).truncate()).on_hover_text(long);
                            });
                        } else if pinned && gap > 0.0 {
                            ui.add_space(gap);
                        }
                        if pinned {
                            after_cell(ui, widths[2]);
                        }
                    });
                    if after.is_some() && !pinned {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(widths[0] + widths[1]);
                            after_cell(ui, widths[2]);
                        });
                    }
                    if let Some(h) = hint.filter(|_| free < 80.0) {
                        ui.label(RichText::new(inv_short(c)).font(semi(11.5)).color(WARN)).on_hover_text(h);
                    }
                }
                // The arrows on the shortcut bar, a line of their own: the count of all slots with
                // their icons, and how long they last.
                if c.arrows_on {
                    let (value, sub, color, tip) = arrows_cell(c);
                    let icons: Vec<(String, Arc<Rgba>, String)> = c
                        .arrow_items
                        .iter()
                        .filter_map(|p| Some((format!("arrow-{}", p.sig), p.icon.clone()?, format!("{}: {}", p.name.unwrap_or(tr!("Pfeile")), p.count.map_or("–".to_string(), |n| fmt_int(n as u64))))))
                        .collect();
                    let ctx = ui.ctx().clone();
                    ui.allocate_ui_with_layout(Vec2::new(widths[0] + widths[1], 17.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        Self::stat(ui, tr!("Pfeile"), &value, "", color, &tip);
                        for (key, icon, what) in icons.iter().take(3) {
                            let t = self.pot_icon(&ctx, key, icon);
                            ui.add(egui::Image::new((t.id(), Vec2::splat(15.0)))).on_hover_text(what);
                        }
                        if !sub.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&sub).font(reg(10.0)).color(MUTED)).truncate()).on_hover_text(&tip);
                        }
                    });
                }
                // What the player chose for the line; a change is saved at once.
                let show = if c.name == UNNAMED { MapTotalShow::default() } else { self.notifier.state().cfg.map_total(&c.name) };
                if let Some(next) = stay_line(ui, c, &show) {
                    self.notifier.state().cfg.set_map_total(&c.name, next);
                    self.notifier.send(Cmd::Save);
                }
                ui.add_space(2.0);
                // Autohunt status, HP and SP
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 14.0), Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (label, v, color) in [("SP", c.sp, SP), ("HP", c.hp, HP)] {
                        let text = v.map_or(format!("{} –", label), |v| format!("{} {}/{}", label, fmt_int(v.cur as u64), fmt_int(v.max as u64)));
                        let low = label == "HP" && v.map_or(false, |v| v.share() < 0.25);
                        ui.label(RichText::new(text).font(reg(10.5)).color(if low { BAD } else { color.gamma_multiply(0.9) })).on_hover_text(vitals_tip());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 12.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.0, tone_color(c.hunt.0));
                        ui.add(egui::Label::new(RichText::new(&c.hunt.1).font(reg(10.5)).color(if c.hunt.0 == Tone::Bad { BAD } else { MUTED })).truncate())
                            .on_hover_text(&c.hunt.1);
                    });
                });
                for (short, title, _) in &c.chat_hint {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 12.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.0, WARN);
                        ui.add(egui::Label::new(RichText::new(short).font(reg(10.5)).color(WARN)).truncate()).on_hover_text(title);
                    });
                }
                // A card find, for some minutes.
                if let Some(card) = &c.card {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 12.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.0, BASE);
                        ui.add(egui::Label::new(RichText::new(card).font(reg(10.5)).color(BASE)).truncate());
                    });
                }
                // Mini bosses left alive on its map (see `grindwatch::bossmarks`): where and how
                // long ago; a click copies the game's /navi command to the place.
                if let Some(map) = &c.map {
                    let marks: Vec<grindwatch::bossmarks::Mark> = grindwatch::bossmarks::book().on_map(map).take(2).cloned().collect();
                    let now = chrono::Local::now().timestamp();
                    for m in &marks {
                        boss_mark_line(ui, m, &c.name, now);
                    }
                }
            });
            });
            ui.add_space(4.0);
            let rect = row.response.rect.expand2(Vec2::new(6.0, 4.0));
            ui.ctx().data_mut(|d| d.insert_temp(row_id, rect));
            if resp.as_ref().map_or(false, |r| r.hovered()) {
                ui.painter().set(bg, egui::Shape::rect_filled(rect, CornerRadius::same(8), SURFACE));
            }
            if resp.map_or(false, |r| r.clicked()) {
                self.selected = Some(c.id);
            }
            let (sep, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
            ui.painter().line_segment([sep.left_center(), sep.right_center()], Stroke::new(1.0, Color32::from_rgb(40, 43, 74)));
        }
    }
}

impl eframe::App for App {
    /// Clear colour of every window: fully transparent, which the overlay panels (deferred
    /// viewports, cleared with this colour) need around their rounded corners. The main window
    /// is opaque and its panels cover all of it.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    /// Before every frame and also while the window is minimized or covered (then without one).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // The window runs: on the PC of the market server a release counts as tested once it
        // has run this way for a minute (`market_server::window_alive`).
        grindwatch::market_server::window_alive();
        self.update_logic(ctx);
        self.background_logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let _perf = crate::perf::Guard::new(crate::perf::Stage::Ui);
        let ctx = ui.ctx().clone();
        if self.first {
            self.first = false;
            if self.start_minimized {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }
        let (views, status, alerts, notices) = {
            let mut s = self.shared.lock().unwrap();
            (s.views.clone(), s.status.clone(), std::mem::take(&mut s.alerts), s.notices.clone())
        };
        if !alerts.is_empty() {
            let flash = self.notifier.state().cfg.flash_taskbar;
            platform::alert(flash);
            self.background_alert(flash, &alerts);
            self.banner = Some((alerts.join("   "), Instant::now()));
        }
        if self.selected.map_or(false, |id| !views.iter().any(|v| v.id == id)) {
            self.selected = None;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.selected = None;
            self.show_prices = false;
            self.notify = None;
            self.show_plan = false;
            self.show_market = false;
            self.show_clips = false;
            self.show_woe = false;
            self.show_mvp = false;
        }
        // The price alarm's own window, also while this one is hidden.
        market_ui::pricealarm_ui::alarm_window(&ctx, views.iter().map(|v| v.name.clone()).collect());
        // Hidden behind the tray icon (closed with "×"), the page is not laid out: Windows never
        // tells a hidden window that it is unseen, so eframe went on laying out and painting the
        // whole page every half second and at every tick of the reading, the market page with its
        // questions to the server too (27.10.2026). The overview over the game, the panels and a
        // picture for Telegram go on.
        if platform::window_hidden() && self.capture.is_none() && self.shared.lock().unwrap().status_request.is_none() {
            // A clip playing on a clips page stops: nobody sees it.
            self.clips_close_all();
            self.overlay_window(&ctx, &views);
            ctx.request_repaint_after(Duration::from_millis(500));
            return;
        }
        self.market_sync();
        egui::Panel::top("top").frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin { left: 14, right: 14, top: 8, bottom: 6 })).show(ui, |ui| {
            ui.horizontal(|ui| {
                // In a narrow window the buttons and the character list need the room of the title.
                // The title needs about 190 px next to the buttons on the right.
                let narrow = ui.available_width() < HEADER_RIGHT + 190.0;
                if let Some(i) = &self.icon {
                    ui.add(egui::Image::new((i.id(), Vec2::splat(22.0))));
                }
                if !narrow {
                    ui.label(RichText::new("Grindwatch").font(semi(15.0)).color(TEXT));
                }
                // The storage plan: the deadline of the next run, for the bell among the buttons.
                let next = {
                    let s = self.shared.lock().unwrap();
                    let elapsed = s.plan_at.map_or(0.0, |t| t.elapsed().as_secs_f64());
                    // The deadline and whether one inventory or several are due.
                    s.plan.first().map(|r| (r.until - elapsed, r.chars.len() == 1))
                };
                let bell_tip = match next {
                    Some((u, one)) if u <= 60.0 => {
                        if one {
                            tr!("Storage Plan: jetzt Inventar entleeren. Klicken für den Plan und die Zeiten.").to_string()
                        } else {
                            tr!("Storage Plan: jetzt Inventare entleeren. Klicken für den Plan und die Zeiten.").to_string()
                        }
                    }
                    Some((u, one)) => {
                        let t = (chrono::Local::now() + chrono::Duration::seconds(u as i64)).format("%H:%M").to_string();
                        if one {
                            trf!("Storage Plan: Inventar entleeren bis {}. Klicken für den Plan und die Zeiten.", t)
                        } else {
                            trf!("Storage Plan: Inventare entleeren bis {}. Klicken für den Plan und die Zeiten.", t)
                        }
                    }
                    None => tr!("Storage Plan: in den nächsten 24 Stunden kein Entleeren nötig. Klicken für die Zeiten.").to_string(),
                };
                let urgent = next.is_some_and(|(u, _)| u <= 900.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.language_choice(ui);
                    let current = self.selected.and_then(|id| views.iter().find(|v| v.id == id)).map_or(all_chars().to_string(), |v| shown_name(&v.name).to_string());
                    let mut sel = self.selected;
                    egui::ComboBox::from_id_salt("char")
                        .selected_text(RichText::new(current).font(reg(13.5)))
                        .width(160.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut sel, None, all_chars());
                            // The overview goes by weight and moves; the choice stays by name.
                            let mut by_name: Vec<&CharView> = views.iter().collect();
                            by_name.sort_by_key(|v| (v.name.starts_with("Name wird"), v.name.to_lowercase()));
                            for v in by_name {
                                ui.selectable_value(&mut sel, Some(v.id), shown_name(&v.name));
                            }
                        });
                    if sel != self.selected {
                        self.show_prices = false;
                        self.notify = None;
                        self.show_market = false;
                        self.show_clips = false;
                        self.show_woe = false;
                        self.show_mvp = false;
                    }
                    self.selected = sel;
                    ui.add_space(4.0);
                    // Beside "Alle Chars": the session of all characters starts over.
                    if views.is_empty() {
                        self.session_reset_ask = false;
                    } else {
                        self.session_reset_button(ui);
                    }
                    if Self::zeny_bag(ui, self.show_prices).on_hover_text(tr!("Item-Preise festlegen: eigene Verkaufspreise statt NPC-Preis")).clicked() {
                        self.show_prices = !self.show_prices;
                        self.notify = None;
                        self.show_market = false;
                        self.show_clips = false;
                        self.show_woe = false;
                        self.show_mvp = false;
                    }
                    if Self::market_button(ui, self.show_market).on_hover_text(tr!("Markt: Preise aus Verkaufsständen und Kauf-Shops")).clicked() {
                        self.show_market = !self.show_market;
                        self.show_prices = false;
                        self.notify = None;
                        self.show_clips = false;
                        self.show_woe = false;
                        self.show_mvp = false;
                    }
                    if Self::skull_button(ui, self.show_clips).clicked() {
                        self.show_clips = !self.show_clips;
                        self.show_woe = false;
                        self.show_mvp = false;
                        self.show_prices = false;
                        self.notify = None;
                        self.show_market = false;
                    }
                    if Self::woe_button(ui, self.show_woe).clicked() {
                        self.show_woe = !self.show_woe;
                        self.show_mvp = false;
                        self.show_clips = false;
                        self.show_prices = false;
                        self.notify = None;
                        self.show_market = false;
                    }
                    if Self::mvp_button(ui, self.show_mvp).clicked() {
                        self.show_mvp = !self.show_mvp;
                        self.show_woe = false;
                        self.show_clips = false;
                        self.show_prices = false;
                        self.notify = None;
                        self.show_market = false;
                    }
                    let (connected, failed, wa_connected, wa_failed) = {
                        let s = self.notifier.state();
                        (s.cfg.connected(), matches!(s.status, Status::Failed(_)), s.cfg.wa_connected(), matches!(s.wa_status, Status::Failed(_)))
                    };
                    let (dot, tip) = match (connected, failed) {
                        (true, true) => (Some(BAD), tr!("Telegram: die letzte Nachricht kam nicht an, Details hier")),
                        (true, false) => (Some(GOOD), tr!("Telegram-Benachrichtigungen (verbunden)")),
                        _ => (None, tr!("Telegram-Benachrichtigungen einrichten")),
                    };
                    // Each button its own page; the other channel's button closes it and opens its own.
                    let tg_open = self.notify == Some(Channel::Telegram);
                    if Self::telegram_button(ui, tg_open, dot).on_hover_text(tip).clicked() {
                        self.notify = if tg_open { None } else { Some(Channel::Telegram) };
                        self.show_prices = false;
                        self.show_market = false;
                        self.show_clips = false;
                        self.show_woe = false;
                        self.show_mvp = false;
                    }
                    let (dot, tip) = match (wa_connected, wa_failed) {
                        (true, true) => (Some(BAD), tr!("WhatsApp: die letzte Nachricht kam nicht an, Details hier")),
                        (true, false) => (Some(GOOD), tr!("WhatsApp-Benachrichtigungen (verbunden)")),
                        _ => (None, tr!("WhatsApp-Benachrichtigungen einrichten")),
                    };
                    let wa_open = self.notify == Some(Channel::WhatsApp);
                    if Self::whatsapp_button(ui, wa_open, dot).on_hover_text(tip).clicked() {
                        self.notify = if wa_open { None } else { Some(Channel::WhatsApp) };
                        self.show_prices = false;
                        self.show_market = false;
                        self.show_clips = false;
                        self.show_woe = false;
                        self.show_mvp = false;
                    }
                    self.overlay_button(ui);
                    // The storage plan and the update, in the same row as every other button.
                    if Self::bell_button(ui, self.show_plan, urgent).on_hover_text(bell_tip).clicked() {
                        self.show_plan = !self.show_plan;
                    }
                    self.update_button(ui);
                    // On the PC with the market server: downloads and the server, green or red.
                    self.server_lights(ui);
                });
            });
            self.session_reset_panel(ui);
            self.update_panel(ui);
            self.update_note(ui);
            if self.show_plan {
                self.plan_panel(ui);
            }
            self.overlay_panel(ui);
            if let Some((msg, t)) = &self.banner {
                if t.elapsed() < Duration::from_secs(12) {
                    ui.add_space(8.0);
                    egui::Frame::NONE.fill(Color32::from_rgba_unmultiplied(255, 107, 94, 38)).corner_radius(8).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(msg).font(reg(13.0)).color(BAD));
                    });
                }
            }
        });
        egui::Panel::bottom("bottom").frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin { left: 14, right: 14, top: 4, bottom: 6 })).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&status).font(reg(11.5)).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.update_footer(ui);
                });
            });
        });
        // The day's storage plan goes to Telegram with a picture of the overview: one frame of
        // it is captured (whatever page is open), then sent with the text.
        if self.capture.is_none() && self.shared.lock().unwrap().status_request.is_some() {
            self.capture = Some(Instant::now());
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        if let Some(since) = self.capture {
            let shot = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
            if shot.is_some() || since.elapsed() > Duration::from_secs(4) {
                let png = shot.and_then(|img| {
                    let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    grindwatch::imageops::png_bytes_rgba(img.size[0] as u32, img.size[1] as u32, &rgba).ok()
                });
                if let Some(text) = self.shared.lock().unwrap().status_request.take() {
                    self.notifier.send(Cmd::Status { text, png });
                }
                self.capture = None;
            }
            ctx.request_repaint();
        }
        let capturing = self.capture.is_some();
        self.clips_closed();
        egui::CentralPanel::no_frame().frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin { left: 14, right: 14, top: 0, bottom: 2 })).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                if capturing && !views.is_empty() {
                    self.overview(ui, &views);
                    return;
                }
                if self.show_clips {
                    self.clips_view(ui);
                    return;
                }
                if self.show_mvp {
                    self.mvp_view(ui);
                    return;
                }
                if self.show_woe {
                    self.woe_view(ui);
                    return;
                }
                if self.show_market {
                    self.market_view(ui);
                    return;
                }
                if !self.show_prices && self.notify.is_none() {
                    Self::notices(ui, &notices);
                }
                if let Some(channel) = self.notify {
                    self.notify_view(ui, &views, channel);
                } else if views.is_empty() {
                    ui.add_space(60.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(tr!("Kein Ragnarok-Client gefunden")).font(semi(16.0)).color(TEXT));
                        ui.add_space(4.0);
                        ui.label(RichText::new(tr!("Sobald ein Client läuft, erscheint er hier automatisch.")).font(reg(13.0)).color(MUTED));
                    });
                } else if self.show_prices {
                    self.prices_view(ui);
                } else if let Some(c) = self.selected.and_then(|id| views.iter().find(|v| v.id == id)).cloned() {
                    self.detail(ui, &c);
                } else {
                    self.overview(ui, &views);
                }
            });
        });
        self.overlay_window(&ctx, &views);
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// I-Farm-Everything at 18:25 on 16.10.2026: hunting in pots mode, 3.998 of 5.500, the
    /// inventory open on the potion tab with 649 Cheese and 49 Fire Converters, its SP-Pots
    /// Blue Herb (none left) and, once seen again, Cheese.
    fn farmer() -> CharView {
        CharView {
            name: "I-Farm-Everything".into(),
            autohunt: Some(true),
            pots_active: true,
            pots_on: true,
            conv_on: true,
            weight: Some((3998, 5500, 0.0)),
            weight_full: 0.68,
            weight_warn: 0.6,
            weight_soon: 0.5,
            inv_view: InvView::Potions,
            ..Default::default()
        }
    }

    #[test]
    fn the_farmers_pots_line() {
        // Before: the Cheese was taken out as loot, Blue Herbs listed only: not seen, the potions
        // not counted, the whole weight over 68 %.
        let mut c = farmer();
        c.pot_weight_gap = Some(PotWeightGap::Uncounted);
        c.weight_full_secs = Some(0.0);
        assert_eq!(pots_cell(&c, false).1, "noch nicht gesehen");
        assert_eq!(after_pots(&c).map(|a| a.0), Some("ungezählt".to_string()));
        assert_eq!(full_cell(&c).0, "voll");
        // After: the Cheese counts, 649 of them at 5 each; at the logged pace (192 an hour)
        // they last 3:23 h, and without them the inventory is at 14 %.
        let mut c = farmer();
        c.pots = Some((649, Some(192.0), 0.0));
        c.loot_weight = Some(3998 - 649 * 5);
        let (count, sub, ..) = pots_cell(&c, false);
        assert_eq!((count.as_str(), sub.as_str()), ("649", "reicht ~3:23 h"));
        let (share, of, ..) = after_pots(&c).unwrap();
        assert_eq!((share.as_str(), of.as_str()), ("14 %", "753/5.500"));
        assert_ne!(full_cell(&c).0, "voll");
        // Over the limit only by the Cheese (72,7 % with 3.245 of it): nothing is picked up
        // (none from 18:01 to 18:57), full by the potions, under 68 % once 258 are drunk.
        c.pot_weight = Some((3245.0, 192.0 * 5.0));
        c.pots_over = Some(Some((3998.0 - 5500.0 * 0.68) / (192.0 * 5.0) * 3600.0));
        assert_eq!(full_cell(&c), ("voll".to_string(), WARN));
        let tip = full_tip_plain(&c);
        assert!(tip.starts_with("Voll durch die Pots") && tip.contains("(73 %)") && tip.contains("Grenze von 68 %") && tip.contains("in etwa 16 min") && tip.contains("258 weniger") && tip.contains("wiegen 3.245"), "{tip}");
        c.pots_over = None;
        // The Blue Herbs gone and no other SP item in the whole potion tab: none left, not
        // "not seen yet".
        c.pots = Some((0, None, 0.0));
        let (count, sub, color, _) = pots_cell(&c, false);
        assert_eq!((count.as_str(), sub.as_str(), color), ("0", "alle", BAD));
        // The 49 Fire Converters: 20 minutes each, 16 h 20 min.
        c.conv = Some((49, Some(3600.0 / grindwatch::pots::CONVERTER_SECS), 0.0));
        let (count, sub, _, tip) = conv_cell(&c);
        assert_eq!((count.as_str(), sub.as_str()), ("49", "reicht ~16 h"));
        assert!(tip.contains("20 Minuten") && !tip.contains("Gelernt"), "{tip}");
        assert!(tip.contains("Rechnung: 49 Stück ÷ 3 pro Stunde = reicht 16 h 20 min."), "{tip}");
    }

    /// "Job-Level-Up in": the Job bar left over Job per hour, as the character's view, the
    /// overview and the overlay show it, and its explanation with the numbers.
    #[test]
    fn job_level_up_from_the_job_bar() {
        let mut c = farmer();
        assert_eq!(job_up_text(&c, false), None);
        assert_eq!(job_up_cell(&c), ("misst…".to_string(), MUTED));
        assert!(job_up_tip(&c).contains("Kommt nach 90 Sekunden Jagd"));
        // 180 of 421 px at +12,4 % per hour: 57,2 % left, 4:37 h, a pixel (69 s) either way.
        c.job_frac = Some(180.0 / 421.0);
        c.job_pct_per_h = Some(12.4);
        c.job_fill_px = Some((180, 421));
        c.job_eta = Some((16_618.0, 16_549.0, 16_687.0));
        assert_eq!(job_up_text(&c, false).as_deref(), Some("4:36–4:38 h"));
        assert_eq!(job_up_cell(&c), ("4:37 h".to_string(), TEXT));
        let tip = job_up_tip(&c);
        assert!(tip.contains("Rechnung: 57,2 % fehlen am Job-Balken ÷ +12,4 % Job pro Stunde = 4 h 37 min.") && tip.contains("Gefüllt sind 180 von 421 Pixeln"), "{tip}");
        // On the last pixel the job level may come any moment.
        c.job_eta = Some((60.0, 0.0, 130.0));
        assert_eq!(job_up_text(&c, false).as_deref(), Some("< 3 min"));
        assert_eq!(job_up_cell(&c).0, "< 3 min");
        // A full bar: the highest job level, no Job EXP any more.
        c.job_eta = None;
        c.job_frac = Some(1.0);
        c.job_fill_px = Some((421, 421));
        c.job_pct_per_h = Some(0.0);
        assert_eq!(job_up_cell(&c), ("–".to_string(), MUTED));
        assert!(job_up_tip(&c).contains("das höchste Job-Level"), "{}", job_up_tip(&c));
    }

    /// Every value explains its calculation with the character's own numbers.
    #[test]
    fn the_explanations_spell_out_the_calculation() {
        // The rate over a whole window, a short one at the start, and hours.
        assert_eq!(per_hour_calc("412.300 EXP", 900.0, true, "1.649.200"), "412.300 EXP in den letzten 15 Minuten × 4 = 1.649.200 pro Stunde");
        assert_eq!(per_hour_calc("40 Kills", 390.0, true, "369"), "40 Kills in den letzten 6,5 Minuten ÷ 6,5 × 60 = 369 pro Stunde");
        assert_eq!(per_hour_calc("1,2 Mio z", 8640.0, false, "500.000 z"), "1,2 Mio z in 2,4 Stunden ÷ 2,4 = 500.000 z pro Stunde");
        // EXP/h from the battle log: the lines of the last quarter of an hour, times four.
        let mut c = farmer();
        c.base_per_h = Some(1_649_200.0);
        c.rate_from_chat = true;
        c.exp_window = Some((412_300, 900.0));
        let tip = exp_tip(&c);
        assert!(tip.contains("Rechnung: 412.300 EXP in den letzten 15 Minuten × 4 = 1.649.200 pro Stunde."), "{tip}");
        // The battle log misses lines: the lines times the factor of the party's bars.
        c.sized = Some((1.25, 3));
        c.base_per_h = Some(2_061_500.0);
        let tip = exp_tip(&c);
        assert!(tip.contains("Rechnung: 412.300 EXP in den letzten 15 Minuten × 4 = 1.649.200 pro Stunde, × 1,250 = 2.061.500 pro Stunde."), "{tip}");
        assert!(tip.contains("25 % mehr EXP") && tip.contains("an den Balken der 3 Chars"), "{tip}");
        // Without lines: pixels of the bar times the EXP of a pixel, over the time.
        let mut c = farmer();
        c.base_per_h = Some(114_000.0);
        c.rate_estimated = true;
        c.bar_window = Some((4.0, 5_700.0, 720.0));
        let tip = exp_tip(&c);
        assert!(tip.contains("um 4 Pixel") && tip.contains("4 × 5.700 = 22.800 EXP") && tip.contains("22.800 EXP in 12 Minuten ÷ 12 × 60 = 114.000 pro Stunde"), "{tip}");
        // Level-up: EXP left over the pace; the learnt correction on top.
        let mut c = farmer();
        c.eta_calc = Some((883_200.0, 2_400_000.0, 1_200_000.0));
        c.eta_secs = Some(44.16 * 60.0);
        c.eta_fill = "Füllung 266/421 px".into();
        let tip = level_tip(&c);
        assert!(tip.contains("Rechnung: 883.200 fehlende EXP ÷ 1.200.000 EXP pro Stunde = 44 min.") && tip.contains("davon fehlen noch 36,8 %"), "{tip}");
        assert!(!tip.contains("Das mal"), "{tip}");
        c.eta_secs = Some(44.16 * 60.0 * 1.1);
        assert!(level_tip(&c).contains("Das mal 1,10"), "{}", level_tip(&c));
        // The Base share from the pixels of the bar.
        let mut c = farmer();
        c.base_frac = Some(266.0 / 421.0);
        c.eta_fill = "Füllung 266/421 px".into();
        c.eta_fill_px = Some((266, 421));
        assert!(base_tip(&c).contains("266 gefüllte Pixel ÷ 421 Pixel Länge des Balkens = 63,2 %"), "{}", base_tip(&c));
        // Inventory full: room to the limit over the gain per hour.
        let mut c = farmer();
        c.weight = Some((2_100, 5_500, 0.0));
        c.weight_per_h = Some((410.0, WeightSource::Live));
        c.weight_full_secs = Some((3_740.0 - 2_100.0) / 410.0 * 3600.0);
        let tip = full_tip_plain(&c);
        assert!(tip.contains("Rechnung: Grenze 3.740 (68 % von 5.500) − Gewicht jetzt 2.100 = 1.640 frei. 1.640 ÷ +410 Zunahme pro Stunde = 4 h 0 min."), "{tip}");
        // Weight share.
        assert!(weight_tip(&c).contains("Rechnung: 2.100 ÷ 5.500 = 38 %."), "{}", weight_tip(&c));
        // Kills per hour over the same window as EXP/h.
        let mut c = farmer();
        c.kills = Some(310);
        c.kills_per_h = Some(492.0);
        c.kill_window = Some((123, 900.0));
        let tip = kills_cell(&c).3;
        assert!(tip.contains("Rechnung pro Stunde: 123 Kills in den letzten 15 Minuten × 4 = 492 pro Stunde."), "{tip}");
        // Zeny per hour of the loot, and of all accounts together.
        let mut c = farmer();
        c.loot = vec![("Jellopy".into(), 30, 90)];
        c.zeny_per_h = Some(181_200.0);
        c.zeny_window = Some((45_300, 900.0));
        c.state = ClientState::Live;
        let tip = zeny_tip(&c);
        assert!(tip.contains("Rechnung: 45.300 z Loot in den letzten 15 Minuten × 4 = 181.200 z pro Stunde."), "{tip}");
        let mut b = c.clone();
        b.name = "Zweiter".into();
        b.zeny_per_h = Some(50_000.0);
        let tip = zeny_rate_all_tip(&[c, b]);
        assert!(tip.contains("Rechnung: 181,2k z I-Farm-Everything + 50,0k z Zweiter = 231,2k z."), "{tip}");
    }
}
