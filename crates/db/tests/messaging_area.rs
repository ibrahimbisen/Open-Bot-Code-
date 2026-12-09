//! `db:messaging.*` (messaging store and messaging history store): catalogue statements, the composite endpoints
//! (`ensureLink`, `deleteForAgent`, `replaceAllowedRoles`, `savePings`, `historyTrimFiles`) and the paged `historyRecent`.

use codebot_db::endpoints::{Areas, MainDb};
use serde_json::{Value, json};

fn open() -> (tempfile::TempDir, MainDb) {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::new(Some(dir.path().to_path_buf()));
    main.call("db:init", &json!({})).unwrap();
    (dir, main)
}

fn call(main: &MainDb, op: &str, input: Value) -> Value {
    main.call(&format!("db:messaging.{op}"), &input).unwrap_or_else(|e| panic!("{op} failed: {}", e.message))
}

fn q(main: &MainDb, op: &str, args: Value) -> Value {
    call(main, "q", json!({ "op": op, "args": args }))
}

fn count(main: &MainDb, sql: &str) -> i64 {
    main.with_db(|db| db.connection().query_row(sql, [], |r| r.get(0)).unwrap()).unwrap()
}

const T0: &str = "2026-10-01T08:00:00.000Z";

fn connect(main: &MainDb, id: &str) {
    assert_eq!(q(main, "insertConnection", json!([id, "slack", format!("ws-{id}"), "Work", T0, T0])), 1);
}

fn link(main: &MainDb, link_id: &str, thread_id: &str, agent: &str, connection: &str, channel: &str) {
    call(
        main,
        "ensureLink",
        json!({ "commandId": format!("messaging-thread:{link_id}"), "linkId": link_id, "threadId": thread_id, "connectionId": connection,
                "agentId": agent, "platformChannelId": channel, "threadKey": "t1", "isDirect": true, "title": "Chat", "now": T0 }),
    );
}

#[test]
fn connections_senders_and_roles() {
    let (_dir, main) = open();
    connect(&main, "c1");
    connect(&main, "c2");
    assert_eq!(q(&main, "connections", json!([])).as_array().unwrap().len(), 2);
    assert_eq!(q(&main, "connectionForWorkspace", json!(["slack", "ws-c1"]))["connection_id"], "c1");
    assert_eq!(q(&main, "connection", json!(["nope"])), Value::Null);
    assert_eq!(q(&main, "updateConnection", json!([1, "Renamed", "bot", "app", "agent-1", null, "2026-10-01T09:00:00.000Z", "c1"])), 1);
    let row = q(&main, "connection", json!(["c1"]));
    assert_eq!((row["enabled"].clone(), row["workspace_name"].clone(), row["orchestrator_agent_id"].clone()), (json!(1), json!("Renamed"), json!("agent-1")));

    q(&main, "addSender", json!(["c1", "s1", "contact", "Zoe", T0]));
    q(&main, "addSender", json!(["c1", "s2", "group", "Ann", T0]));
    q(&main, "addSender", json!(["c1", "s1", "contact", "Zoe 2", T0]));
    assert_eq!(q(&main, "setSenderMode", json!(["read", "c1", "s2"])), 1);
    assert_eq!(q(&main, "setSenderMode", json!(["read", "c1", "nope"])), 0);
    let senders = q(&main, "allowedSenders", json!(["c1"]));
    // ORDER BY created_at, name: "Ann" before "Zoe 2".
    assert_eq!(senders[0], json!({ "sender_id": "s2", "kind": "group", "name": "Ann", "mode": "read" }));
    assert_eq!(senders[1]["name"], "Zoe 2");
    q(&main, "removeSender", json!(["c1", "s1"]));
    assert_eq!(q(&main, "allowedSenders", json!(["c1"])).as_array().unwrap().len(), 1);

    call(&main, "replaceAllowedRoles", json!({ "connectionId": "c1", "roles": [{ "id": "r1", "name": "Dev" }, { "id": "r2", "name": "Ops" }], "now": T0 }));
    call(&main, "replaceAllowedRoles", json!({ "connectionId": "c1", "roles": [{ "id": "r2", "name": "Ops 2" }], "now": "2026-10-01T10:00:00.000Z" }));
    assert_eq!(q(&main, "allowedRoles", json!(["c1"])), json!([{ "role_id": "r2", "role_name": "Ops 2" }]));
    // The role the call kept keeps its first created_at.
    assert_eq!(count(&main, "SELECT COUNT(*) FROM projection_messaging_allowed_roles WHERE created_at = '2026-10-01T08:00:00.000Z'"), 1);
}

