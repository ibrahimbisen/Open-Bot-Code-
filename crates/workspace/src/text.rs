//! Port of src/main/explorer/explorer-text.ts: encoding sniffing, decoding and encoding.
use serde::Serialize;

const SNIFF_BYTES: usize = 8 * 1_024;
const UTF16_SAMPLE_BYTES: usize = 512;
const CONTROL_SHARE_LIMIT: f64 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub enum Encoding {
    #[serde(rename = "utf8")]
    Utf8,
    #[serde(rename = "utf16le")]
    Utf16le,
    #[serde(rename = "utf16be")]
    Utf16be,
    #[serde(rename = "latin1")]
    Latin1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub enum LineEnding {
    #[serde(rename = "lf")]
    Lf,
    #[serde(rename = "crlf")]
    Crlf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    pub content: String,
    pub encoding: Encoding,
    pub bom: bool,
    pub line_ending: LineEnding,
    pub mixed_line_endings: bool,
}

fn byte_order_mark(bytes: &[u8]) -> Option<(Encoding, usize)> {
    match bytes {
        [0xef, 0xbb, 0xbf, ..] => Some((Encoding::Utf8, 3)),
        [0xff, 0xfe, ..] => Some((Encoding::Utf16le, 2)),
        [0xfe, 0xff, ..] => Some((Encoding::Utf16be, 2)),
        _ => None,
    }
}

fn utf16_without_mark(bytes: &[u8]) -> Option<Encoding> {
    let length = bytes.len().min(UTF16_SAMPLE_BYTES) & !1;
    if length < 4 {
        return None;
    }
    let (mut even_zero, mut odd_zero) = (0, 0);
    for index in (0..length).step_by(2) {
        if bytes[index] == 0 {
            even_zero += 1;
        }
        if bytes[index + 1] == 0 {
            odd_zero += 1;
        }
    }
    let pairs = length / 2;
    if odd_zero == pairs && even_zero == 0 {
        Some(Encoding::Utf16le)
    } else if even_zero == pairs && odd_zero == 0 {
        Some(Encoding::Utf16be)
    } else {
        None
    }
}

fn looks_binary(bytes: &[u8]) -> bool {
    let length = bytes.len().min(SNIFF_BYTES);
    if length == 0 {
        return false;
    }
    let mut control = 0usize;
    for &byte in &bytes[..length] {
        if byte == 0 {
            return true;
        }
        if byte < 0x09 || (byte > 0x0d && byte < 0x20 && byte != 0x1b) {
            control += 1;
        }
    }
    control as f64 / length as f64 > CONTROL_SHARE_LIMIT
}

/// Strict UTF-8. With `partial`, an incomplete sequence at the very end is dropped (TextDecoder `stream: true`).
fn decode_utf8(bytes: &[u8], partial: bool) -> Option<String> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text.to_owned()),
        Err(error) if partial && error.error_len().is_none() => Some(String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()),
        Err(_) => None,
    }
}

fn decode_utf16(bytes: &[u8], big_endian: bool) -> String {
    let even = &bytes[..bytes.len() & !1];
    let units: Vec<u16> = even
        .chunks_exact(2)
        .map(|pair| if big_endian { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) })
        .collect();
    String::from_utf16_lossy(&units)
}

fn platform_line_ending() -> LineEnding {
    if cfg!(windows) { LineEnding::Crlf } else { LineEnding::Lf }
}

fn line_endings(content: &str) -> (LineEnding, bool) {
    let (mut crlf, mut lf, mut cr) = (0usize, 0usize, 0usize);
    let mut chars = content.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\n' {
            lf += 1;
        } else if c == '\r' {
            if chars.peek() == Some(&'\n') {
                crlf += 1;
                chars.next();
            } else {
                cr += 1;
            }
        }
    }
    if crlf == 0 && lf == 0 {
        return (platform_line_ending(), cr > 0);
    }
    (if crlf > lf { LineEnding::Crlf } else { LineEnding::Lf }, cr > 0 || (crlf > 0 && lf > 0))
}

