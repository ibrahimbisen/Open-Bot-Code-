//! Port of `src/backend/slash-commands/{slash-command-rows,claude-session-commands,claude-custom-commands,claude-sessions}.ts`
//! and `claude-context-categories.ts`. Checked against TS-recorded fixtures (`tests/fixtures/slash.json`).
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences, options::CollatorOptions};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::{
    cmp::Ordering,
    collections::HashSet,
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub const LIMIT_COMMANDS: usize = 2_000;
pub const LIMIT_NAME: usize = 200;
pub const LIMIT_DESCRIPTION: usize = 2_000;
pub const LIMIT_ARGUMENT_HINT: usize = 400;
pub const LIMIT_ALIASES: usize = 16;
pub const LIMIT_SESSION_TITLE: usize = 400;

// ---------- JS string helpers (UTF-16 lengths, JS whitespace) ----------

fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}'
            | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `text.slice(0, n)` on UTF-16 units (a split surrogate becomes U+FFFD like a lone surrogate would print).
fn utf16_prefix(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&units)
}

/// `value.replace(/\s+/gu, " ")`.
fn collapse_space(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if is_js_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

fn bounded(value: Option<&Value>, limit: usize) -> String {
    let Some(Value::String(s)) = value else { return String::new() };
    let text = js_trim(s);
    if utf16_len(text) > limit {
        format!("{}…", utf16_prefix(text, limit - 1))
    } else {
        text.to_string()
    }
}

fn command_name(value: Option<&Value>) -> Option<String> {
    let Some(Value::String(s)) = value else { return None };
    let name = js_trim(s).trim_start_matches('/');
    let bad = name.chars().any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}');
    (!name.is_empty() && utf16_len(name) <= LIMIT_NAME && !bad).then(|| name.to_string())
}

// ---------- rows ----------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSlashCommand {
    pub name: String,
    pub description: String,
    pub argument_hint: String,
    pub aliases: Vec<String>,
    pub builtin: bool,
    pub terminal_only: bool,
    pub skill: bool,
}

fn alias_names(value: Option<&Value>, name: &str) -> Vec<String> {
    let Some(Value::Array(items)) = value else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if let Some(alias) = command_name(Some(item)) {
            if alias != name && !out.contains(&alias) {
                out.push(alias);
            }
        }
        if out.len() == LIMIT_ALIASES {
            break;
        }
    }
    out
}

fn unique_rows(rows: Vec<EngineSlashCommand>) -> Vec<EngineSlashCommand> {
    let mut out: Vec<EngineSlashCommand> = Vec::new();
    for row in rows {
        match out.iter().position(|known| known.name == row.name) {
            Some(i) => {
                if row.builtin && !out[i].builtin {
                    out[i] = row;
                }
            }
            None => out.push(row),
        }
        if out.len() == LIMIT_COMMANDS {
            break;
        }
    }
    out
}

/// `decodeClaudeSlashCommands`.
pub fn decode_claude_slash_commands(value: &Value) -> Vec<EngineSlashCommand> {
    let Value::Array(items) = value else { return Vec::new() };
    unique_rows(
        items
            .iter()
            .filter_map(|row| {
                let row = row.as_object()?;
                let name = command_name(row.get("name"))?;
                Some(EngineSlashCommand {
                    description: bounded(row.get("description"), LIMIT_DESCRIPTION),
                    argument_hint: bounded(row.get("argumentHint"), LIMIT_ARGUMENT_HINT),
                    aliases: alias_names(row.get("aliases"), &name),
                    builtin: row.get("builtin") == Some(&Value::Bool(true)),
                    terminal_only: false,
                    skill: false,
                    name,
                })
            })
            .collect(),
    )
}

