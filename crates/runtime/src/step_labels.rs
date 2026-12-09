//! `stepLabel` of `step-labels.ts`: the short status line ("Reading the file x…") for a thread item.
//! Inputs the TS code reads from the process: `home` (os.homedir) and the redaction (`redactText`, `crate::redaction`). Texts are the `status.agent.*` English source strings.
//! Replayed against 2,400 cases recorded from the real function (`tests/step_labels.rs`).
use crate::js_text::{js_regex, js_trim, utf16_len};
use crate::redaction::Redactor;
use fancy_regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

const QUOTE_LIMIT: usize = 48;
const PREFIX_WORDS: [&str; 9] = ["sudo", "time", "nice", "command", "exec", "env", "nohup", "timeout", "&"];
const SETUP_PROGRAMS: [&str; 8] = ["cd", "export", "set", "source", "set-location", "sl", "push-location", "pushd"];
const READ_PROGRAMS: [&str; 12] = ["cat", "head", "tail", "less", "more", "bat", "sed", "awk", "jq", "wc", "file", "stat"];
const LIST_PROGRAMS: [&str; 6] = ["ls", "find", "fd", "tree", "mdfind", "locate"];
const SEARCH_PROGRAMS: [&str; 5] = ["rg", "grep", "ag", "ack", "git-grep"];
const PROCESS_PROGRAMS: [&str; 9] = ["ps", "top", "htop", "lsof", "pgrep", "vm_stat", "iostat", "uptime", "pmset"];

pub struct Env<'a> {
    pub home: &'a str,
    /// Redaction of every quoted piece (`redactText` of the logging package, with the registered secrets of the process).
    pub redactor: &'a Redactor,
}

impl<'a> Env<'a> {
    pub fn new(home: &'a str, redactor: &'a Redactor) -> Env<'a> {
        Env { home, redactor }
    }
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| js_regex(pattern, true, false))
}

pub(crate) fn str_of<'v>(record: &'v Value, key: &str) -> Option<&'v str> {
    record.get(key).and_then(Value::as_str)
}

pub(crate) fn is_record(v: &Value) -> bool {
    v.is_object()
}

