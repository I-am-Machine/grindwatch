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

/// `a` shows less of `b` and nothing else: its words are some of `b`'s in their order (the last
/// one maybe cut short) and its digits a run of `b`'s. What is left of a line partly covered (a
/// damage number, the edge of a tooltip) or cut off by the OCR: "1056' E", "You got", "(1).".
fn part_of(a: &Line, b: &Line) -> bool {
    if a.letters.len() + a.digits.len() >= b.letters.len() + b.digits.len() || !b.digits.contains(a.digits.as_str()) {
        return false;
    }
    let mut words = b.letters.split(' ');
    let theirs: Vec<&str> = a.letters.split(' ').filter(|w| !w.is_empty()).collect();
    theirs.iter().enumerate().all(|(i, w)| if i + 1 == theirs.len() { words.any(|o| o.starts_with(w)) } else { words.any(|o| o == *w) })
}

/// Whether reading `part` is a fragment of line `line` (see `part_of`): "1056' E" of
/// "1056' EXP received".
pub fn fragment_of(part: &str, line: &str) -> bool {
    part_of(&Line::new(part.trim()), &Line::new(line.trim()))
}

/// One of two readings is a fragment of the other (`part_of`). Like an unreadable line it tells
/// nothing about which line is there: as a contradiction it would let a shift by one kill tie
/// with the lines in place in a frame of one repeated kill, and the fragment would count as a
/// new kill.
fn fragment(a: &Line, b: &Line) -> bool {
    part_of(a, b) || part_of(b, a)
}

/// Reading `r` backs line `l`: the same line, or a fragment of it.
fn backs(r: &Line, l: &Line) -> bool {
    same(r, l) || part_of(r, l)
}

/// Two different messages of one kind: they start with the same two words and go on
/// differently ("You got Jellopy (1)." and "You got Fluff (1)."). An OCR slip changes a letter
/// or a digit, an overlay leaves a fragment or foreign text; neither turns one pickup into
/// another.
fn kin(a: &Line, b: &Line) -> bool {
    let head = |l: &Line| -> Option<(String, String)> {
        let mut w = l.letters.split(' ');
        Some((w.next()?.to_string(), w.next()?.to_string()))
    };
    head(a).is_some_and(|h| head(b) == Some(h)) && !letters_similar(a, b, 0.8)
}

/// Lines of one kill at most (base EXP, job EXP, a pickup): how far up from the newest line
/// another message of the same kind (`kin`) in place means new lines came in.
const KILL_LINES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Alignment {
    o: i64,
    j0: usize,
    j1: usize,
    score: f64,
    strict: usize,
    /// Pairs that contradict this alignment, and the first line of the reading among them.
    bad: usize,
    bad_from: usize,
    overlap: usize,
    /// Lines of the reading (the first 64) that match the previous frame (or are a fragment of
    /// a line of it), that contradict a line of it two readings or more back, and that contradict
    /// it with another message of the same kind (`kin`) among the newest `KILL_LINES`, in this
    /// alignment.
    ok_at: u64,
    firm_bad_at: u64,
    kin_at: u64,
}

impl Alignment {
    /// The score against `other`: each contradiction with a line read so twice or more that
    /// `other`, shifted by at most one kill's lines against it, explains (it matches that line
    /// of the reading with a line of the previous frame, or finds it a fragment of one), and
    /// each one between two messages of the same kind near the newest line, costs two more. A
    /// misread does not turn a line into exactly the one a few lines further down, nor one
    /// pickup into another: in a frame that repeats one kill with its pickup, the next kill with
    /// another pickup changes only its newest line, and the lines in place would fit better than
    /// a shift by one kill (one more match, but three fewer lines to match). Fragments, foreign
    /// text and digit slips are neither, so an overlay never makes a shift win this way; a line
    /// of the previous frame read only once may itself be such a misread; and further away, a
    /// frame that repeats matches almost any line somewhere, the same tooltip over two lines too.
    fn against(&self, other: &Alignment) -> f64 {
        let explained = if self.o.abs_diff(other.o) <= KILL_LINES as u64 { self.firm_bad_at & other.ok_at } else { 0 };
        self.score - 2.0 * (explained | self.kin_at).count_ones() as f64
    }

