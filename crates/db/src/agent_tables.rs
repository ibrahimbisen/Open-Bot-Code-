//! The user's side of the agents' shared tables (port of the `list`, `listShared` and `removeAsUser` parts of
//! `src/backend/agent-data/agent-tables.ts`): the tables live in `<shared root>/Data/agent-data.db`, which this module
//! creates on first use with its `codebot_metadata` owner table, exactly like the TypeScript class. Statements run on
//! the same [`Host`] the agent database process uses (authorizer, limits, error texts), here in process: the user's
//! calls run only the fixed statements below, never agent SQL, so they need no kill deadline.
//!
//! The connections are closed after each call (the settings page asks rarely; nothing stays open in between).
use crate::host::{Failure, FailureKind, Host, Rows};
use crate::protocol::{Limits, Mode, Param, Request, Statement};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// `AGENT_DATABASE_METADATA_TABLE`.
pub const METADATA_TABLE: &str = "codebot_metadata";
const DIRECTORY: &str = "Data";
const FILE_NAME: &str = "agent-data.db";
/// The tables an agent sees (`HIDDEN_TABLES`): not SQLite's own, not the owner table.
const VISIBLE_TABLES: &str = "name NOT LIKE 'sqlite~_%' ESCAPE '~' AND name <> 'codebot_metadata'";
/// `error.backend.sharedDataUnavailable`.
pub const SHARED_DATA_UNAVAILABLE: &str = "Shared data is unavailable.";

/// `AgentTableSummary`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableSummary {
    pub name: String,
    pub owner_agent_id: Option<String>,
    pub row_count: Option<i64>,
    pub sql: String,
}

/// `SharedTable` (the renderer's list entry).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedTable {
    pub name: String,
    pub owner_agent_id: Option<String>,
    pub row_count: Option<i64>,
}

/// `AgentTablesError`: the call failed (its message is what the user sees).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TablesError(pub String);

impl std::fmt::Display for TablesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TablesError {}

/// `AgentDatabaseCheck<T>`: a refusal (`ok: false`) is an answer, not a failure.
pub type Check<T> = Result<T, String>;

struct State {
    host: Host,
    /// `#ready`: the Data folder and the owner table were made.
    ready: bool,
}

pub struct AgentTables {
    directory: PathBuf,
    path: String,
    /// One call at a time (the TypeScript `#schemaLock` plus the one-statement-at-a-time host).
    state: Mutex<State>,
}

/// `AGENT_DATABASE_LIMITS` (the part the host reads).
fn limits() -> Limits {
    Limits { max_rows: 500, max_result_bytes: 256_000, max_cell_chars: 2_000, max_page_count: 65_536, busy_timeout_ms: 2_000 }
}

/// `quote(name)` inside `"…"`.
fn quote(name: &str) -> String {
    name.replace('"', "\"\"")
}

/// Node's text of a failed file call (`EACCES: permission denied, mkdir '<path>'`).
fn node_fs_message(error: &std::io::Error, syscall: &str, path: &Path) -> String {
    use std::io::ErrorKind::*;
    let (code, text) = match error.kind() {
        NotFound => ("ENOENT", "no such file or directory"),
        PermissionDenied => ("EACCES", "permission denied"),
        AlreadyExists => ("EEXIST", "file already exists"),
        NotADirectory => ("ENOTDIR", "not a directory"),
        ReadOnlyFilesystem => ("EROFS", "read-only file system"),
        StorageFull => ("ENOSPC", "no space left on device"),
        InvalidFilename => ("ENAMETOOLONG", "name too long"),
        _ => return error.to_string(),
    };
    format!("{code}: {text}, {syscall} '{}'", path.display())
}

