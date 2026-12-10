//! The leftover limits against `tests/fixtures/leftover.json`, which `tools/record-leftover.ts` records from the
//! TypeScript host (`createLeftoverHost` with the ports of application-services.ts): the same world (team, agents,
//! provider accounts, usage), the same steps, the same results, errors, reminders, task starts and stored file.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codebot_app_catalog::error::ChannelError;
use codebot_app_catalog::leftover::{contract, host::LeftoverHost, service::Viewer};
use codebot_app_services::{AgentService, AppServices, HostService, ServiceError};
use serde_json::{Value, json};

fn fixture() -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/leftover.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

type Log = Arc<Mutex<Vec<Value>>>;
type Tasks = Arc<Mutex<HashMap<String, Vec<(String, String)>>>>;

struct Agents {
    world: Value,
    log: Log,
    tasks: Tasks,
    count: Mutex<u32>,
}

#[async_trait]
impl AgentService for Agents {
    async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(self.world["agents"].as_array().unwrap().clone())
    }

    async fn get_status(&self) -> Result<Value, ServiceError> {
        Ok(self.world["status"].clone())
    }

    async fn get_usage(&self, agent_id: Option<&str>) -> Result<Value, ServiceError> {
        assert_eq!(agent_id, None);
        Ok(self.world["signIns"].clone())
    }

    async fn get_provider_account_usage(&self) -> Result<Value, ServiceError> {
        Ok(self.world["extra"].clone())
    }

    async fn start_task(&self, input: Value, sender: Value, timezone: Option<&str>) -> Result<Value, ServiceError> {
        assert_eq!(timezone, None);
        self.log.lock().unwrap().push(json!(["startTask", input, sender]));
        if input["text"] == "fail me" {
            return Err(ServiceError::new("The task did not start."));
        }
        let mut count = self.count.lock().unwrap();
        *count += 1;
        let id = format!("task-{count}");
        let agent_id = input["agentId"].as_str().unwrap().to_owned();
        self.tasks.lock().unwrap().entry(agent_id).or_default().push((id.clone(), "running".to_owned()));
        Ok(json!({ "id": id }))
    }

    async fn list_tasks(&self, agent_id: &str) -> Result<Value, ServiceError> {
        let tasks = self.tasks.lock().unwrap();
        let list: Vec<Value> = tasks
            .get(agent_id)
            .into_iter()
            .flatten()
            .map(|(id, state)| json!({ "id": id, "state": state }))
            .collect();
        Ok(json!({ "tasks": list }))
    }

    fn emit_event(&self, event: Value, member_id: Option<&str>) -> bool {
        self.log.lock().unwrap().push(json!(["emit", event, member_id]));
        true
    }

    async fn person_account_owner(&self, account_id: &str) -> Option<String> {
        self.world["accountOwners"].get(account_id).and_then(Value::as_str).map(str::to_owned)
    }

    async fn person_account_pool_on(&self, member_id: &str, provider: &str) -> bool {
        self.world["poolOn"].get(format!("{member_id}:{provider}")).and_then(Value::as_bool).unwrap_or(false)
    }

    async fn person_account_rows(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(self.world["personRows"].as_array().unwrap().clone())
    }
}

struct Host {
    world: Value,
    log: Log,
}

#[async_trait]
impl HostService for Host {
    async fn conversation_sender(&self) -> Option<Value> {
        Some(self.world["conversationSender"].clone())
    }

    async fn team_members(&self) -> Vec<Value> {
        if self.world["configured"] == true { self.world["members"].as_array().unwrap().clone() } else { Vec::new() }
    }

    async fn member_agent_level(&self, member_id: &str, agent_id: &str) -> String {
        let level = self.world["agentLevels"].get(format!("{member_id}:{agent_id}")).and_then(Value::as_str);
        level.unwrap_or("none").to_owned()
    }

    async fn push_leftover(&self, member_id: &str, event: Value) {
        self.log.lock().unwrap().push(json!(["push", member_id, event]));
    }

    async fn team_configured(&self) -> bool {
        self.world["configured"] == true
    }

    async fn team_owner_member_id(&self) -> Option<String> {
        self.world["ownerMemberId"].as_str().map(str::to_owned)
    }
}

struct Run {
    host: Arc<LeftoverHost>,
    world: Value,
    tasks: Tasks,
    folder: tempfile::TempDir,
}

impl Run {
    async fn viewer(&self, key: &str) -> Viewer {
        if key == "local" {
            return self.host.local_viewer();
        }
        let members = self.world["members"].as_array().unwrap();
        let member = members.iter().find(|member| member["id"] == key).unwrap();
        self.host.viewer_of(member).await
    }

