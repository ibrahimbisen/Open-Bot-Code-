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
//!
//! With the relay ingress in Rust (`relay: true` at `messaging:service.open`), its account ([`RelayAccount`]: the
//! TypeScript side keeps the sign-in and the keys): `relayHost {}` (`{hostId, signedIn}`), `relayTicket {hostId}`
//! (`{ticket, signalUrl}`), `relaySlackRoute {hostId}` and `relayTelegramRoute {hostId}` (`{ticket, ids}`; Telegram
//! `null` when there is none), `relayDiscordRoute {hostId}` (the ticket), `relayQueueKey {}` (the public key or
//! `null`), `relayOpenQueued {hostId, sealed}` (the opened frame or `null`), `relayProxy {url}` (Chromium's proxy rules),
//! `relayWebhookRoute {hostId}` and `relayGithubRoute {hostId}` (the ticket); and its deliveries:
//! `ingressDeliver {workspaceId, delivery}` (see [`delivery_json`]) answers `{status, contentType?, body?}`;
//! `ingressWebhook {delivery: {routeId, deliveryId, timestamp, signature, bodyBase64, format?}}` and
//! `ingressGithub {delivery: {event, deliveryId, bodyBase64}}` answer `{status}` (the app's webhook and GitHub
//! handlers check the signatures and drop the repeats); `ingressGithubOffline {from, to}` (ms since the epoch: the
//! GitHub route was down while held). The deliveries' calls go out in the order the relay sent the deliveries.
use super::engine::LiveUpdate;
use super::ports::{
    AgentInfo, LoopStore, Mention, MentionResult, Origin, PortError, PortResult, ReceiveInput,
    ReceiveResult, ServicePorts, TeammateRequest,
};
use crate::discord::api::decode_discord_delivery;
use crate::host::HostEvent;
use crate::relay::protocol::{decode_base64, encode_base64};
use crate::relay::{
    Bootstrap, GithubDelivery, GithubHandler, HostAccess, RelayAccount, RouteTicket,
    WebhookDelivery,
};
use crate::store::{AllowedRole, ConnectionChanges, ConnectionRecord, Link, Ping, PingInput};
use crate::types::{Decision, IngressAnswer, IngressDelivery, Platform, SlackDeliveryKind};
use async_trait::async_trait;
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub const SERVICE_EVENT: &str = "messaging:service";

/// How long a port call may take. `receive` copies the message's files into the agent's inbox, so it is long.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

type Answered = oneshot::Receiver<Result<Value, String>>;

pub struct BridgePorts {
    events: mpsc::Sender<HostEvent>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    next: AtomicU64,
    closed: AtomicBool,
    /// The calls that go out in the order they were made (see [`Self::call_in_order`]), and the one task that sends
    /// them; started by the first such call.
    ordered: OnceLock<mpsc::UnboundedSender<(u64, HostEvent)>>,
}

const STOPPED: &str = "The messaging service stopped.";
const BRIDGE_CLOSED: &str = "The messaging bridge is closed.";

/// Sends the ordered calls one after the other. A call whose event cannot go out fails at once.
async fn send_in_order(
    ports: Weak<BridgePorts>,
    events: mpsc::Sender<HostEvent>,
    mut calls: mpsc::UnboundedReceiver<(u64, HostEvent)>,
) {
    while let Some((id, event)) = calls.recv().await {
        if events.send(event).await.is_err()
            && let Some(ports) = ports.upgrade()
        {
            ports.reply(id, Err(BRIDGE_CLOSED.into()));
        }
    }
}

/// The answer of a webhook or GitHub delivery.
#[derive(Deserialize)]
struct StatusAnswer {
    status: u16,
}

