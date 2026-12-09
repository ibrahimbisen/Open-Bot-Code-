//! Endpoint glue: parses the bridge params, resolves the folders of a scope and calls the services.
//!
//! Params are the renderer request `{ serverId, payload }` plus two optional fields the TypeScript adapter
//! adds: `folders` (absolute folders of the agent: its working directory and extra folders) and `searchPath`
//! (the PATH to use for `git`). The agent list lives in TypeScript, so Rust cannot compute `folders` itself.
use crate::children::Children;
use crate::desktop::{Desktop, SystemDesktop};
use crate::error::{Error, Result, text};
use crate::file_map::FileMapRefresher;
use crate::files::{CreateInput, Files, ListInput, PathInput, RenameInput, Scope, WriteInput};
use crate::git::{CommitInput, DiffInput, Git, LogInput, SlowRefs, StatusInput};
use crate::local_server::{RestartTracker, RunningServer, SpawnSpec, find_free_port, port_is_open};
use crate::paths::{Root, resolve_roots};
use crate::watch::{Notification, Watchers};
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::{Call, EventSink, Registry};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;

const LOCAL_SERVER_ID: &str = "local";
const WATCH_SUBSCRIBER: &str = "main";

pub type FolderSource = Arc<dyn Fn(&str) -> Option<Vec<String>> + Send + Sync>;

pub struct WorkspaceConfig {
    pub git_command: String,
    pub desktop: Arc<dyn Desktop>,
    /// Used when a request carries no `folders`.
    pub folders: Option<FolderSource>,
    pub coalesce: Duration,
    /// Watch folders recursively (default: macOS and Windows only).
    pub recursive_watch: bool,
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self {
            git_command: "git".into(),
            desktop: Arc::new(SystemDesktop),
            folders: None,
            coalesce: Duration::from_millis(crate::watch::COALESCE_MS),
            recursive_watch: cfg!(any(target_os = "macos", windows)),
        }
    }
}

pub struct Workspace {
    config_folders: Option<FolderSource>,
    files: Files,
    git_command: String,
    slow_refs: SlowRefs,
    watchers: Watchers,
    sink: Arc<Mutex<Option<EventSink>>>,
    forwarder: Mutex<Option<JoinHandle<()>>>,
    file_map: FileMapRefresher,
    servers: tokio::sync::Mutex<HashMap<String, RunningServer>>,
    restarts: Mutex<RestartTracker>,
    children: Children,
}

#[derive(Deserialize)]
struct Envelope<T> {
    payload: T,
}

#[derive(Deserialize)]
struct Scoped<T> {
    scope: Scope,
    #[serde(flatten)]
    rest: T,
}

fn parse<T: DeserializeOwned>(value: &Value) -> Result<T> {
    serde_json::from_value(value.clone()).map_err(|e| Error::InvalidParams(e.to_string()))
}

fn payload<T: DeserializeOwned>(params: &Value) -> Result<T> {
    Ok(parse::<Envelope<T>>(params)?.payload)
}

fn out<T: serde::Serialize>(value: T) -> Result<Value> {
    serde_json::to_value(value).map_err(|e| Error::Other(e.to_string()))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|e| Error::Other(format!("The file task failed: {e}")))?
}

