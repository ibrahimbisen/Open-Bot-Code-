//! The model list of each provider: which models the pickers hide (`ModelVisibility` of src/main/model-visibility.ts,
//! `codebot-model-visibility-v1.json`) and the names that the user gave to models (`ModelNames` of
//! src/main/model-names.ts, `codebot-model-names-v1.json`). Also the decoders of ipc-model-visibility.ts.
//!
//! The release catalog part of `ModelVisibility` (`picker`, `listings`, `kept`) serves `agent:list-models`, which is
//! not a channel of this group: the owner of that channel builds it on [`ModelVisibility::hidden_in`] and
//! [`ModelNames::named`] of the same objects.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use codebot_app_services::{AppServices, RemoteServers};
use serde_json::{Map, Value, json};

use crate::HostAdmin;
use crate::fail::{Failure, Outcome};
use crate::files::{self, Text};
use crate::handlers::blocking;
use crate::identity::js_space;
use crate::remote::{self, capability as cap, route};
use crate::store::parse;
use crate::texts;
use crate::values::{js_length, record};

pub const VISIBILITY_FILE: &str = "codebot-model-visibility-v1.json";
pub const NAMES_FILE: &str = "codebot-model-names-v1.json";
/// `MODEL_VISIBILITY_LIMIT`.
pub const MODEL_VISIBILITY_LIMIT: usize = 10_000;
/// `INPUT_LIMITS.modelName`.
pub const MODEL_NAME_LIMIT: usize = 160;

/// An ordered list of distinct texts (a JS `Set`).
type Ids = Vec<String>;
/// An ordered map (a JS `Map`).
type Ordered<T> = Vec<(String, T)>;

fn find<'a, T>(map: &'a Ordered<T>, key: &str) -> Option<&'a T> {
    map.iter().find(|(name, _)| name == key).map(|(_, value)| value)
}

/// `map.set(key, value)`: a key that is there keeps its place.
fn set<T>(map: &mut Ordered<T>, key: &str, value: T) {
    match map.iter_mut().find(|(name, _)| name == key) {
        Some(entry) => entry.1 = value,
        None => map.push((key.to_owned(), value)),
    }
}

fn delete<T>(map: &mut Ordered<T>, key: &str) {
    map.retain(|(name, _)| name != key);
}

fn add(ids: &mut Ids, id: &str) {
    if !ids.iter().any(|known| known == id) {
        ids.push(id.to_owned());
    }
}

/// `isAgentProviderRef`: a known provider or a foreign id; both match `^[a-z][a-z0-9-]{0,63}$`.
pub fn is_provider_ref(value: &Value) -> bool {
    value.as_str().is_some_and(|id| {
        let bytes = id.as_bytes();
        (1..=64).contains(&bytes.len())
            && bytes[0].is_ascii_lowercase()
            && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    })
}

/// `isAgentModel`: 1 to 160 characters of `^[A-Za-z0-9][A-Za-z0-9._:/[\],=-]*$`.
pub fn is_agent_model(value: &Value) -> bool {
    value.as_str().is_some_and(|id| {
        let bytes = id.as_bytes();
        (1..=160).contains(&bytes.len())
            && bytes[0].is_ascii_alphanumeric()
            && bytes.iter().all(|b| b.is_ascii_alphanumeric() || b"._:/[],=-".contains(b))
    })
}

/// `customModelName(value)`: white space runs become one space, then trimmed; 1 to 160 characters, else `None`.
pub fn custom_model_name(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    let mut name = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if js_space(c) {
            if !in_space {
                name.push(' ');
            }
            in_space = true;
        } else {
            name.push(c);
            in_space = false;
        }
    }
    let name = name.trim_matches(' ');
    (!name.is_empty() && js_length(name) <= MODEL_NAME_LIMIT).then(|| name.to_owned())
}

/// `parseProviderModelVisibilityProvider`.
pub fn parse_provider(value: &Value) -> Outcome<String> {
    is_provider_ref(value)
        .then(|| value.as_str().unwrap_or_default().to_owned())
        .ok_or_else(|| Failure::invalid("Provider is required."))
}

/// `ProviderModelVisibilityChange`: `shown` `None` shows the default list again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibilityChange {
    pub provider: String,
    pub shown: Option<Ids>,
}

