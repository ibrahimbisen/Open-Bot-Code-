//! The host preference files (their kinds: file name, default, decoder of the file) and the payload decoders of the
//! hostAdmin channels, with the texts of the TypeScript decoders. Sources: the stores of src/main
//! (`*-preference-store.ts`, `advanced-features-store.ts`, `browser-switch-store.ts`, `browser-tab-limit-store.ts`,
//! `machine-alerts.ts`), the contracts (`packages/contracts/src/ipc-*.ts`) and the parsers of
//! `host-admin-handlers.ts`, `app-inputs.ts` and `server-inputs.ts`.
use serde_json::{Map, Value, json};

use crate::fail::{Failure, Outcome};
use crate::store::Kind;
use crate::texts;
use crate::values::{
    boolean, field, int, integer, integer_in_range, js_length, one_of, one_of_numbers, record, safe_integer, string,
};

pub const SERVER_TIMEZONE_FILE: &str = "codebot-server-timezone-v1.json";
pub const SERVER_PERSONALITY_FILE: &str = "codebot-server-personality-v1.json";
pub const HOST_TURN_LIMITS_FILE: &str = "codebot-host-turn-limits-v1.json";
pub const AGENT_MEMORY_LIMIT_FILE: &str = "codebot-agent-memory-limit-v1.json";
pub const MEMORY_REVIEW_FILE: &str = "codebot-memory-review-v1.json";
pub const SKILL_LEARNING_FILE: &str = "codebot-skill-learning-v1.json";
pub const BROWSING_MEMORY_FILE: &str = "codebot-browsing-memory-v1.json";
pub const PROMPT_CACHE_TTL_FILE: &str = "codebot-prompt-cache-ttl-v1.json";
pub const CLAUDE_USER_SETUP_FILE: &str = "codebot-claude-user-setup-v1.json";
pub const CLAUDE_CHROME_FILE: &str = "codebot-claude-chrome-v1.json";
pub const CACHE_EXPIRY_COMPACTION_FILE: &str = "codebot-cache-expiry-compaction-v1.json";
pub const CLAUDE_COMPACT_WINDOW_FILE: &str = "codebot-claude-compact-window-v1.json";
pub const ADVANCED_FEATURES_FILE: &str = "codebot-advanced-features-v1.json";
pub const BROWSER_SWITCH_FILE: &str = "codebot-browser-switch-v1.json";
pub const BROWSER_TAB_LIMIT_FILE: &str = "codebot-browser-tab-limit-v1.json";
pub const MACHINE_ALERTS_FILE: &str = "codebot-machine-alerts-v1.json";

/// `RESPONSE_STYLES`; `DEFAULT_RESPONSE_STYLE` and `LEGACY_RESPONSE_STYLE` are `classic`.
pub const RESPONSE_STYLES: [&str; 2] = ["natural", "classic"];
pub const LEGACY_RESPONSE_STYLE: &str = "classic";
/// `HOST_TURN_LIMIT_MAX`, `AUTOMATIC_TURN_LIMIT_MAX`, `HOST_AGENT_TASK_LIMIT_MAX`, `AGENT_TASK_LIMIT_DEFAULT`.
pub const HOST_TURN_LIMIT_MAX: i64 = 128;
pub const AUTOMATIC_TURN_LIMIT_MAX: i64 = 1_024;
pub const HOST_AGENT_TASK_LIMIT_MAX: i64 = 64;
pub const AGENT_TASK_LIMIT_DEFAULT: i64 = 4;
/// `AGENT_MEMORY_LIMITS` (`INPUT_LIMITS.agentMemories` is 64), `DEFAULT_AGENT_MEMORY_LIMIT`.
pub const AGENT_MEMORY_LIMITS: [i64; 4] = [64, 128, 256, 512];
pub const DEFAULT_AGENT_MEMORY_LIMIT: i64 = 256;
/// `MEMORY_REVIEW_INTERVALS`, `DEFAULT_MEMORY_REVIEW_INTERVAL`.
pub const MEMORY_REVIEW_INTERVALS: [i64; 4] = [0, 10, 20, 40];
pub const DEFAULT_MEMORY_REVIEW_INTERVAL: i64 = 20;
/// `SKILL_LEARNING_MODES`, `DEFAULT_SKILL_LEARNING_MODE`.
pub const SKILL_LEARNING_MODES: [&str; 3] = ["automatic", "ask", "off"];
/// `PROMPT_CACHE_TTLS`; the default is `5m`.
pub const PROMPT_CACHE_TTLS: [&str; 2] = ["5m", "1h"];
/// `CLAUDE_COMPACT_WINDOW_MIN_TOKENS`, `CLAUDE_COMPACT_WINDOW_MAX_TOKENS`.
pub const CLAUDE_COMPACT_WINDOW_MIN_TOKENS: i64 = 100_000;
pub const CLAUDE_COMPACT_WINDOW_MAX_TOKENS: i64 = 1_000_000;
/// `ADVANCED_FEATURE_IDS` and `DEFAULT_ADVANCED_FEATURES` (only `remoteDesktop` is on).
pub const ADVANCED_FEATURE_IDS: [&str; 6] =
    ["routines", "channels", "marketplace", "chatApps", "computerUse", "remoteDesktop"];
