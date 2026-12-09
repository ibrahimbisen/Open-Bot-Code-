//! `CODEBOT_RUST_RUNTIME` end to end on the Rust side: the sidecar's real registry answers the same JSON the
//! TypeScript adapter (`src/main/rust-bridge/runtime.ts`) sends, over the real line protocol.
use codebot_bridge::server::{ServerConfig, serve};
use codebot_core::{Services, ServicesConfig};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn runtime_methods_answer_over_the_sidecar_protocol() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let (client, server_side) = tokio::io::duplex(1 << 16);
    let (sr, sw) = tokio::io::split(server_side);
    let server = tokio::spawn(serve(BufReader::new(sr), sw, services.registry, ServerConfig::default(), CancellationToken::new()));
    let (cr, mut write) = tokio::io::split(client);
    let mut lines = BufReader::new(cr).lines();
    type Lines = tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>;
    async fn recv_from(lines: &mut Lines) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await.expect("timeout").unwrap().expect("closed");
        serde_json::from_str::<Value>(&line).unwrap()
    }
    assert_eq!(recv_from(&mut lines).await["event"], "$/ready");

    fn call(id: u32, method: &str, params: Value) -> std::future::Ready<String> {
        std::future::ready(format!("{}\n", json!({"id": id, "method": method, "params": params})))
    }
    // plan.init(5), then a read of the state it owns.
    write.write_all(call(1, "runtime:planContinuation.init", json!({"limit": 5})).await.as_bytes()).await.unwrap();
    let reply = recv_from(&mut lines).await;
    assert_eq!(reply["id"], 1);
    assert!(reply.get("error").is_none(), "{reply}");
    write.write_all(call(2, "runtime:planContinuation.waitsForCheck", json!({"agentId": "a", "taskId": null})).await.as_bytes()).await.unwrap();
    let reply = recv_from(&mut lines).await;
    assert_eq!(reply["result"], json!(false), "{reply}");
    // A pure text builder answers too.
    write.write_all(call(3, "runtime:text.steerNote", json!({})).await.as_bytes()).await.unwrap();
    let reply = recv_from(&mut lines).await;
    assert_eq!(reply["id"], 3);
    assert_ne!(reply["error"]["code"], -32601, "runtime:text.steerNote is not registered: {reply}");

    // Services skills: the lock-file install state answers over the same protocol (CODEBOT_RUST_SERVICES on the TS side).
    let params = json!({
        "provider": "claude", "reads": [".claude/skills"], "cliName": "Claude Code",
        "allFolders": [".agents/skills", ".claude/skills"],
        "files": { "ws/keep.txt": "x" }, "links": {}, "ops": [{ "op": "list" }]
    });
    write.write_all(call(4, "services:skills.installState", params).await.as_bytes()).await.unwrap();
    let reply = recv_from(&mut lines).await;
    assert_eq!(reply["id"], 4);
    assert_eq!(reply["result"]["results"][0], json!({"ok": []}), "{reply}");

    write.write_all(call(9, "shutdown", Value::Null).await.as_bytes()).await.unwrap();
    assert_eq!(recv_from(&mut lines).await["result"]["ok"], true);
    assert_eq!(server.await.unwrap(), codebot_bridge::server::ExitReason::Requested);
}
