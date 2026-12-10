//! The frames of the signal socket that the ingress uses (`packages/contracts/src/signal-protocol/messages.ts`) and
//! the strict decoder of the server's frames (`decode.ts`). A frame that breaks the contract is [`Invalid`] (the
//! ingress then closes the socket with 1002); a frame of an unknown type is `None`.
use crate::discord::api::{DiscordDelivery, decode_discord_delivery};
use crate::js::utf16_len;
use crate::telegram::gateway::TelegramCallResult;
use crate::types::SlackDeliveryKind;
use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

pub const SIGNAL_PROTOCOL_VERSION: u64 = 1;
pub const SLACK_DELIVERY_BODY_BYTES_LIMIT: usize = 64 * 1024;
pub const SLACK_DELIVERY_RESPONSE_BYTES_LIMIT: usize = 4 * 1024;
pub const WEBHOOK_DELIVERY_BODY_BYTES_LIMIT: usize = 64 * 1024;
pub const GITHUB_DELIVERY_BODY_BYTES_LIMIT: usize = 512 * 1024;
pub const QUEUED_DELIVERY_SEALED_LIMIT: usize = 512 * 1024;
pub const TELEGRAM_UPDATE_BYTES_LIMIT: usize = 64 * 1024;
pub const DISCORD_ROUTE_GUILDS_LIMIT: usize = 32;
pub const TELEGRAM_CAPABILITY: &str = "telegram";
pub const INGRESS_QUEUE_CAPABILITY: &str = "ingress-queue";
pub const STANDARD_WEBHOOKS_FORMAT: &str = "standard-webhooks";
pub const DISCORD_API_PATH: &str = "/v1/discord/api";
pub const TELEGRAM_FILES_PATH: &str = "/v1/telegram/files";
pub const TELEGRAM_UPLOADS_PATH: &str = "/v1/telegram/uploads";

/// The answer of a `telegram-call`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelegramAnswer {
    Done(TelegramCallResult),
    Failed {
        error_code: i64,
        description: String,
        retry_after: Option<u64>,
    },
}

/// The server frames the ingress acts on. The rest of the contract (WebRTC signalling, account notices) decodes to
/// [`ServerMessage::Other`]: checked, then ignored.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    Ready {
        capabilities: Vec<String>,
    },
    Error {
        code: String,
    },
    SlackDelivery {
        request_id: String,
        team_id: String,
        kind: SlackDeliveryKind,
        retry_num: Option<u32>,
        body: Vec<u8>,
    },
    TelegramDelivery {
        bot_id: String,
        chat_id: String,
        body: Vec<u8>,
        linked: bool,
    },
    TelegramCallResult {
        request_id: String,
        answer: TelegramAnswer,
    },
    DiscordSession {
        token: String,
        guilds: Vec<String>,
    },
    DiscordDelivery {
        guild_id: String,
        /// Boxed: a Discord delivery is far larger than the other frames.
        delivery: Box<DiscordDelivery>,
    },
    QueuedDelivery {
        id: String,
        sealed: String,
    },
    WebhookReady,
    GithubReady,
    WebhookDelivery {
        request_id: String,
        route_id: String,
        delivery_id: String,
        timestamp: String,
        signature: String,
        body: Vec<u8>,
        /// [`STANDARD_WEBHOOKS_FORMAT`] when the relay sent it; none for the CodeBot signature.
        format: Option<String>,
    },
    GithubDelivery {
        request_id: String,
        event: String,
        delivery_id: String,
        body: Vec<u8>,
    },
    Other,
}

impl ServerMessage {
    /// The route of a delivery that can be queued (`queuedRoute` of `signal-ingress.ts`).
    pub fn queued_route(&self) -> Option<String> {
        match self {
            Self::SlackDelivery { team_id, .. } => Some(format!("slack:{team_id}")),
            Self::DiscordDelivery { guild_id, .. } => Some(format!("discord:{guild_id}")),
            Self::TelegramDelivery { chat_id, .. } => Some(format!("telegram:{chat_id}")),
            _ => None,
        }
    }
}

/// "Signal returned an invalid message."
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invalid;

type Decoded<T> = Result<T, Invalid>;

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("pattern")
}

