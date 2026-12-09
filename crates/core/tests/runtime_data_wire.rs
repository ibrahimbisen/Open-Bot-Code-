//! Core gives the agent runtime its app database (`MainDb`): `runtime:data.*` over the sidecar's real registry and line
//! protocol. With the database, `runtime:data.init` opens it in the app's data folder and turns the runtime's data
//! ports on (`codebot_runtime::host_ports::data`; the reads themselves are tested in the runtime's `host_wire_data.rs`).
use codebot_bridge::server::{ServerConfig, serve};
use codebot_core::{Services, ServicesConfig};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn the_runtime_opens_the_app_database_that_core_passes_in() {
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

    write.write_all(line(1, "runtime:data.status", json!({})).as_bytes()).await.unwrap();
    let reply = recv(&mut lines).await;
    assert_eq!(reply["result"]["database"], json!(true), "core passes its database: {reply}");
    assert_eq!(reply["result"]["enabled"], json!(false), "{reply}");

    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let folder = std::env::temp_dir().join(format!("codebot-core-runtime-data-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let init = json!({ "userData": folder.display().to_string(), "appVersion": "0.0.0-test" });
    write.write_all(line(2, "runtime:data.init", init).as_bytes()).await.unwrap();
    let reply = recv(&mut lines).await;
    assert_eq!(reply["result"]["enabled"], json!(true), "{reply}");
    let path = reply["result"]["path"].as_str().unwrap_or_default().to_string();
    assert!(path.ends_with("codebot.db") && std::path::Path::new(&path).exists(), "{reply}");

    write.write_all(line(3, "runtime:data.status", json!({})).as_bytes()).await.unwrap();
    assert_eq!(recv(&mut lines).await["result"]["enabled"], json!(true));

    write.write_all(line(9, "shutdown", Value::Null).as_bytes()).await.unwrap();
    assert_eq!(recv(&mut lines).await["result"]["ok"], true);
    assert_eq!(server.await.unwrap(), codebot_bridge::server::ExitReason::Requested);
    let _ = std::fs::remove_dir_all(&folder);
}
