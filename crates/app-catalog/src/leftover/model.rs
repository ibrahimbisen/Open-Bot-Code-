//! `leftover-model.ts`: the accounts and windows of the leftover limits, and the rule checks.
use serde_json::{Map, Value, json};

use crate::js::number_value;

/// `DEFAULT_PROVIDER_ACCOUNT_ID`.
pub const DEFAULT_ACCOUNT_ID: &str = "default";
/// `CLAUDE_API_KEY_ACCOUNT_ID`.
const CLAUDE_API_KEY_ACCOUNT_ID: &str = "a0000000000000001";
const SHORT_WINDOW_MINUTES: f64 = 24.0 * 60.0;
const SAME_WINDOW_SECONDS: f64 = 60.0 * 60.0;

/// `AGENT_PROVIDERS`.
pub const AGENT_PROVIDERS: &[&str] = &[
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

/// `isAgentProvider(value)`.
pub fn is_agent_provider(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| AGENT_PROVIDERS.contains(&text))
}

/// `LeftoverAccountRef`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRef {
    pub provider: String,
    pub account_id: String,
}

impl AccountRef {
    pub fn new(provider: &str, account_id: &str) -> Self {
        Self { provider: provider.to_owned(), account_id: account_id.to_owned() }
    }

    /// `accountKey(account)`.
    pub fn key(&self) -> String {
        format!("{}:{}", self.provider, self.account_id)
    }
}

/// `LeftoverWindow`.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub left_percent: f64,
    pub resets_at: Option<f64>,
    pub window_minutes: Option<Value>,
}

impl Window {
    pub fn to_value(&self) -> Value {
        let mut window = json!({
            "leftPercent": number_value(self.left_percent),
            "resetsAt": self.resets_at.map_or(Value::Null, number_value),
        });
        if let Some(minutes) = &self.window_minutes {
            window["windowMinutes"] = minutes.clone();
        }
        window
    }
}

/// `LeftoverAccount`.
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub provider: String,
    pub account_id: String,
    pub label: Option<String>,
    pub five_hour: Option<Window>,
    pub weekly: Option<Window>,
    pub matches_rule: bool,
}

impl Account {
    pub fn reference(&self) -> AccountRef {
        AccountRef::new(&self.provider, &self.account_id)
    }

    pub fn to_value(&self) -> Value {
        json!({
            "provider": self.provider,
            "accountId": self.account_id,
            "label": self.label,
            "fiveHour": self.five_hour.as_ref().map_or(Value::Null, Window::to_value),
            "weekly": self.weekly.as_ref().map_or(Value::Null, Window::to_value),
            "matchesRule": self.matches_rule,
        })
    }
}

/// The rule fields of `LeftoverSettings`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    pub min_left_percent: f64,
    pub reset_within_hours: f64,
    pub floor_percent: f64,
}

impl Rule {
    pub fn of(settings: &Value) -> Self {
        let number = |key: &str| settings.get(key).and_then(Value::as_f64).unwrap_or(0.0);
        Self {
            min_left_percent: number("minLeftPercent"),
            reset_within_hours: number("resetWithinHours"),
            floor_percent: number("floorPercent"),
        }
    }
}

/// `sameAccount(left, right)`.
pub fn same_account(left: &AccountRef, right: &AccountRef) -> bool {
    left == right
}

/// `limitAccount(limit)`.
pub fn limit_account(limit: &Value) -> Option<AccountRef> {
    let provider = limit.get("id");
    if !is_agent_provider(provider) || limit.get("readFailed").is_some_and(truthy) {
        return None;
    }
    let provider = provider.and_then(Value::as_str)?;
    let account_id = match limit.get("accountId") {
        None | Some(Value::Null) => DEFAULT_ACCOUNT_ID.to_owned(),
        Some(Value::String(id)) => id.clone(),
        Some(other) => js_string(other),
    };
    if provider == "claude" && account_id == CLAUDE_API_KEY_ACCOUNT_ID {
        return None;
    }
    Some(AccountRef { provider: provider.to_owned(), account_id })
}

/// JavaScript truthiness of a JSON value.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// `Math.round`.
pub fn js_round(value: f64) -> f64 {
    let floor = value.floor();
    if value - floor >= 0.5 { floor + 1.0 } else { floor }
}

fn window_minutes(window: &Value) -> Option<f64> {
    window.get("windowDurationMins").and_then(Value::as_f64)
}

/// `window.windowDurationMins !== null` (a missing value is `undefined`, so it counts).
fn is_timed(window: &Value) -> bool {
    !matches!(window.get("windowDurationMins"), Some(Value::Null))
}

/// `leftoverWindow(window, nowSeconds)`.
fn leftover_window(window: &Value, now_seconds: f64) -> Window {
    let resets_at = window.get("resetsAt").and_then(Value::as_f64);
    let reset = resets_at.is_some_and(|at| at <= now_seconds);
    let used = window.get("usedPercent").and_then(Value::as_f64).unwrap_or(f64::NAN);
    let left = if reset { 100.0 } else { js_round(100.0 - used) };
    Window {
        left_percent: js_min(100.0, js_max(0.0, left)),
        resets_at: if reset { None } else { resets_at },
        window_minutes: match window.get("windowDurationMins") {
            None => None,
            Some(value) => Some(value.clone()),
        },
    }
}

fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
}

fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) }
}

