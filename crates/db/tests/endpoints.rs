//! The `db:*` endpoint layer and the pre-upgrade backup, on temp folders only.
use codebot_db::backup::backup_before_upgrade;
use codebot_db::endpoints::{METHODS, MainDb};
use codebot_db::schema::latest_schema_version;
use codebot_db::store::CodeBotDb;
use serde_json::json;

#[test]
fn backup_copies_only_a_database_that_needs_migrating() {
    let dir = tempfile::tempdir().unwrap();
    // No file: nothing to copy.
    assert!(backup_before_upgrade(dir.path(), "1.0.0").unwrap().is_none());
    drop(CodeBotDb::open(dir.path()).unwrap());
    // Up to date: nothing to copy.
    assert!(backup_before_upgrade(dir.path(), "1.0.0").unwrap().is_none());
    // One migration pending: copy once per label.
    {
        let conn = rusqlite::Connection::open(dir.path().join("codebot.db")).unwrap();
        conn.execute("DELETE FROM schema_migrations WHERE version = ?", [latest_schema_version()]).unwrap();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    }
    let copy = backup_before_upgrade(dir.path(), "1.0.0/beta 2").unwrap().expect("a copy");
    assert!(copy.ends_with("codebot.db.pre-rust-1.0.0_beta_2"));
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(dir.path().join("codebot.db")).unwrap());
    assert!(backup_before_upgrade(dir.path(), "1.0.0/beta 2").unwrap().is_none());
    // A new label copies again. open_for_app upgrades the original, and the copy keeps the old schema.
    CodeBotDb::open_for_app(dir.path(), "1.0.1").unwrap();
    assert!(dir.path().join("codebot.db.pre-rust-1.0.1").is_file());
    let old = rusqlite::Connection::open(&copy).unwrap();
    let versions: i64 = old.query_row("SELECT COUNT(*) FROM schema_migrations WHERE version = ?", [latest_schema_version()], |r| r.get(0)).unwrap();
    assert_eq!(versions, 0);
}

#[test]
fn every_listed_method_is_known_and_unknown_ones_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::new(Some(dir.path().to_path_buf()));
    main.call("db:init", &json!({})).unwrap();
    for method in METHODS {
        // Empty params are invalid for every method except the argument-free ones, never "not found".
        if let Err(error) = main.call(method, &json!({})) {
            assert_ne!(error.code, codebot_db::endpoints::METHOD_NOT_FOUND, "{method}");
        }
    }
    assert_eq!(main.call("db:memory.nope", &json!({})).unwrap_err().code, codebot_db::endpoints::METHOD_NOT_FOUND);
    assert_eq!(main.call("db:memory.list", &json!({ "agent": 1 })).unwrap_err().code, codebot_db::endpoints::INVALID_PARAMS);
}

#[test]
fn memory_errors_carry_their_reason_and_the_first_call_opens_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::new(Some(dir.path().to_path_buf()));
    assert!(!dir.path().join("codebot.db").exists());
    let made = main.call("db:memory.createManual", &json!({ "agentId": "a", "text": "likes tea" })).unwrap();
    assert!(dir.path().join("codebot.db").is_file());
    let id = made["id"].as_str().unwrap().to_string();
    let error = main
        .call(
            "db:memory.setInclusions",
            &json!({ "agentId": "a", "actor": "user", "changes": [{ "memoryId": id, "inclusion": "essential", "expectedRevision": 99 }] }),
        )
        .unwrap_err();
    assert_eq!(error.reason.as_deref(), Some("conflict"));
    let state = main
        .call(
            "db:memory.setInclusions",
            &json!({ "agentId": "a", "actor": "user", "changes": [{ "memoryId": id, "inclusion": "essential", "expectedRevision": 0 }] }),
        )
        .unwrap();
    assert_eq!(state["selections"][0]["inclusion"], "essential");
    assert_eq!(state["selections"][0]["userControlled"], true);
    // saveAutomatic: an expectedUpdatedAt that does not match gives null; null (explicit) means "no row before".
    let stale = main
        .call("db:memory.saveAutomatic", &json!({ "agentId": "a", "memoryId": id, "text": "x", "sourceTurnId": "t", "expectedUpdatedAt": "1999" }))
        .unwrap();
    assert!(stale.is_null());
}
