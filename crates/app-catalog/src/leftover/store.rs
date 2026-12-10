//! `leftover-store.ts`: the leftover settings, jobs, started jobs and reminders of each person, in
//! `codebot-leftover-limits-v1.json` (`{ version: 1, people: { [key]: record } }`).
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::{Map, Value, json};
use tokio::sync::Mutex as AsyncMutex;

use super::model::entries;
use crate::error::ChannelError;
use crate::js::{integer_in_range, is_bounded_string, is_identifier, is_one_of};

/// `LEFTOVER_LIMITS`.
pub mod limits {
    pub const PEOPLE: usize = 200;
    pub const ACCOUNTS: usize = 64;
    pub const JOBS: usize = 20;
    pub const RECENT: usize = 10;
    pub const PROMPT: usize = 4_000;
    pub const NAME: usize = 160;
}

/// `LEFTOVER_JOB_MODES`.
const JOB_MODES: &[&str] = &["ask", "auto"];
/// `LEFTOVER_JOB_STATES`.
const JOB_STATES: &[&str] = &["waiting", "asking"];

/// `DEFAULT_LEFTOVER_SETTINGS`.
pub fn default_settings() -> Value {
    json!({ "hidden": false, "minLeftPercent": 50, "resetWithinHours": 36, "jobMode": "ask", "floorPercent": 20 })
}

/// `isLeftoverSettings(value)`.
pub fn is_settings(value: &Value) -> bool {
    value.is_object()
        && value.get("hidden").is_some_and(Value::is_boolean)
        && integer_in_range(value.get("minLeftPercent"), 1.0, 100.0)
        && integer_in_range(value.get("resetWithinHours"), 1.0, 168.0)
        && is_one_of(JOB_MODES, value.get("jobMode"))
        && integer_in_range(value.get("floorPercent"), 0.0, 90.0)
}

/// `isProviderAccountId(value)`: `default` or `a` and 16 hex digits.
pub fn is_provider_account_id(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| {
        text == "default"
            || (text.len() == 17
                && text.starts_with('a')
                && text[1..].bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    })
}

/// `isLeftoverJob(value)`.
pub fn is_job(value: &Value) -> bool {
    value.is_object()
        && is_identifier(value.get("id"))
        && is_bounded_string(value.get("prompt"), limits::PROMPT)
        && is_identifier(value.get("agentId"))
        && is_one_of(JOB_STATES, value.get("state"))
        && is_bounded_string(value.get("createdAt"), 64)
}

/// `isLeftoverStartedJob(value)`.
pub fn is_started_job(value: &Value) -> bool {
    value.is_object()
        && is_identifier(value.get("id"))
        && is_bounded_string(value.get("prompt"), limits::PROMPT)
        && is_identifier(value.get("agentId"))
        && super::model::is_agent_provider(value.get("provider"))
        && is_provider_account_id(value.get("accountId"))
        && (value.get("taskId").is_some_and(Value::is_null) || is_identifier(value.get("taskId")))
        && is_bounded_string(value.get("startedAt"), 64)
}

/// `LeftoverPersonRecord`.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub settings: Value,
    pub jobs: Vec<Value>,
    pub started: Vec<Value>,
    pub reminded: Map<String, Value>,
}

impl Default for Record {
    /// `EMPTY_LEFTOVER_RECORD`.
    fn default() -> Self {
        Self { settings: default_settings(), jobs: Vec::new(), started: Vec::new(), reminded: Map::new() }
    }
}

impl Record {
    /// `trimmed(record)`.
    fn trimmed(&self) -> Self {
        let reminded = entries(&self.reminded);
        let skip = reminded.len().saturating_sub(limits::ACCOUNTS);
        Self {
            settings: self.settings.clone(),
            jobs: self.jobs.iter().take(limits::JOBS).cloned().collect(),
            started: self.started.iter().take(limits::RECENT).cloned().collect(),
            reminded: reminded.into_iter().skip(skip).map(|(key, value)| (key.to_owned(), value.clone())).collect(),
        }
    }

    fn to_value(&self) -> Value {
        json!({
            "settings": self.settings,
            "jobs": self.jobs,
            "started": self.started,
            "reminded": self.reminded,
        })
    }

    /// `decodeRecord(value)`.
    fn decode(value: &Value) -> Option<Self> {
        let record = value.as_object()?;
        let reminded = match record.get("reminded").and_then(Value::as_object) {
            Some(reminded) => entries(reminded)
                .into_iter()
                .filter(|(_, value)| value.is_number())
                .map(|(key, value)| (key.to_owned(), value.clone()))
                .collect(),
            None => Map::new(),
        };
        let list = |key: &str, keep: fn(&Value) -> bool| -> Vec<Value> {
            record.get(key).and_then(Value::as_array).map_or_else(Vec::new, |items| {
                items.iter().filter(|item| keep(item)).cloned().collect()
            })
        };
        Some(Self {
            settings: record.get("settings").filter(|settings| is_settings(settings)).cloned().unwrap_or_else(default_settings),
            jobs: list("jobs", is_job),
            started: list("started", is_started_job),
            reminded,
        })
    }
}

