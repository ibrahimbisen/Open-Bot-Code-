//! The values of the sharing rule (`packages/contracts/src/ipc-host-borrow.ts`, `team-protocol/host-borrow-v1.ts`):
//! the limits, the decoders of the payloads and of the hosts' answers, and `minutesInHours`. Each decoder gives the
//! value with the key order of the TypeScript object that it builds; integers come out as JSON integers.
use serde_json::{Map, Value, json};

/// `HOST_BORROW_CAPABILITY`.
pub const HOST_BORROW_CAPABILITY: &str = "host-borrow-v1";

/// `HOST_BORROW_ROUTES` (the routes that the app channels use).
pub mod routes {
    pub const STATUS: &str = "/v1/host/borrow/status";
    pub const POOL: &str = "/v1/host/borrow/pool/update";
    pub const REMOVE: &str = "/v1/host/borrow/accounts/remove";
    pub const OVERVIEW: &str = "/v1/admin/host/borrow";
    pub const UPDATE: &str = "/v1/admin/host/borrow/update";
    pub const STOP_ALL: &str = "/v1/admin/host/borrow/stop-all";
}

/// `HOST_BORROW_MODES`.
pub const MODES: [&str; 3] = ["always", "idle", "never"];
/// `HOST_BORROW_REASONS`.
pub const REASONS: [&str; 5] = ["allowed", "owner-active", "outside-hours", "never", "paused"];
pub const IDLE_MINUTES_DEFAULT: i64 = 10;
pub const IDLE_MINUTES_MIN: i64 = 1;
pub const IDLE_MINUTES_MAX: i64 = 240;
pub const DAY_MINUTES: i64 = 24 * 60;
pub const MEMBER_LIMIT: usize = 256;
pub const PROVIDER_LIMIT: usize = 16;
pub const AGENT_LIMIT: usize = 1_000;
pub const NAME_LIMIT: usize = 200;
pub const PROVIDER_ID_LIMIT: usize = 64;
/// `INPUT_LIMITS.identifier`.
pub const IDENTIFIER_LIMIT: usize = 128;
/// `MAX_PROVIDER_ACCOUNTS`.
pub const MAX_PROVIDER_ACCOUNTS: usize = 20;
/// `PROVIDER_ACCOUNT_LABEL_MAX_LENGTH`.
pub const PROVIDER_ACCOUNT_LABEL_MAX_LENGTH: usize = 60;
/// `PROVIDER_ACCOUNT_STATES`.
pub const PROVIDER_ACCOUNT_STATES: [&str; 5] = ["connected", "connecting", "checking", "signed-out", "error"];
/// `DEFAULT_PROVIDER_ACCOUNT_ID`.
pub const DEFAULT_PROVIDER_ACCOUNT_ID: &str = "default";
/// `PERSON_POOL_RULE_LIMITS.minLeftPercent` (`LEFTOVER_LIMITS`).
pub const MIN_LEFT_PERCENT: (i64, i64) = (1, 100);
/// `PERSON_POOL_RULE_LIMITS.resetWithinHours` (`LEFTOVER_LIMITS`).
pub const RESET_WITHIN_HOURS: (i64, i64) = (1, 24 * 7);
/// `Number.MAX_SAFE_INTEGER`.
pub const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// `AGENT_PROVIDERS` (`packages/contracts/src/agent-providers.ts`).
pub const AGENT_PROVIDERS: [&str; 18] = [
    "codex",
    "claude",
    "grok",
    "opencode",
    "antigravity",
    "cursor",
    "cline",
    "pi",
    "muse",
    "inception",
    "deepseek",
    "openrouter",
    "hermes",
    "acp",
    "kimi",
    "devin",
    "copilot",
    "mistral",
];

/// The text of every refused sharing value (`invalid()`).
pub const INVALID: &str = "Invalid sharing setting.";

type Res<T = Value> = Result<T, String>;

fn invalid<T>() -> Res<T> {
    Err(INVALID.to_string())
}

