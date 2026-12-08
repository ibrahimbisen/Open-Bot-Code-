use super::{Migration, Result};
use rusqlite::{Connection, params_from_iter};
use std::collections::HashSet;

// Frozen port of `0013-generated-agent-ids.ts`. Every persisted `bot-<uuid>` becomes `agent-<uuid>`
// in id columns, derived thread ids, command and aggregate ids, and inside stored JSON and message
// text. Only id values are rewritten; avatar seeds are masked first and restored after. See the TS
// file for the long reasoning; this port keeps the same phases, order and SQL.

/// `isUuidV4` as this migration shipped: 8-4-4-4-12 hex, version nibble 4, variant 8, 9, a or b.
fn is_uuid_v4(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    let lengths = [8usize, 4, 4, 4, 12];
    if parts.len() != 5 || parts.iter().zip(lengths).any(|(part, length)| part.len() != length) {
        return false;
    }
    if !parts.iter().all(|part| part.bytes().all(|byte| byte.is_ascii_hexdigit())) {
        return false;
    }
    parts[2].as_bytes()[0] == b'4' && matches!(parts[3].as_bytes()[0].to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b')
}

fn is_generated_agent_id(agent_id: &str) -> bool {
    let rest = agent_id.strip_prefix("agent-").or_else(|| agent_id.strip_prefix("bot-"));
    rest.is_some_and(is_uuid_v4)
}

struct Rename {
    old_id: String,
    new_id: String,
    workspace_path: Option<String>,
}

struct TextTable {
    name: String,
    columns: Vec<String>,
}

#[derive(Clone)]
struct Substitution {
    from: String,
    to: String,
}

/// Replacements that share one pass over the data (keeps nesting inside SQLite's depth limit).
const SUBSTITUTION_BATCH: usize = 16;

fn rewrite_generated_agent_ids(db: &Connection, _applied_at: &str) -> Result<()> {
    let renames = read_agent_id_renames(db)?;
    if renames.is_empty() {
        return Ok(());
    }
    let tables = text_column_tables(db)?;
    let masks: Vec<Substitution> = renames
        .iter()
        .enumerate()
        .map(|(index, rename)| Substitution { from: seed_literal(&rename.old_id), to: seed_sentinel(index) })
        .collect();
    substitute_all(db, &tables, &masks)?;
    substitute_all(db, &tables, &legacy_workspace_roots(&renames))?;
    let ids: Vec<Substitution> =
        renames.iter().map(|rename| Substitution { from: rename.old_id.clone(), to: rename.new_id.clone() }).collect();
    substitute_all(db, &tables, &ids)?;
    let restore: Vec<Substitution> =
        masks.iter().map(|mask| Substitution { from: mask.to.clone(), to: mask.from.clone() }).collect();
    substitute_all(db, &tables, &restore)
}

fn seed_literal(seed: &str) -> String {
    format!("\"avatarSeed\":\"{seed}\"")
}

fn seed_sentinel(index: usize) -> String {
    format!("\"avatarSeed\":\"\\u0000codebot-avatar-seed-{index}\\u0000\"")
}

fn read_agent_id_renames(db: &Connection) -> Result<Vec<Rename>> {
    let rows: Vec<(String, Option<String>)> = {
        let mut statement = db.prepare(
            "SELECT agent_id, json_extract(agent_json, '$.workspacePath') AS workspace_path
       FROM projection_agents
       WHERE agent_id LIKE 'bot-%'",
        )?;
        let mut rows = statement.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let Ok(agent_id) = row.get::<_, String>(0) else { continue };
            let path = row.get::<_, Option<String>>(1).unwrap_or(None);
            out.push((agent_id, path));
        }
        out
    };
    let mut taken: HashSet<String> = HashSet::new();
    {
        let mut statement = db.prepare("SELECT agent_id FROM projection_agents")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            if let Ok(agent_id) = row.get::<_, String>(0) {
                taken.insert(agent_id);
            }
        }
    }
    let mut renames = Vec::new();
    for (agent_id, workspace_path) in rows {
        if !is_generated_agent_id(&agent_id) {
            continue;
        }
        let new_id = format!("agent-{}", &agent_id["bot-".len()..]);
        if taken.contains(&new_id) {
            continue;
        }
        if contained_in_another_id(&agent_id, &taken) {
            continue;
        }
        renames.push(Rename { old_id: agent_id, new_id, workspace_path });
    }
    Ok(renames)
}

