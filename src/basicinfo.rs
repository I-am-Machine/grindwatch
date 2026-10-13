//! The big "Basic Information" window. Alt+V switches the character window at the top left
//! between the small HUD line ("Lv.53 Name" over the HP and SP bars, see `names` and `vitals`)
//! and this window: name, job, HP and SP with their numbers and percentages, base and job level,
//! weight and Zeny, as dark text on a light window. The player may drag it anywhere, so it is
//! found by its title in the whole picture, and read by OCR.

use crate::vitals::Vital;
use crate::TextLine;

/// The window around its title line: left of the title text, above it, and its size (the window
/// is about 220 x 130 px; a little room on every side).
pub const FROM_TITLE: (i32, i32) = (-28, -12);
pub const SIZE: (u32, u32) = (250, 150);
/// Rows of text closer than this (centre to centre) are one row.
const ROW_GAP: f32 = 6.0;
/// The window's rows lie below the title within this distance, and left of its right edge.
const BODY_H: f32 = 135.0;
const BODY_W: f32 = 215.0;

/// What the window shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Basic {
    pub name: String,
    pub level: Option<u32>,
    pub hp: Option<Vital>,
    pub sp: Option<Vital>,
    pub weight: Option<(u32, u32)>,
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

/// The title line, "Basic Information" as OCR reads it ("Basic lnformation", "BasicInformation").
pub fn title(lines: &[TextLine]) -> Option<&TextLine> {
    lines.iter().find(|l| {
        let s = squash(&l.text);
        let s = s.trim_start_matches('o').trim_start_matches('e');
        s.len() >= 12 && strsim::levenshtein(&s[..s.len().min(16)], "basicinformation") <= 3
    })
}

/// Lines of the window body below `t`, joined into rows (OCR may split one row into pieces: "HP",
/// "2979 / 3428", "86%"), top to bottom, each row's pieces left to right.
fn rows<'a>(lines: &'a [TextLine], t: &TextLine) -> Vec<(f32, String)> {
    let top = t.y + t.h;
    let (left, right) = (t.x - 30.0, t.x + BODY_W);
    let mut body: Vec<&'a TextLine> = lines
        .iter()
        .filter(|l| {
            let cy = l.y + l.h / 2.0;
            cy > top && cy < top + BODY_H && l.x + l.w > left && l.x < right && !std::ptr::eq(*l, t)
        })
        .collect();
    body.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)));
    let mut out: Vec<(f32, Vec<&TextLine>)> = Vec::new();
    for l in body {
        let cy = l.y + l.h / 2.0;
        match out.last_mut() {
            Some((y, row)) if cy - *y <= ROW_GAP => row.push(l),
            _ => out.push((cy, vec![l])),
        }
    }
    out.into_iter()
        .map(|(y, mut row)| {
            row.sort_by(|a, b| a.x.total_cmp(&b.x));
            (y, row.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" "))
        })
        .collect()
}

/// A number as OCR reads the window's digits (thousands separators, O for 0, l for 1).
fn number(s: &str) -> Option<u32> {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '0'..='9' => out.push(c),
            'O' | 'o' | 'D' => out.push('0'),
            'l' | 'I' | '|' | 'i' => out.push('1'),
            'S' => out.push('5'),
            'B' => out.push('8'),
            ',' | '.' | '\'' => {}
            _ => return None,
        }
    }
    out.parse().ok()
}

/// "2979 / 3428 86%" after the label: both numbers, checked against the percentage the window
/// prints next to them (the game drops the fraction), so a misread digit is no reading.
fn vital(row: &str) -> Option<Vital> {
    let text: String = row.chars().skip_while(|c| c.is_ascii_alphabetic()).collect();
    let (a, rest) = text.split_once('/')?;
    let cur = number(a.split_whitespace().last()?)?;
    let mut words = rest.split_whitespace();
    let max = number(words.next()?)?;
    let pct = words.collect::<String>();
    let pct = number(pct.trim_end_matches('%').trim_end_matches(|c: char| !c.is_ascii_digit()))?;
    if max == 0 || cur > max {
        return None;
    }
    (cur as u64 * 100 / max as u64 == pct as u64).then_some(Vital { cur, max })
}

/// The level after "Lv" in "Base Lv.60" ("Base Ly. 60", "BaseLv.6O").
fn level(row: &str) -> Option<u32> {
    let s = row.replace(' ', "");
    let at = s.find("Lv").or_else(|| s.find("Ly")).or_else(|| s.find("LV"))?;
    let digits: String = s[at + 2..].trim_start_matches(['.', ',', ':']).chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    number(&digits).filter(|l| (1..=999).contains(l))
}