/// `BROWSER_AGENT_TAB_LIMIT_MIN`, `BROWSER_AGENT_TAB_LIMIT_MAX`; the default is 3.
pub const BROWSER_AGENT_TAB_LIMIT_MIN: i64 = 1;
pub const BROWSER_AGENT_TAB_LIMIT_MAX: i64 = 20;
/// `MACHINE_ALERT_LEVEL_MIN`, `MACHINE_ALERT_LEVEL_MAX`.
pub const MACHINE_ALERT_LEVEL_MIN: i64 = 50;
pub const MACHINE_ALERT_LEVEL_MAX: i64 = 99;
/// `UPDATE_RESTART_MODES`.
pub const UPDATE_RESTART_MODES: [&str; 2] = ["when-idle", "now"];

/// `parsed.version === 1` of an object.
fn versioned(parsed: &Value) -> Option<&Map<String, Value>> {
    let fields = record(parsed)?;
    (fields.get("version").and_then(integer) == Some(1.0)).then_some(fields)
}

fn get<'a>(fields: &'a Map<String, Value>, name: &str) -> &'a Value {
    fields.get(name).unwrap_or(&Value::Null)
}

/// `validTimezone(value)`: `new Intl.DateTimeFormat("en", { timeZone: value })` accepts the name.
pub fn valid_timezone(value: &str) -> bool {
    codebot_workflows::zone::is_valid(value)
}

/// `localTimezone()`: `Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"` of a JS engine started now (`TZ`,
/// else the system setting).
pub fn local_timezone() -> String {
    jiff::tz::TimeZone::system()
        .iana_name()
        .and_then(codebot_workflows::zone::resolved_name)
        .unwrap_or_else(|| "UTC".to_owned())
}

pub fn is_host_turn_limit(value: &Value) -> Option<Value> {
    if value.as_str() == Some("unlimited") {
        return Some(value.clone());
    }
    integer_in_range(value, 1, HOST_TURN_LIMIT_MAX).map(int)
}

pub fn is_host_agent_task_limit(value: &Value) -> Option<Value> {
    integer_in_range(value, 1, HOST_AGENT_TASK_LIMIT_MAX).map(int)
}

pub fn is_automatic_turn_limit(value: &Value) -> Option<Value> {
    integer_in_range(value, 1, AUTOMATIC_TURN_LIMIT_MAX).map(int)
}

/// `isClaudeCompactWindowTokens`: null, or a safe integer from 100,000 to 1,000,000.
pub fn claude_compact_window_tokens(value: &Value) -> Option<Value> {
    if value.is_null() {
        return Some(Value::Null);
    }
    safe_integer(value)
        .filter(|n| (CLAUDE_COMPACT_WINDOW_MIN_TOKENS..=CLAUDE_COMPACT_WINDOW_MAX_TOKENS).contains(n))
        .map(int)
}

/// `isBrowserAgentTabLimit`.
pub fn browser_agent_tab_limit(value: &Value) -> Option<i64> {
    integer_in_range(value, BROWSER_AGENT_TAB_LIMIT_MIN, BROWSER_AGENT_TAB_LIMIT_MAX)
}

