//! `Uint8Array` values over the Tauri JSON bridge. The renderer's `Uint8Array` reaches the core as `{"$bytes":
//! base64}` (the shim's encoding), or, before that encoding, as the index-keyed object that `JSON.stringify` writes,
//! or as a number array. Answers carry bytes as `{"$bytes": base64}`.
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// The bytes of a `Uint8Array` value, or `None` when the value is not one (`!(value instanceof Uint8Array)`).
pub fn decode(value: Option<&Value>) -> Option<Vec<u8>> {
    match value? {
        Value::Object(record) => {
            if let Some(Value::String(text)) = record.get("$bytes") {
                return if record.len() == 1 { STANDARD.decode(text).ok() } else { None };
            }
            let mut bytes = vec![0u8; record.len()];
            for (key, entry) in record {
                let index: usize = key.parse().ok().filter(|index: &usize| index.to_string() == *key)?;
                *bytes.get_mut(index)? = byte(entry)?;
            }
            Some(bytes)
        }
        Value::Array(list) => list.iter().map(byte).collect(),
        _ => None,
    }
}

fn byte(value: &Value) -> Option<u8> {
    value.as_u64().and_then(|number| u8::try_from(number).ok())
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
    fn every_bridge_form_decodes() {
        assert_eq!(decode(Some(&json!({ "$bytes": "AQID" }))), Some(vec![1, 2, 3]));
        assert_eq!(decode(Some(&json!({ "0": 1, "1": 2, "2": 3 }))), Some(vec![1, 2, 3]));
        assert_eq!(decode(Some(&json!({ "1": 2, "0": 1 }))), Some(vec![1, 2]));
        assert_eq!(decode(Some(&json!([1, 2, 3]))), Some(vec![1, 2, 3]));
        assert_eq!(decode(Some(&json!({ "0": 1, "2": 3 }))), None);
        assert_eq!(decode(Some(&json!({ "a": 1 }))), None);
        assert_eq!(decode(Some(&json!([256]))), None);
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
