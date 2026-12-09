//! Regex helpers that follow JavaScript rules (`\s`, `.`, global replace with a function).
use fancy_regex::{Captures, Regex, RegexBuilder};

/// JavaScript `\s` as the body of a character class.
pub const WS: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
/// JavaScript `.` without the `s` flag.
pub const DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

/// Compiles a pattern with a backtrack limit, so a hostile text cannot make a match run for long.
pub fn build(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .backtrack_limit(200_000)
        .build()
        .expect("valid pattern")
}

/// `String.prototype.replace` with a global regex and a function. A match error (backtrack limit) stops the scan.
pub fn replace_all(re: &Regex, text: &str, mut f: impl FnMut(&Captures<'_>) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    let mut pos = 0usize;
    while pos <= text.len() {
        let Ok(Some(caps)) = re.captures_from_pos(text, pos) else {
            break;
        };
        let whole = caps.get(0).expect("group 0");
        out.push_str(&text[last..whole.start()]);
        out.push_str(&f(&caps));
        last = whole.end();
        pos = whole.end();
        if whole.start() == whole.end() {
            // An empty match: copy one character and go on (JavaScript advances the same way).
            let step = text[pos..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&text[pos..(pos + step).min(text.len())]);
            pos += step;
            last = pos.min(text.len());
        }
    }
    out.push_str(&text[last.min(text.len())..]);
    out
}

/// `text.split(/(re)/)` with one capture group: the captured parts stay in the list.
pub fn split_keeping(re: &Regex, text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut last = 0usize;
    let mut pos = 0usize;
    while pos <= text.len() {
        let Ok(Some(caps)) = re.captures_from_pos(text, pos) else {
            break;
        };
        let whole = caps.get(0).expect("group 0");
        if whole.start() == whole.end() {
            break;
        }
        parts.push(text[last..whole.start()].to_string());
        parts.push(whole.as_str().to_string());
        last = whole.end();
        pos = whole.end();
    }
    parts.push(text[last..].to_string());
    parts
}
