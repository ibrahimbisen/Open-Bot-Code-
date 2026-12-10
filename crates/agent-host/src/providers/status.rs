//! The `AgentStatus` value of the provider runtime: `provider-status.ts` (`setProviderStatus`, `updateProviderStatus`,
//! `providerFailureStatus`) and the `INITIAL_STATUS` and `#setStatus` rules of `provider-runtime.ts`.
//!
//! A status is a JSON object in the key order of the TypeScript object, and a provider row is replaced as a whole
//! (`{ id, ...patch }`), so a key that a patch leaves out is gone, as in TypeScript.
use super::drivers::AGENT_PROVIDERS;
use serde_json::{Map, Value, json};

/// A provider row without its `id` (`Omit<AgentProviderStatus, "id">`).
pub type RowPatch = Map<String, Value>;

/// `INITIAL_STATUS`.
pub fn initial_status() -> Map<String, Value> {
    let providers: Vec<Value> = AGENT_PROVIDERS
        .iter()
        .map(|id| json!({ "id": id, "state": "not-started", "version": null, "message": null }))
        .collect();
    let Value::Object(status) = json!({
        "phase": "idle",
        "cliVersion": null,
        "auth": { "kind": "unknown" },
        "providers": providers,
        "capabilities": { "chat": "unavailable", "browser": "ready", "computerUse": "unavailable" },
        "message": null,
        "fullAccess": true,
    }) else {
        unreachable!()
    };
    status
}

/// A row patch from `(key, value)` pairs, in order.
pub fn row(fields: impl IntoIterator<Item = (&'static str, Value)>) -> RowPatch {
    fields.into_iter().map(|(key, value)| (key.to_string(), value)).collect()
}

/// `setProviderStatus(statuses, provider, patch)`: the row becomes `{ id: provider, ...patch }`, at its place or at the
/// end.
pub fn set_provider_status(statuses: &mut Vec<Value>, provider: &str, patch: &RowPatch) {
    let mut next = Map::new();
    next.insert("id".into(), json!(provider));
    for (key, value) in patch {
        next.insert(key.clone(), value.clone());
    }
    let next = Value::Object(next);
    match statuses.iter().position(|status| status.get("id").and_then(Value::as_str) == Some(provider)) {
        Some(index) => statuses[index] = next,
        None => statuses.push(next),
    }
}

/// `updateProviderStatus(statuses, provider, patch)`: a copy with the row set.
pub fn update_provider_status(statuses: Option<&Vec<Value>>, provider: &str, patch: &RowPatch) -> Vec<Value> {
    let mut next = statuses.cloned().unwrap_or_default();
    set_provider_status(&mut next, provider, patch);
    next
}

/// The kinds of failure that `providerFailureStatus` tells apart (the TS error classes).
#[derive(Debug, Clone, PartialEq)]
pub enum FailureKind {
    /// `ProviderSignInError`.
    SignIn,
    /// `CodexCliError` with its code (`timeout`, `outdated`, `missing`, `invalid`).
    Cli(String),
    /// Any other error.
    Other,
}

/// `providerFailureStatus(provider, error, version)`; `message` is the error's message, redacted by the caller with
/// `redactText` (the TS redacts here; the caller does it so that the redaction rules stay in one place).
pub fn provider_failure_status(provider: &str, kind: &FailureKind, message: &str, version: Option<&str>) -> RowPatch {
    let version = version.map_or(Value::Null, |version| json!(version));
    let state = match kind {
        FailureKind::SignIn => "sign-in-required",
        FailureKind::Cli(code) if code == "outdated" => "outdated",
        FailureKind::Cli(code) if code == "missing" && provider != "codex" && provider != "claude" => {
            return row([("state", json!("not-installed")), ("version", Value::Null), ("message", json!(message))]);
        }
        _ => "error",
    };
    row([("state", json!(state)), ("version", version), ("message", json!(message))])
}

/// The row of `provider` in `status.providers`.
pub fn provider_row<'a>(status: &'a Map<String, Value>, provider: &str) -> Option<&'a Map<String, Value>> {
    status
        .get("providers")?
        .as_array()?
        .iter()
        .filter_map(Value::as_object)
        .find(|row| row.get("id").and_then(Value::as_str) == Some(provider))
}

/// `status.providers` as a list (empty when absent).
pub fn provider_rows(status: &Map<String, Value>) -> Vec<Value> {
    status.get("providers").and_then(Value::as_array).cloned().unwrap_or_default()
}

pub fn row_state<'a>(row: &'a Map<String, Value>) -> Option<&'a str> {
    row.get("state").and_then(Value::as_str)
}

/// The `{ ...this.#status, ...patch, capabilities: patch.capabilities ?? this.#status.capabilities }` of `#setStatus`.
pub fn apply_patch(status: &mut Map<String, Value>, patch: Map<String, Value>) {
    for (key, value) in patch {
        status.insert(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_replaced_whole_and_a_new_row_goes_last() {
        let mut rows = vec![json!({ "id": "codex", "state": "available", "version": "1", "message": null, "email": "a" })];
        set_provider_status(&mut rows, "codex", &row([("state", json!("error")), ("version", Value::Null), ("message", json!("x"))]));
        assert_eq!(rows[0], json!({ "id": "codex", "state": "error", "version": null, "message": "x" }));
        set_provider_status(&mut rows, "claude", &row([("state", json!("checking"))]));
        assert_eq!(rows[1], json!({ "id": "claude", "state": "checking" }));
    }

    #[test]
    fn a_missing_cli_is_not_installed_except_for_codex_and_claude() {
        let missing = FailureKind::Cli("missing".into());
        assert_eq!(provider_failure_status("grok", &missing, "m", Some("1"))["state"], json!("not-installed"));
        assert_eq!(provider_failure_status("grok", &missing, "m", Some("1"))["version"], Value::Null);
        assert_eq!(provider_failure_status("codex", &missing, "m", Some("1"))["state"], json!("error"));
        assert_eq!(provider_failure_status("codex", &FailureKind::Cli("outdated".into()), "m", None)["state"], json!("outdated"));
        assert_eq!(provider_failure_status("claude", &FailureKind::SignIn, "m", None)["state"], json!("sign-in-required"));
    }

    #[test]
    fn the_initial_status_lists_every_provider_not_started() {
        let status = initial_status();
        assert_eq!(status["phase"], json!("idle"));
        assert_eq!(provider_rows(&status).len(), AGENT_PROVIDERS.len());
        assert_eq!(provider_row(&status, "acp").and_then(row_state), Some("not-started"));
    }
}
