//! The JavaScript and Node behaviors that the MCP code relies on: `path.posix` (`join`, `normalize`, `isAbsolute`,
//! `dirname`, `basename`), `string.length` (UTF-16 units), `String.prototype.slice` on UTF-16 units, and the key order
//! of a JavaScript object (array-index keys first, ascending; then the others in insertion order).
//!
//! The path functions follow `codebot_workspace_app::node_path` (checked against Node there). The Windows rules come
//! with the Windows port.

/// `path.delimiter`.
pub const DELIMITER: &str = if cfg!(windows) { ";" } else { ":" };

/// `normalizeString(path, allowAboveRoot, "/", isPosixPathSeparator)` of Node.
fn normalize_string(path: &str, allow_above_root: bool) -> String {
    let bytes = path.as_bytes();
    let mut res = String::new();
    let mut last_segment_length: usize = 0;
    let mut last_slash: Option<usize> = None;
    let mut dots: i32 = 0;
    let mut code: u8 = 0;
    for i in 0..=bytes.len() {
        if i < bytes.len() {
            code = bytes[i];
        } else if code == b'/' {
            break;
        } else {
            code = b'/';
        }
        if code != b'/' {
            dots = if code == b'.' && dots != -1 { dots + 1 } else { -1 };
            continue;
        }
        let start = last_slash.map_or(0, |at| at + 1);
        let noop = start == i || dots == 1;
        if !noop && dots == 2 {
            let ends_with_dots = res.len() >= 2 && last_segment_length == 2 && res.ends_with("..");
            if !ends_with_dots && !res.is_empty() {
                match res.len().checked_sub(last_segment_length + 1).filter(|_| res.len() > 2) {
                    Some(index) => {
                        res.truncate(index);
                        last_segment_length = res.rfind('/').map_or(res.len(), |at| res.len() - 1 - at);
                    }
                    None => {
                        res.clear();
                        last_segment_length = 0;
                    }
                }
            } else if allow_above_root {
                if !res.is_empty() {
                    res.push('/');
                }
                res.push_str("..");
                last_segment_length = 2;
            }
        } else if !noop {
            if !res.is_empty() {
                res.push('/');
            }
            res.push_str(&path[start..i]);
            last_segment_length = i - start;
        }
        last_slash = Some(i);
        dots = 0;
    }
    res
}

/// `path.isAbsolute(path)`.
pub fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
}

/// `path.normalize(path)`.
pub fn normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let absolute = is_absolute(path);
    let trailing = path.ends_with('/');
    let mut normalized = normalize_string(path, !absolute);
    if normalized.is_empty() {
        if absolute {
            return "/".to_owned();
        }
        return if trailing { "./".to_owned() } else { ".".to_owned() };
    }
    if trailing {
        normalized.push('/');
    }
    if absolute { format!("/{normalized}") } else { normalized }
}

/// `path.join(...parts)`.
pub fn join(parts: &[&str]) -> String {
    let kept: Vec<&str> = parts.iter().copied().filter(|part| !part.is_empty()).collect();
    if kept.is_empty() {
        return ".".to_owned();
    }
    normalize(&kept.join("/"))
}

/// `path.dirname(path)`.
pub fn dirname(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return ".".to_owned();
    }
    let has_root = bytes[0] == b'/';
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    for i in (1..bytes.len()).rev() {
        if bytes[i] == b'/' {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end {
        None => if has_root { "/" } else { "." }.to_owned(),
        Some(1) if has_root => "//".to_owned(),
        Some(end) => path[..end].to_owned(),
    }
}

/// `path.basename(path)`.
pub fn basename(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut start = 0;
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    for i in (0..bytes.len()).rev() {
        if bytes[i] == b'/' {
            if !matched_slash {
                start = i + 1;
                break;
            }
        } else if end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        }
    }
    end.map_or_else(String::new, |end| path[start..end].to_owned())
}

