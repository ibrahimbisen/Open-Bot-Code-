//! Direct mode: the Discord gateway (websocket) with the bot token on this computer, no relay.
//!
//! [`DiscordGateway::run`] keeps one gateway session alive (HELLO, IDENTIFY or RESUME, heartbeats, reconnects) and
//! hands what the relay would have delivered to the transport: messages that mention the bot or reply to it,
//! button clicks, and the removal of the bot from the server. It starts no task: everything runs in `run`.
use super::api::DiscordDelivery;
use super::normalize::{inbound_interaction, inbound_message};
use super::rest::DiscordRest;
use crate::backoff::{Backoff, ClientEnd};
use crate::types::{IngressDelivery, IngressState, MessagingTransport};
use crate::ws::{Message, WsStream, connect};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

pub const DISCORD_GATEWAY_URL: &str = "wss://gateway.discord.gg/?v=10&encoding=json";
/// `GUILDS` and `GUILD_MESSAGES`. No privileged intent: Discord gives the text of the messages that mention the bot.
const INTENTS: u64 = 1 | (1 << 9);
const ACK_TIMEOUT: Duration = Duration::from_secs(2);
const FATAL_CLOSE_CODES: [u16; 6] = [4004, 4010, 4011, 4012, 4013, 4014];

#[derive(Debug, Clone)]
pub struct GatewayOptions {
    pub url: String,
    /// The first wait after a failed session. It doubles after each failure, up to `max_retry_delay`.
    pub retry_delay: Duration,
    pub max_retry_delay: Duration,
}

impl Default for GatewayOptions {
    fn default() -> Self {
        Self {
            url: DISCORD_GATEWAY_URL.to_string(),
            retry_delay: Duration::from_secs(2),
            max_retry_delay: crate::backoff::DEFAULT_MAX_DELAY,
        }
    }
}

pub type StateReport = Arc<dyn Fn(IngressState) + Send + Sync>;

pub struct DiscordGateway {
    token: String,
    guild_id: String,
    rest: Arc<DiscordRest>,
    transport: Arc<dyn MessagingTransport>,
    report: StateReport,
    options: GatewayOptions,
}

#[derive(Default)]
struct Session {
    id: Option<String>,
    resume_url: Option<String>,
    sequence: Option<u64>,
    bot_id: Option<String>,
    /// READY or RESUMED arrived in the current connection.
    online: bool,
}

enum Ended {
    Cancelled,
    /// The session may be resumed.
    Reconnect,
    /// The session is gone: identify again.
    Restart,
    /// The token or the intents are refused: retrying does not help.
    Fatal(u16),
}

impl DiscordGateway {
    pub fn new(
        token: &str,
        guild_id: &str,
        rest: Arc<DiscordRest>,
        transport: Arc<dyn MessagingTransport>,
        report: StateReport,
        options: GatewayOptions,
    ) -> Self {
        Self {
            token: token.into(),
            guild_id: guild_id.into(),
            rest,
            transport,
            report,
            options,
        }
    }

    /// Runs until cancelled, or until Discord refuses the token (the transport then gets a `Removed` delivery).
    pub async fn run(&self, cancel: CancellationToken) -> ClientEnd {
        let mut session = Session::default();
        let mut backoff = Backoff::new(self.options.retry_delay, self.options.max_retry_delay);
        loop {
            (self.report)(IngressState::Connecting);
            session.online = false;
            let url = session
                .resume_url
                .clone()
                .unwrap_or_else(|| self.options.url.clone());
            let ended = match connect(&url).await {
                Ok(socket) => self.session(socket, &mut session, &cancel).await,
                Err(error) => {
                    tracing::warn!("discord gateway: {error}");
                    // The resume address may be gone: the next try uses the main address and identifies again.
                    if session.resume_url.take().is_some() {
                        session.id = None;
                        session.sequence = None;
                    }
                    Ended::Reconnect
                }
            };
            (self.report)(IngressState::Unavailable);
            if session.online {
                backoff.reset();
            }
            match ended {
                Ended::Cancelled => return ClientEnd::Cancelled,
                Ended::Fatal(code) => {
                    tracing::warn!("discord gateway closed for good: {code}");
                    self.transport
                        .deliver(IngressDelivery::Discord(DiscordDelivery::Removed))
                        .await;
                    return ClientEnd::Refused;
                }
                Ended::Restart => {
                    session = Session {
                        bot_id: session.bot_id.take(),
                        online: session.online,
                        ..Session::default()
                    }
                }
                Ended::Reconnect => {}
            }
            tokio::select! {
                () = cancel.cancelled() => return ClientEnd::Cancelled,
                () = tokio::time::sleep(backoff.next_delay()) => {}
            }
        }
    }

    async fn send(socket: &mut WsStream, value: Value) -> bool {
        socket.send(Message::text(value.to_string())).await.is_ok()
    }

