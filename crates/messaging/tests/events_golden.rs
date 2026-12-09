//! The event readers against `tests/fixtures/events.json`, recorded from the real TypeScript by
//! `tools/record-events.ts`: Slack events and clicks, Discord deliveries and clicks, Telegram update runs
//! (each run is a list of updates for one chat state, with the state it leaves behind).
use codebot_messaging::discord::api::{DiscordInboundInteraction, DiscordInboundMessage};
use codebot_messaging::discord::events::{discord_inbound_action, discord_inbound_message};
use codebot_messaging::slack::events::{slack_inbound_action, slack_inbound_message};
use codebot_messaging::telegram::chats::TelegramChatState;
use codebot_messaging::telegram::updates::{
    TelegramUpdateEvent, parse_telegram_update, telegram_link, telegram_placement,
    telegram_removal, telegram_thread_key, telegram_update_event,
};
use codebot_messaging::types::{HistoryFilter, MessageTarget};
use serde_json::{Map, Value, json};

/// The TypeScript leaves out `undefined` and Rust leaves out `None`; a JSON `null` is the same as no key here.
fn strip(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), strip(v)))
                .collect(),
        ),
        Value::Array(list) => Value::Array(list.iter().map(strip).collect()),
        other => other.clone(),
    }
}

fn same(
    label: &str,
    index: usize,
    got: &Value,
    want: &Value,
    input: &Value,
    failures: &mut Vec<String>,
) {
    if strip(got) != strip(want) {
        failures.push(format!(
            "{label} #{index}\n  input: {input}\n  got:   {got}\n  want:  {want}"
        ));
    }
}

fn report(failures: &[String]) {
    assert!(
        failures.is_empty(),
        "{} mismatches, first ones:\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/events.json")).unwrap()
}

fn as_json<T: serde::Serialize>(value: &Option<T>) -> Value {
    value
        .as_ref()
        .map_or(Value::Null, |v| serde_json::to_value(v).unwrap())
}

#[test]
fn slack_events_match_the_typescript() {
    let fixture = fixture();
    let mut failures = Vec::new();
    for (i, case) in fixture["slackMessages"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let got = slack_inbound_message(&case["payload"], "T1", "UBOT");
        same(
            "slack message",
            i,
            &as_json(&got),
            &case["result"],
            &case["payload"],
            &mut failures,
        );
    }
    for (i, case) in fixture["slackActions"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let got = slack_inbound_action(&case["payload"], "T1");
        same(
            "slack action",
            i,
            &as_json(&got),
            &case["result"],
            &case["payload"],
            &mut failures,
        );
    }
    report(&failures);
}

#[test]
fn discord_events_match_the_typescript() {
    let fixture = fixture();
    let mut failures = Vec::new();
    for (i, case) in fixture["discordMessages"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let message: DiscordInboundMessage =
            serde_json::from_value(case["message"].clone()).unwrap();
        let got = serde_json::to_value(discord_inbound_message(&message)).unwrap();
        same(
            "discord message",
            i,
            &got,
            &case["result"],
            &case["message"],
            &mut failures,
        );
    }
    for (i, case) in fixture["discordActions"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let interaction: DiscordInboundInteraction =
            serde_json::from_value(case["interaction"].clone()).unwrap();
        let got = discord_inbound_action(&interaction);
        same(
            "discord action",
            i,
            &as_json(&got),
            &case["result"],
            &case["interaction"],
            &mut failures,
        );
    }
    report(&failures);
}

fn event_json(event: Option<TelegramUpdateEvent>) -> Value {
    match event {
        None => Value::Null,
        Some(TelegramUpdateEvent::Message(message)) => {
            json!({"type": "message", "message": serde_json::to_value(*message).unwrap()})
        }
        Some(TelegramUpdateEvent::Action {
            callback_query_id,
            action,
        }) => {
            json!({"type": "action", "callbackQueryId": callback_query_id, "action": as_json(&action)})
        }
        Some(TelegramUpdateEvent::Removed) => json!({"type": "removed"}),
        Some(TelegramUpdateEvent::Renamed { title }) => json!({"type": "renamed", "title": title}),
    }
}

