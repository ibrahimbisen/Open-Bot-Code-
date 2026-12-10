//! The instructions file of an agent workspace as the turns see it:
//! - the reads of `src/backend/agent/workspace-instructions.ts` (`readAgentInstructionsFile`,
//!   `promptInstructionsFile`, `missingInstructionFileNames`): `AGENTS.md`, else `CLAUDE.md`, in the real workspace
//!   folder; a link must stay inside that folder;
//! - `InstructionsChanges` (`src/backend/agent/instructions-changes.ts`): a turn that changed the file gets an
//!   "instructions changed" message, unless the change was a save from the app;
//! - the `instructions.*` ports of the turn engine (`deps.instructions`).
//!
//! Owner: RT-WIRE3.
use crate::host::AgentHost;
use crate::ports::{Answer, PortRequest};
use codebot_runtime::js_text::{js_trim, utf16_head, utf16_len};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// `AGENT_INSTRUCTION_FILE_NAMES`.
pub const FILE_NAMES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
/// `INPUT_LIMITS.agentInstructionsFile`.
pub const FILE_LIMIT: usize = 32_000;
/// `AGENT_INSTRUCTIONS_READ_LIMIT`.
const READ_LIMIT: u64 = (FILE_LIMIT * 8) as u64;
/// `AGENT_INSTRUCTIONS_FILE_BYTES`.
const PROMPT_BYTES: u64 = (FILE_LIMIT * 4) as u64;

/// Why a read of the instructions file gave no text (`AgentInstructionsFileRefused` or `AgentInstructionsFileFailed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadProblem {
    TooLarge,
    Outside,
    Read,
}

struct Found {
    file_name: &'static str,
    path: PathBuf,
    size: u64,
}

