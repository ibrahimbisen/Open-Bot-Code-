//! Port of the item analysis of `src/backend/agent/thread-items.ts` (tool usage, code-bot/browser tool names, results,
//! progress text, activity) and of `trace-step-facts.ts`, over JSON thread items. The built-in tool catalog names and the
//! English texts come from `src/data/thread-items.json` (written by `tools/record-thread-items.ts`). The error
//! classifiers of the same TS file (`refusedSessionFailure`, `isMissingProviderSessionError`, ...) are not ported.

use crate::js_text::{js_regex, js_trim, utf16_len};
use crate::redaction::Redactor;
use crate::step_labels::{Env, bridged_tool_name, is_record, qualified_tool_name, step_label, str_of};
use fancy_regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::OnceLock;

const TRACE_TEXT_LIMIT: usize = 500;
const TRACE_TARGET_LIMIT: usize = 16;
const FAILURE_WINDOW: usize = TRACE_TEXT_LIMIT * 16;
const MESSAGE_RECIPIENTS: usize = 32;
const IDENTIFIER_LIMIT: usize = 128;
const COMPUTER_USE: &str = "computer_use";
const BROWSER_NAMESPACE: &str = "codebot_browser";

struct Data {
    catalog: Vec<Entry>,
    texts: HashMap<String, String>,
}

struct Entry {
    name: String,
    namespace: String,
    tool: String,
}

fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("data/thread-items.json")).expect("thread-items data");
        let s = |e: &Value, k: &str| e[k].as_str().unwrap_or("").to_string();
        Data {
            catalog: v["catalog"].as_array().map(|a| a.iter().map(|e| Entry { name: s(e, "name"), namespace: s(e, "namespace"), tool: s(e, "tool") }).collect()).unwrap_or_default(),
            texts: v["texts"].as_object().map(|o| o.iter().map(|(k, t)| (k.clone(), t.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default(),
        }
    })
}

fn text(key: &str) -> String {
    data().texts.get(key).cloned().unwrap_or_default()
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| js_regex(pattern, true, false))
}

fn get_string<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    str_of(v, key)
}

fn get_record<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|r| is_record(r)).filter(|_| is_record(v))
}

fn get_array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    if !is_record(v) {
        return &[];
    }
    v.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn truthy(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}

fn item_type(item: &Value) -> &str {
    get_string(item, "type").unwrap_or("")
}

/// `reasoningText`.
fn reasoning_text(item: &Value) -> String {
    let strings = |key: &str| get_array(item, key).iter().filter_map(Value::as_str).collect::<Vec<_>>();
    let summary = strings("summary");
    let parts = if summary.is_empty() { strings("content") } else { summary };
    parts.join("\n\n")
}

/// `toThreadItem`.
pub fn to_thread_item(value: &Value) -> Value {
    let kind = get_string(value, "type");
    if kind == Some("reasoning") {
        let mut o = Map::new();
        o.insert("type".into(), json!("agentMessage"));
        if let Some(id) = get_string(value, "id") {
            o.insert("id".into(), json!(id));
        }
        o.insert("phase".into(), json!("commentary"));
        o.insert("text".into(), json!(reasoning_text(value)));
        return Value::Object(o);
    }
    match kind {
        Some(k) if !k.is_empty() && is_record(value) => value.clone(),
        _ => Value::Null,
    }
}

fn codex_kind(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "commandExecution" => "command",
        "fileChange" => "file_change",
        "imageView" => "file_read",
        "webSearch" => "web_search",
        "imageGeneration" | "image_generation_call" => "image_generation",
        "videoGeneration" => "video_generation",
        "collabAgentToolCall" => "subagent",
        _ => return None,
    })
}

fn claude_kind(name: &str) -> Option<&'static str> {
    Some(match name {
        "Bash" | "BashOutput" | "KillShell" => "command",
        "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" => "file_read",
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => "file_change",
        "WebSearch" => "web_search",
        "WebFetch" => "web_fetch",
        "Task" | "Agent" => "subagent",
        _ => return None,
    })
}

