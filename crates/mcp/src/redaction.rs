//! `src/backend/mcp-redaction.ts`: the values of the MCP server settings that never show in a text or a log.
//!
//! The secret registry is the process's one (`codebot_runtime::redaction`, the `@codebot/logging` list).
use crate::shapes::mcp_environment;
use codebot_runtime::redaction;
use codebot_runtime::tools::net::mcp::{McpServerConfig, is_secret_name};
use serde_json::{Map, Value};

const MASK: &str = "•••";

const CONFIG_LITERALS: [&str; 4] = ["true", "false", "null", "none"];

/// `redactMcpSecrets(text, config)`: the values of one server, then the rules of `redactText`.
pub fn redact_mcp_secrets(text: &str, config: &McpServerConfig) -> String {
    redact_mcp_values(text, &mcp_secret_values(std::slice::from_ref(config)), redaction::redact_text)
}

/// `redactMcpValues(text, values, rules)`: every known value becomes `•••`, then the rules run.
pub fn redact_mcp_values(text: &str, values: &[String], rules: impl Fn(&str) -> String) -> String {
    rules(&mask_values(text, values))
}

/// `redactMcpRecord(record, values)`: `toSecretSafeValue`, then every string, number and key is masked.
pub fn redact_mcp_record(record: &Value, values: &[String]) -> Value {
    mask_record(&redaction::to_secret_safe_value(record), values)
}

fn mask_record(value: &Value, known: &[String]) -> Value {
    match value {
        Value::String(text) => Value::String(mask_values(text, known)),
        Value::Number(number) => {
            let text = crate::js::json_number_text(number);
            let masked = mask_values(&text, known);
            if masked == text { value.clone() } else { Value::String(masked) }
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| mask_record(item, known)).collect()),
        Value::Object(entries) => {
            let mut out = Map::new();
            for (key, entry) in entries {
                out.insert(mask_values(key, known), mask_record(entry, known));
            }
            Value::Object(out)
        }
        _ => value.clone(),
    }
}

/// `maskValues(text, values)`: values shorter than 4 UTF-16 units and the config words stay.
fn mask_values(text: &str, values: &[String]) -> String {
    let mut result = text.to_owned();
    for value in values {
        if crate::js::utf16_len(value) < 4 || CONFIG_LITERALS.contains(&value.to_lowercase().as_str()) {
            continue;
        }
        result = result.replace(value.as_str(), MASK);
    }
    result
}

/// `registerMcpSecretValues(config)`: the values of secret-named variables and headers go into the registry.
pub fn register_mcp_secret_values(config: &McpServerConfig) {
    for (name, value) in mcp_environment(config).entries() {
        if is_secret_name(name) {
            redaction::register_secret_value(value, false);
        }
    }
    for pair in &config.headers {
        if is_secret_name(&pair.key) {
            redaction::register_secret_value(&pair.value, false);
        }
    }
}

/// `mcpSecretValues(configs)`: every variable value (but the inherited profile values), header value and URL query,
/// once each, in first-seen order, at least 4 UTF-16 units long.
pub fn mcp_secret_values(configs: &[McpServerConfig]) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    let mut add = |value: &str| {
        if !values.iter().any(|known| known == value) {
            values.push(value.to_owned());
        }
    };
    for config in configs {
        for (name, value) in mcp_environment(config).entries() {
            if !is_inherited_profile_value(name, value) {
                add(value);
            }
        }
        for pair in &config.headers {
            add(&pair.value);
        }
        if let Some(query) = url_query_value(&config.url) {
            add(&query);
        }
    }
    values.retain(|value| crate::js::utf16_len(value) >= 4);
    values
}

const USER_PROFILE_VARIABLES: [&str; 14] = [
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "PATH",
    "SHELL",
    "USERNAME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "WINDIR",
];

/// `isInheritedProfileValue(name, value)`: a profile variable that has the value of the app's own environment.
pub fn is_inherited_profile_value(name: &str, value: &str) -> bool {
    USER_PROFILE_VARIABLES.contains(&name.to_uppercase().as_str()) && crate::shapes::env_value(name).as_deref() == Some(value)
}

/// `urlQueryValues(url)`: the query of the address without its `?` (`URL.search`), when it has one.
fn url_query_value(url: &str) -> Option<String> {
    if url.is_empty() {
        return None;
    }
    let parsed = url::Url::parse(url).ok()?;
    let query = parsed.query()?;
    // `search` is "" for an empty query ("?" alone).
    (!query.is_empty()).then(|| query.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_runtime::tools::net::mcp::KeyValue;

    fn config(env: &[(&str, &str)], headers: &[(&str, &str)], url: &str) -> McpServerConfig {
        let pairs = |list: &[(&str, &str)]| {
            list.iter().map(|(key, value)| KeyValue { key: (*key).to_owned(), value: (*value).to_owned() }).collect()
        };
        McpServerConfig {
            id: "mcp-1".into(),
            name: "Server".into(),
            transport: if url.is_empty() { "stdio".into() } else { "http".into() },
            enabled: true,
            command: "npx".into(),
            args: vec![],
            env: pairs(env),
            env_passthrough: vec![],
            working_directory: String::new(),
            url: url.into(),
            headers: pairs(headers),
        }
    }

    #[test]
    fn masks_values_but_not_short_ones_or_literals() {
        let values = vec!["abcd".to_owned(), "abc".to_owned(), "TRUE".to_owned()];
        assert_eq!(mask_values("x abcd abc TRUE abcdabcd", &values), "x ••• abc TRUE ••••••");
    }

    #[test]
    fn secret_values_keep_order_and_drop_short() {
        let first = config(&[("TOKEN", "secret-1"), ("A", "ab")], &[("Authorization", "Bearer x")], "");
        let second = config(&[], &[("X-Key", "secret-1")], "https://h.example/mcp?key=value");
        assert_eq!(mcp_secret_values(&[first, second]), ["secret-1", "Bearer x", "key=value"]);
    }

    #[test]
    fn record_masks_keys_numbers_and_strings() {
        let record = serde_json::json!({ "12345": 12345, "text": "token 12345", "list": [12345.5] });
        let masked = redact_mcp_record(&record, &["12345".to_owned()]);
        assert_eq!(masked, serde_json::json!({ "•••": "•••", "text": "token •••", "list": ["•••.5"] }));
    }
}
