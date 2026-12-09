//! `CODEBOT_RUST_TEAM` stateful methods end to end on the Rust side: the sidecar's real registry opens a team file,
//! configures the server and answers over the real line protocol, the way `src/main/rust-bridge/team.ts` (`teamHostApi`) sends.
use codebot_bridge::server::{ServerConfig, serve};
use codebot_core::{Services, ServicesConfig};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn every_stateful_team_name_is_registered_and_hidden_from_the_renderer() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    for name in codebot_team::service::METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(
            !codebot_core::domain_endpoints::renderer_may_call(name),
            "{name} must stay hidden from the renderer"
        );
    }
}

#[tokio::test]
async fn the_team_file_opens_configures_and_closes_over_the_sidecar_protocol() {
    let dir = tempfile::tempdir().unwrap();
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
    async fn recv(
        lines: &mut tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
    ) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
            .await
            .expect("timeout")
            .unwrap()
            .expect("closed");
        serde_json::from_str::<Value>(&line).unwrap()
    }
    assert_eq!(recv(&mut lines).await["event"], "$/ready");

    let mut id = 0;
    let mut send = |method: &str, params: Value| {
        id += 1;
        format!(
            "{}\n",
            json!({"id": id, "method": method, "params": params})
        )
    };

    // Not open yet: the store methods say so (code 1 of the team crate), they do not report an unknown method.
    write
        .write_all(send("team:store.state", Value::Null).as_bytes())
        .await
        .unwrap();
    let reply = recv(&mut lines).await;
    assert_eq!(
        reply["error"]["message"], "The team store is not open.",
        "{reply}"
    );

    write
        .write_all(
            send(
                "team:host.open",
                json!({ "path": dir.path().join("team.json"), "appVersion": "1.2.3" }),
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let reply = recv(&mut lines).await;
    assert_eq!(reply["result"]["configured"], false, "{reply}");

    write
        .write_all(send("team:store.configure", json!({ "serverName": "Acme Team Server", "username": "owner.one", "password": "a long enough password" })).as_bytes())
        .await
        .unwrap();
    let reply = recv(&mut lines).await;
    assert_eq!(reply["result"]["serverName"], "Acme Team Server", "{reply}");
    assert!(
        dir.path().join("team.json").exists(),
        "the team file is written"
    );

    write
        .write_all(send("team:store.state", Value::Null).as_bytes())
        .await
        .unwrap();
    assert_eq!(recv(&mut lines).await["result"]["configured"], true);

    // The pure team methods still answer next to the stateful ones.
    write
        .write_all(send("team:protocol.negotiate", json!({"local": {"minimum": 1, "maximum": 5}, "remote": {"minimum": 3, "maximum": 9}})).as_bytes())
        .await
        .unwrap();
    assert_eq!(recv(&mut lines).await["result"]["protocol"], 5);

    write
        .write_all(send("team:host.close", Value::Null).as_bytes())
        .await
        .unwrap();
    assert!(recv(&mut lines).await.get("error").is_none());
    write
        .write_all(send("team:store.state", Value::Null).as_bytes())
        .await
        .unwrap();
    assert_eq!(
        recv(&mut lines).await["error"]["message"],
        "The team store is not open."
    );

    write
        .write_all(send("shutdown", Value::Null).as_bytes())
        .await
        .unwrap();
    assert_eq!(recv(&mut lines).await["result"]["ok"], true);
    assert_eq!(
        server.await.unwrap(),
        codebot_bridge::server::ExitReason::Requested
    );
}
