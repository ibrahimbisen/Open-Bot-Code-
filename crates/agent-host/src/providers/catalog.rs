//! `ModelCatalog` (`src/backend/agent/model-catalog.ts`): the listed models of the running providers, merged with the
//! fallback models, with the reading rules of `codebot_providers::models`.
use super::client::{ClientFailure, ClientHandle};
use super::drivers::BUILT_IN_PROVIDERS;
use codebot_providers::models::{
    self, CatalogSpec, ModelListPage, ModelOption, ReadError, ReadResult, build_models, catalog_spec, decode_model_list,
    fallback_models, refresh_outcome,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

const LIST_TIMEOUT: Duration = Duration::from_millis(5_000);

/// The result of [`ModelCatalog::refresh`] (`{ fresh, timedOut, failed, sourceChanged }`).
#[derive(Debug, Default)]
pub struct Refresh {
    pub fresh: HashSet<String>,
    pub timed_out: HashMap<String, ClientFailure>,
    pub failed: HashSet<String>,
    pub failures: HashMap<String, ClientFailure>,
    pub source_changed: bool,
}

pub struct ModelCatalog {
    models: Vec<ModelOption>,
    sources: HashMap<String, Value>,
}

impl Default for ModelCatalog {
    fn default() -> Self {
        Self { models: fallback_models(), sources: HashMap::new() }
    }
}

fn page_of(value: &Value) -> ModelListPage {
    decode_model_list(value).unwrap_or_else(|| ModelListPage {
        next_cursor: value.get("nextCursor").and_then(Value::as_str).filter(|cursor| !cursor.is_empty()).map(String::from),
        steers_turns: value.get("steersTurns") == Some(&Value::Bool(true)),
        data: Vec::new(),
    })
}

/// `ModelCatalog.read(client, catalog, timeoutMs)`: every page of `model/list`, then the merged and ordered list.
pub async fn read(
    client: &ClientHandle,
    request_timeout: Duration,
    timeout: Option<Duration>,
) -> Result<ReadResult, ClientFailure> {
    let provider = client.provider().to_string();
    let spec: CatalogSpec = catalog_spec(&provider);
    let wait = timeout.unwrap_or(if spec.slow_list { request_timeout } else { LIST_TIMEOUT });
    let mut pages = Vec::new();
    let mut cursors = HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut params = json!({ "limit": 100, "includeHidden": true });
        if let Some(cursor) = &cursor {
            params["cursor"] = json!(cursor);
        }
        let answer = client.client.request("model/list", params, Some(wait)).await?;
        let page = page_of(&answer);
        cursor = if spec.paged { page.next_cursor.clone() } else { None };
        pages.push(page);
        match &cursor {
            Some(next) if cursors.contains(next) => {
                return Err(ClientFailure::Other("Model discovery repeated a pagination cursor.".into()));
            }
            Some(next) => {
                cursors.insert(next.clone());
            }
            None => break,
        }
    }
    Ok(build_models(&provider, spec, &pages))
}

impl ModelCatalog {
    /// `list()`.
    pub fn list(&self) -> Vec<Value> {
        self.models.iter().map(|model| serde_json::to_value(model).unwrap_or(Value::Null)).collect()
    }

    /// `lists(provider, id)`.
    pub fn lists(&self, provider: &str, id: &str) -> bool {
        self.models.iter().any(|model| model.provider == provider && model.id == id)
    }

    /// `source(provider)`.
    pub fn source(&self, provider: &str) -> Option<Value> {
        self.sources.get(provider).cloned()
    }

    pub fn models_of(&self, provider: &str) -> Vec<ModelOption> {
        self.models.iter().filter(|model| model.provider == provider).cloned().collect()
    }

    /// The per-provider reads of `refresh()`, done by the caller (`reads`: the result of [`read`] for each provider
    /// with a client); this applies the TS decisions and keeps the new list.
    pub fn apply_refresh(
        &mut self,
        signed_out: &dyn Fn(&str) -> bool,
        mut reads: HashMap<String, Result<ReadResult, ClientFailure>>,
    ) -> Refresh {
        let mut outcome = Refresh::default();
        let mut next = Vec::new();
        for provider in BUILT_IN_PROVIDERS {
            let previous = self.models_of(provider);
            let read = reads.remove(provider).map(|read| {
                read.map_err(|failure| {
                    let timeout = failure.is_timeout();
                    if timeout && !models::catalog_spec(provider).slow_list {
                        outcome.timed_out.insert(provider.to_string(), failure.clone());
                    } else {
                        outcome.failures.insert(provider.to_string(), failure.clone());
                    }
                    ReadError { message: failure.message(), timeout }
                })
            });
            let decided = refresh_outcome(provider, previous, signed_out(provider), read);
            if decided.fresh {
                outcome.fresh.insert(provider.to_string());
            }
            if decided.failed {
                outcome.failed.insert(provider.to_string());
            }
            next.extend(decided.models);
        }
        self.models = next;
        outcome
    }

    /// The end of `relist(provider)` after a successful read: false when nothing changed (`fallback` or `quiet` with no
    /// listed model).
    pub fn apply_relist(&mut self, provider: &str, read: ReadResult, quiet: bool) -> bool {
        let spec = catalog_spec(provider);
        if (spec.opencode_fallback || quiet) && read.listed == 0 {
            return false;
        }
        let current = std::mem::take(&mut self.models);
        let mut next = Vec::new();
        for id in BUILT_IN_PROVIDERS {
            if id == provider {
                next.extend(read.models.iter().cloned());
            } else {
                next.extend(current.iter().filter(|model| model.provider == id).cloned());
            }
        }
        self.models = next;
        true
    }
}

/// The clients to read for a refresh: each built-in provider's client that is on.
pub fn refresh_clients(clients: &HashMap<String, Arc<ClientHandle>>, off: &HashSet<String>) -> Vec<Arc<ClientHandle>> {
    BUILT_IN_PROVIDERS
        .iter()
        .filter(|provider| !off.contains(**provider))
        .filter_map(|provider| clients.get(*provider).cloned())
        .collect()
}
