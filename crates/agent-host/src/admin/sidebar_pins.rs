//! `SidebarPinStore` (`src/main/sidebar-pin-store.ts`) and the pin rules of `packages/contracts/src/ipc-sidebar-pins.ts`:
//! the pinned chats of the owner (`owner`) and of each team member, in `<userData>/codebot-sidebar-pins-v1.json`
//! (`{"version":1,"members":{...}}` and a line end).
//!
//! The same file, the same merge of pins (the new list first, then the kept pins of hidden agents, each once, at most
//! [`SIDEBAR_PIN_LIMIT`]), the same `updatedAt`, and the same "no write when nothing changed". Changes run one at a time
//! (the TS `Semaphore(1)`: the caller holds the store's lock); a failed write keeps the old pins.
use super::js_object::JsObject;
use crate::error::{AgentError, AgentResult};
use crate::files;
use codebot_db::schema::now_iso;
use codebot_runtime::js_text::utf16_len;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// `OWNER_PIN_KEY`.
pub const OWNER_PIN_KEY: &str = "owner";
/// `SIDEBAR_PINS_FILE` of `application-services.ts`.
pub const FILE_NAME: &str = "codebot-sidebar-pins-v1.json";
/// `SIDEBAR_PIN_LIMIT`.
pub const SIDEBAR_PIN_LIMIT: usize = 1000;
const IDENTIFIER_LIMIT: usize = 128;

/// `SidebarPin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// `agent` or `channel`.
    pub kind: String,
    pub id: String,
}

impl Pin {
    /// `sidebarPinKey(pin)`.
    fn key(&self) -> String {
        format!("{}:{}", self.kind, self.id)
    }

    fn to_json(&self) -> Value {
        json!({ "kind": self.kind, "id": self.id })
    }
}

/// `isSidebarPin`: only `kind` and `id`, a known kind, an identifier.
pub fn decode_pin(value: &Value) -> Option<Pin> {
    let object = value.as_object()?;
    if !object.keys().all(|key| key == "kind" || key == "id") {
        return None;
    }
    let kind = object.get("kind")?.as_str().filter(|kind| matches!(*kind, "agent" | "channel"))?;
    let id = object.get("id")?.as_str().filter(|id| !id.is_empty() && utf16_len(id) <= IDENTIFIER_LIMIT)?;
    Some(Pin { kind: kind.to_string(), id: id.to_string() })
}

/// `parseSetSidebarPinsInput`: `{ items }` with a valid list (at most [`SIDEBAR_PIN_LIMIT`] pins, each once).
pub fn parse_set_sidebar_pins_input(value: &Value) -> AgentResult<Vec<Pin>> {
    let refused = || AgentError::invalid("Invalid pinned chats request.");
    let object = value.as_object().ok_or_else(refused)?;
    if object.keys().any(|key| key != "items") {
        return Err(refused());
    }
    let items = object.get("items").and_then(Value::as_array).ok_or_else(refused)?;
    if items.len() > SIDEBAR_PIN_LIMIT {
        return Err(refused());
    }
    let pins: Vec<Pin> = items.iter().map(decode_pin).collect::<Option<_>>().ok_or_else(refused)?;
    let keys: HashSet<String> = pins.iter().map(Pin::key).collect();
    if keys.len() != pins.len() {
        return Err(refused());
    }
    Ok(pins)
}

/// `MemberPins`.
#[derive(Debug, Clone, PartialEq)]
struct MemberPins {
    items: Vec<Pin>,
    updated_at: String,
}

/// `merged(current, items, hidden)`.
fn merged(current: Option<&MemberPins>, items: &[Pin], hidden: &HashSet<String>) -> Vec<Pin> {
    let kept = current.map(|member| member.items.as_slice()).unwrap_or_default().iter().filter(|pin| pin.kind == "agent" && hidden.contains(&pin.id));
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for pin in items.iter().chain(kept) {
        if seen.insert(pin.key()) {
            result.push(pin.clone());
        }
    }
    result.truncate(SIDEBAR_PIN_LIMIT);
    result
}

