//! `db:projects.*`: the project store dispatches (event, row and receipt in one transaction, replay by command id) and
//! the chat reads and search over a small seeded database.

use codebot_db::endpoints::{Areas, MainDb};
use serde_json::{Value, json};

fn open() -> (tempfile::TempDir, MainDb) {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::new(Some(dir.path().to_path_buf()));
    main.call("db:init", &json!({})).unwrap();
    (dir, main)
}

fn call(main: &MainDb, op: &str, input: Value) -> Value {
    main.call(&format!("db:projects.{op}"), &input).unwrap_or_else(|e| panic!("{op} failed: {}", e.message))
}

fn q(main: &MainDb, op: &str, args: Value) -> Value {
    call(main, "q", json!({ "op": op, "args": args }))
}

fn count(main: &MainDb, sql: &str) -> i64 {
    main.with_db(|db| db.connection().query_row(sql, [], |r| r.get(0)).unwrap()).unwrap()
}

fn exec(main: &MainDb, sql: &str) {
    main.with_db(|db| db.connection().execute_batch(sql).unwrap()).unwrap();
}

fn project(id: &str) -> Value {
    json!({
        "id": id, "name": "Alpha", "color": "#aabbcc", "mainFolder": "/work/alpha", "additionalFoldersJson": "[]",
        "accessLevel": "normal", "defaultRuntimeJson": null, "replyRule": null, "instructions": "", "agentIdsJson": "[\"agent-1\"]",
        "agentWorkspacesJson": "{}", "ownerId": null, "createdAt": "2026-10-01T08:00:00.000Z", "updatedAt": "2026-10-01T08:00:00.000Z", "archivedAt": null,
    })
}

#[test]
fn project_create_update_delete_with_events_and_replay() {
    let (_dir, main) = open();
    let created = call(&main, "create", json!({ "commandId": "project-created:p1", "payloadJson": "{\"project\":{}}", "occurredAt": "2026-10-01T08:00:00.000Z", "project": project("p1") }));
    assert_eq!(created, json!({ "projectId": "p1" }));
    // Same command id: the stored result comes back and nothing changes.
    let again = call(&main, "create", json!({ "commandId": "project-created:p1", "payloadJson": "{}", "occurredAt": "2026-10-01T08:00:00.000Z", "project": project("p1") }));
    assert_eq!(again, created);
    assert_eq!(count(&main, "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_type = 'project'"), 1);
    assert_eq!(count(&main, "SELECT last_event_sequence FROM cb_projects WHERE project_id = 'p1'"), count(&main, "SELECT sequence FROM orchestration_events WHERE aggregate_id = 'p1'"));
    assert_eq!(q(&main, "count", json!([])), json!({ "count": 1 }));
    assert_eq!(q(&main, "get", json!(["p1"]))["name"], "Alpha");
    assert_eq!(q(&main, "get", json!(["nope"])), Value::Null);

    let mut next = project("p1");
    next["name"] = json!("Beta");
    next["updatedAt"] = json!("2026-10-02T08:00:00.000Z");
    next["archivedAt"] = json!("2026-10-03T00:00:00.000Z");
    call(&main, "update", json!({ "commandId": "project.updated:p1:x", "projectId": "p1", "eventType": "project.updated", "payloadJson": "{\"change\":{}}", "occurredAt": next["updatedAt"], "project": next }));
    let row = q(&main, "get", json!(["p1"]));
    assert_eq!((row["name"].clone(), row["archived_at"].clone(), row["created_at"].clone()), (json!("Beta"), json!("2026-10-03T00:00:00.000Z"), json!("2026-10-01T08:00:00.000Z")));
    assert_eq!(q(&main, "list", json!([])).as_array().unwrap().len(), 1);

    // The table checks stay in force (name length).
    let mut bad = project("p2");
    bad["name"] = json!("");
    assert!(main.call("db:projects.create", &json!({ "commandId": "project-created:p2", "payloadJson": "{}", "project": bad })).is_err());
    assert_eq!(count(&main, "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_id = 'p2'"), 0);

    call(&main, "delete", json!({ "commandId": "project-deleted:p1:x", "projectId": "p1", "payloadJson": "{\"projectId\":\"p1\"}" }));
    assert_eq!(count(&main, "SELECT COUNT(*) FROM cb_projects"), 0);
    // The project's own events and receipts went; the delete event itself stays.
    assert_eq!(count(&main, "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_type = 'project'"), 0);
    assert_eq!(count(&main, "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_type = 'projects' AND event_type = 'project.deleted'"), 1);
}

