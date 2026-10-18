//! Which Windows OCR language reads the game.
//!
//! The game text is English. Windows ships an OCR model per installed language; every model for a
//! Latin-script language reads English letters, digits and punctuation, so a German, French,
//! Polish or Portuguese Windows works without adding English. Models for other scripts
//! (Cyrillic, Greek, Arabic, Chinese, Japanese, Korean) turn Latin letters into their own and are
//! never used.

use crate::{tr, trf};

/// Primary language subtags whose OCR model reads a script other than Latin.
const NON_LATIN: [&str; 16] = ["ar", "be", "bg", "el", "fa", "he", "hi", "ja", "ka", "kk", "ko", "mk", "ru", "th", "uk", "zh"];

/// Whether the OCR model for `tag` reads Latin script. `script` is the ISO 15924 code Windows
/// reports for the language ("Latn", "Cyrl"); when it is empty the tag decides.
pub fn is_latin(tag: &str, script: &str) -> bool {
    if !script.trim().is_empty() {
        return script.trim().eq_ignore_ascii_case("latn");
    }
    let lower = tag.to_ascii_lowercase();
    let primary = lower.split(['-', '_']).next().unwrap_or("");
    if lower.split(['-', '_']).any(|p| p == "latn") {
        return true;
    }
    // Serbian without a script is Cyrillic in Windows' OCR.
    !(NON_LATIN.contains(&primary) || primary == "sr" || lower.split(['-', '_']).any(|p| p == "cyrl" || p == "arab"))
}

/// The OCR languages to try, best first: the configured one (unless "auto"), English, then every
/// other installed Latin-script language in Windows' order. `available` holds (tag, script) of the
/// installed OCR languages.
pub fn candidates(configured: &str, available: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |t: &str| {
        if !t.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
            out.push(t.to_string());
        }
    };
    let configured = configured.trim();
    if !configured.is_empty() && !configured.eq_ignore_ascii_case("auto") {
        push(configured);
    }
    let english = |t: &str| t.to_ascii_lowercase() == "en" || t.to_ascii_lowercase().starts_with("en-");
    // en-US and en-GB are tried even when not listed: Windows resolves them to any English model.
    push("en-US");
    push("en-GB");
    for (tag, _) in available.iter().filter(|(t, _)| english(t)) {
        push(tag);
    }
    for (tag, _) in available.iter().filter(|(t, s)| !english(t) && is_latin(t, s)) {
        push(tag);
    }
    out
}

/// Why no OCR could be created, as one sentence in the player's language for the status and the
/// self-test.
pub fn missing_reason(available: &[(String, String)]) -> String {
    if available.is_empty() {
        tr!("Windows hat auf diesem PC keine Texterkennung (OCR) installiert.").into()
    } else {
        let tags: Vec<&str> = available.iter().map(|(t, _)| t.as_str()).collect();
        trf!("Die installierte Windows-Texterkennung ({}) liest keine lateinische Schrift, das Spiel ist aber englisch.", tags.join(", "))
    }
}

/// Title of the notice shown when no OCR is available.
pub fn missing_title() -> &'static str {
    tr!("Texterkennung von Windows fehlt")
}

/// What the user can do, following Microsoft's steps for adding a language
/// (support.microsoft.com, "Sprachpakete für Windows"). The added language brings its OCR model;
/// Windows itself stays in its language.
pub fn missing_steps() -> &'static str {
    tr!("Ohne die Texterkennung kann der Tracker keine Namen und keine Kampfmeldung lesen. \
So fügst du Englisch hinzu, Windows bleibt dabei in deiner Sprache:\n\
1. Start > Einstellungen > Zeit und Sprache > Sprache und Region öffnen (im Tracker auch über den Knopf unter diesem Hinweis).\n\
2. Bei „Bevorzugte Sprachen“ auf „Sprache hinzufügen“ klicken.\n\
3. „Englisch (Vereinigte Staaten)“ wählen und „Weiter“ klicken.\n\
4. „Als meine Windows-Anzeigesprache festlegen“ nicht auswählen, dann „Installieren“.\n\
5. Warten, bis Windows fertig ist. Der Tracker bemerkt es von selbst, sonst den Tracker einmal neu starten.\n\
Unter Windows 10 heißt der Weg: Einstellungen > Zeit und Sprache > Sprache > „Bevorzugte Sprache hinzufügen“.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn langs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter().map(|(t, s)| (t.to_string(), s.to_string())).collect()
    }

    #[test]
    fn latin_scripts() {
        assert!(is_latin("de-DE", "Latn"));
        assert!(!is_latin("ru-RU", "Cyrl"));
        assert!(is_latin("pl-PL", ""));
        assert!(is_latin("pt-BR", ""));
        assert!(is_latin("sr-Latn-RS", ""));
        assert!(!is_latin("sr-Cyrl-RS", ""));
        assert!(!is_latin("sr", ""));
        assert!(!is_latin("zh-Hans-CN", ""));
        assert!(!is_latin("ja", ""));
        assert!(!is_latin("el-GR", ""));
        assert!(is_latin("tr-TR", ""));
    }

    #[test]
    fn english_first_then_latin_profile_languages() {
        let german = langs(&[("de-DE", "Latn")]);
        assert_eq!(candidates("auto", &german), vec!["en-US", "en-GB", "de-DE"]);
        let mixed = langs(&[("ru-RU", "Cyrl"), ("fr-FR", "Latn"), ("en-AU", "Latn"), ("ja", "Jpan")]);
        assert_eq!(candidates("auto", &mixed), vec!["en-US", "en-GB", "en-AU", "fr-FR"]);
        // Only non-Latin models: English is still tried (Windows may resolve it), nothing else.
        let russian = langs(&[("ru-RU", "Cyrl")]);
        assert_eq!(candidates("", &russian), vec!["en-US", "en-GB"]);
        assert!(missing_reason(&russian).contains("ru-RU"));
        assert!(missing_reason(&[]).contains("keine Texterkennung"));
    }

    #[test]
    fn configured_language_comes_first_and_is_not_repeated() {
        let v = langs(&[("de-DE", "Latn"), ("en-US", "Latn")]);
        assert_eq!(candidates("de-DE", &v), vec!["de-DE", "en-US", "en-GB"]);
        assert_eq!(candidates("EN-us", &v), vec!["EN-us", "en-GB", "de-DE"]);
    }
}
