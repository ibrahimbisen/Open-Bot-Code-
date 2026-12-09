//! Telegram text: Markdown to the HTML subset Telegram takes (`telegram-render.ts`).
//!
//! The TypeScript used regexes with look-behind. The same patterns run here in `fancy-regex`, with `\w`,
//! `\s`, `.` and `\b` written out the way JavaScript defines them (ASCII word, the JS white-space list,
//! no line terminators).
use crate::chunks::{FENCE, chunk_markdown};
use crate::js::js_trim_start;
use crate::rx::{DOT, WS, build, replace_all, split_keeping};
use fancy_regex::Regex;
use std::sync::LazyLock;

const TELEGRAM_CHUNK_CHARACTERS: usize = 3_800;
const PLACEHOLDER: char = '\u{E002}';
const WORD_JOINER: char = '\u{2060}';

static LINK: LazyLock<Regex> =
    LazyLock::new(|| build(&format!(r"\[([^\]]+)\]\((https?://[^){WS}]+)\)")));
static MENTION_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| build(r"(?<![A-Za-z0-9_@])@([0-9]{5,20})(?![A-Za-z0-9_])"));
static BOLD: LazyLock<Regex> =
    LazyLock::new(|| build(&format!(r"\*\*({DOT}+?)\*\*|__({DOT}+?)__")));
static ITALIC_STAR: LazyLock<Regex> = LazyLock::new(|| {
    build(&format!(
        r"(?<![A-Za-z0-9_*])\*(?![{WS}])({DOT}+?)(?<![{WS}])\*(?![A-Za-z0-9_*])"
    ))
});
static ITALIC_UNDERSCORE: LazyLock<Regex> = LazyLock::new(|| {
    build(&format!(
        r"(?<![\p{{L}}\p{{N}}\p{{M}}_])_(?![{WS}])({DOT}+?)(?<![{WS}])_(?![\p{{L}}\p{{N}}\p{{M}}_])"
    ))
});
static STRIKE: LazyLock<Regex> = LazyLock::new(|| build(&format!(r"~~({DOT}+?)~~")));
static CODE_SPLIT: LazyLock<Regex> = LazyLock::new(|| build(r"(`[^`]+`)"));
static PLACEHOLDER_RE: LazyLock<Regex> = LazyLock::new(|| build("\u{E002}([0-9]+)\u{E002}"));
static INERT: LazyLock<Regex> = LazyLock::new(|| build(r"@(?=[A-Za-z0-9_])"));
static HEADING: LazyLock<Regex> = LazyLock::new(|| build(&format!(r"^#{{1,6}}[{WS}]+({DOT}*)$")));
static BULLET: LazyLock<Regex> =
    LazyLock::new(|| build(&format!(r"^([{WS}]*)[-*+][{WS}]+({DOT}*)$")));
static QUOTE: LazyLock<Regex> = LazyLock::new(|| build(&format!(r"^>[{WS}]?({DOT}*)$")));
static CODE_LANGUAGE: LazyLock<Regex> =
    LazyLock::new(|| build(&format!(r"^[{WS}]*```([A-Za-z0-9_+#.-]+)[{WS}]*$")));
static MENTION_TEST: LazyLock<Regex> = LazyLock::new(|| {
    build(
        r"(?<![A-Za-z0-9_@])@(?:[0-9]{5,20}(?![A-Za-z0-9_])|[A-Za-z][A-Za-z0-9_]{4,31}(?![A-Za-z0-9_]))",
    )
});
static MENTION_STRIP: LazyLock<Regex> =
    LazyLock::new(|| build(&format!(r"`[^`]+`|\[[^\]]+\]\(https?://[^){WS}]+\)")));

pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Puts a word joiner after every `@` that starts a name, so Telegram does not make a mention of it.
fn inert_mentions(text: &str) -> String {
    replace_all(&INERT, text, |_| format!("@{WORD_JOINER}"))
}

pub fn telegram_plain_text(markdown: &str) -> String {
    inert_mentions(markdown)
}

pub fn telegram_chunks(markdown: &str) -> Vec<String> {
    chunk_markdown(markdown, TELEGRAM_CHUNK_CHARACTERS)
}

