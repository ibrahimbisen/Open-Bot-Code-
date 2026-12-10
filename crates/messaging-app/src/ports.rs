//! What the service loop calls back (`ServicePorts`; `#loopHost` of messaging-service.ts): the agent service's
//! messaging threads, the agents, the credential file, the relay unlink of a connection whose bot is gone, and the
//! redaction of what is posted.
use async_trait::async_trait;
use codebot_messaging::service::ports::{
    AgentInfo, Mention, MentionResult, Origin, PortError, PortResult, ReceiveInput, ReceiveResult, ServicePorts,
    TeammateRequest,
};
use codebot_messaging::types::{Decision, Platform};
use codebot_runtime::redaction::Redactor;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use crate::bindings::Bindings;
use crate::credentials::CredentialStore;
use crate::error::AppError;

pub(crate) struct AppPorts {
    bindings: Arc<Bindings>,
    credentials: Arc<CredentialStore>,
    redactor: Arc<RwLock<Redactor>>,
}

fn port_error(error: AppError) -> PortError {
    PortError(error.message)
}

fn decoded<T: DeserializeOwned>(value: Value, what: &str) -> PortResult<T> {
    serde_json::from_value(value).map_err(|error| PortError(format!("Invalid {what} answer: {error}")))
}

impl AppPorts {
    pub(crate) fn new(
        bindings: Arc<Bindings>,
        credentials: Arc<CredentialStore>,
        redactor: Arc<RwLock<Redactor>>,
    ) -> Self {
        Self { bindings, credentials, redactor }
    }

    async fn threads<T: DeserializeOwned>(&self, call: &str, input: Value) -> PortResult<T> {
        let answer = self.bindings.threads(call, input).await.map_err(port_error)?;
        decoded(answer, call)
    }

    /// The messaging tokens plus every secret the app registered in the process: `redactText` and `redactPostText`
    /// of `@codebot/logging` read the one process registry (a vault password in a reply is hidden before it is posted).
    fn redactor(&self) -> Redactor {
        let mut redactor = self.redactor.read().unwrap_or_else(PoisonError::into_inner).clone();
        codebot_runtime::redaction::absorb_process_registry(&mut redactor);
        redactor
    }
}

#[async_trait]
impl ServicePorts for AppPorts {
    async fn receive(&self, input: &ReceiveInput) -> PortResult<ReceiveResult> {
        self.threads("receive", json!({ "input": input })).await
    }

    async fn stop_link(&self, link_id: &str, author_id: &str) -> PortResult<bool> {
        self.threads("stop", json!({ "linkId": link_id, "authorId": author_id })).await
    }

    async fn mention(&self, mention: &Mention) -> PortResult<MentionResult> {
        self.threads("mention", json!({ "mention": mention })).await
    }

    async fn received(&self, idempotency_key: &str) -> PortResult<bool> {
        self.threads("received", json!({ "key": idempotency_key })).await
    }

    async fn is_pending(&self, link_id: &str, platform_message_id: &str) -> PortResult<bool> {
        self.threads("isPending", json!({ "linkId": link_id, "platformMessageId": platform_message_id })).await
    }

    async fn running_origin(&self, link_id: &str) -> PortResult<Option<Origin>> {
        self.threads("runningOrigin", json!({ "linkId": link_id })).await
    }

    async fn teammate_request(&self, agent_id: &str, turn_id: &str) -> PortResult<Option<TeammateRequest>> {
        self.threads("teammateRequest", json!({ "agentId": agent_id, "turnId": turn_id })).await
    }

    async fn awaits_teammate(&self, link_id: &str) -> PortResult<bool> {
        self.threads("awaitsTeammate", json!({ "linkId": link_id })).await
    }

    async fn agents(&self) -> PortResult<Vec<AgentInfo>> {
        self.bindings.agents().await.map_err(port_error)
    }

    async fn respond_to_approval(&self, request_id: &Value, decision: Decision) -> PortResult<()> {
        self.bindings
            .respond_to_approval(json!({ "requestId": request_id, "decision": decision }))
            .await
            .map_err(port_error)
    }

    async fn credentials(&self, connection_id: &str) -> PortResult<Option<HashMap<String, String>>> {
        Ok(self.credentials.get(connection_id))
    }

    async fn set_credentials(&self, connection_id: &str, values: &HashMap<String, String>) -> PortResult<()> {
        self.credentials.set(connection_id, values.clone()).await.map_err(port_error)
    }

    /// `#unlinkRelay`: the relay link of a connection whose token was refused or whose bot was removed. A failure is
    /// logged; WhatsApp has no relay link.
    async fn unlink(&self, platform: Platform, workspace_id: &str) -> PortResult<()> {
        let what = match platform {
            Platform::Whatsapp => return Ok(()),
            Platform::Telegram => "telegram",
            Platform::Discord => "discord",
            Platform::Slack => "slack",
        };
        let Some(host_id) = self.bindings.host_id().await else {
            return Ok(());
        };
        if let Err(error) = self.bindings.unlink(what, &host_id, workspace_id).await {
            crate::app::warn(&error);
        }
        Ok(())
    }

    async fn note_undelivered(&self, link_id: &str, text: &str) -> PortResult<()> {
        let _: Value = self.threads("noteUndelivered", json!({ "linkId": link_id, "text": text })).await?;
        Ok(())
    }

    async fn redact_post_texts(&self, texts: &[String]) -> PortResult<Vec<String>> {
        let redactor = self.redactor();
        Ok(texts.iter().map(|text| redactor.redact_post_text(text)).collect())
    }

    async fn redact_text(&self, text: &str) -> PortResult<String> {
        Ok(self.redactor().redact_text(text))
    }
}
