//! `agent-notification-level-store.ts`: the notification levels that each member of this computer's server chose
//! (`codebot-agent-notification-levels-v1.json`, file version 2; version 1 is read too). The remote server manager
//! reads and sets the entry of the owner ([`OWNER_NOTIFICATION_KEY`]) for the local server.
//!
//! The file is written as `JSON.stringify({ version: 2, members }) + "\n"` (`writePreferenceFile`), atomically. A file
//! that is missing or is not JSON is an empty store; a file of another shape is ignored; another read error is the
//! error of [`AgentNotificationLevelStore::load`].
use crate::error::{Failure, Outcome};
use crate::js;
use crate::store::NOTIFICATION_LEVELS;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// `OWNER_NOTIFICATION_KEY`.
pub const OWNER_NOTIFICATION_KEY: &str = "owner";
/// `AGENT_NOTIFICATION_LEVELS_FILE` (application-services.ts).
pub const AGENT_NOTIFICATION_LEVELS_FILE: &str = "codebot-agent-notification-levels-v1.json";
/// `AGENT_NOTIFICATION_LEVEL_LIMIT`.
pub const AGENT_NOTIFICATION_LEVEL_LIMIT: usize = 1000;

/// `MemberLevels`: the server level and the agent levels in the key order of the JavaScript object.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MemberLevels {
    pub server: Option<String>,
    pub agents: Vec<(String, String)>,
}

type Listener = Arc<dyn Fn(&str) + Send + Sync>;

/// `EMPTY_AGENT_NOTIFICATION_LEVELS`: `{ server: null, agents: [] }`.
pub fn empty_snapshot() -> Value {
    serde_json::json!({ "server": null, "agents": [] })
}

pub struct AgentNotificationLevelStore {
    path: PathBuf,
    members: Mutex<Vec<(String, MemberLevels)>>,
    writes: tokio::sync::Mutex<()>,
    listeners: Mutex<Vec<Listener>>,
}

fn is_level(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).filter(|level| NOTIFICATION_LEVELS.contains(level)).map(str::to_string)
}

fn decode_levels(value: Option<&Value>) -> Vec<(String, String)> {
    value.and_then(Value::as_object).map_or_else(Vec::new, |record| {
        record.iter().filter_map(|(id, level)| Some((id.clone(), is_level(Some(level))?))).collect()
    })
}

/// `decodeFile(parsed)`.
fn decode_file(parsed: &Value) -> Option<Vec<(String, MemberLevels)>> {
    let record = parsed.as_object()?;
    let members = record.get("members")?.as_object()?;
    let version = record.get("version").and_then(Value::as_f64)?;
    if version != 1.0 && version != 2.0 {
        return None;
    }
    Some(
        members
            .iter()
            .filter(|(_, value)| value.is_object())
            .map(|(key, value)| {
                let levels = if version == 1.0 {
                    MemberLevels { server: None, agents: decode_levels(Some(value)) }
                } else {
                    MemberLevels { server: is_level(value.get("server")), agents: decode_levels(value.get("agents")) }
                };
                (key.clone(), levels)
            })
            .collect(),
    )
}

fn file_value(members: &[(String, MemberLevels)]) -> Value {
    let mut out = Map::new();
    for (key, levels) in members {
        let mut agents = Map::new();
        for (agent, level) in &levels.agents {
            js::set_key(&mut agents, agent, Value::String(level.clone()));
        }
        js::set_key(&mut out, key, json!({ "server": levels.server, "agents": agents }));
    }
    json!({ "version": 2, "members": out })
}

/// `{ ...record, [key]: value }` on a list in JavaScript key order.
fn with_entry<T: Clone>(entries: &[(String, T)], key: &str, value: T) -> Vec<(String, T)> {
    let mut map = Map::new();
    for (index, (name, _)) in entries.iter().enumerate() {
        js::set_key(&mut map, name, json!(index));
    }
    js::set_key(&mut map, key, json!(-1));
    map.iter()
        .map(|(name, index)| {
            let item = match index.as_i64() {
                Some(-1) => value.clone(),
                Some(index) => entries[index as usize].1.clone(),
                None => value.clone(),
            };
            (name.clone(), item)
        })
        .collect()
}

