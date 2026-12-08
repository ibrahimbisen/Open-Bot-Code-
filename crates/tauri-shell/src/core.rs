//! In-process codebot-core: the same JSON-RPC server (`codebot_bridge::server::serve`) that the `codebot-core`
//! sidecar runs, started inside the shell on a private tokio runtime and joined to the shell by an in-memory pipe.
//!
//! Why in-process and not a child process (docs/rust-migration/runtime-pattern.md): the shell and the services are
//! one Rust program, so a pipe to a second process only adds a spawn and a copy. The wire is still the bridge
//! protocol (newline JSON frames, `$/cancel`, bounded queues, `shutdown`), so swapping to the sidecar later means
//! replacing the duplex stream with the child's stdio. Nothing in `ipc.rs` changes.
//!
//! Runtime rules followed: the services and the server are owned by this struct; `shutdown` closes the pipe,
//! stops the server, then closes the workspace; a watchdog thread ends the process when shutdown hangs.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::{Registry, ServerConfig, serve};
use codebot_workspace::{Workspace, WorkspaceConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>>>;

/// Called for every server event `(channel, payload)`; the shell turns it into the `codebot://ipc` Tauri event.
pub type EventHandler = Arc<dyn Fn(String, Value) + Send + Sync>;

pub struct Core {
    runtime: Runtime,
    workspace: Arc<Workspace>,
    writer: tokio::sync::Mutex<tokio::io::WriteHalf<DuplexStream>>,
    pending: Pending,
    next_id: AtomicU64,
    stop: CancellationToken,
    methods: Vec<String>,
}

/// Folders every agent scope resolves to. The shell has no agent list yet (it stays in TypeScript / mock), so all
/// scopes share the folders in `CODEBOT_TAURI_FOLDERS` (path list), else the current directory.
pub fn configured_folders() -> Vec<String> {
    match std::env::var_os("CODEBOT_TAURI_FOLDERS") {
        Some(list) => std::env::split_paths(&list).map(|p| p.to_string_lossy().into_owned()).filter(|p| !p.is_empty()).collect(),
        None => vec![std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).to_string_lossy().into_owned()],
    }
}

fn build_registry(workspace: Arc<Workspace>) -> (Registry, Vec<String>) {
    let mut registry = Registry::with_builtin();
    codebot_workspace::register(&mut registry, workspace);
    let mut methods: Vec<String> = ["ping", "echo"].map(String::from).to_vec();
    for method in ["explorer:roots", "explorer:list", "explorer:stat", "explorer:read", "explorer:write", "explorer:create",
        "explorer:rename", "explorer:trash", "explorer:reveal", "explorer:watch", "explorer:unwatch", "explorer:git-status",
        "explorer:git-log", "explorer:git-commit-files", "explorer:git-diff", "workspace:file-map.refresh",
        "workspace:file-map.build", "workspace:port.free", "workspace:port.open"]
    {
        methods.push(method.to_owned());
    }
    for method in codebot_catalog::dispatch::METHODS {
        methods.push((*method).to_owned());
        registry.register(method, move |call| async move {
            let method = call.method.clone();
            tokio::task::spawn_blocking(move || codebot_catalog::dispatch::call(&method, &call.params))
                .await
                .map_err(|e| RpcError::internal(e.to_string()))?
                .map_err(|e| RpcError::new(e.code, e.message))
        });
    }
    registry.register("os:notify.show", |call| async move {
        let request: codebot_os::notify::NotificationRequest =
            serde_json::from_value(call.params).map_err(|e| RpcError::invalid_params(e.to_string()))?;
        tokio::task::spawn_blocking(move || codebot_os::notify::show(&request))
            .await
            .map_err(|e| RpcError::internal(e.to_string()))?
            .map_err(|e| RpcError::internal(e.to_string()))?;
        Ok(Value::Null)
    });
    registry.register("os:notify.supported", |_| async { Ok(json!(codebot_os::notify::is_supported())) });
    registry.register("os:idle.seconds", |_| async {
        tokio::task::spawn_blocking(codebot_os::idle::idle_seconds)
            .await
            .map_err(|e| RpcError::internal(e.to_string()))?
            .map(|s| json!(s))
            .map_err(|e| RpcError::internal(e.to_string()))
    });
    methods.extend(["os:notify.show", "os:notify.supported", "os:idle.seconds"].map(String::from));
    (registry, methods)
}

