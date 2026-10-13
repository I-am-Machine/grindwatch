use grindwatch::parser::{ExpParser, ParserConfig};
fn main() {
    let p = ExpParser::new(&ParserConfig::default()).unwrap();
    let path = std::env::args().nth(1).unwrap();
    let want: Vec<u64> = std::env::args().skip(2).map(|s| s.parse().unwrap()).collect();
    let ocr: Vec<Vec<String>> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for (i, f) in ocr.iter().enumerate() {
        for l in f {
            if let Some(g) = p.parse(l) {
                if g.base == want[0] && g.job == want[1] && seen.insert(l.clone()) {
                    println!("t={} {:?}", i, l);
                }
            }
        }
    }
}
