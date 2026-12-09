//! `AgentMemories` on the real Rust memory store (`codebot-db`) in a temp directory: the staging of tool calls, the
//! commit when the turn completes, the selection rules and the review apply. (`agent_memories.rs` compares the same
//! code with the recorded TypeScript call log; this test checks that the db backend honors the trait.)
#![cfg(feature = "memory-db")]

use codebot_db::store::CodeBotDb;
use codebot_runtime::memory::agent_memories::{AgentMemories, MemoryHost, ReviewOperation};
use codebot_runtime::memory::backend::{DbMemoryBackend, MemoryBackend, SelectionChange};
use codebot_runtime::tools::ToolCall;
use serde_json::{Value, json};

#[derive(Default)]
struct Host {
    events: Vec<Value>,
    errors: Vec<(String, String)>,
}

impl MemoryHost for Host {
    fn require_known_agent(&mut self, agent_id: &str) -> Result<String, String> {
        if agent_id.starts_with("ghost") {
            Err(format!("Unknown agent {agent_id}"))
        } else {
            Ok(agent_id.to_string())
        }
    }
    fn unload_agent_threads(&mut self, _agent_id: &str) {}
    fn public_thread_id(&mut self, _agent_id: &str, thread_id: &str) -> String {
        thread_id.to_string()
    }
    fn emit(&mut self, event: Value) {
        self.events.push(event);
    }
    fn emit_error(&mut self, code: &str, error: &str, _agent_id: Option<&str>) {
        self.errors.push((code.to_string(), error.to_string()));
    }
}

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "codebot-runtime-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn call(turn: &str, id: &str, tool: &str, args: Value) -> ToolCall {
    ToolCall::new("thread-1", turn, id, tool, args)
}

fn text_of(answer: &Value) -> Value {
    serde_json::from_str(answer["contentItems"][0]["text"].as_str().unwrap()).unwrap()
}

fn plain(text: &str) -> String {
    text.to_string()
}

#[test]
fn staged_remember_commits_when_the_turn_completes() {
    let dir = TempDir::new("stage");
    let db = CodeBotDb::open(&dir.0).unwrap();
    let mut memories = AgentMemories::new(DbMemoryBackend::new(&db), Host::default());
    let id = &plain;

    let answer = memories
        .handle_tool(
            &call("t1", "c1", "remember", json!({ "text": "likes tea" })),
            "agent-a",
            &id,
            true,
        )
        .unwrap();
    assert_eq!(answer["success"], true, "{answer}");
    // Nothing is written until the turn completes.
    assert!(memories.list("agent-a").unwrap().is_empty());

    let changes = memories.finish_turn("t1", "completed").unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        (
            changes[0].0.as_str(),
            changes[0].1.len(),
            changes[0].1[0].action.as_str()
        ),
        ("agent-a", 1, "saved")
    );
    let listed = memories.list("agent-a").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (
            listed[0].text.as_str(),
            listed[0].origin.as_str(),
            listed[0].source_turn_id.as_deref()
        ),
        ("likes tea", "automatic", Some("t1"))
    );

    // A failed turn drops what it staged.
    memories
        .handle_tool(
            &call("t2", "c2", "remember", json!({ "text": "second" })),
            "agent-a",
            &id,
            true,
        )
        .unwrap();
    assert!(memories.finish_turn("t2", "failed").unwrap().is_empty());
    assert_eq!(memories.list("agent-a").unwrap().len(), 1);
}

