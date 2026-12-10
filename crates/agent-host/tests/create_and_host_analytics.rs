//! GAPS2: `agent:create` (a welcome message of a new agent) and `host:get-analytics` on a real host with a real
//! store and database. The TypeScript behaviour is `AgentService.createAgent` / `#sendUserMessage` (welcome) and
//! `AgentService.getHostAnalytics` in `src/backend/agent-service.ts`; the report itself is replayed against the
//! recording in `analytics.rs`.
use codebot_agent_host::analytics::get_host_analytics;
use codebot_agent_host::lifecycle::create;
use codebot_agent_host::{AgentHost, AgentHostConfig};
use codebot_app_services::AppServices;
use codebot_db::endpoints::MainDb;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn open(folder: &Path) -> Arc<AgentHost> {
    AgentHost::new(AgentHostConfig {
        user_data: folder.join("userData"),
        home: folder.join("home"),
        app_version: "0.0.0".into(),
        db: Arc::new(MainDb::new(None)),
        services: AppServices::not_ready(),
    })
}

fn range(extra: Value) -> Value {
    let mut input = json!({ "startDate": "2026-01-01", "endDate": "2026-01-31", "timeZone": "UTC" });
    input.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    input
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_host_report_refuses_an_unknown_agent_but_not_the_workflows_id() {
    let folder = tempfile::tempdir().unwrap();
    let host = open(folder.path());
    let report = host.run(|host| async move { get_host_analytics(&host, &range(json!({}))) }).await.unwrap().unwrap();
    assert!(report.get("agents").is_some(), "{report}");
    let workflows = host
        .run(|host| async move { get_host_analytics(&host, &range(json!({ "agentId": "codebot:workflows" }))) })
        .await
        .unwrap();
    assert!(workflows.is_ok());
    let unknown = host
        .run(|host| async move { get_host_analytics(&host, &range(json!({ "agentId": "agent-nobody" }))) })
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(unknown.message, codebot_agent_host::texts::text("error.team.agentNotFound"));
    let invalid = host
        .run(|host| async move { get_host_analytics(&host, &range(json!({ "agentId": 5 }))) })
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(invalid.message, "Invalid analytics agent filter.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_created_agent_without_a_first_message_is_refused_and_leaves_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let host = open(folder.path());
    let input = json!({ "name": "Scout", "description": "d", "avatarSeed": "seed-1", "avatarHue": null, "initialMessage": "  " });
    let failure = host
        .run(move |host| async move { create::create_agent(&host, input.as_object().unwrap(), None, None, None, true).await })
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(failure.message, codebot_agent_host::texts::text("error.agent.initialMessageRequired"));
    assert!(host.store().unwrap().list().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_whose_first_message_fails_removes_the_agent_again() {
    let folder = tempfile::tempdir().unwrap();
    let host = open(folder.path());
    let input = json!({ "name": "Scout", "description": "d", "avatarSeed": "seed-1", "avatarHue": null, "initialMessage": "Hello" });
    let result = host
        .run(move |host| async move { create::create_agent(&host, input.as_object().unwrap(), None, None, None, true).await })
        .await
        .unwrap();
    // No provider is signed in on a test host: the send fails and the agent is rolled back (`#createAgent`).
    assert!(result.is_err());
    assert!(host.store().unwrap().list().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_skill_line_is_shown_when_the_turn_has_ended() {
    use codebot_agent_host::skill_suggestion::{flush_held_lines, hold_line};
    let folder = tempfile::tempdir().unwrap();
    let host = open(folder.path());
    host.store().unwrap().get_or_create("agent-1", Some("Ada"), None).await.unwrap();
    let line = json!({
        "id": "memory-review-x:skill-created", "turnId": "memory-review-x", "author": "system", "source": "system",
        "status": "completed", "createdAt": "2026-01-01T00:00:00.000Z",
        "itemType": "skill-event:created:local-skill-12345678-1234-1234-1234-123456789abc:1", "text": "Deploy app",
    });
    let shown = |host: &Arc<AgentHost>| {
        let snapshot = codebot_agent_host::conversation::read(host, "agent-1").unwrap();
        snapshot["messages"].as_array().unwrap().iter().filter(|m| m["id"] == "memory-review-x:skill-created").count()
    };
    hold_line(&host, "agent-1", line);
    assert_eq!(shown(&host), 0);
    let flushing = Arc::clone(&host);
    host.run(move |host| async move { flush_held_lines(&host, "agent-1"); let _ = &flushing; }).await.unwrap();
    assert_eq!(shown(&host), 1);
    // A second flush has nothing left to show.
    flush_held_lines(&host, "agent-1");
    assert_eq!(shown(&host), 1);
}
