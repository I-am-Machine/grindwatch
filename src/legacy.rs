//! Takes over a PC on which the tracker ran under its former name "RO EXP Tracker": settings,
//! prices and logs move to the new data folder, and the old program folder is tidied up. Only
//! file decisions and moves here; the Windows registry and windows are handled in `win::shell`.

use std::path::{Path, PathBuf};

/// Window title, autostart value and Start-menu shortcut of the old versions.
pub const OLD_APP_NAME: &str = "RO EXP Tracker";
/// Folder name of the old data and program folders, and of the old entry under Apps.
pub const OLD_DIR_NAME: &str = "RO-EXP-Tracker";
/// Data folder of the old versions outside Windows (development builds).
pub const OLD_UNIX_DIR_NAME: &str = "ro-exp-tracker";

#[derive(Debug, PartialEq, Eq)]
pub enum DataMove {
    /// No old data folder: nothing to do.
    NothingOld,
    /// The new data folder exists already and stays as it is.
    NewExists,
    /// The old folder was renamed to the new one.
    Moved,
    /// The old folder could not be renamed (a file still in use) and was copied instead.
    Copied,
    Failed(String),
}

/// Moves the old data folder to `new` when there is none there yet (an empty one counts as none).
/// A rename keeps everything as it was; when Windows refuses it, the files are copied and the old
/// folder is removed if possible.
pub fn move_data_dir(old: &Path, new: &Path) -> DataMove {
    if !old.is_dir() {
        return DataMove::NothingOld;
    }
    if new.exists() {
        let empty = std::fs::read_dir(new).map_or(false, |mut d| d.next().is_none());
        if !empty || std::fs::remove_dir(new).is_err() {
            return DataMove::NewExists;
        }
    }
    if let Some(parent) = new.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // A virus scanner or the indexer may hold a file for a moment.
    for attempt in 0..5 {
        if std::fs::rename(old, new).is_ok() {
            return DataMove::Moved;
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
    match copy_dir(old, new) {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(old);
            DataMove::Copied
        }
        Err(e) => {
            // Half a copy would hide the old data from the next attempt.
            let _ = std::fs::remove_dir_all(new);
            DataMove::Failed(format!("{} nach {}: {}", old.display(), new.display(), e))
        }
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Files the old versions put in their program folder: the exe, copies of it kept during
/// updates (`.alt.exe`, `.alt7.exe`, `.old`) and unfinished downloads or copies.
pub fn is_old_program_file(name: &str) -> bool {
    let n = name.to_lowercase();
    let stem = OLD_DIR_NAME.to_lowercase();
    n.starts_with(&stem) && [".exe", ".old", ".download", ".neu"].iter().any(|ext| n.ends_with(ext))
}

/// Removes the old program files from `dir` and the folder itself when nothing else is left in
/// it. Files the old versions did not make stay. Returns the files that could not be removed.
pub fn remove_old_program(dir: &Path) -> Vec<PathBuf> {
    let mut left = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return left };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().map_or(false, |t| t.is_file()) && is_old_program_file(&name) && std::fs::remove_file(entry.path()).is_err() {
            left.push(entry.path());
        }
    }
    let _ = std::fs::remove_dir(dir);
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("grindwatch_legacy_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn data_folder_moves_once() {
        let d = temp("move");
        let (old, new) = (d.join("RO-EXP-Tracker"), d.join("Grindwatch"));
        assert_eq!(move_data_dir(&old, &new), DataMove::NothingOld);
        std::fs::create_dir_all(old.join("avatare")).unwrap();
        std::fs::write(old.join("config.json"), b"{\"poll_ms\":500}").unwrap();
        std::fs::write(old.join("avatare").join("x.png"), b"png").unwrap();
        assert_eq!(move_data_dir(&old, &new), DataMove::Moved);
        assert!(!old.exists());
        assert_eq!(std::fs::read(new.join("config.json")).unwrap(), b"{\"poll_ms\":500}");
        assert_eq!(std::fs::read(new.join("avatare").join("x.png")).unwrap(), b"png");
        // An old folder made again later never overwrites the data in use.
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("config.json"), b"{}").unwrap();
        assert_eq!(move_data_dir(&old, &new), DataMove::NewExists);
        assert_eq!(std::fs::read(new.join("config.json")).unwrap(), b"{\"poll_ms\":500}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn empty_new_folder_counts_as_none() {
        let d = temp("empty");
        let (old, new) = (d.join("old"), d.join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join("kills-gesamt.json"), b"{}").unwrap();
        assert_eq!(move_data_dir(&old, &new), DataMove::Moved);
        assert!(new.join("kills-gesamt.json").is_file());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn copy_keeps_folders_and_files() {
        let d = temp("copy");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(a.join("debug").join("tief")).unwrap();
        std::fs::write(a.join("debug").join("tief").join("f.txt"), b"1").unwrap();
        std::fs::write(a.join("markt.sqlite"), b"db").unwrap();
        copy_dir(&a, &b).unwrap();
        assert_eq!(std::fs::read(b.join("debug").join("tief").join("f.txt")).unwrap(), b"1");
        assert_eq!(std::fs::read(b.join("markt.sqlite")).unwrap(), b"db");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn old_program_files() {
        for n in ["RO-EXP-Tracker.exe", "RO-EXP-Tracker.alt.exe", "RO-EXP-Tracker.alt53.exe", "ro-exp-tracker.old", "RO-EXP-Tracker.download", "RO-EXP-Tracker.neu"] {
            assert!(is_old_program_file(n), "{n}");
        }
        for n in ["Grindwatch.exe", "notizen.txt", "RO-EXP-Tracker.txt", "anderes.exe", "RO-EXP-Tracker.exe.sha256"] {
            assert!(!is_old_program_file(n), "{n}");
        }
    }

    #[test]
    fn program_folder_goes_only_with_own_files() {
        let d = temp("prog");
        let dir = d.join("RO-EXP-Tracker");
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["RO-EXP-Tracker.exe", "RO-EXP-Tracker.alt2.exe", "RO-EXP-Tracker.old"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        assert!(remove_old_program(&dir).is_empty());
        assert!(!dir.exists());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("RO-EXP-Tracker.exe"), b"x").unwrap();
        std::fs::write(dir.join("meine-notizen.txt"), b"x").unwrap();
        assert!(remove_old_program(&dir).is_empty());
        assert!(dir.join("meine-notizen.txt").is_file());
        assert!(!dir.join("RO-EXP-Tracker.exe").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
