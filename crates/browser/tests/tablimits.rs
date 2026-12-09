//! Per-agent tab limits and idle close through the host, with a real Chrome and an injected clock (`nowMs`).
mod common;
use codebot_browser::{host::Host, tablimits};
use common::*;
use serde_json::{Value, json};
use tokio::sync::mpsc;

async fn open(host: &std::sync::Arc<Host>, thread: &str, limit: usize, now: u64) -> Result<String, String> {
    host.handle("openTab", json!({"url": "about:blank", "ownerThreadId": thread, "ownerAgentId": "agent-1", "agentTabLimit": limit, "nowMs": now}))
        .await
        .map(|v| v["tabId"].as_str().unwrap().to_string())
        .map_err(|e| e.to_string())
}

async fn tab_ids(host: &std::sync::Arc<Host>) -> Vec<String> {
    let v = host.handle("tabs", Value::Null).await.unwrap();
    v.as_array().unwrap().iter().map(|t| t["tabId"].as_str().unwrap().to_string()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn limits_make_room_hold_and_idle_close() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let root = temp_dir("tablimits");
    let (tx, mut rx) = mpsc::channel(256);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let host = Host::new(tx);
    host.handle("launch", json!({"profile": root.join("profile"), "chromeRoot": chrome_root(), "downloadDir": root.join("dl")})).await.unwrap();

    let a = open(&host, "t1", 2, 1_000).await.unwrap();
    let b = open(&host, "t1", 2, 2_000).await.unwrap();
    // Full: the least recently used free tab (a) is closed to make room.
    let c = open(&host, "t1", 2, 3_000).await.unwrap();
    let ids = tab_ids(&host).await;
    assert!(!ids.contains(&a) && ids.contains(&b) && ids.contains(&c), "{ids:?}");
    let note = host.handle("tabsClosedNote", json!({"tabId": a})).await.unwrap();
    assert_eq!(note["message"], json!(tablimits::closed_tab_error(tablimits::ClosedReason::Limit, &a)));
    assert_eq!(host.handle("tabsList", Value::Null).await.unwrap()["agentTabs"], 2);

    // Both tabs held (shown / busy): no room, the TS message.
    host.handle("tabsHold", json!({"tabId": b, "held": true})).await.unwrap();
    host.handle("tabsHold", json!({"tabId": c, "held": true})).await.unwrap();
    let e = open(&host, "t1", 2, 4_000).await.unwrap_err();
    assert_eq!(e, tablimits::agent_tab_limit_message(2, 2));

    // A tab of the user is not counted and not closed.
    let u = host.handle("openTab", json!({"url": "about:blank", "ownerThreadId": "t1", "userOpened": true})).await.unwrap();
    assert!(tab_ids(&host).await.contains(&u["tabId"].as_str().unwrap().to_string()));

    // The owner limit (tabLimit) counts every tab of that owner, held or not.
    let e = host.handle("openTab", json!({"url": "about:blank", "ownerThreadId": "t1", "ownerAgentId": "agent-1", "agentTabLimit": 9, "tabLimit": 3})).await.unwrap_err().to_string();
    assert_eq!(e, tablimits::tab_limit_message(3));

    // Idle close with the fake clock: c is released, then unused for a minute.
    host.handle("tabsHold", json!({"tabId": c, "held": false})).await.unwrap();
    host.handle("tabsHold", json!({"tabId": b, "held": false})).await.unwrap();
    host.handle("tabsTouch", json!({"tabId": b, "nowMs": 50_000})).await.unwrap();
    host.handle("tabsTouch", json!({"tabId": c, "nowMs": 10_000})).await.unwrap();
    let r = host.handle("tabsSweep", json!({"nowMs": 69_999})).await.unwrap();
    assert_eq!(r["closed"], json!([]));
    let r = host.handle("tabsSweep", json!({"nowMs": 70_000})).await.unwrap();
    assert_eq!(r["closed"], json!([c.clone()]));
    let note = host.handle("tabsClosedNote", json!({"tabId": c})).await.unwrap();
    assert!(note["message"].as_str().unwrap().contains("no agent used it for 1 minute"));
    assert!(tab_ids(&host).await.contains(&b));

    // A running control session on the owner's tabs keeps them.
    host.handle("tabsControl", json!({"sessions": [{"tabId": null, "threadId": "t1"}], "runningThreadIds": ["t1"]})).await.unwrap();
    let r = host.handle("tabsSweep", json!({"nowMs": 10_000_000})).await.unwrap();
    assert_eq!(r["closed"], json!([]));
    host.handle("tabsControl", json!({"sessions": []})).await.unwrap();
    // Lowering the limit closes what is free.
    let r = host.handle("tabsApplyLimit", json!({"agentTabLimit": 0, "nowMs": 10_000_000})).await.unwrap();
    assert_eq!(r["closed"], json!([b]));
    host.shutdown().await;
}
