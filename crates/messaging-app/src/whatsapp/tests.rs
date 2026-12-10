//! Replays tests/fixtures/whatsapp-ipc.json against the Rust channels. tools/record-whatsapp-ipc.ts recorded it from
//! the Electron handlers of the 32 WhatsApp channels over the TypeScript `MessagingService` and `WhatsAppConnect`;
//! each step keeps the answer (or the error's text and reference), the remote calls it made and the state after it.
//!
//! The doubles here are the Rust side of the recorder's fakes: the messaging store (the seeded connections; the
//! senders in the memory store, which keeps the ordering of the SQL), the history (it notes `forget`), the agents,
//! the credential file (with a fake cipher) and the remote servers (canned answers per route). The WhatsApp runtime
//! is the real one on a temporary folder, with a dialer that only reaches a closed local port. The recorder's
//! runtime cannot open a store; here nothing opens one, except a new link in the scenario "link", which fails the
//! same way because its folder is a file there (so its stores and files are the seeded ones, which nothing deletes).
use super::*;
use async_trait::async_trait;
use codebot_app_services::{AgentService, AppServices, RemoteRequestInit, RemoteServers, ServiceError};
use codebot_messaging::direct::vault::MemoryVault;
use codebot_messaging::history::{MemoryHistoryStore, ThreadedEntry};
use codebot_messaging::host::MessagingHost;
use codebot_messaging::store::{
    AllowedRole, AllowedSender, ConnectionChanges, ConnectionRecord, Link, LinkInput, MemoryMessagingStore, Ping,
    PingInput, SenderKind, StoreError,
};
use codebot_messaging::types::{ContextEntry, HistoryFilter, Platform};
use codebot_whatsapp::app::runtime::RuntimeOptions;
use codebot_whatsapp::media::MediaHttp;
use codebot_whatsapp::noise::WA_CERT_PUBLIC_KEY;
use codebot_whatsapp::session::Timings;
use codebot_whatsapp::store::system_clock;
use codebot_whatsapp::ws::WsDialer;
use regex::Regex;
use serde_json::Map;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

use crate::app::MessagingAppConfig;

const FIXTURE: &str = include_str!("../../tests/fixtures/whatsapp-ipc.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).expect("the fixture is JSON")
}

// --- the doubles -----------------------------------------------------------------------------------------------------

/// The messaging store: the connections as seeded (their ids are the recorder's), the rest in the memory store.
#[derive(Default)]
struct FixtureStore {
    connections: Mutex<Vec<ConnectionRecord>>,
    inner: MemoryMessagingStore,
}

