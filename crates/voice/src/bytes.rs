//! `Uint8Array` values over the Tauri JSON bridge. The shim (`electron-shim.ts`) sends a renderer `Uint8Array` as
//! `{"$bytes": base64}` and turns `{"$bytes"}` in an answer back into a `Uint8Array`. Any other value is not a
//! `Uint8Array`: a number array or an index-keyed object fails `instanceof Uint8Array` in Electron as well.
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// The bytes of a `Uint8Array` value, or `None` when the value is not one (`!(value instanceof Uint8Array)`).
pub fn decode(value: Option<&Value>) -> Option<Vec<u8>> {
    match value? {
        Value::Object(record) if record.len() == 1 => match record.get("$bytes") {
            Some(Value::String(text)) => STANDARD.decode(text).ok(),
            _ => None,
        },
        _ => None,
    }
}

/// A `Uint8Array` answer.
pub fn encode(bytes: &[u8]) -> Value {
    json!({ "$bytes": STANDARD.encode(bytes) })
}

/// `Buffer.from(text, "base64")`: characters outside the alphabet are skipped, `-` and `_` count as `+` and `/`, and
/// the text ends at the first `=`.
pub fn node_base64(text: &str) -> Vec<u8> {
    let mut bits: u32 = 0;
    let mut count = 0;
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_shim_form_is_a_uint8array() {
        assert_eq!(decode(Some(&json!({ "$bytes": "AQID" }))), Some(vec![1, 2, 3]));
        assert_eq!(decode(Some(&json!({ "$bytes": "" }))), Some(vec![]));
        assert_eq!(decode(Some(&json!({ "$bytes": "AQID", "x": 1 }))), None);
        assert_eq!(decode(Some(&json!({ "$bytes": "*" }))), None);
        assert_eq!(decode(Some(&json!({ "0": 1, "1": 2, "2": 3 }))), None);
        assert_eq!(decode(Some(&json!([1, 2, 3]))), None);
        assert_eq!(decode(Some(&json!("AQID"))), None);
        assert_eq!(decode(None), None);
        assert_eq!(encode(&[1, 2, 3]), json!({ "$bytes": "AQID" }));
    }

    #[test]
    fn base64_reads_like_node() {
        assert_eq!(node_base64("AQID"), vec![1, 2, 3]);
        assert_eq!(node_base64("AQ\nI D"), vec![1, 2, 3]);
        assert_eq!(node_base64("AQ=="), vec![1]);
        assert_eq!(node_base64("_-8"), vec![255, 239]);
    }
}
