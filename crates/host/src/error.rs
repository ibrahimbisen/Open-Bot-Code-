//! The error that a host operation throws in Electron, and the reference that Electron's IPC layer gives it.
//!
//! In Electron, `runCauseEffect` throws the `cause` of the failure (`RemoteWorkflowError({ cause })`), and
//! `handleTrusted` (`trusted-ipc.ts`) sends `Error[ref:<reference>]: <message>` when `errorReference(error)`
//! (`packages/user-errors/src/reference.ts`) finds a reference, else `<name>: <message>`. `TypeError`, `SyntaxError`,
//! `ReferenceError` and `RangeError` are sent as they are (no reference). [`HostError`] keeps the fields that
//! `errorReference` reads, and [`HostError::reference`] runs the same rules.
use std::fmt;

use codebot_bridge::protocol::RpcError;
use serde_json::{Map, Value};

/// The thrown error: `Error`, a tagged error (`TeamStoreError`), an `AuthApiError` (`status`, `code`), ...
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostError {
    pub message: String,
    /// `error.name`: `Error`, `TypeError`, ...
    pub name: String,
    /// `error.status` (an HTTP status of `AuthApiError`, `RemoteScreenError`, ...).
    pub status: Option<u16>,
    /// `error.code` (`unauthorized`, `ENOENT`, `host_owner_mismatch`, ...).
    pub code: Option<String>,
    /// `error._tag` of an Effect tagged error (`TeamStoreError`).
    pub tag: Option<String>,
    /// `error.reference`: an explicit reference.
    pub reference: Option<String>,
    /// The `cause` chain (`new Error(message, { cause })`), read by `errorReference` up to depth 3.
    pub cause: Option<Box<HostError>>,
}

impl HostError {
    /// `new Error(message)`.
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            name: "Error".into(),
            status: None,
            code: None,
            tag: None,
            reference: None,
            cause: None,
        }
    }

    /// `new Error(sourceText(key))`.
    pub fn text(key: &str) -> Self {
        Self::plain(crate::texts::text(key))
    }

    /// `new TeamStoreError(message)`: a tagged error (`_tag` and `name` are `TeamStoreError`).
    pub fn team_store(message: impl Into<String>) -> Self {
        Self::tagged("TeamStoreError", message)
    }

    /// An Effect `Schema.TaggedError` with `message`.
    pub fn tagged(tag: &str, message: impl Into<String>) -> Self {
        Self { name: tag.into(), tag: Some(tag.into()), ..Self::plain(message) }
    }

    /// `new AuthApiError(status, code, message)` (`central-auth-types.ts`).
    pub fn auth(status: u16, code: &str, message: impl Into<String>) -> Self {
        Self { name: "AuthApiError".into(), status: Some(status), code: Some(code.into()), ..Self::plain(message) }
    }

    /// A Node error with a system `code` (`ENOENT`, `EACCES`, ...).
    pub fn system(code: &str, message: impl Into<String>) -> Self {
        Self { code: Some(code.into()), ..Self::plain(message) }
    }

    /// A `TypeError` (sent as `TypeError: <message>`, without a reference).
    pub fn type_error(message: impl Into<String>) -> Self {
        Self { name: "TypeError".into(), ..Self::plain(message) }
    }

    /// The same error with an explicit `code` (e.g. `host_owner_mismatch` of a control plane refusal).
    pub fn with_code(mut self, code: &str) -> Self {
        self.code = Some(code.into());
        self
    }

    /// True for the errors that `withReference` sends as they are (`RUNTIME_ERRORS`).
    pub fn is_runtime_error(&self) -> bool {
        matches!(self.name.as_str(), "TypeError" | "SyntaxError" | "ReferenceError" | "RangeError")
    }

    /// `errorReference(error)`.
    pub fn reference(&self) -> Option<String> {
        reference_of(self, 0)
    }

    /// The reference that Electron's IPC layer sends (`withReference`): none for a runtime error.
    pub fn ipc_reference(&self) -> Option<String> {
        if self.is_runtime_error() { None } else { self.reference() }
    }

    /// The text of the rejection the renderer gets after `Error invoking remote method '<channel>': `.
    pub fn ipc_text(&self) -> String {
        match self.ipc_reference() {
            Some(reference) => format!("Error[ref:{reference}]: {}", self.message),
            None => format!("{}: {}", self.name, self.message),
        }
    }

    /// The core error for the Tauri shell: `data.reference` carries the reference (`contract::rejection`), and
    /// `data.errorName` the name of a runtime error (sent as `<name>: <message>` in Electron).
    pub fn to_rpc(&self) -> RpcError {
        let mut data = Map::new();
        if let Some(reference) = self.ipc_reference() {
            data.insert("reference".into(), Value::String(reference));
        }
        if self.name != "Error" && self.ipc_reference().is_none() {
            data.insert("errorName".into(), Value::String(self.name.clone()));
        }
        let mut error = RpcError::new(1, self.message.clone());
        if !data.is_empty() {
            error.data = Some(Value::Object(data));
        }
        error
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.message)
    }
}

