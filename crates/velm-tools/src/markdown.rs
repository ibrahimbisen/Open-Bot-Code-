//! A small Markdown dialect for Velm's rich text (`vellum_doc::StyledText`), so an agent can read and write
//! formatting.
//!
//! Inline: `**bold**`, `*italic*` or `_italic_`, `~~strike~~`, `<u>underline</u>`, `[text](url)`, and `\` before any
//! of `\ * _ ~ [ ] ( ) # - + . < >` for the character itself. Text colour has no Markdown form: it is read as plain
//! text and kept only by tools that do not rewrite the text.
//!
//! ⚠ **Lines are written as what Velm draws.** `StyledText` can carry headings and lists (`BlockStyle`), but Velm's
//! painter draws none of them on either front end (`vellum-project/src/runs.rs`: "the engine models none of it"), and
//! its Miro import flattens lists for the same reason. A list stored that way would lose its bullets on the board. So
//! `# Title` is written as a bold line, `- item` (`*`, `+`; two spaces per level of indent) as `• item`, `- [ ] item`
//! and `- [x] item` as `☐ item` and `☑ item`, and `1. item` stays as typed. Reading gives back what is on the board;
//! block styles that are there anyway (from another client) are read as their Markdown.
//!
//! [`to_markdown`] writes what [`parse`] reads back to the same text (tested as a round trip).

use vellum_doc::{ListKind, SpanStyle, StyledText, TextSpan};

const ESCAPABLE: &[char] = &['\\', '*', '_', '~', '[', ']', '(', ')', '#', '-', '+', '.', '<', '>'];

/// What a line opens with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marker {
    Heading,
    Bullet,
    Check(bool),
    None,
}

/// Markdown to styled text.
pub fn parse(markdown: &str) -> StyledText {
    let normalised = markdown.replace("\r\n", "\n").replace('\r', "\n");
    let mut spans: Vec<TextSpan> = Vec::new();
    for (index, line) in normalised.split('\n').enumerate() {
        if index > 0 {
            spans.push(TextSpan::plain("\n"));
        }
        let (marker, indent, rest) = marker_of(line);
        match marker {
            Marker::Heading => inline(rest, &SpanStyle { bold: true, ..SpanStyle::default() }, &mut spans),
            Marker::Bullet => {
                spans.push(TextSpan::plain(format!("{indent}• ")));
                inline(rest, &SpanStyle::default(), &mut spans);
            }
            Marker::Check(checked) => {
                spans.push(TextSpan::plain(format!("{indent}{} ", if checked { '☑' } else { '☐' })));
                inline(rest, &SpanStyle::default(), &mut spans);
            }
            Marker::None => inline(line, &SpanStyle::default(), &mut spans),
        }
    }
    StyledText::from_spans(spans)
}

/// The marker a line opens with, its indent, and the rest of the line.
fn marker_of(line: &str) -> (Marker, &str, &str) {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    let (indent, body) = line.split_at(spaces);
    let hashes = body.len() - body.trim_start_matches('#').len();
    if spaces == 0 && (1..=6).contains(&hashes) && body[hashes..].starts_with(' ') {
        return (Marker::Heading, indent, &body[hashes + 1..]);
    }
    for marker in ["- ", "* ", "+ "] {
        if let Some(after) = body.strip_prefix(marker) {
            for (check, checked) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
                if let Some(text) = after.strip_prefix(check) {
                    return (Marker::Check(checked), indent, text);
                }
            }
            return (Marker::Bullet, indent, after);
        }
    }
    (Marker::None, indent, line)
}

fn at(chars: &[char], i: usize, marker: &str) -> bool {
    (i..).zip(marker.chars()).all(|(k, m)| chars.get(k) == Some(&m))
}

/// Whether `marker` occurs again, unescaped, from `from` on.
fn closes_later(chars: &[char], from: usize, marker: &str) -> bool {
    let mut i = from;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if at(chars, i, marker) {
            return true;
        }
        i += 1;
    }
    false
}

fn word(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric())
}

