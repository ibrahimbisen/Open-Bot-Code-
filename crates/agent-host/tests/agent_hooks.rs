//! The hooks that `AgentService` gives the mailbox and the channel store, against their TS glue in
//! `src/backend/agent-service.ts`:
//!
//! - `taskOpen: (taskId) => this.#tasks.threadId(taskId) !== null` (the mailbox and its sync);
//! - `channelAssignment: (deliveryId) => this.channels.store.assignmentForDelivery(deliveryId)` (the queue controls,
//!   asked `!== null`);
//! - `threadRequestsChanged: (agentId) => this.#tasks.changed(agentId)` (the mailbox sync);
//! - `memberFoldersChanged: (agentIds) => { for (const agentId of agentIds) this.#conversation.unloadAgentThreads(agentId) }`
//!   (the channel store).
//!
//! The data is the recorded one of `tests/fixtures/channel-store.json`: the channel seed of its `reads` scenario with
//! the `assignmentForDelivery` answers that Electron gave, and the member-folder calls of `setFolders` in its
//! `service-commands` scenario.
use codebot_agent_host::error::AgentError;
use codebot_agent_host::mailbox::Io;
use codebot_agent_host::store::NewAgentInput;
use codebot_agent_host::threads::{ports, tasks};
use codebot_agent_host::{AgentHost, AgentHostConfig};
use codebot_app_services::AppServices;
use codebot_db::endpoints::MainDb;
use codebot_db::schema::DbError;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/channel-store.json");
    codebot_agent_host::files::js_json_parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn scenario<'a>(fixture: &'a Value, name: &str) -> &'a Value {
    fixture["scenarios"].as_array().unwrap().iter().find(|scenario| scenario["name"] == name).unwrap()
}

fn steps<'a>(scenario: &'a Value, op: &'a str) -> impl Iterator<Item = (usize, &'a Value)> + 'a {
    scenario["steps"].as_array().unwrap().iter().enumerate().filter(move |(_, step)| step["op"] == op)
}

/// Lets the agent thread run what is ready (the spawned work of a hook).
async fn flush(host: &Arc<AgentHost>) {
    for _ in 0..4 {
        host.run(|_| async {
            for _ in 0..16 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the agent thread runs");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mailbox_and_folder_hooks_are_the_agent_service_glue() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("userData")).unwrap();
    std::fs::create_dir_all(folder.path().join("home")).unwrap();
    let services = AppServices::not_ready();
    let host = AgentHost::new(AgentHostConfig {
        user_data: folder.path().join("userData"),
        home: folder.path().join("home"),
        app_version: "0.0.0".into(),
        db: Arc::new(MainDb::new(None)),
        services: services.clone(),
    });
    let events: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = Arc::clone(&events);
    let _subscription = services.agent_events().subscribe(move |name, args| {
        if name == "event" {
            sink.lock().unwrap().push(args[0].clone());
        }
    });
    let mut registry = codebot_bridge::server::Registry::new();
    codebot_agent_host::channels::register(&mut registry, &host);
    let fixture = fixture();
    let reads = scenario(&fixture, "reads");
    let seed = reads["steps"][0]["args"][0].as_str().unwrap().to_string();

    // An agent with a task; the channel seed of the recording.
    let (agent_id, task_id) = host
        .run(move |host| async move {
            let store = host.store()?;
            host.mailbox().initialize(Io::Spawn).await?;
            store.database().with(|db| db.connection().execute_batch(&seed).map_err(DbError::Sqlite))?;
            let input = NewAgentInput {
                name: "Ada".into(),
                description: String::new(),
                avatar_seed: json!("seed-1"),
                avatar_hue: Some(Value::Null),
                avatar_color: None,
                project_id: None,
            };
            let created = store.create_agent(&input, None).await?;
            let agent_id = created["id"].as_str().unwrap_or_default().to_string();
            let task = tasks::create(&host, &agent_id, "Plan the trip", "user")?;
            Ok::<_, AgentError>((agent_id, task.task_id))
        })
        .await
        .unwrap()
        .unwrap();

    // `taskOpen`: as the mailbox asks it (its installed probe).
    let probe_task = task_id.clone();
    let (open, missing) = host
        .run(move |host| async move { (host.mailbox().task_open(&probe_task), host.mailbox().task_open("missing")) })
        .await
        .unwrap();
    assert_eq!((open, missing), (true, false), "taskOpen");

    // `channelAssignment`: an assignment for the delivery, as `assignmentForDelivery` answered in the recording.
    for (index, step) in steps(reads, "assignmentForDelivery") {
        let delivery_id = step["args"][0].as_str().unwrap().to_string();
        let expected = !step["result"].is_null();
        let found = host.run(move |host| async move { ports::has_channel_assignment(&host, &delivery_id) }).await.unwrap();
        assert_eq!(found, expected, "channelAssignment, reads step {index}");
    }

    // `threadRequestsChanged`: the agent's task snapshot goes out (`tasks.changed`).
    flush(&host).await;
    events.lock().unwrap().clear();
    let changed_agent = agent_id.clone();
    let snapshot = host
        .run(move |host| async move {
            ports::thread_requests_changed(&host, &changed_agent);
            tasks::snapshot(&host, &changed_agent)
        })
        .await
        .unwrap()
        .unwrap();
    flush(&host).await;
    assert_eq!(
        *events.lock().unwrap(),
        vec![json!({ "type": "agent-tasks-changed", "snapshot": snapshot })],
        "threadRequestsChanged"
    );

    // `memberFoldersChanged`: `setFolders` of c1 names the members that the recording names; their loaded provider
    // threads unload (they stay open to their client), another agent's stay loaded.
    let commands = scenario(&fixture, "service-commands");
    let (set_index, _) = steps(commands, "setFolders").next().unwrap();
    let (_, folder_calls) = steps(commands, "folderCalls").find(|(index, _)| *index > set_index).unwrap();
    let unloaded: Vec<String> = folder_calls["result"][0].as_array().unwrap().iter().map(|id| id.as_str().unwrap().into()).collect();
    assert!(!unloaded.is_empty());
    let mut threads: Vec<(String, String)> = unloaded.iter().map(|id| (id.clone(), format!("ext-{id}"))).collect();
    threads.push(("a9".into(), "ext-a9".into()));
    let bound = threads.clone();
    host.run(move |host| async move {
        host.conversation()
            .with(&host, |runtime| {
                for (agent, thread) in &bound {
                    runtime.registry.bind_thread(thread, agent, None);
                    runtime.registry.mark_thread_loaded(thread, "client-1");
                }
            })
            .unwrap();
    })
    .await
    .unwrap();
    host.run(|host| async move { codebot_agent_host::channels::commands::set_folders(&host, "c1", vec!["/w/a".into()]).await })
        .await
        .unwrap()
        .unwrap();
    flush(&host).await;
    let states = host
        .run(move |host| async move {
            host.conversation()
                .with(&host, |runtime| {
                    threads
                        .iter()
                        .map(|(agent, thread)| {
                            let loaded = runtime.registry.loaded_client_for(thread).map(str::to_string);
                            let open = runtime.registry.open_client_for(thread).map(str::to_string);
                            (agent.clone(), loaded, open)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap()
        })
        .await
        .unwrap();
    for (agent, loaded, open) in states {
        let client = Some("client-1".to_string());
        let expected_loaded = if unloaded.contains(&agent) { None } else { client.clone() };
        assert_eq!(loaded, expected_loaded, "memberFoldersChanged: loaded thread of {agent}");
        assert_eq!(open, client, "memberFoldersChanged: open thread of {agent}");
    }
}