impl AgentTables {
    /// `shared_root` is `AgentStore.sharedRoot` (`<codebot root>/Shared`).
    pub fn new(shared_root: &Path) -> Self {
        let directory = shared_root.join(DIRECTORY);
        let path = directory.join(FILE_NAME).to_string_lossy().into_owned();
        Self { directory, path, state: Mutex::new(State { host: Host::new(), ready: false }) }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// `list()`: every visible table, its owner and its row count (`null` when unknown).
    pub fn list(&self) -> Result<Check<Vec<TableSummary>>, TablesError> {
        let mut state = self.lock();
        let listed = self.list_in(&mut state);
        self.close(&mut state);
        listed
    }

    /// `listShared()`: the list without the SQL; a refusal is "Shared data is unavailable.".
    pub fn list_shared(&self) -> Result<Vec<SharedTable>, TablesError> {
        match self.list()? {
            Ok(tables) => Ok(tables
                .into_iter()
                .map(|table| SharedTable { name: table.name, owner_agent_id: table.owner_agent_id, row_count: table.row_count })
                .collect()),
            Err(_) => Err(TablesError(SHARED_DATA_UNAVAILABLE.into())),
        }
    }

    /// `removeAsUser(name)`: the user may remove any table (no owner check). The name matches without case and outer
    /// spaces; "There is no table called {name}." otherwise.
    pub fn remove_as_user(&self, name: &str) -> Result<(), TablesError> {
        let mut state = self.lock();
        let removed = self.remove_in(&mut state, name);
        self.close(&mut state);
        removed
    }

    fn remove_in(&self, state: &mut State, name: &str) -> Result<(), TablesError> {
        let wanted = codebot_js_trim(name).to_lowercase();
        let tables = self.list_in(state)?.map_err(TablesError)?;
        let Some(table) = tables.into_iter().find(|table| table.name.to_lowercase() == wanted) else {
            return Err(TablesError(format!("There is no table called {name}.")));
        };
        let dropped = self.send(state, Mode::Write, &format!("DROP TABLE \"{}\"", quote(&table.name)), vec![], true)?;
        dropped.map_err(TablesError)?;
        self.forget_removed_tables(state)
    }

    fn list_in(&self, state: &mut State) -> Result<Check<Vec<TableSummary>>, TablesError> {
        if let Err(message) = self.ensure(state)? {
            return Ok(Err(message));
        }
        let schema = self.send(
            state,
            Mode::Read,
            &format!("SELECT name, sql FROM sqlite_master WHERE type = 'table' AND {VISIBLE_TABLES} ORDER BY name"),
            vec![],
            false,
        )?;
        let schema = match schema {
            Ok(rows) => rows,
            Err(message) => return Ok(Err(message)),
        };
        let names: Vec<String> = schema.rows.iter().map(|row| js_string(row.first())).collect();
        let owners = self.owners(state)?;
        let counts = self.row_counts(state, &names)?;
        Ok(Ok(schema
            .rows
            .iter()
            .map(|row| {
                let name = js_string(row.first());
                TableSummary {
                    owner_agent_id: owners.get(&name).cloned(),
                    row_count: counts.get(&name).copied(),
                    sql: match row.get(1) {
                        None | Some(Value::Null) => String::new(),
                        cell => js_string(cell),
                    },
                    name,
                }
            })
            .collect()))
    }

    /// `#owners()`: the owner of each table that has one (an empty owner is none); unreadable means none.
    fn owners(&self, state: &mut State) -> Result<HashMap<String, String>, TablesError> {
        let sql = format!("SELECT table_name, owner_agent_id FROM {METADATA_TABLE}");
        let mut owners = HashMap::new();
        if let Ok(rows) = self.send(state, Mode::Read, &sql, vec![], false)? {
            for row in rows.rows {
                if let (Some(Value::String(table)), Some(Value::String(owner))) = (row.first(), row.get(1))
                    && !owner.is_empty()
                {
                    owners.insert(table.clone(), owner.clone());
                }
            }
        }
        Ok(owners)
    }

    /// `#rowCounts(names)`: one `COUNT(*)` per table in one statement; unreadable means unknown.
    fn row_counts(&self, state: &mut State, names: &[String]) -> Result<HashMap<String, i64>, TablesError> {
        let mut counts = HashMap::new();
        if names.is_empty() {
            return Ok(counts);
        }
        let sql = names
            .iter()
            .map(|name| format!("SELECT ? AS name, COUNT(*) AS row_count FROM \"{}\"", quote(name)))
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let parameters = names.iter().map(|name| Param::Text(name.clone())).collect();
        if let Ok(rows) = self.send(state, Mode::Read, &sql, parameters, false)? {
            for row in rows.rows {
                if let (Some(Value::String(name)), Some(Value::Number(count))) = (row.first(), row.get(1))
                    && let Some(count) = count.as_i64()
                {
                    counts.insert(name.clone(), count);
                }
            }
        }
        Ok(counts)
    }

    /// `#forgetRemovedTables()`: owners of tables that are gone are forgotten (a refusal is ignored).
    fn forget_removed_tables(&self, state: &mut State) -> Result<(), TablesError> {
        let sql = format!(
            "DELETE FROM {METADATA_TABLE} WHERE table_name NOT IN (SELECT name FROM sqlite_master WHERE type = 'table')"
        );
        self.send(state, Mode::Write, &sql, vec![], true).map(drop)
    }

    /// `#ensure()` / `#provision()`: the Data folder (private), the file with its owner table (private).
    fn ensure(&self, state: &mut State) -> Result<Check<()>, TablesError> {
        if state.ready {
            return Ok(Ok(()));
        }
        create_private_dir(&self.directory).map_err(|error| TablesError(node_fs_message(&error, "mkdir", &self.directory)))?;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {METADATA_TABLE} (table_name TEXT PRIMARY KEY, owner_agent_id TEXT NOT NULL, created_at TEXT NOT NULL)"
        );
        if let Err(message) = self.run(state, Mode::Write, &sql, vec![], true) {
            return Ok(Err(message.message));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        state.ready = true;
        Ok(Ok(()))
    }

    /// `#send`: a statement; when the file went away under a ready table set, it is made again and the statement
    /// runs once more.
    fn send(
        &self,
        state: &mut State,
        mode: Mode,
        sql: &str,
        parameters: Vec<Param>,
        provision: bool,
    ) -> Result<Check<Rows>, TablesError> {
        match self.run(state, mode, sql, parameters.clone(), provision) {
            Ok(rows) => Ok(Ok(rows)),
            Err(failure) if failure.kind == FailureKind::Missing && !provision => {
                self.close(state);
                state.ready = false;
                if let Err(message) = self.ensure(state)? {
                    return Ok(Err(message));
                }
                Ok(self.run(state, mode, sql, parameters, provision).map_err(|failure| failure.message))
            }
            Err(failure) => Ok(Err(failure.message)),
        }
    }

    fn run(&self, state: &mut State, mode: Mode, sql: &str, parameters: Vec<Param>, provision: bool) -> Result<Rows, Failure> {
        state.host.execute(&Request::Statement(Box::new(Statement {
            id: 0,
            database_path: self.path.clone(),
            mode,
            provision,
            protected_tables: Vec::new(),
            sql: sql.to_owned(),
            parameters,
            limits: limits(),
        })))
    }

    fn close(&self, state: &mut State) {
        let _ = state.host.execute(&Request::Close { id: 0, database_path: self.path.clone() });
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `String(value)` of a result cell.
fn js_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) => "null".into(),
        Some(other) => other.to_string(),
        None => "undefined".into(),
    }
}

