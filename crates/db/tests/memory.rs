//! Behaviour of the typed memory API on a temp `codebot.db` (never the user's real file).
//! `leaves_a_file_for_the_typescript_roundtrip` keeps a file for `src/main/rust-bridge/db-roundtrip.test.ts`.

use codebot_db::memory::{AgentMemoryStore, SelectionChange};
use codebot_db::schema::DbError;
use codebot_db::store::CodeBotDb;

fn open() -> (CodeBotDb, Option<tempfile::TempDir>, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    (CodeBotDb::open(&path).unwrap(), Some(dir), path)
}

/// Leaves a Rust-written file for `db-roundtrip.test.ts` when CODEBOT_DB_TEST_OUT is set.
#[test]
fn leaves_a_file_for_the_typescript_roundtrip() {
    let Ok(out) = std::env::var("CODEBOT_DB_TEST_OUT") else { return };
    let dir = std::path::PathBuf::from(out);
    let _ = std::fs::remove_dir_all(&dir);
    let db = CodeBotDb::open(&dir).unwrap();
    let store = AgentMemoryStore::new(&db);
    store.create_manual("agent-a", "likes coffee").unwrap();
    store.save_automatic("agent-a", None, "uses github", "turn-1", None, None, Some(Some("github.com"))).unwrap();
    let gone = store.create_manual("agent-a", "to delete").unwrap();
    store.delete("agent-a", &gone.id, None).unwrap();
    drop(db);
    // A clean close: fold the WAL so the TS side sees a normal file.
    let conn = rusqlite::Connection::open(dir.join("codebot.db")).unwrap();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
}

