//! Tauri 2 shell. Hosts the existing SolidJS renderer; `ipc_invoke` is the single command the
//! Electron-preload shim forwards every `ipcRenderer.invoke(channel, ...args)` to. It forwards to the in-process codebot-core (explorer,
//! catalog and os services); the rest of the app stays on the preview mock for now.
#![allow(clippy::needless_pass_by_value)]

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use std::sync::Arc;

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};

mod core;
mod shell;
use core::Core;

static STARTED: OnceLock<Instant> = OnceLock::new();

/// Renderer to Rust bridge: `channel` is the Electron IPC channel name, `args` the invoke arguments.
/// Order: shell channels (windows, deep links), then the in-process core (explorer, catalog, os) when the channel is
/// in its allow-list, then the two spike channels. Everything else is rejected, never guessed.
#[tauri::command]
async fn ipc_invoke(app: AppHandle, core: State<'_, Arc<Core>>, channel: String, args: Vec<Value>) -> Result<Value, String> {
    let first = args.first().cloned().unwrap_or(Value::Null);
    if std::env::var_os("SPIKE_TRACE").is_some() {
        eprintln!("[ipc] {channel}");
    }
    match channel.as_str() {
        "spike:ping" => return Ok(json!({ "pong": first })),
        "spike:emit" => {
            app.emit("codebot://ipc", json!({ "channel": "spike:event", "value": { "hello": "from rust" } })).map_err(|e| e.to_string())?;
            return Ok(Value::Null);
        }
        "app:open-chat-window" => {
            let text = |key: &str| first.get(key).and_then(Value::as_str).map(str::to_owned);
            let (Some(server), Some(agent)) = (text("serverId"), text("agentId")) else {
                return Err("open-chat-window needs serverId and agentId".into());
            };
            return shell::open_chat_window(&app, &server, &agent).map(|()| Value::Null).map_err(|e| e.to_string());
        }
        "app:get-chat-windows" => return Ok(Value::Array(shell::chat_window_targets(&app))),
        "shell:take-pending-deep-links" => {
            return Ok(json!(app.state::<shell::DeepLinks>().take()));
        }
        _ => {}
    }
    if core.has_method(&channel) {
        return core.request(&channel, first).await.map_err(|e| e.message);
    }
    Err(format!("channel not implemented in the Rust shell: {channel}"))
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
    let mut builder = tauri::Builder::default();
    // Single instance must be the first plugin. A second launch (or a codebot:// click on Windows/Linux, which
    // starts a new process) hands its arguments to the running one, which shows the main window.
    builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
        shell::accept_deep_links(app, argv);
        let _ = shell::open_main_window(app);
    }));
    builder = builder.plugin(tauri_plugin_deep_link::init());
    let app = builder
        .setup(|app| {
            let handle = app.handle().clone();
            let events = handle.clone();
            let core = Core::start(
                core::configured_folders(),
                Arc::new(move |channel, value| {
                    let _ = events.emit("codebot://ipc", json!({ "channel": channel, "value": value }));
                }),
            );
            app.manage(core);
            app.manage(shell::DeepLinks::default());
            // macOS gets the scheme from the bundle (tauri.conf.json plugins.deep-link); Windows and Linux register it
            // at run time. Debug runs register too so `codebot://` links reach `cargo run`.
            #[cfg(any(target_os = "linux", windows))]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let _ = app.deep_link().register_all();
            }
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let links = handle.clone();
                app.deep_link().on_open_url(move |event| shell::accept_deep_links(&links, event.urls().iter().map(ToString::to_string)));
                if let Ok(Some(urls)) = app.deep_link().get_current() {
                    shell::accept_deep_links(&handle, urls.iter().map(ToString::to_string));
                }
            }
            shell::accept_deep_links(&handle, std::env::args().skip(1));
            shell::install_tray(&handle)?;
            shell::open_main_window(&handle)?;
            // Test hook (debug measurements and screenshots): run a script file in the main window after a delay.
            if let Some(path) = std::env::var_os("SPIKE_EVAL_FILE") {
                let target = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(8));
                    if let (Ok(code), Some(window)) = (std::fs::read_to_string(path), target.get_webview_window(shell::MAIN_LABEL)) {
                        let _ = window.eval(&code);
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![ipc_invoke, spike_report])
        .build(tauri::generate_context!())
        .expect("error while building the Tauri shell");
    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event
            && let Some(core) = handle.try_state::<Arc<Core>>()
        {
            core.shutdown();
        }
    });
}
