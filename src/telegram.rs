//! Telegram Bot API client (getMe, getUpdates, sendMessage) and the background thread that sends
//! the notifications. Network goes only to api.telegram.org and only with a token the user
//! entered. The token is part of every request URL, so no URL, transport error text or token ever
//! goes into an error message, a log or the UI.
//!
//! Windows uses WinHTTP from the system (its proxy settings and certificate store); other systems
//! (development builds) use `ureq` with rustls.

use crate::config::TelegramConfig;
use crate::notify::{Gate, Note};
use crate::{tr, trf};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const API: &str = "https://api.telegram.org";
/// Longest wait for one request.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// Pause before the one retry after a transient error.
const RETRY_PAUSE: Duration = Duration::from_secs(2);
/// Longest flood-control wait that is retried at once.
const MAX_FLOOD_WAIT: u64 = 10;
/// Commands waiting for the network thread; more are dropped (the engine never waits).
const QUEUE: usize = 64;
/// Largest answer read (getUpdates with 100 messages stays far below).
const MAX_BODY: usize = 1 << 20;

/// The test message in German; [`test_text`] is what goes out.
pub const TEST_TEXT: &str = "✅ Grindwatch: Testnachricht. Die Benachrichtigungen kommen hier an.";

/// The test message in the player's language.
pub fn test_text() -> &'static str {
    tr!("✅ Grindwatch: Testnachricht. Die Benachrichtigungen kommen hier an.")
}

#[derive(Clone, Debug, PartialEq)]
pub enum TgError {
    /// The text is no bot token.
    TokenFormat,
    /// Telegram does not know the token (401, 404).
    Unauthorized,
    /// getUpdates found no private message to the bot (its username).
    NoMessage(String),
    /// 409: a webhook is set, or another program polls the bot.
    Conflict,
    /// 403: blocked by the user or chat deleted.
    Forbidden,
    /// 400 "chat not found".
    ChatNotFound,
    /// 429 flood control: seconds to wait.
    Flood(u64),
    /// No connection (offline, name not resolved, refused).
    Offline,
    Timeout,
    /// The secure connection failed (certificate, TLS interception).
    Tls,
    /// 5xx.
    Server(u16),
    /// Any other error Telegram reports (code, its description).
    Api(i64, String),
    BadAnswer,
}

impl TgError {
    /// Worth one more try a moment later.
    pub fn transient(&self) -> bool {
        match self {
            TgError::Offline | TgError::Timeout | TgError::Server(_) => true,
            TgError::Flood(s) => *s <= MAX_FLOOD_WAIT,
            _ => false,
        }
    }

    /// Plain words for the settings page, in the player's language (German in the code).
    pub fn german(&self) -> String {
        match self {
            TgError::TokenFormat => tr!("Das sieht nicht wie ein Bot-Token aus. Er hat die Form 123456789:AAH… (Zahlen, Doppelpunkt, rund 35 Zeichen). Am besten in der Nachricht von BotFather kopieren und hier einfügen.").into(),
            TgError::Unauthorized => tr!("Telegram kennt diesen Token nicht (401). Bitte genau so einfügen, wie BotFather ihn geschickt hat, oder bei BotFather mit /token einen neuen holen.").into(),
            TgError::NoMessage(bot) => {
                let who = if bot.is_empty() { tr!("deinem Bot").to_string() } else { format!("@{}", bot) };
                trf!("Noch keine Nachricht an den Bot gefunden. Öffne in Telegram den Chat mit {}, tippe auf „Starten“ oder schick /start und klick dann noch mal auf „Verbinden“.", who)
            }
            TgError::Conflict => tr!("Telegram meldet einen Konflikt (409): Für diesen Bot ist ein Webhook eingerichtet oder ein anderes Programm ruft seine Nachrichten ab. Am besten einen eigenen Bot nur für den Tracker anlegen.").into(),
            TgError::Forbidden => tr!("Der Bot darf dir nicht schreiben (403): In Telegram blockiert oder der Chat gelöscht. Schick dem Bot /start und klick auf „Verbinden“.").into(),
            TgError::ChatNotFound => tr!("Telegram findet den Chat nicht mehr. Schick dem Bot /start und klick auf „Verbinden“.").into(),
            TgError::Flood(s) => trf!("Telegram bremst gerade (zu viele Nachrichten). In {} Sekunden geht es wieder.", s),
            TgError::Offline => tr!("Keine Verbindung zu Telegram: kein Internet, oder api.telegram.org ist nicht erreichbar.").into(),
            TgError::Timeout => tr!("Telegram antwortet nicht (Zeitüberschreitung). Internetverbindung prüfen und später noch mal versuchen.").into(),
            TgError::Tls => tr!("Sichere Verbindung zu Telegram fehlgeschlagen (Zertifikat). Datum und Uhrzeit des PCs prüfen; manche Virenscanner stören hier.").into(),
            TgError::Server(code) => trf!("Telegram hat gerade Probleme (Fehler {}). Später noch mal versuchen.", code),
            TgError::Api(code, desc) => trf!("Telegram meldet einen Fehler ({}): {}", code, desc),
            TgError::BadAnswer => tr!("Unerwartete Antwort von Telegram. Später noch mal versuchen.").into(),
        }
    }
}

/// The token as BotFather shows it, "<bot id>:<secret>", from pasted text (spaces, quotes or a
/// leading "bot" are dropped). Only digits, letters, `_` and `-` pass, so it is safe in a URL.
pub fn clean_token(input: &str) -> Option<String> {
    let t = input.trim().trim_matches(|c: char| c == '"' || c == '\'' || c == '`' || c.is_whitespace());
    let t = match t.strip_prefix("bot") {
        Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => rest,
        _ => t,
    };
    let (id, secret) = t.split_once(':')?;
    let ok = (3..=20).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_digit())
        && (20..=100).contains(&secret.len())
        && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    ok.then(|| t.to_string())
}

#[derive(Clone, Debug, PartialEq)]
pub struct BotInfo {
    pub first_name: String,
    pub username: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatInfo {
    pub chat_id: i64,
    pub first_name: String,
}

#[derive(Deserialize)]
struct Reply<T> {
    ok: bool,
    result: Option<T>,
    description: Option<String>,
    error_code: Option<i64>,
    parameters: Option<ReplyParams>,
}

#[derive(Deserialize)]
struct ReplyParams {
    retry_after: Option<u64>,
}

#[derive(Deserialize)]
struct User {
    #[serde(default)]
    is_bot: bool,
    #[serde(default)]
    first_name: String,
    username: Option<String>,
}

#[derive(Deserialize)]
struct Update {
    update_id: i64,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    from: Option<User>,
    chat: Chat,
    #[serde(default)]
    date: i64,
    text: Option<String>,
}

#[derive(Deserialize)]
struct Chat {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
    first_name: Option<String>,
}

/// Unpacks Telegram's answer `{"ok": …, "result": …}` or turns it into an error.
fn reply<T: DeserializeOwned>(status: u16, body: &str) -> Result<T, TgError> {
    let parsed: Result<Reply<serde_json::Value>, _> = serde_json::from_str(body);
    let Ok(r) = parsed else {
        return Err(match status {
            401 | 404 => TgError::Unauthorized,
            409 => TgError::Conflict,
            429 => TgError::Flood(5),
            500..=599 => TgError::Server(status),
            _ => TgError::BadAnswer,
        });
    };
    if r.ok {
        return r.result.and_then(|v| serde_json::from_value(v).ok()).ok_or(TgError::BadAnswer);
    }
    let code = r.error_code.unwrap_or(status as i64);
    let desc = r.description.unwrap_or_default();
    Err(match code {
        401 | 404 => TgError::Unauthorized,
        403 => TgError::Forbidden,
        409 => TgError::Conflict,
        429 => TgError::Flood(r.parameters.and_then(|p| p.retry_after).unwrap_or(5)),
        400 if desc.to_lowercase().contains("chat not found") => TgError::ChatNotFound,
        500..=599 => TgError::Server(code as u16),
        _ => TgError::Api(code, desc.chars().take(200).collect()),
    })
}

pub fn parse_get_me(status: u16, body: &str) -> Result<BotInfo, TgError> {
    let u: User = reply(status, body)?;
    Ok(BotInfo { first_name: u.first_name, username: u.username.unwrap_or_default() })
}

/// The chat of the newest private message to the bot from a person, if any.
pub fn parse_updates(status: u16, body: &str) -> Result<Option<ChatInfo>, TgError> {
    let updates: Vec<Update> = reply(status, body)?;
    Ok(updates
        .into_iter()
        .filter_map(|u| u.message.map(|m| (u.update_id, m)))
        .filter(|(_, m)| m.chat.kind == "private" && m.from.as_ref().map_or(true, |f| !f.is_bot))
        .max_by_key(|(id, m)| (m.date, *id))
        .map(|(_, m)| ChatInfo {
            chat_id: m.chat.id,
            first_name: m.chat.first_name.or(m.from.map(|f| f.first_name)).unwrap_or_default(),
        }))
}

pub fn parse_send(status: u16, body: &str) -> Result<(), TgError> {
    reply::<serde_json::Value>(status, body).map(|_| ())
}

/// A message to the bot from a person, as getUpdates gives it: the chat it came from, when it
/// was sent (Unix seconds, Telegram's clock) and its text.
#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub chat_id: i64,
    pub date: i64,
    pub text: String,
}

