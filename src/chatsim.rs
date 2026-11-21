//! Simulated hunts through the chat windows, the line memory and the bar comparison as the engine
//! drives them: a party's EXP lines in a battle log of four lines, read every tick, the bar
//! read in whole pixels; solo hunts of one monster, whose repeated kills only the deaths the
//! kill thread sees show; and the OCR load of nine clients.

use crate::chatbox::{line_slots, READ_SLOTS};
use crate::character::{vote, CharRuntime};
use crate::chatwins::{ChatWins, Rect, SCALES};
use crate::exptable::{default_base_table, need};
use crate::expratio::LineShare;
use crate::hunt::HuntConfig;
use crate::imageops::OCR_PAD;
use crate::parser::{ExpParser, ParserConfig};
use std::collections::{HashMap, VecDeque};

const TICK: f64 = 0.75;
/// The battle log in a window of its own as on the user's clients, but four lines tall; the chat.
const LOG4: Rect = (16, 1036, 286, 62);
const LOG: Rect = (16, 1036, 286, 77);
const CHAT: Rect = (4, 1165, 580, 251);
/// Base EXP per kill on the user's party map (even share: the same value for every member).
const PARTY_KILLS: [u64; 4] = [5970, 5917, 6044, 5885];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Events of a Poisson process with `mean` per draw.
    fn poisson(&mut self, mean: f64) -> u32 {
        let (limit, mut p, mut n) = ((-mean).exp(), 1.0, 0);
        loop {
            p *= self.next();
            if p <= limit {
                return n;
            }
            n += 1;
        }
    }
}

/// What the game shows in each window: all its lines so far, the window shows its last ones.
#[derive(Default)]
struct Screen {
    lines: HashMap<Rect, Vec<String>>,
}

impl Screen {
    fn push(&mut self, r: Rect, l: String) {
        self.lines.entry(r).or_default().push(l);
    }

    fn kill(&mut self, r: Rect, b: u64) {
        self.push(r, format!("{b}' EXP received"));
        self.push(r, format!("'{}' Job EXP received", b * 19 / 100));
    }

    fn shown(&self, r: Rect, slots: u32) -> Vec<String> {
        let n = line_slots(r.3).min(slots as usize);
        let all = self.lines.get(&r).map_or(&[][..], |v| &v[..]);
        let mut v: Vec<String> = all[all.len().saturating_sub(n)..].to_vec();
        v.resize(n, String::new());
        v
    }
}

fn hash(lines: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    lines.hash(&mut h);
    h.finish()
}

/// Windows OCR time of one chat read in ms, from the user's `perf.csv`: the whole chat (580 x
/// 251, scales 3, 4, 2 in turn) took 48 ms a read, the header (640 x 48 at scale 3) 15 ms; that is
/// about 4 ms plus 29 ms per million pixels of OCR input.
fn ocr_ms(w: u32, slots: u32, h: u32, scale: u32) -> f64 {
    let rows = if line_slots(h) as u32 <= slots { h } else { slots * 15 + 5 };
    let mut s = scale;
    while s > 1 && (w * s > 2600 || rows * s > 2600) {
        s -= 1;
    }
    let pad = 2 * OCR_PAD * s;
    4.0 + 29.0 * ((w * s + pad) as f64 * (rows * s + pad) as f64) / 1e6
}

