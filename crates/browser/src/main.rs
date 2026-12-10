//! `codebot-browser-host`: line-JSON server over stdin/stdout (see `host.rs`). Every request line gets exactly one reply,
//! also a line that is not JSON (with its id when one can be found), so the caller never waits for nothing.
mod line_json;

use codebot_browser::host::Host;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::mpsc,
    task::JoinSet,
};

const MAX_RUNNING: usize = 16;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let (out_tx, mut out_rx) = mpsc::channel::<Value>(256);
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(v) = out_rx.recv().await {
            let mut line = v.to_string();
            line.push('\n');
            if stdout.write_all(line.as_bytes()).await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });
    let host = Host::new(out_tx.clone());
    let mut input = BufReader::new(tokio::io::stdin());
    let mut buffer = Vec::new();
    let mut jobs: JoinSet<()> = JoinSet::new();
    let term = tokio::signal::ctrl_c();
    tokio::pin!(term);
    loop {
        buffer.clear();
        tokio::select! {
            _ = &mut term => break,
            // Bytes, not `lines()`: a line that is not UTF-8 must not end the host (it becomes U+FFFD).
            read = input.read_until(b'\n', &mut buffer) => match read { Ok(0) | Err(_) => break, Ok(_) => {} },
        };
        while jobs.try_join_next().is_some() {}
        let line = line_json::line_text(&buffer);
        if line.trim().is_empty() {
            continue;
        }
        let req = match line_json::parse_request(&line) {
            Ok(req) => req,
            Err((id, message)) => {
                if !id.is_null() {
                    let _ = out_tx.send(json!({"id": id, "ok": false, "error": {"code": "BAD_REQUEST", "message": message}})).await;
                }
                continue;
            }
        };
        let id = req["id"].clone();
        if jobs.len() >= MAX_RUNNING {
            let _ = out_tx.send(json!({"id": id, "ok": false, "error": {"code": "BUSY", "message": "too many running requests"}})).await;
            continue;
        }
        let (host, out) = (host.clone(), out_tx.clone());
        jobs.spawn(async move {
            let method = req["method"].as_str().unwrap_or("").to_string();
            let r = host.handle(&method, req["params"].clone()).await;
            let reply = match r {
                Ok(v) => json!({"id": id, "ok": true, "result": v}),
                Err(e) => {
                    let m = e.to_string();
                    let code = if m.starts_with("unknown method") {
                        "UNKNOWN_METHOD"
                    } else if m.starts_with(codebot_browser::download::NO_BROWSER) {
                        // The app asks the person whether to download Chrome Headless Shell (`downloadBrowser`).
                        "NO_BROWSER"
                    } else {
                        "BROWSER"
                    };
                    json!({"id": id, "ok": false, "error": {"code": code, "message": m}})
                }
            };
            let _ = out.send(reply).await;
        });
    }
    // Shutdown: stop requests, close the browser, flush output. A watchdog thread ends the process anyway.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(20));
        std::process::exit(2);
    });
    jobs.abort_all();
    while jobs.join_next().await.is_some() {}
    host.shutdown().await;
    drop(host);
    drop(out_tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
    std::process::exit(0);
}
