//! The text functions against `tests/fixtures/render.json`, recorded from the real TypeScript by
//! `tools/record-render.ts` (618 inputs: hand-written samples and seeded random token soup).
use codebot_messaging::chunks::chunk_markdown;
use codebot_messaging::discord::api::DiscordInboundAttachment;
use codebot_messaging::discord::events::{
    discord_context_text, discord_mention_ids, discord_plain_text,
};
use codebot_messaging::js::utf16_len;
use codebot_messaging::mentions::with_mention_names;
use codebot_messaging::slack::events::{plain_text, slack_mention_ids};
use codebot_messaging::slack::render::{slack_chunks, slack_mrkdwn, slack_pinged_users};
use codebot_messaging::telegram::render::{
    escape_html, has_telegram_mention, telegram_chunks, telegram_html, telegram_plain_text,
};
use serde_json::Value;
use std::collections::HashMap;

fn name_of(names: &HashMap<String, String>) -> impl Fn(&str) -> String + '_ {
    move |id| names.get(id).cloned().unwrap_or_else(|| id.to_string())
}

#[test]
fn text_functions_match_the_typescript() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/render.json")).unwrap();
    let names: HashMap<String, String> = fixture["names"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect();
    let lookup = name_of(&names);
    let mut failures = Vec::new();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() > 500);
    for (index, case) in cases.iter().enumerate() {
        let input = case["input"].as_str().unwrap();
        let mut check = |what: &str, got: Value, want: &Value| {
            if &got != want {
                failures.push(format!(
                    "case {index} {what}\n  input: {input:?}\n  got:   {got}\n  want:  {want}"
                ));
            }
        };
        let limits = [40usize, 120, 3900];
        for (i, limit) in limits.iter().enumerate() {
            check(
                &format!("chunks[{limit}]"),
                chunk_markdown(input, *limit).into(),
                &case["chunks"][i],
            );
        }
        check(
            "slackMrkdwn",
            slack_mrkdwn(input, false).into(),
            &case["slackMrkdwn"],
        );
        check(
            "slackMrkdwnMentions",
            slack_mrkdwn(input, true).into(),
            &case["slackMrkdwnMentions"],
        );
        check(
            "slackPinged",
            slack_pinged_users(input).into(),
            &case["slackPinged"],
        );
        check(
            "slackChunks",
            slack_chunks(input, None).into(),
            &case["slackChunks"],
        );
        check(
            "telegramHtml",
            telegram_html(input, None).into(),
            &case["telegramHtml"],
        );
        check(
            "telegramHtmlNames",
            telegram_html(input, Some(&lookup)).into(),
            &case["telegramHtmlNames"],
        );
        check(
            "telegramChunks",
            telegram_chunks(input).into(),
            &case["telegramChunks"],
        );
        check(
            "telegramPlain",
            telegram_plain_text(input).into(),
            &case["telegramPlain"],
        );
        check(
            "telegramHasMention",
            has_telegram_mention(input).into(),
            &case["telegramHasMention"],
        );
        check("escapeHtml", escape_html(input).into(), &case["escapeHtml"]);
        check(
            "withMentionNames",
            with_mention_names(input, &names).into(),
            &case["withMentionNames"],
        );
        check(
            "slackPlain",
            plain_text(input, "U0BOT").into(),
            &case["slackPlain"],
        );
        check(
            "slackMentionIds",
            slack_mention_ids(input, "U12ABC").into(),
            &case["slackMentionIds"],
        );
        check(
            "discordPlain",
            discord_plain_text(input).into(),
            &case["discordPlain"],
        );
        check(
            "discordMentionIds",
            discord_mention_ids(input).into(),
            &case["discordMentionIds"],
        );
        let attachment = DiscordInboundAttachment {
            id: "1".into(),
            filename: "a.png".into(),
            content_type: None,
            size: 1,
            url: "https://x/y".into(),
        };
        let quote: String = input.chars().take(40).collect();
        check(
            "discordContext",
            discord_context_text(
                &discord_plain_text(input),
                &[attachment],
                &[quote],
                utf16_len(input).is_multiple_of(2),
            )
            .into(),
            &case["discordContext"],
        );
    }
    assert!(
        failures.is_empty(),
        "{} mismatches, first ones:\n{}",
        failures.len(),
        failures
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