/// `isDynamicRecord`.
pub fn record(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

/// `integerInRange(value, minimum, maximum)`: the integer, or `None`.
pub fn integer_in_range(value: Option<&Value>, minimum: f64, maximum: f64) -> Option<i64> {
    let number = value?.as_f64()?;
    (number.is_finite() && number.fract() == 0.0 && number >= minimum && number <= maximum).then_some(number as i64)
}

/// `isBoundedString(value, maximum)` (UTF-16 length).
pub fn bounded_string(value: Option<&Value>, maximum: usize) -> Option<&str> {
    value.and_then(Value::as_str).filter(|text| crate::js::utf16_len(text) <= maximum)
}

/// `isIdentifier`.
pub fn identifier(value: Option<&Value>) -> Option<&str> {
    bounded_string(value, IDENTIFIER_LIMIT).filter(|text| !text.is_empty())
}

/// `isProvider` of the sharing values: a string of 1 to 64 characters.
pub fn provider(value: Option<&Value>) -> Option<&str> {
    bounded_string(value, PROVIDER_ID_LIMIT).filter(|text| !text.is_empty())
}

/// `isProviderAccountId`: `default` or `a` and 16 lowercase hex digits.
pub fn is_provider_account_id(value: &str) -> bool {
    value == DEFAULT_PROVIDER_ACCOUNT_ID || is_claimed_account_id(value)
}

/// `/^a[0-9a-f]{16}$/u`: the id of an added provider account (the owners of the sharing file).
pub fn is_claimed_account_id(value: &str) -> bool {
    value.len() == 17
        && value.starts_with('a')
        && value[1..].bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `isAgentProvider`.
pub fn is_agent_provider(value: &str) -> bool {
    AGENT_PROVIDERS.contains(&value)
}

/// `canAdministerServer(role)`.
pub fn can_administer_server(role: &str) -> bool {
    role == "owner" || role == "admin"
}

/// `HostBorrowHours`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hours {
    pub start: i64,
    pub end: i64,
}

impl Hours {
    pub fn to_value(self) -> Value {
        json!({ "start": self.start, "end": self.end })
    }
}

/// `minutesInHours(hours, minute)`.
pub fn minutes_in_hours(hours: Hours, minute: i64) -> bool {
    if hours.start < hours.end {
        minute >= hours.start && minute < hours.end
    } else {
        minute >= hours.start || minute < hours.end
    }
}

/// `HostBorrowSettings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub mode: String,
    pub idle_minutes: i64,
    pub hours: Option<Hours>,
    pub fallback: Vec<String>,
}

impl Default for Settings {
    /// `DEFAULT_HOST_BORROW_SETTINGS`.
    fn default() -> Self {
        Self { mode: "idle".to_string(), idle_minutes: IDLE_MINUTES_DEFAULT, hours: None, fallback: Vec::new() }
    }
}

impl Settings {
    pub fn to_value(&self) -> Value {
        json!({
            "mode": self.mode,
            "idleMinutes": self.idle_minutes,
            "hours": self.hours.map_or(Value::Null, Hours::to_value),
            "fallback": self.fallback,
        })
    }
}

fn list(value: Option<&Value>, maximum: usize) -> Res<&Vec<Value>> {
    match value.and_then(Value::as_array) {
        Some(items) if items.len() <= maximum => Ok(items),
        _ => invalid(),
    }
}

fn mode(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|mode| MODES.contains(mode))
}

fn reason(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|reason| REASONS.contains(reason))
}

/// `decodeHostBorrowHours(value)`; `None` is `null` (the caller passes `value ?? null`).
pub fn decode_hours(value: Option<&Value>) -> Res<Option<Hours>> {
    let value = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    let Some(record) = record(value) else { return invalid() };
    let last = (DAY_MINUTES - 1) as f64;
    match (integer_in_range(record.get("start"), 0.0, last), integer_in_range(record.get("end"), 0.0, last)) {
        (Some(start), Some(end)) if start != end => Ok(Some(Hours { start, end })),
        _ => invalid(),
    }
}

/// `decodePersonPoolRule(value)`; `None` is `null` (the caller passes `value ?? null`).
pub fn decode_rule(value: Option<&Value>) -> Res<Value> {
    let value = match value {
        None | Some(Value::Null) => return Ok(Value::Null),
        Some(value) => value,
    };
    let Some(record) = record(value) else { return invalid() };
    let percent = integer_in_range(record.get("minLeftPercent"), MIN_LEFT_PERCENT.0 as f64, MIN_LEFT_PERCENT.1 as f64);
    let hours = integer_in_range(record.get("resetWithinHours"), RESET_WITHIN_HOURS.0 as f64, RESET_WITHIN_HOURS.1 as f64);
    match (percent, hours) {
        (Some(percent), Some(hours)) => Ok(json!({ "minLeftPercent": percent, "resetWithinHours": hours })),
        _ => invalid(),
    }
}