impl MessagingStore for FixtureStore {
    fn connections(&self) -> Vec<ConnectionRecord> {
        self.connections.lock().unwrap().clone()
    }
    fn connection_for_workspace(&self, platform: Platform, workspace_id: &str) -> Option<ConnectionRecord> {
        self.connections().into_iter().find(|record| record.platform == platform && record.workspace_id == workspace_id)
    }
    fn connection(&self, connection_id: &str) -> Option<ConnectionRecord> {
        self.connections().into_iter().find(|record| record.connection_id == connection_id)
    }
    fn ensure_connection(&self, platform: Platform, workspace_id: &str, name: &str) -> Result<ConnectionRecord, StoreError> {
        if let Some(record) = self.connection_for_workspace(platform, workspace_id) {
            return Ok(record);
        }
        let mut connections = self.connections.lock().unwrap();
        let record = ConnectionRecord {
            connection_id: format!("messaging-new-{}", connections.len() + 1),
            platform,
            workspace_id: workspace_id.to_owned(),
            workspace_name: name.to_owned(),
            enabled: false,
            bot_user_id: None,
            app_id: None,
            orchestrator_agent_id: None,
            last_error_code: None,
        };
        connections.push(record.clone());
        Ok(record)
    }
    fn update_connection(&self, connection_id: &str, changes: ConnectionChanges) {
        let mut connections = self.connections.lock().unwrap();
        let Some(record) = connections.iter_mut().find(|record| record.connection_id == connection_id) else { return };
        if let Some(value) = changes.enabled {
            record.enabled = value;
        }
        if let Some(value) = changes.workspace_name {
            record.workspace_name = value;
        }
        if let Some(value) = changes.bot_user_id {
            record.bot_user_id = value;
        }
        if let Some(value) = changes.app_id {
            record.app_id = value;
        }
        if let Some(value) = changes.orchestrator_agent_id {
            record.orchestrator_agent_id = value;
        }
        if let Some(value) = changes.last_error_code {
            record.last_error_code = value;
        }
    }
    fn allowed_roles(&self, connection_id: &str) -> Vec<AllowedRole> {
        self.inner.allowed_roles(connection_id)
    }
    fn replace_allowed_roles(&self, connection_id: &str, roles: &[AllowedRole]) {
        self.inner.replace_allowed_roles(connection_id, roles);
    }
    fn allowed_senders(&self, connection_id: &str) -> Vec<AllowedSender> {
        self.inner.allowed_senders(connection_id)
    }
    fn set_allowed_sender_read_only(&self, connection_id: &str, sender_id: &str, read_only: bool) -> bool {
        self.inner.set_allowed_sender_read_only(connection_id, sender_id, read_only)
    }
    fn add_allowed_sender(&self, connection_id: &str, id: &str, kind: SenderKind, name: &str) {
        self.inner.add_allowed_sender(connection_id, id, kind, name);
    }
    fn remove_allowed_sender(&self, connection_id: &str, sender_id: &str) {
        self.inner.remove_allowed_sender(connection_id, sender_id);
    }
    fn save_pings(&self, input: &PingInput) {
        self.inner.save_pings(input);
    }
    fn pings(&self, connection_id: &str, platform_channel_id: &str, thread_key: &str) -> Vec<Ping> {
        self.inner.pings(connection_id, platform_channel_id, thread_key)
    }
    fn link(&self, link_id: &str) -> Option<Link> {
        self.inner.link(link_id)
    }
    fn link_by_key(&self, connection_id: &str, platform_channel_id: &str, thread_key: &str) -> Option<Link> {
        self.inner.link_by_key(connection_id, platform_channel_id, thread_key)
    }
    fn link_for_thread(&self, thread_id: &str) -> Option<Link> {
        self.inner.link_for_thread(thread_id)
    }
    fn links(&self, agent_id: &str) -> Vec<Link> {
        self.inner.links(agent_id)
    }
    fn execution_threads(&self) -> Vec<(String, String)> {
        self.inner.execution_threads()
    }
    fn ensure_link(&self, input: &LinkInput) -> Result<Link, StoreError> {
        self.inner.ensure_link(input)
    }
    fn touch(&self, link_id: &str, history_cursor: Option<&str>) {
        self.inner.touch(link_id, history_cursor);
    }
    fn delete_for_agent(&self, agent_id: &str) -> Result<Vec<String>, codebot_messaging::store::StoreError> {
        self.inner.delete_for_agent(agent_id)
    }
    fn restore_orchestrator(&self, agent_id: &str, connection_ids: &[String]) {
        self.inner.restore_orchestrator(agent_id, connection_ids);
    }
    fn thread_ids_for_agent(&self, agent_id: &str) -> Vec<String> {
        self.inner.thread_ids_for_agent(agent_id)
    }
}

/// The history: the memory store, and the connections it forgot.
#[derive(Default)]
struct HistorySpy {
    inner: MemoryHistoryStore,
    forgotten: Mutex<Vec<String>>,
}