/// The party hunts on: kills by anyone in it arrive as a Poisson process of `per_s`, the same
/// monster again with chance `same`; the character's battle log is `log`, its bar 421 px long.
/// Returns the relative errors of the EXP/h shown (lines over the last 15 minutes, times the
/// bar's factor), taken every minute from `check_from` on, and the factor at the end.
fn party_hunt(seed: u64, log: Rect, per_s: f64, same: f64, level0: u32, frac0: f64, hours: f64, check_from: f64) -> (Vec<f64>, f64) {
    let parser = ExpParser::new(&ParserConfig::default()).unwrap();
    let table = default_base_table();
    let mut rng = Rng(seed);
    let mut screen = Screen::default();
    for b in [100, 200, 300] {
        screen.kill(log, b);
    }
    let mut cw = ChatWins::default();
    let mut rt = CharRuntime::default();
    let mut share = LineShare::default();
    let (mut level, mut true_level, mut frac) = (level0, level0, frac0);
    let (mut now, mut mob, mut next_scan, mut next_check) = (0.0, 0usize, 0.0, check_from);
    let mut truth: VecDeque<(f64, u64)> = VecDeque::new();
    let mut gains: VecDeque<(f64, u64)> = VecDeque::new();
    let (mut counted, mut errs, mut factor) = (0u64, Vec::new(), 1.0);
    let len = 421u32;
    while now < hours * 3600.0 {
        now += TICK;
        for _ in 0..rng.poisson(per_s * TICK) {
            if rng.next() >= same {
                mob = (mob + 1 + (rng.next() * 3.0) as usize) % PARTY_KILLS.len();
            }
            let b = PARTY_KILLS[mob];
            screen.kill(log, b);
            truth.push_back((now, b));
            frac += b as f64 / need(&table, true_level).unwrap() as f64;
            if frac >= 1.0 {
                frac -= 1.0;
                frac *= need(&table, true_level).unwrap() as f64 / need(&table, true_level + 1).unwrap() as f64;
                true_level += 1;
            }
        }
        if now >= next_scan {
            cw.scan(now, &[log], |_| None);
            next_scan = now + 6.75;
        }
        for i in cw.due(now) {
            let plan = cw.plan(i, now);
            let lines = screen.shown(plan.rect, plan.slots);
            if cw.want_ocr(i, hash(&lines), now).is_some() {
                cw.take(i, now, lines, &parser);
            }
        }
        let tick = cw.settle(now);
        let (raw, out) = tick.exp.map_or((None, None), |(r, o)| (Some(r), Some(o)));
        let bar = (frac * len as f64).floor() / len as f64;
        let before = rt.bar.gained;
        rt.tick_chat(now, raw.as_deref().zip(out), Some((bar, len)), &parser, &table, 300.0, &mut level, &HuntConfig::default());
        // The header shows the level a few seconds after a level-up.
        level = true_level;
        if rt.bar.gained > before {
            share.sample(now, rt.session.base as f64, rt.bar.gained);
        }
        if rt.session.base > counted {
            gains.push_back((now, rt.session.base - counted));
            counted = rt.session.base;
        }
        let px = need(&table, level).unwrap() as f64 / len as f64;
        factor = share.share(px).map_or(1.0, |s| s.factor(3.0));
        if now >= next_check {
            next_check += 60.0;
            let window = |v: &VecDeque<(f64, u64)>| v.iter().filter(|g| g.0 >= now - 900.0).map(|g| g.1).sum::<u64>() as f64 / 900.0 * 3600.0;
            let (shown, real) = (window(&gains) * factor, window(&truth));
            errs.push(shown / real - 1.0);
        }
    }
    (errs, factor)
}

fn summary(errs: &[f64]) -> (f64, f64) {
    let mean = errs.iter().map(|e| e.abs()).sum::<f64>() / errs.len() as f64;
    let max = errs.iter().fold(0.0f64, |m, e| m.max(e.abs()));
    (mean, max)
}

#[test]
fn a_four_line_log_in_a_party_gets_its_rate_from_the_bar() {
    // The user's party at level 66: a kill every 1.9 s, the same monster again in two of five
    // kills; one bar pixel is 780,000 EXP (four minutes). Without the bar the lines show about
    // three quarters; with it the rate is right within a few percent once the bar moved enough.
    // (Since 1.3.301 a reading that fits nothing of the picture before is read again at once,
    // and fewer lines are lost: the factor came down from a little over 1.3 to about 1.3.)
    for seed in [0x9e37_79b9_7f4a_7c15u64, 0x2545_f491_4f6c_dd1d, 0x1405_7b7e_f767_814f] {
        let (errs, factor) = party_hunt(seed, LOG4, 0.53, 0.4, 66, 0.1, 3.0, 5400.0);
        let (mean, max) = summary(&errs);
        eprintln!("Lv 66, 4 Zeilen: Faktor {factor:.2}, Abweichung im Mittel {:.1} %, höchstens {:.1} %", mean * 100.0, max * 100.0);
        assert!(factor > 1.2, "{factor}");
        assert!(mean < 0.05, "{errs:?}");
        assert!(max < 0.12, "{errs:?}");
    }
    // Level 56 with a level-up on the way (the bar fills 25 px in ten minutes).
    let (errs, factor) = party_hunt(7, LOG4, 0.53, 0.4, 56, 0.6, 2.0, 1800.0);
    let (mean, max) = summary(&errs);
    eprintln!("Lv 56 mit Level-Up: Faktor {factor:.2}, Abweichung im Mittel {:.1} %, höchstens {:.1} %", mean * 100.0, max * 100.0);
    assert!(mean < 0.05 && max < 0.12, "{errs:?}");
}

