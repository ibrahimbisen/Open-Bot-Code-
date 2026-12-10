//! `CODEBOT_RUST_WHATSAPP` on the Rust side: the core registers the `whatsapp:*` names that
//! `src/main/rust-bridge/whatsapp-runtime.ts` and `whatsapp-driver.ts` send (`codebot_whatsapp::host`). Over the real
//! line protocol: a call before `whatsapp:init` fails with `not_ready`, a store opens in the given folder and its
//! `whatsapp:host` events reach the caller, and the background shutdown ends in time. Nothing dials WhatsApp: a session
//! dials only on `whatsapp:session.start`, which this test never sends.
use codebot_bridge::server::{ExitReason, ServerConfig, serve};
use codebot_core::domain_endpoints::{renderer_may_call, renderer_may_receive};
use codebot_core::{Services, ServicesConfig};
use codebot_whatsapp::host::{CONN_EVENT, HOST_EVENT, METHODS, WHATSAPP_FAILED};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf};
use tokio_util::sync::CancellationToken;

/// A store key of 32 zero bytes (the app's is the `whatsappStoreKey` credential).
const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

struct Client {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    write: WriteHalf<DuplexStream>,
    events: Vec<Value>,
    next_id: u64,
}

impl Client {
    async fn line(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(5), self.lines.next_line())
            .await
            .expect("timeout")
            .unwrap()
            .expect("closed");
        serde_json::from_str(&line).unwrap()
    }

    /// Sends one request and returns its reply. Events that arrive first are kept for [`Client::event`].
    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let frame = format!("{}\n", json!({"id": id, "method": method, "params": params}));
        self.write.write_all(frame.as_bytes()).await.unwrap();
        loop {
            let message = self.line().await;
            if message["id"] == json!(id) {
                return message;
            }
            self.events.push(message);
        }
    }

    /// The first `whatsapp:host` event of `kind`, kept or still to come.
    async fn host_event(&mut self, kind: &str) -> Value {
        loop {
            let found =
                self.events.iter().position(|e| e["event"] == HOST_EVENT && e["payload"]["type"] == json!(kind));
            if let Some(at) = found {
                return self.events.remove(at);
            }
            let message = self.line().await;
            self.events.push(message);
        }
    }
}

#[tokio::test]
async fn whatsapp_methods_are_registered_and_hidden_from_the_renderer() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    for name in METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(!renderer_may_call(name), "{name} must stay in the main process");
    }
    assert!(codebot_core::domain_endpoints::MAIN_ONLY_PREFIXES.contains(&"whatsapp:"));
    for event in [HOST_EVENT, CONN_EVENT] {
        assert!(!renderer_may_receive(event), "{event} must stay in the main process");
    }
    services.background.shutdown().await;
}

#[tokio::test]
async fn whatsapp_host_answers_over_the_sidecar_protocol() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let background = services.background.clone();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("whatsapp");
    std::fs::create_dir_all(&folder).unwrap();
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
    let mut client = Client { lines: BufReader::new(cr).lines(), write, events: Vec::new(), next_id: 0 };
    assert_eq!(client.line().await["event"], "$/ready");

    let early = client.call("whatsapp:store.open", json!({"storeId": "s1", "key": KEY, "pairing": true})).await;
    assert_eq!(early["error"]["code"], WHATSAPP_FAILED, "{early}");
    assert_eq!(early["error"]["data"]["code"], "not_ready", "{early}");

    let root_text = folder.to_string_lossy().into_owned();
    let init = client.call("whatsapp:init", json!({"root": root_text})).await;
    assert_eq!(init["result"], Value::Null, "{init}");
    let again = client.call("whatsapp:init", json!({"root": root_text})).await;
    assert_eq!(again["result"], Value::Null, "the same folder again is fine: {again}");
    let other = root.path().join("other").to_string_lossy().into_owned();
    let other = client.call("whatsapp:init", json!({"root": other})).await;
    assert_eq!(other["error"]["data"]["code"], "other_root", "{other}");

    let opened = client.call("whatsapp:store.open", json!({"storeId": "s1", "key": KEY, "pairing": true})).await;
    assert_eq!(opened["result"]["linked"], false, "a new store is not linked: {opened}");
    assert_eq!(opened["result"]["me"], Value::Null, "{opened}");
    assert!(folder.join("s1.db").exists(), "the store is a file in the app's folder");
    let event = client.host_event("opened").await;
    assert_eq!(event["payload"]["storeId"], "s1", "{event}");

    let unknown = client.call("whatsapp:conn.identify", json!({"handle": 99})).await;
    assert_eq!(unknown["error"]["code"], codebot_messaging::host::UNKNOWN_HANDLE, "{unknown}");

    let closed = client.call("whatsapp:store.closeAll", json!({})).await;
    assert!(closed.get("error").is_none(), "{closed}");
    let event = client.host_event("closed").await;
    assert_eq!(event["payload"]["storeId"], "s1", "{event}");

    tokio::time::timeout(Duration::from_secs(3), background.shutdown())
        .await
        .expect("the background stops within the sidecar's cleanup time");
    let bye = client.call("shutdown", Value::Null).await;
    assert_eq!(bye["result"]["ok"], true, "{bye}");
    assert_eq!(server.await.unwrap(), ExitReason::Requested);
}