fn inline(line: &str, base: &SpanStyle, out: &mut Vec<TextSpan>) {
    let chars: Vec<char> = line.chars().collect();
    let mut style = base.clone();
    let mut text = String::new();
    let flush = |text: &mut String, style: &SpanStyle, out: &mut Vec<TextSpan>| {
        if !text.is_empty() {
            out.push(TextSpan::new(std::mem::take(text), style.clone()));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && chars.get(i + 1).is_some_and(|n| ESCAPABLE.contains(n)) {
            text.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if at(&chars, i, "**") && (style.bold || closes_later(&chars, i + 2, "**")) {
            flush(&mut text, &style, out);
            style.bold = !style.bold;
            i += 2;
            continue;
        }
        if at(&chars, i, "~~") && (style.strikethrough || closes_later(&chars, i + 2, "~~")) {
            flush(&mut text, &style, out);
            style.strikethrough = !style.strikethrough;
            i += 2;
            continue;
        }
        if at(&chars, i, "<u>") && !style.underline && closes_later(&chars, i + 3, "</u>") {
            flush(&mut text, &style, out);
            style.underline = true;
            i += 3;
            continue;
        }
        if at(&chars, i, "</u>") && style.underline {
            flush(&mut text, &style, out);
            style.underline = false;
            i += 4;
            continue;
        }
        if c == '*' && (style.italic || closes_later(&chars, i + 1, "*")) {
            flush(&mut text, &style, out);
            style.italic = !style.italic;
            i += 1;
            continue;
        }
        // `_` only at a word boundary, so snake_case stays text.
        if c == '_' {
            let opening = !style.italic && !word(i.checked_sub(1).and_then(|p| chars.get(p))) && closes_later(&chars, i + 1, "_");
            let closing = style.italic && !word(chars.get(i + 1));
            if opening || closing {
                flush(&mut text, &style, out);
                style.italic = !style.italic;
                i += 1;
                continue;
            }
        }
        if c == '['
            && let Some((inner, url, next)) = link_at(&chars, i)
        {
            flush(&mut text, &style, out);
            let linked = SpanStyle { link: Some(url), ..style.clone() };
            inline(&inner, &linked, out);
            i = next;
            continue;
        }
        text.push(c);
        i += 1;
    }
    flush(&mut text, &style, out);
}

/// `[inner](url)` starting at `open`: the inner text, the URL and the index after `)`.
fn link_at(chars: &[char], open: usize) -> Option<(String, String, usize)> {
    let mut i = open + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            ']' => break,
            '[' => return None,
            _ => i += 1,
        }
    }
    let close = i;
    if chars.get(close) != Some(&']') || chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let start = close + 2;
    let end = (start..chars.len()).find(|k| chars[*k] == ')')?;
    let url: String = chars[start..end].iter().collect();
    if url.trim().is_empty() || url.contains(' ') {
        return None;
    }
    Some((chars[open + 1..close].iter().collect(), url, end + 1))
}

/// Whether the text carries anything [`to_markdown`] would mark up.
pub fn is_formatted(text: &StyledText) -> bool {
    text.has_block_structure() || text.spans().iter().any(|span| !span.style.is_plain())
}

/// Styled text to the dialect [`parse`] reads.
pub fn to_markdown(text: &StyledText) -> String {
    // Spans to lines of (text, style) runs.
    let mut lines: Vec<Vec<(String, SpanStyle)>> = vec![Vec::new()];
    for span in text.spans() {
        for (k, piece) in span.text.split('\n').enumerate() {
            if k > 0 {
                lines.push(Vec::new());
            }
            if !piece.is_empty()
                && let Some(line) = lines.last_mut()
            {
                line.push((piece.to_owned(), span.style.clone()));
            }
        }
    }
    let mut out = String::new();
    for (index, runs) in lines.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let block = text.block(index);
        let indent = "  ".repeat(usize::from(block.indent));
        match (block.heading, block.list) {
            (Some(level), _) => {
                out.push_str(&"#".repeat(usize::from(level.clamp(1, 6))));
                out.push(' ');
            }
            (None, Some(ListKind::Bulleted)) => out.push_str(&format!("{indent}- ")),
            (None, Some(ListKind::Numbered)) => out.push_str(&format!("{indent}1. ")),
            (None, Some(ListKind::Checklist)) => {
                out.push_str(&format!("{indent}- [{}] ", if block.checked { "x" } else { " " }));
            }
            (None, None) => {}
        }
        let plain_block = block.heading.is_none() && block.list.is_none();
        for (k, (piece, style)) in runs.iter().enumerate() {
            let mut escaped = escape(piece);
            if k == 0 && plain_block {
                escaped = escape_line_start(&escaped);
            }
            out.push_str(&wrap(&escaped, style));
        }
    }
    out
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let special = match c {
            '\\' | '*' | '~' | '[' | ']' => true,
            '_' => true,
            '<' => at(&chars, i, "<u>") || at(&chars, i, "</u>"),
            _ => false,
        };
        if special {
            out.push('\\');
        }
        out.push(*c);
    }
    out
}

/// A line that [`parse`] would turn into a heading, bullet or checkbox gets its marker character escaped.
fn escape_line_start(line: &str) -> String {
    let (marker, indent, _) = marker_of(line);
    if marker == Marker::None {
        return line.to_owned();
    }
    format!("{indent}\\{}", &line[indent.len()..])
}

