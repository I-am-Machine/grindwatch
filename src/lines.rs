use std::collections::HashMap;

#[derive(Clone, Debug)]
struct Line {
    raw: String,
    letters: String,
    digits: String,
}

impl Line {
    fn new(raw: &str) -> Self {
        let mut letters = String::with_capacity(raw.len());
        let mut last_space = true;
        for c in raw.chars() {
            if c.is_alphabetic() {
                letters.extend(c.to_lowercase());
                last_space = false;
            } else if c.is_whitespace() && !last_space {
                letters.push(' ');
                last_space = true;
            }
        }
        let letters = letters.trim_end().to_string();
        let digits = crate::parser::fix_ocr_digits(raw)
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect();
        Self { raw: raw.to_string(), letters, digits }
    }

    /// Nothing readable: a line slot the OCR missed or garbled. It keeps its position in the frame
    /// but matches anything, so one lost line cannot shift the alignment of all lines below it.
    fn is_blank(&self) -> bool {
        self.letters.is_empty() && self.digits.is_empty()
    }
}

/// Most readings show the same digits. Until they do, a line stays open and collects more readings
/// (or is finalized when it scrolls out), so one misread cannot win a tie against the right value.
fn digits_agree(readings: &[String]) -> bool {
    let digits: Vec<String> = readings.iter().map(|r| Line::new(r).digits).collect();
    digits.iter().any(|d| digits.iter().filter(|x| *x == d).count() * 2 > digits.len())
}

fn letters_similar(a: &Line, b: &Line, thr: f64) -> bool {
    if a.letters == b.letters {
        return true;
    }
    if a.letters.len().min(b.letters.len()) < 5 {
        return false;
    }
    strsim::normalized_levenshtein(&a.letters, &b.letters) >= thr
}