/// `samePins(left, right)`.
fn same_pins(left: &[Pin], right: &[Pin]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| a.key() == b.key())
}

/// `decodeFile(parsed)`.
fn decode_file(parsed: &Value) -> Option<Vec<(String, MemberPins)>> {
    let file = parsed.as_object()?;
    if file.get("version") != Some(&json!(1)) && file.get("version").and_then(Value::as_f64) != Some(1.0) {
        return None;
    }
    let members = file.get("members")?.as_object()?;
    // `Object.entries` order: array-index keys first.
    let mut ordered = JsObject::new();
    for (key, value) in members {
        ordered.insert(key.clone(), value.clone());
    }
    let mut decoded = Vec::new();
    for (key, value) in ordered.iter() {
        let Some(member) = value.as_object() else { continue };
        let (Some(Value::Array(items)), Some(Value::String(updated_at))) = (member.get("items"), member.get("updatedAt"))
        else {
            continue;
        };
        let pins: Vec<Pin> = items.iter().filter_map(decode_pin).collect();
        decoded.push((key.clone(), MemberPins { items: merged(None, &pins, &HashSet::new()), updated_at: updated_at.clone() }));
    }
    Some(decoded)
}

/// The pinned chats of this computer's server.
pub struct SidebarPinStore {
    path: PathBuf,
    /// `#members`, in `Object.entries` order.
    members: Vec<(String, MemberPins)>,
}

impl SidebarPinStore {
    /// `new SidebarPinStore(<userData>/codebot-sidebar-pins-v1.json)` and `load()`.
    pub fn load(user_data: &Path) -> AgentResult<Self> {
        let path = user_data.join(FILE_NAME);
        let members = files::read_preference(&path, decode_file)?.unwrap_or_default();
        Ok(Self { path, members })
    }

    fn member(&self, key: &str) -> Option<&MemberPins> {
        self.members.iter().find(|(member, _)| member == key).map(|(_, pins)| pins)
    }

    /// `snapshot(key, hidden)`: `{ items, updatedAt }` without the pins of hidden agents.
    pub fn snapshot(&self, key: &str, hidden: &HashSet<String>) -> Value {
        let member = self.member(key);
        let items: Vec<Value> = member
            .map(|member| member.items.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|pin| !(pin.kind == "agent" && hidden.contains(&pin.id)))
            .map(Pin::to_json)
            .collect();
        json!({ "items": items, "updatedAt": member.map(|member| member.updated_at.clone()) })
    }

    /// `set(key, items, hidden)`: true when the pins changed (the listeners get `key`).
    pub fn set(&mut self, key: &str, items: &[Pin], hidden: &HashSet<String>) -> AgentResult<bool> {
        let next = merged(self.member(key), items, hidden);
        self.update(key, Some(next))
    }

    /// `seed(key, items, hidden)`: only a member with no pins yet gets them.
    pub fn seed(&mut self, key: &str, items: &[Pin], hidden: &HashSet<String>) -> AgentResult<bool> {
        let next = if self.member(key).is_some() { None } else { Some(merged(None, items, hidden)) };
        self.update(key, next)
    }

    /// `removeMember(key)`.
    pub fn remove_member(&mut self, key: &str) -> AgentResult<()> {
        if self.member(key).is_none() {
            return Ok(());
        }
        let rest: Vec<(String, MemberPins)> = self.members.iter().filter(|(member, _)| member != key).cloned().collect();
        self.save(rest)
    }