fn wrap(text: &str, style: &SpanStyle) -> String {
    let mut open = String::new();
    let mut close = String::new();
    if style.bold {
        open.push_str("**");
        close.insert_str(0, "**");
    }
    if style.italic {
        open.push('*');
        close.insert(0, '*');
    }
    if style.strikethrough {
        open.push_str("~~");
        close.insert_str(0, "~~");
    }
    if style.underline {
        open.push_str("<u>");
        close.insert_str(0, "</u>");
    }
    let body = format!("{open}{text}{close}");
    match &style.link {
        Some(url) => format!("[{body}]({})", url.replace(' ', "%20").replace(')', "%29")),
        None => body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vellum_doc::BlockStyle;

    fn span(text: &str, f: impl FnOnce(&mut SpanStyle)) -> TextSpan {
        let mut style = SpanStyle::default();
        f(&mut style);
        TextSpan::new(text, style)
    }

    #[test]
    fn inline_markup_parses() {
        let text = parse("a **b** *c* _d_ ~~e~~ <u>f</u> [g](https://x.y/z) snake_case 2*3");
        let expected = StyledText::from_spans([
            TextSpan::plain("a "),
            span("b", |s| s.bold = true),
            TextSpan::plain(" "),
            span("c", |s| s.italic = true),
            TextSpan::plain(" "),
            span("d", |s| s.italic = true),
            TextSpan::plain(" "),
            span("e", |s| s.strikethrough = true),
            TextSpan::plain(" "),
            span("f", |s| s.underline = true),
            TextSpan::plain(" "),
            span("g", |s| s.link = Some("https://x.y/z".into())),
            TextSpan::plain(" snake_case 2*3"),
        ]);
        assert_eq!(text, expected);
    }

    #[test]
    fn lines_are_written_as_velm_draws_them() {
        let text = parse("# Title\n- one\n  - two\n1. first\n- [x] done\n- [ ] todo\nplain");
        assert_eq!(text.to_plain(), "Title\n• one\n  • two\n1. first\n☑ done\n☐ todo\nplain");
        assert!(!text.has_block_structure(), "Velm draws no block styles, so none are written");
        assert!(text.spans()[0].style.bold, "a heading is a bold line");
        assert_eq!(to_markdown(&text), "**Title**\n• one\n  • two\n1. first\n☑ done\n☐ todo\nplain");
    }

    #[test]
    fn block_styles_from_another_client_read_as_markdown() {
        let text = StyledText::plain("Heading\nitem\nsub\nnum\ncheck").with_blocks([
            BlockStyle::heading(2),
            BlockStyle::list(ListKind::Bulleted),
            BlockStyle { indent: 1, ..BlockStyle::list(ListKind::Bulleted) },
            BlockStyle::list(ListKind::Numbered),
            BlockStyle { checked: true, ..BlockStyle::list(ListKind::Checklist) },
        ]);
        let markdown = to_markdown(&text);
        assert_eq!(markdown, "## Heading\n- item\n  - sub\n1. num\n- [x] check");
        assert_eq!(parse(&markdown).to_plain(), "Heading\n• item\n  • sub\n1. num\n☑ check");
    }

    #[test]
    fn plain_text_survives_as_text() {
        for plain in ["no markup at all", "", "a * b", "C:\\path", "price [USD]", "x_y_z", "1.5 apples"] {
            assert_eq!(parse(plain).to_plain(), plain, "{plain}");
        }
    }

    #[test]
    fn writing_and_reading_back_is_exact() {
        let samples = vec![
            StyledText::plain("plain * text with _ marks ~ and [brackets] and \\ slash"),
            StyledText::from_spans([
                span("bold", |s| s.bold = true),
                span("both", |s| {
                    s.bold = true;
                    s.italic = true;
                }),
                TextSpan::plain(" and "),
                span("link", |s| s.link = Some("https://example.com/a(b)".into())),
                span(" under", |s| s.underline = true),
                span("struck", |s| s.strikethrough = true),
            ]),
            StyledText::plain("# not a heading\n- not a list\n* nor this\n1. not numbered\n  - indented\n• kept"),
        ];
        for sample in samples {
            let markdown = to_markdown(&sample);
            let back = parse(&markdown);
            // A URL's `)` is written escaped, which is the same link.
            let back_plain: Vec<_> = back.spans().iter().map(|s| s.text.clone()).collect();
            let sample_plain: Vec<_> = sample.spans().iter().map(|s| s.text.clone()).collect();
            assert_eq!(back_plain, sample_plain, "{markdown}");
            assert_eq!(back.blocks(), sample.blocks(), "{markdown}");
            for (a, b) in back.spans().iter().zip(sample.spans()) {
                assert_eq!(a.style.bold, b.style.bold, "{markdown}");
                assert_eq!(a.style.italic, b.style.italic, "{markdown}");
                assert_eq!(a.style.underline, b.style.underline, "{markdown}");
                assert_eq!(a.style.strikethrough, b.style.strikethrough, "{markdown}");
                assert_eq!(a.style.link.is_some(), b.style.link.is_some(), "{markdown}");
            }
        }
    }
}