/// `parseProviderModelVisibilityChange`: the shown ids without repeats.
pub fn parse_visibility_change(value: &Value) -> Outcome<VisibilityChange> {
    let invalid = || Failure::invalid("Invalid model list.");
    let fields = record(value).ok_or_else(invalid)?;
    let provider = fields.get("provider").filter(|p| is_provider_ref(p)).and_then(Value::as_str).ok_or_else(invalid)?;
    let shown = match fields.get("shown") {
        Some(Value::Null) => None,
        Some(Value::Array(ids)) if ids.len() <= MODEL_VISIBILITY_LIMIT && ids.iter().all(is_agent_model) => {
            let mut unique = Ids::new();
            for id in ids.iter().filter_map(Value::as_str) {
                add(&mut unique, id);
            }
            Some(unique)
        }
        _ => return Err(invalid()),
    };
    Ok(VisibilityChange { provider: provider.to_owned(), shown })
}

/// `ProviderModelNameChange`: `name` `None` removes the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameChange {
    pub provider: String,
    pub id: String,
    pub name: Option<String>,
}

/// `parseProviderModelNameChange`.
pub fn parse_name_change(value: &Value) -> Outcome<NameChange> {
    let invalid = || Failure::invalid("Invalid model name.");
    let fields = record(value).ok_or_else(invalid)?;
    let provider = fields.get("provider").filter(|p| is_provider_ref(p)).and_then(Value::as_str).ok_or_else(invalid)?;
    let id = fields.get("id").filter(|id| is_agent_model(id)).and_then(Value::as_str).ok_or_else(invalid)?;
    let name = match fields.get("name") {
        Some(Value::Null) => None,
        Some(name @ Value::String(text)) if js_length(text) <= MODEL_NAME_LIMIT => custom_model_name(name),
        _ => return Err(invalid()),
    };
    Ok(NameChange { provider: provider.to_owned(), id: id.to_owned(), name })
}

/// `decodeProviderModelVisibility`.
pub fn decode_visibility(value: &Value) -> Result<Value, String> {
    let message = "Invalid model list.";
    let fields = record(value).ok_or(message)?;
    let provider = fields.get("provider").filter(|p| is_provider_ref(p)).ok_or(message)?;
    let Some(Value::Array(models)) = fields.get("models") else { return Err(message.into()) };
    let Some(Value::Array(shown)) = fields.get("shown") else { return Err(message.into()) };
    let changed = fields.get("changed").and_then(Value::as_bool).ok_or(message)?;
    if models.len() > MODEL_VISIBILITY_LIMIT || shown.len() > MODEL_VISIBILITY_LIMIT || !shown.iter().all(is_agent_model) {
        return Err(message.into());
    }
    let bounded = |value: Option<&Value>| value.and_then(Value::as_str).filter(|text| js_length(text) <= MODEL_NAME_LIMIT).map(str::to_owned);
    let mut entries = Vec::with_capacity(models.len());
    for model in models {
        let model = record(model).ok_or(message)?;
        let id = model.get("id").filter(|id| is_agent_model(id)).ok_or(message)?;
        let name = bounded(model.get("name")).ok_or(message)?;
        let custom = match model.get("customName") {
            None => None,
            Some(custom) => Some(bounded(Some(custom)).ok_or(message)?),
        };
        entries.push(match custom.filter(|custom| !custom.is_empty()) {
            Some(custom) => json!({ "id": id, "name": name, "customName": custom }),
            None => json!({ "id": id, "name": name }),
        });
    }
    Ok(json!({ "provider": provider, "models": entries, "shown": shown, "changed": changed }))
}

/// A file read as `load()` reads it: a missing file or a file that is not JSON keeps the start value, content that the
/// decoder refuses keeps it too, and any other read error is the error of the call.
fn load<T>(path: &Path, decode: impl Fn(&Value) -> Option<T>) -> Outcome<Option<T>> {
    match files::read_text(path) {
        Text::Missing => Ok(None),
        Text::Failed(failure) => Err(failure),
        Text::Read(text) => Ok(parse(&text).and_then(|parsed| decode(&parsed))),
    }
}

fn version_one(parsed: &Value) -> Option<&Map<String, Value>> {
    let fields = record(parsed)?;
    if fields.get("version").and_then(Value::as_f64) != Some(1.0) {
        return None;
    }
    record(fields.get("providers")?)
}

