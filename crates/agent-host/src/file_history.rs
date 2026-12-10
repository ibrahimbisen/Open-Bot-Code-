//! `ThreadFileHistory` (`src/backend/agent/thread-file-history.ts`): the files that the agent's shell commands read and
//! the folders they worked in, per provider thread. The turn engine finds them in the finished items and records them
//! (`fileHistory.record`); a new provider session gets them as its file history.
//!
//! Owner: RT-WIRE3.
use crate::host::AgentHost;
use crate::ports::PortRequest;
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// `FILE_LIMIT`.
const FILE_LIMIT: usize = 200;
/// `FOLDER_LIMIT`.
const FOLDER_LIMIT: usize = 50;

struct History {
    agent_id: String,
    paths: Vec<String>,
    folders: Vec<String>,
}

/// The file history of one host.
#[derive(Default)]
pub struct FileHistory {
    /// `#threads`, in the order of a JS `Map` (a thread that records moves to the end).
    threads: Mutex<Vec<(String, History)>>,
}

/// `isAbsolute(path)` of `node:path` on this platform.
pub fn is_absolute(path: &str) -> bool {
    if cfg!(windows) {
        let bytes = path.as_bytes();
        let separator = |byte: u8| byte == b'/' || byte == b'\\';
        bytes.first().is_some_and(|first| separator(*first))
            || (bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && separator(bytes[2]))
    } else {
        path.starts_with('/')
    }
}

/// `append(list, paths, limit)`: each absolute path moves to the end; the oldest leave over the limit.
fn append(list: &mut Vec<String>, paths: &Value, limit: usize) -> bool {
    let Some(paths) = paths.as_array() else { return false };
    let mut recorded = false;
    for path in paths {
        let Some(path) = path.as_str().filter(|path| is_absolute(path)) else { continue };
        list.retain(|known| known != path);
        list.push(path.to_string());
        if list.len() > limit {
            list.remove(0);
        }
        recorded = true;
    }
    recorded
}

impl FileHistory {
    fn threads(&self) -> MutexGuard<'_, Vec<(String, History)>> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `record(agentId, threadId, paths, folders = [])`.
    pub fn record(&self, agent_id: &str, thread_id: &str, paths: &Value, folders: &Value) {
        let mut threads = self.threads();
        let index = threads.iter().position(|(id, _)| id == thread_id);
        let mut history = match index {
            Some(index) => threads.remove(index).1,
            None => History { agent_id: agent_id.to_string(), paths: Vec::new(), folders: Vec::new() },
        };
        let recorded_paths = append(&mut history.paths, paths, FILE_LIMIT);
        let recorded_folders = append(&mut history.folders, folders, FOLDER_LIMIT);
        match (recorded_paths || recorded_folders, index) {
            // Recorded: the thread moves to the end.
            (true, _) => threads.push((thread_id.to_string(), history)),
            // Nothing recorded: a known thread keeps its place, a new one is not kept.
            (false, Some(index)) => threads.insert(index, (thread_id.to_string(), history)),
            (false, None) => {}
        }
    }

    /// `paths(agentId, threadId)`: the agent's other threads first, then the preferred thread.
    pub fn paths(&self, agent_id: &str, thread_id: Option<&str>) -> Vec<String> {
        self.entries(agent_id, thread_id, |history| &history.paths)
    }

    /// `folders(agentId, threadId)`.
    pub fn folders(&self, agent_id: &str, thread_id: Option<&str>) -> Vec<String> {
        self.entries(agent_id, thread_id, |history| &history.folders)
    }

    fn entries(&self, agent_id: &str, thread_id: Option<&str>, kind: impl Fn(&History) -> &Vec<String>) -> Vec<String> {
        let threads = self.threads();
        let mut entries: Vec<String> = threads
            .iter()
            .filter(|(id, history)| Some(id.as_str()) != thread_id && history.agent_id == agent_id)
            .flat_map(|(_, history)| kind(history).iter().cloned())
            .collect();
        let preferred = thread_id.and_then(|thread| threads.iter().find(|(id, _)| id == thread));
        if let Some((_, history)) = preferred.filter(|(_, history)| history.agent_id == agent_id) {
            entries.extend(kind(history).iter().cloned());
        }
        entries
    }

