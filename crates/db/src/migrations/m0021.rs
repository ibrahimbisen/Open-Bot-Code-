use super::{Migration, Result};
use rusqlite::Connection;
use std::collections::HashSet;

// The value of `COMPUTER_USE_MCP_SERVER_NAME` in `@codebot/contracts/ipc` when this migration shipped.
const COMPUTER_USE_MCP_SERVER_NAME: &str = "computer_use";

/// Moves a saved MCP server off the name the Computer Use driver now takes.
///
/// The name was free until the driver arrived, so a database written by a shipped release can hold a
/// server the user named `computer_use`. CodeBot appends its own entry under that name at spawn, and
/// all four providers key servers by name: Codex and Claude would hand the agent CodeBot's server in
/// place of the user's, and an ACP provider would receive two servers with one name. The row is
/// renamed rather than removed, so the user keeps the server, its command and its secrets, and sees
/// the new name where they configured it. A later save cannot take the name back: `mcpConfigErrors`
/// refuses it.
fn free_computer_use_server_name(db: &Connection) -> Result<()> {
    let colliding: Vec<(String, String)> = {
        let mut statement =
            db.prepare("SELECT mcp_server_id, name FROM projection_mcp_servers WHERE lower(name) = ?1")?;
        let rows = statement.query_map([COMPUTER_USE_MCP_SERVER_NAME], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>>>()?
    };
    if colliding.is_empty() {
        return Ok(());
    }

    let mut taken: HashSet<String> = HashSet::new();
    {
        let mut statement = db.prepare("SELECT name FROM projection_mcp_servers")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        for name in rows {
            taken.insert(name?.to_lowercase());
        }
    }
    for (mcp_server_id, _previous_name) in colliding {
        let name = free_server_name(&taken);
        taken.insert(name.to_lowercase());
        db.execute("UPDATE projection_mcp_servers SET name = ?1 WHERE mcp_server_id = ?2", (&name, &mcp_server_id))?;
        // REVIEW: the TS migration logged a warning here ("Renamed a saved MCP server, because Computer Use
        // now uses its name.", from/to). The db crate has no logger dependency, so the log line is not ported.
    }
    Ok(())
}

/// The first `computer_use_saved` name the unique index will accept.
fn free_server_name(taken: &HashSet<String>) -> String {
    let base = format!("{COMPUTER_USE_MCP_SERVER_NAME}_saved");
    if !taken.contains(&base) {
        return base;
    }
    let mut suffix: u64 = 2;
    loop {
        let candidate = format!("{base}_{suffix}");
        if !taken.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

// Renames rows only, so no foreign-key pause, no vacuum, and nothing to mirror in the latest
// schema: a new database has no rows to rename.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    free_computer_use_server_name(db)
}

pub static MIGRATION: Migration = Migration {
    version: 21,
    name: "free-computer-use-server-name",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
