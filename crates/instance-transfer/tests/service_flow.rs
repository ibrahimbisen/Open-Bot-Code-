//! The service and the channels with fake app services: export (the save path only from the dialog), stage, and the
//! checks of apply (token, owner, keys, agent limit, fingerprint, version), the undo of a failed agent, copy and
//! show-export. Every folder is a temp folder; nothing outside it is read or written.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codebot_app_catalog::agent_text::{source_text, text};
use codebot_app_services::{AgentService, AppServices, AvatarImage, HostService, ServiceError, ShellEffects, SkillService};
use codebot_instance_transfer::handlers::InstanceTransferChannels;
use codebot_instance_transfer::service::{InstanceTransfer, InstanceTransferOptions};
use serde_json::{Value, json};

#[derive(Default)]
struct State {
    agents: Vec<Value>,
    memories: BTreeMap<String, Vec<Value>>,
    routines: BTreeMap<String, Vec<Value>>,
    next: u32,
    fail_memory: bool,
    deleted: Vec<String>,
}

struct Agents {
    root: PathBuf,
    state: Mutex<State>,
}

fn rejected() -> ServiceError {
    ServiceError::new("The fake refuses.")
}

#[async_trait]
impl AgentService for Agents {
    async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(self.state.lock().unwrap().agents.clone())
    }
    async fn create_agent_profile(&self, input: Value) -> Result<Value, ServiceError> {
        let mut state = self.state.lock().unwrap();
        state.next += 1;
        let id = format!("new-{}", state.next);
        let workspace = self.root.join(&id);
        std::fs::create_dir_all(&workspace).unwrap();
        let mut agent = input.clone();
        agent["id"] = json!(id);
        agent["workspacePath"] = json!(workspace.to_string_lossy());
        agent["notifications"] = json!(true);
        state.agents.push(agent.clone());
        Ok(agent)
    }
    async fn delete_agent(&self, agent_id: &str) -> Result<(), ServiceError> {
        let mut state = self.state.lock().unwrap();
        state.agents.retain(|agent| agent["id"] != agent_id);
        state.deleted.push(agent_id.to_owned());
        Ok(())
    }
    async fn update_agent(&self, input: Value, _: Option<&str>, _: bool) -> Result<Value, ServiceError> {
        let state = self.state.lock().unwrap();
        state.agents.iter().find(|agent| agent["id"] == input["agentId"]).cloned().ok_or_else(rejected)
    }
    async fn set_avatar(&self, agent_id: &str, _: Option<AvatarImage>) -> Result<Value, ServiceError> {
        self.state.lock().unwrap().agents.iter().find(|agent| agent["id"] == agent_id).cloned().ok_or_else(rejected)
    }
    async fn list_models(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(vec![json!({ "provider": "claude", "id": "claude-sonnet" })])
    }
    async fn providers_off(&self) -> Result<Vec<String>, ServiceError> {
        Ok(Vec::new())
    }
    async fn signed_in_providers(&self) -> Result<Vec<String>, ServiceError> {
        Ok(vec!["claude".to_owned()])
    }
    async fn list_memories(&self, agent_id: &str) -> Result<Vec<Value>, ServiceError> {
        Ok(self.state.lock().unwrap().memories.get(agent_id).cloned().unwrap_or_default())
    }
    async fn create_memory(&self, input: Value) -> Result<Value, ServiceError> {
        let mut state = self.state.lock().unwrap();
        if state.fail_memory {
            return Err(rejected());
        }
        let list = state.memories.entry(input["agentId"].as_str().unwrap().to_owned()).or_default();
        let memory = json!({ "id": format!("m{}", list.len()), "text": input["text"] });
        list.push(memory.clone());
        Ok(memory)
    }
    async fn memory_limit(&self) -> Result<u32, ServiceError> {
        Ok(10)
    }
    async fn initialize_memory_selection(&self, _: &str) -> Result<(), ServiceError> {
        Ok(())
    }
    async fn get_memory_selection(&self, _: &str) -> Result<Value, ServiceError> {
        Ok(json!({ "selections": [] }))
    }
    async fn list_routines(&self, agent_id: &str) -> Result<Vec<Value>, ServiceError> {
        Ok(self.state.lock().unwrap().routines.get(agent_id).cloned().unwrap_or_default())
    }
    async fn create_routine(&self, input: Value, _: Value) -> Result<Value, ServiceError> {
        let mut state = self.state.lock().unwrap();
        let list = state.routines.entry(input["agentId"].as_str().unwrap().to_owned()).or_default();
        let mut routine = input;
        routine["id"] = json!(format!("r{}", list.len()));
        routine["trigger"] = json!({ "kind": "schedule", "schedule": routine["schedule"] });
        list.push(routine.clone());
        Ok(routine)
    }
}