fn acp_kind(kind: &str) -> &'static str {
    match kind {
        "execute" => "command",
        "read" | "search" => "file_read",
        "edit" | "delete" | "move" => "file_change",
        "fetch" => "web_fetch",
        _ => "other",
    }
}

fn find_entry(f: impl Fn(&Entry) -> bool) -> Option<&'static Entry> {
    data().catalog.iter().find(|e| f(e))
}

fn acp_bridged_tool(item: &Value) -> Option<&'static Entry> {
    static TITLE: OnceLock<Regex> = OnceLock::new();
    if item_type(item) != "toolCall" || get_string(item, "toolKind").is_none() {
        return None;
    }
    let args = get_record(item, "arguments");
    let null = Value::Null;
    let a = args.unwrap_or(&null);
    let server = truthy(get_string(a, "ServerName"));
    let tool = truthy(get_string(a, "ToolName"));
    let title = re(&TITLE, r"^Run mcp_(.+?)\??$").captures(get_string(item, "name").unwrap_or("")).ok().flatten().and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
    let named = match (server, tool) {
        (Some(s), Some(t)) => Some(format!("{s}_{t}")),
        _ => title,
    }
    .filter(|n| !n.is_empty())?;
    if named == "codebot_tool_call" {
        let input = if server.is_some() && tool.is_some() { get_record(a, "Arguments") } else { args };
        let input = input.unwrap_or(&null);
        let called = truthy(get_string(input, "name").or_else(|| get_string(input, "tool")))?;
        let qualified = qualified_tool_name(called);
        return find_entry(|e| e.name == qualified);
    }
    match (server, tool) {
        (Some(s), Some(t)) => find_entry(|e| e.namespace == s && e.tool == t),
        _ => find_entry(|e| format!("{}_{}", e.namespace, e.tool) == named),
    }
}

/// `bridgedToolName(item)` when it is a non-empty name (a JS truthy test).
fn bridged_name(item: &Value) -> Option<String> {
    bridged_tool_name(item).filter(|n| !n.is_empty())
}

fn bridged_tool(item: &Value) -> Option<&'static Entry> {
    match bridged_name(item) {
        Some(name) => find_entry(|e| e.name == name),
        None => acp_bridged_tool(item),
    }
}

/// `toolUsage`: `{ kind, server?, tool?, failed }` or null.
pub fn tool_usage(item: &Value) -> Value {
    static MCP: OnceLock<Regex> = OnceLock::new();
    let status = get_string(item, "status");
    let failed = matches!(status, Some("failed" | "declined"));
    let usage = |kind: &str, server: Option<&str>, tool: Option<&str>| {
        let mut o = Map::new();
        o.insert("kind".into(), json!(kind));
        if let Some(s) = server {
            o.insert("server".into(), json!(s));
        }
        if let Some(t) = tool {
            o.insert("tool".into(), json!(t));
        }
        o.insert("failed".into(), json!(failed));
        Value::Object(o)
    };
    if let Some(b) = bridged_tool(item) {
        return usage("mcp", Some(&b.namespace), Some(&b.tool));
    }
    let kind = item_type(item);
    if let Some(k) = codex_kind(kind) {
        return usage(k, None, None);
    }
    if kind == "mcpToolCall" {
        return usage("mcp", truthy(get_string(item, "server")), truthy(get_string(item, "tool")));
    }
    if kind == "dynamicToolCall" {
        return match truthy(get_string(item, "namespace")) {
            Some(ns) => usage("mcp", Some(ns), truthy(get_string(item, "tool"))),
            None => usage("other", None, None),
        };
    }
    if kind != "toolCall" {
        return Value::Null;
    }
    if let Some(k) = get_string(item, "toolKind") {
        return usage(acp_kind(k), None, None);
    }
    let name = get_string(item, "name").unwrap_or("");
    if let Some(k) = claude_kind(name) {
        return usage(k, None, None);
    }
    let caps = re(&MCP, r"^mcp__(.+?)__(.+)$").captures(name).ok().flatten();
    let (Some(server), Some(tool)) = (caps.as_ref().and_then(|c| c.get(1)).map(|m| m.as_str()), caps.as_ref().and_then(|c| c.get(2)).map(|m| m.as_str())) else {
        return usage("other", None, None);
    };
    if server.is_empty() || tool.is_empty() {
        return usage("other", None, None);
    }
    if tool.contains("__") {
        return usage("mcp", None, None);
    }
    usage("mcp", Some(server), Some(tool))
}

