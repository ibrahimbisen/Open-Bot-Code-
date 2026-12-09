//! Port of `whatsapp-render.ts`: Markdown from an answer turned into WhatsApp text.
use codebot_messaging::chunks::{FENCE, chunk_markdown};
use codebot_messaging::js::{is_js_space, js_trim, js_trim_start};

/// `WHATSAPP_TEXT_LIMIT`.
pub const WHATSAPP_TEXT_LIMIT: usize = 4_000;

/// Marker that `inlineText` puts around bold text so that the italic pass does not see it (``).
const BOLD_MARK: &str = "\u{E00F}";

/// `whatsAppChunks`.
pub fn whatsapp_chunks(markdown: &str) -> Vec<String> {
    chunk_markdown(markdown, WHATSAPP_TEXT_LIMIT)
        .iter()
        .map(|chunk| whatsapp_text(chunk))
        .collect()
}

/// `whatsAppText`.
pub fn whatsapp_text(markdown: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_fence = false;
    for line in markdown.split('\n') {
        if js_trim_start(line).starts_with(FENCE) {
            in_fence = !in_fence;
            out.push(FENCE.to_string());
            continue;
        }
        out.push(if in_fence { line.to_string() } else { inline_line(line) });
    }
    out.join("\n")
}

/// `inlineLine`.
fn inline_line(line: &str) -> String {
    let heading = heading_body(line);
    let body = heading.unwrap_or(line);
    let mut converted = String::new();
    for part in split_code_spans(body) {
        if part.len() > 1 && part.starts_with('`') && part.ends_with('`') {
            converted.push_str(&part);
        } else {
            converted.push_str(&inline_text(&part));
        }
    }
    let bulleted = bullet(&converted);
    if heading.is_some() {
        format!("*{}*", js_trim(&bulleted))
    } else {
        bulleted
    }
}

/// The capture of `/^\s{0,3}#{1,6}\s+(.*)$/u`, or `None` when the line is not a heading.
fn heading_body(line: &str) -> Option<&str> {
    let rest = js_trim_start(line);
    let indent = &line[..line.len() - rest.len()];
    if indent.chars().count() > 3 {
        return None;
    }
    let hashes = rest.bytes().take_while(|byte| *byte == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &rest[hashes..];
    if !after.chars().next().is_some_and(is_js_space) {
        return None;
    }
    let body = js_trim_start(after);
    if body.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    Some(body)
}

/// The `s.replace(/^(\s*)[*+]\s+/u, "$1\u{2022} ")` step of `inlineLine`.
fn bullet(converted: &str) -> String {
    let rest = js_trim_start(converted);
    let indent = &converted[..converted.len() - rest.len()];
    if !matches!(rest.chars().next(), Some('*' | '+')) {
        return converted.to_string();
    }
    let after_marker = &rest[1..];
    if !after_marker.starts_with(is_js_space) {
        return converted.to_string();
    }
    format!("{indent}\u{2022} {}", js_trim_start(after_marker))
}

/// `body.split(/(`[^`]+`)/u)`: the parts in order, with code spans as their own parts.
fn split_code_spans(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut parts = Vec::new();
    let mut text_start = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '`'
            && let Some(close) = (i + 1..chars.len()).find(|&j| chars[j] == '`')
            && close > i + 1
        {
            parts.push(chars[text_start..i].iter().collect());
            parts.push(chars[i..=close].iter().collect());
            i = close + 1;
            text_start = i;
            continue;
        }
        i += 1;
    }
    parts.push(chars[text_start..].iter().collect());
    parts
}

/// `inlineText`.
fn inline_text(text: &str) -> String {
    let linked = replace_links(text);
    let bold = replace_lazy_pairs(&linked, &["**", "__"], BOLD_MARK, BOLD_MARK);
    let italic = replace_italics(&bold);
    let struck = replace_lazy_pairs(&italic, &["~~"], "~", "~");
    struck.replace(BOLD_MARK, "*")
}

