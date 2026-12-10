//! The manager as the shared `codebot_app_services::RemoteServers` of the other channel groups.
//!
//! The attachment and transfer helpers keep the trait's defaults for now (see `docs/rust-migration/status/srv1.md`).
use crate::decode;
use crate::error::Failure;
use crate::http::{self, Decoder};
use crate::manager::{RemoteServerManager, RequestInit};
use crate::urls;
use async_trait::async_trait;
use codebot_app_services::{RemoteDesktopFailure, RemoteRequestInit, RemoteServers, ServiceError};
use serde_json::{Value, json};
use std::sync::Arc;

/// `REMOTE_DESKTOP_SESSION_HTTP_TIMEOUT_MS`.
const REMOTE_DESKTOP_SESSION_HTTP_TIMEOUT_MS: u64 = 60_000;

/// A failure as the other groups see it: its message and reference.
pub fn service_error(failure: Failure) -> ServiceError {
    match failure.reference() {
        Some(reference) => ServiceError::with_reference(failure.message(), reference),
        None => ServiceError::new(failure.message()),
    }
}

fn init(init: RemoteRequestInit) -> RequestInit {
    RequestInit { method: init.method, body: init.body, timeout_ms: init.timeout_ms }
}

/// The caller's decoder as a decoder of the client: its refusal is `decodeOrProtocolError`'s protocol error.
fn caller_decoder(decode: codebot_app_services::servers::Decoder) -> Decoder {
    Arc::new(move |value: Value| decode(&value))
}

#[async_trait]
impl RemoteServers for RemoteServerManager {
    async fn list(&self) -> Vec<Value> {
        RemoteServerManager::list(self)
    }

    async fn active_server_id(&self) -> String {
        RemoteServerManager::active_server_id(self)
    }

    async fn supports_capability(&self, server_id: &str, capability: &str) -> bool {
        RemoteServerManager::supports_capability(self, server_id, capability)
    }

    async fn request(&self, server_id: &str, path: &str, request: RemoteRequestInit) -> Result<Value, ServiceError> {
        RemoteServerManager::request(self, server_id, path, &http::keep(), init(request)).await.map_err(service_error)
    }

    async fn request_decoded(
        &self,
        server_id: &str,
        path: &str,
        request: RemoteRequestInit,
        decode: codebot_app_services::servers::Decoder,
    ) -> Result<Value, ServiceError> {
        RemoteServerManager::request(self, server_id, path, &caller_decoder(decode), init(request))
            .await
            .map_err(service_error)
    }

    async fn refresh_identity(&self, server_id: &str) -> Result<Value, ServiceError> {
        RemoteServerManager::refresh_identity(self, server_id).await.map_err(service_error)
    }

    async fn apply_appearance(&self, server_id: &str, appearance: Value) -> Result<Value, ServiceError> {
        RemoteServerManager::apply_appearance(self, server_id, appearance).await.map_err(service_error)
    }

    async fn request_directory_refresh(&self) {
        RemoteServerManager::request_directory_refresh(self);
    }

    async fn refresh_runtime_snapshots(&self) {
        RemoteServerManager::refresh_runtime_snapshots(self).await;
    }

    async fn notification_levels(&self, server_id: &str) -> Result<Value, ServiceError> {
        RemoteServerManager::notification_levels(self, server_id).await.map_err(service_error)
    }

    async fn read_agent_conversation_page(
        &self,
        agent_id: &str,
        anchor: Value,
        limit: u32,
        server_id: &str,
    ) -> Result<Value, ServiceError> {
        let path = format!(
            "/v1/agents/{}/conversation-page{}",
            urls::encode_uri_component(agent_id),
            urls::page_query(&anchor, i64::from(limit))
        );
        RemoteServerManager::request(self, server_id, &path, &http::keep(), RequestInit::default())
            .await
            .map_err(service_error)
    }

    async fn create_remote_desktop_session(&self, server_id: &str) -> Result<Value, RemoteDesktopFailure> {
        let failed = |failure: Failure| {
            let request_code = match &failure {
                Failure::Request { code, .. } => code.clone(),
                _ => None,
            };
            RemoteDesktopFailure { error: service_error(failure), request_code }
        };
        let server = self.find(server_id).ok_or_else(|| failed(Failure::text("error.remote.serverNotFound")))?;
        let mut request = RequestInit::post(json!({}));
        if !server.is_webrtc() {
            request.timeout_ms = Some(REMOTE_DESKTOP_SESSION_HTTP_TIMEOUT_MS);
        }
        RemoteServerManager::request(
            self,
            server_id,
            "/v1/remote-screen/sessions",
            &decode::decoder(decode::remote_desktop_session),
            request,
        )
        .await
        .map_err(failed)
    }
}
