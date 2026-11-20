//! The operator's update block ("Updatesperre"): an installation named in [`FILE`] next to the
//! market database (the form of `debugreq::FILE`: `{"<installation or its first 8 or more
//! characters>": "2099-12-31 23:59"}`, local time) stays on the version it runs until then, and is
//! not told so. Its tracker shows no update button, "Nach Updates suchen" finds its own version
//! the newest, `update-verlauf.txt` names no newer version, and the download link gives it its own
//! version (`market_server::held_answer`):
//!
//! * its update line (`market_server::wait_for_release`) names no version on offer, none as tested
//!   and no request to update (`update::WANTED_FILE`), and is not answered when a release comes;
//! * no answer to it names the version on offer (`update::VERSION_HEADER`, which starts a check,
//!   `update::hint`);
//! * the check of the version on offer (`GET /api/v1/update`) answers with its own version;
//! * `/download` shows its own version and serves that program from the archive of versions
//!   offered before (`delta::ARCHIVE`, the newest `delta::KEEP`); without that copy the page says
//!   no version is on offer. The difference to the version on offer is not there for it.
//!
//! Why: on 2026-11-20 the operator wanted one player's tracker held at its version, past the
//! download link too, without the player hearing of it.
//!
//! Who asks: the update line names the installation and the version it runs (`install=`,
//! `mine=`); the check names the installation from 1.3.299 (`update::Checker`), before it came
//! without one; a browser on the download page names nothing. So for each blocked installation
//! the server keeps the version its line named last and a mark of each address its line or check
//! came from ([`STATE_FILE`]), and a request without an installation from such an address counts
//! as the blocked one's. A request naming another installation never does: from 1.3.299 a second
//! tracker at the same address (one household) is not held, and its downloads name its
//! installation too (`market_server::update_json`); a browser there, and a tracker up to 1.3.297,
//! is held. The mark is SHA-256 of a random value of the file and the address (of an IPv6 address
//! its /64, which a home line keeps while the address itself changes daily), never the address:
//! the server still keeps no address. An address of the server's own PC (loopback) never counts:
//! behind Caddy or a tunnel every connection comes from there, and should the proxy one day not
//! name the player's address, every request would look like the blocked one's and every player
//! would be held. Marks not seen for [`ADDRESS_DAYS`] go, and all of an
//! installation once its block is over. A player who changes address with the tracker closed and
//! then downloads in a browser, or has someone else download, gets the version on offer: the
//! download names nothing that tells them from anyone else.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The operator's list next to the database.
pub const FILE: &str = "update-sperre.json";
/// What the server keeps of the blocked installations beside it (`Kept`).
pub const STATE_FILE: &str = "update-sperre-stand.json";
/// Days an address counts for a blocked installation after its line or check came from it last.
pub const ADDRESS_DAYS: i64 = 30;
/// A mark seen again is written down at most this often: a held line comes every
/// `update::LINE_HOLD`.
const REFRESH_SECS: i64 = 6 * 3600;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    /// The random value of the marks (`mark`), made with the file.
    #[serde(default)]
    salt: String,
    /// Installation (lower case) → the version its line named last.
    #[serde(default)]
    versions: BTreeMap<String, String>,
    /// Mark of an address → the blocked installation last seen there.
    #[serde(default)]
    addresses: BTreeMap<String, Seen>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Seen {
    install: String,
    /// Unix seconds.
    at: i64,
}

/// A request held back: the version it is held at, when its line named one.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub version: Option<String>,
}

/// The server's view of [`FILE`] and [`STATE_FILE`].
pub struct Block {
    book: crate::debugreq::Book,
    path: Option<PathBuf>,
    /// [`STATE_FILE`], read at the first need.
    kept: Mutex<Option<Kept>>,
}

impl Block {
    /// The lists in the folder `dir` (the database's).
    pub fn new(dir: Option<&Path>) -> Block {
        Block { book: crate::debugreq::Book::named(dir, FILE), path: dir.map(|d| d.join(STATE_FILE)), kept: Mutex::new(None) }
    }

    fn blocked(&self, install: &str, now: i64) -> bool {
        self.book.left_at(install, now).is_some()
    }