/// `String.prototype.trim` (the JavaScript white space set).
fn codebot_js_trim(text: &str) -> &str {
    text.trim_matches(crate::store::is_js_whitespace)
}

/// `mkdir(directory, { recursive: true, mode: 0o700 })`: new folders are private; an existing folder keeps its mode.
fn create_private_dir(directory: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent_write(tables: &AgentTables, sql: &str, parameters: Vec<Param>) {
        let mut state = tables.lock();
        tables.ensure(&mut state).expect("ensure").expect("ready");
        tables.run(&mut state, Mode::Write, sql, parameters, true).expect("write");
        tables.close(&mut state);
    }

    #[test]
    fn a_new_folder_gets_the_file_and_an_empty_list() {
        let root = tempfile::tempdir().expect("temp");
        let tables = AgentTables::new(&root.path().join("Shared"));
        assert_eq!(tables.list_shared(), Ok(vec![]));
        let file = root.path().join("Shared/Data/agent-data.db");
        assert!(file.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).expect("file").permissions().mode() & 0o777, 0o600);
            let folder = std::fs::metadata(root.path().join("Shared/Data")).expect("folder");
            assert_eq!(folder.permissions().mode() & 0o777, 0o700);
        }
    }

    #[test]
    fn tables_list_with_owner_and_rows_and_the_user_removes_any() {
        let root = tempfile::tempdir().expect("temp");
        let tables = AgentTables::new(root.path());
        agent_write(&tables, "CREATE TABLE \"Notes \"\"x\"\"\" (id INTEGER)", vec![]);
        agent_write(&tables, "INSERT INTO \"Notes \"\"x\"\"\" VALUES (1), (2)", vec![]);
        agent_write(&tables, "CREATE TABLE plain (id INTEGER)", vec![]);
        agent_write(
            &tables,
            "INSERT INTO codebot_metadata VALUES (?, ?, ?), (?, ?, ?)",
            ["Notes \"x\"", "agent-1", "t", "plain", "", "t"].into_iter().map(|v| Param::Text(v.into())).collect(),
        );
        assert_eq!(
            tables.list_shared(),
            Ok(vec![
                SharedTable { name: "Notes \"x\"".into(), owner_agent_id: Some("agent-1".into()), row_count: Some(2) },
                SharedTable { name: "plain".into(), owner_agent_id: None, row_count: Some(0) },
            ])
        );
        assert_eq!(tables.remove_as_user("  NOTES \"X\" "), Ok(()));
        assert_eq!(tables.remove_as_user("gone"), Err(TablesError("There is no table called gone.".into())));
        let listed = tables.list().expect("list").expect("ok");
        assert_eq!(listed.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["plain"]);
        assert_eq!(listed[0].sql, "CREATE TABLE plain (id INTEGER)");
        // The owner row of the removed table is gone.
        let mut state = tables.lock();
        let rows = tables.run(&mut state, Mode::Read, "SELECT table_name FROM codebot_metadata", vec![], false).expect("read");
        assert_eq!(rows.rows, vec![vec![Value::String("plain".into())]]);
    }

    #[test]
    fn a_deleted_file_is_made_again() {
        let root = tempfile::tempdir().expect("temp");
        let tables = AgentTables::new(root.path());
        agent_write(&tables, "CREATE TABLE t (id INTEGER)", vec![]);
        std::fs::remove_file(tables.path()).expect("remove");
        assert_eq!(tables.list_shared(), Ok(vec![]));
        assert!(Path::new(tables.path()).is_file());
    }

    #[test]
    fn an_unreadable_file_is_unavailable() {
        let root = tempfile::tempdir().expect("temp");
        let tables = AgentTables::new(root.path());
        std::fs::create_dir_all(root.path().join("Data")).expect("folder");
        std::fs::write(tables.path(), b"not a database at all, just some text that is long enough").expect("write");
        assert_eq!(tables.list_shared(), Err(TablesError(SHARED_DATA_UNAVAILABLE.into())));
        assert_eq!(tables.remove_as_user("t"), Err(TablesError("file is not a database".into())));
    }

    #[test]
    fn a_blocked_folder_reports_the_node_text() {
        let root = tempfile::tempdir().expect("temp");
        std::fs::write(root.path().join("Shared"), b"a file").expect("write");
        let tables = AgentTables::new(&root.path().join("Shared"));
        let error = tables.list_shared().expect_err("blocked");
        assert!(error.0.starts_with("ENOTDIR: not a directory, mkdir '") || error.0.starts_with("EEXIST: "), "{error}");
    }
}
