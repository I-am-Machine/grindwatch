//! Feeds a scrolling battle log with item lines through the tracker and prints the pickups.
use grindwatch::character::{CharRuntime, TickInput};
use grindwatch::parser::ExpParser;

fn main() {
    let all: Vec<String> = (0..60)
        .flat_map(|k| {
            let mut v = vec![format!("{}' EXP received", 500 + k * 7), format!("'{}' Job EXP received", 100 + k)];
            if k % 5 == 2 {
                v.push(format!("You got {} (1).", if k % 10 == 2 { "Fly Wing" } else { "Monster's Feed" }));
            }
            v
        })
        .collect();
    let parser = ExpParser::new(&Default::default()).unwrap();
    let table = grindwatch::exptable::ExpTable::new();
    let mut rt = CharRuntime::default();
    let mut level = 66;
    let mut picked = Vec::new();
    let mut t = 0.0;
    for end in 16..=all.len() {
        // The box shows the last 16 lines; every new line is read three times.
        for _ in 0..3 {
            let shown: Vec<String> = all[end - 16..end].to_vec();
            rt.tick(TickInput { now: t, ocr_lines: Some(&shown), bar: None }, &parser, &table, 300.0, &mut level);
            for (r, exp) in &rt.last_finalized {
                if exp.is_none() {
                    if let Some(p) = grindwatch::loot::vote_pickup(r) {
                        picked.push(p);
                    }
                }
            }
            t += 2.0;
        }
    }
    let expected = all[16..].iter().filter(|l| l.starts_with("You got")).count();
    println!("expected {} pickups after the first screen, got {}: {:?}", expected, picked.len(), picked);
    println!("exp lines counted {}", rt.session.lines);
}
