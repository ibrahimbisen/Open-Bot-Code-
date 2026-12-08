use super::{Migration, Result};
use rusqlite::Connection;

// Shared by migration v44 and the separate new-database schema. IF NOT EXISTS throughout.
//
// The Discord roles whose members can use CodeBot in one connection. A connection with no row lets
// everyone. The name is the one the user chose from, kept so the setting reads the same when a role
// is gone. Configuration, written directly. No CASCADE, as for memories: disconnect keeps the rows.
pub const MESSAGING_ALLOWED_ROLES_SCHEMA_SQL: &str = r#"
  CREATE TABLE IF NOT EXISTS projection_messaging_allowed_roles (
    connection_id TEXT NOT NULL REFERENCES projection_messaging_connections(connection_id),
    role_id TEXT NOT NULL,
    role_name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (connection_id, role_id)
  );
"#;

// Only creates a table, so no foreign-key pause and no vacuum. No connection has a role list yet, so
// everyone can still mention CodeBot, which is what they could before.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    db.execute_batch(MESSAGING_ALLOWED_ROLES_SCHEMA_SQL)
}

pub static MIGRATION: Migration = Migration {
    version: 44,
    name: "messaging-allowed-roles",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
