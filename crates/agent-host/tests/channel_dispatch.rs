//! The channel dispatch (`wake` and the pump) with fake hooks: no model is called.
use async_trait::async_trait;
use codebot_agent_host::channels::dispatch::{self, set_hooks as set_dispatch_hooks};
use codebot_agent_host::channels::dispatch_hooks::DispatchHooks;
use codebot_agent_host::channels::hooks::ChannelHooks;
use codebot_agent_host::channels::interrupt::interrupt_tasks;
use codebot_agent_host::channels::store::store;
use codebot_agent_host::channels::writes::ChannelChange;
use codebot_agent_host::error::AgentResult;
use codebot_agent_host::{AgentHost, AgentHostConfig};
use codebot_app_services::AppServices;
use codebot_db::endpoints::MainDb;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Log(Mutex<Vec<Value>>);

struct Hooks(Arc<Log>);
impl ChannelHooks for Hooks {
    fn agents(&self) -> Vec<Value> {
        vec![json!({ "id": "a1", "name": "Ada" }), json!({ "id": "a2", "name": "Bob" })]
    }
    fn schedule(&self, agent_id: &str) {
        self.0.0.lock().unwrap().push(json!(["schedule", agent_id]));
    }
    fn changed(&self, _: &str, _: i64, _: bool) {}
    fn queue_hold_changed(&self) {}
    fn error(&self, message: &str) {
        self.0.0.lock().unwrap().push(json!(["error", message]));
    }
}

struct Dispatch;
#[async_trait(?Send)]
impl DispatchHooks for Dispatch {
    fn busy(&self, _: &str, _: &str) -> bool {
        false
    }
    fn usage_limited(&self, _: &str) -> bool {
        false
    }
    fn failed_over(&self, _: &str) -> bool {
        false
    }
    fn usage_limit_backup(&self, _: &str) -> bool {
        false
    }
    async fn interrupt(&self, _: &str, _: &str, _: &str) -> AgentResult<()> {
        Ok(())
    }
    async fn await_drain(&self, _: &str) -> AgentResult<()> {
        Ok(())
    }
    async fn generate(&self, _: &Value, _: &str, _: &[Value]) -> AgentResult<String> {
        panic!("no model call");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn wake_gives_an_owned_task_to_its_owner_and_interrupt_cancels_it() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("userData")).unwrap();
    std::fs::create_dir_all(folder.path().join("home")).unwrap();
    let host = AgentHost::new(AgentHostConfig {
        user_data: folder.path().join("userData"),
        home: folder.path().join("home"),
        app_version: "0.0.0".into(),
        db: Arc::new(MainDb::new(None)),
        services: AppServices::not_ready(),
    });
    let log = Arc::new(Log::default());
    codebot_agent_host::channels::set_hooks(&host, Arc::new(Hooks(Arc::clone(&log))));
    set_dispatch_hooks(&host, Arc::new(Dispatch));
    let log2 = Arc::clone(&log);
    host.run(move |host| async move {
        let channels = store(&host);
        let draft = json!({ "name": "c", "title": "", "instructions": "", "members": [{ "agentId": "a1" }, { "agentId": "a2" }], "leadAgentId": "a1" });
        let channel = channels.create("c1", &draft);
        let message = codebot_agent_host::channels::commands::message(&host, "c1", Some("t1"), json!({ "kind": "member", "id": "p1", "name": "Pat" }), "do it", Some("m1".into()), None);
        let task = json!({
            "id": "t1", "channelId": "c1", "parentTaskId": null, "rootTaskId": "t1", "ownerAgentId": "a1", "requestMessageId": "m1",
            "instruction": "do it", "attachmentDraftIds": [], "expectedResult": "x", "sourceMessageIds": ["m1"], "dependencies": [],
            "resources": [], "state": "queued", "revision": 0, "assignmentCount": 0, "error": null
        });
        channels.update(&channel, ChannelChange { messages: vec![message], tasks: vec![task], ..ChannelChange::default() }, None).unwrap();
        dispatch::wake(&host, Some("c1")).unwrap();
        dispatch::idle(&host).await;
        let assignments = channels.assignments("c1").unwrap();
        assert_eq!(assignments.len(), 1, "{:?} {:?}", assignments, log2.0.lock().unwrap());
        assert_eq!(assignments[0]["state"], "starting");
        assert_eq!(assignments[0]["agentId"], "a1");
        let delivery_id = assignments[0]["deliveryId"].as_str().unwrap().to_string();
        assert!(log2.0.lock().unwrap().contains(&json!(["schedule", "a1"])));
        let tasks = channels.tasks("c1").unwrap();
        interrupt_tasks(&host, "c1", &tasks, false).await.unwrap();
        let after = channels.assignments("c1").unwrap();
        assert_eq!(after[0]["state"], "interrupted");
        assert!(host.mailbox().with(|m| m.queued_delivery_ids("a1")).iter().all(|id| *id != delivery_id));
    })
    .await
    .unwrap();
}
