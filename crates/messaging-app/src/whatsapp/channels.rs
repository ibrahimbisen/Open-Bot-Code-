//! The handlers of the 32 WhatsApp channels (src/main/ipc/messaging-handlers.ts): the payload decoder, then the
//! service (`handler`, `payloadHandler`); a `host-*` channel reads its scope first (`scopedHandler`,
//! `scopedQueryHandler`: `parseAgentRequest`, then the payload) and runs locally for the server `local`, else on the
//! remote server (`routeToServer`).
use codebot_app_services::servers::LOCAL_SERVER_ID;
use serde_json::Value;
use std::sync::Arc;

use super::inputs::{
    parse_answer_whatsapp_request_input, parse_remove_whatsapp_sender_input, parse_set_whatsapp_sender_read_only_input,
    parse_start_whatsapp_link_input, parse_whatsapp_flag_input, parse_whatsapp_sender_input,
};
use super::remote::Remote;
use super::service;
use crate::app::MessagingApp;
use crate::error::{AppError, AppResult};
use crate::inputs::{
    OrchestratorInput, agent_request, agent_scope, parse_add_telegram_orchestrator_input,
    parse_messaging_workspace_input, parse_set_messaging_enabled_input,
};
use codebot_messaging::types::Platform;

fn done(result: AppResult<()>) -> AppResult<Value> {
    result.map(|()| Value::Null)
}

/// A scoped call: the server and the decoded payload (`agentRequest(decode)`).
fn scoped<T>(params: &Value, decode: impl FnOnce(&Value) -> AppResult<T>) -> AppResult<(String, T)> {
    agent_request(params, decode)
}

/// One call of a WhatsApp channel.
pub(super) async fn handle(app: &Arc<MessagingApp>, method: &str, params: &Value) -> AppResult<Value> {
    let name = method.strip_prefix("messaging:").unwrap_or(method);
    if let Some(name) = name.strip_prefix("host-") {
        return host(app, name, params).await;
    }
    match name {
        "get-whatsapp-overview" => Ok(service::overview(app)),
        "start-whatsapp-link" => service::start_link(app, parse_start_whatsapp_link_input(params)?).await,
        "get-whatsapp-link-state" => Ok(service::link_state(app)),
        "cancel-whatsapp-link" => {
            service::cancel_link(app).await;
            Ok(Value::Null)
        }
        "disconnect-whatsapp-number" => {
            done(service::disconnect(app, &parse_messaging_workspace_input(params)?).await)
        }
        "reconnect-whatsapp-number" => reconnect(app, &parse_messaging_workspace_input(params)?).await,
        "set-whatsapp-enabled" => {
            let input = parse_set_messaging_enabled_input(params)?;
            done(app.set_enabled(Platform::Whatsapp, &input.workspace_id, input.enabled).await)
        }
        "add-whatsapp-orchestrator" => {
            app.add_shared_orchestrator(Platform::Whatsapp, &parse_add_telegram_orchestrator_input(params)?).await
        }
        "list-whatsapp-groups" => service::groups(app, &parse_messaging_workspace_input(params)?).await,
        "add-whatsapp-sender" => {
            let (workspace_id, sender) = parse_whatsapp_sender_input(params)?;
            done(service::add_sender(app, &workspace_id, sender).await)
        }
        "remove-whatsapp-sender" => {
            let (workspace_id, sender_id) = parse_remove_whatsapp_sender_input(params)?;
            done(service::remove_sender(app, &workspace_id, &sender_id))
        }
        "answer-whatsapp-request" => {
            let input = parse_answer_whatsapp_request_input(params)?;
            done(service::answer_request(app, &input.workspace_id, &input.code, input.approve).await)
        }
        "set-whatsapp-own-number" => {
            let (workspace_id, on) = parse_whatsapp_flag_input(params, "ownNumber")?;
            done(service::set_own_number(app, &workspace_id, on).await)
        }
        "set-whatsapp-working-message" => {
            let (workspace_id, on) = parse_whatsapp_flag_input(params, "workingMessage")?;
            done(service::set_working_message(app, &workspace_id, on).await)
        }
        "set-whatsapp-status-reactions" => {
            let (workspace_id, on) = parse_whatsapp_flag_input(params, "statusReactions")?;
            done(service::set_status_reactions(app, &workspace_id, on).await)
        }
        "set-whatsapp-sender-read-only" => {
            let input = parse_set_whatsapp_sender_read_only_input(params)?;
            done(service::set_sender_read_only(app, &input.workspace_id, &input.sender_id, input.read_only))
        }
        _ => Err(AppError::new(format!("Unknown messaging channel: {method}"))),
    }
}

/// `Effect.asVoid(messaging.reconnect("whatsapp", workspaceId, true))`.
async fn reconnect(app: &MessagingApp, workspace_id: &str) -> AppResult<Value> {
    app.reconnect(Platform::Whatsapp, workspace_id, true).await.map(|_| Value::Null)
}

