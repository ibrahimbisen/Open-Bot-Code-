//! QA-MSG: relay mode and direct mode must look the same to the rest of the app.
//!
//! - Telegram: the same adapter calls go to the relay as `(method, params)` and, in direct mode, to the Bot API.
//!   Every JSON body the Bot API mock gets must equal the params the relay would have got; a document upload must
//!   carry the same fields as multipart form fields.
//! - Discord: what the direct gateway makes of a raw `MESSAGE_CREATE` / `INTERACTION_CREATE` must pass the relay
//!   contract's decoder unchanged (the transport reads relay deliveries with it).
//! - Slack: an event from Socket Mode and the same event from the relay's HTTP delivery give the same message,
//!   and Slack's redelivery of an event (a lost acknowledgement) is not answered twice.
mod qa_support;

use async_trait::async_trait;
use codebot_messaging::discord::api::{DiscordApi, DiscordApiRequest, DiscordDelivery, DiscordUploadFile, decode_discord_delivery};
use codebot_messaging::discord::normalize::{inbound_interaction, inbound_message};
use codebot_messaging::ingress::{Ingress, LocalIngress};
use codebot_messaging::slack::transport::SlackEventsTransport;
use codebot_messaging::telegram::adapter::TelegramAdapter;
use codebot_messaging::telegram::bot_api::BotApiGateway;
use codebot_messaging::telegram::chats::TelegramChatState;
use codebot_messaging::telegram::gateway::{TelegramCallResult, TelegramGateway};
use codebot_messaging::types::*;
use qa_support::{AsyncMock, Reply, Sink, handler};
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "4242:AAqaTelegramTokenForTestsOnly_0123456789";

struct NoDiscord;

#[async_trait]
impl DiscordApi for NoDiscord {
    async fn call(&self, _: DiscordApiRequest, _: Option<DiscordUploadFile>) -> AdapterResult<Value> {
        Err(AdapterError::other("no discord"))
    }
}

/// The relay side: keeps `(method, params)` and answers like the relay does.
#[derive(Default)]
struct RelayLog {
    calls: Mutex<Vec<(String, Value)>>,
    uploads: Mutex<Vec<(String, Vec<u8>)>>,
    next: AtomicI64,
}

#[async_trait]
impl TelegramGateway for RelayLog {
    fn available(&self) -> bool {
        true
    }
    async fn call(&self, _bot: &str, method: &str, params: Value) -> AdapterResult<TelegramCallResult> {
        self.calls.lock().unwrap().push((method.to_string(), params));
        let id = 500 + self.next.fetch_add(1, Ordering::SeqCst);
        Ok(match method {
            "sendMessage" => TelegramCallResult { message_id: Some(id), ..Default::default() },
            "sendDocument" => TelegramCallResult { upload_token: Some("u1".into()), ..Default::default() },
            _ => TelegramCallResult::default(),
        })
    }
    async fn download(&self, _: &str, _: &Path, _: u64) -> AdapterResult<()> {
        Ok(())
    }
    async fn upload(&self, token: &str, path: &Path) -> AdapterResult<i64> {
        self.uploads
            .lock()
            .unwrap()
            .push((token.to_string(), std::fs::read(path).unwrap()));
        Ok(700)
    }
}

fn adapter_over(gateway: Arc<dyn TelegramGateway>) -> TelegramAdapter {
    let ingress: Arc<dyn Ingress> = Arc::new(LocalIngress::new(gateway, Arc::new(NoDiscord)));
    TelegramAdapter::new(
        ingress,
        "4242",
        "-100",
        Arc::new(TelegramChatState::new("Team", "qa_bot")),
        Arc::new(|_| {}),
    )
}

/// The same sequence of adapter calls, run in either mode.
async fn script(adapter: &TelegramAdapter, file: &Path) {
    let in_topic = MessageTarget {
        platform_channel_id: "-100".into(),
        reply_thread_id: Some("7:42".into()),
    };
    let plain = MessageTarget {
        platform_channel_id: "-100".into(),
        reply_thread_id: None,
    };
    let body = MessageBody {
        text: "**Approve?** <script> & \"quotes\"".into(),
        buttons: Some(vec![
            MessageButton { action: ButtonAction::Accept, token: "t1".into(), label: "Yes".into(), style: None },
            MessageButton { action: ButtonAction::Stop, token: "t2".into(), label: "Stop".into(), style: None },
        ]),
        embeds: None,
    };
    adapter.post(&in_topic, &body).await.unwrap();
    adapter.edit(&plain, "501", &MessageBody::text("edited _text_")).await.unwrap();
    adapter.react(&plain, "501", StatusReaction::Done, true).await.unwrap();
    adapter.react(&plain, "501", StatusReaction::Done, false).await.unwrap();
    adapter.add_emoji(&plain, "501", "\u{1F525}").await.unwrap();
    adapter.remove(&plain, "501").await.unwrap();
    let long: String = (0..900).map(|i| format!("word{i} ")).collect();
    adapter.post_answer(&in_topic, &long, None).await.unwrap();
    adapter
        .upload(
            &in_topic,
            &[AnswerFile {
                name: "report \"final\".txt".into(),
                path: file.to_string_lossy().into_owned(),
                mime_type: "text/plain".into(),
            }],
        )
        .await
        .unwrap();
}

