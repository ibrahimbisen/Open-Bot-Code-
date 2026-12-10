//! The agent import against `tests/fixtures/agent-import.json`, which `tools/record-import.ts` records from the
//! TypeScript `AgentImportService` with fake agents and a fake skill library: the same exports, the same steps, the
//! same previews, errors, results, service calls and files.
#![cfg(feature = "catalog-b-import")]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine;
use codebot_app_catalog::import::service::AgentImportService;
use codebot_app_services::{AgentService, AppServices, AvatarImage, HostService, ServiceError, SkillService};
use serde_json::{Value, json};

type Log = Arc<Mutex<Vec<Value>>>;

struct World {
    root: PathBuf,
    log: Log,
    agents: Mutex<u32>,
    workspaces: Mutex<BTreeMap<String, PathBuf>>,
    library: Mutex<Vec<Value>>,
}

fn tree(folder: &Path) -> Value {
    fn walk(base: &Path, path: &Path, out: &mut serde_json::Map<String, Value>) {
        let mut names: Vec<_> = std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()).collect();
        names.sort();
        for full in names {
            if full.is_dir() {
                walk(base, &full, out);
            } else {
                let name = full.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                out.insert(name, json!(std::fs::read_to_string(&full).unwrap()));
            }
        }
    }
    let mut out = serde_json::Map::new();
    walk(folder, folder, &mut out);
    Value::Object(out)
}

struct Agents(Arc<World>);

#[async_trait]
impl AgentService for Agents {
    async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(vec![json!({ "id": "existing", "name": "ALPHA" })])
    }

    async fn create_agent_profile(&self, input: Value) -> Result<Value, ServiceError> {
        self.0.log.lock().unwrap().push(json!(["createAgentProfile", input]));
        if input["name"] == "Gamma" {
            return Err(ServiceError::new("Profile refused."));
        }
        let id = {
            let mut count = self.0.agents.lock().unwrap();
            *count += 1;
            format!("agent-{count}")
        };
        let workspace = self.0.root.join("workspaces").join(&id);
        std::fs::create_dir_all(workspace.join("imported")).unwrap();
        if input["name"] == "Alpha" {
            std::fs::write(workspace.join("imported").join("notes.txt"), "old notes").unwrap();
        }
        self.0.workspaces.lock().unwrap().insert(id.clone(), workspace.clone());
        Ok(json!({ "id": id, "name": input["name"], "workspacePath": workspace.to_string_lossy() }))
    }

    async fn create_routine(&self, input: Value, options: Value) -> Result<Value, ServiceError> {
        self.0.log.lock().unwrap().push(json!(["createRoutine", input, options]));
        if input["name"] == "No zone" {
            return Err(ServiceError::new("Routine refused."));
        }
        Ok(Value::Null)
    }

    async fn create_memory(&self, input: Value) -> Result<Value, ServiceError> {
        self.0.log.lock().unwrap().push(json!(["createMemory", input]));
        Ok(Value::Null)
    }

    async fn memory_limit(&self) -> Result<u32, ServiceError> {
        Ok(3)
    }

    async fn initialize_memory_selection(&self, agent_id: &str) -> Result<(), ServiceError> {
        self.0.log.lock().unwrap().push(json!(["initializeMemorySelection", agent_id]));
        Ok(())
    }

    async fn set_avatar(&self, agent_id: &str, image: Option<AvatarImage>) -> Result<Value, ServiceError> {
        let shown = image.map(|image| json!([image.mime_type, image.bytes.len()]));
        self.0.log.lock().unwrap().push(json!(["setAvatar", agent_id, shown]));
        Ok(json!({ "id": agent_id, "avatar": true }))
    }

    async fn delete_agent(&self, agent_id: &str) -> Result<(), ServiceError> {
        self.0.log.lock().unwrap().push(json!(["deleteAgent", agent_id]));
        Ok(())
    }

    async fn channel_command(&self, command: Value, actor: Value) -> Result<Value, ServiceError> {
        let name = command["draft"]["name"].clone();
        self.0.log.lock().unwrap().push(json!(["channelCommand", command, actor]));
        Ok(json!({ "id": "channel-1", "name": name }))
    }

    async fn create_channel_memory(&self, input: Value) -> Result<Value, ServiceError> {
        self.0.log.lock().unwrap().push(json!(["createChannelMemory", input]));
        Ok(Value::Null)
    }

    async fn create_channel_routine(&self, input: Value) -> Result<Value, ServiceError> {
        self.0.log.lock().unwrap().push(json!(["createChannelRoutine", input]));
        if input["name"] == "bad" {
            return Err(ServiceError::new("Channel routine refused."));
        }
        Ok(Value::Null)
    }

    async fn delete_channel(&self, channel_id: &str) -> Result<(), ServiceError> {
        self.0.log.lock().unwrap().push(json!(["deleteChannel", channel_id]));
        Ok(())
    }
}

struct Skills(Arc<World>);

#[async_trait]
impl SkillService for Skills {
    async fn install_local(&self, agent_id: &str, skill_id: &str, revision: u64) -> Result<Value, ServiceError> {
        let input = json!({ "agentId": agent_id, "skillId": skill_id, "revision": revision });
        self.0.log.lock().unwrap().push(json!(["installLocal", input]));
        Ok(Value::Null)
    }