#[test]
fn search_list_inclusion_and_forget_through_the_db() {
    let dir = TempDir::new("tools");
    let db = CodeBotDb::open(&dir.0).unwrap();
    let mut memories = AgentMemories::new(DbMemoryBackend::new(&db), Host::default());
    let id = &plain;

    let created = memories.create("agent-a", "deploys on friday").unwrap();
    let other = memories.create("agent-a", "prefers dark mode").unwrap();

    let search = memories
        .handle_tool(
            &call("t1", "c1", "search_memories", json!({ "query": "deploys" })),
            "agent-a",
            &id,
            true,
        )
        .unwrap();
    assert_eq!(search["success"], true, "{search}");
    let body = text_of(&search);
    assert_eq!(body["memories"].as_array().map(Vec::len), Some(1), "{body}");

    let page = memories
        .handle_tool(
            &call("t1", "c2", "list_memories", json!({})),
            "agent-a",
            &id,
            true,
        )
        .unwrap();
    assert_eq!(text_of(&page)["memories"].as_array().map(Vec::len), Some(2));

    // Make one essential, as the user, then the agent may not take it back.
    let state = memories.selection_state("agent-a").unwrap();
    let revision = state
        .selections
        .iter()
        .find(|s| s.memory_id == created.id)
        .unwrap()
        .revision;
    memories
        .set_inclusions(
            "agent-a",
            &[SelectionChange {
                memory_id: created.id.clone(),
                inclusion: "essential".into(),
                expected_revision: revision,
            }],
        )
        .unwrap();
    assert_eq!(memories.essential_for("agent-a").unwrap().len(), 1);
    let refused = memories
        .handle_tool(
            &call("t2", "c3", "set_memory_inclusion", json!({ "changes": [{ "memoryId": created.id, "inclusion": "searchable", "expectedRevision": revision + 1 }] })),
            "agent-a",
            &id,
            true,
        )
        .unwrap();
    assert_eq!(refused["success"], false, "{refused}");

    // The user's choice is kept: the agent cannot forget a memory that the user set to essential.
    let kept = memories
        .handle_tool(
            &call(
                "t3",
                "c4",
                "forget_memory",
                json!({ "memoryId": created.id }),
            ),
            "agent-a",
            &id,
            true,
        )
        .unwrap();
    assert_eq!(kept["success"], false, "{kept}");

    // Forget stages a delete that the completed turn commits.
    let forget = memories
        .handle_tool(
            &call("t4", "c5", "forget_memory", json!({ "memoryId": other.id })),
            "agent-a",
            &id,
            true,
        )
        .unwrap();
    assert_eq!(forget["success"], true, "{forget}");
    assert_eq!(
        memories.list("agent-a").unwrap().len(),
        2,
        "still there until the turn completes"
    );
    memories.finish_turn("t4", "completed").unwrap();
    assert!(
        memories
            .list("agent-a")
            .unwrap()
            .iter()
            .all(|m| m.id != other.id)
    );
}

#[test]
fn review_apply_clear_duplicate_and_unknown_agent() {
    let dir = TempDir::new("review");
    let db = CodeBotDb::open(&dir.0).unwrap();
    let mut memories = AgentMemories::new(DbMemoryBackend::new(&db), Host::default());

    let id = |text: &str| text.to_string();
    memories
        .handle_tool(
            &call("t0", "c0", "remember", json!({ "text": "old fact" })),
            "agent-a",
            &id,
            true,
        )
        .unwrap();
    memories.finish_turn("t0", "completed").unwrap();
    let first = memories.list("agent-a").unwrap().remove(0);
    let base = memories.review_base("agent-a").unwrap();
    assert_eq!(base.memories.len(), 1);
    let operations = vec![
        ReviewOperation::Update {
            memory_id: first.id.clone(),
            text: "new fact".into(),
            site: None,
        },
        ReviewOperation::Add {
            text: "another fact".into(),
            inclusion: "searchable".into(),
            site: Some("https://www.Example.org/path".into()),
        },
    ];
    let changes = memories
        .apply_review("agent-a", &base, &operations, "review-1")
        .unwrap();
    assert_eq!(
        changes
            .iter()
            .map(|c| c.action.as_str())
            .collect::<Vec<_>>(),
        ["updated", "saved"]
    );
    let listed = memories.list("agent-a").unwrap();
    assert_eq!(listed.len(), 2);
    assert!(
        listed
            .iter()
            .any(|m| m.site.as_deref() == Some("example.org")),
        "{listed:?}"
    );

    // A review that read its base before a clear applies nothing.
    let stale = memories.review_base("agent-a").unwrap();
    memories.clear("agent-a").unwrap();
    assert!(
        memories
            .apply_review("agent-a", &stale, &operations, "review-2")
            .unwrap()
            .is_empty()
    );
    assert!(memories.list("agent-a").unwrap().is_empty());

    memories.create("agent-a", "kept").unwrap();
    memories.duplicate("agent-a", "agent-b").unwrap();
    assert_eq!(memories.list("agent-b").unwrap().len(), 1);

    assert_eq!(
        memories.list("ghost-1").unwrap_err().message,
        "Unknown agent ghost-1"
    );
}

