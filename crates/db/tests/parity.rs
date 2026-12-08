//! Schema parity: the Rust migrator must give the same result as the TS migrator.
//! Fixtures (`tests/parity/fixtures.json`) are made from the TS code by `src/main/rust-bridge/db-parity.test.ts`:
//! per case a "before" dump (exact object SQL + rows), the "after" dump of the TS migration, and the
//! timestamp used. Cases: fresh install, released schemas (new install and upgraded), and databases built
//! at a migration version, each empty and filled with a row in every table.

use codebot_db::schema::{MigrationOptions, migrate_codebot_database, migrate_project_tables, read_applied_versions};
use codebot_db::store::CodeBotDb;
use rusqlite::Connection;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Fixtures {
    sql: Vec<String>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    before: Option<Dump>,
    after: Dump,
    #[serde(rename = "appliedAt")]
    applied_at: String,
}

#[derive(Deserialize, Clone)]
struct Dump {
    objects: Vec<(String, String, usize)>,
    rows: BTreeMap<String, Table>,
}

#[derive(Deserialize, Clone)]
struct Table {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
}

fn fixtures() -> Fixtures {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/parity/fixtures.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn open(path: &std::path::Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000; PRAGMA synchronous = NORMAL")
        .unwrap();
    conn
}

fn build_before(conn: &Connection, before: &Dump, sql: &[String]) {
    conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    for (_, name, index) in &before.objects {
        conn.execute_batch(&sql[*index]).unwrap_or_else(|e| panic!("create {name}: {e}"));
    }
    for (table, data) in &before.rows {
        let columns = data.columns.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
        for row in &data.rows {
            conn.execute_batch(&format!("INSERT OR REPLACE INTO \"{table}\" ({columns}) VALUES ({})", row.join(", ")))
                .unwrap_or_else(|e| panic!("load {table}: {e}"));
        }
    }
    conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
}

/// Same shape as `dump()` in the TS fixture maker: (type, name, sql) sorted, and rows as `quote()` text, sorted.
fn dump(conn: &Connection, sql_of: &mut Vec<String>) -> Dump {
    let hidden: Vec<(String, String)> = conn
        .prepare("SELECT name, type FROM pragma_table_list WHERE type IN ('shadow', 'virtual')")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let is_hidden = |name: &str| hidden.iter().any(|(n, _)| n == name);
    let is_virtual = |name: &str| hidden.iter().any(|(n, t)| n == name && t == "virtual");
    let objects: Vec<(String, String, String)> = conn
        .prepare("SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .filter(|(kind, name, _): &(String, String, String)| !(kind == "table" && is_hidden(name) && !is_virtual(name)))
        .collect();
    let mut rows = BTreeMap::new();
    for (kind, name, _) in &objects {
        if kind != "table" || is_hidden(name) {
            continue;
        }
        let columns: Vec<String> = conn
            .prepare(&format!("PRAGMA table_xinfo(\"{name}\")"))
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>("name")?, r.get::<_, i64>("hidden")?)))
            .unwrap()
            .map(Result::unwrap)
            .filter(|(_, hidden)| *hidden == 0)
            .map(|(c, _)| c)
            .collect();
        let select = columns.iter().map(|c| format!("quote(\"{c}\")")).collect::<Vec<_>>().join(", ");
        let mut data: Vec<Vec<String>> = conn
            .prepare(&format!("SELECT {select} FROM \"{name}\""))
            .unwrap()
            .query_map([], |r| (0..columns.len()).map(|i| r.get::<_, String>(i)).collect())
            .unwrap()
            .map(Result::unwrap)
            .collect();
        data.sort();
        if !data.is_empty() {
            rows.insert(name.clone(), Table { columns, rows: data });
        }
    }
    let objects = objects
        .into_iter()
        .map(|(kind, name, sql)| {
            sql_of.push(sql);
            (kind, name, sql_of.len() - 1)
        })
        .collect();
    Dump { objects, rows }
}

