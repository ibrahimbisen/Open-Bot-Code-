//! Checks a SQLite database without touching it: the file and its `-wal` / `-journal` go to a scratch folder, SQLite
//! opens that copy (so a WAL or a hot journal is applied there, never in the original), and `PRAGMA quick_check`
//! and a row count of every table run on it. The scratch copy is removed afterwards.
use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DbCheck {
    /// "ok", or the first problem `quick_check` found, or why the file could not be opened.
    pub quick_check: String,
    pub user_version: i64,
    pub page_count: i64,
    pub journal_mode: String,
    /// Row count of each table (`sqlite_master` type `table`), by name.
    pub tables: BTreeMap<String, i64>,
    pub wal_bytes: u64,
    /// The check did not run (the scratch copy could not be made, for example on a full disk); `quick_check` says
    /// why. Nothing is known about the database then: it is not reported as damaged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

impl DbCheck {
    pub fn ok(&self) -> bool {
        self.quick_check == "ok"
    }
    pub fn rows(&self) -> i64 {
        self.tables.values().sum()
    }
}

const SIDE_FILES: &[&str] = &["-wal", "-journal"];

/// Copies `db` (and its side files) into `scratch` and checks the copy there.
pub fn check(db: &Path, scratch: &Path) -> DbCheck {
    check_with(db, scratch, &mut |_| {})
}

/// [`check`], and `visit` reads more from the open scratch copy (when it opened).
pub fn check_with(db: &Path, scratch: &Path, visit: &mut dyn FnMut(&Connection)) -> DbCheck {
    let _ = std::fs::remove_dir_all(scratch);
    if let Err(error) = std::fs::create_dir_all(scratch) {
        return not_checked(format!("cannot make the scratch folder: {error}"));
    }
    let copy = scratch.join("check.db");
    let result = (|| {
        std::fs::copy(db, &copy).map_err(|e| format!("cannot copy the database: {e}"))?;
        let mut wal_bytes = 0;
        for suffix in SIDE_FILES {
            let side = side_path(db, suffix);
            if side.is_file() {
                let to = side_path(&copy, suffix);
                wal_bytes += std::fs::copy(&side, &to).map_err(|e| format!("cannot copy {suffix}: {e}"))?;
            }
        }
        let mut result = inspect(&copy, visit);
        result.wal_bytes = wal_bytes;
        Ok::<_, String>(result)
    })();
    let _ = std::fs::remove_dir_all(scratch);
    result.unwrap_or_else(not_checked)
}

fn not_checked(reason: String) -> DbCheck {
    DbCheck { quick_check: reason, skipped: true, ..DbCheck::default() }
}

fn failed(reason: String) -> DbCheck {
    DbCheck { quick_check: reason, ..DbCheck::default() }
}

fn side_path(db: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn inspect(path: &Path, visit: &mut dyn FnMut(&Connection)) -> DbCheck {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = match Connection::open_with_flags(path, flags) {
        Ok(conn) => conn,
        Err(error) => return failed(format!("cannot open: {error}")),
    };
    let mut out = DbCheck::default();
    let quick: Result<Vec<String>, rusqlite::Error> = conn
        .prepare("PRAGMA quick_check")
        .and_then(|mut statement| statement.query_map([], |row| row.get::<_, String>(0))?.collect());
    match quick {
        Ok(lines) => out.quick_check = lines.into_iter().next().unwrap_or_else(|| "no answer".to_owned()),
        Err(error) => return failed(format!("quick_check failed: {error}")),
    }
    out.user_version = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap_or(-1);
    out.page_count = conn.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap_or(-1);
    out.journal_mode = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap_or_default();
    let names: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        .unwrap_or_default();
    for name in names {
        let sql = format!("SELECT count(*) FROM \"{}\"", name.replace('"', "\"\""));
        match conn.query_row(&sql, [], |r| r.get::<_, i64>(0)) {
            Ok(count) => {
                out.tables.insert(name, count);
            }
            Err(error) => {
                if out.ok() {
                    out.quick_check = format!("cannot count {name}: {error}");
                }
            }
        }
    }
    visit(&conn);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(path: &Path, rows: i64) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT); CREATE TABLE \"we\"\"ird\"(x); PRAGMA user_version=62;").unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        for i in 0..rows {
            tx.execute("INSERT INTO t(v) VALUES (?1)", [format!("row {i}")]).unwrap();
        }
        tx.commit().unwrap();
        std::mem::forget(conn);
    }

    #[test]
    fn counts_rows_that_are_only_in_the_wal_and_leaves_the_original_alone() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("codebot.db");
        make(&db, 250);
        let wal = side_path(&db, "-wal");
        assert!(wal.is_file() && std::fs::metadata(&wal).unwrap().len() > 0);
        let before: Vec<_> = ["", "-wal", "-shm"].iter().map(|s| std::fs::read(side_path(&db, s)).ok()).collect();
        let result = check(&db, &dir.path().join("scratch"));
        assert!(result.ok(), "{result:?}");
        assert_eq!(result.tables.get("t"), Some(&250));
        assert_eq!(result.tables.get("we\"ird"), Some(&0));
        assert_eq!(result.user_version, 62);
        assert!(result.wal_bytes > 0);
        let after: Vec<_> = ["", "-wal", "-shm"].iter().map(|s| std::fs::read(side_path(&db, s)).ok()).collect();
        assert_eq!(before, after);
        assert!(!dir.path().join("scratch").exists());
    }

    #[test]
    fn a_damaged_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("bad.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (randomblob(5000));").unwrap();
        for _ in 0..20 {
            conn.execute("INSERT INTO t SELECT randomblob(5000) FROM t LIMIT 50", []).unwrap();
        }
        drop(conn);
        let mut bytes = std::fs::read(&db).unwrap();
        for byte in bytes.iter_mut().skip(4096).take(3000) {
            *byte = 0xa5;
        }
        std::fs::write(&db, bytes).unwrap();
        assert!(!check(&db, &dir.path().join("s")).ok());
        std::fs::write(dir.path().join("junk.db"), b"not a database at all, just text").unwrap();
        let junk = check(&dir.path().join("junk.db"), &dir.path().join("s"));
        assert!(!junk.ok() && !junk.skipped, "{junk:?}");
    }

    #[test]
    fn a_database_that_cannot_be_copied_is_not_checked_and_not_called_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("codebot.db");
        make(&db, 3);
        std::fs::write(dir.path().join("scratch"), b"a file where the scratch folder goes").unwrap();
        let result = check(&db, &dir.path().join("scratch").join("inner"));
        assert!(result.skipped && !result.ok(), "{result:?}");
        assert!(result.quick_check.starts_with("cannot make the scratch folder"), "{result:?}");
        let gone = check(&dir.path().join("missing.db"), &dir.path().join("s2"));
        assert!(gone.skipped && gone.quick_check.starts_with("cannot copy the database"), "{gone:?}");
    }
}
