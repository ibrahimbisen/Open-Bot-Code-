//! The remote halves of the `messaging:host-*-whatsapp-*` channels (src/main/ipc/messaging-handlers.ts): a team API
//! call on the other server (`postWhatsApp`) through the shared registry's remote servers, after the capability
//! checks of the TypeScript handlers.
use codebot_app_services::{Decoder, RemoteRequestInit, RemoteServers};
use serde_json::{Value, json};
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use super::contracts::{
    CONNECTOR_CAPABILITY, READ_ONLY_CAPABILITY, STATUS_REACTIONS_CAPABILITY, WORKING_MESSAGE_CAPABILITY,
    decode_empty, decode_host_whatsapp_link_state, decode_host_whatsapp_overview, decode_orchestrator,
    decode_read_only, decode_status_reactions, decode_whatsapp_groups, decode_working_messages, merge_overview, routes,
};
use super::inputs::{AnswerInput, ReadOnlyInput};
use crate::bindings::service_error;
use crate::error::{AppError, AppResult};
use crate::texts;
use codebot_whatsapp::app::connect::{LinkMethod, StartLinkInput, WhatsAppSender};

/// `error.team.connectorsUnsupported`.
fn unsupported() -> AppError {
    AppError::new(texts::CONNECTORS_UNSUPPORTED)
}

/// One call of [`all`].
type Call<'a> = Pin<Box<dyn Future<Output = AppResult<Option<Value>>> + Send + 'a>>;

/// `Promise.all`: every call runs from the start (each is polled in every round, so each sends its request even when
/// another one failed already); the first failure is the error, else the answers in order.
async fn all(mut calls: Vec<Call<'_>>) -> AppResult<Vec<Option<Value>>> {
    let mut answers: Vec<Option<Option<Value>>> = calls.iter().map(|_| None).collect();
    std::future::poll_fn(move |context| {
        let mut pending = false;
        let mut failure = None;
        for (call, answer) in calls.iter_mut().zip(answers.iter_mut()) {
            if answer.is_some() {
                continue;
            }
            match call.as_mut().poll(context) {
                Poll::Ready(Ok(value)) => *answer = Some(value),
                Poll::Ready(Err(error)) => {
                    failure.get_or_insert(error);
                }
                Poll::Pending => pending = true,
            }
        }
        if let Some(error) = failure {
            return Poll::Ready(Err(error));
        }
        if pending {
            return Poll::Pending;
        }
        Poll::Ready(Ok(answers.iter_mut().map(|answer| answer.take().flatten()).collect()))
    })
    .await
}

/// A remote server, as the handlers of one call use it.
pub(crate) struct Remote<'a> {
    pub servers: &'a dyn RemoteServers,
    pub server_id: &'a str,
}

