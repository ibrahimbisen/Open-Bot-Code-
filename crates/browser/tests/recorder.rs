//! Recorder: screencast frames become a WebM file (helper tab + MediaRecorder), with the TS limits. Needs Chrome.
mod common;
use codebot_browser::{
    host::Host,
    recorder::{Limits, Recorder, StopReason},
    screencast::{Screencast, ScreencastOpts},
    tab::{DialogPolicy, WaitUntil},
};
use common::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::{broadcast, mpsc};

fn is_webm(path: &str) -> bool {
    std::fs::read(path)
        .map(|b| b.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]))
        .unwrap_or(false)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recording_through_the_host() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let root = temp_dir("rec-host");
    let (tx, mut rx) = mpsc::channel::<Value>(512);
    let events = Arc::new(std::sync::Mutex::new(vec![]));
    let ev2 = events.clone();
    tokio::spawn(async move {
        while let Some(v) = rx.recv().await {
            if v["payload"]["kind"] == "recording.state" {
                ev2.lock().unwrap().push(v["payload"].clone());
            }
        }
    });
    let host = Host::new(tx);
    host.handle("launch", json!({"profile": root.join("profile"), "chromeRoot": chrome_root(), "downloadDir": root.join("dl"), "recordingsDir": root.join("rec")})).await.unwrap();
    let mut tabs = vec![];
    for _ in 0..3 {
        let t = host
            .handle("openTab", json!({"url": "about:blank"}))
            .await
            .unwrap();
        let id = t["tabId"].as_str().unwrap().to_string();
        host.handle(
            "navigate",
            json!({"tabId": id, "url": file_url("anim"), "waitUntil": "load"}),
        )
        .await
        .unwrap();
        tabs.push(id);
    }
    host.handle("recordingStart", json!({"tabId": tabs[0]}))
        .await
        .unwrap();
    host.handle("recordingStart", json!({"tabId": tabs[1]}))
        .await
        .unwrap();
    let third = host
        .handle("recordingStart", json!({"tabId": tabs[2]}))
        .await
        .unwrap_err()
        .to_string();
    assert!(third.contains("At most 2 browser recordings"), "{third}");
    let again = host
        .handle("recordingStart", json!({"tabId": tabs[0]}))
        .await
        .unwrap_err()
        .to_string();
    assert!(again.contains("already has a recording"), "{again}");
    assert_eq!(
        host.handle("recordingActive", json!({"tabId": tabs[0]}))
            .await
            .unwrap()["recording"],
        json!(true)
    );
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let a = host
        .handle("recordingStop", json!({"tabId": tabs[0]}))
        .await
        .unwrap();
    assert_eq!(a["mimeType"], "video/webm");
    assert_eq!(a["stoppedReason"], "requested");
    assert!(a["bytes"].as_u64().unwrap() > 1000, "{a}");
    assert!(a["durationMs"].as_u64().unwrap() >= 2000, "{a}");
    assert!(is_webm(a["path"].as_str().unwrap()), "not a WebM file");
    assert_eq!(
        a["bytes"].as_u64().unwrap(),
        std::fs::metadata(a["path"].as_str().unwrap())
            .unwrap()
            .len()
    );
    let no = host
        .handle("recordingStop", json!({"tabId": tabs[0]}))
        .await
        .unwrap_err()
        .to_string();
    assert!(no.contains("not being recorded"), "{no}");
    // closing a recorded tab drops its recording
    host.handle("closeTab", json!({"tabId": tabs[1]}))
        .await
        .unwrap();
    assert_eq!(
        host.handle("recordingActive", json!({"tabId": tabs[1]}))
            .await
            .unwrap()["recording"],
        json!(false)
    );
    // a helper tab is never listed
    let listed = host.handle("tabs", json!({})).await.unwrap();
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .all(|t| !t["url"].as_str().unwrap_or("").contains("codebot-internal")),
        "{listed}"
    );
    host.shutdown().await;
    let states = events.lock().unwrap().clone();
    assert!(
        states.iter().any(|s| s["recording"] == json!(true))
            && states.iter().any(|s| s["recording"] == json!(false)),
        "{states:?}"
    );
    assert!(root.join("rec").read_dir().unwrap().count() >= 1);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duration_limit_ends_the_recording() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (b, root) = launch("rec-limit", DialogPolicy::Manual).await;
    let tab = b.open_tab("about:blank").await.unwrap();
    tab.navigate(&file_url("anim"), WaitUntil::Load, Duration::from_secs(20))
        .await
        .unwrap();
    let (ftx, _) = broadcast::channel(8);
    let tx2 = ftx.clone();
    let cast = Screencast::start(&tab, ScreencastOpts::default(), move |f| {
        let _ = tx2.send(Arc::new(f));
    })
    .await
    .unwrap();
    // Event based: the recorder reports "stopped" through its state hook, so the test does not depend on how
    // fast a loaded machine runs (no fixed sleep). The wait is long only to bound a recorder that never stops.
    let (stopped_tx, mut stopped_rx) = mpsc::unbounded_channel::<bool>();
    let rec = Recorder::new(
        root.join("rec"),
        Limits {
            max_ms: 1500,
            ..Limits::default()
        },
        move |_, recording| {
            let _ = stopped_tx.send(recording);
        },
    );
    rec.start(&b, tab.target_id(), ftx.subscribe(), None)
        .await
        .unwrap();
    assert_eq!(stopped_rx.recv().await, Some(true), "recording state announced");
    let ended = tokio::time::timeout(Duration::from_secs(90), stopped_rx.recv())
        .await
        .expect("the duration limit never ended the recording");
    assert_eq!(ended, Some(false));
    assert!(
        !rec.is_recording(tab.target_id()),
        "the limit should have ended it"
    );
    let a = rec
        .stop(tab.target_id(), StopReason::Requested)
        .await
        .unwrap_or_else(|e| panic!("the limit ended the recording but it left no video: {e}"));
    assert_eq!(a.stopped_reason, StopReason::DurationLimit);
    // It ran for the whole limit (not cut short); a slow machine may take longer, never shorter.
    assert!(a.duration_ms >= 1500 - 100, "stopped early: {} ms", a.duration_ms);
    assert!(is_webm(a.path.to_str().unwrap()));
    cast.stop().await;
    b.close().await;
    let _ = std::fs::remove_dir_all(root);
}
