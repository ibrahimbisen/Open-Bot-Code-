//! Memory store: port of `memory-store.ts` helpers and the read/search side of `agent-memory-store.ts`.
//!
//! Dependency note: the TS store writes through `CodeBotDatabase.dispatch` (event log plus projection in
//! one transaction). The `db` crate is a line-protocol SQL host with no memory API, so writes are NOT
//! ported here: `plan_save` returns what a save must do (dedupe, limit, monotonic `updatedAt`) and the
//! caller applies it through the db host once the event log (`orchestration_events`) is ported.
use crate::{CatalogError, js_len};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as Sql};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::sync::LazyLock;

pub const MEMORY_SITE_MAX_LENGTH: usize = 253;
pub const AGENT_MEMORY_TEXT_MAX: usize = 500;
pub const DEFAULT_AGENT_MEMORY_LIMIT: usize = 256;
pub const AGENT_MEMORY_CONTEXT_BUDGET_BYTES: usize = 8192;
pub const SITE_MEMORY_LIMIT: usize = 5;

pub fn validate_memory_text(value: &str) -> Result<String, CatalogError> {
    let text = crate::skills::js_trim(value);
    if text.is_empty() {
        return Err(CatalogError::failed("Memory text is required."));
    }
    if js_len(text) > AGENT_MEMORY_TEXT_MAX {
        return Err(CatalogError::failed("Memory text is too long."));
    }
    Ok(text.to_owned())
}

/// `normalizeMemorySite(value)`.
pub fn normalize_memory_site(value: &str) -> Option<String> {
    static SCHEME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]*://").expect("regex"));
    let trimmed = crate::skills::js_trim(value);
    if trimmed.is_empty() || js_len(trimmed) > 2048 {
        return None;
    }
    let text = if SCHEME.is_match(trimmed) { trimmed.to_owned() } else { format!("https://{trimmed}") };
    let url = url::Url::parse(&text).ok()?;
    let host = url.host_str()?.to_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    let site = host.strip_prefix("www.").unwrap_or(host);
    (!site.is_empty() && js_len(site) <= MEMORY_SITE_MAX_LENGTH).then(|| site.to_owned())
}

/// `memorySitesForHost(hostname)`: the host and its parent domains, down to two labels.
pub fn memory_sites_for_host(hostname: &str) -> Vec<String> {
    static NUMERIC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\d.]+$").expect("regex"));
    let Some(site) = normalize_memory_site(hostname) else { return Vec::new() };
    let labels: Vec<&str> = site.split('.').collect();
    if labels.len() < 2 || NUMERIC.is_match(&site) || site.contains(':') {
        return vec![site];
    }
    (0..labels.len() - 1).map(|i| labels[i..].join(".")).collect()
}

/// `memoryPromptLine(text, block)`.
pub fn memory_prompt_line(text: &str, block: &str) -> String {
    static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s\x{FEFF}]+").expect("regex"));
    let collapsed = SPACE.replace_all(text, " ");
    let closing = Regex::new(&format!(r"(?i)<[\s\x{{FEFF}}]*/[\s\x{{FEFF}}]*{}", regex::escape(block))).expect("regex");
    let replaced = closing.replace_all(&collapsed, format!("< /{block}").as_str()).into_owned();
    crate::skills::js_trim(&replaced).to_owned()
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavePlan {
    /// Existing memory to return unchanged (same text already stored).
    pub existing: Option<String>,
    /// The memory the save would write: id, createdAt, updatedAt.
    pub id: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub text: String,
}