impl std::error::Error for HostError {}

/// A store failure of `codebot_team::store`: its texts are `TeamStoreError` texts, except a failed file write.
impl From<codebot_team::store::StoreError> for HostError {
    fn from(error: codebot_team::store::StoreError) -> Self {
        use codebot_team::store::StoreErrorKind;
        match error.kind() {
            StoreErrorKind::Team => HostError::team_store(error.0),
            StoreErrorKind::Io(code) => HostError::system(code, error.0),
            StoreErrorKind::Type => HostError::type_error(error.0),
        }
    }
}

// --------------------------------------------------------------------------------------------- errorReference

const REFERENCE_PART_MAX: usize = 40;

fn is_reference_part(part: &str) -> bool {
    (1..=REFERENCE_PART_MAX).contains(&part.len())
        && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `safeReference`: `^(?=.{3,64}$)[a-z][a-z0-9_-]{0,15}(?:\/[A-Za-z0-9_.-]{1,40}){1,3}$`.
pub fn safe_reference(value: &str) -> bool {
    let mut parts = value.split('/');
    let head = parts.next().unwrap_or_default();
    let rest: Vec<&str> = parts.collect();
    let head_valid = (1..=16).contains(&head.len())
        && head.starts_with(|c: char| c.is_ascii_lowercase())
        && head.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    (3..=64).contains(&value.chars().count())
        && head_valid
        && (1..=3).contains(&rest.len())
        && rest.iter().all(|part| is_reference_part(part))
}

/// `referenceFrom(...parts)`: the safe parts joined with `/`, when the result is a safe reference.
fn reference_from(parts: &[Option<&str>]) -> Option<String> {
    let safe: Vec<&str> = parts.iter().flatten().copied().filter(|part| is_reference_part(part)).collect();
    if safe.is_empty() {
        return None;
    }
    let joined = safe.join("/");
    safe_reference(&joined).then_some(joined)
}

fn is_upper_token(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_uppercase() || c == '_')
}

/// `codeReference(code)`.
fn code_reference(code: &str) -> Option<String> {
    if let Some(rest) = code.strip_prefix("SQLITE_")
        && is_upper_token(rest)
    {
        return reference_from(&[Some("sqlite"), Some(code)]);
    }
    let errno = code.strip_prefix("ERR_").is_some_and(is_upper_token)
        || code.strip_prefix('E').is_some_and(is_upper_token);
    if errno {
        return reference_from(&[Some("errno"), Some(code)]);
    }
    reference_from(&[Some("code"), Some(code)])
}

/// `MESSAGE_PREFIX`: the `Error invoking remote method '...':` and `<Name>Error[ref:...]:` heads, repeated.
fn strip_message_prefix(text: &str) -> &str {
    let mut rest = text;
    loop {
        if let Some(after) = rest.strip_prefix("Error invoking remote method '")
            && let Some(close) = after.find('\'')
            && let Some(tail) = after[close + 1..].strip_prefix(':')
        {
            rest = tail.trim_start();
            continue;
        }
        // `(?!(?:Type|Syntax|Reference|Range)Error:)(?:[A-Z]\w*)?Error(?:\[ref:[^\]\s]*\])?:`
        if ["TypeError:", "SyntaxError:", "ReferenceError:", "RangeError:"].iter().any(|p| rest.starts_with(p)) {
            return rest;
        }
        let word_len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
        let word = &rest[..word_len];
        let named = word.ends_with("Error")
            && (word == "Error" || word.starts_with(|c: char| c.is_ascii_uppercase()));
        if !named {
            return rest;
        }
        let mut after = &rest[word_len..];
        if let Some(reference) = after.strip_prefix("[ref:") {
            let Some(close) = reference.find(']') else { return rest };
            if reference[..close].chars().any(char::is_whitespace) {
                return rest;
            }
            after = &reference[close + 1..];
        }
        match after.strip_prefix(':') {
            Some(tail) => rest = tail.trim_start(),
            None => return rest,
        }
    }
}