impl AgentNotificationLevelStore {
    pub fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path,
            members: Mutex::new(Vec::new()),
            writes: tokio::sync::Mutex::new(()),
            listeners: Mutex::new(Vec::new()),
        })
    }

    /// The store of the app data folder.
    pub fn in_folder(user_data: &Path) -> Arc<Self> {
        Self::new(user_data.join(AGENT_NOTIFICATION_LEVELS_FILE))
    }

    /// `load()`.
    pub fn load(&self) -> Outcome<()> {
        let text = match std::fs::read(&self.path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(crate::store::io_failure(&error)),
        };
        // `JSON.parse` fails on a byte order mark: a `SyntaxError`, which the store ignores.
        let Some(parsed) = js::parse(&text).filter(|_| !text.starts_with('\u{feff}')) else { return Ok(()) };
        if let Some(members) = decode_file(&parsed) {
            *self.members.lock().unwrap_or_else(PoisonError::into_inner) = members;
        }
        Ok(())
    }

    /// `subscribe(listener)`: the listener gets the member key of each change.
    pub fn subscribe(&self, listener: impl Fn(&str) + Send + Sync + 'static) {
        self.listeners.lock().unwrap_or_else(PoisonError::into_inner).push(Arc::new(listener));
    }

    fn member(&self, key: &str) -> MemberLevels {
        self.members
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, levels)| levels.clone())
            .unwrap_or_default()
    }

    /// `levels(key)`.
    pub fn levels(&self, key: &str) -> Vec<(String, String)> {
        self.member(key).agents
    }

    /// `serverLevel(key)`.
    pub fn server_level(&self, key: &str) -> Option<String> {
        self.member(key).server
    }

    /// `snapshot(key, hidden)`: `{ server, agents: [{ agentId, level }] }`.
    pub fn snapshot(&self, key: &str, hidden: &[String]) -> Value {
        let member = self.member(key);
        let agents: Vec<Value> = member
            .agents
            .iter()
            .filter(|(agent, _)| !hidden.contains(agent))
            .map(|(agent, level)| json!({ "agentId": agent, "level": level }))
            .collect();
        json!({ "server": member.server, "agents": agents })
    }

    /// `set(key, { agentId, level })`.
    pub async fn set(&self, key: &str, agent_id: &str, level: Option<&str>) -> Outcome<Value> {
        self.update(|members| {
            let current = members.iter().find(|(name, _)| name == key).map(|(_, levels)| levels.clone()).unwrap_or_default();
            let mut agents: Vec<(String, String)> = match level {
                None => current.agents.into_iter().filter(|(agent, _)| agent != agent_id).collect(),
                Some(level) => {
                    let existing = current.agents.iter().any(|(agent, _)| agent == agent_id);
                    if existing {
                        current
                            .agents
                            .into_iter()
                            .map(|(agent, old)| if agent == agent_id { (agent, level.to_string()) } else { (agent, old) })
                            .collect()
                    } else {
                        with_entry(&current.agents, agent_id, level.to_string())
                    }
                }
            };
            if agents.len() > AGENT_NOTIFICATION_LEVEL_LIMIT {
                agents.drain(..agents.len() - AGENT_NOTIFICATION_LEVEL_LIMIT);
            }
            Some(with_entry(members, key, MemberLevels { server: current.server, agents }))
        })
        .await?;
        self.changed(key);
        Ok(self.snapshot(key, &[]))
    }

    /// `setServer(key, level)`.
    pub async fn set_server(&self, key: &str, level: Option<&str>) -> Outcome<Value> {
        self.update(|members| {
            let agents = members.iter().find(|(name, _)| name == key).map(|(_, levels)| levels.agents.clone()).unwrap_or_default();
            Some(with_entry(members, key, MemberLevels { server: level.map(str::to_string), agents }))
        })
        .await?;
        self.changed(key);
        Ok(self.snapshot(key, &[]))
    }

    /// `removeMember(key)`.
    pub async fn remove_member(&self, key: &str) -> Outcome<()> {
        self.update(|members| {
            members.iter().any(|(name, _)| name == key).then(|| members.iter().filter(|(name, _)| name != key).cloned().collect())
        })
        .await
    }

    fn changed(&self, key: &str) {
        let listeners: Vec<Listener> = self.listeners.lock().unwrap_or_else(PoisonError::into_inner).clone();
        for listener in listeners {
            listener(key);
        }
    }

    async fn update(
        &self,
        change: impl FnOnce(&[(String, MemberLevels)]) -> Option<Vec<(String, MemberLevels)>>,
    ) -> Outcome<()> {
        let _permit = self.writes.lock().await;
        let current = self.members.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let Some(members) = change(&current) else { return Ok(()) };
        let kept: Vec<(String, MemberLevels)> =
            members.into_iter().filter(|(_, levels)| levels.server.is_some() || !levels.agents.is_empty()).collect();
        let text = format!("{}\n", js::stringify(&file_value(&kept)));
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || codebot_services::fsutil::write_atomically(&path, &text, false))
            .await
            .map_err(|error| Failure::plain(error.to_string()))?
            .map_err(|error| crate::store::io_failure(&error))?;
        *self.members.lock().unwrap_or_else(PoisonError::into_inner) = kept;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn levels_are_written_and_read_in_the_typescript_format() {
        let folder = tempfile::tempdir().unwrap();
        let store = AgentNotificationLevelStore::in_folder(folder.path());
        store.load().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        store.subscribe(move |key| record.lock().unwrap().push(key.to_string()));
        assert_eq!(store.set_server(OWNER_NOTIFICATION_KEY, Some("needs-me")).await.unwrap(), json!({"server": "needs-me", "agents": []}));
        store.set(OWNER_NOTIFICATION_KEY, "b", Some("nothing")).await.unwrap();
        store.set(OWNER_NOTIFICATION_KEY, "7", Some("all")).await.unwrap();
        let text = std::fs::read_to_string(folder.path().join(AGENT_NOTIFICATION_LEVELS_FILE)).unwrap();
        assert_eq!(text, "{\"version\":2,\"members\":{\"owner\":{\"server\":\"needs-me\",\"agents\":{\"7\":\"all\",\"b\":\"nothing\"}}}}\n");
        let again = AgentNotificationLevelStore::in_folder(folder.path());
        again.load().unwrap();
        assert_eq!(again.snapshot(OWNER_NOTIFICATION_KEY, &[]), store.snapshot(OWNER_NOTIFICATION_KEY, &[]));
        store.set_server(OWNER_NOTIFICATION_KEY, None).await.unwrap();
        store.set(OWNER_NOTIFICATION_KEY, "b", None).await.unwrap();
        store.set(OWNER_NOTIFICATION_KEY, "7", None).await.unwrap();
        let empty = std::fs::read_to_string(folder.path().join(AGENT_NOTIFICATION_LEVELS_FILE)).unwrap();
        assert_eq!(empty, "{\"version\":2,\"members\":{}}\n");
        assert_eq!(seen.lock().unwrap().len(), 6);
    }

    #[test]
    fn version_one_and_bad_files_are_read_as_typescript_reads_them() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(AGENT_NOTIFICATION_LEVELS_FILE);
        std::fs::write(&path, r#"{"version":1,"members":{"owner":{"a":"nothing","b":"loud"}}}"#).unwrap();
        let store = AgentNotificationLevelStore::new(path.clone());
        store.load().unwrap();
        assert_eq!(store.snapshot("owner", &[]), json!({"server": null, "agents": [{"agentId": "a", "level": "nothing"}]}));
        std::fs::write(&path, "not json").unwrap();
        let store = AgentNotificationLevelStore::new(path);
        store.load().unwrap();
        assert_eq!(store.snapshot("owner", &[]), json!({"server": null, "agents": []}));
    }
}
