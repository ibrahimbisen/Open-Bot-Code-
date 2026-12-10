//! `CODEBOT_RUST_SERVICES` on the Rust side: the Bitwarden host of `BitwardenConnectorService` (`services:bw.host.*`)
//! answers over the real line protocol of the sidecar, and the events of a call (`services:bw.*`) reach the client
//! before its reply. Nothing here reads a key store or runs the Bitwarden CLI: the storage says `available: false`,
//! and no call connects.
use codebot_bridge::server::{ExitReason, ServerConfig, serve};
use codebot_core::{Services, ServicesConfig};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf};
use tokio_util::sync::CancellationToken;

/// The `host` and `storage` parameters that `bitwardenHostApi` (`src/main/rust-bridge/services.ts`) sends.
fn params(folder: &Path, store: &str) -> Value {
    json!({
        "host": { "storePath": folder.join(store), "dataDirectory": folder, "cliInstall": null },
        "storage": {
            "platform": "darwin",
            "appName": "CodeBot Bitwarden Wire Test",
            "userData": folder,
            "keyPath": folder.join("secret-storage.key"),
            "ready": true,
            "available": false,
            "linuxBackend": null,
            "unavailableMessage": "No secure storage.",
        },
    })
}

/// The client end of the line protocol.
struct Client {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    write: WriteHalf<DuplexStream>,
}

impl Client {
    async fn next(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
            .await
            .expect("timeout")
            .unwrap()
            .expect("closed");
        serde_json::from_str(&line).unwrap()
    }

    /// The events that come before the reply to `id`, and the reply. Any other line fails the test.
    async fn call(&mut self, id: u64, method: &str, params: Value) -> (Vec<Value>, Value) {
        let frame = format!("{}\n", json!({ "id": id, "method": method, "params": params }));
        self.write.write_all(frame.as_bytes()).await.unwrap();
        let mut events = Vec::new();
        loop {
            let line = self.next().await;
            if line.get("event").is_some() {
                events.push(line);
                continue;
            }
            assert_eq!(line["id"], id, "{line}");
            return (events, line);
        }
    }
}

#[tokio::test]
async fn the_bitwarden_host_answers_over_the_sidecar_protocol_and_sends_its_events_first() {
    let folder = tempfile::tempdir().unwrap();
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
    let (cr, write) = tokio::io::split(client);
    let mut client = Client { lines: BufReader::new(cr).lines(), write };
    assert_eq!(client.next().await["event"], "$/ready");
    let disconnected = json!({ "connected": false, "connecting": false, "serverUrl": null, "error": null });

    // A new host without a record file: not connected, nothing changed yet, no event.
    let fresh = params(folder.path(), "bitwarden-connector.json");
    let (events, reply) = client.call(1, "services:bw.host.status", fresh.clone()).await;
    assert!(events.is_empty(), "{events:?}");
    let result = &reply["result"];
    let instance = result["instance"].as_str().unwrap_or_else(|| panic!("no instance: {reply}")).to_owned();
    assert!(!instance.is_empty());
    assert_eq!(result["seq"], 0, "{reply}");
    assert_eq!(result["status"], disconnected, "{reply}");
    assert_eq!(result["value"], Value::Null, "{reply}");
    assert_eq!(result["keyFileMade"], Value::Null, "{reply}");

    // `dispose` stops the host: its `changed` event (seq 1) comes before the reply.
    let (events, reply) = client.call(2, "services:bw.host.dispose", fresh).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["event"], "services:bw.changed", "{events:?}");
    let changed = &events[0]["payload"];
    assert_eq!(changed["seq"], 1, "{changed}");
    assert_eq!(changed["status"], disconnected, "{changed}");
    assert_eq!(changed["instance"], instance.as_str(), "{changed}");
    assert_eq!(changed["storePath"], json!(folder.path().join("bitwarden-connector.json")), "{changed}");
    assert_eq!(reply["result"]["instance"], instance.as_str(), "{reply}");
    assert_eq!(reply["result"]["seq"], 1, "{reply}");

    // A record file that is not JSON: the load logs a warning, and the event comes before the reply of its call.
    std::fs::write(folder.path().join("broken.json"), "not json").unwrap();
    let broken = params(folder.path(), "broken.json");
    let (events, reply) = client.call(3, "services:bw.host.load", broken.clone()).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["event"], "services:bw.log", "{events:?}");
    let log = &events[0]["payload"];
    assert_eq!(log["level"], "warn", "{log}");
    assert_eq!(log["message"], "The Bitwarden connection file could not be read.", "{log}");
    assert_eq!(log["storePath"], json!(folder.path().join("broken.json")), "{log}");
    assert_eq!(reply["result"]["instance"], log["instance"], "{reply}");
    assert_ne!(reply["result"]["instance"], instance.as_str(), "a second store path has a host of its own");
    assert_eq!(reply["result"]["status"], disconnected, "{reply}");

    // A bad parameter is the crate's invalid-params error, not an internal failure.
    let (events, reply) = client.call(4, "services:bw.host.status", json!({ "storage": broken["storage"] })).await;
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(reply["error"]["code"], codebot_services::INVALID_PARAMS, "{reply}");

    let (events, reply) = client.call(5, "services:bw.host.dispose", broken).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(reply.get("result").is_some(), "{reply}");
    let (_, reply) = client.call(9, "shutdown", Value::Null).await;
    assert_eq!(reply["result"]["ok"], true);
    assert_eq!(server.await.unwrap(), ExitReason::Requested);
}
