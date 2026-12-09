//! `CODEBOT_RUST_MESSAGING` on the Rust side: the sidecar's real registry answers the `messaging:*` names the
//! TypeScript wrappers (`src/main/rust-bridge/messaging.ts`) send, over the real line protocol, and a bad parameter
//! comes back as the crate's own error code.
use codebot_bridge::server::{ServerConfig, serve};
use codebot_core::{Services, ServicesConfig};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn messaging_methods_answer_over_the_sidecar_protocol() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let (client, server_side) = tokio::io::duplex(1 << 16);
    let (sr, sw) = tokio::io::split(server_side);
    let server = tokio::spawn(serve(
        BufReader::new(sr),
        sw,
        services.registry,
        ServerConfig::default(),
        CancellationToken::new(),
    ));
    let (cr, mut write) = tokio::io::split(client);
    let mut lines = BufReader::new(cr).lines();
    let mut recv = async move || -> Value {
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .expect("timeout")
            .unwrap()
            .expect("closed");
        serde_json::from_str(&line).unwrap()
    };
    assert_eq!(recv().await["event"], "$/ready");

    let frame =
        |id: u32, method: &str, params: Value| format!("{}\n", json!({"id": id, "method": method, "params": params}));
    write.write_all(frame(1, "messaging:telegram.escapeHtml", json!({"text": "a < b & c"})).as_bytes()).await.unwrap();
    let reply = recv().await;
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["result"], json!("a &lt; b &amp; c"), "{reply}");

    write
        .write_all(frame(2, "messaging:text.chunks", json!({"text": "one two three", "limit": 2000})).as_bytes())
        .await
        .unwrap();
    let reply = recv().await;
    assert_eq!(reply["result"], json!(["one two three"]), "{reply}");

    // A missing parameter is the crate's invalid-params error, not an internal failure.
    write.write_all(frame(3, "messaging:slack.mrkdwn", json!({})).as_bytes()).await.unwrap();
    let reply = recv().await;
    assert_eq!(reply["error"]["code"], codebot_messaging::dispatch::INVALID_PARAMS, "{reply}");

    write.write_all(frame(9, "shutdown", Value::Null).as_bytes()).await.unwrap();
    assert_eq!(recv().await["result"]["ok"], true);
    assert_eq!(server.await.unwrap(), codebot_bridge::server::ExitReason::Requested);
}

/// The direct-mode host over the line protocol: errors keep their code and `data`, and the host's `messaging:conn`
/// events reach the client that called last. Uses a memory vault (no OS secret store) and sends no network request.
#[tokio::test]
async fn messaging_host_errors_and_events_over_the_sidecar_protocol() {
    use codebot_messaging::direct::vault::MemoryVault;
    use codebot_messaging::host::{DIRECT_FAILED, HostEvent, MessagingHost, UNKNOWN_HANDLE};

    let (events_tx, events_rx) = tokio::sync::mpsc::channel(16);
    let host =
        std::sync::Arc::new(MessagingHost::new(events_tx.clone(), std::sync::Arc::new(MemoryVault::default()), None));
    let mut registry = codebot_bridge::server::Registry::with_builtin();
    codebot_core::messaging_endpoints::register_messaging_host(&mut registry, std::sync::Arc::clone(&host), events_rx);

    let (client, server_side) = tokio::io::duplex(1 << 16);
    let (sr, sw) = tokio::io::split(server_side);
    let server =
        tokio::spawn(serve(BufReader::new(sr), sw, registry, ServerConfig::default(), CancellationToken::new()));
    let (cr, mut write) = tokio::io::split(client);
    let mut lines = BufReader::new(cr).lines();
    let mut recv = async move || -> Value {
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .expect("timeout")
            .unwrap()
            .expect("closed");
        serde_json::from_str(&line).unwrap()
    };
    assert_eq!(recv().await["event"], "$/ready");
    let frame =
        |id: u32, method: &str, params: Value| format!("{}\n", json!({"id": id, "method": method, "params": params}));

    // A Slack bot token without the app token: refused before any network call, with the token error code in data.
    write
        .write_all(
            frame(1, "messaging:direct.check", json!({"platform": "slack", "botToken": "xoxb-1-2-abc"})).as_bytes(),
        )
        .await
        .unwrap();
    let reply = recv().await;
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["error"]["code"], DIRECT_FAILED, "{reply}");
    assert_eq!(reply["error"]["data"]["code"], "missing_app_token", "{reply}");

    // A well-formed check answers null.
    write
        .write_all(
            frame(
                2,
                "messaging:direct.check",
                json!({"platform": "slack", "botToken": "xoxb-1-2-abc", "appToken": "xapp-1-A-2-def"}),
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let reply = recv().await;
    assert_eq!(reply["result"], Value::Null, "{reply}");

    // An unknown handle.
    write
        .write_all(frame(3, "messaging:conn.call", json!({"handle": 99, "op": "places", "args": {}})).as_bytes())
        .await
        .unwrap();
    let reply = recv().await;
    assert_eq!(reply["error"]["code"], UNKNOWN_HANDLE, "{reply}");

    // An event of the host (what a transport sends) goes to this client, which called last.
    let payload = json!({"handle": 7, "connectionId": "c1", "type": "state", "state": "connected"});
    events_tx.send(HostEvent { name: codebot_messaging::host::CONN_EVENT, payload: payload.clone() }).await.unwrap();
    let event = recv().await;
    assert_eq!(event["event"], "messaging:conn", "{event}");
    assert_eq!(event["payload"], payload);

    host.shutdown().await;
    write.write_all(frame(9, "shutdown", Value::Null).as_bytes()).await.unwrap();
    assert_eq!(recv().await["result"]["ok"], true);
    assert_eq!(server.await.unwrap(), codebot_bridge::server::ExitReason::Requested);
}
