//! `readServerPreferences` and `applyServerPreferences` against the outputs recorded from the TS app
//! (`tools/transfer3-fixtures.ts`): the keys and their order, the owner-only key, which values the port took and
//! the warning. The parsers of the values belong to the port, so the fake port refuses what the TS parsers refused.
use std::sync::Mutex;

use async_trait::async_trait;
use codebot_instance_transfer::extras::ServerPreferencePort;
use codebot_instance_transfer::ports::Outcome;
use codebot_instance_transfer::server_preferences::{apply_server_preferences, read_server_preferences};
use serde_json::{Value, json};

struct Port {
    accepts: Vec<String>,
    taken: Mutex<Vec<String>>,
}

#[async_trait]
impl ServerPreferencePort for Port {
    fn get(&self, key: &str) -> Value {
        match key {
            "machineAlerts" => json!({ "enabled": true, "responsibleMemberId": "member-7" }),
            other => json!(format!("v-{other}")),
        }
    }
    async fn set(&self, key: &str, _: Value) -> Outcome<()> {
        if self.accepts.iter().any(|accepted| accepted == key) {
            self.taken.lock().unwrap().push(key.to_owned());
            Ok(())
        } else {
            Err(None)
        }
    }
}

#[tokio::test]
async fn server_preferences_match_the_app() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/transfer-server-preferences.json")).unwrap();
    let nobody = Port { accepts: vec![], taken: Mutex::default() };
    for read in fixture["reads"].as_array().unwrap() {
        let out = read_server_preferences(&nobody, read["owner"].as_bool().unwrap());
        assert_eq!(out, read["out"]);
        let keys: Vec<&String> = out.as_object().unwrap().keys().collect();
        let expected: Vec<&String> = read["out"].as_object().unwrap().keys().collect();
        assert_eq!(keys, expected, "the order of the keys");
    }
    for case in fixture["applies"].as_array().unwrap() {
        let accepted: Vec<String> = case["accepted"].as_array().unwrap().iter().map(|key| key.as_str().unwrap().to_owned()).collect();
        let port = Port { accepts: accepted.clone(), taken: Mutex::default() };
        let mut warnings = Vec::new();
        apply_server_preferences(&port, &case["file"], case["owner"].as_bool().unwrap(), &mut warnings).await;
        assert_eq!(*port.taken.lock().unwrap(), accepted, "{}", case["name"]);
        let expected: Vec<String> = case["warnings"].as_array().unwrap().iter().map(|text| text.as_str().unwrap().to_owned()).collect();
        assert_eq!(warnings, expected, "{}", case["name"]);
    }
}