struct Skills;
#[async_trait]
impl SkillService for Skills {}

struct Host;
#[async_trait]
impl HostService for Host {}

#[derive(Default)]
struct Shell {
    save: Mutex<Option<PathBuf>>,
    open: Mutex<Option<PathBuf>>,
    dialogs: Mutex<u32>,
    shown: Mutex<Vec<PathBuf>>,
}

#[async_trait]
impl ShellEffects for Shell {
    async fn show_save_dialog(&self, _: Value) -> Result<Value, ServiceError> {
        *self.dialogs.lock().unwrap() += 1;
        Ok(match self.save.lock().unwrap().clone() {
            Some(path) => json!({ "canceled": false, "filePath": path.to_string_lossy() }),
            None => json!({ "canceled": true }),
        })
    }
    async fn show_open_dialog(&self, _: Value) -> Result<Value, ServiceError> {
        Ok(match self.open.lock().unwrap().clone() {
            Some(path) => json!({ "canceled": false, "filePaths": [path.to_string_lossy()] }),
            None => json!({ "canceled": true, "filePaths": [] }),
        })
    }
    async fn show_item_in_folder(&self, path: &Path) -> Result<(), ServiceError> {
        self.shown.lock().unwrap().push(path.to_owned());
        Ok(())
    }
}

struct World {
    agents: Arc<Agents>,
    shell: Arc<Shell>,
    channels: InstanceTransferChannels,
    service: Arc<InstanceTransfer>,
    shared: PathBuf,
    folder: PathBuf,
}

fn world(root: &Path, name: &str) -> World {
    let folder = root.join(name);
    let shared = folder.join("Shared");
    std::fs::create_dir_all(&shared).unwrap();
    let agents = Arc::new(Agents { root: folder.join("agents"), state: Mutex::new(State::default()) });
    let shell = Arc::new(Shell::default());
    let services = AppServices::not_ready();
    services.install_agents(agents.clone());
    services.install_skills(Arc::new(Skills));
    services.install_host(Arc::new(Host));
    services.install_shell(shell.clone());
    let service = Arc::new(InstanceTransfer::new(InstanceTransferOptions {
        services,
        shared_root: shared.clone(),
        upload_directory: None,
        app_version: "1.2.3".to_owned(),
    }));
    World { agents, shell, channels: InstanceTransferChannels::new(service.clone()), service, shared, folder }
}

/// An agent with a workspace file, a memory and a routine.
fn seed(world: &World, name: &str) -> String {
    let workspace = world.folder.join("agents").join(name);
    std::fs::create_dir_all(workspace.join("notes")).unwrap();
    std::fs::write(workspace.join("notes/a.txt"), "hello").unwrap();
    let id = format!("src-{name}");
    let mut state = world.agents.state.lock().unwrap();
    state.agents.push(json!({
        "id": id, "name": name, "title": "Helper", "description": "Does things.", "avatarSeed": "seed-1", "avatarHue": 30,
        "provider": "claude", "model": "claude-sonnet", "reasoningEffort": "high", "notifications": true,
        "workspacePath": workspace.to_string_lossy(),
    }));
    state.memories.insert(id.clone(), vec![json!({ "id": "m0", "text": "Likes tea." })]);
    state.routines.insert(id.clone(), vec![json!({
        "id": "r0", "name": "Daily", "instruction": "Check.", "active": true, "timezone": "Europe/Berlin",
        "trigger": { "kind": "schedule", "schedule": { "kind": "daily", "time": "09:30" } },
    })]);
    id
}

fn scoped(payload: Value) -> Value {
    json!({ "serverId": "local", "payload": payload })
}

async fn export(world: &World, ids: &[&str], target: &Path) -> Value {
    *world.shell.save.lock().unwrap() = Some(target.to_owned());
    let input = json!({ "agentIds": ids, "includeFiles": true, "includeSettings": false });
    world.channels.call("instance-transfer:export", scoped(input)).await.expect("export")
}

async fn choose(world: &World, path: &Path) -> Value {
    *world.shell.open.lock().unwrap() = Some(path.to_owned());
    world.channels.call("instance-transfer:choose", scoped(Value::Null)).await.expect("choose")
}