static BASE64_TEXT: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9+/]*={0,2}$"));
static SEALED_TEXT: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9_-]+$"));
static TELEGRAM_BOT_ID: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[0-9]{1,20}$"));
static TELEGRAM_CHAT_ID: LazyLock<Regex> = LazyLock::new(|| pattern(r"^-?[0-9]{1,20}$"));
static WEBHOOK_ROUTE_ID: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9_-]{1,128}$"));
static WEBHOOK_TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[0-9]{1,12}$"));
static WEBHOOK_DELIVERY_ID: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,255}$"));
static WEBHOOK_SIGNATURE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^sha256=[A-Fa-f0-9]{64}$"));
static STANDARD_WEBHOOK_SIGNATURE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^[a-z0-9]{1,8},[A-Za-z0-9+/=]{1,128}(?: [a-z0-9]{1,8},[A-Za-z0-9+/=]{1,128}){0,7}$")
});
static GITHUB_EVENT: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[a-z_]{1,64}$"));
static GITHUB_DELIVERY_ID: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9-]{1,64}$"));

/// Decodes base64 the way `Buffer.from(text, "base64")` does for text the contract allows: padding optional,
/// trailing bits ignored, a last lone character dropped.
pub fn decode_base64(text: &str) -> Vec<u8> {
    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let mut core = text.trim_end_matches('=');
    if core.len() % 4 == 1 {
        core = &core[..core.len() - 1];
    }
    LENIENT.decode(core).unwrap_or_default()
}

pub fn encode_base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn record(value: &Value) -> Decoded<&Map<String, Value>> {
    value.as_object().ok_or(Invalid)
}

fn text(value: Option<&Value>) -> Decoded<String> {
    value
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or(Invalid)
}

fn identifier(value: Option<&Value>) -> Decoded<String> {
    let candidate = text(value)?;
    if candidate.is_empty() {
        return Err(Invalid);
    }
    Ok(candidate)
}

/// `Number.isInteger`: a JSON number with no fraction (`1.0` counts).
fn integer(value: Option<&Value>) -> Decoded<i64> {
    let number = value.ok_or(Invalid)?;
    if let Some(whole) = number.as_i64() {
        return Ok(whole);
    }
    if let Some(whole) = number.as_u64() {
        return i64::try_from(whole).map_err(|_| Invalid);
    }
    match number.as_f64() {
        Some(float) if float.fract() == 0.0 && float.abs() <= 9_007_199_254_740_991.0 => {
            Ok(float as i64)
        }
        _ => Err(Invalid),
    }
}

fn non_negative(value: Option<&Value>) -> Decoded<u64> {
    let candidate = integer(value)?;
    u64::try_from(candidate).map_err(|_| Invalid)
}

fn positive(value: Option<&Value>) -> Decoded<i64> {
    let candidate = integer(value)?;
    if candidate <= 0 {
        return Err(Invalid);
    }
    Ok(candidate)
}

fn flag(value: Option<&Value>) -> Decoded<bool> {
    value.and_then(Value::as_bool).ok_or(Invalid)
}

fn matching(value: Option<&Value>, pattern: &Regex) -> Decoded<String> {
    let candidate = text(value)?;
    if !pattern.is_match(&candidate) {
        return Err(Invalid);
    }
    Ok(candidate)
}

fn delivery_body(value: Option<&Value>, bytes_limit: usize) -> Decoded<Vec<u8>> {
    let candidate = text(value)?;
    if candidate.len() > bytes_limit.div_ceil(3) * 4 || !BASE64_TEXT.is_match(&candidate) {
        return Err(Invalid);
    }
    Ok(decode_base64(&candidate))
}

fn list(value: Option<&Value>, limit: usize) -> Decoded<Vec<String>> {
    let items = value.and_then(Value::as_array).ok_or(Invalid)?;
    if items.len() > limit {
        return Err(Invalid);
    }
    items.iter().map(|item| identifier(Some(item))).collect()
}

/// `null`, or the check.
fn nullable<T>(
    value: Option<&Value>,
    check: impl FnOnce(Option<&Value>) -> Decoded<T>,
) -> Decoded<Option<T>> {
    match value {
        Some(Value::Null) => Ok(None),
        other => check(other).map(Some),
    }
}

/// Absent, or the check.
fn optional<T>(
    value: Option<&Value>,
    check: impl FnOnce(Option<&Value>) -> Decoded<T>,
) -> Decoded<Option<T>> {
    match value {
        None => Ok(None),
        other => check(other).map(Some),
    }
}

fn channel(value: Option<&Value>) -> Decoded<()> {
    match value.and_then(Value::as_str) {
        Some("team" | "remote-desktop") => Ok(()),
        _ => Err(Invalid),
    }
}

