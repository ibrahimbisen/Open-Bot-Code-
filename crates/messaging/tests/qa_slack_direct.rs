//! QA-MSG: Slack direct mode (Web API with the `xoxb-` token, Socket Mode with the `xapp-` token) against local
//! mock servers: the probe while offline, 429 with `Retry-After`, a token revoked mid-session, long answers split,
//! Socket Mode's routine `disconnect` and a revoked app token, and a Socket Mode connection that goes silent.
mod qa_support;

use async_trait::async_trait;
use codebot_messaging::direct::{DirectErrorCode, DirectOrigins, DirectTokens, probe};
use codebot_messaging::slack::adapter::SlackAdapter;
use codebot_messaging::slack::socket_mode::{SlackSocketMode, SocketModeOptions};
use codebot_messaging::slack::web_api::SlackWebApi;
use codebot_messaging::backoff::ClientEnd;
use codebot_messaging::types::*;
use codebot_messaging::ws::Message;
use futures_util::{SinkExt, StreamExt};
use qa_support::{AsyncMock, Reply, free_port, handler, wait_until};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const BOT: &str = "xoxb-qa-bot-token-for-tests-only";
const APP: &str = "xapp-1-qa-app-token-for-tests-only";

fn ok(extra: Value) -> Option<Reply> {
    let mut body = json!({"ok": true});
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    Some(Reply::json(200, body))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_probe_while_offline_says_unreachable_not_that_the_token_was_refused() {
    let origins = DirectOrigins {
        slack_api: format!("http://127.0.0.1:{}", free_port()),
        ..DirectOrigins::default()
    };
    let tokens = DirectTokens {
        bot_token: BOT.into(),
        app_token: Some(APP.into()),
    };
    let error = probe(Platform::Slack, &tokens, None, &origins)
        .await
        .unwrap_err();
    assert_eq!(
        error.code,
        DirectErrorCode::Unreachable,
        "offline Slack probe answered {:?}: {}",
        error.code,
        error.message
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_discord_and_telegram_probes_say_unreachable() {
    let closed = format!("http://127.0.0.1:{}", free_port());
    let origins = DirectOrigins {
        discord_api: closed.clone(),
        telegram_api: closed,
        ..DirectOrigins::default()
    };
    let discord = DirectTokens {
        bot_token: "MTk4NjIyNDgzNDcxOTI1MjQ4.QAqaTk.ZnCjm1XVW7vRze4b7Cq4se7kKWsAbCdEfGhIjKlM".into(),
        app_token: None,
    };
    let telegram = DirectTokens {
        bot_token: "4242:AAqaTelegramTokenForTestsOnly_0123456789".into(),
        app_token: None,
    };
    for (platform, tokens) in [(Platform::Discord, discord), (Platform::Telegram, telegram)] {
        let error = probe(platform, &tokens, None, &origins).await.unwrap_err();
        assert_eq!(error.code, DirectErrorCode::Unreachable, "{platform:?}: {}", error.message);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_429_waits_retry_after_then_gives_up_with_ratelimited() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let mock = AsyncMock::start(handler(move |request| {
        let count = Arc::clone(&count);
        async move {
            let n = count.fetch_add(1, Ordering::SeqCst);
            let channel = request.form().get("channel").cloned().unwrap_or_default();
            if channel == "CBUSY" || n == 0 {
                return Some(
                    Reply::json(429, json!({"ok": false, "error": "ratelimited"})).header("Retry-After", "1"),
                );
            }
            ok(json!({"ts": "1.5"}))
        }
    }))
    .await;
    let api = SlackWebApi::new(BOT, Some(&mock.origin), Arc::new(|_| {}));
    let started = Instant::now();
    let answer = api
        .call("chat.postMessage", json!({"channel": "C1", "text": "x"}), None)
        .await
        .unwrap();
    assert_eq!(answer["ts"], "1.5");
    assert!(started.elapsed() >= Duration::from_millis(950));
    assert_eq!(mock.requests()[0].header("authorization"), Some(format!("Bearer {BOT}").as_str()));

    let before = calls.load(Ordering::SeqCst);
    let error = api
        .call("chat.postMessage", json!({"channel": "CBUSY", "text": "x"}), None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("ratelimited"), "{error}");
    assert_eq!(calls.load(Ordering::SeqCst) - before, 4, "one call and three retries");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_revoked_mid_session_becomes_invalid_token_and_long_answers_split() {
    let revoked = Arc::new(Mutex::new(false));
    let flag = Arc::clone(&revoked);
    let texts: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = Arc::clone(&texts);
    let mock = AsyncMock::start(handler(move |request| {
        let (flag, log) = (Arc::clone(&flag), Arc::clone(&log));
        async move {
            if *flag.lock().unwrap() {
                return Some(Reply::json(200, json!({"ok": false, "error": "token_revoked"})));
            }
            let form = request.form();
            log.lock().unwrap().push(form.get("text").cloned().unwrap_or_default());
            let n = log.lock().unwrap().len();
            ok(json!({"ts": format!("{n}.0")}))
        }
    }))
    .await;
    let adapter = SlackAdapter::new(SlackWebApi::new(BOT, Some(&mock.origin), Arc::new(|_| {})));
    let target = MessageTarget {
        platform_channel_id: "C1".into(),
        reply_thread_id: Some("9.9".into()),
    };
    let words: Vec<String> = (0..2_000).map(|i| format!("s{i:04}")).collect();
    let first = adapter
        .post_answer(
            &target,
            &words.chunks(15).map(|line| line.join(" ")).collect::<Vec<_>>().join("\n"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(first, "1.0");
    let texts = texts.lock().unwrap().clone();
    assert!(texts.len() >= 3, "{} parts", texts.len());
    for text in &texts {
        assert!(text.encode_utf16().count() <= 4_000, "a Slack part of {} units", text.len());
    }
    let joined = texts.join(" ");
    let mut at = 0;
    for word in &words {
        at += joined[at..].find(word.as_str()).unwrap_or_else(|| panic!("{word} missing"));
    }

    *revoked.lock().unwrap() = true;
    let error = adapter
        .post(&target, &MessageBody::text("after revoke"))
        .await
        .unwrap_err();
    assert!(
        matches!(error, AdapterError::Connection(ConnectionState::InvalidToken)),
        "{error:?}"
    );
}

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

fn event(id: &str) -> Value {
    json!({"type": "events_api", "envelope_id": format!("env-{id}"), "retry_attempt": 0, "payload": {
        "type": "event_callback", "team_id": "T1", "api_app_id": "A1", "event_id": id,
        "event": {"type": "app_mention", "channel": "C1", "ts": "5.5", "user": "U1", "text": "<@UBOT> hi"}}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn socket_mode_reconnects_after_disconnect_and_stops_when_the_app_token_is_revoked() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let opens = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&opens);
    let api = AsyncMock::start(handler(move |request| {
        let (count, ws_url) = (Arc::clone(&count), ws_url.clone());
        async move {
            assert_eq!(request.path, "/api/apps.connections.open");
            assert_eq!(request.header("authorization"), Some(format!("Bearer {APP}").as_str()));
            if count.fetch_add(1, Ordering::SeqCst) >= 2 {
                return Some(Reply::json(200, json!({"ok": false, "error": "token_revoked"})));
            }
            ok(json!({"url": ws_url}))
        }
    }))
    .await;
    let acks: Arc<Mutex<Vec<String>>> = Arc::default();
    let ack_log = Arc::clone(&acks);
    let server = tokio::spawn(async move {
        for session in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let send = |v: Value| Message::text(v.to_string());
            socket.send(send(json!({"type": "hello"}))).await.unwrap();
            socket.send(send(event(&format!("Ev{session}")))).await.unwrap();
            if let Some(Ok(Message::Text(text))) = socket.next().await {
                ack_log.lock().unwrap().push(text.to_string());
            }
            // Slack's routine refresh: a warning, then the socket is closed by the server
            socket
                .send(send(json!({"type": "disconnect", "reason": "refresh_requested"})))
                .await
                .unwrap();
            let _ = socket.close(None).await;
        }
    });
    let deliveries = Arc::new(Deliveries::default());
    let client = SlackSocketMode::new(
        APP,
        deliveries.clone(),
        Arc::new(|_| {}),
        SocketModeOptions {
            api_origin: api.origin.clone(),
            retry_delay: Duration::from_millis(20),
            max_retry_delay: Duration::from_millis(100),
            ..SocketModeOptions::default()
        },
    );
    let ended = tokio::time::timeout(Duration::from_secs(10), client.run(CancellationToken::new()))
        .await
        .expect("the client stops by itself once the token is refused");
    assert_eq!(ended, ClientEnd::Refused);
    server.await.unwrap();
    assert_eq!(opens.load(Ordering::SeqCst), 3);
    assert_eq!(deliveries.0.lock().unwrap().len(), 2, "one event from each socket");
    let acks = acks.lock().unwrap().clone();
    assert_eq!(acks[0], json!({"envelope_id": "env-Ev0"}).to_string());
    assert_eq!(acks[1], json!({"envelope_id": "env-Ev1"}).to_string());
}

/// The network under a Socket Mode connection goes away without a FIN (laptop sleep, NAT timeout, Wi-Fi switch):
/// the server sends nothing more and answers no ping. Slack pings its clients every few seconds; a client that
/// hears nothing for a minute must open a new connection, or the connection shows `connected` and loses every
/// event. With the default timings (a ping after 30 s, 10 s for its pong) this takes about 40 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn socket_mode_replaces_a_connection_that_went_silent() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let opens = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&opens);
    let api = AsyncMock::start(handler(move |_request| {
        let (count, ws_url) = (Arc::clone(&count), ws_url.clone());
        async move {
            count.fetch_add(1, Ordering::SeqCst);
            ok(json!({"url": ws_url}))
        }
    }))
    .await;
    let server = tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            socket
                .send(Message::text(json!({"type": "hello"}).to_string()))
                .await
                .unwrap();
            // silent from now on: never read, never write, keep the TCP connection open
            held.push(socket);
        }
    });
    let client = SlackSocketMode::new(
        APP,
        Arc::new(Deliveries::default()),
        Arc::new(|_| {}),
        SocketModeOptions {
            api_origin: api.origin.clone(),
            retry_delay: Duration::from_millis(20),
            max_retry_delay: Duration::from_millis(100),
            ..SocketModeOptions::default()
        },
    );
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let run = tokio::spawn(async move { client.run(stop).await });
    let replaced = wait_until(70, || opens.load(Ordering::SeqCst) >= 2).await;
    cancel.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(5), run).await;
    server.abort();
    assert!(replaced, "a silent Socket Mode connection was kept for 70 s; no new connection was opened");
}
