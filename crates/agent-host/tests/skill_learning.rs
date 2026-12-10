//! GAPS2: the learning of a skill against the Electron app. `tools/record-skill-learning.ts` ran the real
//! `MemoryReview.saveSuggestion` (its `#learn`, `skillWriterPrompt`, `reviewedChat`, `backgroundModel`) on a scripted
//! fake provider client, a fake skill learner and a fake redactor; this replays the same scenarios through
//! `skill_suggestion::suggestion_line` on the same scripted fakes and compares the answer, the prompt and model that
//! the provider got, the learner's calls and the lines appended to the chat.
use async_trait::async_trait;
use codebot_agent_host::skill_learning::{Ports, Source};
use codebot_agent_host::skill_suggestion::{background_model, suggestion_line};
use serde_json::{Value, json};
use std::sync::Mutex;

struct Fake {
    scenario: Value,
    requests: Mutex<Vec<Value>>,
    learner: Mutex<Vec<Value>>,
}

#[async_trait]
impl Ports for Fake {
    fn redact(&self, text: &str) -> String {
        text.replace("SECRET", "[hidden]")
    }
    fn stopping(&self) -> bool {
        false
    }
    fn free(&self, _: bool) -> bool {
        true
    }
    async fn generate(&self, _agent: &Value, model: &Value, prompt: &str) -> Result<String, String> {
        let model = codebot_agent_host::profile::service::with_background_effort(model);
        self.requests.lock().unwrap().push(json!({
            "model": model["id"],
            "effort": model.get("defaultReasoningEffort").cloned().unwrap_or(Value::Null),
            "prompt": prompt,
        }));
        Ok(self.scenario["answer"].as_str().unwrap_or_default().to_string())
    }
    async fn read(&self, skill_id: &str) -> Result<Source, String> {
        self.learner.lock().unwrap().push(json!(["read", skill_id]));
        if let Some(fail) = self.scenario["readFails"].as_str() {
            return Err(fail.to_string());
        }
        let current = &self.scenario["current"];
        Ok(Source {
            description: current["description"].as_str().unwrap().to_string(),
            instructions: current["instructions"].as_str().unwrap().to_string(),
            revision: current["revision"].as_u64().unwrap(),
        })
    }
    async fn save(&self, agent_id: &str, draft: &Value) -> Result<Value, String> {
        self.learner.lock().unwrap().push(json!(["save", agent_id, draft]));
        if let Some(fail) = self.scenario["saveFails"].as_str() {
            return Err(fail.to_string());
        }
        Ok(self.scenario["save"].clone())
    }
    fn now_iso(&self) -> String {
        "<now>".into()
    }
    fn warn(&self, _: &str, _: &str) {}
}

#[tokio::test]
async fn the_learning_of_a_skill_is_the_typescript_learning() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/skill_learning.json")).unwrap();
    let agent = json!({ "id": "a1", "provider": "claude", "model": "claude-haiku-5-5", "name": "Ada", "title": "", "description": "Helps." });
    for recorded in fixture["scenarios"].as_array().unwrap() {
        let scenario = recorded["scenario"].clone();
        let name = recorded["name"].as_str().unwrap();
        let fake = Fake { scenario: scenario.clone(), requests: Mutex::default(), learner: Mutex::default() };
        let models = if scenario["noModel"] == true { vec![] } else { vec![fixture["model"].clone()] };
        let messages = scenario["messages"].as_array().unwrap();
        let turn_id = "memory-review-<uuid>";
        let outcome = suggestion_line(&fake, &agent, &models, messages, scenario["call"].as_str().unwrap(), turn_id).await;
        let mut appended = Vec::new();
        let saved = match outcome {
            Ok(line) => {
                if scenario["turnActive"] != true {
                    appended.push(line);
                }
                true
            }
            Err(saved) => saved,
        };
        assert_eq!(json!(saved), recorded["saved"], "{name}: saved");
        assert_eq!(Value::Array(fake.requests.into_inner().unwrap()), recorded["requests"], "{name}: requests");
        assert_eq!(Value::Array(fake.learner.into_inner().unwrap()), recorded["learner"], "{name}: learner");
        assert_eq!(Value::Array(appended), recorded["appended"], "{name}: appended");
    }
}

#[test]
fn the_background_model_is_the_typescript_choice() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/skill_learning.json")).unwrap();
    for case in fixture["background"].as_array().unwrap() {
        let models = case["models"].as_array().unwrap();
        let expected = case["result"].clone();
        let actual = background_model(&case["agent"], models).unwrap_or(Value::Null);
        assert_eq!(actual, expected, "{}", case["agent"]);
    }
}