type Objects = Vec<(String, String, String)>;

fn normalize(dump: &Dump, sql: &[String]) -> (Objects, BTreeMap<String, Table>) {
    let mut objects: Vec<_> = dump.objects.iter().map(|(k, n, i)| (k.clone(), n.clone(), sql[*i].clone())).collect();
    objects.sort();
    let mut rows = dump.rows.clone();
    for table in rows.values_mut() {
        table.rows.sort();
    }
    (objects, rows)
}

fn compare(name: &str, expected: &Dump, expected_sql: &[String], actual: &Dump, actual_sql: &[String]) {
    let (eo, er) = normalize(expected, expected_sql);
    let (ao, ar) = normalize(actual, actual_sql);
    for (e, a) in eo.iter().zip(ao.iter()) {
        assert_eq!(e, a, "{name}: object differs");
    }
    assert_eq!(eo.len(), ao.len(), "{name}: object count differs: missing {:?} extra {:?}",
        eo.iter().filter(|o| !ao.contains(o)).map(|o| &o.1).collect::<Vec<_>>(),
        ao.iter().filter(|o| !eo.contains(o)).map(|o| &o.1).collect::<Vec<_>>());
    assert_eq!(er.keys().collect::<Vec<_>>(), ar.keys().collect::<Vec<_>>(), "{name}: tables with rows differ");
    for (table, expected_table) in &er {
        let actual_table = &ar[table];
        assert_eq!(expected_table.columns, actual_table.columns, "{name}: {table} columns");
        assert_eq!(expected_table.rows, actual_table.rows, "{name}: {table} rows differ");
    }
}

#[test]
fn every_case_matches_the_typescript_result() {
    let fixtures = fixtures();
    let dir = tempfile::tempdir().unwrap();
    for (index, case) in fixtures.cases.iter().enumerate() {
        let path = dir.path().join(format!("case-{index}.db"));
        let conn = open(&path);
        if let Some(before) = &case.before {
            build_before(&conn, before, &fixtures.sql);
        }
        let options = MigrationOptions { applied_at: Some(case.applied_at.clone()), closed_cleanly: false, through_version: None };
        migrate_codebot_database(&conn, &options).unwrap_or_else(|e| panic!("{}: {e} / {:?}", case.name, std::error::Error::source(&e).map(|s| s.to_string())));
        migrate_project_tables(&conn, Some(&case.applied_at)).unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let mut actual_sql = Vec::new();
        let actual = dump(&conn, &mut actual_sql);
        compare(&case.name, &case.after, &fixtures.sql, &actual, &actual_sql);
        let foreign_keys: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
        assert_eq!(foreign_keys, 1, "{}: foreign keys must be back on", case.name);
        // A second run changes nothing.
        let before_second = read_applied_versions(&conn).unwrap();
        migrate_codebot_database(&conn, &MigrationOptions { closed_cleanly: true, ..options.clone() }).unwrap();
        assert_eq!(before_second, read_applied_versions(&conn).unwrap());
        eprintln!("ok: {}", case.name);
    }
}

#[test]
fn opening_a_new_database_through_the_store_gives_the_fresh_schema() {
    let fixtures = fixtures();
    let case = fixtures.cases.iter().find(|c| c.name == "fresh install").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let opened = CodeBotDb::open_with(
        dir.path(),
        &MigrationOptions { applied_at: Some(case.applied_at.clone()), ..Default::default() },
    )
    .unwrap();
    let mut actual_sql = Vec::new();
    let actual = dump(opened.connection(), &mut actual_sql);
    compare(&case.name, &case.after, &fixtures.sql, &actual, &actual_sql);
    let mode: String = opened.connection().query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "wal");
    let busy: i64 = opened.connection().query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap();
    assert_eq!(busy, 5000);
    let sync: i64 = opened.connection().query_row("PRAGMA synchronous", [], |r| r.get(0)).unwrap();
    assert_eq!(sync, 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("codebot.db")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