#[tokio::test]
async fn summary_counts_what_an_export_holds() {
    let root = tempfile::tempdir().unwrap();
    let world = world(root.path(), "a");
    seed(&world, "Ada");
    let summary = world.channels.call("instance-transfer:summary", scoped(Value::Null)).await.unwrap();
    let agent = &summary["agents"][0];
    assert_eq!((agent["fileCount"].as_u64(), agent["fileBytes"].as_u64()), (Some(1), Some(5)));
    assert_eq!((agent["routineCount"].as_u64(), agent["memoryCount"].as_u64(), agent["skillCount"].as_u64()), (Some(1), Some(1), Some(0)));
}

#[tokio::test]
async fn export_goes_only_where_the_dialog_says_and_a_cancel_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let world = world(root.path(), "a");
    let id = seed(&world, "Ada");
    // A refused export never asks for a place.
    let refused = world
        .channels
        .call("instance-transfer:export", scoped(json!({ "agentIds": ["nobody"], "includeFiles": true, "includeSettings": false })))
        .await;
    assert_eq!(refused.unwrap_err().message, text("error.import.agentNotInExport"));
    assert_eq!(*world.shell.dialogs.lock().unwrap(), 0);
    // A path in the call is not read: the harness test path decides.
    let target = root.path().join("out.zip");
    *world.shell.save.lock().unwrap() = Some(target.clone());
    let input = json!({ "agentIds": [id], "includeFiles": true, "includeSettings": false, "path": "/etc/never.zip" });
    let done = world.channels.call("instance-transfer:export", scoped(input)).await.unwrap();
    assert_eq!(done, json!({ "saved": true, "fileName": "out.zip", "warnings": [] }));
    assert!(target.is_file() && !Path::new("/etc/never.zip").exists());
    // A cancel gives the unsaved answer and writes nothing.
    *world.shell.save.lock().unwrap() = None;
    let input = json!({ "agentIds": [id], "includeFiles": false, "includeSettings": false });
    let canceled = world.channels.call("instance-transfer:export", scoped(input)).await.unwrap();
    assert_eq!(canceled, json!({ "saved": false, "fileName": null, "warnings": [] }));
}

#[tokio::test]
async fn show_export_reveals_only_a_finished_export() {
    let root = tempfile::tempdir().unwrap();
    let world = world(root.path(), "a");
    let id = seed(&world, "Ada");
    world.channels.call("instance-transfer:show-export", Value::Null).await.unwrap();
    assert!(world.shell.shown.lock().unwrap().is_empty());
    // A canceled export is not remembered.
    *world.shell.save.lock().unwrap() = None;
    let input = json!({ "agentIds": [id], "includeFiles": false, "includeSettings": false });
    world.channels.call("instance-transfer:export", scoped(input)).await.unwrap();
    world.channels.call("instance-transfer:show-export", Value::Null).await.unwrap();
    assert!(world.shell.shown.lock().unwrap().is_empty());
    let target = root.path().join("out.zip");
    export(&world, &[&id], &target).await;
    world.channels.call("instance-transfer:show-export", Value::Null).await.unwrap();
    assert_eq!(*world.shell.shown.lock().unwrap(), vec![target]);
}

async fn exported(root: &Path) -> (World, World, PathBuf, Value) {
    let source = world(root, "source");
    let id = seed(&source, "Ada");
    std::fs::write(source.shared.join("shared.txt"), "s").unwrap();
    let zip = root.join("transfer.zip");
    export(&source, &[&id], &zip).await;
    let target = world(root, "target");
    let preview = choose(&target, &zip).await;
    (source, target, zip, preview)
}