    async fn session(
        &self,
        mut socket: WsStream,
        session: &mut Session,
        cancel: &CancellationToken,
    ) -> Ended {
        let mut heartbeat: Option<tokio::time::Interval> = None;
        let mut acknowledged = true;
        let mut resumed = false;
        loop {
            let beat = async {
                match heartbeat.as_mut() {
                    Some(interval) => {
                        interval.tick().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                () = cancel.cancelled() => {
                    let _ = socket.close(None).await;
                    return Ended::Cancelled;
                }
                () = beat => {
                    if !acknowledged {
                        let _ = socket.close(None).await;
                        return Ended::Reconnect;
                    }
                    acknowledged = false;
                    if !Self::send(&mut socket, json!({"op": 1, "d": session.sequence})).await {
                        return Ended::Reconnect;
                    }
                }
                frame = socket.next() => {
                    let message = match frame {
                        Some(Ok(message)) => message,
                        Some(Err(_)) | None => return Ended::Reconnect,
                    };
                    let text = match message {
                        Message::Text(text) => text,
                        Message::Close(frame) => {
                            let code = frame.map_or(0, |f| u16::from(f.code));
                            return if FATAL_CLOSE_CODES.contains(&code) { Ended::Fatal(code) }
                                else if code == 4007 || code == 4009 { Ended::Restart } else { Ended::Reconnect };
                        }
                        _ => continue,
                    };
                    let Ok(event) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                    if let Some(sequence) = event.get("s").and_then(Value::as_u64) {
                        session.sequence = Some(sequence);
                    }
                    match event.get("op").and_then(Value::as_u64) {
                        Some(10) => {
                            let milliseconds = event["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250).max(10);
                            let period = Duration::from_millis(milliseconds);
                            let mut interval = tokio::time::interval_at(Instant::now() + period / 2, period);
                            interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
                            heartbeat = Some(interval);
                            let hello = match (&session.id, session.sequence) {
                                (Some(id), Some(sequence)) => {
                                    resumed = true;
                                    json!({"op": 6, "d": {"token": self.token, "session_id": id, "seq": sequence}})
                                }
                                _ => json!({"op": 2, "d": {
                                    "token": self.token, "intents": INTENTS,
                                    "properties": {"os": std::env::consts::OS, "browser": "codebot", "device": "codebot"}
                                }}),
                            };
                            if !Self::send(&mut socket, hello).await {
                                return Ended::Reconnect;
                            }
                        }
                        Some(11) => acknowledged = true,
                        Some(1) => {
                            if !Self::send(&mut socket, json!({"op": 1, "d": session.sequence})).await {
                                return Ended::Reconnect;
                            }
                        }
                        Some(7) => {
                            let _ = socket.close(None).await;
                            return Ended::Reconnect;
                        }
                        Some(9) => {
                            let _ = socket.close(None).await;
                            return if event["d"].as_bool() == Some(true) && resumed { Ended::Reconnect } else { Ended::Restart };
                        }
                        Some(0) => self.dispatch(&event, session).await,
                        _ => {}
                    }
                }
            }
        }
    }

    async fn dispatch(&self, event: &Value, session: &mut Session) {
        let data = &event["d"];
        match event["t"].as_str() {
            Some("READY") => {
                session.id = data["session_id"].as_str().map(str::to_string);
                session.resume_url = data["resume_gateway_url"]
                    .as_str()
                    .map(|u| format!("{u}/?v=10&encoding=json"));
                session.bot_id = data["user"]["id"].as_str().map(str::to_string);
                session.online = true;
                (self.report)(IngressState::Online);
            }
            Some("RESUMED") => {
                session.online = true;
                (self.report)(IngressState::Online);
            }
            Some("GUILD_DELETE") => {
                if data["id"].as_str() == Some(self.guild_id.as_str())
                    && data["unavailable"].as_bool() != Some(true)
                {
                    self.transport
                        .deliver(IngressDelivery::Discord(DiscordDelivery::Removed))
                        .await;
                }
            }
            Some("MESSAGE_CREATE") => {
                if data["guild_id"].as_str() != Some(self.guild_id.as_str()) {
                    return;
                }
                let bot_id = session.bot_id.as_deref().unwrap_or("");
                if data["author"]["bot"].as_bool() == Some(true)
                    || data["author"]["id"].as_str() == Some(bot_id)
                {
                    return;
                }
                let mentions_bot = data["mentions"]
                    .as_array()
                    .is_some_and(|users| users.iter().any(|u| u["id"].as_str() == Some(bot_id)));
                let replies_to_bot =
                    data["referenced_message"]["author"]["id"].as_str() == Some(bot_id);
                if !(mentions_bot || replies_to_bot) {
                    return;
                }
                if let Some(message) = inbound_message(data) {
                    self.transport
                        .deliver(IngressDelivery::Discord(DiscordDelivery::Message {
                            message,
                        }))
                        .await;
                }
            }
            Some("INTERACTION_CREATE") => {
                if data["guild_id"].as_str() != Some(self.guild_id.as_str()) {
                    return;
                }
                let (Some(interaction), Some(id), Some(token)) = (
                    inbound_interaction(data),
                    data["id"].as_str(),
                    data["token"].as_str(),
                ) else {
                    return;
                };
                self.rest.remember_interaction(id, token);
                let _ = tokio::time::timeout(ACK_TIMEOUT, self.rest.acknowledge(id, token)).await;
                self.transport
                    .deliver(IngressDelivery::Discord(DiscordDelivery::Interaction {
                        interaction,
                    }))
                    .await;
            }
            _ => {}
        }
    }
}
