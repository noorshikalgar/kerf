//! What is in a file: its text, and the things about it that the text does not show (how it is
//! stored, how its lines end), or that it is no text at all. UI-free.

use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eol {
    Lf,
    Crlf,
    Mixed,
}

impl Eol {
    pub fn name(self) -> &'static str {
        match self {
            Eol::Lf => "LF (Linux, Mac)",
            Eol::Crlf => "CRLF (Windows)",
            Eol::Mixed => "both LF and CRLF",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct About {
    pub encoding: &'static str,
    /// `None` when there is no line end in it.
    pub eol: Option<Eol>,
    /// What it is instead of text: "a PNG picture, 1424 × 872".
    pub not_text: Option<String>,
    pub size: u64,
    /// Same hash and size: the same file, byte for byte.
    pub hash: u64,
}

impl About {
    pub fn same_bytes(&self, other: &About) -> bool {
        self.size == other.size && self.hash == other.hash
    }
}

#[derive(Debug, Clone)]
pub struct TextFile {
    /// Empty when it is not text.
    pub text: String,
    pub about: About,
}

pub const UTF8: &str = "UTF-8";

pub fn read(bytes: &[u8]) -> TextFile {
    let (text, encoding) = match decode(bytes) {
        Some((t, e)) => (Ok(t), e),
        None => (Err(what_is_it(bytes)), ""),
    };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    let eol = text.as_ref().ok().and_then(|t| line_ends(t));
    let (text, not_text) = match text {
        Ok(t) => (t, None),
        Err(what) => (String::new(), Some(what)),
    };
    TextFile { text, about: About { encoding, eol, not_text, size: bytes.len() as u64, hash: h.finish() } }
}

fn line_ends(text: &str) -> Option<Eol> {
    let all = text.bytes().filter(|b| *b == b'\n').count();
    let crlf = text.matches("\r\n").count();
    match (all, crlf) {
        (0, _) => None,
        (_, 0) => Some(Eol::Lf),
        (a, c) if a == c => Some(Eol::Crlf),
        _ => Some(Eol::Mixed),
    }
}

/// `None`: not text.
fn decode(bytes: &[u8]) -> Option<(String, &'static str)> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(rest.to_vec()).ok().map(|t| (t, "UTF-8 with BOM"));
    }
    // PowerShell's `>` writes these.
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, u16::from_le_bytes).map(|t| (t, "UTF-16"));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, u16::from_be_bytes).map(|t| (t, "UTF-16 big endian"));
    }
    // git's own rule: a zero byte near the start means it is not text.
    if bytes[..bytes.len().min(8000)].contains(&0) {
        return None;
    }
    if known_kind(bytes).is_some() {
        return None;
    }
    Some(match std::str::from_utf8(bytes) {
        Ok(t) => (t.to_string(), UTF8),
        Err(_) => (bytes.iter().map(|b| windows_1252(*b)).collect(), "Windows-1252"),
    })
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| unit(*c)).collect();
    String::from_utf16(&units).ok()
}

fn windows_1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9F => HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

fn known_kind(b: &[u8]) -> Option<&'static str> {
    let kinds: [(&[u8], &str); 9] = [
        (b"\x89PNG\r\n", "a PNG picture"),
        (b"\xFF\xD8\xFF", "a JPEG picture"),
        (b"GIF87a", "a GIF picture"),
        (b"GIF89a", "a GIF picture"),
        (b"%PDF-", "a PDF document"),
        (b"PK\x03\x04", "a ZIP file, or an Office document"),
        (b"\x1F\x8B", "a gzip file"),
        (b"\x7FELF", "a program"),
        (b"SQLite format 3\0", "a SQLite database"),
    ];
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        return Some("a WebP picture");
    }
    kinds.into_iter().find(|(m, _)| b.starts_with(m)).map(|(_, n)| n)
}

fn what_is_it(b: &[u8]) -> String {
    let kind = known_kind(b).unwrap_or(if b.starts_with(b"MZ") { "a Windows program" } else { "binary data" });
    // A PNG says its size right at the start.
    let side = |at: usize| b.get(at..at + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]));
    match (kind, side(16), side(20)) {
        ("a PNG picture", Some(w), Some(h)) => format!("{kind}, {w} × {h}"),
        _ => kind.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u8> {
        [0xFF, 0xFE].into_iter().chain(s.encode_utf16().flat_map(u16::to_le_bytes)).collect()
    }

    #[test]
    fn text_is_read_however_it_is_stored() {
        let read = |b: &[u8]| {
            let f = read(b);
            assert_eq!(f.about.not_text, None);
            (f.text, f.about.encoding)
        };
        assert_eq!(read("héllo".as_bytes()), ("héllo".into(), UTF8));
        assert_eq!(read(b"\xEF\xBB\xBFhi"), ("hi".into(), "UTF-8 with BOM"));
        assert_eq!(read(&wide("Name\r\nकर्फ")), ("Name\r\nकर्फ".into(), "UTF-16"));
        assert_eq!(read(b"\xFE\xFF\0h\0i"), ("hi".into(), "UTF-16 big endian"));
        assert_eq!(read(b"caf\xE9 \x80"), ("café €".into(), "Windows-1252"));
        assert_eq!(read(b""), (String::new(), UTF8));
    }

    #[test]
    fn what_is_not_text_says_what_it_is() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 5, 144, 0, 0, 3, 104]);
        let f = read(&png);
        assert_eq!((f.text.as_str(), f.about.not_text.as_deref()), ("", Some("a PNG picture, 1424 × 872")));
        assert_eq!(read(b"%PDF-1.7 text").about.not_text.as_deref(), Some("a PDF document"));
        assert_eq!(read(b"a\0b").about.not_text.as_deref(), Some("binary data"));
        // Cut short right after its first bytes: no size, and no crash.
        assert_eq!(read(b"\x89PNG\r\n").about.not_text.as_deref(), Some("a PNG picture"));
        assert!(read(b"\xFF\xFEa").about.not_text.is_some(), "half a character");
    }

    #[test]
    fn line_ends_and_bytes_are_told_apart() {
        let eol = |b: &[u8]| read(b).about.eol;
        assert_eq!(eol(b"a\nb"), Some(Eol::Lf));
        assert_eq!(eol(b"a\r\nb\r\n"), Some(Eol::Crlf));
        assert_eq!(eol(b"a\r\nb\n"), Some(Eol::Mixed));
        assert_eq!(eol(b"a"), None);
        assert!(read(b"a\n").about.same_bytes(&read(b"a\n").about));
        assert!(!read(b"a\n").about.same_bytes(&read(b"a\r\n").about));
    }
}
