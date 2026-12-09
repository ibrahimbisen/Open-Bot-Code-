//! `db:browser.*` (profiles, proxies, assignments) against the wire format of `crates/browser/src/stores.rs`
//! (`DbStores`) and the SQL of the TypeScript stores: ordering, CHECK failures, cascades, base64 passwords.

use codebot_db::endpoints::{Areas, MainDb};
use serde_json::{Value, json};

fn open() -> (tempfile::TempDir, MainDb) {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::new(Some(dir.path().to_path_buf()));
    main.call("db:init", &json!({})).unwrap();
    (dir, main)
}

fn call(main: &MainDb, op: &str, input: Value) -> Value {
    main.call(&format!("db:browser.{op}"), &input).unwrap_or_else(|e| panic!("{op} failed: {}", e.message))
}

fn fails(main: &MainDb, op: &str, input: Value) -> String {
    main.call(&format!("db:browser.{op}"), &input).expect_err(op).message
}

#[test]
fn profiles_sort_like_the_sql_and_keep_ids() {
    let (_dir, main) = open();
    let bravo = call(&main, "profileCreate", json!({ "name": "bravo", "hue": 30 }));
    assert_eq!(bravo["id"].as_str().unwrap().len(), 32);
    assert_eq!(bravo["hue"], 30);
    // TypeScript sends its own id and clock.
    let alpha = call(&main, "profileCreate", json!({ "id": "a".repeat(32), "name": "Alpha", "hue": 0, "now": "2026-01-01T00:00:00.000Z" }));
    assert_eq!(alpha, json!({ "id": "a".repeat(32), "name": "Alpha", "hue": 0 }));
    call(&main, "profileCreate", json!({ "id": "b".repeat(32), "name": "alpha", "hue": 55, "now": "2026-01-02T00:00:00.000Z" }));
    let names: Vec<String> = call(&main, "profileList", json!({}))
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect();
    // NOCASE ties ("Alpha" then "alpha") break on created_at, then id.
    assert_eq!(names, ["Alpha", "alpha", "bravo"]);

    call(&main, "profileRename", json!({ "id": bravo["id"], "name": "Zed" }));
    call(&main, "profileSetHue", json!({ "id": bravo["id"], "hue": 320 }));
    assert_eq!(call(&main, "profileGet", json!({ "id": bravo["id"] })), json!({ "id": bravo["id"], "name": "Zed", "hue": 320 }));
    assert_eq!(call(&main, "profileGet", json!({ "id": "missing" })), Value::Null);
    call(&main, "profileDelete", json!({ "id": bravo["id"] }));
    assert_eq!(call(&main, "profileGet", json!({ "id": bravo["id"] })), Value::Null);
}

#[test]
fn profile_checks_come_from_the_table() {
    let (_dir, main) = open();
    assert!(fails(&main, "profileCreate", json!({ "name": "x", "hue": 7 })).contains("CHECK constraint failed"));
    assert!(fails(&main, "profileCreate", json!({ "id": "short", "name": "x", "hue": 0 })).contains("CHECK constraint failed"));
    assert_eq!(call(&main, "profileList", json!({})), json!([]));
}

#[test]
fn proxies_list_in_order_with_both_kinds() {
    let (_dir, main) = open();
    let b = call(&main, "proxyCreate", json!({ "scheme": "socks5", "host": "Beta.example", "port": 1080, "username": "user", "password": "AP8=" }));
    let a = call(&main, "proxyCreate", json!({ "scheme": "http", "host": "alpha.example", "port": 8080, "username": null, "password": null }));
    let computer = call(&main, "proxyEnsureComputer", json!({ "memberId": "member-1" }));
    assert_eq!(computer["kind"], "computer");
    // A second call finds the same row.
    assert_eq!(call(&main, "proxyEnsureComputer", json!({ "memberId": "member-1" })), computer);
    let list = call(&main, "proxyList", json!({}));
    let list = list.as_array().unwrap();
    // ORDER BY kind: 'address' before 'computer'; hosts NOCASE.
    assert_eq!(list.len(), 3);
    assert_eq!(list[0], json!({ "kind": "address", "id": a, "scheme": "http", "host": "alpha.example", "port": 8080, "username": null, "hasPassword": false }));
    assert_eq!(list[1], json!({ "kind": "address", "id": b, "scheme": "socks5", "host": "Beta.example", "port": 1080, "username": "user", "hasPassword": true }));
    assert_eq!(list[2], computer);
    assert_eq!(call(&main, "proxyGet", json!({ "id": a })), list[0]);
    assert_eq!(call(&main, "proxyGet", json!({ "id": "nope" })), Value::Null);
}

