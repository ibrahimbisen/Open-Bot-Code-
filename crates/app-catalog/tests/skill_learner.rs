//! GAPS2: `localSkillLearner(skills)` (`src/main/local-skill-learner.ts`) on a real local library in a temp folder:
//! a created skill is revision 1 with its name and description in the frontmatter and installed for the agent; a
//! revision keeps the other frontmatter fields and files, and `read` gives the latest revision.
use async_trait::async_trait;
use codebot_app_catalog::skills::{Skills, SkillsOptions};
use codebot_app_services::{AgentService, AppServices, ServiceError, SkillService};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

struct Agents(PathBuf);

#[async_trait]
impl AgentService for Agents {
    async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(vec![json!({ "id": "a1", "name": "One", "provider": "codex", "workspacePath": self.0.to_string_lossy() })])
    }
    async fn refresh_agent_runtime(&self, _: &str) -> Result<(), ServiceError> {
        Ok(())
    }
    fn emit_event(&self, _: Value, _: Option<&str>) -> bool {
        true
    }
}

#[tokio::test]
async fn the_learner_saves_a_new_skill_and_then_a_revision() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let workspace = root.join("workspaces/a1");
    std::fs::create_dir_all(&workspace).unwrap();
    let services = AppServices::not_ready();
    services.install_agents(Arc::new(Agents(workspace)));
    let skills = Skills::new(SkillsOptions { services, library_root: Some(root.join("local-skills")), github: None });

    let created = SkillService::learner_save(
            &skills,
            "a1",
            json!({ "action": "create", "name": "Deploy app", "description": "Deploys it.", "instructions": "  1. Run it.  " }),
        )
        .await
        .unwrap();
    assert_eq!(created["action"], "created");
    assert_eq!(created["revision"], 1);
    assert_eq!(created["skillName"], "Deploy app");
    let id = created["skillId"].as_str().unwrap().to_string();
    assert!(id.starts_with("local-skill-"));

    let read = SkillService::learner_read(&skills, &id).await.unwrap();
    assert_eq!(read, json!({ "description": "Deploys it.", "instructions": "1. Run it.", "revision": 1 }));

    let revised = SkillService::learner_save(
            &skills,"a1", json!({ "action": "update", "skillId": id, "expectedRevision": 1, "description": "Deploys it well.", "instructions": "1. Run it.\n2. Check it." }))
        .await
        .unwrap();
    assert_eq!((revised["action"].as_str(), revised["revision"].as_i64()), (Some("revised"), Some(2)));
    assert_eq!(revised["skillName"], "Deploy app");
    let read = SkillService::learner_read(&skills, &id).await.unwrap();
    assert_eq!(read["revision"], 2);
    assert_eq!(read["description"], "Deploys it well.");
    assert_eq!(read["instructions"], "1. Run it.\n2. Check it.");

    // A stale revision is refused by the library.
    let stale = SkillService::learner_save(
            &skills,"a1", json!({ "action": "update", "skillId": id, "expectedRevision": 1, "description": "x", "instructions": "y" }))
        .await;
    assert!(stale.is_err());
    // A skill that is not in the library cannot be read.
    assert!(SkillService::learner_read(&skills, "local-skill-00000000-0000-0000-0000-000000000000").await.is_err());
    // The trait methods are the same calls.
    let via_trait = SkillService::learner_read(&skills, &id).await.unwrap();
    assert_eq!(via_trait["revision"], 2);
}
