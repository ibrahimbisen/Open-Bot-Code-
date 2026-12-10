//! Replays `fixtures/model-picker-cases.json`, recorded from `ModelVisibility.picker`, `listings` and `kept` of
//! src/main/model-visibility.ts (with the real `ModelReleaseCatalog`) by `tools/record-model-picker.ts`: the same
//! catalog file, hidden models file, models, agents, saved custom providers and time give the same models, in the same
//! order, with the same `listing`.
use std::path::Path;
use std::sync::Arc;

use codebot_host_admin::models::{ModelNames, ModelVisibility};
use codebot_host_admin::picker::{PickerInputs, ReleaseCatalog};
use serde_json::Value;

fn write(path: &Path, value: &Value) {
    let text = match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    std::fs::write(path, text).unwrap();
}

#[test]
fn the_recorded_electron_pickers() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/model-picker-cases.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap();
    assert!(!cases.is_empty());
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("cache");
        if !case["catalog"].is_null() {
            std::fs::create_dir_all(cache.join("opencode")).unwrap();
            write(&cache.join("opencode").join("models.json"), &case["catalog"]);
        }
        if !case["hidden"].is_null() {
            write(&root.path().join("codebot-model-visibility-v1.json"), &case["hidden"]);
        }
        let visibility = ModelVisibility::new(root.path(), Arc::new(ModelNames::new(root.path())));
        let catalog = ReleaseCatalog::new(cache.to_str(), &root.path().join("home"), None);
        let models = case["models"].as_array().unwrap();
        let agents = case["agents"].as_array().unwrap();
        let endpoints = case["endpoints"].as_array().unwrap();
        let inputs = PickerInputs { agents, custom_endpoints: endpoints, now_ms: case["now"].as_f64().unwrap() };
        let text = |values: Vec<Value>| Value::Array(values).to_string();
        assert_eq!(text(visibility.picker(models, &catalog, &inputs)), case["picker"].to_string(), "{name}: picker");
        assert_eq!(text(visibility.listings(models, &catalog, &inputs)), case["listings"].to_string(), "{name}: listings");
        assert_eq!(text(visibility.kept(models, &catalog, &inputs)), case["kept"].to_string(), "{name}: kept");
    }
}
