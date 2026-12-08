//! Authorizer deny-list, line-parser fuzz, large blobs, concurrency (busy timeout), WAL files.

use codebot_db::authorizer::{AuthState, denies};
use codebot_db::protocol::parse_line;
use codebot_db::{Host, handle_line};
use rusqlite::ffi;
use serde_json::{Value, json};

fn state(provisioning: bool, protected: &[&str]) -> AuthState {
    let s = AuthState::default();
    s.begin(
        provisioning,
        &protected.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
    );
    s
}

#[test]
fn deny_list() {
    let s = state(false, &["Notes"]);
    assert!(denies(&s, ffi::SQLITE_ATTACH, Some("f"), None, None));
    assert!(denies(&s, ffi::SQLITE_DETACH, Some("f"), None, None));
    assert!(denies(
        &s,
        ffi::SQLITE_PRAGMA,
        Some("journal_mode"),
        None,
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_PRAGMA,
        Some("page_size"),
        Some("4096"),
        None
    ));
    assert!(!denies(
        &s,
        ffi::SQLITE_PRAGMA,
        Some("PAGE_SIZE"),
        None,
        None
    ));
    assert!(!denies(
        &s,
        ffi::SQLITE_PRAGMA,
        Some("data_version"),
        None,
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_CREATE_VTABLE,
        Some("t"),
        Some("dbstat"),
        None
    ));
    assert!(denies(&s, ffi::SQLITE_CREATE_VTABLE, Some("t"), None, None));
    for m in ["fts5", "FTS5vocab", "rtree", "rtreecheck"] {
        assert!(!denies(
            &s,
            ffi::SQLITE_CREATE_VTABLE,
            Some("t"),
            Some(m),
            None
        ));
    }
    for f in [
        "load_extension",
        "READFILE",
        "writefile",
        "edit",
        "fts3_tokenizer",
    ] {
        assert!(denies(&s, ffi::SQLITE_FUNCTION, None, Some(f), None));
    }
    assert!(!denies(&s, ffi::SQLITE_FUNCTION, None, Some("upper"), None));
    for code in [ffi::SQLITE_INSERT, ffi::SQLITE_UPDATE, ffi::SQLITE_DELETE] {
        assert!(denies(&s, code, Some("codebot_metadata"), None, None));
        assert!(!denies(&s, code, Some("other"), None, None));
    }
    assert!(denies(
        &s,
        ffi::SQLITE_DROP_TABLE,
        Some("NOTES"),
        None,
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_DROP_VTABLE,
        Some("notes"),
        Some("fts5"),
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_ALTER_TABLE,
        Some("main"),
        Some("notes"),
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_CREATE_TRIGGER,
        Some("t"),
        Some("notes"),
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_DROP_TRIGGER,
        Some("t"),
        Some("notes"),
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_DROP_TEMP_TRIGGER,
        Some("t"),
        Some("notes"),
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_CREATE_TEMP_TRIGGER,
        Some("t"),
        Some("mine"),
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_DROP_TABLE,
        Some("codebot_metadata"),
        None,
        None
    ));
    assert!(!denies(
        &s,
        ffi::SQLITE_DROP_TABLE,
        Some("mine"),
        None,
        None
    ));
    assert!(!denies(&s, ffi::SQLITE_DROP_TABLE, None, None, None));
    assert!(!denies(&s, ffi::SQLITE_SELECT, None, None, None));
}

#[test]
fn provisioning_relaxes_ownership_but_not_triggers_on_metadata() {
    let s = state(true, &["notes"]);
    assert!(!denies(
        &s,
        ffi::SQLITE_DROP_TABLE,
        Some("notes"),
        None,
        None
    ));
    assert!(!denies(
        &s,
        ffi::SQLITE_INSERT,
        Some("codebot_metadata"),
        None,
        None
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_INSERT,
        Some("codebot_metadata"),
        None,
        Some("a_trigger")
    ));
    assert!(denies(
        &s,
        ffi::SQLITE_CREATE_TEMP_TRIGGER,
        Some("t"),
        Some("x"),
        None
    ));
    assert!(denies(&s, ffi::SQLITE_ATTACH, Some("f"), None, None));
}

#[test]
fn parser_ignores_junk_like_the_ts_host() {
    for line in [
        "",
        "   ",
        "not json",
        "[1,2]",
        "42",
        "{}",
        "{\"kind\":\"close\"}",
        "{\"id\":1}",
        "null",
    ] {
        assert!(parse_line(line).is_none(), "{line:?}");
    }
    assert!(matches!(
        parse_line("{\"kind\":\"nope\",\"id\":3}"),
        Some(Err(_))
    ));
    assert!(matches!(
        parse_line("{\"kind\":\"close\",\"id\":3,\"databasePath\":\"x\"}"),
        Some(Ok(_))
    ));
}

#[test]
fn parser_fuzz_never_panics() {
    // Deterministic xorshift: random bytes, truncations and mutations of a valid request.
    let valid = json!({"kind":"statement","id":1,"databasePath":"/nonexistent/x.db","mode":"read","provision":false,
        "protectedTables":[],"sql":"SELECT 1","parameters":[1,"a",null],
        "limits":{"maxRows":5,"maxResultBytes":100,"maxCellChars":10,"maxPageCount":10,"busyTimeoutMs":10}})
    .to_string();
    let mut x: u64 = 0x9E3779B97F4A7C15;
    let mut rnd = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut host = Host::new();
    for _ in 0..3000 {
        let mut bytes = valid.clone().into_bytes();
        match rnd() % 4 {
            0 => bytes.truncate((rnd() as usize) % bytes.len()),
            1 => {
                let i = (rnd() as usize) % bytes.len();
                bytes[i] = (rnd() % 256) as u8;
            }
            2 => bytes = (0..(rnd() % 200)).map(|_| (rnd() % 256) as u8).collect(),
            _ => {
                let i = (rnd() as usize) % bytes.len();
                bytes.insert(i, b'"');
            }
        }
        let line = String::from_utf8_lossy(&bytes).into_owned();
        if let Some(out) = handle_line(&mut host, &line) {
            serde_json::from_str::<Value>(&out).expect("every response is valid JSON");
        }
    }
}

