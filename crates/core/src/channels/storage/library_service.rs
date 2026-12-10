//! `src/main/library-folders-service.ts` (`LibraryFoldersService`): the Library folders with the agents and the
//! files of the host (the storage scan) that a change refers to.
use super::library::{Action, Context, Snapshot, Store};
use super::usage::Service as Usage;
use crate::agent_groups::Failure;
use codebot_app_services::AppServices;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

/// `KnownFiles`: the agent of each file of the host (`None`: no agent), and the files that workflows made.
struct Known {
    agents: HashMap<String, Option<String>>,
    workflows: HashSet<String>,
}

pub struct Service {
    store: Arc<Store>,
    usage: Arc<Usage>,
    services: AppServices,
    unscanned: Mutex<HashSet<String>>,
}

/// `actionTargets(action, snapshot).fileIds`.
fn file_targets(action: &Action) -> Vec<String> {
    match action {
        Action::Create { file_ids, .. } => file_ids.clone().unwrap_or_default(),
        Action::Place { file_ids, folder_id: Some(_) } => file_ids.clone(),
        Action::Restore { placement, .. } => placement.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

impl Service {
    pub fn new(store: Arc<Store>, usage: Arc<Usage>, services: AppServices) -> Self {
        Self { store, usage, services, unscanned: Mutex::new(HashSet::new()) }
    }

    /// `snapshot()`.
    pub fn snapshot(&self) -> Result<Snapshot, Failure> {
        self.store.snapshot()
    }

    async fn scan(&self) -> Result<(i64, Known), Failure> {
        let (scanned_at, files) = self.usage.host_files().await?;
        let at = codebot_db::schema::parse_iso_millis(&scanned_at).unwrap_or(0);
        let agents = files
            .iter()
            .map(|file| (file["id"].as_str().unwrap_or_default().to_owned(), file["agentId"].as_str().map(str::to_owned)))
            .collect();
        let workflows =
            files.iter().filter(|file| file.get("workflow").is_some()).filter_map(|file| file["id"].as_str().map(str::to_owned)).collect();
        Ok((at, Known { agents, workflows }))
    }

    /// `#lookUp(files, false)`: a scan, and one more after the cache is dropped when a file is not in it.
    async fn look_up(&self, ids: &[String]) -> Result<Known, Failure> {
        let missing = |known: &Known, unscanned: &HashSet<String>| {
            ids.iter().any(|id| !known.agents.contains_key(id) && !unscanned.contains(id))
        };
        let (_, known) = self.scan().await?;
        if !missing(&known, &self.unscanned.lock().unwrap_or_else(PoisonError::into_inner)) {
            return Ok(known);
        }
        self.usage.invalidate();
        let (_, rescanned) = self.scan().await?;
        let mut unscanned = self.unscanned.lock().unwrap_or_else(PoisonError::into_inner);
        for id in ids {
            if !rescanned.agents.contains_key(id) {
                unscanned.insert(id.clone());
            }
        }
        Ok(rescanned)
    }

    /// `change(action)`.
    pub async fn change(&self, action: &Action) -> Result<Snapshot, Failure> {
        let targets = file_targets(action);
        let known = if targets.is_empty() { Known { agents: HashMap::new(), workflows: HashSet::new() } } else { self.look_up(&targets).await? };
        let agent_ids: HashSet<String> = self
            .services
            .agents()
            .list_agents()
            .await?
            .iter()
            .filter_map(|agent| agent["id"].as_str().map(str::to_owned))
            .collect();
        // `placeableAgent`: a file without an agent that no workflow made cannot be placed.
        let file_agent = |id: &str| -> Option<Option<String>> {
            match known.agents.get(id) {
                Some(None) if !known.workflows.contains(id) => None,
                other => other.cloned(),
            }
        };
        self.store.mutate(action, &Context { agent_ids: &agent_ids, file_agent: &file_agent })
    }

    /// `removeFiles(fileIds)`: an error is ignored.
    pub fn remove_files(&self, ids: &[String]) {
        {
            let mut unscanned = self.unscanned.lock().unwrap_or_else(PoisonError::into_inner);
            for id in ids {
                unscanned.remove(id);
            }
        }
        let _ = self.store.remove_files(&ids.iter().cloned().collect());
    }
}

