//! Owner: VOICE-B. The JavaScript string rules that live voice depends on: `\s` and `trim()` (with U+FEFF, without
//! U+0085), `.` of a `u` regular expression (no line terminators), UTF-16 lengths of `slice`, UTF-8 lengths of
//! `Buffer.byteLength`, and `speechTextFromMarkdown` of `packages/contracts/src/speech-text.ts`.
use regex::Regex;
use std::sync::LazyLock;

/// The class of JavaScript's `\s` (WhiteSpace and LineTerminator), for regular expressions.
pub const JS_SPACE: &str = r"[\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";
/// JavaScript's `\S`.
const JS_NOT_SPACE: &str = r"[^\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";

/// A character of JavaScript's `\s`.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// A line terminator (what `.` does not match).
fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `text.trim()`.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// `text.replace(/\s+/gu, " ").trim()` (`oneLine` of live-voice.ts).
pub fn one_line(text: &str) -> String {
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("{JS_SPACE}+")).expect("valid"));
    js_trim(&SPACES.replace_all(text, " ")).to_owned()
}

/// `text.slice(0, limit)`: the first `limit` UTF-16 units. A pair that the limit would split is left out (JavaScript
/// keeps its lone first half, which a Rust string cannot hold).
pub fn utf16_prefix(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        units += c.len_utf16();
        if units > limit {
            return &text[..index];
        }
    }
    text
}

/// `Array.from(text).slice(0, limit).join("")`: the first `limit` code points.
pub fn code_point_prefix(text: &str, limit: usize) -> &str {
    text.char_indices().nth(limit).map_or(text, |(index, _)| &text[..index])
}

/// `[\p{L}\p{N}]` for one character.
fn letter_or_number(c: char) -> bool {
    static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}]$").expect("valid"));
    let mut buffer = [0; 4];
    CLASS.is_match(c.encode_utf8(&mut buffer))
}

const SENTENCE_END: [char; 7] = ['.', '!', '?', '…', '。', '！', '？'];

/// `speechTextFromMarkdown(markdown)`: the sentences of a Markdown answer, as a voice says them.
pub fn speech_text_from_markdown(markdown: &str) -> String {
    static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)```.*?(?:```|\z)").expect("valid"));
    static TILDES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)~~~.*?(?:~~~|\z)").expect("valid"));
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>\n]+>").expect("valid"));
    static IMAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!\[[^\]]*\]\([^)]*\)").expect("valid"));
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\([^)]*\)").expect("valid"));
    static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"https?://{JS_NOT_SPACE}+")).expect("valid"));
    static TABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^{JS_SPACE}*\|")).expect("valid"));
    static LEAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"^{s}*(?:>{s}*)*(?:(?:#{{1,6}}|[-*+•◦▪‣⁃]|[0-9]+[.)]){s}+(?:\[[ xX]\]{s}+)?)?",
            s = JS_SPACE
        ))
        .expect("valid")
    });
    static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`]*)`").expect("valid"));
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("{JS_SPACE}+")).expect("valid"));

    let text = FENCE.replace_all(markdown, "\n");
    let text = TILDES.replace_all(&text, "\n");
    let text = TAG.replace_all(&text, " ");
    let text = IMAGE.replace_all(&text, " ");
    let text = LINK.replace_all(&text, "$1");
    let text = URL.replace_all(&text, " ");
    let mut sentences = Vec::new();
    for raw in text.split('\n') {
        if TABLE.is_match(raw) {
            continue;
        }
        let line = LEAD.replacen(raw, 1, "");
        let line = CODE.replace_all(&line, "$1");
        let line = drop_mention_marks(&line);
        let line = strong_marks(&line);
        let line = emphasis_marks(&line);
        let line = SPACES.replace_all(&line, " ");
        let line = js_trim(&line);
        if !line.chars().any(letter_or_number) {
            continue;
        }
        let last = line.chars().last();
        let ends = last.is_some_and(|c| SENTENCE_END.contains(&c) || matches!(c, ':' | ';' | ','));
        sentences.push(if ends { line.to_owned() } else { format!("{line}.") });
    }
    sentences.join(" ")
}

/// `.replace(/(^|[\s(])@(?=[\p{L}\p{N}])/gu, "$1")`.
fn drop_mention_marks(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    for (index, &c) in chars.iter().enumerate() {
        let mention = c == '@'
            && chars.get(index + 1).is_some_and(|&next| letter_or_number(next))
            && (index == 0 || is_js_space(chars[index - 1]) || chars[index - 1] == '(');
        if !mention {
            out.push(c);
        }
    }
    out
}

/// `.replace(/(\*\*|__|~~)(.+?)\1/gu, "$2")`, with the order of a backtracking engine.
fn strong_marks(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut index = 0;
    'scan: while index < chars.len() {
        for mark in [['*', '*'], ['_', '_'], ['~', '~']] {
            if chars[index..].starts_with(&mark) {
                let body = index + 2;
                // `.+?`: the shortest body of one or more characters on the line, then the same mark.
                let mut end = body + 1;
                while end <= chars.len() && !chars[body..end].iter().any(|&c| is_line_terminator(c)) {
                    if chars[end..].starts_with(&mark) {
                        out.extend(&chars[body..end]);
                        index = end + 2;
                        continue 'scan;
                    }
                    end += 1;
                }
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

/// `.replace(/(^|[^\p{L}\p{N}])[*_](\S(?:.*?\S)?)[*_](?=$|[^\p{L}\p{N}])/gu, "$1$2")`, with the order of a
/// backtracking engine (the optional group is greedy, its `.*?` lazy).
fn emphasis_marks(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let is_mark = |at: usize| chars.get(at).is_some_and(|&c| c == '*' || c == '_');
    let not_space = |at: usize| chars.get(at).is_some_and(|&c| !is_js_space(c));
    let after_ok = |at: usize| at >= chars.len() || !letter_or_number(chars[at]);
    // The end (exclusive) of the body when a match starts with its mark at `mark`.
    let body_end = |mark: usize| -> Option<usize> {
        let first = mark + 1;
        if !is_mark(mark) || !not_space(first) {
            return None;
        }
        // With the group: `.*?` then `\S`, the shortest first.
        let mut last = first + 1;
        while last < chars.len() {
            if not_space(last) && is_mark(last + 1) && after_ok(last + 2) {
                return Some(last + 1);
            }
            if is_line_terminator(chars[last]) {
                break;
            }
            last += 1;
        }
        // Without the group.
        (is_mark(first + 1) && after_ok(first + 2)).then_some(first + 1)
    };
    let mut out = String::with_capacity(line.len());
    let mut index = 0;
    while index < chars.len() {
        // `^` first (empty), then one character that is not a letter or a number.
        let lead = if index == 0 { body_end(0).map(|end| (0, end)) } else { None }.or_else(|| {
            (!letter_or_number(chars[index])).then(|| body_end(index + 1).map(|end| (index + 1, end))).flatten()
        });
        match lead {
            Some((mark, end)) => {
                out.extend(&chars[index..mark]);
                out.extend(&chars[mark + 1..end]);
                index = end + 1;
            }
            None => {
                out.push(chars[index]);
                index += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_follow_javascript() {
        assert_eq!(utf16_prefix("a😀b", 2), "a");
        assert_eq!(utf16_prefix("a😀b", 3), "a😀");
        assert_eq!(code_point_prefix("a😀b", 2), "a😀");
        assert_eq!(js_trim("\u{FEFF} x \u{85}"), "x \u{85}");
        assert_eq!(one_line(" a \n\t b\u{3000}"), "a b");
    }
}