fn ice_servers(value: Option<&Value>) -> Decoded<()> {
    for server in value.and_then(Value::as_array).ok_or(Invalid)? {
        let server = record(server)?;
        match server.get("urls") {
            Some(Value::String(_)) => {}
            other => {
                for url in other.and_then(Value::as_array).ok_or(Invalid)? {
                    text(Some(url))?;
                }
            }
        }
        optional(server.get("username"), text)?;
        optional(server.get("credential"), text)?;
    }
    Ok(())
}

fn telegram_result(value: Option<&Value>) -> Decoded<TelegramCallResult> {
    let item = record(value.ok_or(Invalid)?)?;
    Ok(TelegramCallResult {
        message_id: optional(item.get("messageId"), integer)?,
        bot_id: optional(item.get("botId"), |v| matching(v, &TELEGRAM_BOT_ID))?,
        username: optional(item.get("username"), identifier)?,
        file_token: optional(item.get("fileToken"), identifier)?,
        file_size: optional(item.get("fileSize"), non_negative)?,
        upload_token: optional(item.get("uploadToken"), identifier)?,
    })
}

/// `decodeSignalServerMessage`.
pub fn decode_server_message(value: &Value) -> Decoded<Option<ServerMessage>> {
    let item = record(value)?;
    let version_ok = item
        .get("version")
        .is_some_and(|v| integer(Some(v)) == Ok(SIGNAL_PROTOCOL_VERSION as i64));
    let Some(kind) = item.get("type").and_then(Value::as_str) else {
        return Err(Invalid);
    };
    if !version_ok {
        return Err(Invalid);
    }
    let field = |name: &str| item.get(name);
    let message = match kind {
        "account-profile-changed" | "account-servers-changed" => ServerMessage::Other,
        "ready" => {
            nullable(field("connectionId"), identifier)?;
            identifier(field("resumeToken"))?;
            ice_servers(field("iceServers"))?;
            let capabilities = optional(field("capabilities"), |v| list(v, 32))?;
            optional(field("reconnectGraceMs"), |v| {
                let ms = integer(v)?;
                if !(0..=86_400_000).contains(&ms) {
                    return Err(Invalid);
                }
                Ok(ms)
            })?;
            ServerMessage::Ready {
                capabilities: capabilities.unwrap_or_default(),
            }
        }
        "host-waiting" => {
            identifier(field("resumeToken"))?;
            ServerMessage::Other
        }
        "peer-ready" => {
            for name in ["connectionId", "sessionId", "userId", "membershipId"] {
                identifier(field(name))?;
            }
            match field("role").and_then(Value::as_str) {
                Some("owner" | "admin" | "member") => {}
                _ => return Err(Invalid),
            }
            positive(field("sessionExpiresAt"))?;
            flag(field("resumed"))?;
            ServerMessage::Other
        }
        "error" => {
            let code = identifier(field("code"))?;
            text(field("message"))?;
            optional(field("connectionId"), identifier)?;
            ServerMessage::Error { code }
        }
        "offer" | "answer" => {
            identifier(field("connectionId"))?;
            channel(field("channel"))?;
            identifier(field("sdp"))?;
            ServerMessage::Other
        }
        "ice-candidate" => {
            identifier(field("connectionId"))?;
            channel(field("channel"))?;
            identifier(field("candidate"))?;
            nullable(field("sdpMid"), identifier)?;
            nullable(field("sdpMLineIndex"), non_negative)?;
            ServerMessage::Other
        }
        "ice-restart" => {
            identifier(field("connectionId"))?;
            channel(field("channel"))?;
            ServerMessage::Other
        }
        "turn-refresh" => {
            nullable(field("connectionId"), identifier)?;
            ServerMessage::Other
        }
        "disconnect" => {
            identifier(field("connectionId"))?;
            ServerMessage::Other
        }
        "slack-delivery" => {
            let request_id = identifier(field("requestId"))?;
            let team_id = identifier(field("teamId"))?;
            let kind = match field("kind").and_then(Value::as_str) {
                Some("events") => SlackDeliveryKind::Events,
                Some("interactivity") => SlackDeliveryKind::Interactivity,
                _ => return Err(Invalid),
            };
            let retry_num = nullable(field("retryNum"), non_negative)?;
            nullable(field("retryReason"), identifier)?;
            let body = delivery_body(field("bodyBase64"), SLACK_DELIVERY_BODY_BYTES_LIMIT)?;
            ServerMessage::SlackDelivery {
                request_id,
                team_id,
                kind,
                retry_num: retry_num.map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
                body,
            }
        }
        "webhook-delivery" => {
            let standard = match field("format") {
                None => false,
                Some(Value::String(format)) if format == STANDARD_WEBHOOKS_FORMAT => true,
                _ => return Err(Invalid),
            };
            let request_id = identifier(field("requestId"))?;
            let route_id = matching(field("routeId"), &WEBHOOK_ROUTE_ID)?;
            let timestamp = matching(field("timestamp"), &WEBHOOK_TIMESTAMP)?;
            let delivery_id = matching(field("deliveryId"), &WEBHOOK_DELIVERY_ID)?;
            let pattern = if standard {
                &*STANDARD_WEBHOOK_SIGNATURE
            } else {
                &*WEBHOOK_SIGNATURE
            };
            let signature = matching(field("signature"), pattern)?;
            let body = delivery_body(field("bodyBase64"), WEBHOOK_DELIVERY_BODY_BYTES_LIMIT)?;
            ServerMessage::WebhookDelivery {
                request_id,
                route_id,
                delivery_id,
                timestamp,
                signature,
                body,
                format: standard.then(|| STANDARD_WEBHOOKS_FORMAT.to_string()),
            }
        }
        "discord-session" => ServerMessage::DiscordSession {
            token: identifier(field("token"))?,
            guilds: list(field("guilds"), DISCORD_ROUTE_GUILDS_LIMIT)?,
        },
        "webhook-ready" => ServerMessage::WebhookReady,
        "github-ready" => ServerMessage::GithubReady,
        "github-delivery" => ServerMessage::GithubDelivery {
            request_id: identifier(field("requestId"))?,
            event: matching(field("event"), &GITHUB_EVENT)?,
            delivery_id: matching(field("deliveryId"), &GITHUB_DELIVERY_ID)?,
            body: delivery_body(field("bodyBase64"), GITHUB_DELIVERY_BODY_BYTES_LIMIT)?,
        },
        "discord-delivery" => {
            let guild_id = identifier(field("guildId"))?;
            let delivery =
                decode_discord_delivery(field("delivery").ok_or(Invalid)?).map_err(|_| Invalid)?;
            ServerMessage::DiscordDelivery {
                guild_id,
                delivery: Box::new(delivery),
            }
        }
        "queued-delivery" => {
            let sealed = text(field("sealed"))?;
            if sealed.is_empty()
                || sealed.len() > QUEUED_DELIVERY_SEALED_LIMIT
                || !SEALED_TEXT.is_match(&sealed)
            {
                return Err(Invalid);
            }
            ServerMessage::QueuedDelivery {
                id: identifier(field("id"))?,
                sealed,
            }
        }
        "telegram-delivery" => {
            let linked = match field("linked") {
                None => false,
                Some(Value::Bool(true)) => true,
                Some(_) => return Err(Invalid),
            };
            ServerMessage::TelegramDelivery {
                bot_id: matching(field("botId"), &TELEGRAM_BOT_ID)?,
                chat_id: matching(field("chatId"), &TELEGRAM_CHAT_ID)?,
                body: delivery_body(field("bodyBase64"), TELEGRAM_UPDATE_BYTES_LIMIT)?,
                linked,
            }
        }
        "telegram-call-result" => {
            let request_id = identifier(field("requestId"))?;
            let answer = match field("ok") {
                Some(Value::Bool(true)) => TelegramAnswer::Done(telegram_result(field("result"))?),
                Some(Value::Bool(false)) => TelegramAnswer::Failed {
                    error_code: integer(field("errorCode"))?,
                    description: clip_utf16(&text(field("description"))?, 256),
                    retry_after: optional(field("retryAfter"), non_negative)?,
                },
                _ => return Err(Invalid),
            };
            ServerMessage::TelegramCallResult { request_id, answer }
        }
        _ => return Ok(None),
    };
    Ok(Some(message))
}