fn usage_kind(item: &Value) -> String {
    tool_usage(item).get("kind").and_then(Value::as_str).unwrap_or("other").to_string()
}

pub fn code_bot_tool(item: &Value) -> Option<String> {
    static CALL: OnceLock<Regex> = OnceLock::new();
    if let Some(b) = bridged_name(item) {
        return b.strip_prefix("codebot.").map(str::to_string);
    }
    if let Some(acp) = acp_bridged_tool(item) {
        return (acp.namespace == "codebot").then(|| acp.tool.clone());
    }
    let kind = item_type(item);
    if kind == "toolCall" {
        let name = get_string(item, "name").unwrap_or("");
        return re(&CALL, r"^mcp__codebot__(.+)$").captures(name).ok().flatten().and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
    }
    if kind == "mcpToolCall" && get_string(item, "server") != Some("codebot") {
        return None;
    }
    if kind == "dynamicToolCall" || kind == "mcpToolCall" { get_string(item, "tool").map(str::to_string) } else { None }
}

fn browser_tool(item: &Value) -> Option<String> {
    static CALL: OnceLock<Regex> = OnceLock::new();
    if let Some(b) = bridged_tool(item) {
        return (b.namespace == BROWSER_NAMESPACE).then(|| b.tool.clone());
    }
    let kind = item_type(item);
    if kind == "toolCall" {
        let name = get_string(item, "name").unwrap_or("");
        return re(&CALL, r"^mcp__codebot_browser__(.+)$").captures(name).ok().flatten().and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
    }
    if kind != "dynamicToolCall" || get_string(item, "namespace") != Some(BROWSER_NAMESPACE) {
        return None;
    }
    get_string(item, "tool").map(str::to_string)
}

fn browser_progress_text(tool: &str) -> String {
    text(match tool {
        "open" | "navigate" => "status.agent.browserOpening",
        "snapshot" | "screenshot" | "status" | "list_tabs" | "wait_for" => "status.agent.browserReading",
        "click" => "status.agent.browserClicking",
        "type" | "fill_fields" | "press" => "status.agent.browserTyping",
        _ => "status.agent.browserActing",
    })
}

fn message_recipients(item: &Value) -> Vec<String> {
    let null = Value::Null;
    let mut value: Value = if bridged_name(item).is_some() {
        get_record(item, "arguments").and_then(|a| a.get("arguments")).cloned().unwrap_or(null.clone())
    } else {
        item.get("arguments").cloned().unwrap_or(null.clone())
    };
    if let Some(raw) = value.as_str() {
        match serde_json::from_str::<Value>(raw) {
            Ok(parsed) => value = parsed,
            Err(_) => return vec![],
        }
    }
    get_array(&value, "recipientAgentIds")
        .iter()
        .filter_map(Value::as_str)
        .filter(|id| !id.is_empty() && utf16_len(id) <= IDENTIFIER_LIMIT)
        .take(MESSAGE_RECIPIENTS)
        .map(str::to_string)
        .collect()
}

/// `toolTraceDetail`.
pub fn tool_trace_detail(item: &Value) -> Value {
    let recipients = if code_bot_tool(item).as_deref() == Some("send_message") { message_recipients(item) } else { vec![] };
    json!({
        "command": get_string(item, "command"),
        "recipientAgentIds": if recipients.is_empty() { Value::Null } else { json!(recipients) },
    })
}