#[test]
fn chat_settings_set_forget_and_unclaimed() {
    let (_dir, main) = open();
    assert_eq!(q(&main, "chat", json!(["t1"])), Value::Null);
    let set = |archived: bool, pinned: bool, unseen: Value| {
        call(&main, "setChat", json!({ "commandId": format!("c{archived}{pinned}"), "threadId": "t1", "payloadJson": "{}", "occurredAt": "2026-10-01T08:00:00.000Z", "now": "2026-10-01T08:00:00.000Z",
            "runtimeJson": "{\"provider\":\"claude\"}", "archived": archived, "pinned": pinned, "unseenOutcome": unseen }));
    };
    set(false, true, json!("completed"));
    set(true, true, Value::Null);
    let row = q(&main, "chat", json!(["t1"]));
    assert_eq!((row["user_archived"].clone(), row["pinned"].clone(), row["unseen_outcome"].clone()), (json!(1), json!(1), Value::Null));
    assert_eq!(row["runtime_json"], "{\"provider\":\"claude\"}");
    assert_eq!(q(&main, "chatsWithoutThread", json!([])), json!([{ "thread_id": "t1" }]));
    call(&main, "forgetChats", json!({ "commandId": "forget", "threadIds": ["t1"], "payloadJson": "{\"threadIds\":[\"t1\"]}" }));
    assert_eq!(q(&main, "chat", json!(["t1"])), Value::Null);
    assert_eq!(count(&main, "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_type = 'project-chat'"), 0);
}