impl Remote<'_> {
    async fn supports(&self, capability: &str) -> bool {
        self.servers.supports_capability(self.server_id, capability).await
    }

    /// `postWhatsApp(serverId, path, decoder, body)`: the server must have the WhatsApp connector.
    async fn post(&self, path: &str, decoder: Decoder, body: Value) -> AppResult<Value> {
        if !self.supports(CONNECTOR_CAPABILITY).await {
            return Err(unsupported());
        }
        self.servers
            .request_decoded(self.server_id, path, RemoteRequestInit::post(body), decoder)
            .await
            .map_err(service_error)
    }

    /// A settings route: its own capability first, then `postWhatsApp`.
    async fn post_setting(&self, capability: &str, path: &str, body: Value) -> AppResult<Value> {
        if !self.supports(capability).await {
            return Err(unsupported());
        }
        self.post(path, decode_empty, body).await
    }

    /// A settings list when the server has it (`supportsCapability(...) ? postWhatsApp(...) : null`).
    async fn optional_list(&self, capability: &str, path: &str, decoder: Decoder) -> AppResult<Option<Value>> {
        if !self.supports(capability).await {
            return Ok(None);
        }
        self.post(path, decoder, json!({})).await.map(Some)
    }

    /// `hostGetWhatsAppOverview`: the overview and the settings lists the server has, asked together (`Promise.all`:
    /// every call starts, the first failure is the error), merged.
    pub(crate) async fn overview(&self) -> AppResult<Value> {
        if !self.supports(CONNECTOR_CAPABILITY).await {
            return Err(unsupported());
        }
        let calls: Vec<Call<'_>> = vec![
            Box::pin(async { self.post(routes::OVERVIEW, decode_host_whatsapp_overview, json!({})).await.map(Some) }),
            Box::pin(self.optional_list(WORKING_MESSAGE_CAPABILITY, routes::WORKING_MESSAGE_LIST, decode_working_messages)),
            Box::pin(self.optional_list(STATUS_REACTIONS_CAPABILITY, routes::STATUS_REACTIONS_LIST, decode_status_reactions)),
            Box::pin(self.optional_list(READ_ONLY_CAPABILITY, routes::READ_ONLY_LIST, decode_read_only)),
        ];
        let mut answers = all(calls).await?.into_iter();
        let mut next = || answers.next().flatten();
        let overview = next().unwrap_or(Value::Null);
        let (working_messages, status_reactions, read_only) = (next(), next(), next());
        Ok(merge_overview(overview, working_messages.as_ref(), status_reactions.as_ref(), read_only.as_ref()))
    }

    /// `hostStartWhatsAppLink`: the decoded input (`{ ...input }`).
    pub(crate) async fn start_link(&self, input: &StartLinkInput) -> AppResult<Value> {
        let method = match input.method {
            LinkMethod::Qr => "qr",
            LinkMethod::Code => "code",
        };
        let body = json!({ "method": method, "phoneNumber": input.phone_number, "ownNumber": input.own_number });
        self.post(routes::LINK_START, decode_host_whatsapp_link_state, body).await
    }

    pub(crate) async fn link_state(&self) -> AppResult<Value> {
        self.post(routes::LINK_STATE, decode_host_whatsapp_link_state, json!({})).await
    }

    pub(crate) async fn cancel_link(&self) -> AppResult<Value> {
        self.post(routes::LINK_CANCEL, decode_empty, json!({})).await
    }

    pub(crate) async fn disconnect(&self, workspace_id: &str) -> AppResult<Value> {
        self.post(routes::DISCONNECT, decode_empty, json!({ "workspaceId": workspace_id })).await
    }

    pub(crate) async fn reconnect(&self, workspace_id: &str) -> AppResult<Value> {
        self.post(routes::RECONNECT, decode_empty, json!({ "workspaceId": workspace_id })).await
    }

    pub(crate) async fn set_enabled(&self, workspace_id: &str, enabled: bool) -> AppResult<Value> {
        self.post(routes::ENABLED, decode_empty, json!({ "workspaceId": workspace_id, "enabled": enabled })).await
    }

    pub(crate) async fn add_orchestrator(&self) -> AppResult<Value> {
        self.post(routes::ORCHESTRATOR, decode_orchestrator, json!({})).await
    }

    pub(crate) async fn groups(&self, workspace_id: &str) -> AppResult<Value> {
        self.post(routes::GROUPS, decode_whatsapp_groups, json!({ "workspaceId": workspace_id })).await
    }

    pub(crate) async fn add_sender(&self, workspace_id: &str, sender: &WhatsAppSender) -> AppResult<Value> {
        let body = json!({
            "workspaceId": workspace_id,
            "sender": { "id": sender.id, "kind": sender.kind, "name": sender.name },
        });
        self.post(routes::SENDER_ADD, decode_empty, body).await
    }

    pub(crate) async fn remove_sender(&self, workspace_id: &str, sender_id: &str) -> AppResult<Value> {
        let body = json!({ "workspaceId": workspace_id, "senderId": sender_id });
        self.post(routes::SENDER_REMOVE, decode_empty, body).await
    }

    pub(crate) async fn answer_request(&self, input: &AnswerInput) -> AppResult<Value> {
        let body = json!({ "workspaceId": input.workspace_id, "code": input.code, "approve": input.approve });
        self.post(routes::REQUEST_ANSWER, decode_empty, body).await
    }

    pub(crate) async fn set_own_number(&self, workspace_id: &str, own_number: bool) -> AppResult<Value> {
        let body = json!({ "workspaceId": workspace_id, "ownNumber": own_number });
        self.post(routes::OWN_NUMBER, decode_empty, body).await
    }

    pub(crate) async fn set_working_message(&self, workspace_id: &str, working_message: bool) -> AppResult<Value> {
        let body = json!({ "workspaceId": workspace_id, "workingMessage": working_message });
        self.post_setting(WORKING_MESSAGE_CAPABILITY, routes::WORKING_MESSAGE_UPDATE, body).await
    }

    pub(crate) async fn set_status_reactions(&self, workspace_id: &str, status_reactions: bool) -> AppResult<Value> {
        let body = json!({ "workspaceId": workspace_id, "statusReactions": status_reactions });
        self.post_setting(STATUS_REACTIONS_CAPABILITY, routes::STATUS_REACTIONS_UPDATE, body).await
    }

    pub(crate) async fn set_sender_read_only(&self, input: &ReadOnlyInput) -> AppResult<Value> {
        let body = json!({ "workspaceId": input.workspace_id, "senderId": input.sender_id, "readOnly": input.read_only });
        self.post_setting(READ_ONLY_CAPABILITY, routes::READ_ONLY_UPDATE, body).await
    }
}
