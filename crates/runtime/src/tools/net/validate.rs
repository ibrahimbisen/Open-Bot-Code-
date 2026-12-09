//! The zod pieces that the network tools need and zod-lite ([`super::super::zod`]) does not model: `z.url()` with an
//! http(s) protocol (and a custom error), `z.iso.datetime({ offset: true })`, `z.literal`, `.refine` and loose objects.
//! They give the same issues (path, code, English message) as zod 4.6.7; the replays compare them with recorded
//! zod output.

use crate::js_text::{js_trim, utf16_len};
use crate::tools::zod::{Code, Issue, Seg};
use serde_json::{Value, json};

/// An issue with zod's member order: `expected` / `origin` before `code`, the rest after it.
pub fn issue(
    path: &[Seg],
    code: Code,
    message: impl Into<String>,
    fields: Vec<(&'static str, Value)>,
) -> Issue {
    let (before, after): (Vec<_>, Vec<_>) = fields
        .into_iter()
        .partition(|(k, _)| matches!(*k, "expected" | "origin"));
    let mut all = before;
    all.push(("code", json!(code_name(code))));
    all.extend(after);
    Issue {
        path: path.to_vec(),
        code,
        message: message.into(),
        string_too_big: None,
        fields: all,
    }
}

fn code_name(code: Code) -> &'static str {
    match code {
        Code::InvalidType => "invalid_type",
        Code::TooSmall => "too_small",
        Code::TooBig => "too_big",
        Code::InvalidValue => "invalid_value",
        Code::InvalidFormat => "invalid_format",
        Code::InvalidUnion => "invalid_union",
        Code::UnrecognizedKeys => "unrecognized_keys",
    }
}

