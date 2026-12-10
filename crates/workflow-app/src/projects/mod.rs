//! The `projects` channels (src/main/ipc/project-handlers.ts, local server) and the project service behind them.
//!
//! Each scoped channel gets `{ serverId, payload }`; the Tauri shell answers other servers before the core is asked
//! (`contract::require_local_server`), so only the local branch is here. `projects:choose-folder` needs the system
//! folder dialog: the shell opens it and asks [`FOLDER_DIALOG`] and [`CHECK_FOLDER`] here.
pub mod inputs;
pub mod instructions;
pub mod provider_use;
pub mod queries;
pub mod service;
pub mod store;

use crate::fail::{Failure, Outcome};
use crate::text::{text, text_with};
use serde_json::{Value, json};
use service::ProjectService;

/// The project requests the renderer may send to the core.
pub const METHODS: &[&str] = &[
    "projects:list",
    "projects:get",
    "projects:create",
    "projects:update",
    "projects:set-provider-use",
    "projects:archive",
    "projects:restore",
    "projects:delete",
    "projects:add-folder",
    "projects:remove-folder",
    "projects:create-agent",
    "projects:update-agent",
    "projects:add-agent",
    "projects:set-agent-workspace",
    "projects:remove-agent",
    "projects:list-chats",
    "projects:get-chat",
    "projects:search-chats",
    "projects:start-chat",
    "projects:set-chat-archived",
    "projects:set-chat-pinned",
    "projects:set-chat-runtime",
    "projects:list-activity",
];

/// The project events (`forwardProjectEvent`).
pub const EVENTS: &[&str] = &["projects:changed", "projects:chats-changed", "projects:activity-changed"];

/// Internal: the dialog options of `projects:choose-folder` for a payload (`{ title, defaultPath }`, or the error of
/// the payload or of a missing project).
pub const FOLDER_DIALOG: &str = "workflows:app.projectFolderDialog";
/// Internal: `checkFolder(path)` of a picked folder (a `ProjectFolderChoice`).
pub const CHECK_FOLDER: &str = "workflows:app.projectCheckFolder";

/// Runs one project request on the service. `params` is the renderer's argument (`{ serverId, payload }`).
pub fn call(service: &mut ProjectService, channel: &str, params: &Value) -> Outcome<Value> {
    let payload = params.get("payload").unwrap_or(&Value::Null);
    match channel {
        "projects:list" => Ok(json!(service.list())),
        "projects:list-activity" => Ok(json!(service.list_activity())),
        "projects:get" => service.get(&inputs::project_id(Some(payload))?),
        "projects:create" => {
            let input = inputs::create_project(payload)?;
            let owner = service_owner(service);
            service.create(&input, owner.as_deref())
        }
        "projects:update" => service.update(&inputs::update_project(payload)?),
        "projects:set-provider-use" => service.set_provider_use(&inputs::set_provider_use(payload)?),
        "projects:archive" => service.set_archived(&inputs::project_id(Some(payload))?, true),
        "projects:restore" => service.set_archived(&inputs::project_id(Some(payload))?, false),
        "projects:delete" => service.delete(&inputs::project_id(Some(payload))?).map(|()| Value::Null),
        "projects:add-folder" => service.add_folder(&inputs::project_folder(payload)?),
        "projects:remove-folder" => service.remove_folder(&inputs::project_folder(payload)?),
        "projects:create-agent" => service.create_agent(&inputs::create_project_agent(payload)?),
        "projects:update-agent" => service.update_agent(&inputs::update_project_agent(payload)?),
        "projects:add-agent" => service.add_agent(&inputs::project_agent_ref(payload)?),
        "projects:set-agent-workspace" => service.set_agent_workspace(&inputs::set_agent_workspace(payload)?),
        "projects:remove-agent" => service.remove_agent(&inputs::project_agent_ref(payload)?),
        "projects:list-chats" => service.list_chats(&inputs::list_chats(payload)?),
        "projects:get-chat" => service.get_chat(&inputs::chat_ref(payload)?),
        "projects:search-chats" => service.search_chats(&inputs::search_chats(payload)?),
        "projects:start-chat" => service.start_chat(&inputs::start_chat(payload)?),
        "projects:set-chat-archived" => service.set_chat_archived(&inputs::set_chat_archived(payload)?),
        "projects:set-chat-pinned" => service.set_chat_pinned(&inputs::set_chat_pinned(payload)?),
        "projects:set-chat-runtime" => service.set_chat_runtime(&inputs::set_chat_runtime(payload)?),
        FOLDER_DIALOG => folder_dialog(service, params),
        CHECK_FOLDER => Ok(service.check_folder(params["path"].as_str().unwrap_or_default())),
        other => Err(Failure::text(format!("Unknown project channel {other}"))),
    }
}

/// `sender()?.id ?? null`.
fn service_owner(service: &ProjectService) -> Option<String> {
    service.owner_id()
}

/// The dialog of `projects:choose-folder`: `parseChooseProjectFolder`, then the project lookup and the title.
fn folder_dialog(service: &ProjectService, params: &Value) -> Outcome<Value> {
    let input = inputs::choose_folder(params)?;
    let Some(project_id) = input.get("projectId").and_then(Value::as_str) else {
        return Ok(json!({ "title": text("project.dialog.chooseMainFolder"), "defaultPath": null }));
    };
    let Some(project) = service.find(project_id) else { return Err(Failure::text(text("error.project.notFound"))) };
    Ok(json!({
        "title": text_with("project.dialog.addFolder", &[("project", project["name"].as_str().unwrap_or_default())]),
        "defaultPath": project["mainFolder"],
    }))
}
