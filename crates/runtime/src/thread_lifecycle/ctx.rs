//! Shared helpers of the thread lifecycle port: dependency calls (Effect failures and defects), error values, the
//! client of a call, file paths and JSON in JavaScript property order.
//!
//! Failures and defects. TS separates an Effect failure (a dependency that answers an Effect, `threadIo`, `threadStep`)
//! from a defect (a synchronous dependency that throws in the body of an `Effect.fn`). `Effect.result`, `Effect.catch` and
//! `Effect.orElseSucceed` see only failures; a defect goes up to the caller unchanged. Here both are
//! [`TurnError::Port`] with the error JSON; a defect has `"defect": true` in it ([`sync`], [`throw`]). `threadStep` and
//! `Effect.catchDefect` turn a defect into a failure ([`as_failure`]).
use crate::turn_lifecycle::{PortError, TurnError, TurnPorts};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub type Res<T> = Result<T, TurnError>;

/// A dependency that answers an Effect, or the file system through `threadIo`: its failure is an Effect failure.
pub fn effect(ports: &mut dyn TurnPorts, name: &str, args: &[Value]) -> Res<Value> {
    ports.call(name, args).map_err(|PortError(text)| TurnError::Port(text))
}

/// A synchronous dependency called in the body of an `Effect.fn` (or of a plain method): a throw is a defect.
pub fn sync(ports: &mut dyn TurnPorts, name: &str, args: &[Value]) -> Res<Value> {
    ports.call(name, args).map_err(|PortError(text)| defect_of(&text))
}

/// The error JSON of a port failure text (`{kind, message, ...}`); a plain text is an `Error` with that message.
pub fn error_json(text: &str) -> Value {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) if map.get("kind").is_some_and(Value::is_string) => Value::Object(map),
        _ => json!({ "kind": "Error", "message": text }),
    }
}

fn defect_of(text: &str) -> TurnError {
    let mut error = error_json(text);
    error["defect"] = Value::Bool(true);
    TurnError::Port(error.to_string())
}

/// `throw new Error(message)` in the body of an `Effect.fn`: a defect.
pub fn throw(message: &str) -> TurnError {
    TurnError::Port(json!({ "kind": "Error", "message": message, "defect": true }).to_string())
}

/// `Effect.fail(new ErrorClass(...))` of an error made here: `{kind, message, extra...}`.
pub fn failure(kind: &str, message: &str, extra: &[(&str, Value)]) -> TurnError {
    let mut error = Map::new();
    error.insert("kind".into(), json!(kind));
    error.insert("message".into(), json!(message));
    for (key, value) in extra {
        error.insert((*key).to_string(), value.clone());
    }
    TurnError::Port(Value::Object(error).to_string())
}

/// The text of an error as a port answers it: the error JSON, with the defect mark.
pub fn error_text(e: &TurnError) -> String {
    match e {
        TurnError::Port(text) => text.clone(),
        TurnError::Unsupported(reason) => json!({ "kind": "Error", "message": reason, "defect": true }).to_string(),
    }
}

pub fn is_defect(e: &TurnError) -> bool {
    match e {
        TurnError::Port(text) => error_json(text).get("defect") == Some(&Value::Bool(true)),
        TurnError::Unsupported(_) => true,
    }
}

/// `threadStep` / `Effect.catchDefect`: a defect becomes a failure with the same error.
pub fn as_failure(e: TurnError) -> TurnError {
    match e {
        TurnError::Port(text) => {
            let mut error = error_json(&text);
            match error.as_object_mut().and_then(|o| o.shift_remove("defect")) {
                Some(_) => TurnError::Port(error.to_string()),
                None => TurnError::Port(text),
            }
        }
        other => other,
    }
}

/// The error of a failure (the `cause` the TS code reads), without the defect mark.
pub fn error_of(e: &TurnError) -> Value {
    match e {
        TurnError::Port(text) => {
            let mut error = error_json(text);
            if let Some(o) = error.as_object_mut() {
                o.shift_remove("defect");
            }
            error
        }
        TurnError::Unsupported(reason) => json!({ "kind": "Error", "message": reason }),
    }
}

