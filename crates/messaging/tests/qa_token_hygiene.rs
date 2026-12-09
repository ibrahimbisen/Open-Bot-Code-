//! QA-MSG: bot tokens never leave the vault and the request itself. The tests run direct connections and probes
//! through the failure paths (unreachable, 401, 404, 429, 5xx, refused app token) and check every log line of this
//! test binary (a global tracing subscriber), every bridge event and every error the bridge would send to the app
//! for the secret part of each token. Telegram is the risky one: its token is part of every URL.
mod qa_support;

use codebot_messaging::direct::driver::DirectClientOptions;
use codebot_messaging::direct::vault::{MemoryVault, TokenVault};
use codebot_messaging::direct::{DirectOrigins, DirectTokens};
use codebot_messaging::host::{HostEvent, MessagingHost};
use qa_support::{AsyncMock, Reply, capture_logs, free_port, handler, logs};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

const TG_SECRET: &str = "AAqaSecretTelegramPart_0123456789xyz";
const DC_SECRET: &str = "ZnCjm1XVW7vRze4b7Cq4se7kKWsAbSecretDc";
const SLACK_BOT_SECRET: &str = "xoxb-qa-secret-bot-part";
const SLACK_APP_SECRET: &str = "xapp-1-qa-secret-app-part";

fn tg_token() -> String {
    format!("4242:{TG_SECRET}")
}

fn dc_token() -> String {
    format!("MTk4NjIyNDgzNDcxOTI1MjQ4.QAqaTk.{DC_SECRET}")
}

fn secrets() -> [&'static str; 4] {
    [TG_SECRET, DC_SECRET, SLACK_BOT_SECRET, SLACK_APP_SECRET]
}

/// Everything that could carry a token out: logs, events, error texts and error data.
fn assert_clean(what: &str, texts: &[String]) {
    for text in texts {
        for secret in secrets() {
            assert!(
                !text.contains(secret),
                "{what}: a token is in {text:?}"
            );
        }
    }
}

fn host(origins: DirectOrigins) -> (MessagingHost, mpsc::Receiver<HostEvent>, Arc<MemoryVault>) {
    let (tx, rx) = mpsc::channel(1024);
    let vault = Arc::new(MemoryVault::default());
    let host = MessagingHost::with_settings(
        tx,
        vault.clone(),
        None,
        origins,
        DirectClientOptions {
            retry_delay: Duration::from_millis(20),
            max_retry_delay: Duration::from_millis(100),
            telegram_long_poll_seconds: 0,
        },
    );
    (host, rx, vault)
}

