//! Identity in a real Chrome: the user agent, the client hint headers and `navigator.userAgentData` come from
//! `identity.rs` (no `HeadlessChrome`, reduced version, TS brand list), and the language header follows the setting.
mod common;
use codebot_browser::identity;
use common::*;
use serde_json::json;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

/// Answers every request with its headers as JSON.
async fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else { break };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let mut map = serde_json::Map::new();
                for line in text.lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':') {
                        map.insert(k.trim().to_lowercase(), json!(v.trim()));
                    }
                }
                let body = serde_json::Value::Object(map).to_string();
                let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(body.as_bytes()).await;
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn user_agent_hints_and_language() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let port = echo_server().await;
    let (host, _root, _rx) = host("identity", json!({"languages": ["de-DE", "en-US"], "systemVersion": "15.2.1"})).await;
    let want = host.handle("identity", json!(null)).await.unwrap();
    let ua = want["userAgent"].as_str().unwrap().to_string();
    assert!(!ua.contains("Headless") && ua.contains("Chrome/") && ua.contains(".0.0.0 Safari/537.36"), "{ua}");
    let t = host.handle("openTab", json!({"url": format!("http://127.0.0.1:{port}/")})).await.unwrap()["tabId"].as_str().unwrap().to_string();
    let seen = host.handle("eval", json!({"tabId": t, "expression": "JSON.parse(document.body.innerText)"})).await.unwrap()["value"].clone();
    assert_eq!(seen["user-agent"], json!(ua), "{seen}");
    assert!(seen["accept-language"].as_str().unwrap().starts_with("de-DE,de;q=0.9,en-US;q=0.8"), "{seen}");
    let major = ua.split("Chrome/").nth(1).unwrap().split('.').next().unwrap().to_string();
    // The TS brand list for this Chrome (golden-tested in identity.rs): the header of a normal request.
    let version = host.handle("eval", json!({"tabId": t, "expression": "navigator.userAgentData.brands.map(b => `\"${b.brand}\";v=\"${b.version}\"`).join(', ')"})).await.unwrap()["value"].clone();
    let hints = identity::client_hints(&format!("{major}.0.0.0"), identity::node_platform());
    assert_eq!(seen["sec-ch-ua"], json!(hints[0].1), "{seen}");
    assert_eq!(version, json!(hints[0].1));
    assert_eq!(seen["sec-ch-ua-mobile"], "?0");
    assert_eq!(seen["sec-ch-ua-platform"], json!(hints[2].1));
    let js = host.handle("eval", json!({"tabId": t, "expression": "navigator.userAgent + '|' + navigator.userAgentData.platform + '|' + navigator.userAgentData.mobile + '|' + navigator.languages.join(',')"})).await.unwrap()["value"].clone();
    let js = js.as_str().unwrap().to_string();
    let parts: Vec<&str> = js.split('|').collect();
    assert_eq!(parts[0], ua);
    assert_eq!(parts[1], hints[2].1.trim_matches('"'));
    assert_eq!(parts[2], "false");
    assert!(parts[3].starts_with("de-DE"), "{js}");
    // High entropy values: what TS sends when a site asks (platform version, architecture, full version list).
    let high = host.handle("eval", json!({"tabId": t, "expression": "navigator.userAgentData.getHighEntropyValues(['architecture','bitness','model','platformVersion','fullVersionList','wow64','formFactors'])"})).await.unwrap()["value"].clone();
    assert_eq!(high["model"], "");
    assert_eq!(high["wow64"], false);
    assert_eq!(high["bitness"], "64");
    if cfg!(target_os = "macos") {
        assert_eq!(high["platformVersion"], "15.2.1");
    }
    let full = &high["fullVersionList"];
    assert!(full.as_array().unwrap().iter().any(|b| b["brand"] == "Chromium" && b["version"].as_str().unwrap().starts_with(&major)), "{high}");
    host.shutdown().await;
}