/// The JSON of an `Error` given to a hook (`logReleaseFailure(provider, error)`): `{"$error": message}`.
pub fn hook_error(error: &Value) -> Value {
    json!({ "$error": error.get("message").and_then(Value::as_str).unwrap_or("") })
}

/// `missingSessionFile(error)`: a file-system error with code `ENOENT`.
pub fn missing_file(e: &TurnError) -> bool {
    error_of(e).get("code").and_then(Value::as_str) == Some("ENOENT")
}

/// `isProviderTimeout(error)`: `CodexCliError` with code `timeout`, `TimeoutError` or `RequestTimeoutError`.
pub fn is_provider_timeout(error: &Value) -> bool {
    match error.get("kind").and_then(Value::as_str) {
        Some("CodexCliError") => error.get("code").and_then(Value::as_str) == Some("timeout"),
        Some("TimeoutError" | "RequestTimeoutError") => true,
        _ => false,
    }
}

// ---------------------------------------------------------------- clients

/// The `AgentClient` of a call: its id (TS compares clients with `===`) and the members the lifecycle reads. JSON
/// `{"$client": id, "provider", "turnContext", "methods"}`; `methods` lists the optional members it has
/// (`releaseThread`, `nameThread`, `holdsBackgroundWork`, `mcpToolsFixedAtStart`, `archiveThread`, `newestTurnId`,
/// `catalogAsMcpTools`, `sessionMcpServerName`, `readHistory`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub id: String,
    pub provider: String,
    pub turn_context: bool,
    pub methods: Vec<String>,
}

impl Client {
    pub fn from_json(value: &Value) -> Option<Client> {
        let id = value.get("$client")?.as_str()?.to_string();
        Some(Client {
            id,
            provider: value.get("provider").and_then(Value::as_str).unwrap_or("").to_string(),
            turn_context: value.get("turnContext").and_then(Value::as_bool) == Some(true),
            methods: value
                .get("methods")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default(),
        })
    }

    pub fn to_json(&self) -> Value {
        json!({ "$client": self.id, "provider": self.provider, "turnContext": self.turn_context, "methods": self.methods })
    }

    /// The client as a port argument.
    pub fn arg(&self) -> Value {
        json!({ "$client": self.id })
    }

    pub fn has(&self, method: &str) -> bool {
        self.methods.iter().any(|m| m == method)
    }

    pub fn is(&self, other: Option<&Client>) -> bool {
        other.is_some_and(|c| c.id == self.id)
    }
}

/// The id of a client in a port answer or a parameter: `{"$client": id, ...}`, `{"id": id}` or a bare id.
pub fn client_id_of(value: &Value) -> Option<&str> {
    match value {
        Value::String(id) => Some(id.as_str()),
        Value::Object(o) => o.get("$client").or_else(|| o.get("id")).and_then(Value::as_str),
        _ => None,
    }
}

/// `answer === client`: TS compares clients by identity, here by id.
pub fn same_client(answer: &Value, client: &Client) -> bool {
    client_id_of(answer) == Some(client.id.as_str())
}

/// A client in a port answer or a parameter; `None` for `undefined` / `null`. A full client JSON is read as it is; a
/// reference without `provider` (a bare id, `{"$client": id}`) is described by the host port `clients.describe [id]`,
/// which answers the full JSON. That port is not a TS call: the recordings send full clients.
pub fn resolve_client(ports: &mut dyn TurnPorts, value: &Value) -> Res<Option<Client>> {
    if value.is_null() {
        return Ok(None);
    }
    if value.get("provider").is_some()
        && let Some(client) = Client::from_json(value)
    {
        return Ok(Some(client));
    }
    let Some(id) = client_id_of(value) else { return Ok(None) };
    let described = sync(ports, "clients.describe", &[json!(id)])?;
    Ok(Client::from_json(&described))
}