/// `true` when the text (outside code and links) mentions a user, which Telegram would notify.
pub fn has_telegram_mention(markdown: &str) -> bool {
    let mut fence = false;
    for line in markdown.split('\n') {
        if js_trim_start(line).starts_with(FENCE) {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let stripped = replace_all(&MENTION_STRIP, line, |_| String::new());
        if MENTION_TEST.is_match(&stripped).unwrap_or(false) {
            return true;
        }
    }
    false
}

fn code_language(fence_line: &str) -> String {
    CODE_LANGUAGE
        .captures(fence_line)
        .ok()
        .flatten()
        .map(|c| c[1].to_string())
        .unwrap_or_default()
}

fn pre_html(lines: &[String], language: &str) -> String {
    let code = lines.join("\n");
    if language.is_empty() {
        format!("<pre>{code}</pre>")
    } else {
        format!("<pre><code class=\"language-{language}\">{code}</code></pre>")
    }
}

type NameOf<'a> = Option<&'a dyn Fn(&str) -> String>;

/// Markdown to Telegram HTML. `mention_name` turns the id of `@12345` into a name for a user link; without it
/// every `@` stays inert.
pub fn telegram_html(markdown: &str, mention_name: NameOf<'_>) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut fence: Option<Vec<String>> = None;
    let mut language = String::new();
    let mut quote: Vec<String> = Vec::new();
    let flush_quote = |out: &mut Vec<String>, quote: &mut Vec<String>| {
        if !quote.is_empty() {
            out.push(format!("<blockquote>{}</blockquote>", quote.join("\n")));
        }
        quote.clear();
    };
    for line in markdown.split('\n') {
        if js_trim_start(line).starts_with(FENCE) {
            if let Some(lines) = fence.take() {
                out.push(pre_html(&lines, &language));
            } else {
                flush_quote(&mut out, &mut quote);
                fence = Some(Vec::new());
                language = code_language(line);
            }
            continue;
        }
        if let Some(lines) = fence.as_mut() {
            lines.push(escape_html(line));
            continue;
        }
        if let Some(caps) = QUOTE.captures(line).ok().flatten() {
            quote.push(inline_html(&caps[1], mention_name));
            continue;
        }
        flush_quote(&mut out, &mut quote);
        out.push(block_html(line, mention_name));
    }
    flush_quote(&mut out, &mut quote);
    if let Some(lines) = fence {
        out.push(pre_html(&lines, &language));
    }
    out.join("\n")
}

fn block_html(line: &str, mention_name: NameOf<'_>) -> String {
    if let Some(caps) = HEADING.captures(line).ok().flatten() {
        return format!("<b>{}</b>", inline_html(&caps[1], mention_name));
    }
    if let Some(caps) = BULLET.captures(line).ok().flatten() {
        return format!(
            "{}\u{2022} {}",
            &caps[1],
            inline_html(&caps[2], mention_name)
        );
    }
    inline_html(line, mention_name)
}

fn inline_html(line: &str, mention_name: NameOf<'_>) -> String {
    split_keeping(&CODE_SPLIT, line)
        .iter()
        .map(|part| {
            let count = part.chars().count();
            if count > 2 && part.starts_with('`') && part.ends_with('`') {
                let inner: String = part.chars().skip(1).take(count - 2).collect();
                return format!("<code>{}</code>", escape_html(&inner));
            }
            let mut links: Vec<String> = Vec::new();
            let text = replace_all(&LINK, part, |caps| {
                links.push(format!(
                    "<a href=\"{}\">{}</a>",
                    escape_html(&caps[2]).replace('"', "&quot;"),
                    escape_html(&inert_mentions(&caps[1]))
                ));
                format!("{PLACEHOLDER}{}{PLACEHOLDER}", links.len() - 1)
            });
            let mentioned = match mention_name {
                Some(name_of) => replace_all(&MENTION_NUMBER, &text, |caps| {
                    let user_id = &caps[1];
                    links.push(format!(
                        "<a href=\"tg://user?id={user_id}\">{}</a>",
                        escape_html(&name_of(user_id))
                    ));
                    format!("{PLACEHOLDER}{}{PLACEHOLDER}", links.len() - 1)
                }),
                None => inert_mentions(&text),
            };
            let styled = escape_html(&mentioned);
            let styled = replace_all(&BOLD, &styled, |caps| {
                format!(
                    "<b>{}</b>",
                    caps.get(1)
                        .or_else(|| caps.get(2))
                        .map_or("", |m| m.as_str())
                )
            });
            let styled = replace_all(&ITALIC_STAR, &styled, |caps| format!("<i>{}</i>", &caps[1]));
            let styled = replace_all(&ITALIC_UNDERSCORE, &styled, |caps| {
                format!("<i>{}</i>", &caps[1])
            });
            let styled = replace_all(&STRIKE, &styled, |caps| format!("<s>{}</s>", &caps[1]));
            let nested = nested_style_tags(&styled);
            // Both kinds of link (markdown and mention) sit between two private-use characters until now.
            replace_all(&PLACEHOLDER_RE, &nested, |caps| {
                caps[1]
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| links.get(n))
                    .cloned()
                    .unwrap_or_default()
            })
        })
        .collect()
}