fn seed_threads(main: &MainDb) {
    exec(main, "
      INSERT INTO projection_threads VALUES ('t1', 'agent-1', 'One', NULL, '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 1);
      INSERT INTO projection_threads VALUES ('t2', 'agent-1', 'Two', NULL, '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 1);
      INSERT INTO projection_threads VALUES ('t3', 'agent-2', 'Three', NULL, '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 1);
      INSERT INTO projection_agent_threads (thread_id, agent_id, legacy_task_id, origin, title, title_source, outcome, error, created_at, updated_at, archived_at, last_event_sequence)
        VALUES ('t1', 'agent-1', 'task-1', 'user', 'Deploy plan', 'auto', 'completed', NULL, '2026-10-01T08:00:00.000Z', '2026-10-02T08:00:00.000Z', NULL, 1),
               ('t2', 'agent-1', NULL, 'user', 'Notes', 'auto', NULL, NULL, '2026-10-01T09:00:00.000Z', '2026-10-03T08:00:00.000Z', NULL, 1),
               ('t3', 'agent-2', NULL, 'agent', 'Other', 'auto', NULL, NULL, '2026-10-01T09:00:00.000Z', '2026-10-04T08:00:00.000Z', NULL, 1);
      INSERT INTO projection_thread_messages (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence)
        VALUES ('t1', 'm1', NULL, 'user', 'done', NULL, '2026-10-02T08:00:00.000Z', 1, '{\"text\":\"please Deploy the app\"}', 1),
               ('t1', 'm2', NULL, 'assistant', 'done', 'commentary', '2026-10-02T08:01:00.000Z', 2, '{\"text\":\"deploying now\"}', 1),
               ('t2', 'm3', NULL, 'assistant', 'done', 'skill-event:x', '2026-10-03T08:00:00.000Z', 1, '{\"text\":\"deploy skill\"}', 1),
               ('t2', 'm4', NULL, 'assistant', 'done', NULL, '2026-10-03T08:01:00.000Z', 2, '{\"text\":\"a deploy note\"}', 1);
    ");
}

#[test]
fn chat_queries_and_search_over_seeded_threads() {
    let (_dir, main) = open();
    seed_threads(&main);
    call(&main, "setChat", json!({ "commandId": "s", "threadId": "t2", "payloadJson": "{}", "now": "2026-10-05T00:00:00.000Z", "runtimeJson": null, "archived": false, "pinned": true, "unseenOutcome": "failed" }));
    let agents = json!(["agent-1"]).to_string();
    let page = q(&main, "cqPage", json!([agents, "include", 0, null, 0, 0, "", "", "", 10]));
    // Pinned first, then newest.
    assert_eq!(page.as_array().unwrap().iter().map(|r| r["thread_id"].as_str().unwrap()).collect::<Vec<_>>(), ["t2", "t1"]);
    assert_eq!(page[1]["task_id"], "task-1");
    assert_eq!(page[0]["pinned"], 1);
    let only_archived = q(&main, "cqPage", json!([agents, "only", 1, null, 0, 0, "", "", "", 10]));
    assert_eq!(only_archived, json!([]));
    assert_eq!(q(&main, "cqChat", json!(["agent-1", "task-1", "task-1"]))["thread_id"], "t1");
    assert_eq!(q(&main, "cqChat", json!(["agent-1", "t2", "t2"]))["thread_id"], "t2");
    assert_eq!(q(&main, "cqChatsOfThreads", json!([json!(["t1", "t3"]).to_string()])).as_array().unwrap().len(), 2);
    assert_eq!(q(&main, "cqCounts", json!([json!(["agent-1", "agent-2"]).to_string()])), json!([{ "agent_id": "agent-1", "count": 2 }, { "agent_id": "agent-2", "count": 1 }]));
    assert_eq!(q(&main, "cqThreadIds", json!([agents])).as_array().unwrap().len(), 2);
    assert_eq!(q(&main, "cqUnseen", json!([])), json!([{ "thread_id": "t2", "agent_id": "agent-1", "unseen_outcome": "failed" }]));

    let search = |pattern: &str, multiple: bool, text_args: Value| {
        let mut args = vec![json!(agents), json!(pattern), json!(agents)];
        args.extend(text_args.as_array().unwrap().iter().cloned());
        args.push(json!(11));
        args.push(json!(0));
        call(&main, "chatSearch", json!({ "args": args, "multipleTerms": multiple,
            "excludedTypes": ["commentary", "routine_quiet_answer", "agent_welcome", "channel_resume"],
            "excludedPrefixes": ["skill-event:", "routine-event:"] }))
    };
    let found = search("%deploy%", false, json!(["%deploy%"]));
    let kinds: Vec<(String, Option<String>)> = found.as_array().unwrap().iter().map(|r| (r["kind"].as_str().unwrap().to_string(), r["message_id"].as_str().map(String::from))).collect();
    // Title match of t1, messages m1 and m4 match; m2 (commentary) and m3 (skill event) are skipped. Newest first;
    // the title and m1 share a time, and `kind DESC` puts the title first.
    assert_eq!(kinds, [("message".to_string(), Some("m4".to_string())), ("title".to_string(), None), ("message".to_string(), Some("m1".to_string()))]);
    let several = search("%a deploy%", true, json!(["%deploy%", "%a deploy%"]));
    assert_eq!(several.as_array().unwrap().len(), 1);
    assert_eq!(several[0]["message_id"], "m4");
}

#[test]
fn the_area_is_off_without_its_switch() {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::with_areas(Some(dir.path().to_path_buf()), Areas { memory: true, ..Areas::default() });
    main.call("db:init", &json!({})).unwrap();
    assert!(main.call("db:projects.q", &json!({ "op": "list", "args": [] })).unwrap_err().message.contains("switch is not set"));
    assert!(Areas { projects: true, ..Areas::default() }.methods().contains(&"db:projects.chatSearch"));
}
