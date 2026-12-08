use super::{Migration, Result};
use rusqlite::Connection;

// Migration 41 indexes attachments by owner. Each conversation write deletes the attachments of each
// changed message by owner, which without it is a scan of every attachment (#2241). Frozen with the migration.
pub const V41_ATTACHMENT_OWNER_INDEX_SQL: &str = r#"
  CREATE INDEX IF NOT EXISTS attachments_owner ON projection_attachments(owner_kind, owner_id);
"#;

// Only creates an index, so no foreign-key pause and no vacuum.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    db.execute_batch(V41_ATTACHMENT_OWNER_INDEX_SQL)
}

pub static MIGRATION: Migration = Migration {
    version: 41,
    name: "attachment-owner-index",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
