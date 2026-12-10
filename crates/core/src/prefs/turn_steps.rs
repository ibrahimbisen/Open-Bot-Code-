//! `TurnStepDetailsStore` (src/backend/turn-step-details-store.ts): the details of the steps of each turn (the inputs,
//! outputs and diffs that the reply shows on demand) in `turn-step-details.db` of the app data folder. The same file,
//! schema, pragmas, limits and pruning, so the Electron app and this one read each other's file.
//!
//! The agent service records the steps (`record`) and forgets them with their thread, agent or turn; the renderer reads
//! them through `replies:read-turn-steps`. A host that records them opens its own connection on the same file (WAL), or
//! uses this store.
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use super::fail::{Failure, Outcome};
use super::inputs::{bounded_string, identifier, record};

pub const FILE: &str = "turn-step-details.db";

const SCHEMA: &str = "
  CREATE TABLE IF NOT EXISTS turn_step_details (
    turn_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    bytes INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    detail_json TEXT NOT NULL,
    PRIMARY KEY (turn_id, step_id)
  );
  CREATE INDEX IF NOT EXISTS turn_step_details_thread ON turn_step_details(thread_id);
  CREATE INDEX IF NOT EXISTS turn_step_details_agent ON turn_step_details(agent_id);
  CREATE INDEX IF NOT EXISTS turn_step_details_created ON turn_step_details(created_at);
";

const DEFAULT_BYTE_LIMIT: i64 = 256 * 1024 * 1024;
const PRUNE_TARGET: f64 = 0.8;
const PRUNE_EVERY_WRITES: u64 = 200;

/// `TURN_STEP_DETAIL_LIMITS`.
pub mod limits {
    pub const INPUT: usize = 2_000;
    pub const OUTPUT: usize = 8_000;
    pub const DIFF: usize = 16_000;
    pub const DIFF_FILES: usize = 8;
    pub const PATH: usize = 500;
    pub const STEPS: i64 = 500;
}

/// `isTruncatedMark`: absent or `true`.
fn truncated_mark(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Bool(true)))
}

/// `isTurnStepFileDiff`.
fn is_file_diff(value: &Value) -> bool {
    record(value).is_some_and(|diff| {
        bounded_string(diff.get("path"), limits::PATH).is_some()
            && bounded_string(diff.get("diff"), limits::DIFF).is_some()
            && truncated_mark(diff.get("truncated"))
    })
}

/// `isTurnStepDetail`.
pub fn is_turn_step_detail(value: &Value) -> bool {
    let Some(detail) = record(value) else { return false };
    identifier(detail.get("stepId")).is_some()
        && detail.get("input").is_none_or(|input| bounded_string(Some(input), limits::INPUT).is_some())
        && truncated_mark(detail.get("inputTruncated"))
        && detail.get("output").is_none_or(|output| bounded_string(Some(output), limits::OUTPUT).is_some())
        && truncated_mark(detail.get("outputTruncated"))
        && detail.get("diffs").is_none_or(|diffs| {
            diffs.as_array().is_some_and(|diffs| diffs.len() <= limits::DIFF_FILES && diffs.iter().all(is_file_diff))
        })
}

/// One step to record (`TurnStepDetailRecord`).
pub struct StepRecord<'a> {
    pub agent_id: &'a str,
    pub thread_id: &'a str,
    pub turn_id: &'a str,
    /// A `TurnStepDetail`; its `stepId` is the key.
    pub detail: &'a Value,
    pub bytes: i64,
}

pub struct TurnStepDetailsStore {
    path: PathBuf,
    byte_limit: i64,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    database: Option<Connection>,
    writes: u64,
}

fn sqlite(error: rusqlite::Error) -> Failure {
    Failure::sqlite(&error)
}

impl TurnStepDetailsStore {
    pub fn new(path: PathBuf) -> Self {
        Self::with_limit(path, DEFAULT_BYTE_LIMIT)
    }

