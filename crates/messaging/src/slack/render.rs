//! Markdown to Slack mrkdwn (`slack-render.ts`).
use crate::chunks::{FENCE, chunk_markdown};
use crate::js::js_trim_start;
use crate::rx::{DOT, WS, build, replace_all, split_keeping};
use fancy_regex::Regex;
use std::sync::LazyLock;

const SLACK_CHUNK_CHARACTERS: usize = 3_900;
const BOLD_MARK: char = '\u{E001}';

static QUOTE: LazyLock<Regex> = LazyLock::new(|| build(&format!(r"^ {{0,3}}&gt; ?({DOT}*)$")));
static HEADING: LazyLock<Regex> = LazyLock::new(|| build(&format!(r"^#{{1,6}}[{WS}]+({DOT}*)$")));
static BULLET: LazyLock<Regex> =
    LazyLock::new(|| build(&format!(r"^([{WS}]*)[-*+][{WS}]+({DOT}*)$")));
static CODE_SPLIT: LazyLock<Regex> = LazyLock::new(|| build(r"(`[^`]*`)"));
static BOLD: LazyLock<Regex> =
    LazyLock::new(|| build(&format!(r"\*\*({DOT}+?)\*\*|__({DOT}+?)__")));
static ITALIC: LazyLock<Regex> = LazyLock::new(|| {
    build(&format!(
        r"(?<![A-Za-z0-9_*])\*(?![{WS}])({DOT}+?)(?<![{WS}])\*(?![A-Za-z0-9_*])"
    ))
});
static STRIKE: LazyLock<Regex> = LazyLock::new(|| build(&format!(r"~~({DOT}+?)~~")));
static LINK: LazyLock<Regex> =
    LazyLock::new(|| build(&format!(r"\[([^\]]+)\]\((https?://[^){WS}]+)\)")));
static BOLD_BACK: LazyLock<Regex> = LazyLock::new(|| build("\u{E001}([0-9]+)\u{E001}"));
static TAG_SPLIT: LazyLock<Regex> = LazyLock::new(|| build(r"(<[^>]*>)"));
static ESCAPED_MENTION: LazyLock<Regex> = LazyLock::new(|| build(r"&lt;@([UW][A-Z0-9]+)&gt;"));
static PINGED: LazyLock<Regex> = LazyLock::new(|| build(r"<@([UW][A-Z0-9]+)>"));

pub fn slack_mrkdwn(markdown: &str, user_mentions: bool) -> String {
    let escaped = escape_slack(markdown);
    let mut in_fence = false;
    escaped
        .split('\n')
        .map(|line| {
            if js_trim_start(line).starts_with(FENCE) {
                in_fence = !in_fence;
                return FENCE.to_string();
            }
            if in_fence {
                line.to_string()
            } else {
                inline_mrkdwn(&block_mrkdwn(line), user_mentions)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The user ids a post would ping (`<@U...>` after the conversion), first appearance first.
pub fn slack_pinged_users(markdown: &str) -> Vec<String> {
    let converted = slack_mrkdwn(markdown, true);
    let mut found: Vec<String> = Vec::new();
    let mut pos = 0usize;
    while pos <= converted.len() {
        let Ok(Some(caps)) = PINGED.captures_from_pos(&converted, pos) else {
            break;
        };
        let whole = caps.get(0).expect("group 0");
        let id = caps[1].to_string();
        if !found.contains(&id) {
            found.push(id);
        }
        pos = whole.end();
    }
    found
}

fn escape_slack(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn block_mrkdwn(line: &str) -> String {
    if let Some(caps) = QUOTE.captures(line).ok().flatten() {
        return format!("> {}", &caps[1]);
    }
    if let Some(caps) = HEADING.captures(line).ok().flatten() {
        return format!("**{}**", &caps[1]);
    }
    if let Some(caps) = BULLET.captures(line).ok().flatten() {
        return format!("{}\u{2022} {}", &caps[1], &caps[2]);
    }
    line.to_string()
}

fn inline_mrkdwn(line: &str, user_mentions: bool) -> String {
    split_keeping(&CODE_SPLIT, line)
        .iter()
        .map(|part| {
            if part.starts_with('`') && part.ends_with('`') && part.chars().count() > 1 {
                return part.clone();
            }
            let mut bold: Vec<String> = Vec::new();
            let converted = replace_all(&BOLD, part, |caps| {
                bold.push(
                    caps.get(1)
                        .or_else(|| caps.get(2))
                        .map_or("", |m| m.as_str())
                        .to_string(),
                );
                format!("{BOLD_MARK}{}{BOLD_MARK}", bold.len() - 1)
            });
            let converted = replace_all(&ITALIC, &converted, |caps| format!("_{}_", &caps[1]));
            let converted = replace_all(&STRIKE, &converted, |caps| format!("~{}~", &caps[1]));
            let converted = replace_all(&LINK, &converted, |caps| {
                format!("<{}|{}>", &caps[2], &caps[1])
            });
            let converted = replace_all(&BOLD_BACK, &converted, |caps| {
                let index: usize = caps[1].parse().unwrap_or(usize::MAX);
                format!("*{}*", bold.get(index).map_or("", String::as_str))
            });
            if !user_mentions {
                return converted;
            }
            split_keeping(&TAG_SPLIT, &converted)
                .iter()
                .map(|text| {
                    if text.starts_with('<') {
                        text.clone()
                    } else {
                        replace_all(&ESCAPED_MENTION, text, |caps| format!("<@{}>", &caps[1]))
                    }
                })
                .collect::<String>()
        })
        .collect()
}

pub fn slack_chunks(text: &str, limit: Option<usize>) -> Vec<String> {
    chunk_markdown(text, limit.unwrap_or(SLACK_CHUNK_CHARACTERS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_styles_links_and_blocks() {
        assert_eq!(
            slack_mrkdwn("**b** *i* ~~s~~ [t](https://a.b)", false),
            "*b* _i_ ~s~ <https://a.b|t>"
        );
        assert_eq!(slack_mrkdwn("# T\n- x\n> q", false), "*T*\n\u{2022} x\n> q");
        assert_eq!(
            slack_mrkdwn("```\n**raw** <b>\n```", false),
            "```\n**raw** &lt;b&gt;\n```"
        );
        assert_eq!(slack_mrkdwn("a & b < c", false), "a &amp; b &lt; c");
    }

    #[test]
    fn user_mentions_are_restored_outside_tags() {
        assert_eq!(slack_mrkdwn("hi <@U1ABC>", false), "hi &lt;@U1ABC&gt;");
        assert_eq!(slack_mrkdwn("hi <@U1ABC>", true), "hi <@U1ABC>");
        assert_eq!(
            slack_pinged_users("<@U1ABC> and <@W2DEF> and <@U1ABC>"),
            vec!["U1ABC", "W2DEF"]
        );
    }
}