impl MessagingHistoryStore for HistorySpy {
    fn save(&self, connection_id: &str, channel: &str, thread_key: &str, author_id: &str, entry: &ContextEntry, saved_at: &str) -> bool {
        self.inner.save(connection_id, channel, thread_key, author_id, entry, saved_at)
    }
    fn between(&self, connection_id: &str, channel: &str, thread_key: &str, after_id: Option<&str>, before_id: &str) -> Vec<ContextEntry> {
        self.inner.between(connection_id, channel, thread_key, after_id, before_id)
    }
    fn latest(&self, connection_id: &str, channel: &str, limit: usize) -> Vec<ThreadedEntry> {
        self.inner.latest(connection_id, channel, limit)
    }
    fn recent(&self, connection_id: &str, channel: &str, thread_key: Option<&str>, limit: usize, filter: &HistoryFilter) -> Vec<ContextEntry> {
        self.inner.recent(connection_id, channel, thread_key, limit, filter)
    }
    fn save_file_path(&self, connection_id: &str, channel: &str, message_id: &str, file_id: &str, path: &str, size: u64) -> bool {
        self.inner.save_file_path(connection_id, channel, message_id, file_id, path, size)
    }
    fn saved_file(&self, connection_id: &str, channel: &str, message_id: &str, file_id: &str) -> Option<String> {
        self.inner.saved_file(connection_id, channel, message_id, file_id)
    }
    fn prune(&self, saved_before: &str) -> Vec<String> {
        self.inner.prune(saved_before)
    }
    fn forget_message(&self, connection_id: &str, channel: &str, message_id: &str, author_id: &str) -> Vec<String> {
        self.inner.forget_message(connection_id, channel, message_id, author_id)
    }
    fn edit_message(&self, connection_id: &str, channel: &str, message_id: &str, author_id: &str, text: &str) {
        self.inner.edit_message(connection_id, channel, message_id, author_id, text);
    }
    fn trim_files(&self, connection_id: &str, max_bytes: u64) -> Vec<String> {
        self.inner.trim_files(connection_id, max_bytes)
    }
    fn forget(&self, connection_id: &str) -> Vec<String> {
        self.forgotten.lock().unwrap().push(connection_id.to_owned());
        self.inner.forget(connection_id)
    }
}

/// The agents: their ids; `deleteAgent` removes one.
#[derive(Default)]
struct FakeAgents(Mutex<BTreeSet<String>>);

#[async_trait]
impl AgentService for FakeAgents {
    async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(self.0.lock().unwrap().iter().map(|id| json!({ "id": id, "name": id })).collect())
    }
    async fn delete_agent(&self, agent_id: &str) -> Result<(), ServiceError> {
        self.0.lock().unwrap().remove(agent_id);
        Ok(())
    }
}

/// The remote servers: the capabilities and the answers by route (`{ $fail: { status, message, code } }` fails as a
/// `RemoteRequestError`, whose reference is `http/<status>[/<code>]`); every request is noted.
#[derive(Default)]
struct FakeServers {
    capabilities: HashSet<String>,
    answers: Map<String, Value>,
    requests: Mutex<Vec<Value>>,
}

#[async_trait]
impl RemoteServers for FakeServers {
    async fn supports_capability(&self, _server_id: &str, capability: &str) -> bool {
        self.capabilities.contains(capability)
    }
    async fn request(&self, server_id: &str, path: &str, init: RemoteRequestInit) -> Result<Value, ServiceError> {
        self.requests.lock().unwrap().push(json!({
            "serverId": server_id,
            "path": path,
            "method": init.method.as_deref().unwrap_or("GET"),
            "body": init.body.unwrap_or(Value::Null),
        }));
        let answer = self.answers.get(path).cloned().unwrap_or(Value::Null);
        if let Some(fail) = answer.get("$fail") {
            let status = fail["status"].as_u64().unwrap_or_default();
            let reference = match fail.get("code").and_then(Value::as_str) {
                Some(code) => format!("http/{status}/{code}"),
                None => format!("http/{status}"),
            };
            return Err(ServiceError::with_reference(fail["message"].as_str().unwrap_or_default(), reference));
        }
        Ok(answer)
    }
}

// --- the environment -------------------------------------------------------------------------------------------------

struct Env {
    app: Arc<MessagingApp>,
    store: Arc<FixtureStore>,
    history: Arc<HistorySpy>,
    agents: Arc<FakeAgents>,
    servers: Arc<FakeServers>,
    root: PathBuf,
    /// The stores and files of a scenario whose WhatsApp folder is a file (nothing deletes them there).
    fixed: Option<(Vec<String>, Vec<String>)>,
    _folder: tempfile::TempDir,
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

fn test_options(root: PathBuf) -> RuntimeOptions {
    RuntimeOptions {
        root,
        dialer: Arc::new(WsDialer::local("ws://127.0.0.1:9")),
        media: MediaHttp::default(),
        timings: Timings::default(),
        cert_root: WA_CERT_PUBLIC_KEY,
        fetch_version: None,
        clock: system_clock(),
    }
}

async fn environment(setup: &Value, remote: Option<&Value>, broken_root: bool) -> Env {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let user_data = folder.path().to_path_buf();
    let root = user_data.join("whatsapp");
    let stores = strings(setup.get("stores"));
    let files = strings(setup.get("files"));
    if broken_root {
        std::fs::write(&root, b"").unwrap();
    } else {
        std::fs::create_dir_all(root.join("files")).unwrap();
        for store_id in &stores {
            std::fs::write(root.join(format!("{store_id}.db")), b"").unwrap();
        }
        for connection_id in &files {
            let folder = root.join("files").join(connection_id);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("photo.jpg"), b"x").unwrap();
        }
    }