/// `text.slice(0, limit)` in UTF-16 units, without cutting a character in two.
pub fn clip_utf16(text: &str, limit: usize) -> String {
    if utf16_len(text) <= limit {
        return text.to_string();
    }
    let mut used = 0;
    let mut out = String::new();
    for c in text.chars() {
        used += c.len_utf16();
        if used > limit {
            break;
        }
        out.push(c);
    }
    out
}

/// The route tickets of a `hello`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HelloRoutes {
    pub slack: Option<String>,
    pub discord: Option<String>,
    pub webhook: Option<String>,
    pub telegram: Option<String>,
    pub github: Option<String>,
}

/// `hello` (peer `ingress`). Keys in the order of `signal-ingress.ts`.
pub fn hello(token: &str, routes: &HelloRoutes, queue_key: Option<&str>) -> String {
    let mut frame = Map::new();
    frame.insert("type".into(), json!("hello"));
    frame.insert("version".into(), json!(SIGNAL_PROTOCOL_VERSION));
    frame.insert("peer".into(), json!("ingress"));
    frame.insert("token".into(), json!(token));
    if let Some(ticket) = &routes.slack {
        frame.insert("slackRoute".into(), json!(ticket));
    }
    if let Some(ticket) = &routes.discord {
        frame.insert("discordRoute".into(), json!(ticket));
    }
    if let Some(ticket) = &routes.webhook {
        frame.insert("webhookRoute".into(), json!(ticket));
    }
    if let Some(ticket) = &routes.telegram {
        frame.insert("telegramRoute".into(), json!(ticket));
    }
    if let Some(ticket) = &routes.github {
        frame.insert("githubRoute".into(), json!(ticket));
    }
    if let Some(key) = queue_key {
        frame.insert("queueKey".into(), json!(key));
    }
    frame.insert("webhookFormats".into(), json!([STANDARD_WEBHOOKS_FORMAT]));
    Value::Object(frame).to_string()
}

