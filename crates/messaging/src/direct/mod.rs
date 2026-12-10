//! Direct mode: the user's own Telegram, Discord or Slack bot, with its tokens on this computer and no relay.
//!
//! - [`check_tokens`] checks the shape of the tokens before any network call (a pasted token with a space or the
//!   wrong kind of Slack token is the common mistake).
//! - [`probe`] asks the platform who the token belongs to and where the bot can work: the bot's name, the Discord
//!   servers it is in, the Telegram chats that wrote to it lately, the Slack workspace and its missing scopes.
//! - [`vault`] keeps the tokens in the operating system's secret store (`codebot-os`, feature `keyring`).
//! - [`driver`] is the `MessagingDriver` of a direct connection: the platform adapter plus a transport that runs the
//!   direct client (Telegram long poll, Discord gateway, Slack Socket Mode) with backoff and reports its state.
use crate::http::{HttpBody, HttpClient, HttpError, HttpRequest, Method};
use crate::types::{AdapterError, ConnectionIdentity, MessagingAdapter, Platform};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

pub mod driver;
pub mod vault;

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// Discord lists the servers of a bot in pages of at most 200 (`/users/@me/guilds?limit=200`, then `after=<last id>`).
const DISCORD_GUILD_PAGE: usize = 200;
/// The most pages the probe reads: 10 000 servers. (A bot that Discord has not verified is in 100 at most.)
const DISCORD_GUILD_PAGES: usize = 50;
/// A page that gets a 429 waits this long at most for Discord, three times per page; a longer wait fails as
/// `rate_limited`.
const DISCORD_PAGE_WAIT: Duration = Duration::from_secs(10);
const DISCORD_PAGE_RETRIES: usize = 3;

/// Where the direct clients connect. Production values by default; the tests point them at local mock servers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DirectOrigins {
    pub slack_api: String,
    pub discord_api: String,
    pub discord_gateway: String,
    pub telegram_api: String,
}

impl Default for DirectOrigins {
    fn default() -> Self {
        Self {
            slack_api: crate::slack::web_api::SLACK_API_ORIGIN.to_string(),
            discord_api: crate::discord::rest::DISCORD_API_BASE.to_string(),
            discord_gateway: crate::discord::gateway::DISCORD_GATEWAY_URL.to_string(),
            telegram_api: crate::telegram::bot_api::TELEGRAM_API_ORIGIN.to_string(),
        }
    }
}

/// The secrets of one direct connection. Kept only in the [`vault`]; never written to the database or a log.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectTokens {
    pub bot_token: String,
    /// Slack only: the app-level `xapp-` token with the `connections:write` scope (Socket Mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_token: Option<String>,
}

impl std::fmt::Debug for DirectTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectTokens")
            .field("bot_token", &"<hidden>")
            .field("app_token", &self.app_token.as_ref().map(|_| "<hidden>"))
            .finish()
    }
}

/// Why a token was refused. `code` is stable for the TypeScript side and the UI; `message` is English for the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct DirectError {
    pub code: DirectErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectErrorCode {
    /// The token does not have the shape of a token of this platform.
    InvalidFormat,
    /// Slack needs the app-level token for Socket Mode.
    MissingAppToken,
    /// The platform refused the token.
    InvalidToken,
    /// Slack: the app token works but Socket Mode is off for the app, or the token lacks `connections:write`.
    SocketModeUnavailable,
    /// The bot is not in that Discord server or Telegram chat, or cannot see it.
    NotInPlace,
    /// The platform asked to wait. `message` names the time.
    RateLimited,
    /// No answer from the platform (offline, proxy, firewall).
    Unreachable,
    /// The platform answered with something else.
    PlatformError,
    /// Direct mode does not support this platform (WhatsApp).
    Unsupported,
    /// The operating system's secret store did not work.
    SecretStorageUnavailable,
}