#[test]
fn links_pings_and_agent_delete() {
    let (_dir, main) = open();
    connect(&main, "c1");
    link(&main, "link-1", "thread-1", "agent-1", "c1", "chan-1");
    link(&main, "link-2", "thread-2", "agent-2", "c1", "chan-2");
    assert_eq!(count(&main, "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_type = 'messaging-thread'"), 2);
    assert_eq!(count(&main, "SELECT COUNT(*) FROM orchestration_command_receipts WHERE command_id LIKE 'messaging-thread:%'"), 2);
    let stored = q(&main, "link", json!(["link-1"]));
    assert_eq!((stored["thread_id"].clone(), stored["is_direct"].clone(), stored["history_cursor"].clone()), (json!("thread-1"), json!(1), Value::Null));
    assert_eq!(q(&main, "linkByKey", json!(["c1", "chan-2", "t1"]))["link_id"], "link-2");
    assert_eq!(q(&main, "linkForThread", json!(["thread-2"]))["link_id"], "link-2");
    assert_eq!(q(&main, "links", json!(["agent-1", 200])).as_array().unwrap().len(), 1);
    assert_eq!(q(&main, "executionThreads", json!([])).as_array().unwrap().len(), 2);
    assert_eq!(q(&main, "touchCursor", json!([T0, "cursor-1", "link-1"])), 1);
    assert_eq!(q(&main, "link", json!(["link-1"]))["history_cursor"], "cursor-1");
    // The same command id twice would break the projection; a duplicate link key is refused by the table.
    assert!(main.call("db:messaging.ensureLink", &json!({ "commandId": "other", "linkId": "link-9", "threadId": "thread-9", "connectionId": "c1", "agentId": "agent-1", "platformChannelId": "chan-1", "threadKey": "t1", "isDirect": false, "title": "x", "now": T0 })).is_err());
    assert_eq!(count(&main, "SELECT COUNT(*) FROM projection_threads WHERE thread_id = 'thread-9'"), 0);

    call(&main, "savePings", json!({ "connectionId": "c1", "platformChannelId": "chan-1", "threadKey": "t1", "userIds": ["u1", "u2"], "agentId": "agent-1", "text": "hi", "now": T0 }));
    call(&main, "savePings", json!({ "connectionId": "c1", "platformChannelId": "chan-1", "threadKey": "t1", "userIds": ["u2"], "agentId": "agent-2", "text": "again", "now": T0 }));
    call(&main, "savePings", json!({ "connectionId": "c1", "platformChannelId": "chan-2", "threadKey": "t1", "userIds": ["u3"], "agentId": "agent-2", "text": "kept", "now": T0 }));
    call(&main, "savePings", json!({ "connectionId": "c1", "platformChannelId": "chan-9", "threadKey": "t1", "userIds": ["u4"], "agentId": "agent-1", "text": "unlinked", "now": T0 }));
    assert_eq!(q(&main, "pings", json!(["c1", "chan-1", "t1"])).as_array().unwrap().len(), 2);
    assert_eq!(count(&main, "SELECT COUNT(*) FROM projection_messaging_pings WHERE user_id = 'u2' AND text = 'again'"), 1);

    q(&main, "updateConnection", json!([1, "Work", null, null, "agent-1", null, T0, "c1"]));
    let orchestrator = call(&main, "deleteForAgent", json!({ "agentId": "agent-1", "commandId": "messaging-agent-deleted:agent-1:x", "now": T0 }));
    assert_eq!(orchestrator, json!(["c1"]));
    assert_eq!(count(&main, "SELECT COUNT(*) FROM projection_messaging_threads WHERE agent_id = 'agent-1'"), 0);
    assert_eq!(count(&main, "SELECT COUNT(*) FROM projection_threads WHERE thread_id = 'thread-1'"), 0);
    assert_eq!(count(&main, "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_type = 'messaging-thread' AND aggregate_id = 'link-1'"), 0);
    assert_eq!(count(&main, "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_type = 'messaging-agent'"), 1);
    // Pings in the places of the agent's links go, and so do its pings in places without a link; agent 2's stay.
    assert_eq!(count(&main, "SELECT COUNT(*) FROM projection_messaging_pings WHERE user_id = 'u3'"), 1);
    assert_eq!(count(&main, "SELECT COUNT(*) FROM projection_messaging_pings"), 1);
    assert_eq!(q(&main, "connection", json!(["c1"]))["orchestrator_agent_id"], Value::Null);
    // Agent 2's link stays.
    assert_eq!(count(&main, "SELECT COUNT(*) FROM projection_messaging_threads"), 1);
}