/// Decides a save like `MemoryStore.save`: validate, find the duplicate, enforce the limit, keep `updatedAt` rising.
/// `now` is an ISO timestamp. `new_id` is used for a new memory.
#[allow(clippy::too_many_arguments)] // mirrors the TS save input; a struct would only move the list
pub fn plan_save(conn: &Connection, owner: &str, memory_id: Option<&str>, text: &str, uncapped: bool, limit: usize, now: &str, new_id: &str) -> Result<SavePlan, CatalogError> {
    let text = validate_memory_text(text)?;
    let duplicate: Option<String> = conn
        .query_row("SELECT memory_id FROM projection_agent_memories WHERE agent_id = ? AND normalized_text = ?", params![owner, text], |r| r.get(0))
        .optional()
        .map_err(db_error)?;
    if let Some(duplicate) = duplicate.filter(|d| Some(d.as_str()) != memory_id) {
        return Ok(SavePlan { existing: Some(duplicate), id: None, created_at: None, updated_at: None, text });
    }
    let previous: Option<(String, String)> = match memory_id {
        Some(id) => conn
            .query_row("SELECT created_at, updated_at FROM projection_agent_memories WHERE agent_id = ? AND memory_id = ?", params![owner, id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(db_error)?,
        None => None,
    };
    if memory_id.is_some() && previous.is_none() {
        return Err(CatalogError::failed("This memory no longer exists."));
    }
    if previous.is_none() && !uncapped {
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM projection_agent_memories WHERE agent_id = ?", params![owner], |r| r.get(0)).map_err(db_error)?;
        if count as usize >= limit {
            return Err(CatalogError::failed(format!("An agent can have up to {limit} memories.")));
        }
    }
    let updated_at = match &previous {
        Some((_, prev)) if now <= prev.as_str() => bump_millisecond(prev).unwrap_or_else(|| now.to_owned()),
        _ => now.to_owned(),
    };
    Ok(SavePlan {
        existing: None,
        id: Some(memory_id.map_or_else(|| new_id.to_owned(), str::to_owned)),
        created_at: Some(previous.map_or_else(|| now.to_owned(), |(created, _)| created)),
        updated_at: Some(updated_at),
        text,
    })
}

/// `new Date(Date.parse(iso) + 1).toISOString()` for `YYYY-MM-DDTHH:MM:SS.mmmZ`.
fn bump_millisecond(iso: &str) -> Option<String> {
    let (head, millis) = iso.strip_suffix('Z')?.rsplit_once('.')?;
    let next = millis.parse::<u32>().ok()? + 1;
    if next >= 1000 {
        return None;
    }
    Some(format!("{head}.{next:03}Z"))
}

fn db_error(error: rusqlite::Error) -> CatalogError {
    CatalogError::failed(format!("Memory database error: {error}"))
}

// ---- read and search ------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct MemorySelection {
    pub memory_id: String,
    pub inclusion: String,
    pub user_controlled: bool,
    pub revision: i64,
}

/// Read side of `AgentMemoryStore` over a connection to the app database.
pub struct AgentMemoryReader<'a> {
    pub conn: &'a Connection,
}

const COLUMNS: &str = "memory_id, text, origin, source_turn_id, created_at, updated_at, site";

fn memory_json(row: &rusqlite::Row<'_>, agent_id: &str) -> rusqlite::Result<Value> {
    let origin: String = row.get(2)?;
    let source: Option<String> = row.get(3)?;
    let site: Option<String> = row.get(6)?;
    let mut map = Map::new();
    map.insert("id".into(), json!(row.get::<_, String>(0)?));
    map.insert("text".into(), json!(row.get::<_, String>(1)?));
    map.insert("origin".into(), json!(origin));
    map.insert("sourceTurnId".into(), json!(source));
    map.insert("createdAt".into(), json!(row.get::<_, String>(4)?));
    map.insert("updatedAt".into(), json!(row.get::<_, String>(5)?));
    if let Some(site) = site.filter(|s| !s.is_empty()) {
        map.insert("site".into(), json!(site));
    }
    map.insert("agentId".into(), json!(agent_id));
    Ok(Value::Object(map))
}

