//! Replays `tests/fixtures/model-choice.json` (recorded from the TypeScript model choice of a new agent by
//! `tools/record-model-choice.ts`) on `codebot_agent_host::providers::model_choice`: `creationModel` with its error
//! texts, `startingChoice`, `runnableStartingChoice`, `newAgentModel`, `startingModel`, `newAgentStartingModel`,
//! `developmentStartingModel`, `providerCanRun` and `providerNotReadyText`.
use codebot_agent_host::providers::model_choice::{
    ModelChoice, ProviderPreference, creation_model, development_starting_model, new_agent_model,
    new_agent_starting_model, provider_can_run, provider_not_ready_text, runnable_starting_choice, starting_choice,
    starting_model,
};
use serde_json::{Value, json};
use std::path::Path;

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/model-choice.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("fixture JSON")
}

fn set<'a>(fixture: &'a Value, sets: &str, name: &Value) -> &'a [Value] {
    fixture[sets][name.as_str().expect("set name")].as_array().expect("set")
}

fn names(fixture: &Value, name: &Value) -> Vec<String> {
    set(fixture, "availableSets", name).iter().map(|value| value.as_str().unwrap_or_default().to_string()).collect()
}

fn preference(value: &Value) -> ProviderPreference {
    ProviderPreference {
        provider: value["provider"].as_str().expect("provider").to_string(),
        model: value["model"].as_str().map(str::to_string),
    }
}

fn choice_json(choice: Option<ModelChoice>) -> Value {
    choice.map_or(Value::Null, |choice| json!({ "provider": choice.provider, "model": choice.model }))
}

#[test]
fn creation_model_matches_typescript() {
    let fixture = fixture();
    let cases = fixture["creation"].as_array().expect("cases");
    assert!(cases.len() > 500);
    for case in cases {
        let models = set(&fixture, "modelSets", &case["models"]);
        let statuses = set(&fixture, "statusSets", &case["statuses"]);
        let input = case["input"].as_object().expect("input");
        let got = match creation_model(input, models, statuses) {
            Ok(choice) => json!({ "result": choice_json(choice) }),
            Err(error) => json!({ "error": error.message }),
        };
        let mut want = json!({});
        if let Some(result) = case.get("result") {
            want["result"] = result.clone();
        }
        if let Some(error) = case.get("error") {
            want["error"] = error.clone();
        }
        assert_eq!(got, want, "creationModel {case}");
    }
}

#[test]
fn starting_choices_match_typescript() {
    let fixture = fixture();
    let cases = fixture["starting"].as_array().expect("cases");
    assert!(cases.len() > 1000);
    for case in cases {
        let models = set(&fixture, "modelSets", &case["models"]);
        let statuses = set(&fixture, "statusSets", &case["statuses"]);
        let available = names(&fixture, &case["available"]);
        let preference = preference(&case["preference"]);
        let development = case["developmentDefaults"].as_bool().expect("flag");
        let provider_available = |provider: &str| available.iter().any(|name| name == provider);
        let starting = choice_json(starting_choice(models, &preference, development, &provider_available));
        assert_eq!(starting, case["starting"]["result"], "startingChoice {case}");
        let runnable =
            choice_json(runnable_starting_choice(models, &preference, statuses, development, &provider_available));
        assert_eq!(runnable, case["runnable"]["result"], "runnableStartingChoice {case}");
    }
}

#[test]
fn provider_models_match_typescript() {
    let fixture = fixture();
    for case in fixture["perProvider"].as_array().expect("cases") {
        let models = set(&fixture, "modelSets", &case["models"]);
        let provider = case["provider"].as_str().expect("provider");
        let preference = preference(&case["preference"]);
        let or_null = |model: Option<&Value>| model.cloned().unwrap_or(Value::Null);
        assert_eq!(or_null(new_agent_model(provider, models)), case["newAgentModel"], "newAgentModel {case}");
        assert_eq!(or_null(starting_model(provider, models, &preference)), case["startingModel"], "startingModel {case}");
        assert_eq!(
            or_null(new_agent_starting_model(provider, models, &preference)),
            case["newAgentStartingModel"],
            "newAgentStartingModel {case}"
        );
    }
}

#[test]
fn development_models_match_typescript() {
    let fixture = fixture();
    for case in fixture["development"].as_array().expect("cases") {
        let models = set(&fixture, "modelSets", &case["models"]);
        let available = names(&fixture, &case["available"]);
        let enabled = case["enabled"].as_bool().expect("flag");
        let got = development_starting_model(enabled, models, &|provider| available.iter().any(|name| name == provider));
        assert_eq!(choice_json(got), case["result"], "developmentStartingModel {case}");
    }
}

#[test]
fn provider_readiness_matches_typescript() {
    let fixture = fixture();
    for case in fixture["runnable"].as_array().expect("cases") {
        let statuses = set(&fixture, "statusSets", &case["statuses"]);
        let provider = case["provider"].as_str().expect("provider");
        assert_eq!(json!(provider_can_run(provider, statuses)), case["canRun"], "providerCanRun {case}");
        let row = statuses.iter().find(|row| row["id"] == provider);
        assert_eq!(json!(provider_not_ready_text("the-model", "The Provider", row)), case["notReady"], "notReady {case}");
    }
}