    /// Higher score (`against` each other) wins. On a tie between two overlaps of `solid` lines
    /// or more the one with fewer contradictions wins, because repeated values let a wrong shift
    /// buy its mismatches back with extra matches; unless the other one keeps more lines in
    /// place and all its contradictions lie below the lines the first keeps, where that one sees
    /// new lines: then they are misreads (an overlay over the newest lines), not new lines that
    /// happen to repeat the ones they replace. Otherwise the larger overlap (fewer new lines)
    /// wins.
    fn beats(&self, other: &Alignment, solid: usize) -> bool {
        let (a, b) = (self.against(other), other.against(self));
        if (a - b).abs() > 1e-9 {
            return a > b;
        }
        if self.overlap.min(other.overlap) >= solid && self.bad != other.bad {
            let (few, many) = if self.bad < other.bad { (self, other) } else { (other, self) };
            let misread = many.j1 > few.j1 && many.bad_from > few.j1;
            return (self.bad < other.bad) != misread;
        }
        self.overlap > other.overlap
    }
}

/// What is known about the picture a reading was taken of, against the one read before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    Unknown,
    /// The same pixels: the same lines, read again.
    Same,
    /// Other pixels: something on screen changed.
    Changed,
}

/// Every shift `curr` can have against `prev` (`n` and `m` lines): from all of `curr` below
/// `prev` to all of it above.
fn shifts(n: usize, m: usize) -> std::ops::Range<i64> {
    n as i64 - m as i64..n as i64
}

