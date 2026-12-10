//! The renderer channels of the channels (`agent:channels:*`, the `local` side of `src/main/ipc/agent-handlers.ts`).
//! A channel keeps the renderer connection, decodes the payload as the TS parser does, and runs the work on the agent
//! thread. Ported: `read`. The others (`list`, `command`, `delete`, `delete-message`, `set-image`, `clear-context`,
//! `delete-history`, `compact-context`, `compact-availability`) come with the change side of the channels.
use crate::channels::contract::{is_identifier, is_sequence};
use crate::channels::service;
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::request::scoped_payload;
use codebot_bridge::server::Registry;
use serde_json::Value;
use std::sync::Arc;

pub const READ: &str = "agent:channels:read";

pub const METHODS: &[&str] = &[READ];

/// `ChannelReadInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelRead {
    pub channel_id: String,
    pub before_sequence: Option<i64>,
}

/// `parseChannelRead` (`packages/contracts/src/ipc-chat-channels.ts`).
pub fn parse_channel_read(value: &Value) -> AgentResult<ChannelRead> {
    let invalid = || AgentError::invalid("Provide a valid channel and message cursor.");
    let object = value.as_object().ok_or_else(invalid)?;
    let before = object.get("beforeSequence");
    if !is_identifier(object.get("channelId")) || !(before.is_none() || is_sequence(before)) {
        return Err(invalid());
    }
    Ok(ChannelRead {
        channel_id: object.get("channelId").and_then(Value::as_str).unwrap_or_default().to_string(),
        before_sequence: before.and_then(Value::as_f64).map(|sequence| sequence as i64),
    })
}

pub fn register(registry: &mut Registry, host: &Arc<AgentHost>) {
    let host = Arc::clone(host);
    registry.register(READ, move |call| {
        let host = Arc::clone(&host);
        async move {
            host.remember(&call);
            let payload = scoped_payload(&call.params)?;
            let input = parse_channel_read(&payload)?;
            let page = host
                .run(move |host| async move { service::page(&host, &input.channel_id, input.before_sequence) })
                .await??;
            Ok(page)
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_read_takes_a_channel_and_an_optional_cursor() {
        let read = parse_channel_read(&json!({ "channelId": "c1" })).unwrap();
        assert_eq!(read, ChannelRead { channel_id: "c1".into(), before_sequence: None });
        let read = parse_channel_read(&json!({ "channelId": "c1", "beforeSequence": 12 })).unwrap();
        assert_eq!(read.before_sequence, Some(12));
        let bad = [
            json!(null),
            json!("c1"),
            json!({}),
            json!({ "channelId": "" }),
            json!({ "channelId": "c1", "beforeSequence": -1 }),
            json!({ "channelId": "c1", "beforeSequence": 1.5 }),
            json!({ "channelId": "c1", "beforeSequence": null }),
        ];
        for value in bad {
            let error = parse_channel_read(&value).unwrap_err();
            assert_eq!(error.message, "Provide a valid channel and message cursor.", "{value}");
            assert!(error.invalid_params);
        }
    }
}
