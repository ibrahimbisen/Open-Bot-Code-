//! `createCustomProviderChanges` (src/main/custom-provider-changes.ts): a change of a custom endpoint, written while
//! the agent service holds the harness, then the harness configs are reloaded (`CustomProviderResult`).
use crate::custom::{CustomProviderStore, DEFAULT_HARNESS, SaveInput, UpdateInput};
use crate::failure::Result;
use crate::manager::ProviderRuntimeManager;
use crate::reasoning::ModelReasoningSupport;
use codebot_app_services::{AppServices, Persist};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;

/// `CustomProviderChanges`. A change runs one at a time; once it holds the turn, it runs to its end even when the
/// caller stops waiting (`Effect.uninterruptible`).
pub struct CustomProviderChanges {
    store: Arc<CustomProviderStore>,
    services: AppServices,
    runtimes: ProviderRuntimeManager,
    reasoning: Option<ModelReasoningSupport>,
    gate: Arc<tokio::sync::Mutex<()>>,
}

type Turn = tokio::sync::OwnedMutexGuard<()>;

impl CustomProviderChanges {
    pub fn new(
        store: Arc<CustomProviderStore>,
        services: AppServices,
        runtimes: ProviderRuntimeManager,
        reasoning: Option<ModelReasoningSupport>,
    ) -> Self {
        Self { store, services, runtimes, reasoning, gate: Arc::default() }
    }

    /// `serialize(run)` with an uninterruptible `run`.
    async fn serialize<F, Fut>(self: &Arc<Self>, run: F) -> Result<Value>
    where
        F: FnOnce(Arc<Self>, Turn) -> Fut,
        Fut: std::future::Future<Output = Result<Value>> + Send + 'static,
    {
        let turn = self.gate.clone().lock_owned().await;
        let work = run(self.clone(), turn);
        match tokio::spawn(work).await {
            Ok(result) => result,
            Err(error) => Err(crate::failure::Failure::message(error.to_string())),
        }
    }

    /// `list()`.
    pub fn list(&self) -> Value {
        self.store.list()
    }

    /// `restart(current, previous)`.
    async fn restart(&self, current: Option<&str>, previous: Option<&str>) -> Result<String> {
        let agents = self.services.agents();
        let now = current.unwrap_or(DEFAULT_HARNESS);
        let outcome = agents.reload_custom_provider_config(now).await?;
        let Some(previous) = previous.filter(|previous| *previous != now) else { return Ok(outcome) };
        let before = agents.reload_custom_provider_config(previous).await?;
        if outcome != "skipped-busy" {
            agents.start_harness_for_moved_agents(now).await?;
        }
        Ok(if before == "skipped-busy" { before } else { outcome })
    }

    /// `serve(id, previous)`.
    async fn serve(&self, id: &str, previous: Option<&str>) -> Result<String> {
        let current = self.store.harness_of(id);
        let reasoning_changed = match &self.reasoning {
            Some(reasoning) => reasoning.refresh().await.0,
            None => false,
        };
        let outcome = self.restart(current.as_deref(), previous).await?;
        if reasoning_changed && current.as_deref().unwrap_or(DEFAULT_HARNESS) != "opencode" && previous != Some("opencode") {
            self.services.agents().reload_custom_provider_config("opencode").await?;
        }
        self.runtimes.start_custom_provider_harness(current.as_deref().unwrap_or(DEFAULT_HARNESS));
        Ok(outcome)
    }

    fn persist(store: &Arc<CustomProviderStore>, write: impl FnOnce(&CustomProviderStore) -> Result<Value> + Send + 'static) -> Persist {
        let store = store.clone();
        Box::pin(async move { crate::archive::blocking(move || write(&store)).await.map_err(Into::into) })
    }

    /// `save(input)`.
    pub async fn save(self: &Arc<Self>, input: SaveInput) -> Result<Value> {
        self.serialize(|this, turn| async move { this.save_now(input, turn).await }).await
    }

    async fn save_now(&self, input: SaveInput, _turn: Turn) -> Result<Value> {
        let previous = self.store.harness_of(&input.id);
        let harness = input.harness.clone().unwrap_or_else(|| DEFAULT_HARNESS.to_owned());
        let id = input.id.clone();
        let write = Self::persist(&self.store, move |store| store.save(&input));
        let providers = self.services.agents().save_custom_provider(&id, &harness, write).await?;
        let restart = self.serve(&id, previous.as_deref()).await?;
        Ok(json!({ "providers": providers, "restart": restart }))
    }

    /// `#update(input)`.
    async fn update_now(&self, input: UpdateInput) -> Result<Value> {
        self.store.check_update(&input)?;
        let previous = self.store.harness_of(&input.id);
        let kept: HashSet<&str> = input.models.iter().map(|model| model.id.as_str()).collect();
        let removed: Vec<String> = self
            .store
            .models_of(&input.id)
            .unwrap_or_default()
            .into_iter()
            .filter(|model| !kept.contains(model.id.as_str()))
            .map(|model| model.id)
            .collect();
        let harness = input.harness.clone().or_else(|| previous.clone()).unwrap_or_else(|| DEFAULT_HARNESS.to_owned());
        let id = input.id.clone();
        let write = Self::persist(&self.store, move |store| store.update(&input));
        let providers = self.services.agents().update_custom_provider(&id, &harness, removed, write).await?;
        let restart = self.serve(&id, previous.as_deref()).await?;
        Ok(json!({ "providers": providers, "restart": restart }))
    }

    /// `update(input)`.
    pub async fn update(self: &Arc<Self>, input: UpdateInput) -> Result<Value> {
        self.serialize(|this, _turn| async move { this.update_now(input).await }).await
    }

    /// `withSavedModelSettings(input)`: a peer's update keeps the model settings that this app saved.
    fn with_saved_model_settings(&self, input: UpdateInput) -> UpdateInput {
        let saved = self.store.models_of(&input.id).unwrap_or_default();
        let models = input
            .models
            .into_iter()
            .map(|model| match saved.iter().find(|saved| saved.id == model.id) {
                Some(saved) => crate::custom::Model { id: model.id, name: model.name, ..saved.clone() },
                None => crate::custom::Model { id: model.id, name: model.name, context_window: None, max_output: None, reasoning_efforts: None, inputs: None },
            })
            .collect();
        UpdateInput { models, harness: None, ..input }
    }

    /// `peerUpdate(input)`.
    pub async fn peer_update(self: &Arc<Self>, input: UpdateInput) -> Result<Value> {
        self.serialize(|this, _turn| async move {
            let input = this.with_saved_model_settings(input);
            this.update_now(input).await
        })
        .await
    }

    /// `peerHarnessUpdate(input, harness)`.
    pub async fn peer_harness_update(self: &Arc<Self>, input: UpdateInput, harness: String) -> Result<Value> {
        self.serialize(|this, _turn| async move {
            let input = UpdateInput { harness: Some(harness), ..this.with_saved_model_settings(input) };
            this.update_now(input).await
        })
        .await
    }

    /// `remove(id)`.
    pub async fn remove(self: &Arc<Self>, id: String) -> Result<Value> {
        self.serialize(|this, turn| async move { this.remove_now(&id, turn).await }).await
    }

    async fn remove_now(&self, id: &str, _turn: Turn) -> Result<Value> {
        let previous = self.store.harness_of(id);
        let owned = id.to_owned();
        let write = Self::persist(&self.store, move |store| store.remove(&owned));
        let providers = self.services.agents().remove_custom_provider(id, write).await?;
        let restart = self.restart(previous.as_deref(), None).await?;
        Ok(json!({ "providers": providers, "restart": restart }))
    }
}