fn machine_alert_level(value: &Value) -> Option<i64> {
    safe_integer(value).filter(|n| *n >= 0 && (MACHINE_ALERT_LEVEL_MIN..=MACHINE_ALERT_LEVEL_MAX).contains(n))
}

/// `decodeMachineAlertSettings` (ipc-machine-resources.ts).
pub fn decode_machine_alert_settings(value: &Value) -> Result<Value, String> {
    let invalid = || "Invalid machine alert settings.".to_owned();
    let fields = record(value).ok_or_else(invalid)?;
    let disk = machine_alert_level(get(fields, "diskPercent")).ok_or_else(invalid)?;
    let memory = machine_alert_level(get(fields, "memoryPercent")).ok_or_else(invalid)?;
    let cpu = machine_alert_level(get(fields, "cpuPercent")).ok_or_else(invalid)?;
    let member = match fields.get("responsibleMemberId") {
        Some(Value::Null) => Value::Null,
        Some(Value::String(id)) if !id.is_empty() && js_length(id) <= 128 => Value::String(id.clone()),
        _ => return Err(invalid()),
    };
    Ok(json!({ "diskPercent": disk, "memoryPercent": memory, "cpuPercent": cpu, "responsibleMemberId": member }))
}

/// `normalizeAdvancedFeatures`: the defaults with every boolean of `value` for a feature.
pub fn normalize_advanced_features(value: &Value) -> Map<String, Value> {
    let source = record(value);
    let mut next = Map::new();
    for id in ADVANCED_FEATURE_IDS {
        let chosen = source.and_then(|fields| fields.get(id)).and_then(boolean);
        next.insert(id.into(), Value::Bool(chosen.unwrap_or(id == "remoteDesktop")));
    }
    next
}

fn default_advanced_features() -> Value {
    let mut stored = normalize_advanced_features(&Value::Null);
    stored.insert("remoteDesktopChosen".into(), Value::Bool(false));
    Value::Object(stored)
}

/// `decodeStoredAdvancedFeatures`: the remote desktop switch keeps its default until the user chose it.
fn decode_advanced_features(parsed: &Value) -> Option<Value> {
    let fields = versioned(parsed)?;
    let mut settings = normalize_advanced_features(parsed);
    let chosen = fields.get("remoteDesktopChosen") == Some(&Value::Bool(true));
    if !chosen {
        settings.insert("remoteDesktop".into(), Value::Bool(true));
    }
    settings.insert("remoteDesktopChosen".into(), Value::Bool(chosen));
    Some(Value::Object(settings))
}

/// `withoutChoiceMarker`.
pub fn without_choice_marker(stored: &Value) -> Value {
    let mut settings = stored.as_object().cloned().unwrap_or_default();
    settings.shift_remove("remoteDesktopChosen");
    Value::Object(settings)
}

fn enabled_file(parsed: &Value) -> Option<Value> {
    let enabled = boolean(get(versioned(parsed)?, "enabled"))?;
    Some(json!({ "enabled": enabled }))
}

pub static SERVER_TIMEZONE: Kind = Kind {
    file: SERVER_TIMEZONE_FILE,
    default: || json!({ "timezone": null }),
    decode: |parsed| {
        let zone = string(get(versioned(parsed)?, "timezone")).filter(|zone| valid_timezone(zone))?;
        Some(json!({ "timezone": zone }))
    },
};

pub static SERVER_PERSONALITY: Kind = Kind {
    file: SERVER_PERSONALITY_FILE,
    default: || json!({ "responseStyle": LEGACY_RESPONSE_STYLE }),
    decode: |parsed| {
        let style = one_of(&RESPONSE_STYLES, get(versioned(parsed)?, "responseStyle"))?;
        Some(json!({ "responseStyle": style }))
    },
};

pub static HOST_TURN_LIMITS: Kind = Kind {
    file: HOST_TURN_LIMITS_FILE,
    default: || json!({ "turnLimit": null, "agentTaskLimit": null }),
    decode: |parsed| {
        let fields = versioned(parsed)?;
        Some(json!({
            "turnLimit": is_host_turn_limit(get(fields, "turnLimit")).unwrap_or(Value::Null),
            "agentTaskLimit": is_host_agent_task_limit(get(fields, "agentTaskLimit")).unwrap_or(Value::Null),
        }))
    },
};