    pub fn with_limit(path: PathBuf, byte_limit: i64) -> Self {
        Self { path, byte_limit, state: Mutex::new(State::default()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs `work` on the open database (`#open`: created with its folder, WAL, the schema, then a prune).
    fn with_open<T>(&self, work: impl FnOnce(&Connection, &mut u64) -> Outcome<T>) -> Outcome<T> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.database.is_none() {
            if let Some(folder) = self.path.parent() {
                std::fs::create_dir_all(folder).map_err(|error| Failure::io(&error, "mkdir", folder))?;
            }
            let database = Connection::open(&self.path).map_err(sqlite)?;
            database.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;").map_err(sqlite)?;
            database.execute_batch(SCHEMA).map_err(sqlite)?;
            prune(&database, self.byte_limit)?;
            state.database = Some(database);
        }
        let State { database, writes } = &mut *state;
        work(database.as_ref().expect("opened above"), writes)
    }

    /// `record(...)`: at most 500 steps a turn; a step recorded again keeps its place and takes the new detail.
    pub fn record(&self, step: StepRecord<'_>) -> Outcome<()> {
        let limit = self.byte_limit;
        self.with_open(|database, writes| {
            let position: i64 = database
                .query_row("SELECT COUNT(*) AS steps FROM turn_step_details WHERE turn_id = ?", [step.turn_id], |row| {
                    row.get(0)
                })
                .map_err(sqlite)?;
            if position >= limits::STEPS {
                return Ok(());
            }
            let step_id = step.detail.get("stepId").and_then(Value::as_str).unwrap_or_default();
            database
                .execute(
                    "INSERT INTO turn_step_details (turn_id, step_id, agent_id, thread_id, position, bytes, created_at, detail_json)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(turn_id, step_id) DO UPDATE SET bytes = excluded.bytes, detail_json = excluded.detail_json",
                    params![
                        step.turn_id,
                        step_id,
                        step.agent_id,
                        step.thread_id,
                        position,
                        step.bytes,
                        iso_now(),
                        step.detail.to_string()
                    ],
                )
                .map_err(sqlite)?;
            *writes += 1;
            if *writes % PRUNE_EVERY_WRITES == 0 {
                prune(database, limit)?;
            }
            Ok(())
        })
    }

    /// `read(agentId, turnId)`: the valid details in step order.
    pub fn read(&self, agent_id: &str, turn_id: &str) -> Outcome<Vec<Value>> {
        self.with_open(|database, _| {
            let mut statement = database
                .prepare_cached(
                    "SELECT detail_json FROM turn_step_details WHERE turn_id = ? AND agent_id = ? ORDER BY position",
                )
                .map_err(sqlite)?;
            let rows = statement
                .query_map([turn_id, agent_id], |row| row.get::<_, rusqlite::types::Value>(0))
                .map_err(sqlite)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sqlite)?;
            Ok(rows
                .into_iter()
                .filter_map(|text| match text {
                    rusqlite::types::Value::Text(text) => codebot_bridge::line_json::parse_value(text.as_bytes()).ok(),
                    _ => None,
                })
                .filter(is_turn_step_detail)
                .collect())
        })
    }

    pub fn delete_thread(&self, thread_id: &str) -> Outcome<()> {
        self.delete("DELETE FROM turn_step_details WHERE thread_id = ?", thread_id)
    }

    pub fn delete_agent(&self, agent_id: &str) -> Outcome<()> {
        self.delete("DELETE FROM turn_step_details WHERE agent_id = ?", agent_id)
    }

    pub fn delete_turn(&self, turn_id: &str) -> Outcome<()> {
        self.delete("DELETE FROM turn_step_details WHERE turn_id = ?", turn_id)
    }

    fn delete(&self, sql: &str, key: &str) -> Outcome<()> {
        self.with_open(|database, _| database.execute(sql, [key]).map(|_| ()).map_err(sqlite))
    }

    /// `storedBytes()`.
    pub fn stored_bytes(&self) -> Outcome<i64> {
        self.with_open(|database, _| stored_bytes(database))
    }

    /// `close()`.
    pub fn close(&self) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).database = None;
    }
}

fn stored_bytes(database: &Connection) -> Outcome<i64> {
    let total: Option<rusqlite::types::Value> = database
        .query_row("SELECT COALESCE(SUM(bytes), 0) AS total FROM turn_step_details", [], |row| row.get(0))
        .optional()
        .map_err(sqlite)?;
    Ok(match total {
        Some(rusqlite::types::Value::Integer(total)) => total,
        _ => 0,
    })
}

