//! `suggest_marketplace_app` of `#handleCodeBotTool`: the status of a Marketplace app for the agent's task (connected,
//! installed, no agent, unreadable keys) or a suggestion card in the chat.
//!
//! The app ids are the plugin slugs of the bundled catalog (`resources/plugin-catalog/catalog.json`, compiled in like
//! the TS `import pluginCatalog`) and the connectors (`CONNECTOR_IDS`). The installed app server
//! (`marketplaceAppServer(appId)`: the one catalog server of the slug and the saved MCP server that matches it, see
//! `codebot_catalog::plugins::catalog_plugin_slug`) comes from the [`MarketplaceHost`]; its status is
//! [`McpTools::marketplace_app_status`].
use super::mcp::{McpServerConfig, McpTools, SystemCard};
use super::{BoxFuture, NetCtx, NetHandler, source_text};
use crate::tools::{HandlerResult, ToolError, tool_result};
use serde_json::{Value, json};
use std::sync::{Arc, OnceLock};

pub const SUGGEST_MARKETPLACE_APP: &str = "suggest_marketplace_app";
/// `CONNECTOR_IDS` of `marketplace-suggestion-events.ts`.
pub const CONNECTOR_IDS: [&str; 8] = [
    "slack",
    "discord",
    "telegram",
    "whatsapp",
    "github",
    "onepassword",
    "bitwarden",
    "protonpass",
];
const MARKETPLACE_SUGGESTION_ITEM_TYPE_PREFIX: &str = "marketplace-suggestion:";
const APP_REQUIRED: &str = "app must be a Marketplace app slug.";
const VALID_APP_REQUIRED: &str = "A valid Marketplace app id is required.";

const NOT_FOUND_NEXT: &str = "Marketplace has no app with this name. Call this again only with a listed name for the same service, such as brave-search for Brave. Otherwise say that Marketplace has no app for it, and do not mention a card or an install.";
const GITHUB_CONNECTED_NEXT: &str = "GitHub is already connected for every agent of this server, so no card shows. Do not ask the user to connect it again. Use the GitHub MCP tools; when they are not in your tool list, search your tools for github, or use gh and git, which this connection signs in. When GitHub refuses access to a repository (HTTP 403, \"Resource not accessible by integration\", \"Write access to repository not granted\", or \"Not Found\" for a repository that exists, but not a rate limit), the CodeBotGit app is not installed on it or does not have the permission. Then tell the user: in CodeBot, open Marketplace > Apps > GitHub > Choose repositories, install CodeBotGit on the owner of the repository and select it, then send the request again. To create repositories, an owner of the account also approves the permission request of CodeBotGit on GitHub, in Settings > Applications > Installed GitHub Apps (for an organization, in its settings). Do not try another credential. When something else fails, tell the user in one sentence and call codebot.send_feedback.";
const GITHUB_SUGGESTED_NEXT: &str = "The card is in the chat. When you can do the task now another way, such as with gh, git, or public pages, do it, and tell the user in one sentence that connecting GitHub in Marketplace > Apps > GitHub also signs in gh and git. Otherwise end your answer: tell the user to connect GitHub there.";
const SUGGESTED_NEXT: &str = "The card is in the chat. When you can do the task now another way, such as with web search, the shell, or the browser, do it, and mention the card in one sentence. Otherwise end your answer: tell the user to connect the app with the card or in Marketplace, on the Apps tab, so that every agent can use it directly; you have no tools for it until then.";

/// `MARKETPLACE_APP_IDS`: the catalog slugs in catalog order, then [`CONNECTOR_IDS`] (a slug that is also a connector
/// is listed twice, as in the TS).
pub fn marketplace_app_ids() -> &'static [String] {
    static IDS: OnceLock<Vec<String>> = OnceLock::new();
    IDS.get_or_init(|| {
        let catalog: Value = serde_json::from_str(include_str!(
            "../../../../../resources/plugin-catalog/catalog.json"
        ))
        .expect("plugin catalog");
        let mut ids: Vec<String> = catalog["plugins"]
            .as_array()
            .expect("catalog plugins")
            .iter()
            .map(|plugin| plugin["slug"].as_str().expect("plugin slug").to_string())
            .collect();
        ids.extend(CONNECTOR_IDS.iter().map(|id| id.to_string()));
        ids
    })
}

/// `isPluginSlug(value)`: `/^[a-z0-9][a-z0-9-]{0,62}$/u`.
pub fn is_plugin_slug(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// `PASSWORD_MANAGER_BRANDS`.
fn password_manager_brand(app: &str) -> Option<&'static str> {
    match app {
        "onepassword" => Some("1Password"),
        "bitwarden" => Some("Bitwarden"),
        "protonpass" => Some("Proton Pass"),
        _ => None,
    }
}

/// `PLATFORM_NAMES` (a platform outside the table prints as `undefined`, as the template literal does).
fn platform_name(platform: &str) -> &'static str {
    match platform {
        "slack" => "Slack",
        "discord" => "Discord",
        "telegram" => "Telegram",
        "whatsapp" => "WhatsApp",
        _ => "undefined",
    }
}