    let store = Arc::new(FixtureStore::default());
    for record in setup.get("connections").and_then(Value::as_array).into_iter().flatten() {
        let mut full = json!({
            "botUserId": null, "appId": null, "orchestratorAgentId": null, "lastErrorCode": null, "enabled": true,
        });
        for (key, value) in record.as_object().unwrap() {
            full[key] = value.clone();
        }
        store.connections.lock().unwrap().push(serde_json::from_value(full).expect("a connection record"));
    }
    for (connection_id, senders) in setup.get("senders").and_then(Value::as_object).into_iter().flatten() {
        for sender in senders.as_array().unwrap() {
            let kind = if sender["kind"] == "group" { SenderKind::Group } else { SenderKind::Contact };
            store.add_allowed_sender(connection_id, sender["id"].as_str().unwrap(), kind, sender["name"].as_str().unwrap());
        }
    }
    let history = Arc::new(HistorySpy::default());
    let agents = Arc::new(FakeAgents(Mutex::new(strings(setup.get("agents")).into_iter().collect())));
    let servers = Arc::new(FakeServers {
        capabilities: strings(remote.and_then(|remote| remote.get("capabilities"))).into_iter().collect(),
        answers: remote.and_then(|remote| remote.get("answers")).and_then(Value::as_object).cloned().unwrap_or_default(),
        requests: Mutex::default(),
    });
    let services = AppServices::default();
    services.install_agents(Arc::clone(&agents) as Arc<dyn AgentService>);
    services.install_servers(Arc::clone(&servers) as Arc<dyn RemoteServers>);

    let (host_events, _) = tokio::sync::mpsc::channel(16);
    let host = Arc::new(MessagingHost::new(host_events, Arc::new(MemoryVault::default()), None));
    let whatsapp = (setup.get("whatsapp") != Some(&Value::Bool(false))).then(|| {
        let (events, _) = tokio::sync::mpsc::channel(16);
        Arc::new(WhatsAppHost::new(events, None, Arc::new(test_options)))
    });
    let config = MessagingAppConfig {
        user_data,
        services,
        db: Arc::new(codebot_db::endpoints::MainDb::new(None)),
        host,
        whatsapp,
        cipher: Arc::new(codebot_services::FakeCipher { persist: true }),
    };
    let app = MessagingApp::with_stores(
        config,
        Arc::clone(&store) as Arc<dyn MessagingStore>,
        Arc::clone(&history) as Arc<dyn MessagingHistoryStore>,
    );
    // The recorder's agent service lets every agent be deleted.
    for agent in strings(setup.get("agents")) {
        app.bindings().test.deletable.lock().unwrap().insert(agent, Ok(()));
    }
    for (connection_id, values) in setup.get("credentials").and_then(Value::as_object).into_iter().flatten() {
        let values: HashMap<String, String> = serde_json::from_value(values.clone()).unwrap();
        app.credentials().set(connection_id, values).await.expect("the credentials are saved");
    }
    Env { app, store, history, agents, servers, root, fixed: broken_root.then_some((stores, files)), _folder: folder }
}

impl Env {
    /// The recorder's snapshot.
    fn snapshot(&self) -> Value {
        let connections = self.store.connections();
        let senders: Map<String, Value> = connections
            .iter()
            .map(|record| (record.connection_id.clone(), json!(self.store.allowed_senders(&record.connection_id))))
            .collect();
        let credentials: Map<String, Value> = self
            .app
            .credentials()
            .keys()
            .into_iter()
            .filter_map(|id| Some((id.clone(), json!(self.app.credentials().get(&id)?))))
            .collect();
        let (stores, files) = self.fixed.clone().unwrap_or_else(|| (self.stores(), self.files()));
        json!({
            "connections": connections,
            "senders": senders,
            "credentials": credentials,
            "stores": stores,
            "files": files,
            "forgotten": *self.history.forgotten.lock().unwrap(),
            "agents": self.agents.0.lock().unwrap().iter().collect::<Vec<_>>(),
        })
    }