/// `prune()`: over the limit, the oldest turns go until the total is at most 80 % of it.
fn prune(database: &Connection, byte_limit: i64) -> Outcome<()> {
    let mut total = stored_bytes(database)?;
    if total <= byte_limit {
        return Ok(());
    }
    let target = byte_limit as f64 * PRUNE_TARGET;
    database.execute_batch("BEGIN IMMEDIATE").map_err(sqlite)?;
    let result = (|| {
        let mut stale = Vec::new();
        {
            let mut turns = database
                .prepare(
                    "SELECT turn_id, SUM(bytes) AS bytes, MIN(created_at) AS created_at FROM turn_step_details
           GROUP BY turn_id ORDER BY created_at",
                )
                .map_err(sqlite)?;
            let mut rows = turns.query([]).map_err(sqlite)?;
            while let Some(row) = rows.next().map_err(sqlite)? {
                if total as f64 <= target {
                    break;
                }
                let rusqlite::types::Value::Text(turn_id) = row.get::<_, rusqlite::types::Value>(0).map_err(sqlite)?
                else {
                    continue;
                };
                stale.push(turn_id);
                if let rusqlite::types::Value::Integer(bytes) =
                    row.get::<_, rusqlite::types::Value>(1).map_err(sqlite)?
                {
                    total -= bytes;
                }
            }
        }
        let mut remove = database.prepare("DELETE FROM turn_step_details WHERE turn_id = ?").map_err(sqlite)?;
        for turn_id in &stale {
            remove.execute([turn_id]).map_err(sqlite)?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => database.execute_batch("COMMIT").map_err(sqlite),
        Err(failure) => {
            if !database.is_autocommit() {
                let _ = database.execute_batch("ROLLBACK");
            }
            Err(failure)
        }
    }
}

/// `new Date().toISOString()`.
fn iso_now() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let millis = now.as_millis() as i64;
    let (days, ms) = (millis.div_euclid(86_400_000), millis.rem_euclid(86_400_000));
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1_000 % 60,
        ms % 1_000
    )
}

/// Days since 1970-01-01 to the civil date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn step(store: &TurnStepDetailsStore, turn: &str, detail: Value, bytes: i64) {
        store.record(StepRecord { agent_id: "a1", thread_id: "t1", turn_id: turn, detail: &detail, bytes }).unwrap();
    }

    #[test]
    fn records_reads_and_forgets() {
        let folder = tempfile::tempdir().unwrap();
        let store = TurnStepDetailsStore::new(folder.path().join("data").join(FILE));
        assert_eq!(store.read("a1", "u1").unwrap(), Vec::<Value>::new());
        step(&store, "u1", json!({ "stepId": "s1", "input": "ls" }), 10);
        step(&store, "u1", json!({ "stepId": "s2", "output": "ok", "outputTruncated": true }), 10);
        step(&store, "u1", json!({ "stepId": "s1", "input": "pwd" }), 12);
        assert_eq!(
            store.read("a1", "u1").unwrap(),
            vec![
                json!({ "stepId": "s1", "input": "pwd" }),
                json!({ "stepId": "s2", "output": "ok", "outputTruncated": true })
            ]
        );
        assert_eq!(store.read("a2", "u1").unwrap(), Vec::<Value>::new(), "another agent's turn is not read");
        assert_eq!(store.stored_bytes().unwrap(), 22);
        store.delete_thread("t1").unwrap();
        assert_eq!(store.stored_bytes().unwrap(), 0);
    }

    #[test]
    fn invalid_rows_are_skipped_and_old_turns_pruned() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(FILE);
        let store = TurnStepDetailsStore::with_limit(path.clone(), 100);
        step(&store, "old", json!({ "stepId": "s1" }), 60);
        step(&store, "new", json!({ "stepId": "s1", "inputTruncated": false }), 60);
        let raw = Connection::open(&path).unwrap();
        raw.execute("UPDATE turn_step_details SET created_at = '2000-01-01T00:00:00.000Z' WHERE turn_id = 'old'", [])
            .unwrap();
        raw.execute(
            "INSERT INTO turn_step_details VALUES ('new', 's2', 'a1', 't1', 1, 0, '2030-01-01T00:00:00.000Z', '{bad')",
            [],
        )
        .unwrap();
        assert_eq!(store.read("a1", "new").unwrap(), Vec::<Value>::new(), "a false mark and bad JSON are skipped");
        store.close();
        assert_eq!(store.read("a1", "old").unwrap(), Vec::<Value>::new(), "the oldest turn is pruned at the open");
        assert_eq!(store.stored_bytes().unwrap(), 60);
    }

    #[test]
    fn a_damaged_file_fails_like_node_sqlite() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(FILE);
        std::fs::write(&path, [b"SQLite format 3\0".as_slice(), &[0xee; 4000]].concat()).unwrap();
        let failure = TurnStepDetailsStore::new(path).read("a1", "u1").unwrap_err();
        assert_eq!(failure.reference.as_deref(), Some("errno/ERR_SQLITE_ERROR"));
        assert!(!failure.message.is_empty());
    }

    #[test]
    fn iso_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(iso_now().len(), 24);
    }
}
