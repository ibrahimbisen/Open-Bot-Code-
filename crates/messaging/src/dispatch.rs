//! The `messaging:*` request methods: the pure text and event functions the app can run in Rust (chunking, the
//! markdown converters, mention and plain-text readers, inbound event readers). Each takes JSON params and returns
//! JSON. `codebot-core` registers every name of [`METHODS`] and calls [`call`] on a blocking thread.
//! The connections themselves (adapters, transports, direct clients) are Rust objects, not request methods.
use crate::chunks::chunk_markdown;
use crate::discord::api::{DiscordInboundInteraction, DiscordInboundMessage};
use crate::discord::events::{
    discord_inbound_action, discord_inbound_message, discord_mention_ids, discord_plain_text,
};
use crate::mentions::with_mention_names;
use crate::slack::events::{
    plain_text, slack_inbound_action, slack_inbound_message, slack_mention_ids,
};
use crate::slack::render::{slack_chunks, slack_mrkdwn, slack_pinged_users};
use crate::telegram::render::{
    escape_html, has_telegram_mention, telegram_chunks, telegram_html, telegram_plain_text,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;

pub const METHODS: &[&str] = &[
    "messaging:text.chunks",
    "messaging:text.withMentionNames",
    "messaging:slack.mrkdwn",
    "messaging:slack.chunks",
    "messaging:slack.pinged",
    "messaging:slack.plainText",
    "messaging:slack.mentionIds",
    "messaging:slack.inboundMessage",
    "messaging:slack.inboundAction",
    "messaging:telegram.html",
    "messaging:telegram.chunks",
    "messaging:telegram.plainText",
    "messaging:telegram.hasMention",
    "messaging:telegram.escapeHtml",
    "messaging:discord.plainText",
    "messaging:discord.mentionIds",
    "messaging:discord.inboundMessage",
    "messaging:discord.inboundAction",
];

pub const INVALID_PARAMS: i64 = -32602;
pub const METHOD_NOT_FOUND: i64 = -32601;

/// A stable JSON-RPC style code and the text to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagingError {
    pub code: i64,
    pub message: String,
    /// Details for the caller (JSON-RPC `error.data`): the adapter error of a `messaging:conn.*` call, the
    /// `code` of a refused direct-mode token. `None` for the pure functions.
    pub data: Option<serde_json::Value>,
}

impl std::fmt::Display for MessagingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for MessagingError {}

fn invalid(text: impl Into<String>) -> MessagingError {
    MessagingError {
        code: INVALID_PARAMS,
        message: text.into(),
        data: None,
    }
}

fn text<'a>(params: &'a Value, name: &str) -> Result<&'a str, MessagingError> {
    params
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Parameter {name} must be text.")))
}

fn flag(params: &Value, name: &str) -> bool {
    params.get(name).and_then(Value::as_bool).unwrap_or(false)
}

fn limit(params: &Value, name: &str) -> Result<Option<usize>, MessagingError> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .filter(|n| *n >= 1)
            .map(|n| Some(n as usize))
            .ok_or_else(|| invalid(format!("Parameter {name} must be a positive whole number."))),
    }
}

