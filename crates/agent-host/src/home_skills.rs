//! The `homeSkills.*` ports of the thread lifecycle (`src/backend/home-skills.ts`): the skill folders of the user's
//! home (`~/.agents/skills`) and of a workspace, read by `codebot-catalog` (the same code as the `catalog:skills.*`
//! routes of the Electron app). The home is the host's home (`os.homedir()` of the app, or the isolated home of a dev
//! run, see `crates/core/src/channels/agent.rs`). Owner: RT-WIRE3.
use crate::host::AgentHost;
use codebot_catalog::skills::{list_home_skills, skill_folder_names, user_skill_folder_names};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

const STOPPED: &str = "The agent service has stopped.";

/// Registers `homeSkills.listHomeSkills []`, `homeSkills.skillFolderNames [directory]` and
/// `homeSkills.userSkillFolderNames [directory]` for `scope`.
pub fn register_ports(host: &Arc<AgentHost>, scope: &'static str) {
    let ports = host.ports();
    let weak = Arc::downgrade(host);
    ports.answer(scope, "homeSkills.listHomeSkills", move |_| {
        let host = weak.upgrade().ok_or(STOPPED)?;
        Ok(home_skills(host.home()))
    });
    ports.answer(scope, "homeSkills.skillFolderNames", |request| {
        Ok(json!(skill_folder_names(Path::new(request.str_arg(0)?))))
    });
    ports.answer(scope, "homeSkills.userSkillFolderNames", |request| {
        Ok(json!(user_skill_folder_names(Path::new(request.str_arg(0)?))))
    });
}

/// `listHomeSkills()`: `[{slug, description, directory, file}]`.
pub fn home_skills(home: &Path) -> Value {
    let skills = list_home_skills(home).into_iter().map(|skill| {
        json!({
            "slug": skill.slug,
            "description": skill.description,
            "directory": skill.directory.display().to_string(),
            "file": skill.file.display().to_string(),
        })
    });
    Value::Array(skills.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_skills_of_the_home_folder() {
        let home = tempfile::tempdir().expect("a temp folder");
        let folder = home.path().join(".agents").join("skills").join("notes");
        std::fs::create_dir_all(&folder).expect("the skill folder");
        std::fs::write(folder.join("SKILL.md"), "---\nname: notes\ndescription: Take notes.\n---\nBody\n").expect("the skill");
        let skills = home_skills(home.path());
        assert_eq!(skills.as_array().map(Vec::len), Some(1), "{skills}");
        assert_eq!(skills[0]["slug"], "notes");
        assert_eq!(home_skills(&home.path().join("none")), json!([]));
    }
}
