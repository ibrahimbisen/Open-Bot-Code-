//! Project store from `projects/project-store.ts`, in memory: projects (create, update, delete, list) and per-chat
//! settings, with the record checks of `isProjectSummary` and the CHECK/UNIQUE constraints of the `cb_projects` table.
//! `MemoryProjects` is the fake for the SQL store; it is replayed against operation sequences recorded from the real TS
//! store on a real SQLite database (`tests/ts/record-projects.ts`, time fixed). Runtimes (`defaultRuntime`, chat
//! `runtime`) are carried as opaque JSON: the provider/model checks live in other contracts and are not ported here.
use crate::js_len;
use crate::schedule::to_iso;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const NOT_FOUND: &str = "This project no longer exists.";
const INVALID: &str = "Invalid project record.";
const IDENTIFIER_MAX: usize = 128;
const PATH_MAX: usize = 4096;
const FOLDER_LIMIT: usize = 32;
const AGENTS_LIMIT: usize = 16;

fn bounded(v: &Value, max: usize) -> bool {
    v.as_str().is_some_and(|s| js_len(s) <= max)
}
fn identifier(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty() && js_len(s) <= IDENTIFIER_MAX)
}
fn nullable_bounded(v: &Value, max: usize) -> bool {
    v.is_null() || bounded(v, max)
}
fn avatar_color(v: &Value) -> bool {
    v.as_str().is_some_and(|s| s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// `isProjectSummary` for the fields the store keeps (runtimes are not checked here).
pub fn is_project_summary(v: &Value) -> bool {
    let Some(o) = v.as_object() else { return false };
    let get = |k: &str| o.get(k).unwrap_or(&Value::Null);
    let folders_ok = get("additionalFolders")
        .as_array()
        .is_some_and(|f| f.len() <= FOLDER_LIMIT && f.iter().all(|p| bounded(p, PATH_MAX) && p.as_str().is_some_and(|s| !s.is_empty())));
    let agents_ok = get("agentIds").as_array().is_some_and(|a| a.len() <= AGENTS_LIMIT && a.iter().all(identifier));
    let workspaces_ok = match o.get("agentWorkspaces") {
        None => true,
        Some(Value::Object(m)) => m.len() <= AGENTS_LIMIT && m.iter().all(|(k, f)| !k.is_empty() && js_len(k) <= IDENTIFIER_MAX && bounded(f, PATH_MAX)),
        Some(_) => false,
    };
    identifier(get("id"))
        && bounded(get("name"), 80)
        && (get("color").is_null() || avatar_color(get("color")))
        && bounded(get("mainFolder"), PATH_MAX)
        && folders_ok
        && matches!(get("accessLevel").as_str(), Some("strict" | "normal" | "edit" | "open"))
        && nullable_bounded(get("replyRule"), 2000)
        && bounded(get("instructions"), 32_000)
        && agents_ok
        && workspaces_ok
        && (get("ownerId").is_null() || identifier(get("ownerId")))
        && bounded(get("createdAt"), 160)
        && bounded(get("updatedAt"), 160)
        && nullable_bounded(get("archivedAt"), 160)
}

#[derive(Default)]
pub struct MemoryProjects {
    /// Stored projects in insertion order (listing sorts by created_at, id).
    projects: Vec<Value>,
    /// Command id to the project id of the first run (a repeated command returns the first result).
    receipts: BTreeMap<String, String>,
    chats: BTreeMap<String, Value>,
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// The table's CHECK constraints (SQLite `length()` counts characters).
fn check(project: &Value) -> Result<(), String> {
    let name = project["name"].as_str().unwrap_or("");
    if !(1..=80).contains(&chars(name)) {
        return Err("CHECK constraint failed: length(name) BETWEEN 1 AND 80".into());
    }
    if let Some(rule) = project["replyRule"].as_str()
        && !(1..=2000).contains(&chars(rule))
    {
        return Err("CHECK constraint failed: reply_rule IS NULL OR length(reply_rule) BETWEEN 1 AND 2000".into());
    }
    Ok(())
}

fn stored(project: &Value) -> Value {
    let mut p = project.clone();
    if let Some(m) = p.as_object_mut() {
        m.entry("agentWorkspaces").or_insert(json!({}));
        m.remove("providerUse");
    }
    p
}

fn chat_default(thread_id: &str) -> Value {
    json!({"threadId": thread_id, "runtime": null, "archived": false, "pinned": false, "unseenOutcome": null})
}

impl MemoryProjects {
    pub fn new() -> Self {
        Self::default()
    }
    fn find(&self, id: &str) -> Option<&Value> {
        self.projects.iter().find(|p| p["id"] == id)
    }
    pub fn list(&self) -> Vec<Value> {
        let mut all: Vec<&Value> = self.projects.iter().collect();
        all.sort_by(|a, b| (a["createdAt"].as_str(), a["id"].as_str()).cmp(&(b["createdAt"].as_str(), b["id"].as_str())));
        all.into_iter().cloned().collect()
    }
    pub fn get(&self, id: &str) -> Value {
        self.find(id).cloned().unwrap_or(Value::Null)
    }
    pub fn count(&self) -> usize {
        self.projects.len()
    }
    pub fn created_by(&self, operation_id: &str) -> Value {
        self.receipts.get(&format!("project-create:{operation_id}")).map_or(Value::Null, |id| self.get(id))
    }
    pub fn create(&mut self, project: &Value, operation_id: Option<&str>) -> Result<Value, String> {
        if !is_project_summary(project) {
            return Err(INVALID.into());
        }
        let command = match operation_id {
            Some(op) => format!("project-create:{op}"),
            None => format!("project-created:{}", project["id"].as_str().unwrap_or("")),
        };
        let id = match self.receipts.get(&command) {
            Some(id) => id.clone(),
            None => {
                check(project)?;
                let id = project["id"].as_str().unwrap_or("").to_owned();
                if self.find(&id).is_some() {
                    return Err("UNIQUE constraint failed: cb_projects.project_id".into());
                }
                self.projects.push(stored(project));
                self.receipts.insert(command, id.clone());
                id
            }
        };
        self.find(&id).cloned().ok_or_else(|| NOT_FOUND.to_owned())
    }
    pub fn update(&mut self, id: &str, change: &Value, now_ms: i64) -> Result<Value, String> {
        let current = self.find(id).cloned().ok_or_else(|| NOT_FOUND.to_owned())?;
        let mut next = current;
        if let (Some(m), Some(c)) = (next.as_object_mut(), change.as_object()) {
            for (k, v) in c {
                m.insert(k.clone(), v.clone());
            }
            m.insert("updatedAt".into(), json!(to_iso(now_ms)));
        }
        if !is_project_summary(&next) {
            return Err(INVALID.into());
        }
        check(&next)?;
        let next = stored(&next);
        if let Some(slot) = self.projects.iter_mut().find(|p| p["id"] == id) {
            *slot = next.clone();
        }
        Ok(next)
    }
    pub fn delete(&mut self, id: &str) {
        if self.find(id).is_none() {
            return;
        }
        self.projects.retain(|p| p["id"] != id);
        // `deleteAggregateHistory` forgets the command receipts of the project.
        self.receipts.retain(|_, project| project != id);
    }
    pub fn chat(&self, thread_id: &str) -> Value {
        self.chats.get(thread_id).cloned().unwrap_or_else(|| chat_default(thread_id))
    }
    pub fn set_chat(&mut self, thread_id: &str, change: &Value) -> Value {
        let current = self.chat(thread_id);
        let mut next = current.clone();
        if let (Some(m), Some(c)) = (next.as_object_mut(), change.as_object()) {
            for (k, v) in c {
                m.insert(k.clone(), v.clone());
            }
        }
        if next != current {
            // The stored row keeps only a known unseen outcome.
            let mut row: Map<String, Value> = next.as_object().cloned().unwrap_or_default();
            if !matches!(row.get("unseenOutcome").and_then(Value::as_str), Some("completed" | "failed")) {
                row.insert("unseenOutcome".into(), Value::Null);
            }
            self.chats.insert(thread_id.to_owned(), Value::Object(row));
        }
        next
    }
    pub fn forget_chats(&mut self, thread_ids: &[String]) {
        for t in thread_ids {
            self.chats.remove(t);
        }
    }
    pub fn chats_without_thread(&self) -> Vec<String> {
        self.chats.keys().take(500).cloned().collect()
    }
}

fn wrap(r: Result<Value, String>) -> Value {
    r.unwrap_or_else(|e| json!({"error": e}))
}

/// Replays a recorded operation list (`workflows:projects.scenario`).
pub fn run_scenario(params: &Value) -> Value {
    let mut store = MemoryProjects::new();
    let mut results = Vec::new();
    for op in params["ops"].as_array().into_iter().flatten() {
        let id = op["id"].as_str().unwrap_or("");
        let thread = op["threadId"].as_str().unwrap_or("");
        let result = match op["op"].as_str().unwrap_or("") {
            "create" => wrap(store.create(&op["project"], op["operationId"].as_str())),
            "createdBy" => store.created_by(op["operationId"].as_str().unwrap_or("")),
            "update" => wrap(store.update(id, &op["change"], op["nowMs"].as_i64().unwrap_or(0))),
            "delete" => {
                store.delete(id);
                Value::Null
            }
            "list" => json!(store.list()),
            "get" => store.get(id),
            "count" => json!(store.count()),
            "chat" => store.chat(thread),
            "setChat" => store.set_chat(thread, &op["change"]),
            "forgetChats" => {
                let ids: Vec<String> = op["threadIds"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                store.forget_chats(&ids);
                Value::Null
            }
            "chatsWithoutThread" => json!(store.chats_without_thread()),
            other => json!({"error": format!("unknown op {other}")}),
        };
        results.push(result);
    }
    Value::Array(results)
}