pub fn tool_failed(item: &Value) -> bool {
    matches!(get_string(item, "status"), Some("failed" | "declined")) || item.get("exitCode").and_then(Value::as_f64).is_some_and(|c| c != 0.0)
}

const RESULT_TEXT_KEYS: [&str; 9] = ["error", "aggregatedOutput", "stderr", "message", "output", "text", "content", "contentItems", "result"];

fn result_text(value: &Value, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    match value {
        Value::String(s) => Some(js_trim(s).to_string()).filter(|t| !t.is_empty()),
        Value::Array(a) => {
            let parts: Vec<String> = a.iter().filter_map(|e| result_text(e, depth + 1)).collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        Value::Object(o) => RESULT_TEXT_KEYS.iter().find_map(|k| o.get(*k).and_then(|v| result_text(v, depth + 1))),
        _ => None,
    }
}

fn is_shell_command(item: &Value) -> bool {
    let tool = if item_type(item) == "dynamicToolCall" && truthy(get_string(item, "namespace")).is_none() { get_string(item, "tool") } else { None };
    usage_kind(item) == "command" || matches!(tool, Some("bash" | "powershell"))
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn bounded_result_text(item: &Value, redactor: &Redactor) -> Option<String> {
    let raw = result_text(item, 0)?;
    let tail = is_shell_command(item);
    let all = units(&raw);
    let window = if all.len() <= FAILURE_WINDOW {
        raw.clone()
    } else if tail {
        String::from_utf16_lossy(&all[all.len() - FAILURE_WINDOW..])
    } else {
        String::from_utf16_lossy(&all[..FAILURE_WINDOW])
    };
    let redacted = redactor.redact_text(&window);
    let trimmed = js_trim(&redacted);
    let u = units(trimmed);
    if u.len() <= TRACE_TEXT_LIMIT {
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    if tail {
        let mut rest = &u[u.len() - (TRACE_TEXT_LIMIT - 1)..];
        if rest.first().is_some_and(|c| (0xDC00..=0xDFFF).contains(c)) {
            rest = &rest[1..];
        }
        Some(format!("…{}", String::from_utf16_lossy(rest)))
    } else {
        let mut rest = &u[..TRACE_TEXT_LIMIT - 1];
        if rest.last().is_some_and(|c| (0xD800..=0xDBFF).contains(c)) {
            rest = &rest[..rest.len() - 1];
        }
        Some(format!("{}…", String::from_utf16_lossy(rest)))
    }
}

pub fn tool_failure_text(item: &Value, redactor: &Redactor) -> Option<String> {
    if get_string(item, "status") == Some("failed") { bounded_result_text(item, redactor) } else { None }
}

pub fn tool_result_text(item: &Value, redactor: &Redactor) -> Option<String> {
    if tool_failed(item) { None } else { bounded_result_text(item, redactor) }
}

pub fn tool_call_name(item: &Value) -> Option<String> {
    if let Some(b) = bridged_name(item) {
        return Some(b);
    }
    let usage = tool_usage(item);
    if let (Some(s), Some(t)) = (truthy(usage.get("server").and_then(Value::as_str)), truthy(usage.get("tool").and_then(Value::as_str))) {
        return Some(format!("{s}.{t}"));
    }
    get_string(item, "tool").or_else(|| get_string(item, "name")).map(str::to_string)
}

pub fn is_tool_item(item: &Value) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    re(&RE, r"(tool.*call|commandexecution|filechange|websearch|computeraction)").is_match(&item_type(item).to_lowercase()).unwrap_or(false)
}

pub fn tool_progress_text(item: &Value, completed: bool, env: &Env) -> Option<String> {
    static R_WEB: OnceLock<Regex> = OnceLock::new();
    static R_READ: OnceLock<Regex> = OnceLock::new();
    static R_TEST: OnceLock<Regex> = OnceLock::new();
    static R_WRITE: OnceLock<Regex> = OnceLock::new();
    static R_AGENT: OnceLock<Regex> = OnceLock::new();
    if !is_tool_item(item) {
        return None;
    }
    let reviewing = || text("status.agent.toolResultReviewing");
    if completed && get_string(item, "status") == Some("failed") {
        return Some(text("status.agent.toolStepFailed"));
    }
    let bridged_entry = bridged_tool(item).map(|e| e.name.clone());
    let descriptor = [Some(item_type(item).to_string()), get_string(item, "name").map(str::to_string), get_string(item, "title").map(str::to_string), get_string(item, "tool").map(str::to_string), bridged_entry]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if get_string(item, "server") == Some(COMPUTER_USE) || descriptor.contains(COMPUTER_USE) {
        return Some(text(if completed { "status.computerUse.progressDeciding" } else { "status.computerUse.progressActing" }));
    }
    let code_bot = code_bot_tool(item);
    let cb = code_bot.as_deref();
    let pick = |done: Option<String>, running: &str| if completed { done } else { Some(text(running)) };
    match cb {
        Some("search_memories" | "list_memories") => return pick(None, "status.agent.memoriesSearching"),
        Some("history_search" | "history_read") => return pick(None, "status.agent.chatsSearching"),
        Some("remember" | "forget_memory" | "set_memory_inclusion") => return pick(Some(reviewing()), "status.agent.memoriesUpdating"),
        Some("set_backdrop") => return pick(Some(reviewing()), "status.agent.backdropSetting"),
        Some("read_local_skill") => return pick(Some(reviewing()), "status.agent.skillReading"),
        Some("send_feedback") => return pick(Some(reviewing()), "status.agent.feedbackSending"),
        Some("withdraw_feedback") => return pick(Some(reviewing()), "status.agent.feedbackWithdrawing"),
        _ => {}
    }
    let skill = if get_string(item, "name") == Some("Skill") { truthy(get_string(item, "skill")) } else { None };
    if let Some(skill) = skill {
        return Some(if completed { reviewing() } else { text("status.agent.skillUsing").replace("{name}", skill) });
    }
    if descriptor.contains("capture_screen") {
        return Some(text(if completed { "status.agent.screenCaptureReviewing" } else { "status.agent.screenCaptureProgress" }));
    }
    if let Some(b) = browser_tool(item) {
        return Some(if completed { text("status.agent.browserReviewing") } else { browser_progress_text(&b) });
    }
    if !completed {
        if let Some(d) = get_string(item, "description").map(js_trim).filter(|d| !d.is_empty()) {
            return Some(env.redactor.redact_text(d));
        }
        if let Some(label) = step_label(item, env).filter(|l| !l.is_empty()) {
            return Some(label);
        }
    }
    let m = |cell: &'static OnceLock<Regex>, p: &str| re(cell, p).is_match(&descriptor).unwrap_or(false);
    if m(&R_WEB, r"(search|browser|fetch|navigate|open_url|web)") {
        return Some(text(if completed { "status.agent.sourcesReviewing" } else { "status.agent.sourcesSearching" }));
    }
    if m(&R_READ, r"(read|find|list|get|inspect|snapshot)") {
        return Some(text(if completed { "status.agent.informationReviewing" } else { "status.agent.informationGathering" }));
    }
    if m(&R_TEST, r"(test|check|lint|build|verify)") {
        return Some(text(if completed { "status.agent.workReviewing" } else { "status.agent.workChecking" }));
    }
    if m(&R_WRITE, r"(write|edit|patch|create|update|delete|move|filechange)") {
        return Some(text(if completed { "status.agent.changesReviewing" } else { "status.agent.changesMaking" }));
    }
    if m(&R_AGENT, r"(agent|delegate|message|send)") {
        return Some(text(if completed { "status.agent.agentResponseReviewing" } else { "status.agent.agentCoordinating" }));
    }
    if !completed && is_shell_command(item) {
        return Some(text("status.agent.commandRunningUnnamed"));
    }
    Some(if completed { reviewing() } else { text("status.agent.toolStepWorking") })
}

pub fn tool_activity(item: &Value, completed: bool) -> Option<&'static str> {
    if !is_tool_item(item) {
        return None;
    }
    if completed {
        return Some("reviewing");
    }
    if browser_tool(item).is_some() {
        return Some("browsing");
    }
    let cb = code_bot_tool(item);
    match cb.as_deref() {
        Some("send_message") => return Some("delegating"),
        Some("web_search") => return Some("searching"),
        Some("search_memories" | "list_memories" | "read_local_skill" | "history_search" | "history_read") => return Some("reading"),
        _ => {}
    }
    Some(match usage_kind(item).as_str() {
        "command" => "running",
        "file_change" | "image_generation" | "video_generation" => "editing",
        "file_read" => "reading",
        "web_search" => "searching",
        "web_fetch" => "browsing",
        "subagent" => "delegating",
        _ => "working",
    })
}

// ---- trace-step-facts.ts ----

fn tool_name_lower(item: &Value) -> String {
    get_string(item, "tool").or_else(|| get_string(item, "name")).unwrap_or("").to_lowercase()
}

struct Action {
    kind: String,
    path: Option<String>,
    query: Option<String>,
}

fn command_action(item: &Value) -> Option<Action> {
    if item_type(item) != "commandExecution" {
        return None;
    }
    let action = get_array(item, "commandActions").iter().find(|a| is_record(a))?;
    let kind = truthy(get_string(action, "type"))?;
    Some(Action {
        kind: kind.to_string(),
        path: get_string(action, "path").or_else(|| get_string(action, "name")).map(str::to_string),
        query: get_string(action, "query").map(str::to_string),
    })
}

fn url_host(value: Option<&str>) -> Option<String> {
    let value = truthy(value)?;
    let url = url::Url::parse(value).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.host_str().unwrap_or("").to_string())
}