/// The best of the `shifts` tried (see `LineTracker::read` for which); `solid` as in
/// `Alignment::beats`; `firm` tells which lines of `prev` two readings or more back (none
/// where it is shorter).
fn align(prev: &[Line], curr: &[Line], relaxed: bool, shifts: std::ops::Range<i64>, solid: usize, firm: &[bool]) -> Option<Alignment> {
    let n = prev.len() as i64;
    let m = curr.len() as i64;
    if n == 0 || m == 0 {
        return None;
    }
    let mut best: Option<Alignment> = None;
    for o in shifts {
        let j0 = 0.max(-o);
        let j1 = (m - 1).min(n - 1 - o);
        if j1 < j0 {
            continue;
        }
        let (mut score, mut strict, mut loose, mut bad, mut overlap) = (0.0f64, 0usize, 0usize, 0usize, 0usize);
        let (mut bad_from, mut ok_at, mut frag_at, mut firm_bad_at, mut kin_at) = (usize::MAX, 0u64, 0u64, 0u64, 0u64);
        let bit = |j: i64| if j < 64 { 1u64 << j } else { 0 };
        for j in j0..=j1 {
            let (p, c) = (&prev[(j + o) as usize], &curr[j as usize]);
            if p.is_blank() || c.is_blank() {
                continue;
            }
            if relaxed {
                overlap += 1;
                if p.digits == c.digits && letters_similar(p, c, 0.75) {
                    loose += 1;
                    score += 1.0;
                } else {
                    bad += 1;
                    score -= 1.0;
                }
                continue;
            }
            let firm = firm.get((j + o) as usize).copied().unwrap_or(false);
            if same(p, c) {
                overlap += 1;
                strict += 1;
                score += 1.0;
                ok_at |= bit(j);
            } else if fragment(p, c) {
                // No evidence for this alignment, but enough to explain another one's
                // contradiction there (see `Alignment::against`).
                frag_at |= bit(j);
            } else {
                overlap += 1;
                bad += 1;
                bad_from = bad_from.min(j as usize);
                if firm {
                    firm_bad_at |= bit(j);
                }
                if j + KILL_LINES as i64 >= m && kin(p, c) {
                    kin_at |= bit(j);
                }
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
        let cand = Alignment { o, j0: j0 as usize, j1: j1 as usize, score, strict: strict.max(loose), bad, bad_from, overlap, ok_at: ok_at | frag_at, firm_bad_at, kin_at };
        let better = best.map_or(true, |b| cand.beats(&b, solid));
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
    /// Lines no alignment can see: repeats of lines on screen that were added again while the
    /// picture stayed the same, known from elsewhere (one entry per line, its consensus text as
    /// the only reading). Never filled by the tracker itself, see `chatwins::ChatWins::mob_kills`.
    pub estimated: Vec<Finalized>,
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

    /// The reading that recurs most (earliest on ties), so one misread does not become what the
    /// next frame is aligned against. Readings count as the same line by their digits and
    /// similar letters: pickups like "You got Apple (1)." and "You got Fluff (1)." share their
    /// digits, and the one read more often is the one there. A fragment backs the line it is
    /// part of: a new line read first with something over it is the whole line once read so.
    /// Two of the last three readings outvote the older ones: a line does not change in place,
    /// so they show what the slot holds, and a slot taken for another line it was read as many
    /// times before (a kill missed under a garbled reading) does not stay that line, read again
    /// only a few times while the picture stands still.
    fn line(&self) -> &Line {
        fn best(seen: &[Line]) -> (&Line, usize) {
            let count = |l: &Line| seen.iter().filter(|o| backs(o, l)).count();
            seen[1..].iter().fold((&seen[0], count(&seen[0])), |b, l| if count(l) > b.1 { (l, count(l)) } else { b })
        }
        let n = self.seen.len();
        match best(&self.seen[n.saturating_sub(3)..]) {
            (l, c) if n >= 3 && c >= 2 => l,
            _ => best(&self.seen).0,
        }
    }

    /// Whether two readings or more back `line`: not one garbled reading taken for the line.
    fn firm(&self) -> bool {
        let l = self.line();
        self.seen.iter().filter(|o| backs(o, l)).count() >= 2
    }
}

#[derive(Debug)]
struct Open {
    readings: Vec<String>,
    first_seen: f64,
}

pub struct LineTracker {
    prev: Vec<Slot>,
    /// Slots of the reading `prev` came from: more than `prev` has lines when empty slots were
    /// left below them (a chat not full yet).
    prev_raw: usize,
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
            prev_raw: 0,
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

    /// Lines of the last frame.
    pub fn frame_lines(&self) -> usize {
        self.prev.len()
    }

    /// Whether the last reading fitted no line of the frame before and waits for another one to
    /// tell whether it shows the window (all lines new) or something passing over it.
    pub fn unsure(&self) -> bool {
        self.pending.is_some()
    }

    /// The last `p` lines of the last frame if it fills every slot read (no empty slot below
    /// its lines) and repeats itself with period `p`: each of them is also what the slots `p`,
    /// `2p`, ... above it show. Another `p` lines like those would leave such a frame
    /// unchanged, so no alignment can see them (see `periodic_box_never_overcounts`). The line
    /// read most often in the slots `p` apart is what they show if each of them was read so at
    /// least once: an unchanged picture is read only a few times, and the same misread twice in
    /// a slot read first shortly before must not hide the repeat for as long as the picture
    /// stands still. An unreadable slot fits any line. Nothing while the last reading did not
    /// fit the frame (a window over the chat): what it shows now is not known.
    pub fn repeat(&self, p: usize) -> Option<Vec<String>> {
        let n = self.prev.len();
        if n == 0 || n != self.prev_raw || p == 0 || p > n || self.pending.is_some() {
            return None;
        }
        let read = |s: &'_ Slot| -> Vec<Line> { s.seen.iter().filter(|l| !l.is_blank()).cloned().collect() };
        let mut unit = Vec::with_capacity(p);
        for c in n - p..n {
            let class: Vec<Vec<Line>> = (0..=c / p).map(|k| read(&self.prev[c - k * p])).collect();
            let all: Vec<&Line> = class.iter().flatten().collect();
            // The line read most often in these slots (the earliest on a tie).
            let support = |l: &Line| all.iter().filter(|o| backs(o, l)).count();
            let Some(line) = all.iter().copied().fold(None, |best: Option<&Line>, l| if best.map_or(true, |b| support(l) > support(b)) { Some(l) } else { best }) else {
                unit.push(String::new());
                continue;
            };
            if !class.iter().all(|r| r.is_empty() || r.iter().any(|o| backs(o, line))) {
                return None;
            }
            unit.push(line.raw.clone());
        }
        Some(unit)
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
                    // So does a fragment of it (not a reading without the stray text another one had).
                    if !line.is_blank() && (same(&line, slot.line()) || !part_of(&line, slot.line())) {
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
        self.read(curr_raw, now, Picture::Unknown)
    }

    /// Like `update`, knowing whether the picture changed since the last reading. The same
    /// pixels show the same lines read again: they are tried in place only (a frame of one
    /// repeated kill read once with a slip near its bottom aligns as well shifted by one kill,
    /// and the slip would count as a new kill). Other pixels mean something came in, or passed
    /// over the window: on a tie a shift without contradictions beats lines in place with one
    /// (a slip in the first reading after a kill must not hide the kill), unless the lines in
    /// place differ only where the shift sees new lines (`Alignment::beats`).
    pub fn read<S: AsRef<str>>(&mut self, curr_raw: &[S], now: f64, picture: Picture) -> UpdateOut {
        let mut out = UpdateOut::default();
        let raw = curr_raw.len();
        let mut curr: Vec<Line> = curr_raw.iter().map(|s| Line::new(s.as_ref().trim())).collect();
        while curr.len() > self.prev.len() && curr.last().map_or(false, Line::is_blank) {
            curr.pop();
        }
        if curr.iter().all(Line::is_blank) {
            return out;
        }
        if self.prev.is_empty() {
            self.prev = curr.into_iter().map(|line| Slot::new(self.new_id(), line)).collect();
            self.prev_raw = raw;
            self.pending = None;
            return out;
        }
        // Empty slots below the last frame's lines: the chat was not full, so its first line was
        // the top one read, and nothing can come in above it (a bigger part read would show
        // older lines there, so only for as many slots or fewer). Otherwise a chat of one
        // repeated kill growing by another one aligns as well or better with the new lines put
        // above the old ones, and nothing is counted.
        let top_fixed = self.prev.len() < self.prev_raw && raw <= self.prev_raw;
        let (n, m) = (self.prev.len(), curr.len());
        let tried = match (picture, top_fixed) {
            (Picture::Same, _) => 0..1,
            (_, true) => shifts(n, m).start.max(0)..n as i64,
            (_, false) => shifts(n, m),
        };
        let solid = if picture == Picture::Changed { 2 } else { 3 };
        let prev_lines: Vec<Line> = self.prev.iter().map(|s| s.line().clone()).collect();
        let firm: Vec<bool> = self.prev.iter().map(Slot::firm).collect();
        if let Some(a) = align(&prev_lines, &curr, false, tried, solid, &firm) {
            if self.pending.take().is_some() {
                self.dropped_glitches += 1;
            }
            let base = std::mem::take(&mut self.prev);
            self.prev = self.slots_from(&base, curr, Some(a), now, &mut out);
            self.prev_raw = raw;
        } else if let Some(pend) = self.pending.take() {
            match align(&pend, &curr, false, shifts(pend.len(), curr.len()), 3, &[]) {
                Some(a2) if a2.strict == a2.overlap && (a2.overlap >= 2 || pend.len() == 1) => {
                    self.resyncs += 1;
                    let r = align(&prev_lines, &pend, true, shifts(prev_lines.len(), pend.len()), 3, &firm);
                    let base = std::mem::take(&mut self.prev);
                    let mid = self.slots_from(&base, pend, r, now, &mut out);
                    self.prev = self.slots_from(&mid, curr, Some(a2), now, &mut out);
                    self.prev_raw = raw;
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

    /// Slots as `chatbox::slot_lines` returns them: `lines`, then empty slots up to `slots`.
    fn slots(lines: &[&'static str], slots: usize) -> Vec<&'static str> {
        let mut v = lines.to_vec();
        v.resize(slots, "");
        v
    }

    #[test]
    fn a_chat_not_full_grows_at_the_bottom() {
        // Empty at login, then the same kill again and again: each one comes in below the last.
        let mut t = k1();
        new_lines(&mut t, &slots(&[B, BJ], 16));
        assert_eq!(new_lines(&mut t, &slots(&[B, BJ, B, BJ], 16)), vec![B, BJ]);
        assert_eq!(new_lines(&mut t, &slots(&[B, BJ, B, BJ, B, BJ], 16)), vec![B, BJ]);
        assert_eq!(t.repeat(2), None, "noch nicht voll: der nächste Kill ist zu sehen");
        // A battle log of five lines fills up: the third kill pushes its first line out.
        let mut t = k1();
        new_lines(&mut t, &slots(&[B, BJ], 5));
        assert_eq!(new_lines(&mut t, &slots(&[B, BJ, B, BJ], 5)), vec![B, BJ]);
        assert_eq!(new_lines(&mut t, &[BJ, B, BJ, B, BJ]), vec![B, BJ]);
        assert_eq!(t.repeat(2), Some(vec![B.to_string(), BJ.to_string()]));
        assert!(new_lines(&mut t, &[BJ, B, BJ, B, BJ]).is_empty());
    }

    #[test]
    fn a_bigger_part_read_shows_old_lines_above() {
        // Six slots read, the newest one unreadable; then ten: the four above are old ones.
        let mut t = k1();
        new_lines(&mut t, &["a1 line", "a2 line", "a3 line", "a4 line", "a5 line", ""]);
        let n = new_lines(&mut t, &["z1 line", "z2 line", "z3 line", "z4 line", "a1 line", "a2 line", "a3 line", "a4 line", "a5 line", "a6 line"]);
        assert_eq!(n, vec!["a6 line"]);
    }

    /// How a line looks when something passes over the chat while it is read: its first seven
    /// characters, a word lost, foreign text (a tooltip), its digits only, a digit off.
    fn garbled(l: &str) -> Vec<String> {
        let digits: String = l.chars().filter(char::is_ascii_digit).collect();
        let slip: String = l.chars().map(|c| if c == '8' { '9' } else { c }).collect();
        let slip = if slip == l { l.replacen('1', "7", 1) } else { slip };
        vec![l.chars().take(7).collect(), l.replacen("EXP ", "", 1).replacen("got ", "", 1), "Weight 10 / Price 2,000z".into(), digits, slip]
    }

    #[test]
    fn a_line_garbled_in_a_repeating_frame_is_no_kill() {
        // The picture changed (a damage number over the battle log) without new lines, and one
        // line of a frame of one repeated kill reads differently: the frame stays where it is
        // (a shift by one kill fits as well), nothing new comes of it.
        let x = "You got Jellopy (1).";
        for frame in [[BJ, x, B, BJ, x], [BJ, B, BJ, B, BJ]] {
            for j in 0..frame.len() {
                for g in garbled(frame[j]) {
                    let mut t = k1();
                    t.read(&frame, 0.0, Picture::Unknown);
                    t.read(&frame, 1.0, Picture::Same);
                    let mut read = frame;
                    read[j] = &g;
                    let o = t.read(&read, 2.0, Picture::Changed);
                    assert!(o.fresh.is_empty(), "{frame:?}, Zeile {j} als {g:?}: {:?}", o.fresh);
                    assert!(t.read(&frame, 3.0, Picture::Changed).fresh.is_empty(), "{frame:?}, Zeile {j} als {g:?}, danach");
                }
            }
        }
    }

    #[test]
    fn a_kill_scrolling_a_pickup_out_still_counts() {
        // Two kills of one monster below a pickup, then a third: the pickup goes out at the top,
        // and the frame is the same kill again and again. The lines in place differ only at the
        // top, which the shift by one kill explains: one kill came in.
        let x = "You got Jellopy (1).";
        let mut t = k1();
        new_lines(&mut t, &[x, B, BJ, B, BJ]);
        assert_eq!(t.read(&[BJ, B, BJ, B, BJ], 1.0, Picture::Changed).fresh, vec![B, BJ]);
        // Another monster's job line goes out at the top.
        let mut t = k1();
        new_lines(&mut t, &[AJ, B, BJ, B, BJ]);
        assert_eq!(t.read(&[BJ, B, BJ, B, BJ], 1.0, Picture::Changed).fresh, vec![B, BJ]);
    }

    #[test]
    fn another_pickup_in_place_is_the_next_kill() {
        // The same kill with the same pickup twice, then once more with another pickup, read
        // after both came in: only the last line differs from before, but it is three new lines.
        let (x, y) = ("You got Jellopy (1).", "You got Empty Bottle (1).");
        let mut t = k1();
        new_lines(&mut t, &[BJ, x, B, BJ, x]);
        assert_eq!(t.read(&[BJ, x, B, BJ, y], 1.0, Picture::Changed).fresh, vec![B, BJ, y]);
        // Ten lines read of a bigger chat, the frame repeating the same pickup.
        let mut t = k1();
        new_lines(&mut t, &[x, B, BJ, x, B, BJ, x, B, BJ, x]);
        assert_eq!(t.read(&[x, B, BJ, x, B, BJ, x, B, BJ, y], 1.0, Picture::Changed).fresh, vec![B, BJ, y]);
        // Ten lines, another pickup further up, where the shift reads it.
        let mut t = k1();
        new_lines(&mut t, &[x, B, BJ, x, B, BJ, y, B, BJ, x]);
        assert_eq!(new_lines(&mut t, &[x, B, BJ, y, B, BJ, x, B, BJ, y]), vec![B, BJ, y]);
        // A digit misread in place stays a misread.
        let mut t = k1();
        new_lines(&mut t, &[BJ, x, B, BJ, x]);
        assert!(new_lines(&mut t, &[BJ, x, B, BJ, "You got Jellopy (7)."]).is_empty());
    }

    #[test]
    fn a_window_over_the_chat_is_no_repeat() {
        // A frame of one repeated kill, then the inventory over the chat: the reading fits
        // nowhere, and while it does not, the window shows no repeat.
        let mut t = k1();
        new_lines(&mut t, &[BJ, B, BJ, B, BJ]);
        assert!(t.repeat(2).is_some());
        assert!(new_lines(&mut t, &["Inventory", "Item Etc Equip", "Jellopy 12", "Fluff 3", "Weight 1200 / 4300"]).is_empty());
        assert_eq!(t.repeat(2), None);
        new_lines(&mut t, &[BJ, B, BJ, B, BJ]);
        assert!(t.repeat(2).is_some());
    }

    #[test]
    fn a_repeating_frame_and_its_period() {
        let mut t = k1();
        let x = "You got Jellopy (1).";
        let unit = |v: &[&str]| Some(v.iter().map(|l| l.to_string()).collect::<Vec<_>>());
        new_lines(&mut t, &[BJ, x, B, BJ, x]);
        assert_eq!((t.repeat(1), t.repeat(2), t.repeat(3)), (None, None, unit(&[B, BJ, x])));
        // An unreadable line fits any.
        let mut t = k1();
        new_lines(&mut t, &[B, BJ, "", BJ, B, BJ]);
        assert_eq!(t.repeat(2), unit(&[B, BJ]));
        let mut t = k1();
        new_lines(&mut t, &[A, AJ, B, BJ, B, BJ]);
        assert_eq!(t.repeat(2), None);
        // The first reading of a slot misread, the second right: still a repeat (by the other
        // slots' readings), of the right line.
        let mut t = k1();
        new_lines(&mut t, &[BJ, "1057' EXP received", BJ, B, BJ]);
        new_lines(&mut t, &[BJ, B, BJ, B, BJ]);
        assert_eq!(t.repeat(2), unit(&[B, BJ]));
        // A slot that reads another line most of the time is no repeat.
        let mut t = k1();
        new_lines(&mut t, &[BJ, A, BJ, B, BJ]);
        new_lines(&mut t, &[BJ, A, BJ, B, BJ]);
        assert_eq!(t.repeat(2), None);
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