impl DirectError {
    pub fn new(code: DirectErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn format_error(message: &str) -> DirectError {
    DirectError::new(DirectErrorCode::InvalidFormat, message)
}

fn printable_token(token: &str) -> bool {
    !token.is_empty() && token.chars().all(|c| c.is_ascii_graphic())
}

/// Checks the shape of the tokens of a platform. No network call.
pub fn check_tokens(platform: Platform, tokens: &DirectTokens) -> Result<(), DirectError> {
    let bot = tokens.bot_token.as_str();
    if !printable_token(bot) {
        return Err(format_error(
            "The bot token is empty or has spaces or other characters a token never has.",
        ));
    }
    match platform {
        Platform::Slack => {
            if !bot.starts_with("xoxb-") {
                return Err(format_error(
                    "A Slack bot token starts with xoxb-. Copy it from OAuth & Permissions of the Slack app.",
                ));
            }
            let Some(app) = tokens.app_token.as_deref().filter(|t| !t.is_empty()) else {
                return Err(DirectError::new(
                    DirectErrorCode::MissingAppToken,
                    "Slack needs the app-level token (xapp-) for Socket Mode.",
                ));
            };
            if !printable_token(app) || !app.starts_with("xapp-") {
                return Err(format_error(
                    "A Slack app-level token starts with xapp-. Create it under Basic Information, App-Level Tokens, with the connections:write scope.",
                ));
            }
        }
        Platform::Discord => {
            let parts: Vec<&str> = bot.split('.').collect();
            let base64ish = |part: &str| {
                !part.is_empty()
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            };
            if parts.len() != 3 || !parts.iter().all(|part| base64ish(part)) || bot.len() < 50 {
                return Err(format_error(
                    "A Discord bot token has three parts with dots between them. Copy it from the Bot page of the Discord application.",
                ));
            }
        }
        Platform::Telegram => {
            let valid = bot.split_once(':').is_some_and(|(id, secret)| {
                !id.is_empty()
                    && id.len() <= 20
                    && id.chars().all(|c| c.is_ascii_digit())
                    && secret.len() >= 30
                    && secret
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            });
            if !valid {
                return Err(format_error(
                    "A Telegram bot token is a number, a colon and a long secret, as BotFather gives it.",
                ));
            }
        }
        Platform::Whatsapp => {
            return Err(DirectError::new(
                DirectErrorCode::Unsupported,
                "WhatsApp has no direct bot mode.",
            ));
        }
    }
    if tokens.app_token.is_some() && platform != Platform::Slack {
        return Err(format_error("Only Slack uses an app-level token."));
    }
    Ok(())
}

/// A place the bot can work in, offered to the user to pick.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectPlace {
    pub id: String,
    pub name: String,
    /// Telegram: `private`, `group`, `supergroup` or `channel`. Discord: `server`. Slack: `workspace`.
    pub kind: String,
}

/// What [`probe`] learned about the tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectProbe {
    pub platform: Platform,
    pub bot_user_id: String,
    pub bot_name: String,
    pub app_id: String,
    /// The places the bot can work in. For Slack this is the one workspace of the token. Discord: the servers of the
    /// bot (up to 10 000; with a server asked for, the pages up to the one that has it).
    pub places: Vec<DirectPlace>,
    /// The place that was asked for (Discord server or Telegram chat), when one was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<DirectPlace>,
    /// Slack scopes the bot token lacks (the connection works, but some features do not).
    pub missing_scopes: Vec<String>,
    /// Telegram: the bot reads updates through a webhook, which blocks the long poll.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub webhook_set: bool,
}

fn http_failure(platform: &str, error: HttpError) -> DirectError {
    match error {
        HttpError::Timeout => DirectError::new(
            DirectErrorCode::Unreachable,
            format!("{platform} did not answer in time."),
        ),
        HttpError::Transport(detail) => DirectError::new(
            DirectErrorCode::Unreachable,
            format!("{platform} could not be reached: {detail}"),
        ),
    }
}

/// Asks the platform about the tokens. `place` is a Discord server id or a Telegram chat id to check; Slack ignores it.
/// Calls only the given origins (the tests use local mock servers).
pub async fn probe(
    platform: Platform,
    tokens: &DirectTokens,
    place: Option<&str>,
    origins: &DirectOrigins,
) -> Result<DirectProbe, DirectError> {
    check_tokens(platform, tokens)?;
    let http = HttpClient::new();
    match platform {
        Platform::Slack => probe_slack(&http, tokens, origins).await,
        Platform::Discord => probe_discord(&http, &tokens.bot_token, place, origins).await,
        Platform::Telegram => probe_telegram(&http, &tokens.bot_token, place, origins).await,
        Platform::Whatsapp => Err(DirectError::new(
            DirectErrorCode::Unsupported,
            "WhatsApp has no direct bot mode.",
        )),
    }
}

