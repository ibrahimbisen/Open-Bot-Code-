//! JavaScript value semantics that the ui-blocks contract depends on, for `serde_json` values.
//!
//! - Strings are UTF-16 in JS: `length`, `slice` and the limits count code units. A cut surrogate pair becomes U+FFFD
//!   here (JS keeps a lone surrogate, which Rust strings cannot hold).
//! - `String.prototype.trim` uses JS `WhiteSpace` + `LineTerminator` (U+FEFF yes, U+0085 no).
//! - Object key order: JS puts array-index keys ("0", "1", "42") first, in ascending order, then the other keys in
//!   insertion order. [`insert`] and [`entries`] keep that order (the crate's `serde_json` keeps insertion order).
//! - `JSON.stringify(...).length` with the JS number format ([`json_length`]).
//! - `Date.parse` for the ISO 8601 forms ([`date_parses`]).
use serde_json::{Map, Value};

/// JS `WhiteSpace` + `LineTerminator`.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `text.trim()`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `text.length`.
pub fn len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text.slice(0, n)`.
pub fn head(text: &str, n: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if n >= units.len() {
        return text.to_string();
    }
    String::from_utf16_lossy(&units[..n])
}

/// `text.slice(-n)` for `n > 0`.
pub fn tail(text: &str, n: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let from = units.len().saturating_sub(n);
    String::from_utf16_lossy(&units[from..])
}

/// `text.toLowerCase()`.
pub fn lower(text: &str) -> String {
    text.to_lowercase()
}

/// A canonical array index ("0", "7", "4294967294"): JS orders these keys first.
pub fn is_index_key(key: &str) -> bool {
    if key.is_empty() || key.len() > 10 || !key.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if key.len() > 1 && key.starts_with('0') {
        return false;
    }
    key.parse::<u64>().is_ok_and(|n| n < u64::from(u32::MAX))
}

fn index_of(key: &str) -> Option<u64> {
    is_index_key(key).then(|| key.parse().unwrap_or(0))
}

/// `object[key] = value` with the JS key order. A known key keeps its place.
pub fn insert(object: &mut Map<String, Value>, key: &str, value: Value) {
    if let Some(slot) = object.get_mut(key) {
        *slot = value;
        return;
    }
    let Some(index) = index_of(key) else {
        object.insert(key.to_string(), value);
        return;
    };
    // Rebuild: the index keys in ascending order, then the rest in their order.
    let old = std::mem::take(object);
    let mut placed = false;
    for (k, v) in old {
        if !placed && index_of(&k).is_none_or(|other| other > index) {
            object.insert(key.to_string(), value.clone());
            placed = true;
        }
        object.insert(k, v);
    }
    if !placed {
        object.insert(key.to_string(), value);
    }
}

/// `Object.entries(object)` in the JS order (for an object that was not built with [`insert`], such as parsed input).
pub fn entries(object: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut indexed: Vec<(u64, &String, &Value)> = object
        .iter()
        .filter_map(|(k, v)| index_of(k).map(|i| (i, k, v)))
        .collect();
    indexed.sort_by_key(|(i, _, _)| *i);
    let mut out: Vec<(&String, &Value)> = indexed.into_iter().map(|(_, k, v)| (k, v)).collect();
    out.extend(object.iter().filter(|(k, _)| !is_index_key(k)));
    out
}

/// A copy of `object` in the JS key order.
pub fn ordered(object: &Map<String, Value>) -> Map<String, Value> {
    entries(object)
        .into_iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// `String(number)` (`Number.prototype.toString()`), for a finite number.
pub fn number_text(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    // `{:e}` gives the shortest round-trip digits: "d.ddde±x".
    let exp_form = format!("{:e}", value.abs());
    let (mantissa, exponent) = exp_form.split_once('e').unwrap_or((&exp_form, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let exponent: i64 = exponent.parse().unwrap_or(0);
    let k = digits.len() as i64;
    let n = exponent + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let e_text = if e >= 0 {
            format!("+{e}")
        } else {
            e.to_string()
        };
        if k == 1 {
            format!("{digits}e{e_text}")
        } else {
            format!("{}.{}e{e_text}", &digits[..1], &digits[1..])
        }
    };
    format!("{sign}{body}")
}

/// A JSON number as JS prints it.
pub fn json_number_text(number: &serde_json::Number) -> String {
    if let Some(i) = number.as_i64() {
        return i.to_string();
    }
    if let Some(u) = number.as_u64() {
        return number_text(u as f64);
    }
    number_text(number.as_f64().unwrap_or(0.0))
}

/// A number value the way `JSON.parse(JSON.stringify(n))` gives it back: whole numbers as integers.
pub fn number_value(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        return Value::from(value as i64);
    }
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

fn string_json_length(text: &str) -> usize {
    let mut n = 2;
    for c in text.chars() {
        n += match c {
            '"' | '\\' | '\u{08}' | '\u{0C}' | '\n' | '\r' | '\t' => 2,
            c if (c as u32) < 0x20 => 6,
            c => c.len_utf16(),
        };
    }
    n
}

/// `JSON.stringify(value).length`.
pub fn json_length(value: &Value) -> usize {
    match value {
        Value::Null => 4,
        Value::Bool(true) => 4,
        Value::Bool(false) => 5,
        Value::Number(n) => len(&json_number_text(n)),
        Value::String(s) => string_json_length(s),
        Value::Array(items) => {
            2 + items.iter().map(json_length).sum::<usize>() + items.len().saturating_sub(1)
        }
        Value::Object(map) => {
            2 + map
                .iter()
                .map(|(k, v)| string_json_length(k) + 1 + json_length(v))
                .sum::<usize>()
                + map.len().saturating_sub(1)
        }
    }
}

/// `String(value)` for a JSON value.
pub fn string_of(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => json_number_text(n),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => string_of(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
    }
}

/// A real calendar date `YYYY-MM-DD` (what `isUiDate` checks with a `Date` round trip).
pub fn is_calendar_date(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || ![0, 1, 2, 3, 5, 6, 8, 9]
            .iter()
            .all(|&i| b[i].is_ascii_digit())
    {
        return false;
    }
    let year: i64 = text[0..4].parse().unwrap_or(-1);
    let month: u32 = text[5..7].parse().unwrap_or(0);
    let day: u32 = text[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `Number.isFinite(Date.parse(text))` for the ISO 8601 forms that V8 reads: `YYYY`, `YYYY-MM`, `YYYY-MM-DD` (also
/// `±YYYYYY`), then optionally `T` (or `t` or a space) `HH:mm`, `:ss`, `.sss`, and `Z` (or `z`) or `±HH:mm`. Like V8,
/// a day up to 31 is accepted in every month (it rolls over), hour 24 only as 24:00:00, and the time must be within
/// ±8.64e15 ms. The other forms that V8's legacy parser accepts ("Dec 9 2026", "2026-1-1") count as invalid here.
pub fn date_parses(text: &str) -> bool {
    let b = text.as_bytes();
    let digits = |from: usize, count: usize| -> Option<u32> {
        let part = b.get(from..from + count)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(part).ok()?.parse().ok()
    };
    let mut at;
    let year: i64;
    match b.first() {
        Some(b'+') | Some(b'-') => {
            let Some(y) = digits(1, 6) else { return false };
            if b[0] == b'-' && y == 0 {
                return false;
            }
            year = if b[0] == b'-' {
                -i64::from(y)
            } else {
                i64::from(y)
            };
            at = 7;
        }
        _ => {
            let Some(y) = digits(0, 4) else { return false };
            year = i64::from(y);
            at = 4;
        }
    }
    let (mut month, mut day) = (1, 1);
    if b.get(at) == Some(&b'-') {
        let Some(m) = digits(at + 1, 2) else {
            return false;
        };
        month = m;
        at += 3;
        if b.get(at) == Some(&b'-') {
            let Some(d) = digits(at + 1, 2) else {
                return false;
            };
            day = d;
            at += 3;
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    let (mut hour, mut minute, mut second, mut millis, mut offset) = (0, 0, 0, 0i64, 0i64);
    if at < b.len() {
        if !matches!(b[at], b'T' | b't' | b' ') {
            return false;
        }
        let (Some(h), Some(m)) = (digits(at + 1, 2), digits(at + 4, 2)) else {
            return false;
        };
        if b.get(at + 3) != Some(&b':') {
            return false;
        }
        (hour, minute) = (h, m);
        at += 6;
        let mut fraction = false;
        if b.get(at) == Some(&b':') {
            let Some(s) = digits(at + 1, 2) else {
                return false;
            };
            second = s;
            at += 3;
            if b.get(at) == Some(&b'.') {
                let start = at + 1;
                let mut end = start;
                while b.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
                if end == start {
                    return false;
                }
                fraction = b[start..end].iter().any(|d| *d != b'0');
                let first3: String = text[start..end.min(start + 3)].to_string();
                millis = format!("{first3:0<3}").parse().unwrap_or(0);
                at = end;
            }
        }
        if hour > 24 || minute > 59 || second > 59 {
            return false;
        }
        if hour == 24 && (minute != 0 || second != 0 || fraction) {
            return false;
        }
        match b.get(at) {
            None => {}
            Some(b'Z') | Some(b'z') if at + 1 == b.len() => {}
            Some(sign @ (b'+' | b'-')) => {
                let (Some(zh), Some(zm)) = (digits(at + 1, 2), digits(at + 4, 2)) else {
                    return false;
                };
                if b.get(at + 3) != Some(&b':') || at + 6 != b.len() || zh > 23 || zm > 59 {
                    return false;
                }
                offset = i64::from(zh * 60 + zm) * 60_000;
                if *sign == b'-' {
                    offset = -offset;
                }
            }
            _ => return false,
        }
    }
    // A local time (no zone) can move by up to a day; the edge of the range is not worth the time zone lookup.
    let ms = days_from_civil(year, month, day) * 86_400_000
        + i64::from(hour) * 3_600_000
        + i64::from(minute) * 60_000
        + i64::from(second) * 1_000
        + millis
        - offset;
    ms.abs() <= 8_640_000_000_000_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_print_like_js() {
        for (n, text) in [
            (1.0, "1"),
            (400.0, "400"),
            (0.5, "0.5"),
            (1e21, "1e+21"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (123456789012345680000.0, "123456789012345680000"),
            (-2.25, "-2.25"),
        ] {
            assert_eq!(number_text(n), text);
        }
    }

    #[test]
    fn index_keys_come_first() {
        let mut map = Map::new();
        insert(&mut map, "b", json!(1));
        insert(&mut map, "2", json!(2));
        insert(&mut map, "a", json!(3));
        insert(&mut map, "1", json!(4));
        insert(&mut map, "01", json!(5));
        let keys: Vec<&String> = map.keys().collect();
        assert_eq!(keys, ["1", "2", "b", "a", "01"]);
    }

    #[test]
    fn dates() {
        assert!(is_calendar_date("2024-02-29"));
        assert!(!is_calendar_date("2023-02-29"));
        assert!(date_parses("2026-12-09T10:00:00.000Z"));
        assert!(date_parses("2026"));
        assert!(!date_parses("2026-13"));
        assert!(date_parses("2023-02-31T00:00Z"));
        assert!(!date_parses("2023-02-32"));
        assert!(date_parses("2026-12-09T24:00:00Z"));
        assert!(!date_parses("2026-12-09T24:00:01Z"));
        assert!(!date_parses("2026-12-09T10"));
        assert!(date_parses("2026-12-09 10:00"));
        assert!(date_parses("+275760-09-13T00:00:00Z"));
        assert!(!date_parses("+275760-09-14T00:00:00Z"));
        assert!(!date_parses("2026-12-09T10:00:00+25:00"));
        assert!(!date_parses("yesterday"));
    }
}
