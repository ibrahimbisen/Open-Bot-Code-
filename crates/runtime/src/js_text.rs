//! JavaScript text semantics that differ from Rust, so ported regexes behave like the TS originals.
//!
//! - JS `\s` is not Rust `\s` (JS has U+FEFF, no U+0085). `\b` and `\d` are ASCII-only in JS.
//! - JS strings are UTF-16: lengths, `slice` and regex quantifiers count code units, not chars.
//! - A JS regex without the `u` flag and with `i` folds ASCII case only (U+017F and U+212A do not match `s`/`k`).
//!   We lower-case the haystack with `to_ascii_lowercase` and write the pattern in lower case instead.
//! - Lookbehinds must have constant width in `fancy-regex`; the one variable lookbehind in the source is done by hand.

use fancy_regex::{Regex, RegexBuilder};

/// JS `WhiteSpace` + `LineTerminator` (what `String.prototype.trim` and `\s` use).
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

pub fn js_trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_space)
}

/// UTF-16 length, like JS `string.length`.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Last `n` UTF-16 units, like `s.slice(-n)`. A cut surrogate pair becomes U+FFFD, which no pattern matches.
pub fn utf16_tail(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    let from = units.len().saturating_sub(n);
    String::from_utf16_lossy(&units[from..])
}

/// One `char` per UTF-16 unit: every astral char becomes two U+FFFD (what a non-`u` JS regex sees).
pub fn unit_view(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.len_utf16() == 2 {
            out.push('\u{FFFD}');
            out.push('\u{FFFD}');
        } else {
            out.push(c);
        }
    }
    out
}

/// Haystack for a non-`u` case-insensitive JS regex (patterns are written in lower case).
pub fn ascii_fold_view(s: &str) -> String {
    unit_view(s).to_ascii_lowercase()
}

const SPACE_CLASS: &str = r"\t\n\x{0B}\x{0C}\r \x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}";

/// Translate a JS pattern to `fancy-regex` syntax: `\s`, `\S`, `\d`, `\b`. `unicode_word` adds the `/iu` word quirk
/// (U+017F and U+212A count as word characters).
pub fn translate(pattern: &str, unicode_word: bool) -> String {
    let word = if unicode_word { r"A-Za-z0-9_\x{17f}\x{212a}" } else { "A-Za-z0-9_" };
    let boundary = format!("(?:(?<=[{word}])(?![{word}])|(?<![{word}])(?=[{word}]))");
    let mut out = String::with_capacity(pattern.len() * 2);
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push_str(&format!("[{SPACE_CLASS}]")),
            Some('S') => out.push_str(&format!("[^{SPACE_CLASS}]")),
            Some('d') => out.push_str("[0-9]"),
            Some('b') => out.push_str(&boundary),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Compile a JS regex. `fold`: JS `/i` semantics. With `unicode` (JS `/u`) the flag becomes `(?i)` (Unicode folding);
/// without it the caller must feed [`ascii_fold_view`] and the pattern is compiled case-sensitive.
pub fn js_regex(pattern: &str, unicode: bool, fold: bool) -> Regex {
    let translated = translate(pattern, unicode && fold);
    let source = if unicode && fold { format!("(?i){translated}") } else { translated };
    RegexBuilder::new(&source)
        .backtrack_limit(50_000_000)
        .build()
        .unwrap_or_else(|error| panic!("bad regex {source}: {error}"))
}

pub fn is_match(re: &Regex, text: &str) -> bool {
    re.is_match(text).unwrap_or(false)
}

/// First `n` UTF-16 units, like `s.slice(0, n)`. A cut surrogate pair becomes U+FFFD.
pub fn utf16_head(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    String::from_utf16_lossy(&units[..n.min(units.len())])
}