pub static AGENT_MEMORY_LIMIT: Kind = Kind {
    file: AGENT_MEMORY_LIMIT_FILE,
    default: || json!({ "limit": DEFAULT_AGENT_MEMORY_LIMIT }),
    decode: |parsed| {
        let limit = one_of_numbers(&AGENT_MEMORY_LIMITS, get(versioned(parsed)?, "limit"))?;
        Some(json!({ "limit": limit }))
    },
};

pub static MEMORY_REVIEW: Kind = Kind {
    file: MEMORY_REVIEW_FILE,
    default: || json!({ "interval": DEFAULT_MEMORY_REVIEW_INTERVAL }),
    decode: |parsed| {
        let interval = one_of_numbers(&MEMORY_REVIEW_INTERVALS, get(versioned(parsed)?, "interval"))?;
        Some(json!({ "interval": interval }))
    },
};

pub static SKILL_LEARNING: Kind = Kind {
    file: SKILL_LEARNING_FILE,
    default: || json!({ "mode": "automatic" }),
    decode: |parsed| {
        let mode = one_of(&SKILL_LEARNING_MODES, get(versioned(parsed)?, "mode"))?;
        Some(json!({ "mode": mode }))
    },
};

pub static BROWSING_MEMORY: Kind =
    Kind { file: BROWSING_MEMORY_FILE, default: || json!({ "enabled": false }), decode: enabled_file };

pub static PROMPT_CACHE_TTL: Kind = Kind {
    file: PROMPT_CACHE_TTL_FILE,
    default: || json!({ "ttl": "5m" }),
    decode: |parsed| {
        let ttl = one_of(&PROMPT_CACHE_TTLS, get(versioned(parsed)?, "ttl"))?;
        Some(json!({ "ttl": ttl }))
    },
};

pub static CLAUDE_USER_SETUP: Kind =
    Kind { file: CLAUDE_USER_SETUP_FILE, default: || json!({ "enabled": false }), decode: enabled_file };

pub static CLAUDE_CHROME: Kind =
    Kind { file: CLAUDE_CHROME_FILE, default: || json!({ "enabled": true }), decode: enabled_file };

pub static CACHE_EXPIRY_COMPACTION: Kind =
    Kind { file: CACHE_EXPIRY_COMPACTION_FILE, default: || json!({ "enabled": true }), decode: enabled_file };

/// `createProjectScaffoldPreferenceStore`: the file of `codebot_workflows::scaffold` (the agent host reads it by path).
pub static PROJECT_SCAFFOLD: Kind = Kind {
    file: codebot_workflows::scaffold::PREFERENCE_FILE,
    default: || codebot_workflows::scaffold::ScaffoldSetting::default().to_value(),
    decode: |parsed| {
        versioned(parsed)?;
        codebot_workflows::scaffold::ScaffoldSetting::decode(parsed).ok().map(|setting| setting.to_value())
    },
};

pub static CLAUDE_COMPACT_WINDOW: Kind = Kind {
    file: CLAUDE_COMPACT_WINDOW_FILE,
    default: || json!({ "tokens": null }),
    decode: |parsed| {
        let fields = versioned(parsed)?;
        let tokens = claude_compact_window_tokens(fields.get("tokens")?)?;
        Some(json!({ "tokens": tokens }))
    },
};

pub static ADVANCED_FEATURES: Kind =
    Kind { file: ADVANCED_FEATURES_FILE, default: default_advanced_features, decode: decode_advanced_features };

pub static BROWSER_SWITCH: Kind =
    Kind { file: BROWSER_SWITCH_FILE, default: || json!({ "enabled": true }), decode: enabled_file };

pub static BROWSER_TAB_LIMIT: Kind = Kind {
    file: BROWSER_TAB_LIMIT_FILE,
    default: || json!({ "limit": 3 }),
    decode: |parsed| {
        let limit = browser_agent_tab_limit(get(versioned(parsed)?, "limit"))?;
        Some(json!({ "limit": limit }))
    },
};

pub static MACHINE_ALERTS: Kind = Kind {
    file: MACHINE_ALERTS_FILE,
    default: || json!({ "diskPercent": 90, "memoryPercent": 90, "cpuPercent": 95, "responsibleMemberId": null }),
    decode: |parsed| {
        versioned(parsed)?;
        decode_machine_alert_settings(parsed).ok()
    },
};