/// `text.length`: UTF-16 code units.
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text.slice(0, units)` on UTF-16 units; a cut surrogate pair keeps its high half as U+FFFD (lossy, as the text is
/// then sent as UTF-8).
pub fn utf16_head(text: &str, units: usize) -> String {
    let head: Vec<u16> = text.encode_utf16().take(units).collect();
    String::from_utf16_lossy(&head)
}

/// `text.slice(-units)` on UTF-16 units (lossy at a cut pair, as [`utf16_head`]).
pub fn utf16_tail(text: &str, units: usize) -> String {
    let all: Vec<u16> = text.encode_utf16().collect();
    let start = all.len().saturating_sub(units);
    String::from_utf16_lossy(&all[start..])
}

/// Whether `key` is an array index of JavaScript (`"0"`, `"17"`, at most 2^32 - 2, no leading zero): such keys come
/// first in an object, in number order.
fn is_array_index(key: &str) -> bool {
    if key.is_empty() || (key.len() > 1 && key.starts_with('0')) || !key.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    key.parse::<u64>().is_ok_and(|number| number < u64::from(u32::MAX))
}

/// A JavaScript object built key by key (`record[key] = value`): a repeated key keeps its place and takes the new
/// value; [`JsRecord::entries`] gives `Object.entries` order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JsRecord {
    entries: Vec<(String, String)>,
}

impl JsRecord {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, key: &str, value: &str) {
        match self.entries.iter_mut().find(|(name, _)| name == key) {
            Some(entry) => entry.1 = value.to_owned(),
            None => self.entries.push((key.to_owned(), value.to_owned())),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.ordered().into_iter().map(|(key, _)| key)
    }

    /// `Object.entries(record)`.
    pub fn entries(&self) -> Vec<(&str, &str)> {
        self.ordered()
    }

    fn ordered(&self) -> Vec<(&str, &str)> {
        let mut indexes: Vec<(&str, &str)> =
            self.entries.iter().filter(|(key, _)| is_array_index(key)).map(|(k, v)| (k.as_str(), v.as_str())).collect();
        indexes.sort_by_key(|(key, _)| key.parse::<u64>().unwrap_or(0));
        let others = self.entries.iter().filter(|(key, _)| !is_array_index(key)).map(|(k, v)| (k.as_str(), v.as_str()));
        indexes.into_iter().chain(others).collect()
    }

    /// The record as a JSON object, in JavaScript key order.
    pub fn to_json(&self) -> serde_json::Value {
        let mut object = serde_json::Map::new();
        for (key, value) in self.ordered() {
            object.insert(key.to_owned(), serde_json::Value::String(value.to_owned()));
        }
        serde_json::Value::Object(object)
    }
}

/// `String(number)`: integers without a fraction, the shortest round-trip digits, and the exponent form below 1e-6
/// and from 1e21 on (`1e-7`, `1.5e+21`).
pub fn number_text(number: f64) -> String {
    if number.is_nan() {
        return "NaN".to_owned();
    }
    if number.is_infinite() {
        return if number > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if number == 0.0 {
        return "0".to_owned();
    }
    let magnitude = number.abs();
    if !(1e-6..1e21).contains(&magnitude) {
        let text = format!("{number:e}");
        return match text.split_once('e') {
            Some((digits, exponent)) if !exponent.starts_with('-') => format!("{digits}e+{exponent}"),
            _ => text,
        };
    }
    format!("{number}")
}

/// `String(value)` of a JSON number.
pub fn json_number_text(number: &serde_json::Number) -> String {
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    if let Some(value) = number.as_u64() {
        return number_text(value as f64);
    }
    number_text(number.as_f64().unwrap_or(f64::NAN))
}

/// `Array.prototype.sort()` of strings: UTF-16 code unit order.
pub fn js_sort(values: &mut [String]) {
    values.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_like_node() {
        assert_eq!(join(&["/home/u", "a/../b"]), "/home/u/b");
        assert_eq!(join(&["/home/u", ""]), "/home/u");
        assert_eq!(dirname("/a/b/bun"), "/a/b");
        assert_eq!(basename("/a/b/bunx"), "bunx");
        assert_eq!(normalize("a//b/"), "a/b/");
    }

    #[test]
    fn object_order() {
        let mut record = JsRecord::new();
        record.set("b", "1");
        record.set("10", "2");
        record.set("a", "3");
        record.set("2", "4");
        record.set("b", "5");
        record.set("01", "6");
        assert_eq!(record.entries(), [("2", "4"), ("10", "2"), ("b", "5"), ("a", "3"), ("01", "6")]);
    }

    #[test]
    fn numbers_like_javascript() {
        assert_eq!(number_text(1e21), "1e+21");
        assert_eq!(number_text(1.5e21), "1.5e+21");
        assert_eq!(number_text(1e-7), "1e-7");
        assert_eq!(number_text(0.000001), "0.000001");
        assert_eq!(number_text(2.5), "2.5");
        assert_eq!(number_text(-3.0), "-3");
        assert_eq!(number_text(-0.0), "0");
    }

    #[test]
    fn utf16_cuts() {
        assert_eq!(utf16_len("a😀"), 3);
        assert_eq!(utf16_head("ab😀", 3), "ab\u{fffd}");
        assert_eq!(utf16_tail("😀ab", 3), "\u{fffd}ab");
        let mut values = vec!["b".to_owned(), "B".to_owned(), "a".to_owned()];
        js_sort(&mut values);
        assert_eq!(values, ["B", "a", "b"]);
    }
}
