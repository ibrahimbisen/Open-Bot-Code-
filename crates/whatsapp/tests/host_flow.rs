//! The `whatsapp:*` host (the Rust connector of the app, behind CODEBOT_RUST_WHATSAPP) against the local mock
//! server: the calls, replies, errors and events that the TypeScript proxies (`src/main/rust-bridge/whatsapp-*.ts`)
//! rely on. No WhatsApp server is involved.
mod support;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use codebot_bridge::protocol::{code, RpcError};
use codebot_messaging::host::{HostEvent, UNKNOWN_HANDLE};
use codebot_whatsapp::app::runtime::RuntimeOptions;
use codebot_whatsapp::binary::Node;
use codebot_whatsapp::host::{OptionsFactory, WhatsAppHost, CONN_EVENT, HOST_EVENT, WHATSAPP_FAILED};
use codebot_whatsapp::session::Timings;
use codebot_whatsapp::store::{new_store_key, system_clock};
use codebot_whatsapp::ws::WsDialer;
use serde_json::{json, Value};
use support::{
    link, log_in, scan, serve_post, show_qr, text_for, FakeDevice, Linked, MockServer, CONTACT, ME, ME_LID, OTHER,
    OTHER_LID, OWN_LID_USER, WAIT,
};
use tokio::sync::mpsc;

const GROUP: &str = "120363000000000001@g.us";

fn host(server: &MockServer) -> (Arc<WhatsAppHost>, mpsc::Receiver<HostEvent>) {
    let (events, receiver) = mpsc::channel(1024);
    let address = server.address.clone();
    let cert_root = server.root.public;
    let options: OptionsFactory = Arc::new(move |root| RuntimeOptions {
        root,
        dialer: Arc::new(WsDialer::local(address.clone())),
        media: Default::default(),
        timings: Timings {
            backoff_scale: 0.01,
            chat_pacing: Duration::from_millis(1),
            ack_wait: Duration::from_secs(5),
            ..Timings::default()
        },
        cert_root,
        fetch_version: None,
        clock: system_clock(),
    });
    (Arc::new(WhatsAppHost::new(events, None, options)), receiver)
}

/// The events of the host, waited for in any order: the transport's and the mirror's come from different tasks.
struct Events {
    receiver: mpsc::UnboundedReceiver<HostEvent>,
    unread: Vec<HostEvent>,
}

impl Events {
    /// The first unread event that matches (the others stay unread).
    async fn next(&mut self, what: &str, matches: impl Fn(&HostEvent) -> bool) -> HostEvent {
        if let Some(at) = self.unread.iter().position(&matches) {
            return self.unread.remove(at);
        }
        loop {
            let event = tokio::time::timeout(WAIT, self.receiver.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {what}; unread: {:?}", self.unread))
                .unwrap_or_else(|| panic!("the events ended before {what}"));
            if matches(&event) {
                return event;
            }
            self.unread.push(event);
        }
    }
}

/// Answers the asks as the TypeScript `WhatsAppConnect` would (`rules` with these rules, `pairing` with nothing)
/// and passes every event on.
fn answer_asks(host: &Arc<WhatsAppHost>, mut events: mpsc::Receiver<HostEvent>, rules: Value) -> Events {
    let (seen, receiver) = mpsc::unbounded_channel();
    let host = Arc::clone(host);
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if event.name == HOST_EVENT && event.payload["type"] == "ask" {
                let value = if event.payload["question"] == "rules" { rules.clone() } else { Value::Null };
                let reply = json!({ "askId": event.payload["askId"], "value": value });
                let host = Arc::clone(&host);
                tokio::spawn(async move {
                    assert_eq!(host.call("whatsapp:reply", reply).await.unwrap(), json!(true));
                });
            }
            if seen.send(event).is_err() {
                return;
            }
        }
    });
    Events { receiver, unread: Vec::new() }
}

fn host_event(event: &HostEvent, kind: &str) -> bool {
    event.name == HOST_EVENT && event.payload["type"] == kind
}

fn conn_event(event: &HostEvent, kind: &str) -> bool {
    event.name == CONN_EVENT && event.payload["type"] == kind
}

