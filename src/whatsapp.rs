//! WhatsApp messages through CallMeBot (free for personal use): the player sends the CallMeBot
//! number one WhatsApp message and gets an API key back, the tracker then sends text messages to
//! the player's own number. Network goes only to api.callmebot.com and only with a number and key
//! the user entered. The key is part of every request URL, so no URL, transport error text or key
//! ever goes into an error message, a log or the UI. Pictures cannot be sent this way.

use crate::telegram::{self, TgError};
use crate::{tr, trf};
use std::time::Duration;

pub const API: &str = "https://api.callmebot.com";
/// The CallMeBot number the activation message goes to, and the message (CallMeBot's own words,
/// the same in every language).
pub const BOT_NUMBER: &str = "+34 644 26 33 77";
pub const ACTIVATE_TEXT: &str = "I allow callmebot to send me messages";

/// The test message in the player's language.
pub fn test_text() -> &'static str {
    tr!("✅ Grindwatch: Testnachricht. Die Benachrichtigungen kommen hier an.")
}
/// Longest wait for one request (CallMeBot can be slow).
pub const TIMEOUT: Duration = Duration::from_secs(20);
const RETRY_PAUSE: Duration = Duration::from_secs(3);
/// Longest text sent (it travels in the URL).
const MAX_TEXT: usize = 1500;

#[derive(Clone, Debug, PartialEq)]
pub enum WaError {
    /// The number has no country code or is no phone number.
    PhoneFormat,
    /// The key is empty or holds other characters than letters and digits.
    KeyFormat,
    /// CallMeBot does not know the key for this number.
    BadKey,
    /// CallMeBot asks to wait (too many messages).
    Busy,
    Offline,
    Timeout,
    Tls,
    Server(u16),
    /// Any other answer: status and CallMeBot's words (without key).
    Answer(u16, String),
}

impl WaError {
    pub fn transient(&self) -> bool {
        matches!(self, WaError::Offline | WaError::Timeout | WaError::Server(_))
    }

    /// Plain words for the settings page, in the player's language (German in the code).
    pub fn german(&self) -> String {
        match self {
            WaError::PhoneFormat => tr!("Die Handynummer bitte mit Ländervorwahl eingeben, z. B. +49 151 12345678 (Deutschland) oder +43 … (Österreich).").into(),
            WaError::KeyFormat => tr!("Das sieht nicht wie ein CallMeBot-Key aus. Er besteht nur aus Ziffern (manchmal auch Buchstaben) und steht in der Antwort von CallMeBot nach „APIKEY is“.").into(),
            WaError::BadKey => trf!(
                "CallMeBot kennt diesen Key für diese Nummer nicht. Nummer und Key prüfen, oder in WhatsApp an {} noch einmal „{}“ schicken und den neuen Key einfügen.",
                BOT_NUMBER,
                ACTIVATE_TEXT
            ),
            WaError::Busy => tr!("CallMeBot bremst gerade (zu viele Nachrichten). In ein paar Minuten noch mal versuchen.").into(),
            WaError::Offline => tr!("Keine Verbindung zu CallMeBot: kein Internet, oder api.callmebot.com ist nicht erreichbar.").into(),
            WaError::Timeout => tr!("CallMeBot antwortet nicht (Zeitüberschreitung). Später noch mal versuchen.").into(),
            WaError::Tls => tr!("Sichere Verbindung zu CallMeBot fehlgeschlagen (Zertifikat). Datum und Uhrzeit des PCs prüfen; manche Virenscanner stören hier.").into(),
            WaError::Server(code) => trf!("CallMeBot hat gerade Probleme (Fehler {}). Später noch mal versuchen.", code),
            WaError::Answer(code, words) => trf!("CallMeBot meldet ({}): {}", code, words),
        }
    }
}

impl From<TgError> for WaError {
    fn from(e: TgError) -> Self {
        match e {
            TgError::Timeout => WaError::Timeout,
            TgError::Tls => WaError::Tls,
            _ => WaError::Offline,
        }
    }
}

/// The number in international form "+491511234567" from what the player typed: spaces,
/// dashes, slashes, dots and brackets are dropped, a leading "00" becomes "+". Without a
/// country code (a leading single 0) it is refused: the country is not known.
pub fn clean_phone(input: &str) -> Option<String> {
    let t: String = input.trim().chars().filter(|c| !matches!(c, ' ' | '-' | '/' | '.' | '(' | ')' | '\u{a0}')).collect();
    let digits = if let Some(r) = t.strip_prefix('+') {
        r
    } else if let Some(r) = t.strip_prefix("00") {
        r
    } else {
        return None;
    };
    // "+49 (0)151 …": the (0) is not dialled from abroad.
    let digits = if digits.starts_with("490") { format!("49{}", &digits[3..]) } else { digits.to_string() };
    (digits.chars().all(|c| c.is_ascii_digit()) && (8..=15).contains(&digits.len()) && !digits.starts_with('0')).then(|| format!("+{}", digits))
}

/// The key from pasted text ("Your APIKEY is 123123." or just the digits).
pub fn clean_key(input: &str) -> Option<String> {
    let t = input.trim();
    let t = match t.to_lowercase().find("apikey is") {
        Some(i) => &t[i + "apikey is".len()..],
        None => t,
    };
    let k = t.trim().trim_matches(|c: char| !c.is_ascii_alphanumeric());
    (!k.is_empty() && k.len() <= 64 && k.chars().all(|c| c.is_ascii_alphanumeric())).then(|| k.to_string())
}

