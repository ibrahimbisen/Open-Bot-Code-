use std::time::{Duration, Instant};

use codebot_providers::acp::{AcpClient, AcpConfig};
use codebot_providers::acp_facade::{AcpFacade, FacadeEvent, FacadeOptions};
use codebot_providers::acp_flavor::custom_agent_flavor;
use serde_json::json;

const FAKE_ACP: &str = env!("CARGO_BIN_EXE_fake-acp");

fn started_facade() -> (AcpFacade, tokio::sync::mpsc::UnboundedReceiver<FacadeEvent>) {
    let (client, events) = AcpClient::new(AcpConfig {
        executable: FAKE_ACP.into(),
        args: Vec::new(),
        extra_env: Vec::new(),
        label: "fake".into(),
        request_timeout: Duration::from_secs(10),
        prepared: None,
    });
    client.start().unwrap();
    let options = FacadeOptions { label: "fake".into(), discovery_cwd: std::env::temp_dir().display().to_string(), ..FacadeOptions::default() };
    AcpFacade::with_options(client, events, custom_agent_flavor("fake"), options)
}

#[tokio::test]
async fn stop_timing() {
    for round in 0..3 {
        let (facade, _out) = started_facade();
        facade.request("initialize", &json!({})).await.unwrap();
        let thread = facade.request("thread/start", &json!({"cwd": std::env::temp_dir()})).await.unwrap();
        let input = json!([{"type": "text", "text": "hang", "text_elements": []}]);
        facade.request("turn/start", &json!({"threadId": thread["thread"]["id"], "input": input})).await.unwrap();
        let started = Instant::now();
        facade.stop().await;
        eprintln!("round {round}: stop took {:?}", started.elapsed());
    }
    let started = Instant::now();
    let (facade, _out) = started_facade();
    facade.request("initialize", &json!({})).await.unwrap();
    facade.stop().await;
    eprintln!("idle facade start+init+stop took {:?}", started.elapsed());
}
