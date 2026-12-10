//! `channelFolders` (`IPC_ENDPOINTS.channelFolders`): the folders that every member agent of a channel may use. The
//! service is `createChannelFolders` of `src/main/channel-folders.ts`; the channels are `channel-folder-handlers.ts`.
//!
//! The channels come from the channel service (`AppServices::agents`: `channels.store.get`, `channels.setFolders`,
//! which saves the change and tells the app windows and the member agents). A scoped channel for another server goes
//! to that server (`remote`).
use crate::agent_folders::LOCAL_SERVER_ID;
use crate::folders::{coverage, folder_inside, is_directory, is_protected_folder, real_folder};
use crate::inputs;
use crate::ports::{FolderPicker, folder_dialog};
use crate::remote::{self, CHANNEL_FOLDER_LIMIT};
use crate::serial::OneAtATime;
use crate::{blocking, spawned, texts};
use codebot_app_services::{AppServices, Decoder, ServiceError};
use codebot_bridge::server::Registry;
use serde_json::{Value, json};
use std::sync::Arc;

pub const LIST: &str = "agent:channel-folders:list";
pub const CHOOSE: &str = "agent:channel-folders:choose";
pub const ADD: &str = "agent:channel-folders:add";
pub const REMOVE: &str = "agent:channel-folders:remove";
pub const BROWSE: &str = "agent:channel-folders:browse";

/// The request channels.
pub const METHODS: [&str; 5] = [LIST, CHOOSE, ADD, REMOVE, BROWSE];
/// The scoped channels; each answers for another server itself.
pub const SCOPED: [&str; 4] = [LIST, ADD, REMOVE, BROWSE];

pub struct ChannelFoldersConfig {
    pub services: AppServices,
    /// The app data folder (`userDataPath`).
    pub user_data: String,
    pub picker: Arc<FolderPicker>,
}

pub struct ChannelFolders {
    services: AppServices,
    user_data: String,
    picker: Arc<FolderPicker>,
    serial: OneAtATime,
}

