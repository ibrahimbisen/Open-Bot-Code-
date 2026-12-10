//! The relay ingress of the service loop, through the host (`messaging:service.open {relay: true}`). The app's side
//! of the bridge is played here like `src/main/rust-bridge/messaging-service.ts` does it: it answers the relay
//! account's ports, routes the relay's deliveries (back to a connection of the loop with `messaging:service.deliver`),
//! hands the webhook and GitHub deliveries to its handlers, and keeps the `ingress` events. The JSON shapes are the
//! ones `src/main/rust-bridge/messaging-ingress.ts` reads. The signal service is the local mock of `relay_support`:
//! no real service is called.
mod common;
mod relay_support;

use codebot_messaging::direct::vault::MemoryVault;
use codebot_messaging::dispatch::{INVALID_PARAMS, MessagingError};
use codebot_messaging::host::{ADAPTER_FAILED, HostEvent, MessagingHost};
use codebot_messaging::relay::protocol::encode_base64;
use codebot_messaging::service::bridge::SERVICE_EVENT;
use codebot_messaging::types::Platform;
use common::{Reply, Request, wait_for};
use relay_support::{Peer, Signal};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::mpsc;

/// The app's side of the bridge: what it was asked and what the core told it.
struct App {
    signal_url: String,
    tickets: AtomicUsize,
    /// The port calls, in the order they came: `(port, args)`.
    calls: Mutex<Vec<(String, Value)>>,
    /// The port calls in the order their events came, before any was answered.
    arrived: Mutex<Vec<(String, Value)>>,
    /// The `ingress` events.
    ingress: Mutex<Vec<Value>>,
    /// The `live` events.
    lives: Mutex<Vec<Value>>,
}

impl App {
    fn calls(&self, port: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == port)
            .map(|(_, args)| args.clone())
            .collect()
    }

    fn relay_ports(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name.starts_with("relay"))
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn events(&self) -> Vec<Value> {
        self.ingress.lock().unwrap().clone()
    }

    /// The newest `ingress` event shows the ingress in `state`.
    async fn shows(&self, state: &str) -> bool {
        wait_for(|| {
            self.ingress
                .lock()
                .unwrap()
                .last()
                .is_some_and(|event| event["snapshot"]["state"] == state)
        })
        .await
    }

    /// An `ingress` event after the first `count` shows the ingress in `state`.
    async fn shows_after(&self, count: usize, state: &str) -> bool {
        wait_for(|| {
            self.ingress
                .lock()
                .unwrap()
                .iter()
                .skip(count)
                .any(|event| event["snapshot"]["state"] == state)
        })
        .await
    }

    fn live_state(&self, connection_id: &str) -> Option<Value> {
        self.lives
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event["connectionId"] == connection_id)
            .max_by_key(|event| event["version"].as_u64())
            .map(|event| event["live"]["state"].clone())
    }
}

/// The Telegram connection of the loop in these tests.
fn telegram_record() -> Value {
    json!({
        "connectionId": "tg-1", "platform": "telegram", "workspaceId": "-100", "workspaceName": "Team",
        "enabled": true, "botUserId": null, "appId": null, "orchestratorAgentId": null, "lastErrorCode": null
    })
}