/// What getUpdates brought: the offset that confirms all of it (one past the newest update), and
/// the messages from persons among it.
#[derive(Clone, Debug, PartialEq)]
pub struct Updates {
    pub next: Option<i64>,
    pub messages: Vec<Incoming>,
}

pub fn parse_incoming(status: u16, body: &str) -> Result<Updates, TgError> {
    let updates: Vec<Update> = reply(status, body)?;
    let next = updates.iter().map(|u| u.update_id + 1).max();
    let messages = updates
        .into_iter()
        .filter_map(|u| u.message)
        .filter(|m| m.from.as_ref().map_or(true, |f| !f.is_bot))
        .map(|m| Incoming { chat_id: m.chat.id, date: m.date, text: m.text.unwrap_or_default() })
        .collect();
    Ok(Updates { next, messages })
}

/// A request for the status this much older than now (seconds) is not answered when the tracker
/// was not asking all along: it was sent while the tracker did not run.
pub const ASK_MAX_AGE: i64 = 600;

/// Whether a text asks for the status: "Status" or the command "/status" ("/status@bot" from the
/// menu), in any case, also with "?" or "!" after it.
pub fn asks_status(text: &str) -> bool {
    let t = text.trim().trim_end_matches(['?', '!', '.']).trim_end().to_lowercase();
    let word = t.strip_prefix('/').unwrap_or(&t);
    word.split('@').next() == Some("status")
}

/// Whether these new messages ask for the status: one from the player's own chat `chat_id` that
/// says so, and either `live` (the tracker asked Telegram a moment before, so nothing in between
/// is old) or sent at most `ASK_MAX_AGE` before `now` (Unix seconds).
pub fn status_asked(messages: &[Incoming], chat_id: i64, now: i64, live: bool) -> bool {
    messages.iter().any(|m| m.chat_id == chat_id && asks_status(&m.text) && (live || now - m.date <= ASK_MAX_AGE))
}

/// Where a request goes: scheme, host, port and path (with the token or key, so never shown).
pub(crate) struct Target {
    https: bool,
    host: String,
    port: u16,
    path: String,
}

fn target(base: &str, token: &str, method: &str) -> Option<Target> {
    target_at(base, &format!("/bot{}/{}", token, method))
}

/// `path` (with its query) on the server at `base` ("https://host[:port]").
pub(crate) fn target_at(base: &str, path: &str) -> Option<Target> {
    let (https, rest) = if let Some(r) = base.strip_prefix("https://") {
        (true, r)
    } else {
        (false, base.strip_prefix("http://")?)
    };
    let host_port = rest.trim_end_matches('/');
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (host_port, if https { 443 } else { 80 }),
    };
    (!host.is_empty() && !host.contains('/')).then(|| Target { https, host: host.to_string(), port, path: path.to_string() })
}

/// A GET request without body (used by the WhatsApp client): status and answer text. Errors are
/// kinds only (the path may hold a key).
pub(crate) fn get(t: &Target, timeout: Duration) -> Result<(u16, String), TgError> {
    transport::send(t, "GET", &[], "", timeout)
}

#[cfg(windows)]
mod transport {
    use super::{Target, TgError, MAX_BODY};
    use std::ffi::c_void;
    use std::time::Duration;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Networking::WinHttp::*;

    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn map_code(code: u32) -> TgError {
        match code {
            ERROR_WINHTTP_TIMEOUT => TgError::Timeout,
            ERROR_WINHTTP_SECURE_FAILURE | ERROR_WINHTTP_SECURE_FAILURE_PROXY => TgError::Tls,
            _ => TgError::Offline,
        }
    }

    fn map(e: windows::core::Error) -> TgError {
        map_code(e.code().0 as u32 & 0xFFFF)
    }

    fn last() -> TgError {
        map_code(unsafe { windows::Win32::Foundation::GetLastError().0 })
    }

    pub fn send(t: &Target, method: &str, body: &[u8], content_type: &str, timeout: Duration) -> Result<(u16, String), TgError> {
        unsafe {
            let agent = HSTRING::from("Grindwatch");
            // The system's proxy settings (automatic since Windows 8.1, else the WinHTTP ones).
            let mut s = WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            if s.is_null() {
                s = WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            }
            let session = Handle(s);
            if session.0.is_null() {
                return Err(last());
            }
            let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            let _ = WinHttpSetTimeouts(session.0, ms, ms, ms, ms);
            let host = HSTRING::from(t.host.as_str());
            let conn = Handle(WinHttpConnect(session.0, &host, t.port, 0));
            if conn.0.is_null() {
                return Err(last());
            }
            let path = HSTRING::from(t.path.as_str());
            let flags = if t.https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let verb = HSTRING::from(method);
            let req = Handle(WinHttpOpenRequest(conn.0, &verb, &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
            if req.0.is_null() {
                return Err(last());
            }
            let _ = WinHttpSetTimeouts(req.0, ms, ms, ms, ms);
            // Waiting for the response headers has a timeout of its own (90 s by default).
            let _ = WinHttpSetOption(Some(req.0 as *const c_void), WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, Some(&(ms as u32).to_ne_bytes()));
            if content_type.is_empty() {
                WinHttpSendRequest(req.0, None, None, 0, 0, 0).map_err(map)?;
            } else {
                let headers: Vec<u16> = format!("Content-Type: {}\r\n", content_type).encode_utf16().collect();
                let len = body.len() as u32;
                WinHttpSendRequest(req.0, Some(&headers), Some(body.as_ptr() as *const c_void), len, len, 0).map_err(map)?;
            }
            WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(map)?;
            let mut status: u32 = 0;
            let mut size = std::mem::size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut size,
                std::ptr::null_mut(),
            )
            .map_err(map)?;
            let mut out = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let mut n = 0u32;
                WinHttpReadData(req.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut n).map_err(map)?;
                if n == 0 || out.len() > MAX_BODY {
                    break;
                }
                out.extend_from_slice(&buf[..n as usize]);
            }
            Ok((status as u16, String::from_utf8_lossy(&out).into_owned()))
        }
    }
}

#[cfg(not(windows))]
mod transport {
    use super::{Target, TgError, MAX_BODY};
    use std::time::Duration;

    pub fn send(t: &Target, method: &str, body: &[u8], content_type: &str, timeout: Duration) -> Result<(u16, String), TgError> {
        let url = format!("{}://{}:{}{}", if t.https { "https" } else { "http" }, t.host, t.port, t.path);
        let mut cfg = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent("Grindwatch");
        if !t.https {
            // Only the local test server is spoken to without TLS: no proxy for it.
            cfg = cfg.proxy(None);
        }
        let agent = ureq::Agent::new_with_config(cfg.build());
        // Errors are mapped to kinds only: their texts may hold the URL with the token.
        let map = |e: ureq::Error| match e {
            ureq::Error::Timeout(_) => TgError::Timeout,
            ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::Pem(_) => TgError::Tls,
            ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut => TgError::Timeout,
            _ => TgError::Offline,
        };
        let mut resp = if method == "GET" {
            agent.get(&url).call().map_err(map)?
        } else {
            agent.post(&url).header("Content-Type", content_type).send(body).map_err(map)?
        };
        let status = resp.status().as_u16();
        let text = resp.body_mut().with_config().limit(MAX_BODY as u64).read_to_string().map_err(map)?;
        Ok((status, text))
    }
}

/// One bot: its token and where the API is (the official one, or a local test server).
pub struct Bot {
    base: String,
    token: String,
    timeout: Duration,
    pause: Duration,
}

impl std::fmt::Debug for Bot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bot").field("base", &self.base).field("token", &"<gesetzt>").finish()
    }
}

impl Bot {
    pub fn new(token: &str) -> Result<Bot, TgError> {
        Self::with_base(API, token)
    }

    pub fn with_base(base: &str, token: &str) -> Result<Bot, TgError> {
        let token = clean_token(token).ok_or(TgError::TokenFormat)?;
        Ok(Bot { base: base.to_string(), token, timeout: TIMEOUT, pause: RETRY_PAUSE })
    }

    /// Shorter waits (tests).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self.pause = timeout.min(RETRY_PAUSE);
        self
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// One request with one retry after a transient error.
    fn request<T>(&self, method: &str, body: &str, parse: impl Fn(u16, &str) -> Result<T, TgError>) -> Result<T, TgError> {
        self.request_raw(method, body.as_bytes(), "application/json", parse)
    }

