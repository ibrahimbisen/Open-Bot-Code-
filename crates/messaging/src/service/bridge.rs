//! [`ServicePorts`] over the core bridge: a port call is a `messaging:service` event (`{type: "call", callId, port,
//! args}`) to the TypeScript service, which answers with the request `messaging:service.reply` (`{callId, value}` or
//! `{callId, error}`). Live connection changes go out as `{type: "live", connectionId, version, live}` events.
//!
//! Ports and their arguments (the TypeScript side is `src/main/rust-bridge/messaging-service.ts`):
//! `receive {input}`, `stopLink {linkId, authorId}`, `mention {mention}`, `received {key}`,
//! `isPending {linkId, platformMessageId}`, `runningOrigin {linkId}`, `teammateRequest {agentId, turnId}`,
//! `awaitsTeammate {linkId}`, `agents {}`, `respondToApproval {requestId, decision}`, `credentials {connectionId}`,
//! `setCredentials {connectionId, values}`, `unlink {platform, workspaceId}`, `noteUndelivered {linkId, text}`,
//! `redactPostTexts {texts}`, `redactText {text}`; and the store ([`LoopStore`]: the TypeScript side owns
//! `codebot.db`): `connection {connectionId}`, `updateConnection {connectionId, patch}`, `allowedRoles {connectionId}`,
//! `linkByKey {connectionId, platformChannelId, threadKey}`, `linkForThread {threadId}`,
//! `pings {connectionId, platformChannelId, threadKey}`, `savePings {input}`.
use super::engine::LiveUpdate;
use super::ports::{
    AgentInfo, LoopStore, Mention, MentionResult, Origin, PortError, PortResult, ReceiveInput,
    ReceiveResult, ServicePorts, TeammateRequest,
};
use crate::host::HostEvent;
use crate::store::{AllowedRole, ConnectionChanges, ConnectionRecord, Link, Ping, PingInput};
use crate::types::{Decision, Platform};
use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub const SERVICE_EVENT: &str = "messaging:service";

/// How long a port call may take. `receive` copies the message's files into the agent's inbox, so it is long.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

pub struct BridgePorts {
    events: mpsc::Sender<HostEvent>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    next: AtomicU64,
    closed: AtomicBool,
}

const STOPPED: &str = "The messaging service stopped.";

impl BridgePorts {
    pub fn new(events: mpsc::Sender<HostEvent>) -> Self {
        Self {
            events,
            pending: Mutex::default(),
            next: AtomicU64::new(1),
            closed: AtomicBool::new(false),
        }
    }

    fn pending(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<u64, oneshot::Sender<Result<Value, String>>>> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The answer of a port call. False when no call waits for it (it timed out, or the id is wrong).
    pub fn reply(&self, call_id: u64, result: Result<Value, String>) -> bool {
        match self.pending().remove(&call_id) {
            Some(waiter) => waiter.send(result).is_ok(),
            None => false,
        }
    }

    /// Fails every waiting call (the service stops).
    pub fn fail_all(&self) {
        let waiting: Vec<_> = self.pending().drain().map(|(_, waiter)| waiter).collect();
        for waiter in waiting {
            let _ = waiter.send(Err(STOPPED.into()));
        }
    }

    /// Fails every waiting call and every later one at once: the app no longer answers (it quits, or a new service
    /// replaces this one).
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.fail_all();
    }

    /// Sends a live update (dropped with a warning when the event queue is full).
    pub fn live(&self, update: LiveUpdate) {
        let mut payload = serde_json::to_value(&update).unwrap_or(Value::Null);
        if let Value::Object(map) = &mut payload {
            map.insert("type".into(), json!("live"));
        }
        if self
            .events
            .try_send(HostEvent {
                name: SERVICE_EVENT,
                payload,
            })
            .is_err()
        {
            tracing::warn!("A messaging connection state could not be sent to the app.");
        }
    }

    async fn call<T: DeserializeOwned>(&self, port: &str, args: Value) -> PortResult<T> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        {
            let mut pending = self.pending();
            // Checked under the lock `close` drains, so no call starts waiting after it.
            if self.closed.load(Ordering::Acquire) {
                return Err(PortError(STOPPED.into()));
            }
            pending.insert(id, answer);
        }
        let sent = self
            .events
            .send(HostEvent {
                name: SERVICE_EVENT,
                payload: json!({"type": "call", "callId": id, "port": port, "args": args}),
            })
            .await;
        if sent.is_err() {
            self.pending().remove(&id);
            return Err(PortError("The messaging bridge is closed.".into()));
        }
        let value = match tokio::time::timeout(CALL_TIMEOUT, answered).await {
            Ok(Ok(Ok(value))) => value,
            Ok(Ok(Err(message))) => return Err(PortError(message)),
            Ok(Err(_)) => return Err(PortError("The messaging bridge is closed.".into())),
            Err(_) => {
                self.pending().remove(&id);
                return Err(PortError(format!("The app did not answer {port} in time.")));
            }
        };
        serde_json::from_value(value).map_err(|error| {
            PortError(format!(
                "The app answered {port} with a wrong value: {error}"
            ))
        })
    }
}