/// The identity of a Slack bot token, from the same adapter the connection uses.
async fn slack_identity(
    tokens: &DirectTokens,
    origins: &DirectOrigins,
) -> Result<ConnectionIdentity, DirectError> {
    let api = crate::slack::web_api::SlackWebApi::new(
        &tokens.bot_token,
        Some(&origins.slack_api),
        Arc::new(|_| {}),
    );
    let adapter = crate::slack::adapter::SlackAdapter::new(api);
    adapter.identify().await.map_err(|error| match error {
        AdapterError::Slack { code, .. }
            if matches!(
                code.as_str(),
                "invalid_auth"
                    | "not_authed"
                    | "token_revoked"
                    | "token_expired"
                    | "account_inactive"
                    | "not_a_bot_token"
            ) =>
        {
            DirectError::new(
                DirectErrorCode::InvalidToken,
                format!("Slack refused the bot token: {code}."),
            )
        }
        AdapterError::Slack { code, .. } if code == "ratelimited" => DirectError::new(
            DirectErrorCode::RateLimited,
            "Slack asked to wait. Try again in a minute.",
        ),
        AdapterError::Connection(crate::types::ConnectionState::InvalidToken) => DirectError::new(
            DirectErrorCode::InvalidToken,
            "Slack refused the bot token.",
        ),
        // Slack was not reached: the token may be fine (Telegram and Discord answer the same).
        other => match crate::slack::web_api::transport_failure(&other) {
            Some(failure) => http_failure("Slack", failure),
            // An HTTP failure without an answer of Slack's API (a 5xx page, a proxy) says nothing about the token.
            None if matches!(&other, AdapterError::Slack { code, .. } if code.starts_with("http_")) => {
                DirectError::new(
                    DirectErrorCode::PlatformError,
                    format!("Slack did not answer the check: {other}"),
                )
            }
            None => DirectError::new(
                DirectErrorCode::PlatformError,
                format!("Slack did not accept the bot token: {other}"),
            ),
        },
    })
}

async fn probe_slack(
    http: &HttpClient,
    tokens: &DirectTokens,
    origins: &DirectOrigins,
) -> Result<DirectProbe, DirectError> {
    let identity = slack_identity(tokens, origins).await?;
    // apps.connections.open checks the app token and that Socket Mode is on. The URL it gives is not used: the
    // connection opens its own when it starts.
    let request = HttpRequest::new(
        Method::Post,
        format!(
            "{}/api/apps.connections.open",
            origins.slack_api.trim_end_matches('/')
        ),
    )
    .header(
        "Authorization",
        format!("Bearer {}", tokens.app_token.as_deref().unwrap_or("")),
    )
    .body(HttpBody::Form(Vec::new()))
    .timeout(PROBE_TIMEOUT);
    let response = http
        .send(request)
        .await
        .map_err(|e| http_failure("Slack", e))?;
    let payload = response.json().unwrap_or(Value::Null);
    if payload["ok"].as_bool() != Some(true) {
        let Some(code) = payload["error"].as_str() else {
            // No answer of Slack's API (a 5xx page, a proxy): nothing is known about the app token or Socket Mode.
            return Err(DirectError::new(
                DirectErrorCode::PlatformError,
                format!(
                    "Slack did not answer the Socket Mode check (HTTP {}).",
                    response.status
                ),
            ));
        };
        return Err(match code {
            "invalid_auth" | "not_authed" | "token_revoked" | "account_inactive"
            | "invalid_token" => DirectError::new(
                DirectErrorCode::InvalidToken,
                format!("Slack refused the app-level token: {code}."),
            ),
            "ratelimited" => DirectError::new(
                DirectErrorCode::RateLimited,
                "Slack asked to wait. Try again in a minute.",
            ),
            _ => DirectError::new(
                DirectErrorCode::SocketModeUnavailable,
                format!(
                    "Slack did not open a Socket Mode connection ({code}). Turn on Socket Mode for the app and give the app-level token the connections:write scope."
                ),
            ),
        });
    }
    let place = DirectPlace {
        id: identity.workspace_id.clone(),
        name: identity.workspace_name.clone(),
        kind: "workspace".into(),
    };
    Ok(DirectProbe {
        platform: Platform::Slack,
        bot_user_id: identity.bot_user_id,
        bot_name: String::new(),
        app_id: identity.app_id,
        places: vec![place.clone()],
        place: Some(place),
        missing_scopes: identity.missing_scopes,
        webhook_set: false,
    })
}

async fn discord_get(
    http: &HttpClient,
    origins: &DirectOrigins,
    token: &str,
    path: &str,
) -> Result<(u16, Value), DirectError> {
    let (status, body) = discord_answer(http, origins, token, path).await?;
    discord_checked(status, body)
}