/// `status.agent.*` source texts with `{param}` filled in.
fn text(template: &str, params: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (name, value) in params {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

fn web_searching(query: &str) -> String {
    text("Searching the web for “{query}”…", &[("query", query)])
}
fn url_fetching(host: &str) -> String {
    text("Visiting {host}…", &[("host", host)])
}
fn file_reading(name: &str) -> String {
    text("Reading the file {name}…", &[("name", name)])
}
fn files_listing(path: &str) -> String {
    text("Looking through the folder {path}…", &[("path", path)])
}
fn text_searching(query: &str) -> String {
    text("Searching for “{query}”…", &[("query", query)])
}
fn command_running(program: &str) -> String {
    text("Running the {program} command…", &[("program", program)])
}
const FILES_LOOKING: &str = "Looking through files…";
const FILES_READING: &str = "Reading files…";

fn slice_units(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&units)
}

fn quote(value: &str, env: &Env) -> String {
    let redacted = env.redactor.redact_text(js_trim(value));
    if utf16_len(&redacted) > QUOTE_LIMIT { format!("{}…", slice_units(&redacted, QUOTE_LIMIT - 1)) } else { redacted }
}

/// `path.basename` (posix; on Windows also `\`).
fn basename(path: &str) -> &str {
    let is_sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    let trimmed = path.trim_end_matches(is_sep);
    trimmed.rsplit(is_sep).next().unwrap_or("")
}

/// `.replace(/^['"]|['"]$/gu, "")`: one leading and one trailing quote.
fn unquote(value: &str) -> &str {
    let is_q = |c: char| c == '\'' || c == '"';
    let mut s = value;
    if let Some(rest) = s.strip_prefix(is_q) {
        s = rest;
    }
    // the `$` alternative runs on the original string in JS: with a single quote char both alternatives hit the same char
    if value.chars().count() == 1 && value.starts_with(is_q) {
        return "";
    }
    if let Some(rest) = s.strip_suffix(is_q) {
        s = rest;
    }
    s
}

fn url_host(value: &str) -> Option<String> {
    let url = url::Url::parse(unquote(value)).ok()?;
    if url.scheme() == "http" || url.scheme() == "https" { url.host_str().map(str::to_string) } else { None }
}

fn file_name(path: &str, env: &Env) -> String {
    let base = basename(unquote(path));
    quote(if base.is_empty() { path } else { base }, env)
}

fn shown_path(path: &str, env: &Env) -> String {
    let clean = unquote(path);
    let shown = if clean == env.home {
        "~".to_string()
    } else if let Some(rest) = clean.strip_prefix(&format!("{}/", env.home)) {
        format!("~/{rest}")
    } else {
        clean.to_string()
    };
    quote(&shown, env)
}

fn truthy(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}

/// `bridgedToolName(item)`: the qualified name of the tool behind a `tool_call` bridge item.
pub fn bridged_tool_name(item: &Value) -> Option<String> {
    let tool = str_of(item, "tool").or_else(|| str_of(item, "name"))?;
    if tool != "tool_call" && tool != "mcp__codebot__tool_call" {
        return None;
    }
    let args = item.get("arguments").filter(|a| is_record(a))?;
    let name = str_of(args, "name").or_else(|| str_of(args, "tool"))?;
    Some(qualified_tool_name(name))
}

/// The query of a bridged `codebot.web_search` call.
fn web_search_query(item: &Value) -> Option<String> {
    if bridged_tool_name(item)? != "codebot.web_search" {
        return None;
    }
    let inner = item.get("arguments")?.get("arguments").filter(|a| is_record(a))?;
    str_of(inner, "query").map(str::to_string)
}

pub(crate) fn qualified_tool_name(name: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let trimmed = js_trim(name);
    match re(&RE, r"^(?:mcp__)?([A-Za-z0-9_-]+?)__([A-Za-z0-9_-]+)$").captures(trimmed).ok().flatten() {
        Some(c) => format!("{}.{}", &c[1], &c[2]),
        None => trimmed.to_string(),
    }
}

fn codex_action_label(item: &Value, env: &Env) -> Option<String> {
    if str_of(item, "type") != Some("commandExecution") {
        return None;
    }
    let action = item.get("commandActions")?.as_array()?.iter().find(|a| is_record(a))?;
    let path = str_of(action, "path");
    match action.get("type").and_then(Value::as_str) {
        Some("read") => {
            let name = str_of(action, "name").or(path);
            truthy(name).map(|n| file_name(n, env))?.pipe_some(|n| file_reading(&n))
        }
        Some("listFiles") => Some(match truthy(path) {
            Some(p) => files_listing(&shown_path(p, env)),
            None => FILES_LOOKING.to_string(),
        }),
        Some("search") => truthy(str_of(action, "query")).map(|q| text_searching(&quote(q, env))),
        _ => None,
    }
}

trait PipeSome {
    fn pipe_some<R>(self, f: impl FnOnce(String) -> R) -> Option<R>;
}
impl PipeSome for String {
    fn pipe_some<R>(self, f: impl FnOnce(String) -> R) -> Option<R> {
        Some(f(self))
    }
}

fn shell_command(item: &Value) -> Option<String> {
    if let Some(command) = truthy(str_of(item, "command")) {
        return Some(command.to_string());
    }
    if str_of(item, "toolKind") != Some("execute") {
        return None;
    }
    let input = item.get("arguments").filter(|a| is_record(a))?;
    // `input?.command ?? input?.cmd`: null counts as missing
    let value = match input.get("command") {
        Some(v) if !v.is_null() => Some(v),
        _ => input.get("cmd").filter(|v| !v.is_null()),
    }?;
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(list) if list.iter().all(Value::is_string) => Some(list.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        _ => None,
    }
}

/// The status line for a thread item, or `None`.
pub fn step_label(item: &Value, env: &Env) -> Option<String> {
    if let Some(label) = codex_action_label(item, env).filter(|l| !l.is_empty()) {
        return Some(label);
    }
    let kind = str_of(item, "type").unwrap_or("").to_lowercase();
    let name = str_of(item, "name").unwrap_or("").to_lowercase();
    let query = str_of(item, "query").or_else(|| str_of(item, "pattern"));
    if let Some(q) = truthy(query) {
        if kind == "websearch" || name == "websearch" {
            return Some(web_searching(&quote(q, env)));
        }
    }
    if let Some(searched) = web_search_query(item).filter(|s| !s.is_empty()) {
        return Some(web_searching(&quote(&searched, env)));
    }
    let host = truthy(str_of(item, "url")).and_then(url_host).filter(|h| !h.is_empty());
    if let Some(host) = host {
        return Some(url_fetching(&host));
    }
    if let Some(path) = truthy(str_of(item, "path")) {
        if name == "read" {
            return Some(file_reading(&file_name(path, env)));
        }
    }
    if let Some(q) = truthy(query) {
        if name == "grep" || name == "glob" {
            return Some(text_searching(&quote(q, env)));
        }
    }
    let command = shell_command(item).filter(|c| !c.is_empty())?;
    command_label(&command, env)
}

fn command_label(line: &str, env: &Env) -> Option<String> {
    static WRAPPER: OnceLock<Regex> = OnceLock::new();
    static SPLIT: OnceLock<Regex> = OnceLock::new();
    static WORDS: OnceLock<Regex> = OnceLock::new();
    static ASSIGN: OnceLock<Regex> = OnceLock::new();
    static VARIABLE: OnceLock<Regex> = OnceLock::new();
    let trimmed = js_trim(line);
    let command = re(&WRAPPER, r#"^(?:\S*/)?(?:ba|z|da)?sh\s+-l?c\s+['"]?"#).replace(trimmed, "").into_owned();
    // JS `split` with a regex: the pieces between matches
    let split = re(&SPLIT, r"&&|\|\||;|\n");
    let mut parts = Vec::new();
    let mut last = 0;
    for m in split.find_iter(&command).flatten() {
        parts.push(&command[last..m.start()]);
        last = m.end();
    }
    parts.push(&command[last..]);
    for part in parts {
        let first_pipe = part.split('|').next().unwrap_or("");
        let mut words: Vec<&str> = re(&WORDS, r#"(?:'[^']*'|"[^"]*"|\S)+"#).find_iter(first_pipe).flatten().map(|m| m.as_str()).collect();
        while let Some(w) = words.first() {
            if PREFIX_WORDS.contains(w) || re(&ASSIGN, r"^[A-Za-z_][A-Za-z0-9_]*=").is_match(w).unwrap_or(false) {
                words.remove(0);
            } else {
                break;
            }
        }
        let first = words.first().copied().unwrap_or("");
        if re(&VARIABLE, r"^\$[A-Za-z0-9_:]+(?:=|$)").is_match(first).unwrap_or(false) || first.starts_with('{') {
            continue;
        }
        let stripped: String = first.chars().filter(|c| *c != '\'' && *c != '"').collect();
        let program = basename(&stripped);
        if program.is_empty() || SETUP_PROGRAMS.contains(&program.to_lowercase().as_str()) {
            continue;
        }
        return Some(program_label(program, &words[1.min(words.len())..], env));
    }
    None
}

fn program_label(program: &str, args: &[&str], env: &Env) -> String {
    match program {
        "du" => return "Measuring folder sizes…".to_string(),
        "df" => return "Checking free disk space…".to_string(),
        _ => {}
    }
    if PROCESS_PROGRAMS.contains(&program) {
        return "Checking running processes…".to_string();
    }
    if SEARCH_PROGRAMS.contains(&program) {
        return "Searching the files…".to_string();
    }
    if LIST_PROGRAMS.contains(&program) {
        let path = args.iter().find(|a| !a.starts_with('-'));
        return match path {
            Some(p) if !p.is_empty() && program != "find" => files_listing(&shown_path(p, env)),
            _ => FILES_LOOKING.to_string(),
        };
    }
    if READ_PROGRAMS.contains(&program) {
        let path = args.iter().filter(|a| !a.starts_with('-') && a.contains(['.', '/'])).last();
        return match path {
            Some(p) if !p.is_empty() => file_reading(&file_name(p, env)),
            _ => FILES_READING.to_string(),
        };
    }
    if program == "git" {
        let sub = args.iter().find(|a| !a.starts_with('-'));
        return match sub {
            Some(s) if ["status", "log", "diff", "show", "blame", "branch"].contains(s) => "Checking the Git repository…".to_string(),
            _ => command_running("git"),
        };
    }
    if program == "curl" || program == "wget" {
        return match args.iter().find_map(|a| url_host(a)) {
            Some(host) => url_fetching(&host),
            None => command_running(program),
        };
    }
    command_running(&quote(program, env))
}

/// `runtime:stepLabels.stepLabel`: `{ item, home }` -> label or null, redacted with the service's registered secrets.
pub fn call(redactor: &Redactor, name: &str, p: &Value) -> Option<Result<Value, crate::service::ServiceError>> {
    if name != "stepLabel" {
        return None;
    }
    let env = Env::new(str_of(p, "home").unwrap_or(""), redactor);
    Some(Ok(step_label(p.get("item").unwrap_or(&Value::Null), &env).map_or(Value::Null, Value::String)))
}