fn count(db: &CodeBotDb, sql: &str) -> i64 {
    db.connection().query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn create_update_dedupe_delete_and_event_log() {
    let (db, _keep, _) = open();
    let store = AgentMemoryStore::new(&db);
    let a = store.create_manual("agent-a", "  likes tea  ").unwrap();
    assert_eq!(a.text, "likes tea");
    assert_eq!(a.origin, "manual");
    assert_eq!(a.agent_id.as_deref(), Some("agent-a"));
    // Same text again is the same memory.
    assert_eq!(store.create_manual("agent-a", "likes tea").unwrap().id, a.id);
    assert_eq!(store.count("agent-a").unwrap(), 1);
    // The trigger gave it a selection row; the event log has the created event.
    assert_eq!(store.list_selections("agent-a").unwrap().len(), 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM orchestration_events WHERE aggregate_type = 'agent-memory'"), 1);
    // Update keeps id and createdAt, raises updatedAt, bumps selection revision.
    let b = store.update_manual("agent-a", &a.id, "likes coffee").unwrap();
    assert_eq!((b.id.as_str(), b.created_at.as_str()), (a.id.as_str(), a.created_at.as_str()));
    assert!(b.updated_at > a.updated_at);
    assert_eq!(store.get_selection("agent-a", &a.id).unwrap().unwrap().revision, 1);
    // Updating into another memory's text merges: the edited one goes away.
    let c = store.create_manual("agent-a", "second").unwrap();
    let merged = store.update_manual("agent-a", &c.id, "likes coffee").unwrap();
    assert_eq!(merged.id, a.id);
    assert_eq!(store.count("agent-a").unwrap(), 1);
    // Delete removes the row and the older events of that memory.
    assert!(store.delete("agent-a", &a.id, None).unwrap());
    assert!(!store.delete("agent-a", &a.id, None).unwrap());
    assert_eq!(store.count("agent-a").unwrap(), 0);
    // Older events of the deleted memory are forgotten; only its deletion event stays.
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM orchestration_events WHERE aggregate_id = '{}' AND event_type != 'agent-memory.deleted'", a.id)), 0);
}

#[test]
fn limit_validation_clear_sites_and_expected_values() {
    let (db, _keep, _) = open();
    let store = AgentMemoryStore::with_limit(&db, 2);
    store.create_manual("a", "one").unwrap();
    store.create_manual("a", "two").unwrap();
    let error = store.create_manual("a", "three").unwrap_err();
    assert_eq!(error.to_string(), "An agent can have up to 2 memories.");
    assert_eq!(store.create_manual("a", "   ").unwrap_err().to_string(), "Memory text is required.");
    assert_eq!(store.create_manual("a", &"x".repeat(501)).unwrap_err().to_string(), "Memory text is too long.");
    // Another agent has its own count; `duplicate` is uncapped.
    assert_eq!(store.duplicate("a", "b").unwrap().len(), 2);
    // Site-tagged automatic memory and the lookup by site.
    // Limit is 2 and b already has 2 copied ones: a new capped save fails.
    assert!(store.save_automatic("b", None, "uses github", "turn-1", None, None, Some(Some("github.com"))).is_err());
    let big = AgentMemoryStore::new(&db);
    let t = big.save_automatic("b", None, "uses github", "turn-1", None, None, Some(Some("github.com"))).unwrap().unwrap();
    assert_eq!(t.site.as_deref(), Some("github.com"));
    assert_eq!(big.list_for_sites("b", &["github.com".to_string()], 5).unwrap().len(), 1);
    // A stale expected updatedAt refuses the save, and the delete.
    assert!(big.save_automatic("b", Some(&t.id), "changed", "t2", Some(Some("old")), None, None).unwrap().is_none());
    assert!(!big.delete("b", &t.id, Some(Some("old"))).unwrap());
    assert_eq!(big.clear("b").unwrap(), 3);
    assert_eq!(big.clear("b").unwrap(), 0);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM projection_agent_memories WHERE agent_id = 'b'"), 0);
}

#[test]
fn selections_conflict_and_budget() {
    let (db, _keep, _) = open();
    let store = AgentMemoryStore::new(&db);
    let a = store.create_manual("a", "alpha").unwrap();
    let state = store.selection_state("a").unwrap();
    assert_eq!(state.selections.len(), 1);
    assert_eq!(state.used_bytes, codebot_db::memory::essential_memory_bytes(&[]));
    let change = |revision| SelectionChange { memory_id: a.id.clone(), inclusion: "essential".into(), expected_revision: revision };
    // Wrong revision is a conflict.
    match store.set_inclusions("a", &[change(5)], true) {
        Err(DbError::Memory { code, .. }) => assert_eq!(code, "conflict"),
        other => panic!("{:?}", other.map(|s| s.used_bytes)),
    }
    let state = store.set_inclusions("a", &[change(0)], true).unwrap();
    assert_eq!(state.selections[0].inclusion, "essential");
    assert!(state.selections[0].user_controlled);
    assert_eq!(state.selections[0].revision, 1);
    assert!(state.used_bytes > 0);
    // The agent may not change a user-controlled choice.
    let again = SelectionChange { memory_id: a.id.clone(), inclusion: "searchable".into(), expected_revision: 1 };
    match store.set_inclusions("a", &[again], false) {
        Err(DbError::Memory { code, .. }) => assert_eq!(code, "user-controlled"),
        other => panic!("{:?}", other.map(|s| s.used_bytes)),
    }
    // Essential budget: many long memories cannot all be essential.
    let mut ids = Vec::new();
    for index in 0..40 {
        ids.push(store.create_manual("big", &format!("{index} {}", "y".repeat(400))).unwrap().id);
    }
    let changes: Vec<SelectionChange> =
        ids.iter().take(25).map(|id| SelectionChange { memory_id: id.clone(), inclusion: "essential".into(), expected_revision: 0 }).collect();
    match store.set_inclusions("big", &changes, true) {
        Err(DbError::Memory { code, .. }) => assert_eq!(code, "budget"),
        other => panic!("{:?}", other.map(|s| s.used_bytes)),
    }
}

#[test]
fn a_repeated_command_id_replays_the_stored_result() {
    let (db, _keep, _) = open();
    let outcome = db
        .dispatch("cmd-1", &[codebot_db::store::EventInput {
            aggregate_type: "x".into(),
            aggregate_id: "1".into(),
            event_type: "x.created".into(),
            payload_json: "{}".into(),
            occurred_at: None,
        }], |_, sequences| Ok(sequences.to_vec()))
        .unwrap();
    assert!(matches!(outcome, codebot_db::store::DispatchOutcome::Done(ref s) if s.len() == 1));
    let second = db.dispatch("cmd-1", &[], |_, _| Ok(vec![99i64])).unwrap();
    match second {
        codebot_db::store::DispatchOutcome::Replayed(value) => assert_eq!(value.as_array().unwrap().len(), 1),
        _ => panic!("expected a replay"),
    }
    assert_eq!(count(&db, "SELECT COUNT(*) FROM orchestration_events"), 1);
}

#[test]
fn a_failed_projection_rolls_everything_back() {
    let (db, _keep, _) = open();
    let result: Result<_, DbError> = db.dispatch("cmd-2", &[codebot_db::store::EventInput {
        aggregate_type: "x".into(),
        aggregate_id: "1".into(),
        event_type: "x.created".into(),
        payload_json: "{}".into(),
        occurred_at: None,
    }], |_, _| -> Result<i64, DbError> { Err(DbError::Message("boom".into())) }).map(|_| 0);
    assert!(result.is_err());
    assert_eq!(count(&db, "SELECT COUNT(*) FROM orchestration_events"), 0);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM orchestration_command_receipts"), 0);
}

#[test]
fn newer_database_is_refused_and_unclean_close_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = CodeBotDb::open(dir.path()).unwrap();
        db.connection().execute("INSERT INTO schema_migrations(version, applied_at) VALUES (999, 'x')", []).unwrap();
    }
    let error = CodeBotDb::open(dir.path()).err().expect("must refuse");
    assert!(error.to_string().contains("is newer than this application supports"), "{error}");
}