    fn stores(&self) -> Vec<String> {
        let mut stores: Vec<String> = std::fs::read_dir(&self.root)
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.strip_suffix(".db").map(str::to_owned))
            .collect();
        stores.sort();
        stores
    }

    fn files(&self) -> Vec<String> {
        let mut files: Vec<String> = std::fs::read_dir(self.root.join("files"))
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().to_str().map(str::to_owned))
            .collect();
        files.sort();
        files
    }

    fn requests(&self) -> usize {
        self.servers.requests.lock().unwrap().len()
    }

    fn requests_since(&self, start: usize) -> Value {
        Value::Array(self.servers.requests.lock().unwrap()[start..].to_vec())
    }
}

// --- the replay ------------------------------------------------------------------------------------------------------

/// The pairing codes seen, in order (`<code1>`, ...), as the recorder names them.
#[derive(Default)]
struct Codes(Vec<String>);

impl Codes {
    fn see(&mut self, code: &str) {
        if !self.0.iter().any(|known| known == code) {
            self.0.push(code.to_owned());
        }
    }

    /// `normalize`: the times and the pairing codes as the recorder writes them.
    fn normalize(&self, value: &Value) -> Value {
        static ISO: std::sync::LazyLock<Regex> =
            std::sync::LazyLock::new(|| Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z").unwrap());
        let mut text = ISO.replace_all(&value.to_string(), "<time>").into_owned();
        for (index, code) in self.0.iter().enumerate() {
            text = text.replace(&format!("\"{code}\""), &format!("\"<code{}>\"", index + 1));
        }
        serde_json::from_str(&text).unwrap()
    }

    /// `resolve`: a `<codeN>` of a payload is the code.
    fn resolve(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => text
                .strip_prefix("<code")
                .and_then(|rest| rest.strip_suffix('>'))
                .and_then(|number| number.parse::<usize>().ok())
                .and_then(|number| self.0.get(number - 1))
                .map_or_else(|| value.clone(), |code| Value::String(code.clone())),
            Value::Array(items) => Value::Array(items.iter().map(|item| self.resolve(item)).collect()),
            Value::Object(fields) => {
                Value::Object(fields.iter().map(|(key, item)| (key.clone(), self.resolve(item))).collect())
            }
            other => other.clone(),
        }
    }
}

async fn call(app: &Arc<MessagingApp>, channel: &str, payload: &Value) -> Value {
    match channels::handle(app, channel, payload).await {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": { "message": error.message, "reference": error.reference } }),
    }
}

/// Runs the steps of a scenario; the differences from the recording, as text.
async fn replay(name: &str, env: &Env, steps: &[Value]) -> Vec<String> {
    let mut codes = Codes::default();
    let mut differences = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let mut compare = |what: &str, got: Value, want: &Value| {
            if &got != want {
                differences.push(format!("{name} #{index} {what}:\n  step: {step}\n  got:  {got}\n  want: {want}"));
            }
        };
        if let Some(pair) = step.get("pair") {
            let [workspace_id, sender_id, sender_name] =
                [0, 1, 2].map(|at| pair[at].as_str().unwrap_or_default().to_owned());
            let answer = env.app.whatsapp().and_then(|part| part.connect.pairing_of(&workspace_id, &sender_id, &sender_name));
            if let Some(answer) = &answer {
                codes.see(&answer.code);
            }
            let answer = answer.map_or(Value::Null, |answer| json!({ "code": answer.code, "created": answer.created }));
            compare("result", codes.normalize(&answer), &step["result"]);
            compare("state", codes.normalize(&env.snapshot()), &step["state"]);
            continue;
        }
        let channel = step["channel"].as_str().unwrap();
        let before = env.requests();
        let result = call(&env.app, channel, &codes.resolve(&step["payload"])).await;
        compare("result", codes.normalize(&result), &step["result"]);
        compare("requests", codes.normalize(&env.requests_since(before)), &step["requests"]);
        compare("state", codes.normalize(&env.snapshot()), &step["state"]);
    }
    differences
}

#[test]
fn the_channels_are_the_recorded_ones() {
    let fixture = fixture();
    assert_eq!(METHODS, strings(fixture.get("channels")).iter().map(String::as_str).collect::<Vec<_>>());
}

