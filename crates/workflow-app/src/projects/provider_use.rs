//! The provider settings of each project (`createProjectProviderUseStore`, src/main/project-provider-use-store.ts):
//! `<userData>/codebot-project-provider-use-v1.json`, `{"version":1,"projects":{"<projectId>":ProjectProviderUse}}`.
use crate::contracts::is_project_provider_use;
use crate::fail::{Failure, Outcome};
use crate::files::{read_preference, write_json_atomic};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

pub const FILE_NAME: &str = "codebot-project-provider-use-v1.json";

pub struct ProviderUseStore {
    path: PathBuf,
    projects: Map<String, Value>,
}

fn decode(parsed: &Value) -> Option<Map<String, Value>> {
    let record = parsed.as_object()?;
    if record.get("version").and_then(Value::as_f64) != Some(1.0) {
        return None;
    }
    let projects = record.get("projects")?.as_object()?;
    Some(projects.iter().filter(|(_, use_)| is_project_provider_use(use_)).map(|(k, v)| (k.clone(), v.clone())).collect())
}

fn is_empty(use_: &Value) -> bool {
    use_["providers"].as_object().is_none_or(Map::is_empty)
        && use_["offAccounts"]
            .as_object()
            .is_none_or(|off| off.values().all(|accounts| accounts.as_array().is_none_or(Vec::is_empty)))
}

impl ProviderUseStore {
    /// `load()`: the stored settings, or none when the file is missing or not valid.
    pub fn load(user_data: &std::path::Path) -> Self {
        let path = user_data.join(FILE_NAME);
        let projects = read_preference(&path).as_ref().and_then(decode).unwrap_or_default();
        Self { path, projects }
    }

    pub fn get(&self, project_id: &str) -> Option<&Value> {
        self.projects.get(project_id)
    }

    /// `set(projectId, use)`: an empty or missing use removes the entry; a kept entry moves to the end.
    pub fn set(&mut self, project_id: &str, use_: Option<&Value>) -> Outcome<()> {
        let mut next: Map<String, Value> =
            self.projects.iter().filter(|(id, _)| id.as_str() != project_id).map(|(k, v)| (k.clone(), v.clone())).collect();
        if let Some(use_) = use_.filter(|u| !is_empty(u)) {
            next.insert(project_id.to_owned(), use_.clone());
        }
        write_json_atomic(&self.path, &json!({ "version": 1, "projects": next }))
            .map_err(Failure::from)?;
        self.projects = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_empty_ones_are_removed() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let mut store = ProviderUseStore::load(dir.path());
        assert!(store.get("p").is_none());
        let use_ = json!({ "providers": { "codex": "on" }, "offAccounts": {} });
        store.set("p", Some(&use_)).unwrap_or_else(|e| panic!("{e:?}"));
        store.set("q", Some(&use_)).unwrap_or_else(|e| panic!("{e:?}"));
        store.set("p", Some(&use_)).unwrap_or_else(|e| panic!("{e:?}"));
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap_or_default();
        assert_eq!(
            text,
            "{\"version\":1,\"projects\":{\"q\":{\"providers\":{\"codex\":\"on\"},\"offAccounts\":{}},\"p\":{\"providers\":{\"codex\":\"on\"},\"offAccounts\":{}}}}\n"
        );
        store.set("q", Some(&json!({ "providers": {}, "offAccounts": { "claude": [] } }))).unwrap_or_else(|e| panic!("{e:?}"));
        let reloaded = ProviderUseStore::load(dir.path());
        assert!(reloaded.get("q").is_none());
        assert_eq!(reloaded.get("p"), Some(&use_));
    }
}