    /// A request of `install` from `ip` (its update line; its check from 1.3.299), its tracker
    /// running `mine`: held when the operator blocks it, and then its version and the mark of the
    /// address are kept.
    pub fn note(&self, install: &str, mine: Option<&str>, ip: IpAddr, now: i64) -> Option<Held> {
        let install = install.trim().to_ascii_lowercase();
        if install.is_empty() || !self.blocked(&install, now) {
            return None;
        }
        let mine = mine.and_then(crate::update::Version::parse).map(|v| v.to_string());
        let mut guard = self.lock();
        let kept = self.load(&mut guard);
        let mut changed = false;
        if let Some(v) = mine.filter(|v| kept.versions.get(&install) != Some(v)) {
            kept.versions.insert(install.clone(), v);
            changed = true;
        }
        if counts(ip) {
            let mark = mark(&kept.salt, ip);
            if !kept.addresses.get(&mark).is_some_and(|s| s.install == install && now - s.at < REFRESH_SECS) {
                kept.addresses.insert(mark, Seen { install: install.clone(), at: now });
                changed = true;
            }
        }
        let held = Held { version: kept.versions.get(&install).cloned() };
        if changed {
            self.prune(kept, now);
            self.save(kept);
        }
        Some(held)
    }

    /// Whether a request is held: one naming an installation (`install`) when the operator blocks
    /// that one, one naming none when its address (`ip`) is a blocked installation's.
    pub fn held(&self, install: Option<&str>, ip: IpAddr, now: i64) -> Option<Held> {
        if !self.book.any_at(now) {
            return None;
        }
        let mut guard = self.lock();
        let kept = self.load(&mut guard);
        let install = match install.map(|i| i.trim().to_ascii_lowercase()).filter(|i| !i.is_empty()) {
            Some(i) => i,
            None if counts(ip) => kept.addresses.get(&mark(&kept.salt, ip)).filter(|s| now - s.at < ADDRESS_DAYS * 86_400)?.install.clone(),
            None => return None,
        };
        self.blocked(&install, now).then(|| Held { version: kept.versions.get(&install).cloned() })
    }

    fn lock(&self) -> MutexGuard<'_, Option<Kept>> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// [`STATE_FILE`] as kept, read at the first need; a missing or broken one starts empty with a
    /// new random value.
    fn load<'a>(&self, guard: &'a mut MutexGuard<'_, Option<Kept>>) -> &'a mut Kept {
        if guard.is_none() {
            let mut kept: Kept = self.path.as_ref().and_then(|p| crate::textfile::read(p).ok()).and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default();
            if kept.salt.is_empty() {
                kept.salt = format!("{}{}", crate::market::new_install_id(), crate::market::new_install_id());
                self.save(&kept);
            }
            **guard = Some(kept);
        }
        guard.as_mut().expect("loaded")
    }

    /// Drops the marks not seen for `ADDRESS_DAYS` and everything of installations no longer
    /// blocked.
    fn prune(&self, kept: &mut Kept, now: i64) {
        kept.addresses.retain(|_, s| now - s.at < ADDRESS_DAYS * 86_400 && self.blocked(&s.install, now));
        kept.versions.retain(|i, _| self.blocked(i, now));
    }

