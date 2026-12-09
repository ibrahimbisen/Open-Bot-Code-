//! Direct mode end to end through `MessagingHost`: token checks, probes, the vault, connections that identify, post
//! and receive, and the error states (refused tokens, rate limits, retries). Local mock servers only.
mod common;

use codebot_messaging::direct::driver::DirectClientOptions;
use codebot_messaging::direct::vault::{MemoryVault, TokenVault};
use codebot_messaging::direct::{DirectOrigins, DirectTokens};
use codebot_messaging::host::{
    ADAPTER_FAILED, DIRECT_FAILED, HostEvent, MessagingHost, UNKNOWN_HANDLE,
};
use common::{Mock, Reply, Request};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const DISCORD_TOKEN: &str =
    "MTk4NjIyNDgzNDcxOTI1MjQ4.Cl2FMQ.ZnCjm1XVW7vRze4b7Cq4se7kKWsAbCdEfGhIjKlM";
const TELEGRAM_TOKEN: &str = "4242:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw";

struct Events {
    rx: mpsc::Receiver<HostEvent>,
    seen: Vec<Value>,
}

impl Events {
    /// Waits (5 s at most) until an event matches; returns it. Keeps every event read.
    async fn until(&mut self, check: impl Fn(&Value) -> bool) -> Value {
        if let Some(found) = self.seen.iter().find(|e| check(e)) {
            return found.clone();
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let event = tokio::time::timeout_at(deadline, self.rx.recv())
                .await
                .unwrap_or_else(|_| panic!("no such event; seen {:#?}", self.seen))
                .expect("the host is alive");
            assert_eq!(event.name, "messaging:conn");
            self.seen.push(event.payload.clone());
            if check(&event.payload) {
                return event.payload;
            }
        }
    }

    fn states(&self, handle: u64) -> Vec<String> {
        self.seen
            .iter()
            .filter(|e| e["handle"] == handle && e["type"] == "state")
            .map(|e| e["state"].as_str().unwrap_or("").to_string())
            .collect()
    }
}

fn host(origins: DirectOrigins) -> (MessagingHost, Events, Arc<MemoryVault>) {
    let (tx, rx) = mpsc::channel(256);
    let vault = Arc::new(MemoryVault::default());
    let host = MessagingHost::with_settings(
        tx,
        vault.clone(),
        None,
        origins,
        DirectClientOptions {
            retry_delay: Duration::from_millis(20),
            max_retry_delay: Duration::from_millis(200),
            telegram_long_poll_seconds: 0,
        },
    );
    (
        host,
        Events {
            rx,
            seen: Vec::new(),
        },
        vault,
    )
}

fn state_is(handle: u64, state: &'static str) -> impl Fn(&Value) -> bool {
    move |e| e["handle"] == handle && e["type"] == "state" && e["state"] == state
}

fn form(request: &Request) -> HashMap<String, String> {
    url::form_urlencoded::parse(&request.body)
        .into_owned()
        .collect()
}

fn slack_ok(extra: Value) -> Reply {
    let mut body = json!({"ok": true});
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    Reply::json(200, body)
}

