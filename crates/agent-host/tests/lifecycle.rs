//! Rust-only checks of the agent delete (`AgentRemoval`), the context methods (`clearAgentContext`,
//! `deleteAgentHistory`, `compactAgentContext`) and the message delete (`MessageDeletion`) on a real host with a real
//! store and database (AGENT-STORE). The TypeScript behaviour they follow is in `src/backend/agent/agent-removal.ts`,
//! `message-deletion.ts` and `src/backend/agent-service.ts`; no TypeScript recording covers them yet, because they
//! need the whole `AgentService`.
use codebot_agent_host::lifecycle::{context, removal};
use codebot_agent_host::reads::message_deletion::{self, Access, DeleteInput, Failure, Refusal};
use codebot_agent_host::texts::text;
use codebot_agent_host::{AgentHost, AgentHostConfig};
use codebot_app_services::AppServices;
use codebot_db::endpoints::MainDb;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const AGENT: &str = "agent-11111111-1111-4111-8111-111111111111";

struct World {
    host: Arc<AgentHost>,
    events: Arc<Mutex<Vec<Value>>>,
    _subscription: codebot_app_services::events::Subscription,
}

fn open(folder: &Path) -> World {
    let services = AppServices::not_ready();
    let host = AgentHost::new(AgentHostConfig {
        user_data: folder.join("userData"),
        home: folder.join("home"),
        app_version: "0.0.0".into(),
        db: Arc::new(MainDb::new(None)),
        services: services.clone(),
    });
    let events: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = events.clone();
    let subscription = services.agent_events().subscribe(move |name, args| {
        if name == "event" {
            sink.lock().unwrap().push(args[0].clone());
        }
    });
    World { host, events, _subscription: subscription }
}

async fn agent(world: &World) -> PathBuf {
    let made = world.host.store().unwrap().get_or_create(AGENT, Some("Ada"), None).await.unwrap();
    PathBuf::from(made["workspacePath"].as_str().unwrap())
}

fn agents_changed(world: &World) -> Vec<Value> {
    world.events.lock().unwrap().iter().filter(|event| event["type"] == "agents-changed").map(|event| event["agents"].clone()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_agent_leaves_the_store_and_its_folder() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    let workspace = agent(&world).await;
    assert!(workspace.is_dir());
    world.host.run(|host| async move { removal::delete_agent(&host, AGENT).await }).await.unwrap().unwrap();
    assert!(!world.host.store().unwrap().has(AGENT));
    assert!(!workspace.exists());
    assert!(!world.host.lifecycle().is_deleting(AGENT));
    assert_eq!(agents_changed(&world).last(), Some(&json!([])));
}

// RP-020: `AgentApiKeys.removeAgent` removes `agent-api-keys/<id>` and `agent-api-keys/.vault/<id>`, nothing else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_agent_takes_its_saved_api_keys_with_it() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    let keys = folder.path().join("userData").join("agent-api-keys");
    let other = "agent-22222222-2222-4222-8222-222222222222";
    for path in [keys.join(AGENT), keys.join(".vault").join(AGENT), keys.join(other)] {
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("OPENAI_API_KEY"), "sk-test").unwrap();
    }
    world.host.run(|host| async move { removal::delete_agent(&host, AGENT).await }).await.unwrap().unwrap();
    assert!(!keys.join(AGENT).exists());
    assert!(!keys.join(".vault").join(AGENT).exists());
    assert!(keys.join(other).join("OPENAI_API_KEY").is_file());
    assert!(keys.join(".vault").is_dir());
}