#[test]
fn passwords_round_trip_as_base64_and_never_in_records() {
    let (_dir, main) = open();
    let id = call(&main, "proxyCreate", json!({ "scheme": "https", "host": "h", "port": 443, "username": "u", "password": "/wCAAQ==" }));
    assert_eq!(call(&main, "proxyPassword", json!({ "id": id })), "/wCAAQ==");
    let record = call(&main, "proxyGet", json!({ "id": id }));
    assert!(record.get("password").is_none());
    call(&main, "proxyUpdate", json!({ "id": id, "scheme": "https", "host": "h2", "port": 444, "username": "u", "password": null }));
    assert_eq!(call(&main, "proxyPassword", json!({ "id": id })), Value::Null);
    assert_eq!(call(&main, "proxyGet", json!({ "id": id }))["host"], "h2");
    assert_eq!(call(&main, "proxyPassword", json!({ "id": "missing" })), Value::Null);
    // A password needs a user name (table CHECK).
    assert!(fails(&main, "proxyCreate", json!({ "scheme": "http", "host": "h", "port": 1, "username": null, "password": "AA==" })).contains("CHECK"));
    assert!(fails(&main, "proxyCreate", json!({ "scheme": "http", "host": "h", "port": 1, "username": "u", "password": "!!!" })).contains("Invalid proxy password"));
    assert!(fails(&main, "proxyCreate", json!({ "scheme": "ftp", "host": "h", "port": 1 })).contains("CHECK"));
    assert!(fails(&main, "proxyCreate", json!({ "scheme": "http", "host": "h", "port": 70000 })).contains("CHECK"));
}

#[test]
fn update_changes_only_address_rows() {
    let (_dir, main) = open();
    let computer = call(&main, "proxyEnsureComputer", json!({ "memberId": "m" }));
    call(&main, "proxyUpdate", json!({ "id": computer["id"], "scheme": "http", "host": "x", "port": 1 }));
    assert_eq!(call(&main, "proxyGet", json!({ "id": computer["id"] })), computer);
}

#[test]
fn assignments_upsert_clear_and_cascade() {
    let (_dir, main) = open();
    let p1 = call(&main, "profileCreate", json!({ "name": "one", "hue": 0 }));
    let p2 = call(&main, "profileCreate", json!({ "name": "two", "hue": 30 }));
    let x = call(&main, "proxyCreate", json!({ "scheme": "socks5", "host": "x", "port": 1 }));
    let y = call(&main, "proxyCreate", json!({ "scheme": "socks5", "host": "y", "port": 2 }));
    call(&main, "proxyAssign", json!({ "profileId": p1["id"], "proxyId": x }));
    call(&main, "proxyAssign", json!({ "profileId": p2["id"], "proxyId": x }));
    call(&main, "proxyAssign", json!({ "profileId": p1["id"], "proxyId": y }));
    assert_eq!(call(&main, "proxyOfProfile", json!({ "profileId": p1["id"] })), y);
    let assignments = call(&main, "proxyAssignments", json!({}));
    assert_eq!(assignments[p1["id"].as_str().unwrap()], y);
    assert_eq!(assignments[p2["id"].as_str().unwrap()], x);
    // Deleting a proxy un-assigns its profiles; deleting a profile drops its assignment.
    call(&main, "proxyDelete", json!({ "id": x }));
    assert_eq!(call(&main, "proxyOfProfile", json!({ "profileId": p2["id"] })), Value::Null);
    call(&main, "profileDelete", json!({ "id": p1["id"] }));
    assert_eq!(call(&main, "proxyAssignments", json!({})), json!({}));
    call(&main, "proxyAssign", json!({ "profileId": p2["id"], "proxyId": y }));
    call(&main, "proxyAssign", json!({ "profileId": p2["id"], "proxyId": null }));
    assert_eq!(call(&main, "proxyOfProfile", json!({ "profileId": p2["id"] })), Value::Null);
    // An assignment needs both rows (foreign keys).
    assert!(fails(&main, "proxyAssign", json!({ "profileId": "missing", "proxyId": y })).contains("FOREIGN KEY"));
}

#[test]
fn the_area_is_off_without_its_switch() {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::with_areas(Some(dir.path().to_path_buf()), Areas { memory: true, ..Areas::default() });
    main.call("db:init", &json!({})).unwrap();
    let error = main.call("db:browser.profileList", &json!({})).unwrap_err();
    assert!(error.message.contains("switch is not set"), "{}", error.message);
    assert!(Areas { browser: true, ..Areas::default() }.methods().contains(&"db:browser.proxyAssign"));
    assert!(!Areas::default().methods().iter().any(|m| m.starts_with("db:browser.")));
}
