//! Text files that something other than the program wrote (PowerShell, an editor, a script): the
//! release files the market server offers (`notizen.md`, `version.txt`), read as what their bytes
//! are, and the text that a console turned into nonsense put back.
//!
//! Up to 1.3.57 the release notes reached every player with broken umlauts: "H├ñnger" instead of
//! "Hänger". `tools/release-local.ps1` took the commit titles from `git log` through PowerShell
//! 5.1, which reads what a program prints in the code page of the console (850 on a German
//! Windows), and wrote the result as UTF-8. The bytes `C3 A4` of "ä" became "├ñ" and went out as
//! `E2 94 9C C3 B1`. The script now has git write a file; `unmangle` puts back what an older copy
//! of the script (other sessions keep their own) still writes that way.

use std::path::Path;

/// The upper half of code page 850 (DOS Latin 1, the console of a German Windows), byte 0x80 on.
const CP850: [char; 128] = [
    '\u{00c7}', '\u{00fc}', '\u{00e9}', '\u{00e2}', '\u{00e4}', '\u{00e0}', '\u{00e5}', '\u{00e7}', '\u{00ea}', '\u{00eb}', '\u{00e8}', '\u{00ef}', '\u{00ee}', '\u{00ec}', '\u{00c4}', '\u{00c5}',
    '\u{00c9}', '\u{00e6}', '\u{00c6}', '\u{00f4}', '\u{00f6}', '\u{00f2}', '\u{00fb}', '\u{00f9}', '\u{00ff}', '\u{00d6}', '\u{00dc}', '\u{00f8}', '\u{00a3}', '\u{00d8}', '\u{00d7}', '\u{0192}',
    '\u{00e1}', '\u{00ed}', '\u{00f3}', '\u{00fa}', '\u{00f1}', '\u{00d1}', '\u{00aa}', '\u{00ba}', '\u{00bf}', '\u{00ae}', '\u{00ac}', '\u{00bd}', '\u{00bc}', '\u{00a1}', '\u{00ab}', '\u{00bb}',
    '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}', '\u{00c1}', '\u{00c2}', '\u{00c0}', '\u{00a9}', '\u{2563}', '\u{2551}', '\u{2557}', '\u{255d}', '\u{00a2}', '\u{00a5}', '\u{2510}',
    '\u{2514}', '\u{2534}', '\u{252c}', '\u{251c}', '\u{2500}', '\u{253c}', '\u{00e3}', '\u{00c3}', '\u{255a}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}', '\u{2550}', '\u{256c}', '\u{00a4}',
    '\u{00f0}', '\u{00d0}', '\u{00ca}', '\u{00cb}', '\u{00c8}', '\u{0131}', '\u{00cd}', '\u{00ce}', '\u{00cf}', '\u{2518}', '\u{250c}', '\u{2588}', '\u{2584}', '\u{00a6}', '\u{00cc}', '\u{2580}',
    '\u{00d3}', '\u{00df}', '\u{00d4}', '\u{00d2}', '\u{00f5}', '\u{00d5}', '\u{00b5}', '\u{00fe}', '\u{00de}', '\u{00da}', '\u{00db}', '\u{00d9}', '\u{00fd}', '\u{00dd}', '\u{00af}', '\u{00b4}',
    '\u{00ad}', '\u{00b1}', '\u{2017}', '\u{00be}', '\u{00b6}', '\u{00a7}', '\u{00f7}', '\u{00b8}', '\u{00b0}', '\u{00a8}', '\u{00b7}', '\u{00b9}', '\u{00b3}', '\u{00b2}', '\u{25a0}', '\u{00a0}',
];

/// Bytes 0x80 to 0x9F of code page 1252 (ANSI of a German Windows); from 0xA0 on it is Latin 1.
/// Windows reads its five unused bytes as the control characters of the same number.
const CP1252_LOW: [char; 32] = [
    '\u{20ac}', '\u{0081}', '\u{201a}', '\u{0192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}', '\u{02c6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008d}', '\u{017d}', '\u{008f}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{02dc}', '\u{2122}', '\u{0161}', '\u{203a}', '\u{0153}', '\u{009d}', '\u{017e}', '\u{0178}',
];

fn cp1252_char(b: u8) -> char {
    match b {
        0x80..=0x9f => CP1252_LOW[(b - 0x80) as usize],
        _ => b as char,
    }
}

fn cp1252_byte(c: char) -> Option<u8> {
    match c as u32 {
        0..=0x7f | 0xa0..=0xff => Some(c as u8),
        _ => CP1252_LOW.iter().position(|&x| x == c).map(|i| 0x80 + i as u8),
    }
}

fn cp850_byte(c: char) -> Option<u8> {
    if c.is_ascii() {
        return Some(c as u8);
    }
    CP850.iter().position(|&x| x == c).map(|i| 0x80 + i as u8)
}

