//! Where the tests find their pictures and recordings. They are real captures of game clients
//! and stay out of this repository: they live in the private repository `grindwatch-data`,
//! checked out next to this one, or wherever `GRINDWATCH_FIXTURES` points. Without them the tests
//! that need them are skipped.

use std::path::{Path, PathBuf};

/// The folder with the test data, if there is one.
pub fn dir() -> Option<PathBuf> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        std::env::var_os("GRINDWATCH_FIXTURES").filter(|v| !v.is_empty()).map(PathBuf::from),
        Some(here.join("..").join("grindwatch-data").join("fixtures")),
        Some(here.join("tests").join("fixtures")),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_dir())
}

/// The folder with the test data; only for tests that checked `dir` first
/// (`skip_without_fixtures!`).
pub fn path() -> PathBuf {
    dir().expect("Testdaten fehlen: grindwatch-data neben diesem Repository auschecken oder GRINDWATCH_FIXTURES setzen")
}

/// The test captures show the real character names; the code only knows stand-ins of the same
/// length. `echte-namen.json` in the test data (pairs of stand-in and real text, applied in
/// order) turns a stand-in into what the picture shows. Without it the text stays as it is.
pub fn real(text: &str) -> String {
    static PAIRS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    let pairs = PAIRS.get_or_init(|| {
        dir()
            .and_then(|d| std::fs::read_to_string(d.join("echte-namen.json")).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    });
    pairs.iter().fold(text.to_string(), |t, (stand_in, real)| t.replace(stand_in.as_str(), real))
}

/// Ends the test early when the test data is not there.
#[macro_export]
macro_rules! skip_without_fixtures {
    () => {
        if $crate::testdata::dir().is_none() {
            eprintln!("übersprungen: Testdaten fehlen (grindwatch-data neben diesem Repository auschecken oder GRINDWATCH_FIXTURES setzen)");
            return;
        }
    };
}
