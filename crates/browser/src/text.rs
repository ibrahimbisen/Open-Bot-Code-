//! JavaScript string semantics that differ from Rust: lengths and slices count UTF-16 units,
//! and `\s` has its own whitespace set.

pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{b}'
            | '\u{c}'
            | '\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    ) || ('\u{2000}'..='\u{200a}').contains(&c)
}

/// `s.replace(/\s+/g, ' ').trim()`
pub fn collapse(s: &str) -> String {
    let mut out = String::new();
    let mut pending = false;
    for c in s.chars() {
        if is_js_space(c) {
            pending = true;
        } else {
            if pending && !out.is_empty() {
                out.push(' ');
            }
            pending = false;
            out.push(c);
        }
    }
    out
}

pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `s.slice(0, n)` with n in UTF-16 units. A split surrogate pair is kept as U+FFFD, like JSON would show it.
pub fn slice16(s: &str, n: usize) -> String {
    let mut units = 0;
    let mut out = String::new();
    for c in s.chars() {
        let l = c.len_utf16();
        if units + l > n {
            if units < n {
                out.push('\u{fffd}');
            }
            break;
        }
        units += l;
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collapse_matches_js() {
        assert_eq!(collapse("  a \n\t b\u{a0}c  "), "a b c");
        assert_eq!(collapse(""), "");
    }
    #[test]
    fn slice_counts_utf16() {
        assert_eq!(slice16("ab😀cd", 3), "ab\u{fffd}");
        assert_eq!(slice16("ab😀cd", 4), "ab😀");
        assert_eq!(utf16_len("😀"), 2);
    }
}
