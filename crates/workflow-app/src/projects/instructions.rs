//! The instructions file of an agent workspace (`readAgentInstructionsFile` and `saveAgentInstructionsFile`,
//! src/backend/agent/workspace-instructions.ts): `AGENTS.md`, else `CLAUDE.md`, in the real workspace folder; a link
//! must stay inside that folder.
use crate::contracts::limits;
use crate::fail::Failure;
use crate::files::{FileFailure, write_atomic};
use std::io::Read;
use std::path::{Path, PathBuf};

/// `AGENT_INSTRUCTION_FILE_NAMES`.
const FILE_NAMES: &[&str] = &["AGENTS.md", "CLAUDE.md"];
/// `AGENT_INSTRUCTIONS_READ_LIMIT`.
const READ_LIMIT: u64 = (limits::AGENT_INSTRUCTIONS_FILE * 8) as u64;

#[derive(Debug)]
pub enum InstructionsError {
    /// `AgentInstructionsFileRefused`: "too-large", "outside" or "changed".
    Refused(&'static str),
    /// `AgentInstructionsFileFailed`: the file system error.
    Failed(FileFailure),
}

/// `AgentInstructionsFile`.
#[derive(Debug, Clone, PartialEq)]
pub struct InstructionsFile {
    pub file_name: &'static str,
    pub exists: bool,
    pub text: String,
}

struct FoundFile {
    file_name: &'static str,
    path: PathBuf,
    size: u64,
    mode: u32,
}

fn mode_of(meta: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        if meta.permissions().readonly() { 0o444 } else { 0o666 }
    }
}

fn real(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(|p| PathBuf::from(codebot_workflows::project_service::strip_verbatim(&p.to_string_lossy())))
}

/// `isPathInside(root, target)` for two real paths.
fn path_inside(root: &Path, target: &Path) -> bool {
    target.starts_with(root)
}

fn find_file(workspace: &str) -> Result<Option<FoundFile>, InstructionsError> {
    let Ok(root) = real(Path::new(workspace)) else { return Ok(None) };
    for file_name in FILE_NAMES {
        let joined = root.join(file_name);
        let Ok(entry) = std::fs::symlink_metadata(&joined) else { continue };
        if !(entry.is_file() || entry.file_type().is_symlink()) {
            continue;
        }
        let path = if entry.is_file() {
            joined
        } else {
            match real(&joined) {
                Ok(path) => path,
                Err(_) => continue,
            }
        };
        if !path_inside(&root, &path) {
            return Err(InstructionsError::Refused("outside"));
        }
        let Ok(target) = std::fs::symlink_metadata(&path) else { continue };
        if !target.is_file() {
            continue;
        }
        return Ok(Some(FoundFile { file_name, path, size: target.len(), mode: mode_of(&target) }));
    }
    Ok(None)
}

fn read_start(file: &FoundFile, limit: u64) -> Result<String, InstructionsError> {
    let failed = |error| InstructionsError::Failed(FileFailure::new(error, "open", &file.path));
    let handle = std::fs::File::open(&file.path).map_err(failed)?;
    let mut buffer = Vec::new();
    handle.take(file.size.min(limit)).read_to_end(&mut buffer).map_err(|error| {
        InstructionsError::Failed(FileFailure::new(error, "read", &file.path))
    })?;
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

fn editor_text(found: Option<&FoundFile>) -> Result<String, InstructionsError> {
    let Some(found) = found else { return Ok(String::new()) };
    if found.size > READ_LIMIT {
        return Err(InstructionsError::Refused("too-large"));
    }
    read_start(found, READ_LIMIT)
}

/// `readAgentInstructionsFile`.
pub fn read(workspace: &str) -> Result<InstructionsFile, InstructionsError> {
    let found = find_file(workspace)?;
    Ok(InstructionsFile {
        file_name: found.as_ref().map_or("AGENTS.md", |f| f.file_name),
        exists: found.is_some(),
        text: editor_text(found.as_ref())?,
    })
}

/// `saveAgentInstructionsFile`: refused with "changed" when the file is no longer `expected`.
pub fn save(workspace: &str, text: &str, expected: &str) -> Result<InstructionsFile, InstructionsError> {
    let found = find_file(workspace)?;
    if editor_text(found.as_ref())? != expected {
        return Err(InstructionsError::Refused("changed"));
    }
    let file_name = found.as_ref().map_or("AGENTS.md", |f| f.file_name);
    let path = match &found {
        Some(found) => found.path.clone(),
        None => real(Path::new(workspace))
            .map_err(|error| InstructionsError::Failed(FileFailure::new(error, "realpath", Path::new(workspace))))?
            .join(file_name),
    };
    write_atomic(&path, text.as_bytes()).map_err(InstructionsError::Failed)?;
    if let Some(found) = &found
        && found.mode != 0o600
    {
        set_mode(&path, found.mode).map_err(|error| InstructionsError::Failed(FileFailure::new(error, "chmod", &path)))?;
    }
    Ok(InstructionsFile { file_name, exists: true, text: text.to_owned() })
}

fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let mut permissions = std::fs::metadata(path)?.permissions();
        permissions.set_readonly(mode & 0o200 == 0);
        std::fs::set_permissions(path, permissions)
    }
}

/// The text of the agent's instructions for a project view: empty when the file cannot be read (`#agentInstructions`).
pub fn text_or_empty(workspace: &str) -> String {
    read(workspace).map(|file| file.text).unwrap_or_default()
}

/// `#writeInstructions`: read, then save over what was read. A file system failure is that error; a refusal is
/// `error.agent.instructionsSaveFailed`.
pub fn write(workspace: &str, text: &str) -> Result<(), Failure> {
    let outcome = read(workspace).and_then(|current| save(workspace, text, &current.text));
    match outcome {
        Ok(_) => Ok(()),
        Err(InstructionsError::Failed(failure)) => Err(failure.into()),
        Err(InstructionsError::Refused(_)) => Err(Failure::text(crate::text::text("error.agent.instructionsSaveFailed"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_found_read_and_saved_with_its_mode() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let workspace = dir.path().to_string_lossy().into_owned();
        assert_eq!(read(&workspace).ok(), Some(InstructionsFile { file_name: "AGENTS.md", exists: false, text: String::new() }));
        std::fs::write(dir.path().join("CLAUDE.md"), "old").unwrap_or_else(|e| panic!("{e}"));
        #[cfg(unix)]
        set_mode(&dir.path().join("CLAUDE.md"), 0o644).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(text_or_empty(&workspace), "old");
        write(&workspace, "new").unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(std::fs::read_to_string(dir.path().join("CLAUDE.md")).ok().as_deref(), Some("new"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("CLAUDE.md")).map(|m| m.permissions().mode() & 0o777).ok();
            assert_eq!(mode, Some(0o644));
        }
        assert!(matches!(save(&workspace, "x", "stale"), Err(InstructionsError::Refused("changed"))));
        let missing = write("/no/such/folder/for/codebot", "x");
        assert!(missing.as_ref().is_err_and(|f| f.message.starts_with("ENOENT: no such file or directory, realpath")));
    }
}