impl BridgePorts {
    pub fn new(events: mpsc::Sender<HostEvent>) -> Self {
        Self {
            events,
            pending: Mutex::default(),
            next: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            ordered: OnceLock::new(),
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

    /// A call waits for its answer from now on: its id, and where the answer comes.
    fn register(&self) -> PortResult<(u64, Answered)> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        let mut pending = self.pending();
        // Checked under the lock `close` drains, so no call starts waiting after it.
        if self.closed.load(Ordering::Acquire) {
            return Err(PortError(STOPPED.into()));
        }
        pending.insert(id, answer);
        Ok((id, answered))
    }

    fn call_event(id: u64, port: &str, args: Value) -> HostEvent {
        HostEvent {
            name: SERVICE_EVENT,
            payload: json!({"type": "call", "callId": id, "port": port, "args": args}),
        }
    }

    async fn call<T: DeserializeOwned>(&self, port: &str, args: Value) -> PortResult<T> {
        let (id, answered) = self.register()?;
        if self
            .events
            .send(Self::call_event(id, port, args))
            .await
            .is_err()
        {
            self.pending().remove(&id);
            return Err(PortError(BRIDGE_CLOSED.into()));
        }
        self.answer(id, port, answered).await
    }

    /// The answer of a call that went out.
    async fn answer<T: DeserializeOwned>(
        &self,
        id: u64,
        port: &str,
        answered: Answered,
    ) -> PortResult<T> {
        let value = match tokio::time::timeout(CALL_TIMEOUT, answered).await {
            Ok(Ok(Ok(value))) => value,
            Ok(Ok(Err(message))) => return Err(PortError(message)),
            Ok(Err(_)) => return Err(PortError(BRIDGE_CLOSED.into())),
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

    /// A call made now, whose event goes out behind the ordered calls made before it, whatever the tasks that wait
    /// for the answers do: the relay deliveries reach the app in the order the relay sent them (the TypeScript
    /// ingress called its handlers in that order). The future only waits for the answer. Call it in a tokio runtime.
    pub fn call_in_order<T: DeserializeOwned + Send + 'static>(
        self: &Arc<Self>,
        port: &'static str,
        args: Value,
    ) -> BoxFuture<'static, PortResult<T>> {
        let (id, answered) = match self.register() {
            Ok(registered) => registered,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        let lane = self.ordered.get_or_init(|| {
            let (lane, calls) = mpsc::unbounded_channel();
            tokio::spawn(send_in_order(
                Arc::downgrade(self),
                self.events.clone(),
                calls,
            ));
            lane
        });
        if lane.send((id, Self::call_event(id, port, args))).is_err() {
            self.pending().remove(&id);
            return Box::pin(async { Err(PortError(BRIDGE_CLOSED.into())) });
        }
        let me = Arc::clone(self);
        Box::pin(async move { me.answer(id, port, answered).await })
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

/// The JSON of a relay delivery between the Rust core and the app: `IngressDelivery` of `messaging-types.ts` with the
/// body in base64 (`bodyBase64`) and `queued`.
pub fn delivery_json(delivery: &IngressDelivery, queued: bool) -> Value {
    match delivery {
        IngressDelivery::Slack {
            kind,
            retry_num,
            body,
        } => json!({
            "platform": "slack",
            "kind": match kind {
                SlackDeliveryKind::Events => "events",
                SlackDeliveryKind::Interactivity => "interactivity",
            },
            "retryNum": retry_num,
            "bodyBase64": encode_base64(body),
            "queued": queued,
        }),
        IngressDelivery::Discord(delivery) => json!({
            "platform": "discord",
            "delivery": delivery,
            "queued": queued,
        }),
        IngressDelivery::Telegram {
            bot_id,
            body,
            linked,
        } => json!({
            "platform": "telegram",
            "botId": bot_id,
            "bodyBase64": encode_base64(body),
            "linked": linked,
            "queued": queued,
        }),
    }
}

/// Reads [`delivery_json`]: the delivery and whether the relay kept it (`queued`).
pub fn delivery_from_json(value: &Value) -> Result<(IngressDelivery, bool), String> {
    let wrong = |what: &str| format!("The delivery has no valid {what}.");
    let text = |name: &str| value.get(name).and_then(Value::as_str);
    let queued = match value.get("queued") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(queued)) => *queued,
        Some(_) => return Err(wrong("queued")),
    };
    let body = || {
        text("bodyBase64")
            .map(decode_base64)
            .ok_or_else(|| wrong("bodyBase64"))
    };
    let delivery = match text("platform") {
        Some("slack") => IngressDelivery::Slack {
            kind: match text("kind") {
                Some("events") => SlackDeliveryKind::Events,
                Some("interactivity") => SlackDeliveryKind::Interactivity,
                _ => return Err(wrong("kind")),
            },
            retry_num: match value.get("retryNum") {
                None | Some(Value::Null) => None,
                Some(number) => Some(
                    number
                        .as_u64()
                        .and_then(|number| u32::try_from(number).ok())
                        .ok_or_else(|| wrong("retryNum"))?,
                ),
            },
            body: body()?,
        },
        Some("discord") => IngressDelivery::Discord(
            value
                .get("delivery")
                .ok_or_else(|| wrong("delivery"))
                .and_then(|delivery| {
                    decode_discord_delivery(delivery).map_err(|_| wrong("delivery"))
                })?,
        ),
        Some("telegram") => IngressDelivery::Telegram {
            bot_id: text("botId").ok_or_else(|| wrong("botId"))?.to_string(),
            body: body()?,
            linked: value
                .get("linked")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        _ => return Err(wrong("platform")),
    };
    Ok((delivery, queued))
}

/// `ingressWebhook`'s delivery: the fields of `WebhookIngressDelivery`, the body in base64.
pub fn webhook_json(delivery: &WebhookDelivery) -> Value {
    let mut fields = serde_json::Map::new();
    fields.insert("routeId".into(), json!(delivery.route_id));
    fields.insert("deliveryId".into(), json!(delivery.delivery_id));
    fields.insert("timestamp".into(), json!(delivery.timestamp));
    fields.insert("signature".into(), json!(delivery.signature));
    fields.insert("bodyBase64".into(), json!(encode_base64(&delivery.body)));
    if let Some(format) = &delivery.format {
        fields.insert("format".into(), json!(format));
    }
    Value::Object(fields)
}

/// `ingressGithub`'s delivery: the fields of `GitHubIngressDelivery`, the body in base64.
pub fn github_json(delivery: &GithubDelivery) -> Value {
    json!({
        "event": delivery.event,
        "deliveryId": delivery.delivery_id,
        "bodyBase64": encode_base64(&delivery.body),
    })
}

impl BridgePorts {
    /// Hands a relay delivery to the app's service (`deliver` of `MessagingService`), which finds its connection;
    /// a connection of the loop comes back as `messaging:service.deliver`. Without an answer it is 503. The call goes
    /// out now, in order ([`Self::call_in_order`]).
    pub fn ingress_deliver(
        self: &Arc<Self>,
        workspace_id: &str,
        delivery: &IngressDelivery,
        queued: bool,
    ) -> BoxFuture<'static, IngressAnswer> {
        let answer = self.call_in_order::<IngressAnswer>(
            "ingressDeliver",
            json!({ "workspaceId": workspace_id, "delivery": delivery_json(delivery, queued) }),
        );
        Box::pin(async move {
            answer.await.unwrap_or_else(|error| {
                tracing::warn!(error = %error.0, "The app did not take a relay delivery.");
                IngressAnswer::status(503)
            })
        })
    }

    /// Hands a webhook delivery to the app's webhook handler (`handleWebhooks`): its status, or 503 (the app had no
    /// handler, its handler failed, or the app did not answer), as the TypeScript ingress answered.
    pub fn ingress_webhook(self: &Arc<Self>, delivery: &WebhookDelivery) -> BoxFuture<'static, u16> {
        let answer = self.call_in_order::<StatusAnswer>(
            "ingressWebhook",
            json!({ "delivery": webhook_json(delivery) }),
        );
        Box::pin(async move {
            answer.await.map_or_else(
                |error| {
                    tracing::warn!(error = %error.0, "The app did not take a webhook delivery.");
                    503
                },
                |answer| answer.status,
            )
        })
    }

    /// Hands a GitHub delivery to the app's GitHub handler (`handleGitHub`): its status, or 503.
    pub fn ingress_github(self: &Arc<Self>, delivery: &GithubDelivery) -> BoxFuture<'static, u16> {
        let answer = self.call_in_order::<StatusAnswer>(
            "ingressGithub",
            json!({ "delivery": github_json(delivery) }),
        );
        Box::pin(async move {
            answer.await.map_or_else(
                |error| {
                    tracing::warn!(error = %error.0, "The app did not take a GitHub delivery.");
                    503
                },
                |answer| answer.status,
            )
        })
    }

