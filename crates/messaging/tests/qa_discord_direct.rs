//! QA-MSG: Discord direct mode (REST and gateway with the user's own bot token) against local mock servers:
//! 429 with `retry_after` in the JSON body or only in the `Retry-After` header, long answers split under the
//! 2000-character limit, a failed edit replaced by a new post, the guild check against ids that are not
//! snowflakes, the server list of a bot in more than 200 servers, and the gateway's resume and zombie handling.
mod qa_support;

use async_trait::async_trait;
use codebot_messaging::direct::{DirectErrorCode, DirectOrigins, DirectTokens, probe};
use codebot_messaging::discord::adapter::DiscordAdapter;
use codebot_messaging::discord::api::DiscordApi;
use codebot_messaging::discord::gateway::{DiscordGateway, GatewayOptions};
use codebot_messaging::discord::rest::DiscordRest;
use codebot_messaging::types::*;
use codebot_messaging::ws::Message;
use futures_util::{SinkExt, StreamExt};
use qa_support::{AsyncMock, Reply, handler, wait_until};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "MTk4NjIyNDgzNDcxOTI1MjQ4.QAqaTk.ZnCjm1XVW7vRze4b7Cq4se7kKWsAbCdEfGhIjKlM";

fn target(channel: &str) -> MessageTarget {
    MessageTarget {
        platform_channel_id: channel.into(),
        reply_thread_id: None,
    }
}

fn adapter(origin: &str) -> DiscordAdapter {
    let api: Arc<dyn DiscordApi> = Arc::new(DiscordRest::new(origin, TOKEN, "77"));
    DiscordAdapter::with_api(api, "1", "Guild", "77", Arc::new(|_| {}))
}

