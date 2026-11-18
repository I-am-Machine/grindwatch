//! The protocols in the data folder that players open in Excel (`loot-protokoll.csv`,
//! `levelup-protokoll.csv`, `telegram-verlauf.csv`, …): cells split by ";", numbers with a
//! decimal comma, UTF-8 with a byte order mark in front.
//!
//! Excel reads a CSV without that mark in the ANSI code page of Windows (1252), so "Prüfung"
//! showed as "PrÃ¼fung", "Übersicht" as "Ãœbersicht" and every emoji of a Telegram message as a
//! row of signs. Up to 1.3.57 every protocol was written so; a file of those versions gets the
//! mark put in front at its next line. Reading a protocol back, the mark sits in front of the
//! header, which every reader skips.

use std::io::{Read, Write};
use std::path::Path;

/// The byte order mark, the first character of every protocol.
pub const BOM: char = '\u{feff}';

/// Appends `lines` to the protocol at `path`. A new (or empty) file starts with the mark and
/// `header`, the first line with its line end; a file without the mark gets it first.
pub fn append(path: &Path, header: &str, lines: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = mark(path);
    let mut out = String::new();
    if std::fs::metadata(path).map_or(true, |m| m.len() == 0) {
        out.push(BOM);
        out.push_str(header);
    }
    out.push_str(lines);
    std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(out.as_bytes())
}

/// Like [`append`], written by the writer thread (`crate::writer`): for the lines the reading
/// writes while it reads (a line of the loot protocol for every pickup). The lines of a protocol
/// keep their order; `what` names the file where the writer stands.
pub fn append_later(what: &str, path: &Path, header: &'static str, lines: String) {
    let path = path.to_path_buf();
    crate::writer::later(what, move || {
        let _ = append(&path, header, &lines);
    });
}