// ---------------------------------------------------------------- values

pub fn gs<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// The elements of a JSON array (none for another value).
pub fn arr(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// An element of `Array.prototype.join` / `toString`: `undefined` and `null` are empty, the rest as `String(value)`.
pub fn join_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        other => text_of(other),
    }
}

/// `${value}` of a JSON value in a template string.
pub fn text_of(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => "null".into(),
        Some(other) => other.to_string(),
    }
}

/// JS truthiness of a JSON value (`undefined` = `None`).
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `isDynamicRecord(value)`: an object, not an array.
pub fn is_record(v: &Value) -> bool {
    v.is_object()
}

/// `getRecord(record, key)`.
pub fn get_record<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    v.filter(|v| v.is_object()).and_then(|v| v.get(key)).filter(|v| v.is_object())
}

/// `getString(record, key)`.
pub fn get_string<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a str> {
    v.filter(|v| v.is_object()).and_then(|v| v.get(key)).and_then(Value::as_str)
}

/// `getArray(record, key)`.
pub fn get_array<'a>(v: Option<&'a Value>, key: &str) -> &'a [Value] {
    v.filter(|v| v.is_object()).and_then(|v| v.get(key)).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// A JS array index (`"0"`, `"12"`; not `"01"`): such keys come first in a JS object, in ascending order.
pub fn array_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 || (key.len() > 1 && key.starts_with('0')) || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    key.parse::<u64>().ok().filter(|&n| n < u64::from(u32::MAX)).map(|n| n as u32)
}

/// The property order of a JS object with these keys: array indexes first (ascending), then the others in insertion
/// order.
pub fn js_order(map: Map<String, Value>) -> Map<String, Value> {
    if !map.keys().any(|k| array_index(k).is_some()) {
        return map;
    }
    let mut indexed: Vec<(u32, String, Value)> = Vec::new();
    let mut rest: Vec<(String, Value)> = Vec::new();
    for (k, v) in map {
        match array_index(&k) {
            Some(n) => indexed.push((n, k, v)),
            None => rest.push((k, v)),
        }
    }
    indexed.sort_by_key(|(n, _, _)| *n);
    let mut out = Map::new();
    for (_, k, v) in indexed {
        out.insert(k, v);
    }
    for (k, v) in rest {
        out.insert(k, v);
    }
    out
}

/// `{ ...a, ...b }`: the keys of `b` replace those of `a` in place, new keys follow (JS order).
pub fn spread_into(target: &mut Map<String, Value>, source: &Value) {
    if let Some(o) = source.as_object() {
        for (k, v) in o {
            target.insert(k.clone(), v.clone());
        }
    }
}