fn entry(main: &MainDb, id: &str, thread: &str, author: &str, sent: &str, files: &str) -> Value {
    q(main, "hSave", json!(["c1", "chan", id, thread, author, "Name", format!("text {id}"), sent, files, "2026-10-02T00:00:00.000Z"]))
}

#[test]
fn history_save_read_edit_and_forget() {
    let (_dir, main) = open();
    connect(&main, "c1");
    assert_eq!(entry(&main, "m1", "t1", "a1", "2026-10-01T10:00:00.000Z", "[]"), 1);
    assert_eq!(entry(&main, "m1", "t1", "a1", "2026-10-01T10:00:00.000Z", "[]"), 0);
    entry(&main, "m2", "t1", "a1", "2026-10-01T10:01:00.000Z", "[]");
    entry(&main, "m3", "t2", "a2", "2026-10-01T10:01:00.000Z", "[]");
    entry(&main, "m4", "t1", "a1", "2026-10-01T10:02:00.000Z", "[]");
    assert_eq!(q(&main, "hSeq", json!(["c1", "chan", "m2", "t1"]))["seq"], 2);
    assert_eq!(q(&main, "hSeq", json!(["c1", "chan", "m3", "t1"])), Value::Null);
    let between = q(&main, "hBetween", json!(["c1", "chan", "t1", 1, 4, 200]));
    assert_eq!(between.as_array().unwrap().iter().map(|r| r["message_id"].as_str().unwrap()).collect::<Vec<_>>(), ["m2"]);
    let latest = q(&main, "hLatest", json!(["c1", "chan", 2]));
    assert_eq!(latest[0]["message_id"], "m4");
    let page = call(&main, "historyRecent", json!({ "connectionId": "c1", "platformChannelId": "chan", "threadKey": "t1", "limit": 2, "offset": 0 }));
    assert_eq!(page.as_array().unwrap().iter().map(|r| r["message_id"].as_str().unwrap()).collect::<Vec<_>>(), ["m4", "m2"]);
    let next = call(&main, "historyRecent", json!({ "connectionId": "c1", "platformChannelId": "chan", "threadKey": "t1", "limit": 2, "offset": 2 }));
    assert_eq!(next.as_array().unwrap().len(), 1);
    // Same sent_at: the newer seq first.
    let all = call(&main, "historyRecent", json!({ "connectionId": "c1", "platformChannelId": "chan", "threadKey": null, "before": "2026-10-01T10:02:00.000Z", "limit": 10, "offset": 0 }));
    assert_eq!(all.as_array().unwrap().iter().map(|r| r["message_id"].as_str().unwrap()).collect::<Vec<_>>(), ["m3", "m2", "m1"]);

    assert_eq!(q(&main, "hEdit", json!(["edited", "c1", "chan", "m1", "a1"])), 1);
    assert_eq!(q(&main, "hEdit", json!(["edited", "c1", "chan", "m1", "someone"])), 0);
    assert_eq!(q(&main, "hForgetMessage", json!(["c1", "chan", "m1", "a2"])), json!([]));
    assert_eq!(q(&main, "hForgetMessage", json!(["c1", "chan", "m1", "a1"])).as_array().unwrap().len(), 1);
    assert_eq!(q(&main, "hPrune", json!(["2026-10-03T00:00:00.000Z"])).as_array().unwrap().len(), 3);
    assert_eq!(q(&main, "hForget", json!(["c1"])), json!([]));
}

