use super::{column_exists, Migration, Result};
use rusqlite::Connection;

// Migration 60 ties an agent memory to a site: the host name of the pages it is about, such as
// `github.com`, or NULL for a memory of no site. Frozen with the migration. No default: every existing
// memory stays a memory of no site. ADD COLUMN puts it after the last column, before the UNIQUE
// constraint. The index serves the recall of one site's memories when the agent opens a page of it.
pub const V60_AGENT_MEMORY_SITE_COLUMN_SQL: &str =
    r#"site TEXT CHECK(site IS NULL OR length(site) BETWEEN 1 AND 253)"#;
pub const V60_AGENT_MEMORY_SITE_INDEX_SQL: &str = r#"
  CREATE INDEX IF NOT EXISTS agent_memories_site
    ON projection_agent_memories(agent_id, site) WHERE site IS NOT NULL;
"#;

// Migration 60 adds the site of an agent memory.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    // A development profile that ran this version before it shipped has the column already.
    if !column_exists(db, "projection_agent_memories", "site")? {
        db.execute_batch(&format!(
            "ALTER TABLE projection_agent_memories ADD COLUMN {V60_AGENT_MEMORY_SITE_COLUMN_SQL}"
        ))?;
    }
    db.execute_batch(V60_AGENT_MEMORY_SITE_INDEX_SQL)
}

// Adds one nullable column and a partial index: no rebuild, so no foreign-key pause and no vacuum.
// Every existing memory gets no site, so the agent recalls it as before.
pub static MIGRATION: Migration = Migration {
    version: 60,
    name: "agent-memory-site",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