    /// `forgetThread(threadId)`.
    pub fn forget_thread(&self, thread_id: &str) {
        self.threads().retain(|(id, _)| id != thread_id);
    }

    /// `forgetAgent(agentId)`.
    pub fn forget_agent(&self, agent_id: &str) {
        self.threads().retain(|(_, history)| history.agent_id != agent_id);
    }

    /// `clear()`.
    pub fn clear(&self) {
        self.threads().clear();
    }
}

fn text(request: &PortRequest<'_>, index: usize) -> Result<String, String> {
    request.str_arg(index).map(str::to_string)
}

/// The `fileHistory.*` ports of the turn engine (`deps.fileHistory`: the loop's `ThreadFileHistory`).
pub fn register_ports(host: &Arc<AgentHost>, scope: &'static str) {
    let ports = host.ports();
    let weak = Arc::downgrade(host);
    let history = weak.clone();
    ports.answer(scope, "fileHistory.record", move |request| {
        let host = history.upgrade().ok_or("The agent service has stopped.")?;
        let (agent, thread) = (text(request, 0)?, text(request, 1)?);
        // `folders: unknown = []`: an argument that is not there is the empty list.
        host.file_history().record(&agent, &thread, request.arg(2), request.arg(3));
        Ok(Value::Null)
    });
    let history = weak.clone();
    ports.answer(scope, "fileHistory.forgetAgent", move |request| {
        let host = history.upgrade().ok_or("The agent service has stopped.")?;
        host.file_history().forget_agent(&text(request, 0)?);
        Ok(Value::Null)
    });
    ports.answer(scope, "fileHistory.clear", move |_| {
        let host = weak.upgrade().ok_or("The agent service has stopped.")?;
        host.file_history().clear();
        Ok(Value::Null)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_thread_that_records_moves_to_the_end_and_the_preferred_thread_comes_last() {
        let history = FileHistory::default();
        history.record("a", "t1", &json!(["/x", "relative", 3]), &json!([]));
        history.record("a", "t2", &json!(["/y"]), &json!(["/w"]));
        history.record("b", "t3", &json!(["/z"]), &json!([]));
        assert_eq!(history.paths("a", Some("t1")), vec!["/y", "/x"]);
        assert_eq!(history.paths("a", None), vec!["/x", "/y"]);
        history.record("a", "t1", &json!(["/v"]), &Value::Null);
        assert_eq!(history.paths("a", None), vec!["/y", "/x", "/v"], "t1 moved to the end");
        history.record("a", "t2", &json!(["not absolute"]), &json!([]));
        assert_eq!(history.paths("a", None), vec!["/y", "/x", "/v"], "nothing recorded: t2 keeps its place");
        assert_eq!(history.folders("a", Some("t2")), vec!["/w"]);
        assert!(history.paths("b", Some("t1")) == vec!["/z"], "a thread of another agent is not preferred");
        history.forget_agent("a");
        assert!(history.paths("a", None).is_empty());
    }

    #[test]
    fn a_list_keeps_its_newest_entries_and_moves_a_repeated_path_to_the_end() {
        let mut list = Vec::new();
        let paths: Vec<String> = (0..=FILE_LIMIT).map(|index| format!("/f{index}")).collect();
        assert!(append(&mut list, &json!(paths), FILE_LIMIT));
        assert_eq!(list.len(), FILE_LIMIT);
        assert_eq!(list.first().map(String::as_str), Some("/f1"));
        append(&mut list, &json!(["/f1"]), FILE_LIMIT);
        assert_eq!(list.last().map(String::as_str), Some("/f1"));
        assert!(!append(&mut list, &json!("/f2"), FILE_LIMIT), "a value that is not a list records nothing");
    }
}