impl Core {
    pub fn start(folders: Vec<String>, on_event: EventHandler) -> Arc<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().thread_name("codebot-core").build().expect("tokio runtime");
        let (client, server) = tokio::io::duplex(1 << 20);
        let stop = CancellationToken::new();
        let pending: Pending = Arc::default();
        let (workspace, registry, methods) = {
            let _guard = runtime.enter();
            let source: codebot_workspace::handlers::FolderSource = Arc::new(move |_agent| Some(folders.clone()));
            let workspace = Workspace::new(WorkspaceConfig { folders: Some(source), ..WorkspaceConfig::default() });
            let (registry, methods) = build_registry(workspace.clone());
            (workspace, registry, methods)
        };
        let (server_read, server_write) = tokio::io::split(server);
        let token = stop.clone();
        runtime.spawn(async move {
            let reason = serve(BufReader::new(server_read), server_write, registry, ServerConfig::default(), token).await;
            tracing::info!(?reason, "in-process core stopped");
        });
        let (client_read, client_write) = tokio::io::split(client);
        let reader_pending = pending.clone();
        runtime.spawn(async move {
            let mut lines = BufReader::new(client_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(frame) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(event) = frame.get("event").and_then(Value::as_str) {
                    on_event(event.to_owned(), frame.get("payload").cloned().unwrap_or(Value::Null));
                } else if let Some(id) = frame.get("id").and_then(Value::as_u64) {
                    let outcome = match frame.get("error") {
                        Some(error) => Err(serde_json::from_value(error.clone()).unwrap_or_else(|e| RpcError::internal(e.to_string()))),
                        None => Ok(frame.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    if let Some(tx) = reader_pending.lock().unwrap().remove(&id) {
                        let _ = tx.send(outcome);
                    }
                }
            }
        });
        Arc::new(Self { runtime, workspace, writer: tokio::sync::Mutex::new(client_write), pending, next_id: AtomicU64::new(1), stop, methods })
    }

    /// Methods the core answers; `ipc_invoke` uses this as its allow-list.
    pub fn has_method(&self, method: &str) -> bool {
        self.methods.iter().any(|m| m == method)
    }

    /// Sends one request and waits for the answer. Cancelling the returned future sends `$/cancel`.
    pub async fn request(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, RpcError> {
        let core = self.clone();
        let method = method.to_owned();
        // Run on the core runtime so the Tauri async runtime never blocks on it.
        self.runtime
            .spawn(async move { core.request_inner(&method, params).await })
            .await
            .map_err(|e| RpcError::internal(e.to_string()))?
    }

    async fn request_inner(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let mut frame = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params })).map_err(|e| RpcError::internal(e.to_string()))?;
        frame.push(b'\n');
        {
            let mut writer = self.writer.lock().await;
            if writer.write_all(&frame).await.is_err() || writer.flush().await.is_err() {
                self.pending.lock().unwrap().remove(&id);
                return Err(RpcError::internal("the in-process core is closed"));
            }
        }
        rx.await.unwrap_or_else(|_| Err(RpcError::internal("the in-process core stopped before answering")))
    }

    /// Stops the server, then the workspace (watchers, child processes). Ends the process if this hangs.
    pub fn shutdown(&self) {
        codebot_bridge::runtime::arm_watchdog(Duration::from_secs(8), 0);
        self.stop.cancel();
        let workspace = self.workspace.clone();
        self.runtime.block_on(async move {
            let _ = tokio::time::timeout(Duration::from_secs(4), workspace.close()).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core_for(dir: &std::path::Path) -> Arc<Core> {
        Core::start(vec![dir.to_string_lossy().into_owned()], Arc::new(|_, _| {}))
    }

    #[test]
    fn lists_real_files_through_the_in_process_bridge() {
        let dir = std::env::temp_dir().join(format!("codebot-tauri-core-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("readme.md"), "# hi\n").unwrap();
        let core = core_for(&dir);
        let root = dir.to_string_lossy().into_owned();
        let handle = core.runtime.handle().clone();
        let roots = handle.block_on(core.request("explorer:roots", json!({ "serverId": "local", "payload": { "agentId": "a" } }))).unwrap();
        assert_eq!(roots["roots"].as_array().unwrap().len(), 1);
        let listing = handle
            .block_on(core.request("explorer:list", json!({ "serverId": "local", "payload": { "scope": { "agentId": "a" }, "path": root } })))
            .unwrap();
        let names: Vec<&str> = listing["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["src", "readme.md"]);
        assert!(core.has_method("catalog:skills.slugify"));
        assert!(!core.has_method("workspace:local-server.start"));
        let slug = handle.block_on(core.request("catalog:skills.slugify", json!({ "name": "My Skill" }))).unwrap();
        assert!(slug.is_string() || slug.is_object(), "{slug}");
        let missing = handle.block_on(core.request("explorer:nope", json!({}))).unwrap_err();
        assert_eq!(missing.code, codebot_bridge::protocol::code::METHOD_NOT_FOUND);
        std::fs::remove_dir_all(&dir).ok();
    }
}