fn names(params: &Value) -> HashMap<String, String> {
    params
        .get("names")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn json_of<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn optional<T: Serialize>(value: Option<T>) -> Value {
    value.map_or(Value::Null, |v| json_of(&v))
}

pub fn call(method: &str, params: &Value) -> Result<Value, MessagingError> {
    match method {
        "messaging:text.chunks" => {
            let size =
                limit(params, "limit")?.ok_or_else(|| invalid("Missing parameter limit."))?;
            Ok(json!(chunk_markdown(text(params, "text")?, size)))
        }
        "messaging:text.withMentionNames" => Ok(json!(with_mention_names(
            text(params, "text")?,
            &names(params)
        ))),
        "messaging:slack.mrkdwn" => Ok(json!(slack_mrkdwn(
            text(params, "text")?,
            flag(params, "userMentions")
        ))),
        "messaging:slack.chunks" => Ok(json!(slack_chunks(
            text(params, "text")?,
            limit(params, "limit")?
        ))),
        "messaging:slack.pinged" => Ok(json!(slack_pinged_users(text(params, "text")?))),
        "messaging:slack.plainText" => Ok(json!(plain_text(
            text(params, "text")?,
            text(params, "botUserId")?
        ))),
        "messaging:slack.mentionIds" => Ok(json!(slack_mention_ids(
            text(params, "text")?,
            text(params, "botUserId")?
        ))),
        "messaging:slack.inboundMessage" => {
            let payload = params.get("payload").unwrap_or(&Value::Null);
            Ok(optional(slack_inbound_message(
                payload,
                text(params, "workspaceId")?,
                text(params, "botUserId")?,
            )))
        }
        "messaging:slack.inboundAction" => {
            let payload = params.get("payload").unwrap_or(&Value::Null);
            Ok(optional(slack_inbound_action(
                payload,
                text(params, "workspaceId")?,
            )))
        }
        "messaging:telegram.html" => {
            let names = names(params);
            let lookup = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_string());
            let with_names = params.get("names").is_some_and(Value::is_object);
            Ok(json!(telegram_html(
                text(params, "text")?,
                with_names.then_some(&lookup as &dyn Fn(&str) -> String)
            )))
        }
        "messaging:telegram.chunks" => Ok(json!(telegram_chunks(text(params, "text")?))),
        "messaging:telegram.plainText" => Ok(json!(telegram_plain_text(text(params, "text")?))),
        "messaging:telegram.hasMention" => Ok(json!(has_telegram_mention(text(params, "text")?))),
        "messaging:telegram.escapeHtml" => Ok(json!(escape_html(text(params, "text")?))),
        "messaging:discord.plainText" => Ok(json!(discord_plain_text(text(params, "text")?))),
        "messaging:discord.mentionIds" => Ok(json!(discord_mention_ids(text(params, "text")?))),
        "messaging:discord.inboundMessage" => {
            let message: DiscordInboundMessage =
                serde_json::from_value(params.get("message").cloned().unwrap_or(Value::Null))
                    .map_err(|e| {
                        invalid(format!("Parameter message is not a Discord message: {e}"))
                    })?;
            Ok(json_of(&discord_inbound_message(&message)))
        }
        "messaging:discord.inboundAction" => {
            let interaction: DiscordInboundInteraction =
                serde_json::from_value(params.get("interaction").cloned().unwrap_or(Value::Null))
                    .map_err(|e| {
                    invalid(format!(
                        "Parameter interaction is not a Discord interaction: {e}"
                    ))
                })?;
            Ok(optional(discord_inbound_action(&interaction)))
        }
        other => Err(MessagingError {
            code: METHOD_NOT_FOUND,
            message: format!("Unknown method {other}"),
            data: None,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_method_is_handled() {
        for method in METHODS {
            match call(method, &json!({})) {
                Err(MessagingError { code, .. }) => assert_eq!(
                    code, INVALID_PARAMS,
                    "{method} should reject empty params, not be unknown"
                ),
                Ok(value) => panic!("{method} accepted empty params: {value}"),
            }
        }
        assert_eq!(
            call("messaging:nope", &json!({})).unwrap_err().code,
            METHOD_NOT_FOUND
        );
    }

    #[test]
    fn methods_return_the_same_as_the_functions() {
        assert_eq!(
            call("messaging:slack.mrkdwn", &json!({"text": "**b**"})).unwrap(),
            json!("*b*")
        );
        assert_eq!(
            call(
                "messaging:text.chunks",
                &json!({"text": "a b", "limit": 100})
            )
            .unwrap(),
            json!(["a b"])
        );
        assert_eq!(
            call(
                "messaging:telegram.html",
                &json!({"text": "@12345", "names": {"12345": "Ana"}})
            )
            .unwrap(),
            json!("<a href=\"tg://user?id=12345\">Ana</a>")
        );
        assert_eq!(
            call("messaging:discord.plainText", &json!({"text": "<@5> x"})).unwrap(),
            json!("@5 x")
        );
        assert_eq!(
            call(
                "messaging:slack.inboundMessage",
                &json!({"payload": {}, "workspaceId": "T", "botUserId": "U"})
            )
            .unwrap(),
            Value::Null
        );
    }
}
