//! Core registers the agents' Velm tools next to velm-host (`velm:tools.*`, crate `codebot-velm-tools`) for the main
//! process and the tool routers only: never on the renderer's allow-list. Over the sidecar's real registry and line
//! protocol. While `CODEBOT_VELM` is off (the default) the tools list nothing and every call answers why, and nothing
//! starts; with the switch on, `crates/velm-tools/tests/core_wire.rs` runs them against a real velmd.
use codebot_bridge::server::{ServerConfig, serve};
use codebot_core::domain_endpoints::renderer_may_call;
use codebot_core::{Services, ServicesConfig};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_velm_tools_are_registered_for_the_main_process_only() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    for name in ["velm:tools.list", "velm:tools.call"] {
        assert!(methods.iter().any(|m| m == name), "{name} is not registered");
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
    }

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
    async fn recv(lines: &mut tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>) -> Value {
        loop {
            let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
                .await
                .expect("timeout")
                .unwrap()
                .expect("closed");
            let message = serde_json::from_str::<Value>(&line).unwrap();
            if message.get("event").is_none() {
                return message;
            }
        }
    }
    let line =
        |id: u32, method: &str, params: Value| format!("{}\n", json!({ "id": id, "method": method, "params": params }));

    write.write_all(line(1, "velm:tools.list", json!({})).as_bytes()).await.unwrap();
    let listed = recv(&mut lines).await;
    let on = codebot_velm_tools::enabled();
    assert_eq!(listed["result"]["enabled"], json!(on), "{listed}");
    let tools = listed["result"]["tools"].as_array().cloned().unwrap_or_default();
    if on {
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(names, codebot_velm_tools::TOOL_NAMES.to_vec(), "{listed}");
    } else {
        // Off: no tools, the reason, and a call answers it without reaching for velmd.
        let reason = codebot_velm_tools::off_reason().unwrap();
        assert!(tools.is_empty(), "{listed}");
        assert_eq!(listed["result"]["reason"], json!(reason), "{listed}");
        let call = json!({ "tool": "velm_list_boards", "arguments": {} });
        write.write_all(line(2, "velm:tools.call", call).as_bytes()).await.unwrap();
        let answer = recv(&mut lines).await;
        assert_eq!(answer["result"]["success"], json!(false), "{answer}");
        let text = answer["result"]["contentItems"][0]["text"].as_str().unwrap_or_default();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap()["error"], json!(reason), "{answer}");
    }
    // A call without a tool name is a protocol error, not a tool answer.
    write.write_all(line(3, "velm:tools.call", json!({})).as_bytes()).await.unwrap();
    let refused = recv(&mut lines).await;
    assert!(
        refused["error"]["message"].as_str().unwrap_or_default().contains("needs { tool, arguments }"),
        "{refused}"
    );

    write.write_all(line(9, "shutdown", Value::Null).as_bytes()).await.unwrap();
    assert_eq!(recv(&mut lines).await["result"]["ok"], true);
    assert_eq!(server.await.unwrap(), codebot_bridge::server::ExitReason::Requested);
    tokio::time::timeout(Duration::from_secs(10), services.background.shutdown()).await.expect("the background stops");
}