    /// `#update(key, change)`.
    fn update(&mut self, key: &str, items: Option<Vec<Pin>>) -> AgentResult<bool> {
        let current = self.member(key);
        let Some(items) = items else { return Ok(false) };
        if current.is_some_and(|current| same_pins(&current.items, &items)) {
            return Ok(false);
        }
        let pins = MemberPins { items, updated_at: now_iso() };
        let mut members = self.members.clone();
        match members.iter_mut().find(|(member, _)| member == key) {
            Some(entry) => entry.1 = pins,
            None => members.push((key.to_string(), pins)),
        }
        // `{ ...this.#members, [key]: ... }` keeps the JS key order (array-index keys first).
        let mut ordered = JsObject::new();
        for (member, _) in &members {
            ordered.insert(member.clone(), Value::Null);
        }
        let sorted: Vec<(String, MemberPins)> = ordered
            .iter()
            .filter_map(|(member, _)| members.iter().find(|(candidate, _)| candidate == member).cloned())
            .collect();
        self.save(sorted)?;
        Ok(true)
    }

    /// `#save(members)`: `writePreferenceFile(path, { version: 1, members })`, then the members.
    fn save(&mut self, members: Vec<(String, MemberPins)>) -> AgentResult<()> {
        let mut stored = Map::new();
        for (key, pins) in &members {
            stored.insert(
                key.clone(),
                json!({ "items": pins.items.iter().map(Pin::to_json).collect::<Vec<_>>(), "updatedAt": pins.updated_at }),
            );
        }
        files::write_json_atomically(&self.path, &json!({ "version": 1, "members": stored }), false)
            .map_err(files::io_failure)?;
        self.members = members;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pins(list: &[(&str, &str)]) -> Vec<Pin> {
        list.iter().map(|(kind, id)| Pin { kind: kind.to_string(), id: id.to_string() }).collect()
    }

    #[test]
    fn set_seed_and_hidden_pins() {
        let folder = tempfile::tempdir().unwrap();
        let mut store = SidebarPinStore::load(folder.path()).unwrap();
        assert_eq!(store.snapshot(OWNER_PIN_KEY, &HashSet::new()), json!({ "items": [], "updatedAt": null }));
        let hidden: HashSet<String> = ["h".to_string()].into();
        assert!(store.set(OWNER_PIN_KEY, &pins(&[("agent", "a"), ("agent", "h"), ("channel", "c")]), &HashSet::new()).unwrap());
        assert!(!store.seed(OWNER_PIN_KEY, &pins(&[("agent", "x")]), &HashSet::new()).unwrap());
        // A hidden agent keeps its pin while the visible list changes.
        assert!(store.set(OWNER_PIN_KEY, &pins(&[("channel", "c"), ("agent", "a")]), &hidden).unwrap());
        let snapshot = store.snapshot(OWNER_PIN_KEY, &hidden);
        assert_eq!(snapshot["items"], json!([{ "kind": "channel", "id": "c" }, { "kind": "agent", "id": "a" }]));
        assert!(!store.set(OWNER_PIN_KEY, &pins(&[("channel", "c"), ("agent", "a")]), &hidden).unwrap(), "no change");
        assert!(store.seed("7", &pins(&[("agent", "a")]), &HashSet::new()).unwrap());
        let text = std::fs::read_to_string(folder.path().join(FILE_NAME)).unwrap();
        assert!(text.starts_with(r#"{"version":1,"members":{"7":"#), "{text}");
        let again = SidebarPinStore::load(folder.path()).unwrap();
        assert_eq!(again.snapshot(OWNER_PIN_KEY, &HashSet::new())["items"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn pin_requests() {
        let refused = "Invalid pinned chats request.";
        assert_eq!(parse_set_sidebar_pins_input(&json!({ "items": [], "x": 1 })).unwrap_err().message, refused);
        assert_eq!(
            parse_set_sidebar_pins_input(&json!({ "items": [{ "kind": "agent", "id": "a" }, { "kind": "agent", "id": "a" }] }))
                .unwrap_err()
                .message,
            refused
        );
        assert_eq!(parse_set_sidebar_pins_input(&json!({ "items": [{ "kind": "task", "id": "a" }] })).unwrap_err().message, refused);
        assert_eq!(parse_set_sidebar_pins_input(&json!({ "items": [{ "kind": "agent", "id": "a" }] })).unwrap(), pins(&[("agent", "a")]));
    }
}