/// `decodeHostBorrowSettings(value)`.
pub fn decode_settings(value: &Value) -> Res<Settings> {
    let Some(record) = record(value) else { return invalid() };
    let Some(mode) = mode(record.get("mode")) else { return invalid() };
    let Some(idle_minutes) =
        integer_in_range(record.get("idleMinutes"), IDLE_MINUTES_MIN as f64, IDLE_MINUTES_MAX as f64)
    else {
        return invalid();
    };
    let mut fallback: Vec<String> = Vec::new();
    for item in list(record.get("fallback"), MEMBER_LIMIT)? {
        let Some(id) = identifier(Some(item)) else { return invalid() };
        if !fallback.iter().any(|known| known == id) {
            fallback.push(id.to_string());
        }
    }
    Ok(Settings { mode: mode.to_string(), idle_minutes, hours: decode_hours(record.get("hours"))?, fallback })
}

fn decode_account(value: &Value) -> Res {
    let Some(record) = record(value) else { return invalid() };
    let provider = provider(record.get("provider"));
    let account_id = record.get("accountId").and_then(Value::as_str).filter(|id| is_provider_account_id(id));
    let label = record.get("label");
    let label_ok = label == Some(&Value::Null) || bounded_string(label, PROVIDER_ACCOUNT_LABEL_MAX_LENGTH).is_some();
    let state = record.get("state").and_then(Value::as_str).filter(|state| PROVIDER_ACCOUNT_STATES.contains(state));
    match (provider, account_id, label_ok, state) {
        (Some(provider), Some(account_id), true, Some(state)) => Ok(json!({
            "provider": provider,
            "accountId": account_id,
            "label": label.cloned().unwrap_or(Value::Null),
            "state": state,
        })),
        _ => invalid(),
    }
}

fn decode_accounts(value: Option<&Value>) -> Res {
    list(value, PROVIDER_LIMIT * MAX_PROVIDER_ACCOUNTS)?.iter().map(decode_account).collect::<Res<Vec<_>>>().map(Value::Array)
}

fn decode_pool(value: &Value) -> Res {
    let Some(record) = record(value) else { return invalid() };
    match (provider(record.get("provider")), record.get("enabled").and_then(Value::as_bool)) {
        (Some(provider), Some(enabled)) => {
            Ok(json!({ "provider": provider, "enabled": enabled, "rule": decode_rule(record.get("rule"))? }))
        }
        _ => invalid(),
    }
}

/// `decodeHostBorrowStatus(value)`.
pub fn decode_status(value: &Value) -> Res {
    let Some(record) = record(value) else { return invalid() };
    let borrowable = record.get("borrowable").and_then(Value::as_bool);
    let reason = reason(record.get("reason"));
    let mode = mode(record.get("mode"));
    let idle_minutes =
        integer_in_range(record.get("idleMinutes"), IDLE_MINUTES_MIN as f64, IDLE_MINUTES_MAX as f64);
    let fallback = record.get("fallback").and_then(Value::as_bool);
    let (Some(borrowable), Some(reason), Some(mode), Some(idle_minutes), Some(fallback)) =
        (borrowable, reason, mode, idle_minutes, fallback)
    else {
        return invalid();
    };
    let hours = decode_hours(record.get("hours"))?;
    let accounts = decode_accounts(record.get("accounts"))?;
    let pools = list(record.get("pools"), PROVIDER_LIMIT)?.iter().map(decode_pool).collect::<Res<Vec<_>>>()?;
    Ok(json!({
        "borrowable": borrowable,
        "reason": reason,
        "mode": mode,
        "idleMinutes": idle_minutes,
        "hours": hours.map_or(Value::Null, Hours::to_value),
        "fallback": fallback,
        "accounts": accounts,
        "pools": pools,
    }))
}

fn decode_member(value: &Value) -> Res {
    let Some(record) = record(value) else { return invalid() };
    let (Some(member_id), Some(name), Some(fallback)) = (
        identifier(record.get("memberId")),
        bounded_string(record.get("name"), NAME_LIMIT),
        record.get("fallback").and_then(Value::as_bool),
    ) else {
        return invalid();
    };
    let accounts = decode_accounts(record.get("accounts"))?;
    let running = list(record.get("runningAgentIds"), AGENT_LIMIT)?
        .iter()
        .map(|item| identifier(Some(item)).map(|id| Value::String(id.to_string())).ok_or_else(|| INVALID.to_string()))
        .collect::<Res<Vec<_>>>()?;
    Ok(json!({
        "memberId": member_id,
        "name": name,
        "fallback": fallback,
        "accounts": accounts,
        "runningAgentIds": running,
    }))
}

fn nullable_count(value: Option<&Value>) -> Res<Value> {
    match value {
        Some(Value::Null) => Ok(Value::Null),
        other => integer_in_range(other, 0.0, MAX_SAFE_INTEGER).map(Value::from).ok_or_else(|| INVALID.to_string()),
    }
}