/// `normalizeMessage(error)`.
fn normalize_message(message: &str) -> &str {
    strip_message_prefix(message.trim())
}

/// `errnoCode(message)`: `^(?:[a-z]+\s+)?(E[A-Z_]+)(?=[:\s]|$)`.
fn errno_code(message: &str) -> Option<&str> {
    let candidates = {
        let mut list = vec![message];
        let word_len = message.find(|c: char| !c.is_ascii_lowercase()).unwrap_or(message.len());
        if word_len > 0 {
            let after = &message[word_len..];
            let trimmed = after.trim_start();
            if trimmed.len() < after.len() {
                list.push(trimmed);
            }
        }
        list
    };
    for text in candidates {
        let Some(rest) = text.strip_prefix('E') else { continue };
        let len = rest.find(|c: char| !(c.is_ascii_uppercase() || c == '_')).unwrap_or(rest.len());
        if len == 0 {
            continue;
        }
        let next = rest[len..].chars().next();
        if next.is_none_or(|c| c == ':' || c.is_whitespace()) {
            return Some(&text[..len + 1]);
        }
    }
    None
}

/// The first `\b(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)\b` of the message.
fn message_token(message: &str) -> Option<&str> {
    let bytes = message.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    for start in 0..bytes.len() {
        if start > 0 && word(bytes[start - 1]) {
            continue;
        }
        let rest = &message[start..];
        let matched = if let Some(tail) = rest.strip_prefix("SQLITE_").or_else(|| rest.strip_prefix("ERR_")) {
            let head = rest.len() - tail.len();
            let len = tail.find(|c: char| !(c.is_ascii_uppercase() || c == '_')).unwrap_or(tail.len());
            (len > 0).then_some(head + len)
        } else if let Some(tail) = ["ECONN", "ENOT", "EAI_", "ETIMEDOUT"].iter().find_map(|p| rest.strip_prefix(p)) {
            let head = rest.len() - tail.len();
            let len = tail.find(|c: char| !(c.is_ascii_uppercase() || c == '_')).unwrap_or(tail.len());
            Some(head + len)
        } else {
            None
        };
        // A regex alternative backtracks inside `[A-Z_]*` to find a word boundary; with only `[A-Z_]` characters in
        // the run, the boundary is at the run's end or not at all (the next character is a word character).
        if let Some(end) = matched
            && (end == rest.len() || !word(rest.as_bytes()[end]))
        {
            return Some(&rest[..end]);
        }
    }
    None
}

/// `^(?:HTTP )?([1-5]\d\d)(?:\b|:)`.
fn message_http_status(message: &str) -> Option<&str> {
    let text = message.strip_prefix("HTTP ").unwrap_or(message);
    let bytes = text.as_bytes();
    if bytes.len() < 3 || !(b'1'..=b'5').contains(&bytes[0]) || !bytes[1].is_ascii_digit() || !bytes[2].is_ascii_digit()
    {
        return None;
    }
    let boundary = bytes.get(3).is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_'));
    boundary.then(|| &text[..3])
}

/// `NETWORK_MESSAGE`.
fn is_network_message(message: &str) -> bool {
    let text = message.strip_prefix("TypeError: ").unwrap_or(message).to_lowercase();
    [
        "failed to fetch",
        "fetch failed",
        "network request failed",
        "load failed",
        "networkerror when attempting to fetch resource.",
    ]
    .contains(&text.as_str())
}

