use crate::js::is_js_space;
use serde_json::{Value, json};

pub const LINE_LIMIT: usize = 14;
pub const TEXT_LIMIT: usize = 160;
const MAX_SOURCE_CHARS: usize = 200_000;
const HIDDEN: [&str; 7] = ["script", "style", "template", "head", "title", "svg", "noscript"];
const BLOCKS: [&str; 16] =
    ["p", "div", "section", "article", "blockquote", "pre", "ul", "ol", "li", "table", "tr", "br", "hr", "body", "main", "label"];
const NAMED: [(&str, u16); 6] =
    [("amp", b'&' as u16), ("lt", b'<' as u16), ("gt", b'>' as u16), ("quot", b'"' as u16), ("apos", b'\'' as u16), ("nbsp", b' ' as u16)];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: &'static str,
    pub text: String,
}

impl Line {
    pub fn json(&self) -> Value {
        json!({ "kind": self.kind, "text": self.text })
    }
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text_of(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn index_of(haystack: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(haystack.len()));
    }
    if from >= haystack.len() {
        return None;
    }
    haystack[from..].windows(needle.len()).position(|window| window == needle).map(|at| at + from)
}

fn letter(unit: u16) -> bool {
    matches!(unit, 0x41..=0x5a | 0x61..=0x7a | 0x017f | 0x212a)
}

fn word(unit: u16) -> bool {
    letter(unit) || matches!(unit, 0x30..=0x39 | 0x5f)
}

fn space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(is_js_space)
}

fn body_of(text: &[u16]) -> &[u16] {
    let pattern = units("<body");
    let open = (0..text.len().saturating_sub(4)).find(|at| {
        text[*at..].len() >= 5
            && text[*at] == u16::from(b'<')
            && text[at + 1..at + 5].iter().zip(&pattern[1..]).all(|(unit, want)| {
                *unit == *want || (*unit < 0x80 && (*unit as u8).to_ascii_lowercase() == *want as u8)
            })
            && text.get(at + 5).is_none_or(|next| !word(*next))
    });
    let end = open.and_then(|open| index_of(text, &[u16::from(b'>')], open));
    let start = end.map_or(0, |end| end + 1);
    &text[start..text.len().min(start + MAX_SOURCE_CHARS)]
}

fn tag_end(source: &[u16], from: usize) -> usize {
    let mut quote: Option<u16> = None;
    for (at, unit) in source.iter().enumerate().skip(from) {
        match quote {
            Some(open) => {
                if *unit == open {
                    quote = None;
                }
            }
            None if *unit == u16::from(b'>') => return at + 1,
            None if *unit == u16::from(b'"') || *unit == u16::from(b'\'') => quote = Some(*unit),
            None => {}
        }
    }
    source.len()
}

enum Token {
    Text(Vec<u16>),
    Tag { open: bool, name: String },
}

fn tag_name(source: &[u16], from: usize) -> Option<(String, usize)> {
    if !source.get(from).is_some_and(|unit| letter(*unit)) {
        return None;
    }
    let mut end = from + 1;
    while source.get(end).is_some_and(|unit| letter(*unit) || matches!(unit, 0x30..=0x39)) {
        end += 1;
    }
    Some((text_of(&source[from..end]).to_lowercase(), end))
}

fn tokens_of(source: &[u16]) -> Vec<Token> {
    let lower = units(&text_of(source).to_lowercase());
    let comment_open = units("<!--");
    let comment_close = units("-->");
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < source.len() {
        let open = index_of(source, &[u16::from(b'<')], at);
        let next = open.unwrap_or(source.len());
        if next > at {
            tokens.push(Token::Text(source[at..next].to_vec()));
        }
        let Some(open) = open else { return tokens };
        if source[open..].starts_with(&comment_open) {
            let Some(end) = index_of(source, &comment_close, open + 4) else { return tokens };
            at = end + 3;
            continue;
        }
        let closing = source.get(open + 1) == Some(&u16::from(b'/'));
        let Some((tag, after)) = tag_name(source, open + if closing { 2 } else { 1 }) else {
            tokens.push(Token::Text(vec![u16::from(b'<')]));
            at = open + 1;
            continue;
        };
        at = tag_end(source, after);
        if !closing && HIDDEN.contains(&tag.as_str()) {
            let Some(end) = index_of(&lower, &units(&format!("</{tag}")), at) else { return tokens };
            at = tag_end(source, end);
        } else {
            tokens.push(Token::Tag { open: !closing, name: tag });
        }
    }
    tokens
}