fn search_query(item: &Value) -> Option<String> {
    if let Some(direct) = truthy(get_string(item, "query").or_else(|| get_string(item, "pattern"))) {
        return Some(direct.to_string());
    }
    let args = get_record(item, "arguments");
    let bridged = if bridged_name(item).is_some() { args.and_then(|a| get_record(a, "arguments")) } else { args };
    let b = bridged?;
    get_string(b, "query").or_else(|| get_string(b, "pattern")).map(str::to_string)
}

fn changed_paths(item: &Value) -> Vec<String> {
    get_array(item, "changes").iter().filter_map(|c| truthy(get_string(c, "path")).map(str::to_string)).collect()
}

fn activity_of(item: &Value) -> &'static str {
    let base = tool_activity(item, false);
    if let Some(b @ ("browsing" | "delegating")) = base {
        return b;
    }
    let provider_built_in = item_type(item) == "dynamicToolCall" && truthy(get_string(item, "namespace")).is_none() && bridged_tool_name(item).is_none();
    let code_bot = if provider_built_in { None } else { code_bot_tool(item) };
    if let Some(cb) = code_bot {
        return if cb == "web_search" { "searching" } else { "working" };
    }
    let kind = usage_kind(item);
    if kind == "mcp" {
        return "working";
    }
    match command_action(item).as_ref().map(|a| a.kind.as_str()) {
        Some("read") => return "reading",
        Some("search" | "listFiles") => return "searching",
        _ => {}
    }
    let name = tool_name_lower(item);
    if get_string(item, "toolKind") == Some("search") || matches!(name.as_str(), "grep" | "glob" | "find" | "ls" | "search" | "list") {
        return "searching";
    }
    if kind == "file_change" || matches!(name.as_str(), "edit" | "multiedit" | "write" | "notebookedit" | "patch" | "apply_patch") {
        return "editing";
    }
    if kind == "file_read" || matches!(name.as_str(), "read" | "notebookread" | "view") {
        return "reading";
    }
    if kind == "command" || matches!(name.as_str(), "bash" | "powershell" | "shell") {
        return "running";
    }
    match kind.as_str() {
        "web_search" => "searching",
        "web_fetch" => "browsing",
        "subagent" => "delegating",
        _ => "working",
    }
}