/// What the app answers. Its service routes a Telegram delivery to the loop's connection of that chat (like
/// `MessagingService.deliver` with a `LoopConnection`), answers Slack itself, and fails for the team `T-broken`.
async fn answer(
    app: &App,
    host: &MessagingHost,
    port: &str,
    args: &Value,
) -> Result<Value, String> {
    Ok(match port {
        "relayHost" => json!({ "hostId": "host-1", "signedIn": true }),
        "relayTicket" => {
            let number = app.tickets.fetch_add(1, Ordering::SeqCst) + 1;
            json!({ "ticket": format!("ticket-{number}"), "signalUrl": app.signal_url })
        }
        "relaySlackRoute" => json!({ "ticket": "slack-ticket", "ids": ["T1"] }),
        "relayDiscordRoute" => json!("discord-ticket"),
        "relayTelegramRoute" => json!({ "ticket": "telegram-ticket", "ids": ["-100"] }),
        "relayQueueKey" | "relayOpenQueued" => Value::Null,
        "relayProxy" => json!("DIRECT"),
        "relayWebhookRoute" => json!("webhook-ticket"),
        "relayGithubRoute" => json!("github-ticket"),
        // The app's webhook handler checks the signature: a delivery of the route `forged` does not pass.
        "ingressWebhook" => match args["delivery"]["routeId"].as_str() {
            Some("forged") => json!({ "status": 401 }),
            Some("broken") => return Err("The event service is gone.".into()),
            _ => json!({ "status": 202 }),
        },
        "ingressGithub" => json!({ "status": 202 }),
        "ingressGithubOffline" => Value::Null,
        "ingressDeliver" => {
            let delivery = &args["delivery"];
            match delivery["platform"].as_str() {
                Some("telegram") => host
                    .call(
                        "messaging:service.deliver",
                        json!({ "connectionId": "tg-1", "delivery": delivery }),
                    )
                    .await
                    .map_err(|error| error.message)?,
                _ if args["workspaceId"] == "T-broken" => return Err("The store is gone.".into()),
                _ => {
                    json!({ "status": 200, "contentType": "application/json", "body": "{\"ok\":true}" })
                }
            }
        }
        "connection" => telegram_record(),
        "credentials" => json!({
            "botId": "12", "chatId": "-100", "botUsername": "codebot_bot", "chatTitle": "Team"
        }),
        "allowedRoles" | "pings" | "agents" => json!([]),
        _ => Value::Null,
    })
}

/// Answers every port call (each in its own task, like the app) and keeps the events.
async fn respond(mut events: mpsc::Receiver<HostEvent>, app: Arc<App>, host: Weak<MessagingHost>) {
    while let Some(event) = events.recv().await {
        assert_eq!(event.name, SERVICE_EVENT);
        let payload = event.payload;
        match payload["type"].as_str() {
            Some("ingress") => app.ingress.lock().unwrap().push(payload),
            Some("live") => app.lives.lock().unwrap().push(payload),
            Some("call") => {
                app.arrived.lock().unwrap().push((
                    payload["port"].as_str().unwrap_or_default().to_string(),
                    payload["args"].clone(),
                ));
                let (app, host) = (Arc::clone(&app), host.clone());
                tokio::spawn(async move {
                    let Some(host) = host.upgrade() else { return };
                    let port = payload["port"].as_str().unwrap_or_default().to_string();
                    let args = payload["args"].clone();
                    app.calls.lock().unwrap().push((port.clone(), args.clone()));
                    let mut reply = json!({ "callId": payload["callId"] });
                    match answer(&app, &host, &port, &args).await {
                        Ok(value) => reply["value"] = value,
                        Err(error) => reply["error"] = json!(error),
                    }
                    let _ = host.call("messaging:service.reply", reply).await;
                });
            }
            _ => panic!("a service event of an unknown type: {payload}"),
        }
    }
}

struct Setup {
    host: Arc<MessagingHost>,
    app: Arc<App>,
    signal: Signal,
    root: tempfile::TempDir,
    responder: tokio::task::JoinHandle<()>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.responder.abort();
    }
}

