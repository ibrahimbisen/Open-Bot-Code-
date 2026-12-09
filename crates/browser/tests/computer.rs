//! The team "computer" exit: Chrome -> loopback relay -> `ComputerExit` -> `egress.open` event -> a fake team side that
//! connects to the bridge and carries the bytes to a site (here a local server whose name Chrome never resolves).
mod common;
use codebot_browser::{
    computer::{BridgeLink, ComputerExit, Refusal},
    relay::{Relay, RelayExitFailure},
};
use common::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc::Receiver,
};

/// The team side: answers each `egress.open` by connecting to `site_port` (or refusing as told).
fn team_side(mut rx: Receiver<Value>, site_port: u16, refuse: Option<&'static str>, host_link: Arc<BridgeLink>, seen: Arc<std::sync::Mutex<Vec<(String, u64)>>>) {
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let p = &ev["payload"];
            if p["kind"] != "egress.open" {
                continue;
            }
            seen.lock().unwrap().push((p["host"].as_str().unwrap().to_string(), p["port"].as_u64().unwrap()));
            assert_eq!(p["memberId"], "member-1");
            if let Some(reason) = refuse {
                assert!(host_link.refuse(p["requestId"].as_str().unwrap(), Refusal::parse(reason).unwrap()));
                continue;
            }
            let (bridge, token, id) = (p["bridge"].as_str().unwrap().to_string(), p["token"].as_str().unwrap().to_string(), p["requestId"].as_str().unwrap().to_string());
            tokio::spawn(async move {
                let mut b = TcpStream::connect(bridge).await.unwrap();
                let mut site = TcpStream::connect(("127.0.0.1", site_port)).await.unwrap();
                b.write_all(format!("{token} {id}\n").as_bytes()).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut b, &mut site).await;
            });
        }
    });
}

async fn connect_via(relay: &Relay, target: &str) -> (TcpStream, String) {
    use base64::Engine;
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", relay.username, relay.password));
    let mut c = TcpStream::connect(("127.0.0.1", relay.port)).await.unwrap();
    c.write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: x\r\nProxy-Authorization: Basic {auth}\r\n\r\n").as_bytes()).await.unwrap();
    let mut head = [0u8; 12];
    let n = tokio::time::timeout(Duration::from_secs(10), c.read(&mut head)).await.unwrap().unwrap();
    (c, String::from_utf8_lossy(&head[..n]).to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn computer_exit_carries_bytes_and_maps_refusals() {
    let target = target_server().await;
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let link = BridgeLink::start(tx).await.unwrap();
    let seen: Arc<std::sync::Mutex<Vec<(String, u64)>>> = Arc::default();
    team_side(rx, target, None, link.clone(), seen.clone());
    let relay = Relay::open(Arc::new(ComputerExit::new("member-1", link.clone()))).await.unwrap();
    let (mut c, head) = connect_via(&relay, "shop.test:443").await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    // The CONNECT reply is longer than 12 bytes: read the rest of it, then echo through the member's computer.
    let mut rest = [0u8; 27];
    c.read_exact(&mut rest).await.unwrap();
    c.write_all(b"hello over the computer").await.unwrap();
    let mut echo = [0u8; 23];
    c.read_exact(&mut echo).await.unwrap();
    assert_eq!(&echo, b"hello over the computer");
    assert_eq!(*seen.lock().unwrap(), vec![("shop.test".to_string(), 443)]);
    assert_eq!(relay.exit_failure(), None);

    // A host name TS refuses is refused here before anything is asked.
    let (_c, head) = connect_via(&relay, "bad!host:80").await;
    assert!(head.starts_with("HTTP/1.1 502") || head.starts_with("HTTP/1.1 400"), "{head}");
    assert_eq!(seen.lock().unwrap().len(), 1);
    link.close();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_show_as_local_address_or_unreachable() {
    for (reason, want) in [("address", RelayExitFailure::Address), ("connect", RelayExitFailure::Unreachable), ("closed", RelayExitFailure::Unreachable)] {
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let link = BridgeLink::start(tx).await.unwrap();
        team_side(rx, 1, Some(reason), link.clone(), Arc::default());
        let relay = Relay::open(Arc::new(ComputerExit::new("member-1", link.clone()))).await.unwrap();
        let (mut c, head) = connect_via(&relay, "10.0.0.5:80").await;
        assert!(head.starts_with("HTTP/1.1 502"), "{reason}: {head}");
        let _ = c.shutdown().await;
        assert_eq!(relay.exit_failure(), Some(want), "{reason}");
    }
    // Nobody answers: the open ends with `connect` after the answer limit.
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    let link = BridgeLink::start_with(tx, Duration::from_millis(200)).await.unwrap();
    let relay = Relay::open(Arc::new(ComputerExit::new("member-1", link))).await.unwrap();
    let (_c, head) = connect_via(&relay, "10.0.0.5:80").await;
    assert!(head.starts_with("HTTP/1.1 502"), "{head}");
    assert_eq!(relay.exit_failure(), Some(RelayExitFailure::Unreachable));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chrome_loads_a_page_through_the_computer() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (site, server) = serve().await;
    let root = temp_dir("computer");
    let (tx, mut rx) = tokio::sync::mpsc::channel(512);
    let host = codebot_browser::host::Host::new(tx);
    let seen: Arc<std::sync::Mutex<Vec<(String, u64)>>> = Arc::default();
    host.handle("launch", json!({"profile": root.join("profile"), "chromeRoot": chrome_root(), "downloadDir": root.join("dl"), "proxyComputerMemberId": "member-1", "proxyLoopback": true})).await.unwrap();
    let bridge = host.handle("egressBridge", json!({})).await.unwrap()["bridge"].as_str().unwrap().to_string();
    let s2 = seen.clone();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let p = &ev["payload"];
            if p["kind"] != "egress.open" {
                continue;
            }
            s2.lock().unwrap().push((p["host"].as_str().unwrap().to_string(), p["port"].as_u64().unwrap()));
            let (token, id, bridge) = (p["token"].as_str().unwrap().to_string(), p["requestId"].as_str().unwrap().to_string(), bridge.clone());
            tokio::spawn(async move {
                let mut b = TcpStream::connect(bridge).await.unwrap();
                let mut s = TcpStream::connect(("127.0.0.1", site)).await.unwrap();
                b.write_all(format!("{token} {id}\n").as_bytes()).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut b, &mut s).await;
            });
        }
    });
    let t = host.handle("openTab", json!({"url": "http://shop.test:8080/01-form.html"})).await.unwrap()["tabId"].as_str().unwrap().to_string();
    let title = host.handle("eval", json!({"tabId": t, "expression": "document.title"})).await.unwrap()["value"].clone();
    assert!(title.as_str().is_some_and(|t| !t.is_empty()), "{title}");
    assert!(seen.lock().unwrap().iter().any(|(h, p)| h == "shop.test" && *p == 8080), "{:?}", seen.lock().unwrap());
    host.shutdown().await;
    server.abort();
}