/// `ModelNames`: the custom name of each model of each provider.
pub struct ModelNames {
    path: PathBuf,
    names: Mutex<Option<Ordered<Ordered<String>>>>,
    writes: Mutex<()>,
}

/// `OPENCODE_VARIANT`: `<base>/<effort>`.
fn opencode_variant(id: &str) -> Option<(&str, &str)> {
    let (base, effort) = id.rsplit_once('/')?;
    ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"].contains(&effort).then_some((base, effort))
}

/// `withServicePrefix(provider, original, custom)`: a model of a provider that shows the service before the name keeps
/// that service.
fn with_service_prefix(provider: &str, original: &str, custom: &str) -> String {
    let separator = match provider {
        "opencode" | "acp" => "/",
        "openrouter" => ": ",
        "hermes" => " \u{b7} ",
        _ => return custom.to_owned(),
    };
    let Some(end) = original.find(separator).filter(|end| *end > 0) else { return custom.to_owned() };
    let rest = &original[end + separator.len()..];
    let space = rest.len() - rest.trim_start_matches(js_space).len();
    let prefixed = format!("{}{custom}", &original[..end + separator.len() + space]);
    if js_length(&prefixed) <= MODEL_NAME_LIMIT { prefixed } else { custom.to_owned() }
}

impl ModelNames {
    pub fn new(folder: &Path) -> Self {
        Self { path: folder.join(NAMES_FILE), names: Mutex::new(None), writes: Mutex::new(()) }
    }

    fn decode(parsed: &Value) -> Option<Ordered<Ordered<String>>> {
        let providers = version_one(parsed)?;
        let mut decoded = Ordered::new();
        for (provider, entry) in providers {
            let Some(names) = record(entry).and_then(|entry| entry.get("names")).and_then(record) else { continue };
            let mut kept = Ordered::new();
            for (id, value) in names {
                if let Some(name) = custom_model_name(value) {
                    set(&mut kept, id, name);
                }
            }
            if !kept.is_empty() {
                decoded.push((provider.clone(), kept));
            }
        }
        Some(decoded)
    }

    /// The kept names (the first call reads the file; blocking).
    fn names(&self) -> Outcome<Ordered<Ordered<String>>> {
        let mut slot = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(names) = slot.as_ref() {
            return Ok(names.clone());
        }
        let names = load(&self.path, Self::decode)?.unwrap_or_default();
        *slot = Some(names.clone());
        Ok(names)
    }

    /// `nameOf(provider, id)` (blocking).
    pub fn name_of(&self, provider: &str, id: &str) -> Outcome<Option<String>> {
        Ok(find(&self.names()?, provider).and_then(|names| find(names, id)).cloned())
    }

    /// `named(models)`: each model with a custom name shows it (an OpenCode effort variant of a renamed model too); for
    /// `agent:list-models` (blocking).
    pub fn named(&self, models: Vec<Value>) -> Outcome<Vec<Value>> {
        let names = self.names()?;
        if names.is_empty() {
            return Ok(models);
        }
        let text = |model: &Value, field: &str| model.get(field).and_then(Value::as_str).unwrap_or_default().to_owned();
        let mut renamed: Ordered<(String, String)> = Ordered::new();
        for model in &models {
            let (provider, id, name) = (text(model, "provider"), text(model, "id"), text(model, "name"));
            if let Some(custom) = find(&names, &provider).and_then(|names| find(names, &id)) {
                let key = format!("{provider}\u{0}{id}");
                set(&mut renamed, &key, (name.clone(), with_service_prefix(&provider, &name, custom)));
            }
        }
        if renamed.is_empty() {
            return Ok(models);
        }
        Ok(models
            .into_iter()
            .map(|mut model| {
                let (provider, id, name) = (text(&model, "provider"), text(&model, "id"), text(&model, "name"));
                if let Some((_, to)) = find(&renamed, &format!("{provider}\u{0}{id}")) {
                    model["name"] = Value::String(to.clone());
                    return model;
                }
                let Some((base, effort)) = opencode_variant(&id) else { return model };
                let Some((from, to)) = find(&renamed, &format!("{provider}\u{0}{base}")) else { return model };
                if provider == "opencode" && name == format!("{from} ({effort})") {
                    model["name"] = Value::String(format!("{to} ({effort})"));
                }
                model
            })
            .collect())
    }