#[test]
fn a_log_that_keeps_up_needs_no_bar() {
    // A slow solo hunt: every line is read, the factor stays 1.
    let (errs, factor) = party_hunt(11, LOG, 0.12, 0.0, 56, 0.2, 2.0, 1800.0);
    let (mean, _) = summary(&errs);
    assert_eq!(factor, 1.0);
    assert!(mean < 0.03, "{errs:?}");
}

/// Nine clients as on the user's PC, a quarter of an hour: six in a party with the battle log in
/// a window of its own (five lines) and the chat beside it (party buffs every few seconds, a
/// pickup now and then), three alone with one chat window that shows everything. The engine's
/// loop: one tick every 0.75 s with `OCR_PER_TICK` OCR reads, the clients in turn, a header read
/// every 6 s per client, a full scan of one client per tick. Returns (chat OCR ms per second,
/// chat OCR reads per second, EXP lines counted of all).
fn nine_clients(ocr_per_tick: u32) -> (f64, f64, f64) {
    let parser = ExpParser::new(&ParserConfig::default()).unwrap();
    let mut rng = Rng(0xdead_beef_cafe_f00d);
    let mut screens: Vec<Screen> = (0..9).map(|_| Screen::default()).collect();
    let rects = |k: usize| if k < 6 { vec![LOG, CHAT] } else { vec![CHAT] };
    for (k, s) in screens.iter_mut().enumerate() {
        for j in 0..16 {
            s.push(CHAT, format!("Welcome to Ragnarok Zero {j}"));
        }
        if k < 6 {
            s.kill(LOG, 100);
        }
    }
    let mut cws: Vec<ChatWins> = (0..9).map(|_| ChatWins::default()).collect();
    let (mut now, mut ms, mut reads, mut mob) = (0.0, 0.0, 0u64, 0usize);
    let (mut next_header, mut scan_turn, mut next_scan) = (vec![0.0; 9], 0usize, vec![0.0; 9]);
    let (mut shown_lines, mut counted) = (0u64, 0u64);
    let secs = 900.0;
    while now < secs {
        now += TICK;
        // The party's kills reach all six battle logs; buffs and pickups each chat of its own.
        for _ in 0..rng.poisson(0.53 * TICK) {
            if rng.next() >= 0.4 {
                mob = (mob + 1 + (rng.next() * 3.0) as usize) % PARTY_KILLS.len();
            }
            for s in &mut screens[..6] {
                s.kill(LOG, PARTY_KILLS[mob]);
            }
            shown_lines += 6 * 2;
        }
        for (k, s) in screens.iter_mut().enumerate() {
            if k < 6 && rng.next() < TICK / 3.0 {
                s.push(CHAT, format!("[Goldpiggies]SP Recovery Speed has increased. {now}"));
            }
            if rng.next() < TICK / 25.0 {
                s.push(CHAT, "You got Coal (1).".to_string());
            }
            if k >= 6 && rng.next() < TICK / 6.0 {
                s.kill(CHAT, 2099 + k as u64);
                shown_lines += 2;
            }
        }
        let mut left = ocr_per_tick;
        // One full scan per tick, every client at most every 4 s.
        for _ in 0..9 {
            scan_turn = (scan_turn + 1) % 9;
            if now >= next_scan[scan_turn] {
                cws[scan_turn].scan(now, &rects(scan_turn), |_| None);
                next_scan[scan_turn] = now + 4.0;
                break;
            }
        }
        let start = (now / TICK) as usize % 9;
        for k in (0..9).map(|j| (j + start) % 9) {
            if now >= next_header[k] && left > 0 {
                left -= 1;
                next_header[k] = now + 6.0;
            }
            for i in cws[k].due(now) {
                if left == 0 {
                    break;
                }
                let plan = cws[k].plan(i, now);
                let lines = screens[k].shown(plan.rect, plan.slots);
                if let Some(scale) = cws[k].want_ocr(i, hash(&lines), now) {
                    left -= 1;
                    reads += 1;
                    ms += ocr_ms(plan.w, plan.slots, plan.rect.3, scale);

                    cws[k].take(i, now, lines, &parser);
                }
            }
            let t = cws[k].settle(now);
            counted += t.exp.map_or(0, |(_, out)| out.finalized.iter().filter(|f| vote(&parser, &f.readings).is_some()).count() as u64);
        }
    }
    (ms / secs, reads as f64 / secs, counted as f64 / shown_lines as f64)
}

