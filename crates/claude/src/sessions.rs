//! Session listing straight from `<config>/projects/<munged cwd>/*.jsonl` (no CLI, no SDK).
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Debug, Clone, PartialEq)]
pub struct SessionInfo {
    pub session_id: String,
    pub summary: String,
    pub custom_title: Option<String>,
    pub first_prompt: Option<String>,
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    pub file_size: u64,
    pub last_modified_ms: u64,
    pub created_at_ms: Option<i64>,
}

/// The CLI names the project folder after the working directory with every non-alphanumeric byte as `-`.
/// (Paths longer than 200 characters get a hash suffix in the CLI; not handled yet.)
pub fn project_dir_name(cwd: &str) -> String {
    cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

pub fn default_config_dir() -> PathBuf {
    if let Ok(d) = std::env::var("CLAUDE_CONFIG_DIR") {
        return PathBuf::from(d);
    }
    PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default()).join(".claude")
}

pub fn list_sessions(config_dir: &Path, cwd: &Path) -> std::io::Result<Vec<SessionInfo>> {
    let real = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let dir = config_dir.join("projects").join(project_dir_name(&real.to_string_lossy()));
    let mut out = Vec::new();
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) != Some("jsonl") {
            continue;
        }
        if let Some(info) = read_session(&p) {
            out.push(info);
        }
    }
    out.sort_by_key(|info| std::cmp::Reverse(info.last_modified_ms));
    Ok(out)
}

fn first_text(content: &Value) -> Option<String> {
    match content {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => a.iter().find_map(|b| {
            (b.get("type").and_then(Value::as_str) == Some("text")).then(|| b.get("text")?.as_str().map(String::from))?
        }),
        _ => None,
    }
}

fn read_session(path: &Path) -> Option<SessionInfo> {
    let meta = fs::metadata(path).ok()?;
    let id = path.file_stem()?.to_str()?.to_string();
    let text = fs::read_to_string(path).ok()?;
    let (mut first_prompt, mut cwd, mut branch, mut created) = (None, None, None, None);
    let (mut custom, mut ai) = (None, None);
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if created.is_none() {
            created = v.get("timestamp").and_then(Value::as_str).and_then(parse_iso_ms);
        }
        if cwd.is_none() {
            cwd = v.get("cwd").and_then(Value::as_str).map(String::from);
        }
        if branch.is_none() {
            branch = v.get("gitBranch").and_then(Value::as_str).map(String::from);
        }
        match v.get("type").and_then(Value::as_str) {
            Some("user") if first_prompt.is_none() && v.get("isMeta").and_then(Value::as_bool) != Some(true) => {
                first_prompt = v.get("message").and_then(|m| m.get("content")).and_then(first_text);
            }
            Some("custom-title") => custom = v.get("customTitle").and_then(Value::as_str).map(String::from),
            Some("ai-title") => ai = v.get("aiTitle").and_then(Value::as_str).map(String::from),
            _ => {}
        }
    }
    first_prompt.as_ref()?; // sessions without a user prompt are not listed
    let title = custom.clone().or(ai);
    let summary = title.clone().or_else(|| first_prompt.clone()).unwrap_or_default();
    Some(SessionInfo {
        session_id: id,
        summary,
        custom_title: title,
        first_prompt,
        cwd,
        git_branch: branch,
        file_size: meta.len(),
        last_modified_ms: meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64,
        created_at_ms: created,
    })
}

/// "2026-12-08T18:56:48.970Z" to epoch milliseconds.
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[10] != b'T' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    let ms = if b.get(19) == Some(&b'.') { s.get(20..23)?.parse::<i64>().ok()? } else { 0 };
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(((days * 24 + hh) * 60 + mm) * 60_000 + ss * 1000 + ms)
}