#[test]
fn telegram_updates_match_the_typescript() {
    let fixture = fixture();
    let mut failures = Vec::new();
    for (i, run) in fixture["telegramRuns"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let chat_id = run["chatId"].as_str().unwrap();
        let state = TelegramChatState::new(
            run["state"]["title"].as_str().unwrap(),
            run["state"]["botUsername"].as_str().unwrap(),
        );
        for (k, step) in run["steps"].as_array().unwrap().iter().enumerate() {
            let update: Map<String, Value> = step["update"].as_object().unwrap().clone();
            let got = event_json(telegram_update_event(&update, "99", chat_id, &state));
            same(
                "telegram event",
                i * 100 + k,
                &got,
                &step["event"],
                &step["update"],
                &mut failures,
            );
            let removal = telegram_removal(&update, "99", chat_id);
            same(
                "telegram removal",
                i * 100 + k,
                &json!(removal),
                &step["removal"],
                &step["update"],
                &mut failures,
            );
            let link =
                telegram_link(&update).map(|l| json!({"title": l.title, "isDirect": l.is_direct}));
            same(
                "telegram link",
                i * 100 + k,
                &link.unwrap_or(Value::Null),
                &step["link"],
                &step["update"],
                &mut failures,
            );
        }
        let after = &run["after"];
        let mut got = Map::new();
        got.insert("title".into(), json!(state.title()));
        let names: Map<String, Value> = ["5", "6", "7", "99"]
            .iter()
            .map(|id| (id.to_string(), json!(state.name(id))))
            .collect();
        got.insert("names".into(), Value::Object(names));
        let threads: Map<String, Value> = (0..40i64)
            .filter_map(|n| state.thread_of(n).map(|t| (n.to_string(), json!(t))))
            .collect();
        got.insert("threads".into(), Value::Object(threads));
        got.insert(
            "recent".into(),
            serde_json::to_value(state.recent(None, 50, &HistoryFilter::default())).unwrap(),
        );
        same(
            "telegram state",
            i,
            &Value::Object(got),
            after,
            &run["state"],
            &mut failures,
        );
    }
    report(&failures);
}

#[test]
fn telegram_placement_and_parsing_match_the_typescript() {
    let fixture = fixture();
    let mut failures = Vec::new();
    for (i, case) in fixture["placements"].as_array().unwrap().iter().enumerate() {
        let target = MessageTarget {
            platform_channel_id: case["target"]["platformChannelId"]
                .as_str()
                .unwrap()
                .to_string(),
            reply_thread_id: case["target"]["replyThreadId"].as_str().map(str::to_string),
        };
        let placement = telegram_placement(&target);
        let mut got = Map::new();
        if let Some(topic) = placement.message_thread_id {
            got.insert("message_thread_id".into(), json!(topic));
        }
        if let Some(reply) = placement.reply_to_message_id {
            got.insert(
                "reply_parameters".into(),
                json!({"message_id": reply, "allow_sending_without_reply": true}),
            );
        }
        same(
            "placement",
            i,
            &Value::Object(got),
            &case["placement"],
            &case["target"],
            &mut failures,
        );
        same(
            "thread key",
            i,
            &json!(telegram_thread_key(&target)),
            &case["threadKey"],
            &case["target"],
            &mut failures,
        );
    }
    for (i, case) in fixture["parse"].as_array().unwrap().iter().enumerate() {
        let body: Vec<u8> = case["body"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b.as_u64().unwrap() as u8)
            .collect();
        let got = parse_telegram_update(&body).map_or(Value::Null, Value::Object);
        same(
            "parse",
            i,
            &got,
            &case["result"],
            &case["body"],
            &mut failures,
        );
    }
    report(&failures);
}
