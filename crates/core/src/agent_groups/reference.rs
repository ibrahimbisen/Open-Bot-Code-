//! `errorReference` (packages/user-errors/src/reference.ts) for the errors these channels throw: Electron's
//! `withReference` (src/main/trusted-ipc.ts) gives the renderer this reference, and the Tauri shell rebuilds
//! `Error[ref:<reference>]: <message>` from `data.reference`. The errors here have no `reference` or `status` field and
//! no `cause`, so the rules that apply are, in order: a reference carried in the message, the error's `code`, a code
//! or HTTP status or network failure in the message, the `_tag` of an Effect error, the error's `name`.
use regex::Regex;
use std::sync::LazyLock;

fn pattern(source: &str) -> Regex {
    // JavaScript's `\w` and `\b` are ASCII (also with the `u` flag); its `\s` is its own white space set.
    let source = source
        .replace(r"\w", "[A-Za-z0-9_]")
        .replace(r"\b", r"(?-u:\b)")
        .replace(r"\s", r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]");
    Regex::new(&source).expect("a valid pattern")
}

/// `REFERENCE`.
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[a-z][a-z0-9_-]{0,15}(?:/[A-Za-z0-9_.-]{1,40}){1,3}$"));
/// `REFERENCE_PART`.
static PART: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9_.-]{1,40}$"));
/// `REFERENCE_CARRIER`.
static CARRIER: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|\s)(?:[A-Z]\w*)?Error\[ref:([^\]\s]{1,64})\]:"));
/// `MESSAGE_PREFIX`, one prefix (the lookahead that keeps `TypeError:` and the others is checked in code).
static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(?:Error invoking remote method '[^']+':|(?:[A-Z]\w*)?Error(?:\[ref:[^\]\s]*\])?:)\s*")
});
static RUNTIME_PREFIX: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:Type|Syntax|Reference|Range)Error:"));
/// `errnoCode` without its lookahead `(?=[:\s]|$)` (checked in code).
static ERRNO: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:[a-z]+\s+)?(E[A-Z_]+)"));
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\b(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)\b"));
/// `^(?:HTTP )?([1-5]\d\d)(?:\b|:)`.
static HTTP: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:HTTP )?([1-5][0-9][0-9])(?:\b|:)"));
/// `NETWORK_MESSAGE`.
static NETWORK: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$",
    )
});

/// `safeReference`: 3 to 64 UTF-16 units and the reference shape.
pub fn safe_reference(value: &str) -> bool {
    (3..=64).contains(&value.encode_utf16().count()) && REFERENCE.is_match(value)
}

/// `referenceFrom(...parts)`.
pub fn reference_from(parts: &[&str]) -> Option<String> {
    let safe: Vec<&str> = parts.iter().copied().filter(|part| PART.is_match(part)).collect();
    if safe.is_empty() {
        return None;
    }
    let joined = safe.join("/");
    safe_reference(&joined).then_some(joined)
}

/// `codeReference(code)`.
pub fn code_reference(code: &str) -> Option<String> {
    let all_caps = |rest: &str| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_uppercase() || c == '_');
    if code.strip_prefix("SQLITE_").is_some_and(all_caps) {
        return reference_from(&["sqlite", code]);
    }
    if code.strip_prefix("ERR_").is_some_and(all_caps) || code.strip_prefix('E').is_some_and(all_caps) {
        return reference_from(&["errno", code]);
    }
    reference_from(&["code", code])
}

/// `normalizeMessage`: trimmed (JavaScript white space), without the `Error invoking remote method '…':` and
/// `<Name>Error[ref:…]:` prefixes.
pub fn normalize_message(message: &str) -> &str {
    let mut rest = codebot_runtime::js_text::js_trim(message);
    loop {
        if RUNTIME_PREFIX.is_match(rest) {
            return rest;
        }
        match PREFIX.find(rest) {
            Some(found) if found.end() > 0 => rest = &rest[found.end()..],
            _ => return rest,
        }
    }
}

/// `errnoCode(message)`: the code must end the message or come before `:` or white space.
fn errno_code(message: &str) -> Option<&str> {
    let code = ERRNO.captures(message)?.get(1)?;
    match message[code.end()..].chars().next() {
        None | Some(':') => Some(code.as_str()),
        Some(next) if codebot_runtime::js_text::is_js_space(next) => Some(code.as_str()),
        Some(_) => None,
    }
}

/// `errorReference` of an error with this message, `code` field (`AgentMemorySelectionError`, node:sqlite's
/// `ERR_SQLITE_ERROR`) and `_tag` (an Effect tagged error).
pub fn error_reference(message: &str, code: Option<&str>, tag: Option<&str>) -> Option<String> {
    if let Some(carried) = CARRIER.captures(message).and_then(|found| found.get(1))
        && safe_reference(carried.as_str())
    {
        return Some(carried.as_str().to_owned());
    }
    if let Some(code) = code.filter(|code| PART.is_match(code)) {
        return code_reference(code);
    }
    let normalized = normalize_message(message);
    let token = errno_code(normalized)
        .or_else(|| TOKEN.captures(normalized).and_then(|found| found.get(1)).map(|token| token.as_str()));
    if let Some(token) = token {
        return code_reference(token);
    }
    if let Some(status) = HTTP.captures(normalized).and_then(|found| found.get(1)) {
        return reference_from(&["http", status.as_str()]);
    }
    if NETWORK.is_match(normalized) {
        return Some("network/fetch".into());
    }
    tag.and_then(|tag| reference_from(&["error", tag]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_of_error_reference() {
        assert_eq!(error_reference("Unknown agent: a1", None, None), None);
        assert_eq!(error_reference("Changed.", Some("conflict"), None).as_deref(), Some("code/conflict"));
        assert_eq!(error_reference("no such table: x", Some("ERR_SQLITE_ERROR"), None).as_deref(), Some("errno/ERR_SQLITE_ERROR"));
        assert_eq!(error_reference("x", Some("SQLITE_BUSY"), None).as_deref(), Some("sqlite/SQLITE_BUSY"));
        assert_eq!(error_reference("Unknown agent: ECONNRESET", None, None).as_deref(), Some("errno/ECONNRESET"));
        assert_eq!(
            error_reference("ENOTDIR: not a directory, mkdir '/a'", None, Some("AgentTablesError")).as_deref(),
            Some("errno/ENOTDIR")
        );
        assert_eq!(error_reference("open EACCES /x", None, None).as_deref(), Some("errno/EACCES"));
        assert_eq!(error_reference("EACCESx", None, None), None);
        assert_eq!(error_reference("404: gone", None, None).as_deref(), Some("http/404"));
        assert_eq!(error_reference("4040 gone", None, None), None);
        assert_eq!(error_reference("Error invoking remote method 'a:b': Error: fetch failed", None, None).as_deref(), Some("network/fetch"));
        assert_eq!(error_reference("prefix Error[ref:code/budget]: x", None, None).as_deref(), Some("code/budget"));
        assert_eq!(
            error_reference("There is no table called t.", None, Some("AgentTablesError")).as_deref(),
            Some("error/AgentTablesError")
        );
        assert_eq!(normalize_message("  TypeError: x"), "TypeError: x");
        assert_eq!(normalize_message("Error: AbcError[ref:a/b]: x"), "x");
    }
}