/// A GET of the Discord API: its status and JSON body (`null` when it has none).
async fn discord_answer(
    http: &HttpClient,
    origins: &DirectOrigins,
    token: &str,
    path: &str,
) -> Result<(u16, Value), DirectError> {
    let request = HttpRequest::new(
        Method::Get,
        format!("{}{path}", origins.discord_api.trim_end_matches('/')),
    )
    .header("Authorization", format!("Bot {token}"))
    .timeout(PROBE_TIMEOUT);
    let response = http
        .send(request)
        .await
        .map_err(|e| http_failure("Discord", e))?;
    Ok((response.status, response.json().unwrap_or(Value::Null)))
}

/// The seconds a 429 of Discord asks to wait (`retry_after`, 1 when it is missing).
fn discord_retry_after(body: &Value) -> f64 {
    body["retry_after"]
        .as_f64()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .unwrap_or(1.0)
}

fn discord_checked(status: u16, body: Value) -> Result<(u16, Value), DirectError> {
    match status {
        200..=299 => Ok((status, body)),
        401 => Err(DirectError::new(
            DirectErrorCode::InvalidToken,
            "Discord refused the bot token.",
        )),
        429 => Err(DirectError::new(
            DirectErrorCode::RateLimited,
            format!(
                "Discord asked to wait {} seconds.",
                discord_retry_after(&body).ceil()
            ),
        )),
        status => Ok((status, body)),
    }
}

async fn probe_discord(
    http: &HttpClient,
    token: &str,
    place: Option<&str>,
    origins: &DirectOrigins,
) -> Result<DirectProbe, DirectError> {
    let (_, me) = discord_get(http, origins, token, "/users/@me").await?;
    let bot_user_id = me["id"].as_str().unwrap_or("").to_string();
    if bot_user_id.is_empty() || me["bot"].as_bool() != Some(true) {
        return Err(DirectError::new(
            DirectErrorCode::InvalidToken,
            "This Discord token is not the token of a bot.",
        ));
    }
    let (status, application) =
        discord_get(http, origins, token, "/oauth2/applications/@me").await?;
    let app_id = if status < 300 {
        application["id"]
            .as_str()
            .unwrap_or(&bot_user_id)
            .to_string()
    } else {
        bot_user_id.clone()
    };
    let not_in_place = || {
        DirectError::new(
            DirectErrorCode::NotInPlace,
            "The bot is not in that Discord server. Invite it with the OAuth2 URL of the application first.",
        )
    };
    // A server id is a snowflake: another value names no server, and the pages need not be read for it.
    if place.is_some_and(|id| !crate::discord::rest::is_snowflake(id)) {
        return Err(not_in_place());
    }
    let places = discord_guilds(http, origins, token, place).await?;
    let place = match place {
        None => None,
        Some(id) => Some(
            places
                .iter()
                .find(|p| p.id == id)
                .cloned()
                .ok_or_else(not_in_place)?,
        ),
    };
    Ok(DirectProbe {
        platform: Platform::Discord,
        bot_user_id,
        bot_name: me["username"].as_str().unwrap_or("").to_string(),
        app_id,
        places,
        place,
        missing_scopes: Vec::new(),
        webhook_set: false,
    })
}

/// The servers of the bot, page by page. With `wanted`, the reading stops at the page that has it.
async fn discord_guilds(
    http: &HttpClient,
    origins: &DirectOrigins,
    token: &str,
    wanted: Option<&str>,
) -> Result<Vec<DirectPlace>, DirectError> {
    let mut places: Vec<DirectPlace> = Vec::new();
    let mut known: HashSet<String> = HashSet::new();
    let mut after: Option<u64> = None;
    for _ in 0..DISCORD_GUILD_PAGES {
        let path = match after {
            Some(id) => format!("/users/@me/guilds?limit={DISCORD_GUILD_PAGE}&after={id}"),
            None => format!("/users/@me/guilds?limit={DISCORD_GUILD_PAGE}"),
        };
        let mut retries = 0;
        let (status, guilds) = loop {
            let (status, body) = discord_answer(http, origins, token, &path).await?;
            // A short wait of the route's limit is waited out: a bot in many servers reads many pages in a row.
            let wait = Duration::from_secs_f64(discord_retry_after(&body).min(3_600.0));
            if status == 429 && retries < DISCORD_PAGE_RETRIES && wait <= DISCORD_PAGE_WAIT {
                retries += 1;
                tokio::time::sleep(wait).await;
                continue;
            }
            break discord_checked(status, body)?;
        };
        if status >= 300 {
            return Err(DirectError::new(
                DirectErrorCode::PlatformError,
                format!("Discord did not list the servers of the bot (HTTP {status})."),
            ));
        }
        let page = guilds.as_array().map(Vec::as_slice).unwrap_or_default();
        for guild in page {
            if let Some(id) = guild["id"].as_str()
                && known.insert(id.to_string())
            {
                places.push(DirectPlace {
                    id: id.to_string(),
                    name: guild["name"].as_str().unwrap_or("").to_string(),
                    kind: "server".into(),
                });
            }
        }
        // The next page starts after the highest id of this one (Discord sorts by id).
        let last = page
            .iter()
            .filter_map(|guild| guild["id"].as_str()?.parse::<u64>().ok())
            .max();
        let found = wanted.is_some_and(|id| known.contains(id));
        match last {
            Some(last)
                if page.len() >= DISCORD_GUILD_PAGE && !found && after.is_none_or(|a| last > a) =>
            {
                after = Some(last);
            }
            _ => break,
        }
    }
    Ok(places)
}