/// `decodeFile(value)`.
fn decode_file(value: &Value) -> Vec<(String, Record)> {
    let Some(people) = value
        .as_object()
        .filter(|file| file.get("version").and_then(Value::as_f64) == Some(1.0))
        .and_then(|file| file.get("people"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    entries(people).into_iter().filter_map(|(key, record)| Some((key.to_owned(), Record::decode(record)?))).collect()
}

/// `LeftoverStore`.
pub struct Store {
    path: PathBuf,
    people: Mutex<Vec<(String, Record)>>,
    writes: AsyncMutex<()>,
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        Self { path, people: Mutex::new(Vec::new()), writes: AsyncMutex::new(()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `load()`: a missing or unreadable JSON file keeps no records; another read failure is returned (the app logs
    /// it and keeps no records).
    pub fn load(&self) -> Result<(), std::io::Error> {
        let text = match std::fs::read(&self.path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            *self.people.lock().unwrap_or_else(PoisonError::into_inner) = decode_file(&value);
        }
        Ok(())
    }

    /// `get(key)`.
    pub fn get(&self, key: &str) -> Record {
        let people = self.people.lock().unwrap_or_else(PoisonError::into_inner);
        people.iter().find(|(name, _)| name == key).map(|(_, record)| record.clone()).unwrap_or_default()
    }

    /// `keys()`.
    pub fn keys(&self) -> Vec<String> {
        self.people.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|(key, _)| key.clone()).collect()
    }

    /// `update(key, change)`: one write at a time; the file is written before the records change.
    pub async fn update<T>(&self, key: &str, change: impl FnOnce(Record) -> (Record, T)) -> Result<T, ChannelError> {
        let _write = self.writes.lock().await;
        let (record, result) = change(self.get(key));
        let mut people = self.people.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let trimmed = record.trimmed();
        match people.iter_mut().find(|(name, _)| name == key) {
            Some(slot) => slot.1 = trimmed,
            None => people = codebot_services::js::object_order([people, vec![(key.to_owned(), trimmed)]].concat()),
        }
        self.write(&people).await?;
        *self.people.lock().unwrap_or_else(PoisonError::into_inner) = people;
        Ok(result)
    }

    /// `remove(key)`.
    pub async fn remove(&self, key: &str) -> Result<(), ChannelError> {
        let _write = self.writes.lock().await;
        let mut people = self.people.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let before = people.len();
        people.retain(|(name, _)| name != key);
        if people.len() == before {
            return Ok(());
        }
        self.write(&people).await?;
        *self.people.lock().unwrap_or_else(PoisonError::into_inner) = people;
        Ok(())
    }

    async fn write(&self, people: &[(String, Record)]) -> Result<(), ChannelError> {
        let records: Map<String, Value> = people.iter().map(|(key, record)| (key.clone(), record.to_value())).collect();
        let file = json!({ "version": 1, "people": records });
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || crate::node_file::write_json_file(&path, &file))
            .await
            .map_err(|error| ChannelError::plain(error.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_decode_like_decode_file() {
        let file = json!({ "version": 1, "people": {
            "owner": { "settings": { "hidden": true, "minLeftPercent": 10, "resetWithinHours": 2, "jobMode": "auto",
                "floorPercent": 5, "extra": 1 }, "jobs": [{ "id": "j", "prompt": "p", "agentId": "a", "state": "waiting",
                "createdAt": "t" }, { "id": "" }], "started": "x", "reminded": { "codex:default": 5, "bad": "x" } },
            "m1": "not a record",
            "m2": {},
        }});
        let people = decode_file(&file);
        assert_eq!(people.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), ["owner", "m2"]);
        let owner = &people[0].1;
        assert_eq!(owner.settings["extra"], json!(1));
        assert_eq!(owner.jobs.len(), 1);
        assert!(owner.started.is_empty());
        assert_eq!(Value::Object(owner.reminded.clone()), json!({ "codex:default": 5 }));
        assert_eq!(people[1].1, Record::default());
        assert!(decode_file(&json!({ "version": 2, "people": {} })).is_empty());
        assert!(is_provider_account_id(Some(&json!("a0123456789abcdef"))));
        assert!(!is_provider_account_id(Some(&json!("a0123456789ABCDEF"))));
    }

    #[tokio::test]
    async fn an_update_writes_the_trimmed_record_first() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().join("codebot-leftover-limits-v1.json"));
        store.load().unwrap();
        store.update("7", |record| (record, ())).await.unwrap();
        let reminded: Map<String, Value> = (0..70).map(|n| (format!("codex:a{n}"), json!(n))).collect();
        store
            .update("owner", |record| (Record { reminded, jobs: vec![json!({}); 25], ..record }, ()))
            .await
            .unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        assert!(text.ends_with("}\n"));
        let written: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(written["version"], json!(1));
        assert_eq!(written["people"]["owner"]["jobs"].as_array().unwrap().len(), 20);
        let kept = written["people"]["owner"]["reminded"].as_object().unwrap();
        assert_eq!(kept.len(), 64);
        assert_eq!(kept.keys().next().map(String::as_str), Some("codex:a6"));
        let again = Store::new(store.path().to_owned());
        again.load().unwrap();
        assert_eq!(again.keys(), ["7", "owner"]);
        store.update("3", |record| (record, ())).await.unwrap();
        assert_eq!(store.keys(), ["3", "7", "owner"]);
        store.remove("7").await.unwrap();
        store.remove("nobody").await.unwrap();
        assert_eq!(store.keys(), ["3", "owner"]);
        let written: Value = serde_json::from_str(&std::fs::read_to_string(store.path()).unwrap()).unwrap();
        assert_eq!(written["people"].as_object().unwrap().keys().collect::<Vec<_>>(), ["3", "owner"]);
    }
}
