//! Price alarms: the player names items he would buy and up to which price; as soon as any
//! tracker reads such a price on the market, a sound plays and a small window names the merchant,
//! the price and the place, with the /navi command to copy.
//!
//! The market server tells the tracker (no timer): the tracker holds one request
//! (`POST /api/v1/alarm/wait`, like the update line) with its alarms, and the server answers it
//! when a matching price is stored. The first request after a start or a change of the alarms
//! (no `since`) is answered at once with the matching stores of the last hour. Alarms, the sound
//! switch and what was reported already are kept in `preisalarme.json`.

use crate::market::{self, Offer};
use crate::market_net;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

pub const PATH: &str = "/api/v1/alarm/wait";
pub const FILE: &str = "preisalarme.json";
/// Alarms a tracker may have (the server takes no more).
pub const MAX_ALARMS: usize = 50;
/// The stores named in one answer, and waiting in the window, at most.
pub const MAX_HITS: usize = 20;
/// How far back the first request looks, and how old a price may be to sound an alarm.
pub const RECENT_SECS: i64 = 3600;
/// The same store's same offer is not reported again for this long.
const QUIET_SECS: i64 = 12 * 3600;

/// One wish: the item (as the market names it) up to this price per piece.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alarm {
    pub item: String,
    pub max_price: u64,
    #[serde(default = "yes")]
    pub on: bool,
}

fn yes() -> bool {
    true
}

/// What the server is asked.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ask {
    pub install: String,
    pub alarms: Vec<Alarm>,
    /// The mark of the last answer; none: answer at once with what was seen lately.
    #[serde(default)]
    pub since: Option<i64>,
}

/// Its answer: the mark for the next request and the matching stores, newest first.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Answer {
    pub next: i64,
    #[serde(default)]
    pub hits: Vec<Offer>,
}

/// Whether a vending store's `price` for `item` is what `alarm` waits for. An alarm without a
/// refine takes the item at every refine; "+7 Blade" only the +7 one.
pub fn matches(alarm: &Alarm, item: &str, price: u64) -> bool {
    if !alarm.on || price > alarm.max_price {
        return false;
    }
    let same = |a: &str, b: &str| a.trim().to_lowercase() == b.trim().to_lowercase();
    if same(&alarm.item, item) {
        return true;
    }
    market::split_refine(&alarm.item).0.is_none() && same(&alarm.item, market::split_refine(item).1)
}

/// A price as a player types it: "5000", "5.000", "5 000", "5k", "1,5m", "1.5kk", "2 mio".
/// `None` for anything else, and for 0.
pub fn parse_price(text: &str) -> Option<u64> {
    let t: String = text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    let t = t.strip_suffix('z').unwrap_or(&t);
    let (number, factor) = [("mio", 1_000_000u64), ("kk", 1_000_000), ("m", 1_000_000), ("k", 1_000)]
        .iter()
        .find_map(|(s, f)| t.strip_suffix(s).map(|n| (n, *f)))
        .unwrap_or((t, 1));
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') {
        return None;
    }
    let value = if factor == 1 {
        // Without a unit every dot and comma separates thousands: all groups but the first have
        // three digits.
        let mut groups = number.split(['.', ',']);
        let first = groups.next()?;
        if first.is_empty() || groups.clone().any(|g| g.len() != 3) {
            return None;
        }
        number.chars().filter(char::is_ascii_digit).collect::<String>().parse::<u64>().ok()?
    } else {
        // With a unit they are the decimal mark: "1,5m".
        let v: f64 = number.replace(',', ".").parse().ok()?;
        (v * factor as f64).round() as u64
    };
    (1..=market::MAX_PRICE).contains(&value).then_some(value)
}

/// A store to show in the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub id: u64,
    pub offer: Offer,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    alarms: Vec<Alarm>,
    #[serde(default = "yes")]
    sound: bool,
    /// Offers reported (`offer_key`) and when (Unix seconds).
    #[serde(default)]
    reported: Vec<(String, i64)>,
}

struct State {
    kept: Kept,
    path: Option<PathBuf>,
    hits: Vec<Hit>,
    next_id: u64,
    /// The characters of this tracker: their own stores sound no alarm.
    own: Vec<String>,
    /// Raised with every change of the alarms: an older listener ends.
    round: u64,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(State { kept: Kept { sound: true, ..Default::default() }, path: None, hits: Vec::new(), next_id: 0, own: Vec::new(), round: 0, wake: None }))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

static CHANGED: Condvar = Condvar::new();

/// Reads the alarms of this PC and starts listening; `wake` draws the window again. Once.
pub fn start(dir: &Path, wake: impl Fn() + Send + Sync + 'static) {
    {
        let mut s = state();
        if s.path.is_some() {
            return;
        }
        let path = dir.join(FILE);
        if let Some(kept) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Kept>(&t).ok()) {
            s.kept = kept;
        }
        s.path = Some(path);
        s.wake = Some(Arc::new(wake));
    }
    listen();
}

