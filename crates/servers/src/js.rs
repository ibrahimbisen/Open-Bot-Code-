//! JavaScript value rules the byte-identical files and answers need: `JSON.parse` (an object puts its array-index
//! keys first, in ascending order), `JSON.stringify` (`codebot_team::js::stringify`), `Date.now()`,
//! `Date.prototype.toISOString()` and the Node error codes of file system errors.
use serde_json::{Map, Value};

pub use codebot_team::js::{format_number, stringify, utf16_len};

/// `JSON.parse(text)`, with the key order of a JavaScript object. `None`: a `SyntaxError`.
pub fn parse(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text).ok().map(js_order)
}

/// The key order of a JavaScript object: array-index keys (`0` to `2^32 - 2`, canonical) first in ascending
/// order, then the other keys in the order they came.
pub fn js_order(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(order_map(map)),
        Value::Array(items) => Value::Array(items.into_iter().map(js_order).collect()),
        other => other,
    }
}

fn array_index(key: &str) -> Option<u32> {
    if key.is_empty() || (key.len() > 1 && key.starts_with('0')) || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    key.parse::<u64>().ok().filter(|index| *index < u64::from(u32::MAX)).map(|index| index as u32)
}

fn order_map(map: Map<String, Value>) -> Map<String, Value> {
    let mut indexed: Vec<(u32, String, Value)> = Vec::new();
    let mut named: Vec<(String, Value)> = Vec::new();
    for (key, value) in map {
        match array_index(&key) {
            Some(index) => indexed.push((index, key, js_order(value))),
            None => named.push((key, js_order(value))),
        }
    }
    indexed.sort_by_key(|(index, _, _)| *index);
    let mut out = Map::new();
    for (_, key, value) in indexed {
        out.insert(key, value);
    }
    for (key, value) in named {
        out.insert(key, value);
    }
    out
}

/// Sets a key of a JavaScript object: an existing key keeps its place, a new array-index key goes among the index
/// keys, a new other key goes last.
pub fn set_key(map: &mut Map<String, Value>, key: &str, value: Value) {
    if map.contains_key(key) || array_index(key).is_none() {
        map.insert(key.to_string(), value);
        return;
    }
    let taken = std::mem::take(map);
    let mut entries: Vec<(String, Value)> = taken.into_iter().collect();
    entries.push((key.to_string(), value));
    *map = order_map(entries.into_iter().collect());
}

/// `Date.now()`.
pub fn now_ms() -> f64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    now.as_millis() as f64
}

/// `new Date(ms).toISOString()` (`None`: an invalid date, where JavaScript throws a `RangeError`).
pub fn iso_string(ms: f64) -> Option<String> {
    if !ms.is_finite() || ms.abs() > 8.64e15 {
        return None;
    }
    let ms = ms.trunc() as i64;
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second, milli) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000);
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else if year < 0 {
        format!("-{:06}", -year)
    } else {
        format!("+{year:06}")
    };
    Some(format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milli:03}Z"))
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The Node error code (`error.code`) of a file system error, as `errorReference` reads it.
pub fn errno_code(error: &std::io::Error) -> Option<&'static str> {
    use std::io::ErrorKind;
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error() {
        let name = match code {
            1 => "EPERM",
            2 => "ENOENT",
            5 => "EIO",
            9 => "EBADF",
            13 => "EACCES",
            16 => "EBUSY",
            17 => "EEXIST",
            18 => "EXDEV",
            20 => "ENOTDIR",
            21 => "EISDIR",
            22 => "EINVAL",
            24 => "EMFILE",
            28 => "ENOSPC",
            30 => "EROFS",
            _ => "",
        };
        if !name.is_empty() {
            return Some(name);
        }
    }
    Some(match error.kind() {
        ErrorKind::NotFound => "ENOENT",
        ErrorKind::PermissionDenied => "EACCES",
        ErrorKind::AlreadyExists => "EEXIST",
        ErrorKind::StorageFull => "ENOSPC",
        ErrorKind::ReadOnlyFilesystem => "EROFS",
        ErrorKind::IsADirectory => "EISDIR",
        ErrorKind::NotADirectory => "ENOTDIR",
        ErrorKind::ResourceBusy => "EBUSY",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_orders_index_keys_first() {
        let value = parse(r#"{"b":1,"10":2,"2":3,"01":4}"#).unwrap();
        assert_eq!(stringify(&value), r#"{"2":3,"10":2,"b":1,"01":4}"#);
        assert!(parse("{").is_none());
    }

    #[test]
    fn set_key_keeps_places() {
        let mut map = parse(r#"{"a":1,"5":2}"#).unwrap().as_object().cloned().unwrap();
        set_key(&mut map, "3", json!(0));
        set_key(&mut map, "a", json!(9));
        set_key(&mut map, "z", json!(1));
        assert_eq!(stringify(&Value::Object(map)), r#"{"3":0,"5":2,"a":9,"z":1}"#);
    }

    #[test]
    fn iso_strings_match_javascript() {
        assert_eq!(iso_string(0.0).as_deref(), Some("1970-01-01T00:00:00.000Z"));
        assert_eq!(iso_string(1_765_000_000_123.0).as_deref(), Some("2025-12-06T05:46:40.123Z"));
        assert_eq!(iso_string(8_640_000_000_000_000.0).as_deref(), Some("+275760-09-13T00:00:00.000Z"));
        assert_eq!(iso_string(-1.0).as_deref(), Some("1969-12-31T23:59:59.999Z"));
        assert_eq!(iso_string(f64::NAN), None);
    }
}