fn request(
    db: &str,
    mode: &str,
    prov: bool,
    sql: &str,
    params: Value,
    busy_ms: u64,
    id: u64,
) -> String {
    json!({"kind":"statement","id":id,"databasePath":db,"mode":mode,"provision":prov,"protectedTables":[],
        "sql":sql,"parameters":params,
        "limits":{"maxRows":500,"maxResultBytes":256000,"maxCellChars":2000,"maxPageCount":65536,"busyTimeoutMs":busy_ms}})
    .to_string()
}

fn run(host: &mut Host, line: &str) -> Value {
    serde_json::from_str(&handle_line(host, line).unwrap()).unwrap()
}

#[test]
fn large_blob_reports_size_only_and_large_text_is_cut() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("b.db").to_string_lossy().into_owned();
    let mut host = Host::new();
    assert_eq!(
        run(
            &mut host,
            &request(
                &db,
                "write",
                true,
                "CREATE TABLE b (x BLOB, t TEXT)",
                json!([]),
                2000,
                1
            )
        )["ok"],
        true
    );
    let big = "z".repeat(900_000);
    let r = run(
        &mut host,
        &request(
            &db,
            "write",
            false,
            "INSERT INTO b VALUES (zeroblob(5000000), ?)",
            json!([big]),
            2000,
            2,
        ),
    );
    assert_eq!(r["ok"], true, "{r}");
    let r = run(
        &mut host,
        &request(&db, "read", false, "SELECT x, t FROM b", json!([]), 2000, 3),
    );
    assert_eq!(r["result"]["rows"][0][0], json!({"blobBytes": 5_000_000}));
    assert_eq!(
        r["result"]["rows"][0][1].as_str().unwrap().chars().count(),
        2001
    );
}

#[test]
fn second_connection_waits_then_reports_busy() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("c.db").to_string_lossy().into_owned();
    let mut host = Host::new();
    run(
        &mut host,
        &request(&db, "write", true, "CREATE TABLE t (a)", json!([]), 2000, 1),
    );
    let blocker = rusqlite::Connection::open(&db).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    let r = run(
        &mut host,
        &request(
            &db,
            "write",
            false,
            "INSERT INTO t VALUES (1)",
            json!([]),
            300,
            2,
        ),
    );
    assert!(
        started.elapsed().as_millis() >= 250,
        "busy timeout was not honoured"
    );
    assert_eq!(r["failure"]["kind"], "busy", "{r}");
    assert_eq!(r["failure"]["sqliteCode"], 5);
    blocker.execute_batch("COMMIT").unwrap();
    assert_eq!(
        run(
            &mut host,
            &request(
                &db,
                "write",
                false,
                "INSERT INTO t VALUES (1)",
                json!([]),
                300,
                3
            )
        )["ok"],
        true
    );
}

#[test]
fn two_hosts_write_one_file_concurrently() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("d.db").to_string_lossy().into_owned();
    let mut first = Host::new();
    run(
        &mut first,
        &request(&db, "write", true, "CREATE TABLE t (a)", json!([]), 5000, 1),
    );
    let threads: Vec<_> = (0..4)
        .map(|n| {
            let db = db.clone();
            std::thread::spawn(move || {
                let mut host = Host::new();
                for i in 0..50 {
                    let r = run(
                        &mut host,
                        &request(
                            &db,
                            "write",
                            false,
                            "INSERT INTO t VALUES (?)",
                            json!([n * 100 + i]),
                            5000,
                            i as u64,
                        ),
                    );
                    assert_eq!(r["ok"], true, "{r}");
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let r = run(
        &mut first,
        &request(
            &db,
            "read",
            false,
            "SELECT count(*) FROM t",
            json!([]),
            5000,
            9,
        ),
    );
    assert_eq!(r["result"]["rows"][0][0], 200);
}

#[test]
fn wal_file_written_by_another_host_is_readable() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("w.db").to_string_lossy().into_owned();
    let other = rusqlite::Connection::open(&db).unwrap();
    other
        .execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(a); INSERT INTO t VALUES (7);")
        .unwrap();
    let mut host = Host::new();
    let r = run(
        &mut host,
        &request(&db, "read", false, "SELECT a FROM t", json!([]), 2000, 1),
    );
    assert_eq!(r["result"]["rows"], json!([[7]]), "{r}");
    let r = run(
        &mut host,
        &request(
            &db,
            "write",
            false,
            "INSERT INTO t VALUES (8)",
            json!([]),
            2000,
            2,
        ),
    );
    assert_eq!(r["ok"], true, "{r}");
    let n: i64 = other
        .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 2);
}

#[test]
fn evicts_beyond_eight_open_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::new();
    for i in 0..12 {
        let db = dir
            .path()
            .join(format!("{i}.db"))
            .to_string_lossy()
            .into_owned();
        run(
            &mut host,
            &request(&db, "write", true, "CREATE TABLE t (a)", json!([]), 2000, i),
        );
    }
    assert!(host.open_count() <= 8);
}