#[tokio::test]
async fn a_transfer_comes_back_whole() {
    let root = tempfile::tempdir().unwrap();
    let (_source, target, _zip, preview) = exported(root.path()).await;
    let agent = &preview["agents"][0];
    assert_eq!((agent["name"].as_str(), agent["fileCount"].as_u64(), agent["nameExists"].as_bool()), (Some("Ada"), Some(1), Some(false)));
    assert_eq!(preview["hasSettings"], json!(false));
    let apply = json!({ "token": preview["token"], "keys": ["agent-1"], "includeSettings": false });
    let result = target.channels.call("instance-transfer:apply", scoped(apply)).await.unwrap();
    assert_eq!(result["skipped"], json!([]));
    let made = &result["agents"][0];
    let workspace = PathBuf::from(made["workspacePath"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(workspace.join("notes/a.txt")).unwrap(), "hello");
    assert_eq!(std::fs::read_to_string(target.shared.join("shared.txt")).unwrap(), "s");
    let id = made["id"].as_str().unwrap();
    assert_eq!(target.agents.list_memories(id).await.unwrap()[0]["text"], "Likes tea.");
    assert_eq!(target.agents.list_routines(id).await.unwrap()[0]["timezone"], "Europe/Berlin");
}

#[tokio::test]
async fn apply_refuses_like_the_app() {
    let root = tempfile::tempdir().unwrap();
    let (_source, target, zip, preview) = exported(root.path()).await;
    let token = preview["token"].clone();
    let call = |input: Value| target.channels.call("instance-transfer:apply", scoped(input));
    // An unknown token.
    let closed = call(json!({ "token": "nope", "keys": ["agent-1"], "includeSettings": false })).await;
    assert_eq!(closed.unwrap_err().message, text("error.import.exportClosed"));
    // A key that is not in the transfer; the token is used up, so a retry says the export is closed.
    let wrong = call(json!({ "token": token, "keys": ["other"], "includeSettings": false })).await;
    assert_eq!(wrong.unwrap_err().message, text("error.import.agentNotInExport"));
    let retry = call(json!({ "token": token, "keys": ["agent-1"], "includeSettings": false })).await;
    assert_eq!(retry.unwrap_err().message, text("error.import.exportClosed"));
    // The file changed after the preview.
    let preview = choose(&target, &zip).await;
    // The export is replaced by another one with the same name.
    let workspace = _source.folder.join("agents/Ada/notes/a.txt");
    std::fs::write(&workspace, "changed text").unwrap();
    export(&_source, &["src-Ada"], &zip).await;
    let changed = call(json!({ "token": preview["token"], "keys": ["agent-1"], "includeSettings": false })).await;
    assert_eq!(changed.unwrap_err().message, text("error.import.exportChanged"));
    assert!(target.agents.list_agents().await.unwrap().is_empty());
}

#[tokio::test]
async fn apply_refuses_when_the_server_is_full() {
    let root = tempfile::tempdir().unwrap();
    let (_source, target, _zip, preview) = exported(root.path()).await;
    for index in 0..100 {
        target.agents.state.lock().unwrap().agents.push(json!({ "id": format!("x{index}"), "name": format!("X{index}") }));
    }
    let apply = json!({ "token": preview["token"], "keys": ["agent-1"], "includeSettings": false });
    let full = target.channels.call("instance-transfer:apply", scoped(apply)).await;
    assert_eq!(full.unwrap_err().message, source_text("error.import.serverAgentLimit", &[("limit", "100")]));
}

#[tokio::test]
async fn a_failed_agent_is_undone_and_skipped() {
    let root = tempfile::tempdir().unwrap();
    let (_source, target, _zip, preview) = exported(root.path()).await;
    target.agents.state.lock().unwrap().fail_memory = true;
    let apply = json!({ "token": preview["token"], "keys": ["agent-1"], "includeSettings": false });
    let result = target.channels.call("instance-transfer:apply", scoped(apply)).await.unwrap();
    assert_eq!(result["agents"], json!([]));
    assert_eq!(result["skipped"][0]["key"], "agent-1");
    let state = target.agents.state.lock().unwrap();
    assert!(state.agents.is_empty() && state.deleted == ["new-1"]);
}

#[tokio::test]
async fn discard_and_owner_checks() {
    let root = tempfile::tempdir().unwrap();
    let (_source, target, _zip, preview) = exported(root.path()).await;
    // Another owner cannot discard or apply the token.
    target.service.discard(preview["token"].as_str().unwrap(), "member");
    let apply = json!({ "token": preview["token"], "keys": ["agent-1"], "includeSettings": false });
    let theirs = target.service.apply(&apply, "member", None).await;
    assert_eq!(theirs.unwrap_err().message, text("error.import.exportClosed"));
    let preview = choose(&target, &_zip).await;
    target.channels.call("instance-transfer:discard", scoped(json!(preview["token"]))).await.unwrap();
    let apply = json!({ "token": preview["token"], "keys": ["agent-1"], "includeSettings": false });
    let gone = target.channels.call("instance-transfer:apply", scoped(apply)).await;
    assert_eq!(gone.unwrap_err().message, text("error.import.exportClosed"));
    // A new stage lets the earlier one of the same owner go.
    let first = choose(&target, &_zip).await;
    let second = choose(&target, &_zip).await;
    let apply = json!({ "token": first["token"], "keys": ["agent-1"], "includeSettings": false });
    assert!(target.channels.call("instance-transfer:apply", scoped(apply)).await.is_err());
    assert_ne!(first["token"], second["token"]);
}

#[tokio::test]
async fn files_that_are_not_transfers_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let target = world(root.path(), "target");
    let text_file = root.path().join("a.txt");
    std::fs::write(&text_file, "not a zip").unwrap();
    *target.shell.open.lock().unwrap() = Some(text_file);
    assert!(target.channels.call("instance-transfer:choose", scoped(Value::Null)).await.is_err());
    // A canceled dialog is not an error.
    *target.shell.open.lock().unwrap() = None;
    assert_eq!(target.channels.call("instance-transfer:choose", scoped(Value::Null)).await.unwrap(), Value::Null);
    // A zip without the manifest.
    let bare = root.path().join("bare.zip");
    let mut zip = codebot_instance_transfer::zip::ZipStream::new(Vec::new(), Box::new(|| 1_772_359_679_500));
    zip.add("other.txt", b"x", None).unwrap();
    std::fs::write(&bare, zip.finish().unwrap()).unwrap();
    *target.shell.open.lock().unwrap() = Some(bare);
    let refused = target.channels.call("instance-transfer:choose", scoped(Value::Null)).await;
    assert_eq!(refused.unwrap_err().message, source_text("error.import.transferNotFile", &[]));
}