/// The text of a file as its bytes say: UTF-8 (a byte order mark taken off), UTF-16 with its mark
/// (what `>` and `Out-File` of PowerShell 5.1 write), else the ANSI code page 1252 (`Set-Content`
/// of PowerShell 5.1).
pub fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect::<Vec<u16>>());
    if let Some(rest) = bytes.strip_prefix(b"\xff\xfe") {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        return utf16(rest, u16::from_be_bytes);
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => t.to_string(),
        Err(_) => bytes.iter().map(|&b| cp1252_char(b)).collect(),
    }
}

/// `decode` of the file at `path`.
pub fn read(path: &Path) -> std::io::Result<String> {
    std::fs::read(path).map(|b| decode(&b))
}

/// Each line that is UTF-8 read in code page 850 or 1252 ("H├ñnger", "HÃ¤nger") as it was
/// meant ("Hänger"). A line counts as such only when all of it goes back to bytes of that code
/// page and those bytes are UTF-8 with more than plain ASCII in it: a real "ä" is the single byte
/// 0x84 in 850 and 0xE4 in 1252, never UTF-8 by itself, so a line written right stays as it is.
pub fn unmangle(text: &str) -> String {
    let back = |line: &str, byte: fn(char) -> Option<u8>| -> Option<String> {
        if line.is_ascii() {
            return None;
        }
        let bytes: Vec<u8> = line.chars().map(byte).collect::<Option<_>>()?;
        String::from_utf8(bytes).ok().filter(|t| t != line)
    };
    text.split_inclusive('\n').map(|line| back(line, cp850_byte).or_else(|| back(line, cp1252_byte)).unwrap_or_else(|| line.to_string())).collect()
}

/// What PowerShell 5.1 makes of a program's UTF-8 output on a German console: its bytes read in
/// code page 850.
#[cfg(test)]
pub(crate) fn as_console_850(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii() { b as char } else { CP850[(b - 0x80) as usize] }).collect()
}

/// The text in the ANSI code page 1252, as `Set-Content` of PowerShell 5.1 writes it.
#[cfg(test)]
pub(crate) fn as_ansi(text: &str) -> Vec<u8> {
    text.chars().map(|c| cp1252_byte(c).expect("in 1252")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "- Hänger: „Client hängt“ nur noch, wenn Windows „Keine Rückmeldung“ führt – Größe 1,5 € … ÄÖÜß éàç\n";

    #[test]
    fn notes_read_in_the_console_code_page_come_back() {
        // The bytes of release 1.3.54 as offered: "H├ñnger".
        let offered = "## Neu in 1.3.54\n\n- H\u{251c}\u{f1}nger: kein h\u{251c}\u{f1}ngender Client, \"Keine R\u{251c}\u{255d}ckmeldung\" f\u{251c}\u{255d}hrt\n";
        assert_eq!(unmangle(offered), "## Neu in 1.3.54\n\n- Hänger: kein hängender Client, \"Keine Rückmeldung\" führt\n");
        let cp850 = as_console_850(NOTE);
        assert!(cp850.contains("H\u{251c}\u{f1}nger"), "{cp850}");
        assert_eq!(unmangle(&cp850), NOTE);
        let cp1252: String = NOTE.bytes().map(cp1252_char).collect();
        assert!(cp1252.starts_with("- HÃ¤nger"), "{cp1252}");
        assert_eq!(unmangle(&cp1252), NOTE);
        // Right as it is: nothing changes, also not next to a broken line.
        for right in [NOTE, "Prüfung ├ Ä", "ASCII only\r\n", "", "Größe: 5 × 3 · ≈ 2 → 1"] {
            assert_eq!(unmangle(right), right);
        }
        let mixed = format!("{NOTE}{}", as_console_850("- Lücke\r\n"));
        assert_eq!(unmangle(&mixed), format!("{NOTE}- Lücke\r\n"));
    }

    #[test]
    fn files_as_their_bytes_say() {
        let text = "## Neu in 1.3.55\r\n- Umlaute: äöüÄÖÜß „“ – … €\r\n";
        assert_eq!(decode(text.as_bytes()), text);
        assert_eq!(decode(&[b"\xef\xbb\xbf".as_slice(), text.as_bytes()].concat()), text);
        let le: Vec<u8> = [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        assert_eq!(decode(&le), text);
        let be: Vec<u8> = [0xfe, 0xff].into_iter().chain(text.encode_utf16().flat_map(|u| u.to_be_bytes())).collect();
        assert_eq!(decode(&be), text);
        assert_eq!(decode(&as_ansi(text)), text);
        assert_eq!(decode(b"1.3.55\n"), "1.3.55\n");
    }
}