impl Workspace {
    /// Must be called inside a tokio runtime.
    pub fn new(config: WorkspaceConfig) -> Arc<Self> {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Notification>(64);
        let sink: Arc<Mutex<Option<EventSink>>> = Arc::default();
        let forward_sink = sink.clone();
        let forwarder = tokio::spawn(async move {
            while let Some(note) = rx.recv().await {
                let target = forward_sink.lock().unwrap().clone();
                let Some(target) = target else { continue };
                let scope = note.key.strip_prefix("agent:").unwrap_or(&note.key);
                let mut body = serde_json::to_value(&note.change).unwrap_or(Value::Null);
                if let Some(map) = body.as_object_mut() {
                    map.insert("serverId".into(), json!(LOCAL_SERVER_ID));
                    map.insert("scope".into(), json!({ "agentId": scope }));
                }
                target.emit("explorer:changed", body).await;
            }
        });
        Arc::new(Self {
            config_folders: config.folders,
            files: Files { desktop: config.desktop },
            git_command: config.git_command,
            slow_refs: SlowRefs::default(),
            watchers: Watchers::with_options(tokio::runtime::Handle::current(), tx, config.recursive_watch, config.coalesce),
            sink,
            forwarder: Mutex::new(Some(forwarder)),
            file_map: FileMapRefresher::default(),
            servers: tokio::sync::Mutex::new(HashMap::new()),
            restarts: Mutex::new(RestartTracker::default()),
            children: Children::default(),
        })
    }

    /// Stops watchers, background refreshes and local server children. Call before the process exits.
    pub async fn close(&self) {
        self.watchers.close();
        self.file_map.close();
        if let Some(handle) = self.forwarder.lock().unwrap().take() {
            handle.abort();
        }
        let servers: Vec<RunningServer> = self.servers.lock().await.drain().map(|(_, s)| s).collect();
        for mut server in servers {
            server.stop(crate::local_server::STOP_GRACE).await;
        }
        self.children.close(crate::local_server::STOP_GRACE).await;
    }

    fn folders_for(&self, params: &Value, agent_id: &str) -> Result<Vec<String>> {
        if let Some(list) = params.get("folders").and_then(Value::as_array) {
            return Ok(list.iter().filter_map(Value::as_str).map(str::to_owned).collect());
        }
        self.config_folders.as_ref().and_then(|f| f(agent_id)).ok_or_else(|| Error::Other(text::UNKNOWN_AGENT.to_owned()))
    }

    async fn roots_of(&self, params: &Value, agent_id: &str) -> Result<Vec<Root>> {
        let folders = self.folders_for(params, agent_id)?;
        blocking(move || Ok(resolve_roots(&folders))).await
    }

    fn git(&self, params: &Value) -> Git {
        Git::new(self.git_command.clone(), params.get("searchPath").and_then(Value::as_str).map(str::to_owned), self.slow_refs.clone())
    }