/// `channel.folders ?? []`.
fn folders_of(channel: &Value) -> Vec<String> {
    channel
        .get("folders")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

fn refused(path: &str, refusal: &str, list: Value) -> Value {
    json!({ "outcome": "refused", "path": path, "refusal": refusal, "list": list })
}

impl ChannelFolders {
    pub fn new(config: ChannelFoldersConfig) -> Arc<Self> {
        Arc::new(Self::build(config))
    }

    /// The service itself (for `Context::shared`, which keeps it in an `Arc`).
    pub fn build(config: ChannelFoldersConfig) -> Self {
        Self {
            services: config.services,
            user_data: config.user_data,
            picker: config.picker,
            serial: OneAtATime::default(),
        }
    }

    /// `requireChannel(channelId)`: the `Channel`, or "Channel not found.".
    pub async fn require_channel(&self, channel_id: &str) -> Result<Value, ServiceError> {
        self.services.agents().get_channel(channel_id).await
    }

    /// `list(channel)`: `{ folders: [{ path, found }] }`.
    async fn list_of(&self, channel: &Value) -> Value {
        let folders = channel.get("folders").and_then(Value::as_array).cloned().unwrap_or_default();
        blocking(move || {
            let folders: Vec<Value> = folders
                .into_iter()
                .map(|path| {
                    let found = path.as_str().is_some_and(is_directory);
                    json!({ "path": path, "found": found })
                })
                .collect();
            json!({ "folders": folders })
        })
        .await
    }

    /// `list(channelId)`.
    pub async fn list(&self, channel_id: &str) -> Result<Value, ServiceError> {
        let channel = self.require_channel(channel_id).await?;
        Ok(self.list_of(&channel).await)
    }

    /// `save(channelId, folders)`: `channels.setFolders`, then the list of the saved channel.
    async fn save(&self, channel_id: &str, folders: Vec<String>) -> Result<Value, ServiceError> {
        let saved = self.services.agents().set_channel_folders(channel_id, folders).await?;
        Ok(self.list_of(&saved).await)
    }

    /// `memberRoots(channel)`: the real shared folder and the real workspaces of the member agents (in the order of
    /// `listAgents`).
    async fn member_roots(&self, channel: &Value) -> Result<Vec<String>, ServiceError> {
        let members: Vec<&str> = channel
            .get("members")
            .and_then(Value::as_array)
            .map(|members| members.iter().filter_map(|member| member.get("agentId").and_then(Value::as_str)).collect())
            .unwrap_or_default();
        let agents = self.services.agents().list_agents().await?;
        let shared_root = self.services.agents().shared_root().await?.to_string_lossy().into_owned();
        let mut roots = vec![shared_root];
        roots.extend(
            agents
                .iter()
                .filter(|agent| agent.get("id").and_then(Value::as_str).is_some_and(|id| members.contains(&id)))
                .map(|agent| agent.get("workspacePath").and_then(Value::as_str).unwrap_or_default().to_owned()),
        );
        Ok(blocking(move || roots.iter().map(|root| real_folder(root)).collect()).await)
    }

    async fn add_now(&self, channel_id: &str, picked: &str) -> Result<Value, ServiceError> {
        let channel = self.require_channel(channel_id).await?;
        let current = folders_of(&channel);
        let probe = picked.to_owned();
        if !blocking(move || is_directory(&probe)).await {
            return Ok(refused(picked, "missing", self.list_of(&channel).await));
        }
        let picked_path = picked.to_owned();
        let path = blocking(move || real_folder(&picked_path)).await;
        if let Some(folder) = coverage(&path, &current) {
            let list = self.list_of(&channel).await;
            return Ok(json!({ "outcome": "covered", "path": path, "folder": folder, "list": list }));
        }
        let roots = self.member_roots(&channel).await?;
        let shared_root = self.services.agents().shared_root().await?.to_string_lossy().into_owned();
        let (probe, user_data) = (path.clone(), self.user_data.clone());
        if blocking(move || is_protected_folder(&probe, &roots, &shared_root, &user_data)).await {
            return Ok(refused(&path, "protected", self.list_of(&channel).await));
        }
        let kept: Vec<String> = current.iter().filter(|existing| !folder_inside(&path, existing)).cloned().collect();
        if kept.len() >= CHANNEL_FOLDER_LIMIT {
            return Ok(refused(&path, "limit", self.list_of(&channel).await));
        }
        let replaced: Vec<String> = current.iter().filter(|existing| !kept.contains(existing)).cloned().collect();
        let list = self.save(channel_id, kept.into_iter().chain([path.clone()]).collect()).await?;
        Ok(json!({ "outcome": "added", "path": path, "replaced": replaced, "list": list }))
    }

    /// `add(channelId, picked)`, one change of a channel at a time.
    pub async fn add(self: &Arc<Self>, channel_id: &str, picked: &str) -> Result<Value, ServiceError> {
        let (this, id, picked) = (Arc::clone(self), channel_id.to_owned(), picked.to_owned());
        self.serial.run(channel_id, async move { this.add_now(&id, &picked).await }).await
    }

    /// `remove(channelId, path)`.
    pub async fn remove(self: &Arc<Self>, channel_id: &str, path: &str) -> Result<Value, ServiceError> {
        let (this, id, path) = (Arc::clone(self), channel_id.to_owned(), path.to_owned());
        self.serial
            .run(channel_id, async move {
                let channel = this.require_channel(&id).await?;
                let folders = folders_of(&channel);
                let list = if folders.contains(&path) {
                    this.save(&id, folders.into_iter().filter(|folder| *folder != path).collect()).await?
                } else {
                    this.list_of(&channel).await
                };
                Ok(json!({ "outcome": "removed", "path": path, "list": list }))
            })
            .await
    }

    async fn choose(self: &Arc<Self>, channel_id: &str) -> Result<Value, ServiceError> {
        let channel = self.require_channel(channel_id).await?;
        let name = channel.get("name").and_then(Value::as_str).unwrap_or_default();
        let title = texts::interpolate(texts::DIALOG_CHOOSE_CHANNEL_FOLDER, &[("channel", name)]);
        match self.picker.pick(self.services.shell(), folder_dialog(&title, true, None)).await? {
            None => Ok(json!({ "outcome": "cancelled", "list": self.list(channel_id).await? })),
            Some(picked) => self.add(channel_id, &picked).await,
        }
    }

    async fn remote(&self, server_id: &str, route: &str, body: Value, decode: Decoder) -> Result<Value, ServiceError> {
        let unsupported = texts::CHANNEL_FOLDERS_UNSUPPORTED;
        remote::request(&self.services, server_id, remote::CHANNEL_FOLDERS_CAPABILITY, unsupported, route, body, decode)
            .await
    }

    /// One call of a channel of the group, with the renderer's argument as `params`.
    pub async fn call(self: &Arc<Self>, method: &str, params: &Value) -> Result<Value, ServiceError> {
        if method == CHOOSE {
            return self.choose(&inputs::channel_id(Some(params))?).await;
        }
        if !SCOPED.contains(&method) {
            return Err(ServiceError::new(format!("No handler for {method}.")));
        }
        let (server_id, payload) = inputs::agent_request(params)?;
        let local = server_id == LOCAL_SERVER_ID;
        match method {
            LIST => {
                let channel_id = inputs::channel_id(payload)?;
                if local {
                    return self.list(&channel_id).await;
                }
                let body = json!({ "channelId": channel_id });
                self.remote(&server_id, remote::CHANNEL_FOLDERS_READ, body, remote::decode_channel_folder_list).await
            }
            BROWSE => {
                let input = inputs::browse_channel_folders(payload)?;
                if local {
                    return Err(ServiceError::new(texts::FOLDER_UNAVAILABLE));
                }
                let body = json!({ "channelId": input.id, "path": input.path });
                self.remote(&server_id, remote::CHANNEL_FOLDERS_BROWSE, body, remote::decode_agent_folder_browse).await
            }
            _ => {
                let input = inputs::channel_folder(payload)?;
                let body = json!({ "channelId": input.channel_id, "path": input.path });
                match (method, local) {
                    (ADD, true) => self.add(&input.channel_id, &input.path).await,
                    (ADD, false) => {
                        self.remote(&server_id, remote::CHANNEL_FOLDERS_ADD, body, remote::decode_channel_folder_change)
                            .await
                    }
                    (_, true) => self.remove(&input.channel_id, &input.path).await,
                    (_, false) => {
                        self.remote(
                            &server_id,
                            remote::CHANNEL_FOLDERS_REMOVE,
                            body,
                            remote::decode_channel_folder_change,
                        )
                        .await
                    }
                }
            }
        }
    }
}

/// Registers the channels of the group. Each call runs to its end even when its caller goes away.
impl ChannelFolders {
    /// W-17: the check of a renderer call (the registered channel), before `call`: a folder is added only when the
    /// shell approved it from a file id of a drop (the folder dialog adds by itself).
    pub fn gate(&self, method: &str, params: &Value) -> Result<(), ServiceError> {
        if method != ADD {
            return Ok(());
        }
        let Ok((server_id, payload)) = inputs::agent_request(params) else { return Ok(()) };
        let Ok(input) = inputs::channel_folder(payload) else { return Ok(()) };
        if server_id == LOCAL_SERVER_ID
            && !codebot_app_services::path_grants::take_approval(std::path::Path::new(&input.path))
        {
            return Err(ServiceError::new(texts::NOT_GRANTED));
        }
        Ok(())
    }
}

pub fn register(registry: &mut Registry, folders: &Arc<ChannelFolders>) {
    for method in METHODS {
        let folders = Arc::clone(folders);
        registry.register(method, move |call| {
            let folders = Arc::clone(&folders);
            spawned(async move {
                folders.gate(&call.method, &call.params)?;
                folders.call(&call.method, &call.params).await
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_channel_names_are_those_of_the_contract() {
        let contract = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/contracts/src/ipc-endpoints.ts"
        ))
        .unwrap();
        for method in METHODS {
            assert!(contract.contains(&format!("\"{method}\"")), "{method}");
        }
    }
}