#[tokio::test]
async fn every_channel_is_registered() {
    let env = environment(&json!({}), None, false).await;
    let mut registry = Registry::new();
    register(&mut registry, &env.app);
    let mut methods: Vec<&str> = METHODS.to_vec();
    methods.sort_unstable();
    assert_eq!(registry.methods(), methods);
}

#[tokio::test]
async fn the_local_scenarios_answer_as_recorded() {
    let fixture = fixture();
    let mut differences = Vec::new();
    for scenario in fixture["scenarios"].as_array().unwrap() {
        let name = scenario["name"].as_str().unwrap();
        let env = environment(&scenario["setup"], None, name == "link").await;
        differences.extend(replay(name, &env, scenario["steps"].as_array().unwrap()).await);
        if let Some(part) = env.app.whatsapp() {
            part.stop().await;
        }
    }
    assert!(differences.is_empty(), "{} differences:\n{}", differences.len(), differences.join("\n"));
}

#[tokio::test]
async fn the_remote_halves_answer_as_recorded() {
    let fixture = fixture();
    let base = &fixture["scenarios"][0]["setup"];
    let mut differences = Vec::new();
    for (index, case) in fixture["remote"].as_array().unwrap().iter().enumerate() {
        let env = environment(base, Some(&case["setup"]), false).await;
        differences.extend(replay(&format!("remote {index}"), &env, std::slice::from_ref(case)).await);
    }
    assert!(differences.is_empty(), "{} differences:\n{}", differences.len(), differences.join("\n"));
}

#[tokio::test]
async fn the_remote_overview_fails_with_the_first_failed_call() {
    // The overview and a list fail: `Promise.all` rejects with the overview's error (it was asked first).
    let setup = json!({
        "capabilities": ["whatsapp-connector-v1", "whatsapp-working-message-v1"],
        "answers": {
            "/v1/admin/connectors/whatsapp/overview": { "$fail": { "status": 502, "message": "Bad gateway." } },
            "/v1/admin/connectors/whatsapp/working-message": { "$fail": { "status": 403, "message": "No.", "code": "forbidden" } },
        },
    });
    let env = environment(&json!({}), Some(&setup), false).await;
    let result = call(&env.app, "messaging:host-get-whatsapp-overview", &json!({ "serverId": "remote-1" })).await;
    assert_eq!(result, json!({ "error": { "message": "Bad gateway.", "reference": "http/502" } }));
}

#[tokio::test]
async fn a_disconnect_deletes_the_number_folder_and_reports_a_failure() {
    let setup = json!({
        "connections": [{ "connectionId": "messaging-wa-1", "platform": "whatsapp", "workspaceId": "15550001111", "workspaceName": "Ann" }],
        "credentials": { "messaging-wa-1": { "whatsappStoreKey": "a2V5", "storeId": "store-1" } },
        "stores": ["store-1"],
        "files": ["messaging-wa-1"],
    });
    let env = environment(&setup, None, false).await;
    // A folder that cannot be deleted: the files of the number are a folder in a folder without write access.
    let files = env.root.join("files").join("messaging-wa-1");
    std::fs::create_dir_all(files.join("inner")).unwrap();
    std::fs::write(files.join("inner").join("a.jpg"), b"x").unwrap();
    let locked = files.join("inner");
    set_mode(&locked, 0o555);
    let result = call(&env.app, "messaging:disconnect-whatsapp-number", &json!({ "workspaceId": "15550001111" })).await;
    set_mode(&locked, 0o755);
    if std::fs::metadata(&locked).is_ok() && result.get("error").is_some() {
        // The store is gone, the history forgotten; the credentials stay (the failure ends the flow).
        assert_eq!(result["error"]["reference"], "errno/EACCES");
        assert_eq!(env.stores(), Vec::<String>::new());
        assert_eq!(*env.history.forgotten.lock().unwrap(), vec!["messaging-wa-1".to_owned()]);
        assert!(env.app.credentials().get("messaging-wa-1").is_some());
    } else {
        // Running with the rights to delete anything (root): the disconnect succeeds.
        assert_eq!(result, json!({ "ok": null }));
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

#[test]
fn the_unsupported_text_has_no_reference() {
    let error = AppError::new(crate::texts::CONNECTORS_UNSUPPORTED);
    assert_eq!(error.reference, None);
}