    pub async fn call(self: &Arc<Self>, call: Call) -> Result<Value> {
        let params = call.params;
        match call.method.as_str() {
            "explorer:roots" => {
                let scope: Scope = payload(&params)?;
                let roots = self.roots_of(&params, &scope.agent_id).await?;
                out(self.files.roots(roots))
            }
            "explorer:list" => self.scoped(&params, |files, roots, input: ListInput, _| files.list(roots, &input)).await,
            "explorer:stat" => self.scoped(&params, |files, roots, input: PathInput, _| files.stat(roots, &input)).await,
            "explorer:read" => self.scoped(&params, |files, roots, input: PathInput, scope| files.read(roots, &input, scope)).await,
            "explorer:write" => self.scoped(&params, |files, roots, input: WriteInput, _| files.write(roots, &input)).await,
            "explorer:create" => self.scoped(&params, |files, roots, input: CreateInput, _| files.create(roots, &input)).await,
            "explorer:rename" => self.scoped(&params, |files, roots, input: RenameInput, _| files.rename(roots, &input)).await,
            "explorer:trash" => self.scoped(&params, |files, roots, input: PathInput, _| files.trash(roots, &input)).await,
            "explorer:reveal" => self.scoped(&params, |files, roots, input: PathInput, _| files.reveal(roots, &input)).await,
            "explorer:watch" => {
                #[derive(Deserialize)]
                struct Watch {
                    scope: Scope,
                    expanded: Vec<String>,
                }
                let input: Watch = payload(&params)?;
                *self.sink.lock().unwrap() = Some(call.events.clone());
                let roots = self.roots_of(&params, &input.scope.agent_id).await?;
                let paths: Vec<String> = roots.into_iter().map(|r| r.path).collect();
                let watchers = self.watchers.clone();
                let key = format!("agent:{}", input.scope.agent_id);
                blocking(move || {
                    watchers.subscribe(&key, WATCH_SUBSCRIBER, &paths, &input.expanded);
                    Ok(())
                })
                .await?;
                Ok(Value::Null)
            }
            "explorer:unwatch" => {
                let scope: Scope = payload(&params)?;
                let watchers = self.watchers.clone();
                blocking(move || {
                    watchers.unsubscribe(&format!("agent:{}", scope.agent_id), WATCH_SUBSCRIBER);
                    Ok(())
                })
                .await?;
                Ok(Value::Null)
            }
            "explorer:git-status" => {
                let input: Scoped<StatusInput> = payload(&params)?;
                let roots = self.roots_of(&params, &input.scope.agent_id).await?;
                out(self.git(&params).status(&roots, &input.rest).await?)
            }
            "explorer:git-log" => {
                let input: Scoped<LogInput> = payload(&params)?;
                let roots = self.roots_of(&params, &input.scope.agent_id).await?;
                out(self.git(&params).log(&roots, &input.rest).await?)
            }
            "explorer:git-commit-files" => {
                let input: Scoped<CommitInput> = payload(&params)?;
                let roots = self.roots_of(&params, &input.scope.agent_id).await?;
                out(self.git(&params).commit_files(&roots, &input.rest).await?)
            }
            "explorer:git-diff" => {
                let input: Scoped<DiffInput> = payload(&params)?;
                let roots = self.roots_of(&params, &input.scope.agent_id).await?;
                out(self.git(&params).diff(&roots, &input.rest).await?)
            }
            "workspace:file-map.refresh" => {
                #[derive(Deserialize)]
                struct Input {
                    root: String,
                }
                let input: Input = parse(&params)?;
                Ok(json!({ "exists": self.file_map.refresh(&input.root).await }))
            }
            "workspace:file-map.build" => {
                #[derive(Deserialize)]
                struct Input {
                    root: String,
                }
                let input: Input = parse(&params)?;
                let text = blocking(move || Ok(crate::file_map::build_map(std::path::Path::new(&input.root)))).await?;
                Ok(json!({ "text": text }))
            }
            "workspace:port.free" => Ok(json!({ "port": find_free_port().await? })),
            "workspace:port.open" => {
                #[derive(Deserialize)]
                struct Input {
                    port: u16,
                    #[serde(rename = "timeoutMs", default)]
                    timeout_ms: Option<u64>,
                }
                let input: Input = parse(&params)?;
                Ok(json!({ "open": port_is_open(input.port, Duration::from_millis(input.timeout_ms.unwrap_or(500))).await }))
            }
            "workspace:local-server.start" => self.start_server(&params).await,
            "workspace:local-server.stop" => {
                #[derive(Deserialize)]
                struct Input {
                    id: String,
                    #[serde(rename = "graceMs", default)]
                    grace_ms: Option<u64>,
                }
                let input: Input = parse(&params)?;
                let server = self.servers.lock().await.remove(&input.id);
                let stopped = server.is_some();
                if let Some(mut server) = server {
                    server.stop(Duration::from_millis(input.grace_ms.unwrap_or(6_000))).await;
                }
                self.restarts.lock().unwrap().forget(&input.id);
                Ok(json!({ "stopped": stopped }))
            }
            "workspace:local-server.send" => {
                #[derive(Deserialize)]
                struct Input {
                    id: String,
                    command: Value,
                }
                let input: Input = parse(&params)?;
                let mut servers = self.servers.lock().await;
                let server = servers.get_mut(&input.id).ok_or_else(|| Error::Other("The server is not running.".into()))?;
                server.send(&input.command).await?;
                Ok(Value::Null)
            }
            "workspace:local-server.status" => {
                #[derive(Deserialize)]
                struct Input {
                    id: String,
                }
                let input: Input = parse(&params)?;
                let mut servers = self.servers.lock().await;
                let exited = servers.get_mut(&input.id).and_then(RunningServer::try_exit);
                if let Some(status) = exited {
                    servers.remove(&input.id);
                    let delay = self.restarts.lock().unwrap().on_exit(&input.id, Instant::now());
                    return Ok(json!({ "running": false, "exitCode": status.code(), "restartInMs": delay.map(|d| d.as_millis() as u64) }));
                }
                Ok(match servers.get(&input.id) {
                    Some(server) => json!({ "running": true, "pid": server.pid(), "ready": server.ready, "working": server.working_agents() }),
                    None => json!({ "running": false }),
                })
            }
            method if crate::children::METHODS.contains(&method) => self.children.call(method, &params, &call.events).await,
            other => Err(Error::Other(format!("Unknown workspace method {other}."))),
        }
    }