/// `hostAgentMemoryLimit(preference)`.
pub fn host_agent_memory_limit(preference: &Value) -> Value {
    json!({ "limit": preference.get("limit").cloned().unwrap_or(Value::Null), "choices": AGENT_MEMORY_LIMITS })
}

/// `hostMemoryReview(preference)`.
pub fn host_memory_review(preference: &Value) -> Value {
    json!({ "interval": preference.get("interval").cloned().unwrap_or(Value::Null), "choices": MEMORY_REVIEW_INTERVALS })
}

/// `hostSkillLearning(preference)`.
pub fn host_skill_learning(preference: &Value) -> Value {
    json!({ "mode": preference.get("mode").cloned().unwrap_or(Value::Null), "choices": SKILL_LEARNING_MODES })
}

/// `hostBrowsingMemory(preference)`.
pub fn host_browsing_memory(preference: &Value) -> Value {
    json!({ "enabled": preference.get("enabled").cloned().unwrap_or(Value::Null) })
}

fn invalid<T>(message: &str) -> Outcome<T> {
    Err(Failure::invalid(message))
}

/// `parseServerTimezone`.
pub fn parse_server_timezone(value: &Value) -> Outcome<Value> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(zone) if js_length(zone) <= 128 && valid_timezone(zone) => Ok(value.clone()),
        _ => invalid(texts::TIMEZONE_INVALID),
    }
}

fn nullable_limit(value: Option<&Value>, valid: fn(&Value) -> Option<Value>) -> Outcome<Value> {
    match value {
        Some(Value::Null) => Ok(Value::Null),
        Some(value) => valid(value).map_or_else(|| invalid("Invalid turn limit."), Ok),
        None => invalid("Invalid turn limit."),
    }
}

/// `parseHostTurnLimitsInput`.
pub fn parse_host_turn_limits_input(value: &Value) -> Outcome<Value> {
    let Some(fields) = record(value) else { return invalid("Invalid turn limit.") };
    let turn_limit = nullable_limit(fields.get("turnLimit"), is_host_turn_limit)?;
    let agent_task_limit = nullable_limit(fields.get("agentTaskLimit"), is_host_agent_task_limit)?;
    Ok(json!({ "turnLimit": turn_limit, "agentTaskLimit": agent_task_limit }))
}

/// `parseServerPersonality`.
pub fn parse_server_personality(value: &Value) -> Outcome<Value> {
    let style = record(value).and_then(|fields| field(fields, "responseStyle")).and_then(|v| one_of(&RESPONSE_STYLES, v));
    style.map(|style| json!({ "responseStyle": style })).ok_or_else(|| Failure::invalid(texts::PERSONALITY_INVALID))
}

/// `parseMemoryLimitCount`: a safe integer above 0.
pub fn parse_memory_limit_count(value: &Value) -> Outcome<i64> {
    safe_integer(value).filter(|n| *n > 0).ok_or_else(|| Failure::invalid("Agent memory limit is required."))
}

/// `parseMemoryReviewCount`: a safe integer from 0.
pub fn parse_memory_review_count(value: &Value) -> Outcome<i64> {
    safe_integer(value).filter(|n| *n >= 0).ok_or_else(|| Failure::invalid("Memory review interval is required."))
}

/// `parseSkillLearningText`: a text of 1 to 32 characters.
pub fn parse_skill_learning_text(value: &Value) -> Outcome<String> {
    match value {
        Value::String(text) if !text.is_empty() && js_length(text) <= 32 => Ok(text.clone()),
        _ => invalid("Skill learning mode is required."),
    }
}

fn parse_boolean(value: &Value, message: &str) -> Outcome<bool> {
    boolean(value).ok_or_else(|| Failure::invalid(message))
}

/// `parseBrowsingMemoryEnabled`.
pub fn parse_browsing_memory_enabled(value: &Value) -> Outcome<bool> {
    parse_boolean(value, "Browsing memory setting is required.")
}

