//! [`AgentService`] of `codebot-app-services` on [`AgentHost`]: the agent service as the other channel groups use it.
//!
//! The core installs the host with `services.install_agents(host.clone())` when it makes the host. A method that is not
//! here keeps the trait's default (the answer of a not-ready Electron app). An owner adds a method when its part of the
//! host has it: one forwarding call to the module's own function, which keeps the TypeScript name, input and result.
//! Owners of the methods: `docs/rust-migration/status/agent-host.md` ("AgentService methods").
use crate::error::AgentError;
use crate::host::AgentHost;
use async_trait::async_trait;
use codebot_app_services::{AgentService, ServiceError};

impl From<AgentError> for ServiceError {
    /// The text and the reference of the Electron error. The tagged name is not part of a service error: the dependent
    /// shows the error of its own channel.
    fn from(error: AgentError) -> Self {
        Self { message: error.message, reference: error.reference }
    }
}

#[async_trait]
impl AgentService for AgentHost {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::AgentHostConfig;
    use codebot_app_services::AppServices;
    use codebot_db::endpoints::MainDb;
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    fn host(services: AppServices) -> Arc<AgentHost> {
        let folder = std::env::temp_dir();
        AgentHost::new(AgentHostConfig {
            user_data: folder.clone(),
            home: folder,
            app_version: "0.0.0".into(),
            db: Arc::new(MainDb::new(None)),
            services,
        })
    }

    #[tokio::test]
    async fn the_installed_host_answers_for_the_agent_service() {
        let services = AppServices::not_ready();
        let host = host(services.clone());
        services.install_agents(host.clone());
        let agents = services.agents();
        assert_eq!(agents.list_agents().await, Ok(Vec::new()));
        assert!(agents.get_status().await.unwrap_err().is_not_ready());
    }

    #[tokio::test]
    async fn agent_events_go_to_the_service_listeners_first() {
        let services = AppServices::not_ready();
        let host = host(services.clone());
        let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let sink = seen.clone();
        services
            .agent_events()
            .subscribe(move |name, args| sink.lock().unwrap().push((name.to_string(), args.clone())))
            .keep();
        let event = json!({ "type": "agents-changed" });
        assert!(!host.emit_agent_event(event.clone()).await, "no renderer is connected");
        assert_eq!(*seen.lock().unwrap(), vec![("event".to_string(), json!([event]))]);
    }

    #[test]
    fn an_agent_error_keeps_its_text_and_reference() {
        let error: ServiceError = AgentError::tagged("Stored state failed.", "StoredStateFailure").into();
        assert_eq!(error, ServiceError::with_reference("Stored state failed.", "error/StoredStateFailure"));
    }
}