    /// Tells the app's GitHub handler that the GitHub route was down while held, from `from` to `to`.
    pub fn ingress_github_offline(self: &Arc<Self>, from: u64, to: u64) -> BoxFuture<'static, ()> {
        let told = self.call_in_order::<Value>(
            "ingressGithubOffline",
            json!({ "from": from, "to": to }),
        );
        Box::pin(async move {
            if let Err(error) = told.await {
                tracing::warn!(error = %error.0, "The time without GitHub events did not reach the app.");
            }
        })
    }
}

/// The app's GitHub handler, over the bridge.
pub struct BridgeGithub(pub Arc<BridgePorts>);

impl GithubHandler for BridgeGithub {
    fn deliver(&self, delivery: GithubDelivery) -> BoxFuture<'static, u16> {
        self.0.ingress_github(&delivery)
    }
    fn offline(&self, from: u64, to: u64) -> BoxFuture<'static, ()> {
        self.0.ingress_github_offline(from, to)
    }
}

/// The relay account is the app's: the sign-in, the tickets, the queue key and the proxy settings.
#[async_trait]
impl RelayAccount for BridgePorts {
    async fn host(&self) -> Result<HostAccess, String> {
        self.call("relayHost", json!({}))
            .await
            .map_err(|error| error.0)
    }
    async fn ticket(&self, host_id: &str) -> Result<Bootstrap, String> {
        self.call("relayTicket", json!({ "hostId": host_id }))
            .await
            .map_err(|error| error.0)
    }
    async fn slack_route(&self, host_id: &str) -> Result<RouteTicket, String> {
        self.call("relaySlackRoute", json!({ "hostId": host_id }))
            .await
            .map_err(|error| error.0)
    }
    async fn discord_route(&self, host_id: &str) -> Result<String, String> {
        self.call("relayDiscordRoute", json!({ "hostId": host_id }))
            .await
            .map_err(|error| error.0)
    }
    async fn webhook_route(&self, host_id: &str) -> Result<String, String> {
        self.call("relayWebhookRoute", json!({ "hostId": host_id }))
            .await
            .map_err(|error| error.0)
    }
    async fn github_route(&self, host_id: &str) -> Result<String, String> {
        self.call("relayGithubRoute", json!({ "hostId": host_id }))
            .await
            .map_err(|error| error.0)
    }
    async fn telegram_route(&self, host_id: &str) -> Option<RouteTicket> {
        match self
            .call::<Option<RouteTicket>>("relayTelegramRoute", json!({ "hostId": host_id }))
            .await
        {
            Ok(route) => route,
            Err(error) => {
                tracing::warn!(error = %error.0, "The Telegram route ticket is not available. The socket opens again later for Telegram.");
                None
            }
        }
    }
    async fn queue_key(&self) -> Option<String> {
        self.call::<Option<String>>("relayQueueKey", json!({}))
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(error = %error.0, "The ingress queue key could not be read.");
                None
            })
    }
    async fn open_queued(&self, host_id: &str, sealed: &str) -> Option<Value> {
        self.call::<Option<Value>>(
            "relayOpenQueued",
            json!({ "hostId": host_id, "sealed": sealed }),
        )
        .await
        .unwrap_or(None)
        .filter(|value| !value.is_null())
    }
    async fn resolve_proxy(&self, url: &str) -> String {
        self.call::<String>("relayProxy", json!({ "url": url }))
            .await
            .unwrap_or_else(|_| {
                tracing::warn!(
                    "CodeBot could not read the proxy settings. Signal connects directly."
                );
                "DIRECT".into()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discord::api::{DiscordDelivery, DiscordInboundInteraction};

    #[test]
    fn deliveries_go_both_ways() {
        let deliveries = [
            IngressDelivery::Slack {
                kind: SlackDeliveryKind::Interactivity,
                retry_num: Some(2),
                body: b"payload=%7B%7D".to_vec(),
            },
            IngressDelivery::Slack {
                kind: SlackDeliveryKind::Events,
                retry_num: None,
                body: Vec::new(),
            },
            IngressDelivery::Discord(DiscordDelivery::Removed),
            IngressDelivery::Discord(DiscordDelivery::Interaction {
                interaction: DiscordInboundInteraction {
                    id: "1".into(),
                    channel_id: "2".into(),
                    message_id: "3".into(),
                    reply_to_id: None,
                    user_id: "4".into(),
                    custom_id: "codebot:stop".into(),
                },
            }),
            IngressDelivery::Telegram {
                bot_id: "12".into(),
                body: vec![0, 159, 255],
                linked: true,
            },
        ];
        for (index, delivery) in deliveries.into_iter().enumerate() {
            let queued = index % 2 == 0;
            let value = delivery_json(&delivery, queued);
            assert_eq!(
                delivery_from_json(&value),
                Ok((delivery, queued)),
                "{value}"
            );
        }
        assert_eq!(
            delivery_json(
                &IngressDelivery::Telegram {
                    bot_id: "12".into(),
                    body: b"{}".to_vec(),
                    linked: false
                },
                false
            ),
            json!({"platform": "telegram", "botId": "12", "bodyBase64": "e30=", "linked": false, "queued": false})
        );
        for wrong in [
            json!({"platform": "whatsapp"}),
            json!({"platform": "slack", "kind": "events", "retryNum": -1, "bodyBase64": "e30="}),
            json!({"platform": "slack", "kind": "other", "retryNum": null, "bodyBase64": "e30="}),
            json!({"platform": "discord", "delivery": {"kind": "unknown"}}),
            json!({"platform": "telegram", "bodyBase64": "e30="}),
            json!({"platform": "telegram", "botId": "1", "bodyBase64": "e30=", "queued": "yes"}),
        ] {
            assert!(delivery_from_json(&wrong).is_err(), "{wrong}");
        }
    }
}
