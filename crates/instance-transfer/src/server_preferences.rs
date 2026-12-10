//! `instance-transfer-server-preferences.ts`: the server preferences in a transfer file. Which keys go out and in,
//! in which order, the owner-only key and the count of skipped values are the TS ones.
use codebot_app_catalog::agent_text::source_text;
use serde_json::{Map, Value};

use crate::extras::ServerPreferencePort;

/// `KEYS`: the order of the apply.
pub const KEYS: [&str; 16] = [
    "timezone",
    "personality",
    "busyMessageMode",
    "agentDefaults",
    "memoryLimit",
    "memoryReview",
    "skillLearning",
    "promptCacheTtl",
    "ownerNotificationLevel",
    "browsingMemory",
    "claudeUserSetup",
    "cacheExpiryCompaction",
    "claudeCompactWindow",
    "machineAlerts",
    "modelVisibility",
    "turnLimits",
];

/// `{ ...value, responsibleMemberId: null }`: the member of one server means nothing on another.
fn without_member(mut alerts: Value) -> Value {
    if let Some(map) = alerts.as_object_mut() {
        map.insert("responsibleMemberId".to_owned(), Value::Null);
    }
    alerts
}

/// `readServerPreferences(port, owner)`. The notification level of the owner goes only for the owner.
pub fn read_server_preferences(port: &dyn ServerPreferencePort, owner: bool) -> Value {
    let mut out = Map::new();
    for key in KEYS.iter().filter(|key| **key != "ownerNotificationLevel") {
        let value = port.get(key);
        out.insert((*key).to_owned(), if *key == "machineAlerts" { without_member(value) } else { value });
    }
    if owner {
        out.insert("ownerNotificationLevel".to_owned(), port.get("ownerNotificationLevel"));
    }
    Value::Object(out)
}

/// `applyServerPreferences(port, preferences, owner, warnings)`: a value that the port refuses is counted, not
/// fatal; one warning says how many.
pub async fn apply_server_preferences(
    port: &dyn ServerPreferencePort,
    preferences: &Value,
    owner: bool,
    warnings: &mut Vec<String>,
) {
    let Some(preferences) = preferences.as_object() else { return };
    let mut skipped = 0usize;
    for key in KEYS {
        let Some(value) = preferences.get(key) else { continue };
        if key == "ownerNotificationLevel" && !owner {
            continue;
        }
        let value = if key == "machineAlerts" { without_member(value.clone()) } else { value.clone() };
        if port.set(key, value).await.is_err() {
            skipped += 1;
        }
    }
    if skipped > 0 {
        warnings.push(source_text("error.import.transferServerPreferencesSkipped", &[("count", &skipped.to_string())]));
    }
}
