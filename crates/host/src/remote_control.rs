//! `createRemoteControlPolicyStore(path)` of `src/main/remote-control-policy-store.ts`: the file
//! `codebot-remote-control-policy-v1.json` (`{"version":1,"access":...,"askOnHost":...}`), default
//! `DEFAULT_REMOTE_CONTROL_POLICY` (`{ access: "owner", askOnHost: false }`).
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::preference::PreferenceStore;

/// `REMOTE_CONTROL_POLICY_FILE` of `application-services.ts`.
pub const REMOTE_CONTROL_POLICY_FILE: &str = "codebot-remote-control-policy-v1.json";

/// `REMOTE_CONTROL_ACCESS`.
pub const REMOTE_CONTROL_ACCESS: [&str; 3] = ["owner", "admins", "members"];

/// `DEFAULT_REMOTE_CONTROL_POLICY`.
pub fn default_policy() -> Map<String, Value> {
    match json!({ "access": "owner", "askOnHost": false }) {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// The decoder of the store: `version === 1`, a known `access`, a boolean `askOnHost`.
fn decode(parsed: &Value) -> Option<Map<String, Value>> {
    let record = parsed.as_object()?;
    if record.get("version") != Some(&json!(1)) {
        return None;
    }
    let access = record.get("access").and_then(Value::as_str).filter(|access| REMOTE_CONTROL_ACCESS.contains(access))?;
    let ask = record.get("askOnHost").and_then(Value::as_bool)?;
    let mut policy = Map::new();
    policy.insert("access".into(), Value::String(access.to_string()));
    policy.insert("askOnHost".into(), Value::Bool(ask));
    Some(policy)
}

/// The policy store of the data folder.
pub fn policy_store(user_data: &std::path::Path) -> PreferenceStore {
    store_at(user_data.join(REMOTE_CONTROL_POLICY_FILE))
}

pub fn store_at(path: PathBuf) -> PreferenceStore {
    PreferenceStore::new(path, default_policy(), decode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_policy_is_kept_only_when_every_field_is_valid() {
        assert_eq!(decode(&json!({ "version": 1, "access": "members", "askOnHost": true })), Some(match json!({ "access": "members", "askOnHost": true }) { Value::Object(m) => m, _ => unreachable!() }));
        assert_eq!(decode(&json!({ "version": 2, "access": "members", "askOnHost": true })), None);
        assert_eq!(decode(&json!({ "version": 1, "access": "everyone", "askOnHost": true })), None);
        assert_eq!(decode(&json!({ "version": 1, "access": "owner", "askOnHost": "yes" })), None);
        let folder = tempfile::tempdir().unwrap();
        let store = policy_store(folder.path());
        assert_eq!(store.get().unwrap(), default_policy());
        let mut next = Map::new();
        next.insert("access".into(), json!("admins"));
        next.insert("askOnHost".into(), json!(true));
        store.set(next).unwrap();
        let text = std::fs::read_to_string(folder.path().join(REMOTE_CONTROL_POLICY_FILE)).unwrap();
        assert_eq!(text, "{\"version\":1,\"access\":\"admins\",\"askOnHost\":true}\n");
    }
}
