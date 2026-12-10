//! REVIEW-PORT checks of the CRM channels that the core answers for the Tauri shell (`channels/crm.rs`). The bugs are
//! in `docs/rust-migration/status/review-port.md`.
use codebot_bridge::server::{ServerConfig, serve};
use codebot_core::{Services, ServicesConfig};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

type Events = Arc<Mutex<Vec<(String, Value)>>>;

fn crm_changed(events: &Events) -> bool {
    let expected = json!({ "serverId": "local", "event": { "type": "crm-changed" } });
    events.lock().unwrap().iter().any(|(name, payload)| name == "agent:event" && *payload == expected)
}

/// RP-009: a CRM change must reach the app windows as `agent:event` `{ serverId: "local", event: { type:
/// "crm-changed" } }`. Electron: `Crm.setSettings` (and `apply`, the source actions and the end of every Stripe sync)
/// calls `changed()`, which is `AgentService.notifyCrmChanged()`, and `forwardAgentEvent` sends it to the app windows;
/// the CRM page reloads on it (`crm-port.ts` `onChanged`). The Tauri core passes `services.agents().notify_crm_changed()`
/// as `changed`, and no agent service is installed in the app, so the call does nothing: the CRM page never sees the
/// end of a Stripe sync (it stays "syncing") or the 5-minute poll, and the other windows never reload.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "RP-009"]
async fn rp009_a_crm_change_reaches_the_app_windows() {
    codebot_core::channels::use_test_keys(None);
    let data = tempfile::tempdir().unwrap();
    let events: Events = Arc::default();
    let sink = Arc::clone(&events);
    let config = ServicesConfig::with_shared_folders(vec![])
        .with_user_data(data.path().to_path_buf())
        .with_app_events(Arc::new(move |name: String, payload: Value| sink.lock().unwrap().push((name, payload))));
    let services = Services::register_with(config);
    let background = services.background.clone();
    let (client, server_side) = tokio::io::duplex(1 << 16);
    let (sr, sw) = tokio::io::split(server_side);
    tokio::spawn(serve(BufReader::new(sr), sw, services.registry, ServerConfig::default(), CancellationToken::new()));
    let (cr, mut write) = tokio::io::split(client);
    let mut lines = BufReader::new(cr).lines();
    let params = json!({ "serverId": "local", "payload": { "enabled": true } });
    let request = json!({ "id": 1, "method": "crm:set-settings", "params": params });
    write.write_all(format!("{request}\n").as_bytes()).await.unwrap();
    let answer = loop {
        let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await.unwrap().unwrap().unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["id"] == 1 {
            break message;
        }
    };
    let mut waited = 0;
    while !crm_changed(&events) && waited < 20 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        waited += 1;
    }
    tokio::time::timeout(Duration::from_secs(10), background.shutdown()).await.expect("the background stops");
    assert_eq!(answer["result"], json!({ "enabled": true }), "{answer}");
    assert!(crm_changed(&events), "no crm-changed reached the app windows; events: {:?}", events.lock().unwrap());
}