// RP-020: `browser.clearAgentSession` - the Electron partition `codebot-browser-agent-<agentBrowserSessionKey(id)>`
// goes; the key is the one TS computes (`sha256(id).slice(0, 32)`). Another agent's partition stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_agent_takes_its_browser_session_with_it() {
    assert_eq!(removal::agent_browser_session_key(AGENT), "2129c54f48af8fe232f1e47a29b47b69");
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    let partitions = folder.path().join("userData").join("Partitions");
    let own = partitions.join("codebot-browser-agent-2129c54f48af8fe232f1e47a29b47b69");
    let other = partitions.join("codebot-browser-agent-00000000000000000000000000000000");
    for path in [&own, &other] {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(path.join("Cookies"), "test").unwrap();
    }
    world.host.run(|host| async move { removal::delete_agent(&host, AGENT).await }).await.unwrap().unwrap();
    assert!(!own.exists());
    assert!(other.join("Cookies").is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_delete_channel_removes_the_sidebar_place_too() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    let result = world.host.run(|host| async move { removal::delete_with_places(&host, AGENT).await }).await.unwrap();
    assert_eq!(result, Ok(Value::Null));
    assert!(!world.host.store().unwrap().has(AGENT));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_delete_of_the_same_agent_waits_for_none() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    world.host.lifecycle().begin_delete(AGENT);
    let refused = world.host.run(|host| async move { removal::ensure_deletable(&host, AGENT) }).await.unwrap();
    assert_eq!(refused.unwrap_err().message, text("error.agent.deletionBusy"));
    world.host.lifecycle().end_delete(AGENT);
    let allowed = world.host.run(|host| async move { removal::ensure_deletable(&host, AGENT) }).await.unwrap();
    assert_eq!(allowed, Ok(()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_context_of_an_unknown_agent_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    let missing = "agent-22222222-2222-4222-8222-222222222222";
    let cleared = world.host.run(move |host| async move { context::clear_agent_context(&host, missing, &[]).await }).await;
    let message = cleared.unwrap().unwrap_err().message;
    assert!(message.contains(missing), "{message}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_without_a_provider_session_cannot_be_compacted() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    let compacted = world.host.run(|host| async move { context::compact_agent_context(&host, AGENT).await }).await;
    assert_eq!(compacted.unwrap().unwrap_err().message, text("error.agent.compactContextUnavailable"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_without_a_chat_has_no_history_to_delete() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    let deleted = world.host.run(|host| async move { context::delete_agent_history(&host, AGENT).await }).await;
    assert_eq!(deleted.unwrap(), Ok(()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_chat_gets_no_reset_marker() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    let cleared = world.host.run(|host| async move { context::clear_agent_context(&host, AGENT, &[]).await }).await;
    assert_eq!(cleared.unwrap(), Ok(()));
    let shown = messages(&world).await;
    assert!(shown.is_empty(), "{shown:?}");
}

/// The messages of the agent's main chat.
async fn messages(world: &World) -> Vec<Value> {
    let snapshot = world
        .host
        .run(|host| async move { host.conversation().with(&host, |runtime| runtime.snapshot(AGENT)) })
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    snapshot.and_then(|snapshot| snapshot["messages"].as_array().cloned()).unwrap_or_default()
}

/// A message of the app in the agent's main chat (the chat gets its thread then).
async fn seed(world: &World) {
    let message = json!({
        "id": "seeded-1",
        "author": "system",
        "source": "system",
        "text": "Seeded.",
        "createdAt": "2026-01-01T00:00:00.000Z",
        "status": "completed",
    });
    world
        .host
        .run(move |host| async move { codebot_agent_host::conversation::append_system_message(&host, AGENT, message, "test.seed") })
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clear_adds_one_reset_marker_and_a_second_clear_none() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    seed(&world).await;
    assert_eq!(messages(&world).await.len(), 1);
    for _ in 0..2 {
        let cleared = world.host.run(|host| async move { context::clear_agent_context(&host, AGENT, &[]).await }).await;
        assert_eq!(cleared.unwrap(), Ok(()));
        let shown = messages(&world).await;
        assert_eq!(shown.len(), 2, "{shown:?}");
        let marker = &shown[1];
        assert_eq!(marker["itemType"], "context-reset");
        assert_eq!(marker["text"], json!(text("status.agent.contextCleared")));
        assert!(marker["id"].as_str().unwrap().starts_with("context-reset-"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_history_empties_the_chat_and_the_preview() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    seed(&world).await;
    world.host.store().unwrap().update_preview(AGENT, "Seeded.").unwrap();
    let before = agents_changed(&world).len();
    let deleted = world.host.run(|host| async move { context::delete_agent_history(&host, AGENT).await }).await;
    assert_eq!(deleted.unwrap(), Ok(()));
    assert!(messages(&world).await.is_empty());
    assert_eq!(world.host.store().unwrap().get(AGENT).unwrap()["preview"], "");
    let changed = agents_changed(&world);
    assert_eq!(changed.len(), before + 1);
    assert_eq!(changed.last().unwrap()[0]["preview"], "");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_with_a_chat_is_deleted_with_it() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    let workspace = agent(&world).await;
    seed(&world).await;
    assert!(world.host.store().unwrap().get(AGENT).unwrap()["threadId"].is_string());
    world.host.run(|host| async move { removal::delete_agent(&host, AGENT).await }).await.unwrap().unwrap();
    assert!(!world.host.store().unwrap().has(AGENT));
    assert!(!workspace.exists());
}

fn delete_input(message_id: &str) -> DeleteInput {
    DeleteInput { agent_id: AGENT.into(), message_id: message_id.into(), task_id: None }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_is_deleted_from_the_chat() {
    let folder = tempfile::tempdir().unwrap();
    let world = open(folder.path());
    agent(&world).await;
    seed(&world).await;
    let access = Access { member_id: None, delete_any: true };
    let missing = world
        .host
        .run(move |host| async move { message_deletion::delete_conversation_message(&host, &delete_input("nope"), access).await })
        .await
        .unwrap();
    assert_eq!(missing, Err(Failure::Refused(Refusal::NotFound)));
    let forbidden = world
        .host
        .run(|host| async move {
            let access = Access { member_id: Some("someone"), delete_any: false };
            message_deletion::delete_conversation_message(&host, &delete_input("seeded-1"), access).await
        })
        .await
        .unwrap();
    assert_eq!(forbidden, Err(Failure::Refused(Refusal::Forbidden)));
    let deleted = world
        .host
        .run(move |host| async move { message_deletion::delete_conversation_message(&host, &delete_input("seeded-1"), access).await })
        .await
        .unwrap();
    assert_eq!(deleted, Ok(()));
    assert!(messages(&world).await.is_empty());
    assert_eq!(Refusal::NotFound.error().message, text("error.backend.messageDeleteNotFound"));
}