/// The `host-*` channels: the local server runs the local handler, another server the remote one.
async fn host(app: &Arc<MessagingApp>, name: &str, params: &Value) -> AppResult<Value> {
    let servers = app.services().servers();
    macro_rules! route {
        ($server_id:expr, local => $local:expr, remote($remote:ident) => $remote_call:expr) => {{
            let server_id: String = $server_id;
            if server_id == LOCAL_SERVER_ID {
                $local
            } else {
                let $remote = Remote { servers: servers.as_ref(), server_id: &server_id };
                $remote_call
            }
        }};
    }
    match name {
        "get-whatsapp-overview" => route!(agent_scope(params)?,
            local => Ok(service::overview(app)),
            remote(server) => server.overview().await),
        "start-whatsapp-link" => {
            let (server_id, input) = scoped(params, parse_start_whatsapp_link_input)?;
            route!(server_id,
                local => service::start_link(app, input).await,
                remote(server) => server.start_link(&input).await)
        }
        "get-whatsapp-link-state" => route!(agent_scope(params)?,
            local => Ok(service::link_state(app)),
            remote(server) => server.link_state().await),
        "cancel-whatsapp-link" => route!(agent_scope(params)?,
            local => {
                service::cancel_link(app).await;
                Ok(Value::Null)
            },
            remote(server) => server.cancel_link().await.map(|_| Value::Null)),
        "disconnect-whatsapp-number" => {
            let (server_id, workspace_id) = scoped(params, parse_messaging_workspace_input)?;
            route!(server_id,
                local => done(service::disconnect(app, &workspace_id).await),
                remote(server) => server.disconnect(&workspace_id).await.map(|_| Value::Null))
        }
        "reconnect-whatsapp-number" => {
            let (server_id, workspace_id) = scoped(params, parse_messaging_workspace_input)?;
            route!(server_id,
                local => reconnect(app, &workspace_id).await,
                remote(server) => server.reconnect(&workspace_id).await.map(|_| Value::Null))
        }
        "set-whatsapp-enabled" => {
            let (server_id, input) = scoped(params, parse_set_messaging_enabled_input)?;
            route!(server_id,
                local => done(app.set_enabled(Platform::Whatsapp, &input.workspace_id, input.enabled).await),
                remote(server) => server.set_enabled(&input.workspace_id, input.enabled).await.map(|_| Value::Null))
        }
        "add-whatsapp-orchestrator" => route!(agent_scope(params)?,
            local => app.add_shared_orchestrator(Platform::Whatsapp, &OrchestratorInput::default()).await,
            remote(server) => server.add_orchestrator().await),
        "list-whatsapp-groups" => {
            let (server_id, workspace_id) = scoped(params, parse_messaging_workspace_input)?;
            route!(server_id,
                local => service::groups(app, &workspace_id).await,
                remote(server) => server.groups(&workspace_id).await)
        }
        "add-whatsapp-sender" => {
            let (server_id, (workspace_id, sender)) = scoped(params, parse_whatsapp_sender_input)?;
            route!(server_id,
                local => done(service::add_sender(app, &workspace_id, sender).await),
                remote(server) => server.add_sender(&workspace_id, &sender).await.map(|_| Value::Null))
        }
        "remove-whatsapp-sender" => {
            let (server_id, (workspace_id, sender_id)) = scoped(params, parse_remove_whatsapp_sender_input)?;
            route!(server_id,
                local => done(service::remove_sender(app, &workspace_id, &sender_id)),
                remote(server) => server.remove_sender(&workspace_id, &sender_id).await.map(|_| Value::Null))
        }
        "answer-whatsapp-request" => {
            let (server_id, input) = scoped(params, parse_answer_whatsapp_request_input)?;
            route!(server_id,
                local => done(service::answer_request(app, &input.workspace_id, &input.code, input.approve).await),
                remote(server) => server.answer_request(&input).await.map(|_| Value::Null))
        }
        "set-whatsapp-own-number" => {
            let (server_id, (workspace_id, on)) = scoped(params, |value| parse_whatsapp_flag_input(value, "ownNumber"))?;
            route!(server_id,
                local => done(service::set_own_number(app, &workspace_id, on).await),
                remote(server) => server.set_own_number(&workspace_id, on).await.map(|_| Value::Null))
        }
        "set-whatsapp-working-message" => {
            let (server_id, (workspace_id, on)) =
                scoped(params, |value| parse_whatsapp_flag_input(value, "workingMessage"))?;
            route!(server_id,
                local => done(service::set_working_message(app, &workspace_id, on).await),
                remote(server) => server.set_working_message(&workspace_id, on).await.map(|_| Value::Null))
        }
        "set-whatsapp-status-reactions" => {
            let (server_id, (workspace_id, on)) =
                scoped(params, |value| parse_whatsapp_flag_input(value, "statusReactions"))?;
            route!(server_id,
                local => done(service::set_status_reactions(app, &workspace_id, on).await),
                remote(server) => server.set_status_reactions(&workspace_id, on).await.map(|_| Value::Null))
        }
        "set-whatsapp-sender-read-only" => {
            let (server_id, input) = scoped(params, parse_set_whatsapp_sender_read_only_input)?;
            route!(server_id,
                local => done(service::set_sender_read_only(app, &input.workspace_id, &input.sender_id, input.read_only)),
                remote(server) => server.set_sender_read_only(&input).await.map(|_| Value::Null))
        }
        _ => Err(AppError::new(format!("Unknown messaging channel: messaging:host-{name}"))),
    }
}