    async fn start_server(&self, params: &Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct Input {
            id: String,
            executable: String,
            #[serde(default)]
            args: Vec<String>,
            env: HashMap<String, String>,
            #[serde(rename = "readyTimeoutMs", default)]
            ready_timeout_ms: Option<u64>,
        }
        let input: Input = parse(params)?;
        if self.servers.lock().await.contains_key(&input.id) {
            return Err(Error::Other("The server is already running.".into()));
        }
        let spec = SpawnSpec {
            executable: input.executable,
            args: input.args,
            env: input.env,
            ready_timeout: Duration::from_millis(input.ready_timeout_ms.unwrap_or(crate::local_server::READY_TIMEOUT.as_millis() as u64)),
        };
        let server = RunningServer::start(spec).await.map_err(|e| Error::Other(e.to_string()))?;
        let result = json!({ "ready": server.ready, "pid": server.pid() });
        self.servers.lock().await.insert(input.id, server);
        Ok(result)
    }

    async fn scoped<I, R>(self: &Arc<Self>, params: &Value, run: impl FnOnce(&Files, &[Root], I, &Scope) -> Result<R> + Send + 'static) -> Result<Value>
    where
        I: DeserializeOwned + Send + 'static,
        R: serde::Serialize + Send + 'static,
    {
        let input: Scoped<I> = payload(params)?;
        let roots = self.roots_of(params, &input.scope.agent_id).await?;
        let files = self.files.clone();
        let result = blocking(move || run(&files, &roots, input.rest, &input.scope)).await?;
        out(result)
    }
}

/// Registers every `explorer:*` and `workspace:*` endpoint of this crate.
pub fn register(registry: &mut Registry, workspace: Arc<Workspace>) {
    const METHODS: [&str; 28] = [
        "explorer:roots",
        "explorer:list",
        "explorer:stat",
        "explorer:read",
        "explorer:write",
        "explorer:create",
        "explorer:rename",
        "explorer:trash",
        "explorer:reveal",
        "explorer:watch",
        "explorer:unwatch",
        "explorer:git-status",
        "explorer:git-log",
        "explorer:git-commit-files",
        "explorer:git-diff",
        "workspace:file-map.refresh",
        "workspace:file-map.build",
        "workspace:port.free",
        "workspace:port.open",
        "workspace:local-server.start",
        "workspace:local-server.stop",
        "workspace:local-server.send",
        "workspace:local-server.status",
        crate::children::SPAWN,
        crate::children::WRITE,
        crate::children::END_INPUT,
        crate::children::KILL,
        "workspace:ping",
    ];
    for method in METHODS {
        if method == "workspace:ping" {
            continue;
        }
        let workspace = workspace.clone();
        registry.register(method, move |call| {
            let workspace = workspace.clone();
            async move { workspace.call(call).await.map_err(RpcError::from) }
        });
    }
}

impl Workspace {
    #[doc(hidden)]
    pub fn watcher_count_for_tests(&self) -> usize {
        self.watchers.watcher_count()
    }
}