/// `slack-delivery-result`. The body goes back only when it has a content type and fits the limit.
pub fn slack_result(
    request_id: &str,
    status: u16,
    content_type: Option<&str>,
    body: Option<&str>,
) -> String {
    let mut frame = Map::new();
    frame.insert("type".into(), json!("slack-delivery-result"));
    frame.insert("version".into(), json!(SIGNAL_PROTOCOL_VERSION));
    frame.insert("requestId".into(), json!(request_id));
    frame.insert("status".into(), json!(status));
    if let (Some(content_type), Some(body)) = (content_type, body)
        && utf16_len(body) <= SLACK_DELIVERY_RESPONSE_BYTES_LIMIT
    {
        frame.insert("contentType".into(), json!(content_type));
        frame.insert("body".into(), json!(body));
    }
    Value::Object(frame).to_string()
}

/// `webhook-delivery-result` or `github-delivery-result` (`kind` is `webhook` or `github`).
pub fn route_result(kind: &str, request_id: &str, status: u16) -> String {
    json!({
        "type": format!("{kind}-delivery-result"),
        "version": SIGNAL_PROTOCOL_VERSION,
        "requestId": request_id,
        "status": status,
    })
    .to_string()
}

pub fn telegram_call(request_id: &str, bot_id: &str, method: &str, params: &Value) -> String {
    json!({
        "type": "telegram-call",
        "version": SIGNAL_PROTOCOL_VERSION,
        "requestId": request_id,
        "botId": bot_id,
        "method": method,
        "params": params,
    })
    .to_string()
}

pub fn queued_ack(id: &str) -> String {
    json!({"type": "queued-delivery-ack", "version": SIGNAL_PROTOCOL_VERSION, "id": id}).to_string()
}

/// The HTTP origin of the signal service (`signalHttpOrigin`): `ws:` becomes `http:`, anything else `https:`.
pub fn signal_http_origin(signal_url: &str) -> Option<String> {
    let mut url = url::Url::parse(signal_url).ok()?;
    let scheme = if url.scheme() == "ws" {
        "http"
    } else {
        "https"
    };
    url.set_scheme(scheme).ok()?;
    Some(url.origin().ascii_serialization())
}