#[test]
fn the_db_backend_reports_selection_errors_and_rolls_a_transaction_back() {
    let dir = TempDir::new("tx");
    let db = CodeBotDb::open(&dir.0).unwrap();
    let mut backend = DbMemoryBackend::new(&db);
    let memory = backend.create_manual("agent-a", "one").unwrap();
    let error = backend
        .set_inclusions(
            "agent-a",
            &[SelectionChange {
                memory_id: memory.id.clone(),
                inclusion: "essential".into(),
                expected_revision: 99,
            }],
            codebot_runtime::memory::backend::Actor::User,
        )
        .unwrap_err();
    assert!(error.selection, "{error:?}");
    let result = backend.transaction(&mut |inner| {
        inner.create_manual("agent-a", "two")?;
        inner.update_manual("agent-a", "no-such-memory", "x")?;
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(
        backend.list("agent-a").unwrap().len(),
        1,
        "the transaction rolled back"
    );
}

// ---- the review flow on the real store ----

use codebot_runtime::memory::cursors::{FsCursorFile, MemoryReviewCursors};
use codebot_runtime::memory::review::{Begin, MemoryReview, ReviewFailure, ReviewHost, Step};

struct ReviewApp {
    messages: Vec<Value>,
    appended: Vec<Value>,
    active: bool,
}

impl ReviewHost for ReviewApp {
    fn interval(&mut self) -> i64 {
        2
    }
    fn stopping(&mut self) -> bool {
        false
    }
    fn has_spare(&mut self) -> bool {
        true
    }
    fn chat(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        Ok(self.messages.clone())
    }
    fn turn_active(&mut self, _: &str, _: Option<&str>) -> bool {
        self.active
    }
    fn append_system_message(
        &mut self,
        _: &str,
        _: Option<&str>,
        message: &Value,
    ) -> Result<(), String> {
        self.appended.push(message.clone());
        Ok(())
    }
    fn agent(&mut self, id: &str) -> Option<Value> {
        Some(json!({ "id": id, "name": "Helper" }))
    }
    fn background_model(&mut self, _: &Value) -> Result<Option<Value>, String> {
        Ok(Some(json!({ "id": "small" })))
    }
    fn redact(&mut self, text: &str) -> String {
        text.replace("secret-1", "[hidden]")
    }
    fn new_id(&mut self) -> String {
        "fixed".into()
    }
    fn now_iso(&mut self) -> String {
        "2026-01-01T00:00:00.000Z".into()
    }
}

fn user(id: &str, text: &str) -> Value {
    json!({ "id": id, "author": "user", "source": "user", "status": "completed", "text": text })
}

#[test]
fn the_review_flow_saves_memories_the_cursor_and_the_changes_line() {
    let dir = TempDir::new("review-flow");
    let db = CodeBotDb::open(&dir.0).unwrap();
    let mut memories = AgentMemories::new(DbMemoryBackend::new(&db), Host::default());
    let cursor_file = dir.0.join("memory-review-cursors.json");
    let mut review = MemoryReview::new(Some(MemoryReviewCursors::new(&cursor_file, FsCursorFile)));
    let mut app = ReviewApp {
        messages: vec![
            user("m1", "I prefer dark mode"),
            user("m2", "my token is secret-1"),
        ],
        appended: vec![],
        active: false,
    };

    assert!(
        review
            .turn_ended(&mut app, "agent-a", None, true, false)
            .is_empty()
    );
    let steps = review.turn_ended(&mut app, "agent-a", None, true, false);
    let Some(Step::Review(request)) = steps.iter().find(|s| matches!(s, Step::Review(_))).cloned()
    else {
        panic!("{steps:?}")
    };

    let Begin::Model { prompt, .. } = review.begin(&mut app, &mut memories, &request) else {
        panic!("the model is asked")
    };
    assert!(
        prompt.contains("I prefer dark mode") && !prompt.contains("secret-1"),
        "the chat goes to the model redacted"
    );
    let answer = r#"Sure: {"operations":[{"type":"add","text":" Prefers dark mode. ","inclusion":"searchable"}]}"#;
    review.complete(&mut app, &mut memories, &request, Ok(answer.to_string()));
    assert!(review.finished(&mut app, &request.key).is_empty());

    let listed = memories.list("agent-a").unwrap();
    assert_eq!(
        listed.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["Prefers dark mode."]
    );
    assert_eq!(
        listed[0].source_turn_id.as_deref(),
        Some("memory-review-fixed")
    );
    assert_eq!(app.appended.len(), 1);
    assert_eq!(app.appended[0]["id"], "memory-review-fixed:memory-changes");
    assert_eq!(
        app.appended[0]["text"],
        "Memory: 1 saved, 0 updated, 0 forgotten."
    );
    // the cursor is saved to disk: a new review object starts after m2
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&cursor_file).unwrap()).unwrap();
    assert_eq!(saved["cursors"][0]["cursor"], "m2");
    assert_eq!(saved["version"], 1);

    // a failed model call logs nothing here and keeps the cursor; a usage limit is not an error line
    let steps = review.chat_cleared(&mut app, "agent-a");
    let Some(Step::Review(request)) = steps.iter().find(|s| matches!(s, Step::Review(_))).cloned()
    else {
        panic!("{steps:?}")
    };
    app.messages.push(user("m3", "next"));
    assert!(matches!(
        review.begin(&mut app, &mut memories, &request),
        Begin::Model { .. }
    ));
    review.complete(
        &mut app,
        &mut memories,
        &request,
        Err(ReviewFailure::UsageLimit),
    );
    review.finished(&mut app, &request.key);
    assert_eq!(memories.list("agent-a").unwrap().len(), 1);
}

