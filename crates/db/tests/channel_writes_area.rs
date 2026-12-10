//! Rust-side checks of the channel-store writes (`db:channels.commit|deleteMessage|deleteHistory|createContext|
//! clearAgentContexts|acceptContext|saveSummary|markRead`) and the mailbox catalogue (`db:mailbox.q`). The equality with
//! the TypeScript store is checked end to end by `src/main/rust-bridge/db-channelstore-routing.test.ts` and
//! `db-mailbox-routing.test.ts` (real helper, TS-only copy); these tests keep the Rust behaviour pinned without Node.

use codebot_db::endpoints::MainDb;
use serde_json::{Value, json};

const AT: &str = "2026-12-01T08:00:00.000Z";

fn open() -> (tempfile::TempDir, MainDb) {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::new(Some(dir.path().to_path_buf()));
    main.call("db:init", &json!({})).unwrap();
    (dir, main)
}

fn channel(revision: i64) -> Value {
    json!({ "id": "c1", "name": "Ops", "title": "T", "instructions": "i", "members": [{ "agentId": "ag1" }], "leadAgentId": "ag1", "archived": false, "revision": revision, "createdAt": AT })
}

fn message(id: &str, text: &str, status: &str) -> Value {
    json!({
        "id": id, "channelId": "c1", "sequence": 0,
        "author": { "kind": "member", "id": "u1", "name": "Una" }, "taskId": null, "superseded": false,
        "message": { "id": id, "text": text, "createdAt": AT, "author": "user", "status": status }
    })
}

fn count(main: &MainDb, sql: &str) -> i64 {
    main.with_db(|db| db.connection().query_row(sql, [], |r| r.get(0)).unwrap())
        .unwrap()
}

fn text(main: &MainDb, sql: &str) -> String {
    main.with_db(|db| {
        db.connection()
            .query_row(sql, [], |r| r.get::<_, String>(0))
            .unwrap()
    })
    .unwrap()
}

