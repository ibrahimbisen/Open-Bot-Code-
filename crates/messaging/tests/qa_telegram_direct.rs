//! QA-MSG: Telegram direct mode (Bot API with the user's own token) against local mock servers that behave like
//! the Bot API: 429 with `parameters.retry_after`, long answers split under the 4096-character message limit,
//! edits in place, files in and out, offline then online, and Telegram's one-reader rule for `getUpdates` (a new
//! `getUpdates` ends the long poll that was running with 409 "terminated by other getUpdates request").
mod qa_support;

use async_trait::async_trait;
use codebot_messaging::direct::driver::{DirectClientOptions, DirectDriver};
use codebot_messaging::direct::{DirectOrigins, DirectTokens, probe};
use codebot_messaging::discord::api::{DiscordApi, DiscordApiRequest, DiscordUploadFile};
use codebot_messaging::ingress::{Ingress, LocalIngress};
use codebot_messaging::telegram::adapter::TelegramAdapter;
use codebot_messaging::telegram::bot_api::BotApiGateway;
use codebot_messaging::telegram::chats::TelegramChatState;
use codebot_messaging::types::*;
use qa_support::{AsyncMock, Reply, Request, Sink, free_port, handler, wait_until};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOKEN: &str = "4242:AAqaTelegramTokenForTestsOnly_0123456789";

struct NoDiscord;

#[async_trait]
impl DiscordApi for NoDiscord {
    async fn call(&self, _: DiscordApiRequest, _: Option<DiscordUploadFile>) -> AdapterResult<Value> {
        Err(AdapterError::other("no discord"))
    }
}

fn ok(result: Value) -> Option<Reply> {
    Some(Reply::json(200, json!({"ok": true, "result": result})))
}

fn fail(code: u16, description: &str) -> Option<Reply> {
    Some(Reply::json(
        code,
        json!({"ok": false, "error_code": code, "description": description}),
    ))
}

fn method_of(request: &Request) -> Option<String> {
    request
        .path
        .strip_prefix(&format!("/bot{TOKEN}/"))
        .map(str::to_string)
}

fn adapter(origin: &str) -> TelegramAdapter {
    let gateway = Arc::new(BotApiGateway::new(origin, TOKEN));
    let ingress: Arc<dyn Ingress> = Arc::new(LocalIngress::new(gateway, Arc::new(NoDiscord)));
    TelegramAdapter::new(
        ingress,
        "4242",
        "-100",
        Arc::new(TelegramChatState::new("Team", "qa_bot")),
        Arc::new(|_| {}),
    )
}

fn target() -> MessageTarget {
    MessageTarget {
        platform_channel_id: "-100".into(),
        reply_thread_id: None,
    }
}