/// The fields of a multipart body, and its file part (file name and bytes).
type MultipartFields = (Map<String, Value>, Option<(String, Vec<u8>)>);

/// A multipart body as `name -> value`, plus the file part's file name and bytes.
fn multipart_fields(body: &[u8], content_type: &str) -> MultipartFields {
    let boundary = content_type.split("boundary=").nth(1).unwrap().to_string();
    let text = String::from_utf8_lossy(body).into_owned();
    let mut fields = Map::new();
    let mut file = None;
    for part in text.split(&format!("--{boundary}")) {
        let Some((head, value)) = part.split_once("\r\n\r\n") else { continue };
        let value = value.strip_suffix("\r\n").unwrap_or(value);
        let name = head.split("name=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("");
        if let Some(rest) = head.split("filename=\"").nth(1) {
            let filename = rest.rsplit_once('"').map(|(n, _)| n).unwrap_or(rest);
            file = Some((filename.replace("\\\"", "\""), value.as_bytes().to_vec()));
        } else {
            fields.insert(name.to_string(), Value::String(value.to_string()));
        }
    }
    (fields, file)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn telegram_direct_sends_exactly_what_the_relay_would_have_sent() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.txt");
    std::fs::write(&file, b"report body").unwrap();

    let relay = Arc::new(RelayLog::default());
    script(&adapter_over(relay.clone()), &file).await;

    let next = Arc::new(AtomicI64::new(0));
    let mock = AsyncMock::start(handler(move |_request| {
        let next = Arc::clone(&next);
        async move {
            let id = 500 + next.fetch_add(1, Ordering::SeqCst);
            Some(Reply::json(200, json!({"ok": true, "result": {"message_id": id}})))
        }
    }))
    .await;
    script(&adapter_over(Arc::new(BotApiGateway::new(&mock.origin, TOKEN))), &file).await;

    let relayed = relay.calls.lock().unwrap().clone();
    let direct = mock.requests();
    assert_eq!(relayed.len(), direct.len(), "the same number of Bot API calls");
    for ((method, params), request) in relayed.iter().zip(&direct) {
        assert_eq!(request.path, format!("/bot{TOKEN}/{method}"));
        assert_eq!(request.method, "POST");
        if method == "sendDocument" {
            // relay: the params, then the file by ticket; direct: one multipart request with both
            let (fields, part) = multipart_fields(&request.body, request.header("content-type").unwrap());
            let mut expected = params.as_object().unwrap().clone();
            let name = expected.remove("file_name").unwrap();
            for (key, value) in expected.iter_mut() {
                if !value.is_string() {
                    *value = Value::String(value.to_string());
                }
                assert_eq!(fields.get(key), Some(&*value), "field {key}");
            }
            assert_eq!(fields.len(), expected.len(), "{fields:?}");
            let (filename, bytes) = part.expect("a file part");
            assert_eq!(filename, name.as_str().unwrap());
            assert_eq!(bytes, relay.uploads.lock().unwrap()[0].1);
            continue;
        }
        assert_eq!(&request.json(), params, "{method}");
    }
}

fn raw_message(extra: Value) -> Value {
    let mut base = json!({
        "id": "1100", "type": 0, "channel_id": "100", "guild_id": "1", "content": "<@9> hello",
        "timestamp": "2026-12-09T10:00:00.000000+00:00",
        "author": {"id": "5", "username": "ann", "global_name": "Ann"},
        "member": {"nick": "Annie", "roles": ["11", "12"]},
        "mentions": [{"id": "9"}], "attachments": [], "embeds": []
    });
    base.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    base
}

#[test]
fn discord_gateway_events_pass_the_relay_contract_unchanged() {
    let events = [
        raw_message(json!({})),
        raw_message(json!({"type": 19, "message_reference": {"message_id": "1000", "type": 0},
            "referenced_message": {"id": "1000", "content": "earlier answer", "author": {"id": "9", "username": "qa", "bot": true},
                "message_reference": {"message_id": "900"}, "embeds": [{"title": "T", "description": "D"}]}})),
        raw_message(json!({"attachments": [{"id": "77", "filename": "a b.png", "size": 1234, "url": "https://cdn.discordapp.com/attachments/1/77/a_b.png", "content_type": "image/png"}]})),
        raw_message(json!({"member": null, "author": {"id": "6", "username": "bob"}})),
        raw_message(json!({"content": "\u{1F600}".repeat(1_500)})),
        raw_message(json!({"content": ""})),
    ];
    let mut checked = 0;
    for event in &events {
        let Some(message) = inbound_message(event) else {
            panic!("the gateway dropped {event}");
        };
        let delivery = DiscordDelivery::Message { message };
        let wire = serde_json::to_value(&delivery).unwrap();
        assert_eq!(
            decode_discord_delivery(&wire).ok(),
            Some(delivery),
            "the relay decoder reads the direct delivery {wire}"
        );
        checked += 1;
    }
    let click = json!({"id": "3000", "type": 3, "channel_id": "100", "guild_id": "1", "token": "itok",
        "member": {"user": {"id": "5"}}, "data": {"custom_id": "codebot:accept:tok"},
        "message": {"id": "2000", "message_reference": {"message_id": "1990"}}});
    let interaction = inbound_interaction(&click).expect("a click");
    let delivery = DiscordDelivery::Interaction { interaction };
    let wire = serde_json::to_value(&delivery).unwrap();
    assert_eq!(decode_discord_delivery(&wire).ok(), Some(delivery));
    assert_eq!(checked, events.len());
}

fn slack_transport() -> (SlackEventsTransport, Arc<Sink>) {
    let ingress: Arc<dyn Ingress> = Arc::new(LocalIngress::new(
        Arc::new(RelayLog::default()),
        Arc::new(NoDiscord),
    ));
    let transport = SlackEventsTransport::new(
        ConnectionIdentity {
            workspace_id: "T1".into(),
            workspace_name: "Acme".into(),
            bot_user_id: "UBOT".into(),
            app_id: "A1".into(),
            missing_scopes: Vec::new(),
        },
        ingress,
    );
    let sink = Arc::new(Sink::default());
    transport.start(sink.clone());
    (transport, sink)
}

#[tokio::test]
async fn slack_socket_mode_and_relay_deliveries_give_the_same_message_once() {
    let event = json!({"type": "event_callback", "team_id": "T1", "api_app_id": "A1", "event_id": "Ev9",
        "event": {"type": "app_mention", "channel": "C1", "ts": "5.5", "user": "U1", "text": "<@UBOT> hello"}});
    // the relay forwards Slack's HTTP body as it came (pretty-printed here); Socket Mode re-serializes the payload
    let relay_body = serde_json::to_vec_pretty(&event).unwrap();
    let envelope = json!({"type": "events_api", "envelope_id": "e1", "retry_attempt": 0, "payload": event});
    let socket_body = envelope["payload"].to_string().into_bytes();

    let (relay, relay_sink) = slack_transport();
    relay
        .deliver(IngressDelivery::Slack { kind: SlackDeliveryKind::Events, retry_num: None, body: relay_body })
        .await;
    let (direct, direct_sink) = slack_transport();
    direct
        .deliver(IngressDelivery::Slack { kind: SlackDeliveryKind::Events, retry_num: Some(0), body: socket_body.clone() })
        .await;
    let a = relay_sink.messages.lock().unwrap().clone();
    let b = direct_sink.messages.lock().unwrap().clone();
    assert_eq!(a.len(), 1);
    assert_eq!(a, b);

    // Slack sends the event again when the acknowledgement was lost (retry_attempt 1, maybe on a new socket)
    direct
        .deliver(IngressDelivery::Slack { kind: SlackDeliveryKind::Events, retry_num: Some(1), body: socket_body })
        .await;
    assert_eq!(direct_sink.messages.lock().unwrap().len(), 1, "answered once");

    // a button click: the Socket Mode form body equals the relay's
    let click = json!({"type": "block_actions", "api_app_id": "A1", "team": {"id": "T1"}, "user": {"id": "U1"},
        "channel": {"id": "C1"}, "message": {"ts": "6.6", "thread_ts": "5.5"}, "container": {"message_ts": "6.6"},
        "actions": [{"action_id": "codebot_stop", "value": "tok"}]});
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("payload", &click.to_string())
        .finish();
    for transport in [&relay, &direct] {
        transport
            .deliver(IngressDelivery::Slack { kind: SlackDeliveryKind::Interactivity, retry_num: None, body: form.clone().into_bytes() })
            .await;
    }
    assert_eq!(
        relay_sink.actions.lock().unwrap().clone(),
        direct_sink.actions.lock().unwrap().clone()
    );
}