#[test]
fn a_review_that_cannot_change_a_hidden_memory_and_holds_lines_while_a_turn_runs() {
    let dir = TempDir::new("review-hidden");
    let db = CodeBotDb::open(&dir.0).unwrap();
    let mut memories = AgentMemories::new(DbMemoryBackend::new(&db), Host::default());
    let secret = memories.create("agent-a", "the token is secret-1").unwrap();
    let mut review: MemoryReview<FsCursorFile> = MemoryReview::new(None);
    let mut app = ReviewApp {
        messages: vec![user("m1", "hello")],
        appended: vec![],
        active: true,
    };
    let steps = review.chat_cleared(&mut app, "agent-a");
    let Some(Step::Review(request)) = steps.iter().find(|s| matches!(s, Step::Review(_))).cloned()
    else {
        panic!("{steps:?}")
    };
    assert!(matches!(
        review.begin(&mut app, &mut memories, &request),
        Begin::Model { .. }
    ));
    // the model may not forget or change a memory whose text was redacted for it; the add goes through
    let answer = format!(
        r#"{{"operations":[{{"type":"forget","memoryId":"{}"}},{{"type":"add","text":"Likes tea","inclusion":"searchable"}}]}}"#,
        secret.id
    );
    review.complete(&mut app, &mut memories, &request, Ok(answer));
    review.finished(&mut app, &request.key);
    assert_eq!(
        memories.list("agent-a").unwrap().len(),
        2,
        "the redacted memory stays"
    );
    assert!(app.appended.is_empty(), "a turn runs: the line is held");
    app.active = false;
    review.turn_ended(&mut app, "agent-a", None, false, false);
    assert_eq!(app.appended.len(), 1, "shown when the turn ends");
}
