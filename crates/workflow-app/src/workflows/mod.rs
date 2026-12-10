//! The `workflows` app channels (`workflow-handlers.ts`). Owner: WF-B.
//!
//! [`register`] answers each channel of [`METHODS`] on a [`Workflows`]: the request is checked as Electron's
//! `scopedHandler` / `scopedQueryHandler` do (`agentRequest`: the request, then the payload, then the server), then
//! the local branch runs. Another server: "Remote server not found." (the Tauri shell has no remote workflow routes).
pub mod contract;
pub mod folders;
pub mod github;
pub mod runs;
pub mod service;
pub mod store;
pub mod text;

pub use service::{WorkflowGitHub, Workflows, WorkflowsConfig};

use crate::fail::{Failure, Outcome};
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::{Call, Registry};
use contract::limits;
use serde_json::Value;
use std::sync::Arc;

const LOCAL_SERVER_ID: &str = "local";
const REMOTE_SERVER_NOT_FOUND: &str = "Remote server not found.";

/// The renderer channels of this module.
pub const METHODS: &[&str] = &[
    "workflows:list",
    "workflows:get",
    "workflows:create",
    "workflows:rename",
    "workflows:setPaused",
    "workflows:delete",
    "workflows:save-graph",
    "workflows:versions",
    "workflows:version-graph",
    "workflows:restore-version",
    "workflows:runs",
    "workflows:run",
    "workflows:step-settings",
    "workflows:rotate-webhook-secret",
    "workflows:github-catalog",
    "workflows:github-options",
    "workflows:github-history",
    "workflows:keep-picture",
    "workflows:media-providers",
    "workflows:media-credits",
    "workflows:media-catalog",
    "workflows:media-price",
    "workflows:folders",
    "workflows:folder-action",
];

/// The renderer events of this module (the changes go out as `agent:event`).
pub const EVENTS: &[&str] = &[];

/// The channels without a payload (`scopedQueryHandler`: only the server is read).
const QUERIES: &[&str] = &[
    "workflows:list",
    "workflows:github-catalog",
    "workflows:media-providers",
    "workflows:media-credits",
    "workflows:media-catalog",
    "workflows:folders",
];

/// A checked request.
#[derive(Debug, Clone, PartialEq)]
pub enum Parsed {
    None,
    Id(String),
    Input(Value),
    Folder(folders::Action),
}

/// The payload decoder of a channel.
fn parse(channel: &str, payload: &Value) -> Outcome<Parsed> {
    let id = |name: &str| contract::parse_id(Some(payload), name).map(Parsed::Id);
    match channel {
        "workflows:get" | "workflows:delete" | "workflows:versions" | "workflows:github-history" => id("workflowId"),
        "workflows:run" => id("runId"),
        "workflows:step-settings" => id("stepId"),
        "workflows:keep-picture" => id("draftId"),
        "workflows:create" => contract::parse_create(payload).map(Parsed::Input),
        "workflows:rename" => contract::parse_rename(payload).map(Parsed::Input),
        "workflows:setPaused" => contract::parse_set_paused(payload).map(Parsed::Input),
        "workflows:save-graph" => contract::parse_save_graph(payload).map(Parsed::Input),
        "workflows:version-graph" | "workflows:restore-version" => contract::parse_version(payload).map(Parsed::Input),
        "workflows:runs" => contract::parse_runs(payload).map(Parsed::Input),
        "workflows:rotate-webhook-secret" => contract::parse_trigger(payload).map(Parsed::Input),
        "workflows:github-options" => contract::parse_github_repository(payload).map(Parsed::Input),
        "workflows:media-price" => contract::parse_media_price(payload).map(Parsed::Input),
        "workflows:folder-action" => folders::parse_action(payload).map(Parsed::Folder),
        _ if QUERIES.contains(&channel) => Ok(Parsed::None),
        _ => Err(Failure::text(format!("Unknown workflow channel {channel}."))),
    }
}

/// Checks a request before the service sees it: `params` is the renderer's `{ serverId, payload }`.
pub fn check(channel: &str, params: &Value) -> Outcome<Parsed> {
    if !params.is_object() {
        return Err(Failure::text("Invalid agent request."));
    }
    contract::require_string(params.get("serverId"), "serverId", limits::IDENTIFIER)?;
    let parsed = parse(channel, params.get("payload").unwrap_or(&Value::Null))?;
    if params["serverId"] != LOCAL_SERVER_ID {
        return Err(Failure::text(REMOTE_SERVER_NOT_FOUND));
    }
    Ok(parsed)
}

/// Runs a checked request on the local workflows.
pub async fn answer(workflows: &Arc<Workflows>, channel: &str, parsed: Parsed) -> Outcome<Value> {
    let (id, input) = match &parsed {
        Parsed::Id(id) => (id.clone(), Value::Null),
        Parsed::Input(input) => (String::new(), input.clone()),
        Parsed::None | Parsed::Folder(_) => (String::new(), Value::Null),
    };
    match channel {
        "workflows:list" => workflows.list().await,
        "workflows:get" => workflows.get(id).await,
        "workflows:create" => workflows.create(input).await,
        "workflows:rename" => workflows.rename(input).await,
        "workflows:setPaused" => workflows.set_paused(input).await,
        "workflows:delete" => workflows.remove(id).await,
        "workflows:save-graph" => workflows.save_graph(input).await,
        "workflows:versions" => workflows.versions(id).await,
        "workflows:version-graph" => workflows.version_graph(input).await,
        "workflows:restore-version" => workflows.restore_version(input).await,
        "workflows:runs" => workflows.runs_page(input).await,
        "workflows:run" => workflows.run(id).await,
        "workflows:step-settings" => workflows.step_settings(id).await,
        "workflows:rotate-webhook-secret" => workflows.rotate_webhook_secret(input).await,
        "workflows:github-catalog" => workflows.github_catalog().await,
        "workflows:github-options" => workflows.github_options(input).await,
        "workflows:github-history" => workflows.github_history(id).await,
        "workflows:keep-picture" => workflows.keep_picture(id).await,
        "workflows:media-providers" => workflows.media_providers().await,
        "workflows:media-credits" => workflows.media_credits().await,
        "workflows:media-catalog" => workflows.media_catalog().await,
        "workflows:media-price" => workflows.media_price(input).await,
        "workflows:folders" => workflows.folders().await,
        "workflows:folder-action" => match parsed {
            Parsed::Folder(action) => workflows.folder_action(action).await,
            _ => Err(Failure::text("Invalid workflow folder action.")),
        },
        _ => Err(Failure::text(format!("Unknown workflow channel {channel}."))),
    }
}

/// Registers every channel of [`METHODS`].
pub fn register(registry: &mut Registry, workflows: &Arc<Workflows>) {
    for method in METHODS {
        let workflows = Arc::clone(workflows);
        registry.register(method, move |call: Call| {
            let workflows = Arc::clone(&workflows);
            async move {
                let parsed = check(&call.method, &call.params).map_err(RpcError::from)?;
                answer(&workflows, &call.method, parsed).await.map_err(RpcError::from)
            }
        });
    }
}
