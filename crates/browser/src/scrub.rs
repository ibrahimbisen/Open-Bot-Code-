//! Port of `CardValueScrub` (browser-cdp-snapshot.ts): hides a filled card number (keeps the last four
//! digits), its security code and typed password-like secrets in every string of a snapshot.
//!
//! The TS code builds lookbehind regexes. The `regex` crate has no lookaround, so the matching is
//! written by hand with the same rules and the same leftmost, non-overlapping replacement order.
use crate::snapshot::{self, Snapshot};
use crate::text::is_js_space;
use serde_json::Value;

const HIDDEN_SECURITY_CODE: &str = "•••";

/// TS `[\p{L}\p{N}]`: a letter or a number by general category. Not `char::is_alphabetic`, which also counts the
/// Other_Alphabetic marks and symbols (U+24B6 Ⓐ is So, U+093F is Mc) that the TS lookarounds let through.
fn letter_or_number(c: char) -> bool {
    static LETTER_OR_NUMBER: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^[\p{L}\p{N}]$").unwrap_or_else(|_| unreachable!("a fixed pattern")));
    if c.is_ascii() {
        return c.is_ascii_alphanumeric();
    }
    let mut buffer = [0u8; 4];
    LETTER_OR_NUMBER.is_match(c.encode_utf8(&mut buffer))
}

#[derive(Clone, Debug)]
enum Matcher {
    /// Card number: digits with `[\s.\-]*` between them, no digit before or after.
    Number(Vec<char>),
    /// Whole decimal number: no digit directly before or after.
    Digits(Vec<char>),
    /// Short text secret: no letter or number directly before or after.
    Word(Vec<char>),
    /// Any other secret: plain substring.
    Plain(Vec<char>),
}

impl Matcher {
    /// Length (in chars) of a match starting exactly at `at`.
    fn match_at(&self, t: &[char], at: usize) -> Option<usize> {
        let digit = |c: char| c.is_ascii_digit();
        let wordish = letter_or_number;
        match self {
            Matcher::Number(d) => {
                if at > 0 && digit(t[at - 1]) {
                    return None;
                }
                let mut i = at;
                for (n, want) in d.iter().enumerate() {
                    if n > 0 {
                        while i < t.len() && (is_js_space(t[i]) || t[i] == '.' || t[i] == '-') {
                            i += 1;
                        }
                    }
                    if i >= t.len() || t[i] != *want {
                        return None;
                    }
                    i += 1;
                }
                if i < t.len() && digit(t[i]) {
                    return None;
                }
                Some(i - at)
            }
            Matcher::Digits(v) | Matcher::Word(v) | Matcher::Plain(v) => {
                if t.len() < at + v.len() || t[at..at + v.len()] != v[..] {
                    return None;
                }
                let end = at + v.len();
                let ok = match self {
                    Matcher::Digits(_) => {
                        !(at > 0 && digit(t[at - 1])) && !(end < t.len() && digit(t[end]))
                    }
                    Matcher::Word(_) => {
                        !(at > 0 && wordish(t[at - 1])) && !(end < t.len() && wordish(t[end]))
                    }
                    _ => true,
                };
                ok.then_some(v.len())
            }
        }
    }

    fn replace(&self, text: &str, replacement: &str) -> String {
        let t: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        while i < t.len() {
            match self.match_at(&t, i) {
                Some(len) if len > 0 => {
                    out.push_str(replacement);
                    i += len;
                }
                _ => {
                    out.push(t[i]);
                    i += 1;
                }
            }
        }
        out
    }
}

/// `encodeURIComponent`
fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `new URLSearchParams({v: s}).toString().slice(2)` (application/x-www-form-urlencoded).
fn form_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"*-._".contains(&b) {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Default, Clone)]
pub struct CardValueScrub {
    numbers: Vec<(String, Matcher, String)>,
    document_values: Vec<(String, Matcher)>,
    document_secret_shown: bool,
}

