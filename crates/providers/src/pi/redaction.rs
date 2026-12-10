//! The MCP value masks of `src/backend/mcp-redaction.ts` that the Pi client uses (`redactMcpValues`,
//! `redactMcpRecord`, `isInheritedProfileValue`), and the client's own redaction (`#redact`, `#secretValues`).

use codebot_runtime::redaction::{redact_secrets, redact_text, to_secret_safe_value};
use serde_json::{Map, Value};

const MASK: &str = "•••";

const CONFIG_LITERALS: [&str; 4] = ["true", "false", "null", "none"];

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

/// `maskValues(text, values)`: every known value of 4 or more UTF-16 units (not a config literal) becomes `•••`.
pub fn mask_values(text: &str, values: &[String]) -> String {
    let mut result = text.to_string();
    for value in values {
        if value.encode_utf16().count() < 4 || CONFIG_LITERALS.contains(&value.to_lowercase().as_str()) {
            continue;
        }
        if result.contains(value.as_str()) {
            result = result.replace(value.as_str(), MASK);
        }
    }
    result
}

/// `redactMcpValues(text, values)` with the default rules (`redactText`).
pub fn redact_mcp_values(text: &str, values: &[String]) -> String {
    redact_text(&mask_values(text, values))
}

/// `redactMcpValues(text, values, redactSecrets)`.
pub fn redact_mcp_secret_values(text: &str, values: &[String]) -> String {
    redact_secrets(&mask_values(text, values))
}

fn mask_record(value: &Value, values: &[String]) -> Value {
    match value {
        Value::String(text) => Value::String(mask_values(text, values)),
        Value::Number(number) => {
            let text = number_text(number);
            let masked = mask_values(&text, values);
            if masked == text { value.clone() } else { Value::String(masked) }
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| mask_record(item, values)).collect()),
        Value::Object(fields) => {
            let mut out = Map::new();
            for (key, entry) in fields {
                out.insert(mask_values(key, values), mask_record(entry, values));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// `String(number)` of a JSON number.
pub fn number_text(number: &serde_json::Number) -> String {
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    if let Some(value) = number.as_u64() {
        return value.to_string();
    }
    codebot_runtime::prompts::turn_context::js_number_string(number.as_f64().unwrap_or(0.0))
}

/// `redactMcpRecord(record, values)`.
pub fn redact_mcp_record(record: &Value, values: &[String]) -> Value {
    mask_record(&to_secret_safe_value(record), values)
}

/// `isInheritedProfileValue(name, value)`: a profile variable (HOME, PATH, ...) with the value this process has.
pub fn is_inherited_profile_value(name: &str, value: &str) -> bool {
    let upper = name.to_uppercase();
    USER_PROFILE_VARIABLES.contains(&upper.as_str()) && std::env::var(name).is_ok_and(|own| own == value)
}

/// `#secretValues()`: each value and its JSON-escaped form (`JSON.stringify(value).slice(1, -1)`).
pub fn secret_forms(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let escaped = serde_json::to_string(&value).unwrap_or_default();
        let inner = escaped.get(1..escaped.len().saturating_sub(1)).unwrap_or("").to_string();
        out.push(value);
        out.push(inner);
    }
    out
}

/// `withOwnIds(safe, original)`: the masked record keeps the ids of the original (`id`, `itemId`, `item.id`).
pub fn with_own_ids(safe: Value, original: &Value) -> Value {
    let Value::Object(mut restored) = safe else { return safe };
    if let Some(Value::String(id)) = original.get("id") {
        restored.insert("id".into(), Value::String(id.clone()));
    }
    if let Some(Value::String(id)) = original.get("itemId") {
        restored.insert("itemId".into(), Value::String(id.clone()));
    }
    let item_id = original.get("item").filter(|item| item.is_object()).and_then(|item| item.get("id")).and_then(Value::as_str);
    if let Some(item_id) = item_id
        && let Some(Value::Object(item)) = restored.get_mut("item")
    {
        item.insert("id".into(), Value::String(item_id.to_string()));
    }
    Value::Object(restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_are_masked_in_keys_strings_and_numbers() {
        let values = vec!["s3cret-value".to_string(), "1234567".to_string(), "true".to_string(), "abc".to_string()];
        assert_eq!(mask_values("a s3cret-value b abc true", &values), "a ••• b abc true");
        let record = json!({ "s3cret-value": "x", "n": 1234567, "m": 12, "list": ["s3cret-value"] });
        assert_eq!(mask_record(&record, &values), json!({ "•••": "x", "n": "•••", "m": 12, "list": ["•••"] }));
    }

    #[test]
    fn escaped_forms_follow_each_value() {
        assert_eq!(secret_forms(["a\"b\n".to_string()]), vec!["a\"b\n".to_string(), "a\\\"b\\n".to_string()]);
    }

    #[test]
    fn own_ids_come_back() {
        let original = json!({ "item": { "id": "k-1" }, "itemId": "k-2" });
        let safe = json!({ "item": { "id": "•••", "text": "t" }, "itemId": "•••" });
        assert_eq!(with_own_ids(safe, &original), json!({ "item": { "id": "k-1", "text": "t" }, "itemId": "k-2" }));
    }
}