/// `decodeHostBorrowOverview(value)`.
pub fn decode_overview(value: &Value) -> Res {
    let Some(record) = record(value) else { return invalid() };
    let (Some(borrowable), Some(rule_chosen), Some(reason)) = (
        record.get("borrowable").and_then(Value::as_bool),
        record.get("ruleChosen").and_then(Value::as_bool),
        reason(record.get("reason")),
    ) else {
        return invalid();
    };
    let idle_seconds = nullable_count(record.get("idleSeconds"))?;
    let paused_until = nullable_count(record.get("pausedUntil"))?;
    let settings = decode_settings(record.get("settings").unwrap_or(&Value::Null))?;
    let members = list(record.get("members"), MEMBER_LIMIT)?.iter().map(decode_member).collect::<Res<Vec<_>>>()?;
    Ok(json!({
        "settings": settings.to_value(),
        "ruleChosen": rule_chosen,
        "borrowable": borrowable,
        "reason": reason,
        "idleSeconds": idle_seconds,
        "pausedUntil": paused_until,
        "members": members,
    }))
}

/// `decodeHostBorrowStopResult(value)`.
pub fn decode_stop_result(value: &Value) -> Res {
    let stopped = record(value).and_then(|record| integer_in_range(record.get("stopped"), 0.0, MAX_SAFE_INTEGER));
    stopped.map(|stopped| json!({ "stopped": stopped })).ok_or_else(|| INVALID.to_string())
}

/// `PersonPoolInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct PoolInput {
    pub provider: String,
    pub enabled: bool,
    /// `PersonPoolRule | null`.
    pub rule: Value,
}

impl PoolInput {
    pub fn to_value(&self) -> Value {
        json!({ "provider": self.provider, "enabled": self.enabled, "rule": self.rule })
    }
}

/// `parsePersonPoolInput(value)`.
pub fn parse_pool_input(value: &Value) -> Res<PoolInput> {
    let Some(record) = record(value) else { return invalid() };
    match (provider(record.get("provider")), record.get("enabled").and_then(Value::as_bool)) {
        (Some(provider), Some(enabled)) => {
            Ok(PoolInput { provider: provider.to_string(), enabled, rule: decode_rule(record.get("rule"))? })
        }
        _ => invalid(),
    }
}

/// `HostBorrowAccountInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInput {
    pub provider: String,
    pub account_id: String,
}

impl AccountInput {
    pub fn to_value(&self) -> Value {
        json!({ "provider": self.provider, "accountId": self.account_id })
    }
}

/// `parseHostBorrowAccountInput(value)`.
pub fn parse_account_input(value: &Value) -> Res<AccountInput> {
    let Some(record) = record(value) else { return invalid() };
    let account_id = record.get("accountId").and_then(Value::as_str).filter(|id| is_provider_account_id(id));
    match (provider(record.get("provider")), account_id) {
        (Some(provider), Some(account_id)) => {
            Ok(AccountInput { provider: provider.to_string(), account_id: account_id.to_string() })
        }
        _ => invalid(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_wrap_around_midnight() {
        let night = Hours { start: 22 * 60, end: 6 * 60 };
        assert!(minutes_in_hours(night, 23 * 60));
        assert!(minutes_in_hours(night, 0));
        assert!(!minutes_in_hours(night, 6 * 60));
        let day = Hours { start: 9 * 60, end: 17 * 60 };
        assert!(minutes_in_hours(day, 9 * 60));
        assert!(!minutes_in_hours(day, 17 * 60));
    }

    #[test]
    fn settings_keep_the_first_of_each_fallback_member() {
        let settings = decode_settings(&json!({"mode": "always", "idleMinutes": 5.0, "fallback": ["b", "a", "b"]}));
        let settings = settings.unwrap();
        assert_eq!(settings.fallback, ["b", "a"]);
        assert_eq!(settings.to_value(), json!({"mode": "always", "idleMinutes": 5, "hours": null, "fallback": ["b", "a"]}));
        assert!(decode_settings(&json!({"mode": "always", "idleMinutes": 0, "fallback": []})).is_err());
        assert!(decode_settings(&json!({"mode": "idle", "idleMinutes": 1, "fallback": [""]})).is_err());
        assert!(decode_settings(&json!({"mode": "idle", "idleMinutes": 1, "hours": {"start": 5, "end": 5}, "fallback": []})).is_err());
    }

    #[test]
    fn account_ids_are_default_or_added_ids() {
        assert!(is_provider_account_id("default"));
        assert!(is_provider_account_id("a0123456789abcdef"));
        assert!(!is_provider_account_id("a0123456789ABCDEF"));
        assert!(!is_claimed_account_id("default"));
    }
}
