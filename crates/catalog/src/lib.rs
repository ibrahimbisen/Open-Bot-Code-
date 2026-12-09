//! codebot-catalog: Rust port of the leaf domain services of the app (plan section 3, row S5, part 2).
//!
//! - `skills`: SKILL.md frontmatter, skill packages (zip), home and workspace skill folders.
//! - `plugins`: plugin catalog loading and matching (`resources/plugin-catalog`).
//! - `agents`: agent template snapshot checks and avatar image sniffing.
//! - `memory`: memory text/site rules and the agent memory store (read and search side, over rusqlite).
//! - `password`: 1Password (`op`) and Proton Pass (`pass-cli`) CLI wrappers and the vault website rules.
//! - `dispatch`: the `catalog:*` request methods used by the bridge and by the conformance fixtures.
pub mod agents;
pub mod collate;
pub mod dispatch;
pub mod endpoints;
pub mod memory;
pub mod nodepath;
pub mod password;
pub mod plugins;
pub mod providers;
pub mod skills;
pub mod unzip;

/// An error with a stable code (JSON-RPC style) and the English text the TypeScript code shows.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogError {
    pub code: i64,
    pub message: String,
}

pub const INVALID_PARAMS: i64 = -32602;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const FAILED: i64 = -32000;

impl CatalogError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(FAILED, message)
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CatalogError {}

/// JavaScript `String.length`: UTF-16 code units. The TS limits are in these units.
pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub const JS_SPACE_CLASS: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

pub fn is_js_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}')
}

pub fn js_number(text: &str) -> f64 {
    let s = skills::js_trim(text);
    if s.is_empty() {
        return 0.0;
    }
    let radix = |digits: &str, base: u32| {
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(base)) {
            return f64::NAN;
        }
        let bits = base.trailing_zeros();
        let (mut mantissa, mut exponent, mut sticky) = (0u128, 0i32, false);
        for digit in digits.chars().filter_map(|c| c.to_digit(base)) {
            if mantissa >> (127 - bits) == 0 {
                mantissa = (mantissa << bits) | u128::from(digit);
            } else {
                exponent += i32::try_from(bits).unwrap_or(i32::MAX);
                sticky |= digit != 0;
            }
        }
        if sticky {
            mantissa |= 1;
        }
        (mantissa as f64) * 2f64.powi(exponent)
    };
    match s.get(..2) {
        Some("0x" | "0X") => return radix(&s[2..], 16),
        Some("0o" | "0O") => return radix(&s[2..], 8),
        Some("0b" | "0B") => return radix(&s[2..], 2),
        _ => {}
    }
    let (sign, body) = match s.as_bytes()[0] {
        b'+' => (1.0, &s[1..]),
        b'-' => (-1.0, &s[1..]),
        _ => (1.0, s),
    };
    if body == "Infinity" {
        return sign * f64::INFINITY;
    }
    let bytes = body.as_bytes();
    let digits = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let whole = digits(0);
    let mut at = whole;
    let mut fraction = 0;
    if bytes.get(at) == Some(&b'.') {
        fraction = digits(at + 1);
        at += 1 + fraction;
    }
    if whole + fraction == 0 {
        return f64::NAN;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        let exponent = digits(at);
        if exponent == 0 {
            return f64::NAN;
        }
        at += exponent;
    }
    if at != bytes.len() {
        return f64::NAN;
    }
    body.parse::<f64>().map_or(f64::NAN, |value| sign * value)
}

pub fn js_ordered(map: &serde_json::Map<String, serde_json::Value>) -> Vec<(&str, &serde_json::Value)> {
    let (mut index, other): (Vec<_>, Vec<_>) = map.iter().map(|(key, value)| (key.as_str(), value)).partition(|(key, _)| unzip::is_array_index(key));
    index.sort_by_key(|(key, _)| key.parse::<u64>().unwrap_or(0));
    index.extend(other);
    index
}

pub fn js_ascii_case_pattern(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_alphabetic() { format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()) } else { regex::escape(&c.to_string()) })
        .collect()
}
