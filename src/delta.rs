//! Updates as the difference to the version a tracker runs. The program is 27 MB (10.7 MB packed)
//! and goes to every tracker with every release; on 19.10.2026 that was 158 downloads, 3.8 GB
//! through the line of the server's PC, where the router lags under such waves. Most of a new
//! version is the old one: between two releases of 20.10.2026 the difference made with `bsdiff`
//! and packed with gzip was 0.9 MB, across seven releases 2.2 MB.
//!
//! * The market server keeps every version it offered (`Store::seen`, `ARCHIVE` next to the
//!   release, the newest `KEEP`), and makes the difference from one of them to the version on
//!   offer when a tracker first asks for it (`Store::patch`; about 6 s and half a gigabyte for
//!   two releases, one at a time), then keeps it for the others.
//! * The tracker names the checksum of its own exe and of the one it wants
//!   (`/download/Grindwatch.exe.patch?von=…&zu=…`), builds the new exe from its own and the
//!   difference, and checks it against the release's checksum like a downloaded one
//!   (`update::download`). Whatever fails on that way (no difference on the server, an exe the
//!   server never offered, a damaged difference) leaves the whole download as before.
//!
//! A difference: `MAGIC`, the checksums of the old and the new exe (hex, one line each), then
//! the `bsdiff` patch packed with gzip.

use crate::update::sha256;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The start of every difference.
const MAGIC: &[u8] = b"GWPATCH1\n";
/// Folders next to the program on offer: the versions offered before, and the differences from
/// them to the version on offer.
pub const ARCHIVE: &str = "frueher";
pub const PATCHES: &str = "unterschiede";
/// Versions kept: a tracker without automatic updates may skip a few, one that skipped more
/// downloads the whole program as before. 20 copies are about 540 MB.
pub const KEEP: usize = 20;
/// A difference larger than this part of the program is not offered: the packed program is
/// about 40 % of it and needs no work on the tracker.
const MAX_SHARE: f64 = 0.35;

fn is_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The difference that makes `new` out of `old`.
pub fn make(old: &[u8], new: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut raw = Vec::with_capacity(new.len() + 1024);
    bsdiff::diff(old, new, &mut raw)?;
    let mut out = Vec::with_capacity(raw.len() / 20 + 256);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(format!("{}\n{}\n", sha256::digest_hex(old), sha256::digest_hex(new)).as_bytes());
    let mut gz = flate2::write::GzEncoder::new(out, flate2::Compression::best());
    gz.write_all(&raw)?;
    gz.finish()
}

/// Why a difference could not be used.
#[derive(Clone, Debug, PartialEq)]
pub enum Unusable {
    /// Not a difference at all.
    NoPatch,
    /// Made for another exe than `old`, or to another one than wanted.
    OtherVersion,
    /// Cut off or damaged.
    Damaged,
    /// The result is larger than `max`.
    TooLarge,
}

/// The exe made from `old` and the difference `patch`, which must lead from `old` to the exe with
/// the checksum `to` (hex). At most `max` bytes come out, whatever the difference says. The
/// result still has to be checked against the release (`update::download` does).
pub fn apply(old: &[u8], patch: &[u8], to: &str, max: u64) -> Result<Vec<u8>, Unusable> {
    let rest = patch.strip_prefix(MAGIC).ok_or(Unusable::NoPatch)?;
    let mut lines = rest.splitn(3, |&b| b == b'\n');
    let (Some(from_line), Some(to_line), Some(packed)) = (lines.next(), lines.next(), lines.next()) else { return Err(Unusable::Damaged) };
    let (from_hex, to_hex) = (String::from_utf8_lossy(from_line), String::from_utf8_lossy(to_line));
    if !to_hex.eq_ignore_ascii_case(to) || !from_hex.eq_ignore_ascii_case(&sha256::digest_hex(old)) {
        return Err(Unusable::OtherVersion);
    }
    // The raw patch holds every byte of the new exe once and 24 bytes per piece besides.
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(packed).take(max.saturating_mul(2) + 1).read_to_end(&mut raw).map_err(|_| Unusable::Damaged)?;
    if raw.len() as u64 > max.saturating_mul(2) {
        return Err(Unusable::TooLarge);
    }
    let mut new = Vec::with_capacity(old.len() + old.len() / 8);
    bsdiff::patch(old, &mut raw.as_slice(), &mut new).map_err(|_| Unusable::Damaged)?;
    if new.len() as u64 > max {
        return Err(Unusable::TooLarge);
    }
    Ok(new)
}