/// A messaging connection of `messaging.store.connections()`.
#[derive(Debug, Clone, PartialEq)]
pub struct MessagingConnection {
    pub connection_id: String,
    pub platform: String,
    pub enabled: bool,
    /// `lastErrorCode`; `None` is `null`.
    pub last_error_code: Option<String>,
    /// `orchestratorAgentId`; `None` is null or missing.
    pub orchestrator_agent_id: Option<String>,
}

/// `MarketplaceAppServer`: an installed app's MCP server and the local setup steps of its catalog entry.
#[derive(Debug, Clone, PartialEq)]
pub struct MarketplaceAppServer {
    pub config: McpServerConfig,
    pub setup_steps: Vec<String>,
}

/// What `suggest_marketplace_app` reads and writes.
pub trait MarketplaceHost: Send + Sync {
    /// The `githubConnected()` option.
    fn github_connected(&self) -> bool;
    /// The `passwordManagerConnected(manager)` option.
    fn password_manager_connected(&self, manager: &str) -> bool;
    /// `messaging.store.connections()`.
    fn messaging_connections(&self) -> Vec<MessagingConnection>;
    /// `messaging.keysUnreadable(connectionId)`.
    fn messaging_keys_unreadable(&self, connection_id: &str) -> bool;
    /// The ids of `hooks.listAgents()`.
    fn agent_ids(&self) -> Vec<String>;
    /// The `marketplaceAppServer(appId)` option.
    fn marketplace_app_server(&self, app_id: &str) -> Option<MarketplaceAppServer>;
    /// `conversation.publicThreadId(agentId, threadId)`.
    fn public_thread_id(&self, agent_id: &str, thread_id: &str) -> String;
    /// `mailbox.findDeliveriesByTurn(agentId, turnId).length`.
    fn turn_delivery_count(&self, agent_id: &str, turn_id: &str) -> usize;
    /// `mailbox.openTeammateRequestIds(agentId, turnId).length`.
    fn open_teammate_request_count(&self, agent_id: &str, turn_id: &str) -> usize;
    /// `channels.store.channelForThread(threadId)`.
    fn channel_for_thread(&self, thread_id: &str) -> Option<String>;
    /// `#postSystemCard(agentId, threadId, turnId, card)`.
    fn post_system_card(
        &self,
        agent_id: &str,
        thread_id: &str,
        turn_id: &str,
        card: SystemCard,
    ) -> Result<(), ToolError>;
}

/// The `suggest_marketplace_app` handler.
pub struct MarketplaceTools {
    host: Arc<dyn MarketplaceHost>,
    /// `this.#mcpServers` (none when the app has no MCP gateway).
    mcp: Option<Arc<McpTools>>,
}

impl MarketplaceTools {
    pub fn new(host: Arc<dyn MarketplaceHost>, mcp: Option<Arc<McpTools>>) -> Self {
        Self { host, mcp }
    }

    /// `#servesTeammateRequest(agentId, turnId, executionThreadId)`.
    fn serves_teammate_request(&self, agent_id: &str, turn_id: &str, thread_id: &str) -> bool {
        let deliveries = self.host.turn_delivery_count(agent_id, turn_id);
        deliveries > 0
            && self
                .host
                .channel_for_thread(thread_id)
                .is_none_or(|channel| channel.is_empty())
            && self.host.open_teammate_request_count(agent_id, turn_id) == deliveries
    }