    async fn job_id(&self, step: &Value) -> String {
        if let Some(id) = step["jobId"].as_str() {
            return id.to_owned();
        }
        let viewer = self.viewer(step["viewer"].as_str().unwrap()).await;
        let jobs = self.host.store().get(&viewer.key).jobs;
        let index = step["job"].as_u64().unwrap() as usize;
        jobs.get(index).and_then(|job| job["id"].as_str()).unwrap_or("none").to_owned()
    }

    async fn step(&self, step: &Value) -> Result<Value, ChannelError> {
        let service = self.host.service();
        let viewer_key = step["viewer"].as_str().unwrap_or("local");
        let viewer = self.viewer(viewer_key).await;
        let text = |key: &str| step[key].as_str().unwrap_or_default().to_owned();
        match step["op"].as_str().unwrap() {
            "viewer" => {
                let viewer = self.viewer(step["member"].as_str().unwrap()).await;
                Ok(json!({ "key": viewer.key, "owner": viewer.owner }))
            }
            "tick" => {
                service.tick().await;
                Ok(Value::Null)
            }
            "overview" => Ok(service.overview(&viewer).await),
            "saveSettings" => service.save_settings(&viewer, step["settings"].clone()).await,
            "addJob" => service.add_job(&viewer, &text("prompt"), &text("agentId")).await,
            "removeJob" => service.remove_job(&viewer, &self.job_id(step).await).await,
            "startJob" => service.start_job(&viewer, &self.job_id(step).await).await,
            "setTask" => {
                let mut tasks = self.tasks.lock().unwrap();
                let list = tasks.entry(text("agentId")).or_default();
                if let Some(task) = list.iter_mut().find(|(id, _)| *id == text("taskId")) {
                    task.1 = text("state");
                }
                Ok(Value::Null)
            }
            "file" => {
                let path = self.folder.path().join("codebot-leftover-limits-v1.json");
                Ok(serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
            }
            "decode" => {
                let value = Some(&step["value"]);
                match step["kind"].as_str().unwrap() {
                    "settings" => contract::parse_settings(value),
                    "addJob" => contract::parse_add_job(value).map(|(prompt, agent_id)| {
                        json!({ "prompt": prompt, "agentId": agent_id })
                    }),
                    _ => contract::parse_job_input(value).map(|job_id| json!({ "jobId": job_id })),
                }
            }
            other => panic!("unknown step {other}"),
        }
    }
}

fn normalized(steps: &[Value]) -> Vec<Value> {
    let pattern =
        regex::Regex::new("[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}").unwrap();
    let text = serde_json::to_string(steps).unwrap();
    let mut ids: Vec<String> = Vec::new();
    let replaced = pattern.replace_all(&text, |found: &regex::Captures<'_>| {
        let id = found[0].to_owned();
        let place = ids.iter().position(|known| *known == id).unwrap_or_else(|| {
            ids.push(id);
            ids.len() - 1
        });
        format!("uuid-{}", place + 1)
    });
    let values: Vec<Value> = serde_json::from_str(&replaced).unwrap();
    values.into_iter().map(codebot_services::js::js_numbers).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_leftover_limits_replay_the_typescript_recording() {
    let fixture = fixture();
    let world = fixture["world"].clone();
    let log: Log = Arc::default();
    let tasks: Tasks = Arc::default();
    let services = AppServices::not_ready();
    services.install_agents(Arc::new(Agents {
        world: world.clone(),
        log: Arc::clone(&log),
        tasks: Arc::clone(&tasks),
        count: Mutex::new(0),
    }));
    services.install_host(Arc::new(Host { world: world.clone(), log: Arc::clone(&log) }));
    let folder = tempfile::tempdir().unwrap();
    let now = world["nowMs"].as_f64().unwrap();
    let host = LeftoverHost::with_clock(folder.path(), services, Arc::new(move || now));
    let run = Run { host, world, tasks, folder };
    let mut replayed = Vec::new();
    for recorded in fixture["steps"].as_array().unwrap() {
        let step = &recorded["step"];
        log.lock().unwrap().clear();
        let outcome = match run.step(step).await {
            Ok(result) => json!({ "result": result }),
            Err(error) => json!({ "error": { "message": error.message, "reference": error.reference } }),
        };
        let mut entry = json!({ "step": step });
        for (key, value) in outcome.as_object().unwrap() {
            entry[key] = value.clone();
        }
        entry["log"] = Value::Array(log.lock().unwrap().clone());
        replayed.push(entry);
    }
    let expected: Vec<Value> =
        fixture["steps"].as_array().unwrap().iter().cloned().map(codebot_services::js::js_numbers).collect();
    let replayed = normalized(&replayed);
    assert_eq!(replayed.len(), expected.len());
    for (index, (got, want)) in replayed.iter().zip(&expected).enumerate() {
        assert_eq!(got, want, "step {index}: {}", want["step"]);
    }
}
