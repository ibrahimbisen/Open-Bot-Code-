//! The reader identity of this app (`HostService.#currentAgentReaderId` and `#adoptReadsOnce`), the channel actor
//! (`HostService.channelActor`) and the conversation sender (`HostService.conversationSender`).
//!
//! The person at this app reads the chats as their team member (when an enabled member of the local team has their
//! account's email or username), else as `local-user:<accountId>`, else (signed out) as `local`. When the reader
//! changes, the read cursors of the old reader are copied to the new one once (`#adoptReadsOnce`).
//!
//! Owner: AGENT-STORE (REV-THREADS' part while it is away). Used by the reads, the channels, the tasks and
//! `agent:send-message`.
use crate::error::AgentResult;
use crate::host::AgentHost;
use codebot_runtime::js_text::{js_trim, utf16_head, utf16_len};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};

/// `SIGNED_OUT_CHANNEL_MEMBER_ID`.
pub const SIGNED_OUT_CHANNEL_MEMBER_ID: &str = "local";
/// `INPUT_LIMITS.accountName`.
const ACCOUNT_NAME_LIMIT: usize = 120;
/// `INPUT_LIMITS.identifier`.
const IDENTIFIER_LIMIT: usize = 128;

/// `HostService.#adoptedReaderKey`.
#[derive(Default)]
pub struct Identity {
    adopted_reader_key: Mutex<Option<String>>,
}

impl Identity {
    fn set(&self, key: Option<String>) {
        *self.adopted_reader_key.lock().unwrap_or_else(PoisonError::into_inner) = key;
    }

    fn is(&self, key: &str) -> bool {
        self.adopted_reader_key.lock().unwrap_or_else(PoisonError::into_inner).as_deref() == Some(key)
    }
}

/// `getSignedInUser()`: the `CentralAuthUser`, or `None` when it fails (signed out).
async fn signed_in_user(host: &AgentHost) -> Option<Value> {
    host.services().account().get_signed_in_user().await.ok()
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `#findCurrentMemberId()`: the enabled member of the local team whose email or username is the account's email
/// (trimmed, lower case).
pub async fn find_current_member_id(host: &AgentHost) -> Option<String> {
    let user = signed_in_user(host).await?;
    let email = js_trim(text(&user, "email")?).to_lowercase();
    let members = host.services().host().team_members().await;
    let member = members.into_iter().find(|candidate| {
        text(candidate, "email").is_some_and(|value| js_trim(value).to_lowercase() == email)
            || text(candidate, "username").is_some_and(|value| js_trim(value).to_lowercase() == email)
    })?;
    if member.get("disabled").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    text(&member, "id").map(str::to_string)
}

/// `#currentAgentReaderId()`: the member id, else `local-user:<accountId>`, else (signed out) `local`. A new reader
/// first gets the read cursors of the account reader (`#adoptReadsOnce`).
pub async fn current_reader_id(host: &Arc<AgentHost>) -> AgentResult<String> {
    let Some(account_id) = signed_in_user(host).await.and_then(|user| text(&user, "id").map(str::to_string)) else {
        return Ok(SIGNED_OUT_CHANNEL_MEMBER_ID.to_string());
    };
    let account_reader_id = format!("local-user:{account_id}");
    let member_id = find_current_member_id(host).await;
    adopt_reads_once(host, &account_reader_id, member_id.as_deref())?;
    Ok(member_id.unwrap_or(account_reader_id))
}

/// `#adoptReadsOnce(accountReaderId, memberId)`.
fn adopt_reads_once(host: &Arc<AgentHost>, account_reader_id: &str, member_id: Option<&str>) -> AgentResult<()> {
    let identity = host.lifecycle().identity();
    let reader_key = format!("{account_reader_id}\n{}", member_id.unwrap_or_default());
    if identity.is(&reader_key) {
        return Ok(());
    }
    identity.set(None);
    match member_id {
        None => adopt_channel_reads(host, SIGNED_OUT_CHANNEL_MEMBER_ID, account_reader_id)?,
        Some(member_id) => {
            crate::reads::adopt_conversation_reads(host, account_reader_id, member_id)?;
            adopt_channel_reads(host, account_reader_id, member_id)?;
            adopt_channel_reads(host, SIGNED_OUT_CHANNEL_MEMBER_ID, member_id)?;
        }
    }
    identity.set(Some(reader_key));
    Ok(())
}

/// `channels?.store.adoptReads(sourceMemberId, targetMemberId)`: the channel store is AGENT-TASKS' part
/// (`channel-store.ts` `adoptReads`); the host has none yet (`channels?` is optional in TypeScript too).
fn adopt_channel_reads(_host: &Arc<AgentHost>, _source_member_id: &str, _target_member_id: &str) -> AgentResult<()> {
    Ok(())
}

/// `conversationMessageSender(id, name)`: `{ id, name }` (the name cut to 120 UTF-16 units) for an identifier id.
fn conversation_message_sender(id: &str, name: &str) -> Option<Value> {
    (!id.is_empty() && utf16_len(id) <= IDENTIFIER_LIMIT)
        .then(|| json!({ "id": id, "name": utf16_head(name, ACCOUNT_NAME_LIMIT) }))
}

/// `HostService.conversationSender()`: the person at this app as the sender of a message (`None` when signed out).
pub async fn conversation_sender(host: &Arc<AgentHost>) -> AgentResult<Option<Value>> {
    let Some(user) = signed_in_user(host).await else { return Ok(None) };
    // `user.name?.trim() || user.email`.
    let name = user.get("name").and_then(Value::as_str).map(js_trim).filter(|name| !name.is_empty());
    let name = name.or_else(|| text(&user, "email")).unwrap_or_default().to_string();
    let reader_id = current_reader_id(host).await?;
    Ok(conversation_message_sender(&reader_id, &name))
}

/// `HostService.channelActor()`: `{ id, name }` of the person at this app as a channel member (`{ id: "local", name:
/// "You" }` when signed out).
pub async fn channel_actor(host: &Arc<AgentHost>) -> AgentResult<Value> {
    let Some(user) = signed_in_user(host).await else {
        host.lifecycle().identity().set(None);
        return Ok(json!({ "id": SIGNED_OUT_CHANNEL_MEMBER_ID, "name": "You" }));
    };
    let reader_id = current_reader_id(host).await?;
    // `user.name ?? "You"`: an empty name stays.
    let name = user.get("name").and_then(Value::as_str).unwrap_or("You").to_string();
    Ok(json!({ "id": reader_id, "name": name }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn senders() {
        assert_eq!(conversation_message_sender("m1", "Ada"), Some(json!({ "id": "m1", "name": "Ada" })));
        assert_eq!(conversation_message_sender("", "Ada"), None);
        assert_eq!(conversation_message_sender(&"x".repeat(129), "Ada"), None);
        assert_eq!(conversation_message_sender("m1", &"n".repeat(130)).unwrap()["name"].as_str().unwrap().len(), 120);
    }
}