fn targets_of(item: &Value, activity: &str, file_paths: &[Value]) -> Vec<String> {
    let action = command_action(item);
    let strings = || file_paths.iter().filter_map(Value::as_str).map(str::to_string);
    match activity {
        "editing" => strings().chain(changed_paths(item)).collect(),
        "reading" => {
            let path = action.as_ref().and_then(|a| a.path.clone()).or_else(|| get_string(item, "path").map(str::to_string));
            strings().chain(path.filter(|p| !p.is_empty())).collect()
        }
        "searching" => {
            let query = action.as_ref().and_then(|a| a.query.clone()).or_else(|| search_query(item)).or_else(|| action.as_ref().and_then(|a| a.path.clone()));
            query.filter(|q| !q.is_empty()).into_iter().collect()
        }
        "browsing" => {
            let direct = get_string(item, "url").map(str::to_string);
            let url = direct.or_else(|| get_record(item, "arguments").and_then(|a| get_string(a, "url")).map(str::to_string));
            url_host(url.as_deref()).into_iter().collect()
        }
        _ => vec![],
    }
}

pub fn merge_trace_targets(known: &[String], added: &[String], redactor: &Redactor) -> Vec<String> {
    let mut merged: Vec<String> = known.to_vec();
    for target in added {
        if merged.len() >= TRACE_TARGET_LIMIT {
            break;
        }
        let redacted = redactor.redact_text(js_trim(target));
        let u = units(&redacted);
        let clean = if u.len() > TRACE_TEXT_LIMIT { String::from_utf16_lossy(&u[..TRACE_TEXT_LIMIT]) } else { redacted };
        if !clean.is_empty() && !merged.contains(&clean) {
            merged.push(clean);
        }
    }
    merged
}