fn failure(error: &RpcError) -> (i64, Option<&str>) {
    (error.code, error.data.as_ref().and_then(|data| data["code"].as_str()))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

#[tokio::test]
async fn a_linked_number_runs_through_the_host() {
    let mut server = MockServer::start().await;
    let Linked { store, repo, client, upload, conn, events, _dir: dir } = link(&mut server).await;
    client.close(codebot_whatsapp::socket::CloseReason::new(428, "test done"));
    drop((client, repo, conn, events));
    // The host opens the same file (`<root>/<storeId>.db`): the test's copy lets it go.
    store.close();
    drop(store);
    let root = dir.path().to_string_lossy().to_string();

    let (host, events) = host(&server);
    let rules = json!({
        "ownNumber": false,
        "contacts": [["15559990000", "Bob"], ["15558880000", "Eve"]],
        "groups": [GROUP],
        "readOnly": [],
    });
    let mut events = answer_asks(&host, events, rules);
    assert_eq!(host.call("whatsapp:init", json!({ "root": root })).await.unwrap(), Value::Null);
    assert_eq!(host.call("whatsapp:init", json!({ "root": root })).await.unwrap(), Value::Null, "the same folder again");

    // The adapter: opened on first use, identified from the saved device.
    let credentials = json!({ "storeId": "store", "whatsappStoreKey": B64.encode([7u8; 32]), "ownNumber": "0" });
    let opened = host.call("whatsapp:conn.open", json!({ "connectionId": "C1", "credentials": credentials })).await;
    let handle = opened.unwrap()["handle"].as_u64().unwrap();
    let identity = host.call("whatsapp:conn.identify", json!({ "handle": handle })).await.unwrap();
    assert_eq!(
        identity,
        json!({
            "workspaceId": "15550001111",
            "workspaceName": "Shop (+\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}1111)",
            "botUserId": "15550001111",
            "appId": "whatsapp",
            "missingScopes": [],
        })
    );
    let mirrored = events.next("the store opened", |e| host_event(e, "opened")).await;
    assert_eq!(
        mirrored.payload,
        json!({
            "type": "opened",
            "storeId": "store",
            "state": "stopped",
            "linked": true,
            "me": { "id": ME, "name": "Shop", "lid": ME_LID },
        })
    );

    // The transport: connection states and inbound messages as `whatsapp:conn` events.
    let started = host.call("whatsapp:conn.start", json!({ "handle": handle, "identity": identity, "historyConnectionId": null }));
    assert_eq!(started.await.unwrap(), Value::Null);
    let connecting = events.next("connecting", |e| conn_event(e, "state")).await;
    assert_eq!(
        connecting.payload,
        json!({ "handle": handle, "connectionId": "C1", "type": "state", "state": "connecting" })
    );
    let (mut conn, _) = log_in(&mut server, 50).await;
    events.next("connected", |e| conn_event(e, "state") && e.payload["state"] == "connected").await;
    let open = events.next("the session open", |e| host_event(e, "session") && e.payload["state"] == "open").await;
    assert_eq!(open.payload["storeId"], "store");
    assert_eq!(open.payload["linked"], true);

    let mut contact = FakeDevice::new(CONTACT);
    let bundle = support::bundle_from_upload(&upload);
    let encrypted = contact.encrypt_to(
        "client",
        Some(&bundle),
        &support::padded(&codebot_whatsapp::proto::Message {
            conversation: Some("hello bot".into()),
            ..Default::default()
        }),
    );
    conn.send(
        Node::new("message")
            .attr("from", CONTACT)
            .attr("id", "E1")
            .attr("t", now_secs().to_string())
            .attr("type", "text")
            .attr("notify", "Bob")
            .children(vec![Node::new("enc").attr("v", "2").attr("type", "pkmsg").bytes(encrypted.ciphertext)]),
    );
    conn.wait_for("the receipt", |n| n.tag == "receipt").await;
    let inbound = events.next("the message", |e| conn_event(e, "message")).await;
    assert_eq!(inbound.payload["handle"], json!(handle));
    assert_eq!(inbound.payload["connectionId"], "C1");
    let message = &inbound.payload["message"];
    assert_eq!(message["text"], "hello bot", "{message}");
    assert_eq!(message["platformMessageId"], "E1", "{message}");
    assert_eq!(message["platformChannelId"], CONTACT, "{message}");
    assert_eq!(message["isDirect"], true, "{message}");
    assert_eq!(message["dedupKey"], format!("{CONTACT}:E1"), "{message}");

    // An adapter call: a post to another allowed contact, confirmed by the server.
    let post = {
        let host = Arc::clone(&host);
        tokio::spawn(async move {
            let args = json!({
                "target": { "platformChannelId": OTHER, "replyThreadId": null },
                "body": { "text": "hello @15558880000" },
            });
            host.call("whatsapp:conn.call", json!({ "handle": handle, "op": "post", "args": args })).await
        })
    };
    let mut phone = FakeDevice::new("15550001111@s.whatsapp.net");
    let mut other = FakeDevice::new(OTHER);
    let stanza = serve_post(&mut conn, &phone, &other).await;
    assert_eq!(stanza.get_attr("to"), Some(OTHER_LID));
    assert_eq!(text_for(&stanza, OTHER_LID, &mut other), "hello @15558880000");
    assert_eq!(text_for(&stanza, OWN_LID_USER, &mut phone), "hello @15558880000", "the phone's copy");
    // The privacy token of a new chat is asked for once the post is out (as in session_flow).
    let privacy = conn.wait_iq("privacy").await;
    conn.reply(&privacy, vec![]);
    let id = stanza.get_attr("id").unwrap().to_string();
    conn.send(Node::new("ack").attr("class", "message").attr("id", id.clone()));
    assert_eq!(post.await.unwrap().unwrap(), json!(id));

    // A place that the rules do not allow: the adapter's error, as `messaging:conn.call` gives it.
    let refused = host
        .call(
            "whatsapp:conn.call",
            json!({ "handle": handle, "op": "post", "args": {
                "target": { "platformChannelId": "15557770000@s.whatsapp.net", "replyThreadId": null },
                "body": { "text": "no" },
            }}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, codebot_messaging::host::ADAPTER_FAILED);
    assert_eq!(refused.data, Some(json!({ "kind": "other", "message": "place_not_allowed" })));

    // The groups of the number (for the settings), remembered for the adapter's names.
    let groups = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.call("whatsapp:session.groups", json!({ "storeId": "store" })).await })
    };
    let query = conn.wait_iq("w:g2").await;
    conn.reply(
        &query,
        vec![Node::new("groups").children(vec![Node::new("group")
            .attr("id", "120363000000000001")
            .attr("subject", "Team")
            .attr("addressing_mode", "lid")
            .attr("creation", "1700000000")])],
    );
    assert_eq!(groups.await.unwrap().unwrap(), json!([{ "id": GROUP, "subject": "Team" }]));
    let name = host
        .call("whatsapp:conn.call", json!({ "handle": handle, "op": "placeName", "args": { "platformChannelId": GROUP } }))
        .await;
    assert_eq!(name.unwrap(), json!("Team"));

    // `rememberPost` is answered at once; a reconnect is passed on.
    let remembered = host
        .call(
            "whatsapp:conn.call",
            json!({ "handle": handle, "op": "rememberPost", "args": {
                "target": { "platformChannelId": OTHER, "replyThreadId": null }, "postId": id, "text": "hello",
            }}),
        )
        .await;
    assert_eq!(remembered.unwrap(), Value::Null);

    // Closing the connection stops its transport and session: no more events of this handle.
    assert_eq!(host.call("whatsapp:conn.close", json!({ "handle": handle })).await.unwrap(), Value::Null);
    events.next("the session stopped", |e| host_event(e, "session") && e.payload["state"] == "stopped").await;
    let gone = host.call("whatsapp:conn.identify", json!({ "handle": handle })).await.unwrap_err();
    assert_eq!(gone.code, UNKNOWN_HANDLE);
    assert_eq!(host.call("whatsapp:store.close", json!({ "storeId": "store" })).await.unwrap(), Value::Null);
    let closed = events.next("the store closed", |e| host_event(e, "closed")).await;
    assert_eq!(closed.payload, json!({ "type": "closed", "storeId": "store" }));

    // The errors the proxies read.
    let not_open = host.call("whatsapp:session.start", json!({ "storeId": "store" })).await.unwrap_err();
    assert_eq!(failure(&not_open), (WHATSAPP_FAILED, Some("not_open")));
    let wrong_key = json!({ "storeId": "store", "key": B64.encode([8u8; 32]), "pairing": false });
    let unreadable = host.call("whatsapp:store.open", wrong_key).await.unwrap_err();
    assert_eq!(failure(&unreadable), (WHATSAPP_FAILED, Some("unreadable")));
    let other_root = host.call("whatsapp:init", json!({ "root": "/elsewhere" })).await.unwrap_err();
    assert_eq!(failure(&other_root), (WHATSAPP_FAILED, Some("other_root")));
    assert_eq!(host.call("whatsapp:reply", json!({ "askId": 999, "value": null })).await.unwrap(), json!(false));
    let unknown = host.call("whatsapp:nothing", json!({})).await.unwrap_err();
    assert_eq!(unknown.code, code::METHOD_NOT_FOUND);
    let bad = host.call("whatsapp:conn.identify", json!({ "handle": "one" })).await.unwrap_err();
    assert_eq!(bad.code, code::INVALID_PARAMS);

    // D7: the host closes everything and its tasks end.
    tokio::time::timeout(Duration::from_secs(15), host.shutdown()).await.expect("the host shuts down");
}