/// `received` in "Invalid input: expected X, received Y".
pub fn received(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

/// The invalid_type issue of a schema that expects `expected`.
pub fn invalid_type(
    path: &[Seg],
    expected: &str,
    value: Option<&Value>,
    error: Option<&str>,
) -> Issue {
    let message = error.map_or_else(
        || {
            format!(
                "Invalid input: expected {expected}, received {}",
                received(value)
            )
        },
        str::to_string,
    );
    issue(
        path,
        Code::InvalidType,
        message,
        vec![("expected", json!(expected))],
    )
}

/// `stripTabAndNewline`.
fn strip_tab_and_newline(value: &str) -> String {
    value
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

/// `z.url({ protocol: /^https?$/u, error }).max(max)` (also `.optional()` when `optional`): the URL as zod gives it
/// (trimmed, without tabs and line breaks), or `None` with the issues pushed. A missing optional value is `Some("")`
/// with nothing pushed; use [`HttpUrl::check`] with `value.is_some()` to tell.
#[derive(Debug, Clone, Copy)]
pub struct HttpUrl {
    pub max: usize,
    /// The schema's custom error: zod uses it for every issue that the URL schema itself raises.
    pub error: Option<&'static str>,
}

impl HttpUrl {
    pub fn check(
        &self,
        value: Option<&Value>,
        path: &[Seg],
        issues: &mut Vec<Issue>,
    ) -> Option<String> {
        let Some(Value::String(raw)) = value else {
            issues.push(invalid_type(path, "string", value, self.error));
            return None;
        };
        let before = issues.len();
        let format_issue = |note: Option<&str>| {
            let mut fields = vec![("format", json!("url"))];
            if let Some(note) = note {
                fields.push(("note", json!(note)));
            }
            if note == Some("Invalid protocol") {
                fields.push(("pattern", json!("^https?$")));
            }
            issue(
                path,
                Code::InvalidFormat,
                self.error.unwrap_or("Invalid URL"),
                fields,
            )
        };
        let trimmed = js_trim(raw);
        // `parseURLObject`: with the http protocol pattern and no normalize, the text must start with http:// or https://.
        let lower = trimmed.get(..8).unwrap_or(trimmed).to_ascii_lowercase();
        let value = if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            issues.push(format_issue(Some("Invalid URL format")));
            raw.clone()
        } else {
            match url::Url::parse(trimmed) {
                Err(_) => {
                    issues.push(format_issue(None));
                    raw.clone()
                }
                Ok(url) => {
                    let scheme = url.scheme();
                    if scheme != "http" && scheme != "https" {
                        issues.push(format_issue(Some("Invalid protocol")));
                    }
                    strip_tab_and_newline(trimmed)
                }
            }
        };
        let length = value.chars().count();
        if length > self.max {
            let mut too_big = issue(
                path,
                Code::TooBig,
                format!("Too big: expected string to have <={} characters", self.max),
                vec![
                    ("origin", json!("string")),
                    ("maximum", json!(self.max)),
                    ("inclusive", json!(true)),
                ],
            );
            too_big.string_too_big = Some((self.max, utf16_len(&value)));
            issues.push(too_big);
        }
        (issues.len() == before).then_some(value)
    }
}

/// `z.iso.datetime({ offset: true })`: `YYYY-MM-DDTHH:MM:SS[.fff…]` with `Z` or `±HH:MM`.
/// Returns the text, or `None` with the issue pushed.
pub fn iso_datetime(
    value: Option<&Value>,
    path: &[Seg],
    issues: &mut Vec<Issue>,
) -> Option<String> {
    let Some(Value::String(text)) = value else {
        issues.push(invalid_type(path, "string", value, None));
        return None;
    };
    if is_iso_datetime_offset(text) {
        return Some(text.clone());
    }
    issues.push(issue(
        path,
        Code::InvalidFormat,
        "Invalid ISO datetime",
        vec![
            ("format", json!("datetime")),
            ("pattern", json!(DATETIME_SOURCE)),
        ],
    ));
    None
}

const DATETIME_SOURCE: &str = "^(?:(?:\\d\\d[2468][048]|\\d\\d[13579][26]|\\d\\d0[48]|[02468][048]00|[13579][26]00)-02-29|\\d{4}-(?:(?:0[13578]|1[02])-(?:0[1-9]|[12]\\d|3[01])|(?:0[469]|11)-(?:0[1-9]|[12]\\d|30)|(?:02)-(?:0[1-9]|1\\d|2[0-8])))T(?:(?:[01]\\d|2[0-3]):[0-5]\\d:[0-5]\\d(?:\\.\\d+)?(?:Z|([+-](?:[01]\\d|2[0-3]):[0-5]\\d)))$";

fn digits(s: &[u8]) -> bool {
    s.iter().all(u8::is_ascii_digit)
}

fn num(s: &[u8]) -> u32 {
    s.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0'))
}

/// The date part of zod's `dateSource` (leap years by the digit rules of the regex).
fn date_ok(d: &[u8]) -> bool {
    if d.len() != 10
        || d[4] != b'-'
        || d[7] != b'-'
        || !digits(&d[..4])
        || !digits(&d[5..7])
        || !digits(&d[8..])
    {
        return false;
    }
    let (year, month, day) = (&d[..4], num(&d[5..7]), num(&d[8..]));
    if month == 2 && day == 29 {
        let y = num(year);
        return (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
    }
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28,
        _ => return false,
    };
    (1..=last).contains(&day)
}

/// zod 4.6.7 `datetime({ offset: true })`: time `HH:MM:SS` (seconds are required) with an optional `.fraction`; offset `Z`
/// or `±HH:MM`.
pub fn is_iso_datetime_offset(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() < 20 || !date_ok(&b[..10]) || b[10] != b'T' {
        return false;
    }
    let t = &b[11..];
    let two = |s: &[u8], max: u32| s.len() >= 2 && digits(&s[..2]) && num(&s[..2]) <= max;
    if !(two(t, 23)
        && t[2] == b':'
        && two(&t[3..], 59)
        && t.get(5) == Some(&b':')
        && two(&t[6..], 59))
    {
        return false;
    }
    let mut rest = &t[8..];
    if rest.first() == Some(&b'.') {
        let frac = rest[1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if frac == 0 {
            return false;
        }
        rest = &rest[1 + frac..];
    }
    match rest {
        b"Z" => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => two(&[*h1, *h2], 23) && two(&[*m1, *m2], 59),
        _ => false,
    }
}

/// The JSON of a list of issues (`ZodError.message`).
pub fn issues_json(issues: &[Issue]) -> String {
    crate::tools::zod::error_message(issues)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_datetimes_with_an_offset() {
        for ok in [
            "2026-01-02T03:04:05Z",
            "2026-01-02T03:04:05.123456Z",
            "2026-01-02T03:04:05+05:30",
            "2024-02-29T00:00:00Z",
            "2000-02-29T00:00:00-01:00",
        ] {
            assert!(is_iso_datetime_offset(ok), "{ok}");
        }
        for bad in [
            "2026-01-02",
            "2026-01-02T03:04",
            "2026-01-02T03:04Z",
            "2026-01-02 03:04:05Z",
            "2026-13-02T03:04:05Z",
            "2026-02-29T00:00:00Z",
            "1900-02-29T00:00:00Z",
            "2026-01-02T24:00:00Z",
            "2026-01-02T03:04:05.Z",
            "2026-01-02T03:04:05+0530",
            "2026-01-02T03:04:05z",
        ] {
            assert!(!is_iso_datetime_offset(bad), "{bad}");
        }
    }
}
