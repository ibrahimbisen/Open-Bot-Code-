//! The three extensions of the app's `marked` instance (`packages/contracts/src/markdown-preview-text.ts`): `blockMath`,
//! `inlineMath` (`chat-math.ts`) and `chatTag` (`attachment-references.ts`, `chat-tag-references.ts`).
use super::re::Re;
use codebot_runtime::js_text::is_js_space;
use std::sync::OnceLock;

pub struct ChatMath {
    pub raw: String,
    pub tex: String,
}

fn re_math_block_start() -> &'static Re {
    static RE: OnceLock<Re> = OnceLock::new();
    RE.get_or_init(|| Re::new(r"(?:^|\n) {0,3}(?:\$\$|\\\[)", "u"))
}

fn re_math_start() -> &'static Re {
    static RE: OnceLock<Re> = OnceLock::new();
    RE.get_or_init(|| Re::new(r"\$|\\[([]", "u"))
}

/// `chatMathStart(source)`.
pub fn math_start(source: &str) -> Option<usize> {
    re_math_start().exec(source).map(|caps| caps.start())
}

/// `chatMathBlockStart(source)`.
pub fn math_block_start(source: &str) -> Option<usize> {
    let caps = re_math_block_start().exec(source)?;
    Some(if caps.whole().starts_with('\n') { caps.start() + 1 } else { caps.start() })
}

fn delimited(source: &str, open: &str, close: &str, display: bool) -> Option<(ChatMath, bool)> {
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    let mut at = chars.iter().position(|(byte, _)| *byte >= open.len()).unwrap_or(chars.len());
    while at < chars.len() {
        let (byte, c) = chars[at];
        if source.get(byte..).unwrap_or("").starts_with("\\\\") {
            at += 2;
            continue;
        }
        if source.get(byte..).unwrap_or("").starts_with(close) {
            let tex = source.get(open.len()..byte).unwrap_or("");
            let trimmed = codebot_runtime::js_text::js_trim(tex);
            return if trimmed.is_empty() {
                None
            } else {
                Some((ChatMath { raw: source.get(..byte + close.len()).unwrap_or(source).to_string(), tex: trimmed.to_string() }, display))
            };
        }
        if c == '\\' && close.starts_with('$') {
            at += 1;
        }
        at += 1;
    }
    None
}

/// `inlineChatMath(source)`.
pub fn inline_math(source: &str) -> Option<ChatMath> {
    for (open, close) in [("$$", "$$"), ("\\[", "\\]")] {
        if source.starts_with(open) {
            return delimited(source, open, close, true).map(|(math, _)| math);
        }
    }
    if source.starts_with("\\(") {
        return delimited(source, "\\(", "\\)", false).map(|(math, _)| math);
    }
    if !source.starts_with('$') {
        return None;
    }
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    let first = chars.get(1)?.1;
    if is_js_space(first) {
        return None;
    }
    let mut at = 1;
    while at < chars.len() {
        let (byte, c) = chars[at];
        if c == '\\' {
            at += 2;
            continue;
        }
        if c == '\n' && chars.get(at + 1).is_some_and(|(_, next)| *next == '\n') {
            return None;
        }
        if c != '$' {
            at += 1;
            continue;
        }
        let before = chars[at - 1].1;
        let after = chars.get(at + 1).map_or('\0', |(_, next)| *next);
        if is_js_space(before) || after.is_ascii_digit() {
            return None;
        }
        return Some(ChatMath { raw: source.get(..byte + 1).unwrap_or(source).to_string(), tex: source.get(1..byte).unwrap_or("").to_string() });
    }
    None
}

/// `blockChatMath(source)`.
pub fn block_math(source: &str) -> Option<ChatMath> {
    let indent = source.bytes().take(3).take_while(|byte| *byte == b' ').count();
    let rest = source.get(indent..).unwrap_or("");
    for (open, close) in [("$$", "$$"), ("\\[", "\\]")] {
        if !rest.starts_with(open) {
            continue;
        }
        let (math, _) = delimited(rest, open, close, true)?;
        let after = rest.get(math.raw.len()..).unwrap_or("");
        let skipped = after.chars().take_while(|c| *c == ' ' || *c == '\t').map(char::len_utf8).sum::<usize>();
        let tail = after.get(skipped..).unwrap_or("");
        let newlines = tail.chars().take_while(|c| *c == '\n').count();
        if newlines == 0 && !tail.is_empty() {
            return None;
        }
        return Some(ChatMath { raw: source.get(..indent + math.raw.len() + skipped + newlines).unwrap_or(source).to_string(), tex: math.tex });
    }
    None
}

fn re_attachment() -> &'static Re {
    static RE: OnceLock<Re> = OnceLock::new();
    RE.get_or_init(|| Re::new(r"^@\[([^\x5d\r\n]+)\]\(attachment:([^)\r\n]+)\)", "u"))
}

fn re_tag() -> &'static Re {
    static RE: OnceLock<Re> = OnceLock::new();
    RE.get_or_init(|| Re::new(r"@\[([^\]\r\n]+)\]\((agent|skill|mcp|quote|tab|thread)(\+uri)?:([^)\r\n]+)\)", "gu"))
}

/// `attachmentReferenceAt(value)`: `(marker, name)`.
pub fn attachment_at(value: &str) -> Option<(String, String)> {
    let caps = re_attachment().exec(value)?;
    Some((caps.whole().to_string(), caps.get(1).unwrap_or("file").to_string()))
}

fn decode_component(value: &str, encoded: bool) -> String {
    if !encoded {
        return value.to_string();
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let digits = value.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok());
            let Some(byte) = digits.filter(|_| value.is_char_boundary(at + 3)) else { return value.to_string() };
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| value.to_string())
}

/// The first `chatTagReferences(source)` entry at the start: `(end, kind, name)`.
pub fn tag_at_start(source: &str) -> Option<(usize, String, String)> {
    let first = re_tag().all(source).into_iter().next()?;
    if first.start() != 0 {
        return None;
    }
    let encoded = first.get(3).is_some();
    Some((first.end(), first.get(2)?.to_string(), decode_component(first.get(1)?, encoded)))
}

/// `expandChatTagReferences(raw)` for one non-quote marker.
pub fn expand_tag(kind: &str, name: &str) -> String {
    match kind {
        "agent" => format!("@{name}"),
        "mcp" => format!("{name} (MCP server)"),
        "skill" => format!("{name} (skill)"),
        _ => name.to_string(),
    }
}