/// `Array.prototype.sort()` of strings: UTF-16 code-unit order.
pub fn js_sort(list: &mut [String]) {
    list.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

pub fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------- paths

/// `path.join(...parts)` of Node: `path.win32.join` when `windows`, else `path.posix.join`.
pub fn join(windows: bool, parts: &[&str]) -> String {
    if windows { join_win32(parts) } else { join_posix(parts) }
}

pub fn join_posix(parts: &[&str]) -> String {
    let joined = parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("/");
    if joined.is_empty() {
        return ".".into();
    }
    normalize_posix(&joined)
}

/// `path.posix.normalize`.
pub fn normalize_posix(path: &str) -> String {
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/');
    let mut out: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|last| *last != "..") {
                    out.pop();
                } else if !absolute {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    let mut text = out.join("/");
    if text.is_empty() && !absolute {
        text = ".".into();
    }
    if trailing && !text.is_empty() && text != "." {
        text.push('/');
    } else if trailing && text == "." {
        text = "./".into();
    }
    if absolute { format!("/{text}") } else { text }
}

/// `path.win32.join` for the paths this module builds: a drive or UNC root, then plain segments. Best effort: the
/// recordings are POSIX paths.
fn join_win32(parts: &[&str]) -> String {
    let joined = parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("\\");
    if joined.is_empty() {
        return ".".into();
    }
    let unified = joined.replace('/', "\\");
    let (root, rest) = if let Some(rest) = unified.strip_prefix("\\\\") {
        ("\\\\".to_string(), rest)
    } else if unified.len() >= 2 && unified.as_bytes()[1] == b':' {
        let drive = &unified[..2];
        match unified[2..].strip_prefix('\\') {
            Some(rest) => (format!("{drive}\\"), rest),
            None => (drive.to_string(), &unified[2..]),
        }
    } else if let Some(rest) = unified.strip_prefix('\\') {
        ("\\".to_string(), rest)
    } else {
        (String::new(), unified.as_str())
    };
    let absolute = root.ends_with('\\');
    let trailing = rest.ends_with('\\');
    let mut out: Vec<&str> = Vec::new();
    for segment in rest.split('\\') {
        match segment {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|last| *last != "..") {
                    out.pop();
                } else if !absolute {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    let mut text = out.join("\\");
    if trailing && !text.is_empty() {
        text.push('\\');
    }
    if text.is_empty() && root.is_empty() {
        text = ".".into();
    }
    format!("{root}{text}")
}

fn is_separator(windows: bool, c: char) -> bool {
    c == '/' || (windows && c == '\\')
}

/// `path.dirname`: the POSIX algorithm of Node; on Windows `\\` also separates (best effort for drive roots).
pub fn dirname(windows: bool, path: &str) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.is_empty() {
        return ".".into();
    }
    let has_root = is_separator(windows, chars[0]);
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    for i in (1..chars.len()).rev() {
        if is_separator(windows, chars[i]) {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end {
        None => {
            if has_root { chars[0].to_string() } else { ".".into() }
        }
        Some(1) if has_root => chars[..2].iter().collect(),
        Some(e) => chars[..e].iter().collect(),
    }
}

/// `path.basename`: the last segment without trailing separators.
pub fn basename(windows: bool, path: &str) -> String {
    let trimmed = path.trim_end_matches(|c| is_separator(windows, c));
    if trimmed.is_empty() {
        return String::new();
    }
    match trimmed.rfind(|c| is_separator(windows, c)) {
        Some(i) => trimmed[i + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_paths() {
        assert_eq!(join_posix(&["/obc-user", "provider-work-steps/v2"]), "/obc-user/provider-work-steps/v2");
        assert_eq!(join_posix(&["/work/mia/", ".agents", "skills"]), "/work/mia/.agents/skills");
        assert_eq!(join_posix(&["/a/b", "../c"]), "/a/c");
        assert_eq!(join_posix(&["", "provider-handoffs"]), "provider-handoffs");
        assert_eq!(dirname(false, "/home/u/.codex/skills/pets/SKILL.md"), "/home/u/.codex/skills/pets");
        assert_eq!(basename(false, "/home/u/.codex/skills/pets"), "pets");
        assert_eq!(basename(false, "SKILL.md"), "SKILL.md");
        assert_eq!(dirname(false, "SKILL.md"), ".");
        assert_eq!(dirname(false, "/x"), "/");
        assert_eq!(join(true, &["C:\\Users\\u", "provider-handoffs", "ab"]), "C:\\Users\\u\\provider-handoffs\\ab");
        assert_eq!(basename(true, &dirname(true, "C:\\u\\skills\\pets\\SKILL.md")), "pets");
    }

    #[test]
    fn js_object_order() {
        let mut map = Map::new();
        map.insert("b".into(), json!(1));
        map.insert("10".into(), json!(2));
        map.insert("2".into(), json!(3));
        map.insert("01".into(), json!(4));
        let keys: Vec<String> = js_order(map).keys().cloned().collect();
        assert_eq!(keys, ["2", "10", "b", "01"]);
    }
}