/// `claudeSlashCommandNames`.
pub fn claude_slash_command_names(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if let Some(n) = command_name(Some(item)) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

// ---------- session fold ----------

#[derive(Debug, Clone, Default)]
pub struct ClaudeSessionCommands {
    pub engine_version: Option<String>,
    pub rows: Option<Vec<EngineSlashCommand>>,
    pub names: Option<Vec<String>>,
    pub terminal: Option<Vec<String>>,
    pub skills: Option<Vec<String>>,
    pub plugins: Vec<String>,
    pub emitted: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct HostPlugins {
    pub project: bool,
    pub user: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommandSessionReport {
    pub thread_id: String,
    pub engine_version: Option<String>,
    pub commands: Vec<EngineSlashCommand>,
    pub flags: bool,
    pub plugins: Vec<String>,
    pub host_plugins: HostPlugins,
}

fn engine_version(value: Option<&Value>) -> Option<String> {
    let Some(Value::String(s)) = value else { return None };
    (!js_trim(s).is_empty() && utf16_len(s) <= 80).then(|| js_trim(s).to_string())
}

impl ClaudeSessionCommands {
    pub fn fold_initialization(&mut self, response: &Value) {
        let Some(r) = response.as_object() else { return };
        if let Some(commands) = r.get("commands").filter(|c| c.is_array()) {
            self.rows = Some(decode_claude_slash_commands(commands));
        }
        if let Some(v) = engine_version(r.get("claude_code_version")) {
            self.engine_version = Some(v);
        }
    }

    pub fn fold_command_list(&mut self, commands: &Value) {
        if !commands.is_array() {
            return;
        }
        self.rows = Some(decode_claude_slash_commands(commands));
        self.names = None;
    }

    /// Returns `refetch`.
    pub fn fold_init_message(&mut self, message: &Value) -> bool {
        let Some(m) = message.as_object() else { return false };
        if let Some(v) = engine_version(m.get("claude_code_version")) {
            self.engine_version = Some(v);
        }
        if m.get("slash_commands").is_some_and(Value::is_array) {
            self.names = Some(claude_slash_command_names(m.get("slash_commands")));
        }
        self.terminal = Some(claude_slash_command_names(m.get("terminal_slash_commands")));
        if m.get("skills").is_some_and(Value::is_array) {
            self.skills = Some(claude_slash_command_names(m.get("skills")));
        }
        if let Some(Value::Array(plugins)) = m.get("plugins") {
            self.plugins = plugins
                .iter()
                .filter_map(|p| match p.get("name") {
                    Some(Value::String(n)) if utf16_len(n) <= 200 => Some(n.clone()),
                    _ => None,
                })
                .collect();
        }
        let known: HashSet<&str> = self.rows.iter().flatten().map(|r| r.name.as_str()).collect();
        self.names.as_ref().is_some_and(|names| names.iter().any(|n| !known.contains(n.as_str())))
    }

    fn session_rows(&self) -> Vec<EngineSlashCommand> {
        let terminal: HashSet<&str> = self.terminal.iter().flatten().map(String::as_str).collect();
        let skills: HashSet<&str> = self.skills.iter().flatten().map(String::as_str).collect();
        let listed: Option<HashSet<&str>> = self.names.as_ref().map(|n| n.iter().map(String::as_str).collect());
        let mut rows: Vec<EngineSlashCommand> = self
            .rows
            .iter()
            .flatten()
            .filter(|row| {
                listed.as_ref().is_none_or(|l| l.contains(row.name.as_str()) || row.aliases.iter().any(|a| l.contains(a.as_str())))
            })
            .cloned()
            .collect();
        let known: HashSet<String> = rows.iter().map(|r| r.name.clone()).collect();
        for name in self.names.iter().flatten().filter(|n| !known.contains(*n)) {
            rows.push(EngineSlashCommand {
                name: name.clone(),
                description: String::new(),
                argument_hint: String::new(),
                aliases: Vec::new(),
                builtin: false,
                terminal_only: false,
                skill: false,
            });
        }
        for row in &mut rows {
            row.terminal_only = terminal.contains(row.name.as_str());
            row.skill = skills.contains(row.name.as_str()) || row.aliases.iter().any(|a| skills.contains(a.as_str()));
        }
        rows
    }

    /// `claudeSessionReport`: `None` when nothing is known or the report equals the last one emitted.
    pub fn report(&mut self, thread_id: &str, host_plugins: HostPlugins) -> Option<SlashCommandSessionReport> {
        if self.rows.is_none() && self.names.is_none() {
            return None;
        }
        let params = SlashCommandSessionReport {
            thread_id: thread_id.to_string(),
            engine_version: self.engine_version.clone(),
            commands: self.session_rows(),
            flags: self.skills.is_some(),
            plugins: self.plugins.clone(),
            host_plugins,
        };
        let signature = serde_json::to_string(&params).ok()?;
        if self.emitted.as_deref() == Some(signature.as_str()) {
            return None;
        }
        self.emitted = Some(signature);
        Some(params)
    }
}

// ---------- custom commands / skills from folders ----------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeCustomCommand {
    pub name: String,
    pub description: String,
    pub argument_hint: String,
    pub aliases: Vec<String>,
    pub kind: &'static str,
    pub source: String,
}

const MAX_ENTRIES: usize = 500;
const MAX_COMMAND_DEPTH: usize = 6;
const HEAD_BYTES: usize = 64 * 1024;

struct FrontMatter {
    values: Map<String, Value>,
    block: String,
    body: String,
}

fn read_head(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut buf = vec![0u8; HEAD_BYTES];
    let mut n = 0;
    while n < HEAD_BYTES {
        match file.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    Some(String::from_utf8_lossy(&buf[..n]).into_owned())
}

/// `/^﻿?---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/`: returns (block, length of the whole match in bytes).
fn match_front_matter(text: &str) -> Option<(&str, usize)> {
    let start = if text.starts_with('\u{FEFF}') { '\u{FEFF}'.len_utf8() } else { 0 };
    let rest = &text[start..];
    let after_open = rest.strip_prefix("---")?;
    let open_len = if after_open.starts_with("\r\n") {
        2
    } else if after_open.starts_with('\n') {
        1
    } else {
        return None;
    };
    let block_start = start + 3 + open_len;
    let bytes = text.as_bytes();
    let mut p = block_start;
    loop {
        if p > text.len() {
            return None;
        }
        if text.is_char_boundary(p) {
            let tail = &text[p..];
            let nl = if tail.starts_with("\r\n") {
                Some(2)
            } else if tail.starts_with('\n') {
                Some(1)
            } else {
                None
            };
            if let Some(nl) = nl {
                if text[p + nl..].starts_with("---") {
                    let after = p + nl + 3;
                    let end = if text[after..].starts_with("\r\n") {
                        Some(after + 2)
                    } else if text[after..].starts_with('\n') {
                        Some(after + 1)
                    } else if after == text.len() {
                        Some(after)
                    } else {
                        None
                    };
                    if let Some(end) = end {
                        return Some((&text[block_start..p], end));
                    }
                }
            }
        }
        if p >= bytes.len() {
            return None;
        }
        p += 1;
    }
}

fn read_front_matter(text: &str) -> FrontMatter {
    let Some((block, end)) = match_front_matter(text) else {
        return FrontMatter {
            values: Map::new(),
            block: String::new(),
            body: text.strip_prefix('\u{FEFF}').unwrap_or(text).to_string(),
        };
    };
    let values = match serde_yaml_ng::from_str::<Value>(block) {
        Ok(Value::Object(o)) => o,
        _ => Map::new(),
    };
    FrontMatter { values, block: block.to_string(), body: text[end..].to_string() }
}

fn unquoted(value: &str) -> String {
    let t = js_trim(value);
    let mut chars = t.chars();
    match (chars.next(), t.chars().next_back()) {
        (Some(q @ ('"' | '\'')), Some(last)) if last == q && utf16_len(t) >= 2 => {
            t[q.len_utf8()..t.len() - last.len_utf8()].to_string()
        }
        _ => t.to_string(),
    }
}

/// `^key[ \t]*:[ \t]*(.*)$` with the `m` flag: first line (split like JS line terminators) that matches.
fn raw_value(block: &str, key: &str) -> String {
    for line in block.split(['\n', '\r', '\u{2028}', '\u{2029}']) {
        let Some(rest) = line.strip_prefix(key) else { continue };
        let rest = rest.trim_start_matches([' ', '\t']);
        let Some(value) = rest.strip_prefix(':') else { continue };
        return unquoted(value.trim_start_matches([' ', '\t']));
    }
    String::new()
}

fn text_value(matter: &FrontMatter, key: &str) -> String {
    if let Some(Value::String(s)) = matter.values.get(key) {
        return js_trim(&collapse_space(s)).to_string();
    }
    let raw = raw_value(&matter.block, key);
    if raw == ">" || raw == "|" || raw.starts_with(">-") || raw.starts_with("|-") {
        String::new()
    } else {
        raw
    }
}

fn first_body_line(body: &str) -> String {
    for line in body.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let stripped = if line.starts_with('#') {
            js_trim_start(line.trim_start_matches('#'))
        } else {
            line
        };
        let text = js_trim(stripped);
        if !text.is_empty() {
            return text.to_string();
        }
    }
    String::new()
}

pub fn js_trim_start_pub(s: &str) -> &str {
    js_trim_start(s)
}

fn js_trim_start(s: &str) -> &str {
    s.trim_start_matches(is_js_space)
}

fn is_hidden_from_user(matter: &FrontMatter) -> bool {
    matter.values.get("user-invocable") == Some(&Value::Bool(false)) || raw_value(&matter.block, "user-invocable") == "false"
}

pub struct NameOrder(Option<CollatorBorrowed<'static>>);

impl NameOrder {
    pub fn new(locale: Option<&str>) -> Self {
        let prefs = locale
            .and_then(|tag| icu_locale_core::Locale::try_from_str(tag).ok())
            .map_or_else(CollatorPreferences::default, |locale| CollatorPreferences::from(&locale));
        Self(Collator::try_new(prefs, CollatorOptions::default()).ok())
    }

    pub fn compare(&self, left: &str, right: &str) -> Ordering {
        match &self.0 {
            Some(collator) => collator.compare(left, right),
            None => left.encode_utf16().cmp(right.encode_utf16()),
        }
    }
}

struct Entry {
    name: String,
    directory: bool,
}

fn list_folder(folder: &Path, order: &NameOrder) -> Vec<Entry> {
    let Ok(read) = fs::read_dir(folder) else { return Vec::new() };
    let mut entries: Vec<Entry> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let t = e.file_type().ok()?;
            Some(Entry { name, directory: t.is_dir() || t.is_symlink() })
        })
        .collect();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries.sort_by(|a, b| order.compare(&a.name, &b.name));
    entries
}

fn read_command_files(folder: &Path, source: &str, namespace: &[String], order: &NameOrder, found: &mut Vec<ClaudeCustomCommand>) {
    if namespace.len() > MAX_COMMAND_DEPTH {
        return;
    }
    for entry in list_folder(folder, order) {
        if found.len() >= MAX_ENTRIES {
            return;
        }
        let path = folder.join(&entry.name);
        if !entry.name.to_lowercase().ends_with(".md") {
            if entry.directory {
                let mut ns = namespace.to_vec();
                ns.push(entry.name.clone());
                read_command_files(&path, source, &ns, order, found);
            }
            continue;
        }
        let Some(text) = read_head(&path) else { continue };
        let matter = read_front_matter(&text);
        let mut parts = namespace.to_vec();
        parts.push(entry.name[..entry.name.len() - 3].to_string());
        let description = Some(text_value(&matter, "description")).filter(|d| !d.is_empty());
        found.push(ClaudeCustomCommand {
            name: parts.join(":"),
            description: description.unwrap_or_else(|| first_body_line(&matter.body)),
            argument_hint: raw_value(&matter.block, "argument-hint"),
            aliases: Vec::new(),
            kind: "command",
            source: source.to_string(),
        });
    }
}

fn read_skill_folders(folder: &Path, source: &str, order: &NameOrder, found: &mut Vec<ClaudeCustomCommand>) {
    for entry in list_folder(folder, order) {
        if found.len() >= MAX_ENTRIES {
            return;
        }
        if !entry.directory {
            continue;
        }
        let Some(text) = read_head(&folder.join(&entry.name).join("SKILL.md")) else { continue };
        let matter = read_front_matter(&text);
        if is_hidden_from_user(&matter) {
            continue;
        }
        let name = Some(text_value(&matter, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| entry.name.clone());
        let description = Some(text_value(&matter, "description")).filter(|d| !d.is_empty());
        found.push(ClaudeCustomCommand {
            description: description.unwrap_or_else(|| first_body_line(&matter.body)),
            argument_hint: raw_value(&matter.block, "argument-hint"),
            aliases: if name == entry.name { Vec::new() } else { vec![entry.name.clone()] },
            kind: "skill",
            source: source.to_string(),
            name,
        });
    }
}

pub fn read_claude_custom_commands(folder: &Path, source: &str) -> Vec<ClaudeCustomCommand> {
    read_custom_commands(folder, source, &NameOrder::new(None))
}

pub fn read_custom_commands(folder: &Path, source: &str, order: &NameOrder) -> Vec<ClaudeCustomCommand> {
    let mut found = Vec::new();
    read_skill_folders(&folder.join("skills"), source, order, &mut found);
    read_command_files(&folder.join("commands"), source, &[], order, &mut found);
    found
}

pub fn claude_custom_listing(cwd: &Path, config_dir: &Path, workspace_only: bool, user_setup: bool, plugins: bool, order: &NameOrder) -> Value {
    let mut custom = Vec::new();
    if !workspace_only || plugins {
        custom.extend(read_custom_commands(&cwd.join(".claude"), "project", order));
    }
    if user_setup || plugins {
        custom.extend(read_custom_commands(config_dir, "user", order));
    }
    json!({"custom": custom, "naming": {"projectPlugin": workspace_only, "userPlugin": !user_setup}})
}

// ---------- context categories ----------

fn count(v: Option<&Value>) -> Option<f64> {
    v?.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
}

pub(crate) fn num(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

/// `claudeContextCategories`: `None` for an unusable usage object.
pub fn claude_context_categories(usage: &Value) -> Option<Vec<Value>> {
    let u = usage.as_object()?;
    let total = count(u.get("totalTokens"))?;
    let rows = u.get("categories")?.as_array()?;
    let mut decoded = Vec::new();
    for row in rows {
        let r = row.as_object()?;
        let name = r.get("name")?.as_str()?;
        let tokens = count(r.get("tokens"))?;
        let deferred = match r.get("isDeferred") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return None,
        };
        decoded.push((name, tokens, deferred));
    }
    let breakdown = match u.get("messageBreakdown") {
        None => None,
        Some(b) => {
            let b = b.as_object()?;
            Some(count(b.get("toolCallTokens"))? + count(b.get("toolResultTokens"))?)
        }
    };
    let mut tokens: Vec<(&'static str, f64)> = Vec::new();
    fn set(tokens: &mut Vec<(&'static str, f64)>, k: &'static str, v: f64) {
        match tokens.iter_mut().find(|(n, _)| *n == k) {
            Some(e) => e.1 = v,
            None => tokens.push((k, v)),
        }
    }
    fn get(tokens: &[(&'static str, f64)], k: &str) -> Option<f64> {
        tokens.iter().find(|(n, _)| *n == k).map(|e| e.1)
    }
    for (name, t, deferred) in decoded {
        let category = match name {
            "System prompt" => "systemPrompt",
            "Memory files" => "memoryFiles",
            "System tools" | "MCP tools" => "tools",
            "Skills" | "Custom agents" => "skills",
            "Messages" => "messages",
            _ => continue,
        };
        if !deferred {
            let v = get(&tokens, category).unwrap_or(0.0) + t;
            set(&mut tokens, category, v);
        }
    }
    let excess = tokens.iter().map(|e| e.1).sum::<f64>() - total;
    let messages = get(&tokens, "messages").unwrap_or(0.0) - excess.max(0.0);
    if messages < 0.0 {
        return None;
    }
    if get(&tokens, "messages").is_some() {
        set(&mut tokens, "messages", messages);
    }
    let tool_results = messages.min(breakdown.unwrap_or(0.0));
    if tool_results > 0.0 {
        set(&mut tokens, "toolResults", tool_results);
        set(&mut tokens, "messages", messages - tool_results);
    }
    if excess < 0.0 {
        set(&mut tokens, "other", -excess);
    }
    Some(tokens.into_iter().filter(|e| e.1 > 0.0).map(|(c, v)| json!({"category": c, "tokens": num(v)})).collect())
}

// ---------- session list (folder reader) ----------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSessionSummary {
    pub session_id: String,
    pub title: String,
    pub first_prompt: Option<String>,
    pub updated_at: f64,
    pub created_at: Option<i64>,
    pub git_branch: Option<String>,
}

fn short_text(value: Option<&Value>) -> Option<String> {
    let Some(Value::String(s)) = value else { return None };
    let text = collapse_space(s);
    let text = js_trim(&text);
    if text.is_empty() {
        return None;
    }
    Some(if utf16_len(text) > LIMIT_SESSION_TITLE {
        format!("{}…", utf16_prefix(text, LIMIT_SESSION_TITLE - 1))
    } else {
        text.to_string()
    })
}

fn is_session_file(name: &str) -> Option<String> {
    let cut = name.len().checked_sub(6).filter(|&at| name.is_char_boundary(at))?;
    if !name[cut..].eq_ignore_ascii_case(".jsonl") {
        return None;
    }
    let id = &name[..cut];
    let groups: Vec<&str> = id.split('-').collect();
    let want = [8, 4, 4, 4, 12];
    (groups.len() == 5
        && groups.iter().zip(want).all(|(g, n)| g.len() == n && g.chars().all(|c| c.is_ascii_hexdigit())))
    .then(|| id.to_string())
}

fn read_edges(path: &Path, size: u64) -> Option<Vec<String>> {
    const EDGE: u64 = 64 * 1024;
    let mut file = fs::File::open(path).ok()?;
    let mut head = vec![0u8; size.min(EDGE) as usize];
    file.read_exact(&mut head).ok()?;
    let split = |b: &[u8]| String::from_utf8_lossy(b).split('\n').map(String::from).collect::<Vec<_>>();
    if size <= EDGE {
        return Some(split(&head));
    }
    let mut tail = vec![0u8; EDGE as usize];
    file.seek(SeekFrom::Start(size - EDGE)).ok()?;
    file.read_exact(&mut tail).ok()?;
    let mut lines = split(&head);
    lines.pop();
    lines.extend(split(&tail).into_iter().skip(1));
    Some(lines)
}

fn user_prompt(record: &Map<String, Value>) -> Option<String> {
    if record.get("type") != Some(&json!("user"))
        || record.get("isMeta") == Some(&Value::Bool(true))
        || record.get("isSidechain") == Some(&Value::Bool(true))
    {
        return None;
    }
    let content = record.get("message")?.as_object()?.get("content")?;
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().find_map(|p| {
            let p = p.as_object()?;
            (p.get("type") == Some(&json!("text"))).then(|| p.get("text")?.as_str().map(String::from))?
        })?,
        _ => return None,
    };
    let trimmed = js_trim_start(&text);
    if trimmed.starts_with('<') {
        return None; // also covers the local-command markers
    }
    short_text(Some(&Value::String(text)))
}

fn read_session_file(folder: &Path, name: &str) -> Option<ClaudeSessionSummary> {
    let session_id = is_session_file(name)?;
    let path = folder.join(name);
    let meta = fs::metadata(&path).ok()?;
    let (mut title, mut first_prompt, mut created_at, mut git_branch): (Option<String>, Option<String>, Option<i64>, Option<String>) =
        (None, None, None, None);
    for line in read_edges(&path, meta.len())? {
        let Ok(Value::Object(record)) = serde_json::from_str::<Value>(&line) else { continue };
        if record.get("isSidechain") == Some(&Value::Bool(true)) {
            return None;
        }
        match record.get("type").and_then(Value::as_str) {
            Some("custom-title") => {
                if let Some(t) = short_text(record.get("customTitle")) {
                    title = Some(t);
                }
            }
            Some("summary" | "ai-title") => {
                if title.is_none() {
                    let v = match record.get("summary") {
                        Some(Value::Null) | None => record.get("aiTitle"),
                        s => s,
                    };
                    title = short_text(v);
                }
            }
            _ => {}
        }
        if first_prompt.is_none() {
            first_prompt = user_prompt(&record);
        }
        if let Some(b) = short_text(record.get("gitBranch")) {
            git_branch = Some(b);
        }
        if created_at.is_none() {
            created_at = record.get("timestamp").and_then(Value::as_str).and_then(crate::sessions::parse_iso_ms);
        }
    }
    if title.is_none() && first_prompt.is_none() {
        return None;
    }
    let updated = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(ClaudeSessionSummary {
        session_id,
        title: title.or_else(|| first_prompt.clone()).unwrap_or_default(),
        first_prompt,
        updated_at: updated.as_secs() as f64 * 1e3 + f64::from(updated.subsec_nanos()) / 1e6,
        created_at,
        git_branch,
    })
}

fn session_folder_rows(config_dir: &Path, cwd: &Path) -> Vec<ClaudeSessionSummary> {
    let resolved = crate::lock::resolve(&cwd.to_string_lossy());
    let folder = config_dir.join("projects").join(crate::sessions::sanitize_path(&resolved));
    let Ok(read) = fs::read_dir(&folder) else { return Vec::new() };
    let mut names: Vec<String> = read.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    let mut sessions: Vec<ClaudeSessionSummary> = names.iter().filter_map(|n| read_session_file(&folder, n)).collect();
    sessions.sort_by(|a, b| b.updated_at.partial_cmp(&a.updated_at).unwrap_or(Ordering::Equal));
    sessions
}

pub fn read_session_folder(config_dir: &Path, cwd: &Path, limit: usize) -> Vec<ClaudeSessionSummary> {
    let mut sessions = session_folder_rows(config_dir, cwd);
    sessions.truncate(limit);
    sessions
}

pub struct SdkSessions {
    pub config_dir: String,
    pub place: crate::sessions::SessionPlace,
}

impl SdkSessions {
    pub fn new(config_dir: Option<&str>, home: &str, project_dir_name: Option<&str>) -> Self {
        let dir = match config_dir {
            Some(dir) => dir.to_string(),
            None => Path::new(home).join(".claude").to_string_lossy().into_owned(),
        };
        Self { config_dir: dir, place: crate::sessions::SessionPlace::new(config_dir, home, project_dir_name) }
    }

    pub fn from_env() -> Self {
        let config = std::env::var("CLAUDE_CONFIG_DIR").ok();
        let name = std::env::var("CLAUDE_CODE_PROJECT_DIR_NAME").ok();
        Self::new(config.as_deref(), &crate::sessions::home_dir(), name.as_deref())
    }
}

fn same_path(left: &str, right: &str) -> bool {
    let normal = |path: &str| {
        let resolved = crate::lock::resolve(path);
        if cfg!(windows) { resolved.to_lowercase() } else { resolved }
    };
    normal(left) == normal(right)
}

pub fn sdk_session_summary(info: &crate::sessions::SessionInfo) -> ClaudeSessionSummary {
    let text = |value: Option<&String>| short_text(value.map(|text| Value::String(text.clone())).as_ref());
    let first_prompt = text(info.first_prompt.as_ref());
    ClaudeSessionSummary {
        session_id: info.session_id.clone(),
        title: text(info.custom_title.as_ref()).or_else(|| text(Some(&info.summary))).or_else(|| first_prompt.clone()).unwrap_or_default(),
        first_prompt,
        updated_at: info.last_modified as f64,
        created_at: info.created_at,
        git_branch: text(info.git_branch.as_ref()),
    }
}

pub fn list_claude_sessions(cwd: &str, config_dir: &str, limit: f64, sdk: &SdkSessions) -> Vec<ClaudeSessionSummary> {
    if !same_path(config_dir, &sdk.config_dir) {
        let mut rows = session_folder_rows(Path::new(config_dir), Path::new(cwd));
        let end = if limit.is_nan() {
            0
        } else if limit < 0.0 {
            rows.len().saturating_sub((-limit).trunc().min(usize::MAX as f64) as usize)
        } else {
            limit.trunc().min(usize::MAX as f64) as usize
        };
        rows.truncate(end);
        return rows;
    }
    let cap = if limit > 0.0 { limit.ceil().min(usize::MAX as f64) as usize } else { 0 };
    crate::sessions::list_sessions(&sdk.place, cwd, cap, 0).iter().map(sdk_session_summary).collect()
}