async fn telegram_call(
    http: &HttpClient,
    origins: &DirectOrigins,
    token: &str,
    method: &str,
    params: Value,
) -> Result<Value, DirectError> {
    let request = HttpRequest::new(
        Method::Post,
        format!(
            "{}/bot{token}/{method}",
            origins.telegram_api.trim_end_matches('/')
        ),
    )
    .body(HttpBody::Json(params))
    .timeout(PROBE_TIMEOUT);
    let response = http
        .send(request)
        .await
        .map_err(|e| http_failure("Telegram", e))?;
    let body = response.json().unwrap_or(Value::Null);
    if body["ok"].as_bool() == Some(true) {
        return Ok(body["result"].clone());
    }
    let code = body["error_code"]
        .as_i64()
        .unwrap_or(i64::from(response.status));
    let description = body["description"].as_str().unwrap_or("no answer");
    Err(match code {
        401 | 404 if method == "getMe" => DirectError::new(
            DirectErrorCode::InvalidToken,
            "Telegram refused the bot token.",
        ),
        429 => DirectError::new(
            DirectErrorCode::RateLimited,
            format!(
                "Telegram asked to wait {} seconds.",
                body["parameters"]["retry_after"].as_u64().unwrap_or(1)
            ),
        ),
        400 | 403 if method == "getChat" => DirectError::new(
            DirectErrorCode::NotInPlace,
            "The bot cannot see that Telegram chat. Add the bot to the group, or write to the bot first, then try again.",
        ),
        _ => DirectError::new(
            DirectErrorCode::PlatformError,
            format!("Telegram {method} failed: {description}"),
        ),
    })
}

/// The chat of a Telegram update, if it has one.
pub fn telegram_update_chat(update: &Value) -> Option<&Value> {
    [
        "message",
        "edited_message",
        "channel_post",
        "my_chat_member",
    ]
    .iter()
    .find_map(|key| update.get(*key).and_then(|m| m.get("chat")))
    .or_else(|| update.pointer("/callback_query/message/chat"))
}