/// The versions offered before and the differences from them, next to the program on offer
/// (`release` next to the market database).
pub struct Store {
    archive: PathBuf,
    patches: PathBuf,
    /// The checksum of the program on offer last seen (`seen`).
    seen: Mutex<Option<String>>,
    /// Held while a difference is made: one at a time, each takes half a gigabyte.
    making: Mutex<()>,
}

impl Store {
    pub fn new(release_dir: &Path) -> Store {
        Store::new_at(release_dir.join(ARCHIVE), release_dir.join(PATCHES))
    }

    /// The program on offer (`exe`, `version`, checksum `sha`) as the server reads it: a version
    /// not seen before is kept for later differences, in the background, and the differences to
    /// the version before go. Called with every reading of the release, so cheap when nothing
    /// changed.
    pub fn seen(&self, exe: &Path, version: &str, sha: &str) {
        let mut last = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_deref() == Some(sha) || !is_sha(sha) {
            return;
        }
        *last = Some(sha.to_string());
        drop(last);
        let store = Store::new_at(self.archive.clone(), self.patches.clone());
        let (exe, version, sha) = (exe.to_path_buf(), version.to_string(), sha.to_ascii_lowercase());
        let _ = std::thread::Builder::new().name("update-archiv".into()).spawn(move || store.keep(&exe, &version, &sha));
    }

    fn new_at(archive: PathBuf, patches: PathBuf) -> Store {
        Store { archive, patches, seen: Mutex::new(None), making: Mutex::new(()) }
    }

