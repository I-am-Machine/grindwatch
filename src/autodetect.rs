use crate::bar::{self, BarCalib};
use crate::config::Region;
use crate::imageops::{prepare_for_ocr_ex, Rgba};
use crate::parser::ExpParser;
use crate::{Ocr, TextLine};
use regex::Regex;
use std::collections::VecDeque;
use std::sync::OnceLock;

pub fn ocr_lines_in(img: &Rgba, ocr: &mut dyn Ocr, scale: u32, max_dim: u32, dark_text: Option<bool>) -> Result<Vec<TextLine>, String> {
    let (g, s) = prepare_for_ocr_ex(img, scale, true, max_dim, dark_text);
    let pad = 8.0 * s as f32;
    let sf = s as f32;
    Ok(ocr
        .recognize_lines(&g)?
        .into_iter()
        .map(|l| TextLine { text: l.text, x: (l.x - pad) / sf, y: (l.y - pad) / sf, w: l.w / sf, h: l.h / sf })
        .collect())
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

pub fn ocr_screen(img: &Rgba, ocr: &mut dyn Ocr, max_dim: u32) -> Result<Vec<TextLine>, String> {
    let scale = 2u32;
    let tw = ((max_dim / scale).saturating_sub(24)).clamp(300, 1100);
    let th = (tw * 2 / 3).max(300);
    let ov = 70u32;
    let xs = tiles(img.w, tw, ov);
    let ys = tiles(img.h, th, ov);
    let mut out: Vec<TextLine> = Vec::new();
    for &ty in &ys {
        for &tx in &xs {
            let w = tw.min(img.w - tx);
            let h = th.min(img.h - ty);
            let crop = img.crop(tx as i32, ty as i32, w, h);
            for dark in [false, true] {
                for mut l in ocr_lines_in(&crop, ocr, scale, max_dim, Some(dark))? {
                    l.x += tx as f32;
                    l.y += ty as f32;
                    let n = norm(&l.text);
                    if n.is_empty() {
                        continue;
                    }
                    let dup = out.iter().any(|o| norm(&o.text) == n && (o.x - l.x).abs() < 14.0 && (o.y - l.y).abs() < 9.0);
                    if !dup {
                        out.push(l);
                    }
                }
            }
        }
    }
    Ok(out)
}

fn tiles(total: u32, size: u32, ov: u32) -> Vec<u32> {
    if total <= size {
        return vec![0];
    }
    let mut v = Vec::new();
    let mut p = 0u32;
    loop {
        if p + size >= total {
            v.push(total - size);
            break;
        }
        v.push(p);
        p += size - ov;
    }
    v
}

fn inside(l: &TextLine, r: &Region) -> bool {
    let cx = l.x + l.w / 2.0;
    let cy = l.y + l.h / 2.0;
    cx >= r.x as f32 && cx <= (r.x + r.w as i32) as f32 && cy >= r.y as f32 && cy <= (r.y + r.h as i32) as f32
}

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

pub fn find_chat(lines: &[TextLine], parser: &ExpParser, exclude: &[Region], screen_w: u32, screen_h: u32) -> Option<Region> {
    let mut exp: Vec<&TextLine> = lines
        .iter()
        .filter(|l| parser.parse(&l.text).is_some() && !exclude.iter().any(|r| inside(l, r)))
        .collect();
    if exp.is_empty() {
        return None;
    }
    exp.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut groups: Vec<Vec<&TextLine>> = Vec::new();
    for l in exp {
        match groups.last_mut() {
            Some(g) if (l.x - g[0].x).abs() < 30.0 => g.push(l),
            _ => groups.push(vec![l]),
        }
    }
    let g = groups.into_iter().max_by(|a, b| a.len().cmp(&b.len()).then(median(a.iter().map(|l| l.y).collect()).total_cmp(&median(b.iter().map(|l| l.y).collect()))))?;
    let gx = median(g.iter().map(|l| l.x).collect());
    let lh = median(g.iter().map(|l| l.h).collect()).max(8.0);
    let mut col: Vec<&TextLine> = lines
        .iter()
        .filter(|l| (l.x - gx).abs() < 30.0 && !exclude.iter().any(|r| inside(l, r)))
        .collect();
    col.sort_by(|a, b| a.y.total_cmp(&b.y));
    let gy0 = g.iter().map(|l| l.y).fold(f32::MAX, f32::min);
    let gy1 = g.iter().map(|l| l.y + l.h).fold(f32::MIN, f32::max);
    let mut top = gy0;
    let mut bottom = gy1;
    loop {
        let next = col.iter().filter(|l| l.y < top && top - (l.y + l.h) <= 1.6 * lh).map(|l| l.y).fold(f32::MAX, f32::min);
        if next == f32::MAX || next >= top {
            break;
        }
        top = next;
    }
    loop {
        let next = col.iter().filter(|l| l.y + l.h > bottom && l.y - bottom <= 1.6 * lh).map(|l| l.y + l.h).fold(f32::MIN, f32::max);
        if next == f32::MIN || next <= bottom {
            break;
        }
        bottom = next;
    }
    let used: Vec<&&TextLine> = col.iter().filter(|l| l.y >= top - 1.0 && l.y + l.h <= bottom + 1.0).collect();
    let mut x0 = used.iter().map(|l| l.x).fold(f32::MAX, f32::min);
    let mut x1 = used.iter().map(|l| l.x + l.w).fold(f32::MIN, f32::max);
    loop {
        let row_lines = lines.iter().filter(|l| {
            l.y + l.h / 2.0 >= top && l.y + l.h / 2.0 <= bottom && !exclude.iter().any(|r| inside(l, r))
        });
        let mut grew = false;
        for l in row_lines {
            if l.x < x0 && x0 - (l.x + l.w) < 40.0 {
                x0 = l.x;
                grew = true;
            }
            if l.x + l.w > x1 && l.x - x1 < 40.0 {
                x1 = l.x + l.w;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    let x0 = x0 - 5.0;
    let x1 = x1 + 90.0;
    let mut y0 = top - 3.0;
    let y1 = bottom + 3.0;
    if y1 - y0 < 6.0 * lh * 1.25 {
        y0 = y1 - 6.0 * lh * 1.25;
    }
    let x0 = x0.max(0.0);
    let y0 = y0.max(0.0);
    let x1 = x1.min(screen_w as f32);
    let y1 = y1.min(screen_h as f32);
    Some(Region { x: x0 as i32, y: y0 as i32, w: (x1 - x0).max(10.0) as u32, h: (y1 - y0).max(10.0) as u32 })
}

pub fn refine_chat(img: &Rgba, coarse: Region, ocr: &mut dyn Ocr, parser: &ExpParser, max_dim: u32) -> Option<Region> {
    let x0 = (coarse.x - 260).max(0);
    let y0 = (coarse.y - 120).max(0);
    let x1 = (coarse.x + coarse.w as i32 + 260).min(img.w as i32);
    let y1 = (coarse.y + coarse.h as i32 + 60).min(img.h as i32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let crop = img.crop(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
    let lines = ocr_lines_in(&crop, ocr, 3, max_dim, Some(false)).ok()?;
    let r = find_chat(&lines, parser, &[], crop.w, crop.h)?;
    Some(Region { x: r.x + x0, y: r.y + y0, w: r.w, h: r.h })
}

fn level_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)(base\s*)?\bl\s*[vy]\s*[.:,]?\s*([0-9OoIl]{1,3})\b").unwrap())
}

pub fn parse_level(text: &str) -> Option<u32> {
    let t = text.trim();
    let c = level_re().captures(t)?;
    let m = c.get(0)?;
    let before = t[..m.start()].to_lowercase();
    if before.contains("job") || before.trim_end().ends_with('j') {
        return None;
    }
    let digits: String = c[2].chars().map(|ch| match ch {
        'O' | 'o' => '0',
        'I' | 'l' => '1',
        d => d,
    }).collect();
    let v: u32 = digits.parse().ok()?;
    if (1..=250).contains(&v) {
        Some(v)
    } else {
        None
    }
}

const CLASSES: &[&str] = &[
    "novice", "super novice", "swordsman", "swordman", "mage", "magician", "archer", "acolyte", "merchant", "thief",
    "knight", "priest", "wizard", "blacksmith", "hunter", "assassin", "crusader", "monk", "sage", "rogue", "alchemist",
    "bard", "dancer", "lord knight", "high priest", "high wizard", "whitesmith", "mastersmith", "sniper", "assassin cross",
    "paladin", "champion", "professor", "scholar", "stalker", "creator", "biochemist", "clown", "minstrel", "gypsy",
    "rune knight", "warlock", "ranger", "arch bishop", "mechanic", "guillotine cross", "royal guard", "sorcerer",
    "wanderer", "sura", "genetic", "shadow chaser", "gunslinger", "ninja", "taekwon", "star gladiator", "soul linker",
    "soul destroyer", "dragon knight", "high novice", "high swordsman", "high mage", "high archer", "high acolyte",
    "high merchant", "high thief",
];

const UI_WORDS: &[&str] = &[
    "hp", "sp", "base", "job", "lv", "zeny", "weight", "exp", "level", "status", "skill", "item", "equip", "option",
    "party", "guild", "map", "quest", "menu", "chat", "close", "ok", "cancel",
];

pub fn clean_name(text: &str) -> Option<String> {
    let t: String = text
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .chars()
        .filter(|c| c.is_alphanumeric() || " _-'.".contains(*c))
        .collect();
    let t = t.trim().to_string();
    let letters = t.chars().filter(|c| c.is_alphabetic()).count();
    let digits = t.chars().filter(|c| c.is_ascii_digit()).count();
    if t.chars().count() < 2 || t.chars().count() > 24 || letters < 2 || digits > letters {
        return None;
    }
    let low = t.to_lowercase();
    if CLASSES.iter().any(|c| *c == low) || UI_WORDS.iter().any(|w| *w == low) {
        return None;
    }
    if low.split_whitespace().any(|w| ["lv", "lv.", "hp", "sp", "exp"].contains(&w)) {
        return None;
    }
    Some(t)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub level: Option<(u32, Region)>,
    pub name: Option<(String, Region)>,
}

fn grow(l: &TextLine, px: f32, py: f32) -> Region {
    Region {
        x: (l.x - px).max(0.0) as i32,
        y: (l.y - py).max(0.0) as i32,
        w: (l.w + 2.0 * px).max(4.0) as u32,
        h: (l.h + 2.0 * py).max(4.0) as u32,
    }
}

pub fn name_after_level(text: &str) -> Option<String> {
    let t = text.trim();
    let c = level_re().captures(t)?;
    let m = c.get(0)?;
    if m.start() > 3 {
        return None;
    }
    clean_name(&t[m.end()..])
}

pub fn find_info(lines: &[TextLine], chat: Option<&Region>) -> Info {
    let usable: Vec<&TextLine> = lines
        .iter()
        .filter(|l| !l.text.contains(" : ") && chat.map_or(true, |c| !inside(l, c)))
        .collect();
    let mut lv: Vec<(&TextLine, u32, bool)> = usable
        .iter()
        .filter_map(|l| parse_level(&l.text).map(|v| (*l, v, l.text.to_lowercase().contains("base"))))
        .collect();
    lv.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.y.total_cmp(&b.0.y)));
    let mut info = Info::default();
    let Some((lvl_line, lvl, _)) = lv.first().copied() else { return info };
    info.level = Some((lvl, grow(lvl_line, 6.0, 4.0)));
    if let Some((l, n)) = lv.iter().find_map(|(l, _, _)| name_after_level(&l.text).map(|n| (*l, n))) {
        info.name = Some((n, grow(l, 6.0, 4.0)));
        return info;
    }
    let mut cands: Vec<(&TextLine, String)> = usable
        .iter()
        .filter(|l| !std::ptr::eq(**l, lvl_line))
        .filter(|l| (l.x - lvl_line.x).abs() < 260.0 && l.y < lvl_line.y - 2.0 && lvl_line.y - l.y < 110.0)
        .filter_map(|l| clean_name(&l.text).map(|n| (*l, n)))
        .collect();
    cands.sort_by(|a, b| b.0.y.total_cmp(&a.0.y));
    if let Some((l, n)) = cands.first() {
        info.name = Some((n.clone(), grow(l, 6.0, 4.0)));
    }
    info
}

#[derive(Debug, Clone, PartialEq)]
pub struct BarCandidate {
    pub region: Region,
    pub calib: BarCalib,
    pub fraction: f64,
}

#[derive(Clone, Copy)]
struct Run {
    s: u32,
    e: u32,
    m: [f32; 3],
    range: f32,
}

#[derive(Clone)]
struct Seg {
    x0: u32,
    xb: u32,
    x1: u32,
    a: [f32; 3],
    b: [f32; 3],
}

fn d3(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max)
}

fn row_segments(img: &Rgba, y: u32) -> Vec<Seg> {
    let mut runs: Vec<Run> = Vec::new();
    let mut s = 0u32;
    let mut sum = [0f32; 3];
    let mut n = 0f32;
    let mut lo = [255f32; 3];
    let mut hi = [0f32; 3];
    let rng = |lo: &[f32; 3], hi: &[f32; 3]| (0..3).map(|i| hi[i] - lo[i]).fold(0.0, f32::max);
    for x in 0..img.w {
        let p = img.px(x, y);
        let c = [p[0] as f32, p[1] as f32, p[2] as f32];
        if n > 0.0 {
            let m = [sum[0] / n, sum[1] / n, sum[2] / n];
            if d3(c, m) > 22.0 {
                runs.push(Run { s, e: x, m, range: rng(&lo, &hi) });
                s = x;
                sum = [0.0; 3];
                n = 0.0;
                lo = [255.0; 3];
                hi = [0.0; 3];
            }
        }
        for i in 0..3 {
            sum[i] += c[i];
            lo[i] = lo[i].min(c[i]);
            hi[i] = hi[i].max(c[i]);
        }
        n += 1.0;
    }
    if n > 0.0 {
        runs.push(Run { s, e: img.w, m: [sum[0] / n, sum[1] / n, sum[2] / n], range: rng(&lo, &hi) });
    }
    let mut segs = Vec::new();
    for i in 0..runs.len() {
        let a = runs[i];
        let la = a.e - a.s;
        if la < 3 || a.range > 14.0 {
            continue;
        }
        for j in [i + 1, i + 2] {
            let Some(b) = runs.get(j).copied() else { continue };
            if j == i + 2 && runs[i + 1].e - runs[i + 1].s > 2 {
                continue;
            }
            let lb = b.e - b.s;
            if lb >= 3 && b.range <= 14.0 && la + lb >= 60 && d3(a.m, b.m) >= 40.0 {
                segs.push(Seg { x0: a.s, xb: a.e, x1: b.e, a: a.m, b: b.m });
                break;
            }
        }
    }
    segs
}

struct Group {
    y0: u32,
    y1: u32,
    seg: Seg,
    a: [f32; 3],
    b: [f32; 3],
    n: f32,
}

pub fn find_bars(img: &Rgba, exclude: &[Region], max: usize, near: Option<&Region>) -> Vec<BarCandidate> {
    let mut open: Vec<Group> = Vec::new();
    let mut done: Vec<Group> = Vec::new();
    for y in 0..img.h {
        let segs = row_segments(img, y);
        let mut next_open: Vec<Group> = Vec::new();
        let mut used = vec![false; segs.len()];
        for mut g in open.drain(..) {
            let hit = segs.iter().enumerate().find(|(k, s)| {
                !used[*k]
                    && s.x0.abs_diff(g.seg.x0) <= 2
                    && s.x1.abs_diff(g.seg.x1) <= 2
                    && s.xb.abs_diff(g.seg.xb) <= 2
                    && d3(s.a, g.a) < 25.0
                    && d3(s.b, g.b) < 25.0
            });
            match hit {
                Some((k, s)) => {
                    used[k] = true;
                    g.y1 = y + 1;
                    for i in 0..3 {
                        g.a[i] = (g.a[i] * g.n + s.a[i]) / (g.n + 1.0);
                        g.b[i] = (g.b[i] * g.n + s.b[i]) / (g.n + 1.0);
                    }
                    g.n += 1.0;
                    next_open.push(g);
                }
                None => done.push(g),
            }
        }
        for (k, s) in segs.into_iter().enumerate() {
            if !used[k] {
                next_open.push(Group { y0: y, y1: y + 1, a: s.a, b: s.b, seg: s, n: 1.0 });
            }
        }
        open = next_open;
    }
    done.extend(open);
    let mut cands: Vec<BarCandidate> = done
        .into_iter()
        .filter(|g| (2..=16).contains(&(g.y1 - g.y0)))
        .filter(|g| {
            let w = g.seg.x1 - g.seg.x0;
            (60..=900).contains(&w)
        })
        .map(|g| {
            let region = Region { x: g.seg.x0 as i32, y: g.y0 as i32, w: g.seg.x1 - g.seg.x0, h: g.y1 - g.y0 };
            BarCandidate {
                region,
                calib: BarCalib { fill: g.a, empty: g.b },
                fraction: (g.seg.xb - g.seg.x0) as f64 / (g.seg.x1 - g.seg.x0) as f64,
            }
        })
        .filter(|c| {
            !exclude.iter().any(|r| {
                let cx = c.region.x + c.region.w as i32 / 2;
                let cy = c.region.y + c.region.h as i32 / 2;
                cx >= r.x && cx <= r.x + r.w as i32 && cy >= r.y && cy <= r.y + r.h as i32
            })
        })
        .filter(|c| c.region.w <= 600)
        .filter(|c| {
            let r = c.region;
            let xb = r.x + (c.fraction * r.w as f64) as i32;
            let mids = [(r.x + (xb - r.x) / 2, c.calib.fill), (xb + (r.x + r.w as i32 - xb) / 2, c.calib.empty)];
            let outside = |x: i32, y: i32| -> Option<[f32; 3]> {
                if x < 0 || y < 0 || x >= img.w as i32 || y >= img.h as i32 {
                    return None;
                }
                let p = img.px(x as u32, y as u32);
                Some([p[0] as f32, p[1] as f32, p[2] as f32])
            };
            mids.iter().all(|(mx, col)| {
                let above = outside(*mx, r.y - 1);
                let below = outside(*mx, r.y + r.h as i32);
                !(above.map_or(false, |a| d3(a, *col) < 20.0) && below.map_or(false, |b| d3(b, *col) < 20.0))
            })
        })
        .filter(|c| {
            let crop = img.crop(c.region.x, c.region.y, c.region.w, c.region.h);
            bar::measure(&crop, &c.calib).map_or(false, |f| (f - c.fraction).abs() < 0.05)
        })
        .collect();
    let dist = |c: &BarCandidate| -> f32 {
        match near {
            Some(r) => {
                let dx = ((c.region.x - (r.x + r.w as i32)).max(r.x - (c.region.x + c.region.w as i32))).max(0) as f32;
                let dy = ((c.region.y - (r.y + r.h as i32)).max(r.y - (c.region.y + c.region.h as i32))).max(0) as f32;
                dx + dy
            }
            None => 0.0,
        }
    };
    cands.sort_by(|a, b| dist(a).total_cmp(&dist(b)).then(b.region.w.cmp(&a.region.w)));
    cands.truncate(max);
    cands
}

#[derive(Debug, Clone)]
pub struct Tracked {
    pub cand: BarCandidate,
    last: Option<f64>,
    pub score: f64,
    pub ups_with_exp: u32,
    pub bad: u32,
    pub observed: f64,
    pub log_base: f64,
}

#[derive(Debug, Clone, Default)]
pub struct BarFinder {
    pub tracked: Vec<Tracked>,
    tick: u64,
    exp_ticks: VecDeque<u64>,
    pub exp_events: u32,
    pub selected: Option<usize>,
}

impl BarFinder {
    pub fn new(cands: Vec<BarCandidate>) -> Self {
        Self {
            tracked: cands
                .into_iter()
                .map(|c| Tracked { cand: c, last: None, score: 0.0, ups_with_exp: 0, bad: 0, observed: 0.0, log_base: 0.0 })
                .collect(),
            ..Default::default()
        }
    }

    pub fn regions(&self) -> Vec<Region> {
        self.tracked.iter().map(|t| t.cand.region).collect()
    }

    pub fn ratio(&self, i: usize, need: Option<u64>) -> Option<f64> {
        let t = &self.tracked[i];
        let n = need? as f64;
        let predicted = t.log_base / n;
        let px = 1.0 / t.cand.region.w.max(1) as f64;
        if predicted < 4.0 * px {
            return None;
        }
        Some(t.observed / predicted)
    }

    pub fn update(&mut self, values: &[Option<f64>], base_gain: u64, exp_event: bool, need: Option<u64>) -> Option<usize> {
        if self.selected.is_some() {
            return self.selected;
        }
        self.tick += 1;
        if exp_event {
            self.exp_ticks.push_back(self.tick);
            self.exp_events += 1;
            while self.exp_ticks.len() > 10 {
                self.exp_ticks.pop_front();
            }
        }
        let recent = self.exp_ticks.iter().any(|t| self.tick - t <= 3);
        for (i, t) in self.tracked.iter_mut().enumerate() {
            let Some(v) = values.get(i).copied().flatten() else { continue };
            if t.last.is_some() {
                t.log_base += base_gain as f64;
            }
            if let Some(p) = t.last {
                let noise = 0.6 / t.cand.region.w.max(1) as f64;
                let dv = v - p;
                if dv > noise {
                    if recent {
                        t.score += 2.0;
                        t.ups_with_exp += 1;
                    } else {
                        t.score -= 1.5;
                    }
                    t.observed += dv;
                    t.last = Some(v);
                } else if dv < -noise {
                    if p > 0.6 && v < p - 0.3 && recent {
                        t.score += 2.0;
                        t.ups_with_exp += 1;
                        t.observed += (1.0 - p) + v;
                    } else {
                        t.score -= 3.0;
                        t.bad += 1;
                    }
                    t.last = Some(v);
                }
            } else {
                t.last = Some(v);
            }
        }
        let ok: Vec<usize> = (0..self.tracked.len())
            .filter(|&i| {
                let t = &self.tracked[i];
                t.ups_with_exp >= 3 && t.bad <= 1 && t.score >= 5.0
            })
            .collect();
        let pick = if need.is_some() {
            ok.iter()
                .filter_map(|&i| self.ratio(i, need).map(|r| (i, r)))
                .filter(|(_, r)| (0.65..=1.5).contains(r))
                .min_by(|a, b| a.1.ln().abs().total_cmp(&b.1.ln().abs()))
                .map(|(i, _)| i)
        } else {
            let mut best: Option<usize> = None;
            for &i in &ok {
                if best.map_or(true, |b| self.tracked[i].score > self.tracked[b].score) {
                    best = Some(i);
                }
            }
            best.filter(|&b| ok.iter().all(|&j| j == b || self.tracked[j].score <= self.tracked[b].score - 4.0))
        };
        self.selected = pick;
        pick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::ParserConfig;

    fn tl(text: &str, x: f32, y: f32) -> TextLine {
        TextLine { text: text.into(), x, y, w: text.len() as f32 * 6.5, h: 12.0 }
    }

    #[test]
    fn level_parsing() {
        assert_eq!(parse_level("Base Lv. 85"), Some(85));
        assert_eq!(parse_level("Lv 99"), Some(99));
        assert_eq!(parse_level("Base Lv.1O5"), Some(105));
        assert_eq!(parse_level("Job Lv. 50"), None);
        assert_eq!(parse_level("Lv. 999"), None);
        assert_eq!(parse_level("Level up!"), None);
    }

    #[test]
    fn ro_zero_header_line() {
        assert_eq!(name_after_level("Lv.66 Gregor_Kuzweilmann"), Some("Gregor_Kuzweilmann".into()));
        assert_eq!(name_after_level("Lv 99 Robert"), Some("Robert".into()));
        assert_eq!(name_after_level("Base Lv. 66"), None);
        assert_eq!(name_after_level("Job Lv. 50"), None);
        let lines = vec![tl("Lv.66 Gregor_Kuzweilmann", 10.0, 8.0), tl("Base Lv. 66 Job Lv. 66", 400.0, 700.0)];
        let info = find_info(&lines, None);
        assert_eq!(info.level.as_ref().map(|l| l.0), Some(66));
        assert_eq!(info.name.as_ref().map(|n| n.0.as_str()), Some("Gregor_Kuzweilmann"));
    }

    #[test]
    fn names() {
        assert_eq!(clean_name("Robert"), Some("Robert".into()));
        assert_eq!(clean_name("  [Robert]  "), Some("Robert".into()));
        assert_eq!(clean_name("Assassin Cross"), None);
        assert_eq!(clean_name("HP"), None);
        assert_eq!(clean_name("1234"), None);
        assert_eq!(clean_name("x"), None);
    }

    #[test]
    fn chat_found_from_exp_lines() {
        let p = ExpParser::new(&ParserConfig::default()).unwrap();
        let mut lines = vec![tl("Base Lv. 85", 900.0, 40.0), tl("Robert", 900.0, 10.0), tl("Assassin Cross", 900.0, 24.0)];
        let chat = [
            "Picked up Jellopy x 1",
            "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.",
            "Critical! 41,927 damage",
            "You gained 37,900,200 Base EXP and 22,310,400 Job EXP.",
            "Sinx : base 99 job 70 now",
            "Experience gained: Base 61,442,700 / Job 40,118,900",
        ];
        for (i, t) in chat.iter().enumerate() {
            lines.push(tl(t, 16.0 + (i % 2) as f32, 548.0 + i as f32 * 16.0));
        }
        lines.push(tl("You gained 5 Base EXP", 700.0, 300.0));
        let r = find_chat(&lines, &p, &[], 1280, 720).unwrap();
        assert!(r.x <= 16 && r.x >= 5, "{:?}", r);
        assert!(r.y <= 548 && r.y + r.h as i32 >= 548 + 5 * 16 + 12, "{:?}", r);
        assert!(r.w >= 300 && r.w < 500, "{:?}", r);
        let info = find_info(&lines, Some(&r));
        assert_eq!(info.level.as_ref().map(|l| l.0), Some(85));
        assert_eq!(info.name.as_ref().map(|n| n.0.as_str()), Some("Robert"));
        let r2 = find_chat(&lines, &p, &[r], 1280, 720).unwrap();
        assert!(r2.x >= 690, "{:?}", r2);
    }

    #[test]
    fn no_exp_lines_no_chat() {
        let p = ExpParser::new(&ParserConfig::default()).unwrap();
        assert_eq!(find_chat(&[tl("Hello", 1.0, 1.0)], &p, &[], 100, 100), None);
    }

    fn paint(img: &mut Rgba, x: u32, y: u32, w: u32, h: u32, c: [u8; 3]) {
        for yy in y..y + h {
            for xx in x..x + w {
                let i = ((yy * img.w + xx) * 4) as usize;
                img.data[i..i + 3].copy_from_slice(&c);
                img.data[i + 3] = 255;
            }
        }
    }

    fn screen(exp: f64, hp: f64, sp: f64, job: f64) -> Rgba {
        let mut img = Rgba::new(640, 360);
        for (i, px) in img.data.chunks_mut(4).enumerate() {
            let x = (i % 640) as f32;
            let y = (i / 640) as f32;
            px.copy_from_slice(&[(60.0 + 40.0 * (x / 37.0).sin()) as u8, (90.0 + 30.0 * (y / 23.0).cos()) as u8, 70, 255]);
        }
        paint(&mut img, 400, 10, 230, 110, [235, 232, 222]);
        let bar = |img: &mut Rgba, y: u32, f: f64, fill: [u8; 3]| {
            paint(img, 420, y, 180, 6, [30, 30, 40]);
            let fw = (f * 180.0).floor() as u32;
            if fw > 0 {
                paint(img, 420, y, fw, 6, fill);
            }
        };
        bar(&mut img, 30, hp, [220, 50, 50]);
        bar(&mut img, 45, sp, [60, 110, 240]);
        bar(&mut img, 70, exp, [64, 128, 240]);
        bar(&mut img, 95, job, [90, 200, 110]);
        paint(&mut img, 60, 200, 300, 12, [200, 200, 200]);
        img
    }

    #[test]
    fn bars_found_and_exp_bar_selected_by_motion() {
        let img = screen(0.40, 0.8, 0.6, 0.3);
        let cands = find_bars(&img, &[], 12, None);
        let ys: Vec<i32> = cands.iter().map(|c| c.region.y).collect();
        for y in [30, 45, 70, 95] {
            assert!(ys.contains(&y), "bar at {} not found: {:?}", y, cands);
        }
        let exp_idx = cands.iter().position(|c| c.region.y == 70).unwrap();
        assert!((cands[exp_idx].fraction - 0.40).abs() < 0.01);
        let need = 10_514_776_600u64;
        let per_kill = 48_215_300u64;
        let mut f = BarFinder::new(cands.clone());
        let (mut exp, mut hp, mut sp, mut job) = (0.40f64, 0.8f64, 0.6f64, 0.3f64);
        let mut picked = None;
        for tick in 0..400u32 {
            let kill = tick % 6 == 3;
            if kill {
                exp += per_kill as f64 / need as f64;
                job += 0.012;
            }
            hp = (hp + if tick % 7 == 0 { -0.08 } else { 0.01 }).clamp(0.1, 1.0);
            sp = (sp + if tick % 9 == 0 { -0.05 } else { 0.004 }).clamp(0.1, 0.99);
            let img = screen(exp, hp, sp, job.min(0.99));
            let vals: Vec<Option<f64>> = f
                .tracked
                .iter()
                .map(|t| bar::measure(&img.crop(t.cand.region.x, t.cand.region.y, t.cand.region.w, t.cand.region.h), &t.cand.calib))
                .collect();
            picked = f.update(&vals, if kill { per_kill } else { 0 }, kill, Some(need));
            if picked.is_some() {
                break;
            }
        }
        let i = picked.expect("kein Balken gewählt");
        assert_eq!(f.tracked[i].cand.region.y, 70, "falscher Balken: {:?}", f.tracked[i].cand.region);
    }

    #[test]
    fn tiles_cover_everything() {
        assert_eq!(tiles(500, 1000, 70), vec![0]);
        let t = tiles(1920, 1000, 70);
        assert_eq!(t, vec![0, 920]);
        let t = tiles(3000, 1000, 70);
        assert_eq!(*t.last().unwrap(), 2000);
    }
}
