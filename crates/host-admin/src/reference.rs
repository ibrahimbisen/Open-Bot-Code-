//! `errorReference` (packages/user-errors/src/reference.ts) for the errors that these handlers make from a text: an
//! error class of their own (`ProviderEnvironmentRefused`, `ProviderInstanceRefused`) or an Effect error that carries
//! the real error as its `cause` (a `PreferenceFileFailure` that `runCauseEffect` throws when it was wrapped twice).
//! Electron's `withReference` (src/main/trusted-ipc.ts) gives the renderer this reference. The rules, in order: a
//! reference carried in the message, a code or HTTP status or network failure in the message, the reference of the
//! cause, the `_tag` of an Effect error, the error's `name` when it is not `Error`.
use std::sync::LazyLock;

use regex::Regex;

use crate::identity::js_space;

fn pattern(source: &str) -> Regex {
    let source = source
        .replace(r"\w", "[A-Za-z0-9_]")
        .replace(r"\b", r"(?-u:\b)")
        .replace(r"\s", r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]");
    Regex::new(&source).unwrap_or_else(|error| panic!("{error}"))
}

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[a-z][a-z0-9_-]{0,15}(?:/[A-Za-z0-9_.-]{1,40}){1,3}$"));
static PART: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9_.-]{1,40}$"));
static CARRIER: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|\s)(?:[A-Z]\w*)?Error\[ref:([^\]\s]{1,64})\]:"));
static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(?:Error invoking remote method '[^']+':|(?:[A-Z]\w*)?Error(?:\[ref:[^\]\s]*\])?:)\s*")
});
static RUNTIME_PREFIX: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:Type|Syntax|Reference|Range)Error:"));
static ERRNO: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:[a-z]+\s+)?(E[A-Z_]+)"));
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\b(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)\b"));
static HTTP: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:HTTP )?([1-5][0-9][0-9])(?:\b|:)"));
static NETWORK: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$",
    )
});

/// `safeReference`.
fn safe_reference(value: &str) -> bool {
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

fn code_reference(code: &str) -> Option<String> {
    let all_caps = |rest: &str| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_uppercase() || c == '_');
    if code.strip_prefix("SQLITE_").is_some_and(all_caps) {
        return reference_from(&["sqlite", code]);
    }
    if code.strip_prefix("ERR_").is_some_and(all_caps) || code.strip_prefix('E').is_some_and(all_caps) {
        return reference_from(&["errno", code]);
    }
    reference_from(&["code", code])
}

fn normalize_message(message: &str) -> &str {
    let mut rest = message.trim_matches(js_space);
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

fn errno_code(message: &str) -> Option<&str> {
    let code = ERRNO.captures(message)?.get(1)?;
    match message[code.end()..].chars().next() {
        None | Some(':') => Some(code.as_str()),
        Some(next) if js_space(next) => Some(code.as_str()),
        Some(_) => None,
    }
}

/// The reference that the message alone gives (the rules before `cause`).
fn message_reference(message: &str) -> Option<String> {
    if let Some(carried) = CARRIER.captures(message).and_then(|found| found.get(1))
        && safe_reference(carried.as_str())
    {
        return Some(carried.as_str().to_owned());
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
    NETWORK.is_match(normalized).then(|| "network/fetch".to_owned())
}

/// `errorReference` of an error with this message and no `reference`, `status` or `code` field: then the reference of
/// its cause (`cause`, already computed), then `error/<name>` (the `_tag` of an Effect error, or a class name that is
/// not `Error`).
pub fn error_reference(message: &str, cause: Option<&str>, name: Option<&str>) -> Option<String> {
    message_reference(message)
        .or_else(|| cause.map(str::to_owned))
        .or_else(|| name.filter(|name| *name != "Error").and_then(|name| reference_from(&["error", name])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_of_error_reference() {
        let refused = Some("ProviderEnvironmentRefused");
        assert_eq!(error_reference("Enter a value for A.", None, refused).as_deref(), Some("error/ProviderEnvironmentRefused"));
        assert_eq!(error_reference("ENOTX is not a valid variable name.", None, refused).as_deref(), Some("errno/ENOTX"));
        assert_eq!(error_reference("The value of EACCESS is too long.", None, refused).as_deref(), Some("error/ProviderEnvironmentRefused"));
        assert_eq!(error_reference("A ECONNRESET b", None, refused).as_deref(), Some("errno/ECONNRESET"));
        assert_eq!(error_reference("", Some("errno/ENOENT"), Some("PreferenceFileFailure")).as_deref(), Some("errno/ENOENT"));
        assert_eq!(error_reference("", None, Some("PreferenceFileFailure")).as_deref(), Some("error/PreferenceFileFailure"));
        assert_eq!(error_reference("Plain.", None, Some("Error")), None);
        assert_eq!(error_reference("404: gone", None, None).as_deref(), Some("http/404"));
        assert_eq!(error_reference("x Error[ref:code/budget]: y", None, None).as_deref(), Some("code/budget"));
    }
}
