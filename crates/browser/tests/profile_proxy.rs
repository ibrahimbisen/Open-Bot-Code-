//! Session profile folders and a SOCKS5 proxy with sign-in through the host (relay + Chrome). Needs Chrome.
mod common;
use codebot_browser::host::Host;
use common::*;
use serde_json::json;
use tokio::sync::mpsc;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_profile_and_socks_proxy_with_sign_in() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (socks, target) = (socks_server("u", "p@ss").await, target_server().await);
    let root = temp_dir("profproxy");
    let key = codebot_browser::profiles::agent_browser_session_key("agent-7");
    let (tx, mut rx) = mpsc::channel(256);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let host = Host::new(tx);
    host.handle(
        "launch",
        json!({
            "session": {"kind": "agent", "key": key}, "profilesRoot": root.join("profiles"),
            "chromeRoot": chrome_root(), "downloadDir": root.join("dl"),
            "proxyAddress": format!("socks5://u:p%40ss@127.0.0.1:{socks}"), "proxyLoopback": true,
        }),
    )
    .await
    .unwrap();
    assert!(
        root.join("profiles")
            .join(format!("codebot-browser-agent-{key}"))
            .is_dir()
    );
    let tab = host
        .handle("openTab", json!({"url": "about:blank"}))
        .await
        .unwrap();
    let id = tab["tabId"].as_str().unwrap().to_string();
    host.handle("navigate", json!({"tabId": id, "url": format!("http://127.0.0.1:{target}/page?x=1"), "waitUntil": "load"}))
        .await
        .unwrap();
    let v = host
        .handle(
            "eval",
            json!({"tabId": id, "expression": "document.body.innerText"}),
        )
        .await
        .unwrap();
    assert!(
        v["value"]
            .as_str()
            .unwrap()
            .contains("GET /page?x=1 HTTP/1.1"),
        "{v}"
    );
    assert_eq!(
        host.handle("relayFailure", json!({})).await.unwrap()["failure"],
        json!(null)
    );
    // bad inputs are refused before anything starts
    let again = host.handle("launch", json!({"session": {"kind": "agent", "key": "../x"}, "profilesRoot": root, "chromeRoot": chrome_root()})).await;
    assert!(again.is_err());
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}