/// Makes the `<b>`, `<i>` and `<s>` tags nest the way Telegram wants: a closing tag closes the tags opened
/// after its own first, and reopens them. Empty style tags go.
fn nested_style_tags(html: &str) -> String {
    let mut open: Vec<char> = Vec::new();
    let mut out = String::with_capacity(html.len());
    let bytes: Vec<char> = html.chars().collect();
    let mut index = 0usize;
    while index < bytes.len() {
        let (closing, name, width) = match style_tag_at(&bytes, index) {
            Some(tag) => tag,
            None => {
                out.push(bytes[index]);
                index += 1;
                continue;
            }
        };
        let tag: String = bytes[index..index + width].iter().collect();
        index += width;
        if !closing {
            open.push(name);
            out.push_str(&tag);
            continue;
        }
        let Some(position) = open.iter().rposition(|&n| n == name) else {
            out.push_str(&tag);
            continue;
        };
        let inner: Vec<char> = open.split_off(position).into_iter().skip(1).collect();
        open.extend(inner.iter().copied());
        for n in inner.iter().rev() {
            out.push_str(&format!("</{n}>"));
        }
        out.push_str(&tag);
        for n in &inner {
            out.push_str(&format!("<{n}>"));
        }
    }
    let mut nested = out;
    loop {
        let before = nested.clone();
        for name in ['b', 'i', 's'] {
            nested = nested.replace(&format!("<{name}></{name}>"), "");
        }
        if before == nested {
            return nested;
        }
    }
}

/// `<b>`, `</b>`, `<i>`, `</i>`, `<s>`, `</s>` at a position: (closing, name, length in chars).
fn style_tag_at(chars: &[char], index: usize) -> Option<(bool, char, usize)> {
    if chars.get(index) != Some(&'<') {
        return None;
    }
    let (closing, offset) = if chars.get(index + 1) == Some(&'/') {
        (true, 2)
    } else {
        (false, 1)
    };
    let name = *chars.get(index + offset)?;
    if !matches!(name, 'b' | 'i' | 's') || chars.get(index + offset + 1) != Some(&'>') {
        return None;
    }
    Some((closing, name, offset + 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_and_code() {
        assert_eq!(
            telegram_html("**bold** and *it* and `x<y`", None),
            "<b>bold</b> and <i>it</i> and <code>x&lt;y</code>"
        );
        assert_eq!(
            telegram_html("# Title\n- one\n> quoted", None),
            "<b>Title</b>\n\u{2022} one\n<blockquote>quoted</blockquote>"
        );
    }

    #[test]
    fn fenced_code_keeps_text() {
        assert_eq!(
            telegram_html("```rs\na < b\n```", None),
            "<pre><code class=\"language-rs\">a &lt; b</code></pre>"
        );
    }

    #[test]
    fn links_and_mentions() {
        let name = |id: &str| format!("User{id}");
        assert_eq!(
            telegram_html("[site](https://a.b/c?d=1&e=2) @12345 @bob12", Some(&name)),
            "<a href=\"https://a.b/c?d=1&amp;e=2\">site</a> <a href=\"tg://user?id=12345\">User12345</a> @bob12"
        );
        assert_eq!(telegram_html("hi @bob12", None), "hi @\u{2060}bob12");
        assert!(has_telegram_mention("hello @12345"));
        assert!(!has_telegram_mention(
            "hello `@12345` [x](https://a.b/@12345)"
        ));
        assert!(!has_telegram_mention("```\n@12345\n```"));
    }

    #[test]
    fn mismatched_tags_nest() {
        assert_eq!(
            nested_style_tags("<b>a<i>b</b>c</i>"),
            "<b>a<i>b</i></b><i>c</i>"
        );
    }
}