#[async_trait]
impl ServicePorts for BridgePorts {
    async fn receive(&self, input: &ReceiveInput) -> PortResult<ReceiveResult> {
        self.call("receive", json!({ "input": input })).await
    }
    async fn stop_link(&self, link_id: &str, author_id: &str) -> PortResult<bool> {
        self.call(
            "stopLink",
            json!({ "linkId": link_id, "authorId": author_id }),
        )
        .await
    }
    async fn mention(&self, mention: &Mention) -> PortResult<MentionResult> {
        self.call("mention", json!({ "mention": mention })).await
    }
    async fn received(&self, idempotency_key: &str) -> PortResult<bool> {
        self.call("received", json!({ "key": idempotency_key }))
            .await
    }
    async fn is_pending(&self, link_id: &str, platform_message_id: &str) -> PortResult<bool> {
        self.call(
            "isPending",
            json!({ "linkId": link_id, "platformMessageId": platform_message_id }),
        )
        .await
    }
    async fn running_origin(&self, link_id: &str) -> PortResult<Option<Origin>> {
        self.call("runningOrigin", json!({ "linkId": link_id }))
            .await
    }
    async fn teammate_request(
        &self,
        agent_id: &str,
        turn_id: &str,
    ) -> PortResult<Option<TeammateRequest>> {
        self.call(
            "teammateRequest",
            json!({ "agentId": agent_id, "turnId": turn_id }),
        )
        .await
    }
    async fn awaits_teammate(&self, link_id: &str) -> PortResult<bool> {
        self.call("awaitsTeammate", json!({ "linkId": link_id }))
            .await
    }
    async fn agents(&self) -> PortResult<Vec<AgentInfo>> {
        self.call("agents", json!({})).await
    }
    async fn respond_to_approval(&self, request_id: &Value, decision: Decision) -> PortResult<()> {
        let _: Value = self
            .call(
                "respondToApproval",
                json!({ "requestId": request_id, "decision": decision }),
            )
            .await?;
        Ok(())
    }
    async fn credentials(
        &self,
        connection_id: &str,
    ) -> PortResult<Option<HashMap<String, String>>> {
        self.call("credentials", json!({ "connectionId": connection_id }))
            .await
    }
    async fn set_credentials(
        &self,
        connection_id: &str,
        values: &HashMap<String, String>,
    ) -> PortResult<()> {
        let _: Value = self
            .call(
                "setCredentials",
                json!({ "connectionId": connection_id, "values": values }),
            )
            .await?;
        Ok(())
    }
    async fn unlink(&self, platform: Platform, workspace_id: &str) -> PortResult<()> {
        let _: Value = self
            .call(
                "unlink",
                json!({ "platform": platform, "workspaceId": workspace_id }),
            )
            .await?;
        Ok(())
    }
    async fn note_undelivered(&self, link_id: &str, text: &str) -> PortResult<()> {
        let _: Value = self
            .call(
                "noteUndelivered",
                json!({ "linkId": link_id, "text": text }),
            )
            .await?;
        Ok(())
    }
    async fn redact_post_texts(&self, texts: &[String]) -> PortResult<Vec<String>> {
        let redacted: Vec<String> = self
            .call("redactPostTexts", json!({ "texts": texts }))
            .await?;
        if redacted.len() != texts.len() {
            return Err(PortError(
                "The app redacted a different number of texts.".into(),
            ));
        }
        Ok(redacted)
    }
    async fn redact_text(&self, text: &str) -> PortResult<String> {
        self.call("redactText", json!({ "text": text })).await
    }
}

#[async_trait]
impl LoopStore for BridgePorts {
    async fn connection(&self, connection_id: &str) -> PortResult<Option<ConnectionRecord>> {
        self.call("connection", json!({ "connectionId": connection_id }))
            .await
    }
    async fn update_connection(
        &self,
        connection_id: &str,
        changes: &ConnectionChanges,
    ) -> PortResult<()> {
        let _: Value = self
            .call(
                "updateConnection",
                json!({ "connectionId": connection_id, "patch": changes.to_patch() }),
            )
            .await?;
        Ok(())
    }
    async fn allowed_roles(&self, connection_id: &str) -> PortResult<Vec<AllowedRole>> {
        self.call("allowedRoles", json!({ "connectionId": connection_id }))
            .await
    }
    async fn link_by_key(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        thread_key: &str,
    ) -> PortResult<Option<Link>> {
        self.call(
            "linkByKey",
            json!({
                "connectionId": connection_id,
                "platformChannelId": platform_channel_id,
                "threadKey": thread_key,
            }),
        )
        .await
    }
    async fn link_for_thread(&self, thread_id: &str) -> PortResult<Option<Link>> {
        self.call("linkForThread", json!({ "threadId": thread_id }))
            .await
    }
    async fn pings(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        thread_key: &str,
    ) -> PortResult<Vec<Ping>> {
        self.call(
            "pings",
            json!({
                "connectionId": connection_id,
                "platformChannelId": platform_channel_id,
                "threadKey": thread_key,
            }),
        )
        .await
    }
    async fn save_pings(&self, input: &PingInput) -> PortResult<()> {
        let _: Value = self
            .call(
                "savePings",
                json!({ "input": {
                    "connectionId": input.connection_id,
                    "platformChannelId": input.platform_channel_id,
                    "threadKey": input.thread_key,
                    "userIds": input.user_ids,
                    "agentId": input.agent_id,
                    "text": input.text,
                } }),
            )
            .await?;
        Ok(())
    }
}