    /// `annotate(visibility)`: each model with a custom name gets `customName` (blocking).
    pub fn annotate(&self, mut visibility: Value) -> Outcome<Value> {
        let names = self.names()?;
        let provider = visibility.get("provider").and_then(Value::as_str).unwrap_or_default().to_owned();
        let Some(provider_names) = find(&names, &provider) else { return Ok(visibility) };
        if let Some(models) = visibility.get_mut("models").and_then(Value::as_array_mut) {
            for model in models {
                let id = model.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
                if let (Some(custom), Some(fields)) = (find(provider_names, &id), model.as_object_mut()) {
                    fields.insert("customName".into(), Value::String(custom.clone()));
                }
            }
        }
        Ok(visibility)
    }

    /// `rename(change)`: one write at a time; no write when the name stays (blocking).
    pub fn rename(&self, change: &NameChange) -> Outcome<()> {
        let _one_at_a_time = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let current = self.names()?;
        let mut names = find(&current, &change.provider).cloned().unwrap_or_default();
        if find(&names, &change.id) == change.name.as_ref() {
            return Ok(());
        }
        match &change.name {
            None => delete(&mut names, &change.id),
            Some(name) => {
                if find(&names, &change.id).is_none() && names.len() >= MODEL_VISIBILITY_LIMIT {
                    return Err(Failure::text("Too many model names."));
                }
                set(&mut names, &change.id, name.clone());
            }
        }
        let mut next = current;
        if names.is_empty() {
            delete(&mut next, &change.provider);
        } else {
            set(&mut next, &change.provider, names);
        }
        let providers: Map<String, Value> = next
            .iter()
            .map(|(provider, names)| {
                let names: Map<String, Value> = names.iter().map(|(id, name)| (id.clone(), Value::String(name.clone()))).collect();
                (provider.clone(), json!({ "names": names }))
            })
            .collect();
        files::write_json_atomically(&self.path, &json!({ "version": 1, "providers": providers }))?;
        *self.names.lock().unwrap_or_else(PoisonError::into_inner) = Some(next);
        Ok(())
    }
}

/// `ModelVisibility` (the hidden models of each provider; see the module text for the picker).
pub struct ModelVisibility {
    path: PathBuf,
    hidden: Mutex<Option<Ordered<Ids>>>,
    writes: tokio::sync::Mutex<()>,
    names: Arc<ModelNames>,
}

impl ModelVisibility {
    pub fn new(folder: &Path, names: Arc<ModelNames>) -> Self {
        Self { path: folder.join(VISIBILITY_FILE), hidden: Mutex::new(None), writes: tokio::sync::Mutex::new(()), names }
    }

    pub fn names(&self) -> &Arc<ModelNames> {
        &self.names
    }

    fn decode(parsed: &Value) -> Option<Ordered<Ids>> {
        let providers = version_one(parsed)?;
        let mut decoded = Ordered::new();
        for (provider, entry) in providers {
            let Some(list) = record(entry).and_then(|entry| entry.get("hidden")).and_then(Value::as_array) else { continue };
            let mut ids = Ids::new();
            for id in list.iter().filter_map(Value::as_str) {
                add(&mut ids, id);
            }
            if !ids.is_empty() {
                decoded.push((provider.clone(), ids));
            }
        }
        Some(decoded)
    }

    /// The kept hidden models (the first call reads the file; blocking).
    fn hidden(&self) -> Outcome<Ordered<Ids>> {
        let mut slot = self.hidden.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(hidden) = slot.as_ref() {
            return Ok(hidden.clone());
        }
        let hidden = load(&self.path, Self::decode)?.unwrap_or_default();
        *slot = Some(hidden.clone());
        Ok(hidden)
    }

    /// `hiddenIn(provider)` (blocking).
    pub fn hidden_in(&self, provider: &str) -> Outcome<Option<Ids>> {
        Ok(find(&self.hidden()?, provider).cloned())
    }

    /// `hiddenModels()` (blocking).
    pub fn hidden_models(&self) -> Outcome<Vec<Value>> {
        Ok(self.hidden()?.into_iter().map(|(provider, ids)| json!({ "provider": provider, "hidden": ids })).collect())
    }