fn run_of(text: &[u16], from: usize, hex: bool, most: usize) -> usize {
    text[from..]
        .iter()
        .take_while(|unit| if hex { **unit < 0x80 && (**unit as u8).is_ascii_hexdigit() } else { matches!(**unit, 0x30..=0x39) })
        .count()
        .min(most + 1)
}

fn entity_at(text: &[u16], at: usize) -> Option<(usize, Vec<u16>)> {
    let semicolon = u16::from(b';');
    let rest = &text[at + 1..];
    if rest.first() == Some(&u16::from(b'#')) {
        let hex = matches!(rest.get(1), Some(0x78 | 0x58));
        if hex {
            let count = run_of(text, at + 3, true, 6);
            if (1..=6).contains(&count) && text.get(at + 3 + count) == Some(&semicolon) {
                let digits = text_of(&text[at + 3..at + 3 + count]);
                return Some((3 + count + 1, numeric(u32::from_str_radix(&digits, 16).ok(), &text[at..at + 4 + count])));
            }
        }
        let count = run_of(text, at + 2, false, 7);
        if (1..=7).contains(&count) && text.get(at + 2 + count) == Some(&semicolon) {
            let digits = text_of(&text[at + 2..at + 2 + count]);
            return Some((2 + count + 1, numeric(digits.parse().ok(), &text[at..at + 3 + count])));
        }
        return None;
    }
    for (name, value) in NAMED {
        let length = name.len();
        let Some(candidate) = text.get(at + 1..at + 1 + length) else { continue };
        let matched = candidate.iter().zip(name.bytes()).all(|(unit, want)| *unit < 0x80 && (*unit as u8).to_ascii_lowercase() == want);
        if matched && text.get(at + 1 + length) == Some(&semicolon) {
            return Some((length + 2, vec![value]));
        }
    }
    None
}

fn numeric(code: Option<u32>, matched: &[u16]) -> Vec<u16> {
    match code {
        Some(code) if code > 0 && code <= 0x10ffff => {
            if code <= 0xffff {
                vec![code as u16]
            } else {
                let value = code - 0x10000;
                vec![0xd800 + (value >> 10) as u16, 0xdc00 + (value & 0x3ff) as u16]
            }
        }
        _ => matched.to_vec(),
    }
}

fn decode_entities(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at] == u16::from(b'&')
            && let Some((length, value)) = entity_at(text, at)
        {
            out.extend(value);
            at += length;
            continue;
        }
        out.push(text[at]);
        at += 1;
    }
    out
}

fn collapse(text: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    let mut in_space = false;
    for unit in text {
        if space(*unit) {
            if !in_space {
                out.push(u16::from(b' '));
            }
            in_space = true;
        } else {
            out.push(*unit);
            in_space = false;
        }
    }
    let start = out.iter().position(|unit| !space(*unit)).unwrap_or(out.len());
    let end = out.iter().rposition(|unit| !space(*unit)).map_or(start, |at| at + 1);
    out[start..end.max(start)].to_vec()
}

fn shorten(text: Vec<u16>) -> Vec<u16> {
    if text.len() <= TEXT_LIMIT {
        return text;
    }
    let mut cut = text[..TEXT_LIMIT - 1].to_vec();
    if cut.last().is_some_and(|unit| (0xd800..=0xdbff).contains(unit)) {
        cut.pop();
    }
    cut.push(0x2026);
    cut
}