    /// `seen` itself: copies the program into the archive (checked against its checksum, so a
    /// file being written is never kept), keeps the newest `KEEP` and drops the differences to
    /// any other version.
    pub fn keep(&self, exe: &Path, version: &str, sha: &str) {
        if self.find(sha).is_none() {
            let _ = std::fs::create_dir_all(&self.archive);
            let Ok(bytes) = std::fs::read(exe) else { return };
            if sha256::digest_hex(&bytes) != sha {
                return;
            }
            let name: String = version.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '.').collect();
            let dest = self.archive.join(format!("{name}_{sha}.exe"));
            let tmp = dest.with_extension("tmp");
            if std::fs::write(&tmp, &bytes).is_err() || std::fs::rename(&tmp, &dest).is_err() {
                let _ = std::fs::remove_file(&tmp);
                return;
            }
        }
        let mut kept: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&self.archive)
            .map(|d| d.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "exe")).map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path())).collect())
            .unwrap_or_default();
        kept.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, p) in kept.iter().skip(KEEP) {
            if !p.file_name().is_some_and(|n| n.to_string_lossy().contains(sha)) {
                let _ = std::fs::remove_file(p);
            }
        }
        if let Ok(d) = std::fs::read_dir(&self.patches) {
            for e in d.flatten() {
                if !e.file_name().to_string_lossy().contains(&format!("_{sha}.")) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    /// The kept program of `version` and its checksum (of two builds of one version the newer
    /// copy): what a tracker the operator holds at its version gets (`updateblock`).
    pub fn kept(&self, version: &str) -> Option<(PathBuf, String)> {
        let name: String = version.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '.').collect();
        let head = format!("{name}_");
        std::fs::read_dir(&self.archive)
            .ok()?
            .flatten()
            .filter_map(|e| {
                let file = e.file_name().to_string_lossy().to_string();
                let sha = file.strip_prefix(&head)?.strip_suffix(".exe")?.to_ascii_lowercase();
                is_sha(&sha).then_some(())?;
                Some((e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path(), sha))
            })
            .max_by_key(|(t, _, _)| *t)
            .map(|(_, path, sha)| (path, sha))
    }

    /// The kept program with this checksum.
    fn find(&self, sha: &str) -> Option<PathBuf> {
        let tail = format!("_{}.exe", sha.to_ascii_lowercase());
        std::fs::read_dir(&self.archive).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&tail)))
    }

    /// The difference from the kept version `from` to the program on offer (`exe` with the
    /// checksum `to`): made at the first ask and kept. `None` when `from` was never offered here,
    /// the program changed meanwhile, the difference would be too large, or another one is being
    /// made for longer than `wait`.
    pub fn patch(&self, from: &str, exe: &Path, to: &str, wait: Duration) -> Option<Vec<u8>> {
        let (from, to) = (from.to_ascii_lowercase(), to.to_ascii_lowercase());
        if !is_sha(&from) || !is_sha(&to) || from == to {
            return None;
        }
        let file = self.patches.join(format!("{from}_{to}.patch"));
        let deadline = Instant::now() + wait;
        loop {
            if let Ok(bytes) = std::fs::read(&file) {
                return Some(bytes);
            }
            match self.making.try_lock() {
                Ok(_making) => {
                    if let Ok(bytes) = std::fs::read(&file) {
                        return Some(bytes);
                    }
                    let old = std::fs::read(self.find(&from)?).ok()?;
                    let new = std::fs::read(exe).ok()?;
                    if sha256::digest_hex(&new) != to || sha256::digest_hex(&old) != from {
                        return None;
                    }
                    let patch = make(&old, &new).ok()?;
                    if patch.len() as f64 > new.len() as f64 * MAX_SHARE {
                        return None;
                    }
                    let _ = std::fs::create_dir_all(&self.patches);
                    let tmp = file.with_extension("tmp");
                    if std::fs::write(&tmp, &patch).is_ok() && std::fs::rename(&tmp, &file).is_err() {
                        let _ = std::fs::remove_file(&tmp);
                    }
                    return Some(patch);
                }
                Err(_) if Instant::now() >= deadline => return None,
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stand-ins for two versions: mostly the same bytes, some changed, some moved.
    fn versions() -> (Vec<u8>, Vec<u8>) {
        let mut x = 0x1234_5678u32;
        let mut old: Vec<u8> = b"MZ".to_vec();
        old.extend((0..300_000).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % 7) as u8
        }));
        let mut new = old.clone();
        new.splice(1000..1000, b"neu in 9.2".iter().copied());
        for i in (5000..200_000).step_by(997) {
            new[i] = new[i].wrapping_add(3);
        }
        new.truncate(280_000);
        (old, new)
    }

    /// The difference makes the new version out of the old one, a fraction of its size, and is
    /// refused for any other exe, another wanted version, cut off or damaged.
    #[test]
    fn a_difference_makes_the_new_version_from_the_old() {
        let (old, new) = versions();
        let patch = make(&old, &new).unwrap();
        assert!(patch.len() < new.len() / 10, "{} bytes for {}", patch.len(), new.len());
        let to = sha256::digest_hex(&new);
        assert_eq!(apply(&old, &patch, &to, 1 << 20).as_deref(), Ok(new.as_slice()));

        let mut other = old.clone();
        other[10] ^= 1;
        assert_eq!(apply(&other, &patch, &to, 1 << 20), Err(Unusable::OtherVersion), "made for another exe");
        assert_eq!(apply(&old, &patch, &sha256::digest_hex(&old), 1 << 20), Err(Unusable::OtherVersion), "leads elsewhere");
        assert_eq!(apply(&old, &old, &to, 1 << 20), Err(Unusable::NoPatch), "a program is no difference");
        assert_eq!(apply(&old, &patch[..patch.len() - 40], &to, 1 << 20), Err(Unusable::Damaged), "cut off");
        let mut broken = patch.clone();
        let k = broken.len() / 2;
        broken[k] ^= 0x55;
        assert!(apply(&old, &broken, &to, 1 << 20).is_err(), "damaged");
        assert_eq!(apply(&old, &patch, &to, 1000), Err(Unusable::TooLarge));
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("grindwatch_delta_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The server keeps each version it offers and makes the difference from it once, at the
    /// first ask; a version it never offered, the program changing under it or a checksum that
    /// is none get no difference. The differences to an older version go with the next one.
    #[test]
    fn the_server_keeps_versions_and_makes_differences_once() {
        let dir = temp_dir("store");
        let exe = dir.join("Grindwatch.exe");
        let (old, new) = versions();
        let (old_sha, new_sha) = (sha256::digest_hex(&old), sha256::digest_hex(&new));
        let store = Store::new(&dir);
        std::fs::write(&exe, &old).unwrap();
        store.keep(&exe, "9.1.0", &old_sha);
        // A file still being written is not kept.
        store.keep(&exe, "9.1.1", &new_sha);
        assert_eq!(std::fs::read_dir(dir.join(ARCHIVE)).unwrap().count(), 1);
        std::fs::write(&exe, &new).unwrap();
        store.keep(&exe, "9.2.0", &new_sha);
        assert!(dir.join(ARCHIVE).join(format!("9.1.0_{old_sha}.exe")).is_file() && dir.join(ARCHIVE).join(format!("9.2.0_{new_sha}.exe")).is_file());

        let wait = Duration::from_secs(5);
        let patch = store.patch(&old_sha, &exe, &new_sha, wait).expect("a difference");
        assert_eq!(apply(&old, &patch, &new_sha, 1 << 20).unwrap(), new);
        let kept = dir.join(PATCHES).join(format!("{old_sha}_{new_sha}.patch"));
        assert_eq!(std::fs::read(&kept).unwrap(), patch, "kept for the next tracker");
        assert_eq!(store.patch(&old_sha.to_uppercase(), &exe, &new_sha, wait), Some(patch.clone()));

        let unknown = sha256::digest_hex(b"nie angeboten");
        assert_eq!(store.patch(&unknown, &exe, &new_sha, wait), None, "never offered here");
        assert_eq!(store.patch(&new_sha, &exe, &new_sha, wait), None, "the same version");
        assert_eq!(store.patch("../../etwas", &exe, &new_sha, wait), None);
        assert_eq!(store.patch(&old_sha, &exe, &old_sha.replace('a', "b"), wait), None, "not the program on offer");

        // Another difference being made longer than the wait: none for now.
        std::fs::remove_file(&kept).unwrap();
        let held = store.making.lock().unwrap();
        assert_eq!(store.patch(&old_sha, &exe, &new_sha, Duration::from_millis(300)), None);
        drop(held);

        // The next version: the differences to this one go.
        assert!(store.patch(&old_sha, &exe, &new_sha, wait).is_some());
        let mut third = new.clone();
        third.extend_from_slice(b"9.3.0");
        std::fs::write(&exe, &third).unwrap();
        store.keep(&exe, "9.3.0", &sha256::digest_hex(&third));
        assert!(!kept.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only the newest `KEEP` versions stay, the one on offer always.
    #[test]
    fn the_archive_keeps_the_newest_versions() {
        let dir = temp_dir("keep");
        let exe = dir.join("Grindwatch.exe");
        let store = Store::new(&dir);
        for k in 0..KEEP + 3 {
            let bytes = format!("MZ Version {k}").into_bytes();
            std::fs::write(&exe, &bytes).unwrap();
            store.keep(&exe, &format!("9.0.{k}"), &sha256::digest_hex(&bytes));
            // The file times must differ for the order.
            std::thread::sleep(Duration::from_millis(20));
        }
        let names: Vec<String> = std::fs::read_dir(dir.join(ARCHIVE)).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), KEEP, "{names:?}");
        assert!(names.iter().any(|n| n.starts_with(&format!("9.0.{}_", KEEP + 2))));
        assert!(!names.iter().any(|n| n.starts_with("9.0.0_") || n.starts_with("9.0.2_")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