/// The text a reader sees: HTML tags dropped and the entities Telegram's parser turns back into characters.
fn visible(text: &str, html: bool) -> String {
    if !html {
        return text.to_string();
    }
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_429_over_http_waits_retry_after_and_gives_up_after_three_retries() {
    let sends = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&sends);
    let mock = AsyncMock::start(handler(move |request| {
        let count = Arc::clone(&count);
        async move {
            if method_of(&request).as_deref() != Some("sendMessage") {
                return fail(404, "Not Found");
            }
            let n = count.fetch_add(1, Ordering::SeqCst);
            let text = request.json()["text"].as_str().unwrap_or("").to_string();
            if text.contains("always") || n == 0 {
                return Some(Reply::json(
                    429,
                    json!({"ok": false, "error_code": 429, "description": "Too Many Requests: retry after 1", "parameters": {"retry_after": 1}}),
                ));
            }
            ok(json!({"message_id": 10 + n}))
        }
    }))
    .await;
    let adapter = adapter(&mock.origin);

    let started = Instant::now();
    let id = adapter.post(&target(), &MessageBody::text("once")).await.unwrap();
    assert_eq!(id, "11", "the second try went through");
    assert!(started.elapsed() >= Duration::from_millis(950), "waited retry_after");

    let before = sends.load(Ordering::SeqCst);
    let started = Instant::now();
    let error = adapter
        .post(&target(), &MessageBody::text("always"))
        .await
        .unwrap_err();
    assert!(
        matches!(error, AdapterError::Telegram { error_code: 429, retry_after: Some(1), .. }),
        "{error:?}"
    );
    assert_eq!(sends.load(Ordering::SeqCst) - before, 4, "one call and three retries");
    assert!(started.elapsed() >= Duration::from_millis(2_900), "three waits of 1 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_answers_are_split_under_the_message_limit_and_keep_their_order() {
    let sent: Arc<Mutex<Vec<Value>>> = Arc::default();
    let log = Arc::clone(&sent);
    let mock = AsyncMock::start(handler(move |request| {
        let log = Arc::clone(&log);
        async move {
            match method_of(&request).as_deref() {
                Some("sendMessage") => {
                    let mut list = log.lock().unwrap();
                    list.push(request.json());
                    ok(json!({"message_id": list.len()}))
                }
                _ => fail(404, "Not Found"),
            }
        }
    }))
    .await;
    let adapter = adapter(&mock.origin);
    // 600 numbered words with emoji, CJK and characters that HTML escapes: well over 3 messages.
    let words: Vec<String> = (0..600)
        .map(|i| format!("w{i:04}-\u{1F600}\u{65E5}<&>"))
        .collect();
    let markdown = words.chunks(10).map(|line| line.join(" ")).collect::<Vec<_>>().join("\n");
    let first = adapter.post_answer(&target(), &markdown, None).await.unwrap();
    assert_eq!(first, "1");
    let sent = sent.lock().unwrap().clone();
    assert!(sent.len() >= 3, "split into {} messages", sent.len());
    let mut seen = String::new();
    for message in &sent {
        let html = message["parse_mode"] == "HTML";
        let text = visible(message["text"].as_str().unwrap(), html);
        let units = text.encode_utf16().count();
        assert!(units <= 4_096, "a message of {units} UTF-16 units is over Telegram's limit");
        seen.push_str(&text);
        seen.push('\n');
    }
    let mut last = 0usize;
    for word in &words {
        let at = seen[last..]
            .find(word.as_str())
            .unwrap_or_else(|| panic!("{word} is missing or out of order"));
        last += at + word.len();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_edits_the_status_post_in_place_or_replaces_it_when_it_pings() {
    let mock = AsyncMock::start(handler(|request| async move {
        match method_of(&request).as_deref() {
            Some("sendMessage") => ok(json!({"message_id": 900})),
            Some("editMessageText" | "deleteMessage") => ok(json!(true)),
            _ => fail(404, "Not Found"),
        }
    }))
    .await;
    let adapter = adapter(&mock.origin);
    let id = adapter
        .post_answer(&target(), "the **answer**", Some("77"))
        .await
        .unwrap();
    assert_eq!(id, "77");
    let edit = &mock.paths_ending("/editMessageText")[0].json();
    assert_eq!(edit["message_id"], 77);
    assert_eq!(edit["text"], "the <b>answer</b>");
    assert!(mock.paths_ending("/sendMessage").is_empty());

    // a ping in the first part needs a new message (an edit does not notify), and the old post goes away
    let id = adapter
        .post_answer(&target(), "@alice the answer", Some("78"))
        .await
        .unwrap();
    assert_eq!(id, "900");
    assert_eq!(mock.paths_ending("/deleteMessage")[0].json()["message_id"], 78);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_too_large_missing_or_empty_are_refused_without_leftovers() {
    let mock = AsyncMock::start(handler(|request| async move {
        if request.path.starts_with(&format!("/file/bot{TOKEN}/")) {
            return Some(Reply::bytes(404, b"gone"));
        }
        match method_of(&request).as_deref() {
            Some("getFile") => {
                let big = request.json()["file_id"] == "BIG";
                ok(json!({"file_id": "F", "file_size": if big { 5_000 } else { 10 }, "file_path": "docs/x.bin"}))
            }
            Some("sendDocument") => ok(json!({"message_id": 5})),
            _ => fail(404, "Not Found"),
        }
    }))
    .await;
    let adapter = adapter(&mock.origin);
    let dir = tempfile::tempdir().unwrap();
    let file = |id: &str| InboundFile {
        id: id.into(),
        name: "x.bin".into(),
        mime_type: "application/octet-stream".into(),
        size: 10,
        url: id.into(),
        path: None,
    };

    let destination = dir.path().join("big.bin");
    let error = adapter.download(&file("BIG"), &destination, 1_000).await.unwrap_err();
    assert!(error.to_string().contains("file_too_large"), "{error}");
    assert!(
        !mock.requests().iter().any(|r| r.path.starts_with("/file/")),
        "nothing was downloaded"
    );

    let destination = dir.path().join("gone.bin");
    let error = adapter.download(&file("GONE"), &destination, 1_000).await.unwrap_err();
    assert!(error.to_string().contains("http_404"), "{error}");
    assert!(!destination.exists(), "no partial file is left");

    // an empty file is skipped; a name with quotes and line breaks cannot break the multipart header
    let empty = dir.path().join("empty.txt");
    std::fs::write(&empty, b"").unwrap();
    let odd = dir.path().join("odd.txt");
    std::fs::write(&odd, b"body").unwrap();
    let result = adapter
        .upload(
            &target(),
            &[
                AnswerFile {
                    name: "empty.txt".into(),
                    path: empty.to_string_lossy().into_owned(),
                    mime_type: "text/plain".into(),
                },
                AnswerFile {
                    name: "a\"b\r\nContent-Type: text/html\r\n\r\nx.txt".into(),
                    path: odd.to_string_lossy().into_owned(),
                    mime_type: "text/plain".into(),
                },
            ],
        )
        .await
        .unwrap();
    assert_eq!(result.skipped, vec!["empty.txt".to_string()]);
    assert_eq!(result.first_id.as_deref(), Some("5"));
    let uploads = mock.paths_ending("/sendDocument");
    assert_eq!(uploads.len(), 1);
    let body = uploads[0].text();
    let disposition = body
        .lines()
        .find(|l| l.contains("filename="))
        .expect("a file part");
    assert!(
        disposition.contains("Content-Type: text/html") && !body.contains("\r\nContent-Type: text/html"),
        "the line breaks of the name stay inside the header line: {disposition}"
    );
}

fn driver(origin: &str, long_poll_seconds: u64) -> DirectDriver {
    DirectDriver::new(
        Platform::Telegram,
        DirectOrigins {
            telegram_api: origin.to_string(),
            ..DirectOrigins::default()
        },
        DirectClientOptions {
            retry_delay: Duration::from_millis(50),
            max_retry_delay: Duration::from_millis(300),
            telegram_long_poll_seconds: long_poll_seconds,
        },
        None,
    )
}

fn credentials(connection: &str, chat: &str) -> HashMap<String, String> {
    HashMap::from([
        ("connectionId".to_string(), connection.to_string()),
        ("botToken".to_string(), TOKEN.to_string()),
        ("chatId".to_string(), chat.to_string()),
        ("chatTitle".to_string(), "Team".to_string()),
        ("botUsername".to_string(), "qa_bot".to_string()),
    ])
}

fn identity(chat: &str) -> ConnectionIdentity {
    ConnectionIdentity {
        workspace_id: chat.into(),
        workspace_name: "Team".into(),
        bot_user_id: "4242".into(),
        app_id: "4242".into(),
        missing_scopes: Vec::new(),
    }
}

fn update(id: i64, chat: i64, text: &str) -> Value {
    json!({"update_id": id, "message": {"message_id": id, "date": 1_700_000_000,
        "chat": {"id": chat, "type": "supergroup", "title": "Team"}, "from": {"id": 5, "first_name": "Ann"},
        "text": format!("@qa_bot {text}"), "entities": [{"type": "mention", "offset": 0, "length": 7}]}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_at_start_then_online_connects_and_delivers() {
    let port = free_port();
    let origin = format!("http://127.0.0.1:{port}");
    let driver = driver(&origin, 0);
    let transport = driver
        .create_transport(&credentials("c1", "-100"), &identity("-100"))
        .unwrap();
    let sink = Arc::new(Sink::default());
    transport.start(sink.clone());
    assert!(
        wait_until(5, || sink.state_list().contains(&ConnectionState::Reconnecting)).await,
        "offline shows reconnecting: {:?}",
        sink.state_list()
    );
    assert!(!sink.state_list().contains(&ConnectionState::InvalidToken));

    let served = Arc::new(AtomicUsize::new(0));
    let first = Arc::clone(&served);
    let _mock = AsyncMock::start_on(
        port,
        handler(move |request| {
            let first = Arc::clone(&first);
            async move {
                match method_of(&request).as_deref() {
                    Some("getUpdates") if first.fetch_add(1, Ordering::SeqCst) == 0 => {
                        ok(json!([update(31, -100, "back online?")]))
                    }
                    Some("getUpdates") => ok(json!([])),
                    _ => ok(json!(true)),
                }
            }
        }),
    )
    .await;
    assert!(
        wait_until(5, || !sink.messages.lock().unwrap().is_empty()).await,
        "the message after the network came back: {:?}",
        sink.state_list()
    );
    assert_eq!(sink.messages.lock().unwrap()[0].text, "back online?");
    assert_eq!(sink.state_list().last(), Some(&ConnectionState::Connected));
    transport.stop().await;
}

/// A Bot API mock with Telegram's one-reader rule: a `getUpdates` that arrives while another one waits ends the
/// waiting one with 409 "Conflict: terminated by other getUpdates request".
fn one_reader_bot_api(conflicts: Arc<AtomicUsize>) -> qa_support::Handler {
    let generation = Arc::new(AtomicU64::new(0));
    handler(move |request| {
        let (generation, conflicts) = (Arc::clone(&generation), Arc::clone(&conflicts));
        async move {
            match method_of(&request).as_deref() {
                Some("getMe") => ok(json!({"id": 4242, "is_bot": true, "username": "qa_bot"})),
                Some("getWebhookInfo") => ok(json!({"url": ""})),
                Some("getUpdates") => {
                    let mine = generation.fetch_add(1, Ordering::SeqCst) + 1;
                    let wait = request.json()["timeout"].as_u64().unwrap_or(0);
                    let until = tokio::time::Instant::now() + Duration::from_secs(wait);
                    while tokio::time::Instant::now() < until {
                        if generation.load(Ordering::SeqCst) != mine {
                            conflicts.fetch_add(1, Ordering::SeqCst);
                            return fail(409, "Conflict: terminated by other getUpdates request; make sure that only one bot instance is running");
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    ok(json!([]))
                }
                _ => ok(json!(true)),
            }
        }
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "QA bug #3"]
async fn probing_a_bot_that_already_polls_does_not_break_its_connections() {
    let conflicts = Arc::new(AtomicUsize::new(0));
    let mock = AsyncMock::start(one_reader_bot_api(Arc::clone(&conflicts))).await;
    let driver = driver(&mock.origin, 2);
    let transport = driver
        .create_transport(&credentials("c1", "-100"), &identity("-100"))
        .unwrap();
    let sink = Arc::new(Sink::default());
    transport.start(sink.clone());
    assert!(wait_until(5, || sink.state_list().contains(&ConnectionState::Connected)).await);
    // let the long poll start waiting
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = sink.state_list().len();

    // the user opens the connect dialog again for a second chat of the same bot
    let tokens = DirectTokens {
        bot_token: TOKEN.into(),
        app_token: None,
    };
    let origins = DirectOrigins {
        telegram_api: mock.origin.clone(),
        ..DirectOrigins::default()
    };
    probe(Platform::Telegram, &tokens, None, &origins).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after: Vec<ConnectionState> = sink.state_list()[before..].to_vec();
    transport.stop().await;
    assert_eq!(
        conflicts.load(Ordering::SeqCst),
        0,
        "the probe's getUpdates ended the running long poll with 409; the connection then showed {after:?}"
    );
    assert!(
        !after.contains(&ConnectionState::Error),
        "a probe made the running connection show `error` (\"another program reads this bot\"): {after:?}"
    );
}