pub fn live_doc_excerpt(text: &str) -> Vec<Line> {
    let all = units(text);
    let mut lines: Vec<Line> = Vec::new();
    let mut kind = "text";
    let mut line: Vec<u16> = Vec::new();
    let end_line = |line: &mut Vec<u16>, kind: &'static str, lines: &mut Vec<Line>| {
        let words = collapse(&decode_entities(line));
        line.clear();
        if !words.is_empty() {
            lines.push(Line { kind, text: text_of(&shorten(words)) });
        }
    };
    for token in tokens_of(body_of(&all)) {
        if lines.len() >= LINE_LIMIT {
            return lines;
        }
        match token {
            Token::Text(text) => line.extend(text),
            Token::Tag { open, name } => {
                if is_heading(&name) {
                    end_line(&mut line, kind, &mut lines);
                    kind = if open { "heading" } else { "text" };
                } else if name == "li" {
                    end_line(&mut line, kind, &mut lines);
                    kind = if open { "item" } else { "text" };
                } else if name == "td" || name == "th" {
                    line.push(u16::from(b' '));
                } else if BLOCKS.contains(&name.as_str()) {
                    end_line(&mut line, kind, &mut lines);
                }
            }
        }
    }
    end_line(&mut line, kind, &mut lines);
    lines.truncate(LINE_LIMIT);
    lines
}

fn is_heading(tag: &str) -> bool {
    let bytes = tag.as_bytes();
    bytes.len() == 2 && bytes[0] == b'h' && (b'1'..=b'6').contains(&bytes[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &[Line]) -> Vec<(&str, &str)> {
        lines.iter().map(|line| (line.kind, line.text.as_str())).collect()
    }

    #[test]
    fn excerpts_match_the_typescript_ones() {
        let fixture: Vec<(String, Vec<serde_json::Value>)> =
            serde_json::from_str(include_str!("../../tests/fixtures/live-doc-excerpts.json")).unwrap();
        assert!(fixture.len() > 30);
        for (input, expected) in fixture {
            let lines: Vec<serde_json::Value> = live_doc_excerpt(&input).iter().map(Line::json).collect();
            assert_eq!(lines, expected, "{}", input.chars().take(200).collect::<String>());
        }
    }

    #[test]
    fn headings_items_and_blocks_become_lines() {
        let html = "<html><head><title>T</title></head><BODY class=\"a>b\"><h1>Plan &amp; goals</h1><p>One&nbsp;two   three</p><ul><li>First</li><li>Second &#x41;&#66;</li></ul><table><tr><td>a</td><td>b</td></tr></table><script>x<y</script><!-- note --><p>End</p></body></html>";
        assert_eq!(
            texts(&live_doc_excerpt(html)),
            [("text", "b\">"), ("heading", "Plan & goals"), ("text", "One two three"), ("item", "First"), ("item", "Second AB"), ("text", "a b"), ("text", "End")]
        );
    }

    #[test]
    fn long_lines_are_shortened_and_lines_are_limited() {
        let long = format!("<p>{}</p>", "x".repeat(200));
        let line = &live_doc_excerpt(&long)[0];
        assert_eq!(line.text.encode_utf16().count(), TEXT_LIMIT);
        assert!(line.text.ends_with('\u{2026}'));
        let many: String = (0..30).map(|index| format!("<p>{index}</p>")).collect();
        assert_eq!(live_doc_excerpt(&many).len(), LINE_LIMIT);
    }

    #[test]
    fn bad_entities_and_tags_stay_text() {
        assert_eq!(texts(&live_doc_excerpt("a &#0; &#x1234567; &bogus; < b")), [("text", "a &#0; &#x1234567; &bogus; < b")]);
        assert_eq!(texts(&live_doc_excerpt("<bodyx>a")), [("text", "a")]);
        assert!(live_doc_excerpt("<style>a{}").is_empty());
    }
}
