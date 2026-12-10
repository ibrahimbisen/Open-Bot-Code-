//! The agent's instructions file (`AGENTS.md` or `CLAUDE.md` in its workspace): `createAgentInstructionsFiles`
//! (src/main/agent-instructions-files.ts) over `readAgentInstructionsFile`, `saveAgentInstructionsFile` and
//! `agentInstructionsRevealPath` (src/backend/agent/workspace-instructions.ts).
use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use super::Prefs;
use super::agents::{find_agent, list_agents};
use super::fail::{Failure, Outcome};
use super::inputs::AGENT_INSTRUCTIONS_READ_LIMIT;
use super::texts;

/// `AGENT_INSTRUCTION_FILE_NAMES`.
pub const FILE_NAMES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];

/// Why a file is refused (`AgentInstructionsFileRefused`) or failed (`AgentInstructionsFileFailed`).
#[derive(Debug)]
enum Problem {
    TooLarge,
    Outside,
    Changed,
    Read,
    Write,
}

impl Problem {
    /// The texts of `run` in agent-instructions-files.ts (plain errors: no reference).
    fn failure(self) -> Failure {
        Failure::text(match self {
            Problem::TooLarge => texts::INSTRUCTIONS_TOO_LARGE,
            Problem::Outside => texts::INSTRUCTIONS_OUTSIDE,
            Problem::Changed => texts::INSTRUCTIONS_CHANGED,
            Problem::Read => texts::INSTRUCTIONS_READ_FAILED,
            Problem::Write => texts::INSTRUCTIONS_SAVE_FAILED,
        })
    }
}

struct Found {
    file_name: &'static str,
    path: PathBuf,
    size: u64,
    #[cfg_attr(not(unix), allow(dead_code))]
    mode: u32,
}

#[cfg(unix)]
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o777
}

#[cfg(not(unix))]
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    if meta.permissions().readonly() { 0o444 } else { 0o666 }
}

/// `isPathInside(root, target)` of two real paths.
fn inside(root: &Path, target: &Path) -> bool {
    target.strip_prefix(root).is_ok()
}

/// `findFile(workspace)`: the first of the file names that is a file, or a link to a file inside the workspace.
fn find_file(workspace: &Path) -> Result<Option<Found>, Problem> {
    let Ok(root) = codebot_workspace::paths::real_path(workspace) else { return Ok(None) };
    for file_name in FILE_NAMES {
        let candidate = root.join(file_name);
        let Ok(entry) = std::fs::symlink_metadata(&candidate) else { continue };
        if !(entry.is_file() || entry.file_type().is_symlink()) {
            continue;
        }
        let path = if entry.is_file() {
            candidate
        } else {
            match codebot_workspace::paths::real_path(&candidate) {
                Ok(path) => path,
                Err(_) => continue,
            }
        };
        if !inside(&root, &path) {
            return Err(Problem::Outside);
        }
        let Ok(target) = std::fs::symlink_metadata(&path) else { continue };
        if !target.is_file() {
            continue;
        }
        return Ok(Some(Found { file_name, path, size: target.len(), mode: mode_of(&target) }));
    }
    Ok(None)
}

/// `readStart(file, limit)`: the first `min(size, limit)` bytes as UTF-8 text.
fn read_start(found: &Found, limit: u64) -> Result<String, Problem> {
    let mut file = std::fs::File::open(&found.path).map_err(|_| Problem::Read)?;
    let length = found.size.min(limit) as usize;
    let mut buffer = vec![0; length];
    let mut read = 0;
    while read < length {
        match file.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(Problem::Read),
        }
    }
    buffer.truncate(read);
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

/// `editorText(found)`.
fn editor_text(found: Option<&Found>) -> Result<String, Problem> {
    let Some(found) = found else { return Ok(String::new()) };
    if found.size > AGENT_INSTRUCTIONS_READ_LIMIT as u64 {
        return Err(Problem::TooLarge);
    }
    read_start(found, AGENT_INSTRUCTIONS_READ_LIMIT as u64)
}

/// `readAgentInstructionsFile(workspace)`.
fn read_file(workspace: &Path) -> Result<Value, Problem> {
    let found = find_file(workspace)?;
    let file_name = found.as_ref().map_or("AGENTS.md", |found| found.file_name);
    let exists = found.is_some();
    Ok(json!({ "fileName": file_name, "exists": exists, "text": editor_text(found.as_ref())? }))
}

/// `agentInstructionsRevealPath(workspace)`.
fn reveal_path(workspace: &Path) -> Result<PathBuf, Problem> {
    Ok(find_file(workspace)?.map_or_else(|| workspace.to_path_buf(), |found| found.path))
}

/// `saveAgentInstructionsFile(workspace, text, expected)`: refused when the file is not what the editor showed; the
/// file keeps its mode (unless it was 0600, the mode of the new file).
fn save_file(workspace: &Path, text: &str, expected: &str) -> Result<Value, Problem> {
    let found = find_file(workspace)?;
    if editor_text(found.as_ref())? != expected {
        return Err(Problem::Changed);
    }
    let file_name = found.as_ref().map_or("AGENTS.md", |found| found.file_name);
    let path = match &found {
        Some(found) => found.path.clone(),
        None => codebot_workspace::paths::real_path(workspace).map_err(|_| Problem::Write)?.join(file_name),
    };
    super::files::write_atomically(&path, text.as_bytes()).map_err(|_| Problem::Write)?;
    #[cfg(unix)]
    if let Some(found) = &found
        && found.mode != 0o600
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(found.mode)).map_err(|_| Problem::Write)?;
    }
    Ok(json!({ "fileName": file_name, "exists": true, "text": text }))
}

