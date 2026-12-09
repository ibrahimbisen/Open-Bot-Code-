//! Host `evaluate` (TS `BrowserCdpEngine.evaluate`) in a real Chrome: options and failure texts.
mod common;
use common::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::{Duration, Instant}};

async fn ask(host: &Arc<codebot_browser::host::Host>, tab: &str, expression: &str, options: Value) -> Result<Value, String> {
    let mut p = json!({"tabId": tab, "expression": expression});
    for (k, v) in options.as_object().cloned().unwrap_or_default() {
        p[k] = v;
    }
    host.handle("evaluate", p).await.map(|v| v["value"].clone()).map_err(|e| e.to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evaluate_options_and_texts() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (host, _root, _rx) = host("evaluate", json!({})).await;
    let (port, server) = serve().await;
    let url = format!("http://127.0.0.1:{port}/01-form.html");
    let tab = host.handle("openTab", json!({"url": url})).await.unwrap()["tabId"].as_str().unwrap().to_string();

    // Values, promises (awaited by default).
    assert_eq!(ask(&host, &tab, "1 + 1", json!({})).await, Ok(json!(2)));
    assert_eq!(ask(&host, &tab, "({a: [1, 'b', null]})", json!({})).await, Ok(json!({"a": [1, "b", null]})));
    assert_eq!(ask(&host, &tab, "Promise.resolve({n: 7})", json!({})).await, Ok(json!({"n": 7})));
    assert_eq!(ask(&host, &tab, "new Promise((r) => setTimeout(() => r('late'), 150))", json!({})).await, Ok(json!("late")));

    // awaitPromise false: a slow promise is not waited for.
    let start = Instant::now();
    let slow = ask(&host, &tab, "new Promise((r) => setTimeout(() => r('late'), 4000))", json!({"awaitPromise": false})).await;
    assert!(start.elapsed() < Duration::from_secs(3), "did not wait: {:?}", start.elapsed());
    assert_ne!(slow, Ok(json!("late")), "{slow:?}");

    // Exceptions and the TS text.
    let boom = ask(&host, &tab, "(() => { throw new Error('boom'); })()", json!({})).await.unwrap_err();
    assert!(boom.starts_with("Browser evaluation failed: Error: boom"), "{boom}");
    let reject = ask(&host, &tab, "Promise.reject(new Error('nope'))", json!({})).await.unwrap_err();
    assert!(reject.starts_with("Browser evaluation failed:") && reject.contains("nope"), "{reject}");

    // Timeout of the script itself (clamped to at least 1 ms, at most 30 s).
    let start = Instant::now();
    let spin = ask(&host, &tab, "while (true) {}", json!({"timeoutMs": 300})).await.unwrap_err();
    // Chrome ends a script that ran past `timeout` with a protocol error; TS passes it on as it is.
    assert_eq!(spin, "Internal error");
    assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
    // The page works after the script was stopped.
    assert_eq!(ask(&host, &tab, "2 * 3", json!({})).await, Ok(json!(6)));

    // undefined / not serializable.
    let not_json = "Browser evaluation result is not JSON-serializable.";
    assert_eq!(ask(&host, &tab, "undefined", json!({})).await, Err(not_json.into()));
    assert_eq!(ask(&host, &tab, "undefined", json!({"undefinedAsNull": true})).await, Ok(Value::Null));
    assert_eq!(ask(&host, &tab, "NaN", json!({})).await, Err(not_json.into()));
    assert_eq!(ask(&host, &tab, "10n", json!({})).await, Err(not_json.into()));
    // Chrome answers a function by value with an empty object (TS passes that on too).
    assert_eq!(ask(&host, &tab, "(() => 1)", json!({})).await, Ok(json!({})));

    // Size limit: default 64 KB, `maxBytes`, and the caller's note.
    let big = ask(&host, &tab, "'x'.repeat(5000)", json!({"maxBytes": 1024, "overflowNote": "Return less."})).await.unwrap_err();
    assert_eq!(big, "Browser evaluation result exceeds 1 KB (5002 bytes). Return less.");
    let default_big = ask(&host, &tab, "'x'.repeat(70000)", json!({})).await.unwrap_err();
    assert_eq!(default_big, "Browser evaluation result exceeds 64 KB (70002 bytes).");
    assert_eq!(ask(&host, &tab, "'x'.repeat(60000).length", json!({})).await, Ok(json!(60000)));

    // The older `eval` is unchanged: no options, no limit.
    let plain = host.handle("eval", json!({"tabId": tab, "expression": "'y'.repeat(70000).length"})).await.unwrap();
    assert_eq!(plain["value"], 70000);

    server.abort();
    host.handle("close", json!({})).await.ok();
}