/// A character alone on its map, killing one monster after the other, and what its battle log
/// shows (`solo_hunt`).
struct Solo<'a> {
    win: Rect,
    /// What the window shows when the tracker starts.
    pre: &'a [&'a str],
    kills: usize,
    /// Base and job EXP of kill `k`.
    mob: &'a dyn Fn(usize, &mut Rng) -> (u64, u64),
    /// The pickup line after kill `k`, if any.
    loot: &'a dyn Fn(usize, &mut Rng) -> Option<String>,
    /// Share of the monsters that die from their first hit: they never show an HP bar, so the
    /// kill thread does not see them die either.
    one_hit: f64,
    /// Share of the deaths the kill thread misses (the dying bar covered).
    unseen: f64,
    /// Share of the fights that end without a kill: the monster is hit and left alive (it
    /// shows a bar, but does not die).
    left_alive: f64,
    /// Share of the kills followed by a monster dying nearby that gives the character no EXP
    /// (another player's kill it had hit too): a death without lines.
    foreign: f64,
    /// Longest fight, from the first hit to the kill, in seconds.
    fight: f64,
    /// Seconds standing still after the last kill (nothing changes on screen).
    afk: f64,
    /// Share of the lines the OCR misreads in a read (`ocr`), and of those it reads garbled
    /// (`garble`).
    misread: f64,
    garbled: f64,
    /// Seconds between two moments something passes over the window (a damage number): the
    /// picture changes without new lines, and that read garbles one of the newest three lines.
    overlay: Option<f64>,
    /// From this kill on the battle log shows no more lines (EXP messages switched off, the
    /// chat scrolled up), and the monsters killed give `frozen_exp` base EXP each.
    frozen_from: Option<usize>,
    frozen_exp: u64,
}

impl<'a> Solo<'a> {
    fn new(win: Rect, pre: &'a [&'a str], mob: &'a dyn Fn(usize, &mut Rng) -> (u64, u64), loot: &'a dyn Fn(usize, &mut Rng) -> Option<String>) -> Self {
        Self {
            win,
            pre,
            kills: 150,
            mob,
            loot,
            one_hit: 0.0,
            unseen: 0.0,
            left_alive: 0.0,
            foreign: 0.0,
            fight: 3.5,
            afk: 0.0,
            misread: 0.0,
            garbled: 0.0,
            overlay: None,
            frozen_from: None,
            frozen_exp: 0,
        }
    }
}

/// What a solo hunt counted: base EXP the game gave, base EXP counted (of it estimated), and
/// base EXP counted half a minute after the last kill.
#[derive(Debug)]
struct Counted {
    truth: u64,
    counted: u64,
    estimated: u64,
    after_kills: u64,
}

impl Counted {
    fn pct(&self) -> f64 {
        self.counted as f64 * 100.0 / self.truth as f64
    }

    fn est_pct(&self) -> f64 {
        self.estimated as f64 * 100.0 / self.truth as f64
    }
}

/// Line `l` read with something over it or cut off: its first seven characters, a word lost,
/// foreign text (a tooltip), only its digits. Nothing a slip of a letter or digit makes of it.
fn garble(rng: &mut Rng, l: &str) -> String {
    match (rng.next() * 4.0) as u32 {
        0 => l.chars().take(7).collect(),
        1 => l.replacen("EXP ", "", 1).replacen("got ", "", 1),
        2 => "Weight 10 / Price 2,000z".to_string(),
        _ => l.chars().filter(char::is_ascii_digit).collect(),
    }
}

/// How the OCR reads line `l`, wrong with chance `share`: missed, with stray text before it, a
/// letter or one digit off; garbled (`garble`) with chance `garbled`. The picture's fingerprint
/// is taken before the OCR and stays the same.
fn ocr(rng: &mut Rng, l: &str, share: f64, garbled: f64) -> String {
    if l.is_empty() {
        return String::new();
    }
    if garbled > 0.0 && rng.next() < garbled {
        return garble(rng, l);
    }
    if rng.next() >= share {
        return l.to_string();
    }
    match (rng.next() * 4.0) as u32 {
        0 => String::new(),
        1 => format!("Y {l}"),
        2 => l.replacen("received", "recieved", 1),
        _ => {
            let mut c: Vec<char> = l.chars().collect();
            if let Some(i) = c.iter().position(char::is_ascii_digit) {
                c[i] = if c[i] == '9' { '0' } else { (c[i] as u8 + 1) as char };
            }
            c.into_iter().collect()
        }
    }
}