    async fn suggest(&self, ctx: &NetCtx<'_>) -> HandlerResult {
        let app = match &ctx.call.arguments {
            Some(Value::Object(args)) => match args.get("app") {
                Some(Value::String(app)) => app.clone(),
                _ => return Err(ToolError::failed(APP_REQUIRED)),
            },
            _ => return Err(ToolError::failed(APP_REQUIRED)),
        };
        let ids = marketplace_app_ids();
        if !ids.contains(&app) {
            return Ok(Some(tool_result(&json!({
                "status": "not_found",
                "app": app,
                "apps": ids,
                "next": NOT_FOUND_NEXT,
            }))));
        }
        if app == "github" && self.host.github_connected() {
            return Ok(Some(tool_result(
                &json!({ "status": "connected", "app": app, "next": GITHUB_CONNECTED_NEXT }),
            )));
        }
        if let Some(name) = password_manager_brand(&app)
            && self.host.password_manager_connected(&app)
        {
            return Ok(Some(tool_result(&json!({
                "status": "connected",
                "app": app,
                "next": format!("{name} is already connected on this server, so no card shows. Do not ask the user to connect it again. {name} has no tools of its own: it shares the logins that the user gave CodeBot. On a sign-in page in the CodeBot browser, call codebot_browser.list_logins for the tab and sign in with a login that fits, with submit_secret and its loginId; search your tools for list_logins when it is not in your tool list. When no login fits, tell the user to add that login in {name} to the items that they share with CodeBot."),
            }))));
        }
        let sender = ctx.sender();
        let turn_id = ctx.call.turn_id.as_str();
        let thread_id = self.host.public_thread_id(sender, &ctx.call.thread_id);
        let suggest_card = || -> Result<(), ToolError> {
            if !is_plugin_slug(&app) {
                return Err(ToolError::failed(VALID_APP_REQUIRED));
            }
            self.host.post_system_card(
                sender,
                &thread_id,
                turn_id,
                SystemCard {
                    item_type: format!("{MARKETPLACE_SUGGESTION_ITEM_TYPE_PREFIX}{app}"),
                    text: source_text("status.agent.marketplaceSuggested", &[("app", &app)]),
                    event_type: "marketplace.suggested".into(),
                    detail: json!({ "appId": app }),
                },
            )
        };
        let enabled: Vec<MessagingConnection> = self
            .host
            .messaging_connections()
            .into_iter()
            .filter(|record| {
                record.enabled && record.last_error_code.is_none() && record.platform == app
            })
            .collect();
        let connected: Vec<&MessagingConnection> = enabled
            .iter()
            .filter(|record| !self.host.messaging_keys_unreadable(&record.connection_id))
            .collect();
        if let Some(connection) = connected.first() {
            let name = platform_name(&connection.platform);
            let agent_ids = self.host.agent_ids();
            let orphaned =
                connected
                    .iter()
                    .any(|record| match record.orchestrator_agent_id.as_deref() {
                        None | Some("") => true,
                        Some(agent) => !agent_ids.iter().any(|id| id == agent),
                    });
            if orphaned {
                suggest_card()?;
                return Ok(Some(tool_result(&json!({
                    "status": "no_agent",
                    "app": app,
                    "next": format!("{name} is connected for every agent of this server, so codebot.messaging_post can post there; do the task. But the {name} Orchestrator is missing, so no agent answers new messages that people send there, except the ones that a workflow takes. Only the user can add it. When the user wants an agent to answer there, tell them to open the card in the chat, or Marketplace > Apps > {name}, and click Add agent."),
                }))));
            }
            return Ok(Some(tool_result(&json!({
                "status": "connected",
                "app": app,
                "next": format!("{name} is already connected for every agent of this server, so no card shows. Do not ask the user to connect it again. Call codebot.messaging_list_places for the connection and place ids, then codebot.messaging_post to send the message; search your tools for messaging when they are not in your tool list. When the place is not in the list, tell the user what its result says."),
            }))));
        }
        if let Some(unreadable) = enabled.first() {
            let name = platform_name(&unreadable.platform);
            suggest_card()?;
            return Ok(Some(tool_result(&json!({
                "status": "keys_unreadable",
                "app": app,
                "next": format!("{name} was connected on this server, but CodeBot cannot read its saved keys now, so the connection does not run and the codebot.messaging tools cannot use it. Do not say that {name} is connected. The card is in the chat. End your answer: tell the user in plain words that CodeBot cannot read the saved keys of {name}, and that they must connect it again with the card, or in Marketplace > Apps > {name}, as the panel there shows."),
            }))));
        }
        let installed = self.host.marketplace_app_server(&app);
        if let (Some(installed), Some(mcp)) = (installed, &self.mcp) {
            return Ok(Some(
                mcp.marketplace_app_status(
                    sender,
                    &thread_id,
                    turn_id,
                    &installed.config,
                    &installed.setup_steps,
                )
                .await,
            ));
        }
        if self.serves_teammate_request(sender, turn_id, &thread_id) {
            return Ok(Some(tool_result(&json!({
                "status": "ask_requester",
                "app": app,
                "next": format!("In this turn you answer a teammate, not the user, so the user does not read your chat and no card shows. Do not say that a card is in the chat. When you can do the task now another way, do it. Otherwise end your answer: tell the teammate that the user must connect the app, and that the teammate calls codebot.suggest_marketplace_app with app {app} in its own chat, where the user sees the card."),
            }))));
        }
        suggest_card()?;
        Ok(Some(tool_result(&json!({
            "status": "suggested",
            "app": app,
            "next": if app == "github" { GITHUB_SUGGESTED_NEXT } else { SUGGESTED_NEXT },
        }))))
    }
}

impl NetHandler for MarketplaceTools {
    fn tools(&self) -> Vec<&'static str> {
        vec![SUGGEST_MARKETPLACE_APP]
    }

    fn handle<'a>(&'a self, ctx: NetCtx<'a>) -> BoxFuture<'a, HandlerResult> {
        Box::pin(async move {
            if ctx.call.tool != SUGGEST_MARKETPLACE_APP {
                return Ok(None);
            }
            self.suggest(&ctx).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_ids_are_the_catalog_then_the_connectors() {
        let ids = marketplace_app_ids();
        assert!(ids.len() > CONNECTOR_IDS.len());
        assert_eq!(
            &ids[ids.len() - CONNECTOR_IDS.len()..],
            CONNECTOR_IDS.map(String::from)
        );
        assert!(ids.iter().all(|id| is_plugin_slug(id)));
        assert!(!is_plugin_slug("A") && !is_plugin_slug("-a") && !is_plugin_slug(&"a".repeat(64)));
    }
}
