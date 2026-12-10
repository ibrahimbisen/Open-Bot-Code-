//! The Discord adapter, REST client and gateway client against local mock servers.
mod common;

use codebot_messaging::discord::adapter::DiscordAdapter;
use codebot_messaging::discord::api::{DiscordApi, DiscordApiRequest, DiscordUploadFile};
use codebot_messaging::discord::gateway::{DiscordGateway, GatewayOptions};
use codebot_messaging::discord::rest::DiscordRest;
use codebot_messaging::types::*;
use codebot_messaging::ws::Message;
use common::{Mock, Reply, Request};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

fn target(channel: &str) -> MessageTarget {
    MessageTarget {
        platform_channel_id: channel.into(),
        reply_thread_id: Some("900".into()),
    }
}

fn adapter(mock: &Mock) -> (DiscordAdapter, Arc<DiscordRest>) {
    let rest = Arc::new(DiscordRest::new(&mock.origin, "tok", "77"));
    let api: Arc<dyn DiscordApi> = rest.clone();
    (
        DiscordAdapter::with_api(api, "1", "Guild", "77", Arc::new(|_| {})),
        rest,
    )
}

fn discord_server(request: &Request) -> Reply {
    let path = request.path.split('?').next().unwrap();
    match (request.method.as_str(), path) {
        ("GET", "/channels/100") => Reply::json(
            200,
            json!({"id": "100", "guild_id": "1", "name": "general"}),
        ),
        ("GET", "/channels/200") => {
            Reply::json(200, json!({"id": "200", "guild_id": "2", "name": "other"}))
        }
        ("POST", "/channels/100/messages") => Reply::json(200, json!({"id": "555"})),
        ("PATCH", "/channels/100/messages/555") => Reply::json(200, json!({"id": "555"})),
        ("DELETE", "/channels/100/messages/555") => Reply::bytes(204, b""),
        ("GET", "/channels/100/messages") => Reply::json(
            200,
            json!([
                {"id": "30", "author": {"id": "5", "username": "bob", "global_name": "Bob"}, "content": "later", "timestamp": "t3", "attachments": [], "embeds": []},
                {"id": "10", "author": {"id": "6", "username": "bot", "bot": true}, "content": "first", "timestamp": "t1",
                 "message_reference": {"message_id": "9"}, "attachments": [{"id": "1", "filename": "a.txt", "size": 3, "url": "https://cdn.discordapp.com/a.txt", "content_type": "text/plain"}], "embeds": []}
            ]),
        ),
        ("GET", "/guilds/1/members/5") => Reply::json(
            200,
            json!({"nick": "Bobby", "user": {"id": "5", "username": "bob"}}),
        ),
        ("GET", "/guilds/1/members/6") => Reply::json(404, json!({"code": 10007})),
        ("GET", "/users/6") => Reply::json(
            200,
            json!({"id": "6", "username": "gone", "global_name": "Gone"}),
        ),
        ("GET", "/guilds/1/channels") => Reply::json(
            200,
            json!([{"id": "100", "name": "general", "type": 0, "position": 1}, {"id": "101", "name": "voice", "type": 2, "position": 0}, {"id": "102", "name": "news", "type": 5, "position": 0}]),
        ),
        ("GET", "/guilds/1/threads/active") => Reply::json(
            200,
            json!({"threads": [{"id": "300", "name": "old"}, {"id": "400", "name": "new"}]}),
        ),
        ("GET", "/guilds/1/roles") => Reply::json(
            200,
            json!([{"id": "1", "name": "@everyone", "position": 0}, {"id": "11", "name": "Mods", "position": 2}, {"id": "12", "name": "Devs", "position": 1}]),
        ),
        ("PUT", p) if p.starts_with("/channels/100/messages/555/reactions/") => {
            Reply::bytes(204, b"")
        }
        ("DELETE", p) if p.starts_with("/channels/100/messages/555/reactions/") => {
            Reply::bytes(204, b"")
        }
        ("POST", "/webhooks/77/itok") => Reply::json(200, json!({"id": "1"})),
        ("POST", "/interactions/9/itok/callback") => Reply::bytes(204, b""),
        _ => Reply::json(404, json!({"message": "Unknown"})),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adapter_posts_edits_reacts_and_deletes_through_rest() {
    let mock = Mock::start(discord_server).await;
    let (adapter, _) = adapter(&mock);
    let target = target("100");
    let body = MessageBody {
        text: "hello <@5>".into(),
        buttons: Some(vec![MessageButton {
            action: ButtonAction::Accept,
            token: "t".into(),
            label: "Yes".into(),
            style: Some(ButtonStyle::Primary),
        }]),
        embeds: None,
    };
    assert_eq!(adapter.post(&target, &body).await.unwrap(), "555");
    adapter
        .edit(&target, "555", &MessageBody::text("edited"))
        .await
        .unwrap();
    adapter
        .react(&target, "555", StatusReaction::Received, true)
        .await
        .unwrap();
    adapter
        .react(&target, "555", StatusReaction::Received, false)
        .await
        .unwrap();
    let requests = mock.requests();
    let post = requests
        .iter()
        .find(|r| r.method == "POST" && r.path == "/channels/100/messages")
        .unwrap();
    assert_eq!(post.header("authorization"), Some("Bot tok"));
    let sent = post.json();
    assert_eq!(sent["content"], "hello <@5>");
    assert_eq!(sent["message_reference"]["message_id"], "900");
    assert_eq!(
        sent["components"][0]["components"][0]["custom_id"],
        "codebot:accept:t"
    );
    assert_eq!(sent["components"][0]["components"][0]["style"], 1);
    let edit = requests
        .iter()
        .find(|r| r.method == "PATCH")
        .unwrap()
        .json();
    assert_eq!(
        (edit["content"].as_str(), edit["components"].clone()),
        (Some("edited"), json!([]))
    );
    let reactions: Vec<_> = requests
        .iter()
        .filter(|r| r.path.contains("/reactions/"))
        .collect();
    assert_eq!(reactions.len(), 2);
    assert!(
        reactions[0].path.contains("%F0%9F%91%80")
            && reactions[0].method == "PUT"
            && reactions[1].method == "DELETE"
    );
    // the channel was checked once
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.path == "/channels/100")
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_channel_of_another_server_is_refused() {
    let mock = Mock::start(discord_server).await;
    let (adapter, _) = adapter(&mock);
    let error = adapter
        .post(&target("200"), &MessageBody::text("x"))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AdapterError::Discord { code, .. } if code == "forbidden"),
        "{error:?}"
    );
    assert!(
        mock.requests().iter().all(|r| r.method == "GET"),
        "nothing was posted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rate_limits_wait_and_retry() {
    let calls = Arc::new(Mutex::new(0));
    let seen = Arc::clone(&calls);
    let mock = Mock::start(move |request| {
        if request.method == "POST" {
            let mut n = seen.lock().unwrap();
            *n += 1;
            if *n == 1 {
                return Reply::json(429, json!({"retry_after": 0.05, "global": false}));
            }
            return Reply::json(200, json!({"id": "556"}));
        }
        discord_server(request)
    })
    .await;
    let (adapter, _) = adapter(&mock);
    assert_eq!(
        adapter
            .post(&target("100"), &MessageBody::text("x"))
            .await
            .unwrap(),
        "556"
    );
    assert_eq!(*calls.lock().unwrap(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answers_are_chunked_and_the_first_chunk_replaces_the_progress_message() {
    let mock = Mock::start(discord_server).await;
    let (adapter, _) = adapter(&mock);
    let long = format!("{}\n\n{}", "a".repeat(1900), "b".repeat(1900));
    let id = adapter
        .post_answer(&target("100"), &long, Some("555"))
        .await
        .unwrap();
    assert_eq!(id, "555");
    let requests = mock.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
    assert_eq!(requests.iter().filter(|r| r.method == "POST").count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn places_roles_names_and_history() {
    let mock = Mock::start(discord_server).await;
    let (adapter, _) = adapter(&mock);
    let places = adapter.places().await.unwrap();
    let names: Vec<_> = places
        .places
        .iter()
        .map(|p| (p.name.as_str(), p.kind))
        .collect();
    assert_eq!(
        names,
        vec![
            ("#news", PlaceKind::Channel),
            ("#general", PlaceKind::Channel),
            ("400", PlaceKind::Thread),
            ("300", PlaceKind::Thread)
        ]
        .into_iter()
        .map(|(n, k)| (
            if n == "400" {
                "new"
            } else if n == "300" {
                "old"
            } else {
                n
            },
            k
        ))
        .collect::<Vec<_>>()
    );
    assert!(places.note.is_none());
    let roles = adapter.roles().await.unwrap();
    assert_eq!(
        roles.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        vec!["Mods", "Devs"]
    );
    assert_eq!(adapter.author_name("5").await.unwrap(), "Bobby");
    assert_eq!(adapter.author_name("6").await.unwrap(), "Gone");
    assert_eq!(adapter.place_name("100").await.unwrap(), "#general");
    // a conversation chain: the user's message 900 is not in the page, so only the bot's reply 10 (to 9) is skipped
    let entries = adapter.history("100", "9", None, "950").await.unwrap();
    assert!(
        entries.is_empty() || entries.iter().all(|e| e.id != "30"),
        "{entries:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_replies_use_the_interaction_token_and_uploads_are_multipart() {
    let mock = Mock::start(discord_server).await;
    let (adapter, rest) = adapter(&mock);
    // no token known: nothing is sent
    assert!(
        adapter
            .post_private(&target("100"), "5", "hi", Some("9"))
            .await
            .is_err()
    );
    rest.remember_interaction("9", "itok");
    adapter
        .post_private(&target("100"), "5", "only you", Some("9"))
        .await
        .unwrap();
    let hook = mock
        .requests()
        .into_iter()
        .find(|r| r.path == "/webhooks/77/itok")
        .unwrap();
    assert_eq!(
        (hook.json()["content"].clone(), hook.json()["flags"].clone()),
        (json!("only you"), json!(64))
    );
    assert!(
        hook.header("authorization").is_none(),
        "the interaction token is the credential"
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.txt");
    std::fs::write(&path, b"file body").unwrap();
    let file = AnswerFile {
        path: path.to_string_lossy().into_owned(),
        name: "note.txt".into(),
        mime_type: "text/plain".into(),
    };
    let posted = adapter
        .post_file_with_text(&target("100"), "see file", &file)
        .await
        .unwrap();
    assert_eq!(posted.as_deref(), Some("555"));
    let upload = mock
        .requests()
        .into_iter()
        .rev()
        .find(|r| r.method == "POST" && r.path == "/channels/100/messages")
        .unwrap();
    let text = upload.text();
    assert!(
        upload
            .header("content-type")
            .unwrap()
            .starts_with("multipart/form-data")
    );
    assert!(
        text.contains("payload_json")
            && text.contains("see file")
            && text.contains("file body")
            && text.contains("note.txt"),
        "{text}"
    );
}

fn refused_as_invalid(result: AdapterResult<Value>, op: &str, what: &str) {
    match result {
        Err(AdapterError::Discord {
            op: failed, code, ..
        }) => {
            assert_eq!(
                (failed.as_str(), code.as_str()),
                (op, "invalid_request"),
                "{what}"
            )
        }
        other => panic!("{what}: {other:?}"),
    }
}

fn upload_file() -> Option<DiscordUploadFile> {
    Some(DiscordUploadFile {
        bytes: b"file body".to_vec(),
        mime_type: "text/plain".into(),
    })
}

/// The ids of every request are checked as the relay checks them (snowflakes: 1 to 20 ASCII digits), and so are
/// reactions, page sizes and file names, before any request: an id can never add a `/`, `..` or a query to the route
/// after the guild check of the channel. Every value that does go into a path is percent-encoded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn values_that_could_change_the_route_are_refused_before_any_request() {
    let mock = Mock::start(discord_server).await;
    let (_, rest) = adapter(&mock);
    let ok = || "100".to_string();
    let bad_ids = [
        "",
        "1/../../200",
        "9?x=",
        "9#f",
        "..",
        "-1",
        "1 2",
        "%39",
        "+9",
        "\u{0661}\u{0662}",
        "123456789012345678901",
    ];
    for bad in bad_ids {
        let b = || bad.to_string();
        let requests = [
            DiscordApiRequest::CreateMessage {
                guild_id: b(),
                channel_id: ok(),
                content: "x".into(),
                reply_to: None,
                buttons: vec![],
                embeds: None,
            },
            DiscordApiRequest::CreateMessage {
                guild_id: "1".into(),
                channel_id: b(),
                content: "x".into(),
                reply_to: None,
                buttons: vec![],
                embeds: None,
            },
            DiscordApiRequest::CreateMessage {
                guild_id: "1".into(),
                channel_id: ok(),
                content: "x".into(),
                reply_to: Some(b()),
                buttons: vec![],
                embeds: None,
            },
            DiscordApiRequest::EditMessage {
                guild_id: "1".into(),
                channel_id: ok(),
                message_id: b(),
                content: "x".into(),
                buttons: vec![],
            },
            DiscordApiRequest::DeleteMessage {
                guild_id: "1".into(),
                channel_id: ok(),
                message_id: b(),
            },
            DiscordApiRequest::React {
                guild_id: "1".into(),
                channel_id: ok(),
                message_id: b(),
                emoji: "\u{1F44D}".into(),
                on: true,
            },
            DiscordApiRequest::React {
                guild_id: "1".into(),
                channel_id: ok(),
                message_id: b(),
                emoji: "\u{1F44D}".into(),
                on: false,
            },
            DiscordApiRequest::ListMessages {
                guild_id: "1".into(),
                channel_id: ok(),
                after: b(),
                limit: 100,
            },
            DiscordApiRequest::Member {
                guild_id: "1".into(),
                user_id: b(),
            },
            DiscordApiRequest::Channel {
                guild_id: "1".into(),
                channel_id: b(),
            },
            DiscordApiRequest::ListChannels { guild_id: b() },
            DiscordApiRequest::ListRoles { guild_id: b() },
            DiscordApiRequest::InteractionReply {
                guild_id: "1".into(),
                interaction_id: b(),
                content: "x".into(),
            },
            DiscordApiRequest::Upload {
                guild_id: "1".into(),
                channel_id: b(),
                reply_to: None,
                filename: "a.txt".into(),
                content: None,
            },
            DiscordApiRequest::Upload {
                guild_id: "1".into(),
                channel_id: ok(),
                reply_to: Some(b()),
                filename: "a.txt".into(),
                content: None,
            },
        ];
        for request in requests {
            let op = request.op();
            let file = matches!(request, DiscordApiRequest::Upload { .. })
                .then(upload_file)
                .flatten();
            refused_as_invalid(
                rest.call(request, file).await,
                op,
                &format!("{op} with {bad:?}"),
            );
        }
    }
    let react = |emoji: &str| DiscordApiRequest::React {
        guild_id: "1".into(),
        channel_id: ok(),
        message_id: "555".into(),
        emoji: emoji.into(),
        on: true,
    };
    let list = |limit: usize| DiscordApiRequest::ListMessages {
        guild_id: "1".into(),
        channel_id: ok(),
        after: "0".into(),
        limit,
    };
    let upload = |name: &str| DiscordApiRequest::Upload {
        guild_id: "1".into(),
        channel_id: ok(),
        reply_to: None,
        filename: name.into(),
        content: None,
    };
    // the relay's rules: a reaction of 1 to 64 UTF-16 units, a page of 1 to 100, a file name of 1 to 200 characters
    // without `/`, `\` or a control character; `.` and `..` would be dot segments of the route
    let long_emoji = "\u{1F600}".repeat(33);
    for emoji in ["", ".", "..", &"x".repeat(65), &long_emoji] {
        refused_as_invalid(
            rest.call(react(emoji), None).await,
            "react",
            &format!("emoji {emoji:?}"),
        );
    }
    for limit in [0, 101] {
        refused_as_invalid(
            rest.call(list(limit), None).await,
            "listMessages",
            &format!("limit {limit}"),
        );
    }
    let long_name = "n".repeat(201);
    for name in [
        "",
        "a/b.txt",
        "a\\b.txt",
        "a\u{7}b.txt",
        "a\nb.txt",
        &long_name,
    ] {
        refused_as_invalid(
            rest.call(upload(name), upload_file()).await,
            "upload",
            &format!("file name {name:?}"),
        );
    }
    // a button click: the interaction id is a snowflake, the token is not empty and no dot segment
    for (id, token) in [
        ("9/../1", "itok"),
        ("x", "itok"),
        ("9", ""),
        ("9", ".."),
        ("9", "."),
    ] {
        match rest.acknowledge(id, token).await {
            Err(AdapterError::Discord { op, code, .. }) => {
                assert_eq!(
                    (op.as_str(), code.as_str()),
                    ("interactionAck", "invalid_request")
                )
            }
            other => panic!("ack {id:?} {token:?}: {other:?}"),
        }
    }
    rest.remember_interaction("8", "..");
    refused_as_invalid(
        rest.call(
            DiscordApiRequest::InteractionReply {
                guild_id: "1".into(),
                interaction_id: "8".into(),
                content: "x".into(),
            },
            None,
        )
        .await,
        "interactionReply",
        "a stored token that is a dot segment",
    );
    let unchecked = DiscordRest::new(&mock.origin, "tok", "");
    unchecked.remember_interaction("9", "itok");
    refused_as_invalid(
        unchecked
            .call(
                DiscordApiRequest::InteractionReply {
                    guild_id: "1".into(),
                    interaction_id: "9".into(),
                    content: "x".into(),
                },
                None,
            )
            .await,
        "interactionReply",
        "an application id that is no snowflake",
    );
    assert!(mock.requests().is_empty(), "{:#?}", mock.requests());

    // the largest values the relay takes go through, and every path segment is percent-encoded
    let widest = "\u{1F600}".repeat(32);
    rest.call(react(&widest), None).await.unwrap();
    rest.call(react("a/b?c"), None).await.unwrap();
    rest.call(upload(&"n".repeat(200)), upload_file())
        .await
        .unwrap();
    rest.call(upload("\u{540D}\u{524D}.txt"), upload_file())
        .await
        .unwrap();
    rest.call(list(1), None).await.unwrap();
    let _ = rest.acknowledge("9", "a/b?c#d").await;
    rest.remember_interaction("7", "t/k");
    let _ = rest
        .call(
            DiscordApiRequest::InteractionReply {
                guild_id: "1".into(),
                interaction_id: "7".into(),
                content: "x".into(),
            },
            None,
        )
        .await;
    let paths: Vec<String> = mock
        .requests()
        .into_iter()
        .filter(|r| r.method != "GET")
        .map(|r| format!("{} {}", r.method, r.path))
        .collect();
    let encoded_widest: String = widest.bytes().map(|b| format!("%{b:02X}")).collect();
    assert_eq!(
        paths,
        vec![
            format!("PUT /channels/100/messages/555/reactions/{encoded_widest}/@me"),
            "PUT /channels/100/messages/555/reactions/a%2Fb%3Fc/@me".to_string(),
            "POST /channels/100/messages".to_string(),
            "POST /channels/100/messages".to_string(),
            "POST /interactions/9/a%2Fb%3Fc%23d/callback".to_string(),
            "POST /webhooks/77/t%2Fk".to_string(),
        ]
    );
}

#[derive(Default)]
struct Recorder {
    deliveries: Mutex<Vec<IngressDelivery>>,
}

#[async_trait::async_trait]
impl MessagingTransport for Recorder {
    fn start(&self, _sink: Arc<dyn TransportSink>) {}
    async fn stop(&self) {}
    async fn deliver(&self, delivery: IngressDelivery) -> IngressAnswer {
        self.deliveries.lock().unwrap().push(delivery);
        IngressAnswer::OK
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_gateway_identifies_heartbeats_and_delivers_mentions_and_clicks() {
    let rest_mock = Mock::start(discord_server).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let frames: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = Arc::clone(&frames);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket
            .send(Message::text(
                json!({"op": 10, "d": {"heartbeat_interval": 40}}).to_string(),
            ))
            .await
            .unwrap();
        let mut sent_events = false;
        while let Some(Ok(frame)) = socket.next().await {
            let Message::Text(text) = frame else { continue };
            let value: Value = serde_json::from_str(text.as_str()).unwrap();
            let op = value["op"].as_u64();
            seen.lock().unwrap().push(value);
            if op == Some(2) && !sent_events {
                sent_events = true;
                let events = [
                    json!({"op": 0, "s": 1, "t": "READY", "d": {"session_id": "s1", "resume_gateway_url": "ws://unused", "user": {"id": "77"}}}),
                    // a mention in the linked guild: delivered
                    json!({"op": 0, "s": 2, "t": "MESSAGE_CREATE", "d": {"id": "31", "channel_id": "100", "guild_id": "1", "type": 0, "content": "<@77> hi",
                        "timestamp": "t", "author": {"id": "5", "username": "bob"}, "member": {"roles": []}, "mentions": [{"id": "77"}], "attachments": []}}),
                    // no mention: dropped
                    json!({"op": 0, "s": 3, "t": "MESSAGE_CREATE", "d": {"id": "32", "channel_id": "100", "guild_id": "1", "type": 0, "content": "chatter",
                        "timestamp": "t", "author": {"id": "5", "username": "bob"}, "mentions": [], "attachments": []}}),
                    // another guild: dropped
                    json!({"op": 0, "s": 4, "t": "MESSAGE_CREATE", "d": {"id": "33", "channel_id": "100", "guild_id": "2", "type": 0, "content": "<@77>",
                        "timestamp": "t", "author": {"id": "5", "username": "bob"}, "mentions": [{"id": "77"}], "attachments": []}}),
                    json!({"op": 0, "s": 5, "t": "INTERACTION_CREATE", "d": {"id": "9", "type": 3, "guild_id": "1", "channel_id": "100", "token": "itok",
                        "member": {"user": {"id": "5"}}, "data": {"custom_id": "codebot:stop:tok"}, "message": {"id": "555"}}}),
                ];
                for event in events {
                    socket.send(Message::text(event.to_string())).await.unwrap();
                }
            }
        }
    });
    let rest = Arc::new(DiscordRest::new(&rest_mock.origin, "tok", "77"));
    let recorder = Arc::new(Recorder::default());
    let states: Arc<Mutex<Vec<IngressState>>> = Arc::default();
    let log = Arc::clone(&states);
    let gateway = DiscordGateway::new(
        "tok",
        "1",
        rest,
        recorder.clone(),
        Arc::new(move |s| log.lock().unwrap().push(s)),
        GatewayOptions {
            url,
            retry_delay: Duration::from_millis(50),
            ..Default::default()
        },
    );
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let run = tokio::spawn(async move { gateway.run(cancel).await });
    for _ in 0..100 {
        if recorder.deliveries.lock().unwrap().len() >= 2
            && frames.lock().unwrap().iter().any(|f| f["op"] == 1)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.cancel();
    tokio::time::timeout(Duration::from_secs(5), run)
        .await
        .unwrap()
        .unwrap();
    server.abort();

    let frames = frames.lock().unwrap().clone();
    let identify = frames.iter().find(|f| f["op"] == 2).expect("identify");
    assert_eq!(identify["d"]["token"], "tok");
    assert_eq!(identify["d"]["intents"], 513);
    assert!(frames.iter().any(|f| f["op"] == 1), "a heartbeat was sent");
    let deliveries = recorder.deliveries.lock().unwrap().clone();
    assert_eq!(deliveries.len(), 2, "{deliveries:?}");
    let IngressDelivery::Discord(codebot_messaging::discord::api::DiscordDelivery::Message {
        message,
    }) = &deliveries[0]
    else {
        panic!("message first")
    };
    assert_eq!(
        (message.id.as_str(), message.content.as_str()),
        ("31", "<@77> hi")
    );
    assert!(
        matches!(&deliveries[1], IngressDelivery::Discord(codebot_messaging::discord::api::DiscordDelivery::Interaction { interaction }) if interaction.custom_id == "codebot:stop:tok")
    );
    // the click was acknowledged and its token kept for a private reply
    assert!(
        rest_mock
            .requests()
            .iter()
            .any(|r| r.path == "/interactions/9/itok/callback" && r.json()["type"] == 6)
    );
    let states = states.lock().unwrap().clone();
    assert!(states.contains(&IngressState::Connecting) && states.contains(&IngressState::Online));
}