/// "Weight: 594 / 2900 Zeny: 29,855": the weight and the most the character can carry.
fn weight(row: &str) -> Option<(u32, u32)> {
    let at = row.to_ascii_lowercase().find("ght")?;
    let rest = row[at + 3..].trim_start_matches([':', ';', ' ']);
    let (a, b) = rest.split_once('/')?;
    let cur = number(a.trim())?;
    let max = number(b.split_whitespace().next()?)?;
    (max > 0 && cur <= 2 * max).then_some((cur, max))
}

/// Reads the window from OCR lines of a picture that holds it; `None` without its title.
/// The first row under the title is the name, the second the job.
pub fn parse(lines: &[TextLine]) -> Option<Basic> {
    let t = title(lines)?;
    let rows = rows(lines, t);
    let name = rows.first()?.1.trim().to_string();
    let starts = |r: &&(f32, String), p: &str| squash(&r.1).starts_with(p);
    let find = |p: &str| rows.iter().skip(2).find(|r| starts(r, p)).map(|r| r.1.as_str());
    Some(Basic {
        name,
        level: find("base").and_then(level),
        hp: find("hp").and_then(vital),
        sp: find("sp").and_then(vital),
        weight: rows.iter().find(|r| squash(&r.1).contains("weight") || squash(&r.1).contains("welght")).and_then(|r| weight(&r.1)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f32, y: f32, w: f32) -> TextLine {
        TextLine { text: text.into(), x, y, w, h: 11.0 }
    }

    /// The window of a friend's client as Windows OCR splits it: the title, name and job, the
    /// bars in pieces, both levels and the weight row (frame pixels).
    fn window(dx: f32, dy: f32) -> Vec<TextLine> {
        let l = |t: &str, x: f32, y: f32, w: f32| line(t, x + dx, y + dy, w);
        vec![
            l("Inventory", 120.0, 4.0, 60.0),
            l("Basic Information", 22.0, 5.0, 92.0),
            l("Raging", 14.0, 24.0, 38.0),
            l("Priest", 13.0, 38.0, 32.0),
            l("HP", 22.0, 54.0, 14.0),
            l("2979 / 3428", 76.0, 54.0, 60.0),
            l("86%", 176.0, 54.0, 22.0),
            l("SP", 22.0, 68.0, 14.0),
            l("666 / 726", 82.0, 68.0, 50.0),
            l("91%", 176.0, 68.0, 22.0),
            l("Base Lv.60", 22.0, 88.0, 56.0),
            l("Job Lv.61", 22.0, 100.0, 50.0),
            l("Weight: 594 / 2900 Zeny: 29,855", 62.0, 120.0, 160.0),
            // Chat text further down and other windows to the right are not the window.
            l("Magnus received 205 damage.", 10.0, 600.0, 160.0),
            l("Raging : hi", 300.0, 30.0, 60.0),
        ]
    }

    #[test]
    fn reads_the_big_window_anywhere() {
        let want = Basic {
            name: "Raging".into(),
            level: Some(60),
            hp: Some(Vital { cur: 2979, max: 3428 }),
            sp: Some(Vital { cur: 666, max: 726 }),
            weight: Some((594, 2900)),
        };
        assert_eq!(parse(&window(0.0, 0.0)), Some(want.clone()));
        // Dragged to the middle of the screen.
        assert_eq!(parse(&window(700.0, 380.0)), Some(want));
        // No title, no window (the small HUD line shows "Lv.53 Name").
        assert_eq!(parse(&[line("Lv.53 I-Loot-Everything", 47.0, 5.0, 160.0)]), None);
    }

    #[test]
    fn misreads_are_no_values() {
        let mut w = window(0.0, 0.0);
        // OCR joins a row and slips on letters: still read.
        w.retain(|l| !l.text.starts_with("HP") && !l.text.starts_with("2979") && !l.text.starts_with("86"));
        w.push(line("HP 2979 / 3428 86%", 22.0, 54.0, 180.0));
        w[1].text = "Basic lnformation".into();
        w.iter_mut().find(|l| l.text.starts_with("Base")).unwrap().text = "BaseLy. 6O".into();
        let b = parse(&w).unwrap();
        assert_eq!((b.name.as_str(), b.level, b.hp), ("Raging", Some(60), Some(Vital { cur: 2979, max: 3428 })));
        // A digit misread: the percentage disagrees, no HP.
        w.iter_mut().find(|l| l.text.starts_with("HP")).unwrap().text = "HP 2079 / 3428 86%".into();
        assert_eq!(parse(&w).unwrap().hp, None);
        assert_eq!(vital("SP 0 / 726 0%"), Some(Vital { cur: 0, max: 726 }));
        assert_eq!(vital("SP 666 / 726"), None);
        assert_eq!(weight("Weight: 1,234 / 2900 Zeny: 5"), Some((1234, 2900)));
        assert_eq!(level("Base Lv. 99"), Some(99));
    }
}
