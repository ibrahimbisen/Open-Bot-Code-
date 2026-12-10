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
use serde_json::Value;

impl From<AgentError> for ServiceError {
    /// The text and the reference of the Electron error. The tagged name is not part of a service error: the dependent
    /// shows the error of its own channel.
    fn from(error: AgentError) -> Self {
        Self { message: error.message, reference: error.reference }
    }
}

#[async_trait]
impl AgentService for AgentHost {
    // ---------- turns (RT-WIRE3) ----------

    fn instructions_saving(&self, agent_id: &str, text: &str) -> Box<dyn FnOnce(bool) + Send> {
        self.instructions().saving(agent_id, text)
    }

    // ---------- agents (AGENT-STORE, `crate::lifecycle::service`) ----------

    async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(crate::lifecycle::service::list_agents(self).await?)
    }

    async fn list_hidden_agents(&self) -> Result<Value, ServiceError> {
        Ok(crate::lifecycle::service::list_hidden_agents(self).await?)
    }

    async fn update_agent(
        &self,
        input: Value,
        initiating_agent_id: Option<&str>,
        queue_while_busy: bool,
    ) -> Result<Value, ServiceError> {
        Ok(crate::lifecycle::service::update_agent(self, input, initiating_agent_id, queue_while_busy).await?)
    }

    async fn delete_agent(&self, agent_id: &str) -> Result<(), ServiceError> {
        Ok(crate::lifecycle::service::delete_agent(self, agent_id).await?)
    }

    async fn shared_root(&self) -> Result<std::path::PathBuf, ServiceError> {
        Ok(crate::lifecycle::service::shared_root(self).await?)
    }

    async fn notify_agents_changed(&self) {
        crate::lifecycle::service::notify_agents_changed(self).await;
    }

    fn agents_loaded(&self) -> bool {
        crate::lifecycle::service::agents_loaded(self)
    }

    async fn adopt_conversation_reads(&self, source_member_id: &str, target_member_id: &str) -> Result<(), ServiceError> {
        Ok(crate::lifecycle::service::adopt_conversation_reads(self, source_member_id, target_member_id).await?)
    }

    async fn set_avatar(&self, agent_id: &str, image: Option<codebot_app_services::AvatarImage>) -> Result<Value, ServiceError> {
        let image = image.map(|image| (image.mime_type, image.bytes));
        Ok(crate::lifecycle::service::set_avatar(self, agent_id, image).await?)
    }

    async fn resolve_avatar(&self, agent_id: &str) -> Option<Value> {
        crate::lifecycle::service::resolve_avatar(self, agent_id).await
    }

    async fn set_marketplace_source(&self, agent_id: &str, source: Value) -> Result<Value, ServiceError> {
        Ok(crate::lifecycle::service::set_marketplace_source(self, agent_id, source).await?)
    }

    // ---------- workspace files (AGENT-ATTN, `crate::workspace_files`) ----------

    async fn list_local_workspace_directory(&self, agent_id: &str, path: &str) -> Result<Value, ServiceError> {
        Ok(crate::workspace_files::local_workspace_directory(self, agent_id, path).await?)
    }

    async fn resolve_local_workspace_file(
        &self,
        agent_id: &str,
        path: &str,
        exact_path: bool,
    ) -> Result<Value, ServiceError> {
        Ok(crate::workspace_files::local_workspace_file(self, agent_id, path, exact_path).await?)
    }

    async fn resolve_shared_file(
        &self,
        path: &str,
        allow_directory: bool,
        follow_links: bool,
    ) -> Result<Value, ServiceError> {
        Ok(crate::workspace_files::shared_file(self, path, allow_directory, follow_links).await?)
    }

    // ---------- tasks (AGENT-TASKS, `crate::threads::service`) ----------

    async fn list_tasks(&self, agent_id: &str) -> Result<Value, ServiceError> {
        Ok(crate::threads::service::service_list_tasks(self, agent_id).await?)
    }

    async fn start_task(&self, input: Value, sender: Value, timezone: Option<&str>) -> Result<Value, ServiceError> {
        Ok(crate::threads::service::service_start_task(self, input, sender, timezone).await?)
    }

    async fn close_task(&self, input: Value) -> Result<(), ServiceError> {
        Ok(crate::threads::service::service_close_task(self, input).await?)
    }

    async fn reopen_task(&self, input: Value) -> Result<(), ServiceError> {
        Ok(crate::threads::service::service_reopen_task(self, input).await?)
    }

    async fn read_task(&self, agent_id: &str, task_id: &str) -> Result<Value, ServiceError> {
        Ok(crate::threads::service::service_read_task(self, agent_id, task_id).await?)
    }

    async fn branch_task(&self, input: Value, reader_id: &str) -> Result<Value, ServiceError> {
        Ok(crate::threads::service::service_branch_task(self, input, reader_id).await?)
    }

    async fn list_task_reads(&self, agent_id: &str, member_id: &str, options: Value) -> Result<Vec<Value>, ServiceError> {
        Ok(crate::threads::service::service_list_task_reads(self, agent_id, member_id, options).await?)
    }

    async fn mark_task_read(&self, input: Value, member_id: &str, options: Value) -> Result<Value, ServiceError> {
        Ok(crate::threads::service::service_mark_task_read(self, input, member_id, options).await?)
    }

    // ---------- the mailbox (AGENT-MAILBOX, `crate::mailbox::service`) ----------

    async fn prepare_attachments(&self, paths: Vec<String>) -> Result<Vec<Value>, ServiceError> {
        Ok(crate::mailbox::service::prepare_attachments(self, paths).await?)
    }

    async fn prepare_imported_attachments(&self, paths: Vec<String>, data: Vec<Value>) -> Result<Vec<Value>, ServiceError> {
        Ok(crate::mailbox::service::prepare_imported_attachments(self, paths, data).await?)
    }

    async fn prepare_voice_recording(&self, audio: Vec<u8>) -> Result<Vec<Value>, ServiceError> {
        Ok(crate::mailbox::service::prepare_voice_recording(self, audio).await?)
    }

    async fn discard_draft_attachment(&self, id: &str) -> Result<(), ServiceError> {
        Ok(crate::mailbox::service::discard_draft_attachment(self, id).await?)
    }

    async fn resolve_attachment(&self, attachment_id: &str) -> Result<Option<Value>, ServiceError> {
        Ok(crate::mailbox::service::resolve_attachment(self, attachment_id).await?)
    }

    async fn workflow_delivery(&self, delivery_id: &str) -> Option<Value> {
        crate::mailbox::service::workflow_delivery(self, delivery_id).await
    }

    async fn workflow_attachment_path(&self, attachment_id: &str) -> Option<String> {
        crate::mailbox::service::workflow_attachment_path(self, attachment_id).await
    }

    async fn keep_workflow_picture(&self, draft_id: &str, types: &[&str]) -> Result<String, ServiceError> {
        Ok(crate::mailbox::service::keep_workflow_picture(self, draft_id, types).await?)
    }

    async fn routine_run_turns(&self, delivery_id: &str) -> Result<Option<Value>, ServiceError> {
        Ok(crate::mailbox::service::routine_run_turns(self, delivery_id).await?)
    }

    // ---------- providers (AGENT-PROV, `crate::providers::service`) ----------

    async fn list_models(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(crate::providers::service::list_models(self).await?)
    }

    async fn get_status(&self) -> Result<Value, ServiceError> {
        Ok(crate::providers::service::get_status(self).await?)
    }

    async fn reload_custom_provider_config(&self, harness: &str) -> Result<String, ServiceError> {
        Ok(crate::providers::service::reload_custom_provider_config(self, harness).await?)
    }

    async fn change_provider_credential(
        &self,
        provider: &str,
        change: codebot_app_services::agents::CredentialChange,
    ) -> Result<Value, ServiceError> {
        let write = Box::pin(async move { change.await.map_err(|error| error.message) });
        Ok(crate::providers::service::change_provider_credential(self, provider, write).await?)
    }

    async fn clear_provider_credential(
        &self,
        provider: &str,
        clear: codebot_app_services::agents::CredentialChange,
    ) -> Result<Value, ServiceError> {
        let write = Box::pin(async move { clear.await.map_err(|error| error.message) });
        Ok(crate::providers::service::clear_provider_credential(self, provider, write).await?)
    }

    async fn refresh_provider(&self, provider: &str) -> Result<Value, ServiceError> {
        Ok(crate::providers::service::refresh_provider(self, provider).await?)
    }

    async fn project_providers_on(&self) -> Result<Vec<String>, ServiceError> {
        Ok(crate::providers::service::project_providers_on(self).await?)
    }

    async fn provider_globally_on(&self, provider: &str) -> Result<bool, ServiceError> {
        Ok(crate::providers::service::provider_globally_on(self, provider).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::AgentHostConfig;
    use codebot_app_services::AppServices;
    use codebot_db::endpoints::MainDb;
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    /// A host on its own new folder (the agent store starts there at its first use). The folder lives as long as the
    /// test process (the host has no stop yet).
    fn host(services: AppServices) -> Arc<AgentHost> {
        let folder = tempfile::tempdir().expect("temp folder").keep();
        AgentHost::new(AgentHostConfig {
            user_data: folder.join("user-data"),
            home: folder.join("home"),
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