pub fn telegram_place(chat: &Value) -> Option<DirectPlace> {
    let id = match chat.get("id")? {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    let kind = chat["type"].as_str().unwrap_or("private").to_string();
    let name = chat["title"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| {
            [chat["first_name"].as_str(), chat["last_name"].as_str()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ")
        });
    Some(DirectPlace { id, name, kind })
}

async fn probe_telegram(
    http: &HttpClient,
    token: &str,
    place: Option<&str>,
    origins: &DirectOrigins,
) -> Result<DirectProbe, DirectError> {
    let me = telegram_call(http, origins, token, "getMe", json!({})).await?;
    let bot_user_id = match &me["id"] {
        Value::Number(n) => n.to_string(),
        _ => token.split(':').next().unwrap_or("").to_string(),
    };
    let webhook = telegram_call(http, origins, token, "getWebhookInfo", json!({}))
        .await
        .ok();
    let webhook_set = webhook
        .as_ref()
        .and_then(|w| w["url"].as_str())
        .is_some_and(|url| !url.is_empty());
    // The chats that wrote to the bot lately. getUpdates without an offset confirms nothing, so the
    // connection still gets these updates. It fails with 409 while a webhook is set or another program polls. While
    // a connection of this process polls the bot, a getUpdates here would end its long poll (Telegram allows one
    // reader, and the running connection would show `error`): its poll saw the chats instead.
    let mut places: Vec<DirectPlace> = Vec::new();
    if let Some(seen) = driver::telegram_polled_chats(&origins.telegram_api, token) {
        places = seen;
    } else if !webhook_set
        && let Ok(Value::Array(updates)) = telegram_call(
            http,
            origins,
            token,
            "getUpdates",
            json!({"timeout": 0, "limit": 100, "allowed_updates": ["message", "callback_query", "my_chat_member"]}),
        )
        .await
    {
        for update in &updates {
            if let Some(found) = telegram_update_chat(update).and_then(telegram_place)
                && !places.iter().any(|p| p.id == found.id)
            {
                places.push(found);
            }
        }
    }
    let place = match place {
        None => None,
        Some(id) => {
            let chat =
                telegram_call(http, origins, token, "getChat", json!({"chat_id": id})).await?;
            let found = telegram_place(&chat).ok_or_else(|| {
                DirectError::new(
                    DirectErrorCode::NotInPlace,
                    "Telegram did not give that chat.",
                )
            })?;
            if !places.iter().any(|p| p.id == found.id) {
                places.push(found.clone());
            }
            Some(found)
        }
    };
    Ok(DirectProbe {
        platform: Platform::Telegram,
        bot_user_id: bot_user_id.clone(),
        bot_name: me["username"].as_str().unwrap_or("").to_string(),
        app_id: bot_user_id,
        places,
        place,
        missing_scopes: Vec::new(),
        webhook_set,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(bot: &str, app: Option<&str>) -> DirectTokens {
        DirectTokens {
            bot_token: bot.into(),
            app_token: app.map(str::to_string),
        }
    }

    #[test]
    fn token_shapes() {
        let discord = format!("{}.{}.{}", "M".repeat(26), "Gx1_bc", "a".repeat(38));
        assert!(check_tokens(Platform::Discord, &tokens(&discord, None)).is_ok());
        assert_eq!(
            check_tokens(Platform::Discord, &tokens("abc.def", None))
                .unwrap_err()
                .code,
            DirectErrorCode::InvalidFormat
        );
        let telegram = format!("123456:{}", "A-b_c".repeat(8));
        assert!(check_tokens(Platform::Telegram, &tokens(&telegram, None)).is_ok());
        assert!(check_tokens(Platform::Telegram, &tokens("12a:short", None)).is_err());
        assert!(check_tokens(Platform::Telegram, &tokens(&format!(" {telegram}"), None)).is_err());
        assert!(check_tokens(Platform::Slack, &tokens("xoxb-1-2", Some("xapp-1-A-3"))).is_ok());
        assert_eq!(
            check_tokens(Platform::Slack, &tokens("xoxb-1-2", None))
                .unwrap_err()
                .code,
            DirectErrorCode::MissingAppToken
        );
        assert_eq!(
            check_tokens(Platform::Slack, &tokens("xoxp-1-2", Some("xapp-1")))
                .unwrap_err()
                .code,
            DirectErrorCode::InvalidFormat
        );
        assert_eq!(
            check_tokens(Platform::Slack, &tokens("xoxb-1", Some("xoxb-1")))
                .unwrap_err()
                .code,
            DirectErrorCode::InvalidFormat
        );
        assert_eq!(
            check_tokens(Platform::Telegram, &tokens(&telegram, Some("xapp-1")))
                .unwrap_err()
                .code,
            DirectErrorCode::InvalidFormat
        );
        assert_eq!(
            check_tokens(Platform::Whatsapp, &tokens("x", None))
                .unwrap_err()
                .code,
            DirectErrorCode::Unsupported
        );
    }

    #[test]
    fn tokens_never_show_in_debug_output() {
        let text = format!("{:?}", tokens("xoxb-secret", Some("xapp-secret")));
        assert!(!text.contains("secret"), "{text}");
    }

    #[test]
    fn telegram_update_chats() {
        let update = json!({"update_id": 1, "message": {"chat": {"id": -100, "type": "supergroup", "title": "Team"}}});
        let place = telegram_place(telegram_update_chat(&update).unwrap()).unwrap();
        assert_eq!(
            place,
            DirectPlace {
                id: "-100".into(),
                name: "Team".into(),
                kind: "supergroup".into()
            }
        );
        let click = json!({"callback_query": {"message": {"chat": {"id": 7, "type": "private", "first_name": "Ada", "last_name": "L"}}}});
        assert_eq!(
            telegram_place(telegram_update_chat(&click).unwrap())
                .unwrap()
                .name,
            "Ada L"
        );
        assert!(telegram_update_chat(&json!({"update_id": 2})).is_none());
    }
}