/// `parsePromptCacheTtl`.
pub fn parse_prompt_cache_ttl(value: &Value) -> Outcome<String> {
    one_of(&PROMPT_CACHE_TTLS, value).map(str::to_owned).ok_or_else(|| Failure::invalid("Prompt cache time is required."))
}

/// `parseClaudeUserSetup`.
pub fn parse_claude_user_setup(value: &Value) -> Outcome<bool> {
    parse_boolean(value, "Invalid Claude setup setting.")
}

/// `parseClaudeChrome`.
pub fn parse_claude_chrome(value: &Value) -> Outcome<bool> {
    parse_boolean(value, "Invalid Claude in Chrome setting.")
}

/// `parseCacheExpiryCompaction`.
pub fn parse_cache_expiry_compaction(value: &Value) -> Outcome<bool> {
    parse_boolean(value, "Invalid cache expiry compaction setting.")
}

/// `decodeProjectScaffoldSetting`.
pub fn parse_project_scaffold(value: &Value) -> Outcome<codebot_workflows::scaffold::ScaffoldSetting> {
    codebot_workflows::scaffold::ScaffoldSetting::decode(value).map_err(Failure::invalid)
}

/// `parseClaudeCompactWindow`.
pub fn parse_claude_compact_window(value: &Value) -> Outcome<Value> {
    claude_compact_window_tokens(value).ok_or_else(|| Failure::invalid("Invalid Claude compaction size."))
}

/// `parseBrowserSwitch`.
pub fn parse_browser_switch(value: &Value) -> Outcome<bool> {
    parse_boolean(value, "Browser setting is required.")
}

/// `parseBrowserTabLimit`.
pub fn parse_browser_tab_limit(value: &Value) -> Outcome<i64> {
    browser_agent_tab_limit(value).ok_or_else(|| Failure::invalid("Browser tab limit is invalid."))
}

/// `decodeSetAdvancedFeatureInput`: `(feature, enabled)`.
pub fn decode_set_advanced_feature_input(value: &Value) -> Outcome<(String, bool)> {
    let fields = record(value).ok_or_else(|| Failure::invalid("Invalid advanced feature change."))?;
    let feature = fields.get("feature").and_then(|v| one_of(&ADVANCED_FEATURE_IDS, v));
    let enabled = fields.get("enabled").and_then(boolean);
    match (feature, enabled) {
        (Some(feature), Some(enabled)) => Ok((feature.to_owned(), enabled)),
        _ => invalid("Invalid advanced feature change."),
    }
}

/// `decodeMachineAlertSettings` as a payload decoder.
pub fn parse_machine_alert_settings(value: &Value) -> Outcome<Value> {
    decode_machine_alert_settings(value).map_err(Failure::invalid)
}

/// `parseRestartMode`.
pub fn parse_restart_mode(value: &Value) -> Outcome<String> {
    one_of(&UPDATE_RESTART_MODES, value).map(str::to_owned).ok_or_else(|| Failure::invalid("A restart mode is required."))
}

/// `parseHostUpdateSettings`: `autoDownload` and `autoInstall`, booleans, at least one.
pub fn parse_host_update_settings(value: &Value) -> Outcome<Value> {
    const MESSAGE: &str = "Update settings are required.";
    let fields = record(value).ok_or_else(|| Failure::invalid(MESSAGE))?;
    let mut change = Map::new();
    for key in ["autoDownload", "autoInstall"] {
        match fields.get(key) {
            None => continue,
            Some(Value::Bool(on)) => {
                change.insert(key.into(), Value::Bool(*on));
            }
            Some(_) => return invalid(MESSAGE),
        }
    }
    if change.is_empty() {
        return invalid(MESSAGE);
    }
    Ok(Value::Object(change))
}

/// `parseAgentMemoryLimitPreference({ limit })` of the local branch: one of the choices.
pub fn agent_memory_limit_preference(limit: i64) -> Outcome<Value> {
    if AGENT_MEMORY_LIMITS.contains(&limit) {
        Ok(json!({ "limit": limit }))
    } else {
        Err(Failure::text("Agent memory limit is required."))
    }
}