fn channel_reply(path: &str) -> Option<Reply> {
    match path {
        "/channels/100" => Some(Reply::json(200, json!({"id": "100", "guild_id": "1", "name": "general"}))),
        "/channels/200" => Some(Reply::json(200, json!({"id": "200", "guild_id": "2", "name": "elsewhere"}))),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_429_is_retried_after_the_json_retry_after_or_the_header() {
    let posts = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&posts);
    let mock = AsyncMock::start(handler(move |request| {
        let count = Arc::clone(&count);
        async move {
            let path = request.path.clone();
            if request.method == "GET" {
                return channel_reply(&path).or(Some(Reply::json(404, json!({"code": 10003}))));
            }
            match count.fetch_add(1, Ordering::SeqCst) {
                0 => Some(Reply::json(429, json!({"message": "You are being rate limited.", "retry_after": 0.3, "global": false}))),
                // a proxy or Cloudflare answer: no JSON, only the header
                1 => Some(Reply::bytes(429, b"<html>slow down</html>").header("Retry-After", "1")),
                _ => Some(Reply::json(200, json!({"id": "555"}))),
            }
        }
    }))
    .await;
    let adapter = adapter(&mock.origin);
    let started = Instant::now();
    let id = adapter.post(&target("100"), &MessageBody::text("hi")).await.unwrap();
    assert_eq!(id, "555");
    assert_eq!(posts.load(Ordering::SeqCst), 3);
    assert!(started.elapsed() >= Duration::from_millis(1_250), "waited 0.3 s and then 1 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_answers_are_split_under_2000_units_in_order_and_a_failed_edit_is_replaced() {
    let sent: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::default();
    let log = Arc::clone(&sent);
    let mock = AsyncMock::start(handler(move |request| {
        let log = Arc::clone(&log);
        async move {
            let path = request.path.split('?').next().unwrap_or("").to_string();
            if request.method == "GET" {
                return channel_reply(&path);
            }
            let mut list = log.lock().unwrap();
            list.push((request.method.clone(), path.clone(), request.json()));
            match (request.method.as_str(), path.as_str()) {
                ("PATCH", _) => Some(Reply::json(404, json!({"code": 10008, "message": "Unknown Message"}))),
                ("DELETE", _) => Some(Reply::bytes(204, b"")),
                _ => Some(Reply::json(200, json!({"id": format!("{}", 600 + list.len())}))),
            }
        }
    }))
    .await;
    let adapter = adapter(&mock.origin);
    let words: Vec<String> = (0..700).map(|i| format!("n{i:04}\u{1F680}\u{00E9}")).collect();
    // lines of 12 words, as an answer has them (one line longer than a part is cut hard, mid-word, as in TS)
    let markdown = words.chunks(12).map(|line| line.join(" ")).collect::<Vec<_>>().join("\n");
    let first = adapter
        .post_answer(&target("100"), &markdown, Some("590"))
        .await
        .unwrap();
    let sent = sent.lock().unwrap().clone();
    assert_eq!(sent[0].0, "PATCH", "the status post is edited first");
    assert_eq!(sent[1].0, "DELETE", "the edit failed: the old post is removed");
    assert_eq!(sent[1].1, "/channels/100/messages/590");
    let posts: Vec<&str> = sent
        .iter()
        .filter(|(m, _, _)| m == "POST")
        .map(|(_, _, body)| body["content"].as_str().unwrap())
        .collect();
    assert!(posts.len() >= 3, "{} posts", posts.len());
    assert_eq!(first, "603", "the id of the first new post");
    let mut joined = String::new();
    for content in &posts {
        let units = content.encode_utf16().count();
        assert!(units <= 2_000, "a post of {units} UTF-16 units is over Discord's limit");
        joined.push_str(content);
        joined.push(' ');
    }
    let mut at = 0usize;
    for word in &words {
        at += joined[at..]
            .find(word.as_str())
            .unwrap_or_else(|| panic!("{word} missing or out of order"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "QA bug #2"]
async fn ids_that_are_not_snowflakes_never_reach_the_rest_path() {
    let mock = AsyncMock::start(handler(|request| async move {
        let path = request.path.clone();
        if request.method == "GET" {
            return channel_reply(&path).or(Some(Reply::json(200, json!({"user": {"id": "5", "username": "x"}}))));
        }
        Some(Reply::bytes(204, b""))
    }))
    .await;
    let adapter = adapter(&mock.origin);
    // An agent picks the message id of a reaction or a delete. Channel 100 is in guild 1 (checked);
    // the ids walk out of it to channel 200 of guild 2.
    let _ = adapter
        .add_emoji(&target("100"), "1/../../200/messages/9", "\u{1F44D}")
        .await;
    let _ = adapter.remove(&target("100"), "1/../../200/messages/9").await;
    let _ = adapter
        .edit(&target("100"), "9?x=", &MessageBody::text("t"))
        .await;
    let walked: Vec<String> = mock
        .requests()
        .into_iter()
        .filter(|r| r.method != "GET")
        .map(|r| format!("{} {}", r.method, r.path))
        .collect();
    assert!(
        walked.is_empty(),
        "ids with '/', '..' or '?' went into REST paths after the guild check passed for channel 100: {walked:#?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "QA bug #4"]
async fn the_probe_finds_a_server_after_the_first_200() {
    let mock = AsyncMock::start(handler(|request| async move {
        let (path, query) = request.path.split_once('?').unwrap_or((request.path.as_str(), ""));
        match path {
            "/users/@me" => Some(Reply::json(200, json!({"id": "9", "username": "qa", "bot": true}))),
            "/oauth2/applications/@me" => Some(Reply::json(200, json!({"id": "77"}))),
            "/users/@me/guilds" => {
                // Discord pages the list: 200 at most, the next page with `after=<last id>`.
                let after: u64 = query
                    .split('&')
                    .find_map(|p| p.strip_prefix("after="))
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                let guilds: Vec<Value> = (1..=250u64)
                    .filter(|id| *id > after)
                    .take(200)
                    .map(|id| json!({"id": id.to_string(), "name": format!("server {id}")}))
                    .collect();
                Some(Reply::json(200, json!(guilds)))
            }
            _ => Some(Reply::json(404, json!({"code": 0}))),
        }
    }))
    .await;
    let origins = DirectOrigins {
        discord_api: mock.origin.clone(),
        ..DirectOrigins::default()
    };
    let tokens = DirectTokens {
        bot_token: TOKEN.into(),
        app_token: None,
    };
    let found = probe(Platform::Discord, &tokens, Some("230"), &origins).await;
    match found {
        Ok(probe) => assert_eq!(probe.place.unwrap().name, "server 230"),
        Err(error) => {
            assert_ne!(error.code, DirectErrorCode::NotInPlace, "{}", error.message);
            panic!("{error:?}");
        }
    }
}

/// A transport that keeps the deliveries.
#[derive(Default)]
struct Deliveries(Mutex<Vec<IngressDelivery>>);

#[async_trait]
impl MessagingTransport for Deliveries {
    fn start(&self, _sink: Arc<dyn TransportSink>) {}
    async fn stop(&self) {}
    async fn deliver(&self, delivery: IngressDelivery) -> IngressAnswer {
        self.0.lock().unwrap().push(delivery);
        IngressAnswer::OK
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_gateway_resumes_after_op7_and_reconnects_a_zombie_session() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let resume_url = url.clone();
    let opened: Arc<Mutex<Vec<Value>>> = Arc::default();
    let log = Arc::clone(&opened);
    let server = tokio::spawn(async move {
        for session in 0..3 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let send = |v: Value| Message::text(v.to_string());
            socket
                .send(send(json!({"op": 10, "d": {"heartbeat_interval": 200}})))
                .await
                .unwrap();
            // the first frame the client sends after HELLO: IDENTIFY or RESUME
            let first = loop {
                match socket.next().await {
                    Some(Ok(Message::Text(text))) => {
                        let v: Value = serde_json::from_str(text.as_str()).unwrap();
                        if v["op"] != 1 {
                            break v;
                        }
                    }
                    Some(Ok(_)) => {}
                    _ => panic!("the client went away"),
                }
            };
            log.lock().unwrap().push(first.clone());
            match session {
                0 => {
                    socket.send(send(json!({"op": 0, "s": 1, "t": "READY", "d": {"session_id": "S1",
                        "resume_gateway_url": resume_url, "user": {"id": "9"}}}))).await.unwrap();
                    socket.send(send(json!({"op": 7, "d": null}))).await.unwrap();
                    while let Some(Ok(_)) = socket.next().await {}
                }
                1 => {
                    socket.send(send(json!({"op": 0, "s": 2, "t": "RESUMED", "d": {}}))).await.unwrap();
                    // a zombie: heartbeats are never acknowledged; the client must give up on this socket
                    let started = Instant::now();
                    while let Some(Ok(_)) = socket.next().await {}
                    log.lock().unwrap().push(json!({"zombieClosedAfterMs": started.elapsed().as_millis() as u64}));
                }
                _ => {
                    while let Some(Ok(_)) = socket.next().await {}
                }
            }
        }
    });
    let rest = Arc::new(DiscordRest::new("http://127.0.0.1:9", TOKEN, "77"));
    let states: Arc<Mutex<Vec<IngressState>>> = Arc::default();
    let report_to = Arc::clone(&states);
    let gateway = DiscordGateway::new(
        TOKEN,
        "1",
        rest,
        Arc::new(Deliveries::default()),
        Arc::new(move |s| report_to.lock().unwrap().push(s)),
        GatewayOptions {
            url: url.clone(),
            retry_delay: Duration::from_millis(30),
            max_retry_delay: Duration::from_millis(100),
        },
    );
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let run = tokio::spawn(async move { gateway.run(stop).await });
    assert!(
        wait_until(8, || opened.lock().unwrap().len() >= 4).await,
        "sessions seen: {:#?}",
        opened.lock().unwrap()
    );
    cancel.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(5), run).await;
    server.abort();
    let opened = opened.lock().unwrap().clone();
    assert_eq!(opened[0]["op"], 2, "a new session identifies");
    assert_eq!(opened[0]["d"]["token"], TOKEN);
    assert_eq!(opened[1]["op"], 6, "after op 7 the session is resumed: {}", opened[1]);
    assert_eq!(opened[1]["d"]["session_id"], "S1");
    assert_eq!(opened[1]["d"]["seq"], 1);
    let zombie_ms = opened[2]["zombieClosedAfterMs"].as_u64().unwrap();
    assert!(zombie_ms <= 1_000, "a session without heartbeat acks was closed after {zombie_ms} ms");
    assert_eq!(opened[3]["op"], 6, "the zombie session is resumed: {}", opened[3]);
    assert_eq!(opened[3]["d"]["seq"], 2);
    assert!(states.lock().unwrap().contains(&IngressState::Online));
}