    /// Written whole and then put in place, so a crash never leaves half a file.
    fn save(&self, kept: &Kept) {
        let Some(path) = &self.path else { return };
        let Ok(text) = serde_json::to_string_pretty(kept) else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("neu");
        if std::fs::write(&tmp, text + "\n").is_err() || std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// Whether an address can stand for a player: not the server's own PC (see the module's notes).
fn counts(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    !ip.is_loopback() && !ip.is_unspecified()
}

/// 16 hex digits of SHA-256(`salt`, the address): of an IPv6 address its /64.
fn mark(salt: &str, ip: IpAddr) -> String {
    let addr = match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
    };
    let mut h = crate::update::sha256::Sha256::new();
    h.update(salt.as_bytes());
    h.update(b"|");
    h.update(addr.as_bytes());
    crate::update::sha256::hex(&h.finish())[..16].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("grindwatch_updateblock_{}_{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    const NOW: i64 = 1_763_650_000;

    /// Without a list nothing is held and nothing is written; a blocked installation is held by
    /// its id and, once its line came, by its address, at the version the line named; another
    /// installation at that address is not, a request naming none there is.
    #[test]
    fn a_blocked_installation_is_held_by_its_id_and_its_address() {
        let d = dir("held");
        let b = Block::new(Some(&d));
        assert_eq!(b.note("b382af6668ba9c4b", Some("1.3.290"), ip("203.0.113.7"), NOW), None);
        assert_eq!(b.held(None, ip("203.0.113.7"), NOW), None);
        assert!(!d.join(STATE_FILE).exists(), "nothing blocked: nothing kept");

        std::fs::write(d.join(FILE), r#"{"B382AF66": "2099-12-31 23:59"}"#).unwrap();
        assert_eq!(b.held(None, ip("203.0.113.7"), NOW), None, "its address is not known yet");
        assert_eq!(b.held(Some("b382af6668ba9c4b"), ip("198.51.100.1"), NOW), Some(Held { version: None }));
        assert_eq!(b.note("b382af6668ba9c4b", Some("1.3.290"), ip("203.0.113.7"), NOW), Some(Held { version: Some("1.3.290".into()) }));
        assert_eq!(b.held(None, ip("203.0.113.7"), NOW + 60), Some(Held { version: Some("1.3.290".into()) }));
        assert_eq!(b.held(Some("0123456789abcdef"), ip("203.0.113.7"), NOW + 60), None, "another tracker there names itself");
        assert_eq!(b.held(None, ip("198.51.100.1"), NOW + 60), None);
        assert_eq!(b.note("0123456789abcdef", Some("1.3.297"), ip("203.0.113.7"), NOW), None);

        let kept = std::fs::read_to_string(d.join(STATE_FILE)).unwrap();
        assert!(!kept.contains("203.0.113.7"), "no address is written: {kept}");
        // A restart reads it again.
        let again = Block::new(Some(&d));
        assert_eq!(again.held(None, ip("203.0.113.7"), NOW + 60), Some(Held { version: Some("1.3.290".into()) }));
        assert_eq!(again.held(None, ip("203.0.113.7"), NOW + ADDRESS_DAYS * 86_400), None, "an address not seen for a month counts no more");
    }

    /// The block ends at its time or when the operator takes it out, and then all that was kept
    /// of the installation goes with the next note.
    #[test]
    fn the_block_ends_and_its_traces_go() {
        let d = dir("ends");
        std::fs::write(d.join(FILE), r#"{"b382af6668ba9c4b": "2099-12-31 23:59", "0123456789abcdef": "2099-12-31 23:59"}"#).unwrap();
        let b = Block::new(Some(&d));
        assert!(b.note("b382af6668ba9c4b", Some("1.3.290"), ip("203.0.113.7"), NOW).is_some());
        std::fs::write(d.join(FILE), r#"{"0123456789abcdef": "2099-12-31 23:59"}"#).unwrap();
        assert_eq!(b.held(None, ip("203.0.113.7"), NOW), None, "lifted: at once");
        assert_eq!(b.held(Some("b382af6668ba9c4b"), ip("203.0.113.7"), NOW), None);
        assert!(b.note("0123456789abcdef", Some("1.3.280"), ip("198.51.100.1"), NOW).is_some());
        let kept = std::fs::read_to_string(d.join(STATE_FILE)).unwrap();
        assert!(!kept.contains("b382af66"), "{kept}");
        assert!(kept.contains("0123456789abcdef"), "{kept}");

        // With seconds: another length than before, so the list is read again whatever the clock.
        std::fs::write(d.join(FILE), r#"{"0123456789abcdef": "2026-11-20 12:00:00"}"#).unwrap();
        let end = chrono::NaiveDateTime::parse_from_str("2026-11-20 12:00", "%Y-%m-%d %H:%M").unwrap().and_local_timezone(chrono::Local).earliest().unwrap().timestamp();
        assert!(b.held(Some("0123456789abcdef"), ip("198.51.100.1"), end - 60).is_some());
        assert_eq!(b.held(Some("0123456789abcdef"), ip("198.51.100.1"), end + 60), None, "over at its time");
    }

    /// The server's own PC never stands for a player: should the proxy in front name no address,
    /// a blocked line from 127.0.0.1 must not hold every other request from there.
    #[test]
    fn a_loopback_address_never_counts() {
        let d = dir("loopback");
        std::fs::write(d.join(FILE), r#"{"b382af6668ba9c4b": "2099-12-31 23:59"}"#).unwrap();
        let b = Block::new(Some(&d));
        for local in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert!(b.note("b382af6668ba9c4b", Some("1.3.290"), ip(local), NOW).is_some(), "held by its id from anywhere");
            assert_eq!(b.held(None, ip(local), NOW), None, "{local}");
        }
        assert!(!std::fs::read_to_string(d.join(STATE_FILE)).unwrap().contains("\"at\""), "no mark kept");
    }

    /// An IPv6 address counts by its /64: a home line keeps it while the address changes daily.
    #[test]
    fn an_ipv6_address_counts_by_its_prefix() {
        let d = dir("v6");
        std::fs::write(d.join(FILE), r#"{"b382af6668ba9c4b": "2099-12-31 23:59"}"#).unwrap();
        let b = Block::new(Some(&d));
        assert!(b.note("b382af6668ba9c4b", Some("1.3.290"), ip("2001:db8:1:2:aaaa::1"), NOW).is_some());
        assert!(b.held(None, ip("2001:db8:1:2:bbbb::7"), NOW).is_some());
        assert_eq!(b.held(None, ip("2001:db8:1:3::7"), NOW), None);
    }
}