/// `REFERENCE_CARRIER`: `(?:^|\s)(?:[A-Z]\w*)?Error\[ref:([^\]\s]{1,64})\]:`.
fn carried_reference(message: &str) -> Option<&str> {
    let mut search = 0;
    while let Some(found) = message[search..].find("Error[ref:") {
        let at = search + found;
        let open = at + "Error[ref:".len();
        search = at + 1;
        // The word before `Error` must start at the text start or after white space, with a capital first letter.
        let head = &message[..at];
        let word_start = head.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(0, |i| i + 1);
        let word = &head[word_start..];
        let starts_ok = word_start == 0 || head[..word_start].ends_with(char::is_whitespace);
        let word_ok = word.is_empty() || word.starts_with(|c: char| c.is_ascii_uppercase());
        if !(starts_ok && word_ok) {
            continue;
        }
        let rest = &message[open..];
        let Some(close) = rest.find(']') else { continue };
        let reference = &rest[..close];
        if (1..=64).contains(&reference.chars().count())
            && !reference.chars().any(char::is_whitespace)
            && rest[close + 1..].starts_with(':')
        {
            return Some(reference);
        }
    }
    None
}

fn reference_of(error: &HostError, depth: usize) -> Option<String> {
    if let Some(explicit) = error.reference.as_deref().filter(|r| safe_reference(r)) {
        return Some(explicit.to_string());
    }
    if let Some(carried) = carried_reference(&error.message).filter(|r| safe_reference(r)) {
        return Some(carried.to_string());
    }
    let typed_code = error.code.as_deref().filter(|code| is_reference_part(code));
    if let Some(status) = error.status.filter(|status| (100..=599).contains(status)) {
        let status = status.to_string();
        return reference_from(&[Some("http"), Some(&status), typed_code]);
    }
    if let Some(code) = typed_code {
        return code_reference(code);
    }
    let message = normalize_message(&error.message);
    if let Some(token) = errno_code(message).or_else(|| message_token(message)) {
        return code_reference(token);
    }
    if let Some(status) = message_http_status(message) {
        return reference_from(&[Some("http"), Some(status)]);
    }
    if is_network_message(message) {
        return Some("network/fetch".into());
    }
    if let Some(cause) = error.cause.as_deref()
        && depth < 3
        && let Some(caused) = reference_of(cause, depth + 1)
    {
        return Some(caused);
    }
    if let Some(tag) = error.tag.as_deref() {
        return reference_from(&[Some("error"), Some(tag)]);
    }
    if error.name != "Error" {
        return reference_from(&[Some("error"), Some(&error.name)]);
    }
    None
}

/// The error of a failed input check (`payloadHandler`'s decoder throws `new Error(text)`).
pub fn invalid_input(message: impl Into<String>) -> HostError {
    HostError::plain(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_follow_the_typescript_rules() {
        assert_eq!(HostError::team_store("Team member not found.").reference().as_deref(), Some("error/TeamStoreError"));
        assert_eq!(
            HostError::auth(401, "unauthorized", "Sign in first.").reference().as_deref(),
            Some("http/401/unauthorized")
        );
        assert_eq!(HostError::plain("memberId is required.").reference(), None);
        assert_eq!(HostError::system("ENOSPC", "no space").reference().as_deref(), Some("errno/ENOSPC"));
        assert_eq!(
            HostError::plain("EACCES: permission denied, open '/x'").reference().as_deref(),
            Some("errno/EACCES")
        );
        assert_eq!(HostError::plain("connect ECONNREFUSED 127.0.0.1:1").reference().as_deref(), Some("errno/ECONNREFUSED"));
        assert_eq!(HostError::plain("HTTP 503: down").reference().as_deref(), Some("http/503"));
        assert_eq!(HostError::plain("fetch failed").reference().as_deref(), Some("network/fetch"));
        assert_eq!(HostError::plain("Error[ref:code/x]: inner").reference().as_deref(), Some("code/x"));
        assert_eq!(HostError::plain("x").with_code("host_owner_mismatch").reference().as_deref(), Some("code/host_owner_mismatch"));
        assert_eq!(HostError::type_error("Invalid URL").ipc_text(), "TypeError: Invalid URL");
        assert_eq!(HostError::plain("A").ipc_text(), "Error: A");
        assert_eq!(HostError::team_store("B").ipc_text(), "Error[ref:error/TeamStoreError]: B");
    }
}