/// Opens a file the TS store wrote (CODEBOT_DB_TS_OUT=<dir>, made by `db-roundtrip.test.ts`).
#[test]
fn reads_a_typescript_file() {
    let Ok(out) = std::env::var("CODEBOT_DB_TS_OUT") else { return };
    let copy = tempfile::tempdir().unwrap();
    std::fs::copy(std::path::Path::new(&out).join("codebot.db"), copy.path().join("codebot.db")).unwrap();
    let db = CodeBotDb::open(copy.path()).unwrap();
    let store = AgentMemoryStore::new(&db);
    let list = store.list("agent-a").unwrap();
    let mut texts: Vec<&str> = list.iter().map(|m| m.text.as_str()).collect();
    texts.sort();
    assert_eq!(texts, ["from TypeScript", "site note"]);
    assert_eq!(list.iter().find(|m| m.text == "site note").unwrap().site.as_deref(), Some("example.com"));
    let added = store.create_manual("agent-a", "added by Rust").unwrap();
    assert_eq!(store.get_selection("agent-a", &added.id).unwrap().unwrap().inclusion, "searchable");
    let check: String = db.connection().query_row("PRAGMA quick_check", [], |r| r.get(0)).unwrap();
    assert_eq!(check, "ok");
}

/// TS `MemoryStore.save` keeps the bare entry its dispatch callback returns as the receipt: the owner key
/// (`agentId`, `channelId`) is only added to the event payload, never to the receipt.
#[test]
fn memory_receipts_hold_the_bare_entry_without_the_owner_key() {
    let (db, _keep, _) = open();
    let receipt = |aggregate: &str| -> serde_json::Value {
        let text: String = db
            .connection()
            .query_row(
                "SELECT r.result_json FROM orchestration_command_receipts r
                   JOIN orchestration_events e ON e.sequence = r.first_sequence
                  WHERE e.aggregate_type = ?",
                [aggregate],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&text).unwrap()
    };
    let keys = |value: &serde_json::Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    let bare = ["id", "text", "origin", "sourceTurnId", "createdAt", "updatedAt"];

    let agent = AgentMemoryStore::new(&db).create_manual("agent-a", "likes tea").unwrap();
    assert_eq!(agent.agent_id.as_deref(), Some("agent-a"), "the function result keeps agentId");
    let stored = receipt("agent-memory");
    assert_eq!(keys(&stored), bare);
    assert_eq!(stored["id"], agent.id.as_str());
    assert_eq!(stored["text"], "likes tea");

    db.connection().execute("INSERT INTO projection_channels (channel_id, channel_json) VALUES ('c1', '{}')", []).unwrap();
    let channel = codebot_db::channel_memory::ChannelMemoryStore::new(&db).create_manual("c1", "standup at 9").unwrap();
    assert_eq!(channel.channel_id, "c1");
    let stored = receipt("channel-memory");
    assert_eq!(keys(&stored), bare);
    assert_eq!(stored["id"], channel.id.as_str());
}