/// Simulates a solo hunt through the engine's loop as `party_hunt` does, with the kill thread's
/// count of monsters seen dying handed to the chat windows every tick. A fight starts 0.5 to 3 s
/// after the last kill; the monster's EXP lines come when it dies, the kill thread sees it dying
/// from a moment before that to 1.5 s after, a pickup comes 0.3 to 1.5 s after the lines.
fn solo_hunt(seed: u64, h: &Solo) -> Counted {
    let parser = ExpParser::new(&ParserConfig::default()).unwrap();
    let table = default_base_table();
    let mut rng = Rng(seed);
    // (time, what, kill): 0 it is seen dying, 1 it dies (its lines), 2 its pickup.
    let mut events: Vec<(f64, u8, usize)> = Vec::new();
    let mut kills: Vec<(u64, u64, Option<String>)> = Vec::new();
    let mut t = 5.0;
    for k in 0..h.kills {
        if rng.next() < h.left_alive {
            // Hit, then left alone: a fight's time, no death.
            t += 0.5 + 2.5 * rng.next() + (h.fight - 0.5) * rng.next();
        }
        let start = t + 0.5 + 2.5 * rng.next();
        let dies = start + 0.5 + (h.fight - 0.5) * rng.next();
        let (base, job) = match h.frozen_from {
            Some(f) if k >= f => (h.frozen_exp, h.frozen_exp / 5),
            _ => (h.mob)(k, &mut rng),
        };
        let loot = (h.loot)(k, &mut rng);
        if rng.next() >= h.one_hit && rng.next() >= h.unseen {
            events.push((dies - 0.2 + 1.7 * rng.next(), 0, k));
        }
        events.push((dies, 1, k));
        if loot.is_some() {
            events.push((dies + 0.3 + 1.2 * rng.next(), 2, k));
        }
        if rng.next() < h.foreign {
            events.push((dies + 0.5 + 2.0 * rng.next(), 0, usize::MAX));
        }
        kills.push((base, job, loot));
        t = dies;
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut screen = Screen::default();
    for l in h.pre {
        screen.push(h.win, l.to_string());
    }
    let mut cw = ChatWins::default();
    let mut rt = CharRuntime::default();
    let (mut level, mut frac, len) = (60u32, 0.2f64, 421u32);
    let (mut now, mut next_scan, mut ev, mut died, mut truth, mut after_kills) = (0.0, 0.0, 0usize, 0u64, 0u64, None);
    let mut next_overlay = h.overlay.map(|e| e * rng.next());
    let mut salt = 0u64;
    while now < t + 30.0 + h.afk {
        now += TICK;
        while ev < events.len() && events[ev].0 <= now {
            let (_, what, k) = events[ev];
            match what {
                0 => died += 1,
                1 => {
                    let (base, job, _) = &kills[k];
                    if h.frozen_from.map_or(true, |f| k < f) {
                        screen.push(h.win, format!("{base}' EXP received"));
                        screen.push(h.win, format!("'{job}' Job EXP received"));
                    }
                    truth += base;
                    frac += *base as f64 / need(&table, 60).unwrap() as f64;
                }
                _ if h.frozen_from.map_or(true, |f| k < f) => screen.push(h.win, kills[k].2.clone().unwrap()),
                _ => {}
            }
            ev += 1;
        }
        if now >= next_scan {
            cw.scan(now, &[h.win], |_| None);
            next_scan = now + 6.75;
        }
        let overlay = next_overlay.is_some_and(|o| now >= o);
        if overlay {
            next_overlay = h.overlay.map(|e| now + e * (0.5 + rng.next()));
            salt += 1;
        }
        cw.mob_kills(now, Some(died));
        for i in cw.due(now) {
            let plan = cw.plan(i, now);
            let lines = screen.shown(plan.rect, plan.slots);
            let fp = if overlay { hash(&lines) ^ salt.wrapping_mul(0x9e37_79b9_7f4a_7c15) } else { hash(&lines) };
            if cw.want_ocr(i, fp, now).is_some() {
                let mut read: Vec<String> = lines.iter().map(|l| ocr(&mut rng, l, h.misread, h.garbled)).collect();
                let filled = lines.iter().filter(|l| !l.is_empty()).count();
                if overlay && filled > 0 {
                    let k = filled - 1 - ((rng.next() * 3.0) as usize).min(filled - 1);
                    read[k] = garble(&mut rng, &lines[k]);
                }
                cw.take(i, now, read, &parser);
            }
        }
        let tick = cw.settle(now);
        let (raw, out) = tick.exp.map_or((None, None), |(r, o)| (Some(r), Some(o)));
        let bar = (frac * len as f64).floor() / len as f64;
        rt.tick_chat(now, raw.as_deref().zip(out), Some((bar, len)), &parser, &table, 300.0, &mut level, &HuntConfig::default());
        if now >= t + 30.0 {
            after_kills.get_or_insert(rt.session.base);
        }
    }
    Counted { truth, counted: rt.session.base, estimated: rt.session.est_base, after_kills: after_kills.unwrap_or(rt.session.base) }
}

/// The battle log in a window of its own (five lines) with older kills and a pickup in it; the
/// chat (sixteen lines) after login; the chat empty at login.
const LOG_PRE: [&str; 5] = ["5970' EXP received", "'1134' Job EXP received", "You got Jellopy (1).", "2099' EXP received", "'399' Job EXP received"];
const CHAT_PRE: [&str; 3] = ["Welcome to Ragnarok Zero!", "You have entered Juperos.", "System Message: Vending View feature is currently ON. (/showshop)"];
const WINDOWS: [(&str, Rect, &[&str]); 3] = [("Kampflog 5 Zeilen", LOG, &LOG_PRE), ("Chat 16 Zeilen", CHAT, &CHAT_PRE), ("Chat leer beim Login", CHAT, &[])];
const ITEMS: [&str; 5] = ["You got Jellopy (1).", "You got Sticky Mucus (2).", "You got Fluff (1).", "You got Apple (1).", "You got Empty Bottle (1)."];
const SEEDS: u64 = 8;

fn one_monster(_k: usize, _r: &mut Rng) -> (u64, u64) {
    (1056, 212)
}

/// Seven of ten kills one monster, the rest another.
fn two_monsters(_k: usize, r: &mut Rng) -> (u64, u64) {
    if r.next() < 0.7 {
        (1056, 212)
    } else {
        (2099, 399)
    }
}

fn no_loot(_k: usize, _r: &mut Rng) -> Option<String> {
    None
}

/// A pickup after every kill, one of five items (the same as the last one now and then).
fn pickups(_k: usize, r: &mut Rng) -> Option<String> {
    Some(ITEMS[(r.next() * ITEMS.len() as f64) as usize].to_string())
}

/// The same pickup after every kill.
fn same_pickup(_k: usize, _r: &mut Rng) -> Option<String> {
    Some(ITEMS[0].to_string())
}

/// The same pickup after every other kill.
fn every_other(k: usize, _r: &mut Rng) -> Option<String> {
    (k % 2 == 0).then(|| ITEMS[0].to_string())
}

/// Runs `SEEDS` hunts in each window, prints the shares counted and checks each run with `ok`.
fn solo_runs(what: &str, setup: impl Fn(Rect, &'static [&'static str]) -> Solo<'static>, ok: impl Fn(&Counted) -> bool) {
    let mut bad = Vec::new();
    for (name, win, pre) in WINDOWS {
        let runs: Vec<Counted> = (1..=SEEDS).map(|s| solo_hunt(s.wrapping_mul(0x9e37_79b9_7f4a_7c15), &setup(win, pre))).collect();
        let (lo, hi) = runs.iter().fold((f64::MAX, f64::MIN), |a, c| (a.0.min(c.pct()), a.1.max(c.pct())));
        let est = runs.iter().map(Counted::est_pct).sum::<f64>() / runs.len() as f64;
        eprintln!("{what}, {name}: gezählt {lo:.1} bis {hi:.1} %, davon geschätzt im Mittel {est:.1} %");
        bad.extend(runs.iter().enumerate().filter(|(_, c)| !ok(c)).map(|(s, c)| format!("{what}, {name}, Lauf {}: {:.1} % {c:?}", s + 1, c.pct())));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn one_monster_without_loot_counts_every_kill() {
    // Before: 2 % (battle log), 3 % (chat) and nothing at all (chat empty at login); every kill
    // after the first few left the picture unchanged. The chat empty at login loses its first
    // kill, which only sets where its count starts.
    solo_runs("Ein Monster, kein Loot", |w, p| Solo::new(w, p, &one_monster, &no_loot), |c| c.pct() >= 98.5 && c.pct() <= 100.5 && c.est_pct() > 90.0);
}

#[test]
fn pickups_still_count_from_the_lines() {
    // The same pickup twice in a row repeats a kill with its pickup, and a kill with another
    // pickup read only after both came in looks like the last pickup misread: those few are
    // estimated. Lost: the first kill in a chat empty at login.
    solo_runs("Ein Monster, Loot", |w, p| Solo::new(w, p, &one_monster, &pickups), |c| c.pct() >= 98.5 && c.pct() <= 100.5 && c.est_pct() < 8.0);
}

#[test]
fn two_monsters_without_loot() {
    // Runs of the same monster are estimated, the other one's kills read; nothing counts twice
    // where one changes to the other. Lost: two kills now and then where both alternate so
    // regularly that a pair of them leaves the picture as it was between two reads (a window
    // of ten lines and more shows such a pair twice and estimates it, five lines do not).
    solo_runs("Zwei Monster, kein Loot", |w, p| Solo::new(w, p, &two_monsters, &no_loot), |c| c.pct() >= 96.0 && c.pct() <= 100.5);
}

#[test]
fn long_fights_and_monsters_left_alive_count_nothing_twice() {
    // Fights of up to 15 s, and one monster in ten hit and left alive: only deaths stand for
    // kills, and they come with the kill's lines.
    let slow = |w, p, mob, loot| Solo { fight: 15.0, left_alive: 0.1, ..Solo::new(w, p, mob, loot) };
    solo_runs("Ein Monster, lange Kämpfe, 10 % am Leben gelassen", |w, p| slow(w, p, &one_monster, &no_loot), |c| c.pct() >= 98.5 && c.pct() <= 100.5);
    solo_runs("Zwei Monster, lange Kämpfe, 10 % am Leben gelassen", |w, p| slow(w, p, &two_monsters, &no_loot), |c| c.pct() >= 96.5 && c.pct() <= 100.5);
    solo_runs("Ein Monster, Loot, lange Kämpfe, 10 % am Leben gelassen", |w, p| slow(w, p, &one_monster, &pickups), |c| c.pct() >= 98.5 && c.pct() <= 100.5);
}

#[test]
fn standing_still_adds_nothing() {
    // Half an hour away from the keyboard after 40 kills: the battle log shows the same lines
    // all the time, no monster dies, nothing is added.
    solo_runs("Ein Monster, danach 30 min AFK", |w, p| Solo { kills: 40, afk: 1800.0, ..Solo::new(w, p, &one_monster, &no_loot) }, |c| c.counted == c.after_kills && c.pct() >= 97.0 && c.pct() <= 100.5);
}

#[test]
fn misread_lines_change_little() {
    // One line in twenty misread in every read: a repeat's lines still vote for the right
    // values. Two monsters: now and then a slip next to the newest kill in the first read after
    // it makes the line memory take that kill for two, or miss one. With loot: a digit slip in
    // the only reading of a line that scrolls out before it is read again changes its value.
    solo_runs("Ein Monster, kein Loot, OCR-Fehler", |w, p| Solo { misread: 0.05, ..Solo::new(w, p, &one_monster, &no_loot) }, |c| c.pct() >= 97.0 && c.pct() <= 101.0);
    solo_runs("Zwei Monster, kein Loot, OCR-Fehler", |w, p| Solo { misread: 0.05, ..Solo::new(w, p, &two_monsters, &no_loot) }, |c| c.pct() >= 95.0 && c.pct() <= 102.0);
    solo_runs("Ein Monster, Loot, OCR-Fehler", |w, p| Solo { misread: 0.05, ..Solo::new(w, p, &one_monster, &pickups) }, |c| c.pct() >= 97.0 && c.pct() <= 101.5);
}

#[test]
fn garbled_lines_invent_no_kills() {
    // One line in fifty, then one in twenty garbled in every read (cut off, a word lost, foreign
    // text, digits only), the picture unchanged: such a reading is no other line, nothing comes
    // of it. One in twenty: now and then a new line read garbled at first sight (taken as it
    // was read) and another garbled line in the next read leave a shift by one kill fitting as
    // well as the right one.
    for (share, most) in [(0.02, 100.5), (0.05, 101.0)] {
        let garbled = |w, p, mob, loot| Solo { garbled: share, ..Solo::new(w, p, mob, loot) };
        let pct = (share * 100.0) as u32;
        solo_runs(&format!("Ein Monster, kein Loot, {pct} % verstümmelte Zeilen"), |w, p| garbled(w, p, &one_monster, &no_loot), |c| c.pct() >= 97.0 && c.pct() <= most);
        solo_runs(&format!("Zwei Monster, kein Loot, {pct} % verstümmelte Zeilen"), |w, p| garbled(w, p, &two_monsters, &no_loot), |c| c.pct() >= 95.0 && c.pct() <= most);
        solo_runs(&format!("Ein Monster, Loot, {pct} % verstümmelte Zeilen"), |w, p| garbled(w, p, &one_monster, &pickups), |c| c.pct() >= 97.0 && c.pct() <= most);
    }
}

#[test]
fn something_passing_over_the_window_invents_no_kills() {
    // Every 15 s and every 5 s on average the picture changes without new lines (a damage
    // number over the battle log), and that read garbles one of the newest three lines. A frame
    // of one repeated kill aligns as well shifted by one kill, with the garbled line as its new
    // kill: it must stay where it is.
    let cases: [(&str, &dyn Fn(usize, &mut Rng) -> (u64, u64), &dyn Fn(usize, &mut Rng) -> Option<String>); 5] = [
        ("Ein Monster, kein Loot", &one_monster, &no_loot),
        ("Ein Monster, Loot", &one_monster, &pickups),
        ("Ein Monster, immer derselbe Loot", &one_monster, &same_pickup),
        ("Ein Monster, Loot jeden zweiten Kill", &one_monster, &every_other),
        ("Zwei Monster, kein Loot", &two_monsters, &no_loot),
    ];
    for every in [15.0, 5.0] {
        for (what, mob, loot) in cases {
            solo_runs(&format!("{what}, alle {every} s etwas über dem Fenster"), |w, p| Solo { overlay: Some(every), ..Solo::new(w, p, mob, loot) }, |c| c.pct() >= 95.0 && c.pct() <= 100.5);
        }
    }
}

#[test]
fn kills_the_kill_thread_does_not_see_die_are_missed_not_invented() {
    // A monster that dies from its first hit never shows an HP bar, and a dying bar may be
    // covered: such repeated kills are not seen at all (the bar's comparison with the lines
    // scales the rate in the engine).
    solo_runs("Ein Monster, 30 % ohne Monsterbalken", |w, p| Solo { one_hit: 0.3, ..Solo::new(w, p, &one_monster, &no_loot) }, |c| c.pct() >= 60.0 && c.pct() <= 100.0);
    solo_runs("Ein Monster, 10 % Tode nicht gesehen", |w, p| Solo { unseen: 0.1, ..Solo::new(w, p, &one_monster, &no_loot) }, |c| c.pct() >= 85.0 && c.pct() <= 100.0);
}

#[test]
fn deaths_without_exp_count_too_much() {
    // After one kill in ten another monster the character had hit dies nearby and gives it no
    // EXP: while the battle log repeats one kill, such a death passes for one more of them. The
    // one gap left: about that share too much (a character that hit a monster gets EXP for it,
    // and lines that show, unless another one did all the damage).
    solo_runs("Ein Monster, 10 % Tode ohne EXP", |w, p| Solo { foreign: 0.1, ..Solo::new(w, p, &one_monster, &no_loot) }, |c| c.pct() >= 98.5 && c.pct() <= 120.0);
}

#[test]
fn a_frozen_battle_log_estimates_no_more_than_the_bar() {
    // After 30 kills the battle log stops (EXP messages switched off) while 600 monsters worth
    // 300 EXP die: each death passes for one more kill of the last monster (1056), but no more
    // is counted than the bar gained and two pixels more (Lv 60: 262.000 EXP a pixel).
    let px = need(&default_base_table(), 60).unwrap() as f64 / 421.0;
    solo_runs(
        "Kampflog eingefroren",
        |w, p| Solo { kills: 630, frozen_from: Some(30), frozen_exp: 300, ..Solo::new(w, p, &one_monster, &no_loot) },
        |c| c.counted as f64 <= c.truth as f64 + 2.0 * px + 1056.0,
    );
}

#[test]
fn nine_clients_stay_within_the_ocr_budget() {
    let (ms, per_s, share) = nine_clients(9);
    // The build before: one window per client every 2 s, each picture read three times, the map
    // behind the window changing it at every read (party: the battle log; alone: the chat).
    let old = 6.0 * 0.5 * (SCALES.iter().map(|&s| ocr_ms(286, READ_SLOTS, 77, s)).sum::<f64>() / 3.0)
        + 3.0 * 0.5 * (SCALES.iter().map(|&s| ocr_ms(580, READ_SLOTS, 251, s)).sum::<f64>() / 3.0);
    eprintln!("Chat-OCR: {ms:.0} ms/s bei {per_s:.1} Lesungen/s (vorher geschätzt {old:.0} ms/s), EXP-Zeilen gezählt: {:.0} %", share * 100.0);
    assert!(ms <= 100.0, "{ms} ms/s");
}