/// `limitWindows(limit, nowSeconds)`: the five-hour and the weekly window.
pub fn limit_windows(limit: &Value, now_seconds: f64) -> (Option<Window>, Option<Window>) {
    let slot = |key: &str| limit.get(key).filter(|window| !window.is_null());
    let windows: Vec<&Value> = [slot("primary"), slot("secondary"), slot("tertiary")].into_iter().flatten().collect();
    let timed: Vec<&Value> = windows.iter().copied().filter(|window| is_timed(window)).collect();
    let minutes = |window: &&Value| window_minutes(window).unwrap_or(0.0);
    let mut short: Vec<&Value> = timed.iter().copied().filter(|window| minutes(window) <= SHORT_WINDOW_MINUTES).collect();
    let mut long: Vec<&Value> = timed.iter().copied().filter(|window| minutes(window) > SHORT_WINDOW_MINUTES).collect();
    short.sort_by(|left, right| minutes(left).total_cmp(&minutes(right)));
    long.sort_by(|left, right| minutes(right).total_cmp(&minutes(left)));
    let five_hour = short.first().copied().or_else(|| if timed.is_empty() { slot("primary") } else { None });
    let weekly = long.first().copied().or_else(|| if timed.is_empty() { slot("secondary") } else { None });
    (five_hour.map(|window| leftover_window(window, now_seconds)), weekly.map(|window| leftover_window(window, now_seconds)))
}

/// `ruleWindow(account)`: the weekly window, else the five-hour one.
pub fn rule_window(account: &Account) -> Option<&Window> {
    account.weekly.as_ref().or(account.five_hour.as_ref())
}

/// `matchesRule(account, settings, nowSeconds)`.
pub fn matches_rule(account: &Account, rule: &Rule, now_seconds: f64) -> bool {
    let Some(window) = rule_window(account) else { return false };
    let Some(resets_at) = window.resets_at else { return false };
    let until_reset = resets_at - now_seconds;
    window.left_percent > rule.min_left_percent && until_reset > 0.0 && until_reset <= rule.reset_within_hours * 3600.0
}

/// `leastLeft(account)`.
fn least_left(account: &Account) -> Option<f64> {
    let lefts: Vec<f64> = [&account.five_hour, &account.weekly].into_iter().flatten().map(|w| w.left_percent).collect();
    lefts.into_iter().reduce(js_min)
}

/// `aboveFloor(account, settings)`.
pub fn above_floor(account: &Account, rule: &Rule) -> bool {
    least_left(account).is_some_and(|left| left >= rule.floor_percent)
}

/// `newResetWindow(remindedFor, resetsAt)`.
pub fn new_reset_window(reminded_for: Option<f64>, resets_at: f64) -> bool {
    reminded_for.is_none_or(|before| (before - resets_at).abs() > SAME_WINDOW_SECONDS)
}

/// The JSON keys of a record, as `Object.entries` lists them (array-index keys first, then insertion order).
pub fn entries(map: &Map<String, Value>) -> Vec<(&str, &Value)> {
    codebot_catalog::js_ordered(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_follow_the_contract() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/contracts/src/agent-providers.ts");
        let source = std::fs::read_to_string(path).unwrap();
        let start = source.find("export const AGENT_PROVIDERS = [").unwrap();
        let list = &source[start..];
        let list = &list[list.find('[').unwrap() + 1..list.find(']').unwrap()];
        let names: Vec<&str> =
            list.split(',').map(|name| name.trim().trim_matches('"')).filter(|name| !name.is_empty()).collect();
        assert_eq!(names, AGENT_PROVIDERS);
    }

    #[test]
    fn windows_are_picked_and_rounded_as_in_typescript() {
        let limit = json!({
            "id": "codex",
            "primary": { "usedPercent": 12.5, "windowDurationMins": 300, "resetsAt": 1000 },
            "secondary": { "usedPercent": 40.4, "windowDurationMins": 10080, "resetsAt": 5000 },
        });
        let (five, weekly) = limit_windows(&limit, 100.0);
        assert_eq!(five.unwrap().to_value(), json!({ "leftPercent": 88, "resetsAt": 1000, "windowMinutes": 300 }));
        assert_eq!(weekly.unwrap().to_value(), json!({ "leftPercent": 60, "resetsAt": 5000, "windowMinutes": 10080 }));
        let reset = json!({ "id": "codex", "primary": { "usedPercent": 99, "windowDurationMins": null, "resetsAt": 50 },
            "secondary": null });
        let (five, weekly) = limit_windows(&reset, 100.0);
        assert_eq!(five.unwrap().to_value(), json!({ "leftPercent": 100, "resetsAt": null, "windowMinutes": null }));
        assert!(weekly.is_none());
        assert_eq!(js_round(0.499_999_999_999_999_94), 0.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(limit_account(&json!({ "id": "claude", "accountId": "a0000000000000001" })), None);
        assert_eq!(limit_account(&json!({ "id": "nope" })), None);
        assert_eq!(limit_account(&json!({ "id": "grok", "readFailed": true })), None);
        assert_eq!(limit_account(&json!({ "id": "grok" })), Some(AccountRef::new("grok", "default")));
        assert!(new_reset_window(None, 1.0));
        assert!(!new_reset_window(Some(3600.0), 1.0));
        assert!(new_reset_window(Some(3602.0), 1.0));
    }
}