/// `oneAtATimePerKey()`: the saves of one agent run one after the other.
#[derive(Default)]
pub struct PerKey(Mutex<HashMap<String, Arc<Mutex<()>>>>);

impl PerKey {
    pub fn run<T>(&self, key: &str, work: impl FnOnce() -> T) -> T {
        let lock = Arc::clone(self.0.lock().unwrap_or_else(PoisonError::into_inner).entry(key.to_owned()).or_default());
        let result = {
            let _turn = lock.lock().unwrap_or_else(PoisonError::into_inner);
            work()
        };
        // Every clone and drop of a key's lock happens under the map's lock, so the last runner sees the count 2 (the
        // map and its own) and removes the key.
        let mut keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let last = Arc::strong_count(&lock) == 2;
        drop(lock);
        if last {
            keys.remove(key);
        }
        result
    }
}

impl Prefs {
    /// `workspace(agentId)`: the agent's workspace folder, or `error.agent.gone`.
    fn workspace(&self, agent_id: &str) -> Outcome<PathBuf> {
        let agent =
            find_agent(list_agents(&self.services)?, agent_id).ok_or_else(|| Failure::text(texts::AGENT_GONE))?;
        Ok(PathBuf::from(agent.get("workspacePath").and_then(Value::as_str).unwrap_or_default()))
    }

    pub(super) fn read_instructions(&self, agent_id: &str) -> Outcome<Value> {
        read_file(&self.workspace(agent_id)?).map_err(Problem::failure)
    }

    /// `save({ agentId, text, expected })`: the agent service hears of the write (`instructionsSaving`) before it and
    /// whether it happened after it.
    pub(super) fn save_instructions(&self, agent_id: &str, text: &str, expected: &str) -> Outcome<Value> {
        self.instruction_saves.run(agent_id, || {
            let workspace = self.workspace(agent_id)?;
            let done = self.services.agents().instructions_saving(agent_id, text);
            let saved = save_file(&workspace, text, expected);
            done(saved.is_ok());
            saved.map_err(Problem::failure)
        })
    }

    /// `revealPath(agentId)`, then `shell.showItemInFolder(path)`.
    pub(super) fn reveal_instructions(&self, agent_id: &str) -> Outcome<Value> {
        let path = reveal_path(&self.workspace(agent_id)?).map_err(Problem::failure)?;
        let _ = self.desktop.reveal(&path);
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_reads_and_saves_like_the_workspace_service() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = folder.path().join("ws");
        std::fs::create_dir(&workspace).unwrap();
        assert_eq!(read_file(&workspace).unwrap(), json!({ "fileName": "AGENTS.md", "exists": false, "text": "" }));
        std::fs::write(workspace.join("CLAUDE.md"), "hi").unwrap();
        assert_eq!(read_file(&workspace).unwrap(), json!({ "fileName": "CLAUDE.md", "exists": true, "text": "hi" }));
        assert!(matches!(save_file(&workspace, "new", "other"), Err(Problem::Changed)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(workspace.join("CLAUDE.md"), std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        assert_eq!(
            save_file(&workspace, "new", "hi").unwrap(),
            json!({ "fileName": "CLAUDE.md", "exists": true, "text": "new" })
        );
        assert_eq!(std::fs::read_to_string(workspace.join("CLAUDE.md")).unwrap(), "new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(workspace.join("CLAUDE.md")).unwrap().permissions().mode() & 0o777, 0o644);
        }
        std::fs::write(workspace.join("CLAUDE.md"), vec![b'x'; AGENT_INSTRUCTIONS_READ_LIMIT + 1]).unwrap();
        assert!(matches!(read_file(&workspace), Err(Problem::TooLarge)));
        assert_eq!(
            reveal_path(&workspace).unwrap(),
            codebot_workspace::paths::real_path(&workspace.join("CLAUDE.md")).unwrap()
        );
        assert_eq!(reveal_path(&folder.path().join("gone")).unwrap(), folder.path().join("gone"));
        assert!(matches!(save_file(&folder.path().join("gone"), "x", ""), Err(Problem::Write)));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_workspace_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = folder.path().join("ws");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::write(folder.path().join("secret.md"), "s").unwrap();
        std::os::unix::fs::symlink(folder.path().join("secret.md"), workspace.join("AGENTS.md")).unwrap();
        assert!(matches!(read_file(&workspace), Err(Problem::Outside)));
        std::fs::remove_file(workspace.join("AGENTS.md")).unwrap();
        std::fs::write(workspace.join("real.md"), "r").unwrap();
        std::os::unix::fs::symlink(workspace.join("real.md"), workspace.join("AGENTS.md")).unwrap();
        assert_eq!(read_file(&workspace).unwrap(), json!({ "fileName": "AGENTS.md", "exists": true, "text": "r" }));
    }

    #[test]
    fn saves_of_one_agent_wait_for_each_other() {
        let keys = Arc::new(PerKey::default());
        let order = Arc::new(Mutex::new(Vec::new()));
        let first = {
            let (keys, order) = (Arc::clone(&keys), Arc::clone(&order));
            std::thread::spawn(move || {
                keys.run("a", || {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    order.lock().unwrap().push(1);
                })
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(10));
        keys.run("a", || order.lock().unwrap().push(2));
        first.join().unwrap();
        assert_eq!(*order.lock().unwrap(), vec![1, 2]);
        assert!(keys.0.lock().unwrap().is_empty());
    }
}
