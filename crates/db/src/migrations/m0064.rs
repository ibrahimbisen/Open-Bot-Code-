use super::{Migration, Result};
use rusqlite::Connection;

// A marker only: it changes no table and no row. From this version on, CodeBot replaces each
// imported Codex and Claude item of `provider_history_staging` with a hash of its JSON. A release
// before it reads such an item as a thread item and fails the import of the session, so that
// release must refuse the database (`NewerDatabaseError`) instead of opening it.
fn up(_db: &Connection, _applied_at: &str) -> Result<()> {
    Ok(())
}

pub static MIGRATION: Migration = Migration {
    version: 64,
    name: "provider-history-compaction",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