    fn write(&self, next: Ordered<Ids>) -> Outcome<()> {
        let providers: Map<String, Value> =
            next.iter().map(|(provider, ids)| (provider.clone(), json!({ "hidden": ids }))).collect();
        files::write_json_atomically(&self.path, &json!({ "version": 1, "providers": providers }))?;
        *self.hidden.lock().unwrap_or_else(PoisonError::into_inner) = Some(next);
        Ok(())
    }

    /// `replaceHidden(models)`: the hidden models of every provider at once (instance transfer).
    pub async fn replace_hidden(self: &Arc<Self>, models: Vec<(String, Ids)>, services: &AppServices) -> Outcome<()> {
        let next: Ordered<Ids> = models.into_iter().filter(|(_, ids)| !ids.is_empty()).fold(Ordered::new(), |mut next, (provider, ids)| {
            let mut unique = Ids::new();
            for id in &ids {
                add(&mut unique, id);
            }
            set(&mut next, &provider, unique);
            next
        });
        {
            let _one_at_a_time = self.writes.lock().await;
            let this = Arc::clone(self);
            blocking(move || this.write(next)).await?;
        }
        services.agents().notify_provider_settings_changed().await;
        Ok(())
    }

    /// `settings(provider)`: the models of the provider, the shown ones and whether the list differs from the default.
    pub async fn settings(self: &Arc<Self>, provider: &str, services: &AppServices) -> Outcome<Value> {
        let models = services.agents().list_models().await.unwrap_or_default();
        let this = Arc::clone(self);
        let provider = provider.to_owned();
        blocking(move || {
            let models: Vec<&Value> =
                models.iter().filter(|model| model.get("provider").and_then(Value::as_str) == Some(provider.as_str())).collect();
            let hidden = this.hidden_in(&provider)?;
            let id = |model: &Value| model.get("id").cloned().unwrap_or(Value::Null);
            let is_hidden = |model: &Value| {
                hidden.as_ref().is_some_and(|ids| model.get("id").and_then(Value::as_str).is_some_and(|id| ids.iter().any(|known| known == id)))
            };
            let visibility = json!({
                "provider": provider,
                "models": models.iter().map(|model| {
                    let mut entry = Map::new();
                    entry.insert("id".into(), id(model));
                    if let Some(name) = model.get("name") {
                        entry.insert("name".into(), name.clone());
                    }
                    Value::Object(entry)
                }).collect::<Vec<_>>(),
                "shown": models.iter().filter(|model| !is_hidden(model)).map(|model| id(model)).collect::<Vec<_>>(),
                "changed": hidden.as_ref().is_some_and(|ids| !ids.is_empty()),
            });
            this.names.annotate(visibility)
        })
        .await
    }

    /// `set(change)`: one write at a time. The provider's listed models that are not shown are hidden; hidden models
    /// that are not listed now stay hidden; `null` shows the default list again.
    pub async fn set(self: &Arc<Self>, change: &VisibilityChange, services: &AppServices) -> Outcome<Value> {
        {
            let _one_at_a_time = self.writes.lock().await;
            let listed: Ids = match &change.shown {
                None => Ids::new(),
                Some(_) => {
                    let models = services.agents().list_models().await.unwrap_or_default();
                    let mut ids = Ids::new();
                    for model in &models {
                        if model.get("provider").and_then(Value::as_str) == Some(change.provider.as_str())
                            && let Some(id) = model.get("id").and_then(Value::as_str)
                        {
                            add(&mut ids, id);
                        }
                    }
                    ids
                }
            };
            let (this, change) = (Arc::clone(self), change.clone());
            blocking(move || {
                let mut next = this.hidden()?;
                match &change.shown {
                    None => delete(&mut next, &change.provider),
                    Some(on) => {
                        let mut hidden: Ids = find(&next, &change.provider)
                            .map(|ids| ids.iter().filter(|id| !listed.contains(id)).cloned().collect())
                            .unwrap_or_default();
                        for id in &listed {
                            if !on.contains(id) {
                                add(&mut hidden, id);
                            }
                        }
                        if hidden.is_empty() {
                            delete(&mut next, &change.provider);
                        } else {
                            set(&mut next, &change.provider, hidden);
                        }
                    }
                }
                this.write(next)
            })
            .await?;
        }
        services.agents().notify_provider_settings_changed().await;
        self.settings(&change.provider, services).await
    }

