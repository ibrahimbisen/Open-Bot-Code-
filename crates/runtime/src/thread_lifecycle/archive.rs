//! `CodexArchiveRetries` (`src/backend/agent/codex-archive-retries.ts`): Codex sessions that could not be archived
//! because another Codex app still writes to them, kept in `provider-archive-retries.json` (session id → newest turn id) and
//! archived later when they did not change.
//!
//! The pending table is loaded once and cached, like the TS `#pending` map. It keeps the insertion order of a JS `Map`;
//! the file is written in the property order of `Object.fromEntries`. The TS write semaphore has no Rust counterpart:
//! the lifecycle runs one operation at a time.
use super::ctx::{Client, Res, effect, error_of, hook_error, is_defect, js_json, js_order, sync};
use crate::provider_errors::{is_codex_thread_in_use, is_missing_provider_session_error};
use crate::turn_lifecycle::TurnPorts;
use serde_json::{Map, Value, json};

#[derive(Debug, Default, Clone)]
pub struct ArchiveRetries {
    pending: Option<Vec<(String, Value)>>,
}

impl ArchiveRetries {
    /// `archive(client, threadId)`.
    pub fn archive(&mut self, ports: &mut dyn TurnPorts, path: &str, client: &Client, thread_id: &str) -> Res<()> {
        let Some(failure) = Self::try_archive(ports, client, thread_id)? else { return Ok(()) };
        if !is_codex_thread_in_use(&failure) || !client.has("newestTurnId") {
            return Self::log_failure(ports, client, &failure);
        }
        let newest = match effect(ports, "client.newestTurnId", &[client.arg(), json!(thread_id)]) {
            Ok(newest) => newest,
            Err(e) if is_defect(&e) => return Err(e),
            Err(e) => return Self::log_failure(ports, client, &error_of(&e)),
        };
        self.load(ports, path);
        let pending = self.pending.get_or_insert_with(Vec::new);
        match pending.iter_mut().find(|(id, _)| id == thread_id) {
            Some(entry) => entry.1 = newest,
            None => pending.push((thread_id.to_string(), newest)),
        }
        self.save(ports, path);
        Ok(())
    }

    /// `retry(client)`.
    pub fn retry(&mut self, ports: &mut dyn TurnPorts, path: &str, client: &Client) -> Res<()> {
        if !client.has("archiveThread") || !client.has("newestTurnId") {
            return Ok(());
        }
        self.load(ports, path);
        let pending = self.pending.clone().unwrap_or_default();
        let mut settled: Vec<String> = Vec::new();
        for (thread_id, turn_id) in &pending {
            if Self::settles(ports, client, thread_id, turn_id)? {
                settled.push(thread_id.clone());
            }
        }
        if settled.is_empty() {
            return Ok(());
        }
        self.load(ports, path);
        if let Some(current) = self.pending.as_mut() {
            current.retain(|(id, _)| !settled.contains(id));
        }
        self.save(ports, path);
        Ok(())
    }

    /// `#settles(client, threadId, turnId)`.
    fn settles(ports: &mut dyn TurnPorts, client: &Client, thread_id: &str, turn_id: &Value) -> Res<bool> {
        if !client.has("newestTurnId") {
            return Ok(false);
        }
        let newest = match effect(ports, "client.newestTurnId", &[client.arg(), json!(thread_id)]) {
            Ok(newest) => newest,
            Err(e) if is_defect(&e) => return Err(e),
            Err(e) => return Ok(is_missing_provider_session_error(&error_of(&e), &client.provider)),
        };
        if newest != *turn_id {
            // "Kept a replaced Codex session that has new turns from another Codex app."
            return Ok(true);
        }
        let Some(failure) = Self::try_archive(ports, client, thread_id)? else { return Ok(true) };
        if is_missing_provider_session_error(&failure, &client.provider) {
            return Ok(true);
        }
        if !is_codex_thread_in_use(&failure) {
            Self::log_failure(ports, client, &failure)?;
        }
        Ok(false)
    }

    /// `#tryArchive(client, threadId)`: the error of a failed archive, `None` when it worked or the client cannot archive.
    fn try_archive(ports: &mut dyn TurnPorts, client: &Client, thread_id: &str) -> Res<Option<Value>> {
        if !client.has("archiveThread") {
            return Ok(None);
        }
        match effect(ports, "client.archiveThread", &[client.arg(), json!(thread_id)]) {
            Ok(_) => Ok(None),
            Err(e) if is_defect(&e) => Err(e),
            Err(e) => Ok(Some(error_of(&e))),
        }
    }

    fn log_failure(ports: &mut dyn TurnPorts, client: &Client, error: &Value) -> Res<()> {
        sync(ports, "hooks.logReleaseFailure", &[json!(client.provider), hook_error(error)])?;
        Ok(())
    }

    /// `#load()`: the cached table, else the file. A missing or unreadable file and a file that is not a record of
    /// strings and nulls give an empty table (TS logs a warning for the last).
    fn load(&mut self, ports: &mut dyn TurnPorts, path: &str) {
        if self.pending.is_some() {
            return;
        }
        let stored = effect(ports, "fs.readFile", &[json!(path), json!("utf8")]).ok().and_then(|text| text.as_str().and_then(decode_pending));
        self.pending = Some(stored.unwrap_or_default());
    }

    /// `#save(pending)`: written to `<path>.tmp`, then renamed. A failure is only logged in TS.
    fn save(&self, ports: &mut dyn TurnPorts, path: &str) {
        let mut record = Map::new();
        for (id, turn) in self.pending.iter().flatten() {
            record.insert(id.clone(), turn.clone());
        }
        let text = js_json(&Value::Object(js_order(record)));
        let staged = format!("{path}.tmp");
        if effect(ports, "fs.writeFile", &[json!(staged), json!(text), json!({ "mode": 0o600 })]).is_ok() {
            let _ = effect(ports, "fs.rename", &[json!(staged), json!(path)]);
        }
    }
}

/// `Schema.fromJsonString(Schema.Record(Schema.String, Schema.NullOr(Schema.String)))`, then
/// `new Map(Object.entries(...))`.
fn decode_pending(text: &str) -> Option<Vec<(String, Value)>> {
    let Ok(Value::Object(record)) = serde_json::from_str::<Value>(text) else { return None };
    if !record.values().all(|v| v.is_null() || v.is_string()) {
        return None;
    }
    Some(js_order(record).into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_file_shapes() {
        assert_eq!(decode_pending(r#"{"b":"t1","2":null}"#), Some(vec![("2".into(), Value::Null), ("b".into(), json!("t1"))]));
        assert_eq!(decode_pending(r#"{"b":1}"#), None);
        assert_eq!(decode_pending("[]"), None);
        assert_eq!(decode_pending("{"), None);
    }
}