/// Replaces the last line of the protocol at `path` that reads `old` with `new` (both without
/// their line end), through a file beside it, so a crash midway leaves the old one whole. All
/// other bytes stay as they are. Without such a line (the file was moved away, or the line never
/// got in while Excel held the file) `new` is appended. Fails while Excel holds the file open.
pub fn replace_line(path: &Path, header: &str, old: &str, new: &str) -> std::io::Result<()> {
    let text = match std::fs::read(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    let mut found = None;
    let mut pos = 0;
    for line in text.split_inclusive(|b| *b == b'\n') {
        let body = line.strip_suffix(b"\n").unwrap_or(line);
        let body = body.strip_suffix(b"\r").unwrap_or(body);
        if body == old.as_bytes() {
            found = Some(pos..pos + body.len());
        }
        pos += line.len();
    }
    let Some(at) = found else { return append(path, header, &format!("{new}\r\n")) };
    let mut out = Vec::with_capacity(text.len() + new.len());
    out.extend_from_slice(&text[..at.start]);
    out.extend_from_slice(new.as_bytes());
    out.extend_from_slice(&text[at.end..]);
    let mut name = path.as_os_str().to_owned();
    name.push(".neu");
    let tmp = std::path::PathBuf::from(name);
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Puts the mark in front of a protocol that has none, through a file beside it, so a crash
/// midway leaves the old one whole. Nothing happens to a missing or empty file, or while Excel
/// holds the file open (the line then waits as before).
fn mark(path: &Path) -> std::io::Result<()> {
    let mut head = Vec::with_capacity(3);
    std::fs::File::open(path)?.take(3).read_to_end(&mut head)?;
    if head.is_empty() || head.starts_with(BOM.encode_utf8(&mut [0; 3]).as_bytes()) {
        return Ok(());
    }
    let old = std::fs::read(path)?;
    let mut name = path.as_os_str().to_owned();
    name.push(".neu");
    let tmp = std::path::PathBuf::from(name);
    let mut text = String::from(BOM).into_bytes();
    text.extend_from_slice(&old);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// A protocol written before its last column came gets the new header line; its old lines keep
/// that column empty.
pub fn upgrade_header(path: &Path, header: &str) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let text = text.strip_prefix(BOM).unwrap_or(&text);
    let first = text.lines().next().unwrap_or("");
    let want = header.trim_end();
    if first.is_empty() || first == want || !want.starts_with(first) {
        return;
    }
    let rest = text.split_once('\n').map_or("", |(_, r)| r);
    let _ = std::fs::write(path, format!("{BOM}{header}{rest}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "Datum;Charakter;Prüfung;Übersicht\r\n";

    #[test]
    fn protocols_start_with_the_mark_once() {
        let dir = std::env::temp_dir().join(format!("grindwatch_csvlog_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("sub").join("test-protokoll.csv");
        append(&path, HEADER, "16.10.2026;Größe;ja;🔌 Ärger\r\n").unwrap();
        append(&path, HEADER, "16.10.2026;Bandito;nein;–\r\n").unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"\xef\xbb\xbfDatum;Charakter;Pr\xc3\xbcfung;"), "{bytes:x?}");
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(text.matches(BOM).count(), 1);
        assert_eq!(text.lines().skip(1).collect::<Vec<_>>(), ["16.10.2026;Größe;ja;🔌 Ärger", "16.10.2026;Bandito;nein;–"]);
        // A file of 1.3.57 without the mark gets it in front, its lines stay.
        std::fs::write(&path, format!("{HEADER}15.10.2026;Alt;ja;x\r\n")).unwrap();
        append(&path, HEADER, "16.10.2026;Neu;ja;y\r\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{BOM}{HEADER}15.10.2026;Alt;ja;x\r\n16.10.2026;Neu;ja;y\r\n"));
        assert!(!dir.join("sub").join("test-protokoll.csv.neu").exists());
        // An empty file gets the header too.
        std::fs::write(&path, "").unwrap();
        append(&path, HEADER, "z\r\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{BOM}{HEADER}z\r\n"));
        // A new last column: the header changes, the mark stays in front, also where it was missing.
        let longer = "Datum;Charakter;Prüfung;Übersicht;Neu\r\n";
        upgrade_header(&path, longer);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{BOM}{longer}z\r\n"));
        std::fs::write(&path, format!("{HEADER}z\r\n")).unwrap();
        upgrade_header(&path, longer);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{BOM}{longer}z\r\n"));
        upgrade_header(&path, longer);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{BOM}{longer}z\r\n"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_line_is_completed_where_it_stands() {
        let dir = std::env::temp_dir().join(format!("grindwatch_csvlog_replace_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("autohunt-protokoll.csv");
        let open = "16.10.2026;Größe;Verbindung getrennt;02:41:10;;";
        append(&path, HEADER, &format!("{open}\r\n16.10.2026;Bandito;Tot (HP 0);02:50:00;;\r\n{open}\r\n")).unwrap();
        // Excel saves with its own line ends: a line without "\r" counts as well.
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"16.10.2026;Bandito;Keine EXP mehr;03:00:00;03:05:00;5,0\n").unwrap();
        // The last of two equal lines gets the end, all else stays byte for byte.
        let done = "16.10.2026;Größe;Verbindung getrennt;02:41:10;07:57:08;316,0";
        replace_line(&path, HEADER, open, done).unwrap();
        let want = format!("{BOM}{HEADER}{open}\r\n16.10.2026;Bandito;Tot (HP 0);02:50:00;;\r\n{done}\r\n16.10.2026;Bandito;Keine EXP mehr;03:00:00;03:05:00;5,0\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), want);
        assert!(!dir.join("autohunt-protokoll.csv.neu").exists());
        // The line is not there (never got in, or the file was moved away): appended.
        let other = "16.10.2026;Bandito;Client hängt;04:00:00;04:10:00;10,0";
        replace_line(&path, HEADER, "16.10.2026;Bandito;Client hängt;04:00:00;;", other).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{want}{other}\r\n"));
        std::fs::remove_file(&path).unwrap();
        replace_line(&path, HEADER, open, done).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{BOM}{HEADER}{done}\r\n"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