/// Percent-encoding for a query value (UTF-8, everything but unreserved characters).
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// CallMeBot answers with a small HTML page that repeats number and text, then says what
/// happened. Errors come with status 203 ("APIKey is invalid…").
pub fn parse_send(status: u16, body: &str, text: &str, key: &str) -> Result<(), WaError> {
    let mut plain = String::new();
    let mut in_tag = false;
    for c in body.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                plain.push(' ');
            }
            c if !in_tag => plain.push(c),
            _ => {}
        }
    }
    // The repeated text could hold any word: it does not count.
    let plain = plain.replace(text, " ");
    let plain = if key.is_empty() { plain } else { plain.replace(key, "…") };
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let low = plain.to_lowercase();
    if low.contains("apikey") && (low.contains("invalid") || low.contains("not valid") || low.contains("wrong")) {
        return Err(WaError::BadKey);
    }
    if status == 429 || low.contains("too many") {
        return Err(WaError::Busy);
    }
    if (500..=599).contains(&status) {
        return Err(WaError::Server(status));
    }
    let failed = low.contains("error") || low.contains("invalid") || low.contains("not sent") || low.contains("not allowed");
    if status == 200 && !failed {
        return Ok(());
    }
    let words: String = plain.chars().take(200).collect();
    Err(WaError::Answer(status, if words.is_empty() { tr!("leere Antwort").into() } else { words }))
}

/// One text message to `phone` (cleaned, "+49…") with `key`, one retry after a transient error.
pub fn send(base: &str, phone: &str, key: &str, text: &str, timeout: Duration) -> Result<(), WaError> {
    let phone = clean_phone(phone).ok_or(WaError::PhoneFormat)?;
    let key = clean_key(key).ok_or(WaError::KeyFormat)?;
    let text: String = text.chars().take(MAX_TEXT).collect();
    let path = format!("/whatsapp.php?phone={}&text={}&apikey={}", encode(&phone), encode(&text), encode(&key));
    let t = telegram::target_at(base, &path).ok_or(WaError::Offline)?;
    let once = || telegram::get(&t, timeout).map_err(WaError::from).and_then(|(status, body)| parse_send(status, &body, &text, &key));
    match once() {
        Err(e) if e.transient() => {
            std::thread::sleep(RETRY_PAUSE.min(timeout));
            once()
        }
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn phone_numbers() {
        assert_eq!(clean_phone("+49 151 1234 5678").as_deref(), Some("+4915112345678"));
        assert_eq!(clean_phone("0049 (151) 1234-5678").as_deref(), Some("+4915112345678"));
        assert_eq!(clean_phone("+49 (0)151 12345678").as_deref(), Some("+4915112345678"));
        assert_eq!(clean_phone("+43/664/1234567").as_deref(), Some("+436641234567"));
        assert_eq!(clean_phone("0151 12345678"), None);
        assert_eq!(clean_phone("+49 151 abc"), None);
        assert_eq!(clean_phone("+12"), None);
        assert_eq!(clean_phone(""), None);
    }

    #[test]
    fn keys_from_pasted_text() {
        assert_eq!(clean_key(" 123123 ").as_deref(), Some("123123"));
        assert_eq!(clean_key("API Activated for your phone number. Your APIKEY is 123123.").as_deref(), Some("123123"));
        assert_eq!(clean_key("12 34"), None);
        assert_eq!(clean_key(""), None);
    }

    #[test]
    fn text_in_the_url() {
        assert_eq!(encode("+49 Ä\n&="), "%2B49%20%C3%84%0A%26%3D");
    }

    #[test]
    fn answers() {
        let bad = "Message to: +4900000000<br>Text to send: test<br><b>APIKey is invalid. Please create a new one or contact support if you lost it.</b>";
        assert_eq!(parse_send(203, bad, "test", "000000"), Err(WaError::BadKey));
        let ok = "<p><b>Message queued.</b> You will receive it in a few seconds.</p>";
        assert_eq!(parse_send(200, ok, "Gewicht 70 %", "1"), Ok(()));
        // Words in the repeated text do not count.
        let echo = "Text to send: Fehler: invalid<br>Message queued.";
        assert_eq!(parse_send(200, echo, "Fehler: invalid", "1"), Ok(()));
        assert_eq!(parse_send(502, "", "x", "1"), Err(WaError::Server(502)));
        match parse_send(203, "Key 4711 something else", "x", "4711") {
            Err(WaError::Answer(203, words)) => assert!(!words.contains("4711"), "{}", words),
            r => panic!("{:?}", r),
        }
    }

    /// A local server that answers every request like CallMeBot and keeps the request lines.
    fn mock(status: u16, body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let log = Arc::new(Mutex::new(Vec::new()));
        let lg = log.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut buf = [0u8; 8192];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                lg.lock().unwrap().push(req.lines().next().unwrap_or("").to_string());
                let _ = s.write_all(format!("HTTP/1.1 {} X\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, body.len(), body).as_bytes());
            }
        });
        (base, log)
    }

    #[test]
    fn request_against_a_local_server() {
        let (base, log) = mock(200, "<b>Message queued.</b>");
        send(&base, "+49 151 12345678", "123123", "Lisel_Hexe: Gewicht 70 %", Duration::from_secs(5)).unwrap();
        let line = log.lock().unwrap()[0].clone();
        assert!(line.starts_with("GET /whatsapp.php?phone=%2B4915112345678&text=Lisel_Hexe%3A%20Gewicht%2070%20%25&apikey=123123 "), "{}", line);
    }

    #[test]
    fn wrong_key_from_a_local_server() {
        let (base, _) = mock(203, "APIKey is invalid. Please create a new one.");
        assert_eq!(send(&base, "+4915112345678", "1", "x", Duration::from_secs(5)), Err(WaError::BadKey));
        assert_eq!(send(&base, "015112345678", "1", "x", Duration::from_secs(5)), Err(WaError::PhoneFormat));
    }
}