    fn request_raw<T>(&self, method: &str, body: &[u8], content_type: &str, parse: impl Fn(u16, &str) -> Result<T, TgError>) -> Result<T, TgError> {
        let t = target(&self.base, &self.token, method).ok_or(TgError::Offline)?;
        let once = || transport::send(&t, "POST", body, content_type, self.timeout).and_then(|(status, text)| parse(status, &text));
        match once() {
            Err(e) if e.transient() => {
                let wait = match e {
                    TgError::Flood(s) => Duration::from_secs(s),
                    _ => self.pause,
                };
                std::thread::sleep(wait);
                once()
            }
            r => r,
        }
        .map_err(|e| match e {
            // Telegram's own words, without the token should it ever appear.
            TgError::Api(code, desc) => TgError::Api(code, desc.replace(&self.token, "…")),
            e => e,
        })
    }

    pub fn get_me(&self) -> Result<BotInfo, TgError> {
        self.request("getMe", "{}", parse_get_me)
    }

    /// The private chat that wrote to the bot last (messages stay at Telegram for 24 hours).
    pub fn find_chat(&self, bot: &BotInfo) -> Result<ChatInfo, TgError> {
        let body = r#"{"limit":100,"timeout":0,"allowed_updates":["message"]}"#;
        self.request("getUpdates", body, parse_updates)?.ok_or_else(|| TgError::NoMessage(bot.username.clone()))
    }

    /// The messages after `offset` (the next update not confirmed yet). Telegram holds the answer
    /// up to `wait` seconds until one comes (long polling), so the request may take that long.
    pub fn updates(&self, offset: Option<i64>, wait: u64) -> Result<Updates, TgError> {
        let mut body = serde_json::json!({ "limit": 100, "timeout": wait, "allowed_updates": ["message"] });
        if let Some(o) = offset {
            body["offset"] = o.into();
        }
        let long = Bot { base: self.base.clone(), token: self.token.clone(), timeout: self.timeout + Duration::from_secs(wait), pause: self.pause };
        long.request("getUpdates", &body.to_string(), parse_incoming)
    }

    /// The bot's menu in Telegram: "/status" with what it brings.
    pub fn set_commands(&self) -> Result<(), TgError> {
        let body = serde_json::json!({ "commands": [{ "command": "status", "description": tr!("Bild der kompakten Übersicht aller Chars") }] });
        self.request("setMyCommands", &body.to_string(), parse_send)
    }

    /// A picture (PNG) with a short caption (Telegram allows 1024 characters).
    pub fn send_photo(&self, chat_id: i64, png: &[u8], caption: &str) -> Result<(), TgError> {
        let boundary = "----grindwatch7d1f3a9c";
        let caption: String = caption.chars().take(1000).collect();
        let mut body = Vec::with_capacity(png.len() + 512);
        for (name, value) in [("chat_id", chat_id.to_string()), ("caption", caption)] {
            body.extend_from_slice(format!("--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n", boundary, name, value).as_bytes());
        }
        body.extend_from_slice(format!("--{}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"status.png\"\r\nContent-Type: image/png\r\n\r\n", boundary).as_bytes());
        body.extend_from_slice(png);
        body.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());
        self.request_raw("sendPhoto", &body, &format!("multipart/form-data; boundary={}", boundary), parse_send)
    }

    pub fn send(&self, chat_id: i64, text: &str) -> Result<(), TgError> {
        let text: String = text.chars().take(4000).collect();
        let body = serde_json::json!({ "chat_id": chat_id, "text": text }).to_string();
        self.request("sendMessage", &body, parse_send)
    }
}

/// Work for the network thread.
pub enum Cmd {
    /// A notification from the engine (still to pass the gate).
    Note(Note),
    /// Check the token, find the chat, keep both.
    Connect(String),
    Test,
    /// Forget token and chat.
    Disconnect,
    /// Write the settings (switches, muted characters) to config.json.
    Save,
    /// The day's storage plan with the overview, and a picture of the tracker if there is one.
    Status { text: String, png: Option<Vec<u8>> },
    /// The answer to "Status" in Telegram: the picture of the compact overview with `text` under
    /// it, or without a picture `text` alone.
    Overview { text: String, png: Option<Vec<u8>> },
    /// WhatsApp: check number and key with a test message, keep both when it went out.
    WaConnect { phone: String, key: String },
    WaTest,
    /// Forget the WhatsApp number and key.
    WaDisconnect,
}

/// What the last action of the settings page led to.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    Busy(String),
    Done(String),
    Failed(String),
}

#[derive(Debug)]
pub struct TgState {
    pub cfg: TelegramConfig,
    pub status: Status,
    /// The same for the WhatsApp part of the page.
    pub wa_status: Status,
    /// The newest messages and what became of them, newest last.
    pub history: std::collections::VecDeque<Sent>,
    /// `telegram-verlauf.csv`, where every message is also written.
    pub log: Option<std::path::PathBuf>,
    /// The player sent the bot "Status" and waits for the picture (see `listen`); the window
    /// takes it with `Notifier::take_status_ask`.
    pub status_asked: bool,
}

/// What became of a message.
#[derive(Clone, Debug, PartialEq)]
pub enum SendResult {
    Sent,
    Failed(String),
    /// Not sent, and why (switched off, character off, already reported).
    Skipped(String),
}

impl SendResult {
    /// The "Ergebnis" column of `telegram-verlauf.csv`, which `read_history` parses back: German
    /// in every language.
    pub fn label(&self) -> String {
        match self {
            SendResult::Sent => "gesendet".into(),
            SendResult::Failed(e) => format!("Fehler: {}", e),
            SendResult::Skipped(why) => format!("nicht gesendet: {}", why),
        }
    }
}

/// One message in the history.
#[derive(Clone, Debug, PartialEq)]
pub struct Sent {
    /// "11.10.2026 18:42:10".
    pub at: String,
    pub char: String,
    pub text: String,
    pub result: SendResult,
}

/// Entries kept in the window.
pub const HISTORY: usize = 50;

fn csv_field(s: &str) -> String {
    s.replace(['\n', '\r'], " / ").replace(';', ",")
}

/// The last `HISTORY` entries of `telegram-verlauf.csv` ("Datum;Uhrzeit;Charakter;Ergebnis;Nachricht").
pub fn read_history(text: &str) -> std::collections::VecDeque<Sent> {
    let mut out: std::collections::VecDeque<Sent> = text
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(5, ';').collect();
            (f.len() == 5).then(|| {
                let result = match f[3] {
                    "gesendet" => SendResult::Sent,
                    r if r.starts_with("Fehler: ") => SendResult::Failed(r["Fehler: ".len()..].to_string()),
                    r => SendResult::Skipped(r.strip_prefix("nicht gesendet: ").unwrap_or(r).to_string()),
                };
                Sent { at: format!("{} {}", f[0], f[1]), char: f[2].to_string(), text: f[4].to_string(), result }
            })
        })
        .collect();
    while out.len() > HISTORY {
        out.pop_front();
    }
    out
}

fn record(state: &Mutex<TgState>, char: &str, text: &str, result: SendResult) {
    let now = chrono::Local::now();
    let entry = Sent { at: now.format("%d.%m.%Y %H:%M:%S").to_string(), char: char.to_string(), text: text.to_string(), result };
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(path) = &s.log {
        let line = format!("{};{};{};{};{}\r\n", now.format("%d.%m.%Y"), now.format("%H:%M:%S"), csv_field(char), csv_field(&entry.result.label()), csv_field(text));
        let _ = crate::csvlog::append(path, "Datum;Uhrzeit;Charakter;Ergebnis;Nachricht\r\n", &line);
    }
    s.history.push_back(entry);
    while s.history.len() > HISTORY {
        s.history.pop_front();
    }
}

pub type SaveFn = Box<dyn Fn(&TelegramConfig) -> Result<(), String> + Send>;

/// Handle to the network thread: the engine and the UI only queue work, nothing waits for the
/// network.
#[derive(Clone)]
pub struct Notifier {
    tx: SyncSender<Cmd>,
    state: Arc<Mutex<TgState>>,
}

impl Notifier {
    /// Starts the thread. `base` is the API address (`API`), `save` writes the settings.
    pub fn spawn(cfg: TelegramConfig, base: &str, save: SaveFn) -> Notifier {
        Self::spawn_with(cfg, base, crate::whatsapp::API, save)
    }

    /// The same with the WhatsApp API at `wa_base` (CallMeBot, or a local test server).
    pub fn spawn_with(cfg: TelegramConfig, base: &str, wa_base: &str, save: SaveFn) -> Notifier {
        let (tx, rx) = sync_channel(QUEUE);
        let state = Arc::new(Mutex::new(TgState { cfg, status: Status::Idle, wa_status: Status::Idle, history: Default::default(), log: None, status_asked: false }));
        let st = state.clone();
        let base = base.to_string();
        let wa_base = wa_base.to_string();
        let (ears, at) = (Arc::downgrade(&state), base.clone());
        std::thread::Builder::new()
            .name("grindwatch-telegram".into())
            .spawn(move || worker(rx, st, base, wa_base, save))
            .expect("Telegram-Thread");
        std::thread::Builder::new()
            .name("grindwatch-telegram-abruf".into())
            .spawn(move || listen(ears, at))
            .expect("Telegram-Abruf");
        Notifier { tx, state }
    }