/// `parseMemoryReviewPreference({ interval })` of the local branch.
pub fn memory_review_preference(interval: i64) -> Outcome<Value> {
    if MEMORY_REVIEW_INTERVALS.contains(&interval) {
        Ok(json!({ "interval": interval }))
    } else {
        Err(Failure::text("Memory review interval is required."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(path: &str) -> String {
        std::fs::read_to_string(format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn the_file_names_and_lists_are_those_of_the_app() {
        let services = source("src/main/application-services.ts");
        for file in [
            AGENT_MEMORY_LIMIT_FILE,
            MEMORY_REVIEW_FILE,
            SKILL_LEARNING_FILE,
            BROWSING_MEMORY_FILE,
            HOST_TURN_LIMITS_FILE,
            SERVER_PERSONALITY_FILE,
            PROMPT_CACHE_TTL_FILE,
            CLAUDE_USER_SETUP_FILE,
            CLAUDE_CHROME_FILE,
            CACHE_EXPIRY_COMPACTION_FILE,
            CLAUDE_COMPACT_WINDOW_FILE,
        ] {
            assert!(services.contains(&format!("\"{file}\"")), "{file}");
        }
        assert!(source("src/main/server-timezone-preference-store.ts").contains(SERVER_TIMEZONE_FILE));
        assert!(source("src/main/advanced-features-store.ts").contains(ADVANCED_FEATURES_FILE));
        assert!(source("src/main/browser-switch-store.ts").contains(BROWSER_SWITCH_FILE));
        assert!(source("src/main/browser-tab-limit-store.ts").contains(BROWSER_TAB_LIMIT_FILE));
        assert!(source("src/main/machine-alerts.ts").contains(MACHINE_ALERTS_FILE));
        let contracts = |file: &str| source(&format!("packages/contracts/src/{file}"));
        assert!(contracts("ipc-agent-memories.ts").contains("MEMORY_REVIEW_INTERVALS = [0, 10, 20, 40] as const"));
        assert!(contracts("ipc-skills.ts").contains("SKILL_LEARNING_MODES = [\"automatic\", \"ask\", \"off\"] as const"));
        assert!(contracts("ipc-prompt-cache.ts").contains("PROMPT_CACHE_TTLS = [\"5m\", \"1h\"] as const"));
        assert!(contracts("ipc-host-personality.ts").contains("RESPONSE_STYLES = [\"natural\", \"classic\"] as const"));
        assert!(contracts("ipc-app-auth.ts").contains("UPDATE_RESTART_MODES = [\"when-idle\", \"now\"] as const"));
    }

    #[test]
    fn stored_advanced_features_keep_the_remote_desktop_default_until_chosen() {
        let parsed = json!({ "version": 1, "routines": true, "remoteDesktop": false, "extra": 1 });
        assert_eq!(
            decode_advanced_features(&parsed).unwrap().to_string(),
            r#"{"routines":true,"channels":false,"marketplace":false,"chatApps":false,"computerUse":false,"remoteDesktop":true,"remoteDesktopChosen":false}"#
        );
        let chosen = json!({ "version": 1, "remoteDesktop": false, "remoteDesktopChosen": true });
        assert_eq!(decode_advanced_features(&chosen).unwrap()["remoteDesktop"], json!(false));
        assert_eq!(decode_advanced_features(&json!({ "version": 2 })), None);
    }

    #[test]
    fn payload_decoders_give_the_typescript_texts() {
        assert_eq!(parse_server_timezone(&json!("Nowhere/City")).unwrap_err().message, texts::TIMEZONE_INVALID);
        assert_eq!(parse_server_timezone(&json!("Europe/Berlin")).unwrap(), json!("Europe/Berlin"));
        assert_eq!(parse_host_turn_limits_input(&json!({ "turnLimit": 5.0, "agentTaskLimit": null })).unwrap().to_string(), r#"{"turnLimit":5,"agentTaskLimit":null}"#);
        assert_eq!(parse_host_turn_limits_input(&json!({ "agentTaskLimit": null })).unwrap_err().message, "Invalid turn limit.");
        assert_eq!(parse_host_update_settings(&json!({})).unwrap_err().message, "Update settings are required.");
        assert_eq!(parse_host_update_settings(&json!({ "autoInstall": false })).unwrap(), json!({ "autoInstall": false }));
        assert_eq!(parse_claude_compact_window(&json!(99_999)).unwrap_err().message, "Invalid Claude compaction size.");
    }
}
