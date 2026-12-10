//! Lines of JSON that a JavaScript peer wrote with `JSON.stringify` (the TypeScript main process, a Node CLI such as
//! Claude Code or an ACP agent) or a Python peer with `json.dumps`, read the way `JSON.parse` reads them.
//!
//! A JS string can hold a lone UTF-16 surrogate: text cut inside an emoji with `.slice` keeps one half of it.
//! `JSON.stringify` writes that half as the escape `\udXXX` (ES2019 well-formed `JSON.stringify`; `json.dumps` does the
//! same for a Python string that holds one), and `JSON.parse` reads it back. serde_json refuses it ("lone leading
//! surrogate in hex escape"), so a strict reader would drop the whole line. Here a refused line is read again with
//! U+FFFD in place of each lone surrogate escape: the nearest Rust string to that JS string (`String::from_utf16_lossy`
//! gives the same, and so does a UTF-8 write of the JS string, for example `node:sqlite` storing it). Bytes that are not
//! UTF-8 become U+FFFD too, as a Node `utf8` stream decodes them.
//!
//! A line that is still not JSON can name the request it belonged to: [`leading_id`] reads the id at the start of the
//! line, where the TS side writes it, so the answer can carry it and the caller does not wait for its time limit.
//!
//! The same rules as `codebot_db::line_json` and `codebot_browser::line_json` (REV-BD), which came first; this crate
//! depends on serde_json only, so every reader can share it.
use serde_json::Value;

/// The JSON value of one line. A line that serde_json refuses is read again with every lone surrogate escape (and every
/// byte that is not UTF-8) as U+FFFD; when that fails too, the error of the first read is returned.
pub fn parse_value(line: &[u8]) -> Result<Value, serde_json::Error> {
    match serde_json::from_slice::<Value>(line) {
        Ok(value) => Ok(value),
        Err(first) => {
            let text = String::from_utf8_lossy(line);
            let fixed = replace_lone_surrogates(&text);
            let changed = fixed.is_some() || matches!(text, std::borrow::Cow::Owned(_));
            if changed && let Ok(value) = serde_json::from_str::<Value>(fixed.as_deref().unwrap_or(&text)) {
                return Ok(value);
            }
            Err(first)
        }
    }
}

/// One line of input as text, without its line ending (`\n` or `\r\n`): bytes that are not UTF-8 become U+FFFD, as a
/// Node `utf8` stream decodes them, so a reader does not stop at them.
pub fn line_text(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    String::from_utf8_lossy(bytes)
}

fn hex4(bytes: &[u8], at: usize) -> Option<u32> {
    let digits = bytes.get(at..at + 4)?;
    let mut unit = 0;
    for &b in digits {
        unit = unit * 16 + (b as char).to_digit(16)?;
    }
    Some(unit)
}

/// `line` with every `\uD800`..`\uDFFF` escape that is not half of an escaped surrogate pair replaced by `\uFFFD`.
/// `None` when the line has no lone surrogate escape. Escapes are skipped as a whole, so an escaped backslash followed by
/// `ud83d` (`\\ud83d`) is text and stays.
pub fn replace_lone_surrogates(line: &str) -> Option<String> {
    let bytes = line.as_bytes();
    let mut out = String::new();
    let (mut at, mut copied) = (0, 0);
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        if bytes.get(at + 1) != Some(&b'u') {
            at += 2;
            continue;
        }
        let Some(unit) = hex4(bytes, at + 2) else {
            at += 2;
            continue;
        };
        let lone = match unit {
            0xD800..=0xDBFF => {
                let low = bytes.get(at + 6) == Some(&b'\\')
                    && bytes.get(at + 7) == Some(&b'u')
                    && hex4(bytes, at + 8).is_some_and(|next| (0xDC00..=0xDFFF).contains(&next));
                if low {
                    at += 12;
                    continue;
                }
                true
            }
            0xDC00..=0xDFFF => true,
            _ => false,
        };
        if lone {
            // `at` is on a `\` (ASCII), so both slice ends are on char boundaries.
            out.push_str(&line[copied..at]);
            out.push_str("\\uFFFD");
            copied = at + 6;
        }
        at += 6;
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&line[copied..]);
    Some(out)
}

fn skip_space(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n')).unwrap_or(bytes.len());
    &bytes[start..]
}