/// `realpath` of Node: the real path, or nothing.
fn real_path(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// `isPathInside(root, target)` of two real paths.
fn inside(root: &Path, target: &Path) -> bool {
    target.strip_prefix(root).is_ok()
}

/// `findFile(workspace)`: the first file name that is a file, or a link to a file inside the workspace.
fn find_file(workspace: &str) -> Result<Option<Found>, ReadProblem> {
    let Some(root) = real_path(Path::new(workspace)) else { return Ok(None) };
    for file_name in FILE_NAMES {
        let candidate = root.join(file_name);
        let Ok(entry) = std::fs::symlink_metadata(&candidate) else { continue };
        if !(entry.is_file() || entry.file_type().is_symlink()) {
            continue;
        }
        let path = if entry.is_file() {
            candidate
        } else {
            match real_path(&candidate) {
                Some(path) => path,
                None => continue,
            }
        };
        if !inside(&root, &path) {
            return Err(ReadProblem::Outside);
        }
        let Ok(target) = std::fs::symlink_metadata(&path) else { continue };
        if !target.is_file() {
            continue;
        }
        return Ok(Some(Found { file_name, path, size: target.len() }));
    }
    Ok(None)
}

/// `readStart(file, limit)`: the first `min(size, limit)` bytes as UTF-8 text.
fn read_start(found: &Found, limit: u64) -> Result<String, ReadProblem> {
    use std::io::Read;
    let file = std::fs::File::open(&found.path).map_err(|_| ReadProblem::Read)?;
    let mut buffer = Vec::new();
    file.take(found.size.min(limit)).read_to_end(&mut buffer).map_err(|_| ReadProblem::Read)?;
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

/// `readAgentInstructionsFile(workspace).text`: the editor text (empty when there is no file).
pub fn read_text(workspace: &str) -> Result<String, ReadProblem> {
    let Some(found) = find_file(workspace)? else { return Ok(String::new()) };
    if found.size > READ_LIMIT {
        return Err(ReadProblem::TooLarge);
    }
    read_start(&found, READ_LIMIT)
}

/// `readAgentInstructionsFile(workspace)` as the IPC value (`AgentInstructionsFile`).
pub fn read_file(workspace: &str) -> Result<Value, ReadProblem> {
    let found = find_file(workspace)?;
    let file_name = found.as_ref().map_or("AGENTS.md", |found| found.file_name);
    let text = match &found {
        Some(found) if found.size > READ_LIMIT => return Err(ReadProblem::TooLarge),
        Some(found) => read_start(found, READ_LIMIT)?,
        None => String::new(),
    };
    Ok(json!({ "fileName": file_name, "exists": found.is_some(), "text": text }))
}

/// `promptInstructionsFile(workspace, cliReads)`: the trimmed text for the prompt (at most
/// `INPUT_LIMITS.agentInstructionsFile` UTF-16 units), or `null`.
pub fn prompt_instructions_file(workspace: &str, cli_reads: &[String]) -> Value {
    let Ok(Some(found)) = find_file(workspace) else { return Value::Null };
    let Ok(read) = read_start(&found, PROMPT_BYTES) else { return Value::Null };
    let text = js_trim(&read);
    let read_by_cli = cli_reads.iter().any(|name| name == found.file_name)
        || cli_reads
            .iter()
            .any(|name| real_path(&Path::new(workspace).join(name)).is_some_and(|path| path == found.path));
    json!({
        "fileName": found.file_name,
        "text": utf16_head(text, FILE_LIMIT),
        "truncated": utf16_len(text) > FILE_LIMIT || found.size > PROMPT_BYTES,
        "readByCli": read_by_cli,
    })
}

/// `missingInstructionFileNames(workspace)`: the file names with no entry (`ENOENT`) in the workspace folder.
pub fn missing_instruction_file_names(workspace: &str) -> Vec<&'static str> {
    FILE_NAMES
        .into_iter()
        .filter(|name| {
            std::fs::symlink_metadata(Path::new(workspace).join(name))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        })
        .collect()
}

/// `currentText(workspace)`: the text, or `None` when the file could not be read.
fn current_text(workspace: &str) -> Option<String> {
    read_text(workspace).ok()
}

/// The file text before the running turns of one agent (`Baseline`). A turn end keeps the object it found at its
/// start, as TypeScript does, even when the map has a new one after the read.
struct Baseline {
    text: Option<String>,
    turns: HashSet<String>,
    saves: u64,
}

type SharedBaseline = Arc<Mutex<Baseline>>;

#[derive(Default)]
struct State {
    agents: HashMap<String, SharedBaseline>,
    saving: HashMap<String, String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `InstructionsChanges` of one host.
#[derive(Default)]
pub struct InstructionsChanges {
    state: Arc<Mutex<State>>,
}

/// The file read of a turn start or end runs off the agent thread.
async fn read_off_thread(workspace: String) -> Option<String> {
    tokio::task::spawn_blocking(move || current_text(&workspace)).await.ok().flatten()
}

impl InstructionsChanges {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// `startTurn(agentId, turnId, workspace)`, part one: the new baseline when the agent needs its text read.
    fn begin(&self, agent_id: &str, turn_id: &str) -> Option<SharedBaseline> {
        let mut state = self.state();
        if let Some(known) = state.agents.get(agent_id) {
            lock(known).turns.insert(turn_id.to_string());
            return None;
        }
        let turns = HashSet::from([turn_id.to_string()]);
        let baseline = Arc::new(Mutex::new(Baseline { text: None, turns, saves: 0 }));
        state.agents.insert(agent_id.to_string(), Arc::clone(&baseline));
        Some(baseline)
    }

    /// `startTurn`, part two: `baseline.text ??= text` (a save meanwhile keeps its text).
    fn set_baseline(baseline: &SharedBaseline, text: Option<String>) {
        let mut baseline = lock(baseline);
        if baseline.text.is_none() {
            baseline.text = text;
        }
    }

    /// `startTurn(agentId, turnId, workspace)`.
    pub async fn start_turn(&self, agent_id: &str, turn_id: &str, workspace: &str) {
        if let Some(baseline) = self.begin(agent_id, turn_id) {
            let text = read_off_thread(workspace.to_string()).await;
            Self::set_baseline(&baseline, text);
        }
    }

    /// `finishTurn`, part one: the baseline and its save count, when the turn is in it.
    fn baseline_of(&self, agent_id: &str, turn_id: &str) -> Option<(SharedBaseline, u64)> {
        let state = self.state();
        let baseline = state.agents.get(agent_id)?;
        let saves = {
            let held = lock(baseline);
            if !held.turns.contains(turn_id) {
                return None;
            }
            held.saves
        };
        Some((Arc::clone(baseline), saves))
    }

    /// `finishTurn(agentId, turnId, workspace)`: the change `{ before, after }`, or `null`.
    pub async fn finish_turn(&self, agent_id: &str, turn_id: &str, workspace: Option<&str>) -> Value {
        let Some((baseline, saves)) = self.baseline_of(agent_id, turn_id) else { return Value::Null };
        let Some(workspace) = workspace else {
            self.drop_turn(agent_id, turn_id);
            return Value::Null;
        };
        let after = read_off_thread(workspace.to_string()).await;
        self.finish(agent_id, turn_id, &baseline, saves, after)
    }

    /// `finishTurn`, after the read.
    fn finish(&self, agent_id: &str, turn_id: &str, baseline: &SharedBaseline, saves: u64, after: Option<String>) -> Value {
        let mut state = self.state();
        let mut held = lock(baseline);
        held.turns.remove(turn_id);
        if held.turns.is_empty() {
            state.agents.remove(agent_id);
        }
        if held.saves != saves {
            return Value::Null;
        }
        if after.is_some() && after.as_ref() == state.saving.get(agent_id) {
            held.text = after;
            return Value::Null;
        }
        let before = held.text.clone();
        if after.is_some() {
            held.text = after.clone();
        }
        match (before, after) {
            (Some(before), Some(after)) if before != after => json!({ "before": before, "after": after }),
            _ => Value::Null,
        }
    }

    /// `dropTurn(agentId, turnId)`.
    pub fn drop_turn(&self, agent_id: &str, turn_id: &str) {
        let mut state = self.state();
        let Some(baseline) = state.agents.get(agent_id) else { return };
        let empty = {
            let mut held = lock(baseline);
            held.turns.remove(turn_id) && held.turns.is_empty()
        };
        if empty {
            state.agents.remove(agent_id);
        }
    }

    /// `saving(agentId, text)`: called before the app writes the file; the returned function is called after it.
    pub fn saving(&self, agent_id: &str, text: &str) -> Box<dyn FnOnce(bool) + Send> {
        self.state().saving.insert(agent_id.to_string(), text.to_string());
        let state = Arc::clone(&self.state);
        let (agent_id, text) = (agent_id.to_string(), text.to_string());
        Box::new(move |written| {
            let mut state = lock(&state);
            state.saving.remove(&agent_id);
            let Some(baseline) = state.agents.get(&agent_id).filter(|_| written) else { return };
            let mut held = lock(baseline);
            held.text = Some(text);
            held.saves += 1;
        })
    }
}

const STOPPED: &str = "The agent service has stopped.";

fn texts(request: &PortRequest<'_>) -> Result<(String, String), String> {
    Ok((request.str_arg(0)?.to_string(), request.str_arg(1)?.to_string()))
}

/// The `instructions.*` ports of the turn engine.
pub fn register_ports(host: &Arc<AgentHost>, scope: &'static str) {
    let ports = host.ports();
    let weak = Arc::downgrade(host);
    let changes = weak.clone();
    ports.answer_async(scope, "instructions.startTurn", move |request| {
        let Some(host) = changes.upgrade() else { return Answer::Now(Err(STOPPED.into())) };
        let read = texts(request).and_then(|(agent, turn)| Ok((agent, turn, request.str_arg(2)?.to_string())));
        let (agent, turn, workspace) = match read {
            Ok(read) => read,
            Err(error) => return Answer::Now(Err(error)),
        };
        let Some(baseline) = host.instructions().begin(&agent, &turn) else { return Answer::Now(Ok(Value::Null)) };
        Answer::Later(Box::pin(async move {
            let text = read_off_thread(workspace).await;
            InstructionsChanges::set_baseline(&baseline, text);
            Ok(Value::Null)
        }))
    });
    let changes = weak.clone();
    ports.answer_async(scope, "instructions.finishTurn", move |request| {
        let Some(host) = changes.upgrade() else { return Answer::Now(Err(STOPPED.into())) };
        let (agent, turn) = match texts(request) {
            Ok(read) => read,
            Err(error) => return Answer::Now(Err(error)),
        };
        // `workspace: string | undefined`: `null` crosses for `undefined`.
        let workspace = request.arg(2).as_str().map(str::to_string);
        Answer::Later(Box::pin(async move {
            Ok(host.instructions().finish_turn(&agent, &turn, workspace.as_deref()).await)
        }))
    });
    ports.answer(scope, "instructions.dropTurn", move |request| {
        let host = weak.upgrade().ok_or(STOPPED)?;
        let (agent, turn) = texts(request)?;
        host.instructions().drop_turn(&agent, &turn);
        Ok(Value::Null)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("codebot-instructions-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("folder");
        path
    }

    #[test]
    fn the_file_is_agents_md_then_claude_md_and_a_missing_file_is_empty() {
        let root = folder("find");
        let workspace = root.to_str().expect("path");
        assert_eq!(read_text(workspace), Ok(String::new()));
        assert_eq!(read_file(workspace).expect("file")["exists"], json!(false));
        std::fs::write(root.join("CLAUDE.md"), "claude").expect("write");
        assert_eq!(read_text(workspace), Ok("claude".into()));
        std::fs::write(root.join("AGENTS.md"), "  agents \n").expect("write");
        assert_eq!(read_file(workspace).expect("file")["fileName"], json!("AGENTS.md"));
        let prompt = prompt_instructions_file(workspace, &["CLAUDE.md".into()]);
        assert_eq!(prompt, json!({ "fileName": "AGENTS.md", "text": "agents", "truncated": false, "readByCli": false }));
        assert!(missing_instruction_file_names(workspace).is_empty());
        assert_eq!(read_text("/no/such/folder"), Ok(String::new()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_workspace_is_refused() {
        let root = folder("outside");
        let other = folder("outside-target");
        std::fs::write(other.join("notes.md"), "secret").expect("write");
        std::os::unix::fs::symlink(other.join("notes.md"), root.join("AGENTS.md")).expect("link");
        assert_eq!(read_text(root.to_str().expect("path")), Err(ReadProblem::Outside));
        assert_eq!(prompt_instructions_file(root.to_str().expect("path"), &[]), Value::Null);
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(other);
    }

    #[test]
    fn a_turn_that_changed_the_file_reports_the_change_but_a_save_does_not() {
        let changes = InstructionsChanges::default();
        let first = changes.begin("a", "t1").expect("new baseline");
        InstructionsChanges::set_baseline(&first, Some("one".into()));
        assert!(changes.begin("a", "t2").is_none());
        let (baseline, saves) = changes.baseline_of("a", "t1").expect("t1");
        assert_eq!(changes.finish("a", "t1", &baseline, saves, Some("two".into())), json!({ "before": "one", "after": "two" }));
        let done = changes.saving("a", "three");
        let (baseline, saves) = changes.baseline_of("a", "t2").expect("t2");
        assert_eq!(changes.finish("a", "t2", &baseline, saves, Some("three".into())), Value::Null, "the app's own save");
        done(true);
        assert!(changes.state().agents.is_empty(), "the last turn removed the baseline");
        assert!(changes.state().saving.is_empty());

        let third = changes.begin("a", "t3").expect("new baseline");
        changes.saving("a", "four")(true);
        InstructionsChanges::set_baseline(&third, Some("old".into()));
        assert_eq!(lock(&third).text.as_deref(), Some("four"), "a save during the read wins");
        let (baseline, saves) = changes.baseline_of("a", "t3").expect("t3");
        changes.saving("a", "five")(true);
        assert_eq!(changes.finish("a", "t3", &baseline, saves, Some("six".into())), Value::Null, "a save during the turn");

        let fourth = changes.begin("b", "t4").expect("new baseline");
        InstructionsChanges::set_baseline(&fourth, None);
        let (baseline, saves) = changes.baseline_of("b", "t4").expect("t4");
        assert_eq!(changes.finish("b", "t4", &baseline, saves, Some("x".into())), Value::Null, "no text before");

        changes.begin("c", "t5").expect("new baseline");
        changes.drop_turn("c", "t5");
        assert!(changes.state().agents.is_empty());
        assert!(changes.baseline_of("c", "t5").is_none());
    }
}
