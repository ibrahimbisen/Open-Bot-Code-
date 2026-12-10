//! `Uint8Array` values over the Tauri JSON bridge, by the rule of the other groups (VOICE, AUTH): an argument comes as
//! `{"$bytes": base64}` (the shim's encoding), as the index-keyed object that `JSON.stringify` writes for a typed array,
//! or as a number array; an answer carries bytes as `{"$bytes": base64}`.
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// The bytes of a `Uint8Array` argument, or `None` when the value is not one (`!(value instanceof Uint8Array)`).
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

/// A `Uint8Array` in an answer.
pub fn encode(bytes: &[u8]) -> Value {
    json!({ "$bytes": STANDARD.encode(bytes) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bridge_form_decodes() {
        assert_eq!(decode(Some(&json!({ "1": 2, "0": 1 }))), Some(vec![1, 2]));
        assert_eq!(decode(Some(&json!([1, 255]))), Some(vec![1, 255]));
        assert_eq!(decode(Some(&json!({ "$bytes": "AQI=" }))), Some(vec![1, 2]));
        assert_eq!(decode(Some(&json!({ "0": 256 }))), None);
        assert_eq!(decode(Some(&json!({ "01": 1 }))), None);
        assert_eq!(decode(Some(&json!({ "1": 1 }))), None);
        assert_eq!(decode(Some(&json!("x"))), None);
        assert_eq!(decode(None), None);
        assert_eq!(encode(&[1, 2]), json!({ "$bytes": "AQI=" }));
    }
}