impl CardValueScrub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, number: &str, security_code: &str) {
        let digits: String = number.chars().filter(char::is_ascii_digit).collect();
        if digits.len() >= 12 && !self.numbers.iter().any(|n| n.0 == digits) {
            let last4 = &digits[digits.len() - 4..];
            self.numbers.push((
                digits.clone(),
                Matcher::Number(digits.chars().collect()),
                format!("•••• {last4}"),
            ));
        }
        let code_ok = (3..=4).contains(&security_code.len())
            && security_code.chars().all(|c| c.is_ascii_digit());
        if code_ok && !self.document_values.iter().any(|v| v.0 == security_code) {
            self.document_values.push((
                security_code.to_string(),
                Matcher::Digits(security_code.chars().collect()),
            ));
        }
    }

    pub fn add_document_secret(&mut self, secret: &str, shown: bool) {
        self.document_secret_shown |= shown;
        let forms = vec![
            secret.to_string(),
            encode_uri_component(secret),
            form_encode(secret),
        ];
        let mut seen: Vec<String> = vec![];
        for value in forms {
            if value.is_empty() || seen.contains(&value) {
                continue;
            }
            seen.push(value.clone());
            if self.document_values.iter().any(|v| v.0 == value) {
                continue;
            }
            let chars: Vec<char> = value.chars().collect();
            let m = if value.chars().all(|c| c.is_ascii_digit()) {
                Matcher::Digits(chars)
            } else if value.encode_utf16().count() < 4 {
                Matcher::Word(chars)
            } else {
                Matcher::Plain(chars)
            };
            self.document_values.push((value, m));
        }
    }

    /// The document went away: typed secrets and the security code are forgotten, card numbers stay hidden.
    pub fn end_document(&mut self) {
        self.document_values.clear();
        self.document_secret_shown = false;
    }

    pub fn document_secret_shown(&self) -> bool {
        self.document_secret_shown
    }

    pub fn active(&self) -> bool {
        !self.numbers.is_empty() || !self.document_values.is_empty()
    }

    pub fn text(&self, value: &str) -> String {
        let mut r = value.to_string();
        for (_, m, rep) in &self.numbers {
            r = m.replace(&r, rep);
        }
        for (_, m) in &self.document_values {
            r = m.replace(&r, HIDDEN_SECURITY_CODE);
        }
        r
    }

    pub fn reveals(&self, value: &str) -> bool {
        self.active() && self.text(value) != value
    }

    /// Every string value of a JSON tree (keys stay as they are, like the TS reviver).
    pub fn value(&self, v: &mut Value) {
        match v {
            Value::String(s) => *s = self.text(s),
            Value::Array(a) => a.iter_mut().for_each(|x| self.value(x)),
            Value::Object(o) => o.values_mut().for_each(|x| self.value(x)),
            _ => {}
        }
    }

    /// Scrub the text and every element string, then re-bound the serialized size.
    pub fn snapshot(&self, snap: &Snapshot) -> crate::Res<Snapshot> {
        let mut out = snap.clone();
        if !self.active() {
            return Ok(out);
        }
        out.text = self.text(&out.text);
        for e in &mut out.elements {
            self.value(e);
        }
        snapshot::bound_serialized(&mut out)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NUMBER: &str = "4242424242424242";

    fn filled() -> CardValueScrub {
        let mut s = CardValueScrub::new();
        s.add(NUMBER, "737");
        s
    }

    #[test]
    fn hides_grouped_number_and_keeps_last_four() {
        let s = filled();
        for shown in [
            NUMBER,
            "4242 4242 4242 4242",
            "4242-4242-4242-4242",
            "4242.4242.4242.4242",
        ] {
            assert_eq!(
                s.text(&format!("Card {shown} saved")),
                "Card •••• 4242 saved"
            );
        }
    }

    #[test]
    fn security_code_only_as_whole_number() {
        let s = filled();
        assert_eq!(s.text("CVC 737"), "CVC •••");
        let keep = "Order 17370, port 7370, code 1737";
        assert_eq!(s.text(keep), keep);
    }

    #[test]
    fn end_document_keeps_number_hidden() {
        let mut s = filled();
        s.end_document();
        assert_eq!(s.text(&format!("{NUMBER} 737")), "•••• 4242 737");
    }

    #[test]
    fn reveals() {
        let mut s = CardValueScrub::new();
        assert!(!s.reveals(NUMBER));
        s.add(NUMBER, "737");
        assert!(s.reveals("4242 4242 4242 4242"));
        assert!(s.reveals("737"));
        assert!(!s.reveals("Pay now"));
    }

    #[test]
    fn value_tree() {
        let s = filled();
        let mut v = json!({"a": ["x 737", {"b": NUMBER}], "n": 737});
        s.value(&mut v);
        assert_eq!(v, json!({"a": ["x •••", {"b": "•••• 4242"}], "n": 737}));
    }

    #[test]
    fn typed_password_and_encoded_forms() {
        let mut s = CardValueScrub::new();
        let p = "fixture pass+word/964301";
        s.add_document_secret(p, true);
        let url = format!("https://shop.test/verify?p={}", encode_uri_component(p));
        let out = s.text(&format!("Strength of {p} {url}"));
        assert!(!out.contains(p) && !out.contains(&encode_uri_component(p)));
        assert!(s.reveals(p));
        assert!(s.document_secret_shown());
        s.end_document();
        assert_eq!(s.text(p), p);
        assert!(!s.document_secret_shown());
    }

    #[test]
    fn form_encoded_and_numeric_secrets() {
        let mut s = CardValueScrub::new();
        s.add_document_secret("my pass!word", false);
        assert_eq!(s.text("/verify?p=my+pass%21word"), "/verify?p=•••");
        s.add_document_secret("4829", false);
        assert_eq!(
            s.text("Code 4829, order 1482903"),
            "Code •••, order 1482903"
        );
    }

    #[test]
    fn short_secret_stands_alone() {
        let mut s = CardValueScrub::new();
        s.add_document_secret("a1", false);
        assert_eq!(
            s.text("Key a1 is wrong, see a12 and ba1"),
            "Key ••• is wrong, see a12 and ba1"
        );
    }

    #[test]
    fn inactive_is_identity() {
        let s = CardValueScrub::new();
        assert!(!s.active());
        assert_eq!(s.text(NUMBER), NUMBER);
    }
}