async fn errors_of(host: &MessagingHost, calls: &[(&str, Value)]) -> Vec<String> {
    let mut out = Vec::new();
    for (method, params) in calls {
        match host.call(method, params.clone()).await {
            Ok(value) => out.push(value.to_string()),
            Err(error) => out.push(format!("{error:?} {}", error.message)),
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failing_probes_of_all_platforms_never_show_a_token() {
    capture_logs();
    let closed = format!("http://127.0.0.1:{}", free_port());
    let offline = DirectOrigins {
        slack_api: closed.clone(),
        discord_api: closed.clone(),
        discord_gateway: closed.replace("http", "ws"),
        telegram_api: closed,
    };
    let refusing = AsyncMock::start(handler(|request| async move {
        Some(if request.path.starts_with("/bot") {
            Reply::json(401, json!({"ok": false, "error_code": 401, "description": "Unauthorized"}))
        } else if request.path.starts_with("/api/") {
            Reply::json(200, json!({"ok": false, "error": "invalid_auth"}))
        } else {
            Reply::json(401, json!({"message": "401: Unauthorized", "code": 0}))
        })
    }))
    .await;
    let refused = DirectOrigins {
        slack_api: refusing.origin.clone(),
        discord_api: refusing.origin.clone(),
        discord_gateway: "ws://127.0.0.1:9".into(),
        telegram_api: refusing.origin.clone(),
    };
    let calls = [
        ("messaging:direct.probe", json!({"platform": "telegram", "botToken": tg_token(), "place": "-100"})),
        ("messaging:direct.probe", json!({"platform": "discord", "botToken": dc_token(), "place": "1"})),
        ("messaging:direct.probe", json!({"platform": "slack", "botToken": SLACK_BOT_SECRET, "appToken": SLACK_APP_SECRET})),
        // malformed tokens: the format error must not repeat the token either
        ("messaging:direct.check", json!({"platform": "telegram", "botToken": format!("{} ", tg_token())})),
        ("messaging:direct.check", json!({"platform": "slack", "botToken": SLACK_APP_SECRET, "appToken": SLACK_BOT_SECRET})),
    ];
    let mut texts = Vec::new();
    for origins in [offline, refused] {
        let (host, _rx, _) = host(origins);
        texts.extend(errors_of(&host, &calls).await);
        host.shutdown().await;
    }
    assert!(texts.iter().any(|t| t.contains("invalid_token")), "{texts:#?}");
    assert_clean("probe answers", &texts);
    assert_clean("logs", &logs());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_telegram_connection_through_502_429_401_and_failed_sends_never_shows_its_token() {
    capture_logs();
    let polls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&polls);
    let api = AsyncMock::start(handler(move |request| {
        let count = Arc::clone(&count);
        async move {
            let method = request.path.rsplit('/').next().unwrap_or("").to_string();
            Some(match method.as_str() {
                "getMe" => Reply::json(200, json!({"ok": true, "result": {"id": 4242, "username": "qa_bot"}})),
                "getUpdates" => match count.fetch_add(1, Ordering::SeqCst) {
                    0 => Reply::bytes(502, b"<html>Bad Gateway</html>"),
                    1 => Reply::json(429, json!({"ok": false, "error_code": 429, "description": "Too Many Requests", "parameters": {"retry_after": 1}})),
                    2 => Reply::json(200, json!({"ok": true, "result": []})),
                    _ => Reply::json(401, json!({"ok": false, "error_code": 401, "description": "Unauthorized"})),
                },
                "sendMessage" => Reply::json(400, json!({"ok": false, "error_code": 400, "description": "Bad Request: chat not found"})),
                "getFile" => Reply::json(200, json!({"ok": true, "result": {"file_id": "F", "file_size": 3, "file_path": "a/b.txt"}})),
                _ => Reply::bytes(404, b"no"),
            })
        }
    }))
    .await;
    let (host, mut rx, vault) = host(DirectOrigins {
        telegram_api: api.origin.clone(),
        ..DirectOrigins::default()
    });
    vault
        .set("tg1", &DirectTokens { bot_token: tg_token(), app_token: None })
        .await
        .unwrap();
    let opened = host
        .call(
            "messaging:conn.open",
            json!({"connectionId": "tg1", "platform": "telegram", "credentials": {"chatId": "-100", "chatTitle": "Team"}}),
        )
        .await
        .unwrap();
    let handle = opened["handle"].as_u64().unwrap();
    let identity = host
        .call("messaging:conn.identify", json!({"handle": handle}))
        .await
        .unwrap();
    host.call("messaging:conn.start", json!({"handle": handle, "identity": identity}))
        .await
        .unwrap();
    let mut texts = errors_of(
        &host,
        &[
            ("messaging:conn.call", json!({"handle": handle, "op": "post", "args": {"target": {"platformChannelId": "-100", "replyThreadId": null}, "body": {"text": "x"}}})),
            ("messaging:conn.call", json!({"handle": handle, "op": "download", "args": {"file": {"id": "F", "name": "b.txt", "mimeType": "text/plain", "size": 3, "url": "F"}, "destination": "/nonexistent-dir/qa/b.txt", "maxBytes": 10}})),
        ],
    )
    .await;
    // wait for the refused token, keeping every event
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut refused = false;
    while !refused {
        let Ok(Some(event)) = tokio::time::timeout_at(deadline, rx.recv()).await else { break };
        refused = event.payload["state"] == "invalid_token";
        texts.push(event.payload.to_string());
    }
    assert!(refused, "the 401 ended in invalid_token: {texts:#?}");
    host.shutdown().await;
    assert_clean("events and answers", &texts);
    assert_clean("logs", &logs());
}