/// The request id at the start of a line that is not JSON (or the first bytes of a line that was too long):
/// `{"id":` and then a whole number or a string without escapes, ended by `,`, `}` or white space. Only the first key
/// counts, where `JSON.stringify({ id, method, params })` writes it, so an `id` inside `params` is never taken for it.
pub fn leading_id(line: &[u8]) -> Option<Value> {
    let rest = skip_space(line).strip_prefix(b"{")?;
    let rest = skip_space(rest).strip_prefix(b"\"id\"")?;
    let rest = skip_space(skip_space(rest).strip_prefix(b":")?);
    let ends = |after: &[u8]| after.first().is_some_and(|b| matches!(b, b',' | b'}' | b' ' | b'\t' | b'\r' | b'\n'));
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 {
        if !ends(&rest[digits..]) {
            return None;
        }
        return std::str::from_utf8(&rest[..digits]).ok()?.parse::<u64>().ok().map(Value::from);
    }
    let body = rest.strip_prefix(b"\"")?;
    let end = body.iter().position(|b| *b == b'"' || *b == b'\\')?;
    if body[end] != b'"' || !ends(&body[end + 1..]) {
        return None;
    }
    std::str::from_utf8(&body[..end]).ok().map(Value::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lone_surrogates_become_the_replacement_character() {
        // What V8 writes for `JSON.stringify({ id: 7, params: { name: "Cut emoji 🎉".slice(0, 11) } })`.
        let line = br#"{"id":7,"params":{"name":"Cut emoji \ud83c"}}"#;
        assert_eq!(parse_value(line).unwrap(), json!({"id": 7, "params": {"name": "Cut emoji \u{FFFD}"}}));
        // A lone low half, a lone high half before a real (unescaped) emoji, two high halves in a row, upper-case hex,
        // one at the end of a string, and one as an object key.
        assert_eq!(parse_value(br#"{"a":"\udc00x"}"#).unwrap(), json!({"a": "\u{FFFD}x"}));
        assert_eq!(parse_value("{\"a\":\"\\ud83d😀\"}".as_bytes()).unwrap(), json!({"a": "\u{FFFD}😀"}));
        assert_eq!(parse_value(br#"{"a":"\ud83d\ud83d\ude00"}"#).unwrap(), json!({"a": "\u{FFFD}😀"}));
        assert_eq!(parse_value(br#"{"a":"x\uDBFF"}"#).unwrap(), json!({"a": "x\u{FFFD}"}));
        assert_eq!(parse_value(br#"{"\udfff":1}"#).unwrap(), json!({"\u{FFFD}": 1}));
        // A low half before a high half is two lone halves, not a pair.
        assert_eq!(parse_value(br#"{"a":"\ude00\ud83d"}"#).unwrap(), json!({"a": "\u{FFFD}\u{FFFD}"}));
    }

    #[test]
    fn pairs_escaped_backslashes_and_other_escapes_are_kept() {
        assert_eq!(replace_lone_surrogates(r#"{"a":"\ud83c\udf89"}"#), None);
        assert_eq!(parse_value(br#"{"a":"\ud83c\udf89"}"#).unwrap(), json!({"a": "🎉"}));
        // `\\ud83d` is a backslash followed by the text "ud83d", not an escape; `\\\ud83d` is a backslash and a lone half.
        assert_eq!(replace_lone_surrogates(r#"{"a":"\\ud83d"}"#), None);
        assert_eq!(parse_value(br#"{"a":"\\\ud83d"}"#).unwrap(), json!({"a": "\\\u{FFFD}"}));
        assert_eq!(parse_value(r#"{"a":"\\ud83d \n é \u00e9"}"#.as_bytes()).unwrap(), json!({"a": "\\ud83d \n é é"}));
        // Text around a fixed escape is copied unchanged (multi-byte characters included).
        assert_eq!(replace_lone_surrogates(r#"{"a":"é\ud800ü"}"#).as_deref(), Some(r#"{"a":"é\uFFFDü"}"#));
        // A short or broken `\u` escape is left for serde_json to refuse.
        assert!(parse_value(br#"{"a":"\ud83"}"#).is_err());
        assert!(parse_value(br#"{"a":"\uZZZZ"}"#).is_err());
    }

    #[test]
    fn bytes_that_are_not_utf8_become_the_replacement_character() {
        assert_eq!(parse_value(b"{\"a\":\"x\xffy\"}").unwrap(), json!({"a": "x\u{FFFD}y"}));
        // A line that is broken for another reason keeps the first error.
        let error = parse_value(b"{\"a\":\"\xff\"").unwrap_err();
        assert!(error.is_eof() || error.is_syntax(), "{error}");
    }

    #[test]
    fn line_text_drops_the_ending_and_replaces_bad_bytes() {
        assert_eq!(line_text(b"{\"a\":1}\n"), "{\"a\":1}");
        assert_eq!(line_text(b"{\"a\":1}\r\n"), "{\"a\":1}");
        assert_eq!(line_text(b"x\xffy"), "x\u{FFFD}y");
        assert_eq!(line_text(b"\r"), "");
        assert_eq!(line_text(b""), "");
    }

    #[test]
    fn the_leading_id_of_a_broken_line() {
        assert_eq!(leading_id(br#"{"id":12,"method":"x","params":{"#), Some(json!(12)));
        assert_eq!(leading_id(br#"  { "id" : 3 }"#), Some(json!(3)));
        assert_eq!(leading_id(br#"{"id":"a-1","method":"#), Some(json!("a-1")));
        // Only the first key: an id inside params, a later id, or a cut number are not taken.
        assert_eq!(leading_id(br#"{"method":"x","params":{"id":5},"id":7"#), None);
        assert_eq!(leading_id(br#"{"id":12"#), None);
        assert_eq!(leading_id(br#"{"id":1.5,"#), None);
        assert_eq!(leading_id(br#"{"id":-3,"#), None);
        assert_eq!(leading_id(br#"{"id":"a\"b","#), None);
        assert_eq!(leading_id(br#"{"id":"abc"#), None);
        assert_eq!(leading_id(br#"{"id":99999999999999999999999,"#), None);
        assert_eq!(leading_id(b"not json"), None);
        assert_eq!(leading_id(b""), None);
    }
}