impl Setup {
    async fn new(handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        let signal = Signal::start(handler).await;
        let (events, receiver) = mpsc::channel(256);
        let host = Arc::new(MessagingHost::new(
            events,
            Arc::new(MemoryVault::default()),
            None,
        ));
        let app = Arc::new(App {
            signal_url: signal.url.clone(),
            tickets: AtomicUsize::new(0),
            calls: Mutex::default(),
            arrived: Mutex::default(),
            ingress: Mutex::default(),
            lives: Mutex::default(),
        });
        let responder = tokio::spawn(respond(receiver, Arc::clone(&app), Arc::downgrade(&host)));
        Self {
            host,
            app,
            signal,
            root: tempfile::tempdir().unwrap(),
            responder,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, MessagingError> {
        self.host.call(method, params).await
    }

    async fn open(&self, relay: bool) -> Value {
        let root = self.root.path().to_string_lossy().to_string();
        self.call(
            "messaging:service.open",
            json!({ "downloadsRoot": root, "relay": relay }),
        )
        .await
        .expect("the loop opens")
    }

    /// The app holds the ingress for `platform` (the answer: `{holdId, version, snapshot}`); a new socket comes with its
    /// route ticket and gets ready.
    async fn hold(&mut self, platform: &str, capabilities: &[&str]) -> (Value, Peer, Value) {
        let before = self.app.events().len();
        let held = self
            .call(
                "messaging:service.ingressAcquire",
                json!({ "platform": platform }),
            )
            .await
            .expect("a hold");
        let mut peer = self.signal.peer().await;
        let hello = peer.frame().await;
        peer.ready(capabilities).await;
        assert!(
            self.app.shows_after(before, "online").await,
            "the ingress comes online"
        );
        (held, peer, hello)
    }
}

fn normal_platforms(host: &MessagingHost) -> Vec<Platform> {
    host.drivers().platforms().0
}

#[tokio::test]
async fn the_loop_runs_its_telegram_connection_on_the_relay_ingress() {
    let mut setup = Setup::new(|_| Reply::bytes(404, b"")).await;
    let opened = setup.open(true).await;
    assert_eq!(opened["relay"], json!(true));
    assert_eq!(
        opened["platforms"],
        json!(["slack", "discord", "telegram"]),
        "the relay drivers run in the loop"
    );
    assert_eq!(
        opened["directPlatforms"],
        json!(["slack", "discord", "telegram"])
    );
    // Nobody holds the ingress yet: no socket, no ticket.
    assert!(setup.app.relay_ports().is_empty());
    assert_eq!(
        setup
            .call("messaging:service.ingress", json!({}))
            .await
            .unwrap(),
        json!({ "version": 0, "snapshot": {
            "state": "unavailable", "telegram": false, "slackRoutes": null, "telegramRoutes": null, "discordRoutes": null,
            "webhookReady": false, "githubReady": false
        }})
    );

    setup
        .call(
            "messaging:service.start",
            json!({ "connectionIds": ["tg-1"] }),
        )
        .await
        .unwrap();
    setup
        .call(
            "messaging:service.startConnection",
            json!({ "record": telegram_record() }),
        )
        .await
        .unwrap();
    // The transport holds the ingress for Telegram: the socket opens with the tickets of the app's account.
    let mut peer = setup.signal.peer().await;
    let hello = peer.frame().await;
    assert_eq!(hello["type"], json!("hello"));
    assert_eq!(hello["token"], json!("ticket-1"));
    assert_eq!(hello["telegramRoute"], json!("telegram-ticket"));
    assert_eq!(hello.get("slackRoute"), None);
    let ports = setup.app.relay_ports();
    assert_eq!(ports[0], "relayHost");
    let mut issued = ports[1..3].to_vec();
    issued.sort();
    assert_eq!(issued, vec!["relayTelegramRoute", "relayTicket"]);
    assert_eq!(ports[3..], ["relayProxy", "relayQueueKey"]);
    assert_eq!(
        setup.app.calls("relayTicket"),
        vec![json!({ "hostId": "host-1" })]
    );
    assert_eq!(
        setup.app.calls("relayProxy"),
        vec![json!({ "url": setup.signal.url.replacen("ws", "http", 1) })]
    );

    peer.ready(&["telegram"]).await;
    assert!(setup.app.shows("online").await);
    assert!(
        wait_for(|| setup.app.live_state("tg-1") == Some(json!("connected"))).await,
        "the connection is connected: {:?}",
        setup.app.lives.lock().unwrap()
    );
    // Numbered events, newest last; the state read now is the newest event's.
    let events = setup.app.events();
    let versions: Vec<u64> = events
        .iter()
        .map(|event| event["version"].as_u64().unwrap())
        .collect();
    assert_eq!(versions, (1..=events.len() as u64).collect::<Vec<_>>());
    let changes: Vec<&str> = events
        .iter()
        .map(|event| event["change"].as_str().unwrap())
        .collect();
    assert_eq!(changes, ["state", "ready", "state"]);
    assert_eq!(events[0]["snapshot"]["state"], json!("connecting"));
    let newest = events.last().unwrap().clone();
    assert_eq!(
        newest["snapshot"],
        json!({ "state": "online", "telegram": true, "slackRoutes": null, "telegramRoutes": ["-100"], "discordRoutes": null, "webhookReady": false, "githubReady": false })
    );
    assert_eq!(
        setup
            .call("messaging:service.ingress", json!({}))
            .await
            .unwrap(),
        json!({ "version": newest["version"], "snapshot": newest["snapshot"] })
    );

    // A delivery for the chat: the app routes it to the loop's connection, whose transport takes it.
    let update = json!({
        "update_id": 7,
        "message": {
            "message_id": 1, "date": 0, "new_chat_title": "New name",
            "chat": { "id": -100, "type": "supergroup", "title": "New name" }
        }
    })
    .to_string();
    let body = encode_base64(update.as_bytes());
    peer.send(json!({"type": "telegram-delivery", "version": 1, "botId": "12", "chatId": "-100", "bodyBase64": body}))
        .await;
    assert!(
        wait_for(|| !setup.app.calls("setCredentials").is_empty()).await,
        "the rename reaches the loop: {:?}",
        setup.app.calls.lock().unwrap()
    );
    assert_eq!(
        setup.app.calls("ingressDeliver"),
        vec![json!({
            "workspaceId": "-100",
            "delivery": { "platform": "telegram", "botId": "12", "bodyBase64": body, "linked": false, "queued": false }
        })]
    );
    assert!(
        setup
            .app
            .calls("updateConnection")
            .contains(&json!({ "connectionId": "tg-1", "patch": { "workspaceName": "New name" } })),
        "{:?}",
        setup.app.calls("updateConnection")
    );
    assert_eq!(
        setup.app.calls("setCredentials"),
        vec![json!({ "connectionId": "tg-1", "values": {
            "botId": "12", "chatId": "-100", "botUsername": "codebot_bot", "chatTitle": "New name"
        }})]
    );

    // The loop stops: the socket closes for good, the relay drivers leave the loop, and the ingress is not open.
    setup
        .call("messaging:service.stop", json!({}))
        .await
        .unwrap();
    assert_eq!(peer.end().await, Some(1000));
    assert!(setup.app.shows("unavailable").await);
    assert!(normal_platforms(&setup.host).is_empty());
    let closed = setup
        .call("messaging:service.ingress", json!({}))
        .await
        .unwrap_err();
    assert_eq!(closed.code, INVALID_PARAMS);
    assert_eq!(closed.message, "The relay ingress is not open.");
    let after = setup.app.events().len();
    assert!(
        setup
            .signal
            .quiet(std::time::Duration::from_millis(300))
            .await
    );
    assert_eq!(setup.app.events().len(), after, "no event after the stop");
}

#[tokio::test]
async fn the_app_answers_the_relay_deliveries_and_calls_the_ingress() {
    let mut setup = Setup::new(|request| {
        let body = request.json();
        let upload = request
            .header("content-type")
            .is_some_and(|value| value.starts_with("multipart/form-data"));
        match (upload, body["op"].as_str()) {
            (true, _) => Reply::json(200, json!({ "messageId": "m9" })),
            (false, Some("listRoles")) => {
                Reply::json(200, json!({ "roles": [{ "id": "r1", "name": "Ops" }] }))
            }
            _ => Reply::json(404, json!({ "error": { "code": "unknown_guild" } })),
        }
    })
    .await;
    setup.open(true).await;
    let whatsapp = setup
        .call(
            "messaging:service.ingressAcquire",
            json!({ "platform": "whatsapp" }),
        )
        .await
        .unwrap_err();
    assert_eq!(whatsapp.code, INVALID_PARAMS);

    let (slack, mut peer, hello) = setup.hold("slack", &[]).await;
    assert_eq!(slack["holdId"], json!(1));
    let slack = slack["holdId"].as_u64().unwrap();
    assert_eq!(hello["slackRoute"], json!("slack-ticket"));
    assert_eq!(
        setup.app.events().last().unwrap()["snapshot"]["slackRoutes"],
        json!(["T1"])
    );

    // A Slack delivery: the app's answer goes back to Slack.
    let body = encode_base64(b"{\"type\":\"event_callback\"}");
    peer.send(json!({"type": "slack-delivery", "version": 1, "requestId": "q1", "teamId": "T1", "kind": "events", "retryNum": null, "retryReason": null, "bodyBase64": body}))
        .await;
    assert_eq!(
        peer.frame().await,
        json!({"type": "slack-delivery-result", "version": 1, "requestId": "q1", "status": 200, "contentType": "application/json", "body": "{\"ok\":true}"})
    );
    assert_eq!(
        setup.app.calls("ingressDeliver"),
        vec![json!({
            "workspaceId": "T1",
            "delivery": { "platform": "slack", "kind": "events", "retryNum": null, "bodyBase64": body, "queued": false }
        })]
    );
    // The app fails: Slack hears 503 and tries again later.
    peer.send(json!({"type": "slack-delivery", "version": 1, "requestId": "q2", "teamId": "T-broken", "kind": "interactivity", "retryNum": 1, "retryReason": "http_timeout", "bodyBase64": ""}))
        .await;
    assert_eq!(
        peer.frame().await,
        json!({"type": "slack-delivery-result", "version": 1, "requestId": "q2", "status": 503})
    );

    // Telegram calls go over the socket once Telegram is held too (a new socket with its ticket).
    let online = setup.app.events().last().unwrap()["version"]
        .as_u64()
        .unwrap();
    let (telegram, mut peer, hello) = setup.hold("telegram", &["telegram"]).await;
    assert_eq!(telegram["holdId"], json!(2));
    // The answer has the state after the hold: the new platform closed the online socket.
    assert_ne!(telegram["snapshot"]["state"], json!("online"));
    assert!(telegram["version"].as_u64().unwrap() > online);
    let telegram = telegram["holdId"].as_u64().unwrap();
    assert_eq!(hello["token"], json!("ticket-2"));
    assert_eq!(hello["slackRoute"], json!("slack-ticket"));
    assert_eq!(hello["telegramRoute"], json!("telegram-ticket"));
    let call = tokio::spawn({
        let host = Arc::clone(&setup.host);
        async move {
            host.call(
                "messaging:service.ingressTelegram",
                json!({ "botId": "12", "method": "sendMessage", "params": { "chat_id": -100, "text": "hi" } }),
            )
            .await
        }
    });
    let frame = peer.frame().await;
    assert_eq!(frame["type"], json!("telegram-call"));
    assert_eq!(frame["params"], json!({ "chat_id": -100, "text": "hi" }));
    peer.send(json!({"type": "telegram-call-result", "version": 1, "requestId": frame["requestId"], "ok": true, "result": {"messageId": 5}}))
        .await;
    assert_eq!(call.await.unwrap().unwrap(), json!({ "messageId": 5 }));
    let refused = tokio::spawn({
        let host = Arc::clone(&setup.host);
        async move {
            host.call(
                "messaging:service.ingressTelegram",
                json!({ "botId": "12", "method": "deleteMessage", "params": { "chat_id": -100, "message_id": 5 } }),
            )
            .await
        }
    });
    let frame = peer.frame().await;
    peer.send(json!({"type": "telegram-call-result", "version": 1, "requestId": frame["requestId"], "ok": false, "errorCode": 429, "description": "Too Many Requests", "retryAfter": 3}))
        .await;
    let refused = refused.await.unwrap().unwrap_err();
    assert_eq!(refused.code, ADAPTER_FAILED);
    assert_eq!(
        refused.data,
        Some(
            json!({ "kind": "telegram", "errorCode": 429, "description": "Too Many Requests", "retryAfter": 3 })
        )
    );

    // Discord calls go to the relay's API with the session of the socket.
    let (_, mut peer, hello) = setup.hold("discord", &["telegram"]).await;
    assert_eq!(hello["discordRoute"], json!("discord-ticket"));
    peer.send(
        json!({"type": "discord-session", "version": 1, "token": "session-1", "guilds": ["G1"]}),
    )
    .await;
    assert!(
        wait_for(|| setup.app.events().last().is_some_and(|event| {
            event["change"] == "discordRoutes"
                && event["snapshot"]["discordRoutes"] == json!(["G1"])
        }))
        .await
    );
    let roles = setup
        .call(
            "messaging:service.ingressDiscord",
            json!({ "request": { "op": "listRoles", "guildId": "G1" } }),
        )
        .await
        .unwrap();
    assert_eq!(roles, json!({ "roles": [{ "id": "r1", "name": "Ops" }] }));
    let request = setup.signal.requests().pop().unwrap();
    assert_eq!(request.header("authorization"), Some("Bearer session-1"));
    let uploaded = setup
        .call(
            "messaging:service.ingressDiscord",
            json!({
                "request": { "op": "upload", "guildId": "G1", "channelId": "C1", "replyTo": null, "filename": "notes.txt" },
                "file": { "bytesBase64": encode_base64(b"hello"), "mimeType": "text/plain" }
            }),
        )
        .await
        .unwrap();
    assert_eq!(uploaded, json!({ "messageId": "m9" }));
    assert!(
        setup
            .signal
            .requests()
            .pop()
            .unwrap()
            .text()
            .contains("hello")
    );
    let unknown = setup
        .call(
            "messaging:service.ingressDiscord",
            json!({ "request": { "op": "member", "guildId": "G2", "userId": "U1" } }),
        )
        .await
        .unwrap_err();
    assert_eq!(unknown.code, ADAPTER_FAILED);
    assert_eq!(
        unknown.data,
        Some(
            json!({ "kind": "discord", "op": "member", "code": "unknown_guild", "retryAfterMs": null })
        )
    );
    let bad = setup
        .call(
            "messaging:service.ingressDiscord",
            json!({
                "request": { "op": "upload", "guildId": "G1", "channelId": "C1", "replyTo": null, "filename": "a.txt" },
                "file": { "mimeType": "text/plain" }
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(bad.code, INVALID_PARAMS);

    // A reconnect: the socket opens again with a new ticket.
    setup
        .call("messaging:service.ingressReconnect", json!({}))
        .await
        .unwrap();
    assert_eq!(peer.end().await, Some(1000));
    let mut again = setup.signal.peer().await;
    assert_eq!(again.frame().await["token"], json!("ticket-4"));

    // The holds end once.
    for (hold, released) in [(slack, true), (slack, false), (telegram, true)] {
        assert_eq!(
            setup
                .call(
                    "messaging:service.ingressRelease",
                    json!({ "holdId": hold })
                )
                .await
                .unwrap(),
            json!(released)
        );
    }
}

#[tokio::test]
async fn a_new_open_replaces_the_relay_ingress_and_without_relay_there_is_none() {
    let mut setup = Setup::new(|_| Reply::bytes(404, b"")).await;
    setup.open(true).await;
    let (_, mut peer, _) = setup.hold("slack", &[]).await;
    let before = setup.app.events().len();

    // The app opens the loop again without the relay (its account is gone): the old socket closes for good.
    let opened = setup.open(false).await;
    assert_eq!(opened["relay"], json!(false));
    assert_eq!(opened["platforms"], json!([]));
    assert_eq!(peer.end().await, Some(1000));
    assert!(normal_platforms(&setup.host).is_empty());
    for method in [
        "messaging:service.ingress",
        "messaging:service.ingressReconnect",
    ] {
        let error = setup.call(method, json!({})).await.unwrap_err();
        assert_eq!(error.message, "The relay ingress is not open.");
    }
    assert!(
        setup
            .signal
            .quiet(std::time::Duration::from_millis(300))
            .await
    );
    assert_eq!(
        setup.app.events().len(),
        before,
        "the old ingress sends no event"
    );

    // With the relay again: a new ingress, numbered from the start.
    setup.open(true).await;
    assert_eq!(
        setup
            .call("messaging:service.ingress", json!({}))
            .await
            .unwrap()["version"],
        json!(0)
    );
    let (hold, _peer, hello) = setup.hold("slack", &[]).await;
    assert_eq!(hold["holdId"], json!(1));
    assert_eq!(hello["token"], json!("ticket-2"));
    assert_eq!(setup.app.events()[before]["version"], json!(1));
    assert_eq!(
        normal_platforms(&setup.host),
        vec![Platform::Slack, Platform::Discord, Platform::Telegram]
    );
    setup.host.shutdown().await;
}

/// What the app's `SignalIngress` does once it is attached to the loop's relay ingress: it holds this host's webhook
/// and GitHub routes there (`ingressAcquire {route}`), next to the loop's own holds and the app's link flows. The host
/// keeps one socket, whatever holds it, with every route ticket; each new route opens it again (the old one ends
/// first), as the TypeScript ingress did. The webhook and GitHub deliveries reach the app's handlers in the order the
/// relay sent them, and their statuses go back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_socket_carries_the_messaging_webhook_and_github_routes() {
    let mut setup = Setup::new(|_| Reply::bytes(404, b"")).await;
    setup.open(true).await;
    // The loop's Telegram connection holds the ingress from inside the core.
    setup
        .call(
            "messaging:service.start",
            json!({ "connectionIds": ["tg-1"] }),
        )
        .await
        .unwrap();
    setup
        .call(
            "messaging:service.startConnection",
            json!({ "record": telegram_record() }),
        )
        .await
        .unwrap();
    let mut socket = setup.signal.peer().await;
    let hello = socket.frame().await;
    assert_eq!(hello["telegramRoute"], json!("telegram-ticket"));
    socket.ready(&["telegram"]).await;
    assert!(setup.app.shows("online").await);
    let mut sockets = 1;

    // The app's holds, one after the other: each new route ends the socket and opens the next with its ticket.
    let mut holds = Vec::new();
    for (hold, ready) in [
        (json!({ "route": "webhooks" }), "webhook-ready"),
        (json!({ "route": "github" }), "github-ready"),
        (json!({ "platform": "slack" }), "github-ready"),
    ] {
        let before = setup.app.events().len();
        let held = setup
            .call("messaging:service.ingressAcquire", hold)
            .await
            .unwrap();
        assert_ne!(held["snapshot"]["state"], json!("online"));
        assert_eq!(held["snapshot"]["webhookReady"], json!(false));
        assert_eq!(held["snapshot"]["githubReady"], json!(false));
        holds.push(held["holdId"].as_u64().unwrap());
        assert_eq!(socket.end().await, Some(1000), "the old socket ends");
        socket = setup.signal.peer().await;
        sockets += 1;
        socket.frame().await;
        socket.ready(&["telegram"]).await;
        assert!(setup.app.shows_after(before, "online").await);
        socket
            .send(json!({ "type": "webhook-ready", "version": 1 }))
            .await;
        socket.send(json!({ "type": ready, "version": 1 })).await;
        // The relay's word reaches the ingress before the next hold closes this socket.
        let github = ready == "github-ready";
        assert!(
            wait_for(|| setup.app.events().last().is_some_and(|event| {
                event["snapshot"]["webhookReady"] == json!(true)
                    && event["snapshot"]["githubReady"] == json!(github)
            }))
            .await,
            "{:?}",
            setup.app.events()
        );
    }
    let changes: Vec<Value> = setup
        .app
        .events()
        .iter()
        .map(|event| event["change"].clone())
        .collect();
    assert!(changes.contains(&json!("webhookReady")));
    assert!(changes.contains(&json!("githubReady")));
    // GitHub was ready on the socket that the Slack hold closed: once it is ready again, the app hears how long it
    // was down.
    assert!(
        wait_for(|| !setup.app.calls("ingressGithubOffline").is_empty()).await,
        "the time without GitHub reaches the app"
    );
    let offline = setup.app.calls("ingressGithubOffline");
    assert_eq!(offline.len(), 1);
    let (from, to) = (
        offline[0]["from"].as_u64().unwrap(),
        offline[0]["to"].as_u64().unwrap(),
    );
    assert!(from > 0 && from <= to, "{offline:?}");

    // The last socket has every route ticket, in the TypeScript key order; there is no other socket.
    let tickets: Vec<Value> = setup.app.calls("relayTicket");
    assert_eq!(tickets.len(), sockets);
    assert!(setup.signal.quiet(Duration::from_millis(300)).await);

    // Webhook deliveries in a row: the app gets them in the relay's order, and each status goes back.
    let body = encode_base64(b"{\"event\":\"build\"}");
    let signature = format!("sha256={}", "a".repeat(64));
    for number in 1..=12 {
        let route = match number {
            5 => "forged",
            9 => "broken",
            _ => "route-1",
        };
        socket
            .send(json!({
                "type": "webhook-delivery", "version": 1, "requestId": format!("w{number}"), "routeId": route,
                "timestamp": "1700000000", "deliveryId": format!("d-{number}"), "signature": signature,
                "bodyBase64": body
            }))
            .await;
    }
    socket
        .send(json!({
            "type": "webhook-delivery", "version": 1, "requestId": "w13", "routeId": "route-1",
            "timestamp": "1700000000", "deliveryId": "msg_13", "signature": "v1,c2ln", "bodyBase64": "",
            "format": "standard-webhooks"
        }))
        .await;
    socket
        .send(json!({
            "type": "github-delivery", "version": 1, "requestId": "g1", "event": "push", "deliveryId": "d-g1",
            "bodyBase64": body
        }))
        .await;
    let mut statuses = std::collections::BTreeMap::new();
    for _ in 0..14 {
        let frame = socket.frame().await;
        statuses.insert(
            frame["requestId"].as_str().unwrap().to_string(),
            (frame["type"].clone(), frame["status"].clone()),
        );
    }
    for number in 1..=13 {
        let status = match number {
            5 => 401,
            9 => 503,
            _ => 202,
        };
        assert_eq!(
            statuses[&format!("w{number}")],
            (json!("webhook-delivery-result"), json!(status)),
            "w{number}"
        );
    }
    assert_eq!(
        statuses["g1"],
        (json!("github-delivery-result"), json!(202))
    );
    let arrived: Vec<Value> = setup
        .app
        .arrived
        .lock()
        .unwrap()
        .iter()
        .filter(|(port, _)| port == "ingressWebhook")
        .map(|(_, args)| args["delivery"]["deliveryId"].clone())
        .collect();
    let expected: Vec<Value> = (1..=12)
        .map(|number| json!(format!("d-{number}")))
        .chain([json!("msg_13")])
        .collect();
    assert_eq!(arrived, expected, "the app gets them in the relay's order");
    let standard = setup
        .app
        .calls("ingressWebhook")
        .into_iter()
        .find(|args| args["delivery"]["deliveryId"] == "msg_13")
        .unwrap();
    assert_eq!(
        serde_json::to_string(&standard).unwrap(),
        r#"{"delivery":{"routeId":"route-1","deliveryId":"msg_13","timestamp":"1700000000","signature":"v1,c2ln","bodyBase64":"","format":"standard-webhooks"}}"#
    );
    assert_eq!(
        serde_json::to_string(&setup.app.calls("ingressGithub")[0]).unwrap(),
        format!(r#"{{"delivery":{{"event":"push","deliveryId":"d-g1","bodyBase64":"{body}"}}}}"#)
    );

    // The app lets go of its holds: the loop's Telegram connection still holds the one socket.
    for hold in holds {
        assert_eq!(
            setup
                .call(
                    "messaging:service.ingressRelease",
                    json!({ "holdId": hold })
                )
                .await
                .unwrap(),
            json!(true)
        );
    }
    assert!(socket.silent(Duration::from_millis(300)).await);
    assert!(setup.signal.quiet(Duration::from_millis(10)).await);
    setup
        .call("messaging:service.stop", json!({}))
        .await
        .unwrap();
    assert_eq!(socket.end().await, Some(1000));
}