/// `.replace(/!?\[([^\]]+)\]\((\S+?)\)/gu, ...)`, with `label === url ? url : "label (url)"`.
fn replace_links(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        match link_at(&chars, i) {
            Some((label, url, end)) => {
                if label == url {
                    out.push_str(&url);
                } else {
                    out.push_str(&format!("{label} ({url})"));
                }
                i = end;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

/// One match of the link pattern at `start`: the label, the URL, and the index just after the match.
fn link_at(chars: &[char], start: usize) -> Option<(String, String, usize)> {
    let n = chars.len();
    let open = if chars.get(start) == Some(&'!') { start + 1 } else { start };
    if chars.get(open) != Some(&'[') {
        return None;
    }
    let close = (open + 1..n).find(|&j| chars[j] == ']')?;
    if close == open + 1 {
        return None;
    }
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let url_start = close + 2;
    let first = *chars.get(url_start)?;
    if is_js_space(first) {
        return None;
    }
    // `\S+?` followed by `)`: the shortest run of non-space characters that is followed by `)`.
    let mut q = url_start + 1;
    loop {
        if q < n && chars[q] == ')' {
            let label: String = chars[open + 1..close].iter().collect();
            let url: String = chars[url_start..q].iter().collect();
            return Some((label, url, q + 1));
        }
        if q >= n || is_js_space(chars[q]) {
            return None;
        }
        q += 1;
    }
}

/// `replace(/A(.+?)A|B(.+?)B/gu, prefix + content + suffix)` for each delimiter pair `A`, `B` (given in
/// `delims`, each two characters long). `.` does not match line terminators.
fn replace_lazy_pairs(text: &str, delims: &[&str], prefix: &str, suffix: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = String::new();
    let mut i = 0usize;
    'scan: while i < n {
        for delim in delims {
            let d: Vec<char> = delim.chars().collect();
            if i + 1 < n && chars[i] == d[0] && chars[i + 1] == d[1]
                && let Some(content_end) = lazy_close(&chars, i + 2, &d)
            {
                out.push_str(prefix);
                out.extend(&chars[i + 2..content_end]);
                out.push_str(suffix);
                i = content_end + 2;
                continue 'scan;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// The end of the content of `(.+?)` followed by the two-character `d`, starting at `start`. `None` when there
/// is no such close.
fn lazy_close(chars: &[char], start: usize, d: &[char]) -> Option<usize> {
    let n = chars.len();
    if start >= n || is_line_terminator(chars[start]) {
        return None;
    }
    let mut p = start + 1;
    loop {
        if p + 1 < n && chars[p] == d[0] && chars[p + 1] == d[1] {
            return Some(p);
        }
        if p >= n || is_line_terminator(chars[p]) {
            return None;
        }
        p += 1;
    }
}

/// `.replace(/(^|[^\w*])\*(?!\s)([^*\n]+?)\*(?!\w)/gu, "$1_$2_")`.
fn replace_italics(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = String::new();
    let mut i = 0usize;
    while i < n {
        let found = if i == 0 && chars[0] == '*' {
            italic_close(&chars, 0).map(|span| (String::new(), span))
        } else if chars[i] != '*' && !is_word(chars[i]) && chars.get(i + 1) == Some(&'*') {
            italic_close(&chars, i + 1).map(|span| (chars[i].to_string(), span))
        } else {
            None
        };
        match found {
            Some((prefix, (content_start, content_end, end))) => {
                out.push_str(&prefix);
                out.push('_');
                out.extend(&chars[content_start..content_end]);
                out.push('_');
                i = end;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

/// The part of the italic pattern after the prefix, for the star at `star`: `(content_start, content_end, end)`.
fn italic_close(chars: &[char], star: usize) -> Option<(usize, usize, usize)> {
    let n = chars.len();
    let start = star + 1;
    let first = *chars.get(start)?;
    if is_js_space(first) || first == '*' || first == '\n' {
        return None;
    }
    let mut end = start;
    while end < n && chars[end] != '*' && chars[end] != '\n' {
        end += 1;
    }
    if chars.get(end) != Some(&'*') {
        return None;
    }
    if chars.get(end + 1).is_some_and(|next| is_word(*next)) {
        return None;
    }
    Some((start, end, end + 1))
}

/// `\w` without the `i` flag: ASCII letters, digits and `_`.
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The characters that `.` does not match.
fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_is_four_thousand() {
        assert_eq!(WHATSAPP_TEXT_LIMIT, 4000);
    }

    #[test]
    fn fenced_code_is_kept_raw_and_fence_is_unindented() {
        assert_eq!(whatsapp_text("```ts\n**not bold**\n```"), "```\n**not bold**\n```");
        assert_eq!(whatsapp_text("  ```\nx\n  ```"), "```\nx\n```");
        assert_eq!(whatsapp_text("a\n```\n**x**\n```\n**y**"), "a\n```\n**x**\n```\n*y*");
    }

    #[test]
    fn headings_become_bold() {
        assert_eq!(whatsapp_text("## Hello *world*"), "*Hello _world_*");
        assert_eq!(whatsapp_text("#   Title   "), "*Title*");
        assert_eq!(whatsapp_text("#   "), "**");
        assert_eq!(whatsapp_text("# **Big**"), "**Big**");
        assert_eq!(whatsapp_text("# * x"), "*\u{2022} x*");
    }

    #[test]
    fn not_headings() {
        assert_eq!(whatsapp_text("####### seven"), "####### seven");
        assert_eq!(whatsapp_text("#Title"), "#Title");
        assert_eq!(whatsapp_text("    # x"), "    # x");
        // A carriage return inside the heading text stops the heading pattern from matching.
        assert_eq!(whatsapp_text("# Title\r"), "# Title\r");
    }

    #[test]
    fn bullets_become_dots() {
        assert_eq!(whatsapp_text("* item\n  + nested"), "\u{2022} item\n  \u{2022} nested");
        assert_eq!(whatsapp_text("* "), "\u{2022} ");
        assert_eq!(whatsapp_text("- dash"), "- dash");
        assert_eq!(whatsapp_text("* *x*"), "\u{2022} _x_");
    }

    #[test]
    fn italics_and_bold() {
        assert_eq!(whatsapp_text("*bold*"), "_bold_");
        assert_eq!(whatsapp_text("*a* and *b*"), "_a_ and _b_");
        assert_eq!(whatsapp_text("(*x*)"), "(_x_)");
        assert_eq!(whatsapp_text("foo*bar*"), "foo*bar*");
        assert_eq!(whatsapp_text("*a*b"), "*a*b");
        assert_eq!(whatsapp_text("* a *"), "\u{2022} a *");
        assert_eq!(whatsapp_text("**bold**"), "*bold*");
        assert_eq!(whatsapp_text("__bold__"), "*bold*");
        assert_eq!(whatsapp_text("**a *b* c**"), "*a _b_ c*");
        assert_eq!(whatsapp_text("**a"), "**a");
    }

    #[test]
    fn strikethrough() {
        assert_eq!(whatsapp_text("~~gone~~"), "~gone~");
    }

    #[test]
    fn links() {
        assert_eq!(whatsapp_text("[site](https://x.com)"), "site (https://x.com)");
        assert_eq!(whatsapp_text("[https://x.com](https://x.com)"), "https://x.com");
        assert_eq!(whatsapp_text("![img](a.png)"), "img (a.png)");
        assert_eq!(whatsapp_text("[a](b c)"), "[a](b c)");
        assert_eq!(whatsapp_text("[a]()"), "[a]()");
        assert_eq!(whatsapp_text("[a](b)c)"), "a (b)c)");
        assert_eq!(whatsapp_text("[x [y](z)"), "x [y (z)");
    }

    #[test]
    fn inline_code_is_left_alone() {
        assert_eq!(whatsapp_text("use `**x**` here"), "use `**x**` here");
        assert_eq!(whatsapp_text("a `b` c `d`"), "a `b` c `d`");
        assert_eq!(whatsapp_text("a ` b"), "a ` b");
        assert_eq!(whatsapp_text("`[a](b)`"), "`[a](b)`");
    }

    #[test]
    fn chunks_convert_each_part() {
        assert_eq!(whatsapp_chunks("# Title\n\n**bold**"), vec!["*Title*\n\n*bold*".to_string()]);
    }

    #[test]
    fn chunks_split_long_text_at_the_limit() {
        // Plain lines of 100 characters: 39 lines fit in 3938 units, the 40th would make 4039.
        let line = "x".repeat(100);
        let text = vec![line; 60].join("\n");
        let chunks = whatsapp_chunks(&text);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len(), 3938);
        assert_eq!(chunks[1].len(), 2120);
    }
}