fn save(s: &State) {
    let Some(path) = s.path.clone() else { return };
    let Ok(text) = serde_json::to_string_pretty(&s.kept) else { return };
    crate::writer::later("preisalarme", move || {
        let _ = std::fs::write(path, text);
    });
}

pub fn alarms() -> Vec<Alarm> {
    state().kept.alarms.clone()
}

pub fn sound_on() -> bool {
    let s = state();
    s.kept.sound && s.kept.alarms.iter().any(|a| a.on)
}

pub fn sound_wanted() -> bool {
    state().kept.sound
}

pub fn set_sound(on: bool) {
    let mut s = state();
    s.kept.sound = on;
    save(&s);
}

/// Adds an alarm, or changes the price of the item's. False: the list is full.
pub fn set(item: &str, max_price: u64) -> bool {
    let item = item.trim();
    if item.is_empty() || max_price == 0 {
        return false;
    }
    let mut list = alarms();
    let room = list.len() < MAX_ALARMS;
    match list.iter_mut().find(|a| a.item.eq_ignore_ascii_case(item)) {
        Some(a) => (a.max_price, a.on) = (max_price, true),
        None if room => list.push(Alarm { item: item.to_string(), max_price, on: true }),
        None => return false,
    }
    change(list);
    true
}

/// The new list of alarms: kept, the hits of alarms gone are closed, and the server is asked
/// anew.
pub fn change(list: Vec<Alarm>) {
    {
        let mut s = state();
        s.kept.alarms = list;
        let alarms = s.kept.alarms.clone();
        s.hits.retain(|h| alarms.iter().any(|a| matches(a, &h.offer.item, h.offer.price)));
        // A raised price shall report what it did not before; what was reported stays quiet.
        save(&s);
    }
    listen();
}

/// The stores waiting in the window, newest first.
pub fn pending() -> Vec<Hit> {
    state().hits.clone()
}

pub fn dismiss(id: u64) {
    state().hits.retain(|h| h.id != id);
}

pub fn dismiss_all() {
    state().hits.clear();
}

pub fn set_own_names(names: Vec<String>) {
    state().own = names;
}

fn offer_key(o: &Offer) -> String {
    let who = if o.merchant.is_empty() { &o.shop } else { &o.merchant };
    format!("{}|{}|{}|{}|{}|{}", o.item, o.price, who, o.map, o.cards.join("+"), o.affixes.join("+")).to_lowercase()
}

/// Takes an answer's stores: those an alarm waits for, not of an own character and not reported
/// lately, go into the window; one sound for them.
fn deliver(offers: Vec<Offer>) {
    let now = chrono::Utc::now().timestamp();
    let (new, wake) = {
        let mut s = state();
        s.kept.reported.retain(|r| now - r.1 < QUIET_SECS);
        let mut new: Vec<Offer> = Vec::new();
        for o in offers {
            let wanted = s.kept.alarms.iter().any(|a| matches(a, &o.item, o.price));
            let own = !o.merchant.is_empty() && s.own.iter().any(|n| crate::names::same_name(n, &o.merchant));
            let key = offer_key(&o);
            if !wanted || own || s.kept.reported.iter().any(|r| r.0 == key) {
                continue;
            }
            s.kept.reported.push((key, now));
            new.push(o);
        }
        if new.is_empty() {
            return;
        }
        // Oldest first, so the newest ends up on top.
        for o in new.iter().rev() {
            s.next_id += 1;
            let id = s.next_id;
            s.hits.insert(0, Hit { id, offer: o.clone() });
        }
        s.hits.truncate(MAX_HITS);
        save(&s);
        (new, s.wake.clone())
    };
    let first = &new[0];
    crate::sound::play(crate::sound::Sound::PriceAlarm, "", &format!("{} für {} z ({} Treffer)", first.item, first.price, new.len()));
    if let Some(w) = wake {
        w();
    }
}

/// One request to the market server at `url`, held by it up to `update::LINE_HOLD`.
pub fn ask(url: &str, ask: &Ask) -> Result<Answer, Option<u16>> {
    let body = serde_json::to_vec(ask).map_err(|_| None)?;
    let reply = market_net::post_json(&format!("{url}{PATH}"), &[], &body, crate::update::LINE_HOLD + Duration::from_secs(15)).map_err(|_| None)?;
    if reply.status != 200 {
        return Err(Some(reply.status));
    }
    serde_json::from_str(&reply.body).map_err(|_| None)
}

fn server() -> Option<(String, String)> {
    let st = market::state()?;
    let own = match &st.server {
        market::ServerStatus::Running { addr, .. } => addr.parse().ok(),
        _ => None,
    };
    let url = market::server_url(&st.cfg, own)?;
    Some((url, st.cfg.install_id.clone()))
}