#[test]
fn channel_writes_follow_the_typescript_rules() {
    let (_dir, main) = open();
    let call = |method: &str, input: Value| {
        main.call(method, &input)
            .unwrap_or_else(|e| panic!("{method}: {}", e.message))
    };

    // commit: the channel, two messages with assigned sequences, and one event.
    call(
        "db:channels.commit",
        json!({
            "commandId": "channels:op-1", "now": AT, "flags": [false, false],
            "payload": { "channel": channel(1), "messages": [message("m1", "hello", "completed"), message("m2", "hi", "streaming")], "tasks": [], "assignments": [] }
        }),
    );
    assert_eq!(
        count(&main, "SELECT COUNT(*) FROM projection_channel_messages"),
        2
    );
    assert_eq!(
        count(
            &main,
            "SELECT sequence FROM projection_channel_messages WHERE message_id = 'm2'"
        ),
        2
    );
    assert_eq!(
        text(
            &main,
            "SELECT occurred_at FROM orchestration_events WHERE command_id = 'channels:op-1'"
        ),
        AT
    );

    // The same command id again: the stored receipt, no second event.
    call(
        "db:channels.commit",
        json!({
            "commandId": "channels:op-1", "now": AT, "flags": [],
            "payload": { "channel": channel(1), "messages": [message("m9", "never", "completed")], "tasks": [], "assignments": [] }
        }),
    );
    assert_eq!(
        count(
            &main,
            "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_type = 'channel'"
        ),
        1
    );

    // A context and an accepted position; a flagged change below it resets the position and the summary.
    let context = call(
        "db:channels.createContext",
        json!({ "commandId": "channel-context:c1:ag1", "channelId": "c1", "agentId": "ag1", "threadId": "t-1", "now": AT }),
    );
    assert_eq!(
        context,
        json!({ "threadId": "t-1", "sessionId": null, "throughSequence": 0, "summaryVersion": 0 })
    );
    call(
        "db:channels.acceptContext",
        json!({ "commandId": "channel-context-accepted:1", "channelId": "c1", "agentId": "ag1", "sessionId": "s1", "throughSequence": 2, "summaryVersion": 1, "now": AT }),
    );
    call(
        "db:channels.saveSummary",
        json!({ "commandId": "channel-summary:c1:1", "channelId": "c1", "summary": { "version": 1, "throughSequence": 2, "text": "so far" }, "now": AT }),
    );
    assert_eq!(
        count(
            &main,
            "SELECT through_sequence FROM projection_channel_contexts"
        ),
        2
    );
    call(
        "db:channels.commit",
        json!({
            "commandId": "channels:op-2", "now": AT, "flags": [true],
            "payload": { "channel": channel(2), "messages": [message("m1", "changed", "completed")], "tasks": [], "assignments": [] }
        }),
    );
    assert_eq!(
        count(
            &main,
            "SELECT through_sequence FROM projection_channel_contexts"
        ),
        0
    );
    assert_eq!(
        count(&main, "SELECT version FROM projection_channel_summaries"),
        2
    );
    assert_eq!(
        text(&main, "SELECT text FROM projection_channel_summaries"),
        ""
    );

    // The same captured message three times: the first event stays as the anchor, the middle one and its receipt go away.
    for (index, body) in ["one", "two", "three"].iter().enumerate() {
        call(
            "db:channels.commit",
            json!({
                "commandId": format!("channels:capture:c1:\"m5\":{index}"), "now": AT, "flags": [index == 1],
                "supersede": { "prefix": "channels:capture:c1:\"m5\":" },
                "payload": { "channel": channel(3 + index as i64), "messages": [message("m5", body, "completed")], "tasks": [], "assignments": [] }
            }),
        );
    }
    assert_eq!(
        count(
            &main,
            "SELECT COUNT(*) FROM orchestration_events WHERE command_id LIKE 'channels:capture:%'"
        ),
        2
    );
    assert_eq!(
        count(
            &main,
            "SELECT COUNT(*) FROM orchestration_command_receipts WHERE command_id LIKE 'channels:capture:%'"
        ),
        2
    );

    // markRead returns the stored channel and only moves a cursor forward.
    let read = call(
        "db:channels.markRead",
        json!({ "commandId": "channel-read:u2:r1", "channelId": "c1", "memberId": "u2", "throughSequence": 3, "now": AT }),
    );
    assert_eq!(read["id"], "c1");
    call(
        "db:channels.markRead",
        json!({ "commandId": "channel-read:u2:r2", "channelId": "c1", "memberId": "u2", "throughSequence": 1, "now": AT }),
    );
    assert_eq!(
        count(
            &main,
            "SELECT through_sequence FROM projection_channel_reads WHERE member_id = 'u2'"
        ),
        3
    );
    assert!(main.call("db:channels.markRead", &json!({ "commandId": "x", "channelId": "nope", "memberId": "u2", "throughSequence": 1, "now": AT })).is_err());
    // With the caller's decoded channel as `result`, the receipt keeps it (TS keeps `this.get(channelId)`); a replay
    // returns it.
    let decoded = json!({ "id": "c1", "decoded": true });
    let input = json!({ "commandId": "channel-read:u3:r1", "channelId": "c1", "memberId": "u3", "throughSequence": 2, "now": AT, "result": decoded });
    assert_eq!(call("db:channels.markRead", input.clone()), decoded);
    assert_eq!(call("db:channels.markRead", input), decoded);
    let receipt: String = main
        .with_db(|db| {
            db.connection().query_row(
                "SELECT result_json FROM orchestration_command_receipts WHERE command_id = 'channel-read:u3:r1'",
                [],
                |row| row.get(0),
            )
        })
        .unwrap()
        .unwrap();
    assert_eq!(receipt, r#"{"id":"c1","decoded":true}"#);

    // deleteMessage: the row and every stored event that carried the message become the deleted shape.
    call(
        "db:channels.deleteMessage",
        json!({
            "commandId": "channels:message-deleted:c1:m1:1", "now": AT, "entryId": "m1", "flags": [false],
            "deleted": { "id": "m1", "channelId": "c1", "sequence": 1, "author": { "kind": "member", "id": "u1", "name": "Una" }, "taskId": null, "superseded": false, "deleted": true,
                         "message": { "id": "m1", "author": "user", "text": "", "createdAt": AT, "status": "completed" } },
            "payload": { "channel": channel(5), "messages": [{ "id": "m1", "channelId": "c1", "sequence": 1, "author": { "kind": "member", "id": "u1", "name": "Una" }, "taskId": null, "superseded": false, "deleted": true,
                         "message": { "id": "m1", "author": "user", "text": "", "createdAt": AT, "status": "completed" } }], "tasks": [], "assignments": [] }
        }),
    );
    assert_eq!(
        count(
            &main,
            "SELECT COUNT(*) FROM projection_channel_messages WHERE json_extract(message_json, '$.deleted') = 1"
        ),
        1
    );
    assert_eq!(
        count(
            &main,
            "SELECT COUNT(*) FROM orchestration_events WHERE instr(payload_json, '\"text\":\"hello\"') > 0"
        ),
        0
    );

    // clearAgentContexts keeps the thread row but drops its history; deleteHistory hides every message.
    call(
        "db:channels.clearAgentContexts",
        json!({ "commandId": "channel-agent-contexts-cleared:ag1:1", "agentId": "ag1", "threadIds": ["t-1"], "now": AT }),
    );
    assert_eq!(
        count(&main, "SELECT COUNT(*) FROM projection_channel_contexts"),
        1
    );
    call(
        "db:channels.deleteHistory",
        json!({
            "commandId": "channels:history-deleted:c1:1", "now": AT,
            "payload": { "channel": channel(6), "messages": [], "tasks": [], "assignments": [] },
            "summary": { "version": 3, "throughSequence": 4, "text": "" }
        }),
    );
    assert_eq!(
        count(
            &main,
            "SELECT COUNT(*) FROM projection_channel_messages WHERE json_extract(message_json, '$.deleted') IS NOT 1"
        ),
        0
    );
    assert_eq!(
        count(&main, "SELECT version FROM projection_channel_summaries"),
        3
    );

    // After a delete a message that is not itself a deletion stays deleted.
    call(
        "db:channels.commit",
        json!({
            "commandId": "channels:op-9", "now": AT, "flags": [false],
            "payload": { "channel": channel(7), "messages": [message("m1", "back", "completed")], "tasks": [], "assignments": [] }
        }),
    );
    assert_eq!(
        count(
            &main,
            "SELECT COUNT(*) FROM projection_channel_messages WHERE message_id = 'm1' AND json_extract(message_json, '$.deleted') = 1"
        ),
        1
    );
}

#[test]
fn channel_leftover_reads_answer_like_the_ts_statements() {
    let (_dir, main) = open();
    let call = |method: &str, input: Value| {
        main.call(method, &input)
            .unwrap_or_else(|e| panic!("{method}: {}", e.message))
    };
    let tasks = json!([
        { "id": "t1", "channelId": "c1", "parentTaskId": null, "rootTaskId": "t1", "ownerAgentId": "ag1", "requestMessageId": "m1", "instruction": "x", "attachmentDraftIds": [], "expectedResult": "", "sourceMessageIds": [], "dependencies": [], "resources": [], "state": "running", "revision": 1, "assignmentCount": 1, "error": null }
    ]);
    let assignments = json!([
        { "id": "a1", "channelId": "c1", "taskId": "t1", "agentId": "ag1", "taskRevision": 1, "requestMessageId": null, "resources": [], "deliveryId": null, "turnId": null, "state": "queued", "throughSequence": 0, "summaryVersion": 0, "awaitedTaskIds": [], "pendingRevision": null, "pendingOutcome": null },
        { "id": "a2", "channelId": "c1", "taskId": "t1", "agentId": "ag2", "taskRevision": 1, "requestMessageId": null, "resources": [], "deliveryId": "d2", "turnId": null, "state": "running", "throughSequence": 0, "summaryVersion": 0, "awaitedTaskIds": [], "pendingRevision": null, "pendingOutcome": null }
    ]);
    call(
        "db:channels.commit",
        json!({
            "commandId": "channels:seed", "now": AT, "flags": [false, false],
            "payload": { "channel": channel(1), "messages": [message("m1", "a", "completed"), message("m2", "b", "completed")], "tasks": tasks, "assignments": assignments }
        }),
    );
    let q = |op: &str, args: Value| call("db:channels.q", json!({ "op": op, "args": args }));
    assert_eq!(
        q("chAssignmentsInStates", json!(["c1", "queued", "running"]))
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        q("chAssignmentsInStates", json!(["c1", "failed"]))
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(q("chHasAssignmentInState", json!(["running"])).is_object());
    assert!(q("chHasAssignmentInState", json!(["failed"])).is_null());
    assert!(
        q(
            "chHasAgentAssignmentInState",
            json!(["ag1", "queued", "running"])
        )
        .is_object()
    );
    assert!(q("chHasAgentAssignmentInState", json!(["ag1", "running"])).is_null());
    // Work of an agent, ranked by the order of the states (args: agent, states, states).
    let work = q(
        "chAgentWork",
        json!(["ag2", "queued", "running", "queued", "running"]),
    );
    assert_eq!(work.as_array().unwrap().len(), 1);
    assert_eq!(q("chStoredSequence", json!(["c1"]))["sequence"], 2);
    assert_eq!(
        q("chStoredSequence", json!(["none"]))["sequence"],
        Value::Null
    );
    assert_eq!(q("chOlderExtent", json!(["c1", "c1", 2]))["older_count"], 1);
    assert_eq!(
        q("chTaskCounts", json!(["c1"])),
        json!({ "running": 1, "open": 1 })
    );
    assert_eq!(q("chArchivedIds", json!([])), json!([]));
    assert!(q("chSummaryRows", json!([])).as_array().unwrap().len() == 1);
    assert_eq!(q("chMemberFolders", json!([])), json!([]));
    assert!(q("chExistingMessage", json!(["c1", "m1"]))["message_json"].is_string());
    assert!(q("chExistingMessage", json!(["c1", "zz"])).is_null());
    assert!(
        main.call("db:channels.q", &json!({ "op": "chNope", "args": [] }))
            .is_err()
    );
}

#[test]
fn mailbox_catalogue_runs_its_statements() {
    let (_dir, main) = open();
    main.with_db(|db| {
        let c = db.connection();
        c.execute("INSERT INTO projection_threads (thread_id, agent_id, title, created_at, updated_at, last_event_sequence) VALUES ('t1', 'a1', 'T', ?, ?, 0)", [AT, AT]).unwrap();
        c.execute(
            "INSERT INTO projection_thread_messages (thread_id, message_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence, group_start, group_first, group_id, turn_rank, turn_id)
             VALUES ('t1', 'm1', 'user', 'completed', 'message', ?, 0, '{\"id\":\"m1\"}', 0, ?, 1, 'g', 0, 'turn1')",
            [AT, AT],
        )
        .unwrap();
        c.execute(
            "INSERT INTO projection_provider_sessions (id, thread_id, provider, external_session_id, model, effort, state, created_at, updated_at, last_event_sequence) VALUES ('s1', 't1', 'claude', 'ext-1', 'm', 'e', 'active', ?, ?, 0)",
            [AT, AT],
        )
        .unwrap();
        c.execute("INSERT INTO provider_history_imports (session_id, thread_id, provider, external_session_id, cursor_json, state, created_at, updated_at) VALUES ('h1', 't1', 'claude', 'ext-1', NULL, 'complete', ?, ?)", [AT, AT]).unwrap();
        c.execute("INSERT INTO provider_history_turns (session_id, turn_id, turn_status, turn_started_at, complete, imported, updated_at) VALUES ('h1', 'turn1', NULL, NULL, 1, 0, ?)", [AT]).unwrap();
    })
    .unwrap();
    let q = |op: &str, args: Value| {
        main.call("db:mailbox.q", &json!({ "op": op, "args": args }))
            .unwrap_or_else(|e| panic!("{op}: {}", e.message))
    };
    assert_eq!(
        q("threadMessages", json!(["t1"])).as_array().unwrap().len(),
        1
    );
    assert_eq!(
        q("chatsOfSessions", json!(["a1", "claude"])),
        json!([{ "session_id": "ext-1", "thread_id": "t1" }])
    );
    assert_eq!(
        q("historyImportSession", json!(["claude", "ext-1"])),
        json!({ "session_id": "h1", "state": "complete", "thread_id": "t1" })
    );
    assert_eq!(
        q("providerSession", json!(["claude", "ext-1"])),
        json!({ "id": "s1", "thread_id": "t1" })
    );
    assert_eq!(q("turnWaiting", json!(["h1"])), json!({ "waiting": 1 }));
    assert!(q("storedTurnReport", json!(["t1", "turn1"])).is_null());
    assert_eq!(
        q("storedPromptTurnId", json!(["t1", "m1"])),
        json!({ "turn_id": "turn1" })
    );
    assert_eq!(
        q(
            "narrationIdentity",
            json!(["t1", "turn1", 16, "turn1:narration:"])
        ),
        json!([])
    );
    assert_eq!(
        q("storedTurnMessages", json!(["t1", "m1", "m2"]))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        main.call("db:mailbox.q", &json!({ "op": "nope", "args": [] }))
            .is_err()
    );
}