#[tokio::test]
async fn a_newer_transfer_version_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let target = world(root.path(), "target");
    for (version, format, expected) in [
        (2, "codebot-instance-transfer", Some(text("error.import.transferNewer"))),
        (1, "other-format", Some(text("error.import.transferNotFile"))),
        (1, "codebot-instance-transfer", Some("The file contains no agents and no settings.".to_owned())),
    ] {
        let manifest = json!({
            "format": format, "version": version, "source": { "appVersion": "9", "exportedAt": null },
            "agents": [], "settings": null, "shared": null, "signedIn": [],
        });
        let mut zip = codebot_instance_transfer::zip::ZipStream::new(Vec::new(), Box::new(|| 1_772_359_679_500));
        zip.add("codebot-transfer.json", manifest.to_string().as_bytes(), None).unwrap();
        let path = root.path().join(format!("v{version}-{format}.zip"));
        std::fs::write(&path, zip.finish().unwrap()).unwrap();
        *target.shell.open.lock().unwrap() = Some(path);
        let answer = target.channels.call("instance-transfer:choose", scoped(Value::Null)).await;
        match expected {
            Some(message) => assert_eq!(answer.unwrap_err().message, message, "{format} {version}"),
            None => assert!(answer.is_ok(), "{format} {version}: {:?}", answer.err()),
        }
    }
}

#[tokio::test]
async fn copy_refuses_the_same_server_and_other_servers_without_the_capability() {
    let root = tempfile::tempdir().unwrap();
    let world = world(root.path(), "a");
    let same = json!({ "serverId": "local", "payload": { "fromServerId": "local", "agentIds": ["a"] } });
    assert_eq!(
        world.channels.call("instance-transfer:copy", same).await.unwrap_err().message,
        "Invalid copy request: the servers are the same."
    );
    let other = json!({ "serverId": "local", "payload": { "fromServerId": "remote-1", "agentIds": ["a"] } });
    assert_eq!(
        world.channels.call("instance-transfer:copy", other).await.unwrap_err().message,
        source_text("error.team.instanceTransferUnsupported", &[])
    );
    let remote = scoped(json!({ "agentIds": ["a"], "includeFiles": true, "includeSettings": true }));
    let remote = json!({ "serverId": "remote-1", "payload": remote["payload"] });
    assert!(world.channels.call("instance-transfer:export", remote).await.is_err());
}

#[tokio::test]
async fn keep_copied_settings_leaves_a_zip_that_stages() {
    let root = tempfile::tempdir().unwrap();
    let source = world(root.path(), "source");
    let id = seed(&source, "Ada");
    let zip = root.path().join("copy.zip");
    export(&source, &[&id], &zip).await;
    source.service.keep_copied_settings(&zip).await.expect("copy tail");
    let target = world(root.path(), "target");
    let preview = choose(&target, &zip).await;
    assert_eq!(preview["agents"][0]["name"], "Ada");
    let broken = root.path().join("broken.zip");
    std::fs::write(&broken, b"nope").unwrap();
    assert!(source.service.keep_copied_settings(&broken).await.is_err());
}