#[test]
fn history_files_save_and_trim_oldest_first() {
    let (_dir, main) = open();
    connect(&main, "c1");
    let file = |id: &str, size: u64, path: Option<&str>| {
        let mut f = json!({ "id": id, "name": "n", "mimeType": "image/png", "size": size, "url": "u" });
        if let Some(path) = path {
            f["path"] = json!(path);
        }
        f
    };
    entry(&main, "m1", "t1", "a", "2026-10-01T10:00:00.000Z", &json!([file("f1", 600, Some("/p/1")), file("f2", 100, None)]).to_string());
    entry(&main, "m2", "t1", "a", "2026-10-01T10:01:00.000Z", &json!([file("f3", 500, Some("/p/3"))]).to_string());
    // An entry that is not a valid file is dropped by the rewrite, like `decodeFiles`.
    entry(&main, "m3", "t1", "a", "2026-10-01T10:02:00.000Z", r#"[{"id":"x","path":"/p/bad"}, {"id":"f4","name":"n","mimeType":"m","size":300,"url":"u","path":"/p/4"}]"#);
    assert_eq!(q(&main, "hFiles", json!(["c1", "chan", "m1"]))["files_json"].as_str().unwrap().contains("/p/1"), true);
    // 600 + 500 + 300 = 1400 bytes saved. Limit 700: m1 goes (800 left), then m2 (300 left).
    let removed = call(&main, "historyTrimFiles", json!({ "connectionId": "c1", "maxBytes": 700 }));
    assert_eq!(removed, json!(["/p/1", "/p/3"]));
    let m1 = q(&main, "hFiles", json!(["c1", "chan", "m1"]))["files_json"].as_str().unwrap().to_string();
    assert_eq!(m1, r#"[{"id":"f1","name":"n","mimeType":"image/png","size":600,"url":"u"},{"id":"f2","name":"n","mimeType":"image/png","size":100,"url":"u"}]"#);
    let m3 = q(&main, "hFiles", json!(["c1", "chan", "m3"]))["files_json"].as_str().unwrap().to_string();
    assert!(m3.contains("/p/bad"), "an untouched row keeps its text: {m3}");
    assert_eq!(call(&main, "historyTrimFiles", json!({ "connectionId": "c1", "maxBytes": 700 })), json!([]));
    assert_eq!(q(&main, "hSetFiles", json!(["[]", "c1", "chan", "m3"])), 1);
}

#[test]
fn the_area_is_off_without_its_switch() {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::with_areas(Some(dir.path().to_path_buf()), Areas { memory: true, ..Areas::default() });
    main.call("db:init", &json!({})).unwrap();
    assert!(main.call("db:messaging.q", &json!({ "op": "connections", "args": [] })).unwrap_err().message.contains("switch is not set"));
    assert!(Areas { messaging: true, ..Areas::default() }.methods().contains(&"db:messaging.ensureLink"));
}