/// Same line as far as OCR noise allows: similar letters and identical digits.
fn same(a: &Line, b: &Line) -> bool {
    a.digits == b.digits && letters_similar(a, b, 0.8)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Alignment {
    o: i64,
    j0: usize,
    j1: usize,
    score: f64,
    strict: usize,
    /// Pairs that contradict this alignment.
    bad: usize,
    overlap: usize,
}

impl Alignment {
    /// Higher score wins. On a tie between two solid overlaps the one with fewer contradictions
    /// wins, because repeated values let a wrong shift buy its mismatches back with extra matches;
    /// otherwise the larger overlap (fewer new lines) wins.
    fn beats(&self, other: &Alignment) -> bool {
        if (self.score - other.score).abs() > 1e-9 {
            return self.score > other.score;
        }
        if self.overlap.min(other.overlap) >= 3 && self.bad != other.bad {
            return self.bad < other.bad;
        }
        self.overlap > other.overlap
    }
}

fn align(prev: &[Line], curr: &[Line], relaxed: bool) -> Option<Alignment> {
    let n = prev.len() as i64;
    let m = curr.len() as i64;
    if n == 0 || m == 0 {
        return None;
    }
    let mut best: Option<Alignment> = None;
    for o in (n - m)..n {
        let j0 = 0.max(-o);
        let j1 = (m - 1).min(n - 1 - o);
        if j1 < j0 {
            continue;
        }
        let (mut score, mut strict, mut loose, mut bad, mut overlap) = (0.0f64, 0usize, 0usize, 0usize, 0usize);
        for j in j0..=j1 {
            let (p, c) = (&prev[(j + o) as usize], &curr[j as usize]);
            if p.is_blank() || c.is_blank() {
                continue;
            }
            overlap += 1;
            if relaxed {
                if p.digits == c.digits && letters_similar(p, c, 0.75) {
                    loose += 1;
                    score += 1.0;
                } else {
                    bad += 1;
                    score -= 1.0;
                }
                continue;
            }
            if same(p, c) {
                strict += 1;
                score += 1.0;
            } else {
                bad += 1;
                score -= 1.0;
            }
        }
        let accepted = if overlap == 0 {
            false
        } else if relaxed {
            overlap >= 2 && (loose == overlap || (overlap >= 4 && loose * 4 >= overlap * 3))
        } else if overlap <= 2 {
            strict == overlap
        } else {
            score >= 1.0 && strict * 3 >= overlap + 2
        };
        if !accepted {
            continue;
        }
        let cand = Alignment { o, j0: j0 as usize, j1: j1 as usize, score, strict: strict.max(loose), bad, overlap };
        let better = best.map_or(true, |b| cand.beats(&b));
        if better {
            best = Some(cand);
        }
    }
    best
}

#[derive(Debug, Clone)]
pub struct Finalized {
    pub id: u64,
    pub readings: Vec<String>,
    pub first_seen: f64,
}

#[derive(Debug, Default)]
pub struct UpdateOut {
    pub fresh: Vec<String>,
    pub finalized: Vec<Finalized>,
}

/// Readings remembered per line for its consensus text.
const SEEN_MAX: usize = 7;

/// One line of the last frame: its identity and recent readings.
#[derive(Clone, Debug)]
struct Slot {
    id: u64,
    seen: Vec<Line>,
}

impl Slot {
    fn new(id: u64, line: Line) -> Self {
        Self { id, seen: vec![line] }
    }

    fn push(&mut self, line: Line) {
        self.seen.retain(|l| !l.is_blank());
        self.seen.push(line);
        if self.seen.len() > SEEN_MAX {
            self.seen.remove(0);
        }
    }

    /// The reading whose digits recur most (earliest on ties), so one misread does not become
    /// what the next frame is aligned against.
    fn line(&self) -> &Line {
        let count = |l: &Line| self.seen.iter().filter(|o| o.digits == l.digits).count();
        let mut best = &self.seen[0];
        for l in &self.seen[1..] {
            if count(l) > count(best) {
                best = l;
            }
        }
        best
    }
}

#[derive(Debug)]
struct Open {
    readings: Vec<String>,
    first_seen: f64,
}

pub struct LineTracker {
    prev: Vec<Slot>,
    open: HashMap<u64, Open>,
    next_id: u64,
    pending: Option<Vec<Line>>,
    pub k_readings: usize,
    pub resyncs: u64,
    pub dropped_glitches: u64,
}

impl Default for LineTracker {
    fn default() -> Self {
        Self::new(3)
    }
}

impl LineTracker {
    pub fn new(k_readings: usize) -> Self {
        Self {
            prev: Vec::new(),
            open: HashMap::new(),
            next_id: 1,
            pending: None,
            k_readings: k_readings.max(1),
            resyncs: 0,
            dropped_glitches: 0,
        }
    }

    pub fn has_baseline(&self) -> bool {
        !self.prev.is_empty()
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn finish(&mut self, id: u64, out: &mut UpdateOut) {
        if let Some(o) = self.open.remove(&id) {
            out.finalized.push(Finalized { id, readings: o.readings, first_seen: o.first_seen });
        }
    }

    fn slots_from(&mut self, base: &[Slot], lines: Vec<Line>, a: Option<Alignment>, now: f64, out: &mut UpdateOut) -> Vec<Slot> {
        let mut slots = Vec::with_capacity(lines.len());
        let mut kept = vec![false; base.len()];
        for (j, line) in lines.into_iter().enumerate() {
            let slot = match a {
                Some(a) if j >= a.j0 && j <= a.j1 => {
                    let pi = (j as i64 + a.o) as usize;
                    kept[pi] = true;
                    let mut slot = base[pi].clone();
                    // A blank keeps what was read there before; it still anchors the next alignment.
                    if !line.is_blank() {
                        if let Some(o) = self.open.get_mut(&slot.id) {
                            o.readings.push(line.raw.clone());
                        }
                        slot.push(line);
                    }
                    slot
                }
                Some(a) if j < a.j0 => Slot::new(self.new_id(), line),
                _ => {
                    let id = self.new_id();
                    let readings = if line.is_blank() { Vec::new() } else { vec![line.raw.clone()] };
                    self.open.insert(id, Open { readings, first_seen: now });
                    out.fresh.push(line.raw.clone());
                    Slot::new(id, line)
                }
            };
            slots.push(slot);
        }
        for (i, k) in kept.iter().enumerate() {
            if !k {
                self.finish(base[i].id, out);
            }
        }
        slots
    }

    /// Feeds one OCR reading of the chat box, top line first. Unreadable entries (empty or without
    /// letters and digits) stand for line slots the OCR missed. Trailing ones beyond the previous
    /// reading's length are dropped: they may be empty slots of a chat that is not full yet, while
    /// lines never vanish from the bottom, so those within it are unreadable lines.
    pub fn update<S: AsRef<str>>(&mut self, curr_raw: &[S], now: f64) -> UpdateOut {
        let mut out = UpdateOut::default();
        let mut curr: Vec<Line> = curr_raw.iter().map(|s| Line::new(s.as_ref().trim())).collect();
        while curr.len() > self.prev.len() && curr.last().map_or(false, Line::is_blank) {
            curr.pop();
        }
        if curr.iter().all(Line::is_blank) {
            return out;
        }
        if self.prev.is_empty() {
            self.prev = curr.into_iter().map(|line| Slot::new(self.new_id(), line)).collect();
            self.pending = None;
            return out;
        }
        let prev_lines: Vec<Line> = self.prev.iter().map(|s| s.line().clone()).collect();
        if let Some(a) = align(&prev_lines, &curr, false) {
            if self.pending.take().is_some() {
                self.dropped_glitches += 1;
            }
            let base = std::mem::take(&mut self.prev);
            self.prev = self.slots_from(&base, curr, Some(a), now, &mut out);
        } else if let Some(pend) = self.pending.take() {
            match align(&pend, &curr, false) {
                Some(a2) if a2.strict == a2.overlap && (a2.overlap >= 2 || pend.len() == 1) => {
                    self.resyncs += 1;
                    let r = align(&prev_lines, &pend, true);
                    let base = std::mem::take(&mut self.prev);
                    let mid = self.slots_from(&base, pend, r, now, &mut out);
                    self.prev = self.slots_from(&mid, curr, Some(a2), now, &mut out);
                }
                _ => self.pending = Some(curr),
            }
        } else {
            self.pending = Some(curr);
        }
        let ready: Vec<u64> = self
            .open
            .iter()
            .filter(|(_, o)| o.readings.len() >= self.k_readings && digits_agree(&o.readings))
            .map(|(id, _)| *id)
            .collect();
        for id in ready {
            self.finish(id, &mut out);
        }
        out.finalized.sort_by_key(|f| f.id);
        out
    }

    pub fn flush(&mut self) -> Vec<Finalized> {
        let mut out = UpdateOut::default();
        let ids: Vec<u64> = self.open.keys().copied().collect();
        for id in ids {
            self.finish(id, &mut out);
        }
        out.finalized.sort_by_key(|f| f.id);
        out.finalized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_lines(t: &mut LineTracker, v: &[&str]) -> Vec<String> {
        t.update(v, 0.0).finalized.into_iter().map(|f| f.readings[0].clone()).collect()
    }

    fn k1() -> LineTracker {
        LineTracker::new(1)
    }

    #[test]
    fn first_frame_is_baseline() {
        let mut t = k1();
        assert!(new_lines(&mut t, &["a line one", "b line two"]).is_empty());
    }

    #[test]
    fn scroll_detects_new_lines() {
        let mut t = k1();
        new_lines(&mut t, &["alpha message", "bravo message", "charlie message", "delta message"]);
        let n = new_lines(&mut t, &["charlie message", "delta message", "echo message", "foxtrot message"]);
        assert_eq!(n, vec!["echo message", "foxtrot message"]);
        let n = new_lines(&mut t, &["charlie message", "delta message", "echo message", "foxtrot message"]);
        assert!(n.is_empty());
    }

    #[test]
    fn repeated_exp_lines_with_varied_neighbours() {
        let mut t = k1();
        let e = "You gained 1,234 Base EXP and 567 Job EXP";
        new_lines(&mut t, &["Picked up Jellopy", e, "Picked up Sticky Mucus", e]);
        let n = new_lines(&mut t, &["Picked up Sticky Mucus", e, "Picked up Jellopy", e]);
        assert_eq!(n, vec!["Picked up Jellopy", e]);
    }

    #[test]
    fn exp_lines_differing_only_in_numbers_are_distinct() {
        let mut t = k1();
        let a = "You gained 1,234 Base EXP and 567 Job EXP";
        let b = "You gained 1,284 Base EXP and 567 Job EXP";
        new_lines(&mut t, &[a, a, a]);
        let n = new_lines(&mut t, &[a, a, b]);
        assert_eq!(n, vec![b]);
    }

    #[test]
    fn same_pickups_different_exp_two_new() {
        let mut t = k1();
        let p = "Picked up Jellopy x 1";
        let e48 = "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.";
        let e37 = "You gained 37,900,200 Base EXP and 22,310,400 Job EXP.";
        let e61 = "You gained 61,442,700 Base EXP and 40,118,900 Job EXP.";
        new_lines(&mut t, &[e48, p, e37, p]);
        let n = new_lines(&mut t, &[e37, p, e61, p]);
        assert_eq!(n, vec![e61, p]);
    }

    #[test]
    fn ocr_noise_in_several_lines_no_false_new() {
        let mut t = k1();
        let prev = [
            "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.",
            "Experience gained: Base 48,215,300 / Job 31,204,100",
            "Experience gained: Base 61,442,700 / Job 40,118,900",
            "Picked up Mastela Fruit x 1",
            "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.",
            "Critical! 69,886 damage",
            "You gained 37,900,200 Base EXP and 22,310,400 Job EXP.",
            "Picked up Old Card Album x 2",
            "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.",
        ];
        new_lines(&mut t, &prev);
        let noisy = [
            "Youngained 48,215,300 Base EXP and 31,204,100 Job EXP.",
            "Experience gainedsBase 48,215 300 / Job 31,204,100",
            "Experience gained: Base 61.442 700 / Job 40,118,900",
            "Picked up Mastela Fruit x 1",
            "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.",
            "Critical! 69,886 damage",
            "You gained 37,900,200 Base EXP and 22,310,400 Job EXP.",
            "Picked up Old Card Album x 2",
            "You gained 489215.300 Base EXP and 31,204,100.Job EXP.",
        ];
        assert!(new_lines(&mut t, &noisy).is_empty());
    }

    #[test]
    fn overlay_covering_lines_is_not_new() {
        let mut t = k1();
        let base = [
            "Picked up Old Card Album x 3",
            "Robert : selling Elunium 50,000z",
            "You gained 37,900,200 Base EXP and 22,310,400 Job EXP.",
            "Picked up Sticky Mucus x 3",
            "You gained 37,900,200 Base EXP and 22,310,400 Job EXP.",
            "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.",
            "Picked up Old Card Album x 2",
            "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.",
            "Picked up Old Card Album x 3",
        ];
        new_lines(&mut t, &base);
        let glitch = [
            "Picked up Old Card Album x 3",
            "Robert : selling tiniest",
            "You gained 37, Weight 10 / Price 2,000z 3b EXP.",
            "Picked up Sticl",
            "YOU 92/2 37 SD EXP.",
            "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.",
            "Picked up Old Card Album x 2",
            "You gained 48,215,300 Base EXP and 31,204,100 Job EXP.",
            "Picked up Old Card Album x3",
        ];
        assert!(new_lines(&mut t, &glitch).is_empty());
        assert!(new_lines(&mut t, &base).is_empty());
    }

    #[test]
    fn partially_visible_top_line() {
        let mut t = k1();
        new_lines(&mut t, &["alpha message", "bravo message", "charlie message", "delta message"]);
        let n = new_lines(&mut t, &["~~ garbled ~~", "bravo message", "charlie message", "delta message", "echo message"]);
        assert_eq!(n, vec!["echo message"]);
        let n = new_lines(&mut t, &["charlie message", "delta message", "echo message"]);
        assert!(n.is_empty());
    }

    #[test]
    fn junk_lines_on_top_of_short_chat() {
        let mut t = k1();
        new_lines(&mut t, &["_ =", "Welcome to Ragnarok Zero!", "You have entered Juperos.", "Picked up Jellopy x 1"]);
        let n = new_lines(&mut t, &[
            "| ~ ;",
            "Welcome to Ragnarok Zero!",
            "You have entered Juperos.",
            "Picked up Jellopy x 1",
            "You gained 37,900,200 Base EXP and 22,310,400 Job EXP.",
        ]);
        assert_eq!(n, vec!["You gained 37,900,200 Base EXP and 22,310,400 Job EXP."]);
    }

    #[test]
    fn glitch_frame_is_discarded() {
        let mut t = k1();
        let base = ["alpha message", "bravo message", "charlie message", "delta message"];
        new_lines(&mut t, &base);
        let n = new_lines(&mut t, &["zzz popup window", "covering everything", "random stuff", "text here"]);
        assert!(n.is_empty());
        let n = new_lines(&mut t, &["bravo message", "charlie message", "delta message", "echo message"]);
        assert_eq!(n, vec!["echo message"]);
        assert_eq!(t.dropped_glitches, 1);
    }

    #[test]
    fn full_scroll_confirmed_by_next_frame() {
        let mut t = k1();
        new_lines(&mut t, &["alpha message", "bravo message", "charlie message"]);
        let n = new_lines(&mut t, &["kilo message", "lima message", "mike message"]);
        assert!(n.is_empty());
        let n = new_lines(&mut t, &["lima message", "mike message", "november message"]);
        assert_eq!(n, vec!["kilo message", "lima message", "mike message", "november message"]);
        assert_eq!(t.resyncs, 1);
    }

    #[test]
    fn noisy_frames_do_not_double_count() {
        let mut t = k1();
        new_lines(&mut t, &["You gained 120 Base EXP", "Picked up Jellopy", "Server notice text"]);
        let n1 = new_lines(&mut t, &["Yuo gaimed 120 Base EXP", "Picked up Jelopy", "Server notlce text", "You gained 77 Base EXP"]);
        let n2 = new_lines(&mut t, &["You gained 120 Base EXP", "Picked up Jellopy", "Server notice text", "You gained 77 Base EXP"]);
        let all: Vec<String> = n1.into_iter().chain(n2).collect();
        assert_eq!(all, vec!["You gained 77 Base EXP"]);
    }

    #[test]
    fn resync_keeps_old_lines_old() {
        let mut t = k1();
        new_lines(&mut t, &["alpha 101 one", "bravo 202 two", "charlie 303 three", "delta 404 four"]);
        let n = new_lines(&mut t, &["charlie 303 three", "delta 404 four", "echo 505 five", "fox 606 six"]);
        assert_eq!(n.len(), 2);
        let n = new_lines(&mut t, &["ecbo 505 fjve", "foxx 606 six", "golf 707 seven", "hotel 808 eight"]);
        assert!(n.is_empty(), "{:?}", n);
        let n = new_lines(&mut t, &["golf 707 seven", "hotel 808 eight", "india 909 nine"]);
        assert_eq!(n, vec!["golf 707 seven", "hotel 808 eight", "india 909 nine"]);
    }

    #[test]
    fn full_scroll_with_same_template_is_all_new() {
        let mut t = k1();
        let e = |b: &str| format!("You gained {} Base EXP and 1,000 Job EXP.", b);
        let a = [e("48,215,300"), e("37,900,200"), e("48,215,300")];
        let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
        new_lines(&mut t, &a);
        let b = [e("61,442,700"), e("37,900,200"), e("61,442,700")];
        let b: Vec<&str> = b.iter().map(|s| s.as_str()).collect();
        assert!(new_lines(&mut t, &b).is_empty());
        let c = [e("37,900,200"), e("61,442,700"), e("48,215,300")];
        let c: Vec<&str> = c.iter().map(|s| s.as_str()).collect();
        let n = new_lines(&mut t, &c);
        assert_eq!(n.len(), 4, "{:?}", n);
    }

    #[test]
    fn empty_frame_keeps_baseline() {
        let mut t = k1();
        new_lines(&mut t, &["alpha message", "bravo message"]);
        assert!(new_lines(&mut t, &[] as &[&str]).is_empty());
        let n = new_lines(&mut t, &["alpha message", "bravo message", "charlie message"]);
        assert_eq!(n, vec!["charlie message"]);
    }

    #[test]
    fn many_new_lines_small_overlap() {
        let mut t = k1();
        new_lines(&mut t, &["l aaaaaa", "l bbbbbb", "l cccccc", "l dddddd", "l eeeeee", "l ffffff"]);
        let n = new_lines(&mut t, &["l eeeeee", "l ffffff", "l gggggg", "l hhhhhh", "l iiiiii", "l jjjjjj"]);
        assert_eq!(n, vec!["l gggggg", "l hhhhhh", "l iiiiii", "l jjjjjj"]);
    }

    #[test]
    fn readings_are_collected_across_frames() {
        let mut t = LineTracker::new(3);
        let e1 = "You gained 1,234 Base EXP";
        t.update(&["alpha message", "bravo message"], 0.0);
        let o = t.update(&["alpha message", "bravo message", e1], 1.0);
        assert_eq!(o.fresh, vec![e1]);
        assert!(o.finalized.is_empty());
        let o = t.update(&["alpha message", "bravo message", e1], 2.0);
        assert!(o.finalized.is_empty());
        let o = t.update(&["alpha message", "bravo message", e1], 3.0);
        assert_eq!(o.finalized.len(), 1);
        assert_eq!(o.finalized[0].readings.len(), 3);
        assert_eq!(o.finalized[0].first_seen, 1.0);
        assert!(t.flush().is_empty());
    }

    const A: &str = "2099' EXP received";
    const AJ: &str = "'384' Job EXP received";
    const B: &str = "837' EXP received";
    const BJ: &str = "'168' Job EXP received";

    #[test]
    fn unreadable_line_keeps_its_place() {
        let mut t = k1();
        new_lines(&mut t, &[A, AJ, A, AJ, B, BJ, B, BJ]);
        assert!(new_lines(&mut t, &[A, AJ, A, "", B, BJ, B, BJ]).is_empty());
        assert!(new_lines(&mut t, &[A, AJ, A, AJ, B, "~ ;", B, BJ]).is_empty());
        // One more B kill while a line above it is unreadable: exactly that kill is new.
        assert_eq!(new_lines(&mut t, &[A, "", B, BJ, B, BJ, B, BJ]), vec![B, BJ]);
    }

    #[test]
    fn newest_line_unreadable_at_first() {
        let mut t = k1();
        t.update(&[A, AJ, B, BJ], 0.0);
        let o = t.update(&[AJ, B, BJ, ""], 1.0);
        assert_eq!(o.fresh, vec![""]);
        assert!(o.finalized.is_empty());
        let o = t.update(&[AJ, B, BJ, A], 2.0);
        assert!(o.fresh.is_empty());
        assert_eq!(o.finalized.len(), 1);
        assert_eq!((o.finalized[0].readings.clone(), o.finalized[0].first_seen), (vec![A.to_string()], 1.0));
    }

    #[test]
    fn disagreeing_readings_wait_for_a_majority() {
        let mut t = LineTracker::new(3);
        t.update(&[A, AJ, B, BJ], 0.0);
        for (i, reading) in ["'416' Job EXP received", "'446' Job EXP received", "'O16' Job EXP received", "'416' Job EXP received"].iter().enumerate() {
            assert!(t.update(&[A, AJ, B, BJ, reading], 1.0 + i as f64).finalized.is_empty(), "{reading}");
        }
        let o = t.update(&[A, AJ, B, BJ, "'416' Job EXP received"], 5.0);
        assert_eq!(o.finalized.len(), 1);
        assert_eq!(o.finalized[0].readings.len(), 5);
    }

    #[test]
    fn periodic_box_never_overcounts() {
        // Eight identical kills fill the box with one repeating pair. Another identical kill leaves
        // the picture unchanged, so it cannot be seen, and none may be invented either.
        let mut t = k1();
        let full: Vec<&str> = [B, BJ].iter().cycle().take(16).copied().collect();
        new_lines(&mut t, &full);
        for _ in 0..3 {
            assert!(new_lines(&mut t, &full).is_empty());
        }
        let next: Vec<&str> = full[2..].iter().copied().chain([A, AJ]).collect();
        assert_eq!(new_lines(&mut t, &next), vec![A, AJ]);
    }

    #[test]
    fn scrolled_out_lines_are_finalized_early() {
        let mut t = LineTracker::new(5);
        t.update(&["aaa line", "bbb line"], 0.0);
        let o = t.update(&["bbb line", "ccc line"], 1.0);
        assert!(o.finalized.is_empty());
        let o = t.update(&["ccc line", "ddd line"], 2.0);
        assert!(o.finalized.is_empty());
        let o = t.update(&["ddd line", "eee line"], 3.0);
        let names: Vec<String> = o.finalized.iter().map(|f| f.readings[0].clone()).collect();
        assert_eq!(names, vec!["ccc line"]);
        let rest: Vec<String> = t.flush().iter().map(|f| f.readings[0].clone()).collect();
        assert_eq!(rest, vec!["ddd line", "eee line"]);
    }
}
