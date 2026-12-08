//! Tauri 2 shell spike. Hosts the existing SolidJS renderer; `ipc_invoke` is the single command the
//! Electron-preload shim forwards every `ipcRenderer.invoke(channel, ...args)` to. In the real shell this
//! would dispatch into the Rust core (`codebot-core` crates); here it answers a few spike channels only.
#![allow(clippy::needless_pass_by_value)]

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

static STARTED: OnceLock<Instant> = OnceLock::new();

/// Renderer to Rust bridge: `channel` is the Electron IPC channel name, `args` the invoke arguments.
#[tauri::command]
fn ipc_invoke(app: AppHandle, channel: String, args: Vec<Value>) -> Result<Value, String> {
    match channel.as_str() {
        "spike:ping" => Ok(json!({ "pong": args.first().cloned().unwrap_or(Value::Null) })),
        "spike:emit" => {
            app.emit("codebot://ipc", json!({ "channel": "spike:event", "value": { "hello": "from rust" } }))
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        other => Err(format!("channel not implemented in the Rust spike: {other}")),
    }
}

/// Renderer reports probe results / first paint. Writes JSON next to `SPIKE_REPORT_DIR` when set.
#[tauri::command]
fn spike_report(kind: String, data: String) -> Result<Value, String> {
    let since_start_ms = STARTED.get().map_or(0, |t| t.elapsed().as_millis());
    eprintln!("[spike] {kind} at +{since_start_ms} ms: {} bytes", data.len());
    if let Ok(dir) = std::env::var("SPIKE_REPORT_DIR") {
        let path = PathBuf::from(dir).join(format!("{kind}.json"));
        let body = format!("{{\"since_process_start_ms\":{since_start_ms},\"data\":{data}}}");
        std::fs::write(path, body).map_err(|e| e.to_string())?;
    }
    if kind == "first-paint" && std::env::var("SPIKE_EXIT_AFTER_REPORT").is_ok() {
        std::process::exit(0);
    }
    Ok(json!({ "since_process_start_ms": since_start_ms }))
}

fn main() {
    let _ = STARTED.set(Instant::now());
    tauri::Builder::default()
        .setup(|app| {
            let mode = std::env::var("SPIKE_MODE").unwrap_or_else(|_| "mock".into());
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App(format!("index.html?mode={mode}").into()))
                .title("OpenBot Code (Tauri spike)")
                .inner_size(1280.0, 800.0)
                .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![ipc_invoke, spike_report])
        .run(tauri::generate_context!())
        .expect("error while running the Tauri shell spike");
}