impl AgentMemoryReader<'_> {
    pub fn list(&self, agent_id: &str) -> Result<Vec<Value>, CatalogError> {
        let sql = format!("SELECT {COLUMNS} FROM projection_agent_memories WHERE agent_id = ? ORDER BY updated_at DESC, memory_id");
        let mut statement = self.conn.prepare(&sql).map_err(db_error)?;
        statement.query_map(params![agent_id], |r| memory_json(r, agent_id)).map_err(db_error)?.collect::<Result<_, _>>().map_err(db_error)
    }

    pub fn get(&self, agent_id: &str, memory_id: &str) -> Result<Option<Value>, CatalogError> {
        let sql = format!("SELECT {COLUMNS} FROM projection_agent_memories WHERE agent_id = ? AND memory_id = ?");
        self.conn.query_row(&sql, params![agent_id, memory_id], |r| memory_json(r, agent_id)).optional().map_err(db_error)
    }

    pub fn count(&self, agent_id: &str) -> Result<i64, CatalogError> {
        self.conn.query_row("SELECT COUNT(*) FROM projection_agent_memories WHERE agent_id = ?", params![agent_id], |r| r.get(0)).map_err(db_error)
    }

    pub fn get_selection(&self, memory_id: &str) -> Result<Option<MemorySelection>, CatalogError> {
        self.conn
            .query_row("SELECT memory_id, inclusion, user_controlled, revision FROM agent_memory_selections WHERE memory_id = ?", params![memory_id], |r| {
                Ok(MemorySelection { memory_id: r.get(0)?, inclusion: r.get(1)?, user_controlled: r.get::<_, i64>(2)? != 0, revision: r.get(3)? })
            })
            .optional()
            .map_err(db_error)
    }

    pub fn list_for_sites(&self, agent_id: &str, sites: &[String], limit: usize) -> Result<Vec<Value>, CatalogError> {
        if sites.is_empty() {
            return Ok(Vec::new());
        }
        let marks = vec!["?"; sites.len()].join(", ");
        let sql = format!(
            "SELECT m.memory_id FROM projection_agent_memories m
       LEFT JOIN agent_memory_selections s ON s.memory_id = m.memory_id
       WHERE m.agent_id = ? AND m.site IN ({marks})
         AND COALESCE(s.inclusion, 'searchable') <> 'essential'
       ORDER BY m.updated_at DESC, m.memory_id LIMIT ?"
        );
        let mut values: Vec<Sql> = vec![Sql::Text(agent_id.to_owned())];
        values.extend(sites.iter().map(|s| Sql::Text(s.clone())));
        values.push(Sql::Integer(limit as i64));
        let mut statement = self.conn.prepare(&sql).map_err(db_error)?;
        let ids: Vec<String> = statement.query_map(params_from_iter(values), |r| r.get(0)).map_err(db_error)?.collect::<Result<_, _>>().map_err(db_error)?;
        let mut out = Vec::new();
        for id in ids {
            out.extend(self.get(agent_id, &id)?);
        }
        Ok(out)
    }

    pub fn for_host(&self, agent_id: &str, hostname: &str, limit: usize) -> Result<Vec<Value>, CatalogError> {
        self.list_for_sites(agent_id, &memory_sites_for_host(hostname), limit)
    }

    fn retrieved(&self, agent_id: &str, memory_id: &str) -> Result<Value, CatalogError> {
        let (Some(mut memory), Some(selection)) = (self.get(agent_id, memory_id)?, self.get_selection(memory_id)?) else {
            return Err(CatalogError::failed("This memory no longer exists."));
        };
        let map = memory.as_object_mut().expect("object");
        map.insert("inclusion".into(), json!(selection.inclusion));
        map.insert("userControlled".into(), json!(selection.user_controlled));
        map.insert("revision".into(), json!(selection.revision));
        Ok(memory)
    }

    /// `AgentMemoryStore.search(agentId, query, limit)`. Error code -32602 is the TS `query` problem.
    pub fn search(&self, agent_id: &str, query: &str, limit: usize) -> Result<Value, CatalogError> {
        static TERM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}\p{M}]+").expect("regex"));
        let terms: Vec<&str> = TERM.find_iter(query).map(|m| m.as_str()).collect();
        if js_len(query) > 256 || terms.is_empty() || !(1..=10).contains(&limit) {
            return Err(CatalogError::invalid("Enter one or more search words, up to 256 characters."));
        }
        let mut seen = BTreeSet::new();
        let mut parts: Vec<String> = Vec::new();
        for term in &terms {
            let letters: Vec<char> = term.chars().collect();
            let mut candidates = vec![format!("\"{term}\"")];
            if letters.len() >= 6 {
                let keep = 4.max(letters.len() - 3);
                candidates.push(format!("\"{}\"*", letters[..keep].iter().collect::<String>()));
            }
            for c in candidates {
                if seen.insert(c.clone()) {
                    parts.push(c);
                }
            }
        }
        let expression = parts.join(" OR ");
        let mut statement = self
            .conn
            .prepare(
                "SELECT m.memory_id FROM agent_memory_search JOIN projection_agent_memories m ON m.rowid = agent_memory_search.rowid
       WHERE agent_memory_search MATCH ? AND m.agent_id = ?
       ORDER BY bm25(agent_memory_search), m.updated_at DESC, m.memory_id LIMIT ?",
            )
            .map_err(db_error)?;
        let indexed: Vec<String> = statement
            .query_map(params![expression, agent_id, (limit + 1) as i64], |r| r.get(0))
            .map_err(db_error)?
            .collect::<Result<_, _>>()
            .map_err(db_error)?;
        let ids: Vec<String> = if indexed.len() > limit {
            indexed
        } else {
            let unique: Vec<&str> = {
                let mut s = BTreeSet::new();
                terms.iter().copied().filter(|t| s.insert(*t)).collect()
            };
            let clauses = vec!["text LIKE ?"; unique.len()].join(" OR ");
            let sql = format!("SELECT memory_id, text FROM projection_agent_memories WHERE agent_id = ? AND ({clauses}) ORDER BY updated_at DESC, memory_id");
            let mut values: Vec<Sql> = vec![Sql::Text(agent_id.to_owned())];
            values.extend(unique.iter().map(|t| Sql::Text(format!("%{t}%"))));
            let mut statement = self.conn.prepare(&sql).map_err(db_error)?;
            let rows: Vec<(String, String)> =
                statement.query_map(params_from_iter(values), |r| Ok((r.get(0)?, r.get(1)?))).map_err(db_error)?.collect::<Result<_, _>>().map_err(db_error)?;
            let mut merged = indexed;
            for (id, text) in rows {
                if unique.iter().any(|t| unindexed_term_matches(t, &text)) && !merged.contains(&id) {
                    merged.push(id);
                }
            }
            merged.truncate(limit + 1);
            merged
        };
        let mut memories: Vec<Value> = Vec::new();
        let mut has_more = ids.len() > limit;
        for id in ids.iter().take(limit) {
            let memory = self.retrieved(agent_id, id)?;
            let mut probe = memories.clone();
            probe.push(memory.clone());
            if json!({ "memories": probe, "hasMore": false }).to_string().len() > AGENT_MEMORY_CONTEXT_BUDGET_BYTES {
                has_more = true;
                break;
            }
            memories.push(memory);
        }
        Ok(json!({ "memories": memories, "hasMore": has_more }))
    }

    /// `AgentMemoryStore.listPage(agentId, after)`.
    pub fn list_page(&self, agent_id: &str, after: Option<&str>) -> Result<Value, CatalogError> {
        let mut statement = self
            .conn
            .prepare("SELECT memory_id FROM projection_agent_memories WHERE agent_id = ? AND (? IS NULL OR memory_id > ?) ORDER BY memory_id LIMIT 26")
            .map_err(db_error)?;
        let ids: Vec<String> = statement.query_map(params![agent_id, after, after], |r| r.get(0)).map_err(db_error)?.collect::<Result<_, _>>().map_err(db_error)?;
        let mut has_more = ids.len() > 25;
        let mut memories: Vec<Value> = Vec::new();
        for id in ids.iter().take(25) {
            let memory = self.retrieved(agent_id, id)?;
            let mut probe = memories.clone();
            probe.push(memory.clone());
            if json!({ "memories": probe, "hasMore": true, "nextCursor": id }).to_string().len() > AGENT_MEMORY_CONTEXT_BUDGET_BYTES {
                has_more = true;
                break;
            }
            memories.push(memory);
        }
        let next = if has_more { memories.last().and_then(|m| m["id"].as_str()).map(str::to_owned) } else { None };
        Ok(json!({ "memories": memories, "hasMore": has_more, "nextCursor": next }))
    }
}