/// Waits `wait`, or less when the alarms change. True while `round` is still the current one.
fn rest(round: u64, wait: Duration) -> bool {
    let until = Instant::now() + wait;
    let mut s = state();
    while s.round == round {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        s = CHANGED.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    false
}

/// A new listener for the alarms as they are now; the one before ends (a request it still holds
/// is left to run out, its answer unused). Nothing without an alarm switched on.
fn listen() {
    let round = {
        let mut s = state();
        s.round += 1;
        CHANGED.notify_all();
        if s.path.is_none() || !s.kept.alarms.iter().any(|a| a.on) {
            return;
        }
        s.round
    };
    let _ = std::thread::Builder::new().name("preisalarm".into()).spawn(move || {
        let mut since = None;
        let mut failed = Duration::from_secs(5);
        while state().round == round {
            let Some((url, install)) = server() else {
                rest(round, Duration::from_secs(5));
                continue;
            };
            let alarms: Vec<Alarm> = alarms().into_iter().filter(|a| a.on).collect();
            let asked = Instant::now();
            let answer = ask(&url, &Ask { install, alarms, since });
            if state().round != round {
                return;
            }
            match answer {
                Ok(a) => {
                    // An answer without news well before the hold ran out: not asked again at
                    // once over and over.
                    let hasty = since.is_some() && a.hits.is_empty() && asked.elapsed() < Duration::from_secs(1);
                    since = Some(a.next);
                    failed = Duration::from_secs(5);
                    deliver(a.hits);
                    if hasty {
                        rest(round, Duration::from_secs(5));
                    }
                }
                // A server that does not know the alarms yet.
                Err(Some(404 | 405)) => {
                    rest(round, Duration::from_secs(600));
                }
                Err(_) => {
                    rest(round, failed);
                    failed = (failed * 2).min(Duration::from_secs(120));
                }
            }
        }
    });
}

/// The alarm's sound: a coin, two short high notes, the second ringing, played twice.
pub fn chime() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(make_chime)
}

fn make_chime() -> Vec<u8> {
    const RATE: u32 = 22_050;
    let tau = std::f32::consts::TAU;
    let n = (1.3 * RATE as f32) as usize;
    let mut s = vec![0.0f32; n];
    // Start, pitch, length, decay.
    for (start, f, len, decay) in [(0.0, 1975.53, 0.09, 8.0), (0.08, 2637.02, 0.45, 9.0), (0.6, 1975.53, 0.09, 8.0), (0.68, 2637.02, 0.55, 7.0f32)] {
        let at = (start * RATE as f32) as usize;
        for j in 0..(len * RATE as f32) as usize {
            let Some(v) = s.get_mut(at + j) else { break };
            let t = j as f32 / RATE as f32;
            let env = (t / 0.003).min(1.0) * (-t * decay).exp() * (1.0 - t / len);
            // A third partial gives it the metal of a coin.
            *v += 0.45 * env * ((tau * f * t).sin() + 0.3 * (tau * 3.0 * f * t).sin());
        }
    }
    let data = (2 * n) as u32;
    let mut wav = Vec::with_capacity(44 + 2 * n);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for v in s {
        wav.extend_from_slice(&((v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alarm(item: &str, max_price: u64) -> Alarm {
        Alarm { item: item.into(), max_price, on: true }
    }

    #[test]
    fn an_alarm_takes_its_item_up_to_its_price() {
        let a = alarm("Elunium", 5_000);
        assert!(matches(&a, "Elunium", 5_000) && matches(&a, "elunium", 1));
        assert!(!matches(&a, "Elunium", 5_001) && !matches(&a, "Rough Elunium", 10) && !matches(&a, "Enriched Elunium", 10));
        assert!(!matches(&Alarm { on: false, ..a }, "Elunium", 10));
        // Without a refine every refine of the item, with one only that.
        assert!(matches(&alarm("Blade", 100), "+7 Blade", 100));
        assert!(matches(&alarm("+7 Blade", 100), "+7 Blade", 100));
        assert!(!matches(&alarm("+7 Blade", 100), "Blade", 100) && !matches(&alarm("+7 Blade", 100), "+8 Blade", 100));
    }

    #[test]
    fn prices_as_typed() {
        for (t, v) in [("5000", 5_000), ("5.000", 5_000), ("5 000", 5_000), ("1.250.000", 1_250_000), ("5k", 5_000), ("1,5m", 1_500_000), ("1.5kk", 1_500_000), ("2 Mio", 2_000_000), ("300000z", 300_000)] {
            assert_eq!(parse_price(t), Some(v), "{t}");
        }
        for t in ["", "0", "abc", "5.0", "1,5", "-5", "k", "5x"] {
            assert_eq!(parse_price(t), None, "{t}");
        }
    }
}
