//! JavaScript strings as UTF-16 code units. localStorage keys and values can hold lone surrogates (text cut inside an
//! emoji), which a Rust `String` cannot hold; the migration keeps them exact and writes them the way
//! `JSON.stringify` does (`\udXXX`), so `JSON.parse` in the new webview gives back the same string.
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct JsString(pub Vec<u16>);

impl JsString {
    pub fn from_str_units(text: &str) -> Self {
        Self(text.encode_utf16().collect())
    }

    pub fn from_latin1(bytes: &[u8]) -> Self {
        Self(bytes.iter().map(|&b| u16::from(b)).collect())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The text with each lone surrogate as U+FFFD (for reports and logs only, never for the data itself).
    pub fn to_string_lossy(&self) -> String {
        String::from_utf16_lossy(&self.0)
    }

    /// True when the string has a lone surrogate.
    pub fn has_lone_surrogate(&self) -> bool {
        String::from_utf16(&self.0).is_err()
    }

    /// Bytes as Chromium stores a localStorage string in memory (UTF-16, little endian), for hashes.
    pub fn utf16le_bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|u| u.to_le_bytes()).collect()
    }

    /// The JSON text of this string, as ES2019 `JSON.stringify` writes it: well-formed pairs stay as they are, a
    /// lone surrogate becomes `\udXXX`, and the control characters use the short escapes.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(self.0.len() + 2);
        out.push('"');
        for item in char::decode_utf16(self.0.iter().copied()) {
            match item {
                Ok(c) => match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\u{8}' => out.push_str("\\b"),
                    '\u{c}' => out.push_str("\\f"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (c as u32) < 0x20 => {
                        let _ = write!(out, "\\u{:04x}", c as u32);
                    }
                    c => out.push(c),
                },
                Err(lone) => {
                    let _ = write!(out, "\\u{:04x}", lone.unpaired_surrogate());
                }
            }
        }
        out.push('"');
        out
    }

    /// Reads a JSON string literal (with its quotes) back into code units, keeping `\udXXX` escapes of lone
    /// surrogates exact. Used to check the files this crate writes.
    pub fn from_json(text: &str) -> Option<Self> {
        let inner = text.strip_prefix('"')?.strip_suffix('"')?;
        let mut units = Vec::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                let mut buffer = [0u16; 2];
                units.extend_from_slice(c.encode_utf16(&mut buffer));
                continue;
            }
            match chars.next()? {
                '"' => units.push(u16::from(b'"')),
                '\\' => units.push(u16::from(b'\\')),
                '/' => units.push(u16::from(b'/')),
                'b' => units.push(8),
                'f' => units.push(12),
                'n' => units.push(10),
                'r' => units.push(13),
                't' => units.push(9),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if hex.len() != 4 {
                        return None;
                    }
                    units.push(u16::from_str_radix(&hex, 16).ok()?);
                }
                _ => return None,
            }
        }
        Some(Self(units))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_text_matches_json_stringify() {
        let text = JsString::from_str_units("a\"b\\c\n\t\u{1}ü😀\u{2028}");
        assert_eq!(text.to_json(), "\"a\\\"b\\\\c\\n\\t\\u0001ü😀\u{2028}\"");
        assert_eq!(JsString::from_json(&text.to_json()), Some(text));
    }

    #[test]
    fn lone_surrogates_survive_a_round_trip() {
        let text = JsString(vec![0x61, 0xd800, 0x62, 0xdc00]);
        assert!(text.has_lone_surrogate());
        assert_eq!(text.to_json(), "\"a\\ud800b\\udc00\"");
        assert_eq!(JsString::from_json(&text.to_json()), Some(text.clone()));
        assert_eq!(text.to_string_lossy(), "a\u{fffd}b\u{fffd}");
        let parsed: serde_json::Value = serde_json::from_str(&JsString::from_str_units("x😀").to_json()).unwrap();
        assert_eq!(parsed, serde_json::json!("x😀"));
    }

    #[test]
    fn latin1_maps_bytes_to_code_units() {
        assert_eq!(JsString::from_latin1(&[0x63, 0xe9, 0xff]).to_string_lossy(), "cé\u{ff}");
    }
}