// ---- unindexed (CJK and similar) term matching --------------------------------------------

fn is_unspaced_script(c: char) -> bool {
    matches!(c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x20000..=0x2A6DF | 0x2A700..=0x2EBEF | 0x30000..=0x323AF | 0xF900..=0xFAFF | 0x2E80..=0x2FDF | 0x3005 | 0x3007 | 0x3021..=0x3029 | 0x3038..=0x303B // Han
        | 0x3041..=0x3096 | 0x309D..=0x309F | 0x1B001..=0x1B11F | 0x1F200 // Hiragana
        | 0x30A1..=0x30FA | 0x30FD..=0x30FF | 0x31F0..=0x31FF | 0x32D0..=0x32FE | 0x3300..=0x3357 | 0xFF66..=0xFF6F | 0xFF71..=0xFF9D // Katakana
        | 0x1100..=0x11FF | 0x3131..=0x318E | 0xA960..=0xA97C | 0xAC00..=0xD7A3 | 0xD7B0..=0xD7FB | 0xFFA0..=0xFFDC // Hangul
        | 0x0E01..=0x0E3A | 0x0E40..=0x0E5B // Thai
        | 0x0E81..=0x0EDF // Lao
        | 0x1780..=0x17FF | 0x19E0..=0x19FF // Khmer
        | 0x1000..=0x109F | 0xA9E0..=0xA9FE | 0xAA60..=0xAA7F // Myanmar
    )
}

fn is_edge(c: char) -> bool {
    is_unspaced_script(c) || !(c.is_alphanumeric() || is_mark(c))
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x064B..=0x065F | 0x0900..=0x0903 | 0x093A..=0x094F | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0x3099..=0x309A)
}

/// `unindexedTermMatcher(term).pattern.test(text)`: a term made of unspaced-script letters matches anywhere;
/// any other term matches only when it touches unspaced-script text (the index covers the rest).
pub fn unindexed_term_matches(term: &str, text: &str) -> bool {
    let needle: Vec<char> = term.to_lowercase().chars().collect();
    let hay: Vec<char> = text.to_lowercase().chars().collect();
    if needle.is_empty() {
        return true;
    }
    let spaced_contains = |at: usize| hay[at..at + needle.len()] == needle[..];
    if term.chars().any(is_unspaced_script) {
        return hay.windows(needle.len()).any(|w| w == &needle[..]);
    }
    if hay.len() < needle.len() {
        return false;
    }
    (0..=hay.len() - needle.len()).any(|at| {
        if !spaced_contains(at) {
            return false;
        }
        let before = at.checked_sub(1).map(|i| hay[i]);
        let after = hay.get(at + needle.len()).copied();
        let a = before.is_some_and(is_unspaced_script) && after.is_none_or(is_edge);
        let b = before.is_none_or(is_edge) && after.is_some_and(is_unspaced_script);
        a || b
    })
}