async fn ws_listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    (listener, url)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slack_direct_connection_checks_probes_connects_posts_and_receives() {
    let (listener, ws_url) = ws_listener().await;
    let app_token_ok = Arc::new(Mutex::new(true));
    let app_ok = Arc::clone(&app_token_ok);
    let api = Mock::start(move |request| {
        let auth = request.header("authorization").unwrap_or("");
        match request.path.as_str() {
            "/api/auth.test" if auth == "Bearer xoxb-good" => slack_ok(
                json!({"team_id": "T1", "team": "Acme", "user_id": "UBOT", "bot_id": "B1"}),
            )
            .header("x-oauth-scopes", "chat:write,app_mentions:read"),
            "/api/auth.test" => Reply::json(200, json!({"ok": false, "error": "invalid_auth"})),
            "/api/bots.info" => slack_ok(json!({"bot": {"app_id": "A1"}})),
            "/api/apps.connections.open"
                if auth == "Bearer xapp-good" && *app_ok.lock().unwrap() =>
            {
                slack_ok(json!({"url": ws_url}))
            }
            "/api/apps.connections.open" if auth == "Bearer xapp-off" => {
                Reply::json(200, json!({"ok": false, "error": "not_allowed_token_type"}))
            }
            "/api/apps.connections.open" => {
                Reply::json(200, json!({"ok": false, "error": "invalid_auth"}))
            }
            "/api/chat.postMessage" => {
                assert_eq!(form(request).get("channel").map(String::as_str), Some("C1"));
                slack_ok(json!({"ts": "300.1"}))
            }
            _ => Reply::json(404, json!({"ok": false, "error": "unknown_method"})),
        }
    })
    .await;
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let send = |value: Value| Message::text(value.to_string());
        socket.send(send(json!({"type": "hello"}))).await.unwrap();
        let mention = json!({"type": "event_callback", "api_app_id": "A1", "team_id": "T1", "event_id": "Ev1",
            "event": {"type": "app_mention", "channel": "C1", "ts": "5.5", "user": "U1", "text": "<@UBOT> hello"}});
        socket
            .send(send(
                json!({"type": "events_api", "envelope_id": "e1", "payload": mention}),
            ))
            .await
            .unwrap();
        // keep the socket open until the client closes it
        while let Some(Ok(_)) = socket.next().await {}
    });
    let origins = DirectOrigins {
        slack_api: api.origin.clone(),
        ..DirectOrigins::default()
    };
    let (host, mut events, vault) = host(origins);

    // shape checks need no network
    let error = host
        .call(
            "messaging:direct.check",
            json!({"platform": "slack", "botToken": "xoxb-good"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, DIRECT_FAILED);
    assert_eq!(error.data.unwrap()["code"], "missing_app_token");
    assert!(
        host.call(
            "messaging:direct.check",
            json!({"platform": "slack", "botToken": "xoxb-good", "appToken": "xapp-good"})
        )
        .await
        .unwrap()
        .is_null()
    );

    // probes: refused bot token, Socket Mode off, then a good pair
    let refused = host
        .call(
            "messaging:direct.probe",
            json!({"platform": "slack", "botToken": "xoxb-bad", "appToken": "xapp-good"}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.data.unwrap()["code"], "invalid_token");
    let off = host
        .call(
            "messaging:direct.probe",
            json!({"platform": "slack", "botToken": "xoxb-good", "appToken": "xapp-off"}),
        )
        .await
        .unwrap_err();
    assert_eq!(off.data.unwrap()["code"], "socket_mode_unavailable");
    let probe = host
        .call(
            "messaging:direct.probe",
            json!({"platform": "slack", "botToken": "xoxb-good", "appToken": "xapp-good"}),
        )
        .await
        .unwrap();
    assert_eq!(probe["place"]["id"], "T1");
    assert_eq!(probe["place"]["name"], "Acme");
    assert_eq!(probe["appId"], "A1");
    assert!(
        probe["missingScopes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "channels:history")
    );

    // no tokens saved: open fails with a vault error, never with a token from TypeScript
    let missing = host
        .call("messaging:conn.open", json!({"connectionId": "c1", "platform": "slack", "credentials": {"botToken": "xoxb-good"}}))
        .await
        .unwrap_err();
    assert_eq!(missing.data.unwrap()["code"], "secret_storage_unavailable");

    host.call(
        "messaging:direct.save",
        json!({"connectionId": "c1", "platform": "slack", "botToken": "xoxb-good", "appToken": "xapp-good"}),
    )
    .await
    .unwrap();
    assert_eq!(
        host.call(
            "messaging:direct.state",
            json!({"connectionIds": ["c1", "c2"]})
        )
        .await
        .unwrap(),
        json!({"c1": "saved", "c2": "missing"})
    );
    let opened = host
        .call(
            "messaging:conn.open",
            json!({"connectionId": "c1", "platform": "slack", "credentials": {"mode": "direct"}}),
        )
        .await
        .unwrap();
    let handle = opened["handle"].as_u64().unwrap();
    let identity = host
        .call("messaging:conn.identify", json!({"handle": handle}))
        .await
        .unwrap();
    assert_eq!(identity["workspaceId"], "T1");
    assert_eq!(identity["botUserId"], "UBOT");
    host.call(
        "messaging:conn.start",
        json!({"handle": handle, "identity": identity}),
    )
    .await
    .unwrap();
    events.until(state_is(handle, "connected")).await;
    let message = events
        .until(|e| e["handle"] == handle && e["type"] == "message")
        .await;
    assert_eq!(message["connectionId"], "c1");
    assert_eq!(message["message"]["text"], "hello");
    assert_eq!(message["message"]["platformChannelId"], "C1");

    let posted = host
        .call(
            "messaging:conn.call",
            json!({"handle": handle, "op": "post", "args": {"target": {"platformChannelId": "C1", "replyThreadId": null}, "body": {"text": "hi"}}}),
        )
        .await
        .unwrap();
    assert_eq!(posted, json!("300.1"));
    let bad_op = host
        .call(
            "messaging:conn.call",
            json!({"handle": handle, "op": "explode", "args": {}}),
        )
        .await
        .unwrap_err();
    assert_eq!(bad_op.code, codebot_messaging::dispatch::INVALID_PARAMS);

    // the user revokes the app token: the next connection reports invalid_token and stops retrying
    *app_token_ok.lock().unwrap() = false;
    server.abort();
    events
        .until(|e| e["handle"] == handle && e["type"] == "state" && e["state"] == "invalid_token")
        .await;
    let states = events.states(handle);
    assert!(
        !states.iter().any(|s| s == "relay_unavailable"),
        "{states:?}"
    );

    host.call("messaging:conn.close", json!({"handle": handle}))
        .await
        .unwrap();
    let closed = host
        .call("messaging:conn.identify", json!({"handle": handle}))
        .await
        .unwrap_err();
    assert_eq!(closed.code, UNKNOWN_HANDLE);
    assert!(
        host.call("messaging:direct.forget", json!({"connectionId": "c1"}))
            .await
            .unwrap()
            .as_bool()
            .unwrap()
    );
    assert!(vault.is_empty());
}

fn discord_rest(request: &Request) -> Reply {
    let path = request.path.split('?').next().unwrap();
    if request.header("authorization") != Some(&format!("Bot {DISCORD_TOKEN}")) {
        return Reply::json(401, json!({"message": "401: Unauthorized", "code": 0}));
    }
    match (request.method.as_str(), path) {
        ("GET", "/users/@me") => Reply::json(
            200,
            json!({"id": "77", "username": "codebot-test", "bot": true}),
        ),
        ("GET", "/oauth2/applications/@me") => Reply::json(200, json!({"id": "77"})),
        ("GET", "/users/@me/guilds") => Reply::json(
            200,
            json!([{"id": "1", "name": "Home"}, {"id": "2", "name": "Work"}]),
        ),
        ("GET", "/channels/100") => Reply::json(
            200,
            json!({"id": "100", "guild_id": "1", "name": "general"}),
        ),
        ("POST", "/channels/100/messages") => Reply::json(200, json!({"id": "555"})),
        _ => Reply::json(404, json!({"message": "Unknown", "code": 0})),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn discord_direct_connection_probes_servers_identifies_receives_and_ends_on_a_refused_token()
{
    let rest = Mock::start(discord_rest).await;
    let (listener, url) = ws_listener().await;
    let sessions = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&sessions);
    let server = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let session = count.fetch_add(1, Ordering::SeqCst);
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            socket
                .send(Message::text(
                    json!({"op": 10, "d": {"heartbeat_interval": 45000}}).to_string(),
                ))
                .await
                .unwrap();
            while let Some(Ok(frame)) = socket.next().await {
                let Message::Text(text) = frame else { continue };
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                if value["op"] != 2 {
                    continue;
                }
                assert_eq!(value["d"]["token"], DISCORD_TOKEN);
                if session == 0 {
                    // first session: works, then drops (a network hiccup)
                    for event in [
                        json!({"op": 0, "s": 1, "t": "READY", "d": {"session_id": "s1", "resume_gateway_url": "ws://127.0.0.1:9", "user": {"id": "77"}}}),
                        json!({"op": 0, "s": 2, "t": "MESSAGE_CREATE", "d": {"id": "31", "channel_id": "100", "guild_id": "1", "type": 0, "content": "<@77> hi",
                            "timestamp": "2026-12-01T10:00:00.000Z", "author": {"id": "5", "username": "bob"}, "member": {"roles": []}, "mentions": [{"id": "77"}], "attachments": []}}),
                    ] {
                        socket.send(Message::text(event.to_string())).await.unwrap();
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    break;
                }
                // later sessions: the token was reset in the Developer Portal
                socket
                    .send(Message::Close(Some(
                        tokio_tungstenite::tungstenite::protocol::CloseFrame {
                            code: 4004.into(),
                            reason: "Authentication failed.".into(),
                        },
                    )))
                    .await
                    .ok();
                break;
            }
        }
    });
    let origins = DirectOrigins {
        discord_api: rest.origin.clone(),
        discord_gateway: url.clone(),
        ..DirectOrigins::default()
    };
    let (host, mut events, vault) = host(origins);

    let probe = host
        .call(
            "messaging:direct.probe",
            json!({"platform": "discord", "botToken": DISCORD_TOKEN}),
        )
        .await
        .unwrap();
    assert_eq!(probe["botUserId"], "77");
    assert_eq!(probe["botName"], "codebot-test");
    assert_eq!(probe["places"].as_array().unwrap().len(), 2);
    let not_in = host
        .call(
            "messaging:direct.probe",
            json!({"platform": "discord", "botToken": DISCORD_TOKEN, "place": "9"}),
        )
        .await
        .unwrap_err();
    assert_eq!(not_in.data.unwrap()["code"], "not_in_place");
    let wrong = format!("{}x", &DISCORD_TOKEN[..DISCORD_TOKEN.len() - 1]);
    let refused = host
        .call(
            "messaging:direct.probe",
            json!({"platform": "discord", "botToken": wrong}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.data.unwrap()["code"], "invalid_token");

    vault
        .set(
            "d1",
            &DirectTokens {
                bot_token: DISCORD_TOKEN.into(),
                app_token: None,
            },
        )
        .await
        .unwrap();
    let opened = host
        .call(
            "messaging:conn.open",
            json!({"connectionId": "d1", "platform": "discord", "credentials": {"guildId": "1", "guildName": "Home", "appId": "77"}}),
        )
        .await
        .unwrap();
    let handle = opened["handle"].as_u64().unwrap();
    let identity = host
        .call("messaging:conn.identify", json!({"handle": handle}))
        .await
        .unwrap();
    assert_eq!(identity["workspaceId"], "1");
    host.call(
        "messaging:conn.start",
        json!({"handle": handle, "identity": identity}),
    )
    .await
    .unwrap();
    events.until(state_is(handle, "connected")).await;
    let message = events
        .until(|e| e["handle"] == handle && e["type"] == "message")
        .await;
    assert_eq!(message["message"]["text"], "@77 hi");
    let posted = host
        .call(
            "messaging:conn.call",
            json!({"handle": handle, "op": "post", "args": {"target": {"platformChannelId": "100", "replyThreadId": null}, "body": {"text": "answer"}}}),
        )
        .await
        .unwrap();
    assert_eq!(posted, json!("555"));
    // a channel of another server is refused by the guild check, with the Discord error shape
    let foreign = host
        .call(
            "messaging:conn.call",
            json!({"handle": handle, "op": "post", "args": {"target": {"platformChannelId": "999", "replyThreadId": null}, "body": {"text": "x"}}}),
        )
        .await
        .unwrap_err();
    assert_eq!(foreign.code, ADAPTER_FAILED);
    assert_eq!(foreign.data.unwrap()["kind"], "discord");

    // the session drops, the client reconnects, and Discord refuses the token: invalid_token, no more retries
    events.until(state_is(handle, "reconnecting")).await;
    events.until(state_is(handle, "invalid_token")).await;
    let after = sessions.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        sessions.load(Ordering::SeqCst),
        after,
        "no retry after a refused token"
    );

    host.call("messaging:conn.stop", json!({"handle": handle}))
        .await
        .unwrap();
    host.shutdown().await;
    server.abort();
}

#[derive(Default)]
struct TelegramLog {
    polls: AtomicUsize,
    in_flight: AtomicUsize,
    overlapped: AtomicUsize,
    sent: Mutex<Vec<Value>>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn telegram_direct_bot_shares_one_poll_between_chats_and_reports_limits_and_refusal() {
    let log = Arc::new(TelegramLog::default());
    let seen = Arc::clone(&log);
    let api = Mock::start(move |request| {
        let Some(method) = request.path.strip_prefix(&format!("/bot{TELEGRAM_TOKEN}/")) else {
            return Reply::json(401, json!({"ok": false, "error_code": 401, "description": "Unauthorized"}));
        };
        let ok = |result: Value| Reply::json(200, json!({"ok": true, "result": result}));
        match method {
            "getMe" => ok(json!({"id": 4242, "is_bot": true, "username": "my_bot"})),
            "getWebhookInfo" => ok(json!({"url": ""})),
            "getChat" => match request.json()["chat_id"].as_str() {
                Some("-100") => ok(json!({"id": -100, "type": "supergroup", "title": "Team"})),
                _ => Reply::json(400, json!({"ok": false, "error_code": 400, "description": "Bad Request: chat not found"})),
            },
            "sendMessage" => {
                seen.sent.lock().unwrap().push(request.json());
                ok(json!({"message_id": 71}))
            }
            "getUpdates" => {
                if seen.in_flight.fetch_add(1, Ordering::SeqCst) > 0 {
                    seen.overlapped.fetch_add(1, Ordering::SeqCst);
                }
                let poll = seen.polls.fetch_add(1, Ordering::SeqCst);
                let offset = request.json()["offset"].as_i64();
                let reply = match (poll, offset) {
                    // the probe peeks without an offset
                    (_, None) => ok(json!([{"update_id": 1, "message": {"message_id": 1, "date": 1, "chat": {"id": 5, "type": "private", "first_name": "Ann"}, "from": {"id": 5, "first_name": "Ann"}, "text": "hi"}}])),
                    (1, _) => Reply::json(502, json!({"ok": false, "error_code": 502, "description": "Bad Gateway"})),
                    (2, _) => ok(json!([
                        {"update_id": 10, "message": {"message_id": 11, "date": 1_700_000_000, "chat": {"id": -100, "type": "supergroup", "title": "Team"},
                            "from": {"id": 5, "first_name": "Ann"}, "text": "@my_bot status?", "entities": [{"type": "mention", "offset": 0, "length": 7}]}},
                        {"update_id": 11, "message": {"message_id": 12, "date": 1_700_000_000, "chat": {"id": 5, "type": "private", "first_name": "Ann"},
                            "from": {"id": 5, "first_name": "Ann"}, "text": "direct question"}}
                    ])),
                    (3, _) => Reply::json(429, json!({"ok": false, "error_code": 429, "description": "Too Many Requests", "parameters": {"retry_after": 1}})),
                    (4..=5, _) => ok(json!([])),
                    _ => Reply::json(401, json!({"ok": false, "error_code": 401, "description": "Unauthorized"})),
                };
                seen.in_flight.fetch_sub(1, Ordering::SeqCst);
                reply
            }
            _ => Reply::json(404, json!({"ok": false, "error_code": 404, "description": "Not Found"})),
        }
    })
    .await;
    let origins = DirectOrigins {
        telegram_api: api.origin.clone(),
        ..DirectOrigins::default()
    };
    let (host, mut events, vault) = host(origins);

    let probe = host
        .call(
            "messaging:direct.probe",
            json!({"platform": "telegram", "botToken": TELEGRAM_TOKEN}),
        )
        .await
        .unwrap();
    assert_eq!(probe["botName"], "my_bot");
    assert_eq!(probe["places"][0]["id"], "5");
    assert_eq!(probe["places"][0]["kind"], "private");
    let unknown_chat = host
        .call(
            "messaging:direct.probe",
            json!({"platform": "telegram", "botToken": TELEGRAM_TOKEN, "place": "-999"}),
        )
        .await
        .unwrap_err();
    assert_eq!(unknown_chat.data.unwrap()["code"], "not_in_place");
    let group = host
        .call(
            "messaging:direct.probe",
            json!({"platform": "telegram", "botToken": TELEGRAM_TOKEN, "place": "-100"}),
        )
        .await
        .unwrap();
    assert_eq!(group["place"]["name"], "Team");
    log.polls.store(1, Ordering::SeqCst);

    let tokens = DirectTokens {
        bot_token: TELEGRAM_TOKEN.into(),
        app_token: None,
    };
    vault.set("tg-group", &tokens).await.unwrap();
    vault.set("tg-ann", &tokens).await.unwrap();
    let mut handles = Vec::new();
    for (connection, chat, title) in [("tg-group", "-100", "Team"), ("tg-ann", "5", "Ann")] {
        let opened = host
            .call(
                "messaging:conn.open",
                json!({"connectionId": connection, "platform": "telegram", "credentials": {"chatId": chat, "chatTitle": title, "botUsername": "my_bot"}}),
            )
            .await
            .unwrap();
        let handle = opened["handle"].as_u64().unwrap();
        let identity = host
            .call("messaging:conn.identify", json!({"handle": handle}))
            .await
            .unwrap();
        assert_eq!(identity["workspaceId"], chat);
        assert_eq!(identity["botUserId"], "4242");
        host.call(
            "messaging:conn.start",
            json!({"handle": handle, "identity": identity}),
        )
        .await
        .unwrap();
        handles.push(handle);
    }
    let (group_handle, ann_handle) = (handles[0], handles[1]);
    // poll 1 fails (502): reconnecting; poll 2 delivers one update to each chat
    events.until(state_is(group_handle, "reconnecting")).await;
    let in_group = events
        .until(|e| e["handle"] == group_handle && e["type"] == "message")
        .await;
    assert_eq!(in_group["message"]["platformChannelId"], "-100");
    let direct = events
        .until(|e| e["handle"] == ann_handle && e["type"] == "message")
        .await;
    assert_eq!(direct["message"]["text"], "direct question");
    assert!(direct["message"]["isDirect"].as_bool().unwrap());
    events.until(state_is(ann_handle, "connected")).await;
    // poll 3: 429 with retry_after
    let limited = events.until(state_is(group_handle, "rate_limited")).await;
    assert!(limited["retryAt"].as_str().unwrap().ends_with('Z'));
    // the post goes through the same bot
    let posted = host
        .call(
            "messaging:conn.call",
            json!({"handle": ann_handle, "op": "post", "args": {"target": {"platformChannelId": "5", "replyThreadId": null}, "body": {"text": "answer"}}}),
        )
        .await
        .unwrap();
    assert_eq!(posted, json!("71"));
    assert_eq!(log.sent.lock().unwrap()[0]["chat_id"], 5);
    // then the token is revoked: both chats show invalid_token, and the poll stops
    events.until(state_is(group_handle, "invalid_token")).await;
    events.until(state_is(ann_handle, "invalid_token")).await;
    let polls = log.polls.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(log.polls.load(Ordering::SeqCst), polls);
    assert_eq!(
        log.overlapped.load(Ordering::SeqCst),
        0,
        "one getUpdates at a time per bot"
    );

    // a reconnect after the user fixed the token starts the poll again
    host.call("messaging:conn.reconnect", json!({"handle": group_handle}))
        .await
        .unwrap();
    assert!(common::wait_for(|| log.polls.load(Ordering::SeqCst) > polls).await);
    host.shutdown().await;
}
