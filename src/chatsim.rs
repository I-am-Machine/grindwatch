//! Simulated hunts through the chat windows, the line memory and the bar comparison as the engine
//! drives them: a party's EXP lines in a battle log of four lines, read every tick, the bar
//! read in whole pixels; and the OCR load of nine clients.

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
    // half; with it the rate is right within a few percent once the bar moved enough.
    for seed in [0x9e37_79b9_7f4a_7c15u64, 0x2545_f491_4f6c_dd1d, 0x1405_7b7e_f767_814f] {
        let (errs, factor) = party_hunt(seed, LOG4, 0.53, 0.4, 66, 0.1, 3.0, 5400.0);
        let (mean, max) = summary(&errs);
        eprintln!("Lv 66, 4 Zeilen: Faktor {factor:.2}, Abweichung im Mittel {:.1} %, höchstens {:.1} %", mean * 100.0, max * 100.0);
        assert!(factor > 1.3, "{factor}");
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
