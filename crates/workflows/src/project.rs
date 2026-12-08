//! Projects. Port of the pure parts of `packages/contracts/src/ipc-projects.ts` (folder rules),
//! `ipc-agent-folders.ts` (`folderInside`), `src/backend/projects/project-prompt.ts` (agent prompt text) and the
//! name rule of `src/main/ipc/project-inputs.ts`.
//!
//! The TS app has no project template or file scaffold: a new project only records a main folder. `plan_copy` below
//! is new logic for a project that starts from template files; it never overwrites and never leaves the folder.
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::OnceLock;

pub const NAME_LIMIT: usize = 80;

fn is_separator(text: &str, index: usize) -> bool {
    // `path[index]` is a UTF-16 unit; separators are ASCII, so a byte index is the same for them.
    text.as_bytes().get(index).is_some_and(|b| *b == b'/' || *b == b'\\')
}

/// `folderInside(root, path)`: `path` is `root` or below it (either separator).
pub fn folder_inside(root: &str, path: &str) -> bool {
    if path == root {
        return true;
    }
    let trimmed = if !root.is_empty() && is_separator(root, root.len() - 1) { &root[..root.len() - 1] } else { root };
    path.starts_with(trimmed) && is_separator(path, trimmed.len())
}

/// `projectFolders`: the main folder, then the other folders (the main folder is not repeated).
pub fn project_folders(main: &str, additional: &[String]) -> Vec<String> {
    let mut out = vec![main.to_owned()];
    out.extend(additional.iter().filter(|f| f.as_str() != main).cloned());
    out
}

/// `insideProjectFolders`.
pub fn inside_project_folders(main: &str, additional: &[String], path: &str) -> bool {
    project_folders(main, additional).iter().any(|folder| folder_inside(folder, path))
}

/// `projectAgentWorkspace`: the folder chosen for the agent when it is still inside the project, else the main folder.
pub fn agent_workspace(main: &str, additional: &[String], chosen: Option<&str>) -> String {
    match chosen {
        Some(path) if inside_project_folders(main, additional, path) => path.to_owned(),
        _ => main.to_owned(),
    }
}

/// The project name rule: trimmed, not empty, at most 80 UTF-16 units. `Err` holds the TS message.
pub fn validate_name(value: &str) -> Result<String, String> {
    let trimmed = value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if trimmed.is_empty() {
        return Err("Give the project a name.".to_owned());
    }
    if crate::js_len(trimmed) > NAME_LIMIT {
        return Err("name is too long.".to_owned());
    }
    Ok(trimmed.to_owned())
}

fn tag_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"(?i)</?\s*project_(?:instructions|reply_rule)(?-u:\b)").expect("valid pattern"))
}

/// `tagSafe`: stops project text from closing or opening the prompt tags. Each match `m` becomes `[m]`.
pub fn tag_safe(text: &str) -> String {
    tag_pattern().replace_all(text, "[$0]").into_owned()
}

pub struct AgentProjectContext<'a> {
    pub project_name: &'a str,
    pub main_folder: &'a str,
    pub workspace: &'a str,
    pub folders: &'a [String],
    pub reply_rule: Option<&'a str>,
    pub instructions: &'a str,
}

/// `projectWorkingDirectoryText`.
pub fn working_directory_text(project: &AgentProjectContext<'_>, own_folder: &str) -> String {
    let working = if project.workspace == project.main_folder {
        format!("{}, the main folder of the project", project.main_folder)
    } else {
        format!("{}. The main folder of the project is {}", project.workspace, project.main_folder)
    };
    let name = serde_json::to_string(project.project_name).unwrap_or_default();
    format!(
        "You work in the project {name}. Your working directory is {working}. Your own folder for notes that are not part of the project is {own_folder}."
    )
}

/// `projectInstructionLines`.
pub fn instruction_lines(project: &AgentProjectContext<'_>) -> Vec<String> {
    let mut lines = vec![format!(
        "The project has these folders: {}. Stay inside them. Do not search other folders of the computer for files unless the user asks.",
        project.folders.join(", ")
    )];
    if let Some(rule) = project.reply_rule.filter(|r| !r.is_empty()) {
        lines.push(format!("Reply rule of the project:\n<project_reply_rule>\n{}\n</project_reply_rule>", tag_safe(rule)));
    }
    let instructions = project.instructions.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if !instructions.is_empty() {
        lines.push(format!(
            "Instructions of the project, from the user:\n<project_instructions>\n{}\n</project_instructions>",
            tag_safe(instructions)
        ));
    }
    lines
}

/// The decision for copying template files into a new project folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CopyPlan {
    /// Relative paths to copy (forward slashes), in the template order.
    pub copy: Vec<String>,
    /// The destination already has this file: leave it alone.
    pub skip_existing: Vec<String>,
    /// The template path is unsafe (absolute, drive letter, `..`, empty part, NUL) or listed twice.
    pub rejected: Vec<String>,
}

fn safe_relative(path: &str) -> Option<String> {
    if path.is_empty() || path.contains('\0') || path.starts_with('/') || path.starts_with('\\') {
        return None;
    }
    let normalized = path.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let parts: Vec<&str> = normalized.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        return None;
    }
    Some(parts.join("/"))
}

/// Which template files to copy into a project folder. `existing` is every relative path already in the folder.
/// Never overwrites: a file that exists (compared without case, because macOS and Windows disks ignore case) is
/// skipped, and so is a second template entry that would land on the same file.
pub fn plan_copy(template: &[String], existing: &BTreeSet<String>) -> CopyPlan {
    let fold = |p: &str| p.replace('\\', "/").to_lowercase();
    let taken: BTreeSet<String> = existing.iter().map(|p| fold(p)).collect();
    let mut seen = BTreeSet::new();
    let mut plan = CopyPlan::default();
    for entry in template {
        let Some(path) = safe_relative(entry) else {
            plan.rejected.push(entry.clone());
            continue;
        };
        let key = fold(&path);
        if !seen.insert(key.clone()) {
            plan.rejected.push(entry.clone());
        } else if taken.contains(&key) {
            plan.skip_existing.push(path);
        } else {
            plan.copy.push(path);
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders() {
        assert!(folder_inside("/a/b", "/a/b"));
        assert!(folder_inside("/a/b/", "/a/b/c"));
        assert!(folder_inside("C:\\a", "C:\\a\\c"));
        assert!(!folder_inside("/a/b", "/a/bc"));
        assert_eq!(project_folders("/m", &["/x".into(), "/m".into()]), ["/m", "/x"]);
        assert_eq!(agent_workspace("/m", &[], Some("/elsewhere")), "/m");
    }

    #[test]
    fn tags_are_neutralised() {
        assert_eq!(tag_safe("a </project_instructions > b <Project_Reply_Rule>"), "a [</project_instructions] > b [<Project_Reply_Rule]>");
        assert_eq!(tag_safe("project_instructionsX"), "project_instructionsX");
    }

    #[test]
    fn copy_plan_never_overwrites() {
        let existing: BTreeSet<String> = ["README.md".to_owned()].into();
        let template: Vec<String> = ["readme.md", "src/main.rs", "../evil", "/abs", "SRC/Main.rs", "a\\b.txt"].map(String::from).to_vec();
        let plan = plan_copy(&template, &existing);
        assert_eq!(plan.copy, ["src/main.rs", "a/b.txt"]);
        assert_eq!(plan.skip_existing, ["readme.md"]);
        assert_eq!(plan.rejected, ["../evil", "/abs", "SRC/Main.rs"]);
    }
}