    /// `rename(change)`: the name is saved, then the settings of the provider.
    pub async fn rename(self: &Arc<Self>, change: &NameChange, services: &AppServices) -> Outcome<Value> {
        let (names, owned) = (Arc::clone(&self.names), change.clone());
        blocking(move || names.rename(&owned)).await?;
        services.agents().notify_provider_settings_changed().await;
        self.settings(&change.provider, services).await
    }
}

impl HostAdmin {
    /// `getModelVisibility`, `setModelVisibility` and `setModelName`.
    pub(crate) async fn model_visibility(
        &self,
        channel: &str,
        local: bool,
        servers: &dyn RemoteServers,
        server_id: &str,
        payload: Option<&Value>,
    ) -> Outcome<Value> {
        let payload = payload.unwrap_or(&Value::Null);
        let visibility = |route: &'static str, body: Value| async move {
            let unsupported = texts::MODEL_VISIBILITY_UNSUPPORTED;
            remote::admin(servers, server_id, cap::MODEL_VISIBILITY, unsupported, route, body, decode_visibility).await
        };
        match channel {
            "host-admin:get-model-visibility" => {
                let provider = parse_provider(payload)?;
                if local {
                    return self.models.settings(&provider, self.services()).await;
                }
                let names = servers.supports_capability(server_id, cap::MODEL_NAMES).await;
                let settings = if names { route::MODEL_NAMES_SETTINGS } else { route::MODEL_VISIBILITY_SETTINGS };
                visibility(settings, json!({ "provider": provider })).await
            }
            "host-admin:set-model-visibility" => {
                let change = parse_visibility_change(payload)?;
                if local {
                    return self.models.set(&change, self.services()).await;
                }
                let body = json!({ "provider": change.provider, "shown": change.shown });
                let next = visibility(route::MODEL_VISIBILITY_UPDATE, body).await?;
                if !servers.supports_capability(server_id, cap::MODEL_NAMES).await {
                    return Ok(next);
                }
                visibility(route::MODEL_NAMES_SETTINGS, json!({ "provider": change.provider })).await
            }
            _ => {
                let change = parse_name_change(payload)?;
                if local {
                    return self.models.rename(&change, self.services()).await;
                }
                if !servers.supports_capability(server_id, cap::MODEL_NAMES).await {
                    return Err(Failure::text(texts::MODEL_NAMES_UNSUPPORTED));
                }
                let body = json!({ "provider": change.provider, "id": change.id, "name": change.name });
                visibility(route::MODEL_NAMES_UPDATE, body).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_lists() {
        assert_eq!(custom_model_name(&json!("  My \t\n model\u{3000} ")).as_deref(), Some("My model"));
        assert_eq!(custom_model_name(&json!("   ")), None);
        assert_eq!(with_service_prefix("openrouter", "OpenAI:  GPT", "Mine"), "OpenAI:  Mine");
        assert_eq!(with_service_prefix("opencode", "/x", "Mine"), "Mine");
        assert_eq!(with_service_prefix("claude", "A/b", "Mine"), "Mine");
        assert_eq!(
            parse_visibility_change(&json!({ "provider": "claude", "shown": ["a", "b", "a"] })).unwrap().shown,
            Some(vec!["a".to_owned(), "b".to_owned()])
        );
        assert_eq!(parse_name_change(&json!({ "provider": "claude", "id": "a", "name": "  " })).unwrap().name, None);
        assert_eq!(parse_provider(&json!("Claude")).unwrap_err().message, "Provider is required.");
        let decoded = decode_visibility(&json!({
            "provider": "claude", "models": [{ "id": "a", "name": "A", "customName": "" }, { "id": "b", "name": "B", "customName": "Bee" }],
            "shown": ["a"], "changed": true,
        }))
        .unwrap();
        assert_eq!(
            decoded.to_string(),
            r#"{"provider":"claude","models":[{"id":"a","name":"A"},{"id":"b","name":"B","customName":"Bee"}],"shown":["a"],"changed":true}"#
        );
    }
}
