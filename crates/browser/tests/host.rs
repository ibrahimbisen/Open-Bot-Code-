//! The line-JSON host binary end to end: launch, tab, navigate, snapshot, click, screencast events, close.
mod common;
use common::*;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_speaks_line_json() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let dir = temp_dir("host");
    let mut child = Command::new(env!("CARGO_BIN_EXE_codebot-browser-host"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next_id = 0;
    let mut events: Vec<Value> = vec![];

    async fn call(
        stdin: &mut tokio::process::ChildStdin,
        lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
        events: &mut Vec<Value>,
        id: &mut u64,
        method: &str,
        params: Value,
    ) -> Value {
        *id += 1;
        let line = format!(
            "{}\n",
            json!({"id": *id, "method": method, "params": params})
        );
        stdin.write_all(line.as_bytes()).await.unwrap();
        loop {
            let l = tokio::time::timeout(Duration::from_secs(40), lines.next_line())
                .await
                .expect("reply in time")
                .unwrap()
                .expect("host alive");
            let v: Value = serde_json::from_str(&l).unwrap();
            if v["id"] == json!(*id) {
                return v;
            }
            events.push(v);
        }
    }

    let r = call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "nope",
        json!({}),
    )
    .await;
    assert_eq!(r["error"]["code"], "UNKNOWN_METHOD");
    let r = call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "snapshot",
        json!({"tabId": "x"}),
    )
    .await;
    assert_eq!(r["ok"], false);
    let r = call(&mut stdin, &mut lines, &mut events, &mut next_id, "launch", json!({"profile": dir.join("profile"), "chromeRoot": chrome_root(), "downloadDir": dir.join("dl")})).await;
    assert_eq!(r["ok"], true, "{r}");
    let r = call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "openTab",
        json!({"url": file_url("12-actions")}),
    )
    .await;
    let tab = r["result"]["tabId"].as_str().unwrap().to_string();
    let r = call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "snapshot",
        json!({"tabId": tab}),
    )
    .await;
    let els = r["result"]["elements"].as_array().unwrap();
    let count = els.iter().find(|e| e["name"] == "Count").unwrap()["ref"].clone();
    let r = call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "click",
        json!({"tabId": tab, "ref": count}),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let r = call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "eval",
        json!({"tabId": tab, "expression": "document.getElementById('n').textContent"}),
    )
    .await;
    assert_eq!(r["result"]["value"], "1");
    let r = call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "screenshot",
        json!({"tabId": tab, "format": "png"}),
    )
    .await;
    assert!(r["result"]["data"].as_str().unwrap().starts_with("iVBOR"));
    let r = call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "screencastStart",
        json!({"tabId": tab}),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "navigate",
        json!({"tabId": tab, "url": file_url("anim")}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "screencastStop",
        json!({"tabId": tab}),
    )
    .await;
    let r = call(
        &mut stdin,
        &mut lines,
        &mut events,
        &mut next_id,
        "close",
        json!({}),
    )
    .await;
    assert_eq!(r["ok"], true);
    let kinds: Vec<String> = events
        .iter()
        .filter(|e| e["event"] == "browser")
        .map(|e| e["payload"]["kind"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(kinds.iter().any(|k| k == "screencast.frame"), "{kinds:?}");
    assert!(kinds.iter().any(|k| k == "tab.created"), "{kinds:?}");
    drop(stdin);
    let status = tokio::time::timeout(Duration::from_secs(25), child.wait())
        .await
        .expect("host exits when stdin closes")
        .unwrap();
    assert!(status.success());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        codebot_browser::launch::procs_for_profile(&dir.join("profile")).await,
        0
    );
    let _ = std::fs::remove_dir_all(dir);
}
