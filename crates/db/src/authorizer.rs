//! The SQL authorizer: a pure port of `authorize()` in agent-database-host.ts,
//! over raw SQLite action codes so it can be tested without a connection.

use rusqlite::ffi;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const METADATA_TABLE: &str = "codebot_metadata";
const ALLOWED_VTABLE_MODULES: [&str; 4] = ["fts5", "fts5vocab", "rtree", "rtreecheck"];
const MODULE_PRAGMAS: [&str; 2] = ["data_version", "page_size"];
const DENIED_FUNCTIONS: [&str; 5] = [
    "load_extension",
    "readfile",
    "writefile",
    "edit",
    "fts3_tokenizer",
];

/// Per-request state shared by every connection (the TS host kept globals).
#[derive(Default)]
pub struct AuthState {
    pub provisioning: AtomicBool,
    pub protected_tables: Mutex<HashSet<String>>,
}

impl AuthState {
    pub fn begin(&self, provision: bool, protected: &[String]) {
        self.provisioning.store(provision, Ordering::SeqCst);
        *self.protected_tables.lock().unwrap() =
            protected.iter().map(|t| t.to_lowercase()).collect();
    }
    pub fn end(&self) {
        self.begin(false, &[]);
    }
    fn owned_by_another(&self, table: Option<&str>) -> bool {
        if self.provisioning.load(Ordering::SeqCst) {
            return false;
        }
        let Some(table) = table else { return false };
        let name = table.to_lowercase();
        name == METADATA_TABLE || self.protected_tables.lock().unwrap().contains(&name)
    }
}

/// Returns true when the action is denied.
pub fn denies(
    state: &AuthState,
    code: i32,
    first: Option<&str>,
    second: Option<&str>,
    trigger_or_view: Option<&str>,
) -> bool {
    let lower_in = |value: Option<&str>, set: &[&str]| {
        value.is_some_and(|v| set.contains(&v.to_lowercase().as_str()))
    };
    match code {
        ffi::SQLITE_ATTACH | ffi::SQLITE_DETACH => true,
        ffi::SQLITE_PRAGMA => !(second.is_none() && lower_in(first, &MODULE_PRAGMAS)),
        ffi::SQLITE_CREATE_VTABLE => !lower_in(second, &ALLOWED_VTABLE_MODULES),
        ffi::SQLITE_FUNCTION => lower_in(second, &DENIED_FUNCTIONS),
        ffi::SQLITE_INSERT | ffi::SQLITE_UPDATE | ffi::SQLITE_DELETE => {
            first == Some(METADATA_TABLE)
                && !(state.provisioning.load(Ordering::SeqCst) && trigger_or_view.is_none())
        }
        ffi::SQLITE_DROP_TABLE | ffi::SQLITE_DROP_VTABLE => state.owned_by_another(first),
        ffi::SQLITE_ALTER_TABLE => state.owned_by_another(second),
        ffi::SQLITE_CREATE_TRIGGER | ffi::SQLITE_DROP_TRIGGER | ffi::SQLITE_DROP_TEMP_TRIGGER => {
            state.owned_by_another(second)
        }
        ffi::SQLITE_CREATE_TEMP_TRIGGER => true,
        _ => false,
    }
}

/// Undo rusqlite's typed view back into the raw (code, arg1, arg2) triple.
fn raw<'a>(action: &AuthAction<'a>) -> (i32, Option<&'a str>, Option<&'a str>) {
    use AuthAction as A;
    match *action {
        A::Unknown { code, arg1, arg2 } => (code, arg1, arg2),
        A::Attach { filename } => (ffi::SQLITE_ATTACH, Some(filename), None),
        A::Detach { database_name } => (ffi::SQLITE_DETACH, Some(database_name), None),
        A::Pragma {
            pragma_name,
            pragma_value,
        } => (ffi::SQLITE_PRAGMA, Some(pragma_name), pragma_value),
        A::CreateVtable {
            table_name,
            module_name,
        } => (
            ffi::SQLITE_CREATE_VTABLE,
            Some(table_name),
            Some(module_name),
        ),
        A::DropVtable {
            table_name,
            module_name,
        } => (ffi::SQLITE_DROP_VTABLE, Some(table_name), Some(module_name)),
        A::Function { function_name } => (ffi::SQLITE_FUNCTION, None, Some(function_name)),
        A::Insert { table_name } => (ffi::SQLITE_INSERT, Some(table_name), None),
        A::Update {
            table_name,
            column_name,
        } => (ffi::SQLITE_UPDATE, Some(table_name), Some(column_name)),
        A::Delete { table_name } => (ffi::SQLITE_DELETE, Some(table_name), None),
        A::DropTable { table_name } => (ffi::SQLITE_DROP_TABLE, Some(table_name), None),
        A::AlterTable {
            database_name,
            table_name,
        } => (
            ffi::SQLITE_ALTER_TABLE,
            Some(database_name),
            Some(table_name),
        ),
        A::CreateTrigger {
            trigger_name,
            table_name,
        } => (
            ffi::SQLITE_CREATE_TRIGGER,
            Some(trigger_name),
            Some(table_name),
        ),
        A::DropTrigger {
            trigger_name,
            table_name,
        } => (
            ffi::SQLITE_DROP_TRIGGER,
            Some(trigger_name),
            Some(table_name),
        ),
        A::DropTempTrigger {
            trigger_name,
            table_name,
        } => (
            ffi::SQLITE_DROP_TEMP_TRIGGER,
            Some(trigger_name),
            Some(table_name),
        ),
        A::CreateTempTrigger {
            trigger_name,
            table_name,
        } => (
            ffi::SQLITE_CREATE_TEMP_TRIGGER,
            Some(trigger_name),
            Some(table_name),
        ),
        // Every other action is allowed by the TS authorizer.
        _ => (-1, None, None),
    }
}

pub fn authorize(state: &Arc<AuthState>, ctx: AuthContext<'_>) -> Authorization {
    let (code, first, second) = raw(&ctx.action);
    if denies(state, code, first, second, ctx.accessor) {
        Authorization::Deny
    } else {
        Authorization::Allow
    }
}