pub fn trace_step_facts(item: &Value, file_paths: &[Value], redactor: &Redactor) -> Value {
    let activity = activity_of(item);
    json!({ "activity": activity, "targets": merge_trace_targets(&[], &targets_of(item, activity, file_paths), redactor) })
}

fn strings_of(p: &Value, key: &str) -> Vec<String> {
    p.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// `runtime:threadItems.*`.
pub fn call(redactor: &Redactor, name: &str, p: &Value) -> Option<Result<Value, crate::service::ServiceError>> {
    let null = Value::Null;
    let item = p.get("item").unwrap_or(&null);
    let completed = p.get("completed").and_then(Value::as_bool) == Some(true);
    let env = Env::new(get_string(p, "home").unwrap_or(""), redactor);
    let opt = |s: Option<String>| s.map_or(Value::Null, Value::String);
    Some(Ok(match name {
        "toThreadItem" => to_thread_item(p.get("value").unwrap_or(&null)),
        "toolUsage" => tool_usage(item),
        "codeBotTool" => opt(code_bot_tool(item)),
        "toolTraceDetail" => tool_trace_detail(item),
        "toolFailed" => json!(tool_failed(item)),
        "toolFailureText" => opt(tool_failure_text(item, redactor)),
        "toolResultText" => opt(tool_result_text(item, redactor)),
        "toolCallName" => opt(tool_call_name(item)),
        "isToolItem" => json!(is_tool_item(item)),
        "toolProgressText" => opt(tool_progress_text(item, completed, &env)),
        "toolActivity" => tool_activity(item, completed).map_or(Value::Null, |a| json!(a)),
        "traceStepFacts" => trace_step_facts(item, p.get("filePaths").and_then(Value::as_array).map_or(&[], Vec::as_slice), redactor),
        "mergeTraceTargets" => json!(merge_trace_targets(&strings_of(p, "known"), &strings_of(p, "added"), redactor)),
        _ => return None,
    }))
}