    /// Whether the player asked for the status in Telegram since the last call.
    pub fn take_status_ask(&self) -> bool {
        std::mem::take(&mut self.state().status_asked)
    }

    /// Keeps the history in `path` from now on and shows what is in it already.
    pub fn set_log(&self, path: std::path::PathBuf) {
        let old = std::fs::read(&path).map(|b| read_history(&String::from_utf8_lossy(&b))).unwrap_or_default();
        let mut s = self.state();
        s.history = old;
        s.log = Some(path);
    }

    pub fn state(&self) -> MutexGuard<'_, TgState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queues work; false when the queue is full (the work is dropped).
    pub fn send(&self, cmd: Cmd) -> bool {
        match self.tx.try_send(cmd) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Queues a settings-page action and shows `busy` until it is done.
    pub fn act(&self, cmd: Cmd, busy: &str) {
        let wa = matches!(cmd, Cmd::WaConnect { .. } | Cmd::WaTest | Cmd::WaDisconnect);
        let set = |st: Status| {
            let mut s = self.state();
            if wa {
                s.wa_status = st;
            } else {
                s.status = st;
            }
        };
        set(Status::Busy(busy.to_string()));
        if !self.send(cmd) {
            set(Status::Failed(tr!("Gerade beschäftigt, bitte gleich noch mal versuchen.").into()));
        }
    }
}

/// How long one request for new messages waits at Telegram for one to come (seconds).
pub const POLL_WAIT: u64 = 30;
/// Shortest time from one request for new messages to the next.
const POLL_GAP: Duration = Duration::from_secs(1);
/// The pause after a request for new messages failed, and after Telegram reported a conflict
/// (another PC or program asks this bot for its messages) or no longer knows the token.
const POLL_RETRY: Duration = Duration::from_secs(15);
const POLL_REFUSED: Duration = Duration::from_secs(60);
/// How often a tracker without a connected bot (or with the answers switched off) looks again.
const POLL_IDLE: Duration = Duration::from_secs(2);

/// The thread that asks Telegram for new messages to the bot while it is connected and answers
/// to "Status" are on: when the player's own chat asks for the status, `status_asked` is set for
/// the window, which sends the picture. Every message is confirmed (`offset`), so none comes
/// twice; nothing but "Status" from the player's chat leads to anything. Ends with the notifier.
fn listen(state: std::sync::Weak<Mutex<TgState>>, base: String) {
    let mut offset: Option<i64> = None;
    let mut token = String::new();
    let mut menu = false;
    // When the last request went through: the messages of the next one are new, whatever the
    // PC's clock says about their date.
    let mut last_ok: Option<Instant> = None;
    loop {
        let Some(st) = state.upgrade() else { return };
        let cfg = st.lock().unwrap_or_else(|e| e.into_inner()).cfg.clone();
        drop(st);
        let (Some(chat), true) = (cfg.chat_id.filter(|_| cfg.connected()), cfg.status_cmd) else {
            last_ok = None;
            std::thread::sleep(POLL_IDLE);
            continue;
        };
        if cfg.token != token {
            token = cfg.token.clone();
            (offset, menu, last_ok) = (None, false, None);
        }
        let Ok(bot) = Bot::with_base(&base, &token) else {
            std::thread::sleep(POLL_RETRY);
            continue;
        };
        if !std::mem::replace(&mut menu, true) {
            // Only for the menu in Telegram: without it "Status" works all the same.
            let _ = bot.set_commands();
        }
        let started = Instant::now();
        let live = last_ok.is_some_and(|t| t.elapsed() < Duration::from_secs(POLL_WAIT + 60));
        match bot.updates(offset, POLL_WAIT) {
            Ok(u) => {
                last_ok = Some(Instant::now());
                offset = u.next.or(offset);
                if status_asked(&u.messages, chat, chrono::Utc::now().timestamp(), live) {
                    let Some(st) = state.upgrade() else { return };
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    // Still the same bot and chat (not disconnected meanwhile).
                    if s.cfg.token == token && s.cfg.chat_id == Some(chat) {
                        s.status_asked = true;
                    }
                }
            }
            Err(TgError::Conflict | TgError::Unauthorized) => {
                last_ok = None;
                std::thread::sleep(POLL_REFUSED);
            }
            Err(_) => {
                last_ok = None;
                std::thread::sleep(POLL_RETRY);
            }
        }
        if let Some(rest) = POLL_GAP.checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}

/// Shortest time between two WhatsApp messages (CallMeBot's free service drops bursts).
const WA_GAP: Duration = Duration::from_secs(4);

/// The outcome of sending to every channel that is set up, as one history entry (the channel is
/// named only when both are set up).
fn outcome(fails: &[(&str, String)], both: bool) -> SendResult {
    if fails.is_empty() {
        return SendResult::Sent;
    }
    SendResult::Failed(fails.iter().map(|(ch, e)| if both { format!("{}: {}", ch, e) } else { e.clone() }).collect::<Vec<_>>().join(" / "))
}

fn worker(rx: Receiver<Cmd>, state: Arc<Mutex<TgState>>, base: String, wa_base: String, save: SaveFn) {
    let lock = || state.lock().unwrap_or_else(|e| e.into_inner());
    let t0 = Instant::now();
    let mut gate = Gate::default();
    let mut wa_last: Option<Instant> = None;
    // One WhatsApp message, kept apart from the one before.
    let mut wa_send = |cfg: &TelegramConfig, text: &str| {
        if let Some(t) = wa_last {
            let since = t.elapsed();
            if since < WA_GAP {
                std::thread::sleep(WA_GAP - since);
            }
        }
        let r = crate::whatsapp::send(&wa_base, &cfg.wa_phone, &cfg.wa_key, text, crate::whatsapp::TIMEOUT);
        wa_last = Some(Instant::now());
        r
    };
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Note(note) => {
                let cfg = lock().cfg.clone();
                // Not set up: nothing to send and nothing to show.
                if !cfg.any_channel() {
                    continue;
                }
                let why = if !cfg.wants(note.category) {
                    Some(tr!("diese Art ist ausgeschaltet").to_string())
                } else if cfg.silenced(&note.char, note.category) {
                    Some(tr!("für diesen Char ausgeschaltet").to_string())
                } else if !gate.pass(&note, &cfg, t0.elapsed().as_secs_f64()) {
                    Some(tr!("schon gemeldet (höchstens eine pro Char und Art in 10 Minuten)").to_string())
                } else {
                    None
                };
                if let Some(why) = why {
                    record(&state, &note.char, &note.text, SendResult::Skipped(why));
                    continue;
                }
                let mut fails = Vec::new();
                if let (true, Ok(bot), Some(chat)) = (cfg.connected(), Bot::with_base(&base, &cfg.token), cfg.chat_id) {
                    let r = bot.send(chat, &note.text);
                    let mut s = lock();
                    match r {
                        Ok(()) => {
                            if matches!(s.status, Status::Failed(_)) {
                                s.status = Status::Idle;
                            }
                        }
                        Err(e) => {
                            s.status = Status::Failed(trf!("Nachricht nicht gesendet: {}", e.german()));
                            fails.push(("Telegram", e.german()));
                        }
                    }
                }
                if cfg.wa_connected() {
                    let r = wa_send(&cfg, &note.text);
                    let mut s = lock();
                    match r {
                        Ok(()) => {
                            if matches!(s.wa_status, Status::Failed(_)) {
                                s.wa_status = Status::Idle;
                            }
                        }
                        Err(e) => {
                            s.wa_status = Status::Failed(trf!("Nachricht nicht gesendet: {}", e.german()));
                            fails.push(("WhatsApp", e.german()));
                        }
                    }
                }
                record(&state, &note.char, &note.text, outcome(&fails, cfg.connected() && cfg.wa_connected()));
            }
            Cmd::Connect(token) => {
                let cur = lock().cfg.clone();
                let r = Bot::with_base(&base, &token).and_then(|bot| {
                    let me = bot.get_me()?;
                    let chat = match bot.find_chat(&me) {
                        // Connected to this bot already: the answers to "Status" (`listen`) took
                        // its messages from Telegram, the chat stays as it was.
                        Err(TgError::NoMessage(_)) if cur.connected() && cur.token == bot.token() => {
                            Ok(ChatInfo { chat_id: cur.chat_id.unwrap_or_default(), first_name: cur.chat_name.clone() })
                        }
                        r => r,
                    }?;
                    Ok((bot.token().to_string(), me, chat))
                });
                match r {
                    Ok((token, me, chat)) => {
                        let cfg = {
                            let mut s = lock();
                            s.cfg.token = token;
                            s.cfg.chat_id = Some(chat.chat_id);
                            s.cfg.bot_name = me.first_name;
                            s.cfg.bot_username = me.username;
                            s.cfg.chat_name = chat.first_name;
                            s.cfg.clone()
                        };
                        let saved = save(&cfg);
                        lock().status = match saved {
                            Ok(()) => Status::Done(tr!("Verbunden. Jetzt „Testnachricht senden“ drücken.").into()),
                            Err(e) => Status::Failed(trf!("Verbunden, aber die Einstellungen konnten nicht gespeichert werden: {}", e)),
                        };
                    }
                    Err(e) => lock().status = Status::Failed(e.german()),
                }
            }
            Cmd::Test => {
                let cfg = lock().cfg.clone();
                let r = match (Bot::with_base(&base, &cfg.token), cfg.chat_id) {
                    (Ok(bot), Some(chat)) => bot.send(chat, test_text()),
                    _ => Err(TgError::NoMessage(cfg.bot_username.clone())),
                };
                record(&state, tr!("Test"), test_text(), r.as_ref().map_or_else(|e| SendResult::Failed(e.german()), |_| SendResult::Sent));
                lock().status = match r {
                    Ok(()) => Status::Done(trf!(
                        "Testnachricht gesendet um {}. Ist sie in Telegram angekommen, ist alles fertig.",
                        chrono::Local::now().format("%H:%M")
                    )),
                    Err(e) => Status::Failed(e.german()),
                };
            }
            Cmd::Disconnect => {
                let cfg = {
                    let mut s = lock();
                    s.cfg.token.clear();
                    s.cfg.chat_id = None;
                    s.cfg.bot_name.clear();
                    s.cfg.bot_username.clear();
                    s.cfg.chat_name.clear();
                    s.cfg.clone()
                };
                lock().status = match save(&cfg) {
                    Ok(()) => Status::Done(tr!("Getrennt. Token und Chat sind von diesem PC entfernt.").into()),
                    Err(e) => Status::Failed(trf!("Einstellungen konnten nicht gespeichert werden: {}", e)),
                };
            }
            Cmd::Status { text, png } => {
                let cfg = lock().cfg.clone();
                if !cfg.any_channel() {
                    continue;
                }
                if !cfg.wants(crate::notify::Category::Plan) {
                    record(&state, tr!("Alle Chars"), &text, SendResult::Skipped(tr!("Storage Plan wird nicht per Telegram geschickt").into()));
                    continue;
                }
                let mut fails = Vec::new();
                let mut shown = text.clone();
                if let (true, Ok(bot), Some(chat)) = (cfg.connected(), Bot::with_base(&base, &cfg.token), cfg.chat_id) {
                    let mut r = bot.send(chat, &text);
                    if let (Ok(()), Some(png)) = (&r, &png) {
                        r = bot.send_photo(chat, png, tr!("Status in Grindwatch"));
                    }
                    if png.is_some() {
                        shown = trf!("{}\n(mit Bild der Übersicht)", text);
                    }
                    if let Err(e) = r {
                        lock().status = Status::Failed(trf!("Nachricht nicht gesendet: {}", e.german()));
                        fails.push(("Telegram", e.german()));
                    }
                }
                // WhatsApp through CallMeBot takes text only.
                if cfg.wa_connected() {
                    if let Err(e) = wa_send(&cfg, &text) {
                        lock().wa_status = Status::Failed(trf!("Nachricht nicht gesendet: {}", e.german()));
                        fails.push(("WhatsApp", e.german()));
                    }
                }
                record(&state, tr!("Alle Chars"), &shown, outcome(&fails, cfg.connected() && cfg.wa_connected()));
            }
            Cmd::Overview { text, png } => {
                let cfg = lock().cfg.clone();
                let (true, Ok(bot), Some(chat)) = (cfg.connected(), Bot::with_base(&base, &cfg.token), cfg.chat_id) else { continue };
                let r = match &png {
                    Some(png) => bot.send_photo(chat, png, &text),
                    None => bot.send(chat, &text),
                };
                let shown = if png.is_some() { trf!("{}\n(mit Bild der kompakten Übersicht)", text) } else { text };
                if let Err(e) = &r {
                    lock().status = Status::Failed(trf!("Nachricht nicht gesendet: {}", e.german()));
                }
                record(&state, tr!("Alle Chars"), &shown, r.map_or_else(|e| SendResult::Failed(e.german()), |_| SendResult::Sent));
            }
            Cmd::WaConnect { phone, key } => {
                let r = match (crate::whatsapp::clean_phone(&phone), crate::whatsapp::clean_key(&key)) {
                    (None, _) => Err(crate::whatsapp::WaError::PhoneFormat),
                    (_, None) => Err(crate::whatsapp::WaError::KeyFormat),
                    (Some(phone), Some(key)) => {
                        let mut probe = lock().cfg.clone();
                        probe.wa_phone = phone.clone();
                        probe.wa_key = key.clone();
                        wa_send(&probe, crate::whatsapp::test_text()).map(|_| (phone, key))
                    }
                };
                record(&state, tr!("Test"), crate::whatsapp::test_text(), r.as_ref().map_or_else(|e| SendResult::Failed(format!("WhatsApp: {}", e.german())), |_| SendResult::Sent));
                match r {
                    Ok((phone, key)) => {
                        let cfg = {
                            let mut s = lock();
                            s.cfg.wa_phone = phone;
                            s.cfg.wa_key = key;
                            s.cfg.clone()
                        };
                        let saved = save(&cfg);
                        lock().wa_status = match saved {
                            Ok(()) => Status::Done(tr!("Verbunden. Eine Testnachricht ist unterwegs zu WhatsApp (kann ein, zwei Minuten dauern).").into()),
                            Err(e) => Status::Failed(trf!("Verbunden, aber die Einstellungen konnten nicht gespeichert werden: {}", e)),
                        };
                    }
                    Err(e) => lock().wa_status = Status::Failed(e.german()),
                }
            }
            Cmd::WaTest => {
                let cfg = lock().cfg.clone();
                let r = if cfg.wa_connected() { wa_send(&cfg, crate::whatsapp::test_text()) } else { Err(crate::whatsapp::WaError::KeyFormat) };
                record(&state, tr!("Test"), crate::whatsapp::test_text(), r.as_ref().map_or_else(|e| SendResult::Failed(format!("WhatsApp: {}", e.german())), |_| SendResult::Sent));
                lock().wa_status = match r {
                    Ok(()) => Status::Done(trf!(
                        "Testnachricht abgeschickt um {}. Kommt sie in WhatsApp an, ist alles fertig.",
                        chrono::Local::now().format("%H:%M")
                    )),
                    Err(e) => Status::Failed(e.german()),
                };
            }
            Cmd::WaDisconnect => {
                let cfg = {
                    let mut s = lock();
                    s.cfg.wa_phone.clear();
                    s.cfg.wa_key.clear();
                    s.cfg.clone()
                };
                let saved = save(&cfg);
                lock().wa_status = match saved {
                    Ok(()) => Status::Done(tr!("Getrennt. Nummer und Key sind von diesem PC entfernt.").into()),
                    Err(e) => Status::Failed(trf!("Einstellungen konnten nicht gespeichert werden: {}", e)),
                };
            }
            Cmd::Save => {
                let cfg = lock().cfg.clone();
                if let Err(e) = save(&cfg) {
                    lock().status = Status::Failed(trf!("Einstellungen konnten nicht gespeichert werden: {}", e));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{Category, Event, Incident, What};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const TOKEN: &str = "4242:Test_Token_ohne_Bedeutung_0000";

    #[test]
    fn history_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("grindwatch_tg_hist_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("telegram-verlauf.csv");
        let state = Mutex::new(TgState { cfg: TelegramConfig::default(), status: Status::Idle, wa_status: Status::Idle, history: Default::default(), log: Some(path.clone()), status_asked: false });
        record(&state, "Lisel_Hexe", "☠️ Lisel_Hexe ist tot (HP 0)\nWie: HP schnell; 6 Monster", SendResult::Sent);
        record(&state, "Bandito", "⚖️ Gewicht", SendResult::Skipped("für diesen Char ausgeschaltet".into()));
        record(&state, "Test", TEST_TEXT, SendResult::Failed("Keine Verbindung".into()));
        let back = read_history(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(back.len(), 3);
        assert_eq!(back[0].char, "Lisel_Hexe");
        assert_eq!(back[0].text, "☠️ Lisel_Hexe ist tot (HP 0) / Wie: HP schnell, 6 Monster");
        assert_eq!(back[1].result, SendResult::Skipped("für diesen Char ausgeschaltet".into()));
        assert_eq!(back[2].result, SendResult::Failed("Keine Verbindung".into()));
        assert_eq!(state.lock().unwrap().history.len(), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tokens_from_pasted_text() {
        assert_eq!(clean_token(TOKEN).as_deref(), Some(TOKEN));
        assert_eq!(clean_token(&format!("  {}\n", TOKEN)).as_deref(), Some(TOKEN));
        assert_eq!(clean_token(&format!("\"{}\"", TOKEN)).as_deref(), Some(TOKEN));
        assert_eq!(clean_token(&format!("bot{}", TOKEN)).as_deref(), Some(TOKEN));
        for bad in ["", "hallo", "4242", "4242:", ":Test_Token_ohne_Bedeutung_0000", "abc:Test_Token_ohne_Bedeutung_0000", "4242:Test/../getMe?x=AAAAAAAAAAAAAAAA", "4242:Test_Token ohne_Bedeutung_0000"] {
            assert_eq!(clean_token(bad), None, "{bad:?}");
        }
        assert_eq!(Bot::new("kein token").unwrap_err(), TgError::TokenFormat);
        assert!(!format!("{:?}", Bot::new(TOKEN).unwrap()).contains("Test_Token"));
    }

    #[test]
    fn get_me_answers() {
        let ok = r#"{"ok":true,"result":{"id":110201543,"is_bot":true,"first_name":"RO Tracker","username":"mein_ro_bot","can_join_groups":true}}"#;
        assert_eq!(parse_get_me(200, ok), Ok(BotInfo { first_name: "RO Tracker".into(), username: "mein_ro_bot".into() }));
        assert_eq!(parse_get_me(401, r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#), Err(TgError::Unauthorized));
        assert_eq!(parse_get_me(404, r#"{"ok":false,"error_code":404,"description":"Not Found"}"#), Err(TgError::Unauthorized));
        assert_eq!(parse_get_me(404, "<html>Not Found</html>"), Err(TgError::Unauthorized));
        assert_eq!(parse_get_me(502, "<html>Bad Gateway</html>"), Err(TgError::Server(502)));
        assert_eq!(parse_get_me(200, "{}"), Err(TgError::BadAnswer));
        assert_eq!(parse_get_me(200, "kaputt"), Err(TgError::BadAnswer));
    }

    #[test]
    fn get_updates_answers() {
        assert_eq!(parse_updates(200, r#"{"ok":true,"result":[]}"#), Ok(None), "no message to the bot yet");
        let body = r#"{"ok":true,"result":[
            {"update_id":1,"message":{"message_id":1,"from":{"id":5,"is_bot":false,"first_name":"Robert"},"chat":{"id":5,"first_name":"Robert","type":"private"},"date":1760000000,"text":"/start"}},
            {"update_id":2,"message":{"message_id":2,"from":{"id":9,"is_bot":false,"first_name":"Gruppe"},"chat":{"id":-100,"title":"RO","type":"group"},"date":1760000100,"text":"hi"}},
            {"update_id":3,"edited_message":{"message_id":1,"chat":{"id":5,"type":"private"},"date":1760000200}},
            {"update_id":4,"message":{"message_id":3,"from":{"id":7,"is_bot":false,"first_name":"Robert Handy","username":"robert"},"chat":{"id":7,"first_name":"Robert Handy","username":"robert","type":"private"},"date":1760000050,"text":"hallo"}}
        ]}"#;
        assert_eq!(parse_updates(200, body), Ok(Some(ChatInfo { chat_id: 7, first_name: "Robert Handy".into() })), "newest private message");
        assert_eq!(
            parse_updates(409, r#"{"ok":false,"error_code":409,"description":"Conflict: can't use getUpdates method while webhook is active; use deleteWebhook to delete the webhook first"}"#),
            Err(TgError::Conflict)
        );
        assert_eq!(parse_updates(401, r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#), Err(TgError::Unauthorized));
    }

    #[test]
    fn send_message_answers() {
        let ok = r#"{"ok":true,"result":{"message_id":12,"from":{"id":1,"is_bot":true,"first_name":"RO Tracker"},"chat":{"id":7,"type":"private"},"date":1760000300,"text":"x"}}"#;
        assert_eq!(parse_send(200, ok), Ok(()));
        assert_eq!(parse_send(403, r#"{"ok":false,"error_code":403,"description":"Forbidden: bot was blocked by the user"}"#), Err(TgError::Forbidden));
        assert_eq!(parse_send(400, r#"{"ok":false,"error_code":400,"description":"Bad Request: chat not found"}"#), Err(TgError::ChatNotFound));
        assert_eq!(
            parse_send(429, r#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 7","parameters":{"retry_after":7}}"#),
            Err(TgError::Flood(7))
        );
        assert_eq!(
            parse_send(400, r#"{"ok":false,"error_code":400,"description":"Bad Request: message text is empty"}"#),
            Err(TgError::Api(400, "Bad Request: message text is empty".into()))
        );
        assert!(TgError::Flood(7).transient() && !TgError::Flood(60).transient() && !TgError::Unauthorized.transient());
        for e in [TgError::Unauthorized, TgError::NoMessage("mein_ro_bot".into()), TgError::Timeout, TgError::Offline] {
            assert!(!e.german().is_empty());
        }
        assert!(TgError::NoMessage("mein_ro_bot".into()).german().contains("@mein_ro_bot"));
    }

    /// A tiny HTTP server on localhost standing in for api.telegram.org: answers each request
    /// with `answer(path, body)` and records (path, body).
    fn mock(answer: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<(String, String)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let log = Arc::new(Mutex::new(Vec::new()));
        let lg = log.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head_end, len) = loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break (None, 0);
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                        let len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                        break (Some(p + 4), len);
                    }
                };
                let Some(start) = head_end else { continue };
                while buf.len() < start + len {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..start]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let body = String::from_utf8_lossy(&buf[start..(start + len).min(buf.len())]).to_string();
                let (status, text) = answer(&path, &body);
                lg.lock().unwrap().push((path, body));
                let resp = format!("HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, text.len(), text);
                let _ = s.write_all(resp.as_bytes());
            }
        });
        (base, log)
    }

    fn telegram_like(path: &str, _body: &str) -> (u16, String) {
        if !path.starts_with(&format!("/bot{}/", TOKEN)) {
            return (404, r#"{"ok":false,"error_code":404,"description":"Not Found"}"#.into());
        }
        let method = path.rsplit('/').next().unwrap_or("");
        let ok = match method {
            "getMe" => r#"{"ok":true,"result":{"id":110201543,"is_bot":true,"first_name":"RO Tracker","username":"mein_ro_bot"}}"#,
            "getUpdates" => r#"{"ok":true,"result":[{"update_id":5,"message":{"message_id":1,"from":{"id":77,"is_bot":false,"first_name":"Robert"},"chat":{"id":77,"first_name":"Robert","type":"private"},"date":1760000000,"text":"/start"}}]}"#,
            "sendMessage" | "sendPhoto" => r#"{"ok":true,"result":{"message_id":9,"chat":{"id":77,"type":"private"},"date":1760000001}}"#,
            _ => return (404, r#"{"ok":false,"error_code":404,"description":"Not Found"}"#.into()),
        };
        (200, ok.into())
    }

    #[test]
    fn requests_against_a_local_server() {
        let (base, log) = mock(telegram_like);
        let bot = Bot::with_base(&base, TOKEN).unwrap().with_timeout(Duration::from_secs(5));
        let me = bot.get_me().unwrap();
        assert_eq!(me.username, "mein_ro_bot");
        assert_eq!(bot.find_chat(&me).unwrap(), ChatInfo { chat_id: 77, first_name: "Robert".into() });
        bot.send(77, "⚖️ Lisel_Hexe: Gewicht 55 % \"x\"").unwrap();
        let wrong = Bot::with_base(&base, "999999:Falscher_Token_ohne_Bedeutung").unwrap();
        assert_eq!(wrong.get_me(), Err(TgError::Unauthorized));
        let log = log.lock().unwrap();
        let sent = log.iter().find(|(p, _)| p.ends_with("/sendMessage")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&sent.1).unwrap();
        assert_eq!(v["chat_id"], 77);
        assert_eq!(v["text"], "⚖️ Lisel_Hexe: Gewicht 55 % \"x\"");
        assert!(log.iter().any(|(p, b)| p.ends_with("/getUpdates") && b.contains("\"allowed_updates\":[\"message\"]")));
    }

    #[test]
    fn photo_as_multipart() {
        let (base, log) = mock(telegram_like);
        let bot = Bot::with_base(&base, TOKEN).unwrap().with_timeout(Duration::from_secs(5));
        let png = crate::imageops::png_bytes_rgba(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        bot.send_photo(77, &png, "Status in Grindwatch").unwrap();
        let log = log.lock().unwrap();
        let (path, body) = log.iter().find(|(p, _)| p.ends_with("/sendPhoto")).unwrap();
        assert!(path.ends_with("/sendPhoto"));
        assert!(body.contains("name=\"chat_id\"\r\n\r\n77\r\n"), "{body}");
        assert!(body.contains("name=\"caption\"\r\n\r\nStatus in Grindwatch\r\n"));
        assert!(body.contains("name=\"photo\"; filename=\"status.png\"\r\nContent-Type: image/png"));
        assert!(body.contains("PNG"));
    }

    #[test]
    fn one_retry_after_a_server_error() {
        let calls = Arc::new(Mutex::new(0));
        let c = calls.clone();
        let (base, _) = mock(move |p, b| {
            let mut n = c.lock().unwrap();
            *n += 1;
            if *n == 1 {
                (502, "<html>Bad Gateway</html>".into())
            } else {
                telegram_like(p, b)
            }
        });
        let bot = Bot::with_base(&base, TOKEN).unwrap().with_timeout(Duration::from_secs(2));
        bot.send(77, "hallo").unwrap();
        assert_eq!(*calls.lock().unwrap(), 2);
    }

    #[test]
    fn a_silent_server_times_out() {
        // A server that never answers: a timeout, not a hang. Without its own timeout WinHTTP
        // waits 90 s for the answer's headers; with 600 ms both tries took 8.5 s on the PC that
        // makes the releases (the bound of 5 s failed there on every run since 1.3.26).
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://127.0.0.1:{}", silent.local_addr().unwrap().port());
        let bot = Bot::with_base(&addr, TOKEN).unwrap().with_timeout(Duration::from_millis(600));
        let t = Instant::now();
        let e = bot.get_me().unwrap_err();
        assert!(matches!(e, TgError::Timeout | TgError::Offline), "{:?}", e);
        assert!(t.elapsed() < Duration::from_secs(30), "{:?}", t.elapsed());
        drop(silent);
    }

    #[test]
    fn nobody_listening() {
        let closed = Bot::with_base("http://127.0.0.1:9", TOKEN).unwrap().with_timeout(Duration::from_millis(600));
        assert!(matches!(closed.get_me(), Err(TgError::Offline | TgError::Timeout)));
    }

    fn wait(n: &Notifier, done: impl Fn(&TgState) -> bool) {
        let t = Instant::now();
        while !done(&n.state()) {
            assert!(t.elapsed() < Duration::from_secs(15), "{:?}", n.state().status);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn notifier_connects_tests_and_sends() {
        let (base, log) = mock(telegram_like);
        let saved: Arc<Mutex<Vec<TelegramConfig>>> = Arc::new(Mutex::new(Vec::new()));
        let sv = saved.clone();
        let n = Notifier::spawn(TelegramConfig::default(), &base, Box::new(move |c| {
            sv.lock().unwrap().push(c.clone());
            Ok(())
        }));
        // Not connected yet: notes are dropped.
        let ev = |what: What| Event { char: "Lisel_Hexe".into(), what, map: Some("Nordfeld Cave 2F".into()), at: 0.0, cause: None, since: None };
        assert!(n.send(Cmd::Note(ev(What::Incident(Incident::HpZero)).note(&|_| "14:32".into()))));
        n.act(Cmd::Connect("kaputt".into()), "verbinde…");
        wait(&n, |s| matches!(s.status, Status::Failed(_)));
        assert_eq!(n.state().status, Status::Failed(TgError::TokenFormat.german()));
        n.act(Cmd::Connect(format!(" {} ", TOKEN)), "verbinde…");
        wait(&n, |s| matches!(s.status, Status::Done(_)));
        {
            let s = n.state();
            assert!(s.cfg.connected());
            assert_eq!((s.cfg.chat_id, s.cfg.bot_username.as_str(), s.cfg.chat_name.as_str()), (Some(77), "mein_ro_bot", "Robert"));
            assert_eq!(s.cfg.token, TOKEN);
        }
        assert_eq!(saved.lock().unwrap().last().map(|c| c.chat_id), Some(Some(77)));
        n.act(Cmd::Test, "sende…");
        wait(&n, |s| matches!(&s.status, Status::Done(t) if t.starts_with("Testnachricht")));
        n.send(Cmd::Note(ev(What::Incident(Incident::HpZero)).note(&|_| "14:32".into())));
        n.send(Cmd::Note(ev(What::Incident(Incident::HpZero)).note(&|_| "14:33".into())));
        let muted = Event { char: "Bandito".into(), what: What::Card("Poring Card".into()), map: None, at: 0.0, cause: None, since: None };
        n.state().cfg.set_muted("Bandito", true);
        n.send(Cmd::Note(muted.note(&|_| "14:34".into())));
        n.send(Cmd::Note(ev(What::Card("Poring Card".into())).note(&|_| "14:35".into())));
        let t = Instant::now();
        while log.lock().unwrap().iter().filter(|(p, _)| p.ends_with("/sendMessage")).count() < 3 && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(200));
        let texts: Vec<String> = log
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.ends_with("/sendMessage"))
            .map(|(_, b)| serde_json::from_str::<serde_json::Value>(b).unwrap()["text"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            texts,
            vec![
                TEST_TEXT.to_string(),
                "☠️ Lisel_Hexe ist tot · Nordfeld Cave 2F · 14:32".to_string(),
                "🃏 Lisel_Hexe hat eine Karte gefunden: Poring Card · Nordfeld Cave 2F · 14:35".to_string(),
            ],
            "second death within the cooldown and the muted char are not sent"
        );
        assert_eq!(ev(What::Card("x Card".into())).category(), Category::Card);
        n.act(Cmd::Disconnect, "trenne…");
        wait(&n, |s| !s.cfg.connected() && matches!(s.status, Status::Done(_)));
        let last = saved.lock().unwrap().last().cloned().unwrap();
        assert!(last.token.is_empty() && last.chat_id.is_none() && last.muted == vec!["Bandito".to_string()]);
    }

    #[test]
    fn notifier_reports_no_message_and_bad_token() {
        let (base, _) = mock(|p, b| if p.ends_with("/getUpdates") { (200, r#"{"ok":true,"result":[]}"#.into()) } else { telegram_like(p, b) });
        let n = Notifier::spawn(TelegramConfig::default(), &base, Box::new(|_| Ok(())));
        n.act(Cmd::Connect(TOKEN.into()), "verbinde…");
        wait(&n, |s| matches!(s.status, Status::Failed(_)));
        assert_eq!(n.state().status, Status::Failed(TgError::NoMessage("mein_ro_bot".into()).german()));
        assert!(!n.state().cfg.connected());
        n.act(Cmd::Connect("12345:Anderer_Token_ohne_Bedeutung".into()), "verbinde…");
        wait(&n, |s| matches!(&s.status, Status::Failed(t) if t.contains("401")));
        let shown = format!("{:?}", n.state());
        assert!(!shown.contains("Anderer_Token") && !shown.contains("Test_Token"), "{}", shown);
    }

    #[test]
    fn notifier_over_whatsapp_only() {
        let (wa, log) = mock(|p, _| if p.contains("apikey=999") { (203, "APIKey is invalid. Please create a new one.".into()) } else { (200, "<b>Message queued.</b>".into()) });
        let saved: Arc<Mutex<Vec<TelegramConfig>>> = Arc::new(Mutex::new(Vec::new()));
        let sv = saved.clone();
        // Telegram stays unset: its address is never asked.
        let n = Notifier::spawn_with(TelegramConfig::default(), "http://127.0.0.1:9", &wa, Box::new(move |c| {
            sv.lock().unwrap().push(c.clone());
            Ok(())
        }));
        n.act(Cmd::WaConnect { phone: "0151 12345678".into(), key: "123".into() }, "verbinde…");
        wait(&n, |s| matches!(s.wa_status, Status::Failed(_)));
        assert_eq!(n.state().wa_status, Status::Failed(crate::whatsapp::WaError::PhoneFormat.german()));
        n.act(Cmd::WaConnect { phone: "+49 151 12345678".into(), key: "999".into() }, "verbinde…");
        wait(&n, |s| matches!(s.wa_status, Status::Failed(_)));
        assert_eq!(n.state().wa_status, Status::Failed(crate::whatsapp::WaError::BadKey.german()));
        assert!(!n.state().cfg.wa_connected());
        n.act(Cmd::WaConnect { phone: "+49 151 12345678".into(), key: "Your APIKEY is 123123.".into() }, "verbinde…");
        wait(&n, |s| matches!(s.wa_status, Status::Done(_)));
        {
            let s = n.state();
            assert_eq!((s.cfg.wa_phone.as_str(), s.cfg.wa_key.as_str()), ("+4915112345678", "123123"));
        }
        assert_eq!(saved.lock().unwrap().last().map(|c| c.wa_key.clone()).as_deref(), Some("123123"));
        assert!(n.state().status == Status::Idle, "the Telegram part stays as it was");
        let ev = Event { char: "Lisel_Hexe".into(), what: What::Card("Poring Card".into()), map: None, at: 0.0, cause: None, since: None };
        n.send(Cmd::Note(ev.note(&|_| "14:35".into())));
        let t = Instant::now();
        while log.lock().unwrap().len() < 3 && t.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let paths: Vec<String> = log.lock().unwrap().iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(paths.len(), 3, "{:?}", paths);
        assert!(paths.iter().all(|p| p.starts_with("/whatsapp.php?phone=%2B4915112345678&text=")), "{:?}", paths);
        assert!(paths[2].contains("Poring%20Card") && paths[2].ends_with("&apikey=123123"), "{}", paths[2]);
        wait(&n, |s| s.history.back().map_or(false, |h| h.text.contains("Poring Card") && h.result == SendResult::Sent));
        n.act(Cmd::WaDisconnect, "trenne…");
        wait(&n, |s| matches!(s.wa_status, Status::Done(_)));
        assert!(!n.state().cfg.any_channel());
        let shown = format!("{:?}", n.state());
        assert!(!shown.contains("123123") && !shown.contains("4915112345678"), "{}", shown);
    }

    #[test]
    fn what_asks_for_the_status() {
        for t in ["Status", "status", " /status ", "/status@mein_ro_bot", "Status?", "STATUS!", "status ?"] {
            assert!(asks_status(t), "{t:?}");
        }
        for t in ["Statusbericht", "wie ist der Status", "/start", "", "/", "Stat us"] {
            assert!(!asks_status(t), "{t:?}");
        }
    }

    #[test]
    fn only_the_own_chat_and_no_old_message_asks() {
        let now = 1_760_000_000;
        let m = |chat_id: i64, age: i64, text: &str| Incoming { chat_id, date: now - age, text: text.into() };
        // Another chat that knows the bot gets nothing; the own chat with another text neither.
        assert!(!status_asked(&[m(99, 0, "Status"), m(77, 0, "hallo")], 77, now, true));
        assert!(status_asked(&[m(99, 0, "Status"), m(77, 0, "/status")], 77, now, false));
        // Sent while the tracker did not run: not answered after a start, but while it asked
        // Telegram all along the date does not count (the PC's clock may be off).
        assert!(!status_asked(&[m(77, ASK_MAX_AGE + 1, "Status")], 77, now, false));
        assert!(status_asked(&[m(77, ASK_MAX_AGE, "Status")], 77, now, false));
        assert!(status_asked(&[m(77, 7200, "Status")], 77, now, true));
    }

    #[test]
    fn new_messages_and_the_next_offset() {
        let body = r#"{"ok":true,"result":[
            {"update_id":5,"message":{"message_id":1,"from":{"id":77,"is_bot":false,"first_name":"Robert"},"chat":{"id":77,"type":"private"},"date":1760000000,"text":"Status"}},
            {"update_id":6,"message":{"message_id":2,"from":{"id":8,"is_bot":true,"first_name":"Bot"},"chat":{"id":77,"type":"private"},"date":1760000001,"text":"Status"}},
            {"update_id":7,"message":{"message_id":3,"from":{"id":77,"is_bot":false},"chat":{"id":77,"type":"private"},"date":1760000002,"sticker":{}}}
        ]}"#;
        let u = parse_incoming(200, body).unwrap();
        assert_eq!(u.next, Some(8));
        assert_eq!(u.messages, vec![
            Incoming { chat_id: 77, date: 1760000000, text: "Status".into() },
            Incoming { chat_id: 77, date: 1760000002, text: String::new() },
        ]);
        assert_eq!(parse_incoming(200, r#"{"ok":true,"result":[]}"#).unwrap(), Updates { next: None, messages: vec![] });
        assert_eq!(parse_incoming(409, r#"{"ok":false,"error_code":409,"description":"Conflict: terminated by other getUpdates request"}"#), Err(TgError::Conflict));
    }

    #[test]
    fn answers_status_from_the_own_chat() {
        let calls = Arc::new(Mutex::new(0u32));
        let c = calls.clone();
        let (base, log) = mock(move |p, b| {
            if !p.ends_with("/getUpdates") {
                return if p.ends_with("/setMyCommands") { (200, r#"{"ok":true,"result":true}"#.into()) } else { telegram_like(p, b) };
            }
            let mut n = c.lock().unwrap();
            *n += 1;
            let now = chrono::Utc::now().timestamp();
            let msg = |id: i64, chat: i64, text: &str| format!(r#"{{"update_id":{id},"message":{{"message_id":{id},"from":{{"id":{chat},"is_bot":false,"first_name":"X"}},"chat":{{"id":{chat},"type":"private"}},"date":{now},"text":"{text}"}}}}"#);
            let result = match *n {
                1 => format!("{},{}", msg(5, 99, "Status"), msg(6, 77, "hallo")),
                2 => msg(7, 77, "/status"),
                _ => String::new(),
            };
            (200, format!(r#"{{"ok":true,"result":[{result}]}}"#))
        });
        let cfg = TelegramConfig { token: TOKEN.into(), chat_id: Some(77), ..Default::default() };
        assert!(cfg.status_cmd, "on by default");
        let n = Notifier::spawn(cfg, &base, Box::new(|_| Ok(())));
        let t = Instant::now();
        while !n.take_status_ask() {
            assert!(t.elapsed() < Duration::from_secs(15), "no ask after {:?}", log.lock().unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(*calls.lock().unwrap() >= 2);
        // One ask for one message, and none from the other chat.
        while *calls.lock().unwrap() < 4 {
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!n.take_status_ask());
        {
            let log = log.lock().unwrap();
            let menu = log.iter().find(|(p, _)| p.ends_with("/setMyCommands")).map(|(_, b)| b.clone()).unwrap_or_default();
            assert!(menu.contains(r#""command":"status""#), "{menu}");
            let polls: Vec<serde_json::Value> = log.iter().filter(|(p, _)| p.ends_with("/getUpdates")).map(|(_, b)| serde_json::from_str(b).unwrap()).collect();
            assert_eq!(polls[0]["timeout"], POLL_WAIT);
            assert_eq!(polls[0]["allowed_updates"], serde_json::json!(["message"]));
            assert!(polls[0].get("offset").is_none());
            assert_eq!((polls[1]["offset"].as_i64(), polls[2]["offset"].as_i64()), (Some(7), Some(8)));
        }
        // The answer: the picture with its line, else the overview as text.
        let png = crate::imageops::png_bytes_rgba(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        n.send(Cmd::Overview { text: "Status um 14:32".into(), png: Some(png) });
        n.send(Cmd::Overview { text: "Status um 14:33\nLisel_Hexe: 1,62 Mio /h".into(), png: None });
        wait(&n, |s| s.history.len() == 2);
        let log = log.lock().unwrap();
        let photo = log.iter().find(|(p, _)| p.ends_with("/sendPhoto")).map(|(_, b)| b.clone()).unwrap();
        assert!(photo.contains("name=\"chat_id\"\r\n\r\n77\r\n") && photo.contains("name=\"caption\"\r\n\r\nStatus um 14:32\r\n"), "{photo}");
        let text = log.iter().find(|(p, _)| p.ends_with("/sendMessage")).map(|(_, b)| serde_json::from_str::<serde_json::Value>(b).unwrap()).unwrap();
        assert_eq!(text["text"], "Status um 14:33\nLisel_Hexe: 1,62 Mio /h");
        let s = n.state();
        assert_eq!(s.history[0].text, "Status um 14:32\n(mit Bild der kompakten Übersicht)");
        assert!(s.history.iter().all(|h| h.result == SendResult::Sent && h.char == "Alle Chars"));
    }

    #[test]
    fn connecting_the_same_bot_again_keeps_the_chat() {
        // The answers to "Status" confirm every message, so getUpdates has none left.
        let (base, _) = mock(|p, b| if p.ends_with("/getUpdates") { (200, r#"{"ok":true,"result":[]}"#.into()) } else { telegram_like(p, b) });
        let cfg = TelegramConfig { token: TOKEN.into(), chat_id: Some(77), chat_name: "Robert".into(), ..Default::default() };
        let n = Notifier::spawn(cfg, &base, Box::new(|_| Ok(())));
        n.act(Cmd::Connect(TOKEN.into()), "verbinde…");
        wait(&n, |s| !matches!(s.status, Status::Busy(_)));
        {
            let s = n.state();
            assert!(matches!(s.status, Status::Done(_)), "{:?}", s.status);
            assert_eq!((s.cfg.chat_id, s.cfg.chat_name.as_str()), (Some(77), "Robert"));
        }
        // Another bot still needs a message to it.
        n.act(Cmd::Connect("12345:Anderer_Token_ohne_Bedeutung".into()), "verbinde…");
        wait(&n, |s| !matches!(s.status, Status::Busy(_)));
        assert!(matches!(n.state().status, Status::Failed(_)));
    }

    #[test]
    fn no_asking_while_switched_off() {
        let (base, log) = mock(|p, b| if p.ends_with("/getUpdates") { (200, r#"{"ok":true,"result":[]}"#.into()) } else { telegram_like(p, b) });
        let cfg = TelegramConfig { token: TOKEN.into(), chat_id: Some(77), status_cmd: false, ..Default::default() };
        let n = Notifier::spawn(cfg, &base, Box::new(|_| Ok(())));
        std::thread::sleep(Duration::from_millis(2500));
        assert!(log.lock().unwrap().is_empty(), "nothing goes to Telegram");
        n.state().cfg.status_cmd = true;
        let t = Instant::now();
        while !log.lock().unwrap().iter().any(|(p, _)| p.ends_with("/getUpdates")) {
            assert!(t.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