/// The Discord API address next to the signal socket (`discordApiUrl`).
pub fn discord_api_url(signal_url: &str) -> Option<String> {
    let mut url = url::Url::parse(signal_url).ok()?;
    let scheme = if url.scheme() == "ws" {
        "http"
    } else {
        "https"
    };
    url.set_scheme(scheme).ok()?;
    url.set_path(DISCORD_API_PATH);
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

/// The proxy for the socket from Chromium's proxy rules (`proxyUrlFromRules`): the first `PROXY host:port` or
/// `HTTPS host:port` before a `DIRECT`.
pub fn proxy_url_from_rules(rules: &str) -> Option<String> {
    static RULE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(PROXY|HTTPS)\s+(\S+)$"));
    for rule in rules.split(';').map(crate::js::js_trim) {
        if rule == "DIRECT" {
            return None;
        }
        if let Some(captures) = RULE.captures(rule) {
            let scheme = if &captures[1] == "HTTPS" {
                "https"
            } else {
                "http"
            };
            let candidate = format!("{scheme}://{}", &captures[2]);
            if url::Url::parse(&candidate).is_ok() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(value: Value) -> Decoded<Option<ServerMessage>> {
        decode_server_message(&value)
    }

    #[test]
    fn ready_and_capabilities() {
        let ready = json!({"type": "ready", "version": 1, "connectionId": null, "resumeToken": "r", "iceServers": [{"urls": ["turn:a"], "username": "u"}], "capabilities": ["telegram", "ingress-queue"]});
        assert_eq!(
            decode(ready),
            Ok(Some(ServerMessage::Ready {
                capabilities: vec!["telegram".into(), "ingress-queue".into()]
            }))
        );
        let plain = json!({"type": "ready", "version": 1.0, "connectionId": null, "resumeToken": "r", "iceServers": []});
        assert_eq!(
            decode(plain),
            Ok(Some(ServerMessage::Ready {
                capabilities: vec![]
            }))
        );
        assert_eq!(
            decode(
                json!({"type": "ready", "version": 1, "connectionId": null, "resumeToken": "", "iceServers": []})
            ),
            Err(Invalid)
        );
        assert_eq!(
            decode(
                json!({"type": "ready", "version": 1, "connectionId": null, "resumeToken": "r", "iceServers": [], "reconnectGraceMs": -1})
            ),
            Err(Invalid)
        );
    }

    #[test]
    fn envelope() {
        assert_eq!(decode(json!({"type": "ready", "version": 2})), Err(Invalid));
        assert_eq!(decode(json!({"version": 1})), Err(Invalid));
        assert_eq!(decode(json!([])), Err(Invalid));
        assert_eq!(
            decode(json!({"type": "something-new", "version": 1})),
            Ok(None)
        );
        assert_eq!(
            decode(json!({"type": "account-servers-changed", "version": 1})),
            Ok(Some(ServerMessage::Other))
        );
    }

    #[test]
    fn slack_delivery() {
        let frame = json!({"type": "slack-delivery", "version": 1, "requestId": "q", "teamId": "T1", "kind": "events", "retryNum": 2, "retryReason": null, "bodyBase64": encode_base64(b"{\"a\":1}")});
        assert_eq!(
            decode(frame),
            Ok(Some(ServerMessage::SlackDelivery {
                request_id: "q".into(),
                team_id: "T1".into(),
                kind: SlackDeliveryKind::Events,
                retry_num: Some(2),
                body: b"{\"a\":1}".to_vec(),
            }))
        );
        let bad_kind = json!({"type": "slack-delivery", "version": 1, "requestId": "q", "teamId": "T1", "kind": "other", "retryNum": null, "retryReason": null, "bodyBase64": ""});
        assert_eq!(decode(bad_kind), Err(Invalid));
        let bad_body = json!({"type": "slack-delivery", "version": 1, "requestId": "q", "teamId": "T1", "kind": "events", "retryNum": null, "retryReason": null, "bodyBase64": "a*b"});
        assert_eq!(decode(bad_body), Err(Invalid));
        let long = "A".repeat(SLACK_DELIVERY_BODY_BYTES_LIMIT.div_ceil(3) * 4 + 4);
        let too_long = json!({"type": "slack-delivery", "version": 1, "requestId": "q", "teamId": "T1", "kind": "events", "retryNum": null, "retryReason": null, "bodyBase64": long});
        assert_eq!(decode(too_long), Err(Invalid));
    }

    #[test]
    fn telegram_frames() {
        let delivery = json!({"type": "telegram-delivery", "version": 1, "botId": "12", "chatId": "-100", "bodyBase64": "e30=", "linked": true});
        assert_eq!(
            decode(delivery),
            Ok(Some(ServerMessage::TelegramDelivery {
                bot_id: "12".into(),
                chat_id: "-100".into(),
                body: b"{}".to_vec(),
                linked: true
            }))
        );
        assert_eq!(
            decode(
                json!({"type": "telegram-delivery", "version": 1, "botId": "12", "chatId": "-100", "bodyBase64": "", "linked": false})
            ),
            Err(Invalid)
        );
        assert_eq!(
            decode(
                json!({"type": "telegram-delivery", "version": 1, "botId": "x", "chatId": "1", "bodyBase64": ""})
            ),
            Err(Invalid)
        );
        let done = json!({"type": "telegram-call-result", "version": 1, "requestId": "r", "ok": true, "result": {"messageId": 5, "botId": "9", "fileSize": 3}});
        assert_eq!(
            decode(done),
            Ok(Some(ServerMessage::TelegramCallResult {
                request_id: "r".into(),
                answer: TelegramAnswer::Done(TelegramCallResult {
                    message_id: Some(5),
                    bot_id: Some("9".into()),
                    file_size: Some(3),
                    ..TelegramCallResult::default()
                })
            }))
        );
        let failed = json!({"type": "telegram-call-result", "version": 1, "requestId": "r", "ok": false, "errorCode": 429, "description": "x".repeat(300), "retryAfter": 7});
        let Ok(Some(ServerMessage::TelegramCallResult {
            answer:
                TelegramAnswer::Failed {
                    error_code,
                    description,
                    retry_after,
                },
            ..
        })) = decode(failed)
        else {
            panic!("failed answer");
        };
        assert_eq!(
            (error_code, description.len(), retry_after),
            (429, 256, Some(7))
        );
        assert_eq!(
            decode(json!({"type": "telegram-call-result", "version": 1, "requestId": "r"})),
            Err(Invalid)
        );
    }

    #[test]
    fn discord_and_queued_frames() {
        assert_eq!(
            decode(
                json!({"type": "discord-session", "version": 1, "token": "t", "guilds": ["g1", "g2"]})
            ),
            Ok(Some(ServerMessage::DiscordSession {
                token: "t".into(),
                guilds: vec!["g1".into(), "g2".into()]
            }))
        );
        let many: Vec<String> = (0..33).map(|i| format!("g{i}")).collect();
        assert_eq!(
            decode(json!({"type": "discord-session", "version": 1, "token": "t", "guilds": many})),
            Err(Invalid)
        );
        assert_eq!(
            decode(
                json!({"type": "discord-delivery", "version": 1, "guildId": "g", "delivery": {"kind": "removed"}})
            ),
            Ok(Some(ServerMessage::DiscordDelivery {
                guild_id: "g".into(),
                delivery: Box::new(DiscordDelivery::Removed)
            }))
        );
        assert_eq!(
            decode(json!({"type": "queued-delivery", "version": 1, "id": "1", "sealed": "abc_-"})),
            Ok(Some(ServerMessage::QueuedDelivery {
                id: "1".into(),
                sealed: "abc_-".into()
            }))
        );
        assert_eq!(
            decode(json!({"type": "queued-delivery", "version": 1, "id": "1", "sealed": "a+b"})),
            Err(Invalid)
        );
    }

    #[test]
    fn webhook_and_github_frames_are_checked() {
        let webhook = json!({"type": "webhook-delivery", "version": 1, "requestId": "q", "routeId": "r1", "timestamp": "12", "deliveryId": "d", "signature": format!("sha256={}", "a".repeat(64)), "bodyBase64": ""});
        assert_eq!(
            decode(webhook),
            Ok(Some(ServerMessage::WebhookDelivery {
                request_id: "q".into(),
                route_id: "r1".into(),
                delivery_id: "d".into(),
                timestamp: "12".into(),
                signature: format!("sha256={}", "a".repeat(64)),
                body: Vec::new(),
                format: None,
            }))
        );
        let wrong = json!({"type": "webhook-delivery", "version": 1, "requestId": "q", "routeId": "r1", "timestamp": "12", "deliveryId": "d", "signature": "v1,abc", "bodyBase64": ""});
        assert_eq!(decode(wrong), Err(Invalid));
        let standard = json!({"type": "webhook-delivery", "version": 1, "requestId": "q", "routeId": "r1", "timestamp": "12", "deliveryId": "d", "signature": "v1,abc", "bodyBase64": "e30=", "format": "standard-webhooks"});
        let Ok(Some(ServerMessage::WebhookDelivery { format, body, .. })) = decode(standard) else {
            panic!("a standard webhook delivery");
        };
        assert_eq!(format.as_deref(), Some(STANDARD_WEBHOOKS_FORMAT));
        assert_eq!(body, b"{}");
        let other = json!({"type": "webhook-delivery", "version": 1, "requestId": "q", "routeId": "r1", "timestamp": "12", "deliveryId": "d", "signature": "v1,abc", "bodyBase64": "", "format": "other"});
        assert_eq!(decode(other), Err(Invalid));
        let github = json!({"type": "github-delivery", "version": 1, "requestId": "q", "event": "push", "deliveryId": "d-1", "bodyBase64": ""});
        assert_eq!(
            decode(github),
            Ok(Some(ServerMessage::GithubDelivery {
                request_id: "q".into(),
                event: "push".into(),
                delivery_id: "d-1".into(),
                body: Vec::new(),
            }))
        );
    }

    #[test]
    fn signalling_frames_are_checked() {
        assert_eq!(
            decode(
                json!({"type": "offer", "version": 1, "connectionId": "c", "channel": "team", "sdp": "s"})
            ),
            Ok(Some(ServerMessage::Other))
        );
        assert_eq!(
            decode(
                json!({"type": "offer", "version": 1, "connectionId": "c", "channel": "x", "sdp": "s"})
            ),
            Err(Invalid)
        );
        assert_eq!(
            decode(
                json!({"type": "ice-candidate", "version": 1, "connectionId": "c", "channel": "team", "candidate": "a", "sdpMid": null, "sdpMLineIndex": -1})
            ),
            Err(Invalid)
        );
        assert_eq!(
            decode(
                json!({"type": "peer-ready", "version": 1, "connectionId": "c", "sessionId": "s", "userId": "u", "membershipId": "m", "role": "admin", "sessionExpiresAt": 5, "resumed": false})
            ),
            Ok(Some(ServerMessage::Other))
        );
    }

    #[test]
    fn frames_out() {
        let routes = HelloRoutes {
            slack: Some("s".into()),
            discord: None,
            webhook: None,
            telegram: Some("t".into()),
            github: None,
        };
        assert_eq!(
            hello("tok", &routes, Some("key")),
            r#"{"type":"hello","version":1,"peer":"ingress","token":"tok","slackRoute":"s","telegramRoute":"t","queueKey":"key","webhookFormats":["standard-webhooks"]}"#
        );
        let every = HelloRoutes {
            slack: Some("s".into()),
            discord: Some("d".into()),
            webhook: Some("w".into()),
            telegram: Some("t".into()),
            github: Some("g".into()),
        };
        assert_eq!(
            hello("tok", &every, None),
            r#"{"type":"hello","version":1,"peer":"ingress","token":"tok","slackRoute":"s","discordRoute":"d","webhookRoute":"w","telegramRoute":"t","githubRoute":"g","webhookFormats":["standard-webhooks"]}"#
        );
        assert_eq!(
            slack_result("q", 200, Some("application/json"), Some("{}")),
            r#"{"type":"slack-delivery-result","version":1,"requestId":"q","status":200,"contentType":"application/json","body":"{}"}"#
        );
        let big = "x".repeat(SLACK_DELIVERY_RESPONSE_BYTES_LIMIT + 1);
        assert_eq!(
            slack_result("q", 200, Some("text/plain"), Some(&big)),
            r#"{"type":"slack-delivery-result","version":1,"requestId":"q","status":200}"#
        );
        assert_eq!(
            queued_ack("7"),
            r#"{"type":"queued-delivery-ack","version":1,"id":"7"}"#
        );
    }

    #[test]
    fn addresses() {
        assert_eq!(
            signal_http_origin("wss://signal.example/v1/signal?x=1").as_deref(),
            Some("https://signal.example")
        );
        assert_eq!(
            signal_http_origin("ws://127.0.0.1:9/s").as_deref(),
            Some("http://127.0.0.1:9")
        );
        assert_eq!(
            discord_api_url("wss://signal.example/v1/signal?t=1#x").as_deref(),
            Some("https://signal.example/v1/discord/api")
        );
        assert_eq!(
            proxy_url_from_rules("PROXY proxy.local:8080; DIRECT").as_deref(),
            Some("http://proxy.local:8080")
        );
        assert_eq!(
            proxy_url_from_rules("HTTPS secure.local:443").as_deref(),
            Some("https://secure.local:443")
        );
        assert_eq!(proxy_url_from_rules("DIRECT; PROXY p:1"), None);
        assert_eq!(
            proxy_url_from_rules("SOCKS5 s:1; PROXY p:2").as_deref(),
            Some("http://p:2")
        );
    }

    #[test]
    fn lenient_base64() {
        assert_eq!(decode_base64("e30="), b"{}".to_vec());
        assert_eq!(decode_base64("e30"), b"{}".to_vec());
        assert_eq!(decode_base64(""), Vec::<u8>::new());
        // A last lone character carries no whole byte: Node drops it.
        assert_eq!(decode_base64("e30Ae"), b"{}\0".to_vec());
    }
}