pub fn decode_text(bytes: &[u8], partial: bool) -> Option<Decoded> {
    let mark = byte_order_mark(bytes);
    let body = mark.map_or(bytes, |(_, length)| &bytes[length..]);
    let found: Option<(Encoding, bool, String)> = match mark {
        Some((Encoding::Utf8, _)) => decode_utf8(body, partial).map(|content| (Encoding::Utf8, true, content)),
        Some((encoding, _)) => Some((encoding, true, decode_utf16(body, encoding == Encoding::Utf16be))),
        None => {
            if let Some(wide) = utf16_without_mark(bytes) {
                Some((wide, false, decode_utf16(bytes, wide == Encoding::Utf16be)))
            } else if !looks_binary(bytes) {
                Some(match decode_utf8(bytes, partial) {
                    Some(content) => (Encoding::Utf8, false, content),
                    None => (Encoding::Latin1, false, bytes.iter().map(|&b| b as char).collect()),
                })
            } else {
                None
            }
        }
    };
    let (encoding, bom, raw) = found?;
    let (line_ending, mixed) = line_endings(&raw);
    Some(Decoded { content: normalize_newlines(&raw), encoding, bom, line_ending, mixed_line_endings: mixed })
}

/// `replace(/\r\n?/g, "\n")`.
pub fn normalize_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

pub fn encode_text(content: &str, encoding: Encoding, bom: bool, line_ending: LineEnding) -> (Vec<u8>, Encoding) {
    let unix = normalize_newlines(content);
    let text = if line_ending == LineEnding::Crlf { unix.replace('\n', "\r\n") } else { unix };
    let encoding = if encoding == Encoding::Latin1 && !text.chars().all(|c| (c as u32) <= 0xff) { Encoding::Utf8 } else { encoding };
    match encoding {
        Encoding::Latin1 => (text.chars().map(|c| c as u32 as u8).collect(), encoding),
        Encoding::Utf8 => {
            let mut bytes = if bom { vec![0xef, 0xbb, 0xbf] } else { Vec::new() };
            bytes.extend_from_slice(text.as_bytes());
            (bytes, encoding)
        }
        Encoding::Utf16le | Encoding::Utf16be => {
            let big = encoding == Encoding::Utf16be;
            let mut bytes = if bom { if big { vec![0xfe, 0xff] } else { vec![0xff, 0xfe] } } else { Vec::new() };
            for unit in text.encode_utf16() {
                bytes.extend_from_slice(&if big { unit.to_be_bytes() } else { unit.to_le_bytes() });
            }
            (bytes, encoding)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_plain_and_bom() {
        let d = decode_text(b"a\r\nb\r\n", false).unwrap();
        assert_eq!((d.content.as_str(), d.encoding, d.bom, d.line_ending, d.mixed_line_endings), ("a\nb\n", Encoding::Utf8, false, LineEnding::Crlf, false));
        let d = decode_text(&[0xef, 0xbb, 0xbf, b'h', b'i'], false).unwrap();
        assert!(d.bom && d.content == "hi");
    }

    #[test]
    fn latin1_fallback_and_binary() {
        let d = decode_text(&[b'c', b'a', b'f', 0xe9], false).unwrap();
        assert_eq!((d.encoding, d.content.as_str()), (Encoding::Latin1, "caf\u{e9}"));
        assert!(decode_text(&[0, 1, 2, 3], false).is_none());
    }

    #[test]
    fn utf16_roundtrip() {
        let (bytes, enc) = encode_text("h\u{e9}\n", Encoding::Utf16be, true, LineEnding::Crlf);
        assert_eq!(enc, Encoding::Utf16be);
        let d = decode_text(&bytes, false).unwrap();
        assert_eq!((d.content.as_str(), d.encoding, d.bom, d.line_ending), ("h\u{e9}\n", Encoding::Utf16be, true, LineEnding::Crlf));
    }

    #[test]
    fn partial_cut() {
        let bytes = "ab\u{e9}".as_bytes();
        assert!(decode_text(&bytes[..3], false).is_some()); // latin1 fallback
        assert_eq!(decode_text(&bytes[..3], true).unwrap().content, "ab");
    }

    #[test]
    fn latin1_wide_falls_back() {
        assert_eq!(encode_text("\u{20ac}", Encoding::Latin1, false, LineEnding::Lf).1, Encoding::Utf8);
        assert_eq!(encode_text("\u{e9}", Encoding::Latin1, false, LineEnding::Lf).0, vec![0xe9]);
    }
}