fn contained_in_another_id(agent_id: &str, taken: &HashSet<String>) -> bool {
    taken.iter().any(|candidate| candidate != agent_id && candidate.contains(agent_id))
}

fn json_escape(value: &str) -> String {
    let quoted = serde_json::to_string(value).unwrap_or_default();
    quoted[1..quoted.len() - 1].to_string()
}

fn legacy_workspace_roots(renames: &[Rename]) -> Vec<Substitution> {
    // Insertion ordered map: a repeated key keeps its first position and takes the last value.
    let mut roots: Vec<Substitution> = Vec::new();
    for rename in renames {
        let Some(path) = &rename.workspace_path else { continue };
        for separator in ["/", "\\"] {
            let root = ["CodeBot", "Bots", ""].join(separator);
            let suffix = format!("{separator}{root}{}", rename.old_id);
            let Some(prefix) = path.strip_suffix(&suffix) else { continue };
            let from = format!("{prefix}{separator}{root}");
            let to = format!("{}Agents{separator}", &from[..from.len() - format!("Bots{separator}").len()]);
            for (raw_from, raw_to) in [(from.clone(), to.clone()), (json_escape(&from), json_escape(&to))] {
                match roots.iter_mut().find(|entry| entry.from == raw_from) {
                    Some(entry) => entry.to = raw_to,
                    None => roots.push(Substitution { from: raw_from, to: raw_to }),
                }
            }
        }
    }
    roots
}

fn is_preserved_text(table: &str, column: &str) -> bool {
    table == "projection_agent_memories" && (column == "text" || column == "normalized_text")
}

fn quote_identifier(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

fn text_column_tables(db: &Connection) -> Result<Vec<TextTable>> {
    let names: Vec<String> = {
        let mut statement = db.prepare(
            "SELECT name FROM sqlite_master
       WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name != 'schema_migrations'",
        )?;
        let mut rows = statement.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            if let Ok(name) = row.get::<_, String>(0) {
                out.push(name);
            }
        }
        out
    };
    let mut tables = Vec::new();
    for name in names {
        let mut columns = Vec::new();
        let mut statement = db.prepare(&format!("PRAGMA table_info({})", quote_identifier(&name)))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let (Ok(column), Ok(kind)) = (row.get::<_, String>("name"), row.get::<_, String>("type")) else {
                continue;
            };
            if kind.to_uppercase() != "TEXT" || is_preserved_text(&name, &column) {
                continue;
            }
            columns.push(column);
        }
        if !columns.is_empty() {
            tables.push(TextTable { name, columns });
        }
    }
    Ok(tables)
}

fn like_pattern(search: &str) -> String {
    format!("%{}%", search.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))
}

fn substitute_all(db: &Connection, tables: &[TextTable], substitutions: &[Substitution]) -> Result<()> {
    for batch in substitutions.chunks(SUBSTITUTION_BATCH) {
        for table in tables {
            let mut parameters: Vec<String> = Vec::new();
            let mut assignments: Vec<String> = Vec::new();
            for column in &table.columns {
                let mut expression = quote_identifier(column);
                for Substitution { from, to } in batch {
                    expression = format!("replace({expression}, ?, ?)");
                    parameters.push(from.clone());
                    parameters.push(to.clone());
                }
                assignments.push(format!("{} = {expression}", quote_identifier(column)));
            }
            let mut matches: Vec<String> = Vec::new();
            for column in &table.columns {
                for Substitution { from, .. } in batch {
                    matches.push(format!("{} LIKE ? ESCAPE '\\'", quote_identifier(column)));
                    parameters.push(like_pattern(from));
                }
            }
            let sql = format!(
                "UPDATE OR REPLACE {} SET {} WHERE {}",
                quote_identifier(&table.name),
                assignments.join(", "),
                matches.join(" OR ")
            );
            db.execute(&sql, params_from_iter(parameters.iter()))?;
        }
    }
    Ok(())
}

pub static MIGRATION: Migration = Migration {
    version: 13,
    name: "generated-agent-ids",
    disable_foreign_keys: true,
    vacuum_after_commit: true,
    up: rewrite_generated_agent_ids,
};
