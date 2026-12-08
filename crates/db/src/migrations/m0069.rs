use super::{column_exists, Migration, Result};
use rusqlite::Connection;

pub const V69_MESSAGING_SENDER_MODE_COLUMN_SQL: &str =
    r#"mode TEXT NOT NULL DEFAULT 'reply' CHECK(mode IN ('reply', 'read'))"#;

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    if !column_exists(db, "projection_messaging_allowed_senders", "mode")? {
        db.execute_batch(&format!(
            "ALTER TABLE projection_messaging_allowed_senders ADD COLUMN {V69_MESSAGING_SENDER_MODE_COLUMN_SQL}"
        ))?;
    }
    Ok(())
}

pub static MIGRATION: Migration = Migration {
    version: 69,
    name: "messaging-sender-mode",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