#[tokio::test]
async fn a_number_links_through_the_host() {
    let mut server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (host, events) = host(&server);
    let mut events = answer_asks(&host, events, json!({ "ownNumber": true, "contacts": [], "groups": [], "readOnly": [] }));

    // Before `whatsapp:init` the stores wait for their folder; `closeAll` has nothing to do.
    let early = host.call("whatsapp:store.open", json!({ "storeId": "link-1", "key": B64.encode(new_store_key()) }));
    assert_eq!(failure(&early.await.unwrap_err()), (WHATSAPP_FAILED, Some("not_ready")));
    assert_eq!(host.call("whatsapp:store.closeAll", json!({})).await.unwrap(), Value::Null);

    let root = dir.path().to_string_lossy().to_string();
    host.call("whatsapp:init", json!({ "root": root })).await.unwrap();
    let key = B64.encode(new_store_key());
    let view = host.call("whatsapp:store.open", json!({ "storeId": "link-1", "key": key, "pairing": true })).await;
    assert_eq!(view.unwrap(), json!({ "state": "stopped", "linked": false, "me": null }));
    assert!(dir.path().join("link-1.db").exists());
    events.next("the store opened", |e| host_event(e, "opened")).await;

    // The QR code reaches the app as a `session` event with `qr` and no state.
    host.call("whatsapp:session.start", json!({ "storeId": "link-1", "codeLink": false })).await.unwrap();
    let connecting = events.next("connecting", |e| host_event(e, "session")).await;
    assert_eq!(
        connecting.payload,
        json!({ "type": "session", "storeId": "link-1", "state": "connecting", "linked": false, "me": null })
    );
    let mut conn = server.next_conn().await;
    assert!(conn.payload.device_pairing_data.is_some(), "a new device registers");
    show_qr(&conn);
    let qr_event = events.next("the QR code", |e| host_event(e, "session") && e.payload.get("qr").is_some()).await;
    assert!(qr_event.payload.get("state").is_none(), "{}", qr_event.payload);
    assert_eq!(qr_event.payload["linked"], false);
    let qr = qr_event.payload["qr"].as_str().unwrap().to_string();

    // The phone scans it: paired, restarted, logged in. `open` comes with the link and the identity.
    let _conn = scan(&mut server, &mut conn, &qr).await;
    let open = events.next("open", |e| host_event(e, "session") && e.payload["state"] == "open").await;
    assert_eq!(
        open.payload,
        json!({
            "type": "session",
            "storeId": "link-1",
            "state": "open",
            "linked": true,
            "me": { "id": ME, "name": "Shop", "lid": ME_LID },
        })
    );
    assert_eq!(host.call("whatsapp:store.promote", json!({ "storeId": "link-1" })).await.unwrap(), Value::Null);

    // Deleting the store closes it and removes its file.
    assert_eq!(host.call("whatsapp:store.delete", json!({ "storeId": "link-1" })).await.unwrap(), Value::Null);
    events.next("the store closed", |e| host_event(e, "closed")).await;
    assert!(!dir.path().join("link-1.db").exists());
    tokio::time::timeout(Duration::from_secs(15), host.shutdown()).await.expect("the host shuts down");
}
