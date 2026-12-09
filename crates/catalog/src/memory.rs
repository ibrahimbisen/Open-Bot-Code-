//! Memory helpers of `memory-store.ts` (text, site, prompt line, save plan). The store itself (list, get, search,
//! paging, selections, writes) lives in `codebot-db` (`codebot_db::memory::AgentMemoryStore`); the copy of its read
//! side that used to be here is gone.
//!
//! `plan_save` only decides what a save must do (dedupe, limit, monotonic `updatedAt`); the write itself is
//! `codebot_db::memory::AgentMemoryStore` (event log and projection in one transaction).
use crate::{CatalogError, js_len};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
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
    static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("[{}]+", crate::JS_SPACE_CLASS)).expect("regex"));
    let collapsed = SPACE.replace_all(text, " ");
    let space = crate::JS_SPACE_CLASS;
    let closing = Regex::new(&format!(r"<[{space}]*/[{space}]*{}", crate::js_ascii_case_pattern(block))).expect("regex");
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