    async fn library_list(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(self.0.library.lock().unwrap().clone())
    }

    async fn library_create(&self, agent_id: &str, source_path: &str) -> Result<Value, ServiceError> {
        let mut folder = self.0.workspaces.lock().unwrap()[agent_id].clone();
        for part in source_path.split('/') {
            folder.push(part);
        }
        self.0.log.lock().unwrap().push(json!(["libraryCreate", agent_id, source_path, tree(&folder)]));
        let slug = source_path.rsplit('/').next().unwrap().to_owned();
        if slug == "fail" {
            return Err(ServiceError::new("Library refused."));
        }
        let mut library = self.0.library.lock().unwrap();
        let item = json!({ "id": format!("skill-{}", library.len() + 1), "slug": slug, "name": slug, "version": 1 });
        library.push(item.clone());
        Ok(item)
    }

    async fn library_revise(
        &self,
        agent_id: &str,
        id: &str,
        expected_revision: u64,
        source_path: &str,
    ) -> Result<Value, ServiceError> {
        self.0.log.lock().unwrap().push(json!(["libraryRevise", agent_id, id, expected_revision, source_path]));
        Ok(json!({ "id": id, "version": expected_revision + 1 }))
    }

    async fn library_withdraw(&self, id: &str, revision: u64) -> Result<(), ServiceError> {
        self.0.log.lock().unwrap().push(json!(["libraryWithdraw", id, revision]));
        Ok(())
    }
}

struct Host;

#[async_trait]
impl HostService for Host {
    async fn channel_actor(&self) -> Result<Value, ServiceError> {
        Ok(json!({ "id": "owner", "name": "You" }))
    }
}

fn normalize(value: &Value, root: &Path) -> Value {
    let text = serde_json::to_string(value).unwrap().replace(&*root.to_string_lossy(), "<root>");
    let uuid = regex::Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap();
    serde_json::from_str(&uuid.replace_all(&text, "uuid")).unwrap()
}

#[tokio::test]
async fn the_import_answers_as_the_typescript_service() {
    let fixture: Value = serde_json::from_str(
        &std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/agent-import.json")).unwrap(),
    )
    .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_path_buf();
    let user_data = root.join("data");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::write(
        user_data.join("codebot-server-timezone-v1.json"),
        r#"{"version":1,"timezone":"Europe/Berlin"}"#,
    )
    .unwrap();
    for (name, bytes) in fixture["zips"].as_object().unwrap() {
        let bytes = base64::engine::general_purpose::STANDARD.decode(bytes.as_str().unwrap()).unwrap();
        std::fs::write(root.join(format!("{name}.zip")), bytes).unwrap();
    }
    let world = Arc::new(World {
        root: root.clone(),
        log: Arc::default(),
        agents: Mutex::new(0),
        workspaces: Mutex::default(),
        library: Mutex::default(),
    });
    let services = AppServices::not_ready();
    services.install_agents(Arc::new(Agents(Arc::clone(&world))));
    services.install_skills(Arc::new(Skills(Arc::clone(&world))));
    services.install_host(Arc::new(Host));
    let service = AgentImportService::new(services, user_data);

    let mut steps = Vec::new();
    let mut token = String::new();
    for expected in fixture["steps"].as_array().unwrap() {
        let name = expected["name"].as_str().unwrap();
        world.log.lock().unwrap().clear();
        let outcome = match name {
            "workspaces" => {
                let trees: serde_json::Map<String, Value> = world
                    .workspaces
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(id, path)| (id.clone(), tree(path)))
                    .collect();
                steps.push(json!({ "name": name, "result": trees }));
                continue;
            }
            "stage missing file" => service.stage(&root.join("missing.zip")).await,
            "stage main" | "stage main again" => {
                let preview = service.stage(&root.join("main.zip")).await;
                if let Ok(preview) = &preview {
                    token = preview["token"].as_str().unwrap().to_owned();
                }
                preview
            }
            "apply unknown key" => service.apply(&token, &["nope".to_owned()], &[]).await,
            "apply closed" => service.apply(&token, &["alpha".to_owned()], &[]).await,
            "apply" => {
                let keys: Vec<String> = ["alpha", "beta", "gamma", "delta"].iter().map(|key| (*key).to_owned()).collect();
                service.apply(&token, &keys, &["team".to_owned(), "solo".to_owned()]).await
            }
            stage => service.stage(&root.join(format!("{}.zip", stage.trim_start_matches("stage ")))).await,
        };
        let log = Value::Array(world.log.lock().unwrap().clone());
        let step = match outcome {
            Ok(result) => json!({ "name": name, "result": result, "log": log }),
            Err(error) => json!({ "name": name, "error": error.message, "log": log }),
        };
        steps.push(normalize(&step, &root));
    }
    for (got, expected) in steps.iter().zip(fixture["steps"].as_array().unwrap()) {
        assert_eq!(got, expected, "step {}", expected["name"]);
    }
    assert_eq!(steps.len(), fixture["steps"].as_array().unwrap().len());
}
